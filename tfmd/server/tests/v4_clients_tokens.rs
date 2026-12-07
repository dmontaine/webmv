// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Interface step V4, parts 1 and 2: signing in for apps is off as delivered; the clients (the API twin and the settings); the
//! metadata documents built from `public_url`; an app's access token with its audience, its database, the gates, the person's
//! standing and the lifecycle of an authorization.

mod common;

use auth::jx::Get;
use auth::oauth::{Authorization, Client as OClient, ClientSpec};
use auth::Level;
use common::*;
use text::json::Json;

const ISSUER: &str = "https://wmv.example.com";

fn turn_on(env: &Env) {
    env.sys().set_system_setting("public_url", ISSUER, "test", "local").unwrap();
    env.sys().set_system_setting("oauth_enabled", "true", "test", "local").unwrap();
}

fn spec(name: &str) -> ClientSpec {
    ClientSpec {
        name: name.to_string(),
        secret: false,
        flows: vec!["code".to_string()],
        redirects: vec!["http://127.0.0.1/cb".to_string()],
        dbs: vec!["main".to_string(), "other".to_string()],
        audiences: vec!["api".to_string(), "mcp".to_string()],
        scopes: vec!["read".to_string(), "create".to_string(), "update".to_string()],
        ..ClientSpec::default()
    }
}

/// An app signed `user` in (as the code flow would have ended): the client, its authorization and its access token as a client.
fn app_token(env: &Env, user: &str, db: &str, audience: &str, scopes: &[&str]) -> (Client, OClient, Authorization) {
    let sys = env.sys();
    let name = format!("app{}", auth_now());
    let c = match sys.oauth_client_add(&spec(&name), "test", "local") {
        Ok((c, _)) => c,
        Err(_) => sys.oauth_clients().unwrap().remove(0),
    };
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    let a = sys.oauth_authorization_create(&c, user, audience, db, &scopes, "code", 3_600_000).unwrap();
    let role = sys.level_in(&sys.user(user).unwrap().unwrap(), db).unwrap();
    let (_, text) = sys.oauth_issue_access(&a, &c, role, &scopes, 3600, 0).unwrap();
    let mut cl = env.client();
    cl.bearer = Some(text);
    (cl, c, a)
}

fn ready_env() -> Env {
    let env = Env::new();
    env.api_on("dev1", "main");
    env.sys().set_ai("dev1", true, "test").unwrap();
    env.sys().set_ai_enabled("main", true, "test", "local").unwrap();
    env.sys().set_grant("dev1", "other", Some(auth::Grant::new(Level::Developer)), "test").unwrap();
    env.sys().set_api_enabled("other", true, "test", "local").unwrap();
    turn_on(&env);
    env
}

#[test]
fn it_is_off_as_delivered_and_cannot_be_turned_on_without_a_public_url() {
    let env = Env::new();
    assert_eq!(env.sys().system_value("oauth_enabled").as_bool(), Some(false));
    assert_eq!(env.sys().oauth_clients().unwrap().len(), 0);
    let c = env.client();
    for p in ["/oauth/authorize", "/oauth/token", "/oauth/device_authorization", "/oauth/revoke", "/device", "/.well-known/oauth-authorization-server", "/.well-known/oauth-protected-resource/mcp"] {
        let r = c.get(p);
        assert_eq!(r.status, 404, "{} while off: {}", p, r.text());
    }
    let e = env.sys().set_system_setting("oauth_enabled", "true", "test", "local").unwrap_err();
    assert!(e.contains("public_url"), "{}", e);
    // the address is checked as it is set
    for bad in ["http://wmv.example.com", "https://wmv.example.com/path", "wmv.example.com", "https://user@wmv.example.com", "https://*.example.com"] {
        assert!(env.sys().set_system_setting("public_url", bad, "test", "local").is_err(), "{} is refused", bad);
    }
    env.sys().set_system_setting("public_url", "https://WMV.example.com:8443/", "test", "local").unwrap();
    assert_eq!(env.sys().system_value("public_url").to_text(), "https://wmv.example.com:8443");
    env.sys().set_system_setting("oauth_enabled", "true", "test", "local").unwrap();
    assert!(env.sys().set_system_setting("public_url", "", "test", "local").is_err(), "the address stays while it is on");
    env.sys().set_system_setting("oauth_enabled", "false", "test", "local").unwrap();
}

