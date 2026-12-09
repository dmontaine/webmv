// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-b2 over HTTP: a job outlives no token (B2-18, R15, F5, F11).  A job made through a personal token remembers it.  When the token is
//! gone for good, a scheduled run SUSPENDS the job (one `error` run, `job.token_gone`) and a manual run is 409 `job.cannot_run`.  When a
//! switch that can return is off (the person's `api` flag), a scheduled run is SKIPPED (`job.skipped.door_off`), recorded once per change of cause.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use std::time::{Duration, Instant};
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";
const TICK: &str = "n = 0\nif has(counters, 'ticks') then n = read(counters, 'ticks')<1>\nn += 1\nwrite n to counters, 'ticks'\nprint 'tick number ':n\nstop\n";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(25), "timed out waiting for {}", what);
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Fx {
    env: Env,
    dev: Client,
    other: Client,
}

fn setup() -> Fx {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"counters"}"#).status, 201);
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}:{}}}}}", esc("tick"), esc(TICK)));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let other = env.token_client("dev2", Level::Developer);
    Fx { env, dev, other }
}

impl Fx {
    fn api(&self) -> &std::sync::Arc<api::Api> {
        self.env.server.as_ref().unwrap().api()
    }

    /// Puts the job's stored next time a day ahead, so the server's own pass leaves it alone; the test's tick makes it due.
    fn park(&self, id: &str) -> u64 {
        let t = (http::timefmt::now_ms() / 1000 + 86_400) * 1000;
        let dbh = self.api().dbs.get("main").unwrap().unwrap();
        let mut j = programs::jobs::get(dbh.db.store().as_ref(), id).unwrap().unwrap();
        j.next = Some(t);
        programs::jobs::save(&dbh.db, &j, "test", "test").unwrap();
        t
    }

    fn job(&self, id: &str) -> Json {
        self.other.get(&format!("{}/jobs/{}", DB, id)).json()
    }

    fn runs(&self, id: &str) -> Vec<Json> {
        match self.other.get(&format!("{}/jobs/{}/runs", DB, id)).json().get("items") {
            Some(Json::Arr(a)) => a.clone(),
            _ => Vec::new(),
        }
    }
}

