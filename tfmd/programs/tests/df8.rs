// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-8 and J2 in the runner: a run's list of files it may not touch follows the catalog (V3), and a refused access is audited (A1-A5).
//! The pause the examples need is a lock handshake: the test holds the update lock of the record FLAGS 'GO'; the program's write of it
//! (inside a transaction, which waits) is where the run stands while the test encrypts a field of ORDERS; the lock is then let go.

use auth::jx::Get;
use auth::{Level, Principal, Right, Rights};
use crypto::SecretKey;
use programs::approve;
use programs::deploy::Registry;
use programs::jobs::{self, Job, Schedule};
use programs::runner::{self, Env, RunFailure, RunRequest, RunResult};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    db: Arc<db::Database>,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn op(d: &db::Database, j: &str) {
    d.catalog().apply("admin", "local", &json::parse(j).unwrap()).unwrap_or_else(|e| panic!("{}: {}", j, e));
}

fn mk() -> T {
    let dir = PathBuf::from(format!("/tmp/tfmd-df8p-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Arc::new(db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap());
    db.txn().set_lock_timeout(std::time::Duration::from_secs(20));
    op(&db, r#"{"op":"create_file","file":"ORDERS"}"#);
    op(&db, r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
    op(&db, r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":2,"type":"text"}"#);
    op(&db, r#"{"op":"create_file","file":"FLAGS"}"#);
    op(&db, r#"{"op":"create_file","file":"CUSTOMERS"}"#);
    put(&db, "ORDERS", "O1", "19.99\u{1d}new");
    put(&db, "FLAGS", "GO", "x");
    put(&db, "CUSTOMERS", "C1", "Ann");
    T { dir, db }
}

fn put(d: &db::Database, file: &str, id: &str, rec: &str) {
    let ks = d.catalog().state().files[file].row.ks;
    d.session().write(ks, id.as_bytes(), rec.as_bytes()).unwrap();
}

fn stored(d: &db::Database, file: &str, id: &str) -> String {
    let ks = d.catalog().state().files[file].row.ks;
    String::from_utf8_lossy(&store::Reader::get(d.store().as_ref(), ks, id.as_bytes()).unwrap().unwrap()).into_owned()
}

fn dev() -> Principal {
    Principal::for_test("dev", Level::Developer, BTreeMap::new(), BTreeMap::new())
}

/// A developer whose grant names only these files (every other file gives no rights at all).
fn dev_with(files: &[&str]) -> Principal {
    narrowed(files, &[])
}

/// A developer whose grant names these files with all rights, and these with the rights given.
fn narrowed(all: &[&str], some: &[(&str, Rights)]) -> Principal {
    let mut files = BTreeMap::new();
    for f in all {
        files.insert(f.to_string(), Rights::ALL);
    }
    for (f, r) in some {
        files.insert(f.to_string(), *r);
    }
    Principal::for_test("dev", Level::Developer, files, BTreeMap::new())
}

fn deploy(t: &T, reg: &Registry, bundle: &[(&str, &str)]) {
    let b: Vec<(String, String)> = bundle.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
    reg.deploy(&t.db, &b, "tester", "local", t.db.catalog().state().version).unwrap_or_else(|e| panic!("deploy: {:?}", e.to_string()));
}

fn run_call(t: &T, reg: &Registry, program: &str, p: &Principal, why: &str, denied: Vec<String>) -> Result<RunResult, RunFailure> {
    let loaded = reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let env = Env::default();
    runner::run(RunRequest {
        db: &t.db,
        loaded,
        program: program.to_string(),
        args: Vec::new(),
        principal: p,
        client: "test",
        limits: Default::default(),
        utc_offset: 0,
        env: &env,
        denied_files: denied,
        door: auth::authz::Door::FormHandler,
        cancel: None,
        why,
        user_locale: None,
        log: None,
    })
}

fn code_of(r: &Result<RunResult, RunFailure>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(RunFailure::Vm(e)) => e.code.clone(),
        Err(RunFailure::Start(m)) => format!("start: {}", m),
    }
}

/// The audit entries made since `from`, as (code, params, actor, file keyspace, record id).
fn notes(d: &db::Database, from: u64) -> Vec<(String, Json, String, u32, String)> {
    d.journals()
        .audit
        .entries(from, 5000)
        .unwrap()
        .into_iter()
        .filter_map(|(_, e)| {
            let j = json::parse(std::str::from_utf8(e.after.as_deref()?).ok()?).ok()?;
            Some((j.str("code")?.to_string(), j.get("params")?.clone(), e.actor.clone(), e.file, String::from_utf8_lossy(&e.record_id).into_owned()))
        })
        .collect()
}

fn num(j: &Json, k: &str) -> Option<String> {
    match j.get(k) {
        Some(Json::Num(n)) => Some(n.clone()),
        _ => None,
    }
}

fn refused(d: &db::Database, from: u64, code: &str) -> Vec<(String, Json, String, u32, String)> {
    notes(d, from).into_iter().filter(|n| n.0 == code).collect()
}

/// Runs `go` on a thread, waits until the program it runs stands waiting for the record FLAGS 'GO' (which the test holds), makes the
/// catalog change `change`, lets the record go, and returns what `go` returned.
fn across<R: Send + 'static>(t: &T, change: &str, go: impl FnOnce() -> R + Send + 'static) -> R {
    let ks = t.db.catalog().state().files["FLAGS"].row.ks;
    let mut holder = t.db.session();
    holder.lock_record(ks, b"GO", locks::Mode::Update).unwrap();
    let h = std::thread::spawn(go);
    let start = std::time::Instant::now();
    while !t.db.locks().list().iter().any(|li| li.waiting) {
        assert!(start.elapsed().as_secs() < 15, "the program never stood waiting");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    op(&t.db, change);
    drop(holder);
    h.join().unwrap()
}

const ENCRYPT: &str = r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#;

const PAUSED_READ: &str = "r = read(orders, 'O1')\nprint r.amount\ntransaction\n   write 'x' to flags, 'GO'\nend transaction\nr = read(orders, 'O1')\nprint r.amount\n";

/// Example 1: a call whose second read comes after the change is refused, fatally; nothing in clear after the pause; one read.refused.
#[test]
fn a_call_across_encrypt_fields_is_refused_at_its_next_use_and_audited_once() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("rd", PAUSED_READ)]);
    let from = t.db.journals().audit.count();
    let t2 = Arc::new(t);
    let (t3, reg) = (t2.clone(), Arc::new(reg));
    let r = across(&t2, ENCRYPT, move || run_call(&t3, &reg, "rd", &dev(), "call", Vec::new()));
    assert_eq!(code_of(&r), "sys.permission.denied");
    assert!(stored(&t2.db, "ORDERS", "O1").starts_with("\u{1}e2:"), "the change sealed the value");
    let got = refused(&t2.db, from, "read.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t2.db, from));
    let (_, p, actor, ks, _) = &got[0];
    assert_eq!((p.str("door"), p.str("file"), p.str("program"), p.str("refusal"), p.str("access")), (Some("call"), Some("ORDERS"), Some("rd"), Some("sys.permission.denied"), Some("read")));
    assert_eq!(*ks, t2.db.catalog().state().files["ORDERS"].row.ks);
    assert_eq!(got[0].4, "O1", "the entry names the record the refused read asked for");
    assert_eq!(actor, "dev (program rd, call)");
    assert!(!format!("{:?}", notes(&t2.db, from)).contains("19.99"), "no value in an entry");
}

/// Example 2: a job writes the record it read before the change: refused at the write, nothing written, a write.refused entry with its
/// access and the true code.
#[test]
fn a_job_that_writes_a_record_read_before_the_change_is_refused_and_leaves_a_write_refused_entry() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("wr", "o = read(orders, 'O1')\ntransaction\n   write 'x' to flags, 'GO'\nend transaction\no.status = 'X'\nwrite o\n")]);
    let from = t.db.journals().audit.count();
    let t2 = Arc::new(t);
    let (t3, reg) = (t2.clone(), Arc::new(reg));
    let run = across(&t2, ENCRYPT, move || {
        let job = Job { id: "j1".into(), program: "wr".into(), args: vec![], owner: "dev".into(), schedule: Schedule::Manual, time_ms: None, output_bytes: None, created: 0, next: None, last_run: None, made_by: None, suspended: false };
        let p = dev();
        let env = Env::default();
        jobs::execute(&job, jobs::Exec { db: &t3.db, registry: &reg, catalog_version: t3.db.catalog().state().version, principal: &p, env: &env, denied_files: vec![], utc_offset: 0, client: "test", cancel: None, trigger: "manual", user_locale: None, log: None }, None).unwrap()
    });
    assert_eq!(run.status, "error", "{:?}", run.error);
    assert!(run.error.as_deref().unwrap_or("").contains("sys.permission.denied"), "{:?}", run.error);
    let s = stored(&t2.db, "ORDERS", "O1");
    assert!(s.starts_with("\u{1}e2:"), "the change sealed the value: {:?}", s);
    assert!(s.ends_with("new"), "status was not changed: {:?}", s);
    let got = refused(&t2.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t2.db, from));
    let p = &got[0].1;
    assert_eq!((p.str("door"), p.str("file"), p.str("program"), p.str("refusal"), p.str("access")), (Some("job"), Some("ORDERS"), Some("wr"), Some("sys.permission.denied"), Some("write")));
    assert_eq!(got[0].4, "O1");
}

