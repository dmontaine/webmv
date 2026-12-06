// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A field that is encrypted never holds plaintext: making a position encrypted (`encrypt_fields`,
//! a field defined or altered as encrypted, a file made with encrypted positions that holds data)
//! seals what is stored there, in the same audited transaction, in format 2 (`e2:`), bound to the
//! file's id, the field's id and the record id.  Renaming a record id seals its values again.

use crypto::SecretKey;
use record::enc::{is_v2, open_v2, Bound};
use record::FIELD_MARK;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);

struct Env {
    dir: PathBuf,
    db: db::Database,
}

impl Env {
    fn new() -> Env {
        let dir = PathBuf::from(format!("/tmp/tfmd-seal-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        Env { dir, db }
    }

    fn op(&self, j: &str) -> Result<Json, String> {
        self.db.catalog().apply("tester", "local", &json::parse(j).unwrap()).map_err(|e| e.to_string())
    }

    fn ok(&self, j: &str) -> Json {
        self.op(j).unwrap_or_else(|e| panic!("{}: {}", j, e))
    }

    fn put(&self, file: &str, id: &str, fields: &[&str]) {
        let ks = self.db.catalog().state().files[file].row.ks;
        let parts: Vec<&[u8]> = fields.iter().map(|f| f.as_bytes()).collect();
        self.db.session().write(ks, id.as_bytes(), &parts.join(&FIELD_MARK)).unwrap();
    }

    /// As `put`, without the commit trigger: data an earlier build stored (plain text at an encrypted position).
    fn put_raw(&self, file: &str, id: &str, fields: &[&str]) {
        let ks = self.db.catalog().state().files[file].row.ks;
        let parts: Vec<&[u8]> = fields.iter().map(|f| f.as_bytes()).collect();
        let mut s = self.db.session();
        s.begin();
        s.put_raw(ks, id.as_bytes(), Some(&parts.join(&FIELD_MARK))).unwrap();
        s.commit().unwrap();
    }

    fn stored(&self, file: &str, id: &str) -> Vec<Vec<u8>> {
        let ks = self.db.catalog().state().files[file].row.ks;
        let data = store::Reader::get(self.db.store().as_ref(), ks, id.as_bytes()).unwrap().expect("the record");
        data.split(|&b| b == FIELD_MARK).map(|x| x.to_vec()).collect()
    }

    /// The text at `pos` of record `id`, opened with the keys of the database as the catalog has the file now.
    fn opened(&self, file: &str, id: &str, pos: u32) -> Vec<u8> {
        let st = self.db.catalog().state();
        let row = &st.files[file].row;
        let kfid = row.key_fid(pos);
        let key = self.db.crypt().field_key(&row.id, kfid);
        open_v2(&key, Bound { file_id: &row.id, fid: kfid }, id.as_bytes(), &self.stored(file, id)[pos as usize - 1]).expect("opens")
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn num(j: &Json, k: &str) -> u64 {
    match j {
        Json::Obj(items) => items.iter().find(|(n, _)| n == k).and_then(|(_, v)| if let Json::Num(n) = v { n.parse().ok() } else { None }).unwrap_or(u64::MAX),
        _ => u64::MAX,
    }
}

#[test]
fn encrypt_fields_seals_the_values_already_stored_in_one_audited_transaction() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"NOTES"}"#);
    e.ok(r#"{"op":"define_field","file":"NOTES","name":"BODY","pos":1,"type":"text"}"#);
    e.put("NOTES", "N1", &["a private note"]);
    e.put("NOTES", "N2", &[""]);
    e.put("NOTES", "N3", &["a second note"]);
    let before = e.db.journals().audit.count();
    // the position is made encrypted after data was written: the plaintext must not stay
    let r = e.ok(r#"{"op":"encrypt_fields","file":"NOTES","positions":[1]}"#);
    assert_eq!(num(&r, "sealed"), 2, "two values were in the clear, one record has none");
    for id in ["N1", "N3"] {
        assert!(is_v2(&e.stored("NOTES", id)[0]), "{} is stored as e2:", id);
    }
    assert!(e.stored("NOTES", "N2")[0].is_empty(), "an empty value stays empty");
    assert_eq!(e.opened("NOTES", "N1", 1), b"a private note");
    assert_eq!(e.opened("NOTES", "N3", 1), b"a second note");
    // the key id is the field's own id; the file's id is 32 hex digits
    let st = e.db.catalog().state();
    let fid = st.files["NOTES"].def.as_ref().unwrap().field("BODY").unwrap().id;
    assert_eq!(st.files["NOTES"].row.key_fid(1), fid);
    assert_eq!(st.files["NOTES"].row.id.len(), 32);
    // it is audited, and the audit trail never holds the plaintext it sealed
    let entries = e.db.journals().audit.entries(before, 100).unwrap();
    assert!(entries.iter().any(|(_, x)| x.file == store::ks::FILES && x.record_id == b"NOTES"), "the file's record change is audited");
    for (_, x) in &entries {
        for body in [&x.before, &x.after].into_iter().flatten() {
            assert!(!String::from_utf8_lossy(body).contains("private note"), "an audit entry holds the plaintext");
        }
    }
    // doing it again seals nothing more
    assert_eq!(num(&e.ok(r#"{"op":"encrypt_fields","file":"NOTES","positions":[1]}"#), "sealed"), 0);
    // a value written in the clear into the encrypted field since (another process, a hand-made record) is sealed by the next one
    e.put_raw("NOTES", "N4", &["written later in the clear"]);
    assert_eq!(num(&e.ok(r#"{"op":"encrypt_fields","file":"NOTES","positions":[1]}"#), "sealed"), 1);
    assert_eq!(e.opened("NOTES", "N4", 1), b"written later in the clear");
}

#[test]
fn a_value_sealed_for_one_record_does_not_open_for_another_and_a_rename_follows_the_field_not_its_name() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"P"}"#);
    e.ok(r#"{"op":"define_field","file":"P","name":"TAX","pos":1,"type":"text"}"#);
    e.put("P", "a", &["111"]);
    e.put("P", "b", &["222"]);
    e.ok(r#"{"op":"encrypt_fields","file":"P","positions":[1]}"#);
    let st = e.db.catalog().state();
    let row = st.files["P"].row.clone();
    let key = e.db.crypt().field_key(&row.id, row.key_fid(1));
    let a = e.stored("P", "a")[0].clone();
    // the value of record a, copied to record b, does not open there; nor under another field id or another file
    assert!(open_v2(&key, Bound { file_id: &row.id, fid: row.key_fid(1) }, b"b", &a).is_err());
    assert!(open_v2(&key, Bound { file_id: &row.id, fid: row.key_fid(1) + 1 }, b"a", &a).is_err());
    assert!(open_v2(&key, Bound { file_id: &"0".repeat(32), fid: row.key_fid(1) }, b"a", &a).is_err());
    // renaming the field changes no key: the values still open
    e.ok(r#"{"op":"alter_field","file":"P","name":"TAX","rename":"TAXNO"}"#);
    assert_eq!(e.opened("P", "a", 1), b"111");
    assert_eq!(e.db.catalog().state().files["P"].row.key_fid(1), row.key_fid(1));
    // renaming the RECORD seals its values again for the new id (they are bound to it)
    e.ok(r#"{"op":"rename_id","file":"P","old":"a","new":"a2"}"#);
    assert_eq!(e.opened("P", "a2", 1), b"111");
}

#[test]
fn a_field_defined_or_altered_as_encrypted_over_stored_values_seals_them_and_a_plain_index_refuses() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"F"}"#);
    e.ok(r#"{"op":"define_field","file":"F","name":"A","pos":1,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"F","name":"B","pos":2,"type":"text"}"#);
    e.put("F", "r1", &["x", "stored b", "stored c"]);
    // a field defined as encrypted at a position that holds data (an imported file's)
    e.ok(r#"{"op":"define_field","file":"F","name":"C","pos":3,"type":"text","encrypted":true}"#);
    assert_eq!(e.opened("F", "r1", 3), b"stored c");
    // altering a field to encrypted
    e.ok(r#"{"op":"alter_field","file":"F","name":"B","encrypted":true}"#);
    assert_eq!(e.opened("F", "r1", 2), b"stored b");
    assert!(!is_v2(&e.stored("F", "r1")[0]), "the field that was not asked for is in the clear");
    // a position that holds an index of its plain values is refused (the index would hold what is sealed)
    e.ok(r#"{"op":"create_file","file":"G"}"#);
    e.ok(r#"{"op":"define_field","file":"G","name":"K","pos":1,"type":"text","indexed":true}"#);
    e.put("G", "r1", &["plain key"]);
    let err = e.op(r#"{"op":"encrypt_fields","file":"G","positions":[1]}"#).unwrap_err();
    assert!(err.contains("index of its plain values"), "{}", err);
    assert!(!is_v2(&e.stored("G", "r1")[0]), "nothing was changed");
}

#[test]
fn the_position_of_a_dropped_encrypted_field_is_never_given_again_so_its_old_values_cannot_open_in_a_new_field() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"P"}"#);
    e.ok(r#"{"op":"define_field","file":"P","name":"SSN","pos":2,"type":"text","encrypted":true}"#);
    e.put_raw("P", "a", &["x", "123-45-6789"]);
    e.ok(r#"{"op":"encrypt_fields","file":"P","positions":[2]}"#);
    e.ok(r#"{"op":"drop_field","file":"P","name":"SSN"}"#);
    // naming the dropped position is refused, with a message that does not invite it
    let err = e.op(r#"{"op":"define_field","file":"P","name":"NEWSSN","pos":2,"type":"text"}"#).unwrap_err();
    assert!(err.contains("position 2") && err.contains("dropped") && err.contains("never given twice"), "{}", err);
    // asking for the next position gives one never used
    let r = e.ok(r#"{"op":"define_field","file":"P","name":"NEXT","type":"text"}"#);
    assert!(num(&r, "pos") > 2, "{:?}", r);
    // and the refusal survives a fresh read of the file's record
    let rec = store::Reader::get(e.db.store().as_ref(), store::ks::FILES, b"P").unwrap().unwrap();
    assert!(String::from_utf8_lossy(&rec).contains("\"dropped_pos\":[2]"));
}

#[test]
fn a_file_record_without_a_valid_id_is_not_read() {
    let ok = catalog::filerec::bare("plain", 32);
    assert!(catalog::filerec::decode(b"plain", &ok).is_some());
    let text = String::from_utf8(ok).unwrap();
    let idpos = text.find("\"id\":\"").unwrap();
    let without = format!("{}{}", &text[..idpos], &text[idpos + 6 + 32 + 2..]);
    assert!(catalog::filerec::decode(b"plain", without.as_bytes()).is_none(), "no id: {}", without);
    let short = text.replacen(&text[idpos + 6..idpos + 6 + 32], "abc", 1);
    assert!(catalog::filerec::decode(b"plain", short.as_bytes()).is_none(), "a short id");
}

#[test]
fn a_position_encrypted_before_a_field_is_defined_there_keeps_its_loose_key_id() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"L","encrypted":[2]}"#);
    e.put_raw("L", "r1", &["x", "in the clear"]);
    // sealed against the key id of the position (no field described it), whichever field is defined there later
    assert_eq!(num(&e.ok(r#"{"op":"encrypt_fields","file":"L","positions":[2]}"#), "sealed"), 1);
    assert_eq!(e.opened("L", "r1", 2), b"in the clear");
    let loose = e.db.catalog().state().files["L"].row.key_fid(2);
    assert_eq!(loose, catalog::state::LOOSE_KEY_FID + 2);
    e.ok(r#"{"op":"define_field","file":"L","name":"SECRET","pos":2,"type":"text"}"#);
    assert_eq!(e.db.catalog().state().files["L"].row.key_fid(2), loose, "the field does not take the position's key id from it");
    assert_eq!(e.opened("L", "r1", 2), b"in the clear");
    // and the file record, read again, says the same
    let rec = store::Reader::get(e.db.store().as_ref(), store::ks::FILES, b"L").unwrap().unwrap();
    let (row, _) = catalog::filerec::decode(b"L", &rec).unwrap();
    assert_eq!((row.key_fid(2), row.id.len()), (loose, 32));
}

/// DF-4: a value an earlier command-line BASIC stored into an encrypted field without its seal is FOUND by `catalog check` (counted as
/// `unsealed`, the example never showing the value), and `encrypt_fields` seals it.
#[test]
fn catalog_check_finds_an_unsealed_value_in_an_encrypted_field_and_encrypt_fields_seals_it() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"INV"}"#);
    e.ok(r#"{"op":"define_field","file":"INV","name":"A","pos":1,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"INV","name":"CUR","pos":2,"type":"text","encrypted":true}"#);
    e.put("INV", "ok", &["x", ""]);
    let clean = e.db.catalog().check_file("INV").unwrap();
    assert_eq!(clean.total, 0, "{}", clean.text());
    // a value written without the seal, as command-line BASIC did before DF-4
    e.put_raw("INV", "bad", &["x", "ZZZ-SECRET"]);
    let r = e.db.catalog().check_file("INV").unwrap();
    assert_eq!(r.total, 1, "{}", r.text());
    assert_eq!(r.fields.iter().find(|f| f.field == "CUR").and_then(|f| f.counts.get("unsealed")), Some(&1), "{}", r.text());
    assert!(r.text().contains("bad") && !r.text().contains("ZZZ-SECRET") && !r.to_json().to_text().contains("ZZZ-SECRET"), "never the value: {}", r.text());
    // sealed again, it is clean
    assert_eq!(num(&e.ok(r#"{"op":"encrypt_fields","file":"INV","positions":[2]}"#), "sealed"), 1);
    assert_eq!(e.db.catalog().check_file("INV").unwrap().total, 0);
    assert_eq!(e.opened("INV", "bad", 2), b"ZZZ-SECRET");
}

/// DF-8 B3: `encrypt_fields` holds the file from its first step: a record lock another session holds makes it wait, then refuse on
/// timeout - nothing sealed, the catalog version not moved - and once the lock is released it succeeds.
#[test]
fn encrypt_fields_waits_for_a_held_record_then_refuses_and_seals_nothing() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
    e.put("ORDERS", "O1", &["19.99"]);
    e.put("ORDERS", "O2", &["5.00"]);
    let ks = e.db.catalog().state().files["ORDERS"].row.ks;
    e.db.txn().set_lock_timeout(std::time::Duration::from_millis(300));
    let version = e.db.catalog().state().version;
    let mut holder = e.db.session();
    holder.lock_record(ks, b"O1", locks::Mode::Update).unwrap();
    let err = e.op(r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#).unwrap_err();
    assert!(err.to_lowercase().contains("lock") || err.to_lowercase().contains("timeout"), "{}", err);
    assert_eq!(e.stored("ORDERS", "O1")[0], b"19.99", "nothing was sealed");
    assert_eq!(e.stored("ORDERS", "O2")[0], b"5.00");
    assert_eq!(e.db.catalog().state().version, version, "the version did not move");
    assert!(e.db.catalog().state().files["ORDERS"].row.encrypted.is_empty());
    drop(holder);
    assert_eq!(num(&e.ok(r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#), "sealed"), 2);
    assert!(is_v2(&e.stored("ORDERS", "O1")[0]) && is_v2(&e.stored("ORDERS", "O2")[0]));
}

fn two_field_file(e: &Env) {
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
    e.put("ORDERS", "O1", &["19.99", "secret one"]);
    e.put("ORDERS", "O2", &["5.00", "secret two"]);
}

/// DF-8 B3 widened (F1): `define_field` with `encrypted: true` takes the file lock first, as `encrypt_fields` does: a held record lock
/// makes it wait, then refuse on timeout - nothing sealed, no field defined, the version not moved.
#[test]
fn define_field_encrypted_waits_for_a_held_record_then_refuses_and_seals_nothing() {
    let e = Env::new();
    two_field_file(&e);
    let ks = e.db.catalog().state().files["ORDERS"].row.ks;
    e.db.txn().set_lock_timeout(std::time::Duration::from_millis(300));
    let version = e.db.catalog().state().version;
    let mut holder = e.db.session();
    holder.lock_record(ks, b"O1", locks::Mode::Update).unwrap();
    let err = e.op(r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":2,"type":"text","encrypted":true}"#).unwrap_err();
    assert!(err.to_lowercase().contains("lock") || err.to_lowercase().contains("timeout"), "{}", err);
    assert_eq!(e.stored("ORDERS", "O1")[1], b"secret one", "nothing was sealed");
    assert_eq!(e.db.catalog().state().version, version, "the version did not move");
    assert!(e.db.catalog().state().files["ORDERS"].row.encrypted.is_empty());
    drop(holder);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":2,"type":"text","encrypted":true}"#);
    assert!(is_v2(&e.stored("ORDERS", "O1")[1]) && is_v2(&e.stored("ORDERS", "O2")[1]));
}

/// The same for `alter_field` with `encrypted: true`.
#[test]
fn alter_field_encrypted_waits_for_a_held_record_then_refuses_and_seals_nothing() {
    let e = Env::new();
    two_field_file(&e);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":2,"type":"text"}"#);
    let ks = e.db.catalog().state().files["ORDERS"].row.ks;
    e.db.txn().set_lock_timeout(std::time::Duration::from_millis(300));
    let version = e.db.catalog().state().version;
    let mut holder = e.db.session();
    holder.lock_record(ks, b"O1", locks::Mode::Update).unwrap();
    let err = e.op(r#"{"op":"alter_field","file":"ORDERS","name":"NOTE","encrypted":true}"#).unwrap_err();
    assert!(err.to_lowercase().contains("lock") || err.to_lowercase().contains("timeout"), "{}", err);
    assert_eq!(e.stored("ORDERS", "O1")[1], b"secret one", "nothing was sealed");
    assert_eq!(e.db.catalog().state().version, version, "the version did not move");
    assert!(e.db.catalog().state().files["ORDERS"].row.encrypted.is_empty());
    drop(holder);
    e.ok(r#"{"op":"alter_field","file":"ORDERS","name":"NOTE","encrypted":true}"#);
    assert!(is_v2(&e.stored("ORDERS", "O1")[1]));
}

/// F7: a sealing change on a database whose values are being sealed again after a rekey is refused BEFORE it waits for a lock (a held
/// record answers `backup.busy` at once, not a lock timeout).
#[test]
fn a_frozen_database_refuses_a_sealing_change_before_waiting_for_a_lock() {
    let e = Env::new();
    two_field_file(&e);
    let ks = e.db.catalog().state().files["ORDERS"].row.ks;
    e.db.txn().set_lock_timeout(std::time::Duration::from_secs(20));
    e.db.catalog().set_encryption_frozen(true);
    let mut holder = e.db.session();
    holder.lock_record(ks, b"O1", locks::Mode::Update).unwrap();
    let start = std::time::Instant::now();
    for op in [
        r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#,
        r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":2,"type":"text","encrypted":true}"#,
    ] {
        let err = e.op(op).unwrap_err();
        assert!(err.contains("backup.busy"), "{}", err);
    }
    assert!(start.elapsed().as_secs() < 5, "refused without waiting for the held record");
    drop(holder);
    assert_eq!(e.stored("ORDERS", "O1")[1], b"secret one");
}

/// DF-8 B3: while the change holds the file, a write of the file is refused at once (the lock's answer) - here the change is a
/// transaction of the same shape: the file lock taken as the first step of `apply_guarded` is the one `lock_file` takes.
#[test]
fn a_write_while_the_file_is_held_exclusively_is_refused() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
    e.put("ORDERS", "O1", &["19.99"]);
    let ks = e.db.catalog().state().files["ORDERS"].row.ks;
    let mut holder = e.db.session();
    holder.begin();
    holder.lock_file(ks).unwrap();
    let mut w = e.db.session();
    let err = w.write(ks, b"O2", b"1.00").unwrap_err().to_string();
    assert!(err.to_lowercase().contains("lock") || err.to_lowercase().contains("held"), "{}", err);
    holder.rollback();
    w.write(ks, b"O2", b"1.00").unwrap();
}

/// DF-8 B7: a ref's position cannot be encrypted: nothing sealed, the version not moved.
#[test]
fn encrypt_fields_refuses_a_ref_and_seals_nothing() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
    let version = e.db.catalog().state().version;
    let err = e.op(r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#).unwrap_err();
    assert!(err.contains("cannot be encrypted while it is unique, a ref or computed"), "{}", err);
    assert_eq!(e.db.catalog().state().version, version);
    assert!(e.db.catalog().state().files["ORDERS"].row.encrypted.is_empty());
}
