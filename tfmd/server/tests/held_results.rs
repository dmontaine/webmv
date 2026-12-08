// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-28 part A through the API (`cleanroom/shared/df28-names.md` H1-H5, tests T7, T8, T13, T16): one owner keeps at most 6 held query
//! results per database; a 7th lets go of the owner's own (one read to its end first, else the least recently used), and a let-go result
//! answers exactly as an expired one.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn ok_change(c: &Client, body: &str) {
    let r = c.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {} {}", body, r.status, r.text());
}

/// ORDERS of 30 records: a query of them at page_size 10 is held, in 3 pages.
fn orders(dev: &Client) {
    ok_change(dev, r#"{"op":"create_file","file":"ORDERS"}"#);
    ok_change(dev, r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"number(2)","indexed":true}"#);
    for i in 1..=30 {
        let body = format!("{{\"fields\":{{\"AMOUNT\":{}}}}}", esc(&format!("{}.50", i * 10)));
        let r = dev.put(&format!("{}/files/ORDERS/records/o{:02}", DB, i), &[("If-None-Match", "*")], &body);
        assert_eq!(r.status, 201, "{}", r.text());
    }
}

/// Runs the big query; the first page (10 rows) and the held id.
fn run(c: &Client) -> (String, Json) {
    let r = c.post(&format!("{}/query", DB), &format!("{{\"sentence\":{},\"page_size\":10}}", esc("LIST ORDERS AMOUNT BY AMOUNT DESC")));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    (j.str("result_id").unwrap_or_else(|| panic!("{}", r.text())).to_string(), j)
}

fn page(c: &Client, id: &str, cursor: Option<&str>, size: usize) -> Resp {
    match cursor {
        Some(cur) => c.get(&format!("{}/results/{}?cursor={}&page_size={}", DB, id, cur, size)),
        None => c.get(&format!("{}/results/{}?page_size={}", DB, id, size)),
    }
}

/// Reads the answer to its end (one fetch of everything after the first page).
fn read_to_end(c: &Client, id: &str, first: &Json) {
    let cur = first.str("next").expect("a next page").to_string();
    let r = page(c, id, Some(&cur), 100);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(matches!(r.json().get("next"), Some(Json::Null)), "{}", r.text());
}

fn alive(c: &Client, id: &str) -> bool {
    let r = page(c, id, None, 10);
    assert!(r.status == 200 || r.code() == "query.result_not_found", "{}", r.text());
    r.status == 200
}

#[test]
fn a_let_go_result_answers_as_an_expired_one() {
    // T7: 7 queries, none fetched; the first is let go
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let ids: Vec<String> = (0..7).map(|_| run(&dev).0).collect();
    let gone = &ids[0];
    for r in [page(&dev, gone, None, 10), dev.post(&format!("{}/results/{}/save", DB, gone), r#"{"name":"twos"}"#)] {
        assert_eq!((r.status, r.code().as_str()), (404, "query.result_not_found"), "{}", r.text());
        assert!(r.text().contains("It expired, was dropped or is not yours"), "{}", r.text());
    }
    let d = dev.delete(&format!("{}/results/{}", DB, gone), &[]);
    assert_eq!((d.status, d.code().as_str()), (404, "query.result_not_found"), "{}", d.text());
    // the list no longer shows it, and shows the other six
    let l = dev.get(&format!("{}/results", DB)).json();
    let shown: Vec<String> = l.arr("items").unwrap().iter().map(|i| i.str("id").unwrap().to_string()).collect();
    assert_eq!(shown.len(), 6);
    assert!(!shown.contains(gone));
    // the second is still there
    assert_eq!(page(&dev, &ids[1], None, 10).status, 200);
}

#[test]
fn a_signed_in_person_without_a_token_lets_go_read_to_end_answers_first() {
    // T8: one signed-in user, no token
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let mut me = env.client();
    me.sign_in_fully("dev1");
    let (p, pj) = run(&me); // only its first page is fetched
    let done: Vec<String> = (0..5)
        .map(|_| {
            let (id, j) = run(&me);
            read_to_end(&me, &id, &j);
            id
        })
        .collect();
    // two more: each lets go of a done answer, never P
    let (a, _) = run(&me);
    let (b, _) = run(&me);
    assert!(!alive(&me, &done[0]) && !alive(&me, &done[1]), "the two oldest done answers went");
    assert!(alive(&me, &done[2]) && alive(&me, &a) && alive(&me, &b));
    let r = page(&me, &p, Some(pj.str("next").unwrap()), 10);
    assert_eq!(r.status, 200, "P's next page still answers: {}", r.text());
}

#[test]
fn done_by_a_limit_and_a_page_with_a_next_does_not_make_an_answer_done() {
    // T13: ?limit= that caps the answer makes it done; a page whose `next` is not null does not
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let ids: Vec<String> = (0..6).map(|_| run(&dev).0).collect();
    let r = dev.get(&format!("{}/results/{}?limit=5&page_size=10", DB, ids[3]));
    assert!(matches!(r.json().get("next"), Some(Json::Null)), "{}", r.text());
    run(&dev);
    assert!(!alive(&dev, &ids[3]), "the one read to its (capped) end went, though ids[0] is older");
    assert!(alive(&dev, &ids[0]));

    // the negative: a page whose next is not null leaves the answer not done
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let ids: Vec<String> = (0..6).map(|_| run(&dev).0).collect();
    let r = page(&dev, &ids[3], None, 10);
    assert!(r.json().str("next").is_some(), "{}", r.text());
    run(&dev);
    assert!(alive(&dev, &ids[3]), "it was fetched (a use) and is not done");
    assert!(!alive(&dev, &ids[0]), "the least recently used went");
}

#[test]
fn saving_is_a_use_and_listing_is_not() {
    // T12 through the API: `save` only gets
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let ids: Vec<String> = (0..6).map(|_| run(&dev).0).collect();
    assert_eq!(dev.get(&format!("{}/results", DB)).status, 200);
    // a save of a query's answer is refused as a list mismatch (not a SELECT) but it was a use
    let s = dev.post(&format!("{}/results/{}/save", DB, ids[0]), r#"{"name":"x"}"#);
    assert_eq!(s.code(), "query.list_mismatch", "{}", s.text());
    run(&dev);
    let l = dev.get(&format!("{}/results", DB)).json();
    let shown: Vec<String> = l.arr("items").unwrap().iter().map(|i| i.str("id").unwrap().to_string()).collect();
    assert!(shown.contains(&ids[0]), "the saved-from answer was used");
    assert!(!shown.contains(&ids[1]), "the second, the least recently used, went");
}

#[test]
fn fifty_paged_queries_of_one_token_hold_at_most_six() {
    // T16: the deterministic stand-in for the stress; with only this token active the server-wide count is its own
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    for _ in 0..50 {
        let (id, j) = run(&dev);
        read_to_end(&dev, &id, &j);
    }
    let admin = env.elevated("admin1");
    let u = admin.get("/api/v1/system/usage").json();
    let held = u.get("held").cloned().unwrap();
    let n = held.num("results").unwrap();
    assert!(n <= 6, "{}", held.to_text());
    assert!(n >= 1);
}
