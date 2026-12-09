// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Signing in for apps (interface step V4, `oauth-design.md`): the registered clients, the authorizations a person gave them, and the
//! access tokens of those authorizations.  Everything is stored in the system database's `ACTION_CONFIRMATIONS` keyspace under its own
//! key prefixes (`oauth/c/` clients, `oauth/a/` authorizations, `oauth/k/` codes, `oauth/r/` refresh tokens, `oauth/d/` device codes,
//! `oauth/u/` user codes, `oauth/w/` the per-person wrong-code count, `oauth/n/` notices); the access token is an ordinary token row
//! (`TOKENS`) that carries an `OauthRef`.  The HTTP side (pages, the token endpoint) is the `api` crate's; this module is what must
//! stay true whoever calls it: a redirect URI is registered by rule, a secret is stored hashed and shown once, an authorization is
//! revoked for a stated reason, a person's change of credentials or role ends the authorizations it must.

use crate::jx::{self, Get};
use crate::model::{Level, OauthRef, Token};
use crate::system::{Note, System, TOKENS_KS};
use journal::audit::{self, Action, Outcome};
use store::ks;
use store::{Direction, Reader};
use text::json::{self, Json};

const KS: u32 = ks::ACTION_CONFIRMATIONS;
const CLIENTS: &str = "oauth/c/";
const AUTHZ: &str = "oauth/a/";
const NOTICES: &str = "oauth/n/";
/// The prefix of every record the OAuth part keeps (the approvals' scan skips them).
pub const PREFIX: &str = "oauth/";

/// The prefixes the other parts of OAuth (codes, refresh tokens, device codes) keep their records under.
pub const CODES: &str = "oauth/k/";
pub const REFRESH: &str = "oauth/r/";
pub const DEVICES: &str = "oauth/d/";
pub const USER_CODES: &str = "oauth/u/";
pub const WRONG_CODES: &str = "oauth/w/";

/// The words of a person's wrong-code lock-out and of why an authorization ended (the registry of reasons).
pub const REVOKED_WHY: [&str; 8] = ["reuse", "password_reset", "factor_reset", "person_removed", "role_lost", "admin", "person", "client_removed"];

/// Schemes a private-use redirect may never have.
const REFUSED_SCHEMES: [&str; 10] = ["http", "https", "javascript", "data", "file", "vbscript", "blob", "about", "ws", "wss"];

/// A registered client.
#[derive(Debug, Clone)]
pub struct Client {
    pub id: String,
    pub name: String,
    /// `secret` clients authenticate; `none` ones are public.
    pub has_secret: bool,
    pub secret_hash: Option<String>,
    /// The generation of the token key each stored secret hash was made under (1 when the row says none).
    pub secret_gen: u32,
    pub old_secret_gen: u32,
    /// A secret that is being retired but still works until the time (ms).
    pub old_secret: Option<(String, u64)>,
    pub flows: Vec<String>,
    pub redirects: Vec<String>,
    pub allow_localhost: bool,
    pub dbs: Vec<String>,
    pub audiences: Vec<String>,
    pub scopes: Vec<String>,
    pub device_scopes: Vec<String>,
    pub people: Vec<String>,
    pub disabled: bool,
    pub created_at: u64,
    pub created_by: String,
    pub last_used_at: u64,
}

/// What `client add` takes.
#[derive(Debug, Clone, Default)]
pub struct ClientSpec {
    pub name: String,
    pub secret: bool,
    pub flows: Vec<String>,
    pub redirects: Vec<String>,
    pub allow_localhost: bool,
    pub dbs: Vec<String>,
    pub audiences: Vec<String>,
    pub scopes: Vec<String>,
    pub device_scopes: Vec<String>,
    pub people: Vec<String>,
}

/// What `client update` changes: each `Some` replaces that property.
#[derive(Debug, Clone, Default)]
pub struct ClientPatch {
    pub flows: Option<Vec<String>>,
    pub redirects: Option<Vec<String>>,
    pub allow_localhost: Option<bool>,
    pub dbs: Option<Vec<String>>,
    pub audiences: Option<Vec<String>>,
    pub scopes: Option<Vec<String>>,
    pub device_scopes: Option<Vec<String>>,
    pub people: Option<Vec<String>>,
}

impl Client {
    fn from_json(j: &Json) -> Option<Client> {
        let list = |k: &str| -> Vec<String> { j.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
        Some(Client {
            id: j.str("id")?.to_string(),
            name: j.str("name")?.to_string(),
            has_secret: j.boolean("has_secret").unwrap_or(false),
            secret_hash: j.str("secret_hash").map(str::to_string),
            secret_gen: j.num("secret_gen").map_or(1, |g| (g as u32).max(1)),
            old_secret_gen: j.num("old_secret_gen").map_or(1, |g| (g as u32).max(1)),
            old_secret: match (j.str("old_secret_hash"), j.num("old_secret_until")) {
                (Some(h), Some(u)) => Some((h.to_string(), u)),
                _ => None,
            },
            flows: list("flows"),
            redirects: list("redirects"),
            allow_localhost: j.boolean("allow_localhost").unwrap_or(false),
            dbs: list("dbs"),
            audiences: list("audiences"),
            scopes: list("scopes"),
            device_scopes: list("device_scopes"),
            people: list("people"),
            disabled: j.boolean("disabled").unwrap_or(false),
            created_at: j.num("created_at").unwrap_or(0),
            created_by: j.str("created_by").unwrap_or("").to_string(),
            last_used_at: j.num("last_used_at").unwrap_or(0),
        })
    }

    fn to_json(&self) -> Json {
        let l = |v: &Vec<String>| jx::arr_s(v.iter().map(|s| s.as_str()));
        let mut m = vec![
            ("id", jx::s(&self.id)),
            ("name", jx::s(&self.name)),
            ("has_secret", jx::b(self.has_secret)),
            ("flows", l(&self.flows)),
            ("redirects", l(&self.redirects)),
            ("allow_localhost", jx::b(self.allow_localhost)),
            ("dbs", l(&self.dbs)),
            ("audiences", l(&self.audiences)),
            ("scopes", l(&self.scopes)),
            ("device_scopes", l(&self.device_scopes)),
            ("people", l(&self.people)),
            ("disabled", jx::b(self.disabled)),
            ("created_at", jx::n(self.created_at)),
            ("created_by", jx::s(&self.created_by)),
            ("last_used_at", jx::n(self.last_used_at)),
        ];
        if let Some(h) = &self.secret_hash {
            m.push(("secret_hash", jx::s(h)));
            if self.secret_gen >= 2 {
                m.push(("secret_gen", jx::n(self.secret_gen as u64)));
            }
        }
        if let Some((h, u)) = &self.old_secret {
            m.push(("old_secret_hash", jx::s(h)));
            m.push(("old_secret_until", jx::n(*u)));
            if self.old_secret_gen >= 2 {
                m.push(("old_secret_gen", jx::n(self.old_secret_gen as u64)));
            }
        }
        jx::obj(m)
    }

    /// What the API and the command line show: never a secret or its hash.
    pub fn public_json(&self) -> Json {
        let l = |v: &Vec<String>| jx::arr_s(v.iter().map(|s| s.as_str()));
        jx::obj(vec![
            ("client_id", jx::s(&self.id)),
            ("name", jx::s(&self.name)),
            ("authentication", jx::s(if self.has_secret { "secret" } else { "none" })),
            ("flows", l(&self.flows)),
            ("redirect_uris", l(&self.redirects)),
            ("allow_localhost", jx::b(self.allow_localhost)),
            ("databases", l(&self.dbs)),
            ("audiences", l(&self.audiences)),
            ("scopes", l(&self.scopes)),
            ("device_scopes", l(&self.device_scopes)),
            ("people", l(&self.people)),
            ("disabled", jx::b(self.disabled)),
            ("created_at", jx::s(&http::timefmt::iso8601(self.created_at))),
            ("created_by", jx::s(&self.created_by)),
            ("last_used_at", if self.last_used_at == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(self.last_used_at)) }),
        ])
    }

    pub fn allows_flow(&self, f: &str) -> bool {
        self.flows.iter().any(|x| x == f)
    }
}