/// A trusted `runs as developer` subroutine meets the file the change encrypted through the definer copy of the list, and its refusal
/// is recorded under ITS name (A3).
#[test]
fn a_definer_subroutine_follows_the_change_too_and_is_named_in_its_own_entry() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(
        &t,
        &reg,
        &[("entry", "transaction\n   write 'x' to flags, 'GO'\nend transaction\ncall defsub('x')\n"), ("defsub", "subroutine defsub(n) runs as developer\n   x = read(orders, 'O1')\nend subroutine\n")],
    );
    let loaded = reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let digest = loaded.infos["defsub"].digest.clone();
    approve::approve(&t.db, &loaded, &approve::Request { name: "defsub".into(), digest, definer: true, os: false, paths: Vec::new() }, &t.dir, "tester", "local").unwrap();
    let from = t.db.journals().audit.count();
    let t2 = Arc::new(t);
    let (t3, reg) = (t2.clone(), Arc::new(reg));
    let r = across(&t2, ENCRYPT, move || run_call(&t3, &reg, "entry", &dev(), "call", Vec::new()));
    assert_eq!(code_of(&r), "sys.permission.denied");
    let got = refused(&t2.db, from, "read.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t2.db, from));
    assert_eq!(got[0].1.str("program"), Some("defsub"));
    assert_eq!(got[0].2, "dev (program defsub, call)");
    assert_eq!(got[0].4, "O1", "a definer subroutine's refused read names its record too");
}

