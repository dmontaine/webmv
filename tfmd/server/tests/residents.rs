// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Self-configuration stage 2b through the API (`cleanroom/shared/selfconfig-2b-names.md`, each test names its rows): the other residents of
//! memory - request bodies, held results and tables, event streams - and large queries.  The capacity document's `residents` and the two new
//! derived settings and their pins (rows 111-117), the body allowance over a real socket (rows 118-123), the server-wide held cells (rows
//! 124-129; the held tables are in `table.rs`), the streams refused before their route runs (rows 130-131) and a large scan that takes a heavy
//! slot (rows 133-137).

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";
const MIB: usize = 1 << 20;

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn pin(admin: &Client, body: &str) -> Resp {
    admin.send("PATCH", "/api/v1/system/settings", &[], Some(body))
}

fn dup(c: &Client) -> Client {
    Client { sock: c.sock.clone(), bearer: c.bearer.clone(), cookie: c.cookie.clone(), csrf: c.csrf.clone() }
}

fn env_with(cfg: impl Fn(&mut server::ServerConfig) + 'static) -> Env {
    basic_vm::computed::install_default();
    let e = Env::with(Opts { cfg: Box::new(cfg), ..Opts::default() });
    e.sys().set_developers_promote("main", true, "test", "local").unwrap();
    e
}

