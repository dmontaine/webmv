// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog and the queries over HTTP (query design section 8): `POST /dbs/{db}/query` (a
//! sentence or the JSON tree, with parameters), `POST /dbs/{db}/query/explain`, held results
//! paged by `GET /dbs/{db}/results/{id}`, `GET /dbs/{db}/catalog` (JSON Schema per file
//! with the relationships and their reverse names), and the catalog's change and check
//! endpoints. Permissions and masking are applied at name resolution, by the `Host` below.
//! A number column's cells are text at the column's scale (`"1234.50"`), never a JSON number.

use crate::dbs::{DbHandle, FileInfo};
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::Ctx;
use auth::jx::{self, Get};
use auth::{Principal, Right};
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use query::{Input, Params, QueryError, RunCtx};
use text::json::Json;

/// The caller's rights and keys, as the query layer asks for them.
pub(crate) struct ApiHost<'a> {
    pub(crate) dbh: &'a DbHandle,
    pub(crate) p: &'a Principal,
    pub(crate) client: String,
    /// The door the request came through (an app's own acts: the app door).
    pub(crate) door: auth::authz::Door,
}

impl query::Host for ApiHost<'_> {
    fn may_read(&self, file: &str) -> bool {
        crate::facts::may(self.door, self.p, Right::Read, &self.dbh.name, file)
    }
    fn may_decrypt(&self, file: &str, pos: u32) -> bool {
        self.dbh.may_decrypt(self.p, file, pos)
    }
    fn present(&self, file: &str, ks: u32, id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8> {
        let mut info = FileInfo::new(file, ks, false, encrypted.to_vec());
        if let Ok(Some(f)) = self.dbh.file(file) {
            info.id = f.id;
            info.key_fids = f.key_fids;
        }
        self.dbh.present(self.p, &info, id, stored).0
    }
    fn audit_read(&self, file: &str, id: &[u8], fields: &[u32]) -> bool {
        let ks = self.dbh.file(file).ok().flatten().map_or(0, |f| f.ks);
        let e = Entry {
            time_ms: audit::now_ms(),
            session: 0,
            actor: self.p.actor(),
            client: self.client.clone(),
            database: self.dbh.name.clone(),
            file: ks,
            record_id: id.to_vec(),
            fields: fields.to_vec(),
            action: Action::Read,
            outcome: Outcome::Success,
            before: None,
            after: None,
        };
        self.dbh.audit_append(&[e]).is_ok()
    }
}

/// A query error as the API shows it: its own code, position and suggestions.
pub fn query_error(e: QueryError) -> ApiError {
    // the server is busy: the held results are full, or a large query found no heavy slot - a passing state, answered `503 server.busy`
    // with a Retry-After (self-configuration 2b names rows 125, 134)
    if e.code == "server.busy" {
        return crate::system::busy_with(&sentence_of(&e.message));
    }
    let status = match e.code {
        "query.permission" => 403,
        "query.limit" | "query.natural_not_text" => 422,
        "query.snapshot_expired" => 409,
        "query.store" | "query.audit" => 500,
        "query.list_missing" => 404,
        _ => 400,
    };
    let mut out = if e.code == "query.permission" { ApiError::denied("grant", sentence_of(&e.message)) } else { ApiError::new(status, e.code, sentence_of(&e.message)) };
    if let Some((at, len)) = e.pos {
        out = out.with("position", jx::obj(vec![("offset", jx::n(at as u64)), ("length", jx::n(len as u64))]));
    }
    out.with("suggestions", jx::arr_s(e.suggestions.iter().map(|s| s.as_str())))
}

/// A message as a problem's sentence: capital first letter, full stop last.
fn sentence_of(m: &str) -> String {
    // A message that starts with a bare name ("pos is 1 to 9999") is not capitalised: "The" goes before it.
    let mut words = m.split(' ');
    let (w1, w2) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let bare = !w1.is_empty() && w1.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && matches!(w2, "is" | "are" | "must" | "has" | "needs");
    let mut s = if bare && !matches!(w1, "it" | "this" | "that" | "there" | "nothing" | "no") {
        format!("The {}", m)
    } else {
        let mut c = m.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => return String::new(),
        }
    };
    if !s.ends_with(['.', '?', '!']) {
        s.push('.');
    }
    s
}

/// `:me` (the person; for a token, the person it was made for) and `:today` (the database's day) are the system's: a caller's own
/// values of those names are not used.
fn session_params(params: &mut Params, user: &str, st: &catalog::State) {
    params.insert("me".into(), Json::Str(user.to_string()));
    params.insert("today".into(), Json::Str(crate::apps::today(st)));
}

fn params_of(b: &Json) -> ApiResult<Params> {
    let mut out = Params::new();
    match b.get("params") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(items)) => {
            for (k, v) in items {
                match v {
                    Json::Str(_) | Json::Num(_) | Json::Bool(_) | Json::Null => {}
                    Json::Arr(a) if a.iter().all(|x| matches!(x, Json::Str(_) | Json::Num(_) | Json::Bool(_))) => {}
                    _ => return Err(ApiError::bad(format!("The parameter {} must be a text, a number, a boolean or a list of them. Send one of those.", k))),
                }
                out.insert(k.clone(), v.clone());
            }
        }
        Some(_) => return Err(ApiError::bad("The params must be an object. Send the parameters as an object of names and values.")),
    }
    Ok(out)
}

