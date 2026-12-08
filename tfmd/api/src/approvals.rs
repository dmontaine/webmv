// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Writes by AI agents go through a person's approval (agents design section 1 principle 4, E6b).
//!
//! An agent's consequential call (`put_record`, `delete_record`, `deploy_candidate`,
//! `call_subroutine`) does not act. It makes an APPROVAL: a record in the system database (which is
//! encrypted like every database) holding who asked (the person, the token, the client's own
//! words, marked unverified), the exact request to make (method, route, headers, body and the
//! body's digest), a description of what will happen that the SERVER built from the actual
//! parameters (text only), a MAC binding all of it, and a 15-minute expiry.
//!
//! The routes are per database (`/dbs/{db}/approvals...`: an approval of another database is `approval.not_found`).
//! The person decides in the studio, in a cookie session (never a token): approving makes the
//! stored request exactly once, as the person, through the router - grants, ETags, triggers and
//! audit as for any request - with the ETag captured when the approval was made. A request whose
//! stored text no longer matches its MAC is refused and nothing runs.
//!
//! States: `pending`, `approved` (being made), `done`, `failed`, `rejected`, `expired`.

use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::{Api, Ctx, CSRF_HEADER};
use crate::facts::Facts;
use auth::authz::{decide, Door, Object, Privilege, Subject};
use auth::jx::{self, Get};
use http::{Request, Response};
use journal::audit::{self, Action, Entry, Outcome};
use std::sync::Mutex;
use store::{Direction, Reader};
use text::json::{self, Json};

/// The keyspace of the approvals in the system database (the journal uses 16 and 17, tokens 18).
pub(crate) const KS: u32 = store::ks::ACTION_CONFIRMATIONS;

/// How long an approval lives: 15 minutes.
pub const APPROVAL_MS: u64 = limits::APPROVAL_SECS * 1000;

/// Pending approvals one person may have at once (the answer to a flood is a refusal, not fatigue).
const MAX_PENDING: usize = limits::APPROVALS_PENDING;

/// How long a decided approval is kept before it is pruned.
const KEEP_MS: u64 = limits::APPROVAL_KEEP_DAYS * 24 * 3600 * 1000;

/// The largest result text kept on an approval.
const RESULT_MAX: usize = limits::APPROVAL_RESULT_BYTES;

/// At most this many approvals in one batch.
const BATCH_MAX: usize = limits::APPROVAL_BATCH;

/// Serialises every change of an approval's state, so one approval is made once.
static TURN: Mutex<()> = Mutex::new(());

fn life(api: &Api) -> u64 {
    #[cfg(any(test, feature = "test-hooks"))]
    {
        api.cfg.approval_ms
    }
    #[cfg(not(any(test, feature = "test-hooks")))]
    {
        let _ = api;
        APPROVAL_MS
    }
}

/// The scopes of which a token needs ONE to ask for this tool's act (`put_record` creates or replaces: create or update).
pub(crate) fn scopes_of_tool(tool: &str) -> &'static [&'static str] {
    match tool {
        "put_record" => &["create", "update"],
        "delete_record" => &["delete"],
        "deploy_candidate" => &["deploy"],
        "call_subroutine" => &["run"],
        _ => &[],
    }
}

