// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Backups, stage 3, at the level of one database: preparing a restore (every mode), the copy `--as`, the swap and the
//! line it starts, the journal of a swap that stopped half way, a prepared copy's expiry.  Scratch directories only.

use crypto::SecretKey;
use db::backup::list;
use db::backup::make::{backup_now, Options};
use db::backup::restore::{self, Request, Target};
use db::backup::swap::{self, SwapRequest};
use db::backup::Kind;
use db::Database;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use store::Reader;

static N: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf, PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let p = std::env::temp_dir().join(format!("wmv-rs-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p).unwrap();
        let b = p.join("backups");
        TempDir(p, b)
    }
    fn base(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn backups(&self) -> &Path {
        &self.1
    }
}

/// The refusal of a swap (a `Database` has no `Debug`, so `unwrap_err` cannot be used).
fn refusal<T>(r: Result<T, db::backup::BackupError>) -> db::backup::BackupError {
    match r {
        Err(e) => e,
        Ok(_) => panic!("expected a refusal"),
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = db::backup::make::remove_tree(&self.0);
    }
}

fn master() -> SecretKey {
    SecretKey::from_bytes(&[22; 32])
}

fn write(db: &Database, id: &str, text: &str) {
    let mut s = db.session();
    s.write(40, id.as_bytes(), text.as_bytes()).unwrap();
}

fn read(db: &Database, id: &str) -> Option<Vec<u8>> {
    db.store().get(40, id.as_bytes()).unwrap()
}

/// 2025-11-25 00:00:00 UTC, plus `h` hours.
fn at(h: u64) -> u64 {
    (20_417 * 86_400 + h * 3600) * 1000
}

fn pos(db: &Database) -> u64 {
    db.journals().archive.last_seq()
}

fn request<'a>(d: &'a TempDir, backups: &'a Path, name: &'a str, target: Target, live: Option<&'a Database>, master: &'a SecretKey) -> Request<'a> {
    Request { data_dir: &d.0, root: backups, lock_root: backups, name, target, as_name: None, master, master_gen: 1, live, now_ms: db::backup::names::ms_now() }
}

fn swap_request<'a>(d: &'a TempDir, backups: &'a Path, name: &'a str, id: &'a str, live: &'a Database, master: &'a SecretKey) -> SwapRequest<'a> {
    SwapRequest { data_dir: &d.0, lock_root: backups, name, restore_id: id, exactly: false, master, now_ms: db::backup::names::ms_now(), live, stop_after: None }
}

/// A database `crm` with r0..r4 backed up (stamp at(3)), then four more writes.  Returns the database and the position
/// of the backup.
fn sample(d: &TempDir) -> (Database, u64) {
    sample_named(d, "crm")
}

fn sample_named(d: &TempDir, name: &str) -> (Database, u64) {
    let m = master();
    let db = Database::create(&d.base(name), &m).unwrap();
    for i in 0..5 {
        write(&db, &format!("r{}", i), &format!("first {}", i));
    }
    let mut s = db.session();
    assert_eq!(s.next_sequence(b"inv").unwrap(), 1);
    drop(s);
    backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(3)), ..Options::default() }).unwrap();
    let p = pos(&db);
    for i in 5..9 {
        write(&db, &format!("r{}", i), &format!("later {}", i));
    }
    let mut s = db.session();
    s.next_sequence(b"inv").unwrap();
    s.next_sequence(b"inv").unwrap();
    (db, p)
}

#[test]
fn a_prepared_copy_holds_the_database_as_it_was_before_the_transaction_asked_for() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample(&d);
    // two of the four later writes (each is one frame) are before the transaction asked for
    let prepared = restore::prepare(&request(&d, &d.backups(), "crm", Target::Before(p + 3), Some(&db), &m)).unwrap();
    assert_eq!((prepared.last_transaction, prepared.backup.as_str(), prepared.db.as_str()), (p + 2, "20251125-030000", "crm"));
    assert_eq!(prepared.lost_after, pos(&db) - (p + 2));
    assert!(prepared.restore_id.as_deref().is_some_and(restore::valid_restore_id) && prepared.expires_ms.is_some() && prepared.replaced.is_none());
    assert_eq!((prepared.ledger.count, prepared.ledger.applied, prepared.ledger.head.clone()), (0, 0, None));
    // the copy is a folder beside the live files and holds the data and the archive, 0700 / 0600
    let dir = d.0.join("crm.prepared");
    let mut files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, vec!["PREPARED", "crm.wal-archive", "crm.wmv"]);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(dir.join("crm.wmv")).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!d.0.join("crm.prepared.partial").exists());
    // what the copy holds: the first five and the first two of the later ones, none of the others
    let key = db.key_file().db_key.key().clone();
    let st = store::SqlStore::open(&dir.join("crm.wmv"), Some(&key)).unwrap();
    assert!(st.get(40, b"r4").unwrap().is_some() && st.get(40, b"r6").unwrap().is_some());
    assert!(st.get(40, b"r7").unwrap().is_none() && st.get(40, b"r8").unwrap().is_none());
    drop(st);
    // the live database was not touched
    assert!(read(&db, "r8").is_some());
    // one prepared copy per database: a second replaces the first and says so
    let second = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m)).unwrap();
    assert_eq!(second.replaced, prepared.restore_id);
    assert_eq!(second.last_transaction, pos(&db));
    assert_eq!(restore::prepared_of(&d.0, "crm").unwrap().restore_id, second.restore_id.unwrap());
}

