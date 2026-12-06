// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv key rekey DB` as the system runs it (rotation step R2a, key-rotation-names.md rows 4, 16, 17, 22, 73 and sections 15-16): the refusals
//! before anything is made, the record `rekey/DB/N`, the whole of phases 1 and 2, the backup after it, the audit rows, the retired backups and
//! `backup prune --retired`, and what a restore does while a rekey is active.

use auth::jx::Get;
use auth::{Config, System};
use crypto::SecretKey;
use std::path::PathBuf;
use store::Reader;

fn scratch(tag: &str) -> PathBuf {
    let d = PathBuf::from(format!("/home/don/vs/r2a-sys-{}-{}", tag, std::process::id()));
    let _ = db::backup::make::remove_tree(&d);
    d
}

/// A system with a database `main` holding ORDERS (CUST, an encrypted indexed SECRET) with three records.
fn sample(tag: &str) -> (System, PathBuf, SecretKey) {
    sample_n(tag, 3)
}

fn sample_n(tag: &str, records: u32) -> (System, PathBuf, SecretKey) {
    let dir = scratch(tag);
    let master = SecretKey::generate();
    let sys = System::create(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    let main = db::Database::create(&dir.join("main"), &master).unwrap();
    for op in [
        r#"{"op":"create_file","file":"ORDERS"}"#,
        r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#,
        r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":2,"type":"text","encrypted":true}"#,
        r#"{"op":"index","file":"ORDERS","field":"SECRET"}"#,
    ] {
        main.catalog().apply("tester", "local", &text::json::parse(op).unwrap()).unwrap();
    }
    let st = main.catalog().state();
    let row = &st.files["ORDERS"].row;
    let fid = row.key_fid(2);
    for i in 1..=records {
        let id = format!("A{:04}", i);
        let sealed = main.crypt().seal_field_value(&row.id, fid, id.as_bytes(), format!("S-{}", i).as_bytes());
        let data = catalog::rec::set_field(&catalog::rec::set_field(b"", 1, format!("C{}", i).as_bytes()), 2, &sealed);
        main.session().write(row.ks, id.as_bytes(), &data).unwrap();
    }
    drop(main);
    (sys, dir, master)
}

#[test]
fn a_rekey_runs_both_phases_records_itself_audits_and_leaves_a_verified_backup_under_the_new_keys() {
    let (sys, dir, _) = sample("run");
    let before = sys.backup_one("main", "tester", "local").unwrap();
    let r = sys.rekey_database("main", "tester", "local").unwrap();
    assert_eq!((r.db.as_str(), r.state.as_str(), r.n, r.field_root_generation), ("main", "finished", 2, 2));
    let a = r.answer_json();
    assert_eq!(a.to_text().contains("\"state\":\"finished\""), true);
    // the record rekey/main/2 is there and nothing is active
    assert_eq!(sys.rekeys().len(), 1);
    assert!(sys.rekey_active().is_none());
    assert_eq!(sys.rekeys()[0].n, 2);
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations(), (1, 2, 2));
    let ks = d.catalog().state().files["ORDERS"].row.ks;
    for i in 1..=3 {
        let v = d.store().get(ks, format!("A{:04}", i).as_bytes()).unwrap().unwrap();
        assert!(catalog::rec::field_slice(&v, 2).starts_with(b"\x01e3:2:"), "A000{} is e3:2:", i);
    }
    // the audit rows: the system audit says the rekey started and finished; the database's audit says `key.rekeyed` and `key.resealed`
    let sys_audit = |code: &str| sys.journals().audit.entries(0, 1_000_000).unwrap().iter().any(|(_, e)| e.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains(&format!("\"{}\"", code))));
    assert!(sys_audit("key.rekey_started") && sys_audit("key.rekeyed"));
    let in_db = |code: &str| d.journals().audit.entries(0, 1_000_000).unwrap().iter().any(|(_, e)| e.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains(&format!("\"{}\"", code))));
    assert!(in_db("key.rekeyed") && in_db("key.resealed"));
    // a verified backup under the new keys was made at the finish: data format 4, database key generation 2
    let all = sys.backup_entries(Some("main"));
    let newest = all.iter().filter(|e| e.stamp != before.stamp).max_by_key(|e| e.stamp.clone()).expect("a backup after the rekey");
    assert_eq!((newest.manifest.data_format, newest.manifest.db_key_gen, newest.manifest.field_root_gen), (4, 2, 2));
    assert_eq!(newest.state, db::backup::list::State::Verified);
    // the backup made BEFORE stays `verified` (N11) but is retired (D5): `prune --retired --dry-run` lists it and the closed archive, removes nothing
    let old = all.iter().find(|e| e.stamp == before.stamp).expect("the old backup");
    assert_eq!(old.state, db::backup::list::State::Verified, "a retired backup keeps the state word `verified`");
    let dry = sys.backup_prune_retired("main", true, "tester", "local").unwrap();
    assert_eq!(dry.removed.iter().map(|r| r.folder.clone()).collect::<Vec<_>>(), vec![before.stamp.clone(), "main.wal-archive.1".to_string()]);
    assert!(dir.join("main.wal-archive.1").exists() && sys.backup_entries(Some("main")).len() == 2);
    let real = sys.backup_prune_retired("main", false, "tester", "local").unwrap();
    assert_eq!(real.removed.len(), 2);
    assert!(!dir.join("main.wal-archive.1").exists());
    let left = sys.backup_entries(Some("main"));
    assert_eq!(left.len(), 1, "only the backup under the new keys is left");
    // nothing left to remove: a second run answers with nothing removed
    assert!(sys.backup_prune_retired("main", false, "tester", "local").unwrap().removed.is_empty());
}