#[test]
fn the_added_settings_are_only_lowered_below_what_they_are_delivered_with() {
    let env = Env::new();
    let s = env.sys();
    for (name, delivered) in [("oauth_refresh_idle_seconds", 604_800u64), ("oauth_recent_signin_seconds", 3600), ("oauth_device_code_seconds", 600), ("oauth_device_pending_max", 1000)] {
        assert!(s.set_system_setting(name, &(delivered + 1).to_string(), "test", "local").is_err(), "{} above its delivered value", name);
        s.set_system_setting(name, "1", "test", "local").unwrap();
    }
    assert!(s.set_system_setting("oauth_access_seconds", "299", "test", "local").is_err());
    assert!(s.set_system_setting("oauth_access_seconds", "86401", "test", "local").is_err());
    s.set_system_setting("oauth_authorization_max_seconds", "1", "test", "local").unwrap();
    assert!(s.set_system_setting("oauth_authorization_max_seconds", "7776001", "test", "local").is_err(), "90 days at most");
    assert!(s.set_system_setting("cors_origins", "[\"*\"]", "test", "local").is_err());
    assert!(s.set_system_setting("cors_origins", "[\"null\"]", "test", "local").is_err());
    assert!(s.set_system_setting("cors_origins", "[\"https://shop.example.com/path\"]", "test", "local").is_err());
    s.set_system_setting("cors_origins", "[\"https://shop.example.com\"]", "test", "local").unwrap();
}

#[test]
fn the_metadata_is_built_from_the_public_url_whatever_the_host_says() {
    let env = Env::new();
    turn_on(&env);
    let r = raw(&env.sock, b"GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: evil.example\r\nX-Forwarded-Host: evil.example\r\nX-Forwarded-Proto: http\r\nConnection: close\r\n\r\n");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.str("issuer"), Some(ISSUER));
    assert_eq!(j.str("token_endpoint"), Some("https://wmv.example.com/oauth/token"));
    assert_eq!(j.str("authorization_endpoint"), Some("https://wmv.example.com/oauth/authorize"));
    assert_eq!(j.str("revocation_endpoint"), Some("https://wmv.example.com/oauth/revoke"));
    assert_eq!(j.str("device_authorization_endpoint"), Some("https://wmv.example.com/oauth/device_authorization"));
    assert_eq!(j.boolean("authorization_response_iss_parameter_supported"), Some(true));
    assert!(!r.text().contains("evil.example") && !r.text().contains("registration_endpoint"));
    let list = |k: &str| -> Vec<String> { j.arr(k).unwrap().iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect() };
    assert_eq!(list("response_types_supported"), ["code"]);
    assert_eq!(list("code_challenge_methods_supported"), ["S256"]);
    assert_eq!(list("token_endpoint_auth_methods_supported"), ["none", "client_secret_basic", "client_secret_post"]);
    // the resources, path-inserted; the same document for a database that does not exist; an illegal name is 404
    let m = env.client().get("/.well-known/oauth-protected-resource/mcp").json();
    assert_eq!((m.str("resource"), m.arr("authorization_servers").map(|a| a.len())), (Some("https://wmv.example.com/mcp"), Some(1)));
    assert_eq!(m.arr("bearer_methods_supported").map(|a| a.len()), Some(1));
    for db in ["main", "nosuchdb"] {
        let a = env.client().get(&format!("/.well-known/oauth-protected-resource/api/v1/dbs/{}", db)).json();
        assert_eq!(a.str("resource"), Some(format!("https://wmv.example.com/api/v1/dbs/{}", db).as_str()));
    }
    assert_eq!(env.client().get("/.well-known/oauth-protected-resource/api/v1/dbs/Bad%20Name").status, 404);
    assert_eq!(env.client().get("/.well-known/oauth-protected-resource").status, 404);
    // a 401 on a resource points at its document
    let r = env.client().get("/api/v1/dbs/main/files");
    assert_eq!(r.status, 401);
    let w = r.header("www-authenticate").unwrap_or("");
    assert!(w.contains("resource_metadata=\"https://wmv.example.com/.well-known/oauth-protected-resource/api/v1/dbs/main\"") && w.contains("scope=\"read\""), "{}", w);
}

