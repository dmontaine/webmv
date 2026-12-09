// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! API tokens: scope, role cap, expiry, revocation, shown once, stored only as a keyed hash.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use std::time::Duration;

fn session(env: &Env, user: &str) -> Client {
    let mut c = env.client();
    c.sign_in_fully(user);
    c
}

#[test]
fn a_token_is_shown_once_and_only_a_keyed_hash_is_stored() {
    let env = Env::new();
    env.api_on("user1", "main");
    let c = session(&env, "user1");
    let r = c.post("/api/v1/system/tokens", "{\"name\":\"ci\",\"db\":\"main\",\"role\":\"user\",\"days\":30}");
    assert_eq!(r.status, 201, "{}", r.text());
    let j = r.json();
    let text = j.str("token").unwrap().to_string();
    let id = j.str("id").unwrap().to_string();
    assert!(text.starts_with("wmv_") && text.contains(&id));
    // It works as a bearer token, in its database.
    let mut t = env.client();
    t.bearer = Some(text.clone());
    // (a user is refused the developer role's lists: refused as a user of main, so the token is known and scoped)
    assert_eq!(t.get("/api/v1/dbs/main/lists").status, 403);
    assert_eq!(t.get("/api/v1/dbs").status, 200);
    // The listing never shows the text or the hash.
    let l = c.get("/api/v1/system/tokens");
    assert_eq!(l.status, 200);
    let lt = l.text();
    assert!(lt.contains(&id) && !lt.contains(&text) && !lt.contains("hash"), "{}", lt);
    // the secret is what follows the known prefix `wmv_<id>_` (its own alphabet holds `_`, so a split at the last `_` could leave a
    // tail of a character or two that occurs in the listing by chance)
    let secret = text.strip_prefix(&format!("wmv_{}_", id)).unwrap().to_string();
    assert!(secret.len() >= 20, "the secret is long: {}", secret.len());
    assert!(!lt.contains(&secret));
    // On disk: a hash of the secret, never the secret.
    let raw = store::Reader::get(env.sys().database().store().as_ref(), auth::system_tokens_ks(), id.as_bytes()).unwrap().unwrap();
    let stored = String::from_utf8(raw).unwrap();
    assert!(stored.contains("\"hash\":\"") && !stored.contains(&secret), "{}", stored);
    // Creating one wrote an audit entry.
    let entries = env.sys().journals().audit.entries(0, 1000).unwrap();
    assert!(entries.iter().any(|(_, e)| e.action == journal::audit::Action::PermissionChange && e.record_id == id.as_bytes()));
}

#[test]
fn a_token_is_scoped_to_one_database_and_its_role_cannot_exceed_its_creators() {
    let env = Env::new();
    env.sys().set_grant("user1", "other", Some(auth::Grant::new(Level::User)), "test").unwrap();
    env.api_on("user1", "main");
    let c = session(&env, "user1");
    // A role above the creator's own is refused.
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\"}");
    assert_eq!((r.status, r.code()), (422, "token.not_acceptable".to_string()), "{}", r.text());
    // No grant, no token.
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"nodb\",\"role\":\"user\"}");
    assert_eq!(r.status, 422);
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"user\",\"days\":0}");
    assert_eq!(r.status, 422);
    let t = env.token_client_in("user1", "main", Level::User);
    assert_eq!(t.get("/api/v1/dbs/main/lists").status, 403);
    // The same token does not open the other database, even though its user may use it.
    assert_eq!(t.get("/api/v1/dbs/other/lists").status, 404);
    // And it lists only the database it is for.
    let r = t.get("/api/v1/dbs");
    assert_eq!(r.json().arr("items").unwrap().len(), 1);
}

#[test]
fn a_token_expires() {
    let env = Env::new();
    env.api_on("user1", "main");
    let (_, text) = env.sys().create_token("user1", "main", Level::User, &all_scopes(), "short", auth_now() + 700, "test", "local").unwrap();
    let mut t = env.client();
    t.bearer = Some(text);
    assert_eq!(t.get("/api/v1/dbs").status, 200);
    std::thread::sleep(Duration::from_millis(900));
    let r = t.get("/api/v1/dbs");
    assert_eq!((r.status, r.code()), (401, "auth.token_invalid".to_string()));
}

#[test]
fn a_revoked_token_stops_working_at_once_and_its_locks_go() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    make_file(&dev, "f", "");
    env.api_on("dev2", "main");
    let c = session(&env, "dev2");
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"scopes\":[\"create\",\"update\"]}");
    let (text, id) = (r.json().str("token").unwrap().to_string(), r.json().str("id").unwrap().to_string());
    let mut t = env.client();
    t.bearer = Some(text);
    assert_eq!(t.post("/api/v1/dbs/main/locks", "{\"file\":\"f\",\"id\":\"r1\"}").status, 201);
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    assert_eq!(dbh.db.locks().list().len(), 1);
    assert_eq!(c.delete(&format!("/api/v1/system/tokens/{}", id), &[]).status, 204);
    let r = t.get("/api/v1/dbs/main/files");
    assert_eq!((r.status, r.code()), (401, "auth.token_invalid".to_string()));
    assert_eq!(dbh.db.locks().list().len(), 0, "a revoked token's lock outlived it");
    assert_eq!(c.get("/api/v1/system/tokens").json().arr("items").unwrap()[0].boolean("revoked"), Some(true));
}

