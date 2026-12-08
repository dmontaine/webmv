// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The device authorization grant (oauth-design.md 4, RFC 8628): a device with no browser asks for a code
//! (`POST /oauth/device_authorization`), the person enters it on WebMV's own `/device` page - always confirming it, whatever link they
//! came by - and the device polls `POST /oauth/token` until it is answered.  The tight defaults: a code is confirmed by a person who
//! sees who asked, when and from where; read-only unless the client was registered with more; never `deploy`; seven days at most;
//! wrong codes are counted per person and persisted.

use crate::oauth::public_url;
use crate::oauth_flow::{gate_block, json_list, offered};
use crate::oauth_token::{authenticate_client, new_refresh};
use crate::oauth_util::{audit, error_page, esc, get, json_error, no_store, origin_ok, page, pairs, random_value, session_of};
use crate::Api;
use auth::jx::{self, Get};
use auth::oauth::{Client, DEVICES, USER_CODES, WRONG_CODES};
use auth::{Level, User};
use http::{Request, Response};
use journal::audit::Outcome;
use text::json::Json;

/// The 20 consonants a user code is made of (no vowels, so no word; no look-alikes).
const ALPHABET: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
/// The delivered poll interval and what `slow_down` adds to it.
const INTERVAL: u64 = 5;
/// Five wrong codes within fifteen minutes lock the person's `/device` page for fifteen minutes.
const WRONG_MAX: usize = 5;
const WINDOW_MS: u64 = 15 * 60_000;
/// Device codes asked for per minute from one address.
const PER_MINUTE: u32 = 10;

fn user_code() -> String {
    let mut out = String::new();
    while out.len() < 8 {
        for b in crypto::random_bytes(16) {
            if b < 240 && out.len() < 8 {
                out.push(ALPHABET[(b % 20) as usize] as char);
            }
        }
    }
    out
}

