// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Jobs (BASIC design section 9): a program run in the server, on demand or on a simple
//! schedule - every N seconds, or daily at a time of day in the database's time zone - with its
//! own limits, its output captured as a document (a stored run record), and every run audited.
//! A job runs as the user who defined it, with that user's grants as they stand when it runs.

use crate::deploy::Registry;
use crate::runner::{self, ArgVal, Env, RunFailure, RunRequest};
use crate::schedule::Spec;
use crate::{audit_entry, now_ms};
use store::ks::{JOBS, JOB_POLICIES, JOB_RUNS};
use auth::jx::{self, Get};
use auth::Principal;
use basic_vm::{CancelToken, Limits};
use std::sync::Arc;
use std::time::Duration;
use store::{Batch, Direction, Reader};
use text::json::{self, Json};

/// Runs kept per job (the oldest are dropped as new ones are recorded).
pub const KEEP_RUNS: usize = limits::JOB_RUNS_KEPT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    /// Only on demand.
    Manual,
    /// Every this many seconds (at least 1).
    Every(u64),
    /// Every day at this many seconds after midnight, database time.
    Daily(u32),
    /// A schedule of the grammar (`weekly mon,fri 09:30 between ...`): see [`crate::schedule`].
    Spec(Spec),
}

impl Schedule {
    /// Parses the text of a schedule (`daily 09:00`, ...), or `manual`.
    pub fn parse(text: &str) -> Result<Schedule, String> {
        if text.trim().eq_ignore_ascii_case("manual") {
            return Ok(Schedule::Manual);
        }
        Spec::parse(text).map(Schedule::Spec)
    }

    /// The schedule in words, as `wmv job list` shows it.
    pub fn describe(&self) -> String {
        match self {
            Schedule::Manual => "on demand".to_string(),
            Schedule::Every(n) => format!("every {} s", n),
            Schedule::Daily(s) => format!("daily {:02}:{:02}", s / 3600, (s % 3600) / 60),
            Schedule::Spec(s) => s.text(),
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Schedule::Spec(s) => jx::obj(vec![("kind", jx::s("spec")), ("text", jx::s(&s.text()))]),
            Schedule::Manual => jx::obj(vec![("kind", jx::s("manual"))]),
            Schedule::Every(n) => jx::obj(vec![("kind", jx::s("every")), ("every_seconds", jx::n(*n))]),
            Schedule::Daily(s) => jx::obj(vec![("kind", jx::s("daily")), ("at", jx::s(&format!("{:02}:{:02}", s / 3600, (s % 3600) / 60)))]),
        }
    }

    /// From `{"every_seconds":N}`, `{"daily":"HH:MM"}` or `{}` / absent (manual); also the stored form.
    pub fn from_json(j: Option<&Json>) -> Result<Schedule, String> {
        let Some(j) = j else { return Ok(Schedule::Manual) };
        if matches!(j, Json::Null) {
            return Ok(Schedule::Manual);
        }
        if let Json::Str(t) = j {
            return Schedule::parse(t);
        }
        // an old member is refused, naming its new name (never read as something else, never ignored)
        if j.get("seconds").is_some() {
            return Err("The schedule member seconds is called every_seconds now. Send every_seconds instead.".into());
        }
        if let Some(k) = j.str("kind") {
            return match k {
                "spec" => Schedule::parse(j.str("text").ok_or("spec needs text")?),
                "manual" => Ok(Schedule::Manual),
                "every" => Schedule::every(j.num("every_seconds").ok_or("every needs every_seconds")?),
                "daily" => Schedule::daily(j.str("at").ok_or("daily needs at")?),
                _ => Err(format!("unknown schedule kind {}", k)),
            };
        }
        match (j.num("every_seconds"), j.str("daily")) {
            (Some(n), None) => Schedule::every(n),
            (None, Some(t)) => Schedule::daily(t),
            (None, None) => Ok(Schedule::Manual),
            _ => Err("give every_seconds or daily, not both".into()),
        }
    }

    pub fn every(n: u64) -> Result<Schedule, String> {
        if !(1..=31_536_000).contains(&n) {
            return Err("every_seconds is 1 to 31536000".into());
        }
        Ok(Schedule::Every(n))
    }

    pub fn daily(t: &str) -> Result<Schedule, String> {
        let (h, m) = t.split_once(':').ok_or("a daily time is HH:MM")?;
        let (h, m): (u32, u32) = (h.parse().map_err(|_| "a daily time is HH:MM")?, m.parse().map_err(|_| "a daily time is HH:MM")?);
        if h > 23 || m > 59 {
            return Err("a daily time is HH:MM, 00:00 to 23:59".into());
        }
        Ok(Schedule::Daily(h * 3600 + m * 60))
    }

