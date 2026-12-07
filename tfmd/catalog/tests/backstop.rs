// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-8 (B1, B2, B5, B6): storage refuses plain text at an encrypted position, whatever view the writer had - the commit trigger
//! compares what a write will store with what is stored now: byte-identical, empty, or a seal that opens for this file, position and
//! record.  A record a transaction read before a re-seal is refused `Conflict`.

use crypto::SecretKey;
use record::enc::{seal_value, Bound};
use record::FIELD_MARK;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use text::json::{self, Json};
use txn::TxnError;

static N: AtomicU32 = AtomicU32::new(0);

struct Env {
    dir: PathBuf,
    db: db::Database,
}

impl Env {
    fn new() -> Env {
        let dir = PathBuf::from(format!("/tmp/tfmd-backstop-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let e = Env { dir, db };
        e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
        e
    }

    fn ok(&self, j: &str) -> Json {
        self.db.catalog().apply("tester", "local", &json::parse(j).unwrap()).unwrap_or_else(|e| panic!("{}: {}", j, e))
    }

    fn ks(&self) -> u32 {
        self.db.catalog().state().files["ORDERS"].row.ks
    }

    fn join(fields: &[&[u8]]) -> Vec<u8> {
        fields.join(&FIELD_MARK)
    }

    /// A record in the clear (before the position is encrypted), then field 3 encrypted: the records are sealed.
    fn seeded() -> Env {
        let e = Env::new();
        for (id, amount) in [("O1", "19.99"), ("O2", "5.00")] {
            e.db.session().write(e.ks(), id.as_bytes(), &Env::join(&[b"a", b"b", amount.as_bytes()])).unwrap();
        }
        e.ok(r#"{"op":"encrypt_fields","file":"ORDERS","positions":[3]}"#);
        e
    }

    fn stored(&self, id: &str) -> Vec<Vec<u8>> {
        let data = store::Reader::get(self.db.store().as_ref(), self.ks(), id.as_bytes()).unwrap().expect("the record");
        data.split(|&b| b == FIELD_MARK).map(|x| x.to_vec()).collect()
    }

    /// A fresh seal of `plain` for record `id` at field 3.
    fn seal(&self, id: &str, plain: &str) -> Vec<u8> {
        let st = self.db.catalog().state();
        let row = &st.files["ORDERS"].row;
        let ring = self.db.crypt().field_ring(&row.id, row.key_fid(3));
        seal_value(&ring, Bound { file_id: &row.id, fid: row.key_fid(3) }, id.as_bytes(), plain.as_bytes())
    }

    fn write(&self, id: &str, fields: &[&[u8]]) -> Result<(), TxnError> {
        self.db.session().write(self.ks(), id.as_bytes(), &Env::join(fields))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const B1: &str = "field 3 of ORDERS is encrypted and the value written is not sealed: nothing was written";

#[test]
fn plain_text_at_an_encrypted_position_is_refused_with_the_coded_error_and_nothing_is_written() {
    let e = Env::seeded();
    let before = e.stored("O1");
    let err = e.write("O1", &[b"a", b"b", b"20.00"]).unwrap_err();
    assert_eq!(err, TxnError::Encrypted { file: "ORDERS".into(), pos: 3 });
    assert_eq!(err.to_string(), B1);
    assert_eq!(e.stored("O1"), before, "nothing was written");
    // a new record too
    assert!(matches!(e.write("O9", &[b"a", b"b", b"1.00"]), Err(TxnError::Encrypted { .. })));
    assert!(store::Reader::get(e.db.store().as_ref(), e.ks(), b"O9").unwrap().is_none());
}

#[test]
fn a_body_that_does_not_open_and_a_short_one_are_refused() {
    let e = Env::seeded();
    let long = format!("\u{1}e2:{}", "A".repeat(60));
    assert!(matches!(e.write("O1", &[b"a", b"b", long.as_bytes()]), Err(TxnError::Encrypted { .. })));
    assert!(matches!(e.write("O1", &[b"a", b"b", b"\x01e2:AAAA"]), Err(TxnError::Encrypted { .. })));
    // e1 is never a new seal, and a seal with a mark inside is not one token
    assert!(matches!(e.write("O1", &[b"a", b"b", b"\x01e1:AAAA"]), Err(TxnError::Encrypted { .. })));
    let mut marked = e.seal("O1", "x");
    marked.push(record::VALUE_MARK);
    marked.extend_from_slice(&e.seal("O1", "y"));
    assert!(matches!(e.write("O1", &[b"a", b"b", &marked]), Err(TxnError::Encrypted { .. })));
}

#[test]
fn empty_identical_and_a_fresh_seal_pass() {
    let e = Env::seeded();
    let o1 = e.stored("O1");
    // byte-identical with another field changed
    e.write("O1", &[b"changed", b"b", &o1[2]]).unwrap();
    assert_eq!(e.stored("O1")[0], b"changed");
    assert_eq!(e.stored("O1")[2], o1[2]);
    // a fresh seal for this record
    let fresh = e.seal("O1", "20.00");
    e.write("O1", &[b"changed", b"b", &fresh]).unwrap();
    assert_eq!(e.stored("O1")[2], fresh);
    // empty (keyed)
    e.write("O1", &[b"changed", b"b", b""]).unwrap();
    assert!(e.stored("O1")[2].is_empty());
    // a new record with a seal made for it, and a new record with the field empty
    let new = e.seal("O3", "7.00");
    e.write("O3", &[b"a", b"b", &new]).unwrap();
    e.write("O4", &[b"a", b"b"]).unwrap();
}

#[test]
fn a_seal_copied_from_another_record_is_refused() {
    let e = Env::seeded();
    let o2 = e.stored("O2")[2].clone();
    assert!(matches!(e.write("O1", &[b"a", b"b", &o2]), Err(TxnError::Encrypted { .. })));
}

#[test]
fn a_record_stored_under_an_nfd_id_accepts_a_seal_made_for_its_nfc_spelling() {
    let e = Env::seeded();
    let nfc = "caf\u{e9}";
    let nfd = text::normalize::nfd(nfc);
    assert_ne!(nfc, nfd);
    // a record an earlier build stored under the NFD spelling, sealed for the NFC one
    let sealed = e.seal(nfc, "1.00");
    let mut s = e.db.session();
    s.begin();
    s.put_raw(e.ks(), nfd.as_bytes(), Some(&Env::join(&[b"a", b"b", &sealed]))).unwrap();
    s.commit().unwrap();
    let fresh = e.seal(nfc, "2.00");
    // written by the NFC spelling: found under the NFD one
    e.write(nfc, &[b"a", b"b", &fresh]).unwrap();
    let data = store::Reader::get(e.db.store().as_ref(), e.ks(), nfd.as_bytes()).unwrap().expect("still under its stored spelling");
    assert!(data.ends_with(&fresh));
}

#[test]
fn p5_a_live_nfc_record_refuses_a_seal_made_for_its_nfd_spelling() {
    let e = Env::seeded();
    let nfc = "caf\u{e9}";
    let nfd = text::normalize::nfd(nfc);
    let sealed = e.seal(nfc, "1.00");
    let mut s = e.db.session();
    s.begin();
    s.put_raw(e.ks(), nfc.as_bytes(), Some(&Env::join(&[b"a", b"b", &sealed]))).unwrap();
    s.commit().unwrap();
    // a seal made for the other spelling does not open here
    let wrong = e.seal(&nfd, "2.00");
    assert!(matches!(e.write(nfc, &[b"a", b"b", &wrong]), Err(TxnError::Encrypted { .. })));
    // its own spelling's seal passes
    let right = e.seal(nfc, "2.00");
    e.write(nfc, &[b"a", b"b", &right]).unwrap();
}

#[test]
fn p5_twins_a_write_to_the_nfc_record_refuses_a_seal_made_for_the_nfd_twin() {
    let e = Env::seeded();
    let nfc = "caf\u{e9}";
    let nfd = text::normalize::nfd(nfc);
    let mut s = e.db.session();
    s.begin();
    s.put_raw(e.ks(), nfc.as_bytes(), Some(&Env::join(&[b"a", b"b", &e.seal(nfc, "1.00")]))).unwrap();
    s.put_raw(e.ks(), nfd.as_bytes(), Some(&Env::join(&[b"a", b"b", &e.seal(&nfd, "1.00")]))).unwrap();
    s.commit().unwrap();
    let wrong = e.seal(&nfd, "2.00");
    assert!(matches!(e.write(nfc, &[b"a", b"b", &wrong]), Err(TxnError::Encrypted { .. })));
    e.write(nfc, &[b"a", b"b", &e.seal(nfc, "3.00")]).unwrap();
}

#[test]
fn p9_a_write_committed_after_the_snapshot_limit_answers_conflict_not_a_store_error() {
    let e = Env::seeded();
    let o1 = e.stored("O1");
    e.db.store().set_snapshot_limit(std::time::Duration::from_millis(300));
    let mut a = e.db.session();
    a.begin();
    a.write(e.ks(), b"O1", &Env::join(&[b"changed", b"b", &o1[2]])).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(600));
    let err = a.commit().unwrap_err();
    assert_eq!(err, TxnError::Conflict { file: "ORDERS".into(), id: "O1".into() }, "{err:?}");
    e.db.store().set_snapshot_limit(std::time::Duration::from_secs(300));
    assert_eq!(e.stored("O1")[0], b"a", "nothing was written");
}

#[test]
fn a_transaction_whose_snapshot_predates_a_reseal_is_refused_conflict() {
    let e = Env::seeded();
    let mut a = e.db.session();
    a.begin();
    let seen = a.read(e.ks(), b"O1").unwrap().expect("O1");
    // an administrator's change (a re-seal) commits meanwhile
    let fresh = e.seal("O1", "19.99");
    let mut b = e.db.session();
    b.begin();
    b.put_raw(e.ks(), b"O1", Some(&Env::join(&[b"a", b"b", &fresh]))).unwrap();
    b.commit().unwrap();
    // A writes field 2 only, with the seal it read
    let old_seal = seen.split(|&x| x == FIELD_MARK).nth(2).unwrap().to_vec();
    a.write(e.ks(), b"O1", &Env::join(&[b"a", b"changed", &old_seal])).unwrap();
    let err = a.commit().unwrap_err();
    assert_eq!(err, TxnError::Conflict { file: "ORDERS".into(), id: "O1".into() });
    assert_eq!(e.stored("O1")[1], b"b", "nothing was written");
    assert_eq!(e.stored("O1")[2], fresh);
}

#[test]
fn a_keyless_process_passes_only_the_byte_identical() {
    let e = Env::seeded();
    let o1 = e.stored("O1");
    let fresh = e.seal("O1", "3.00");
    // the in-memory harness holds no field keys: a second catalog on the same transaction layer, without them
    let keyless = catalog::Catalog::attach(e.db.txn()).unwrap();
    e.write("O1", &[b"changed", b"b", &o1[2]]).unwrap();
    assert!(matches!(e.write("O1", &[b"changed", b"b", &fresh]), Err(TxnError::Encrypted { .. })));
    assert!(matches!(e.write("O1", &[b"changed", b"b", b""]), Err(TxnError::Encrypted { .. })));
    drop(keyless);
}
