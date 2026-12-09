// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The three roles and admin by elevation (the one 403 `permission.denied` names its `reason`): entering, leaving and losing admin mode, the admin
//! password, the lock-out, the window setting, tokens, the retired role names, the per-database
//! switch that lets users read raw records, and the first sign-in of a new admin.

mod common;

use auth::jx::Get;
use auth::{Grant, Level, Right, Rights, System};
use common::*;
use std::time::{Duration, Instant};

/// (who, what) of every entry of the system audit journal.
fn audit_texts(env: &Env) -> Vec<(String, String)> {
    env.sys().journals().audit.entries(0, 100_000).unwrap().iter().map(|(_, e)| (e.actor.clone(), String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).into_owned())).collect()
}

fn has_entry(env: &Env, actor: &str, text: &str) -> bool {
    audit_texts(env).iter().any(|(a, t)| a == actor && t.contains(text))
}

/// Waits (the server's reaper writes some entries a moment after the event) for an entry.
fn wait_entry(env: &Env, actor: &str, text: &str) {
    let t0 = Instant::now();
    while !has_entry(env, actor, text) {
        assert!(t0.elapsed() < Duration::from_secs(5), "no audit entry by {} saying {:?}; the journal: {:?}", actor, text, audit_texts(env));
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn signed_in(env: &Env, name: &str) -> Client {
    let mut c = env.client();
    c.sign_in_fully(name);
    c
}

// ---- entering and leaving admin mode ----------------------------------------------------------------

#[test]
fn admin_mode_is_for_that_session_only_shows_the_time_left_and_every_step_is_audited() {
    let env = Env::new();
    let c = signed_in(&env, "admin1");
    let s = c.get("/api/v1/system/session").json();
    assert_eq!((s.str("role"), s.boolean("elevated"), s.str("expires_at")), (Some("admin"), Some(false), None));
    assert_eq!(s.get("expires_at"), Some(&text::json::Json::Null), "not in admin mode: expires_at is null");
    // Not in admin mode: the person has their own rights (developer of main) and no administration.
    let r = c.get("/api/v1/system/users");
    assert_denied(&r, "admin_mode", "users without admin mode");
    assert_eq!(c.get("/api/v1/dbs/main/files").status, 200);
    let r = c.elevate("admin1");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let left = seconds_until(&j, "expires_at").unwrap();
    assert!(j.boolean("elevated") == Some(true) && (890..=900).contains(&left), "15 minutes as delivered: {}", r.text());
    let s = c.get("/api/v1/system/session").json();
    assert!(s.boolean("elevated") == Some(true) && seconds_until(&s, "expires_at").unwrap() > 0 && s.str("state") == Some("active"));
    assert_eq!(c.get("/api/v1/system/users").status, 200);
    // Another session of the same person is not in admin mode: it belongs to the session.
    let mut other = env.client();
    other.sign_in_fully_at("admin1", 1);
    assert_denied(&other.get("/api/v1/system/users"), "admin_mode", "another session");
    assert_eq!(other.get("/api/v1/system/session").json().boolean("elevated"), Some(false));
    // The audit trail names the person and says "elevated", for the entering and for what was done.
    assert!(has_entry(&env, "admin1", "elevated: admin mode on for 900 seconds"));
    assert!(has_entry(&env, "admin1", "elevated: GET /api/v1/system/users"));
    // An administrative act is an entry of its own, and names who did it, in admin mode.
    let r = c.post("/api/v1/system/users", "{\"name\":\"fay\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    assert!(has_entry(&env, "admin1", "elevated: POST /api/v1/system/users"));
    assert!(has_entry(&env, "admin1 (elevated)", "user created"));
    // A refusal is an entry too (the denied one).
    assert_eq!(other.elevate_with("wrong-admin-password", &code_now("admin1")).status, 401);
    assert!(has_entry(&env, "admin1", "elevated: refused"));
}

#[test]
fn elevation_needs_the_admin_password_and_a_fresh_code_and_does_not_say_which_was_wrong() {
    let env = Env::new();
    let c = signed_in(&env, "admin1");
    let invalid = |r: Resp| (r.status, r.code());
    let want = (401, "auth.elevation_invalid".to_string());
    assert_eq!(invalid(c.elevate_with("not-the-admin-password", &code_now("admin1"))), want);
    assert_eq!(invalid(c.elevate_with(ADMIN_PW, "000000")), want);
    assert_eq!(invalid(c.elevate_with(PW, &code_now("admin1"))), want, "the sign-in password is not the admin password");
    assert_eq!(invalid(c.elevate_with(ADMIN_PW, "12345")), want);
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "nothing was entered");
    // Both right: in. Leave. The same code again is a replay and is refused; the next one works.
    assert_eq!(c.elevate_with(ADMIN_PW, &code_now("admin1")).status, 200);
    assert_eq!(c.delete("/api/v1/system/session/elevate", &[]).status, 200);
    assert_eq!(invalid(c.elevate_with(ADMIN_PW, &code_now("admin1"))), want, "a code works once");
    assert_eq!(c.elevate_with(ADMIN_PW, &code_at("admin1", 1)).status, 200);
    // Someone without the admin role has no admin mode; neither has a token.
    let d = signed_in(&env, "dev1");
    let r = d.elevate_with(ADMIN_PW, "123456");
    assert_denied(&r, "role", "a developer has no admin mode");
    let t = env.token_client("admin1", Level::Developer);
    let r = t.post("/api/v1/system/session/elevate", &format!("{{\"admin_password\":\"{}\",\"code\":\"{}\"}}", ADMIN_PW, code_now("admin1")));
    assert_denied(&r, "scope", "a token never enters admin mode");
    let r = env.client().post("/api/v1/system/session/elevate", "{}");
    assert_eq!(r.status, 401);
    // An admin whose admin password is not set yet cannot enter, and is told so.
    env.sys().add_user("nina", "", PW, true, false, "test").unwrap();
    env.sys().set_totp("nina", &secret_of("nina"), "test").unwrap();
    let n = signed_in(&env, "nina");
    // (the session is in the admin-password step: nothing but that step works)
    assert_eq!(n.get("/api/v1/system/session").json().str("state"), Some("admin_password"));
    assert_eq!(n.elevate_with(ADMIN_PW, &code_now("nina")).code(), "auth.admin_password_required");
}

#[test]
fn five_failed_elevations_lock_elevation_for_fifteen_minutes_apart_from_the_sign_in_lock() {
    let env = Env::with(Opts { elevate_lockout_ms: Some(1500), ..Opts::default() });
    let c = signed_in(&env, "admin1");
    for i in 1..=4 {
        let r = c.elevate_with("not-the-admin-password", &code_now("admin1"));
        assert_eq!((r.status, r.code()), (401, "auth.elevation_invalid".to_string()), "failure {}", i);
    }
    // The fifth locks it: even the right password and code are refused, with a time to wait.
    let r = c.elevate_with("not-the-admin-password", &code_now("admin1"));
    assert_eq!((r.status, r.code()), (429, "auth.elevation_locked".to_string()), "{}", r.text());
    assert!(r.header("retry-after").is_some());
    let r = c.elevate("admin1");
    assert_eq!((r.status, r.code()), (429, "auth.elevation_locked".to_string()), "{}", r.text());
    assert!(has_entry(&env, "admin1", "elevation locked after repeated failures"));
    // It is not the sign-in lock-out: the person is not locked, signs in, works with their own rights.
    assert_eq!(env.sys().user("admin1").unwrap().unwrap().locked_until, 0);
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    let mut again = env.client();
    assert_eq!(again.sign_in("admin1", PW).status, 200);
    // And the sign-in lock-out is not the elevation lock: failed sign-ins do not stop elevation of another admin.
    let other = signed_in(&env, "admin2");
    assert_eq!(other.elevate("admin2").status, 200);
    // After the time, the right password and code enter.
    std::thread::sleep(Duration::from_millis(1700));
    assert_eq!(c.elevate("admin1").status, 200);
    // A success clears the count: four failures after it do not lock.
    for _ in 0..4 {
        assert_eq!(c.elevate_with("nope-nope-nope", &code_now("admin1")).status, 401);
    }
    assert_eq!(c.elevate_with(ADMIN_PW, &code_at("admin1", 1)).status, 200);
}

#[test]
fn admin_mode_ends_by_the_window_by_leaving_and_by_signing_out_and_each_is_audited() {
    let env = Env::new();
    env.sys().set_elevate_window(2, "test", "local").unwrap();
    let c = signed_in(&env, "admin1");
    // The window: two seconds as set; then the session goes on with the person's own rights.
    // (DF-30: the expiry is checked against the clock read before and after the call - the server's now + the window, exactly; a
    // stalled machine cannot fail it.  The same clock: `Api::now()` is `http::timefmt::now_ms()`, as `auth_now()`.)
    let before = auth_now();
    let r = c.elevate_with(ADMIN_PW, &code_at("admin1", -1));
    let after = auth_now();
    assert_eq!(r.status, 200, "{}", r.text());
    let until = r.json().str("expires_at").and_then(http::timefmt::parse_iso8601);
    let until = until.unwrap_or_else(|| panic!("expires_at (null if the call itself outlived the window): {}", r.text()));
    assert!(before + 2000 <= until && until <= after + 2000, "{} <= {} <= {}: {}", before + 2000, until, after + 2000, r.text());
    // Inside the window admin mode works - asserted only when the call surely began and ended inside it (a stall past the window
    // proves nothing here; other tests cover admin mode in its window).
    let r = c.get("/api/v1/system/users");
    if auth_now() < until {
        assert_eq!(r.status, 200, "{}", r.text());
    }
    std::thread::sleep(Duration::from_millis(2300));
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "after the window");
    assert_eq!(c.get("/api/v1/system/session").json().boolean("elevated"), Some(false));
    assert_eq!(c.get("/api/v1/dbs").status, 200, "the session itself goes on");
    wait_entry(&env, "admin1", "elevated: admin mode expired");
    // Leaving: at once, audited.
    assert_eq!(c.elevate_with(ADMIN_PW, &code_now("admin1")).status, 200);
    let r = c.delete("/api/v1/system/session/elevate", &[]);
    assert_eq!(r.status, 200);
    assert_eq!(r.json().boolean("elevated"), Some(false));
    assert_eq!(r.json().get("expires_at"), Some(&text::json::Json::Null));
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "after leaving");
    assert!(has_entry(&env, "admin1", "elevated: left admin mode"));
    // Signing out while in admin mode ends it, audited; the cookie is dead.
    assert_eq!(c.elevate_with(ADMIN_PW, &code_at("admin1", 1)).status, 200);
    assert_eq!(c.delete("/api/v1/system/session", &[]).status, 204);
    assert!(has_entry(&env, "admin1", "elevated: left admin mode (signed out)"));
    assert_eq!(c.get("/api/v1/system/users").status, 401);
}

