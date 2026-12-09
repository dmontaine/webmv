// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-74: a refused change names only what the person may read.  The commit trigger asks the session which files the writer may read:
//! a refused DELETE or change names readable referrers and only NOTES that unreadable ones exist (R2, S7, Q6, Q7); a checked ref the
//! write adds or changes to a file the access in force may not read is refused whatever the id (R3, S6); the unique text does not name
//! a record of a file the writer may not read (S5); a session with no predicate reads nothing (R1).

use catalog::Catalog;
use crypto::SecretKey;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use store::Reader;
use text::json;
use txn::{Readable, Session, TxnError};

static N: AtomicU32 = AtomicU32::new(0);

struct Env {
    dir: PathBuf,
    db: db::Database,
    cat: Arc<Catalog>,
}

impl Env {
    fn new() -> Env {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/tfmd-df74-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let cat = db.catalog().clone();
        Env { dir, db, cat }
    }

    fn ok(&self, j: &str) {
        let v = json::parse(j).unwrap_or_else(|e| panic!("bad test json {}: {}", j, e));
        self.cat.apply("tester", "local", &v).unwrap_or_else(|e| panic!("{} failed: {}", j, e));
    }

    fn ks(&self, file: &str) -> u32 {
        self.cat.state().files[file].row.ks
    }