fn input_of(b: &Json) -> ApiResult<(Option<&str>, Option<&Json>)> {
    let sentence = match b.get("sentence") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s.as_str()),
        Some(_) => return Err(ApiError::bad("The sentence must be a string. Send it as text.")),
    };
    let tree = match b.get("tree") {
        None | Some(Json::Null) => None,
        Some(t @ Json::Obj(_)) => Some(t),
        Some(_) => return Err(ApiError::bad("The tree must be an object. Send the query tree as an object.")),
    };
    match (sentence, tree) {
        (Some(_), Some(_)) => Err(ApiError::bad("The request has both a sentence and a tree. Send only one of them.")),
        (None, None) => Err(ApiError::bad("The request has neither a sentence nor a tree. Send one of them.")),
        other => Ok(other),
    }
}

fn limit_of(b: &Json, key: &str, default: usize, max: usize) -> ApiResult<usize> {
    match b.get(key) {
        None | Some(Json::Null) => Ok(default),
        Some(Json::Num(n)) => n.parse::<usize>().ok().filter(|v| (1..=max).contains(v)).ok_or_else(|| ApiError::bad(format!("{} must be 1 to {}", key, max))),
        Some(_) => Err(ApiError::bad(format!("{} must be a number", key))),
    }
}

/// `catalog.admin_op`: refused when the operation needs admin mode and the caller is not in it; `needs` is asked only then.
fn ask_admin_op(ctx: &Ctx, dbh: &DbHandle, p: &Principal, needs: &dyn Fn() -> Result<bool, String>) -> Result<(), auth::authz::Denied> {
    let facts = crate::facts::AdminOpFacts(needs);
    auth::authz::decide(&auth::authz::Subject::of_principal(ctx.door(), p), auth::authz::Privilege::CatalogAdminOp, &auth::authz::Object::db(&dbh.name), &facts)
}

/// `agent.write`: a request made through the agent door never writes (`says` is the site's own sentence).
fn agent_never_writes(ctx: &Ctx, p: &Principal, says: &str) -> ApiResult<()> {
    crate::facts::ask(ctx.door(), p, auth::authz::Privilege::AgentWrite, &auth::authz::Object::db("")).map_err(|d| ApiError::from(d.says(says)))
}

/// Whose a held result is: a token's own (a result is bound to the credential that ran the query,
/// never to a session, and a person's other credentials do not see it), or the signed-in person's.
fn result_owner(p: &Principal) -> String {
    match p.token_id() {
        Some(t) => format!("token {}", t),
        None => p.user().to_string(),
    }
}

/// The URL of a held result's next page (the `Link` header's target).
fn result_url(db: &str, id: &str, cursor: &str, page_size: usize, raw: bool) -> String {
    format!("/api/v1/dbs/{}/results/{}?cursor={}&page_size={}{}", db, id, cursor, page_size, if raw { "&view=raw" } else { "" })
}

/// `page_size` of a query's body: 1 to 1,000, 100 when left out.
fn page_size_of(b: &Json) -> ApiResult<usize> {
    match b.get("page_size") {
        None | Some(Json::Null) => Ok(paging::DEFAULT_PAGE_SIZE),
        Some(Json::Num(n)) => n
            .parse::<usize>()
            .ok()
            .filter(|v| (1..=paging::MAX_PAGE_SIZE).contains(v))
            .ok_or_else(|| ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", paging::MAX_PAGE_SIZE))),
        Some(_) => Err(ApiError::bad("The page_size must be a number. Send a whole number from 1 to 1000.")),
    }
}

/// A decimal as its canonical text at the column's scale: `1234.5` in `number(2)` is `"1234.50"`.  A number
/// that is not a decimal at all, or has more digits than the scale, keeps its own canonical form.
fn decimal_text(s: &str, scale: Option<usize>) -> String {
    let Some(n) = catalog::value::Num::parse(s) else { return s.to_string() };
    let canon = n.canonical();
    let Some(scale) = scale else { return canon };
    let (neg, rest) = match canon.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, canon.as_str()),
    };
    let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
    if frac.len() > scale {
        return canon;
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(if int.is_empty() { "0" } else { int });
    if scale > 0 {
        out.push('.');
        out.push_str(frac);
        out.extend(std::iter::repeat_n('0', scale - frac.len()));
    }
    out
}

/// The scale of a column type: `number(2)` is 2, a plain `number` has none.  None when the type is not a decimal.
fn decimal_scale(ty: &str) -> Option<Option<usize>> {
    let rest = ty.strip_prefix("number")?;
    match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) => inner.trim().parse::<usize>().ok().map(Some),
        None if rest.is_empty() => Some(None),
        None => None,
    }
}

fn cell_json(c: &query::Cell, ty: &str) -> Json {
    match c {
        query::Cell::Null => Json::Null,
        query::Cell::Text(s) => match decimal_scale(ty) {
            Some(scale) if !s.is_empty() => Json::Str(decimal_text(s, scale)),
            _ => {
                if ty.starts_with("integer") && catalog::value::Num::parse(s).is_some() {
                    Json::Num(catalog::value::Num::parse(s).map(|n| n.canonical()).unwrap_or_else(|| s.clone()))
                } else if ty == "boolean" && (s == "1" || s == "0") {
                    Json::Bool(s == "1")
                } else {
                    Json::Str(s.clone())
                }
            }
        },
        query::Cell::List(v) => Json::Arr(v.iter().map(|x| cell_json(x, ty)).collect()),
    }
}

/// The result as the API shows it for `rows[offset .. offset + count]`: the query layer's own document, with the
/// rows made again so that a decimal is text at its column's scale.
fn result_json(rs: &query::ResultSet, offset: usize, count: usize) -> Json {
    let mut body = rs.to_json(offset, count);
    let end = (offset + count).min(rs.rows.len());
    let start = offset.min(end);
    let rows: Vec<Json> = rs.rows[start..end].iter().map(|r| Json::Arr(r.iter().zip(&rs.columns).map(|(c, m)| cell_json(c, &m.ty)).collect())).collect();
    if let Json::Obj(items) = &mut body {
        if let Some((_, v)) = items.iter_mut().find(|(k, _)| k == "rows") {
            *v = Json::Arr(rows);
        }
    }
    body
}