#[test]
fn the_idle_and_absolute_timeouts_still_end_a_session_in_admin_mode() {
    // (DF-41: 5-second timeouts, so sign-in + elevate on a stalled machine still fit; the margins past them are one-sided)
    let env = Env::with(Opts { settings: vec![("session_idle_seconds", "5")], ..Opts::default() });
    let c = signed_in(&env, "admin1");
    assert_eq!(c.elevate("admin1").status, 200);
    std::thread::sleep(Duration::from_millis(5700));
    let r = c.get("/api/v1/system/users");
    assert_eq!((r.status, r.code()), (401, "auth.required".to_string()), "admin mode must not keep an idle session alive");
    wait_entry(&env, "admin1", "elevated: admin mode ended with the session");

    let env = Env::with(Opts { settings: vec![("session_absolute_seconds", "5")], ..Opts::default() });
    let c = signed_in(&env, "admin1");
    assert_eq!(c.elevate("admin1").status, 200);
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(400));
        c.get("/api/v1/dbs");
    }
    let r = c.get("/api/v1/system/users");
    assert_eq!((r.status, r.code()), (401, "auth.required".to_string()), "a busy session in admin mode ends at its absolute time");
}

#[test]
fn the_window_is_a_system_setting_that_only_an_admin_in_admin_mode_changes() {
    let env = Env::new();
    let c = signed_in(&env, "admin1");
    assert_denied(&c.get("/api/v1/system/settings"), "admin_mode", "settings without admin mode");
    assert_eq!(c.elevate("admin1").status, 200);
    assert_eq!(c.get("/api/v1/system/settings").json().num("elevate_window_seconds"), Some(900));
    for bad in ["{\"elevate_window_seconds\":0}", "{\"elevate_window_seconds\":86401}", "{\"elevate_window_seconds\":\"soon\"}", "{\"elevate_window_seconds\":-5}"] {
        let r = c.send("PATCH", "/api/v1/system/settings", &[], Some(bad));
        assert_eq!((r.status, r.code()), (422, "settings.invalid".to_string()), "{}", bad);
    }
    let r = c.send("PATCH", "/api/v1/system/settings", &[], Some("{\"elevate_window_seconds\":120}"));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(env.sys().elevate_window_seconds(), 120);
    assert!(has_entry(&env, "admin1 (elevated)", "elevate_window_seconds 120 (was 900)"), "{:?}", audit_texts(&env));
    // The next admin mode lasts that long, whoever enters it.
    let d = signed_in(&env, "admin2");
    let r = d.elevate("admin2");
    assert!((100..=120).contains(&seconds_until(&r.json(), "expires_at").unwrap()), "{}", r.text());
    // A developer cannot read or change it.
    let p = signed_in(&env, "dev1");
    assert_denied(&p.send("PATCH", "/api/v1/system/settings", &[], Some("{\"elevate_window_seconds\":86400}")), "role", "a developer changes no system setting");
    assert_eq!(env.sys().elevate_window_seconds(), 120);
    // The old name (_secs) is refused, and the refusal names the new one.
    let r = c.send("PATCH", "/api/v1/system/settings", &[], Some("{\"elevate_window_secs\":300}"));
    assert_eq!((r.status, r.code()), (422, "settings.invalid".to_string()), "{}", r.text());
    assert_eq!(r.json().str("use"), Some("elevate_window_seconds"), "{}", r.text());
    assert_eq!(env.sys().elevate_window_seconds(), 120);
}