#[test]
fn a_restore_to_the_backup_alone_and_to_a_moment_between_two_commits() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample(&d);
    let alone = restore::prepare(&request(&d, &d.backups(), "crm", Target::Backup("20251125-030000".into()), Some(&db), &m)).unwrap();
    assert_eq!((alone.last_transaction, alone.instant_ms), (p, at(3)));
    // a moment between two commits: the first holds, the second does not
    write(&db, "t1", "before the moment");
    std::thread::sleep(std::time::Duration::from_millis(30));
    let moment = db::backup::names::ms_now();
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&db, "t2", "after the moment");
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Time(moment), Some(&db), &m)).unwrap();
    assert!(r.instant_ms <= moment && r.instant_ms > at(3), "{}", r.instant_ms);
    let key = db.key_file().db_key.key().clone();
    let st = store::SqlStore::open(&d.0.join("crm.prepared").join("crm.wmv"), Some(&key)).unwrap();
    assert!(st.get(40, b"t1").unwrap().is_some());
    assert!(st.get(40, b"t2").unwrap().is_none());
    drop(st);
    // before the oldest backup, in the future, and transaction 0 are time_range refusals that name the backups
    for t in [Target::Time(at(1)), Target::Time(db::backup::names::ms_now() + 3_600_000), Target::Before(0), Target::Before(1)] {
        let e = restore::prepare(&request(&d, &d.backups(), "crm", t.clone(), Some(&db), &m)).unwrap_err();
        assert_eq!(e.kind, Kind::TimeRange, "{:?}: {}", t, e);
    }
    let e = restore::prepare(&request(&d, &d.backups(), "crm", Target::Time(at(1)), Some(&db), &m)).unwrap_err();
    assert!(e.message.contains("20251125-030000") && e.message.contains("backup list"), "{}", e);
    // an unknown stamp is not found
    let e = restore::prepare(&request(&d, &d.backups(), "crm", Target::Backup("20990101-000000".into()), Some(&db), &m)).unwrap_err();
    assert_eq!(e.kind, Kind::NotFound);
}

#[test]
fn a_restore_across_a_cut_archive_names_the_missing_range() {
    let d = TempDir::new();
    let m = master();
    let (db, p1) = sample(&d);
    backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(5)), ..Options::default() }).unwrap();
    let p2 = pos(&db);
    write(&db, "x", "after the second backup");
    // the second backup is lost and the live archive was cut to its position
    db.journals().archive.cut_to(p2).unwrap();
    db::backup::make::remove_tree(&d.backups().join("crm").join("20251125-050000")).unwrap();
    let e = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m)).unwrap_err();
    assert_eq!(e.kind, Kind::Gap { from: p1 + 1, to: p2 }, "{}", e);
    // the backup alone needs no frames
    assert!(restore::prepare(&request(&d, &d.backups(), "crm", Target::Backup("20251125-030000".into()), Some(&db), &m)).is_ok());
}

#[test]
fn a_restore_gathers_the_frames_of_later_backups_and_the_live_archive() {
    let d = TempDir::new();
    let m = master();
    let (db, _p1) = sample(&d);
    backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(5)), ..Options::default() }).unwrap();
    write(&db, "x", "after the second backup");
    // restore to the position before the second backup: the base is the first and the frames come from the second's segment
    let target = pos(&db) - 1;
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Before(target), Some(&db), &m)).unwrap();
    assert_eq!((r.backup.as_str(), r.last_transaction), ("20251125-030000", target - 1));
    // latest takes everything, base the newest backup, the live frame after it
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m)).unwrap();
    assert_eq!((r.backup.as_str(), r.last_transaction), ("20251125-050000", pos(&db)));
    // with no live database (the live archive is gone) latest is the newest backup's own position
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, None, &m)).unwrap();
    assert_eq!((r.backup.as_str(), r.last_transaction, r.lost_after), ("20251125-050000", pos(&db) - 1, 0));
}