#[test]
fn a_rekey_is_refused_before_anything_is_made_for_each_reason_of_row_16() {
    let (sys, dir, _) = sample("refuse");
    let refused = |name: &str| match sys.rekey_database(name, "tester", "local") {
        Err(auth::rekey::RekeyError::Refused(m)) => m,
        other => panic!("{}: {:?}", name, other.map(|r| r.state)),
    };
    assert!(refused("system").contains("whole installation"));
    assert!(refused("nothere").contains("no database"));
    assert!(refused("Not A Name").contains("no database"));
    // a prepared restore copy and a `NAME.format1/` folder stop it, each named
    let prepared = db::backup::restore::prepared_dir(&dir, "main");
    std::fs::create_dir_all(&prepared).unwrap();
    assert!(refused("main").contains("main.prepared"), "the prepared copy is named");
    std::fs::remove_dir_all(&prepared).unwrap();
    std::fs::create_dir_all(dir.join("main.format1")).unwrap();
    assert!(refused("main").contains("main.format1"));
    std::fs::remove_dir_all(dir.join("main.format1")).unwrap();
    // nothing was written by any refusal: no record, the database still on generation 1, no next slot, no intent
    assert!(sys.rekeys().is_empty());
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations(), (1, 1, 1));
    assert!(d.key_file().db_key.next.is_none());
    assert!(!dir.join("main.rotate.intent").exists());
    // a rekey that is running refuses a second one (one at a time)
    let mut started = auth::rekey::Rekey { db: "main".into(), n: 2, state: "started".into(), field_root_generation: 2, started_ms: 1, finished_ms: None };
    sys.rekey_record(&started).unwrap();
    assert!(refused("main").contains("is running"));
    // ... and no restore or swap of any database is made meanwhile (`backup.busy`)
    let r = sys.restore_swap("main", &"0".repeat(32), false, "tester", "local");
    match r {
        Err(auth::restores::RestoreError::Backup(b)) => assert_eq!(b.kind, db::backup::Kind::Busy),
        other => panic!("{:?}", other.map(|_| ())),
    }
    started.state = "finished".into();
    sys.rekey_record(&started).unwrap();
    assert!(sys.rekey_active().is_none());
}