pub fn run_query(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    let (sentence, tree) = input_of(&b)?;
    let params = params_of(&b)?;
    let input = match (sentence, tree) {
        (Some(s), _) => Input::Sentence(s),
        (_, Some(t)) => Input::Tree(t),
        _ => unreachable!("checked"),
    };
    answer(ctx, &dbh, &p, &b, input, params, true)
}

/// `POST /dbs/{db}/queries/{name}/run` (`{params?, page_size?}`): a saved query of the LIVE version, with its fixed condition and
/// typed parameters, run as the developer who asks (their rights, as `POST /query`); answered exactly as that route answers.
/// A dashboard of the developer view and the chart panel use it.
pub fn run_saved(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let name = ctx.param("name").to_ascii_lowercase();
    let b = ctx.json_body_or_empty()?;
    let st = dbh.catalog_state()?;
    let l = dbh.programs.current(&dbh.db, st.version).map_err(|e| ApiError::internal(format!("programs: {}", e)))?;
    let f = l.file("query", &name).ok_or_else(|| ApiError::new(404, "query.not_found", "There is no such saved query in the live deployment. List the project's queries first.").with("query", jx::s(&name)))?;
    let qj = text::json::parse(&f.text).map_err(|e| ApiError::internal(format!("the saved query {} is damaged: {}", name, e)))?;
    let given = params_of(&b)?;
    let sq = report::model::SavedQuery::from_json(&qj);
    for k in given.keys() {
        if !sq.params.iter().any(|d| d.name == *k) {
            return Err(ApiError::new(400, "query.unknown_param", format!("The query has no parameter {}. Send only the parameters it names.", k)).with("param", jx::s(k)));
        }
    }
    let mut params = Params::new();
    for d in &sq.params {
        match given.get(&d.name) {
            Some(v) => {
                params.insert(d.name.clone(), v.clone());
            }
            None if d.required => return Err(ApiError::new(400, "query.missing_param", format!("The parameter {} is required. Send it in params.", d.name)).with("param", jx::s(&d.name))),
            None => {
                if let Some(v) = &d.default {
                    params.insert(d.name.clone(), v.clone());
                }
            }
        }
    }
    let tree = sq.to_tree().map_err(query_error)?;
    // a saved query makes no list: the engine refuses TO (`query.select_to`, DF-29 FD29-3)
    answer(ctx, &dbh, &p, &b, Input::Tree(&tree), params, false)
}

/// The answer of a run: one snapshot, the rows as JSON (or csv or text), a held result paged by `next`.  `may_make_list`: the route is
/// one a person may make a select list by (`POST /query`), and then only a session or a token with `create`, never MCP, does.
fn answer(ctx: &Ctx, dbh: &std::sync::Arc<DbHandle>, p: &Principal, b: &Json, input: Input, mut params: Params, may_make_list: bool) -> ApiResult<Response> {
    let page = page_size_of(b)?;
    let format = b.str("format").unwrap_or("json").to_string();
    if !matches!(format.as_str(), "json" | "csv" | "text") {
        return Err(ApiError::bad("The format is json, csv or text. Send one of them."));
    }
    let width = limit_of(b, "width", 100, limits::QUERY_WIDTH_MAX)?;
    let raw = ctx.raw_view()?;
    let st = dbh.catalog_state()?;
    session_params(&mut params, p.user(), &st);
    let host = ApiHost { dbh, p, client: ctx.client.clone(), door: ctx.door() };
    let snap = dbh.db.store().snapshot()?;
    // List 0 belongs to a run or console session; an API call is a run of its own.
    let mut run_ctx = RunCtx::default();
    if may_make_list {
        // decided before anything is scanned (DF-29 L11): MCP stays read-only, a token needs `create`, a session may
        let wants_to = query::Engine::parse(&input, &st).map(|q| q.to.is_some()).unwrap_or(false);
        if wants_to {
            agent_never_writes(ctx, p, "Making a select list (TO) is a write to memory, and a request made through the agent door never writes. Run the SELECT without TO.")?;
        }
        if wants_to {
            ctx.require_scope("create")?;
        }
        run_ctx.may_make_list = agent_never_writes(ctx, p, "").is_ok() && ctx.require_scope("create").is_ok();
    }
    let out = dbh.engine.run(&snap.as_ref(), &st, &host, p.user(), input, &params, &mut run_ctx).map_err(query_error)?;
    drop(snap);
    match format.as_str() {
        "csv" => Ok(Response::new(200).bytes("text/csv; charset=utf-8", out.result.shown(raw).to_csv().into_bytes())),
        "text" => Ok(Response::new(200).bytes("text/plain; charset=utf-8", out.result.shown(raw).to_text(width).into_bytes())),
        _ => {
            let rows = out.result.rows.len();
            let mut body = result_json(&out.result.shown(raw), 0, page);
            let mut extra: Vec<(String, Json)> = vec![("tree".into(), out.query.clone()), ("plan".into(), jx::obj(vec![("strategy", jx::s(&out.plan.strategy))]))];
            let mut link = None;
            if rows > page || out.result.selected.is_some() {
                // A SELECT's list, a sorted, grouped or large answer is held (within its lifetime) and paged from there.
                let secs = dbh.engine.results.ttl_secs();
                let id = dbh.engine.results.put(&result_owner(p), out.result).map_err(query_error)?;
                let cursor = paging::encode_cursor(&format!("o:{}", page));
                extra.push(("result_id".into(), jx::s(&id)));
                extra.push(("expires_at".into(), jx::s(&http::timefmt::iso8601(audit::now_ms() + secs * 1000))));
                extra.push(("next".into(), jx::s(&cursor)));
                link = Some(result_url(&dbh.name, &id, &cursor, page, raw));
            } else {
                extra.push(("next".into(), Json::Null));
            }
            if let Json::Obj(items) = &mut body {
                items.extend(extra);
            }
            let mut r = Response::new(200).json(body.to_text());
            if let Some(l) = link {
                r = r.header("Link", &format!("<{}>; rel=\"next\"", l));
            }
            Ok(r)
        }
    }
}