#[test]
fn bad_tokens_are_refused() {
    let env = Env::new();
    env.api_on("user1", "main");
    let (_, text) = env.sys().create_token("user1", "main", Level::User, &all_scopes(), "x", auth_now() + 600_000, "test", "local").unwrap();
    let mut t = env.client();
    for bad in [
        "garbage".to_string(),
        "wmv_".to_string(),
        "wmv_000000000000_abc".to_string(),
        "tfmd_000000000000_abc".to_string(),
        format!("{}x", text),
        text[..text.len() - 3].to_string(),
        text.replace("wmv_", "wmx_"),
    ] {
        t.bearer = Some(bad.clone());
        let r = t.get("/api/v1/dbs");
        assert_eq!((r.status, r.code()), (401, "auth.token_invalid".to_string()), "token {:?}", bad);
    }
    let r = t.send("GET", "/api/v1/dbs", &[("Authorization", "Basic abc")], None);
    assert_eq!(r.status, 401);
}

#[test]
fn a_token_cannot_make_tokens_and_admins_make_them_for_others_only_in_admin_mode() {
    let env = Env::new();
    let t = env.token_client("admin1", Level::Developer);
    let r = t.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"user\"}");
    // 13a: a token never makes a token, whatever its scopes: the reason is `role` (it needs a person's session)
    assert_denied(&r, "role", "a token makes no token");
    assert!(r.text().contains("A token cannot create tokens. Sign in as the person to make one."), "the message the book shows: {}", r.text());
    // A user may not make a token for another user ...
    let u = session(&env, "user1");
    let r = u.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"user\",\"user\":\"dev1\"}");
    assert_denied(&r, "role", "a user makes a token for another");
    // ... an admin may, but only in admin mode, and within what the other person may be.
    let a = session(&env, "admin1");
    let r = a.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"user\",\"user\":\"user1\"}");
    assert_denied(&r, "admin_mode", "an admin outside admin mode makes a token for another");
    assert_denied(&a.get("/api/v1/system/tokens?all=true"), "admin_mode", "the list of every token");
    assert_eq!(a.elevate("admin1").status, 200);
    env.api_on("user1", "main");
    let r = a.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"user\",\"user\":\"user1\",\"name\":\"for the user\"}");
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json().str("user"), Some("user1"));
    // Never above the person's own role, and never admin, whoever asks.
    let r = a.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"user\":\"user1\"}");
    assert_eq!(r.status, 422);
    let r = a.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"admin\",\"user\":\"dev1\"}");
    assert_eq!((r.status, r.code()), (422, "role.retired".to_string()), "{}", r.text());
    // The admin lists everyone's and may revoke it; another user cannot even see it.
    assert_eq!(a.get("/api/v1/system/tokens?all=true").status, 200);
    let own = a.get("/api/v1/system/tokens").json().arr("items").unwrap().iter().filter(|t| t.str("user") == Some("user1")).count();
    assert_eq!(own, 0, "the admin's own list holds none of user1's tokens");
    let all: Vec<String> = env.sys().tokens().unwrap().iter().filter(|t| t.user == "user1").map(|t| t.id.clone()).collect();
    assert_eq!(all.len(), 1);
    let other = session(&env, "dev1");
    assert_eq!(other.delete(&format!("/api/v1/system/tokens/{}", all[0]), &[]).status, 404);
    assert_eq!(a.delete(&format!("/api/v1/system/tokens/{}", all[0]), &[]).status, 204);
}

#[test]
fn the_tokens_of_a_locked_user_stop_working() {
    let env = Env::new();
    let t = env.token_client("user1", Level::User);
    assert_eq!(t.get("/api/v1/dbs").status, 200);
    env.sys().set_locked("user1", true, "test").unwrap();
    assert_eq!(t.get("/api/v1/dbs").status, 401);
    env.sys().set_locked("user1", false, "test").unwrap();
    assert_eq!(t.get("/api/v1/dbs").status, 200);
}

#[test]
fn an_address_is_rate_limited_signed_in_or_not() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.api.addr_per_min = 15), ..Opts::default() });
    let c = env.client();
    let mut last = 0;
    let mut limited = None;
    for _ in 0..25 {
        let r = c.get("/health");
        last = r.status;
        if last == 429 {
            limited = Some(r);
        }
    }
    assert_eq!(last, 429);
    let r = limited.unwrap();
    assert_eq!(r.code(), "rate.limited");
    assert!(r.header("retry-after").is_some(), "the refusal says when to try again");
    assert!(r.header("x-request-id").is_some());
}

