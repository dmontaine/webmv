// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The table control's source contract, on the server, for the form list of an app (table design
//! sections 1 to 3, round 2a, read only).  One route family under `.../forms/{form}/table`:
//!
//! - `POST table`: a page of rows.  Sort (several keys, the id breaks ties), filters (equals, range,
//!   contains, starts with, empty, not empty, in a list) and `q`, all on visible, unmasked, unencrypted
//!   form fields only (anything else is refused, loudly); the count (`exact` up to the cap, `capped`,
//!   `unknown` - never a guess); a held snapshot with `offset` access up to the cap; above it keyset
//!   paging by an opaque cursor, MAC'd and bound to the person and to the source (sort, filters, form,
//!   version); seek by value; fetch by ids; totals and break rows with the minimum-count withholding.
//! - `POST table/distinct`: the distinct values of a column ("pick from values"), capped.
//! - `GET table/held/{id}`, `DELETE table/held/{id}`: a held result by offset; releasing it.
//! - `GET / PUT / DELETE table/layout`: the person's layout of this table (columns, widths, frozen).
//! - `GET table/views`, `PUT / DELETE table/views/{view}`: saved views, per person and (by a
//!   developer) per app.
//!
//! The server never invents what the engine did not say: a sort is the engine's, a count is the
//! engine's, and a page that follows a cursor is a keyset query the engine runs over the same
//! ordering (sort keys, then the id).

use crate::apps::{
    app_key, audit_app, base_tree, in_scope, like_escape, open_app, open_form, path_expr, path_value, record_view_json, scalar_text, scope_cond, searchable, session_params, split_fields,
    test_cond, view_of, AppCtx, FFld, FF,
};
use crate::dbs::FileInfo;
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::queries::{query_error, ApiHost};
use crate::records::valid_id;
use crate::Ctx;
use auth::jx::{self, Get};
use crate::facts::{ask, may};
use auth::authz::{Object, Privilege};
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use query::{Input, Params, RunCtx};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::Reader;
use text::json::{self, Json};

/// `db.develop` for the person of an app's request.
fn develops(a: &AppCtx) -> bool {
    ask(a.door(), &a.p, Privilege::DbDevelop, &Object::db(&a.dbh.name)).is_ok()
}

/// How long a held result lives after its last use.
pub const HELD_TTL: Duration = Duration::from_secs(limits::HELD_TABLE_SECS);
/// Held results one session keeps at a time (the oldest is let go for a new one).
const HELD_PER_SESSION: usize = limits::HELD_PER_SESSION;
const MAX_LIMIT: usize = limits::TABLE_PAGE_MAX;
const MAX_SORT: usize = limits::TABLE_SORT_KEYS;
const MAX_FILTERS: usize = limits::TABLE_FILTERS;
const MAX_IN: usize = limits::TABLE_IN_VALUES;
const MAX_GROUPS: usize = limits::TABLE_GROUPS;
const MAX_SAVED: usize = limits::TABLE_VIEWS;
const MAX_STORED: usize = limits::TABLE_VIEW_BYTES;

// ---- held results ---------------------------------------------------------------------------------

struct HeldSet {
    owner: String,
    digest: String,
    ids: Arc<Vec<Vec<u8>>>,
    last: Instant,
}

/// The held snapshots of sorted / filtered lists: the ids in order, kept per session with a quota and an
/// expiry; a page of one is `offset` access.  Each id is one cell of the server's one held-cells budget (shared with the held query results):
/// a table that does not fit is not held, and pages by keyset (self-configuration 2b names rows 124, 126, 127).
pub struct Held {
    sets: Mutex<HashMap<String, HeldSet>>,
    budget: Arc<query::HeldBudget>,
}

impl Default for Held {
    fn default() -> Held {
        Held::with_budget(query::HeldBudget::new(limits::HELD_RESULT_CELLS as u64))
    }
}

impl Held {
    pub fn with_budget(budget: Arc<query::HeldBudget>) -> Held {
        Held { sets: Mutex::new(HashMap::new()), budget }
    }

    /// Lets go of what has expired, giving its cells back.
    fn sweep(&self, m: &mut HashMap<String, HeldSet>) {
        let now = Instant::now();
        m.retain(|_, s| {
            let keep = now.duration_since(s.last) < HELD_TTL;
            if !keep {
                self.budget.give_back(query::Holder::Table, s.ids.len() as u64);
            }
            keep
        });
    }

    /// Holds the ids; None when they do not fit the server's cells (the caller pages by keyset).  At the session's own quota its own oldest
    /// is let go - never another person's.
    fn put(&self, owner: &str, digest: &str, ids: Vec<Vec<u8>>) -> Option<String> {
        let mut m = self.sets.lock().unwrap_or_else(|e| e.into_inner());
        self.sweep(&mut m);
        while m.values().filter(|s| s.owner == owner).count() >= HELD_PER_SESSION {
            let oldest = m.iter().filter(|(_, s)| s.owner == owner).min_by_key(|(_, s)| s.last).map(|(k, _)| k.clone());
            match oldest.and_then(|k| m.remove(&k)) {
                Some(s) => self.budget.give_back(query::Holder::Table, s.ids.len() as u64),
                None => break,
            }
        }
        if !self.budget.take(query::Holder::Table, ids.len() as u64) {
            self.budget.note_table_fallback();
            return None;
        }
        let id = crypto::to_hex(&crypto::random_bytes(16));
        m.insert(id.clone(), HeldSet { owner: owner.to_string(), digest: digest.to_string(), ids: Arc::new(ids), last: Instant::now() });
        Some(id)
    }

    /// The held ids of `id` for this owner; `digest` (when given) must be the source's.
    fn get(&self, owner: &str, id: &str, digest: Option<&str>) -> Option<Arc<Vec<Vec<u8>>>> {
        let mut m = self.sets.lock().unwrap_or_else(|e| e.into_inner());
        self.sweep(&mut m);
        let s = m.get_mut(id)?;
        if s.owner != owner || digest.is_some_and(|d| d != s.digest) {
            return None;
        }
        s.last = Instant::now();
        Some(s.ids.clone())
    }

    fn release(&self, owner: &str, id: &str) {
        let mut m = self.sets.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(id).is_some_and(|s| s.owner == owner) {
            if let Some(s) = m.remove(id) {
                self.budget.give_back(query::Holder::Table, s.ids.len() as u64);
            }
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let m = self.sets.get_mut().unwrap_or_else(|e| e.into_inner());
        for s in m.values() {
            self.budget.give_back(query::Holder::Table, s.ids.len() as u64);
        }
    }
}

fn owner_of(ctx: &Ctx, a: &AppCtx) -> ApiResult<String> {
    let ident = ctx.ident()?;
    Ok(format!("{}\u{0}{:p}", a.p.user(), Arc::as_ptr(&ident.session)))
}

// ---- errors -----------------------------------------------------------------------------------------

fn held_gone() -> ApiError {
    ApiError::new(404, "table.held_gone", "This list was kept for you for a while and has expired, was released or is not yours. Ask for it again; send the focused row's id as the anchor to land on it.")
}

fn cursor_invalid(why: &str) -> ApiError {
    ApiError::new(400, "table.cursor_invalid", format!("The cursor is not valid here because {}. Open the list again.", why))
}

fn op_not_allowed(msg: String, field: &str) -> ApiError {
    ApiError::new(422, "table.op_not_allowed", msg).with("field", jx::s(field))
}

// ---- the source: sort, filters, q ---------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Key<'a> {
    f: &'a FFld,
    desc: bool,
    /// Digit runs of this text column compare by value (2 before 10): the sort, and the tests that page through it.
    natural: bool,
}

/// A test on the sort key `k`, comparing in natural order when the key does (the query tree's `natural` on the test).
fn keyed(k: &Key, c: Json) -> Json {
    if !k.natural {
        return c;
    }
    match c {
        Json::Obj(mut m) => {
            for (name, v) in m.iter_mut() {
                if name == "test" {
                    if let Json::Obj(t) = v {
                        t.push(("natural".into(), jx::b(true)));
                    }
                }
            }
            Json::Obj(m)
        }
        other => other,
    }
}

#[derive(Debug, Clone)]
enum Op {
    Equals(String),
    Range(Option<String>, Option<String>),
    Contains(String),
    Starts(String),
    Empty,
    NotEmpty,
    In(Vec<String>),
}

struct Filt<'a> {
    f: &'a FFld,
    op: Op,
}

