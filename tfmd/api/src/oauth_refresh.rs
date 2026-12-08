// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The refresh grant (oauth-design.md 5): a refresh token is used once and rotated.  For 30 seconds after a rotation the server keeps,
//! IN MEMORY ONLY, the pair it made, so the previous token presented again by the same client (a lost reply, two concurrent
//! refreshes) gets the same answer; after a restart the pair is gone and the previous token is `invalid_grant` with nothing revoked.
//! Any older token, or the previous one after its 30 seconds, is a copied token: the authorization is revoked and the person is told.

use crate::oauth_flow::parse_resource;
use crate::oauth_token::new_refresh;
use crate::oauth_util::{audit, get, json_error, no_store};
use crate::oauth::public_url;
use crate::Api;
use auth::jx::{self, Get};
use auth::oauth::{Authorization, Client};
use auth::Level;
use http::Response;
use journal::audit::Outcome;
use std::collections::HashMap;
use std::sync::Mutex;
use text::json::Json;

/// How long the previous refresh token still gets the same answer.
const GRACE_MS: u64 = 30_000;

/// Test seam, honoured in debug builds only: milliseconds a rotation waits after dropping the guard, before the authorization touch.
#[cfg(debug_assertions)]
pub static TEST_REFRESH_DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What a rotation answered, kept in memory for the grace.
#[derive(Clone)]
struct Kept {
    client: String,
    authorization: String,
    refresh: String,
    access: String,
    access_expires: u64,
    scope: String,
    at: u64,
}

/// The pairs of the last 30 seconds, by the hash of the token each replaces.  Never written anywhere.
pub struct Grace {
    m: Mutex<HashMap<String, Kept>>,
    /// When this process began: a rotation made before it has no pair in memory any more.
    started: u64,
}

impl Default for Grace {
    fn default() -> Grace {
        Grace { m: Mutex::new(HashMap::new()), started: Api::now() }
    }
}

impl Grace {
    fn put(&self, prev: String, k: Kept) {
        let mut m = self.m.lock().unwrap_or_else(|e| e.into_inner());
        let now = Api::now();
        m.retain(|_, v| now.saturating_sub(v.at) <= GRACE_MS);
        m.insert(prev, k);
    }

    fn get(&self, prev: &str) -> Option<Kept> {
        let m = self.m.lock().unwrap_or_else(|e| e.into_inner());
        m.get(prev).filter(|k| Api::now().saturating_sub(k.at) <= GRACE_MS).cloned()
    }
}

enum Step {
    /// An answer to give at once (an error, or the replay of the grace).
    Answer(Response),
    /// The authorization is to be revoked for a reuse.
    Reuse(String),
    /// Go on and rotate this row.
    Rotate { row_key: String, authorization: Authorization },
}