/// The scope the act of one approval needs: a `put_record` that creates needs `create`, one that replaces needs `update`
/// (the guard holds the ETag of the record as it was read; none means the record did not exist).
fn act_scope(a: &Approval) -> Option<&'static str> {
    match a.tool.as_str() {
        "put_record" => Some(if matches!(a.guard.get("etag"), None | Some(Json::Null)) { "create" } else { "update" }),
        other => scopes_of_tool(other).first().copied(),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Approval {
    pub id: String,
    pub user: String,
    pub token: String,
    pub db: String,
    pub tool: String,
    /// What the client said about itself (unverified), cut to a line.
    pub client: String,
    pub method: String,
    pub path: String,
    /// The request headers that matter (If-Match, If-None-Match), lower-case names.
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub body_digest: String,
    pub description: String,
    /// The same description as data: a stable code and its parameters (values only), from which the
    /// studio words it in the person's language; `description` stays the English text.  Empty / Null
    /// for an approval made before codes existed.
    pub description_code: String,
    pub description_params: Json,
    /// What must still hold when it is approved (for a deploy, the live version), as JSON.
    pub guard: Json,
    pub created: u64,
    pub expires: u64,
    pub mac: String,
    pub state: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<u64>,
    pub result: Option<Json>,
}

/// What the tool side gives to make an approval.
pub(crate) struct New {
    pub user: String,
    pub token: String,
    pub db: String,
    pub tool: String,
    pub client: String,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub description: String,
    pub description_code: String,
    pub description_params: Json,
    pub guard: Json,
    /// The address the agent's request came from (for the audit entry).
    pub addr: String,
}

fn digest(text: &str) -> String {
    crypto::to_hex(&crypto::hash(text.as_bytes()))
}

fn mac_key(api: &Api) -> crypto::SecretKey {
    // a purpose key of the SYSTEM database's field root (`approvals-mac`, in `db::PURPOSE_LABELS`): the root changes at an after-theft
    // rotation, so an approval made before it is asked again (s15 D3)
    api.sys.database().crypt().purpose_key("approvals-mac")
}

/// The MAC over everything that says what will be done and for whom. The digests are computed
/// from the stored text, so a changed body or description changes the MAC.
fn mac_of(api: &Api, a: &Approval) -> String {
    let headers = Json::Arr(a.headers.iter().map(|(k, v)| Json::Arr(vec![jx::s(k), jx::s(v)])).collect());
    let mut items = vec![
        ("id", jx::s(&a.id)),
        ("user", jx::s(&a.user)),
        ("token", jx::s(&a.token)),
        ("db", jx::s(&a.db)),
        ("tool", jx::s(&a.tool)),
        ("method", jx::s(&a.method)),
        ("path", jx::s(&a.path)),
        ("headers", headers),
        ("body", jx::s(&digest(&a.body))),
        ("description", jx::s(&digest(&a.description))),
        ("guard", a.guard.clone()),
        ("created", jx::n(a.created)),
        ("expires", jx::n(a.expires)),
    ];
    // The code and params are bound too (an approval made before codes existed has none, and keeps its old MAC).
    if !a.description_code.is_empty() {
        items.push(("description_code", jx::s(&a.description_code)));
        items.push(("description_params", jx::s(&digest(&a.description_params.to_text()))));
    }
    let payload = jx::obj(items);
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    crypto::to_hex(&crypto::keyed_hash(&mac_key(api), format!("tfmd agent approval v1\0{}", payload.to_text()).as_bytes()))
}

fn to_json(a: &Approval) -> Json {
    jx::obj(vec![
        ("id", jx::s(&a.id)),
        ("user", jx::s(&a.user)),
        ("token", jx::s(&a.token)),
        ("db", jx::s(&a.db)),
        ("tool", jx::s(&a.tool)),
        ("client", jx::s(&a.client)),
        ("method", jx::s(&a.method)),
        ("path", jx::s(&a.path)),
        ("headers", Json::Arr(a.headers.iter().map(|(k, v)| Json::Arr(vec![jx::s(k), jx::s(v)])).collect())),
        ("body", jx::s(&a.body)),
        ("body_digest", jx::s(&a.body_digest)),
        ("description", jx::s(&a.description)),
        ("description_code", jx::s(&a.description_code)),
        ("description_params", a.description_params.clone()),
        ("guard", a.guard.clone()),
        ("created", jx::n(a.created)),
        ("expires", jx::n(a.expires)),
        ("mac", jx::s(&a.mac)),
        ("state", jx::s(&a.state)),
        ("decided_by", a.decided_by.as_deref().map_or(Json::Null, jx::s)),
        ("decided_at", a.decided_at.map_or(Json::Null, jx::n)),
        ("result", a.result.clone().unwrap_or(Json::Null)),
    ])
}

fn from_json(j: &Json) -> Option<Approval> {
    let s = |k: &str| j.str(k).map(str::to_string);
    let mut headers = Vec::new();
    for h in j.arr("headers")? {
        let Json::Arr(p) = h else { return None };
        match (p.first(), p.get(1)) {
            (Some(Json::Str(k)), Some(Json::Str(v))) => headers.push((k.clone(), v.clone())),
            _ => return None,
        }
    }
    Some(Approval {
        id: s("id")?,
        user: s("user")?,
        token: s("token")?,
        db: s("db")?,
        tool: s("tool")?,
        client: s("client")?,
        method: s("method")?,
        path: s("path")?,
        headers,
        body: s("body")?,
        body_digest: s("body_digest")?,
        description: s("description")?,
        description_code: s("description_code").unwrap_or_default(),
        description_params: j.get("description_params").cloned().unwrap_or(Json::Null),
        guard: j.get("guard").cloned().unwrap_or(Json::Null),
        created: j.num("created")?,
        expires: j.num("expires")?,
        mac: s("mac")?,
        state: s("state")?,
        decided_by: s("decided_by"),
        decided_at: j.num("decided_at"),
        result: match j.get("result") {
            None | Some(Json::Null) => None,
            Some(r) => Some(r.clone()),
        },
    })
}

pub(crate) fn load(api: &Api, id: &str) -> ApiResult<Option<Approval>> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let Some(v) = api.sys.database().store().get(KS, id.as_bytes())? else { return Ok(None) };
    Ok(std::str::from_utf8(&v).ok().and_then(|t| json::parse(t).ok()).and_then(|j| from_json(&j)))
}