    /// The next time (ms since the epoch) after `now_ms`, given the database zone's offset at
    /// an instant (seconds east of UTC).
    pub fn next_after(&self, now_ms: u64, offset_at: &dyn Fn(i64) -> i32) -> Option<u64> {
        match self {
            Schedule::Manual => None,
            Schedule::Spec(s) => s.next_after(now_ms, offset_at),
            Schedule::Every(n) => Some(now_ms + n * 1000),
            Schedule::Daily(tod) => {
                let now = (now_ms / 1000) as i64;
                let off = offset_at(now) as i64;
                let local = now + off;
                let mut day_start = local - local.rem_euclid(86400);
                let mut cand = day_start + *tod as i64;
                if cand <= local {
                    day_start += 86400;
                    cand = day_start + *tod as i64;
                }
                // the offset may differ at the candidate instant (a clock change): use that one
                let utc = cand - off;
                let off2 = offset_at(utc) as i64;
                Some(((cand - off2).max(now + 1) as u64) * 1000)
            }
        }
    }
}

/// What a job was made through when it was made by a non-session door (authz-b2 B2-18, F5): the AUTHORIZATION, never an access or refresh id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MadeBy {
    /// A personal API token.
    Token { id: String },
    /// An OAuth door: the client and the authorization.
    Oauth { client: String, grant: String },
}

impl MadeBy {
    pub fn to_json(&self) -> Json {
        match self {
            MadeBy::Token { id } => jx::obj(vec![("kind", jx::s("token")), ("id", jx::s(id))]),
            MadeBy::Oauth { client, grant } => jx::obj(vec![("kind", jx::s("oauth")), ("client", jx::s(client)), ("grant", jx::s(grant))]),
        }
    }