#[test]
fn a_copy_made_with_as_is_a_database_of_its_own_with_a_new_audit_journal() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample(&d);
    let mut req = request(&d, &d.backups(), "crm", Target::Before(p + 3), Some(&db), &m);
    req.as_name = Some("copy");
    let c = restore::prepare(&req).unwrap();
    assert_eq!((c.as_name.as_deref(), c.restore_id.clone(), c.expires_ms, c.last_transaction), (Some("copy"), None, None, p + 2));
    for ext in ["wmv", "key", "audit", "wal-archive"] {
        assert!(d.0.join(format!("copy.{}", ext)).exists(), "{}", ext);
    }
    assert!(!d.0.join("copy.prepared").exists() && !d.0.join("copy.prepared.partial").exists());
    let copy = Database::open(&d.base("copy"), &m).unwrap();
    assert_eq!(copy.db_id(), db.db_id());
    assert!(read(&copy, "r6").is_some() && read(&copy, "r7").is_none());
    // its own audit journal begins with the entry that names the source
    let first = copy.journals().audit.entries(0, 10).unwrap();
    assert!(first.iter().any(|(_, e)| String::from_utf8_lossy(e.after.as_deref().unwrap_or_default()).contains("backup.restore_origin")));
    assert!(copy.verify_audit().is_ok());
    // an existing name is refused, naming nothing is made
    let e = restore::prepare(&req).unwrap_err();
    assert_eq!(e.kind, Kind::Exists);
    // a name that could be taken for a folder WebMV makes is refused
    for bad in ["x.prepared", "x.before-restore-20251125-030000", "system"] {
        let mut r2 = request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m);
        r2.as_name = Some(bad);
        assert_eq!(restore::prepare(&r2).unwrap_err().kind, Kind::Refused, "{}", bad);
    }
    // the copy keeps working as a database (a backup of it)
    write(&copy, "n", "new");
    backup_now(&d.backups(), &copy, &m, &Options::default()).unwrap();
    // a copy made from a folder of backups carried elsewhere (`--from`) needs no live database
    let carried = d.0.join("carried");
    std::fs::create_dir_all(&carried).unwrap();
    copy_tree(&d.backups().join("crm"), &carried.join("crm"));
    let mut r3 = request(&d, &carried, "crm", Target::Latest, None, &m);
    r3.as_name = Some("far");
    r3.lock_root = &d.0;
    let f = restore::prepare(&r3).unwrap();
    assert_eq!(f.as_name.as_deref(), Some("far"));
    assert!(Database::open(&d.base("far"), &m).is_ok());
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
            let mut perm = std::fs::metadata(&t).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o600);
            std::fs::set_permissions(&t, perm).unwrap();
        }
    }
}