pub fn explain_query(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    let (sentence, tree) = input_of(&b)?;
    let mut params = params_of(&b)?;
    let st = dbh.catalog_state()?;
    session_params(&mut params, p.user(), &st);
    let host = ApiHost { dbh: &dbh, p: &p, client: ctx.client.clone(), door: ctx.door() };
    let snap = dbh.db.store().snapshot()?;
    let input = match (sentence, tree) {
        (Some(s), _) => Input::Sentence(s),
        (_, Some(t)) => Input::Tree(t),
        _ => unreachable!("checked"),
    };
    let q = query::Engine::parse(&input, &st).map_err(query_error)?;
    let plan = dbh.engine.explain(&snap.as_ref(), &st, &host, p.user(), input, &params, &RunCtx::default()).map_err(query_error)?;
    Ok(Response::new(200).json(jx::obj(vec![("plan", plan), ("tree", q.to_json())]).to_text()))
}

/// `POST /dbs/{db}/query/sentence`: a query tree (`{"tree": {...}}`, or the tree itself) written as
/// its canonical sentence.  Pure: it reads no data and resolves no name, so it needs no grant
/// beyond the route's own.
pub fn query_sentence(ctx: &mut Ctx) -> ApiResult<Response> {
    let b = ctx.json_body()?;
    let tree = match b.get("tree") {
        Some(t @ Json::Obj(_)) => t.clone(),
        None if b.get("verb").is_some() => b.clone(),
        _ => return Err(ApiError::bad("The request has no query tree. Send an object with the tree member.")),
    };
    let sentence = query::render::sentence_of_tree(&tree).map_err(query_error)?;
    Ok(Response::new(200).json(jx::obj(vec![("sentence", jx::s(&sentence))]).to_text()))
}

pub fn query_results(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let id = ctx.param("id").to_string();
    let held = dbh.engine.results.get(&result_owner(&p), &id).ok_or_else(|| ApiError::new(404, "query.result_not_found", "There is no such held result. It expired, was dropped or is not yours; run the query again."))?;
    let req = paging::page_req(ctx)?;
    let offset = req.offset()?;
    // `limit` only caps the answer: the rows beyond it are not served.
    let cap = match ctx.req.query_param("limit") {
        None => held.rows.len(),
        Some(v) => v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| ApiError::bad("The limit must be a whole number of 1 or more. Send one, or leave it out."))?.min(held.rows.len()),
    };
    let raw = ctx.raw_view()?;
    let count = req.size.min(cap.saturating_sub(offset));
    let shown = held.shown(raw);
    let mut body = result_json(&shown, offset, count);
    let end = offset + count;
    let next = if end < cap { Some(paging::encode_cursor(&format!("o:{}", end))) } else { None };
    if next.is_none() {
        // the client is told there is no more (a `limit` counts): this answer is the first to be let go when the owner holds too many
        dbh.engine.results.served_to_end(&result_owner(&p), &id);
    }
    if let Json::Obj(items) = &mut body {
        items.push(("result_id".into(), jx::s(&id)));
        items.push(("next".into(), next.as_deref().map_or(Json::Null, jx::s)));
    }
    let mut r = Response::new(200).json(body.to_text());
    if let Some(n) = &next {
        r = r.header("Link", &format!("<{}>; rel=\"next\"", result_url(&dbh.name, &id, n, req.size, raw)));
    }
    Ok(r)
}

/// `DELETE /dbs/{db}/results/{id}` (or `/{name}`): drops a held result, and the kept list that has that id or that name.  A kept
/// list outlives a restart, so it is found in the store.
pub fn drop_result(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let key = ctx.param("id").to_string();
    let kept = {
        let snap = dbh.db.store().snapshot()?;
        query::saved::find(&snap.as_ref(), p.user(), &key).map_err(ApiError::internal)?
    };
    let in_memory = dbh.engine.lists.has(p.user(), &key);
    // a name that matches a list in either store: the right to delete and the agent door's refusal come BEFORE anything is dropped, the
    // held result included, so a refused DELETE leaves the held result, the in-memory list and the kept list all in place (DF-29 FD29-5)
    if kept.is_some() || in_memory {
        agent_never_writes(ctx, &p, "Dropping a list is a write, and a request made through the agent door never writes. Drop the list from a session of your own.")?;
        ctx.require_scope("delete")?;
    }
    let held = dbh.engine.results.drop_result(&result_owner(&p), &key);
    let dropped_list = dbh.engine.lists.drop_list(p.user(), &key);
    let mut dropped_kept = false;
    if let Some(k) = kept {
        let mut s = dbh.db.session();
        s.set_identity(&p.actor(), &ctx.client);
        s.begin();
        query::saved::delete(&mut s, p.user(), &k.name).and_then(|d| s.commit().map(|_| d).map_err(|e| e.to_string())).map_err(ApiError::internal)?;
        if !k.id.is_empty() {
            dbh.engine.results.drop_result(&result_owner(&p), &k.id);
        }
        dropped_kept = true;
    }
    if held || dropped_kept || dropped_list {
        Ok(Response::new(204))
    } else {
        Err(ApiError::new(404, "query.result_not_found", "There is no such held or kept result. It expired, was dropped or is not yours; run the query again."))
    }
}

