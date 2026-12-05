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

/// The review's S1 programs: a group of a file with an encrypted member, opened, read, written, cleared - and the parent written by name.
const GROUP_BODIES: [&str; 4] = [
    "gf = catalog{'ENCO'}{'ELINES'}\nprint join(gf..fields, ',')\n",
    "gf = catalog{'ENCO'}{'ELINES'}\nr = read(gf, 'o1')\nprint r\n",
    "gf = catalog{'ENCO'}{'ELINES'}\nwrite 'x' to gf, 'o1'\nclearfile gf\n",
    "write 'x' to ENCO, 'o1'\n",
];

struct Fx {
    env: Env,
    dev: Client,
    /// The administrator, signed in once (a code works once).
    admin: Client,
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
    let mut programs = format!("\"peek\":{},\"showloc\":{}", esc(PEEK), esc(SHOWLOC));
    for (i, body) in GROUP_BODIES.iter().enumerate() {
        // each as a program (a job runs it) and as a subroutine (a call, and one that runs with its definer's rights)
        programs.push_str(&format!(",\"gp{}\":{}", i, esc(&format!("{}stop\n", body))));
        programs.push_str(&format!(",\"gs{}\":{}", i, esc(&format!("subroutine gs{}(x as text out) api\n{}   return\nend\n", i, body))));
        programs.push_str(&format!(",\"gd{}\":{}", i, esc(&format!("subroutine gd{}(x as text out) api runs as developer\n{}   return\nend\n", i, body))));
    }
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}},\"files\":{{{}}}}}", programs, f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    Fx { env, dev, admin }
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
fn a_group_of_a_file_with_an_encrypted_member_is_as_closed_to_a_program_as_the_file_is() {
    // security review S1: opening, reading, writing or clearing a GROUP of such a file is refused as the parent file is - in a job, in a
    // call, and in a subroutine that runs with its definer's rights - and nothing is written or shown
    let fx = setup();
    let jobs = format!("{}/jobs", DB);
    let rec = format!("{}/files/ENCO/records/o1", DB);
    let before = fx.dev.get(&rec).text();
    assert_eq!(fx.dev.get(&rec).status, 200);
    let admin = &fx.admin;
    let programs = fx.dev.get(&format!("{}/programs", DB)).json();
    for i in 0..GROUP_BODIES.len() {
        // a job: ended in error carrying the refusal, its output empty
        assert_eq!(fx.dev.post(&jobs, &format!(r#"{{"id":"g{}","program":"gp{}"}}"#, i, i)).status, 201);
        let run = fx.dev.post(&format!("{}/g{}/run", jobs, i), "{}").json();
        assert_eq!(run.str("status"), Some("error"), "gp{}: {}", i, run.to_text());
        let all = run.to_text();
        assert!(all.contains("encrypted") || all.contains("permission"), "gp{}: {}", i, all);
        for leaked in ["EUR", "USD", "10.00", "e2:"] {
            assert!(!all.contains(leaked), "gp{} leaked {}: {}", i, leaked, all);
        }
        assert_eq!(run.str("output"), Some(""), "gp{}: {}", i, all);
        // a call
        let r = fx.dev.post(&format!("{}/call/gs{}", DB, i), "{}");
        // (a file with encrypted fields, named in any way, is the fatal 403 - never catchable, never `ok`: clarification 21, delta review 2 N3)
        let status = 403;
        assert_eq!((r.status, r.code().as_str()), (status, "permission.denied"), "gs{}: {}", i, r.text());
        for leaked in ["EUR", "USD", "10.00", "e2:"] {
            assert!(!r.text().contains(leaked), "gs{} leaked {}: {}", i, leaked, r.text());
        }
        // a subroutine that runs with its definer's rights (approved by an administrator, by digest)
        let digest = match programs.get("items") {
            Some(text::json::Json::Arr(a)) => a.iter().find(|p| p.to_text().contains(&format!("\"gd{}\"", i))).and_then(|p| p.str("digest")).map(String::from),
            _ => None,
        };
        let digest = digest.unwrap_or_else(|| panic!("gd{} is not in the programs: {}", i, programs.to_text()));
        let r = admin.put(&format!("{}/programs/gd{}/trust", DB, i), &[], &format!("{{\"digest\":\"{}\",\"definer\":true}}", digest));
        assert_eq!(r.status, 200, "{}", r.text());
        let r = fx.dev.post(&format!("{}/call/gd{}", DB, i), "{}");
        assert_eq!((r.status, r.code().as_str()), (status, "permission.denied"), "gd{}: {}", i, r.text());
    }
    // nothing was written, and the file still holds its records
    assert_eq!(fx.dev.get(&rec).text(), before);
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

// ---------------------------------------------------------------- the security delta review 2: N1 (DF-6) and N3

/// ORDERS (AMOUNT, CUSTOMER ref to CUSTOMERS, SECRET ref to SECRETS), CUSTOMERS (NAME), SECRETS (NAME, TOKEN - encrypted).
fn ref_fx() -> (Env, Client) {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "CUSTOMERS", &[("NAME", "text")]);
    make_described(&dev, "SECRETS", &[("NAME", "text"), ("TOKEN", "text")]);
    make_described(&dev, "ORDERS", &[("AMOUNT", "text")]);
    change_ok(&dev, r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":2,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":3,"type":"ref","ref":{"file":"SECRETS","reverse":"ORDERS_SECRET"}}"#);
    let admin = env.elevated("admin1");
    encrypt_fields(&admin, "SECRETS", &["TOKEN"]);
    let mut g = Grant::new(Level::Developer);
    g.decrypt.insert("SECRETS".into(), vec![2]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    for (file, id, f) in [("CUSTOMERS", "c1", recn(&[("NAME", "Ann")])), ("SECRETS", "s1", recn(&[("NAME", "Zed"), ("TOKEN", "tok-9")])), ("ORDERS", "o1", recn(&[("AMOUNT", "5"), ("CUSTOMER", "c1"), ("SECRET", "s1")]))] {
        let r = dev.put(&format!("{}/files/{}/records/{}", DB, file, id), &[("If-None-Match", "*")], &f);
        assert_eq!(r.status, 201, "{}: {}", file, r.text());
    }
    (env, dev)
}

fn narrowed_to(env: &Env, files: &[(&str, auth::Rights)]) {
    let mut g = Grant::new(Level::Developer);
    for (f, r) in files {
        g.files.insert((*f).into(), *r);
    }
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
}

/// A body deployed as a program (a job runs it) and as a subroutine whose answer is `V`.
fn deploy_pair(dev: &Client, bodies: &[(&str, &str)]) {
    let mut programs = Vec::new();
    for (n, body) in bodies {
        programs.push(format!("\"{n}j\":{}", esc(&format!("{body}stop\n"))));
        programs.push(format!("\"{n}c\":{}", esc(&format!("subroutine {n}c(v as text out) api\n   v = ''\n{body}   return\nend\n"))));
    }
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}}}}", programs.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
}

