// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv key rekey DB` on the real binary (rotation step R2a, fix round 1, item 1): `WMV_BACKUP_FREE_BYTES` lowers the free space the
//! space refusal sees (names table row 92) - run in the command's own process and sent to a serving `wmv` (which does not hold the variable):
//! exit 1, the message names the bytes needed and free, and NOTHING is made (the key file is byte for byte as it was, no `next` slot, no
//! `.next` file, no intent, no `rekey/` record).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static N: AtomicU32 = AtomicU32::new(0);
const BIN: &str = env!("CARGO_BIN_EXE_wmv");

struct Env {
    root: PathBuf,
}

impl Env {
    fn new() -> Env {
        let root = PathBuf::from(format!("/home/don/vs/r2a-cli-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = db::backup::make::remove_tree(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.join("master.key")).unwrap();
        f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
        let e = Env { root };
        let (c, out, err) = e.run(&["user", "add", "boss", "--admin", "--generate-password"], None, None);
        assert_eq!(c, 0, "{}{}", out, err);
        let (c, out, err) = e.run(&["db", "create", "other"], None, None);
        assert_eq!(c, 0, "{}{}", out, err);
        e
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    /// Runs `wmv ARGS`; `stdin` is what it reads, `free` the value of `WMV_BACKUP_FREE_BYTES`.
    fn run(&self, args: &[&str], stdin: Option<&str>, free: Option<&str>) -> (i32, String, String) {
        let mut c = Command::new(BIN);
        c.args(args).arg("--data-dir").arg(self.data()).arg("--key-file").arg(self.root.join("master.key"));
        if let Some(f) = free {
            c.env("WMV_BACKUP_FREE_BYTES", f);
        }
        c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        let o = child.wait_with_output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    /// The names in the data directory that a rekey in progress leaves.
    fn leftovers(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.data()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".next") || n.contains(".rotate.intent") || n.contains(".key.prev")).collect();
        v.sort();
        v
    }

    fn refused_for_space(&self) {
        let key_before = std::fs::read(self.data().join("other.key")).unwrap();
        let (c, out, err) = self.run(&["key", "rekey", "other"], Some("REKEY\n"), Some("1000"));
        assert_eq!(c, 1, "{}{}", out, err);
        assert!(err.contains("it needs") && err.contains("1000 are free"), "the bytes needed and free are named: {}", err);
        assert!(out.is_empty(), "no answer was made: {}", out);
        assert_eq!(std::fs::read(self.data().join("other.key")).unwrap(), key_before, "the key file is byte for byte as it was");
        assert!(self.leftovers().is_empty(), "{:?}", self.leftovers());
        // no `rekey/` record: the status shows the database on its first generations, no rekey
        let (c, out, err) = self.run(&["key", "status", "--format", "json"], None, None);
        assert_eq!(c, 0, "{}{}", out, err);
        assert!(!out.contains("\"values\"") && !out.contains("\"files\""), "no rekey is shown running: {}", out);
        // with the space as it is, the same command goes through
        let (c, out, err) = self.run(&["key", "rekey", "other", "--format", "json"], Some("REKEY\n"), None);
        assert_eq!(c, 0, "{}{}", out, err);
        assert!(out.contains("\"db_key_generation\":2"), "{}", out);
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = db::backup::make::remove_tree(&self.root);
    }
}

/// `wmv query run` meets a value of a generation no key of the database reads: `key.generation_retired` (row 30), not a masked cell.
#[test]
fn wmv_query_answers_key_generation_retired_for_a_value_of_a_retired_generation() {
    let e = Env::new();
    let master = crypto::SecretKey::from_bytes(&[0xcd; 32]);
    let (ks, rid, stored_old) = {
        let d = db::Database::open(&e.data().join("other"), &master).unwrap();
        for op in [
            r#"{"op":"create_file","file":"ORDERS"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":2,"type":"text","encrypted":true}"#,
        ] {
            d.catalog().apply("tester", "local", &text::json::parse(op).unwrap()).unwrap();
        }
        let row = d.catalog().state().files["ORDERS"].row.clone();
        let sealed = d.crypt().seal_field_value(&row.id, row.key_fid(2), b"A0001", b"first");
        let data = catalog::rec::set_field(&catalog::rec::set_field(b"", 1, b"C1"), 2, &sealed);
        d.session().write(row.ks, b"A0001", &data).unwrap();
        (row.ks, b"A0001".to_vec(), data)
    };
    // before the rekey the query lists the file (the encrypted cell is masked: the command line holds no field keys)
    let (c, out, err) = e.run(&["query", "run", "LIST ORDERS", "--db", "other"], None, None);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("***") && !out.contains("retired"), "{}", out);
    let (c, out, err) = e.run(&["key", "rekey", "other"], Some("REKEY\n"), None);
    assert_eq!(c, 0, "{}{}", out, err);
    // the rekeyed database is read as it is: still a masked cell
    let (c, out, err) = e.run(&["query", "run", "LIST ORDERS", "--db", "other"], None, None);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("***"), "{}", out);
    // a value of the generation before the rekey, put back (as an old backup's data kept from before a finish would): retired
    {
        let master = crypto::SecretKey::from_bytes(&[0xcd; 32]);
        let d = db::Database::open(&e.data().join("other"), &master).unwrap();
        let mut s = d.session();
        s.begin();
        s.put_raw(ks, &rid, Some(&stored_old)).unwrap();
        s.commit().unwrap();
    }
    let (c, out, err) = e.run(&["query", "run", "LIST ORDERS", "--db", "other"], None, None);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains("key.generation_retired") && err.contains("generation 1, retired on "), "{}", err);
    assert!(!out.contains("***"), "no masked value is shown: {}", out);
}

