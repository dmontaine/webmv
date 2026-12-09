// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-b1 over HTTP and the command line: the admin role as twelve privileges.  The upgrade (a full administrator answers as before),
//! the privilege routes (ETag, If-Match, preview, no self-widening), what a partial administrator reaches (the door map, the refusal
//! `privilege`), the credentials of privileged people, the last-holder guard, loosening and data leaving, and the sentences.

mod common;

use auth::jx::Get;
use auth::{AdminPrivilege as P, AdminSet};
use common::*;
use server::local::{self, Answer, SendError};
use std::sync::Once;
use text::json::Json;

const PRIV: &str = "/api/v1/system/users";

/// A person who holds exactly `set`, with an admin password and a second factor (so they can enter admin mode).
fn partial(env: &Env, name: &str, set: &[P]) {
    let sys = env.sys();
    sys.add_user(name, "", PW, false, false, "test").unwrap();
    sys.set_admin_privileges(name, AdminSet::of(set), "test", "local", "local", None).unwrap();
    sys.set_totp(name, &secret_of(name), "test").unwrap();
    sys.set_admin_password(name, ADMIN_PW, "test").unwrap();
}

/// The privilege a refusal names, read from its detail (the problem has no `privilege` member, C21): a name, or `all`.
fn needs(r: &Resp) -> Option<&'static str> {
    let d = r.json().str("detail")?.to_string();
    let name = if d.contains("every admin privilege") { "all".to_string() } else { d.strip_prefix("This needs the admin privilege ")?.trim_end_matches('.').to_string() };
    Some(Box::leak(name.into_boxed_str()))
}

fn put_set(c: &Client, user: &str, names: &str) -> Resp {
    let path = format!("{}/{}/admin-privileges", PRIV, user);
    let tag = c.get(&path).header("etag").unwrap_or("\"none\"").to_string();
    c.put(&path, &[("If-Match", &tag)], &format!("{{\"privileges\":[{}]}}", names))
}

/// authz-b2 F7: the member that spends the person's next second-factor code (elevation used this step's; the next is the one step-up of the
/// minute) - a wide give through the API asks for it.
fn step_up(name: &str) -> String {
    format!("\"step_up\":{{\"code\":\"{}\"}}", code_at(name, 1))
}

/// As `put_set`, with the step-up of `by`.
fn put_set_su(c: &Client, by: &str, user: &str, names: &str) -> Resp {
    let path = format!("{}/{}/admin-privileges", PRIV, user);
    let tag = c.get(&path).header("etag").unwrap_or("\"none\"").to_string();
    c.put(&path, &[("If-Match", &tag)], &format!("{{\"privileges\":[{}],{}}}", names, step_up(by)))
}

fn names_of(r: &Resp) -> Vec<String> {
    match r.json().get("privileges") {
        Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect(),
        _ => panic!("no privileges in {}", r.text()),
    }
}