fn save(api: &Api, a: &Approval) -> ApiResult<()> {
    let mut b = store::Batch::new();
    b.put(KS, a.id.as_bytes(), to_json(a).to_text().as_bytes());
    // Through the commit path, so the archive holds it and a restore keeps pending approvals.
    api.sys.database().commit(b, &[]).map_err(ApiError::internal)?;
    Ok(())
}

fn all(api: &Api) -> ApiResult<Vec<Approval>> {
    let rows = api.sys.database().store().range(KS, None, None, Direction::Forward, None)?;
    Ok(rows.iter().filter_map(|(_, v)| std::str::from_utf8(v).ok().and_then(|t| json::parse(t).ok()).and_then(|j| from_json(&j))).collect())
}

// ---- audit and events --------------------------------------------------------------------------------

/// One step of an approval's life: an entry in the system audit trail and one in the database's
/// own journal (which is also what tells the person's event stream; see `files::events`).
fn note(api: &Api, a: &Approval, state: &str, actor: &str, client: &str, outcome: Outcome, what: auth::Note) -> ApiResult<()> {
    let detail = what.text.clone();
    let text = format!("tool {}; database {}; person {}; token {}; client (unverified): {}; {}", a.tool, a.db, a.user, a.token, a.client, detail);
    let mut n = auth::Note::new(&what.code, text).s("tool", &a.tool).s("db", &a.db).s("user", &a.user).s("token", &a.token).s("client", &a.client);
    n.params.extend(what.params);
    api.sys.audit_note(actor, client, Action::Write, outcome, &format!("approval {} {}", a.id, state), &n).map_err(ApiError::internal)?;
    if let Ok(Some(dbh)) = api.dbs.get(&a.db) {
        let e = Entry {
            time_ms: audit::now_ms(),
            session: 0,
            actor: actor.to_string(),
            client: client.to_string(),
            database: a.db.clone(),
            file: store::ks::AUDIT_PROJECT,
            record_id: format!("approval {} {} {}", a.id, state, a.user).into_bytes(),
            fields: Vec::new(),
            action: Action::Write,
            outcome: Outcome::Success,
            before: None,
            after: Some(jx::obj(vec![("tool", jx::s(&a.tool)), ("detail", jx::s(&detail))]).to_text().into_bytes()),
        };
        dbh.audit_append(&[e]).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
        dbh.hub.notify();
    }
    Ok(())
}

