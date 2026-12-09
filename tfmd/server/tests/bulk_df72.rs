// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Round df72: a bulk run over a file with an encrypted field (DF-73: the run sealed a decrypting caller's field a second time and
//! skipped a non-decrypting caller's records) and the plan's digests keyed over the caller's view (DF-72: a change to a field the
//! caller may not read does not move the where digest, is no conflict in a run or an undo, and is kept).

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;

const DB: &str = "/api/v1/dbs/main";

/// ORDERS: STATUS (1), CARD (2, encrypted), QTY (3).  dev1 may decrypt CARD (ann); dev2 may not (dev).
fn setup() -> (Env, Client, Client) {
    let env = Env::new();
    let ann = env.token_client("dev1", Level::Developer);
    let dev = env.token_client("dev2", Level::Developer);
    make_described(&ann, "ORDERS", &[("STATUS", "text"), ("CARD", "text"), ("QTY", "integer")]);
    let admin = env.elevated("admin1");
    encrypt_fields(&admin, "ORDERS", &["CARD"]);
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("ORDERS".into(), vec![2]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    for (id, status, card, qty) in [("O1", "open", "4111-0001", "1"), ("O2", "open", "4111-0002", "2"), ("O3", "open", "4111-0003", "3"), ("O4", "done", "4111-0004", "4")] {
        let r = ann.put(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"STATUS":"{}","CARD":"{}","QTY":"{}"}}}}"#, status, card, qty));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    (env, ann, dev)
}

fn stored(env: &Env, id: &str) -> Vec<u8> {
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    let info = dbh.file("ORDERS").unwrap().unwrap();
    store::Reader::get(dbh.db.store().as_ref(), info.ks, id.as_bytes()).unwrap().unwrap()
}

/// The stored bytes of the whole CARD field (ciphertext) of a record.
fn card_bytes(env: &Env, id: &str) -> Vec<u8> {
    stored(env, id).split(|&b| b == record::FIELD_MARK).nth(1).unwrap_or(&[]).to_vec()
}

fn field_of(c: &Client, id: &str, name: &str) -> String {
    let r = c.get(&format!("{}/files/ORDERS/records/{}", DB, id));
    assert_eq!(r.status, 200, "{}", r.text());
    r.json().get("fields").and_then(|f| f.str(name)).unwrap_or("").to_string()
}

fn where_plan(c: &Client, where_: &str, status: &str) -> Resp {
    c.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ORDERS","where":"{}","set":[{{"field":"STATUS","value":"{}"}}]}}"#, where_, status))
}

