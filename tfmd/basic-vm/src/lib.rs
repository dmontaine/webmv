// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `basic-vm`: the stack VM for WebMV BASIC (design sections 1, 5-9) and `wmv test`.
//!
//! The VM owns all of its state (no Rust recursion for CALL, GOSUB or TRY).  A run finishes, stops or fails: there is no
//! terminal, so a program never waits for a line (its input is its parameters, the records it reads and a form's values).
//!
//! Interfaces the host implements: [`value::CatalogView`] (the `catalog` crate), [`Executor`] (EXECUTE QUERY / COMMAND
//! and CALL stubs) and [`Output`] (the run's output: a captured buffer or the operator's console).

mod b2a;
/// A browser program's form and `run_event` (the trial of 2 Dec 2026): in both builds, it needs no store.
pub mod browserhost;
#[cfg(feature = "store")]
mod catalog_view;
#[cfg(feature = "store")]
pub mod computed;
mod conv;
mod enhance;
mod error;
#[cfg(feature = "store")]
mod files;
pub mod format;
mod funcs;
mod loops;
#[cfg(feature = "store")]
pub mod harness;
/// The browser build (no `store` feature): what stands where the database's files and transactions would be.
#[cfg(not(feature = "store"))]
mod nostore;
mod os;
mod pause;
mod records;
#[cfg(all(test, feature = "store"))]
mod df15_tests;
mod value;
mod vm;

pub use conv::{civil_from_days, days_from_civil, fmt as format_value, iso_time_to_secs, iso_to_mv, mv_to_iso, oconv};
#[cfg(feature = "store")]
pub use conv::{temporal_iso, temporal_stored};
pub use error::{Raise, RunError, StackEntry};
pub use value::*;
pub use vm::*;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Limits that apply to every run (design section 8).
#[derive(Clone, Debug)]
pub struct Limits {
    pub time: Option<Duration>,
    /// Bytes of values held by variables and matrices (allocation accounting).
    pub memory: usize,
    pub output: usize,
    pub call_depth: usize,
    pub gosub_depth: usize,
    /// The instructions a run may take (a formula's budget, `formula_steps`); None: no budget.
    pub steps: Option<u64>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { time: Some(Duration::from_secs(limits::RUN_SECONDS)), memory: limits::RUN_MEMORY_BYTES, output: limits::RUN_OUTPUT_BYTES, call_depth: limits::CALL_DEPTH, gosub_depth: limits::GOSUB_DEPTH, steps: None }
    }
}

/// The one clock reading of a run (design section 7), injectable for tests.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub unix_seconds: i64,
    /// The database's time zone as an offset from UTC (a fixed offset until zones are in the catalog).
    pub utc_offset_seconds: i32,
}

impl Clock {
    /// The browser build has no `SystemTime` (it panics on wasm32-unknown-unknown): the host gives the clock (`Date.now()`).
    #[cfg(not(feature = "store"))]
    pub fn system() -> Clock {
        Clock { unix_seconds: 0, utc_offset_seconds: 0 }
    }
    #[cfg(feature = "store")]
    pub fn system() -> Clock {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        Clock { unix_seconds: n, utc_offset_seconds: 0 }
    }
    fn local(&self) -> i64 {
        self.unix_seconds + self.utc_offset_seconds as i64
    }
    /// Day number (31 Dec 1967 = 0).
    pub fn day_number(&self) -> i64 {
        self.local().div_euclid(86400) + 732
    }
    pub fn seconds_of_day(&self) -> i64 {
        self.local().rem_euclid(86400)
    }
    /// From `YYYY-MM-DDTHH:MM:SS` (a test's frozen time).
    pub fn parse(s: &str, offset: i32) -> Option<Clock> {
        let (d, t) = s.split_once('T').unwrap_or((s, "00:00:00"));
        let day = conv::iso_to_mv(d)?;
        let secs = conv::iso_time_to_secs(t)?;
        Some(Clock { unix_seconds: (day - 732) * 86400 + secs - offset as i64, utc_offset_seconds: offset })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub limits: Limits,
    pub clock: Clock,
    pub seed: u64,
    pub coverage: bool,
    /// Treat the run as reachable from the API: no list 0, EXECUTE of built text refused.
    pub api_run: bool,
    /// Lines on a printed page (HEADING / FOOTING break pages with it).
    pub page_length: usize,
    /// A computed field's run: reading is allowed, anything that writes, deletes, locks for
    /// update or executes a command is a run-time error (`sys.read_only`).
    pub read_only: bool,
    /// Sequential files and OSREAD / OSWRITE are never available to this run (a computed field, a trigger).
    pub no_os: bool,
    /// The locale the run formats and parses in (L5): `None` is the system setting `formats.locale` (`locales::default_tag`).
    /// A person's own preference is never put here: it applies only when a program passes `session.locale` (L5, E12).
    pub locale: Option<String>,
    /// The locale of the person the run is for, when it resolves (`session.locale`, L6); informative only.
    pub user_locale: Option<String>,
}

impl Default for Config {
    fn default() -> Config {
        Config { limits: Limits::default(), clock: Clock::system(), seed: 1, coverage: false, api_run: false, page_length: 66, read_only: false, no_os: false, locale: None, user_locale: None }
    }
}

/// What a program wants of a file: the caller's grants are asked for each of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Read,
    Write,
    Delete,
}

