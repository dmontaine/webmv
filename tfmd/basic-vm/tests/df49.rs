// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-49 / DF-53: `byref` on functions (a local function, a `use`d whole-file function, a function that is a program of the
//! project), `byval` a word again, only the `byref` positions hand back.  The worked examples and clarifications of
//! `cleanroom/shared/df49-names.md`, each on the paths the table names: local, a program of the project, a `use`d module and
//! `call @name`.
mod common;
use basic_check::Project;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::*;
use common::*;
use std::sync::Arc;

/// Run `main` beside `files` (written to a fresh directory).  `deploy`: every file is also deployed, so `main` finds each as a
/// program of the project; otherwise `main` can only `use` them.
fn run_in(name: &str, files: &[(&str, &str)], main: &str, deploy: bool) -> (Result<Outcome, RunError>, String) {
    let dir = std::env::temp_dir().join(format!("tfmd-df49-{}-{}", std::process::id(), name));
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

fn ok_run(name: &str, files: &[(&str, &str)], main: &str, deploy: bool) -> String {
    let (r, out) = run_in(name, files, main, deploy);
    assert!(r.is_ok(), "{:?}\noutput: {:?}", r, out);
    assert!(!out.contains("COMPILE ERRORS"), "{}", out);
    out
}

/// The program alone (locals only).
fn local(name: &str, main: &str) -> String {
    ok_run(name, &[], main, false)
}

const GETNEXT: &str = "function getnext(byref pos)\n   pos = pos + 1\n   return pos * 10\nend function\n";
const BUMPRET: &str = "function bumpret(byref n)\n   n = 10\n   return 5\nend function\n";
/// The same functions written whole-file (a header and a bare `end`), as a module or a program of the project holds them.
const GETNEXT_WF: &str = "function getnext(byref pos)\n   pos = pos + 1\n   return pos * 10\nend\n";
const BUMPRET_WF: &str = "function bumpret(byref n)\n   n = 10\n   return 5\nend\n";
const TWO: &str = "subroutine two(byref p, byref q)\n   p = 1\n   q = 2\nend subroutine\n";
const MIXED: &str = "subroutine t(p, byref q)\n   p = 99\n   q = 7\nend subroutine\n";

#[test]
fn example_1_a_local_function_hands_back_its_byref_parameter() {
    assert_eq!(local("e1", &format!("p = 1\nv = getnext(p)\nprint p:' ':v\n\n{}", GETNEXT)), "2 20\n");
}

#[test]
fn example_2_the_order_of_a_call_in_an_expression() {
    // the old x is read before the call; the new one after
    assert_eq!(local("e2a", &format!("x = 1\ny = x + bumpret(x)\nprint y:' ':x\n\n{}", BUMPRET)), "6 10\n");
    assert_eq!(local("e2b", &format!("x = 1\ny = bumpret(x) + x\nprint y:' ':x\n\n{}", BUMPRET)), "15 10\n");
    // `x = f(x)` leaves the result in x
    assert_eq!(local("e2c", &format!("x = 1\nx = getnext(x)\nprint x\n\n{}", GETNEXT)), "20\n");
}

#[test]
fn example_4_byval_is_optional_and_by_value() {
    let show = "subroutine show(byval n)\n   print n\n   n = 99\nend subroutine\n";
    assert_eq!(local("e4", &format!("x = 3\ncall show(x)\nprint x\ncall show(3)\n\n{}", show)), "3\n3\n3\n");
    // on a function too, and a `byval` position beside a `byref` one hands back only the byref one
    let f = "function f(byval a, byref b)\n   a = 50\n   b = 60\n   return a + b\nend function\n";
    assert_eq!(local("e4f", &format!("p = 1\nq = 2\nv = f(p, q)\nprint p:' ':q:' ':v\n\n{}", f)), "1 60 110\n");
}

#[test]
fn example_6_the_same_variable_twice_the_first_byref_value_is_kept() {
    assert_eq!(local("e6", &format!("a = 0\ncall two(a, a)\nprint a\n\n{}", TWO)), "1\n");
}

#[test]
fn df53_a_by_value_position_never_overwrites_a_byref_one_on_every_kind_of_call() {
    // `call t(a, a)` with t(p, byref q) leaves a = q's value: local, a program of the project, a `use`d module, `call @name`
    assert_eq!(local("d53l", &format!("a = 0\ncall t(a, a)\nprint a\n\n{}", MIXED)), "7\n");
    assert_eq!(ok_run("d53p", &[("t", MIXED)], "a = 0\ncall t(a, a)\nprint a\n", true), "7\n");
    assert_eq!(ok_run("d53u", &[("t", MIXED)], "use t\na = 0\ncall t(a, a)\nprint a\n", false), "7\n");
    assert_eq!(ok_run("d53n", &[("t", MIXED)], "nm = 't'\na = 0\ncall @nm(a, a)\nprint a\n", true), "7\n");
    // the reverse order: a by-value position AFTER the byref one
    let rev = "subroutine r(byref q, p)\n   q = 7\n   p = 99\nend subroutine\n";
    assert_eq!(ok_run("d53r", &[("r", rev)], "a = 0\ncall r(a, a)\nprint a\n", true), "7\n");
    assert_eq!(local("d53rl", &format!("a = 0\ncall r(a, a)\nprint a\n\n{}", rev)), "7\n");
    // two different variables: the by-value one is left alone, the byref one is given its value
    assert_eq!(ok_run("d53x", &[("t", MIXED)], "a = 1\nb = 2\ncall t(a, b)\nprint a:' ':b\n", true), "1 7\n");
    assert_eq!(ok_run("d53y", &[("t", MIXED)], "nm = 't'\na = 1\nb = 2\ncall @nm(a, b)\nprint a:' ':b\n", true), "1 7\n");
    // both byref: the first parameter's value wins, on every path
    assert_eq!(ok_run("d53two", &[("two", TWO)], "a = 0\ncall two(a, a)\nprint a\n", true), "1\n");
    assert_eq!(ok_run("d53twou", &[("two", TWO)], "use two\na = 0\ncall two(a, a)\nprint a\n", false), "1\n");
    assert_eq!(ok_run("d53twon", &[("two", TWO)], "nm = 'two'\na = 0\ncall @nm(a, a)\nprint a\n", true), "1\n");
}

#[test]
fn a_whole_file_function_hands_back_by_both_paths() {
    // C5: a `use`d whole-file function's byref hands back (it did not before); a program of the project too
    assert_eq!(ok_run("wfu", &[("getnext", GETNEXT_WF)], "use getnext\np = 1\nv = getnext(p)\nprint p:' ':v\n", false), "2 20\n");
    // (a function of another file is reached in an expression through `use`; a program of the project can only be `call`ed: see C3)
    let (_, out) = run_in("wfp", &[("getnext", GETNEXT_WF)], "p = 1\nv = getnext(p)\nprint p:' ':v\n", true);
    assert!(out.contains("B0158"), "{}", out);
    // the order rule holds for them too
    assert_eq!(ok_run("wfo", &[("bumpret", BUMPRET_WF)], "use bumpret\nx = 1\ny = bumpret(x) + x\nprint y:' ':x\n", false), "15 10\n");
    // an unmarked parameter of a whole-file function is still by value
    let twice = "function twice(n)\n   n = n * 2\n   return n\nend\n";
    assert_eq!(ok_run("wfv", &[("twice", twice)], "use twice\na = 3\nprint twice(a)\nprint a\n", false), "6\n3\n");
}

#[test]
fn c3_a_function_called_as_a_statement_runs_hands_back_and_drops_the_result() {
    assert_eq!(local("c3l", &format!("p = 1\ncall getnext(p)\nprint p\n\n{}", GETNEXT)), "2\n");
    assert_eq!(ok_run("c3u", &[("getnext", GETNEXT_WF)], "use getnext\np = 1\ncall getnext(p)\nprint p\n", false), "2\n");
    assert_eq!(ok_run("c3p", &[("getnext", GETNEXT_WF)], "p = 1\ncall getnext(p)\nprint p\n", true), "2\n");
}

#[test]
fn r14_an_unassigned_variable_given_to_a_byref_function_parameter_is_given_its_value() {
    let parse = "function parse_line(text, byref result)\n   result = text : '!'\n   return 1\nend function\n";
    let parse_wf = "function parse_line(text, byref result)\n   result = text : '!'\n   return 1\nend\n";
    assert_eq!(local("r14l", &format!("line = 'a'\nok = parse_line(line, got)\nprint ok:' ':got\n\n{}", parse)), "1 a!\n");
    assert_eq!(ok_run("r14u", &[("parse_line", parse_wf)], "use parse_line\nline = 'a'\nok = parse_line(line, got)\nprint ok:' ':got\n", false), "1 a!\n");
    // `call` of the same function as a program of the project: the variable is given its value too
    assert_eq!(ok_run("r14p", &[("parse_line", parse_wf)], "line = 'a'\ncall parse_line(line, got)\nprint got\n", true), "a!\n");
}

#[test]
fn r13_a_function_that_throws_hands_nothing_back() {
    let f = "function risky(byref n)\n   n = 'changed'\n   throw 'shop.oops'\nend function\n";
    let src = format!("x = 'kept'\ntry\n   v = risky(x)\ncatch 'shop.oops' as err\n   print 'caught ':x\nend try\n\n{}", f);
    assert_eq!(local("r13l", &src), "caught kept\n");
    let src = "x = 'kept'\ntry\n   v = risky(x)\ncatch 'shop.oops' as err\n   print 'caught ':x\nend try\n";
    assert_eq!(ok_run("r13u", &[("risky", f)], &format!("use risky\n{}", src), false), "caught kept\n");
}

#[test]
fn f7_a_byref_function_passing_its_parameter_on_carries_the_change_up_each_level() {
    let src = "n = 1\nv = outer(n)\nprint n:' ':v\ncall sub_outer(n)\nprint n\n\n\
               function outer(byref a)\n   v = inner(a)\n   return v\nend function\n\n\
               function inner(byref b)\n   b = b + 10\n   return b\nend function\n\n\
               subroutine sub_outer(byref c)\n   v = inner(c)\nend subroutine\n";
    assert_eq!(local("f7", src), "11 11\n21\n");
}

#[test]
fn f8_the_argument_is_read_at_its_position_and_the_handbacks_are_stored_in_reverse() {
    // f(x, g(x)): f gets the old x; g stores 10; f's own hand-back (its p, left at 5) overwrites it
    let src = "x = 1\nr = f(x, g(x))\nprint x:' ':r\n\n\
               function f(byref p, q)\n   p = 5\n   return q\nend function\n\n\
               function g(byref n)\n   n = 10\n   return 0\nend function\n";
    assert_eq!(local("f8", src), "5 0\n");
}

#[test]
fn r11_named_and_recursive_calls_follow_the_same_rule() {
    assert_eq!(local("r11n", &format!("p = 1\nv = getnext(pos = p)\nprint p:' ':v\n\n{}", GETNEXT)), "2 20\n");
    let fact = "function fact(n, byref calls)\n   calls = calls + 1\n   if n <= 1 then return 1\n   return n * fact(n - 1, calls)\nend function\n";
    assert_eq!(local("r11r", &format!("c = 0\nprint fact(4, c)\nprint c\n\n{}", fact)), "24\n4\n");
}

#[test]
fn a_function_without_byref_is_unchanged() {
    // no mask, no parking: the same answers as before
    assert_eq!(local("plain", "print twice(4)\n\nfunction twice(n)\n   n = n * 2\n   return n\nend function\n"), "8\n");
    // an expression given to a by-value parameter is read as an expression
    assert_eq!(local("plain2", "x = 2\nprint plus(x, x + 1)\n\nfunction plus(a, b)\n   return a + b\nend function\n"), "5\n");
}

#[test]
fn a_byref_function_given_an_expression_is_refused_at_compile_time() {
    for arg in ["p + 1", "5"] {
        let (_, out) = run_in("refuse", &[], &format!("p = 1\nv = getnext({})\nprint v\n\n{}", arg, GETNEXT), false);
        assert!(out.contains("COMPILE ERRORS") && out.contains("B0165"), "{}: {}", arg, out);
    }
}

#[test]
fn a_safe_function_with_byref_and_both_marks_are_refused_at_compile_time() {
    let (_, out) = run_in("safebyref", &[], "x = 1\ny = s(x)\nprint y\n\nsafe function s(byref n) as number\n   return n\nend function\n", false);
    assert!(out.contains("B0277"), "{}", out);
    let (_, out) = run_in("both", &[], "x = 1\ncall t(x)\n\nsubroutine t(byval byref n)\n   n = 1\nend subroutine\n", false);
    assert!(out.contains("B0279"), "{}", out);
}