// ---- making, expiring --------------------------------------------------------------------------------

/// Makes a pending approval for what an agent asked. Refused when the person already has too
/// many waiting.
pub(crate) fn create(api: &Api, n: New) -> ApiResult<Approval> {
    let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // Each approval is made at a later millisecond than the one before, so "newest first" is exact.
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = audit::now_ms().max(LAST.load(std::sync::atomic::Ordering::SeqCst) + 1);
    LAST.store(now, std::sync::atomic::Ordering::SeqCst);
    let existing = all(api)?;
    let mut prune = store::Batch::new();
    let mut waiting = 0;
    for x in &existing {
        if x.state == "pending" && x.expires > now {
            if x.user == n.user {
                waiting += 1;
            }
        } else if x.state != "pending" && x.state != "approved" && x.decided_at.unwrap_or(x.expires).max(x.expires) + KEEP_MS < now {
            prune.delete(KS, x.id.as_bytes());
        }
    }
    if waiting >= MAX_PENDING {
        return Err(ApiError::new(429, "approval.too_many", format!("{} approvals wait for the person already. They decide some first.", waiting)).with("count", jx::n(waiting as u64)));
    }
    if !prune.is_empty() {
        api.sys.database().commit(prune, &[]).map_err(ApiError::internal)?;
    }
    let mut a = Approval {
        id: crypto::to_hex(&crypto::random_bytes(12)),
        user: n.user,
        token: n.token,
        db: n.db,
        tool: n.tool,
        client: n.client,
        method: n.method,
        path: n.path,
        headers: n.headers,
        body_digest: digest(&n.body),
        body: n.body,
        description: n.description,
        description_code: n.description_code,
        description_params: n.description_params,
        guard: n.guard,
        created: now,
        expires: now + life(api),
        mac: String::new(),
        state: "pending".into(),
        decided_by: None,
        decided_at: None,
        result: None,
    };
    a.mac = mac_of(api, &a);
    save(api, &a)?;
    let actor = format!("token {} ({})", a.token, a.user);
    note(api, &a, "pending", &actor, &n.addr, Outcome::Success, auth::Note::new("approval.pending", format!("created: {} {} body {}", a.method, a.path, a.body_digest)).s("method", &a.method).s("path", &a.path).s("digest", &a.body_digest))?;
    Ok(a)
}

/// Turns a pending approval whose time is up into an expired one (the caller holds `TURN`).
fn expire_if_due(api: &Api, a: &mut Approval) -> ApiResult<()> {
    if a.state == "pending" && a.expires <= audit::now_ms() {
        a.state = "expired".into();
        a.decided_at = Some(audit::now_ms());
        save(api, a)?;
        note(api, a, "expired", "system", "local", Outcome::Success, auth::Note::new("approval.expired", "expired without a decision"))?;
    }
    Ok(())
}

/// The reaper's pass: every pending approval whose time is up expires, and is audited.
pub(crate) fn sweep(api: &Api) {
    let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(list) = all(api) else { return };
    let now = audit::now_ms();
    for mut a in list.into_iter().filter(|a| a.state == "pending" && a.expires <= now) {
        let _ = expire_if_due(api, &mut a);
    }
}

/// An approval by id, expired first when its time is up.
pub(crate) fn fresh(api: &Api, id: &str) -> ApiResult<Option<Approval>> {
    let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut a) = load(api, id)? else { return Ok(None) };
    expire_if_due(api, &mut a)?;
    Ok(Some(a))
}

// ---- views --------------------------------------------------------------------------------------------