fn usage(admin: &Client) -> Json {
    let r = admin.get("/api/v1/system/usage");
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

#[test]
fn rows_111_to_117_the_capacity_document_has_the_residents_and_the_two_settings_follow_their_pins() {
    let env = env_with(|_| {});
    let admin = env.elevated("admin1");
    let doc = admin.get("/api/v1/system/capacity").json();
    let der = doc.get("derived").unwrap();
    let body = der.get("http_body_allowance").unwrap();
    let cells = der.get("query_held_cells").unwrap();
    for e in [body, cells] {
        assert!(e.num("value").is_some() && e.str("formula").is_some() && e.get("inputs").is_some(), "{}", e.to_text());
        assert_eq!(e.str("source"), Some("auto"));
        for k in ["memory_bytes", "baseline_bytes", "residents_share_bytes"] {
            assert!(e.get("inputs").unwrap().num(k).is_some(), "{} in {}", k, e.to_text());
        }
    }
    assert_eq!(cells.get("inputs").unwrap().num("cell_bytes"), Some(64));
    // the formulas, from the shown inputs (rows 112, 113 and clarification (a))
    let share = body.get("inputs").unwrap().num("residents_share_bytes").unwrap();
    assert_eq!(body.num("value"), Some((share / 2).max(64 << 20)));
    assert_eq!(cells.num("value"), Some(((share - share / 2) / 64).clamp(1_000_000, 20_000_000)));
    let heavy_share = doc.get("derived").unwrap().get("heavy_slots").unwrap().get("inputs").unwrap().num("heavy_share_bytes").unwrap();
    assert_eq!(share, heavy_share / 2, "the residents' share is half the heavy share");
    // row 116: every resident, in order, with its bound
    let res = doc.arr("residents").unwrap();
    let names: Vec<&str> = res.iter().map(|r| r.str("name").unwrap()).collect();
    assert_eq!(names, ["request_bodies", "held_cells", "event_streams", "sessions", "heavy_runs"]);
    assert_eq!(res[0].num("bound"), body.num("value"));
    assert_eq!(res[1].num("bound"), cells.num("value"));
    assert_eq!((res[2].num("bound"), res[2].str("unit")), (Some(256), Some("streams")));
    assert_eq!((res[3].get("bound"), res[3].str("source")), (Some(&Json::Null), Some("no server-wide bound; 200 a person")));
    assert_eq!(res[4].str("source"), Some("heavy_slots x run_cost_bytes"));
    // the pins are followed at once: the capacity document, the usage document and the limits row
    assert_eq!(pin(&admin, r#"{"http_body_allowance": 4194304, "query_held_cells": 5000}"#).status, 200);
    let doc = admin.get("/api/v1/system/capacity").json();
    let der = doc.get("derived").unwrap();
    assert_eq!((der.get("http_body_allowance").unwrap().num("value"), der.get("http_body_allowance").unwrap().str("source")), (Some(4194304), Some("pinned")));
    assert_eq!((der.get("query_held_cells").unwrap().num("value"), der.get("query_held_cells").unwrap().str("source")), (Some(5000), Some("pinned")));
    let u = usage(&admin);
    assert_eq!(u.get("bodies").unwrap().num("allowance_bytes"), Some(4194304));
    assert_eq!(u.get("held").unwrap().num("cap"), Some(5000));
    let lim = admin.get("/api/v1/system/limits").json();
    let row = |id: &str| lim.arr("items").unwrap().iter().find(|l| l.str("id") == Some(id)).cloned().unwrap_or_else(|| panic!("{}", id));
    assert_eq!((row("http.body_allowance").num("value"), row("query.held_cells").num("value")), (Some(4194304), Some(5000)));
    // outside the range is refused, naming the setting; `auto` again
    for (body, name) in [(r#"{"http_body_allowance": 1000}"#, "http_body_allowance"), (r#"{"query_held_cells": 10}"#, "query_held_cells"), (r#"{"query_held_cells": 100000001}"#, "query_held_cells")] {
        let r = pin(&admin, body);
        assert_eq!((r.status, r.code().as_str()), (422, "settings.invalid"), "{} {}", body, r.text());
        assert!(r.text().contains(name), "{}", r.text());
    }
    assert_eq!(pin(&admin, r#"{"http_body_allowance": "auto", "query_held_cells": "auto"}"#).status, 200);
    let der = admin.get("/api/v1/system/capacity").json();
    assert_eq!(der.get("derived").unwrap().get("http_body_allowance").unwrap().str("source"), Some("auto"));
    // rows 123, 129, 131: the three new members of the usage document
    let u = usage(&admin);
    for (k, members) in [
        ("bodies", &["in_use_bytes", "allowance_bytes", "counted", "waiting", "refused", "peak_in_use_bytes"][..]),
        ("held", &["cells", "cap", "results", "tables", "refused", "table_fallbacks", "lists"][..]),
        ("streams", &["open", "max", "refused", "peak_open"][..]),
    ] {
        for m in members {
            assert!(u.get(k).unwrap().num(m).is_some(), "{}.{} in {}", k, m, u.to_text());
        }
    }
    assert!(u.num("sessions").is_some(), "row 132: usage.sessions stays an integer");
    assert!(u.get("heavy").unwrap().num("large_queries").is_some(), "row 137");
    assert_eq!(u.get("streams").unwrap().num("max"), Some(256));
}

/// Opens a connection to the server, sends the head of a POST of `len` bytes with the caller's credentials, then `sent` bytes of it.
fn partial_post(c: &Client, len: usize, sent: usize) -> UnixStream {
    let mut s = UnixStream::connect(&c.sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let auth = c.bearer.as_ref().map(|b| format!("Authorization: Bearer {}\r\n", b)).unwrap_or_default();
    s.write_all(format!("POST {}/query HTTP/1.1\r\nHost: wmv\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", DB, auth, len).as_bytes()).unwrap();
    s.write_all(&vec![b' '; sent]).unwrap();
    s
}

fn read_response(s: &mut UnixStream) -> String {
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

fn status_of(r: &str) -> u16 {
    r.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

#[test]
fn rows_118_to_123_a_large_body_draws_from_the_allowance_and_the_next_waits_then_is_busy_before_its_body_is_read() {
    let env = env_with(|c| c.limits.bodies.set_wait(Duration::from_millis(800)));
    let admin = env.elevated("admin1");
    let dev = env.token_client("dev1", Level::Developer);
    // the allowance is 4 MiB (a pin; one body is always admitted, so a pin under the body limit never refuses a lone upload)
    assert_eq!(pin(&admin, r#"{"http_body_allowance": 4194304}"#).status, 200);
    assert_eq!(usage(&admin).get("bodies").unwrap().num("allowance_bytes"), Some(4194304));
    // the first declares 3 MiB and has sent a part: it holds 3 MiB
    let mut first = partial_post(&dev, 3 * MIB, MIB);
    let t = Instant::now();
    loop {
        let b = usage(&admin).get("bodies").cloned().unwrap();
        if b.num("in_use_bytes") == Some(3 * MIB as u64) {
            assert_eq!((b.num("counted"), b.num("waiting"), b.num("refused")), (Some(1), Some(0), Some(0)), "{}", b.to_text());
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{}", b.to_text());
        std::thread::sleep(Duration::from_millis(30));
    }
    // a body of 1 MiB or less is never counted, and never waits
    let small = dev.post(&format!("{}/query", DB), &format!("{{\"sentence\":\"LIST NOTHING\"{}}}", " ".repeat(MIB - 40)));
    assert_ne!(small.status, 503, "{}", small.text());
    assert_eq!(usage(&admin).get("bodies").unwrap().num("counted"), Some(1));
    // the second declares 3 MiB and sends none of it: it waits, reading nothing, then `503 server.busy` with a Retry-After - before its body
    let mut second = partial_post(&dev, 3 * MIB, 0);
    let t = Instant::now();
    let r = read_response(&mut second);
    assert!(t.elapsed() >= Duration::from_millis(600) && t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert_eq!(status_of(&r), 503, "{}", r);
    assert!(r.contains("\"code\":\"server.busy\"") && r.to_ascii_lowercase().contains("retry-after: "), "{}", r);
    let b = usage(&admin).get("bodies").cloned().unwrap();
    assert_eq!((b.num("in_use_bytes"), b.num("counted"), b.num("waiting"), b.num("refused")), (Some(3 * MIB as u64), Some(1), Some(0), Some(1)), "{}", b.to_text());
    // the first finishes and is answered by the route (not a busy), and its 3 MiB come back
    first.write_all(&vec![b' '; 2 * MIB]).unwrap();
    let r = read_response(&mut first);
    assert!(status_of(&r) != 503 && status_of(&r) != 0, "{}", &r[..r.len().min(300)]);
    let t = Instant::now();
    loop {
        let b = usage(&admin).get("bodies").cloned().unwrap();
        if b.num("in_use_bytes") == Some(0) {
            assert_eq!((b.num("counted"), b.num("peak_in_use_bytes")), (Some(0), Some(3 * MIB as u64)), "{}", b.to_text());
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{}", b.to_text());
        std::thread::sleep(Duration::from_millis(30));
    }
    // a lone body larger than the whole allowance is admitted (row 121)
    let mut lone = partial_post(&dev, 5 * MIB, 5 * MIB);
    let r = read_response(&mut lone);
    assert!(status_of(&r) != 503 && status_of(&r) != 0, "{}", &r[..r.len().min(300)]);
}

#[test]
fn rows_130_131_a_stream_route_is_refused_busy_before_it_runs_when_the_streams_are_full() {
    let env = env_with(|c| c.limits.max_streams = 2);
    let admin = env.elevated("admin1");
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(make_file(&dev, "F", "").status, 201);
    define_fields(&dev, "F", &[("A", "text")]);
    assert_eq!(dev.put(&format!("{}/files/F/records/r1", DB), &[("If-None-Match", "*")], &recn(&[("A", "a")])).status, 201);
    assert_eq!(usage(&admin).get("streams").unwrap().num("max"), Some(2));
    // two streams of two kinds fill the count
    let s1 = Sse::open(&dev, &format!("{}/events", DB), None);
    let s2 = Sse::open(&dev, &format!("{}/changes", DB), None);
    assert_eq!((s1.status, s2.status), (200, 200));
    let u = usage(&admin).get("streams").cloned().unwrap();
    assert_eq!((u.num("open"), u.num("max"), u.num("refused"), u.num("peak_open")), (Some(2), Some(2), Some(0), Some(2)), "{}", u.to_text());
    // the events route, the live change feed and an export are each refused 503 with a Retry-After, and no audit entry of an export is made
    let stream_h = [("Accept", "text/event-stream")];
    let r = dev.send("GET", &format!("{}/events", DB), &stream_h, None);
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    assert!(r.header("retry-after").is_some_and(|v| v.parse::<u64>().is_ok_and(|n| (2..=5).contains(&n))), "Retry-After");
    let r = dev.send("GET", &format!("{}/changes", DB), &stream_h, None);
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    let r = dev.send("GET", &format!("{}/files/F/records", DB), &[("Accept", "application/x-ndjson")], None);
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    let r = dev.send("GET", &format!("{}/files/F/records", DB), &[("Accept", "text/csv")], None);
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    // anything that is not a stream still answers, the paged list of the changes and the records included
    assert_eq!(dev.get(&format!("{}/changes", DB)).status, 200);
    assert_eq!(dev.get(&format!("{}/files/F/records", DB)).status, 200);
    let u = usage(&admin).get("streams").cloned().unwrap();
    assert_eq!((u.num("open"), u.num("refused")), (Some(2), Some(4)), "{}", u.to_text());
    // one stream goes: the route runs again
    drop(s1);
    let t = Instant::now();
    loop {
        let r = dev.send("GET", &format!("{}/files/F/records", DB), &[("Accept", "application/x-ndjson")], None);
        if r.status == 200 {
            break;
        }
        assert_eq!(r.status, 503);
        assert!(t.elapsed() < Duration::from_secs(40), "the stream that went was never counted out");
        std::thread::sleep(Duration::from_millis(500));
    }
    drop(s2);
}

const SPIN: &str = "subroutine spin(n as text) api\n   x = 0\n   loop\n      x += 1\n   repeat\n   return\nend\n";

fn deploy(dev: &Client, programs: &[(&str, &str)]) {
    let p: Vec<String> = programs.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{{}}},\"files\":{{}}}}", p.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
}

fn query(c: &Client, sentence: &str) -> Resp {
    c.post(&format!("{}/query", DB), &format!("{{\"sentence\":{}}}", esc(sentence)))
}

fn heavy(admin: &Client, key: &str) -> u64 {
    usage(admin).get("heavy").unwrap().num(key).unwrap()
}

#[test]
fn rows_133_to_137_a_large_scan_takes_a_heavy_slot_and_may_wait_for_it_an_indexed_one_never_does() {
    // a file of more than 100 records is large here (the seam lowers 100,000)
    let env = env_with(|c| {
        c.api.large_records = 100;
        c.api.heavy_wait_ms = 800;
    });
    let admin = env.elevated("admin1");
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "BIG", &[("X", "text"), ("Y", "text")]);
    assert_eq!(dev.post(&format!("{}/catalog/changes", DB), r#"{"op":"define_field","file":"BIG","name":"Z","pos":3,"type":"text","indexed":true}"#).status, 200);
    for i in 0..250 {
        let r = dev.put(&format!("{}/files/BIG/records/r{:04}", DB, i), &[("If-None-Match", "*")], &recn(&[("X", &format!("x{}", i % 7)), ("Y", "y"), ("Z", &format!("z{}", i % 5))]));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    deploy(&dev, &[("spin", SPIN)]);
    let (large0, started0) = (heavy(&admin, "large_queries"), heavy(&admin, "started"));
    // a scan by a condition no index serves: it ran, and took one slot of its own (counted in `started` too), now given back
    let r = query(&dev, "LIST BIG X WHERE X = \"x3\"");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().num("row_count"), Some(36));
    assert_eq!((heavy(&admin, "large_queries"), heavy(&admin, "started"), heavy(&admin, "running")), (large0 + 1, started0 + 1, 0));
    // an indexed query of any size, an id query and a list with no condition take no slot (row 136, clarification (e))
    for s in ["LIST BIG X WHERE Z = \"z2\"", "LIST BIG X WHERE ID = \"r0007\"", "LIST BIG X"] {
        let r = query(&dev, s);
        assert_eq!(r.status, 200, "{} {}", s, r.text());
    }
    assert_eq!((heavy(&admin, "large_queries"), heavy(&admin, "started")), (large0 + 1, started0 + 1));
    // with the only slot held, the large query waits for it, then is `503 server.busy` (before it ran); the others go on
    assert_eq!(pin(&admin, r#"{"heavy_slots": 1}"#).status, 200);
    let holder = dup(&dev);
    let h = std::thread::spawn(move || holder.post(&format!("{}/call/spin", DB), r#"{"args":{"n":"x"},"limits":{"time_seconds":2}}"#));
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    let r = query(&dev, "LIST BIG X WHERE X = \"x3\"");
    assert_eq!((r.status, r.code().as_str()), (503, "server.busy"), "{}", r.text());
    assert!(t.elapsed() >= Duration::from_millis(600) && t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(r.header("retry-after").is_some_and(|v| v.parse::<u64>().is_ok_and(|n| (2..=5).contains(&n))));
    for s in ["LIST BIG X WHERE Z = \"z2\"", "LIST BIG X"] {
        assert_eq!(query(&dev, s).status, 200, "{}: a query that is not large does not wait for the slot", s);
    }
    assert_eq!(h.join().unwrap().code(), "sys.limit.time");
    // the slot is free again: the large query runs
    assert_eq!(query(&dev, "LIST BIG X WHERE X = \"x3\"").status, 200);
    assert_eq!(heavy(&admin, "large_queries"), large0 + 2);
}