const OLD_FORM_WRITE: &str = "rec = read(orders, 'O1')\ntransaction\n   write 'x' to flags, 'GO'\nend transaction\nwrite rec to orders, 'O1'\n";

/// Clarification 11: an old-form write to a file the change encrypted leaves exactly one write.refused (the statement's own access),
/// not a read.refused for the lookup, and names the record.
#[test]
fn an_old_form_write_to_a_file_encrypted_across_the_run_leaves_one_write_refused_with_the_record() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("wr3", OLD_FORM_WRITE)]);
    let from = t.db.journals().audit.count();
    let t2 = Arc::new(t);
    let (t3, reg) = (t2.clone(), Arc::new(reg));
    let run = across(&t2, ENCRYPT, move || {
        let job = Job { id: "j1".into(), program: "wr3".into(), args: vec![], owner: "dev".into(), schedule: Schedule::Manual, time_ms: None, output_bytes: None, created: 0, next: None, last_run: None, made_by: None, suspended: false };
        let p = dev();
        let env = Env::default();
        jobs::execute(&job, jobs::Exec { db: &t3.db, registry: &reg, catalog_version: t3.db.catalog().state().version, principal: &p, env: &env, denied_files: vec![], utc_offset: 0, client: "test", cancel: None, trigger: "manual", user_locale: None, log: None }, None).unwrap()
    });
    assert_eq!(run.status, "error", "{:?}", run.error);
    let all = notes(&t2.db, from);
    let got = refused(&t2.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", all);
    assert!(refused(&t2.db, from, "read.refused").is_empty(), "{:?}", all);
    let p = &got[0].1;
    assert_eq!((p.str("door"), p.str("file"), p.str("access"), p.str("refusal")), (Some("job"), Some("ORDERS"), Some("write"), Some("sys.permission.denied")));
    assert_eq!(num(p, "status"), Some("403".to_string()));
    assert_eq!(got[0].4, "O1");
}

