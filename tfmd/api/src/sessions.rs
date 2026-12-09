// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Sessions. A console sign-in is a session with a random 256-bit id in a cookie; the registry
//! keeps only a hash of the id. An API token has a session of its own (made at its first use,
//! gone after the idle time). A session owns the lock-holding transaction sessions of the
//! databases it touched, so ending it - sign-out, idle or absolute expiry, a stop - releases
//! every lock it held.

use locks::Target;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The second factor still owed by a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mfa {
    None,
    /// The user has a secret; a code is needed.
    Code,
    /// The role requires a second factor and none is enrolled; the secret being enrolled, once asked for.
    Enrol(Option<Vec<u8>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub change_password: bool,
    pub mfa: Mfa,
    /// The person holds the admin role and has not set the admin password yet.
    pub admin_password: bool,
}

impl Pending {
    pub fn none() -> Pending {
        Pending { change_password: false, mfa: Mfa::None, admin_password: false }
    }
    pub fn is_none(&self) -> bool {
        !self.change_password && self.mfa == Mfa::None && !self.admin_password
    }
}

/// Admin mode of one session: until when (ms), and a tag of the admin password it was entered
/// with (so a reset or a changed admin password ends it).
#[derive(Debug, Clone)]
pub struct Elev {
    pub until: u64,
    pub tag: String,
}

/// Locks a session took through the API: lock number -> (database, target).
#[derive(Default)]
pub struct LockTable {
    pub next: u64,
    pub held: HashMap<u64, (String, Target)>,
}

pub struct ApiSession {
    pub user: String,
    /// The token id, for a token's session.
    pub token: Option<String>,
    pub client: String,
    pub created_ms: u64,
    pub last_ms: AtomicU64,
    /// When the person last proved who they are with the password (and second factor): signing in, or asking again (an app's consent
    /// to more than read asks again once this is older than `oauth_recent_signin_seconds`).
    pub authed_ms: AtomicU64,
    pub csrf: String,
    /// The secret a person who chose to enrol a second factor (nothing owed) is being shown, until they confirm it with a code.
    pub enrolling: Mutex<Option<Vec<u8>>>,
    pub pending: Mutex<Pending>,
    /// Admin mode, when the person entered it (a cookie session only; a token's never).
    pub elev: Mutex<Option<Elev>>,
    /// One lock-holding transaction session per database.
    pub txns: Mutex<HashMap<String, txn::Session>>,
    pub locks: Mutex<LockTable>,
    ended: AtomicBool,
}

impl ApiSession {
    pub fn new(user: &str, token: Option<&str>, client: &str, now: u64, pending: Pending) -> ApiSession {
        ApiSession {
            user: user.to_string(),
            token: token.map(str::to_string),
            client: client.to_string(),
            created_ms: now,
            last_ms: AtomicU64::new(now),
            authed_ms: AtomicU64::new(now),
            csrf: auth::totp::b64_encode(&crypto::random_bytes(24)),
            enrolling: Mutex::new(None),
            pending: Mutex::new(pending),
            elev: Mutex::new(None),
            txns: Mutex::new(HashMap::new()),
            locks: Mutex::new(LockTable::default()),
            ended: AtomicBool::new(false),
        }
    }

    pub fn alive(&self) -> bool {
        !self.ended.load(Ordering::SeqCst)
    }

    pub fn touch(&self, now: u64) {
        self.last_ms.store(now, Ordering::SeqCst);
    }

    /// When admin mode ends (ms), if the session is in it now: the window has not passed, the
    /// session is not a token's, the person still holds the admin role and the admin password
    /// they entered is still the current one.
    pub fn elevated_until(&self, now: u64, user: &auth::User) -> Option<u64> {
        if self.token.is_some() {
            return None;
        }
        let e = self.elev.lock().unwrap_or_else(|e| e.into_inner());
        let e = e.as_ref()?;
        (e.until > now && user.may_elevate() && user.admin_hash.as_deref() == Some(e.tag.as_str())).then_some(e.until)
    }

    pub fn set_elevation(&self, until: u64, tag: &str) {
        *self.elev.lock().unwrap_or_else(|e| e.into_inner()) = Some(Elev { until, tag: tag.to_string() });
    }

    /// Takes admin mode away; Some when there was any (active or lapsed and not yet reported).
    pub fn take_elevation(&self) -> Option<Elev> {
        self.elev.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Ends the session: its locks are released (the transaction sessions are dropped).
    pub fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        self.txns.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.locks.lock().unwrap_or_else(|e| e.into_inner()).held.clear();
    }
}

pub struct Registry {
    map: Mutex<HashMap<String, Arc<ApiSession>>>,
    /// Sessions that ended while in admin mode (user, client), waiting to be audited.
    ended_in_admin_mode: Mutex<Vec<(String, String)>>,
    /// The idle and absolute times in milliseconds; an administrator's change of `session_idle_seconds` / `session_absolute_seconds`
    /// is followed at once (`set_times`, which takes the two EFFECTIVE values - names table R8).
    idle_ms: AtomicU64,
    absolute_ms: AtomicU64,
}

/// The registry key of a session id or token: a hash, so a copy of the registry holds no usable id.
pub fn key_of(id: &str) -> String {
    crypto::to_hex(&crypto::hash(id.as_bytes()))
}

impl Registry {
    pub fn new(idle: Duration, absolute: Duration) -> Registry {
        let (i, a) = (idle.as_millis() as u64, absolute.as_millis() as u64);
        Registry { map: Mutex::new(HashMap::new()), ended_in_admin_mode: Mutex::new(Vec::new()), idle_ms: AtomicU64::new(i), absolute_ms: AtomicU64::new(a) }
    }

    /// The absolute lifetime now in force, in milliseconds (the cookie's life and the reported expiry read it).
    pub fn absolute_ms(&self) -> u64 {
        self.absolute_ms.load(Ordering::SeqCst)
    }

    /// Follows the settings: the two EFFECTIVE values in seconds (the profile's, or the administrator's explicit one, held to the bound).
    pub fn set_times(&self, idle_seconds: u64, absolute_seconds: u64) {
        self.idle_ms.store(idle_seconds.saturating_mul(1000), Ordering::SeqCst);
        self.absolute_ms.store(absolute_seconds.saturating_mul(1000), Ordering::SeqCst);
    }

    /// What the audit trail is owed about admin mode that nobody asked to leave: windows that ran
    /// out ("expired", the session goes on unelevated) and sessions that ended while in admin
    /// mode (idle or absolute timeout, a stop). Each is returned once: (user, client, what).
    pub fn admin_mode_ended(&self, now: u64) -> Vec<(String, String, &'static str)> {
        let mut out = Vec::new();
        let sessions: Vec<Arc<ApiSession>> = self.map.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        for s in sessions {
            let lapsed = s.elev.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|e| e.until <= now);
            if lapsed && s.take_elevation().is_some() {
                out.push((s.user.clone(), s.client.clone(), "expired"));
            }
        }
        for (u, c) in self.ended_in_admin_mode.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            out.push((u, c, "ended with the session"));
        }
        out
    }

    /// Adds a session under a new random id and returns the id (the cookie value).
    pub fn insert_new(&self, s: ApiSession) -> (String, Arc<ApiSession>) {
        let id = auth::totp::b64_encode(&crypto::random_bytes(32));
        let s = Arc::new(s);
        self.map.lock().unwrap_or_else(|e| e.into_inner()).insert(key_of(&id), s.clone());
        (id, s)
    }

    /// The token's session, made when first needed.
    pub fn for_token(&self, token_id: &str, make: impl FnOnce() -> ApiSession) -> Arc<ApiSession> {
        let key = format!("token:{}", token_id);
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(key).or_insert_with(|| Arc::new(make())).clone()
    }

    fn expired(&self, s: &ApiSession, now: u64) -> bool {
        let last = s.last_ms.load(Ordering::SeqCst);
        now.saturating_sub(last) > self.idle_ms.load(Ordering::SeqCst) || now.saturating_sub(s.created_ms) > self.absolute_ms.load(Ordering::SeqCst) || !s.alive()
    }

    /// The live session for a cookie value; an expired one is ended and removed.
    pub fn find(&self, id: &str, now: u64) -> Option<Arc<ApiSession>> {
        let key = key_of(id);
        let s = self.map.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned()?;
        if self.expired(&s, now) {
            self.remove_key(&key);
            return None;
        }
        Some(s)
    }

    /// Ends the session of a token (its locks go with it), e.g. when the token is revoked.
    pub fn remove_token(&self, token_id: &str) {
        self.remove_key(&format!("token:{}", token_id));
    }

    pub fn remove(&self, id: &str) {
        self.remove_key(&key_of(id));
    }

    fn remove_key(&self, key: &str) {
        let s = self.map.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
        if let Some(s) = s {
            if s.take_elevation().is_some() {
                self.ended_in_admin_mode.lock().unwrap_or_else(|e| e.into_inner()).push((s.user.clone(), s.client.clone()));
            }
            s.end();
        }
    }

    /// Ends every session of a user (or every session when `user` is None).
    pub fn end_all(&self, user: Option<&str>) {
        let victims: Vec<String> = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            m.iter().filter(|(_, s)| user.is_none_or(|u| s.user == u)).map(|(k, _)| k.clone()).collect()
        };
        for k in victims {
            self.remove_key(&k);
        }
    }

    /// Ends the admin mode of every session of a person (authz-b2 F1: a step-up lock reached); the sessions themselves go on.
    pub fn end_elevation_of(&self, user: &str) {
        let sessions: Vec<Arc<ApiSession>> = self.map.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|s| s.user == user).cloned().collect();
        for s in sessions {
            if s.take_elevation().is_some() {
                self.ended_in_admin_mode.lock().unwrap_or_else(|e| e.into_inner()).push((s.user.clone(), s.client.clone()));
            }
        }
    }

    /// Ends every signed-in (cookie) session and its admin mode; token sessions keep working (a profile move, names table C2, C-25).
    /// Returns how many were ended.
    pub fn end_cookie_sessions(&self) -> usize {
        let victims: Vec<String> = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            m.iter().filter(|(_, s)| s.token.is_none()).map(|(k, _)| k.clone()).collect()
        };
        let n = victims.len();
        for k in victims {
            self.remove_key(&k);
        }
        n
    }

    /// Ends every other session of a user (after a password change), keeping `keep`.
    pub fn end_others(&self, user: &str, keep: &Arc<ApiSession>) {
        let victims: Vec<String> = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            m.iter().filter(|(_, s)| s.user == user && !Arc::ptr_eq(s, keep)).map(|(k, _)| k.clone()).collect()
        };
        for k in victims {
            self.remove_key(&k);
        }
    }

    /// Ends the sessions whose time is up; returns how many.
    pub fn reap(&self, now: u64) -> usize {
        let dead: Vec<String> = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            m.iter().filter(|(_, s)| self.expired(s, now)).map(|(k, _)| k.clone()).collect()
        };
        let n = dead.len();
        for k in dead {
            self.remove_key(&k);
        }
        n
    }

    /// How many signed-in (cookie) sessions `user` has that have not run out (a token's own session is not one).
    pub fn live_for(&self, user: &str, now: u64) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|s| s.token.is_none() && s.user == user && !self.expired(s, now)).count()
    }

    pub fn count(&self) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// The public name of a session: a short hash of its registry key, safe to show an admin
    /// (it is not the cookie value or the token).
    pub fn public_id(key: &str) -> String {
        crypto::to_hex(&crypto::hash(format!("public:{}", key).as_bytes())[..8])
    }

    /// Every session with its public id.
    pub fn list(&self) -> Vec<(String, Arc<ApiSession>)> {
        let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<(String, Arc<ApiSession>)> = m.iter().map(|(k, s)| (Registry::public_id(k), s.clone())).collect();
        v.sort_by(|a, b| a.1.created_ms.cmp(&b.1.created_ms).then(a.0.cmp(&b.0)));
        v
    }

    /// The session with this public id, without ending it.
    pub fn find_public(&self, public: &str) -> Option<Arc<ApiSession>> {
        let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        m.iter().find(|(k, _)| Registry::public_id(k) == public).map(|(_, s)| s.clone())
    }

    /// Ends the session with this public id (its locks go with it); the session, if there was one.
    pub fn end_public(&self, public: &str) -> Option<Arc<ApiSession>> {
        let key = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            m.keys().find(|k| Registry::public_id(k) == public).cloned()
        }?;
        let s = self.map.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
        self.remove_key(&key);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> Pending {
        Pending { change_password: false, mfa: Mfa::None, admin_password: false }
    }

    #[test]
    fn p1_a_profile_move_ends_the_cookie_sessions_and_keeps_the_token_sessions() {
        let reg = Registry::new(Duration::from_secs(900), Duration::from_secs(43200));
        let (id, _) = reg.insert_new(ApiSession::new("ann", None, "c", 1, pending()));
        reg.insert_new(ApiSession::new("bob", None, "c", 1, pending()));
        reg.for_token("t1", || ApiSession::new("ann", Some("t1"), "c", 1, pending()));
        assert_eq!(reg.end_cookie_sessions(), 2, "C-25: only the signed-in sessions are counted");
        assert!(reg.find(&id, 2).is_none());
        let left = reg.list();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].1.token.as_deref(), Some("t1"), "the token session keeps working");
    }

    #[test]
    fn p1_r8_a_changed_time_changes_a_live_sessions_limit_at_once() {
        let reg = Registry::new(Duration::from_secs(900), Duration::from_secs(43200));
        let (id, _) = reg.insert_new(ApiSession::new("ann", None, "c", 0, pending()));
        assert!(reg.find(&id, 600_000).is_some(), "ten minutes in: inside the 15-minute idle time");
        reg.set_times(300, 43200);
        assert!(reg.find(&id, 900_000).is_none(), "the lowered idle time ends the session open now");
        let (id, _) = reg.insert_new(ApiSession::new("ann", None, "c", 0, pending()));
        assert_eq!(reg.absolute_ms(), 43_200_000);
        reg.set_times(86400, 7200);
        assert_eq!(reg.absolute_ms(), 7_200_000);
        assert!(reg.find(&id, 7_000_000).is_some(), "inside the new absolute time");
        assert!(reg.find(&id, 7_300_000).is_none(), "past the new absolute time, however idle-free");
    }
}
