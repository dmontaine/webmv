// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The v1 API (server design section 3, interface step V1): routing from one table (which also generates the
//! OpenAPI 3.1 document), authentication by session cookie or bearer token, CSRF, rate limits,
//! the permission check of every endpoint, and the handlers.

mod adminprivs;
mod agent_writes;
mod ai;
mod ai_client;
mod ai_wire;
mod approvals;
mod apps;
mod audience;
mod backups;
mod bulk;
pub mod capacity;
mod dbadmin;
mod dbs;
mod err;
pub mod heavy;
mod system;
mod files;
mod i18n_assets;
mod mcp;
mod mcp_tools;
mod batch;
mod changes;
mod cors;
pub mod doormap;
mod doorway;
mod exports;
mod facts;
mod idempotency;
mod operations;
mod ops;
mod oauth;
mod oauth_admin;
mod oauth_device;
mod oauth_flow;
mod oauth_refresh;
mod oauth_token;
mod oauth_util;
mod openapi;
mod paging;
mod progs;
mod project;
mod queries;
mod recshape;
mod records;
mod refused;
mod registry;
mod reports;
mod rights;
mod route_codes;
mod routes;
mod say;
mod sessions;
mod settings;
mod signin;
mod stepup;
mod strict;
mod table;
mod users;

/// True when this build has the test seams compiled in (the `test-hooks` feature, or api's own tests): such a `wmv` is not the shipped one.
pub const TEST_HOOKS: bool = cfg!(any(test, feature = "test-hooks")) || auth::TEST_HOOKS;

pub use dbs::{etag, DbHandle, FileInfo, Glass, MASK};
pub use progs::{run_job_now, tick_jobs, tick_jobs_at};
pub use system::{current_api, with_current_api};
pub use openapi::document as openapi_document;
pub use openapi::{curation_problems, curation_problems_of, path_param_description, routes_markdown, snake_case, AGENT_CALLABLE};
pub use err::{ApiError, ApiResult};
#[cfg(debug_assertions)]
pub use oauth_refresh::TEST_REFRESH_DELAY_MS;
pub use agent_writes::write_tool_names;
pub use mcp::{FIXED_TOOLS, PROTOCOL_VERSION, TOOL_NAMES};
pub use registry::{Problem, ALSO, PROBLEMS, REASONS};
pub use routes::{scope_of, scope_of_request, Access, Route, AGENT_ROUTES, ROUTES};
pub use sessions::{ApiSession, Mfa, Pending};

use auth::authz::{decide, Denied, Object, Privilege, Subject};
use auth::jx::{self, Get};
use auth::{Level, Principal, System, Token, User};
use dbs::Databases;
use http::{Request, Response};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use text::json::{self, Json};

/// The cookie that carries a console session.
pub const COOKIE: &str = "__Host-wmv";
/// The header that carries the CSRF token of a cookie session.
pub const CSRF_HEADER: &str = "x-csrf-token";

#[derive(Clone)]
pub struct Config {
    /// Sign-in attempts per minute per client address.
    pub signin_per_min: u32,
    /// Requests per minute per signed-in principal.
    pub api_per_min: u32,
    /// Requests per minute per client address (signed in or not).
    pub addr_per_min: u32,
    /// How long a lock request may wait when the caller does not say (milliseconds).
    pub lock_wait_default_ms: u64,
    /// The longest a lock request may wait.
    pub lock_wait_max_ms: u64,
    /// Seconds between keep-alive comments on an event stream.
    pub sse_ping: Duration,
    /// Largest record accepted (the design's 64 MB).
    pub max_record: usize,
    /// Where the JSON log lines go (None: nowhere).
    pub log: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// The executable that answers `os-helper` (the `wmv` binary). None: no program reaches the
    /// operating system, whatever was approved.
    pub os_helper: Option<std::path::PathBuf>,
    /// The longest a program run by the API may take, in milliseconds (a request may only lower it).
    pub run_time_ms: u64,
    /// The most output a program run by the API may print, in bytes (a request may only lower it).
    pub run_output_bytes: usize,
    /// Checks of program text (`/basic/check`) per minute per person: an editor checks as the
    /// person types, so it has its own allowance.
    pub basic_check_per_min: u32,
    /// Requests to `/mcp` per minute per API token (each tool call is also an API request of the
    /// token's and counts against `api_per_min`).
    pub mcp_per_min: u32,
    /// The bytes of request bodies over 1 MiB in memory at once: the server's own (`http::Limits::bodies`), which the API sets from the machine
    /// and reports (self-configuration 2b names rows 112, 123).  The default bounds nothing.
    pub bodies: Arc<http::BodyAllowance>,
    /// The streams open now: the server's own (`http::Limits::streams`); a route that answers a stream is refused before it does any work
    /// when they are full (names rows 130, 131).
    pub streams: Arc<http::StreamGate>,
    /// A directory of interface catalogs (`<lang>.json`) served beside the built-in English one, so an
    /// operator adds a language without rebuilding (None: English only).
    pub i18n_dir: Option<std::path::PathBuf>,
    /// A hook the tests use to act at a named moment of a long operation ("bulk.before_write").
    /// Not in a release build: it exists only with the `test-hooks` feature (the test crates).
    #[cfg(any(test, feature = "test-hooks"))]
    pub test_hook: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// How long a bulk plan token lives, in milliseconds (the tests shorten it).  Not in a
    /// release build: a plan lives 15 minutes (`BULK_PLAN_MS`).
    #[cfg(any(test, feature = "test-hooks"))]
    pub bulk_plan_ms: u64,
    /// How long a heavy request waits for a slot, in milliseconds (the tests shorten it).  Not in a release build: it waits
    /// `run.wait_seconds` (60).
    #[cfg(any(test, feature = "test-hooks"))]
    pub heavy_wait_ms: u64,
    /// How many records a file holds before a scan of it is a large query (the tests lower it).  Not in a release build: 100,000
    /// (`query.large_records`).
    #[cfg(any(test, feature = "test-hooks"))]
    pub large_records: usize,
    /// How long an agent's pending approval lives, in milliseconds (the tests shorten it). Not in
    /// a release build: an approval lives 15 minutes (`approvals::APPROVAL_MS`).
    #[cfg(any(test, feature = "test-hooks"))]
    pub approval_ms: u64,
}

/// How long a bulk plan token lives: 15 minutes.
pub const BULK_PLAN_MS: u64 = limits::BULK_PLAN_SECS * 1000;