/// The same for an old-form delete and read of a file encrypted before the run: the statement's own access, and the record.
#[test]
fn an_old_form_delete_and_read_of_an_encrypted_file_audit_their_own_access_with_the_record() {
    let t = mk();
    op(&t.db, ENCRYPT);
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("del1", "delete orders, 'Q1'\n"), ("rd1", "rec = read(orders, 'O1')\n")]);
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "del1", &dev(), "call", Vec::new())), "sys.permission.denied");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("access"), got[0].4.as_str()), (Some("delete"), "Q1"));
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "rd1", &dev(), "call", Vec::new())), "sys.permission.denied");
    let got = refused(&t.db, from, "read.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("access"), got[0].4.as_str()), (Some("read"), "O1"));
}

/// Clarification 12: a refused record statement names its record - a static read, an old-form read at a grant gap (in a call and in a
/// job), a write and a delete - and only `catalog{}` (no record named) leaves it empty.
#[test]
fn a_refusal_names_the_record_the_statement_asked_for_and_is_empty_only_where_none_is_named() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(
        &t,
        &reg,
        &[
            ("gap2", "x = read(customers, 'C1')\n"),
            ("gap3", "c = catalog{'CUSTOMERS'}\n"),
            ("del2", "delete customers, 'Q1'\n"),
        ],
    );
    let ro = narrowed(&["ORDERS"], &[("CUSTOMERS", Rights::of(&[Right::Read]))]);
    // a read refused at a grant gap names the record - in a call and in a job
    for why in ["call", "job j1"] {
        let from = t.db.journals().audit.count();
        assert_eq!(code_of(&run_call(&t, &reg, "gap2", &dev_with(&["ORDERS"]), why, Vec::new())), "sys.permission.denied", "{}", why);
        let got = refused(&t.db, from, "read.refused");
        assert_eq!(got.len(), 1, "{} {:?}", why, notes(&t.db, from));
        assert_eq!(got[0].4, "C1", "{}", why);
    }
    // no record named: empty
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "gap3", &dev_with(&["ORDERS"]), "call", Vec::new())), "permission.denied");
    assert_eq!(refused(&t.db, from, "read.refused")[0].4, "");
    // a delete refused for the right: the record, as access delete
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "del2", &ro, "call", Vec::new())), "sys.permission.denied");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!((got[0].1.str("access"), got[0].4.as_str()), (Some("delete"), "Q1"));
}

/// DF-15 P10 (A5): when the audit entry of a refusal cannot be written, the refusal is unchanged and the log hears of it once for the
/// run.  The audit is made unwritable by retiring the database's journals (as a restore's swap does): every entry through them is refused.
#[test]
fn a_refusal_whose_audit_entry_cannot_be_written_stands_and_is_logged_once() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("warn1", &format!("{}write 'z' to customers, 'C9'\n", LOOP))]);
    t.db.journals().retire_on_ok(|| Ok::<(), ()>(())).unwrap();
    assert!(t.db.journals().is_retired());
    let lines: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let l2 = lines.clone();
    let hook: runner::LogHook = Arc::new(move |level: &str, msg: &str| l2.lock().unwrap().push((level.to_string(), msg.to_string())));
    let loaded = reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let env = Env::default();
    let p = dev_with(&["ORDERS"]);
    let r = runner::run(RunRequest {
        db: &t.db,
        loaded,
        program: "warn1".to_string(),
        args: Vec::new(),
        principal: &p,
        client: "test",
        limits: Default::default(),
        utc_offset: 0,
        env: &env,
        denied_files: Vec::new(),
        door: auth::authz::Door::FormHandler,
        cancel: None,
        why: "call",
        user_locale: None,
        log: Some(hook),
    });
    // five caught read refusals, then the write's refusal ends the run - as it would with a working audit
    assert_eq!(code_of(&r), "permission.denied");
    let got = lines.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "one hook call for the whole run: {:?}", got);
    assert_eq!(got[0].0, "warn");
    assert!(got[0].1.contains("an audit entry for a refused access could not be written"), "{}", got[0].1);
    assert!(got[0].1.contains("program warn1"), "{}", got[0].1);
}