#[test]
fn the_settings_api_is_made_from_the_registry_and_refuses_what_does_not_read_changing_nothing() {
    let env = Env::new();
    let c = env.elevated("admin1");
    // the registry, as the studio's page reads it, is the table of the `settings` crate
    let r = c.get("/api/v1/system/settings/registry");
    assert_eq!(r.status, 200, "{}", r.text());
    let list = r.json();
    assert_eq!(list.get("next"), Some(&text::json::Json::Null));
    let names: Vec<String> = list.arr("items").unwrap().iter().map(|d| d.str("name").unwrap().to_string()).collect();
    assert_eq!(names, settings::ALL.iter().map(|d| d.name.to_string()).collect::<Vec<_>>());
    let one = list.arr("items").unwrap().iter().find(|d| d.str("name") == Some("elevate_window_seconds")).unwrap();
    assert_eq!((one.str("scope"), one.num("default"), one.num("min"), one.num("max"), one.str("tighter")), (Some("system"), Some(900), Some(1), Some(86_400), Some("lower")));
    // every setting of each scope is in its answer, with its value now
    let sys = c.get("/api/v1/system/settings").json();
    for d in settings::defs(settings::Scope::System) {
        assert!(sys.get(d.name).is_some(), "{} is not in GET /system/settings", d.name);
    }
    assert_eq!(sys.num("session_idle_seconds"), Some(900));
    let db = c.get("/api/v1/dbs/main/settings").json();
    for d in settings::defs(settings::Scope::Database) {
        assert!(db.get(d.name).is_some(), "{} is not in GET /db/main/settings", d.name);
    }
    assert_eq!(db.str("time_zone"), Some("UTC"));
    // refused, with the nearest name, and nothing changes (the good member of the same body is not applied either)
    let r = c.send("PATCH", "/api/v1/system/settings", &[], Some("{\"deployments_keep\":3,\"elevate_window_sec\":600}"));
    assert_eq!((r.status, r.code()), (422, "settings.invalid".to_string()));
    assert!(r.json().str("detail").unwrap().to_lowercase().contains("is not a system setting: did you mean elevate_window_seconds?"), "{}", r.text());
    assert_eq!(r.json().str("setting"), Some("elevate_window_sec"));
    assert_eq!(env.sys().deployments_keep(), 10);
    let r = c.send("PATCH", "/api/v1/system/settings", &[], Some("{\"elevate_window_seconds\":0}"));
    assert!(r.json().str("detail").unwrap().to_lowercase().contains("elevate_window_seconds is a whole number of seconds, 1 to 86400"), "{}", r.text());
    let r = c.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":\"yes\"}"));
    assert!(r.json().str("detail").unwrap().to_lowercase().contains("users_read_raw is true or false"), "{}", r.text());
    let r = c.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"elevate_window_seconds\":5}"));
    assert!(r.json().str("detail").unwrap().to_lowercase().contains("elevate_window_seconds is a system setting, not a database setting"), "{}", r.text());
    assert_eq!(c.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"time_zone\":\"Mars/Olympus\"}")).status, 422);
    assert!(!env.sys().users_read_raw("main"));
    // a change of each scope; setting the delivered value removes the override
    let r = c.send("PATCH", "/api/v1/system/settings", &[], Some("{\"deployments_keep\":3}"));
    assert_eq!((r.status, r.json().num("deployments_keep")), (200, Some(3)), "{}", r.text());
    assert!(has_entry(&env, "admin1 (elevated)", "deployments_keep 3 (was 10)"), "{:?}", audit_texts(&env));
    let r = c.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"time_zone\":\"+02:00\",\"apps_enabled\":true}"));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((r.json().str("time_zone"), r.json().boolean("apps_enabled")), (Some("+02:00"), Some(true)));
    assert!(has_entry(&env, "admin1 (elevated)", "time_zone +02:00 (was UTC) in main"), "{:?}", audit_texts(&env));
    assert_eq!(c.get("/api/v1/dbs/main/catalog").json().str("time_zone"), Some("+02:00"), "the catalog reads the time zone the setting made");
    // the switches are IN the database, not in the system database
    {
        use store::Reader;
        let rec = env.sys().open_database("main").unwrap().unwrap().store().get(store::ks::DB_SETTINGS, settings::KEY).unwrap().expect("main's own settings record");
        // historical identifier (the project was "tfmd"); kept: the stored settings record's marker is inside every existing database
        assert_eq!(String::from_utf8(rec).unwrap(), r#"{"tfmd":"settings/1","scope":"database","overrides":{"apps_enabled":true,"time_zone":"+02:00"}}"#);
        assert!(env.sys().database().store().get(store::ks::SYS_SETTINGS, settings::KEY).unwrap().is_some());
        assert_eq!(env.sys().open_database("other").unwrap().unwrap().store().get(store::ks::DB_SETTINGS, settings::KEY).unwrap(), None, "another database is not touched");
    }
    let r = c.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"time_zone\":\"UTC\",\"apps_enabled\":false}"));
    assert_eq!(r.status, 200);
    {
        use store::Reader;
        assert_eq!(env.sys().open_database("main").unwrap().unwrap().store().get(store::ks::DB_SETTINGS, settings::KEY).unwrap(), None, "every value is the delivered one: no record");
    }
    // the settings survive a restart where they are
    let mut env = env;
    assert_eq!(env.sys().deployments_keep(), 3);
    env.restart();
    assert_eq!(env.sys().deployments_keep(), 3);
}

