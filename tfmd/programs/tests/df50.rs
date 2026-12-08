// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-50 S10 on the registry: a version promoted before the allow list of a `safe function` is REBUILT with the checker of its own day -
//! the function is B0282 (listed, never held, one DATABASE audit entry for each program and each module, still one after a restart) and
//! runs as before; a new deployment, a never-promoted version's promotion and the check are strict (B0274, 422).

use auth::{Level, Principal};
use crypto::SecretKey;
use programs::deploy::{DeployError, Loaded, PromoteError, Registry};
use programs::runner::{self, Env, RunFailure, RunRequest, RunResult};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use store::ks::PROGRAMS;
use store::Batch;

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

fn mk() -> T {
    let dir = PathBuf::from(format!("/tmp/wmv-df50-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    T { dir, db }
}

fn cv(t: &T) -> u64 {
    t.db.catalog().state().version
}

fn bundle(b: &[(&str, &str)]) -> Vec<(String, String)> {
    b.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect()
}

fn deploy(t: &T, reg: &Registry, b: &[(&str, &str)]) -> u64 {
    reg.deploy(&t.db, &bundle(b), "tester", "local", cv(t)).unwrap_or_else(|e| panic!("deploy: {:?}", e.to_string())).loaded.version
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

/// What a version made before df50 held: the source replaced behind the registry's back, as an older binary stored it.
fn as_older_binary_stored(t: &T, v: u64, name: &str, src: &str) {
    let mut b = Batch::new();
    b.put(PROGRAMS, format!("v/{:08}/src/{}", v, name).as_bytes(), src.as_bytes());
    t.db.commit(b, &[]).unwrap();
}

const CLEAN: &str = "subroutine p(n)\n   print n\nend subroutine\n";
// (a safe function that calls a plain one: what the checker of before df50 let by)
const OLD: &str = "subroutine p(n)\n   print vat(n)\n   return\nsafe function vat(n)\n   return twice(n)\nend function\nfunction twice(n)\n   return n * 2\nend function\n";
const OLD_MODULE: &str = "safe function vat(n)\n   return twice(n)\nend function\nfunction twice(n)\n   return n * 2\nend function\n";

fn audit_count(t: &T) -> usize {
    // (the journal also anchors itself now and then: only the written entries are ours)
    t.db.journals().audit.entries(0, 100_000).unwrap().iter().filter(|e| format!("{:?}", e.1.action) == "Write").count()
}

#[test]
fn ex9_a_version_promoted_before_df50_is_rebuilt_with_b0282_and_runs_as_before() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let v = deploy(&t, &reg, &[("p", CLEAN), ("main", "call p(4)\n")]);
    as_older_binary_stored(&t, v, "p", OLD);
    let fresh = Registry::new(t.db.catalog().scope);
    let l = fresh.current(&t.db, cv(&t)).unwrap();
    let p: Vec<_> = l.problems.iter().filter(|x| x.name == "p").collect();
    assert_eq!(p.len(), 1, "{:?}", l.problems);
    assert_eq!((p[0].code.as_str(), p[0].held), ("B0282", false), "{:?}", l.problems);
    assert!(l.held("p").is_none() && l.infos.contains_key("p"), "never held");
    // it runs exactly as before (the old behaviour continues)
    match run(&t, l.clone(), "main") {
        Ok(r) => assert_eq!(r.output, "8\n"),
        Err(e) => panic!("{:?}", match e {
            RunFailure::Vm(e) => e.code,
            RunFailure::Start(m) => m,
        }),
    }
    // `hold` never holds for it
    fresh.set_hold_source(Arc::new(|| true));
    let l2 = fresh.current(&t.db, cv(&t)).unwrap();
    assert!(l2.held("p").is_none());
}

#[test]
fn one_audit_entry_for_each_program_and_each_module_and_one_after_a_restart() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    let v = deploy(&t, &reg, &[("p", CLEAN), ("m", "subroutine m(n)\n   print n\nend subroutine\n"), ("main", "call p(4)\n")]);
    as_older_binary_stored(&t, v, "p", "use m\nsubroutine p(n)\n   print vat(n)\nend subroutine\n");
    as_older_binary_stored(&t, v, "m", OLD_MODULE);
    let before = audit_count(&t);
    let fresh = Registry::new(t.db.catalog().scope);
    let l = fresh.current(&t.db, cv(&t)).unwrap();
    let names: Vec<&str> = l.problems.iter().filter(|x| x.code == "B0282").map(|x| x.name.as_str()).collect();
    assert!(names.contains(&"m") && names.contains(&"p"), "{:?}", l.problems);
    let first = audit_count(&t);
    assert_eq!(first - before, 2, "one entry for the program and one for the module");
    // a restart (a registry that has never seen it) tells nothing again
    let again = Registry::new(t.db.catalog().scope);
    again.current(&t.db, cv(&t)).unwrap();
    assert_eq!(audit_count(&t), first);
}

#[test]
fn a_new_deployment_is_strict_and_so_is_the_first_promotion_of_a_candidate() {
    let t = mk();
    let reg = Registry::new(t.db.catalog().scope);
    match reg.deploy(&t.db, &bundle(&[("p", OLD)]), "tester", "local", cv(&t)) {
        Err(DeployError::Compile(ds)) => assert!(ds.iter().any(|d| d.code == "B0274"), "{:?}", ds.iter().map(|d| d.code).collect::<Vec<_>>()),
        _ => panic!("a new deployment must refuse the function"),
    }
    // a candidate never promoted, holding a newly refused function (stored by an older binary), is refused at its promotion with B0274
    let v1 = deploy(&t, &reg, &[("p", CLEAN)]);
    let prep = Registry::prepare(&bundle(&[("p", CLEAN), ("q", "subroutine q(n)\n   print n\nend subroutine\n")])).unwrap();
    let v2 = reg.store_candidate(&t.db, prep, Vec::new(), None, "tester", "local", cv(&t)).unwrap_or_else(|e| panic!("{}", e)).loaded.version;
    assert!(v2 > v1);
    as_older_binary_stored(&t, v2, "q", OLD);
    match Registry::new(t.db.catalog().scope).promote(&t.db, v2, "tester", "local", cv(&t), &|_| Ok(())) {
        Err(PromoteError::Refused(m)) => assert!(m.contains("B0274"), "{}", m),
        Err(e) => panic!("{}", e),
        Ok(_) => panic!("a never-promoted version with a newly refused function was promoted"),
    }
}