#[test]
fn a_full_administrator_holds_all_twelve_and_the_lists_say_so() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let r = a.get(&format!("{}/admin1/admin-privileges", PRIV));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(names_of(&r).len(), 12);
    assert_eq!(r.json().str("preset"), Some("full_admin"));
    assert!(r.header("etag").is_some());
    // the user list and the session answer carry the member beside `admin` / `role`
    let l = a.get(PRIV);
    assert!(l.text().contains("\"admin_privileges\":[\"admin_grants_admin\",\"agents_admin\",\"audit_read\""), "{}", l.text());
    assert!(a.get("/api/v1/system/session/access").text().contains("\"admin_privileges\""), "{}", a.get("/api/v1/system/session/access").text());
    // an ordinary person's set is empty, and the old role forms still answer
    assert_eq!(names_of(&a.get(&format!("{}/user1/admin-privileges", PRIV))).len(), 0);
    let r = a.patch(&format!("{}/user1", PRIV), &[], &format!(r#"{{"role":"admin",{}}}"#, step_up("admin1")));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(env.sys().user("user1").unwrap().unwrap().admin_privileges, AdminSet::FULL);
    let r = a.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"none"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(env.sys().user("user1").unwrap().unwrap().admin_privileges.is_empty());
}

#[test]
fn an_auditor_reads_the_audit_and_is_refused_by_privilege_everywhere_else() {
    let env = Env::new();
    let a = env.elevated("admin1");
    env.sys().add_user("pat", "", PW, false, false, "test").unwrap();
    env.sys().set_totp("pat", &secret_of("pat"), "test").unwrap();
    // the whole set is sent with If-Match (428 without, 412 stale), unknown names are 422, a preview stores nothing
    let path = format!("{}/pat/admin-privileges", PRIV);
    let tag = a.get(&path).header("etag").unwrap().to_string();
    assert_eq!(a.put(&path, &[], r#"{"privileges":["audit_read"]}"#).status, 428);
    assert_eq!(a.put(&path, &[("If-Match", "\"stale\"")], r#"{"privileges":["audit_read"]}"#).status, 412);
    let r = a.put(&path, &[("If-Match", &tag)], r#"{"privileges":["audit_read","root"]}"#);
    assert_eq!((r.status, r.code()), (422, "admin.privilege_unknown".to_string()), "{}", r.text());
    let p = a.put(&format!("{}?preview=true", path), &[], r#"{"privileges":["audit_read"]}"#);
    assert_eq!(p.status, 200, "{}", p.text());
    assert!(p.text().contains("\"gained\":[\"audit_read\"]") && p.text().contains("\"preset_after\":\"auditor\""), "{}", p.text());
    assert!(env.sys().user("pat").unwrap().unwrap().admin_privileges.is_empty(), "a preview stores nothing");
    let r = a.put(&path, &[("If-Match", &tag)], &format!(r#"{{"privileges":["audit_read"],{}}}"#, step_up("admin1")));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("preset"), Some("auditor"));
    // a service user never holds one
    env.sys().add_service_user("bot", "", "user1", "test").unwrap();
    let r = put_set(&a, "bot", "\"audit_read\"");
    assert_eq!((r.status, r.code()), (422, "admin.service_user".to_string()), "{}", r.text());
    // pat gets an admin password; not in admin mode: today's answer
    env.sys().set_admin_password("pat", ADMIN_PW, "test").unwrap();
    let mut c = env.client();
    c.sign_in_fully("pat");
    let r = c.get("/api/v1/system/audit");
    assert_eq!((r.status, r.reason()), (403, "admin_mode".to_string()), "{}", r.text());
    assert_eq!(c.elevate("pat").status, 200);
    assert_eq!(c.get("/api/v1/system/audit").status, 200);
    // the others are refused by privilege, naming it
    let r = c.get(PRIV);
    assert_eq!((r.status, r.code(), r.reason()), (403, "permission.denied".to_string(), "privilege".to_string()), "{}", r.text());
    assert!(r.text().contains("This needs the admin privilege users_admin."), "{}", r.text());
    assert_eq!(needs(&r), Some("users_admin"));
    assert!(c.get("/api/v1/system/settings").text().contains("settings_admin"));
    assert_eq!(needs(&c.get("/api/v1/system/backups")), Some("backup_make"));
    assert!(!r.text().contains("\"privilege\":"), "the problem has no privilege member: {}", r.text());
    // a door nobody could be named for asks all twelve
    let r = c.get("/api/v1/dbs/main/locks?all=true");
    assert_ne!(r.status, 200, "{}", r.text());
    // the refusal is one audit entry
    let n = env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("\"privilege\":\"users_admin\""))).count();
    assert_eq!(n, 1);
}

#[test]
fn nobody_gives_themself_a_privilege_but_may_give_one_up() {
    let env = Env::new();
    partial(&env, "pat", &[P::AdminGrantsAdmin, P::AuditRead]);
    let c = env.elevated("pat");
    let r = put_set(&c, "pat", "\"admin_grants_admin\",\"audit_read\",\"users_admin\"");
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    let r = put_set(&c, "pat", "\"admin_grants_admin\"");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(env.sys().user("pat").unwrap().unwrap().admin_privileges, AdminSet::of(&[P::AdminGrantsAdmin]));
    // pat gives another person what pat does not hold themself: delegation is the privilege's own (not self-widening)
    let r = put_set(&c, "user1", "\"audit_read\"");
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "a give needs the step-up (authz-b2 F7): {}", r.text());
    let r = put_set_su(&c, "pat", "user1", "\"audit_read\"");
    assert_eq!(r.status, 200, "{}", r.text());
}

#[test]
fn the_last_usable_holder_is_never_taken_away_by_any_door() {
    let env = Env::new();
    let a = env.elevated("admin1");
    // two usable holders: demoting one is fine
    let r = a.patch(&format!("{}/admin2", PRIV), &[], r#"{"role":"none"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // admin1 is the last: the preview says so, and the act is refused by every route, nothing stored
    let path = format!("{}/admin1/admin-privileges", PRIV);
    let p = a.put(&format!("{}?preview=true", path), &[], r#"{"privileges":["audit_read"]}"#);
    assert!(p.text().contains("\"would_refuse\":\"admin.last_holder\""), "{}", p.text());
    for (m, body) in [("role", r#"{"role":"none"}"#), ("lock", r#"{"locked":true}"#), ("totp", r#"{"reset_totp":true}"#), ("adminpw", r#"{"reset_admin_password":true}"#)] {
        let r = a.patch(&format!("{}/admin1", PRIV), &[], body);
        assert_eq!((r.status, r.code()), (409, "admin.last_holder".to_string()), "{}: {}", m, r.text());
    }
    let r = put_set(&a, "admin1", "\"audit_read\"");
    assert_eq!((r.status, r.code()), (409, "admin.last_holder".to_string()), "{}", r.text());
    assert_eq!(a.delete(&format!("{}/admin1", PRIV), &[]).status, 409);
    let u = env.sys().user("admin1").unwrap().unwrap();
    assert!(u.admin_privileges.is_full() && u.totp.is_some() && u.admin_hash.is_some() && u.state == auth::State::Active);
    // another person given the privilege first (usable, with its password and factor): now admin1 may step down
    partial(&env, "pat", &[P::AdminGrantsAdmin]);
    let r = a.patch(&format!("{}/admin1", PRIV), &[], r#"{"role":"none"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
}

#[test]
fn credential_acts_on_a_privileged_person_need_admin_grants_admin_and_the_person_is_told() {
    let env = Env::new();
    partial(&env, "pat", &[P::UsersAdmin]);
    let c = env.elevated("pat");
    // sam (admin2) is a full administrator: users_admin alone may not reset the second factor, lock, or set a password
    for body in [r#"{"reset_totp":true}"#, r#"{"locked":true}"#, r#"{"reset_password":true}"#, r#"{"reset_admin_password":true}"#, r#"{"api":true}"#] {
        let r = c.patch(&format!("{}/admin2", PRIV), &[], body);
        assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}: {}", body, r.text());
        assert_eq!(needs(&r), Some("admin_grants_admin"));
    }
    assert_eq!(c.delete(&format!("{}/admin2", PRIV), &[]).status, 403);
    assert!(env.sys().user("admin2").unwrap().unwrap().totp.is_some(), "nothing was stored");
    // the role member too, and creating a person with the role
    assert_eq!(c.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"admin"}"#).status, 403);
    assert_eq!(c.post(PRIV, r#"{"name":"newbie","password":"a-long-password-1","role":"admin"}"#).status, 403);
    // a person with no privilege: users_admin as today
    let r = c.patch(&format!("{}/user1", PRIV), &[], r#"{"ai":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // a full administrator's act on pat is told to pat at the next sign-in, and the notice names who
    let a = env.elevated("admin1");
    assert_eq!(a.patch(&format!("{}/pat", PRIV), &[], r#"{"reset_password":true}"#).status, 200);
    let mut p2 = env.client();
    let r = p2.sign_in("pat", "wrong");
    assert_ne!(r.status, 200);
    let notices = env.sys().oauth_notices("pat").unwrap();
    assert!(notices.iter().any(|n| n.str("kind") == Some("credential.changed") && n.str("by") == Some("admin1") && n.str("what") == Some("password reset")), "{:?}", notices.iter().map(|n| n.to_text()).collect::<Vec<_>>());
}

#[test]
fn a_partial_administrator_never_takes_the_developer_arm_of_an_admin_route() {
    let env = Env::new();
    partial(&env, "pat", &[P::UsersAdmin, P::GrantsAdmin, P::SettingsAdmin]);
    let part = env.elevated("pat");
    // admin2 holds no grant in main: as a full administrator it reaches every lock of the database (today); pat does not
    let full = env.elevated("admin2");
    let r = full.get("/api/v1/dbs/main/locks?all=true");
    assert_eq!(r.status, 200, "{}", r.text());
    let r = part.get("/api/v1/dbs/main/locks?all=true");
    assert_ne!(r.status, 200, "{}", r.text());
}

#[test]
fn a_grant_that_widens_the_editor_or_carries_decrypt_or_os_needs_admin_grants_admin() {
    let env = Env::new();
    partial(&env, "pat", &[P::GrantsAdmin]);
    let c = env.elevated("pat");
    let grant = "/api/v1/system/users/user1/grants/main";
    // an ordinary grant is grants_admin's
    let r = c.put(grant, &[], r#"{"role":"user","files":{}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // os, and widening the editor's own rights, are not
    let r = c.put(grant, &[], r#"{"role":"user","files":{},"os":true}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("admin_grants_admin"));
    let r = c.put("/api/v1/system/users/pat/grants/main", &[], r#"{"role":"developer","files":{}}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    // a full administrator answers as before
    let a = env.elevated("admin1");
    let body = format!(r#"{{"role":"user","files":{{}},"os":true,{}}}"#, step_up("admin1"));
    assert_eq!(a.put(grant, &[], &body).status, 200);
}

#[test]
fn loosening_and_data_leaving_settings_need_both_privileges_and_tightening_only_settings_admin() {
    let env = Env::new();
    partial(&env, "pat", &[P::SettingsAdmin]);
    let c = env.elevated("pat");
    // lowering the least password length is a loosening; raising it, tightening; a neutral one needs settings_admin alone
    let r = c.patch("/api/v1/system/settings", &[], r#"{"password_min_length":10}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("admin_grants_admin"));
    let r = c.patch("/api/v1/system/settings", &[], r#"{"password_min_length":14}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let r = c.patch("/api/v1/system/settings", &[], r#"{"table_count_cap":2000}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // data leaving: refused without the second privilege whichever way it goes
    let r = c.patch("/api/v1/system/settings", &[], r#"{"cors_origins":"[\"https://example.org\"]"}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    // a refused body stores nothing, even its allowed member
    let r = c.patch("/api/v1/system/settings", &[], r#"{"table_count_cap":3000,"cors_origins":"[\"https://example.org\"]"}"#);
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(c.get("/api/v1/system/settings").text().contains("\"table_count_cap\":2000"));
    // a full administrator's loosening is made and audited `admin.loosen`
    let a = env.elevated("admin1");
    let r = a.patch("/api/v1/system/settings", &[], r#"{"elevate_window_seconds":1200}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let n = env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("admin.loosen"))).count();
    assert_eq!(n, 1);
}

#[test]
fn an_operator_makes_backups_and_cannot_restore() {
    let env = Env::new();
    partial(&env, "op", &[P::BackupMake]);
    let c = env.elevated("op");
    assert_eq!(c.get("/api/v1/system/backups").status, 200);
    assert_eq!(c.get("/api/v1/system/backups/status").status, 200);
    let r = c.post("/api/v1/system/restores", r#"{"db":"main","latest":true}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("backup_restore"));
}

#[test]
fn a_restore_copy_needs_the_privilege_to_make_databases_and_a_swap_the_one_that_gives_privileges() {
    let env = Env::new();
    partial(&env, "rst", &[P::BackupRestore]);
    partial(&env, "mk", &[P::BackupRestore, P::DbCreateDrop]);
    partial(&env, "sw", &[P::BackupRestore, P::AdminGrantsAdmin]);
    let (rst, mk, sw) = (env.elevated("rst"), env.elevated("mk"), env.elevated("sw"));
    let r = rst.post("/api/v1/system/restores", r#"{"db":"main","latest":true,"as":"copy1"}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("db_create_drop"));
    // with it, the copy is asked for (there is no backup yet: not a 403)
    let r = mk.post("/api/v1/system/restores", r#"{"db":"main","latest":true,"as":"copy1"}"#);
    assert_ne!(r.status, 403, "{}", r.text());
    // a restore in place needs only backup_restore to be prepared
    let r = rst.post("/api/v1/system/restores", r#"{"db":"main","latest":true}"#);
    assert_ne!(r.status, 403, "{}", r.text());
    // the swap: backup_restore and admin_grants_admin
    for (who, c) in [("rst", &rst), ("mk", &mk)] {
        let r = c.post("/api/v1/system/restores/abc/swap", r#"{"db":"main"}"#);
        assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}: {}", who, r.text());
        assert_eq!(needs(&r), Some("admin_grants_admin"));
    }
    let r = sw.post("/api/v1/system/restores/abc/swap", r#"{"db":"main"}"#);
    assert_ne!(r.status, 403, "{}", r.text());
    // the person who gives privileges but may not restore is refused at the first
    partial(&env, "gv", &[P::AdminGrantsAdmin]);
    let r = env.elevated("gv").post("/api/v1/system/restores/abc/swap", r#"{"db":"main"}"#);
    assert_eq!(needs(&r), Some("backup_restore"), "{}", r.text());
}

#[test]
fn every_door_that_gives_or_takes_the_role_writes_the_privileges_changed_entry_and_a_credential_notice_is_told_once() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let entries = |env: &Env| -> Vec<String> { env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter_map(|(_, e)| e.after.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())).filter(|t| t.contains("admin.privileges_changed")).collect() };
    let before = entries(&env).len();
    // POST with the role, PATCH to admin and to none: one entry each, with the door and what was gained and lost
    // (authz-b2 F7: giving the admin role through the API spends a second-factor code, one per person per minute: three administrators)
    let r = a.post(PRIV, &format!(r#"{{"name":"newbie","password":"a-long-password-1","role":"admin",{}}}"#, step_up("admin1")));
    assert_eq!(r.status, 201, "{}", r.text());
    let a2 = env.elevated("admin2");
    assert_eq!(a2.patch(&format!("{}/user1", PRIV), &[], &format!(r#"{{"role":"admin",{}}}"#, step_up("admin2"))).status, 200);
    assert_eq!(a.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"none"}"#).status, 200);
    let e = entries(&env);
    assert_eq!(e.len() - before, 3, "{:?}", e);
    assert!(e[before].contains("\"door\":\"api\"") && e[before].contains("newbie") && e[before].contains("\"gained\":[\"admin_grants_admin\",\"agents_admin\""), "{}", e[before]);
    assert!(e[before + 2].contains("\"lost\":[\"admin_grants_admin\",\"agents_admin\""), "{}", e[before + 2]);
    // the command line's `user role NAME admin|none` and `user add --admin`
    assert_eq!(admin_cmd(&env, &["role", "user1", "admin"]).exit, 0);
    assert_eq!(entries(&env).len() - before, 4);
    assert!(entries(&env).last().unwrap().contains("\"door\":\"local\""));
    assert_eq!(admin_cmd(&env, &["role", "user1", "none"]).exit, 0);
    assert_eq!(entries(&env).len() - before, 5);
    let a2 = admin_cmd(&env, &["add", "sam", "--admin", "--generate-password"]);
    assert_eq!(a2.exit, 0, "{}", String::from_utf8_lossy(&a2.stderr));
    assert_eq!(entries(&env).len() - before, 6);
    // a notice of a credential act is kept until the person sees it, in the session answer, and told once
    assert_eq!(a.patch(&format!("{}/admin2", PRIV), &[], r#"{"ai":true}"#).status, 200);
    let mut c = env.client();
    c.sign_in_fully_at("admin2", 1);
    let s = c.get("/api/v1/system/session");
    assert!(s.text().contains("\"kind\":\"credential.changed\"") && s.text().contains("\"by\":\"admin1\""), "{}", s.text());
    let s = c.get("/api/v1/system/session");
    assert!(!s.text().contains("credential.changed"), "told once: {}", s.text());
}

#[test]
fn a_partial_administrators_admin_only_catalog_change_is_refused_by_privilege_and_the_databases_trail_says_all() {
    let env = Env::new();
    partial(&env, "pat", &[P::AuditRead]);
    env.sys().set_grant("pat", "main", Some(auth::Grant::new(auth::Level::Developer)), "test").unwrap();
    let c = env.elevated("pat");
    let r = c.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"timezone","value":"+01:00"}"#);
    assert_eq!((r.status, r.code(), r.reason()), (403, "permission.denied".to_string(), "privilege".to_string()), "{}", r.text());
    assert_eq!(r.json().str("detail"), Some("This needs every admin privilege (Full administrator)."));
    assert!(!r.text().contains("\"privilege\":"), "{}", r.text());
    let a = env.elevated("admin1");
    let audit = a.get("/api/v1/dbs/main/audit?page_size=1000").text();
    assert_eq!(audit.matches("\\\"privilege\\\":\\\"all\\\"").count() + audit.matches("\"privilege\":\"all\"").count(), 1, "one refused entry in the database's trail: {}", audit);
    // a full administrator makes the same change
    assert_eq!(a.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"timezone","value":"+01:00"}"#).status, 200);
}

#[test]
fn an_unknown_privilege_is_one_refused_entry_and_role_only_acts_ask_admin_grants_admin_alone() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let count = |env: &Env| env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains("admin.privilege_unknown"))).count();
    let r = put_set(&a, "user1", "\"audit_read\",\"root\"");
    assert_eq!((r.status, r.code()), (422, "admin.privilege_unknown".to_string()), "{}", r.text());
    assert!(!r.text().contains("\"privilege\":"), "{}", r.text());
    assert_eq!(count(&env), 1);
    // a holder of admin_grants_admin ALONE: the sentence, the PATCH of role only and the PUT all reach the self rule
    partial(&env, "ag", &[P::AdminGrantsAdmin]);
    let c = env.elevated("ag");
    let r = c.post("/api/v1/system/rights/say", r#"{"say":"grant admin audit_read to ag"}"#);
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    let r = c.patch(&format!("{}/ag", PRIV), &[], r#"{"role":"admin"}"#);
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    let r = put_set(&c, "ag", "\"admin_grants_admin\",\"audit_read\"");
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    // it gives another person a privilege by sentence and by role, without grants_admin or users_admin
    let r = c.post("/api/v1/system/rights/say", r#"{"say":"grant admin audit_read to user1"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(c.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"none"}"#).status, 200);
    // another member in the body asks users_admin as well
    let r = c.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"none","ai":true}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("users_admin"));
    // a rights sentence asks grants_admin
    let r = c.post("/api/v1/system/rights/say", r#"{"say":"grant read_only on main to user1"}"#);
    assert_eq!(needs(&r), Some("grants_admin"), "{}", r.text());
}

#[test]
fn a_self_widening_grant_is_marked_in_its_entry_and_a_local_privilege_change_is_told_to_the_holders() {
    let env = Env::new();
    partial(&env, "pat", &[P::GrantsAdmin, P::AdminGrantsAdmin]);
    let c = env.elevated("pat");
    let r = c.put("/api/v1/system/users/pat/grants/main", &[], r#"{"role":"developer","files":{}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let marked = env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| { let t = String::from_utf8_lossy(b); t.contains("grant.changed") && t.contains("\"self\":true") })).count();
    assert_eq!(marked, 1);
    // `wmv user role NAME admin` and `wmv user admin ...` tell every usable holder
    assert_eq!(admin_cmd(&env, &["role", "user1", "admin"]).exit, 0);
    for h in ["admin1", "admin2", "pat"] {
        let n = env.sys().oauth_notices(h).unwrap();
        assert!(n.iter().any(|x| x.str("kind") == Some("credential.changed") && x.str("what").is_some_and(|w| w.contains("user1"))), "{}: {:?}", h, n.iter().map(|x| x.to_text()).collect::<Vec<_>>());
    }
}

#[test]
fn the_second_review_a_pending_session_loosening_by_direction_a_body_refused_whole_and_the_notices_of_tokens_and_sessions() {
    let env = Env::new();
    // (a) a session with only the password done is shown no privileges and told no notice
    let a = env.elevated("admin1");
    assert_eq!(a.patch(&format!("{}/admin2", PRIV), &[], r#"{"reset_admin_password":true}"#).status, 200);
    let mut pending = env.client();
    let r = pending.sign_in("admin2", PW);
    assert_eq!(r.json().str("state"), Some("mfa_required"), "{}", r.text());
    let s = pending.get("/api/v1/system/session");
    assert!(!s.text().contains("admin_privileges") && !s.text().contains("credential.changed"), "{}", s.text());
    assert_eq!(env.sys().oauth_notices("admin2").unwrap().len(), 1, "not taken by a pending session");
    // (f) a null role is no role member: users_admin is asked, not admin_grants_admin alone
    partial(&env, "ag", &[P::AdminGrantsAdmin]);
    let c = env.elevated("ag");
    let r = c.patch(&format!("{}/user1", PRIV), &[], r#"{"role":null}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("users_admin"));
    // (i) a body refused for one member stores nothing: role none with the admin password reset
    let r = a.patch(&format!("{}/admin2", PRIV), &[], r#"{"role":"none","reset_admin_password":true}"#);
    assert_eq!(r.status, 422, "{}", r.text());
    assert!(env.sys().user("admin2").unwrap().unwrap().admin, "nothing was stored");
    // (j, as C27 amends it) the new privileges entry carries the request's client; the existing `user.role` entry keeps "local"
    partial(&env, "a3", &[P::AdminGrantsAdmin, P::UsersAdmin]);
    let a3 = env.elevated("a3");
    assert_eq!(a3.patch(&format!("{}/user1", PRIV), &[], &format!(r#"{{"role":"admin",{}}}"#, step_up("a3"))).status, 200);
    let clients =|what: &str| -> Vec<String> { env.sys().journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains(what))).map(|(_, e)| e.client.clone()).collect() };
    let (given, changed) = (clients("admin role given"), clients("\"door\":\"api\""));
    assert!(!given.is_empty() && !changed.is_empty());
    assert_eq!(given.last().map(String::as_str), Some("local"), "the existing role entry answers as today");
    assert_ne!(changed.last().map(String::as_str), Some("local"), "the privileges entry carries the request's client");
    assert_eq!(a.patch(&format!("{}/user1", PRIV), &[], r#"{"role":"none"}"#).status, 200);
    // (k) a setting that puts data at risk in one direction: both privileges one way, settings_admin alone the other
    partial(&env, "st", &[P::SettingsAdmin]);
    let s = env.elevated("st");
    let patch = |c: &Client, body: &str| c.patch("/api/v1/system/settings", &[], body);
    assert_eq!(patch(&s, r#"{"backup_keep_days":30}"#).status, 200, "longer keeps more");
    let r = patch(&s, r#"{"backup_keep_days":7}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "shorter loosens: {}", r.text());
    assert_eq!(needs(&r), Some("admin_grants_admin"));
    let r = patch(&s, r#"{"backup_enabled":false}"#);
    assert_eq!(r.status, 403, "{}", r.text());
    assert_eq!(patch(&a, r#"{"backup_enabled":false}"#).status, 200);
    assert_eq!(patch(&s, r#"{"backup_enabled":true}"#).status, 200, "on again is settings_admin alone");
    // (g) the helper's limits: a lower limit is settings_admin alone, a higher one loosens
    let lim = |c: &Client, body: &str| c.patch("/api/v1/system/ai/limits", &[], body);
    assert_eq!(lim(&s, r#"{"tokens_per_day":50000}"#).status, 200);
    let r = lim(&s, r#"{"tokens_per_day":90000}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    // (b) rotating an OAuth client's secret is data leaving
    let r = s.post("/api/v1/system/oauth/clients/none/rotate-secret", "{}");
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(needs(&r), Some("admin_grants_admin"));
    // (h) a token for, a revocation of, and a session ended of a privileged person are told to them
    partial(&env, "vic", &[P::AuditRead]);
    env.sys().set_api("vic", true, "test").unwrap();
    env.sys().set_api_enabled("main", true, "test", "local").unwrap();
    env.sys().set_grant("vic", "main", Some(auth::Grant::new(auth::Level::User)), "test").unwrap();
    let r = a.post("/api/v1/system/tokens", r#"{"user":"vic","db":"main","role":"user","name":"t1"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let tid = r.json().str("id").unwrap().to_string();
    assert_eq!(a.delete(&format!("/api/v1/system/tokens/{}", tid), &[]).status, 204);
    let notes: Vec<String> = env.sys().oauth_notices("vic").unwrap().iter().filter_map(|n| n.str("what").map(str::to_string)).collect();
    assert!(notes.iter().any(|w| w.contains("token was made")) && notes.iter().any(|w| w.contains("token of yours was revoked")), "{:?}", notes);
}

#[test]
fn health_says_when_nobody_can_give_admin_privileges_and_names_the_command_that_repairs_it() {
    let env = Env::new();
    partial(&env, "aud", &[P::AuditRead]);
    let c = env.elevated("aud");
    let h = c.get("/api/v1/system/health");
    assert_eq!(h.status, 200, "{}", h.text());
    assert!(!h.text().contains("admin.no_holder"), "{}", h.text());
    // the two full administrators lose their second factor behind the guard's back: nobody is a usable holder
    for name in ["admin1", "admin2"] {
        let mut u = env.sys().user(name).unwrap().unwrap();
        u.totp = None;
        let mut s = env.sys().database().session();
        s.set_identity("t", "local");
        s.write(store::ks::USERS, name.as_bytes(), u.to_json().to_text().as_bytes()).unwrap();
    }
    let h = c.get("/api/v1/system/health");
    assert!(h.text().contains("admin.no_holder") && h.text().contains("wmv user admin NAME --all"), "{}", h.text());
}

#[test]
fn the_openapi_names_each_admin_doors_privilege_from_the_door_map() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let doc = a.get("/api/v1/openapi.json");
    assert_eq!(doc.status, 200);
    let t = doc.text();
    assert!(t.contains("\"x-webmv-admin-privilege\":\"audit_read\""), "no audit_read mark");
    assert!(t.contains("\"x-webmv-admin-privilege\":\"backup_make\""));
    assert!(t.contains("\"x-webmv-admin-privilege\":\"admin_grants_admin\""));
    assert!(t.contains("\"x-webmv-admin-privilege\":\"any\""));
    assert!(t.contains("\"x-webmv-admin-privilege\":\"all\""));
    assert!(t.contains("/system/users/{name}/admin-privileges"));
}

#[test]
fn a_token_answers_the_admin_doors_as_before() {
    let env = Env::new();
    let t = env.token_client("admin1", auth::Level::Developer);
    let r = t.get("/api/v1/system/audit");
    assert_eq!((r.status, r.reason()), (403, "role".to_string()), "{}", r.text());
    let r = t.get("/api/v1/system/users/admin1/admin-privileges");
    assert_eq!((r.status, r.reason()), (403, "role".to_string()), "{}", r.text());
}

#[test]
fn the_sentences_give_and_take_privileges_with_a_digest() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let say = "/api/v1/system/rights/say";
    let p = a.post(say, r#"{"say":"grant admin audit_read, backup_make to user1"}"#);
    assert_eq!(p.status, 200, "{}", p.text());
    assert!(p.text().contains("\"gained\":[\"audit_read\",\"backup_make\"]"), "{}", p.text());
    let digest = p.json().str("digest").unwrap().to_string();
    let r = a.post(say, r#"{"say":"grant admin audit_read, backup_make to user1","apply":true,"digest":"nope"}"#);
    assert_eq!((r.status, r.code()), (409, "rights.preview_stale".to_string()), "{}", r.text());
    let r = a.post(say, &format!(r#"{{"say":"grant admin audit_read, backup_make to user1","apply":true,"digest":"{}",{}}}"#, digest, step_up("admin1")));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(env.sys().user("user1").unwrap().unwrap().admin_privileges, AdminSet::of(&[P::AuditRead, P::BackupMake]));
    // a preset by name
    let p = a.post(say, r#"{"say":"revoke operator from user1"}"#);
    let digest = p.json().str("digest").unwrap().to_string();
    let r = a.post(say, &format!(r#"{{"say":"revoke operator from user1","apply":true,"digest":"{}"}}"#, digest));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(env.sys().user("user1").unwrap().unwrap().admin_privileges, AdminSet::of(&[P::AuditRead]));
    // a sentence that gives a privilege needs admin_grants_admin; an unknown one is named
    let r = a.post(say, r#"{"say":"grant admin superuser to user1"}"#);
    assert_eq!((r.status, r.code()), (422, "admin.privilege_unknown".to_string()), "{}", r.text());
    partial(&env, "pat", &[P::GrantsAdmin]);
    let c = env.elevated("pat");
    let r = c.post(say, r#"{"say":"grant admin audit_read to user1"}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
}

static REGISTER: Once = Once::new();

fn admin_cmd(env: &Env, args: &[&str]) -> Answer {
    REGISTER.call_once(|| local::register_commands(&local::builtin_commands()));
    let mut all: Vec<Vec<u8>> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
    all.push(b"--data-dir".to_vec());
    all.push(env.dir.display().to_string().into_bytes());
    match local::send(&env.dir.join("admin.sock"), "user", &all, b"") {
        Ok(x) => x,
        Err(SendError::NoServer(m)) | Err(SendError::Refused(m)) => panic!("{:?}: {}", args, m),
    }
}

#[test]
fn the_command_line_sets_the_privileges_and_is_guarded_by_the_last_holder() {
    let env = Env::new();
    let a = admin_cmd(&env, &["admin", "user1", "--privileges", "audit_read,backup_make"]);
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert_eq!(env.sys().user("user1").unwrap().unwrap().admin_privileges, AdminSet::of(&[P::AuditRead, P::BackupMake]));
    let a = admin_cmd(&env, &["admin", "user1", "--privileges", "nope"]);
    assert_ne!(a.exit, 0);
    assert!(String::from_utf8_lossy(&a.stderr).contains("admin.privilege_unknown"));
    // the list says the set in json
    let l = admin_cmd(&env, &["list", "--format", "json"]);
    assert!(String::from_utf8_lossy(&l.stdout).contains("\"admin_privileges\":[\"audit_read\",\"backup_make\"]"), "{}", String::from_utf8_lossy(&l.stdout));
    // two usable holders (admin1, admin2): one may go, the last may not (exit 1, admin.last_holder, nothing changed)
    assert_eq!(admin_cmd(&env, &["admin", "admin2", "--none"]).exit, 0);
    let a = admin_cmd(&env, &["admin", "admin1", "--none"]);
    assert_eq!(a.exit, 1);
    assert!(String::from_utf8_lossy(&a.stderr).contains("admin.last_holder"), "{}", String::from_utf8_lossy(&a.stderr));
    assert_ne!(admin_cmd(&env, &["lock", "admin1"]).exit, 0);
    assert!(env.sys().user("admin1").unwrap().unwrap().admin_privileges.is_full());
    // root may give a privilege to anyone, itself not being the person: --all
    assert_eq!(admin_cmd(&env, &["admin", "admin2", "--all"]).exit, 0);
    assert!(env.sys().user("admin2").unwrap().unwrap().admin_privileges.is_full());
}
