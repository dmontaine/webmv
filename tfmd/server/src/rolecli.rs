// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv role ...` (authz-a A16, C13): the named roles of the system and of each database, for the operator.  Everyday work on roles is the
//! studio's Roles page and the API; this is the operator's way in when the web is down, and for scripts.

use crate::admin::{actor, fail_or_usage, items_json, json_format, open_system_with, uerr, usage, Args};
use auth::jx;
use auth::rights::{self, Role, Scope};
use text::json::Json;

pub const ROLE_USAGE: &str = "Usage:
  wmv role list [--db DB] [--format json]       (the roles every database may give - the presets read_only, read_write, developer and the ones defined -
                                                  or, with --db, the roles defined in one database)
  wmv role show NAME [--db DB] [--format json]
  wmv role add NAME --level user|developer [--title TEXT] [--file FILE=right,right]... [--db DB]
  wmv role change NAME [--level user|developer] [--title TEXT] [--file FILE=right,right]... [--db DB] [--confirm-name NAME]
        (replaces the role; lists the people it reaches and what each gains and loses; a role in use that gains rights needs --confirm-name NAME)
  wmv role remove NAME [--db DB]                (refused while anyone holds it)
A named role only ADDS rights to what a person holds: a level and the rights on named files, never decrypt or os, never other roles.
Every subcommand takes [--data-dir DIR] [--key-file FILE].
These commands are local administration (root or the wmv user): they need no admin mode.";

fn rights_of(list: &str) -> Result<Json, String> {
    let mut v = Vec::new();
    for n in list.split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "none") {
        v.push(jx::s(n));
    }
    Ok(Json::Arr(v))
}

/// The body a role is made from, the flags laid over `base` (a role being changed) or nothing (a role being added).
fn body_of(a: &Args, name: &str, base: Option<&Role>) -> Result<Json, String> {
    let level = match (a.opt("level"), base) {
        (Some(l), _) => l.to_string(),
        (None, Some(b)) => b.level.name().to_string(),
        (None, None) => return Err(uerr("a role needs --level user or --level developer")),
    };
    let title = a.opt("title").map(str::to_string).or_else(|| base.map(|b| b.title.clone())).unwrap_or_default();
    let mut files: Vec<(String, Json)> = Vec::new();
    if a.opts.get("file").is_some() {
        for f in a.opts.get("file").into_iter().flatten() {
            let (file, rights) = f.split_once('=').ok_or("--file is FILE=right,right")?;
            files.push((file.to_string(), rights_of(rights)?));
        }
    } else if let Some(b) = base {
        files = b.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect();
    }
    Ok(jx::obj(vec![("name", jx::s(name)), ("title", jx::s(&title)), ("level", jx::s(&level)), ("files", Json::Obj(files))]))
}

fn scope_of(a: &Args) -> Scope {
    match a.opt("db") {
        Some(d) => Scope::Db(d.to_string()),
        None => Scope::System,
    }
}

fn refusal(r: rights::Refusal) -> String {
    r.detail
}

fn shown(r: &Role) -> String {
    let files: Vec<String> = r.files.iter().map(|(f, x)| format!("{}={}", f, if x.names().is_empty() { "none".to_string() } else { x.names().join(",") })).collect();
    let kind = if r.preset { "preset" } else if r.scope == Scope::System { "system" } else { "database" };
    format!("{}\t{}\t{}\t{}\t{}", r.name, r.level.name(), kind, if r.preset { format!("every file: {}", r.default_files.names().join(",")) } else { files.join(" ") }, r.title)
}

fn run_role_inner(a: &Args) -> Result<(), String> {
    let cmd = a.pos.first().map(String::as_str).unwrap_or("");
    let name = a.pos.get(1).map(String::as_str).unwrap_or("");
    let scope = scope_of(a);
    let (sys, _) = open_system_with(a, false, true)?;
    if let Scope::Db(d) = &scope {
        if !db::Paths::of(&a.data_dir().join(d)).data.exists() {
            return Err(format!("There is no database {} in {}. Name an existing one.", d, a.data_dir().display()));
        }
    }
    // a database role names that database's own files
    let check_files = |role: &Role| -> Result<(), String> {
        if let Scope::Db(d) = &role.scope {
            let dbase = sys.open_database(d)?.ok_or_else(|| format!("there is no database {}", d))?;
            let state = dbase.catalog().state();
            if let Some(f) = role.files.keys().find(|f| !state.files.contains_key(*f)) {
                return Err(format!("The database {} has no file {}. A database role names its own files.", d, f));
            }
        }
        Ok(())
    };
    match cmd {
        "list" => {
            let roles = sys.roles_in(&scope);
            if json_format(a)? {
                let items = roles
                    .iter()
                    .map(|r| {
                        let mut j = r.public_json();
                        if let Json::Obj(m) = &mut j {
                            m.push(("etag".into(), jx::s(&r.etag())));
                        }
                        j
                    })
                    .collect();
                oslayer::outln!("{}", items_json(items));
            } else {
                for r in &roles {
                    oslayer::outln!("{}", shown(r));
                }
            }
        }
        "show" => {
            let r = sys.role(&scope, name).ok_or_else(|| format!("There is no role {} here. `wmv role list` names them.", name))?;
            if json_format(a)? {
                oslayer::outln!("{}", r.public_json().to_text());
            } else {
                oslayer::outln!("{}", shown(&r));
            }
        }
        "add" => {
            let role = Role::from_body(scope.clone(), &body_of(a, name, None)?, None).map_err(refusal)?;
            check_files(&role)?;
            sys.role_define(&role, &actor(), "local").map_err(refusal)?;
            oslayer::outln!("defined the role {} ({})", role.name, role.scope.text());
        }
        "change" => {
            let old = sys.role(&scope, name).ok_or_else(|| format!("There is no role {} here. `wmv role list` names them.", name))?;
            if old.preset {
                return Err(format!("{} is a preset: it is never edited or removed.", name));
            }
            let new = Role::from_body(scope.clone(), &body_of(a, name, Some(&old))?, None).map_err(refusal)?;
            check_files(&new)?;
            let reached = sys.role_reach(&scope, name, Some(&new), &|_, _| false);
            let holders = sys.role_holders(&scope, name);
            if rights::role_widens(&old, &new) && !holders.is_empty() && a.opt("confirm-name") != Some(name) {
                return Err(format!("This edit gives {} person(s) more rights. Say --confirm-name {} to make it.", holders.len(), name));
            }
            sys.role_change(&new, Some(&old.etag()), &reached, &actor(), "local").map_err(refusal)?;
            oslayer::outln!("changed the role {} ({} person(s) reached)", name, reached.len());
            for r in &reached {
                oslayer::outln!("  {} in {}: gains {}; loses {}", r.person, r.db, r.diff.gained.len(), r.diff.lost.len());
            }
        }
        "remove" => {
            let old = sys.role(&scope, name).ok_or_else(|| format!("There is no role {} here. `wmv role list` names them.", name))?;
            if old.preset {
                return Err(format!("{} is a preset: it is never edited or removed.", name));
            }
            sys.role_remove(&scope, name, Some(&old.etag()), &actor(), "local").map_err(refusal)?;
            oslayer::outln!("removed the role {}", name);
        }
        _ => return Err(uerr(format!("unknown subcommand\n{}", ROLE_USAGE))),
    }
    Ok(())
}

pub fn run_role(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "level", "title", "file", "confirm-name", "format"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("role", &format!("{}\n{}", m, ROLE_USAGE)),
    };
    match run_role_inner(&a) {
        Ok(()) => 0,
        Err(m) => fail_or_usage("role", &m),
    }
}
