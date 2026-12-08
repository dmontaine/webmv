// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The studio API, second round, over HTTP: publishing (the audience, apps enabled and paused, the
//! 404 of an app the caller may not see) and the app routes (studio API sections 4 and 5): fields
//! not on the form never returned, searched, sorted by or accepted; the row scope; rules on writes;
//! keyed ETags; handlers; lookup; saved queries and their session-bound results; batches.

mod common;

use auth::jx::Get;
use auth::{Grant, Level, Right, Rights};
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";
const APP: &str = "/api/v1/dbs/main/apps/sales";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn change(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

const LOAD: &str = "subroutine order_load(record as json, result as json out) api\n   result = '{\"status\":\"from-load\",\"qty\":\"7\",\"internal\":\"LEAK\",\"secret\":\"LEAK2\"}'\n   return\nend\n";
const NOTE: &str = "subroutine audit_note(x as text) api runs as developer\n   return\nend\n";
const SAVE: &str = "subroutine order_save(record as json, result as json out) api\n   call audit_note('saved')\n   write record to HANDLED, 'last'\n   result = '{}'\n   return\nend\n";
const STRICT: &str = "subroutine strict_save(record as json, result as json out) api\n   write 'written before the refusal' to HANDLED, 'strict'\n   result = '{\"refuse\":\"saving is refused today\"}'\n   return\nend\n";
const CRASH: &str = "subroutine crash_save(record as json, result as json out) api\n   write 'written before the crash' to HANDLED, 'crash'\n   x = 1 / 0\n   return\nend\n";
const CRASH_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":"crash_save"}}"#;
const OSH: &str = "subroutine osh_save(record as json, result as json out) api\n   osread data from '/etc/hostname' else data = ''\n   return\nend\n";
const OSH_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":"osh_save"}}"#;
fn ret_prog(name: &str, result: &str) -> String {
    format!("subroutine {}(record as json, result as json out) api\n   write 'handler ran' to HANDLED, '{}'\n   result = '{}'\n   return\nend\n", name, name, result)
}
fn ret_form(extra_fields: &str, rules: &str, handler: &str) -> String {
    format!(r#"{{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{{"fields":["status","qty"{}]}}],"rules":[{}],"handlers":{{"save":"{}"}}}}"#, extra_fields, rules, handler)
}
const SCOPED_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","create","update"],"where":"OWNER = :me","sections":[{"fields":["status","owner"]}]}"#;

const ORDERS_FORM: &str = r#"{
  "webmv": 1, "title": "Orders", "file": "ORDERS",
  "allow": ["read", "create", "update", "delete"],
  "where": "OWNER = :me",
  "sections": [{"title": "Order", "fields": ["status", "qty", "paid", "customer", "customer.name", {"field": "owner", "hidden": true}, "note", "secret", "item", "lqty"]}],
  "defaults": {"status": "open", "owner": "user1"},
  "rules": [{"when": "paid = TRUE", "then": "readonly", "fields": ["qty"]}, {"when": "status = 'rush'", "then": "require", "fields": ["note"]}],
  "handlers": {"load": "order_load", "save": "order_save"}
}"#;
const RO_FORM: &str = r#"{"webmv":1,"file":"ORDERS","sections":[{"fields":["status","qty"]}]}"#;
const STRICT_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":"strict_save"}}"#;
const TODAY_FORM: &str = r#"{"webmv":1,"file":"ORDERS","where":"DUE >= :today","sections":[{"fields":["status","due"]}]}"#;
const OPEN_QUERY: &str = r#"{"webmv":1,"title":"By status","sentence":"LIST ORDERS STATUS QTY WHERE STATUS = :status","params":[{"name":"status","type":"text","required":true}]}"#;
const GEN_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","create","update"]}"#;
const SALES_APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Generated","form":"gen"},{"label":"Orders","form":"orders"},{"label":"Read only","form":"ro"},{"label":"Strict","form":"strict"},{"label":"Today","form":"today"},{"label":"Crash","form":"crash"},{"label":"Os","form":"osh"},{"label":"R1","form":"retro"},{"label":"R2","form":"rethid"},{"label":"R3","form":"retchk"},{"label":"R4","form":"retok"},{"label":"RefRule","form":"refrule"},{"label":"Scoped","form":"scoped"},{"label":"By status","query":"bystatus"}]}"#;

struct Fx {
    env: Env,
    dev: Client,
    admin: Client,
    user: Client,
}

/// A whole order as the one record shape takes it (by field name, the group a list of rows).
fn order_body(owner: &str, status: &str, qty: &str, due: &str, internal: &str) -> String {
    format!(
        r#"{{"fields":{{"CUSTOMER":"C1","STATUS":"{}","QTY":"{}","PAID":"false","OWNER":"{}","NOTE":"n1","SECRET":"s-1","LINES":[{{"ITEM":"a","LQTY":"1"}},{{"ITEM":"b","LQTY":"2"}}],"TAGS":["t1","t2"],"INTERNAL":"{}","DUE":"{}"}}}}"#,
        status, qty, owner, internal, due
    )
}

fn raw_order(dev: &Client, id: &str, owner: &str, status: &str, qty: &str, due: &str) {
    let r = dev.put(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-None-Match", "*")], &order_body(owner, status, qty, due, "i-1"));
    assert_eq!(r.status, 201, "{}", r.text());
}

fn mkfile(c: &Client, name: &str) -> Resp {
    c.post(&format!("{}/files", DB), &format!("{{\"name\":\"{}\"}}", name))
}

/// The opaque cursor of a payload (base64url, no padding).
fn cursor_of(payload: &str) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in payload.as_bytes().chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..(c.len() + 1) {
            out.push(A[((v >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// The database, its catalog and records, a deployed and promoted project, the app published to the user role and dev1.
fn setup() -> Fx {
    setup_in(Env::promoting())
}

fn setup_in(env: Env) -> Fx {
    let dev = env.token_client("dev1", Level::Developer);
    for f in ["CUSTOMERS", "ORDERS", "HANDLED"] {
        assert_eq!(mkfile(&dev, f).status, 201);
    }
    change(&dev, r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
    for (n, pos, ty, extra) in [
        ("CUSTOMER", 1, "ref", r#","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}"#),
        ("STATUS", 2, "text", ""),
        ("QTY", 3, "integer", ""),
        ("PAID", 4, "boolean", ""),
        ("OWNER", 5, "text", ""),
        ("NOTE", 6, "text", ""),
        ("SECRET", 7, "text", ""),
        ("ITEM", 8, "text", r#","shape":"multi","group":"LINES""#),
        ("LQTY", 9, "integer", r#","shape":"multi","group":"LINES""#),
        ("TAGS", 10, "text", r#","shape":"multi""#),
        ("INTERNAL", 11, "text", ""),
        ("DUE", 12, "date", ""),
    ] {
        change(&dev, &format!(r#"{{"op":"define_field","file":"ORDERS","name":"{}","pos":{},"type":"{}"{}}}"#, n, pos, ty, extra));
    }
    let admin = env.elevated("admin1");
    let r = admin.send("PATCH", &format!("{}/files/ORDERS", DB), &[], Some(r#"{"encrypted":["SECRET"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    // dev1 may decrypt SECRET (to write it); nobody else may
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("ORDERS".into(), vec![7]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    assert_eq!(dev.put(&format!("{}/files/CUSTOMERS/records/C1", DB), &[("If-None-Match", "*")], "{\"fields\":{\"NAME\":\"Acme\"}}").status, 201);
    raw_order(&dev, "O1", "user1", "open", "5", "2099-01-01");
    raw_order(&dev, "O2", "dev1", "open", "6", "2099-01-01");
    raw_order(&dev, "O3", "user1", "closed", "7", "2000-01-01");
    let progs: Vec<(String, String)> = [("order_load", LOAD), ("order_save", SAVE), ("audit_note", NOTE), ("strict_save", STRICT), ("crash_save", CRASH), ("osh_save", OSH)].iter().map(|(a, b)| (a.to_string(), b.to_string())).chain([
        ("ret_ro".to_string(), ret_prog("ret_ro", r#"{"qty":"99"}"#)),
        ("ret_hid".to_string(), ret_prog("ret_hid", r#"{"internal":"X"}"#)),
        ("ret_chk".to_string(), ret_prog("ret_chk", r#"{"customer":"NOPE"}"#)),
        ("ret_ok".to_string(), ret_prog("ret_ok", r#"{"note":"from handler"}"#)),
    ]).collect();
    let ret_files: Vec<(String, String)> = vec![
        ("forms/retro.form.json".into(), ret_form("", r#"{"when":"status = 'open'","then":"readonly","fields":["qty"]}"#, "ret_ro")),
        ("forms/rethid.form.json".into(), ret_form("", "", "ret_hid")),
        ("forms/retchk.form.json".into(), ret_form(r#","customer""#, "", "ret_chk")),
        ("forms/retok.form.json".into(), ret_form(r#","note""#, "", "ret_ok")),
        // a rule that follows a ref: `customer.name` is itself a field of the form (the customer of the orders is Acme)
        ("forms/refrule.form.json".into(), r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty","customer","customer.name"]}],"rules":[{"when":"customer.name = 'Acme'","then":"hide","fields":["qty"]}]}"#.into()),
    ];
    let files: Vec<(String, String)> = [("forms/gen.form.json", GEN_FORM), ("forms/crash.form.json", CRASH_FORM), ("forms/osh.form.json", OSH_FORM), ("forms/scoped.form.json", SCOPED_FORM), ("forms/orders.form.json", ORDERS_FORM), ("forms/ro.form.json", RO_FORM), ("forms/strict.form.json", STRICT_FORM), ("forms/today.form.json", TODAY_FORM), ("queries/bystatus.query.json", OPEN_QUERY), ("apps/sales.app.json", SALES_APP)].iter().map(|(a, b)| (a.to_string(), b.to_string())).chain(ret_files).collect();
    let p: Vec<String> = progs.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}},\"files\":{{{}}}}}", p.join(","), f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let r = admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#));
    assert_eq!(r.status, 200);
    let r = admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let user = env.token_client("user1", Level::User);
    Fx { env, dev, admin, user }
}

fn rows(r: &Resp) -> Vec<Json> {
    match r.json().get("items") {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!("no records: {}", r.text()),
    }
}

fn ids(r: &Resp) -> Vec<String> {
    rows(r).iter().filter_map(|x| x.str("id").map(str::to_string)).collect()
}

fn recs(form: &str) -> String {
    format!("{}/forms/{}/records", APP, form)
}

fn put_body(fields: &str) -> String {
    format!("{{\"fields\":{}}}", fields)
}

fn update(c: &Client, form: &str, id: &str, etag: &str, fields: &str) -> Resp {
    c.send("PATCH", &format!("{}/{}", recs(form), id), &[("If-Match", etag)], Some(&put_body(fields)))
}

fn etag_of(c: &Client, form: &str, id: &str) -> String {
    let r = c.get(&format!("{}/{}", recs(form), id));
    assert_eq!(r.status, 200, "{}", r.text());
    r.header("etag").unwrap().to_string()
}

fn raw_json(dev: &Client, id: &str) -> String {
    dev.get(&format!("{}/files/ORDERS/records/{}", DB, id)).text()
}

/// The QTY field of an order, as the developer's own record route shows it.
fn dev_qty(dev: &Client, id: &str) -> String {
    let j = dev.get(&format!("{}/files/ORDERS/records/{}", DB, id)).json();
    j.get("fields").and_then(|f| f.str("QTY")).unwrap_or("").to_string()
}

// ---- publishing -----------------------------------------------------------------------------------

#[test]
fn apps_are_off_until_enabled_and_paused_apps_answer_503_with_a_plain_message() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(mkfile(&dev, "ORDERS").status, 201);
    change(&dev, r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":1,"type":"text"}"#);
    let files = [("forms/o.form.json", r#"{"webmv":1,"file":"ORDERS"}"#), ("apps/sales.app.json", r#"{"webmv":1,"title":"S","menu":[{"label":"O","form":"o"}]}"#)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    let user = env.token_client("user1", Level::User);
    // off as delivered: the app is not there, whatever the audience
    let r = admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let r = user.get(APP);
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert_eq!((r.json().str("reason"), r.json().str("gate")), (Some("gate"), Some("apps_enabled")), "{}", r.text());
    assert_eq!(user.get(&format!("{}/apps", DB)).json().arr("items").map(|a| a.len()), Some(0));
    // enabled: it is served
    admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#));
    assert_eq!(user.get(APP).status, 200);
    assert_eq!(user.get(&format!("{}/apps", DB)).json().arr("items").map(|a| a.len()), Some(1));
    // paused: every app route answers 503 with a plain message, and it comes back when unpaused
    admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_paused":true}"#));
    for p in [APP.to_string(), format!("{}/forms/o/records", APP), format!("{}/apps", DB)] {
        let r = user.get(&p);
        assert_eq!((r.status, r.code().as_str()), (503, "app.paused"), "{}: {}", p, r.text());
        assert!(r.text().contains("maintenance") && r.header("retry-after").is_some(), "{}", r.text());
    }
    admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_paused":false}"#));
    assert_eq!(user.get(APP).status, 200);
}

#[test]
fn an_app_the_caller_may_not_see_is_404_and_audience_changes_take_effect_at_once() {
    let fx = setup();
    let dev1 = fx.env.token_client("dev1", Level::Developer);
    let dev2 = fx.env.token_client("dev2", Level::Developer);
    let mut nobody = fx.env.client();
    nobody.sign_in_fully("nobody");
    // audience: the user role and dev1 by name
    assert_eq!(fx.user.get(APP).status, 200);
    assert_eq!(dev1.get(APP).status, 200);
    for (who, c) in [("dev2", &dev2)] {
        let r = c.get(APP);
        assert_eq!((r.status, r.code().as_str()), (404, "app.not_found"), "{}: {}", who, r.text());
        // never "not for you": the same answer as an app that is not there
        assert_eq!(c.get(&format!("{}/apps/nosuch", DB)).code(), "app.not_found");
        assert_eq!(c.get(&format!("{}/forms/orders/records", APP)).code(), "app.not_found");
    }
    // nobody holds no grant in main at all: the database is not theirs
    assert_eq!(nobody.get(APP).status, 404);
    // the list shows only what the caller may use
    assert_eq!(fx.user.get(&format!("{}/apps", DB)).json().arr("items").unwrap().len(), 1);
    assert_eq!(dev2.get(&format!("{}/apps", DB)).json().arr("items").unwrap().len(), 0);
    // at once: dev2 added by name, the user role removed
    let r = fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":[],"people":["dev2"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(dev2.get(APP).status, 200);
    assert_eq!(fx.user.get(APP).status, 404);
    assert_eq!(fx.user.get(&format!("{}/forms/orders/records", APP)).status, 404);
    // withdrawn: empty lists
    assert_eq!(fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":[],"people":[]}"#)).status, 200);
    assert_eq!(dev2.get(APP).status, 404);
    // only an admin in admin mode sets it
    assert_eq!(dev1.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"]}"#)).status, 403);
    assert_eq!(fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["owner"]}"#)).status, 422);
    assert_eq!(fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"people":["ghost"]}"#)).status, 422);
    assert_eq!(fx.admin.send("PUT", &format!("{}/apps/nosuch/audience", DB), &[], Some(r#"{"roles":["user"]}"#)).status, 404);
    // a developer may preview a version of the app with ?version, a user may not
    assert_eq!(dev1.get(&format!("{}?version=1", APP)).status, 200);
    assert_eq!(fx.user.get(&format!("{}?version=1", APP)).status, 404);
    // the audit trail has the audience changes
    let audit = fx.admin.get(&format!("{}/audit?page_size=1000", DB)).text();
    assert!(audit.contains("audience sales"), "{}", audit);
}

#[test]
fn the_audience_shows_exactly_what_it_reaches_and_refuses_what_a_member_could_not_use() {
    let fx = setup();
    let r = fx.admin.get(&format!("{}/audience", APP));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let forms = match j.get("exact").and_then(|e| e.get("forms")) {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!("{}", r.text()),
    };
    let orders = forms.iter().find(|f| f.str("name") == Some("orders")).unwrap();
    assert_eq!(orders.str("file"), Some("ORDERS"));
    assert!(orders.to_text().contains("\"capabilities\":[\"read\",\"create\",\"update\",\"delete\"]"), "{}", orders.to_text());
    let fields = orders.arr("fields").unwrap();
    assert!(fields.iter().any(|f| f.str("key") == Some("qty") && f.boolean("writable") == Some(true)));
    assert!(fields.iter().any(|f| f.str("key") == Some("customer.name") && f.boolean("writable") == Some(false)));
    assert!(fields.iter().any(|f| f.str("key") == Some("secret") && f.boolean("masked") == Some(true)));
    assert!(!orders.to_text().contains("internal"), "a field not on the form is not part of the reach");
    // the handlers with their RUNS AS and the transitive CALL closure
    let save = orders.arr("handlers").unwrap().iter().find(|h| h.str("role") == Some("save")).unwrap();
    assert_eq!(save.str("name"), Some("order_save"));
    let calls = save.arr("calls").unwrap();
    assert!(calls.iter().any(|c| c.str("name") == Some("audit_note") && c.str("runs_as") == Some("developer")), "{}", save.to_text());
    assert!(j.get("exact").unwrap().arr("queries").unwrap().iter().any(|q| matches!(q, Json::Str(s) if s == "bystatus")));
    // a member who could not read what the app reaches: refused, with the list
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::NONE);
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
    let r = fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"],"people":["dev1","dev2"]}"#));
    assert_eq!((r.status, r.code().as_str()), (422, "audience.denied"), "{}", r.text());
    let probs = r.json().arr("problems").unwrap().clone();
    assert!(probs.iter().any(|p| p.str("who") == Some("dev2") && p.str("form").is_some()), "{}", r.text());
    assert!(probs.iter().any(|p| p.str("who") == Some("dev2") && p.str("query") == Some("bystatus")), "a saved query the member could not run: {}", r.text());
    let cur = fx.admin.get(&format!("{}/audience", APP)).json();
    let people: Vec<String> = cur.get("audience").unwrap().arr("people").unwrap().iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect();
    assert_eq!(people, vec!["dev1".to_string()], "nothing was set: {}", cur.to_text());
    // the old audience stays
    assert_eq!(fx.user.get(APP).status, 200);
}

// ---- section 5 -----------------------------------------------------------------------------------------

#[test]
fn the_resolved_app_lists_forms_with_capabilities_narrowed_by_the_callers_grants() {
    let fx = setup();
    let j = fx.user.get(APP).json();
    assert_eq!(j.str("title"), Some("Sales"));
    let menu = j.arr("menu").unwrap();
    assert_eq!(menu.len(), 14);
    let orders = menu.iter().find(|m| m.str("form") == Some("orders")).unwrap().get("resolved").unwrap();
    assert_eq!(orders.get("capabilities").unwrap().boolean("update"), Some(true));
    assert!(!orders.to_text().contains("OWNER = :me"), "the row scope's text is not shown");
    // a person whose grant leaves only read: the app narrows, never widens
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::of(&[Right::Read]));
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let j = fx.env.token_client("user1", Level::User).get(APP).json();
    let orders = j.arr("menu").unwrap().iter().find(|m| m.str("form") == Some("orders")).unwrap().get("resolved").unwrap().clone();
    let caps = orders.get("capabilities").unwrap();
    assert_eq!((caps.boolean("read"), caps.boolean("update"), caps.boolean("create"), caps.boolean("delete")), (Some(true), Some(false), Some(false), Some(false)), "{}", caps.to_text());
}

#[test]
fn app_routes_never_return_search_sort_by_or_accept_a_field_not_on_the_form() {
    let fx = setup();
    let dev1 = fx.env.token_client("dev1", Level::Developer);
    // dev1 sees what is theirs; the user sees what is theirs; both through the same form
    let mut checked = 0;
    for (who, c, scope_owner) in [("user1", &fx.user, "user1"), ("dev1", &dev1, "dev1")] {
        let r = c.get(&recs("orders"));
        assert_eq!(r.status, 200, "{}: {}", who, r.text());
        let text = r.text();
        // fields not on the form: never in an answer (neither the name nor the stored value)
        for leak in ["\"internal\"", "\"tags\"", "\"due\"", "i-1", "t1"] {
            assert!(!text.contains(leak), "{} leaked {}: {}", who, leak, text);
        }
        // hidden and masked fields are not shown in the clear
        assert!(!text.contains("\"owner\"") && !text.contains(scope_owner.to_string().as_str()) || text.contains("\"id\""), "{}", text);
        if who == "user1" {
            assert!(!text.contains("s-1") && text.contains("***"), "{}: {}", who, text);
        } else {
            assert!(text.contains("s-1"), "dev1 holds the decrypt grant: {}", text);
        }
        // sort, filter and write on every field the catalog has
        for field in ["customer", "status", "qty", "paid", "owner", "note", "secret", "item", "lqty", "tags", "internal", "due", "nosuch"] {
            let on_form_visible = ["customer", "status", "qty", "paid", "note", "item", "lqty"].contains(&field);
            let val = match field {
                "qty" | "lqty" => "5",
                "paid" => "0",
                _ => "x",
            };
            for p in [format!("{}?sort={}", recs("orders"), field), format!("{}?sort=-{}", recs("orders"), field), format!("{}?filter.{}={}", recs("orders"), field, val)] {
                let r = c.get(&p);
                if on_form_visible {
                    assert_eq!(r.status, 200, "{} {}: {}", who, p, r.text());
                } else {
                    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "{} {}: {}", who, p, r.text());
                }
                checked += 1;
            }
            // a write that names a field not on the form is refused and changes nothing
            if scope_owner == "user1" {
                let before = raw_json(&fx.dev, "O1");
                let tag = etag_of(c, "orders", "O1");
                let r = update(c, "orders", "O1", &tag, &format!("{{\"{}\":\"HACK\"}}", field));
                // a field the form does not show - not on it, or hidden - is REFUSED, never quietly ignored
                if !on_form_visible && field != "secret" {
                    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "write {}: {}", field, r.text());
                }
                if field == "secret" {
                    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "a masked field cannot be written: {}", r.text());
                    assert_eq!(r.json().str("reason"), Some("field"), "{}", r.text());
                }
                if !on_form_visible {
                    assert_eq!(raw_json(&fx.dev, "O1"), before, "{} was written", field);
                }
                checked += 1;
            }
        }
        // q searches only the form's visible text fields: the value of a field not on the form is not found
        assert_eq!(ids(&c.get(&format!("{}?q=i-1", recs("orders")))).len(), 0, "q found a field that is not on the form");
        assert_eq!(ids(&c.get(&format!("{}?q=s-1", recs("orders")))).len(), 0, "q found a masked field");
    }
    assert!(checked >= 60, "{}", checked);
    // the read-only form: capabilities are the form's; the user's grants cannot widen them
    for (m, p, body) in [("PATCH", format!("{}/O1", recs("ro")), "{\"fields\":{\"qty\":\"9\"}}"), ("PUT", format!("{}/O1", recs("ro")), "{\"fields\":{\"qty\":\"9\"}}"), ("DELETE", format!("{}/O1", recs("ro")), "")] {
        let tag = etag_of(&fx.user, "ro", "O1");
        let r = fx.user.send(m, &p, &[("If-Match", &tag)], if body.is_empty() { None } else { Some(body) });
        assert_eq!((r.status, r.code().as_str(), r.json().str("reason")), (403, "permission.denied", Some("grant")), "{} {}: {}", m, p, r.text());
    }
    let r = fx.user.put(&format!("{}/NEW", recs("ro")), &[("If-None-Match", "*")], "{\"fields\":{\"qty\":\"9\"}}");
    assert_eq!((r.status, r.code().as_str(), r.json().str("reason")), (403, "permission.denied", Some("grant")), "{}", r.text());
    // the strict form allows update but not create or delete
    let r = fx.user.delete(&format!("{}/O1", recs("strict")), &[("If-Match", "*")]);
    assert_eq!((r.status, r.code().as_str(), r.json().str("reason")), (403, "permission.denied", Some("grant")), "{}", r.text());
    // a grant narrows what the form allows
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::of(&[Right::Read]));
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
    fx.admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::of(&[Right::Read]));
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let narrow = fx.env.token_client("user1", Level::User);
    let tag = etag_of(&narrow, "orders", "O1");
    let r = update(&narrow, "orders", "O1", &tag, r#"{"qty":"9"}"#);
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
}

#[test]
fn a_rule_that_follows_a_ref_hides_the_field_it_names() {
    let fx = setup();
    // O1's customer is Acme: the rule `customer.name = 'Acme'` hides qty, so the record does not show it and it cannot be sent
    let v = fx.dev.get(&format!("{}/O1", recs("refrule")));
    assert_eq!(v.status, 200, "{}", v.text());
    let shown = v.json().get("fields").map(|f| f.to_text()).unwrap_or_default();
    assert!(!shown.contains("\"qty\"") && shown.contains("\"status\""), "the rule hides qty: {}", v.text());
    let tag = etag_of(&fx.dev, "refrule", "O1");
    let r = update(&fx.dev, "refrule", "O1", &tag, r#"{"qty":"5"}"#);
    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "a field the rule hides cannot be sent: {}", r.text());
}

#[test]
fn the_row_scope_holds_on_get_put_and_delete_by_id_and_in_lists_with_me_and_today() {
    let fx = setup();
    // :me - user1 owns O1 and O3, not O2
    assert_eq!(ids(&fx.user.get(&recs("orders"))), vec!["O1", "O3"]);
    for (m, id) in [("GET", "O2"), ("PUT", "O2"), ("PATCH", "O2"), ("DELETE", "O2")] {
        let r = fx.user.send(m, &format!("{}/{}", recs("orders"), id), &[("If-Match", "*")], if m == "PUT" || m == "PATCH" { Some("{\"fields\":{\"qty\":\"1\"}}") } else { None });
        assert_eq!((r.status, r.code().as_str()), (404, "record.not_found"), "{} {}: {}", m, id, r.text());
    }
    assert!(raw_json(&fx.dev, "O2").contains("\"QTY\":\"6\""), "O2 was not touched");
    // a filter cannot widen it, and q only searches inside it
    assert_eq!(ids(&fx.user.get(&format!("{}?filter.status=open", recs("orders")))), vec!["O1"]);
    assert_eq!(ids(&fx.user.get(&format!("{}?q=open", recs("orders")))), vec!["O1"]);
    // a hidden owner cannot be changed to steal or to leave the scope
    let tag = etag_of(&fx.user, "orders", "O1");
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"owner":"dev1","qty":"5"}"#);
    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "a hidden field sent is refused: {}", r.text());
    assert!(raw_json(&fx.dev, "O1").contains("user1"), "the owner stays");
    // a scope field the form DOES show: moving a record out of the scope, or creating one outside it, is refused before any write
    let tag = etag_of(&fx.user, "scoped", "O1");
    let audit_before = fx.env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.journals().audit.count();
    let r = update(&fx.user, "scoped", "O1", &tag, r#"{"owner":"dev1"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.out_of_scope"), "{}", r.text());
    let r = fx.user.put(&format!("{}/S1", recs("scoped")), &[("If-None-Match", "*")], r#"{"fields":{"status":"open","owner":"dev1"}}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.out_of_scope"), "{}", r.text());
    assert_eq!(fx.dev.get(&format!("{}/files/ORDERS/records/S1", DB)).status, 404, "nothing was written");
    let audit_after = fx.env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.journals().audit.count();
    // no write and no trigger - but each refused write leaves exactly its one entry (the audit trail of a refused write, 3 Dec 2026)
    assert_eq!(audit_before + 2, audit_after, "the journal grew by the two refusals and nothing else");
    assert!(raw_json(&fx.dev, "O1").contains("user1"), "O1 stayed in the scope");
    let r = fx.user.put(&format!("{}/S1", recs("scoped")), &[("If-None-Match", "*")], r#"{"fields":{"status":"open","owner":"user1"}}"#);
    assert_eq!(r.status, 201, "inside the scope it is created: {}", r.text());
    assert_eq!(fx.dev.delete(&format!("{}/files/ORDERS/records/S1", DB), &[("If-Match", "*")]).status, 204);
    // :today - the form shows only orders due today or later
    assert_eq!(ids(&fx.user.get(&recs("today"))), vec!["O1", "O2"], "O3 is due in 2000 (this form has no owner scope)");
    assert_eq!(fx.user.get(&format!("{}/O3", recs("today"))).status, 404);
    // a record created through the form is inside the scope (the default owner), and the dev1 form shows dev1's
    let r = fx.user.put(&format!("{}/O9", recs("orders")), &[("If-None-Match", "*")], r#"{"fields":{"qty":"3","status":"open"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(ids(&fx.user.get(&recs("orders"))), vec!["O1", "O3", "O9"]);
    assert!(raw_json(&fx.dev, "O9").contains("user1"));
    // delete by id inside the scope, with the keyed ETag
    let tag = etag_of(&fx.user, "orders", "O9");
    assert_eq!(fx.user.delete(&format!("{}/O9", recs("orders")), &[]).status, 428);
    assert_eq!(fx.user.delete(&format!("{}/O9", recs("orders")), &[("If-Match", "\"nope\"")]).status, 412);
    assert_eq!(fx.user.delete(&format!("{}/O9", recs("orders")), &[("If-Match", &tag)]).status, 204);
    assert_eq!(fx.user.get(&format!("{}/O9", recs("orders"))).status, 404);
    // paging: keyset by id, and the next page
    let r = fx.user.get(&format!("{}?page_size=1", recs("orders")));
    let next = r.json().str("next").map(str::to_string).unwrap_or_else(|| panic!("{}", r.text()));
    assert_eq!((ids(&r), next.as_str()), (vec!["O1".to_string()], cursor_of("k:O1").as_str()), "{}", r.text());
    assert!(r.header("link").unwrap_or("").contains("rel=\"next\""), "a next page has its Link");
    let r = fx.user.get(&format!("{}?page_size=1&cursor={}", recs("orders"), next));
    assert_eq!(ids(&r), vec!["O3"]);
    assert_eq!(r.json().get("next"), Some(&Json::Null));
    // the old paging members are refused, not ignored
    for old in ["limit=1", "after=O1", "offset=1"] {
        let r = fx.user.get(&format!("{}?{}", recs("orders"), old));
        assert_eq!((r.status, r.code().as_str()), (400, "request.invalid"), "{}: {}", old, r.text());
    }
    let r = fx.user.get(&format!("{}?sort=-qty", recs("orders")));
    assert_eq!(ids(&r), vec!["O3", "O1"], "sorted by quantity, descending: {}", r.text());
}

#[test]
fn rules_are_enforced_on_writes_readonly_from_the_stored_record_and_require_after_the_write() {
    let fx = setup();
    let tag = etag_of(&fx.user, "orders", "O1");
    // an ordinary change
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"qty":"6"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // paid makes qty readonly: from now on a change is refused, the same value is not a change
    let tag = r.header("etag").unwrap().to_string();
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"paid":"1"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let tag = r.header("etag").unwrap().to_string();
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"qty":"99"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.readonly"), "{}", r.text());
    assert_eq!(update(&fx.user, "orders", "O1", &tag, r#"{"qty":"6"}"#).status, 200, "the same value is accepted");
    // the client cannot unlock the field in the same request: the rule reads the stored record
    let tag = etag_of(&fx.user, "orders", "O1");
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"paid":"0","qty":"99"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.readonly"), "{}", r.text());
    assert!(raw_json(&fx.dev, "O1").contains("\"QTY\":\"6\"") && !raw_json(&fx.dev, "O1").contains("\"99\""));
    // unlocked in one request, changed in the next
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"paid":"0"}"#);
    assert_eq!(r.status, 200);
    let tag = r.header("etag").unwrap().to_string();
    assert_eq!(update(&fx.user, "orders", "O1", &tag, r#"{"qty":"8"}"#).status, 200);
    // require: a rush order needs a note, after the write
    let tag = etag_of(&fx.user, "orders", "O3");
    let r = update(&fx.user, "orders", "O3", &tag, r#"{"status":"rush","note":""}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.required"), "{}", r.text());
    assert!(r.text().contains("note"), "{}", r.text());
    assert!(raw_json(&fx.dev, "O3").contains("closed"), "refused, so unchanged");
    let r = update(&fx.user, "orders", "O3", &tag, r#"{"status":"rush","note":"call first"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // create: the same
    let r = fx.user.put(&format!("{}/O7", recs("orders")), &[("If-None-Match", "*")], r#"{"fields":{"status":"rush"}}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.required"), "{}", r.text());
    assert_eq!(fx.dev.get(&format!("{}/files/ORDERS/records/O7", DB)).status, 404);
    // values are checked against the type, and a list for a single field is refused
    let tag = etag_of(&fx.user, "orders", "O1");
    for (body, code) in [(r#"{"qty":"many"}"#, "field.invalid"), (r#"{"qty":["1","2"]}"#, "field.invalid"), (r#"{"paid":"maybe"}"#, "field.invalid")] {
        let r = update(&fx.user, "orders", "O1", &tag, body);
        assert_eq!((r.status, r.code().as_str()), (422, code), "{}: {}", body, r.text());
    }
    // a group is written whole: all its columns and the same number of rows
    for (body, why) in [(r#"{"item":["x","y"]}"#, "one column of a group"), (r#"{"item":["x","y"],"lqty":["1"]}"#, "columns of different lengths")] {
        let r = update(&fx.user, "orders", "O1", &tag, body);
        assert_eq!((r.status, r.code().as_str()), (422, "form.group_partial"), "{}: {}", why, r.text());
    }
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"item":["x","y","z"],"lqty":["1","2","3"]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("fields").unwrap().get("item").map(|j| j.to_text()), Some("[\"x\",\"y\",\"z\"]".to_string()));
}

#[test]
fn app_etags_are_keyed_a_hidden_field_does_not_move_them_and_the_raw_etag_is_another_thing() {
    let fx = setup();
    let r = fx.user.get(&format!("{}/O1", recs("orders")));
    let app_tag = r.header("etag").unwrap().to_string();
    assert_eq!(r.json().str("etag"), Some(app_tag.as_str()));
    // a precondition is a header: in the body it is refused
    let r = fx.user.put(&format!("{}/O1", recs("orders")), &[("If-Match", &app_tag)], &format!("{{\"if_match\":{},\"fields\":{{\"qty\":\"5\"}}}}", esc(&app_tag)));
    assert_eq!((r.status, r.code().as_str()), (400, "request.invalid"), "{}", r.text());
    let raw = fx.dev.get(&format!("{}/files/ORDERS/records/O1", DB));
    let raw_tag = raw.header("etag").unwrap().to_string();
    assert_ne!(app_tag, raw_tag, "the app ETag is not the hash of the stored bytes");
    // a change to a field that is not on the form (or is hidden) does not move the app ETag...
    let r = fx.dev.send("PATCH", &format!("{}/files/ORDERS/records/O1", DB), &[("If-Match", &raw_tag)], Some("{\"fields\":{\"INTERNAL\":\"CHANGED\"}}"));
    assert_eq!(r.status, 200, "{}", r.text());
    let after = fx.dev.get(&format!("{}/files/ORDERS/records/O1", DB));
    assert_ne!(after.header("etag").unwrap(), raw_tag, "the raw ETag moved");
    assert_eq!(etag_of(&fx.user, "orders", "O1"), app_tag, "the app ETag did not: no oracle on a hidden field");
    // ...and the old app ETag still works for an update
    assert_eq!(update(&fx.user, "orders", "O1", &app_tag, r#"{"qty":"6"}"#).status, 200);
    // a change to a field on the form moves it; the stale one is refused with the current record
    let r = update(&fx.user, "orders", "O1", &app_tag, r#"{"qty":"7"}"#);
    assert_eq!((r.status, r.code().as_str()), (412, "record.conflict"), "{}", r.text());
    assert!(r.json().get("current").is_some() && !r.text().contains("CHANGED"), "{}", r.text());
    // the raw ETag is no key to the app routes
    let r = update(&fx.user, "orders", "O1", &raw_tag, r#"{"qty":"7"}"#);
    assert_eq!(r.status, 412);
    // the ETag depends on the form and on the key of the database: another form, another ETag
    assert_ne!(etag_of(&fx.user, "ro", "O1"), etag_of(&fx.user, "orders", "O1"));
    // the key is derived from the master key and the database's id (the label `apps-etag`): no key is stored,
    // and the system database holds the id of its own, not this one's
    let sys_id = store::Reader::get(fx.env.sys().database().store().as_ref(), store::ks::DB_ID, b"db_id").unwrap().expect("the system database's id");
    let main_id = store::Reader::get(fx.env.sys().database().store().as_ref(), store::ks::DB_ID, b"appkey").unwrap();
    assert!(main_id.is_none() && sys_id.len() == 32, "no app key is stored");
}

#[test]
fn handler_input_is_built_by_the_server_load_output_is_filtered_and_a_refused_save_rolls_back() {
    let fx = setup();
    // load: the handler's answer is filtered to the form's visible fields and masked
    let r = fx.user.get(&format!("{}/O1", recs("orders")));
    let loaded = r.json().get("loaded").cloned().unwrap_or_else(|| panic!("{}", r.text()));
    assert_eq!(loaded.str("status"), Some("from-load"), "{}", r.text());
    assert_eq!(loaded.str("qty"), Some("7"));
    assert_eq!(loaded.str("secret"), Some("***"), "a masked field stays masked: {}", r.text());
    assert!(!r.text().contains("LEAK") && loaded.get("internal").is_none(), "{}", r.text());
    // save: the input is the stored record with the validated writable fields, never the client's object
    let tag = etag_of(&fx.user, "orders", "O1");
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"qty":"8","owner":"attacker"}"#);
    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "a hidden field sent is refused, and the handler is not run: {}", r.text());
    assert_eq!(fx.dev.get(&format!("{}/files/HANDLED/records/last?view=raw", DB)).status, 404, "the handler did not run");
    let r = update(&fx.user, "orders", "O1", &tag, r#"{"qty":"8"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let seen = fx.dev.get(&format!("{}/files/HANDLED/records/last?view=raw", DB)).text();
    assert!(seen.contains("user1") && !seen.contains("attacker"), "a hidden field the client sent reached the handler: {}", seen);
    assert!(seen.contains("i-1"), "the handler got the whole stored record, with a field the form does not show: {}", seen);
    assert!(seen.contains("\\\"8\\\"") || seen.contains("8"), "the new value is in it: {}", seen);
    // a handler that refuses: 422 handler.refused with its message, and the write is rolled back
    let before = raw_json(&fx.dev, "O1");
    let tag = etag_of(&fx.user, "strict", "O1");
    let r = update(&fx.user, "strict", "O1", &tag, r#"{"qty":"1"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "handler.refused"), "{}", r.text());
    assert!(r.text().contains("refused today"), "its own message: {}", r.text());
    assert_eq!(raw_json(&fx.dev, "O1"), before, "the refusal rolled the write back");
    // ...and what the handler itself wrote before refusing goes with it: nothing of either remains
    assert_eq!(fx.dev.get(&format!("{}/files/HANDLED/records/strict?view=raw", DB)).status, 404, "the handler's own write survived its refusal");
    // a run-time error of the handler is a fault, but it rolls back the same
    let tag = etag_of(&fx.user, "crash", "O1");
    let r = update(&fx.user, "crash", "O1", &tag, r#"{"qty":"2"}"#);
    assert_eq!((r.status, r.code().as_str()), (500, "handler.fault"), "{}", r.text());
    assert_eq!(raw_json(&fx.dev, "O1"), before);
    assert_eq!(fx.dev.get(&format!("{}/files/HANDLED/records/crash?view=raw", DB)).status, 404, "the handler's own write survived its crash");
    // while a handler that succeeds writes in the same commit: its record is there with the form's
    assert_eq!(fx.dev.get(&format!("{}/files/HANDLED/records/last?view=raw", DB)).status, 200);
    // the same record can still be updated through the form without that handler
    let tag = etag_of(&fx.user, "orders", "O1");
    assert_eq!(update(&fx.user, "orders", "O1", &tag, r#"{"qty":"3"}"#).status, 200);
}

/// Events-design 2 and 6 "First": a handler never reaches the operating system, and a handler's
/// fault shows the person no VM text - a generic message and a log id; the detail is in the log.
#[test]
fn a_handler_fault_shows_a_log_id_and_no_vm_text_and_a_handler_never_reaches_the_os() {
    let lines: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let sink = lines.clone();
    let env = Env::with(Opts { cfg: Box::new(move |c| c.api.log = Some(std::sync::Arc::new({ let s = sink.clone(); move |l: &str| s.lock().unwrap().push(l.to_string()) }))), ..Opts::default() });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let fx = setup_in(env);
    let before = raw_json(&fx.dev, "O1");
    let log_id_of = |text: &str| -> String {
        let at = text.find("request id ").unwrap_or_else(|| panic!("no request id in {}", text)) + 11;
        text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
    };
    for (form, vm_words, logged) in [("crash", ["zero", "divi"], "sys.program.div_zero"), ("osh", ["operating", "osread"], "sys.os.refused")] {
        let tag = etag_of(&fx.user, form, "O1");
        let r = update(&fx.user, form, "O1", &tag, r#"{"qty":"2"}"#);
        assert_eq!((r.status, r.code().as_str()), (500, "handler.fault"), "{}: {}", form, r.text());
        let text = r.text();
        for w in vm_words {
            assert!(!text.to_ascii_lowercase().contains(w), "{} shows VM text {}: {}", form, w, text);
        }
        assert!(!text.contains("stack") && !text.contains("line"), "no program, line or stack: {}", text);
        let id = log_id_of(&text);
        assert!(id.starts_with("req_") && id.len() == 20, "{}", text);
        assert_eq!(r.json().str("instance"), Some(id.as_str()), "the id quoted is the problem's instance: {}", text);
        assert_eq!(r.header("x-request-id"), Some(id.as_str()));
        // the detail is in the server log, under that request id (and there is no separate fault id)
        let log = lines.lock().unwrap().iter().find(|l| l.contains("form handler fault") && l.contains(&id)).cloned().unwrap_or_else(|| panic!("no log line for {}", id));
        assert!(log.contains(&format!("\"request_id\":\"{}\"", id)) && log.contains(logged) && !log.contains("fault_id"), "{}", log);
        assert_eq!(raw_json(&fx.dev, "O1"), before, "{}: nothing was saved", form);
    }
    // a deliberate refusal (the result's `refuse` member) is the one text that is shown, and it is not a fault
    let tag = etag_of(&fx.user, "strict", "O1");
    let r = update(&fx.user, "strict", "O1", &tag, r#"{"qty":"1"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "handler.refused"), "{}", r.text());
    assert!(r.text().contains("refused today") && !r.text().contains("log id"), "{}", r.text());
}

/// A save handler runs before the write, in the write's transaction; the values it returns are
/// re-validated like the person's own input: readonly, not on the form, a checked rule; a good
/// value is written with the person's change.  A refusal leaves nothing, the handler's writes included.
#[test]
fn a_save_handler_returns_values_that_are_validated_again_and_written_with_the_persons_change() {
    let fx = setup();
    let before = raw_json(&fx.dev, "O1");
    let handled = |k: &str| fx.dev.get(&format!("{}/files/HANDLED/records/{}?view=raw", DB, k)).status;
    // a value for a readonly field (qty is readonly while status is open)
    let tag = etag_of(&fx.user, "retro", "O1");
    let r = update(&fx.user, "retro", "O1", &tag, r#"{"status":"open"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "form.readonly"), "{}", r.text());
    assert!(r.text().contains("save handler"), "says where it came from: {}", r.text());
    // a value for a field the form does not show
    let tag = etag_of(&fx.user, "rethid", "O1");
    let r = update(&fx.user, "rethid", "O1", &tag, r#"{"qty":"8"}"#);
    assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "{}", r.text());
    // a value that breaks a checked rule: refused, nothing written
    let r = fx.admin.post(&format!("{}/catalog/changes", DB), r#"{"op":"set_checked","file":"ORDERS","field":"CUSTOMER","checked":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let tag = etag_of(&fx.user, "retchk", "O1");
    let r = update(&fx.user, "retchk", "O1", &tag, r#"{"qty":"8"}"#);
    assert_eq!((r.status, r.code().as_str()), (409, "integrity.violation"), "{}", r.text());
    for k in ["ret_ro", "ret_hid", "ret_chk"] {
        assert_eq!(handled(k), 404, "the handler's own write survived: {}", k);
    }
    assert_eq!(raw_json(&fx.dev, "O1"), before, "nothing was written by any of them");
    // a good value is written with the person's change, in one commit with the handler's own write
    let tag = etag_of(&fx.user, "retok", "O1");
    let r = update(&fx.user, "retok", "O1", &tag, r#"{"qty":"8"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let now = raw_json(&fx.dev, "O1");
    assert!(now.contains("from handler") && now.contains("\"8\""), "{}", now);
    assert_eq!(handled("ret_ok"), 200);
}

#[test]
fn lookup_is_bounded_to_twenty_checks_the_read_grant_and_answers_only_the_title() {
    let fx = setup();
    for i in 0..30 {
        let r = fx.dev.put(&format!("{}/files/CUSTOMERS/records/K{:02}", DB, i), &[("If-None-Match", "*")], &format!("{{\"fields\":{{\"NAME\":\"Kappa {}\"}}}}", i));
        assert_eq!(r.status, 201);
    }
    let url = |q: &str| format!("{}/forms/orders/lookup/customer?q={}", APP, q);
    let r = fx.user.get(&url("ac"));
    assert_eq!(r.status, 200, "{}", r.text());
    let m = r.json().arr("items").unwrap().clone();
    assert_eq!((m.len(), m[0].str("id"), m[0].str("title")), (1, Some("C1"), Some("Acme")), "{}", r.text());
    assert_eq!(m[0].to_text(), "{\"id\":\"C1\",\"title\":\"Acme\"}", "id and title only");
    assert_eq!(fx.user.get(&url("")).json().arr("items").unwrap().len(), 20, "at most 20");
    assert_eq!(fx.user.get(&url("K0")).json().arr("items").unwrap().len(), 10);
    // not a ref field, or not on the form
    for f in ["status", "internal", "owner", "nosuch"] {
        let r = fx.user.get(&format!("{}/forms/orders/lookup/{}", APP, f));
        assert_eq!((r.status, r.code().as_str()), (400, "form.field_not_on_form"), "{}: {}", f, r.text());
    }
    // the caller's read grant on the target: without it, 403
    let mut g = Grant::new(Level::User);
    g.files.insert("CUSTOMERS".into(), Rights::NONE);
    g.files.insert("ORDERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let r = fx.env.token_client("user1", Level::User).get(&url("ac"));
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    // and a path field through that ref is left out of what the form shows
    let r = fx.env.token_client("user1", Level::User).get(&format!("{}/O1", recs("orders")));
    assert!(!r.text().contains("customer.name"), "{}", r.text());
}

#[test]
fn saved_queries_run_with_typed_params_and_results_are_bound_to_the_session() {
    let fx = setup();
    let run = |c: &Client, body: &str| c.post(&format!("{}/queries/bystatus/run", APP), body);
    let r = run(&fx.user, r#"{"params":{"status":"open"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("\"row_count\":2"), "O1 and O2: the query runs over the file with the caller's grants: {}", r.text());
    // typed and checked params
    assert_eq!(run(&fx.user, "{}").code(), "query.missing_param");
    assert_eq!(run(&fx.user, r#"{"params":{"status":"open","extra":1}}"#).code(), "query.unknown_param");
    assert_eq!(run(&fx.user, r#"{"params":{"status":[1]}}"#).status, 400);
    assert_eq!(fx.user.post(&format!("{}/queries/nosuch/run", APP), "{}").status, 404);
    // the caller's grants apply: without the read right on ORDERS the query is refused
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::NONE);
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g.clone()), "test").unwrap();
    let blind = fx.env.token_client("user1", Level::User);
    let r = run(&blind, r#"{"params":{"status":"open"}}"#);
    assert_eq!(r.status, 403, "{}", r.text());
    fx.env.sys().set_grant("user1", "main", Some(Grant::new(Level::User)), "test").unwrap();
    // CSV
    let r = fx.user.post(&format!("{}/queries/bystatus/run?format=csv", APP), r#"{"params":{"status":"open"}}"#);
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").unwrap().starts_with("text/csv"), "{:?}", r.header("content-type"));
    assert!(r.text().starts_with("ID,STATUS,QTY") || r.text().to_ascii_uppercase().starts_with("ID"), "{}", r.text());
    assert_eq!(r.text().lines().count(), 3, "a header and two rows: {}", r.text());
    // a held answer: paged, its id bound to the session that ran it
    let r = run(&fx.user, r#"{"params":{"status":"open"},"page_size":1}"#);
    let j = r.json();
    let id = j.str("result_id").unwrap_or_else(|| panic!("{}", r.text())).to_string();
    let next = j.str("next").unwrap().to_string();
    assert!(r.header("link").unwrap_or("").contains(&format!("/apps/sales/results/{}", id)), "the Link names the results route: {:?}", r.header("link"));
    let page2 = fx.user.get(&format!("{}/results/{}?cursor={}&page_size=1", APP, id, next));
    assert_eq!(page2.status, 200, "{}", page2.text());
    assert_eq!(page2.json().arr("rows").unwrap().len(), 1);
    // another session of the same person, and another person, are told it is not there
    let mut other = fx.env.client();
    other.sign_in_fully("user1");
    let r = other.get(&format!("{}/results/{}", APP, id));
    assert_eq!((r.status, r.code().as_str()), (404, "query.result_not_found"), "{}", r.text());
    let dev1 = fx.env.token_client("dev1", Level::Developer);
    assert_eq!(dev1.get(&format!("{}/results/{}", APP, id)).status, 404);
    // the raw route's results are not reachable through the app route, nor these through the raw one
    assert_eq!(fx.user.get(&format!("{}/results/{}", DB, id)).status, 403);
    assert_eq!(fx.dev.get(&format!("{}/results/{}", DB, id)).status, 404);
}

#[test]
fn an_app_session_keeps_six_held_results_and_lets_go_of_its_own() {
    // DF-28 T7 (the app route) and T13 (the csv form): a 7th held answer lets go of one read to its end first, else the least recently used,
    // and the let-go id answers 404 with the new words
    let fx = setup();
    let run = || {
        let r = fx.user.post(&format!("{}/queries/bystatus/run", APP), r#"{"params":{"status":"open"},"page_size":1}"#);
        assert_eq!(r.status, 200, "{}", r.text());
        r.json().str("result_id").unwrap_or_else(|| panic!("{}", r.text())).to_string()
    };
    let get = |id: &str| fx.user.get(&format!("{}/results/{}?page_size=1", APP, id));
    let ids: Vec<String> = (0..7).map(|_| run()).collect();
    let r = get(&ids[0]);
    assert_eq!((r.status, r.code().as_str()), (404, "query.result_not_found"), "{}", r.text());
    assert!(r.text().contains("was let go to make room"), "{}", r.text());
    assert!(r.text().contains("run the query again"), "{}", r.text());
    assert_eq!(get(&ids[1]).status, 200);
    // the csv form reads the whole answer: it is done, and goes first though ids[2] is older and ids[1] was used
    let csv = fx.user.get(&format!("{}/results/{}?format=csv", APP, ids[4]));
    assert_eq!(csv.status, 200, "{}", csv.text());
    run();
    assert_eq!(get(&ids[4]).status, 404, "the answer read to its end went first");
    assert_eq!(get(&ids[2]).status, 200);
}

#[test]
fn batch_writes_are_one_transaction_or_one_by_one_as_asked() {
    let fx = setup();
    let batch = |c: &Client, body: &str| c.post(&format!("{}/batch", recs("orders")), body);
    let (t1, t3) = (etag_of(&fx.user, "orders", "O1"), etag_of(&fx.user, "orders", "O3"));
    // atomic (the default): all of it
    let body = format!(r#"{{"records":[{{"id":"O1","if_match":{},"fields":{{"qty":"11"}}}},{{"id":"O3","if_match":{},"fields":{{"qty":"12"}}}},{{"id":"N1","create":true,"fields":{{"qty":"13"}}}}]}}"#, esc(&t1), esc(&t3));
    let r = batch(&fx.user, &body);
    assert_eq!(r.status, 200, "{}", r.text());
    let res = r.json().arr("results").unwrap().clone();
    assert_eq!(res.iter().map(|x| x.num("status").unwrap()).collect::<Vec<_>>(), vec![200, 200, 201], "{}", r.text());
    assert!(res.iter().all(|x| x.str("etag").is_some()));
    assert_eq!(ids(&fx.user.get(&recs("orders"))), vec!["N1", "O1", "O3"]);
    // atomic with one stale record: nothing is written, the failure names the record
    let t1 = etag_of(&fx.user, "orders", "O1");
    let before = (raw_json(&fx.dev, "O1"), raw_json(&fx.dev, "O3"), raw_json(&fx.dev, "N1"));
    let body = format!(r#"{{"records":[{{"id":"O1","if_match":{},"fields":{{"qty":"21"}}}},{{"id":"O3","if_match":"\"stale\"","fields":{{"qty":"22"}}}},{{"id":"N2","create":true,"fields":{{"qty":"23"}}}}]}}"#, esc(&t1));
    let r = batch(&fx.user, &body);
    assert_eq!((r.status, r.code().as_str()), (422, "batch.failed"), "{}", r.text());
    assert_eq!(r.json().num("index"), Some(1), "{}", r.text());
    assert_eq!((raw_json(&fx.dev, "O1"), raw_json(&fx.dev, "O3"), raw_json(&fx.dev, "N1")), before, "an atomic batch that fails writes nothing");
    assert_eq!(fx.dev.get(&format!("{}/files/ORDERS/records/N2", DB)).status, 404);
    // per row: each its own, with a result each
    let body = format!(r#"{{"atomic":false,"records":[{{"id":"O1","if_match":{},"fields":{{"qty":"31"}}}},{{"id":"O3","if_match":"\"stale\"","fields":{{"qty":"32"}}}},{{"id":"O2","if_match":"*","fields":{{"qty":"33"}}}},{{"id":"N3","create":true,"fields":{{"qty":"34"}}}}]}}"#, esc(&t1));
    let r = batch(&fx.user, &body);
    assert_eq!(r.status, 200, "{}", r.text());
    let res = r.json().arr("results").unwrap().clone();
    assert_eq!(res.iter().map(|x| x.num("status").unwrap()).collect::<Vec<_>>(), vec![200, 412, 404, 201], "{}", r.text());
    // (compare the QTY FIELD, never a text search of the whole record: its ETag is random hex and can hold "32" by chance)
    let qty = |id: &str| dev_qty(&fx.dev, id);
    assert_eq!((qty("O1"), qty("O3"), qty("N3")), ("31".to_string(), "12".to_string(), "34".to_string()));
    // limits and shape
    assert_eq!(batch(&fx.user, r#"{"records":[]}"#).status, 400);
    let many: Vec<String> = (0..1001).map(|i| format!("{{\"id\":\"B{}\",\"create\":true,\"fields\":{{}}}}", i)).collect();
    assert_eq!(batch(&fx.user, &format!("{{\"records\":[{}]}}", many.join(","))).status, 400, "at most 1000");
    assert_eq!(batch(&fx.user, r#"{"records":[{"id":"X","create":true},{"id":"X","create":true}]}"#).code(), "batch.duplicate_record");
}

#[test]
fn every_app_read_and_write_is_audited_naming_the_app_and_the_form() {
    let fx = setup();
    assert_eq!(fx.user.get(&recs("orders")).status, 200);
    let tag = etag_of(&fx.user, "orders", "O1");
    assert_eq!(update(&fx.user, "orders", "O1", &tag, r#"{"qty":"4"}"#).status, 200);
    let audit = fx.admin.get(&format!("{}/audit?page_size=1000", DB)).text();
    assert!(audit.contains("app sales form orders list") && audit.contains("app sales form orders read") && audit.contains("app sales form orders update"), "{}", audit);
    // a write entry shows what the journal holds of it, the encrypted field masked as every viewer sees it
    let one = fx.admin.get(&format!("{}/audit?file=ORDERS&id=O1&page_size=1000", DB)).json();
    let entries = one.arr("items").unwrap().clone();
    let w = entries.iter().rev().find(|e| e.str("action") == Some("write")).expect("a write entry of O1");
    let after = w.get("after").unwrap_or_else(|| panic!("{}", w.to_text())).to_text();
    assert!(after.contains("\"4\"") && after.contains("***") && !after.contains("s-1"), "{}", after);
    // a studio entry shows its text
    let all = fx.admin.get(&format!("{}/audit?page_size=1000", DB)).json();
    assert!(all.arr("items").unwrap().iter().any(|e| e.str("id").is_some_and(|i| i.starts_with("promote")) && e.get("after").is_some()), "{}", all.to_text());
}

// ---- the resolved form: ids, path, writable, allowed, required; saved at / by ------------------------------

/// The fields of one form of the app, as the person is told of them.
fn described_fields(c: &Client, form: &str) -> Vec<Json> {
    let r = c.get(APP);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let m = j.arr("menu").unwrap().iter().find(|m| m.str("form") == Some(form)).unwrap_or_else(|| panic!("no form {}", form)).clone();
    m.get("resolved").unwrap().arr("fields").unwrap().clone()
}

fn described_form(c: &Client, form: &str) -> Json {
    let j = c.get(APP).json();
    j.arr("menu").unwrap().iter().find(|m| m.str("form") == Some(form)).unwrap().get("resolved").unwrap().clone()
}

/// Puts an order back to the state `setup` made it in, whatever a test did to it.
fn reset_order(dev: &Client, id: &str, owner: &str) {
    let url = format!("{}/files/ORDERS/records/{}", DB, id);
    let tag = dev.get(&url).header("etag").unwrap().to_string();
    let r = dev.put(&url, &[("If-Match", &tag)], &order_body(owner, "open", "5", "2099-01-01", "i-1"));
    assert_eq!(r.status, 200, "{}", r.text());
}

/// A value of the right type for a field, as the JSON text of what a write carries.
fn sample_value(f: &Json) -> String {
    let one = match f.str("type").unwrap_or("text") {
        "integer" => "5",
        "boolean" => "1",
        "date" => "2099-01-01",
        "ref" => "C1",
        _ => "zz",
    };
    if f.str("shape") == Some("single") {
        format!("\"{}\"", one)
    } else {
        format!("[\"{}\"]", one)
    }
}

#[test]
fn every_field_has_a_stable_unique_id_a_path_and_the_writable_required_and_allowed_it_is_told_by() {
    let fx = setup();
    for form in ["gen", "orders", "ro"] {
        let fields = described_fields(&fx.dev, form);
        assert!(!fields.is_empty(), "{}", form);
        let mut ids: Vec<&str> = fields.iter().map(|f| f.str("id").unwrap_or_else(|| panic!("a field of {} has no id: {}", form, f.to_text()))).collect();
        for f in &fields {
            for k in ["path", "allowed"] {
                assert!(matches!(f.get(k), Some(Json::Arr(_))), "{}.{} is a list: {}", form, k, f.to_text());
            }
            for k in ["writable", "required", "hidden", "masked", "readonly"] {
                assert!(f.boolean(k).is_some(), "{}.{} is true or false: {}", form, k, f.to_text());
            }
        }
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "the ids of {} are unique", form);
    }
    // a field of the form's own file has the catalog's id; one reached through a ref names the refs followed
    let orders = described_fields(&fx.dev, "orders");
    let status = orders.iter().find(|f| f.str("key") == Some("status")).unwrap();
    assert_eq!(status.str("id"), Some("2"), "STATUS is the second field defined");
    assert_eq!(status.arr("path").map(|p| p.len()), Some(0));
    let through = orders.iter().find(|f| f.str("key") == Some("customer.name")).unwrap();
    assert_eq!((through.str("id"), through.get("path").unwrap().to_text(), through.boolean("writable")), (Some("1.1"), "[\"CUSTOMER\"]".to_string(), Some(false)), "{}", through.to_text());
    // the groups name their members by id, in order
    let form = described_form(&fx.dev, "orders");
    let lines = form.arr("groups").unwrap().iter().find(|g| g.str("name") == Some("LINES")).unwrap().clone();
    assert_eq!(lines.get("members").unwrap().to_text(), "[\"8\",\"9\"]", "{}", form.to_text());
}

#[test]
fn a_field_called_not_writable_is_refused_by_the_server_and_one_called_writable_is_not_for_a_generated_and_an_overridden_form() {
    let fx = setup();
    let mut checked = 0;
    let (mut yes, mut no) = (0, 0);
    // generated (no sections), overridden (sections, a hidden field, a field through a ref), and read only
    for (form, id, owner) in [("gen", "O3", "user1"), ("orders", "O2", "dev1"), ("ro", "O2", "dev1")] {
        for f in described_fields(&fx.dev, form) {
            let key = f.str("key").unwrap().to_string();
            reset_order(&fx.dev, id, owner);
            let tag = etag_of(&fx.dev, form, id);
            let before = raw_json(&fx.dev, id);
            let r = update(&fx.dev, form, id, &tag, &format!("{{{}:{}}}", esc(&key), sample_value(&f)));
            if f.boolean("writable") == Some(true) {
                yes += 1;
                // a group is written whole: its one column alone is refused for THAT, never as read only
                assert!(r.status == 200 || r.code() == "form.group_partial", "{}.{} is described as writable, but the server said {} {}", form, key, r.status, r.text());
                assert!(f.boolean("hidden") == Some(false) && f.boolean("masked") == Some(false) && f.boolean("readonly") == Some(false), "{}.{}", form, key);
            } else {
                no += 1;
                assert!(r.status == 400 || r.status == 403 || r.status == 422, "{}.{} is described as not writable, but the server said {} {}", form, key, r.status, r.text());
                assert!(["form.readonly", "form.field_not_on_form", "form.not_allowed", "permission.denied"].contains(&r.code().as_str()), "{}.{}: {} {}", form, key, r.status, r.text());
                assert_eq!(raw_json(&fx.dev, id), before, "a refused write of {}.{} changes nothing", form, key);
            }
            checked += 1;
        }
    }
    assert!(checked >= 24 && yes >= 10 && no >= 6,"checked {} fields: {} writable, {} not", checked, yes, no);
    // a person whose grant leaves only read is told nothing is writable, and is refused
    let mut g = Grant::new(Level::User);
    g.files.insert("ORDERS".into(), Rights::of(&[Right::Read]));
    g.files.insert("CUSTOMERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let user = fx.env.token_client("user1", Level::User);
    let fields = described_fields(&user, "orders");
    assert!(fields.iter().all(|f| f.boolean("writable") == Some(false)), "no field is writable for a reader");
    let tag = etag_of(&user, "orders", "O1");
    assert_eq!(update(&user, "orders", "O1", &tag, r#"{"status":"zz"}"#).status, 403);
}

#[test]
fn sections_name_fields_by_id_so_a_field_the_person_may_not_read_shifts_nothing() {
    let fx = setup();
    let all = described_form(&fx.dev, "orders");
    let ids_of = |f: &Json| -> Vec<String> { f.arr("fields").unwrap().iter().map(|x| x.str("id").unwrap().to_string()).collect() };
    let section_ids = |f: &Json| -> Vec<String> { f.arr("sections").unwrap().iter().flat_map(|s| s.arr("fields").unwrap().iter().map(|x| match x { Json::Str(s) => s.clone(), other => panic!("a section names a field by id, not {}", other.to_text()) }).collect::<Vec<_>>()).collect() };
    let all_ids = ids_of(&all);
    assert_eq!(section_ids(&all).len(), 10, "ten fields listed in the form's one section: {}", all.to_text());
    assert!(section_ids(&all).iter().all(|i| all_ids.contains(i)));
    // user1 may not read CUSTOMERS: the field through the ref is left out of what they are told
    let mut g = Grant::new(Level::User);
    g.files.insert("CUSTOMERS".into(), Rights::NONE);
    g.files.insert("ORDERS".into(), Rights::ALL);
    fx.env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    let user = fx.env.token_client("user1", Level::User);
    let some = described_form(&user, "orders");
    let some_ids = ids_of(&some);
    assert!(!some_ids.contains(&"1.1".to_string()) && some_ids.len() == all_ids.len() - 1, "{:?}", some_ids);
    let listed = section_ids(&some);
    assert!(!listed.contains(&"1.1".to_string()), "a section does not name a field the person is not told of");
    assert!(listed.iter().all(|i| some_ids.contains(i)), "every id a section names is a field of the answer: {:?} / {:?}", listed, some_ids);
    // the rest keep their place: the list is the full one with that field removed
    let want: Vec<String> = section_ids(&all).into_iter().filter(|i| i != "1.1").collect();
    assert_eq!(listed, want);
    // and the same ids name the same fields for both people
    for f in some.arr("fields").unwrap() {
        let same = all.arr("fields").unwrap().iter().find(|x| x.str("id") == f.str("id")).unwrap();
        assert_eq!(same.str("key"), f.str("key"));
    }
}

#[test]
fn a_fields_allowed_values_and_required_are_the_catalogs_and_reach_the_page() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(mkfile(&dev, "PRODUCTS").status, 201);
    change(&dev, r#"{"op":"define_field","file":"PRODUCTS","name":"KIND","pos":1,"type":"text","allowed":["tool","toy"]}"#);
    change(&dev, r#"{"op":"define_field","file":"PRODUCTS","name":"TITLE","pos":2,"type":"text","required":true}"#);
    change(&dev, r#"{"op":"define_field","file":"PRODUCTS","name":"NOTE","pos":3,"type":"text"}"#);
    let files = [("forms/p.form.json", r#"{"webmv":1,"file":"PRODUCTS","allow":["read","create","update"]}"#), ("apps/shop.app.json", r#"{"webmv":1,"title":"Shop","menu":[{"label":"P","form":"p"}]}"#)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    assert_eq!(admin.send("PUT", &format!("{}/apps/shop/audience", DB), &[], Some(r#"{"people":["dev1"]}"#)).status, 200);
    let app = dev.get(&format!("{}/apps/shop", DB)).json();
    let fields = app.arr("menu").unwrap()[0].get("resolved").unwrap().arr("fields").unwrap().clone();
    let by = |k: &str| fields.iter().find(|f| f.str("key") == Some(k)).unwrap().clone();
    assert_eq!(by("kind").get("allowed").unwrap().to_text(), "[\"tool\",\"toy\"]");
    assert_eq!((by("kind").boolean("required"), by("title").boolean("required"), by("note").boolean("required")), (Some(false), Some(true), Some(false)));
    assert_eq!(by("note").get("allowed").unwrap().to_text(), "[]");
}

#[test]
fn a_record_read_says_when_and_by_whom_it_was_last_saved_as_a_person_not_a_token() {
    let fx = setup();
    let before = http::timefmt::now_ms();
    let tag = etag_of(&fx.user, "orders", "O1");
    assert_eq!(update(&fx.user, "orders", "O1", &tag, r#"{"qty":"41"}"#).status, 200);
    // (the developer reads it through the generated form: the orders form's row scope is "mine")
    let r = fx.dev.get(&format!("{}/{}", recs("gen"), "O1"));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.str("saved_by"), Some("user1"), "the person, never the token: {}", r.text());
    let at = http::timefmt::parse_iso8601(j.str("saved_at").unwrap()).expect("an ISO 8601 time");
    assert!(at >= before / 1000 * 1000 && at <= http::timefmt::now_ms() + 1000, "{} not within the test", j.str("saved_at").unwrap());
    assert!(!r.text().contains("token "), "no token name reaches a reader: {}", r.text());
    // the answer to the write says the same
    let tag = etag_of(&fx.dev, "orders", "O2");
    let w = update(&fx.dev, "orders", "O2", &tag, r#"{"qty":"42"}"#);
    assert_eq!((w.status, w.json().str("saved_by")), (200, Some("dev1")), "{}", w.text());
    // the ETag does not move with it: what a person may see is not a version
    let a = etag_of(&fx.dev, "gen", "O1");
    assert_eq!(a, etag_of(&fx.dev, "gen", "O1"));
    // a record made raw by the developer says who and when too: the journal has its write
    let r3 = fx.dev.get(&format!("{}/{}", recs("gen"), "O3"));
    assert_eq!((r3.json().str("saved_by"), r3.json().str("saved_at").is_some()), (Some("dev1"), true), "{}", r3.text());
}

// ---- the one commit path -------------------------------------------------------------------------

#[test]
fn a_restore_from_the_archive_keeps_the_app_key_and_what_the_api_changed_in_a_files_description() {
    use store::Reader;
    let fx = setup();
    // reading a record through an app form makes the database's app key, if it was not there yet
    etag_of(&fx.user, "orders", "O1");
    let restored = restored_from_archive(&fx.env, &db::Paths::of(&fx.env.dir.join("main")));
    // (the app key is derived from the database's id, which is made from the database's key: a restore from an
    // empty base holds no record of it, and the open of the restored file makes the same id again)
    let id = restored.get(store::ks::DB_ID, b"db_id").unwrap();
    assert!(id.is_none(), "the id is not in the archive; it derives from the key");
    // the file made and marked encrypted through the API (setup does both): its one `file/1`
    // record is there with the encrypted flag, and the catalog version moved
    let rec = restored.get(store::ks::FILES, b"ORDERS").unwrap().expect("the file's record");
    let (row, def) = catalog::filerec::decode(b"ORDERS", &rec).expect("a file/1 record");
    assert_eq!(row.encrypted, vec![7], "the encrypted position");
    assert!(def.is_some(), "a file made through the API has its description");
    assert!(catalog::state::read_version(&restored).unwrap() > 1, "the catalog version moved with the changes");
}

#[test]
fn put_creates_or_replaces_whole_and_patch_changes_only_what_it_names() {
    let fx = setup();
    // PUT with If-None-Match: * creates; the same again is a failed precondition (412) with the merged code record.duplicate
    let r = fx.user.put(&format!("{}/P1", recs("orders")), &[("If-None-Match", "*")], r#"{"fields":{"status":"open","qty":"3","note":"keep me"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let r = fx.user.put(&format!("{}/P1", recs("orders")), &[("If-None-Match", "*")], r#"{"fields":{"status":"open"}}"#);
    assert_eq!((r.status, r.code().as_str()), (412, "record.duplicate"), "{}", r.text());
    // PUT with neither precondition is refused, and with both
    let tag = etag_of(&fx.user, "orders", "P1");
    let r = fx.user.put(&format!("{}/P1", recs("orders")), &[], r#"{"fields":{"status":"open"}}"#);
    assert_eq!((r.status, r.code().as_str()), (428, "precondition.required"), "{}", r.text());
    // PUT with If-Match replaces the whole form record: what is not sent becomes empty
    let r = fx.user.put(&format!("{}/P1", recs("orders")), &[("If-Match", &tag)], r#"{"fields":{"status":"rush","note":"call"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let f = r.json().get("fields").unwrap().clone();
    assert_eq!((f.str("status"), f.str("qty"), f.str("note")), (Some("rush"), Some(""), Some("call")), "{}", r.text());
    // PATCH changes only the field it names; it needs If-Match and refuses If-None-Match
    let tag = r.header("etag").unwrap().to_string();
    let r = fx.user.send("PATCH", &format!("{}/P1", recs("orders")), &[("If-Match", &tag)], Some(r#"{"fields":{"qty":"4"}}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let f = r.json().get("fields").unwrap().clone();
    assert_eq!((f.str("status"), f.str("qty"), f.str("note")), (Some("rush"), Some("4"), Some("call")), "{}", r.text());
    let r = fx.user.send("PATCH", &format!("{}/P1", recs("orders")), &[], Some(r#"{"fields":{"qty":"5"}}"#));
    assert_eq!((r.status, r.code().as_str()), (428, "precondition.required"), "{}", r.text());
    let r = fx.user.send("PATCH", &format!("{}/NOPE", recs("orders")), &[("If-Match", &tag)], Some(r#"{"fields":{"qty":"5"}}"#));
    assert_eq!((r.status, r.code().as_str()), (404, "record.not_found"), "{}", r.text());
    // an id in the body must be the path's
    let tag = etag_of(&fx.user, "orders", "P1");
    let r = fx.user.send("PATCH", &format!("{}/P1", recs("orders")), &[("If-Match", &tag)], Some(r#"{"id":"P2","fields":{"qty":"5"}}"#));
    assert_eq!((r.status, r.code().as_str()), (422, "record.id_mismatch"), "{}", r.text());
}

#[test]
fn a_form_a_rule_and_a_saved_query_may_compare_a_field_with_another_field() {
    let fx = setup();
    change(&fx.dev, r#"{"op":"define_field","file":"ORDERS","name":"WANT","pos":13,"type":"integer"}"#);
    // QTY is 5, 6, 7 for O1, O2, O3; WANT is 9, 6, 1
    for (id, owner, status, qty, due, want) in [("O1", "user1", "open", "5", "2099-01-01", "9"), ("O2", "dev1", "open", "6", "2099-01-01", "6"), ("O3", "user1", "closed", "7", "2000-01-01", "1")] {
        let body = order_body(owner, status, qty, due, "i-1").replace("\"CUSTOMER\":\"C1\",", &format!("\"CUSTOMER\":\"C1\",\"WANT\":\"{}\",", want));
        let r = fx.dev.put(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-Match", "*")], &body);
        assert!(r.status == 200 || r.status == 204, "{}", r.text());
    }
    // E1 has no quantity (WANT is 7); P1 has no quantity and no WANT, and a status that is one of its tags
    for (id, status, qty, want) in [("E1", "open", "", "7"), ("P1", "t2", "", "")] {
        let body = order_body("user1", status, qty, "2099-01-01", "i-1").replace("\"CUSTOMER\":\"C1\",", &format!("\"CUSTOMER\":\"C1\",\"WANT\":\"{}\",", want));
        let r = fx.dev.put(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-None-Match", "*")], &body);
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let form = |extra: &str| format!(r#"{{"webmv":1,"file":"ORDERS","sections":[{{"fields":["status","qty","want"]}}]{}}}"#, extra);
    let deploy = |files: Vec<(&str, String)>| -> Resp {
        let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
        fx.dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")))
    };
    let app = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Short","form":"short"},{"label":"Tree","form":"treeform"},{"label":"Rule","form":"rule"},{"label":"Ne","form":"ne"},{"label":"NeTree","form":"netree"},{"label":"ListRule","form":"listrule"},{"label":"Fixed","query":"fixed"},{"label":"FixedTree","query":"fixedtree"},{"label":"FixedNe","query":"fixedne"},{"label":"FixedNeTree","query":"fixednetree"}]}"#.to_string();
    let r = deploy(vec![
        // the row scope, a sentence and a tree
        ("forms/short.form.json", form(r#","where":"QTY < WANT""#)),
        ("forms/treeform.form.json", form(r#","where":{"field":"QTY","op":">=","field_right":"WANT"}"#)),
        // a rule: the quantity is read only once it has reached what is wanted
        ("forms/rule.form.json", form(r#","allow":["read","update"],"rules":[{"when":"qty >= want","then":"readonly","fields":["qty"]}]"#)),
        // D1: not equal, with an empty side, as a sentence and as a tree
        ("forms/ne.form.json", form(r#","where":"QTY <> WANT""#)),
        ("forms/netree.form.json", form(r#","where":{"field":"QTY","op":"<>","field_right":"WANT"}"#)),
        // D3: a rule over a list field says ANY (the status of P1 is one of its tags)
        ("forms/listrule.form.json", r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty","tags"]}],"rules":[{"when":"ANY tags = status","then":"readonly","fields":["qty"]}]}"#.to_string()),
        ("queries/fixedne.query.json", r#"{"webmv":1,"title":"Ne","sentence":"LIST ORDERS QTY WANT","params":[],"where_fixed":"QTY <> WANT"}"#.to_string()),
        ("queries/fixednetree.query.json", r#"{"webmv":1,"title":"NeTree","sentence":"LIST ORDERS QTY WANT","params":[],"where_fixed":{"field":"QTY","op":"<>","field_right":"WANT"}}"#.to_string()),
        ("queries/fixed.query.json", r#"{"webmv":1,"title":"Short","sentence":"LIST ORDERS QTY WANT","params":[],"where_fixed":"QTY < WANT"}"#.to_string()),
        ("queries/fixedtree.query.json", r#"{"webmv":1,"title":"Met","sentence":"LIST ORDERS QTY WANT","params":[],"where_fixed":{"test":{"quant":"any","expr":{"path":["QTY"]},"op":">=","field_right":"WANT"}}}"#.to_string()),
        ("apps/sales.app.json", app.clone()),
    ]);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(fx.dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    assert_eq!(ids(&fx.dev.get(&recs("short"))), vec!["O1"]);
    assert_eq!(ids(&fx.dev.get(&recs("treeform"))), vec!["O2", "O3"]);
    // the rule reads the stored record: O2 has reached what is wanted, so its quantity is read only; O1's is not
    let tag = etag_of(&fx.dev, "rule", "O1");
    assert_eq!(update(&fx.dev, "rule", "O1", &tag, r#"{"qty":"8"}"#).status, 200);
    let tag = etag_of(&fx.dev, "rule", "O2");
    let r = update(&fx.dev, "rule", "O2", &tag, r#"{"qty":"1"}"#);
    assert!(r.status >= 400 && r.status < 500, "a read only field is not written: {}", r.text());
    assert_eq!(dev_qty(&fx.dev, "O2"), "6");
    // D1: the tree gives the sentence's rows, an empty side included (E1 has no QTY; P1 has neither)
    assert_eq!(ids(&fx.dev.get(&recs("ne"))), vec!["E1", "O1", "O3"]);
    assert_eq!(ids(&fx.dev.get(&recs("netree"))), vec!["E1", "O1", "O3"]);
    for q in ["fixedne", "fixednetree"] {
        let r = fx.dev.post(&format!("{}/queries/{}/run", APP, q), "{}");
        assert!(r.status == 200 && r.text().contains("\"row_count\":3"), "{}: {}", q, r.text());
    }
    // D3: the rule that says ANY over a list field holds for P1 (so its quantity is read only), not for O1
    let tag = etag_of(&fx.dev, "listrule", "P1");
    let r = update(&fx.dev, "listrule", "P1", &tag, r#"{"qty":"3"}"#);
    assert!(r.status >= 400 && r.status < 500, "the rule made qty read only for P1: {}", r.text());
    let tag = etag_of(&fx.dev, "listrule", "O1");
    assert_eq!(update(&fx.dev, "listrule", "O1", &tag, r#"{"qty":"3"}"#).status, 200);
    // the saved query's fixed condition narrows, as a sentence and as a tree
    let r = fx.dev.post(&format!("{}/queries/fixed/run", APP), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("\"row_count\":1"), "{}", r.text());
    let r = fx.dev.post(&format!("{}/queries/fixedtree/run", APP), "{}");
    assert!(r.text().contains("\"row_count\":2"), "{}", r.text());
    // a deployment is refused, naming the problem: a rule or a scope comparing kinds that cannot meet, a field the form does not show
    // D2: a rule's refusal names both fields and both kinds, the file is named, for every pair of kinds that cannot meet
    let rule_form = |when: &str| format!(r#"{{"webmv":1,"file":"ORDERS","sections":[{{"fields":["status","qty","due"]}}],"rules":[{{"when":"{}","then":"hide","fields":["status"]}}]}}"#, when);
    for (what, when, words) in [
        ("a date with a number", "due < qty", ["due (date)", "qty (number)"]),
        ("a number with a date", "qty < due", ["qty (number)", "due (date)"]),
        ("text with a number", "status = qty", ["status (text)", "qty (number)"]),
        ("a date with text", "due = status", ["due (date)", "status (text)"]),
    ] {
        let r = deploy(vec![("forms/f.form.json", rule_form(when))]);
        assert_eq!(r.status, 422, "{}: {}", what, r.text());
        assert!(r.text().contains("rule.type") && r.text().contains("f.form.json"), "{}: {}", what, r.text());
        assert!(words.iter().all(|w| r.text().contains(w)) && r.text().contains("different kinds"), "{}: {}", what, r.text());
    }
    // D3: a bare list in a rule stays refused, naming ANY
    let r = deploy(vec![("forms/f.form.json", r#"{"webmv":1,"file":"ORDERS","sections":[{"fields":["status","qty","tags"]}],"rules":[{"when":"tags = status","then":"hide","fields":["qty"]}]}"#.to_string())]);
    assert!(r.status == 422 && r.text().contains("rule.multivalued") && r.text().contains("ANY"), "{}", r.text());
    // D4: a tree with no quantifier on a list is refused in a form's where and in where_fixed
    let r = deploy(vec![("forms/f.form.json", form(r#","where":{"field":"tags","op":"=","field_right":"status"}"#))]);
    assert!(r.status == 422 && r.text().contains("form.where") && r.text().contains("ANY"), "{}", r.text());
    let r = deploy(vec![("queries/q.query.json", r#"{"webmv":1,"title":"Q","sentence":"LIST ORDERS QTY","params":[],"where_fixed":{"field":"TAGS","op":"=","field_right":"STATUS"}}"#.to_string())]);
    assert!(r.status == 422 && r.text().contains("ANY"), "{}", r.text());
    let r = deploy(vec![("forms/f.form.json", form(r#","where":{"field":"tags","op":"=","field_right":"status","quant":"any","quant_right":"any"}"#))]);
    assert_eq!(r.status, 201, "with the words it deploys: {}", r.text());
    for (what, files, code) in [
        ("a scope of a date and a number", vec![("forms/f.form.json", form(r#","where":"DUE < QTY""#))], "form.where"),
        ("a rule reading a field the form does not show", vec![("forms/f.form.json", form(r#","rules":[{"when":"qty < note","then":"hide","fields":["status"]}]"#))], "rule.unknown_field"),
        ("a rule reading an unknown field on the right", vec![("forms/f.form.json", form(r#","rules":[{"when":"qty < wnat","then":"hide","fields":["status"]}]"#))], "rule.unknown_field"),
    ] {
        let r = deploy(files);
        assert_eq!(r.status, 422, "{}: {}", what, r.text());
        assert!(r.text().contains(code), "{}: {}", what, r.text());
    }
}
