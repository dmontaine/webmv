// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-55: a catalog change never takes a program out of the deployment.  The registry's side: a program a catalog change breaks stays
//! in the deployment as a held stub (`hold`, as delivered) that raises `sys.program.broken` before it runs and that a bare `catch` does
//! not take, or runs leniently to the line that uses what is gone (`run`); an addition never holds anything (E2); the cause going away
//! releases the program with no deploy step (D7); the compile cache's key holds the mode (H1, I5); `current_at` compiles against the
//! state it is given (I10); a deployment made before this round with a removed form is a stub, never left out (H6, ex9); and what a
//! rebuild costs (I4) is measured here.

use auth::{Level, Principal};
use crypto::SecretKey;
use programs::approve;
use programs::deploy::{newly_affected, Loaded, PromoteError, Registry};
use programs::runner::{self, Env, RunFailure, RunRequest, RunResult};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use store::ks::PROGRAMS;
use store::Batch;
use text::json;

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    db: db::Database,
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
    let dir = PathBuf::from(format!("/tmp/wmv-df55-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    op(&db, r#"{"op":"create_file","file":"ORDERS"}"#);
    op(&db, r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
    op(&db, r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":2,"type":"text"}"#);
    let ks = db.catalog().state().files["ORDERS"].row.ks;
    db.session().write(ks, b"O1", "19.99\u{1d}new".as_bytes()).unwrap();
    T { dir, db }
}

fn cv(t: &T) -> u64 {
    t.db.catalog().state().version
}

fn deploy(t: &T, reg: &Registry, bundle: &[(&str, &str)]) -> u64 {
    let b: Vec<(String, String)> = bundle.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
    reg.deploy(&t.db, &b, "tester", "local", cv(t)).unwrap_or_else(|e| panic!("deploy: {:?}", e.to_string())).loaded.version
}

fn run(t: &T, loaded: Arc<Loaded>, program: &str) -> Result<RunResult, RunFailure> {
    let who = Principal { user: "dev".into(), level: Level::Developer, files: BTreeMap::new(), decrypt: BTreeMap::new(), token: None, ai: false, os: false, elevated: false, raw_read: false };
    let env = Env::default();
    runner::run(RunRequest {
        db: &t.db,
        loaded,
        program: program.to_string(),
        args: Vec::new(),
        principal: &who,
        client: "test",
        limits: Default::default(),
        utc_offset: 0,
        env: &env,
        denied_files: Vec::new(),
        allow_os: false,
        cancel: None,
        why: "call",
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

fn live(t: &T, reg: &Registry) -> Arc<Loaded> {
    reg.current(&t.db, cv(t)).unwrap()
}

const P: &str = "subroutine p(n)\n   o = read(orders, 'O1')\n   print 'first'\n   print o.amount\nend subroutine\n";
const MAIN: &str = "call p(1)\nprint 'after'\n";
const MAIN_CATCH: &str = "try\n   call p(1)\ncatch\n   print 'caught'\nend try\nprint 'after'\n";

#[test]
fn ex1_a_dropped_field_holds_the_program_in_the_deployment_and_the_change_names_it() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("p", P), ("main", MAIN), ("main_catch", MAIN_CATCH)]);
    let before = live(&t, &reg);
    assert!(before.problems.is_empty() && before.infos.contains_key("p"));
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let after = live(&t, &reg);
    // still in the deployment, as a stub: held, not callable, in no list of callable programs
    let h = after.held("p").expect("p is held");
    assert_eq!((h.code.as_str(), h.line, h.held), ("B0222", 4, true), "{:?}", after.problems);
    assert!(!after.infos.contains_key("p") && after.deployment.broken("p") == Some("B0222") && after.deployment.get("p").is_none());
    assert!(after.infos.contains_key("main"), "the callers are not held");
    // the change's list: newly held, the live version only (E5, E17)
    let hit = newly_affected(&before, &after);
    assert_eq!(hit.len(), 1);
    assert_eq!((hit[0].name.as_str(), hit[0].code.as_str(), hit[0].held), ("p", "B0222", true));
    assert!(newly_affected(&after, &after).is_empty(), "nothing is newly affected the second time");
    // E18: the held program does nothing at all - not even the line before the failing one
    let r = run(&t, after.clone(), "p");
    assert!(code_of(&r).starts_with("start: sys.program.broken"), "{}", code_of(&r));
    // E3 / H7: a caller gets sys.program.broken, and a bare catch does not take a sys.* code
    assert_eq!(code_of(&run(&t, after.clone(), "main")), "sys.program.broken");
    assert_eq!(code_of(&run(&t, after.clone(), "main_catch")), "sys.program.broken");
    // the message carries the code and the name, never source text
    if let Err(RunFailure::Vm(e)) = run(&t, after.clone(), "main") {
        assert!(e.message.contains("B0222") && !e.message.contains("amount") && !e.message.to_lowercase().contains("o."), "{}", e.message);
    }
}

#[test]
fn ex1_with_run_the_program_runs_to_the_line_that_uses_what_is_gone_and_a_write_before_it_happens() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    reg.set_hold_source(Arc::new(|| false));
    deploy(&t, &reg, &[("p", P), ("w", "subroutine w(n)\n   write 'x' to orders, 'O2'\n   o = read(orders, 'O1')\n   print o.amount\nend subroutine\n")]);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let after = live(&t, &reg);
    assert!(after.infos.contains_key("p") && after.held("p").is_none(), "run: not held");
    assert_eq!(after.problems.iter().filter(|p| !p.held).count(), 2, "{:?}", after.problems);
    assert!(after.problems.iter().all(|p| p.code == "B0222" && !p.held));
    let r = run(&t, after.clone(), "p");
    assert_eq!(code_of(&r), "field.unknown", "{}", code_of(&r));
    // under run the write before the failing line happens (the warning's own claim: a partial update)
    let r = run(&t, after.clone(), "w");
    assert_eq!(code_of(&r), "field.unknown");
    let ks = t.db.catalog().state().files["ORDERS"].row.ks;
    assert!(store::Reader::get(t.db.store().as_ref(), ks, b"O2").unwrap().is_some(), "the write before the failing line happened");
}

#[test]
fn e18_under_hold_a_write_before_the_failing_line_never_happens() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("w", "subroutine w(n)\n   write 'x' to orders, 'O2'\n   o = read(orders, 'O1')\n   print o.amount\nend subroutine\n")]);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let after = live(&t, &reg);
    assert!(after.held("w").is_some());
    assert!(code_of(&run(&t, after, "w")).contains("sys.program.broken"));
    let ks = t.db.catalog().state().files["ORDERS"].row.ks;
    assert!(store::Reader::get(t.db.store().as_ref(), ks, b"O2").unwrap().is_none(), "nothing was written");
}