impl Default for Config {
    fn default() -> Config {
        Config {
            signin_per_min: limits::SIGNIN_PER_MIN,
            api_per_min: limits::API_PER_MIN,
            addr_per_min: limits::ADDRESS_PER_MIN,
            lock_wait_default_ms: limits::LOCK_WAIT_DEFAULT_MS,
            lock_wait_max_ms: limits::LOCK_WAIT_MAX_MS,
            sse_ping: Duration::from_secs(15),
            max_record: limits::BODY_BYTES as usize,
            log: None,
            os_helper: None,
            run_time_ms: limits::RUN_SECONDS * 1000,
            run_output_bytes: limits::RUN_OUTPUT_BYTES,
            basic_check_per_min: limits::BASIC_CHECK_PER_MIN,
            mcp_per_min: limits::MCP_PER_MIN,
            bodies: http::BodyAllowance::unlimited(),
            streams: http::StreamGate::new(limits::HTTP_STREAMS),
            i18n_dir: None,
            #[cfg(any(test, feature = "test-hooks"))]
            test_hook: None,
            #[cfg(any(test, feature = "test-hooks"))]
            bulk_plan_ms: BULK_PLAN_MS,
            #[cfg(any(test, feature = "test-hooks"))]
            heavy_wait_ms: limits::RUN_WAIT_SECS * 1000,
            #[cfg(any(test, feature = "test-hooks"))]
            large_records: limits::QUERY_LARGE_RECORDS,
            #[cfg(any(test, feature = "test-hooks"))]
            approval_ms: approvals::APPROVAL_MS,
        }
    }
}

struct Rate {
    map: Mutex<HashMap<String, (u64, u32)>>,
}

/// What the rate limit said about one request: the policy (`q`, per `w` seconds) and what is left of this window (`r`, and `t` seconds
/// until it starts again): the `RateLimit-Policy` and `RateLimit` headers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RateInfo {
    pub quota: u32,
    pub remaining: u32,
    pub reset_seconds: u64,
}

impl RateInfo {
    pub(crate) fn headers(&self, resp: Response) -> Response {
        resp.header("RateLimit-Policy", &format!("\"default\";q={};w=60", self.quota)).header("RateLimit", &format!("\"default\";r={};t={}", self.remaining, self.reset_seconds))
    }
}

impl Rate {
    /// Counts one request against `key`; false once the minute's allowance is used up.
    fn allow(&self, key: &str, per_min: u32, now: u64) -> bool {
        self.check(key, per_min, now).0
    }

    /// As `allow`, and what is left of the window.
    fn check(&self, key: &str, per_min: u32, now: u64) -> (bool, RateInfo) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 20_000 {
            m.retain(|_, (start, _)| now.saturating_sub(*start) < 60_000);
        }
        let e = m.entry(key.to_string()).or_insert((now, 0));
        if now.saturating_sub(e.0) >= 60_000 {
            *e = (now, 0);
        }
        e.1 += 1;
        let reset = (60_000u64.saturating_sub(now.saturating_sub(e.0))).div_ceil(1000);
        (e.1 <= per_min, RateInfo { quota: per_min, remaining: per_min.saturating_sub(e.1), reset_seconds: reset })
    }
}

pub struct Api {
    pub sys: Arc<System>,
    pub dbs: Databases,
    pub sessions: sessions::Registry,
    pub cfg: Config,
    /// The data directory: where no program may ever be approved to reach.
    pub dir: std::path::PathBuf,
    /// The held results of the tables (sorted, filtered lists kept for `offset` access).
    pub(crate) tables: table::Held,
    /// The cells held for paging, query results and tables together, all databases (self-configuration 2b names rows 113, 124).
    pub held: Arc<query::HeldBudget>,
    rate: Rate,
    shutdown: AtomicBool,
    /// False while the server is starting (or held for maintenance): `GET /health/ready` answers 503.
    ready: AtomicBool,
    /// This object, for the work that outlives a request (an operation runs on its own thread).
    me: std::sync::Weak<Api>,
    /// The operations asked for with `Prefer: respond-async` (operations.rs).
    pub(crate) operations: operations::Registry,
    /// The `Idempotency-Key`s being worked on now.
    pub(crate) idem: Arc<idempotency::InFlight>,
    /// The refresh pairs of the last 30 seconds, in memory only (oauth_refresh.rs).
    pub(crate) oauth_grace: oauth_refresh::Grace,
    /// The slots of heavy work (heavy.rs) and what the machine is, read at start and again every few seconds (system.rs).
    pub heavy: Arc<heavy::Heavy>,
    pub(crate) cap: Mutex<system::Cap>,
}

/// Who the request is from.
pub struct Ident {
    pub user: User,
    pub token: Option<Token>,
    pub session: Arc<ApiSession>,
    /// The cookie's session id (for sign-out); None for a token.
    pub cookie_id: Option<String>,
    /// When admin mode ends (ms), if this request's session is in it: a cookie session of a
    /// person who holds the admin role, within the window. Never for a token.
    pub elevated_until: Option<u64>,
}

impl Ident {
    pub fn elevated(&self) -> bool {
        self.elevated_until.is_some()
    }

    /// Ok when this request is an admin's, in admin mode: `auth.forbidden` for a token or a
    /// person without the admin role, `auth.elevation_required` for an admin not in admin mode.
    pub fn require_admin(&self, what: &str) -> ApiResult<()> {
        self.require_privilege(auth::AdminNeed::All, what)
    }

    /// As `require_admin`, asking the admin privilege `need` (authz-b1: the door map, W1): a person with no privilege, or a token, is
    /// refused as before (reason `role`), one not in admin mode likewise, one who holds some privileges but not this one: reason
    /// `privilege` naming it.
    pub fn require_privilege(&self, need: auth::AdminNeed, what: &str) -> ApiResult<()> {
        let subject = Subject::request(auth::authz::Door::Api, &self.user, self.token.as_ref(), self.elevated());
        decide(&subject, Privilege::SystemAdmin, &Object::db("").admin(need), &auth::authz::NoFacts).map_err(|d| {
            // (the handler's own sentence for a token or a person without the role, and the short sentence for admin mode)
            let text = match d.reason {
                Some("role") => if what.is_empty() { "This needs the admin role." } else { what }.to_string(),
                Some("privilege") => d.detail.clone(),
                _ => "This is administration. Enter admin mode first with POST /api/v1/system/session/elevate.".to_string(),
            };
            ApiError::from(d.says(text))
        })
    }

    /// True when this request is in admin mode (a cookie session at the API door) of a person who administers `db` (authz-b2).
    pub fn db_admin_of(&self, db: &str) -> bool {
        Subject::request(request_door(false), &self.user, self.token.as_ref(), self.elevated()).db_admin_of(db)
    }

    /// True when this request is in admin mode of a person who administers some database.
    pub fn db_admin_any(&self) -> bool {
        self.user.db_admin.iter().any(|d| self.db_admin_of(d))
    }

