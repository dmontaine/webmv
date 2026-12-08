// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Deploy and pull as a library (E5c): the round trip, a failed deploy changing nothing, and a run
//! that keeps the deployment it began with when a deploy happens in the middle of it.

use basic_vm::{Config, ExecRequest, ExecResult, Executor, Outcome, SharedBuffer, Vm};
use crypto::SecretKey;
use programs::deploy::{read_sources, stored_version, DeployError, Registry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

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
    let dir = PathBuf::from(format!("/tmp/tfmd-prog-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    Tmp { dir, db: Arc::new(db) }
}

fn deploy(reg: &Registry, db: &db::Database, bundle: &[(&str, &str)]) -> Result<u64, DeployError> {
    let b: Vec<(String, String)> = bundle.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
    reg.deploy(db, &b, "tester", "local", db.catalog().state().version).map(|d| d.loaded.version)
}

const GREET1: &str = "subroutine greet(who)\n   print 'one ':who\n   return\nend\n";
const GREET2: &str = "subroutine greet(who)\n   print 'two ':who\n   return\nend\n";

#[test]
fn a_use_module_of_the_bundle_is_found_by_the_check_and_by_the_deployment_as_basic_run_finds_it() {
    let t = mkdb();
    let reg = Registry::new(t.db.catalog().scope);
    let module = "function with_vat(net)\n   return net * 1.2\nend function\n";
    let main = "use pricing\nprint with_vat(100)\nend\n";
    // the check (a bundle compiled in memory, nothing stored): no "unknown function" for a function the module brings in -
    // neither the checker's warning B0117 nor the compiler's error B0158
    let bundle = [("pricing".to_string(), module.to_string()), ("main".to_string(), main.to_string())];
    let p = Registry::prepare(&bundle).unwrap();
    assert!(p.diags.iter().all(|d| d.code != "B0117" && d.code != "B0158"), "{:?}", p.diags.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    assert!(p.diags.is_empty(), "{:?}", p.diags.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    // and the deployed program runs: the module's function is part of it
    assert_eq!(deploy(&reg, &t.db, &[("pricing", module), ("main", main)]).unwrap(), 1);
    let l = reg.current(&t.db, t.db.catalog().state().version).unwrap();
    let prog = l.deployment.get("main").expect("main is deployed").clone();
    let mut vm = Vm::new(Config::default(), l.deployment.clone(), prog, Vec::new());
    let out = SharedBuffer::new();
    vm.set_output(Box::new(out.clone()));
    assert!(matches!(vm.run(), Ok(Outcome::Finished)));
    assert_eq!(out.text().trim(), "120");
}

#[test]
fn a_file_holding_one_closed_function_named_unlike_the_file_is_a_module_and_is_deployed() {
    let t = mkdb();
    let reg = Registry::new(t.db.catalog().scope);
    let module = "function with_vat(net)\n   return net * 1.2\nend function\n";
    let bundle = [("pricing".to_string(), module.to_string())];
    let p = Registry::prepare(&bundle).unwrap();
    assert!(p.diags.iter().all(|d| d.code != "D0002"), "{:?}", p.diags.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    assert_eq!(deploy(&reg, &t.db, &[("pricing", module)]).unwrap(), 1);
}

#[test]
fn a_header_form_file_named_unlike_its_header_still_gets_d0002() {
    let bundle = [("pricing".to_string(), "function with_vat(net)\n   return net * 1.2\nend\n".to_string())];
    let text: Vec<String> = match Registry::prepare(&bundle) {
        Err(e) => vec![format!("{:?}", e)],
        Ok(p) => p.diags.iter().map(|d| format!("{} {}", d.code, d.message)).collect(),
    };
    assert!(text.iter().any(|t| t.contains("D0002") && t.contains("WITH_VAT")), "{:?}", text);
}

#[test]
fn a_test_program_in_a_project_is_refused_naming_the_current_command_to_run_it() {
    let bundle = [("order_total".to_string(), "test 'a test'\nassert 1 = 1\n".to_string())];
    let p = Registry::prepare(&bundle).unwrap();
    let text: Vec<String> = p.diags.iter().map(|d| format!("{} {}", d.code, d.message)).collect();
    let d = text.iter().find(|t| t.starts_with("D0001")).unwrap_or_else(|| panic!("no D0001 in {:?}", text));
    assert!(d.contains("`wmv basic test`") && !d.contains("`wmv test`"), "{}", d);
}

#[test]
fn deploy_and_pull_round_trip() {
    let t = mkdb();
    let reg = Registry::new(t.db.catalog().scope);
    let main = "call greet('x')\n";
    assert_eq!(deploy(&reg, &t.db, &[("greet", GREET1), ("main", main)]).unwrap(), 1);
    let (v, s) = read_sources(t.db.store().as_ref()).unwrap();
    assert_eq!(v, 1);
    assert_eq!(s.get("greet").map(String::as_str), Some(GREET1));
    assert_eq!(s.get("main").map(String::as_str), Some(main));
    // the same bundle again is a new version; a program left out of it is gone
    assert_eq!(deploy(&reg, &t.db, &[("greet", GREET2)]).unwrap(), 2);
    let (v, s) = read_sources(t.db.store().as_ref()).unwrap();
    assert_eq!((v, s.len(), s.get("greet").map(String::as_str)), (2, 1, Some(GREET2)));
    // a second registry (another process, or after a restart) loads exactly the stored deployment
    let reg2 = Registry::new(t.db.catalog().scope);
    let l = reg2.current(&t.db, t.db.catalog().state().version).unwrap();
    assert_eq!(l.version, 2);
    assert_eq!(l.infos.keys().cloned().collect::<Vec<_>>(), vec!["greet".to_string()]);
    assert_eq!(l.infos["greet"].digest.len(), 64);
    // the project directory is the other way round: files in, the same files out
    let proj = t.dir.join("proj");
    std::fs::create_dir_all(proj.join("programs")).unwrap();
    std::fs::write(proj.join("programs").join("greet.bas"), GREET1).unwrap();
    std::fs::write(proj.join("programs").join("main.bas"), main).unwrap();
    std::fs::write(proj.join("notes.txt"), "not a program").unwrap();
    let (bundle, skipped) = programs::deploy::bundle_from_dir(&proj).unwrap();
    assert_eq!(skipped, vec!["notes.txt".to_string()]);
    assert_eq!(bundle.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["greet", "main"]);
    assert!(reg.deploy(&t.db, &bundle, "tester", "local", 0).is_ok());
    let (v, s) = read_sources(t.db.store().as_ref()).unwrap();
    assert_eq!((v, s["greet"].as_str(), s["main"].as_str()), (3, GREET1, main));
}

#[test]
fn a_deploy_with_a_compile_error_changes_nothing_and_shows_every_diagnostic() {
    let t = mkdb();
    let reg = Registry::new(t.db.catalog().scope);
    assert_eq!(deploy(&reg, &t.db, &[("greet", GREET1)]).unwrap(), 1);
    let audit_before = t.db.journals().audit.head();
    // two broken programs and one good one, one of them with a read-but-never-assigned variable
    let e = deploy(&reg, &t.db, &[("good", GREET2), ("bad1", "print nothing.assigned\n"), ("bad2", "if then then\n")]).unwrap_err();
    let DeployError::Compile(ds) = e else { panic!("expected diagnostics, got {}", e) };
    let files: std::collections::BTreeSet<&str> = ds.iter().map(|d| d.file.as_str()).collect();
    assert!(files.contains("bad1.bas") && files.contains("bad2.bas"), "every broken program is reported: {:?}", files);
    assert!(ds.iter().all(|d| !d.code.is_empty() && d.line >= 1));
    assert_eq!(stored_version(t.db.store().as_ref()).unwrap(), 1);
    let (v, s) = read_sources(t.db.store().as_ref()).unwrap();
    assert_eq!((v, s.keys().cloned().collect::<Vec<_>>(), s["greet"].as_str()), (1, vec!["greet".to_string()], GREET1));
    assert_eq!(t.db.journals().audit.head(), audit_before, "a refused deployment leaves no trace in the audit journal either");
    assert_eq!(reg.current(&t.db, t.db.catalog().state().version).unwrap().version, 1);
    // other refusals: a header that does not match its file, a TEST program, a duplicate name
    for (bundle, why) in [
        (vec![("other", GREET1)], "they must match"),
        (vec![("t", "test 'x'\nend\n")], "TEST program"),
        (vec![("a", GREET1), ("A", GREET1)], "twice"),
    ] {
        let e = deploy(&reg, &t.db, &bundle).unwrap_err().to_string();
        assert!(e.contains(why), "{} -> {}", why, e);
    }
    assert_eq!(stored_version(t.db.store().as_ref()).unwrap(), 1);
}

/// EXECUTE, in this test, deploys: the program is then half way through its run.
struct Deployer {
    reg: Arc<Registry>,
    db: Arc<db::Database>,
}

impl Executor for Deployer {
    fn execute(&mut self, _req: &ExecRequest) -> Result<ExecResult, String> {
        let r = self.reg.deploy(&self.db, &[("greet".to_string(), GREET2.to_string()), ("main".to_string(), MAIN.to_string())], "tester", "local", 0);
        r.map(|_| ExecResult::default()).map_err(|e| e.to_string())
    }
}

const MAIN: &str = "call greet('a')\nexecute 'REDEPLOY'\ncall greet('b')\n";

#[test]
fn a_run_sees_one_deployment_even_if_a_deploy_happens_in_the_middle() {
    let t = mkdb();
    let reg = Arc::new(Registry::new(t.db.catalog().scope));
    assert_eq!(deploy(&reg, &t.db, &[("greet", GREET1), ("main", MAIN)]).unwrap(), 1);
    let loaded = reg.current(&t.db, 0).unwrap();
    let prog = loaded.deployment.get("main").unwrap();
    let mut vm = Vm::new(Config::default(), loaded.deployment.clone(), prog, Vec::new());
    let out = SharedBuffer::new();
    vm.set_output(Box::new(out.clone()));
    vm.set_executor(Box::new(Deployer { reg: reg.clone(), db: t.db.clone() }));
    assert_eq!(vm.run().unwrap(), Outcome::Finished);
    assert_eq!(out.text(), "one a\none b\n", "both CALLs resolve against the deployment the run began with");
    assert_eq!(stored_version(t.db.store().as_ref()).unwrap(), 2, "the deploy in the middle did happen");
    // a run that starts now sees the new one
    let l2 = reg.current(&t.db, 0).unwrap();
    assert_eq!(l2.version, 2);
    let mut vm2 = Vm::new(Config::default(), l2.deployment.clone(), l2.deployment.get("greet").unwrap(), vec!["z".into()]);
    let out2 = SharedBuffer::new();
    vm2.set_output(Box::new(out2.clone()));
    assert_eq!(vm2.run().unwrap(), Outcome::Finished);
    assert_eq!(out2.text(), "two z\n");
}
