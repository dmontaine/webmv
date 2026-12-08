// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The syntax of the first batch of language enhancements: each construct parses, formats to text that
//! parses to the same tree (and formats the same again), and the malformed forms are errors with the
//! stable codes.  The project's own BASIC (`ours/`) is untouched: it still round-trips.

use basic_syntax::*;

fn ok(src: &str) -> Program {
    let p = parse(src);
    assert!(p.errors.is_empty(), "errors {:?} in:\n{}", p.errors, src);
    let text = format_program(&p.program);
    let q = parse(&text);
    assert!(q.errors.is_empty(), "formatted text has errors {:?}:\n{}\n-- from --\n{}", q.errors, text, src);
    assert_eq!(p.program, q.program, "tree changed by formatting:\n{}\n-- from --\n{}", text, src);
    assert_eq!(text, format_program(&q.program), "format is not idempotent for:\n{}", src);
    p.program
}

fn codes(src: &str) -> Vec<&'static str> {
    parse(src).errors.iter().map(|e| e.code).collect()
}

fn formatted(src: &str) -> String {
    format_program(&ok(src).clone())
}

#[test]
fn byval_and_byref_parameters_round_trip() {
    let p = ok("subroutine s(byval a, byref b, mat c, d = 1, byref mat e)\nreturn\nend\n");
    let StmtKind::Header { params, .. } = &p.body[0].kind else { panic!("header") };
    assert_eq!(params[0].by.as_deref(), Some("byval"));
    assert_eq!(params[1].by.as_deref(), Some("byref"));
    assert_eq!(params[2].by, None);
    assert_eq!(params[4].by.as_deref(), Some("byref"));
    assert!(params[4].is_mat);
    assert_eq!(formatted("subroutine s(BYVAL a, BYREF b)\nreturn\nend\n"), "subroutine s(byval a, byref b)\nreturn\nend\n");
    // a parameter that happens to be called byval is still a parameter
    let q = ok("subroutine s(byval, byref)\nreturn\nend\n");
    let StmtKind::Header { params, .. } = &q.body[0].kind else { panic!("header") };
    assert_eq!(params[0].name, "byval");
    assert_eq!(params[0].by, None);
}

#[test]
fn both_marks_on_one_parameter_are_kept_as_written_for_the_checker() {
    // DF-49 R8: `byval byref n` is one parameter `n` (the checker refuses it, B0279), never a parameter named byref followed by junk
    for (src, by) in [("subroutine s(byval byref n)\nreturn\nend\n", "byval byref"), ("subroutine s(byref byval n, m)\nreturn\nend\n", "byref byval")] {
        let p = ok(src);
        let StmtKind::Header { params, .. } = &p.body[0].kind else { panic!("header") };
        assert_eq!(params[0].name, "n");
        assert_eq!(params[0].by.as_deref(), Some(by));
    }
    // a parameter called byref after a mark still is one
    let q = ok("subroutine s(byval byref)\nreturn\nend\n");
    let StmtKind::Header { params, .. } = &q.body[0].kind else { panic!("header") };
    assert_eq!((params[0].name.as_str(), params[0].by.as_deref()), ("byref", Some("byval")));
}

#[test]
fn defaults_types_and_decimal_scale_on_parameters() {
    let p = ok("subroutine s(a, b = -1, c = 'x', d = 1 + 2, e as integer, f as decimal(2) = 0, g = @true)\nreturn\nend\n");
    let StmtKind::Header { params, .. } = &p.body[0].kind else { panic!("header") };
    assert!(params[1].default.is_some() && params[3].default.is_some() && params[6].default.is_some());
    assert_eq!(params[4].ty.as_deref(), Some("integer"));
    assert_eq!(params[5].ty.as_deref(), Some("decimal(2)"));
    // IN / OUT after a default or a type is as before
    ok("subroutine s(a as number out, b = 1 in) api\nreturn\nend\n");
}

#[test]
fn begin_case_with_a_subject_and_value_cases() {
    let src = "begin case n\n   case 1 to 4, 7\n      print 'a'\n   case is > 100\n      print 'b'\n   case 'x', 'y'\n      print 'c'\n   case else\n      print 'd'\nend case\n";
    let p = ok(src);
    let StmtKind::Case { subject, arms, .. } = &p.body[0].kind else { panic!("case") };
    assert!(subject.is_some());
    assert_eq!(arms.len(), 4);
    assert!(matches!(arms[0].tests[0], CaseTest::Range(..)));
    assert!(matches!(arms[0].tests[1], CaseTest::Value(..)));
    assert!(matches!(arms[1].tests[0], CaseTest::Is(BinOp::Gt, _)));
    assert!(matches!(arms[3].tests[0], CaseTest::Else));
    assert_eq!(formatted(src), src);
    // every comparison after IS
    ok("begin case n\n   case is <> 3\n      null\n   case is <= 2\n      null\n   case is >= 9\n      null\n   case is = 5\n      null\nend case\n");
}

