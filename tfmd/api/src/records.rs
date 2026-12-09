// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Records (interface step V1): list, read, create (`POST` next id, `PUT` with `If-None-Match: *`), replace (`PUT` with
//! `If-Match`), change part of (`PATCH`), delete, and the all-or-nothing transaction.  Every answer that shows a record shows
//! the one record shape (`recshape.rs`) and carries its keyed ETag; preconditions are the `If-Match` / `If-None-Match` headers
//! (inside a transaction, an item's `if_match` / `if_none_match`).

use crate::dbs::{DbHandle, FileInfo};
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::recshape::{Lens, Shown};
use crate::Ctx;
use auth::jx::{self, Get};
use auth::{Principal, Right};
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use locks::{LockManager, Mode, Target};
use std::collections::BTreeSet;
use std::time::Duration;
use store::{Direction, Reader};
use text::json::Json;

/// Runs `f` with the caller's lock-holding transaction session for this database. Requests of
/// one session take turns here, which is what makes the session's locks its own.
pub(crate) fn with_txn<R>(ctx: &Ctx, f: impl FnOnce(&mut txn::Session, &LockManager) -> ApiResult<R>) -> ApiResult<R> {
    let ident = ctx.ident()?;
    let (dbh, p) = (ctx.dbh()?, ctx.principal()?);
    // A catalog change made by another process (the command line) must reach the indexes and
    // integrity rules that this write goes through.
    dbh.catalog_state()?;
    let mut m = ident.session.txns.lock().unwrap_or_else(|e| e.into_inner());
    if !ident.session.alive() {
        return Err(ApiError::new(401, "auth.required", "The session has ended. Sign in again."));
    }
    // a session kept from before a restore's swap belongs to the files that were replaced: it is dropped (its locks end)
    if m.get(&dbh.name).is_some_and(|s| !s.is_of(dbh.db.txn())) {
        m.remove(&dbh.name);
    }
    let s = m.entry(dbh.name.clone()).or_insert_with(|| dbh.db.session());
    s.set_identity(&p.actor(), &ctx.client);
    // DF-74: the person's readable files, what a refusal may name and what a checked ref may point at
    s.set_readable(Some(person_readable(ctx)?));
    let r = f(s, dbh.db.locks());
    // (S8) the session persists across requests: a path that forgets to set the predicate is closed, never the last caller's
    s.set_readable(None);
    r
}

/// The files the request's person may read, as the transaction layer asks it (DF-74): decided by `facts::may` at the request's door.
pub(crate) fn person_readable(ctx: &Ctx) -> ApiResult<txn::Readable> {
    let (door, p, db) = (ctx.door(), ctx.principal()?.clone(), ctx.dbh()?.name.clone());
    Ok(std::sync::Arc::new(move |file: &str| crate::facts::may(door, &p, auth::Right::Read, &db, file)))
}

/// An id named to find, lock or delete a record: lenient, so a record stored before the id rule can still be
/// reached and removed.
pub(crate) fn valid_id(id: &str) -> ApiResult<Vec<u8>> {
    if id.is_empty() || id.len() > catalog::idrule::MAX_ID_BYTES || id.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(ApiError::new(422, "record.bad_id", "A record id has 1 to 4096 bytes and no control characters. Use another id.").with("id", jx::s(id)));
    }
    // Ids are NFC: the record is stored under this spelling, and a sealed value is bound to it.
    Ok(text::normalize::nfc(id).into_bytes())
}

/// An id a record is to be WRITTEN under: the one id rule (`catalog::idrule`), the same on every path that writes one.
pub(crate) fn valid_write_id(id: &str) -> ApiResult<Vec<u8>> {
    if catalog::idrule::check(id).is_err() {
        return Err(ApiError::new(422, "record.bad_id", "A record id has 1 to 4096 bytes and no control characters. Use another id.").with("id", jx::s(id)));
    }
    Ok(text::normalize::nfc(id).into_bytes())
}

/// The record in the canonical JSON form, as an object (no trailing newline), with the numbers
/// of masked fields when there are any.
pub(crate) fn record_json(id: &[u8], data: &[u8], masked: &[u32]) -> Vec<u8> {
    let mut line = record::encode_line(id, data);
    line.truncate(line.len() - 2); // "}\n"
    if !masked.is_empty() {
        line.extend_from_slice(b",\"masked\":[");
        line.extend_from_slice(masked.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",").as_bytes());
        line.push(b']');
    }
    line.push(b'}');
    line
}

/// The `fields` of a write body (a named object, or in the raw view a list of fields); the `id`, when the body has one, is the
/// path's.  A precondition is a header, never a member of the body.
fn body_fields(b: &Json, url_id: Option<&[u8]>) -> ApiResult<Json> {
    body_fields_in(b, url_id, false, false)
}

/// As `body_fields`; `item` is true for an item of a transaction, which carries its own `if_match` / `if_none_match`; `same_key` is
/// true for the change of a record (`PATCH`), which may also carry the parts of its same-key members.
fn body_fields_in(b: &Json, url_id: Option<&[u8]>, item: bool, same_key: bool) -> ApiResult<Json> {
    if let (Some(i), Some(u)) = (b.str("id"), url_id) {
        if text::normalize::nfc(i).as_bytes() != u {
            return Err(ApiError::new(422, "record.id_mismatch", "The id in the body differs from the id in the path. Send the same id in both, or leave it out of the body."));
        }
    }
    if b.get("etag").is_some() || (!item && (b.get("if_match").is_some() || b.get("if_none_match").is_some())) {
        return Err(ApiError::bad("A precondition is a header, not a member of the body. Send If-Match or If-None-Match."));
    }
    // a member this write does not know is refused, never ignored: a misspelt `fields` would otherwise write nothing and say nothing
    let known: &[&str] = if item {
        &["op", "file", "id", "fields", "if_match", "if_none_match"]
    } else if same_key {
        &["id", "fields", "same_key"]
    } else {
        &["id", "fields"]
    };
    if let Json::Obj(members) = b {
        if let Some((k, _)) = members.iter().find(|(k, _)| !known.contains(&k.as_str())) {
            return Err(ApiError::bad(format!("The body has a member this write does not know: {}. It takes {}; nothing was written.", k, known.join(", "))).with("member", jx::s(k)));
        }
    }
    match b.get("fields") {
        Some(f @ (Json::Obj(_) | Json::Arr(_))) => Ok(f.clone()),
        _ => Err(ApiError::new(422, "record.not_canonical", "The record is not in the canonical form. Send its fields as an object of field names.")),
    }
}

