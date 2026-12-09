// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Sign-in, second factor, password change, the admin password, elevation (admin mode),
//! sign-out and API tokens.

use crate::err::{ApiError, ApiResult};
use crate::sessions::{Mfa, Pending};
use crate::users::actor_of;
use crate::{clear_cookie, req_str, Api, ApiSession, Ctx, COOKIE};
use auth::jx::{self, Get};
use auth::{totp, AuthError, ElevateError, Level, Note, State, User};
use http::Response;
use journal::audit::{Action, Outcome};
use text::json::Json;

fn state_name(p: &Pending) -> &'static str {
    if p.change_password {
        return "password_change";
    }
    match p.mfa {
        Mfa::Code => return "mfa_required",
        Mfa::Enrol(_) => return "mfa_enrol",
        Mfa::None => {}
    }
    if p.admin_password {
        return "admin_password";
    }
    "active"
}

pub fn get_session(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    // what the person is owed to be told: an app's sign-in revoked after an old refresh token was used (oauth.rs)
    let mut owed = ctx.api.sys.oauth_notices(&id.user.name)?.into_iter().filter(|n| n.str("kind") != Some("credential.changed")).collect::<Vec<_>>();
    // credential notices are told once: taking them is the seeing (a token's session answer does not carry them)
    // (and only for a session whose every sign-in step is done: a pending one - password only - is told nothing, C25 a)
    let active = state_name(&id.session.pending.lock().unwrap_or_else(|e| e.into_inner()).clone()) == "active";
    if id.cookie_id.is_some() && active {
        let mut cred = ctx.api.sys.credential_notices_take(&id.user.name)?;
        cred.reverse();
        owed.splice(0..0, cred);
    }
    let notices: Vec<Json> = owed
        .into_iter()
        .map(|n| if n.str("kind") == Some("credential.changed") {
            // authz-b1 W17, C13: what was done to a privileged person's credentials, by whom, when
            jx::obj(vec![("kind", jx::s("credential.changed")), ("what", jx::s(n.str("what").unwrap_or(""))), ("by", jx::s(n.str("by").unwrap_or(""))), ("at", jx::s(&http::timefmt::iso8601(n.num("at").unwrap_or(0))))])
        } else { jx::obj(vec![("code", jx::s(n.str("code").unwrap_or(""))), ("text", jx::s(n.str("text").unwrap_or(""))), ("at", jx::s(&http::timefmt::iso8601(n.num("at").unwrap_or(0)))), ("client", jx::s(n.str("client").unwrap_or(""))), ("authorization", jx::s(n.str("authorization").unwrap_or("")))]) })
        .collect();
    Ok(Response::new(200).json(session_body(&id.user, &id.session, vec![("notices", Json::Arr(notices))])))
}

/// What the session says about itself: the sign-in state, the person's role, and whether the
/// session is in admin mode and when that mode ends (`expires_at`, null when it is not on).
fn session_body(user: &User, s: &ApiSession, extra: Vec<(&str, Json)>) -> String {
    let p = s.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let until = s.elevated_until(Api::now(), user);
    let mut items = vec![
        ("state", jx::s(state_name(&p))),
        ("user", jx::s(&user.name)),
        ("role", jx::s(if user.admin { "admin" } else { "none" })),
        ("db_admin", jx::arr_s(user.db_admin.iter().map(|s| s.as_str()))),
        ("admin_password_set", jx::b(user.admin_hash.is_some())),
        ("elevated", jx::b(until.is_some())),
        ("expires_at", until.map_or(Json::Null, |u| jx::s(&http::timefmt::iso8601(u)))),
        ("csrf", jx::s(&s.csrf)),
    ];
    // The person's interface preferences, once signed in (null: follow the browser).
    let active = state_name(&p) == "active";
    // the admin privileges are shown only once every sign-in step is done (C25 a): a pending session learns nothing of them
    if active {
        items.insert(3, ("admin_privileges", jx::arr_s(user.admin_privileges.names())));
    }
    items.push(("language", if active { user.language.as_deref().map_or(Json::Null, jx::s) } else { Json::Null }));
    items.push(("locale", if active { user.locale.as_deref().map_or(Json::Null, jx::s) } else { Json::Null }));
    items.extend(extra);
    jx::obj(items).to_text()
}

