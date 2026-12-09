// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Bulk update (studio API section 6): a developer, or an elevated admin, never a user.
//!
//! * `plan` selects the records (a condition over one file), checks the constant values to set,
//!   and answers counts, a masked before / after sample and a PLAN TOKEN: MAC'd with the
//!   database's key and bound to the caller, the database, the file, `where`, `set`, the digest of
//!   the selection (every id with its keyed view tag: the record as the caller sees it) and a 15-minute expiry.
//! * `run` verifies the token, selects again, refuses a changed selection, and writes each record
//!   under its lock with the view tag it was planned with (a record that changed meanwhile, as the
//!   caller sees it, is a conflict, listed; a change to a field they may not read is kept); triggers and `checked` rules fire as for any write (a record they refuse
//!   is listed).  The before-images are kept ENCRYPTED in the database as undo record `{id}`.
//! * `undo`, by the runner or an elevated admin only, restores the records whose version is still
//!   the run's, lists the rest, and fires triggers.

use crate::apps::app_key;
use crate::dbs::{etag, FileInfo};
use crate::err::{ApiError, ApiResult};
use crate::queries::{query_error, ApiHost};
use crate::recshape::{self, Lens};
use crate::records::{locked, with_txn};
use crate::Ctx;
use crate::facts::ask;
use auth::authz::{Object, Privilege};
use auth::jx::{self, Get};
use http::{timefmt, Response};
use journal::audit::{self, Action, Entry, Outcome};
use query::{Input, Params, RunCtx};
use std::time::Duration;
use store::{Direction, Reader};
use text::json::{self, Json};

use store::ks::{BULK_PLANS_USED, BULK_PLAN_ROWS, BULK_PLAN_ROWS_EXPIRY, BULK_UNDO, BULK_UNDO_META};

/// The `file` of the audit entries about a bulk change.
const AUDIT_FILE: u32 = store::ks::AUDIT_PROJECT;

fn hex_decode(h: &str) -> Option<Vec<u8>> {
    if h.len() % 2 != 0 {
        return None;
    }
    (0..h.len() / 2).map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

fn mac(ctx: &Ctx, payload: &str) -> ApiResult<String> {
    let key = app_key(ctx.dbh()?)?;
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    Ok(crypto::to_hex(&crypto::keyed_hash(&key, format!("tfmd bulk plan v1\0{}", payload).as_bytes())))
}

fn token_of(ctx: &Ctx, payload: &Json) -> ApiResult<String> {
    let text = payload.to_text();
    Ok(format!("{}.{}", crypto::to_hex(text.as_bytes()), mac(ctx, &text)?))
}

fn open_token(ctx: &Ctx, token: &str) -> ApiResult<Json> {
    let bad = || ApiError::new(422, "bulk.bad_plan", "The plan token is not valid: it was changed, or it is not from this server. Plan again.");
    let (h, m) = token.split_once('.').ok_or_else(bad)?;
    let text = String::from_utf8(hex_decode(h).ok_or_else(bad)?).map_err(|_| bad())?;
    if !crypto::ct_eq(mac(ctx, &text)?.as_bytes(), m.as_bytes()) {
        return Err(bad());
    }
    let j = json::parse(&text).map_err(|_| bad())?;
    let me = ctx.principal()?;
    let dbname = &ctx.dbh()?.name;
    ask(ctx.door(), me, Privilege::BulkPlan, &Object::db(dbname).owner(j.str("user")).plan_db(j.str("db")))?;
    if j.num("exp").unwrap_or(0) < audit::now_ms() {
        return Err(ApiError::new(410, "bulk.plan_expired", "The plan expired. Plan again."));
    }
    Ok(j)
}

struct Selected {
    info: FileInfo,
    ids: Vec<Vec<u8>>,
    /// Each record's view tag as the caller sees it (`recshape::view_tag`), in the order of `ids`.
    tags: Vec<String>,
    digest: String,
}

fn file_missing(file: &str) -> ApiError {
    ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(file))
}

fn no_update_right(file: &str) -> ApiError {
    ApiError::denied("grant", format!("You may not update the file {}. An administrator may give you that right.", file))
}

