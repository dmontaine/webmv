// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Self-configuration stages 1 and 2a through the API (`cleanroom/shared/selfconfig-names.md`, each test names its rows): the capacity,
//! usage and health routes and their gate, the derived settings and their pins, the limits rows, heavy work by slots (a request waits for a
//! slot, then `503 server.busy`; nothing runs more than the slots), the heavy mark of a handler and of a computed field, the light memory
//! limit, and the defect of a computed field that read as an empty value past the limit.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

/// A server whose heavy requests wait `wait_ms` for a slot, with its log kept.
fn env_with(wait_ms: u64, log: Arc<Mutex<Vec<String>>>) -> Env {
    // (the process runs formulas as `wmv` does)
    basic_vm::computed::install_default();
    let e = Env::with(Opts {
        cfg: Box::new(move |c| {
            c.api.heavy_wait_ms = wait_ms;
            let log = log.clone();
            c.api.log = Some(Arc::new(move |l: &str| log.lock().unwrap().push(l.to_string())));
        }),
        ..Opts::default()
    });
    e.sys().set_developers_promote("main", true, "test", "local").unwrap();
    e
}

fn quiet_env() -> Env {
    env_with(700, Arc::new(Mutex::new(Vec::new())))
}

/// The same caller on another thread.
fn dup(c: &Client) -> Client {
    Client { sock: c.sock.clone(), bearer: c.bearer.clone(), cookie: c.cookie.clone(), csrf: c.csrf.clone() }
}

fn pin(admin: &Client, body: &str) -> Resp {
    admin.send("PATCH", "/api/v1/system/settings", &[], Some(body))
}

#[test]
fn rows_41_43_the_capacity_usage_and_health_routes_are_an_admins_in_admin_mode() {
    let env = quiet_env();
    let anon = env.client();
    let dev = env.token_client("dev1", Level::Developer);
    let mut admin_outside = env.client();
    // (a second factor code works once: this person signs in with the next step's, the one in admin mode below with the present one)
    assert_eq!(admin_outside.sign_in_fully_at("admin1", -1).status, 200);
    for path in ["capacity", "usage", "health"] {
        let p = format!("/api/v1/system/{}", path);
        assert_eq!(anon.get(&p).status, 401, "{}", path);
        let r = dev.get(&p);
        assert_eq!((r.status, r.reason().as_str()), (403, "role"), "{} {}", path, r.text());
        let r = admin_outside.get(&p);
        assert_eq!((r.status, r.reason().as_str()), (403, "admin_mode"), "{} {}", path, r.text());
    }
    let admin = env.elevated("admin1");
    // row 13: the document and its four members; row 14: the server's own reading; row 15-21 the machine
    let r = admin.get("/api/v1/system/capacity");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    for k in ["source", "machine", "derived", "estimate"] {
        assert!(j.get(k).is_some(), "{} in {}", k, r.text());
    }
    assert_eq!(j.str("source"), Some("server"));
    let m = j.get("machine").unwrap();
    assert!(m.num("cpus").unwrap() >= 1 && m.num("memory_bytes").unwrap() > 64 << 20 && m.num("memory_free_bytes").is_some());
    for k in ["open_files_limit", "overcommit_memory", "cgroup", "pressure", "disk", "measured_at", "conditions", "locked_memory_limit_bytes"] {
        assert!(m.get(k).is_some(), "machine.{} in {}", k, r.text());
    }
    let disk = m.get("disk").unwrap();
    for k in ["kind", "fs_type", "size_bytes", "free_bytes", "commit_median_seconds", "commit_p99_seconds"] {
        assert!(disk.get(k).is_some(), "machine.disk.{}", k);
    }
    // rows 27-33: one entry for each derived setting, with the members of row 28; the inputs of rows 30-33
    let d = j.get("derived").unwrap();
    for (name, inputs) in [
        ("heavy_slots", &["cpus", "memory_bytes", "baseline_bytes", "heavy_share_bytes", "run_cost_bytes"][..]),
        ("http_workers", &["cpus", "open_files_limit"][..]),
        ("http_wait_queue", &["http_workers", "open_files_limit"][..]),
    ] {
        let e = d.get(name).unwrap_or_else(|| panic!("derived.{} in {}", name, r.text()));
        assert!(e.num("value").unwrap() >= 1 && e.str("formula").is_some_and(|f| !f.is_empty()) && e.str("source") == Some("auto"), "{}", r.text());
        for i in inputs {
            assert!(e.get("inputs").unwrap().num(i).is_some(), "{}.inputs.{} in {}", name, i, r.text());
        }
        assert!(e.get("pinned").is_none() && e.get("held_to").is_none(), "an unpinned value has no pin members");
    }
    // row 33 / N12: the queue is four times the workers
    assert_eq!(d.get("http_wait_queue").unwrap().num("value").unwrap(), 4 * d.get("http_workers").unwrap().num("value").unwrap());
    // row 34-35: the estimate waits for a measurement
    let est = j.get("estimate").unwrap();
    assert!(matches!(est.get("people_at_once"), Some(Json::Null)) && est.num("heavy_at_once") == d.get("heavy_slots").unwrap().num("value"));
    // row 43: the health items are {items, next: null}
    let h = admin.get("/api/v1/system/health").json();
    assert!(matches!(h.get("items"), Some(Json::Arr(_))) && matches!(h.get("next"), Some(Json::Null)));
    // row 42: the usage
    let u = admin.get("/api/v1/system/usage").json();
    let heavy = u.get("heavy").expect("heavy");
    for k in ["running", "waiting", "max", "started", "dropped", "peak_running", "peak_waiting", "by_principal"] {
        assert!(heavy.get(k).is_some(), "heavy.{} in {}", k, u.to_text());
    }
    // W0 (no terminal applications): a run never waits for a line, so nothing is parked
    for k in ["parked", "parked_bytes"] {
        assert!(heavy.get(k).is_none(), "heavy.{} is gone: {}", k, u.to_text());
    }
}