/// `GET /dbs/{db}/results`: the caller's held and kept results: `{items, next}`, each with `id`, `name` (null while only held), `file`,
/// `count` and `expires_at` (null when kept).
pub fn list_results(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let kept = {
        let snap = dbh.db.store().snapshot()?;
        query::saved::names(&snap.as_ref(), Some(p.user())).map_err(ApiError::internal)?
    };
    let mut items: Vec<Json> = Vec::new();
    for (id, file, count, left) in dbh.engine.results.list(&result_owner(&p)) {
        let k = kept.iter().find(|k| k.id == id);
        let expires = if k.is_some() { Json::Null } else { jx::s(&http::timefmt::iso8601(audit::now_ms() + left * 1000)) };
        items.push(jx::obj(vec![("id", jx::s(&id)), ("name", k.map_or(Json::Null, |k| jx::s(&k.name))), ("file", jx::s(k.map_or(file.as_str(), |k| k.file.as_str()))), ("count", jx::n(k.map_or(count, |k| k.count as u64))), ("expires_at", expires)]));
    }
    let held_ids: Vec<String> = items.iter().filter_map(|i| i.str("id").map(str::to_string)).collect();
    for k in &kept {
        if k.id.is_empty() || !held_ids.contains(&k.id) {
            items.push(jx::obj(vec![("id", jx::s(&k.id)), ("name", jx::s(&k.name)), ("file", jx::s(&k.file)), ("count", jx::n(k.count as u64)), ("expires_at", Json::Null)]));
        }
    }
    Ok(Response::new(200).json(jx::obj(vec![("items", Json::Arr(items)), ("next", Json::Null)]).to_text()))
}

pub fn get_catalog(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let st = dbh.catalog_state()?;
    let mut doc = catalog::schema::describe(&st, &|f| crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, f));
    // DF-55 (E16): the number of catalog changes made, the same one a change's answer and the audit entries of the programs it
    // affected report as `catalog_version`
    if let Json::Obj(m) = &mut doc {
        m.push(("catalog_version".into(), jx::n(st.version)));
    }
    Ok(Response::new(200).json(doc.to_text()))
}

pub(crate) fn catalog_error(e: catalog::Error) -> ApiError {
    match e {
        // phase 2 of a rekey is running (`catalog::Catalog::set_encryption_frozen`): the same code as the write hold of phase 1
        catalog::Error::Invalid(m) if m.starts_with("backup.busy: ") => ApiError::new(409, "backup.busy", sentence_of(m.trim_start_matches("backup.busy: "))).header("Retry-After", "30"),
        // the refusals a same-key set has codes of its own for (round C-SK)
        catalog::Error::Invalid(m) if m.starts_with("catalog.same_key_not_unique: ") => ApiError::new(422, "catalog.same_key_not_unique", sentence_of(m.trim_start_matches("catalog.same_key_not_unique: "))),
        catalog::Error::Invalid(m) if m.starts_with("catalog.name_clash: ") => ApiError::new(422, "catalog.name_clash", sentence_of(m.trim_start_matches("catalog.name_clash: "))),
        // the currency field of a money field (names table M11): each refusal names its reason
        catalog::Error::Invalid(m) if m.starts_with("catalog.currency_field: ") => ApiError::new(422, "catalog.currency_field", sentence_of(m.trim_start_matches("catalog.currency_field: "))),
        catalog::Error::Invalid(m) => ApiError::new(422, "catalog.invalid", sentence_of(&m)),
        catalog::Error::NotFound(m) => ApiError::new(404, "catalog.not_found", sentence_of(&m)),
        catalog::Error::Exists(m) => ApiError::new(409, "catalog.exists", sentence_of(&m)),
        catalog::Error::NaturalNotText(m) => ApiError::new(422, "catalog.natural_not_text", sentence_of(m.strip_prefix("catalog.natural_not_text: ").unwrap_or(&m))),
        catalog::Error::Refused(m) => {
            let breaks = text::json::parse(&m).unwrap_or(Json::Str(m.clone()));
            let n = if let Json::Arr(a) = &breaks { a.len() } else { 1 };
            ApiError::new(409, "catalog.breaks_live", "The change would break the live deployment and nothing was changed. Deploy and promote a version that does not use them first.").with("count", jx::n(n as u64)).with("breaks", breaks)
        }
        catalog::Error::Txn(t) => t.into(),
        catalog::Error::Store(s) => s.into(),
    }
}

/// The operations only an administrator of the database may make: they can remove data's
/// description, change what is enforced, or reach across files.
fn needs_admin(op: &Json) -> bool {
    match op.str("op").unwrap_or("") {
        "set_checked" | "drop_field" | "timezone" | "rename_id" | "set_sensitive" | "encrypt_fields" => true,
        "retype_field" => op.boolean("apply").unwrap_or(false),
        "index" => op.boolean("on") == Some(false),
        // a change that makes a field encrypted seals what is stored, as `encrypt_fields` does (the tests of
        // `lock_first` in the catalog): defining or altering a field with `encrypted: true`, a file made with
        // a list of encrypted fields
        "define_field" | "alter_field" => op.boolean("encrypted") == Some(true),
        "create_file" => matches!(op.get("encrypted"), Some(Json::Arr(a)) if !a.is_empty()),
        _ => false,
    }
}

