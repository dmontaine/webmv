// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The machine as the running server sees it: read at start and every few seconds, shown by `GET /system/capacity`, `/system/usage` and
//! `/system/health` and by `wmv capacity`, and the one place the heavy slots take their number from (self-configuration names rows 13-47,
//! 83-90).  Admin mode to read, like the settings.

use crate::capacity::{self, Derived, Machine, Pins, Profile};
use crate::err::{ApiError, ApiResult};
use crate::heavy::{self, Busy, Class, Slot};
use crate::{Api, Ctx};
use auth::jx;
use http::Response;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use text::json::Json;

/// What the server last read of the machine.
pub(crate) struct Cap {
    started: Machine,
    now: Machine,
    derived: Derived,
    profile: Profile,
}

impl Cap {
    pub(crate) fn new(dir: &Path) -> Cap {
        let m = capacity::read_machine(dir);
        let profile = Profile::load(dir);
        let derived = capacity::derive(&m, profile.run_cost(), &Pins::default());
        Cap { started: m.clone(), now: m, derived, profile }
    }
}

/// The memory the machine has free now, for admission: read at most five times a second, whatever the number of waiters.
fn probe(dir: PathBuf, cost: Arc<AtomicU64>) -> heavy::MemoryProbe {
    let cache: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    Arc::new(move || {
        let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
        let free = match *c {
            Some((at, f)) if at.elapsed() < Duration::from_millis(200) => f,
            _ => {
                let f = capacity::read_machine(&dir).memory_free_bytes;
                *c = Some((Instant::now(), f));
                f
            }
        };
        Some((free, cost.load(Ordering::Relaxed)))
    })
}

/// Starts the heavy slots from the machine: called when the API is made.
pub(crate) fn install(api: &Arc<Api>) {
    api.refresh_capacity();
    let cost = Arc::new(AtomicU64::new(api.cap.lock().unwrap_or_else(|e| e.into_inner()).profile.run_cost()));
    api.heavy.set_memory_probe(Some(probe(api.dir.clone(), cost)));
}

impl Api {
    /// Reads the machine and the pins again and gives the heavy slots their number (and the waiters' bound: half the workers).
    pub fn refresh_capacity(&self) {
        let dir = self.dir.clone();
        let m = capacity::read_machine(&dir);
        let profile = Profile::load(&dir);
        let pins = Pins::read(&self.sys);
        let d = capacity::derive(&m, profile.run_cost(), &pins);
        self.heavy.set_workers(d.http_workers.value as usize);
        self.heavy.configure(d.heavy_slots.value as usize, d.heavy_bound as usize);
        // the other residents of memory: the body allowance and the held cells follow the machine and the pins at once
        self.cfg.bodies.set_allowance(d.http_body_allowance.value);
        self.held.set_cap(d.query_held_cells.value);
        // the session times follow the settings too (an administrator who lowers the idle time means it for the sessions open now)
        self.sessions.set_times(self.sys.system_num("session_idle_seconds"), self.sys.system_num("session_absolute_seconds"));
        // formats.locale is what programs format in (L4); a tag that no longer resolves starts the server in en-US (L4a: /system/health says so)
        if locales::set_default(&self.sys.system_value("formats.locale").to_text()).is_err() {
            let _ = locales::set_default(locales::DELIVERED);
        }
        let mut c = self.cap.lock().unwrap_or_else(|e| e.into_inner());
        c.now = m;
        c.derived = d;
        c.profile = profile;
    }

    /// The capacity document, as the server sees its machine.
    pub fn capacity_json(&self) -> Json {
        self.refresh_capacity();
        let c = self.cap.lock().unwrap_or_else(|e| e.into_inner());
        capacity::document("server", &c.now, &c.derived, &c.profile)
    }

    /// What the server worked out (for the command line, through the administration socket).
    pub fn capacity_parts(&self) -> (Machine, Derived, Profile) {
        self.refresh_capacity();
        let c = self.cap.lock().unwrap_or_else(|e| e.into_inner());
        (c.now.clone(), c.derived.clone(), c.profile.clone())
    }