    pub fn from_json(j: &Json) -> Option<MadeBy> {
        match j.str("kind")? {
            "token" => Some(MadeBy::Token { id: j.str("id")?.to_string() }),
            "oauth" => Some(MadeBy::Oauth { client: j.str("client")?.to_string(), grant: j.str("grant")?.to_string() }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub program: String,
    pub args: Vec<String>,
    /// The user the job runs as.
    pub owner: String,
    pub schedule: Schedule,
    pub time_ms: Option<u64>,
    pub output_bytes: Option<u64>,
    pub created: u64,
    pub next: Option<u64>,
    pub last_run: Option<u64>,
    /// The non-session door the job was made through (None: a session, or a job stored before authz-b2).  Omitted from the stored job when unset.
    pub made_by: Option<MadeBy>,
    /// Suspended: its token is gone for good, so no scheduled run happens (authz-b2 R15).  Omitted when false.
    pub suspended: bool,
}

impl Job {
    /// The job as the API shows it: times are `*_at` RFC 3339 strings, the time limit is `time_seconds`.
    pub fn to_json(&self) -> Json {
        let at = |v: Option<u64>| v.map_or(Json::Null, |t| jx::s(&crate::schedule::iso_ms(t)));
        let mut items = vec![
            ("id", jx::s(&self.id)),
            ("program", jx::s(&self.program)),
            ("args", Json::Arr(self.args.iter().map(|a| jx::s(a)).collect())),
            ("owner", jx::s(&self.owner)),
            ("schedule", self.schedule.to_json()),
            ("time_seconds", self.time_ms.map_or(Json::Null, seconds_json)),
            ("output_bytes", self.output_bytes.map_or(Json::Null, jx::n)),
            ("created_at", jx::s(&crate::schedule::iso_ms(self.created))),
            ("next_at", at(self.next)),
            ("last_run_at", at(self.last_run)),
        ];
        if let Some(m) = &self.made_by {
            items.push(("made_by", m.to_json()));
        }
        if self.suspended {
            items.push(("suspended", Json::Bool(true)));
        }
        jx::obj(items)
    }

    /// The job as it is stored (milliseconds and numbers; the form of earlier versions).
    fn to_stored(&self) -> Json {
        let opt = |v: Option<u64>| v.map_or(Json::Null, jx::n);
        let mut items = vec![
            ("id", jx::s(&self.id)),
            ("program", jx::s(&self.program)),
            ("args", Json::Arr(self.args.iter().map(|a| jx::s(a)).collect())),
            ("owner", jx::s(&self.owner)),
            ("schedule", self.schedule.to_json()),
            ("time_ms", opt(self.time_ms)),
            ("output_bytes", opt(self.output_bytes)),
            ("created", jx::n(self.created)),
            ("next", opt(self.next)),
            ("last_run", opt(self.last_run)),
        ];
        // (omitted when unset: a job made in a session stores exactly what it stored before authz-b2)
        if let Some(m) = &self.made_by {
            items.push(("made_by", m.to_json()));
        }
        if self.suspended {
            items.push(("suspended", Json::Bool(true)));
        }
        jx::obj(items)
    }

    pub fn from_json(j: &Json) -> Option<Job> {
        let args = j.arr("args").map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default();
        Some(Job {
            id: j.str("id")?.to_string(),
            program: j.str("program")?.to_string(),
            args,
            owner: j.str("owner")?.to_string(),
            schedule: Schedule::from_json(j.get("schedule")).ok()?,
            time_ms: j.num("time_ms"),
            output_bytes: j.num("output_bytes"),
            created: j.num("created").unwrap_or(0),
            next: j.num("next"),
            last_run: j.num("last_run"),
            made_by: j.get("made_by").and_then(MadeBy::from_json),
            suspended: j.boolean("suspended").unwrap_or(false),
        })
    }
}

/// A duration kept in milliseconds as the API's number of seconds (fractions allowed): `1500` is `1.5`.
pub fn seconds_json(ms: u64) -> Json {
    if ms % 1000 == 0 {
        jx::n(ms / 1000)
    } else {
        let t = format!("{}.{:03}", ms / 1000, ms % 1000);
        Json::Num(t.trim_end_matches('0').to_string())
    }
}

/// A number of seconds the API was given (a whole or a fractional number) as milliseconds, or None when it is not
/// a positive number of at most three decimals.
pub fn seconds_to_ms(text: &str) -> Option<u64> {
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    if int.is_empty() || !int.bytes().all(|c| c.is_ascii_digit()) || !frac.bytes().all(|c| c.is_ascii_digit()) || frac.len() > 3 {
        return None;
    }
    let ms = int.parse::<u64>().ok()?.checked_mul(1000)?;
    let f: u64 = format!("{:0<3}", frac).parse().ok()?;
    ms.checked_add(f)
}

fn key_job(id: &str) -> Vec<u8> {
    format!("job/{}", id).into_bytes()
}

fn key_run(id: &str, n: u64) -> Vec<u8> {
    format!("run/{}/{:012}", id, n).into_bytes()
}

pub fn valid_id(id: &str) -> bool {
    crate::valid_name(id) && !id.contains('/')
}

pub fn get(r: &dyn store::Rd, id: &str) -> Result<Option<Job>, String> {
    Ok(r.get(JOBS, &key_job(id)).map_err(|e| e.to_string())?.and_then(|v| json::parse(&String::from_utf8_lossy(&v)).ok()).and_then(|j| Job::from_json(&j)))
}

pub fn list(r: &dyn store::Rd) -> Result<Vec<Job>, String> {
    let rows = r.range(JOBS, Some(b"job/"), Some(b"job0"), Direction::Forward, None).map_err(|e| e.to_string())?;
    Ok(rows.into_iter().filter_map(|(_, v)| json::parse(&String::from_utf8_lossy(&v)).ok()).filter_map(|j| Job::from_json(&j)).collect())
}

/// What a scheduled run does when the server was down at its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missed {
    /// The default: the run is skipped (and the skip recorded); the job goes on to its next time.
    Skip,
    /// One run at once on start, however many times were missed: never a burst.
    RunOnce,
}

/// The failure rules of one job.  Delivered: no retries, missed runs skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub missed: Missed,
    /// How many times a failed or timed-out scheduled run is tried again (0 to 10).
    pub retries: u32,
    /// The wait before the first retry, in seconds; each next retry waits twice as long (at most a day).
    pub retry_wait_secs: u64,
    /// State, not a setting: how many retries of the current failure have been made.
    pub attempt: u32,
}

pub const MAX_RETRIES: u32 = limits::JOB_RETRIES;
pub const DEFAULT_RETRY_WAIT_SECS: u64 = 60;
/// A run later than this after its time is a missed run (the server was down), not a late tick.
pub const MISSED_GRACE_MS: u64 = 120_000;

impl Default for Policy {
    fn default() -> Policy {
        Policy { missed: Missed::Skip, retries: 0, retry_wait_secs: DEFAULT_RETRY_WAIT_SECS, attempt: 0 }
    }
}

impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if self.retries > MAX_RETRIES {
            return Err(format!("retries is 0 to {}", MAX_RETRIES));
        }
        if !(1..=86_400).contains(&self.retry_wait_secs) {
            return Err("the retry wait is 1 to 86400 seconds".into());
        }
        Ok(())
    }

    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("missed", jx::s(if self.missed == Missed::RunOnce { "run once" } else { "skip" })),
            ("retries", jx::n(self.retries as u64)),
            ("retry_wait_seconds", jx::n(self.retry_wait_secs)),
            ("attempt", jx::n(self.attempt as u64)),
        ])
    }

    pub fn from_json(j: &Json) -> Policy {
        let d = Policy::default();
        Policy {
            missed: if j.str("missed") == Some("run once") { Missed::RunOnce } else { Missed::Skip },
            retries: j.num("retries").map_or(d.retries, |n| n.min(MAX_RETRIES as u64) as u32),
            retry_wait_secs: j.num("retry_wait_seconds").unwrap_or(d.retry_wait_secs).clamp(1, 86_400),
            attempt: j.num("attempt").unwrap_or(0) as u32,
        }
    }

    /// The wait before retry number `attempt` (1 is the first retry): doubling, at most a day.
    pub fn wait_for(&self, attempt: u32) -> u64 {
        self.retry_wait_secs.saturating_mul(1u64 << (attempt.saturating_sub(1)).min(20)).min(86_400)
    }
}

fn key_policy(id: &str) -> Vec<u8> {
    format!("policy/{}", id).into_bytes()
}

/// The failure rules of a job (the defaults when none were set).
pub fn policy(r: &dyn store::Rd, id: &str) -> Result<Policy, String> {
    Ok(r.get(JOB_POLICIES, &key_policy(id)).map_err(|e| e.to_string())?.and_then(|v| json::parse(&String::from_utf8_lossy(&v)).ok()).map_or_else(Policy::default, |j| Policy::from_json(&j)))
}