#[test]
fn ex2_defining_the_field_again_releases_the_program_with_no_deploy_step() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("p", P)]);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    assert!(live(&t, &reg).held("p").is_some());
    // the setting changing is picked up by the next load too (the hold source is read at every load)
    op(&t.db, r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":3,"type":"text"}"#);
    let back = live(&t, &reg);
    assert!(back.problems.is_empty() && back.infos.contains_key("p") && back.deployment.broken("p").is_none(), "{:?}", back.problems);
    assert_eq!(code_of(&run(&t, back, "p")), "ok");
}

#[test]
fn a_change_of_the_setting_is_picked_up_by_the_next_load() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let hold = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let h2 = hold.clone();
    reg.set_hold_source(Arc::new(move || h2.load(Ordering::SeqCst)));
    deploy(&t, &reg, &[("p", P)]);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    assert!(live(&t, &reg).held("p").is_some());
    hold.store(false, Ordering::SeqCst);
    let l = live(&t, &reg);
    assert!(l.held("p").is_none() && l.infos.contains_key("p") && !l.hold, "{:?}", l.problems);
    hold.store(true, Ordering::SeqCst);
    assert!(live(&t, &reg).held("p").is_some());
}

#[test]
fn ex3_to_ex5_an_addition_never_produces_a_diagnostic_in_any_mode() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    // ex3: `o..len` is the member len of the record's text; ex4: a field LEN is added; ex5: a bare name in a where is the program's
    let src = "subroutine a(n)\n   o = read(orders, 'O1')\n   print o..len\nend subroutine\n";
    deploy(&t, &reg, &[("a", src)]);
    op(&t.db, r#"{"op":"define_field","file":"ORDERS","name":"LEN","pos":3,"type":"text"}"#);
    for hold in [true, false] {
        reg.set_hold_source(Arc::new(move || hold));
        let l = live(&t, &reg);
        assert!(l.problems.is_empty() && l.infos.contains_key("a"), "hold={}: {:?}", hold, l.problems);
    }
}