const LOOP: &str ="for i = 1 to 5\n   try\n      c = catalog{'CUSTOMERS'}\n   catch 'permission.denied' as e\n      print e.code\n   end try\nnext i\n";

/// Example 6: a grant gap caught in a loop is audited once, with the code the program was given; the control (granted) leaves none; a
/// read in the same run that is raised fatally leaves its own entry.
#[test]
fn a_caught_grant_gap_in_a_loop_is_audited_once_and_a_fatal_read_gets_its_own_entry() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("loop", LOOP), ("loopr", &format!("{}x = read(customers, 'C1')\n", LOOP))]);
    // control: customers granted - no entry
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "loop", &dev_with(&["ORDERS", "CUSTOMERS"]), "call", Vec::new());
    assert_eq!(code_of(&r), "ok");
    assert!(refused(&t.db, from, "read.refused").is_empty());
    // not granted: five catches, one entry
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "loop", &dev_with(&["ORDERS"]), "call", Vec::new());
    assert_eq!(r.as_ref().map(|r| r.output.clone()).unwrap_or_default(), "permission.denied\n".repeat(5));
    let got = refused(&t.db, from, "read.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("door"), got[0].1.str("file"), got[0].1.str("refusal"), got[0].1.str("access")), (Some("call"), Some("CUSTOMERS"), Some("permission.denied"), Some("read")));
    assert_eq!(num(&got[0].1, "status"), Some("403".to_string()));
    // then the fatal read: two entries (a different refusal is a different key)
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "loopr", &dev_with(&["ORDERS"]), "call", Vec::new());
    assert_eq!(code_of(&r), "sys.permission.denied");
    let got = refused(&t.db, from, "read.refused");
    let mut codes: Vec<&str> = got.iter().filter_map(|g| g.1.str("refusal")).collect();
    codes.sort();
    assert_eq!(codes, vec!["permission.denied", "sys.permission.denied"], "{:?}", notes(&t.db, from));
    assert_eq!(got[0].1.str("access"), Some("read"));
    // the same refusal under the form door and the job door carries its word
    let from = t.db.journals().audit.count();
    let _ = run_call(&t, &reg, "loop", &dev_with(&["ORDERS"]), "form handler", Vec::new());
    let _ = run_call(&t, &reg, "loop", &dev_with(&["ORDERS"]), "job j1", Vec::new());
    let doors: Vec<String> = refused(&t.db, from, "read.refused").iter().map(|g| g.1.str("door").unwrap_or("").to_string()).collect();
    assert_eq!(doors, vec!["form", "job"]);
}

/// A4: 150 distinct refused names give 100 entries and, when the run ends, one entry with the exact count of the 50 not each audited.
#[test]
fn the_cap_is_a_hundred_entries_then_one_entry_with_the_exact_count() {
    let t = mk();
    for i in 1..=150 {
        op(&t.db, &format!(r#"{{"op":"create_file","file":"X{}"}}"#, i));
    }
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("many", "for i = 1 to 150\n   try\n      c = catalog{'X' : i}\n   catch 'permission.denied' as e\n      n = 1\n   end try\nnext i\n")]);
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "many", &dev_with(&["ORDERS"]), "call", Vec::new());
    assert_eq!(code_of(&r), "ok");
    let got = refused(&t.db, from, "read.refused");
    assert_eq!(got.len(), 101, "100 entries and the end entry");
    let end: Vec<_> = got.iter().filter(|g| g.1.str("file") == Some("*")).collect();
    assert_eq!(end.len(), 1);
    assert_eq!(num(&end[0].1, "count"), Some("50".to_string()));
    // the message carries N and the program
    let msgs: Vec<String> = t
        .db
        .journals()
        .audit
        .entries(from, 5000)
        .unwrap()
        .into_iter()
        .filter_map(|(_, e)| json::parse(std::str::from_utf8(e.after.as_deref()?).ok()?).ok().and_then(|j| j.str("text").map(String::from)))
        .filter(|m| m.contains("further reads refused"))
        .collect();
    assert_eq!(msgs, vec!["50 further reads refused to program many or the programs it called in this run were not each audited".to_string()]);
}

