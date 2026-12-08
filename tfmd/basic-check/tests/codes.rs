// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Every diagnostic and lint code has a positive and a negative example (the code table's own),
//! plus the cases that need files, a catalog or a project.

use basic_check::codes::{all_codes, CHECK_CODES, LINT_CODES};
use basic_check::*;
use basic_syntax::codes::{Severity, SYNTAX_CODES};
use std::path::PathBuf;

fn has(ds: &[Diagnostic], code: &str) -> bool {
    ds.iter().any(|d| d.code == code)
}

fn codes_of(ds: &[Diagnostic]) -> Vec<&'static str> {
    ds.iter().map(|d| d.code).collect()
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("tfmd-basic-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn every_syntax_code_has_positive_and_negative_example() {
    // the example of `basic.too_deep` is a program nested 256 levels deep: more stack than a test thread has in a debug build
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            for c in SYNTAX_CODES {
                let bad = check_source("t.bas", c.bad, &Options::default());
                assert!(has(&bad, c.code), "{} not produced by its example {:?}: {:?}", c.code, c.bad, codes_of(&bad));
                let good = check_source("t.bas", c.good, &Options::default());
                assert!(!has(&good, c.code), "{} produced by its corrected example {:?}", c.code, c.good);
            }
        })
        .unwrap()
        .join()
        .expect("every syntax code has its examples");
}

#[test]
fn every_check_code_has_positive_and_negative_example() {
    for c in CHECK_CODES {
        if c.bad.is_empty() {
            continue; // needs files or a catalog: tested below
        }
        if c.stage == basic_syntax::codes::Stage::Compile {
            continue; // reported by the compiler only (DF-31): basic-compile's registry test runs its examples through `compile`
        }
        let bad = check_source("t.bas", c.bad, &Options::default());
        assert!(has(&bad, c.code), "{} not produced by its example {:?}: {:?}", c.code, c.bad, codes_of(&bad));
        let good = check_source("t.bas", c.good, &Options::default());
        assert!(!has(&good, c.code), "{} produced by its corrected example {:?}: {:?}", c.code, c.good, codes_of(&good));
        let sev = bad.iter().find(|d| d.code == c.code).unwrap().severity;
        assert_eq!(sev, c.severity, "{} severity", c.code);
    }
}

#[test]
fn every_lint_code_has_positive_and_negative_example() {
    for c in LINT_CODES {
        let bad = lint_source("t.bas", c.bad, &Options::default());
        assert!(has(&bad, c.code), "{} not produced by its example {:?}: {:?}", c.code, c.bad, codes_of(&bad));
        let good = lint_source("t.bas", c.good, &Options::default());
        assert!(!has(&good, c.code), "{} produced by its corrected example {:?}: {:?}", c.code, c.good, codes_of(&good));
        assert!(bad.iter().find(|d| d.code == c.code).unwrap().severity == Severity::Lint);
    }
}

#[test]
fn the_design_section_12_codes_exist() {
    // mixed AND/OR, ** chains, substring assignment, array-times-scalar, day-number arithmetic, MD / D,
    // bare READNEXT, COMMON lifetimes, DATA, <name> forms, EXECUTE text, OS / sockets, objects, section 11
    let want = [
        "B2001", "B2002", "B2003", "B2004", "B2005", "B2006", "B2007", "B2008", "B2009", "B2011", "B2012", "B2013", "B2014", "B2015", "B2016", "B2017", "B2018", "B2020", "B2021",
        "B2022",
    ];
    for w in want {
        assert!(LINT_CODES.iter().any(|c| c.code == w), "{} missing", w);
    }
    // codes are unique and documented
    let all = all_codes();
    for (i, c) in all.iter().enumerate() {
        assert!(!c.explanation.is_empty() && !c.title.is_empty());
        assert!(all.iter().skip(i + 1).all(|d| d.code != c.code), "duplicate {}", c.code);
    }
}

