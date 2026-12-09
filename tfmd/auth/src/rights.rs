// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Graded rights (authz-a): the presets, the NAMED ROLES kept in the system database, the ONE place that merges a grant and its roles
//! into the rights a person holds (`System::effective`), and the preview of a change (`diff`): what is gained, what is lost, what a role
//! overrides, and what the level change means in words.  Every door's preview, every refusal that judges a change and the audit read the
//! same function.
//!
//! Rights only ADD UP: a person's right on a file is the union of what each source gives (the grant's own part, then each role held).
//! `decrypt` and `os` come from the grant's own part only, never from a role.

use crate::jx::{self, Get};
use crate::model::{Grant, Level, Part, Right, Rights};
use crate::system::{Note, System};
use journal::audit::{Action, Outcome};
use std::collections::{BTreeMap, BTreeSet};
use store::ks;
use store::Reader;
use text::json::{self, Json};

/// The key prefix of the role records in the system database (`ACTION_CONFIRMATIONS`, beside the other prefixed records):
/// `roles/system/NAME` and `roles/db/DB/NAME`.
pub const ROLES_PREFIX: &str = "roles/";

/// Words a role may not be named (the word form's keywords and rights, Y12), and the names kept for the presets and for later rounds (X9).
pub const RESERVED_NAMES: &[&str] = &[
    "grant", "revoke", "on", "in", "to", "from", "every", "file", "files", "read", "create", "update", "delete", "run", "all", "user", "developer", "admin", "db_admin", "deployer", "operator", "auditor", "custom", "none", "read_only",
    "read_write", "keeping", "decrypt", "os", "program", "programs", "other",
];

/// A refusal of this module: the API turns it into a problem document (`code` is in its registry), the command line prints the detail.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub detail: String,
    pub extra: Vec<(String, Json)>,
}

impl Refusal {
    pub fn new(status: u16, code: &'static str, detail: impl Into<String>) -> Refusal {
        Refusal { status, code, detail: detail.into(), extra: Vec::new() }
    }
    pub fn with(mut self, k: &str, v: Json) -> Refusal {
        self.extra.push((k.to_string(), v));
        self
    }
}

impl From<String> for Refusal {
    fn from(m: String) -> Refusal {
        Refusal::new(500, "server.internal", m)
    }
}

/// Where a role is defined: for every database, or for one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    System,
    Db(String),
}

impl Scope {
    /// `system`, or the database's name.
    pub fn text(&self) -> &str {
        match self {
            Scope::System => "system",
            Scope::Db(d) => d,
        }
    }
    fn key(&self, name: &str) -> String {
        match self {
            Scope::System => format!("{}system/{}", ROLES_PREFIX, name),
            Scope::Db(d) => format!("{}db/{}/{}", ROLES_PREFIX, d, name),
        }
    }
}

/// A named role: a bundle of file rights a person holds in addition to their own grant.  No `decrypt`, no `os`, no roles inside roles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    pub title: String,
    pub level: Level,
    pub files: BTreeMap<String, Rights>,
    pub scope: Scope,
    /// A delivered preset (never stored, never edited, never removed).
    pub preset: bool,
    pub default_files: Rights,
    pub default_programs: Rights,
}