/// `where` is the query condition: its words (a sentence's), or a tree.  `:me` and `:today` are the person and the database's day.
fn select(ctx: &Ctx, file: &str, where_: &Json) -> ApiResult<Selected> {
    let (dbh, p) = (ctx.dbh()?, ctx.principal()?);
    let info = dbh.file(file)?.ok_or_else(|| file_missing(file))?;
    if ask(ctx.door(), p, Privilege::FileUpdate, &Object::db(&dbh.name).file(file)).is_err() {
        return Err(no_update_right(file));
    }
    let required = || ApiError::new(422, "bulk.where_required", "A where is required: a condition over the file, such as STATUS = 'open'.");
    let st = dbh.catalog_state()?;
    let q = match where_ {
        Json::Str(t) if !t.trim().is_empty() => query::parse::parse_condition(&file, t).map_err(query_error)?,
        Json::Obj(_) => query::ast::cond_from(where_).map(|c| query::Query { file: file.to_string(), select: Some(c), explicit_lists: true, ..Default::default() }).map_err(query_error)?,
        _ => return Err(required()),
    };
    let mut tree = q.to_json();
    if let Json::Obj(m) = &mut tree {
        m.retain(|(k, _)| k != "columns" && k != "sort");
        m.push(("columns".into(), Json::Arr(vec![jx::obj(vec![("expr", jx::obj(vec![("id", jx::b(true))]))])])));
    }
    let host = ApiHost { dbh, p, client: ctx.client.clone(), door: ctx.door() };
    let snap = dbh.db.store().snapshot()?;
    let mut params = Params::new();
    params.insert("me".into(), Json::Str(p.user().to_string()));
    params.insert("today".into(), Json::Str(crate::apps::today(&st)));
    let out = dbh.engine.run(&snap.as_ref(), &st, &host, p.user(), Input::Tree(&tree), &params, &mut RunCtx::default()).map_err(query_error)?;
    drop(snap);
    let max = ctx.api.sys.bulk_max_records() as usize;
    let mut ids: Vec<Vec<u8>> = out.result.rows.iter().filter_map(|r| r.first()).filter_map(|c| if let query::Cell::Text(t) = c { Some(t.clone().into_bytes()) } else { None }).collect();
    ids.sort();
    ids.dedup();
    if ids.len() > max {
        return Err(ApiError::new(422, "bulk.too_many", "More records were selected than one bulk update may change. Narrow the selection.").with("count", jx::n(ids.len() as u64)).with("limit", jx::n(max as u64)));
    }
    // the digest binds the selection AS THE CALLER SEES IT: each record's keyed view tag, never a hash of the stored bytes
    let mut tags = Vec::new();
    let mut digest = Vec::new();
    for id in &ids {
        let stored = dbh.db.store().get(info.ks, id)?;
        let t = recshape::view_tag(dbh, p, &info, id, stored.as_deref());
        digest.extend_from_slice(id);
        digest.push(0);
        digest.extend_from_slice(t.as_bytes());
        digest.push(b'\n');
        tags.push(t);
    }
    Ok(Selected { info, ids, tags, digest: crypto::to_hex(&crypto::hash(&digest)) })
}

/// The ids of the records of `file` that satisfy the condition `where_` (its words), in id order, read in one snapshot as the caller
/// (what the caller may not read is not matched).  A condition that does not read is a `query.*` problem.  The reads (`?where=` on a
/// records list and on an export) use this.
pub(crate) fn matching_ids(ctx: &Ctx, file: &str, where_: &str) -> ApiResult<Vec<Vec<u8>>> {
    let (dbh, p) = (ctx.dbh()?, ctx.principal()?);
    let st = dbh.catalog_state()?;
    let q = query::parse::parse_condition(file, where_).map_err(query_error)?;
    let mut tree = q.to_json();
    if let Json::Obj(m) = &mut tree {
        m.retain(|(k, _)| k != "columns" && k != "sort");
        m.push(("columns".into(), Json::Arr(vec![jx::obj(vec![("expr", jx::obj(vec![("id", jx::b(true))]))])])));
    }
    let host = ApiHost { dbh, p, client: ctx.client.clone(), door: ctx.door() };
    let snap = dbh.db.store().snapshot()?;
    let mut params = Params::new();
    params.insert("me".into(), Json::Str(p.user().to_string()));
    params.insert("today".into(), Json::Str(crate::apps::today(&st)));
    let out = dbh.engine.run(&snap.as_ref(), &st, &host, p.user(), Input::Tree(&tree), &params, &mut RunCtx::default()).map_err(query_error)?;
    drop(snap);
    let mut ids: Vec<Vec<u8>> = out.result.rows.iter().filter_map(|r| r.first()).filter_map(|c| if let query::Cell::Text(t) = c { Some(t.clone().into_bytes()) } else { None }).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// The constant values to set: (position, stored text, field name).
fn parse_set(ctx: &Ctx, file: &str, set: &Json) -> ApiResult<Vec<(usize, String, String)>> {
    let st = ctx.dbh()?.catalog_state()?;
    let meta = st.files.get(file).ok_or_else(|| file_missing(file))?;
    let def = meta.def.as_ref().ok_or_else(|| ApiError::new(422, "bulk.no_catalog", "The file has no field definitions. Define its fields first.").with("file", jx::s(file)))?;
    let Json::Arr(items) = set else { return Err(ApiError::bad("The set is a list of {field, value}. Send it that way.")) };
    if items.is_empty() {
        return Err(ApiError::bad("The set names at least one field. Name the fields to change."));
    }
    let mut out = Vec::new();
    for it in items {
        let name = it.str("field").ok_or_else(|| ApiError::bad("Each entry of set needs the name of a field."))?;
        let f = def.field(name).ok_or_else(|| ApiError::new(422, "bulk.field_not_settable", "That field cannot be set by a bulk update. Name a stored field of the file.").with("field", jx::s(name)))?;
        if f.shape != catalog::model::Shape::Single || f.computed.is_some() || f.pos == 0 || meta.is_encrypted(f.pos) {
            return Err(ApiError::new(422, "bulk.field_not_settable", "That field cannot be set by a bulk update. Name a stored field of the file.").with("field", jx::s(&f.name)));
        }
        let value = match it.get("value") {
            Some(Json::Str(s)) => s.clone(),
            Some(Json::Num(n)) => n.clone(),
            Some(Json::Bool(b)) if f.ty == catalog::FieldType::Boolean => (if *b { "1" } else { "0" }).to_string(),
            Some(Json::Bool(b)) => (if *b { "true" } else { "false" }).to_string(),
            _ => return Err(ApiError::new(422, "bulk.value_not_constant", "The value of a field is a constant: a text, a number or true or false, never an expression.").with("field", jx::s(&f.name))),
        };
        let invalid = || ApiError::new(422, "bulk.invalid_value", "A value does not fit the type of its field. Send a value of that type.").with("field", jx::s(&f.name));
        if value.bytes().any(|b| matches!(b, record::FIELD_MARK | record::VALUE_MARK | record::SUBVALUE_MARK)) {
            return Err(invalid());
        }
        // dates in ISO, decimals at the field's scale: the stored form
        let value = recshape::store_value(f, false, &value).map_err(|_| invalid())?;
        out.push((f.pos as usize, value, f.name.clone()));
    }
    Ok(out)
}

fn with_values(stored: &[u8], set: &[(usize, String, String)]) -> Vec<u8> {
    let mut cols: Vec<Vec<u8>> = stored.split(|&b| b == record::FIELD_MARK).map(|x| x.to_vec()).collect();
    for (pos, v, _) in set {
        if cols.len() < *pos {
            cols.resize(*pos, Vec::new());
        }
        cols[*pos - 1] = v.clone().into_bytes();
    }
    cols.join(&record::FIELD_MARK)
}

/// The whole bytes of field `pos` (values and subvalues as stored); empty when the record has no such field.
fn field_bytes(stored: &[u8], pos: usize) -> Vec<u8> {
    stored.split(|&b| b == record::FIELD_MARK).nth(pos - 1).unwrap_or(&[]).to_vec()
}

/// `stored` with the whole bytes of each position replaced.
fn put_fields(stored: &[u8], set: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut cols: Vec<Vec<u8>> = stored.split(|&b| b == record::FIELD_MARK).map(|x| x.to_vec()).collect();
    for (pos, v) in set {
        if cols.len() < *pos {
            cols.resize(*pos, Vec::new());
        }
        cols[*pos - 1] = v.clone();
    }
    cols.join(&record::FIELD_MARK)
}

/// The record `prepare` is given: a VIEW, never the stored bytes (DF-73).  Every encrypted position carries the mask, so `prepare`
/// keeps what is stored there whoever acts: a caller who may decrypt does not seal the ciphertext again, and one who may not is not
/// refused for a field the run never sets (`parse_set` never sets an encrypted position).
fn as_view(file: &FileInfo, mut data: Vec<u8>) -> Vec<u8> {
    for &f in &file.encrypted {
        if let Ok(d) = record::enc::mask_field(f as usize, &data, crate::dbs::MASK) {
            data = d;
        }
    }
    data
}

/// A record's canonical form: trailing empty fields trimmed, as a normal write leaves it.
fn trim_empty_tail(data: Vec<u8>) -> Vec<u8> {
    let mut cols: Vec<&[u8]> = data.split(|&b| b == record::FIELD_MARK).collect();
    while cols.len() > 1 && cols.last().is_some_and(|c| c.is_empty()) {
        cols.pop();
    }
    cols.join(&record::FIELD_MARK)
}

fn col(stored: &[u8], pos: usize) -> String {
    String::from_utf8_lossy(stored.split(|&b| b == record::FIELD_MARK).nth(pos - 1).unwrap_or(&[]).split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[])).into_owned()
}