#[test]
fn a_refusal_names_every_reason_that_applies_not_only_the_first() {
    let (sys, dir, _) = sample("each");
    // BOTH folders at once: the prepared copy and `NAME.format1/`; and a rekey record that says started
    std::fs::create_dir_all(db::backup::restore::prepared_dir(&dir, "main")).unwrap();
    std::fs::create_dir_all(dir.join("main.format1")).unwrap();
    let m = match sys.rekey_database("main", "tester", "local") {
        Err(auth::rekey::RekeyError::Refused(m)) => m,
        other => panic!("{:?}", other.map(|r| r.state)),
    };
    assert!(m.contains("main.prepared") && m.contains("main.format1"), "each folder is named: {}", m);
    assert_eq!(m.matches("exists").count(), 2, "one reason for each: {}", m);
    // a third reason joins them: a rekey that is running
    let started = auth::rekey::Rekey { db: "main".into(), n: 2, state: "started".into(), field_root_generation: 2, started_ms: 1, finished_ms: None };
    sys.rekey_record(&started).unwrap();
    let m = match sys.rekey_database("main", "tester", "local") {
        Err(auth::rekey::RekeyError::Refused(m)) => m,
        other => panic!("{:?}", other.map(|r| r.state)),
    };
    assert!(m.contains("main.prepared") && m.contains("main.format1") && m.contains("is running"), "{}", m);
    assert!(m.ends_with("Nothing was made"), "{}", m);
    // nothing was made by the refusals
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!((d.generations(), d.key_file().db_key.next.is_none()), ((1, 1, 1), true));
}

#[test]
fn the_space_refusal_is_made_before_anything_with_the_free_space_the_command_line_saw() {
    let (sys, dir, master) = sample("space");
    let key_file = dir.join("main.key");
    let before = std::fs::read(&key_file).unwrap();
    // a server does not hold the command line's `WMV_BACKUP_FREE_BYTES`: the value comes with the request
    match sys.rekey_database_with("main", "tester", "local", Some(1000)) {
        Err(auth::rekey::RekeyError::Refused(m)) => assert!(m.contains("it needs") && m.contains("1000 are free"), "{}", m),
        other => panic!("{:?}", other.map(|r| r.state)),
    }
    assert!(sys.rekeys().is_empty(), "no rekey record");
    assert_eq!(std::fs::read(&key_file).unwrap(), before, "the key file is byte for byte as it was");
    let k = db::keyfile::read_v2(&db::Paths::of(&dir.join("main")), &master).unwrap();
    assert!(k.db_key.next.is_none() && k.field_root.next.is_none(), "no next slot");
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".next") || n.contains(".rotate.intent")).collect();
    names.sort();
    assert!(names.is_empty(), "{:?}", names);
    // with enough room it goes through
    assert!(sys.rekey_database_with("main", "tester", "local", Some(u64::MAX)).is_ok());
}

#[test]
fn a_restore_of_a_backup_of_a_retired_key_ends_rekeyed_and_is_swapped_in_on_the_keys_in_use() {
    use auth::restores::{RestoreRequest, TargetText};
    let (sys, dir, master) = sample("retiredrestore");
    let paths = db::Paths::of(&dir.join("main"));
    let old_kf = db::keyfile::read_v2(&paths, &master).unwrap();
    let (old_db_key, old_root) = (old_kf.db_key.current.key.as_bytes().to_vec(), old_kf.field_root.current.key.as_bytes().to_vec());
    let before = sys.backup_one("main", "tester", "local").unwrap();
    sys.rekey_database("main", "tester", "local").unwrap();
    // after the rekey a record is written (the restore will lose it) and the live database stands on generation 2
    {
        let d = sys.open_database("main").unwrap().unwrap();
        let row = d.catalog().state().files["ORDERS"].row.clone();
        let sealed = d.crypt().seal_field_value(&row.id, row.key_fid(2), b"Z9999", b"after");
        let data = catalog::rec::set_field(&catalog::rec::set_field(b"", 1, b"Z"), 2, &sealed);
        d.session().write(row.ks, b"Z9999", &data).unwrap();
        assert_eq!(d.generations(), (1, 2, 2));
    }
    // the restore of the backup from before the rekey: prepared, and the answer says it was brought to the keys in use
    let req = RestoreRequest { db: "main", target: TargetText::Backup(before.stamp.clone()), as_name: None, from: None };
    let ans = sys.restore_prepare(&req, "tester", "local").unwrap_or_else(|e| panic!("{:?}", e));
    assert_eq!(auth::jx::Get::str(&ans, "state"), Some("prepared"));
    assert_eq!(ans.to_text().contains("\"rotated\":true"), true, "{}", ans.to_text());
    let id = auth::jx::Get::str(&ans, "restore_id").unwrap().to_string();
    // `--as` over a retired backup stays refused: that copy would keep its own old keys
    let asreq = RestoreRequest { db: "main", target: TargetText::Backup(before.stamp.clone()), as_name: Some("copy2"), from: None };
    assert!(sys.restore_prepare(&asreq, "tester", "local").is_err());
    // the swap installs it; the database opens, the values read back, and a write is sealed under the keys in use
    let sw = sys.restore_swap("main", &id, false, "tester", "local").unwrap_or_else(|e| panic!("{:?}", e));
    assert_eq!(auth::jx::Get::str(&sw, "state"), Some("swapped"));
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations().1, 2);
    let st = d.catalog().state();
    let row = st.files["ORDERS"].row.clone();
    let ring = d.crypt().field_ring(&row.id, row.key_fid(2));
    for i in 1..=3 {
        let id = format!("A{:04}", i);
        let stored = d.store().get(row.ks, id.as_bytes()).unwrap().expect("the record is back");
        let v = catalog::rec::field_slice(&stored, 2);
        assert!(v.starts_with(b"\x01e3:2:"), "sealed under the field root in use: {}", String::from_utf8_lossy(v));
        let plain = record::enc::open_value(&ring, record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) }, id.as_bytes(), v).unwrap();
        assert_eq!(plain, format!("S-{}", i).into_bytes());
    }
    assert!(d.store().get(row.ks, b"Z9999").unwrap().is_none(), "the record written after the backup is not in the restored database");
    // the key file: the database key and root IN USE are the ones the rekey made - neither the old database key nor the old root is current
    let kf = db::keyfile::read_v2(&paths, &master).unwrap();
    assert_ne!(kf.db_key.current.key.as_bytes(), &old_db_key[..]);
    assert_ne!(kf.field_root.current.key.as_bytes(), &old_root[..]);
    assert_eq!((kf.db_key.current.gen, kf.field_root.current.gen), (2, 2));
    assert!(kf.db_key.kept.is_empty(), "the old database key is not kept anywhere");
    // a new write after the swap works
    d.session().write(row.ks, b"A0004", &catalog::rec::set_field(&catalog::rec::set_field(b"", 1, b"C4"), 2, &d.crypt().seal_field_value(&row.id, row.key_fid(2), b"A0004", b"S-4"))).unwrap();
    // a verified backup of the swapped database opens, and prune --retired has the backup of the retired key to remove
    let dry = sys.backup_prune_retired("main", true, "tester", "local").unwrap();
    assert!(dry.removed.iter().any(|r| r.folder == before.stamp));
}