#[test]
fn the_problems_list_has_the_oauth_codes_as_their_own_kind() {
    let env = Env::new();
    let j = env.client().get("/api/v1/problems").json();
    let items = j.arr("items").unwrap();
    let oauth: Vec<&str> = items.iter().filter(|i| i.str("kind") == Some("oauth")).filter_map(|i| i.str("code")).collect();
    for want in ["invalid_request", "invalid_client", "invalid_grant", "invalid_scope", "invalid_target", "access_denied", "unsupported_response_type", "authorization_pending", "slow_down", "expired_token"] {
        assert!(oauth.contains(&want), "{} is not listed as an oauth code", want);
    }
    assert!(items.iter().any(|i| i.str("kind") == Some("problem") && i.str("code") == Some("permission.denied")));
}

#[test]
fn an_administrator_registers_and_manages_clients_through_the_api() {
    let env = Env::new();
    let admin = env.elevated("admin1");
    let body = r#"{"name":"Sheet add-in","authentication":"secret","flows":["code"],"redirect_uris":["https://addin.example.com/cb"],"databases":["main"],"audiences":["api"],"scopes":["read","update"]}"#;
    let r = admin.post("/api/v1/system/oauth/clients", body);
    assert_eq!(r.status, 201, "{}", r.text());
    let j = r.json();
    let (id, secret) = (j.str("client_id").unwrap().to_string(), j.str("client_secret").unwrap().to_string());
    assert!(id.starts_with("wmvc_") && id.len() == 5 + 22, "{}", id);
    assert!(secret.starts_with("wmvs_"));
    assert_eq!(j.str("authentication"), Some("secret"));
    // never a secret or its hash again
    for r in [admin.get("/api/v1/system/oauth/clients"), admin.get(&format!("/api/v1/system/oauth/clients/{}", id)), admin.get("/api/v1/system/oauth/clients/Sheet%20add-in")] {
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(!r.text().contains(&secret) && !r.text().contains("secret_hash") && !r.text().contains("client_secret"), "{}", r.text());
    }
    assert_eq!(admin.get("/api/v1/system/oauth/clients").json().arr("items").unwrap().len(), 1);
    // the same name twice, a bad redirect, a database that does not exist, deploy in the device scopes
    assert_eq!(admin.post("/api/v1/system/oauth/clients", body).status, 409);
    let bad = |what: &str| admin.post("/api/v1/system/oauth/clients", &format!(r#"{{"name":"x{}","authentication":"none","flows":["code"],"redirect_uris":["{}"],"databases":["main"]}}"#, auth_now(), what));
    for uri in ["http://evil.example/cb", "https://a.example.com/cb#frag", "https://a.example.com/*", "javascript:alert(1)", "https://u@a.example.com/cb", "http://localhost/cb"] {
        let r = bad(uri);
        assert_eq!(r.status, 422, "{}: {}", uri, r.text());
    }
    let r = admin.post("/api/v1/system/oauth/clients", r#"{"name":"d1","authentication":"none","flows":["device"],"databases":["nosuch"]}"#);
    assert_eq!(r.status, 422);
    let r = admin.post("/api/v1/system/oauth/clients", r#"{"name":"d2","authentication":"none","flows":["device"],"databases":["main"],"scopes":["read","deploy"],"device_scopes":["deploy"]}"#);
    assert_eq!(r.status, 422, "{}", r.text());
    let r = admin.post("/api/v1/system/oauth/clients", r#"{"name":"d3","authentication":"none","flows":["device"],"databases":["main"]}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert!(r.json().arr("warnings").unwrap().iter().any(|w| matches!(w, Json::Str(s) if s.contains("anyone can start a device sign-in") || s.contains("Anyone can start a device sign-in"))), "{}", r.text());
    assert_eq!(r.json().arr("device_scopes").unwrap().len(), 1, "read only as delivered");
    // update, disable, enable, rotate (the old secret ends at once; an overlap is at most 72 hours), remove
    let r = admin.patch(&format!("/api/v1/system/oauth/clients/{}", id), &[], r#"{"scopes":["read"],"disabled":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((r.json().boolean("disabled"), r.json().arr("scopes").unwrap().len()), (Some(true), 1));
    let old = env.sys().oauth_client_by_id(&id).unwrap().unwrap();
    assert!(env.sys().oauth_client_secret_ok(&old, &secret));
    let r = admin.post(&format!("/api/v1/system/oauth/clients/{}/rotate-secret", id), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    let new_secret = r.json().str("client_secret").unwrap().to_string();
    let now = env.sys().oauth_client_by_id(&id).unwrap().unwrap();
    assert!(!env.sys().oauth_client_secret_ok(&now, &secret), "the old secret ends at once");
    assert!(env.sys().oauth_client_secret_ok(&now, &new_secret));
    assert_eq!(admin.post(&format!("/api/v1/system/oauth/clients/{}/rotate-secret", id), r#"{"overlap_hours":73}"#).status, 422);
    let r = admin.post(&format!("/api/v1/system/oauth/clients/{}/rotate-secret", id), r#"{"overlap_hours":2}"#);
    assert_eq!(r.status, 200);
    let newest = r.json().str("client_secret").unwrap().to_string();
    let now = env.sys().oauth_client_by_id(&id).unwrap().unwrap();
    assert!(env.sys().oauth_client_secret_ok(&now, &new_secret), "the old one is kept for the overlap");
    assert!(env.sys().oauth_client_secret_ok(&now, &newest));
    assert_eq!(admin.delete(&format!("/api/v1/system/oauth/clients/{}", id), &[]).status, 204);
    assert_eq!(admin.get(&format!("/api/v1/system/oauth/clients/{}", id)).status, 404);
}

#[test]
fn only_an_administrator_in_admin_mode_manages_clients_and_a_token_never_does() {
    let env = Env::new();
    let mut plain = env.client();
    plain.sign_in_fully("admin1");
    assert_denied(&plain.get("/api/v1/system/oauth/clients"), "admin_mode", "not in admin mode");
    let mut dev = env.client();
    dev.sign_in_fully("dev1");
    assert_denied(&dev.get("/api/v1/system/oauth/clients"), "role", "a developer");
    assert_denied(&dev.post("/api/v1/system/oauth/clients", "{}"), "role", "a developer");
    let t = env.token_client("dev1", Level::Developer);
    assert_denied(&t.get("/api/v1/system/oauth/clients"), "role", "a token");
    assert_eq!(env.client().get("/api/v1/system/oauth/clients").status, 401);
}

#[test]
fn an_app_token_works_on_its_audience_and_its_database_only() {
    let env = ready_env();
    let (api, _, a) = app_token(&env, "dev1", "main", "api", &["read"]);
    let r = api.get("/api/v1/dbs/main/files");
    assert_eq!(r.status, 200, "{}", r.text());
    // another database: 401 token_invalid naming the audience, with the resource's metadata
    let r = api.get("/api/v1/dbs/other/files");
    assert_eq!((r.status, r.code().as_str()), (401, "auth.token_invalid"), "{}", r.text());
    assert!(r.text().contains("api") && r.text().contains("other"), "{}", r.text());
    assert!(r.header("www-authenticate").unwrap_or("").contains("resource_metadata="));
    // the list of databases shows only its own; on /system only whoami
    let l = api.get("/api/v1/dbs").json();
    assert_eq!(l.arr("items").unwrap().len(), 1);
    for p in ["/api/v1/system/session", "/api/v1/system/tokens", "/api/v1/system/session/authorizations", "/api/v1/system/users"] {
        let r = api.get(p);
        assert_eq!((r.status, r.code().as_str()), (401, "auth.token_invalid"), "{}: {}", p, r.text());
    }
    let w = api.get("/api/v1/whoami");
    assert_eq!(w.status, 200, "{}", w.text());
    let wj = w.json();
    assert_eq!((wj.str("audience"), wj.str("authorization")), (Some("api"), Some(a.id.as_str())));
    assert!(wj.str("client_id").is_some_and(|c| c.starts_with("wmvc_")));
    // an app's token never makes a token or lists the person's other sign-ins
    assert_eq!(api.post("/api/v1/system/tokens", r#"{"db":"main","role":"developer"}"#).status, 401);
    // the agent door refuses an api token; an mcp token is refused on the API
    let r = api.post("/mcp", "{}");
    assert_eq!((r.status, r.code().as_str()), (401, "auth.token_invalid"), "{}", r.text());
    let (mcp, _, _) = app_token(&env, "dev1", "main", "mcp", &["read"]);
    let r = mcp.get("/api/v1/dbs/main/files");
    assert_eq!((r.status, r.code().as_str()), (401, "auth.token_invalid"), "{}", r.text());
    assert!(r.text().contains("mcp"), "{}", r.text());
    // a refresh token or any other prefixed value used as a bearer is a plain 401
    for v in ["wmvr_abc", "wmvo_abc", "wmvv_abc", "wmvc_abc", "wmva_abc_def", "tfmdr_abc", "tfmdo_abc", "tfmdv_abc", "tfmdc_abc", "tfmda_abc_def"] {
        let mut c = env.client();
        c.bearer = Some(v.to_string());
        assert_eq!(c.get("/api/v1/dbs/main/files").status, 401, "{}", v);
    }
}

#[test]
fn a_scope_the_token_lacks_is_a_403_with_the_insufficient_scope_challenge() {
    let env = ready_env();
    let (api, _, _) = app_token(&env, "dev1", "main", "api", &["read"]);
    let r = api.post("/api/v1/dbs/main/files", r#"{"name":"orders"}"#);
    assert_denied(&r, "scope", "no create scope");
    let w = r.header("www-authenticate").unwrap_or("");
    assert!(w.contains("insufficient_scope") && w.contains("scope=\"create\""), "{}", w);
}

#[test]
fn an_mcp_token_reaches_the_agent_door_as_a_developers_ordinary_token_does() {
    let env = ready_env();
    let (mcp, _, _) = app_token(&env, "dev1", "main", "mcp", &["read"]);
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"PV","io.modelcontextprotocol/clientCapabilities":{}}}}"#.replace("PV", api::PROTOCOL_VERSION);
    let send = |c: &Client| c.send("POST", "/mcp", &[("MCP-Method", "tools/list"), ("MCP-Protocol-Version", api::PROTOCOL_VERSION)], Some(&body));
    let r = send(&mcp);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("list_records"), "{}", r.text());
    let ordinary = env.token_client("dev1", Level::Developer);
    let o = send(&ordinary);
    assert_eq!(o.status, 200);
    // the tool calls the MCP server makes for the app ride its own audience
    let call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_databases","arguments":{},"_meta":{"io.modelcontextprotocol/protocolVersion":"PV","io.modelcontextprotocol/clientCapabilities":{}}}}"#.replace("PV", api::PROTOCOL_VERSION);
    let r = mcp.send("POST", "/mcp", &[("MCP-Method", "tools/call"), ("Mcp-Name", "list_databases"), ("MCP-Protocol-Version", api::PROTOCOL_VERSION)], Some(&call));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("main") && !r.text().contains("\"other\""), "{}", r.text());
}

#[test]
fn every_gate_is_a_403_naming_the_switch_and_never_a_401() {
    let env = ready_env();
    let (api, client, a) = app_token(&env, "dev1", "main", "api", &["read"]);
    let (mcp, _, _) = app_token(&env, "dev1", "main", "mcp", &["read"]);
    let ok = |c: &Client| c.get("/api/v1/dbs/main/files").status;
    assert_eq!(ok(&api), 200);
    let sys = env.sys();
    // the person's api flag
    sys.set_api("dev1", false, "test").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "api", "api flag off");
    sys.set_api("dev1", true, "test").unwrap();
    assert_eq!(ok(&api), 200, "it comes back");
    // the database's api_enabled
    sys.set_api_enabled("main", false, "test", "local").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "api_enabled", "api_enabled off");
    sys.set_api_enabled("main", true, "test", "local").unwrap();
    // the agent door's ai gates
    sys.set_ai("dev1", false, "test").unwrap();
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    assert_gate(&mcp.post("/mcp", body), "ai", "ai flag off");
    sys.set_ai("dev1", true, "test").unwrap();
    sys.set_ai_enabled("main", false, "test", "local").unwrap();
    assert_gate(&mcp.post("/mcp", body), "ai_enabled", "ai_enabled off");
    sys.set_ai_enabled("main", true, "test", "local").unwrap();
    // the client
    sys.oauth_client_set_disabled(&client.id, true, "test", "local").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "client", "client disabled");
    sys.oauth_client_set_disabled(&client.id, false, "test", "local").unwrap();
    assert_eq!(ok(&api), 200);
    // an administrator's lock stops the person's tokens, unlocking brings them back
    sys.set_locked("dev1", true, "test").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "person_locked", "locked");
    sys.set_locked("dev1", false, "test").unwrap();
    assert_eq!(ok(&api), 200);
    // oauth off stops every token; on brings them back
    sys.set_system_setting("oauth_enabled", "false", "test", "local").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "oauth_enabled", "oauth off");
    assert_gate(&mcp.post("/mcp", body), "oauth_enabled", "oauth off");
    sys.set_system_setting("oauth_enabled", "true", "test", "local").unwrap();
    assert_eq!(ok(&api), 200);
    assert!(!sys.oauth_authorization(&a.id).unwrap().unwrap().revoked(), "nothing above revoked it");
}

#[test]
fn the_automatic_lock_out_after_wrong_passwords_touches_no_app() {
    let env = Env::new();
    env.sys().set_system_setting("lockout_failures", "3", "test", "local").unwrap();
    env.api_on("dev1", "main");
    turn_on(&env);
    let (api, _, a) = app_token(&env, "dev1", "main", "api", &["read"]);
    for _ in 0..4 {
        let mut c = env.client();
        let r = c.sign_in("dev1", "wrong-password-here");
        assert!(r.status == 401 || r.status == 429, "{}", r.text());
    }
    let r = env.client().post("/api/v1/system/session", r#"{"name":"dev1","password":"wrong-password-here"}"#);
    assert_eq!(r.status, 429, "the person is locked out of signing in: {}", r.text());
    assert_eq!(api.get("/api/v1/dbs/main/files").status, 200, "anyone who knows a name could otherwise sign a person out of every app");
    assert!(!env.sys().oauth_authorization(&a.id).unwrap().unwrap().revoked());
}

#[test]
fn the_lifecycle_revokes_or_stops_as_the_table_says() {
    let env = ready_env();
    let sys = env.sys();
    // a password set again, a second factor reset, the person removed: revoke every authorization of the person
    let (api, _, a) = app_token(&env, "dev1", "main", "api", &["read"]);
    sys.set_password("dev1", "another-long-password", false, "test").unwrap();
    let got = sys.oauth_authorization(&a.id).unwrap().unwrap();
    assert!(got.revoked() && got.revoked_why == "password_reset");
    assert_eq!(api.get("/api/v1/dbs/main/files").status, 401, "a revoked authorization's token is not valid");
    // the person's role in the database removed: the authorizations for that database are revoked, not the others
    let (api2, _, a2) = app_token(&env, "dev1", "main", "api", &["read"]);
    let (api3, _, a3) = app_token(&env, "dev1", "other", "api", &["read"]);
    sys.set_grant("dev1", "main", None, "test").unwrap();
    assert!(sys.oauth_authorization(&a2.id).unwrap().unwrap().revoked_why == "role_lost");
    assert!(!sys.oauth_authorization(&a3.id).unwrap().unwrap().revoked());
    assert_eq!(api2.get("/api/v1/dbs/main/files").status, 401);
    assert_eq!(api3.get("/api/v1/dbs/other/files").status, 200);
    // removing the person
    sys.remove_user("dev1", "test", "local").unwrap();
    assert!(sys.oauth_authorization(&a3.id).unwrap().unwrap().revoked_why == "person_removed");
    // removing a client deletes its authorizations and tokens
    let (api4, c4, a4) = app_token(&env, "dev2", "main", "api", &["read"]);
    env.api_on("dev2", "main");
    assert_eq!(api4.get("/api/v1/dbs/main/files").status, 200);
    sys.oauth_client_remove(&c4.id, "test", "local").unwrap();
    assert!(sys.oauth_authorization(&a4.id).unwrap().is_none());
    assert_eq!(api4.get("/api/v1/dbs/main/files").status, 401);
}

#[test]
fn a_client_narrowed_after_the_consent_narrows_what_its_tokens_may_do_at_the_next_request() {
    let env = ready_env();
    let (api, client, _) = app_token(&env, "dev1", "main", "api", &["read", "create", "update"]);
    let make = || api.post("/api/v1/dbs/main/files", r#"{"name":"orders"}"#).status;
    assert_eq!(make(), 201, "create is in the token and the ceiling");
    // the ceiling is lowered: the token keeps its words but loses what the client may not have now
    let mut p = auth::oauth::ClientPatch::default();
    p.scopes = Some(vec!["read".to_string()]);
    env.sys().oauth_client_update(&client.id, &p, "test", "local").unwrap();
    assert_denied(&api.post("/api/v1/dbs/main/files", r#"{"name":"orders2"}"#), "scope", "ceiling lowered");
    assert_eq!(api.get("/api/v1/dbs/main/files").status, 200);
    // raising it again never widens an existing authorization beyond what it was given; here it gives back what the token had
    p.scopes = Some(vec!["read".to_string(), "create".to_string(), "update".to_string(), "delete".to_string()]);
    env.sys().oauth_client_update(&client.id, &p, "test", "local").unwrap();
    assert_eq!(api.post("/api/v1/dbs/main/files", r#"{"name":"orders3"}"#).status, 201);
    assert_denied(&api.send("DELETE", "/api/v1/dbs/main/files/orders3/records/1", &[("If-Match", "\"x\"")], None), "scope", "delete was never agreed to");
    // a database dropped from the client: the token is stopped there
    let mut p = auth::oauth::ClientPatch::default();
    p.dbs = Some(vec!["other".to_string()]);
    env.sys().oauth_client_update(&client.id, &p, "test", "local").unwrap();
    assert_gate(&api.get("/api/v1/dbs/main/files"), "client", "database dropped");
}

#[test]
fn an_administrator_and_the_person_revoke_and_the_person_sees_only_their_own() {
    let env = ready_env();
    let (_, c, a) = app_token(&env, "dev1", "main", "api", &["read"]);
    let (_, _, b) = app_token(&env, "dev2", "main", "api", &["read"]);
    let admin = env.elevated("admin1");
    let list = admin.get("/api/v1/system/oauth/authorizations").json();
    assert_eq!(list.arr("items").unwrap().len(), 2);
    let by_user = admin.get("/api/v1/system/oauth/authorizations?user=dev2").json();
    assert_eq!(by_user.arr("items").unwrap().len(), 1);
    let row = &by_user.arr("items").unwrap()[0];
    for k in ["id", "client_id", "client_name", "user", "audience", "db", "scopes", "via", "created_at", "expires_at", "last_used_at", "revoked_at", "revoked_why"] {
        assert!(row.get(k).is_some(), "the row lacks {}: {:?}", k, row);
    }
    // the person: the session only
    let mut dev = env.client();
    dev.sign_in_fully("dev1");
    let mine = dev.get("/api/v1/system/session/authorizations").json();
    assert_eq!(mine.arr("items").unwrap().len(), 1);
    assert_eq!(dev.delete(&format!("/api/v1/system/session/authorizations/{}", b.id), &[]).status, 404, "not theirs");
    assert_eq!(dev.delete(&format!("/api/v1/system/session/authorizations/{}", a.id), &[]).status, 204);
    assert_eq!(env.sys().oauth_authorization(&a.id).unwrap().unwrap().revoked_why, "person");
    // the administrator ends one, or all of a client's
    assert_eq!(admin.delete(&format!("/api/v1/system/oauth/authorizations/{}", b.id), &[]).status, 204);
    assert_eq!(env.sys().oauth_authorization(&b.id).unwrap().unwrap().revoked_why, "admin");
    let r = admin.delete(&format!("/api/v1/system/oauth/authorizations?client_id={}", c.id), &[]);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(admin.delete("/api/v1/system/oauth/authorizations/nosuch", &[]).status, 404);
}
