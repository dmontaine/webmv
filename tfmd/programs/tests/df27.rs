// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-27 T10 (FD27-14): a deployed program that no longer compiles under this version.  The stored version loads without it, the
//! other programs run, running it answers that it did not compile (with the code, not "there is no deployed program"), `wmv trust
//! --list` says `needs editing` for B0147 and `needs conversion` for B0148, and a kept version holding one cannot be promoted.

use auth::{Level, Principal};
use crypto::SecretKey;
use programs::approve;
use programs::deploy::{PromoteError, Registry};
use programs::runner::{self, Env, RunFailure, RunRequest};
use std::collections::BTreeMap;
use std::path::Path;
use store::ks::PROGRAMS;
use store::Batch;

const GOOD: &str = "subroutine payroll(n) runs as developer\n   total = n\nend subroutine\n";
const GOOD2: &str = "subroutine other(n) runs as developer\n   total = n + 1\nend subroutine\n";
// a stray CLOSESEQ with one item too many: compiled to nothing before DF-27, B0147 now
const STRAY: &str = "subroutine payroll(n) runs as developer\n   f = 'a'\n   g = 'b'\n   closeseq f, g\nend subroutine\n";
// ON for TO in an OS write: B0148, which `wmv basic convert` rewrites
const ON_WRITE: &str = "subroutine payroll(n) runs as developer\n   x = 1\n   oswrite x on 'out.txt'\nend subroutine\n";

struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup(tag: &str) -> (Tmp, db::Database) {
    let dir = std::path::PathBuf::from(format!("/home/don/vs/df27-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    (Tmp(dir), d)
}

fn trust(d: &db::Database, reg: &Registry, name: &str) {
    let loaded = reg.current(d, d.catalog().state().version).unwrap();
    let digest = loaded.infos[name].digest.clone();
    let req = approve::Request { name: name.to_string(), digest, definer: true, os: false, paths: Vec::new() };
    approve::approve(d, &loaded, &req, Path::new("/home/don/vs"), "tester", "local").unwrap();
}

fn run(d: &db::Database, loaded: std::sync::Arc<programs::deploy::Loaded>, name: &str) -> Result<runner::RunResult, RunFailure> {
    let who = Principal { user: "dev".into(), level: Level::Developer, files: BTreeMap::new(), decrypt: BTreeMap::new(), token: None, ai: false, os: false, elevated: false, raw_read: false };
    let env = Env::default();
    runner::run(RunRequest {
        db: d,
        loaded,
        program: name.to_string(),
        args: vec![Some(runner::ArgVal::Text("1".into()))],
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

fn spoil(d: &db::Database, version: u64, src: &str) {
    let mut b = Batch::new();
    b.put(PROGRAMS, format!("v/{:08}/src/payroll", version).as_bytes(), src.as_bytes());
    d.commit(b, &[]).unwrap();
}

#[test]
fn t10_a_deployed_program_that_no_longer_compiles_is_named_not_missing() {
    let (tmp, d) = setup("a");
    let reg = Registry::new(d.catalog().scope);
    let cv = d.catalog().state().version;
    let v = reg.deploy(&d, &[("payroll".to_string(), GOOD.to_string()), ("other".to_string(), GOOD2.to_string())], "tester", "local", cv).unwrap().loaded.version;
    trust(&d, &reg, "payroll");
    spoil(&d, v, STRAY);
    let fresh = Registry::new(d.catalog().scope);
    let loaded = fresh.current(&d, cv).unwrap();
    assert!(!loaded.infos.contains_key("payroll") && loaded.infos.contains_key("other"), "{:?}", loaded.problems);
    assert_eq!(approve::compile_problem(&loaded, "payroll").as_deref(), Some("B0147"), "{:?}", loaded.problems);
    // the other program runs
    assert!(run(&d, loaded.clone(), "other").is_ok());
    // the one that does not compile says so, with the code, and not that it is missing
    let msg = match run(&d, loaded.clone(), "payroll") {
        Err(RunFailure::Start(m)) => m,
        Err(RunFailure::Vm(e)) => panic!("vm error {}", e.code),
        Ok(_) => panic!("it ran"),
    };
    assert!(msg.contains("did not compile under this version") && msg.contains("B0147"), "{}", msg);
    assert!(!msg.contains("there is no deployed program"), "{}", msg);
    assert!(!msg.contains("closeseq") && !msg.contains("CLOSESEQ"), "never source text: {}", msg);
    // a name that is not deployed at all still says so
    match run(&d, loaded.clone(), "nothing") {
        Err(RunFailure::Start(m)) => assert!(m.contains("there is no deployed program nothing"), "{}", m),
        _ => panic!("expected a start failure"),
    }
    // the trust listing: B0147 needs editing (convert cannot fix it)
    let trusts = approve::list(d.store().as_ref()).unwrap();
    let text = approve::listing(&loaded, &trusts, false);
    assert!(text.contains("needs editing: wmv basic check payroll"), "{}", text);
    assert!(!text.contains("needs conversion"), "{}", text);
    drop(d);
    drop(tmp);
}

#[test]
fn t10_b0148_needs_conversion_and_a_kept_version_with_a_refused_form_cannot_be_promoted() {
    let (tmp, d) = setup("b");
    let reg = Registry::new(d.catalog().scope);
    let cv = d.catalog().state().version;
    let v1 = reg.deploy(&d, &[("payroll".to_string(), GOOD.to_string()), ("other".to_string(), GOOD2.to_string())], "tester", "local", cv).unwrap().loaded.version;
    trust(&d, &reg, "payroll");
    spoil(&d, v1, ON_WRITE);
    let fresh = Registry::new(d.catalog().scope);
    let loaded = fresh.current(&d, cv).unwrap();
    assert_eq!(approve::compile_problem(&loaded, "payroll").as_deref(), Some("B0148"), "{:?}", loaded.problems);
    let trusts = approve::list(d.store().as_ref()).unwrap();
    let text = approve::listing(&loaded, &trusts, false);
    assert!(text.contains("needs conversion: wmv basic convert payroll"), "{}", text);
    // a good version is deployed (live now); the first, kept with its refused form, can no longer be promoted: no way back to it
    // until its source is fixed and deployed again
    let v2 = fresh.deploy(&d, &[("payroll".to_string(), GOOD.to_string())], "tester", "local", cv).unwrap().loaded.version;
    assert_ne!(v1, v2);
    let again = Registry::new(d.catalog().scope);
    match again.promote(&d, v1, "tester", "local", cv, &|_| Ok(())) {
        Err(PromoteError::Refused(m)) => assert!(m.contains("do not compile") && m.contains("B0148"), "{}", m),
        Err(e) => panic!("{}", e),
        Ok(_) => panic!("promoted a version with a refused form"),
    }
    drop(d);
    drop(tmp);
}
