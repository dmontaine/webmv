// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! E3b: the console's files and their headers, and the API the console's administration pages
//! use (users, grants, sessions, id search, streams that end with their session).

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    ("/", "text/html; charset=utf-8"),
    ("/console/app.js", "text/javascript; charset=utf-8"),
    ("/console/api.js", "text/javascript; charset=utf-8"),
    ("/console/dom.js", "text/javascript; charset=utf-8"),
    ("/console/pages.js", "text/javascript; charset=utf-8"),
    ("/console/admin.js", "text/javascript; charset=utf-8"),
    ("/console/qr.js", "text/javascript; charset=utf-8"),
    ("/console/console.css", "text/css; charset=utf-8"),
];

#[test]
fn the_console_files_are_served_with_a_strict_content_security_policy() {
    let env = Env::new();
    let c = env.client();
    for (path, ctype) in FILES {
        let r = c.get(path);
        assert_eq!(r.status, 200, "{}", path);
        assert_eq!(r.header("content-type"), Some(*ctype), "{}", path);
        let csp = r.header("content-security-policy").unwrap_or_else(|| panic!("no CSP on {}", path));
        for want in ["default-src 'self'", "script-src 'self'", "style-src 'self'", "frame-ancestors 'none'", "object-src 'none'", "base-uri 'none'"] {
            assert!(csp.contains(want), "{} lacks {} in {}", path, want, csp);
        }
        for bad in ["unsafe-inline", "unsafe-eval", "http:", "https:", " *"] {
            assert!(!csp.contains(bad), "{} has {} in {}", path, bad, csp);
        }
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(r.header("x-frame-options"), Some("DENY"));
        assert_eq!(r.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(r.header("cross-origin-opener-policy"), Some("same-origin"));
        assert!(r.header("permissions-policy").unwrap().contains("camera=()"));
        assert_eq!(r.header("cache-control"), Some("no-store"));
        assert!(!r.body.is_empty() && r.body.len() < 200_000);
    }
    // The page is the same at / and /index.html; unknown files and other methods are not served.
    assert_eq!(c.get("/index.html").body, c.get("/").body);
    assert_eq!(c.get("/console/nothing.js").status, 404);
    assert_eq!(c.get("/console/../etc/passwd").status, 404);
    assert_eq!(c.send("POST", "/", &[], Some("{}")).status, 404);
    // API answers keep the strict "nothing at all" policy.
    assert!(c.get("/health").header("content-security-policy").unwrap().starts_with("default-src 'none'"));
}

#[test]
fn vendor_assets_are_cached_for_long_and_everything_else_is_not() {
    let env = Env::new();
    let c = env.client();
    for name in ["cspstyle.js", "univer.js", "univer.css", "NOTICES.txt"] {
        let r = c.get(&format!("/vendor/{}", name));
        assert_eq!(r.status, 200, "{}", name);
        assert_eq!(r.header("cache-control"), Some("public, max-age=31536000, immutable"), "{}", name);
        // A long cache never loosens the other headers.
        assert!(r.header("content-security-policy").unwrap().contains("default-src 'self'"));
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    }
    // The console's own files, the API and unknown vendor names stay no-store.
    for path in ["/", "/console/app.js", "/console/console.css", "/health", "/llms.txt", "/vendor/nothing.js"] {
        let r = c.get(path);
        assert_eq!(r.header("cache-control"), Some("no-store"), "{}", path);
    }
}

#[test]
fn the_console_has_no_inline_script_or_style_and_calls_nothing_foreign() {
    let env = Env::new();
    let c = env.client();
    let html = c.get("/").text();
    assert_eq!(html.matches("<script").count(), 1);
    assert!(html.contains("<script type=\"module\" src=\"/console/app.js\">"));
    assert!(!html.contains(" style=") && !html.contains("<style"), "inline style");
    for on in [" onclick=", " onload=", " onerror=", " onsubmit="] {
        assert!(!html.contains(on), "inline handler {}", on);
    }
    assert!(!html.contains("http://") && !html.contains("https://"), "a foreign address in the page");
    for (path, _) in FILES.iter().skip(1) {
        let src = c.get(path).text();
        for bad in ["innerHTML", "outerHTML", "insertAdjacentHTML", "eval(", "new Function", "document.write", "javascript:", "setAttribute('style'", "localStorage", "sessionStorage", "document.cookie"] {
            assert!(!src.contains(bad), "{} uses {}", path, bad);
        }
        // Every address in a script or style sheet is this server's own (or an XML namespace name).
        for (i, _) in src.match_indices("http") {
            let rest = &src[i..];
            if rest.starts_with("http://") || rest.starts_with("https://") {
                assert!(rest.starts_with("http://www.w3.org/2000/svg"), "{}: foreign address {}", path, &rest[..40.min(rest.len())]);
            }
        }
        assert!(src.contains("WebMV - Web Multi-value Database. Copyright (c) Donald Montaine."), "{} has no licence header", path);
    }
}

#[test]
fn the_session_can_be_read_again_after_a_page_reload() {
    let env = Env::new();
    let mut c = env.client();
    assert_eq!(c.get("/api/v1/system/session").status, 401);
    let r = c.sign_in("user1", PW);
    let s = c.get("/api/v1/system/session");
    assert_eq!(s.status, 200);
    assert_eq!(s.json().str("csrf"), r.json().str("csrf"));
    assert_eq!(s.json().str("state"), Some("active"));
    assert_eq!(s.json().str("user"), Some("user1"));
}

#[test]
fn search_by_id_prefix_pages_through_the_matches_only() {
    let env = Env::new();
    let d = env.token_client("dev1", Level::Developer);
    make_described(&d, "f", &[("A", "text")]);
    for id in ["apple", "apricot", "banana", "app1", "app2", "b"] {
        assert_eq!(d.put(&format!("{}/f/records/{}", RECS, id), &[("If-None-Match", "*")], &recn(&[("A", "x")])).status, 201);
    }
    let ids = |q: &str| -> Vec<String> { d.get(&format!("{}/f/records?{}", RECS, q)).json().arr("items").unwrap().iter().map(|r| r.str("id").unwrap().to_string()).collect() };
    assert_eq!(ids("prefix=ap"), vec!["app1", "app2", "apple", "apricot"]);
    assert_eq!(ids("prefix=app"), vec!["app1", "app2", "apple"]);
    assert_eq!(ids("prefix=ap&page_size=2"), vec!["app1", "app2"]);
    let first = d.get(&format!("{}/f/records?prefix=ap&page_size=2", RECS)).json();
    let next = first.str("next").expect("a next page").to_string();
    assert_eq!(ids(&format!("prefix=ap&page_size=2&cursor={}", next)), vec!["apple", "apricot"]);
    // `after` and `limit` page nothing any more: `after` is refused naming the cursor
    let r = d.get(&format!("{}/f/records?prefix=ap&after=app2", RECS));
    assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}", r.text());
    assert!(r.text().contains("cursor"), "{}", r.text());
    assert_eq!(ids("prefix=zzz"), Vec::<String>::new());
    assert_eq!(ids("prefix=b"), vec!["b", "banana"]);
}

