// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-a over HTTP: the grant's preview and the refusal of a change that takes rights away, named roles (ETags, presets, in use), the
//! word form, and the refusals leaving one audit entry.

mod common;

use auth::jx::Get;
use common::*;

const GRANT: &str = "/api/v1/system/users/user1/grants/main";

#[test]
fn a_grant_that_takes_rights_away_is_previewed_refused_and_then_allowed_when_said() {
    let env = Env::new();
    let a = env.elevated("admin1");
    // a wide grant first (the delivered user), then one that names a file: that loses every other file
    let r = a.put(GRANT, &[], r#"{"role":"user","files":{}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // X1, X2: what a door wrote shows both defaults and its roles, `[]` when none
    let stored = a.get(GRANT).text();
    assert!(stored.contains("\"roles\":[]") && stored.contains("default_files") && stored.contains("default_programs"), "{}", stored);
    let old_narrow = r#"{"role":"user","files":{"F":["read"]}}"#;
    // C45: a body of today's members replaces as today, with no allow_lost; the loss is said in a header and the body is today's
    let o = a.put(&format!("{}?preview=true", GRANT), &[], old_narrow);
    assert_eq!(o.status, 200, "{}", o.text());
    let r = a.put(GRANT, &[], old_narrow);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.header("webmv-rights-lost"), Some("true"));
    assert_eq!(r.text(), r#"{"role":"user","files":{"F":["read"]},"decrypt":{},"os":false}"#);
    // C46: nothing lost, no header
    let wide = a.put(GRANT, &[], r#"{"role":"user","files":{}}"#);
    assert_eq!(wide.status, 200, "back to wide");
    assert_eq!(wide.header("webmv-rights-lost"), None);
    // a body with any new member follows X5
    let narrow = r#"{"role":"user","files":{"F":["read"]},"roles":[]}"#;
    let p = a.put(&format!("{}?preview=true", GRANT), &[], narrow);
    assert_eq!(p.status, 200, "{}", p.text());
    assert!(!matches!(p.json().get("lost"), Some(text::json::Json::Arr(v)) if v.is_empty()), "{}", p.text());
    // the preview wrote nothing
    assert_eq!(a.get(GRANT).json().get("files").map(|f| f.to_text()), Some("{}".to_string()), "{}", a.get(GRANT).text());
    let r = a.put(GRANT, &[], narrow);
    assert_eq!((r.status, r.code()), (409, "rights.would_lose".to_string()), "{}", r.text());
    let r = a.put(GRANT, &[], r#"{"role":"user","files":{"F":["read"]},"allow_lost":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
}

#[test]
fn a_role_has_an_etag_a_preset_is_never_changed_and_a_role_in_use_is_not_removed() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let l = a.get("/api/v1/system/roles");
    assert_eq!(l.status, 200, "{}", l.text());
    assert!(l.text().contains("read_only") && l.text().contains("read_write") && l.text().contains("developer"), "{}", l.text());
    let r = a.post("/api/v1/system/roles", r#"{"name":"clerk","level":"user","files":{"F":["read"]}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let tag = r.header("etag").map(str::to_string).or_else(|| r.json().str("etag").map(str::to_string)).expect("an ETag");
    // a second of the name is refused; a preset cannot be removed
    assert_eq!(a.post("/api/v1/system/roles", r#"{"name":"clerk","level":"user"}"#).status, 409);
    assert_eq!(a.delete("/api/v1/system/roles/read_only", &[("If-Match", "\"x\"")]).status, 409);
    // If-Match is required (428), and a stale one is refused (412)
    assert_eq!(a.delete("/api/v1/system/roles/clerk", &[]).status, 428);
    assert_eq!(a.delete("/api/v1/system/roles/clerk", &[("If-Match", "\"stale\"")]).status, 412);
    // held: not removed
    let g = a.put(GRANT, &[], r#"{"role":"user","files":{},"default_files":[],"default_programs":[],"roles":["clerk"],"allow_lost":true}"#);
    assert_eq!(g.status, 200, "{}", g.text());
    let d = a.delete("/api/v1/system/roles/clerk", &[("If-Match", &tag)]);
    assert_eq!((d.status, d.code()), (409, "role.in_use".to_string()), "{}", d.text());
    // what the person holds, with where it came from
    let e = a.get("/api/v1/system/users/user1/rights?db=main");
    assert_eq!(e.status, 200, "{}", e.text());
    assert!(e.text().contains("role clerk"), "{}", e.text());
    // let go of the role: removing it now answers 200
    assert_eq!(a.put(GRANT, &[], r#"{"role":"user","files":{},"default_files":[],"default_programs":[],"roles":[],"allow_lost":true}"#).status, 200);
    let d = a.delete("/api/v1/system/roles/clerk", &[("If-Match", &tag)]);
    assert_eq!(d.status, 200, "{}", d.text());
}

#[test]
fn a_sentence_is_previewed_with_a_digest_and_applied_only_with_that_digest() {
    let env = Env::new();
    let a = env.elevated("admin1");
    env.sys().set_grant("user1", "main", None, "test").unwrap();
    let say = "/api/v1/system/rights/say";
    let p = a.post(say, r#"{"say":"grant read_only on main to user1"}"#);
    assert_eq!(p.status, 200, "{}", p.text());
    let digest = p.json().str("digest").unwrap().to_string();
    assert!(p.text().contains("\"request\""), "{}", p.text());
    let r = a.post(say, r#"{"say":"grant read_only on main to user1","apply":true,"digest":"nope"}"#);
    assert_eq!((r.status, r.code()), (409, "rights.preview_stale".to_string()), "{}", r.text());
    let r = a.post(say, &format!(r#"{{"say":"grant read_only on main to user1","apply":true,"digest":"{}"}}"#, digest));
    assert_eq!(r.status, 200, "{}", r.text());
    let u = env.sys().user("user1").unwrap().unwrap();
    assert_eq!(u.grants.get("main").unwrap().preset(), "read_only");
    // an unknown sentence is a 422 naming the word
    let r = a.post(say, r#"{"say":"hand over everything to user1"}"#);
    assert_eq!((r.status, r.code()), (422, "rights.say_unknown".to_string()), "{}", r.text());
}

#[test]
fn a_preview_marks_a_file_named_with_no_rights_that_a_role_gives_rights_on_as_overridden_by_the_role() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let mut g = auth::Grant::new(auth::Level::User);
    g.files.insert("ORDERS".into(), auth::Rights::NONE);
    env.sys().set_grant("user1", "main", Some(g.made_explicit()), "test").unwrap();
    assert_eq!(a.post("/api/v1/system/roles", r#"{"name":"zord","level":"user","files":{"ORDERS":["read"]}}"#).status, 201);
    // by sentence
    let p = a.post("/api/v1/system/rights/say", r#"{"say":"grant zord on main to user1"}"#);
    assert_eq!(p.status, 200, "{}", p.text());
    assert!(p.text().contains(r#""overridden_by":[{"file":"ORDERS","role":"zord"}]"#), "{}", p.text());
    // applied, the one grant.changed entry says the same (C43)
    let digest = p.json().str("digest").unwrap().to_string();
    let r = a.post("/api/v1/system/rights/say", &format!(r#"{{"say":"grant zord on main to user1","apply":true,"digest":"{}"}}"#, digest));
    assert_eq!(r.status, 200, "{}", r.text());
    let changed: Vec<String> = env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter_map(|(_, e)| e.after.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())).filter(|t| t.contains("grant.changed") && t.contains("said")).collect();
    assert_eq!(changed.len(), 1, "{:?}", changed);
    assert!(changed[0].contains(r#""overridden_by":[{"file":"ORDERS","role":"zord"}]"#), "{}", changed[0]);
    // and by the grant itself
    let body = r#"{"role":"user","files":{"ORDERS":[]},"default_files":[],"default_programs":["read","create","update","delete","run"],"roles":["zord"]}"#;
    let p = a.put(&format!("{}?preview=true", GRANT), &[], body);
    assert_eq!(p.status, 200, "{}", p.text());
    assert!(p.text().contains(r#""overridden_by":[{"file":"ORDERS","role":"zord"}]"#), "{}", p.text());
}

fn signed(env: &Env, user: &str) -> Client {
    let mut c = env.client();
    c.sign_in_fully(user);
    c
}

#[test]
fn the_revoke_the_wide_and_the_self_widening_refusals_each_have_their_code() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let dev = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(make_file(&dev, "F", "").status, 201);
    // X3: user1 holds every right on every file; taking one away on one file would lose more than it names
    assert_eq!(a.put(GRANT, &[], r#"{"role":"user","files":{}}"#).status, 200);
    let r = a.post("/api/v1/system/rights/say", r#"{"say":"revoke update on F in main from user1"}"#);
    assert_eq!((r.status, r.code()), (409, "rights.revoke_too_wide".to_string()), "{}", r.text());
    // X5 / Y5 as authz-b2 F12 changes it (deliberately): rights on files made later beside a named file are no longer refused;
    // a wide give (decrypt, os, the admin role) is the one that needs admin_grants_admin and a step-up
    let r = a.put(GRANT, &[], r#"{"role":"user","files":{"F":["read"]},"default_files":["read"],"default_programs":[],"allow_lost":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // X8: a person never widens a role they hold; a widening of a role in use needs its name
    assert_eq!(a.post("/api/v1/system/roles", r#"{"name":"clerk","level":"user","files":{"F":["read"]}}"#).status, 201);
    let tag = a.get("/api/v1/system/roles").json();
    let etag = match tag.get("items") {
        Some(text::json::Json::Arr(v)) => v.iter().find(|x| x.str("name") == Some("clerk")).and_then(|x| x.str("etag").map(str::to_string)).unwrap(),
        _ => panic!("{}", tag.to_text()),
    };
    let held = r#"{"role":"user","files":{},"default_files":[],"default_programs":[],"roles":["clerk"],"allow_lost":true}"#;
    assert_eq!(a.put("/api/v1/system/users/admin1/grants/main", &[], &held.replace("\"role\":\"user\"", "\"role\":\"developer\"")).status, 200);
    assert_eq!(a.put(GRANT, &[], held).status, 200);
    let wider = r#"{"name":"clerk","level":"user","files":{"F":["read","update"]}}"#;
    let r = a.put("/api/v1/system/roles/clerk", &[("If-Match", &etag)], wider);
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    let b = env.elevated("admin2");
    let r = b.put("/api/v1/system/roles/clerk", &[("If-Match", &etag)], wider);
    assert_eq!((r.status, r.code()), (422, "rights.confirm".to_string()), "{}", r.text());
    let confirmed = r#"{"name":"clerk","level":"user","files":{"F":["read","update"]},"confirm_name":"clerk"}"#;
    let r = b.put("/api/v1/system/roles/clerk", &[("If-Match", &etag)], confirmed);
    assert_eq!(r.status, 200, "{}", r.text());
}

#[test]
fn a_refusal_by_the_gate_is_one_entry_in_the_trail_of_its_scope_and_a_get_is_audited_too() {
    let env = Env::new();
    let c = signed(&env, "dev1");
    let system_entries = |env: &Env| env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("\"what\":\"GET listRoles\""))).count();
    let before = system_entries(&env);
    assert_eq!(c.get("/api/v1/system/roles").status, 403);
    assert_eq!(system_entries(&env), before + 1);
    let main = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    let in_db = || main.db.journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("\"what\":\"POST createDbRole\"")) && e.outcome == journal::audit::Outcome::Denied).count();
    let before = in_db();
    assert_eq!(c.post("/api/v1/dbs/main/roles", r#"{"name":"x","level":"user"}"#).status, 403);
    assert_eq!(in_db(), before + 1);
    // C38: the entry as the audit viewer shows it has all thirteen members, file null, and the refusal's code
    let a = env.elevated("admin1");
    let shown = a.get("/api/v1/dbs/main/audit?limit=500").json();
    let items = match shown.get("items") {
        Some(text::json::Json::Arr(v)) => v.clone(),
        _ => panic!("{}", shown.to_text()),
    };
    let e = items.iter().find(|x| x.to_text().contains("POST createDbRole")).unwrap_or_else(|| panic!("{}", shown.to_text()));
    for k in ["seq", "at", "actor", "client", "session", "action", "outcome", "code", "detail", "params", "file", "id", "fields"] {
        assert!(e.get(k).is_some(), "member {} missing: {}", k, e.to_text());
    }
    assert_eq!((e.str("outcome"), e.str("code"), e.get("file")), (Some("denied"), Some("permission.denied"), Some(&text::json::Json::Null)), "{}", e.to_text());
}

#[test]
fn a_job_asks_the_run_right_when_it_is_made_when_it_runs_and_of_the_person_who_runs_it_and_a_refused_run_is_recorded_once() {
    let env = Env::promoting();
    let dev = signed(&env, "dev1");
    let r = dev.post("/api/v1/dbs/main/deployments", r#"{"programs":{"pj":"stop\n"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let narrowed = |user: &str| {
        let mut g = auth::Grant::new(auth::Level::Developer).made_explicit();
        g.files.insert("pj".into(), auth::Rights::NONE);
        env.sys().set_grant(user, "main", Some(g), "test").unwrap();
    };
    // made: a person without the right on the program cannot define the job
    narrowed("dev2");
    let dev2 = signed(&env, "dev2");
    let r = dev2.post("/api/v1/dbs/main/jobs", r#"{"id":"j2","program":"pj"}"#);
    assert_eq!(r.status, 403, "{}", r.text());
    // one who holds it can; the job is theirs
    assert_eq!(dev.post("/api/v1/dbs/main/jobs", r#"{"id":"j1","program":"pj"}"#).status, 201);
    let runs = |c: &Client| c.get("/api/v1/dbs/main/jobs/j1/runs").json();
    // the run by hand of a caller without the right: 403
    let r = dev2.post("/api/v1/dbs/main/jobs/j1/run", "{}");
    assert_eq!(r.status, 403, "{}", r.text());
    // the owner loses the right: the run is refused, recorded once as an error, and not retried (409 for the caller)
    narrowed("dev1");
    let admin = env.elevated("admin1");
    let r = admin.post("/api/v1/dbs/main/jobs/j1/run", "{}");
    assert_eq!((r.status, r.code()), (409, "job.cannot_run".to_string()), "{}", r.text());
    let list = runs(&admin);
    let items = match list.get("items") {
        Some(text::json::Json::Arr(v)) => v.clone(),
        _ => panic!("{}", list.to_text()),
    };
    assert_eq!(items.len(), 1, "{}", list.to_text());
    assert_eq!(items[0].str("status"), Some("error"));
    assert!(items[0].to_text().contains("sys.permission.denied"), "{}", items[0].to_text());
    // the async path asks BEFORE the 202 (C35), and records one more run
    let r = admin.send("POST", "/api/v1/dbs/main/jobs/j1/run", &[("Prefer", "respond-async")], Some("{}"));
    assert_eq!((r.status, r.code()), (409, "job.cannot_run".to_string()), "{}", r.text());
    let n = match runs(&admin).get("items") {
        Some(text::json::Json::Arr(v)) => v.len(),
        _ => 0,
    };
    assert_eq!(n, 2);
    // the health list names the job, and the job list marks it
    let h = admin.get("/api/v1/system/health");
    assert!(h.text().contains("job.run_right_missing") && h.text().contains("\"job\":\"j1\""), "{}", h.text());
    assert!(admin.get("/api/v1/dbs/main/jobs").text().contains("\"run_right_missing\":true"));
}

#[test]
fn a_refused_change_leaves_one_audit_entry_and_a_preview_leaves_none() {
    let env = Env::new();
    let a = env.elevated("admin1");
    assert_eq!(a.put(GRANT, &[], r#"{"role":"user","files":{}}"#).status, 200);
    let count = |env: &Env| env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("rights.would_lose"))).count();
    let before = count(&env);
    assert_eq!(a.put(&format!("{}?preview=true", GRANT), &[], r#"{"role":"user","files":{"F":["read"]}}"#).status, 200);
    assert_eq!(count(&env), before, "a preview writes none");
    assert_eq!(a.put(GRANT, &[], r#"{"role":"user","files":{"F":["read"]},"roles":[]}"#).status, 409);
    assert_eq!(count(&env), before + 1, "a refusal writes one");
}
