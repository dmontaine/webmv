// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-31 (`cleanroom/shared/df31-names.md`): one diagnostic code, one meaning, every code explained.  R8 (EXIT / CONTINUE / WHILE /
//! UNTIL outside every loop: B0146 at the checker, the same loops as the generator), R9 (`$mode`, `$dict`: B0145), R10 (`$define`
//! assigned: B0170), R5 / D4 (`explain` and `describe` for every code, the stage), D5 (an inactive `$ifdef` region is read).

use basic_check::codes::{all_codes, RETIRED_CODES};
use basic_check::describe::{describe_json, explain};
use basic_check::{check_source, Diagnostic, Options};
use basic_syntax::codes::{Severity, Stage};

fn codes_of(src: &str) -> Vec<&'static str> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.code).collect()
}

fn errs(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

/// Every form the generator opens a loop for: (the opening line, the closing line).
const LOOPS: &[(&str, &str)] = &[
    ("loop", "repeat"),
    ("for i = 1 to 3", "next i"),
    ("for each y in [1, 2]", "next y"),
    ("for each k, v in c", "next k"),
    // an each over a file: a bare name no variable of the program holds is a catalog file
    ("for each o in orders", "next o"),
];

#[test]
fn r8_inside_every_loop_form_no_b0146_and_outside_it_is_reported() {
    for (open, close) in LOOPS {
        for stmt in ["exit", "continue", "while x < 3", "until x > 3"] {
            let inside = format!("x = 1\nc = {{ a: 1 }}\n{}\n   {}\n{}\nprint x\n", open, stmt, close);
            let c = codes_of(&inside);
            assert!(!c.contains(&"B0146"), "{:?} inside {:?}: {:?}", stmt, open, c);
            // the loop is closed again before the statement: it stands outside every loop
            let outside = format!("x = 1\nc = {{ a: 1 }}\n{}\n   x = x + 1\n{}\n{}\nprint x\n", open, close, stmt);
            let c = codes_of(&outside);
            assert!(c.contains(&"B0146"), "{:?} after {:?}: {:?}", stmt, open, c);
        }
    }
}

#[test]
fn r8_the_plain_forms_outside_every_loop_and_their_words() {
    let d = errs("exit\n");
    assert_eq!(d.len(), 1, "{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    assert_eq!((d[0].code, d[0].message.as_str()), ("B0146", "EXIT is outside every LOOP or FOR"));
    let d = errs("continue\n");
    assert_eq!((d[0].code, d[0].message.as_str()), ("B0146", "CONTINUE is outside every LOOP or FOR"));
    let d = errs("x = 1\nwhile x > 0\n");
    assert_eq!((d[0].code, d[0].message.as_str()), ("B0146", "WHILE is only allowed inside a loop"));
    let d = errs("x = 1\nuntil x > 0\n");
    assert_eq!((d[0].code, d[0].message.as_str()), ("B0146", "UNTIL is only allowed inside a loop"));
    // a routine does not see the loop around its call
    let c = codes_of("for i = 1 to 2\n   call s()\nnext i\nsubroutine s()\n   exit\nend subroutine\n");
    assert!(c.contains(&"B0146"), "{:?}", c);
}

#[test]
fn r8_b0146_holds_at_any_depth_and_does_not_over_refuse() {
    let refused: &[&str] = &[
        "x = 1\nif x then exit\nprint x\n",
        "x = 1\nif x = 1 then\n   continue\nend if\nprint x\n",
        "x = 1\ntry\n   exit\ncatch 'a.b' as err\n   print err.code\nend try\nprint x\n",
        "x = 1\ntry\n   print x\ncatch 'a.b' as err\n   exit\nend try\n",
        "for i = 1 to 2\n   print i\nnext i\ncall s()\nsubroutine s()\n   exit\nend subroutine\n",
        "x = 1\nbegin case\n   case x = 1\n      while x < 3\n   case else\n      print x\nend case\n",
    ];
    for src in refused {
        let c = codes_of(src);
        assert!(c.contains(&"B0146"), "{:?}: {:?}", src, c);
    }
    let accepted: &[&str] = &[
        "for i = 1 to 2\n   call s()\nnext i\nsubroutine s()\n   loop\n      exit\n   repeat\nend subroutine\n",
        "x = 1\nfor i = 1 to 2\n   if x = 1 then exit\nnext i\nprint x\n",
        "x = 1\nfor i = 1 to 2\n   try\n      continue\n   catch 'a.b' as err\n      exit\n   end try\nnext i\nprint x\n",
        "x = 1\n$ifdef OLD\nfor i = 1 to 2\n   exit\nnext i\n$endif\nprint x\n",
    ];
    for src in accepted {
        let c = codes_of(src);
        assert!(!c.contains(&"B0146"), "{:?}: {:?}", src, c);
    }
}

#[test]
fn r10_a_compound_assignment_to_a_define_name_is_exactly_b0170() {
    assert_eq!(codes_of("$define k 1\nk += 2\nprint k\n"), vec!["B0170"]);
}

#[test]
fn r8_a_named_form_whose_loop_is_not_open_stays_b0172() {
    let c = codes_of("loop\n   exit for\nrepeat\n");
    assert_eq!(c, vec!["B0172"], "{:?}", c);
    let c = codes_of("exit for\n");
    assert_eq!(c, vec!["B0172"], "{:?}", c);
}

#[test]
fn r9_mode_and_dict_are_b0145_and_uv_locate_stays_b0103() {
    assert_eq!(codes_of("$mode foo\nprint 1\n"), vec!["B0145"]);
    assert_eq!(codes_of("$mode explicit\nprint 1\n"), vec!["B0145"]);
    assert_eq!(codes_of("$dict orders\nprint 1\n"), vec!["B0145"]);
    assert_eq!(codes_of("$mode uv.locate\nprint 1\n"), vec!["B0103"]);
    assert!(codes_of("print 1\n").is_empty());
}

#[test]
fn r10_an_assignment_to_a_define_name_is_b0170_and_only_an_assignment() {
    let d = errs("$define k 1\nk = 2\nprint k\n");
    assert_eq!(d.iter().map(|d| d.code).collect::<Vec<_>>(), vec!["B0170"], "{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    assert!(codes_of("$define k 1\nprint k\n").is_empty());
    // the language's own constants stay B0206; a CONST stays B0170
    assert_eq!(codes_of("fm = 1\nprint fm\n"), vec!["B0206"]);
    assert_eq!(codes_of("const k = 1\nk = 2\nprint k\n"), vec!["B0170"]);
    // DF-37, not this round: a FOR over a $define name is not reported here
    assert!(!codes_of("$define k 1\nfor k = 1 to 3\n   print k\nnext k\n").contains(&"B0170"));
}

#[test]
fn d5_the_checker_reads_every_ifdef_region() {
    let c = codes_of("x = 1\n$ifdef OLD\nexit\n$endif\nprint x\n");
    assert!(c.contains(&"B0146"), "{:?}", c);
}

#[test]
fn r5_every_registered_code_is_explained_with_where_it_is_reported() {
    for c in all_codes() {
        let t = explain(c.code).unwrap_or_else(|| panic!("{} has no explanation", c.code));
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with(c.code), "{}", lines[0]);
        let first = lines[1..].iter().find(|l| !l.trim().is_empty()).unwrap();
        let want = match c.stage {
            Stage::Checker => "Reported by: wmv basic check",
            Stage::Compile => "Reported by: the compiler (wmv basic run, deploy, test) - not by wmv basic check",
        };
        assert_eq!(*first, want, "{}", c.code);
    }
}

#[test]
fn r5_every_retired_code_says_it_is_retired_with_its_own_reason() {
    for r in RETIRED_CODES {
        let t = explain(r.code).unwrap_or_else(|| panic!("{} has no explanation", r.code));
        assert!(t.starts_with(&format!("{} is retired: {}", r.code, r.reason)), "{}", t);
        if let Some(s) = r.successor {
            assert!(t.contains(s), "{}: {}", r.code, t);
        }
    }
    let t = explain("B0143").unwrap();
    assert!(t.contains("retired") && t.contains("B0113"), "{}", t);
    let t = explain("B0151").unwrap();
    assert!(t.contains("retired") && t.contains("final END"), "{}", t);
    // a retired number is no registered code
    for r in RETIRED_CODES {
        assert!(all_codes().iter().all(|c| c.code != r.code), "{} is both", r.code);
    }
}

#[test]
fn d4_describe_gives_each_code_its_stage() {
    let j = describe_json().text();
    for c in all_codes() {
        let needle = format!("\"code\":\"{}\",\"severity\":\"{}\",\"stage\":\"{}\"", c.code, c.severity.text(), c.stage.text());
        assert!(j.contains(&needle), "{} has no stage in describe", c.code);
    }
    for code in ["B0144", "B0149", "B0153", "B0158"] {
        let c = all_codes().into_iter().find(|c| c.code == code).unwrap();
        assert_eq!(c.stage, Stage::Compile, "{}", code);
        assert_eq!(c.severity, Severity::Error, "{}", code);
    }
    for code in ["B0145", "B0146", "B0170"] {
        let c = all_codes().into_iter().find(|c| c.code == code).unwrap();
        assert_eq!(c.stage, Stage::Checker, "{}", code);
    }
}

#[test]
fn r1_b0275_says_its_severity_depends_on_where_it_stands() {
    let t = explain("B0275").unwrap();
    assert!(t.contains("severity of B0275 depends"), "{}", t);
}