struct Source<'a> {
    sort: Vec<Key<'a>>,
    filters: Vec<Filt<'a>>,
    q: String,
}

fn is_number(ty: &str) -> bool {
    ty.starts_with("number") || ty == "integer"
}

/// Whether a value of this field's type is compared by order (a range, a sort).
fn ordered(f: &FFld) -> bool {
    f.ty != "boolean"
}

fn textish(f: &FFld) -> bool {
    f.ty == "text" || f.ty == "ref"
}

/// Whether the values the caller reads of this field are encrypted in the file (own file or the target of
/// a ref): a table never sorts, filters or lists values of such a field.
fn encrypted(a: &AppCtx, ff: &FF, f: &FFld) -> bool {
    let file = match f.path.last() {
        None => ff.file.clone(),
        Some((file, hid, _)) => a.st.files.get(file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(*hid)).and_then(|fd| fd.refspec.as_ref()).map(|rs| rs.file.clone()).unwrap_or_default(),
    };
    let Some(meta) = a.st.files.get(&file) else { return true };
    let Some(pos) = meta.def.as_ref().and_then(|d| d.field_by_id(f.id)).map(|fd| fd.pos) else { return true };
    meta.is_encrypted(pos)
}

/// A field a table may sort, filter or list the values of: on the form, visible, unmasked, unencrypted.
fn table_field<'a>(a: &AppCtx, ff: &'a FF, key: &str, what: &str) -> ApiResult<&'a FFld> {
    let f = searchable(a, ff, key, what)?;
    if encrypted(a, ff, f) {
        return Err(ApiError::new(422, "table.field_encrypted", format!("The field {} is encrypted, and a table never sorts, filters or lists the values of an encrypted field. Use another column.", f.name)).with("field", jx::s(&f.key)));
    }
    Ok(f)
}

fn text_of(j: &Json, what: &str) -> ApiResult<String> {
    scalar_text(j).map_err(|m| ApiError::bad(format!("The value of {} cannot be used. {}", what, m)))
}

fn parse_filter<'a>(a: &AppCtx, ff: &'a FF, j: &Json) -> ApiResult<Filt<'a>> {
    let key = j.str("field").ok_or_else(|| ApiError::bad("A filter names no field. Give it the field it applies to."))?;
    let f = table_field(a, ff, key, "the filter")?;
    let op = j.str("op").ok_or_else(|| ApiError::bad("A filter names no operator. Give it one: equals, range, contains, starts_with, empty, not_empty or in."))?;
    let one = |name: &str| -> ApiResult<String> { text_of(j.get(name).ok_or_else(|| ApiError::bad(format!("The filter {} needs a {}. Give it one.", op, name)))?, name) };
    let op = match op {
        "equals" => Op::Equals(one("value")?),
        "range" => {
            let side = |n: &str| -> ApiResult<Option<String>> {
                match j.get(n) {
                    None | Some(Json::Null) => Ok(None),
                    Some(v) => text_of(v, n).map(|t| if t.is_empty() { None } else { Some(t) }),
                }
            };
            let (from, to) = (side("from")?, side("to")?);
            if from.is_none() && to.is_none() {
                return Err(ApiError::bad("A range needs from, to or both. Give at least one."));
            }
            if !ordered(f) {
                return Err(op_not_allowed(format!("The field {} has no order, so a range does not apply to its type {}. Use another operator.", f.name, f.ty), &f.key));
            }
            Op::Range(from, to)
        }
        "contains" | "starts_with" => {
            if !textish(f) {
                return Err(op_not_allowed(format!("The field {} is of type {}, and contains and starts with apply to text. Use another operator.", f.name, f.ty), &f.key));
            }
            let v = one("value")?;
            if op == "contains" {
                Op::Contains(v)
            } else {
                Op::Starts(v)
            }
        }
        "empty" => Op::Empty,
        "not_empty" => Op::NotEmpty,
        "in" => {
            let list = j.arr("values").ok_or_else(|| ApiError::bad("The filter in needs a list of values. Give it one."))?;
            if list.is_empty() || list.len() > MAX_IN {
                return Err(ApiError::bad(format!("An in filter holds 1 to {} values. Send fewer or more.", MAX_IN)));
            }
            Op::In(list.iter().map(|v| text_of(v, "values")).collect::<ApiResult<Vec<_>>>()?)
        }
        other => return Err(ApiError::bad(format!("{:?} is not a filter operator. Use equals, range, contains, starts_with, empty, not_empty or in.", other))),
    };
    Ok(Filt { f, op })
}

fn parse_sort<'a>(a: &AppCtx, ff: &'a FF, b: &Json) -> ApiResult<Vec<Key<'a>>> {
    let mut out: Vec<Key> = Vec::new();
    let list = match b.get("sort") {
        None | Some(Json::Null) => return Ok(out),
        Some(Json::Arr(l)) => l,
        Some(_) => return Err(ApiError::bad("The sort is not a list. Send a list of objects with a field and desc.")),
    };
    if list.len() > MAX_SORT {
        return Err(ApiError::bad(format!("A sort has at most {} keys. Send fewer.", MAX_SORT)));
    }
    for k in list {
        let f = table_field(a, ff, k.str("field").ok_or_else(|| ApiError::bad("A sort key names no field. Give it the field to sort by."))?, "the sort")?;
        if f.shape != "single" || !ordered(f) {
            return Err(ApiError::new(422, "table.not_sortable", format!("The field {} cannot be sorted: only a single-valued field with an order can. Use another column.", f.name)).with("field", jx::s(&f.key)));
        }
        if out.iter().any(|x| x.f.key == f.key) {
            return Err(ApiError::bad(format!("The field {} is a sort key twice. Name each key once.", f.name)));
        }
        out.push(Key { f, desc: k.boolean("desc").unwrap_or(false), natural: k.boolean("natural").unwrap_or(false) });
    }
    Ok(out)
}

fn parse_source<'a>(a: &AppCtx, ff: &'a FF, b: &Json) -> ApiResult<Source<'a>> {
    let sort = parse_sort(a, ff, b)?;
    let mut filters = Vec::new();
    match b.get("filters") {
        None | Some(Json::Null) => {}
        Some(Json::Arr(l)) => {
            if l.len() > MAX_FILTERS {
                return Err(ApiError::bad(format!("A list has at most {} filters. Send fewer.", MAX_FILTERS)));
            }
            for j in l {
                filters.push(parse_filter(a, ff, j)?);
            }
        }
        Some(_) => return Err(ApiError::bad("The filters member is not a list. Send a list of filters.")),
    }
    let q = match b.get("q") {
        None | Some(Json::Null) => String::new(),
        Some(Json::Str(s)) => s.clone(),
        Some(_) => return Err(ApiError::bad("The q member is not a text. Send the text to search for.")),
    };
    Ok(Source { sort, filters, q })
}

