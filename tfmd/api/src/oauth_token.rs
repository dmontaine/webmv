// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `POST /oauth/token` (oauth-design.md 3b step 7, 4 and 5) and `POST /oauth/revoke` (RFC 7009): the client authenticates, then one of
//! three grants - the code of the browser flow (PKCE S256), a refresh token (rotated on every use), or a device code.  Every answer
//! is RFC 6749's JSON, never cached.

use crate::oauth_flow::{gate_block, json_list};
use crate::oauth_util::{audit, json_error, no_store, pairs, random_value};
use crate::Api;
use auth::jx::{self, Get};
use auth::oauth::{Authorization, Client};
use auth::{Level, State, User};
use http::{Request, Response};
use journal::audit::Outcome;
use text::json::Json;

type Form = Vec<(String, String)>;

/// Reads the form of a token-endpoint request.
fn read_form(api: &Api, req: &Request) -> Result<Form, Response> {
    if !req.query.is_empty() && http::parse_query(&req.query).iter().any(|(k, _)| k == "client_secret" || k == "code" || k == "refresh_token" || k == "code_verifier") {
        return Err(json_error(api, 400, "invalid_request", "A secret, a code or a token in the query string is refused: send them in the form body."));
    }
    let Some(body) = crate::oauth_util::form_body(req) else {
        return Err(json_error(api, 400, "invalid_request", "The body must be application/x-www-form-urlencoded."));
    };
    let (form, dup) = pairs(&body);
    if let Some(d) = dup {
        return Err(json_error(api, 400, "invalid_request", &format!("The parameter {} was sent more than once.", d)));
    }
    Ok(form)
}

fn basic_credentials(req: &Request) -> Option<Result<(String, String), ()>> {
    let h = req.header("authorization")?;
    let b = h.strip_prefix("Basic ").or_else(|| h.strip_prefix("basic "))?;
    let Ok(raw) = text::encode::base64_decode(b.trim()) else { return Some(Err(())) };
    let Ok(s) = String::from_utf8(raw) else { return Some(Err(())) };
    let Some((id, secret)) = s.split_once(':') else { return Some(Err(())) };
    let dec = |x: &str| String::from_utf8(http::percent_decode(&x.replace('+', "%20")).unwrap_or_default()).unwrap_or_default();
    Some(Ok((dec(id), dec(secret))))
}

/// Authenticates the client of a token, revocation or device request: `client_secret_basic`, `client_secret_post` for a client with a
/// secret, the id alone for a public client.  Err is the answer to give.
pub(crate) fn authenticate_client(api: &Api, req: &Request, form: &Form) -> Result<Client, Response> {
    let basic = basic_credentials(req);
    if matches!(basic, Some(Err(()))) {
        return Err(json_error(api, 401, "invalid_client", "The Basic credentials are malformed.").header("WWW-Authenticate", "Basic realm=\"WebMV\", charset=\"UTF-8\""));
    }
    let (id, secret_basic): (String, Option<String>) = match &basic {
        Some(Ok((i, s))) => (i.clone(), Some(s.clone())),
        _ => (String::new(), None),
    };
    let post_id = crate::oauth_util::get(form, "client_id").unwrap_or("");
    if secret_basic.is_some() && !post_id.is_empty() && post_id != id {
        return Err(json_error(api, 400, "invalid_request", "The client_id of the form differs from the one of the Basic credentials."));
    }
    let cid = if secret_basic.is_some() { id } else { post_id.to_string() };
    let secret_post = crate::oauth_util::get(form, "client_secret");
    if secret_basic.is_some() && secret_post.is_some() {
        return Err(json_error(api, 400, "invalid_request", "Send the secret one way only: Basic or client_secret."));
    }
    let challenge = |why: &str| json_error(api, 401, "invalid_client", why).header("WWW-Authenticate", "Basic realm=\"WebMV\", charset=\"UTF-8\"");
    if cid.is_empty() {
        return Err(challenge("The client did not say who it is (client_id)."));
    }
    let client = match api.sys.oauth_client_by_id(&cid) {
        Ok(Some(c)) if !c.disabled => c,
        Ok(_) => return Err(challenge("The client is unknown or disabled.")),
        Err(e) => return Err(json_error(api, 500, "server_error", &e)),
    };
    let presented = secret_basic.as_deref().or(secret_post);
    if client.has_secret {
        match presented {
            Some(s) if api.sys.oauth_client_secret_ok(&client, s) => {}
            _ => return Err(challenge("The client's secret is missing or wrong.")),
        }
    } else if presented.is_some() {
        return Err(challenge("This client is public and has no secret: send none."));
    }
    api.sys.oauth_client_used(&client);
    Ok(client)
}

