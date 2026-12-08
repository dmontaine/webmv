// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-55 (H7, I7, E3): a program a catalog change broke is held in the deployment as a stub.  Calling it - `call x`, `call @var`, a
//! function call - raises `sys.program.broken` BEFORE the kind check and before anything else is looked at, with the name and the code
//! and nothing of the source; it is a `sys.*` code, so a bare `catch` does not take it (only a catch that names it does).
mod common;
use basic_compile::{CompileOptions, Deployment};
use basic_vm::*;
use common::*;
use std::sync::Arc;

/// Runs `src` in a deployment whose program `p` is a stub held for B0222, with `others` deployed beside it.
fn run_held(src: &str, others: &[(&str, &str)]) -> (Result<Outcome, RunError>, String) {
    let mut d = Deployment::new();
    for (n, s) in others {
        d.add(n, &format!("{}.bas", n), &modern(s), &CompileOptions::default()).unwrap_or_else(|e| panic!("dep {}: {:?}", n, e.iter().map(|x| x.text()).collect::<Vec<_>>()));
    }
    d.set_broken("p", "B0222");
    let prog = build(src);
    let mut vm = Vm::new(cfg(), Arc::new(d), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    let r = vm.run();
    (r, buf.text())
}

#[test]
fn a_call_of_a_held_program_raises_sys_program_broken_with_the_name_and_the_code_only() {
    let (r, out) = run_held("print 'before'\ncall p(1)\nprint 'after'\n", &[]);
    let e = r.unwrap_err();
    assert_eq!(e.code, "sys.program.broken");
    assert!(e.message.contains("P") && e.message.contains("B0222"), "{}", e.message);
    assert_eq!(out, "before\n", "nothing after the call ran");
    // the same through a name computed at run time
    let (r, _) = run_held("nm = 'p'\ncall @nm(1)\n", &[]);
    assert_eq!(r.unwrap_err().code, "sys.program.broken");
}

#[test]
fn a_bare_catch_does_not_take_it_a_catch_that_names_it_does() {
    let (r, out) = run_held("try\n   call p(1)\ncatch\n   print 'caught'\nend try\nprint 'after'\n", &[]);
    assert_eq!(r.unwrap_err().code, "sys.program.broken", "a bare catch never takes a sys.* code: {:?}", out);
    assert!(!out.contains("caught"));
    let (r, out) = run_held("try\n   call p(1)\ncatch sys.program.broken\n   print 'caught'\nend try\nprint 'after'\n", &[]);
    assert!(r.is_ok(), "{:?}", r);
    assert_eq!(out, "caught\nafter\n");
}

#[test]
fn it_is_checked_before_the_kind_and_before_the_argument_count() {
    // `p` is also a program (not a subroutine) in the deployment: without the stub, `call p` is "not a subroutine" and a wrong count
    // is invalid_argct; held, neither is looked at
    let mut d = Deployment::new();
    d.add("p", "p.bas", "print 1\n", &CompileOptions::default()).unwrap();
    let run = |d: Deployment, src: &str| {
        let mut vm = Vm::new(cfg(), Arc::new(d), build(src), vec![]);
        vm.set_output(Box::new(SharedBuffer::new()));
        vm.run().unwrap_err().code
    };
    assert_eq!(run(d.clone(), "call p(1, 2, 3)\n"), "sys.program.not_found");
    d.set_broken("p", "B0225");
    assert_eq!(run(d, "call p(1, 2, 3)\n"), "sys.program.broken");
}

#[test]
fn a_held_name_is_not_a_catalogued_program_and_the_others_are_untouched() {
    let sub = "subroutine q(n)\n   print 'q ':n\nend subroutine\n";
    let (r, out) = run_held("print catalogued('p')\nprint catalogued('q')\ncall q(7)\n", &[("q", sub)]);
    assert!(r.is_ok(), "{:?}", r);
    assert_eq!(out, "0\n1\nq 7\n");
}
