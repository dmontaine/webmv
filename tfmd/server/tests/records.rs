// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Records: ETag / If-Match, paging, sequential ids, transactions, locks, events, masked
//! fields, audit entries, a database made by `conv`.  Records are shown and written by field name
//! (`{"id", "etag", "fields": {NAME: value}, "masked", "invalid"}`); the positional form is `?view=raw`.

mod common;

use auth::jx::Get;
use auth::{Grant, Level, Rights};
use common::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use text::json::Json;

const FILES: &str = "/api/v1/dbs/main/files";

fn jstr(s: &str) -> String {
    Json::Str(s.to_string()).to_text()
}

/// `{"fields": {NAME: "value", ...}}` for text values.
fn body(pairs: &[(&str, &str)]) -> String {
    let f: Vec<String> = pairs.iter().map(|(k, v)| format!("{}:{}", jstr(k), jstr(v))).collect();
    format!("{{\"fields\":{{{}}}}}", f.join(","))
}

/// Defines the fields of a file (text, positions 1, 2, ...) as the developer.
fn define(d: &Client, file: &str, fields: &[&str]) {
    for (i, n) in fields.iter().enumerate() {
        let b = format!("{{\"op\":\"define_field\",\"file\":{},\"name\":{},\"pos\":{},\"type\":\"text\"}}", jstr(file), jstr(n), i + 1);
        let r = d.post("/api/v1/dbs/main/catalog/changes", &b);
        assert_eq!(r.status, 200, "{}", r.text());
    }
}

/// Makes a file and defines its fields.
fn mk(d: &Client, name: &str, fields: &[&str]) {
    let r = d.post(FILES, &format!("{{\"name\":{}}}", jstr(name)));
    assert_eq!(r.status, 201, "{}", r.text());
    define(d, name, fields);
}

fn val(r: &Resp, name: &str) -> String {
    r.json().get("fields").and_then(|f| f.str(name)).unwrap_or("<none>").to_string()
}

fn fields_of(r: &Resp) -> String {
    r.json().get("fields").unwrap().to_text()
}

fn dev(env: &Env) -> Client {
    env.token_client("dev1", Level::Developer)
}

fn reason(r: &Resp) -> String {
    r.json().str("reason").unwrap_or("").to_string()
}

#[test]
fn a_records_list_asked_with_accept_text_csv_answers_csv() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "c", &["NAME", "NOTE"]);
    assert_eq!(d.put(&format!("{}/c/records/r1", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "Ann"), ("NOTE", "says \"hi\", twice")])).status, 201);
    assert_eq!(d.put(&format!("{}/c/records/r2", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "Bob")])).status, 201);
    let r = d.send("GET", &format!("{}/c/records?page_size=1", FILES), &[("Accept", "text/csv")], None);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").unwrap_or("").starts_with("text/csv"), "{:?}", r.header("content-type"));
    // V3: a CSV answer is the WHOLE list streamed (chunked, no paging: page_size does not cut it) and ends with its closing line
    assert_eq!(r.header("transfer-encoding"), Some("chunked"));
    let mut plain = String::new();
    let mut rest = r.text();
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size, 16).unwrap();
        if n == 0 {
            break;
        }
        plain.push_str(&tail[..n]);
        rest = tail[n + 2..].to_string();
    }
    assert_eq!(plain, "id,NAME,NOTE\r\nr1,Ann,\"says \"\"hi\"\", twice\"\r\nr2,Bob,\r\n#end,complete,2\r\n");
    assert!(r.header("link").is_none(), "an export has no next page");
    // JSON stays the default, and is asked for by name
    assert!(d.get(&format!("{}/c/records", FILES)).json().arr("items").is_some());
    let j = d.send("GET", &format!("{}/c/records", FILES), &[("Accept", "application/json")], None);
    assert!(j.header("content-type").unwrap_or("").starts_with("application/json"));
}

#[test]
fn etag_and_if_match_conflicts() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A", "B"]);
    let p = format!("{}/f/records/a", FILES);
    // Create only.
    let r = d.put(&p, &[("If-None-Match", "*")], &body(&[("A", "x")]));
    assert_eq!(r.status, 201, "{}", r.text());
    let e1 = r.header("etag").unwrap().to_string();
    assert_eq!(r.json().str("etag"), Some(e1.as_str()), "the record carries its own etag");
    // Read: the same ETag, every described field present.
    let g = d.get(&p);
    assert_eq!(g.status, 200);
    assert_eq!(g.header("etag"), Some(e1.as_str()));
    assert_eq!(g.json().str("id"), Some("a"));
    assert_eq!((val(&g, "A"), val(&g, "B")), ("x".to_string(), String::new()));
    assert_eq!(g.json().arr("masked").map(|m| m.len()), Some(0));
    // Create-only on an existing record, and a replace with no precondition.
    let r = d.put(&p, &[("If-None-Match", "*")], &body(&[("A", "y")]));
    assert_eq!((r.status, r.code()), (412, "record.duplicate".to_string()), "a create-only write whose precondition fails is a 412");
    let r = d.put(&p, &[],&body(&[("A", "y")]));
    assert_eq!((r.status, r.code()), (428, "precondition.required".to_string()));
    // Replace with the right ETag: the whole record is replaced.
    let r = d.put(&p, &[("If-Match", &e1)], &body(&[("A", "y"), ("B", "z")]));
    assert_eq!(r.status, 200, "{}", r.text());
    let e2 = r.header("etag").unwrap().to_string();
    assert_ne!(e1, e2);
    // A stale ETag: 412 with the current record, so the client can merge.
    let r = d.put(&p, &[("If-Match", &e1)], &body(&[("A", "w")]));
    assert_eq!((r.status, r.code()), (412, "record.conflict".to_string()));
    let cur = r.json().get("current").unwrap().get("fields").unwrap().to_text();
    assert!(cur.contains("\"A\":\"y\"") && cur.contains("\"B\":\"z\""), "{}", cur);
    assert_eq!(r.json().str("etag"), Some(e2.as_str()));
    // PATCH changes only the fields sent, and needs If-Match.
    let r = d.send("PATCH", &p, &[], Some(&body(&[("B", "q")])));
    assert_eq!((r.status, r.code()), (428, "precondition.required".to_string()));
    let r = d.send("PATCH", &p, &[("If-Match", &e2)], Some(&body(&[("B", "q")])));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((val(&r, "A"), val(&r, "B")), ("y".to_string(), "q".to_string()));
    let e3 = r.header("etag").unwrap().to_string();
    // If-Match on a record that is not there.
    let r = d.put(&format!("{}/f/records/nope", FILES), &[("If-Match", &e1)], &body(&[("A", "w")]));
    assert_eq!((r.status, r.code()), (412, "record.conflict".to_string()));
    // A precondition is a header, never a member of the body.
    let r = d.put(&p, &[("If-Match", &e3)], &format!("{{\"if_match\":{},\"fields\":{{\"A\":\"k\"}}}}", jstr(&e3)));
    assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}", r.text());
    // Delete needs If-Match, and the current one.
    assert_eq!(d.delete(&p, &[]).status, 428);
    assert_eq!(d.delete(&p, &[("If-Match", &e1)]).status, 412);
    assert_eq!(d.delete(&p, &[("If-Match", &e3)]).status, 204);
    assert_eq!(d.get(&p).status, 404);
    assert_eq!(d.get(&p).code(), "record.not_found");
}

