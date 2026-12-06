// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The scheduler, stage 1: the grammar and each refusal, next run times on ordinary days and on the
//! summer-time days of Europe/Paris and America/New_York (2026 and 2027), windows, and the failure rules
//! (overlap, missed runs, retries, the time limit) with a frozen clock.

use auth::{Level, Principal};
use crypto::SecretKey;
use oslayer::tz::Zone;
use programs::deploy::Registry;
use programs::jobs::{self, after_run, plan, Job, Missed, Plan, Policy, Running, Schedule, SkipWhy};
use programs::runner::Env;
use programs::schedule::{format_local, local_to_utc, parse_local_moment, Spec};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

fn zone(n: &str) -> Zone {
    Zone::parse(n).unwrap_or_else(|| panic!("the system's zone database has no {}", n))
}

/// The next `count` run times of `text` after the local moment `from`, in zone `z`, as the CLI prints them.
fn next(z: &str, text: &str, from: &str, count: usize) -> Vec<String> {
    let z = zone(z);
    let off = |t: i64| z.offset_at(t);
    let spec = Spec::parse(text).unwrap_or_else(|e| panic!("{}: {}", text, e));
    let from_ms = local_to_utc(parse_local_moment(from).unwrap(), &off) as u64 * 1000;
    spec.next_times(from_ms, count, &off).into_iter().map(|t| format_local((t / 1000) as i64, &off)).collect()
}