/// A write refused at a grant gap names its access and the code the program was given.
#[test]
fn a_refused_write_names_its_access_and_the_true_code() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("wr2", "write 'z' to customers, 'C9'\n")]);
    let from = t.db.journals().audit.count();
    let p = narrowed(&["ORDERS"], &[("CUSTOMERS", Rights::of(&[Right::Read]))]);
    let r = run_call(&t, &reg, "wr2", &p, "call", Vec::new());
    assert_eq!(code_of(&r), "sys.permission.denied");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("access"), got[0].1.str("refusal")), (Some("write"), Some("sys.permission.denied")));
    assert_eq!(got[0].4, "C9");
}

/// A5: the log hook is the runner's way to say an audit entry could not be written (once per run); while entries are written it says
/// nothing and the refusal is the program's own.  (The journal cannot be made to fail in a unit test: the failure path is the hook call
/// in `Refusals::append`, which `warned` bounds to one.)
#[test]
fn the_log_hook_is_silent_while_entries_are_written() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    for i in 1..=3 {
        op(&t.db, &format!(r#"{{"op":"create_file","file":"Y{}"}}"#, i));
    }
    deploy(&t, &reg, &[("loop6", "for i = 1 to 3\n   try\n      c = catalog{'Y' : i}\n   catch 'permission.denied' as e\n      n = 1\n   end try\nnext i\n")]);
    let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let l2 = lines.clone();
    let loaded = reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let env = Env::default();
    let hook: runner::LogHook = Arc::new(move |level: &str, msg: &str| l2.lock().unwrap().push(format!("{} {}", level, msg)));
    let p = dev_with(&["ORDERS"]);
    let res = runner::run(RunRequest {
        db: &t.db,
        loaded,
        program: "loop6".into(),
        args: Vec::new(),
        principal: &p,
        client: "test",
        limits: Default::default(),
        utc_offset: 0,
        env: &env,
        denied_files: Vec::new(),
        door: auth::authz::Door::FormHandler,
        cancel: None,
        why: "call",
        user_locale: None,
        log: Some(hook),
    });
    assert_eq!(code_of(&res), "ok", "the refusal does not depend on the entry");
    // when the entries can be written the hook says nothing
    assert!(lines.lock().unwrap().is_empty(), "{:?}", lines.lock().unwrap());
}

/// V3 at the start: a file already encrypted is refused as before, with or without the caller naming it.
#[test]
fn a_file_encrypted_before_the_run_is_refused_whether_or_not_the_caller_named_it() {
    let t = mk();
    op(&t.db, ENCRYPT);
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("rd2", "x = read(orders, 'O1')\n")]);
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "rd2", &dev(), "call", Vec::new())), "sys.permission.denied");
    assert_eq!(code_of(&run_call(&t, &reg, "rd2", &dev(), "call", vec!["ORDERS".into()])), "sys.permission.denied");
    // one entry for each run: the cap and the key are per run
    assert_eq!(refused(&t.db, from, "read.refused").len(), 2);
    let _ = Rights::of(&[Right::Read]);
}

/// Clarification 12 (amended): the record id is compiled BEFORE the file operand, so a `try ... catch` inside a function the id
/// expression calls neither makes the encrypted-file refusal catchable nor costs its entry: the run ends fatal, one write.refused, the id.
#[test]
fn a_try_catch_inside_the_id_expression_neither_catches_the_fatal_refusal_nor_loses_its_entry() {
    let t = mk();
    op(&t.db, ENCRYPT);
    let reg = Registry::new(t.db.catalog().scope);
    let src = "try\n   write 'z' to orders, pick('Q1')\ncatch 'sys.permission.denied' as e\n   print 'caught'\nend try\nprint 'after'\nfunction pick(n)\n   try\n      c = catalog{'CUSTOMERS'}\n   catch 'permission.denied' as e\n      n = n\n   end try\n   return n\nend function\n";
    deploy(&t, &reg, &[("idtry", src)]);
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "idtry", &dev_with(&["ORDERS"]), "call", Vec::new());
    assert_eq!(code_of(&r), "sys.permission.denied", "fatal, not caught");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("file"), got[0].1.str("access"), got[0].4.as_str()), (Some("ORDERS"), Some("write"), "Q1"));
    assert!(refused(&t.db, from, "read.refused").iter().all(|n| n.1.str("file") != Some("ORDERS")), "{:?}", notes(&t.db, from));
}