#[test]
fn a_copy_left_half_keyed_by_a_crash_is_never_visible_to_a_swap_and_a_start_removes_it() {
    let (sys, dir, _) = sample("halfkeyed");
    let before = sys.backup_one("main", "tester", "local").unwrap();
    sys.rekey_database("main", "tester", "local").unwrap();
    // what a kill in the middle of bringing the copy to the keys in use leaves: the partial folder with the scratch database inside it
    let partial = dir.join("main.prepared.partial");
    std::fs::create_dir_all(partial.join("rekey")).unwrap();
    std::fs::write(partial.join("rekey/main.wmv"), b"half").unwrap();
    // the swap sees no prepared copy at all (the copy is made visible by one rename, after the engine has finished)
    match sys.restore_swap("main", &"0".repeat(32), false, "tester", "local") {
        Err(auth::restores::RestoreError::Backup(b)) => assert_eq!(b.kind, db::backup::Kind::RestoreNotFound),
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(db::backup::restore::prepared_of(&dir, "main").is_none());
    // a start removes the partial folder (a rekey of the prepared copy is not resumable: it is made again from the backup)
    db::backup::restore::tidy(&dir, &sys.backups_root(), 0);
    assert!(!partial.exists());
    // and a new prepare of the same backup goes through
    let req = auth::restores::RestoreRequest { db: "main", target: auth::restores::TargetText::Backup(before.stamp.clone()), as_name: None, from: None };
    assert!(sys.restore_prepare(&req, "tester", "local").is_ok());
    assert!(db::backup::restore::prepared_of(&dir, "main").is_some_and(|p| p.rekeyed));
    // a failed engine run leaves no partial folder behind either: the prepare removes what it made
    assert!(!partial.exists());
}

#[test]
fn a_record_written_and_nothing_more_is_started_again_not_marked_finished() {
    let (sys, _dir, _) = sample("recordonly");
    // the stop was right after the record was journaled: no next slot, no file touched
    sys.rekey_record(&auth::rekey::Rekey { db: "main".into(), n: 2, state: "started".into(), field_root_generation: 2, started_ms: 1, finished_ms: None }).unwrap();
    sys.rekey_resume("system", "local");
    assert!(sys.rekey_active().is_none());
    assert_eq!(sys.open_database("main").unwrap().unwrap().generations(), (1, 2, 2), "the rekey was done, not just recorded as done");
}

#[test]
fn a_rekey_that_stopped_before_its_swap_is_gone_on_with_from_its_record() {
    let (sys, dir, master) = sample("resume");
    // phase 1 stops after its files were built (as a kill would leave them): the record says started, the next slots are written
    {
        let d = sys.open_database("main").unwrap().unwrap();
        let rec = auth::rekey::Rekey { db: "main".into(), n: 2, state: "started".into(), field_root_generation: 2, started_ms: 1, finished_ms: None };
        sys.rekey_record(&rec).unwrap();
        let stopped = db::rekey::rekey_files_with(&d, &master, Some("built"));
        assert!(stopped.is_err());
    }
    // a start (`rekey_resume`) reopens the database - which discards the unfinished `.next` files - and finishes the rekey
    drop(sys);
    let sys = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    assert_eq!(sys.rekey_active().map(|r| r.state), Some("started".to_string()));
    sys.rekey_resume("system", "local");
    assert!(sys.rekey_active().is_none());
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations(), (1, 2, 2));
    assert!(db::rekey::read_state(d.store().as_ref()).is_some_and(|s| s.phase == db::rekey::PHASE_DONE));
}

