// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The system database: `<data dir>/system.wmv` with its key, audit journal and archive. It
//! holds the users, their grants, the API tokens and the settings; every change goes through the
//! transaction layer (so it is journaled like any write) and the security events (sign-ins,
//! failures, lock-outs, token and grant changes) are audit entries of their own.

use crate::adminpriv::{AdminPrivilege, AdminSet};
use crate::jx::{self, Get};
use crate::model::{Grant, Level, ModelError, Principal, State, Token, User};
use crate::totp;
use crypto::SecretKey;
use db::Database;
use journal::audit::{self, Action, Entry, Outcome};
use settings::state::{self as sstate, Lock, LockKind};
use settings::{Change, Overrides, Scope, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use store::ks;
use store::Reader;
use text::json::{self, Json};

/// The key prefix of the puppet rule's record of who acted on a person (authz-b2 F3, C24), in `ACTION_CONFIRMATIONS` beside the roles.
pub(crate) const ACTED_PREFIX: &str = "acted/";

/// What an audit entry says, as data: a stable `code`, the `params` (values only, no sentence-building
/// words) and the English `text` a log or a non-studio client shows.  The studio words it from its
/// catalog (`audit.<code>`), so every reader sees the trail in their own language.
#[derive(Debug, Clone)]
pub struct Note {
    pub code: String,
    pub params: Vec<(String, Json)>,
    pub text: String,
}

impl Note {
    pub fn new(code: &str, text: impl Into<String>) -> Note {
        Note { code: code.to_string(), params: Vec::new(), text: text.into() }
    }

    /// A text parameter.
    pub fn s(mut self, k: &str, v: &str) -> Note {
        self.params.push((k.to_string(), jx::s(v)));
        self
    }

    /// A number parameter.
    pub fn n(mut self, k: &str, v: u64) -> Note {
        self.params.push((k.to_string(), jx::n(v)));
        self
    }

    /// A true / false parameter.
    pub fn b(mut self, k: &str, v: bool) -> Note {
        self.params.push((k.to_string(), jx::b(v)));
        self
    }

    /// A list-of-texts parameter.
    pub fn list(mut self, k: &str, v: &[String]) -> Note {
        self.params.push((k.to_string(), Json::Arr(v.iter().map(|x| jx::s(x)).collect())));
        self
    }

    /// The stored form: `{"code":..,"params":{..},"text":..}`.
    pub fn to_json(&self) -> Json {
        jx::obj(vec![("code", jx::s(&self.code)), ("params", Json::Obj(self.params.clone())), ("text", jx::s(&self.text))])
    }

    /// Reads a stored detail back: Some only for a coded entry (an object of exactly code, params and text).
    pub fn parse(bytes: &[u8]) -> Option<Note> {
        let j = json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
        let Json::Obj(members) = &j else { return None };
        if members.len() != 3 {
            return None;
        }
        let code = j.str("code")?.to_string();
        let text = j.str("text")?.to_string();
        let Some(Json::Obj(params)) = j.get("params") else { return None };
        Some(Note { code, params: params.clone(), text })
    }
}

/// The code a refusal by the last-holder guard starts with (authz-b1 B13): a store error string `admin.last_holder: ...`.
pub const LAST_HOLDER: &str = "admin.last_holder";

/// Keyspace of the API tokens in the system database.
pub const TOKENS_KS: u32 = ks::TOKENS;

#[derive(Debug, Clone)]
pub struct Config {
    /// Argon2id "moderate" limits (the design); false picks "interactive", for tests only.
    pub moderate_hash: bool,
    /// For tests only: the length of the sign-in lock in milliseconds, in place of the setting `lockout_seconds`
    /// (whose least value is 15 minutes).  None - always, outside a test - reads the setting.  The failures that
    /// lock are the setting `lockout_failures`, read at each failure.
    /// Exists only in a test build or with the `test-hooks` feature (DF-19 S3): a release `wmv` has no such field.
    #[cfg(any(test, feature = "test-hooks"))]
    pub lockout_ms: Option<u64>,
    /// For tests only: the same for the admin-mode lock (same condition).
    #[cfg(any(test, feature = "test-hooks"))]
    pub elevate_lockout_ms: Option<u64>,
    /// Open for repair: a stored role from before the three roles is dropped and reported
    /// (`User::retired`) instead of refusing to open. Only the commands that reassign use it.
    pub repair: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            moderate_hash: true,
            #[cfg(any(test, feature = "test-hooks"))]
            lockout_ms: None,
            #[cfg(any(test, feature = "test-hooks"))]
            elevate_lockout_ms: None,
            repair: false,
        }
    }
}

#[cfg(test)]
mod df19_tests {
    use super::*;

    #[test]
    fn df19_d_the_lock_lengths_exist_in_a_test_build_and_default_to_none() {
        let c = Config::default();
        assert_eq!((c.lockout_ms, c.elevate_lockout_ms), (None, None));
        let c = Config { lockout_ms: Some(600), elevate_lockout_ms: Some(700), ..Config::default() };
        assert_eq!((c.lockout_ms, c.elevate_lockout_ms), (Some(600), Some(700)));
        assert!(crate::TEST_HOOKS);
    }
}

/// The default length of admin mode, in seconds (the setting `elevate_window_seconds`).
pub const ELEVATE_WINDOW_DEFAULT_SECS: u64 = limits::ELEVATE_WINDOW_SECS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevateError {
    /// Wrong admin password or code (not told apart), or a reused code.
    Invalid,
    /// Elevation is locked until this time (ms) after repeated failures.
    Locked { until: u64 },
    /// The person does not hold the admin role.
    NotAdmin,
    /// The admin role is held but no admin password is set yet (set it first).
    NoAdminPassword,
    /// The admin role needs a second factor and none is enrolled.
    NoSecondFactor,
    Internal(String),
}

/// Why a step-up code was refused (authz-b2 B2-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepUpError {
    /// The code is wrong (counted as elevation's wrong code).
    Wrong,
    /// The code's step was spent already (not counted).
    Reused,
    /// Elevation is locked until this time (ms): the actor's admin mode ends everywhere.
    Locked { until: u64 },
    Internal(String),
}

/// Why a token may not be made or used: the problem's code and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRefusal {
    pub code: &'static str,
    pub detail: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// Wrong name, password or code (not told apart).
    Invalid,
    /// The user is locked: by an administrator, or by too many failures until `until` (ms; 0 for the first).
    Locked { until: u64 },
    /// The system database failed.
    Internal(String),
}

/// Lets only a few password hashes run at once: each takes 256 MiB at the "moderate" limits, so
/// a burst of sign-ins must queue rather than exhaust memory.
struct HashGate {
    running: Mutex<usize>,
    freed: std::sync::Condvar,
    max: usize,
}

impl HashGate {
    fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= self.max {
            n = self.freed.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        drop(n);
        let r = f();
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.freed.notify_one();
        r
    }
}

pub struct System {
    gate: HashGate,
    pub(crate) db: Database,
    pub(crate) dir: PathBuf,
    cfg: Config,
    pub(crate) token_key: SecretKey,
    /// The generation of each system key in use, and the older ones kept for reading (an after-theft rotation, `syskeys.rs`): a token or an
    /// OAuth value is checked under the key its row names; a TOTP secret or a provider key under the one its text names.  The token ring is
    /// behind a lock: its kept keys are dropped while the server runs, once nothing names them.
    pub(crate) token_gen: u32,
    pub(crate) token_kept: std::sync::RwLock<Vec<(u32, SecretKey)>>,
    pub(crate) totp_key: SecretKey,
    pub(crate) totp_gen: u32,
    pub(crate) totp_kept: Vec<(u32, SecretKey)>,
    /// Seals the AI providers' keys (`ai.rs`).
    pub(crate) ai_key: SecretKey,
    pub(crate) ai_gen: u32,
    pub(crate) ai_kept: Vec<(u32, SecretKey)>,
    field_root: SecretKey,
    dummy_hash: std::sync::OnceLock<String>,
    /// Serialises the check-and-update of the persisted second-factor steps and elevation failures
    /// (both live in the system database, so a restart forgets nothing; a missing value is zero).
    pub(crate) state_lock: Mutex<()>,
    pub(crate) write_lock: Mutex<()>,
    /// Serialises every read-and-write of the OAuth records (`oauth.rs`): a code is used once, a refresh token rotates once.
    pub(crate) oauth_lock: Mutex<()>,
    /// Serialises the read-and-write of a settings record (the system's and each database's).
    pub(crate) settings_lock: Mutex<()>,
    /// The master key: it opens the databases whose settings this system reads and writes.
    pub(crate) master: SecretKey,
    /// The databases this system has opened (`database`): the ONE opener, shared with the API.
    dbs: Mutex<HashMap<String, Database>>,
    /// What the system audit says of each database's restore drills, read forward as the audit grows (`drills.rs`).
    pub(crate) drill_cache: Mutex<crate::drills::DrillCache>,
    /// A master key rotation has journaled its start: no key file is written (a backup answers `backup.busy`) until the next start.
    pub(crate) rotating: std::sync::atomic::AtomicBool,
}

pub fn base_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

