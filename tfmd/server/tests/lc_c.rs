// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! LC-C through the server: the problem registry lists what the locale round answers (item 1), `session.locale` in a job is the
//! run-as person's own (2), a report over a group's money column with an ENCRYPTED currency column reads it per row for a person who
//! may decrypt it and plain for one who may not, mixed totals are a line per code (4, 7, 9), `report check` refuses a misspelt member
//! and warns `pattern.am` (5, 6), and a program run by the server never reads a file with an encrypted field - even one whose only
//! encrypted field is the currency (10).

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;
use text::json;

const DB: &str = "/api/v1/dbs/main";
const NB: char = '\u{a0}';

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn change_ok(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

const QUERY: &str = r#"{"webmv":1,"title":"Orders","sentence":"LIST ENCO ELINES.ELAMT"}"#;
const REPORT: &str = r#"{"webmv":1,"title":"Orders","data":{"query":"enco"},"detail":[{"field":"ID","width":20},{"field":"ELAMT","width":40}],
"report_footer":[{"aggregate":{"fn":"sum","field":"ELAMT"}}]}"#;
const PEEK: &str = "for each e in enco\n   print e.id\nnext e\nstop\n";
const SHOWLOC: &str = "print session.locale\nstop\n";

struct Fx {
    env: Env,
    dev: Client,
}

fn decrypting() -> Grant {
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("ENCO".into(), vec![3]);
    g
}

fn setup() -> Fx {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"ENCO"}"#).status, 201);
    change_ok(&dev, r#"{"op":"define_field","file":"ENCO","name":"ECUST","pos":1,"type":"text"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"ENCO","name":"ELAMT","pos":2,"type":"number(2)","shape":"multi","group":"ELINES"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"ENCO","name":"ELCUR","pos":3,"type":"text","shape":"multi","group":"ELINES"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"ENCO","name":"ETIME","pos":4,"type":"time"}"#);
    let admin = env.elevated("admin1");
    let r = admin.send("PATCH", &format!("{}/files/ENCO", DB), &[], Some(r#"{"encrypted":["ELCUR"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    change_ok(&dev, r#"{"op":"set_currency","file":"ENCO","field":"ELAMT","currency_field":"ELCUR"}"#);
    env.sys().set_grant("dev1", "main", Some(decrypting()), "test").unwrap();
    for (id, lines) in [("o1", r#"[{"ELAMT":"10.00","ELCUR":"EUR"},{"ELAMT":"20.00","ELCUR":"USD"}]"#), ("o2", r#"[{"ELAMT":"5.00","ELCUR":"EUR"}]"#)] {
        let r = dev.put(&format!("{}/files/ENCO/records/{}", DB, id), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"ECUST":"c","ELINES":{}}}}}"#, lines));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let files = [("queries/enco.query.json", QUERY), ("reports/enco.report.json", REPORT)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let programs = format!("\"peek\":{},\"showloc\":{}", esc(PEEK), esc(SHOWLOC));
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}},\"files\":{{{}}}}}", programs, f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    Fx { env, dev }
}

#[test]
fn the_registry_lists_what_the_locale_round_answers() {
    let env = Env::promoting();
    let t = env.client().get("/api/v1/problems").text();
    for c in ["catalog.currency_field", "locale.unknown", "format.currency", "report.invalid", "settings.invalid"] {
        assert!(t.contains(&format!("\"code\":\"{}\"", c)), "{} is not in GET /problems", c);
    }
}

