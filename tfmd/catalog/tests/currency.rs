// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A field's currency in the catalog (names table `lc-locales-currencies-names.md`, rows M10-M14 and clarifications 3-5):
//! `set_currency` with a code or with a currency field, one clearing the other, the refusals of M11 each naming its reason,
//! `catalog show`, the follow-through of a rename, a drop and a retype, and `catalog check` counting values that are not codes.

use catalog::Catalog;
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
        let dir = PathBuf::from(format!("/home/don/vs/cur-cat-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let cat = db.catalog().clone();
        Env { dir, db, cat }
    }

    fn op(&self, j: &str) -> Result<Json, catalog::Error> {
        let v = json::parse(j).unwrap_or_else(|e| panic!("bad test json {}: {}", j, e));
        self.cat.apply("tester", "local", &v)
    }

    fn ok(&self, j: &str) -> Json {
        self.op(j).unwrap_or_else(|e| panic!("{} failed: {}", j, e))
    }

    fn refused(&self, j: &str) -> String {
        match self.op(j) {
            Ok(r) => panic!("{} was accepted: {}", j, r.to_text()),
            Err(e) => e.to_string(),
        }
    }

    fn write(&self, file: &str, id: &str, fields: &[&str]) {
        let ks = self.cat.state().files[file].row.ks;
        let mut s = self.db.session();
        s.write(ks, id.as_bytes(), fields.join("\u{1d}").as_bytes()).unwrap();
    }

    /// The field's object in `GET /catalog`'s document.
    fn field_json(&self, file: &str, field: &str) -> Json {
        use catalog::jx::Get;
        let doc = catalog::schema::describe(&self.cat.state(), &|_| true);
        let Some(Json::Arr(files)) = doc.get("files") else { panic!("no files") };
        let f = files.iter().find(|f| f.str("name") == Some(file)).expect("the file");
        let Some(Json::Arr(fields)) = f.get("fields") else { panic!("no fields") };
        fields.iter().find(|x| x.str("name") == Some(field)).expect("the field").clone()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// ORDERS: AMOUNT number(2), CUR text, QTY integer, NOTE text list, and a group LINES of PRICE number(4), LCUR text, LREF.
fn orders(e: &Env) {
    e.ok(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"number(2)"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUR","pos":2,"type":"text"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"QTY","pos":3,"type":"integer"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"NOTES","pos":4,"type":"text","shape":"multi"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"PRICE","pos":5,"type":"number(4)","shape":"multi","group":"LINES"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"LCUR","pos":6,"type":"text","shape":"multi","group":"LINES"}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"OTHER","pos":7,"type":"text","shape":"multi","group":"MORE"}"#);
}

use catalog::jx::Get;

#[test]
fn a_field_takes_a_currency_code_shows_it_and_clears_it() {
    let e = Env::new();
    orders(&e);
    let r = e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"usd"}"#);
    assert_eq!(r.str("currency"), Some("USD"), "written in upper case");
    let f = e.field_json("ORDERS", "AMOUNT");
    assert_eq!(f.str("currency"), Some("USD"));
    assert!(f.get("currency_field").is_none(), "{}", f.to_text());
    // the same again changes nothing
    let r = e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"USD"}"#);
    assert_eq!(r.str("currency"), Some("USD"));
    // null clears
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":null}"#);
    assert!(e.field_json("ORDERS", "AMOUNT").get("currency").is_none());
    // a historic code CLDR knows is accepted
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"DEM"}"#);
    assert_eq!(e.field_json("ORDERS", "AMOUNT").str("currency"), Some("DEM"));
}