#[test]
fn removed_features_name_their_replacement() {
    let ds = check_source("t.bas", "$execute 'ls'\n$nocase.strings\n$mode uv.locate\nx = ttyget()\nprint @(-23)\ny = system(18)\ndebug\n", &Options::default());
    for c in ["B0101", "B0102", "B0103", "B0104", "B0105", "B0106", "B0107"] {
        assert!(has(&ds, c), "{} missing: {:?}", c, codes_of(&ds));
    }
    let d = ds.iter().find(|d| d.code == "B0106").unwrap();
    assert!(d.message.contains("@userno"), "{}", d.message);
}

#[test]
fn non_ascii_identifiers_are_errors_but_strings_are_not() {
    let ds = check_source("t.bas", "caf\u{e9} = 1\nprint 'caf\u{e9}'\nprint caf\u{e9}\n", &Options::default());
    assert_eq!(ds.iter().filter(|d| d.code == "B0110").count(), 2);
    let ds = check_source("t.bas", "name = 'Jos\u{e9} \u{4e2d}\u{6587}'\nprint name\nend\n", &Options::default());
    assert!(!has(&ds, "B0110"));
}

#[test]
fn read_never_assigned_has_did_you_mean_and_a_fix() {
    // (names stage 1: a dot is a member now, so the example is a plain name; a dotted one is B0207, see names_stage1.rs)
    let src = "customer_total = 5\nprint customer_totl\nend\n";
    let ds = check_source("t.bas", src, &Options::default());
    let d = ds.iter().find(|d| d.code == "B0111").expect("B0111");
    assert!(d.message.contains("did you mean CUSTOMER_TOTAL"), "{}", d.message);
    let (fixed, n) = apply_fixes(src, std::slice::from_ref(d));
    assert_eq!(n, 1);
    assert!(fixed.contains("print customer_total\n"));
    // no near name: no suggestion
    let ds = check_source("t.bas", "print zzzzzz\nend\n", &Options::default());
    let d = ds.iter().find(|d| d.code == "B0111").unwrap();
    assert!(d.fix.is_none());
    // assigned later in the program counts (flat scope, like SD)
    assert!(!has(&check_source("t.bas", "print a\na = 1\nend\n", &Options::default()), "B0111"));
    // for variables, reads targets, common, dim and parameters are all assignments
    let src = "subroutine s(p, q)\ndim m(5)\ncommon /c/ z session\nfor i = 1 to 3\n   m(i) = i + p + q + z\nnext i\nreadnext id from 1 else null\nopen 'f' to f else null\nread r from f, id else null\nprint r, m(1)\nreturn\nend\n";
    let ds = check_source("t.bas", src, &Options::default());
    assert!(!has(&ds, "B0111"), "{:?}", ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
}

#[test]
fn screen_keywords_are_not_variables() {
    let ds = check_source("t.bas", "screen msgbox 'hello' returning r else null\nprint r\nend\n", &Options::default());
    assert!(!has(&ds, "B0111"), "{:?}", ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    // `$dict` never compiled: the checker says so (B0145, DF-31) and the name in braces is not reported as unassigned
    let ds = check_source("t.bas", "$dict orders\nprint {total}\nend\n", &Options::default());
    assert!(!has(&ds, "B0111") && has(&ds, "B0145"), "{:?}", codes_of(&ds));
}

#[test]
fn assigned_but_never_read_is_a_warning() {
    let ds = check_source("t.bas", "x = 1\ny = 2\nprint y\nend\n", &Options::default());
    let w: Vec<_> = ds.iter().filter(|d| d.code == "B0150").collect();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].severity, Severity::Warning);
    assert!(w[0].message.starts_with("X "));
}