#[test]
fn the_record_form_is_by_name_and_the_raw_view_is_lossless() {
    let env = Env::new();
    let d = dev(&env);
    // An undescribed file: the default view is refused, the raw view is the positional form (a developer's).
    assert_eq!(d.post(FILES, "{\"name\":\"f\"}").status, 201);
    let p = format!("{}/f/records/c1", FILES);
    let raw = "{\"id\":\"c1\",\"fields\":[[[\"a\",\"b\"],[\"c\"]],[[\"\"]],[[\"t\\u001ax\\\"q\"]]]}";
    let r = d.put(&format!("{}?view=raw", p), &[("If-None-Match", "*")], raw);
    assert_eq!(r.status, 201, "{}", r.text());
    let g = d.get(&format!("{}?view=raw", p));
    assert_eq!(g.status, 200, "{}", g.text());
    assert_eq!(fields_of(&g), "[[[\"a\",\"b\"],[\"c\"]],[[\"\"]],[[\"t\\u001ax\\\"q\"]]]");
    assert_eq!(g.json().str("id"), Some("c1"));
    let r = d.get(&p);
    assert_eq!((r.status, r.code()), (409, "file.undescribed".to_string()), "{}", r.text());
    for (bad, why) in [
        ("{\"fields\":[]}", "no fields"),
        ("{\"fields\":[[]]}", "no values"),
        ("{\"fields\":[[[]]]}", "no subvalues"),
        ("{\"fields\":[[[1]]]}", "not a string"),
        ("{\"fields\":[[[\"a\\u001db\"]]]}", "a field mark in a string"),
        ("{\"id\":\"other\",\"fields\":[[[\"a\"]]]}", "id mismatch"),
        ("{}", "no fields member"),
    ] {
        let r = d.put(&format!("{}/f/records/c2?view=raw", FILES), &[("If-None-Match", "*")], bad);
        assert_eq!(r.status, 422, "{}: {}", why, r.text());
    }
    assert_eq!(d.put(&format!("{}/f/records/c2?view=raw", FILES), &[("If-None-Match", "*")], "not json").status, 400);
    assert_eq!(d.get(&format!("{}/f/records/c2?view=raw", FILES)).status, 404);
    // A described file: a name the catalog does not have, a value that does not fit.
    mk(&d, "g", &["NAME"]);
    let r = d.post("/api/v1/dbs/main/catalog/changes", "{\"op\":\"define_field\",\"file\":\"g\",\"name\":\"AMOUNT\",\"pos\":2,\"type\":\"number(2)\"}");
    assert_eq!(r.status, 200, "{}", r.text());
    let q = format!("{}/g/records/r1", FILES);
    let r = d.put(&q, &[("If-None-Match", "*")], &body(&[("NAME", "Ann"), ("AMOUNT", "12.5")]));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(val(&r, "AMOUNT"), "12.50", "a decimal is shown at the field's scale");
    let r = d.put(&format!("{}/g/records/r2", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "Bob"), ("NMAE", "typo")]));
    assert_eq!((r.status, r.code()), (422, "field.unknown".to_string()), "{}", r.text());
    assert_eq!(r.json().str("field"), Some("NMAE"));
    assert!(r.json().get("suggestions").is_some(), "{}", r.text());
    let r = d.put(&format!("{}/g/records/r2", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "Bob"), ("AMOUNT", "lots")]));
    assert_eq!((r.status, r.code()), (422, "field.invalid".to_string()), "{}", r.text());
    assert_eq!(r.json().str("field"), Some("AMOUNT"));
    assert_eq!(d.get(&format!("{}/g/records/r2", FILES)).status, 404);
    // A body that is not JSON, and one whose `fields` is not an object.
    assert_eq!(d.put(&format!("{}/g/records/r2", FILES), &[("If-None-Match", "*")], "not json").status, 400);
    let r = d.put(&format!("{}/g/records/r2", FILES), &[("If-None-Match", "*")], "{\"fields\":\"x\"}");
    assert_eq!(r.status, 422, "{}", r.text());
}

#[test]
fn keyset_paging_walks_every_record_once_in_id_order() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    for i in 0..25 {
        let r = d.put(&format!("{}/f/records/k{:02}", FILES, i), &[("If-None-Match", "*")], &body(&[("A", &i.to_string())]));
        assert_eq!(r.status, 201);
    }
    let mut seen = Vec::new();
    let mut cursor = String::new();
    let mut pages = 0;
    loop {
        let path = if cursor.is_empty() { format!("{}/f/records?page_size=10", FILES) } else { format!("{}/f/records?page_size=10&cursor={}", FILES, cursor) };
        let r = d.get(&path);
        assert_eq!(r.status, 200, "{}", r.text());
        let j = r.json();
        for rec in j.arr("items").unwrap() {
            seen.push(rec.str("id").unwrap().to_string());
        }
        pages += 1;
        match j.get("next") {
            Some(Json::Str(n)) => {
                assert!(r.header("link").unwrap_or("").contains("rel=\"next\""), "a next page names its Link");
                cursor = n.clone();
            }
            _ => break,
        }
    }
    let want: Vec<String> = (0..25).map(|i| format!("k{:02}", i)).collect();
    assert_eq!(seen, want);
    assert_eq!(pages, 3);
    for bad in ["page_size=0", "page_size=1001", "cursor=%25%25", "after=k01"] {
        let r = d.get(&format!("{}/f/records?{}", FILES, bad));
        assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}: {}", bad, r.text());
    }
}