    /// True when this request is in admin mode and holds `need` (a question, not a refusal).
    pub fn holds(&self, need: auth::AdminNeed) -> bool {
        self.require_privilege(need, "").is_ok()
    }
}

/// Everything a handler needs about one request.
pub struct Ctx<'a> {
    pub api: &'a Api,
    pub req: &'a Request,
    pub params: Vec<(String, String)>,
    pub ident: Option<Ident>,
    pub db: Option<Arc<DbHandle>>,
    pub p: Option<Principal>,
    pub file: Option<FileInfo>,
    pub client: String,
    /// The request's id (`X-Request-Id`, the problem's `instance`, the log line's `request_id`).
    pub req_id: String,
    /// True for a request the MCP server made on behalf of its caller (never set from anything a
    /// client sends): `decrypt` and `os` grants do not apply to it, and it writes nothing.
    pub mcp: bool,
    /// What the per-person rate limit said about this request (set when the caller was found).
    pub(crate) rate: Option<RateInfo>,
    /// Set when the request runs as an operation: its progress and its cancel flag.
    pub(crate) op: Option<Arc<operations::Handle>>,
}

impl Ctx<'_> {
    /// True when the operation this request runs as was cancelled: work with a safe point between its steps stops there.
    pub fn cancelled(&self) -> bool {
        self.op.as_ref().is_some_and(|h| h.cancelled())
    }

    /// The operation's total, when the work knows it.
    pub fn op_total(&self, n: u64) {
        if let Some(h) = &self.op {
            h.set_total(n);
        }
    }

    /// One more unit of the operation's work done.
    pub fn op_step(&self) {
        if let Some(h) = &self.op {
            h.step();
        }
    }

    pub fn param(&self, name: &str) -> &str {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    pub fn ident(&self) -> ApiResult<&Ident> {
        self.ident.as_ref().ok_or_else(|| ApiError::new(401, "auth.required", "You are not signed in. Sign in first."))
    }

    pub fn principal(&self) -> ApiResult<&Principal> {
        self.p.as_ref().ok_or_else(|| ApiError::internal("no principal"))
    }

    /// The door this request came through: the agent door for what the MCP server asks on a person's behalf, the API for the rest.  The
    /// one derivation (B2): a handler never names a `Door` itself.
    pub(crate) fn door(&self) -> auth::authz::Door {
        request_door(self.mcp)
    }

    /// The handler's subject: the principal the door built, at the door the request came through (authz-0b, B2).
    pub(crate) fn subject(&self) -> ApiResult<Subject<'_>> {
        Ok(Subject::of_principal(self.door(), self.principal()?))
    }

    /// Ok when the caller is a session, or a token that carries `scope` (`create`, `update`, `delete`, `run`, `deploy`, `read`).
    /// The route-level check covers a route's own scope; a handler that does several kinds of work asks for each.
    pub fn require_scope(&self, scope: &str) -> ApiResult<()> {
        match self.ident.as_ref() {
            Some(i) if i.token.is_some() => {
                let subject = Subject::request(self.door(), &i.user, i.token.as_ref(), false);
                decide(&subject, Privilege::TokenScope, &Object::db("").scope(scope), &auth::authz::NoFacts)?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `?view=raw`: show the stored digits of dates, times and datetimes, not their ISO form.
    /// Any other value of `view` is refused (`iso`, the default, may be named).
    pub fn raw_view(&self) -> ApiResult<bool> {
        match self.req.query_param("view").as_deref() {
            None | Some("iso") => Ok(false),
            Some("raw") => Ok(true),
            Some(other) => Err(ApiError::bad(format!("The view must be iso (the default) or raw, not {:?}. Send one of those.", other))),
        }
    }

    pub fn dbh(&self) -> ApiResult<&Arc<DbHandle>> {
        self.db.as_ref().ok_or_else(|| ApiError::internal("no database"))
    }

    pub fn file(&self) -> ApiResult<&FileInfo> {
        self.file.as_ref().ok_or_else(|| ApiError::internal("no file"))
    }

    /// The JSON body: UTF-8, `application/json`, an object.
    pub fn json_body(&self) -> ApiResult<Json> {
        let ct = self.req.header("content-type").unwrap_or("");
        if !ct.to_ascii_lowercase().starts_with("application/json") {
            return Err(ApiError::new(415, "request.unsupported_media_type", "The body must be application/json. Send it with that content type."));
        }
        let text = std::str::from_utf8(&self.req.body).map_err(|_| ApiError::bad("The body is not valid UTF-8. Send the body as UTF-8 text."))?;
        let j = json::parse(text).map_err(|e| ApiError::bad(format!("The body is not valid JSON: {}. Correct it and send it again.", e)))?;
        match j {
            Json::Obj(_) => {
                // a member that was renamed in V1 is refused naming its new name, whichever route it is sent to
                err::refuse_old_members(&j, &[("tier", "role"), ("tiers", "roles")])?;
                Ok(j)
            }
            _ => Err(ApiError::bad("The body must be a JSON object. Send an object in braces.")),
        }
    }

    /// The JSON body, or an empty object when there is none.
    pub fn json_body_or_empty(&self) -> ApiResult<Json> {
        if self.req.body.is_empty() {
            Ok(Json::Obj(Vec::new()))
        } else {
            self.json_body()
        }
    }
}

fn cookie_value<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.header("cookie")?.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
}

/// A new request id: `req_` and 16 hex digits.  Unique for the life of the process (a counter mixed with the clock and the
/// process), not a secret: it names a request in the log and in the problem the caller got.
pub fn new_request_id() -> String {
    http::new_request_id()
}

/// The client's address: the peer's, or, behind the reverse proxy on the Unix socket, the last
/// address in `X-Forwarded-For` (the one the proxy appended).
pub fn client_addr(req: &Request) -> String {
    if req.via_unix {
        if let Some(x) = req.header("x-forwarded-for") {
            if let Some(last) = x.split(',').next_back() {
                let l = last.trim();
                if !l.is_empty() && l.len() <= 64 && l.bytes().all(|b| b.is_ascii_hexdigit() || b == b'.' || b == b':') {
                    return l.to_string();
                }
            }
        }
    }
    req.peer.clone()
}

pub fn clear_cookie() -> String {
    format!("{}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0", COOKIE)
}

/// What a route asks of the caller in one database.
#[derive(Clone, Copy)]
enum Need {
    Role(Level),
    File(auth::Right),
    RawRead,
    Promote,
}

impl Api {
    /// `_master` is kept for the callers' sake: the databases are opened through `sys`, which holds the key.
    pub fn new(sys: Arc<System>, dir: &std::path::Path, _master: crypto::SecretKey, cfg: Config) -> Arc<Api> {
        let held = query::HeldBudget::new(limits::HELD_RESULT_CELLS as u64);
        let dbs = Databases::new(dir, sys.clone(), held.clone());
        #[cfg(any(test, feature = "test-hooks"))]
        dbs.set_large_records(cfg.large_records);
        // the session times are the settings' effective values (R8), from the first request on
        let sessions = sessions::Registry::new(Duration::from_secs(sys.system_num("session_idle_seconds")), Duration::from_secs(sys.system_num("session_absolute_seconds")));
        let api = Arc::new_cyclic(|me| Api {
            sys,
            dbs,
            sessions,
            cfg,
            dir: dir.to_path_buf(),
            tables: table::Held::with_budget(held.clone()),
            held,
            rate: Rate { map: Mutex::new(HashMap::new()) },
            shutdown: AtomicBool::new(false),
            ready: AtomicBool::new(true),
            me: me.clone(),
            operations: operations::Registry::default(),
            idem: Arc::new(idempotency::InFlight::default()),
            oauth_grace: oauth_refresh::Grace::default(),
            heavy: Arc::new(heavy::Heavy::new()),
            cap: Mutex::new(system::Cap::new(dir)),
        });
        // finished operations come back after a restart; one that was running when the server stopped is failed (operation.interrupted)
        api.operations.restore(&api);
        system::install(&api);
        api
    }

    /// Says whether the server answers `GET /health/ready` with 200: false while it starts or is held for maintenance.
    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst) && !self.is_shutdown()
    }

    pub fn now() -> u64 {
        http::timefmt::now_ms()
    }

    pub fn log(&self, level: &str, msg: &str, fields: Vec<(&str, Json)>) {
        if let Some(f) = &self.cfg.log {
            let mut items = vec![("ts", jx::s(&http::timefmt::iso8601(Api::now()))), ("level", jx::s(level)), ("msg", jx::s(msg))];
            items.extend(fields);
            f(&jx::obj(items).to_text());
        }
    }

    /// Ends every session (every lock is released) and stops the reaper.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.sessions.end_all(None);
        self.audit_admin_mode_ends();
    }

    /// Writes the audit entries owed for admin mode that ended without anyone leaving it.
    fn audit_admin_mode_ends(&self) {
        for (user, client, what) in self.sessions.admin_mode_ended(Api::now()) {
            let how = if what == "expired" { "expired" } else { "session_ended" };
            let _ = self.sys.audit_note(&user, &client, journal::audit::Action::SignIn, journal::audit::Outcome::Success, &user, &auth::Note::new("elevate.ended", format!("elevated: admin mode {}", what)).s("how", how));
        }
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    /// Starts the thread that ends expired sessions (releasing their locks); it stops with `shutdown`.
    pub fn start_reaper(self: &Arc<Api>) -> std::thread::JoinHandle<()> {
        let api = self.clone();
        std::thread::spawn(move || {
            let mut ticks = 0u32;
            while !api.is_shutdown() {
                std::thread::sleep(Duration::from_millis(100));
                api.sessions.reap(Api::now());
                api.audit_admin_mode_ends();
                // Pending approvals whose time is up expire (and are audited) within a few seconds.
                ticks = ticks.wrapping_add(1);
                if ticks % 20 == 0 {
                    approvals::sweep(&api);
                }
                // the machine is read again every few seconds: the heavy slots follow a change of the CPUs, the memory or a pin
                if ticks % 50 == 0 {
                    api.refresh_capacity();
                }
                // the kept answers of Idempotency-Keys and the finished operations are dropped when their time is over (every ten minutes)
                if ticks % 6000 == 0 {
                    idempotency::sweep(&api);
                    api.operations.sweep(&api, Api::now());
                    // codes, device codes and refresh tokens whose time is over
                    let _ = api.sys.oauth_sweep();
                }
            }
        })
    }

    /// Publishes the head of every audit journal (count and hash) to the log: the record
    /// outside the file set that makes cutting the newest entries visible (storage design 7a.6).
    pub fn publish_audit_heads(&self, why: &str) {
        let mut heads: Vec<(String, u64, [u8; 32])> = Vec::new();
        let (n, h) = self.sys.journals().audit.head();
        heads.push((auth::SYSTEM_NAME.to_string(), n, h));
        if why == "stop" {
            // DF-20 W3a: the stop publishes the heads of the databases already open - it lists no directory (which may be gone)
            // a handle whose files a restore's swap replaced is stale (the map is pruned only in `get`): its head is not the database's.
            // Rule chosen (E-1 option b): stale = `!is_current()` while the database's own data file still stands at its path.  A data
            // file that is GONE (the directory was removed) is not stale - the handle still holds the database's last head, and that is
            // what the stop must publish.  (Not "a lock file stands there": that rests on the swap always leaving one, unproved.)
            for d in self.dbs.opened() {
                if !d.db.is_current() && d.db.paths().data.exists() {
                    self.log("warn", "audit head not published", vec![("why", jx::s(why)), ("database", jx::s(&d.name)), ("reason", jx::s("its files were replaced since it was opened, so no stop head is published for it"))]);
                    continue;
                }
                let (n, h) = d.db.journals().audit.head();
                heads.push((d.name.clone(), n, h));
            }
            heads[1..].sort_by(|a, b| a.0.cmp(&b.0));
        } else {
            for name in self.dbs.names() {
                if let Ok(Some(d)) = self.dbs.get(&name) {
                    let (n, h) = d.db.journals().audit.head();
                    heads.push((name, n, h));
                }
            }
        }
        for (name, n, h) in heads {
            self.log("info", "audit head", vec![("why", jx::s(why)), ("database", jx::s(&name)), ("entries", jx::n(n)), ("hash", jx::s(&crypto::to_hex(&h)))]);
        }
    }

    /// One request of the caller, made by the MCP server: through the same routing, rate limits,
    /// authentication, scopes, permission checks and audit as a request from outside (the
    /// Authorization header is the caller's own), with `Ctx::mcp` set.
    pub(crate) fn route_as_mcp(&self, req: &Request) -> Response {
        self.route_internal(req, "mcp")
    }

    /// As `route_as_mcp`, for a request the server makes for an agent's act once the person has
    /// approved it (the person's own cookie session, the agent's limits): `via` names which.
    pub(crate) fn route_internal(&self, req: &Request, via: &'static str) -> Response {
        let t0 = Instant::now();
        let (mut who, mut route_id) = (None, "-");
        let req_id = new_request_id();
        let mut rl = None;
        let resp = match self.handle_request(req, &req_id, &mut who, &mut route_id, true, &mut rl, None) {
            Ok(r) => r,
            Err(e) => e.into_response_for(&req_id),
        }
        .header("X-Request-Id", &req_id);
        let resp = match rl {
            Some(ri) => ri.headers(resp),
            None => resp,
        };
        let mut fields = vec![
            ("request_id", jx::s(&req_id)),
            ("method", jx::s(&req.method)),
            ("path", jx::s(&req.path)),
            ("route", jx::s(route_id)),
            ("status", jx::n(resp.status as u64)),
            ("ms", jx::n(t0.elapsed().as_millis() as u64)),
            ("client", jx::s(&client_addr(req))),
            ("user", who.as_deref().map_or(Json::Null, jx::s)),
            ("via", jx::s(via)),
        ];
        if let Some(d) = err::server_error_detail(&resp) {
            fields.push(("detail", jx::s(&d)));
        }
        self.log(if resp.status >= 500 { "error" } else { "info" }, "request", fields);
        resp
    }

    /// The request of an operation, made again on its own thread as the same caller (not as an agent): the answer is the operation's.
    pub(crate) fn route_background(&self, req: &Request, op: Arc<operations::Handle>) -> Response {
        let t0 = Instant::now();
        let (mut who, mut route_id) = (None, "-");
        let req_id = new_request_id();
        let mut rl = None;
        let resp = match self.handle_request(req, &req_id, &mut who, &mut route_id, false, &mut rl, Some(op)) {
            Ok(r) => r,
            Err(e) => e.into_response_for(&req_id),
        };
        let mut fields = vec![
            ("request_id", jx::s(&req_id)),
            ("method", jx::s(&req.method)),
            ("path", jx::s(&req.path)),
            ("route", jx::s(route_id)),
            ("status", jx::n(resp.status as u64)),
            ("ms", jx::n(t0.elapsed().as_millis() as u64)),
            ("client", jx::s(&client_addr(req))),
            ("user", who.as_deref().map_or(Json::Null, jx::s)),
            ("via", jx::s("operation")),
        ];
        if let Some(d) = err::server_error_detail(&resp) {
            fields.push(("detail", jx::s(&d)));
        }
        self.log(if resp.status >= 500 { "error" } else { "info" }, "request", fields);
        resp
    }

    fn handle_request(&self, req: &Request, req_id: &str, who: &mut Option<String>, route_id: &mut &'static str, mcp: bool, rl: &mut Option<RateInfo>, op: Option<Arc<operations::Handle>>) -> ApiResult<Response> {
        let client = client_addr(req);
        let (route, params) = routes::find(&req.method, &req.path)?;
        *route_id = route.id;
        if !self.rate.allow(&format!("addr:{}", client), self.cfg.addr_per_min, Api::now()) {
            return Err(ApiError::new(429, "rate.limited", "There were too many requests from this address. Wait for the time in Retry-After and try again.").header("Retry-After", "60"));
        }
        let mut ctx = Ctx { api: self, req, params, ident: None, db: None, p: None, file: None, client, req_id: req_id.to_string(), mcp, rate: None, op };
        let authorised = self.authorise(&mut ctx, route);
        // files swapped under the authorisation itself (the catalog read met a closed handle): 409 `backup.busy`, not a refusal, no audit entry
        let authorised = match (authorised, &ctx.db) {
            (Err(e), Some(h)) => Err(err::busy_if_replaced(e, || h.replaced_busy())),
            (other, _) => other,
        };
        *rl = ctx.rate;
        // the one rule for every JSON body: a member the route does not take is refused, naming it, before anything is done
        let authorised = authorised.and_then(|_| strict::check_body(route, req));
        // a refused write of a record leaves its entry in the audit trail, whatever the reason and wherever it was refused
        if let Err(e) = &authorised {
            refused::note_route(&ctx, route, e);
            refused::note_rights(&ctx, route, e);
        }
        authorised?;
        // who this request is from, for the heavy slots (a computed field marked heavy asks for one deep inside a read)
        let _who = ctx.ident.as_ref().map(|i| heavy::set_current(&system::principal_key(i), heavy::Class::Person));
        // and whether its client is still there (a request waiting for a slot whose client went away never runs)
        let _client = heavy::set_client(req.client.shared());
        let _gate = self.me.upgrade().map(|api| catalog::computed::set_gate(Arc::new(move || api.heavy_slot_for_request().map(|s| Box::new(s) as Box<dyn std::any::Any>).map_err(|e| format!("server.busy: {}", e.detail)))));
        // a large query (a scan of more than 100,000 records) takes a slot of its own for as long as it runs (self-configuration 2b names rows 133-135);
        // work already inside a slot (a program run, a job) shares it
        let _scan = self.me.upgrade().map(|api| {
            catalog::computed::set_scan_gate(Arc::new(move || {
                let slot = api.heavy_slot_for_request().map_err(|e| e.detail.replace(" Nothing was done: try again in a few seconds.", ""))?;
                if slot.own() {
                    api.heavy.note_large_query();
                }
                Ok(Box::new(slot) as Box<dyn std::any::Any>)
            }))
        });
        // phase 1 of a rekey of this database: a write is refused for the seconds the copy takes (reads continue)
        if let Some(h) = &ctx.db {
            // (a read of a sensitive file writes an audit entry, so it is refused too)
            let writes = !matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS") || ctx.file.as_ref().is_some_and(|f| f.sensitive);
            if writes && db::rekey::is_held(&h.db) {
                return Err(h.rekey_busy());
            }
        }
        *who = ctx.ident.as_ref().map(|i| i.user.name.clone());
        // a replay of a request with an Idempotency-Key answers the first answer; Prefer: respond-async starts an operation
        let pending = match idempotency::begin(&ctx, route)? {
            idempotency::Step::Replay(r) => return Ok(r),
            idempotency::Step::Go(p) => p,
        };
        let _ = record::enc::take_retired();
        let _ = db::rekey::take_busy_read();
        let mut result = match operations::maybe_start(&mut ctx, route) {
            Ok(Some(r)) => Ok(r),
            Ok(None) => (route.handler)(&mut ctx),
            Err(e) => Err(e),
        };
        // a read that would have written an audit entry while the files of a rekey are rebuilt is refused, not left waiting
        if db::rekey::take_busy_read() {
            if let Some(h) = &ctx.db {
                result = Err(h.rekey_busy());
            }
        }
        // a request that was in flight when the files under it were swapped (a rekey's phase 1, a restore) met a closed handle: it did not
        // commit, and the answer is the one every request of that moment gets - `409 backup.busy`, try again - never a 500
        if let (Err(e), Some(h)) = (&result, &ctx.db) {
            if err::met_replaced_files(e) {
                result = Err(h.replaced_busy());
            }
        }
        // a read that met a value of a retired generation answers `key.generation_retired` (row 30), never the masked value
        if let Some(g) = record::enc::take_retired() {
            if matches!(req.method.as_str(), "GET" | "HEAD" | "POST") {
                let date = ctx.db.as_ref().map_or_else(|| "an unrecorded date".to_string(), |h| db::rekey::retired_on(&h.db, g));
                result = Err(ApiError::new(500, "key.generation_retired", format!("The value is of generation {}, retired on {}: the server holds no key for it. Restore it from a backup made since, or ask an administrator.", g, date)));
            }
        }
        if let Err(e) = &result {
            refused::note_route(&ctx, route, e);
            refused::note_rights(&ctx, route, e);
        }
        match pending {
            None => result,
            Some(p) => {
                let resp = match result {
                    Ok(r) => r,
                    Err(e) => e.into_response_for(req_id),
                };
                Ok(idempotency::finish(&ctx, p, resp))
            }
        }
    }

    /// Finds who is calling and checks the route's access rule.
    fn authorise(&self, ctx: &mut Ctx, route: &Route) -> ApiResult<()> {
        let now = Api::now();
        match route.access {
            Access::Public => return Ok(()),
            Access::Anonymous => {
                if !self.rate.allow(&format!("signin:{}", ctx.client), self.cfg.signin_per_min, now) {
                    return Err(ApiError::new(429, "rate.limited", "There were too many sign-in attempts from this address. Wait for the time in Retry-After and try again.").header("Retry-After", "60"));
                }
                return Ok(());
            }
            _ => {}
        }
        let req = ctx.req;
        let ident = if let Some(h) = req.header("authorization") {
            let Some(tok) = h.strip_prefix("Bearer ").or_else(|| h.strip_prefix("bearer ")) else {
                return Err(ApiError::new(401, "auth.token_invalid", "The Authorization header must be: Bearer <token>. Send it in that form.").header("WWW-Authenticate", "Bearer"));
            };
            let invalid = || ApiError::new(401, "auth.token_invalid", "The token is not valid, was revoked or has expired. Make a new token.").header("WWW-Authenticate", "Bearer");
            let mut t = self.sys.token_from_text(tok.trim()).ok_or_else(invalid)?;
            let u = self.sys.user(&t.user)?.ok_or_else(invalid)?;
            if t.oauth.is_some() {
                // An app's token: its audience, its database, the gates and the person's standing now (oauth.rs).  The automatic
                // lock-out after wrong passwords touches nothing of it.
                let route_db = ctx.params.iter().find(|(k, _)| k == "db").map(|(_, v)| v.as_str());
                t.scopes = oauth::gate_of(self, &t, &u, oauth::Door::Api, route_db, route.id, &req.path, ctx.mcp)?;
            } else {
                let gate = || decide(&Subject::request(request_door(ctx.mcp), &u, Some(&t), false), Privilege::TokenGate, &Object::db(&t.db), &facts::Facts::new(self));
                if matches!(u.state, auth::State::Locked | auth::State::Removed) || u.locked_until > now {
                    self.sessions.remove_token(&t.id);
                    // A service user disabled with its owner says so; a locked person's token is just not valid.
                    if let (true, Err(d)) = (u.service, gate()) {
                        return Err(d.into());
                    }
                    return Err(invalid());
                }
                // The API gates: the user's api flag and the database's api_enabled switch, at every request.
                gate()?;
            }
            let session = self.sessions.for_token(&t.id, || ApiSession::new(&u.name, Some(&t.id), &ctx.client, now, Pending::none()));
            if !session.alive() {
                return Err(invalid());
            }
            let ident = Ident { user: u, token: Some(t), session, cookie_id: None, elevated_until: None };
            debug_assert!(ident.token.is_some() != ident.cookie_id.is_some(), "an identity is a token or a cookie, exactly one");
            ident
        } else if let Some(id) = cookie_value(req, COOKIE) {
            let Some(session) = self.sessions.find(id, now) else {
                return Err(ApiError::new(401, "auth.required", "The session has ended. Sign in again.").header("Set-Cookie", &clear_cookie()));
            };
            let Some(u) = self.sys.user(&session.user)? else {
                self.sessions.remove(id);
                return Err(ApiError::new(401, "auth.required", "The session has ended. Sign in again."));
            };
            if matches!(u.state, auth::State::Locked | auth::State::Removed) || u.locked_until > now {
                self.sessions.remove(id);
                return Err(ApiError::new(401, "auth.required", "The session has ended. Sign in again."));
            }
            let unsafe_method = !matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS");
            if unsafe_method {
                let sent = req.header(CSRF_HEADER).unwrap_or("");
                if !crypto::ct_eq(sent.as_bytes(), session.csrf.as_bytes()) {
                    return Err(ApiError::new(403, "auth.csrf", "A state-changing request in a session needs the X-CSRF-Token header of the session. Send the session's token."));
                }
            }
            if route.access != Access::Pending {
                let p = session.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if p.change_password {
                    return Err(ApiError::new(401, "auth.password_change_required", "The password must be changed first. Send the new one to POST /api/v1/system/session/password."));
                }
                match p.mfa {
                    Mfa::Code => return Err(ApiError::new(401, "auth.mfa_required", "The second factor is needed first. Send the code to POST /api/v1/system/session/totp.")),
                    Mfa::Enrol(_) => return Err(ApiError::new(401, "auth.mfa_enrol_required", "The admin role needs a second factor. Enrol one with POST /api/v1/system/session/totp.")),
                    Mfa::None => {}
                }
                if p.admin_password {
                    return Err(ApiError::new(401, "auth.admin_password_required", "The admin password must be set first: POST /api/v1/system/session/admin-password."));
                }
            }
            // An agent's act never carries admin mode, whoever approved it.
            let elevated_until = if ctx.mcp { None } else { session.elevated_until(now, &u) };
            let ident = Ident { user: u, token: None, session, cookie_id: Some(id.to_string()), elevated_until };
            debug_assert!(ident.token.is_some() != ident.cookie_id.is_some(), "an identity is a token or a cookie, exactly one");
            ident
        } else {
            return Err(ApiError::new(401, "auth.required", "Sign in with POST /api/v1/system/session, or send a bearer token.").header("WWW-Authenticate", "Bearer"));
        };
        // polling the usage page renews neither the idle time of the session nor (being a read of figures) anything else of it
        if route.id != "systemUsage" {
            ident.session.touch(now);
        }
        let key = match &ident.token {
            Some(t) => format!("tok:{}", t.id),
            None => format!("user:{}", ident.user.name),
        };
        let (allowed, info) = self.rate.check(&key, self.cfg.api_per_min, now);
        ctx.rate = Some(info);
        if !allowed {
            return Err(ApiError::new(429, "rate.limited", "There were too many requests. Wait for the time in Retry-After and try again.").header("Retry-After", "60"));
        }
        // A token does only what its scopes allow, whatever its role and the person's rights are.
        if let Some(t) = &ident.token {
            let need = routes::scope_of_request(route, req);
            let subject = Subject::request(request_door(ctx.mcp), &ident.user, Some(t), false);
            decide(&subject, Privilege::TokenScope, &Object::db("").scope(need), &facts::Facts::new(self))
                .map_err(|d| ApiError::from(d.says(format!("This token's scopes ({}) do not include {}, which this route needs. Make a token with that scope.", t.scopes.join(", "), need))))?;
        }
        ctx.ident = Some(ident);
        // the admin arm of `Promote` and `DevOrAdmin` is taken only by Full administrator (authz-b1 W2); a partial administrator
        // falls through to the developer branch and keeps exactly the developer rights their grants give
        let in_admin_mode = {
            let i = ctx.ident.as_ref().expect("identified");
            let s = Subject::request(request_door(ctx.mcp), &i.user, i.token.as_ref(), i.elevated());
            // the administrator of THIS database takes the admin arm too, in a cookie session at the API door (authz-b2 F6, F14)
            s.holds(auth::AdminNeed::All) || (doormap::db_admin_ok(route.id) && s.db_admin_of(ctx.param("db")))
        };
        match route.access {
            Access::Pending | Access::Active => Ok(()),
            Access::Session => {
                let i = ctx.ident.as_ref().expect("identified");
                let subject = Subject::request(request_door(ctx.mcp), &i.user, i.token.as_ref(), i.elevated());
                decide(&subject, Privilege::SessionPerson, &Object::db("").route(route.id), &facts::Facts::new(self))?;
                Ok(())
            }
            Access::Admin => self.authorise_admin(ctx, route, false),
            Access::AdminDb => self.authorise_admin(ctx, route, true),
            Access::Db(min) => self.authorise_db(ctx, Need::Role(min)),
            Access::File(r) => self.authorise_db(ctx, Need::File(r)),
            Access::RawRead => self.authorise_db(ctx, Need::RawRead),
            // Promotion: an admin in admin mode (as any admin route); otherwise a developer of the database in a cookie session, and
            // only while the database's `developers_promote` is on.  A token never promotes, whatever the setting says.
            Access::Promote => {
                if in_admin_mode {
                    self.authorise_admin(ctx, route, true)
                } else {
                    self.authorise_db(ctx, Need::Promote)
                }
            }
            Access::DevOrAdmin => {
                if in_admin_mode {
                    self.authorise_admin(ctx, route, true)
                } else {
                    self.authorise_db(ctx, Need::Role(Level::Developer))
                }
            }
            Access::Public | Access::Anonymous | Access::Agent => Ok(()),
        }
    }

    /// The admin role's routes: only a cookie session of a person holding the admin role, in
    /// admin mode. Not the admin role: `auth.forbidden` (a token never carries admin rights, so
    /// it is refused the same way); the role but not in admin mode: `auth.elevation_required`.
    /// Every request let through is an audit entry naming the person and "elevated".
    fn authorise_admin(&self, ctx: &mut Ctx, route: &Route, in_db: bool) -> ApiResult<()> {
        let ident = ctx.ident.as_ref().expect("identified");
        let subject = Subject::request(request_door(ctx.mcp), &ident.user, ident.token.as_ref(), ident.elevated());
        let facts = facts::Facts::new(self);
        // (the database's existence is the last fact of `db.admin`: after the token, admin role and admin mode tests)
        // the door map names the privilege this door asks (authz-b1 B5); a door it does not name asks all twelve
        let object = Object::db(ctx.param("db")).admin(doormap::need(route.id)).db_admin_ok(doormap::db_admin_ok(route.id));
        let privilege = if in_db { Privilege::DbAdmin } else { Privilege::SystemAdmin };
        match decide(&subject, privilege, &object, &facts) {
            Ok(()) => {}
            // a statement of the word form names its own database (R7): the door passes an administrator of any database that
            // exists, and the handler judges the statement's database
            Err(d) if route.id == "sayRights" && ident.user.db_admin.iter().any(|db| decide(&subject, Privilege::DbAdmin, &Object::db(db).admin(doormap::need(route.id)).db_admin_ok(true), &facts).is_ok()) => {
                let _ = d;
            }
            Err(d) => return Err(d.into()),
        }
        // (the live usage figures are polled every few seconds: they are not an act worth an audit entry each time)
        if route.id != "systemUsage" {
            self.sys
                .audit_note(&ident.user.name, &ctx.client, journal::audit::Action::PermissionChange, journal::audit::Outcome::Success, route.id, &auth::Note::new("elevate.used", format!("elevated: {} {}", ctx.req.method, ctx.req.path)).s("method", &ctx.req.method).s("path", &ctx.req.path))
                .map_err(ApiError::internal)?;
        }
        if in_db {
            ctx.p = Some(self.sys.admin_principal(&ident.user, ctx.param("db")));
            ctx.db = facts.db();
        }
        Ok(())
    }

    fn authorise_db(&self, ctx: &mut Ctx, need: Need) -> ApiResult<()> {
        let name = ctx.param("db").to_string();
        let ident = ctx.ident.as_ref().expect("identified");
        let Some(dbh) = self.dbs.get(&name)? else { return Err(ApiError::from(Denied::not_found("db.not_found", format!("There is no database {} that you may use.", name)))) };
        // Whatever the person holds, an agent reads encrypted fields masked, and no program of an agent's reaches the operating system.
        let principal = self.sys.principal(&ident.user, &name, ident.token.as_ref(), ident.elevated()).map(|p| if ctx.mcp { p.for_agent() } else { p });
        let subject = Subject::request(request_door(ctx.mcp), &ident.user, ident.token.as_ref(), ident.elevated()).with_principal(principal.as_ref());
        let facts = facts::Facts::with_db(self, dbh.clone());
        let object = Object::db(&name);
        // the role first; a file route then asks the file's existence and the file's rights
        let mut result = match need {
            Need::Role(Level::User) => decide(&subject, Privilege::DbUse, &object, &facts),
            Need::Role(Level::Developer) => decide(&subject, Privilege::DbDevelop, &object, &facts),
            Need::RawRead => decide(&subject, Privilege::DbRawRead, &object, &facts),
            Need::Promote => decide(&subject, Privilege::DbPromote, &object, &facts),
            Need::File(r) => decide(&subject, if r == auth::Right::Read { Privilege::DbRawRead } else { Privilege::DbDevelop }, &object, &facts),
        };
        if let (Ok(()), Need::File(r)) = (&result, need) {
            let fname = ctx.param("file").to_string();
            // a PUT that creates (If-None-Match: *) needs the create right, one that replaces the update right
            let r = if r == auth::Right::Update && ctx.req.method == "PUT" && ctx.req.header("if-none-match").is_some_and(|v| v.trim() == "*") { auth::Right::Create } else { r };
            result = decide(&subject, file_privilege(r), &Object::db(&name).file(&fname).exists(), &facts);
        }
        // who and where are known from here on, even when a check refuses (a refused write is noted in the database's audit trail)
        if let Some(p) = &principal {
            ctx.p = Some(p.clone());
            ctx.db = Some(dbh);
        }
        result?;
        ctx.file = facts.take_file();
        Ok(())
    }
}