/// The approval as the studio and the agent's `get_approval` see it. The stored body is not part
/// of it: the description is what the person reads, the digest is what the MAC binds.
pub(crate) fn view(a: &Approval) -> Json {
    jx::obj(vec![
        ("id", jx::s(&a.id)),
        ("state", jx::s(&a.state)),
        ("tool", jx::s(&a.tool)),
        ("db", jx::s(&a.db)),
        ("person", jx::s(&a.user)),
        ("token", jx::s(&a.token)),
        ("client", jx::s(&a.client)),
        ("client_verified", jx::b(false)),
        ("request", jx::obj(vec![("method", jx::s(&a.method)), ("path", jx::s(&a.path)), ("body_digest", jx::s(&a.body_digest))])),
        ("description", jx::s(&a.description)),
        ("description_code", if a.description_code.is_empty() { Json::Null } else { jx::s(&a.description_code) }),
        ("description_params", a.description_params.clone()),
        ("created_at", jx::s(&http::timefmt::iso8601(a.created))),
        ("expires_at", jx::s(&http::timefmt::iso8601(a.expires))),
        ("decided_by", a.decided_by.as_deref().map_or(Json::Null, jx::s)),
        ("decided_at", a.decided_at.map_or(Json::Null, |t| jx::s(&http::timefmt::iso8601(t)))),
        ("result", a.result.clone().unwrap_or(Json::Null)),
    ])
}

fn not_found() -> ApiError {
    ApiError::new(404, "approval.not_found", "There is no such approval for you. List your approvals first.")
}

/// An approval is looked up under the database of the path: another database's approval is not found here.
fn in_db(ctx: &Ctx, a: &Approval) -> ApiResult<()> {
    if a.db == ctx.param("db") {
        Ok(())
    } else {
        Err(not_found())
    }
}

/// May this caller see and reject the approval: its person, or an admin in admin mode.
fn may_see(ctx: &Ctx, a: &Approval) -> ApiResult<bool> {
    Ok(approval_ask(ctx, Privilege::ApprovalSee, a)?.is_ok())
}

/// `approval.see` / `approval.decide` / `approval.agent_gates` for the approval's person.
fn approval_ask(ctx: &Ctx, privilege: Privilege, a: &Approval) -> ApiResult<Result<(), auth::authz::Denied>> {
    let i = ctx.ident()?;
    let subject = Subject::request(Door::Api, &i.user, i.token.as_ref(), i.elevated());
    Ok(decide(&subject, privilege, &Object::db(&a.db).owner(Some(&a.user)), &Facts::new(ctx.api)))
}

// ---- the routes -----------------------------------------------------------------------------------------

/// The states an approval has; `?state=` names one.
const STATES: &[&str] = &["pending", "approved", "done", "failed", "rejected", "expired"];

/// `GET /dbs/{db}/approvals`: the caller's own approvals in this database, newest first, `{"items", "next", "now_at"}`.
pub fn list(ctx: &mut Ctx) -> ApiResult<Response> {
    let me = ctx.ident()?.user.name.clone();
    let db = ctx.param("db").to_string();
    sweep(ctx.api);
    let want = ctx.req.query_param("state");
    if let Some(w) = want.as_deref() {
        if !STATES.contains(&w) {
            return Err(ApiError::bad(format!("The state must be one of {}. Send one of them.", STATES.join(", "))));
        }
    }
    let req = paging::page_req(ctx)?;
    let mut mine: Vec<Approval> = all(ctx.api)?.into_iter().filter(|a| a.user == me && a.db == db && want.as_deref().is_none_or(|w| a.state == w)).collect();
    mine.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
    let (items, next) = paging::slice(&req, mine.iter().map(view).collect())?;
    // `now_at` is the server's clock: a page works out the time left from it, not from its own
    Ok(paging::respond_with(ctx, items, next, vec![("now_at", jx::s(&http::timefmt::iso8601(audit::now_ms())))]))
}