#[test]
fn post_creates_with_the_next_sequential_id() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    for n in 1..=3 {
        let r = d.post(&format!("{}/f/records", FILES), &body(&[("A", "v")]));
        assert_eq!(r.status, 201, "{}", r.text());
        assert_eq!(r.json().str("id"), Some(n.to_string().as_str()));
        assert!(r.header("location").unwrap().ends_with(&format!("/records/{}", n)));
    }
    // An id taken by hand is skipped.
    d.put(&format!("{}/f/records/4", FILES), &[("If-None-Match", "*")], &body(&[("A", "by hand")]));
    let r = d.post(&format!("{}/f/records", FILES), &body(&[("A", "v")]));
    assert_eq!(r.json().str("id"), Some("5"));
}

#[test]
fn a_transaction_is_all_or_nothing() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    mk(&d, "g", &["A"]);
    let tx = "/api/v1/dbs/main/batch";
    let a = d.put(&format!("{}/f/records/a", FILES), &[("If-None-Match", "*")], &body(&[("A", "1")]));
    let ea = a.header("etag").unwrap().to_string();
    // Success: two creates, a replace and (in another file) a delete, in one commit.
    d.put(&format!("{}/g/records/z", FILES), &[("If-None-Match", "*")], &body(&[("A", "gone")]));
    let ez = d.get(&format!("{}/g/records/z", FILES)).header("etag").unwrap().to_string();
    let body_ok = format!(
        "{{\"items\":[{{\"op\":\"put\",\"file\":\"f\",\"id\":\"b\",\"fields\":{{\"A\":\"2\"}},\"if_none_match\":\"*\"}},\
          {{\"op\":\"put\",\"file\":\"f\",\"id\":\"a\",\"fields\":{{\"A\":\"1b\"}},\"if_match\":{}}},\
          {{\"op\":\"delete\",\"file\":\"g\",\"id\":\"z\",\"if_match\":{}}}]}}",
        jstr(&ea),
        jstr(&ez)
    );
    let r = d.post(tx, &body_ok);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().arr("results").unwrap().len(), 3);
    let statuses: Vec<u64> = r.json().arr("results").unwrap().iter().map(|x| x.num("status").unwrap()).collect();
    assert_eq!(statuses, vec![201, 200, 204], "created, replaced, deleted");
    assert_eq!(val(&d.get(&format!("{}/f/records/a", FILES)), "A"), "1b");
    assert_eq!(d.get(&format!("{}/f/records/b", FILES)).status, 200);
    assert_eq!(d.get(&format!("{}/g/records/z", FILES)).status, 404);
    // Failure: the second operation has a stale precondition; the first must not be applied.
    let body_bad = format!(
        "{{\"items\":[{{\"op\":\"put\",\"file\":\"f\",\"id\":\"new1\",\"fields\":{{\"A\":\"n\"}},\"if_none_match\":\"*\"}},\
          {{\"op\":\"put\",\"file\":\"f\",\"id\":\"a\",\"fields\":{{\"A\":\"stale\"}},\"if_match\":{}}},\
          {{\"op\":\"put\",\"file\":\"f\",\"id\":\"new2\",\"fields\":{{\"A\":\"n\"}},\"if_none_match\":\"*\"}}]}}",
        jstr(&ea)
    );
    let r = d.post(tx, &body_bad);
    assert_eq!((r.status, r.code()), (412, "record.conflict".to_string()), "{}", r.text());
    assert_eq!(r.json().str("pointer"), Some("/items/1"), "the problem points at the failing item");
    assert_eq!(d.get(&format!("{}/f/records/new1", FILES)).status, 404, "an earlier operation was applied");
    assert_eq!(d.get(&format!("{}/f/records/new2", FILES)).status, 404);
    assert_eq!(val(&d.get(&format!("{}/f/records/a", FILES)), "A"), "1b");
    // The same record twice, and an unknown file, are refused whole.
    let dup = "{\"items\":[{\"op\":\"put\",\"file\":\"f\",\"id\":\"q\",\"fields\":{\"A\":\"1\"},\"if_none_match\":\"*\"},{\"op\":\"delete\",\"file\":\"f\",\"id\":\"q\",\"if_match\":\"x\"}]}";
    let r = d.post(tx, dup);
    assert_eq!((r.status, r.code()), (422, "transaction.duplicate_record".to_string()), "{}", r.text());
    let nofile = "{\"items\":[{\"op\":\"put\",\"file\":\"nope\",\"id\":\"q\",\"fields\":{\"A\":\"1\"}}]}";
    assert_eq!(d.post(tx, nofile).status, 404);
}

#[test]
fn a_transaction_is_refused_whole_when_one_operation_is_not_allowed() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "open", &["A"]);
    mk(&d, "readonly", &["A"]);
    // user1 may only read `readonly`.
    let mut g = Grant::new(Level::Developer);
    g.files.insert("readonly".into(), Rights::of(&[auth::Right::Read]));
    g.files.insert("open".into(), Rights::ALL);
    env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let u = env.token_client("user1", Level::Developer);
    let tx = "/api/v1/dbs/main/batch";
    let ops = "{\"items\":[{\"op\":\"put\",\"file\":\"open\",\"id\":\"1\",\"fields\":{\"A\":\"a\"},\"if_none_match\":\"*\"},{\"op\":\"put\",\"file\":\"readonly\",\"id\":\"2\",\"fields\":{\"A\":\"b\"},\"if_none_match\":\"*\"}]}";
    let r = u.post(tx, ops);
    assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()), "{}", r.text());
    assert_eq!(reason(&r), "grant");
    assert_eq!(r.json().str("pointer"), Some("/items/1"));
    assert_eq!(d.get(&format!("{}/open/records/1", FILES)).status, 404);
    // And a direct write to that file is refused too.
    assert_eq!(u.put(&format!("{}/readonly/records/2", FILES), &[("If-None-Match", "*")], &body(&[("A", "b")])).status, 403);
    assert_eq!(u.get(&format!("{}/readonly/records", FILES)).status, 200);
}