/// Whether the catalog operation `op` needs admin mode, given the catalog as it stands (`before`): the ONE predicate `catalog_change`
/// and a promotion (`promote_deployment`) both use (names table E5, P1D-6).  Besides `needs_admin`'s list: `create_file` on a file that
/// exists with no description (an adopted one) applies `sensitive` to it, as `set_sensitive` does, which turns a read audit on or off;
/// on a brand-new file `sensitive` stays as it is (there is no read audit to turn off).
pub fn admin_only(op: &Json, before: &catalog::State) -> bool {
    needs_admin(op) || (op.str("op") == Some("create_file") && matches!(op.get("sensitive"), Some(Json::Bool(_))) && op.str("file").is_some_and(|f| before.files.get(f).is_some_and(|m| m.def.is_none())))
}

/// The operations of a promotion that need admin mode, each as `{op, file, field}` (names table C-1): what a promoter who is not in
/// admin mode is refused with.  Empty when none does.
pub fn admin_only_list(ops: &[Json], before: &catalog::State) -> Vec<Json> {
    ops.iter()
        .filter(|op| admin_only(op, before))
        .map(|op| jx::obj(vec![("op", jx::s(op.str("op").unwrap_or(""))), ("file", jx::s(op.str("file").unwrap_or(""))), ("field", op.str("name").map_or(Json::Null, jx::s))]))
        .collect()
}

pub fn catalog_change(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    // (`catalog.admin_op`: the operation's need is read only when the caller is not in admin mode)
    let needs_admin = |st: Option<&catalog::State>| -> Result<bool, String> {
        match st {
            Some(s) => Ok(admin_only(&b, s)),
            None => dbh.catalog_state().map(|s| admin_only(&b, &s)).map_err(|e| e.detail),
        }
    };
    let first = || needs_admin(None);
    ask_admin_op(ctx, &dbh, &p, &first).map_err(|d| ApiError::from(d).with("op", jx::s(b.str("op").unwrap_or(""))))?;
    if let Some(f) = b.str("file") {
        if !crate::facts::may(ctx.door(), &p, Right::Update, &dbh.name, f) {
            return Err(ApiError::denied("grant", "You may not change this file's description. Ask an administrator for the update right on it.").with("file", jx::s(f)));
        }
        // DF-74 (Q12): a rename of a record id of a file the person may not read is refused before the record is looked up, so the answer
        // is the same whether or not the id exists
        if b.str("op") == Some("rename_id") && !crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, f) {
            return Err(ApiError::denied("grant", "You may not read this file, so you cannot rename its records. Ask an administrator for the read right on it.").with("file", jx::s(f)));
        }
    }
    // a same-key set joins files: the caller may change the description of each (the update right on every member)
    if let Some(Json::Arr(members)) = b.get("members").filter(|_| b.str("op") == Some("define_same_key")) {
        for m in members {
            if let Some(f) = m.str("file") {
                if !crate::facts::may(ctx.door(), &p, Right::Update, &dbh.name, f) {
                    return Err(ApiError::denied("grant", "You may not change this file's description. Ask an administrator for the update right on it.").with("file", jx::s(f)));
                }
            }
        }
    }
    let _g = dbh.catalog_lock.lock().unwrap_or_else(|e| e.into_inner());
    dbh.catalog.set_same_key_max(ctx.api.sys.same_key_members());
    // Pick up files made through the file endpoints before the change looks for them.
    let before_state = dbh.catalog_state()?;
    // (`create_file` with `sensitive` on an adopted file needs admin mode too: `admin_only`, checked above and again on the state read under the lock)
    let again = || needs_admin(Some(&*before_state));
    ask_admin_op(ctx, &dbh, &p, &again).map_err(|d| ApiError::from(d).with("op", jx::s(b.str("op").unwrap_or(""))))?;
    // A change that would break the LIVE deployment (a field a live form or query uses removed or
    // retyped out of its family, a group changed) is refused, with the list of what breaks.
    // DF-55 (I3) the programs of the live deployment BEFORE the change, as the catalog stands now (the same `Loaded` the guard builds; cached).
    // Lock rule: the catalog lock (held here), then the registry's gate inside `current_at`; never the catalog lock inside promote's verify,
    // and never `current` from it.  The AFTER list is computed below, under this same catalog lock.
    let before_live = dbh.programs.current_at(&dbh.db, &before_state).ok();
    let guard = |before: &catalog::State, after: &catalog::State| -> Result<(), String> {
        let live = dbh.programs.current_at(&dbh.db, before).map_err(|e| format!("[{{\"by\":\"deployment\",\"what\":{:?}}}]", e))?;
        if live.version == 0 || (live.files.is_empty() && live.frozen.is_none()) {
            return Ok(());
        }
        let broken = studio::check::breaks_live(&live.files, live.frozen.as_deref(), before, after);
        if broken.is_empty() {
            Ok(())
        } else {
            Err(Json::Arr(broken.iter().map(|x| x.to_json()).collect()).to_text())
        }
    };
    let mut report = dbh.catalog.apply_guarded_as(&p.actor(), &ctx.client, crate::records::person_readable(ctx)?, &b, Some(&guard)).map_err(catalog_error)?;
    dbh.hub.notify();
    // DF-55: what the change did to the live programs (always present, `[]` when nothing), and the catalog version it produced
    let after_state = dbh.catalog_state()?;
    let affected = crate::progs::report_affected(ctx, &dbh, &p, before_live.as_ref(), &after_state)?;
    if let Json::Obj(m) = &mut report {
        m.push(("catalog_version".into(), jx::n(after_state.version)));
        m.push(("affected_programs".into(), affected));
    }
    Ok(Response::new(200).json(report.to_text()))
}