/// The grants a run is held to (design section 10): asked at every READ, WRITE, DELETE, CLEARFILE and
/// SELECT.  A run with none (the command line, `wmv test`) is unrestricted.
pub trait Access: Send + Sync {
    /// `Err(reason)` refuses.
    fn allow(&self, file: &str, need: Need) -> Result<(), String>;
    /// As `allow`, for an access to the record `id` of the file (the id is what a refusal's audit entry names).
    fn allow_id(&self, file: &str, need: Need, _id: &str) -> Result<(), String> {
        self.allow(file, need)
    }
    /// Told by the VM WHERE it raises a refusal to the program (never where `allow` is asked as a test): the file, what was wanted, the
    /// record's id (empty when none), and the code the program was given - `sys.permission.denied` (fatal) or `permission.denied`
    /// (`catalog{}`'s catchable grant gap).  The server notes it in the audit trail (DF-8, J2).
    fn refused(&self, _file: &str, _need: Need, _id: &str, _code: &str) {}
}

/// Why a program may not use the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsDenied {
    /// The user has no `os` grant.
    NoGrant,
    /// No administrator trusted this source (by hash).
    NotApproved,
    /// This kind of run never gets `os`.
    Never(String),
}

/// A trusted program's reach: the paths its helper is confined to (`write` = may change them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsPermit {
    pub program: String,
    pub hash: u64,
    pub paths: Vec<(String, bool)>,
}

/// One request to the helper process: an operation name and its arguments (text; handles are numbers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsRequest {
    pub op: &'static str,
    pub path: String,
    pub data: String,
    pub handle: u32,
    pub mode: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsReply {
    Ok,
    Handle { handle: u32, existed: bool },
    Text(String),
    /// The path does not exist, or the file has no more lines: the ELSE branch.
    Missing,
    /// A real failure (confinement, permission, I/O): ON ERROR, else a run-time error.
    Failed(String),
}

/// The helper process of one trusted program, for one run.  Dropping it ends the process.
pub trait OsSession: Send {
    fn call(&mut self, req: &OsRequest) -> Result<OsReply, String>;
}

/// What the host decides for a run: definer rights and the `os` double trust.
pub trait Trust: Send + Sync {
    /// The grants a program that declares `RUNS AS` runs with, when an administrator trusted its source; None otherwise.
    fn definer(&self, prog: &basic_compile::Program) -> Option<Arc<dyn Access>>;
    /// May this program's statements reach the operating system?
    fn os_permit(&self, prog: &basic_compile::Program) -> Result<OsPermit, OsDenied>;
    /// Starts the helper process confined to the permit.
    fn os_spawn(&self, permit: &OsPermit) -> Result<Box<dyn OsSession>, String>;
}

/// Cancellation: set from another thread; checked at loop back-edges, calls and inside long built-ins.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> CancelToken {
        CancelToken::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Where PRINT and CRT go.
pub trait Output: Send {
    fn write(&mut self, text: &str);
}

/// A captured buffer (tests, API runs); clone the handle to read it while the VM owns the other.
#[derive(Clone, Default)]
pub struct SharedBuffer(pub Arc<Mutex<String>>);

impl SharedBuffer {
    pub fn new() -> SharedBuffer {
        SharedBuffer::default()
    }
    pub fn text(&self) -> String {
        self.0.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Output for SharedBuffer {
    fn write(&mut self, text: &str) {
        if let Ok(mut g) = self.0.lock() {
            g.push_str(text);
        }
    }
}

/// The process's standard output.
pub struct StdoutOutput;

impl Output for StdoutOutput {
    fn write(&mut self, text: &str) {
        use std::io::Write;
        let so = std::io::stdout();
        let mut l = so.lock();
        let _ = l.write_all(text.as_bytes());
        let _ = l.flush();
    }
}

/// One EXECUTE handed to the executor.
#[derive(Clone, Debug, Default)]
pub struct ExecRequest {
    /// 0 plain sentence, 1 QUERY, 2 COMMAND.
    pub kind: u8,
    pub text: String,
    pub using: Vec<String>,
    /// The values given by name (`using limit = lim`): the sentence's `:limit` takes the value, as a value, never as text of the sentence.
    pub named: Vec<(String, String)>,
    /// List 0 as the command sees it.
    pub list0: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct ExecResult {
    pub output: String,
    pub status: i64,
    pub returning: String,
    /// A list the command left active (`SELECT ...`): becomes list 0.
    pub list: Option<Vec<String>>,
}

/// EXECUTE and the stubs for CALL.  The query engine implements it later; `wmv test` implements it
/// from the test's stub table.
pub trait Executor: Send {
    fn execute(&mut self, req: &ExecRequest) -> Result<ExecResult, String>;
    /// A stub for `CALL name(args)`: the new value of each argument (None = unchanged), or `None`
    /// when there is no stub (the deployment is then searched).
    fn call_stub(&mut self, _name: &str, _args: &[String]) -> Option<Result<Vec<Option<String>>, String>> {
        None
    }
}

/// The state that outlives one run: the console or API session (design section 9).
#[derive(Clone, Debug, Default)]
pub struct SessionState {
    pub commons: std::collections::HashMap<String, Vec<Value>>,
    /// Lists 0-10.
    pub lists: Vec<Option<SelList>>,
    pub saved_lists: std::collections::HashMap<String, Vec<String>>,
    pub at_vars: std::collections::HashMap<String, String>,
}

/// The way a run that did not fail ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Finished,
}
