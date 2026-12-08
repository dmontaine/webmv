// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-55 over HTTP: a catalog change never takes a program out of the deployment.  A dropped field holds the program that names it
//! (`hold`, as delivered): the change answers `affected_programs` and `catalog_version`, the deployment's status carries
//! `catalog_problems`, GET /programs lists it as held, a call answers 409 `sys.program.broken` (the same for its callers) and the
//! OpenAPI document no longer lists it; one DATABASE audit entry for the program is written at the change; with the setting `run` the
//! program runs to the line that names what is gone; an addition changes nothing; a person without Read on the file sees code and
//! line only; a rollback is promoted with its problems listed.

mod common;

use auth::jx::Get;
use auth::{Grant, Level, Rights};
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn deploy(c: &Client, programs: &[(&str, &str)]) -> Resp {
    let items: Vec<String> = programs.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    c.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}}}}", items.join(",")))
}

/// Deploys a candidate and makes it live as developer dev1; the version.
fn go_live(c: &Client, programs: &[(&str, &str)]) -> u64 {
    let r = deploy(c, programs);
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json().num("version").unwrap();
    let p = c.promote_as_dev1("main", v);
    assert_eq!(p.status, 200, "{}", p.text());
    v
}

fn call(c: &Client, name: &str) -> Resp {
    c.post(&format!("{}/call/{}", DB, name), r#"{"args":{"N":1}}"#)
}

// the failing line is 3: `o.amount`; line 2 reads the record, which exists
const P: &str = "subroutine p(n as integer) api\n   o = read(orders, 'O1')\n   print o.amount\n   return\nend\n";
// a caller of p, and one that sets a value before it
const CALLER: &str = "subroutine caller(n as integer) api\n   call p(n)\n   return\nend\n";
// ex11: a bare catch around the call does not take sys.program.broken
const GUARDED: &str = "subroutine guarded(n as integer) api\n   try\n      call p(n)\n   catch\n      print 'caught'\n   end try\n   return\nend\n";
const OTHER: &str = "subroutine other(n as integer) api\n   print 'other ':n\n   return\nend\n";

struct Fx {
    env: Env,
    dev: Client,
    admin: Client,
}

fn fx() -> Fx {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "ORDERS", &[("AMOUNT", "text"), ("STATUS", "text")]);
    assert_eq!(dev.put(&format!("{}/files/ORDERS/records/O1", DB), &[("If-None-Match", "*")], &recn(&[("AMOUNT", "19.99"), ("STATUS", "new")])).status, 201);
    let admin = env.elevated("admin1");
    Fx { env, dev, admin }
}

fn change(c: &Client, body: &str) -> Resp {
    c.post(&format!("{}/catalog/changes", DB), body)
}

