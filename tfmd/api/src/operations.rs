// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Operations (interface step V3, sections 13 and 13a): long work asked for with `Prefer: respond-async` on the route that does it (a job
//! run, an index build, a bulk run, audit verify, a deploy or a promote).  The answer is `202` with `Location` naming
//! `/dbs/{db}/operations/{id}`; without the header the route stays synchronous.  The operation document is
//! `{id, kind, state, progress: {done, total}, created_at, started_at, finished_at, result | problem}`; `kind` is `job_run`,
//! `index_build`, `bulk_run`, `audit_verify` or `deploy`.  Someone else's operation is `404 operation.not_found`;
//! `GET /dbs/{db}/operations` lists the caller's; `POST .../operations/{id}/cancel` stops a queued or running one - at its next safe point
//! (between the records of a bulk run, by cancelling the run of a job) - and a finished one is `409 operation.finished`.
//!
//! An operation is the same request, made again on its own thread as the same caller.  A request that is wrong in itself fails at once
//! and is answered as that problem, not accepted (a short grace is waited for before the 202).  Operations are kept in the system
//! database in the `OPERATIONS` keyspace under `ops/`: finished ones for 7 days, across a restart; one that was running when the
//! server stopped is `failed` with `operation.interrupted`.

use crate::err::{ApiError, ApiResult};
use crate::routes::Route;
use crate::{paging, Api, Ctx};
use auth::jx::{self, Get};
use http::{timefmt, Body, Response};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Direction, Reader};
use text::json::{self, Json};

/// How long a finished operation is kept: 7 days.
pub(crate) const KEEP_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const KS: u32 = store::ks::OPERATIONS;
const PREFIX: &str = "ops/";
/// How long a request waits, after starting the work, for it to refuse itself before the 202 is sent.
const GRACE: Duration = Duration::from_millis(250);

/// The routes that may be asked for as operations: (the route's operation id, the operation's `kind`).
const KINDS: &[(&str, &str)] = &[("runJob", "job_run"), ("changeCatalog", "index_build"), ("bulkRun", "bulk_run"), ("verifyAudit", "audit_verify"), ("createDeployment", "deploy"), ("promoteDeployment", "deploy")];

const UNKNOWN: u64 = u64::MAX;

/// What the work of an operation shares with it: the cancel flag and the progress.
pub(crate) struct Handle {
    cancel: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
}

impl Handle {
    fn new() -> Handle {
        Handle { cancel: AtomicBool::new(false), done: AtomicU64::new(0), total: AtomicU64::new(UNKNOWN) }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub(crate) fn set_total(&self, n: u64) {
        self.total.store(n, Ordering::SeqCst);
    }

    pub(crate) fn step(&self) {
        self.done.fetch_add(1, Ordering::SeqCst);
    }

    fn total(&self) -> Option<u64> {
        let t = self.total.load(Ordering::SeqCst);
        if t == UNKNOWN {
            None
        } else {
            Some(t)
        }
    }
}

#[derive(Clone)]
struct Operation {
    id: String,
    kind: String,
    route: String,
    owner: String,
    db: String,
    /// What the work is about (the job's id of a job run).
    target: String,
    state: &'static str,
    handle: Arc<Handle>,
    created_ms: u64,
    started_ms: Option<u64>,
    finished_ms: Option<u64>,
    result: Option<Json>,
    problem: Option<Json>,
}

fn state_word(s: &str) -> &'static str {
    ["queued", "running", "succeeded", "failed", "cancelled"].into_iter().find(|w| *w == s).unwrap_or("failed")
}

impl Operation {
    fn finished(&self) -> bool {
        matches!(self.state, "succeeded" | "failed" | "cancelled")
    }

    fn progress(&self) -> Json {
        jx::obj(vec![("done", jx::n(self.handle.done.load(Ordering::SeqCst))), ("total", self.handle.total().map_or(Json::Null, jx::n))])
    }