#[test]
fn ex6_ex7_a_file_made_with_the_name_of_a_variable_is_a_warning_that_never_holds() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("q", "subroutine q()\n   score = 1 + 1\n   print score\nend subroutine\n")]);
    op(&t.db, r#"{"op":"create_file","file":"SCORE"}"#);
    for hold in [true, false] {
        reg.set_hold_source(Arc::new(move || hold));
        let l = live(&t, &reg);
        assert!(l.infos.contains_key("q") && l.held("q").is_none(), "hold={}: {:?}", hold, l.problems);
        let w: Vec<_> = l.problems.iter().filter(|p| p.name == "q").collect();
        assert_eq!(w.len(), 1, "{:?}", l.problems);
        assert_eq!((w[0].code.as_str(), w[0].held), ("B0228", false));
        assert_eq!(code_of(&run(&t, l, "q")), "ok", "the variable is still the variable");
    }
}

#[test]
fn h1_i5_the_cache_never_lets_a_lenient_compile_answer_for_a_strict_one() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    // v1: a good program, live; v2: a candidate whose source names a field that is gone (stored without a catalog, as an older deploy did)
    deploy(&t, &reg, &[("ok", "subroutine ok(n)\n   print n\nend subroutine\n")]);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let prep = Registry::prepare(&[("p".to_string(), P.to_string())]).unwrap();
    assert!(prep.diags.is_empty());
    let cand = reg.store_candidate(&t.db, prep, Vec::new(), None, "tester", "local", cv(&t)).unwrap().loaded.version;
    // (a deploy clears what was loaded for a preview, as it does after any deploy)
    deploy(&t, &reg, &[("ok2", "subroutine ok2(n)\n   print n\nend subroutine\n")]);
    // a preview rebuilds it as a catalog change would (a held stub) and CACHES that compile ...
    let l = reg.load_version(&t.db, cand, cv(&t)).unwrap();
    assert!(l.held("p").is_some());
    // ... and promoting it - a version never live - is checked strictly all the same: refused
    match reg.promote(&t.db, cand, "tester", "local", cv(&t), &|_| Ok(())) {
        Err(PromoteError::Refused(m)) => assert!(m.contains("B0222") && m.contains("do not compile"), "{}", m),
        Err(e) => panic!("{}", e),
        Ok(_) => panic!("a never-live version that the catalog breaks was promoted"),
    }
}

#[test]
fn ex10_a_rollback_to_a_version_that_was_live_is_promoted_with_its_held_programs_listed() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let v1 = deploy(&t, &reg, &[("p", P)]);
    let v2 = deploy(&t, &reg, &[("other", "subroutine other(n)\n   print n\nend subroutine\n")]);
    assert!(v2 > v1);
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let promoted = reg.promote(&t.db, v1, "tester", "local", cv(&t), &|_| Ok(())).unwrap_or_else(|e| panic!("{}", e));
    assert_eq!(promoted.to, v1);
    assert!(promoted.new.held("p").is_some(), "{:?}", promoted.new.problems);
    assert_eq!(live(&t, &reg).version, v1);
}

#[test]
fn i10_current_at_compiles_against_the_state_it_is_given() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("p", P)]);
    let old = t.db.catalog().state();
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let new = t.db.catalog().state();
    assert!(new.version > old.version);
    let l_new = reg.current_at(&t.db, &new).unwrap();
    assert_eq!(l_new.catalog_version, new.version);
    assert!(l_new.held("p").is_some());
    // the BEFORE list of a change: the old state, labelled with its own version, no problem
    let l_old = reg.current_at(&t.db, &old).unwrap();
    assert_eq!(l_old.catalog_version, old.version);
    assert!(l_old.problems.is_empty() && l_old.infos.contains_key("p"), "{:?}", l_old.problems);
    assert_eq!(newly_affected(&l_old, &l_new).len(), 1);
}

