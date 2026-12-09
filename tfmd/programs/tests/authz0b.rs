// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-0b on the program side: the runner asks `auth::authz::decide` and tells a program the words it has always been told.  What the
//! black-box capture cannot reach (clarification A8): the `os` test per door, the three `os` refusals told apart, a definer program that
//! ignores its caller's grants and an untrusted one that does not, the encrypted-file test before any grant, a job's door by hand and by
//! schedule, and the grant refusals' words.

use auth::authz::Door;
use auth::{Level, Principal, Right, Rights};
use crypto::SecretKey;
use programs::approve;
use programs::deploy::Registry;
use programs::jobs::{self, Job, Schedule};
use programs::runner::{self, Env, RunFailure, RunRequest, RunResult};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use text::json;

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    db: Arc<db::Database>,
    reg: Registry,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn op(d: &db::Database, j: &str) {
    d.catalog().apply("admin", "local", &json::parse(j).unwrap()).unwrap_or_else(|e| panic!("{}: {}", j, e));
}

fn mk(bundle: &[(&str, &str)]) -> T {
    let dir = PathBuf::from(format!("/tmp/tfmd-authz0b-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Arc::new(db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap());
    op(&db, r#"{"op":"create_file","file":"ORDERS"}"#);
    op(&db, r#"{"op":"create_file","file":"FLAGS"}"#);
    let ks = db.catalog().state().files["ORDERS"].row.ks;
    db.session().write(ks, b"O1", b"19.99").unwrap();
    let reg = Registry::new(db.catalog().scope);
    let b: Vec<(String, String)> = bundle.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
    reg.deploy(&db, &b, "tester", "local", db.catalog().state().version).unwrap_or_else(|e| panic!("deploy: {:?}", e.to_string()));
    T { dir, db, reg }
}

fn dev() -> Principal {
    Principal::for_test("dev", Level::Developer, BTreeMap::new(), BTreeMap::new())
}

/// A developer whose grant names only these files with these rights (every other file gives no rights at all).
fn granted(files: &[(&str, Rights)]) -> Principal {
    Principal::for_test("dev", Level::Developer, files.iter().map(|(f, r)| (f.to_string(), *r)).collect(), BTreeMap::new())
}

fn run_at(t: &T, program: &str, p: &Principal, door: Door, denied: Vec<String>) -> Result<RunResult, RunFailure> {
    let loaded = t.reg.current(&t.db, t.db.catalog().state().version).unwrap();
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
        door,
        cancel: None,
        why: "call",
        user_locale: None,
        log: None,
    })
}

/// (code, message) of the run's refusal, or ("ok", "").
fn said(r: &Result<RunResult, RunFailure>) -> (String, String) {
    match r {
        Ok(_) => ("ok".into(), String::new()),
        Err(RunFailure::Vm(e)) => (e.code.clone(), e.message.clone()),
        Err(RunFailure::Start(m)) => ("start".into(), m.clone()),
    }
}

fn trust(t: &T, name: &str, definer: bool, os: bool) {
    let loaded = t.reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let digest = loaded.infos[name].digest.clone();
    let paths = if os { vec![("/usr/share".to_string(), false)] } else { Vec::new() };
    approve::approve(&t.db, &loaded, &approve::Request { name: name.into(), digest, definer, os, paths }, &t.dir, "tester", "local").unwrap();
}

const OS_PROGRAM: &str = "osread data from '/usr/share/zoneinfo/UTC' else data = ''\n";
const DOORS: [Door; 6] = [Door::Api, Door::Mcp, Door::App, Door::Job, Door::Local, Door::FormHandler];
const NEVER_WORDS: &str = "computed fields and triggers never reach the operating system";

#[test]
fn a_form_handler_never_reaches_the_os_whatever_the_grant_and_the_trust() {
    let t = mk(&[("osr", OS_PROGRAM)]);
    trust(&t, "osr", false, true);
    // a person who holds the os grant, running a program an administrator trusted for the os: every door but the form handler's gets as far as
    // the helper (none is configured in this test, so it cannot start: `sys.os.helper` is the proof the permit was given).  The door step is
    // an allow list: only Api, Mcp and Job go on; a form handler, an app and the local door never reach the operating system.
    let with_grant = dev().with_os_grant_for_test();
    for door in DOORS {
        let (code, message) = said(&run_at(&t, "osr", &with_grant, door, Vec::new()));
        if auth::authz::os_door_refused(door) {
            assert_eq!(code, "sys.os.refused", "{:?}", door);
            assert!(message.contains(NEVER_WORDS), "the VM's own words are kept: {}", message);
        } else {
            assert_eq!(code, "sys.os.helper", "{:?}: {}", door, message);
        }
    }
}

#[test]
fn the_agent_door_calling_an_os_trusted_program_is_told_it_has_no_grant() {
    // F1: the agent's principal lost the `os` grant when it was made; the door is not what stops it
    let t = mk(&[("osr", OS_PROGRAM)]);
    trust(&t, "osr", false, true);
    let agent = dev().with_os_grant_for_test().for_agent();
    let (code, message) = said(&run_at(&t, "osr", &agent, Door::Mcp, Vec::new()));
    assert_eq!(code, "sys.os.no_grant", "{}", message);
    assert!(message.contains("the user has no os grant in this database"), "{}", message);
}

#[test]
fn no_grant_not_approved_and_refused_are_told_apart_at_every_door() {
    let t = mk(&[("osr", OS_PROGRAM)]);
    let (plain, with_grant) = (dev(), dev().with_os_grant_for_test());
    for door in DOORS {
        let never = auth::authz::os_door_refused(door);
        // no grant (and no trust): the grant is asked before the approval
        let (code, message) = said(&run_at(&t, "osr", &plain, door, Vec::new()));
        assert_eq!(code, if never { "sys.os.refused" } else { "sys.os.no_grant" }, "{:?}: {}", door, message);
        // the grant, no trust
        let (code, message) = said(&run_at(&t, "osr", &with_grant, door, Vec::new()));
        assert_eq!(code, if never { "sys.os.refused" } else { "sys.os.not_approved" }, "{:?}: {}", door, message);
        if !never {
            assert!(message.contains("no administrator has trusted this program's source"), "{}", message);
        }
    }
}

const DEFSUB: &str = "subroutine defsub(n) runs as developer\n   x = read(orders, 'O1')\nend subroutine\n";
const ENTRY: &str = "call defsub('x')\n";

#[test]
fn a_definer_program_ignores_its_callers_grants_when_trusted_and_an_untrusted_one_uses_them() {
    // the caller's grant names FLAGS only: it gives no rights at all on ORDERS
    let caller = granted(&[("FLAGS", Rights::ALL)]);
    let t = mk(&[("entry", ENTRY), ("defsub", DEFSUB)]);
    // untrusted: the subroutine runs as the caller, whose grants refuse the read
    let (code, message) = said(&run_at(&t, "entry", &caller, Door::Api, Vec::new()));
    assert_eq!(code, "sys.permission.denied", "{}", message);
    assert!(message.contains("dev may not read it"), "the caller's own refusal: {}", message);
    // trusted: the definer's rights, whatever the caller holds
    trust(&t, "defsub", true, false);
    let (code, message) = said(&run_at(&t, "entry", &caller, Door::Api, Vec::new()));
    assert_eq!(code, "ok", "{}", message);
    // the same at the agent door: a definer subroutine is decided as at any door (the agent door never ASKS for one; that is `agent.definer`)
    let (code, message) = said(&run_at(&t, "entry", &caller, Door::Mcp, Vec::new()));
    assert_eq!(code, "ok", "{}", message);
}

#[test]
fn a_definer_subroutine_is_refused_a_file_with_encrypted_fields_whatever_the_role_it_runs_as() {
    let t = mk(&[("entry", ENTRY), ("defsub", DEFSUB)]);
    trust(&t, "defsub", true, false);
    let (code, message) = said(&run_at(&t, "entry", &dev(), Door::Api, vec!["ORDERS".to_string()]));
    assert_eq!(code, "sys.permission.denied", "{}", message);
    assert!(message.contains("has encrypted fields, which a program cannot read or change: use the API"), "{}", message);
}

#[test]
fn the_encrypted_file_test_comes_before_any_grant() {
    // a caller with NO right on ORDERS, and one with every right: both are told the file is encrypted, never that a grant is missing
    let t = mk(&[("rd", "x = read(orders, 'O1')\n")]);
    for p in [granted(&[("FLAGS", Rights::ALL)]), dev()] {
        let (code, message) = said(&run_at(&t, "rd", &p, Door::Api, vec!["ORDERS".to_string()]));
        assert_eq!(code, "sys.permission.denied");
        assert!(message.contains("ORDERS has encrypted fields, which a program cannot read or change: use the API"), "{}", message);
        assert!(!message.contains("may not read"), "{}", message);
    }
    // not encrypted: the grant decides, in its own words
    let (code, message) = said(&run_at(&t, "rd", &granted(&[("FLAGS", Rights::ALL)]), Door::Api, Vec::new()));
    assert_eq!(code, "sys.permission.denied");
    assert!(message.contains("dev may not read it"), "{}", message);
}

#[test]
fn the_words_of_a_grant_refusal_are_the_ones_a_program_has_always_seen() {
    let t = mk(&[("wr", "write 'x' to orders, 'O2'\n"), ("rd", "x = read(orders, 'O1')\n"), ("del", "delete orders, 'O1'\n")]);
    let read_only = granted(&[("ORDERS", Rights::of(&[Right::Read]))]);
    let (code, message) = said(&run_at(&t, "wr", &read_only, Door::Api, Vec::new()));
    assert_eq!(code, "sys.permission.denied");
    assert!(message.contains("dev may not write it"), "{}", message);
    let none = granted(&[("FLAGS", Rights::ALL)]);
    let (code, message) = said(&run_at(&t, "rd", &none, Door::Api, Vec::new()));
    assert_eq!(code, "sys.permission.denied");
    assert!(message.contains("dev may not read it"), "{}", message);
    let (code, message) = said(&run_at(&t, "del", &read_only, Door::Api, Vec::new()));
    assert_eq!(code, "sys.permission.denied");
    assert!(message.contains("dev may not delete it"), "{}", message);
}

#[test]
fn a_programs_write_creates_or_replaces_so_either_right_allows_it() {
    // `program.write`: Update OR Create (the program does not say which before it writes); neither is refused
    let t = mk(&[("wr", "write 'x' to orders, 'O2'\n"), ("wr1", "write 'y' to orders, 'O1'\n")]);
    for only in [Right::Create, Right::Update] {
        // (opening a file asks the read right first, as it always has: the write's own right is what is tested)
        let p = granted(&[("ORDERS", Rights::of(&[Right::Read, only]))]);
        let (code, message) = said(&run_at(&t, "wr", &p, Door::Api, Vec::new()));
        assert_eq!(code, "ok", "{:?}: {}", only, message);
        let (code, message) = said(&run_at(&t, "wr1", &p, Door::Api, Vec::new()));
        assert_eq!(code, "ok", "{:?}: {}", only, message);
    }
    // read and delete alone are not a write
    let p = granted(&[("ORDERS", Rights::of(&[Right::Read, Right::Delete]))]);
    assert_eq!(said(&run_at(&t, "wr", &p, Door::Api, Vec::new())).0, "sys.permission.denied");
}

#[test]
fn a_job_has_the_job_door_by_hand_and_by_schedule() {
    // the job door reaches the os test (a job is not a form handler): a person with no os grant is told so, by hand and by schedule
    let t = mk(&[("osr", OS_PROGRAM)]);
    for trigger in ["manual", "schedule"] {
        let job = Job { id: "j1".into(), program: "osr".into(), args: vec![], owner: "dev".into(), schedule: Schedule::Manual, time_ms: None, output_bytes: None, created: 0, next: None, last_run: None, made_by: None, suspended: false };
        let p = dev();
        let env = Env::default();
        let run = jobs::execute(&job, jobs::Exec { db: &t.db, registry: &t.reg, catalog_version: t.db.catalog().state().version, principal: &p, env: &env, denied_files: vec![], utc_offset: 0, client: "test", cancel: None, trigger, user_locale: None, log: None }, None).unwrap();
        assert_eq!(run.status, "error", "{}: {:?}", trigger, run.error);
        assert!(run.error.as_deref().unwrap_or("").contains("sys.os.no_grant"), "{}: {:?}", trigger, run.error);
        // as its owner, with no token and not in admin mode: the actor is the person's own name
        assert_eq!(run.actor, "dev");
    }
}

#[test]
fn a_run_by_the_command_line_door_is_decided_like_any_other() {
    // `wmv basic run --user`: the local door reads a file by the person's grants, and the os step never reaches the operating system (no product path runs a program there today)
    let t = mk(&[("rd", "x = read(orders, 'O1')\n"), ("osr", OS_PROGRAM)]);
    assert_eq!(said(&run_at(&t, "rd", &granted(&[("ORDERS", Rights::of(&[Right::Read]))]), Door::Local, Vec::new())).0, "ok");
    assert_eq!(said(&run_at(&t, "rd", &granted(&[("FLAGS", Rights::ALL)]), Door::Local, Vec::new())).0, "sys.permission.denied");
    assert_eq!(said(&run_at(&t, "osr", &dev(), Door::Local, Vec::new())).0, "sys.os.refused");
}
