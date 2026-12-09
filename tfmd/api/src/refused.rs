// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A refused write leaves its entry.  Every attempt to write a record that is refused - whatever the reason (the person's rights, a
//! member the route does not take, a field not on the form, a stale ETag, a rule of the catalog) and whichever door it came through
//! (the API, an app, a batch, an agent, a call or a job) - leaves exactly ONE entry in the database's audit trail: who, which door,
//! which file and record, the refusal's code and status.  Never the values that were refused.  An accepted write leaves what it always
//! did (the transaction layer's entry); a refused READ is not audited by this round.
//!
//! One place for the routes: `Api::handle_request` calls `note_route` with the final answer of every request, so a refusal that is added
//! tomorrow is covered the day it is added.  The doors that refuse before they reach a route (the agent's tools, a program's file access
//! in the programs crate) call the same entry builder.

use crate::dbs::DbHandle;
use crate::err::ApiError;
use crate::routes::Route;
use crate::Ctx;
use auth::jx::Get;
use journal::audit::{self, Action, Entry, Outcome};
use text::json::{self, Json};

/// The routes that write records (a refusal of any of them is audited as a refused write).
const WRITE_ROUTES: &[&str] = &["createRecord", "putRecord", "patchRecord", "deleteRecord", "batch", "appPutRecord", "appPatchRecord", "appDeleteRecord", "appBatch", "bulkRun", "bulkUndo"];

/// True for a refusal that is not a refused write: the request did not reach the data (a busy server, a rate limit) or was already
/// noted where it was made (a stale write, `record.conflict`, has its entry since the data health counts it).
fn not_a_refusal(e: &ApiError) -> bool {
    !(400..500).contains(&e.status) || e.status == 401 || e.status == 429 || matches!(&*e.code, "record.conflict" | "backup.busy" | "server.busy" | "rate.limited")
}

/// The entry of one refused write: `door` names how it came (`api`, `app`, `mcp`, `call`, `job`), `ks` the file (0 when it is not known),
/// `id` the record.
#[allow(clippy::too_many_arguments)]
pub(crate) fn entry(database: &str, actor: &str, client: &str, door: &str, file: &str, ks: u32, id: &[u8], delete: bool, code: &str, status: u16, what: &str) -> Entry {
    let note = auth::Note::new("write.refused", format!("a write was refused: {}", code)).s("door", door).s("file", file).s("refusal", code).n("status", status as u64).s("what", what);
    Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: actor.to_string(),
        client: client.to_string(),
        database: database.to_string(),
        file: ks,
        record_id: id.to_vec(),
        fields: Vec::new(),
        action: if delete { Action::Delete } else { Action::Write },
        outcome: if status == 403 { Outcome::Denied } else { Outcome::Failed },
        before: None,
        after: Some(note.to_json().to_text().into_bytes()),
    }
}

/// Notes the refusal `e` of a request for `route`, when the route writes records and the person and the database are known.  Best
/// effort: a journal that cannot be written changes nothing for the caller, who gets the refusal either way.
pub(crate) fn note_route(ctx: &Ctx, route: &Route, e: &ApiError) {
    if not_a_refusal(e) || !WRITE_ROUTES.contains(&route.id) {
        return;
    }
    let (Some(dbh), Some(p)) = (ctx.db.as_ref(), ctx.p.as_ref()) else { return };
    let app = route.id.starts_with("app");
    let door = if ctx.mcp {
        "mcp"
    } else if app {
        "app"
    } else {
        "api"
    };
    // the file: the one the route's path names; an app route names a form, whose file the live version knows
    // a batch refused whole names the item that was refused (its file and record), else its first
    let item = if route.id == "batch" {
        let body = std::str::from_utf8(&ctx.req.body).ok().and_then(|t| json::parse(t).ok());
        let at = e.extra.iter().find(|(k, _)| k == "index").and_then(|(_, v)| if let Json::Num(n) = v { n.parse::<usize>().ok() } else { None }).unwrap_or(0);
        body.and_then(|b| b.arr("items").and_then(|a| a.get(at).cloned()))
    } else {
        None
    };
    let (name, ks) = match ctx.file.as_ref() {
        Some(f) => (f.name.clone(), f.ks),
        None => {
            let named = if let Some(i) = &item {
                i.str("file").map(str::to_string)
            } else if app {
                crate::apps::form_file(dbh, ctx.param("form"))
            } else {
                Some(ctx.param("file").to_string()).filter(|f| !f.is_empty())
            };
            match named {
                Some(n) => {
                    let ks = dbh.file(&n).ok().flatten().map_or(0, |f| f.ks);
                    (n, ks)
                }
                None => (String::new(), 0),
            }
        }
    };
    let id: Vec<u8> = match route.id {
        "batch" => item.as_ref().and_then(|i| i.str("id")).unwrap_or("batch").as_bytes().to_vec(),
        "appBatch" => b"batch".to_vec(),
        "bulkRun" | "bulkUndo" => b"bulk".to_vec(),
        _ => ctx.param("id").as_bytes().to_vec(),
    };
    let what = format!("{} {}", route.method, route.id);
    let _ = dbh.audit_append(&[entry(&dbh.name, &p.actor(), &ctx.client, door, &name, ks, &id, route.method == "DELETE", &e.code, e.status, &what)]);
}

