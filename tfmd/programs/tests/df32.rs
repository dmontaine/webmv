// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-32 (E2): a deployed program that holds `execute query` (B0159) is "needs conversion" in `wmv trust --list` - `wmv basic convert`
//! rewrites it; one that holds `execute command` (B0160) is "needs editing" - convert only lists it.

use crypto::SecretKey;
use programs::approve;
use programs::deploy::Registry;
use std::path::Path;
use store::ks::PROGRAMS;
use store::Batch;

const GOOD: &str = "subroutine payroll(n) runs as developer\n   total = n\nend subroutine\n";
const QUERY: &str = "subroutine payroll(n) runs as developer\n   execute query 'list orders'\nend subroutine\n";
const COMMAND: &str = "subroutine payroll(n) runs as developer\n   a = 1\n   execute command run_report with a\nend subroutine\n";

struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn listing_of(tag: &str, src: &str) -> (Option<String>, String) {
    let dir = std::path::PathBuf::from(format!("/home/don/vs/df32-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _tmp = Tmp(dir.clone());
    let d = db::Database::create(&dir.join("main"), &SecretKey::generate()).unwrap();
    let reg = Registry::new(d.catalog().scope);
    let cv = d.catalog().state().version;
    let v = reg.deploy(&d, &[("payroll".to_string(), GOOD.to_string())], "tester", "local", cv).unwrap().loaded.version;
    let loaded = reg.current(&d, cv).unwrap();
    let digest = loaded.infos["payroll"].digest.clone();
    let req = approve::Request { name: "payroll".to_string(), digest, definer: true, os: false, paths: Vec::new() };
    approve::approve(&d, &loaded, &req, Path::new("/home/don/vs"), "tester", "local").unwrap();
    let mut b = Batch::new();
    b.put(PROGRAMS, format!("v/{:08}/src/payroll", v).as_bytes(), src.as_bytes());
    d.commit(b, &[]).unwrap();
    let fresh = Registry::new(d.catalog().scope);
    let loaded = fresh.current(&d, cv).unwrap();
    let trusts = approve::list(d.store().as_ref()).unwrap();
    (approve::compile_problem(&loaded, "payroll"), approve::listing(&loaded, &trusts, false))
}

#[test]
fn e2_execute_query_needs_conversion() {
    let (code, text) = listing_of("q", QUERY);
    assert_eq!(code.as_deref(), Some("B0159"));
    assert!(text.contains("needs conversion: wmv basic convert payroll"), "{}", text);
}

#[test]
fn e2_execute_command_needs_editing() {
    let (code, text) = listing_of("c", COMMAND);
    assert_eq!(code.as_deref(), Some("B0160"));
    assert!(text.contains("needs editing: wmv basic check payroll"), "{}", text);
    assert!(!text.contains("needs conversion"), "{}", text);
}