impl Source<'_> {
    fn canon(&self, a: &AppCtx, ff: &FF) -> String {
        let mut s = format!("{}\n{}\n{}\n{}\n", a.dbh.name, a.app, ff.name, a.loaded.version);
        for k in &self.sort {
            s.push_str(&format!("sort {} {}{}\n", k.f.key, k.desc, if k.natural { " natural" } else { "" }));
        }
        for f in &self.filters {
            s.push_str(&format!("filter {} {:?}\n", f.f.key, f.op));
        }
        s.push_str(&format!("q {}\n", self.q));
        s
    }

    fn digest(&self, a: &AppCtx, ff: &FF) -> String {
        crypto::to_hex(&crypto::hash(self.canon(a, ff).as_bytes())[..16])
    }

    /// The conditions of the source: the form's row scope, the filters and the search text.
    fn conds(&self, a: &AppCtx, ff: &FF, params: &mut Params) -> ApiResult<Vec<Json>> {
        let mut conds: Vec<Json> = Vec::new();
        let mut n = 0usize;
        let mut param = |params: &mut Params, v: Json| -> String {
            n += 1;
            let name = format!("t{}", n);
            params.insert(name.clone(), v);
            name
        };
        if let Some(c) = scope_cond(ff)? {
            conds.push(c);
        }
        for f in &self.filters {
            let e = path_expr(f.f);
            conds.push(match &f.op {
                Op::Equals(v) => {
                    let p = param(params, Json::Str(v.clone()));
                    test_cond(e, "=", &p)
                }
                Op::Range(from, to) => match (from, to) {
                    (Some(x), Some(y)) => {
                        let (p, q) = (param(params, Json::Str(x.clone())), param(params, Json::Str(y.clone())));
                        jx::obj(vec![("test", jx::obj(vec![("expr", e), ("op", jx::s("between")), ("values", Json::Arr(vec![jx::obj(vec![("param", jx::s(&p))]), jx::obj(vec![("param", jx::s(&q))])]))]))])
                    }
                    (Some(x), None) => {
                        let p = param(params, Json::Str(x.clone()));
                        test_cond(e, ">=", &p)
                    }
                    (None, Some(y)) => {
                        let p = param(params, Json::Str(y.clone()));
                        test_cond(e, "<=", &p)
                    }
                    (None, None) => unreachable!("checked when parsed"),
                },
                Op::Contains(v) => {
                    let p = param(params, Json::Str(format!("%{}%", like_escape(v))));
                    test_cond(e, "like", &p)
                }
                Op::Starts(v) => {
                    let p = param(params, Json::Str(format!("{}%", like_escape(v))));
                    test_cond(e, "like", &p)
                }
                Op::Empty => no_value(e, "is_empty"),
                Op::NotEmpty => no_value(e, "not_empty"),
                Op::In(list) => {
                    let p = param(params, Json::Arr(list.iter().map(|x| Json::Str(x.clone())).collect()));
                    jx::obj(vec![("test", jx::obj(vec![("expr", e), ("op", jx::s("in")), ("values", Json::Arr(vec![jx::obj(vec![("param", jx::s(&p))])]))]))])
                }
            });
        }
        if !self.q.is_empty() {
            let mut any = Vec::new();
            for f in ff.fields.iter().filter(|f| f.ty == "text" && f.shape == "single" && !f.hidden && !f.masked && f.path.is_empty() && !encrypted(a, ff, f)) {
                any.push(test_cond(path_expr(f), "like", "q"));
            }
            if any.is_empty() {
                any.push(test_cond(jx::obj(vec![("id", jx::b(true))]), "like", "q"));
            }
            params.insert("q".into(), Json::Str(format!("%{}%", like_escape(&self.q))));
            conds.push(jx::obj(vec![("or", Json::Arr(any))]));
        }
        Ok(conds)
    }
}

fn no_value(expr: Json, op: &str) -> Json {
    jx::obj(vec![("test", jx::obj(vec![("expr", expr), ("op", jx::s(op))]))])
}

fn and_of(mut conds: Vec<Json>) -> Option<Json> {
    match conds.len() {
        0 => None,
        1 => conds.pop(),
        _ => Some(jx::obj(vec![("and", Json::Arr(conds))])),
    }
}

/// The sort members of a tree: the keys (flipped when `reverse`), then the id as the last, tie-breaking key.
fn sort_json(keys: &[Key], reverse: bool) -> Json {
    let mut out: Vec<Json> = keys
        .iter()
        .map(|k| {
            let mut v = vec![("expr", path_expr(k.f)), ("desc", jx::b(k.desc ^ reverse))];
            if k.natural {
                v.push(("natural", jx::b(true)));
            }
            jx::obj(v)
        })
        .collect();
    out.push(jx::obj(vec![("expr", jx::obj(vec![("id", jx::b(true))])), ("desc", jx::b(reverse))]));
    Json::Arr(out)
}

fn list_tree(ff: &FF, conds: Vec<Json>, sort: Option<Json>, limit: Option<usize>) -> Json {
    let mut t = base_tree(ff, None, and_of(conds));
    if let Json::Obj(m) = &mut t {
        if let Some(s) = sort {
            m.push(("sort".into(), s));
        }
        if let Some(n) = limit {
            m.push(("limit".into(), jx::n(n as u64)));
        }
    }
    t
}

fn run_tree(a: &AppCtx, ctx: &Ctx, tree: &Json, params: &Params) -> ApiResult<query::ResultSet> {
    let host = ApiHost { dbh: &a.dbh, p: &a.p, client: ctx.client.clone(), door: a.door() };
    let snap = a.dbh.db.store().snapshot()?;
    let out = a.dbh.engine.run(&snap.as_ref(), &a.st, &host, a.p.user(), Input::Tree(tree), params, &mut RunCtx::default()).map_err(query_error)?;
    Ok(out.result)
}

fn ids_of(rs: &query::ResultSet) -> Vec<Vec<u8>> {
    rs.rows.iter().filter_map(|r| r.first()).filter_map(|c| if let query::Cell::Text(t) = c { Some(t.clone().into_bytes()) } else { None }).collect()
}

fn cell_text(j: &Json) -> Option<String> {
    match j {
        Json::Null => None,
        Json::Str(s) => Some(s.clone()),
        Json::Num(n) => Some(n.clone()),
        Json::Bool(b) => Some(b.to_string()),
        other => Some(other.to_text()),
    }
}

fn rows_json(rs: &query::ResultSet) -> Vec<Vec<Json>> {
    match rs.shown(false).to_json(0, usize::MAX / 2).get("rows") {
        Some(Json::Arr(rows)) => rows.iter().map(|r| if let Json::Arr(c) = r { c.clone() } else { vec![] }).collect(),
        _ => vec![],
    }
}

fn count_rows(a: &AppCtx, ctx: &Ctx, ff: &FF, conds: &[Json], params: &Params) -> ApiResult<u64> {
    let mut t = base_tree(ff, None, and_of(conds.to_vec()));
    if let Json::Obj(m) = &mut t {
        m.retain(|(k, _)| k != "verb");
        m.push(("verb".into(), jx::s("count")));
    }
    let rs = run_tree(a, ctx, &t, params)?;
    Ok(rows_json(&rs).first().and_then(|r| r.first()).and_then(cell_text).and_then(|t| t.parse::<u64>().ok()).unwrap_or(0))
}

// ---- the cursor --------------------------------------------------------------------------------------

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn mac_of(key: &crypto::SecretKey, payload: &[u8]) -> String {
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let mut data = b"tfmd table cursor v1\0".to_vec();
    data.extend_from_slice(payload);
    crypto::to_hex(&crypto::keyed_hash(key, &data)[..16])
}

/// What a cursor says: the sort values (None: empty) and the id of the row it stands on.
struct At {
    vals: Vec<Option<String>>,
    id: Vec<u8>,
}

fn make_cursor(key: &crypto::SecretKey, user: &str, digest: &str, at: &At) -> String {
    let payload = jx::obj(vec![
        ("u", jx::s(user)),
        ("s", jx::s(digest)),
        ("v", Json::Arr(at.vals.iter().map(|v| v.as_ref().map_or(Json::Null, |x| jx::s(x))).collect())),
        ("i", jx::s(&String::from_utf8_lossy(&at.id))),
    ])
    .to_text();
    format!("{}.{}", crypto::to_hex(payload.as_bytes()), mac_of(key, payload.as_bytes()))
}

fn read_cursor(key: &crypto::SecretKey, user: &str, digest: &str, text: &str) -> ApiResult<At> {
    let (body, mac) = text.split_once('.').ok_or_else(|| cursor_invalid("it is not one this server made"))?;
    let payload = unhex(body).ok_or_else(|| cursor_invalid("it is not one this server made"))?;
    if !crypto::ct_eq(mac_of(key, &payload).as_bytes(), mac.as_bytes()) {
        return Err(cursor_invalid("it was changed, or this server did not make it"));
    }
    let j = json::parse(&String::from_utf8_lossy(&payload)).map_err(|_| cursor_invalid("it is damaged"))?;
    if j.str("u") != Some(user) {
        return Err(cursor_invalid("it was made for another person"));
    }
    if j.str("s") != Some(digest) {
        return Err(cursor_invalid("it belongs to another list (another sort, filter or form version)"));
    }
    let vals = j.arr("v").ok_or_else(|| cursor_invalid("it is damaged"))?.iter().map(|v| if let Json::Str(s) = v { Some(s.clone()) } else { None }).collect();
    Ok(At { vals, id: j.str("i").ok_or_else(|| cursor_invalid("it is damaged"))?.as_bytes().to_vec() })
}