#[test]
fn a_grant_that_names_a_file_reaches_only_that_file_by_records_query_bulk_and_the_session_report() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "CUSTOMERS", &["NAME"]);
    mk(&d, "ORDERS", &["REF"]);
    d.put(&format!("{}/CUSTOMERS/records/c1", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "Ann")]));
    d.put(&format!("{}/ORDERS/records/o1", FILES), &[("If-None-Match", "*")], &body(&[("REF", "x")]));
    let mut g = Grant::new(Level::Developer);
    g.files.insert("CUSTOMERS".into(), Rights::of(&[auth::Right::Read]));
    env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let u = env.token_client("user1", Level::Developer);
    // the named file, read only
    assert_eq!(u.get(&format!("{}/CUSTOMERS/records/c1", FILES)).status, 200);
    assert_eq!(u.put(&format!("{}/CUSTOMERS/records/c2", FILES), &[("If-None-Match", "*")], &body(&[("NAME", "b")])).status, 403);
    // the file it does not name: the same 403 as a file named with no rights
    let r = u.get(&format!("{}/ORDERS/records/o1", FILES));
    assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()), "{}", r.text());
    assert_eq!(reason(&r), "grant");
    assert_eq!(u.get(&format!("{}/ORDERS/records", FILES)).status, 403);
    assert_eq!(u.put(&format!("{}/ORDERS/records/o2", FILES), &[("If-None-Match", "*")], &body(&[("REF", "b")])).status, 403);
    // a query reaches the one and not the other
    let q = |sentence: &str| u.post("/api/v1/dbs/main/query", &format!("{{\"sentence\":{}}}", jstr(sentence)));
    assert_eq!(q("LIST CUSTOMERS").status, 200);
    assert_ne!(q("LIST ORDERS").status, 200, "a query read a file the grant does not name");
    // the access report says it in words
    let a = u.get("/api/v1/system/session/access");
    if a.status == 200 {
        assert!(a.text().contains("only CUSTOMERS (read)"), "{}", a.text());
    }
    // a person whose grant names no file still reaches both
    let w = env.token_client("dev2", Level::Developer);
    assert_eq!(w.get(&format!("{}/CUSTOMERS/records/c1", FILES)).status, 200);
    assert_eq!(w.get(&format!("{}/ORDERS/records/o1", FILES)).status, 200);
}

#[test]
fn a_record_lock_blocks_other_sessions_and_goes_when_its_session_ends() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    let p = format!("{}/f/records/r1", FILES);
    d.put(&p, &[("If-None-Match", "*")], &body(&[("A", "v0")]));
    let mut etag = d.get(&p).header("etag").unwrap().to_string();
    // dev2 signs in (a console session) and takes the update lock.
    let mut b = env.client();
    b.sign_in("dev2", PW);
    let r = b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\",\"mode\":\"update\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    let lock = r.json().num("lock").unwrap();
    // Another session may not write it (mandatory: refused, never overwritten) ...
    let r = d.put(&p, &[("If-Match", &etag)], &body(&[("A", "intruder")]));
    assert_eq!((r.status, r.code()), (423, "lock.timeout".to_string()), "{}", r.text());
    assert_eq!(val(&d.get(&p), "A"), "v0");
    // ... nor take a lock, immediately.
    let r = d.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}");
    assert_eq!((r.status, r.code()), (423, "lock.held".to_string()));
    // The holder writes.
    let r = b.put(&p, &[("If-Match", &etag)], &body(&[("A", "v1")]));
    assert_eq!(r.status, 200, "{}", r.text());
    etag = r.header("etag").unwrap().to_string();
    // The lock list shows it with its number, and the lock is released by that number.
    let l = b.get("/api/v1/dbs/main/locks");
    assert_eq!(l.status, 200, "{}", l.text());
    assert!(l.json().arr("items").unwrap().iter().any(|i| i.num("lock") == Some(lock)), "{}", l.text());
    // Releasing the lock lets the others in.
    assert_eq!(b.delete(&format!("/api/v1/dbs/main/locks/{}", lock), &[]).status, 204);
    let r = b.delete(&format!("/api/v1/dbs/main/locks/{}", lock), &[]);
    assert_eq!((r.status, r.code()), (404, "lock.not_found".to_string()));
    let r = d.put(&p, &[("If-Match", &etag)], &body(&[("A", "v2")]));
    assert_eq!(r.status, 200, "{}", r.text());
    etag = r.header("etag").unwrap().to_string();
    // Take it again and leave without releasing: signing out releases it.
    assert_eq!(b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}").status, 201);
    assert_eq!(d.put(&p, &[("If-Match", &etag)], &body(&[("A", "x")])).status, 423);
    assert_eq!(b.delete("/api/v1/system/session", &[]).status, 204);
    let r = d.put(&p, &[("If-Match", &etag)], &body(&[("A", "v3")]));
    assert_eq!(r.status, 200, "a sign-out must release the session's locks: {}", r.text());
}

#[test]
fn locks_are_released_when_the_session_times_out() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.api.idle = Duration::from_millis(800)), ..Opts::default() });
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    let mut b = env.client();
    b.sign_in("dev2", PW);
    assert_eq!(b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}").status, 201);
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    assert_eq!(dbh.db.locks().list().len(), 1);
    // `d` keeps working (its own session is refreshed); b goes idle and its lock goes with it.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(250));
        d.get("/api/v1/dbs");
    }
    assert_eq!(dbh.db.locks().list().len(), 0, "the idle session's lock was not released");
}

