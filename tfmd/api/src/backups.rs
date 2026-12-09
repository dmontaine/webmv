// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Backups through the API (backup design 8): `POST /system/backups`, `GET /system/backups` and `GET
//! /system/backups/status`, for an administrator in admin mode.  Nothing here takes a server path (`--from` and `--out`
//! are the command line's), and nothing can switch open backups on: `backup_security` is set at the terminal only.

use crate::err::{ApiError, ApiResult};
use crate::users::actor_of;
use crate::Ctx;
use auth::backups::{entry_json, made_json};
use auth::jx::{self, Get};
use auth::restores::{RestoreError, RestoreRequest, TargetText};
use db::backup::{names, BackupError, Kind};
use http::Response;
use text::json::Json;

fn status_code(e: &BackupError) -> (u16, &'static str) {
    (e.kind.status(), e.kind.code())
}

fn problem_of(name: &str, e: &BackupError) -> ApiError {
    let m = e.message.clone();
    let p = match &e.kind {
        Kind::NotFound => ApiError::new(404, "backup.not_found", m),
        Kind::Busy => ApiError::new(409, "backup.busy", m),
        Kind::Space { .. } => ApiError::new(507, "backup.space", m),
        Kind::Refused | Kind::Failed | Kind::Unchecked => ApiError::new(500, "backup.failed", m),
        Kind::RestoreNotFound => ApiError::new(404, "restore.not_found", m),
        Kind::RestoreExpired => ApiError::new(410, "restore.expired", m),
        Kind::RestoreReplaced => ApiError::new(410, "restore.replaced", m),
        Kind::TimeAmbiguous => ApiError::new(422, "restore.time_ambiguous", m),
        Kind::TimeRange => ApiError::new(422, "restore.time_range", m),
        Kind::Gap { from, to } => ApiError::new(409, "restore.gap", m).with("from", jx::n(*from)).with("to", jx::n(*to)),
        Kind::MasterKey { id } => ApiError::new(409, "restore.master_key", m).with("master_key_id", jx::s(id)),
        Kind::Ledger => ApiError::new(409, "restore.ledger", m),
        Kind::Exists => ApiError::new(409, "db.exists", m),
    };
    p.with("database", jx::s(name))
}

/// `POST /system/backups`: `{"databases": ["main"]}` or `{"all": true}` - a backup of each, verified before it has its
/// name, the system database last.  `201` with the backups made; a failure is the problem of the first that failed, with
/// the backups that were made in `items` and every failure in `failures`.
pub fn create(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::BackupMake), "Making a backup is administration.")?;
    let actor = actor_of(id);
    let client = ctx.client.clone();
    let b = ctx.json_body()?;
    // no route takes a server path, and an unknown member is refused, never ignored
    if let Json::Obj(members) = &b {
        if let Some((k, _)) = members.iter().find(|(k, _)| k != "databases" && k != "all") {
            return Err(ApiError::bad(format!("The member {} is not one this route takes. It takes databases (a list of names) or all (true), nothing else: a backup is never given a path.", k)).with("pointer", jx::s(&format!("/{}", k))));
        }
    }
    let all = match b.get("all") {
        None => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The member all is true or false. Send one of those.").with("pointer", jx::s("/all"))),
    };
    let wanted: Vec<String> = match b.get("databases") {
        None => Vec::new(),
        Some(Json::Arr(items)) => {
            let mut v = Vec::new();
            for (i, it) in items.iter().enumerate() {
                match it {
                    Json::Str(s) if names::valid_db_name(s) => v.push(s.clone()),
                    _ => {
                        return Err(ApiError::bad("A database name is 1 to 64 characters: lower-case letters, digits, '_', '-' and '.' (the system database is system).").with("pointer", jx::s(&format!("/databases/{}", i))));
                    }
                }
            }
            v
        }
        Some(_) => return Err(ApiError::bad("The member databases is a list of database names.").with("pointer", jx::s("/databases"))),
    };
    if all && !wanted.is_empty() {
        return Err(ApiError::bad("Send either all or databases, not both."));
    }
    if !all && wanted.is_empty() {
        return Err(ApiError::bad("Say which databases to back up: {\"databases\": [\"main\"]}, or {\"all\": true} for every database (the system database last)."));
    }
    let sys = ctx.api.sys.clone();
    let targets = if all { sys.backup_all_names() } else { wanted };
    let mut made = Vec::new();
    let mut failures: Vec<(String, BackupError)> = Vec::new();
    for (name, r) in sys.backup_many(&targets, &actor, &client) {
        match r {
            Ok(m) => made.push(made_json(&m)),
            Err(e) => failures.push((name, e)),
        }
    }
    if let Some((name, e)) = failures.first() {
        let list: Vec<Json> = failures.iter().map(|(n, e)| jx::obj(vec![("database", jx::s(n)), ("code", jx::s(status_code(e).1)), ("detail", jx::s(&e.message))])).collect();
        return Err(problem_of(name, e).with("items", Json::Arr(made)).with("failures", Json::Arr(list)));
    }
    Ok(Response::new(201).json(jx::obj(vec![("items", Json::Arr(made)), ("next", Json::Null)]).to_text()))
}

