// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-29 through the API (`cleanroom/shared/df29-names.md`, tests T1, T3, T6, T7, T8, T10, T11 and clarification C24): the in-memory select
//! lists are bounded per person and per server, a replaced list is known by its generation, the DELETE route drops both stores and asks the
//! right to delete before it drops anything, `TO` needs the `create` right, and a kept list answers with `from_kept`.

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

fn q(c: &Client, sentence: &str) -> Resp {
    c.post(&format!("{}/query", DB), &format!("{{\"sentence\":{}}}", esc(sentence)))
}

fn tree(c: &Client, tree: &str) -> Resp {
    c.post(&format!("{}/query", DB), &format!("{{\"tree\":{}}}", tree))
}

fn explain(c: &Client, sentence: &str) -> Resp {
    c.post(&format!("{}/query/explain", DB), &format!("{{\"sentence\":{}}}", esc(sentence)))
}

/// ORDERS of 150 records, AMOUNT 1 to 150; ids `o001`..`o150` (one cell each).
fn orders(dev: &Client) {
    assert_eq!(make_file(dev, "ORDERS", "").status, 201);
    let r = dev.post(&format!("{}/catalog/changes", DB), r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"integer"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    for i in 1..=150 {
        let r = dev.put(&format!("{}/files/ORDERS/records/o{:03}", DB, i), &[("If-None-Match", "*")], &recn(&[("AMOUNT", &i.to_string())]));
        assert_eq!(r.status, 201, "{}", r.text());
    }
}

fn held(admin: &Client) -> Json {
    let r = admin.get("/api/v1/system/usage");
    assert_eq!(r.status, 200, "{}", r.text());
    r.json().get("held").cloned().unwrap()
}

fn pin_cap(admin: &Client, cells: u64) {
    let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(&format!("{{\"query_held_cells\": {}}}", cells)));
    assert_eq!(r.status, 200, "{}", r.text());
}

fn using(c: &Client, name: &str) -> Resp {
    q(c, &format!("COUNT ORDERS USING {}", name))
}

#[test]
fn t1_a_twenty_first_list_lets_go_the_least_recently_used_of_the_persons_own() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    let bob = env.token_client("dev2", Level::Developer);
    orders(&dev);
    assert_eq!(q(&bob, "SELECT ORDERS WHERE AMOUNT <= 2 TO b1").status, 200);
    for i in 1..=20 {
        assert_eq!(q(&dev, &format!("SELECT ORDERS WHERE AMOUNT <= 2 TO l{}", i)).status, 200);
    }
    // l1 is used (an explain counts as a use), so the 21st lets l2 go instead (worked example 2)
    assert_eq!(explain(&dev, "COUNT ORDERS USING l1").status, 200);
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 2 TO l21").status, 200);
    assert_eq!(using(&dev, "l1").status, 200);
    let gone = using(&dev, "l2");
    assert_eq!((gone.status, gone.code().as_str()), (404, "query.list_missing"), "{}", gone.text());
    assert_eq!(using(&dev, "l3").status, 200);
    // another person's list is untouched
    assert_eq!(using(&bob, "b1").status, 200);
    // without a use, the first is the one that goes (worked example 1)
    let env2 = Env::new();
    let dev2 = env2.token_client("dev1", Level::Developer);
    orders(&dev2);
    for i in 1..=21 {
        assert_eq!(q(&dev2, &format!("SELECT ORDERS WHERE AMOUNT <= 2 TO l{}", i)).status, 200);
    }
    assert_eq!(using(&dev2, "l1").code(), "query.list_missing");
    assert_eq!(using(&dev2, "l2").status, 200);
    // a replacement at 20 lets nothing go
    assert_eq!(q(&dev2, "SELECT ORDERS WHERE AMOUNT <= 3 TO l2").status, 200);
    assert_eq!(using(&dev2, "l3").status, 200);
}

