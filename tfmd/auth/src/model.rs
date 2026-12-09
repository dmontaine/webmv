// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The records of the system database: users, grants, tokens, and what a caller may do.

use crate::adminpriv::AdminSet;
use crate::jx::{self, Get};
use std::collections::{BTreeMap, BTreeSet};
use text::json::Json;

/// What a person is in ONE database, from least to most: the two per-database roles. The third
/// role, `admin`, is not per database: it belongs to the person (`User::admin`) and works only
/// while the session is elevated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    User,
    Developer,
}

/// The sentence every refusal of a retired or unknown role name carries.
pub const ROLES: &str = "There are three roles: admin (the whole system, in admin mode: give it with `wmv user role NAME admin`), developer and user (each in one database).";

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::User => "user",
            Level::Developer => "developer",
        }
    }

    /// The per-database roles: `developer` and `user`. The retired names answer None; use
    /// `check_role` for a message.
    pub fn parse_role(s: &str) -> Option<Level> {
        Some(match s {
            "user" => Level::User,
            "developer" => Level::Developer,
            _ => return None,
        })
    }

    /// As `parse_role`, but a retired or unknown name is refused loudly, naming the new roles.
    pub fn check_role(s: &str) -> Result<Level, String> {
        Level::parse_role(s).ok_or_else(|| match s {
            "reader" => format!("The role \"reader\" does not exist any more. Make a read-only person a user whose grant allows reading only. {}", ROLES),
            "owner" => format!("The role \"owner\" does not exist any more, and there is no owner account. {}", ROLES),
            "admin" => format!("The role \"admin\" cannot be granted in a database: it belongs to the person. Grant developer or user. {}", ROLES),
            other => format!("There is no role \"{}\". Grant developer or user. {}", other, ROLES),
        })
    }
}

/// Why a stored or submitted record was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// A role from before the three roles (or a name that is no role at all): the text says what to do.
    Retired(String),
    /// A right that does not exist any more (`write`, `call`) or at all: the text names the replacements.
    RetiredRight(String),
    /// The record is damaged or not in the form.
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    Read,
    Create,
    Update,
    Delete,
    Run,
}

impl Right {
    pub fn name(self) -> &'static str {
        match self {
            Right::Read => "read",
            Right::Create => "create",
            Right::Update => "update",
            Right::Delete => "delete",
            Right::Run => "run",
        }
    }
    pub fn parse(s: &str) -> Option<Right> {
        Some(match s {
            "read" => Right::Read,
            "create" => Right::Create,
            "update" => Right::Update,
            "delete" => Right::Delete,
            "run" => Right::Run,
            _ => return None,
        })
    }
    /// What to say to someone who names a right that no longer exists (`write`, `call`) or does not exist at all.
    pub fn refuse(s: &str) -> String {
        match s {
            "write" => "The right \"write\" no longer exists. Name \"create\" and \"update\" instead (the rights are read, create, update, delete and run).".to_string(),
            "call" => "The right \"call\" no longer exists. Name \"run\" instead (the rights are read, create, update, delete and run).".to_string(),
            other => format!("There is no right \"{}\". The rights are read, create, update, delete and run.", other),
        }
    }
    fn bit(self) -> u8 {
        match self {
            Right::Read => 1,
            Right::Create => 2,
            Right::Delete => 4,
            Right::Run => 8,
            Right::Update => 16,
        }
    }
}

/// A set of file rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rights(pub u8);

impl Rights {
    pub const ALL: Rights = Rights(31);
    pub const NONE: Rights = Rights(0);

    pub fn has(self, r: Right) -> bool {
        self.0 & r.bit() != 0
    }
    pub fn and(self, o: Rights) -> Rights {
        Rights(self.0 & o.0)
    }
    pub fn of(list: &[Right]) -> Rights {
        Rights(list.iter().fold(0, |a, r| a | r.bit()))
    }
    pub fn names(self) -> Vec<&'static str> {
        [Right::Read, Right::Create, Right::Update, Right::Delete, Right::Run].into_iter().filter(|r| self.has(*r)).map(Right::name).collect()
    }
}

/// A grant's file narrowing in plain words: `only CUSTOMERS (read), ORDERS (read, create, update)`; a file named with no rights reads
/// `ORDERS (no rights)`.  None when the grant names no file (the role's rights on every file).
pub fn narrowing_words(files: &BTreeMap<String, Rights>) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let parts: Vec<String> = files
        .iter()
        .map(|(f, r)| {
            let n = r.names();
            format!("{} ({})", f, if n.is_empty() { "no rights".to_string() } else { n.join(", ") })
        })
        .collect();
    Some(format!("only {}", parts.join(", ")))
}

/// One source of rights in a database: the grant's own part, or one named role.  Every default is explicit here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) files: BTreeMap<String, Rights>,
    pub(crate) default_files: Rights,
    pub(crate) default_programs: Rights,
}

impl Part {
    /// The grant's own part, its defaults as it decides with them (Y1).
    pub(crate) fn of_grant(g: &Grant) -> Part {
        let (default_files, default_programs) = g.defaults();
        Part { files: g.files.clone(), default_files, default_programs }
    }