fn restore_problem(db: &str, e: RestoreError) -> ApiError {
    match e {
        RestoreError::Usage(m) => ApiError::bad(m),
        RestoreError::Backup(b) => problem_of(db, &b),
    }
}

/// The restore routes are for an administrator at the machine's side of the web: never the system database, whose people,
/// tokens and settings are restored from the machine only (`403 permission.denied`, reason `machine`).
fn machine_only(db: &str) -> ApiError {
    ApiError::denied("machine", format!("The system database holds the people, the tokens and the settings, so it is restored from the machine only, never through the API: run `wmv backup restore {} ...` and `wmv backup swap {} ID` there.", db, db))
}

/// `POST /system/restores`: `{"db": "main", "to" | "before" | "latest" | "backup": ..., "as": "copy"}` - prepares a restore
/// of the database (a copy beside the live one, checked), or makes a database `as` from the backups.  201 with the
/// summary.  No member takes a server path: `from` and `out` are the command line's.
pub fn restore_create(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::BackupRestore), "Preparing a restore is administration.")?;
    let actor = actor_of(id);
    let client = ctx.client.clone();
    let b = ctx.json_body()?;
    let Json::Obj(members) = &b else { return Err(ApiError::bad("The body is an object: {\"db\": \"main\", \"latest\": true}.")) };
    // the system database is the machine's, whatever else the body says
    if matches!(b.get("db"), Some(Json::Str(d)) if d == names::SYSTEM) {
        return Err(machine_only(names::SYSTEM));
    }
    const KNOWN: &[&str] = &["db", "to", "before", "latest", "backup", "as"];
    if let Some((k, _)) = members.iter().find(|(k, _)| !KNOWN.contains(&k.as_str())) {
        return Err(ApiError::bad(format!("The member {} is not one this route takes. It takes db, one of to, before, latest or backup, and as, nothing else: a restore is never given a path.", k)).with("pointer", jx::s(&format!("/{}", k))));
    }
    let db = match b.get("db") {
        Some(Json::Str(d)) if names::valid_db_name(d) => d.clone(),
        _ => return Err(ApiError::bad("The member db is the name of the database to restore: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.'.").with("pointer", jx::s("/db"))),
    };
    let modes: Vec<&str> = KNOWN[1..5].iter().copied().filter(|k| b.get(k).is_some()).collect();
    if modes.len() != 1 {
        return Err(ApiError::bad("Say what to restore to with exactly one of to (a time), before (a transaction number), latest (true) or backup (a stamp).").with("pointer", jx::s("/")));
    }
    let target = match modes[0] {
        "to" => match b.get("to") {
            Some(Json::Str(t)) => TargetText::To(t.clone()),
            _ => return Err(ApiError::bad("The member to is a time: RFC 3339 with an offset, or a local time in the database's zone.").with("pointer", jx::s("/to"))),
        },
        "before" => match b.get("before") {
            Some(Json::Num(n)) if n.parse::<u64>().is_ok() => TargetText::Before(n.parse().unwrap_or(0)),
            _ => return Err(ApiError::bad("The member before is a transaction number (a whole number).").with("pointer", jx::s("/before"))),
        },
        "latest" => match b.get("latest") {
            Some(Json::Bool(true)) => TargetText::Latest,
            _ => return Err(ApiError::bad("The member latest is true.").with("pointer", jx::s("/latest"))),
        },
        _ => match b.get("backup") {
            Some(Json::Str(s)) if names::valid_stamp(s) => TargetText::Backup(s.clone()),
            _ => return Err(ApiError::bad("The member backup is a backup stamp, YYYYMMDD-HHMMSS (GET /api/v1/system/backups lists them).").with("pointer", jx::s("/backup"))),
        },
    };
    let as_name = match b.get("as") {
        None => None,
        Some(Json::Str(a)) if names::valid_new_db_name(a) => Some(a.clone()),
        Some(_) => return Err(ApiError::bad("The member as is the name of the new database: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.', not system, not ending in .prepared and without .before-restore-.").with("pointer", jx::s("/as"))),
    };
    // authz-b1 W15: a COPY (a new database) needs db_create_drop as well
    if as_name.is_some() {
        ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::DbCreateDrop), "")?;
    }
    let sys = ctx.api.sys.clone();
    // authz-b2 F2, B2-9: a database made now inherits no administrator from an earlier database of the same name
    if let Some(n) = &as_name {
        sys.clear_db_admin_name(n, &actor, &client).map_err(ApiError::internal)?;
    }
    let r = RestoreRequest { db: &db, target, as_name: as_name.as_deref(), from: None };
    let answer = sys.restore_prepare(&r, &actor, &client).map_err(|e| restore_problem(&db, e))?;
    Ok(Response::new(201).json(answer.to_text()))
}

