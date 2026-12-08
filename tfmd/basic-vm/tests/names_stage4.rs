// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! Names stage 4 at run time: routines (`function` / `subroutine`, locals by default, `shared`, `byref`, named arguments, a module's
//! statements), `try ... catch 'code' as err` with `err.code` / `err.message` / `err.field` / `err.line`, the two code families, `throw`
//! and the registry's `value.*` codes.  The programs are in the NEW language and are compiled as they are written.

mod common;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::harness::*;
use basic_vm::*;
use common::*;
use std::sync::Arc;

fn db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    let f = |n: &str, t: FieldType, c: bool| FieldInfo { name: n.into(), ty: t, checked: c };
    let sh = |list: bool, group: Option<&str>, refto: Option<&str>| FieldShape { list, group: group.map(String::from), refto: refto.map(String::from) };
    cat.add_shaped(
        "orders",
        vec![f("odate", FieldType::Date, false), f("amount", FieldType::Number { scale: 2 }, true), f("status", FieldType::Text, false)],
        vec![sh(false, None, None), sh(false, None, None), sh(false, None, None)],
    );
    MemDb::new(cat)
}

fn put(d: &MemDb, name: &str, id: &str, rec: &str) {
    let ks = d.catalog.file(name).unwrap().keyspace;
    let mut s = d.session();
    s.write(ks, id.as_bytes(), rec.as_bytes()).unwrap();
}

fn go(src: &str, d: Option<&MemDb>) -> Run {
    let prog = match compile("t.bas", src, &CompileOptions::default()) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|x| x.text()).collect::<Vec<_>>().join("\n")),
    };
    let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    if let Some(d) = d {
        vm.set_db(d.context());
    }
    let result = vm.run();
    Run { result, out: buf.text(), vm }
}

fn ok(src: &str) -> String {
    let r = go(src, None);
    match r.result {
        Ok(Outcome::Finished) => r.out,
        o => panic!("{:?} (output {:?})", o, r.out),
    }
}

fn stops(src: &str) -> RunError {
    let r = go(src, None);
    match r.result {
        Err(e) => e,
        o => panic!("expected an error, got {:?} (output {:?})", o, r.out),
    }
}

fn refused(src: &str) -> Vec<String> {
    match compile("t.bas", src, &CompileOptions::default()) {
        Ok(_) => panic!("expected a compile error for {:?}", src),
        Err(ds) => ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect(),
    }
}

// ---------------------------------------------------------------- routines (rows 144, 149, 150, 153, 156)

#[test]
fn a_function_and_a_subroutine_are_written_inline_and_closed_by_their_own_word() {
    let src = "print twice(4)\ncall hello('you')\nfunction twice(n) as number\n   return n * 2\nend function\nsubroutine hello(who)\n   print 'hi ':who\nend subroutine\n";
    assert_eq!(ok(src), "8\nhi you\n");
}

#[test]
fn a_routines_assigned_names_are_its_own() {
    // `leaky()` sets `x`: the caller's `x` is left alone
    let src = "x = 1\ncall leaky()\nprint x\nsubroutine leaky()\n   x = 99\n   print x\nend subroutine\n";
    assert_eq!(ok(src), "99\n1\n");
}

#[test]
fn shared_reaches_the_programs_variables() {
    let src = "total = 0\ncall bump(5)\ncall bump(7)\nprint total\nsubroutine bump(n)\n   shared total\n   total = total + n\nend subroutine\n";
    assert_eq!(ok(src), "12\n");
}

#[test]
fn arguments_go_by_value_and_byref_changes_the_callers_variable() {
    let src = "a = 10\nt = 0\ncall bump(a, t)\nprint a:' ':t\nsubroutine bump(n, byref total)\n   n = n + 1\n   total = total + n\nend subroutine\n";
    assert_eq!(ok(src), "10 11\n");
}

#[test]
fn a_function_returns_a_number_when_it_says_as_number() {
    // 0.20 is 0.2 once it is a number
    let src = "print vat_rate('GB')\nprint vat_rate('US')\nsafe function vat_rate(country as text) as number\n   if country in ['GB', 'FR'] then return 0.20\n   return 0\nend function\n";
    assert_eq!(ok(src), "0.2\n0\n");
}

