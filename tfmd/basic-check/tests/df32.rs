// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-32 (`cleanroom/shared/df32-names.md`, draft 3): `execute query` and `execute command` are removed forms - B0159 (convert
//! deletes the word QUERY) and B0160 (listed for a person).  The worked examples 1-6 and E1-E5, C13.

use basic_check::convert::convert_source;
use basic_check::{check_source, Diagnostic, Options};
use basic_syntax::codes::Severity;

fn errs(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

fn codes(src: &str) -> Vec<&'static str> {
    errs(src).iter().map(|d| d.code).collect()
}

fn converted(src: &str) -> String {
    convert_source("t.bas", src, &Options::default(), None).text
}

const M1: &str = "EXECUTE QUERY is removed: write execute 'sentence' (the same clauses); `wmv basic convert` rewrites it";
const M2: &str = "EXECUTE COMMAND is removed: run a program with call name(args); `wmv basic convert` lists it for a person to change";

#[test]
fn example_1_execute_query_is_b0159_and_convert_removes_the_word() {
    let src = "execute query 'LIST orders'\n";
    let e = errs(src);
    assert_eq!(e.len(), 1, "{:?}", e);
    assert_eq!((e[0].code, e[0].message.as_str(), e[0].line), ("B0159", M1, 1));
    assert!(e[0].fix.is_some());
    let out = converted(src);
    assert_eq!(out, "execute 'LIST orders'\n");
    assert!(errs(&out).is_empty(), "{:?}", codes(&out));
}

#[test]
fn example_2_execute_command_is_b0160_alone_and_convert_lists_it() {
    let src = "a = 1\nb = 2\nexecute command run_report with a, b\n";
    let e = errs(src);
    assert_eq!(e.len(), 1, "{:?}", e.iter().map(|d| format!("{} {}", d.code, d.message)).collect::<Vec<_>>());
    assert_eq!((e[0].code, e[0].message.as_str(), e[0].line), ("B0160", M2, 3));
    assert!(e[0].fix.is_none());
    let r = convert_source("t.bas", src, &Options::default(), None);
    assert_eq!(r.text, src);
    assert!(r.reports.iter().any(|x| x.code == "B0160" && x.line == 3 && x.kind.eq_ignore_ascii_case("EXECUTE COMMAND")), "{:?}", r.reports);
}

#[test]
fn example_3_the_clauses_stay() {
    assert_eq!(converted("execute query 'LIST orders' capturing out\n"), "execute 'LIST orders' capturing out\n");
}

#[test]
fn example_4_and_e1_a_variable_named_query_or_command_is_a_name() {
    for src in [
        "s = 'x'\nexecute s capturing query\nprint query\n",
        "query = 'x'\nexecute query\n",
        "command = 'LIST orders'\nexecute command capturing out\nprint out\n",
        "a = 1\ncommand = 'x'\nexecute command with a\n",
        "x = 'y'\nexecute 'x' using x returning command\nprint command\n",
    ] {
        let c = codes(src);
        assert!(!c.contains(&"B0159") && !c.contains(&"B0160") && !c.contains(&"B0147") && !c.contains(&"B0111"), "{:?}: {:?}", src, c);
    }
    // `query = 'x'` / `execute query query` is the removed form with a value after it: convert leaves `execute query`
    let src = "query = 'x'\nexecute query query\n";
    assert_eq!(codes(src), vec!["B0159"]);
    let out = converted(src);
    assert_eq!(out, "query = 'x'\nexecute query\n");
    assert!(!codes(&out).contains(&"B0159"));
}

// (example 5, the old sentence rewritten with the QUERY word in one `convert --write`, needs the query crate's sentence converter,
// which only the `wmv` program installs: it is run on the built binary)

#[test]
fn example_6_explain_has_both_titles_and_the_checker_stage() {
    for (c, t) in [("B0159", "EXECUTE QUERY is removed"), ("B0160", "EXECUTE COMMAND is removed")] {
        let s = basic_check::describe::explain(c).expect(c);
        assert!(s.contains(t) && s.contains("Reported by: wmv basic check"), "{}", s);
    }
}

#[test]
fn e2_batch_and_fixable() {
    assert!(basic_check::removed::BATCH_CODES.contains(&"B0159"));
    assert!(!basic_check::removed::BATCH_CODES.contains(&"B0160"));
    let all = basic_check::codes::all_codes();
    assert!(all.iter().find(|c| c.code == "B0159").unwrap().fixable);
    assert!(!all.iter().find(|c| c.code == "B0160").unwrap().fixable);
    assert_eq!(basic_check::convert::kind_of("B0159"), "EXECUTE QUERY");
    assert_eq!(basic_check::convert::kind_of("B0160"), "EXECUTE COMMAND");
}

#[test]
fn e3_a_b0160_statement_carries_no_other_error_and_warnings_stay() {
    let src = "execute command run.report with a, b\n";
    let e = errs(src);
    assert_eq!(e.iter().map(|d| d.code).collect::<Vec<_>>(), vec!["B0160"], "{:?}", e);
    let api = "subroutine s(a as text) api\nexecute command a\nreturn\nend\n";
    assert_eq!(codes(api), vec!["B0160"]);
    let lint = basic_check::lint_source("t.bas", api, &Options::default());
    assert!(!lint.iter().any(|d| d.code == "B2012"), "{:?}", lint);
}

#[test]
fn e4_the_deletion_is_byte_exact() {
    assert_eq!(converted("execute  QUERY   'x'\n"), "execute  'x'\n");
    assert_eq!(converted("EXECUTE Query 'x'\n"), "EXECUTE 'x'\n");
    assert_eq!(converted("if 1 then\n   execute query 'x' using a, b\nend if\n"), "if 1 then\n   execute 'x' using a, b\nend if\n");
}

#[test]
fn e5_a_second_defect_is_not_rewritten() {
    let src = "execute query 'x' capturing\n";
    let r = convert_source("t.bas", src, &Options::default(), None);
    assert_eq!(r.text, src);
    assert_eq!(codes(src), vec!["B0159"]);
    assert!(r.reports.iter().any(|x| x.code == "B0159"), "{:?}", r.reports);
}

#[test]
fn c7_an_api_programs_execute_query_a_is_rewritten_and_keeps_b0141() {
    let src = "subroutine s(a as text) api\nexecute query a\nreturn\nend\n";
    assert_eq!(converted(src), "subroutine s(a as text) api\nexecute a\nreturn\nend\n");
    assert!(codes("subroutine s(a as text) api\nexecute a\nreturn\nend\n").contains(&"B0141"));
}

#[test]
fn c13_convert_rewrites_query_in_a_file_that_keeps_a_b0160_statement() {
    let src = "a = 1\nexecute query 'LIST orders'\nexecute command run_report with a\n";
    let r = convert_source("t.bas", src, &Options::default(), None);
    assert_eq!(r.text, "a = 1\nexecute 'LIST orders'\nexecute command run_report with a\n");
    assert!(r.reports.iter().any(|x| x.code == "B0160" && x.line == 3), "{:?}", r.reports);
}

#[test]
fn x4_nothing_after_the_word_is_what_the_renamed_variable_gets() {
    // `execute query` / `execute command` with nothing after: the diagnostics of the same program with the variable renamed
    assert_eq!(codes("execute query\n"), codes("execute qq\n"));
    assert_eq!(codes("execute command\n"), codes("execute qq\n"));
}
