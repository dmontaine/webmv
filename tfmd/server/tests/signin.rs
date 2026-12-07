// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Sign-in, lock-out, second factor, sessions, cookie attributes, CSRF.

mod common;

use auth::jx::Get;
use common::*;
use std::time::Duration;

#[test]
fn signin_ok_gives_a_session_and_the_cookie_has_the_right_attributes() {
    let env = Env::new();
    let mut c = env.client();
    let r = c.sign_in("user1", PW);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.str("state"), Some("active"));
    assert!(j.str("csrf").is_some_and(|s| s.len() >= 20));
    let sc = r.header("set-cookie").unwrap();
    assert!(sc.starts_with("__Host-wmv="), "{}", sc);
    for attr in ["Path=/", "HttpOnly", "Secure", "SameSite=Strict"] {
        assert!(sc.contains(attr), "{} missing from {}", attr, sc);
    }
    assert!(!sc.contains("Domain"), "a __Host- cookie has no Domain: {}", sc);
    // 256-bit id: 43 base64url characters.
    let id = sc.split(';').next().unwrap().split_once('=').unwrap().1;
    assert_eq!(id.len(), 43);
    let r = c.get("/api/v1/dbs");
    assert_eq!(r.status, 200);
    assert!(r.json().get("databases").is_none(), "a list is {{items, next}}: {}", r.text());
    assert_eq!(r.json().arr("items").unwrap().len(), 1);
}

#[test]
fn wrong_password_and_unknown_user_give_the_same_answer() {
    let env = Env::new();
    let mut c = env.client();
    let a = c.sign_in("user1", "wrong-password-here");
    let b = c.sign_in("no-such-user", "wrong-password-here");
    assert_eq!((a.status, a.code()), (401, "auth.invalid_credentials".to_string()));
    assert_eq!((b.status, b.code()), (401, "auth.invalid_credentials".to_string()));
    assert_eq!(a.json().str("detail"), b.json().str("detail"));
    assert!(a.header("set-cookie").is_none());
}

#[test]
fn five_failures_lock_the_user_out_and_it_is_audited() {
    let env = Env::with(Opts { lockout_ms: Some(1500), ..Opts::default() });
    let mut c = env.client();
    for _ in 0..5 {
        assert_eq!(c.sign_in("user1", "wrong-password-here").status, 401);
    }
    // Locked: even the right password is refused.
    let r = c.sign_in("user1", PW);
    assert_eq!(r.status, 429, "{}", r.text());
    assert_eq!(r.code(), "auth.locked");
    let wait: u64 = r.header("retry-after").expect("a time to wait").parse().unwrap();
    assert!((1..=2).contains(&wait), "Retry-After is whole seconds: {}", wait);
    let entries = env.sys().journals().audit.entries(0, 1000).unwrap();
    assert!(entries.iter().any(|(_, e)| e.actor == "user1" && String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).contains("locked out")), "no lock-out entry");
    // After the time, the right password works again.
    std::thread::sleep(Duration::from_millis(1700));
    assert_eq!(c.sign_in("user1", PW).status, 200);
}

#[test]
fn an_administrator_lock_holds_until_unlocked() {
    let env = Env::new();
    env.sys().set_locked("user1", true, "test").unwrap();
    let mut c = env.client();
    // A person an administrator locked is told what anyone is told whose password is wrong: no hint that the name exists.
    let r = c.sign_in("user1", PW);
    assert_eq!((r.status, r.code()), (401, "auth.invalid_credentials".to_string()), "{}", r.text());
    assert!(r.header("retry-after").is_none());
    env.sys().set_locked("user1", false, "test").unwrap();
    assert_eq!(c.sign_in("user1", PW).status, 200);
}

#[test]
fn a_session_of_a_user_locked_afterwards_stops_working() {
    let env = Env::new();
    let mut c = env.client();
    assert_eq!(c.sign_in("user1", PW).status, 200);
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    env.sys().set_locked("user1", true, "test").unwrap();
    assert_eq!(c.get("/api/v1/dbs").status, 401);
}