/// `POST /system/restores/{id}/swap`: `{"db": "main", "exactly": false}` - puts the prepared copy in place of the live
/// database (the old data kept in `main.before-restore-STAMP`).  200 with the swap's summary.
pub fn restore_swap(ctx: &mut Ctx) -> ApiResult<Response> {
    let ident = ctx.ident()?;
    // authz-b1 W15: a swap replaces a live database (it can roll back settings, trust and grants): backup_restore and admin_grants_admin
    ident.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::BackupRestore), "Swapping a restore in is administration.")?;
    ident.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let actor = actor_of(ident);
    let client = ctx.client.clone();
    let rid = ctx.param("id").to_string();
    let b = ctx.json_body()?;
    let Json::Obj(members) = &b else { return Err(ApiError::bad("The body is an object: {\"db\": \"main\"}.")) };
    // decided before the restore id is looked up
    if matches!(b.get("db"), Some(Json::Str(d)) if d == names::SYSTEM) {
        return Err(machine_only(names::SYSTEM));
    }
    if let Some((k, _)) = members.iter().find(|(k, _)| k != "db" && k != "exactly") {
        return Err(ApiError::bad(format!("The member {} is not one this route takes. It takes db (the database the restore id belongs to) and exactly (true or false), nothing else.", k)).with("pointer", jx::s(&format!("/{}", k))));
    }
    let db = match b.get("db") {
        Some(Json::Str(d)) if names::valid_db_name(d) => d.clone(),
        _ => return Err(ApiError::bad("The member db names the database the restore id belongs to.").with("pointer", jx::s("/db"))),
    };
    let exactly = match b.get("exactly") {
        None => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The member exactly is true or false.").with("pointer", jx::s("/exactly"))),
    };
    let sys = ctx.api.sys.clone();
    let answer = sys.restore_swap(&db, &rid, exactly, &actor, &client).map_err(|e| restore_problem(&db, e))?;
    Ok(Response::new(200).json(answer.to_text()))
}

/// `GET /system/backups?db=NAME`: the backups, newest first within each database.
pub fn list(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::BackupMake), "Listing the backups is administration.")?;
    let db = ctx.req.query_param("db");
    if let Some(d) = &db {
        if !names::valid_db_name(d) {
            return Err(ApiError::bad("The db is a database name: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.'.").with("field", jx::s("db")));
        }
    }
    let items: Vec<Json> = ctx.api.sys.backup_entries(db.as_deref()).iter().map(entry_json).collect();
    crate::paging::respond_list(ctx, items)
}

/// `GET /system/backups/status`: per database the newest backup and what needs attention, with its remedy; the schedule.
pub fn status(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::BackupMake), "The backup status is administration.")?;
    let mut doc = ctx.api.sys.backup_status_json(names::ms_now());
    // authz-a X13: a job whose owner lacks the run right of its program stands as a health entry until it is put right
    let jobs = crate::progs::run_right_health(ctx.api);
    if let Json::Obj(members) = &mut doc {
        if let Some((_, Json::Arr(h))) = members.iter_mut().find(|(k, _)| k == "health") {
            h.extend(jobs);
        }
    }
    Ok(Response::new(200).json(doc.to_text()))
}