#[test]
fn a_swap_puts_the_prepared_copy_in_place_keeps_the_old_data_and_starts_a_new_line() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample(&d);
    // a backup of the abandoned tail
    backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(5)), ..Options::default() }).unwrap();
    let p_tail = pos(&db);
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Before(p + 3), Some(&db), &m)).unwrap();
    let id = r.restore_id.clone().unwrap();
    // wrong id, wrong database
    assert_eq!(refusal(swap::swap(&swap_request(&d, d.backups(), "crm", &"0".repeat(32), &db, &m))).kind, Kind::RestoreNotFound);
    assert_eq!(refusal(swap::swap(&swap_request(&d, d.backups(), "crm", "no-such-id", &db, &m))).kind, Kind::RestoreNotFound);
    let (s, newdb) = swap::swap(&swap_request(&d, &d.backups(), "crm", &id, &db, &m)).unwrap();
    assert_eq!((s.restore_id.as_str(), s.last_transaction, s.abandoned_position, s.lost_after), (id.as_str(), p + 2, p_tail, p_tail - (p + 2)));
    assert_eq!((s.line.number, s.line.parent, s.line.fork_position), (1, Some(0), Some(p + 2)));
    assert!(s.kept.starts_with("crm.before-restore-"));
    // the data is the restored data
    assert!(read(&newdb, "r6").is_some() && read(&newdb, "r7").is_none());
    // (the swap's own commits - the raised sequence and the quiet start - follow the restored frames)
    assert!(pos(&newdb) >= p + 2 && newdb.journals().archive.hash_of(p + 2).unwrap().is_some());
    // the old data is kept, read only, with its key file, and holds the abandoned tail
    let kept = d.0.join(&s.kept);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o500);
    let mut files: Vec<String> = std::fs::read_dir(&kept).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, vec!["crm.key", "crm.wal-archive", "crm.wmv"]);
    for f in &files {
        assert_eq!(std::fs::metadata(kept.join(f)).unwrap().permissions().mode() & 0o777, 0o400, "{}", f);
    }
    let kept_archive = journal::archive::Archive::open_read_only(&kept.join("crm.wal-archive"), newdb.key_file().db_key.key()).unwrap();
    assert_eq!(kept_archive.last_seq(), p_tail);
    // the old handle can write nothing more, into anything
    let mut b = store::Batch::new();
    b.put(store::ks::DB_SETTINGS, b"settings", br#"{"tfmd":"settings/1","scope":"database","overrides":{"apps_enabled":true}}"#);
    assert!(db.commit(b, &[]).is_err());
    assert!(db.session().write(40, b"late2", b"x").is_err());
    // nothing is left of the swap beside the database, and the prepared copy is gone
    for leftover in ["crm.swap.intent", "crm.prepared", "crm.prepared.partial", "crm.lock.tmp"] {
        assert!(!d.0.join(leftover).exists(), "{}", leftover);
    }
    // the line is kept, the database starts quiet, and the audit holds the fork and still verifies
    assert_eq!((newdb.line().number, newdb.line().parent, newdb.line().fork_position), (1, Some(0), Some(p + 2)));
    let overrides = settings::Overrides::decode(settings::Scope::Database, &newdb.store().get(store::ks::DB_SETTINGS, settings::KEY).unwrap().unwrap()).unwrap();
    assert_eq!(overrides.get("jobs_paused"), Some(&settings::Value::Bool(true)));
    assert!(newdb.verify_audit().is_ok());
    let entries = newdb.journals().audit.entries(0, 1000).unwrap();
    let fork = entries.iter().filter(|(_, e)| String::from_utf8_lossy(e.after.as_deref().unwrap_or_default()).contains("backup.restore_fork")).count();
    assert_eq!(fork, 1);
    // the sequence is raised to the live value: a number is never given twice
    assert_eq!(newdb.store().get(store::ks::SEQUENCES, b"inv").unwrap().map(|v| u64::from_be_bytes(v.try_into().unwrap())), Some(3));
    // a backup of the new line: line 1, parent 0; the old backup before the fork stays an ancestor and the one of the tail is abandoned
    let nb = backup_now(&d.backups(), &newdb, &m, &Options { now_ms: Some(at(7)), ..Options::default() }).unwrap();
    assert_eq!(nb.line, 1);
    let l = list::of_database(&d.backups(), "crm", Some(&m));
    let state = |stamp: &str| l.iter().find(|e| e.stamp == stamp).map(|e| (e.manifest.line, e.abandoned)).unwrap();
    assert_eq!(state("20251125-030000"), (0, false));
    assert_eq!(state("20251125-050000"), (0, true));
    assert_eq!(state("20251125-070000"), (1, false));
    assert_eq!(list::newest_verified(&d.backups(), "crm", Some(&m)).unwrap().stamp, "20251125-070000");
    // a restore on the new line does not use the abandoned backup
    let e = restore::prepare(&request(&d, &d.backups(), "crm", Target::Backup("20251125-050000".into()), Some(&newdb), &m)).unwrap_err();
    assert_eq!(e.kind, Kind::NotFound);
    // a later swap takes the next number, never a used one
    write(&newdb, "n1", "on line one");
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Backup("20251125-030000".into()), Some(&newdb), &m)).unwrap();
    let (s2, again) = swap::swap(&swap_request(&d, &d.backups(), "crm", r.restore_id.as_deref().unwrap(), &newdb, &m)).unwrap();
    assert_eq!((s2.line.number, s2.line.parent), (2, Some(0)));
    assert!(read(&again, "n1").is_none() && read(&again, "r4").is_some());
    // closing and opening again finds a database with nothing pending
    drop(again);
    drop(newdb);
    drop(db);
    let reopened = Database::open(&d.base("crm"), &m).unwrap();
    assert_eq!(reopened.line().number, 2);
    assert!(reopened.verify_audit().is_ok());
    assert!(swap::take_recovered_for("crm").is_empty());
}