#[test]
fn a_deadlock_between_two_sessions_is_refused_at_once() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    let a = env.token_client("dev2", Level::Developer);
    let b = env.token_client("dev1", Level::Developer);
    assert_eq!(a.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}").status, 201);
    let rb = b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r2\"}");
    assert_eq!(rb.status, 201);
    let lock_b = rb.json().num("lock").unwrap();
    let a2 = Client { sock: a.sock.clone(), bearer: a.bearer.clone(), cookie: None, csrf: None };
    let waiting = std::thread::spawn(move || a2.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r2\",\"wait_seconds\":4}"));
    std::thread::sleep(Duration::from_millis(300));
    let r = b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\",\"wait_seconds\":4}");
    assert_eq!((r.status, r.code()), (409, "lock.deadlock".to_string()), "{}", r.text());
    // The old name of the wait is refused, not ignored.
    let r = b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\",\"wait_ms\":4000}");
    assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}", r.text());
    // b gives up r2; the waiting request of a is granted.
    assert_eq!(b.delete(&format!("/api/v1/dbs/main/locks/{}", lock_b), &[]).status, 204);
    assert_eq!(waiting.join().unwrap().status, 201);
}

#[test]
fn events_stream_record_changes_and_resume_with_last_event_id() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    mk(&d, "secret", &["A"]);
    // user1 may not read `secret`.
    let mut g = Grant::new(Level::Developer);
    g.files.insert("secret".into(), Rights::NONE);
    g.files.insert("f".into(), Rights::ALL);
    env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let u = env.token_client("user1", Level::Developer);
    let mut s = Sse::open(&u, "/api/v1/dbs/main/events", None);
    assert_eq!(s.status, 200);
    d.put(&format!("{}/f/records/e1", FILES), &[("If-None-Match", "*")], &body(&[("A", "1")]));
    d.put(&format!("{}/secret/records/hidden", FILES), &[("If-None-Match", "*")], &body(&[("A", "1")]));
    let tag = u.get(&format!("{}/f/records/e1", FILES)).header("etag").unwrap().to_string();
    let ev = s.next(Duration::from_secs(5)).expect("an event");
    assert_eq!(ev.name, "record");
    let j = text::json::parse(&ev.data).unwrap();
    assert_eq!((j.str("file"), j.str("id"), j.str("action"), j.str("etag")), (Some("f"), Some("e1"), Some("write"), Some(tag.as_str())));
    assert!(j.str("at").unwrap_or("").ends_with('Z'), "an event's time is an RFC 3339 string: {}", ev.data);
    assert_eq!(ev.id.as_deref(), j.num("seq").map(|n| n.to_string()).as_deref());
    let last_seen = ev.id.clone().unwrap();
    // The hidden file's change is not shown to this caller.
    assert!(s.next(Duration::from_millis(600)).is_none(), "an event for a file the caller may not read");
    drop(s);
    // Two more changes while disconnected.
    d.put(&format!("{}/f/records/e2", FILES), &[("If-None-Match", "*")], &body(&[("A", "2")]));
    let t1 = d.get(&format!("{}/f/records/e1", FILES)).header("etag").unwrap().to_string();
    d.delete(&format!("{}/f/records/e1", FILES), &[("If-Match", &t1)]);
    // Resuming gets exactly those two, in order, then waits.
    let mut s = Sse::open(&u, "/api/v1/dbs/main/events", Some(&last_seen));
    let e2 = s.next(Duration::from_secs(5)).expect("the first missed event");
    let e3 = s.next(Duration::from_secs(5)).expect("the second missed event");
    let (j2, j3) = (text::json::parse(&e2.data).unwrap(), text::json::parse(&e3.data).unwrap());
    assert_eq!((j2.str("id"), j2.str("action")), (Some("e2"), Some("write")));
    assert_eq!((j3.str("id"), j3.str("action")), (Some("e1"), Some("delete")));
    assert!(e2.id.as_ref().unwrap().parse::<u64>().unwrap() > last_seen.parse::<u64>().unwrap());
    assert!(e3.id.as_ref().unwrap().parse::<u64>().unwrap() > e2.id.as_ref().unwrap().parse::<u64>().unwrap());
    assert!(s.next(Duration::from_millis(500)).is_none());
}