/// Defines (or replaces) a job.  The program must be deployed and runnable.
pub fn save(db: &db::Database, job: &Job, actor: &str, client: &str) -> Result<(), String> {
    save_with_policy(db, job, None, actor, client)
}

/// Defines a job and, when given, its failure rules, in one audited commit.
pub fn save_with_policy(db: &db::Database, job: &Job, pol: Option<&Policy>, actor: &str, client: &str) -> Result<(), String> {
    let mut b = Batch::new();
    b.put(JOBS, &key_job(&job.id), job.to_stored().to_text().as_bytes());
    let mut text = job.to_json();
    if let Some(p) = pol {
        p.validate()?;
        b.put(JOB_POLICIES, &key_policy(&job.id), p.to_json().to_text().as_bytes());
        if let Json::Obj(m) = &mut text {
            m.push(("policy".into(), p.to_json()));
        }
    }
    let e = audit_entry(db.name(), actor, client, &format!("job {} defined", job.id), journal::audit::Action::PermissionChange, Some(text.to_text().into_bytes()));
    db.commit(b, &[e]).map_err(|e| format!("the job could not be written: {}", e))
}


/// Removes a job (its recorded runs stay).  False when there was none.
pub fn remove(db: &db::Database, id: &str, actor: &str, client: &str) -> Result<bool, String> {
    let Some(j) = get(db.store().as_ref(), id)? else { return Ok(false) };
    let mut b = Batch::new();
    b.delete(JOBS, &key_job(id));
    b.delete(JOB_POLICIES, &key_policy(id));
    let mut e = audit_entry(db.name(), actor, client, &format!("job {} cancelled", id), journal::audit::Action::PermissionChange, None);
    e.before = Some(j.to_json().to_text().into_bytes());
    db.commit(b, &[e]).map_err(|e| format!("The job could not be removed: {}.", e))?;
    Ok(true)
}

#[derive(Debug, Clone)]
pub struct JobRun {
    pub n: u64,
    pub job: String,
    pub program: String,
    pub started: u64,
    pub finished: u64,
    /// `ok`, `error`, `timeout` (stopped at its time limit) or `skipped` (not started: see `error`).
    pub status: &'static str,
    /// Which try this is: 1 the scheduled run, 2 the first retry, ...; 0 for a skip.
    pub attempt: u32,
    /// What the program printed: the run's document.
    pub output: String,
    /// The run-time error as a problem document, when it failed.
    pub error: Option<String>,
    /// `manual` or `schedule`.
    pub trigger: String,
    pub actor: String,
}

impl JobRun {
    /// The run as the API shows it: `started_at` and `finished_at` are RFC 3339 strings.
    pub fn to_json(&self, with_output: bool) -> Json {
        self.shape(with_output, false)
    }

    /// The run as it is stored (milliseconds; the form of earlier versions).
    fn to_stored(&self) -> Json {
        self.shape(true, true)
    }

    fn shape(&self, with_output: bool, stored: bool) -> Json {
        let time = |t: u64| if stored { jx::n(t) } else { jx::s(&crate::schedule::iso_ms(t)) };
        let mut items = vec![
            ("n", jx::n(self.n)),
            ("job", jx::s(&self.job)),
            ("program", jx::s(&self.program)),
            (if stored { "started" } else { "started_at" }, time(self.started)),
            (if stored { "finished" } else { "finished_at" }, time(self.finished)),
            ("status", jx::s(self.status)),
            ("attempt", jx::n(self.attempt as u64)),
            ("trigger", jx::s(&self.trigger)),
            ("actor", jx::s(&self.actor)),
            ("output_bytes", jx::n(self.output.len() as u64)),
            ("error", self.error.as_deref().and_then(|e| json::parse(e).ok()).unwrap_or(Json::Null)),
        ];
        if with_output {
            items.push(("output", jx::s(&self.output)));
        }
        jx::obj(items)
    }

    fn from_json(j: &Json) -> Option<JobRun> {
        Some(JobRun {
            n: j.num("n")?,
            job: j.str("job")?.to_string(),
            program: j.str("program").unwrap_or("").to_string(),
            started: j.num("started").unwrap_or(0),
            finished: j.num("finished").unwrap_or(0),
            status: match j.str("status") {
                Some("ok") => "ok",
                Some("timeout") => "timeout",
                Some("skipped") => "skipped",
                _ => "error",
            },
            attempt: j.num("attempt").unwrap_or(1) as u32,
            output: j.str("output").unwrap_or("").to_string(),
            error: match j.get("error") {
                Some(e @ Json::Obj(_)) => Some(e.to_text()),
                _ => None,
            },
            trigger: j.str("trigger").unwrap_or("").to_string(),
            actor: j.str("actor").unwrap_or("").to_string(),
        })
    }
}

/// The recorded runs of a job, newest first.
pub fn runs(r: &dyn store::Rd, id: &str, limit: usize) -> Result<Vec<JobRun>, String> {
    let from = format!("run/{}/", id).into_bytes();
    let to = format!("run/{}0", id).into_bytes();
    let rows = r.range(JOB_RUNS, Some(&from), Some(&to), Direction::Reverse, Some(limit)).map_err(|e| e.to_string())?;
    Ok(rows.into_iter().filter_map(|(_, v)| json::parse(&String::from_utf8_lossy(&v)).ok()).filter_map(|j| JobRun::from_json(&j)).collect())
}