#[test]
fn losing_the_admin_role_ends_admin_mode_at_once() {
    let env = Env::new();
    let c = env.elevated("admin2");
    assert_eq!(c.get("/api/v1/system/users").status, 200);
    env.sys().set_admin_role("admin2", false, "test").unwrap();
    assert_denied(&c.get("/api/v1/system/users"), "role", "the role is gone");
    assert_eq!(c.get("/api/v1/system/session").json().str("role"), Some("none"));
    // Given the role again, the admin password is gone with it: it is set again at the next sign-in, never inherited.
    env.sys().set_admin_role("admin2", true, "test").unwrap();
    assert!(env.sys().user("admin2").unwrap().unwrap().admin_hash.is_none());
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "the admin mode of before does not come back");
    assert_eq!(c.elevate_with(ADMIN_PW, &code_at("admin2", 1)).code(), "auth.admin_password_not_set");
}

#[test]
fn without_admin_mode_an_admin_has_only_their_developer_and_user_rights() {
    let env = Env::new();
    let mut c = env.client();
    c.sign_in_fully("admin2");
    // No grant anywhere: no database, no file, whatever the role.
    let l = c.get("/api/v1/dbs").json();
    assert_eq!(l.arr("items").unwrap().len(), 0, "{}", l.to_text());
    assert_eq!(c.get("/api/v1/dbs/main/files").code(), "db.not_found");
    assert_eq!(c.elevate("admin2").status, 200);
    // In admin mode every database is listed for administration, with no role of the person's own,
    // and still no data: the admin role is not a way into the records.
    let l = c.get("/api/v1/dbs").json();
    let dbs = l.arr("items").unwrap();
    assert_eq!(dbs.len(), 2);
    assert!(dbs.iter().all(|d| d.get("role") == Some(&text::json::Json::Null)), "{}", l.to_text());
    assert_eq!(c.get("/api/v1/dbs/main/files").code(), "db.not_found");
    assert_eq!(c.get("/api/v1/dbs/main/files/f/records").code(), "db.not_found");
    // admin1 is also a developer of main: that is theirs with or without admin mode.
    let mut a = env.client();
    a.sign_in_fully("admin1");
    assert_eq!(a.get("/api/v1/dbs/main/files").status, 200);
    assert_eq!(a.get("/api/v1/dbs").json().arr("items").unwrap()[0].str("role"), Some("developer"));
}

// ---- the admin password -------------------------------------------------------------------------------

#[test]
fn the_admin_password_must_differ_from_the_sign_in_password_whichever_is_set_second() {
    let env = Env::new();
    let u = env.sys().user("admin1").unwrap().unwrap();
    assert!(u.admin_hash.as_deref().unwrap().starts_with("$argon2id$"), "an Argon2id hash like the sign-in password");
    assert_ne!(u.admin_hash.as_deref(), Some(u.hash.as_str()));
    // Setting it equal to the sign-in password: refused (compared by verifying, not by storing anything weaker).
    let e = env.sys().set_admin_password("admin1", PW, "test").unwrap_err();
    assert!(e.contains("differ"), "{}", e);
    // Setting the sign-in password equal to the admin password: refused.
    let e = env.sys().set_password("admin1", ADMIN_PW, false, "test").unwrap_err();
    assert!(e.contains("differ"), "{}", e);
    let mut c = env.client();
    c.sign_in_fully("admin1");
    let r = c.post("/api/v1/system/session/password", &format!("{{\"current\":\"{}\",\"new\":\"{}\"}}", PW, ADMIN_PW));
    assert_eq!((r.status, r.code()), (422, "password.not_acceptable".to_string()), "{}", r.text());
    // The role is needed, and so is the usual password rule.
    assert!(env.sys().set_admin_password("dev1", ADMIN_PW, "test").is_err(), "not an admin");
    assert!(env.sys().set_admin_password("admin1", "short", "test").is_err());
    // Changing it over the API: needs admin mode, and the sign-in password again.
    let body = format!("{{\"password\":\"{}\",\"admin_password\":\"a-different-admin-pw\"}}", PW);
    let r = c.post("/api/v1/system/session/admin-password", &body);
    assert_denied(&r, "admin_mode", "changing the admin password");
    assert_eq!(c.elevate("admin1").status, 200);
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"wrong-wrong-wrong\",\"admin_password\":\"a-different-admin-pw\"}");
    assert_eq!(r.status, 401);
    let r = c.post("/api/v1/system/session/admin-password", &body);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().boolean("elevated"), Some(true), "the session stays in admin mode, under the new password");
    assert_eq!(c.get("/api/v1/system/users").status, 200);
    // The old admin password no longer enters; the new one does.
    let mut d = env.client();
    d.sign_in_fully_at("admin1", 1);
    assert_eq!(d.elevate_with(ADMIN_PW, &code_at("admin1", 1)).code(), "auth.elevation_invalid");
    assert_eq!(d.elevate_with("a-different-admin-pw", &code_at("admin1", 1)).status, 200);
}