#[test]
fn encrypted_fields_are_stored_encrypted_and_masked_for_those_without_decrypt() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "pat", &["NAME", "DX"]);
    // Encrypted fields are named once they exist, by an administrator in admin mode; a file cannot be made with them.
    let r = d.post(FILES, "{\"name\":\"pat2\",\"encrypted\":[\"DX\"]}");
    assert_eq!((r.status, r.code()), (422, "file.invalid".to_string()), "{}", r.text());
    let admin = env.elevated("admin2");
    let r = admin.send("PATCH", &format!("{}/pat", FILES), &[], Some("{\"encrypted\":[\"DX\"]}"));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("encrypted").unwrap().to_text(), "[\"DX\"]");
    // An encrypted field stays encrypted.
    let r = admin.send("PATCH", &format!("{}/pat", FILES), &[], Some("{\"encrypted\":[]}"));
    assert_eq!((r.status, r.code()), (422, "file.encryption_permanent".to_string()), "{}", r.text());
    // A clinician who may decrypt field 2 of `pat`; a clerk who may not.
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("pat".into(), vec![2]);
    env.sys().add_user("clin", "", PW, false, false, "test").unwrap();
    env.sys().set_grant("clin", "main", Some(g), "test").unwrap();
    env.sys().set_grant("user1", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    let clin = env.token_client("clin", Level::Developer);
    let clerk = env.token_client("user1", Level::Developer);
    let p = format!("{}/pat/records/p1", FILES);
    // The clerk may not set the encrypted field ...
    let r = clerk.put(&p, &[("If-None-Match", "*")], &body(&[("NAME", "Smith"), ("DX", "diagnosis")]));
    assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()), "{}", r.text());
    assert_eq!(reason(&r), "field");
    // ... the clinician may.
    let r = clin.put(&p, &[("If-None-Match", "*")], &body(&[("NAME", "Smith"), ("DX", "diagnosis")]));
    assert_eq!(r.status, 201, "{}", r.text());
    // On disk the field is ciphertext.
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    let ks = dbh.file("pat").unwrap().unwrap().ks;
    let stored = store::Reader::get(dbh.db.store().as_ref(), ks, b"p1").unwrap().unwrap();
    let f2: Vec<u8> = stored.split(|&b| b == 0x1d).nth(1).unwrap().to_vec();
    assert!(record::enc::is_encrypted(&f2) && record::enc::is_v2(&f2), "a new write is stored as e2:");
    assert!(!String::from_utf8_lossy(&stored).contains("diagnosis"));
    // bound to the file's id and the field's id: the value opens under the record's id and under no other
    let row = dbh.catalog_state().unwrap().files["pat"].row.clone();
    let key = dbh.db.crypt().field_key(&row.id, row.key_fid(2));
    let bound = record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) };
    assert_eq!(record::enc::open_v2(&key, bound, b"p1", &f2).unwrap(), b"diagnosis");
    assert!(record::enc::open_v2(&key, bound, b"p2", &f2).is_err(), "an e2 value copied to another record id does not open");
    // Clear for the clinician, masked (by name) for the clerk, the admin and the owner.
    let g1 = clin.get(&p);
    assert_eq!((val(&g1, "NAME"), val(&g1, "DX")), ("Smith".to_string(), "diagnosis".to_string()));
    assert_eq!(g1.json().arr("masked").map(|m| m.len()), Some(0));
    let g2 = clerk.get(&p);
    assert_eq!((val(&g2, "NAME"), val(&g2, "DX")), ("Smith".to_string(), "***".to_string()));
    assert_eq!(g2.json().get("masked").unwrap().to_text(), "[\"DX\"]");
    let tag2 = g2.header("etag").unwrap().to_string();
    assert_eq!(g2.json().str("etag"), Some(tag2.as_str()));
    let adm = env.token_client("admin1", Level::Developer);
    assert!(adm.get(&p).text().contains("\"masked\":[\"DX\"]"));
    // The list masks too.
    assert!(clerk.get(&format!("{}/pat/records", FILES)).text().contains("***"));
    // The clerk writes the record back with the mask in place: the field stays as it was.
    let r = clerk.put(&p, &[("If-Match", &tag2)], &body(&[("NAME", "Smythe"), ("DX", "***")]));
    assert_eq!(r.status, 200, "{}", r.text());
    let g1 = clin.get(&p);
    assert_eq!((val(&g1, "NAME"), val(&g1, "DX")), ("Smythe".to_string(), "diagnosis".to_string()));
    // Blanking the field without the right is refused.
    let tag = clerk.get(&p).header("etag").unwrap().to_string();
    let r = clerk.put(&p, &[("If-Match", &tag)], &body(&[("NAME", "Smythe"), ("DX", "")]));
    assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()));
    assert_eq!(reason(&r), "field");
    // An admin has no decrypt by default; break glass gives it, with a reason, audited - and only
    // while the session is in admin mode.
    let mut o = env.client();
    o.sign_in_fully("admin1");
    assert!(o.get(&p).text().contains("***"));
    let glass = "{\"file\":\"pat\",\"field\":\"DX\",\"reason\":\"emergency access\",\"minutes\":5}";
    let r = o.post("/api/v1/dbs/main/breakglass", glass);
    assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()), "break glass needs admin mode: {}", r.text());
    assert_eq!(reason(&r), "admin_mode");
    assert_eq!(o.elevate("admin1").status, 200);
    assert!(o.get(&p).text().contains("***"));
    let r = o.post("/api/v1/dbs/main/breakglass", glass);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.json().str("expires_at").unwrap_or("").ends_with('Z'), "{}", r.text());
    assert!(o.get(&p).text().contains("diagnosis"));
    // A field given by number is refused: fields are named.
    let r = o.post("/api/v1/dbs/main/breakglass", "{\"file\":\"pat\",\"field\":2,\"reason\":\"emergency access\"}");
    assert_eq!((r.status, r.code()), (422, "breakglass.invalid".to_string()), "{}", r.text());
    // Leaving admin mode takes the glass away with it, even though it was taken for five minutes.
    let r = o.delete("/api/v1/system/session/elevate", &[]);
    assert!(r.status == 200 || r.status == 204, "{}", r.text());
    assert!(o.get(&p).text().contains("***"), "the clear text outlived admin mode");
    assert_eq!(o.elevate_with(ADMIN_PW, &code_at("admin1", 1)).status, 200);
    assert!(o.get(&p).text().contains("diagnosis"), "back in admin mode the glass is still open");
    let a = o.get("/api/v1/dbs/main/audit?page_size=1000").text();
    assert!(a.contains("break glass on field DX") && a.contains("emergency access"), "{}", a);
    // A token cannot break glass (and a reason is required).
    assert_eq!(adm.post("/api/v1/dbs/main/breakglass", "{\"file\":\"pat\",\"field\":\"DX\",\"reason\":\"emergency access\"}").status, 403);
    assert_eq!(o.post("/api/v1/dbs/main/breakglass", "{\"file\":\"pat\",\"field\":\"DX\",\"reason\":\"x\"}").status, 422);
    // A value in the encrypted field that does not open (plaintext put there around the API) is never shown as
    // stored, even to the clinician who may decrypt: it is masked, and listed as masked.
    let mut s = dbh.db.session();
    // (around the trigger: storage refuses this write since DF-8, so it is seeded as data an earlier build stored)
    s.begin();
    s.put_raw(ks, b"p9", Some(b"Jones\x1dplanted in the clear")).unwrap();
    s.commit().unwrap();
    let g = clin.get(&format!("{}/pat/records/p9", FILES));
    assert!(!g.text().contains("planted") && g.text().contains("***") && g.text().contains("\"masked\":[\"DX\"]"), "{}", g.text());
}