#[test]
fn second_factor_is_required_for_admins_and_codes_work_once() {
    let env = Env::new();
    let mut c = env.client();
    let r = c.sign_in("admin1", PW);
    assert_eq!(r.json().str("state"), Some("mfa_required"));
    // Nothing else works before the code.
    let r = c.get("/api/v1/dbs");
    assert_eq!((r.status, r.code()), (401, "auth.mfa_required".to_string()));
    // A wrong code is refused.
    let r = c.post("/api/v1/system/session/totp", "{\"code\":\"000000\"}");
    assert_eq!(r.status, 401, "{}", r.text());
    // The right one is accepted ...
    let code = code_now("admin1");
    let r = c.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("state"), Some("active"));
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    // ... but the same code is not accepted again in another sign-in (replay).
    let mut c2 = env.client();
    assert_eq!(c2.sign_in("admin1", PW).json().str("state"), Some("mfa_required"));
    let r = c2.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code));
    assert_eq!(r.status, 401, "a used code must not work twice: {}", r.text());
}

#[test]
fn enrolment_of_a_second_factor_for_an_admin_without_one() {
    let env = Env::new();
    env.sys().add_user("newadmin", "", PW, true, false, "test").unwrap();
    let mut c = env.client();
    let r = c.sign_in("newadmin", PW);
    assert_eq!(r.json().str("state"), Some("mfa_enrol"));
    assert_eq!(c.get("/api/v1/dbs").code(), "auth.mfa_enrol_required");
    let r = c.post("/api/v1/system/session/totp", "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    let b32 = r.json().str("secret").unwrap().to_string();
    assert!(r.json().str("uri").unwrap().starts_with("otpauth://totp/"));
    let secret = auth::totp::base32_decode(&b32).unwrap();
    let code = format!("{:06}", auth::totp::totp(&secret, auth_now() / 1000, 6));
    let r = c.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code));
    assert_eq!(r.status, 200, "{}", r.text());
    // The admin password is the last step of the first sign-in.
    assert_eq!(r.json().str("state"), Some("admin_password"));
    assert_eq!(c.get("/api/v1/dbs").code(), "auth.admin_password_required");
    let r = c.post("/api/v1/system/session/admin-password", &format!("{{\"password\":\"{}\",\"admin_password\":\"{}\"}}", PW, ADMIN_PW));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("state"), Some("active"));
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    // Enrolled: the next sign-in asks for a code.
    let mut c2 = env.client();
    assert_eq!(c2.sign_in("newadmin", PW).json().str("state"), Some("mfa_required"));
}

#[test]
fn a_password_set_by_an_administrator_must_be_changed_first() {
    let env = Env::new();
    env.sys().add_user("temp", "", "one-time-secret", false, true, "test").unwrap();
    env.sys().set_grant("temp", "main", Some(auth::Grant::new(auth::Level::User)), "test").unwrap();
    let mut c = env.client();
    let r = c.sign_in("temp", "one-time-secret");
    assert_eq!(r.json().str("state"), Some("password_change"));
    assert_eq!(c.get("/api/v1/dbs").code(), "auth.password_change_required");
    let r = c.post("/api/v1/system/session/password", "{\"current\":\"nope-nope-nope\",\"new\":\"a-new-password-1\"}");
    assert_eq!(r.status, 401);
    let r = c.post("/api/v1/system/session/password", "{\"current\":\"one-time-secret\",\"new\":\"short\"}");
    assert_eq!((r.status, r.code()), (422, "password.not_acceptable".to_string()));
    let r = c.post("/api/v1/system/session/password", "{\"current\":\"one-time-secret\",\"new\":\"a-new-password-1\"}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("state"), Some("active"));
    assert_eq!(c.get("/api/v1/dbs").status, 200);
    let mut c2 = env.client();
    assert_eq!(c2.sign_in("temp", "one-time-secret").status, 401);
    assert_eq!(c2.sign_in("temp", "a-new-password-1").status, 200);
}

#[test]
fn a_session_ends_after_the_idle_time() {
    // P1 (R8): the idle time is the system setting (whole seconds, the least is one), set before the server starts
    let env = Env::with(Opts { settings: vec![("session_idle_seconds", "2")], ..Opts::default() });
    let mut c = env.client();
    c.sign_in("user1", PW);
    // Activity keeps it alive past the idle time measured from the sign-in ...
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(c.get("/api/v1/dbs").status, 200);
    }
    // ... and idleness ends it.
    std::thread::sleep(Duration::from_millis(3000));
    let r = c.get("/api/v1/dbs");
    assert_eq!((r.status, r.code()), (401, "auth.required".to_string()));
}