    /// The operation as ANOTHER person's administrator of the database sees it (authz-b2 C21): its state and counts, never a result or a
    /// problem (they may hold record content).
    fn to_json_status(&self) -> Json {
        match self.to_json() {
            Json::Obj(m) => Json::Obj(m.into_iter().filter(|(k, _)| k != "result" && k != "problem").collect()),
            other => other,
        }
    }

    fn to_json(&self) -> Json {
        let at = |t: Option<u64>| t.map_or(Json::Null, |ms| jx::s(&timefmt::iso8601(ms)));
        let mut items = vec![
            ("id", jx::s(&self.id)),
            ("kind", jx::s(&self.kind)),
            ("state", jx::s(self.state)),
            ("progress", self.progress()),
            ("created_at", jx::s(&timefmt::iso8601(self.created_ms))),
            ("started_at", at(self.started_ms)),
            ("finished_at", at(self.finished_ms)),
        ];
        if let Some(r) = &self.result {
            items.push(("result", r.clone()));
        }
        if let Some(p) = &self.problem {
            items.push(("problem", p.clone()));
        }
        jx::obj(items)
    }

    /// What is kept in the database.
    fn to_record(&self) -> Json {
        let num = |t: Option<u64>| t.map_or(Json::Null, jx::n);
        jx::obj(vec![
            ("kind", jx::s("operation/1")),
            ("id", jx::s(&self.id)),
            ("op_kind", jx::s(&self.kind)),
            ("route", jx::s(&self.route)),
            ("owner", jx::s(&self.owner)),
            ("db", jx::s(&self.db)),
            ("target", jx::s(&self.target)),
            ("state", jx::s(self.state)),
            ("done", jx::n(self.handle.done.load(Ordering::SeqCst))),
            ("total", num(self.handle.total())),
            ("created", jx::n(self.created_ms)),
            ("started", num(self.started_ms)),
            ("finished", num(self.finished_ms)),
            ("result", self.result.clone().unwrap_or(Json::Null)),
            ("problem", self.problem.clone().unwrap_or(Json::Null)),
        ])
    }

    fn from_record(j: &Json) -> Option<Operation> {
        if j.str("kind") != Some("operation/1") {
            return None;
        }
        let handle = Arc::new(Handle::new());
        handle.done.store(j.num("done").unwrap_or(0), Ordering::SeqCst);
        if let Some(t) = j.num("total") {
            handle.set_total(t);
        }
        let opt = |k: &str| match j.get(k) {
            Some(Json::Null) | None => None,
            Some(v) => Some(v.clone()),
        };
        Some(Operation {
            id: j.str("id")?.to_string(),
            kind: j.str("op_kind")?.to_string(),
            route: j.str("route")?.to_string(),
            owner: j.str("owner")?.to_string(),
            db: j.str("db")?.to_string(),
            target: j.str("target").unwrap_or("").to_string(),
            state: state_word(j.str("state")?),
            handle,
            created_ms: j.num("created")?,
            started_ms: j.num("started"),
            finished_ms: j.num("finished"),
            result: opt("result"),
            problem: opt("problem"),
        })
    }
}

#[derive(Default)]
pub(crate) struct Registry {
    m: Mutex<HashMap<String, Operation>>,
}