#[test]
fn writes_and_reads_of_sensitive_files_are_audit_entries() {
    let env = Env::new();
    let d = dev(&env);
    mk(&d, "plain", &["A"]);
    mk(&d, "chart", &["A"]);
    let admin = env.elevated("admin1");
    let r = admin.send("PATCH", &format!("{}/chart", FILES), &[], Some("{\"sensitive\":true}"));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().boolean("sensitive"), Some(true));
    for f in ["plain", "chart"] {
        d.put(&format!("{}/{}/records/r1", FILES, f), &[("If-None-Match", "*")], &body(&[("A", "v")]));
    }
    let u = env.token_client("dev2", Level::Developer);
    u.get(&format!("{}/plain/records/r1", FILES));
    u.get(&format!("{}/chart/records/r1", FILES));
    u.get(&format!("{}/chart/records", FILES));
    let list = |q: &str| admin.get(&format!("/api/v1/dbs/main/audit?{}", q)).json();
    // Writes: every one, with the actor (the token and its user).
    let w = list("file=plain&id=r1&page_size=100");
    let es = w.arr("items").unwrap();
    assert_eq!(es.len(), 1, "only the write of plain/r1: {}", w.to_text());
    assert_eq!(es[0].str("action"), Some("write"));
    assert!(es[0].str("actor").unwrap().contains("(dev1)"), "{}", es[0].to_text());
    assert!(es[0].str("at").unwrap_or("").ends_with('Z'), "an entry's time is `at`, an RFC 3339 string: {}", es[0].to_text());
    // Reads: only of the sensitive file; "who saw this record" is answerable.
    let c = list("file=chart&id=r1&page_size=100");
    let acts: Vec<&str> = c.arr("items").unwrap().iter().map(|e| e.str("action").unwrap()).collect();
    assert_eq!(acts, vec!["write", "read", "read"], "{}", c.to_text());
    let who = list("file=chart&id=r1&user=dev2");
    assert_eq!(who.arr("items").unwrap().len(), 2);
    // Time filters: nothing happened before the epoch, everything after.
    assert_eq!(list("from=2100-01-01T00:00:00Z").arr("items").unwrap().len(), 0);
    assert!(!list("to=2100-01-01T00:00:00Z&from=2000-01-01T00:00:00Z").arr("items").unwrap().is_empty());
    assert_eq!(admin.get("/api/v1/dbs/main/audit?from=yesterday").status, 400);
    // The old paging member is refused.
    assert_eq!(admin.get("/api/v1/dbs/main/audit?after=3").status, 400);
    // The deletes are entries too.
    let t = d.get(&format!("{}/plain/records/r1", FILES)).header("etag").unwrap().to_string();
    d.delete(&format!("{}/plain/records/r1", FILES), &[("If-Match", &t)]);
    let w = list("file=plain&id=r1");
    assert_eq!(w.arr("items").unwrap().last().unwrap().str("action"), Some("delete"));
    // The journal itself is intact.
    assert!(env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.verify_audit().is_ok());
}