/// One authorization: what a person agreed to give an app.
#[derive(Debug, Clone)]
pub struct Authorization {
    pub id: String,
    pub client: String,
    pub user: String,
    pub audience: String,
    pub db: String,
    pub scopes: Vec<String>,
    pub created_at: u64,
    pub expires_at: u64,
    pub last_used_at: u64,
    /// When the app last refreshed (or was issued its first tokens): the idle lifetime counts from it.
    pub refreshed_at: u64,
    /// `code` or `device`.
    pub via: String,
    pub revoked_at: u64,
    pub revoked_why: String,
    /// The id of the one live access token, and of the one before it (which lives on for the grace).
    pub access: String,
}

impl Authorization {
    fn from_json(j: &Json) -> Option<Authorization> {
        let list = |k: &str| -> Vec<String> { j.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
        Some(Authorization {
            id: j.str("id")?.to_string(),
            client: j.str("client")?.to_string(),
            user: j.str("user")?.to_string(),
            audience: j.str("audience")?.to_string(),
            db: j.str("db")?.to_string(),
            scopes: list("scopes"),
            created_at: j.num("created_at")?,
            expires_at: j.num("expires_at")?,
            last_used_at: j.num("last_used_at").unwrap_or(0),
            refreshed_at: j.num("refreshed_at").unwrap_or(0),
            via: j.str("via").unwrap_or("code").to_string(),
            revoked_at: j.num("revoked_at").unwrap_or(0),
            revoked_why: j.str("revoked_why").unwrap_or("").to_string(),
            access: j.str("access").unwrap_or("").to_string(),
        })
    }

    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("id", jx::s(&self.id)),
            ("client", jx::s(&self.client)),
            ("user", jx::s(&self.user)),
            ("audience", jx::s(&self.audience)),
            ("db", jx::s(&self.db)),
            ("scopes", jx::arr_s(self.scopes.iter().map(|s| s.as_str()))),
            ("created_at", jx::n(self.created_at)),
            ("expires_at", jx::n(self.expires_at)),
            ("last_used_at", jx::n(self.last_used_at)),
            ("refreshed_at", jx::n(self.refreshed_at)),
            ("via", jx::s(&self.via)),
            ("revoked_at", jx::n(self.revoked_at)),
            ("revoked_why", jx::s(&self.revoked_why)),
            ("access", jx::s(&self.access)),
        ])
    }

    pub fn revoked(&self) -> bool {
        self.revoked_at != 0
    }

    /// The API's row: `client_name` is the client's display name, when known.
    pub fn public_json(&self, client_name: &str) -> Json {
        jx::obj(vec![
            ("id", jx::s(&self.id)),
            ("client_id", jx::s(&self.client)),
            ("client_name", jx::s(client_name)),
            ("user", jx::s(&self.user)),
            ("audience", jx::s(&self.audience)),
            ("db", jx::s(&self.db)),
            ("scopes", jx::arr_s(self.scopes.iter().map(|s| s.as_str()))),
            ("via", jx::s(&self.via)),
            ("created_at", jx::s(&http::timefmt::iso8601(self.created_at))),
            ("expires_at", jx::s(&http::timefmt::iso8601(self.expires_at))),
            ("last_used_at", if self.last_used_at == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(self.last_used_at)) }),
            ("revoked", jx::b(self.revoked())),
            ("revoked_at", if self.revoked_at == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(self.revoked_at)) }),
            ("revoked_why", if self.revoked_why.is_empty() { Json::Null } else { jx::s(&self.revoked_why) }),
        ])
    }
}

// ---- redirect URIs (design 3a) ---------------------------------------------------------------------------

/// Which of the forms of 3a a registered redirect URI is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectKind {
    Https,
    /// `http://127.0.0.1/..` or `http://[::1]/..` (the port is free at request time when none is registered).
    Loopback,
    /// `http://localhost/..`: only where the client was registered with `--allow-localhost`.
    Localhost,
    /// `SCHEME:/PATH` or `SCHEME://AUTHORITY/PATH`.
    PrivateScheme,
}

fn bad_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '"' || c == '<' || c == '>' || c == '`') || !s.is_ascii()
}