fn cookie(id: &str, api: &Api) -> String {
    format!("{}={}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}", COOKIE, id, api.sessions.absolute_ms() / 1000)
}

/// Called when a step of the sign-in is done: if nothing is owed any more, the sign-in is complete.
fn finish_if_ready(ctx: &Ctx, user: &User, s: &ApiSession) -> ApiResult<()> {
    let ready = s.pending.lock().unwrap_or_else(|e| e.into_inner()).is_none();
    if ready {
        ctx.api.sys.signed_in(user, &ctx.client).map_err(ApiError::internal)?;
    }
    Ok(())
}

pub fn sign_in(ctx: &mut Ctx) -> ApiResult<Response> {
    let b = ctx.json_body()?;
    let name = req_str(&b, "name")?;
    let password = req_str(&b, "password")?;
    let api = ctx.api;
    match api.sys.authenticate(name, password, &ctx.client) {
        Ok(user) => {
            let mfa = if user.totp.is_some() {
                Mfa::Code
            } else if user.mfa_required() {
                Mfa::Enrol(None)
            } else {
                Mfa::None
            };
            let pending = Pending { change_password: user.state == State::MustChange, mfa, admin_password: user.may_elevate() && user.admin_hash.is_none() };
            if api.sessions.live_for(&user.name, Api::now()) >= limits::SESSIONS_PER_PERSON {
                return Err(ApiError::new(429, "session.too_many", format!("{} already has {} sessions open. Sign out of one, or wait for one to run out.", user.name, limits::SESSIONS_PER_PERSON))
                    .with("user", jx::s(&user.name))
                    .with("count", jx::n(limits::SESSIONS_PER_PERSON as u64))
                    .header("Retry-After", "60"));
            }
            let (id, s) = api.sessions.insert_new(ApiSession::new(&user.name, None, &ctx.client, Api::now(), pending));
            if let Err(e) = finish_if_ready(ctx, &user, &s) {
                api.sessions.remove(&id);
                return Err(e);
            }
            Ok(Response::new(200).header("Set-Cookie", &cookie(&id, api)).json(session_body(&user, &s, vec![])))
        }
        Err(AuthError::Invalid) => Err(ApiError::new(401, "auth.invalid_credentials", "The name or the password is wrong. Check both and try again.")),
        Err(AuthError::Locked { until }) => Err(locked_refusal(until)),
        Err(AuthError::Internal(m)) => Err(ApiError::internal(m)),
    }
}

/// The refusal for a locked user.  A timed lock-out after failed sign-ins is a 429 with `Retry-After`; a user an administrator
/// locked answers like a wrong password (a 401), so the answer does not tell a stranger the name exists.
fn locked_refusal(until: u64) -> ApiError {
    if until == 0 {
        return ApiError::new(401, "auth.invalid_credentials", "The name or the password is wrong. Check both and try again.");
    }
    let secs = until.saturating_sub(Api::now()).div_ceil(1000).max(1);
    ApiError::new(429, "auth.locked", "Too many failed sign-ins. Wait for the time in Retry-After and sign in again.").header("Retry-After", &secs.to_string())
}

pub fn sign_out(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let (user, client) = (id.user.name.clone(), ctx.client.clone());
    if id.session.take_elevation().is_some() {
        ctx.api.sys.audit_note(&user, &client, Action::SignIn, Outcome::Success, &user, &Note::new("elevate.left", "elevated: left admin mode (signed out)").b("signed_out", true)).map_err(ApiError::internal)?;
    }
    match &id.cookie_id {
        Some(c) => ctx.api.sessions.remove(c),
        None => id.session.end(),
    }
    ctx.api.sys.audit_note(&user, &client, Action::SignIn, Outcome::Success, &user, &Note::new("signin.out", "signed out")).map_err(ApiError::internal)?;
    Ok(Response::new(204).header("Set-Cookie", &clear_cookie()))
}