    /// A part that gives everything (the administration of a database: never narrowed).
    pub(crate) fn everything() -> Part {
        Part { files: BTreeMap::new(), default_files: Rights::ALL, default_programs: Rights::ALL }
    }
}

/// One user's standing in one database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The grant's OWN level (`own_level()`): the person's effective level also counts the named roles held (`System::level_in`).
    pub(crate) role: Level,
    /// Narrowing per file: the file's rights are the role's rights AND this set.
    pub files: BTreeMap<String, Rights>,
    /// Encrypted fields (by number) the user may see in clear, per file.
    pub decrypt: BTreeMap<String, Vec<u32>>,
    /// The `os` grant: programs the user runs may reach the operating system, but only those an
    /// administrator approved (by source hash), and only through the confined helper process.
    pub os: bool,
    /// The rights on every file the grant does not name.  Absent in a STORED grant = today's rule (ALL when `files` is empty, NONE
    /// once it names any file); `to_json` never fills it in (authz-a Y1).
    pub(crate) default_files: Option<Rights>,
    /// The rights on every program the grant does not name.  Absent = ALL, as today.
    pub(crate) default_programs: Option<Rights>,
    /// The named roles the person holds in this database besides the grant's own part.
    pub(crate) roles: Vec<String>,
    /// The deployer's right (authz-b2 B2-15): may promote a deployment of this database in a cookie session, whatever
    /// `developers_promote` says.  Omitted from the stored grant when false.
    pub promote: bool,
}

impl Grant {
    pub fn new(role: Level) -> Grant {
        Grant { role, files: BTreeMap::new(), decrypt: BTreeMap::new(), os: false, default_files: None, default_programs: None, roles: Vec::new(), promote: false }
    }

    /// The grant's own level (the level a named role gives is added by `System::level_in`: ask that for what a person IS).
    pub fn own_level(&self) -> Level {
        self.role
    }

    /// Sets the grant's own level (the command line's `wmv user role` sites).
    pub fn set_own_level(&mut self, l: Level) {
        self.role = l;
    }

    /// The named roles held.
    pub fn held_roles(&self) -> &[String] {
        &self.roles
    }

    /// The members a grant carries beyond today's four, as stored: the two defaults (when set) and the roles (when any).  What the API shows.
    pub fn extra_members(&self) -> Vec<(String, Json)> {
        let mut v = Vec::new();
        if let Json::Obj(m) = self.to_json() {
            v.extend(m.into_iter().filter(|(k, _)| k == "default_files" || k == "default_programs" || k == "roles" || k == "promote"));
        }
        v
    }

    pub fn set_roles(&mut self, roles: Vec<String>) {
        self.roles = roles;
    }

    /// The two defaults as the grant DECIDES with them (Y1): files ALL when the map is empty, else NONE; programs ALL.
    pub fn defaults(&self) -> (Rights, Rights) {
        (self.default_files.unwrap_or(if self.files.is_empty() { Rights::ALL } else { Rights::NONE }), self.default_programs.unwrap_or(Rights::ALL))
    }

    /// True when an old client could not have written this grant: it holds a role, or a stored default is not what Y1 derives from its files (C45 2).
    pub fn beyond_old_shape(&self) -> bool {
        let derived_files = if self.files.is_empty() { Rights::ALL } else { Rights::NONE };
        !self.roles.is_empty() || self.default_files.is_some_and(|f| f != derived_files) || self.default_programs.is_some_and(|p| p != Rights::ALL)
    }

    /// The defaults as stored (None: absent, today's rule).
    pub fn stored_defaults(&self) -> (Option<Rights>, Option<Rights>) {
        (self.default_files, self.default_programs)
    }

    pub fn set_defaults(&mut self, files: Rights, programs: Rights) {
        self.default_files = Some(files);
        self.default_programs = Some(programs);
    }

    /// The same grant with its absent defaults turned into their explicit values (the same decisions: Y1, Y2).
    pub fn made_explicit(&self) -> Grant {
        let mut g = self.clone();
        let (f, p) = g.defaults();
        g.set_defaults(f, p);
        g
    }