#[test]
fn a_password_change_signs_the_other_sessions_out() {
    let env = Env::new();
    let mut a = env.client();
    let mut b = env.client();
    a.sign_in("user1", PW);
    b.sign_in("user1", PW);
    assert_eq!(b.get("/api/v1/dbs").status, 200);
    let r = a.post("/api/v1/system/session/password", &format!("{{\"current\":\"{}\",\"new\":\"a-fresh-password-9\"}}", PW));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(a.get("/api/v1/dbs").status, 200);
    assert_eq!(b.get("/api/v1/dbs").status, 401, "the other session survived a password change");
}

#[test]
fn a_token_is_rate_limited() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.api.api_per_min = 20), ..Opts::default() });
    let t = env.token_client("user1", Level::User);
    let mut last = 0;
    for _ in 0..30 {
        last = t.get("/api/v1/dbs").status;
    }
    assert_eq!(last, 429);
}

#[test]
fn write_and_call_are_refused_as_scopes_and_rights_naming_their_replacements() {
    let env = Env::new();
    env.api_on("dev1", "main");
    let c = session(&env, "dev1");
    for (old, must_name) in [("write", ["create", "update"]), ("call", ["run", "run"])] {
        let r = c.post("/api/v1/system/tokens", &format!("{{\"db\":\"main\",\"role\":\"developer\",\"scopes\":[\"read\",\"{}\"]}}", old));
        assert_eq!((r.status, r.code()), (422, "scope.retired".to_string()), "{}: {}", old, r.text());
        assert_eq!(r.json().str("scope"), Some(old));
        for n in must_name {
            assert!(r.json().str("detail").unwrap().contains(n), "{}: the refusal names {}: {}", old, n, r.text());
        }
    }
    // An unknown scope is not the retired kind of refusal.
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"scopes\":[\"fly\"]}");
    assert_eq!(r.status, 422, "{}", r.text());
    assert_ne!(r.code(), "scope.retired");
    // The new scopes are accepted and shown as they are; times are RFC 3339 strings named *_at.
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"scopes\":[\"create\",\"update\",\"delete\",\"run\",\"deploy\"],\"days\":10}");
    assert_eq!(r.status, 201, "{}", r.text());
    let j = r.json();
    let scopes: Vec<String> = j.arr("scopes").unwrap().iter().map(|x| if let text::json::Json::Str(s) = x { s.clone() } else { String::new() }).collect();
    assert_eq!(scopes, ["read", "create", "update", "delete", "run", "deploy"]);
    for k in ["created_at", "expires_at"] {
        assert!(http::timefmt::parse_iso8601(j.str(k).unwrap_or("")).is_some(), "{} is an RFC 3339 string: {}", k, r.text());
    }
    assert!(j.get("created").is_none() && j.get("expires").is_none(), "{}", r.text());
    assert_eq!(j.str("role"), Some("developer"));
    assert!(j.get("tier").is_none());
    // The same in the list; and `?all=1` is not a boolean.
    let l = c.get("/api/v1/system/tokens").json();
    assert_eq!(l.arr("items").unwrap()[0].str("expires_at"), j.str("expires_at"));
    let r = c.get("/api/v1/system/tokens?all=1");
    assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}", r.text());
    // days is a whole number of days.
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\",\"days\":\"ten\"}");
    assert_eq!((r.status, r.code()), (422, "token.not_acceptable".to_string()), "{}", r.text());
    assert_eq!(r.json().str("field"), Some("days"));
    // The grant of a person: write and call are refused as rights, read and the new ones accepted.
    let a = env.elevated("admin1");
    for (old, names) in [("write", ["create", "update"]), ("call", ["run", "run"])] {
        let r = a.put("/api/v1/system/users/dev2/grants/main", &[], &format!("{{\"role\":\"developer\",\"files\":{{\"F\":[\"read\",\"{}\"]}}}}", old));
        assert_eq!((r.status, r.code()), (422, "right.retired".to_string()), "{}: {}", old, r.text());
        for n in names {
            assert!(r.json().str("detail").unwrap().contains(n), "{}: {}", old, r.text());
        }
    }
    let r = a.put("/api/v1/system/users/dev2/grants/main", &[], "{\"role\":\"developer\",\"files\":{\"F\":[\"read\",\"create\",\"update\",\"delete\",\"run\"]},\"allow_lost\":true}");
    assert_eq!(r.status, 200, "{}", r.text());
    let rights: Vec<String> = r.json().get("files").unwrap().arr("F").unwrap().iter().map(|x| if let text::json::Json::Str(s) = x { s.clone() } else { String::new() }).collect();
    assert_eq!(rights, ["read", "create", "update", "delete", "run"], "{}", r.text());
}