impl System {
    fn assemble(db: Database, dir: &Path, master: &SecretKey, cfg: Config) -> Result<System, String> {
        // The one place a credential is kept out of the audit trail: every entry of this journal
        // passes through the allow-list in `redact`.
        db.journals().audit.set_redactor(Box::new(crate::redact::redact_entry));
        // The token key, the TOTP seal key and the AI provider seal key are stored in the system database's key
        // file (generation 1 is what they were derived as from the master key); nothing derives them again.
        let keys = db.system_keys().ok_or_else(|| "the system database's key file holds no token, TOTP or AI provider keys".to_string())?.clone();
        let field_root = db.crypt().root().clone();
        Ok(System {
            gate: HashGate { running: Mutex::new(0), freed: std::sync::Condvar::new(), max: 4 },
            db,
            dir: dir.to_path_buf(),
            token_key: keys.token.key().clone(),
            token_gen: keys.token.gen(),
            token_kept: std::sync::RwLock::new(keys.token.kept.iter().map(|k| (k.gen, k.key.clone())).collect()),
            totp_key: keys.totp.key().clone(),
            totp_gen: keys.totp.gen(),
            totp_kept: keys.totp.kept.iter().map(|k| (k.gen, k.key.clone())).collect(),
            ai_key: keys.ai.key().clone(),
            ai_gen: keys.ai.gen(),
            ai_kept: keys.ai.kept.iter().map(|k| (k.gen, k.key.clone())).collect(),
            field_root,
            dummy_hash: std::sync::OnceLock::new(),
            cfg,
            state_lock: Mutex::new(()),
            write_lock: Mutex::new(()),
            oauth_lock: Mutex::new(()),
            settings_lock: Mutex::new(()),
            master: master.clone(),
            dbs: Mutex::new(HashMap::new()),
            drill_cache: Mutex::new(crate::drills::DrillCache::default()),
            rotating: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Opens `<dir>/system`; Err names the problem. A stored user or token that holds a role
    /// from before the three roles is an error naming each one and what to reassign (unless the
    /// configuration is for repair): nothing is ever silently mapped.
    pub fn open(dir: &Path, master: &SecretKey, cfg: Config) -> Result<System, String> {
        let base = base_path(dir, crate::SYSTEM_NAME);
        // a system database still under the product's first name (`system.tfmd`) is renamed by this open, and so may any other database
        // of this directory be; each rename is noted (`db::renamed`) and audited once, here, in the system journal
        let db = Database::open(&base, master).map_err(|e| format!("system database: {}", e))?;
        let sys = System::assemble(db, dir, master, cfg)?;
        sys.audit_renamed()?;
        sys.register_recovery_k();
        if !sys.cfg.repair {
            sys.verify_stored()?;
            sys.upgrade_admin_privileges()?;
            sys.replay_restore_audit()?;
        }
        // The old switches of a database that has moved since are not held any longer.
        sys.release_moved_holdings();
        Ok(sys)
    }

    /// Opening writes nothing of the admin privileges (authz-b1 B3 as amended by C26): a stored person with the admin role and no
    /// `admin_privileges` member IS a full administrator when read (`User::from_json`), and the member is written the next time that
    /// person's record is written (a change of their admin set has `old` = all twelve in its entry).  The one thing an open may do
    /// is apply a LATER release of the privileges (W9, C25 d), and it writes only together with a change it makes: there is one
    /// release today, so nothing is ever written here.
    fn upgrade_admin_privileges(&self) -> Result<(), String> {
        let releases = crate::adminpriv::RELEASES;
        let applied = self.db.store().get(ks::ACTION_CONFIRMATIONS, Self::ADMIN_RELEASE_KEY.as_bytes()).map_err(|e| e.to_string())?.and_then(|v| std::str::from_utf8(&v).ok().and_then(|t| t.trim().parse::<usize>().ok())).unwrap_or(1);
        if applied >= releases.len() {
            return Ok(());
        }
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let rows = self.db.store().range(ks::USERS, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        let mut changed = false;
        for (_, v) in &rows {
            let Ok(text) = std::str::from_utf8(v) else { continue };
            let Ok(j) = json::parse(text) else { continue };
            // a privilege a later release added goes to every holder of all the earlier ones (a record with no member reads as all
            // of them already)
            let u = User::from_json(&j, false).map_err(|e| format!("{:?}", e))?;
            let later = u.admin_privileges.with_later_releases(applied, releases);
            if later != u.admin_privileges {
                let mut n = u.clone();
                n.admin_privileges = later;
                self.put_user(&n, "wmv")?;
                self.audit_privileges_changed(&u.name, u.admin_privileges, later, "wmv", "local", "upgrade", None)?;
                changed = true;
            }
        }
        if changed {
            let mut s = self.db.session();
            s.set_identity("wmv", "local");
            s.write(ks::ACTION_CONFIRMATIONS, Self::ADMIN_RELEASE_KEY.as_bytes(), releases.len().to_string().as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The row that records the release of the admin privileges the store last applied (a number; absent means the first release).
    const ADMIN_RELEASE_KEY: &'static str = "admin-release";

    /// The prefix of the rows a system restore leaves in the swapped-in store for the first open to turn into audit entries (authz-b1
    /// W5, C8): the swap replaces the live store, so the entries are written by the open that finds them - only a swap that happened
    /// leaves such a row, an aborted one writes nothing.
    pub(crate) const RESTORE_AUDIT_PREFIX: &'static str = "restore-audit/";

    /// Writes the `admin.privileges_changed` entries (door `restore`) a system restore left rows for, then removes the rows.
    fn replay_restore_audit(&self) -> Result<(), String> {
        let end = store::prefix_end(Self::RESTORE_AUDIT_PREFIX.as_bytes());
        let rows = self.db.store().range(ks::ACTION_CONFIRMATIONS, Some(Self::RESTORE_AUDIT_PREFIX.as_bytes()), end.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())?;
        if rows.is_empty() {
            return Ok(()); // nothing was left by a restore: an open writes nothing
        }
        for (k, v) in rows {
            let Some(j) = std::str::from_utf8(&v).ok().and_then(|t| json::parse(t).ok()) else { continue };
            let names: Vec<&str> = match j.get("privileges") {
                Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.as_str()) } else { None }).collect(),
                _ => Vec::new(),
            };
            // the actor and client are fixed here, never read from the row (C25 e)
            if let Some(person) = j.str("person") {
                let old = AdminSet::from_names(names).unwrap_or_default();
                self.audit_privileges_changed(person, old, AdminSet::NONE, "restore", "local", "restore", None)?;
            }
            let mut s = self.db.session();
            s.set_identity("wmv", "local");
            s.delete(ks::ACTION_CONFIRMATIONS, &k).map_err(|e| e.to_string())?;
        }
        // the merged store has nobody who can give admin privileges: said once in the trail (beside the health item)
        if self.usable_holders()?.is_empty() {
            self.audit_note("restore", "local", Action::PermissionChange, Outcome::Success, "system", &Note::new("admin.no_holder", "after the restore no person can give admin privileges: nobody holds admin_grants_admin with an admin password and a second factor. Give it as root with `wmv user admin NAME --all`."))?;
        }
        Ok(())
    }

    /// Reads every stored user and token; Err lists each record from before the three roles.
    fn verify_stored(&self) -> Result<(), String> {
        let mut problems = Vec::new();
        let rows = self.db.store().range(ks::USERS, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        for (_, v) in &rows {
            if let Err(m) = parse_user(v, false) {
                problems.push(m);
            }
        }
        let rows = self.db.store().range(TOKENS_KS, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        for (_, v) in &rows {
            if let Err(m) = parse_token(v, false) {
                problems.push(m);
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(format!("The system database holds roles from before the three roles. Nothing is mapped for you: reassign each of these. {}\n  {}", crate::model::ROLES, problems.join("\n  ")))
        }
    }

    /// Makes `<dir>/system` (the directory too, mode 0700) and opens it.
    pub fn create(dir: &Path, master: &SecretKey, cfg: Config) -> Result<System, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), db::master::reason(&e)))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        let base = base_path(dir, crate::SYSTEM_NAME);
        let db = Database::create(&base, master).map_err(|e| format!("system database: {}", e))?;
        System::assemble(db, dir, master, cfg)
    }

    pub fn exists(dir: &Path) -> bool {
        // a system database made under the product's first name (`system.tfmd`) is there; the open renames it once
        db::Paths::of_existing(&base_path(dir, crate::SYSTEM_NAME)).data.exists()
    }

    pub fn open_or_create(dir: &Path, master: &SecretKey, cfg: Config) -> Result<System, String> {
        if System::exists(dir) {
            System::open(dir, master, cfg)
        } else {
            System::create(dir, master, cfg)
        }
    }

    fn hash_password(&self, pw: &str) -> String {
        self.gate.run(|| crypto::password_hash(pw.as_bytes(), self.cfg.moderate_hash))
    }

    fn verify_password(&self, hash: &str, pw: &str) -> bool {
        self.gate.run(|| crypto::password_verify(hash, pw.as_bytes()))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn database(&self) -> &Database {
        &self.db
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The key from which a database's field keys derive (the master key, never stored).
    pub fn field_root(&self) -> &SecretKey {
        &self.field_root
    }

    // ---- audit -----------------------------------------------------------------------------

    /// One audit entry in the system database's journal. Failing to write it is an error the
    /// caller must treat as a refusal (fail closed).
    pub fn audit_event(&self, actor: &str, client: &str, action: Action, outcome: Outcome, subject: &str, detail: &str) -> Result<(), String> {
        let e = System::event_entry(actor, client, action, outcome, subject, detail);
        self.db.journals().record(e).map_err(|e| format!("audit journal: {}", e))
    }

    /// The audit entry `audit_event` writes, for a change that carries its own (written in the same
    /// transaction as what it records).
    pub(crate) fn event_entry(actor: &str, client: &str, action: Action, outcome: Outcome, subject: &str, detail: &str) -> Entry {
        Entry {
            time_ms: audit::now_ms(),
            session: 0,
            actor: actor.to_string(),
            client: client.to_string(),
            database: crate::SYSTEM_NAME.to_string(),
            file: 0,
            record_id: subject.as_bytes().to_vec(),
            fields: Vec::new(),
            action,
            outcome,
            before: None,
            after: if detail.is_empty() { None } else { Some(detail.as_bytes().to_vec()) },
        }
    }

    /// One audit entry whose detail is data (a `Note`: code, params and the English text).  The
    /// chain covers the stored bytes like any other detail.
    pub fn audit_note(&self, actor: &str, client: &str, action: Action, outcome: Outcome, subject: &str, note: &Note) -> Result<(), String> {
        self.audit_event(actor, client, action, outcome, subject, &note.to_json().to_text())
    }

    // ---- users -----------------------------------------------------------------------------

    /// Sets or clears the person's language and locale (None leaves it, Some("") or Some(null-ish) clears: the
    /// caller passes `Some(None)` to clear).  Both are validated tags.
    pub fn set_preferences(&self, name: &str, language: Option<Option<String>>, locale: Option<Option<String>>, actor: &str, client: &str) -> Result<User, String> {
        for t in [&language, &locale].into_iter().flatten().flatten() {
            if !crate::model::valid_tag(t) {
                return Err(format!("\"{}\" is not a language tag. Use a tag such as en or fr-CA.", t));
            }
        }
        let u = self.update_user(name, actor, |u| {
            if let Some(l) = &language {
                u.language = l.clone();
            }
            if let Some(l) = &locale {
                u.locale = l.clone();
            }
            Ok(())
        })?;
        let mut note = Note::new("preferences.changed", format!("preferences: language {}, locale {}", u.language.as_deref().unwrap_or("(browser)"), u.locale.as_deref().unwrap_or("(browser)")));
        note.params.push(("language".into(), u.language.as_deref().map_or(Json::Null, jx::s)));
        note.params.push(("locale".into(), u.locale.as_deref().map_or(Json::Null, jx::s)));
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &note)?;
        Ok(u)
    }

    /// A user, with the end of the sign-in lock-out read from `SIGNIN_STATE` (it is not on the record).
    pub fn user(&self, name: &str) -> Result<Option<User>, String> {
        match self.db.store().get(ks::USERS, name.as_bytes()).map_err(|e| e.to_string())? {
            None => Ok(None),
            Some(v) => {
                let mut u = parse_user(&v, self.cfg.repair)?;
                u.locked_until = self.signin_state(&u.name).locked_until;
                Ok(Some(u))
            }
        }
    }

    pub fn users(&self) -> Result<Vec<User>, String> {
        let rows = self.db.store().range(ks::USERS, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        let locks = self.db.store().range(ks::SIGNIN_STATE, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        let locks: HashMap<Vec<u8>, u64> = locks.into_iter().filter_map(|(k, v)| Some((k, sstate::decode_lock(LockKind::Signin, &v)?.locked_until))).collect();
        let mut out = Vec::new();
        for (_, v) in &rows {
            let mut u = parse_user(v, self.cfg.repair)?;
            u.locked_until = locks.get(u.name.as_bytes()).copied().unwrap_or(0);
            out.push(u);
        }
        Ok(out)
    }

    pub(crate) fn put_user(&self, u: &User, actor: &str) -> Result<(), String> {
        let mut s = self.db.session();
        s.set_identity(actor, "local");
        s.write(ks::USERS, u.name.as_bytes(), u.to_json().to_text().as_bytes()).map_err(|e| e.to_string())
    }

    /// Reads, changes and writes a user under the write lock.
    fn update_user(&self, name: &str, actor: &str, f: impl FnOnce(&mut User) -> Result<(), String>) -> Result<User, String> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut u = self.user(name)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", name))?;
        if u.state == State::Removed {
            return Err(format!("User {} was removed. Choose another user.", name));
        }
        let before = u.clone();
        f(&mut u)?;
        self.guard_last_holder(&before, &u)?;
        self.put_user(&u, actor)?;
        // authz-b2 F3, C24: a write drops the person's puppet-rule entries past their 24 hours (never at open)
        self.acted_prune(name)?;
        Ok(u)
    }

    // ---- the puppet rule's record (authz-b2 F3, C24) ----------------------------------------------

    /// The key of one person's record of who acted on them: `acted/NAME` in `ACTION_CONFIRMATIONS`, beside the sign-in state's kind of
    /// record - not on the user (no user record, audit `before` / `after`, ETag or answer carries it).
    fn acted_key(subject: &str) -> Vec<u8> {
        format!("{}{}", ACTED_PREFIX, subject).into_bytes()
    }

    fn acted_read(&self, subject: &str) -> BTreeMap<String, u64> {
        let Some(v) = self.db.store().get(ks::ACTION_CONFIRMATIONS, &Self::acted_key(subject)).ok().flatten() else { return BTreeMap::new() };
        match json::parse(&String::from_utf8_lossy(&v)).ok().as_ref().and_then(|j| j.get("by")) {
            Some(Json::Obj(m)) => m.iter().filter_map(|(k, v)| if let Json::Num(n) = v { n.parse::<u64>().ok().map(|t| (k.clone(), t)) } else { None }).collect(),
            _ => BTreeMap::new(),
        }
    }

    fn acted_write(&self, subject: &str, m: &BTreeMap<String, u64>) -> Result<(), String> {
        let mut b = store::Batch::new();
        if m.is_empty() {
            if self.db.store().get(ks::ACTION_CONFIRMATIONS, &Self::acted_key(subject)).map_err(|e| e.to_string())?.is_none() {
                return Ok(());
            }
            b.delete(ks::ACTION_CONFIRMATIONS, &Self::acted_key(subject));
        } else {
            let by = Json::Obj(m.iter().map(|(k, v)| (k.clone(), Json::Num(v.to_string()))).collect());
            let j = jx::obj(vec![("kind", jx::s("acted-by/1")), ("by", by)]);
            b.put(ks::ACTION_CONFIRMATIONS, &Self::acted_key(subject), j.to_text().as_bytes());
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())
    }

    /// Records that `actor` acted on `subject` now (a creation, an admin privilege or db_admin given, a credential reset or enrolled).  Not
    /// the person themself, not the machine's own; entries past the wait are dropped.
    pub fn note_acted(&self, subject: &str, actor: &str) -> Result<(), String> {
        let Some(key) = User::actor_key(actor) else { return Ok(()) };
        if key == subject {
            return Ok(());
        }
        let now = audit::now_ms();
        let mut m = self.acted_read(subject);
        m.retain(|_, t| now.saturating_sub(*t) < User::PUPPET_WAIT_MS);
        m.insert(key, now);
        self.acted_write(subject, &m)
    }

    /// True when `actor` acted on `subject` within the wait: then `subject` may not widen `actor`'s rights under `required`.
    pub fn was_acted_on_by(&self, subject: &str, actor: &str) -> bool {
        self.was_acted_on_by_at(subject, actor, audit::now_ms())
    }

    /// [`System::was_acted_on_by`] at a given time (ms): the window's test hook - no sleeping.
    pub fn was_acted_on_by_at(&self, subject: &str, actor: &str, now: u64) -> bool {
        self.acted_read(subject).get(actor).is_some_and(|t| now.saturating_sub(*t) < User::PUPPET_WAIT_MS)
    }

    /// Drops the entries past their wait (at a write of the person's record).
    fn acted_prune(&self, subject: &str) -> Result<(), String> {
        let now = audit::now_ms();
        let m = self.acted_read(subject);
        let kept: BTreeMap<String, u64> = m.iter().filter(|(_, t)| now.saturating_sub(**t) < User::PUPPET_WAIT_MS).map(|(k, v)| (k.clone(), *v)).collect();
        if kept.len() != m.len() {
            self.acted_write(subject, &kept)?;
        }
        Ok(())
    }

    /// A person is removed: their record as subject, and their name as actor in everyone's, go.
    fn acted_forget(&self, name: &str) -> Result<(), String> {
        let from = ACTED_PREFIX.as_bytes().to_vec();
        let to = store::prefix_end(&from);
        let rows = self.db.store().range(ks::ACTION_CONFIRMATIONS, Some(&from), to.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())?;
        for (k, _) in rows {
            let Some(subject) = String::from_utf8(k).ok().and_then(|k| k.strip_prefix(ACTED_PREFIX).map(str::to_string)) else { continue };
            if subject == name {
                self.acted_write(&subject, &BTreeMap::new())?;
            } else {
                let mut m = self.acted_read(&subject);
                if m.remove(name).is_some() {
                    self.acted_write(&subject, &m)?;
                }
            }
        }
        Ok(())
    }

    /// A usable holder of `admin_grants_admin` (authz-b1 W8): a human, `Active` or `MustChange`, with an admin password and a second
    /// factor, holding the privilege.
    pub fn is_usable_holder(u: &User) -> bool {
        !u.service && matches!(u.state, State::Active | State::MustChange) && u.admin_hash.is_some() && u.totp.is_some() && u.admin_privileges.has(AdminPrivilege::AdminGrantsAdmin)
    }

    /// Every usable holder now (the health check and the guard).  Caller holds the write lock when it matters.
    pub fn usable_holders(&self) -> Result<Vec<String>, String> {
        Ok(self.users()?.into_iter().filter(|u| System::is_usable_holder(u)).map(|u| u.name).collect())
    }

    /// The guard of authz-b1 W8: a change that takes the count of usable holders from one or more to none is refused with a message
    /// that starts `admin.last_holder`.  Called under the write lock, before the change is stored, so the check and the change are one
    /// step.  A store with no usable holder is not frozen: nothing is refused when none was there before.
    pub fn guard_last_holder(&self, before: &User, after: &User) -> Result<(), String> {
        if !System::is_usable_holder(before) || System::is_usable_holder(after) {
            return Ok(());
        }
        let others = self.users()?.into_iter().any(|o| o.name != before.name && System::is_usable_holder(&o));
        if others {
            return Ok(());
        }
        Err(format!("{}: {} is the last person who can give and take admin privileges (a human, not locked, with an admin password and a second factor). Give another person the admin_grants_admin privilege first; nothing was changed.", LAST_HOLDER, before.name))
    }

    /// A password the system accepts: at least `password_min_length` characters (the setting, read now; 12 as
    /// delivered), at most 256 bytes, not the user's name.  It applies when a password is set: a stored one that
    /// is shorter still signs in.
    pub fn check_password(&self, name: &str, pw: &str) -> Result<(), String> {
        let least = self.system_num("password_min_length") as usize;
        if pw.chars().count() < least {
            return Err(format!("The password must have at least {} characters. Choose a longer one.", least));
        }
        if pw.len() > limits::PASSWORD_MAX_BYTES {
            return Err(format!("The password must have at most {} bytes. Choose a shorter one.", limits::PASSWORD_MAX_BYTES));
        }
        if pw.eq_ignore_ascii_case(name) {
            return Err("The password must not be the user name. Choose another one.".into());
        }
        Ok(())
    }

    /// Makes a user. `admin` gives the admin role (it still needs the admin password and a second
    /// factor, both set at the first sign-in, before it can elevate).
    pub fn add_user(&self, name: &str, display: &str, password: &str, admin: bool, must_change: bool, actor: &str) -> Result<User, String> {
        self.add_user_door(name, display, password, admin, must_change, actor, "local")
    }

    /// As `add_user`, saying which door made the person (`api`, `local`): a person made with the admin role gets the
    /// `admin.privileges_changed` entry of their twelve privileges (authz-b1 C7, B14).
    #[allow(clippy::too_many_arguments)]
    pub fn add_user_door(&self, name: &str, display: &str, password: &str, admin: bool, must_change: bool, actor: &str, door: &str) -> Result<User, String> {
        if !crate::valid_name(name) {
            return Err("A user name has 1 to 64 characters: lower-case letters, digits, _, - and . only. Choose another name.".into());
        }
        self.check_password(name, password)?;
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.user(name)?.is_some() {
            return Err(format!("User {} exists already. Choose another name.", name));
        }
        let u = User {
            name: name.to_string(),
            display: if display.is_empty() { name.to_string() } else { display.to_string() },
            hash: self.hash_password(password),
            totp: None,
            state: if must_change { State::MustChange } else { State::Active },
            created: audit::now_ms(),
            last_signin: 0,
            admin,
            admin_privileges: if admin { AdminSet::FULL } else { AdminSet::NONE },
            db_admin: Default::default(),
            admin_hash: None,
            ai: false,
            api: false,
            service: false,
            owner: None,
            locked_until: 0,
            grants: Default::default(),
            language: None,
            locale: None,
            retired: Vec::new(),
        };
        self.put_user(&u, actor)?;
        // F3: "created by" is written afresh (C24: in its own keyspace record, not on the person)
        self.note_acted(name, actor)?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.created", if admin { "user created (admin role)" } else { "user created" }).b("admin", admin))?;
        if admin {
            self.audit_privileges_changed(name, AdminSet::NONE, AdminSet::FULL, actor, "local", door, None)?;
        }
        Ok(u)
    }

    /// True when `u` is an ordinary person who is not disabled: what a service user's owner must be.
    fn is_active_person(u: &User) -> bool {
        !u.service && matches!(u.state, State::Active | State::MustChange)
    }

    /// Makes a service user: no password, no sign-in (ever), tokens only, its own grants and audit
    /// name, and an owning person (an ordinary, active user) who answers for it. It needs the `api`
    /// flag like anyone before it can hold a token, and it is disabled with its owner unless an
    /// administrator reassigns it first (`set_owner`).
    pub fn add_service_user(&self, name: &str, display: &str, owner: &str, actor: &str) -> Result<User, String> {
        if !crate::valid_name(name) {
            return Err("A user name has 1 to 64 characters: lower-case letters, digits, _, - and . only. Choose another name.".into());
        }
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.user(name)?.is_some() {
            return Err(format!("User {} exists already. Choose another name.", name));
        }
        match self.user(owner)? {
            Some(o) if System::is_active_person(&o) => {}
            Some(_) => return Err(format!("The owner {} must be an ordinary person who is not locked or removed. Name another person.", owner)),
            None => return Err(format!("There is no user {} to own the service user. Name an existing person.", owner)),
        }
        let u = User {
            name: name.to_string(),
            display: if display.is_empty() { name.to_string() } else { display.to_string() },
            hash: String::new(),
            totp: None,
            state: State::Active,
            created: audit::now_ms(),
            last_signin: 0,
            admin: false,
            admin_privileges: AdminSet::NONE,
            db_admin: Default::default(),
            admin_hash: None,
            ai: false,
            api: false,
            service: true,
            owner: Some(owner.to_string()),
            locked_until: 0,
            grants: Default::default(),
            language: None,
            locale: None,
            retired: Vec::new(),
        };
        self.put_user(&u, actor)?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.service_created", format!("service user created, owned by {}", owner)).s("owner", owner))?;
        Ok(u)
    }

    /// Hands a service user to another owner (an ordinary, active person). Does not enable a
    /// disabled service user: unlock it afterwards.
    pub fn set_owner(&self, name: &str, owner: &str, actor: &str, client: &str) -> Result<(), String> {
        match self.user(owner)? {
            Some(o) if System::is_active_person(&o) => {}
            Some(_) => return Err(format!("The owner {} must be an ordinary person who is not locked or removed. Name another person.", owner)),
            None => return Err(format!("There is no user {}. Name an existing person.", owner)),
        }
        self.update_user(name, actor, |u| {
            if !u.service {
                return Err(format!("{} is a person, and only a service user has an owner. Name a service user.", name));
            }
            u.owner = Some(owner.to_string());
            Ok(())
        })?;
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &Note::new("user.owner", format!("service user handed to {}", owner)).s("owner", owner))
    }

    /// The service users an owner answers for, removed ones left out.
    pub fn service_users_of(&self, owner: &str) -> Result<Vec<String>, String> {
        Ok(self.users()?.into_iter().filter(|u| u.service && u.state != State::Removed && u.owner.as_deref() == Some(owner)).map(|u| u.name).collect())
    }

    /// A person was disabled or removed: every service user they own that is still enabled is
    /// disabled with them (its tokens stay, and stop working). Returns their names.
    fn disable_owned_by(&self, owner: &str, what: &str, actor: &str, client: &str) -> Result<Vec<String>, String> {
        let mut done = Vec::new();
        {
            let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            for mut u in self.users()?.into_iter().filter(|u| u.service && u.owner.as_deref() == Some(owner) && matches!(u.state, State::Active | State::MustChange)) {
                u.state = State::Locked;
                self.put_user(&u, actor)?;
                done.push(u.name);
            }
        }
        for n in &done {
            self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, n, &Note::new("user.locked", format!("service user disabled: its owner {} was {}", owner, what)).b("locked", true).s("owner", owner))?;
        }
        Ok(done)
    }

    /// Removes a user: the account is deactivated, its password, second factor, grants and
    /// tokens are deleted, and the record (name, creation and last sign-in) stays so that audit
    /// entries still resolve. Returns the number of tokens revoked.
    pub fn remove_user(&self, name: &str, actor: &str, client: &str) -> Result<usize, String> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut u = self.user(name)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", name))?;
        if u.state == State::Removed {
            return Err(format!("User {} is removed already.", name));
        }
        let before = u.clone();
        u.state = State::Removed;
        u.hash = String::new();
        u.admin = false;
        u.admin_privileges = AdminSet::NONE;
        u.admin_hash = None;
        u.totp = None;
        u.grants.clear();
        u.ai = false;
        u.api = false;
        u.locked_until = 0;
        self.guard_last_holder(&before, &u)?;
        self.put_user(&u, actor)?;
        let mut n = 0;
        for t in self.tokens()?.into_iter().filter(|t| t.user == name && !t.revoked) {
            let mut t = t;
            t.revoked = true;
            let mut s = self.db.session();
            s.set_identity(actor, client);
            s.write(TOKENS_KS, t.id.as_bytes(), t.to_json().to_text().as_bytes()).map_err(|e| e.to_string())?;
            n += 1;
        }
        self.clear_signin_failures(name)?;
        self.acted_forget(name)?;
        self.oauth_revoke_of_user(name, "person_removed", actor)?;
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &Note::new("user.removed", format!("user removed; {} tokens revoked", n)).n("tokens", n as u64))?;
        drop(_g);
        self.disable_owned_by(name, "removed", actor, client)?;
        Ok(n)
    }

    pub fn set_password(&self, name: &str, password: &str, must_change: bool, actor: &str) -> Result<(), String> {
        if self.user(name)?.is_some_and(|u| u.service) {
            return Err(format!("{} is a service user: it has no password and never signs in. Give it a token instead.", name));
        }
        self.check_password(name, password)?;
        // The sign-in password must differ from the admin password: compared by verifying.
        if let Some(h) = self.user(name)?.and_then(|u| u.admin_hash) {
            if self.verify_password(&h, password) {
                return Err("The sign-in password must differ from the admin password. Choose another one.".into());
            }
        }
        let hash = self.hash_password(password);
        self.update_user(name, actor, |u| {
            u.hash = hash;
            u.state = if must_change { State::MustChange } else if u.state == State::MustChange { State::Active } else { u.state };
            self.note_acted(name, actor)?;
            Ok(())
        })?;
        // a password set again ends every app's sign-in as this person (it may have been copied with the old one)
        self.oauth_revoke_of_user(name, "password_reset", actor)?;
        // the after-theft checklist sees a password the person chose (a temporary one the person must change still waits)
        if !must_change {
            self.after_theft_done("passwords", name);
        }
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("credential.changed", "password changed").s("kind", "password"))
    }

