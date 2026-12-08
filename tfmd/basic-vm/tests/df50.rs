// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-50 at run time (S9, S11): the backstop of a `safe function` - an inherited `in_safe` flag on the frame; while it is set a file
//! handle, a file operation and a call of a routine that is not safe raise `sys.safe.violation`, which a `try` does not take.
//!
//! A function with `Routine.safe = true` that the checker would refuse cannot be compiled strictly, so the tests compile it as a REBUILD
//! of an older deployment does (`legacy_safe`: the function is B0282 and runs unmarked, `safe = false`) and then set the mark by hand,
//! which is exactly the difference between the two cases of each test.

mod common;
use basic_compile::{compile, CompileOptions, Deployment, Program};
use basic_vm::harness::*;
use basic_vm::*;
use common::*;
use std::sync::Arc;

fn db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    cat.add("orders", vec![FieldInfo { name: "amount".into(), ty: FieldType::Text, checked: false }]);
    MemDb::new(cat)
}

fn seeded() -> MemDb {
    let d = db();
    let ks = d.catalog.file("orders").unwrap().keyspace;
    let mut s = d.session();
    s.write(ks, b"O1", b"10").unwrap();
    d
}

fn legacy_compile(src: &str) -> Program {
    let mut co = CompileOptions::default();
    co.check.legacy_safe = true;
    match compile("t.bas", src, &co) {
        Ok(c) => c.program,
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|x| x.text()).collect::<Vec<_>>().join("\n")),
    }
}