    /// The effective value of a derived setting now.
    pub fn derived_value(&self, setting: &str) -> Option<u64> {
        let c = self.cap.lock().unwrap_or_else(|e| e.into_inner());
        match setting {
            "heavy_slots" => Some(c.derived.heavy_slots.value),
            "http_workers" => Some(c.derived.http_workers.value),
            "http_wait_queue" => Some(c.derived.http_wait_queue.value),
            "http_body_allowance" => Some(c.derived.http_body_allowance.value),
            "query_held_cells" => Some(c.derived.query_held_cells.value),
            _ => None,
        }
    }

    fn heavy_wait(&self) -> Duration {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            Duration::from_millis(self.cfg.heavy_wait_ms)
        }
        #[cfg(not(any(test, feature = "test-hooks")))]
        {
            Duration::from_secs(limits::RUN_WAIT_SECS)
        }
    }

    /// Takes a heavy slot for the request on this thread (its person, token, or the job's owner), or says the server is busy.
    /// Work already inside a slot shares it.  A job waits as long as it takes; a request waits `run.wait_seconds`.
    pub fn heavy_slot(&self, principal: &str, class: Class) -> Result<Slot, ApiError> {
        let (wait, bounded) = match class {
            Class::Person => (Some(self.heavy_wait()), true),
            Class::Job => (None, false),
        };
        // a request that waits looks at its client now and then: one that has gone leaves the queue and never runs
        let gone: Option<&dyn Fn() -> bool> = if class == Class::Person { Some(&heavy::client_gone) } else { None };
        self.heavy.acquire_unless_gone(principal, class, wait, bounded, gone).map_err(busy)
    }

    /// The slot for the request being served now (its principal was set by the router).
    pub fn heavy_slot_for_request(&self) -> Result<Slot, ApiError> {
        let (who, class) = heavy::current().unwrap_or_else(|| ("anonymous".to_string(), Class::Person));
        self.heavy_slot(&who, class)
    }
}

/// `503 server.busy` with its `Retry-After`: given before anything ran.
pub(crate) fn busy(b: Busy) -> ApiError {
    let why = match b {
        Busy::Bound => "Too many heavy requests are running or waiting.",
        Busy::Waited => "A heavy request waited for a free slot as long as it may.",
        Busy::Gone => "The client of this heavy request went away while it waited.",
    };
    ApiError::new(503, "server.busy", format!("{} Nothing was done: try again in a few seconds.", why)).header("Retry-After", &heavy::retry_after().to_string())
}

/// `503 server.busy` with its `Retry-After` and this detail (a held-results or body refusal): given before anything was done.
pub(crate) fn busy_with(detail: &str) -> ApiError {
    ApiError::new(503, "server.busy", format!("{} Nothing was done: try again in a few seconds.", detail.trim_end_matches('.'))).header("Retry-After", &heavy::retry_after().to_string())
}

/// A stream route is refused, before it does any work, when the open streams are at the bound (names row 130).
pub(crate) fn streams_gate(api: &Api) -> Result<(), ApiError> {
    if api.cfg.streams.full() {
        api.cfg.streams.note_refused();
        return Err(busy_with("Too many streams are open."));
    }
    Ok(())
}

/// The key of the person or token a request is from (`by_principal`): the user name, or `token:ID`.
pub(crate) fn principal_key(ident: &crate::Ident) -> String {
    match &ident.token {
        Some(t) => format!("token:{}", t.id),
        None => ident.user.name.clone(),
    }
}

thread_local! {
    static CURRENT_API: RefCell<Option<Arc<Api>>> = const { RefCell::new(None) };
}

/// Runs `f` with `api` as the server a command of the administration socket is carried out for.
pub fn with_current_api<R>(api: &Arc<Api>, f: impl FnOnce() -> R) -> R {
    let prev = CURRENT_API.with(|c| c.replace(Some(api.clone())));
    let r = f();
    CURRENT_API.with(|c| *c.borrow_mut() = prev);
    r
}

/// The server the command being carried out is for; None when the command runs in the shell with no server.
pub fn current_api() -> Option<Arc<Api>> {
    CURRENT_API.with(|c| c.borrow().clone())
}

// ---- the routes ---------------------------------------------------------------------------------------------

pub fn get_capacity(ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(ctx.api.capacity_json().to_text()))
}