/// Records one read of a record in the audit journal (the file is sensitive).
fn audit_read(ctx: &Ctx, file: &FileInfo, id: &[u8], fields: Vec<u32>) -> ApiResult<()> {
    let (dbh, p) = (ctx.dbh()?, ctx.principal()?);
    dbh.audit_append(&[read_entry(ctx, dbh, p, file, id, fields)]).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
    Ok(())
}

fn read_entry(ctx: &Ctx, dbh: &DbHandle, p: &Principal, file: &FileInfo, id: &[u8], fields: Vec<u32>) -> Entry {
    Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: p.actor(),
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: file.ks,
        record_id: id.to_vec(),
        fields,
        action: Action::Read,
        outcome: Outcome::Success,
        before: None,
        after: None,
    }
}

fn record_response(shown: &Shown, status: u16) -> Response {
    Response::new(status).header("ETag", &shown.etag).json(shown.to_text())
}

pub fn list_records(ctx: &mut Ctx) -> ApiResult<Response> {
    // the format of the answer is chosen by Accept: CSV and NDJSON are streamed whole from one snapshot (exports.rs), JSON pages
    if let Some(format) = crate::exports::negotiate(ctx)? {
        return crate::exports::stream(ctx, format);
    }
    let (dbh, p, file) = (ctx.dbh()?, ctx.principal()?, ctx.file()?);
    if ctx.req.query_param("after").is_some() {
        return Err(ApiError::bad("The after parameter is retired. Ask for the next page with cursor, the next value of the previous answer."));
    }
    let page = paging::page_req(ctx)?;
    let mut from = match &page.cursor {
        None => None,
        Some(c) => {
            let id = c.strip_prefix("k:").ok_or_else(|| ApiError::bad("The cursor is not valid for this list. Use the next value of the previous answer exactly as it was given."))?;
            let mut k = id.as_bytes().to_vec();
            k.push(0);
            Some(k)
        }
    };
    // Search by id: only ids that start with the prefix.
    let mut to = None;
    if let Some(p) = ctx.req.query_param("prefix").filter(|p| !p.is_empty()) {
        let p = p.into_bytes();
        to = store::prefix_end(&p);
        if from.as_ref().is_none_or(|f| *f < p) {
            from = Some(p);
        }
    }
    let raw = ctx.raw_view()?;
    let lens = Lens::of(ctx)?;
    lens.check_view(raw)?;
    let wanted = fields_param(ctx, &lens, raw)?;
    let mut rows = match ctx.req.query_param("where").filter(|w| !w.trim().is_empty()) {
        // a condition: the records that satisfy it (read in one snapshot), in id order, from the cursor
        Some(w) => {
            let ids = crate::bulk::matching_ids(ctx, &file.name, &w)?;
            let mut rows = Vec::new();
            for id in ids {
                if from.as_ref().is_some_and(|f| id.as_slice() < f.as_slice()) || to.as_ref().is_some_and(|t| id.as_slice() >= t.as_slice()) {
                    continue;
                }
                if let Some(d) = dbh.db.store().get(file.ks, &id)? {
                    rows.push((id, d));
                }
                if rows.len() > page.size {
                    break;
                }
            }
            rows
        }
        None => dbh.db.store().range(file.ks, from.as_deref(), to.as_deref(), Direction::Forward, Some(page.size + 1))?,
    };
    let more = rows.len() > page.size;
    rows.truncate(page.size);
    let mut items = Vec::new();
    let mut entries = Vec::new();
    for (id, stored) in &rows {
        let shown = lens.show(id, stored, raw)?;
        if file.sensitive {
            entries.push(read_entry(ctx, dbh, p, file, id, shown.clear.clone()));
        }
        items.push(match &wanted {
            Some(w) => project(shown.json, w),
            None => shown.json,
        });
    }
    if !entries.is_empty() {
        dbh.audit_append(&entries).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
    }
    let next = match rows.last() {
        Some((id, _)) if more => Some(format!("k:{}", String::from_utf8_lossy(id))),
        _ => None,
    };
    Ok(paging::respond(ctx, items, next).header("Vary", "Accept"))
}

pub fn get_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, file) = (ctx.dbh()?, ctx.file()?);
    let id = valid_id(ctx.param("id"))?;
    let raw = ctx.raw_view()?;
    let lens = Lens::of(ctx)?;
    lens.check_view(raw)?;
    let Some(stored) = dbh.db.store().get(file.ks, &id)? else {
        return Err(ApiError::new(404, "record.not_found", "There is no such record."));
    };
    let wanted = fields_param(ctx, &lens, raw)?;
    let shown = lens.show(&id, &stored, raw)?;
    if file.sensitive {
        audit_read(ctx, file, &id, shown.clear.clone())?;
    }
    // a partial record carries the whole record's ETag
    Ok(match wanted {
        Some(w) => Response::new(200).header("ETag", &shown.etag).json(project(shown.json, &w).to_text()),
        None => record_response(&shown, 200),
    })
}