#[test]
fn every_form_parses_and_reads_back_the_same() {
    for (text, canon) in [
        ("every 15 minutes", "every 15 minutes"),
        ("every 1 minute", "every 1 minute"),
        ("every 90 minutes", "every 90 minutes"),
        ("every 2 hours", "every 2 hours"),
        ("EVERY 24 Hours", "every 24 hours"),
        ("hourly at :05", "hourly at :05"),
        ("daily 9:30", "daily 09:30"),
        ("weekdays 18:00", "weekdays 18:00"),
        ("weekly mon,wed 08:15", "weekly mon,wed 08:15"),
        ("weekly Friday,monday 08:15", "weekly mon,fri 08:15"),
        ("monthly 1 00:00", "monthly 1 00:00"),
        ("monthly 28 23:59", "monthly 28 23:59"),
        ("monthly last 12:00", "monthly last 12:00"),
        ("once 2027-02-28 04:05", "once 2027-02-28 04:05"),
        ("every 10 minutes between 08:00 and 18:00", "every 10 minutes between 08:00 and 18:00"),
        ("hourly at :30 between 22:00 and 06:00", "hourly at :30 between 22:00 and 06:00"),
        ("weekdays 09:00 between 08:00 and 10:00", "weekdays 09:00 between 08:00 and 10:00"),
        ("  daily   07:00  ", "daily 07:00"),
    ] {
        let s = Spec::parse(text).unwrap_or_else(|e| panic!("{}: {}", text, e));
        assert_eq!(s.text(), canon, "{}", text);
        assert_eq!(Spec::parse(&s.text()).unwrap(), s, "{} reads back", text);
        // and through the stored job form
        let j = Schedule::Spec(s.clone()).to_json();
        assert_eq!(Schedule::from_json(Some(&j)).unwrap(), Schedule::Spec(s));
    }
    // the older ways are kept, and a plain string is the grammar
    assert_eq!(Schedule::from_json(Some(&text::json::parse(r#"{"every_seconds":30}"#).unwrap())).unwrap(), Schedule::Every(30));
    assert_eq!(Schedule::from_json(Some(&text::json::parse(r#"{"daily":"06:15"}"#).unwrap())).unwrap(), Schedule::Daily(6 * 3600 + 15 * 60));
    assert!(matches!(Schedule::from_json(Some(&text::json::parse(r#""daily 06:15""#).unwrap())).unwrap(), Schedule::Spec(_)));
}

#[test]
fn every_refusal_names_the_problem() {
    for (text, says) in [
        ("", "empty"),
        ("fortnightly 09:00", "not a schedule"),
        ("every 0 minutes", "1 to 1440"),
        ("every 1441 minutes", "1 to 1440"),
        ("every 169 hours", "1 to 168"),
        ("every x minutes", "whole number"),
        ("every 5 days", "minutes or hours"),
        ("every 5", "every N minutes|hours"),
        ("hourly at 15", "hourly at :MM"),
        ("hourly", "hourly at :MM"),
        ("hourly at :60", ":00 to :59"),
        ("daily", "daily HH:MM"),
        ("daily 24:00", "not a time"),
        ("daily 09:60", "not a time"),
        ("daily 09:5", "not a time"),
        ("daily 0900", "not a time"),
        ("weekdays 9am", "not a time"),
        ("weekly 09:00", "weekly mon[,wed,...] HH:MM"),
        ("weekly funday 09:00", "not a day"),
        ("weekly mon,mon 09:00", "twice"),
        ("monthly 29 09:00", "1 to 28"),
        ("monthly 0 09:00", "1 to 28"),
        ("monthly 31 09:00", "1 to 28"),
        ("monthly first 09:00", "1 to 28"),
        ("once 2026-02-30 09:00", "not a real date"),
        ("once 2026-13-01 09:00", "not a real date"),
        ("once 26-01-01 09:00", "not a date"),
        ("once 2026-12-25", "once YYYY-MM-DD HH:MM"),
        ("once 2026-12-25 09:00 between 08:00 and 10:00", "no window"),
        ("daily 09:00 between 10:00 and 18:00", "outside the window"),
        ("daily 09:00 between 08:00", "window is"),
        ("daily 09:00 between 08:00 or 10:00", "window is"),
        ("every 5 minutes between 08:00 and 08:00", "different times"),
        ("every 5 minutes between 08:00 and 25:00", "not a time"),
        ("every 5 minutes between 08:00 and 18:00 daily", "window is"),
    ] {
        match Spec::parse(text) {
            Ok(s) => panic!("{:?} was accepted as {}", text, s.text()),
            Err(m) => assert!(m.contains(says), "{:?} refused with {:?}, which does not say {:?}", text, m, says),
        }
    }
}

#[test]
fn ordinary_days_in_utc_and_paris() {
    // daily, the next day when today's time has passed
    assert_eq!(next("UTC", "daily 09:00", "2026-06-10 08:59", 3), ["2026-06-10 09:00 +00:00", "2026-06-11 09:00 +00:00", "2026-06-12 09:00 +00:00"]);
    assert_eq!(next("UTC", "daily 09:00", "2026-06-10 09:00", 1), ["2026-06-11 09:00 +00:00"], "strictly after the moment");
    assert_eq!(next("Europe/Paris", "daily 09:00", "2026-01-10 12:00", 1), ["2026-01-11 09:00 +01:00"]);
    assert_eq!(next("Europe/Paris", "daily 09:00", "2026-07-10 12:00", 1), ["2026-07-11 09:00 +02:00"]);
    // 2026-06-12 is a Friday
    assert_eq!(next("UTC", "weekdays 09:00", "2026-06-12 10:00", 3), ["2026-06-15 09:00 +00:00", "2026-06-16 09:00 +00:00", "2026-06-17 09:00 +00:00"]);
    assert_eq!(next("UTC", "weekly mon,wed 09:30", "2026-06-12 10:00", 3), ["2026-06-15 09:30 +00:00", "2026-06-17 09:30 +00:00", "2026-06-22 09:30 +00:00"]);
    assert_eq!(next("UTC", "weekly sun 00:00", "2026-06-12 10:00", 2), ["2026-06-14 00:00 +00:00", "2026-06-21 00:00 +00:00"]);
    assert_eq!(next("UTC", "monthly 15 09:00", "2026-12-20 00:00", 3), ["2027-01-15 09:00 +00:00", "2027-02-15 09:00 +00:00", "2027-03-15 09:00 +00:00"]);
    assert_eq!(next("UTC", "hourly at :45", "2026-06-10 10:46", 3), ["2026-06-10 11:45 +00:00", "2026-06-10 12:45 +00:00", "2026-06-10 13:45 +00:00"]);
    // every N minutes counts elapsed time from the moment
    assert_eq!(next("UTC", "every 20 minutes", "2026-06-10 10:50", 3), ["2026-06-10 11:10 +00:00", "2026-06-10 11:30 +00:00", "2026-06-10 11:50 +00:00"]);
    assert_eq!(next("UTC", "every 2 hours", "2026-06-10 23:00", 2), ["2026-06-11 01:00 +00:00", "2026-06-11 03:00 +00:00"]);
    // once: one time, then none
    assert_eq!(next("UTC", "once 2026-12-25 08:00", "2026-11-24 00:00", 5), ["2026-12-25 08:00 +00:00"]);
    assert!(next("UTC", "once 2026-12-25 08:00", "2026-12-25 08:00", 5).is_empty());
}

#[test]
fn last_day_of_the_month_including_february_of_a_leap_year() {
    assert_eq!(next("Europe/Paris", "monthly last 23:30", "2028-02-01 00:00", 3), ["2028-02-29 23:30 +01:00", "2028-03-31 23:30 +02:00", "2028-04-30 23:30 +02:00"], "2028 is a leap year");
    assert_eq!(next("Europe/Paris", "monthly last 23:30", "2027-02-01 00:00", 2), ["2027-02-28 23:30 +01:00", "2027-03-31 23:30 +02:00"]);
    assert_eq!(next("UTC", "monthly last 23:30", "2026-02-01 00:00", 1), ["2026-02-28 23:30 +00:00"]);
    assert_eq!(next("UTC", "monthly last 23:30", "2100-02-01 00:00", 1), ["2100-02-28 23:30 +00:00"], "2100 is not a leap year");
    assert_eq!(next("UTC", "monthly 28 09:00", "2028-02-01 00:00", 2), ["2028-02-28 09:00 +00:00", "2028-03-28 09:00 +00:00"]);
}

#[test]
fn windows_cut_the_repeating_schedules() {
    assert_eq!(next("UTC", "every 15 minutes between 08:00 and 09:00", "2026-06-10 08:50", 4), ["2026-06-10 09:00 +00:00", "2026-06-11 08:00 +00:00", "2026-06-11 08:15 +00:00", "2026-06-11 08:30 +00:00"], "inclusive at the end; laid out from the start");
    assert_eq!(next("UTC", "every 2 hours between 08:00 and 18:00", "2026-06-10 00:00", 6), ["2026-06-10 08:00 +00:00", "2026-06-10 10:00 +00:00", "2026-06-10 12:00 +00:00", "2026-06-10 14:00 +00:00", "2026-06-10 16:00 +00:00", "2026-06-10 18:00 +00:00"]);
    assert_eq!(next("UTC", "every 7 hours between 08:00 and 18:00", "2026-06-10 00:00", 3), ["2026-06-10 08:00 +00:00", "2026-06-10 15:00 +00:00", "2026-06-11 08:00 +00:00"]);
    // a window across midnight
    assert_eq!(next("UTC", "hourly at :15 between 22:00 and 02:00", "2026-06-10 21:00", 5), ["2026-06-10 22:15 +00:00", "2026-06-10 23:15 +00:00", "2026-06-11 00:15 +00:00", "2026-06-11 01:15 +00:00", "2026-06-11 22:15 +00:00"]);
    assert_eq!(next("UTC", "every 30 minutes between 23:00 and 01:00", "2026-06-10 23:45", 4), ["2026-06-11 00:00 +00:00", "2026-06-11 00:30 +00:00", "2026-06-11 01:00 +00:00", "2026-06-11 23:00 +00:00"]);
    // the window starting an hour in, mid-hour
    assert_eq!(next("UTC", "hourly at :00 between 09:30 and 12:00", "2026-06-10 00:00", 3), ["2026-06-10 10:00 +00:00", "2026-06-10 11:00 +00:00", "2026-06-10 12:00 +00:00"]);
    // a once-a-day schedule inside its window, on weekdays only
    assert_eq!(next("UTC", "weekdays 09:00 between 08:00 and 10:00", "2026-06-12 10:00", 1), ["2026-06-15 09:00 +00:00"]);
}

#[test]
fn spring_forward_a_time_that_does_not_exist_runs_at_the_next_valid_minute() {
    // Paris: 2026-03-29 02:00 -> 03:00; 2027-03-28 02:00 -> 03:00
    assert_eq!(next("Europe/Paris", "daily 02:30", "2026-03-28 12:00", 3), ["2026-03-29 03:00 +02:00", "2026-03-30 02:30 +02:00", "2026-03-31 02:30 +02:00"]);
    assert_eq!(next("Europe/Paris", "daily 02:00", "2026-03-28 12:00", 1), ["2026-03-29 03:00 +02:00"], "the first minute of the gap too");
    assert_eq!(next("Europe/Paris", "daily 03:00", "2026-03-28 12:00", 2), ["2026-03-29 03:00 +02:00", "2026-03-30 03:00 +02:00"], "a time right after the jump runs once");
    assert_eq!(next("Europe/Paris", "daily 02:15", "2027-03-27 12:00", 2), ["2027-03-28 03:00 +02:00", "2027-03-29 02:15 +02:00"]);
    assert_eq!(next("Europe/Paris", "daily 01:59", "2026-03-28 12:00", 2), ["2026-03-29 01:59 +01:00", "2026-03-30 01:59 +02:00"]);
    // New York: 2026-03-08 02:00 -> 03:00; 2027-03-14 02:00 -> 03:00
    assert_eq!(next("America/New_York", "daily 02:30", "2026-03-07 12:00", 3), ["2026-03-08 03:00 -04:00", "2026-03-09 02:30 -04:00", "2026-03-10 02:30 -04:00"]);
    assert_eq!(next("America/New_York", "daily 02:30", "2027-03-13 12:00", 2), ["2027-03-14 03:00 -04:00", "2027-03-15 02:30 -04:00"]);
    assert_eq!(next("America/New_York", "weekdays 02:45", "2026-03-06 12:00", 2), ["2026-03-09 02:45 -04:00", "2026-03-10 02:45 -04:00"], "the 8th is a Sunday: nothing that day");
    // hourly at :30 skips no hour, and the lost hour's run happens at the jump
    assert_eq!(next("America/New_York", "hourly at :30", "2026-03-08 01:00", 3), ["2026-03-08 01:30 -05:00", "2026-03-08 03:00 -04:00", "2026-03-08 03:30 -04:00"]);
    // a window: every run lost in the gap lands on the jump, once
    assert_eq!(next("Europe/Paris", "every 15 minutes between 01:00 and 04:00", "2026-03-29 01:30", 3), ["2026-03-29 01:45 +01:00", "2026-03-29 03:00 +02:00", "2026-03-29 03:15 +02:00"]);
    // monthly and weekly times in the gap
    assert_eq!(next("Europe/Paris", "weekly sun 02:30", "2026-03-22 12:00", 2), ["2026-03-29 03:00 +02:00", "2026-04-05 02:30 +02:00"]);
}

#[test]
fn fall_back_a_time_that_happens_twice_runs_once() {
    // Paris: 2026-10-25 03:00 -> 02:00; 2027-10-31 03:00 -> 02:00
    assert_eq!(next("Europe/Paris", "daily 02:30", "2026-10-24 12:00", 3), ["2026-10-25 02:30 +02:00", "2026-10-26 02:30 +01:00", "2026-10-27 02:30 +01:00"]);
    // already past the first 02:30 (02:45 +02:00): the second 02:30 (+01:00) does not run
    let z = zone("Europe/Paris");
    let off = |t: i64| z.offset_at(t);
    let after_first = local_to_utc(parse_local_moment("2026-10-25 02:45").unwrap(), &off) as u64 * 1000;
    assert_eq!(format_local((after_first / 1000) as i64, &off), "2026-10-25 02:45 +02:00", "an ambiguous moment is its first occurrence");
    let s = Spec::parse("daily 02:30").unwrap();
    assert_eq!(format_local((s.next_after(after_first, &off).unwrap() / 1000) as i64, &off), "2026-10-26 02:30 +01:00");
    assert_eq!(next("Europe/Paris", "daily 02:30", "2027-10-30 12:00", 2), ["2027-10-31 02:30 +02:00", "2027-11-01 02:30 +01:00"]);
    // New York: 2026-11-01 02:00 -> 01:00; 2027-11-07 02:00 -> 01:00
    assert_eq!(next("America/New_York", "daily 01:30", "2026-10-31 12:00", 3), ["2026-11-01 01:30 -04:00", "2026-11-02 01:30 -05:00", "2026-11-03 01:30 -05:00"]);
    assert_eq!(next("America/New_York", "daily 01:30", "2027-11-06 12:00", 2), ["2027-11-07 01:30 -04:00", "2027-11-08 01:30 -05:00"]);
    // hourly at :30: the repeated 01:30 is one run
    assert_eq!(next("America/New_York", "hourly at :30", "2026-11-01 00:00", 3), ["2026-11-01 00:30 -04:00", "2026-11-01 01:30 -04:00", "2026-11-01 02:30 -05:00"]);
    // every N hours counts elapsed time: the extra hour is a real hour
    assert_eq!(next("America/New_York", "every 1 hours", "2026-11-01 00:30", 3), ["2026-11-01 01:30 -04:00", "2026-11-01 01:30 -05:00", "2026-11-01 02:30 -05:00"]);
}

fn job(next: Option<u64>, sched: &str) -> Job {
    Job { id: "j".into(), program: "p".into(), args: vec![], owner: "u".into(), schedule: Schedule::parse(sched).unwrap(), time_ms: None, output_bytes: None, created: 0, next, last_run: None }
}

const T0: u64 = 1_781_000_000_000; // a fixed "now"
const MIN: u64 = 60_000;

fn utc(t: i64) -> i32 {
    let _ = t;
    0
}

#[test]
fn overlap_and_missed_runs_are_decided_by_stated_rules() {
    let now = T0;
    let skip = Policy::default();
    let once = Policy { missed: Missed::RunOnce, ..Policy::default() };
    let j = job(Some(now - 1000), "every 5 minutes");
    assert_eq!(plan(&job(Some(now + 1), "every 5 minutes"), &skip, now, false, &utc), Plan::Idle);
    assert_eq!(plan(&job(None, "manual"), &skip, now, false, &utc), Plan::Idle);
    // just due: starts
    assert_eq!(plan(&j, &skip, now, false, &utc), Plan::Start { missed: false });
    // still running when the time comes: skipped, and the job moves on
    let want_next = j.schedule.next_after(now, &utc);
    assert_eq!(plan(&j, &skip, now, true, &utc), Plan::Skip { why: SkipWhy::Overlap, next: want_next });
    assert_eq!(want_next, Some(now + 5 * MIN));
    // a late tick (a minute) is not a missed run
    let late = job(Some(now - MIN), "every 5 minutes");
    assert_eq!(plan(&late, &skip, now, false, &utc), Plan::Start { missed: false });
    // the server was down for three days: skip (default) - one skip, not 864 catch-ups
    let down = job(Some(now - 3 * 86_400_000), "every 5 minutes");
    assert_eq!(plan(&down, &skip, now, false, &utc), Plan::Skip { why: SkipWhy::Missed, next: Some(now + 5 * MIN) });
    // run once: one start, never a burst; the next time is after now
    assert_eq!(plan(&down, &once, now, false, &utc), Plan::Start { missed: true });
    // overlap wins over missed (nothing starts while a run is going)
    assert!(matches!(plan(&down, &once, now, true, &utc), Plan::Skip { why: SkipWhy::Overlap, .. }));
    // a missed `once` has no next time
    let o = job(Some(now - 3 * 86_400_000), "once 2026-06-01 08:00");
    assert_eq!(plan(&o, &skip, now, false, &utc), Plan::Skip { why: SkipWhy::Missed, next: None });
}

#[test]
fn retries_grow_and_the_scheduled_time_takes_over() {
    let fin = T0;
    let p = Policy { retries: 3, retry_wait_secs: 60, ..Policy::default() };
    // no retries by default
    assert_eq!(after_run(&Policy::default(), true, fin, Some(fin + 3_600_000)), (Some(fin + 3_600_000), Some(0)));
    // a failure: retry 1 after 60 s, 2 after 120 s, 3 after 240 s, then give up
    let step = |attempt: u32| after_run(&Policy { attempt, ..p.clone() }, true, fin, Some(fin + 86_400_000));
    assert_eq!(step(0), (Some(fin + 60_000), Some(1)));
    assert_eq!(step(1), (Some(fin + 120_000), Some(2)));
    assert_eq!(step(2), (Some(fin + 240_000), Some(3)));
    assert_eq!(step(3), (Some(fin + 86_400_000), Some(0)), "out of retries: the scheduled time, count cleared");
    // a success clears the count and keeps the scheduled time
    assert_eq!(after_run(&Policy { attempt: 2, ..p.clone() }, false, fin, Some(fin + 86_400_000)), (Some(fin + 86_400_000), Some(0)));
    // the next scheduled time comes before the retry: that one wins, the count restarts
    assert_eq!(after_run(&p, true, fin, Some(fin + 30_000)), (Some(fin + 30_000), Some(0)));
    // a job with no schedule (a once that ran) still retries
    assert_eq!(after_run(&p, true, fin, None), (Some(fin + 60_000), Some(1)));
    // the wait never passes a day
    let big = Policy { retry_wait_secs: 80_000, ..p };
    assert_eq!(big.wait_for(5), 86_400);
    assert!(Policy { retries: 11, ..Policy::default() }.validate().is_err());
    assert!(Policy { retry_wait_secs: 0, ..Policy::default() }.validate().is_err());
}

static N: AtomicU32 = AtomicU32::new(0);

struct Tmp {
    dir: PathBuf,
    db: Arc<db::Database>,
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn mkdb() -> Tmp {
    let dir = PathBuf::from(format!("/tmp/tfmd-sched-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    Tmp { dir, db: Arc::new(db) }
}

fn principal() -> Principal {
    Principal { user: "dev".into(), level: Level::Developer, files: BTreeMap::new(), decrypt: BTreeMap::new(), token: None, ai: false, os: false, elevated: false, raw_read: false }
}

#[test]
fn a_paused_database_skips_every_run_that_comes_due_and_never_runs_it_later() {
    let t = mkdb();
    let now = T0;
    for (id, next) in [("late", now - 5000), ("long_ago", now - 3 * 86_400_000), ("later", now + 60_000)] {
        let mut j = job(Some(next), "every 5 minutes");
        j.id = id.into();
        jobs::save_with_policy(&t.db, &j, Some(&Policy { missed: Missed::RunOnce, ..Policy::default() }), "tester", "test").unwrap();
    }
    // even a job that says `run once` for a missed run is skipped while the jobs are paused
    assert_eq!(jobs::tick_paused(&t.db, now, &utc, "test").unwrap(), 2);
    let store = t.db.store();
    for id in ["late", "long_ago"] {
        let runs = jobs::runs(store.as_ref(), id, 10).unwrap();
        assert_eq!(runs.len(), 1, "{}", id);
        assert_eq!((runs[0].status, runs[0].actor.as_str()), ("skipped", "scheduler"));
        assert!(runs[0].error.as_deref().unwrap().contains("job.skipped.paused"), "{:?}", runs[0].error);
        let j = jobs::get(store.as_ref(), id).unwrap().unwrap();
        assert_eq!((j.next, j.last_run), (Some(now + 5 * MIN), None), "{} moved on and was not counted as run", id);
    }
    assert!(jobs::runs(store.as_ref(), "later", 10).unwrap().is_empty(), "a job not yet due is left alone");
    // the next pass, with nothing due, does nothing
    assert_eq!(jobs::tick_paused(&t.db, now, &utc, "test").unwrap(), 0);
}

#[test]
fn a_tick_records_each_skip_and_hands_over_only_what_starts() {
    let t = mkdb();
    let now = T0;
    let running = Running::default();
    let mk = |id: &str, next: u64, pol: Option<Policy>| {
        let mut j = job(Some(next), "every 5 minutes");
        j.id = id.into();
        jobs::save_with_policy(&t.db, &j, pol.as_ref(), "tester", "test").unwrap();
    };
    mk("busy", now - 1000, None);
    mk("down", now - 3 * 86_400_000, None);
    mk("again", now - 3 * 86_400_000, Some(Policy { missed: Missed::RunOnce, ..Policy::default() }));
    mk("fine", now - 5000, None);
    mk("later", now + 60_000, None);
    let _token = running.begin("busy");
    let mut started: Vec<(String, bool)> = Vec::new();
    let (s, k) = jobs::tick(&t.db, &running, now, &utc, "test", &mut |j, m| started.push((j.id.clone(), m))).unwrap();
    started.sort();
    assert_eq!((s, k), (2, 2));
    assert_eq!(started, [("again".to_string(), true), ("fine".to_string(), false)]);
    let store = t.db.store();
    for (id, code) in [("busy", "job.skipped.overlap"), ("down", "job.skipped.missed")] {
        let runs = jobs::runs(store.as_ref(), id, 10).unwrap();
        assert_eq!(runs.len(), 1, "{}", id);
        assert_eq!((runs[0].status, runs[0].attempt, runs[0].actor.as_str()), ("skipped", 0, "scheduler"));
        assert!(runs[0].error.as_deref().unwrap().contains(code), "{:?}", runs[0].error);
        let j = jobs::get(store.as_ref(), id).unwrap().unwrap();
        assert_eq!((j.next, j.last_run), (Some(now + 5 * MIN), None), "{} moved on and was not counted as run", id);
    }
    // nothing recorded for the ones that start (execute records them) or the one not due
    assert!(jobs::runs(store.as_ref(), "fine", 10).unwrap().is_empty());
    assert!(jobs::runs(store.as_ref(), "later", 10).unwrap().is_empty());
    // the settings persist; a removed job takes them along
    assert_eq!(jobs::policy(store.as_ref(), "again").unwrap().missed, Missed::RunOnce);
    assert!(jobs::remove(&t.db, "again", "tester", "test").unwrap());
    assert_eq!(jobs::policy(store.as_ref(), "again").unwrap(), Policy::default());
}

#[test]
fn a_failed_scheduled_run_is_retried_then_given_up_and_a_run_over_its_limit_is_stopped() {
    let t = mkdb();
    let reg = Registry::new(t.db.catalog().scope);
    let bundle = vec![("boom".to_string(), "x = 1 / 0\nstop\n".to_string()), ("spin".to_string(), "n = 0\nloop\n   n = n + 1\nrepeat\nstop\n".to_string()), ("fine".to_string(), "print 'ok'\nstop\n".to_string())];
    reg.deploy(&t.db, &bundle, "tester", "local", t.db.catalog().state().version).unwrap();
    let p = principal();
    let env = Env::default();
    let run = |id: &str, trigger: &str, far: u64| {
        let j = jobs::get(t.db.store().as_ref(), id).unwrap().unwrap();
        jobs::execute(&j, jobs::Exec { db: &t.db, registry: &reg, catalog_version: t.db.catalog().state().version, principal: &p, env: &env, denied_files: vec![], utc_offset: 0, client: "test", cancel: None, trigger, user_locale: None, log: None }, Some(far)).unwrap()
    };
    let far = programs_now() + 86_400_000;
    let mk = |id: &str, program: &str, time_ms: Option<u64>, pol: Policy| {
        let mut j = job(Some(far), "daily 03:00");
        j.id = id.into();
        j.program = program.into();
        j.time_ms = time_ms;
        jobs::save_with_policy(&t.db, &j, Some(&pol), "tester", "test").unwrap();
    };
    mk("fails", "boom", None, Policy { retries: 2, retry_wait_secs: 60, ..Policy::default() });
    let state = |id: &str| (jobs::get(t.db.store().as_ref(), id).unwrap().unwrap(), jobs::policy(t.db.store().as_ref(), id).unwrap());
    let r1 = run("fails", "schedule", far);
    assert_eq!((r1.status, r1.attempt), ("error", 1));
    let (j, pol) = state("fails");
    assert_eq!(pol.attempt, 1);
    let wait = j.next.unwrap() - r1.finished;
    assert_eq!(wait, 60_000, "the first retry comes after the first wait");
    let r2 = run("fails", "schedule", far);
    assert_eq!((r2.status, r2.attempt), ("error", 2));
    let (j, pol) = state("fails");
    assert_eq!((pol.attempt, j.next.unwrap() - r2.finished), (2, 120_000), "the wait doubles");
    let r3 = run("fails", "schedule", far);
    assert_eq!((r3.status, r3.attempt), ("error", 3));
    let (j, pol) = state("fails");
    assert_eq!((pol.attempt, j.next), (0, Some(far)), "out of retries: back to the schedule");
    assert_eq!(jobs::runs(t.db.store().as_ref(), "fails", 10).unwrap().len(), 3);

    // a manual run never retries and leaves the count alone
    let m = run("fails", "manual (test)", far);
    assert_eq!((m.status, m.attempt), ("error", 1));
    assert_eq!(state("fails").1.attempt, 0);

    // no retries by default: one failure, back to the schedule
    mk("once-only", "boom", None, Policy::default());
    run("once-only", "schedule", far);
    assert_eq!(state("once-only").0.next, Some(far));

    // a success after a failure clears the count
    mk("heals", "boom", None, Policy { retries: 2, ..Policy::default() });
    run("heals", "schedule", far);
    assert_eq!(state("heals").1.attempt, 1);
    let mut j = state("heals").0;
    j.program = "fine".into();
    jobs::save(&t.db, &j, "tester", "test").unwrap();
    let ok = run("heals", "schedule", far);
    assert_eq!((ok.status, ok.attempt), ("ok", 2));
    assert_eq!((state("heals").1.attempt, state("heals").0.next), (0, Some(far)));

    // the time limit: stopped and recorded as such, and it counts as a failure for the retries
    mk("slow", "spin", Some(150), Policy { retries: 1, ..Policy::default() });
    let s = run("slow", "schedule", far);
    assert_eq!(s.status, "timeout");
    assert!(s.error.as_deref().unwrap().contains("sys.limit.time"), "{:?}", s.error);
    assert!(s.finished - s.started < 5000, "the run was stopped");
    assert_eq!(state("slow").1.attempt, 1);
    assert_eq!(jobs::runs(t.db.store().as_ref(), "slow", 1).unwrap()[0].status, "timeout");
}

/// A job runs with the grants of its owner and no more: what the owner's grant leaves out is refused INSIDE the job, with the
/// same words as for a person (docs/scheduler.md: "as the person who defined it, with that person's grants as they stand when it runs").
#[test]
fn a_job_reads_and_writes_only_what_its_owners_grants_allow() {
    use auth::{Right, Rights};
    let t = mkdb();
    for f in ["CUSTOMERS", "ORDERS"] {
        t.db.catalog().apply("tester", "test", &text::json::parse(&format!(r#"{{"op":"create_file","file":"{}"}}"#, f)).unwrap()).unwrap();
    }
    let reg = Registry::new(t.db.catalog().scope);
    let bundle = vec![
        ("read_customers".to_string(), "r = read_or_new(CUSTOMERS, 'c1')\nprint 'customers ok'\nstop\n".to_string()),
        ("read_orders".to_string(), "r = read_or_new(ORDERS, 'o1')\nprint 'orders read'\nstop\n".to_string()),
        ("write_customers".to_string(), "write 'x' to CUSTOMERS, 'c9'\nprint 'customers written'\nstop\n".to_string()),
    ];
    reg.deploy(&t.db, &bundle, "tester", "local", t.db.catalog().state().version).unwrap();
    // an owner whose grant names CUSTOMERS (read) and nothing else: ORDERS is not named, so it gives no rights
    let mut files = BTreeMap::new();
    files.insert("CUSTOMERS".to_string(), Rights::of(&[Right::Read]));
    assert_eq!(auth::model::narrowing_words(&files).as_deref(), Some("only CUSTOMERS (read)"));
    let owner = Principal { user: "bob".into(), level: Level::User, files, decrypt: BTreeMap::new(), token: None, ai: false, os: false, elevated: false, raw_read: false };
    let env = Env::default();
    let far = programs_now() + 86_400_000;
    let run = |program: &str, p: &Principal| {
        let mut j = job(Some(far), "daily 03:00");
        j.id = format!("j_{}", program);
        j.program = program.into();
        j.owner = p.user.clone();
        jobs::save(&t.db, &j, "tester", "test").unwrap();
        jobs::execute(&j, jobs::Exec { db: &t.db, registry: &reg, catalog_version: t.db.catalog().state().version, principal: p, env: &env, denied_files: vec![], utc_offset: 0, client: "test", cancel: None, trigger: "schedule", user_locale: None, log: None }, Some(far)).unwrap()
    };
    // the allowed case
    let ok = run("read_customers", &owner);
    assert_eq!((ok.status, ok.output.as_str()), ("ok", "customers ok\n"), "{:?}", ok.error);
    // the refusals, inside the job: a file the grant leaves at nothing, and a right the grant does not give
    let r = run("read_orders", &owner);
    assert_eq!(r.status, "error", "the job read ORDERS: {:?}", r.output);
    assert!(r.error.as_deref().unwrap_or("").contains("may not read it"), "{:?}", r.error);
    assert!(!r.output.contains("orders read"));
    let w = run("write_customers", &owner);
    assert_eq!(w.status, "error", "{:?}", w.output);
    assert!(w.error.as_deref().unwrap_or("").contains("may not write it"), "{:?}", w.error);
    // and the same job program run by a person with no narrowing is allowed: it is the owner's grants that decide
    let free = Principal { user: "alice".into(), level: Level::Developer, files: BTreeMap::new(), decrypt: BTreeMap::new(), token: None, ai: false, os: false, elevated: false, raw_read: false };
    assert_eq!(run("read_orders", &free).status, "ok");
}

fn programs_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}