    /// `read_only`, `read_write`, `developer` when the grant is exactly that preset (no file named, no role, the preset's defaults and
    /// level); `custom` otherwise.  `decrypt` and `os` do not change which step it is (a step keeps them).
    pub fn preset(&self) -> &'static str {
        let (df, dp) = self.defaults();
        if !self.files.is_empty() || !self.roles.is_empty() {
            return "custom";
        }
        let read = Rights::of(&[Right::Read]);
        match (self.role, df, dp) {
            (Level::User, d, p) if d == Rights::ALL && p == Rights::ALL => "read_write",
            (Level::User, d, p) if d == read && p == Rights::NONE => "read_only",
            (Level::Developer, d, p) if d == Rights::ALL && p == Rights::ALL && self.promote => "deployer",
            (Level::Developer, d, p) if d == Rights::ALL && p == Rights::ALL => "developer",
            _ => "custom",
        }
    }

    pub fn to_json(&self) -> Json {
        let files = Json::Obj(self.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect());
        let dec = Json::Obj(self.decrypt.iter().map(|(f, v)| (f.clone(), Json::Arr(v.iter().map(|n| jx::n(*n as u64)).collect()))).collect());
        let mut items = vec![("role", jx::s(self.role.name())), ("files", files), ("decrypt", dec)];
        if self.os {
            items.push(("os", Json::Bool(true)));
        }
        if let Some(d) = self.default_files {
            items.push(("default_files", jx::arr_s(d.names())));
        }
        if let Some(d) = self.default_programs {
            items.push(("default_programs", jx::arr_s(d.names())));
        }
        if !self.roles.is_empty() {
            items.push(("roles", jx::arr_s(self.roles.iter().map(|s| s.as_str()))));
        }
        if self.promote {
            items.push(("promote", Json::Bool(true)));
        }
        jx::obj(items)
    }

    /// A grant from its JSON form; a retired role name is `ModelError::Retired`, loudly.  A grant stored before V1 may still
    /// say `write` (create and update) or `call` (run): it is read as that.
    pub fn from_json(j: &Json) -> Result<Grant, ModelError> {
        Grant::parse(j, false)
    }

    /// A grant a person or a client sends: as `from_json`, but a right that no longer exists (`write`, `call`) is refused,
    /// naming its replacements (`ModelError::RetiredRight`), and so is any unknown right.
    pub fn from_input(j: &Json) -> Result<Grant, ModelError> {
        Grant::parse(j, true)
    }

    fn parse(j: &Json, strict: bool) -> Result<Grant, ModelError> {
        let inv = || ModelError::Invalid;
        let role = Level::check_role(j.str("role").ok_or_else(inv)?).map_err(ModelError::Retired)?;
        let mut g = Grant::new(role);
        g.os = matches!(j.get("os"), Some(Json::Bool(true)));
        g.promote = matches!(j.get("promote"), Some(Json::Bool(true)));
        for (f, v) in j.object("files").into_iter().flatten() {
            let Json::Arr(names) = v else { return Err(inv()) };
            let mut r = Rights::NONE;
            for n in names {
                let Json::Str(n) = n else { return Err(inv()) };
                if strict && Right::parse(n).is_none() {
                    return Err(ModelError::RetiredRight(Right::refuse(n)));
                }
                // (a grant stored before V1 may still say `write`: it meant create and update; `call` meant run)
                r = match n.as_str() {
                    "write" => Rights(r.0 | Rights::of(&[Right::Create, Right::Update]).0),
                    "call" => Rights(r.0 | Rights::of(&[Right::Run]).0),
                    _ => Rights(r.0 | Rights::of(&[Right::parse(n).ok_or_else(inv)?]).0),
                };
            }
            g.files.insert(f.clone(), r);
        }
        let rights_list = |key: &str| -> Result<Option<Rights>, ModelError> {
            match j.get(key) {
                None | Some(Json::Null) => Ok(None),
                Some(Json::Arr(names)) => {
                    let mut r = Rights::NONE;
                    for n in names {
                        let Json::Str(n) = n else { return Err(inv()) };
                        match Right::parse(n) {
                            Some(x) => r = Rights(r.0 | Rights::of(&[x]).0),
                            None if strict => return Err(ModelError::RetiredRight(Right::refuse(n))),
                            None => return Err(inv()),
                        }
                    }
                    Ok(Some(r))
                }
                Some(_) => Err(inv()),
            }
        };
        g.default_files = rights_list("default_files")?;
        g.default_programs = rights_list("default_programs")?;
        match j.get("roles") {
            None | Some(Json::Null) => {}
            Some(Json::Arr(names)) => {
                for n in names {
                    let Json::Str(n) = n else { return Err(inv()) };
                    if !g.roles.contains(n) {
                        g.roles.push(n.clone());
                    }
                }
            }
            Some(_) => return Err(inv()),
        }
        for (f, v) in j.object("decrypt").into_iter().flatten() {
            let Json::Arr(nums) = v else { return Err(inv()) };
            let mut list = Vec::new();
            for n in nums {
                let Json::Num(n) = n else { return Err(inv()) };
                list.push(n.parse().map_err(|_| inv())?);
            }
            g.decrypt.insert(f.clone(), list);
        }
        Ok(g)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Active,
    /// Locked by an administrator: no sign-in until unlocked.
    Locked,
    /// The password was set by someone else: it must be changed at the next sign-in.
    MustChange,
    /// Removed: no credentials, no grants, no tokens; the record stays so audit entries resolve.
    Removed,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Active => "active",
            State::Locked => "locked",
            State::MustChange => "must-change-password",
            State::Removed => "removed",
        }
    }
    fn parse(s: &str) -> Option<State> {
        Some(match s {
            "active" => State::Active,
            "locked" => State::Locked,
            "removed" => State::Removed,
            "must-change-password" => State::MustChange,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub display: String,
    pub hash: String,
    /// The TOTP secret, sealed under the installation's key, base64url; None when not enrolled.
    pub totp: Option<String>,
    pub state: State,
    pub created: u64,
    pub last_signin: u64,
    /// Holds the admin role: system-wide rights, usable only while a session is elevated.  DERIVED (authz-b1 B2): true exactly when
    /// `admin_privileges` is not empty; kept in step by `set_admin_privileges`.
    pub admin: bool,
    /// The admin privileges the person holds (authz-b1 B1, B2): all twelve is Full administrator.
    pub admin_privileges: AdminSet,
    /// The databases this person administers (authz-b2 B2-1): byte-sorted, unique.  Omitted from the stored record when empty
    /// (nothing is written at open).
    pub db_admin: BTreeSet<String>,
    /// The separate admin password (Argon2id), set at the first sign-in of a new admin; it must
    /// differ from the sign-in password. None until set.
    pub admin_hash: Option<String>,
    /// May use the AI / MCP door (off by default; E6).
    pub ai: bool,
    /// May hold API tokens (off by default; a database's `api_enabled` switch is also needed).
    pub api: bool,
    /// A service user: no password, never signs in, holds tokens only (see `System::add_service_user`).
    pub service: bool,
    /// The ordinary person responsible for a service user; None for a person.
    pub owner: Option<String>,
    /// Automatic lock-out after failed sign-ins lasts until this time (ms since the epoch).  Not part
    /// of the stored record: `System` reads it from `SIGNIN_STATE` into every user it returns.
    pub locked_until: u64,
    pub grants: BTreeMap<String, Grant>,
    /// The language of the studio the person chose (a BCP 47 tag such as `fr`); None: follow the browser.
    pub language: Option<String>,
    /// The locale for dates, times and numbers the person chose; None: follow the browser.
    pub locale: Option<String>,
    /// Retired roles found on reading (only when the system database is opened for repair):
    /// each is dropped, never mapped, and named here so the operator can reassign. Not stored.
    pub retired: Vec<String>,
}

/// True for a language or locale tag the system stores: 2-3 lower-case letters, then parts of 2-8
/// letters or digits joined by hyphens, at most 35 characters (`en`, `fr-CA`, `zh-Hant-TW`).
pub fn valid_tag(l: &str) -> bool {
    if l.is_empty() || l.len() > 35 {
        return false;
    }
    let mut parts = l.split('-');
    let first = parts.next().unwrap_or("");
    if !(2..=3).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl User {
    pub fn to_json(&self) -> Json {
        let mut items = vec![
            ("name", jx::s(&self.name)),
            ("display", jx::s(&self.display)),
            ("hash", jx::s(&self.hash)),
            ("totp", self.totp.as_deref().map_or(Json::Null, jx::s)),
            ("state", jx::s(self.state.name())),
            ("created", jx::n(self.created)),
            ("last_signin", jx::n(self.last_signin)),
            ("admin", jx::b(self.admin)),
            ("admin_privileges", jx::arr_s(self.admin_privileges.names())),
            ("admin_hash", self.admin_hash.as_deref().map_or(Json::Null, jx::s)),
            ("language", self.language.as_deref().map_or(Json::Null, jx::s)),
            ("locale", self.locale.as_deref().map_or(Json::Null, jx::s)),
            ("ai", jx::b(self.ai)),
            ("api", jx::b(self.api)),
            ("kind", jx::s(self.kind())),
            ("owner", self.owner.as_deref().map_or(Json::Null, jx::s)),
            // (no `locked_until`: the lock-out is kept in `SIGNIN_STATE`, not on the user's record)
            ("grants", Json::Obj(self.grants.iter().map(|(d, g)| (d.clone(), g.to_json())).collect())),
        ];
        if !self.db_admin.is_empty() {
            items.push(("db_admin", jx::arr_s(self.db_admin.iter().map(|s| s.as_str()))));
        }
        jx::obj(items)
    }

    /// Privileged in b1 W6's full sense (authz-b2 R9, P10): any admin privilege, or the administration of any database.  Acts on such a person
    /// (lock, remove, password, flags, tokens, sessions, notices) need `admin_grants_admin`.
    pub fn is_privileged(&self) -> bool {
        !self.admin_privileges.is_empty() || !self.db_admin.is_empty()
    }

    /// How long a person's act on another counts for the puppet rule (authz-b2 F3): 24 hours.
    pub const PUPPET_WAIT_MS: u64 = 24 * 60 * 60 * 1000;

    /// The person's name inside an actor text (`ann`, `ann (elevated)`, `token t1 (ann)`); None for the machine's own (`local`, empty).
    pub fn actor_key(actor: &str) -> Option<String> {
        let a = match actor.strip_prefix("token ") {
            Some(r) => r.rsplit_once('(').map_or(r, |x| x.1).trim_end_matches(')'),
            None => actor.split(' ').next().unwrap_or(actor),
        };
        if a.is_empty() || a == "local" {
            None
        } else {
            Some(a.to_string())
        }
    }

    /// True when the person administers database `db` (authz-b2).
    pub fn is_db_admin(&self, db: &str) -> bool {
        self.db_admin.contains(db)
    }

    /// True when the person may elevate: any admin privilege or any `db_admin` (authz-b2 B2-4).
    pub fn may_elevate(&self) -> bool {
        self.admin || !self.db_admin.is_empty()
    }

    /// The longest a token of this user may live: a person's, a year; a service user's, two years
    /// (an integration is not meant to be re-keyed as often as a person's own tool).
    pub fn max_token_days(&self) -> u64 {
        if self.service {
            SERVICE_TOKEN_MAX_DAYS
        } else {
            TOKEN_MAX_DAYS
        }
    }

    /// `person` or `service`.
    pub fn kind(&self) -> &'static str {
        if self.service {
            "service"
        } else {
            "person"
        }
    }

    /// A user from its stored JSON. A role from before the three roles (`reader`, a per-database
    /// `admin`, `owner`, or the old `"owner": true` flag) is `ModelError::Retired` naming the
    /// user and what to reassign - never mapped. With `repair`, such a grant is instead dropped
    /// and listed in `retired` (so the operator can open the database and reassign it).
    pub fn from_json(j: &Json, repair: bool) -> Result<User, ModelError> {
        let inv = || ModelError::Invalid;
        let name = j.str("name").ok_or_else(inv)?.to_string();
        let mut retired = Vec::new();
        let mut grants = BTreeMap::new();
        for (d, g) in j.object("grants").into_iter().flatten() {
            match Grant::from_json(g) {
                Ok(g) => {
                    grants.insert(d.clone(), g);
                }
                Err(ModelError::Retired(m)) => {
                    let what = format!("{} has a retired role in database {}. Reassign it with `wmv user role {} {} developer` or `user`. ({})", name, d, name, d, m);
                    if !repair {
                        return Err(ModelError::Retired(what));
                    }
                    retired.push(what);
                }
                Err(e) => return Err(e),
            }
        }
        // Old records carry `"owner": false` for everyone; only `true` meant something.
        if matches!(j.get("owner"), Some(Json::Bool(true))) {
            let what = format!("{} is flagged as the retired installation owner, and there is no owner any more. Give the admin role with `wmv user role {} admin`, or `none`.", name, name);
            if !repair {
                return Err(ModelError::Retired(what));
            }
            retired.push(what);
        }
        // authz-b1 B3: a record from before the privileges (no `admin_privileges` member) that holds the admin role holds all twelve;
        // a stored set is read as stored (an unknown name makes the record invalid, never a quiet widening).
        let was_admin = j.boolean("admin").unwrap_or(false);
        let admin_privileges = match j.arr("admin_privileges") {
            Some(a) => {
                let mut names = Vec::new();
                for x in a {
                    match x {
                        Json::Str(s) => names.push(s.as_str()),
                        _ => return Err(inv()),
                    }
                }
                AdminSet::from_names(names).map_err(|_| inv())?
            }
            None if was_admin => AdminSet::FULL,
            None => AdminSet::NONE,
        };
        Ok(User {
            name,
            display: j.str("display").ok_or_else(inv)?.to_string(),
            hash: j.str("hash").ok_or_else(inv)?.to_string(),
            totp: j.str("totp").map(str::to_string),
            state: State::parse(j.str("state").ok_or_else(inv)?).ok_or_else(inv)?,
            created: j.num("created").ok_or_else(inv)?,
            last_signin: j.num("last_signin").ok_or_else(inv)?,
            admin: !admin_privileges.is_empty(),
            admin_privileges,
            db_admin: match j.arr("db_admin") {
                Some(a) => {
                    let mut set = BTreeSet::new();
                    for x in a {
                        match x {
                            Json::Str(s) => {
                                set.insert(s.clone());
                            }
                            _ => return Err(inv()),
                        }
                    }
                    set
                }
                None => BTreeSet::new(),
            },
            admin_hash: j.str("admin_hash").map(str::to_string),
            ai: j.boolean("ai").unwrap_or(false),
            api: j.boolean("api").unwrap_or(false),
            service: match j.str("kind") {
                None | Some("person") => false,
                Some("service") => true,
                Some(_) => return Err(inv()),
            },
            owner: j.str("owner").map(str::to_string),
            // never on the stored record (`SIGNIN_STATE` has it); `System` fills it in when it reads a user
            locked_until: 0,
            grants,
            language: j.str("language").filter(|l| valid_tag(l)).map(str::to_string),
            locale: j.str("locale").filter(|l| valid_tag(l)).map(str::to_string),
            retired,
        })
    }

    /// True when sign-in must include a second factor: the admin role.
    pub fn mfa_required(&self) -> bool {
        self.may_elevate()
    }

    /// What the API may show of the user: never the hash or the sealed secret.
    pub fn public_json(&self) -> Json {
        jx::obj(vec![
            ("name", jx::s(&self.name)),
            ("display", jx::s(&self.display)),
            ("state", jx::s(self.state.name())),
            ("role", jx::s(if self.admin { "admin" } else { "none" })),
            ("admin_privileges", jx::arr_s(self.admin_privileges.names())),
            ("db_admin", jx::arr_s(self.db_admin.iter().map(|s| s.as_str()))),
            ("totp_enrolled",jx::b(self.totp.is_some())),
            ("admin_password_set", jx::b(self.admin_hash.is_some())),
            ("created_at", jx::s(&http::timefmt::iso8601(self.created))),
            ("last_signin_at", if self.last_signin == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(self.last_signin)) }),
            ("ai", jx::b(self.ai)),
            ("api", jx::b(self.api)),
            ("kind", jx::s(self.kind())),
            ("owner", self.owner.as_deref().map_or(Json::Null, jx::s)),
            ("unlocks_at", if self.locked_until == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(self.locked_until)) }),
            ("language", self.language.as_deref().map_or(Json::Null, jx::s)),
            ("locale", self.locale.as_deref().map_or(Json::Null, jx::s)),
            ("grants", Json::Obj(self.grants.iter().map(|(d, g)| (d.clone(), g.to_json())).collect())),
        ])
    }
}