impl Registry {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, Operation>) -> R) -> R {
        f(&mut self.m.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn get(&self, id: &str) -> Option<Operation> {
        self.with(|m| m.get(id).cloned())
    }

    /// Drops the operations that finished more than 7 days ago (from memory and from the database).
    pub(crate) fn sweep(&self, api: &Api, now: u64) {
        let gone: Vec<String> = self.with(|m| {
            let ids: Vec<String> = m.iter().filter(|(_, o)| o.finished_ms.is_some_and(|t| t + KEEP_MS <= now)).map(|(k, _)| k.clone()).collect();
            for k in &ids {
                m.remove(k);
            }
            ids
        });
        if !gone.is_empty() {
            let mut b = store::Batch::new();
            for id in &gone {
                b.delete(KS, format!("{}{}", PREFIX, id).as_bytes());
            }
            let _ = api.sys.database().commit(b, &[]);
        }
    }

    /// Reads the kept operations back (a restart): the finished ones as they were, one that was queued or running is now failed with
    /// `operation.interrupted`.
    pub(crate) fn restore(&self, api: &Api) {
        let from = PREFIX.as_bytes().to_vec();
        let to = store::prefix_end(&from);
        let Ok(rows) = api.sys.database().store().range(KS, Some(&from), to.as_deref(), Direction::Forward, None) else { return };
        let now = Api::now();
        for (_, v) in rows {
            let Some(mut op) = std::str::from_utf8(&v).ok().and_then(|t| json::parse(t).ok()).and_then(|j| Operation::from_record(&j)) else { continue };
            if op.finished_ms.is_some_and(|t| t + KEEP_MS <= now) {
                continue;
            }
            if !op.finished() {
                op.state = "failed";
                op.finished_ms = Some(now);
                op.problem = Some(ApiError::new(500, "operation.interrupted", "The server stopped while the operation was running. Start the work again if it is still wanted.").problem_json(None));
                persist(api, &op);
            }
            self.with(|m| {
                m.insert(op.id.clone(), op);
            });
        }
    }
}

fn persist(api: &Api, op: &Operation) {
    let mut b = store::Batch::new();
    b.put(KS, format!("{}{}", PREFIX, op.id).as_bytes(), op.to_record().to_text().as_bytes());
    if let Err(e) = api.sys.database().commit(b, &[]) {
        api.log("error", "operation not kept", vec![("error", jx::s(&e.to_string()))]);
    }
}

fn forget(api: &Api, id: &str) {
    api.operations.with(|m| {
        m.remove(id);
    });
    let mut b = store::Batch::new();
    b.delete(KS, format!("{}{}", PREFIX, id).as_bytes());
    let _ = api.sys.database().commit(b, &[]);
}

/// True for the id of a route that can be asked for as an operation.
pub(crate) fn is_kind(id: &str) -> bool {
    KINDS.iter().any(|(r, _)| *r == id)
}

fn wants_async(ctx: &Ctx) -> bool {
    ctx.req.header("prefer").is_some_and(|v| v.split(',').any(|t| t.split(';').next().is_some_and(|w| w.trim().eq_ignore_ascii_case("respond-async"))))
}

/// An index build is the catalog change `build_index`: the other catalog changes are quick and stay synchronous.
fn is_long(ctx: &Ctx, route: &Route) -> bool {
    if !is_kind(route.id) || !route.path.contains("{db}") {
        return false;
    }
    if route.id == "changeCatalog" {
        let Ok(text) = std::str::from_utf8(&ctx.req.body) else { return false };
        return json::parse(text).ok().is_some_and(|j| j.str("op") == Some("build_index"));
    }
    true
}

/// The work's own units, read from its answer when the work did not count them: a deploy's programs, an audit's entries.
fn units_of(kind: &str, body: &Json) -> u64 {
    match kind {
        "deploy" => body.arr("programs").map_or(1, |a| a.len() as u64),
        "audit_verify" => body.num("entries").unwrap_or(1),
        "index_build" => body.num("records").or(body.num("indexed")).unwrap_or(1),
        _ => 1,
    }
}

/// When the request asks for an operation and the route can be one, starts it and answers `202`.
pub(crate) fn maybe_start(ctx: &mut Ctx, route: &Route) -> ApiResult<Option<Response>> {
    if !wants_async(ctx) || !is_long(ctx, route) || ctx.mcp {
        return Ok(None);
    }
    // what can be checked before the work is checked before the 202 (the short wait below stays as a second net)
    match route.id {
        "bulkRun" => crate::bulk::check_plan_unused(ctx)?,
        "runJob" => crate::progs::check_job_runnable(ctx)?,
        "createDeployment" => {
            let bad = |m: &str| ApiError::bad(m.to_string());
            let b = ctx.json_body()?;
            for k in ["programs", "files"] {
                if !matches!(b.get(k), None | Some(Json::Null) | Some(Json::Obj(_))) {
                    return Err(bad(&format!("The {} member is an object of names to text. Send it as an object.", k)));
                }
            }
        }
        "promoteDeployment" => {
            let v = ctx.param("version");
            if v.parse::<u64>().is_err() {
                return Err(ApiError::bad("The version is a whole number. Send the number of a kept version."));
            }
        }
        _ => {}
    }
    let api = ctx.api.me.upgrade().ok_or_else(|| ApiError::internal("The server is stopping."))?;
    let owner = ctx.ident()?.user.name.clone();
    let db = ctx.param("db").to_string();
    let id = crypto::to_hex(&crypto::random_bytes(12));
    let now = Api::now();
    let kind = KINDS.iter().find(|(r, _)| *r == route.id).map_or("deploy", |(_, k)| k).to_string();
    let target = if route.id == "runJob" { ctx.param("id").to_ascii_lowercase() } else { String::new() };
    let handle = Arc::new(Handle::new());
    let op = Operation { id: id.clone(), kind: kind.clone(), route: route.id.to_string(), owner, db: db.clone(), target, state: "queued", handle: handle.clone(), created_ms: now, started_ms: None, finished_ms: None, result: None, problem: None };
    api.operations.with(|m| {
        m.insert(id.clone(), op.clone());
    });
    persist(&api, &op);
    let mut req = ctx.req.clone();
    req.headers.retain(|(k, _)| k != "prefer" && k != "idempotency-key");
    let (worker_id, worker_api) = (id.clone(), api.clone());
    std::thread::spawn(move || {
        let api = worker_api;
        let started = Api::now();
        let go = api.operations.with(|m| match m.get_mut(&worker_id) {
            Some(o) if o.state == "queued" => {
                o.state = "running";
                o.started_ms = Some(started);
                true
            }
            _ => false,
        });
        if !go {
            return;
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(h) = &api.cfg.test_hook {
            h("operation.start");
        }
        // cancelled while it waited to start: nothing is done
        if handle.cancelled() {
            return;
        }
        let resp = api.route_background(&req, handle.clone());
        let finished = Api::now();
        let status = resp.status;
        let body: Json = match &resp.body {
            Body::Bytes(b) if !b.is_empty() => std::str::from_utf8(b).ok().and_then(|t| json::parse(t).ok()).unwrap_or(Json::Null),
            _ => Json::Null,
        };
        let kept = api.operations.with(|m| {
            let o = m.get_mut(&worker_id)?;
            let cancelled = o.state == "cancelled";
            if !cancelled {
                o.finished_ms = Some(finished);
                o.state = if status < 400 { "succeeded" } else { "failed" };
                if status < 400 && o.handle.total().is_none() {
                    let n = units_of(&o.kind, &body);
                    o.handle.set_total(n);
                    o.handle.done.store(n, Ordering::SeqCst);
                }
            }
            // what a cancelled operation got done before it stopped is in its result (or its problem)
            if status < 400 {
                o.result = Some(body);
            } else {
                o.problem = Some(body);
            }
            Some(o.clone())
        });
        if let Some(o) = kept {
            persist(&api, &o);
        }
    });
    // a request that is wrong in itself is refused at once, as its own problem: wait a moment for the work to say so
    let t0 = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(5));
        let Some(now_op) = api.operations.get(&id) else { break };
        if now_op.state == "failed" {
            if let Some(p) = &now_op.problem {
                let status = p.num("status").unwrap_or(500) as u16;
                if (400..500).contains(&status) {
                    let text = p.to_text();
                    forget(&api, &id);
                    return Ok(Some(Response::new(status).bytes("application/problem+json", text.into_bytes())));
                }
            }
        }
        if now_op.finished() || t0.elapsed() >= GRACE {
            break;
        }
    }
    let doc = api.operations.get(&id).map_or(op.to_json(), |o| o.to_json());
    let loc = format!("/api/v1/dbs/{}/operations/{}", db, id);
    Ok(Some(Response::new(202).header("Location", &loc).header("Retry-After", "1").json(doc.to_text())))
}