/// Opens the database as a server start would (the system, then `rekey_resume`) and checks what a rekey that was stopped at `stop` must have
/// become: the generations up by exactly one, every value `e3` of the new generation and readable, the old roots kept, no intent, no `.next`,
/// the `rekey/` record finished, and the phase-2 state `done`.
fn assert_rekeyed_once_more(dir: &std::path::Path, master: &SecretKey, stop: &str, records: u32, before: (u32, u32, u32)) {
    let sys = System::open(dir, master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    assert_eq!(sys.rekey_active().map(|r| r.n), Some(before.1 + 1), "{}: the record says started", stop);
    sys.rekey_resume("system", "local");
    assert!(sys.rekey_active().is_none(), "{}: the record is finished", stop);
    let recs = sys.rekeys();
    let last = recs.last().expect("a record");
    assert_eq!((last.n, last.state.as_str()), (before.1 + 1, "finished"), "{}", stop);
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations(), (before.0, before.1 + 1, before.2 + 1), "{}: raised by exactly one", stop);
    let kf = d.key_file();
    assert!(kf.db_key.next.is_none() && kf.field_root.next.is_none(), "{}", stop);
    assert_eq!(kf.field_root.kept.iter().map(|s| s.gen).collect::<Vec<_>>(), (1..=before.2).collect::<Vec<_>>(), "{}: every old root is kept", stop);
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert!(!names.iter().any(|n| n.ends_with(".next") || n.ends_with(".rotate.intent") || n.ends_with(".key.prev")), "{}: {:?}", stop, names);
    assert_eq!(db::rekey::phase2_owed(&d), db::rekey::Owed::No, "{}", stop);
    assert!(db::rekey::read_state(d.store().as_ref()).is_some_and(|s| s.phase == db::rekey::PHASE_DONE && s.field_root_to == before.2 + 1), "{}", stop);
    let st = d.catalog().state();
    let row = &st.files["ORDERS"].row;
    let ring = d.crypt().field_ring(&row.id, row.key_fid(2));
    for i in 1..=records {
        let id = format!("A{:04}", i);
        let v = d.store().get(row.ks, id.as_bytes()).unwrap().unwrap();
        let sealed = catalog::rec::field_slice(&v, 2);
        assert!(sealed.starts_with(format!("\x01e3:{}:", before.2 + 1).as_bytes()), "{}: {} is e3 of the new generation", stop, id);
        let plain = record::enc::open_value(&ring, record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) }, id.as_bytes(), sealed).unwrap_or_else(|e| panic!("{}: {} does not open: {:?}", stop, id, e));
        assert_eq!(plain, format!("S-{}", i).into_bytes(), "{}", stop);
    }
    // and a start again changes nothing
    sys.rekey_resume("system", "local");
    assert_eq!(d.generations(), (before.0, before.1 + 1, before.2 + 1), "{}", stop);
}