#[test]
fn a_job_made_through_a_token_is_suspended_when_the_token_is_gone_and_a_manual_run_says_why() {
    let fx = setup();
    let r = fx.dev.post(&format!("{}/jobs", DB), r#"{"id":"beat","program":"tick","schedule":"every 1 hours"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json().get("made_by").and_then(|m| m.str("kind")), Some("token"), "{}", r.text());
    let t = fx.park("beat");
    // the token is revoked: for good
    let tok = fx.env.sys().tokens().unwrap().into_iter().find(|t| t.user == "dev1").expect("dev1's token");
    fx.env.sys().revoke_token(&tok.id, "test", "local").unwrap();
    api::tick_jobs_at(fx.api(), t + 5000);
    wait_for(&format!("the suspension; job {} runs {:?}", fx.job("beat").to_text(), fx.runs("beat").iter().map(|r| r.to_text()).collect::<Vec<_>>()), || fx.job("beat").boolean("suspended") == Some(true));
    let runs = fx.runs("beat");
    assert_eq!(runs.len(), 1, "one recorded run, not a ticking error: {:?}", runs.iter().map(|r| r.to_text()).collect::<Vec<_>>());
    assert_eq!(runs[0].str("status"), Some("error"), "{}", runs[0].to_text());
    assert_eq!(runs[0].get("error").and_then(|e| e.str("code")), Some("job.token_gone"), "{}", runs[0].to_text());
    // P11 (C8): the suspension is ONE audit entry, naming job.token_gone
    let audit = fx.env.elevated("admin1").get(&format!("{}/audit?page_size=1000", DB)).text();
    assert_eq!(audit.matches("job.token_gone").count(), 1, "{}", audit);
    // suspended: it has no next time and later ticks leave it alone
    assert!(fx.job("beat").get("next_at").is_none() || matches!(fx.job("beat").get("next_at"), Some(Json::Null)), "{}", fx.job("beat").to_text());
    api::tick_jobs_at(fx.api(), t + 3_600_000 * 3);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(fx.runs("beat").len(), 1);
    // a manual run by another developer: 409 with the reason
    let r = fx.other.post(&format!("{}/jobs/beat/run", DB), "{}");
    assert_eq!((r.status, r.code()), (409, "job.cannot_run".to_string()), "{}", r.text());
    assert_eq!(r.json().str("reason"), Some("job.token_gone"), "{}", r.text());
}

#[test]
fn a_job_whose_door_is_only_switched_off_is_skipped_once_per_cause_and_runs_again_when_it_is_back() {
    let fx = setup();
    let r = fx.dev.post(&format!("{}/jobs", DB), r#"{"id":"beat","program":"tick","schedule":"every 1 hours"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    // the person's api flag goes off: reversible
    fx.env.sys().set_api("dev1", false, "test").unwrap();
    let t = fx.park("beat");
    api::tick_jobs_at(fx.api(), t + 5000);
    wait_for("the skipped run", || fx.runs("beat").len() == 1);
    let runs = fx.runs("beat");
    assert_eq!(runs[0].str("status"), Some("skipped"), "{}", runs[0].to_text());
    assert_eq!(runs[0].get("error").and_then(|e| e.str("code")), Some("job.skipped.door_off"), "{}", runs[0].to_text());
    assert_ne!(fx.job("beat").boolean("suspended"), Some(true), "a reversible cause never suspends");
    assert_eq!(runs[0].get("error").and_then(|e| e.get("params")).and_then(|p| p.str("cause")), Some("person_api"), "{}", runs[0].to_text());
    let admin = fx.env.elevated("admin1");
    let skips_audited = |_: &Fx| admin.get(&format!("{}/audit?page_size=1000", DB)).text().matches("job.skipped.door_off").count();
    assert_eq!(skips_audited(&fx), 1, "the change of cause is one audit entry");
    // the same cause on the next time: EVERY skipped run is recorded (C23), the audit has no second entry
    let t2 = fx.park("beat");
    api::tick_jobs_at(fx.api(), t2 + 5000);
    wait_for("the second skipped run", || fx.runs("beat").len() == 2);
    assert!(fx.runs("beat").iter().all(|r| r.str("status") == Some("skipped") && r.get("error").and_then(|e| e.get("params")).and_then(|p| p.str("cause")) == Some("person_api")));
    assert_eq!(skips_audited(&fx), 1, "one audit entry per change of cause, not per run");
    // a changed cause (the database's api_enabled, the person's flag back on): the run says `db_api`, and the audit has a SECOND entry
    fx.env.sys().set_api("dev1", true, "test").unwrap();
    assert_eq!(admin.patch(&format!("{}/settings", DB), &[], r#"{"api_enabled":false}"#).status, 200);
    let direct = || {
        let dbh = fx.api().dbs.get("main").unwrap().unwrap();
        programs::jobs::runs(dbh.db.store().as_ref(), "beat", 50).unwrap()
    };
    let t4 = fx.park("beat");
    api::tick_jobs_at(fx.api(), t4 + 5000);
    wait_for("the third skipped run", || direct().len() == 3);
    let newest = direct().into_iter().next().unwrap();
    assert_eq!(newest.status, "skipped");
    let cause = text::json::parse(newest.error.as_deref().unwrap()).ok().and_then(|e| e.get("params").and_then(|p| p.str("cause").map(str::to_string)));
    assert_eq!(cause.as_deref(), Some("db_api"), "{:?}", newest.error);
    assert_eq!(skips_audited(&fx), 2, "a changed cause is a new audit entry");
    // C27: each entry names its cause
    let audit = admin.get(&format!("{}/audit?page_size=1000", DB)).text();
    assert!(audit.contains("person_api") && audit.contains("db_api"), "{}", audit);
    assert_eq!(admin.patch(&format!("{}/settings", DB), &[], r#"{"api_enabled":true}"#).status, 200);
    // back on: the job runs as scheduled
    let t3 = fx.park("beat");
    api::tick_jobs_at(fx.api(), t3 + 5000);
    wait_for("the run after the door came back", || fx.runs("beat").iter().any(|r| r.str("status") == Some("ok")));
}