/// The longest life of a person's token, in days.
pub const TOKEN_MAX_DAYS: u64 = limits::TOKEN_DAYS;
/// The longest life of a service user's token, in days.
pub const SERVICE_TOKEN_MAX_DAYS: u64 = limits::SERVICE_TOKEN_DAYS;

/// The scopes a token may carry, in their canonical order. `read` is what every token has; the others are
/// chosen by the person who makes the token: the file rights `create`, `update`, `delete`, `run`, and `deploy`.
pub const SCOPES: [&str; 6] = ["read", "create", "update", "delete", "run", "deploy"];

/// The scopes of a token record that has no scope list (one made before scopes existed): `read`
/// only. Delivered closed: a token that never chose to write does not write.
pub fn legacy_scopes() -> Vec<String> {
    vec!["read".to_string()]
}

/// What to say to someone who names a scope that no longer exists (`write`, `call`) or does not exist at all.
pub fn refuse_scope(s: &str) -> String {
    match s {
        "write" => "The scope \"write\" no longer exists. Name \"create\", \"update\" and \"delete\" instead (the scopes are read, create, update, delete, run and deploy).".to_string(),
        "call" => "The scope \"call\" no longer exists. Name \"run\" instead (the scopes are read, create, update, delete, run and deploy).".to_string(),
        other => format!("There is no scope \"{}\". The scopes are read, create, update, delete, run and deploy.", other),
    }
}