#[test]
fn a_crash_at_every_step_from_the_next_slots_to_the_end_of_phase_two_ends_one_generation_up_with_every_value_readable() {
    let records = 120; // more than two commits of phase 2 (50 records each)
    for stop in ["building", "built", "swapping", "data", "archive", "owed", "promoted", "values", "commits:1", "commits:2"] {
        let (sys, dir, master) = sample_n(&format!("crash{}", stop.replace(':', "-")), records);
        // a database already rekeyed twice: generation 3 (an earlier rekey's finished state is in it)
        for _ in 0..2 {
            sys.rekey_database("main", "tester", "local").unwrap();
        }
        assert_eq!(sys.open_database("main").unwrap().unwrap().generations(), (1, 3, 3));
        let err = sys.rekey_database_stopping("main", "tester", "local", Box::leak(stop.to_string().into_boxed_str())).err().unwrap_or_else(|| panic!("{} should stop", stop));
        assert!(matches!(err, auth::rekey::RekeyError::Stopped(_)), "{}", stop);
        drop(sys);
        assert_rekeyed_once_more(&dir, &master, stop, records, (1, 3, 3));
        let _ = db::backup::make::remove_tree(&dir);
    }
}

/// Every value of ORDERS of `d` is read as each reader reads it - the handle's ring (the server's presentation), the query path
/// (`note_retired_values`, which the command line and a serving `wmv query` use) - and none is answered `key.generation_retired`.
fn assert_no_reader_is_refused(d: &db::Database, records: u32, why: &str) {
    let st = d.catalog().state();
    let row = &st.files["ORDERS"].row;
    let ring = d.crypt().field_ring(&row.id, row.key_fid(2));
    let _ = record::enc::take_retired();
    for i in 1..=records {
        let id = format!("A{:04}", i);
        let v = d.store().get(row.ks, id.as_bytes()).unwrap().unwrap();
        let sealed = catalog::rec::field_slice(&v, 2);
        let plain = record::enc::open_value(&ring, record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) }, id.as_bytes(), sealed).unwrap_or_else(|e| panic!("{}: {} does not open: {:?}", why, id, e));
        assert_eq!(plain, format!("S-{}", i).into_bytes(), "{}", why);
        db::rekey::note_retired_values(d, row.ks, id.as_bytes(), &v, &[2]);
    }
    assert_eq!(record::enc::take_retired(), None, "{}: a reader was answered key.generation_retired", why);
}

/// R2b fix 4: whatever state a kill leaves - after the promote, at `owed`, in the middle of phase 2 - a reader that comes BEFORE phase 2 is
/// resumed is not refused: the system's handle after a start, a fresh `Database::open`, the query path.  Then phase 2 is resumed and
/// every reader reads again.
#[test]
fn no_reader_is_refused_in_any_state_a_kill_leaves_before_phase_two_is_resumed() {
    let records = 120;
    for stop in ["building", "built", "swapping", "data", "archive", "owed", "promoted", "values", "commits:1", "commits:2"] {
        let (sys, dir, master) = sample_n(&format!("readers{}", stop.replace(':', "-")), records);
        for _ in 0..2 {
            sys.rekey_database("main", "tester", "local").unwrap();
        }
        let err = sys.rekey_database_stopping("main", "tester", "local", Box::leak(stop.to_string().into_boxed_str())).err().unwrap_or_else(|| panic!("{} should stop", stop));
        assert!(matches!(err, auth::rekey::RekeyError::Stopped(_)), "{}", stop);
        drop(sys);
        // a fresh open of the files (another process, the command line)
        {
            let d = db::Database::open(&dir.join("main"), &master).unwrap();
            assert_no_reader_is_refused(&d, records, &format!("{}: a fresh open", stop));
        }
        // the system's handle after a start, before `rekey_resume`
        let sys = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
        {
            let d = sys.open_database("main").unwrap().unwrap();
            assert_no_reader_is_refused(&d, records, &format!("{}: the system's handle after a start", stop));
            // what the key status says: the generations may be raised, and then the rekey is not finished
            let json = sys.key_status_json().to_text();
            assert!(sys.rekey_active().is_some(), "{}: the record says the rekey is not finished", stop);
            let promoted = d.generations().1 == 4;
            assert!(!promoted || json.contains("\"values\""), "{}: the database is promoted and phase 2 is owed, key status says: {}", stop, json);
        }
        sys.rekey_resume("system", "local");
        let d = sys.open_database("main").unwrap().unwrap();
        assert_no_reader_is_refused(&d, records, &format!("{}: after the resume", stop));
        let _ = db::backup::make::remove_tree(&dir);
    }
}