#[test]
fn a_rekey_run_in_the_commands_own_process_is_refused_for_space_and_nothing_is_made() {
    Env::new().refused_for_space();
}

#[test]
fn a_rekey_sent_to_a_serving_wmv_is_refused_for_space_too_the_hook_travels_with_the_request() {
    let e = Env::new();
    let sock = e.root.join("wmv.sock");
    let mut child = Command::new(BIN)
        .args(["serve", "--port", "0", "--socket"])
        .arg(&sock)
        .arg("--data-dir")
        .arg(e.data())
        .arg("--key-file")
        .arg(e.root.join("master.key"))
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let t0 = Instant::now();
    loop {
        let mut l = String::new();
        if err.read_line(&mut l).unwrap() == 0 || t0.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("wmv serve did not start");
        }
        if l.contains("\"msg\":\"listening\"") {
            break;
        }
    }
    e.refused_for_space();
    unsafe {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        kill(child.id() as i32, 15);
    }
    let _ = child.wait();
}

/// Starts `wmv serve` on the environment's data (with `pause` as `WMV_TEST_REKEY_PAUSE` when given) and waits until it listens.
fn serve(e: &Env, pause: Option<&str>) -> std::process::Child {
    let mut c = Command::new(BIN);
    c.args(["serve", "--port", "0", "--socket"]).arg(e.root.join("wmv.sock")).arg("--data-dir").arg(e.data()).arg("--key-file").arg(e.root.join("master.key"));
    if let Some(p) = pause {
        c.env("WMV_TEST_REKEY_PAUSE", p);
    }
    let mut child = c.stderr(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let t0 = Instant::now();
    loop {
        let mut l = String::new();
        if err.read_line(&mut l).unwrap() == 0 || t0.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("wmv serve did not start");
        }
        if l.contains("\"msg\":\"listening\"") {
            break;
        }
    }
    // (the server's log goes on being written: keep reading so it never blocks on a full pipe)
    std::thread::spawn(move || {
        let mut sink = String::new();
        while err.read_line(&mut sink).unwrap_or(0) > 0 {
            sink.clear();
        }
    });
    child
}

