// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-50 (`cleanroom/shared/df50-names.md`, worked examples 1-16 and the clarifications the checker reaches): a `safe function` is safe
//! by an ALLOW list - its statements, the names it reads and the functions it calls.

use basic_check::{check_source, legacy_safe_names, Catalog, Diagnostic, FieldDetail, FileDetail, Options, Project};
use basic_syntax::codes::Severity;
use std::collections::BTreeMap;
use std::sync::Arc;

fn catalog() -> Catalog {
    let mut c = Catalog::default();
    let mut orders = FileDetail { name: "orders".into(), ..Default::default() };
    orders.fields.insert("amount".into(), FieldDetail { name: "amount".into(), ty: "number(2)".into(), ..Default::default() });
    orders.fields.insert("customer".into(), FieldDetail { name: "customer".into(), ty: "ref".into(), refto: Some("customers".into()), ..Default::default() });
    orders.fields.insert("qty".into(), FieldDetail { name: "qty".into(), ty: "integer".into(), group: Some("lines".into()), list: true, ..Default::default() });
    orders.groups.insert("lines".into(), ("lines".into(), vec!["qty".into()]));
    let mut customers = FileDetail { name: "customers".into(), ..Default::default() };
    customers.fields.insert("name".into(), FieldDetail { name: "name".into(), ty: "text".into(), ..Default::default() });
    customers.fields.insert("vat_rate".into(), FieldDetail { name: "vat_rate".into(), ty: "number(2)".into(), ..Default::default() });
    c.files.insert("orders".into(), ["amount", "customer", "qty", "lines"].iter().map(|s| s.to_string()).collect());
    c.files.insert("customers".into(), ["name", "vat_rate"].iter().map(|s| s.to_string()).collect());
    c.detail.insert("orders".into(), orders);
    c.detail.insert("customers".into(), customers);
    c
}

fn strict() -> Options {
    Options::default()
}

fn legacy() -> Options {
    Options { legacy_safe: true, ..Options::default() }
}

fn with_modules(mods: &[(&str, &str)]) -> Options {
    let mut m = BTreeMap::new();
    for (n, t) in mods {
        m.insert(n.to_string(), t.to_string());
    }
    Options { project: Project::from_sources(Arc::new(m)), ..Options::default() }
}

fn b274(src: &str, o: &Options) -> Vec<Diagnostic> {
    check_source("t.bas", src, o).into_iter().filter(|d| d.code == "B0274").collect()
}

fn show(ds: &[Diagnostic]) -> Vec<(u32, &'static str, String)> {
    ds.iter().map(|d| (d.line, d.code, d.message.clone())).collect()
}

fn clean(src: &str) {
    let d = b274(src, &strict());
    assert!(d.is_empty(), "{:?}\n{}", show(&d), src);
}

fn refused(src: &str, o: &Options, word: &str) -> Diagnostic {
    let d = b274(src, o);
    assert!(!d.is_empty(), "expected B0274 for:\n{}", src);
    d.into_iter().find(|x| x.message.contains(word)).unwrap_or_else(|| panic!("no B0274 containing {:?}: {:?}\n{}", word, show(&b274(src, o)), src))
}

#[test]
fn ex1_shared_and_a_changed_program_variable_is_refused_on_the_shared_line() {
    let d = refused("safe function s(n)\n   shared total\n   total = total + 1\n   return n\nend function\n", &strict(), "shared");
    assert_eq!(d.line, 2);
    assert!(d.message.contains("statement"), "{}", d.message);
}

#[test]
fn ex2_a_plain_function_is_not_called() {
    let src = "safe function a(n)\n   return plain(n)\nend function\n\nfunction plain(n)\n   return n\nend function\n";
    let d = refused(src, &strict(), "plain");
    assert!(d.message.contains("call"));
    assert!(!d.message.contains("statement"));
}