fn not_found() -> ApiError {
    ApiError::new(404, "operation.not_found", "There is no such operation for you. Check the id, or start the work again.")
}

/// The operation of this request's path that belongs to the caller.
fn mine(ctx: &Ctx) -> ApiResult<Operation> {
    visible(ctx).map(|(o, _)| o)
}

/// The operation of this request's path the caller may see: their own, or - for the administrator of the database - any person's in it
/// (authz-b2 B2-5, C21).  The flag says whether it is the caller's own.
fn visible(ctx: &Ctx) -> ApiResult<(Operation, bool)> {
    let (id, db) = (ctx.param("id"), ctx.param("db"));
    let who = &ctx.ident()?.user.name;
    let op = ctx.api.operations.get(id).filter(|o| o.db == db).ok_or_else(not_found)?;
    if op.owner == *who {
        Ok((op, true))
    } else if ctx.ident()?.db_admin_of(db) {
        Ok((op, false))
    } else {
        Err(not_found())
    }
}

/// `GET /dbs/{db}/operations/{id}`.  Another person's operation, to the administrator of the database, shows its status and counts only.
pub fn get_operation(ctx: &mut Ctx) -> ApiResult<Response> {
    let (op, own) = visible(ctx)?;
    Ok(Response::new(200).json(if own { op.to_json() } else { op.to_json_status() }.to_text()))
}