#[test]
fn name_equals_expr_in_an_argument_list_is_always_a_named_argument() {
    let src = "a = 1\nb = 2\nprint pair(a = 5, b = 6)\nprint a:' ':b\nprint same((a = b), 0)\nfunction pair(a, b) as text\n   return a:'-':b\nend function\nfunction same(c, d) as text\n   return c:'/':d\nend function\n";
    assert_eq!(ok(src), "5-6\n1 2\n0/0\n");
}

#[test]
fn a_modules_statements_run_where_it_is_used_and_its_routines_reach_them_with_shared() {
    let dir = std::env::temp_dir().join(format!("tfmd-s4-{}-mod", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("helpers.bas"),
        "total = 0\nconst vat = 20\nsubroutine bump(n)\n   shared total\n   total = total + n\nend subroutine\nfunction pair(a, b) as text\n   return a:'-':b\nend function\nsafe function with_vat(x) as number\n   return x * (100 + vat) / 100\nend function\n",
    )
    .unwrap();
    let main = "use helpers\ncall bump(5)\ncall bump(7)\nprint total\nprint pair(a = 5, b = 6)\nprint with_vat(100)\nx = 3\nprint x..with_vat\n";
    let mpath = dir.join("main_prog.bas");
    std::fs::write(&mpath, main).unwrap();
    let mut o = CompileOptions::default();
    o.check.project = basic_check::Project::new(Some(dir.clone()));
    o.check.path = Some(mpath.clone());
    let prog = match compile(&mpath.to_string_lossy(), main, &o) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("{:?}", ds.iter().map(|d| d.text()).collect::<Vec<_>>()),
    };
    let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.run().unwrap();
    assert_eq!(buf.text(), "12\n5-6\n120\n3.6\n");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- the refusals (rows 144-157, 173)

#[test]
fn the_old_routine_forms_are_refused_naming_the_new_one() {
    // a function that can end without return: B0195, on every path
    assert!(refused("print f(1)\nfunction f(a) as number\n   print a\nend function\n").iter().any(|m| m.starts_with("B0195")));
    // a routine closed by a bare end or by return
    let e = refused("call h()\nsubroutine h()\n   print 1\n   return\nend\n");
    assert!(e.iter().any(|m| m.contains("end subroutine")), "{:?}", e);
    // trailing pure, local, in (`byval` is a word again: DF-49)
    assert!(refused("print f(1)\nfunction f(a) as number pure\n   return a\nend function\n").iter().any(|m| m.starts_with("B0242") && m.contains("safe")));
    assert!(refused("call h()\nlocal subroutine h()\n   print 1\nend\n").iter().any(|m| m.starts_with("B0241") && m.contains("local")));
    assert!(refused("subroutine h(n in)\n   print n\nend subroutine\ncall h(1)\n").iter().any(|m| m.starts_with("B0243") && m.contains("byref")));
    // a name of the program read in a routine without shared
    assert!(refused("total = 0\ncall h()\nsubroutine h()\n   print total\nend subroutine\n").iter().any(|m| m.starts_with("B0244") && m.contains("shared")));
    // an unknown argument name; byref on a safe function
    assert!(refused("print pair(c = 5, b = 6)\nfunction pair(a, b) as text\n   return a:'-':b\nend function\n").iter().any(|m| m.starts_with("B0167") && m.contains("PAIR")));
    assert!(refused("safe function f(byref a) as number\n   return a\nend function\nx = 1\nprint f(x)\n").iter().any(|m| m.to_ascii_lowercase().contains("byref")));
    // a routine named like a built-in function; an enum and a function of one name
    assert!(refused("print len(1)\nfunction len(x) as number\n   return x\nend function\n").iter().any(|m| m.starts_with("B0247") && m.to_ascii_lowercase().contains("len")));
    assert!(refused("enum st\n   a, b\nend enum\nst = 5\nprint st\n").iter().any(|m| m.starts_with("B0248")));
    // a safe function that is given a record untyped
    assert!(refused("print f(1)\nsafe function f(o) as number\n   return o.amount\nend function\n").iter().any(|m| m.starts_with("B0249") && m.contains("as")));
    // a bare end among the new closers
    assert!(refused("x = 1\nif x = 1 then\n   print 1\nend if\nif x = 2 then\n   print 2\nend\n").iter().any(|m| m.starts_with("B0240") && m.contains("end if")));
    // the old error forms
    assert!(refused("try\n   throw 'shop.oops'\ncatch shop.oops\n   print 1\nend try\n").iter().any(|m| m.starts_with("B0246") && m.contains("as err")));
    assert!(refused("try\n   throw 'shop.oops'\ncatch as err\n   print @exception\nend try\n").iter().any(|m| m.contains("err.code")));
    assert!(refused("print @logname\n").iter().any(|m| m.contains("session.user")));
    assert!(refused("print @fm\n").iter().any(|m| m.contains("fm")));
}

#[test]
fn a_forged_error_code_is_refused_when_it_is_written_and_when_it_is_built() {
    for (code, word) in [("record.x", "record"), ("sys.x", "sys"), ("permission.denied", "permission")] {
        let e = refused(&format!("throw '{}', 'm'\n", code));
        assert!(e.iter().any(|m| m.starts_with("B0245") && m.contains(word) && m.contains("own")), "{:?}", e);
    }
    let e = stops("c = 'record'\ntry\n   throw c : '.x', 'm'\ncatch 'sys.*' as err\n   print 'no'\nend try\n");
    assert_eq!(e.code, "throw.forged_code");
    // the project's own word is fine
    assert_eq!(ok("try\n   throw 'shop.oops', 'no stock'\ncatch 'shop.oops' as err\n   print err.code:' ':err.message\nend try\n"), "shop.oops no stock\n");
}

// ---------------------------------------------------------------- errors (rows 159, 160, 165, 166, 167)

#[test]
fn the_caught_error_is_a_value_with_code_message_field_and_line() {
    let src = "try\n   x = 'twelve' + 1\ncatch as err\n   print err.code\n   print err.message\n   print err.line\n   print err.field = ''\nend try\n";
    let out = ok(src);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "value.not_number");
    assert!(lines[1].contains("twelve"), "{}", out);
    assert_eq!(lines[2], "2");
    assert_eq!(lines[3], "1");
}