/// `?fields=A,B`: the canonical names of the fields asked for (None when the parameter is absent).  An unknown field is
/// `field.unknown`; the raw view has no names to ask for.
pub(crate) fn fields_param(ctx: &Ctx, lens: &Lens, raw: bool) -> ApiResult<Option<Vec<String>>> {
    let Some(v) = ctx.req.query_param("fields").filter(|v| !v.trim().is_empty()) else { return Ok(None) };
    if raw {
        return Err(ApiError::bad("The fields parameter names described fields; it cannot go with ?view=raw. Leave one of them out."));
    }
    lens.check_view(false)?;
    let known = lens.field_types();
    let mut out: Vec<String> = Vec::new();
    for n in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        lens.check_field_name(n)?;
        if let Some((canon, _)) = known.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)) {
            if !out.contains(canon) {
                out.push(canon.clone());
            }
        }
    }
    Ok(Some(out))
}

/// A record shown whole, cut to the fields asked for: `id` and `etag` stay (the ETag is the whole record's), `fields`, `masked` and
/// `invalid` keep only those fields.
pub(crate) fn project(j: Json, wanted: &[String]) -> Json {
    let Json::Obj(items) = j else { return j };
    Json::Obj(
        items
            .into_iter()
            .map(|(k, v)| {
                let v = match (k.as_str(), v) {
                    ("fields" | "invalid", Json::Obj(m)) => Json::Obj(m.into_iter().filter(|(n, _)| wanted.contains(n)).collect()),
                    ("masked", Json::Arr(a)) => Json::Arr(a.into_iter().filter(|x| matches!(x, Json::Str(s) if wanted.contains(s))).collect()),
                    (_, v) => v,
                };
                (k, v)
            })
            .collect(),
    )
}

/// `POST .../records/get {ids, fields?}`: several records by id: `{items, missing}`.  The read scope; an id that is no record is in
/// `missing`, not an error.
pub fn records_get(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p, file) = (ctx.dbh()?, ctx.principal()?, ctx.file()?);
    let b = ctx.json_body()?;
    let ids = b.arr("ids").ok_or_else(|| ApiError::bad("The ids member must be a list of record ids. Send {\"ids\": [...]}."))?;
    if ids.is_empty() || ids.len() > 1000 {
        return Err(ApiError::bad("Ask for 1 to 1,000 ids at once. Send between those."));
    }
    let raw = ctx.raw_view()?;
    let lens = Lens::of(ctx)?;
    lens.check_view(raw)?;
    let wanted = match b.get("fields") {
        None | Some(Json::Null) => None,
        Some(Json::Arr(a)) => {
            let names: Vec<String> = a.iter().map(|x| if let Json::Str(s) = x { Ok(s.clone()) } else { Err(ApiError::bad("The fields member is a list of field names.")) }).collect::<ApiResult<_>>()?;
            if raw {
                return Err(ApiError::bad("The fields member names described fields; it cannot go with ?view=raw."));
            }
            let known = lens.field_types();
            let mut out: Vec<String> = Vec::new();
            for n in &names {
                lens.check_field_name(n)?;
                if let Some((canon, _)) = known.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)) {
                    out.push(canon.clone());
                }
            }
            Some(out)
        }
        Some(_) => return Err(ApiError::bad("The fields member is a list of field names.")),
    };
    let (mut items, mut missing, mut entries) = (Vec::new(), Vec::new(), Vec::new());
    for x in ids {
        let Json::Str(t) = x else { return Err(ApiError::bad("An id is a text. Send the ids as texts.")) };
        let id = valid_id(t)?;
        match dbh.db.store().get(file.ks, &id)? {
            Some(stored) => {
                let shown = lens.show(&id, &stored, raw)?;
                if file.sensitive {
                    entries.push(read_entry(ctx, dbh, p, file, &id, shown.clear.clone()));
                }
                items.push(match &wanted {
                    Some(w) => project(shown.json, w),
                    None => shown.json,
                });
            }
            None => missing.push(jx::s(t)),
        }
    }
    if !entries.is_empty() {
        dbh.audit_append(&entries).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
    }
    Ok(Response::new(200).json(jx::obj(vec![("items", Json::Arr(items)), ("missing", Json::Arr(missing))]).to_text()))
}

/// The preconditions of a write or delete.
struct Pre {
    if_match: Option<Vec<String>>,
    none_match_star: bool,
}

fn preconditions(ctx: &Ctx) -> ApiResult<Pre> {
    let tags = |name: &str| -> Option<Vec<String>> {
        ctx.req.header(name).map(|v| v.split(',').map(|t| t.trim().trim_start_matches("W/").to_string()).filter(|t| !t.is_empty()).collect())
    };
    let none_match_star = match tags("if-none-match") {
        None => false,
        Some(v) if v == ["*"] => true,
        Some(_) => return Err(ApiError::bad("If-None-Match must be *. Send If-None-Match: * to create only.")),
    };
    Ok(Pre { if_match: tags("if-match"), none_match_star })
}

fn matches_tag(list: &[String], current: &str) -> bool {
    list.iter().any(|t| t == "*" || t == current)
}

/// What a write does to the record it names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Creates (`If-None-Match: *`) or replaces the whole record (`If-Match`).
    Put,
    /// Changes the fields sent (`If-Match`).
    Patch,
    /// Deletes (`If-Match`).
    Delete,
}