/// An admin who holds no database grant, in admin mode.
fn admin_mode(env: &Env) -> Client {
    env.elevated("admin2")
}

#[test]
fn an_admin_in_admin_mode_creates_resets_locks_and_removes_users() {
    let env = Env::new();
    let o = admin_mode(&env);
    // A generated one-time password, shown once; the user must change it at the first sign-in.
    let r = o.post("/api/v1/system/users", "{\"name\":\"carol\",\"display\":\"Carol\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    let pw = r.json().str("one_time_password").unwrap().to_string();
    assert!(pw.len() >= 20);
    assert_eq!(o.post("/api/v1/system/users", "{\"name\":\"carol\"}").status, 422);
    assert_eq!(o.post("/api/v1/system/users", "{\"name\":\"Bad Name\"}").status, 422);
    let mut c = env.client();
    assert_eq!(c.sign_in("carol", &pw).json().str("state"), Some("password_change"));
    // A grant, a token, a lock, a reset.
    assert_eq!(o.put("/api/v1/system/users/carol/grants/main", &[], "{\"role\":\"user\"}").status, 200);
    let tc = env.token_client("carol", Level::User);
    // (the token works in its database: a user is refused the developer role's lists, which is how it shows)
    assert_eq!(tc.get("/api/v1/dbs/main/lists").status, 403);
    let r = o.send("PATCH", "/api/v1/system/users/carol", &[], Some("{\"locked\":true}"));
    assert_eq!(r.json().get("user").unwrap().str("state"), Some("locked"));
    assert_eq!(tc.get("/api/v1/dbs/main/lists").status, 401);
    // a person an administrator locked is told what a wrong password is told
    let r = c.sign_in("carol", &pw);
    assert_eq!((r.status, r.code()), (401, "auth.invalid_credentials".to_string()), "{}", r.text());
    o.send("PATCH", "/api/v1/system/users/carol", &[], Some("{\"locked\":false}"));
    let r = o.send("PATCH", "/api/v1/system/users/carol", &[], Some("{\"reset_password\":true}"));
    let pw2 = r.json().str("one_time_password").unwrap().to_string();
    assert_ne!(pw, pw2);
    assert_eq!(c.sign_in("carol", &pw).status, 401, "the old password still works");
    assert_eq!(c.sign_in("carol", &pw2).json().str("state"), Some("password_change"));
    // Removal: deactivated, credentials, grants and tokens gone, the record stays.
    let carol_token = env.token_client("carol", Level::User);
    assert_eq!(carol_token.get("/api/v1/dbs").status, 200);
    assert_eq!(o.delete("/api/v1/system/users/carol", &[]).status, 204);
    assert_eq!(carol_token.get("/api/v1/dbs").status, 401, "a token outlived its user");
    assert_eq!(c.get("/api/v1/dbs").status, 401, "a session outlived its user");
    assert_eq!(c.sign_in("carol", &pw2).status, 401);
    let u = env.sys().user("carol").unwrap().expect("the record stays");
    assert_eq!((u.state, u.hash.as_str(), u.grants.len(), u.totp.is_none()), (auth::State::Removed, "", 0, true));
    assert!(env.sys().tokens().unwrap().iter().filter(|t| t.user == "carol").all(|t| t.revoked));
    let list = o.get("/api/v1/system/users").json();
    let carol = list.arr("items").unwrap().iter().find(|u| u.str("name") == Some("carol")).unwrap();
    assert_eq!(carol.str("state"), Some("removed"));
    assert_eq!(o.delete("/api/v1/system/users/carol", &[]).status, 404);
    assert_eq!(o.put("/api/v1/system/users/carol/grants/main", &[], "{\"role\":\"user\"}").status, 404);
    assert_eq!(o.post("/api/v1/system/users", "{\"name\":\"carol\"}").status, 422, "a removed name is not reused");
    // The audit trail names her, before and after.
    let a = env.sys().journals().audit.entries(0, 5000).unwrap();
    assert!(a.iter().any(|(_, e)| e.record_id == b"carol" && String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).contains("user removed")));
    assert!(a.iter().any(|(_, e)| e.record_id == b"carol" && String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).contains("user created")));
}