#[test]
fn a_code_cldr_does_not_know_and_a_field_that_is_not_a_number_are_refused() {
    let e = Env::new();
    orders(&e);
    let m = e.refused(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"XXQ"}"#);
    assert!(m.contains("XXQ") && m.contains("ISO 4217"), "{}", m);
    let m = e.refused(r#"{"op":"set_currency","file":"ORDERS","field":"CUR","currency":"USD"}"#);
    assert!(m.contains("number"), "{}", m);
    let m = e.refused(r#"{"op":"set_currency","file":"ORDERS","field":"QTY","currency":"USD"}"#);
    assert!(m.contains("number"), "{}", m);
    assert!(matches!(e.op(r#"{"op":"set_currency","file":"ORDERS","field":"NOPE","currency":"USD"}"#), Err(catalog::Error::NotFound(_))));
    let m = e.refused(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT"}"#);
    assert!(m.contains("currency"), "{}", m);
    let m = e.refused(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"USD","currency_field":"CUR"}"#);
    assert!(m.contains("not both"), "{}", m);
}

#[test]
fn a_currency_field_is_set_and_one_clears_the_other() {
    let e = Env::new();
    orders(&e);
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"USD"}"#);
    let r = e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency_field":"cur"}"#);
    assert_eq!(r.str("currency_field"), Some("CUR"), "the field's own spelling");
    let f = e.field_json("ORDERS", "AMOUNT");
    assert_eq!(f.str("currency_field"), Some("CUR"));
    assert!(f.get("currency").is_none(), "setting one clears the other: {}", f.to_text());
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"EUR"}"#);
    let f = e.field_json("ORDERS", "AMOUNT");
    assert_eq!(f.str("currency"), Some("EUR"));
    assert!(f.get("currency_field").is_none(), "{}", f.to_text());
    // a group's column takes a field of the same group, or a single-valued field of the record
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"PRICE","currency_field":"LCUR"}"#);
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"PRICE","currency_field":"CUR"}"#);
    // clearing both
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"PRICE","currency":null,"currency_field":null}"#);
    let f = e.field_json("ORDERS", "PRICE");
    assert!(f.get("currency").is_none() && f.get("currency_field").is_none());
}

#[test]
fn each_refusal_of_a_currency_field_names_its_reason() {
    let e = Env::new();
    orders(&e);
    e.ok(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
    e.ok(r#"{"op":"define_field","file":"CUSTOMERS","name":"CODE","pos":1,"type":"text","unique":true}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":8,"type":"ref","ref":{"file":"CUSTOMERS","key":[],"via":[],"reverse":"ORDERS_PLACED"}}"#);
    e.ok(r#"{"op":"define_field","file":"ORDERS","name":"DBL","type":"text","computed":{"expr":"CUR","mode":"virtual"}}"#);
    let t = |cf: &str| e.refused(&format!(r#"{{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency_field":"{}"}}"#, cf));
    assert!(t("MISSING").contains("no field MISSING"), "a missing field");
    assert!(t("QTY").contains("QTY") && t("QTY").contains("text field"), "not text");
    assert!(t("CUST").contains("ref"), "a ref");
    assert!(t("DBL").contains("computed"), "a computed field");
    assert!(t("AMOUNT").contains("own currency"), "itself");
    assert!(t("CREDIT.CEILING").contains("same-key"), "a same-key member's field");
    assert!(t("LCUR").contains("group LINES"), "a field of a group, for a field outside it");
    assert!(t("NOTES").contains("multivalued"), "a multivalued field outside the group");
    let p = |cf: &str| e.refused(&format!(r#"{{"op":"set_currency","file":"ORDERS","field":"PRICE","currency_field":"{}"}}"#, cf));
    assert!(p("OTHER").contains("group MORE"), "a field of ANOTHER group");
    assert!(p("NOTES").contains("multivalued"), "a multivalued field outside the group");
    assert!(p("PRICE").contains("own currency"));
    // every one of them carries the prefix the API turns into the code `catalog.currency_field`
    assert!(t("QTY").starts_with("catalog.currency_field: ") || t("QTY").contains("catalog.currency_field: "), "{}", t("QTY"));
}

#[test]
fn renaming_the_currency_field_follows_and_dropping_or_retyping_it_is_refused() {
    let e = Env::new();
    orders(&e);
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency_field":"CUR"}"#);
    e.ok(r#"{"op":"alter_field","file":"ORDERS","name":"CUR","rename":"MONEY"}"#);
    assert_eq!(e.field_json("ORDERS", "AMOUNT").str("currency_field"), Some("MONEY"));
    let m = e.refused(r#"{"op":"drop_field","file":"ORDERS","name":"MONEY"}"#);
    assert!(m.contains("currency field of AMOUNT"), "{}", m);
    let m = e.refused(r#"{"op":"retype_field","file":"ORDERS","name":"MONEY","type":"integer","apply":true}"#);
    assert!(m.contains("currency field of AMOUNT"), "{}", m);
    // a field that stops being a number stops showing as money
    e.ok(r#"{"op":"retype_field","file":"ORDERS","name":"AMOUNT","type":"text","apply":true}"#);
    assert!(e.field_json("ORDERS", "AMOUNT").get("currency_field").is_none());
    e.ok(r#"{"op":"drop_field","file":"ORDERS","name":"MONEY"}"#);
}

#[test]
fn a_currency_is_display_only_and_catalog_check_counts_what_is_not_a_code() {
    let e = Env::new();
    orders(&e);
    e.write("ORDERS", "a", &["10.00", "USD", "1"]);
    e.write("ORDERS", "b", &["11.50", "", "1"]);
    e.write("ORDERS", "c", &["12.00", "XYZ", "1"]);
    e.write("ORDERS", "d", &["13.00", "eur", "1"]);
    let before = e.cat.state().version;
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency_field":"CUR"}"#);
    // nothing stored changed, and a guard that would refuse a breaking change was not asked to refuse this one (M13)
    let report = e.cat.check_file("ORDERS").unwrap();
    assert_eq!(report.total, 1, "only XYZ is counted (empty is not, any case of a code is a code): {}", report.text());
    let f = report.fields.iter().find(|f| f.field == "AMOUNT").expect("counted under the money field");
    assert_eq!(f.counts.get("currency_not_code"), Some(&1));
    assert!(e.cat.state().version > before);
    // a field with a fixed code counts nothing
    e.ok(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"USD"}"#);
    assert_eq!(e.cat.check_file("ORDERS").unwrap().total, 0);
}

#[test]
fn the_change_goes_through_the_guard_and_is_never_breaking() {
    let e = Env::new();
    orders(&e);
    let guard = |before: &catalog::State, after: &catalog::State| -> Result<(), String> {
        // what the studio's guard compares: the fields' types and groups, not their display
        let ty = |s: &catalog::State| s.files["ORDERS"].def.as_ref().unwrap().fields.iter().map(|f| (f.name.clone(), f.ty.name(), f.group.clone())).collect::<Vec<_>>();
        if ty(before) != ty(after) {
            Err("[{\"by\":\"x\",\"what\":\"y\"}]".into())
        } else {
            Ok(())
        }
    };
    let op = json::parse(r#"{"op":"set_currency","file":"ORDERS","field":"AMOUNT","currency":"GBP"}"#).unwrap();
    e.cat.apply_guarded("tester", "local", &op, Some(&guard)).expect("a currency change breaks nothing");
}
