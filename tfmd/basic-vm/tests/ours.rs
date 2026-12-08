// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! The project's own BASIC (`ours/`): how much of it compiles, and a few programs run for real.
mod common;
use basic_check::Project;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::*;
use common::cfg;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// The owner's programs; `WMV_OURS_DIR` points the same tests at a converted COPY of `ours/` (the acceptance run of batch 2a).
fn ours() -> PathBuf {
    match std::env::var("WMV_OURS_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ours"),
    }
}

/// An import: the fixer's parentheses and COMMON lifetimes, then `wmv basic convert` (batch 2a).  Over a copy of `ours/`
/// that was already converted (`WMV_OURS_DIR`) the converter changes nothing.
fn import(p: &PathBuf, src: &str) -> String {
    let o = opts(p);
    let fixed = basic_check::fix_source(&p.to_string_lossy(), src, &o.check).text;
    basic_check::convert::convert_source(&p.to_string_lossy(), &fixed, &o.check, None).text
}

fn opts(file: &PathBuf) -> CompileOptions {
    let mut o = CompileOptions::default();
    o.check.project = Project::new(Some(ours().join("syscom")));
    o.check.path = Some(file.clone());
    o
}

#[test]
fn how_much_of_ours_compiles() {
    let dir = ours().join("basic");
    if !dir.is_dir() {
        return;
    }
    let (mut ok, mut failed) = (0, 0);
    let mut codes: BTreeMap<String, usize> = BTreeMap::new();
    let mut compiled_names = Vec::new();
    for f in basic_check::collect_files(&dir, false) {
        let Some(src) = basic_check::read_source(&f) else { continue };
        // an import runs the fixer first (COMMON gets its lifetime, mixed AND / OR its parentheses)
        let src = import(&f, &src);
        match compile(&f.to_string_lossy(), &src, &opts(&f)) {
            Ok(_) => {
                ok += 1;
                compiled_names.push(f.file_name().unwrap().to_string_lossy().to_string());
            }
            Err(ds) => {
                failed += 1;
                let first: std::collections::BTreeSet<&str> = ds.iter().map(|d| d.code).collect();
                for c in first {
                    *codes.entry(c.to_string()).or_default() += 1;
                }
            }
        }
    }
    println!("ours/basic: {} compile, {} refused; refusals by code (files): {:?}", ok, failed, codes);
    println!("compiled: {}", compiled_names.join(" "));
    assert!(ok + failed > 250);
    // the rest are the system tools: $INTERNAL, KERNEL(), SYSTEM(n), PTERM() and restricted @-variables (B0108, B0106, B0118)
    assert!(ok >= 10, "the self-contained programs compile");
    assert!(codes.get("B0108").copied().unwrap_or(0) > 200);
}