#[test]
fn rows_44_45_54_58_57_the_derived_settings_take_a_count_or_auto_and_the_old_names_are_refused_naming_the_new() {
    let env = quiet_env();
    let admin = env.elevated("admin1");
    let dev = env.token_client("dev1", Level::Developer);
    let s = admin.get("/api/v1/system/settings").json();
    for n in ["heavy_slots", "http_workers", "http_wait_queue"] {
        assert_eq!(s.str(n), Some("auto"), "{} is auto as delivered", n);
    }
    // a pin is a number; the answer is the settings document
    let r = pin(&admin, r#"{"heavy_slots": 1}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().num("heavy_slots"), Some(1));
    let r = pin(&admin, r#"{"heavy_slots": "auto", "http_workers": 8}"#);
    assert_eq!((r.status, r.json().str("heavy_slots").map(str::to_string), r.json().num("http_workers")), (200, Some("auto".into()), Some(8)));
    // row 57: nothing but a whole number in the range, or auto
    for (body, name) in [(r#"{"heavy_slots": 0}"#, "heavy_slots"), (r#"{"heavy_slots": -1}"#, "heavy_slots"), (r#"{"heavy_slots": 1.5}"#, "heavy_slots"), (r#"{"heavy_slots": "lots"}"#, "heavy_slots"), (r#"{"heavy_slots": 257}"#, "heavy_slots"), (r#"{"http_workers": 3}"#, "http_workers"), (r#"{"http_wait_queue": 15}"#, "http_wait_queue"), (r#"{"http_wait_queue": 65537}"#, "http_wait_queue")] {
        let r = pin(&admin, body);
        assert_eq!((r.status, r.code().as_str()), (422, "settings.invalid"), "{} {}", body, r.text());
        assert_eq!(r.json().str("setting"), Some(name), "{}", r.text());
    }
    // row 58 / N17: an old name is refused naming the new, and no name is re-cased
    for (old, new) in [("max_parallel_runs", "heavy_slots"), ("wait_queue", "http_wait_queue")] {
        let r = pin(&admin, &format!(r#"{{"{}": 3}}"#, old));
        assert_eq!((r.status, r.code().as_str()), (422, "settings.invalid"), "{}", r.text());
        let detail = r.json().str("detail").unwrap_or("").to_string();
        assert!(detail.contains(&format!("{} is now {}", old, new)), "{}", detail);
        assert_eq!(r.json().str("setting"), Some(old));
    }
    // row 59: not settings
    for name in ["parallel_writers", "mmap_size", "memory_budget_bytes", "page_cache_bytes"] {
        let r = pin(&admin, &format!(r#"{{"{}": 3}}"#, name));
        assert_eq!((r.status, r.code().as_str()), (422, "settings.invalid"), "{}", name);
    }
    // a developer may not change them; the audit says `auto` where it was or becomes auto (row 91)
    let r = dev.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"heavy_slots": 2}"#));
    assert_eq!(r.status, 403);
    assert_eq!(pin(&admin, r#"{"heavy_slots": 1}"#).status, 200);
    assert_eq!(pin(&admin, r#"{"heavy_slots": "auto"}"#).status, 200);
    let mut audit = String::new();
    let mut cursor = String::new();
    loop {
        let r = admin.get(&format!("/api/v1/system/audit?page_size=100{}", cursor)).json();
        audit.push_str(&r.to_text());
        match r.str("next") {
            Some(n) => cursor = format!("&cursor={}", n),
            None => break,
        }
    }
    assert!(audit.contains("heavy_slots 1 (was auto)") && audit.contains("heavy_slots auto (was 1)"), "{}", audit);
    // a pin is what the capacity document says, and a pin above what memory allows is held to it (row 29) with a health item (row 84)
    assert_eq!(pin(&admin, r#"{"heavy_slots": 256}"#).status, 200);
    let cap = admin.get("/api/v1/system/capacity").json();
    let hs = cap.get("derived").unwrap().get("heavy_slots").unwrap().clone();
    assert_eq!(hs.str("source"), Some("pinned"));
    let value = hs.num("value").unwrap();
    if value < 256 {
        assert_eq!((hs.num("pinned"), hs.num("held_to"), hs.str("held_by")), (Some(256), Some(value), Some("memory")), "{}", hs.to_text());
        // (DF-43: each request re-derives from the server's own resident memory, which moves between two requests; near a boundary
        // the held value moves by at most 1 (Fable's bound: RSS drift is capped against a halved share and a run cost of at least
        // 256 MiB).  The case where it would no longer be held at all needs roughly 128 GB - not asserted.)
        let h = admin.get("/api/v1/system/health").json();
        let item = h.arr("items").and_then(|a| a.iter().find(|i| i.str("code") == Some("pin_held") && i.str("setting") == Some("heavy_slots")).cloned());
        let item = item.unwrap_or_else(|| panic!("no pin_held item for heavy_slots: {}", h.to_text()));
        let detail = item.str("detail").unwrap_or("").to_string();
        let n = detail.strip_prefix("pinned 256, held to ").and_then(|r| r.strip_suffix(": memory")).and_then(|n| n.parse::<u64>().ok());
        let n = n.unwrap_or_else(|| panic!("detail not `pinned 256, held to N: memory`: {}", detail));
        assert!(n.abs_diff(value) <= 1, "health held to {}, capacity {}: {}", n, value, h.to_text());
    }
    assert_eq!(pin(&admin, r#"{"heavy_slots": "auto", "http_workers": "auto"}"#).status, 200);
    let items = admin.get("/api/v1/system/health").text();
    assert!(!items.contains("pin_held"), "{}", items);
}

#[test]
fn rows_61_68_the_limits_rows_of_the_sizing() {
    let env = quiet_env();
    let dev = env.token_client("dev1", Level::Developer);
    let r = dev.get("/api/v1/system/limits");
    assert_eq!(r.status, 200);
    let items = match r.json().get("items") {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!("{}", r.text()),
    };
    let row = |id: &str| items.iter().find(|i| i.str("id") == Some(id)).cloned().unwrap_or_else(|| panic!("no row {}", id));
    // row 61, 62, 63, 64: the fixed rows
    for (id, v) in [("run.light_memory", 33_554_432u64), ("run.memory", 268_435_456), ("run.seconds", 30), ("run.wait_seconds", 60)] {
        let l = row(id);
        assert_eq!((l.num("value"), l.get("source").unwrap().str("kind")), (Some(v), Some("constant")), "{}", id);
    }
    // row 65-68: the rows worked out from the machine: kind auto, the setting, the range, the value now
    for (id, setting, min, max) in [("http.workers", "http_workers", 4u64, 1024u64), ("http.queue", "http_wait_queue", 16, 65536), ("run.heavy_slots", "heavy_slots", 1, 256)] {
        let l = row(id);
        let s = l.get("source").unwrap();
        assert_eq!((s.str("kind"), s.str("setting"), s.num("min"), s.num("max")), (Some("auto"), Some(setting), Some(min), Some(max)), "{}", id);
        assert!(s.str("detail").is_some_and(|d| !d.is_empty()) && l.num("value").is_some(), "{}", l.to_text());
    }
    assert_eq!(row("http.queue").num("value"), Some(4 * row("http.workers").num("value").unwrap()));
    // row 69: the 'derived' rows of before are untouched
    assert!(items.iter().any(|i| i.get("source").unwrap().str("kind") == Some("derived")));
}

const SPIN: &str = "subroutine spin(n as text) api\n   x = 0\n   loop\n      x += 1\n   repeat\n   return\nend\n";
const QUICK: &str = "subroutine quick(n as text, out as text out) api\n   out = 'done ':n\n   return\nend\n";

fn deploy(dev: &Client, programs: &[(&str, &str)], files: &[(&str, &str)]) {
    let p: Vec<String> = programs.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}},\"files\":{{{}}}}}", p.join(","), f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
}

fn call(c: &Client, name: &str, secs: &str) -> Resp {
    c.post(&format!("{}/call/{}", DB, name), &format!(r#"{{"args":{{"n":"x"}},"limits":{{"time_seconds":{}}}}}"#, secs))
}

#[test]
fn rows_47_49_50_72_75_76_77_97_a_heavy_request_waits_for_its_slot_and_is_refused_busy_past_the_wait() {
    let env = quiet_env();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    deploy(&dev, &[("spin", SPIN), ("quick", QUICK)], &[]);
    assert_eq!(pin(&admin, r#"{"heavy_slots": 1}"#).status, 200);
    let t0 = Instant::now();
    // one holds the only slot for 0.45 s (its own time limit ends it: 422 sys.limit.time); a second waits for it and then runs
    let (a, b) = (dup(&dev), dup(&dev));
    let h1 = std::thread::spawn(move || call(&a, "spin", "0.45"));
    std::thread::sleep(Duration::from_millis(120));
    let h2 = std::thread::spawn(move || {
        let t = Instant::now();
        let r = call(&b, "quick", "5");
        (r, t.elapsed())
    });
    let (r1, (r2, waited)) = (h1.join().unwrap(), h2.join().unwrap());
    assert_eq!((r1.status, r1.code().as_str()), (422, "sys.limit.time"), "{}", r1.text());
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert!(waited >= Duration::from_millis(200), "the second request waited for the slot: {:?}", waited);
    // the wait is never part of a run's time: the quick call has a 5 s limit and the wait is not counted against it (it finished at all)
    let u = admin.get("/api/v1/system/usage").json();
    let h = u.get("heavy").unwrap();
    assert_eq!((h.num("max"), h.num("running"), h.num("peak_running"), h.num("started")), (Some(1), Some(0), Some(1), Some(2)), "{}", u.to_text());
    assert!(h.num("peak_waiting").unwrap() >= 1, "{}", u.to_text());
    assert!(h.get("by_principal").unwrap().num("running").is_none(), "nothing is held now: {}", u.to_text());
    // row 76-77: past the wait (0.7 s) the second is refused BEFORE it ran, with a Retry-After of 2 to 5 seconds
    let a = dup(&dev);
    let long = std::thread::spawn(move || call(&a, "spin", "2"));
    std::thread::sleep(Duration::from_millis(150));
    let t = Instant::now();
    let r = call(&dev, "quick", "5");
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    assert!(t.elapsed() >= Duration::from_millis(600) && t.elapsed() < Duration::from_millis(2500), "{:?}", t.elapsed());
    let ra: u64 = r.header("retry-after").expect("Retry-After").parse().unwrap();
    assert!((2..=5).contains(&ra), "{}", ra);
    // `server.busy` is a registry problem
    assert!(env.client().get("/api/v1/problems").text().contains("\"server.busy\""));
    // the slot is given back and the server lives: the same call runs again once the long run ends
    assert_eq!(long.join().unwrap().code(), "sys.limit.time");
    assert_eq!(call(&dev, "quick", "5").status, 200);
    assert!(t0.elapsed() < Duration::from_secs(15));
}

#[test]
fn rows_6_7_a_pin_of_heavy_slots_is_followed_at_once_and_never_more_run_than_the_slots() {
    let env = quiet_env();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    deploy(&dev, &[("spin", SPIN), ("quick", QUICK)], &[]);
    assert_eq!(pin(&admin, r#"{"heavy_slots": 2}"#).status, 200);
    // the pin is the server's number as soon as it is set (the API refreshes the machine reading after the next tick: ask for the capacity)
    let cap = admin.get("/api/v1/system/capacity").json();
    let v = cap.get("derived").unwrap().get("heavy_slots").unwrap().num("value").unwrap();
    assert!(v >= 1 && v <= 2, "{}", v);
    if v == 2 {
        // four spinning calls of 0.4 s each with two slots: two at a time, the others wait; the peak running is the number of slots
        let mut hs = Vec::new();
        for _ in 0..4 {
            let c = dup(&dev);
            hs.push(std::thread::spawn(move || call(&c, "spin", "0.4")));
        }
        let rs: Vec<Resp> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        // (the wait is 0.7 s: of four 0.4 s runs, the third and the fourth start after 0.4 s and finish in time or are told busy)
        assert!(rs.iter().all(|r| r.code() == "sys.limit.time" || r.code() == "server.busy"), "{:?}", rs.iter().map(|r| r.text()).collect::<Vec<_>>());
        let u = admin.get("/api/v1/system/usage").json();
        assert_eq!(u.get("heavy").unwrap().num("peak_running"), Some(2), "{}", u.to_text());
    }
}

#[test]
fn row_104_a_lone_persons_burst_fills_the_bound_and_another_person_with_no_place_is_admitted_beside_it() {
    // fix 2 item 2: 16 workers -> a bound of 8; ann sends 8 spinning runs (every one is served: 422 sys.limit.time, never 503); bob's single
    // run beside them is the ninth place and finishes 200; a second run of bob's while the bound is full is `503 server.busy`
    basic_vm::computed::install_default();
    let env = Env::with(Opts {
        cfg: Box::new(|c| {
            c.api.heavy_wait_ms = 20000;
            c.limits.workers = 16;
        }),
        ..Opts::default()
    });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    let bob = env.token_client("dev2", Level::Developer);
    let admin = env.elevated("admin1");
    deploy(&dev, &[("spin", SPIN), ("quick", QUICK)], &[]);
    assert_eq!(pin(&admin, r#"{"heavy_slots": 2, "http_workers": 16}"#).status, 200);
    let cap = admin.get("/api/v1/system/capacity").json();
    assert_eq!(cap.get("derived").unwrap().get("heavy_slots").unwrap().num("value"), Some(2));
    let ann: Vec<_> = (0..8)
        .map(|_| {
            let c = dup(&dev);
            std::thread::spawn(move || call(&c, "spin", "0.6"))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(250));
    let u = admin.get("/api/v1/system/usage").json();
    let h = u.get("heavy").unwrap();
    assert!(h.num("running").unwrap() + h.num("waiting").unwrap() <= 8, "a lone person is held to the bound: {}", u.to_text());
    let b1 = dup(&bob);
    // (his run spins for 1 s, so that he still holds his place when he asks again; the first of ann's runs end at 0.6 s)
    let bob_run = std::thread::spawn(move || call(&b1, "spin", "1"));
    std::thread::sleep(Duration::from_millis(100));
    let again = call(&bob, "quick", "5");
    assert_eq!((again.status, again.code().as_str()), (503, "server.busy"), "{}", again.text());
    let ra: u64 = again.header("retry-after").expect("Retry-After").parse().unwrap();
    assert!((2..=5).contains(&ra), "{}", ra);
    let r = bob_run.join().unwrap();
    assert_eq!((r.status, r.code().as_str()), (422, "sys.limit.time"), "bob's single run is admitted beside the burst and served: {}", r.text());
    for r in ann.into_iter().map(|t| t.join().unwrap()) {
        assert_eq!((r.status, r.code().as_str()), (422, "sys.limit.time"), "every one of the lone person's eight runs is served: {}", r.text());
    }
}

#[test]
fn row_43_a_session_that_only_polls_usage_expires_at_the_idle_time_set_by_the_setting() {
    // fix 1 item 5: the setting `session_idle_seconds` is followed by the sessions open now, and polling `/system/usage` does not renew it
    let env = quiet_env();
    let admin = env.elevated("admin1");
    assert_eq!(pin(&admin,r#"{"session_idle_seconds": 2}"#).status, 200);
    let t0 = Instant::now();
    let mut gone = None;
    while t0.elapsed() < Duration::from_secs(16) {
        let r = admin.get("/api/v1/system/usage");
        if r.status == 401 {
            gone = Some(t0.elapsed());
            break;
        }
        assert_eq!(r.status, 200, "{}", r.text());
        std::thread::sleep(Duration::from_millis(400));
    }
    let gone = gone.expect("a session that only polls usage must expire at its idle time");
    assert!(gone >= Duration::from_millis(1500), "not before the idle time: {:?}", gone);
}

#[test]
fn row_49_a_waiter_whose_client_has_gone_is_dropped_before_it_runs_and_counted() {
    // fix 1 item 10: a request waiting for a slot looks at its client; when the client closed, it leaves the queue and `dropped` counts it
    use std::io::Write;
    let env = env_with(8000, Arc::new(Mutex::new(Vec::new())));
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    deploy(&dev, &[("spin", SPIN), ("quick", QUICK)], &[]);
    assert_eq!(pin(&admin, r#"{"heavy_slots": 1}"#).status, 200);
    let a = dup(&dev);
    let long = std::thread::spawn(move || call(&a, "spin", "2.5"));
    std::thread::sleep(Duration::from_millis(300));
    let body = r#"{"args":{"n":"x"},"limits":{"time_seconds":5}}"#;
    let req = format!(
        "POST {}/call/quick HTTP/1.1\r\nHost: wmv\r\nConnection: close\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        DB,
        dev.bearer.clone().unwrap(),
        body.len(),
        body
    );
    let mut s = std::os::unix::net::UnixStream::connect(&dev.sock).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    drop(s);
    assert_eq!(long.join().unwrap().code(), "sys.limit.time");
    std::thread::sleep(Duration::from_millis(300));
    let u = admin.get("/api/v1/system/usage").json();
    let h = u.get("heavy").unwrap();
    assert!(h.num("dropped").unwrap_or(0) >= 1, "{}", u.to_text());
    assert_eq!(h.num("started"), Some(1), "the dropped request never ran: {}", u.to_text());
}

const BIG_SAVE: &str = "subroutine big_save(record as json, result as json out) api\n   x = space(40000000)\n   result = '{}'\n   return\nend\n";
const SMALL_SAVE: &str = "subroutine small_save(record as json, result as json out) api\n   x = space(1000000)\n   result = '{}'\n   return\nend\n";
const LIGHT_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":"big_save"}}"#;
const HEAVY_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":{"program":"big_save","heavy":true}}}"#;
const SMALL_FORM: &str = r#"{"webmv":1,"file":"ORDERS","allow":["read","update"],"sections":[{"fields":["status","qty"]}],"handlers":{"save":"small_save"}}"#;
const APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Light","form":"light"},{"label":"Heavy","form":"heavy"},{"label":"Small","form":"small"}]}"#;
const APPURL: &str = "/api/v1/dbs/main/apps/sales";

#[test]
fn rows_61_78_79_93_95_a_handler_has_the_light_memory_unless_marked_heavy() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let env = env_with(700, log.clone());
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"ORDERS"}"#).status, 201);
    for (n, pos, ty) in [("STATUS", 1, "text"), ("QTY", 2, "integer")] {
        let r = dev.post(&format!("{}/catalog/changes", DB), &format!(r#"{{"op":"define_field","file":"ORDERS","name":"{}","pos":{},"type":"{}"}}"#, n, pos, ty));
        assert_eq!(r.status, 200, "{}", r.text());
    }
    assert_eq!(dev.put(&format!("{}/files/ORDERS/records/O1", DB), &[("If-None-Match", "*")], r#"{"fields":{"STATUS":"open","QTY":"1"}}"#).status, 201);
    deploy(
        &dev,
        &[("big_save", BIG_SAVE), ("small_save", SMALL_SAVE)],
        &[("forms/light.form.json", LIGHT_FORM), ("forms/heavy.form.json", HEAVY_FORM), ("forms/small.form.json", SMALL_FORM), ("apps/sales.app.json", APP)],
    );
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    assert_eq!(admin.send("PUT", &format!("{}/audience", APPURL), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#)).status, 200);
    let save = |form: &str| {
        let url = format!("{}/forms/{}/records/O1", APPURL, form);
        let r = dev.get(&url);
        assert_eq!(r.status, 200, "{}", r.text());
        let etag = r.header("etag").unwrap().to_string();
        let r = dev.send("PATCH", &url, &[("If-Match", &etag)], Some(r#"{"fields":{"qty":"2"}}"#));
        r
    };
    // a handler under the light limit works, and takes no slot
    let r = save("small");
    assert_eq!(r.status, 200, "{}", r.text());
    let started = |c: &Client| c.get("/api/v1/system/usage").json().get("heavy").unwrap().num("started").unwrap();
    assert_eq!(started(&admin), 0, "a light run never counts");
    // 40 MB passes the 32 MiB light limit: row 78 the person is told a generic fault with the request id, and nothing was saved
    let r = save("light");
    assert_eq!((r.status, r.code().as_str()), (500, "handler.fault"), "{}", r.text());
    let id = r.header("x-request-id").unwrap().to_string();
    assert!(!r.text().contains("sys.limit") && r.text().contains(&id), "the person never sees the code: {}", r.text());
    assert_eq!(dev.get(&format!("{}/files/ORDERS/records/O1", DB)).json().get("fields").unwrap().str("QTY"), Some("2"), "the failed save changed nothing (it was 2 from the small one)");
    // row 79: the log line under that request id names the limit, its size and says to mark the handler heavy
    let line = log.lock().unwrap().iter().find(|l| l.contains("form handler fault") && l.contains(&id)).cloned().expect("the fault is in the log");
    assert!(line.contains("sys.limit.memory") && line.contains("run.light_memory") && line.contains("33554432") && line.contains("mark the handler heavy"), "{}", line);
    assert_eq!(started(&admin), 0);
    // marked heavy, the same program runs: it takes one slot (row 72) and gets the full memory (row 95)
    let r = save("heavy");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(started(&admin), 1);
}

#[test]
fn rows_80_94_96_a_computed_field_past_the_light_limit_is_refused_never_read_as_empty_and_heavy_is_the_declared_mark() {
    let env = quiet_env();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"ITEMS"}"#).status, 201);
    let ch = |body: &str| {
        let r = dev.post(&format!("{}/catalog/changes", DB), body);
        assert_eq!(r.status, 200, "{} -> {}", body, r.text());
    };
    ch(r#"{"op":"define_field","file":"ITEMS","name":"NAME","pos":1,"type":"text"}"#);
    let big = esc("b = space(33554432) : '1'\nreturn len(b)");
    ch(&format!(r#"{{"op":"define_field","file":"ITEMS","name":"BIG","type":"integer","computed":{{"expr":{}}}}}"#, big));
    // the defect (names section 4 item 9) and section 5's decision: a WRITE never answers an error after it committed - success, the field
    // `null`, the reason (naming the limit and `heavy`) in `invalid`; only a read refuses
    let r = dev.put(&format!("{}/files/ITEMS/records/I1", DB), &[("If-None-Match", "*")], r#"{"fields":{"NAME":"one"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let j = r.json();
    assert!(matches!(j.get("fields").unwrap().get("BIG"), Some(Json::Null)), "{}", r.text());
    let why = j.get("invalid").unwrap().str("BIG").unwrap_or("").to_string();
    assert!(why.contains("sys.limit.memory") && why.contains("heavy"), "{}", r.text());
    let r = dev.get(&format!("{}/files/ITEMS/records/I1", DB));
    assert_eq!(r.status, 422, "{}", r.text());
    let t = r.text();
    assert!(t.contains("sys.limit.memory") && t.contains("heavy"), "{}", t);
    assert!(!t.contains("\"BIG\":\"\""), "never a shortened value: {}", t);
    // catalog show: heavy is the DECLARED mark only; the inference from the text is heavy_suggested (row 96)
    let desc = dev.get(&format!("{}/catalog", DB)).text();
    let i = desc.find("\"name\":\"BIG\"").expect("the field");
    let tail = &desc[i..];
    assert!(tail.contains("\"heavy\":false") && tail.contains("\"heavy_suggested\":false"), "{}", &tail[..600.min(tail.len())]);
    // declared heavy, it takes a slot and has the full memory: the value is read
    ch(&format!(r#"{{"op":"alter_field","file":"ITEMS","name":"BIG","computed":{{"expr":{},"heavy":true}}}}"#, big));
    let r = dev.get(&format!("{}/files/ITEMS/records/I1", DB));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("fields").unwrap().str("BIG"), Some("33554433"), "{}", r.text());
    let u = admin.get("/api/v1/system/usage").json();
    assert!(u.get("heavy").unwrap().num("started").unwrap() >= 1, "a heavy-marked computed field takes a slot: {}", u.to_text());
    let desc = dev.get(&format!("{}/catalog", DB)).text();
    let i = desc.find("\"name\":\"BIG\"").unwrap();
    assert!(desc[i..].contains("\"heavy\":true"), "the declared mark is shown");
}

#[test]
fn row_47_health_answers_while_every_worker_is_held() {
    // one worker and a queue of one, both held by slow clients: a new connection is turned away by the full queue, and `GET /health` is
    // still answered (by the thread outside the pool) while anything else is `503 server.busy`
    let env = Env::with(Opts {
        cfg: Box::new(|c| {
            c.limits.workers = 1;
            c.limits.queue = 1;
            c.limits.header_timeout = Duration::from_secs(5);
        }),
        ..Opts::default()
    });
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let mut hold = UnixStream::connect(&env.sock).unwrap();
    hold.write_all(b"GET /api/v1/version HTTP/1.1\r\nHost: h\r\nX-Part").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let mut queued = UnixStream::connect(&env.sock).unwrap();
    queued.write_all(b"GET /api/v1/version HTTP/1.1\r\nHost: h\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let ask = |path: &str| {
        let mut s = UnixStream::connect(&env.sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        s.write_all(format!("GET {} HTTP/1.1\r\nHost: h\r\n\r\n", path).as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let h = ask("/health");
    assert!(h.starts_with("HTTP/1.1 200") && h.contains("{\"status\":\"ok\"}"), "{}", h);
    let b = ask("/api/v1/version");
    assert!(b.starts_with("HTTP/1.1 503") && b.contains("server.busy") && b.to_ascii_lowercase().contains("retry-after: "), "{}", b);
    drop(hold);
    drop(queued);
}