pub fn get(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = fresh(ctx.api, ctx.param("id"))?.ok_or_else(not_found)?;
    in_db(ctx, &a)?;
    if !may_see(ctx, &a)? {
        return Err(not_found());
    }
    Ok(Response::new(200).json(view(&a).to_text()))
}

pub fn reject(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.param("id").to_string();
    Ok(Response::new(200).json(decide_reject(ctx, &id)?.to_text()))
}

pub fn approve(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.param("id").to_string();
    Ok(Response::new(200).json(decide_approve(ctx, &id)?.to_text()))
}

/// Approve or reject a list, each item checked on its own: the answer says, item by item, what
/// came of it.
pub fn batch(ctx: &mut Ctx) -> ApiResult<Response> {
    let b = ctx.json_body()?;
    let action = b.str("action").ok_or_else(|| ApiError::bad("The action is missing. Send approve or reject."))?.to_string();
    if action != "approve" && action != "reject" {
        return Err(ApiError::bad("The action must be approve or reject. Send one of them."));
    }
    let ids: Vec<String> = match b.get("ids") {
        Some(Json::Arr(a)) if !a.is_empty() && a.len() <= BATCH_MAX => a.iter().map(|x| if let Json::Str(s) = x { Ok(s.clone()) } else { Err(ApiError::bad("An id is not text. Send the ids as texts.")) }).collect::<ApiResult<_>>()?,
        _ => return Err(ApiError::bad(format!("The ids must be a list of 1 to {} approval ids. Send such a list.", BATCH_MAX))),
    };
    let mut results = Vec::new();
    for id in &ids {
        let r = if action == "approve" { decide_approve(ctx, id) } else { decide_reject(ctx, id) };
        results.push(match r {
            Ok(v) => jx::obj(vec![("id", jx::s(id)), ("ok", jx::b(true)), ("approval", v)]),
            Err(e) => jx::obj(vec![("id", jx::s(id)), ("ok", jx::b(false)), ("status", jx::n(e.status as u64)), ("code", jx::s(&e.code)), ("detail", jx::s(&e.detail))]),
        });
    }
    Ok(Response::new(200).json(jx::obj(vec![("action", jx::s(&action)), ("results", Json::Arr(results))]).to_text()))
}

fn decide_reject(ctx: &Ctx, id: &str) -> ApiResult<Json> {
    let me = ctx.ident()?.user.name.clone();
    let a = {
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut a = load(ctx.api, id)?.ok_or_else(not_found)?;
        in_db(ctx, &a)?;
        if !may_see(ctx, &a)? {
            return Err(not_found());
        }
        expire_if_due(ctx.api, &mut a)?;
        if a.state != "pending" {
            return Err(ApiError::new(409, "approval.not_pending", format!("This approval is {}, and only a pending one is decided. Read it to see what became of it.", a.state)).with("state", jx::s(&a.state)));
        }
        a.state = "rejected".into();
        a.decided_by = Some(me.clone());
        a.decided_at = Some(audit::now_ms());
        save(ctx.api, &a)?;
        a
    };
    let by = if a.user == me { "the person" } else { "an admin in admin mode" };
    note(ctx.api, &a, "rejected", &me, &ctx.client, Outcome::Success, auth::Note::new("approval.rejected", format!("rejected by {}", by)).s("by", &by))?;
    Ok(view(&a))
}

fn fail_with(a: &mut Approval, status: u16, code: &str, detail: &str) {
    a.result = Some(jx::obj(vec![("status", jx::n(status as u64)), ("body", jx::obj(vec![("code", jx::s(code)), ("detail", jx::s(detail))]))]));
}