#[test]
fn a_swap_with_exactly_leaves_the_sequences_as_restored() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample(&d);
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Before(p + 2), Some(&db), &m)).unwrap();
    let mut req = swap_request(&d, &d.backups(), "crm", r.restore_id.as_deref().unwrap(), &db, &m);
    req.exactly = true;
    let (_, newdb) = swap::swap(&req).unwrap();
    assert_eq!(newdb.store().get(store::ks::SEQUENCES, b"inv").unwrap().map(|v| u64::from_be_bytes(v.try_into().unwrap())), Some(1));
}

#[test]
fn a_swap_that_stopped_before_the_files_were_replaced_is_undone_at_the_next_open() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample_named(&d, "undo");
    let r = restore::prepare(&request(&d, &d.backups(), "undo", Target::Before(p + 3), Some(&db), &m)).unwrap();
    let mut req = swap_request(&d, &d.backups(), "undo", r.restore_id.as_deref().unwrap(), &db, &m);
    req.stop_after = Some("closed");
    assert!(swap::swap(&req).is_err());
    // the journal record and the kept folder are there, the live files are the old ones
    assert!(d.0.join("undo.swap.intent").exists());
    drop(db);
    let again = Database::open(&d.base("undo"), &m).unwrap();
    assert!(read(&again, "r8").is_some(), "the old data is still the database");
    assert!(!d.0.join("undo.swap.intent").exists());
    assert!(std::fs::read_dir(&d.0).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("before-restore")));
    assert!(d.0.join("undo.prepared").join("undo.wmv").exists(), "the prepared copy stays for another try");
    let rec = swap::take_recovered_for("undo");
    assert_eq!(rec.len(), 1, "{:?}", rec);
    assert_eq!((rec[0].outcome, rec[0].restore_id.as_str()), ("undone", r.restore_id.as_deref().unwrap()));
    assert_eq!(again.line().number, 0);
    // and the swap can be made again
    let (s, _) = swap::swap(&swap_request(&d, &d.backups(), "undo", r.restore_id.as_deref().unwrap(), &again, &m)).unwrap();
    assert_eq!(s.line.number, 1);
}

#[test]
fn a_swap_that_stopped_between_the_two_renames_is_finished_at_the_next_open() {
    let d = TempDir::new();
    let m = master();
    let (db, p) = sample_named(&d, "fin");
    let r = restore::prepare(&request(&d, &d.backups(), "fin", Target::Before(p + 3), Some(&db), &m)).unwrap();
    let mut req = swap_request(&d, &d.backups(), "fin", r.restore_id.as_deref().unwrap(), &db, &m);
    req.stop_after = Some("data");
    assert!(swap::swap(&req).is_err());
    drop(db);
    let done = Database::open(&d.base("fin"), &m).unwrap();
    // the new database: restored data, the fork in the audit, line 1, quiet, nothing pending
    assert!(read(&done, "r6").is_some() && read(&done, "r7").is_none());
    assert_eq!(done.line().number, 1);
    assert!(pos(&done) >= p + 2);
    assert!(done.journals().archive.hash_of(p + 2).unwrap().is_some());
    assert!(done.verify_audit().is_ok());
    for leftover in ["fin.swap.intent", "fin.prepared"] {
        assert!(!d.0.join(leftover).exists(), "{}", leftover);
    }
    assert!(std::fs::read_dir(&d.0).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("fin.before-restore-") && !e.file_name().to_string_lossy().ends_with(".partial")));
    let rec = swap::take_recovered_for("fin");
    assert_eq!(rec.len(), 1, "{:?}", rec);
    assert_eq!(rec[0].outcome, "finished");
    // once more: nothing happens a second time
    drop(done);
    let again = Database::open(&d.base("fin"), &m).unwrap();
    assert_eq!(again.journals().audit.entries(0, 1000).unwrap().iter().filter(|(_, e)| String::from_utf8_lossy(e.after.as_deref().unwrap_or_default()).contains("backup.restore_fork")).count(), 1);
    assert!(swap::take_recovered_for("fin").is_empty());
}