/// `session.person`: a handler that is a person's own session's, refused to a token in the words and with the reason it states.
fn session_only(door: auth::authz::Door, id: &crate::Ident, reason: &'static str, says: &str) -> ApiResult<()> {
    let subject = auth::authz::Subject::request(door, &id.user, id.token.as_ref(), id.elevated());
    auth::authz::decide(&subject, auth::authz::Privilege::SessionPerson, &auth::authz::Object::db(""), &auth::authz::NoFacts).map_err(|d| ApiError::from(d.because(reason).says(says)))
}

pub fn second_factor(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    session_only(ctx.door(), id, "scope", "A token has no second factor. Sign in as the person to do this.")?;
    let (user, s) = (id.user.clone(), id.session.clone());
    let b = ctx.json_body_or_empty()?;
    let code = b.str("code").map(str::to_string);
    let pending = s.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if pending.change_password {
        return Err(ApiError::new(401, "auth.password_change_required", "The password must be changed first. Send the new one to POST /api/v1/system/session/password."));
    }
    match pending.mfa {
        // nothing is owed: any person may still enrol a second factor of their own (a secret is asked for, then confirmed with a code)
        Mfa::None if user.totp.is_none() => {
            let mine = || s.enrolling.lock().unwrap_or_else(|e| e.into_inner());
            // read the secret into a local first: a guard held in the match head would still be held when the arms lock again
            let shown_secret = mine().clone();
            match (code, shown_secret) {
                (None, _) => {
                    let secret = auth::System::new_totp_secret();
                    let b32 = totp::base32_encode(&secret);
                    let uri = format!("otpauth://totp/WebMV:{}?secret={}&issuer=WebMV&algorithm=SHA1&digits=6&period=30", user.name, b32);
                    *mine() = Some(secret);
                    Ok(Response::new(200).json(session_body(&user, &s, vec![("secret", jx::s(&b32)), ("uri", jx::s(&uri))])))
                }
                (Some(_), None) => Err(ApiError::new(409, "auth.mfa_enrol_not_started", "Ask for a secret first: POST /api/v1/system/session/totp with no code.")),
                (Some(code), Some(secret)) => {
                    let Some(step) = totp::verify_totp(&secret, Api::now() / 1000, &code) else {
                        let _ = ctx.api.sys.audit_note(&user.name, &ctx.client, Action::SignIn, Outcome::Denied, &user.name, &Note::new("signin.refused", "wrong code while enrolling a second factor").s("why", "wrong_enrol_code"));
                        return Err(ApiError::new(401, "auth.invalid_credentials", "The code is wrong. Check the clock of the authenticator and try again."));
                    };
                    ctx.api.sys.set_totp(&user.name, &secret, &user.name).map_err(ApiError::internal)?;
                    ctx.api.sys.note_enrolment_step(&user.name, step).map_err(ApiError::internal)?;
                    *mine() = None;
                    let user = ctx.api.sys.user(&user.name)?.unwrap_or(user);
                    Ok(Response::new(200).json(session_body(&user, &s, vec![])))
                }
            }
        }
        Mfa::None => Err(ApiError::new(409, "auth.mfa_not_pending", "The session owes no second factor.")),
        Mfa::Code => {
            let code = code.ok_or_else(|| ApiError::bad("The code is missing. Send the code of the authenticator as \"code\"."))?;
            match ctx.api.sys.check_second_factor(&user, &code, &ctx.client) {
                Ok(()) => {}
                Err(AuthError::Invalid) => return Err(ApiError::new(401, "auth.invalid_credentials", "The code is wrong or was used already. Try again with a new code.")),
                Err(AuthError::Locked { until }) => return Err(locked_refusal(until)),
                Err(AuthError::Internal(m)) => return Err(ApiError::internal(m)),
            }
            s.pending.lock().unwrap_or_else(|e| e.into_inner()).mfa = Mfa::None;
            finish_if_ready(ctx, &user, &s)?;
            Ok(Response::new(200).json(session_body(&user, &s, vec![])))
        }
        Mfa::Enrol(secret) => match (code, secret) {
            (None, _) => {
                let secret = auth::System::new_totp_secret();
                let b32 = totp::base32_encode(&secret);
                let uri = format!("otpauth://totp/WebMV:{}?secret={}&issuer=WebMV&algorithm=SHA1&digits=6&period=30", user.name, b32);
                s.pending.lock().unwrap_or_else(|e| e.into_inner()).mfa = Mfa::Enrol(Some(secret));
                Ok(Response::new(200).json(session_body(&user, &s, vec![("secret", jx::s(&b32)), ("uri", jx::s(&uri))])))
            }
            (Some(_), None) => Err(ApiError::new(409, "auth.mfa_enrol_not_started", "Ask for a secret first: POST /api/v1/system/session/totp with no code.")),
            (Some(code), Some(secret)) => {
                let Some(step) = totp::verify_totp(&secret, Api::now() / 1000, &code) else {
                    let _ = ctx.api.sys.audit_note(&user.name, &ctx.client, Action::SignIn, Outcome::Denied, &user.name, &Note::new("signin.refused", "wrong code while enrolling a second factor").s("why", "wrong_enrol_code"));
                    return Err(ApiError::new(401, "auth.invalid_credentials", "The code is wrong. Check the clock of the authenticator and try again."));
                };
                ctx.api.sys.set_totp(&user.name, &secret, &user.name).map_err(ApiError::internal)?;
                // The code that confirmed the enrolment cannot then be replayed to sign in.
                ctx.api.sys.note_enrolment_step(&user.name, step).map_err(ApiError::internal)?;
                s.pending.lock().unwrap_or_else(|e| e.into_inner()).mfa = Mfa::None;
                let user = ctx.api.sys.user(&user.name)?.unwrap_or(user);
                finish_if_ready(ctx, &user, &s)?;
                Ok(Response::new(200).json(session_body(&user, &s, vec![])))
            }
        },
    }
}

