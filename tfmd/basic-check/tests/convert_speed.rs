// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! The converter's speed (stage 4, fix round 2) and `byref` on the whole-file header forms.  The programs are made up here:
//! many routines, many variables, a dotted name written in a thousand places.  `convert_source` must take a few whole-program
//! checks however long the program is (the work is the passes plus the refused rewrites, never one check per rewrite), and a
//! 3,000-line program must convert in well under a second (the timing test runs in release builds only).

use basic_check::convert::{check_runs, convert_source, reset_check_runs};
use basic_check::Options;

/// An old program: `n` GOSUB blocks, `n` local subroutines that assign a parameter, `n` variables, `n` catch blocks.
fn routines_program(n: usize) -> String {
    let mut s = String::from("total = 0\ncount = 0\n");
    for i in 0..n {
        s.push_str(&format!("v{i} = {i}\ncall plus{i}(total, v{i})\ngosub blk{i}\nprint total : ' ' : v{i}\n"));
        s.push_str(&format!("try\n   throw 'shop.x{i}', 'd'\ncatch shop.x{i}\n   print @exception : ' ' : @exception.data\nend\n"));
    }
    s.push_str("end\n");
    for i in 0..n {
        s.push_str(&format!("local subroutine plus{i}(a, k)\n   a += k\n   count += 1\n   return\nend\n"));
        s.push_str(&format!("blk{i}:\n   total = total + v{i} + count\n   return\n"));
    }
    s
}

/// An old program that writes one dotted name in `3 * n` places (every one of them has the same rename to make).
fn dotted_program(n: usize) -> String {
    let mut s = String::from("gtotal.cost = 0\n");
    for i in 0..n {
        s.push_str(&format!("x{i} = {i} + gtotal.cost\ngtotal.cost = gtotal.cost + x{i}\nif x{i} > 3 then print 'a' : gtotal.cost\n"));
    }
    s.push_str("end\n");
    s
}

fn runs_for(src: &str) -> usize {
    reset_check_runs();
    let _ = convert_source("t.bas", src, &Options::default(), None);
    check_runs()
}

#[test]
fn the_converter_runs_a_few_checks_however_many_routines_there_are() {
    let small = runs_for(&routines_program(15));
    let big = runs_for(&routines_program(60));
    assert!(small <= 12, "a small program took {} whole checks", small);
    assert!(big <= 12, "a program four times as long took {} whole checks", big);
    assert!(big <= small + 2, "the checks grow with the program: {} then {}", small, big);
}

#[test]
fn the_converter_runs_a_few_checks_however_many_places_a_dotted_name_is_written() {
    let small = runs_for(&dotted_program(40));
    let big = runs_for(&dotted_program(160));
    assert!(small <= 8, "a small program took {} whole checks", small);
    assert!(big <= small + 2, "the checks grow with the program: {} then {}", small, big);
}

#[test]
fn the_converted_routines_program_is_right() {
    let r = convert_source("t.bas", &routines_program(12), &Options::default(), None);
    assert!(!r.text.contains("local subroutine"), "{}", r.text);
    assert!(r.text.contains("subroutine plus7(byref a, k)"), "{}", r.text);
    assert!(r.text.contains("catch 'shop.x3' as err"), "{}", r.text);
    assert!(r.text.contains("print err.code : ' ' : err.message"), "{}", r.text);
    // the catch's err.code is a member, not a dotted name for a person to rename
    assert!(!r.reports.iter().any(|x| x.code == "B0207"), "{:?}", r.reports);
}

#[test]
fn the_converted_dotted_program_renames_every_place() {
    let r = convert_source("t.bas", &dotted_program(30), &Options::default(), None);
    assert!(!r.text.contains("gtotal.cost"), "{}", r.text);
    assert_eq!(r.text.matches("gtotal_cost").count(), 1 + 30 * 4, "{}", r.text);
    // one rename, listed once
    assert_eq!(r.edits.iter().filter(|e| e.code == "B0207").count(), 1, "{:?}", r.edits);
}