#[test]
fn t3_the_cells_the_share_the_class_and_the_servers_budget() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    let bob = env.token_client("dev2", Level::Developer);
    let admin = env.elevated("admin2");
    orders(&dev);
    pin_cap(&admin, 2_000);
    // a list of 150 ids (151 cells with its name) under a share of 250
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 150 TO x").status, 200);
    let h = held(&admin);
    assert_eq!((h.num("lists"), h.num("cap")), (Some(151), Some(2_000)), "{}", h.to_text());
    // the cap is lowered under what is held: a shrinking replacement still succeeds
    pin_cap(&admin, 1_000);
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 99 TO x").status, 200, "a shrinking exchange always succeeds");
    assert_eq!(held(&admin).num("lists"), Some(100));
    assert_eq!(dev.delete(&format!("{}/results/x", DB), &[]).status, 204);
    assert_eq!(held(&admin).num("lists"), Some(0), "the cells come back");
    // the share is 125 cells: a list alone over it is 422 query.limit without a Retry-After, naming the setting
    let big = q(&dev, "SELECT ORDERS TO big");
    assert_eq!((big.status, big.code().as_str()), (422, "query.limit"), "{}", big.text());
    assert!(big.header("retry-after").is_none() && big.text().contains("query_held_cells"), "{}", big.text());
    assert_eq!(held(&admin).num("lists"), Some(0));
    // 100 ids and the name: 101 cells
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 100 TO a").status, 200);
    assert_eq!(held(&admin).num("lists"), Some(101));
    // past the share the person's own least recently used goes: b lets a go
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 100 TO b").status, 200);
    assert_eq!(using(&dev, "a").code(), "query.list_missing");
    assert_eq!(held(&admin).num("lists"), Some(101));
    // a replacement that fits only by the exchange (101 -> 121 under a share of 125)
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 120 TO b").status, 200);
    assert_eq!(held(&admin).num("lists"), Some(121));
    assert_eq!(using(&dev, "b").status, 200, "the new list answers");
    // the server's budget: held results (two columns, 300 cells each) take 900 of the 1,000; the lists are let go first
    assert_eq!(dev.delete(&format!("{}/results/b", DB), &[]).status, 204);
    for _ in 0..3 {
        let r = dev.post(&format!("{}/query", DB), &format!("{{\"sentence\":{},\"page_size\":10}}", esc("LIST ORDERS AMOUNT")));
        assert_eq!(r.status, 200, "{}", r.text());
    }
    let cells = held(&admin).num("cells").unwrap();
    assert!((900..1000).contains(&cells), "{}", cells);
    let room = 1000 - cells;
    let busy = q(&bob, &format!("SELECT ORDERS WHERE AMOUNT <= {} TO c", room));
    assert_eq!((busy.status, busy.code().as_str()), (503, "server.busy"), "{}", busy.text());
    assert!(busy.header("retry-after").is_some(), "{}", busy.text());
    assert_eq!(held(&admin).num("lists"), Some(0), "a refusal holds nothing");
    // a refusal lets nothing of the person's own go: dev1 holds a list, then a refused one leaves it
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 5 TO keep").status, 200);
    let busy = q(&dev, &format!("SELECT ORDERS WHERE AMOUNT <= {} TO more", room + 10));
    assert_eq!(busy.code(), "server.busy", "{}", busy.text());
    assert_eq!(using(&dev, "keep").status, 200);
}