pub fn change_password(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    session_only(ctx.door(), id, "scope", "A token cannot change a password. Sign in as the person to do this.")?;
    let (user, s) = (id.user.clone(), id.session.clone());
    let b = ctx.json_body()?;
    let current = req_str(&b, "current")?;
    let new = req_str(&b, "new")?;
    match ctx.api.sys.authenticate(&user.name, current, &ctx.client) {
        Ok(_) => {}
        Err(AuthError::Invalid) => return Err(ApiError::new(401, "auth.invalid_credentials", "The current password is wrong. Check it and try again.")),
        Err(AuthError::Locked { until }) => return Err(locked_refusal(until)),
        Err(AuthError::Internal(m)) => return Err(ApiError::internal(m)),
    }
    if current == new {
        return Err(ApiError::new(422, "password.unchanged", "The new password must differ from the current one. Choose another."));
    }
    ctx.api.sys.set_password(&user.name, new, false, &user.name).map_err(|m| ApiError::new(422, "password.not_acceptable", m))?;
    s.pending.lock().unwrap_or_else(|e| e.into_inner()).change_password = false;
    // Whoever else was signed in as this user, perhaps with the old password, is signed out.
    ctx.api.sessions.end_others(&user.name, &s);
    let user = ctx.api.sys.user(&user.name)?.unwrap_or(user);
    finish_if_ready(ctx, &user, &s)?;
    Ok(Response::new(200).json(session_body(&user, &s, vec![])))
}