/// Checks a list of scope names: only the known ones; `read` is always included; the result
/// is in canonical order without duplicates. An unknown or retired name is an error naming the new ones.
pub fn normalise_scopes(list: &[String]) -> Result<Vec<String>, String> {
    for s in list {
        if !SCOPES.contains(&s.as_str()) {
            return Err(refuse_scope(s));
        }
    }
    Ok(SCOPES.iter().filter(|s| **s == "read" || list.iter().any(|l| l == **s)).map(|s| s.to_string()).collect())
}

/// A stored scope list read back: a token made before V1 may carry `write` (it meant create, update and delete) or `call` (run).
fn stored_scopes(names: &[String]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for n in names {
        match n.as_str() {
            "write" => v.extend(["create", "update", "delete"].map(String::from)),
            "call" => v.push("run".to_string()),
            other => v.push(other.to_string()),
        }
    }
    v
}

/// An API token's record. The secret itself is never stored, only a keyed hash of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub id: String,
    pub name: String,
    pub user: String,
    pub db: String,
    pub role: Level,
    pub created: u64,
    pub expires: u64,
    pub revoked: bool,
    pub hash: String,
    /// The generation of the token key `hash` was made under (1 when the row says none: an after-theft rotation keeps the older token key
    /// until no token names it, `syskeys.rs`).
    pub key_gen: u32,
    /// What the token may do: `read` always, and any of `create`, `update`, `delete`, `run`, `deploy` its maker chose.
    pub scopes: Vec<String>,
    /// Set for an access token an app got by signing a person in (OAuth): the authorization it belongs to and its audience.
    /// None for every ordinary token (which has no audience).
    pub oauth: Option<OauthRef>,
}

