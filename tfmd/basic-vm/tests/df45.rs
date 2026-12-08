// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-45: a `use`d whole-file subroutine or function follows the same passing rule as every routine - by value, `byref` per parameter,
//! closed to its caller both ways - exactly as the same file called as a program of the project.  Worked examples 1-5 of
//! `cleanroom/shared/df45-names.md`, each by both paths.
mod common;
use basic_check::Project;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::*;
use common::*;
use std::sync::Arc;

/// Run `main` (compiled beside `files`, which are written to a fresh directory).  `deploy`: every file is also deployed, so a
/// `call name(...)` in `main` finds the file as a program of the project; otherwise `main` can only `use` them.
fn run_in(name: &str, files: &[(&str, &str)], main: &str, deploy: bool) -> (Result<Outcome, RunError>, String) {
    let dir = std::env::temp_dir().join(format!("tfmd-df45-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, s) in files {
        std::fs::write(dir.join(format!("{}.bas", n)), s).unwrap();
    }
    let mut o = CompileOptions::default();
    o.check.project = Project::new(Some(dir.clone()));
    let dep = if deploy {
        let (dep, errs) = Deployment::from_dir(&dir, &o);
        assert!(errs.is_empty(), "{:?}", errs.iter().map(|d| d.text()).collect::<Vec<_>>());
        dep
    } else {
        Deployment::new()
    };
    let mpath = dir.join("main_prog.bas");
    std::fs::write(&mpath, main).unwrap();
    let mut mo = o.clone();
    mo.check.path = Some(mpath.clone());
    let prog = match compile(&mpath.to_string_lossy(), main, &mo) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => {
            let _ = std::fs::remove_dir_all(&dir);
            return (Ok(Outcome::Finished), format!("COMPILE ERRORS: {}", ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>().join(" | ")));
        }
    };
    let mut vm = Vm::new(cfg(), Arc::new(dep), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    let r = vm.run();
    let _ = std::fs::remove_dir_all(&dir);
    (r, buf.text())
}

fn used(name: &str, files: &[(&str, &str)], main: &str) -> String {
    let (r, out) = run_in(name, files, main, false);
    assert!(r.is_ok(), "{:?}\noutput: {:?}", r, out);
    out
}

fn as_program(name: &str, files: &[(&str, &str)], main: &str) -> String {
    let (r, out) = run_in(name, files, main, true);
    assert!(r.is_ok(), "{:?}\noutput: {:?}", r, out);
    out
}

const BUMP: &str = "subroutine bump(n)\n   n = n + 1\n   return\nend\n";
const BUMP_REF: &str = "subroutine bump(byref n)\n   n = n + 1\n   return\nend\n";
const SETTER: &str = "subroutine setter(n)\n   y = 9\n   return\nend\n";
const ACC: &str = "subroutine acc(n)\n   total = n\n   call addone()\n   print total\n   return\nend\n\nsubroutine addone()\n   shared total\n   total = total + 1\nend subroutine\n";

#[test]
fn example_1_a_used_whole_file_subroutine_passes_by_value() {
    assert_eq!(used("e1u", &[("bump", BUMP)], "use bump\nx = 5\ncall bump(x)\nprint x\n"), "5\n");
    assert_eq!(as_program("e1p", &[("bump", BUMP)], "x = 5\ncall bump(x)\nprint x\n"), "5\n");
}

#[test]
fn example_2_byref_makes_it_the_callers_variable_by_both_paths() {
    assert_eq!(used("e2u", &[("bump", BUMP_REF)], "use bump\nx = 5\ncall bump(x)\nprint x\n"), "6\n");
    assert_eq!(as_program("e2p", &[("bump", BUMP_REF)], "x = 5\ncall bump(x)\nprint x\n"), "6\n");
}

#[test]
fn example_3_a_name_it_assigns_is_its_own() {
    assert_eq!(used("e3u", &[("setter", SETTER)], "use setter\ny = 1\ncall setter(0)\nprint y\n"), "1\n");
    assert_eq!(as_program("e3p", &[("setter", SETTER)], "y = 1\ncall setter(0)\nprint y\n"), "1\n");
}

#[test]
fn example_4_a_whole_file_function_is_by_value_too() {
    let twice = "function twice(n)\n   n = n * 2\n   return n\nend\n";
    assert_eq!(used("e4u", &[("twice", twice)], "use twice\na = 3\nprint twice(a)\nprint a\n"), "6\n3\n");
}

#[test]
fn example_5_the_modules_shared_names_are_one_module_variable_not_the_callers() {
    assert_eq!(used("e5u", &[("acc", ACC)], "total = 100\nuse acc\ncall acc(5)\nprint total\n"), "6\n100\n");
    assert_eq!(as_program("e5p", &[("acc", ACC)], "total = 100\ncall acc(5)\nprint total\n"), "6\n100\n");
}

#[test]
fn a_name_it_only_reads_is_not_the_callers() {
    // U2b: the check says B0111 for the file alone; a run never prints the caller's value
    let peek = "subroutine peek(n)\n   print secret\n   return\nend\n";
    let (r, out) = run_in("peek", &[("peek", peek)], "use peek\nsecret = 'caller'\ncall peek(0)\n", false);
    assert!(!out.contains("caller"), "{:?} {:?}", r, out);
}

#[test]
fn a_parameter_handed_on_to_a_byref_parameter_is_not_the_callers_now() {
    // U6: before DF-45 `use pass` changed the caller's `a` (1 -> 2); now it stays 1, and the file with `byref n` changes it
    let pass = "subroutine pass(n)\n   call inner(n)\n   return\nend\n\nsubroutine inner(byref q)\n   q = q + 1\nend subroutine\n";
    assert_eq!(used("passu", &[("pass", pass)], "use pass\na = 1\ncall pass(a)\nprint a\n"), "1\n");
    let pass_ref = pass.replace("subroutine pass(n)", "subroutine pass(byref n)");
    assert_eq!(used("passr", &[("pass", &pass_ref)], "use pass\na = 1\ncall pass(a)\nprint a\n"), "2\n");
}

#[test]
fn object_code_that_carries_no_mark_is_read_as_by_value() {
    // U4: a program compiled before DF-45 carries `None` for a parameter; the VM reads it as by value
    let src = "x = 5\ncall bump(x)\nprint x\nend\nsubroutine bump(n)\n   n = n + 1\nend subroutine\n";
    let mut c = compile("main.bas", src, &CompileOptions::default()).unwrap().program;
    assert!(c.routines.iter().all(|r| r.by.iter().all(|b| b.is_some())), "every parameter is marked at compile time");
    for r in c.routines.iter_mut() {
        for b in r.by.iter_mut() {
            *b = None;
        }
    }
    let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), Arc::new(c), vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    assert!(vm.run().is_ok());
    assert_eq!(buf.text(), "5\n");
}