/// One position a run set: (position, the whole field's stored bytes before, after).
type Moved = (usize, Vec<u8>, Vec<u8>);

/// At most this many rows in one `rows` plan (a paste).
const ROWS_MAX: usize = limits::BULK_ROWS_PER_REQUEST;

/// One row of a `rows` plan: the record, the caller's view tag of it when planned, what to set.
struct RowPlan {
    id: String,
    tag: String,
    set: Vec<(usize, String, String)>,
}

/// The digest the plan token binds: every row's id, view tag and values, in order, KEYED with the database's name-bound key and the
/// plan's random rows id - so it can not be reproduced offline, and two plans of the same rows differ.
fn rows_digest(ctx: &Ctx, rows_id: &str, rows: &[RowPlan]) -> ApiResult<String> {
    let mut d = Vec::new();
    for r in rows {
        d.extend_from_slice(r.id.as_bytes());
        d.push(0);
        d.extend_from_slice(r.tag.as_bytes());
        d.push(0);
        for (pos, v, _) in &r.set {
            d.extend_from_slice(format!("{}=", pos).as_bytes());
            d.extend_from_slice(v.as_bytes());
            d.push(0);
        }
        d.push(b'\n');
    }
    let key = app_key(ctx.dbh()?)?;
    let mut data = format!("tfmd bulk rows digest v1\0{}\0", rows_id).into_bytes();
    data.extend_from_slice(&d);
    Ok(crypto::to_hex(&crypto::keyed_hash(&key, &data)))
}

fn rows_json(rows: &[RowPlan]) -> Json {
    Json::Arr(rows.iter().map(|r| jx::obj(vec![("id", jx::s(&r.id)), ("tag", jx::s(&r.tag)), ("set", Json::Arr(r.set.iter().map(|(p, v, n)| Json::Arr(vec![jx::n(*p as u64), jx::s(v), jx::s(n)])).collect()))])).collect())
}

fn rows_of_json(j: &Json) -> Option<Vec<RowPlan>> {
    let Json::Arr(items) = j else { return None };
    let mut out = Vec::new();
    for r in items {
        let mut set = Vec::new();
        for t in r.arr("set")? {
            let Json::Arr(x) = t else { return None };
            let (Some(Json::Num(p)), Some(Json::Str(v)), Some(Json::Str(n))) = (x.first(), x.get(1), x.get(2)) else { return None };
            set.push((p.parse().ok()?, v.clone(), n.clone()));
        }
        out.push(RowPlan { id: r.str("id")?.to_string(), tag: r.str("tag")?.to_string(), set });
    }
    Some(out)
}