fn drop_amount(c: &Client) -> Resp {
    change(c, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#)
}

fn affected(r: &Resp) -> Vec<Json> {
    r.json().arr("affected_programs").unwrap_or_else(|| panic!("affected_programs is always present: {}", r.text())).to_vec()
}

#[test]
fn ex1_a_dropped_field_holds_the_program_and_every_answer_says_so() {
    let f = fx();
    let live = go_live(&f.dev, &[("p", P), ("caller", CALLER), ("guarded", GUARDED), ("other", OTHER)]);
    assert_eq!(call(&f.dev, "p").status, 200, "p runs before the change");
    // the status of the live deployment: always a list, empty now
    let d = f.dev.get(&format!("{}/deployments/{}", DB, live));
    assert_eq!(d.json().arr("catalog_problems").map(|a| a.len()), Some(0), "{}", d.text());
    // an addition answers an empty list, and the catalog says its version
    let r = change(&f.admin, r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":3,"type":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(affected(&r).is_empty(), "{}", r.text());
    // the drop: E5 - `p` is newly held, with the code, the line and (for a person who may read the file) the message
    let r = drop_amount(&f.admin);
    assert_eq!(r.status, 200, "{}", r.text());
    let a = affected(&r);
    assert_eq!(a.len(), 1, "{}", r.text());
    assert_eq!((a[0].str("name"), a[0].str("code"), a[0].num("line"), a[0].boolean("held")), (Some("p"), Some("B0222"), Some(3), Some(true)), "{}", r.text());
    assert!(a[0].str("message").is_some_and(|m| m.contains("amount")), "a person who may read orders sees the message: {}", r.text());
    // E16: the version the change produced, the same on GET /catalog
    let cv = r.json().num("catalog_version").expect("catalog_version on the change's answer");
    assert_eq!(f.dev.get(&format!("{}/catalog", DB)).json().num("catalog_version"), Some(cv));
    // E1: the live deployment's status; E14: GET /programs lists it as held, never as callable
    let d = f.dev.get(&format!("{}/deployments/{}", DB, live));
    let cp = d.json().arr("catalog_problems").unwrap().to_vec();
    assert_eq!(cp.len(), 1, "{}", d.text());
    assert_eq!((cp[0].str("name"), cp[0].str("code"), cp[0].boolean("held")), (Some("p"), Some("B0222"), Some(true)));
    assert!(!d.json().arr("programs").unwrap().iter().any(|p| p.str("name") == Some("p")), "a held program is not in the callable list");
    let l = f.dev.get(&format!("{}/programs", DB)).json();
    let items = l.arr("items").unwrap().to_vec();
    let held = items.iter().find(|p| p.str("name") == Some("p")).expect("listed");
    assert_eq!((held.boolean("held"), held.str("code"), held.boolean("callable")), (Some(true), Some("B0222"), Some(false)));
    assert!(held.get("signature").is_none() && held.get("digest").is_none(), "no signature, no digest to trust: {}", l.to_text());
    // the agent door finds an API subroutine by `api == true` in this very list (`call_subroutine`), so a held program is never offered
    assert!(held.get("api").is_none() && held.get("params").is_none(), "{}", l.to_text());
    // its source is still the developer's to read and correct
    let g = f.dev.get(&format!("{}/programs/p", DB)).json();
    assert_eq!((g.boolean("held"), g.str("code")), (Some(true), Some("B0222")));
    assert!(g.str("source").is_some_and(|s| s.contains("o.amount")), "{}", g.to_text());
    let src = f.dev.get(&format!("{}/programs?source=true", DB)).json();
    assert!(src.arr("items").unwrap().iter().any(|p| p.str("name") == Some("p") && p.str("source").is_some_and(|s| s.contains("o.amount"))));
    // E3 / I7: 409 sys.program.broken, for the program and for its caller alike
    let r = call(&f.dev, "p");
    assert_eq!((r.status, r.code().as_str()), (409, "sys.program.broken"), "{}", r.text());
    assert!(!r.text().contains("amount"), "the answer names no field: {}", r.text());
    // `code` is the problem's own code; the BASIC diagnostic is `diagnostic`, beside the held program's `name`
    let j = r.json();
    assert_eq!((j.str("code"), j.str("diagnostic"), j.str("name")), (Some("sys.program.broken"), Some("B0222"), Some("p")), "{}", r.text());
    let r = call(&f.dev, "caller");
    assert_eq!((r.status, r.code().as_str()), (409, "sys.program.broken"), "{}", r.text());
    // the caller's answer names the HELD program and its diagnostic, and the caller's own program and line
    let j = r.json();
    assert_eq!((j.str("code"), j.str("diagnostic"), j.str("name")), (Some("sys.program.broken"), Some("B0222"), Some("p")), "{}", r.text());
    assert_eq!(j.str("program"), Some("caller"), "{}", r.text());
    assert!(j.num("line").is_some() && j.get("stack").is_some(), "{}", r.text());
    let r = call(&f.dev, "guarded");
    assert_eq!((r.status, r.code().as_str()), (409, "sys.program.broken"), "ex11: a bare catch does not take it: {}", r.text());
    assert_eq!(call(&f.dev, "other").status, 200, "the other programs are untouched");
    // out of the OpenAPI document, which lists only what can be called
    let doc = f.dev.get(&format!("{}/openapi.json", DB)).text();
    assert!(!doc.contains("/call/P") && !doc.contains("/call/p") && doc.contains("/call/OTHER"), "the callable list");
    // registered in /problems
    let pr = f.dev.get("/api/v1/problems").text();
    assert!(pr.contains("sys.program.broken"), "{}", pr);
    // E16: one DATABASE audit entry for the program, with the code, held and the catalog version in its params
    let audit = f.admin.get(&format!("{}/audit?page_size=1000", DB));
    let entries = audit.json().arr("items").unwrap().to_vec();
    let mine: Vec<&Json> = entries.iter().filter(|e| e.str("code") == Some("catalog.program_affected")).collect();
    assert_eq!(mine.len(), 1, "one entry, written at the change path: {}", audit.text());
    let params = mine[0].get("params").unwrap();
    assert_eq!((params.str("program"), params.str("code"), params.boolean("held"), params.num("catalog_version")), (Some("p"), Some("B0222"), Some(true), Some(cv)));
    assert!(!mine[0].to_text().contains("amount"), "the entry holds no message");
    // the later reads rebuild lazily and write no second entry
    let _ = f.dev.get(&format!("{}/programs", DB));
    let again = f.admin.get(&format!("{}/audit?page_size=1000", DB)).json().arr("items").unwrap().iter().filter(|e| e.str("code") == Some("catalog.program_affected")).count();
    assert_eq!(again, 1);
}

#[test]
fn ex2_ex8_defining_it_again_releases_the_program_and_a_deploy_is_still_strict() {
    let f = fx();
    go_live(&f.dev, &[("p", P)]);
    assert_eq!(drop_amount(&f.admin).status, 200);
    assert_eq!(call(&f.dev, "p").status, 409);
    // ex8: a deploy of the program while the field is gone is refused, with B0222, as before
    let r = deploy(&f.dev, &[("p", P)]);
    assert_eq!((r.status, r.code().as_str()), (422, "deploy.compile_errors"), "{}", r.text());
    assert!(r.text().contains("B0222"), "{}", r.text());
    // D7: the field defined again (a position is never given twice) - no deploy step
    let r = change(&f.admin, r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":3,"type":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(affected(&r).is_empty(), "releasing a program is not a new break: {}", r.text());
    assert_eq!(call(&f.dev, "p").status, 200, "released with no deploy step");
}

#[test]
fn ex1_with_the_setting_run_the_program_runs_to_the_line_that_names_what_is_gone() {
    let f = fx();
    // the delivered value is hold, in this profile and every other; the setting is a database setting an administrator changes
    assert_eq!(f.env.sys().db_value("main", "programs.on_catalog_break").to_text(), "hold");
    f.env.sys().set_db_setting("main", "programs.on_catalog_break", "run", "admin1", "local").unwrap();
    go_live(&f.dev, &[("p", P), ("caller", CALLER)]);
    let r = drop_amount(&f.admin);
    let a = affected(&r);
    assert_eq!((a.len(), a[0].boolean("held")), (1, Some(false)), "warned, not held: {}", r.text());
    let r = call(&f.dev, "p");
    assert_eq!((r.status, r.code().as_str()), (422, "field.unknown"), "to the failing line: {}", r.text());
    assert_eq!(r.json().num("line"), Some(3));
    // the setting back to hold: the next load holds it, with no deploy
    f.env.sys().set_db_setting("main", "programs.on_catalog_break", "hold", "admin1", "local").unwrap();
    let r = call(&f.dev, "p");
    assert_eq!((r.status, r.code().as_str()), (409, "sys.program.broken"), "{}", r.text());
}

#[test]
fn e4_the_setting_is_in_the_registry_with_its_warning_and_changes_only_in_admin_mode() {
    let f = fx();
    let r = f.admin.get("/api/v1/system/settings/registry");
    let all = r.text();
    assert!(all.contains("programs.on_catalog_break") && all.contains("partial update"), "{}", all);
    // a developer without admin mode may not change it
    let r = f.dev.patch("/api/v1/dbs/main/settings", &[], r#"{"programs.on_catalog_break":"run"}"#);
    assert_ne!(r.status, 200, "{}", r.text());
    let r = f.admin.patch("/api/v1/dbs/main/settings", &[], r#"{"programs.on_catalog_break":"run"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(f.env.sys().db_value("main", "programs.on_catalog_break").to_text(), "run");
}

#[test]
fn ex10_a_rollback_to_a_version_that_was_live_carries_its_catalog_problems() {
    let f = fx();
    let v1 = go_live(&f.dev, &[("p", P)]);
    let v2 = go_live(&f.dev, &[("other", OTHER)]);
    assert!(v2 > v1);
    assert_eq!(drop_amount(&f.admin).status, 200);
    // promoting v1 (it was live before) is a rollback: promoted as the catalog leaves it, `p` held and listed (E13)
    let r = f.admin.post(&format!("{}/deployments/{}/promote", DB, v1), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    let cp = r.json().arr("catalog_problems").expect("catalog_problems on a rollback's answer").to_vec();
    assert_eq!(cp.len(), 1, "{}", r.text());
    assert_eq!((cp[0].str("name"), cp[0].str("code"), cp[0].boolean("held")), (Some("p"), Some("B0222"), Some(true)));
    assert_eq!(call(&f.dev, "p").status, 409);
}

#[test]
fn ex6_ex7_a_file_made_with_the_name_of_a_variable_warns_and_never_holds() {
    let f = fx();
    go_live(&f.dev, &[("q", "subroutine q(n as integer) api\n   score = n + 1\n   print score\n   return\nend\n")]);
    let r = f.admin.post(&format!("{}/files", DB), r#"{"name":"SCORE"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let a = affected(&r);
    assert_eq!(a.len(), 1, "{}", r.text());
    assert_eq!((a[0].str("code"), a[0].boolean("held")), (Some("B0228"), Some(false)));
    // E2: the program answers normally, the variable is still the variable
    let r = call(&f.dev, "q");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("output"), Some("2\n"));
}

#[test]
fn e17_a_drop_while_no_live_program_names_the_field_answers_an_empty_list() {
    let f = fx();
    go_live(&f.dev, &[("other", OTHER)]);
    let r = drop_amount(&f.admin);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(affected(&r).is_empty(), "{}", r.text());
    // and with nothing deployed at all
    let g = fx();
    let r = drop_amount(&g.admin);
    assert!(affected(&r).is_empty(), "{}", r.text());
}

#[test]
fn ex12_a_person_without_read_on_the_file_sees_the_code_and_the_line_only() {
    let f = fx();
    let live = go_live(&f.dev, &[("p", P)]);
    let mut g = Grant::new(Level::Developer);
    g.files.insert("ORDERS".into(), Rights::NONE);
    f.env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
    let blind = f.env.token_client("dev2", Level::Developer);
    assert_eq!(drop_amount(&f.admin).status, 200);
    for who in [&blind, &f.dev] {
        let d = who.get(&format!("{}/deployments/{}", DB, live));
        assert_eq!(d.status, 200, "{}", d.text());
        let cp = d.json().arr("catalog_problems").unwrap().to_vec();
        assert_eq!((cp[0].str("code"), cp[0].num("line")), (Some("B0222"), Some(3)));
        let sees = cp[0].get("message").is_some();
        assert_eq!(sees, std::ptr::eq(who, &f.dev), "only the person who may read orders gets the message: {}", d.text());
        if !sees {
            assert!(!d.text().contains("amount") && !d.text().to_lowercase().contains("orders has no field"), "{}", d.text());
        }
    }
    // and the list of GET /programs: the same
    let l = blind.get(&format!("{}/programs", DB)).text();
    assert!(!l.contains("has no field") && !l.contains("amount"), "{}", l);
}