/// The values of the sort keys of one stored row, as the caller reads them (None: empty).
fn sort_values(a: &AppCtx, ff: &FF, info: &FileInfo, id: &[u8], stored: &[u8], keys: &[Key]) -> Vec<Option<String>> {
    let (data, _, _) = a.dbh.present(&a.p, info, id, stored);
    let cols = split_fields(&data);
    keys.iter()
        .map(|k| {
            let text = if k.f.path.is_empty() {
                let pos = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(k.f.id)).map_or(0, |fd| fd.pos) as usize;
                if pos == 0 {
                    String::new()
                } else {
                    let bytes = cols.get(pos - 1).map_or(&[][..], |v| v.as_slice());
                    String::from_utf8_lossy(bytes.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[])).into_owned()
                }
            } else {
                match path_value(a, ff, k.f, &cols) {
                    Some(Json::Str(s)) => s,
                    _ => String::new(),
                }
            };
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        })
        .collect()
}

// ---- keyset predicates -----------------------------------------------------------------------------------

struct Preds<'p> {
    params: &'p mut Params,
    n: usize,
}

impl Preds<'_> {
    fn val(&mut self, v: &str) -> String {
        self.n += 1;
        let name = format!("k{}", self.n);
        self.params.insert(name.clone(), Json::Str(v.to_string()));
        name
    }

    fn eq(&mut self, k: &Key, v: &Option<String>) -> Json {
        match v {
            Some(v) => {
                let p = self.val(v);
                keyed(k, test_cond(path_expr(k.f), "=", &p))
            }
            None => no_value(path_expr(k.f), "is_empty"),
        }
    }

    /// The rows strictly after `v` in the key's order (`rev`: in the reversed order), or None when nothing is.
    fn after(&mut self, k: &Key, v: &Option<String>, rev: bool) -> Option<Json> {
        let desc = k.desc ^ rev;
        let e = path_expr(k.f);
        match (desc, v) {
            (false, Some(v)) => {
                let p = self.val(v);
                Some(keyed(k, test_cond(e, ">", &p)))
            }
            (false, None) => Some(no_value(e, "not_empty")),
            (true, Some(v)) => {
                let p = self.val(v);
                Some(jx::obj(vec![("or", Json::Arr(vec![keyed(k, test_cond(e.clone(), "<", &p)), no_value(e, "is_empty")]))]))
            }
            (true, None) => None,
        }
    }

    /// Rows after the row `at` stands on, in the order (sort keys, then the id), or the reverse of it.
    fn after_row(&mut self, keys: &[Key], at: &At, rev: bool) -> Json {
        let mut terms: Vec<Json> = Vec::new();
        for i in 0..=keys.len() {
            let mut parts: Vec<Json> = Vec::new();
            for j in 0..i.min(keys.len()) {
                let v = at.vals.get(j).cloned().unwrap_or(None);
                parts.push(self.eq(&keys[j], &v));
            }
            let next = if i < keys.len() {
                self.after(&keys[i], &at.vals.get(i).cloned().unwrap_or(None), rev)
            } else {
                let p = self.val(&String::from_utf8_lossy(&at.id));
                Some(test_cond(jx::obj(vec![("id", jx::b(true))]), if rev { "<" } else { ">" }, &p))
            };
            if let Some(c) = next {
                parts.push(c);
                terms.push(and_of(parts).expect("one at least"));
            }
        }
        and_of_or(terms)
    }

    /// Rows at or after the value `v` of the first sort key (a seek).
    fn from_value(&mut self, k: &Key, v: &str) -> Json {
        let e = path_expr(k.f);
        let p = self.val(v);
        if k.desc {
            jx::obj(vec![("or", Json::Arr(vec![keyed(k, test_cond(e.clone(), "<=", &p)), no_value(e, "is_empty")]))])
        } else {
            keyed(k, test_cond(e, ">=", &p))
        }
    }

    /// Rows strictly before the value `v` of the first sort key.
    fn before_value(&mut self, k: &Key, v: &str) -> Json {
        let e = path_expr(k.f);
        let p = self.val(v);
        if k.desc {
            keyed(k, test_cond(e, ">", &p))
        } else {
            jx::obj(vec![("or", Json::Arr(vec![keyed(k, test_cond(e.clone(), "<", &p)), no_value(e, "is_empty")]))])
        }
    }
}

fn and_of_or(mut terms: Vec<Json>) -> Json {
    if terms.len() == 1 {
        terms.pop().expect("one")
    } else {
        jx::obj(vec![("or", Json::Arr(terms))])
    }
}

// ---- reading a page ----------------------------------------------------------------------------------------

struct Row {
    id: Vec<u8>,
    stored: Vec<u8>,
    json: Json,
}

/// The rows of `ids` the caller may still see (inside the scope, still there), in order; `changed` when some were not.
fn rows_of(ctx: &Ctx, a: &AppCtx, ff: &FF, info: &FileInfo, ids: &[Vec<u8>]) -> ApiResult<(Vec<Row>, bool)> {
    let scoped = if ff.where_.is_some() { Some(in_scope(a, ctx, ff, ids)?) } else { None };
    let mut out = Vec::new();
    let mut changed = false;
    for id in ids {
        if scoped.as_ref().is_some_and(|s| !s.contains(id)) {
            changed = true;
            continue;
        }
        let Some(stored) = a.dbh.db.store().get(info.ks, id)? else {
            changed = true;
            continue;
        };
        let v = view_of(a, ff, info, id, &stored)?;
        out.push(Row { id: id.clone(), json: record_view_json(id, &v), stored });
    }
    Ok((out, changed))
}

fn count_json(kind: &str, value: Option<u64>, cap: u64) -> Json {
    jx::obj(vec![("kind", jx::s(kind)), ("value", value.map_or(Json::Null, jx::n)), ("cap", jx::n(cap))])
}