pub fn catalog_check(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    let file = b.str("file").ok_or_else(|| ApiError::bad("A catalog check needs a file. Send file with the name of the file to check."))?;
    if !crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, file) {
        return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(file)));
    }
    dbh.catalog_state()?;
    let report = dbh.catalog.check_file(file).map_err(catalog_error)?;
    let mut doc = report.to_json();
    if let Json::Obj(m) = &mut doc {
        m.insert(0, ("kind".into(), jx::s("catalog")));
    }
    Ok(Response::new(200).json(doc.to_text()))
}

/// `GET /dbs/{db}/catalog/health?file=`: the data health of the files the caller may read - per group the rows and bytes a record holds, the
/// growth in the audit journal's window, the stale writes and the level these make; per field the values that do not fit.  Counts only.
pub fn catalog_health(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let only = ctx.req.query_param("file");
    if let Some(f) = &only {
        if !crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, f) {
            return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(f)));
        }
    }
    dbh.catalog_state()?;
    let levels = ctx.api.sys.health_levels();
    let doc = db::health::health(&dbh.db, &levels, &|f| crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, f), only.as_deref()).map_err(|e| match e {
        catalog::Error::NotFound(_) => ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(only.as_deref().unwrap_or(""))),
        e => catalog_error(e),
    })?;
    Ok(Response::new(200).json(doc.to_text()))
}

/// `GET /dbs/{db}/catalog/suggest?file=`: relationships the data suggests, with match rates.
/// Nothing is applied: a person confirms one with a catalog change.
pub fn catalog_suggest(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let file = ctx.req.query_param("file");
    if let Some(f) = &file {
        if !crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, f) {
            return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(f)));
        }
    }
    dbh.catalog_state()?;
    let mut report = dbh.catalog.suggest(file.as_deref()).map_err(catalog_error)?;
    // Only what the caller may read is suggested (a source and its target are both theirs).
    let (door, db) = (ctx.door(), dbh.name.as_str());
    report.suggestions.retain(|s| crate::facts::may(door, &p, Right::Read, db, &s.file) && crate::facts::may(door, &p, Right::Read, db, &s.target));
    report.same_key.retain(|s| s.files.iter().all(|f| crate::facts::may(door, &p, Right::Read, db, f)));
    let req = paging::page_req(ctx)?;
    let mut all: Vec<Json> = report.suggestions.iter().map(|s| s.to_json()).collect();
    all.extend(report.same_key.iter().map(|s| s.to_json()));
    let (items, next) = paging::slice(&req, all)?;
    let notes = jx::arr_s(report.notes.iter().map(|s| s.as_str()));
    Ok(paging::respond_with(ctx, items, next, vec![("notes", notes), ("applied", jx::b(false))]))
}

/// `GET /dbs/{db}/lists`: the caller's saved select lists.
pub fn list_saved(_ctx: &mut Ctx) -> ApiResult<Response> {
    Err(ApiError::new(404, "route.retired", "This route does not exist any more. Use /api/v1/dbs/{db}/results/{id}/save instead; the API is under /api/v1.").with("route", jx::s("/api/v1/dbs/{db}/results/{id}/save")))
}

pub fn delete_saved(_ctx: &mut Ctx) -> ApiResult<Response> {
    Err(ApiError::new(404, "route.retired", "This route does not exist any more. Use /api/v1/dbs/{db}/results/{id} instead; the API is under /api/v1.").with("route", jx::s("/api/v1/dbs/{db}/results/{id}")))
}

/// `POST /dbs/{db}/results/{id}/save {"name"}`: keeps the list of ids a SELECT made (no expiry, survives a restart; `DELETE` of the result's
/// list drops it).  A write: a token needs the create scope, and nothing an agent runs through MCP does it.
pub fn save_result(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    agent_never_writes(ctx, &p, "Saving a list is a write, and a request made through the agent door never writes. Save the list from a session of your own.")?;
    ctx.require_scope("create")?;
    let id = ctx.param("id").to_string();
    let held = dbh.engine.results.get(&result_owner(&p), &id).ok_or_else(|| ApiError::new(404, "query.result_not_found", "There is no such held result. It expired, was dropped or is not yours; run the query again."))?;
    let b = ctx.json_body()?;
    let name = b.str("name").ok_or_else(|| ApiError::bad("Say how to keep it: {\"name\": \"the list's name\"}."))?.to_string();
    query::saved::valid_name(&name).map_err(|e| ApiError::bad(e).with("field", jx::s("name")))?;
    let Some(sel) = &held.selected else {
        return Err(ApiError::new(400, "query.list_mismatch", "Only the result of a SELECT holds a list of ids to keep. Run a SELECT ... TO name and save its result."));
    };
    let from = sel.name.clone().unwrap_or_default();
    let (data, generation) = dbh.engine.lists.get_gen(p.user(), &from).ok_or_else(|| ApiError::new(404, "query.list_missing", "The list this result made is gone from memory. Run the SELECT again."))?;
    if generation != sel.generation || !data.file.eq_ignore_ascii_case(&sel.file) {
        return Err(ApiError::new(409, "query.list_replaced", "The list was replaced or let go since this answer; run the SELECT again."));
    }
    let mut s = dbh.db.session();
    s.set_identity(&p.actor(), &ctx.client);
    s.begin();
    query::saved::save(&mut s, p.user(), &name, &data, &id)
        .and_then(|_| s.commit().map_err(|e| e.to_string()))
        .map_err(|_| ApiError::new(500, "list.save_failed", "The list could not be saved. Try again.").with("list", jx::s(&name)))?;
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s(&name)), ("file", jx::s(&sel.file)), ("count", jx::n(sel.count))]).to_text()))
}