/// `rows` plans (a paste): each row names its record, the values to set and, optionally, the
/// ETag the person saw (`if_match`).  The rows are kept sealed in the database under a random id
/// (a token in a URL cannot carry a thousand rows); the token binds that id and the rows' digest.
fn plan_rows(ctx: &mut Ctx, b: &Json) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let file = b.str("file").ok_or_else(|| ApiError::bad("The plan needs the file it is about."))?.to_string();
    if b.get("where").is_some() || b.get("set").is_some() {
        return Err(ApiError::new(422, "bulk.plan_form", "A plan is either where and set, or rows, not both. Send one of them."));
    }
    let Some(Json::Arr(rows)) = b.get("rows") else { return Err(ApiError::bad("The rows are a list of {id, fields, if_match}. Send them that way.")) };
    if rows.is_empty() || rows.len() > ROWS_MAX {
        return Err(ApiError::new(422, "bulk.too_many", "More records were selected than one bulk update may change. Narrow the selection.").with("count", jx::n(rows.len() as u64)).with("limit", jx::n(ROWS_MAX as u64)));
    }
    let max = ctx.api.sys.bulk_max_records() as usize;
    if rows.len() > max {
        return Err(ApiError::new(422, "bulk.too_many", "More records were selected than one bulk update may change. Narrow the selection.").with("count", jx::n(rows.len() as u64)).with("limit", jx::n(max as u64)));
    }
    let info = dbh.file(&file)?.ok_or_else(|| file_missing(&file))?;
    if ask(ctx.door(), &p, Privilege::FileUpdate, &Object::db(&dbh.name).file(&file)).is_err() {
        return Err(no_update_right(&file));
    }
    prune_undo(&dbh)?;
    let lens = Lens::new(&dbh, &p, &info, ctx.door())?;
    let (mut ok, mut conflicts, mut seen) = (Vec::<RowPlan>::new(), Vec::<Json>::new(), std::collections::BTreeSet::<String>::new());
    for (i, r) in rows.iter().enumerate() {
        let at = |e: ApiError| e.with("index", jx::n(i as u64));
        let id = r.str("id").filter(|s| !s.is_empty()).ok_or_else(|| at(ApiError::bad("Every row needs the id of its record.")))?.to_string();
        if !seen.insert(id.clone()) {
            return Err(at(ApiError::new(422, "bulk.duplicate_row", "A record is named twice in the rows. Name each record once.")));
        }
        let Some(Json::Obj(fields)) = r.get("fields") else { return Err(at(ApiError::bad("Every row needs fields, an object of field names to values."))) };
        let set_json = Json::Arr(fields.iter().map(|(k, v)| jx::obj(vec![("field", jx::s(k)), ("value", v.clone())])).collect());
        let set = parse_set(ctx, &file, &set_json).map_err(at)?;
        let want = match r.get("if_match") {
            None | Some(Json::Null) => None,
            Some(Json::Str(s)) => Some(s.trim().trim_start_matches("W/").to_string()),
            Some(_) => return Err(at(ApiError::bad("The if_match of a row is the record's ETag, a text."))),
        };
        let Some(stored) = dbh.db.store().get(info.ks, id.as_bytes())? else {
            conflicts.push(jx::obj(vec![("id", jx::s(&id)), ("reason", jx::s("missing"))]));
            continue;
        };
        // the caller's if_match is the keyed ETag of the record as the caller sees it; the plan keeps its own keyed view tag of it
        let shown = lens.etag_of(id.as_bytes(), &stored)?;
        if want.as_deref().is_some_and(|w| w != shown && w != "*") {
            conflicts.push(jx::obj(vec![("id", jx::s(&id)), ("reason", jx::s("changed"))]));
            continue;
        }
        let tag = recshape::view_tag(&dbh, &p, &info, id.as_bytes(), Some(&stored));
        ok.push(RowPlan { id, tag, set });
    }
    let mut sample = Vec::new();
    for r in ok.iter().take(5) {
        if let Some(stored) = dbh.db.store().get(info.ks, r.id.as_bytes())? {
            let (shown, _, _) = dbh.present_view(&p, &info, r.id.as_bytes(), &stored, &dbh.temporal(&info), false);
            let before: Vec<(String, Json)> = r.set.iter().map(|(pos, _, name)| (name.clone(), Json::Str(col(&shown, *pos)))).collect();
            let after: Vec<(String, Json)> = r.set.iter().map(|(_, v, name)| (name.clone(), Json::Str(v.clone()))).collect();
            sample.push(jx::obj(vec![("id", jx::s(&r.id)), ("before", Json::Obj(before)), ("after", Json::Obj(after))]));
        }
    }
    #[cfg(any(test, feature = "test-hooks"))]
    let life = ctx.api.cfg.bulk_plan_ms;
    #[cfg(not(any(test, feature = "test-hooks")))]
    let life = crate::BULK_PLAN_MS;
    let exp = audit::now_ms() + life;
    let rid = hexs(&crypto::random_bytes(12));
    let digest = rows_digest(ctx, &rid, &ok)?;
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let sealed = crypto::seal(&undo_seal(ctx)?, format!("tfmd bulk rows {}", rid).as_bytes(), rows_json(&ok).to_text().as_bytes());
    let mut batch = store::Batch::new();
    batch.put(BULK_PLAN_ROWS, format!("bulkrows/{}", rid).as_bytes(), &sealed);
    batch.put(BULK_PLAN_ROWS_EXPIRY, format!("bulkrowsexp/{}", rid).as_bytes(), exp.to_string().as_bytes());
    dbh.db.commit(batch, &[]).map_err(ApiError::internal)?;
    let payload = jx::obj(vec![("user", jx::s(p.user())), ("db", jx::s(&dbh.name)), ("file", jx::s(&file)), ("mode", jx::s("rows")), ("rows_id", jx::s(&rid)), ("selection", jx::s(&digest)), ("count", jx::n(ok.len() as u64)), ("exp", jx::n(exp))]);
    let token = token_of(ctx, &payload)?;
    plan_audit(ctx, &dbh.name, &p.actor(), info.ks, &format!("bulk plan {} selected {}", file, ok.len()), &format!("{{\"file\":{},\"selected\":{},\"rows\":true}}", Json::Str(file.clone()).to_text(), ok.len()))?;
    Ok(Response::new(200).json(
        jx::obj(vec![
            ("plan", jx::s(&token)),
            ("file", jx::s(&file)),
            ("mode", jx::s("rows")),
            ("selected", jx::n(ok.len() as u64)),
            ("conflicts", Json::Arr(conflicts)),
            ("max", jx::n(ctx.api.sys.bulk_max_records())),
            ("selection_digest", jx::s(&digest)),
            ("expires_at", jx::s(&timefmt::iso8601(exp))),
            ("sample", Json::Arr(sample)),
        ])
        .to_text(),
    ))
}