/// Release builds only: about 3,000 lines, many routines and variables, well under a second (before the fix: 20 seconds and more).
#[cfg(not(debug_assertions))]
#[test]
fn a_program_of_three_thousand_lines_converts_in_well_under_a_second() {
    for (name, src) in [("routines", routines_program(180)), ("dotted", dotted_program(1000))] {
        assert!(src.lines().count() >= 2900, "{}: {} lines", name, src.lines().count());
        let t = std::time::Instant::now();
        let r = convert_source("t.bas", &src, &Options::default(), None);
        let took = t.elapsed();
        assert!(took.as_secs_f64() < 2.0, "{}: {:?} for {} lines", name, took, src.lines().count());
        assert!(r.text.len() > src.len() / 2);
    }
}

// ---------------------------------------------------------------- decision 1: `byref` on the whole-file header forms

fn convert(src: &str) -> String {
    convert_source("t.bas", src, &Options::default(), None).text
}

#[test]
fn a_whole_file_function_gets_byref_like_a_subroutine() {
    // DF-49 R10 (reverses DF-45 U7 / C3): a function takes `byref`, so B0254 is rewritten for it, and a written `byval` stays
    let r = convert_source("t.bas", "function f(a, b)\n   b = a + 1\n   return a\nend\n", &Options::default(), None);
    assert!(r.text.starts_with("function f(a, byref b)\n"), "{}", r.text);
    let r = convert_source("t.bas", "function f(byval a, byval b)\n   b = a + 1\n   return a\nend\n", &Options::default(), None);
    assert!(r.text.starts_with("function f(byval a, byval b)\n"), "{}", r.text);
}

#[test]
fn a_whole_file_function_that_assigns_nothing_gets_no_byref() {
    let t = convert("function f(a, b)\n   return a + b\nend\n");
    assert!(!t.contains("byref"), "{}", t);
}

#[test]
fn only_the_assigned_parameter_gets_byref_even_when_it_is_the_first() {
    let t = convert("subroutine f(a, b)\n   a = b + 1\n   return\nend\n");
    assert!(t.starts_with("subroutine f(byref a, b)\n"), "{}", t);
}

#[test]
fn a_whole_file_subroutine_gets_byref_on_the_parameters_it_assigns() {
    let t = convert("subroutine g(a, b, c)\n   b = a\n   c = a\n   return\nend\n");
    assert!(t.starts_with("subroutine g(a, byref b, byref c)\n"), "{}", t);
    let t = convert("subroutine g(a, b)\n   print a + b\n   return\nend\n");
    assert!(!t.contains("byref"), "{}", t);
}

/// A rewrite the program refuses on one pass and takes on a later one, once other rewrites have changed it (fix round 3): the
/// converter must not remember a refusal across passes.  Here the block `L0` is refused until the rewrites around it have landed.
#[test]
fn a_rewrite_refused_in_one_pass_is_made_in_a_later_pass_once_others_have_landed() {
    let src = "if x = 1 then\n  gosub L0\nend\nx = 1\nif x = 2 then\n  print 1\nend else\n  print 2\nend\ngosub L0\nif x = 2 then\n  print 1\nend else\n  print 2\nend\nend\nL0:\n  x = x + 1\n  y = 'a' + x\n  if x then\n  x = 2\nend\n  \nL1:\n  print x\n  if x then\n  x = 2\nend\n  return\nL2:\n  gosub L0\n  print x\n  return\n";
    let r = convert_source("t.bas", src, &Options::default(), None);
    assert!(r.reports.is_empty(), "left for a person: {:?}\n{}", r.reports, r.text);
    assert!(!r.text.to_lowercase().contains("gosub"), "{}", r.text);
}

#[test]
fn the_header_form_with_dotted_parameter_names_gets_byref_and_the_underscore_names() {
    let t = convert("subroutine !getlistv(name, list.var, count)\n   list.var = ''\n   count = 0\n   return\nend\n");
    assert!(t.contains("(name, byref list_var, byref count)"), "{}", t);
    // (a function of the same header gets the underscore names and `byref` too: DF-49 R10)
    let t = convert("function !getlistv(name, list.var, count)\n   list.var = ''\n   count = 0\n   return name\nend\n");
    assert!(t.contains("(name, byref list_var, byref count)"), "{}", t);
}