fn rows_plan(c: &Client, ids: &[&str], status: &str) -> Resp {
    let rows: Vec<String> = ids.iter().map(|i| format!(r#"{{"id":"{}","fields":{{"STATUS":"{}"}}}}"#, i, status)).collect();
    c.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ORDERS","rows":[{}]}}"#, rows.join(",")))
}

fn run(c: &Client, plan: &Resp) -> Resp {
    assert_eq!(plan.status, 200, "{}", plan.text());
    c.post(&format!("{}/bulk/{}/run", DB, plan.json().str("plan").unwrap()), "{}")
}

fn undo(c: &Client, run: &Resp) -> Resp {
    c.post(&format!("{}/bulk/{}/undo", DB, run.json().str("undo").unwrap()), "{}")
}

/// Every selected record written, none rejected or in conflict (C4).
fn all_written(r: &Resp, n: u64) {
    let j = r.json();
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((j.num("selected"), j.num("changed"), j.arr("rejected").map(|a| a.len()), j.arr("conflicts").map(|a| a.len())), (Some(n), Some(n), Some(0), Some(0)), "{}", r.text());
}

/// One caller, both plan forms: the run writes every record and leaves CARD as it was, byte for byte; the undo restores STATUS only.
fn run_and_undo_leave_card_alone(env: &Env, ann: &Client, who: &Client, who_decrypts: bool) {
    let before: Vec<Vec<u8>> = ["O1", "O2", "O3", "O4"].iter().map(|i| card_bytes(env, i)).collect();
    let clear = |i: &str| format!("4111-000{}", &i[1..]);
    let check_card = |what: &str| {
        for (n, id) in ["O1", "O2", "O3", "O4"].iter().enumerate() {
            assert_eq!(card_bytes(env, id), before[n], "{}: CARD of {} changed on disk", what, id);
            assert_eq!(field_of(ann, id, "CARD"), clear(id), "{}: ann reads CARD of {}", what, id);
            let seen = field_of(who, id, "CARD");
            assert_eq!(seen, if who_decrypts { clear(id) } else { "***".to_string() }, "{}: {} reads CARD of {}", what, who_decrypts, id);
        }
    };
    // where plan
    let r = run(who, &where_plan(who, "STATUS = 'open'", "closed"));
    all_written(&r, 3);
    check_card("where run");
    for id in ["O1", "O2", "O3"] {
        assert_eq!(field_of(ann, id, "STATUS"), "closed");
    }
    assert_eq!(field_of(ann, "O4", "STATUS"), "done");
    let u = undo(who, &r);
    assert_eq!((u.status, u.json().num("restored"), u.json().arr("conflicts").map(|a| a.len()), u.json().arr("rejected").map(|a| a.len())), (200, Some(3), Some(0), Some(0)), "{}", u.text());
    check_card("where undo");
    for id in ["O1", "O2", "O3"] {
        assert_eq!(field_of(ann, id, "STATUS"), "open");
    }
    // rows plan
    let r = run(who, &rows_plan(who, &["O1", "O2", "O3"], "closed"));
    all_written(&r, 3);
    check_card("rows run");
    assert_eq!(field_of(ann, "O2", "STATUS"), "closed");
    let u = undo(who, &r);
    assert_eq!((u.status, u.json().num("restored"), u.json().arr("conflicts").map(|a| a.len())), (200, Some(3), Some(0)), "{}", u.text());
    check_card("rows undo");
    assert_eq!(field_of(ann, "O2", "STATUS"), "open");
}

#[test]
fn a_bulk_run_by_a_caller_who_may_not_decrypt_writes_every_record_and_leaves_the_encrypted_field_as_it_was() {
    let (env, ann, dev) = setup();
    run_and_undo_leave_card_alone(&env, &ann, &dev, false);
}

#[test]
fn a_bulk_run_by_a_caller_who_may_decrypt_never_seals_an_encrypted_field_a_second_time() {
    let (env, ann, _dev) = setup();
    let ann2 = env.token_client("dev1", Level::Developer);
    run_and_undo_leave_card_alone(&env, &ann, &ann2, true);
}

#[test]
fn a_change_to_a_field_the_caller_may_not_read_does_not_move_the_where_digest_and_is_kept() {
    let (_env, ann, dev) = setup();
    let first = where_plan(&dev, "STATUS = 'open'", "closed");
    let d = first.json().str("selection_digest").unwrap().to_string();
    // ann changes the CARD of one selected record
    let tag = ann.get(&format!("{}/files/ORDERS/records/O2", DB)).header("etag").unwrap().to_string();
    let r = ann.put(&format!("{}/files/ORDERS/records/O2", DB), &[("If-Match", &tag)], r#"{"fields":{"STATUS":"open","CARD":"5555-9999","QTY":"2"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(where_plan(&dev, "STATUS = 'open'", "closed").json().str("selection_digest"), Some(d.as_str()), "dev's digest does not move");
    // ann's own digest differs from dev's (their views differ), and moves with the change she can see
    let a = where_plan(&ann, "STATUS = 'open'", "closed").json().str("selection_digest").unwrap().to_string();
    assert_ne!(a, d);
    let r = run(&dev, &first);
    all_written(&r, 3);
    assert_eq!(field_of(&ann, "O2", "CARD"), "5555-9999", "ann's new CARD is kept");
    // a visible change after the plan: 409
    let second = where_plan(&dev, "STATUS = 'done'", "open");
    let tag = ann.get(&format!("{}/files/ORDERS/records/O4", DB)).header("etag").unwrap().to_string();
    assert_eq!(ann.put(&format!("{}/files/ORDERS/records/O4", DB), &[("If-Match", &tag)], r#"{"fields":{"STATUS":"done","CARD":"4111-0004","QTY":"44"}}"#).status, 200);
    let r = run(&dev, &second);
    assert_eq!((r.status, r.code().as_str()), (409, "bulk.selection_changed"), "{}", r.text());
}

#[test]
fn the_rows_digest_is_keyed_and_differs_for_two_plans_of_the_same_rows_and_an_unreadable_change_is_kept() {
    let (env, ann, dev) = setup();
    let one = rows_plan(&dev, &["O1", "O2"], "closed");
    let two = rows_plan(&dev, &["O1", "O2"], "closed");
    assert_ne!(one.json().str("selection_digest"), two.json().str("selection_digest"));
    let tag = ann.get(&format!("{}/files/ORDERS/records/O1", DB)).header("etag").unwrap().to_string();
    assert_eq!(ann.put(&format!("{}/files/ORDERS/records/O1", DB), &[("If-Match", &tag)], r#"{"fields":{"STATUS":"open","CARD":"7777-0001","QTY":"1"}}"#).status, 200);
    let r = run(&dev, &one);
    all_written(&r, 2);
    assert_eq!(field_of(&ann, "O1", "CARD"), "7777-0001");
    assert_eq!(field_of(&ann, "O1", "STATUS"), "closed");
    let _ = env;
}

#[test]
fn an_undo_restores_what_the_run_set_keeps_a_later_change_to_another_field_and_lists_a_set_field_that_changed() {
    let (env, ann, dev) = setup();
    let r = run(&dev, &where_plan(&dev, "STATUS = 'open'", "closed"));
    all_written(&r, 3);
    // ann changes CARD of O1 and STATUS of O2 after the run
    let tag = ann.get(&format!("{}/files/ORDERS/records/O1", DB)).header("etag").unwrap().to_string();
    assert_eq!(ann.put(&format!("{}/files/ORDERS/records/O1", DB), &[("If-Match", &tag)], r#"{"fields":{"STATUS":"closed","CARD":"8888-0001","QTY":"1"}}"#).status, 200);
    let tag = ann.get(&format!("{}/files/ORDERS/records/O2", DB)).header("etag").unwrap().to_string();
    assert_eq!(ann.put(&format!("{}/files/ORDERS/records/O2", DB), &[("If-Match", &tag)], r#"{"fields":{"STATUS":"shipped","CARD":"4111-0002","QTY":"2"}}"#).status, 200);
    let u = undo(&dev, &r);
    assert_eq!((u.status, u.json().num("restored"), u.json().get("conflicts").map(|c| c.to_text())), (200, Some(2), Some("[\"O2\"]".to_string())), "{}", u.text());
    assert_eq!((field_of(&ann, "O1", "STATUS"), field_of(&ann, "O1", "CARD")), ("open".to_string(), "8888-0001".to_string()));
    assert_eq!(field_of(&ann, "O2", "STATUS"), "shipped");
    assert_eq!(field_of(&ann, "O3", "STATUS"), "open");
    let _ = env;
}

#[test]
fn no_unkeyed_record_hash_is_in_the_plan_or_its_token() {
    let (env, _ann, dev) = setup();
    let r = where_plan(&dev, "STATUS = 'open'", "closed");
    let j = r.json();
    let digest = j.str("selection_digest").unwrap();
    // the digest is not the old unkeyed one (BLAKE2b over id, 0, the hash of the stored bytes, newline)
    let mut old = Vec::new();
    for id in ["O1", "O2", "O3"] {
        old.extend_from_slice(id.as_bytes());
        old.push(0);
        old.extend_from_slice(format!("\"{}\"", crypto::to_hex(&crypto::hash(&stored(&env, id))[..16])).as_bytes());
        old.push(b'\n');
    }
    assert_ne!(digest, crypto::to_hex(&crypto::hash(&old)), "the digest is not reproducible from the stored bytes");
    assert_eq!(digest.len(), 64);
}