    /// Sets the admin password of a person who holds the admin role. It is an Argon2id hash like
    /// the sign-in password, and must differ from it (compared by verifying the sign-in hash).
    pub fn set_admin_password(&self, name: &str, password: &str, actor: &str) -> Result<(), String> {
        self.check_password(name, password)?;
        let u = self.user(name)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", name))?;
        if !u.may_elevate() {
            return Err(format!("{} does not hold the admin role. Give it the admin role first.", name));
        }
        if self.verify_password(&u.hash, password) {
            return Err("The admin password must differ from the sign-in password. Choose another one.".into());
        }
        let hash = self.hash_password(password);
        self.update_user(name, actor, |u| {
            u.admin_hash = Some(hash);
            self.note_acted(name, actor)?;
            Ok(())
        })?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("credential.set", "admin password set").s("kind", "admin_password"))
    }

    /// Forgets the admin password (the machine-level way to recover a lost one): the person sets
    /// a new one at the next sign-in, after the sign-in password and the second factor.
    pub fn reset_admin_password(&self, name: &str, actor: &str) -> Result<(), String> {
        self.update_user(name, actor, |u| {
            if !u.may_elevate() {
                return Err(format!("{} does not hold the admin role. Give it the admin role first.", name));
            }
            u.admin_hash = None;
            self.note_acted(name, actor)?;
            Ok(())
        })?;
        self.clear_elev_failures(name)?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("credential.reset", "admin password reset; a new one is set at the next sign-in").s("kind", "admin_password"))
    }

    /// Forgets the person's second factor (a lost phone): a person who holds the admin role
    /// enrols a new one at the next sign-in. The steps already used are forgotten with it.
    pub fn reset_totp(&self, name: &str, actor: &str) -> Result<(), String> {
        self.update_user(name, actor, |u| {
            if u.totp.is_none() {
                return Err(format!("{} has no second factor to reset.", name));
            }
            u.totp = None;
            self.note_acted(name, actor)?;
            Ok(())
        })?;
        {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.put_step("signin", name, 0)?;
            self.put_step("elev", name, 0)?;
        }
        self.clear_elev_failures(name)?;
        self.oauth_revoke_of_user(name, "factor_reset", actor)?;
        // the old secret is gone: the after-theft checklist sees it done
        self.after_theft_done("factors", name);
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("credential.reset", "second factor reset; a new one is enrolled at the next sign-in").s("kind", "second_factor"))
    }

    /// Gives or takes the admin role. Taking it also forgets the admin password.
    /// Today's form (authz-b1 B10): the admin role is all twelve privileges, none takes them all.
    pub fn set_admin_role(&self, name: &str, admin: bool, actor: &str) -> Result<(), String> {
        self.set_admin_role_door(name, admin, actor, "local", "local")
    }

    /// As `set_admin_role`, saying which door the change came through (`api`, `local`, `say`) in its `admin.privileges_changed` entry.
    pub fn set_admin_role_door(&self, name: &str, admin: bool, actor: &str, client: &str, door: &str) -> Result<(), String> {
        self.set_admin_privileges(name, if admin { AdminSet::FULL } else { AdminSet::NONE }, actor, client, door, None)?;
        // the existing entry answers as it always did: its client is "local" (C27; the new privileges entry carries the request's)
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.role", if admin { "admin role given" } else { "admin role taken" }).b("admin", admin))
    }

    /// Sets the whole set of admin privileges of a person (authz-b1 B9).  The last-holder guard runs in the same step under the
    /// store's lock; an emptied set also forgets the admin password (as taking the role did).  Returns the set before and after; a
    /// change writes one `admin.privileges_changed` entry (old, new, gained, lost, door, and the kernel uid of a local change).
    pub fn set_admin_privileges(&self, name: &str, set: AdminSet, actor: &str, client: &str, door: &str, uid: Option<u32>) -> Result<(AdminSet, AdminSet), String> {
        let mut old = AdminSet::NONE;
        self.update_user(name, actor, |u| {
            if !set.is_empty() && u.service {
                return Err(format!("{} is a service user, and a service user never holds the admin role. Choose a person.", name));
            }
            old = u.admin_privileges;
            if !set.names().iter().all(|n| old.names().contains(n)) {
                self.note_acted(name, actor)?;
            }
            u.admin_privileges = set;
            u.admin = !set.is_empty();
            if set.is_empty() {
                u.admin_hash = None;
            }
            Ok(())
        })?;
        if old != set {
            self.audit_privileges_changed(name, old, set, actor, client, door, uid)?;
        }
        Ok((old, set))
    }

    /// Gives or takes `db_admin` on database `db` (authz-b2 B2-2).  Idempotent: returns false when nothing changed (no entry).  The
    /// last-holder guard is not touched (a db_admin is not `admin_grants_admin`).  One `db_admin.given` / `db_admin.taken` entry and a
    /// notice to the person.  The database's existence and the actor's rights are the caller's.
    pub fn set_db_admin(&self, name: &str, db: &str, give: bool, actor: &str, client: &str) -> Result<bool, String> {
        let mut changed = false;
        self.update_user(name, actor, |u| {
            if give && u.service {
                return Err(format!("{} is a service user, and a service user never administers a database. Choose a person.", name));
            }
            changed = if give { u.db_admin.insert(db.to_string()) } else { u.db_admin.remove(db) };
            if give && changed {
                self.note_acted(name, actor)?;
            }
            Ok(())
        })?;
        if changed {
            let (code, text) = if give { ("db_admin.given", format!("{} given db_admin on {}", name, db)) } else { ("db_admin.taken", format!("db_admin on {} taken from {}", db, name)) };
            self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &Note::new(code, text).s("db", db).s("user", name))?;
            let _ = self.credential_notice(name, &format!("db_admin on {}", db), actor);
        }
        Ok(changed)
    }

    /// The ONE function that clears a database name from every `db_admin` set (authz-b2 B2-9, F2): run before a database is dropped
    /// (when a drop door exists) and at every creation of a database, so a new database never inherits an administrator.  One
    /// `db_admin.taken` entry for each person.  Returns the people it was cleared from.
    pub fn clear_db_admin_name(&self, db: &str, actor: &str, client: &str) -> Result<Vec<String>, String> {
        let mut cleared = Vec::new();
        for u in self.users()? {
            if u.db_admin.contains(db) {
                self.update_user(&u.name, actor, |x| {
                    x.db_admin.remove(db);
                    Ok(())
                })?;
                self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, &u.name, &Note::new("db_admin.taken", format!("db_admin on {} taken from {} (the database name was cleared)", db, u.name)).s("db", db).s("user", &u.name))?;
                cleared.push(u.name.clone());
            }
        }
        Ok(cleared)
    }

    /// The step-up (authz-b2 B2-8, F1, F8, R11): a fresh second-factor code of the ACTOR for one act.  The elevation lock is looked at
    /// first (F1); a code whose step was spent already (by elevation or a step-up) is `Reused` and not counted; a wrong code counts as
    /// elevation's wrong code; a good one spends its step (kind `elev`: one code, one act).
    pub fn check_step_up(&self, name: &str, code: &str, client: &str) -> Result<(), StepUpError> {
        let internal = StepUpError::Internal;
        let Some(u) = self.user(name).map_err(internal)? else { return Err(StepUpError::Wrong) };
        let until = self.elev_lock_until(name);
        if until > 0 {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("step_up.refused", "step-up: refused (elevation is locked)").s("why", "locked"));
            return Err(StepUpError::Locked { until });
        }
        let Some(secret) = self.totp_secret(&u) else { return Err(StepUpError::Wrong) };
        let step = totp::verify_totp(&secret, audit::now_ms() / 1000, code);
        match step {
            Some(s) => {
                let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
                if self.last_step_of("elev", name) >= s {
                    drop(_g);
                    let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("step_up.refused", "step-up: refused (the code was used already)").s("why", "reused"));
                    return Err(StepUpError::Reused);
                }
                self.put_step("elev", name, s).map_err(StepUpError::Internal)?;
                drop(_g);
                self.clear_elev_failures(name).map_err(StepUpError::Internal)?;
                Ok(())
            }
            None => {
                self.elev_failed(name, client, "wrong step-up code");
                let until = self.elev_lock_until(name);
                if until > 0 {
                    return Err(StepUpError::Locked { until });
                }
                Err(StepUpError::Wrong)
            }
        }
    }

    /// The one entry of a change of an admin set (B14, C12).
    #[allow(clippy::too_many_arguments)]
    pub fn audit_privileges_changed(&self, name: &str, old: AdminSet, new: AdminSet, actor: &str, client: &str, door: &str, uid: Option<u32>) -> Result<(), String> {
        let list = |s: AdminSet| s.names().iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let gained = old.gained_by(new);
        let lost = new.gained_by(old);
        let mut note = Note::new("admin.privileges_changed", format!("admin privileges of {} changed: {} -> {}", name, old.preset_name(), new.preset_name())).list("old", &list(old)).list("new", &list(new)).list("gained", &list(gained)).list("lost", &list(lost)).s("door", door);
        if let Some(uid) = uid {
            note = note.n("uid", uid as u64);
        }
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &note)
    }

    /// Locks (or unlocks) a user by an administrator's act; unlocking also clears an automatic lock-out.
    pub fn set_locked(&self, name: &str, locked: bool, actor: &str) -> Result<(), String> {
        self.update_user(name, actor, |u| {
            if locked {
                u.state = State::Locked;
            } else {
                if u.service && u.state == State::Locked {
                    // A service user is enabled again only under an owner who is themself enabled.
                    let owner_ok = u.owner.as_deref().and_then(|o| self.user(o).ok().flatten()).is_some_and(|o| System::is_active_person(&o));
                    if !owner_ok {
                        return Err(format!("The owner of {} is locked or removed. Hand it to another person first with `wmv user owner {} PERSON`, then unlock it.", name, name));
                    }
                }
                if u.state == State::Locked {
                    u.state = State::Active;
                }
                u.locked_until = 0;
            }
            Ok(())
        })?;
        if !locked {
            self.clear_signin_failures(name)?;
            // Unlocking also clears an elevation lock (and its count).
            self.clear_elev_failures(name)?;
        }
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.locked", if locked { "user locked" } else { "user unlocked" }).b("locked", locked))?;
        if locked {
            self.disable_owned_by(name, "locked", actor, "local")?;
        }
        Ok(())
    }

    // ---- state that must survive a restart ---------------------------------------------------

    /// The last accepted time step of one kind ("signin" or "elev") for a person; none yet is zero.
    fn last_step_of(&self, kind: &str, name: &str) -> u64 {
        self.db.store().get(ks::TOTP_STEPS, &sstate::totp_key(kind, name)).ok().flatten().and_then(|v| sstate::decode_totp(&v)).unwrap_or(0)
    }

    fn put_step(&self, kind: &str, name: &str, step: u64) -> Result<(), String> {
        let mut b = store::Batch::new();
        if step == 0 {
            b.delete(ks::TOTP_STEPS, &sstate::totp_key(kind, name));
        } else {
            b.put(ks::TOTP_STEPS, &sstate::totp_key(kind, name), &sstate::encode_totp(step));
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())
    }

    /// One state record of a person: the failures in a row and the end of the lock (none is clear).
    fn lock_state(&self, space: u32, kind: LockKind, name: &str) -> Lock {
        self.db.store().get(space, name.as_bytes()).ok().flatten().and_then(|v| sstate::decode_lock(kind, &v)).unwrap_or_default()
    }

    /// Writes it, or removes the record when there is nothing to remember.  These records change on
    /// every failed sign-in: they are written through the commit path (the archive holds them), with
    /// no audit entry of their own (a failed sign-in and a lock-out are audit entries already).
    fn put_lock_state(&self, space: u32, kind: LockKind, name: &str, l: &Lock) -> Result<(), String> {
        let mut b = store::Batch::new();
        if l.is_clear() {
            if self.db.store().get(space, name.as_bytes()).map_err(|e| e.to_string())?.is_none() {
                return Ok(());
            }
            b.delete(space, name.as_bytes());
        } else {
            b.put(space, name.as_bytes(), &sstate::encode_lock(kind, l));
        }
        self.db.commit(b, &[]).map_err(|e| e.to_string())
    }

    fn signin_state(&self, name: &str) -> Lock {
        self.lock_state(ks::SIGNIN_STATE, LockKind::Signin, name)
    }

    /// Records the step of a code accepted while enrolling a second factor, so it cannot then be
    /// replayed to sign in.
    pub fn note_enrolment_step(&self, name: &str, step: u64) -> Result<(), String> {
        let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.put_step("signin", name, step)
    }

    /// (failures in a row, locked until in ms) of elevation for a person; none is (0, 0).
    fn elev_state(&self, name: &str) -> (u32, u64) {
        let l = self.lock_state(ks::ELEVATE_STATE, LockKind::Elevate, name);
        (l.failures, l.locked_until)
    }

    fn put_elev_state(&self, name: &str, count: u32, until: u64) -> Result<(), String> {
        self.put_lock_state(ks::ELEVATE_STATE, LockKind::Elevate, name, &Lock { failures: count, locked_until: until })
    }

    /// Forgets a person's failed sign-ins and ends a lock-out (`wmv user unlock`, a sign-in that succeeded).
    fn clear_signin_failures(&self, name: &str) -> Result<(), String> {
        let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.put_lock_state(ks::SIGNIN_STATE, LockKind::Signin, name, &Lock::default())
    }

    fn clear_elev_failures(&self, name: &str) -> Result<(), String> {
        let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.elev_state(name) != (0, 0) {
            self.put_elev_state(name, 0, 0)?;
        }
        Ok(())
    }

    /// A function naming the encrypted field at a position of a file of `db_name` (None: the catalog does not describe it).
    pub fn field_namer(&self, db_name: &str) -> impl Fn(&str, u32) -> Option<String> {
        let state = self.open_database(db_name).ok().flatten().map(|d| d.catalog().state());
        move |file: &str, pos: u32| state.as_ref()?.files.get(file)?.def.as_ref()?.field_at(pos).map(|f| f.name.clone())
    }

    /// Sets (replaces) a user's grant in one database; `None` removes it.
    pub fn set_grant(&self, name: &str, db_name: &str, grant: Option<Grant>, actor: &str) -> Result<(), String> {
        self.set_grant_said(name, db_name, grant, actor, &|_| false, None)
    }

    /// As `set_grant`, naming which entries are programs (the audit's `gained` / `lost` say `program` for those) and, for the word form,
    /// the sentence (`said`).
    pub fn set_grant_said(&self, name: &str, db_name: &str, grant: Option<Grant>, actor: &str, is_program: &dyn Fn(&str) -> bool, said: Option<&str>) -> Result<(), String> {
        self.set_grant_marked(name, db_name, grant, actor, is_program, said, false)
    }

    /// As `set_grant_said`; `self_widened` marks the one `grant.changed` entry `self: true` (the editor widened their own rights, W3).
    #[allow(clippy::too_many_arguments)]
    pub fn set_grant_marked(&self, name: &str, db_name: &str, grant: Option<Grant>, actor: &str, is_program: &dyn Fn(&str) -> bool, said: Option<&str>, self_widened: bool) -> Result<(), String> {
        let before = self.user(name)?.and_then(|u| self.effective_of(&u, db_name));
        let after = grant.as_ref().map(|g| self.grant_effective(g, db_name));
        let d = crate::rights::diff_named(before.as_ref(), after.as_ref(), is_program, &self.field_namer(db_name));
        let mut detail = match &grant {
            Some(g) => Note::new("grant.changed", format!("grant {} on {}", self.grant_effective(g, db_name).level.name(), db_name)).s("role", g.own_level().name()).s("db", db_name),
            None => Note::new("grant.removed", format!("grant removed on {}", db_name)).s("db", db_name),
        };
        if grant.is_some() {
            detail.params.push(("gained".into(), d.gained_json()));
            detail.params.push(("lost".into(), d.lost_json()));
            detail.params.push(("overridden_by".into(), d.overridden_json()));
        }
        if let Some(s) = said {
            detail = detail.s("said", s);
        }
        if self_widened {
            detail = detail.b("self", true);
        }
        self.update_user(name, actor, |u| {
            match grant {
                Some(g) => u.grants.insert(db_name.to_string(), g),
                None => u.grants.remove(db_name),
            };
            Ok(())
        })?;
        if self.level_in(&self.user(name)?.ok_or_else(|| format!("There is no user {}.", name))?, db_name).is_none() {
            // the person has no role in the database any more: the apps signed in as them there end
            self.oauth_revoke_of_user_in(name, db_name, "role_lost", actor)?;
        }
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &detail)
    }

    pub fn set_ai(&self, name: &str, on: bool, actor: &str) -> Result<(), String> {
        self.update_user(name, actor, |u| {
            u.ai = on;
            Ok(())
        })?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.ai", if on { "ai access on" } else { "ai access off" }).b("on", on))
    }

    /// Gives or takes the `api` flag: may the person (or service user) hold API tokens. Off as
    /// delivered; a database's `api_enabled` switch is also needed. Turning it off stops the
    /// person's existing tokens at once (they are kept, not deleted).
    pub fn set_api(&self, name: &str, on: bool, actor: &str) -> Result<(), String> {
        self.update_user(name, actor, |u| {
            u.api = on;
            Ok(())
        })?;
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("user.api", if on { "api access on" } else { "api access off" }).b("on", on))
    }

    // ---- TOTP ------------------------------------------------------------------------------

    /// The TOTP seal key of generation `gen`: the one in use or a kept one (an after-theft rotation keeps the older until every row is sealed
    /// under the new, `syskeys.rs`).
    pub(crate) fn totp_key_of(&self, gen: u32) -> Option<SecretKey> {
        if gen == self.totp_gen {
            return Some(self.totp_key.clone());
        }
        self.totp_kept.iter().find(|(g, _)| *g == gen).map(|(_, k)| k.clone())
    }

    /// A TOTP secret sealed under the key in use: generation 1 as every earlier build wrote it, a later one as `G:` + the same text, with
    /// G after the name in the associated data (s15 D6).
    fn seal_totp(&self, name: &str, secret: &[u8]) -> String {
        crate::sysseal::seal(&self.totp_key, self.totp_gen, name, secret)
    }

    /// The user's TOTP secret in the clear (for a check), None when not enrolled.
    pub fn totp_secret(&self, u: &User) -> Option<Vec<u8>> {
        crate::sysseal::open(u.totp.as_deref()?, &u.name, |g| self.totp_key_of(g))
    }

    /// Stores a TOTP secret for the user (enrolment); returns it as base32 for the authenticator.
    pub fn set_totp(&self, name: &str, secret: &[u8], actor: &str) -> Result<String, String> {
        let sealed = self.seal_totp(name, secret);
        // a second factor that replaces another is a factor reset: the apps signed in as this person end
        let replaces = self.user(name)?.is_some_and(|u| u.totp.is_some());
        self.update_user(name, actor, |u| {
            if u.service {
                return Err(format!("{} is a service user: it never signs in, so it has no second factor.", name));
            }
            u.totp = Some(sealed);
            self.note_acted(name, actor)?;
            Ok(())
        })?;
        // A new secret starts its steps again.
        {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.put_step("signin", name, 0)?;
            self.put_step("elev", name, 0)?;
        }
        if replaces {
            self.oauth_revoke_of_user(name, "factor_reset", actor)?;
        }
        // a second factor made again after an after-theft rotation started: the checklist sees it done
        self.after_theft_done("factors", name);
        self.audit_note(actor, "local", Action::PermissionChange, Outcome::Success, name, &Note::new("credential.enrolled", "second factor enrolled").s("kind", "second_factor"))?;
        Ok(totp::base32_encode(secret))
    }

    /// A fresh random secret (20 bytes, as authenticator apps expect).
    pub fn new_totp_secret() -> Vec<u8> {
        crypto::random_bytes(20)
    }

    /// A one-time password that `check_password` accepts now: 20 random characters from an alphabet without
    /// look-alikes in groups of five (dashes between), or more when the setting `password_min_length` asks for a
    /// longer password (the dashes count toward its length).
    pub fn generate_password(&self) -> String {
        let least = (self.system_num("password_min_length") as usize).min(64);
        let mut n = 20;
        while n + (n - 1) / 5 < least {
            n += 1;
        }
        System::generate_password_of(n)
    }

    /// A one-time password of `n` random characters (see `generate_password`).
    fn generate_password_of(n: usize) -> String {
        const A: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut s = String::new();
        for (i, x) in crypto::random_bytes(n).iter().enumerate() {
            if i > 0 && i % 5 == 0 {
                s.push('-');
            }
            s.push(A[(*x & 31) as usize] as char);
        }
        s
    }

    // ---- sign-in ---------------------------------------------------------------------------

    fn note_failure(&self, u: &User, client: &str) {
        // The count and the end of the lock are stored together in `SIGNIN_STATE` (a restart forgets
        // nothing).  This attempt is refused whether or not they could be stored.
        let locked = {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut l = self.signin_state(&u.name);
            let now = audit::now_ms();
            // A failure during a running lock neither counts toward the next one nor moves this one's end.
            if l.locked_until > now {
                return;
            }
            l.failures += 1;
            // Both settings are read now, at this failure: a change counts from the next one, a lock that runs keeps its end.
            let lock = l.failures as u64 >= self.system_num("lockout_failures");
            if lock {
                l.failures = 0;
                #[cfg(any(test, feature = "test-hooks"))]
                let short: Option<u64> = self.cfg.lockout_ms;
                #[cfg(not(any(test, feature = "test-hooks")))]
                let short: Option<u64> = None;
                l.locked_until = now + short.unwrap_or_else(|| self.system_num("lockout_seconds") * 1000);
            }
            let stored = self.put_lock_state(ks::SIGNIN_STATE, LockKind::Signin, &u.name, &l);
            if let Err(e) = stored {
                let _ = self.audit_note(&u.name, client, Action::SignIn, Outcome::Denied, &u.name, &Note::new("signin.refused", format!("the failure could not be stored: {}", e)).s("why", "state_not_stored"));
            }
            lock
        };
        if locked {
            let _ = self.audit_note(&u.name, client, Action::SignIn, Outcome::Denied, &u.name, &Note::new("signin.locked_out", "locked out after repeated failures"));
        }
    }

    fn check_not_locked(&self, u: &User) -> Result<(), AuthError> {
        if matches!(u.state, State::Locked | State::Removed) {
            return Err(AuthError::Locked { until: 0 });
        }
        if u.locked_until > audit::now_ms() {
            return Err(AuthError::Locked { until: u.locked_until });
        }
        Ok(())
    }

    /// Checks name and password. Every failure is an audit entry; the Nth in a row locks the
    /// user out (as delivered the fifth, for 15 minutes: the settings `lockout_failures`, `lockout_seconds`). Not told apart: unknown user and wrong password.
    pub fn authenticate(&self, name: &str, password: &str, client: &str) -> Result<User, AuthError> {
        let internal = |e: String| AuthError::Internal(e);
        let Some(u) = self.user(name).map_err(internal)? else {
            // Same work as for a known user, so timing does not reveal which names exist.
            let dummy = self.dummy_hash.get_or_init(|| self.hash_password("a password nobody has"));
            let _ = self.verify_password(dummy, password);
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("signin.refused", "unknown user").s("why", "unknown_user"));
            return Err(AuthError::Invalid);
        };
        if u.state == State::Removed {
            let dummy = self.dummy_hash.get_or_init(|| self.hash_password("a password nobody has"));
            let _ = self.verify_password(dummy, password);
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("signin.refused", "refused: the user was removed").s("why", "user_removed"));
            return Err(AuthError::Invalid);
        }
        if u.service {
            // Always, whatever the password: a service user has none and holds tokens only.
            let dummy = self.dummy_hash.get_or_init(|| self.hash_password("a password nobody has"));
            let _ = self.verify_password(dummy, password);
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("signin.refused", "refused: a service user never signs in").s("why", "service_user"));
            return Err(AuthError::Invalid);
        }
        if let Err(e) = self.check_not_locked(&u) {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("signin.refused", "refused: the user is locked").s("why", "user_locked"));
            return Err(e);
        }
        if !self.verify_password(&u.hash, password) {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("signin.refused", "wrong password").s("why", "wrong_password"));
            self.note_failure(&u, client);
            return Err(AuthError::Invalid);
        }
        Ok(u)
    }

    /// Checks the second factor. A code works once (a replay is refused); wrong codes count
    /// toward the lock-out like wrong passwords.
    pub fn check_second_factor(&self, u: &User, code: &str, client: &str) -> Result<(), AuthError> {
        self.check_not_locked(u)?;
        let Some(secret) = self.totp_secret(u) else { return Err(AuthError::Invalid) };
        let now_s = audit::now_ms() / 1000;
        let step = totp::verify_totp(&secret, now_s, code);
        let fresh = match step {
            Some(s) => {
                let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
                // Persisted before the code is accepted: a failure to store refuses it.
                self.last_step_of("signin", &u.name) < s && self.put_step("signin", &u.name, s).is_ok()
            }
            None => false,
        };
        if fresh {
            Ok(())
        } else {
            let _ = self.audit_note(&u.name, client, Action::SignIn, Outcome::Denied, &u.name, &Note::new("signin.refused", "wrong or reused second-factor code").s("why", "wrong_code"));
            self.note_failure(u, client);
            Err(AuthError::Invalid)
        }
    }

    /// A completed sign-in: clears the failure count and records the time and the audit entry.
    pub fn signed_in(&self, u: &User, client: &str) -> Result<(), String> {
        self.clear_signin_failures(&u.name).map_err(|e| format!("system database: {}", e))?;
        self.audit_note(&u.name, client, Action::SignIn, Outcome::Success, &u.name, &Note::new("signin.ok", "signed in"))?;
        self.update_user(&u.name, &u.name, |x| {
            x.last_signin = audit::now_ms();
            Ok(())
        })
        .map(|_| ())
    }

    // ---- elevation ---------------------------------------------------------------------------

    /// How long admin mode lasts once entered, in seconds (the setting `elevate_window_seconds`).
    pub fn elevate_window_seconds(&self) -> u64 {
        self.system_num("elevate_window_seconds").max(1)
    }

    fn elev_lock_until(&self, name: &str) -> u64 {
        let (_, until) = self.elev_state(name);
        if until > audit::now_ms() {
            until
        } else {
            0
        }
    }

    fn elev_failed(&self, name: &str, client: &str, why: &str) {
        let locked = {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (before, until) = self.elev_state(name);
            let now = audit::now_ms();
            if until > now {
                // A failure during a running lock neither counts toward the next one nor moves this one's end
                // (it is still audited below).
                false
            } else {
                let count = before + 1;
                // Both settings are read now, at this failure: a change counts from the next one, a lock that runs keeps its end.
                let locked = count as u64 >= self.system_num("lockout_failures");
                // Stored before the audit entry is written; a failure to store fails closed (a lock).
                #[cfg(any(test, feature = "test-hooks"))]
                let short: Option<u64> = self.cfg.elevate_lockout_ms;
                #[cfg(not(any(test, feature = "test-hooks")))]
                let short: Option<u64> = None;
                let stored = if locked { self.put_elev_state(name, 0, now + short.unwrap_or_else(|| self.system_num("lockout_seconds") * 1000)) } else { self.put_elev_state(name, count, 0) };
                locked || stored.is_err()
            }
        };
        let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("elevate.refused", format!("elevated: refused ({})", why)).s("why", "wrong_credentials"));
        if locked {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("elevate.locked_out", "elevated: elevation locked after repeated failures"));
        }
    }

    /// Checks an elevation: the admin password AND a second-factor code, from a person who holds
    /// the admin role. Both are always checked (so the answer does not say which was wrong). As delivered five
    /// failures in a row lock elevation for 15 minutes (the settings `lockout_failures`, `lockout_seconds`), apart from the sign-in lock-out. A code
    /// works once. Every refusal is an audit entry; the success is audited by the caller (the
    /// API), which owns the session. Returns the person's record.
    pub fn check_elevation(&self, name: &str, admin_password: &str, code: &str, client: &str) -> Result<User, ElevateError> {
        let internal = ElevateError::Internal;
        let Some(u) = self.user(name).map_err(internal)? else { return Err(ElevateError::NotAdmin) };
        if !u.may_elevate() || matches!(u.state, State::Removed | State::Locked) {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("elevate.refused", "elevated: refused (does not hold the admin role)").s("why", "not_admin"));
            return Err(ElevateError::NotAdmin);
        }
        let until = self.elev_lock_until(name);
        if until > 0 {
            let _ = self.audit_note(name, client, Action::SignIn, Outcome::Denied, name, &Note::new("elevate.refused", "elevated: refused (elevation is locked)").s("why", "locked"));
            return Err(ElevateError::Locked { until });
        }
        let Some(hash) = u.admin_hash.clone() else { return Err(ElevateError::NoAdminPassword) };
        let Some(secret) = self.totp_secret(&u) else { return Err(ElevateError::NoSecondFactor) };
        let pw_ok = self.verify_password(&hash, admin_password);
        let step = totp::verify_totp(&secret, audit::now_ms() / 1000, code);
        // The step is persisted, so a code accepted before a restart is refused after it.
        let accepted = match step {
            Some(s) if pw_ok => {
                let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.last_step_of("elev", name) < s && self.put_step("elev", name, s).is_ok()
            }
            _ => false,
        };
        if accepted {
            self.clear_elev_failures(name).map_err(internal)?;
            Ok(u)
        } else {
            self.elev_failed(name, client, "wrong admin password or code");
            let until = self.elev_lock_until(name);
            if until > 0 {
                return Err(ElevateError::Locked { until });
            }
            Err(ElevateError::Invalid)
        }
    }

    // ---- tokens ----------------------------------------------------------------------------

    /// The keyed hash of a token (or an OAuth value) under the token key in use.
    pub(crate) fn token_hash(&self, secret: &str) -> String {
        crypto::to_hex(&crypto::keyed_hash(&self.token_key, secret.as_bytes()))
    }

    /// The keyed hash under the token key of generation `gen` (the one in use or a kept one); None when no such key is held.
    pub(crate) fn token_hash_of_gen(&self, gen: u32, secret: &str) -> Option<String> {
        if gen == self.token_gen {
            return Some(self.token_hash(secret));
        }
        let kept = self.token_kept.read().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|(g, _)| *g == gen).map(|(_, k)| crypto::to_hex(&crypto::keyed_hash(k, secret.as_bytes())))
    }

    pub fn token(&self, id: &str) -> Result<Option<Token>, String> {
        match self.db.store().get(TOKENS_KS, id.as_bytes()).map_err(|e| e.to_string())? {
            None => Ok(None),
            Some(v) => parse_token(&v, self.cfg.repair).map(Some),
        }
    }

    pub fn tokens(&self) -> Result<Vec<Token>, String> {
        let rows = self.db.store().range(TOKENS_KS, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())?;
        rows.iter().map(|(_, v)| parse_token(v, self.cfg.repair)).collect()
    }

    /// How many tokens `user` holds that can still be used (not revoked, not past their end).
    pub fn live_tokens(&self, user: &str) -> usize {
        let now = audit::now_ms();
        self.tokens().map(|v| v.iter().filter(|t| t.user == user && !t.revoked && t.expires > now).count()).unwrap_or(0)
    }

    /// Makes a token for `user` in one database, with a role no higher than the user's own
    /// there (so never above developer: a token never carries admin rights). Returns the record
    /// and the token text, which is not stored and cannot be shown again.
    /// `scopes` are what the token may do (`read` is always added; see `model::SCOPES`).
    #[allow(clippy::too_many_arguments)]
    pub fn create_token(&self, user: &str, db_name: &str, role: Level, scopes: &[String], name: &str, expires_ms: u64, actor: &str, client: &str) -> Result<(Token, String), String> {
        let scopes = crate::model::normalise_scopes(scopes)?;
        let u = self.user(user)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", user))?;
        if u.state == State::Removed {
            return Err(format!("User {} was removed. Choose another user.", user));
        }
        let own = self.level_in(&u, db_name).ok_or_else(|| format!("{} has no access to database {}. Grant it a role there first.", user, db_name))?;
        self.token_gate(&u, db_name).map_err(|r| r.detail.to_string())?;
        if self.live_tokens(user) >= limits::TOKENS_PER_PERSON {
            return Err(format!("{} already holds {} tokens. Revoke one first.", user, limits::TOKENS_PER_PERSON));
        }
        let max = u.max_token_days();
        if expires_ms > audit::now_ms() + max * 86_400_000 + 60_000 {
            return Err(format!("A token of {} lasts at most {} days. Ask for fewer days.", user, max));
        }
        if role > own {
            return Err(format!("A token's role may not be higher than the holder's own in {} ({}), and a token is never admin. Ask for a lower role.", db_name, own.name()));
        }
        let id = crypto::to_hex(&crypto::random_bytes(6));
        let secret = totp::b64_encode(&crypto::random_bytes(32));
        let t = Token {
            id: id.clone(),
            name: name.to_string(),
            user: user.to_string(),
            db: db_name.to_string(),
            role,
            created: audit::now_ms(),
            expires: expires_ms,
            revoked: false,
            hash: self.token_hash(&secret),
            key_gen: self.token_gen,
            scopes,
            oauth: None,
        };
        let mut s = self.db.session();
        s.set_identity(actor, client);
        s.write(TOKENS_KS, id.as_bytes(), t.to_json().to_text().as_bytes()).map_err(|e| e.to_string())?;
        let note = Note::new("token.created", format!("token created for {} on {} as {} with scopes {}", user, db_name, role.name(), t.scopes.join(","))).s("user", user).s("db", db_name).s("role", role.name()).s("scopes", &t.scopes.join(","));
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, &id, &note)?;
        Ok((t, format!("wmv_{}_{}", id, secret)))
    }

    /// Whether a token of `u` in `db_name` may be made and used: the user's `api` flag and the
    /// database's `api_enabled` switch must both be on, and a service user must not be disabled.
    /// Checked when a token is made and at every request that carries one, so turning either off
    /// stops existing tokens at once (they are not deleted) and turning it on again restores them.
    pub fn token_gate(&self, u: &User, db_name: &str) -> Result<(), TokenRefusal> {
        if u.service && matches!(u.state, State::Locked | State::Removed) {
            return Err(TokenRefusal { code: "token.service_disabled", detail: "This service user is disabled because its owner was locked or removed. An administrator hands it to another owner and unlocks it." });
        }
        if !u.api {
            return Err(TokenRefusal { code: "token.api_off", detail: "This user's api flag is off. An administrator turns it on first; the database's api_enabled switch is also needed." });
        }
        if !self.api_enabled(db_name) {
            return Err(TokenRefusal { code: "token.api_disabled", detail: "API tokens are off in this database. An administrator turns on its api_enabled setting first." });
        }
        Ok(())
    }

    /// The token a presented text stands for, when it is genuine, not revoked and not expired.
    pub fn token_from_text(&self, text: &str) -> Option<Token> {
        // `wmv_` is an ordinary token, `wmva_` an access token an app got by signing a person in: each prefix names its own kind of row.
        // The old prefixes `tfmd_` and `tfmda_` (from before the rename) are still accepted: the token is found by its id and hash.
        let (rest, oauth) = match text.strip_prefix("wmv_").or_else(|| text.strip_prefix("tfmd_")) {
            Some(r) => (r, false),
            None => (text.strip_prefix("wmva_").or_else(|| text.strip_prefix("tfmda_"))?, true),
        };
        let (id, secret) = rest.split_once('_')?;
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut t = self.token(id).ok()??;
        // checked under the key the row names (an after-theft rotation keeps the older token key until no token names it)
        let hash = self.token_hash_of_gen(t.key_gen, secret)?;
        if t.oauth.is_some() != oauth || !crypto::ct_eq(t.hash.as_bytes(), hash.as_bytes()) || t.revoked || t.expires <= audit::now_ms() {
            return None;
        }
        // a hit under an older key is hashed again under the key in use, so the older key can go (best effort: the next use tries again)
        if t.key_gen != self.token_gen {
            let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut again = t.clone();
            again.hash = self.token_hash(secret);
            again.key_gen = self.token_gen;
            if self.token(id).ok().flatten().is_some_and(|now| now.hash == t.hash && now.key_gen == t.key_gen) {
                let mut s = self.db.session();
                s.set_identity("wmv (token key)", "local");
                if s.write(TOKENS_KS, id.as_bytes(), again.to_json().to_text().as_bytes()).is_ok() {
                    t = again;
                }
            }
        }
        Some(t)
    }

    pub fn revoke_token(&self, id: &str, actor: &str, client: &str) -> Result<(), String> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = self.token(id)?.ok_or_else(|| format!("There is no token {}.", id))?;
        t.revoked = true;
        let mut s = self.db.session();
        s.set_identity(actor, client);
        s.write(TOKENS_KS, id.as_bytes(), t.to_json().to_text().as_bytes()).map_err(|e| e.to_string())?;
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, id, &Note::new("token.revoked", "token revoked"))
    }

    // ---- what a caller may do --------------------------------------------------------------

    /// The user's role in a database: the grant's role. The admin role is not a database role:
    /// holding it gives nothing here, even elevated.
    ///
    /// The EFFECTIVE level (authz-a X11): the highest of the grant's own level and the level of every named role held.  Every reader of
    /// "what level is this person" asks this; the grant's own level (`Grant::own_level`) is only a part of it.
    pub fn level_in(&self, u: &User, db_name: &str) -> Option<Level> {
        u.grants.get(db_name).map(|g| if g.held_roles().is_empty() { g.own_level() } else { self.grant_effective(g, db_name).level })
    }

    /// The caller's standing in a database, or None (no access, or the user is locked). A token
    /// narrows the user: the lower of the two roles, and only its own database. `elevated` is
    /// true only for a cookie session in admin mode (a token is never elevated).
    pub fn principal(&self, u: &User, db_name: &str, token: Option<&Token>, elevated: bool) -> Option<Principal> {
        // An app's token ignores the automatic lock-out after wrong passwords (anyone who knows a name could cause it, and it must not
        // sign a person out of their apps); an administrator's lock and a removed person still stop it.
        let locked = if token.is_some_and(|t| t.oauth.is_some()) { matches!(u.state, State::Locked | State::Removed) } else { self.check_not_locked(u).is_err() };
        if locked {
            return None;
        }
        let g = u.grants.get(db_name)?;
        let eff = self.grant_effective(g, db_name);
        let mut level = eff.level;
        if let Some(t) = token {
            if t.db != db_name {
                return None;
            }
            level = level.min(t.role);
        }
        let g = Some(g);
        Some(Principal {
            user: u.name.clone(),
            level,
            parts: eff.parts.into_iter().map(|(_, p, _)| p).collect(),
            decrypt: g.map(|g| g.decrypt.clone()).unwrap_or_default(),
            token: token.map(|t| t.id.clone()),
            ai: u.ai,
            os: g.is_some_and(|g| g.os),
            elevated: elevated && token.is_none() && u.admin,
            privs: if elevated && token.is_none() { u.admin_privileges } else { AdminSet::NONE },
            db_admin: elevated && token.is_none() && u.db_admin.contains(db_name),
            promote: g.is_some_and(|g| g.promote),
            raw_read: self.users_read_raw(db_name),
        })
    }

    /// An elevated admin's standing for the administration of one database (audit, approvals,
    /// file settings, break glass): developer-level, never narrowed, with no file or field
    /// rights of the person's own. Used only on the admin routes; a person's data access is
    /// whatever their grant gives.
    pub fn admin_principal(&self, u: &User, db_name: &str) -> Principal {
        Principal {
            user: u.name.clone(),
            level: Level::Developer,
            parts: vec![crate::model::Part::everything()],
            decrypt: u.grants.get(db_name).map(|g| g.decrypt.clone()).unwrap_or_default(),
            token: None,
            ai: u.ai,
            os: false,
            elevated: true,
            // the LIVE set (authz-b1 W2): the inner checks of an admin route bind on it
            privs: u.admin_privileges,
            db_admin: u.db_admin.contains(db_name),
            promote: false,
            raw_read: self.users_read_raw(db_name),
        }
    }

    /// The per-database setting that lets users (not only developers) READ raw records through
    /// the record GET and query endpoints, under their grants. Off as delivered.
    pub fn users_read_raw(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "users_read_raw")
    }

    pub fn set_users_read_raw(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "users_read_raw", on, actor, client)
    }

    /// A per-database on/off setting, off as delivered: read from the database's own settings record
    /// (a database that is not there, or whose record does not read, has every switch off).
    fn db_flag(&self, db_name: &str, key: &str) -> bool {
        self.db_value(db_name, key).as_bool().unwrap_or(false)
    }

    /// The database's jobs are paused (`jobs_paused`): a restored database starts so.
    pub fn jobs_paused(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "jobs_paused")
    }

    fn set_db_flag(&self, db_name: &str, key: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_setting_value(db_name, key, Value::Bool(on), actor, client).map(|_| ())
    }

    /// Developers may promote a candidate deployment to live (off as delivered: promotion is an
    /// elevated admin's act). Changed only by an elevated admin, audited.
    pub fn developers_promote(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "developers_promote")
    }

    pub fn set_developers_promote(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "developers_promote", on, actor, client)
    }

    /// Published apps are served in this database (off as delivered; the routes come with the apps).
    pub fn apps_enabled(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "apps_enabled")
    }

    pub fn set_apps_enabled(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "apps_enabled", on, actor, client)
    }

    /// AI agents (the MCP door) may work in this database (off as delivered; E6a). Changed only
    /// by an elevated admin or local administration, audited. A person's own `ai` flag is also
    /// needed (`set_ai`).
    pub fn ai_enabled(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "ai_enabled")
    }

    pub fn set_ai_enabled(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "ai_enabled", on, actor, client)
    }

    /// API tokens may be made and used in this database (off as delivered). Changed only by an
    /// elevated admin or local administration, audited. A person's own `api` flag is also needed
    /// (`set_api`). Turning it off stops every token of the database at once; they are kept.
    pub fn api_enabled(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "api_enabled")
    }

    pub fn set_api_enabled(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "api_enabled", on, actor, client)
    }

    /// Every app of the database is withdrawn for a maintenance window.
    pub fn apps_paused(&self, db_name: &str) -> bool {
        self.db_flag(db_name, "apps_paused")
    }

    pub fn set_apps_paused(&self, db_name: &str, on: bool, actor: &str, client: &str) -> Result<(), String> {
        self.set_db_flag(db_name, "apps_paused", on, actor, client)
    }

    /// How many deployment versions are kept besides the live one (delivered 10, 1 to 1000).
    pub fn deployments_keep(&self) -> u64 {
        self.system_num("deployments_keep")
    }

    pub fn set_deployments_keep(&self, n: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("deployments_keep", Value::Num(n), actor, client).map(|_| ())
    }

    /// How many days the undo record of a bulk update is kept (delivered 7, 1 to 365).
    pub fn bulk_undo_days(&self) -> u64 {
        self.system_num("bulk_undo_days")
    }

    pub fn set_bulk_undo_days(&self, n: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("bulk_undo_days", Value::Num(n), actor, client).map(|_| ())
    }

    /// The most records one bulk update may select (delivered 100000).
    pub fn bulk_max_records(&self) -> u64 {
        self.system_num("bulk_max_records")
    }

    pub fn set_bulk_max_records(&self, n: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("bulk_max_records", Value::Num(n), actor, client).map(|_| ())
    }

    /// How many records a table counts exactly before it says "more than" (delivered 100000, 100 to 1000000):
    /// above it a table is in keyset mode and a sorted answer is not held.
    pub fn table_count_cap(&self) -> u64 {
        self.system_num("table_count_cap")
    }

    pub fn set_table_count_cap(&self, n: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("table_count_cap", Value::Num(n), actor, client).map(|_| ())
    }

    /// The fewest rows a total may cover before a user is shown it (delivered 5, 1 to 1000): below it the
    /// total is withheld, so a total is no small-count oracle.  Developers and administrators see all.
    pub fn table_min_count(&self) -> u64 {
        self.system_num("table_min_count")
    }

    /// The most files one same-key set may join (delivered 16, 2 to 64): a catalog change that declares a set reads it.
    pub fn same_key_members(&self) -> u64 {
        self.system_num("same_key_members")
    }

    pub fn set_table_min_count(&self, n: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("table_min_count", Value::Num(n), actor, client).map(|_| ())
    }

    /// The numbers the data health makes its levels from (the seven system settings, and the record limit `http_max_body` sets, held to
    /// the engine's largest value): what the Data model page, `GET /dbs/{db}/catalog/health` and `wmv catalog check --health` use.
    pub fn health_levels(&self) -> db::health::Levels {
        db::health::Levels {
            notice_rows: self.system_num("group_notice_rows"),
            notice_bytes: self.system_num("group_notice_bytes"),
            warning_rows: self.system_num("group_warning_rows"),
            warning_bytes: self.system_num("group_warning_bytes"),
            serious_share: self.system_num("group_serious_share"),
            sample: self.system_num("health_sample"),
            window_days: self.system_num("health_window_days"),
            record_limit: self.system_num("http_max_body").min(1_000_000_000),
        }
    }

    /// Sets how long admin mode lasts, in seconds (the setting `elevate_window_seconds`).
    pub fn set_elevate_window(&self, seconds: u64, actor: &str, client: &str) -> Result<(), String> {
        self.set_system_setting_value("elevate_window_seconds", Value::Num(seconds), actor, client).map(|_| ())
    }

    // ---- settings --------------------------------------------------------------------------
    //
    // The registry (`settings`) says what every setting is.  The system's overrides are ONE record in
    // `SYS_SETTINGS`; each database's are ONE record in `DB_SETTINGS` of that database.  A name that is
    // not in the registry, a value that does not parse and a value out of range are refused - there is
    // no silent default - and every change is ONE audit entry with the old and the new value (or
    // `(secret changed)` for a setting whose value the registry keeps out of the audit).

    /// The system's settings record: the values that differ from the delivered ones.  Err when the
    /// record does not read (a damaged record is told, never taken for the delivered values).
    pub fn system_overrides(&self) -> Result<Overrides, String> {
        match self.db.store().get(ks::SYS_SETTINGS, settings::KEY).map_err(|e| e.to_string())? {
            None => Ok(Overrides::new()),
            Some(v) => Overrides::decode(Scope::System, &v),
        }
    }

    /// The value of a system setting now: its override, else the delivered one.  The settings that
    /// run the server read this at every use; a record that does not read gives the delivered value
    /// here, and `wmv settings list` says the record is damaged.
    pub fn system_value(&self, name: &str) -> Value {
        let def = settings::find(name).filter(|d| d.scope == Scope::System).unwrap_or_else(|| panic!("{} is not a system setting of the registry", name));
        if def.is_by_profile() {
            return self.effective(def).value;
        }
        self.system_overrides().map(|o| o.value(def)).unwrap_or_else(|_| def.default_value())
    }

    /// The profile record, read (names table R1): absent is `standard`; damaged, or naming a profile this build does not know,
    /// reads as `regulated`.  A store that cannot be read is damaged too (fail closed).
    pub fn profile_state(&self) -> settings::ProfileState {
        match self.db.store().get(ks::SYS_SETTINGS, settings::PROFILE_KEY) {
            Ok(v) => settings::ProfileState::decode(v.as_deref()),
            Err(e) => settings::ProfileState::Damaged(e.to_string()),
        }
    }

    /// The effective value of a system setting (names table R5, H13): the explicit value if one is stored, else the current
    /// column's value; then held to the column's bound.  A damaged settings record gives the column's values (no explicit ones).
    pub fn effective(&self, def: &settings::Def) -> settings::Effective {
        let stored = self.system_overrides().ok().and_then(|o| o.stored(def));
        settings::effective(def, stored, self.profile_state().column())
    }

    /// R6's bound check, ONE function for every writer: Some(the refusal's sentence) when `v` is beyond the current column's bound.
    pub fn bound_refusal(&self, def: &settings::Def, v: &Value) -> Option<String> {
        if !def.is_by_profile() {
            return None;
        }
        let st = self.profile_state();
        settings::bound_refusal(def, st.column(), st.is_damaged(), v)
    }

    /// A numeric system setting.
    pub fn system_num(&self, name: &str) -> u64 {
        self.system_value(name).as_u64().unwrap_or(0)
    }

    /// Sets a system setting from the text a person typed.  Err names what is wrong (an unknown name
    /// with the nearest, a value that does not parse, a value out of range).  Ok(None): it was that
    /// value already, nothing was written.
    pub fn set_system_setting(&self, name: &str, text: &str, actor: &str, client: &str) -> Result<Option<Change>, String> {
        let def = settings::lookup(Scope::System, name)?;
        self.set_system_setting_value(def.name, def.parse(text)?, actor, client)
    }

    /// Sets a system setting to `v` (checked again against the registry).  The delivered value
    /// removes the override.
    pub fn set_system_setting_value(&self, name: &str, v: Value, actor: &str, client: &str) -> Result<Option<Change>, String> {
        let def = settings::lookup(Scope::System, name)?;
        let v = def.parse(&v.to_text())?;
        if def.name == "backup_scope" {
            self.check_backup_scope(v.as_text().unwrap_or("all"))?;
        }
        // off-site copies: only a folder made ready here, with the recovery key proven kept (turning it off is always allowed)
        if def.name == "backup_offsite_folder" && self.system_overrides()?.value(def) != v {
            self.offsite_check_setting(v.as_text().unwrap_or(""))?;
        }
        // open backups are set at the machine's terminal and nowhere else (backup design 5a)
        // the kit level `open` IS open backups: the same refusal, the same terminal (names table 130')
        if (def.name == "backup_security" || def.name == "backup_kit_proof") && v.as_text() == Some("open") && self.system_overrides()?.value(def).as_text() != Some("open") {
            return Err(crate::backups::OPEN_REFUSED.to_string());
        }
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        // names table R6: a by-profile setting is held to its column's bound by every writer (the one check), UNDER the lock: a
        // profile change cannot slip between the check and the write
        if let Some(m) = self.bound_refusal(def, &v) {
            return Err(m);
        }
        let mut o = self.system_overrides()?;
        if def.is_by_profile() {
            // R5 / P1D-1: the "already that value" test is on the STORED state: a pin over none is a change
            let old_stored = o.stored(def);
            if old_stored.as_ref() == Some(&v) {
                return Ok(None);
            }
            let col = self.profile_state().column();
            let (old, new) = (settings::effective(def, old_stored, col), settings::effective(def, Some(v.clone()), col));
            o.set(def, v);
            let change = Change::by_profile(def, old.value, old.set, new.value, true);
            let entry = System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, def.name, &change_note(&change).to_json().to_text());
            self.commit_sys_overrides(&o, &[entry])?;
            return Ok(Some(change));
        }
        let old = o.value(def);
        if old == v {
            return Ok(None);
        }
        // signing in for apps is built on the address people reach WebMV at: it is never on without one
        let url_of = |o: &Overrides| o.value(settings::find("public_url").expect("registry")).as_text().unwrap_or("").to_string();
        let on_of = |o: &Overrides| o.value(settings::find("oauth_enabled").expect("registry")).as_bool().unwrap_or(false);
        if def.name == "oauth_enabled" && v.as_bool() == Some(true) && url_of(&o).is_empty() {
            return Err("Signing in for apps needs the address people reach WebMV at. Set public_url first (for example `wmv settings set public_url https://wmv.example.com`), then turn oauth_enabled on.".to_string());
        }
        if def.name == "public_url" && v.as_text() == Some("") && on_of(&o) {
            return Err("public_url cannot be emptied while oauth_enabled is on: it is the issuer of every sign-in for apps. Turn oauth_enabled off first.".to_string());
        }
        o.set(def, v.clone());
        // the kit level `open` and `backup_security open` never disagree (names table 130')
        if let (Ok(kdef), Ok(sdef)) = (settings::lookup(Scope::System, "backup_kit_proof"), settings::lookup(Scope::System, "backup_security")) {
            if def.name == "backup_security" && v.as_text() == Some("sealed") && o.value(kdef).as_text() == Some("open") {
                o.set(kdef, Value::Text("stick".to_string()));
            }
            if def.name == "backup_kit_proof" && v.as_text() != Some("open") && o.value(sdef).as_text() == Some("open") {
                o.set(sdef, Value::Text("sealed".to_string()));
            }
        }
        let change = Change::new(Scope::System, None, def, old, v);
        let entry = System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, def.name, &change_note(&change).to_json().to_text());
        self.commit_sys_overrides(&o, &[entry])?;
        // `required` loosened to `self` (the local command line only, R14): every usable holder is told
        if def.name == "rights.second_person" && change.new.as_text() == Some("self") {
            for h in self.usable_holders().unwrap_or_default() {
                let _ = self.credential_notice(&h, "rights.second_person was set to self", actor);
            }
        }
        Ok(Some(change))
    }

    /// True while `rights.second_person` is `required` (authz-b2 B2-12): nobody widens their own rights.
    pub fn second_person_required(&self) -> bool {
        self.system_value("rights.second_person").as_text() == Some("required")
    }

    /// Removes the explicit value of a by-profile system setting: it follows the profile again (names table R6, C-16).  Ok(None):
    /// nothing was stored, nothing changed (no line, no audit).  Err for a setting that is not by profile.
    pub fn reset_system_setting(&self, name: &str, actor: &str, client: &str) -> Result<Option<Change>, String> {
        let def = settings::lookup(Scope::System, name)?;
        if !def.is_by_profile() {
            return Err(format!("{} is not a setting that follows the profile: set it to a value", def.name));
        }
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut o = self.system_overrides()?;
        let Some(old_stored) = o.stored(def) else { return Ok(None) };
        let col = self.profile_state().column();
        let (old, new) = (settings::effective(def, Some(old_stored), col), settings::effective(def, None, col));
        o.remove(def.name);
        let change = Change::by_profile(def, old.value, true, new.value, false);
        let entry = System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, def.name, &change_note(&change).to_json().to_text());
        self.commit_sys_overrides(&o, &[entry])?;
        Ok(Some(change))
    }

    /// Writes the system's settings record (removing it when it is empty), with the audit entries of the change.
    pub(crate) fn commit_sys_overrides(&self, o: &Overrides, entries: &[Entry]) -> Result<(), String> {
        let mut b = store::Batch::new();
        if o.is_empty() {
            b.delete(ks::SYS_SETTINGS, settings::KEY);
        } else {
            b.put(ks::SYS_SETTINGS, settings::KEY, &o.encode(Scope::System));
        }
        self.db.commit(b, entries).map_err(|e| format!("system database: {}", e))
    }

    /// Several system settings at once, from the helper (its own audit entry says what changed).
    pub(crate) fn update_system_overrides(&self, f: impl FnOnce(&mut Overrides) -> Result<(), String>) -> Result<(), String> {
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut o = self.system_overrides()?;
        let before = o.clone();
        f(&mut o)?;
        // R6: the one bound check holds for this writer too - for the values THIS change makes differ from before only (a stored value
        // the change leaves alone is no business of it: a damaged profile record must not block an unrelated change)
        for def in settings::defs(Scope::System).filter(|d| d.is_by_profile()) {
            let v = o.stored(def);
            if v == before.stored(def) {
                continue;
            }
            if let Some(v) = v {
                if let Some(m) = self.bound_refusal(def, &v) {
                    return Err(m);
                }
            }
        }
        self.commit_sys_overrides(&o, &[])
    }

    /// The names of the databases in the data directory (the system database excluded).
    pub fn database_names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".wmv")).map(str::to_string))
                    .filter(|n| n != crate::SYSTEM_NAME && crate::valid_name(n))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// The database `name`, opened on first use and kept: THE opener (the API's `Databases` uses it
    /// too), so what this system reads of a database's settings is the open database the API has.  A
    /// database in storage format 1 is moved by this open, and the switches the system database held
    /// for it are released.  None when there is no such database.
    pub fn open_database(&self, name: &str) -> Result<Option<Database>, String> {
        if name == crate::SYSTEM_NAME || !crate::valid_name(name) {
            return Ok(None);
        }
        let base = self.dir.join(name);
        let mut m = self.dbs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = m.get(name) {
            if d.is_current() {
                return Ok(Some(d.clone()));
            }
            m.remove(name);
        }
        if !db::Paths::of(&base).data.exists() {
            return Ok(None);
        }
        let d = Database::open(&base, &self.master).map_err(|e| format!("database {}: {}", name, e))?;
        m.insert(name.to_string(), d.clone());
        drop(m);
        // a swap this open found interrupted (and finished or undid) is told in the system audit
        self.audit_recovered_swaps("system", "local");
        // it is in the current storage format now: the old switches held for it have been taken
        self.release_held(name);
        Ok(Some(d))
    }

    /// A database's settings record (empty for a database that has none).
    pub fn db_overrides(&self, db_name: &str) -> Result<Overrides, String> {
        // A swap (a rekey's, a restore's) closes the old handle a moment before the new lock file makes the registry open the database
        // again: a read in that moment would say "the handle is closed", and a switch read as the delivered value (every one off) answers a
        // closed gate it is not.  The read waits for the swap (a few milliseconds; at most five seconds) and is made on the new handle.
        let mut waited = 0;
        loop {
            let d = self.open_database(db_name)?.ok_or_else(|| format!("There is no database {}. Name an existing one.", db_name))?;
            match read_db_overrides(&d) {
                Err(e) if waited < 200 && e.contains("the handle is closed") => {
                    waited += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                r => return r,
            }
        }
    }

    /// The value of a database setting now: its override, else the delivered one.  A database that
    /// is not there, or whose record does not read, has the delivered value (every switch off).
    pub fn db_value(&self, db_name: &str, name: &str) -> Value {
        let def = settings::find(name).filter(|d| d.scope == Scope::Database).unwrap_or_else(|| panic!("{} is not a database setting of the registry", name));
        self.db_overrides(db_name).map(|o| o.value(def)).unwrap_or_else(|_| def.default_value())
    }

    /// Sets a database setting from the text a person typed (see `set_system_setting`).
    pub fn set_db_setting(&self, db_name: &str, name: &str, text: &str, actor: &str, client: &str) -> Result<Option<Change>, String> {
        let def = settings::lookup(Scope::Database, name)?;
        self.set_db_setting_value(db_name, def.name, def.parse(text)?, actor, client)
    }

    /// Sets a database setting to `v`.  The record is in the database itself, so it travels with it in
    /// a backup.  The time zone goes through the catalog (it is a catalog change: other processes
    /// reload the catalog).  The helper's settings must stay consistent with each other.
    pub fn set_db_setting_value(&self, db_name: &str, name: &str, v: Value, actor: &str, client: &str) -> Result<Option<Change>, String> {
        let def = settings::lookup(Scope::Database, name)?;
        let v = def.parse(&v.to_text())?;
        let d = self.open_database(db_name)?.ok_or_else(|| format!("There is no database {}. Name an existing one.", db_name))?;
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut o = read_db_overrides(&d)?;
        let old = o.value(def);
        if old == v {
            return Ok(None);
        }
        o.set(def, v.clone());
        if def.name.starts_with("helper_") {
            self.check_helper_settings(&o)?;
        }
        if def.name == "time_zone" {
            let op = jx::obj(vec![("op", jx::s("timezone")), ("value", jx::s(v.as_text().unwrap_or("UTC")))]);
            d.catalog().apply(actor, client, &op).map_err(|e| e.to_string())?;
        } else {
            self.write_db_overrides(&d, &o)?;
        }
        let change = Change::new(Scope::Database, Some(db_name), def, old, v);
        self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, db_name, &change_note(&change))?;
        Ok(Some(change))
    }

    /// The helper's settings of one database hold together: it is on only with a provider that exists,
    /// and what is allowed outside this machine is allowed for the provider that is named.
    pub(crate) fn check_helper_settings(&self, o: &Overrides) -> Result<(), String> {
        let text = |n: &str| o.value(settings::find(n).expect("in the registry")).as_text().unwrap_or("").to_string();
        let (provider, allow) = (text("helper_provider"), text("helper_allow_outside"));
        let enabled = o.value(settings::find("helper_enabled").expect("in the registry")).as_bool().unwrap_or(false);
        if !provider.is_empty() && self.ai_provider(&provider).is_none() {
            return Err(format!("There is no AI provider {}. Add it first.", provider));
        }
        if enabled && provider.is_empty() {
            return Err("The helper needs a provider. Name one for this database (helper_provider) first.".to_string());
        }
        if !allow.is_empty() && allow != provider {
            return Err("The helper_allow_outside setting names the provider that helper_provider names. Set helper_provider first, and set helper_allow_outside again when the provider changes.".to_string());
        }
        Ok(())
    }

    /// Writes a database's settings record (removing it when it is empty), through the commit path.
    pub(crate) fn write_db_overrides(&self, d: &Database, o: &Overrides) -> Result<(), String> {
        let mut b = store::Batch::new();
        if o.is_empty() {
            b.delete(ks::DB_SETTINGS, settings::KEY);
        } else {
            b.put(ks::DB_SETTINGS, settings::KEY, &o.encode(Scope::Database));
        }
        d.commit(b, &[]).map_err(|e| format!("database {}: {}", d.name(), e))
    }

    /// Several of a database's settings at once, from the helper (its own audit entry says what changed).
    pub(crate) fn update_db_overrides(&self, db_name: &str, f: impl FnOnce(&mut Overrides) -> Result<(), String>) -> Result<(), String> {
        let d = self.open_database(db_name)?.ok_or_else(|| format!("There is no database {}. Name an existing one.", db_name))?;
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut o = read_db_overrides(&d)?;
        f(&mut o)?;
        self.write_db_overrides(&d, &o)
    }

    // ---- the old switches the system database holds for a database that has not moved ----------

    /// Removes the holding record of `db_name` (its old switches), once that database has moved.
    fn release_held(&self, db_name: &str) {
        let held = self.db.store().get(ks::SETTINGS_HOLDING, db_name.as_bytes()).ok().flatten();
        if held.is_none() {
            return;
        }
        let mut b = store::Batch::new();
        b.delete(ks::SETTINGS_HOLDING, db_name.as_bytes());
        let note = Note::new("settings.held_released", format!("the old switches held for {} are released: it has moved to storage format 2 and took its own", db_name)).s("db", db_name);
        let entry = System::event_entry("system", "local", Action::KeyEvent, Outcome::Success, db_name, &note.to_json().to_text());
        let _ = self.db.commit(b, &[entry]);
    }

    /// Releases the holding record of every database that reports storage format 2 now (a database
    /// that is absent, or not moved yet, keeps its record until it has moved).
    fn release_moved_holdings(&self) {
        let Ok(rows) = self.db.store().range(ks::SETTINGS_HOLDING, None, None, store::Direction::Forward, None) else { return };
        for (k, _) in rows {
            let Ok(name) = String::from_utf8(k) else { continue };
            if matches!(db::migrate::format_of(&self.dir.join(&name), &self.master), Ok(Some(f)) if f >= store::FORMAT_SETTINGS_MOVED) {
                self.release_held(&name);
            }
        }
    }

    /// The databases whose old switches the system database still holds (they have not moved yet).
    pub fn held_databases(&self) -> Vec<String> {
        let rows = self.db.store().range(ks::SETTINGS_HOLDING, None, None, store::Direction::Forward, None).unwrap_or_default();
        rows.into_iter().filter_map(|(k, _)| String::from_utf8(k).ok()).collect()
    }

    pub fn journals(&self) -> &Arc<journal::Journals> {
        self.db.journals()
    }

    /// A summary of the system database for diagnostics.
    pub fn summary(&self) -> Json {
        jx::obj(vec![("users", jx::n(self.users().map(|u| u.len() as u64).unwrap_or(0)))])
    }
}