/// Run a function of `ours/` as the program's own subroutine: `body` is the main program.
fn run_ours(files: &[&str], body: &str) -> (Result<Outcome, RunError>, String) {
    let dir = ours().join("basic");
    let mut dep = Deployment::new();
    for f in files {
        let p = dir.join(f);
        let src = std::fs::read_to_string(&p).unwrap();
        let src = import(&p, &src);
        // `!name` is the system catalogue's spelling: the deployment names it without the bang
        let name = f.trim_start_matches('!');
        dep.add(name, &p.to_string_lossy(), &src, &opts(&p)).unwrap_or_else(|e| panic!("{}: {:?}", f, e.iter().map(|d| d.text()).collect::<Vec<_>>()));
    }
    let prog = Arc::new(compile("main.bas", body, &CompileOptions::default()).unwrap_or_else(|e| panic!("{:?}", e.iter().map(|d| d.text()).collect::<Vec<_>>())).program);
    let mut vm = Vm::new(cfg(), Arc::new(dep), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    let r = vm.run();
    (r, buf.text())
}

fn ok_out(files: &[&str], body: &str) -> String {
    let (r, out) = run_ours(files, body);
    assert!(r.is_ok(), "{:?}\noutput: {:?}", r, out);
    out
}

#[test]
fn ours_compares_function() {
    let out = ok_out(&["compares"], "deffun compares(a, b, j) var_args\nprint compares('a':fm:'b':fm:'c', 'a':fm:'c')\nprint compares('B', 'a', 'LI')\nprint compares('a':vm:'z', 'b':vm:'z')\n");
    // the program compares 'c' with the null string (1); its own comment says a missing element gives a null string
    assert_eq!(out, "0\u{1d}-1\u{1d}1\n1\n-1\u{1e}0\n");
}

#[test]
fn ours_sortcompare_function_all_modes() {
    let body = "deffun sc(a, b, m, n) calling '!sortcompare' var_args\nprint sc('a', 'b', 0):' ':sc('b', 'a', 0):' ':sc('a', 'a', 0)\nprint sc('10', '9', 0):' ':sc('10', '9', 1)\nprint sc('abc', 'ABC', 0, 1):' ':sc('a', 'b', 16)\nprint sc('1.5', '10', 3):' ':sc('a2', 'a10', 2)\n";
    assert_eq!(ok_out(&["sortcompare"], body), "-1 1 0\n-1 1\n0 1\n-1 -1\n");
}

#[test]
fn ours_groupstore_subroutine() {
    let body = "s = 'a,b,c,d'\ncall !groupstore('X', s, 2, 1, ',')\nprint s\ncall !groupstore('Y,Z', s, 4, 0, ',')\nprint s\n";
    assert_eq!(ok_out(&["groupstore"], body), "a,X,c,d\na,X,c,Y,Z,d\n");
}

#[test]
fn ours_getlistv_function_reads_a_saved_list_through_the_database() {
    // a function whose outputs are no longer handed back (arguments go by value), a file opened by name, a dynamic array selected into a list variable
    let mut cat = SimpleCatalog::default();
    cat.add("$savedlists", vec![]);
    let db = basic_vm::harness::MemDb::new(cat);
    {
        let mut s = db.session();
        let ks = db.catalog.file("$savedlists").unwrap().keyspace;
        s.write(ks, b"mylist", "a\u{1d}b\u{1d}c".as_bytes()).unwrap();
    }
    let body = "deffun gl(name, lv, cnt) calling '!getlistv'\nlv = ''\nn = 0\nlv2 = ''\nn2 = 0\nok = gl('mylist', lv, n)\nprint ok:' ':n\nloop\n   readnext x from lv else exit\n   print x\nrepeat\nok2 = gl('nolist', lv2, n2)\nprint ok2\n";
    let dir = ours().join("basic");
    let p = dir.join("getlistv");
    let src = import(&p, &std::fs::read_to_string(&p).unwrap());
    let mut dep = Deployment::new();
    dep.add("getlistv", "getlistv", &src, &opts(&p)).unwrap();
    let prog = Arc::new(compile("main.bas", body, &CompileOptions::default()).unwrap().program);
    let mut vm = Vm::new(cfg(), Arc::new(dep), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(db.context());
    let r = vm.run();
    assert!(r.is_ok(), "{:?} {:?}", r, buf.text());
    // (the program also set @SELECTED, a writable system variable that is gone: the converter keeps the count in a variable of its own)
    // DF-45 (U7): a function takes its arguments by value and cannot take `byref`, so the outputs `lv` and `n` stay as the caller had
    // them; the function's own answer still arrives.  (Before, the imported function handed the list and the count back by reference:
    // "1 3\na\nb\nc\n0\n".  A program that needs outputs from such a file makes it a subroutine with `byref` parameters.)
    assert_eq!(buf.text(), "1 0\n0\n");
}

#[test]
fn ours_mergelistfn_with_its_include_supplied() {
    // the program includes an upstream key file that `ours/` does not carry: the test supplies the one constant it needs
    let tmp = std::env::temp_dir().join(format!("tfmd-ours-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("int$keys.h"), "equate V$SELLIST to 11\n").unwrap();
    let dir = ours().join("basic");
    let mut dep = Deployment::new();
    for (n, f) in [("sortcompare", "sortcompare"), ("mergelistfn", "mergelistfn")] {
        let p = dir.join(f);
        let src = import(&p, &std::fs::read_to_string(&p).unwrap());
        let mut o = opts(&p);
        o.check.project = Project::new(Some(tmp.clone()));
        dep.add(n, &p.to_string_lossy(), &src, &o).unwrap_or_else(|e| panic!("{:?}", e.iter().map(|d| d.text()).collect::<Vec<_>>()));
    }
    let body = "deffun ml(a, b, m) calling '!mergelistfn'\nx = 'a':fm:'b':fm:'c'\ny = 'b':fm:'d'\nprint replace(ml(x, y, 8), fm, ',')\nprint replace(ml(x, y, 16), fm, ',')\nprint replace(ml(x, y, 24), fm, ',')\nprint replace(ml('c':fm:'a', 'b', 48), fm, ',')\nselectv 'p':fm:'q' to lv\nprint replace(ml(lv, 'q', 8), fm, ',')\n";
    let prog = Arc::new(compile("main.bas", body, &CompileOptions::default()).unwrap().program);
    let mut vm = Vm::new(cfg(), Arc::new(dep), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    let r = vm.run();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(r.is_ok(), "{:?} {:?}", r, buf.text());
    assert_eq!(buf.text(), "b\na,b,c,d\na,c\na,b,c\nq\n");
}