/// A real kill (SIGKILL) of the `wmv serve` doing a rekey, while `NAME.rotate.intent` says `swapping`: the next start finishes the swap
/// forward, runs phase 2 to its end and finishes the record - one generation up, every value `e3` of the new generation and readable, the
/// old roots kept (the defect the verifier found on candidate r2a2: phase 2 never ran and the values of generation 3 were unreadable).
#[test]
fn a_serving_wmv_killed_at_swapping_is_finished_forward_by_the_next_start_and_every_value_stays_readable() {
    let e = Env::new();
    let master = crypto::SecretKey::from_bytes(&[0xcd; 32]);
    let records = 8u32;
    {
        let d = db::Database::open(&e.data().join("other"), &master).unwrap();
        for op in [
            r#"{"op":"create_file","file":"ORDERS"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":2,"type":"text","encrypted":true}"#,
            r#"{"op":"index","file":"ORDERS","field":"SECRET"}"#,
        ] {
            d.catalog().apply("tester", "local", &text::json::parse(op).unwrap()).unwrap();
        }
        let row = d.catalog().state().files["ORDERS"].row.clone();
        for i in 1..=records {
            let id = format!("A{:04}", i);
            let sealed = d.crypt().seal_field_value(&row.id, row.key_fid(2), id.as_bytes(), format!("S-{}", i).as_bytes());
            let data = catalog::rec::set_field(&catalog::rec::set_field(b"", 1, format!("C{}", i).as_bytes()), 2, &sealed);
            d.session().write(row.ks, id.as_bytes(), &data).unwrap();
        }
    }
    // two complete rekeys: generation 3
    for _ in 0..2 {
        let (c, out, err) = e.run(&["key", "rekey", "other"], Some("REKEY\n"), None);
        assert_eq!(c, 0, "{}{}", out, err);
    }
    // a serving wmv that waits at `swapping`, and a command that asks it to rekey
    let mut server = serve(&e, Some("swapping"));
    let mut cmd = Command::new(BIN);
    cmd.args(["key", "rekey", "other"]).arg("--data-dir").arg(e.data()).arg("--key-file").arg(e.root.join("master.key"));
    let mut client = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    client.stdin.take().unwrap().write_all(b"REKEY\n").unwrap();
    let intent = e.data().join("other.rotate.intent");
    let t0 = Instant::now();
    loop {
        if std::fs::read_to_string(&intent).is_ok_and(|t| t.contains("\"state\": \"swapping\"")) {
            break;
        }
        if t0.elapsed() > Duration::from_secs(60) {
            let _ = client.kill();
            let o = client.wait_with_output().unwrap();
            let _ = server.kill();
            panic!("the intent never said swapping: {} {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    server.kill().unwrap(); // SIGKILL
    let _ = server.wait();
    let _ = client.kill();
    let _ = client.wait();
    assert!(std::fs::read_to_string(&intent).unwrap().contains("\"state\": \"swapping\""));
    // the next start finishes it: the record goes from started to finished
    let mut server = serve(&e, None);
    let t0 = Instant::now();
    loop {
        let (c, out, err) = e.run(&["key", "status", "--format", "json"], None, None);
        assert_eq!(c, 0, "{}{}", out, err);
        if !out.contains("\"values\"") && !out.contains("\"files\"") && !intent.exists() {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "the rekey never finished: {}", out);
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        kill(server.id() as i32, 15);
    }
    let _ = server.wait();
    let d = db::Database::open(&e.data().join("other"), &master).unwrap();
    assert_eq!(d.generations(), (1, 4, 4));
    let kf = d.key_file();
    assert_eq!(kf.field_root.kept.iter().map(|s| s.gen).collect::<Vec<_>>(), vec![1, 2, 3], "every old root is kept");
    assert!(kf.db_key.next.is_none() && kf.field_root.next.is_none());
    assert!(e.leftovers().is_empty(), "{:?}", e.leftovers());
    assert_eq!(db::rekey::phase2_owed(&d), db::rekey::Owed::No);
    let st = d.catalog().state();
    let row = &st.files["ORDERS"].row;
    let ring = d.crypt().field_ring(&row.id, row.key_fid(2));
    for i in 1..=records {
        let id = format!("A{:04}", i);
        let v = store::Reader::get(d.store().as_ref(), row.ks, id.as_bytes()).unwrap().unwrap();
        let sealed = catalog::rec::field_slice(&v, 2);
        assert!(sealed.starts_with(b"\x01e3:4:"), "{} is e3 of generation 4", id);
        let plain = record::enc::open_value(&ring, record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) }, id.as_bytes(), sealed).unwrap();
        assert_eq!(plain, format!("S-{}", i).into_bytes());
    }
}

/// Every value of ORDERS of `d` opens, and none is of a generation the live read path does not read (`key.generation_retired`).
fn assert_every_value_reads(d: &db::Database, records: u32, why: &str) {
    let st = d.catalog().state();
    let row = &st.files["ORDERS"].row;
    let ring = d.crypt().field_ring(&row.id, row.key_fid(2));
    for i in 1..=records {
        let id = format!("A{:04}", i);
        let v = store::Reader::get(d.store().as_ref(), row.ks, id.as_bytes()).unwrap().unwrap();
        let sealed = catalog::rec::field_slice(&v, 2);
        let g = record::enc::value_generation(sealed).expect("an encrypted value");
        assert!(d.crypt().reads_generation(g), "{}: {} is of generation {}, which the handle does not read (key.generation_retired)", why, id, g);
        let plain = record::enc::open_value(&ring, record::enc::Bound { file_id: &row.id, fid: row.key_fid(2) }, id.as_bytes(), sealed).unwrap_or_else(|e| panic!("{}: {} does not open: {:?}", why, id, e));
        assert_eq!(plain, format!("S-{}", i).into_bytes(), "{}", why);
    }
}

fn sigterm(child: &std::process::Child) {
    unsafe {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        kill(child.id() as i32, 15);
    }
}

/// Fix round 4 (candidate r2b4): a read during a recovered phase 2 answered `key.generation_retired`.  A real `wmv serve` is killed
/// (SIGKILL) while a rekey runs - with the intent at `building`, at `swapping`, or after a pause that lands anywhere - and started again;
/// readers (`wmv query run`, which a serving wmv carries out on its own open handle) never stop from the restart until the rekey is
/// finished.  Not one of them is refused with `key.generation_retired`, and on every other round a fresh `Database::open` in this process
/// reads every value in the state the kill left, before phase 2 is resumed.  Twenty-one rounds.
#[test]
fn a_serving_wmv_killed_again_and_again_during_a_rekey_never_answers_retired_to_a_reader_before_or_after_the_restart() {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    let e = Env::new();
    let master = crypto::SecretKey::from_bytes(&[0xcd; 32]);
    let records = 150u32;
    {
        let d = db::Database::open(&e.data().join("other"), &master).unwrap();
        for op in [
            r#"{"op":"create_file","file":"ORDERS"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#,
            r#"{"op":"define_field","file":"ORDERS","name":"SECRET","pos":2,"type":"text","encrypted":true}"#,
            r#"{"op":"index","file":"ORDERS","field":"SECRET"}"#,
        ] {
            d.catalog().apply("tester", "local", &text::json::parse(op).unwrap()).unwrap();
        }
        let row = d.catalog().state().files["ORDERS"].row.clone();
        for i in 1..=records {
            let id = format!("A{:04}", i);
            let sealed = d.crypt().seal_field_value(&row.id, row.key_fid(2), id.as_bytes(), format!("S-{}", i).as_bytes());
            let data = catalog::rec::set_field(&catalog::rec::set_field(b"", 1, format!("C{}", i).as_bytes()), 2, &sealed);
            d.session().write(row.ks, id.as_bytes(), &data).unwrap();
        }
    }
    // one complete rekey first: generation 2 (an earlier rekey's finished state is in the database)
    let (c, out, err) = e.run(&["key", "rekey", "other"], Some("REKEY\n"), None);
    assert_eq!(c, 0, "{}{}", out, err);
    let intent = e.data().join("other.rotate.intent");
    for round in 0..21u32 {
        let pause = match round % 3 {
            0 => Some("building"),
            1 => Some("swapping"),
            _ => None,
        };
        let mut server = serve(&e, pause);
        let mut cmd = Command::new(BIN);
        cmd.args(["key", "rekey", "other"]).arg("--data-dir").arg(e.data()).arg("--key-file").arg(e.root.join("master.key"));
        let mut client = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        client.stdin.take().unwrap().write_all(b"REKEY\n").unwrap();
        let t0 = Instant::now();
        match pause {
            Some(p) => loop {
                if std::fs::read_to_string(&intent).is_ok_and(|t| t.contains(&format!("\"state\": \"{}\"", p))) {
                    break;
                }
                assert!(t0.elapsed() < Duration::from_secs(60), "round {}: the intent never said {}", round, p);
                std::thread::sleep(Duration::from_millis(20));
            },
            // a kill that lands anywhere in the rekey (or before it began, or after it ended)
            None => std::thread::sleep(Duration::from_millis(15 + (round as u64 * 53) % 400)),
        }
        server.kill().unwrap();
        let _ = server.wait();
        let _ = client.kill();
        let _ = client.wait();
        // every other round: a fresh open of the files, in the state the kill left, reads every value before phase 2 is resumed
        if round % 2 == 1 {
            let d = db::Database::open(&e.data().join("other"), &master).unwrap();
            assert_every_value_reads(&d, records, &format!("round {} (a fresh open after the kill)", round));
        }
        let mut server = serve(&e, None);
        let stop = Arc::new(AtomicBool::new(false));
        let bad: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let readers: Vec<_> = (0..3)
            .map(|_| {
                let (stop, bad, data, key) = (stop.clone(), bad.clone(), e.data(), e.root.join("master.key"));
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let o = Command::new(BIN).args(["query", "run", "LIST ORDERS", "--db", "other"]).arg("--data-dir").arg(&data).arg("--key-file").arg(&key).stdin(Stdio::null()).output().unwrap();
                        let (out, err) = (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned());
                        if out.contains("retired") || err.contains("retired") {
                            bad.lock().unwrap().push(format!("exit {:?}: {}{}", o.status.code(), out.lines().take(2).collect::<Vec<_>>().join(" | "), err));
                        }
                    }
                })
            })
            .collect();
        let t0 = Instant::now();
        loop {
            let (c, out, err) = e.run(&["key", "status", "--format", "json"], None, None);
            assert_eq!(c, 0, "{}{}", out, err);
            if !out.contains("\"values\"") && !out.contains("\"files\"") && !out.contains("\"next\"") && !intent.exists() {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(90), "round {}: the rekey never finished: {}", round, out);
            std::thread::sleep(Duration::from_millis(30));
        }
        std::thread::sleep(Duration::from_millis(300));
        stop.store(true, Ordering::Relaxed);
        for r in readers {
            r.join().unwrap();
        }
        sigterm(&server);
        let _ = server.wait();
        let bad = bad.lock().unwrap();
        assert!(bad.is_empty(), "round {}: a reader was refused: {:?}", round, *bad);
        let d = db::Database::open(&e.data().join("other"), &master).unwrap();
        assert_eq!(db::rekey::phase2_owed(&d), db::rekey::Owed::No, "round {}", round);
        assert_every_value_reads(&d, records, &format!("round {} (after the restart)", round));
    }
}