#[test]
fn ex3_a_safe_function_of_the_same_file_is_called() {
    clean("safe function a(n)\n   return b(n)\nend function\n\nsafe function b(n)\n   return n * 2\nend function\n");
}

#[test]
fn ex4_the_clock_says_take_the_value_once_and_pass_it() {
    let d = refused("safe function d(x)\n   return add_days(today(), x)\nend function\n", &strict(), "today");
    assert!(d.message.contains("take the value once"), "{}", d.message);
    assert!(d.message.contains("pass it"), "{}", d.message);
    // the capability stays: the value passed in
    clean("safe function d(t, x)\n   return add_days(t, x)\nend function\n");
}

#[test]
fn ex5_a_loop_over_a_list_it_was_given_is_clean() {
    clean("safe function f(l)\n   local t = 0\n   for each v in l\n      t += v\n   next v\n   return t\nend function\n");
}

#[test]
fn ex6_a_loop_over_a_catalog_file_is_a_read() {
    let src = "safe function g(n)\n   for each o in orders\n      n = n + 1\n   next o\n   return n\nend function\n";
    let d = refused(src, &strict(), "read");
    assert!(d.message.contains("orders"));
    let o = Options { catalog: Some(catalog()), ..Options::default() };
    let d = refused(src, &o, "file");
    assert!(d.message.contains("read"));
}

#[test]
fn ex7_a_ref_of_a_record_argument_is_refused_with_the_catalog_and_noted_without() {
    let o = Options { catalog: Some(catalog()), ..Options::default() };
    let d = refused("safe function h(o as orders)\n   return o.customer.name\nend function\n", &o, "ref");
    assert!(d.message.contains("read"));
    assert!(d.message.contains("argument"), "{}", d.message);
    // a stored field of the record is clean; so is a group's column
    assert!(b274("safe function h(o as orders)\n   return o.amount * 2\nend function\n", &o).is_empty());
    assert!(b274("safe function h(o as orders)\n   return count(o.lines.qty)\nend function\n", &o).is_empty());
    // the id of the ref is a value, not a followed ref
    assert!(b274("safe function h(o as orders)\n   return o.customer\nend function\n", &o).is_empty());
    // a `{ }` path on a record can follow a ref
    refused("safe function h(o as orders)\n   return o{'customer'}{'name'}\nend function\n", &o, "path");
    // without the catalog: no B0274 for the ref (o as orders stays B0163, C2), and the B0257 note
    let ds = check_source("t.bas", "safe function h(o as orders)\n   return o.customer.name\nend function\n", &strict());
    assert!(!ds.iter().any(|d| d.code == "B0274"), "{:?}", show(&ds));
    assert!(ds.iter().any(|d| d.code == "B0257"), "{:?}", show(&ds));
}

#[test]
fn ex8_print_is_a_refused_statement_as_before() {
    let d = refused("safe function k(n)\n   print n\n   return n\nend function\n", &strict(), "print");
    assert_eq!(d.line, 2);
    assert!(d.message.contains("statement"));
}

#[test]
fn ex10_for_each_by_a_plain_function_is_ordinary_code_outside_a_safe_function() {
    let src = "for each o in orders by vat(o.amount)\n   print o.id\nnext o\nend\nfunction vat(x)\n   return x\nend function\n";
    let ds = check_source("t.bas", src, &Options { catalog: Some(catalog()), ..Options::default() });
    assert!(!ds.iter().any(|d| d.code == "B0274" || d.code == "B0234"), "{:?}", show(&ds));
}

#[test]
fn ex11_an_assigned_name_is_its_own() {
    clean("safe function f(x)\n   y = x * 2\n   return y\nend function\n");
}

#[test]
fn ex12_session_is_a_read() {
    let d = refused("safe function t(x)\n   return x : session.user\nend function\n", &strict(), "session");
    assert!(d.message.contains("read"));
    refused("safe function t(x)\n   return x : @userno\nend function\n", &strict(), "read");
    // an `@` constant reads nothing
    clean("safe function t(x)\n   return x : @fm : @true\nend function\n");
}