/// The 412 answer, with the current record (in the shape the caller sees) and its ETag so the caller can merge.
fn conflict(ctx: &Ctx, lens: &Lens, id: &[u8], current: Option<&[u8]>) -> ApiError {
    let mut e = ApiError::new(412, "record.conflict", "The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record.");
    if let (Ok(dbh), Ok(p)) = (ctx.dbh(), ctx.principal()) {
        dbh.note_stale_write(&p.actor(), &ctx.client, lens.file.ks, id);
    }
    if let Some(stored) = current {
        // the current record is shown as a GET of it would show it
        if let Ok(shown) = lens.show_auto(id, stored, ctx.raw_view().unwrap_or(false)) {
            if lens.file.sensitive && audit_read(ctx, lens.file, id, shown.clear.clone()).is_err() {
                return ApiError::internal("The audit journal failed.");
            }
            e = e.with("current", shown.json.clone()).with("etag", jx::s(&shown.etag));
        }
    }
    e
}

/// Checks the preconditions of a write or delete against the stored record, as the caller sees it.
fn check_pre(ctx: &Ctx, lens: &Lens, id: &[u8], existing: Option<&[u8]>, pre: &Pre, kind: Kind) -> ApiResult<()> {
    let cur_etag = |stored: &[u8]| lens.etag_of(id, stored);
    match kind {
        Kind::Put => match (existing, &pre.if_match, pre.none_match_star) {
            (_, Some(_), true) => Err(ApiError::bad("Send If-Match to replace or If-None-Match: * to create, not both.")),
            // a create-only write (`If-None-Match: *`) whose precondition fails is a 412; a create without that header is a 409
            (Some(_), None, true) => Err(ApiError::new(412, "record.duplicate", "That record exists already. Use another id, or replace it with If-Match.").with("id", jx::s(&String::from_utf8_lossy(id)))),
            (None, None, true) => Ok(()),
            (Some(cur), Some(list), false) => {
                if matches_tag(list, &cur_etag(cur)?) {
                    Ok(())
                } else {
                    Err(conflict(ctx, lens, id, Some(cur)))
                }
            }
            (None, Some(_), false) => Err(conflict(ctx, lens, id, None)),
            (_, None, false) => Err(ApiError::new(428, "precondition.required", "This needs a precondition. Send If-Match with the record's ETag (If-None-Match: * to create only).")),
        },
        Kind::Patch | Kind::Delete => {
            let Some(cur) = existing else {
                return Err(ApiError::new(404, "record.not_found", "There is no such record."));
            };
            match &pre.if_match {
                None => Err(ApiError::new(428, "precondition.required", "This needs a precondition. Send If-Match with the record's ETag (If-None-Match: * to create only).")),
                Some(list) if !matches_tag(list, &cur_etag(cur)?) => Err(conflict(ctx, lens, id, Some(cur))),
                _ => Ok(()),
            }
        }
    }
}

/// Holds an update lock on the record for the duration of `f`; one the session held before stays.
pub(crate) fn locked<R>(s: &mut txn::Session, lm: &LockManager, file: u32, id: &[u8], wait: Duration, f: impl FnOnce(&mut txn::Session) -> ApiResult<R>) -> ApiResult<R> {
    let target = Target::Record(file, id.to_vec());
    let before = lm.held_mode(s.id(), &target);
    lm.acquire(s.id(), target.clone(), Mode::Update, wait)?;
    let r = f(s);
    if before.is_none() {
        lm.release(s.id(), &target);
    }
    r
}

/// Ok when the caller may write in the form asked for: the named form needs described fields; the raw form is a developer's,
/// and only on a file that has no described fields.
fn check_write_form(lens: &Lens, raw: bool) -> ApiResult<()> {
    if raw {
        crate::facts::ask(lens.door, lens.p, auth::authz::Privilege::DbDevelop, &auth::authz::Object::db(&lens.dbh.name)).map_err(|d| ApiError::from(d.says("Writing the raw form is a developer's. Write the fields by name.")))?;
        if lens.described() {
            return Err(ApiError::bad("This file has described fields. Write them by name, without ?view=raw."));
        }
        return Ok(());
    }
    lens.check_view(false)
}

struct Written {
    shown: Shown,
    created: bool,
}

fn write_one(ctx: &Ctx, id: &[u8], fields: &Json, raw: bool, pre: &Pre, kind: Kind) -> ApiResult<Written> {
    let (dbh, p, file) = (ctx.dbh()?, ctx.principal()?, ctx.file()?);
    let lens = Lens::of(ctx)?;
    check_write_form(&lens, raw)?;
    if raw && kind == Kind::Patch {
        return Err(ApiError::bad("The raw form replaces a whole record. Use PUT."));
    }
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    let w = with_txn(ctx, |s, lm| {
        locked(s, lm, file.ks, id, wait, |s| {
            let existing = s.read(file.ks, id)?;
            check_pre(ctx, &lens, id, existing.as_deref(), pre, kind)?;
            let incoming = if raw { lens.raw_incoming(fields)? } else { lens.incoming(id, fields, existing.as_deref(), kind == Kind::Put)? };
            if incoming.len() > ctx.api.cfg.max_record {
                return Err(ApiError::new(413, "record.too_large", "The record is larger than the limit. Store less in one record."));
            }
            let stored = dbh.prepare(p, file, id, &incoming, existing.as_deref())?;
            s.write(file.ks, id, &stored)?;
            // what the commit made of it (stored computed fields are brought up to date there)
            let now = s.read(file.ks, id)?.unwrap_or(stored);
            Ok(Written { shown: lens.show_written(id, &now, raw)?, created: existing.is_none() })
        })
    })?;
    dbh.hub.notify();
    if file.sensitive && !w.shown.clear.is_empty() {
        audit_read(ctx, file, id, w.shown.clear.clone())?;
    }
    Ok(w)
}