#[test]
fn includes_resolve_from_the_project() {
    let dir = tmp("includes");
    std::fs::create_dir_all(dir.join("syscom")).unwrap();
    std::fs::write(dir.join("syscom").join("keys.h"), "$define fl$open 1\nequate k.up to 5\ninc.var = 7\ncommon /shared/ sh.a session\n").unwrap();
    std::fs::write(dir.join("main.bas"), "$include syscom keys.h\nprint fl$open, k.up, inc.var, sh.a\nend\n").unwrap();
    let opts = Options { project: Project::new(Some(dir.clone())), ..Default::default() };
    let src = std::fs::read_to_string(dir.join("main.bas")).unwrap();
    let ds = check_source(&dir.join("main.bas").to_string_lossy(), &src, &opts);
    assert!(!has(&ds, "B0111"), "{:?}", ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    assert!(!has(&ds, "B0116"));
    // without the project the include is missing: B0116, and B0111 is suppressed rather than guessing
    let ds = check_source("main.bas", &src, &Options::default());
    assert!(has(&ds, "B0116"));
    assert!(!has(&ds, "B0111"));
    // a circular include
    std::fs::write(dir.join("a.h"), "$include b.h\n").unwrap();
    std::fs::write(dir.join("b.h"), "$include a.h\n").unwrap();
    std::fs::write(dir.join("c.bas"), "$include a.h\nend\n").unwrap();
    let ds = check_source(&dir.join("c.bas").to_string_lossy(), "$include a.h\nend\n", &opts);
    assert!(has(&ds, "B0119"), "{:?}", codes_of(&ds));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn labels_are_checked_per_scope() {
    let ds = check_source("t.bas", "goto done\ndone:\n   null\n   gosub tally(1)\nstop\nlocal subroutine tally(a)\n   goto done\n   print a\n   return\nend\nend\n", &Options::default());
    // `done` is not visible inside the local subroutine: its labels are its own
    let b: Vec<_> = ds.iter().filter(|d| d.code == "B0113").collect();
    assert_eq!(b.len(), 1, "{:?}", ds.iter().map(|d| (d.code, d.line)).collect::<Vec<_>>());
    assert_eq!(b[0].line, 7);
    // reported at the reference, with line and column
    assert!(b[0].col >= 1);
}

#[test]
fn catalog_references_are_checked_when_a_catalog_is_given() {
    let cat = Catalog::default().with_file("orders", &["order.date", "total"]);
    let opts = Options { catalog: Some(cat), ..Default::default() };
    let ok = check_source("t.bas", "rec = 'x'\nprint rec<orders::total>\nend\n", &opts);
    assert!(!has(&ok, "B0140"));
    let bad_field = check_source("t.bas", "rec = 'x'\nprint rec<orders::totl>\nend\n", &opts);
    assert!(has(&bad_field, "B0140"));
    let bad_file = check_source("t.bas", "rec = 'x'\nprint rec<order::total>\nend\n", &opts);
    assert!(has(&bad_file, "B0140"));
    // without a catalog nothing is claimed
    assert!(!has(&check_source("t.bas", "rec = 'x'\nprint rec<order::total>\nend\n", &Options::default()), "B0140"));
}

#[test]
fn b0152_is_retired_and_never_fires() {
    // DF-42 (R2): arguments go by value, so an expression passed to a plain parameter the callee assigns is clean (C11: no diagnostic at all)
    let dir = tmp("b0152");
    std::fs::write(dir.join("sub1.bas"), "subroutine sub1(a, b)\n   b = a + 1\n   return\nend\n").unwrap();
    std::fs::write(dir.join("bump3.bas"), "subroutine bump3(n)\n   n = n + 1\nend subroutine\n").unwrap();
    let src = "x = 1\ny = 0\ncall sub1(x, y)\ncall sub1(x + 1, y)\ncall sub1(x, (y))\nprint y\nend\n";
    let opts = Options { project: Project::new(Some(dir.clone())), ..Default::default() };
    let ds = check_source(&dir.join("m.bas").to_string_lossy(), src, &opts);
    assert!(!ds.iter().any(|d| d.code == "B0152"), "{:?}", ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    let clean = check_source(&dir.join("m2.bas").to_string_lossy(), "x = 1\ncall bump3(x + 1)\nprint x\n", &opts);
    assert!(clean.is_empty(), "{:?}", clean.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    let ex = basic_check::codes::explain_retired("B0152").expect("B0152 is retired");
    assert!(ex.contains("retired") && ex.contains("B0165") && ex.contains("B0254"), "{}", ex);
    assert!(basic_check::codes::lookup("B0152").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b0254_counts_pass_on_for_control_and_field_and_never_writes_byref_for_a_function() {
    let opts = Options::default();
    // U6: handed on to a byref parameter of a routine of the same file
    let pass = "subroutine pass(n)\n   call inner(n)\n   return\nend\n\nsubroutine inner(byref q)\n   q = q + 1\nend subroutine\n";
    let ds = check_source("pass.bas", pass, &opts);
    let b: Vec<_> = ds.iter().filter(|d| d.code == "B0254").collect();
    assert_eq!(b.len(), 1, "{:?}", codes_of(&ds));
    assert_eq!(b[0].fix.as_ref().map(|f| f.edits.len()), Some(1));
    // a `for` control variable and a field assignment count, one B0254 with one edit per parameter (C10)
    let forv = "subroutine forv(i, k)\n   for i = 1 to 3\n      print i\n   next i\n   k<2> = 'x'\n   return\nend\n";
    let ds = check_source("forv.bas", forv, &opts);
    let b: Vec<_> = ds.iter().filter(|d| d.code == "B0254").collect();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].fix.as_ref().map(|f| f.edits.len()), Some(2));
    // DF-49 R10 (reverses U7 / C3): a whole-file function takes `byref` like a subroutine - the same words, the same fix edit
    let func = "function twice(n)\n   n = n * 2\n   return n\nend\n";
    let ds = check_source("twice.bas", func, &opts);
    let b: Vec<_> = ds.iter().filter(|d| d.code == "B0254").collect();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].fix.as_ref().map(|f| f.edits.len()), Some(1));
    assert!(b[0].message.contains("write `byref`") && !b[0].message.contains("returns one value") && !b[0].message.contains("subroutine with"), "{}", b[0].message);
    // C10: a parameter written `byval` is never offered `byref` (the written mark decides)
    let marked = "function twice(byval n)\n   n = n * 2\n   return n\nend\n";
    assert!(!check_source("twice.bas", marked, &opts).iter().any(|d| d.code == "B0254"));
}

fn all(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default())
}

fn codes_in(src: &str) -> Vec<&'static str> {
    all(src).iter().map(|d| d.code).collect()
}

