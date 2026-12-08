// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-50 S10 over HTTP: a version promoted before the allow list of a `safe function` holds a function only the new rules refuse.  After
//! the upgrade (a restart: the stored source is the older binary's) the deployment is rebuilt with B0282, GET /programs lists it in its
//! `problems`, and ONE coded DATABASE audit entry (`programs.legacy_safe`) is written for the program - still one after another restart.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use store::ks::PROGRAMS;
use store::Batch;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

const CLEAN: &str = "subroutine p(n as integer) api\n   print n\n   return\nend\n";
// what the checker of before df50 let by: a safe function calling a plain one
const OLD: &str = "subroutine p(n as integer) api\n   print vat(n)\n   return\nsafe function vat(n)\n   return twice(n)\nend function\nfunction twice(n)\n   return n * 2\nend function\n";

fn legacy_entries(c: &Client) -> Vec<Json> {
    let r = c.get(&format!("{}/audit?page_size=1000", DB));
    assert_eq!(r.status, 200, "{}", r.text());
    r.json().arr("items").unwrap().iter().filter(|e| e.str("code") == Some("programs.legacy_safe")).cloned().collect()
}

#[test]
fn a_version_promoted_before_the_allow_list_is_listed_and_audited_once_even_after_a_restart() {
    let mut env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{\"p\":{}}}}}", esc(CLEAN)));
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json().num("version").unwrap();
    assert_eq!(dev.promote_as_dev1("main", v).status, 200);
    // the upgrade: the stored source is what an older binary made
    env.stop();
    {
        let db = db::Database::open(&env.dir.join("main"), &env.master).unwrap();
        let mut b = Batch::new();
        b.put(PROGRAMS, format!("v/{:08}/src/p", v).as_bytes(), OLD.as_bytes());
        db.commit(b, &[]).unwrap();
    }
    env.restart();
    let admin = env.elevated("admin1");
    let list = dev.get(&format!("{}/programs", DB));
    assert_eq!(list.status, 200, "{}", list.text());
    assert!(list.text().contains("B0282"), "listed with the program's problems: {}", list.text());
    // one DATABASE audit entry, coded: the program, the code and the version in its params
    let e = legacy_entries(&admin);
    assert_eq!(e.len(), 1, "{:?}", e.iter().map(|x| x.to_text()).collect::<Vec<_>>());
    let params = e[0].get("params").unwrap();
    assert_eq!((params.str("program"), params.str("code"), params.num("version")), (Some("p"), Some("B0282"), Some(v)));
    // another restart tells nothing again
    env.restart();
    let _ = dev.get(&format!("{}/programs", DB));
    env.stop();
    let db = db::Database::open(&env.dir.join("main"), &env.master).unwrap();
    let told = db.journals().audit.entries(0, 100_000).unwrap().iter().filter(|e| e.1.after.as_ref().is_some_and(|a| String::from_utf8_lossy(a).contains("programs.legacy_safe"))).count();
    assert_eq!(told, 1, "still one entry after another restart");
}