fn rate_limited(api: &Api, addr: &str, client: Option<&str>) -> Option<Response> {
    let now = Api::now();
    let ok_addr = api.rate.allow(&format!("oauth-token:addr:{}", addr), 600, now);
    let ok_client = client.is_none_or(|c| api.rate.allow(&format!("oauth-token:client:{}", c), 1200, now));
    if ok_addr && ok_client {
        None
    } else {
        Some(json_error(api, 429, "temporarily_unavailable", "There were too many requests. Wait for the time in Retry-After and try again.").header("Retry-After", "60"))
    }
}

/// The closed gates and the person's standing at the moment a token would be made.
fn issue_gate(api: &Api, u: &User, client: &Client, db: &str, audience: &str) -> Result<Level, Response> {
    let denied = |why: String| Err(json_error(api, 400, "access_denied", &why));
    if matches!(u.state, State::Locked | State::Removed) {
        return denied("The person's account is locked or removed.".to_string());
    }
    match gate_block(api, u, client, db, audience) {
        Ok(level) => Ok(level),
        Err((gate, why)) => denied(format!("The gate {} is closed: {}", gate, why)),
    }
}

/// The scope, expiry and database the answer tells the app.
fn token_answer(api: &Api, a: &Authorization, access: &str, expires: u64, refresh: Option<&str>) -> Response {
    let _ = api;
    let mut m = vec![
        ("access_token", jx::s(access)),
        ("token_type", jx::s("Bearer")),
        ("expires_in", jx::n(expires.saturating_sub(Api::now()).div_ceil(1000))),
        ("scope", jx::s(&a.scopes.join(" "))),
        ("db", jx::s(&a.db)),
    ];
    if let Some(r) = refresh {
        m.push(("refresh_token", jx::s(r)));
    }
    no_store(Response::new(200).json(jx::obj(m).to_text()))
}

/// Makes a refresh token of an authorization: stored hashed, the one before it named.
pub(crate) fn new_refresh(api: &Api, a: &Authorization, predecessor: &str) -> Result<String, String> {
    let text = format!("wmvr_{}", random_value(32));
    let rec = jx::obj(vec![
        ("kind", jx::s("oauth.refresh/1")),
        ("authorization", jx::s(&a.id)),
        ("client", jx::s(&a.client)),
        ("predecessor", jx::s(predecessor)),
        ("issued_at", jx::n(Api::now())),
        ("used", jx::b(false)),
        ("exp", jx::n(a.expires_at)),
    ]);
    api.sys.oauth_put(&format!("{}{}", auth::oauth::REFRESH, api.sys.oauth_hash(&text)), &rec)?;
    Ok(text)
}