#[test]
fn a_catch_names_the_code_it_takes_with_its_family_prefix() {
    let src = "try\n   throw 'shop.credit.limit', 'over'\ncatch 'shop.credit' as err\n   print 'family ':err.code\nend try\ntry\n   throw 'shop.other'\ncatch 'shop.credit.limit' as err\n   print 'no'\ncatch 'shop' as err\n   print 'second ':err.code\nend try\n";
    assert_eq!(ok(src), "family shop.credit.limit\nsecond shop.other\n");
}

#[test]
fn the_value_codes_are_the_registrys_and_a_bare_catch_takes_them() {
    let src = "try\n   x = 'twelve' + 1\ncatch as err\n   print err.code\nend try\ntry\n   y = add_days('not a date', 1)\ncatch as err\n   print err.code\nend try\ntry\n   s = 'abc'\n   z = s..year\ncatch as err\n   print err.code\nend try\ntry\n   c = { a: 1 }\n   q = c{'b'}\ncatch as err\n   print err.code\nend try\n";
    assert_eq!(ok(src), "value.not_number\nvalue.not_date\nvalue.not_date\ncollection.no_element\n");
}

#[test]
fn date_arithmetic_met_at_run_time_is_value_wrong_kind_naming_add_days() {
    let src = "d = parse('2026-11-23', 'date')\ntry\n   x = d + 1\ncatch as err\n   print err.code\n   print err.message\nend try\n";
    let out = ok(src);
    assert!(out.starts_with("value.wrong_kind\n") && out.contains("add_days"), "{}", out);
}

#[test]
fn a_list_compared_with_one_value_is_value_wrong_kind_naming_any() {
    let src = "c = { tags: ['red', 'blue'] }\ntry\n   if c.tags = 'red' then print 1\ncatch as err\n   print err.code\n   print err.message\nend try\n";
    let out = ok(src);
    assert!(out.starts_with("value.wrong_kind\n") && out.contains("any"), "{}", out);
}