impl Role {
    /// The stored form.
    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("kind", jx::s("role")),
            ("name", jx::s(&self.name)),
            ("title", jx::s(&self.title)),
            ("level", jx::s(self.level.name())),
            ("files", Json::Obj(self.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect())),
        ])
    }

    /// The API's answer (C8).
    pub fn public_json(&self) -> Json {
        jx::obj(vec![
            ("name", jx::s(&self.name)),
            ("title", jx::s(&self.title)),
            ("level", jx::s(self.level.name())),
            ("preset", jx::b(self.preset)),
            ("default_files", jx::arr_s(self.default_files.names())),
            ("default_programs", jx::arr_s(self.default_programs.names())),
            ("files", Json::Obj(self.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect())),
            ("scope", jx::s(self.scope.text())),
        ])
    }

    /// A role from one stored row: its key says the scope (`roles/system/NAME`, `roles/db/DB/NAME`), its value the rest.
    pub(crate) fn from_row(key: &[u8], value: &[u8]) -> Option<Role> {
        let key = std::str::from_utf8(key).ok()?;
        let rest = key.strip_prefix(ROLES_PREFIX)?;
        let scope = if rest.starts_with("system/") {
            Scope::System
        } else {
            let (d, _) = rest.strip_prefix("db/")?.rsplit_once('/')?;
            Scope::Db(d.to_string())
        };
        Role::from_stored(scope, &json::parse(std::str::from_utf8(value).ok()?).ok()?)
    }

    pub(crate) fn key(&self) -> String {
        self.scope.key(&self.name)
    }

    fn from_stored(scope: Scope, j: &Json) -> Option<Role> {
        if j.str("kind") != Some("role") {
            return None;
        }
        let mut files = BTreeMap::new();
        for (f, v) in j.object("files").into_iter().flatten() {
            let Json::Arr(names) = v else { return None };
            let mut r = Rights::NONE;
            for n in names {
                let Json::Str(n) = n else { return None };
                r = Rights(r.0 | Rights::of(&[Right::parse(n)?]).0);
            }
            files.insert(f.clone(), r);
        }
        Some(Role { name: j.str("name")?.to_string(), title: j.str("title").unwrap_or("").to_string(), level: Level::parse_role(j.str("level")?)?, files, scope, preset: false, default_files: Rights::NONE, default_programs: Rights::NONE })
    }

    /// The tag of a role's stored record.
    pub fn etag(&self) -> String {
        etag_of(self.to_json().to_text().as_bytes())
    }

    /// A role from a request body: `{name, title?, level, files?}`.  A body with `decrypt`, `os` or `roles`, a non-empty default, an unknown member,
    /// a bad name, level, right or file name is `role.invalid` (C8, C30).  `name_from_path` is the name a PUT's path gave.
    pub fn from_body(scope: Scope, b: &Json, name_from_path: Option<&str>) -> Result<Role, Refusal> {
        let bad = |m: String| Refusal::new(422, "role.invalid", m);
        let Json::Obj(members) = b else { return Err(bad("A role is an object: {name, title, level, files}.".into())) };
        for (k, _) in members {
            if !["name", "title", "level", "files", "default_files", "default_programs"].contains(&k.as_str()) {
                return Err(bad(format!("A role has no member \"{}\". A role holds a name, a title, a level and the rights on files; never decrypt, os, promote or other roles.", k)).with("member", jx::s(k)));
            }
        }
        for k in ["default_files", "default_programs"] {
            match b.get(k) {
                None => {}
                Some(Json::Arr(a)) if a.is_empty() => {}
                Some(_) => return Err(bad(format!("A named role's {} is empty: it names the files it gives rights on.", k))),
            }
        }
        let name = match (b.str("name"), name_from_path) {
            (Some(n), Some(p)) if n != p => return Err(bad(format!("The name in the body ({}) is not the name in the path ({}).", n, p))),
            (Some(n), _) => n.to_string(),
            (None, Some(p)) => p.to_string(),
            (None, None) => return Err(bad("A role needs a name.".into())),
        };
        check_name(&name).map_err(bad)?;
        let level = match b.str("level") {
            Some(l) => Level::parse_role(l).ok_or_else(|| bad(format!("The level of a role is user or developer, not \"{}\".", l)))?,
            None => return Err(bad("A role needs a level: user or developer.".into())),
        };
        let title = match b.get("title") {
            None | Some(Json::Null) => String::new(),
            Some(Json::Str(t)) if t.chars().count() <= 100 && !t.chars().any(char::is_control) => t.clone(),
            Some(_) => return Err(bad("The title is a text of at most 100 characters.".into())),
        };
        let mut files = BTreeMap::new();
        match b.get("files") {
            None => {}
            Some(Json::Obj(f)) => {
                for (file, v) in f {
                    let Json::Arr(names) = v else { return Err(bad(format!("The rights of {} are a list of: read, create, update, delete, run.", file))) };
                    let mut r = Rights::NONE;
                    for n in names {
                        let Json::Str(n) = n else { return Err(bad("A right is a name.".into())) };
                        let Some(x) = Right::parse(n) else { return Err(bad(Right::refuse(n))) };
                        r = Rights(r.0 | Rights::of(&[x]).0);
                    }
                    files.insert(file.clone(), r);
                }
            }
            Some(_) => return Err(bad("The files of a role are an object: {FILE: [rights]}.".into())),
        }
        Ok(Role { name, title, level, files, scope, preset: false, default_files: Rights::NONE, default_programs: Rights::NONE })
    }
}

/// The tag of a stored record: a hash of its bytes, in quotes.
pub fn etag_of(stored: &[u8]) -> String {
    format!("\"{}\"", crypto::to_hex(&crypto::hash(stored)[..16]))
}

/// The tag of a grant: of its stored form (what `to_json` writes).
pub fn grant_etag(g: Option<&Grant>) -> String {
    etag_of(g.map_or("none".to_string(), |g| g.to_json().to_text()).as_bytes())
}

/// A role name: `[a-z][a-z0-9_]{0,31}`, not a word of the word form, a preset or a name kept for later (`role.invalid`).
pub fn check_name(n: &str) -> Result<(), String> {
    let ok = !n.is_empty() && n.len() <= 32 && n.as_bytes()[0].is_ascii_lowercase() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !ok {
        return Err(format!("\"{}\" is not a role name. A role name has 1 to 32 characters: lower-case letters, digits and _, starting with a letter.", n));
    }
    if RESERVED_NAMES.contains(&n) {
        return Err(format!("\"{}\" is a word WebMV keeps (a keyword of the word form, a right, a preset or a name kept for later). Choose another name.", n));
    }
    Ok(())
}