// ---- tokens ---------------------------------------------------------------------------------------------

#[test]
fn a_token_never_carries_admin_rights_cannot_be_elevated_and_an_admin_mints_none_above_developer() {
    let env = Env::new();
    // A token of an admin who is a developer: developer at most.
    let t = env.token_client("admin1", Level::Developer);
    assert_eq!(t.get("/api/v1/dbs/main/files").status, 200);
    for p in ["/api/v1/system/users", "/api/v1/system/audit", "/api/v1/system/settings", "/api/v1/dbs/main/audit", "/api/v1/dbs/main/settings"] {
        let r = t.get(p);
        assert_denied(&r, "role", p);
    }
    let r = t.post("/api/v1/system/session/elevate", &format!("{{\"admin_password\":\"{}\",\"code\":\"{}\"}}", ADMIN_PW, code_now("admin1")));
    assert_denied(&r, "scope", "a token cannot enter admin mode");
    assert_denied(&t.get("/api/v1/system/users"), "role", "still not an admin afterwards");
    // The system refuses to make one above developer: there is no admin role in a token.
    assert!(Level::parse_role("admin").is_none());
    env.api_on("user1", "main");
    env.api_on("dev1", "main");
    assert!(env.sys().create_token("user1", "main", Level::Developer, &all_scopes(), "x", auth_now() + 60_000, "t", "local").is_err(), "above the person's own role");
    // An admin in admin mode mints for others, at most their own role, never admin, by name or by any spelling.
    let a = env.elevated("admin1");
    for role in ["admin", "owner", "reader", "Admin", "root"] {
        let r = a.post("/api/v1/system/tokens", &format!("{{\"db\":\"main\",\"role\":\"{}\",\"user\":\"dev1\"}}", role));
        assert_eq!(r.status, 422, "{}: {}", role, r.text());
        let want = if matches!(role, "admin" | "owner" | "reader") { "role.retired" } else { "token.not_acceptable" };
        assert_eq!(r.code(), want, "{}: {}", role, r.text());
        assert_eq!(r.json().str("role"), Some(role), "{}", r.text());
        assert!(r.text().contains("developer"), "{}: the refusal must name the roles: {}", role, r.text());
    }
    let r = a.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"user\":\"dev1\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json().str("role"), Some("developer"));
}

// ---- the retired roles ----------------------------------------------------------------------------------