/// `GET /dbs/{db}/operations`: the caller's operations in this database, newest first, as every list.
pub fn list_operations(ctx: &mut Ctx) -> ApiResult<Response> {
    let (db, who) = (ctx.param("db").to_string(), ctx.ident()?.user.name.clone());
    // the administrator of the database lists every person's operations in it (another's: status and counts only)
    let all_of_db = ctx.ident()?.db_admin_of(&db);
    let mut all: Vec<Operation> = ctx.api.operations.with(|m| m.values().filter(|o| (o.owner == who || all_of_db) && o.db == db).cloned().collect());
    all.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(b.id.cmp(&a.id)));
    paging::respond_list(ctx, all.iter().map(|o| if o.owner == who { o.to_json() } else { o.to_json_status() }).collect())
}

/// `POST /dbs/{db}/operations/{id}/cancel`: a queued or running operation is cancelled and its work is stopped at its next safe point; a
/// finished one is `409 operation.finished`.  The scope is the one of the operation's own route, checked before anything about its state.
pub fn cancel_operation(ctx: &mut Ctx) -> ApiResult<Response> {
    let op = mine(ctx)?;
    if let Some(r) = crate::routes::ROUTES.iter().find(|r| r.id == op.route) {
        ctx.require_scope(crate::routes::scope_of(r))?;
    }
    let now = Api::now();
    let done = ctx.api.operations.with(|m| match m.get_mut(&op.id) {
        Some(o) if !o.finished() => {
            o.state = "cancelled";
            o.finished_ms = Some(now);
            o.handle.cancel.store(true, Ordering::SeqCst);
            Some(o.clone())
        }
        _ => None,
    });
    let Some(o) = done else {
        return Err(ApiError::new(409, "operation.finished", "The operation finished already, so it cannot be cancelled. Read its result."));
    };
    // a job's run is stopped where it is (the work of the other kinds stops at its own safe points)
    if o.kind == "job_run" && !o.target.is_empty() {
        if let Ok(dbh) = ctx.dbh() {
            dbh.running.cancel(&o.target);
        }
    }
    persist(ctx.api, &o);
    Ok(Response::new(200).json(o.to_json().to_text()))
}