pub fn plan(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.require_scope("update")?;
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    if b.get("rows").is_some() {
        return plan_rows(ctx, &b);
    }
    let file = b.str("file").ok_or_else(|| ApiError::bad("The plan needs the file it is about."))?.to_string();
    let where_ = b.get("where").cloned().ok_or_else(|| ApiError::new(422, "bulk.where_required", "A where is required: a condition over the file, such as STATUS = 'open'."))?;
    let set = b.get("set").cloned().ok_or_else(|| ApiError::bad("The plan needs set, a list of {field, value}."))?;
    let parsed = parse_set(ctx, &file, &set)?;
    let sel = select(ctx, &file, &where_)?;
    let mut sample = Vec::new();
    for id in sel.ids.iter().take(5) {
        if let Some(stored) = dbh.db.store().get(sel.info.ks, id)? {
            let (shown, _, _) = dbh.present_view(&p, &sel.info, id, &stored, &dbh.temporal(&sel.info), false);
            let before: Vec<(String, Json)> = parsed.iter().map(|(pos, _, name)| (name.clone(), Json::Str(col(&shown, *pos)))).collect();
            let after: Vec<(String, Json)> = parsed.iter().map(|(_, v, name)| (name.clone(), Json::Str(v.clone()))).collect();
            sample.push(jx::obj(vec![("id", Json::Str(String::from_utf8_lossy(id).into_owned())), ("before", Json::Obj(before)), ("after", Json::Obj(after))]));
        }
    }
    #[cfg(any(test, feature = "test-hooks"))]
    let life = ctx.api.cfg.bulk_plan_ms;
    #[cfg(not(any(test, feature = "test-hooks")))]
    let life = crate::BULK_PLAN_MS;
    let exp = audit::now_ms() + life;
    let payload = jx::obj(vec![("user", jx::s(p.user())), ("db", jx::s(&dbh.name)), ("file", jx::s(&file)), ("where", where_.clone()), ("set", set.clone()), ("selection", jx::s(&sel.digest)), ("count", jx::n(sel.ids.len() as u64)), ("exp", jx::n(exp))]);
    let token = token_of(ctx, &payload)?;
    plan_audit(ctx, &dbh.name, &p.actor(), sel.info.ks, &format!("bulk plan {} selected {}", file, sel.ids.len()), &format!("{{\"file\":{},\"selected\":{}}}", Json::Str(file.clone()).to_text(), sel.ids.len()))?;
    Ok(Response::new(200).json(
        jx::obj(vec![
            ("plan", jx::s(&token)),
            ("file", jx::s(&file)),
            ("selected", jx::n(sel.ids.len() as u64)),
            ("max", jx::n(ctx.api.sys.bulk_max_records())),
            ("selection_digest", jx::s(&sel.digest)),
            ("expires_at", jx::s(&timefmt::iso8601(exp))),
            ("sample", Json::Arr(sample)),
        ])
        .to_text(),
    ))
}

fn plan_audit(ctx: &Ctx, db: &str, actor: &str, file: u32, what: &str, after: &str) -> ApiResult<()> {
    let e = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: actor.to_string(),
        client: ctx.client.clone(),
        database: db.to_string(),
        file: AUDIT_FILE,
        record_id: what.as_bytes().to_vec(),
        fields: vec![file],
        action: Action::Write,
        outcome: Outcome::Success,
        before: None,
        after: Some(after.as_bytes().to_vec()),
    };
    ctx.dbh()?.audit_append(&[e]).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))
}

fn undo_seal(ctx: &Ctx) -> ApiResult<crypto::SecretKey> {
    // derived (label `bulk-plan`), never stored
    Ok(ctx.dbh()?.db.crypt().purpose_key("bulk-plan"))
}