/// `POST /system/session/admin-password`: the admin password of a person holding the admin role. The
/// first one is set at the first sign-in, after the password change and the second factor, and
/// asks for the sign-in password again; changing an existing one needs admin mode.
pub fn set_admin_password(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    session_only(ctx.door(), id, "scope", "A token has no admin password. Sign in as the person to do this.")?;
    let (user, s, elevated) = (id.user.clone(), id.session.clone(), id.elevated_until);
    if !user.may_elevate() {
        return Err(ApiError::denied("role", "This needs the admin role."));
    }
    let pending = s.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if pending.change_password {
        return Err(ApiError::new(401, "auth.password_change_required", "The password must be changed first. Send the new one to POST /api/v1/system/session/password."));
    }
    match pending.mfa {
        Mfa::Code => return Err(ApiError::new(401, "auth.mfa_required", "The second factor is needed first. Send the code to POST /api/v1/system/session/totp.")),
        Mfa::Enrol(_) => return Err(ApiError::new(401, "auth.mfa_enrol_required", "Enrol the second factor first with POST /api/v1/system/session/totp.")),
        Mfa::None => {}
    }
    if user.admin_hash.is_some() && elevated.is_none() {
        return Err(ApiError::denied("admin_mode", "Changing the admin password needs admin mode. Enter admin mode first with POST /api/v1/system/session/elevate."));
    }
    let b = ctx.json_body()?;
    let password = req_str(&b, "password")?;
    let new = req_str(&b, "admin_password")?;
    match ctx.api.sys.authenticate(&user.name, password, &ctx.client) {
        Ok(_) => {}
        Err(AuthError::Invalid) => return Err(ApiError::new(401, "auth.invalid_credentials", "The sign-in password is wrong. Check it and try again.")),
        Err(AuthError::Locked { until }) => return Err(locked_refusal(until)),
        Err(AuthError::Internal(m)) => return Err(ApiError::internal(m)),
    }
    ctx.api.sys.set_admin_password(&user.name, new, &actor_of(id)).map_err(|m| ApiError::new(422, "password.not_acceptable", m))?;
    s.pending.lock().unwrap_or_else(|e| e.into_inner()).admin_password = false;
    let user = ctx.api.sys.user(&user.name)?.unwrap_or(user);
    // A session already in admin mode stays in it, now under the new admin password.
    if let (Some(until), Some(h)) = (elevated, user.admin_hash.as_deref()) {
        s.set_elevation(until, h);
    }
    finish_if_ready(ctx, &user, &s)?;
    Ok(Response::new(200).json(session_body(&user, &s, vec![])))
}

/// `POST /system/session/elevate`: admin mode, by the admin password and a second-factor code.
pub fn elevate(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    session_only(ctx.door(), id, "scope", "A token cannot enter admin mode: tokens never carry admin rights. Sign in as the person to do this.")?;
    let (user, s) = (id.user.clone(), id.session.clone());
    if !user.may_elevate() {
        // Before anything is read from the request: someone who does not hold the role has no admin mode.
        return Err(ApiError::denied("role", "This needs the admin role."));
    }
    let b = ctx.json_body()?;
    let admin_pw = req_str(&b, "admin_password")?;
    let code = req_str(&b, "code")?;
    match ctx.api.sys.check_elevation(&user.name, admin_pw, code, &ctx.client) {
        Ok(u) => {
            let seconds = ctx.api.sys.elevate_window_seconds();
            s.set_elevation(Api::now() + seconds * 1000, u.admin_hash.as_deref().unwrap_or(""));
            ctx.api.sys.audit_note(&user.name, &ctx.client, Action::SignIn, Outcome::Success, &user.name, &Note::new("elevate.on", format!("elevated: admin mode on for {} seconds", seconds)).n("seconds", seconds)).map_err(ApiError::internal)?;
            Ok(Response::new(200).json(session_body(&u, &s, vec![])))
        }
        Err(ElevateError::Invalid) => Err(ApiError::new(401, "auth.elevation_invalid", "The admin password or the code is wrong, or the code was used already. Try again with a new code.")),
        Err(ElevateError::Locked { until }) => {
            let secs = until.saturating_sub(Api::now()).div_ceil(1000).max(1);
            Err(ApiError::new(429, "auth.elevation_locked", "Too many failed attempts: admin mode is locked for a while. Wait for the time in Retry-After.").header("Retry-After", &secs.to_string()))
        }
        Err(ElevateError::NotAdmin) => Err(ApiError::denied("role", "This needs the admin role.")),
        Err(ElevateError::NoAdminPassword) => Err(ApiError::new(409, "auth.admin_password_not_set", "No admin password is set yet. Set one with POST /api/v1/system/session/admin-password.")),
        Err(ElevateError::NoSecondFactor) => Err(ApiError::new(409, "auth.mfa_not_enrolled", "The admin role needs a second factor and none is enrolled. Enrol one first.")),
        Err(ElevateError::Internal(m)) => Err(ApiError::internal(m)),
    }
}