fn job_run(dev: &Client, name: &str) -> text::json::Json {
    let jobs = format!("{}/jobs", DB);
    assert_eq!(dev.post(&jobs, &format!(r#"{{"id":"{name}","program":"{name}j"}}"#)).status, 201);
    let r = dev.post(&format!("{}/{}/run", jobs, name), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

#[test]
fn following_a_ref_in_a_call_or_a_job_checks_the_grant_and_the_encrypted_file_rule() {
    // N1 / DF-6
    let (env, dev) = ref_fx();
    deploy_pair(&dev, &[("refc", "   o = read(orders, 'o1')\n   v = o.customer.name\n   print v\n"), ("refs", "   o = read(orders, 'o1')\n   v = o.secret.name\n   print v\n")]);
    narrowed_to(&env, &[("ORDERS", auth::Rights::ALL), ("CUSTOMERS", auth::Rights::of(&[auth::Right::Read]))]);
    // the control: the grant names the target, the value is read
    let r = dev.post(&format!("{}/call/refcc", DB), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("out").and_then(|o| o.str("V")), Some("Ann"), "{}", r.text());
    let j = job_run(&dev, "refc");
    assert_eq!(j.str("status"), Some("ok"), "{}", j.to_text());
    assert_eq!(j.str("output"), Some("Ann\n"));
    // the grant leaves the target out: refused, nothing of the target in the answer or the output
    narrowed_to(&env, &[("ORDERS", auth::Rights::ALL), ("CUSTOMERS", auth::Rights::NONE)]);
    let r = dev.post(&format!("{}/call/refcc", DB), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert!(!r.text().contains("Ann"), "{}", r.text());
    let rerun = dev.post(&format!("{}/jobs/refc/run", DB), "{}").json();
    assert_eq!(rerun.str("status"), Some("error"), "{}", rerun.to_text());
    assert!(!rerun.to_text().contains("Ann") && rerun.to_text().contains("permission"), "{}", rerun.to_text());
    assert_eq!(rerun.str("output"), Some(""));
    // a target file with encrypted fields: refused as direct reading is, even for a grant that names it and a decrypt right
    let mut g = Grant::new(Level::Developer);
    g.files.insert("ORDERS".into(), auth::Rights::ALL);
    g.files.insert("SECRETS".into(), auth::Rights::ALL);
    g.decrypt.insert("SECRETS".into(), vec![2]);
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    let r = dev.post(&format!("{}/call/refsc", DB), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert!(!r.text().contains("Zed") && !r.text().contains("tok-9"), "{}", r.text());
    let j = job_run(&dev, "refs");
    assert_eq!(j.str("status"), Some("error"), "{}", j.to_text());
    assert!(!j.to_text().contains("Zed") && !j.to_text().contains("tok-9"), "{}", j.to_text());
    assert_eq!(j.str("output"), Some(""));
}

#[test]
fn a_refusal_for_encrypted_fields_is_never_caught_by_the_program() {
    // N3: whatever the program's try / catch, a call answers 403 and a job ends in error with empty output
    let (env, dev) = ref_fx();
    let wrap = |inner: &str, catch: &str| format!("   try\n      {inner}\n   {catch}\n      print 'caught'\n   end try\n   print 'after'\n");
    let mut bodies: Vec<(String, String)> = Vec::new();
    for (i, catch) in ["catch", "catch 'sys.*' as err", "catch 'permission.*' as err", "catch 'permission.denied' as err"].iter().enumerate() {
        bodies.push((format!("cat{i}"), wrap("g = catalog{'SECRETS'}", catch)));
        bodies.push((format!("nam{i}"), wrap("o = read(secrets, 's1')\n      print o.name", catch)));
        bodies.push((format!("rf{i}"), wrap("p = read(orders, 'o1')\n      print p.secret.name", catch)));
    }
    let refs: Vec<(&str, &str)> = bodies.iter().map(|(n, b)| (n.as_str(), b.as_str())).collect();
    deploy_pair(&dev, &refs);
    narrowed_to(&env, &[("ORDERS", auth::Rights::ALL), ("SECRETS", auth::Rights::ALL), ("CUSTOMERS", auth::Rights::ALL)]);
    for (n, _) in &refs {
        let r = dev.post(&format!("{}/call/{}c", DB, n), "{}");
        assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{n}: {}", r.text());
        for leaked in ["caught", "after", "Zed", "tok-9"] {
            assert!(!r.text().contains(leaked), "{n} leaked {leaked}: {}", r.text());
        }
        let j = job_run(&dev, n);
        assert_eq!(j.str("status"), Some("error"), "{n}: {}", j.to_text());
        assert_eq!(j.str("output"), Some(""), "{n}: {}", j.to_text());
        assert!(j.to_text().contains("permission"), "{n}: {}", j.to_text());
    }
}

#[test]
fn an_ordinary_grant_gap_named_by_catalog_stays_catchable() {
    // N3's other half: a plain file the grant leaves out is the documented, catchable refusal
    let (env, dev) = ref_fx();
    deploy_pair(&dev, &[("gap", "   try\n      g = catalog{'CUSTOMERS'}\n      print 'inside'\n   catch 'permission.*' as err\n      print 'caught'\n   end try\n")]);
    narrowed_to(&env, &[("ORDERS", auth::Rights::ALL), ("CUSTOMERS", auth::Rights::NONE)]);
    let j = job_run(&dev, "gap");
    assert_eq!(j.str("status"), Some("ok"), "{}", j.to_text());
    assert_eq!(j.str("output"), Some("caught\n"));
}

// ---------------------------------------------------------------- the security delta review 3: T2 (DF-7) and T4

/// LOOSE: created with `"encrypted":[2]`, a field at 1 (NAME) and at 3 (NOTE), and NO field at 2.
fn loose_fx() -> (Env, Client) {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    let r = admin.post(&format!("{}/catalog/changes", DB), r#"{"op":"create_file","file":"LOOSE","encrypted":[2]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    change_ok(&dev, r#"{"op":"define_field","file":"LOOSE","name":"NAME","pos":1,"type":"text"}"#);
    change_ok(&dev, r#"{"op":"define_field","file":"LOOSE","name":"NOTE","pos":3,"type":"text"}"#);
    let r = dev.put(&format!("{}/files/LOOSE/records/l1", DB), &[("If-None-Match", "*")], &recn(&[("NAME", "Zed"), ("NOTE", "memo-7")]));
    assert_eq!(r.status, 201, "{}", r.text());
    (env, dev)
}

#[test]
fn a_file_whose_encrypted_position_has_no_field_is_refused_fatally_to_a_call_and_a_job() {
    // T2 (DF-7): the refusal is the fatal 403 of clarification 21 whatever the program's catch, though no FIELD is encrypted
    let (env, dev) = loose_fx();
    let wrap = |inner: &str, catch: &str| format!("   try\n      {inner}\n   {catch}\n      print 'caught'\n   end try\n   print 'after'\n");
    let mut bodies: Vec<(String, String)> = Vec::new();
    for (i, catch) in ["catch", "catch 'sys.*' as err", "catch 'permission.*' as err", "catch 'permission.denied' as err"].iter().enumerate() {
        bodies.push((format!("lcat{i}"), wrap("g = catalog{'LOOSE'}", catch)));
        bodies.push((format!("lrd{i}"), wrap("o = read(loose, 'l1')\n      print o.name", catch)));
        bodies.push((format!("lnw{i}"), wrap("o = new(loose)\n      print join(o..fields, ',')", catch)));
    }
    let refs: Vec<(&str, &str)> = bodies.iter().map(|(n, b)| (n.as_str(), b.as_str())).collect();
    deploy_pair(&dev, &refs);
    narrowed_to(&env, &[("LOOSE", auth::Rights::ALL)]);
    for (n, _) in &refs {
        let r = dev.post(&format!("{}/call/{}c", DB, n), "{}");
        assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{n}: {}", r.text());
        for leaked in ["caught", "after", "Zed", "memo-7"] {
            assert!(!r.text().contains(leaked), "{n} leaked {leaked}: {}", r.text());
        }
        let j = job_run(&dev, n);
        assert_eq!(j.str("status"), Some("error"), "{n}: {}", j.to_text());
        assert_eq!(j.str("output"), Some(""), "{n}: {}", j.to_text());
        assert!(j.to_text().contains("permission"), "{n}: {}", j.to_text());
    }
}

#[test]
fn new_of_a_file_is_refused_as_catalog_is_in_a_call_and_a_job() {
    // T4: `new(F)..fields` of a file outside the grant, or with encrypted fields, is refused; a granted plain file still works
    let (env, dev) = ref_fx();
    deploy_pair(&dev, &[("nwc", "   o = new(customers)\n   v = join(o..fields, ',')\n   print v\n"), ("nws", "   o = new(secrets)\n   v = join(o..fields, ',')\n   print v\n")]);
    narrowed_to(&env, &[("CUSTOMERS", auth::Rights::of(&[auth::Right::Read])), ("SECRETS", auth::Rights::ALL)]);
    let r = dev.post(&format!("{}/call/nwcc", DB), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("NAME"), "{}", r.text());
    let r = dev.post(&format!("{}/call/nwsc", DB), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert!(!r.text().contains("TOKEN"), "{}", r.text());
    let j = job_run(&dev, "nws");
    assert_eq!(j.str("status"), Some("error"), "{}", j.to_text());
    assert_eq!(j.str("output"), Some(""), "{}", j.to_text());
    // the grant leaves CUSTOMERS out
    narrowed_to(&env, &[("SECRETS", auth::Rights::ALL), ("CUSTOMERS", auth::Rights::NONE)]);
    let r = dev.post(&format!("{}/call/nwcc", DB), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert!(!r.text().contains("NAME"), "{}", r.text());
    let j = job_run(&dev, "nwc");
    assert_eq!(j.str("status"), Some("error"), "{}", j.to_text());
    assert_eq!(j.str("output"), Some(""), "{}", j.to_text());
}