/// The page size of a table request: the body's `page_size` (1 to the table's largest page, 50 when left out).  The old `limit`
/// member is refused naming the new one.
fn page_limit(b: &Json) -> ApiResult<usize> {
    if b.get("limit").is_some() {
        return Err(ApiError::bad("The limit member is not used any more. Send page_size, and cursor to go on."));
    }
    match b.get("page_size") {
        None | Some(Json::Null) => Ok(limits::TABLE_PAGE_DEFAULT),
        Some(Json::Num(n)) => n.parse::<usize>().ok().filter(|n| (1..=MAX_LIMIT).contains(n)).ok_or_else(|| ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", MAX_LIMIT))),
        Some(_) => Err(ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", MAX_LIMIT))),
    }
}

fn cap_of(ctx: &Ctx, b: &Json) -> ApiResult<u64> {
    let max = ctx.api.sys.table_count_cap();
    match b.get("cap") {
        None | Some(Json::Null) => Ok(max),
        Some(Json::Num(n)) => n.parse::<u64>().ok().filter(|n| (1..=max).contains(n)).ok_or_else(|| ApiError::bad(format!("The cap must be a whole number from 1 to {}, the table_count_cap setting. Send one in that range.", max))),
        Some(_) => Err(ApiError::bad("The cap must be a whole number. Send one.")),
    }
}

// ---- POST table ----------------------------------------------------------------------------------------------

pub fn query(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let b = ctx.json_body()?;
    let limit = page_limit(&b)?;

    // fetch by ids: reload changed rows (the scope still holds)
    if let Some(Json::Arr(list)) = b.get("ids") {
        if list.is_empty() || list.len() > limits::TABLE_IDS_PER_FETCH {
            return Err(ApiError::bad(format!("The ids member holds 1 to {} record ids. Send fewer or more.", limits::TABLE_IDS_PER_FETCH)));
        }
        let ids = list.iter().map(|x| if let Json::Str(s) = x { valid_id(s) } else { Err(ApiError::bad("An id is not text. Send the ids as texts.")) }).collect::<ApiResult<Vec<_>>>()?;
        let (rows, _) = rows_of(ctx, &a, &ff, &info, &ids)?;
        let missing: Vec<Json> = ids.iter().filter(|i| !rows.iter().any(|r| &r.id == *i)).map(|i| Json::Str(crate::apps::s(i))).collect();
        audit_app(ctx, &a, &info, format!("table ids {}", rows.len()).as_bytes(), Action::Read, &ff.name, &format!("table rows by id: {}", rows.len()))?;
        return Ok(Response::new(200).json(jx::obj(vec![("items", Json::Arr(rows.into_iter().map(|r| r.json).collect())), ("next", Json::Null), ("missing", Json::Arr(missing))]).to_text()));
    }

    let src = parse_source(&a, &ff, &b)?;
    let cap = cap_of(ctx, &b)?;
    let digest = src.digest(&a, &ff);
    let owner = owner_of(ctx, &a)?;
    let key = app_key(&a.dbh)?;
    let user = a.p.user().to_string();
    let mut params = session_params(&a);
    let conds = src.conds(&a, &ff, &mut params)?;
    let prev = match b.str("direction") {
        None | Some("next") => false,
        Some("prev") => true,
        Some(_) => return Err(ApiError::bad("The direction must be next or prev. Send one of them.")),
    };
    let cursor = match b.str("cursor") {
        Some(c) => Some(read_cursor(&key, &user, &digest, c)?),
        None => None,
    };
    let seek: Option<String> = match b.get("seek") {
        None | Some(Json::Null) => None,
        Some(s) => {
            if src.sort.is_empty() {
                return Err(ApiError::bad("A seek needs a sort, because it goes to a value of the first sort key. Send a sort."));
            }
            Some(text_of(s.get("value").ok_or_else(|| ApiError::bad("The seek needs a value. Send it as {\"value\": ...}."))?, "seek")?)
        }
    };
    let offset_req = match b.get("offset") {
        None | Some(Json::Null) => None,
        Some(Json::Num(n)) => Some(n.parse::<usize>().map_err(|_| ApiError::bad("The offset must be a whole number. Send one."))?),
        Some(_) => return Err(ApiError::bad("The offset must be a whole number. Send one.")),
    };
    let anchor = b.str("anchor").map(|s| s.as_bytes().to_vec());
    let hold = b.boolean("hold").unwrap_or(true);

    // ---- the held snapshot, or a fresh count
    let mut snapshot: Option<(Arc<Vec<Vec<u8>>>, Option<String>)> = None;
    let mut count = Json::Null;
    let mut first: Option<Vec<Vec<u8>>> = None; // the first cap+1 ids of a capped source
    let mut reanchor = false;
    if let Some(hid) = b.str("held") {
        match ctx.api.tables.get(&owner, hid, Some(&digest)) {
            Some(ids) => {
                count = count_json("exact", Some(ids.len() as u64), cap);
                snapshot = Some((ids, Some(hid.to_string())));
            }
            None if anchor.is_some() => reanchor = true,
            None => return Err(held_gone()),
        }
    }
    let keyset_follow = cursor.is_some() && snapshot.is_none() && !reanchor;
    if snapshot.is_none() && !keyset_follow {
        let tree = list_tree(&ff, conds.clone(), Some(sort_json(&src.sort, false)), Some(cap as usize + 1));
        match run_tree(&a, ctx, &tree, &params) {
            Ok(rs) => {
                let mut ids = ids_of(&rs);
                if ids.len() as u64 <= cap {
                    count = count_json("exact", Some(ids.len() as u64), cap);
                    if hold {
                        match ctx.api.tables.put(&owner, &digest, ids.clone()) {
                            Some(held_id) => snapshot = Some((Arc::new(ids), Some(held_id))),
                            // the server's held cells have no room for it: it is not held, it pages by keyset like a table over the cap
                            // (the count is exact all the same, and the person gets every row)
                            None => first = Some(ids),
                        }
                    } else {
                        snapshot = Some((Arc::new(ids), None));
                    }
                } else {
                    ids.truncate(cap as usize + 1);
                    count = count_json("capped", None, cap);
                    first = Some(ids);
                }
            }
            Err(e) if e.code == "query.limit" => count = count_json("unknown", None, cap),
            Err(e) => return Err(e),
        }
    }

    let id_key = |at: &At| at.id.clone();
    let mut offset_out: Json = Json::Null;
    let mut reanchored = Json::Null;
    let rows: Vec<Row>;
    let changed: bool;
    let has_before: bool;
    let has_after: bool;
    let mode: &str;

    if let Some((ids, _)) = &snapshot {
        // snapshot mode: offset access over the held ids
        let total = ids.len();
        let mut start = offset_req.unwrap_or(0).min(total);
        let mut end;
        if reanchor {
            let at = anchor.as_ref().and_then(|x| ids.iter().position(|i| i == x));
            if let Some(p) = at {
                start = p;
                reanchored = jx::obj(vec![("id", jx::s(&crate::apps::s(&ids[p]))), ("offset", jx::n(p as u64))]);
            }
            end = (start + limit).min(total);
        } else if let Some(at) = &cursor {
            let p = ids.iter().position(|i| *i == id_key(at)).ok_or_else(|| cursor_invalid("its row is not in this held result"))?;
            if prev {
                end = p;
                start = p.saturating_sub(limit);
            } else {
                start = p + 1;
                end = (start + limit).min(total);
            }
        } else if let Some(v) = &seek {
            let mut p = Preds { params: &mut params, n: 0 };
            let mut before_conds = conds.clone();
            before_conds.push(p.before_value(&src.sort[0], v));
            start = (count_rows(&a, ctx, &ff, &before_conds, &params)? as usize).min(total);
            end = (start + limit).min(total);
        } else {
            end = (start + limit).min(total);
        }
        if end < start {
            end = start;
        }
        let (r, c) = rows_of(ctx, &a, &ff, &info, &ids[start..end])?;
        rows = r;
        changed = c;
        has_before = start > 0;
        has_after = end < total;
        offset_out = jx::n(start as u64);
        mode = "snapshot";
    } else {
        // keyset mode: above the cap, or the engine would not count
        if offset_req.is_some_and(|o| o > 0) {
            return Err(ApiError::new(422, "table.offset_unavailable", format!("This list has more than {} records, or could not be counted, or is too big for the server to hold for you just now, so it goes by cursor and seek and not by offset. Go on by the next page or jump to a value.", cap)));
        }
        let mut page_ids: Vec<Vec<u8>>;
        let more;
        let mut before = false;
        let narrowed = cursor.is_some() || seek.is_some();
        match (&first, narrowed) {
            // the first cap+1 ids of the count serve the first page when the page fits inside them
            (Some(ids), false) if !reanchor && limit as u64 <= cap => {
                more = ids.len() > limit;
                page_ids = ids.iter().take(limit).cloned().collect();
            }
            _ => {
                let mut p = Preds { params: &mut params, n: 0 };
                let mut c = conds.clone();
                if reanchor {
                    // the held result is gone and the list is too big to hold: land on the anchor's row
                    let stored = a.dbh.db.store().get(info.ks, anchor.as_ref().expect("reanchor has an anchor"))?;
                    if let Some(stored) = stored {
                        let at = At { vals: sort_values(&a, &ff, &info, anchor.as_ref().expect("anchor"), &stored, &src.sort), id: anchor.clone().expect("anchor") };
                        // from the anchor on, the anchor included: the rows after it, or it
                        let after = p.after_row(&src.sort, &at, false);
                        let name = p.val(&String::from_utf8_lossy(&at.id));
                        c.push(jx::obj(vec![("or", Json::Arr(vec![after, test_cond(jx::obj(vec![("id", jx::b(true))]), "=", &name)]))]));
                        reanchored = jx::obj(vec![("id", jx::s(&crate::apps::s(&at.id))), ("offset", Json::Null)]);
                    }
                } else if let Some(at) = &cursor {
                    c.push(p.after_row(&src.sort, at, prev));
                    before = !prev;
                } else if let Some(v) = &seek {
                    c.push(p.from_value(&src.sort[0], v));
                    before = true;
                }
                let tree = list_tree(&ff, c, Some(sort_json(&src.sort, prev)), Some(limit + 1));
                let rs = run_tree(&a, ctx, &tree, &params)?;
                let mut ids = ids_of(&rs);
                more = ids.len() > limit;
                ids.truncate(limit);
                page_ids = ids;
                if prev {
                    page_ids.reverse();
                }
            }
        }
        let (r, c) = rows_of(ctx, &a, &ff, &info, &page_ids)?;
        rows = r;
        changed = c;
        has_before = if prev { more } else { before || reanchored != Json::Null };
        has_after = if prev { true } else { more };
        mode = "keyset";
    }

    // ---- the cursors of the page's edges
    let cursor_at = |row: &Row| make_cursor(&key, &user, &digest, &At { vals: sort_values(&a, &ff, &info, &row.id, &row.stored, &src.sort), id: row.id.clone() });
    let next = if has_after { rows.last().map(&cursor_at) } else { None };
    let prev_c = if has_before { rows.first().map(&cursor_at) } else { None };

    // ---- totals and break rows
    let totals_req = totals_of(&a, &ff, &b)?;
    let min = ctx.api.sys.table_min_count();
    let privileged = develops(&a);
    let totals = if totals_req.is_empty() { Json::Null } else { totals_json(&a, ctx, &ff, &conds, &params, &totals_req, min, privileged)? };
    let breaks = match b.str("break") {
        None => Json::Null,
        Some(k) => {
            let f = table_field(&a, &ff, k, "the break")?;
            if src.sort.first().map(|s| s.f.key.as_str()) != Some(f.key.as_str()) {
                return Err(ApiError::new(422, "table.break_needs_sort", "Break rows need the same field as the first sort key. Sort by the field you break on."));
            }
            breaks_json(&a, ctx, &ff, &conds, &params, src.sort[0], &totals_req, min, privileged)?
        }
    };

    audit_app(ctx, &a, &info, format!("table {}", rows.len()).as_bytes(), Action::Read, &ff.name, &format!("table page of {} records ({})", rows.len(), mode))?;
    let held_json = match &snapshot {
        Some((_, Some(h))) => jx::obj(vec![("id", jx::s(h)), ("expires_at", jx::s(&http::timefmt::iso8601(http::timefmt::now_ms() + HELD_TTL.as_millis() as u64)))]),
        _ => Json::Null,
    };
    let mut items: Vec<(&str, Json)> = vec![
        ("items", Json::Arr(rows.into_iter().map(|r| r.json).collect())),
        ("mode", jx::s(mode)),
        ("offset", offset_out),
        ("next", next.map_or(Json::Null, |c| jx::s(&c))),
        ("prev", prev_c.map_or(Json::Null, |c| jx::s(&c))),
        ("held", held_json),
        ("reanchored", reanchored),
        ("changed", jx::b(changed)),
        ("totals", totals),
        ("breaks", breaks),
    ];
    if !keyset_follow {
        items.push(("count", count));
    }
    Ok(Response::new(200).json(jx::obj(items).to_text()))
}

// ---- totals and breaks ------------------------------------------------------------------------------------------

struct Total<'a> {
    func: &'static str,
    f: Option<&'a FFld>,
}

fn totals_of<'a>(a: &AppCtx, ff: &'a FF, b: &Json) -> ApiResult<Vec<Total<'a>>> {
    let list = match b.get("totals") {
        None | Some(Json::Null) => return Ok(vec![]),
        Some(Json::Arr(l)) => l,
        Some(_) => return Err(ApiError::bad("The totals member is not a list. Send a list of objects with a field and fn.")),
    };
    if list.len() > limits::TABLE_TOTALS {
        return Err(ApiError::bad(format!("A list has at most {} totals. Send fewer.", limits::TABLE_TOTALS)));
    }
    let mut out = Vec::new();
    for t in list {
        let func = match t.str("fn") {
            Some("count") => "count",
            Some("sum") => "sum",
            Some("mean") => "average",
            Some("min") => "min",
            Some("max") => "max",
            _ => return Err(ApiError::bad("A total's fn must be count, sum, mean, min or max. Send one of them.")),
        };
        if func == "count" {
            out.push(Total { func, f: None });
            continue;
        }
        let f = table_field(a, ff, t.str("field").ok_or_else(|| ApiError::bad("A total names no field. Give it the field to total."))?, "the total")?;
        if f.shape != "single" {
            return Err(ApiError::new(422, "table.not_sortable", format!("The field {} has several values per record, so it has no total. Use another column.", f.name)).with("field", jx::s(&f.key)));
        }
        if matches!(func, "sum" | "average") && !is_number(&f.ty) {
            return Err(op_not_allowed(format!("The field {} is of type {}, and sum and mean apply to numbers. Use another function.", f.name, f.ty), &f.key));
        }
        out.push(Total { func, f: Some(f) });
    }
    Ok(out)
}

