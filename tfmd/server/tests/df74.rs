// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Round df74 (DF-74): a refused change names only what the person may read.  Through the real doors: a delete refused for a referrer
//! in an unreadable file says only that one exists (R2); a checked ref added to a file the person may not read is `403 permission.denied`
//! reason `ref` with `params` (R3) - on a record route, in a batch, in a bulk run, in a program (`sys.permission.denied`); a ref left as
//! stored, or cleared, is allowed; the refusal is audited without values.

mod common;

use auth::jx::Get;
use auth::{Grant, Level, Rights};
use common::*;
use text::json;

const DB: &str = "/api/v1/dbs/main";

fn change(c: &Client, body: &str) -> Resp {
    c.post(&format!("{}/catalog/changes", DB), body)
}

fn put_new(c: &Client, file: &str, id: &str, fields: &[(&str, &str)]) -> Resp {
    c.put(&format!("{}/files/{}/records/{}", DB, file, id), &[("If-None-Match", "*")], &recn(fields))
}

fn define_fields_at(c: &Client, file: &str, first: usize, fields: &[(&str, &str)]) {
    for (i, (name, ty)) in fields.iter().enumerate() {
        let r = change(c, &format!(r#"{{"op":"define_field","file":"{}","name":"{}","pos":{},"type":"{}"}}"#, file, name, first + i, ty));
        assert_eq!(r.status, 200, "{}", r.text());
    }
}

/// CUSTOMERS c1, c2; ORDERS o1 (CUST c1, QTY 1); INVOICES i1 (CUST c1); both refs checked.  `ann` may not read INVOICES; `bob` may not
/// read CUSTOMERS (and so may not point a ref at it).
fn world() -> (Env, Client, Client, Client) {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "CUSTOMERS", &[("NAME", "text")]);
    let admin = env.elevated("admin1");
    for (file, reverse) in [("ORDERS", "ORDERS_PLACED"), ("INVOICES", "INVOICES_RAISED")] {
        assert_eq!(make_file(&dev, file, "").status, 201);
        let r = change(&dev, &format!(r#"{{"op":"define_field","file":"{}","name":"CUST","pos":1,"type":"ref","ref":{{"file":"CUSTOMERS","reverse":"{}"}}}}"#, file, reverse));
        assert_eq!(r.status, 200, "{}", r.text());
    }
    define_fields_at(&dev, "ORDERS", 2, &[("QTY", "text")]);
    for (f, id, v) in [("CUSTOMERS", "c1", "Ann"), ("CUSTOMERS", "c2", "Bob")] {
        assert_eq!(put_new(&dev, f, id, &[("NAME", v)]).status, 201);
    }
    assert_eq!(put_new(&dev, "ORDERS", "o1", &[("CUST", "c1"), ("QTY", "1")]).status, 201);
    assert_eq!(put_new(&dev, "INVOICES", "i1", &[("CUST", "c1")]).status, 201);
    for (file, field) in [("ORDERS", "CUST"), ("INVOICES", "CUST")] {
        let r = change(&admin, &format!(r#"{{"op":"set_checked","file":"{}","field":"{}","checked":true}}"#, file, field));
        assert_eq!(r.status, 200, "{}", r.text());
    }
    // dev2 is "ann" (INVOICES unreadable); "bob" is made here (CUSTOMERS unreadable)
    let ann = env.token_client("dev2", Level::Developer);
    let mut g = Grant::new(Level::Developer);
    // (a grant that names any file gives none of the others: every file is named)
    for (f, r) in [("CUSTOMERS", Rights::ALL), ("ORDERS", Rights::ALL), ("INVOICES", Rights::NONE)] {
        g.files.insert(f.into(), r);
    }
    env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
    env.sys().add_user("bob", "", PW, false, false, "test").unwrap();
    let mut g = Grant::new(Level::Developer);
    for (f, r) in [("CUSTOMERS", Rights::NONE), ("ORDERS", Rights::ALL), ("INVOICES", Rights::ALL)] {
        g.files.insert(f.into(), r);
    }
    env.sys().set_grant("bob", "main", Some(g), "test").unwrap();
    let bob = env.token_client("bob", Level::Developer);
    (env, dev, ann, bob)
}

#[test]
fn r2_a_refused_delete_names_the_referrers_the_person_may_read_and_only_notes_the_rest() {
    let (_env, dev, ann, _bob) = world();
    let tag = |c: &Client| c.get(&format!("{}/files/CUSTOMERS/records/c1", DB)).header("etag").unwrap().to_string();
    let r = ann.delete(&format!("{}/files/CUSTOMERS/records/c1", DB), &[("If-Match", &tag(&ann))]);
    assert_eq!((r.status, r.code()), (409, "integrity.violation".to_string()), "{}", r.text());
    let detail = r.json().str("detail").unwrap().to_string();
    assert!(detail.contains("cannot delete CUSTOMERS c1: referred to by ORDERS o1 (field CUST) and records in files you may not read"), "{}", detail);
    assert!(!detail.contains("INVOICES") && !detail.contains("i1"), "{}", detail);
    // the record is still there, and a person who may read both is told both
    assert_eq!(ann.get(&format!("{}/files/CUSTOMERS/records/c1", DB)).status, 200);
    let r = dev.delete(&format!("{}/files/CUSTOMERS/records/c1", DB), &[("If-Match", &tag(&dev))]);
    let detail = r.json().str("detail").unwrap().to_string();
    assert!(detail.contains("ORDERS o1") && detail.contains("INVOICES i1"), "{}", detail);
}

#[test]
fn r3_a_ref_added_to_a_file_the_person_may_not_read_is_refused_and_says_nothing_of_the_id() {
    let (env, _dev, _ann, bob) = world();
    // an id that is not there and one that is: the same 403, reason ref, params file and field
    for id in ["zz", "c2"] {
        let r = put_new(&bob, "ORDERS", &format!("n-{}", id), &[("CUST", id), ("QTY", "2")]);
        assert_denied(&r, "ref", id);
        let p = r.json();
        let params = p.get("params").unwrap_or_else(|| panic!("no params: {}", r.text()));
        assert_eq!((params.str("file"), params.str("field")), (Some("CUSTOMERS"), Some("CUST")), "{}", r.text());
        assert!(!r.text().contains(id) || id == "c2" && !r.json().str("detail").unwrap().contains(id), "{}", r.text());
    }
    assert_eq!(bob.get(&format!("{}/files/ORDERS/records/n-zz", DB)).status, 404, "nothing was written");
    // the record as it is: a change of QTY with CUST as stored is not held against bob
    let g = bob.get(&format!("{}/files/ORDERS/records/o1", DB));
    let etag = g.header("etag").unwrap().to_string();
    let r = bob.put(&format!("{}/files/ORDERS/records/o1", DB), &[("If-Match", &etag)], &recn(&[("CUST", "c1"), ("QTY", "9")]));
    assert_eq!(r.status, 200, "{}", r.text());
    // a different ref value is a change: refused
    let etag = r.header("etag").unwrap().to_string();
    let r = bob.put(&format!("{}/files/ORDERS/records/o1", DB), &[("If-Match", &etag)], &recn(&[("CUST", "c2"), ("QTY", "9")]));
    assert_denied(&r, "ref", "changed");
    // clearing is never refused
    let r = bob.put(&format!("{}/files/ORDERS/records/o1", DB), &[("If-Match", &etag)], &recn(&[("CUST", ""), ("QTY", "9")]));
    assert_eq!(r.status, 200, "{}", r.text());
    // the refusal is audited like any refused write - its code, never the value
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    let entries = dbh.db.journals().audit.entries(0, 100_000).unwrap();
    let notes: Vec<String> = entries.iter().filter_map(|(_, e)| e.after.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())).filter(|t| t.contains("write.refused")).collect();
    assert!(notes.iter().any(|t| t.contains("permission.denied")), "{:?}", notes);
    assert!(notes.iter().all(|t| !t.contains("zz")), "no value in an entry: {:?}", notes);
}

#[test]
fn r3_in_a_batch_and_in_a_bulk_run() {
    let (_env, _dev, _ann, bob) = world();
    let body = r#"{"items":[{"op":"put","file":"ORDERS","id":"b1","fields":{"CUST":"c2","QTY":"1"},"if_none_match":"*"}]}"#;
    let r = bob.post(&format!("{}/batch", DB), body);
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(r.text().contains("\"ref\""), "{}", r.text());
    let r = bob.post(&format!("{}/batch", DB), r#"{"atomic":false,"items":[{"op":"put","file":"ORDERS","id":"b1","fields":{"CUST":"c2","QTY":"1"},"if_none_match":"*"}]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("permission.denied") && r.text().contains("\"ref\""), "{}", r.text());
    assert_eq!(bob.get(&format!("{}/files/ORDERS/records/b1", DB)).status, 404);
    // a bulk run that sets the ref: the record is rejected with permission.denied, the run goes on
    let plan = bob.post(&format!("{}/bulk/plan", DB), r#"{"file":"ORDERS","where":"QTY = '1'","set":[{"field":"CUST","value":"c2"}]}"#);
    assert_eq!(plan.status, 200, "{}", plan.text());
    let run = bob.post(&format!("{}/bulk/{}/run", DB, plan.json().str("plan").unwrap()), "{}");
    assert_eq!(run.status, 200, "{}", run.text());
    let rej = run.json().arr("rejected").map(|a| a.to_vec()).unwrap_or_default();
    assert_eq!(rej.len(), 1, "{}", run.text());
    assert_eq!(rej[0].str("code"), Some("permission.denied"), "{}", run.text());
}

#[test]
fn q12_a_rename_of_a_record_of_a_file_the_person_may_not_read_is_refused_whether_or_not_the_id_exists() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "CUSTOMERS", &[("NAME", "text")]);
    assert_eq!(put_new(&dev, "CUSTOMERS", "c1", &[("NAME", "Ann")]).status, 201);
    // admin1 may change CUSTOMERS' records (update) but not read them
    let mut g = Grant::new(Level::Developer);
    g.files.insert("CUSTOMERS".into(), Rights::of(&[auth::Right::Update]));
    env.sys().set_grant("admin1", "main", Some(g), "test").unwrap();
    let admin = env.elevated("admin1");
    let mut seen = Vec::new();
    for old in ["c1", "zz"] {
        let r = change(&admin, &format!(r#"{{"op":"rename_id","file":"CUSTOMERS","old":"{}","new":"c9"}}"#, old));
        assert_denied(&r, "grant", old);
        seen.push(r.json().str("detail").unwrap().to_string());
    }
    assert_eq!(seen[0], seen[1], "the same answer whether or not the id exists");
}

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

#[test]
fn r3_in_a_program_is_sys_permission_denied() {
    let (env, dev, _ann, bob) = world();
    let src = "subroutine setcust(n as integer) api\n   r = read(orders, 'o1')\n   r.cust = 'c2'\n   write r to orders, 'o1'\n   return\nend\n";
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{\"setcust\":{}}}}}", esc(src)));
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json().num("version").unwrap();
    assert_eq!(dev.promote_as_dev1("main", v).status, 200);
    let r = bob.post(&format!("{}/call/setcust", DB), r#"{"args":{"N":1}}"#);
    assert!(r.text().contains("sys.permission.denied"), "{} {}", r.status, r.text());
    let g = dev.get(&format!("{}/files/ORDERS/records/o1", DB));
    assert!(g.text().contains("\"c1\""), "the refused write changed nothing: {}", g.text());
    // S11: a second refused write (another value) is its own entry - the refused WRITE of ORDERS o1, never a read of the target
    let src2 = src.replace("'c2'", "'zz'").replace("setcust", "setcust2");
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{\"setcust\":{},\"setcust2\":{}}}}}", esc(src), esc(&src2)));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let r = bob.post(&format!("{}/call/setcust", DB), r#"{"args":{"N":1}}"#);
    assert!(r.text().contains("sys.permission.denied"), "{}", r.text());
    let r = bob.post(&format!("{}/call/setcust2", DB), r#"{"args":{"N":1}}"#);
    assert!(r.text().contains("sys.permission.denied"), "{}", r.text());
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    let orders_ks = dbh.file("ORDERS").unwrap().unwrap().ks;
    let entries = dbh.db.journals().audit.entries(0, 100_000).unwrap();
    let refused: Vec<(String, String)> = entries
        .iter()
        .filter(|(_, e)| e.file == orders_ks && e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("write.refused")))
        .map(|(_, e)| (String::from_utf8_lossy(&e.record_id).into_owned(), String::from_utf8_lossy(e.after.as_ref().unwrap()).into_owned()))
        .collect();
    assert!(refused.len() >= 3, "each refused write leaves its own entry: {:?}", refused);
    for (id, note) in &refused {
        assert_eq!(id, "o1");
        assert!(note.contains("sys.permission.denied") && note.contains("\"door\":\"call\"") && note.contains("403"), "{}", note);
        assert!(!note.contains("zz") && !note.contains("c2") && !note.contains("CUSTOMERS"), "no value, no target: {}", note);
    }
    // the person who may read CUSTOMERS runs the same program
    let r = dev.post(&format!("{}/call/setcust", DB), r#"{"args":{"N":1}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    drop(env);
}