const GETNEXT: &str = "function getnext(byref pos)\n   pos = pos + 1\n   return pos * 10\nend function\n";

#[test]
fn df49_a_function_may_take_byref_and_a_safe_function_may_not() {
    // R1 / R2 / worked examples 1 and 3
    let ok = format!("p = 1\nv = getnext(p)\nprint p\n\n{}", GETNEXT);
    assert!(!all(&ok).iter().any(|d| d.severity == Severity::Error || d.code == "B0165"), "{:?}", codes_in(&ok));
    let safe = "safe function s(byref n) as number\n   return n\nend function\nx = 1\ny = s(x)\n";
    let d = all(safe);
    let b: Vec<_> = d.iter().filter(|d| d.code == "B0277").collect();
    assert_eq!(b.len(), 1, "{:?}", d.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    assert!(b[0].message.to_lowercase().contains("safe") && b[0].message.to_lowercase().contains("byref"));
    assert!(!d.iter().any(|d| d.code == "B0165"), "no 'a function cannot' refusal any more");
    // a plain function is not refused
    assert!(!codes_in("function f(byref n)\n   return n\nend function\nx = 1\ny = f(x)\nprint y\n").contains(&"B0277"));
}

#[test]
fn df49_the_caller_passes_a_variable_to_a_byref_function_parameter() {
    // R1: an expression or a literal is B0165, for a function as for a subroutine; a field and a list element are refused too (C1)
    for arg in ["p + 1", "5", "(p)", "rec<2>", "l[2]"] {
        let src = format!("p = 1\nrec = 'a'\nl = [1, 2]\nv = getnext({})\nprint v\n\n{}", arg, GETNEXT);
        assert!(codes_in(&src).contains(&"B0165"), "{}: {:?}", arg, codes_in(&src));
    }
    let src = format!("p = 1\nv = getnext(pos = p)\nprint v\n\n{}", GETNEXT);
    assert!(!codes_in(&src).contains(&"B0165"), "a named argument that is a variable: {:?}", codes_in(&src));
    // a function called as a statement (C3): `call f(p)` checks clean
    let src = format!("p = 1\ncall getnext(p)\nprint p\n\n{}", GETNEXT);
    assert!(!all(&src).iter().any(|d| d.severity == Severity::Error), "{:?}", codes_in(&src));
}

#[test]
fn df49_an_unassigned_variable_given_to_a_byref_function_parameter_is_not_read_before_assigned() {
    // R14: `ok = parse_line(line, out)` - the main shape of the corpus
    let src = "line = 'a'\nok = parse_line(line, out)\nprint ok:' ':out\n\nfunction parse_line(text, byref result)\n   result = text : '!'\n   return 1\nend function\n";
    assert!(!codes_in(src).contains(&"B0111"), "{:?}", all(src).iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    // a value that is only read stays a finding
    let bad = "line = 'a'\nok = parse_line(line, nothere)\nprint ok:' ':out\n\nfunction parse_line(text, result)\n   return 1\nend function\n";
    assert!(codes_in(bad).contains(&"B0111"));
}

#[test]
fn df49_byval_is_a_word_again_and_both_words_are_refused() {
    // R8 / worked examples 4 and 5; C9
    let ok = "subroutine show(byval n)\n   print n\nend subroutine\ncall show(3)\n";
    assert!(!codes_in(ok).contains(&"B0243"), "{:?}", codes_in(ok));
    assert!(all(ok).iter().all(|d| d.severity != Severity::Error));
    // on a function and a safe function, a whole-file routine too
    assert!(all("function f(byval n)\n   return n\nend function\nx = f(1)\n").iter().all(|d| d.code != "B0243"));
    assert!(all("safe function f(byval n)\n   return n\nend function\nx = f(1)\n").iter().all(|d| d.severity != Severity::Error), "C11");
    assert!(all("subroutine s(byval n)\n   print n\nend subroutine\n").iter().all(|d| d.code != "B0243"));
    // in / out / inout stay gone outside api
    assert!(codes_in("subroutine s(n in)\n   print n\nend subroutine\ncall s(1)\n").contains(&"B0243"));
    // worked example 5
    for bad in ["subroutine t(byval byref n)\n   n = 1\nend subroutine\n", "subroutine t(byref byval n)\n   n = 1\nend subroutine\n"] {
        let d: Vec<_> = all(bad).into_iter().filter(|d| d.code == "B0279").collect();
        assert_eq!(d.len(), 1, "{}: {:?}", bad, codes_in(bad));
        let m = d[0].message.to_lowercase();
        assert!(m.contains("byval") && m.contains("byref"));
    }
    // C9: in an api routine byval or byref is B0169 and nothing else
    for w in ["byval", "byref"] {
        let api = format!("subroutine s({} a as text) api\nreturn\nend\n", w);
        let errs: Vec<_> = all(&api).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.code).collect();
        assert_eq!(errs, vec!["B0169"], "{}", api);
    }
}

#[test]
fn df49_the_same_variable_twice_with_a_byref_position_warns_on_the_call_line() {
    // R7 / C6 / worked example 6
    let src = "a = 0\ncall two(a, a)\nprint a\n\nsubroutine two(byref p, byref q)\n   p = 1\n   q = 2\nend subroutine\n";
    let d: Vec<_> = all(src).into_iter().filter(|d| d.code == "B0278").collect();
    assert_eq!(d.len(), 1, "{:?}", codes_in(src));
    assert_eq!(d[0].severity, Severity::Warning);
    assert!(d[0].message.contains("A ") && d[0].message.to_lowercase().contains("byref"));
    assert_eq!(d[0].line, 2);
    // once byref and once by value is also a finding; two by-value positions are not
    let mixed = "a = 0\ncall t(a, a)\nprint a\n\nsubroutine t(p, byref q)\n   q = 2\nend subroutine\n";
    assert!(codes_in(mixed).contains(&"B0278"));
    let plain = "a = 0\ncall t(a, a)\nprint a\n\nsubroutine t(p, q)\n   print p\nend subroutine\n";
    assert!(!codes_in(plain).contains(&"B0278"));
    // a function call too
    let f = "a = 0\nv = g(a, a)\nprint v\n\nfunction g(byref p, q)\n   p = 1\n   return q\nend function\n";
    assert!(codes_in(f).contains(&"B0278"));
}

#[test]
fn df49_every_new_code_is_explained_with_examples_that_check_to_it() {
    for (code, words) in [("B0277", &["safe", "byref"][..]), ("B0278", &["byref"][..]), ("B0279", &["byval", "byref"][..])] {
        let info = basic_check::codes::lookup(code).unwrap();
        let text = format!("{} {}", info.title, info.explanation).to_lowercase();
        for w in words {
            assert!(text.contains(w), "{}: {}", code, text);
        }
        assert!(codes_in(info.bad).contains(&code), "{} bad example: {:?}", code, codes_in(info.bad));
        assert!(!codes_in(info.good).contains(&code), "{} good example", code);
        assert!(basic_check::describe::explain(code).is_some());
    }
    // B0165 and B0254 no longer say alias or "make it a subroutine"
    for code in ["B0165", "B0254"] {
        let info = basic_check::codes::lookup(code).unwrap();
        let t = format!("{} {}", info.explanation, info.title).to_lowercase();
        assert!(!t.contains("alias") && !t.contains("make it a subroutine") && !t.contains("returns one value"), "{}: {}", code, t);
    }
    assert!(basic_check::codes::lookup("B0165").unwrap().explanation.contains("handed back"));
}

#[test]
fn df49_a_whole_file_function_with_a_pass_on_gets_the_byref_fix() {
    // F7: a function passing its parameter on to another byref routine carries the change up each level
    let src = "function outer(n)\n   v = inner(n)\n   return v\nend\n\nfunction inner(byref q)\n   q = q + 1\n   return q\nend function\n";
    let b: Vec<_> = all(src).into_iter().filter(|d| d.code == "B0254").collect();
    assert_eq!(b.len(), 1, "{:?}", codes_in(src));
    assert_eq!(b[0].fix.as_ref().map(|f| f.edits.len()), Some(1));
}

#[test]
fn the_argument_passing_codes_say_the_rule_and_no_removed_form() {
    // DF-42 R1 / R8
    let b0160 = basic_check::describe::explain("B0160").unwrap();
    for w in ["by value", "byref", "call", "CAPTURING", "RETURNING"] {
        assert!(b0160.contains(w), "{}", b0160);
    }
    assert!(!b0160.contains("by reference"));
    let b0165 = basic_check::codes::lookup("B0165").unwrap();
    for text in [b0165.explanation, b0165.bad, b0165.good] {
        for removed in ["LOCAL FUNCTION", "gosub", "local subroutine"] {
            assert!(!text.contains(removed), "{}: {}", removed, text);
        }
    }
    assert!(!basic_check::codes::lookup("B0169").unwrap().title.to_lowercase().contains("byval"));
}

#[test]
fn api_reachable_programs_refuse_built_execute() {
    let ok = "subroutine s(a as text) api\nexecute 'list orders' using a\nreturn\nend\n";
    assert!(!has(&check_source("t.bas", ok, &Options::default()), "B0141"));
    // DF-32 X6: no bare name is trusted for the word `command`, anywhere
    let cmd = "subroutine s(a as text) api\nexecute a capturing command\nreturn\nend\n";
    assert!(has(&check_source("t.bas", cmd, &Options::default()), "B0141"));
    let q = "subroutine s(a as text) api\nexecute query a\nreturn\nend\n";
    let ds = check_source("t.bas", q, &Options::default());
    assert!(has(&ds, "B0159") && has(&ds, "B0141"), "{:?}", codes_of(&ds));
    let bad = "subroutine s(a as text) api\nexecute 'list ' : a\nreturn\nend\n";
    assert!(has(&check_source("t.bas", bad, &Options::default()), "B0141"));
    // a trigger or computed field is flagged by the caller through the option
    let opts = Options { api_reachable: true, ..Default::default() };
    assert!(has(&check_source("t.bas", "subroutine t(mode, id, data, err)\nexecute 'x' : id\nreturn\nend\n", &opts), "B0141"));
    assert!(!has(&check_source("t.bas", "subroutine t(mode, id, data, err)\nexecute 'x' : id\nreturn\nend\n", &Options::default()), "B0141"));
}

#[test]
fn diagnostics_carry_line_column_and_code_in_text_and_json() {
    let ds = check_source("prog.bas", "x = 1\ny = a and b or c\nend\n", &Options::default());
    let d = ds.iter().find(|d| d.code == "B0120").unwrap();
    assert_eq!((d.line, d.col), (2, 5));
    let t = d.text();
    assert!(t.starts_with("prog.bas:2:5: error[B0120]:"), "{}", t);
    assert!(t.contains("fix:"));
    let j = diagnostics_json(&ds);
    assert!(j.contains("\"code\": \"B0120\""));
    assert!(j.contains("\"line\": 2"));
    assert!(j.contains("\"column\": 5"));
    assert!(j.contains("\"replacement\": \"(\""));
}

#[test]
fn counts_report_per_code_findings_and_files() {
    let dir = tmp("counts");
    std::fs::write(dir.join("p1.bas"), "x = a and b or c\ny = d and e or f\nreadnext id else null\n").unwrap();
    std::fs::write(dir.join("p2"), "z = 2 ** 3 ** 2\nreadnext id else null\n").unwrap();
    std::fs::write(dir.join("notes.md"), "x = a and b or c\n").unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub").join("p3.bas"), "print 'clean'\n").unwrap();
    let c = lint_counts(&dir, &Options::default(), false);
    assert_eq!(c.files_scanned, 3);
    assert_eq!(c.files_with_findings, 2);
    assert_eq!(c.by_code["B2001"], (2, 1));
    assert_eq!(c.by_code["B2002"], (1, 1));
    assert_eq!(c.by_code["B2008"], (2, 2));
    assert_eq!(c.by_code["B2013"], (0, 0));
    let j = c.json().pretty();
    assert!(j.contains("\"B2001\""));
    assert!(j.contains("\"findings\": 2"));
    assert!(j.contains("\"files\": 2"));
    // every lint code is listed, zero counts included
    for lc in LINT_CODES {
        assert!(j.contains(&format!("\"{}\"", lc.code)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn describe_lists_every_statement_clause_operator_and_code() {
    let j = describe::describe_json().pretty();
    for v in basic_syntax::tables::VERBS {
        assert!(j.contains(&format!("\"name\": \"{}\"", basic_syntax::tables::spelled(v.name))), "statement {}", v.name);
    }
    for (c, _) in basic_syntax::tables::CLAUSES {
        assert!(j.contains(&format!("\"name\": \"{}\"", c)));
    }
    for (o, _, _) in basic_syntax::tables::OPERATORS {
        assert!(j.contains(&format!("\"spelling\": \"{}\"", o)));
    }
    for c in all_codes() {
        assert!(j.contains(&format!("\"code\": \"{}\"", c.code)), "{}", c.code);
    }
    assert!(j.contains("\"reserved_words\""));
    assert!(j.contains("\"@fm\""));
    assert!(describe::explain("B0120").unwrap().contains("equal precedence"));
    assert!(describe::explain("b2001").is_some());
    assert!(describe::explain("B9999").is_none());
}