fn fn_name(func: &str) -> &str {
    if func == "average" {
        "mean"
    } else {
        func
    }
}

/// One aggregate over the source, whole (`per`: None, one value) or per value of a field (key, value).
fn aggregate(a: &AppCtx, ctx: &Ctx, ff: &FF, conds: &[Json], params: &Params, func: &str, f: Option<&FFld>, per: Option<&FFld>) -> ApiResult<Vec<(Option<String>, Option<String>)>> {
    let col = f.map_or_else(|| jx::obj(vec![("id", jx::b(true))]), path_expr);
    let mut t = base_tree(ff, None, and_of(conds.to_vec()));
    if let Json::Obj(m) = &mut t {
        m.retain(|(k, _)| k != "verb" && k != "columns");
        m.push(("verb".into(), jx::s(func)));
        m.push(("columns".into(), Json::Arr(vec![jx::obj(vec![("expr", col)])])));
        if let Some(p) = per {
            m.push(("per".into(), Json::Arr(vec![jx::obj(vec![("expr", path_expr(p)), ("explode", jx::b(false))])])));
        }
    }
    let rs = run_tree(a, ctx, &t, params)?;
    let rows = rows_json(&rs);
    Ok(rows
        .iter()
        .map(|r| match (per, r.len()) {
            (Some(_), n) if n >= 2 => (cell_text(&r[0]), cell_text(&r[n - 1])),
            _ => (None, r.last().and_then(cell_text)),
        })
        .collect())
}

fn totals_json(a: &AppCtx, ctx: &Ctx, ff: &FF, conds: &[Json], params: &Params, req: &[Total], min: u64, privileged: bool) -> ApiResult<Json> {
    let n = count_rows(a, ctx, ff, conds, params)?;
    let withheld = !privileged && n < min;
    let mut values = Vec::new();
    for t in req {
        let field = t.f.map_or(Json::Null, |f| jx::s(&f.key));
        let value = if withheld {
            Json::Null
        } else if t.func == "count" {
            jx::n(n)
        } else {
            aggregate(a, ctx, ff, conds, params, t.func, t.f, None)?.into_iter().next().and_then(|(_, v)| v).map_or(Json::Null, |v| jx::s(&v))
        };
        values.push(jx::obj(vec![("field", field), ("fn", jx::s(fn_name(t.func))), ("value", value), ("withheld", jx::b(withheld))]));
    }
    Ok(jx::obj(vec![("count", if withheld { Json::Null } else { jx::n(n) }), ("withheld", jx::b(withheld)), ("min_count", jx::n(min)), ("values", Json::Arr(values))]))
}

#[allow(clippy::too_many_arguments)]
fn breaks_json(a: &AppCtx, ctx: &Ctx, ff: &FF, conds: &[Json], params: &Params, key: Key, req: &[Total], min: u64, privileged: bool) -> ApiResult<Json> {
    let mut groups = aggregate(a, ctx, ff, conds, params, "count", None, Some(key.f))?;
    if groups.len() > MAX_GROUPS {
        return Err(ApiError::new(422, "table.too_many_breaks", format!("There are more than {} groups. Filter to narrow, or break on another field.", MAX_GROUPS)));
    }
    if key.desc {
        groups.reverse();
    }
    let mut per_total: Vec<BTreeMap<Option<String>, Option<String>>> = Vec::new();
    for t in req {
        per_total.push(if t.func == "count" { BTreeMap::new() } else { aggregate(a, ctx, ff, conds, params, t.func, t.f, Some(key.f))?.into_iter().collect() });
    }
    let mut out = Vec::new();
    let mut ordinal: Option<u64> = Some(0);
    for (k, c) in &groups {
        let count = c.as_deref().and_then(|c| c.parse::<u64>().ok()).unwrap_or(0);
        let hidden = !privileged && count < min;
        let totals: Vec<Json> = req
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let value = if hidden {
                    Json::Null
                } else if t.func == "count" {
                    jx::n(count)
                } else {
                    per_total[i].get(k).cloned().flatten().map_or(Json::Null, |v| jx::s(&v))
                };
                jx::obj(vec![("field", t.f.map_or(Json::Null, |f| jx::s(&f.key))), ("fn", jx::s(fn_name(t.func))), ("value", value)])
            })
            .collect();
        out.push(jx::obj(vec![
            ("key", k.as_deref().map_or(Json::Null, jx::s)),
            ("empty", jx::b(k.is_none())),
            ("count", if hidden { Json::Null } else { jx::n(count) }),
            ("ordinal", ordinal.map_or(Json::Null, jx::n)),
            ("withheld", jx::b(hidden)),
            ("totals", Json::Arr(totals)),
        ]));
        // a withheld group's size would show in the next ordinal: from here on there are none
        ordinal = if hidden { None } else { ordinal.map(|o| o + count) };
    }
    Ok(Json::Arr(out))
}

// ---- POST table/distinct -----------------------------------------------------------------------------------------------