/// `DELETE /system/session/elevate`: leave admin mode.
pub fn leave_elevation(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let (user, s) = (id.user.clone(), id.session.clone());
    if s.take_elevation().is_some() {
        ctx.api.sys.audit_note(&user.name, &ctx.client, Action::SignIn, Outcome::Success, &user.name, &Note::new("elevate.left", "elevated: left admin mode").b("signed_out", false)).map_err(ApiError::internal)?;
    }
    Ok(Response::new(200).json(session_body(&user, &s, vec![])))
}

/// A role name refused: the retired ones (`reader`, `owner`, `admin`) have a code of their own.
fn role_refusal(name: &str, message: String) -> ApiError {
    let code = if matches!(name, "reader" | "owner" | "admin") { "role.retired" } else { "token.not_acceptable" };
    ApiError::new(422, code, message).with("role", jx::s(name))
}

/// A token's own problem with one member naming the field it is about.
fn not_acceptable(field: &str, detail: impl Into<String>) -> ApiError {
    ApiError::new(422, "token.not_acceptable", detail).with("field", jx::s(field))
}

pub fn create_token(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    // a token never makes a token (a leaked token must not mint itself a longer life): the reason is `role`, as for every route that
    // needs a person's session
    session_only(ctx.door(), id, "role", "A token never makes a token. Sign in as the person and make it in a session.")?;
    let me = id.user.clone();
    let actor = actor_of(id);
    let b = ctx.json_body()?;
    let db = req_str(&b, "db")?;
    let role_text = req_str(&b, "role")?;
    let role = Level::check_role(role_text).map_err(|m| role_refusal(role_text, m))?;
    let name = b.str("name").unwrap_or("");
    let days = match b.get("days") {
        None | Some(Json::Null) => 90,
        Some(Json::Num(n)) => n.parse::<u64>().map_err(|_| not_acceptable("days", "The days must be a whole number. Send a number of days."))?,
        Some(_) => return Err(not_acceptable("days", "The days must be a whole number. Send a number of days.")),
    };
    let target = b.str("user").unwrap_or(&me.name).to_string();
    if target != me.name {
        id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::UsersAdmin), "Only an admin in admin mode may create a token for another user.")?;
    }
    // A person's token lasts up to a year, a service user's up to two.
    let target_user = if target == me.name { Some(me.clone()) } else { ctx.api.sys.user(&target)? };
    // authz-b1 W6: a token FOR a privileged person is a credential act on them
    if target != me.name && target_user.as_ref().is_some_and(|u| u.is_privileged()) {
        id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    let max = target_user.as_ref().map_or(auth::TOKEN_MAX_DAYS, |u| u.max_token_days());
    if !(1..=max).contains(&days) {
        return Err(not_acceptable("days", format!("A token lasts 1 to {} days. Ask for a number of days in that range.", max)));
    }
    // The two API gates: the user's api flag and the database's api_enabled switch.
    if let Some(u) = target_user.as_ref().filter(|u| u.grants.contains_key(db)) {
        auth::authz::decide(&auth::authz::Subject::person(ctx.door(), u), auth::authz::Privilege::TokenGate, &auth::authz::Object::db(db), &crate::facts::Facts::new(ctx.api))?;
    }
    // Scopes: `read` unless the person chooses more (design principle 3).  `write` and `call` are retired and refused,
    // naming what replaces them.
    let mut wanted = Vec::new();
    match b.get("scopes") {
        None | Some(Json::Null) => {}
        Some(Json::Arr(a)) => {
            for x in a {
                match x {
                    Json::Str(s) if matches!(s.as_str(), "write" | "call") => return Err(ApiError::new(422, "scope.retired", auth::refuse_scope(s)).with("scope", jx::s(s))),
                    Json::Str(s) => wanted.push(s.clone()),
                    _ => return Err(not_acceptable("scopes", "The scopes are a list of names: read, create, update, delete, run and deploy. Send names only.")),
                }
            }
        }
        Some(_) => return Err(not_acceptable("scopes", "The scopes are a list of names: read, create, update, delete, run and deploy. Send a list.")),
    }
    if ctx.api.sys.live_tokens(&target) >= limits::TOKENS_PER_PERSON {
        return Err(ApiError::new(422, "token.too_many", format!("{} already holds {} tokens. Revoke one first.", target, limits::TOKENS_PER_PERSON)).with("user", jx::s(&target)).with("count", jx::n(limits::TOKENS_PER_PERSON as u64)));
    }
    let expires = Api::now() + days * 86_400_000;
    let (t, text) = ctx.api.sys.create_token(&target, db, role, &wanted, name, expires, &actor, &ctx.client).map_err(|m| ApiError::new(422, "token.not_acceptable", m))?;
    // authz-b1 W17, C25 h: a privileged person for whom another person made a token is told
    if target != me.name && target_user.as_ref().is_some_and(|u| u.is_privileged()) {
        let _ = ctx.api.sys.credential_notice(&target, "a token was made for you", &me.name);
    }
    let mut members = vec![("token".to_string(), jx::s(&text))];
    if let Json::Obj(shown) = t.public_json() {
        members.extend(shown);
    }
    members.push(("note".to_string(), jx::s("This is the only time the token is shown.")));
    members.push(("note_code".to_string(), jx::s("note.token_shown_once")));
    members.push(("note_params".to_string(), jx::obj(vec![])));
    Ok(Response::new(201).json(Json::Obj(members).to_text()))
}

