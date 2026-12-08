// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! The first batch of language enhancements (`cleanroom/shared/basic-enhancements.md`): BYVAL / BYREF,
//! defaults and named arguments, value cases, interpolation, TRY ... FINALLY, local types, ENUM and CONST,
//! the new library functions, FOR EACH key, value with named loop exits, and collection literals.
//! Every item is opt-in: the compile errors and the run-time errors are as much a part of it as the results.
mod common;
use basic_check::Project;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::*;
use common::*;
use std::sync::Arc;

/// The errors the checker reports for `src`, as `CODE: message`.
fn errors_of(src: &str) -> Vec<String> {
    basic_check::check_source("t.bas", src, &basic_check::Options::default())
        .into_iter()
        .filter(|d| d.severity == basic_syntax::codes::Severity::Error)
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

fn has_code(src: &str, code: &str) -> bool {
    errors_of(src).iter().any(|e| e.starts_with(code))
}

/// The first message of that code.
fn message(src: &str, code: &str) -> String {
    errors_of(src).into_iter().find(|e| e.starts_with(code)).unwrap_or_default()
}

/// Is there a message of that code that says `needle`?
fn says(src: &str, code: &str, needle: &str) -> bool {
    errors_of(src).iter().any(|e| e.starts_with(code) && e.contains(needle))
}

/// A project on disk: `files` are written to a fresh directory, every program is deployed, and `main` is compiled
/// from a file beside them (so the compiler knows the signatures of the programs it calls).
fn project_run(name: &str, files: &[(&str, &str)], main: &str) -> (Result<Outcome, RunError>, String) {
    let dir = std::env::temp_dir().join(format!("tfmd-enh-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, s) in files {
        std::fs::write(dir.join(format!("{}.bas", n)), s).unwrap();
    }
    let mut o = CompileOptions::default();
    o.check.project = Project::new(Some(dir.clone()));
    let (dep, errs) = Deployment::from_dir(&dir, &o);
    assert!(errs.is_empty(), "{:?}", errs.iter().map(|d| d.text()).collect::<Vec<_>>());
    let mpath = dir.join("main_prog.bas");
    std::fs::write(&mpath, main).unwrap();
    let mut mo = o.clone();
    mo.check.path = Some(mpath.clone());
    let compiled = compile(&mpath.to_string_lossy(), main, &mo);
    let prog = match compiled {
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

fn project_out(name: &str, files: &[(&str, &str)], main: &str) -> String {
    let (r, out) = project_run(name, files, main);
    assert!(r.is_ok(), "{:?}\noutput: {:?}", r, out);
    out
}

// ---------------------------------------------------------------- 1. BYVAL / BYREF

const BUMP_UNMARKED: &str = "subroutine bump(n)\nn = n + 1\nreturn\nend\n";
const BUMP_BYVAL: &str = "subroutine bump(byval n)\nn = n + 1\nprint 'inside ':n\nreturn\nend\n";
const BUMP_BYREF: &str = "subroutine bump(byref n)\nn = n + 1\nreturn\nend\n";

#[test]
fn byval_callee_assigns_its_own_copy_and_the_callers_variable_is_untouched() {
    // DF-49: `byval` is a word again (optional); an argument goes by value unless the parameter says `byref`, so the callee assigns
    // its own copy and the caller's variable is untouched - with the mark and with no mark at all
    let marked = out(&format!("x = 5\ncall bump(x)\nprint 'after ':x\n{}", BUMP_BYVAL.replace("return\nend\n", "end subroutine\n")));
    assert_eq!(marked, "inside 6\nafter 5\n");
    let out = out("x = 5\ncall bump(x)\nprint 'after ':x\nsubroutine bump(n)\n   n = n + 1\n   print 'inside ':n\nend subroutine\n");
    assert_eq!(out, "inside 6\nafter 5\n");
}

#[test]
fn an_unmarked_parameter_of_a_whole_file_subroutine_goes_by_value_too() {
    // names decision 1 of 30 Nov 2026: arguments go by value everywhere (it was by reference for a variable); `byref` is written
    // where the caller's variable should change
    let out = project_out("unmarked", &[("bump", BUMP_UNMARKED)], "x = 5\ncall bump(x)\nprint x\ncall bump(x + 0)\nprint x\n");
    assert_eq!(out, "5\n5\n", "a variable is a copy too");
    let out = project_out("marked", &[("bump", BUMP_BYREF)], "x = 5\ncall bump(x)\nprint x\n");
    assert_eq!(out, "6\n");
}

#[test]
fn a_file_holding_one_routine_closed_by_its_own_word_is_callable_by_its_name() {
    let out = project_out(
        "oneroutine",
        &[("addtax", "subroutine addtax(amount, byref out)\n   out = amount * 2\nend subroutine\n"), ("twice", "function twice(n) as number\n   return n * 2\nend function\n")],
        "deffun twice(n)\nr = 0\ncall addtax(100, r)\nprint r\nprint twice(4)\n",
    );
    assert_eq!(out, "200\n8\n");
}

#[test]
fn byref_alias_updates_the_callers_variable_and_matrix_element() {
    // (the matrix element of the older test is gone with DIM: a variable and a second variable do the same job)
    let out = project_out("byref", &[("bump", BUMP_BYREF)], "x = 5\ny = 10\ncall bump(x)\ncall bump(y)\nprint x:' ':y\n");
    assert_eq!(out, "6 11\n");
}

#[test]
fn byref_with_an_expression_is_a_compile_error_naming_it() {
    let src = "x = 1\ngosub bump(x + 1)\nend\nlocal subroutine bump(byref n)\n   n = n + 1\nend\n";
    assert!(has_code(src, "B0165"), "{:?}", compile_err(src));
    let m = message(src, "B0165");
    assert!(m.contains("BYREF") && m.contains("expression") && m.contains("N"), "{}", m);
    // a literal and a parenthesised variable are expressions too
    assert!(has_code("gosub bump(5)\nend\nlocal subroutine bump(byref n)\n   n = 1\nend\n", "B0165"));
    assert!(has_code("x = 1\ngosub bump((x))\nend\nlocal subroutine bump(byref n)\n   n = 1\nend\n", "B0165"));
    // a variable is fine
    assert_eq!(out("x = 1\ngosub bump(x)\nprint x\nend\nlocal subroutine bump(byref n)\n   n = n + 41\n   return\nend\n"), "42\n");
}

#[test]
fn byref_expression_to_a_program_the_compiler_cannot_see_is_refused_at_run_time() {
    // the callee is only in the deployment: nothing is known at compile time, so the call itself says no
    let r = run_with("x = 1\ncall bump(x + 1)\n", cfg(), &[], &[("bump", BUMP_BYREF)], None, None);
    let e = r.result.expect_err("the call must be refused");
    assert_eq!(e.code, "sys.program.byref");
    assert!(e.message.contains("BYREF") && e.message.contains("N"), "{}", e.message);
    // and the expression of a project program is a compile error (the signature is known)
    let (_, o) = project_run("byref-err", &[("bump", BUMP_BYREF)], "x = 1\ncall bump(x + 1)\n");
    assert!(o.contains("B0165"), "{}", o);
}

#[test]
fn byref_cannot_have_a_default_and_cannot_be_on_a_local_function_or_an_api_signature() {
    assert!(has_code("subroutine s(byref a = 1)\na = 2\nreturn\nend\n", "B0169"));
    // DF-49: a function may take `byref` now (an expression given to it is still B0165); a safe function may not (B0277)
    assert!(!has_code("y = 1\nx = f(y)\nend\nlocal function f(byref a)\n   return a\nend\n", "B0165"));
    assert!(has_code("x = f(1)\nend\nlocal function f(byref a)\n   return a\nend\n", "B0165"));
    assert!(has_code("y = 1\nx = f(y)\nend\nsafe function f(byref a) as number\n   return a\nend function\n", "B0277"));
    assert!(has_code("subroutine s(byval a as text) api\nreturn\nend\n", "B0169"));
    assert!(has_code("subroutine s(byval a out)\nreturn\nend\n", "B0169"));
}

#[test]
fn byval_in_a_local_routine_also_leaves_the_caller_alone() {
    let src = "x = 5\ngosub twice(x)\nprint x\nend\nlocal subroutine twice(byval n)\n   n = n * 2\n   print n\n   return\nend\n";
    assert_eq!(out(src), "10\n5\n");
}

#[test]
fn b0152_never_fires_for_a_callee_that_assigns_a_plain_parameter() {
    let dir = std::env::temp_dir().join(format!("tfmd-enh-{}-b0152", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.bas"), "subroutine a(n)\nn = 1\nreturn\nend\n").unwrap();
    std::fs::write(dir.join("b.bas"), "subroutine b(byval n)\nn = 1\nreturn\nend\n").unwrap();
    let mut o = basic_check::Options::default();
    o.project = Project::new(Some(dir.clone()));
    let warn = basic_check::check_source("m.bas", "call a(1 + 1)\ncall b(1 + 1)\nend\n", &o);
    let _ = std::fs::remove_dir_all(&dir);
    let b0152: Vec<_> = warn.iter().filter(|d| d.code == "B0152").collect();
    // DF-42: B0152 is retired - arguments go by value, so nothing is lost that was ever promised
    assert!(b0152.is_empty(), "{:?}", warn.iter().map(|d| d.text()).collect::<Vec<_>>());
}

// ---------------------------------------------------------------- 2. defaults and named arguments

const SHIP: &str = "subroutine ship(order_id, speed = 'STANDARD', insured = false)\nprint order_id:' ':speed:' ':insured\nreturn\nend\n";

#[test]
fn defaults_fill_the_trailing_arguments_of_a_local_routine() {
    let src = "gosub ship('A1')\ngosub ship('A2', 'FAST')\ngosub ship('A3', 'FAST', true)\nend\nlocal subroutine ship(id, speed = 'STANDARD', insured = false)\n   print id:' ':speed:' ':insured\n   return\nend\n";
    assert_eq!(out(src), "A1 STANDARD 0\nA2 FAST 0\nA3 FAST 1\n");
}

#[test]
fn named_arguments_after_positional_ones_in_any_order() {
    let src = "gosub ship('A1', insured = true)\ngosub ship('A2', insured = true, speed = 'FAST')\ngosub ship(speed = 'SLOW', id = 'A3')\nend\nlocal subroutine ship(id, speed = 'STANDARD', insured = false)\n   print id:' ':speed:' ':insured\n   return\nend\n";
    assert_eq!(out(src), "A1 STANDARD 1\nA2 FAST 1\nA3 SLOW 0\n");
}

#[test]
fn named_arguments_and_defaults_of_a_project_program() {
    let out = project_out("named", &[("ship", SHIP)], "call ship('A1', insured = true)\ncall ship('A2')\ncall ship('A3', speed = 'AIR')\n");
    assert_eq!(out, "A1 STANDARD 1\nA2 STANDARD 0\nA3 AIR 0\n");
}

#[test]
fn a_default_is_a_constant_expression_and_may_use_consts_and_enum_members() {
    let src = "const base = 10\nenum lvl\n   low\n   high = 5\nend enum\ngosub f()\ngosub f(1)\nend\nlocal subroutine f(a = base * 2 + lvl.high, b = ('x' : 'y'), c = -1)\n   print a:' ':b:' ':c\n   return\nend\n";
    assert_eq!(out(src), "25 xy -1\n1 xy -1\n");
}

#[test]
fn a_default_that_is_not_constant_is_a_compile_error() {
    assert!(has_code("subroutine s(a = len('x'))\nreturn\nend\n", "B0166"));
    assert!(has_code("y = 1\nsubroutine s(a = y)\nreturn\nend\n", "B0166") || has_code("subroutine s(a = y)\nreturn\nend\n", "B0166"));
}

#[test]
fn an_unknown_argument_name_is_a_compile_error_with_a_did_you_mean() {
    let src = "gosub ship('A1', insure = true)\nend\nlocal subroutine ship(id, speed = 'STANDARD', insured = false)\nend\n";
    let m = message(src, "B0167");
    assert!(m.contains("INSURE") && m.contains("did you mean INSURED"), "{}", m);
    // reported once: the name is not also "read but never assigned"
    assert!(!has_code(src, "B0111"), "{:?}", compile_err(src));
}

#[test]
fn named_argument_rules_positional_after_named_given_twice_missing_and_too_many() {
    let hdr = "end\nlocal subroutine ship(id, speed = 'STANDARD', insured = false)\nend\n";
    assert!(says(&format!("gosub ship(speed = 'A', 'x')\n{}", hdr), "B0167", "positional"));
    assert!(says(&format!("gosub ship('x', id = 'y')\n{}", hdr), "B0167", "twice"));
    assert!(says(&format!("gosub ship(speed = 'A')\n{}", hdr), "B0167", "missing"));
    assert!(says(&format!("gosub ship('a', 'b', 'c', 'd')\n{}", hdr), "B0167", "at most 3"));
    // no defaults and no names: a call with too many arguments of a routine that is known is a compile error now
    assert!(says("call f(1, 2)\nend\nlocal subroutine f(a)\nend\n", "B0167", "at most 1"));
}

#[test]
fn a_comparison_passed_as_an_argument_is_still_a_comparison_when_the_name_is_a_variable() {
    // `a = b` where the callee has no parameter `a` is the old comparison, whatever else the call looks like
    // (the routine was called `show`, a built-in name a routine may not take now: row 173)
    let src = "a = 1\nb = 1\ngosub show_flag(a = b)\nend\nlocal subroutine show_flag(flag)\n   print flag\n   return\nend\n";
    assert_eq!(out(src), "1\n");
}

#[test]
fn arg_present_is_false_for_a_parameter_the_caller_left_out() {
    let src = "gosub f('a')\ngosub f('a', 'b')\ngosub f('a', c = 'z')\nend\nlocal subroutine f(a, b = 'dflt', c = 'dflt')\n   print arg.present(b):arg.present(c):' ':b:' ':c\n   return\nend\n";
    assert_eq!(out(src), "00 dflt dflt\n10 b dflt\n01 dflt z\n");
    // an external program, left out at the end of the call
    let o = project_out("argpresent", &[("opt", "subroutine opt(a, b = 'd')\nprint arg_present(b):' ':b\nreturn\nend\n")], "call opt('x')\ncall opt('x', 'y')\n");
    assert_eq!(o, "0 d\n1 y\n");
}

// ---------------------------------------------------------------- 3. BEGIN CASE with values

#[test]
fn case_with_a_subject_matches_values_ranges_lists_is_and_else() {
    let src = "for n = 0 to 8\n   begin case n\n      case 1 to 4, 7\n         print n:' low'\n      case is > 100\n         print n:' big'\n      case 5, 6\n         print n:' mid'\n      case else\n         print n:' other'\n   end case\nnext n\n";
    assert_eq!(out(src), "0 other\n1 low\n2 low\n3 low\n4 low\n5 mid\n6 mid\n7 low\n8 other\n");
    let s2 = "x = 150\nbegin case x\n   case is > 100\n      print 'big'\n   case is <= 100\n      print 'small'\nend case\nbegin case 'B'\n   case 'A', 'B'\n      print 'a or b'\n   case else\n      print 'no'\nend case\n";
    assert_eq!(out(s2), "big\na or b\n");
}

#[test]
fn case_subject_is_evaluated_once_and_the_first_matching_arm_only_runs() {
    let src = "n = 0\ndeffun bump() local\nbegin case bump()\n   case 1\n      print 'one'\n   case 1 to 2\n      print 'also'\n   case else\n      print 'else'\nend case\nprint n\nlocal function bump()\n   n = n + 1\n   return 1\nend\n";
    assert_eq!(out(src), "one\n1\n");
}

#[test]
fn a_subject_case_that_matches_nothing_does_nothing_and_ranges_include_both_ends() {
    assert_eq!(out("begin case 9\n   case 1 to 8\n      print 'in'\nend case\nprint 'done'\n"), "done\n");
    assert_eq!(out("begin case 8\n   case 1 to 8\n      print 'in'\nend case\n"), "in\n");
    assert_eq!(out("begin case 'm'\n   case 'a' to 'f'\n      print 'early'\n   case 'g' to 'z'\n      print 'late'\nend case\n"), "late\n");
}

#[test]
fn the_bare_case_is_unchanged_and_accepts_case_else() {
    let src = "x = 5\nbegin case\n   case x < 3\n      print 'small'\n   case x < 10\n      print 'medium'\n   case else\n      print 'large'\nend case\nx = 50\nbegin case\n   case x < 3\n      print 'small'\n   case 1\n      print 'one'\nend case\n";
    assert_eq!(out(src), "medium\none\n");
    assert_eq!(out("begin case\n   case 0\n      print 'a'\n   case else\n      print 'e'\nend case\n"), "e\n");
}

// ---------------------------------------------------------------- 4. string interpolation

#[test]
fn interpolation_joins_text_and_expressions() {
    assert_eq!(out("n = 3\nprint $'n is {n}'\nprint $\"n+1 is {n + 1}\"\nprint $'{n}{n}'\nprint $'no braces'\nprint $''\n"), "n is 3\nn+1 is 4\n33\nno braces\n\n");
    assert_eq!(out("id = 'A7'\ntotal = 12.5\nprint $'Order {id} total {fmt(total, \"R2#8\")}'\n"), "Order A7 total    12.50\n");
}

#[test]
fn interpolation_doubled_braces_are_literal_braces() {
    assert_eq!(out("x = 1\nprint $'{{x}} is {x}'\nprint $'{{}}'\nprint $'a }} b {{ c'\n"), "{x} is 1\n{}\na } b { c\n");
}

#[test]
fn interpolation_expressions_may_hold_brackets_quotes_and_collections() {
    assert_eq!(out("a = 'one':@fm:'two'\nprint $'second: {a<2>} first char: {a[1,1]}'\nprint $\"it's {'a' : 'b'}\"\n"), "second: two first char: o\nit's ab\n");
    assert_eq!(out("c = collection { name: 'webmv' }\nprint $'name={c{\"name\"}}'\n"), "name=webmv\n");
}

#[test]
fn an_unmatched_brace_in_an_interpolated_string_is_a_compile_error() {
    assert!(has_code("print $'a {n'\n", "B0020"));
    assert!(has_code("print $'a n}'\n", "B0020"));
    assert!(has_code("print $'a {}'\n", "B0021"));
    assert!(has_code("print $'a {1 2}'\n", "B0022"));
    // an undefined variable inside the braces is found like any other, at the right place
    let m = compile_err("n = 1\nprint $'x {nn}'\n");
    assert!(m.iter().any(|e| e.starts_with("B0111")), "{:?}", m);
}

#[test]
fn an_existing_string_is_never_read_as_interpolation() {
    assert_eq!(out("print 'a {b} c'\nprint \"{x}\"\n"), "a {b} c\n{x}\n");
}

// ---------------------------------------------------------------- 5. TRY ... FINALLY

#[test]
fn finally_runs_after_a_normal_exit_a_catch_and_an_uncaught_throw() {
    // normal
    assert_eq!(out("try\n   print 'body'\nfinally\n   print 'finally'\nend try\nprint 'after'\n"), "body\nfinally\nafter\n");
    // caught: the CATCH runs, then FINALLY
    assert_eq!(out("try\n   throw 'boom'\ncatch boom\n   print 'caught'\nfinally\n   print 'finally'\nend try\nprint 'after'\n"), "caught\nfinally\nafter\n");
    // a catch with no name takes what the data and the system answer (names stage 4); a `sys.*` mistake of the program stops the run
    // (after FINALLY) unless a catch names it
    assert_eq!(out("try\n   throw 'boom'\ncatch\n   print 'any'\nfinally\n   print 'fin'\nend try\n"), "any\nfin\n");
    assert_eq!(out("try\n   x = 1 / 0\ncatch 'sys.*' as err\n   print 'any'\nfinally\n   print 'fin'\nend try\n"), "any\nfin\n");
    let r = run("try\n   x = 1 / 0\ncatch\n   print 'any'\nfinally\n   print 'fin'\nend try\n");
    assert_eq!(r.out, "fin\n");
    assert_eq!(r.result.unwrap_err().code, "sys.program.div_zero");
    // uncaught: FINALLY runs, then the error goes on to the outer handler
    let src = "try\n   try\n      throw 'inner.err', 'data1'\n   finally\n      print 'cleanup'\n   end try\ncatch inner.err\n   print 'outer ':@exception:' ':@exception.data\nend\nprint 'after'\n";
    assert_eq!(out(src), "cleanup\nouter inner.err data1\nafter\n");
    // and with nobody to catch it the run stops with that error, after FINALLY
    let r = run("try\n   throw 'nobody'\nfinally\n   print 'cleanup'\nend try\nprint 'not reached'\n");
    assert_eq!(r.out, "cleanup\n");
    assert_eq!(r.result.expect_err("error").code, "nobody");
}

#[test]
fn finally_runs_when_a_catch_throws_and_when_the_catch_does_not_match() {
    assert_eq!(
        out("try\n   try\n      throw 'a'\n   catch a\n      throw 'b'\n   finally\n      print 'fin'\n   end try\ncatch b\n   print 'got b'\nend\n"),
        "fin\ngot b\n"
    );
    assert_eq!(out("try\n   try\n      throw 'x'\n   catch y\n      print 'no'\n   finally\n      print 'fin'\n   end try\ncatch x\n   print 'got x'\nend\n"), "fin\ngot x\n");
}

#[test]
fn finally_runs_on_return_out_of_the_block() {
    let src = "x = f()\nprint 'f gave ':x\nend\nlocal function f()\n   try\n      print 'in try'\n      return 7\n   finally\n      print 'finally'\n   end try\n   print 'not reached'\n   return 0\nend\n";
    assert_eq!(out(src), "in try\nfinally\nf gave 7\n");
    // from a catch body too
    let s2 = "gosub g()\nprint 'back'\nend\nlocal subroutine g()\n   try\n      throw 'e'\n   catch e\n      print 'catch'\n      return\n   finally\n      print 'fin'\n   end try\n   print 'not reached'\nend\n";
    assert_eq!(out(s2), "catch\nfin\nback\n");
    // an external function
    let o = project_out("finret", &[("fx", "function fx(n)\ntry\n   return n * 2\nfinally\n   print 'cleanup ':n\nend try\nend\n")], "deffun fx(a)\nprint fx(21)\n");
    assert_eq!(o, "cleanup 21\n42\n");
}

#[test]
fn finally_runs_on_exit_and_continue_out_of_the_block() {
    let src = "for i = 1 to 4\n   try\n      if i = 2 then continue\n      if i = 4 then exit\n      print 'body ':i\n   finally\n      print 'fin ':i\n   end try\nnext i\nprint 'after ':i\n";
    assert_eq!(out(src), "body 1\nfin 1\nfin 2\nbody 3\nfin 3\nfin 4\nafter 4\n");
    let s2 = "loop\n   try\n      exit\n   finally\n      print 'fin'\n   end try\nrepeat\nprint 'out'\n";
    assert_eq!(out(s2), "fin\nout\n");
}

#[test]
fn finally_blocks_nest_and_run_innermost_first_on_return() {
    let src = "gosub f()\nend\nlocal subroutine f()\n   try\n      try\n         return\n      finally\n         print 'inner'\n      end try\n   finally\n      print 'outer'\n   end try\nend\n";
    assert_eq!(out(src), "inner\nouter\n");
}

#[test]
fn after_a_return_through_finally_no_stale_handler_remains() {
    // the handler stack is clean: a later throw outside any TRY is not swallowed by the abandoned block
    let src = "gosub f()\nthrow 'late'\nend\nlocal subroutine f()\n   try\n      return\n   catch\n      print 'wrong'\n   finally\n      print 'fin'\n   end try\nend\n";
    let r = run(src);
    assert_eq!(r.out, "fin\n");
    assert_eq!(r.result.expect_err("late").code, "late");
}

#[test]
fn a_goto_out_of_try_finally_is_a_compile_error_but_a_plain_try_is_unchanged() {
    assert!(has_code("try\n   goto done\nfinally\n   print 1\nend try\ndone:\nend\n", "B0171"));
    assert_eq!(out("try\n   throw 'x'\ncatch x\n   print 'c'\nend\nprint 'after'\n"), "c\nafter\n", "the old TRY form with END");
    assert_eq!(out("try\n   print 'b'\nend try\n"), "b\n", "END TRY closes it too");
}

// ---------------------------------------------------------------- 6. LOCAL and types

#[test]
fn local_declares_with_initial_values_and_types() {
    let src = "gosub f()\nend\nlocal subroutine f()\n   local a, b = 0, c as integer, d as decimal(2) = 5\n   a = 'x'\n   b += 2\n   c = 7\n   print a:' ':b:' ':c:' ':d\n   return\nend\n";
    assert_eq!(out(src), "x 2 7 5.00\n");
}

#[test]
fn local_names_belong_to_the_routine_and_hide_the_programs_variable() {
    let src = "n = 'main'\ngosub f()\nprint n\nend\nlocal subroutine f()\n   local n = 'inside'\n   print n\n   return\nend\n";
    assert_eq!(out(src), "inside\nmain\n");
}

#[test]
fn a_typed_local_refuses_a_value_of_the_wrong_kind_naming_the_variable_and_the_type() {
    let e = fails("local qty as integer\nqty = 'abc'\n");
    assert_eq!(e.code, "sys.program.datatype.mismatch");
    assert!(e.message.contains("QTY") && e.message.contains("INTEGER"), "{}", e.message);
    let e = fails("local qty as integer = 1\nqty = 2.5\n");
    assert!(e.message.contains("QTY") && e.message.contains("decimals"), "{}", e.message);
    let e = fails("local price as decimal(2)\nprice = 1.234\n");
    assert!(e.message.contains("PRICE") && e.message.contains("2 decimal places"), "{}", e.message);
    let e = fails("local d as date\nd = 20000\n");
    assert!(e.message.contains("D ") && e.message.contains("DATE"), "{}", e.message);
    let e = fails("local ok as boolean\nok = 'yes'\n");
    assert!(e.message.contains("OK") && e.message.contains("BOOLEAN"), "{}", e.message);
    let e = fails("local j as json\nj = 'not json'\n");
    assert!(e.message.contains("JSON"), "{}", e.message);
    let e = fails("local s as string\ns = today()\n");
    assert!(e.message.contains("TEXT"), "{}", e.message);
    // the initial value is checked too
    let e = fails("local n as integer = 'x'\n");
    assert!(e.message.contains("N ") && e.message.contains("INTEGER"));
}

#[test]
fn a_typed_local_accepts_its_own_kind_and_tags_it() {
    let src = "local n as integer = 5.0\nlocal p as decimal(2) = 3\nlocal d as date = '2026-11-23'\nlocal t as time = '10:30'\nlocal b as boolean = true\nlocal s as string = 'hi'\nlocal j as json = '{\"a\":1}'\nprint n:' ':p:' ':d:' ':t:' ':b:' ':s:' ':j\nprint date.add(d, 7)\nq = p + 1\nprint q\n";
    assert_eq!(out(src), "5 3.00 20261123 10300000 1 hi {\"a\":1}\n20261130\n4\n");
    // a typed date behaves like a value read from a date field: arithmetic on it is refused
    let e = fails("local d as date = '2026-11-23'\nx = d + 1\n");
    assert_eq!(e.code, "value.wrong_kind");
}

#[test]
fn an_untyped_local_stays_dynamic() {
    assert_eq!(out("local v = 1\nv = 'text'\nv = 2.5\nprint v\n"), "2.5\n");
}

#[test]
fn typed_parameters_are_checked_when_the_routine_starts() {
    let src = "gosub f(3, '2026-01-02')\ngosub f('x', '2026-01-02')\nend\nlocal subroutine f(n as integer, d as date)\n   print n:' ':d\n   return\nend\n";
    let r = run(src);
    assert_eq!(r.out, "3 20260102\n");
    let e = r.result.expect_err("the second call is refused");
    assert!(e.message.contains("N ") && e.message.contains("INTEGER"), "{}", e.message);
    // a program's own parameters
    let o = project_run("typedparam", &[("tp", "subroutine tp(n as integer)\nprint n\nreturn\nend\n")], "call tp(1)\ncall tp('no')\n");
    assert_eq!(o.1, "1\n");
    assert!(o.0.expect_err("refused").message.contains("INTEGER"));
}

#[test]
fn bad_types_are_compile_errors_and_one_vocabulary_serves_every_signature() {
    assert!(has_code("local x as blob\nx = 1\nprint x\n", "B0168"));
    assert!(has_code("local x as integer(2)\nx = 1\nprint x\n", "B0168"));
    assert!(has_code("local x as number(40)\nx = 1\nprint x\n", "B0168"));
    // the old spellings name the catalog's word
    assert!(message("local x as decimal(2)\nx = 1\nprint x\n", "B0205").contains("NUMBER"));
    assert!(message("local x as string\nx = 1\nprint x\n", "B0205").contains("TEXT"));
    assert!(message("subroutine s(a as list) api\nreturn\nend\n", "B0205").contains("JSON"));
    // the same types on an ordinary routine and on an API subroutine
    assert!(!has_code("subroutine s(a as text, b as number(2), c as datetime)\nreturn\nend\n", "B0163"));
    assert!(!has_code("subroutine s(a as text, b as number(2), c as datetime) api\nreturn\nend\n", "B0163"));
    assert!(has_code("subroutine s(a as blob)\nreturn\nend\n", "B0163"));
    // the API subroutine rules are as they were
    assert!(has_code("subroutine s(a) api\nreturn\nend\n", "B0161"));
}

// ---------------------------------------------------------------- 7. ENUM and CONST

#[test]
fn enum_members_are_numbered_constants_used_as_name_dot_member() {
    let src = "enum status\n   open, paid, shipped = 10, closed\nend enum\nprint status.open:' ':status.paid:' ':status.shipped:' ':status.closed\ns = 10\nif s = status.shipped then print 'shipped'\nbegin case s\n   case status.open\n      print 'o'\n   case status.shipped\n      print 'S'\nend case\n";
    assert_eq!(out(src), "0 1 10 11\nshipped\nS\n");
}

#[test]
fn const_holds_a_constant_expression_and_cannot_be_assigned() {
    assert_eq!(out("const rate = 0.2\nconst title = 'Total: '\nconst twice = rate * 2\nprint title:100 * (1 + rate):' ':twice\n"), "Total: 120 0.4\n");
    let m = message("const k = 1\nk = 2\nprint k\n", "B0170");
    assert!(m.contains("K"), "{}", m);
    assert!(has_code("enum e\n   a\nend enum\ne.a = 3\n", "B0170"));
    assert!(has_code("x = 1\nconst k = x\nprint k\n", "B0166"));
    assert!(has_code("const k = len('abc')\nprint k\n", "B0166"));
    assert!(has_code("enum e\n   a = 'x'\nend enum\n", "B0166"));
    assert!(has_code("const k = 1\nconst k = 2\nprint k\n", "B0166"), "declared twice");
}

#[test]
fn enum_is_compile_time_only_and_keeps_comments() {
    let src = "enum colour\n   * the first\n   red\n   green ;* trailing\n   blue = 5\nend enum\nprint colour.blue\n";
    assert_eq!(out(src), "5\n");
    let f = basic_check::format_source("t.bas", src).unwrap();
    // (the formatter writes the current comment form, `//`: names row 239)
    assert!(f.contains("// the first") && f.contains("end enum"), "{}", f);
}

// ---------------------------------------------------------------- 8. the library functions

#[test]
fn split_and_join_work_on_lists() {
    assert_eq!(out("l = split('a,b,,c', ',')\nprint count(l):' ':l\nprint join(l, '-')\nprint join(split('x', ','), '+')\n"), "4 [\"a\",\"b\",\"\",\"c\"]\na-b--c\nx\n");
    assert_eq!(out("print join(split('a::b::c', '::'), '|')\n"), "a|b|c\n");
    // a dynamic array joins too
    assert_eq!(out("print join('p':@fm:'q':@fm:'r', ', ')\n"), "p, q, r\n");
    // an empty separator is refused
    assert!(fails("x = split('abc', '')\n").message.contains("separator"));
    // characters, not bytes
    assert_eq!(out("l = split('caf\u{e9}\u{4e2d}x\u{4e2d}y', '\u{4e2d}')\nprint l<1>\n".replace("l<1>", "l[1]").as_str()), "caf\u{e9}\n");
}

#[test]
fn starts_with_ends_with_and_replace_count_characters_and_are_case_sensitive() {
    assert_eq!(out("print starts.with('Z\u{fc}rich', 'Z\u{fc}')\nprint starts.with('abc', 'B')\nprint ends.with('Z\u{fc}rich', 'ich')\nprint ends.with('abc', '')\nprint starts.with('', 'a')\n"), "1\n0\n1\n1\n0\n");
    assert_eq!(out("print replace('banana', 'an', 'AN')\nprint replace('Z\u{fc}rich Z\u{fc}', '\u{fc}', 'ue')\nprint replace('abc', 'x', 'y')\n"), "bANANa\nZuerich Zue\nabc\n");
    // the five-argument REPLACE of a dynamic array is as it was
    assert_eq!(out("a = 'one':@fm:'two'\nprint oconv(replace(a, 2, 0, 0, 'TWO'), 'MCU')\n"), "ONE\u{1d}TWO\n".replace('\u{1d}', "\u{1d}"));
}

#[test]
fn min_max_clamp_coalesce_use_exact_decimals() {
    assert_eq!(out("print min(3, 1.5)\nprint max(3, 1.5)\nprint min(4, 9, 2.25, 7)\nprint max(-1, -1.50)\nprint max(0.1 + 0.2, 0.3)\n"), "1.5\n3\n2.25\n-1\n0.3\n");
    assert_eq!(out("print clamp(15, 0, 10)\nprint clamp(-2.5, 0, 10)\nprint clamp(7.25, 0, 10)\n"), "10\n0\n7.25\n");
    assert!(fails("x = clamp(1, 5, 2)\n").message.contains("lower limit"));
    assert_eq!(fails("x = max('a', 1)\n").code, "value.not_number");
    assert_eq!(out("a = ''\nb = 'x'\nprint coalesce(a, b, 'z')\nprint coalesce(a, '', '')\nprint coalesce('first', b)\n"), "x\n\nfirst\n");
}

#[test]
fn date_functions_year_month_day_weekday_add_months_and_format() {
    assert_eq!(out("d = '2026-11-23'\nprint year(d):' ':month(d):' ':day(d):' ':weekday(d)\nprint weekday('2026-11-22'):weekday('2026-11-28'):weekday('1967-12-31')\n"), "2026 11 23 1\n767\n", "a Monday, then Sunday, Saturday and the Sunday of day 0");
    assert_eq!(out("print add.months('2026-01-31', 1)\nprint add.months('2026-11-23', 3)\nprint add.months('2026-03-31', -1)\nprint add.months('2026-11-23', 12)\n"), "20260228\n20270223\n20260228\n20271123\n");
    assert_eq!(
        // (`date_format` is refused since names stage 2 part B, row 104: `format` writes the same patterns, and a single `d` is the day too)
        out("d = '2026-11-23'\nprint format(d, 'DD/MM/YYYY')\nprint format(d, 'dddd, mmmm d yyyy')\nprint format(d, 'ddd mmm dd yy')\nprint format(d, 'yyyy-mm-dd')\n"),
        "23/11/2026\nMonday, November 23 2026\nMon Nov 23 26\n2026-11-23\n"
    );
    assert!(compile_err("x = date_format('2026-11-23', 'yyyy')\n").iter().any(|m| m.starts_with("B0261") && m.contains("format")));
    // a day number is not a date: loud, as everywhere else
    assert_eq!(fails("x = year(20000)\n").code, "value.not_date");
    // the result of ADD.MONTHS is a date: arithmetic on it is refused
    assert_eq!(fails("x = add.months('2026-01-01', 1) + 1\n").code, "value.wrong_kind");
}

// ---------------------------------------------------------------- 9. FOR EACH key, value; named loop exits

#[test]
fn for_each_key_value_walks_a_collection_and_a_list() {
    let src = "c = collection { name: 'webmv', size: 3, ok: true, tags: ['a', 'b'] }\nfor each k, v in c\n   print k:'=':v\nnext k\nfor each i, item in ['x', 'y']\n   print i:'.':item\nnext i\n";
    assert_eq!(out(src), "name=webmv\nsize=3\nok=1\ntags=[\"a\",\"b\"]\n1.x\n2.y\n");
    // an empty collection does not run the body
    assert_eq!(out("for each k, v in collection()\n   print 'never'\nnext k\nprint 'done'\n"), "done\n");
    // the single-variable form is as it was
    assert_eq!(out("for each w in 'a':@fm:'b'\n   print w\nnext w\n"), "a\nb\n");
}

#[test]
fn for_each_key_value_needs_a_collection() {
    let e = fails("for each k, v in 'text'\nnext k\n");
    assert_eq!(e.code, "sys.collection.not_a_collection");
    assert!(has_code("x = collection()\nfor each a, b, c in x\nnext a\n", "B0173"));
}

#[test]
fn exit_for_exit_loop_and_continue_for_name_the_loop() {
    let src = "for i = 1 to 3\n   loop\n      print 'i=':i\n      if i = 2 then exit for\n      exit loop\n   repeat\nnext i\nprint 'done ':i\n";
    assert_eq!(out(src), "i=1\ni=2\ndone 2\n");
    let s2 = "for i = 1 to 3\n   for j = 1 to 3\n      if j = 2 then continue for\n      if i = 2 then continue for i\n      print i:j\n   next j\nnext i\n";
    assert_eq!(out(s2), "11\n13\n31\n33\n");
    let s3 = "for i = 1 to 3\n   for j = 1 to 3\n      if j = 2 then exit for i\n      print i:j\n   next j\nnext i\nprint 'end'\n";
    assert_eq!(out(s3), "11\nend\n");
    let s4 = "for each w in 'a':@fm:'b':@fm:'c'\n   loop\n      if w = 'b' then exit for\n      exit loop\n   repeat\n   print w\nnext w\n";
    assert_eq!(out(s4), "a\n");
}

#[test]
fn exit_for_outside_a_for_is_a_compile_error_and_plain_exit_is_as_before() {
    assert!(has_code("exit for\n", "B0172"));
    assert!(has_code("loop\n   exit for\nrepeat\n", "B0172"));
    assert!(has_code("for i = 1 to 2\n   exit loop\nnext i\n", "B0172"));
    assert!(has_code("for i = 1 to 2\n   exit for j\nnext i\n", "B0172"));
    assert_eq!(out("for i = 1 to 5\n   if i = 3 then exit\n   print i\nnext i\n"), "1\n2\n");
}

// ---------------------------------------------------------------- 10. collection and list literals

#[test]
fn a_collection_literal_is_json_and_round_trips() {
    let src = "cfg = collection { name: 'webmv', tags: ['a', 'b'], size: 3, on: true, ratio: 1.50, nothing: collection {}, 'Odd Key': 'x' }\nprint cfg\nback = jparse(cfg)\nprint back = cfg\nprint jparse('{ \"b\": [1, 2.50], \"a\": null }')\n";
    let o = out(src);
    let lines: Vec<&str> = o.lines().collect();
    assert_eq!(lines[0], "{\"name\":\"webmv\",\"tags\":[\"a\",\"b\"],\"size\":3,\"on\":true,\"ratio\":1.5,\"nothing\":{},\"Odd Key\":\"x\"}");
    assert_eq!(lines[1], "1");
    assert_eq!(lines[2], "{\"b\":[1,2.50],\"a\":null}");
}

#[test]
fn a_quoted_number_stays_text_and_a_bare_one_is_a_number() {
    assert_eq!(out("print collection { a: '3', b: 3, c: 'x' }\nprint ['1', 1, false, 'z']\nprint list('1', 1, true, list(1))\n"), "{\"a\":\"3\",\"b\":3,\"c\":\"x\"}\n[\"1\",1,false,\"z\"]\n[\"1\",1,true,[1]]\n");
}

#[test]
fn collection_elements_are_read_and_set_with_braces_and_checked_with_has_keys_count() {
    let src = "cfg = collection { name: 'webmv', size: 3, tags: ['a', 'b'] }\nprint cfg{'size'}\ncfg{'size'} = cfg{'size'} + 1\nprint cfg{'size'}\ncfg{'extra'} = 'new'\nprint keys(cfg)\nprint count(cfg):' ':has(cfg, 'name'):' ':has(cfg, 'nope')\nprint cfg{'tags'}[2]\ncfg{'tags'}[1] = 'A'\nprint cfg{'tags'}\ncfg{'tags'}[3] = 'c'\nprint count(cfg{'tags'})\n";
    let o = out(src);
    assert_eq!(o, "3\n4\nname\u{1d}size\u{1d}tags\u{1d}extra\n4 1 0\nb\n[\"A\",\"b\"]\n3\n");
}

#[test]
fn add_appends_to_a_list_and_count_has_keys_work_on_lists() {
    // (a position in a list is `l[3]`, written for a name that holds only lists: `l = []`; the old `list()` is read as the old language says)
    let src = "l = []\nadd l, 'a'\nadd l, 2\nadd l, { k: 1 }\nprint l\nprint count(l):' ':has(l, 2):' ':has(l, 4):' ':keys(l)\nprint l[3]{'k'}\n";
    assert_eq!(out(src), "[\"a\",2,{\"k\":1}]\n3 1 0 1\u{1d}2\u{1d}3\n1\n");
    assert!(fails("c = collection()\nadd c, 1\n").code.contains("not_a_collection"));
}

#[test]
fn reading_a_missing_element_or_using_text_as_a_collection_is_a_loud_error() {
    assert_eq!(fails("c = collection { a: 1 }\nx = c{'b'}\n").code, "collection.no_element");
    assert_eq!(fails("x = 'plain'\ny = x{'b'}\n").code, "sys.collection.not_a_collection");
    // (batch 2c: count of a text is the number of its elements, here one; count(x, mark) names the mark)
    assert_eq!(out("print count('plain')\n"), "1\n");
    assert_eq!(fails("c = collection { a: 1, a: 2 }\n").code, "sys.collection.duplicate_key");
    assert_eq!(fails("c = collection { a: 1 }\nx = c + 1\n").code, "value.wrong_kind");
    // (`jparse(t)` is `parse(t, 'json')` now, B0252, and `parse` gives an Invalid value for text that is no JSON instead of stopping)
    assert_eq!(out("x = parse('{bad', 'json')\nprint (x is invalid)\n"), "1\n");
    // COUNT of two arguments is the old COUNT(text, part)
    assert_eq!(out("print count('banana', 'an')\n"), "2\n");
}

#[test]
fn a_collection_literal_read_back_through_a_typed_json_local() {
    let src = "local c as json = collection { a: [1, 2] }\nc{'a'}[2] = 5\nprint c\nlocal d as json = '[1, 2 ]'\nprint d\n";
    assert_eq!(out(src), "{\"a\":[1,5]}\n[1,2]\n");
}

#[test]
fn a_variable_named_collection_keeps_its_element_syntax() {
    // only `collection {` followed by `key:` or `}` is a literal; an element read of a variable of that name is as it was
    let ds = basic_check::check_source("t.bas", "collection = 1\nprint collection{'a'}\n", &basic_check::Options::default());
    assert!(!ds.iter().any(|d| d.code == "B0003" || d.code == "B0004"), "{:?}", ds.iter().map(|d| d.text()).collect::<Vec<_>>());
}

// ---------------------------------------------------------------- the old programs are not touched

#[test]
fn names_that_became_statements_are_still_variables_when_assigned() {
    // names stage 1 row 76: the words of statements (local, const, enum, add ...) are reserved program names now, each a compile
    // error naming the word; the words that are not on that list stay variables
    for w in ["local", "const", "enum", "add"] {
        assert!(compile_err(&format!("{} = 1\nprint {}\n", w, w)).iter().any(|m| m.starts_with("B0229") && m.contains(w)), "{}", w);
    }
    assert_eq!(out("finally = 5\nstatus = 1\ndata = 2\nprint finally + status + data\n"), "8\n");
    assert_eq!(out("try\n   finally = 1\n   print finally\ncatch\n   print 'no'\nend\n"), "1\n");
}

#[test]
fn the_new_words_are_not_reserved_as_function_names_of_the_program() {
    // a routine may not take the name of a built-in function (names stage 4, row 173): the old "own function of the same name wins" is
    // refused naming the function, and a function of the new words' spelling that is no built-in is fine
    assert!(compile_err("print max(1, 2)\nfunction max(a, b)\n   return 'mine'\nend function\n").iter().any(|m| m.starts_with("B0247") && m.to_ascii_lowercase().contains("max")));
    assert_eq!(out("print every_one(1, 2)\nfunction every_one(a, b)\n   return 'mine'\nend function\n"), "mine\n");
}

// ---------------------------------------------------------------- functions, typed stores, the whole batch together

#[test]
fn local_and_external_functions_take_defaults_and_named_arguments() {
    let src = "print area(3)\nprint area(3, h = 5)\nprint area(w = 2, h = 4)\nend\nlocal function area(w, h = 10)\n   return w * h\nend\n";
    assert_eq!(out(src), "30\n15\n8\n");
    let o = project_out("extfn", &[("vol", "function vol(w, h = 2, d = 3)\nreturn w * h * d\nend\n")], "deffun vol(a, b, c)\nprint vol(1)\nprint vol(1, d = 10)\nprint vol(2, 3, 4)\n");
    assert_eq!(o, "6\n20\n24\n");
}

#[test]
fn a_typed_variable_is_checked_on_compound_assignment_and_loop_stores() {
    let e = fails("local n as integer = 1\nn += 0.5\n");
    assert!(e.message.contains("N ") && e.message.contains("INTEGER"), "{}", e.message);
    // a decimal variable keeps its places through arithmetic that fits
    assert_eq!(out("local p as decimal(2) = 1\np += 0.25\nprint p\n"), "1.25\n");
    assert!(fails("local p as decimal(2) = 1\np *= 0.001\n").message.contains("2 decimal places"));
}

#[test]
fn the_whole_batch_in_one_program() {
    let src = r#"const rate = 0.2
enum status
   open, paid = 5
end enum
local n as integer = 3, label = 'x'
local tags = [1, 2], cfg = collection { name: 'webmv', tags: tags }
add tags, 3
begin case n
   case 1 to 4, 7
      print $'low {n}'
   case else
      print 'other'
end case
for each k, v in cfg
   if k = 'tags' then continue for
   print $'{k}={v}'
next k
try
   print join(split('a,b', ','), '+')
catch
   print 'oops'
finally
   print join(tags, '+')
end try
print min(n, 2):max(n, 1):clamp(n, 0, 2):coalesce('', label, 'z'):year('2026-11-23'):status.paid
gosub ship('A1', insured = true)
end
local subroutine ship(id, speed = 'STANDARD', insured = false)
   print id:' ':speed:' ':insured
   return
end
"#;
    assert_eq!(out(src), "low 3\nname=webmv\na+b\n1+2+3\n232x20265\nA1 STANDARD 1\n");
}