fn decide_approve(ctx: &Ctx, id: &str) -> ApiResult<Json> {
    let (api, ident) = (ctx.api, ctx.ident()?);
    let me = ident.user.name.clone();
    let mut a = {
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut a = load(api, id)?.ok_or_else(not_found)?;
        in_db(ctx, &a)?;
        if approval_ask(ctx, Privilege::ApprovalApprove, &a)?.is_err() {
            // Another person's approval is not found; an admin sees it but never approves it.
            return Err(if may_see(ctx, &a)? { ApiError::denied("role", "Only the person an approval is for approves it. An admin may reject it.") } else { not_found() });
        }
        expire_if_due(api, &mut a)?;
        if a.state == "expired" {
            return Err(ApiError::new(410, "approval.expired", "This approval expired. The agent asks again."));
        }
        if a.state != "pending" {
            return Err(ApiError::new(409, "approval.not_pending", format!("This approval is {} and was decided already. Read it to see what became of it.", a.state)).with("state", jx::s(&a.state)));
        }
        // The stored request must be the one that was MAC'd: nothing runs otherwise.
        if a.body_digest != digest(&a.body) || !crypto::ct_eq(mac_of(api, &a).as_bytes(), a.mac.as_bytes()) {
            a.state = "failed".into();
            a.decided_by = Some(me.clone());
            a.decided_at = Some(audit::now_ms());
            const TAMPERED: &str = "The stored request does not match its signature: it was changed after it was made, and nothing was run.";
            fail_with(&mut a, 422, "approval.tampered", TAMPERED);
            save(api, &a)?;
            note(api, &a, "failed", &me, &ctx.client, Outcome::Denied, auth::Note::new("approval.failed", "the stored request failed its MAC check; nothing ran").s("why", "mac"))?;
            return Err(ApiError::new(422, "approval.tampered", TAMPERED));
        }
        // The agent's credential must still stand: its token, the person's ai flag, the database's switch.  The token must
        // still carry the scope of this act (create, update, delete, run or deploy).
        let token_ok = api.sys.token(&a.token).ok().flatten().is_some_and(|t| !t.revoked && t.expires > audit::now_ms() && act_scope(&a).is_some_and(|s| t.has_scope(s)));
        if !token_ok {
            const GONE: &str = "The agent's token was revoked, has expired or lost the scope of this act. Nothing was run.";
            a.state = "failed".into();
            a.decided_by = Some(me.clone());
            a.decided_at = Some(audit::now_ms());
            fail_with(&mut a, 409, "approval.token_gone", GONE);
            save(api, &a)?;
            note(api, &a, "failed", &me, &ctx.client, Outcome::Denied, auth::Note::new("approval.failed", "the agent's token is gone; nothing ran").s("why", "token_gone"))?;
            return Err(ApiError::new(409, "approval.token_gone", GONE));
        }
        approval_ask(ctx, Privilege::ApprovalAgentGates, &a)??;
        a.state = "approved".into();
        a.decided_by = Some(me.clone());
        a.decided_at = Some(audit::now_ms());
        save(api, &a)?;
        a
    };
    note(api, &a, "approved", &me, &ctx.client, Outcome::Success, auth::Note::new("approval.approved", "approved by the person"))?;
    // Made once, outside the lock: the state is `approved` now, so a second approval is refused.
    let (status, text) = execute(ctx, &a);
    let ok = (200..300).contains(&status);
    let body = if text.len() > RESULT_MAX {
        jx::obj(vec![("truncated", jx::b(true)), ("bytes", jx::n(text.len() as u64))])
    } else {
        json::parse(&text).unwrap_or_else(|_| if text.is_empty() { Json::Null } else { Json::Str(text.clone()) })
    };
    a.result = Some(jx::obj(vec![("status", jx::n(status as u64)), ("body", body)]));
    a.state = if ok { "done".into() } else { "failed".into() };
    a.decided_at = Some(audit::now_ms());
    {
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        save(api, &a)?;
    }
    note(api, &a, &a.state.clone(), &me, &ctx.client, if ok { Outcome::Success } else { Outcome::Failed }, auth::Note::new("approval.executed", format!("executed: {} {} answered {}", a.method, a.path, status)).s("method", &a.method).s("path", &a.path).n("status", status as u64))?;
    Ok(view(&a))
}