#[test]
fn a_session_ends_at_its_absolute_time_however_active() {
    let env = Env::with(Opts { settings: vec![("session_absolute_seconds", "3")], ..Opts::default() });
    let mut c = env.client();
    c.sign_in("user1", PW);
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(c.get("/api/v1/dbs").status, 200);
    }
    std::thread::sleep(Duration::from_millis(2000));
    assert_eq!(c.get("/api/v1/dbs").status, 401);
}

#[test]
fn state_changing_requests_need_the_csrf_token() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "csrf", &[("A", "text")]);
    let mut c = env.client();
    c.sign_in("dev2", PW);
    let good = c.csrf.clone().unwrap();
    let path = format!("{}/csrf/records/a", RECS);
    // Without the header: refused. With a wrong one: refused.
    c.csrf = None;
    let r = c.put(&path, &[("If-None-Match", "*")], &recn(&[("A", "x")]));
    assert_eq!((r.status, r.code()), (403, "auth.csrf".to_string()));
    let r = c.put(&path, &[("If-None-Match", "*"), ("X-CSRF-Token", "not-the-token")], &recn(&[("A", "x")]));
    assert_eq!((r.status, r.code()), (403, "auth.csrf".to_string()));
    // Reads need none; the right token works.
    assert_eq!(c.get(&format!("{}/csrf/records", RECS)).status, 200);
    let r = c.put(&path, &[("If-None-Match", "*"), ("X-CSRF-Token", &good)], &recn(&[("A", "x")]));
    assert_eq!(r.status, 201, "{}", r.text());
    // A bearer token has no cookie to forge, so it sends none.
    let r = dev.put(&format!("{}/csrf/records/b", RECS), &[("If-None-Match", "*")], &recn(&[("A", "y")]));
    assert_eq!(r.status, 201, "{}", r.text());
}

#[test]
fn signing_out_ends_the_session_and_clears_the_cookie() {
    let env = Env::new();
    let mut c = env.client();
    c.sign_in("user1", PW);
    let r = c.delete("/api/v1/system/session", &[]);
    assert_eq!(r.status, 204);
    assert!(r.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(c.get("/api/v1/dbs").status, 401);
}

#[test]
fn every_signin_failure_and_lockout_and_signout_is_in_the_audit_journal() {
    let env = Env::new();
    let mut c = env.client();
    c.sign_in("user1", "wrong-password-here");
    c.sign_in("ghost", "wrong-password-here");
    c.sign_in("user1", PW);
    c.delete("/api/v1/system/session", &[]);
    let list = env.sys().journals().audit.entries(0, 1000).unwrap();
    let find = |actor: &str, text: &str| list.iter().any(|(_, e)| e.actor == actor && e.action == journal::audit::Action::SignIn && String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).contains(text));
    assert!(find("user1", "wrong password"));
    assert!(find("ghost", "unknown user"));
    assert!(find("user1", "signed in"));
    assert!(find("user1", "signed out"));
    // An admin in admin mode reads them through the API, too.
    let o = env.elevated("admin2");
    let r = o.get("/api/v1/system/audit?page_size=1000");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("unknown user"));
}

#[test]
fn rate_limit_on_signin_per_address() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.api.signin_per_min = 5), ..Opts::default() });
    let mut c = env.client();
    let mut last = 0;
    for _ in 0..8 {
        last = c.sign_in("user1", "wrong-password-here").status;
    }
    assert_eq!(last, 429);
}