#[test]
fn a_group_money_column_follows_each_rows_currency_in_a_report_and_the_totals_are_a_line_per_code() {
    let fx = setup();
    let rp = format!("{}/reports/enco/run", DB);
    // a person who may decrypt the currency column: each row's own currency; the total over mixed rows is a line per code, in code order
    let r = fx.dev.post(&rp, r#"{"format":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let t = r.text();
    assert!(t.contains("\u{20ac}10.00") && t.contains("$20.00") && t.contains("\u{20ac}5.00"), "{}", t);
    let (e, u) = (t.find(&format!("EUR{NB}15.00")), t.find(&format!("USD{NB}20.00")));
    assert!(e.is_some() && u.is_some() && e < u, "one line per code, in code order: {}", t);
    // a person who may not: the plain numbers (the field's places) and ONE plain total, no symbol, no code
    fx.env.sys().set_grant("dev1", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    let r = fx.dev.post(&rp, r#"{"format":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let t = r.text();
    assert!(t.contains("10.00") && t.contains("35.00"), "{}", t);
    for bad in ["\u{20ac}", "$", "EUR", "USD"] {
        assert!(!t.contains(bad), "{} leaked: {}", bad, t);
    }
    for f in ["html", "csv"] {
        let o = fx.dev.post(&rp, &format!(r#"{{"format":"{}"}}"#, f)).text();
        assert!(!o.contains("EUR") && !o.contains("USD") && !o.contains('\u{20ac}'), "{}: {}", f, o);
    }
}

#[test]
fn report_check_refuses_a_misspelt_member_and_warns_about_am() {
    let fx = setup();
    let check = |report: &str| fx.dev.post(&format!("{}/check", DB), &format!(r#"{{"kind":"report","report":{}}}"#, report)).json();
    let data = r#""webmv":1,"title":"t","data":{"tree":{"verb":"list","file":"ENCO"}}"#;
    let ok = check(&format!(r#"{{{},"detail":[{{"field":"ECUST"}}]}}"#, data));
    assert_eq!(ok.boolean("ok"), Some(true), "{}", ok.to_text());
    // a misspelt member, at the report's top and inside an element: refused, naming the member
    for body in [format!(r#"{{{},"detail":[{{"field":"ECUST","currency_dispaly":"code"}}]}}"#, data), format!(r#"{{{},"detial":[{{"field":"ECUST"}}]}}"#, data)] {
        let r = check(&body);
        assert_eq!(r.boolean("ok"), Some(false), "{}", r.to_text());
        let text = r.to_text();
        assert!(text.contains("format.unknown_key") && (text.contains("currency_dispaly") || text.contains("detial")), "{}", text);
    }
    // `am` in a time pattern: a warning, never an error; quoted, none
    let r = check(&format!(r#"{{{},"detail":[{{"field":"ETIME","format":"h:mi am"}}]}}"#, data));
    assert_eq!(r.boolean("ok"), Some(true), "a warning keeps ok: {}", r.to_text());
    let ps = r.arr("problems").unwrap();
    assert!(ps.iter().any(|p| p.str("code") == Some("pattern.am") && p.boolean("warning") == Some(true)), "{}", r.to_text());
    let r = check(&format!(r#"{{{},"detail":[{{"field":"ETIME","format":"hh:mi \"am\""}}]}}"#, data));
    assert!(!r.to_text().contains("pattern.am"), "{}", r.to_text());
}

#[test]
fn session_locale_in_a_job_is_the_run_as_persons_own() {
    let fx = setup();
    let jobs = format!("{}/jobs", DB);
    assert_eq!(fx.dev.post(&jobs, r#"{"id":"loc","program":"showloc"}"#).status, 201);
    let run = || {
        let r = fx.dev.post(&format!("{}/loc/run", jobs), "{}");
        assert_eq!(r.status, 200, "{}", r.text());
        let j = r.json();
        assert_eq!(j.str("status"), Some("ok"), "{}", j.to_text());
        j.str("output").unwrap_or("").to_string()
    };
    // no preference: the system's formats.locale (en-US as delivered)
    assert_eq!(run(), "en-US\n");
    let mut cookie = fx.env.client();
    cookie.sign_in_fully("dev1");
    let r = cookie.patch("/api/v1/system/session/preferences", &[], r#"{"locale":"de-CH"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(run(), "de-CH\n", "the person's own, as in a call by that person");
    // a tag WebMV has no table for: the system's
    let r = cookie.patch("/api/v1/system/session/preferences", &[], r#"{"locale":"xx"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(run(), "en-US\n");
}

#[test]
fn a_program_run_by_the_server_never_reads_a_file_whose_only_encrypted_field_is_the_currency() {
    let fx = setup();
    let jobs = format!("{}/jobs", DB);
    assert_eq!(fx.dev.post(&jobs, r#"{"id":"peek","program":"peek"}"#).status, 201);
    // even the person who may decrypt it
    let r = fx.dev.post(&format!("{}/peek/run", jobs), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    let run = r.json();
    assert_eq!(run.str("status"), Some("error"), "{}", run.to_text());
    let all = run.to_text();
    assert!(all.contains("encrypted") && all.contains("use the API"), "{}", all);
    for leaked in ["EUR", "USD", "10.00", "20.00", "o1"] {
        assert!(!all.contains(leaked), "{} leaked into the job's answer: {}", leaked, all);
    }
    assert_eq!(run.str("output"), Some(""), "{}", all);
    // and for a person who may not
    fx.env.sys().set_grant("dev1", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    let run = fx.dev.post(&format!("{}/peek/run", jobs), "{}").json();
    assert_eq!(run.str("status"), Some("error"), "{}", run.to_text());
    assert!(!run.to_text().contains("EUR"), "{}", run.to_text());
}