#[test]
fn the_old_role_names_are_refused_loudly_in_a_stored_system_database_and_nothing_is_mapped() {
    let dir = std::path::PathBuf::from(format!("/tmp/wmv-roles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let master = crypto::SecretKey::generate();
    {
        let sys = System::create(&dir, &master, auth::Config { moderate_hash: false, ..auth::Config::default() }).unwrap();
        sys.add_user("olga", "", PW, false, false, "t").unwrap();
        sys.set_grant("olga", "main", Some(Grant::new(Level::User)), "t").unwrap();
        // Records as an earlier version stored them: a reader, a per-database admin, the owner flag, and tokens.
        let user = |name: &str, role: &str, owner: bool| {
            format!("{{\"name\":\"{n}\",\"display\":\"{n}\",\"hash\":\"x\",\"totp\":null,\"state\":\"active\",\"created\":1,\"last_signin\":0,\"owner\":{o},\"ai\":false,\"locked_until\":0,\"grants\":{{\"main\":{{\"role\":\"{r}\",\"files\":{{}},\"decrypt\":{{}}}}}}}}", n = name, r = role, o = owner)
        };
        let token = |id: &str, role: &str| format!("{{\"id\":\"{}\",\"name\":\"\",\"user\":\"olga\",\"db\":\"main\",\"role\":\"{}\",\"created\":1,\"expires\":99999999999999,\"revoked\":false,\"hash\":\"h\"}}", id, role);
        let mut s = sys.database().session();
        s.write(store::ks::USERS, b"rex", user("rex", "reader", false).as_bytes()).unwrap();
        s.write(store::ks::USERS, b"ada", user("ada", "admin", false).as_bytes()).unwrap();
        s.write(store::ks::USERS, b"boss", user("boss", "user", true).as_bytes()).unwrap();
        s.write(auth::system_tokens_ks(), b"aaaaaaaaaaaa", token("aaaaaaaaaaaa", "owner").as_bytes()).unwrap();
    }
    // Opening says what is wrong, for every record, and tells the operator to reassign.
    let e = System::open(&dir, &master, auth::Config::default()).err().expect("a stored old role must stop the open");
    for want in ["rex", "reader", "ada", "boss", "owner", "aaaaaaaaaaaa", "reassign", "developer", "admin"] {
        assert!(e.contains(want), "the error lacks {:?}: {}", want, e);
    }
    assert!(!e.contains("olga"), "a good record is not blamed: {}", e);
    // Opened for repair (what the reassigning commands do), nothing is mapped: the old role is gone from the
    // person, listed in `retired`, and the owner flag gives no role.
    let repair = auth::Config { repair: true, ..auth::Config::default() };
    let sys = System::open(&dir, &master, repair).unwrap();
    let rex = sys.user("rex").unwrap().unwrap();
    assert!(rex.grants.is_empty() && rex.retired.len() == 1 && rex.retired[0].contains("reader"), "{:?}", rex);
    let boss = sys.user("boss").unwrap().unwrap();
    assert!(!boss.admin && boss.retired[0].contains("owner"), "{:?}", boss);
    assert!(sys.token("aaaaaaaaaaaa").unwrap().unwrap().revoked, "an old token is dead, not mapped");
    // The operator reassigns each, and then it opens normally.
    sys.set_grant("rex", "main", Some(Grant::new(Level::User)), "t").unwrap();
    sys.set_grant("ada", "main", Some(Grant::new(Level::Developer)), "t").unwrap();
    sys.set_admin_role("boss", true, "t").unwrap();
    sys.set_grant("boss", "main", Some(Grant::new(Level::Developer)), "t").unwrap();
    sys.revoke_token("aaaaaaaaaaaa", "t", "local").unwrap();
    drop(sys);
    let sys = System::open(&dir, &master, auth::Config::default()).unwrap();
    assert!(sys.user("boss").unwrap().unwrap().admin);
    assert_eq!(sys.user("ada").unwrap().unwrap().grants["main"].own_level(), Level::Developer);
    drop(sys);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- users reading raw records ---------------------------------------------------------------------------

#[test]
fn users_read_raw_is_off_as_delivered_and_only_an_admin_in_admin_mode_turns_it_on() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "f", &[("A", "text"), ("B", "text")]);
    assert_eq!(dev.put(&format!("{}/f/records/r1", RECS), &[("If-None-Match", "*")], &recn(&[("A", "v1"), ("B", "v2")])).status, 201);
    let mut u = env.client();
    u.sign_in("user1", PW);
    // A user: sees their own access, and none of the raw endpoints.
    let l = u.get("/api/v1/dbs").json();
    assert_eq!((l.arr("items").unwrap()[0].str("role"), l.arr("items").unwrap()[0].boolean("users_read_raw")), (Some("user"), Some(false)));
    let raw_off = |r: &Resp| (r.status, r.code(), r.reason(), r.json().str("gate").map(str::to_string)) == (403, "permission.denied".to_string(), "gate".to_string(), Some("users_read_raw".to_string()));
    assert!(raw_off(&u.get(&format!("{}/f/records/r1", RECS))));
    assert!(raw_off(&u.get(&format!("{}/f/records", RECS))));
    assert!(raw_off(&u.post("/api/v1/dbs/main/query", "{\"sentence\":\"COUNT F\"}")));
    assert!(raw_off(&u.post("/api/v1/dbs/main/query/explain", "{\"sentence\":\"COUNT F\"}")));
    assert!(raw_off(&u.get("/api/v1/dbs/main/events")));
    for (m, p) in [("GET", "/api/v1/dbs/main/files"), ("GET", "/api/v1/dbs/main/catalog"), ("GET", "/api/v1/dbs/main/programs"), ("POST", "/api/v1/dbs/main/deployments")] {
        let r = u.send(m, p, &[], if m == "GET" { None } else { Some("{}") });
        assert_denied(&r, "role", &format!("{} {}", m, p));
    }
    // The side doors are closed to a user: saved lists, calling code, the per-database OpenAPI (studio API section 0).
    for (m, p) in [("GET", "/api/v1/dbs/main/lists"), ("POST", "/api/v1/dbs/main/call/anything"), ("GET", "/api/v1/dbs/main/openapi.json")] {
        let r = u.send(m, p, &[], if m == "GET" { None } else { Some("{}") });
        assert_eq!((r.status, r.code()), (403, "permission.denied".to_string()), "{} {}: {}", m, p, r.text());
    }
    assert_eq!(u.get("/api/v1/system/session").json().str("role"), Some("none"));
    // Not a developer's, and not an unelevated admin's, to change.
    let mut p = env.client();
    p.sign_in_fully("dev1");
    assert_denied(&p.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":true}")), "role", "a developer");
    let mut a = env.client();
    a.sign_in_fully("admin1");
    assert_denied(&a.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":true}")), "admin_mode", "an admin outside admin mode");
    assert!(!env.sys().users_read_raw("main"));
    // In admin mode: changed, audited, and visible to the user.
    assert_eq!(a.elevate("admin1").status, 200);
    assert_eq!(a.get("/api/v1/dbs/main/settings").json().boolean("users_read_raw"), Some(false));
    let r = a.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":\"yes\"}"));
    assert_eq!((r.status, r.code()), (422, "settings.invalid".to_string()));
    let r = a.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":true}"));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(has_entry(&env, "admin1 (elevated)", "users_read_raw on"));
    assert_eq!(u.get("/api/v1/dbs").json().arr("items").unwrap()[0].boolean("users_read_raw"), Some(true));
    // On: the user READS records (the GET endpoints and the query endpoints), under the grants, and never writes.
    let r = u.get(&format!("{}/f/records/r1", RECS));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("v1"));
    assert_eq!(u.get(&format!("{}/f/records", RECS)).status, 200);
    let q = u.post("/api/v1/dbs/main/query", "{\"sentence\":\"COUNT F\"}");
    assert!(q.status != 403, "{}", q.text());
    assert_eq!(Sse::open(&u, "/api/v1/dbs/main/events", None).status, 200);
    let tag = r.header("etag").unwrap().to_string();
    assert_eq!(u.put(&format!("{}/f/records/r2", RECS), &[("If-None-Match", "*")], &recn(&[("A", "x")])).status, 403);
    assert_eq!(u.put(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)], &recn(&[("A", "x")])).status, 403);
    assert_eq!(u.patch(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)], &recn(&[("A", "x")])).status, 403);
    assert_eq!(u.delete(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)]).status, 403);
    assert_eq!(u.post(&format!("{}/f/records", RECS), &recn(&[("A", "x")])).status, 403);
    assert_eq!(u.post("/api/v1/dbs/main/batch", "{\"items\":[]}").status, 403);
    assert_eq!(u.get("/api/v1/dbs/main/catalog").status, 403, "the catalog stays a developer's");
    assert_eq!(dev.get(&format!("{}/f/records/r1", RECS)).text(), r.text(), "nothing was written");
    // The grants still narrow: a file taken away stays taken away.
    let mut g = Grant::new(Level::User);
    g.files.insert("f".into(), Rights::of(&[Right::Update]));
    env.sys().set_grant("user1", "main", Some(g), "test").unwrap();
    assert_eq!(u.get(&format!("{}/f/records/r1", RECS)).status, 403);
    env.sys().set_grant("user1", "main", Some(Grant::new(Level::User)), "test").unwrap();
    assert_eq!(u.get(&format!("{}/f/records/r1", RECS)).status, 200);
    // Off again: the same refusal as at the start.
    let r = a.send("PATCH", "/api/v1/dbs/main/settings", &[], Some("{\"users_read_raw\":false}"));
    assert_eq!(r.status, 200);
    assert!(raw_off(&u.get(&format!("{}/f/records/r1", RECS))));
    assert!(has_entry(&env, "admin1 (elevated)", "users_read_raw off"));
    // The setting belongs to its database: another one is not changed.
    assert!(!env.sys().users_read_raw("other"));
    assert_eq!(a.get("/api/v1/dbs/nodb/settings").code(), "db.not_found");
}