    /// A session that may read exactly `files` (None: no predicate at all).
    fn person(&self, files: Option<&'static [&'static str]>) -> Session {
        let mut s = self.db.session();
        s.set_identity("ann", "local");
        if let Some(f) = files {
            let r: Readable = Arc::new(move |n: &str| f.contains(&n));
            s.set_readable(Some(r));
        }
        s
    }

    fn operator(&self) -> Session {
        let mut s = self.db.session();
        s.set_readable(Some(txn::all_readable()));
        s
    }

    fn put(&self, s: &mut Session, file: &str, id: &str, fields: &[&str]) -> Result<(), TxnError> {
        s.write(self.ks(file), id.as_bytes(), fields.join("\u{1d}").as_bytes())
    }

    /// CUSTOMERS c1; ORDERS o1..on and INVOICES i1..im referring to it (checked refs).
    fn world(orders: usize, invoices: usize) -> Env {
        let e = Env::new();
        e.ok(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
        e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text","unique":true}"#);
        e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
        e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
        e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":2,"type":"number(2)"}"#);
        e.ok(r#"{"op":"create_file","file":"INVOICES"}"#);
        e.ok(r#"{"op":"define_field","file":"INVOICES","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"INVOICES_RAISED"}}"#);
        let mut op = e.operator();
        e.put(&mut op, "CUSTOMERS", "c1", &["Ann"]).unwrap();
        for i in 1..=orders {
            e.put(&mut op, "ORDERS", &format!("o{}", i), &["c1", "5.00"]).unwrap();
        }
        for i in 1..=invoices {
            e.put(&mut op, "INVOICES", &format!("i{}", i), &["c1"]).unwrap();
        }
        drop(op);
        e.ok(r#"{"op":"set_checked","file":"CUSTOMERS","field":"NAME","checked":true}"#);
        e.ok(r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":true}"#);
        e.ok(r#"{"op":"set_checked","file":"INVOICES","field":"CUSTOMER","checked":true}"#);
        e
    }

    fn delete_c1(&self, s: &mut Session) -> String {
        s.delete(self.ks("CUSTOMERS"), b"c1").unwrap_err().to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const SEES_ORDERS: &[&str] = &["CUSTOMERS", "ORDERS"];

#[test]
fn the_operator_still_sees_every_referrer_named() {
    let e = Env::world(1, 2);
    let m = e.delete_c1(&mut e.operator());
    assert!(m.contains("cannot delete CUSTOMERS c1: referred to by") && m.contains("ORDERS o1 (field CUSTOMER)") && m.contains("INVOICES i1 (field CUSTOMER)") && m.contains("INVOICES i2"), "{}", m);
    assert!(!m.contains("may not read"), "{}", m);
}

#[test]
fn r2_an_unreadable_referrer_is_a_note_never_a_file_an_id_or_a_number() {
    let e = Env::world(1, 2);
    let m = e.delete_c1(&mut e.person(Some(SEES_ORDERS)));
    assert!(m.ends_with("cannot delete CUSTOMERS c1: referred to by ORDERS o1 (field CUSTOMER) and records in files you may not read"), "{}", m);
    for leak in ["INVOICES", "i1", "i2", " 2 "] {
        assert!(!m.contains(leak), "{} leaks {:?}", m, leak);
    }
    // the change that leaves the value (a rename of the key) is refused the same way
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_some());
}

#[test]
fn q6_exactly_five_readable_and_some_unreadable_names_the_five_then_the_note() {
    let e = Env::world(5, 1);
    let m = e.delete_c1(&mut e.person(Some(SEES_ORDERS)));
    assert!(m.contains("ORDERS o5 (field CUSTOMER) and records in files you may not read"), "{}", m);
    assert!(!m.contains("and more"), "{}", m);
}

#[test]
fn q7_more_than_five_readable_and_some_unreadable_says_so_in_one_phrase() {
    let e = Env::world(7, 1);
    let m = e.delete_c1(&mut e.person(Some(SEES_ORDERS)));
    assert!(m.ends_with("and more, some in files you may not read"), "{}", m);
    assert!(!m.contains("ORDERS o6"), "{}", m);
    // more than five readable and none unreadable: `and more`, as before
    let e = Env::world(7, 0);
    let m = e.delete_c1(&mut e.person(Some(SEES_ORDERS)));
    assert!(m.ends_with("(field CUSTOMER) and more"), "{}", m);
}

#[test]
fn every_referrer_unreadable_says_only_that() {
    let e = Env::world(0, 2);
    let m = e.delete_c1(&mut e.person(Some(SEES_ORDERS)));
    assert_eq!(m, "trigger refused: cannot delete CUSTOMERS c1: referred to by records in files you may not read");
}

#[test]
fn r1_a_session_with_no_predicate_reads_nothing() {
    let e = Env::world(1, 1);
    let m = e.delete_c1(&mut e.person(None));
    assert_eq!(m, "trigger refused: cannot delete CUSTOMERS c1: referred to by records in files you may not read");
}

#[test]
fn the_restrict_holds_whoever_asks() {
    let e = Env::world(0, 1);
    assert!(e.person(Some(&[])).delete(e.ks("CUSTOMERS"), b"c1").is_err());
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_some());
}

#[test]
fn r3_a_ref_added_or_changed_to_an_unreadable_target_is_refused_whatever_the_id() {
    let e = Env::world(1, 0);
    const ONLY_ORDERS: &[&str] = &["ORDERS"];
    let refused = TxnError::Refused { reason: "ref", file: "CUSTOMERS".to_string(), field: "CUSTOMER".to_string(), written: ("ORDERS".to_string(), "o1".to_string()) };
    let mut s = e.person(Some(ONLY_ORDERS));
    // an id that does not exist and one that does answer the same
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["zz", "5.00"]).unwrap_err(), refused);
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["c1", "5.00"]).map(|_| ()), Ok(()), "c1 is already stored: unchanged is never held against the writer");
    let mut other = e.operator();
    e.put(&mut other, "CUSTOMERS", "c2", &["Bob"]).unwrap();
    drop(other);
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["c2", "5.00"]).unwrap_err(), refused);
    let refused9 = TxnError::Refused { reason: "ref", file: "CUSTOMERS".to_string(), field: "CUSTOMER".to_string(), written: ("ORDERS".to_string(), "o9".to_string()) };
    assert_eq!(e.put(&mut s, "ORDERS", "o9", &["c1", "1.00"]).unwrap_err(), refused9, "a new record adds the ref, and the error names the record written");
    // QTY-like change with the ref as it is: allowed
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["c1", "9.00"]), Ok(()));
    // clearing a ref is never refused
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["", "9.00"]), Ok(()));
    // rights before rules: the refusal wins over the same record's other violation
    assert_eq!(e.put(&mut s, "ORDERS", "o1", &["zz", "not a number"]).unwrap_err(), refused);
    assert!(!refused.to_string().contains("zz"));
}