fn hexs(b: &[u8]) -> String {
    crypto::to_hex(b)
}

/// `409 bulk.plan_used` when the plan of this request's path was run already (also checked before an operation is accepted).
pub(crate) fn check_plan_unused(ctx: &Ctx) -> ApiResult<()> {
    let key = format!("bulkplan/{}", crypto::to_hex(&crypto::hash(ctx.param("plan").as_bytes())[..16])).into_bytes();
    if ctx.dbh()?.db.store().get(BULK_PLANS_USED, &key)?.is_some() {
        return Err(ApiError::new(409, "bulk.plan_used", "This plan was run already. Plan again."));
    }
    Ok(())
}

pub fn run(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.require_scope("update")?;
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let plan = open_token(ctx, ctx.param("plan"))?;
    // a plan that was run is refused first, before anything about the records is looked at
    check_plan_unused(ctx)?;
    let file = plan.str("file").unwrap_or("").to_string();
    // what to write: the records, the version each was planned against, and the values for each
    let (info, ids, tags, sets): (FileInfo, Vec<Vec<u8>>, Vec<String>, Vec<Vec<(usize, String, String)>>) = if plan.str("mode") == Some("rows") {
        let rid = plan.str("rows_id").unwrap_or("").to_string();
        let gone = || ApiError::new(409, "bulk.plan_gone", "The rows of this plan are no longer kept. Plan again.");
        if rid.is_empty() || !rid.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(gone());
        }
        let sealed = dbh.db.store().get(BULK_PLAN_ROWS, format!("bulkrows/{}", rid).as_bytes())?.ok_or_else(gone)?;
        // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
        let plain = crypto::open(&undo_seal(ctx)?, format!("tfmd bulk rows {}", rid).as_bytes(), &sealed).map_err(|_| ApiError::new(422, "bulk.bad_plan", "The plan token is not valid: it was changed, or it is not from this server. Plan again."))?;
        let rows = json::parse(&String::from_utf8_lossy(&plain)).ok().and_then(|j| rows_of_json(&j)).ok_or_else(gone)?;
        // the rows kept are the rows the token was made for
        if plan.str("selection") != Some(&rows_digest(ctx, &rid, &rows)?) {
            return Err(ApiError::new(422, "bulk.bad_plan", "The plan token is not valid: it was changed, or it is not from this server. Plan again."));
        }
        let info = dbh.file(&file)?.ok_or_else(|| file_missing(&file))?;
        if ask(ctx.door(), &p, Privilege::FileUpdate, &Object::db(&dbh.name).file(&file)).is_err() {
            return Err(no_update_right(&file));
        }
        (info, rows.iter().map(|r| r.id.clone().into_bytes()).collect(), rows.iter().map(|r| r.tag.clone()).collect(), rows.into_iter().map(|r| r.set).collect())
    } else {
        let set = parse_set(ctx, &file, plan.get("set").unwrap_or(&Json::Null))?;
        let sel = select(ctx, &file, plan.get("where").unwrap_or(&Json::Null))?;
        if plan.str("selection") != Some(&sel.digest) {
            return Err(ApiError::new(409, "bulk.selection_changed", "The records selected are not the ones that were planned: one was added, removed or changed. Plan again."));
        }
        let n = sel.ids.len();
        (sel.info, sel.ids, sel.tags, vec![set; n])
    };
    prune_undo(&dbh)?;
    // a plan runs once: its id is kept (with its expiry) in the database, and a second run is refused
    {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let key = format!("bulkplan/{}", crypto::to_hex(&crypto::hash(ctx.param("plan").as_bytes())[..16])).into_bytes();
        if dbh.db.store().get(BULK_PLANS_USED, &key)?.is_some() {
            return Err(ApiError::new(409, "bulk.plan_used", "This plan was run already. Plan again."));
        }
        let mut b = store::Batch::new();
        b.put(BULK_PLANS_USED, &key, plan.num("exp").unwrap_or(0).to_string().as_bytes());
        dbh.db.commit(b, &[]).map_err(ApiError::internal)?;
    }
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(h) = &ctx.api.cfg.test_hook {
        h("bulk.before_write");
    }
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    // what each written record changed: its id and, per position the run set, the whole field's stored bytes before and after
    let (mut changed, mut conflicts, mut rejected) = (Vec::<(Vec<u8>, Vec<Moved>)>::new(), Vec::<Json>::new(), Vec::<Json>::new());
    // as an operation: progress counts the records, and a cancel stops the run before the next record (what was written stays, and is undoable)
    ctx.op_total(ids.len() as u64);
    let mut stopped = false;
    for (i, id) in ids.iter().enumerate() {
        if ctx.cancelled() {
            stopped = true;
            break;
        }
        let r: ApiResult<Option<Vec<Moved>>> = with_txn(ctx, |s, lm| {
            locked(s, lm, info.ks, id, wait, |s| {
                let Some(cur) = s.read(info.ks, id)? else { return Ok(None) };
                // the lock compare is over the record as the caller sees it: a change to a field they may not read is no conflict, and is kept
                if recshape::view_tag(&dbh, &p, &info, id, Some(&cur)) != tags[i] {
                    return Ok(None);
                }
                let incoming = as_view(&info, with_values(&cur, &sets[i]));
                let stored = dbh.prepare(&p, &info, id, &incoming, Some(&cur))?;
                s.write(info.ks, id, &stored)?;
                Ok(Some(sets[i].iter().map(|(pos, _, _)| (*pos, field_bytes(&cur, *pos), field_bytes(&stored, *pos))).collect()))
            })
        });
        let idt = String::from_utf8_lossy(id).into_owned();
        match r {
            Ok(Some(moved)) => changed.push((id.clone(), moved)),
            Ok(None) => conflicts.push(Json::Str(idt)),
            Err(e) => rejected.push(jx::obj(vec![("id", Json::Str(idt)), ("code", jx::s(&e.code)), ("detail", jx::s(&e.detail))])),
        }
        ctx.op_step();
    }
    let undo_id = hexs(&crypto::random_bytes(8));
    let now = audit::now_ms();
    let expires = now + ctx.api.sys.bulk_undo_days() * 86_400_000;
    let recs = Json::Arr(
        changed
            .iter()
            .map(|(id, moved)| {
                let set = Json::Arr(moved.iter().map(|(pos, before, after)| Json::Arr(vec![jx::n(*pos as u64), jx::s(&hexs(before)), jx::s(&hexs(after))])).collect());
                jx::obj(vec![("id", Json::Str(String::from_utf8_lossy(id).into_owned())), ("set", set)])
            })
            .collect(),
    );
    let secret = jx::obj(vec![("file", jx::s(&file)), ("records", recs)]).to_text();
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let sealed = crypto::seal(&undo_seal(ctx)?, format!("tfmd bulk undo {}", undo_id).as_bytes(), secret.as_bytes());
    let meta = jx::obj(vec![("runner", jx::s(p.user())), ("at", jx::n(now)), ("expires", jx::n(expires)), ("file", jx::s(&file)), ("changed", jx::n(changed.len() as u64)), ("state", jx::s("ready"))]);
    let entry = Entry {
        time_ms: now,
        session: 0,
        actor: p.actor(),
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: AUDIT_FILE,
        record_id: format!("bulk run{} {} selected {} changed {} conflicts {} rejected {}", undo_id, file, ids.len(), changed.len(), conflicts.len(), rejected.len()).into_bytes(),
        fields: vec![info.ks],
        action: Action::Write,
        outcome: Outcome::Success,
        before: None,
        after: Some(format!("{{\"file\":{},\"selected\":{},\"changed\":{},\"conflicts\":{},\"rejected\":{}}}", Json::Str(file.clone()).to_text(), ids.len(), changed.len(), conflicts.len(), rejected.len()).into_bytes()),
    };
    let mut batch = store::Batch::new();
    batch.put(BULK_UNDO, format!("bulk/{}", undo_id).as_bytes(), &sealed);
    batch.put(BULK_UNDO_META, format!("bulkmeta/{}", undo_id).as_bytes(), meta.to_text().as_bytes());
    dbh.db.commit(batch, &[entry]).map_err(|e| ApiError::internal(format!("the undo record could not be written: {}", e)))?;
    dbh.hub.notify();
    Ok(Response::new(200).json(
        jx::obj(vec![
            ("undo", jx::s(&undo_id)),
            ("selected", jx::n(ids.len() as u64)),
            ("changed", jx::n(changed.len() as u64)),
            ("conflicts", Json::Arr(conflicts)),
            ("rejected", Json::Arr(rejected)),
            ("undo_expires_at", jx::s(&timefmt::iso8601(expires))),
            ("cancelled", jx::b(stopped)),
        ])
        .to_text(),
    ))
}

