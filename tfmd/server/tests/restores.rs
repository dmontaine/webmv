// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Backups, stage 3, through the API of a running server: prepare a restore, swap it in while the server holds the
//! database open (its handles are closed and the next request opens the restored database), the refusals of the two
//! routes in their order, and what a person cannot do (the system database, a token, an agent).

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use text::json::Json;

const R: &str = "/api/v1/system/restores";
const FILES: &str = "/api/v1/dbs/main/files";

fn jstr(s: &str) -> String {
    Json::Str(s.to_string()).to_text()
}

fn put(d: &Client, id: &str, name: &str) {
    let b = format!("{{\"fields\":{{\"NAME\":{}}}}}", jstr(name));
    let r = d.put(&format!("{}/c/records/{}", FILES, id), &[("If-None-Match", "*")], &b);
    assert_eq!(r.status, 201, "{}", r.text());
}

fn exists(d: &Client, id: &str) -> bool {
    d.get(&format!("{}/c/records/{}", FILES, id)).status == 200
}

fn setup(env: &Env) -> Client {
    let dev = env.token_client("dev1", Level::Developer);
    let r = dev.post(FILES, "{\"name\":\"c\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    let b = "{\"op\":\"define_field\",\"file\":\"c\",\"name\":\"NAME\",\"pos\":1,\"type\":\"text\"}";
    assert_eq!(dev.post("/api/v1/dbs/main/catalog/changes", b).status, 200);
    dev
}

fn main_status(admin: &Client) -> Json {
    let st = admin.get("/api/v1/system/backups/status").json();
    match st.get("databases") {
        Some(Json::Arr(a)) => a.iter().find(|d| d.str("db") == Some("main")).cloned().unwrap(),
        _ => panic!("{}", st.to_text()),
    }
}

#[test]
fn a_restore_is_prepared_and_swapped_in_under_a_running_server_and_the_next_request_sees_the_restored_database() {
    let env = Env::new();
    let dev = setup(&env);
    for i in 0..3 {
        put(&dev, &format!("a{}", i), "kept");
    }
    let admin = env.elevated("admin1");
    let made = admin.post("/api/v1/system/backups", r#"{"databases":["main"]}"#);
    assert_eq!(made.status, 201, "{}", made.text());
    let stamp = match made.json().get("items") {
        Some(Json::Arr(a)) => a[0].str("stamp").unwrap().to_string(),
        _ => panic!("{}", made.text()),
    };
    for i in 0..4 {
        put(&dev, &format!("b{}", i), "lost");
    }
    assert!(exists(&dev, "b3"));
    // prepare to the backup: the answer says what is restored and what is lost; nothing of main changes yet
    let p = admin.post(R, &format!("{{\"db\":\"main\",\"backup\":\"{}\"}}", stamp));
    assert_eq!(p.status, 201, "{}", p.text());
    let pj = p.json();
    assert_eq!((pj.str("state"), pj.str("backup"), pj.str("db")), (Some("prepared"), Some(stamp.as_str()), Some("main")));
    assert!(pj.num("lost_after").unwrap() >= 4, "{}", p.text());
    let id = pj.str("restore_id").unwrap().to_string();
    assert!(exists(&dev, "b3"));
    // the status shows the prepared copy; a second prepare replaces it and says which
    assert_eq!(main_status(&admin).get("prepared").unwrap().str("restore_id"), Some(id.as_str()));
    let p2 = admin.post(R, &format!("{{\"db\":\"main\",\"backup\":\"{}\"}}", stamp));
    assert_eq!(p2.status, 201);
    assert_eq!(p2.json().str("replaced"), Some(id.as_str()));
    let id2 = p2.json().str("restore_id").unwrap().to_string();
    // the replaced id is gone: 410 restore.replaced, not 404; an unknown one is 404
    let r = admin.post(&format!("{}/{}/swap", R, id), r#"{"db":"main"}"#);
    assert_eq!((r.status, r.code().as_str()), (410, "restore.replaced"), "{}", r.text());
    let r = admin.post(&format!("{}/{}/swap", R, "f".repeat(32)), r#"{"db":"main"}"#);
    assert_eq!((r.status, r.code().as_str()), (404, "restore.not_found"), "{}", r.text());
    // swap: the database answers as it was at the backup, through the same running server
    let s = admin.post(&format!("{}/{}/swap", R, id2), r#"{"db":"main"}"#);
    assert_eq!(s.status, 200, "{}", s.text());
    let sj = s.json();
    assert_eq!((sj.str("state"), sj.str("db")), (Some("swapped"), Some("main")));
    assert!(sj.str("kept").unwrap().starts_with("main.before-restore-"));
    assert!(env.dir.join(sj.str("kept").unwrap()).is_dir());
    assert!(sj.str("line_base").is_some(), "{}", s.text());
    // the restored database starts quiet: API tokens are off in it until an administrator turns them back on
    let probe = dev.get(&format!("{}/c/records/a0", FILES));
    assert_eq!((probe.status, probe.json().str("gate")), (403, Some("api_enabled")), "{}", probe.text());
    env.sys().set_db_setting("main", "api_enabled", "true", "test", "local").unwrap();
    assert!(exists(&dev, "a0") && exists(&dev, "a2"), "the restored records are there");
    assert!(!exists(&dev, "b0") && !exists(&dev, "b3"), "the records after the backup are not");
    // the server keeps working on the restored database: a write, and a read of it
    put(&dev, "c1", "after");
    assert!(exists(&dev, "c1"));
    // the audit of main holds the fork
    let a = admin.get("/api/v1/dbs/main/audit?page_size=200").text();
    assert!(a.contains("backup.restore_fork"), "{}", a);
    // the used id is gone
    let again = admin.post(&format!("{}/{}/swap", R, id2), r#"{"db":"main"}"#);
    assert_eq!(again.status, 404, "{}", again.text());
    // the new line is shown; the database starts quiet (jobs paused) and the status says so
    let main = main_status(&admin);
    assert_eq!(main.num("line"), Some(1));
    assert!(main.to_text().contains("restored_quiet"), "{}", main.to_text());
    assert_eq!(env.sys().db_value("main", "jobs_paused").as_bool(), Some(true));
    // the system audit has the whole story
    let sa = admin.get("/api/v1/system/audit?page_size=200").text();
    for w in ["backup.restore_prepared", "backup.restore_replaced", "backup.restore_swapped", "backup.restore_refused"] {
        assert!(sa.contains(w), "{} missing: {}", w, sa);
    }
}

#[test]
fn the_restore_routes_check_the_caller_then_the_gates_then_the_input_then_the_state() {
    let env = Env::new();
    let _ = setup(&env);
    let admin = env.elevated("admin1");
    // not signed in, a developer, a token, an admin out of admin mode
    assert_eq!(env.client().post(R, r#"{"db":"main","latest":true}"#).status, 401);
    let mut dev = env.client();
    dev.sign_in_fully("dev1");
    let r = dev.post(R, r#"{"db":"main","latest":true}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "role"));
    let tok = env.token_client("dev1", Level::Developer);
    let r = tok.post(R, r#"{"db":"main","latest":true}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "role"));
    let r = tok.post(&format!("{}/{}/swap", R, "0".repeat(32)), r#"{"db":"main"}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "role"));
    let mut plain = env.client();
    plain.sign_in_fully("admin2");
    let r = plain.post(R, r#"{"db":"main","latest":true}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "admin_mode"));
    let r = plain.post(&format!("{}/{}/swap", R, "0".repeat(32)), r#"{"db":"main"}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "admin_mode"));
    // the system database is the machine's: decided before the rest of the body and before the id is looked up
    for body in [r#"{"db":"system","latest":true}"#, r#"{"db":"system","before":"x"}"#, r#"{"db":"system"}"#] {
        let r = admin.post(R, body);
        assert_eq!((r.status, r.reason().as_str()), (403, "machine"), "{}", r.text());
    }
    let r = admin.post(&format!("{}/{}/swap", R, "0".repeat(32)), r#"{"db":"system"}"#);
    assert_eq!((r.status, r.reason().as_str()), (403, "machine"), "{}", r.text());
    // input: every member checked, nothing a path, exactly one mode
    for bad in [
        r#"{"db":"main"}"#,
        r#"{"db":"main","latest":true,"before":3}"#,
        r#"{"db":"main","latest":false}"#,
        r#"{"db":"main","before":"x"}"#,
        r#"{"db":"main","before":-1}"#,
        r#"{"db":"main","backup":"yesterday"}"#,
        r#"{"db":"main","to":5}"#,
        r#"{"db":"main","latest":true,"from":"/tmp"}"#,
        r#"{"db":"main","latest":true,"out":"/tmp/x"}"#,
        r#"{"db":"../x","latest":true}"#,
        r#"{"latest":true}"#,
        r#"{"db":"main","latest":true,"as":"x.prepared"}"#,
        r#"{"db":"main","latest":true,"as":"x.before-restore-20250101-000000"}"#,
        r#"{"db":"main","latest":true,"as":"../etc"}"#,
        r#"{"db":"main","to":"next tuesday"}"#,
        "[]",
    ] {
        let r = admin.post(R, bad);
        assert_eq!((r.status, r.code().as_str()), (400, "request.invalid"), "{}: {}", bad, r.text());
    }
    assert!(!env.dir.join("main.prepared").exists());
    // swap's body: an unknown member, no db, a wrong type
    let swap0 = format!("{}/{}/swap", R, "0".repeat(32));
    for bad in [r#"{"db":"main","from":"/tmp"}"#, r#"{}"#, r#"{"db":"main","exactly":"yes"}"#] {
        let r = admin.post(&swap0, bad);
        assert_eq!((r.status, r.code().as_str()), (400, "request.invalid"), "{}: {}", bad, r.text());
    }
    // state: a database that does not exist, a prepared copy of another database
    let r = admin.post(R, r#"{"db":"nonesuch","latest":true}"#);
    assert_eq!((r.status, r.code().as_str()), (404, "backup.not_found"), "{}", r.text());
    let made = admin.post("/api/v1/system/backups", r#"{"databases":["main"]}"#);
    assert_eq!(made.status, 201);
    let p = admin.post(R, r#"{"db":"main","latest":true}"#);
    assert_eq!(p.status, 201, "{}", p.text());
    let id = p.json().str("restore_id").unwrap().to_string();
    let r = admin.post(&format!("{}/{}/swap", R, id), r#"{"db":"other"}"#);
    assert_eq!((r.status, r.code().as_str()), (404, "restore.not_found"), "{}", r.text());
    // a copy `as` an existing database is 409 db.exists; one `as` a new name is a database of its own
    let r = admin.post(R, r#"{"db":"main","latest":true,"as":"other"}"#);
    assert_eq!((r.status, r.code().as_str()), (409, "db.exists"), "{}", r.text());
    let c = admin.post(R, r#"{"db":"main","latest":true,"as":"copy"}"#);
    assert_eq!(c.status, 201, "{}", c.text());
    let cj = c.json();
    assert_eq!((cj.str("state"), cj.str("as")), (Some("copied"), Some("copy")));
    assert!(matches!(cj.get("restore_id"), Some(Json::Null)) && matches!(cj.get("expires_at"), Some(Json::Null)));
    assert!(env.dir.join("copy.wmv").is_file());
    // it starts quiet
    assert_eq!(env.sys().db_value("copy", "jobs_paused").as_bool(), Some(true));
}

#[test]
fn a_time_in_the_future_or_before_every_backup_is_422_and_names_the_oldest_backup() {
    let env = Env::new();
    let _ = setup(&env);
    let admin = env.elevated("admin1");
    assert_eq!(admin.post("/api/v1/system/backups", r#"{"databases":["main"]}"#).status, 201);
    let r = admin.post(R, r#"{"db":"main","to":"2999-01-01T00:00:00Z"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "restore.time_range"), "{}", r.text());
    let r = admin.post(R, r#"{"db":"main","to":"2001-01-01T00:00:00Z"}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "restore.time_range"), "{}", r.text());
    assert!(r.text().contains("oldest"), "{}", r.text());
    let r = admin.post(R, r#"{"db":"main","before":0}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "restore.time_range"), "{}", r.text());
}