/// Stores the run (and the job's new schedule state) and its audit entry in one commit.
pub fn record(db: &db::Database, job: &Job, run: &JobRun, next: Option<u64>, client: &str) -> Result<(), String> {
    record_with(db, job, run, next, None, client)
}

/// [`record`], also setting the job's retry count (`attempt_after`) when it changes; a skip leaves `last_run`.
pub fn record_with(db: &db::Database, job: &Job, run: &JobRun, next: Option<u64>, attempt_after: Option<u32>, client: &str) -> Result<(), String> {
    record_inner(db, job, run, next, attempt_after, client, false, true)
}

/// [`record_with`] with two more choices: `suspend` marks the job suspended (no next time) in the same commit, so the run and the
/// suspension are ONE audit entry (authz-b2 C8); `audited` false records the run without an audit entry (a skip whose cause did not change).
#[allow(clippy::too_many_arguments)]
fn record_inner(db: &db::Database, job: &Job, run: &JobRun, next: Option<u64>, attempt_after: Option<u32>, client: &str, suspend: bool, audited: bool) -> Result<(), String> {
    let store = db.store();
    let mut b = Batch::new();
    b.put(JOB_RUNS, &key_run(&run.job, run.n), run.to_stored().to_text().as_bytes());
    // keep the newest KEEP_RUNS
    if run.n as usize > KEEP_RUNS {
        let old = run.n - KEEP_RUNS as u64;
        let from = format!("run/{}/", run.job).into_bytes();
        let to = key_run(&run.job, old + 1);
        for (k, _) in store.range(JOB_RUNS, Some(&from), Some(&to), Direction::Forward, None).map_err(|e| e.to_string())? {
            b.delete(JOB_RUNS, &k);
        }
    }
    // the job row, unless it was cancelled while it ran
    if get(store.as_ref(), &job.id)?.is_some() {
        let mut j = job.clone();
        if run.status != "skipped" {
            j.last_run = Some(run.started);
        }
        j.next = next;
        if suspend {
            j.suspended = true;
            j.next = None;
        }
        b.put(JOBS, &key_job(&job.id), j.to_stored().to_text().as_bytes());
        if let Some(a) = attempt_after {
            let mut p = policy(store.as_ref(), &job.id)?;
            if p.attempt != a {
                p.attempt = a;
                b.put(JOB_POLICIES, &key_policy(&job.id), p.to_json().to_text().as_bytes());
            }
        }
    }
    let mut items = vec![("program", jx::s(&run.program)), ("status", jx::s(run.status)), ("trigger", jx::s(&run.trigger)), ("attempt", jx::n(run.attempt as u64)), ("output_bytes", jx::n(run.output.len() as u64))];
    if let Some(a) = attempt_after.filter(|a| *a > 0) {
        // a retry is coming: audited with the run that caused it
        items.push(("retry", jx::n(a as u64)));
        items.push(("retry_at", next.map_or(Json::Null, |n| jx::s(&utc_text(n)))));
    }
    if run.status == "skipped" {
        let err = run.error.as_deref().and_then(|e| json::parse(e).ok());
        items.push(("why", err.as_ref().and_then(|e| e.str("code").map(|c| jx::s(c))).unwrap_or(Json::Null)));
        // C27: a skip for a door's cause names it (`params.cause`: person_api, db_api, oauth_client)
        if let Some(c) = err.as_ref().and_then(|e| e.get("params")).and_then(|p| p.str("cause")) {
            items.push(("params", jx::obj(vec![("cause", jx::s(c))])));
        }
    }
    if suspend {
        items.push(("suspended", jx::b(true)));
        items.push(("why", run.error.as_deref().and_then(|e| json::parse(e).ok()).and_then(|e| e.str("code").map(|c| jx::s(c))).unwrap_or(Json::Null)));
    }
    let summary = jx::obj(items).to_text().into_bytes();
    let e = audit_entry(db.name(), &run.actor, client, &format!("job {} run {}", run.job, run.n), journal::audit::Action::Write, Some(summary));
    let entries = if audited { vec![e] } else { Vec::new() };
    db.commit(b, &entries).map_err(|e| format!("the run could not be recorded: {}", e))
}

/// A scheduled run refused because the token (or authorization) the job was made through is gone for good: the run is recorded `error`
/// with code `job.token_gone` and the job is SUSPENDED in the same commit - one audit entry (authz-b2 R15, C8).
pub fn record_suspension(db: &db::Database, job: &Job, client: &str, actor: &str, title: &str) -> Result<JobRun, String> {
    let n = next_run_number(db.store().as_ref(), &job.id)?;
    let now = now_ms();
    let error = Some(jx::obj(vec![("code", jx::s(TOKEN_GONE_CODE)), ("title", jx::s(title)), ("program", jx::s(&job.program))]).to_text());
    let run = JobRun { n, job: job.id.clone(), program: job.program.clone(), started: now, finished: now, status: "error", attempt: 1, output: String::new(), error, trigger: "schedule".into(), actor: actor.to_string() };
    record_inner(db, job, &run, None, None, client, true, true)?;
    Ok(run)
}