// ---- the first sign-in of a new admin -------------------------------------------------------------------

#[test]
fn the_first_sign_in_of_a_new_admin_goes_password_then_second_factor_then_admin_password() {
    let env = Env::new();
    // As the installer leaves the first admin: the role, a one-time password, developer of main.
    env.sys().add_user("nina", "", "one-time-secret", true, true, "wmv install").unwrap();
    env.sys().set_grant("nina", "main", Some(Grant::new(Level::Developer)), "wmv install").unwrap();
    let mut c = env.client();
    let r = c.sign_in("nina", "one-time-secret");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!((j.str("state"), j.str("role"), j.boolean("elevated")), (Some("password_change"), Some("admin"), Some(false)));
    // Step 1: until the password is changed, every other call is refused, with the same stable code.
    for (m, p) in [("GET", "/api/v1/dbs"), ("GET", "/api/v1/dbs/main/files"), ("POST", "/api/v1/system/session/elevate"), ("GET", "/api/v1/system/tokens")] {
        let r = c.send(m, p, &[], if m == "GET" { None } else { Some("{}") });
        assert_eq!((r.status, r.code()), (401, "auth.password_change_required".to_string()), "{} {}", m, p);
    }
    for p in ["/api/v1/system/session/totp", "/api/v1/system/session/admin-password"] {
        let r = c.post(p, "{}");
        assert_eq!((r.status, r.code()), (401, "auth.password_change_required".to_string()), "{}", p);
    }
    let r = c.post("/api/v1/system/session/password", "{\"current\":\"one-time-secret\",\"new\":\"my-own-long-password\"}");
    assert_eq!(r.status, 200, "{}", r.text());
    // Step 2: the second factor.
    assert_eq!(r.json().str("state"), Some("mfa_enrol"));
    assert_eq!(c.get("/api/v1/dbs").code(), "auth.mfa_enrol_required");
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"my-own-long-password\",\"admin_password\":\"an-admin-password-1\"}");
    assert_eq!((r.status, r.code()), (401, "auth.mfa_enrol_required".to_string()), "the admin password comes after the second factor");
    let r = c.post("/api/v1/system/session/totp", "{}");
    let secret = auth::totp::base32_decode(r.json().str("secret").unwrap()).unwrap();
    let code = format!("{:06}", auth::totp::totp(&secret, auth_now() / 1000, 6));
    let r = c.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code));
    assert_eq!(r.status, 200, "{}", r.text());
    // Step 3: the admin password; nothing else works before it.
    assert_eq!(r.json().str("state"), Some("admin_password"));
    assert_eq!(r.json().boolean("admin_password_set"), Some(false));
    assert_eq!(c.get("/api/v1/dbs").code(), "auth.admin_password_required");
    let r = c.post("/api/v1/system/session/elevate", &format!("{{\"admin_password\":\"an-admin-password-1\",\"code\":\"{}\"}}", code));
    assert_eq!((r.status, r.code()), (401, "auth.admin_password_required".to_string()));
    assert_eq!(env.sys().user("nina").unwrap().unwrap().last_signin, 0, "not signed in until every step is done");
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"a-wrong-password\",\"admin_password\":\"an-admin-password-1\"}");
    assert_eq!(r.status, 401);
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"my-own-long-password\",\"admin_password\":\"my-own-long-password\"}");
    assert_eq!((r.status, r.code()), (422, "password.not_acceptable".to_string()), "must differ: {}", r.text());
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"my-own-long-password\",\"admin_password\":\"short\"}");
    assert_eq!(r.status, 422);
    let r = c.post("/api/v1/system/session/admin-password", "{\"password\":\"my-own-long-password\",\"admin_password\":\"an-admin-password-1\"}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("state"), Some("active"));
    assert_eq!(r.json().boolean("admin_password_set"), Some(true));
    assert!(env.sys().user("nina").unwrap().unwrap().last_signin > 0);
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    // Done: working with their own rights, and admin mode with the new admin password (a new code: this one was used).
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "working with their own rights");
    let next = format!("{:06}", auth::totp::totp(&secret, auth_now() / 1000 + 30, 6));
    let r = c.post("/api/v1/system/session/elevate", &format!("{{\"admin_password\":\"an-admin-password-1\",\"code\":\"{}\"}}", next));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(c.get("/api/v1/system/users").status, 200);
    // The next sign-in: password, code, and the session is active at once (nothing owed).
    let mut d = env.client();
    assert_eq!(d.sign_in("nina", "my-own-long-password").json().str("state"), Some("mfa_required"));
}

// ---- what a restart must not forget ----------------------------------------------------------------------