/// The three presets, delivered, immutable, never in `roles`: a grant's own part set to exactly one of them (a step of the ladder).
pub fn presets() -> Vec<Role> {
    let p = |name: &str, title: &str, level: Level, df: Rights, dp: Rights| Role { name: name.into(), title: title.into(), level, files: BTreeMap::new(), scope: Scope::System, preset: true, default_files: df, default_programs: dp };
    vec![
        p("read_only", "Read only", Level::User, Rights::of(&[Right::Read]), Rights::NONE),
        p("read_write", "Read and write", Level::User, Rights::ALL, Rights::ALL),
        p("developer", "Developer", Level::Developer, Rights::ALL, Rights::ALL),
    ]
}

/// The preset of that name.
pub fn preset(name: &str) -> Option<Role> {
    presets().into_iter().find(|r| r.name == name)
}

/// A grant that is exactly the preset (`decrypt` and `os` left empty / off, to be kept or not by the caller).
pub fn grant_of_preset(p: &Role) -> Grant {
    let mut g = Grant::new(p.level);
    g.set_defaults(p.default_files, p.default_programs);
    g
}

// ---- the effective rights ------------------------------------------------------------------------------------------------------------

/// Where a right came from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Grant,
    Role(String),
}

impl Source {
    pub fn text(&self) -> String {
        match self {
            Source::Grant => "grant".into(),
            Source::Role(r) => format!("role {}", r),
        }
    }
}

/// What a person holds in one database: the grant's own part and each role held, merged by union.  Built only here.
#[derive(Debug, Clone)]
pub struct Effective {
    pub level: Level,
    pub(crate) parts: Vec<(Source, Part, Level)>,
    /// Roles the grant names that no definition answers to: they give nothing.
    pub missing_roles: Vec<String>,
    pub decrypt: BTreeMap<String, Vec<u32>>,
    pub os: bool,
    /// The deployer's right (authz-b2 B2-15): promote a deployment of this database in a session.
    pub promote: bool,
}

/// A change of one role's definition, laid over the stored ones (`None`: the role is gone).
pub struct Override<'a> {
    pub scope: &'a Scope,
    pub name: &'a str,
    pub role: Option<&'a Role>,
}

impl Effective {
    /// The rights on a file by name (the union).
    pub fn file_rights(&self, name: &str) -> Rights {
        self.parts.iter().fold(Rights::NONE, |a, (_, p, _)| Rights(a.0 | p.files.get(name).copied().unwrap_or(p.default_files).0))
    }
    pub fn program_rights(&self, name: &str) -> Rights {
        self.parts.iter().fold(Rights::NONE, |a, (_, p, _)| Rights(a.0 | p.files.get(name).copied().unwrap_or(p.default_programs).0))
    }
    pub fn every_other_file(&self) -> Rights {
        self.parts.iter().fold(Rights::NONE, |a, (_, p, _)| Rights(a.0 | p.default_files.0))
    }
    pub fn every_other_program(&self) -> Rights {
        self.parts.iter().fold(Rights::NONE, |a, (_, p, _)| Rights(a.0 | p.default_programs.0))
    }
    /// Every name a part names.
    pub fn names(&self) -> BTreeSet<String> {
        self.parts.iter().flat_map(|(_, p, _)| p.files.keys().cloned()).collect()
    }
    /// The sources that give any right on a name (as a file, or as a program).
    fn sources_of(&self, name: &str, program: bool) -> Vec<String> {
        self.parts.iter().filter(|(_, p, _)| p.files.get(name).copied().unwrap_or(if program { p.default_programs } else { p.default_files }) != Rights::NONE).map(|(s, _, _)| s.text()).collect()
    }