/// A scheduled run skipped because a reversible cause stands (`person_api`, `db_api` or `oauth_client`): ALWAYS recorded as a run (C23);
/// `audited` is true when the cause changed since the last skip.
pub fn record_door_skip(db: &db::Database, job: &Job, cause: &str, now: u64, next: Option<u64>, client: &str, audited: bool) -> Result<JobRun, String> {
    let n = next_run_number(db.store().as_ref(), &job.id)?;
    let why = SkipWhy::DoorOff;
    let error = jx::obj(vec![("code", jx::s(why.code())), ("title", jx::s(why.title())), ("params", jx::obj(vec![("cause", jx::s(cause))])), ("was_due_at", job.next.map_or(Json::Null, |t| jx::s(&utc_text(t))))]).to_text();
    let run = JobRun { n, job: job.id.clone(), program: job.program.clone(), started: now, finished: now, status: "skipped", attempt: 0, output: String::new(), error: Some(error), trigger: "schedule".into(), actor: "scheduler".into() };
    record_inner(db, job, &run, next, None, client, false, audited)?;
    Ok(run)
}

fn next_run_number(r: &dyn store::Rd, id: &str) -> Result<u64, String> {
    Ok(runs(r, id, 1)?.first().map_or(1, |x| x.n + 1))
}

/// Everything one execution of a job needs from its surroundings.
pub struct Exec<'a> {
    pub db: &'a db::Database,
    pub registry: &'a Registry,
    pub catalog_version: u64,
    pub principal: &'a Principal,
    pub env: &'a Env,
    pub denied_files: Vec<String>,
    pub utc_offset: i32,
    pub client: &'a str,
    pub cancel: Option<CancelToken>,
    /// `manual` or `schedule`.
    pub trigger: &'a str,
    /// The run-as person's own locale, for `session.locale` (L6, clarification 16).
    pub user_locale: Option<String>,
    /// Where a failure to write an audit entry of a refused access is logged (once per run).
    pub log: Option<runner::LogHook>,
}

/// Runs the job once and records the run.  `next` is the job's next scheduled time afterwards.
/// The run is recorded whether the program finished or failed.
pub fn execute(job: &Job, x: Exec, next: Option<u64>) -> Result<JobRun, String> {
    let started = now_ms();
    let loaded = x.registry.current(x.db, x.catalog_version)?;
    let mut limits = Limits { time: Some(Duration::from_secs(limits::JOB_SECONDS)), ..Default::default() };
    if let Some(t) = job.time_ms {
        limits.time = Some(Duration::from_millis(t));
    }
    if let Some(o) = job.output_bytes {
        limits.output = o as usize;
    }
    let actor = x.principal.actor();
    // authz-a Y10 (b): the OWNER must hold the run right of the program at every run (a right taken since the job was made stops it here);
    // a refused run is recorded `error` with `sys.permission.denied` naming the program.
    if auth::authz::decide(&auth::authz::Subject::of_principal(auth::authz::Door::Job, x.principal), auth::authz::Privilege::ProgramRun, &auth::authz::Object::db(x.db.name()).program(&job.program), &auth::authz::NoFacts).is_err() {
        return record_refused(x.db, job, x.trigger, x.client, &actor, next, REFUSED_CODE, &format!("The job's owner {} may not run the program {}: the run right was taken away. An administrator gives it back, or the job is given to someone who holds it.", x.principal.user(), job.program));
    }
    let (status, output, error) = match runner::run(RunRequest {
        db: x.db,
        loaded,
        program: job.program.clone(),
        args: job.args.iter().map(|a| Some(ArgVal::Text(a.clone()))).collect(),
        principal: x.principal,
        client: x.client,
        limits,
        utc_offset: x.utc_offset,
        env: x.env,
        denied_files: x.denied_files,
        door: auth::authz::Door::Job,
        cancel: x.cancel,
        why: &format!("job {}", job.id),
        user_locale: x.user_locale,
        log: x.log,
    }) {
        Ok(r) => ("ok", r.output, None),
        Err(RunFailure::Vm(e)) => (if e.code == TIME_LIMIT_CODE { "timeout" } else { "error" }, String::new(), Some(e.to_json())),
        Err(RunFailure::Start(m)) => ("error", String::new(), Some(jx::obj(vec![("code", jx::s("job.start")), ("title", jx::s(&m))]).to_text())),
    };
    finish(x.db, job, started, status, output, error, x.trigger, x.client, actor, next, true)
}

/// The error code of a run the owner's missing run right refused (the code a program is given when a file is refused, too).
pub const REFUSED_CODE: &str = "sys.permission.denied";

/// The code of a run refused because the token (or authorization) the job was made through is gone for good (authz-b2 R15).
pub const TOKEN_GONE_CODE: &str = "job.token_gone";