#[test]
fn ex13_has_is_off_the_list_and_count_is_checked_when_it_runs() {
    let d = refused("safe function c(f, id)\n   return f..has(id)\nend function\n", &strict(), "has");
    assert!(d.message.contains("call"));
    refused("safe function c(f, id)\n   return has(f, id)\nend function\n", &strict(), "has");
    clean("safe function c(f)\n   return count(f)\nend function\n");
}

#[test]
fn ex14_an_early_return_is_clean() {
    clean("safe function m(n)\n   if n > 10 then return 0\n   return 2.5\nend function\n");
}

#[test]
fn the_three_messages_say_statement_call_and_read() {
    let s = refused("safe function a(n)\n   print n\n   return 1\nend function\n", &strict(), "statement");
    let c = refused("safe function a(n)\n   return rnd(5)\nend function\n", &strict(), "call");
    let r = refused("safe function a(n)\n   return total\nend function\n", &strict(), "read");
    for (m, others) in [(&s, ["call", "read"]), (&c, ["statement", "read"]), (&r, ["statement", "call"])] {
        for o in others {
            assert!(!m.message.contains(o), "{:?} should not contain {:?}", m.message, o);
        }
    }
}

#[test]
fn every_statement_not_on_the_list_is_refused() {
    for body in [
        "shared total\n   return 1",
        "common /x/ a\n   return 1",
        "$include syscom keys.h\n   return 1",
        "goto done\n   done:\n   return 1",
        "gosub done\n   return 1",
        "crt 'x'\n   return 1",
        "data 'x'\n   return 1",
        "readl v from orders, 'A'\n   return 1",
        "openpath '/tmp' to f else null\n   return 1",
        "opentemp 'x' to f else null\n   return 1",
        "loop\n      n = n + 1\n   repeat\n   return 1",
        "call other(n)\n   return 1",
        "execute 'LIST orders'\n   return 1",
        "x = read(orders, 'A')\n   return 1",
        "select orders to 1\n   return 1",
        "write n to orders, 'A'\n   return 1",
        "transaction\n      n = 1\n   end transaction\n   return 1",
        "stop\n   return 1",
    ] {
        let src = format!("safe function s(n)\n   {}\nend function\n", body);
        let d = b274(&src, &strict());
        let all = check_source("t.bas", &src, &strict());
        // a removed form keeps its own removal code (C9): it is refused either way
        assert!(!d.is_empty() || all.iter().any(|x| x.severity == Severity::Error), "not refused: {:?}\n{}", show(&all), src);
    }
}

#[test]
fn a_function_after_the_dots_is_judged_as_the_call() {
    refused("safe function a(x)\n   return x..today()\nend function\n", &strict(), "today");
    clean("safe function a(x)\n   return x..upcase()\nend function\n");
}

#[test]
fn a_computed_callee_is_refused() {
    refused("safe function a(x, nm)\n   return @nm(x)\nend function\n", &strict(), "call");
}

#[test]
fn what_it_owns_it_may_read_and_a_const_of_the_file_too() {
    clean("const vat = 20\nsafe function a(x)\n   return x * (100 + vat) / 100\nend function\n");
    clean("safe function a(x)\n   local y = 1\n   for i = 1 to x\n      y = y + i\n   next i\n   return y\nend function\n");
    clean("safe function a(x)\n   try\n      throw 'bad'\n   catch 'bad' as err\n      return 1\n   end try\n   return x\nend function\n");
    clean("safe function a(l)\n   local out = []\n   for each v in l\n      add out, v * 2\n   next v\n   return out\nend function\n");
    clean("safe function a(x)\n   begin case\n      case x > 1\n         return 1\n      case else\n         return 2\n   end case\nend function\n");
    clean("safe function a(l)\n   return count(v in l where v > 1)\nend function\n");
    clean("safe function a(x)\n   return format(x, 'money', decimals = 2)\nend function\n");
}