/// The door a request came through: the agent door for what the MCP server asks on a person's behalf, the API for the rest.
fn request_door(mcp: bool) -> auth::authz::Door {
    if mcp {
        auth::authz::Door::Mcp
    } else {
        auth::authz::Door::Api
    }
}

/// The privilege of a file right.
pub(crate) fn file_privilege(r: auth::Right) -> Privilege {
    match r {
        auth::Right::Read => Privilege::FileRead,
        auth::Right::Create => Privilege::FileCreate,
        auth::Right::Update => Privilege::FileUpdate,
        auth::Right::Delete => Privilege::FileDelete,
        auth::Right::Run => Privilege::FileRun,
    }
}

impl http::Handler for Api {
    fn handle(&self, req: &Request) -> Response {
        let t0 = Instant::now();
        let (mut who, mut route_id) = (None, "-");
        let req_id = new_request_id();
        // The console's own files (a page, a style sheet, script modules): public, read only.
        let own = if req.method == "GET" { i18n_assets::find(self.cfg.i18n_dir.as_deref(), &req.path) } else { None };
        let asset = if req.method == "GET" && own.is_none() { console::find(&req.path) } else { None };
        // CORS (off as delivered): a preflight from a listed origin, or a cross-origin request that carries the cookie
        let early = if own.is_none() && asset.is_none() { cors::early(self, req) } else { None };
        let resp = match asset {
            _ if early.is_some() => {
                route_id = "cors";
                early.expect("checked")
            }
            _ if own.is_some() => {
                route_id = "console";
                let o = own.as_ref().expect("checked");
                Response::new(200).bytes(o.content_type, o.bytes.clone())
            }
            Some(a) => {
                route_id = "console";
                Response::new(200).bytes(a.content_type, a.bytes.to_vec())
            }
            // The MCP endpoint and llms.txt are not part of the JSON API (they are not in its
            // routing table or its OpenAPI document): they speak their own protocols.
            None if req.path == "/mcp" => {
                route_id = "mcp";
                mcp::serve_as(self, req, &req_id, &mut who)
            }
            None if req.path == "/llms.txt" => {
                route_id = "llms";
                mcp::llms_txt(req)
            }
            // Signing in for apps: the endpoints and metadata outside /api/v1 (a plain 404 while it is off)
            None if oauth::owns(&req.path) => {
                route_id = "oauth";
                oauth::serve(self, req, &req_id)
            }
            None => {
                let mut rl = None;
                let r = match self.handle_request(req, &req_id, &mut who, &mut route_id, false, &mut rl, None) {
                    Ok(r) => r,
                    Err(e) => e.into_response_for(&req_id),
                };
                match rl {
                    Some(ri) => ri.headers(r),
                    None => r,
                }
            }
        };
        let resp = cors::decorate(self, req, resp);
        let csp = if asset.is_some() || own.is_some() { console::CSP } else { "default-src 'none'; frame-ancestors 'none'" };
        // Only a pinned, checksummed `/vendor/` bundle names its own (long) cache lifetime.
        let cache = asset.and_then(|a| a.cache).unwrap_or("no-store");
        // A response that carries its own policy (a report page, which has a style and never a script) keeps it:
        // a second policy would only add its limits to the first.
        let own_csp = resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-security-policy"));
        let mut resp = resp
            .header("X-Request-Id", &req_id)
            .header("Cache-Control", cache)
            .header("X-Content-Type-Options", "nosniff")
            .header("Referrer-Policy", "no-referrer")
            .header("X-Frame-Options", "DENY")
            .header("Cross-Origin-Opener-Policy", "same-origin")
            .header("Cross-Origin-Resource-Policy", "same-origin")
            .header("Permissions-Policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()");
        if !own_csp {
            resp = resp.header("Content-Security-Policy", csp);
        }
        // a header set once is sent once: an answer that carried its own of these keeps its own
        let mut seen: Vec<String> = Vec::new();
        resp.headers.retain(|(k, _)| {
            let l = k.to_ascii_lowercase();
            if !matches!(l.as_str(), "cache-control" | "referrer-policy" | "x-frame-options" | "x-request-id" | "x-content-type-options" | "content-security-policy") {
                return true;
            }
            if seen.contains(&l) {
                return false;
            }
            seen.push(l);
            true
        });
        if resp.status == 204 {
            resp.headers.retain(|(k, _)| k != "Content-Type");
        }
        // a 401 on an app-facing resource points at the resource's metadata document (only while signing in for apps is on)
        if resp.status == 401 {
            if let Some(c) = oauth::challenge(self, &req.path) {
                resp.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("www-authenticate"));
                resp = resp.header("WWW-Authenticate", &c);
            }
        }
        self.log(
            if resp.status >= 500 { "error" } else { "info" },
            "request",
            vec![
                ("request_id", jx::s(&req_id)),
                ("method", jx::s(&req.method)),
                ("path", jx::s(&req.path)),
                ("route", jx::s(route_id)),
                ("status", jx::n(resp.status as u64)),
                ("ms", jx::n(t0.elapsed().as_millis() as u64)),
                ("client", jx::s(&client_addr(req))),
                ("user", who.as_deref().map_or(Json::Null, jx::s)),
            ],
        );
        resp
    }

    fn protocol_error(&self, peer: &str, status: u16, code: &str) {
        self.log("warn", "request refused", vec![("client", jx::s(peer)), ("status", jx::n(status as u64)), ("code", jx::s(code))]);
    }
}

/// Reads an optional string member.
pub fn opt_str<'a>(j: &'a Json, k: &str) -> ApiResult<Option<&'a str>> {
    match j.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s)),
        Some(_) => Err(ApiError::bad(format!("{} must be a string", k))),
    }
}

pub fn req_str<'a>(j: &'a Json, k: &str) -> ApiResult<&'a str> {
    opt_str(j, k)?.ok_or_else(|| ApiError::bad(format!("{} is required", k)))
}