#[test]
fn an_elevation_lock_set_before_a_restart_still_refuses_after_it_and_unlock_clears_it() {
    let mut env = Env::new();
    {
        let c = signed_in(&env, "admin1");
        for i in 1..=4 {
            assert_eq!(c.elevate_with("not-the-admin-password", &code_now("admin1")).status, 401, "failure {}", i);
        }
        assert_eq!(c.elevate_with("not-the-admin-password", &code_now("admin1")).code(), "auth.elevation_locked");
    }
    env.restart();
    let mut c = env.client();
    c.sign_in_fully_at("admin1", 1);
    let r = c.elevate("admin1");
    assert_eq!((r.status, r.code()), (429, "auth.elevation_locked".to_string()), "{}", r.text());
    assert!(r.header("retry-after").is_some());
    // Local administration's unlock clears the lock.
    env.sys().set_locked("admin1", false, "test").unwrap();
    assert_eq!(c.elevate("admin1").status, 200);
    // A success reset the count, and that survives a restart too: four failures do not lock ...
    env.restart();
    let mut c = env.client();
    c.sign_in_fully_at("admin2", 0);
    for _ in 0..4 {
        assert_eq!(c.elevate_with("nope-nope-nope", &code_now("admin2")).status, 401);
    }
    // ... and four before a restart plus one after make five.
    env.restart();
    let mut c = env.client();
    c.sign_in_fully_at("admin2", 1);
    assert_eq!(c.elevate_with("nope-nope-nope", &code_now("admin2")).code(), "auth.elevation_locked");
}

#[test]
fn the_sign_in_failure_count_and_lock_survive_a_restart_and_unlock_clears_them() {
    let mut env = Env::new();
    let wrong = |env: &Env| env.client().sign_in("user1", "wrong-password-here");
    for _ in 0..4 {
        assert_eq!(wrong(&env).status, 401);
    }
    env.restart();
    assert_eq!(wrong(&env).status, 401, "the fifth wrong password");
    let r = wrong(&env);
    assert_eq!((r.status, r.code()), (429, "auth.locked".to_string()), "four before a restart and one after must lock");
    env.restart();
    let r = env.client().sign_in("user1", PW);
    assert_eq!((r.status, r.code()), (429, "auth.locked".to_string()), "a lock set before a restart must hold after it");
    assert!(r.header("retry-after").is_some());
    // The lock-out is in `SIGNIN_STATE` (the failures and the end of the lock), not on the user's record.
    {
        use store::Reader;
        let state = env.sys().database().store().get(store::ks::SIGNIN_STATE, b"user1").unwrap().expect("the lock-out is kept in SIGNIN_STATE");
        let lock = settings::state::decode_lock(settings::state::LockKind::Signin, &state).unwrap();
        assert!(lock.locked_until > 0 && lock.failures == 0, "{:?}", lock);
        let stored = String::from_utf8(env.sys().database().store().get(store::ks::USERS, b"user1").unwrap().unwrap()).unwrap();
        assert!(!stored.contains("locked_until"), "the user's record does not carry the lock-out: {}", stored);
        assert_eq!(env.sys().user("user1").unwrap().unwrap().locked_until, lock.locked_until, "the system reads it for the person");
    }
    env.sys().set_locked("user1", false, "test").unwrap();
    {
        use store::Reader;
        assert!(env.sys().database().store().get(store::ks::SIGNIN_STATE, b"user1").unwrap().is_none(), "unlock clears the record");
        assert_eq!(env.sys().user("user1").unwrap().unwrap().locked_until, 0);
    }
    assert_eq!(env.client().sign_in("user1", PW).status, 200);
    // A good sign-in cleared the count: it survives a restart as zero.
    env.restart();
    for _ in 0..4 {
        assert_eq!(wrong(&env).status, 401);
    }
    assert_eq!(env.client().sign_in("user1", PW).status, 200);
}

#[test]
fn a_code_accepted_before_a_restart_is_refused_after_it_for_sign_in_and_for_elevation() {
    Env::stable_step();
    let mut env = Env::new();
    let c = signed_in(&env, "admin1");
    assert_eq!(c.elevate("admin1").status, 200);
    env.restart();
    // Sign-in's second factor: the same code is a replay.
    let mut d = env.client();
    assert_eq!(d.sign_in("admin1", PW).json().str("state"), Some("mfa_required"));
    let r = d.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code_now("admin1")));
    assert_eq!(r.status, 401, "a used sign-in code worked again after a restart: {}", r.text());
    // Elevation's: the same code is refused too, the next step is accepted.
    let mut e = env.client();
    e.sign_in_fully_at("admin1", 1);
    assert_eq!(e.elevate("admin1").code(), "auth.elevation_invalid", "a used elevation code worked again after a restart");
    assert_eq!(e.elevate_with(ADMIN_PW, &code_at("admin1", 1)).status, 200);
}

#[test]
fn the_code_that_confirms_an_enrolment_cannot_be_replayed_to_sign_in() {
    Env::stable_step();
    let mut env = Env::new();
    env.sys().add_user("nina", "", PW, false, false, "test").unwrap();
    env.sys().set_totp("nina", &secret_of("nina"), "test").unwrap();
    env.sys().note_enrolment_step("nina", auth_now() / 30_000).unwrap();
    for restarts in 0..2 {
        let mut c = env.client();
        assert_eq!(c.sign_in("nina", PW).json().str("state"), Some("mfa_required"));
        let r = c.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code_now("nina")));
        assert_eq!(r.status, 401, "after {} restarts: {}", restarts, r.text());
        env.restart();
    }
}

#[test]
fn a_system_database_from_before_the_persisted_state_opens_cleanly_with_missing_state_as_zero() {
    let mut env = Env::new();
    // Remove every key this change added, as a database written earlier lacks them.
    {
        let mut s = env.sys().database().session();
        for k in ["signin/admin1", "elev/admin1", "signin/admin2", "elev/admin2"] {
            let _ = s.delete(store::ks::TOTP_STEPS, k.as_bytes());
        }
        let _ = s.delete(store::ks::ELEVATE_STATE, b"admin1");
    }
    env.restart();
    let mut c = env.client();
    c.sign_in_fully("admin1");
    assert_eq!(c.elevate("admin1").status, 200, "no stored step and no stored failures mean zero");
    assert_eq!(c.elevate_with("nope-nope-nope", &code_at("admin1", 1)).status, 401);
}
