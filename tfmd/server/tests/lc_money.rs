// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! LC-B through the server: the catalog door for a field's currency (names table M10-M13, section 9: the developer's right, unknown
//! members and bad currency fields refused, `GET /catalog` carrying it, values staying canonical), a report in the reader's locale
//! (R1-R3, clarification 1: the run body's, a cookie session's own, never a token's), money in a report with a currency field the
//! reader may not decrypt (the plain number and one plain total), the forms' field descriptions (S1) and My access (S2).

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";
const APP: &str = "/api/v1/dbs/main/apps/money";
const NB: char = '\u{a0}';

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn change(dev: &Client, body: &str) -> Resp {
    dev.post(&format!("{}/catalog/changes", DB), body)
}

fn change_ok(dev: &Client, body: &str) {
    let r = change(dev, body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

const QUERY: &str = r#"{"webmv":1,"title":"Invoices","sentence":"LIST INV AMT"}"#;
const REPORT: &str = r#"{"webmv":1,"title":"Invoices","data":{"query":"inv"},"detail":[{"field":"ID","width":20},{"field":"AMT","width":40}],
"report_footer":[{"aggregate":{"fn":"sum","field":"AMT"}}]}"#;
const FIXED: &str = r#"{"webmv":1,"title":"Fixed","locale":"fr-FR","data":{"query":"inv"},"detail":[{"field":"ID","width":20},{"field":"AMT","width":40}]}"#;
const FORM_WITH: &str = r#"{"webmv":1,"file":"INV","sections":[{"fields":["amt","cur"]}]}"#;
const FORM_NO: &str = r#"{"webmv":1,"file":"INV","sections":[{"fields":["amt"]}]}"#;
const APP_JSON: &str = r#"{"webmv":1,"title":"Money","menu":[{"label":"With","form":"withcur"},{"label":"Without","form":"nocur"}]}"#;

struct Fx {
    env: Env,
    dev: Client,
    admin: Client,
}

fn setup() -> Fx {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"INV"}"#).status, 201);
    change_ok(&dev, r#"{"op":"define_field","file":"INV","name":"AMT","pos":1,"type":"number(2)"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"INV","name":"CUR","pos":2,"type":"text"}"#);
    let admin = env.elevated("admin1");
    let r = admin.send("PATCH", &format!("{}/files/INV", DB), &[], Some(r#"{"encrypted":["CUR"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    // dev1 holds the right on the file but NOT the right to decrypt CUR (yet)
    change_ok(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency_field":"CUR"}"#);
    // the records are written by a developer who may decrypt CUR, who then loses that right
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("INV".into(), vec![2]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    for (id, amt, cur) in [("i1", "1200.00", "EUR"), ("i2", "300.00", "USD")] {
        let r = dev.put(&format!("{}/files/INV/records/{}", DB, id), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"AMT":"{}","CUR":"{}"}}}}"#, amt, cur));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let files = [
        ("queries/inv.query.json", QUERY),
        ("reports/inv.report.json", REPORT),
        ("reports/fixed.report.json", FIXED),
        ("forms/withcur.form.json", FORM_WITH),
        ("forms/nocur.form.json", FORM_NO),
        ("apps/money.app.json", APP_JSON),
    ];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    let r = admin.send("PUT", &format!("{}/audience", APP), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    env.sys().set_grant("dev1", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    Fx { env, dev, admin }
}

fn field_of(j: &Json, file: &str, name: &str) -> Json {
    let Some(Json::Arr(files)) = j.get("files") else { panic!("{}", j.to_text()) };
    let f = files.iter().find(|f| f.str("name") == Some(file)).unwrap();
    let Some(Json::Arr(fields)) = f.get("fields") else { panic!("no fields") };
    fields.iter().find(|x| x.str("name") == Some(name)).unwrap().clone()
}

#[test]
fn the_catalog_door_sets_a_currency_for_a_developer_and_refuses_the_rest() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"INV"}"#).status, 201);
    change_ok(&dev, r#"{"op":"define_field","file":"INV","name":"AMT","pos":1,"type":"number(2)"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"INV","name":"CUR","pos":2,"type":"text"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"INV","name":"QTY","pos":3,"type":"integer"}"#);
    // a code: kept in upper case, carried on the field's own object, the stored value untouched
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"usd"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let cat = dev.get(&format!("{}/catalog", DB)).json();
    assert_eq!(field_of(&cat, "INV", "AMT").str("currency"), Some("USD"));
    assert!(field_of(&cat, "INV", "AMT").get("currency_field").is_none());
    let r = dev.put(&format!("{}/files/INV/records/a", DB), &[("If-None-Match", "*")], r#"{"fields":{"AMT":"1234.5","CUR":"EUR"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let rec = dev.get(&format!("{}/files/INV/records/a", DB)).json();
    assert_eq!(rec.get("fields").unwrap().str("AMT"), Some("1234.50"), "JSON stays canonical: {}", rec.to_text());
    // one clears the other
    change_ok(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency_field":"CUR"}"#);
    let f = field_of(&dev.get(&format!("{}/catalog", DB)).json(), "INV", "AMT");
    assert_eq!((f.str("currency"), f.str("currency_field")), (None, Some("CUR")));
    // refusals: an unknown member of the op (the strict rule), an unknown code, a currency field that does not qualify, a field that is not a number
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"USD","zzz":1}"#);
    assert_eq!(r.status, 400, "{}", r.text());
    assert!(r.text().contains("zzz"), "{}", r.text());
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"XXQ"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "catalog.invalid"), "{}", r.text());
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency_field":"QTY"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "catalog.currency_field"), "{}", r.text());
    assert!(r.text().contains("QTY"), "names the field: {}", r.text());
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"CUR","currency":"USD"}"#);
    assert_eq!(r.status, 422, "{}", r.text());
    // a display change is never "breaking": it is not refused by the live guard either way
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":null,"currency_field":null}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // no sign-in, a read-only grant, a token that may not change the catalog
    assert_eq!(env.client().post(&format!("{}/catalog/changes", DB), r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"USD"}"#).status, 401);
    let mut g = Grant::new(Level::Developer);
    g.files.insert("INV".into(), auth::Rights::of(&[auth::Right::Read]));
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    let r = change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"USD"}"#);
    assert_eq!(r.status, 403, "a read-only grant: {}", r.text());
    let user = env.token_client("user1", Level::User);
    let r = change(&user, r#"{"op":"set_currency","file":"INV","field":"AMT","currency":"USD"}"#);
    assert_eq!(r.status, 403, "a user: {}", r.text());
}

#[test]
fn a_report_follows_the_runs_locale_the_definitions_and_a_cookie_sessions_never_a_tokens() {
    let fx = setup();
    // the developer may decrypt CUR from here on
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("INV".into(), vec![2]);
    fx.env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    let rp = format!("{}/reports/inv/run", DB);
    let text = |c: &Client, body: &str| {
        let r = c.post(&rp, body);
        assert_eq!(r.status, 200, "{} -> {}", body, r.text());
        r.text()
    };
    // a token: the system's locale (en-US), whatever a person's preference says
    let t = text(&fx.dev, r#"{"format":"text"}"#);
    assert!(t.contains("\u{20ac}1,200.00") && t.contains("$300.00"), "{}", t);
    assert!(t.contains(&format!("EUR{NB}1,200.00")) && t.contains(&format!("USD{NB}300.00")), "the mixed total is a line per currency: {}", t);
    // R3: the run's own locale
    let t = text(&fx.dev, r#"{"format":"text","locale":"de-DE"}"#);
    assert!(t.contains(&format!("1.200,00{NB}\u{20ac}")), "{}", t);
    // R2: the definition's own wins over the run's
    let r = fx.dev.post(&format!("{}/reports/fixed/run", DB), r#"{"format":"text","locale":"de-DE"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("1\u{202f}200,00"), "{}", r.text());
    // validated before any lookup: too long, other characters, a tag with no table, a member that is not text
    for body in [
        format!(r#"{{"locale":"{}"}}"#, "a".repeat(36)),
        r#"{"locale":"en_US"}"#.to_string(),
        r#"{"locale":"en US"}"#.to_string(),
        r#"{"locale":""}"#.to_string(),
    ] {
        let r = fx.dev.post(&rp, &body);
        assert_eq!((r.status, r.code().as_str()), (422, "report.invalid"), "{} -> {}", body, r.text());
    }
    // a well-formed tag WebMV has no table for is `locale.unknown`, naming the tag and the nearest tags (LC-C 3)
    for tag in ["xx-QQ", "en-US-u-nu-thai"] {
        let r = fx.dev.post(&rp, &format!(r#"{{"locale":"{}"}}"#, tag));
        assert_eq!((r.status, r.code().as_str()), (422, "locale.unknown"), "{}", r.text());
        assert!(r.text().contains(tag) && r.text().contains("nearest"), "{}", r.text());
    }
    // the registry lists it (LC-C 1), with the catalog's code
    let codes = fx.env.client().get("/api/v1/problems").text();
    for c in ["locale.unknown", "catalog.currency_field"] {
        assert!(codes.contains(&format!("\"{}\"", c)), "{} is not in the registry", c);
    }
    assert_eq!(fx.dev.post(&rp, r#"{"locale":5}"#).status, 400);
    // clarification 1: a person's cookie session follows their own locale; a token of the same person does not
    let mut cookie = fx.env.client();
    cookie.sign_in_fully("dev1");
    let r = cookie.patch("/api/v1/system/session/preferences", &[], r#"{"locale":"de-CH"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let r = cookie.post(&rp, r#"{"format":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("CHF") || r.text().contains("\u{20ac}\u{a0}1'200.00") || r.text().contains("1'200.00"), "{}", r.text());
    let t = text(&fx.dev, r#"{"format":"text"}"#);
    assert!(t.contains("\u{20ac}1,200.00"), "the token still reads the system's: {}", t);
    // S2: My access says which locale the server uses for this person's reports
    let me = cookie.get("/api/v1/system/session/access").json();
    assert_eq!(me.str("report_locale"), Some("de-CH"), "{}", me.to_text());
    cookie.patch("/api/v1/system/session/preferences", &[], r#"{"locale":"xx"}"#);
    let me = cookie.get("/api/v1/system/session/access").json();
    assert_eq!(me.str("report_locale"), Some("en-US"), "a tag with no table: the system's");
}

#[test]
fn a_reader_who_may_not_decrypt_the_currency_field_gets_the_plain_number_and_one_plain_total() {
    let fx = setup();
    let rp = format!("{}/reports/inv/run", DB);
    // dev1 has no decrypt right on CUR: no symbol, no code, no text; the field's places; one total
    let r = fx.dev.post(&rp, r#"{"format":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let t = r.text();
    assert!(t.contains("1,200.00") && t.contains("300.00") && t.contains("1,500.00"), "{}", t);
    for bad in ["\u{20ac}", "$", "EUR", "USD"] {
        assert!(!t.contains(bad), "{} leaked: {}", bad, t);
    }
    for f in ["html", "csv"] {
        let o = fx.dev.post(&rp, &format!(r#"{{"format":"{}"}}"#, f)).text();
        assert!(!o.contains("EUR") && !o.contains("USD") && !o.contains('\u{20ac}'), "{}: {}", f, o);
    }
    // the form's field description carries the catalog's metadata for the studio: the currency field's KEY only where the form has it
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("INV".into(), vec![2]);
    fx.env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    let app = fx.dev.get(APP).json();
    let menu = app.arr("menu").unwrap();
    let fields = |form: &str| menu.iter().find(|m| m.str("form") == Some(form)).unwrap().get("resolved").unwrap().arr("fields").unwrap().clone();
    let amt = |form: &str| fields(form).into_iter().find(|f| f.str("name") == Some("AMT")).unwrap();
    assert_eq!(amt("withcur").str("currency_field"), Some("cur"), "{}", amt("withcur").to_text());
    assert_eq!(amt("nocur").get("currency_field"), Some(&Json::Null), "a form that leaves the currency out names none: the plain number: {}", amt("nocur").to_text());
    // values in JSON never carry the resolved code
    let rec = fx.dev.get(&format!("{}/files/INV/records/i1", DB)).json();
    assert_eq!(rec.get("fields").unwrap().str("AMT"), Some("1200.00"));
    let _ = &fx.admin;
}
