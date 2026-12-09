// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog: types and their stored forms, validation, order-preserving keys, typed indexes
//! kept in the commit, building and ready states, relationships with reverse names, integrity
//! at commit, checked fields, `catalog check`, retyping, id rename, audited changes, and
//! databases made by `wmv conv`.

use catalog::value::{FieldType, Validity};
use catalog::{Catalog, IndexState};
use crypto::SecretKey;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);

struct Env {
    dir: PathBuf,
    db: db::Database,
    cat: Arc<Catalog>,
}

impl Env {
    fn new() -> Env {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/tfmd-cat-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let cat = db.catalog().clone();
        Env { dir, db, cat }
    }

    fn op(&self, j: &str) -> Result<Json, String> {
        let v = json::parse(j).unwrap_or_else(|e| panic!("bad test json {}: {}", j, e));
        self.cat.apply("tester", "local", &v).map_err(|e| e.to_string())
    }

    fn ok(&self, j: &str) -> Json {
        self.op(j).unwrap_or_else(|e| panic!("{} failed: {}", j, e))
    }

    fn err(&self, j: &str) -> String {
        match self.op(j) {
            Ok(_) => panic!("{} should have been refused", j),
            Err(e) => e,
        }
    }

    fn ks(&self, file: &str) -> u32 {
        self.cat.state().files[file].row.ks
    }

    fn write(&self, file: &str, id: &str, fields: &[&str]) -> Result<(), txn::TxnError> {
        let mut s = self.db.session();
        // DF-74: a session reads nothing until it says whose it is; these tests write as the operator
        s.set_readable(Some(txn::all_readable()));
        s.write(self.ks(file), id.as_bytes(), fields.join("\u{1d}").as_bytes())
    }