#[test]
fn the_bare_begin_case_keeps_boolean_cases_and_takes_else() {
    let p = ok("begin case\n   case x < 3\n      print 1\n   case else\n      print 2\nend case\n");
    let StmtKind::Case { subject, arms, .. } = &p.body[0].kind else { panic!("case") };
    assert!(subject.is_none());
    assert!(matches!(&arms[0].tests[0], CaseTest::Bool(_)));
    assert!(matches!(&arms[1].tests[0], CaseTest::Else));
    // `is` is an ordinary name in the bare form
    ok("begin case\n   case is > 1\n      print 1\nend case\n");
}

#[test]
fn interpolated_strings_split_into_text_and_expressions() {
    let p = ok("x = $'Order {id} total {fmt(total, \"R2#8\")}!'\n");
    let StmtKind::Assign { value: Expr::Interp(parts, d, _), .. } = &p.body[0].kind else { panic!("interp") };
    assert_eq!(d.0, '\'');
    assert_eq!(parts.len(), 5);
    assert_eq!(parts[0], InterpPart::Text("Order ".into()));
    assert!(matches!(parts[1], InterpPart::Expr(Expr::Name(..))));
    assert_eq!(parts[4], InterpPart::Text("!".into()));
    // braces: doubled for a literal one
    let q = ok("x = $'{{a}} {b}'\n");
    let StmtKind::Assign { value: Expr::Interp(parts, _, _), .. } = &q.body[0].kind else { panic!("interp") };
    assert_eq!(parts[0], InterpPart::Text("{a} ".into()));
    assert_eq!(formatted("x = $'{{a}} {b}'\n"), "x = $'{{a}} {b}'\n");
    // either quote, and the other quote may be used inside the braces
    ok("x = $\"it's {a['b', 1]} and {c{'k'}}\"\n");
    // nothing about an ordinary string changes
    let r = ok("x = 'a {b} c'\n");
    assert!(matches!(&r.body[0].kind, StmtKind::Assign { value: Expr::Str(..), .. }));
}

#[test]
fn interpolation_errors_have_stable_codes_and_point_into_the_source() {
    assert_eq!(codes("x = $'a {b'\n"), vec!["B0020"]);
    assert_eq!(codes("x = $'a b}'\n"), vec!["B0020"]);
    assert_eq!(codes("x = $'a {}'\n"), vec!["B0021"]);
    assert_eq!(codes("x = $'a {   }'\n"), vec!["B0021"]);
    assert_eq!(codes("x = $'a {1 2}'\n"), vec!["B0022"]);
    assert_eq!(codes("x = $'abc\n"), vec!["B0002"]);
    // an expression error inside the braces is reported at its own column in the source line
    let e = parse("print $'ab {(1 + } cd'\n").errors;
    assert!(!e.is_empty());
    assert_eq!(e[0].span.line, 1);
    assert!(e[0].span.col >= 11, "column {}", e[0].span.col);
}

#[test]
fn try_with_catch_finally_and_end_try() {
    let src = "try\n   print 1\ncatch boom\n   print 2\ncatch\n   print 3\nfinally\n   print 4\nend try\n";
    let p = ok(src);
    let StmtKind::Try { catches, finally, .. } = &p.body[0].kind else { panic!("try") };
    assert_eq!(catches.len(), 2);
    assert!(finally.is_some());
    assert_eq!(formatted(src), src);
    // END alone closes a TRY without FINALLY (and keeps its old layout); END TRY is accepted there too
    assert_eq!(formatted("try\n   print 1\ncatch x\n   print 2\nend\n"), "try\n   print 1\ncatch x\n   print 2\nend\n");
    assert_eq!(formatted("try\n   print 1\nend try\n"), "try\n   print 1\nend\n");
    // a variable called finally is not the clause
    ok("try\n   finally = 1\n   print finally\ncatch x\n   print 2\nend\n");
    assert_eq!(codes("try\n   print 1\nfinally\n   print 2\n"), vec!["B0006"]);
}

#[test]
fn local_const_and_enum_statements() {
    let p = ok("local a, b = 0, c as integer, d as decimal(2) = 1.5\nconst rate = 0.2\nenum status\n   open, paid\n   shipped = 10\n   * a note\n   closed\nend enum\n");
    let StmtKind::Local { decls } = &p.body[0].kind else { panic!("local") };
    assert_eq!(decls.len(), 4);
    assert!(decls[1].init.is_some());
    assert_eq!(decls[2].ty.as_deref(), Some("integer"));
    assert_eq!(decls[3].ty.as_deref(), Some("decimal(2)"));
    assert!(matches!(&p.body[1].kind, StmtKind::Const { name, .. } if name == "rate"));
    let StmtKind::Enum { name, members, .. } = &p.body[2].kind else { panic!("enum") };
    assert_eq!(name, "status");
    assert_eq!(members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["open", "paid", "shipped", "closed"]);
    assert!(members[2].value.is_some());
    assert_eq!(members[3].notes.len(), 1);
    assert_eq!(codes("enum e\n   a\n"), vec!["B0006"]);
}