pub fn put_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = valid_write_id(ctx.param("id"))?;
    let fields = body_fields(&ctx.json_body()?, Some(&id))?;
    let pre = preconditions(ctx)?;
    let raw = ctx.raw_view()?;
    let w = write_one(ctx, &id, &fields, raw, &pre, Kind::Put)?;
    Ok(record_response(&w.shown, if w.created { 201 } else { 200 }))
}

pub fn patch_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = valid_id(ctx.param("id"))?;
    let body = ctx.json_body()?;
    let fields = body_fields_in(&body, Some(&id), false, true)?;
    let pre = preconditions(ctx)?;
    let raw = ctx.raw_view()?;
    if let Some(parts) = body.get("same_key") {
        return patch_set(ctx, &id, &fields, &pre, raw, parts);
    }
    let w = write_one(ctx, &id, &fields, raw, &pre, Kind::Patch)?;
    Ok(record_response(&w.shown, 200))
}

/// The id of the partner of a record in a same-key member, if it has one: the shared key itself when the member joins by its id, else
/// the one record the unique index of the joining field gives for it.
fn partner_id(dbh: &DbHandle, st: &catalog::State, r: &catalog::samekey::Reach, key: &str) -> ApiResult<Option<Vec<u8>>> {
    let Some(target) = st.files.get(&r.file) else { return Ok(None) };
    match r.by {
        None => Ok(dbh.db.store().get(target.row.ks, key.as_bytes())?.map(|_| key.as_bytes().to_vec())),
        Some(fid) => {
            let Some(f) = st.field_of(&r.file, fid) else { return Ok(None) };
            let Some(spec) = st.ready_index(&r.file, fid) else { return Ok(None) };
            let Some(k) = f.key(key) else { return Ok(None) };
            use catalog::rules::Lookup;
            let mut l = catalog::rules::ReaderLookup(dbh.db.store().as_ref());
            Ok(l.index_ids(spec.ks, &catalog::value::valid_entry(&k), 2).into_iter().next())
        }
    }
}

/// `PATCH` of a record with `same_key` parts: the record and its members' records change in ONE transaction.  Each existing partner
/// carries its own etag (refused without one, as the main record is); a part for a member with no partner creates one, when the caller
/// may create in that file, under the shared key.  A part the caller may not write refuses the whole write, naming it.
fn patch_set(ctx: &mut Ctx, id: &[u8], fields: &Json, pre: &Pre, raw: bool, parts: &Json) -> ApiResult<Response> {
    let (dbh, p, file) = (ctx.dbh()?.clone(), ctx.principal()?.clone(), ctx.file()?.clone());
    if raw {
        return Err(ApiError::bad("The same_key parts go with the named view: leave out ?view=raw."));
    }
    let Json::Obj(parts) = parts else {
        return Err(ApiError::bad("The same_key member is an object of member names, each {\"fields\": {...}, \"etag\": \"...\"}."));
    };
    let st = dbh.catalog_state()?;
    let lens = Lens::with_state(&dbh, &p, &file, st.clone(), ctx.door());
    check_write_form(&lens, false)?;
    let Some(main_stored) = dbh.db.store().get(file.ks, id)? else {
        return Err(ApiError::new(404, "record.not_found", "There is no such record."));
    };
    let files: Vec<FileInfo> = dbh.files()?;
    let main_def = st.files.get(&file.name).and_then(|m| m.def.as_ref());
    let mut ops: Vec<Op> = vec![Op { file: file.clone(), id: id.to_vec(), fields: Some(fields.clone()), pre: Pre { if_match: pre.if_match.clone(), none_match_star: false }, patch: true, index: 0 }];
    let mut names: Vec<String> = Vec::new();
    for (name, part) in parts {
        let at_member = |e: ApiError| e.with("member", jx::s(name));
        let Some(r) = st.same_key_reach(&file.name, name) else {
            return Err(at_member(ApiError::bad(format!("{} is not a member of a same-key set of {}. Name a member the catalog shows (same_key_sets); nothing was written.", name, file.name))));
        };
        let Json::Obj(pm) = part else { return Err(at_member(ApiError::bad("A member part is {\"fields\": {...}, \"etag\": \"...\"}."))) };
        if let Some((k, _)) = pm.iter().find(|(k, _)| k != "fields" && k != "etag") {
            return Err(at_member(ApiError::bad(format!("A member part has a member this write does not know: {}. It takes fields and etag; nothing was written.", k)).with("unknown", jx::s(k))));
        }
        let mfields = match part.get("fields") {
            Some(f @ Json::Obj(_)) => f.clone(),
            _ => return Err(at_member(ApiError::new(422, "record.not_canonical", "A member part sends its fields as an object of field names."))),
        };
        let etag = match part.get("etag") {
            None | Some(Json::Null) => None,
            Some(Json::Str(s)) => Some(s.trim_start_matches("W/").to_string()),
            Some(_) => return Err(at_member(ApiError::bad("The etag of a member part is the partner's ETag, a text."))),
        };
        let mfile = files.iter().find(|f| f.name == r.file).cloned().ok_or_else(|| at_member(ApiError::new(404, "file.not_found", "There is no such file in this database.")))?;
        // the key the two records share: the main record's id, or its joining field's value (as this write leaves it)
        let key: String = match r.from_by {
            None => String::from_utf8_lossy(id).into_owned(),
            Some(fid) => {
                let f = main_def.and_then(|d| d.field_by_id(fid)).ok_or_else(|| at_member(ApiError::internal("the joining field is gone")))?;
                match fields.get(&f.name) {
                    Some(Json::Str(s)) => s.clone(),
                    Some(Json::Num(n)) => n.clone(),
                    Some(Json::Null) => String::new(),
                    _ => String::from_utf8_lossy(catalog::rec::field_slice(&main_stored, f.pos)).into_owned(),
                }
            }
        };
        let existing = if key.is_empty() { None } else { partner_id(&dbh, &st, &r, &key)? };
        let index = ops.len();
        match existing {
            Some(pid) => {
                ctx.require_scope("update").map_err(&at_member)?;
                if !crate::facts::may(ctx.door(), &p, Right::Update, &dbh.name, &r.file) {
                    return Err(at_member(ApiError::denied("grant", format!("You may not update the file {} (the same-key member {}). An administrator may give you that right; nothing was written.", r.file, name))));
                }
                ops.push(Op { file: mfile, id: pid, fields: Some(mfields), pre: Pre { if_match: etag.map(|e| vec![e]), none_match_star: false }, patch: true, index });
            }
            None => {
                if key.is_empty() {
                    return Err(at_member(ApiError::new(422, "field.invalid", "The record has no value in its joining field, so there is no key to share with a new partner. Give the field a value in this write, or create the partner by itself.")));
                }
                ctx.require_scope("create").map_err(&at_member)?;
                if !crate::facts::may(ctx.door(), &p, Right::Create, &dbh.name, &r.file) {
                    return Err(at_member(ApiError::denied("grant", format!("You may not create records in the file {} (the same-key member {} has no partner yet). An administrator may give you that right; nothing was written.", r.file, name))));
                }
                // a partner is made under the shared key; one that joins by a field holds the key in it too
                let mut mf = mfields.clone();
                if let Some(fid) = r.by {
                    let fname = st.field_of(&r.file, fid).map(|f| f.name.clone()).unwrap_or_default();
                    match mf.get(&fname) {
                        None => {
                            if let Json::Obj(items) = &mut mf {
                                items.push((fname, jx::s(&key)));
                            }
                        }
                        Some(Json::Str(s)) if *s == key => {}
                        Some(_) => {
                            return Err(at_member(ApiError::new(422, "field.invalid", format!("The joining field {} of {} must hold the shared key {} in a new partner: leave it out or send that value.", fname, r.file, key))));
                        }
                    }
                }
                let pid = valid_write_id(&key).map_err(&at_member)?;
                // (a partner that is expected to exist, because an etag came with it, but does not: the record changed under the caller)
                let pre_m = match etag {
                    Some(e) => Pre { if_match: Some(vec![e]), none_match_star: false },
                    None => Pre { if_match: None, none_match_star: true },
                };
                ops.push(Op { file: mfile, id: pid, fields: Some(mf), pre: pre_m, patch: false, index });
            }
        }
        names.push(name.clone());
    }
    let done = run_ops(ctx, &ops).map_err(|e| match e.extra.iter().find(|(k, _)| k == "index").and_then(|(_, v)| if let Json::Num(n) = v { n.parse::<usize>().ok() } else { None }) {
        Some(i) if i >= 1 && i <= names.len() => e.with("member", jx::s(&names[i - 1])),
        _ => e,
    })?;
    let main = done[0].body.clone();
    let etag = main.str("etag").unwrap_or("").to_string();
    let members: Vec<(String, Json)> = names.iter().cloned().zip(done.iter().skip(1).map(|d| d.body.clone())).collect();
    let mut out = main;
    if let Json::Obj(items) = &mut out {
        items.push(("same_key".to_string(), Json::Obj(members)));
    }
    Ok(Response::new(200).header("ETag", &etag).json(out.to_text()))
}