/// What ties an access token to an OAuth authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OauthRef {
    pub authorization: String,
    /// `api` or `mcp`.
    pub audience: String,
    pub client: String,
}

impl Token {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }

    pub fn to_json(&self) -> Json {
        let mut members = self.base_members();
        if let Some(o) = &self.oauth {
            members.push(("kind".to_string(), jx::s("oauth")));
            members.push(("authorization".to_string(), jx::s(&o.authorization)));
            members.push(("audience".to_string(), jx::s(&o.audience)));
            members.push(("client".to_string(), jx::s(&o.client)));
        }
        // absent = generation 1: a row made before any rotation reads as it was written
        if self.key_gen >= 2 {
            members.push(("key_gen".to_string(), jx::n(self.key_gen as u64)));
        }
        Json::Obj(members)
    }

    fn base_members(&self) -> Vec<(String, Json)> {
        let Json::Obj(m) = jx::obj(vec![
            ("id", jx::s(&self.id)),
            ("name", jx::s(&self.name)),
            ("user", jx::s(&self.user)),
            ("db", jx::s(&self.db)),
            ("role", jx::s(self.role.name())),
            ("created", jx::n(self.created)),
            ("expires", jx::n(self.expires)),
            ("revoked", jx::b(self.revoked)),
            ("hash", jx::s(&self.hash)),
            ("scopes", jx::arr_s(self.scopes.iter().map(|s| s.as_str()))),
        ]) else { unreachable!("obj makes an object") };
        m
    }

    /// A token from its stored JSON. A retired role is `ModelError::Retired`; with `repair` the
    /// token is loaded as revoked instead (a dead token cannot carry a wrong right).
    pub fn from_json(j: &Json, repair: bool) -> Result<Token, ModelError> {
        let inv = || ModelError::Invalid;
        let id = j.str("id").ok_or_else(inv)?.to_string();
        let (role, revoked_by_repair) = match Level::check_role(j.str("role").ok_or_else(inv)?) {
            Ok(l) => (l, false),
            Err(_) if repair => (Level::User, true),
            Err(m) => return Err(ModelError::Retired(format!("Token {} has a retired role. Revoke it with `wmv token revoke {}` and make a new one. ({})", id, id, m))),
        };
        let scopes = match j.get("scopes") {
            None => legacy_scopes(),
            Some(Json::Arr(a)) => {
                let mut names = Vec::new();
                for x in a {
                    let Json::Str(s) = x else { return Err(inv()) };
                    names.push(s.clone());
                }
                normalise_scopes(&stored_scopes(&names)).map_err(|_| inv())?
            }
            Some(_) => return Err(inv()),
        };
        Ok(Token {
            id,
            scopes,
            name: j.str("name").ok_or_else(inv)?.to_string(),
            user: j.str("user").ok_or_else(inv)?.to_string(),
            db: j.str("db").ok_or_else(inv)?.to_string(),
            role,
            created: j.num("created").ok_or_else(inv)?,
            expires: j.num("expires").ok_or_else(inv)?,
            revoked: revoked_by_repair || j.boolean("revoked").ok_or_else(inv)?,
            hash: j.str("hash").ok_or_else(inv)?.to_string(),
            key_gen: j.num("key_gen").map_or(1, |g| (g as u32).max(1)),
            oauth: match j.str("kind") {
                Some("oauth") => Some(OauthRef { authorization: j.str("authorization").ok_or_else(inv)?.to_string(), audience: j.str("audience").ok_or_else(inv)?.to_string(), client: j.str("client").unwrap_or("").to_string() }),
                _ => None,
            },
        })
    }

    /// What the API may show of a token (never the hash).
    pub fn public_json(&self) -> Json {
        jx::obj(vec![
            ("id", jx::s(&self.id)),
            ("name", jx::s(&self.name)),
            ("user", jx::s(&self.user)),
            ("db", jx::s(&self.db)),
            ("role", jx::s(self.role.name())),
            ("created_at", jx::s(&http::timefmt::iso8601(self.created))),
            ("expires_at", jx::s(&http::timefmt::iso8601(self.expires))),
            ("revoked", jx::b(self.revoked)),
            ("scopes", jx::arr_s(self.scopes.iter().map(|s| s.as_str()))),
        ])
    }
}