pub fn distinct(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let b = ctx.json_body()?;
    let f = table_field(&a, &ff, b.str("field").ok_or_else(|| ApiError::bad("The distinct request names no field. Give it the column."))?, "the column")?;
    if f.shape != "single" {
        return Err(ApiError::new(422, "table.not_sortable", format!("The field {} has several values per record, so it has no list of its values. Use another column.", f.name)).with("field", jx::s(&f.key)));
    }
    if b.get("limit").is_some() {
        return Err(ApiError::bad("The limit member is not used any more. Send page_size."));
    }
    let limit = match b.get("page_size") {
        None | Some(Json::Null) => 100usize,
        Some(Json::Num(n)) => n.parse::<usize>().ok().filter(|n| (1..=limits::DISTINCT_PAGE_MAX).contains(n)).ok_or_else(|| ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", limits::DISTINCT_PAGE_MAX)))?,
        Some(_) => return Err(ApiError::bad("The page_size must be a number. Send a whole number from 1 to 1000.")),
    };
    let src = parse_source(&a, &ff, &b)?;
    let mut params = session_params(&a);
    let conds = src.conds(&a, &ff, &mut params)?;
    let (values, capped, too_many) = match aggregate(&a, ctx, &ff, &conds, &params, "count", None, Some(f)) {
        Ok(groups) => {
            let capped = groups.len() > limit;
            let vals: Vec<Json> = groups.into_iter().take(limit).map(|(k, c)| jx::obj(vec![("value", k.as_deref().map_or(Json::Null, jx::s)), ("count", c.as_deref().and_then(|c| c.parse::<u64>().ok()).map_or(Json::Null, jx::n))])).collect();
            (vals, capped, false)
        }
        Err(e) if e.code == "query.limit" => (vec![], true, true),
        Err(e) => return Err(e),
    };
    audit_app(ctx, &a, &info, format!("distinct {}", f.key).as_bytes(), Action::Read, &ff.name, &format!("distinct values of {}", f.key))?;
    Ok(Response::new(200).json(jx::obj(vec![("field", jx::s(&f.key)), ("items", Json::Arr(values)), ("next", Json::Null), ("capped", jx::b(capped)), ("too_many", jx::b(too_many)), ("page_size", jx::n(limit as u64))]).to_text()))
}

// ---- held results ------------------------------------------------------------------------------------------------------------

pub fn held_page(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let owner = owner_of(ctx, &a)?;
    let ids = ctx.api.tables.get(&owner, ctx.param("held"), None).ok_or_else(held_gone)?;
    for old in ["offset", "limit"] {
        if ctx.req.query_param(old).is_some() {
            return Err(ApiError::bad(format!("The {} member is not used any more. Page with page_size and cursor.", old)));
        }
    }
    // the page: the held result's own offset cursor (`o:N`) and the page size (1 to the table's largest page, 50 when left out)
    let page = paging::page_req(ctx)?;
    let size = if ctx.req.query_param("page_size").is_some() {
        if page.size > MAX_LIMIT {
            return Err(ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", MAX_LIMIT)));
        }
        page.size
    } else {
        limits::TABLE_PAGE_DEFAULT
    };
    let offset = page.offset()?.min(ids.len());
    let end = (offset + size).min(ids.len());
    let (rows, changed) = rows_of(ctx, &a, &ff, &info, &ids[offset..end])?;
    audit_app(ctx, &a, &info, format!("held {}", rows.len()).as_bytes(), Action::Read, &ff.name, &format!("held result page of {} records", rows.len()))?;
    let next = if end < ids.len() { Some(format!("o:{}", end)) } else { None };
    Ok(paging::respond_with(
        ctx,
        rows.into_iter().map(|r| r.json).collect(),
        next,
        vec![("offset", jx::n(offset as u64)), ("count", count_json("exact", Some(ids.len() as u64), ids.len() as u64)), ("changed", jx::b(changed))],
    ))
}

pub fn held_release(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let _ = open_form(&a, ctx.param("form"))?;
    let owner = owner_of(ctx, &a)?;
    ctx.api.tables.release(&owner, ctx.param("held"));
    Ok(Response::new(204))
}

// ---- layout and saved views --------------------------------------------------------------------------------------------------------

fn pref_key(kind: &str, app: &str, form: &str, scope: &str, who: &str, name: &str) -> Vec<u8> {
    format!("tbl\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}", kind, app, form, scope, who, name).into_bytes()
}

fn commit_pref(a: &AppCtx, ctx: &Ctx, key: &[u8], value: Option<&str>, entry: Option<(&str, &str)>) -> ApiResult<()> {
    let mut batch = store::Batch::new();
    match value {
        Some(v) => batch.put(store::ks::APP_VIEWS, key, v.as_bytes()),
        None => batch.delete(store::ks::APP_VIEWS, key),
    };
    let entries: Vec<Entry> = entry
        .map(|(what, after)| {
            vec![Entry {
                time_ms: audit::now_ms(),
                session: 0,
                actor: a.p.actor(),
                client: ctx.client.clone(),
                database: a.dbh.name.clone(),
                file: store::ks::AUDIT_PROJECT,
                record_id: what.as_bytes().to_vec(),
                fields: Vec::new(),
                action: Action::Write,
                outcome: Outcome::Success,
                before: None,
                after: Some(after.as_bytes().to_vec()),
            }]
        })
        .unwrap_or_default();
    a.dbh.db.commit(batch, &entries).map_err(|e| ApiError::internal(format!("The preference could not be written: {}", e)))
}

fn layout_of(a: &AppCtx, ff: &FF, b: &Json) -> ApiResult<Json> {
    let bad = |m: String| ApiError::new(422, "table.layout_invalid", m);
    let mut items: Vec<(&str, Json)> = Vec::new();
    let known = |k: &str| ff.field(k).is_some_and(|f| !f.hidden && (f.path.is_empty() || may(a.door(), &a.p, auth::Right::Read, &a.dbh.name, &f.path[0].0)));
    if let Some(cols) = b.get("columns") {
        let Json::Arr(list) = cols else { return Err(bad("The columns member must be a list of field keys. Send one.".into())) };
        let mut seen = Vec::new();
        for c in list {
            let Json::Str(k) = c else { return Err(bad("The columns member must be a list of field keys. Send one.".into())) };
            if !known(k) {
                return Err(bad(format!("The column {:?} is not a visible field of this form. Use a field the form shows.", k)));
            }
            if seen.contains(k) {
                return Err(bad(format!("The column {:?} is named twice. Name each column once.", k)));
            }
            seen.push(k.clone());
        }
        items.push(("columns", Json::Arr(seen.iter().map(|k| jx::s(k)).collect())));
    }
    if let Some(w) = b.get("widths") {
        let Json::Obj(m) = w else { return Err(bad("The widths member must be an object of field key to pixels. Send one.".into())) };
        let mut out = Vec::new();
        for (k, v) in m {
            let px = match v {
                Json::Num(n) => n.parse::<u64>().ok().filter(|n| (48..=1200).contains(n)),
                _ => None,
            };
            if !known(k) || px.is_none() {
                return Err(bad(format!("The width of {:?} must be a whole number of pixels from 48 to 1200, for a visible field. Correct it.", k)));
            }
            out.push((k.clone(), jx::n(px.expect("checked"))));
        }
        items.push(("widths", Json::Obj(out)));
    }
    if let Some(fz) = b.get("frozen") {
        let n = match fz {
            Json::Num(n) => n.parse::<u64>().ok().filter(|n| *n <= 5),
            _ => None,
        };
        items.push(("frozen", jx::n(n.ok_or_else(|| bad("The frozen member is the number of leading columns kept in view, 0 to 5. Send one in that range.".into()))?)));
    }
    Ok(jx::obj(items))
}

pub fn get_layout(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    let stored = a.dbh.db.store().get(store::ks::APP_VIEWS, &pref_key("layout", &a.app, &ff.name, "person", a.p.user(), ""))?;
    let layout = stored.and_then(|v| json::parse(&String::from_utf8_lossy(&v)).ok()).unwrap_or(Json::Null);
    Ok(Response::new(200).json(jx::obj(vec![("layout", layout)]).to_text()))
}

pub fn put_layout(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    let b = ctx.json_body()?;
    let layout = layout_of(&a, &ff, &b)?;
    let text = layout.to_text();
    if text.len() > MAX_STORED {
        return Err(ApiError::new(422, "table.layout_invalid", "The layout is too large. Keep fewer columns."));
    }
    commit_pref(&a, ctx, &pref_key("layout", &a.app, &ff.name, "person", a.p.user(), ""), Some(&text), None)?;
    Ok(Response::new(200).json(jx::obj(vec![("layout", layout)]).to_text()))
}

pub fn delete_layout(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    commit_pref(&a, ctx, &pref_key("layout", &a.app, &ff.name, "person", a.p.user(), ""), None, None)?;
    Ok(Response::new(204))
}

fn view_name(name: &str) -> ApiResult<&str> {
    if name.is_empty() || name.len() > 40 || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_') {
        return Err(ApiError::bad("A view's name has 1 to 40 characters of a-z, 0-9, - and _. Use such a name."));
    }
    Ok(name)
}

fn views_under(a: &AppCtx, ff: &FF, scope: &str, who: &str) -> ApiResult<Vec<Json>> {
    let prefix = pref_key("view", &a.app, &ff.name, scope, who, "");
    let end = store::prefix_end(&prefix);
    let rows = a.dbh.db.store().range(store::ks::APP_VIEWS, Some(&prefix), end.as_deref(), store::Direction::Forward, Some(MAX_SAVED + 1))?;
    let mut out = Vec::new();
    for (k, v) in rows {
        let name = String::from_utf8_lossy(&k[prefix.len()..]).into_owned();
        if let Ok(Json::Obj(mut m)) = json::parse(&String::from_utf8_lossy(&v)) {
            m.insert(0, ("name".into(), Json::Str(name)));
            m.insert(1, ("scope".into(), jx::s(if scope == "app" { "app" } else { "person" })));
            out.push(Json::Obj(m));
        }
    }
    Ok(out)
}

pub fn list_views(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    let mut views = views_under(&a, &ff, "app", "")?;
    views.extend(views_under(&a, &ff, "person", a.p.user())?);
    let req = paging::page_req(ctx)?;
    let (items, next) = paging::slice(&req, views)?;
    Ok(paging::respond_with(ctx, items, next, vec![("can_save_for_app", jx::b(develops(&a)))]))
}

pub fn put_view(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    let name = view_name(ctx.param("view"))?.to_string();
    let b = ctx.json_body()?;
    let title = match b.str("title") {
        Some(t) if !t.trim().is_empty() && t.len() <= 80 && !t.bytes().any(|c| c < 0x20) => t.trim().to_string(),
        _ => return Err(ApiError::bad("A view has a title of 1 to 80 characters. Give it one.")),
    };
    let app_scope = match b.str("scope") {
        None | Some("person") => false,
        Some("app") => true,
        Some(_) => return Err(ApiError::bad("The scope must be person or app. Send one of them.")),
    };
    if app_scope {
        ask(a.door(), &a.p, Privilege::DbDevelop, &Object::db(&a.dbh.name)).map_err(|d| ApiError::from(d.says("Only a developer saves a view for everyone who uses the app. Save it as your own view instead.")))?;
    }
    // the same checks as a query: a hidden, masked or encrypted field cannot be saved into a view either
    let src = parse_source(&a, &ff, &b)?;
    let mut items: Vec<(&str, Json)> = vec![("title", jx::s(&title)), ("sort", Json::Arr(src.sort.iter().map(|k| {
        let mut v = vec![("field", jx::s(&k.f.key)), ("desc", jx::b(k.desc))];
        if k.natural {
            v.push(("natural", jx::b(true)));
        }
        jx::obj(v)
    }).collect())), ("filters", b.get("filters").cloned().filter(|f| matches!(f, Json::Arr(_))).unwrap_or(Json::Arr(vec![]))), ("q", jx::s(&src.q))];
    let columns = layout_of(&a, &ff, &jx::obj(vec![("columns", b.get("columns").cloned().unwrap_or(Json::Arr(vec![])))]))?;
    items.push(("columns", columns.get("columns").cloned().unwrap_or(Json::Arr(vec![]))));
    let stored = jx::obj(items);
    let text = stored.to_text();
    if text.len() > MAX_STORED {
        return Err(ApiError::new(422, "table.view_invalid", "The view is too large. Save fewer filters or columns."));
    }
    let (scope, who) = if app_scope { ("app", "") } else { ("person", a.p.user()) };
    let key = pref_key("view", &a.app, &ff.name, scope, who, &name);
    if a.dbh.db.store().get(store::ks::APP_VIEWS, &key)?.is_none() && views_under(&a, &ff, scope, who)?.len() >= MAX_SAVED {
        return Err(ApiError::new(422, "table.view_invalid", format!("A person keeps at most {} saved views. Remove one first.", MAX_SAVED)));
    }
    let entry = if app_scope { Some((format!("table view {} {} {}", a.app, ff.name, name), text.clone())) } else { None };
    commit_pref(&a, ctx, &key, Some(&text), entry.as_ref().map(|(x, y)| (x.as_str(), y.as_str())))?;
    let mut out = stored;
    if let Json::Obj(m) = &mut out {
        m.insert(0, ("name".into(), Json::Str(name)));
        m.insert(1, ("scope".into(), jx::s(scope)));
    }
    Ok(Response::new(200).json(out.to_text()))
}

pub fn delete_view(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _) = open_form(&a, ctx.param("form"))?;
    let name = view_name(ctx.param("view"))?.to_string();
    let app_scope = ctx.req.query_param("scope").as_deref() == Some("app");
    if app_scope {
        ask(a.door(), &a.p, Privilege::DbDevelop, &Object::db(&a.dbh.name)).map_err(|d| ApiError::from(d.says("Only a developer removes a view saved for everyone who uses the app.")))?;
    }
    let (scope, who) = if app_scope { ("app", "") } else { ("person", a.p.user()) };
    let key = pref_key("view", &a.app, &ff.name, scope, who, &name);
    if a.dbh.db.store().get(store::ks::APP_VIEWS, &key)?.is_none() {
        return Err(ApiError::new(404, "table.view_not_found", "There is no such saved view. List the views first."));
    }
    let entry = if app_scope { Some(format!("table view {} {} {}", a.app, ff.name, name)) } else { None };
    commit_pref(&a, ctx, &key, None, entry.as_ref().map(|x| (x.as_str(), "removed")))?;
    Ok(Response::new(204))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_refuses_odd_text() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn a_held_result_is_the_owners_and_the_oldest_goes_over_the_quota() {
        let h = Held::default();
        let first = h.put("me", "d", vec![b"a".to_vec()]).unwrap();
        assert!(h.get("me", &first, Some("d")).is_some());
        assert!(h.get("you", &first, Some("d")).is_none(), "another owner");
        assert!(h.get("me", &first, Some("other")).is_none(), "another source");
        for _ in 0..HELD_PER_SESSION {
            h.put("me", "d", vec![]).unwrap();
        }
        assert!(h.get("me", &first, None).is_none(), "the oldest was let go for the sixth");
        h.release("me", "nothing");
    }

    #[test]
    fn held_tables_draw_cells_from_the_one_budget_and_never_drop_another_persons() {
        // rows 124, 126, 127: one cell for each id; a table that does not fit is not held (no one else's is dropped for it)
        let budget = query::HeldBudget::new(10);
        let h = Held::with_budget(budget.clone());
        let ids = |n: usize| (0..n).map(|i| format!("r{}", i).into_bytes()).collect::<Vec<_>>();
        let ann = h.put("ann", "d", ids(6)).expect("fits");
        assert_eq!(budget.usage().cells, 6);
        assert!(h.put("bob", "d", ids(5)).is_none(), "6 + 5 passes 10: not held");
        assert!(h.get("ann", &ann, None).is_some(), "ann's table is still there: nothing of hers was dropped for bob's");
        let u = budget.usage();
        assert_eq!((u.cells, u.tables, u.table_fallbacks), (6, 1, 1));
        let bob = h.put("bob", "d", ids(4)).expect("4 fits beside 6");
        assert_eq!(budget.usage().cells, 10);
        // letting one go gives its cells back
        h.release("ann", &ann);
        assert_eq!((budget.usage().cells, budget.usage().tables), (4, 1));
        // the session's own quota drops its own oldest, and gives its cells back
        for _ in 0..HELD_PER_SESSION {
            h.put("cy", "d", ids(0)).unwrap();
        }
        assert_eq!(budget.usage().tables, 1 + HELD_PER_SESSION as u64);
        assert!(h.get("bob", &bob, None).is_some());
        drop(h);
        assert_eq!((budget.usage().cells, budget.usage().tables), (0, 0), "a dropped table store gives everything back");
    }
}