#[test]
fn a_name_of_the_program_is_not_read() {
    refused("rate = 5\nsafe function a(x)\n   return x * rate\nend function\n", &strict(), "rate");
}

#[test]
fn a_parameter_named_like_a_file_is_the_parameter() {
    let o = Options { catalog: Some(catalog()), ..Options::default() };
    assert!(b274("safe function a(orders)\n   return count(orders)\nend function\n", &o).is_empty());
}

#[test]
fn a_safe_function_of_a_used_module_may_be_called_and_a_plain_one_not() {
    let o = with_modules(&[("pricing", "safe function with_vat(x)\n   return x * 1.2\nend function\n\nfunction label(x)\n   return x\nend function\n")]);
    assert!(b274("use pricing\nsafe function a(x)\n   return with_vat(x)\nend function\n", &o).is_empty());
    refused("use pricing\nsafe function a(x)\n   return label(x)\nend function\n", &o, "label");
    // a used module whose own safe function is not safe is told where it is called
    let o = with_modules(&[("bad", "safe function peek(x)\n   shared total\n   return x\nend function\n")]);
    let d = b274("use bad\nprint peek(1)\n", &o);
    assert!(d.iter().any(|x| x.line == 2 && x.message.contains("peek")), "{:?}", show(&d));
}

#[test]
fn b0274_explains_the_allowed_statements_and_b0282_is_registered() {
    let c = basic_check::codes::lookup("B0274").expect("B0274");
    for w in ["begin case", "for each", "return", "throw", "try", "`add`", "`remove`", "`local`", "`const`", "today"] {
        assert!(c.explanation.contains(w), "{}", w);
    }
    let w = basic_check::codes::lookup("B0282").expect("B0282");
    assert_eq!(w.severity, Severity::Warning);
    assert!(w.explanation.contains("shared"));
    assert!(!basic_check::CATALOG_CODES.contains(&"B0282") && !basic_check::catalog_dependent("B0282"));
}

#[test]
fn ex9_legacy_safe_makes_the_new_rules_a_warning_and_keeps_the_old_deny_list_an_error() {
    let src = "safe function s(n)\n   shared total\n   total = total + 1\n   return n\nend function\n";
    let ds = check_source("t.bas", src, &legacy());
    assert!(ds.iter().any(|d| d.code == "B0282" && d.severity == Severity::Warning && d.line == 2), "{:?}", show(&ds));
    assert!(!ds.iter().any(|d| d.code == "B0274"), "{:?}", show(&ds));
    // the same text, strict
    assert!(b274(src, &strict()).iter().any(|d| d.line == 2));
    // a plain call, the clock and `has` are the new rules too
    for body in ["return plain(n)", "return today()", "return has(n, 1)", "return session.user"] {
        let s = format!("safe function s(n)\n   {}\nend function\nfunction plain(n)\n   return n\nend function\n", body);
        let ds = check_source("t.bas", &s, &legacy());
        assert!(ds.iter().any(|d| d.code == "B0282"), "{}: {:?}", body, show(&ds));
        assert!(!ds.iter().any(|d| d.code == "B0274"), "{}: {:?}", body, show(&ds));
    }
    // a hit of the old deny list stays an error
    for body in ["print n", "x = read(orders, 'A')"] {
        let s = format!("safe function s(n)\n   {}\n   return n\nend function\n", body);
        let ds = check_source("t.bas", &s, &legacy());
        assert!(ds.iter().any(|d| d.code == "B0274" && d.severity == Severity::Error), "{}: {:?}", body, show(&ds));
    }
    // the names the compiler leaves unmarked
    let names = legacy_safe_names("t.bas", src, &legacy());
    assert!(names.contains("s"), "{:?}", names);
    assert!(legacy_safe_names("t.bas", src, &strict()).is_empty());
    let ok = "safe function s(n)\n   return n\nend function\n";
    assert!(legacy_safe_names("t.bas", ok, &legacy()).is_empty());
}