/// A database's settings record (empty for a database that has none).
pub(crate) fn read_db_overrides(d: &Database) -> Result<Overrides, String> {
    match d.store().get(ks::DB_SETTINGS, settings::KEY).map_err(|e| e.to_string())? {
        None => Ok(Overrides::new()),
        Some(v) => Overrides::decode(Scope::Database, &v),
    }
}

/// What an audit entry says of one change of a setting: the name, where, and the old and the new
/// value (`(secret changed)` for a setting whose value the registry keeps out of the audit).
pub(crate) fn change_note(c: &Change) -> Note {
    let show = |v: &Value| -> String {
        if !c.def.shown {
            return settings::SECRET_CHANGED.to_string();
        }
        match v {
            Value::Bool(b) => (if *b { "on" } else { "off" }).to_string(),
            Value::Num(n) => n.to_string(),
            Value::Text(t) if t.is_empty() => "(none)".to_string(),
            Value::Text(t) => t.clone(),
        }
    };
    let (old, new) = (show(&c.old), show(&c.new));
    let place = c.database.as_deref().map_or(String::new(), |d| format!(" in {}", d));
    let text = if c.def.shown { format!("{} {} (was {}){}", c.def.name, new, old, place) } else { format!("{}{} {}", c.def.name, place, settings::SECRET_CHANGED) };
    let mut n = Note::new(if c.database.is_some() { "setting.changed_db" } else { "setting.changed" }, text).s("name", c.def.name).s("scope", c.scope.word()).s("old", &old).s("new", &new).s("direction", c.direction.word());
    if let Some(d) = &c.database {
        n = n.s("db", d);
    }
    if let Some((old_set, new_set)) = c.sources {
        let src = |set: bool| if set { "set" } else { "profile" };
        n = n.s("old_source", src(old_set)).s("new_source", src(new_set));
    }
    n
}

pub(crate) fn parse_user(v: &[u8], repair: bool) -> Result<User, String> {
    let j = std::str::from_utf8(v).ok().and_then(|t| json::parse(t).ok()).ok_or_else(|| "A user record is damaged. Restore the system database from a backup.".to_string())?;
    User::from_json(&j, repair).map_err(|e| match e {
        ModelError::Retired(m) | ModelError::RetiredRight(m) => m,
        ModelError::Invalid => "A user record is damaged. Restore the system database from a backup.".to_string(),
    })
}

pub(crate) fn parse_token(v: &[u8], repair: bool) -> Result<Token, String> {
    let j = std::str::from_utf8(v).ok().and_then(|t| json::parse(t).ok()).ok_or_else(|| "A token record is damaged. Restore the system database from a backup.".to_string())?;
    Token::from_json(&j, repair).map_err(|e| match e {
        ModelError::Retired(m) | ModelError::RetiredRight(m) => m,
        ModelError::Invalid => "A token record is damaged. Restore the system database from a backup.".to_string(),
    })
}