#[test]
fn a_prepared_copy_expires_after_24_hours_and_a_swap_of_it_is_refused() {
    let d = TempDir::new();
    let m = master();
    let (db, _p) = sample(&d);
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m)).unwrap();
    let id = r.restore_id.clone().unwrap();
    let expires = r.expires_ms.unwrap();
    assert_eq!(expires - restore::prepared_of(&d.0, "crm").unwrap().created_ms, restore::EXPIRES_AFTER_MS);
    // not yet: nothing is removed
    assert!(restore::tidy(&d.0, d.backups(), expires - 1000).is_empty());
    assert!(d.0.join("crm.prepared").exists());
    // a swap after the expiry is refused and removes the copy
    let mut req = swap_request(&d, &d.backups(), "crm", &id, &db, &m);
    req.now_ms = expires + 1;
    assert_eq!(refusal(swap::swap(&req)).kind, Kind::RestoreExpired);
    assert!(!d.0.join("crm.prepared").exists());
    // a start removes an expired copy and one that was being made
    let r = restore::prepare(&request(&d, &d.backups(), "crm", Target::Latest, Some(&db), &m)).unwrap();
    std::fs::create_dir_all(d.0.join("crm.prepared.partial")).unwrap();
    let gone = restore::tidy(&d.0, d.backups(), r.expires_ms.unwrap() + 1);
    assert_eq!(gone, vec![("crm".to_string(), r.restore_id.unwrap())]);
    assert!(!d.0.join("crm.prepared").exists() && !d.0.join("crm.prepared.partial").exists());
}

#[test]
fn a_backup_made_under_another_master_key_is_refused_naming_its_id_unless_it_is_open() {
    let d = TempDir::new();
    let m = master();
    let other = SecretKey::from_bytes(&[99; 32]);
    let db = Database::create(&d.base("crm"), &m).unwrap();
    write(&db, "a", "1");
    backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(1)), ..Options::default() }).unwrap();
    let want_id = db::keyfile::fingerprint_text(&db::keyfile::fingerprint(&m));
    // read on a machine whose master key is another: sealed, so refused, and the answer names the key the backup needs
    let mut r = request(&d, d.backups(), "crm", Target::Latest, None, &other);
    r.as_name = Some("far");
    let e = restore::prepare(&r).unwrap_err();
    assert_eq!(e.kind, Kind::MasterKey { id: want_id.clone() }, "{}", e);
    assert!(e.message.contains(&want_id), "{}", e);
    assert!(!d.0.join("far.wmv").exists() && !d.0.join("far.prepared.partial").exists());
    // an open backup holds the key in the clear: the same machine-less restore works, and the copy opens with ITS master key
    write(&db, "b", "2");
    backup_now(&d.backups(), &db, &m, &Options { open: true, now_ms: Some(at(2)), ..Options::default() }).unwrap();
    let mut r = request(&d, d.backups(), "crm", Target::Latest, None, &other);
    r.as_name = Some("far");
    let c = restore::prepare(&r).unwrap();
    assert_eq!(c.backup, "20251125-020000");
    let far = Database::open(&d.base("far"), &other).unwrap();
    assert!(read(&far, "b").is_some());
    assert_eq!(far.db_id(), db.db_id());
    // the encrypted fields of the copy read the same: its field root is the original's
    assert_eq!(far.key_file().field_root.key().as_bytes(), db.key_file().field_root.key().as_bytes());
    // the sealed backup among them is still refused when it is asked for by name, naming the key
    let mut r = request(&d, d.backups(), "crm", Target::Backup("20251125-010000".into()), None, &other);
    r.as_name = Some("far2");
    assert_eq!(restore::prepare(&r).unwrap_err().kind, Kind::MasterKey { id: want_id });
    assert!(!d.0.join("far2.wmv").exists());
}

#[test]
fn the_manifest_of_a_backup_carries_the_line_the_database_stands_on() {
    let d = TempDir::new();
    let m = master();
    let db = Database::create(&d.base("crm"), &m).unwrap();
    write(&db, "a", "1");
    let b0 = backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(1)), ..Options::default() }).unwrap();
    assert_eq!(b0.line, 0);
    db::backup::line::write(&d.base("crm"), &db::backup::line::Line { number: 4, parent: Some(2), fork_position: Some(7) }).unwrap();
    let b1 = backup_now(&d.backups(), &db, &m, &Options { now_ms: Some(at(2)), ..Options::default() }).unwrap();
    assert_eq!(b1.line, 4);
    let e = list::of_database(&d.backups(), "crm", Some(&m)).into_iter().find(|e| e.stamp == b1.stamp).unwrap();
    assert_eq!((e.manifest.line, e.manifest.parent_line, e.manifest.fork_position), (4, Some(2), Some(7)));
}