/// One request made as the approving person, through the router, with the agent's limits (an
/// agent's act never decrypts, never reaches the operating system and never uses admin mode).
fn inner(ctx: &Ctx, method: &str, path: &str, headers: &[(String, String)], body: Option<&str>) -> (u16, String) {
    let mut h: Vec<(String, String)> = Vec::new();
    for name in ["cookie", CSRF_HEADER, "x-forwarded-for"] {
        if let Some(v) = ctx.req.header(name) {
            h.push((name.to_string(), v.to_string()));
        }
    }
    if body.is_some() {
        h.push(("content-type".into(), "application/json".into()));
    }
    h.extend(headers.iter().cloned());
    let r = Request { method: method.to_string(), path: path.to_string(), query: String::new(), headers: h, body: body.unwrap_or("").as_bytes().to_vec(), peer: ctx.req.peer.clone(), via_unix: ctx.req.via_unix, peer_uid: None, admin: false, client: http::ClientProbe::default() };
    let resp = ctx.api.route_internal(&r, "approval");
    let text = match resp.body {
        http::Body::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
        http::Body::Stream(_) => String::new(),
    };
    (resp.status, text)
}

fn execute(ctx: &Ctx, a: &Approval) -> (u16, String) {
    // A deploy was described against the live version it saw: if that changed, the person did not
    // read this description about the present state of things.
    if a.tool == "deploy_candidate" {
        let (st, text) = inner(ctx, "GET", &crate::mcp_tools::dbp(&a.db, "/deployments"), &[], None);
        let live = json::parse(&text).ok().and_then(|j| j.get("live").cloned());
        if st != 200 || live.as_ref() != a.guard.get("live") {
            let p = jx::obj(vec![("code", jx::s("approval.stale")), ("detail", jx::s("The live version changed after this deploy was described. Nothing was run; the agent asks again."))]);
            return (409, p.to_text());
        }
    }
    inner(ctx, &a.method, &a.path, &a.headers, if a.method == "DELETE" { None } else { Some(&a.body) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(tool: &str, etag: Json) -> Approval {
        Approval {
            id: "a1".into(),
            user: "ann".into(),
            token: "t1".into(),
            db: "shop".into(),
            tool: tool.into(),
            client: String::new(),
            method: "PUT".into(),
            path: "/api/v1/dbs/shop/files/ORDERS/records/O1".into(),
            headers: vec![],
            body: String::new(),
            body_digest: String::new(),
            description: String::new(),
            description_code: String::new(),
            description_params: Json::Null,
            guard: jx::obj(vec![("etag", etag)]),
            created: 0,
            expires: 1000,
            mac: String::new(),
            state: "pending".into(),
            decided_by: None,
            decided_at: None,
            result: None,
        }
    }

    #[test]
    fn the_scope_of_an_act_is_create_update_delete_run_or_deploy() {
        assert_eq!(act_scope(&approval("put_record", Json::Null)), Some("create"));
        assert_eq!(act_scope(&approval("put_record", jx::s("\"x\""))), Some("update"));
        assert_eq!(act_scope(&approval("delete_record", Json::Null)), Some("delete"));
        assert_eq!(act_scope(&approval("call_subroutine", Json::Null)), Some("run"));
        assert_eq!(act_scope(&approval("deploy_candidate", Json::Null)), Some("deploy"));
        assert_eq!(act_scope(&approval("nothing", Json::Null)), None);
        assert_eq!(scopes_of_tool("put_record"), &["create", "update"]);
    }

    #[test]
    fn the_view_answers_times_as_rfc_3339_strings() {
        let v = view(&approval("put_record", Json::Null));
        assert_eq!(v.str("created_at"), Some("1970-01-01T00:00:00.000Z"));
        assert_eq!(v.str("expires_at"), Some("1970-01-01T00:00:01.000Z"));
        assert_eq!(v.get("decided_at"), Some(&Json::Null));
        assert!(v.get("created").is_none() && v.get("expires").is_none());
    }
}