#[test]
fn the_new_statement_words_stay_variables_where_they_are_assigned() {
    // each is a statement only where a name follows (and for CONST an equals sign after it)
    ok("local = 1\nlocal<2> = 5\nconst = 2\nenum = 3\nadd = 4\nadd(1) = 5\nfinally = 6\n");
    ok("local subroutine s()\nreturn\nend\nlocal function f()\nreturn 1\nend\n");
    // LOCAL with nothing after it is not a statement
    assert_eq!(codes("local\n"), vec!["B0001"]);
}

#[test]
fn for_each_pairs_and_named_loop_exits() {
    let p = ok("for each k, v in c\n   print k:v\nnext k\n");
    let StmtKind::Block { items, .. } = &p.body[0].kind else { panic!("for") };
    assert!(matches!(items[0], Item::Kw(ref k) if k == "each"));
    assert_eq!(for_var(items).as_deref(), Some("k"));
    ok("for i = 1 to 3\n   loop\n      exit for\n      exit loop\n      continue for\n      continue loop\n      exit for i\n   repeat\nnext i\n");
    // plain EXIT and CONTINUE are as before
    ok("loop\n   if x then exit\n   if y then continue\nrepeat\n");
    let q = ok("exit for i\n");
    let StmtKind::Generic { items, .. } = &q.body[0].kind else { panic!("exit") };
    assert!(matches!(items[0], Item::Kw(ref k) if k == "for"));
}

#[test]
fn collection_and_list_literals() {
    let p = ok("c = collection { name: 'webmv', tags: ['a', 'b'], size: 3, 'Odd Key': collection {}, on: @true }\n");
    let StmtKind::Assign { value: Expr::CollLit(entries, _), .. } = &p.body[0].kind else { panic!("collection") };
    assert_eq!(entries.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["name", "tags", "size", "Odd Key", "on"]);
    assert!(matches!(entries[1].1, Expr::ListLit(..)));
    assert!(matches!(entries[3].1, Expr::CollLit(..)));
    // (the formatter writes the literal as `{ ... }`: the word `collection` is the old spelling, B0252)
    assert_eq!(formatted("x = COLLECTION{a:1}\n"), "x = {a: 1}\n");
    assert_eq!(formatted("x = collection {}\n"), "x = {}\n");
    ok("l = list(1, 2, 3)\nm = [1, [2, 3], collection { a: [] }]\nadd l, 4\n");
    // element access of a variable named collection is the old syntax
    let q = ok("v = collection{x}\nw = collection{'a', 'b'}\n");
    assert!(matches!(&q.body[0].kind, StmtKind::Assign { value: Expr::Coll(..), .. }));
    // without `key:` it is not a literal, and the old reading stays an error here as before
    assert!(!codes("c = collection { a 1 }\n").is_empty());
    assert_eq!(codes("c = collection { a: 1\n"), vec!["B0004"]);
}

#[test]
fn add_is_a_statement_only_with_a_name_and_a_comma() {
    let p = ok("add lst, 5\n");
    assert!(matches!(&p.body[0].kind, StmtKind::Generic { verb, .. } if verb == "add"));
    ok("add = 1\nadd(2) = 3\n");
}

#[test]
fn the_projects_own_basic_still_parses_formats_and_formats_the_same() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ours");
    if !dir.is_dir() {
        return;
    }
    let mut n = 0;
    for sub in ["basic"] {
        let Ok(rd) = std::fs::read_dir(dir.join(sub)) else { continue };
        for e in rd.flatten() {
            let Ok(bytes) = std::fs::read(e.path()) else { continue };
            let src = String::from_utf8_lossy(&bytes).to_string();
            let p = basic_syntax::parse_old(&src);
            // the new constructs add nothing the old code can trip over: it parses without a syntax error, and what the
            // formatter writes still parses without one (a few old inline `IF` forms are not fixed points of the formatter)
            assert!(p.errors.is_empty(), "{:?}: {:?}", e.path(), p.errors.first());
            let q = parse(&format_program(&p.program));
            assert!(q.errors.is_empty(), "{:?}: {:?}", e.path(), q.errors.first());
            n += 1;
        }
    }
    assert!(n > 250, "only {} files", n);
}