#[test]
fn a_bare_catch_never_takes_a_sys_code_but_a_named_catch_does() {
    // a division by zero is the program's own mistake: a bare catch leaves it, the run stops
    let e = stops("try\n   x = 1 / 0\ncatch as err\n   print 'bare'\nend try\nprint 'after'\n");
    assert_eq!(e.code, "sys.program.div_zero");
    assert_eq!(ok("try\n   x = 1 / 0\ncatch 'sys.*' as err\n   print err.code\nend try\n"), "sys.program.div_zero\n");
    assert_eq!(ok("try\n   x = 1 / 0\ncatch 'sys.program.div_zero' as err\n   print 'named'\nend try\n"), "named\n");
}

#[test]
fn endless_recursion_ends_with_the_call_limit_that_only_a_named_catch_takes() {
    let f = "function down(n) as number\n   return down(n + 1)\nend function\n";
    let e = stops(&format!("{}try\n   x = down(1)\ncatch as err\n   print 'bare'\nend try\n", f));
    assert_eq!(e.code, "sys.limit.call_depth");
    assert_eq!(ok(&format!("{}try\n   x = down(1)\ncatch 'sys.limit.call_depth' as err\n   print err.code\nend try\n", f)), "sys.limit.call_depth\n");
}

#[test]
fn a_record_that_is_not_there_and_a_field_that_is_not_one_reach_catch_with_their_words() {
    let d = db();
    put(&d, "orders", "O1", "20261123\u{1d}100.00\u{1d}OPEN");
    let r = go("try\n   o = read(orders, 'NOPE')\ncatch 'record.missing' as err\n   print err.code\n   print err.message\nend try\n", Some(&d));
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert!(r.out.starts_with("record.missing\n") && r.out.contains("orders"), "{}", r.out);
    let r = go("o = read(orders, 'O1')\ntry\n   x = o.statuss\ncatch as err\n   print err.code\n   print err.field\n   print err.message\nend try\n", Some(&d));
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert!(r.out.starts_with("field.unknown\nstatuss\n") && r.out.contains("status"), "{}", r.out);
}

#[test]
fn a_checked_field_refuses_a_wrong_value_with_record_invalid_and_the_field() {
    let d = db();
    put(&d, "orders", "O1", "20261123\u{1d}100.00\u{1d}OPEN");
    let r = go("o = read(orders, 'O1')\no.amount = 'twelve'\ntry\n   write o\ncatch 'record.invalid' as err\n   print err.code\n   print err.field\nend try\n", Some(&d));
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert_eq!(r.out, "record.invalid\namount\n");
}

#[test]
fn a_record_assigned_an_invalid_member_is_still_a_record_and_writes() {
    let d = db();
    put(&d, "orders", "O1", "20261123\u{1d}100.00\u{1d}OPEN");
    // `odate` is an unchecked date field: the Invalid value is kept as its original text and counted
    let r = go("o = read(orders, 'O1')\no.odate = parse('twelve', 'date')\nwrite o\nprint 'written'\n", Some(&d));
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert_eq!(r.out, "written\n");
    let c = r.vm.invalid_counts();
    assert_eq!((c.made, c.written), (1, 1), "{:?}", c);
}

#[test]
fn finally_runs_with_the_new_forms() {
    let src = "try\n   throw 'shop.a', 'm'\ncatch 'shop.a' as err\n   print 'caught ':err.code\nfinally\n   print 'always'\nend try\nprint 'after'\n";
    assert_eq!(ok(src), "caught shop.a\nalways\nafter\n");
}

#[test]
fn if_else_end_if_is_the_block_form() {
    assert_eq!(ok("x = 2\nif x = 1 then\n   print 'one'\nelse\n   print 'other'\nend if\nprint 'done'\n"), "other\ndone\n");
    // an inner if does not take the outer else
    assert_eq!(ok("x = 1\ny = 2\nif x = 1 then\n   if y = 1 then\n      print 'a'\n   end if\nelse\n   print 'b'\nend if\nprint 'done'\n"), "done\n");
}