fn shown(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

/// A typed code made plain: upper case, no dash or space; None unless it is eight letters of the alphabet.
fn normalise(typed: &str) -> Option<String> {
    let c: String = typed.chars().filter(|c| !matches!(c, '-' | ' ')).map(|c| c.to_ascii_uppercase()).collect();
    (c.len() == 8 && c.bytes().all(|b| ALPHABET.contains(&b))).then_some(c)
}

/// `POST /oauth/device_authorization`.
pub(crate) fn authorization(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    let sys = &api.sys;
    let now = Api::now();
    if !api.rate.allow(&format!("oauth-device:{}", addr), PER_MINUTE, now) {
        return json_error(api, 429, "slow_down", "Too many device codes were asked for from this address. Wait a minute.").header("Retry-After", "60");
    }
    let Some(body) = crate::oauth_util::form_body(req) else {
        return json_error(api, 400, "invalid_request", "The body must be application/x-www-form-urlencoded.");
    };
    let (form, dup) = pairs(&body);
    if let Some(d) = dup {
        return json_error(api, 400, "invalid_request", &format!("The parameter {} was sent more than once.", d));
    }
    let client = match authenticate_client(api, req, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if !client.allows_flow("device") {
        return json_error(api, 400, "unauthorized_client", "This client may not use the device flow.");
    }
    let issuer = public_url(api);
    // scopes: only the client's device ceiling is offered; an unknown word is refused, a known one beyond it dropped, none means read
    let mut scopes: Vec<String> = Vec::new();
    for w in get(&form, "scope").unwrap_or("").split(' ').filter(|w| !w.is_empty()) {
        if !auth::SCOPES.contains(&w) {
            return json_error(api, 400, "invalid_scope", &format!("The scope {} does not exist.", w));
        }
        if client.device_scopes.iter().any(|s| s == w) && w != "deploy" && !scopes.iter().any(|s| s == w) {
            scopes.push(w.to_string());
        }
    }
    if scopes.is_empty() {
        scopes.push("read".to_string());
    }
    let (audience, db) = match get(&form, "resource") {
        Some(r) => match crate::oauth_flow::parse_resource(&issuer, r) {
            Some(x) => x,
            None => return json_error(api, 400, "invalid_target", "The resource is not one this server offers."),
        },
        None if client.audiences.len() == 1 => (client.audiences[0].clone(), if client.audiences[0] == "api" && client.dbs.len() == 1 { Some(client.dbs[0].clone()) } else { None }),
        None => return json_error(api, 400, "invalid_target", "No resource was named and this client may ask for more than one audience."),
    };
    if !client.audiences.iter().any(|a| *a == audience) || db.as_ref().is_some_and(|d| !client.dbs.iter().any(|x| x == d)) {
        return json_error(api, 400, "invalid_target", "This client may not ask for that resource.");
    }
    // pending codes per client (rows that expire)
    let max = sys.system_num("oauth_device_pending_max") as usize;
    let pending = sys.oauth_scan(DEVICES).unwrap_or_default().iter().filter(|(_, j)| j.str("client") == Some(client.id.as_str()) && j.num("exp").unwrap_or(0) > now && matches!(j.str("state"), Some("pending") | Some("allowed"))).count();
    if pending >= max {
        return json_error(api, 429, "slow_down", "This client has too many device codes waiting. Wait for some to expire.").header("Retry-After", "60");
    }
    let life = sys.system_num("oauth_device_code_seconds") * 1000;
    let device_code = format!("wmvv_{}", random_value(32));
    let dkey = format!("{}{}", DEVICES, sys.oauth_hash(&device_code));
    let mut code = user_code();
    for _ in 0..8 {
        if sys.oauth_get(&format!("{}{}", USER_CODES, code)).ok().flatten().is_none_or(|j| j.num("exp").unwrap_or(0) <= now) {
            break;
        }
        code = user_code();
    }
    let drec = jx::obj(vec![
        ("kind", jx::s("oauth.device/1")),
        ("client", jx::s(&client.id)),
        ("user_code", jx::s(&code)),
        ("audience", jx::s(&audience)),
        ("db", jx::s(db.as_deref().unwrap_or(""))),
        ("scopes", jx::arr_s(scopes.iter().map(|s| s.as_str()))),
        ("asked_at", jx::n(now)),
        ("addr", jx::s(addr)),
        ("exp", jx::n(now + life)),
        ("state", jx::s("pending")),
        ("user", jx::s("")),
        ("interval", jx::n(INTERVAL)),
        ("last_poll", jx::n(0)),
    ]);
    let urec = jx::obj(vec![("kind", jx::s("oauth.usercode/1")), ("device", jx::s(&dkey)), ("client", jx::s(&client.id)), ("exp", jx::n(now + life))]);
    if let Err(e) = sys.oauth_commit(&[(dkey, drec), (format!("{}{}", USER_CODES, code), urec)], &[]) {
        return json_error(api, 500, "server_error", &e);
    }
    audit(api, "oauth", addr, Outcome::Success, "device_code_issued", "", &client.id, req_id, "a device asked for a sign-in code");
    let body = jx::obj(vec![
        ("device_code", jx::s(&device_code)),
        ("user_code", jx::s(&shown(&code))),
        ("verification_uri", jx::s(&format!("{}/device", issuer))),
        ("verification_uri_complete", jx::s(&format!("{}/device?user_code={}", issuer, shown(&code)))),
        ("expires_in", jx::n(life / 1000)),
        ("interval", jx::n(INTERVAL)),
    ]);
    no_store(Response::new(200).json(body.to_text()))
}

// ---- the person's side: /device ------------------------------------------------------------------------------

fn wrong_key(user: &str) -> String {
    format!("{}{}", WRONG_CODES, user)
}

/// When the person's `/device` page is locked until (ms), 0 when it is not.
fn locked_until(api: &Api, user: &str, now: u64) -> u64 {
    api.sys.oauth_get(&wrong_key(user)).ok().flatten().map(|j| j.num("locked_until").unwrap_or(0)).filter(|u| *u > now).unwrap_or(0)
}

/// Counts a wrong code against the person (persisted, so a restart forgets nothing); the fifth within fifteen minutes locks the page for fifteen.
fn note_wrong(api: &Api, user: &str, now: u64) -> u64 {
    let _g = api.sys.oauth_guard();
    let mut fails: Vec<u64> = api.sys.oauth_get(&wrong_key(user)).ok().flatten().map(|j| j.arr("fails").map(|a| a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect()).unwrap_or_default()).unwrap_or_default();
    fails.retain(|t| now.saturating_sub(*t) < WINDOW_MS);
    fails.push(now);
    let locked = if fails.len() >= WRONG_MAX { now + WINDOW_MS } else { 0 };
    if locked > 0 {
        fails.clear();
    }
    let rec = jx::obj(vec![("kind", jx::s("oauth.wrong/1")), ("fails", Json::Arr(fails.iter().map(|t| jx::n(*t)).collect())), ("locked_until", jx::n(locked)), ("exp", jx::n(now + 2 * WINDOW_MS))]);
    let _ = api.sys.oauth_put(&wrong_key(user), &rec);
    locked
}

fn locked_page(until: u64) -> Response {
    let secs = until.saturating_sub(Api::now()).div_ceil(1000).max(1);
    page(429, "Too many wrong codes", "<div class=\"err\"><p>Too many wrong codes were entered. This page is locked for a while. Only enter codes you started yourself.</p></div>").header("Retry-After", &secs.to_string())
}

fn sign_in_page(issuer: &str, code: &str, note: Option<&str>) -> Response {
    let mut b = String::new();
    if let Some(n) = note {
        b.push_str(&format!("<div class=\"err\"><p>{}</p></div>", esc(n)));
    }
    b.push_str("<p>Sign in on WebMV's own page to enter the code a device shows you.</p>");
    b.push_str(&format!("<form method=\"post\" action=\"{}/device/signin\"><input type=\"hidden\" name=\"user_code\" value=\"{}\"><label>Name <input type=\"text\" name=\"name\" autocomplete=\"username\" required></label><label>Password <input type=\"password\" name=\"password\" autocomplete=\"current-password\" required></label><label>Second-factor code (if you use one) <input type=\"text\" name=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\"></label><button type=\"submit\">Sign in</button></form>", esc(issuer), esc(code)));
    page(200, "Sign in", &b)
}

fn entry_page(issuer: &str, user: &User, csrf: &str, prefill: &str, note: Option<&str>) -> Response {
    let mut b = format!("<p class=\"who\">Signed in as <strong>{}</strong></p>", esc(&user.name));
    if let Some(n) = note {
        b.push_str(&format!("<div class=\"err\"><p>{}</p></div>", esc(n)));
    }
    b.push_str(&format!("<p>Enter the code the device shows. Only enter a code you started yourself, on a device in front of you.</p><form method=\"post\" action=\"{}/device\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><label>Code <input type=\"text\" name=\"user_code\" value=\"{}\" autocomplete=\"off\" autocapitalize=\"characters\" required></label><button type=\"submit\">Continue</button></form>", esc(issuer), esc(csrf), esc(prefill)));
    page(200, "Sign in a device", &b)
}

/// `GET /device` and `POST /device`.
pub(crate) fn device_page(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    let issuer = public_url(api);
    let now = Api::now();
    let Some((_, session, user)) = session_of(api, req) else {
        let (q, _) = pairs(&req.query);
        if req.method == "POST" {
            return page(403, "Refused", "<div class=\"err\"><p>There is no signed-in session for this answer. Start again at /device.</p></div>");
        }
        return sign_in_page(&issuer, get(&q, "user_code").unwrap_or(""), None);
    };
    if session.elevated_until(now, &user).is_some() {
        return page(403, "Leave admin mode first", "<div class=\"err\"><p>This browser session is in admin mode. A device is never signed in from admin mode: leave admin mode in the studio, then try again.</p></div>");
    }
    let until = locked_until(api, &user.name, now);
    if until > 0 && req.method != "POST" {
        return locked_page(until);
    }
    if req.method == "GET" {
        let (q, _) = pairs(&req.query);
        // the link only FILLS IN the code: the person always enters it and confirms it
        return entry_page(&issuer, &user, &session.csrf, get(&q, "user_code").unwrap_or(""), None);
    }
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("GET, HEAD, POST");
    }
    if !origin_ok(req, &issuer) {
        return page(403, "Refused", "<div class=\"err\"><p>This answer was not sent from WebMV's own page (its Origin is not this site's), so it was refused.</p></div>");
    }
    let Some(body) = crate::oauth_util::form_body(req) else {
        return page(403, "Refused", "<div class=\"err\"><p>The answer was not understood.</p></div>");
    };
    let (form, _) = pairs(&body);
    if let Some(d) = crate::oauth_util::dup_except(&form, "scope") {
        return error_page(400, &format!("The field {} was sent more than once.", d));
    }
    if !crypto::ct_eq(get(&form, "csrf").unwrap_or("").as_bytes(), session.csrf.as_bytes()) {
        return page(403, "Refused", "<div class=\"err\"><p>The answer does not carry this session's CSRF value, so it was refused.</p></div>");
    }
    // a refused post (no session, another site, no CSRF value) changed nothing above; the lock-out of a person who entered wrong codes
    // stops the entering of codes, nothing else
    if until > 0 {
        return locked_page(until);
    }
    let typed = get(&form, "user_code").unwrap_or("");
    let row = normalise(typed).and_then(|c| find_pending(api, &c, now));
    if row.is_none() && get(&form, "decision").is_some() {
        // an answer for a code that is not waiting (answered already, expired): refused, and not a wrong code the person typed
        return page(403, "Refused", "<div class=\"err\"><p>That code is not waiting for an answer any more.</p></div>");
    }
    let Some((dkey, drec)) = row else {
        let locked = note_wrong(api, &user.name, now);
        audit(api, &user.name, addr, Outcome::Denied, "device_code_wrong", &user.name, "", req_id, "a device code that is not valid was entered");
        if locked > 0 {
            audit(api, &user.name, addr, Outcome::Denied, "device_locked", &user.name, "", req_id, "five wrong device codes: the device page is locked for this person");
            return locked_page(locked);
        }
        return entry_page(&issuer, &user, &session.csrf, "", Some("That code is not valid, or it has expired or was used already."));
    };
    let client_id = drec.str("client").unwrap_or("").to_string();
    let Some(client) = api.sys.oauth_client_by_id(&client_id).ok().flatten().filter(|c| !c.disabled && c.allows_flow("device")) else {
        return page(403, "Refused", "<div class=\"err\"><p>The app that asked is not allowed any more.</p></div>");
    };
    let audience = drec.str("audience").unwrap_or("api").to_string();
    let fixed_db = drec.str("db").filter(|d| !d.is_empty()).map(str::to_string);
    let dbs: Vec<String> = match &fixed_db {
        Some(d) => vec![d.clone()],
        None => client.dbs.iter().filter(|d| api.sys.level_in(&user, d).is_some()).cloned().collect(),
    };
    let asked = json_list(&drec, "scopes");
    let mut open: Vec<String> = Vec::new();
    let mut gates: Vec<(String, &'static str, String)> = Vec::new();
    for d in &dbs {
        match gate_block(api, &user, &client, d, &audience) {
            Ok(_) => open.push(d.clone()),
            Err((g, why)) => gates.push((d.clone(), g, why)),
        }
    }
    let code_plain = drec.str("user_code").unwrap_or("").to_string();
    let hash = confirm_hash(api, &session.csrf, &user.name, &code_plain);
    if get(&form, "decision").is_none() {
        // the first answer: show who asked, and ask for the confirmation
        let best = open.iter().filter_map(|d| api.sys.level_in(&user, d)).max();
        let offered_now = offered(best, &asked);
        let stale = offered_now.iter().any(|s| s != "read") && !open.is_empty() && crate::oauth_flow::is_stale(api, &session, now);
        let mut b = format!("<p class=\"who\">Signed in as <strong>{}</strong></p>", esc(&user.name));
        b.push_str(&format!("<p>Is this the code on the device in front of you? <strong>{}</strong></p>", esc(&shown(&code_plain))));
        b.push_str(&format!(
            "<div class=\"gate\"><p>A device is asking to sign in as you. It asked at {} from {}. Only continue if you started this yourself on a device in front of you. Nobody from support will ever send you this link or this code.</p></div>",
            esc(&http::timefmt::iso8601(drec.num("asked_at").unwrap_or(0))),
            esc(drec.str("addr").unwrap_or(""))
        ));
        b.push_str(&format!("<p><strong>{}</strong> would use {}.</p>", esc(&client.name), if audience == "mcp" { "an AI agent through MCP" } else { "the API" }));
        let allow = !open.is_empty();
        if !allow {
            if gates.is_empty() {
                b.push_str("<div class=\"gate\"><p>You have no role in any database this device may use.</p></div>");
            }
            for (d, g, why) in &gates {
                b.push_str(&format!("<div class=\"gate\"><p>Not possible in {}: the gate <code>{}</code> is closed. {}</p></div>", esc(d), esc(g), esc(why)));
            }
        }
        b.push_str(&format!("<form method=\"post\" action=\"{}/device\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"user_code\" value=\"{}\"><input type=\"hidden\" name=\"request_hash\" value=\"{}\">", esc(&issuer), esc(&session.csrf), esc(&code_plain), esc(&hash)));
        if allow {
            match &fixed_db {
                Some(d) => b.push_str(&format!("<p>Database: <strong>{}</strong></p>", esc(d))),
                None => {
                    b.push_str("<label>Database <select name=\"database\">");
                    for d in &open {
                        b.push_str(&format!("<option value=\"{0}\">{0}</option>", esc(d)));
                    }
                    b.push_str("</select></label>");
                }
            }
            b.push_str("<fieldset><legend>What the device may do</legend>");
            for s in &offered_now {
                b.push_str(&format!("<label><input type=\"checkbox\" name=\"scope\" value=\"{0}\"{1}> {0}</label>", esc(s), if s == "read" { " checked" } else { "" }));
            }
            b.push_str("</fieldset>");
            if stale {
                b.push_str(&crate::oauth_flow::reauth_fields(&user));
            }
            b.push_str("<button type=\"submit\" name=\"decision\" value=\"allow\">Allow</button>");
        }
        b.push_str("<button type=\"submit\" name=\"decision\" value=\"cancel\">Cancel</button></form>");
        return page(200, "Allow this device?", &b);
    }
    // the second answer: the confirmation
    if !crypto::ct_eq(get(&form, "request_hash").unwrap_or("").as_bytes(), hash.as_bytes()) {
        return page(403, "Refused", "<div class=\"err\"><p>This answer is for another code, another session or another person, so it was refused.</p></div>");
    }
    let finish = |state: &str, extra: Vec<(&str, Json)>| {
        let mut m: Vec<(String, Json)> = match &drec {
            Json::Obj(m) => m.iter().filter(|(k, _)| k != "state" && k != "user" && k != "exp").cloned().collect(),
            _ => Vec::new(),
        };
        m.push(("state".to_string(), jx::s(state)));
        m.push(("user".to_string(), jx::s(&user.name)));
        m.push(("exp".to_string(), jx::n(drec.num("exp").unwrap_or(now))));
        for (k, v) in extra {
            m.push((k.to_string(), v));
        }
        // the user code is dead whatever the answer: allowed or denied it is used once
        api.sys.oauth_commit(&[(dkey.clone(), Json::Obj(m))], &[format!("{}{}", USER_CODES, code_plain)])
    };
    match get(&form, "decision") {
        Some("cancel") => {
            let _ = finish("denied", vec![]);
            audit(api, &user.name, addr, Outcome::Denied, "consent_refused", &user.name, &client.id, req_id, "the person refused the device (device consent)");
            page(200, "Refused", "<p>The device was not signed in. You can close this page.</p>")
        }
        Some("allow") => {
            let db = match &fixed_db {
                Some(d) => d.clone(),
                None => match get(&form, "database") {
                    Some(d) if open.iter().any(|x| x == d) => d.to_string(),
                    _ => return page(403, "Refused", "<div class=\"err\"><p>Pick one of the databases the device may use.</p></div>"),
                },
            };
            let level = match gate_block(api, &user, &client, &db, &audience) {
                Ok(level) => level,
                Err((gate, why)) => return page(403, "Refused", &format!("<div class=\"err\"><p>A gate is closed ({}): {}</p></div><p>Nothing was given to the device.</p>", esc(gate), esc(&why))),
            };
            let allowed = offered(Some(level), &asked);
            let mut chosen: Vec<String> = Vec::new();
            for (k, v) in &form {
                if k == "scope" && allowed.contains(v) && !chosen.contains(v) {
                    chosen.push(v.clone());
                }
            }
            if !chosen.iter().any(|s| s == "read") {
                chosen.push("read".to_string());
            }
            if chosen.iter().any(|s| s != "read") && crate::oauth_flow::is_stale(api, &session, now) && !crate::oauth_flow::reauth_ok(api, &session, &user, &form, addr) {
                return page(403, "Refused", "<div class=\"err\"><p>Your sign-in is too old to agree to more than read access. Enter your password (and second-factor code) with your answer, or tick read only.</p></div>");
            }
            let chosen = auth::normalise_scopes(&chosen).unwrap_or_else(|_| vec!["read".to_string()]);
            if finish("allowed", vec![("db", jx::s(&db)), ("scopes", jx::arr_s(chosen.iter().map(|s| s.as_str())))]).is_err() {
                return error_page(500, "WebMV could not save the answer.");
            }
            audit(api, &user.name, addr, Outcome::Success, if chosen.len() < allowed.len() { "consent_narrowed" } else { "consent_given" }, &user.name, &client.id, req_id, &format!("consent given for a device (device consent) for {} in {} with scopes {}", audience, db, chosen.join(",")));
            page(200, "Done", "<p>The device is signed in. You can close this page.</p>")
        }
        _ => page(403, "Refused", "<div class=\"err\"><p>The answer is neither Allow nor Cancel.</p></div>"),
    }
}

/// `POST /device/signin`: the person signs in on WebMV's own page and is sent back to `/device`.
pub(crate) fn device_signin(api: &Api, req: &Request, req_id: &str, addr: &str) -> Response {
    let issuer = public_url(api);
    if req.method != "POST" {
        return crate::oauth::method_not_allowed("POST");
    }
    let code = {
        let Some(body) = crate::oauth_util::form_body(req) else { return error_page(400, "The form was not understood.") };
        let (form, dup) = pairs(&body);
        if dup.is_some() {
            return error_page(400, "A field was sent more than once.");
        }
        if !origin_ok(req, &issuer) {
            return page(403, "Refused", "<div class=\"err\"><p>This form was not sent from WebMV's own page, so it was refused.</p></div>");
        }
        match crate::oauth_flow::sign_person_in(api, req, &form, addr, req_id, "") {
            Ok(done) => (done, get(&form, "user_code").unwrap_or("").to_string()),
            Err(Ok(note)) => return sign_in_page(&issuer, get(&form, "user_code").unwrap_or(""), Some(&note)),
            Err(Err(r)) => return r,
        }
    };
    let loc = if code.1.is_empty() { format!("{}/device", issuer) } else { format!("{}/device?user_code={}", issuer, crate::oauth_util::pct(&code.1)) };
    let mut r = no_store(Response::new(303).header("Location", &loc));
    if let Some(c) = code.0 {
        r = r.header("Set-Cookie", &c);
    }
    r
}

fn confirm_hash(api: &Api, csrf: &str, user: &str, code: &str) -> String {
    api.sys.oauth_hash(&format!("device\0{}\0{}\0{}", csrf, user, code))
}

/// The device row a typed code stands for, when it is pending and in its time.
fn find_pending(api: &Api, code: &str, now: u64) -> Option<(String, Json)> {
    let u = api.sys.oauth_get(&format!("{}{}", USER_CODES, code)).ok()??;
    if u.num("exp").unwrap_or(0) <= now {
        return None;
    }
    let dkey = u.str("device")?.to_string();
    let d = api.sys.oauth_get(&dkey).ok()??;
    (d.str("state") == Some("pending") && d.num("exp").unwrap_or(0) > now).then_some((dkey, d))
}

/// The device code grant of `POST /oauth/token`.
pub(crate) fn grant_device(api: &Api, req_id: &str, addr: &str, client: &Client, form: &Vec<(String, String)>) -> Response {
    let sys = &api.sys;
    if !client.allows_flow("device") {
        return json_error(api, 400, "unauthorized_client", "This client may not use the device flow.");
    }
    let Some(code) = get(form, "device_code") else {
        return json_error(api, 400, "invalid_request", "device_code is required.");
    };
    let key = sys.oauth_key_for(DEVICES, code);
    let now = Api::now();
    // what the poll found, decided while the lock is held
    enum Poll {
        Answer(Response),
        Issue(Json),
    }
    let poll = {
        let _g = sys.oauth_guard();
        match sys.oauth_get(&key) {
            Ok(Some(d)) if d.str("kind") == Some("oauth.device/1") && d.str("client") == Some(client.id.as_str()) => {
                let interval = d.num("interval").unwrap_or(INTERVAL);
                if d.num("exp").unwrap_or(0) <= now {
                    Poll::Answer(json_error(api, 400, "expired_token", "The device code expired. Ask for a new one."))
                } else {
                    match d.str("state") {
                        Some("denied") => Poll::Answer(json_error(api, 400, "access_denied", "The person refused the device.")),
                        Some("redeemed") => Poll::Answer(json_error(api, 400, "invalid_grant", "The device code was used already.")),
                        Some("allowed") => {
                            let mut done = d.clone();
                            if let Json::Obj(m) = &mut done {
                                m.retain(|(k, _)| k != "state");
                                m.push(("state".to_string(), jx::s("redeemed")));
                            }
                            let _ = sys.oauth_put(&key, &done);
                            Poll::Issue(d)
                        }
                        _ => {
                            // pending: polling faster than the interval is told to slow down (and the interval grows by five seconds)
                            let last = d.num("last_poll").unwrap_or(0);
                            let mut upd = d.clone();
                            let reply = if last != 0 && now.saturating_sub(last) < interval * 1000 {
                                if let Json::Obj(m) = &mut upd {
                                    m.retain(|(k, _)| k != "interval" && k != "last_poll");
                                    m.push(("interval".to_string(), jx::n(interval + 5)));
                                    m.push(("last_poll".to_string(), jx::n(now)));
                                }
                                json_error(api, 400, "slow_down", &format!("Poll no faster than every {} seconds: the interval is now {}.", interval, interval + 5))
                            } else {
                                if let Json::Obj(m) = &mut upd {
                                    m.retain(|(k, _)| k != "last_poll");
                                    m.push(("last_poll".to_string(), jx::n(now)));
                                }
                                json_error(api, 400, "authorization_pending", "The person has not answered yet.")
                            };
                            let _ = sys.oauth_put(&key, &upd);
                            Poll::Answer(reply)
                        }
                    }
                }
            }
            Ok(_) => Poll::Answer(json_error(api, 400, "invalid_grant", "The device code is not valid.")),
            Err(e) => Poll::Answer(json_error(api, 500, "server_error", &e)),
        }
    };
    let d = match poll {
        Poll::Answer(r) => return r,
        Poll::Issue(d) => d,
    };
    let (name, audience, db) = (d.str("user").unwrap_or("").to_string(), d.str("audience").unwrap_or("api").to_string(), d.str("db").unwrap_or("").to_string());
    let user = match sys.user(&name) {
        Ok(Some(u)) => u,
        _ => return json_error(api, 400, "invalid_grant", "The person is not known any more."),
    };
    if matches!(user.state, auth::State::Locked | auth::State::Removed) {
        return json_error(api, 400, "access_denied", "The person's account is locked or removed.");
    }
    let level = match gate_block(api, &user, client, &db, &audience) {
        Ok(level) => level,
        Err((gate, why)) => return json_error(api, 400, "access_denied", &format!("The gate {} is closed: {}", gate, why)),
    };
    let scopes: Vec<String> = json_list(&d, "scopes").into_iter().filter(|s| client.device_scopes.iter().any(|c| c == s) && s != "deploy").collect();
    let scopes = auth::normalise_scopes(&scopes).unwrap_or_else(|_| vec!["read".to_string()]);
    // a device's sign-in lasts seven days at most
    let life = (sys.system_num("oauth_authorization_max_seconds") * 1000).min(7 * 86_400_000);
    let a = match sys.oauth_authorization_create(client, &user.name, &audience, &db, &scopes, "device", life) {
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
    let _ = sys.oauth_clear_notices(&user.name, &client.id);
    audit(api, &user.name, addr, Outcome::Success, "device_redeemed", &user.name, &client.id, req_id, "a device code was redeemed for tokens");
    let m = vec![
        ("access_token", jx::s(&access)),
        ("token_type", jx::s("Bearer")),
        ("expires_in", jx::n(t.expires.saturating_sub(Api::now()).div_ceil(1000))),
        ("refresh_token", jx::s(&refresh)),
        ("scope", jx::s(&scopes.join(" "))),
        ("db", jx::s(&db)),
    ];
    no_store(Response::new(200).json(jx::obj(m).to_text()))
}
