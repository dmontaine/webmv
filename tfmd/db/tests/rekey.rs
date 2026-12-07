// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Rotation step R2a at the engine's level (`cleanroom/shared/key-rotation-names.md` sections 14-16): one database's new database key and
//! new field root.  Phase 1 (the three files rebuilt under the new key, the swap, the slots promoted, the closed archive, data format 4, the
//! intent removed last), the kill tests (each stop of `rekey_files_with` and what the next open does), phase 2 (every value re-sealed as
//! `e3:2:`, every blind entry of generation 2, the verification, `done`) and what the live path reads once the database is done.

use crypto::SecretKey;
use db::rekey;
use record::enc::{self, Bound, FieldError};
use record::FIELD_MARK;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use store::Reader;
use text::json;

static N: AtomicU32 = AtomicU32::new(0);

struct Env {
    dir: PathBuf,
    master: SecretKey,
    db: Option<db::Database>,
}

impl Env {
    fn new() -> Env {
        let dir = PathBuf::from(format!("/home/don/vs/r2a-eng-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let master = SecretKey::generate();
        let db = db::Database::create(&dir.join("main"), &master).unwrap();
        let e = Env { dir, master, db: Some(db) };
        e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
        e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#);
        e.ok(r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":2,"type":"text","encrypted":true}"#);
        e.ok(r#"{"op":"index","file":"ORDERS","field":"SECRET"}"#);
        for i in 1..=5 {
            e.put(&format!("A{:04}", i), &format!("C{}", i), &format!("S-{}", i));
        }
        e
    }

    fn db(&self) -> &db::Database {
        self.db.as_ref().expect("the database is open")
    }

    fn ok(&self, j: &str) {
        self.db().catalog().apply("tester", "local", &json::parse(j).unwrap()).unwrap_or_else(|e| panic!("{}: {}", j, e));
    }

    fn base(&self) -> PathBuf {
        self.dir.join("main")
    }

    /// A record whose second field is sealed under the generation in use (as the API's `prepare` does).
    fn put(&self, id: &str, cust: &str, secret: &str) {
        let st = self.db().catalog().state();
        let row = &st.files["ORDERS"].row;
        let fid = row.key_fid(2);
        let ring = self.db().crypt().field_ring(&row.id, fid);
        let data = [cust.as_bytes(), secret.as_bytes()].join(&FIELD_MARK);
        let sealed = enc::encrypt_field_ring(&ring, Bound { file_id: &row.id, fid }, id.as_bytes(), 2, &data).unwrap();
        self.db().session().write(row.ks, id.as_bytes(), &sealed).unwrap();
    }

    fn stored(&self, id: &str) -> Vec<Vec<u8>> {
        let ks = self.db().catalog().state().files["ORDERS"].row.ks;
        let data = self.db().store().get(ks, id.as_bytes()).unwrap().expect("the record");
        data.split(|&b| b == FIELD_MARK).map(|x| x.to_vec()).collect()
    }

    /// The secret of a record as the live read path opens it now.
    fn secret(&self, id: &str) -> Result<String, FieldError> {
        let st = self.db().catalog().state();
        let row = &st.files["ORDERS"].row;
        let fid = row.key_fid(2);
        let ring = self.db().crypt().field_ring(&row.id, fid);
        enc::open_value(&ring, Bound { file_id: &row.id, fid }, id.as_bytes(), &self.stored(id)[1]).map(|p| String::from_utf8(p).unwrap())
    }

    /// The ids a lookup of the secret `value` finds through the blind index, trying every generation the database may read.
    fn lookup(&self, value: &str) -> Vec<String> {
        let st = self.db().catalog().state();
        let spec = st.ready_index("ORDERS", st.files["ORDERS"].def.as_ref().unwrap().field("SECRET").unwrap().id).expect("a ready index");
        let bk = spec.blind.as_ref().expect("keys");
        let typed = spec.ty.key_n(value, spec.ci, spec.natural).expect("a key");
        let mut s = self.db().session();
        let mut out = Vec::new();
        for e in catalog::blind_entries(bk, &typed) {
            for id in s.index_lookup(spec.ks, &e).unwrap() {
                out.push(String::from_utf8(id).unwrap());
            }
        }
        out.sort();
        out
    }

    /// Every blind entry of the index, as `(first byte, generation if it names one)`.
    fn index_sections(&self) -> Vec<(u8, Option<u32>)> {
        let st = self.db().catalog().state();
        let spec = st.ready_index("ORDERS", st.files["ORDERS"].def.as_ref().unwrap().field("SECRET").unwrap().id).expect("a ready index");
        let rows = self.db().store().range(spec.ks, None, None, store::Direction::Forward, None).unwrap();
        rows.iter()
            .map(|(k, _)| {
                let (v, _) = catalog::decode_index_key(k).expect("an index key");
                (v[0], (v[0] == 4).then(|| u32::from_be_bytes(v[1..5].try_into().unwrap())))
            })
            .collect()
    }

    fn reopen(&mut self) {
        drop(self.db.take());
        self.db = Some(db::Database::open(&self.base(), &self.master).unwrap());
    }

    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("main") && !n.ends_with("-wal") && !n.ends_with("-shm")).collect();
        v.sort();
        v
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        drop(self.db.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_rekey_rebuilds_the_three_files_under_the_new_key_and_closes_the_old_archive() {
    let mut e = Env::new();
    let before = e.db().key_file().clone();
    assert_eq!(e.db().generations(), (1, 1, 1));
    let (old_audit_count, old_seq) = (e.db().journals().audit.count(), e.db().journals().archive.last_seq());
    let p1 = rekey::rekey_files(e.db(), &e.master).unwrap();
    assert_eq!(p1.db.generations(), (1, 2, 2), "the master generation does not change");
    e.db = Some(p1.db.clone());
    drop(p1.db);
    // the files of the data directory: the closed archive, no `.next`, no intent, no `.key.prev`
    assert_eq!(e.names(), ["main.audit", "main.key", "main.lock", "main.wal-archive", "main.wal-archive.1", "main.wmv"], "{:?}", e.names());
    assert_eq!(std::fs::metadata(&p1.closed_archive).unwrap().permissions().mode() & 0o777, 0o600);
    // the key file: the new database key current and the old one not kept, the old field root kept for reading, slots promoted not discarded
    let kf = e.db().key_file().clone();
    assert_eq!((kf.db_key.current.gen, kf.db_key.next.is_none(), kf.db_key.kept.len()), (2, true, 0));
    assert_eq!((kf.field_root.current.gen, kf.field_root.next.is_none(), kf.field_root.kept.iter().map(|s| s.gen).collect::<Vec<_>>()), (2, true, vec![1]));
    assert_eq!(kf.field_root.kept[0].key.as_bytes(), before.field_root.current.key.as_bytes(), "the kept root is the old one");
    assert_ne!(kf.db_key.current.key.as_bytes(), before.db_key.current.key.as_bytes());
    assert_eq!(kf.db_id, before.db_id, "the database's id never changes");
    assert_eq!(kf.master_fp, before.master_fp);
    // the data file declares format 4; the audit chain verifies across the swap and its count is unchanged; the archive continues
    let raw = store::RawFile::open(&e.db().paths().data, kf.db_key.key(), store::Access::ReadOnly).unwrap();
    assert_eq!(raw.format().unwrap(), 4);
    assert!(e.db().verify_audit().is_ok());
    assert!(e.db().journals().audit.count() >= old_audit_count);
    assert_eq!(e.db().journals().archive.base_seq(), old_seq, "the new archive starts from the old one's head");
    assert_eq!(e.db().journals().archive.key_gen(), 2);
    // the old archive is under the OLD key, the new one under the new
    assert!(journal::archive::Archive::open_read_only(&e.db().paths().archive, kf.db_key.key()).is_ok());
    assert!(journal::archive::Archive::open_read_only(&p1_closed(&e), before.db_key.key()).is_ok());
    assert!(journal::archive::Archive::open_read_only(&p1_closed(&e), kf.db_key.key()).is_err());
    // the old data file's key does not open the new data file
    assert!(store::RawFile::open(&e.db().paths().data, before.db_key.key(), store::Access::ReadOnly).is_err());
    // phase 2 has not run: the values are still `e2`, read through the kept root (the database is in phase 2 from the swap)
    assert_eq!(e.secret("A0001").unwrap(), "S-1");
    assert!(e.stored("A0001")[1].starts_with(b"\x01e2:"));
    // a restart opens the rekeyed files
    e.reopen();
    assert_eq!(e.db().generations(), (1, 2, 2));
    assert_eq!(e.secret("A0003").unwrap(), "S-3");
}

fn p1_closed(e: &Env) -> PathBuf {
    rekey::closed_archive_path(e.db().paths(), 1)
}

use std::os::unix::fs::PermissionsExt;

#[test]
fn phase_two_seals_every_value_again_replaces_every_blind_entry_and_ends_done() {
    let e = Env::new();
    assert_eq!(e.index_sections().iter().map(|s| s.0).collect::<Vec<_>>(), vec![3; 5], "generation 1 entries are `[3] || H`");
    let p1 = rekey::rekey_files(e.db(), &e.master).unwrap();
    let mut e = e;
    e.db = Some(p1.db.clone());
    let intent = p1.intent.clone();
    drop(p1);
    // a record written in the middle of phase 2 is of the new generation already (and its entry too)
    let st = rekey::begin_values(e.db(), &intent, 1).unwrap();
    assert_eq!((st.phase.as_str(), st.total), (rekey::PHASE_VALUES, 5));
    e.put("A0006", "C6", "S-6");
    assert!(e.stored("A0006")[1].starts_with(b"\x01e3:2:"));
    assert_eq!(e.lookup("S-6"), ["A0006"]);
    assert_eq!(e.lookup("S-2"), ["A0002"], "a lookup tries every generation the database holds");
    let mut seen = Vec::new();
    let report = rekey::reseal_values(e.db(), &mut |s| seen.push(s.resealed)).unwrap();
    assert_eq!(report, vec![("ORDERS".to_string(), 5, 0)]);
    assert!(!seen.is_empty());
    for i in 1..=6 {
        let id = format!("A{:04}", i);
        assert!(e.stored(&id)[1].starts_with(b"\x01e3:2:"), "{} is `e3:2:` now", id);
        assert_eq!(e.secret(&id).unwrap(), format!("S-{}", i));
    }
    // every entry of the index is of generation 2 and nothing of generation 1 is left; the lookup finds each value
    assert_eq!(e.index_sections(), vec![(4, Some(2)); 6]);
    assert_eq!(e.lookup("S-4"), ["A0004"]);
    assert_eq!(e.lookup("S-9"), Vec::<String>::new());
    // done: the state says so, and the live read path accepts only the current generation
    let state = rekey::read_state(e.db().store().as_ref()).unwrap();
    assert_eq!((state.phase.as_str(), state.resealed, state.revisit.len()), (rekey::PHASE_DONE, 5, 0));
    assert!(!e.db().crypt().accept_kept());
    let st = e.db().catalog().state();
    let row = &st.files["ORDERS"].row;
    let old_ring = e.db().crypt().field_ring(&row.id, row.key_fid(2));
    assert_eq!(old_ring.key_for(1).map(|_| ()), None, "the kept root is not offered to the live path");
    // one `key.resealed` entry per file with encrypted fields, and the audit still verifies
    let entries = e.db().journals().audit.entries(0, 100000).unwrap();
    let resealed: Vec<_> = entries.iter().filter(|(_, x)| x.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains("\"key.resealed\""))).collect();
    assert_eq!(resealed.len(), 1);
    let rekeyed = entries.iter().filter(|(_, x)| x.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains("\"key.rekeyed\""))).count();
    assert_eq!(rekeyed, 1);
    assert!(!entries.iter().any(|(_, x)| x.action == journal::audit::Action::Write && x.before.as_deref().is_some_and(|b| b.windows(4).any(|w| w == b"\x01e2:"))), "no before / after body of a re-seal");
    assert!(e.db().verify_audit().is_ok());
    // a restart: the same
    let mut e = e;
    e.reopen();
    assert_eq!(e.secret("A0002").unwrap(), "S-2");
    assert_eq!(e.lookup("S-5"), ["A0005"]);
    // a second pass changes nothing
    assert!(rekey::reseal_values(e.db(), &mut |_| {}).unwrap().is_empty());
}

#[test]
fn a_stop_at_every_step_of_phase_one_leaves_files_the_next_open_finishes_or_discards() {
    for stop in ["building", "built", "swapping", "data", "archive", "promoted"] {
        let mut e = Env::new();
        let next_id = {
            let _ = rekey::rekey_files_with(e.db(), &e.master, Some(stop)).err().unwrap_or_else(|| panic!("{} should stop", stop));
            // the new slots were written first, and only ever promoted
            let kf = db::keyfile::read_v2(e.db().paths(), &e.master).unwrap();
            // (at `promoted` the slot is promoted already: the new key is the current one)
            let slot = kf.db_key.next.as_ref().unwrap_or(&kf.db_key.current);
            assert_eq!(slot.gen, 2, "{}", stop);
            rekey::db_key_id(&slot.key)
        };
        e.reopen();
        let names = e.names();
        assert!(!names.iter().any(|n| n.ends_with(".next") || n.ends_with(".rotate.intent") || n.ends_with(".key.prev") || n.ends_with(".key.new")), "{}: {:?}", stop, names);
        match stop {
            "building" | "built" => {
                // before `swapping`: the `.next` files are discarded, the database is on the old key with the next slot still written
                assert_eq!(e.db().generations(), (1, 1, 1), "{}", stop);
                assert!(rekey::rekey_waiting(e.db()), "{}", stop);
                assert!(!names.iter().any(|n| n == "main.wal-archive.1"), "{}: {:?}", stop, names);
                assert_eq!(e.secret("A0001").unwrap(), "S-1");
                // the next try reuses the slot as it is: never regenerated
                let p1 = rekey::rekey_files(e.db(), &e.master).unwrap();
                assert_eq!(rekey::db_key_id(p1.db.key_file().db_key.current.key.as_ref_key()), next_id, "{}", stop);
                assert_eq!(p1.db.generations(), (1, 2, 2));
                e.db = Some(p1.db.clone());
                drop(p1);
                assert_eq!(e.secret("A0002").unwrap(), "S-2");
            }
            _ => {
                // from `swapping`: finished forward
                assert_eq!(e.db().generations(), (1, 2, 2), "{}", stop);
                assert!(!rekey::rekey_waiting(e.db()));
                assert_eq!(rekey::db_key_id(e.db().key_file().db_key.key()), next_id, "{}", stop);
                assert!(names.iter().any(|n| n == "main.wal-archive.1"), "{}: {:?}", stop, names);
                assert_eq!(e.secret("A0004").unwrap(), "S-4");
            }
        }
        assert!(e.db().verify_audit().is_ok(), "{}", stop);
    }
}

trait AsRefKey {
    fn as_ref_key(&self) -> &SecretKey;
}
impl AsRefKey for SecretKey {
    fn as_ref_key(&self) -> &SecretKey {
        self
    }
}

#[test]
fn the_new_slots_are_written_only_into_a_key_file_sealed_under_the_current_master() {
    let e = Env::new();
    let paths = e.db().paths().clone();
    let mut kf = db::keyfile::read_v2(&paths, &e.master).unwrap();
    let other = SecretKey::generate();
    // a key file that names another master than the one given: refused, and nothing written
    let bytes = std::fs::read(&paths.key).unwrap();
    let err = rekey::write_next_slots(&paths, &other, &mut kf).err().expect("refused");
    assert!(err.message.contains("current master"), "{}", err.message);
    assert_eq!(std::fs::read(&paths.key).unwrap(), bytes);
    assert!(kf.db_key.next.is_none());
    // under the right master the slots are one generation up, and a second call finds them and changes nothing
    let (d1, r1) = rekey::write_next_slots(&paths, &e.master, &mut kf).unwrap();
    assert_eq!((kf.db_key.next.as_ref().unwrap().gen, kf.field_root.next.as_ref().unwrap().gen), (2, 2));
    let (d2, r2) = rekey::write_next_slots(&paths, &e.master, &mut kf).unwrap();
    assert_eq!((d1.as_bytes(), r1.as_bytes()), (d2.as_bytes(), r2.as_bytes()));
}

#[test]
fn a_write_whose_encrypted_value_does_not_open_is_refused_never_indexed_short() {
    let e = Env::new();
    let st = e.db().catalog().state();
    let row = &st.files["ORDERS"].row;
    let mut s = e.db().session();
    // garbage that begins like a sealed value, a value of a generation the database never had, and plain text: each is an error
    for bad in [&b"\x01e2:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"[..], b"\x01e3:7:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", b"in the clear"] {
        let data = [&b"C9"[..], bad].join(&FIELD_MARK);
        let err = s.write(row.ks, b"A0009", &data).err().expect("refused");
        assert!(err.to_string().contains("does not open"), "{}", err);
    }
    assert!(e.db().store().get(row.ks, b"A0009").unwrap().is_none(), "nothing was written");
    assert!(e.index_sections().len() == 5, "the index holds exactly the five entries of the five records");
}

/// R2b fix 4 (candidate r2b4): a read that began in phase 2 and ran past its end met values of the older generation after `done` took the
/// kept root from the live path, and was answered `key.generation_retired` although the database held no such value any more.
#[test]
fn a_retired_value_is_one_the_database_still_holds_not_one_a_reader_took_before_phase_two_ended() {
    let mut e = Env::new();
    let p1 = rekey::rekey_files(e.db(), &e.master).unwrap();
    e.db = Some(p1.db.clone());
    let intent = p1.intent.clone();
    drop(p1);
    rekey::begin_values(e.db(), &intent, 1).unwrap();
    let (ks, row_id, fid) = {
        let st = e.db().catalog().state();
        let row = &st.files["ORDERS"].row;
        (row.ks, row.id.clone(), row.key_fid(2))
    };
    // a reader begins in phase 2: its snapshot holds the five values of generation 1
    let snap = e.db().store().snapshot().unwrap();
    let in_snapshot: Vec<Vec<u8>> = (1..=5).map(|i| store::Reader::get(snap.as_ref(), ks, format!("A{:04}", i).as_bytes()).unwrap().unwrap()).collect();
    assert!(in_snapshot.iter().all(|d| d.windows(4).any(|w| w == b"\x01e2:")));
    assert!(e.db().crypt().reads_generation(1), "in phase 2 the kept root is offered");
    // phase 2 ends under it
    rekey::reseal_values(e.db(), &mut |_| {}).unwrap();
    assert!(!e.db().crypt().accept_kept());
    assert!(!e.db().crypt().reads_generation(1), "the live path no longer offers the kept root");
    let _ = enc::take_retired();
    for (i, d) in in_snapshot.iter().enumerate() {
        let id = format!("A{:04}", i + 1);
        assert!(!rekey::live_value_is_of(e.db(), ks, id.as_bytes(), 2, 1), "the database holds no value of generation 1 of {}", id);
        rekey::note_retired_values(e.db(), ks, id.as_bytes(), d, &[2]);
    }
    assert_eq!(enc::take_retired(), None, "a value the snapshot took before the end of phase 2 is not retired");
    // and it opens: the kept root is the one it was sealed under
    let mut ring = e.db().crypt().field_ring(&row_id, fid);
    ring.accept_kept = true;
    let plain = enc::open_value(&ring, Bound { file_id: &row_id, fid }, b"A0003", catalog::rec::field_slice(&in_snapshot[2], 2)).unwrap();
    assert_eq!(plain, b"S-3");
    // the value of generation 1 PUT BACK (data kept from before the finish) is held by the database: that one is retired
    let mut s = e.db().session();
    s.begin();
    s.put_raw(ks, b"A0003", Some(&in_snapshot[2])).unwrap();
    s.commit().unwrap();
    assert!(rekey::live_value_is_of(e.db(), ks, b"A0003", 2, 1));
    assert!(!rekey::live_value_is_of(e.db(), ks, b"A0003", 2, 2) && !rekey::live_value_is_of(e.db(), ks, b"A0004", 2, 1));
    rekey::note_retired_values(e.db(), ks, b"A0003", &in_snapshot[2], &[2]);
    assert_eq!(enc::take_retired(), Some(1));
    // a record that is gone is not held
    assert!(!rekey::live_value_is_of(e.db(), ks, b"A9999", 2, 1));
}

/// `wmv key status` reads phase 2 from the data file when no record says a rekey runs: owed after the swap, nothing owed once done.
#[test]
fn what_phase_two_owes_is_read_from_the_files_without_opening_the_database() {
    let mut e = Env::new();
    // (read with the database closed: the write-ahead log of a database in use is never read from outside)
    let owed = |e: &mut Env| {
        drop(e.db.take());
        let paths = db::Paths::of(&e.base());
        let kf = db::keyfile::read_v2(&paths, &e.master).unwrap();
        let owed = rekey::owed_on_disk(&paths, &kf);
        e.reopen();
        owed
    };
    assert_eq!(owed(&mut e), rekey::Owed::No, "a database never rekeyed owes nothing");
    let p1 = rekey::rekey_files(e.db(), &e.master).unwrap();
    e.db = Some(p1.db.clone());
    let intent = p1.intent.clone();
    drop(p1);
    // the swap marked phase 2 owed in the new data file, before it promoted the root: the generations are raised and the rekey is not done
    assert_eq!(owed(&mut e), rekey::Owed::Begin { db_key_from: 1, field_root_from: 1 });
    rekey::begin_values(e.db(), &intent, 1).unwrap();
    assert_eq!(owed(&mut e), rekey::Owed::Resume);
    rekey::reseal_values(e.db(), &mut |_| {}).unwrap();
    assert_eq!(owed(&mut e), rekey::Owed::No, "done");
}

#[test]
fn a_rekey_is_refused_beside_a_prepared_copy_and_for_the_system_database() {
    let e = Env::new();
    let prepared = db::backup::restore::prepared_dir(&e.dir, "main");
    std::fs::create_dir_all(&prepared).unwrap();
    let err = rekey::rekey_files(e.db(), &e.master).err().expect("refused");
    assert!(err.message.contains("prepared"), "{}", err.message);
    assert_eq!(e.db().generations(), (1, 1, 1));
    std::fs::remove_dir_all(&prepared).unwrap();
    let kf = db::keyfile::read_v2(e.db().paths(), &e.master).unwrap();
    assert!(kf.db_key.next.is_none(), "nothing was written by a refusal");
}