/// Deletes the undo records whose time is up.
fn prune_undo(dbh: &crate::dbs::DbHandle) -> ApiResult<()> {
    let now = audit::now_ms();
    let rows = dbh.db.store().range(BULK_UNDO_META, Some(b"bulkmeta/"), Some(b"bulkmeta0"), Direction::Forward, None)?;
    let mut b = store::Batch::new();
    for (k, v) in rows {
        let exp = json::parse(&String::from_utf8_lossy(&v)).ok().and_then(|j| j.num("expires")).unwrap_or(0);
        if exp < now {
            let id = String::from_utf8_lossy(&k[9..]).into_owned();
            b.delete(BULK_UNDO_META, &k);
            b.delete(BULK_UNDO, format!("bulk/{}", id).as_bytes());
        }
    }
    // the marks of plans that have expired (an expired token is refused before it is looked up)
    for (k, v) in dbh.db.store().range(BULK_PLANS_USED, Some(b"bulkplan/"), Some(b"bulkplan0"), Direction::Forward, None)? {
        if String::from_utf8_lossy(&v).parse::<u64>().unwrap_or(0) < now {
            b.delete(BULK_PLANS_USED, &k);
        }
    }
    // the rows of expired `rows` plans
    for (k, v) in dbh.db.store().range(BULK_PLAN_ROWS_EXPIRY, Some(b"bulkrowsexp/"), Some(b"bulkrowsexp0"), Direction::Forward, None)? {
        if String::from_utf8_lossy(&v).parse::<u64>().unwrap_or(0) < now {
            let rid = String::from_utf8_lossy(&k[12..]).into_owned();
            b.delete(BULK_PLAN_ROWS_EXPIRY, &k);
            b.delete(BULK_PLAN_ROWS, format!("bulkrows/{}", rid).as_bytes());
        }
    }
    if !b.is_empty() {
        dbh.db.commit(b, &[]).map_err(ApiError::internal)?;
    }
    Ok(())
}