#[test]
fn legacy_safe_reaches_a_function_of_a_used_module() {
    let o = Options { legacy_safe: true, ..with_modules(&[("bad", "safe function peek(x)\n   shared total\n   return x\nend function\n")]) };
    let ds = check_source("t.bas", "use bad\nprint peek(1)\n", &o);
    assert!(ds.iter().any(|d| d.code == "B0282" && d.line == 2), "{:?}", show(&ds));
    assert!(!ds.iter().any(|d| d.code == "B0274"), "{:?}", show(&ds));
    assert!(legacy_safe_names("t.bas", "use bad\nprint peek(1)\n", &o).contains("peek"));
}

#[test]
fn the_statements_with_no_removal_code_of_their_own_are_b0274() {
    for (body, word) in [
        ("shared total\n   return 1", "shared"),
        ("call other(n)\n   return 1", "call"),
        ("execute 'LIST orders'\n   return 1", "execute"),
        ("write n to orders, 'A'\n   return 1", "write"),
        ("transaction\n      n = 1\n   end transaction\n   return 1", "transaction"),
        ("stop\n   return 1", "stop"),
        ("x = read(orders, 'A')\n   return 1", "read"),
    ] {
        let src = format!("safe function s(n)\n   {}\nend function\n", body);
        let d = b274(&src, &strict());
        assert!(d.iter().any(|x| x.message.contains(word)), "{:?}\n{}", show(&d), src);
    }
}

#[test]
fn a_formula_calling_a_newly_refused_safe_function_is_reported_at_its_line() {
    // C3: `wmv basic check --project` reads formulas/FILE.bas; the function is refused strictly and a warning (B0282) when rebuilt
    let module = "safe function vat(x)\n   shared rate\n   return x * rate\nend function\n";
    let formulas = "use fns\nformula fee as number(2)\n   return vat(amount)\nend formula\n";
    let o = Options { catalog: Some(catalog()), ..with_modules(&[("fns", module)]) };
    let ds = check_source("formulas/orders.bas", formulas, &o);
    assert!(ds.iter().any(|d| d.code == "B0274" && d.line == 3), "{:?}", show(&ds));
    let o = Options { legacy_safe: true, ..o };
    let ds = check_source("formulas/orders.bas", formulas, &o);
    assert!(!ds.iter().any(|d| d.code == "B0274"), "{:?}", show(&ds));
}

#[test]
fn convert_lists_a_refused_safe_function_and_never_removes_safe_or_rewrites_the_body() {
    let src = "safe function s(n)\n   shared total\n   total = total + 1\n   return n\nend function\n";
    let r = basic_check::convert::convert_source("t.bas", src, &strict(), None);
    assert!(r.text.contains("safe function s"), "{}", r.text);
    assert!(r.text.contains("shared total") && r.text.contains("total = total + 1"), "{}", r.text);
    assert!(r.reports.iter().any(|x| x.code == "B0274" && x.line == 2), "{:?}", r.reports);
    let r = basic_check::convert::convert_source("t.bas", src, &legacy(), None);
    assert!(r.reports.iter().any(|x| x.code == "B0282" && x.line == 2), "{:?}", r.reports);
}

#[test]
fn a_where_calls_only_the_one_list() {
    // `has` is off the list for a `where` too
    let src = "for each o in orders where has(o.tags, 'x')\n   print o.id\nnext o\n";
    let ds = check_source("t.bas", src, &Options { catalog: Some(catalog()), ..Options::default() });
    assert!(ds.iter().any(|d| d.code == "B0234"), "{:?}", show(&ds));
    let src = "for each o in orders where round(o.amount, 0) > 1\n   print o.id\nnext o\n";
    let ds = check_source("t.bas", src, &Options { catalog: Some(catalog()), ..Options::default() });
    assert!(!ds.iter().any(|d| d.code == "B0234"), "{:?}", show(&ds));
}