#[test]
fn t6_a_list_replaced_by_the_same_person_since_the_answer_is_409_and_a_gone_one_404() {
    let env = Env::new();
    let a = env.token_client("dev1", Level::Developer);
    let b = env.token_client("dev1", Level::Developer);
    orders(&a);
    let r1 = q(&a, "SELECT ORDERS WHERE AMOUNT <= 5 TO x").json().str("result_id").map(str::to_string).unwrap();
    assert_eq!(q(&b, "SELECT ORDERS WHERE AMOUNT <= 7 TO x").status, 200);
    let save = a.post(&format!("{}/results/{}/save", DB, r1), r#"{"name":"x"}"#);
    assert_eq!((save.status, save.code().as_str()), (409, "query.list_replaced"), "{}", save.text());
    // the list is let go altogether: 404 as before
    assert_eq!(a.delete(&format!("{}/results/x", DB), &[]).status, 204);
    let save = a.post(&format!("{}/results/{}/save", DB, r1), r#"{"name":"x"}"#);
    assert_eq!((save.status, save.code().as_str()), (404, "query.list_missing"), "{}", save.text());
    // an answer that is the list's own saves
    let r2 = q(&a, "SELECT ORDERS WHERE AMOUNT <= 5 TO y").json().str("result_id").map(str::to_string).unwrap();
    assert_eq!(a.post(&format!("{}/results/{}/save", DB, r2), r#"{"name":"y"}"#).status, 200);
}

#[test]
fn t7_the_delete_route_drops_the_list_in_memory_and_the_kept_one_and_asks_the_right_first() {
    let env = Env::new();
    let alice = env.token_client("dev1", Level::Developer);
    let bob = env.token_client("dev2", Level::Developer);
    let read = env.token_client_scoped("dev1", "main", Level::Developer, &["read".to_string()]);
    let admin = env.elevated("admin2");
    orders(&alice);
    assert_eq!(q(&alice, "SELECT ORDERS WHERE AMOUNT <= 5 TO l3").status, 200);
    assert_eq!(q(&bob, "SELECT ORDERS WHERE AMOUNT <= 6 TO l3").status, 200);
    // 5 ids and a name, 6 ids and a name
    assert_eq!(held(&admin).num("lists"), Some(13));
    // worked example 7: a read token's DELETE of her in-memory list is refused (scope) and drops nothing
    let r = read.delete(&format!("{}/results/l3", DB), &[]);
    assert_denied(&r, "scope", "a read token's DELETE of a list");
    assert_eq!(using(&alice, "l3").status, 200);
    assert_eq!(held(&admin).num("lists"), Some(13));
    // her own token's DELETE: 204, the list gone, its cells back; the name is compared in lower case; Bob's untouched
    assert_eq!(alice.delete(&format!("{}/results/L3", DB), &[]).status, 204);
    assert_eq!(using(&alice, "l3").code(), "query.list_missing");
    assert_eq!(held(&admin).num("lists"), Some(7));
    assert_eq!(using(&bob, "l3").status, 200);
    // nothing of that name in either store: 404 as before
    assert_eq!(alice.delete(&format!("{}/results/l3", DB), &[]).status, 404);
}

#[test]
fn t7_c24_a_refused_delete_leaves_the_held_result_the_list_and_the_kept_list_in_place() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    // one token with create but not delete
    let c = env.token_client_scoped("dev1", "main", Level::Developer, &["read".to_string(), "create".to_string()]);
    let r6 = q(&c, "SELECT ORDERS WHERE AMOUNT <= 6 TO k6").json().str("result_id").map(str::to_string).unwrap();
    assert_eq!(c.post(&format!("{}/results/{}/save", DB, r6), r#"{"name":"k6"}"#).status, 200);
    let r = c.delete(&format!("{}/results/{}", DB, r6), &[]);
    assert_denied(&r, "scope", "the DELETE of a kept list by its result's id needs delete");
    assert_eq!(c.get(&format!("{}/results/{}", DB, r6)).status, 200, "the held result is still there");
    assert_eq!(using(&c, "k6").status, 200, "the list is still there");
    let r = c.delete(&format!("{}/results/k6", DB), &[]);
    assert_denied(&r, "scope", "the DELETE by name needs delete too");
    assert_eq!(c.get(&format!("{}/results/{}", DB, r6)).status, 200);
    let l = c.get(&format!("{}/results", DB)).json();
    assert!(l.arr("items").unwrap().iter().any(|i| i.str("name") == Some("k6")), "{}", l.to_text());
    // a token that may delete drops both stores by the name (the held result is the token's own, as before)
    assert_eq!(dev.delete(&format!("{}/results/k6", DB), &[]).status, 204);
    assert_eq!(using(&c, "k6").code(), "query.list_missing");
    assert!(!c.get(&format!("{}/results", DB)).json().arr("items").unwrap().iter().any(|i| i.str("name") == Some("k6")));
}

#[test]
fn t8_who_may_make_a_list() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    let sentence = "SELECT ORDERS WHERE AMOUNT <= 3 TO mine";
    // a signed-in person's own session may
    let mut s = env.client();
    s.sign_in_fully("dev1");
    assert_eq!(q(&s, sentence).status, 200, "a session makes a list");
    // a token with create may; a read-only token may not (403 permission.denied, reason scope), and nothing is scanned
    let c = env.token_client_scoped("dev1", "main", Level::Developer, &["read".to_string(), "create".to_string()]);
    assert_eq!(q(&c, sentence).status, 200, "a create token makes a list");
    let read = env.token_client_scoped("dev1", "main", Level::Developer, &["read".to_string()]);
    assert_denied(&q(&read, sentence), "scope", "a read token makes no list");
    // the read token still runs a SELECT without TO and explains one with TO
    assert_eq!(q(&read, "SELECT ORDERS WHERE AMOUNT <= 3").status, 200);
    assert_eq!(explain(&read, sentence).status, 200);
    // a tree with `to` is the same as the sentence
    let made = tree(&dev, r#"{"verb":"select","file":"ORDERS","to":"t"}"#);
    assert_eq!(made.status, 200, "{}", made.text());
}

#[test]
fn t10_a_kept_list_answers_with_from_kept_and_a_held_one_does_not() {
    let mut env = Env::new();
    {
        let dev = env.token_client("dev1", Level::Developer);
        orders(&dev);
        let r = q(&dev, "SELECT ORDERS WHERE AMOUNT <= 4 TO twos");
        let id = r.json().str("result_id").map(str::to_string).unwrap();
        assert_eq!(dev.post(&format!("{}/results/{}/save", DB, id), r#"{"name":"twos"}"#).status, 200);
        let held = using(&dev, "twos");
        assert_eq!(held.status, 200);
        assert!(held.json().get("from_kept").is_none(), "answered from the list held in memory: {}", held.text());
    }
    env.restart();
    let dev = env.token_client("dev1", Level::Developer);
    let r = using(&dev, "twos");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("from_kept"), Some(&Json::Bool(true)), "{}", r.text());
    assert!(r.json().get("warnings").is_none(), "a plain member, not a warning: {}", r.text());
}

#[test]
fn t11_list_names_are_bounded() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    orders(&dev);
    for bad in ["a b".to_string(), "n".repeat(129), "a\\tb".to_string(), String::new()] {
        let r = tree(&dev, &format!(r#"{{"verb":"select","file":"ORDERS","to":"{}"}}"#, bad));
        assert_eq!((r.status, r.code().as_str()), (400, "query.list_name"), "{:?}: {}", bad, r.text());
    }
    let r = tree(&dev, &format!(r#"{{"verb":"select","file":"ORDERS","using":"{}"}}"#, "n".repeat(129)));
    assert_eq!(r.code(), "query.list_name", "{}", r.text());
    assert_eq!(q(&dev, "SELECT ORDERS WHERE AMOUNT <= 3 TO open.orders").status, 200);
    assert_eq!(using(&dev, "open.orders").status, 200);
    assert_eq!(tree(&dev, &format!(r#"{{"verb":"select","file":"ORDERS","to":"{}"}}"#, "n".repeat(128))).status, 200);
}