    /// C18's shapes: `effective` and `sources`, and the system roles' files absent here (`missing`).  `is_program` says which named
    /// entries are programs (the rest are files); `file_exists` says whether a name is a file of the database (None: not asked).
    pub fn json(&self, is_program: &dyn Fn(&str) -> bool, file_exists: Option<&dyn Fn(&str) -> bool>) -> (Json, Json, Json) {
        let (mut files, mut programs, mut sources) = (Vec::new(), Vec::new(), Vec::new());
        for n in self.names() {
            if is_program(&n) {
                programs.push((n.clone(), jx::arr_s(self.program_rights(&n).names())));
                sources.push((format!("program:{}", n), jx::arr_s(self.sources_of(&n, true).iter().map(|s| s.as_str()))));
            } else {
                files.push((n.clone(), jx::arr_s(self.file_rights(&n).names())));
                sources.push((format!("file:{}", n), jx::arr_s(self.sources_of(&n, false).iter().map(|s| s.as_str()))));
            }
        }
        sources.push(("*file".into(), jx::arr_s(self.parts.iter().filter(|(_, p, _)| p.default_files != Rights::NONE).map(|(s, _, _)| s.text()).collect::<Vec<_>>().iter().map(|s| s.as_str()))));
        sources.push(("*program".into(), jx::arr_s(self.parts.iter().filter(|(_, p, _)| p.default_programs != Rights::NONE).map(|(s, _, _)| s.text()).collect::<Vec<_>>().iter().map(|s| s.as_str()))));
        let level_sources: Vec<String> = self.parts.iter().filter(|(_, _, l)| *l == self.level).map(|(s, _, _)| s.text()).collect();
        sources.push(("level".into(), jx::arr_s(level_sources.iter().map(|s| s.as_str()))));
        let effective = jx::obj(vec![
            ("level", jx::s(self.level.name())),
            ("files", Json::Obj(files)),
            ("every_other_file", jx::arr_s(self.every_other_file().names())),
            ("programs", Json::Obj(programs)),
            ("every_other_program", jx::arr_s(self.every_other_program().names())),
        ]);
        let mut missing = Vec::new();
        for (s, p, _) in &self.parts {
            let Source::Role(r) = s else { continue };
            for f in p.files.keys() {
                if !is_program(f) && file_exists.is_some_and(|e| !e(f)) {
                    missing.push(jx::obj(vec![("role", jx::s(r)), ("file", jx::s(f)), ("note", jx::s("no such file here"))]));
                }
            }
        }
        for r in &self.missing_roles {
            missing.push(jx::obj(vec![("role", jx::s(r)), ("note", jx::s("missing role"))]));
        }
        (effective, Json::Obj(sources), Json::Arr(missing))
    }
}

/// The merge: the grant's own part and each role the lookup finds, by union.  A role the lookup does not find gives nothing (fail closed,
/// shown as a missing role).  The ONE function that merges (A2, X11).
pub fn effective_by(g: &Grant, lookup: &dyn Fn(&str) -> Option<Role>) -> Effective {
    let mut parts = vec![(Source::Grant, Part::of_grant(g), g.own_level())];
    let mut level = g.own_level();
    let mut missing_roles = Vec::new();
    for name in g.held_roles() {
        match lookup(name) {
            Some(r) if !r.preset => {
                level = level.max(r.level);
                parts.push((Source::Role(name.clone()), Part { files: r.files.clone(), default_files: Rights::NONE, default_programs: Rights::NONE }, r.level));
            }
            _ => missing_roles.push(name.clone()),
        }
    }
    Effective { level, parts, missing_roles, decrypt: g.decrypt.clone(), os: g.os, promote: g.promote }
}

/// One thing gained or lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// `file`, `program`, `level`, `decrypt` or `os` (C6, C28).
    pub kind: &'static str,
    /// The name; `*` for every other file / program; `FILE.F3` for a decrypt; the level's name for a level.
    pub name: String,
    pub rights: Vec<&'static str>,
}

impl Item {
    pub fn to_json(&self) -> Json {
        jx::obj(vec![("kind", jx::s(self.kind)), ("name", jx::s(&self.name)), ("rights", jx::arr_s(self.rights.iter().copied()))])
    }
}

/// The difference between what a person held and what they will hold.
#[derive(Debug, Clone)]
pub struct Diff {
    pub gained: Vec<Item>,
    pub lost: Vec<Item>,
    /// A file the own part names with no rights, that a role gives rights on: `(name, role)`.
    pub overridden_by: Vec<(String, String)>,
    pub level_before: Option<Level>,
    pub level_after: Option<Level>,
    /// The role the higher level comes through (when it is not the grant's own).
    pub level_through: Option<String>,
}

/// The effective rights before and after, as ONE function every door's preview, every refusal and the audit use (A12).
pub fn diff(before: Option<&Effective>, after: Option<&Effective>, is_program: &dyn Fn(&str) -> bool) -> Diff {
    diff_named(before, after, is_program, &|_, _| None)
}