/// A nested old-form write inside the id expression runs (its own file is open to it); the outer statement's refusal is its own,
/// one entry, with the id the expression gave.
#[test]
fn a_nested_old_form_write_in_the_id_expression_runs_and_the_outer_refusal_keeps_its_own_entry() {
    let t = mk();
    op(&t.db, ENCRYPT);
    let reg = Registry::new(t.db.catalog().scope);
    let src = "write 'a' to orders, mk('b')\nfunction mk(n)\n   write 'nested' to customers, 'N1'\n   return 'O9'\nend function\n";
    deploy(&t, &reg, &[("idnest", src)]);
    let from = t.db.journals().audit.count();
    let r = run_call(&t, &reg, "idnest", &dev_with(&["ORDERS", "CUSTOMERS"]), "call", Vec::new());
    assert_eq!(code_of(&r), "sys.permission.denied");
    assert_eq!(stored(&t.db, "CUSTOMERS", "N1"), "nested", "the nested write was made");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("file"), got[0].4.as_str()), (Some("ORDERS"), "O9"));
}

/// A grant gap: a by-name old-form write is refused at the lookup (write.refused, access write, the catchable code) naming the id it was to write; a
/// delete with no right names its id as access delete.
#[test]
fn a_grant_gap_write_and_delete_name_their_ids() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("gw", "write 'z' to customers, 'C9'\n"), ("gd", "delete customers, 'Q1'\n")]);
    let p = dev_with(&["ORDERS"]);
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "gw", &p, "call", Vec::new())), "permission.denied");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("refusal"), got[0].1.str("access"), got[0].4.as_str()), (Some("permission.denied"), Some("write"), "C9"));
    assert_eq!(num(&got[0].1, "status"), Some("403".to_string()));
    assert!(refused(&t.db, from, "read.refused").is_empty());
    let from = t.db.journals().audit.count();
    assert_eq!(code_of(&run_call(&t, &reg, "gd", &p, "call", Vec::new())), "sys.permission.denied");
    let got = refused(&t.db, from, "write.refused");
    assert_eq!(got.len(), 1, "{:?}", notes(&t.db, from));
    assert_eq!((got[0].1.str("access"), got[0].4.as_str()), (Some("delete"), "Q1"));
}

/// Clarification 15: a refusal met when FOLLOWING a ref names the record the ref points to, in a call and in a job; `catalog{}` stays empty.
#[test]
fn a_refusal_when_following_a_ref_names_the_record_the_ref_points_to() {
    let t = mk();
    op(&t.db, r#"{"op":"define_field","file":"CUSTOMERS","name":"FULLNAME","pos":1,"type":"text"}"#);
    op(&t.db, r#"{"op":"create_file","file":"ORD3"}"#);
    op(&t.db, r#"{"op":"define_field","file":"ORD3","name":"CUST","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORD3_PLACED"}}"#);
    put(&t.db, "ORD3", "R1", "C1");
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("follow", "x = read(ord3, 'R1')\nprint x.cust.fullname\n")]);
    for why in ["call", "job j1"] {
        let from = t.db.journals().audit.count();
        assert_eq!(code_of(&run_call(&t, &reg, "follow", &dev_with(&["ORD3"]), why, Vec::new())), "sys.permission.denied", "{}", why);
        let got = refused(&t.db, from, "read.refused");
        assert_eq!(got.len(), 1, "{} {:?}", why, notes(&t.db, from));
        assert_eq!((got[0].1.str("file"), got[0].4.as_str()), (Some("CUSTOMERS"), "C1"), "{}", why);
    }
}