/// Who is calling and what that allows in one database.
///
/// What decides is private to `auth` (authz-0a): every decision is asked of `authz::decide`, and the rest of the system can read
/// only what it SHOWS (the user's name, the role's name, the actor).  A principal is made by `System::principal`,
/// `System::admin_principal` and `Principal::for_agent` (which only takes rights away), and, for tests only, by
/// `Principal::for_test` behind the `test-support` feature.  No constructor a release build has takes a level from its caller.
#[derive(Debug, Clone)]
pub struct Principal {
    pub(crate) user: String,
    /// The EFFECTIVE level (the grant's own and every role's, the highest; a token's role narrows it).
    pub(crate) level: Level,
    /// The merged rights: the grant's own part and each named role held; a right is held when ANY part gives it (union, authz-a A2).
    pub(crate) parts: Vec<Part>,
    pub(crate) decrypt: BTreeMap<String, Vec<u32>>,
    /// The id of the API token, when the call came with one.
    pub(crate) token: Option<String>,
    pub(crate) ai: bool,
    /// The user's `os` grant in this database (see `Grant::os`).
    pub(crate) os: bool,
    /// The call comes from a session in admin mode (a person holding the admin role who
    /// elevated). Never true for a token.
    pub(crate) elevated: bool,
    /// The admin privileges the person holds NOW (authz-b1 W1): what the inner admin checks ask.  Empty unless `elevated`.
    pub(crate) privs: AdminSet,
    /// The person administers THIS database (authz-b2 B2-4): in admin mode, no token, the database in their live `db_admin` set.
    pub(crate) db_admin: bool,
    /// The grant is a deployer's (authz-b2 B2-15): it may promote a deployment of this database in a cookie session.
    pub(crate) promote: bool,
    /// The database's `users_read_raw` setting: users (not only developers) may read raw records.
    pub(crate) raw_read: bool,
}

impl Principal {
    /// The principal for a person's act through the agent door: whatever the person holds, an agent reads encrypted fields masked,
    /// no program of an agent's reaches the operating system, and admin mode is never lent.
    pub fn for_agent(mut self) -> Principal {
        self.decrypt.clear();
        self.os = false;
        self.elevated = false;
        self.privs = AdminSet::NONE;
        self.db_admin = false;
        self.promote = false;
        self
    }