/// `GET /system/audit/verify`: the system database's audit chain recomputed (the owner's).
pub fn verify_system_audit(ctx: &mut Ctx) -> ApiResult<Response> {
    let sys = ctx.api.sys.clone();
    match sys.database().verify_audit() {
        Ok(v) => Ok(Response::new(200).json(
            jx::obj(vec![
                ("ok", jx::b(true)),
                ("entries", jx::n(v.entries)),
                ("head", jx::s(&crypto::to_hex(&v.head))),
                ("archive_frames", jx::n(sys.journals().archive.last_seq())),
                ("verified_at", jx::s(&http::timefmt::iso8601(audit::now_ms()))),
            ])
            .to_text(),
        )),
        Err(e) => Err(ApiError::new(409, "audit.broken", "The audit chain of the system does not verify. The why member names the first broken entry.").with("database", jx::s("system")).with("why", jx::s(&e.to_string()))),
    }
}

/// `GET /dbs/{db}/audit/verify`: the audit chain recomputed, with its head.
pub fn verify_audit(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    match dbh.db.verify_audit() {
        Ok(v) => Ok(Response::new(200).json(
            jx::obj(vec![
                ("ok", jx::b(true)),
                ("entries", jx::n(v.entries)),
                ("head", jx::s(&crypto::to_hex(&v.head))),
                ("archive_frames", jx::n(dbh.db.journals().archive.last_seq())),
                ("verified_at", jx::s(&http::timefmt::iso8601(audit::now_ms()))),
            ])
            .to_text(),
        )),
        Err(e) => Err(ApiError::new(409, "audit.broken", "The audit chain of this database does not verify. The why member names the first broken entry.").with("database", jx::s(&dbh.name)).with("why", jx::s(&e.to_string()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decimal_is_text_at_its_columns_scale() {
        assert_eq!(decimal_text("1234.5", Some(2)), "1234.50");
        assert_eq!(decimal_text("-0.5", Some(2)), "-0.50");
        assert_eq!(decimal_text("100", Some(2)), "100.00");
        assert_eq!(decimal_text("100", Some(0)), "100");
        assert_eq!(decimal_text("1.234", Some(2)), "1.234");
        assert_eq!(decimal_scale("number(2)"), Some(Some(2)));
        assert_eq!(decimal_scale("number"), Some(None));
        assert_eq!(decimal_scale("integer"), None);
        assert_eq!(decimal_scale("text"), None);
    }

    fn op(pairs: &[(&str, Json)]) -> Json {
        Json::Obj(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn p1_e5_sealing_and_retype_with_apply_are_admin_only_and_listed_as_op_file_field() {
        let st = catalog::State::default();
        let s = |x: &str| Json::Str(x.to_string());
        let seal = op(&[("op", s("define_field")), ("file", s("ORDERS")), ("name", s("TAX_ID")), ("encrypted", Json::Bool(true))]);
        let retype = op(&[("op", s("retype_field")), ("file", s("ORDERS")), ("name", s("QTY")), ("type", s("text")), ("apply", Json::Bool(true))]);
        let plain = op(&[("op", s("define_field")), ("file", s("ORDERS")), ("name", s("NOTE")), ("type", s("text"))]);
        let retype_dry = op(&[("op", s("retype_field")), ("file", s("ORDERS")), ("name", s("QTY")), ("type", s("text")), ("apply", Json::Bool(false))]);
        assert!(admin_only(&seal, &st) && admin_only(&retype, &st));
        assert!(!admin_only(&plain, &st) && !admin_only(&retype_dry, &st));
        let list = admin_only_list(&[plain.clone(), seal, retype, retype_dry], &st);
        assert_eq!(list.len(), 2, "re-promoting an unchanged project (no such ops) is never refused");
        assert_eq!((list[0].str("op"), list[0].str("file"), list[0].str("field")), (Some("define_field"), Some("ORDERS"), Some("TAX_ID")));
        assert_eq!((list[1].str("op"), list[1].str("field")), (Some("retype_field"), Some("QTY")));
        assert!(admin_only_list(&[plain], &st).is_empty());
    }

    #[test]
    fn p1_e5_create_file_with_sensitive_on_an_adopted_file_is_admin_only_a_hand_made_op_list() {
        let mut st = catalog::State::default();
        let row = catalog::state::FileRow::new("ADOPTED", 33);
        st.files.insert("ADOPTED".into(), catalog::state::FileMeta { row, def: None });
        let s = |x: &str| Json::Str(x.to_string());
        let on_adopted = op(&[("op", s("create_file")), ("file", s("ADOPTED")), ("sensitive", Json::Bool(false))]);
        let on_new = op(&[("op", s("create_file")), ("file", s("BRANDNEW")), ("sensitive", Json::Bool(true))]);
        assert!(admin_only(&on_adopted, &st), "turns a read audit off on an adopted file");
        assert!(!admin_only(&on_new, &st), "a brand-new file has no read audit to turn off");
        assert_eq!(admin_only_list(&[on_adopted, on_new], &st).len(), 1);
    }

    #[test]
    fn query_cells_show_decimals_as_text_and_integers_as_numbers() {
        assert_eq!(cell_json(&query::Cell::Text("7.5".into()), "number(2)"), Json::Str("7.50".into()));
        assert_eq!(cell_json(&query::Cell::Text("7".into()), "integer"), Json::Num("7".into()));
        assert_eq!(cell_json(&query::Cell::Null, "number(2)"), Json::Null);
    }

    #[test]
    fn a_page_size_outside_one_to_a_thousand_is_refused() {
        let ok = text::json::parse("{\"page_size\": 50}").unwrap();
        assert_eq!(page_size_of(&ok).unwrap(), 50);
        let big = text::json::parse("{\"page_size\": 1001}").unwrap();
        assert_eq!(page_size_of(&big).unwrap_err().status, 400);
    }
}