#[test]
fn a_database_made_by_conv_is_served_unchanged() {
    // The database `wmv conv` writes from the conv fixture `plain`: the file in keyspace 32,
    // its catalog row of five fields. Made aside, opened by the server on first use.
    let env = Env::new();
    let fixture = std::ffi::OsString::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../cleanroom/modules/conv/oracle/inputs/plain"));
    let imp = conv::import::import(&fixture, conv::import::Encoding::Utf8).unwrap();
    {
        let dbase = db::Database::create(&env.dir.join("legacy"), &env.master).unwrap();
        conv::write_database(&dbase, &conv::file_name_of(fixture.as_encoded_bytes()), &imp).unwrap();
    }
    env.sys().set_grant("user1", "legacy", Some(Grant::new(Level::Developer)), "test").unwrap();
    let u = env.token_client_in("user1", "legacy", Level::Developer);
    let r = u.get("/api/v1/dbs/legacy/files");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let f = &j.arr("items").unwrap()[0];
    assert_eq!((f.str("name"), f.boolean("sensitive")), (Some("plain"), Some(false)));
    // A file nothing describes: the default view says so, the raw view gives every record exactly as `wmv dump`
    // prints it (the canonical line: the id and the positional fields).
    let r = u.get("/api/v1/dbs/legacy/files/plain/records");
    assert_eq!((r.status, r.code()), (409, "file.undescribed".to_string()), "{}", r.text());
    let r = u.get("/api/v1/dbs/legacy/files/plain/records?view=raw&page_size=1000");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let got = j.arr("items").unwrap();
    assert_eq!(got.len(), imp.records.len());
    let canon = |g: &Json| format!("{{\"id\":{},\"fields\":{}}}", jstr(g.str("id").unwrap()), g.get("fields").unwrap().to_text());
    for (g, (id, data)) in got.iter().zip(&imp.records) {
        let want = String::from_utf8(record::encode_line(id, data)).unwrap();
        assert!(g.str("etag").is_some(), "no etag on {}", g.to_text());
        assert_eq!(canon(g), want.trim_end(), "record {}", String::from_utf8_lossy(id));
    }
    let first_tag = got[0].str("etag").unwrap().to_string();
    let (id0, data0) = &imp.records[0];
    let one = u.get(&format!("/api/v1/dbs/legacy/files/plain/records/{}?view=raw", String::from_utf8_lossy(id0)));
    assert_eq!(one.status, 200, "{}", one.text());
    assert_eq!(one.header("etag"), Some(first_tag.as_str()), "the listed etag is the record's own");
    assert_eq!(canon(&one.json()), String::from_utf8(record::encode_line(id0, data0)).unwrap().trim_end());
    // And it can be written (raw, by a developer): a new record, and a new file beside the old one (next keyspace).
    let r = u.put("/api/v1/dbs/legacy/files/plain/records/zz-new?view=raw", &[("If-None-Match", "*")], "{\"fields\":[[[\"new\"]]]}");
    assert_eq!(r.status, 201, "{}", r.text());
    // A token is for one database only: the same token does not open `main`.
    assert_eq!(u.get("/api/v1/dbs/main/files").status, 404);
    env.sys().set_grant("dev1", "legacy", Some(Grant::new(Level::Developer)), "test").unwrap();
    let dd = env.token_client_in("dev1", "legacy", Level::Developer);
    let r = dd.post("/api/v1/dbs/legacy/files", "{\"name\":\"second\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    let dbh = env.server.as_ref().unwrap().api().dbs.get("legacy").unwrap().unwrap();
    assert_eq!(dbh.file("second").unwrap().unwrap().ks, 41);
    assert_eq!(dbh.file("plain").unwrap().unwrap().ks, 40);
}

#[test]
fn many_clients_writing_lose_no_update() {
    let env = Env::with(Opts {
        cfg: Box::new(|c| {
            c.api.lock_wait_default_ms = 20_000;
            c.api.api_per_min = 1_000_000;
        }),
        ..Opts::default()
    });
    let d = dev(&env);
    mk(&d, "counter", &["A"]);
    d.put(&format!("{}/counter/records/n", FILES), &[("If-None-Match", "*")], &body(&[("A", "0")]));
    d.put(&format!("{}/counter/records/a", FILES), &[("If-None-Match", "*")], &body(&[("A", "1000")]));
    d.put(&format!("{}/counter/records/b", FILES), &[("If-None-Match", "*")], &body(&[("A", "1000")]));
    const THREADS: usize = 8;
    const EACH: usize = 20;
    let conflicts = Arc::new(AtomicU64::new(0));
    let mut hs = Vec::new();
    for t in 0..THREADS {
        let c = env.token_client(if t % 2 == 0 { "dev2" } else { "dev1" }, Level::Developer);
        let conflicts = conflicts.clone();
        hs.push(std::thread::spawn(move || {
            let p = "/api/v1/dbs/main/files/counter/records/n";
            for i in 0..EACH {
                // Read-modify-write with If-Match: retry on a conflict.
                loop {
                    let g = c.get(p);
                    assert_eq!(g.status, 200);
                    let n: u64 = val(&g, "A").parse().unwrap();
                    let tag = g.header("etag").unwrap().to_string();
                    let r = c.put(p, &[("If-Match", &tag)], &body(&[("A", &(n + 1).to_string())]));
                    match r.status {
                        200 => break,
                        412 => {
                            conflicts.fetch_add(1, Ordering::SeqCst);
                        }
                        s => panic!("unexpected {} {}", s, r.text()),
                    }
                }
                // A transfer between two records in one transaction keeps their sum.
                let (ga, gb) = (c.get("/api/v1/dbs/main/files/counter/records/a"), c.get("/api/v1/dbs/main/files/counter/records/b"));
                let num = |r: &Resp| -> i64 { val(r, "A").parse().unwrap() };
                let (va, vb) = (num(&ga), num(&gb));
                let tx = format!(
                    "{{\"items\":[{{\"op\":\"put\",\"file\":\"counter\",\"id\":\"a\",\"fields\":{{\"A\":\"{}\"}},\"if_match\":{}}},{{\"op\":\"put\",\"file\":\"counter\",\"id\":\"b\",\"fields\":{{\"A\":\"{}\"}},\"if_match\":{}}}]}}",
                    va - 1,
                    jstr(ga.header("etag").unwrap()),
                    vb + 1,
                    jstr(gb.header("etag").unwrap())
                );
                let r = c.post("/api/v1/dbs/main/batch", &tx);
                assert!(matches!(r.status, 200 | 412), "{} {}", r.status, r.text());
                let _ = i;
            }
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    let n: u64 = val(&d.get(&format!("{}/counter/records/n", FILES)), "A").parse().unwrap();
    assert_eq!(n, (THREADS * EACH) as u64, "an update was lost ({} conflicts retried)", conflicts.load(Ordering::SeqCst));
    let num = |p: &str| -> i64 { val(&d.get(p), "A").parse().unwrap() };
    assert_eq!(num(&format!("{}/counter/records/a", FILES)) + num(&format!("{}/counter/records/b", FILES)), 2000, "a transaction was half applied");
    assert!(env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.verify_audit().is_ok());
}

#[test]
fn graceful_stop_finishes_requests_and_ends_streams_and_releases_locks() {
    let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let mut env = Env::with(Opts { cfg: Box::new(move |c| c.api.log = Some(Arc::new({ let s = sink.clone(); move |l: &str| s.lock().unwrap().push(l.to_string()) }))), ..Opts::default() });
    let d = dev(&env);
    mk(&d, "f", &["A"]);
    let mut b = env.client();
    b.sign_in("dev2", PW);
    assert_eq!(b.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}").status, 201);
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    assert_eq!(dbh.db.locks().list().len(), 1);
    let mut s = Sse::open(&d, "/api/v1/dbs/main/events", None);
    // A request half-sent when the stop begins is finished and answered.
    let sock = env.sock.clone();
    let payload = body(&[("A", "late")]);
    let (tx_started, rx_started) = std::sync::mpsc::channel::<()>();
    let (tx_go, rx_go) = std::sync::mpsc::channel::<()>();
    let token = d.bearer.clone().unwrap();
    let inflight = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        let head = format!(
            "PUT /api/v1/dbs/main/files/f/records/late HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {}\r\nIf-None-Match: *\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            token,
            payload.len()
        );
        c.write_all(head.as_bytes()).unwrap();
        c.write_all(&payload.as_bytes()[..5]).unwrap();
        tx_started.send(()).unwrap();
        rx_go.recv().unwrap();
        c.write_all(&payload.as_bytes()[5..]).unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        out
    });
    rx_started.recv().unwrap();
    // An idle keep-alive connection is open too.
    let mut idle = std::os::unix::net::UnixStream::connect(&env.sock).unwrap();
    {
        use std::io::Write;
        idle.write_all(b"GET /health HTTP/1.1\r\nHost: t\r\n\r\n").unwrap();
    }
    std::thread::sleep(Duration::from_millis(200));
    let stopper = std::thread::spawn({
        let srv = env.server.take().unwrap();
        move || {
            let t0 = std::time::Instant::now();
            srv.stop();
            t0.elapsed()
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    tx_go.send(()).unwrap();
    let answer = inflight.join().unwrap();
    assert!(answer.starts_with("HTTP/1.1 201"), "the request in flight was not finished: {}", answer);
    let took = stopper.join().unwrap();
    assert!(took < Duration::from_secs(4), "the stop took {:?}", took);
    // The stream ended, the socket is gone, the session's lock was released, the head published.
    assert!(s.closed(Duration::from_secs(3)), "the event stream was not closed");
    assert!(!env.sock.exists(), "the socket file is still there");
    assert_eq!(dbh.db.locks().list().len(), 0, "a lock outlived the stop");
    assert!(std::os::unix::net::UnixStream::connect(&env.sock).is_err());
    let log = lines.lock().unwrap().join("\n");
    for why in ["start", "stop"] {
        assert!(log.contains(&format!("\"msg\":\"audit head\",\"why\":\"{}\"", why)), "no audit head at {}: {}", why, log);
    }
    // Every log line is JSON.
    for l in lines.lock().unwrap().iter() {
        assert!(text::json::parse(l).is_ok(), "{}", l);
    }
}