/// Reads a redirect URI to register: its form, or why it is refused.  None of the forms has userinfo, a fragment or a wildcard.
pub fn check_redirect(uri: &str, allow_localhost: bool) -> Result<RedirectKind, String> {
    let refuse = |why: &str| Err(format!("The redirect URI {} is refused: {}.", uri, why));
    if uri.is_empty() || uri.len() > 2000 {
        return refuse("it is empty or longer than 2,000 characters");
    }
    if bad_chars(uri) {
        return refuse("it holds a space, a control character, a quote, a backslash or a character outside ASCII (write it percent-encoded)");
    }
    if uri.contains('#') {
        return refuse("it holds a fragment (#)");
    }
    if uri.contains('*') {
        return refuse("it holds a wildcard (*): every redirect URI is registered whole");
    }
    let Some((scheme, rest)) = uri.split_once(':') else { return refuse("it has no scheme") };
    if scheme.is_empty() || !scheme.as_bytes()[0].is_ascii_alphabetic() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        return refuse("its scheme is not letters, digits, + - and .");
    }
    let lower = scheme.to_ascii_lowercase();
    let authority_of = |after: &str| -> Option<(String, String)> {
        let after = after.strip_prefix("//")?;
        let end = after.find(['/', '?']).unwrap_or(after.len());
        Some((after[..end].to_string(), after[end..].to_string()))
    };
    match lower.as_str() {
        "https" => {
            let Some((auth, path)) = authority_of(rest) else { return refuse("write it as https://HOST/PATH") };
            if auth.contains('@') {
                return refuse("it has user information (user@host)");
            }
            if !path.starts_with('/') {
                return refuse("it needs a path after the host (https://HOST/PATH)");
            }
            if scheme != "https" || auth != auth.to_ascii_lowercase() {
                return refuse("write the scheme and the host in lower case");
            }
            if auth.is_empty() || auth.starts_with(':') || auth.contains('[') && !auth.starts_with('[') {
                return refuse("it needs a host");
            }
            Ok(RedirectKind::Https)
        }
        "http" => {
            let Some((auth, path)) = authority_of(rest) else { return refuse("write it as http://127.0.0.1/PATH") };
            if auth.contains('@') {
                return refuse("it has user information (user@host)");
            }
            if !path.starts_with('/') {
                return refuse("it needs a path after the host");
            }
            if scheme != "http" {
                return refuse("write the scheme in lower case");
            }
            let host = loopback_host(&auth);
            match host {
                Some("127.0.0.1") | Some("[::1]") => Ok(RedirectKind::Loopback),
                Some("localhost") if allow_localhost => Ok(RedirectKind::Localhost),
                Some("localhost") => refuse("localhost is a name, not an address, and can be re-pointed; use 127.0.0.1 or [::1], or register this client with --allow-localhost"),
                _ => refuse("plain http is only for 127.0.0.1 or [::1] (a program on this computer); use https for anything else"),
            }
        }
        s if REFUSED_SCHEMES.contains(&s) => refuse("that scheme is never a redirect"),
        _ => {
            // SCHEME:/PATH or SCHEME://AUTHORITY/PATH
            if !rest.starts_with('/') {
                return refuse("a private-use redirect is SCHEME:/PATH or SCHEME://AUTHORITY/PATH");
            }
            if let Some(after) = rest.strip_prefix("//") {
                let end = after.find('/').unwrap_or(after.len());
                if after[..end].contains('@') {
                    return refuse("it has user information (user@host)");
                }
            }
            Ok(RedirectKind::PrivateScheme)
        }
    }
}

/// The literal loopback host of an authority (`127.0.0.1`, `[::1]` or `localhost`, with or without `:PORT`), else None.
fn loopback_host(auth: &str) -> Option<&str> {
    for h in ["127.0.0.1", "[::1]", "localhost"] {
        if auth == h {
            return Some(h);
        }
        if let Some(port) = auth.strip_prefix(h).and_then(|r| r.strip_prefix(':')) {
            if (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n)) {
                return Some(h);
            }
        }
    }
    None
}

/// Whether `presented` is one of the `registered` redirect URIs (3a): byte for byte equal; or, for a registration with a literal
/// loopback host and no port, the same literal host followed by `:` and one to five decimal digits (1-65535) and then exactly the
/// rest of the registered URI from its `/`.  No normalisation, no prefix match, no case folding.
pub fn redirect_matches(registered: &[String], presented: &str, allow_localhost: bool) -> bool {
    registered.iter().any(|r| {
        if r == presented {
            return true;
        }
        for host in ["http://127.0.0.1", "http://[::1]", "http://localhost"] {
            if host == "http://localhost" && !allow_localhost {
                continue;
            }
            let Some(rest_reg) = r.strip_prefix(host) else { continue };
            // a registration with a port of its own is pinned to it (byte for byte only)
            if !rest_reg.starts_with('/') {
                continue;
            }
            let Some(after) = presented.strip_prefix(host).and_then(|p| p.strip_prefix(':')) else { continue };
            let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if !(1..=5).contains(&digits) {
                continue;
            }
            let (port, tail) = after.split_at(digits);
            if port.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n)) && tail == rest_reg {
                return true;
            }
        }
        false
    })
}

// ---- the stored records ----------------------------------------------------------------------------------

impl System {
    /// One OAuth record by its key under `oauth/`.
    pub fn oauth_get(&self, key: &str) -> Result<Option<Json>, String> {
        match self.db.store().get(KS, key.as_bytes()).map_err(|e| e.to_string())? {
            None => Ok(None),
            Some(v) => Ok(json::parse(&String::from_utf8_lossy(&v)).ok()),
        }
    }

    /// The record as it is stored: a record whose KEY is a hash under the token key (a code, a refresh token, a device code) names the
    /// generation of that key in `key_gen` once the key in use is of generation 2 or more (absent = 1), so the older token key can be
    /// dropped when no record names it.
    fn oauth_stamped(&self, key: &str, j: &Json) -> String {
        let hashed = [CODES, REFRESH, DEVICES].iter().any(|p| key.starts_with(p));
        match j {
            Json::Obj(m) if hashed && self.token_gen >= 2 && !m.iter().any(|(k, _)| k == "key_gen") => {
                let mut m = m.clone();
                m.push(("key_gen".to_string(), jx::n(self.token_gen as u64)));
                Json::Obj(m).to_text()
            }
            _ => j.to_text(),
        }
    }

    /// Writes one OAuth record (a JSON object).
    pub fn oauth_put(&self, key: &str, j: &Json) -> Result<(), String> {
        debug_assert!(key.starts_with(PREFIX));
        let mut b = store::Batch::new();
        b.put(KS, key.as_bytes(), self.oauth_stamped(key, j).as_bytes());
        self.db.commit(b, &[]).map_err(|e| e.to_string())
    }

    /// The key of the record `value` (a code, a refresh token, a device code) is stored under, below `prefix`: the hash under the token
    /// key in use; a record made under an older token key (kept after an after-theft rotation) is found there and moved to the key in
    /// use, so the older key can go.  When no record exists, the key in use.
    pub fn oauth_key_for(&self, prefix: &str, value: &str) -> String {
        let current = format!("{}{}", prefix, self.oauth_hash(value));
        if self.oauth_get(&current).ok().flatten().is_some() {
            return current;
        }
        let kept: Vec<u32> = self.token_kept.read().unwrap_or_else(|e| e.into_inner()).iter().map(|(g, _)| *g).collect();
        for g in kept.into_iter().rev() {
            let Some(h) = self.token_hash_of_gen(g, value) else { continue };
            let old = format!("{}{}", prefix, h);
            if let Ok(Some(mut j)) = self.oauth_get(&old) {
                if let Json::Obj(m) = &mut j {
                    m.retain(|(k, _)| k != "key_gen");
                }
                if self.oauth_commit(&[(current.clone(), j)], &[old]).is_ok() {
                    return current;
                }
            }
        }
        current
    }