/// The routes of the graded-rights doors (authz-a C33): a refusal by any of them leaves ONE entry.
const RIGHTS_ROUTES: &[&str] = &["putGrant", "getGrant", "deleteGrant", "getUserRights", "listRoles", "createRole", "updateRole", "deleteRole", "listDbRoles", "createDbRole", "updateDbRole", "deleteDbRole", "sayRights"];

/// Notes the refusal `e` of a graded-rights route (C33, C36, C38): one entry, outcome denied for every refusal, code the refusal's own,
/// in the trail of the request's scope (`/system/...` the system audit, `/dbs/{db}/...` that database's, even when the gate refused before
/// the database was opened).  Only an ANSWERED preview writes none, and an answer never reaches here.
pub(crate) fn note_rights(ctx: &Ctx, route: &Route, e: &ApiError) {
    // authz-b1 W14: a refusal by privilege (or by the last-holder guard) of ANY admin door is audited the same way
    let by_privilege = e.reason() == Some("privilege") || e.code == "admin.last_holder" || e.code == "rights.self" || e.code == "admin.privilege_unknown";
    if not_a_refusal(e) || !(RIGHTS_ROUTES.contains(&route.id) || by_privilege) {
        return;
    }
    let Ok(id) = ctx.ident() else { return };
    let actor = crate::users::actor_of(id);
    let what = format!("{} {}", route.method, route.id);
    let mut note = auth::Note::new(&e.code, e.detail.clone()).s("door", "api").s("refusal", &e.code).n("status", e.status as u64).s("what", &what);
    if let Some(p) = e.privilege {
        note = note.s("privilege", p);
    }
    if route.path.starts_with("/dbs/") {
        let opened = match ctx.db.as_ref() {
            Some(d) => Some(d.clone()),
            None => ctx.api.dbs.get(ctx.param("db")).ok().flatten(),
        };
        if let Some(dbh) = opened {
            let mut en = entry(&dbh.name, &actor, &ctx.client, "api", "", 0, b"", route.method == "DELETE", &e.code, e.status, &what);
            en.after = Some(note.to_json().to_text().into_bytes());
            en.outcome = Outcome::Denied;
            let _ = dbh.audit_append(&[en]);
            return;
        }
    }
    let outcome = Outcome::Denied;
    // C38: the viewer's members seq, at, actor, client, session, action, outcome, code, detail, params, file, id, fields - the refusal's code in `code`,
    // the file null and the id empty (the request names no record)
    let _ = ctx.api.sys.audit_note(&actor, &ctx.client, Action::Write, outcome, "", &note);
}

/// Notes one item of a non-atomic batch that was refused (the whole request answers 200 with the item's problem).
pub(crate) fn note_item(ctx: &Ctx, dbh: &DbHandle, door: &str, file: &str, id: &str, delete: bool, e: &ApiError) {
    if not_a_refusal(e) {
        return;
    }
    let Some(p) = ctx.p.as_ref() else { return };
    let ks = if file.is_empty() { 0 } else { dbh.file(file).ok().flatten().map_or(0, |f| f.ks) };
    let _ = dbh.audit_append(&[entry(&dbh.name, &p.actor(), &ctx.client, door, file, ks, id.as_bytes(), delete, &e.code, e.status, "a batch item")]);
}

/// What an agent's write tool that was refused leaves in the database it named: one entry, the tool as the door.
pub(crate) fn note_agent(api: &crate::Api, db: &str, actor: &str, client: &str, tool: &str, file: &str, id: &str, code: &str) {
    let Ok(Some(dbh)) = api.dbs.get(db) else { return };
    let ks = if file.is_empty() { 0 } else { dbh.file(file).ok().flatten().map_or(0, |f| f.ks) };
    let status = crate::registry::find(code).map_or(403, |p| p.status);
    let _ = dbh.audit_append(&[entry(&dbh.name, actor, client, "mcp", file, ks, id.as_bytes(), tool == "delete_record", code, status, tool)]);
}
