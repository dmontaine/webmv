// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The authorization code flow's browser half (oauth-design.md 3b): `GET /oauth/authorize` checks the request before showing
//! anything, `POST /oauth/signin` signs a person in on WebMV's own page, `POST /oauth/consent` hears the person's answer and, on Allow,
//! makes the one-use 60-second code.  A bad client or redirect URI is an HTML page and never a redirect; every later fault is a
//! redirect carrying `error`, `state` and `iss`.

use crate::oauth::public_url;
use crate::oauth_util::{audit, error_page, esc, get, no_store, origin_ok, page, pairs, redirect_to, session_of};
use crate::sessions::{Mfa, Pending};
use crate::{Api, ApiSession, COOKIE};
use auth::jx;
use auth::oauth::{redirect_matches, Client};
use auth::{AuthError, Level, State, User};
use http::{Request, Response};
use journal::audit::Outcome;
use std::sync::atomic::Ordering;
use text::json::Json;

/// A request that passed every check of 3b step 2 and 3.
#[derive(Debug, Clone)]
pub(crate) struct AuthReq {
    pub client: Client,
    pub redirect_uri: String,
    pub challenge: String,
    pub state: Option<String>,
    /// The scopes asked for that the client may have (an unknown word was refused, one beyond the ceiling dropped).
    pub scopes: Vec<String>,
    pub audience: String,
    pub db: Option<String>,
    /// The request's own parameters, exactly as sent (the form carries them and the POST validates them again).
    pub raw: Vec<(String, String)>,
}