    /// Writes and deletes several OAuth records in one commit.
    pub fn oauth_commit(&self, puts: &[(String, Json)], deletes: &[String]) -> Result<(), String> {
        let mut b = store::Batch::new();
        for (k, j) in puts {
            debug_assert!(k.starts_with(PREFIX));
            b.put(KS, k.as_bytes(), self.oauth_stamped(k, j).as_bytes());
        }
        for k in deletes {
            b.delete(KS, k.as_bytes());
        }
        if b.is_empty() {
            return Ok(());
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())
    }

    pub fn oauth_delete(&self, key: &str) -> Result<(), String> {
        self.oauth_commit(&[], &[key.to_string()])
    }

    /// Every record whose key starts with `prefix` (which starts with `oauth/`), as (key, record).
    pub fn oauth_scan(&self, prefix: &str) -> Result<Vec<(String, Json)>, String> {
        let from = prefix.as_bytes().to_vec();
        let to = store::prefix_end(&from);
        let rows = self.db.store().range(KS, Some(&from), to.as_deref(), Direction::Forward, None).map_err(|e| e.to_string())?;
        Ok(rows.into_iter().filter_map(|(k, v)| Some((String::from_utf8(k).ok()?, json::parse(&String::from_utf8_lossy(&v)).ok()?))).collect())
    }

    /// Holds the lock that serialises every read-and-write of the OAuth records.
    pub fn oauth_guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.oauth_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The keyed hash of a secret value (a code, a refresh token, a client secret), as hex: what is stored in its place.
    pub fn oauth_hash(&self, value: &str) -> String {
        self.token_hash(value)
    }

    // ---- clients -----------------------------------------------------------------------------------------