/// Records a run that was not started: the owner has no standing in the database or does not hold the program's run right (X12).  The run
/// is `error`, its error says `code` and `title`.
#[allow(clippy::too_many_arguments)]
pub fn record_refused(db: &db::Database, job: &Job, trigger: &str, client: &str, actor: &str, next: Option<u64>, code: &str, title: &str) -> Result<JobRun, String> {
    let error = Some(jx::obj(vec![("code", jx::s(code)), ("title", jx::s(title)), ("program", jx::s(&job.program))]).to_text());
    // C37: a refusal is not transient, so the policy's retries are not used; the next scheduled run asks again
    finish(db, job, now_ms(), "error", String::new(), error, trigger, client, actor.to_string(), next, false)
}

#[allow(clippy::too_many_arguments)]
fn finish(db: &db::Database, job: &Job, started: u64, status: &'static str, output: String, error: Option<String>, trigger: &str, client: &str, actor: String, next: Option<u64>, may_retry: bool) -> Result<JobRun, String> {
    let n = next_run_number(db.store().as_ref(), &job.id)?;
    let finished = now_ms();
    let pol = policy(db.store().as_ref(), &job.id)?;
    let scheduled = trigger.starts_with("schedule");
    let attempt = if scheduled && may_retry { pol.attempt + 1 } else { 1 };
    let (next, attempt_after) = if scheduled { after_run(&pol, may_retry && status != "ok", finished, next) } else { (next, None) };
    let run = JobRun { n, job: job.id.clone(), program: job.program.clone(), started, finished, status, attempt, output, error, trigger: trigger.to_string(), actor };
    record_with(db, job, &run, next, attempt_after, client)?;
    Ok(run)
}

/// The error code of a run stopped at its time limit.
pub const TIME_LIMIT_CODE: &str = "sys.limit.time";

/// What follows a scheduled run: the job's next time and its retry count afterwards.  A failure with
/// retries left is tried again after the growing wait - unless the next scheduled time comes first, when
/// that one takes over and the count starts again.  A success clears the count.
pub fn after_run(pol: &Policy, failed: bool, finished_ms: u64, scheduled_next: Option<u64>) -> (Option<u64>, Option<u32>) {
    if failed && pol.attempt < pol.retries {
        let retry = pol.attempt + 1;
        let at = finished_ms + pol.wait_for(retry) * 1000;
        if scheduled_next.is_none_or(|s| at < s) {
            return (Some(at), Some(retry));
        }
    }
    (scheduled_next, Some(0))
}

/// What the scheduler does about a job it finds due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Not due.
    Idle,
    /// Start it now; `missed`: its time was long past (the server was down) and the job says `run once`.
    Start { missed: bool },
    /// Do not start it; record why.  `next` is the job's next time.
    Skip { why: SkipWhy, next: Option<u64> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipWhy {
    /// The previous run was still going when the time came.
    Overlap,
    /// The server was down at the time, and the job says `skip`.
    Missed,
    /// The database's jobs are paused (`jobs_paused`: a restored database starts so): the run is skipped, never run later.
    Paused,
    /// The job was made through a token or an OAuth door, and a reversible cause (the person's `api` flag, the database's `api_enabled`,
    /// a disabled client) stands now (authz-b2 F11).
    DoorOff,
}

impl SkipWhy {
    pub fn code(self) -> &'static str {
        match self {
            SkipWhy::DoorOff => "job.skipped.door_off",
            SkipWhy::Overlap => "job.skipped.overlap",
            SkipWhy::Missed => "job.skipped.missed",
            SkipWhy::Paused => "job.skipped.paused",
        }
    }
    fn title(self) -> &'static str {
        match self {
            SkipWhy::DoorOff => "The door the job was made through is switched off (the person's api flag, the database's api_enabled or the app's client), so the run was skipped.",
            SkipWhy::Overlap => "The time came while the previous run was still going, so it was not started again.",
            SkipWhy::Missed => "The server was not running at this time, so the run was skipped as the job says.",
            SkipWhy::Paused => "The database's jobs are paused (jobs_paused), so the run was skipped and will not run later.",
        }
    }
}

/// One pass of the scheduler over a database whose jobs are paused: every job that is due is recorded as skipped and
/// moved on to its next time; nothing is started and a skipped run is never run later.  Returns how many were skipped.
pub fn tick_paused(db: &db::Database, now: u64, offset_at: &dyn Fn(i64) -> i32, client: &str) -> Result<usize, String> {
    let mut skipped = 0;
    for job in due(db.store().as_ref(), now)? {
        let next = job.schedule.next_after(now, offset_at);
        record_skip(db, &job, SkipWhy::Paused, now, next, client)?;
        skipped += 1;
    }
    Ok(skipped)
}

/// The decision for one job at `now` - pure, so a frozen clock tests it.  `running`: a run is in progress.
pub fn plan(job: &Job, pol: &Policy, now: u64, running: bool, offset_at: &dyn Fn(i64) -> i32) -> Plan {
    let Some(due) = job.next.filter(|n| *n <= now) else { return Plan::Idle };
    let next = job.schedule.next_after(now, offset_at);
    if running {
        return Plan::Skip { why: SkipWhy::Overlap, next };
    }
    if now - due > MISSED_GRACE_MS {
        return match pol.missed {
            Missed::RunOnce => Plan::Start { missed: true },
            Missed::Skip => Plan::Skip { why: SkipWhy::Missed, next },
        };
    }
    Plan::Start { missed: false }
}