pub(crate) fn grant_refresh(api: &Api, req_id: &str, addr: &str, client: &Client, form: &Vec<(String, String)>) -> Response {
    let sys = &api.sys;
    let Some(presented) = get(form, "refresh_token") else {
        return json_error(api, 400, "invalid_request", "refresh_token is required.");
    };
    let issuer = public_url(api);
    // (a refresh token made under an older token key is found there and moved to the key in use)
    let key = sys.oauth_key_for(auth::oauth::REFRESH, presented);
    let hash = key.strip_prefix(auth::oauth::REFRESH).unwrap_or_default().to_string();
    let now = Api::now();
    let step = {
        let _g = sys.oauth_guard();
        step_of(api, client, &key, &hash, form, &issuer, now)
    };
    let (row_key, a) = match step {
        Step::Answer(r) => return r,
        Step::Reuse(authz) => {
            let user = sys.oauth_authorization(&authz).ok().flatten().map(|a| a.user).unwrap_or_default();
            let _ = sys.oauth_revoke(&authz, "reuse", "oauth", addr, true);
            audit(api, "oauth", addr, Outcome::Denied, "reuse_detected", &user, &client.id, req_id, "reuse detected: an old refresh token was used again; the authorization was revoked");
            return json_error(api, 400, "invalid_grant", "The refresh token is not valid.");
        }
        Step::Rotate { row_key, authorization } => (row_key, authorization),
    };
    // the person and the gates as they are now: a closed gate refuses and gives nothing (the token is not used up)
    let user = match sys.user(&a.user) {
        Ok(Some(u)) => u,
        _ => return json_error(api, 400, "invalid_grant", "The person is not known any more."),
    };
    if matches!(user.state, auth::State::Locked | auth::State::Removed) {
        return json_error(api, 400, "access_denied", "The person's account is locked or removed.");
    }
    let level = match crate::oauth_flow::gate_block(api, &user, client, &a.db, &a.audience) {
        Ok(level) => level,
        Err((gate, why)) => return json_error(api, 400, "access_denied", &format!("The gate {} is closed: {}", gate, why)),
    };
    // a narrower scope is honoured; a wider one, or another resource, is refused
    let scopes = match narrowed(&a, form) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Some(res) = get(form, "resource") {
        match parse_resource(&issuer, res) {
            Some((aud, db)) if aud == a.audience && db.as_deref().is_none_or(|d| d == a.db) => {}
            _ => return json_error(api, 400, "invalid_target", "A refresh keeps the audience and the database the person agreed to; another resource is refused."),
        }
    }
    let secs = sys.system_num("oauth_access_seconds");
    // rotate under the lock again: two refreshes at once take turns (the second finds the first one's pair in the grace)
    let _g = sys.oauth_guard();
    match sys.oauth_get(&row_key) {
        Ok(Some(r)) if r.boolean("used") != Some(true) => {}
        _ => {
            drop(_g);
            return grant_refresh(api, req_id, addr, client, form);
        }
    }
    let effective: Vec<String> = scopes.iter().filter(|s| client.scopes.iter().any(|c| c == *s)).cloned().collect();
    let effective = auth::normalise_scopes(&effective).unwrap_or_else(|_| vec!["read".to_string()]);
    let issued = {
        // oauth_issue_access takes the token lock itself, not the oauth lock: no deadlock with the guard held here
        sys.oauth_issue_access(&a, client, level.min(Level::Developer), &effective, secs, GRACE_MS)
    };
    let (t, access) = match issued {
        Ok(x) => x,
        Err(e) => return json_error(api, 503, "temporarily_unavailable", &e),
    };
    let refresh = match new_refresh_locked(api, &a, &hash) {
        Ok(r) => r,
        Err(e) => return json_error(api, 500, "server_error", &e),
    };
    // the kept pair goes in BEFORE the old token is marked used, while the guard is held: a refresh waiting on the guard that finds the
    // row used must also find the pair, or it would answer "used already" to a refresh made at the very same moment
    let scope = effective.join(" ");
    api.oauth_grace.put(hash, Kept { client: client.id.clone(), authorization: a.id.clone(), refresh: refresh.clone(), access: access.clone(), access_expires: t.expires, scope: scope.clone(), at: now });
    // the old token is used; the authorization's idle clock starts again
    if let Ok(Some(mut r)) = sys.oauth_get(&row_key) {
        if let Json::Obj(m) = &mut r {
            m.retain(|(k, _)| k != "used");
            m.push(("used".to_string(), jx::b(true)));
        }
        let _ = sys.oauth_put(&row_key, &r);
    }
    drop(_g);
    #[cfg(debug_assertions)]
    {
        // a test-only pause in the gap after the guard is dropped (never in a release build)
        let ms = TEST_REFRESH_DELAY_MS.load(std::sync::atomic::Ordering::SeqCst);
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
    let _ = sys.oauth_authorization_touch(&a.id, true);
    audit(api, &user.name, addr, Outcome::Success, "refresh", &user.name, &client.id, req_id, "a refresh token was used and rotated");
    answer(&Kept { client: client.id.clone(), authorization: a.id.clone(), refresh, access, access_expires: t.expires, scope, at: now }, &a.db)
}

fn answer(k: &Kept, db: &str) -> Response {
    let m = vec![
        ("access_token", jx::s(&k.access)),
        ("token_type", jx::s("Bearer")),
        ("expires_in", jx::n(k.access_expires.saturating_sub(Api::now()).div_ceil(1000))),
        ("refresh_token", jx::s(&k.refresh)),
        ("scope", jx::s(&k.scope)),
        ("db", jx::s(db)),
    ];
    no_store(Response::new(200).json(jx::obj(m).to_text()))
}

/// The refresh token row is stored while the oauth lock is already held by the caller, so this writes without taking it again.
fn new_refresh_locked(api: &Api, a: &Authorization, predecessor: &str) -> Result<String, String> {
    new_refresh(api, a, predecessor)
}

/// The scopes the new access token carries: those asked for, which must be among the authorization's; none asked is all of them.
fn narrowed(a: &Authorization, form: &[(String, String)]) -> Result<Vec<String>, Response> {
    let Some(s) = get(form, "scope") else { return Ok(a.scopes.clone()) };
    let mut out: Vec<String> = Vec::new();
    for w in s.split(' ').filter(|w| !w.is_empty()) {
        if !auth::SCOPES.contains(&w) || !a.scopes.iter().any(|x| x == w) {
            return Err(Response::new(400));
        }
        if !out.iter().any(|x| x == w) {
            out.push(w.to_string());
        }
    }
    if out.is_empty() {
        return Ok(a.scopes.clone());
    }
    Ok(out)
}

fn step_of(api: &Api, client: &Client, key: &str, hash: &str, form: &[(String, String)], _issuer: &str, now: u64) -> Step {
    let sys = &api.sys;
    let bad = |why: &str| Step::Answer(json_error(api, 400, "invalid_grant", why));
    let Ok(Some(row)) = sys.oauth_get(key) else { return bad("The refresh token is not valid.") };
    if row.str("kind") != Some("oauth.refresh/1") {
        return bad("The refresh token is not valid.");
    }
    if row.str("client") != Some(client.id.as_str()) {
        return bad("The refresh token was issued to another client.");
    }
    let authz_id = row.str("authorization").unwrap_or("").to_string();
    let Ok(Some(a)) = sys.oauth_authorization(&authz_id) else { return bad("The sign-in this token belonged to is gone.") };
    if a.revoked() || a.expires_at <= now {
        return bad("The sign-in this token belonged to has ended. Sign in again.");
    }
    let idle = sys.system_num("oauth_refresh_idle_seconds") * 1000;
    if now.saturating_sub(a.refreshed_at) > idle {
        return bad("The app was idle too long. Sign in again.");
    }
    // a wider scope than agreed is refused before anything is used up
    if let Some(s) = get(form, "scope") {
        for w in s.split(' ').filter(|w| !w.is_empty()) {
            if !auth::SCOPES.contains(&w) || !a.scopes.iter().any(|x| x == w) {
                return Step::Answer(json_error(api, 400, "invalid_scope", "A refresh may ask for fewer scopes than were agreed, never more."));
            }
        }
    }
    if row.boolean("used") != Some(true) {
        return Step::Rotate { row_key: key.to_string(), authorization: a };
    }
    // used already: the previous one (its successor is the authorization's newest) within the grace gets the same answer; anything else is a reuse
    let newest = sys
        .oauth_scan(auth::oauth::REFRESH)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, j)| j.str("authorization") == Some(authz_id.as_str()) && j.boolean("used") != Some(true))
        .max_by_key(|(_, j)| j.num("issued_at").unwrap_or(0));
    let is_previous = newest.as_ref().is_some_and(|(_, j)| j.str("predecessor") == Some(hash));
    let rotated_at = newest.as_ref().and_then(|(_, j)| j.num("issued_at")).unwrap_or(0);
    // the previous token of a rotation made before this process began: the pair is gone, and nothing is revoked, however long ago it was
    if is_previous && rotated_at < api.oauth_grace.started {
        return bad("The refresh token was used already. Sign in again.");
    }
    if is_previous && now.saturating_sub(rotated_at) <= GRACE_MS {
        return match api.oauth_grace.get(hash) {
            Some(k) if k.client == client.id && k.authorization == authz_id => Step::Answer(answer(&k, &a.db)),
            // the pair is gone (the server restarted): the app signs in again, nothing is revoked
            _ => bad("The refresh token was used already. Sign in again."),
        };
    }
    Step::Reuse(authz_id)
}