#[test]
fn r3_is_judged_by_the_access_at_the_write_not_by_the_texts_predicate() {
    let e = Env::world(1, 0);
    const ONLY_ORDERS: &[&str] = &["ORDERS"];
    // the principal may not read CUSTOMERS, but the frame writing (a definer's) may: the ref is looked up, and a missing one is the rule's
    let mut s = e.person(Some(ONLY_ORDERS));
    s.set_write_access(Some(txn::all_readable()));
    let m = e.put(&mut s, "ORDERS", "o1", &["zz", "5.00"]).unwrap_err().to_string();
    assert!(m.contains("zz") && m.contains("not in CUSTOMERS"), "{}", m);
    // and the other way: the principal reads CUSTOMERS, the frame does not
    let mut s = e.person(Some(SEES_ORDERS));
    s.set_write_access(Some(Arc::new(|f: &str| f == "ORDERS")));
    assert!(matches!(e.put(&mut s, "ORDERS", "o1", &["c1", "5.00"]), Ok(())), "unchanged");
    assert!(matches!(e.put(&mut s, "ORDERS", "o2", &["c1", "5.00"]), Err(TxnError::Refused { .. })));
    // the texts stay the principal's: set_readable clears the write's own access
    s.set_readable(None);
    assert!(s.write_access().is_none());
}

const ONLY_ORDERS: &[&str] = &["ORDERS"];

#[test]
fn s1_a_ref_is_judged_by_the_access_when_it_was_written_not_when_it_is_committed() {
    let e = Env::world(1, 0);
    let refused = |r: Result<(), TxnError>| matches!(r, Err(TxnError::Refused { .. }));
    // (a) the caller writes a ref into an unreadable target, then a definer's routine commits: refused
    let mut s = e.person(Some(ONLY_ORDERS));
    s.begin();
    e.put(&mut s, "ORDERS", "a1", &["c1", "1.00"]).unwrap();
    s.set_write_access(Some(txn::all_readable())); // the definer's frame
    assert!(refused(s.commit()), "a caller's write is not widened by the frame that commits it");
    // (b) a definer writes the ref (its access reads CUSTOMERS), the caller commits later: allowed
    let mut s = e.person(Some(ONLY_ORDERS));
    s.begin();
    s.set_write_access(Some(txn::all_readable()));
    e.put(&mut s, "ORDERS", "b1", &["c1", "1.00"]).unwrap();
    s.set_write_access(None); // back in the caller's frame
    assert!(s.commit().is_ok(), "a definer's write is judged by the definer");
    assert!(e.db.store().get(e.ks("ORDERS"), b"b1").unwrap().is_some());
    // (c) a savepoint rolled back keeps the captures of what came before it, in step
    let mut s = e.person(Some(ONLY_ORDERS));
    s.begin();
    s.set_write_access(Some(txn::all_readable()));
    e.put(&mut s, "ORDERS", "c1", &["c1", "1.00"]).unwrap();
    s.set_write_access(None);
    s.begin();
    e.put(&mut s, "ORDERS", "c2", &["c1", "1.00"]).unwrap();
    s.rollback();
    assert!(s.commit().is_ok(), "c1 keeps its definer's access after the savepoint is undone");
    let mut s = e.person(Some(ONLY_ORDERS));
    s.begin();
    e.put(&mut s, "ORDERS", "d1", &["c1", "1.00"]).unwrap();
    s.begin();
    s.set_write_access(Some(txn::all_readable()));
    e.put(&mut s, "ORDERS", "d2", &["c1", "1.00"]).unwrap();
    s.rollback();
    s.set_write_access(Some(txn::all_readable()));
    assert!(refused(s.commit()), "d1 keeps the caller's access, not the undone definer's");
    // (d) a form handler's definer write, then the form's own commit (the runner restores the form's own access): allowed
    let mut s = e.person(Some(ONLY_ORDERS));
    s.begin();
    let saved = (s.readable(), s.write_access());
    s.set_write_access(Some(txn::all_readable()));
    e.put(&mut s, "ORDERS", "h1", &["c1", "1.00"]).unwrap();
    s.set_readable(saved.0);
    s.set_write_access(saved.1);
    assert!(s.commit().is_ok());
}