/// What a request's check came to when it failed.
pub(crate) enum Fail {
    /// An error page: there is no one safe to send the person back to.
    Page(u16, String),
    /// A redirect to the registered redirect URI with `error`, `state` and `iss`.
    Back { redirect_uri: String, state: Option<String>, code: &'static str, description: String },
}

/// The request parameters the form carries (and the hash covers), in the order they are written.
const REQUEST_PARAMS: [&str; 8] = ["client_id", "redirect_uri", "response_type", "code_challenge", "code_challenge_method", "state", "scope", "resource"];

fn pkce_alphabet(s: &str) -> bool {
    (43..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// The audience and database a `resource` names, or None when it names nothing WebMV serves (the URL form of the design 3b step 3).
pub(crate) fn parse_resource(issuer: &str, resource: &str) -> Option<(String, Option<String>)> {
    let r = resource.strip_suffix('/').unwrap_or(resource);
    if r == format!("{}/mcp", issuer) {
        return Some(("mcp".to_string(), None));
    }
    let db = r.strip_prefix(&format!("{}/api/v1/dbs/", issuer))?;
    crate::oauth::legal_db(db).then(|| ("api".to_string(), Some(db.to_string())))
}

/// Checks an authorization request (3b steps 2 and 3).
pub(crate) fn validate(api: &Api, issuer: &str, params: &[(String, String)]) -> Result<AuthReq, Fail> {
    if get(params, "request").is_some() || get(params, "request_uri").is_some() {
        return Err(Fail::Page(400, "This request uses request objects (request, request_uri), which WebMV does not take.".to_string()));
    }
    let Some(cid) = get(params, "client_id").filter(|c| !c.is_empty()) else {
        return Err(Fail::Page(400, "The request names no client (client_id).".to_string()));
    };
    let client = match api.sys.oauth_client_by_id(cid) {
        Ok(Some(c)) if !c.disabled => c,
        Ok(_) => return Err(Fail::Page(400, "The client is not known here, or an administrator has disabled it.".to_string())),
        Err(e) => return Err(Fail::Page(500, format!("WebMV could not read its clients: {}", e))),
    };
    if !client.allows_flow("code") {
        return Err(Fail::Page(400, "This client may not use the authorization code flow.".to_string()));
    }
    let Some(redirect) = get(params, "redirect_uri").filter(|r| !r.is_empty()) else {
        return Err(Fail::Page(400, "The request names no redirect_uri, and WebMV never guesses where to send a person.".to_string()));
    };
    if !redirect_matches(&client.redirects, redirect, client.allow_localhost) {
        return Err(Fail::Page(400, "The redirect address is not one an administrator registered for this client.".to_string()));
    }
    let state = get(params, "state").map(str::to_string);
    let back = |code: &'static str, d: &str| Fail::Back { redirect_uri: redirect.to_string(), state: state.clone(), code, description: d.to_string() };
    match get(params, "response_type") {
        None | Some("") => return Err(back("invalid_request", "response_type is required: it is code.")),
        Some("code") => {}
        Some(_) => return Err(back("unsupported_response_type", "Only response_type=code is offered.")),
    }
    let Some(challenge) = get(params, "code_challenge") else {
        return Err(back("invalid_request", "A code challenge is required (PKCE, code_challenge with code_challenge_method=S256)."));
    };
    if get(params, "code_challenge_method") != Some("S256") {
        return Err(back("invalid_request", "code_challenge_method must be S256: plain is not offered."));
    }
    if !pkce_alphabet(challenge) {
        return Err(back("invalid_request", "The code challenge must be 43 to 128 characters of A-Z, a-z, 0-9, - . _ and ~."));
    }
    // scopes: an unknown word is refused; a known one beyond the client's ceiling is dropped; none means read
    let mut scopes: Vec<String> = Vec::new();
    for w in get(params, "scope").unwrap_or("").split(' ').filter(|w| !w.is_empty()) {
        if !auth::SCOPES.contains(&w) {
            return Err(back("invalid_scope", &format!("The scope {} does not exist. The scopes are read, create, update, delete, run and deploy.", w)));
        }
        if client.scopes.iter().any(|s| s == w) && !scopes.iter().any(|s| s == w) {
            scopes.push(w.to_string());
        }
    }
    if get(params, "scope").unwrap_or("").split(' ').all(|w| w.is_empty()) || scopes.is_empty() {
        scopes = vec!["read".to_string()];
    }
    // the resource and the audience
    let (audience, db) = match get(params, "resource") {
        Some(r) => match parse_resource(issuer, r) {
            Some((a, d)) => (a, d),
            None => return Err(back("invalid_target", "The resource is not one this server offers: it is the MCP address or one database's API address.")),
        },
        None => {
            if client.audiences.len() == 1 {
                (client.audiences[0].clone(), if client.audiences[0] == "api" && client.dbs.len() == 1 { Some(client.dbs[0].clone()) } else { None })
            } else {
                return Err(back("invalid_target", "The request names no resource, and this client may ask for more than one audience. Send resource."));
            }
        }
    };
    // a client that may use one database only has nothing to pick
    let db = if db.is_none() && client.dbs.len() == 1 { Some(client.dbs[0].clone()) } else { db };
    if !client.audiences.iter().any(|a| *a == audience) {
        return Err(back("invalid_target", "This client may not ask for that audience."));
    }
    if let Some(d) = &db {
        if !client.dbs.iter().any(|x| x == d) {
            return Err(back("invalid_target", "This client may not ask for that database."));
        }
    }
    let raw: Vec<(String, String)> = REQUEST_PARAMS.iter().filter_map(|k| get(params, k).map(|v| (k.to_string(), v.to_string()))).collect();
    Ok(AuthReq { client, redirect_uri: redirect.to_string(), challenge: challenge.to_string(), state, scopes, audience, db, raw })
}

fn fail_response(issuer: &str, f: Fail) -> Response {
    match f {
        Fail::Page(status, what) => error_page(status, &what),
        Fail::Back { redirect_uri, state, code, description } => {
            let mut p: Vec<(&str, &str)> = vec![("error", code), ("error_description", &description)];
            if let Some(s) = &state {
                p.push(("state", s));
            }
            p.push(("iss", issuer));
            redirect_to(&redirect_uri, &p)
        }
    }
}

/// The scopes a role may be offered: a user's read, create, update and delete; a developer's all six.
pub(crate) fn offered(level: Level, asked: &[String]) -> Vec<String> {
    auth::SCOPES.iter().filter(|s| asked.iter().any(|a| a == **s) && (level == Level::Developer || !matches!(**s, "run" | "deploy"))).map(|s| s.to_string()).collect()
}

/// A closed gate or a missing standing that would stop the token: its name and the words for the person.
pub(crate) fn gate_block(api: &Api, u: &User, client: &Client, db: &str, audience: &str) -> Option<(&'static str, String)> {
    if !client.people.is_empty() && !client.people.iter().any(|p| *p == u.name) {
        return Some(("people", "This app is limited to certain people, and you are not one of them.".to_string()));
    }
    let Some(level) = api.sys.level_in(u, db) else {
        return Some(("role", format!("You have no role in {}, so there is nothing you could give an app there.", db)));
    };
    if let Err(r) = api.sys.token_gate(u, db) {
        let name = if r.code == "token.api_disabled" { "api_enabled" } else { "api" };
        return Some((name, format!("The {} switch is off: {}", name, r.detail)));
    }
    if audience == "mcp" {
        if level != Level::Developer {
            return Some(("role", "An AI agent through MCP is for developers only, and you are not a developer in this database.".to_string()));
        }
        if !u.ai {
            return Some(("ai", "Your ai flag is off, so an agent cannot act for you. An administrator turns it on first.".to_string()));
        }
        if !api.sys.ai_enabled(db) {
            return Some(("ai_enabled", format!("AI agents are off in {} (its ai_enabled setting). An administrator turns it on first.", db)));
        }
    }
    None
}

/// The databases the person could give this app: the request's own, or those of the client where they have a role.
fn candidate_dbs(api: &Api, u: &User, r: &AuthReq) -> Vec<String> {
    match &r.db {
        Some(d) => vec![d.clone()],
        None => r.client.dbs.iter().filter(|d| api.sys.level_in(u, d).is_some() && api.sys.database_names().contains(d)).cloned().collect(),
    }
}

/// How the redirect is put to the person: the host of an https address, "a program on this computer" for the others.
fn redirect_words(uri: &str) -> String {
    match uri.strip_prefix("https://") {
        Some(rest) => format!("the address {}", esc(rest.split(['/', '?']).next().unwrap_or(""))),
        None => "a program on this computer".to_string(),
    }
}

fn audience_words(a: &str) -> &'static str {
    if a == "mcp" {
        "an AI agent through MCP"
    } else {
        "the API"
    }
}

/// The hash of the exact validated request, bound to the session's CSRF value and the person: a form for another session, another
/// person or another request does not carry it.
pub(crate) fn request_hash(api: &Api, csrf: &str, user: &str, raw: &[(String, String)]) -> String {
    let mut canon = format!("consent\0{}\0{}", csrf, user);
    for k in REQUEST_PARAMS {
        canon.push('\0');
        canon.push_str(k);
        canon.push('=');
        match get(raw, k) {
            Some(v) => {
                canon.push('1');
                canon.push_str(v);
            }
            None => canon.push('0'),
        }
    }
    api.sys.oauth_hash(&canon)
}

/// The request's own parameters as hidden fields.  The request's `scope` is carried as `requested_scope`: the checkboxes of the consent
/// form are the `scope` fields, and the two must not be mixed.
fn hidden(raw: &[(String, String)]) -> String {
    raw.iter().map(|(k, v)| format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", esc(if k == "scope" { "requested_scope" } else { k }), esc(v))).collect()
}

/// The request parameters of a posted form (the inverse of `hidden`).
fn request_of(form: &[(String, String)]) -> Vec<(String, String)> {
    REQUEST_PARAMS.iter().filter_map(|k| get(form, if *k == "scope" { "requested_scope" } else { k }).map(|v| (k.to_string(), v.to_string()))).collect()
}

fn authorize_url(issuer: &str, raw: &[(String, String)], extra: &str) -> String {
    let q: Vec<String> = raw.iter().map(|(k, v)| format!("{}={}", crate::oauth_util::pct(k), crate::oauth_util::pct(v))).collect();
    format!("{}/oauth/authorize?{}{}", issuer, q.join("&"), extra)
}

fn sign_in_page(issuer: &str, r: &AuthReq, note: Option<&str>, reauth: Option<&User>, cont: bool) -> Response {
    let mut b = String::new();
    if let Some(n) = note {
        b.push_str(&format!("<div class=\"err\"><p>{}</p></div>", esc(n)));
    }
    b.push_str(&format!("<p><strong>{}</strong> asks to sign you in. Sign in here, on WebMV's own page: the app never sees your password.</p>", esc(&r.client.name)));
    match reauth {
        Some(u) => b.push_str(&format!("<p>Giving an app more than read access asks for your password again. Signed in as <strong>{}</strong>.</p>", esc(&u.name))),
        None => {}
    }
    b.push_str(&format!("<form method=\"post\" action=\"{}/oauth/signin\">{}", esc(issuer), hidden(&r.raw)));
    match reauth {
        Some(u) => b.push_str(&format!("<input type=\"hidden\" name=\"name\" value=\"{}\">", esc(&u.name))),
        None => b.push_str("<label>Name <input type=\"text\" name=\"name\" autocomplete=\"username\" required></label>"),
    }
    b.push_str("<label>Password <input type=\"password\" name=\"password\" autocomplete=\"current-password\" required></label><label>Second-factor code (if you use one) <input type=\"text\" name=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\"></label><button type=\"submit\">Sign in</button></form>");
    // Arriving from another site the browser withheld the studio's SameSite=Strict cookie, so WebMV cannot tell whether someone is signed
    // in here.  "Continue" is a same-site request (a form on this page): it sends the cookie, and leads to the consent page when there is one.
    if reauth.is_none() && cont {
        let mut fields = hidden(&r.raw);
        fields.push_str("<input type=\"hidden\" name=\"continue\" value=\"1\">");
        b = format!("<p>Already signed in on WebMV in this browser? Continue as that person, and you are not asked for the password again.</p><form method=\"get\" action=\"{}/oauth/authorize\">{}<button type=\"submit\" id=\"continue\">Continue</button></form><h2>Or sign in</h2>{}", esc(issuer), fields.replace("name=\"requested_scope\"", "name=\"scope\""), b);
    }
    page(200, "Sign in", &b)
}

/// `GET /oauth/authorize`.
pub(crate) fn authorize(api: &Api, req: &Request, req_id: &str) -> Response {
    let issuer = public_url(api);
    if req.method != "GET" {
        return crate::oauth::method_not_allowed("GET, HEAD");
    }
    let (params, dup) = pairs(&req.query);
    if let Some(d) = dup {
        return error_page(400, &format!("The parameter {} was sent more than once.", d));
    }
    let r = match validate(api, &issuer, &params) {
        Ok(r) => r,
        Err(f) => return fail_response(&issuer, f),
    };
    let sess = session_of(api, req);
    let other = get(&params, "account") == Some("other");
    let Some((_, session, user)) = sess.filter(|_| !other) else {
        // a first arrival with no cookie offers Continue (the same-site step); one that already continued, or chose another account, does not
        return sign_in_page(&issuer, &r, None, None, get(&params, "continue").is_none() && !other);
    };
    consent_page(api, &issuer, &r, &session, &user, req_id)
}

fn consent_page(api: &Api, issuer: &str, r: &AuthReq, session: &ApiSession, u: &User, req_id: &str) -> Response {
    let now = Api::now();
    // an elevated session is never lent to an app
    if session.elevated_until(now, u).is_some() {
        return page(403, "Leave admin mode first", "<div class=\"err\"><p>This browser session is in admin mode. An app is never signed in from admin mode: leave admin mode in the studio, then try again.</p></div>");
    }
    let dbs = candidate_dbs(api, u, r);
    let mut gates: Vec<(String, &'static str, String)> = Vec::new();
    let mut open: Vec<String> = Vec::new();
    for d in &dbs {
        match gate_block(api, u, &r.client, d, &r.audience) {
            None => open.push(d.clone()),
            Some((g, why)) => gates.push((d.clone(), g, why)),
        }
    }
    let best = open.iter().filter_map(|d| api.sys.level_in(u, d)).max().unwrap_or(Level::User);
    let offered_now = offered(best, &r.scopes);
    // a consent to more than read asks for the password again when the person's own sign-in is old (a consent of read only never does)
    let stale = offered_now.iter().any(|s| s != "read") && !open.is_empty() && is_stale(api, session, now);
    let mut b = format!("<p class=\"who\">Signed in as <strong>{}</strong> - <a href=\"{}\">use another account</a></p>", esc(&u.name), esc(&authorize_url(issuer, &r.raw, "&account=other")));
    b.push_str(&format!("<p><strong>{}</strong> ({}) asks to be signed in as you, to use {}.</p>", esc(&r.client.name), redirect_words(&r.redirect_uri), audience_words(&r.audience)));
    let mut allow = true;
    if open.is_empty() {
        allow = false;
        if gates.is_empty() {
            b.push_str("<div class=\"gate\"><p>You have no role in any database this app may use, so there is nothing to give it.</p></div>");
        }
        for (d, g, why) in &gates {
            b.push_str(&format!("<div class=\"gate\"><p>Not possible in {}: the gate <code>{}</code> is closed. {}</p></div>", esc(d), esc(g), esc(why)));
        }
    }
    let hash = request_hash(api, &session.csrf, &u.name, &r.raw);
    b.push_str(&format!("<form method=\"post\" action=\"{}/oauth/consent\">{}<input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"request_hash\" value=\"{}\">", esc(issuer), hidden(&r.raw), esc(&session.csrf), esc(&hash)));
    if allow {
        match &r.db {
            Some(d) => b.push_str(&format!("<p>Database: <strong>{}</strong></p>", esc(d))),
            None => {
                b.push_str("<label>Database <select name=\"database\">");
                for d in &open {
                    b.push_str(&format!("<option value=\"{0}\">{0}</option>", esc(d)));
                }
                b.push_str("</select></label>");
            }
        }
        b.push_str("<fieldset><legend>What the app may do (tick only what you want to give)</legend>");
        for s in &offered_now {
            b.push_str(&format!("<label><input type=\"checkbox\" name=\"scope\" value=\"{0}\"{1}> {0}</label>", esc(s), if s == "read" { " checked" } else { "" }));
        }
        b.push_str("</fieldset>");
        if stale {
            b.push_str(&reauth_fields(u));
        }
        b.push_str("<p>The app gets no more than you have yourself, and you can end its sign-in at any time from your account page.</p>");
        b.push_str("<button type=\"submit\" name=\"decision\" value=\"allow\">Allow</button>");
    }
    b.push_str("<button type=\"submit\" name=\"decision\" value=\"cancel\">Cancel</button></form>");
    let _ = req_id;
    page(200, "Allow this app?", &b)
}

/// `POST /oauth/signin`: the person signs in on WebMV's own page (or asks for the password again), then goes back to the request.
pub(crate) fn signin(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    let issuer = public_url(api);
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    if !origin_ok(req, &issuer) {
        return page(403, "Refused", "<div class=\"err\"><p>This form was not sent from WebMV's own page, so it was refused.</p></div>");
    }
    let Some(body) = crate::oauth_util::form_body(req) else {
        return page(400, "Refused", "<div class=\"err\"><p>The form was not understood.</p></div>");
    };
    let (form, dup) = pairs(&body);
    if let Some(d) = dup {
        return error_page(400, &format!("The field {} was sent more than once.", d));
    }
    let request = request_of(&form);
    let r = match validate(api, &issuer, &request) {
        Ok(r) => r,
        Err(f) => return fail_response(&issuer, f),
    };
    match sign_person_in(api, req, &form, addr, req_id, &r.client.id) {
        Ok(cookie) => {
            let resp = no_store(Response::new(303).header("Location", &authorize_url(&issuer, &r.raw, "")));
            match cookie {
                Some(c) => resp.header("Set-Cookie", &c),
                None => resp,
            }
        }
        Err(Ok(note)) => sign_in_page(&issuer, &r, Some(&note), None, false),
        Err(Err(resp)) => resp,
    }
}

/// Signs a person in on WebMV's own page from a form (`name`, `password`, `code`): password and second factor, with the studio's lock-outs
/// and 429s.  Ok(None): the person was signed in here already and their session's sign-in is made new (asked again); Ok(Some(cookie)):
/// a new session, and the `Set-Cookie` that carries it.  Err(Ok(note)): say this on the page and ask again; Err(Err(response)): answer
/// this.  A person whose account still owes the studio a step (a new password, a second factor, the admin password) is sent there.
pub(crate) fn sign_person_in(api: &Api, req: &Request, form: &[(String, String)], addr: &str, req_id: &str, client_id: &str) -> Result<Option<String>, Result<String, Response>> {
    let now = Api::now();
    if !api.rate.allow(&format!("signin:{}", addr), api.cfg.signin_per_min, now) {
        return Err(Err(page(429, "Too many attempts", "<div class=\"err\"><p>Too many sign-in attempts from this address. Wait a minute and try again.</p></div>").header("Retry-After", "60")));
    }
    let (name, password, code) = (get(form, "name").unwrap_or(""), get(form, "password").unwrap_or(""), get(form, "code").unwrap_or(""));
    let wrong = |note: &str| Err(Ok(note.to_string()));
    let user = match api.sys.authenticate(name, password, addr) {
        Ok(u) => u,
        Err(AuthError::Invalid) => return wrong("The name or the password is wrong."),
        Err(AuthError::Locked { until }) => {
            let secs = if until == 0 { 0 } else { until.saturating_sub(now).div_ceil(1000).max(1) };
            if secs == 0 {
                return wrong("The name or the password is wrong.");
            }
            return Err(Err(page(429, "Too many attempts", "<div class=\"err\"><p>Too many failed sign-ins. Wait before trying again.</p></div>").header("Retry-After", &secs.to_string())));
        }
        Err(AuthError::Internal(e)) => return Err(Err(error_page(500, &e))),
    };
    // what the studio would still ask for before it lets the person in is finished there, not here
    let owes = user.state == State::MustChange || (user.totp.is_none() && user.mfa_required()) || (user.admin && user.admin_hash.is_none());
    if owes {
        return wrong("This account must finish its setup (a new password, a second factor) in the studio first. Sign in there, then come back.");
    }
    if user.totp.is_some() {
        match api.sys.check_second_factor(&user, code, addr) {
            Ok(()) => {}
            Err(AuthError::Invalid) => return wrong("The code is wrong or was used already."),
            Err(AuthError::Locked { .. }) => return Err(Err(page(429, "Too many attempts", "<div class=\"err\"><p>Too many failed sign-ins. Wait before trying again.</p></div>").header("Retry-After", "60"))),
            Err(AuthError::Internal(e)) => return Err(Err(error_page(500, &e))),
        }
    }
    if let Err(e) = api.sys.signed_in(&user, addr) {
        return Err(Err(error_page(500, &e)));
    }
    audit(api, &user.name, addr, Outcome::Success, "signin", &user.name, client_id, req_id, "signed in on the app sign-in page");
    // the same person already signed in here asks again: their own session, its sign-in made new; anyone else gets a session of their own
    if let Some((_, s, u)) = session_of(api, req) {
        if u.name == user.name {
            s.authed_ms.store(now, Ordering::SeqCst);
            return Ok(None);
        }
    }
    if api.sessions.live_for(&user.name, now) >= limits::SESSIONS_PER_PERSON {
        return Err(Err(page(429, "Too many sessions", "<div class=\"err\"><p>You already have the most sessions open. Sign out of one in the studio, then try again.</p></div>").header("Retry-After", "60")));
    }
    let (id, _s) = api.sessions.insert_new(ApiSession::new(&user.name, None, addr, now, Pending { change_password: false, mfa: Mfa::None, admin_password: false }));
    Ok(Some(format!("{}={}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}", COOKIE, id, api.sessions.absolute_ms() / 1000)))
}

fn denied_page(why: &str) -> Response {
    page(403, "Refused", &format!("<div class=\"err\"><p>{}</p></div><p>Nothing was given to the app.</p>", esc(why)))
}

/// `POST /oauth/consent`: the person's answer.  Bound to the session and the person it was drawn for, to the exact request, and to this
/// site (`Origin`); the whole request is validated again.  Allow makes the code; Cancel is `access_denied`.
pub(crate) fn consent(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    let issuer = public_url(api);
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    if !origin_ok(req, &issuer) {
        return denied_page("This answer was not sent from WebMV's own page (its Origin is not this site's), so it was refused.");
    }
    let Some(body) = crate::oauth_util::form_body(req) else {
        return denied_page("The answer was not understood.");
    };
    let (form, _) = pairs(&body);
    // only the scope checkboxes may repeat
    for (i, (k, _)) in form.iter().enumerate() {
        if k != "scope" && form[..i].iter().any(|(j, _)| j == k) {
            return error_page(400, &format!("The field {} was sent more than once.", k));
        }
    }
    let Some((_, session, user)) = session_of(api, req) else {
        return denied_page("There is no signed-in session for this answer. Start again from the app.");
    };
    if !crypto::ct_eq(get(&form, "csrf").unwrap_or("").as_bytes(), session.csrf.as_bytes()) {
        return denied_page("The answer does not carry this session's CSRF value, so it was refused.");
    }
    let request = request_of(&form);
    let r = match validate(api, &issuer, &request) {
        Ok(r) => r,
        Err(f) => return fail_response(&issuer, f),
    };
    let want = request_hash(api, &session.csrf, &user.name, &r.raw);
    if !crypto::ct_eq(get(&form, "request_hash").unwrap_or("").as_bytes(), want.as_bytes()) {
        return denied_page("This answer is for another request, another session or another person, so it was refused.");
    }
    let (cid, now) = (r.client.id.clone(), Api::now());
    match get(&form, "decision") {
        Some("cancel") => {
            audit(api, &user.name, addr, Outcome::Denied, "consent_refused", &user.name, &cid, req_id, "the person refused");
            return fail_response(&issuer, Fail::Back { redirect_uri: r.redirect_uri.clone(), state: r.state.clone(), code: "access_denied", description: "The person said no.".to_string() });
        }
        Some("allow") => {}
        _ => return denied_page("The answer is neither Allow nor Cancel."),
    }
    if session.elevated_until(now, &user).is_some() {
        return denied_page("This session is in admin mode. An app is never signed in from admin mode: leave it in the studio first.");
    }
    // the database: the request's own, or the one the person picked among those the client may use
    let db = match &r.db {
        Some(d) => d.clone(),
        None => match get(&form, "database") {
            Some(d) if r.client.dbs.iter().any(|x| x == d) => d.to_string(),
            _ => return denied_page("Pick one of the databases the app may use."),
        },
    };
    if let Some((gate, why)) = gate_block(api, &user, &r.client, &db, &r.audience) {
        audit(api, &user.name, addr, Outcome::Denied, "consent_refused", &user.name, &cid, req_id, &format!("a gate is closed: {}", gate));
        return denied_page(&format!("A gate is closed ({}): {}", gate, why));
    }
    let level = api.sys.level_in(&user, &db).unwrap_or(Level::User);
    let allowed = offered(level, &r.scopes);
    let mut chosen: Vec<String> = Vec::new();
    for (k, v) in &form {
        if k == "scope" && allowed.contains(v) && !chosen.contains(v) {
            chosen.push(v.clone());
        }
    }
    // read is always part of it: a token that cannot read has no use
    if !chosen.iter().any(|s| s == "read") {
        chosen.push("read".to_string());
    }
    if chosen.iter().any(|s| s != "read") && is_stale(api, &session, now) && !reauth_ok(api, &session, &user, &form, addr) {
        return denied_page("Your sign-in is too old to agree to more than read access. Enter your password (and second-factor code) with your answer, or tick read only.");
    }
    let chosen = auth::normalise_scopes(&chosen).unwrap_or_else(|_| vec!["read".to_string()]);
    let code = format!("wmvo_{}", crate::oauth_util::random_value(32));
    let valid_until = now + 60_000;
    let rec = jx::obj(vec![
        ("kind", jx::s("oauth.code/1")),
        ("client", jx::s(&cid)),
        ("redirect_uri", jx::s(&r.redirect_uri)),
        ("challenge", jx::s(&r.challenge)),
        ("audience", jx::s(&r.audience)),
        ("db", jx::s(&db)),
        ("scopes", jx::arr_s(chosen.iter().map(|s| s.as_str()))),
        ("user", jx::s(&user.name)),
        ("valid_until", jx::n(valid_until)),
        ("exp", jx::n(valid_until)),
        ("used", jx::b(false)),
    ]);
    if let Err(e) = api.sys.oauth_put(&format!("{}{}", auth::oauth::CODES, api.sys.oauth_hash(&code)), &rec) {
        return error_page(500, &e);
    }
    let narrowed = chosen.len() < allowed.len() || allowed.len() < r.scopes.len();
    audit(api, &user.name, addr, Outcome::Success, if narrowed { "consent_narrowed" } else { "consent_given" }, &user.name, &cid, req_id, &format!("consent given for {} in {} with scopes {}", r.audience, db, chosen.join(",")));
    audit(api, &user.name, addr, Outcome::Success, "code_issued", &user.name, &cid, req_id, "an authorization code was issued");
    let mut p: Vec<(&str, &str)> = vec![("code", &code)];
    if let Some(s) = &r.state {
        p.push(("state", s));
    }
    p.push(("iss", &issuer));
    redirect_to(&r.redirect_uri, &p)
}

/// Whether the person's own sign-in is older than `oauth_recent_signin_seconds`.
pub(crate) fn is_stale(api: &Api, session: &ApiSession, now: u64) -> bool {
    now.saturating_sub(session.authed_ms.load(Ordering::SeqCst)) > api.sys.system_num("oauth_recent_signin_seconds") * 1000
}

/// The fields that ask for the password again, inside the consent form, for a person whose sign-in is old.
pub(crate) fn reauth_fields(u: &User) -> String {
    let mut s = String::from("<p>Your sign-in is not recent. Giving more than read access asks for your password again; tick read only to go on without it.</p><label>Password <input type=\"password\" name=\"password\" autocomplete=\"current-password\"></label>");
    if u.totp.is_some() {
        s.push_str("<label>Second-factor code <input type=\"text\" name=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\"></label>");
    }
    s
}

/// Checks the password (and second factor) posted with an answer; on success the session's sign-in is made new.
pub(crate) fn reauth_ok(api: &Api, session: &ApiSession, u: &User, form: &[(String, String)], addr: &str) -> bool {
    let (pw, code) = (get(form, "password").unwrap_or(""), get(form, "code").unwrap_or(""));
    if pw.is_empty() || api.sys.authenticate(&u.name, pw, addr).is_err() {
        return false;
    }
    if u.totp.is_some() && api.sys.check_second_factor(u, code, addr).is_err() {
        return false;
    }
    session.authed_ms.store(Api::now(), Ordering::SeqCst);
    true
}

/// The members of a code record the token endpoint reads.
pub(crate) fn json_list(j: &Json, k: &str) -> Vec<String> {
    use auth::jx::Get;
    j.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default()
}