pub fn create_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let body = ctx.json_body()?;
    let fields = body_fields(&body, None)?;
    let raw = ctx.raw_view()?;
    let (dbh, file) = (ctx.dbh()?.clone(), ctx.file()?.clone());
    let pre = Pre { if_match: None, none_match_star: true };
    // an id in the body is the record's id (as PUT's path is): it must keep the id rule, and a record that has it is never replaced (409)
    if let Some(given) = body.get("id") {
        let Json::Str(given) = given else {
            return Err(ApiError::new(422, "record.bad_id", "A record id is a text of 1 to 4096 bytes and no control characters. Use another id.").with("pointer", jx::s("/id")));
        };
        let id = valid_write_id(given)?;
        return match write_one(ctx, &id, &fields, raw, &pre, Kind::Put) {
            Ok(w) => {
                let loc = format!("/api/v1/dbs/{}/files/{}/records/{}", dbh.name, file.name, String::from_utf8_lossy(&id));
                Ok(record_response(&w.shown, 201).header("Location", &loc))
            }
            Err(mut e) if &*e.code == "record.duplicate" => {
                e.status = 409;
                Err(e)
            }
            Err(e) => Err(e),
        };
    }
    let name = format!("id:{}", file.ks);
    for _ in 0..50 {
        let n = with_txn(ctx, |s, _| Ok(s.next_sequence(name.as_bytes())?))?;
        let id = n.to_string().into_bytes();
        match write_one(ctx, &id, &fields, raw, &pre, Kind::Put) {
            Ok(w) => {
                let loc = format!("/api/v1/dbs/{}/files/{}/records/{}", dbh.name, file.name, n);
                return Ok(record_response(&w.shown, 201).header("Location", &loc));
            }
            Err(e) if &*e.code == "record.duplicate" => continue,
            Err(e) => return Err(e),
        }
    }
    Err(ApiError::new(409, "record.id_exhausted", "No free sequential id was found. Create the record with an id of your own."))
}