const REMOVED: &str = "subroutine p(n)\n   f = 'a'\n   g = 'b'\n   closeseq f, g\nend subroutine\n";

#[test]
fn ex9_a_deployment_made_by_an_older_binary_with_a_removed_form_is_a_stub_not_a_hole() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let v = deploy(&t, &reg, &[("p", "subroutine p(n)\n   print n\nend subroutine\n"), ("main", MAIN)]);
    let mut b = Batch::new();
    b.put(PROGRAMS, format!("v/{:08}/src/p", v).as_bytes(), REMOVED.as_bytes());
    t.db.commit(b, &[]).unwrap();
    let fresh = Registry::new(t.db.catalog().scope);
    let l = fresh.current(&t.db, cv(&t)).unwrap();
    let h = l.held("p").expect("a stub");
    assert_eq!(h.code, "B0147");
    assert!(!l.infos.contains_key("p") && l.deployment.broken("p").is_some());
    // sys.program.broken, the code only; wmv trust --list still says it needs editing (compile_problem reads a stub as "did not compile")
    assert_eq!(code_of(&run(&t, l.clone(), "main")), "sys.program.broken");
    assert_eq!(approve::compile_problem(&l, "p").as_deref(), Some("B0147"));
    // and it is never promoted from a kept version (DF-27): a stub that is not the catalog's
    let v2 = deploy(&t, &fresh, &[("other", "subroutine other(n)\n   print n\nend subroutine\n")]);
    assert!(v2 > v);
    match Registry::new(t.db.catalog().scope).promote(&t.db, v, "tester", "local", cv(&t), &|_| Ok(())) {
        Err(PromoteError::Refused(m)) => assert!(m.contains("B0147"), "{}", m),
        _ => panic!("promoted a version with a form an upgrade removed"),
    }
}

#[test]
fn i4_what_a_rebuild_costs_is_measured() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let n = 200;
    let progs: Vec<(String, String)> = (0..n).map(|i| (format!("prog{:03}", i), format!("subroutine prog{:03}(n)\n   o = read(orders, 'O1')\n   x = n + {}\n   print o.status : x\nend subroutine\n", i, i))).collect();
    let bundle: Vec<(&str, &str)> = progs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    deploy(&t, &reg, &bundle);
    let first = std::time::Instant::now();
    op(&t.db, r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":3,"type":"text"}"#);
    let l = live(&t, &reg);
    let rebuild = first.elapsed();
    assert_eq!(l.infos.len(), n);
    assert!(l.problems.is_empty());
    eprintln!("df55a I4: a rebuild of {} programs after a catalog change took {:?} ({:?} each)", n, rebuild, rebuild / n as u32);
    // a generous bound: a rebuild is a compile of every program; it must stay interactive
    assert!(rebuild < std::time::Duration::from_secs(60), "{:?}", rebuild);
    // the same catalog version is a cache hit: nothing is compiled again
    let again = std::time::Instant::now();
    let l2 = live(&t, &reg);
    assert!(Arc::ptr_eq(&l, &l2));
    assert!(again.elapsed() < std::time::Duration::from_millis(500));
}

#[test]
fn i9_a_lazy_rebuild_writes_no_audit_entry() {
    // the audit entry of a program a change affected is written by the change path (the API); a rebuild in `current` only logs, so a
    // second process's lazy rebuild (or `wmv catalog`'s) never duplicates it.  A crash between the catalog commit and the entry loses
    // that entry (the gap I9 states): the next lazy rebuild still logs, and the problems stay visible in the deployment's status.
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    deploy(&t, &reg, &[("p", P)]);
    let from = t.db.journals().audit.entries(0, 100_000).unwrap().len();
    op(&t.db, r#"{"op":"drop_field","file":"ORDERS","name":"AMOUNT"}"#);
    let mid = t.db.journals().audit.entries(0, 100_000).unwrap().len();
    assert!(live(&t, &reg).held("p").is_some());
    let after = t.db.journals().audit.entries(0, 100_000).unwrap().len();
    assert!(mid > from, "the change itself is audited by the catalog");
    assert_eq!(mid, after, "the rebuild writes nothing");
}