    fn delete(&self, file: &str, id: &str) -> Result<(), txn::TxnError> {
        let mut s = self.db.session();
        s.set_readable(Some(txn::all_readable()));
        s.delete(self.ks(file), id.as_bytes())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn v(t: &FieldType, s: &str) -> Validity {
    t.validity(s)
}

#[test]
fn every_type_has_a_stored_form_and_validates_into_value_empty_invalid() {
    use Validity::*;
    let cases: Vec<(FieldType, Vec<&str>, Vec<&str>)> = vec![
        (FieldType::Text, vec!["Smith", "  ", "x\u{e9}"], vec![]),
        (FieldType::Number(None), vec!["1234.5", "-0.5", "0", "12.00", "+7", ".5"], vec!["12,5", "1e5", "abc", "1.2.3", "--1", "-", "."]),
        (FieldType::Number(Some(2)), vec!["12.00", "12", "12.5", "0.01"], vec!["12.345", "x"]),
        (FieldType::Integer, vec!["-17", "0", "+3"], vec!["1.5", "1.0", "x"]),
        (FieldType::Date, vec!["20261123", "20240229", "00010101"], vec!["20260229", "20261301", "11/12/26", "2026-11-23", "2026112", "202611234"]),
        (FieldType::Time, vec!["07050000", "23595999", "07050025"], vec!["24000000", "7:05:00", "070500", "07:05:00", "07050000.", "0705000a"]),
        (FieldType::DateTime, vec!["2026112315050000", "2026112315050050"], vec!["2026-11-23T15:05:00Z", "2026112325050000", "20261123", "2026112315006000"]),
        (FieldType::Boolean, vec!["1", "0"], vec!["true", "2", "yes"]),
        (FieldType::Binary, vec!["anything", "\u{1}"], vec![]),
        (FieldType::Ref, vec!["C1001"], vec![]),
    ];
    for (t, good, bad) in cases {
        assert_eq!(v(&t, ""), Empty, "{}", t.name());
        for g in good {
            assert_eq!(v(&t, g), Value, "{} {:?}", t.name(), g);
        }
        for b in bad {
            assert_eq!(v(&t, b), Invalid, "{} {:?}", t.name(), b);
        }
    }
    // Type names round trip.
    for n in ["text", "number", "number(2)", "integer", "date", "time", "datetime", "boolean", "binary"] {
        assert_eq!(FieldType::parse(n).unwrap().name(), n);
    }
    assert!(FieldType::parse("number(40)").is_none());
}

fn sorted_keys(t: &FieldType, values: &[&str], ci: bool) -> bool {
    let keys: Vec<Vec<u8>> = values.iter().map(|s| t.key(s, ci).unwrap_or_else(|| panic!("{} {:?}", t.name(), s))).collect();
    keys.windows(2).all(|w| w[0] <= w[1])
}

#[test]
fn keys_order_by_the_type_not_by_the_text() {
    // Numbers by value, not as text: "9" < "10"; negatives; equal values equal keys.
    assert!(sorted_keys(&FieldType::Number(None), &["-1000", "-12.5", "-12.25", "-0.001", "0", "0.001", "9", "10", "12.25", "12.5", "100000000000000000000"], false));
    assert_eq!(FieldType::Number(None).key("1.50", false), FieldType::Number(None).key("1.5", false));
    assert_eq!(FieldType::Number(Some(2)).key("12", false), FieldType::Number(Some(2)).key("12.00", false));
    assert!(sorted_keys(&FieldType::Integer, &["-100", "-9", "0", "9", "10", "100"], false));
    // Dates, times and datetimes by value (ISO text order).
    assert!(sorted_keys(&FieldType::Date, &["09991231", "20260131", "20260201", "20261123"], false));
    assert!(sorted_keys(&FieldType::Time, &["00000000", "07050000", "07050025", "07050050", "07050100"], false));
    // an ISO literal is the same value as the digits
    assert_eq!(FieldType::Time.key_input("07:05:00.50", false), FieldType::Time.key("07050050", false));
    assert_eq!(FieldType::Date.key_input("2026-11-23", false), FieldType::Date.key("20261123", false));
    // Text by the Unicode collation (a < A < b < B, accents beside their letters); folded text compares ignoring case.
    assert!(sorted_keys(&FieldType::Text, &["a", "A", "b", "B", "\u{e9}"], false));
    assert_eq!(FieldType::Text.key("e\u{301}", false), FieldType::Text.key("\u{e9}", false), "two spellings of one text share a key");
    assert_eq!(FieldType::Text.key("Smith", true), FieldType::Text.key("sMITH", true));
    assert_ne!(FieldType::Text.key("Smith", false), FieldType::Text.key("smith", false));
    // An undefined position: numbers before text, numbers by value.
    assert!(sorted_keys(&FieldType::Auto, &["-5", "2", "10", "abc", "b"], false));
}

#[test]
fn database_time_zone_is_a_setting() {
    let e = Env::new();
    assert_eq!(e.cat.state().tz.name(), "UTC");
    e.ok(r#"{"op":"timezone","value":"+02:00"}"#);
    assert_eq!(e.cat.state().tz.name(), "+02:00");
    assert!(e.err(r#"{"op":"timezone","value":"Mars/Olympus"}"#).contains("not a time zone"));
    // It is read again after a reload (it is in the database).
    let st = catalog::State::load(e.db.store().as_ref()).unwrap();
    assert_eq!(st.tz.name(), "+02:00");
}

fn customers(e: &Env) {
    e.ok(r#"{"op":"create_file","file":"CUSTOMERS","description":"people who buy"}"#);
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text","description":"the full name"}"#);
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"STATE","pos":2,"type":"text","indexed":true}"#);
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"CREDIT","pos":3,"type":"number(2)","indexed":true}"#);
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"SINCE","pos":4,"type":"date","indexed":true}"#);
}

fn orders(e: &Env) {
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":2,"type":"number(2)"}"#);
}

#[test]
fn files_fields_names_and_reserved_words() {
    let e = Env::new();
    customers(&e);
    let st = e.cat.state();
    let d = st.files["CUSTOMERS"].def.as_ref().unwrap();
    assert_eq!(d.fields.len(), 4);
    assert_eq!(d.field("name").unwrap().pos, 1, "names answer in any case");
    // A field has one name; aliases are gone (a heading is a property of the field).
    let m = e.err(r#"{"op":"alias","file":"CUSTOMERS","field":"NAME","name":"CUST_NAME","heading":"Customer"}"#);
    assert!(m.contains("aliases were removed"), "{}", m);
    e.ok(r#"{"op":"alter_field","file":"CUSTOMERS","name":"NAME","heading":"Customer"}"#);
    let st = e.cat.state();
    let d = st.files["CUSTOMERS"].def.as_ref().unwrap();
    assert_eq!(d.field("NAME").unwrap().heading(), "Customer");
    assert!(d.field("cust_name").is_none());
    // Names are unique within the file, and never reserved.
    assert!(e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"name","pos":9,"type":"text"}"#).contains("already a name"));
    for w in ["TOTAL", "by", "With", "ID", "ANY", "EVERY", "NO"] {
        let m = e.err(&format!(r#"{{"op":"define_field","file":"CUSTOMERS","name":"{}","pos":9,"type":"text"}}"#, w));
        assert!(m.contains("keyword") || m.contains("reserved") || m.contains("record id"), "{}: {}", w, m);
    }
    // the language's own words (names table rows 72-73): a statement word cannot be a field name
    for w in ["if", "End", "where", "TO", "in", "is", "for", "Every", "by"] {
        let m = e.err(&format!(r#"{{"op":"define_field","file":"CUSTOMERS","name":"{}","pos":9,"type":"text"}}"#, w));
        assert!(m.contains("reserved"), "{}: {}", w, m);
    }
    assert!(e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"F3","pos":9,"type":"text"}"#).contains("position"));
    assert!(e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"has space","pos":9,"type":"text"}"#).contains("letters, digits"));
    // the dot means only "a member of": a name with one is refused, and the message names the `_` form
    let m = e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"order.price","pos":9,"type":"text"}"#);
    assert!(m.contains("dot") && m.contains("order_price"), "{}", m);
    assert!(e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"X","pos":1,"type":"text"}"#).contains("position 1"));
    // a type word or a built-in object cannot name a file (row 74)
    for w in ["date", "Session", "catalog", "datetime", "form"] {
        let m = e.err(&format!(r#"{{"op":"create_file","file":"{}"}}"#, w));
        assert!(m.contains("reserved"), "{}: {}", w, m);
    }
    // The same name may be used in another file.
    e.ok(r#"{"op":"create_file","file":"SUPPLIERS"}"#);
    e.ok(r#"{"op":"define_field","file":"SUPPLIERS","name":"NAME","pos":1,"type":"text"}"#);
    // Field ids are stable and never reused.
    let id_state = d.field("STATE").unwrap().id;
    e.ok(r#"{"op":"alter_field","file":"CUSTOMERS","name":"STATE","rename":"PROVINCE"}"#);
    let st = e.cat.state();
    let d = st.files["CUSTOMERS"].def.as_ref().unwrap();
    assert_eq!(d.field("PROVINCE").unwrap().id, id_state);
    e.ok(r#"{"op":"drop_field","file":"CUSTOMERS","name":"PROVINCE"}"#);
    // (the position of the dropped field is not given again, named or not)
    assert!(e.err(r#"{"op":"define_field","file":"CUSTOMERS","name":"STATE","pos":2,"type":"text"}"#).contains("never given twice"));
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"STATE","type":"text"}"#);
    let st = e.cat.state();
    let d = st.files["CUSTOMERS"].def.as_ref().unwrap();
    assert_ne!(d.field("STATE").unwrap().id, id_state);
}

#[test]
fn a_file_needs_no_definition() {
    let e = Env::new();
    // A file record as `wmv conv` writes it: a name and a keyspace, no description.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.write(store::ks::FILES, b"plain", &catalog::filerec::bare("plain", 40)).unwrap();
    s.write(40, b"r1", b"x\x1dy").unwrap();
    drop(s);
    let st = e.cat.reload().unwrap();
    let m = &st.files["plain"];
    assert!(m.def.is_none());
    assert_eq!(m.row.ks, 40);
    assert_eq!(m.row.id.len(), 32, "a file has an id, which its encrypted fields' keys derive from");
    assert!(!m.row.sensitive && m.row.encrypted.is_empty());
    assert!(st.index_specs("plain").is_empty());
    // The record's flags: sensitive, and the encrypted positions.
    let mut secret = catalog::FileRow::new("secret", 41);
    secret.sensitive = true;
    secret.encrypted = vec![2, 3];
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.write(store::ks::FILES, b"secret", catalog::filerec::encode(&secret, None).as_bytes()).unwrap();
    drop(s);
    let st = e.cat.reload().unwrap();
    assert!(st.files["secret"].row.sensitive);
    assert_eq!(st.files["secret"].row.encrypted, vec![2, 3]);
    // Defining a field of a file that exists as a record (made by the API or conv) works; its keyspace stays.
    e.ok(r#"{"op":"define_field","file":"plain","name":"A","pos":1,"type":"text"}"#);
    assert_eq!(e.ks("plain"), 40);
    // A new file takes the next keyspace, above conv's.
    e.ok(r#"{"op":"create_file","file":"newer"}"#);
    assert!(e.ks("newer") > 41);
    // A record of another kind in the FILES keyspace is refused where it is written.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    let err = s.write(store::ks::FILES, b"old", b"32\x1d0\x1d0\x1d0\x1d").unwrap_err().to_string();
    assert!(err.contains("one kind of record in each keyspace"), "{}", err);
    assert!(e.cat.reload().unwrap().files.get("old").is_none());
}

fn index_entries(e: &Env, file: &str, field: &str) -> usize {
    let st = e.cat.state();
    let d = st.files[file].def.as_ref().unwrap();
    let f = d.field(field).unwrap();
    use store::Reader;
    e.db.store().range(catalog::index_ks(e.ks(file), f.id), None, None, store::Direction::Forward, None).unwrap().len()
}

#[test]
fn indexes_are_written_in_the_commit_and_stay_exact() {
    let e = Env::new();
    customers(&e);
    for (i, st) in ["CA", "NY", "CA", "TX"].iter().enumerate() {
        e.write("CUSTOMERS", &format!("c{}", i), &[&format!("Name {}", i), st, &format!("{}", 100 + i), "2026-01-0".to_string().as_str()]).unwrap();
    }
    // One entry per record (SINCE is an invalid value for them all: separate section, still entries).
    assert_eq!(index_entries(&e, "CUSTOMERS", "STATE"), 4);
    assert_eq!(index_entries(&e, "CUSTOMERS", "SINCE"), 4);
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
    // Update and delete keep the index exact.
    e.write("CUSTOMERS", "c0", &["Name 0", "NV", "100", "20260105"]).unwrap();
    e.delete("CUSTOMERS", "c1").unwrap();
    assert_eq!(index_entries(&e, "CUSTOMERS", "STATE"), 3);
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
    // A transaction that rolls back leaves no entries.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.begin();
    s.write(e.ks("CUSTOMERS"), b"cz", "Z\u{1d}ZZ\u{1d}1\u{1d}20260101".as_bytes()).unwrap();
    s.rollback();
    drop(s);
    assert_eq!(index_entries(&e, "CUSTOMERS", "STATE"), 3);
    // Invalid values are indexed in their own section: a range over valid dates never sees them.
    let spec = e.cat.state().index_specs("CUSTOMERS").into_iter().find(|s| s.ty == FieldType::Date).unwrap();
    use store::Reader;
    let valid = e.db.store().range(spec.ks, Some(&[1]), Some(&[2]), store::Direction::Forward, None).unwrap().len();
    let invalid = e.db.store().range(spec.ks, Some(&[2]), Some(&[3]), store::Direction::Forward, None).unwrap().len();
    assert_eq!((valid, invalid), (1, 2));
    // A multivalued field gets one entry per value.
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"TAGS","pos":5,"type":"text","shape":"multi","indexed":true}"#);
    e.write("CUSTOMERS", "c9", &["N", "CA", "5", "20260202", "a\u{1e}b\u{1e}a\u{1e}c"]).unwrap();
    assert_eq!(index_entries(&e, "CUSTOMERS", "TAGS"), 3, "a repeated value is one entry");
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
}

/// The ids of a file's records in the order its index on `field` lists them.
fn ids_in_index_order(e: &Env, file: &str, field: &str) -> Vec<String> {
    use store::Reader;
    let st = e.cat.state();
    let f = st.files[file].def.as_ref().unwrap().field(field).unwrap().clone();
    e.db.store()
        .range(catalog::index_ks(e.ks(file), f.id), None, None, store::Direction::Forward, None)
        .unwrap()
        .into_iter()
        .map(|(k, _)| String::from_utf8(catalog::decode_index_key(&k).unwrap().1).unwrap())
        .collect()
}

#[test]
fn an_index_lists_records_in_the_order_of_the_type() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"T"}"#);
    for (n, ty, extra) in [("N", "number(2)", ""), ("D", "date", ""), ("TXT", "text", ""), ("CI", "text", r#","ci":true"#), ("I", "integer", "")] {
        let pos = match n {
            "N" => 1,
            "D" => 2,
            "TXT" => 3,
            "CI" => 4,
            _ => 5,
        };
        e.ok(&format!(r#"{{"op":"define_field","file":"T","name":"{}","pos":{},"type":"{}","indexed":true{}}}"#, n, pos, ty, extra));
    }
    // Written out of order; numbers as text would sort 10 before 9, and Z before a.
    let rows = [
        ("r1", ["9.00", "20260301", "b", "bob", "9"]),
        ("r2", ["10.00", "20251231", "Z", "Alice", "10"]),
        ("r3", ["-3.5", "20260115", "a", "alice", "-3"]),
        ("r4", ["100.25", "20260102", "B", "Bob", "100"]),
        ("r5", ["0.5", "20240229", "A", "carol", "0"]),
    ];
    for (id, f) in rows {
        e.write("T", id, &f).unwrap();
    }
    assert_eq!(ids_in_index_order(&e, "T", "N"), vec!["r3", "r5", "r1", "r2", "r4"], "numbers by value");
    assert_eq!(ids_in_index_order(&e, "T", "I"), vec!["r3", "r5", "r1", "r2", "r4"]);
    assert_eq!(ids_in_index_order(&e, "T", "D"), vec!["r5", "r2", "r4", "r3", "r1"], "dates by value");
    assert_eq!(ids_in_index_order(&e, "T", "TXT"), vec!["r3", "r5", "r1", "r4", "r2"], "text by collation: a A b B Z");
    assert_eq!(ids_in_index_order(&e, "T", "CI"), vec!["r2", "r3", "r1", "r4", "r5"], "folded text: alice alice bob bob carol, ties by id");
    assert!(e.cat.verify_indexes("T").unwrap().is_empty());
}

#[test]
fn a_new_index_on_existing_data_is_building_until_built() {
    let e = Env::new();
    customers(&e);
    for i in 0..20 {
        e.write("CUSTOMERS", &format!("c{:02}", i), &[&format!("N{}", i), "CA", &format!("{}", i), "20260101"]).unwrap();
    }
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"REGION","pos":6,"type":"text"}"#);
    e.ok(r#"{"op":"index","file":"CUSTOMERS","field":"REGION","on":true,"build":false}"#);
    let st = e.cat.state();
    assert_eq!(st.files["CUSTOMERS"].def.as_ref().unwrap().indexes.values().last(), Some(&IndexState::Building));
    assert!(st.ready_index("CUSTOMERS", st.files["CUSTOMERS"].def.as_ref().unwrap().field("REGION").unwrap().id).is_none());
    // Writes during the build are maintained, so building later cannot lose them.
    e.write("CUSTOMERS", "c99", &["N", "NV", "1", "20260101", "", "West"]).unwrap();
    assert_eq!(index_entries(&e, "CUSTOMERS", "REGION"), 1);
    e.ok(r#"{"op":"build_index","file":"CUSTOMERS","field":"REGION"}"#);
    let st = e.cat.state();
    let id = st.files["CUSTOMERS"].def.as_ref().unwrap().field("REGION").unwrap().id;
    assert!(st.ready_index("CUSTOMERS", id).is_some());
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
    // Dropping an index removes its entries.
    e.ok(r#"{"op":"index","file":"CUSTOMERS","field":"REGION","on":false}"#);
    assert_eq!(index_entries_by_id(&e, "CUSTOMERS", id), 0);
}

fn index_entries_by_id(e: &Env, file: &str, fid: u32) -> usize {
    use store::Reader;
    e.db.store().range(catalog::index_ks(e.ks(file), fid), None, None, store::Direction::Forward, None).unwrap().len()
}

#[test]
fn relationships_need_a_reverse_name_unique_in_the_target() {
    let e = Env::new();
    customers(&e);
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    // No reverse name: refused, with a proposal.
    let m = e.err(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS"}}"#);
    assert!(m.contains("reverse name") && m.contains("ORDERS_CUSTOMER"), "{}", m);
    // A reverse name that is already a field of the target is refused.
    assert!(e.err(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"NAME"}}"#).contains("already a name"));
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
    // Two refs to one target need two reverse names.
    assert!(e.err(r#"{"op":"define_field","file":"ORDERS","name":"BILL_TO","pos":2,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#).contains("already a reverse name"));
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"BILL_TO","pos":2,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_BILLED"}}"#);
    // A self reference.
    e.ok(r#"{"op":"create_file","file":"EMPLOYEES"}"#);
    e.ok(r#"{"op":"define_field","file":"EMPLOYEES","name":"MANAGER","pos":1,"type":"ref","ref":{"file":"EMPLOYEES","reverse":"REPORTS"}}"#);
    let st = e.cat.state();
    assert_eq!(st.reverse_of("EMPLOYEES").len(), 1);
    assert_eq!(st.reverse_named("CUSTOMERS", "orders_placed").unwrap().file, "ORDERS");
    assert_eq!(st.reverse_of("CUSTOMERS").len(), 2);
    // A ref has an automatic index.
    let d = st.files["ORDERS"].def.as_ref().unwrap();
    assert_eq!(d.indexes.len(), 2);
    // A ref to a file that does not exist; a key that is not unique.
    assert!(e.err(r#"{"op":"define_field","file":"ORDERS","name":"X","pos":5,"type":"ref","ref":{"file":"NOPE","reverse":"R"}}"#).contains("no file NOPE"));
    assert!(e.err(r#"{"op":"define_field","file":"ORDERS","name":"X","pos":5,"type":"ref","ref":{"file":"CUSTOMERS","key":["NAME"],"reverse":"R"}}"#).contains("must be unique"));
    // The reverse name is a path name for queries; the catalog document lists it.
    let doc = catalog::schema::describe(&st, &|_| true).to_text();
    assert!(doc.contains("ORDERS_PLACED") && doc.contains("REPORTS") && doc.contains("one-to-many"));
}

#[test]
fn integrity_at_commit_only_when_checked() {
    let e = Env::new();
    customers(&e);
    orders(&e);
    // Unchecked: a ref to nothing is accepted (the catalog describes, it does not enforce).
    e.write("ORDERS", "o1", &["nobody", "5.00"]).unwrap();
    // Checking is refused while a violation exists.
    let m = e.err(r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":true}"#);
    assert!(m.contains("violation") && m.contains("nobody"), "{}", m);
    e.delete("ORDERS", "o1").unwrap();
    e.ok(r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":true}"#);
    // Now a missing target is refused at commit, and nothing is written.
    let err = e.write("ORDERS", "o1", &["nobody", "5.00"]).unwrap_err().to_string();
    assert!(err.contains("nobody") && err.contains("not in CUSTOMERS"), "{}", err);
    use store::Reader;
    assert!(e.db.store().get(e.ks("ORDERS"), b"o1").unwrap().is_none());
    // Load order inside one transaction does not matter: the check is at commit.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.begin();
    s.write(e.ks("ORDERS"), b"o1", "c1\u{1d}5.00".as_bytes()).unwrap();
    s.write(e.ks("CUSTOMERS"), b"c1", "A\u{1d}CA\u{1d}1\u{1d}20260101".as_bytes()).unwrap();
    s.commit().unwrap();
    drop(s);
    // Deleting a referred-to record is refused, naming the referrers; no cascade.
    e.write("ORDERS", "o2", &["c1", "6.00"]).unwrap();
    let err = e.delete("CUSTOMERS", "c1").unwrap_err().to_string();
    assert!(err.contains("referred to by") && err.contains("ORDERS o1") && err.contains("ORDERS o2"), "{}", err);
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_some());
    assert!(e.db.store().get(e.ks("ORDERS"), b"o1").unwrap().is_some(), "no cascade");
    // Deleting the referrers in the same transaction makes it legal.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.begin();
    s.delete(e.ks("ORDERS"), b"o1").unwrap();
    s.delete(e.ks("ORDERS"), b"o2").unwrap();
    s.delete(e.ks("CUSTOMERS"), b"c1").unwrap();
    s.commit().unwrap();
    drop(s);
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_none());
    // Switching checking off lifts all of it.
    e.ok(r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":false}"#);
    e.write("ORDERS", "o3", &["ghost", "1.00"]).unwrap();
}

#[test]
fn unique_required_allowed_and_pattern_rules() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"ITEMS"}"#);
    e.ok(r#"{"op":"define_field","file":"ITEMS","name":"SKU","pos":1,"type":"text","unique":true,"required":true,"ci":true,"regex":"^[A-Z]{2}[0-9]+$"}"#);
    e.ok(r#"{"op":"define_field","file":"ITEMS","name":"KIND","pos":2,"type":"text","allowed":["tool","toy"]}"#);
    e.ok(r#"{"op":"define_field","file":"ITEMS","name":"QTY","pos":3,"type":"integer"}"#);
    e.write("ITEMS", "i1", &["AB1", "tool", "5"]).unwrap();
    e.write("ITEMS", "i2", &["AB1", "toy", "x"]).unwrap();
    // Unchecked unique, checked refused: a duplicate exists.
    assert!(e.err(r#"{"op":"set_checked","file":"ITEMS","field":"SKU","checked":true}"#).contains("already held"));
    e.delete("ITEMS", "i2").unwrap();
    for f in ["SKU", "KIND", "QTY"] {
        let r = e.op(&format!(r#"{{"op":"set_checked","file":"ITEMS","field":"{}","checked":true}}"#, f));
        assert!(r.is_ok() || f == "QTY", "{} {:?}", f, r);
    }
    // Unique (case-insensitive: ci field), required, allowed, pattern, type.
    let msg = |r: Result<(), txn::TxnError>| r.unwrap_err().to_string();
    assert!(msg(e.write("ITEMS", "i3", &["ab1", "tool", "1"])).contains("already held by i1"));
    assert!(msg(e.write("ITEMS", "i3", &["", "tool", "1"])).contains("required"));
    assert!(msg(e.write("ITEMS", "i3", &["ZZ9", "gadget", "1"])).contains("not one of tool, toy"));
    assert!(msg(e.write("ITEMS", "i3", &["9Z", "tool", "1"])).contains("does not match the pattern"));
    // An update of the record itself is not a duplicate of itself.
    e.write("ITEMS", "i1", &["AB1", "toy", "7"]).unwrap();
    e.ok(r#"{"op":"set_checked","file":"ITEMS","field":"QTY","checked":true}"#);
    assert!(msg(e.write("ITEMS", "i3", &["ZZ9", "tool", "many"])).contains("not a valid integer"));
    // A rule of a checked field cannot change under it.
    assert!(e.err(r#"{"op":"alter_field","file":"ITEMS","name":"KIND","allowed":["x"]}"#).contains("checked"));
}

#[test]
fn catalog_check_counts_what_does_not_fit() {
    let e = Env::new();
    customers(&e);
    e.ok(r#"{"op":"alter_field","file":"CUSTOMERS","name":"NAME","required":true}"#);
    e.write("CUSTOMERS", "c1", &["A", "CA", "10.5", "20260101"]).unwrap();
    e.write("CUSTOMERS", "c2", &["", "CA", "ten", "01/02/2026"]).unwrap();
    e.write("CUSTOMERS", "c3", &["C", "CA", "1.234", "20260230"]).unwrap();
    let r = e.cat.check_file("CUSTOMERS").unwrap();
    assert_eq!(r.records, 3);
    let get = |field: &str, kind: &str| r.fields.iter().find(|f| f.field == field).and_then(|f| f.counts.get(kind)).copied().unwrap_or(0);
    assert_eq!(get("NAME", "required"), 1);
    assert_eq!(get("CREDIT", "invalid"), 2, "ten, and 1.234 over a scale of 2");
    assert_eq!(get("SINCE", "invalid"), 2);
    assert_eq!(r.total, 5);
    assert!(r.text().contains("5 violation(s)"));
    // A file with no definition has nothing to check; the report says so.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.write(store::ks::FILES, b"plain", &catalog::filerec::bare("plain", 30 + 40)).unwrap();
    drop(s);
    e.cat.reload().unwrap();
    let r = e.cat.check_file("plain").unwrap();
    assert_eq!(r.total, 0);
    assert!(r.notes[0].contains("no definition"));
    // A check by a ref counts the ones that point at nothing.
    orders(&e);
    e.write("ORDERS", "o1", &["c1", "1.00"]).unwrap();
    e.write("ORDERS", "o2", &["ghost", "1.00"]).unwrap();
    let r = e.cat.check_file("ORDERS").unwrap();
    assert_eq!(r.fields[0].counts.get("missing_ref"), Some(&1));
}

#[test]
fn retyping_reports_before_it_changes_anything() {
    let e = Env::new();
    customers(&e);
    e.write("CUSTOMERS", "c1", &["A", "CA", "10", "20260101"]).unwrap();
    e.write("CUSTOMERS", "c2", &["B", "CA", "ten", "20260101"]).unwrap();
    e.write("CUSTOMERS", "c3", &["C", "CA", "20.5", "20260101"]).unwrap();
    // CREDIT is number(2); to integer: 20.5 and ten would be invalid.
    let r = e.ok(r#"{"op":"retype_field","file":"CUSTOMERS","name":"CREDIT","type":"integer"}"#);
    assert_eq!(json::Json::Num("2".into()), *r.get_for_test("would_be_invalid"));
    // Nothing changed.
    let st = e.cat.state();
    assert_eq!(st.files["CUSTOMERS"].def.as_ref().unwrap().field("CREDIT").unwrap().ty, FieldType::Number(Some(2)));
    // Applying it rebuilds the index in the same transaction.
    e.ok(r#"{"op":"retype_field","file":"CUSTOMERS","name":"CREDIT","type":"integer","apply":true}"#);
    let st = e.cat.state();
    assert_eq!(st.files["CUSTOMERS"].def.as_ref().unwrap().field("CREDIT").unwrap().ty, FieldType::Integer);
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
    let r = e.cat.check_file("CUSTOMERS").unwrap();
    assert_eq!(r.fields.iter().find(|f| f.field == "CREDIT").unwrap().counts["invalid"], 2);
}

trait GetForTest {
    fn get_for_test(&self, k: &str) -> &Json;
}
impl GetForTest for Json {
    fn get_for_test(&self, k: &str) -> &Json {
        match self {
            Json::Obj(v) => &v.iter().find(|(x, _)| x == k).unwrap().1,
            _ => panic!("not an object"),
        }
    }
}

#[test]
fn a_computed_field_that_could_never_evaluate_is_refused_with_the_reason() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"INV"}"#);
    e.ok(r#"{"op":"define_field","file":"INV","name":"CUST","type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"INV","name":"LINE_QTY","type":"integer","shape":"multi","group":"LINES"}"#);
    e.ok(r#"{"op":"define_field","file":"INV","name":"LINE_PRICE","type":"number(2)","shape":"multi","group":"LINES"}"#);
    let def = |name: &str, expr: &str| format!(r#"{{"op":"define_field","file":"INV","name":"{}","type":"number(2)","computed":{{"expr":"{}","mode":"virtual"}}}}"#, name, expr);
    // an operator on a field with several values stops every record at run time: refused at definition
    // (names stage 6: a member of a group is its column, written with the group - `lines.line_qty` - and a column is not a value)
    for expr in ["sum(line_qty * line_price)", "line_qty + 1", "2 * line_qty", "sum(line_price / 2)"] {
        let m = e.err(&def("G1", expr));
        assert!(m.contains("member of the group") && m.contains("LINE_"), "{} -> {}", expr, m);
    }
    for expr in ["sum(lines.line_qty * lines.line_price)", "lines.line_qty + 1"] {
        let m = e.err(&def("G1", expr));
        assert!(m.contains("sum") && m.contains("first") && m.contains("row"), "{} -> {}", expr, m);
    }
    // what is fine: a function over the values, and an operator on the result
    e.ok(&def("G2", "sum(lines.line_qty) * 2"));
    e.ok(&def("G3", "sum(lines.line_price) - 1"));
    // TRANS reads another file, which no formula may do: refused, as everything that is not safe is (an import keeps it marked needs review)
    let m = e.err(&def("T1", "trans('CUSTOMERS', cust, 1, 'X')"));
    assert!(m.contains("safe") && m.to_lowercase().contains("trans"), "{}", m);
}

#[test]
fn suggest_says_why_a_valid_reference_with_few_distinct_values_was_not_offered() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"PEOPLE"}"#);
    e.ok(r#"{"op":"define_field","file":"PEOPLE","name":"NAME","type":"text"}"#);
    e.ok(r#"{"op":"create_file","file":"SALES"}"#);
    e.ok(r#"{"op":"define_field","file":"SALES","name":"WHO","type":"text"}"#);
    for id in ["p1", "p2", "p3", "p4"] {
        e.write("PEOPLE", id, &["n"]).unwrap();
    }
    for (i, who) in ["p1", "p2", "p1", "p2", "p1"].iter().enumerate() {
        e.write("SALES", &format!("s{}", i), &[*who]).unwrap();
    }
    let r = e.cat.suggest(Some("SALES")).unwrap();
    assert!(r.suggestions.is_empty(), "two distinct values are too little evidence: {:?}", r.suggestions);
    assert!(r.notes.iter().any(|n| n.contains("SALES.WHO holds only 2 distinct") && n.contains("PEOPLE") && n.contains("catalog ref")), "{:?}", r.notes);
    assert!(r.text().contains("at least 3 distinct values"), "{}", r.text());
    // with three or more distinct values it is suggested, with a command whose reverse name holds no dot
    e.write("SALES", "s9", &["p3"]).unwrap();
    let r = e.cat.suggest(Some("SALES")).unwrap();
    assert_eq!(r.suggestions.len(), 1, "{:?}", r);
    assert!(r.suggestions[0].command().contains("--reverse SALES_WHO"), "{}", r.suggestions[0].command());
}

#[test]
fn a_name_is_not_a_word_the_query_language_refuses_whatever_kind_of_name() {
    let e = Env::new();
    // a new file
    for w in ["WHEN", "when", "STYLE", "show"] {
        let m = e.err(&format!(r#"{{"op":"create_file","file":"{}"}}"#, w));
        assert!(m.contains("reserved") || m.contains("query language refuses"), "{}: {}", w, m);
    }
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    // a field, by define and by rename
    for w in ["WHEN", "STYLE", "RANGE", "FROM", "MODE"] {
        let m = e.err(&format!(r#"{{"op":"define_field","file":"ORDERS","name":"{}","type":"text"}}"#, w));
        assert!(m.contains("reserved") || m.contains("query language refuses"), "{}: {}", w, m);
    }
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"A","type":"text"}"#);
    assert!(e.err(r#"{"op":"alter_field","file":"ORDERS","name":"A","rename":"WHEN"}"#).contains("reserved"));
    assert!(e.err(r#"{"op":"alter_field","file":"ORDERS","name":"A","rename":"STYLE"}"#).contains("query language refuses"));
}

#[test]
fn renaming_an_id_updates_every_checked_ref() {
    let e = Env::new();
    customers(&e);
    orders(&e);
    e.write("CUSTOMERS", "c1", &["A", "CA", "1", "20260101"]).unwrap();
    e.write("ORDERS", "o1", &["c1", "1.00"]).unwrap();
    e.write("ORDERS", "o2", &["c1", "2.00"]).unwrap();
    e.ok(r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":true}"#);
    let r = e.ok(r#"{"op":"rename_id","file":"CUSTOMERS","old":"c1","new":"C-ONE"}"#);
    assert_eq!(*r.get_for_test("refs_updated"), Json::Num("2".into()));
    use store::Reader;
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"c1").unwrap().is_none());
    assert!(e.db.store().get(e.ks("CUSTOMERS"), b"C-ONE").unwrap().is_some());
    let o = e.db.store().get(e.ks("ORDERS"), b"o1").unwrap().unwrap();
    assert!(String::from_utf8_lossy(&o).starts_with("C-ONE"));
    assert!(e.cat.verify_indexes("ORDERS").unwrap().is_empty());
    assert!(e.err(r#"{"op":"rename_id","file":"CUSTOMERS","old":"zzz","new":"y"}"#).contains("no record zzz"));
    // the one id rule: a tab, a leading and a trailing space are refused, as on every path that writes an id
    for new in ["a\\tb", " a", "a "] {
        let m = e.err(&format!(r#"{{"op":"rename_id","file":"CUSTOMERS","old":"C-ONE","new":"{}"}}"#, new));
        assert!(m.contains("cannot be a record id"), "{:?}: {}", new, m);
    }
}

#[test]
fn clearing_a_ref_inside_a_group_clears_the_parallel_entry() {
    let e = Env::new();
    customers(&e);
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"ITEM","pos":1,"type":"ref","shape":"multi","group":"LINES","ref":{"file":"CUSTOMERS","reverse":"ORDERS_ITEMS"}}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"QTY","pos":2,"type":"integer","shape":"multi","group":"LINES"}"#);
    for c in ["c1", "c2", "c3"] {
        e.write("CUSTOMERS", c, &["N", "CA", "1", "20260101"]).unwrap();
    }
    e.ok(r#"{"op":"set_checked","file":"ORDERS","field":"ITEM","checked":true}"#);
    e.write("ORDERS", "o1", &["c1\u{1e}c2\u{1e}c3", "5\u{1e}6\u{1e}7"]).unwrap();
    // The second ref is cleared: its quantity goes with it.
    e.write("ORDERS", "o1", &["c1\u{1e}\u{1e}c3", "5\u{1e}6\u{1e}7"]).unwrap();
    use store::Reader;
    let d = String::from_utf8(e.db.store().get(e.ks("ORDERS"), b"o1").unwrap().unwrap()).unwrap();
    assert_eq!(d, "c1\u{1e}\u{1e}c3\u{1d}5\u{1e}\u{1e}7");
}

#[test]
fn unique_key_and_composite_refs() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"COUNTRIES"}"#);
    e.ok(r#"{"op":"define_field","file":"COUNTRIES","name":"CODE","pos":1,"type":"text","unique":true}"#);
    e.ok(r#"{"op":"define_field","file":"COUNTRIES","name":"TITLE","pos":2,"type":"text"}"#);
    e.write("COUNTRIES", "1", &["US", "United States"]).unwrap();
    e.write("COUNTRIES", "2", &["CA", "Canada"]).unwrap();
    e.ok(r#"{"op":"create_file","file":"SUPPLIERS"}"#);
    e.ok(r#"{"op":"define_field","file":"SUPPLIERS","name":"COUNTRY","pos":1,"type":"ref","ref":{"file":"COUNTRIES","key":["CODE"],"reverse":"SUPPLIERS_IN"}}"#);
    e.write("SUPPLIERS", "s1", &["CA"]).unwrap();
    e.write("SUPPLIERS", "s2", &["ZZ"]).unwrap();
    assert!(e.err(r#"{"op":"set_checked","file":"SUPPLIERS","field":"COUNTRY","checked":true}"#).contains("ZZ"));
    e.delete("SUPPLIERS", "s2").unwrap();
    e.ok(r#"{"op":"set_checked","file":"SUPPLIERS","field":"COUNTRY","checked":true}"#);
    assert!(e.write("SUPPLIERS", "s3", &["ZZ"]).unwrap_err().to_string().contains("not in COUNTRIES"));
    // Deleting the country record that s1 refers to BY ITS CODE is refused.
    let err = e.delete("COUNTRIES", "2").unwrap_err().to_string();
    assert!(err.contains("SUPPLIERS s1"), "{}", err);
    // Changing the code of a referred-to record is refused too; changing the title is fine.
    assert!(e.write("COUNTRIES", "2", &["CAN", "Canada"]).unwrap_err().to_string().contains("cannot change"));
    e.write("COUNTRIES", "2", &["CA", "Kanada"]).unwrap();
    // A composite key (CITY, COUNTRY) with the second part in another field of the source.
    e.ok(r#"{"op":"create_file","file":"CITIES"}"#);
    e.ok(r#"{"op":"define_field","file":"CITIES","name":"CITY","pos":1,"type":"text","indexed":true}"#);
    e.ok(r#"{"op":"define_field","file":"CITIES","name":"CTRY","pos":2,"type":"text"}"#);
    e.write("CITIES", "a", &["Paris", "FR"]).unwrap();
    e.write("CITIES", "b", &["Paris", "US"]).unwrap();
    e.ok(r#"{"op":"create_file","file":"SHIPMENTS"}"#);
    e.ok(r#"{"op":"define_field","file":"SHIPMENTS","name":"DEST_CTRY","pos":2,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"SHIPMENTS","name":"DEST","pos":1,"type":"ref","ref":{"file":"CITIES","key":["CITY","CTRY"],"via":["DEST_CTRY"],"reverse":"SHIPMENTS_HERE"}}"#);
    e.write("SHIPMENTS", "x1", &["Paris", "US"]).unwrap();
    e.write("SHIPMENTS", "x2", &["Paris", "DE"]).unwrap();
    let r = e.cat.check_file("SHIPMENTS").unwrap();
    assert_eq!(r.fields.iter().find(|f| f.field == "DEST").unwrap().counts["missing_ref"], 1, "only (Paris, DE) is nowhere");
}

#[test]
fn catalog_changes_are_transactional_and_audited() {
    let e = Env::new();
    customers(&e);
    // A refused change leaves nothing behind.
    let before = e.cat.state().files["CUSTOMERS"].def.clone();
    assert!(e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"X","pos":9,"type":"ref","ref":{"file":"NOPE","reverse":"R"}}"#).is_err());
    assert_eq!(e.cat.state().files["CUSTOMERS"].def, before);
    // Every change is an audit entry (before and after) of the FILES keyspace, with the actor.
    let n = e.db.journals().audit.count();
    e.ok(r#"{"op":"alter_field","file":"CUSTOMERS","name":"NAME","heading":"WHO"}"#);
    let entries = e.db.journals().audit.entries(n.saturating_sub(1), 50).unwrap();
    let last = &entries.iter().rev().find(|(_, x)| x.file == store::ks::FILES).expect("an audit entry of the file record").1;
    assert_eq!(last.file, store::ks::FILES);
    assert_eq!(last.actor, "tester");
    assert!(String::from_utf8_lossy(last.after.as_ref().unwrap()).contains("WHO"));
    assert!(!String::from_utf8_lossy(last.before.as_ref().unwrap()).contains("WHO"));
    assert!(e.db.verify_audit().is_ok());
    // Another handle opening the same database reads the catalog back.
    let st = catalog::State::load(e.db.store().as_ref()).unwrap();
    assert_eq!(st.files["CUSTOMERS"].def.as_ref().unwrap().field("NAME").unwrap().heading(), "WHO");
}

#[test]
fn encrypted_flag_lives_in_the_files_record() {
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"PEOPLE"}"#);
    e.ok(r#"{"op":"define_field","file":"PEOPLE","name":"NAME","pos":1,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"PEOPLE","name":"SSN","pos":2,"type":"text","encrypted":true}"#);
    let st = e.cat.state();
    assert_eq!(st.files["PEOPLE"].row.encrypted, vec![2]);
    // The flag is the field's own in its `file/1` record, and no loose position is listed.
    use store::Reader;
    let rec = e.db.store().get(store::ks::FILES, b"PEOPLE").unwrap().unwrap();
    let text = String::from_utf8(rec).unwrap();
    assert!(text.starts_with("{\"tfmd\":\"file/1\""), "{}", text);
    assert!(text.contains("\"name\":\"SSN\",\"pos\":2,\"type\":\"text\",\"shape\":\"single\",\"encrypted\":true"), "{}", text);
    assert!(!text.contains("encrypted_positions"), "{}", text);
    // An encrypted field has no unique or ref index (ruling E4b: it may be `indexed`, a blind
    // index for equality) and stays encrypted.
    assert!(e.err(r#"{"op":"alter_field","file":"PEOPLE","name":"SSN","unique":true}"#).contains("cannot be unique or a ref"));
    assert!(e.err(r#"{"op":"define_field","file":"PEOPLE","name":"S2","pos":3,"type":"text","encrypted":true,"unique":true}"#).contains("cannot be unique or a ref"));
    assert!(e.err(r#"{"op":"alter_field","file":"PEOPLE","name":"SSN","encrypted":false}"#).contains("stays encrypted"));
}

#[test]
fn a_checked_fixed_scale_number_is_stored_with_exactly_its_scale() {
    use store::Reader;
    let e = Env::new();
    e.ok(r#"{"op":"create_file","file":"M"}"#);
    e.ok(r#"{"op":"define_field","file":"M","name":"AMT","pos":1,"type":"number(2)"}"#);
    e.ok(r#"{"op":"define_field","file":"M","name":"LOOSE","pos":2,"type":"number(2)"}"#);
    e.ok(r#"{"op":"define_field","file":"M","name":"MANY","pos":3,"type":"number(2)","shape":"multi"}"#);
    let get = |id: &str| String::from_utf8(e.db.store().get(e.ks("M"), id.as_bytes()).unwrap().unwrap()).unwrap().replace('\u{1d}', "|").replace('\u{1e}', ";");
    // Unchecked: described, not enforced - what was written stays as written.
    e.write("M", "a", &["5", "7", "1\u{1e}2.5"]).unwrap();
    assert_eq!(get("a"), "5|7|1;2.5");
    // Checking the field rewrites what is there, in the same transaction.
    e.ok(r#"{"op":"set_checked","file":"M","field":"AMT","checked":true}"#);
    assert_eq!(get("a"), "5.00|7|1;2.5");
    e.ok(r#"{"op":"set_checked","file":"M","field":"MANY","checked":true}"#);
    assert_eq!(get("a"), "5.00|7|1.00;2.50");
    // Every write path (all go through the commit): the value is stored with its scale.
    e.write("M", "b", &["12", "3", "-0.5\u{1e}+4"]).unwrap();
    assert_eq!(get("b"), "12.00|3|-0.50;4.00");
    e.write("M", "c", &["0.1", "", ""]).unwrap();
    assert_eq!(get("c"), "0.10||");
    // More decimals than the scale is still an error, and nothing is written.
    let err = e.write("M", "d", &["1.234", "", ""]).unwrap_err().to_string();
    assert!(err.contains("not a valid number(2)"), "{}", err);
    assert!(e.db.store().get(e.ks("M"), b"d").unwrap().is_none());
    // Retyping with apply stores the new scale too.
    e.write("M", "e", &["1", "2", ""]).unwrap();
    e.ok(r#"{"op":"retype_field","file":"M","name":"LOOSE","type":"number(3)","apply":true}"#);
    assert_eq!(get("e"), "1.00|2.000|");
    assert_eq!(get("a"), "5.00|7.000|1.00;2.50");
}

#[test]
fn defining_a_file_that_already_holds_data_adopts_its_keyspace_and_records() {
    use store::Reader;
    let e = Env::new();
    // A file as the API or `wmv conv` leaves it: a file record and records, no description.
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    s.write(store::ks::FILES, b"imported", &catalog::filerec::bare("imported", 52)).unwrap();
    s.write(52, b"r1", "Ann\u{1d}40".as_bytes()).unwrap();
    s.write(52, b"r2", "Bob\u{1d}x".as_bytes()).unwrap();
    drop(s);
    e.cat.reload().unwrap();
    let r = e.ok(r#"{"op":"create_file","file":"imported","description":"people"}"#);
    assert_eq!(r.get_for_test("adopted"), &Json::Bool(true));
    assert_eq!(e.ks("imported"), 52);
    assert!(e.db.store().get(52, b"r1").unwrap().is_some(), "its records stay");
    e.ok(r#"{"op":"define_field","file":"imported","name":"NAME","pos":1,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"imported","name":"AGE","pos":2,"type":"integer","indexed":true}"#);
    // The fields describe what is there; check says how it fits.
    let rep = e.cat.check_file("imported").unwrap();
    assert_eq!(rep.records, 2);
    assert_eq!(rep.fields.iter().find(|f| f.field == "AGE").unwrap().counts["invalid"], 1);
    assert!(e.cat.verify_indexes("imported").unwrap().is_empty());
    // A file that is described already is still refused.
    assert!(e.err(r#"{"op":"create_file","file":"imported"}"#).contains("described already"));
}