pub fn delete_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, file) = (ctx.dbh()?, ctx.file()?);
    let id = valid_id(ctx.param("id"))?;
    let pre = preconditions(ctx)?;
    let lens = Lens::of(ctx)?;
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    with_txn(ctx, |s, lm| {
        locked(s, lm, file.ks, &id, wait, |s| {
            let existing = s.read(file.ks, &id)?;
            check_pre(ctx, &lens, &id, existing.as_deref(), &pre, Kind::Delete)?;
            s.delete(file.ks, &id)?;
            Ok(())
        })
    })?;
    dbh.hub.notify();
    Ok(Response::new(204))
}

pub(crate) struct Op {
    file: FileInfo,
    id: Vec<u8>,
    /// None: a delete.  The `fields` of a put (an object, or in the raw form a list).
    fields: Option<Json>,
    pre: Pre,
    /// True for a patch: the fields sent change, the others stay.
    patch: bool,
    /// The item's place in the batch (its JSON Pointer is `/items/N`).
    index: usize,
}

/// The position of an item in the batch, on a problem: its JSON Pointer (`/items/N`) and its index.
pub(crate) fn at(i: usize, e: ApiError) -> ApiError {
    e.with("pointer", jx::s(&format!("/items/{}", i))).with("index", jx::n(i as u64))
}

/// What an item of a batch did, shown after the commit: the status it answers (201 created, 200 replaced or changed, 204
/// deleted) and the record as the caller sees it (null for a delete).
pub(crate) struct Done {
    pub status: u16,
    pub body: Json,
}

/// Reads the items of a batch (`ops_json`, the first of which is item `base` of the whole) into operations, checking each item's
/// shape, the caller's scope and rights, and (when `unique`) that no record is named twice.
pub(crate) fn parse_items(ctx: &mut Ctx, ops_json: &[Json], base: usize, unique: bool) -> ApiResult<Vec<Op>> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let files: Vec<FileInfo> = dbh.files()?;
    let st = dbh.catalog_state()?;
    let mut ops: Vec<Op> = Vec::new();
    let mut seen: BTreeSet<(u32, Vec<u8>)> = BTreeSet::new();
    let mut total = 0usize;
    for (n, o) in ops_json.iter().enumerate() {
        let i = base + n;
        let bad = |m: &str| at(i, ApiError::bad(m));
        let kind = o.str("op").ok_or_else(|| bad("Every item needs op: put, patch or delete."))?;
        if kind != "put" && kind != "patch" && kind != "delete" {
            return Err(bad("An item's op is put, patch or delete."));
        }
        let fname = o.str("file").ok_or_else(|| bad("Every operation needs the file it is about."))?;
        let file = files.iter().find(|f| f.name == fname).cloned().ok_or_else(|| at(i, ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(fname))))?;
        let if_match = match o.get("if_match") {
            None | Some(Json::Null) => None,
            Some(Json::Str(s)) => Some(vec![s.trim_start_matches("W/").to_string()]),
            Some(_) => return Err(bad("The if_match is the record's ETag, a text.")),
        };
        let mut none_match_star = match o.get("if_none_match") {
            None | Some(Json::Null) => false,
            Some(Json::Str(s)) if s == "*" => true,
            Some(_) => return Err(bad("The if_none_match is * to create only.")),
        };
        // a put with no if_match creates (and refuses a record that exists); a patch or a delete with none is not conditional
        let mut if_match = if_match;
        if kind == "put" && if_match.is_none() {
            none_match_star = true;
        }
        if kind != "put" && if_match.is_none() {
            if none_match_star {
                return Err(bad("if_none_match belongs to a put. Leave it out."));
            }
            if_match = Some(vec!["*".to_string()]);
        }
        // a put that creates needs the create right, one that replaces or changes the update right
        let (right, scope) = match (kind, none_match_star) {
            ("put", true) => (Right::Create, "create"),
            ("put", false) | ("patch", _) => (Right::Update, "update"),
            _ => (Right::Delete, "delete"),
        };
        ctx.require_scope(scope).map_err(|e| at(i, e))?;
        if !crate::facts::may(ctx.door(), &p, right, &dbh.name, fname) {
            return Err(at(i, ApiError::denied("grant", format!("You may not {} the file {}. An administrator may give you that right.", right.name(), fname))));
        }
        let id_text = o.str("id").ok_or_else(|| bad("Every item needs the id of its record."))?;
        let id = if kind == "put" { valid_write_id(id_text) } else { valid_id(id_text) }.map_err(|e| at(i, e))?;
        if unique && !seen.insert((file.ks, id.clone())) {
            return Err(at(i, ApiError::new(422, "transaction.duplicate_record", "The same record is named twice in the transaction. Name each record once.")));
        }
        let fields = if kind != "delete" {
            let f = body_fields_in(o, Some(&id), true, false).map_err(|e| at(i, e))?;
            total += f.to_text().len();
            if total > ctx.api.cfg.max_record {
                return Err(at(i, ApiError::new(413, "record.too_large", "The record is larger than the limit. Store less in one record.")));
            }
            Some(f)
        } else {
            None
        };
        let lens = Lens::with_state(&*dbh, &p, &file, st.clone(), ctx.door());
        if let Some(Json::Arr(_)) = &fields {
            check_write_form(&lens, true).map_err(|e| at(i, e))?;
        } else if fields.is_some() {
            check_write_form(&lens, false).map_err(|e| at(i, e))?;
        }
        ops.push(Op { file, id, fields, pre: Pre { if_match, none_match_star }, patch: kind == "patch", index: i });
    }
    Ok(ops)
}