pub fn undo(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.require_scope("update")?;
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let id = ctx.param("id").to_string();
    if !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::new(404, "bulk.not_found", "There is no such bulk update."));
    }
    let meta_key = format!("bulkmeta/{}", id).into_bytes();
    let meta = dbh.db.store().get(BULK_UNDO_META, &meta_key)?.and_then(|v| json::parse(&String::from_utf8_lossy(&v)).ok()).ok_or_else(|| ApiError::new(404, "bulk.not_found", "There is no such bulk update."))?;
    ask(ctx.door(), &p, Privilege::BulkCancel, &Object::db(&dbh.name).owner(meta.str("runner")))?;
    if meta.num("expires").unwrap_or(0) < audit::now_ms() {
        return Err(ApiError::new(410, "bulk.undo_expired", "The undo record has expired. It is kept for the number of days the bulk_undo_days setting says."));
    }
    if meta.str("state") != Some("ready") {
        return Err(ApiError::new(409, "bulk.already_undone", "This update was undone already."));
    }
    let sealed = dbh.db.store().get(BULK_UNDO, format!("bulk/{}", id).as_bytes())?.ok_or_else(|| ApiError::new(404, "bulk.not_found", "There is no such bulk update."))?;
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let plain = crypto::open(&undo_seal(ctx)?, format!("tfmd bulk undo {}", id).as_bytes(), &sealed).map_err(|_| ApiError::internal("The undo record cannot be opened."))?;
    let rec = json::parse(&String::from_utf8_lossy(&plain)).map_err(ApiError::internal)?;
    let file = rec.str("file").unwrap_or("").to_string();
    let info = dbh.file(&file)?.ok_or_else(|| file_missing(&file))?;
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    let (mut restored, mut conflicts, mut rejected) = (0u64, Vec::<Json>::new(), Vec::<Json>::new());
    for r in rec.arr("records").map(|v| v.as_slice()).unwrap_or(&[]) {
        let rid = r.str("id").unwrap_or("").as_bytes().to_vec();
        // an undo record of the new form keeps the positions the run set (their whole fields before and after); one made by an earlier
        // build keeps the whole record before and a hash of it after, and is undone as it always was until it expires
        let positions: Option<Vec<Moved>> = r.arr("set").map(|items| {
            items
                .iter()
                .filter_map(|t| {
                    let Json::Arr(x) = t else { return None };
                    let (Some(Json::Num(p)), Some(Json::Str(b)), Some(Json::Str(a))) = (x.first(), x.get(1), x.get(2)) else { return None };
                    Some((p.parse().ok()?, hex_decode(b)?, hex_decode(a)?))
                })
                .collect()
        });
        let before = hex_decode(r.str("before").unwrap_or("")).unwrap_or_default();
        let after = r.str("after").unwrap_or("").to_string();
        let res: ApiResult<bool> = with_txn(ctx, |s, lm| {
            locked(s, lm, info.ks, &rid, wait, |s| {
                let Some(cur) = s.read(info.ks, &rid)? else { return Ok(false) };
                match &positions {
                    Some(moved) => {
                        // every position the run set still holds what the run left there: put the run's values back onto the CURRENT
                        // record (every other field as it is now), through `prepare` with the view's mask
                        if moved.iter().any(|(pos, _, after)| field_bytes(&cur, *pos) != *after) {
                            return Ok(false);
                        }
                        let back: Vec<(usize, Vec<u8>)> = moved.iter().map(|(pos, before, _)| (*pos, before.clone())).collect();
                        let incoming = as_view(&info, put_fields(&cur, &back));
                        let stored = trim_empty_tail(dbh.prepare(&p, &info, &rid, &incoming, Some(&cur))?);
                        s.write(info.ks, &rid, &stored)?;
                        Ok(true)
                    }
                    None if etag(&cur) == after => {
                        s.write(info.ks, &rid, &before)?;
                        Ok(true)
                    }
                    None => Ok(false),
                }
            })
        });
        let idt = String::from_utf8_lossy(&rid).into_owned();
        match res {
            Ok(true) => restored += 1,
            Ok(false) => conflicts.push(Json::Str(idt)),
            Err(e) => rejected.push(jx::obj(vec![("id", Json::Str(idt)), ("code", jx::s(&e.code)), ("detail", jx::s(&e.detail))])),
        }
    }
    let mut m2 = meta.clone();
    if let Json::Obj(m) = &mut m2 {
        m.retain(|(k, _)| k != "state");
        m.push(("state".into(), jx::s("undone")));
        m.push(("undone_by".into(), jx::s(&p.actor())));
    }
    let mut b = store::Batch::new();
    b.put(BULK_UNDO_META, &meta_key, m2.to_text().as_bytes());
    let entry = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: p.actor(),
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: AUDIT_FILE,
        record_id: format!("bulk undo{} restored {} conflicts {} rejected {}", id, restored, conflicts.len(), rejected.len()).into_bytes(),
        fields: vec![info.ks],
        action: Action::Write,
        outcome: Outcome::Success,
        before: None,
        after: Some(format!("{{\"restored\":{},\"conflicts\":{},\"rejected\":{}}}", restored, conflicts.len(), rejected.len()).into_bytes()),
    };
    dbh.db.commit(b, &[entry]).map_err(|e| ApiError::internal(format!("{}", e)))?;
    dbh.hub.notify();
    Ok(Response::new(200).json(jx::obj(vec![("undo", jx::s(&id)), ("restored", jx::n(restored)), ("conflicts", Json::Arr(conflicts)), ("rejected", Json::Arr(rejected))]).to_text()))
}