#[test]
fn an_admin_in_admin_mode_manages_every_users_grants_and_nobody_else_does() {
    let env = Env::new();
    env.sys().set_grant("user1", "other", Some(Grant::new(Level::User)), "test").unwrap();
    let mut a = env.client();
    a.sign_in_fully("admin2");
    // Holding the admin role is not enough: out of admin mode the person has only their own rights (none here).
    for (m, p) in [("GET", "/api/v1/system/users"), ("POST", "/api/v1/system/users"), ("DELETE", "/api/v1/system/users/user1"), ("PUT", "/api/v1/system/users/nobody/grants/main")] {
        let r = a.send(m, p, &[], Some("{\"name\":\"x1\",\"role\":\"user\"}"));
        assert_denied(&r, "admin_mode", &format!("{} {}", m, p));
    }
    // Someone who does not hold the admin role is refused with a different code.
    let mut d = env.client();
    d.sign_in("dev1", PW);
    assert_denied(&d.get("/api/v1/system/users"), "role", "a person without the admin role");
    assert_eq!(a.elevate("admin2").status, 200);
    // Every user, every grant, no hash.
    let l = a.get("/api/v1/system/users").json();
    let names: Vec<&str> = l.arr("items").unwrap().iter().map(|u| u.str("name").unwrap()).collect();
    assert!(names.contains(&"user1") && names.contains(&"dev1") && names.contains(&"nobody") && names.contains(&"admin1"), "{:?}", names);
    assert!(!l.to_text().contains("hash"));
    let u1 = l.arr("items").unwrap().iter().find(|u| u.str("name") == Some("user1")).unwrap();
    assert!(u1.get("grants").unwrap().get("other").is_some());
    let a1 = l.arr("items").unwrap().iter().find(|u| u.str("name") == Some("admin1")).unwrap();
    assert_eq!(a1.str("role"), Some("admin"));
    // Grants in any database: the two per-database roles only.
    // (a field to decrypt is named: the file has to be described first)
    make_described(&env.token_client("dev1", Level::Developer), "f", &[("A", "text"), ("B", "text")]);
    // (authz-b2 F7: reading an encrypted field in clear is a wide give: it spends the administrator's next second-factor code)
    let body = format!("{{\"role\":\"developer\",\"files\":{{\"f\":[\"read\"]}},\"decrypt\":{{\"f\":[\"B\"]}},\"step_up\":{{\"code\":\"{}\"}}}}", code_at("admin2", 1));
    let r = a.put("/api/v1/system/users/nobody/grants/main", &[], &body);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("decrypt").unwrap().to_text(), r#"{"f":["B"]}"#, "the grant is shown with names");
    let g = env.sys().user("nobody").unwrap().unwrap().grants["main"].clone();
    assert_eq!(g.own_level(), Level::Developer);
    assert_eq!(g.decrypt["f"], vec![2], "stored as the position");
    let r = a.put("/api/v1/system/users/nobody/grants/main", &[], "{\"role\":\"developer\",\"decrypt\":{\"f\":[\"NOSUCH\"]}}");
    assert_eq!((r.status, r.code()), (422, "field.unknown".to_string()), "{}", r.text());
    assert_eq!((r.json().str("file"), r.json().str("field")), (Some("f"), Some("NOSUCH")));
    let r = a.put("/api/v1/system/users/nobody/grants/main", &[], "{\"role\":\"developer\",\"decrypt\":{\"f\":[2]}}");
    assert_eq!((r.status, r.code()), (422, "grant.invalid".to_string()), "a position is not a name: {}", r.text());
    assert_eq!(a.put("/api/v1/system/users/nobody/grants/main", &[], &body).status, 200);
    assert_eq!(a.put("/api/v1/system/users/nobody/grants/other", &[], "{\"role\":\"user\"}").status, 200);
    assert_eq!(a.put("/api/v1/system/users/nobody/grants/nodb", &[], "{\"role\":\"user\"}").status, 404);
    for old in ["reader", "owner", "admin", "god"] {
        let r = a.put("/api/v1/system/users/nobody/grants/main", &[], &format!("{{\"role\":\"{}\"}}", old));
        assert_eq!((r.status, r.code()), (422, "role.retired".to_string()), "{}", old);
        assert!(r.text().contains("developer") && r.text().contains("user") && r.text().contains("admin"), "the refusal must name the roles: {}", r.text());
    }
    assert_eq!(a.delete("/api/v1/system/users/nobody/grants/main", &[]).status, 204);
    assert_eq!(env.sys().user("nobody").unwrap().unwrap().grants.len(), 1, "only the grant in `other` is left");
    // A plain user may not list users.
    let mut u = env.client();
    u.sign_in("user1", PW);
    assert_denied(&u.get("/api/v1/system/users"), "role", "a plain user lists users");
    // Grant changes are audit entries, naming the admin and that the session was in admin mode.
    let a = env.sys().journals().audit.entries(0, 5000).unwrap();
    assert!(a.iter().any(|(_, e)| e.actor == "admin2 (elevated)" && e.record_id == b"nobody" && String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).contains("grant developer on main")));
}