#[test]
fn p1_assigning_through_the_session_is_refused_in_a_safe_function() {
    for body in ["add session.tags, 'x'", "remove session.tags[1]", "session.tags = 'x'"] {
        let src = format!("safe function s(n)\n   {}\n   return n\nend function\n", body);
        let d = refused(&src, &strict(), "session");
        assert_eq!(d.line, 2, "{}", body);
    }
    // a name of its own that merely contains the word stays fine
    clean("safe function s(n)\n   local sessions = 1\n   return n + sessions\nend function\n");
}

#[test]
fn p2_a_catalog_path_with_a_literal_names_the_file() {
    let d = refused("safe function s(n)\n   f = catalog{'orders'}\n   return n\nend function\n", &strict(), "orders");
    assert!(d.message.contains("`orders`"), "{}", d.message);
    // a computed argument still names `catalog`
    refused("safe function s(n, nm)\n   f = catalog{nm}\n   return n\nend function\n", &strict(), "catalog");
}

#[test]
fn p3_a_computed_member_whose_formula_follows_a_ref_is_a_read() {
    let mut c = catalog();
    let orders = c.detail.get_mut("orders").unwrap();
    orders.fields.insert("cust_name".into(), FieldDetail { name: "cust_name".into(), ty: "text".into(), computed: true, ..Default::default() });
    orders.fields.insert("amount_x2".into(), FieldDetail { name: "amount_x2".into(), ty: "number(2)".into(), computed: true, ..Default::default() });
    basic_check::mark_follows_ref(&mut c, "orders", &[("cust_name".into(), "customer.name".into()), ("amount_x2".into(), "amount * 2".into())]);
    let o = Options { catalog: Some(c), ..Options::default() };
    let d = refused("safe function h(o as orders)\n   return o.cust_name\nend function\n", &o, "cust_name");
    assert!(d.message.contains("read") || d.message.contains("computed member"), "{}", d.message);
    // a computed member that stays inside the record is fine
    assert!(b274("safe function h(o as orders)\n   return o.amount_x2\nend function\n", &o).is_empty());
}

#[test]
fn p4_a_formulas_file_of_a_project_on_disk_reports_the_refused_safe_function_at_the_formula() {
    let dir = std::path::PathBuf::from(format!("/tmp/wmv-df50-p4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("programs")).unwrap();
    std::fs::create_dir_all(dir.join("formulas")).unwrap();
    std::fs::write(dir.join("programs/vatmod.bas"), "safe function vat(n) as number\n   return dbl(n) + 1\nend function\nfunction dbl(n)\n   return n * 2\nend function\n").unwrap();
    let formulas = "use vatmod\nformula fee as number\n   return vat(amount)\nend formula\n";
    std::fs::write(dir.join("formulas/orders.bas"), formulas).unwrap();
    let o = Options { catalog: Some(catalog()), project: Project::new(Some(dir.clone())), ..Options::default() };
    let ds = check_source("formulas/orders.bas", formulas, &o);
    let hit: Vec<_> = ds.iter().filter(|d| d.code == "B0274").collect();
    assert_eq!(hit.len(), 1, "{:?}", show(&ds));
    assert!(hit[0].line >= 2 && hit[0].line <= 4, "{}", hit[0].line);
    // rebuilt as an older deployment: the warning, not the error
    let o = Options { legacy_safe: true, ..o };
    let ds = check_source("formulas/orders.bas", formulas, &o);
    assert!(!ds.iter().any(|d| d.code == "B0274"), "{:?}", show(&ds));
    assert!(ds.iter().any(|d| d.code == "B0282"), "{:?}", show(&ds));
    let _ = std::fs::remove_dir_all(&dir);
}