    /// The name of the person.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// The one constructor for tests (a principal with no token, no flags): the user, the role, the file narrowing and the decrypt
    /// grants.  Only with the `test-support` feature (or in `auth`'s own tests): a release build does not have it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(user: &str, level: Level, files: BTreeMap<String, Rights>, decrypt: BTreeMap<String, Vec<u32>>) -> Principal {
        let mut g = Grant::new(level);
        g.files = files;
        Principal { user: user.to_string(), level, parts: vec![Part::of_grant(&g)], decrypt, token: None, ai: false, os: false, elevated: false, privs: AdminSet::NONE, db_admin: false, promote: false, raw_read: false }
    }

    /// Names a file in the principal's grant with exactly these rights: as a grant that names a file does (a principal that named none has
    /// every right on the files it does not name; once it names one, none).  Tests only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn name_file_for_test(&mut self, file: &str, r: Rights) {
        let p = &mut self.parts[0];
        if p.files.is_empty() && p.default_files == Rights::ALL {
            p.default_files = Rights::NONE;
        }
        p.files.insert(file.to_string(), r);
    }

    /// The same principal holding the `os` grant (a person's grant in the database).  Only with the `test-support` feature (or in
    /// `auth`'s own tests): the program side's tests need a principal the OS test can pass.  A release build does not have it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_os_grant_for_test(mut self) -> Principal {
        self.os = true;
        self
    }

    /// The name of the role, for display (`developer`, `user`).
    pub fn role_name(&self) -> &'static str {
        self.level.name()
    }

    /// The id of the token the call came with, for display and for whose a held result is.
    pub fn token_id(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// The names of the caller's rights on one file, for a body that says them as they are (a file list's `rights`).  DISPLAY ONLY -
    /// never a decision: what a person may do is asked of `authz::decide` (a value that is branched on is not shown, it is decided).
    pub fn shown_rights_for(&self, file: &str) -> Vec<&'static str> {
        self.rights_for(file).names()
    }

    /// The caller's rights on one file: the role's, narrowed by the grant.  A grant that names NO file leaves the role's rights
    /// on every file; once it names any file, the person reaches only the files it names, each with exactly the rights listed,
    /// and a file it does not name gives no rights at all.  Private to this crate: `authz::decide` is the one place that reads it.
    pub(crate) fn rights_for(&self, file: &str) -> Rights {
        // (a part that names the file gives exactly the rights it names, else its default; the parts add up)
        self.parts.iter().fold(Rights::NONE, |a, p| Rights(a.0 | p.files.get(file).copied().unwrap_or(p.default_files).0))
    }

    /// The caller's rights on one deployed program (the `run` right).  A grant may name a program to narrow it, but the files
    /// rule does not reach it: a program the grant does not name keeps the role's rights, because whatever files the program
    /// touches are asked for under the caller's own grants (`rights_for`) when it runs.
    pub(crate) fn rights_for_program(&self, name: &str) -> Rights {
        self.parts.iter().fold(Rights::NONE, |a, p| Rights(a.0 | p.files.get(name).copied().unwrap_or(p.default_programs).0))
    }

    /// The narrowing in words, for the person and the administrator: `None` when the grant names no file (or the rights on the files it
    /// does not name are not none).
    pub fn narrowing_text(&self) -> Option<String> {
        if self.parts.iter().any(|p| p.default_files != Rights::NONE) {
            return None;
        }
        let mut named: BTreeMap<String, Rights> = BTreeMap::new();
        for p in &self.parts {
            for (f, r) in &p.files {
                let e = named.entry(f.clone()).or_insert(Rights::NONE);
                *e = Rights(e.0 | r.0);
            }
        }
        narrowing_words(&named)
    }

    pub(crate) fn can_decrypt(&self, file: &str, field: u32) -> bool {
        self.decrypt.get(file).is_some_and(|v| v.contains(&field))
    }

    /// The name written to the audit trail: the user, or the token and the user it acts for.
    pub fn actor(&self) -> String {
        match &self.token {
            Some(t) => format!("token {} ({})", t, self.user),
            None if self.elevated => format!("{} (elevated)", self.user),
            None => self.user.clone(),
        }
    }
}

#[cfg(test)]
mod rights_tests {
    use super::*;

    fn who(files: &[(&str, Rights)]) -> Principal {
        Principal::for_test("u", Level::User, files.iter().map(|(f, r)| (f.to_string(), *r)).collect(), BTreeMap::new())
    }

    #[test]
    fn a_grant_that_names_a_file_reaches_only_the_files_it_names() {
        let read = Rights::of(&[Right::Read]);
        let p = who(&[("CUSTOMERS", read)]);
        assert!(p.rights_for("CUSTOMERS").has(Right::Read) && !p.rights_for("CUSTOMERS").has(Right::Update));
        assert_eq!(p.rights_for("ORDERS"), Rights::NONE, "a file the grant does not name gives no rights");
        assert_eq!(p.narrowing_text().as_deref(), Some("only CUSTOMERS (read)"));
        // named with no rights is the same as not named
        let q = who(&[("CUSTOMERS", read), ("ORDERS", Rights::NONE)]);
        assert_eq!(q.rights_for("ORDERS"), p.rights_for("ORDERS"));
        assert_eq!(q.narrowing_text().as_deref(), Some("only CUSTOMERS (read), ORDERS (no rights)"));
        // a grant that names no file keeps the role's rights on every file
        let all = who(&[]);
        assert_eq!(all.rights_for("ORDERS"), Rights::ALL);
        assert_eq!(all.narrowing_text(), None);
    }
}