/// Runs `prog` with the routines named in `mark` marked safe (or not).
fn run(mut prog: Program, mark: Option<bool>, dep: Deployment, d: &MemDb) -> Run {
    if let Some(m) = mark {
        for r in prog.routines.iter_mut() {
            if r.name != "main" {
                r.safe = m;
            }
        }
    }
    let mut vm = Vm::new(cfg(), Arc::new(dep), Arc::new(prog), vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(d.context());
    let result = vm.run();
    Run { result, out: buf.text(), vm }
}

fn violated(r: &Run) -> bool {
    matches!(&r.result, Err(e) if e.code == "sys.safe.violation")
}

/// `has` on a file handle (the file is named by `catalog{...}`, which is how a name that is not written out reaches `has`).
const HAS: &str = "print c('O1')\nsafe function c(id)\n   return has(catalog{'orders'}, id)\nend function\n";

#[test]
fn has_on_a_file_handle_stops_a_safe_function_and_runs_in_a_grandfathered_one() {
    let d = seeded();
    // the old function (B0282, safe = false): runs exactly as before and gives its answer
    let p = legacy_compile(HAS);
    assert!(p.routines.iter().any(|r| r.name == "c" && !r.safe), "a B0282 function compiles unmarked");
    let r = run(p, None, Deployment::new(), &d);
    assert!(r.result.is_ok(), "{:?}", r.result);
    assert_eq!(r.out, "1\n");
    // the same body with safe = true: the file handle is not for it
    let r = run(legacy_compile(HAS), Some(true), Deployment::new(), &d);
    assert!(violated(&r), "{:?} {:?}", r.result, r.out);
    assert_eq!(r.out, "");
}

#[test]
fn a_try_does_not_take_the_violation_and_the_flag_is_inherited_not_counted() {
    let d = seeded();
    let src = "try\n   print c('O1')\ncatch\n   print 'caught'\nend try\nprint 'after'\nsafe function c(id)\n   return d(id)\nend function\nsafe function d(id)\n   return has(catalog{'orders'}, id)\nend function\n";
    let r = run(legacy_compile(src), Some(true), Deployment::new(), &d);
    assert!(violated(&r), "{:?} {:?}", r.result, r.out);
    assert_eq!(r.out, "");
    // outside a safe function the same program works: the flag is not left behind
    let r = run(legacy_compile(src), Some(false), Deployment::new(), &d);
    assert_eq!(r.out, "1\nafter\n", "{:?}", r.result);
}

#[test]
fn a_safe_function_calling_a_routine_that_is_not_safe_is_stopped() {
    let d = seeded();
    let src = "print a(2)\nsafe function a(n)\n   return plain(n)\nend function\nfunction plain(n)\n   return n + 1\nend function\n";
    let mut p = legacy_compile(src);
    for r in p.routines.iter_mut() {
        r.safe = r.name == "a";
    }
    let r = run(p, None, Deployment::new(), &d);
    assert!(violated(&r), "{:?} {:?}", r.result, r.out);
    // with the callee safe too (a module changed back), it runs
    let mut p = legacy_compile(src);
    for r in p.routines.iter_mut() {
        r.safe = true;
    }
    let r = run(p, None, Deployment::new(), &d);
    assert_eq!(r.out, "3\n", "{:?}", r.result);
}

#[test]
fn a_safe_function_calling_a_program_redeployed_without_safe_is_stopped() {
    // example 16: the function called an external program that was safe; another deployment holds it without `safe`
    let d = seeded();
    let src = "deffun e(n)\nprint s(5)\nsafe function s(n)\n   return e(n)\nend function\n";
    let mut dep = Deployment::new();
    dep.add("e", "e.bas", "function e(n)\nreturn n\nend\n", &CompileOptions::default()).unwrap();
    let r = run(legacy_compile(src), Some(true), dep, &d);
    assert!(violated(&r), "{:?} {:?}", r.result, r.out);
    // a program that is a safe function is called without a stop
    let mut dep = Deployment::new();
    dep.add("e", "e.bas", "safe function e(n)\n   return n\nend function\n", &CompileOptions::default()).unwrap();
    let r = run(legacy_compile(src), Some(true), dep, &d);
    assert_eq!(r.out, "5\n", "{:?}", r.result);
}

#[test]
fn list_values_are_not_file_access_and_a_safe_function_runs_with_one() {
    let d = seeded();
    let src = "l = [1, 2, 3]\nprint f(l)\nsafe function f(items)\n   t = 0\n   for each v in items\n      t = t + v\n   next v\n   return t\nend function\n";
    let r = run(legacy_compile(src), Some(true), Deployment::new(), &d);
    assert_eq!(r.out, "6\n", "{:?}", r.result);
    // a count of a list
    let src = "l = [1, 2, 3]\nprint c(l)\nsafe function c(f)\n   return count(f)\nend function\n";
    let r = run(legacy_compile(src), Some(true), Deployment::new(), &d);
    assert_eq!(r.out, "3\n", "{:?}", r.result);
}

#[test]
fn a_throw_from_a_safe_function_ends_the_run_with_that_error() {
    let d = seeded();
    let src = "print t(1)\nsafe function t(n)\n   throw 'my.error'\n   return n\nend function\n";
    let r = run(legacy_compile(src), Some(true), Deployment::new(), &d);
    assert!(matches!(&r.result, Err(e) if e.code == "my.error"), "{:?}", r.result);
}

/// P5 (S9): a file value handed to a safe function is stopped by the guard BEFORE the value is converted, whatever reads it - never by
/// a datatype or collection error - also inside `try`; a plain function given the same value keeps today's answer.
#[test]
fn a_file_value_given_to_a_safe_function_is_a_violation_for_every_reader_even_inside_try() {
    let d = seeded();
    let bodies = [
        "return count(f)",
        "return keys(f)",
        "return sum(x for x in f)",
        "t = 0\n   for each x in f\n      t = t + 1\n   next x\n   return t",
        "return has(f, 'O1')",
    ];
    for body in bodies {
        let src = format!("fname = 'orders'\nf = catalog{{fname}}\nprint c(f)\nsafe function c(f)\n   {}\nend function\n", body);
        let r = run(legacy_compile(&src), Some(true), Deployment::new(), &d);
        assert!(violated(&r), "{}: {:?} {:?}", body, r.result, r.out);
        let inside = format!("fname = 'orders'\nf = catalog{{fname}}\ntry\n   print c(f)\ncatch\n   print 'caught'\nend try\nsafe function c(f)\n   {}\nend function\n", body);
        let r = run(legacy_compile(&inside), Some(true), Deployment::new(), &d);
        assert!(violated(&r), "inside try, {}: {:?} {:?}", body, r.result, r.out);
        assert_eq!(r.out, "", "{}", body);
        // a plain function (not safe) gets today's answer: whatever it is, it is not a violation
        let r = run(legacy_compile(&src), Some(false), Deployment::new(), &d);
        assert!(!violated(&r), "plain, {}: {:?}", body, r.result);
    }
}