/// As `diff`, naming an encrypted field by its NAME (`FILE.FIELD`, C6, C28) when `field` knows it, else by its position (`FILE.F3`).
pub fn diff_named(before: Option<&Effective>, after: Option<&Effective>, is_program: &dyn Fn(&str) -> bool, field: &dyn Fn(&str, u32) -> Option<String>) -> Diff {
    let mut gained = Vec::new();
    let mut lost = Vec::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for e in [before, after].into_iter().flatten() {
        names.extend(e.names());
    }
    let rights_of = |e: Option<&Effective>, n: &str, program: bool| e.map_or(Rights::NONE, |e| if program { e.program_rights(n) } else { e.file_rights(n) });
    let mut put = |kind: &'static str, name: String, b: Rights, a: Rights| {
        let g = Rights(a.0 & !b.0);
        let l = Rights(b.0 & !a.0);
        if g != Rights::NONE {
            gained.push(Item { kind, name: name.clone(), rights: g.names() });
        }
        if l != Rights::NONE {
            lost.push(Item { kind, name, rights: l.names() });
        }
    };
    put("file", "*".into(), before.map_or(Rights::NONE, |e| e.every_other_file()), after.map_or(Rights::NONE, |e| e.every_other_file()));
    put("program", "*".into(), before.map_or(Rights::NONE, |e| e.every_other_program()), after.map_or(Rights::NONE, |e| e.every_other_program()));
    for n in &names {
        let program = is_program(n);
        put(if program { "program" } else { "file" }, n.clone(), rights_of(before, n, program), rights_of(after, n, program));
    }
    // the wide rights: a field read in clear, the operating system
    let dec = |e: Option<&Effective>| -> BTreeSet<String> { e.map(|e| e.decrypt.iter().flat_map(|(f, v)| v.iter().map(move |n| format!("{}.{}", f, field(f, *n).unwrap_or_else(|| format!("F{}", n))))).collect()).unwrap_or_default() };
    let (db_, da) = (dec(before), dec(after));
    for n in da.difference(&db_) {
        gained.push(Item { kind: "decrypt", name: n.clone(), rights: vec![] });
    }
    for n in db_.difference(&da) {
        lost.push(Item { kind: "decrypt", name: n.clone(), rights: vec![] });
    }
    match (before.is_some_and(|e| e.os), after.is_some_and(|e| e.os)) {
        (false, true) => gained.push(Item { kind: "os", name: "os".into(), rights: vec![] }),
        (true, false) => lost.push(Item { kind: "os", name: "os".into(), rights: vec![] }),
        _ => {}
    }
    match (before.is_some_and(|e| e.promote), after.is_some_and(|e| e.promote)) {
        (false, true) => gained.push(Item { kind: "promote", name: "promote".into(), rights: vec![] }),
        (true, false) => lost.push(Item { kind: "promote", name: "promote".into(), rights: vec![] }),
        _ => {}
    }
    let (lb, la) = (before.map(|e| e.level), after.map(|e| e.level));
    match (lb, la) {
        (None, Some(a)) => gained.push(Item { kind: "level", name: a.name().into(), rights: vec![] }),
        (Some(b), None) => lost.push(Item { kind: "level", name: b.name().into(), rights: vec![] }),
        (Some(b), Some(a)) if a > b => gained.push(Item { kind: "level", name: a.name().into(), rights: vec![] }),
        (Some(b), Some(a)) if a < b => lost.push(Item { kind: "level", name: b.name().into(), rights: vec![] }),
        _ => {}
    }
    let mut overridden_by = Vec::new();
    if let Some(e) = after {
        if let Some((_, own, _)) = e.parts.iter().find(|(s, _, _)| *s == Source::Grant) {
            for (f, r) in &own.files {
                if *r != Rights::NONE {
                    continue;
                }
                for (s, p, _) in &e.parts {
                    if let Source::Role(role) = s {
                        if p.files.get(f).is_some_and(|x| *x != Rights::NONE) {
                            overridden_by.push((f.clone(), role.clone()));
                        }
                    }
                }
            }
        }
    }
    let level_through = after.and_then(|e| {
        if lb.is_some_and(|b| la.is_some_and(|a| a > b)) || lb.is_none() {
            e.parts.iter().find(|(s, _, l)| *l == e.level && matches!(s, Source::Role(_))).and_then(|(s, _, _)| if let Source::Role(r) = s { Some(r.clone()) } else { None })
        } else {
            None
        }
    });
    Diff { gained, lost, overridden_by, level_before: lb, level_after: la, level_through }
}

impl Diff {
    /// True when nothing is lost.
    pub fn nothing_lost(&self) -> bool {
        self.lost.is_empty()
    }

    /// The level change in words (X7): empty when the level does not rise.
    pub fn level_words(&self, person: &str, db: &str) -> String {
        match (self.level_before, self.level_after) {
            (b, Some(Level::Developer)) if b != Some(Level::Developer) => {
                let through = self.level_through.as_ref().map_or(String::new(), |r| format!(" - through role {}", r));
                format!("{} becomes a developer in {}: raw reads, MCP, deploys{}", person, db, through)
            }
            (None, Some(Level::User)) => format!("{} gains access to {} as a user", person, db),
            (Some(Level::Developer), Some(Level::User)) => format!("{} is no longer a developer in {}", person, db),
            (Some(_), None) => format!("{} loses all access to {}", person, db),
            _ => String::new(),
        }
    }