/// `POST /oauth/token`.
pub(crate) fn token(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    if let Some(r) = rate_limited(api, addr, None) {
        return r;
    }
    let form = match read_form(api, req) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let client = match authenticate_client(api, req, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if let Some(r) = rate_limited(api, addr, Some(&client.id)) {
        return r;
    }
    let gt = crate::oauth_util::get(&form, "grant_type").unwrap_or("");
    match gt {
        "authorization_code" => grant_code(api, req_id, addr, &client, &form),
        "refresh_token" => crate::oauth_refresh::grant_refresh(api, req_id, addr, &client, &form),
        "urn:ietf:params:oauth:grant-type:device_code" => crate::oauth_device::grant_device(api, req_id, addr, &client, &form),
        "" => json_error(api, 400, "invalid_request", "grant_type is required."),
        "password" | "client_credentials" | "implicit" => json_error(api, 400, "unsupported_grant_type", "That grant type is not offered: apps sign people in with the authorization code or the device code, and machines use service users."),
        _ => json_error(api, 400, "unsupported_grant_type", "That grant type is not offered. Use authorization_code, refresh_token or the device code grant."),
    }
}

/// What the code grant decided while it held the lock.
enum CodeStep {
    /// The code is no good (wrong client, expired, wrong redirect, wrong verifier, unknown).
    Bad(&'static str),
    /// The code had been used: its authorization (if one was made) is revoked.
    Reused(Option<String>),
    Good(Json),
}

fn grant_code(api: &Api, req_id: &str, addr: &str, client: &Client, form: &Form) -> Response {
    let sys = &api.sys;
    if !client.allows_flow("code") {
        return json_error(api, 400, "unauthorized_client", "This client may not use the authorization code flow.");
    }
    let (Some(code), Some(redirect), Some(verifier)) = (crate::oauth_util::get(form, "code"), crate::oauth_util::get(form, "redirect_uri"), crate::oauth_util::get(form, "code_verifier")) else {
        return json_error(api, 400, "invalid_request", "code, redirect_uri and code_verifier are required.");
    };
    let key = sys.oauth_key_for(auth::oauth::CODES, code);
    let now = Api::now();
    let step = {
        let _g = sys.oauth_guard();
        match sys.oauth_get(&key) {
            Ok(Some(rec)) if rec.str("kind") == Some("oauth.code/1") => {
                if rec.boolean("used") == Some(true) {
                    CodeStep::Reused(rec.str("authorization").map(str::to_string))
                } else {
                    // a redemption attempt uses the code up, whoever made it and however it ends: a guessed verifier is never retried
                    let mut used = rec.clone();
                    if let Json::Obj(m) = &mut used {
                        m.retain(|(k, _)| k != "used");
                        m.push(("used".to_string(), jx::b(true)));
                    }
                    if let Err(e) = sys.oauth_put(&key, &used) {
                        return json_error(api, 500, "server_error", &e);
                    }
                    let verifier_ok = (43..=128).contains(&verifier.len()) && verifier.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')) && {
                        let want = text::encode::base64url_encode(&crypto::sha256(verifier.as_bytes()));
                        crypto::ct_eq(want.as_bytes(), rec.str("challenge").unwrap_or("").as_bytes())
                    };
                    if rec.str("client") != Some(client.id.as_str()) {
                        CodeStep::Bad("The code was issued to another client.")
                    } else if rec.num("valid_until").unwrap_or(0) < now {
                        CodeStep::Bad("The code has expired: a code lives 60 seconds.")
                    } else if rec.str("redirect_uri") != Some(redirect) {
                        CodeStep::Bad("The redirect_uri is not the one the code was issued for.")
                    } else if !verifier_ok {
                        CodeStep::Bad("The code_verifier does not match the code challenge.")
                    } else {
                        CodeStep::Good(rec)
                    }
                }
            }
            Ok(_) => CodeStep::Bad("The code is not valid."),
            Err(e) => return json_error(api, 500, "server_error", &e),
        }
    };
    let rec = match step {
        CodeStep::Bad(why) => return json_error(api, 400, "invalid_grant", why),
        CodeStep::Reused(authz) => {
            if let Some(a) = authz {
                let user = sys.oauth_authorization(&a).ok().flatten().map(|z| z.user).unwrap_or_default();
                let _ = sys.oauth_revoke(&a, "reuse", "oauth", addr, true);
                audit(api, "oauth", addr, Outcome::Denied, "code_reused", &user, &client.id, req_id, "reuse detected: a code was used twice; the authorization it made was revoked");
            }
            return json_error(api, 400, "invalid_grant", "The code was used already.");
        }
        CodeStep::Good(r) => r,
    };
    let (user_name, audience, db) = (rec.str("user").unwrap_or("").to_string(), rec.str("audience").unwrap_or("").to_string(), rec.str("db").unwrap_or("").to_string());
    let scopes = json_list(&rec, "scopes");
    let user = match sys.user(&user_name) {
        Ok(Some(u)) => u,
        _ => return json_error(api, 400, "invalid_grant", "The person is not known any more."),
    };
    let level = match issue_gate(api, &user, client, &db, &audience) {
        Ok(l) => l,
        Err(r) => return r,
    };
    // the one the person chose or less: never wider than the client's ceiling today
    let scopes: Vec<String> = scopes.into_iter().filter(|s| client.scopes.iter().any(|c| c == s)).collect();
    let scopes = auth::normalise_scopes(&scopes).unwrap_or_else(|_| vec!["read".to_string()]);
    let life = (sys.system_num("oauth_authorization_max_seconds")) * 1000;
    let a = match sys.oauth_authorization_create(client, &user.name, &audience, &db, &scopes, "code", life) {
        Ok(a) => a,
        Err(e) => return json_error(api, 500, "server_error", &e),
    };
    let secs = sys.system_num("oauth_access_seconds");
    let (t, access) = match sys.oauth_issue_access(&a, client, level.min(Level::Developer), &scopes, secs, 0) {
        Ok(x) => x,
        Err(e) => {
            let _ = sys.oauth_revoke(&a.id, "admin", "oauth", addr, false);
            return json_error(api, 503, "temporarily_unavailable", &e);
        }
    };
    let refresh = match new_refresh(api, &a, "") {
        Ok(r) => r,
        Err(e) => return json_error(api, 500, "server_error", &e),
    };
    // the code remembers the authorization it made, so a second use can revoke it; it is kept as long as the authorization lasts
    let mut done = rec.clone();
    if let Json::Obj(m) = &mut done {
        m.retain(|(k, _)| k != "authorization" && k != "exp" && k != "used");
        m.push(("used".to_string(), jx::b(true)));
        m.push(("authorization".to_string(), jx::s(&a.id)));
        m.push(("exp".to_string(), jx::n(a.expires_at)));
    }
    let _ = sys.oauth_put(&key, &done);
    let _ = sys.oauth_clear_notices(&user.name, &client.id);
    audit(api, &user.name, addr, Outcome::Success, "code_redeemed", &user.name, &client.id, req_id, "an authorization code was redeemed for tokens");
    let mut a2 = a.clone();
    a2.scopes = scopes;
    token_answer(api, &a2, &access, t.expires, Some(&refresh))
}

/// `POST /oauth/revoke` (RFC 7009): a refresh token revokes the whole authorization, an access token ends that token only; the
/// answer is always 200, also for a value that is unknown or already revoked.  The client authenticates as at the token endpoint.
pub(crate) fn revoke(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    if let Some(r) = rate_limited(api, addr, None) {
        return r;
    }
    let form = match read_form(api, req) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let client = match authenticate_client(api, req, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Some(value) = crate::oauth_util::get(&form, "token").filter(|t| !t.is_empty()) else {
        return json_error(api, 400, "invalid_request", "token is required.");
    };
    let sys = &api.sys;
    // a refresh token issued before the rename starts `tfmdr_` and is still revoked the same way
    if value.starts_with("wmvr_") || value.starts_with("tfmdr_") {
        let key = sys.oauth_key_for(auth::oauth::REFRESH, value);
        if let Ok(Some(rec)) = sys.oauth_get(&key) {
            // only the client the token was issued to may revoke it (a refresh token of another client is quietly not revoked)
            if rec.str("client") == Some(client.id.as_str()) {
                if let Some(a) = rec.str("authorization") {
                    if let Ok(Some(az)) = sys.oauth_authorization(a) {
                        if sys.oauth_revoke(a, "person", &az.user, addr, false).unwrap_or(false) {
                            audit(api, &az.user, addr, Outcome::Success, "revoked_by_app", &az.user, &client.id, req_id, "the app revoked its own sign-in with the refresh token");
                        }
                    }
                }
            }
        }
    } else if let Some(t) = sys.token_from_text(value) {
        if t.oauth.as_ref().is_some_and(|o| o.client == client.id) {
            let _ = sys.oauth_end_access_token(&t.id);
            api.sessions.remove_token(&t.id);
            audit(api, &t.user, addr, Outcome::Success, "revoked_by_app", &t.user, &client.id, req_id, "the app ended an access token");
        }
    }
    no_store(Response::new(200).json("{}".to_string()))
}