    pub fn oauth_clients(&self) -> Result<Vec<Client>, String> {
        let mut v: Vec<Client> = self.oauth_scan(CLIENTS)?.iter().filter_map(|(_, j)| Client::from_json(j)).collect();
        v.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.name.cmp(&b.name)));
        Ok(v)
    }

    /// A client by its `client_id` (the exact text, `wmvc_...`; an id issued before the rename starts `tfmdc_` and is still found).
    pub fn oauth_client_by_id(&self, id: &str) -> Result<Option<Client>, String> {
        if !(id.starts_with("wmvc_") || id.starts_with("tfmdc_")) || id.len() > 64 {
            return Ok(None);
        }
        Ok(self.oauth_get(&format!("{}{}", CLIENTS, id))?.and_then(|j| Client::from_json(&j)))
    }

    /// A client by its name (as `wmv oauth client show NAME` says it) or, failing that, by its id.
    pub fn oauth_client(&self, name_or_id: &str) -> Result<Option<Client>, String> {
        if let Some(c) = self.oauth_client_by_id(name_or_id)? {
            return Ok(Some(c));
        }
        Ok(self.oauth_clients()?.into_iter().find(|c| c.name == name_or_id))
    }

    fn put_client(&self, c: &Client) -> Result<(), String> {
        self.oauth_put(&format!("{}{}", CLIENTS, c.id), &c.to_json())
    }

    /// `wmv key rotate --after-theft --revoke-tokens` (s15 item 7): every refresh token, code, device code and user code ends (is deleted)
    /// and every client's secret ends (an app sets a new one: `wmv oauth client rotate-secret`).  Returns `(refresh tokens, codes and
    /// device codes, client secrets)` ended.  Access tokens are token rows: the caller revokes those.
    pub fn oauth_end_secret_values(&self) -> Result<(usize, usize, usize), String> {
        let _g = self.oauth_guard();
        let (mut refresh, mut codes, mut secrets) = (0, 0, 0);
        let mut deletes: Vec<String> = Vec::new();
        for (prefix, is_refresh) in [(CODES, false), (REFRESH, true), (DEVICES, false), (USER_CODES, false)] {
            for (k, _) in self.oauth_scan(prefix)? {
                deletes.push(k);
                if is_refresh {
                    refresh += 1;
                } else {
                    codes += 1;
                }
            }
        }
        let mut puts: Vec<(String, Json)> = Vec::new();
        for mut c in self.oauth_clients()? {
            if c.secret_hash.is_some() || c.old_secret.is_some() {
                c.secret_hash = None;
                c.old_secret = None;
                c.secret_gen = 1;
                c.old_secret_gen = 1;
                puts.push((format!("{}{}", CLIENTS, c.id), c.to_json()));
                secrets += 1;
            }
        }
        self.oauth_commit(&puts, &deletes)?;
        Ok((refresh, codes, secrets))
    }

    /// The token-key generations the OAuth records name: a code, refresh token or device code that has not ended (`key_gen`, 1 when absent),
    /// and the secret hash of every client (its `secret_gen`, and the retiring one's while it still works).
    pub(crate) fn oauth_named_token_gens(&self) -> Result<std::collections::BTreeSet<u32>, String> {
        let now = audit::now_ms();
        let mut gens = std::collections::BTreeSet::new();
        for prefix in [CODES, REFRESH, DEVICES] {
            for (_, j) in self.oauth_scan(prefix)? {
                if j.num("exp").is_none_or(|e| e > now) {
                    gens.insert(j.num("key_gen").map_or(1, |g| (g as u32).max(1)));
                }
            }
        }
        for c in self.oauth_clients()? {
            if c.secret_hash.is_some() {
                gens.insert(c.secret_gen);
            }
            if c.old_secret.as_ref().is_some_and(|(_, until)| *until > now) {
                gens.insert(c.old_secret_gen);
            }
        }
        Ok(gens)
    }

    fn check_client_name(name: &str) -> Result<(), String> {
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(|c| c.is_control()) || name != name.trim() || name.starts_with('-') {
            return Err("A client's name is 1 to 64 characters with no control character, no space at either end and no leading '-'. Choose another.".to_string());
        }
        Ok(())
    }

    fn check_list(&self, what: &str, items: &[String], allowed: &[&str]) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = Vec::new();
        for i in items {
            if !allowed.contains(&i.as_str()) {
                return Err(format!("{} \"{}\" is not one of: {}.", what, i, allowed.join(", ")));
            }
            if !out.contains(i) {
                out.push(i.clone());
            }
        }
        Ok(out)
    }

    /// Checks and normalises the properties a client is given; the result is what is stored.
    #[allow(clippy::too_many_arguments)]
    fn check_client_properties(&self, flows: &[String], redirects: &[String], allow_localhost: bool, dbs: &[String], audiences: &[String], scopes: &[String], device_scopes: &[String], people: &[String]) -> Result<(Vec<String>, Vec<String>, Vec<String>, Vec<String>, Vec<String>, Vec<String>, Vec<String>), String> {
        let flows = self.check_list("A flow", flows, &["code", "device"])?;
        if flows.is_empty() {
            return Err("A client needs a flow: --flows code, device, or code,device.".to_string());
        }
        let mut reds: Vec<String> = Vec::new();
        for r in redirects {
            check_redirect(r, allow_localhost)?;
            if !reds.contains(r) {
                reds.push(r.clone());
            }
        }
        if flows.iter().any(|f| f == "code") && reds.is_empty() {
            return Err("A client with the code flow needs at least one --redirect URI (https://HOST/PATH, http://127.0.0.1/PATH, http://[::1]/PATH or a private scheme such as vscode://publisher.app/cb).".to_string());
        }
        if !flows.iter().any(|f| f == "code") && !reds.is_empty() {
            return Err("A client with only the device flow has no redirect URI. Leave --redirect out, or allow the code flow too.".to_string());
        }
        if dbs.is_empty() {
            return Err("A client names the databases it may ask for: --db NAME[,NAME].".to_string());
        }
        let existing = self.database_names();
        let mut dbl: Vec<String> = Vec::new();
        for d in dbs {
            if !existing.contains(d) {
                return Err(format!("There is no database {}. Name an existing one.", d));
            }
            if !dbl.contains(d) {
                dbl.push(d.clone());
            }
        }
        let audiences = self.check_list("An audience", audiences, &["api", "mcp"])?;
        if audiences.is_empty() {
            return Err("A client names its audiences: --audience api, mcp, or api,mcp.".to_string());
        }
        let scopes = crate::model::normalise_scopes(scopes)?;
        let device_scopes = crate::model::normalise_scopes(device_scopes)?;
        if device_scopes.iter().any(|s| s == "deploy") {
            return Err("A device sign-in is never given the deploy scope: a person types a code on another screen, and deploying changes what everyone runs. Leave deploy out of --device-scopes.".to_string());
        }
        if let Some(s) = device_scopes.iter().find(|s| !scopes.contains(s)) {
            return Err(format!("The device scope {} is above the client's own scopes. Raise --scopes first, or lower --device-scopes.", s));
        }
        let mut ppl: Vec<String> = Vec::new();
        for p in people {
            match self.user(p)? {
                Some(u) if u.state != crate::model::State::Removed => {}
                _ => return Err(format!("There is no user {}. Name an existing person in --people.", p)),
            }
            if !ppl.contains(p) {
                ppl.push(p.clone());
            }
        }
        Ok((flows, reds, dbl, audiences, scopes, device_scopes, ppl))
    }

    /// Registers a client.  Returns it and, for a client with a secret, the secret (shown once, never kept).
    pub fn oauth_client_add(&self, spec: &ClientSpec, actor: &str, client_addr: &str) -> Result<(Client, Option<String>), String> {
        System::check_client_name(&spec.name)?;
        let _g = self.oauth_guard();
        let device_scopes = if spec.device_scopes.is_empty() { vec!["read".to_string()] } else { spec.device_scopes.clone() };
        let scopes = if spec.scopes.is_empty() { vec!["read".to_string()] } else { spec.scopes.clone() };
        let (flows, redirects, dbs, audiences, scopes, device_scopes, people) = self.check_client_properties(&spec.flows, &spec.redirects, spec.allow_localhost, &spec.dbs, &spec.audiences, &scopes, &device_scopes, &spec.people)?;
        if spec.allow_localhost && !redirects.iter().any(|r| r.starts_with("http://localhost")) {
            return Err("--allow-localhost is for a redirect URI at http://localhost/...: register one, or leave the flag out.".to_string());
        }
        // the state comes last: input is checked before what already exists
        if self.oauth_clients()?.iter().any(|c| c.name.eq_ignore_ascii_case(&spec.name)) {
            return Err(format!("There is a client called {} already. Choose another name.", spec.name));
        }
        let id = format!("wmvc_{}", crate::totp::b64_encode(&crypto::random_bytes(16)));
        let secret = spec.secret.then(|| format!("wmvs_{}", crate::totp::b64_encode(&crypto::random_bytes(32))));
        let c = Client {
            id: id.clone(),
            name: spec.name.clone(),
            has_secret: spec.secret,
            secret_hash: secret.as_deref().map(|s| self.oauth_hash(s)),
            secret_gen: self.token_gen,
            old_secret_gen: 1,
            old_secret: None,
            flows,
            redirects,
            allow_localhost: spec.allow_localhost,
            dbs,
            audiences,
            scopes,
            device_scopes,
            people,
            disabled: false,
            created_at: audit::now_ms(),
            created_by: actor.to_string(),
            last_used_at: 0,
        };
        self.put_client(&c)?;
        let note = Note::new("oauth.client_added", format!("OAuth client {} added ({}; flows {})", c.name, if c.has_secret { "with a secret" } else { "public" }, c.flows.join(","))).s("oauth", "client_added").s("client", &c.id).s("name", &c.name).s("flows", &c.flows.join(","));
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &c.id, &note)?;
        Ok((c, secret))
    }

    /// Changes properties of a client.  A lowered ceiling, a dropped database, audience or redirect narrows live authorizations at their
    /// next request (the intersection of the token); a raised one never widens an existing authorization.
    pub fn oauth_client_update(&self, name: &str, p: &ClientPatch, actor: &str, client_addr: &str) -> Result<Client, String> {
        let _g = self.oauth_guard();
        let mut c = self.oauth_client(name)?.ok_or_else(|| format!("There is no client {}. `wmv oauth client list` shows them.", name))?;
        let allow_localhost = p.allow_localhost.unwrap_or(c.allow_localhost);
        let flows = p.flows.clone().unwrap_or_else(|| c.flows.clone());
        let redirects = p.redirects.clone().unwrap_or_else(|| c.redirects.clone());
        let dbs = p.dbs.clone().unwrap_or_else(|| c.dbs.clone());
        let audiences = p.audiences.clone().unwrap_or_else(|| c.audiences.clone());
        let scopes = p.scopes.clone().unwrap_or_else(|| c.scopes.clone());
        let device_scopes = p.device_scopes.clone().unwrap_or_else(|| c.device_scopes.clone());
        let people = p.people.clone().unwrap_or_else(|| c.people.clone());
        let (flows, redirects, dbs, audiences, scopes, device_scopes, people) = self.check_client_properties(&flows, &redirects, allow_localhost, &dbs, &audiences, &scopes, &device_scopes, &people)?;
        if allow_localhost && !redirects.iter().any(|r| r.starts_with("http://localhost")) {
            return Err("--allow-localhost is for a redirect URI at http://localhost/...: register one, or leave the flag out.".to_string());
        }
        c.flows = flows;
        c.redirects = redirects;
        c.allow_localhost = allow_localhost;
        c.dbs = dbs;
        c.audiences = audiences;
        c.scopes = scopes;
        c.device_scopes = device_scopes;
        c.people = people;
        self.put_client(&c)?;
        let note = Note::new("oauth.client_updated", format!("OAuth client {} updated", c.name)).s("oauth", "client_updated").s("client", &c.id).s("name", &c.name);
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &c.id, &note)?;
        Ok(c)
    }

    pub fn oauth_client_set_disabled(&self, name: &str, disabled: bool, actor: &str, client_addr: &str) -> Result<Client, String> {
        let _g = self.oauth_guard();
        let mut c = self.oauth_client(name)?.ok_or_else(|| format!("There is no client {}. `wmv oauth client list` shows them.", name))?;
        if c.disabled == disabled {
            return Ok(c);
        }
        c.disabled = disabled;
        self.put_client(&c)?;
        let ev = if disabled { "client_disabled" } else { "client_enabled" };
        let note = Note::new(&format!("oauth.{}", ev), format!("OAuth client {} {}", c.name, if disabled { "disabled: its tokens stop at once" } else { "enabled" })).s("oauth", ev).s("client", &c.id).s("name", &c.name);
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &c.id, &note)?;
        Ok(c)
    }

    /// A new secret for a client that has one.  The old secret ends at once, or after `overlap_hours` (at most 72) when that is given.
    pub fn oauth_client_rotate_secret(&self, name: &str, overlap_hours: u64, actor: &str, client_addr: &str) -> Result<(Client, String), String> {
        if overlap_hours > 72 {
            return Err("--overlap is at most 72 hours: a retiring secret is a second secret that works.".to_string());
        }
        let _g = self.oauth_guard();
        let mut c = self.oauth_client(name)?.ok_or_else(|| format!("There is no client {}. `wmv oauth client list` shows them.", name))?;
        if !c.has_secret {
            return Err(format!("{} is a public client: it has no secret to rotate.", c.name));
        }
        let secret = format!("wmvs_{}", crate::totp::b64_encode(&crypto::random_bytes(32)));
        let now = audit::now_ms();
        c.old_secret = match (overlap_hours, c.secret_hash.take()) {
            (0, _) | (_, None) => None,
            (h, Some(old)) => Some((old, now + h * 3_600_000)),
        };
        c.old_secret_gen = c.secret_gen;
        c.secret_hash = Some(self.oauth_hash(&secret));
        c.secret_gen = self.token_gen;
        self.put_client(&c)?;
        let note = Note::new("oauth.client_rekeyed", format!("OAuth client {} given a new secret{}", c.name, if overlap_hours > 0 { format!("; the old one works {} more hours", overlap_hours) } else { "; the old one ended at once".to_string() })).s("oauth", "client_rekeyed").s("client", &c.id).s("name", &c.name).n("overlap_hours", overlap_hours);
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &c.id, &note)?;
        Ok((c, secret))
    }

    /// True when `presented` is the client's secret (or its retiring one, within its time).  Constant time.
    pub fn oauth_client_secret_ok(&self, c: &Client, presented: &str) -> bool {
        // each stored hash is checked under the key its own generation names (the older token key is kept after an after-theft rotation)
        let now = audit::now_ms();
        let hash_of = |gen: u32| self.token_hash_of_gen(gen, presented).unwrap_or_default();
        let (h, h_old) = (hash_of(c.secret_gen), hash_of(c.old_secret_gen));
        let current = c.secret_hash.as_deref().is_some_and(|s| !h.is_empty() && crypto::ct_eq(s.as_bytes(), h.as_bytes()));
        let old = c.old_secret.as_ref().is_some_and(|(s, until)| *until > now && !h_old.is_empty() && crypto::ct_eq(s.as_bytes(), h_old.as_bytes()));
        // a hit under an older key is hashed again under the key in use, so the older key can go (best effort; the caller holds no OAuth lock)
        if current && c.secret_gen != self.token_gen {
            let _g = self.oauth_guard();
            if let Ok(Some(mut cur)) = self.oauth_client_by_id(&c.id) {
                if cur.secret_hash == c.secret_hash && cur.secret_gen == c.secret_gen {
                    cur.secret_hash = Some(self.oauth_hash(presented));
                    cur.secret_gen = self.token_gen;
                    let _ = self.put_client(&cur);
                }
            }
        }
        current | old
    }

    /// Notes that a client was used (at most once an hour, so the health page can list the unused).
    pub fn oauth_client_used(&self, c: &Client) {
        let now = audit::now_ms();
        if now.saturating_sub(c.last_used_at) > 3_600_000 {
            let mut c2 = c.clone();
            c2.last_used_at = now;
            let _g = self.oauth_guard();
            // read again under the lock: another change (a disable, an update) must not be undone by this note
            if let Ok(Some(mut cur)) = self.oauth_client_by_id(&c.id) {
                cur.last_used_at = now;
                let _ = self.put_client(&cur);
            }
        }
    }

    /// Removes a client: every authorization, token, code and refresh token of it is deleted.
    pub fn oauth_client_remove(&self, name: &str, actor: &str, client_addr: &str) -> Result<usize, String> {
        let _g = self.oauth_guard();
        let c = self.oauth_client(name)?.ok_or_else(|| format!("There is no client {}. `wmv oauth client list` shows them.", name))?;
        let mut deletes: Vec<String> = vec![format!("{}{}", CLIENTS, c.id)];
        let mut n = 0;
        let mut token_ids: Vec<String> = Vec::new();
        for (k, j) in self.oauth_scan(AUTHZ)? {
            if let Some(a) = Authorization::from_json(&j) {
                if a.client == c.id {
                    deletes.push(k);
                    n += 1;
                    token_ids.extend(self.tokens_of_authz(&a.id)?);
                }
            }
        }
        let authz_ids: Vec<String> = deletes.iter().filter_map(|k| k.strip_prefix(AUTHZ).map(str::to_string)).collect();
        for prefix in [CODES, REFRESH, DEVICES] {
            for (k, j) in self.oauth_scan(prefix)? {
                if j.str("client") == Some(c.id.as_str()) || j.str("authorization").is_some_and(|a| authz_ids.iter().any(|x| x == a)) {
                    deletes.push(k);
                }
            }
        }
        for (k, j) in self.oauth_scan(USER_CODES)? {
            if j.str("client") == Some(c.id.as_str()) {
                deletes.push(k);
            }
        }
        let mut b = store::Batch::new();
        for k in &deletes {
            b.delete(KS, k.as_bytes());
        }
        for t in &token_ids {
            b.delete(TOKENS_KS, t.as_bytes());
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())?;
        let note = Note::new("oauth.client_removed", format!("OAuth client {} removed; {} authorizations deleted", c.name, n)).s("oauth", "client_removed").s("client", &c.id).s("name", &c.name).n("authorizations", n as u64);
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &c.id, &note)?;
        Ok(n)
    }

    // ---- authorizations ----------------------------------------------------------------------------------

    pub fn oauth_authorization(&self, id: &str) -> Result<Option<Authorization>, String> {
        if id.len() > 40 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Ok(None);
        }
        Ok(self.oauth_get(&format!("{}{}", AUTHZ, id))?.and_then(|j| Authorization::from_json(&j)))
    }

    pub fn oauth_authorizations(&self) -> Result<Vec<Authorization>, String> {
        let mut v: Vec<Authorization> = self.oauth_scan(AUTHZ)?.iter().filter_map(|(_, j)| Authorization::from_json(j)).collect();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        Ok(v)
    }

    fn put_authorization(&self, a: &Authorization) -> Result<(), String> {
        self.oauth_put(&format!("{}{}", AUTHZ, a.id), &a.to_json())
    }

    /// Makes an authorization (its tokens come from `oauth_issue_access` and the caller's refresh token row).  `lifetime_ms` is how
    /// long it lasts from now at most.
    #[allow(clippy::too_many_arguments)]
    pub fn oauth_authorization_create(&self, client: &Client, user: &str, audience: &str, db: &str, scopes: &[String], via: &str, lifetime_ms: u64) -> Result<Authorization, String> {
        let now = audit::now_ms();
        let a = Authorization {
            id: crypto::to_hex(&crypto::random_bytes(8)),
            client: client.id.clone(),
            user: user.to_string(),
            audience: audience.to_string(),
            db: db.to_string(),
            scopes: scopes.to_vec(),
            created_at: now,
            expires_at: now + lifetime_ms,
            last_used_at: now,
            refreshed_at: now,
            via: via.to_string(),
            revoked_at: 0,
            revoked_why: String::new(),
            access: String::new(),
        };
        self.put_authorization(&a)?;
        Ok(a)
    }

    /// Records a refresh (the idle clock restarts) or a use (`last_used_at`).
    pub fn oauth_authorization_touch(&self, id: &str, refreshed: bool) -> Result<(), String> {
        let _g = self.oauth_guard();
        if let Some(mut a) = self.oauth_authorization(id)? {
            let now = audit::now_ms();
            if refreshed {
                a.refreshed_at = now;
            }
            if refreshed || now.saturating_sub(a.last_used_at) > 300_000 {
                a.last_used_at = now;
                self.put_authorization(&a)?;
            }
        }
        Ok(())
    }

    /// The ids of the access tokens that belong to an authorization (the live one, a retiring one, and any older that remain).
    fn tokens_of_authz(&self, authz: &str) -> Result<Vec<String>, String> {
        Ok(self.tokens()?.into_iter().filter(|t| t.oauth.as_ref().is_some_and(|o| o.authorization == authz)).map(|t| t.id).collect())
    }

    /// Makes the one live access token of an authorization (`wmva_...`), and ends the one before it: at once (`grace_ms` 0), or
    /// after `grace_ms` (the retiring token keeps working for the grace of a refresh).  `role` is the person's role in the database now.
    pub fn oauth_issue_access(&self, a: &Authorization, c: &Client, role: Level, scopes: &[String], seconds: u64, grace_ms: u64) -> Result<(Token, String), String> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let now = audit::now_ms();
        let mut b = store::Batch::new();
        let mut live = 0usize;
        for t in self.tokens()? {
            if t.user == a.user && !t.revoked && t.expires > now {
                if t.oauth.as_ref().is_some_and(|o| o.authorization == a.id) {
                    // the access token before this one: gone now, or after the grace
                    let mut old = t.clone();
                    // only the one token just before this one keeps its grace; every older one ends at once
                    if grace_ms == 0 || old.id != a.access {
                        old.revoked = true;
                    } else {
                        old.expires = old.expires.min(now + grace_ms);
                    }
                    b.put(TOKENS_KS, old.id.as_bytes(), old.to_json().to_text().as_bytes());
                } else {
                    live += 1;
                }
            }
        }
        if live >= limits::TOKENS_PER_PERSON {
            return Err(format!("{} already holds {} tokens. Revoke one first.", a.user, limits::TOKENS_PER_PERSON));
        }
        let id = crypto::to_hex(&crypto::random_bytes(6));
        let secret = crate::totp::b64_encode(&crypto::random_bytes(32));
        let expires = (now + seconds * 1000).min(a.expires_at);
        let t = Token {
            id: id.clone(),
            name: format!("{} (signed in)", c.name),
            user: a.user.clone(),
            db: a.db.clone(),
            role,
            created: now,
            expires,
            revoked: false,
            hash: self.token_hash(&secret),
            key_gen: self.token_gen,
            scopes: scopes.to_vec(),
            oauth: Some(OauthRef { authorization: a.id.clone(), audience: a.audience.clone(), client: c.id.clone() }),
        };
        b.put(TOKENS_KS, id.as_bytes(), t.to_json().to_text().as_bytes());
        let mut a2 = a.clone();
        a2.access = id.clone();
        b.put(KS, format!("{}{}", AUTHZ, a2.id).as_bytes(), a2.to_json().to_text().as_bytes());
        self.db.commit(b, &[]).map_err(|e| e.to_string())?;
        Ok((t, format!("wmva_{}_{}", id, secret)))
    }

    /// Ends one access token (revocation of an access token ends that token only).
    pub fn oauth_end_access_token(&self, id: &str) -> Result<(), String> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut t) = self.token(id)? {
            if t.oauth.is_some() && !t.revoked {
                t.revoked = true;
                let mut b = store::Batch::new();
                b.put(TOKENS_KS, id.as_bytes(), t.to_json().to_text().as_bytes());
                self.db.commit(b, &[]).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Revokes one authorization for a stated reason (one of `REVOKED_WHY`): every token of it ends, its refresh tokens and codes are
    /// deleted.  `notice` says whether to leave the person the notice of a reuse.  Audited.  Returns false when it was revoked already.
    pub fn oauth_revoke(&self, id: &str, why: &str, actor: &str, client_addr: &str, notice: bool) -> Result<bool, String> {
        debug_assert!(REVOKED_WHY.contains(&why), "unknown reason {}", why);
        let _g = self.oauth_guard();
        let Some(mut a) = self.oauth_authorization(id)? else { return Ok(false) };
        if a.revoked() {
            return Ok(false);
        }
        let client_name = self.oauth_client_by_id(&a.client)?.map(|c| c.name).unwrap_or_default();
        a.revoked_at = audit::now_ms();
        a.revoked_why = why.to_string();
        let mut b = store::Batch::new();
        b.put(KS, format!("{}{}", AUTHZ, a.id).as_bytes(), a.to_json().to_text().as_bytes());
        for tid in self.tokens_of_authz(&a.id)? {
            if let Some(mut t) = self.token(&tid)? {
                if !t.revoked {
                    t.revoked = true;
                    b.put(TOKENS_KS, tid.as_bytes(), t.to_json().to_text().as_bytes());
                }
            }
        }
        for prefix in [CODES, REFRESH] {
            for (k, j) in self.oauth_scan(prefix)? {
                if j.str("authorization") == Some(a.id.as_str()) {
                    b.delete(KS, k.as_bytes());
                }
            }
        }
        if notice {
            let n = jx::obj(vec![
                ("kind", jx::s("oauth.notice/1")),
                ("code", jx::s("oauth.reuse")),
                ("authorization", jx::s(&a.id)),
                ("client", jx::s(&client_name)),
                ("client_id", jx::s(&a.client)),
                ("at", jx::n(a.revoked_at)),
                ("text", jx::s("An app's sign-in was revoked because an old refresh token was used - it may have been copied. Sign the app in again.")),
            ]);
            b.put(KS, format!("{}{}/{}", NOTICES, a.user, a.id).as_bytes(), n.to_text().as_bytes());
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())?;
        let note = Note::new("oauth.revoked", format!("oauth authorization revoked ({}): the sign-in of {} for {} {}", why, a.user, client_name, a.client)).s("oauth", "revoked").s("client", &a.client).s("user", &a.user).s("authorization", &a.id).s("why", why);
        self.audit_note(actor, client_addr, Action::PermissionChange, Outcome::Success, &a.id, &note)?;
        Ok(true)
    }

    /// Revokes every live authorization of a person (a reset password or factor, the person removed).
    pub fn oauth_revoke_of_user(&self, user: &str, why: &str, actor: &str) -> Result<usize, String> {
        let mut n = 0;
        for a in self.oauth_authorizations()?.into_iter().filter(|a| a.user == user && !a.revoked()) {
            if self.oauth_revoke(&a.id, why, actor, "local", false)? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Revokes the live authorizations of a person for one database (their role there was removed).
    pub fn oauth_revoke_of_user_in(&self, user: &str, db: &str, why: &str, actor: &str) -> Result<usize, String> {
        let mut n = 0;
        for a in self.oauth_authorizations()?.into_iter().filter(|a| a.user == user && a.db == db && !a.revoked()) {
            if self.oauth_revoke(&a.id, why, actor, "local", false)? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The notices a person is owed (an app's sign-in revoked after a reuse), newest first.
    pub fn oauth_notices(&self, user: &str) -> Result<Vec<Json>, String> {
        let mut v = self.oauth_scan(&format!("{}{}/", NOTICES, user))?;
        v.sort_by(|a, b| b.1.num("at").cmp(&a.1.num("at")));
        Ok(v.into_iter().map(|(_, j)| j).collect())
    }

    /// A notice to a privileged person (authz-b1 W17, C13): `what` was done to their credentials or admin privileges `by` another
    /// person (or by the local command line).  Kept until seen (never swept by age), shown once in the sign-in's `notices` as
    /// `{"kind": "credential.changed", "what", "by", "at"}`.  The audit entry is written regardless, by the caller.
    pub fn credential_notice(&self, user: &str, what: &str, by: &str) -> Result<(), String> {
        // `by` is the person's user name (authz-b1 C13), not the audit actor text (`ann (elevated)`, `token t1 (ann)`)
        let by = if by.starts_with("token ") { crate::User::actor_key(by).unwrap_or_else(|| by.to_string()) } else { by.strip_suffix(" (elevated)").unwrap_or(by).to_string() };
        let by = by.as_str();
        let _g = self.oauth_guard();
        let at = audit::now_ms();
        let key = format!("{}{}/cred-{}-{}", NOTICES, user, at, self.oauth_hash(&format!("{}{}{}", what, by, at)).chars().take(8).collect::<String>());
        let n = jx::obj(vec![("kind", jx::s("credential.changed")), ("what", jx::s(what)), ("by", jx::s(by)), ("at", jx::n(at))]);
        self.oauth_commit(&[(key, n)], &[])
    }

    /// The credential notices a person is owed, taken: they are returned (oldest first) and removed in one step, so each is told once
    /// (W17, C13: kept until seen - the session answer that carries them is the seeing; they are never swept by age).
    pub fn credential_notices_take(&self, user: &str) -> Result<Vec<Json>, String> {
        let _g = self.oauth_guard();
        let mut rows: Vec<(String, Json)> = self.oauth_scan(&format!("{}{}/", NOTICES, user))?.into_iter().filter(|(_, j)| j.str("kind") == Some("credential.changed")).collect();
        rows.sort_by(|a, b| a.1.num("at").cmp(&b.1.num("at")));
        let dels: Vec<String> = rows.iter().map(|(k, _)| k.clone()).collect();
        if !dels.is_empty() {
            self.oauth_commit(&[], &dels)?;
        }
        Ok(rows.into_iter().map(|(_, j)| j).collect())
    }

    /// Takes a person's notice for an authorization away (the app was signed in again).
    pub fn oauth_clear_notices(&self, user: &str, client_id: &str) -> Result<(), String> {
        let _g = self.oauth_guard();
        let prefix = format!("{}{}/", NOTICES, user);
        let dels: Vec<String> = self.oauth_scan(&prefix)?.into_iter().filter(|(_, j)| j.str("client_id") == Some(client_id)).map(|(k, _)| k).collect();
        self.oauth_commit(&[], &dels)
    }

    /// Sweeps what is past its time: codes and device codes that expired, refresh tokens of ended authorizations and the notices
    /// older than 30 days.  Authorizations past their absolute end are marked ended (their tokens expire by themselves).
    pub fn oauth_sweep(&self) -> Result<(), String> {
        let _g = self.oauth_guard();
        let now = audit::now_ms();
        let mut dels: Vec<String> = Vec::new();
        for prefix in [CODES, DEVICES] {
            // a device code is kept a day past its end, so a late poll still hears `expired_token`
            let keep = if prefix == DEVICES { 86_400_000 } else { 60_000 };
            for (k, j) in self.oauth_scan(prefix)? {
                if j.num("exp").unwrap_or(0) + keep < now {
                    dels.push(k);
                }
            }
        }
        for prefix in [USER_CODES, WRONG_CODES] {
            for (k, j) in self.oauth_scan(prefix)? {
                if j.num("exp").unwrap_or(0) + 60_000 < now {
                    dels.push(k);
                }
            }
        }
        let live: std::collections::HashSet<String> = self.oauth_authorizations()?.into_iter().filter(|a| !a.revoked() && a.expires_at > now).map(|a| a.id).collect();
        for (k, j) in self.oauth_scan(REFRESH)? {
            if !j.str("authorization").is_some_and(|a| live.contains(a)) {
                dels.push(k);
            }
        }
        for (k, j) in self.oauth_scan(NOTICES)? {
            if j.num("at").unwrap_or(0) + 30 * 86_400_000 < now && j.str("kind") != Some("credential.changed") {
                dels.push(k);
            }
        }
        self.oauth_commit(&[], &dels)
    }
}