    pub fn gained_json(&self) -> Json {
        Json::Arr(self.gained.iter().map(Item::to_json).collect())
    }
    pub fn lost_json(&self) -> Json {
        Json::Arr(self.lost.iter().map(Item::to_json).collect())
    }
    /// `[{file, role}]`: the files the own part names with no rights that a role gives rights on (C43, C46).
    pub fn overridden_json(&self) -> Json {
        Json::Arr(self.overridden_by.iter().map(|(f, r)| jx::obj(vec![("file", jx::s(f)), ("role", jx::s(r))])).collect())
    }

    /// `{gained, lost, overridden_by, level: {before, after, words}}`.
    pub fn json(&self, person: &str, db: &str) -> Json {
        jx::obj(vec![
            ("gained", self.gained_json()),
            ("lost", self.lost_json()),
            ("overridden_by", self.overridden_json()),
            (
                "level",
                jx::obj(vec![
                    ("before", self.level_before.map_or(Json::Null, |l| jx::s(l.name()))),
                    ("after", self.level_after.map_or(Json::Null, |l| jx::s(l.name()))),
                    ("words", jx::s(&self.level_words(person, db))),
                ]),
            ),
        ])
    }

    /// The losses in words, for a refusal.
    pub fn lost_words(&self) -> String {
        self.lost
            .iter()
            .map(|i| match i.kind {
                "level" => format!("the level {}", i.name),
                "os" => "the os grant".to_string(),
                "promote" => "the right to promote a deployment".to_string(),
                "decrypt" => format!("reading {} in clear", i.name),
                k => format!("{} {} ({})", k, if i.name == "*" { "every other" } else { &i.name }, i.rights.join(", ")),
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Is a change that gives MORE: a role whose level or any right rises.
pub fn role_widens(old: &Role, new: &Role) -> bool {
    if new.level > old.level {
        return true;
    }
    new.files.iter().any(|(f, r)| r.0 & !old.files.get(f).copied().unwrap_or(Rights::NONE).0 != 0)
}

// ---- a person reached by a role's change --------------------------------------------------------------------------------------------

/// One person's difference when a role changes.
#[derive(Debug, Clone)]
pub struct Reached {
    pub person: String,
    pub db: String,
    pub diff: Diff,
}

impl Reached {
    pub fn to_json(&self) -> Json {
        jx::obj(vec![("person", jx::s(&self.person)), ("db", jx::s(&self.db)), ("gained", self.diff.gained_json()), ("lost", self.diff.lost_json())])
    }
}

// ---- the system's roles -----------------------------------------------------------------------------------------------------------------

impl System {
    fn role_rows(&self, prefix: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
        let end = store::prefix_end(prefix.as_bytes());
        self.db.store().range(ks::ACTION_CONFIRMATIONS, Some(prefix.as_bytes()), end.as_deref(), store::Direction::Forward, None).unwrap_or_default()
    }

    fn read_roles(&self, scope: &Scope) -> Vec<Role> {
        let prefix = match scope {
            Scope::System => format!("{}system/", ROLES_PREFIX),
            Scope::Db(d) => format!("{}db/{}/", ROLES_PREFIX, d),
        };
        let mut v: Vec<Role> = self
            .role_rows(&prefix)
            .into_iter()
            .filter_map(|(_, x)| json::parse(std::str::from_utf8(&x).ok()?).ok())
            .filter_map(|j| Role::from_stored(scope.clone(), &j))
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// The roles defined in one scope; for the system, the three presets come first.
    pub fn roles_in(&self, scope: &Scope) -> Vec<Role> {
        let mut v = if *scope == Scope::System { presets() } else { Vec::new() };
        v.extend(self.read_roles(scope));
        v
    }

    /// One role of a scope (a preset answers for the system's), as stored.
    pub fn role(&self, scope: &Scope, name: &str) -> Option<Role> {
        if *scope == Scope::System {
            if let Some(p) = preset(name) {
                return Some(p);
            }
        }
        let v = self.db.store().get(ks::ACTION_CONFIRMATIONS, scope.key(name).as_bytes()).ok().flatten()?;
        Role::from_stored(scope.clone(), &json::parse(std::str::from_utf8(&v).ok()?).ok()?)
    }

    /// The role a grant in `db` means by `name`: the database's own first, else the system's (names are unique both ways).  A preset is
    /// never one (X4).
    pub fn role_in_db(&self, db: &str, name: &str) -> Option<Role> {
        self.role(&Scope::Db(db.to_string()), name).or_else(|| self.read_roles(&Scope::System).into_iter().find(|r| r.name == name))
    }

    /// Every database that has a role of that name: (the roles are unique both ways, so this finds a clash).
    fn name_taken(&self, scope: &Scope, name: &str) -> Option<Scope> {
        if preset(name).is_some() {
            return Some(Scope::System);
        }
        let all = self.role_rows(ROLES_PREFIX);
        for (k, _) in all {
            let k = String::from_utf8_lossy(&k).to_string();
            let rest = &k[ROLES_PREFIX.len()..];
            let (s, n) = if let Some(n) = rest.strip_prefix("system/") {
                (Scope::System, n.to_string())
            } else if let Some(r) = rest.strip_prefix("db/") {
                match r.rsplit_once('/') {
                    Some((d, n)) => (Scope::Db(d.to_string()), n.to_string()),
                    None => continue,
                }
            } else {
                continue;
            };
            if n == name && s != *scope {
                // a system role clashes with every database's; a database's with the system's and every other database's
                return Some(s);
            }
        }
        None
    }

    /// The effective rights of a grant in a database (the ONE place; `over` lays a changed role definition over the stored ones).
    pub fn effective_with(&self, g: &Grant, db: &str, over: Option<&Override>) -> Effective {
        effective_by(g, &|name| match over {
            Some(o) if o.name == name && (*o.scope == Scope::System || *o.scope == Scope::Db(db.to_string())) => o.role.cloned(),
            _ => self.role_in_db(db, name),
        })
    }

    pub fn grant_effective(&self, g: &Grant, db: &str) -> Effective {
        self.effective_with(g, db, None)
    }

    /// The effective rights of a person in a database (None: no grant).
    pub fn effective_of(&self, u: &crate::model::User, db: &str) -> Option<Effective> {
        u.grants.get(db).map(|g| self.grant_effective(g, db))
    }

    /// The people who hold a role, and where: `(person, db)`.
    pub fn role_holders(&self, scope: &Scope, name: &str) -> Vec<(String, String)> {
        let mut v = Vec::new();
        for u in self.users().unwrap_or_default() {
            for (d, g) in &u.grants {
                let in_scope = match scope {
                    Scope::System => true,
                    Scope::Db(x) => x == d,
                };
                if in_scope && g.held_roles().iter().any(|r| r == name) {
                    v.push((u.name.clone(), d.clone()));
                }
            }
        }
        v
    }

    /// What a change of one role would do to each person who holds it (Y14): before and after, per person per database.
    pub fn role_reach(&self, scope: &Scope, name: &str, new: Option<&Role>, is_program: &dyn Fn(&str, &str) -> bool) -> Vec<Reached> {
        let mut out = Vec::new();
        let over = Override { scope, name, role: new };
        for u in self.users().unwrap_or_default() {
            for (d, g) in &u.grants {
                let held = g.held_roles().iter().any(|r| r == name) && match scope {
                    Scope::System => true,
                    Scope::Db(x) => x == d,
                };
                if !held {
                    continue;
                }
                let (b, a) = (self.grant_effective(g, d), self.effective_with(g, d, Some(&over)));
                let isp = |n: &str| is_program(d, n);
                out.push(Reached { person: u.name.clone(), db: d.clone(), diff: diff(Some(&b), Some(&a), &isp) });
            }
        }
        out
    }

    /// Defines a new role (A10, A11): the name unique both ways (`role.exists`, 409), a valid one (`role.invalid`).  Audited as
    /// `role.defined`.
    pub fn role_define(&self, role: &Role, actor: &str, client: &str) -> Result<(), Refusal> {
        check_name(&role.name).map_err(|m| Refusal::new(422, "role.invalid", m))?;
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.role(&role.scope, &role.name).is_some() || self.name_taken(&role.scope, &role.name).is_some() {
            return Err(Refusal::new(409, "role.exists", format!("A role named {} exists already (a role name is unique across the system and every database). Choose another name.", role.name)));
        }
        let note = Note::new("role.defined", format!("role {} defined ({})", role.name, role.scope.text())).s("role", &role.name).s("scope", role.scope.text()).s("level", role.level.name());
        self.put_role_record(role, Some(&note), actor, client)
    }

    fn put_role_record(&self, role: &Role, note: Option<&Note>, actor: &str, client: &str) -> Result<(), Refusal> {
        let mut b = store::Batch::new();
        b.put(ks::ACTION_CONFIRMATIONS, role.scope.key(&role.name).as_bytes(), role.to_json().to_text().as_bytes());
        let entries: Vec<_> = note.map(|n| System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, &role.name, &n.to_json().to_text())).into_iter().collect();
        self.db.commit(b, &entries).map_err(|e| Refusal::new(500, "server.internal", format!("system database: {}", e)))
    }

    /// Changes a role: `expected` is the tag the caller read (a stale one is refused by the caller; checked again here under the lock).
    /// ONE audit entry, `role.changed`, lists each person reached and their diff (Y14, A17).
    pub fn role_change(&self, role: &Role, expected: Option<&str>, reached: &[Reached], actor: &str, client: &str) -> Result<(), Refusal> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(old) = self.role(&role.scope, &role.name) else { return Err(Refusal::new(404, "role.unknown", format!("There is no role {}.", role.name))) };
        if old.preset {
            return Err(Refusal::new(409, "role.preset", format!("{} is a preset: it is delivered with WebMV and is never edited or removed.", role.name)));
        }
        if let Some(e) = expected {
            if e != old.etag() {
                return Err(Refusal::new(412, "precondition.failed", "The role changed since you read it. Read it again and repeat the change."));
            }
        }
        let mut note = Note::new("role.changed", format!("role {} changed ({}); {} person(s) reached", role.name, role.scope.text(), reached.len())).s("role", &role.name).s("scope", role.scope.text()).s("level", role.level.name());
        note.params.push(("reached".into(), Json::Arr(reached.iter().map(Reached::to_json).collect())));
        self.put_role_record(role, Some(&note), actor, client)
    }

    /// Removes a role nobody holds (`role.in_use` 409 names the holders, never cascaded).
    pub fn role_remove(&self, scope: &Scope, name: &str, expected: Option<&str>, actor: &str, client: &str) -> Result<(), Refusal> {
        let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(old) = self.role(scope, name) else { return Err(Refusal::new(404, "role.unknown", format!("There is no role {}.", name))) };
        if old.preset {
            return Err(Refusal::new(409, "role.preset", format!("{} is a preset: it is delivered with WebMV and is never edited or removed.", name)));
        }
        if let Some(e) = expected {
            if e != old.etag() {
                return Err(Refusal::new(412, "precondition.failed", "The role changed since you read it. Read it again and repeat the removal."));
            }
        }
        let holders = self.role_holders(scope, name);
        if !holders.is_empty() {
            let people = Json::Arr(holders.iter().map(|(p, d)| jx::obj(vec![("person", jx::s(p)), ("db", jx::s(d))])).collect());
            return Err(Refusal::new(409, "role.in_use", format!("{} person(s) hold the role {}. Take it from them first.", holders.len(), name)).with("people", people));
        }
        let mut b = store::Batch::new();
        b.delete(ks::ACTION_CONFIRMATIONS, scope.key(name).as_bytes());
        let note = Note::new("role.removed", format!("role {} removed ({})", name, scope.text())).s("role", name).s("scope", scope.text());
        let e = System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, name, &note.to_json().to_text());
        self.db.commit(b, &[e]).map_err(|e| Refusal::new(500, "server.internal", format!("system database: {}", e)))
    }

    /// Whether a role is defined with this name anywhere (a grant's `roles` member is checked with `role_in_db`).
    pub fn role_name_in_use_anywhere(&self, name: &str) -> bool {
        self.name_taken(&Scope::Db(String::new()), name).is_some()
    }

    /// The system's roles and every database's, for the restore's role rule (`scope`, `role`).
    pub(crate) fn all_stored_roles(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.role_rows(ROLES_PREFIX)
    }

    /// Checks a grant's roles against the definitions: a name that is a preset is `role.preset`, one that is defined nowhere `role.unknown`.
    pub fn check_grant_roles(&self, g: &Grant, db: &str) -> Result<(), Refusal> {
        for r in g.held_roles() {
            if preset(r).is_some() {
                return Err(Refusal::new(422, "role.preset", format!("{} is a preset, not a role to hold beside a grant. Set the grant to the preset instead (a step of the ladder).", r)).with("role", jx::s(r)));
            }
            if self.role_in_db(db, r).is_none() {
                return Err(Refusal::new(422, "role.unknown", format!("There is no role {} (neither for the whole system nor in {}). Define it first.", r, db)).with("role", jx::s(r)));
            }
        }
        Ok(())
    }
}

/// Y5 / C5: what a grant may carry in this round: a non-empty default for files only as a preset's (no file named, none, read, or every right), a
/// default for programs only none or every right.  `rights.wide` 422 otherwise.
pub fn check_defaults(g: &Grant) -> Result<(), Refusal> {
    let (df, dp) = g.defaults();
    let read = Rights::of(&[Right::Read]);
    let wide = |m: &str| Refusal::new(422, "rights.wide", m.to_string());
    // (authz-b2 B2-7 d: files made later beside named files are allowed for a grant, with admin_grants_admin and the step-up)
    if g.promote && g.own_level() != Level::Developer {
        return Err(Refusal::new(422, "rights.invalid", "The promote right belongs to a developer: a user-level grant cannot carry it."));
    }
    if df != Rights::NONE && df != Rights::ALL && df != read {
        return Err(wide("The rights on every other file are none, read only, or every right."));
    }
    if dp != Rights::NONE && dp != Rights::ALL {
        return Err(wide("The rights on every other program are none or every right."));
    }
    Ok(())
}