/// Records a skip like a run (a run record with status `skipped`, and an audit entry) and moves the job on.
pub fn record_skip(db: &db::Database, job: &Job, why: SkipWhy, now: u64, next: Option<u64>, client: &str) -> Result<JobRun, String> {
    let n = next_run_number(db.store().as_ref(), &job.id)?;
    let error = jx::obj(vec![("code", jx::s(why.code())), ("title", jx::s(why.title())), ("was_due_at", job.next.map_or(Json::Null, |t| jx::s(&utc_text(t))))]).to_text();
    let run = JobRun { n, job: job.id.clone(), program: job.program.clone(), started: now, finished: now, status: "skipped", attempt: 0, output: String::new(), error: Some(error), trigger: "schedule".into(), actor: "scheduler".into() };
    record_with(db, job, &run, next, None, client)?;
    Ok(run)
}

/// One pass of the scheduler over a database: every due job is planned; skips are recorded here, and each
/// job to start is handed to `start(job, missed)` (which runs it, on its own thread, through [`execute`] with
/// trigger `schedule`).  Returns how many it started and how many it skipped.
pub fn tick(db: &db::Database, running: &Running, now: u64, offset_at: &dyn Fn(i64) -> i32, client: &str, start: &mut dyn FnMut(&Job, bool)) -> Result<(usize, usize), String> {
    let (mut started, mut skipped) = (0, 0);
    for job in due(db.store().as_ref(), now)? {
        let pol = policy(db.store().as_ref(), &job.id)?;
        match plan(&job, &pol, now, running.is_running(&job.id), offset_at) {
            Plan::Idle => {}
            Plan::Start { missed } => {
                started += 1;
                start(&job, missed);
            }
            Plan::Skip { why, next } => {
                skipped += 1;
                record_skip(db, &job, why, now, next, client)?;
            }
        }
    }
    Ok((started, skipped))
}

/// `2026-11-23T10:15:30.000Z` (RFC 3339, UTC, milliseconds).
pub fn utc_text(ms: u64) -> String {
    crate::schedule::iso_ms(ms)
}

/// The jobs whose time has come.
pub fn due(r: &dyn store::Rd, now: u64) -> Result<Vec<Job>, String> {
    Ok(list(r)?.into_iter().filter(|j| j.next.is_some_and(|n| n <= now)).collect())
}

/// A registry of the runs in progress, so a running job can be cancelled.
#[derive(Default)]
pub struct Running {
    m: std::sync::Mutex<Vec<(String, CancelToken)>>,
}

impl Running {
    pub fn begin(&self, id: &str) -> CancelToken {
        let t = CancelToken::new();
        self.m.lock().unwrap_or_else(|e| e.into_inner()).push((id.to_string(), t.clone()));
        t
    }
    pub fn end(&self, id: &str) {
        let mut m = self.m.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = m.iter().position(|(j, _)| j == id) {
            m.remove(i);
        }
    }
    /// Cancels every run of the job in progress; how many.
    pub fn cancel(&self, id: &str) -> usize {
        let m = self.m.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 0;
        for (j, t) in m.iter() {
            if j == id {
                t.cancel();
                n += 1;
            }
        }
        n
    }
    pub fn is_running(&self, id: &str) -> bool {
        self.m.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(j, _)| j == id)
    }
}

pub type SharedRunning = Arc<Running>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_go_to_milliseconds_and_back() {
        assert_eq!(seconds_to_ms("30"), Some(30_000));
        assert_eq!(seconds_to_ms("1.5"), Some(1_500));
        assert_eq!(seconds_to_ms("0.001"), Some(1));
        assert_eq!(seconds_to_ms("1.2345"), None);
        assert_eq!(seconds_to_ms("-1"), None);
        assert_eq!(seconds_json(30_000).to_text(), "30");
        assert_eq!(seconds_json(1_500).to_text(), "1.5");
    }

    #[test]
    fn a_job_shows_times_as_rfc_3339_and_stores_milliseconds() {
        let j = Job { id: "a".into(), program: "p".into(), args: vec![], owner: "u".into(), schedule: Schedule::Manual, time_ms: Some(2500), output_bytes: None, created: 1_700_000_000_000, next: None, last_run: None, made_by: None, suspended: false };
        let shown = j.to_json();
        assert_eq!(shown.str("created_at"), Some("2023-11-14T22:13:20.000Z"));
        assert!(shown.to_text().contains("\"time_seconds\":2.5"));
        let stored = Job::from_json(&json::parse(&j.to_stored().to_text()).unwrap()).unwrap();
        assert_eq!(stored.time_ms, Some(2500));
        assert_eq!(stored.created, j.created);
    }

    #[test]
    fn an_instant_with_an_offset_is_read() {
        use crate::schedule::{iso_ms, parse_instant};
        assert_eq!(parse_instant("2026-11-23T10:15:30Z").unwrap(), 1_795_428_930_000);
        assert_eq!(parse_instant("2026-11-23T12:15:30.250+02:00").unwrap(), 1_795_428_930_250);
        assert_eq!(iso_ms(1_795_428_930_250), "2026-11-23T10:15:30.250Z");
        assert!(parse_instant("2026-11-23 10:15").is_err());
    }
}