/// Applies the operations as ONE commit (all or nothing), holding every record's lock in one global order, and says what each did.
pub(crate) fn run_ops(ctx: &mut Ctx, ops: &[Op]) -> ApiResult<Vec<Done>> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let st = dbh.catalog_state()?;
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    let results = with_txn(ctx, |s, lm| {
        // Locks in one global order, so two transactions cannot wait on each other.
        let mut targets: Vec<Target> = ops.iter().map(|o| Target::Record(o.file.ks, o.id.clone())).collect();
        targets.sort_by_key(|a| format!("{:?}", a));
        let mut took: Vec<Target> = Vec::new();
        let mut fail: Option<ApiError> = None;
        for t in &targets {
            let before = lm.held_mode(s.id(), t);
            if let Err(e) = lm.acquire(s.id(), t.clone(), Mode::Update, wait) {
                fail = Some(e.into());
                break;
            }
            if before.is_none() {
                took.push(t.clone());
            }
        }
        let r = match fail {
            Some(e) => Err(e),
            None => apply(ctx, s, &dbh, &p, &st, ops),
        };
        for t in &took {
            lm.release(s.id(), t);
        }
        r
    })?;
    dbh.hub.notify();
    // a sensitive file's records that were shown are read, and the audit says so
    for (o, d) in ops.iter().zip(&results) {
        if o.file.sensitive && d.status != 204 {
            let lens = Lens::with_state(&dbh, &p, &o.file, st.clone(), ctx.door());
            if let Ok(Some(stored)) = dbh.db.store().get(o.file.ks, &o.id) {
                if let Ok(shown) = lens.show_auto(&o.id, &stored, false) {
                    if !shown.clear.is_empty() {
                        audit_read(ctx, &o.file, &o.id, shown.clear.clone())?;
                    }
                }
            }
        }
    }
    Ok(results)
}

/// Checks every precondition, then writes everything in one commit.
fn apply(ctx: &Ctx, s: &mut txn::Session, dbh: &DbHandle, p: &Principal, st: &std::sync::Arc<catalog::State>, ops: &[Op]) -> ApiResult<Vec<Done>> {
    let mut existing: Vec<Option<Vec<u8>>> = Vec::new();
    let mut stored: Vec<Option<Vec<u8>>> = Vec::new();
    for o in ops.iter() {
        let i = o.index;
        let lens = Lens::with_state(dbh, p, &o.file, st.clone(), ctx.door());
        let cur = s.read(o.file.ks, &o.id)?;
        let kind = match (o.fields.is_some(), o.patch) {
            (false, _) => Kind::Delete,
            (true, true) => Kind::Patch,
            (true, false) => Kind::Put,
        };
        check_pre(ctx, &lens, &o.id, cur.as_deref(), &o.pre, kind).map_err(|e| at(i, e))?;
        stored.push(match &o.fields {
            Some(f) => {
                if o.patch && matches!(f, Json::Arr(_)) {
                    return Err(at(i, ApiError::bad("The raw form replaces a whole record. Use put.")));
                }
                let incoming = if matches!(f, Json::Arr(_)) { lens.raw_incoming(f) } else { lens.incoming(&o.id, f, cur.as_deref(), !o.patch) }.map_err(|e| at(i, e))?;
                if incoming.len() > ctx.api.cfg.max_record {
                    return Err(at(i, ApiError::new(413, "record.too_large", "The record is larger than the limit. Store less in one record.")));
                }
                Some(dbh.prepare(p, &o.file, &o.id, &incoming, cur.as_deref()).map_err(|e| at(i, e))?)
            }
            None => None,
        });
        existing.push(cur);
    }
    s.begin();
    for (i, o) in ops.iter().enumerate() {
        let r = match &stored[i] {
            Some(d) => s.write(o.file.ks, &o.id, d),
            None => s.delete(o.file.ks, &o.id),
        };
        if let Err(e) = r {
            s.rollback();
            return Err(at(i, ApiError::from(e)));
        }
    }
    s.commit()?;
    let mut out = Vec::new();
    for (i, o) in ops.iter().enumerate() {
        out.push(match &stored[i] {
            Some(d) => {
                let now = s.read(o.file.ks, &o.id)?.unwrap_or_else(|| d.clone());
                let raw = matches!(o.fields, Some(Json::Arr(_)));
                let shown = Lens::with_state(dbh, p, &o.file, st.clone(), ctx.door()).show_written(&o.id, &now, raw)?;
                Done { status: if existing[i].is_none() { 201 } else { 200 }, body: shown.json }
            }
            None => Done { status: 204, body: Json::Null },
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_with_a_control_character_is_refused_with_its_own_member() {
        let e = valid_id("a\u{1}b").unwrap_err();
        assert_eq!(&*e.code, "record.bad_id");
        assert_eq!(e.status, 422);
        assert!(e.extra.iter().any(|(k, _)| k == "id"));
        assert!(valid_id("O1").is_ok());
    }

    #[test]
    fn the_body_names_its_fields_and_never_a_precondition() {
        let ok = text::json::parse("{\"id\":\"A\",\"fields\":{\"X\":\"1\"}}").unwrap();
        assert!(body_fields(&ok, Some(b"A")).is_ok());
        let mismatch = body_fields(&ok, Some(b"B")).unwrap_err();
        assert_eq!(&*mismatch.code, "record.id_mismatch");
        let etag = text::json::parse("{\"etag\":\"x\",\"fields\":{}}").unwrap();
        assert_eq!(&*body_fields(&etag, None).unwrap_err().code, "request.invalid");
        let none = text::json::parse("{}").unwrap();
        assert_eq!(&*body_fields(&none, None).unwrap_err().code, "record.not_canonical");
    }

    #[test]
    fn a_tag_list_matches_a_star_or_the_current_tag() {
        let list = vec!["\"a\"".to_string(), "\"b\"".to_string()];
        assert!(matches_tag(&list, "\"b\""));
        assert!(!matches_tag(&list, "\"c\""));
        assert!(matches_tag(&["*".to_string()], "\"c\""));
    }
}