#[test]
fn a_ref_to_a_readable_target_keeps_todays_text() {
    let e = Env::world(1, 0);
    let m = e.put(&mut e.person(Some(SEES_ORDERS)), "ORDERS", "o1", &["zz", "5.00"]).unwrap_err().to_string();
    assert!(m.contains("ORDERS o1: CUSTOMER refers to 'zz', which is not in CUSTOMERS"), "{}", m);
}

#[test]
fn s5_the_unique_text_names_no_record_of_a_file_the_writer_may_not_read() {
    let e = Env::world(0, 0);
    let dup = |s: &mut Session| e.put(s, "CUSTOMERS", "c2", &["Ann"]).unwrap_err().to_string();
    let m = dup(&mut e.person(Some(SEES_ORDERS)));
    assert!(m.contains("'Ann' is already held by c1"), "{}", m);
    let m = dup(&mut e.person(Some(&["ORDERS"])));
    assert!(m.contains("'Ann' is already held by another record") && !m.contains("c1"), "{}", m);
    let m = dup(&mut e.person(None));
    assert!(m.contains("is already held by another record"), "{}", m);
}

#[test]
fn q12_rename_id_updates_every_referrer_but_counts_only_the_readable_ones() {
    let op = json::parse(r#"{"op":"rename_id","file":"CUSTOMERS","old":"c1","new":"c9"}"#).unwrap();
    // the operator: both referrers counted, no note
    let e = Env::world(1, 1);
    let r = e.cat.apply_as("adm", "local", txn::all_readable(), &op).unwrap().to_text();
    assert!(r.contains("\"refs_updated\":2") && !r.contains("also_in_unreadable"), "{}", r);
    // a person who may not read INVOICES: one counted, the note, and nothing else about INVOICES
    let e = Env::world(1, 1);
    let may: Readable = Arc::new(|f: &str| f == "CUSTOMERS" || f == "ORDERS");
    let r = e.cat.apply_as("adm", "local", may, &op).unwrap().to_text();
    assert!(r.contains("\"refs_updated\":1") && r.contains("\"also_in_unreadable\":true") && !r.contains("INVOICES") && !r.contains("i1"), "{}", r);
    // integrity is kept: the unreadable referrer was updated too
    let raw = e.db.store().get(e.ks("INVOICES"), b"i1").unwrap().unwrap();
    assert!(String::from_utf8_lossy(&raw).starts_with("c9"), "{:?}", raw);
}

#[test]
fn q12_a_failed_rename_names_no_unreadable_file_id_or_count() {
    let op = json::parse(r#"{"op":"rename_id","file":"CUSTOMERS","old":"c1","new":"c9"}"#).unwrap();
    let e = Env::world(1, 2);
    // another session holds i1: the referrer cannot be updated
    let mut other = e.operator();
    other.begin();
    other.lock_record(e.ks("INVOICES"), b"i1", locks::Mode::Update).unwrap();
    let may: Readable = Arc::new(|f: &str| f == "CUSTOMERS" || f == "ORDERS");
    let m = e.cat.apply_as("adm", "local", may, &op).unwrap_err().to_string();
    assert!(!m.contains("INVOICES") && !m.contains("i1") && !m.contains("i2") && !m.contains('2'), "{}", m);
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_some(), "nothing was renamed");
    other.rollback();
}

#[test]
fn a_keyspace_that_is_not_a_file_never_asks_who_may_read() {
    // the system's own keyspaces carry no catalog file: `run_trigger` returns before any lookup, so a session with no predicate still writes
    let e = Env::new();
    let mut s = e.person(None);
    s.write(store::ks::FIRST_USER + 5000, b"x", b"y").unwrap();
}