/// A boolean query parameter: `true` or `false` and nothing else (never `1` or `0`).
fn query_bool(ctx: &Ctx, name: &str) -> ApiResult<bool> {
    match ctx.req.query_param(name).as_deref() {
        None => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(ApiError::bad(format!("The {} parameter must be true or false. Send one of those.", name)).with("field", jx::s(name))),
    }
}

pub fn list_tokens(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let all = query_bool(ctx, "all")?;
    if all {
        id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::UsersAdmin), "Only an admin in admin mode may list every token.")?;
    }
    let me = id.user.name.clone();
    let list: Vec<Json> = ctx.api.sys.tokens()?.iter().filter(|t| t.oauth.is_none() && (all || t.user == me)).map(|t| t.public_json()).collect();
    crate::paging::respond_list(ctx, list)
}

pub fn revoke_token(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let tid = ctx.param("token").to_string();
    let Some(t) = ctx.api.sys.token(&tid)? else {
        return Err(ApiError::new(404, "token.not_found", "There is no such token."));
    };
    let me = id.user.clone();
    let may = t.user == me.name || id.holds(auth::AdminNeed::One(auth::AdminPrivilege::UsersAdmin));
    if !may || (id.token.is_some() && t.user != me.name) {
        return Err(ApiError::new(404, "token.not_found", "There is no such token."));
    }
    // authz-b1 W6: revoking a privileged person's token is a credential act on them
    if t.user != me.name && ctx.api.sys.user(&t.user)?.is_some_and(|u| u.is_privileged()) {
        id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    let privileged_other = t.user != me.name && ctx.api.sys.user(&t.user)?.is_some_and(|u| u.is_privileged());
    ctx.api.sys.revoke_token(&tid, &actor_of(id), &ctx.client).map_err(ApiError::internal)?;
    ctx.api.sessions.remove_token(&tid);
    if privileged_other {
        let _ = ctx.api.sys.credential_notice(&t.user, "a token of yours was revoked", &me.name);
    }
    Ok(Response::new(204))
}