#[test]
fn an_event_stream_ends_when_its_session_expires() {
    // P1 (R8): the session times are the settings' effective values, so the idle time is set as a setting (the shortest, one second)
    let env = Env::with(Opts { settings: vec![("session_idle_seconds", "1")], ..Opts::default() });
    let mut c = env.client();
    c.sign_in("dev2", PW);
    let mut s = Sse::open(&c, "/api/v1/dbs/main/events", None);
    assert_eq!(s.status, 200);
    // The stream is not activity: the session idles out and the stream is closed by the server.
    assert!(s.closed(Duration::from_secs(4)), "the stream outlived its session");
    assert_eq!(c.get("/api/v1/dbs").status, 401);
}

#[test]
fn files_listing_and_audit_pages_serve_what_the_console_asks() {
    // The calls the file and audit pages make, as the console makes them (with the session).
    let env = Env::new();
    let d = env.token_client("dev1", Level::Developer);
    make_described(&d, "f", &[("A", "text"), ("B", "text")]);
    let a = env.elevated("admin1");
    encrypt_fields(&a, "f", &["B"]);
    let files = a.get("/api/v1/dbs/main/files").json();
    assert_eq!(files.arr("items").unwrap()[0].get("encrypted").unwrap().to_text(), r#"["B"]"#, "an encrypted field is named");
    let r = a.send("PATCH", "/api/v1/dbs/main/files/f", &[], Some("{\"sensitive\":true}"));
    assert_eq!(r.status, 200, "{}", r.text());
    let au = a.get("/api/v1/dbs/main/audit?page_size=50&file=f");
    assert_eq!(au.status, 200);
    assert!(au.json().get("next").is_some());
    assert_eq!(a.get("/api/v1/system/audit?page_size=5").status, 200);
}
