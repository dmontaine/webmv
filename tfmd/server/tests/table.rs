// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The table control's source contract over HTTP (table design sections 1 and 2, round 2a): counts and
//! the cap, held results, the MAC'd cursor and its stability across ties, seek, fetch by ids, filters per
//! type, distinct values, totals and breaks with the minimum-count withholding, the layout preference and
//! saved views, and every refusal: a hidden, masked, encrypted or multivalued field, a tampered cursor or
//! another person's, an expired held result.

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";
const APP: &str = "/api/v1/dbs/main/apps/shop";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn change(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

const ITEMS_FORM: &str = r#"{"webmv":1,"title":"Items","file":"ITEMS","allow":["read"],"sections":[{"fields":["name","qty","due",{"field":"owner","hidden":true},"secret","tags","paid"]}]}"#;
const MINE_FORM: &str = r#"{"webmv":1,"title":"Mine","file":"ITEMS","allow":["read"],"where":"OWNER = :me","sections":[{"fields":["name","qty"]}]}"#;
const SHOP_APP: &str = r#"{"webmv":1,"title":"Shop","menu":[{"label":"Items","form":"items"},{"label":"Mine","form":"mine"}]}"#;

const NAMES: [&str; 4] = ["delta", "alpha", "charlie", "bravo"];

struct Fx {
    env: Env,
    dev: Client,
    admin: Client,
    user: Client,
    dev2: Client,
}

/// 40 items I01..I40: names cycle over four (ties), qty is i % 5 (ties) and empty when i is a multiple of 7,
/// owner alternates user1 / dev1, SECRET is encrypted.
fn setup() -> Fx {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"ITEMS"}"#).status, 201);
    for (n, pos, ty, extra) in [("NAME", 1, "text", ""), ("QTY", 2, "integer", ""), ("DUE", 3, "date", ""), ("OWNER", 4, "text", ""), ("SECRET", 5, "text", ""), ("TAGS", 6, "text", r#","shape":"multi""#), ("PAID", 7, "boolean", "")] {
        change(&dev, &format!(r#"{{"op":"define_field","file":"ITEMS","name":"{}","pos":{},"type":"{}"{}}}"#, n, pos, ty, extra));
    }
    let admin = env.elevated("admin1");
    let r = admin.send("PATCH", &format!("{}/files/ITEMS", DB), &[], Some(r#"{"encrypted":["SECRET"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("ITEMS".into(), vec![5]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    for i in 1..=40 {
        let qty = if i % 7 == 0 { String::new() } else { (i % 5).to_string() };
        let owner = if i % 2 == 1 { "user1" } else { "dev1" };
        let due = format!("2026-02-{:02}", (i % 28) + 1);
        let r = dev.put(&format!("{}/files/ITEMS/records/I{:02}", DB, i), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"NAME":"{}","QTY":"{}","DUE":"{}","OWNER":"{}","SECRET":"s3cret","TAGS":["t1","t2"],"PAID":"false"}}}}"#, NAMES[i % 4], qty, due, owner));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let files: Vec<(&str, &str)> = vec![("forms/items.form.json", ITEMS_FORM), ("forms/mine.form.json", MINE_FORM), ("apps/shop.app.json", SHOP_APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    let r = admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"],"people":["dev1","dev2"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let user = env.token_client("user1", Level::User);
    let dev2 = env.token_client("dev2", Level::Developer);
    Fx { env, dev, admin, user, dev2 }
}

fn table(form: &str) -> String {
    format!("{}/forms/{}/table", APP, form)
}

fn q(c: &Client, body: &str) -> Resp {
    c.post(&table("items"), body)
}

fn ok(c: &Client, body: &str) -> Json {
    let r = q(c, body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
    r.json()
}

fn ids(j: &Json) -> Vec<String> {
    j.arr("items").unwrap().iter().map(|r| r.str("id").unwrap().to_string()).collect()
}

fn field_of(j: &Json, i: usize, key: &str) -> String {
    let rec = &j.arr("items").unwrap()[i];
    match rec.get("fields").and_then(|f| f.get(key)) {
        Some(Json::Str(s)) => s.clone(),
        other => format!("{:?}", other),
    }
}

/// The opaque cursor of an offset (base64url of `o:N`, no padding).
fn cursor_of(n: usize) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let b = format!("o:{}", n).into_bytes();
    let mut out = String::new();
    for c in b.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..(c.len() + 1) {
            out.push(A[((v >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn refused(r: &Resp, status: u16, code: &str) {
    assert_eq!((r.status, r.code().as_str()), (status, code), "{}", r.text());
}

/// Every id of the source in order, taken from one snapshot page of 500.
fn all_ids(c: &Client, sort: &str) -> Vec<String> {
    ids(&ok(c, &format!(r#"{{"sort":{},"page_size":500}}"#, sort)))
}

// ---- counts, the cap, held results -------------------------------------------------------------------------------

#[test]
fn a_count_is_exact_up_to_the_cap_and_capped_above_it_never_a_guess() {
    let fx = setup();
    let j = ok(&fx.user, r#"{"sort":[{"field":"qty","desc":true}],"page_size":10}"#);
    assert_eq!(j.get("count").unwrap().num("value"), Some(40));
    assert_eq!(j.get("count").unwrap().str("kind"), Some("exact"));
    assert_eq!(j.str("mode"), Some("snapshot"));
    assert_eq!(j.num("offset"), Some(0));
    assert_eq!(ids(&j).len(), 10);
    assert!(j.get("held").unwrap().str("id").is_some(), "the sorted list is held: {}", j.to_text());
    // a lower cap of the request: above it the count says "capped" and is no number
    let j = ok(&fx.user, r#"{"sort":[{"field":"qty"}],"page_size":10,"cap":25}"#);
    let c = j.get("count").unwrap();
    assert_eq!((c.str("kind"), c.get("value").cloned(), c.num("cap")), (Some("capped"), Some(Json::Null), Some(25)), "{}", j.to_text());
    assert_eq!(j.str("mode"), Some("keyset"));
    assert!(j.get("held").unwrap().str("id").is_none(), "an over-cap list is not held");
    assert_eq!(j.get("offset"), Some(&Json::Null));
    assert!(j.str("next").is_some() && j.get("prev") == Some(&Json::Null));
    // offset access is refused in keyset mode
    let r = q(&fx.user, r#"{"sort":[{"field":"qty"}],"page_size":10,"cap":25,"offset":10}"#);
    refused(&r, 422, "table.offset_unavailable");
    // the cap is a setting an administrator changes, and a request may only lower it
    let r = q(&fx.user, r#"{"cap":100001}"#);
    refused(&r, 400, "request.invalid");
    let r = fx.admin.send("GET", "/api/v1/system/settings", &[], None);
    assert_eq!((r.json().num("table_count_cap"), r.json().num("table_min_count")), (Some(100_000), Some(5)), "the delivered defaults: {}", r.text());
    assert_eq!(fx.admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"table_count_cap":100}"#)).status, 200);
    let j = ok(&fx.user, r#"{"page_size":5}"#);
    assert_eq!(j.get("count").unwrap().num("cap"), Some(100), "{}", j.to_text());
    refused(&q(&fx.user, r#"{"cap":101}"#), 400, "request.invalid");
    refused(&fx.admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"table_count_cap":5}"#)), 422, "settings.invalid");
    refused(&fx.dev.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"table_count_cap":500}"#)), 403, "permission.denied");
}

#[test]
fn a_held_result_gives_offset_access_and_belongs_to_its_session() {
    let fx = setup();
    let first = ok(&fx.user, r#"{"sort":[{"field":"name"},{"field":"qty","desc":true}],"page_size":10}"#);
    let held = first.get("held").unwrap().str("id").unwrap().to_string();
    assert!(first.get("held").unwrap().str("expires_at").unwrap_or("").ends_with('Z'), "a held result expires at an RFC 3339 time: {}", first.to_text());
    // the old `limit` of a request is refused, naming page_size
    let r = q(&fx.user, r#"{"limit":10}"#);
    refused(&r, 400, "request.invalid");
    assert!(r.text().contains("page_size"), "{}", r.text());
    let all = all_ids(&fx.user, r#"[{"field":"name"},{"field":"qty","desc":true}]"#);
    assert_eq!(all.len(), 40);
    assert_eq!(ids(&first), all[..10].to_vec());
    // offset access through the query and through the held route
    let j = ok(&fx.user, &format!(r#"{{"sort":[{{"field":"name"}},{{"field":"qty","desc":true}}],"page_size":10,"held":"{}","offset":30}}"#, held));
    assert_eq!(ids(&j), all[30..40].to_vec());
    assert_eq!(j.num("offset"), Some(30));
    assert_eq!(j.get("count").unwrap().num("value"), Some(40));
    let r = fx.user.get(&format!("{}/held/{}?cursor={}&page_size=5", table("items"), held, cursor_of(20)));
    // the old members are refused, not ignored
    refused(&fx.user.get(&format!("{}/held/{}?offset=20&limit=5", table("items"), held)), 400, "request.invalid");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(ids(&r.json()), all[20..25].to_vec());
    // another person's, or another source's, held id is gone
    refused(&fx.dev2.get(&format!("{}/held/{}", table("items"), held)), 404, "table.held_gone");
    refused(&fx.dev2.post(&table("items"), &format!(r#"{{"held":"{}"}}"#, held)), 404, "table.held_gone");
    refused(&q(&fx.user, &format!(r#"{{"sort":[{{"field":"name"}}],"held":"{}"}}"#, held)), 404, "table.held_gone");
    // released: gone for everyone
    assert_eq!(fx.user.delete(&format!("{}/held/{}", table("items"), held), &[]).status, 204);
    refused(&fx.user.get(&format!("{}/held/{}", table("items"), held)), 404, "table.held_gone");
}

#[test]
fn a_table_that_does_not_fit_the_servers_held_cells_pages_by_keyset_and_drops_nobody_elses() {
    // self-configuration 2b names rows 124-127, 129: one cell for each id of a held table, against the SERVER's `query_held_cells`, shared with
    // the held query results; a table past it is not held (nothing is refused, nobody else's list is let go), and `table.held_total` is gone
    let fx = setup();
    assert_eq!(fx.admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"query_held_cells": 1000}"#)).status, 200);
    let usage = || fx.admin.get("/api/v1/system/usage").json().get("held").cloned().unwrap();
    assert_eq!(usage().num("cap"), Some(1000));
    // the user's table of 40 ids is held: 40 cells
    let first = ok(&fx.user, r#"{"sort":[{"field":"name"}],"page_size":10}"#);
    let held = first.get("held").unwrap().str("id").unwrap().to_string();
    let u = usage();
    assert_eq!((u.num("cells"), u.num("tables"), u.num("results")), (Some(40), Some(1), Some(0)), "{}", u.to_text());
    // held query results fill what is left: 40 rows of two columns (the ID too) are 80 cells each; the twelfth (1000 cells in all) fits, and one
    // more is busy
    // (two owners, six each: one owner holds at most 6 held query results since DF-28)
    let mut results = 0;
    loop {
        let who = if results % 2 == 0 { &fx.dev } else { &fx.dev2 };
        let r = who.post(&format!("{}/query", DB), r#"{"sentence":"LIST ITEMS NAME","page_size":10}"#);
        if r.status == 503 {
            assert_eq!(r.code(), "server.busy", "{}", r.text());
            assert!(r.header("retry-after").is_some() && r.text().contains("held") && r.text().contains("narrow the query"), "{}", r.text());
            break;
        }
        assert_eq!(r.status, 200, "{}", r.text());
        results += 1;
        assert!(results <= 12, "the cap is never passed");
    }
    assert_eq!(results, 12, "1000 cells less the 40 of the table, 80 for each result");
    let u = usage();
    assert_eq!((u.num("cells"), u.num("results"), u.num("tables"), u.num("refused")), (Some(1000), Some(12), Some(1), Some(1)), "{}", u.to_text());
    // another person's table does not fit: it is not held (held is null), it pages by keyset with its exact count, and no one's list was dropped
    let j = ok(&fx.dev2, r#"{"sort":[{"field":"name"}],"page_size":10}"#);
    assert_eq!(j.str("mode"), Some("keyset"), "{}", j.to_text());
    assert_eq!(j.get("held"), Some(&Json::Null));
    assert_eq!((j.get("count").unwrap().str("kind"), j.get("count").unwrap().num("value")), (Some("exact"), Some(40)));
    assert_eq!(ids(&j).len(), 10);
    let next = j.str("next").expect("a cursor").to_string();
    let more = ok(&fx.dev2, &format!(r#"{{"sort":[{{"field":"name"}}],"page_size":10,"cursor":"{}"}}"#, next));
    assert_eq!((more.str("mode"), ids(&more).len()), (Some("keyset"), 10));
    assert!(!ids(&more).iter().any(|i| ids(&j).contains(i)), "the next page follows the first");
    refused(&q(&fx.dev2, r#"{"sort":[{"field":"name"}],"page_size":10,"offset":10}"#), 422, "table.offset_unavailable");
    let again = ok(&fx.user, &format!(r#"{{"sort":[{{"field":"name"}}],"page_size":10,"held":"{}","offset":30}}"#, held));
    assert_eq!((again.str("mode"), again.num("offset")), (Some("snapshot"), Some(30)), "the user's held list is still there");
    let u = usage();
    assert_eq!((u.num("tables"), u.num("table_fallbacks"), u.num("cells")), (Some(1), Some(2), Some(1000)), "{}", u.to_text());
    // releasing the user's list gives its cells back: the next table is held again
    assert_eq!(fx.user.delete(&format!("{}/held/{}", table("items"), held), &[]).status, 204);
    assert_eq!(usage().num("cells"), Some(960));
    let j = ok(&fx.dev2, r#"{"sort":[{"field":"name"}],"page_size":10}"#);
    assert!(j.get("held").unwrap().str("id").is_some(), "{}", j.to_text());
    // `table.held_total` is not a limit any more
    let lim = fx.admin.get("/api/v1/system/limits").text();
    assert!(!lim.contains("table.held_total") && lim.contains("table.held_per_session"), "the registry");
}

#[test]
fn an_expired_held_result_is_re_anchored_on_the_focused_row() {
    let fx = setup();
    let sort = r#"[{"field":"name"},{"field":"qty","desc":true}]"#;
    let first = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10}}"#, sort));
    let held = first.get("held").unwrap().str("id").unwrap().to_string();
    let all = all_ids(&fx.user, sort);
    let anchor = all[23].clone();
    assert_eq!(fx.user.delete(&format!("{}/held/{}", table("items"), held), &[]).status, 204);
    // without an anchor: told plainly; with the focused row's id: a new held result, landing on it
    refused(&q(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"held":"{}"}}"#, sort, held)), 404, "table.held_gone");
    let j = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"held":"{}","anchor":"{}"}}"#, sort, held, anchor));
    assert_eq!(j.get("reanchored").unwrap().str("id"), Some(anchor.as_str()));
    assert_eq!(j.get("reanchored").unwrap().num("offset"), Some(23));
    assert_eq!(ids(&j)[0], anchor);
    assert_eq!(j.num("offset"), Some(23));
    let new_held = j.get("held").unwrap().str("id").unwrap().to_string();
    assert_ne!(new_held, held);
    // over the cap the list is not held: the anchor still lands (a keyset page that starts on it)
    let j = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"cap":25,"held":"{}","anchor":"{}"}}"#, sort, held, anchor));
    assert_eq!(ids(&j)[0], anchor, "{}", j.to_text());
    assert_eq!(ids(&j), all[23..33].to_vec());
}

#[test]
fn a_session_holds_a_few_results_and_the_oldest_makes_room() {
    let fx = setup();
    let mut helds = Vec::new();
    for i in 0..7 {
        let j = ok(&fx.user, &format!(r#"{{"q":"a{}","page_size":5}}"#, i));
        helds.push(j.get("held").unwrap().str("id").unwrap().to_string());
    }
    let alive: Vec<bool> = helds.iter().map(|h| fx.user.get(&format!("{}/held/{}", table("items"), h)).status == 200).collect();
    assert_eq!(alive.iter().filter(|a| **a).count(), 6, "the session's quota is six: {:?}", alive);
    assert!(!alive[0], "the oldest was let go");
}

// ---- the cursor ---------------------------------------------------------------------------------------------------

/// Pages through a source by cursor, `limit` at a time, from the start; every id in order.
fn walk(c: &Client, sort: &str, limit: usize, extra: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..100 {
        let body = match &cursor {
            None => format!(r#"{{"sort":{},"page_size":{},"cap":10{}}}"#, sort, limit, extra),
            Some(cur) => format!(r#"{{"sort":{},"page_size":{},"cap":10,"cursor":"{}"{}}}"#, sort, limit, cur, extra),
        };
        let j = ok(c, &body);
        assert_eq!(j.str("mode"), Some("keyset"), "{}", j.to_text());
        out.extend(ids(&j));
        match j.str("next") {
            Some(n) => cursor = Some(n.to_string()),
            None => return out,
        }
    }
    panic!("the cursor never ended");
}

#[test]
fn a_cursor_pages_through_ties_and_empties_exactly_as_the_snapshot_orders_them() {
    let fx = setup();
    for sort in [
        r#"[{"field":"qty"}]"#,
        r#"[{"field":"qty","desc":true}]"#,
        r#"[{"field":"name"},{"field":"qty","desc":true}]"#,
        r#"[{"field":"qty","desc":true},{"field":"name"}]"#,
        r#"[{"field":"due"}]"#,
    ] {
        let want = all_ids(&fx.user, sort);
        assert_eq!(want.len(), 40);
        for limit in [7, 13] {
            let got = walk(&fx.user, sort, limit, "");
            assert_eq!(got, want, "sort {} limit {}", sort, limit);
        }
    }
    // no sort at all: the id order
    let want = all_ids(&fx.user, "[]");
    assert_eq!(walk(&fx.user, "[]", 9, ""), want);
}

#[test]
fn a_cursor_goes_back_too() {
    let fx = setup();
    let sort = r#"[{"field":"qty","desc":true},{"field":"name"}]"#;
    let want = all_ids(&fx.user, sort);
    // forward to the middle, then back by the `prev` cursor
    let j = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"cap":10}}"#, sort));
    let j = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"cap":10,"cursor":"{}"}}"#, sort, j.str("next").unwrap()));
    assert_eq!(ids(&j), want[10..20].to_vec());
    let prev = j.str("prev").expect("a page after the first has a way back").to_string();
    let back = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":10,"cap":10,"cursor":"{}","direction":"prev"}}"#, sort, prev));
    assert_eq!(ids(&back), want[0..10].to_vec(), "{}", back.to_text());
    assert!(back.get("prev") == Some(&Json::Null), "nothing before the first page");
    assert!(back.str("next").is_some());
}

#[test]
fn a_cursor_that_was_changed_or_is_another_persons_or_another_lists_is_refused() {
    let fx = setup();
    let sort = r#"[{"field":"qty"}]"#;
    let j = ok(&fx.user, &format!(r#"{{"sort":{},"page_size":5,"cap":10}}"#, sort));
    let cur = j.str("next").unwrap().to_string();
    let with = |c: &Client, s: &str, cur: &str| q(c, &format!(r#"{{"sort":{},"page_size":5,"cap":10,"cursor":"{}"}}"#, s, cur));
    assert_eq!(with(&fx.user, sort, &cur).status, 200);
    // one character changed, in the body and in the MAC
    let mut flipped = cur.clone().into_bytes();
    flipped[4] = if flipped[4] == b'a' { b'b' } else { b'a' };
    refused(&with(&fx.user, sort, &String::from_utf8(flipped).unwrap()), 400, "table.cursor_invalid");
    let (body, mac) = cur.split_once('.').unwrap();
    let mut m = mac.to_string().into_bytes();
    m[0] = if m[0] == b'0' { b'1' } else { b'0' };
    refused(&with(&fx.user, sort, &format!("{}.{}", body, String::from_utf8(m).unwrap())), 400, "table.cursor_invalid");
    for junk in ["", "x", "zz.zz", "..", "00.00"] {
        refused(&with(&fx.user, sort, junk), 400, "table.cursor_invalid");
    }
    // another person's cursor, even over the same source
    refused(&with(&fx.dev2, sort, &cur), 400, "table.cursor_invalid");
    // the same person's cursor over another sort, another filter or another form
    refused(&with(&fx.user, r#"[{"field":"name"}]"#, &cur), 400, "table.cursor_invalid");
    refused(&q(&fx.user, &format!(r#"{{"sort":{},"page_size":5,"cap":10,"cursor":"{}","q":"zz"}}"#, sort, cur)), 400, "table.cursor_invalid");
    refused(&fx.user.post(&table("mine"), &format!(r#"{{"sort":{},"page_size":5,"cap":10,"cursor":"{}"}}"#, sort, cur)), 400, "table.cursor_invalid");
}

// ---- seek and fetch by ids -------------------------------------------------------------------------------------------

#[test]
fn seek_by_value_lands_on_the_first_row_at_or_after_it_in_both_modes() {
    let fx = setup();
    let all = ok(&fx.user, r#"{"sort":[{"field":"name"}],"page_size":500}"#);
    let first_c = (0..40).find(|&i| field_of(&all, i, "name") >= "c".to_string()).unwrap();
    // snapshot mode: the offset is the count of rows before, and the page starts there
    let j = ok(&fx.user, r#"{"sort":[{"field":"name"}],"page_size":5,"seek":{"value":"c"}}"#);
    assert_eq!(j.num("offset"), Some(first_c as u64), "{}", j.to_text());
    assert_eq!(field_of(&j, 0, "name"), "charlie");
    assert_eq!(ids(&j), ids(&all)[first_c..first_c + 5].to_vec());
    // keyset mode: the page starts at the first row at or after the value
    let j = ok(&fx.user, r#"{"sort":[{"field":"name"}],"page_size":5,"cap":10,"seek":{"value":"c"}}"#);
    assert_eq!(ids(&j), ids(&all)[first_c..first_c + 5].to_vec(), "{}", j.to_text());
    assert!(j.str("prev").is_some(), "there is a way back from a seek");
    // descending: at or after "c" going down is the b's ("charlie" is above "c" and already behind), then the a's
    let dsc = ok(&fx.user, r#"{"sort":[{"field":"name","desc":true}],"page_size":500}"#);
    let j = ok(&fx.user, r#"{"sort":[{"field":"name","desc":true}],"page_size":4,"cap":10,"seek":{"value":"c"}}"#);
    let at = ids(&dsc).iter().position(|i| *i == ids(&j)[0]).unwrap();
    assert_eq!(field_of(&j, 0, "name"), "bravo");
    assert_eq!(ids(&j), ids(&dsc)[at..at + 4].to_vec());
    // a seek needs a sort; a seek of a value the type refuses is the engine's refusal
    assert_eq!(q(&fx.user, r#"{"seek":{"value":"c"}}"#).status, 400);
    assert_eq!(q(&fx.user, r#"{"sort":[{"field":"qty"}],"seek":{"value":"not a number"}}"#).status, 400);
}

#[test]
fn fetch_by_ids_reloads_rows_inside_the_scope_and_names_the_missing() {
    let fx = setup();
    let r = fx.user.post(&table("mine"), r#"{"ids":["I01","I02","I03","I99"]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    // I02 belongs to dev1: outside user1's scope, so it is "missing" like an id that is not there
    assert_eq!(ids(&j), vec!["I01", "I03"]);
    let missing: Vec<String> = j.arr("missing").unwrap().iter().map(|x| if let Json::Str(s) = x { s.clone() } else { String::new() }).collect();
    assert_eq!(missing, vec!["I02", "I99"]);
    assert_eq!(q(&fx.user, r#"{"ids":[]}"#).status, 400);
}

// ---- filters ---------------------------------------------------------------------------------------------------------------------

#[test]
fn filters_per_type_select_what_they_say() {
    let fx = setup();
    let count = |body: &str| -> u64 { ok(&fx.user, body).get("count").unwrap().num("value").unwrap() };
    let items: Vec<(String, String)> = (1..=40).map(|i| (NAMES[i % 4].to_string(), if i % 7 == 0 { String::new() } else { (i % 5).to_string() })).collect();
    let n = |f: &dyn Fn(&(String, String)) -> bool| items.iter().filter(|x| f(x)).count() as u64;
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"equals","value":"alpha"}]}"#), n(&|x| x.0 == "alpha"));
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"contains","value":"ar"}]}"#), n(&|x| x.0.contains("ar")));
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"starts_with","value":"b"}]}"#), n(&|x| x.0.starts_with('b')));
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"in","values":["alpha","bravo"]}]}"#), n(&|x| x.0 == "alpha" || x.0 == "bravo"));
    assert_eq!(count(r#"{"filters":[{"field":"qty","op":"range","from":"2","to":"3"}]}"#), n(&|x| matches!(x.1.as_str(), "2" | "3")));
    assert_eq!(count(r#"{"filters":[{"field":"qty","op":"range","from":"3"}]}"#), n(&|x| matches!(x.1.as_str(), "3" | "4")));
    assert_eq!(count(r#"{"filters":[{"field":"qty","op":"range","to":"1"}]}"#), n(&|x| matches!(x.1.as_str(), "0" | "1")));
    assert_eq!(count(r#"{"filters":[{"field":"qty","op":"empty"}]}"#), n(&|x| x.1.is_empty()));
    assert_eq!(count(r#"{"filters":[{"field":"qty","op":"not_empty"}]}"#), n(&|x| !x.1.is_empty()));
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"equals","value":"alpha"},{"field":"qty","op":"empty"}]}"#), n(&|x| x.0 == "alpha" && x.1.is_empty()));
    // the % and _ of a contains are characters, never wildcards
    assert_eq!(count(r#"{"filters":[{"field":"name","op":"contains","value":"%"}]}"#), 0);
    // an operator the type has no use for is refused in words
    refused(&q(&fx.user, r#"{"filters":[{"field":"qty","op":"contains","value":"1"}]}"#), 422, "table.op_not_allowed");
    refused(&q(&fx.user, r#"{"filters":[{"field":"paid","op":"range","from":"0"}]}"#), 422, "table.op_not_allowed");
    assert_eq!(q(&fx.user, r#"{"filters":[{"field":"name","op":"like","value":"a"}]}"#).status, 400);
    assert_eq!(q(&fx.user, r#"{"filters":[{"field":"qty","op":"range"}]}"#).status, 400);
    assert_eq!(q(&fx.user, r#"{"filters":[{"field":"qty","op":"equals","value":"many"}]}"#).status, 400);
}

#[test]
fn a_hidden_masked_encrypted_or_unknown_field_is_never_sorted_filtered_listed_or_totalled() {
    let fx = setup();
    for c in [&fx.user, &fx.dev] {
        // OWNER is hidden on the form, whatever the file holds
        for body in [
            r#"{"sort":[{"field":"owner"}]}"#,
            r#"{"filters":[{"field":"owner","op":"equals","value":"user1"}]}"#,
            r#"{"totals":[{"field":"owner","fn":"min"}]}"#,
            r#"{"sort":[{"field":"owner"}],"break":"owner"}"#,
            r#"{"sort":[{"field":"nonesuch"}]}"#,
            r#"{"filters":[{"field":"internal","op":"empty"}]}"#,
        ] {
            refused(&q(c, body), 400, "form.field_not_on_form");
        }
        // SECRET is encrypted: nobody sorts or filters by it
        for body in [r#"{"sort":[{"field":"secret"}]}"#, r#"{"filters":[{"field":"secret","op":"equals","value":"s3cret"}]}"#, r#"{"filters":[{"field":"secret","op":"starts_with","value":"s"}]}"#] {
            let r = q(c, body);
            assert!(matches!((r.status, r.code().as_str()), (400, "form.field_not_on_form") | (422, "table.field_encrypted")), "{} -> {}", body, r.text());
        }
        let r = c.post(&format!("{}/distinct", table("items")), r#"{"field":"owner"}"#);
        refused(&r, 400, "form.field_not_on_form");
        let r = c.post(&format!("{}/distinct", table("items")), r#"{"field":"secret"}"#);
        assert!(matches!(r.status, 400 | 422), "{}", r.text());
        // a multivalued column has no order and no list of values
        refused(&q(c, r#"{"sort":[{"field":"tags"}]}"#), 422, "table.not_sortable");
        refused(&c.post(&format!("{}/distinct", table("items")), r#"{"field":"tags"}"#), 422, "table.not_sortable");
    }
    // the same refusals when a view is saved
    let r = fx.user.put(&format!("{}/views/v1", table("items")), &[], r#"{"title":"x","sort":[{"field":"owner"}]}"#);
    refused(&r, 400, "form.field_not_on_form");
    // the engine never saw the hidden field, so nothing was held for the refused query
    let j = ok(&fx.user, r#"{"page_size":1}"#);
    assert!(j.arr("items").unwrap()[0].get("fields").unwrap().get("owner").is_none());
}

// ---- distinct values ---------------------------------------------------------------------------------------------------------------

#[test]
fn distinct_values_are_capped_and_stay_inside_the_row_scope() {
    let fx = setup();
    let r = fx.user.post(&format!("{}/distinct", table("items")), r#"{"field":"name"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let vals: Vec<(String, u64)> = j.arr("items").unwrap().iter().map(|v| (v.str("value").unwrap().to_string(), v.num("count").unwrap())).collect();
    assert_eq!(vals, vec![("alpha".to_string(), 10), ("bravo".to_string(), 10), ("charlie".to_string(), 10), ("delta".to_string(), 10)]);
    assert_eq!(j.boolean("capped"), Some(false));
    // capped: two of four, and it says so
    let j = fx.user.post(&format!("{}/distinct", table("items")), r#"{"field":"name","page_size":2}"#).json();
    assert_eq!((j.arr("items").unwrap().len(), j.boolean("capped")), (2, Some(true)));
    // the other filters narrow what is offered
    let j = fx.user.post(&format!("{}/distinct", table("items")), r#"{"field":"name","filters":[{"field":"qty","op":"empty"}]}"#).json();
    let total: u64 = j.arr("items").unwrap().iter().map(|v| v.num("count").unwrap()).sum();
    assert_eq!(total, 5);
    // scope: user1's own form offers only the names of user1's rows (the odd ones: alpha / bravo)
    let j = fx.user.post(&format!("{}/distinct", table("mine")), r#"{"field":"name"}"#).json();
    let names: Vec<&str> = j.arr("items").unwrap().iter().map(|v| v.str("value").unwrap()).collect();
    assert_eq!(names, vec!["alpha", "bravo"], "{}", j.to_text());
    let total: u64 = j.arr("items").unwrap().iter().map(|v| v.num("count").unwrap()).sum();
    assert_eq!(total, 20);
    // a column that is empty for some rows lists the empty value too
    let j = fx.user.post(&format!("{}/distinct", table("items")), r#"{"field":"qty"}"#).json();
    assert!(j.arr("items").unwrap().iter().any(|v| v.get("value") == Some(&Json::Null) && v.num("count") == Some(5)), "{}", j.to_text());
}

// ---- totals and breaks -----------------------------------------------------------------------------------------------------------------

#[test]
fn totals_and_break_rows_come_from_the_engine_and_are_withheld_below_the_minimum_count() {
    let fx = setup();
    let qty_sum: u64 = (1..=40u64).filter(|i| i % 7 != 0).map(|i| i % 5).sum();
    let j = ok(&fx.user, r#"{"page_size":1,"totals":[{"fn":"count"},{"field":"qty","fn":"sum"},{"field":"qty","fn":"max"}]}"#);
    let t = j.get("totals").unwrap();
    assert_eq!((t.num("count"), t.boolean("withheld")), (Some(40), Some(false)), "{}", t.to_text());
    let vals = t.arr("values").unwrap();
    assert_eq!(vals[0].num("value"), Some(40));
    assert_eq!(vals[1].str("value").map(|v| v.trim_end_matches(".00").to_string()), Some(qty_sum.to_string()), "{}", t.to_text());
    assert_eq!(vals[2].str("value"), Some("4"), "{}", t.to_text());
    // the minimum count (5 as delivered): a total over fewer rows is withheld from a user, not from a developer
    let narrow = r#"{"page_size":1,"filters":[{"field":"name","op":"equals","value":"alpha"},{"field":"qty","op":"equals","value":"1"},{"field":"due","op":"range","to":"2026-02-05"}],"totals":[{"field":"qty","fn":"sum"}]}"#;
    let t = ok(&fx.user, narrow).get("totals").unwrap().clone();
    assert_eq!(t.boolean("withheld"), Some(true), "{}", t.to_text());
    assert_eq!(t.get("count"), Some(&Json::Null));
    assert_eq!(t.arr("values").unwrap()[0].get("value"), Some(&Json::Null));
    let t = ok(&fx.dev, narrow).get("totals").unwrap().clone();
    assert_eq!(t.boolean("withheld"), Some(false), "a developer sees small totals: {}", t.to_text());
    // the setting moves the line
    assert_eq!(fx.admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"table_min_count":1}"#)).status, 200);
    let t = ok(&fx.user, narrow).get("totals").unwrap().clone();
    assert_eq!(t.boolean("withheld"), Some(false), "{}", t.to_text());
    // sum of text and totals of a multivalued column are refused
    refused(&q(&fx.user, r#"{"totals":[{"field":"name","fn":"sum"}]}"#), 422, "table.op_not_allowed");
    refused(&q(&fx.user, r#"{"totals":[{"field":"tags","fn":"max"}]}"#), 422, "table.not_sortable");
    assert_eq!(q(&fx.user, r#"{"totals":[{"field":"qty","fn":"median"}]}"#).status, 400);
}

#[test]
fn break_rows_carry_ordinals_and_a_withheld_group_hides_the_ordinals_after_it() {
    let fx = setup();
    let j = ok(&fx.user, r#"{"page_size":1,"sort":[{"field":"name"}],"break":"name","totals":[{"fn":"count"},{"field":"qty","fn":"sum"}]}"#);
    let groups = j.arr("breaks").unwrap();
    let keys: Vec<&str> = groups.iter().map(|g| g.str("key").unwrap()).collect();
    assert_eq!(keys, vec!["alpha", "bravo", "charlie", "delta"], "{}", j.get("breaks").unwrap().to_text());
    assert_eq!(groups.iter().map(|g| g.num("ordinal").unwrap()).collect::<Vec<_>>(), vec![0, 10, 20, 30]);
    assert!(groups.iter().all(|g| g.num("count") == Some(10)));
    // descending: the groups come in the sort's order
    let j = ok(&fx.user, r#"{"page_size":1,"sort":[{"field":"name","desc":true}],"break":"name"}"#);
    let keys: Vec<&str> = j.arr("breaks").unwrap().iter().map(|g| g.str("key").unwrap()).collect();
    assert_eq!(keys, vec!["delta", "charlie", "bravo", "alpha"]);
    // a break needs the same first sort key
    refused(&q(&fx.user, r#"{"sort":[{"field":"qty"}],"break":"name"}"#), 422, "table.break_needs_sort");
    refused(&q(&fx.user, r#"{"break":"name"}"#), 422, "table.break_needs_sort");
    // groups under the minimum are withheld from a user: here the qty groups of one name (0..4, a few rows each)
    let body = r#"{"page_size":1,"sort":[{"field":"qty"}],"break":"qty","filters":[{"field":"name","op":"equals","value":"alpha"}]}"#;
    let g = ok(&fx.user, body);
    let groups = g.arr("breaks").unwrap();
    let small = groups.iter().position(|x| x.boolean("withheld") == Some(true)).expect("a small group");
    assert!(groups[small].get("count") == Some(&Json::Null));
    assert!(groups[small + 1..].iter().all(|x| x.get("ordinal") == Some(&Json::Null)), "no ordinal after a withheld group: {}", g.get("breaks").unwrap().to_text());
    assert!(groups[..small].iter().all(|x| x.get("ordinal") != Some(&Json::Null)));
    let g = ok(&fx.dev, body);
    assert!(g.arr("breaks").unwrap().iter().all(|x| x.boolean("withheld") == Some(false) && x.get("ordinal") != Some(&Json::Null)));
}

// ---- layout and saved views ------------------------------------------------------------------------------------------------------------------

#[test]
fn the_layout_is_the_persons_own_and_checked_against_the_form() {
    let fx = setup();
    let url = format!("{}/layout", table("items"));
    assert_eq!(fx.user.get(&url).json().get("layout"), Some(&Json::Null));
    let r = fx.user.put(&url, &[], r#"{"columns":["qty","name"],"widths":{"name":220},"frozen":1}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = fx.user.get(&url).json();
    let l = j.get("layout").unwrap();
    assert_eq!(l.arr("columns").unwrap().len(), 2);
    assert_eq!(l.get("widths").unwrap().num("name"), Some(220));
    assert_eq!(l.num("frozen"), Some(1));
    // not another person's
    assert_eq!(fx.dev2.get(&url).json().get("layout"), Some(&Json::Null));
    // and not another form's
    assert_eq!(fx.user.get(&format!("{}/layout", table("mine"))).json().get("layout"), Some(&Json::Null));
    // refusals: a hidden or unknown column, a width out of range, a column twice, too many frozen
    for body in [r#"{"columns":["owner"]}"#, r#"{"columns":["nonesuch"]}"#, r#"{"widths":{"name":5}}"#, r#"{"widths":{"name":"wide"}}"#, r#"{"columns":["name","name"]}"#, r#"{"frozen":9}"#, r#"{"widths":{"owner":100}}"#] {
        refused(&fx.user.put(&url, &[], body), 422, "table.layout_invalid");
    }
    assert_eq!(fx.user.delete(&url, &[]).status, 204);
    assert_eq!(fx.user.get(&url).json().get("layout"), Some(&Json::Null));
}

#[test]
fn saved_views_are_per_person_and_per_app_by_a_developer() {
    let fx = setup();
    let base = format!("{}/views", table("items"));
    let mine = r#"{"title":"Big ones","sort":[{"field":"qty","desc":true}],"filters":[{"field":"qty","op":"range","from":"3"}],"columns":["name","qty"]}"#;
    let r = fx.user.put(&format!("{}/big", base), &[], mine);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("scope"), Some("person"));
    // a user does not save for the app; a developer does
    refused(&fx.user.put(&format!("{}/shared", base), &[], r#"{"title":"Shared","scope":"app"}"#), 403, "permission.denied");
    let r = fx.dev.put(&format!("{}/open", base), &[], r#"{"title":"Open ones","scope":"app","filters":[{"field":"name","op":"equals","value":"alpha"}]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let names = |c: &Client| -> Vec<(String, String)> { c.get(&base).json().arr("items").unwrap().iter().map(|v| (v.str("scope").unwrap().to_string(), v.str("name").unwrap().to_string())).collect() };
    assert_eq!(names(&fx.user), vec![("app".to_string(), "open".to_string()), ("person".to_string(), "big".to_string())]);
    assert_eq!(names(&fx.dev2), vec![("app".to_string(), "open".to_string())], "another person sees the app's views and none of the user's own");
    assert_eq!(fx.user.get(&base).json().boolean("can_save_for_app"), Some(false));
    assert_eq!(fx.dev.get(&base).json().boolean("can_save_for_app"), Some(true));
    // the stored view comes back whole, and it is a source a query accepts
    let v = fx.user.get(&base).json().arr("items").unwrap().iter().find(|v| v.str("name") == Some("big")).unwrap().clone();
    assert_eq!(v.str("title"), Some("Big ones"));
    let body = format!(r#"{{"sort":{},"filters":{},"page_size":3}}"#, v.get("sort").unwrap().to_text(), v.get("filters").unwrap().to_text());
    assert_eq!(ok(&fx.user, &body).get("count").unwrap().str("kind"), Some("exact"));
    // names, titles and a view of the person's own to remove
    assert_eq!(fx.user.put(&format!("{}/Bad Name", base), &[], mine).status, 400);
    assert_eq!(fx.user.put(&format!("{}/x", base), &[], r#"{"title":""}"#).status, 400);
    assert_eq!(fx.user.delete(&format!("{}/big", base), &[]).status, 204);
    refused(&fx.user.delete(&format!("{}/big", base), &[]), 404, "table.view_not_found");
    refused(&fx.user.delete(&format!("{}/open?scope=app", base), &[]), 403, "permission.denied");
    assert_eq!(fx.dev.delete(&format!("{}/open?scope=app", base), &[]).status, 204);
    assert!(names(&fx.user).is_empty());
}

#[test]
fn an_app_the_caller_may_not_see_has_no_table() {
    let fx = setup();
    let nobody = {
        let mut c = fx.env.client();
        c.sign_in_fully("nobody");
        c
    };
    for (m, p, b) in [("POST", table("items"), "{}"), ("GET", format!("{}/layout", table("items")), ""), ("GET", format!("{}/views", table("items")), "")] {
        let r = nobody.send(m, &p, &[], if b.is_empty() { None } else { Some(b) });
        assert!(r.status == 404 || r.status == 403, "{} {} -> {} {}", m, p, r.status, r.text());
    }
    // a form that is not on the app's menu is not there
    refused(&fx.user.post(&table("nonesuch"), "{}"), 404, "form.not_found");
    let _ = &fx.dev;
}

// ---- the limits of the table, at the boundary (the limits registry: `limits::TABLE_*`) -------------------------------------

#[test]
fn the_table_limits_at_and_past_the_boundary() {
    let fx = setup();
    let not_the_limit = |r: &Resp, words: &str| assert!(r.status == 200 || !r.text().contains(words), "refused for something other than the limit: {}", r.text());
    // rows of a page
    let page = |n: usize| q(&fx.user, &format!(r#"{{"page_size":{}}}"#, n));
    assert_eq!(page(limits::TABLE_PAGE_MAX).status, 200);
    let r = page(limits::TABLE_PAGE_MAX + 1);
    refused(&r, 400, "request.invalid");
    assert!(r.text().contains("from 1 to 1000"), "{}", r.text());
    // ids of one fetch (none of them exists: they come back as missing)
    let ids_of = |n: usize| {
        let list: Vec<String> = (0..n).map(|i| format!("\"X{}\"", i)).collect();
        q(&fx.user, &format!(r#"{{"ids":[{}]}}"#, list.join(",")))
    };
    let r = ids_of(limits::TABLE_IDS_PER_FETCH);
    assert_eq!(r.status, 200, "{}", &r.text()[..r.text().len().min(300)]);
    assert_eq!(r.json().arr("missing").unwrap().len(), limits::TABLE_IDS_PER_FETCH);
    refused(&ids_of(limits::TABLE_IDS_PER_FETCH + 1), 400, "request.invalid");
    // sort keys
    let sort = |n: usize| {
        let keys = ["name", "qty", "due", "paid", "owner"];
        let list: Vec<String> = keys.iter().take(n).map(|k| format!(r#"{{"field":"{}"}}"#, k)).collect();
        q(&fx.user, &format!(r#"{{"sort":[{}],"page_size":5}}"#, list.join(",")))
    };
    not_the_limit(&sort(limits::TABLE_SORT_KEYS), "sort keys");
    let r = sort(limits::TABLE_SORT_KEYS + 1);
    refused(&r, 400, "request.invalid");
    assert!(r.text().contains("at most 4 keys"), "{}", r.text());
    // filters
    let filters = |n: usize| {
        let list: Vec<String> = (0..n).map(|_| r#"{"field":"name","op":"equals","value":"alpha"}"#.to_string()).collect();
        q(&fx.user, &format!(r#"{{"filters":[{}],"page_size":5}}"#, list.join(",")))
    };
    assert_eq!(filters(limits::TABLE_FILTERS).status, 200);
    let r = filters(limits::TABLE_FILTERS + 1);
    refused(&r, 400, "request.invalid");
    assert!(r.text().contains("at most 24 filters"), "{}", r.text());
    // the values of an in-filter
    let values = |n: usize| {
        let list: Vec<String> = (0..n).map(|i| format!("\"v{}\"", i)).collect();
        q(&fx.user, &format!(r#"{{"filters":[{{"field":"name","op":"in","values":[{}]}}],"page_size":5}}"#, list.join(",")))
    };
    assert_eq!(values(limits::TABLE_IN_VALUES).status, 200);
    let r = values(limits::TABLE_IN_VALUES + 1);
    refused(&r, 400, "request.invalid");
    assert!(r.text().contains("1 to 200 values"), "{}", r.text());

    // saved views: the fiftieth is saved, the fifty-first is not; a view may be replaced when the person is at the limit
    let base = format!("{}/views", table("items"));
    let put = |n: &str, body: &str| fx.user.put(&format!("{}/{}", base, n), &[], body);
    for i in 0..limits::TABLE_VIEWS {
        let r = put(&format!("v{}", i), r#"{"title":"t"}"#);
        assert_eq!(r.status, 200, "view {}: {}", i, r.text());
    }
    let r = put("one-more", r#"{"title":"t"}"#);
    refused(&r, 422, "table.view_invalid");
    assert!(r.text().contains("at most 50 saved views"), "{}", r.text());
    assert_eq!(put("v0", r#"{"title":"again"}"#).status, 200, "an existing view is replaced at the limit");
    // the size of one view: the text that is stored, measured from the answer (which adds the name and the scope in front)
    let sized = |n: usize| put("v0", &format!(r#"{{"title":"t","q":"{}"}}"#, "a".repeat(n)));
    let r0 = sized(1);
    assert_eq!(r0.status, 200, "{}", r0.text());
    let added = r#""name":"v0","scope":"person","#.len();
    let stored = r0.text().len() - added;
    let at = limits::TABLE_VIEW_BYTES - (stored - 1);
    let r = sized(at);
    assert_eq!(r.status, 200, "a view of exactly the limit is saved: {}", &r.text()[..r.text().len().min(200)]);
    assert_eq!(r.text().len() - added, limits::TABLE_VIEW_BYTES);
    let r = sized(at + 1);
    refused(&r, 422, "table.view_invalid");
    assert!(r.text().contains("too large"), "{}", r.text());
}