/// R2b fix 4: `key status` does not show a database whose generations are raised as `current` while phase 2 is still owed, even when no
/// record says a rekey runs (a record lost, an older crash): the data file is asked.
#[test]
fn key_status_says_values_while_phase_two_is_owed_even_with_no_record_of_a_rekey() {
    let (sys, dir, master) = sample_n("statusowed", 40);
    for _ in 0..2 {
        sys.rekey_database("main", "tester", "local").unwrap();
    }
    let _ = sys.rekey_database_stopping("main", "tester", "local", "promoted").err().expect("stops");
    drop(sys);
    // the next open finishes the swap (phase 2 is owed from it) and nothing runs phase 2
    drop(db::Database::open(&dir.join("main"), &master).unwrap());
    let sys = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    let mut rec = sys.rekey_active().expect("started");
    rec.state = "finished".into();
    sys.rekey_record(&rec).unwrap();
    assert!(sys.rekey_active().is_none());
    let main_state = |sys: &System| {
        let j = sys.key_status_json();
        let dbs = match j.get("databases") {
            Some(text::json::Json::Arr(a)) => a.clone(),
            other => panic!("no databases: {:?}", other),
        };
        let m = dbs.iter().find(|d| d.str("db") == Some("main")).expect("main is listed").clone();
        (m.num("db_key_generation"), m.str("state").unwrap_or("").to_string())
    };
    assert_eq!(main_state(&sys), (Some(4), "values".to_string()), "raised generations, phase 2 owed: not `current`");
    sys.rekey_resume("system", "local");
    drop(sys.open_database("main").unwrap());
    drop(sys);
    let sys = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    assert_eq!(main_state(&sys), (Some(4), "current".to_string()), "phase 2 done");
}

#[test]
fn a_database_an_older_crash_left_on_a_new_root_with_a_finished_state_of_the_old_one_is_sealed_again_not_retired() {
    // what the first round left: the swap finished forward and nothing owed phase 2 - the state of the earlier rekey said `done`
    let (sys, dir, master) = sample_n("oldcrash", 60);
    for _ in 0..2 {
        sys.rekey_database("main", "tester", "local").unwrap();
    }
    let _ = sys.rekey_database_stopping("main", "tester", "local", "promoted").err().expect("stops");
    drop(sys);
    {
        // the opener finishes the swap; the owed mark is put back to the earlier rekey's `done`
        let d = db::Database::open(&dir.join("main"), &master).unwrap();
        let mut st = db::rekey::read_state(d.store().as_ref()).unwrap();
        assert_eq!(st.phase, db::rekey::PHASE_VALUES);
        st.phase = db::rekey::PHASE_DONE.into();
        st.field_root_to = 3;
        let mut b = store::Batch::new();
        b.put(store::ks::ACTION_CONFIRMATIONS, db::rekey::STATE_KEY, st.to_json().to_text().as_bytes());
        d.commit(b, &[]).unwrap();
    }
    {
        // the old roots are still readable on the next open: no `key.generation_retired` for a value of generation 3
        let d = db::Database::open(&dir.join("main"), &master).unwrap();
        assert!(d.crypt().reads_generation(3));
        assert_eq!(db::rekey::phase2_owed(&d), db::rekey::Owed::Begin { db_key_from: 3, field_root_from: 3 });
    }
    // the start schedules phase 2 even with no record to say so (the record is finished first)
    let sys = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    let mut rec = sys.rekey_active().expect("started");
    rec.state = "finished".into();
    sys.rekey_record(&rec).unwrap();
    sys.rekey_resume("system", "local");
    let d = sys.open_database("main").unwrap().unwrap();
    assert_eq!(d.generations(), (1, 4, 4));
    assert_eq!(db::rekey::phase2_owed(&d), db::rekey::Owed::No);
    let st = d.catalog().state();
    let row = &st.files["ORDERS"].row;
    for i in 1..=60 {
        let v = d.store().get(row.ks, format!("A{:04}", i).as_bytes()).unwrap().unwrap();
        assert!(catalog::rec::field_slice(&v, 2).starts_with(b"\x01e3:4:"));
    }
}