pub fn get_usage(ctx: &mut Ctx) -> ApiResult<Response> {
    let mut v = match ctx.api.heavy.usage() {
        Json::Obj(v) => v,
        _ => Vec::new(),
    };
    let sessions = ctx.api.sessions.count();
    v.push(("sessions".to_string(), jx::n(sessions as u64)));
    // the other residents of memory (2b names rows 123, 129, 131)
    let b = ctx.api.cfg.bodies.usage();
    v.push((
        "bodies".to_string(),
        jx::obj(vec![
            ("in_use_bytes", jx::n(b.in_use_bytes)),
            ("allowance_bytes", jx::n(b.allowance_bytes)),
            ("counted", jx::n(b.counted)),
            ("waiting", jx::n(b.waiting)),
            ("refused", jx::n(b.refused)),
            ("peak_in_use_bytes", jx::n(b.peak_in_use_bytes)),
        ]),
    ));
    let h = ctx.api.held.usage();
    v.push((
        "held".to_string(),
        jx::obj(vec![
            ("cells", jx::n(h.cells)),
            ("cap", jx::n(h.cap)),
            ("results", jx::n(h.results)),
            ("tables", jx::n(h.tables)),
            ("refused", jx::n(h.refused)),
            ("table_fallbacks", jx::n(h.table_fallbacks)),
            // the cells the select lists hold (part of `cells`)
            ("lists", jx::n(h.lists)),
        ]),
    ));
    let s = ctx.api.cfg.streams.usage();
    v.push(("streams".to_string(), jx::obj(vec![("open", jx::n(s.open as u64)), ("max", jx::n(s.max as u64)), ("refused", jx::n(s.refused)), ("peak_open", jx::n(s.peak_open as u64))])));
    Ok(Response::new(200).json(Json::Obj(v).to_text()))
}

/// `GET /locales`: every locale WebMV formats in (names table L2; CLDR's available locales and its default-content tags).
pub fn get_locales(_ctx: &mut Ctx) -> ApiResult<Response> {
    let items: Vec<Json> = locales::list()
        .into_iter()
        .map(|(tag, name, cur)| jx::obj(vec![("tag", jx::s(tag)), ("name", jx::s(name)), ("currency", cur.map_or(Json::Null, jx::s))]))
        .collect();
    Ok(Response::new(200).json(jx::obj(vec![("locales", Json::Arr(items))]).to_text()))
}

pub fn get_health(ctx: &mut Ctx) -> ApiResult<Response> {
    ctx.api.refresh_capacity();
    let mut items = {
        let c = ctx.api.cap.lock().unwrap_or_else(|e| e.into_inner());
        capacity::health(&c.now, &c.derived, &c.started)
    };
    // L4a: a formats.locale that no longer resolves (after a CLDR update); programs format in en-US meanwhile
    let tag = ctx.api.sys.system_value("formats.locale").to_text();
    if let Err(e) = locales::resolve(&tag) {
        items.push(capacity::item("formats.locale_unknown", Some("formats.locale"), "warning", &format!("formats.locale is {tag:?}, which has no table now; programs format in en-US meanwhile ({})", e.message), "Set formats.locale to a tag `wmv locales` lists."));
    }
    // profiles P1, R1: a damaged profile record (or one naming a profile this build does not know) reads as the tightest column
    if ctx.api.sys.profile_state().is_damaged() {
        items.push(capacity::item(
            "profile.damaged",
            None,
            "warning",
            "the profile record is damaged (or names an unknown profile): read as regulated",
            "Repair it as root at the machine: `wmv profile set standard` (it lists what loosens and asks for the name typed).",
        ));
    }
    // authz-b1 W5: nobody can give admin privileges (reachable after a restore, or before the first administrator is enrolled)
    if ctx.api.sys.usable_holders().map(|h| h.is_empty()).unwrap_or(false) {
        items.push(capacity::item(
            "admin.no_holder",
            None,
            "warning",
            "no person is able to give admin privileges: nobody holds admin_grants_admin with an admin password and a second factor",
            "Repair it as root at the machine: `wmv user admin NAME --all` gives a person every admin privilege; they then set their admin password and second factor at the next sign-in.",
        ));
    }
    // authz-a X13: a job whose owner lacks the run right of its program stands as a health item, naming the job, until it is put right
    items.extend(crate::progs::run_right_health(ctx.api));
    Ok(Response::new(200).json(jx::obj(vec![("items", Json::Arr(items)), ("next", Json::Null)]).to_text()))
}
