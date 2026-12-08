// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! Names stage 4 (rows 144-180 of cleanroom/shared/basic-2b2-names.md): the one routine grammar, locals by default and `shared`, the
//! marks of a parameter, `try ... catch 'code' as err`, a developer's own error codes, and the converter's rewrite of every old form.

use basic_check::convert::convert_source;
use basic_check::{check_source, Catalog, Diagnostic, Options};
use basic_syntax::codes::Severity;

const CATALOG: &str = r#"{"time_zone":"UTC","files":[
 {"name":"orders","fields":[
   {"name":"status","position":1,"type":"text","shape":"single"},
   {"name":"product","position":2,"type":"text","shape":"multi","group":"lines"},
   {"name":"qty","position":3,"type":"integer","shape":"multi","group":"lines"}],
  "relationships":[],"groups":[{"name":"lines","members":["product","qty"]}],"reverse_relationships":[]}]}"#;

fn catalog() -> Catalog {
    let dir = std::env::temp_dir().join(format!("tfmd-names4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("catalog.json");
    std::fs::write(&p, CATALOG).unwrap();
    let c = Catalog::load(&p).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    c
}

fn errs(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

fn errs_cat(src: &str) -> Vec<Diagnostic> {
    let o = Options { catalog: Some(catalog()), ..Default::default() };
    check_source("t.bas", src, &o).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

fn says(src: &str, code: &str, words: &[&str]) {
    let e = errs(src);
    let d = e.iter().find(|d| d.code == code).unwrap_or_else(|| panic!("{:?}: no {} in {:?}", src, code, e.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>()));
    for w in words {
        assert!(d.message.contains(w), "{}: {:?} is missing from {:?}", code, w, d.message);
    }
}

fn clean(src: &str) {
    let e = errs(src);
    assert!(e.is_empty(), "{:?} should be clean: {:?}", src, e.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>());
}

fn convert(src: &str) -> String {
    convert_source("t.bas", src, &Options::default(), None).text
}

#[test]
fn row_144_the_routine_grammar_is_function_and_subroutine_closed_by_their_own_word() {
    clean("print twice(2)\ncall hi('x')\nfunction twice(n) as number\n   return n * 2\nend function\nsubroutine hi(who)\n   print who\nend subroutine\n");
    // a function must return on every path, the line is the function's
    let e = errs("print f(1)\nfunction f(a) as number\n   if a > 1 then return 1\nend function\n");
    let d = e.iter().find(|d| d.code == "B0195").expect("B0195");
    assert_eq!(d.line, 2);
    assert!(d.message.contains("every path"), "{}", d.message);
    clean("print f(1)\nfunction f(a) as number\n   if a > 1 then\n      return 1\n   else\n      return 2\n   end if\nend function\n");
}

#[test]
fn row_145_a_bare_end_among_the_new_closers_is_refused_naming_the_block() {
    says("x = 1\nif x = 1 then\n   print 1\nend if\nif x = 2 then\n   print 2\nend\n", "B0240", &["end if"]);
    says("try\n   throw 'shop.x'\ncatch 'shop.x' as err\n   print 1\nend\n", "B0240", &["end try"]);
    says("call h()\nsubroutine h()\n   print 1\nend subroutine\nfunction f() as number\n   return 1\nend\n", "B0012", &["end function"]);
    says("call h()\nfunction f() as number\n   return 1\nend\nsubroutine h()\n   print 1\nend subroutine\n", "B0012", &["end function"]);
    // every program is the current language (names s2c, 30 Nov 2026): one that never uses a new closer is refused too, and the
    // converter is what writes the closer
    says("x = 1\nif x = 1 then\n   print 1\nend\n", "B0240", &["end if"]);
    let t = convert("x = 1\nif x = 1 then\n   print 1\nend\n");
    assert!(t.contains("end if") && errs(&t).is_empty(), "{}", t);
    // ... and one that has begun to use them is converted to the rest: a bare `end` before `else` goes, the last one is `end if`
    let t = convert("x = 1\nif x = 1 then\n   print 1\nend else\n   print 2\nend\ntry\n   throw 'a.b'\ncatch 'a.b' as err\n   print 3\nend\n");
    assert!(t.contains("else") && t.contains("end if") && t.contains("end try") && !t.contains("end else"), "{}", t);
}

#[test]
fn rows_146_to_148_the_old_routine_forms_are_refused() {
    says("print f(1)\nfunction f(a) as number pure\n   return a\nend function\n", "B0242", &["safe"]);
    says("call h()\nlocal subroutine h()\n   print 1\nend\n", "B0241", &["local"]);
    says("call h()\nsubroutine h()\n   print 1\n   return\nend\n", "B0012", &["end subroutine"]);
    // the routine closed by `end subroutine` after a `return` is a routine written the one way: only the bare `end` is refused
    clean("call h()\nsubroutine h()\n   print 1\n   return\nend subroutine\n");
}

#[test]
fn rows_149_to_151_locals_by_default_and_shared() {
    clean("total = 0\ncall bump(1)\nprint total\nsubroutine bump(n)\n   shared total\n   total = total + n\nend subroutine\n");
    says("total = 0\ncall show_it()\nsubroutine show_it()\n   print total\nend subroutine\n", "B0244", &["shared"]);
    // the line is the line that reads
    let e = errs("total = 0\ncall show_it()\nsubroutine show_it()\n   print total\nend subroutine\n");
    assert_eq!(e.iter().find(|d| d.code == "B0244").unwrap().line, 4);
    // a name the routine assigns is its own
    clean("total = 0\ncall h()\nprint total\nsubroutine h()\n   total = 5\n   print total\nend subroutine\n");
}

#[test]
fn rows_153_to_157_the_marks_and_the_named_arguments() {
    // DF-49: `byval` is a word again (optional, by value); `in` / `out` / `inout` stay gone
    clean("subroutine h(byval n)\n   print n\nend subroutine\ncall h(1)\n");
    says("subroutine h(n out)\n   print n\nend subroutine\ncall h(1)\n", "B0243", &["byref"]);
    clean("subroutine h(byref n)\n   n = 1\nend subroutine\nx = 0\ncall h(x)\nprint x\n");
    let e = errs("safe function f(byref a) as number\n   return a\nend function\nx = 1\nprint f(x)\n");
    let d = e.iter().find(|d| d.message.to_ascii_lowercase().contains("byref")).expect("byref");
    assert_eq!(d.line, 1);
    says("print pair(c = 5, b = 6)\nfunction pair(a, b) as text\n   return a:'-':b\nend function\n", "B0167", &["PAIR"]);
    clean("a = 1\nb = 2\nprint pair(x = 5, y = 6)\nprint pair((a = b), 0)\nfunction pair(x, y) as text\n   return x:'-':y\nend function\n");
}

#[test]
fn row_158_parameter_types_name_a_file_a_groups_row_or_file() {
    clean_cat("o = read(orders, 'O1')\ncall mark(o)\nsubroutine mark(o as orders)\n   print o.status\nend subroutine\n");
    clean_cat("o = read(orders, 'O1')\nfor each line in o.lines\n   call row(line)\nnext line\nsubroutine row(l as orders.lines)\n   print l.qty\nend subroutine\n");
    let e = errs_cat("subroutine row(l as orders.nothing)\n   print 1\nend subroutine\n");
    assert!(e.iter().any(|d| d.code == "B0163"), "{:?}", e.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    clean("subroutine takes(f as file)\n   print 'file'\nend subroutine\n");
}

fn clean_cat(src: &str) {
    let e = errs_cat(src);
    assert!(e.is_empty(), "{:?} should be clean: {:?}", src, e.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>());
}

#[test]
fn rows_159_to_164_errors() {
    clean("try\n   throw 'shop.oops', 'no stock'\ncatch 'shop.oops' as err\n   print err.code:err.message:err.field:err.line\nend try\ntry\n   x = 1\ncatch as err\n   print err.code\nend try\n");
    says("try\n   throw 'shop.oops'\ncatch shop.oops\n   print 1\nend try\n", "B0246", &["as err", "'shop.oops'"]);
    says("try\n   throw 'shop.oops'\ncatch as err\n   print @exception\nend try\n", "B0203", &["err.code"]);
    says("throw 'record.x', 'm'\n", "B0245", &["record", "own"]);
    says("throw 'sys.x', 'm'\n", "B0245", &["sys"]);
    clean("throw 'shop.x', 'm'\n");
    says("print @logname\n", "B0203", &["session.user"]);
    says("print @who\n", "B0203", &["session.user"]);
    says("print @fm\n", "B0203", &["fm"]);
}

#[test]
fn row_168_a_condition_of_a_known_number_or_text_names_the_comparison() {
    says("x = 'abc'\nif len(x) then print 1\n", "B0250", &["> 0"]);
    says("x = 'abc'\nif upcase(x) then print 1\n", "B0250", &["<> ''"]);
    says("if 5 then print 1\n", "B0250", &["> 0"]);
    clean("x = 'abc'\nif len(x) > 0 and x <> '' then print 1\nflag = 1\nif flag then print 2\nif 1 then print 3\n");
}

#[test]
fn row_169_text_added_with_plus_names_the_colon() {
    says("n = 3\nprint 'Total: ' + n\n", "B0251", &[":", "$'"]);
    clean("n = 3\nprint 'Total: ' : n\nprint '' + 1\nprint '12' + 1\nx = 'twelve' + 1\n");
}

#[test]
fn row_171_the_old_collection_forms_are_refused() {
    says("x = collection { a: 1 }\nprint x\n", "B0252", &["{ ... }"]);
    says("x = list(1, 2)\nprint x\n", "B0252", &["[a, b]"]);
    says("x = jparse('{}')\nprint x\n", "B0252", &["parse"]);
    assert!(convert("x = collection { a: 1 }\ny = list(1, 2)\nz = jparse('{}')\nprint x : y : z\n").contains("x = { a: 1 }\ny = [1, 2]\nz = parse('{}', 'json')"));
}

#[test]
fn rows_173_176_179_names_taken_twice_and_a_safe_functions_record() {
    says("print len(1)\nfunction len(x) as number\n   return x\nend function\n", "B0247", &["LEN"]);
    // `show` was reserved for a planned terminal object: it is an ordinary name again (W0, T7)
    clean("print show(1)\nfunction show(x) as number\n   return x\nend function\n");
    says("enum st\n   a, b\nend enum\nst = 5\nprint st\n", "B0248", &["ST"]);
    says("print f(1)\nsafe function f(o) as number\n   return o.amount\nend function\n", "B0249", &["as"]);
    clean("print f(1)\nsafe function f(o as text) as number\n   return 1\nend function\n");
    // the new words are not names of variables
    let e = errs("any = 5\nprint any\n");
    assert!(e.iter().any(|d| d.code == "B0229"));
}

// ---------------------------------------------------------------- the converter

#[test]
fn the_converter_writes_a_local_subroutine_the_one_way_with_its_shared_line_and_byref() {
    let t = convert("n = 0\ncall bump\ncall plus(n, 5)\nprint n\nend\nlocal subroutine bump\n   n += 1\n   return\nend\nlocal subroutine plus(a, k)\n   a += k\n   return\nend\n");
    assert!(!t.contains("local"), "{}", t);
    assert!(t.contains("subroutine bump") && t.contains("shared n") && t.contains("end subroutine"), "{}", t);
    assert!(t.contains("subroutine plus(byref a, k)"), "{}", t);
    assert!(errs(&t).is_empty(), "{:?}\n{}", errs(&t).iter().map(|d| d.message.clone()).collect::<Vec<_>>(), t);
}

#[test]
fn the_converter_writes_catch_and_exception_the_new_way() {
    let t = convert("try\n   throw 'shop.x', 'd'\ncatch shop.x\n   print @exception:' ':@exception.data\nend\nprint 'after'\n");
    assert!(t.contains("catch 'shop.x' as err") && t.contains("err.code") && t.contains("err.message") && t.contains("end try") && !t.contains("@exception"), "{}", t);
    assert!(errs(&t).is_empty(), "{:?}\n{}", errs(&t).iter().map(|d| d.message.clone()).collect::<Vec<_>>(), t);
    // a bare catch that reads the error names it
    let t = convert("try\n   throw 'a.b', 'dd'\ncatch\n   print @exception\nend\n");
    assert!(t.contains("catch as err") && t.contains("err.code"), "{}", t);
}

#[test]
fn the_converter_keeps_a_written_byval_and_writes_safe_for_pure() {
    let t = convert("call h(1)\nend\nlocal subroutine h(byval n)\n   n += 1\n   print n\n   return\nend\n");
    assert!(t.contains("byval n") && !t.contains("local"), "{}", t);
    let t = convert("print f(2)\nend\nlocal function f(a) as number pure\n   return a\nend\n");
    assert!(t.contains("safe") && !t.contains("pure"), "{}", t);
}

#[test]
fn a_program_already_in_the_new_forms_is_left_as_it_is() {
    let src = "total = 0\ncall bump(1)\nprint total\ntry\n   throw 'shop.x'\ncatch 'shop.x' as err\n   print err.code\nend try\nsubroutine bump(n)\n   shared total\n   total = total + n\nend subroutine\n";
    assert_eq!(convert(src), src);
}

#[test]
fn the_formatter_keeps_the_new_closers() {
    let src = "call h()\nsubroutine h()\n   x = 1\n   if x = 1 then\n      print 1\n      print 3\n   else\n      print 2\n      print 4\n   end if\nend subroutine\n";
    let f = basic_check::format_source("t.bas", src).expect("formats");
    assert!(f.contains("end subroutine") && f.contains("end if") && f.contains("else"), "{}", f);
    assert_eq!(f, basic_check::format_source("t.bas", &f).unwrap(), "formatting twice gives the same text");
}

#[test]
fn row_11_lint_warns_of_arithmetic_on_a_field_that_is_not_required() {
    let dir = std::env::temp_dir().join(format!("tfmd-names4-lint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("catalog.json");
    std::fs::write(&p, r#"{"files":[{"name":"orders","fields":[{"name":"amount","position":1,"type":"number(2)","shape":"single","required":false},{"name":"qty","position":2,"type":"integer","shape":"single","required":true}],"relationships":[],"groups":[],"reverse_relationships":[]}]}"#).unwrap();
    let o = Options { catalog: Some(Catalog::load(&p).unwrap()), ..Default::default() };
    std::fs::remove_dir_all(&dir).ok();
    let lint = |s: &str| basic_check::lint_source("t.bas", s, &o).into_iter().filter(|d| d.code == "B0255").collect::<Vec<_>>();
    let d = lint("o = read(orders, 'O1')\nx = o.amount * 2\ny = o.qty * 2\nprint x : y\n");
    assert_eq!(d.len(), 1, "{:?}", d);
    assert_eq!(d[0].severity, Severity::Warning);
    assert_eq!(d[0].line, 2);
    assert!(lint("o = read(orders, 'O1')\nif o.amount is not empty then print o.amount + 1\n").is_empty());
}

#[test]
fn row_70_two_used_modules_that_define_one_name_are_refused_naming_both_and_the_alias_form_renames() {
    let dir = std::env::temp_dir().join(format!("tfmd-names4-mod-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pricing.bas"), "const vat = 20\nsafe function with_vat(x) as number\n   return x * (100 + vat) / 100\nend function\nfunction label(x) as text\n   return 'p':x\nend function\n").unwrap();
    std::fs::write(dir.join("listing.bas"), "function with_vat(x) as number\n   return x\nend function\n").unwrap();
    let check = |main: &str| -> Vec<Diagnostic> {
        let path = dir.join("main_prog.bas");
        std::fs::write(&path, main).unwrap();
        let mut o = Options::default();
        o.project = basic_check::Project::new(Some(dir.clone()));
        o.path = Some(path.clone());
        check_source(&path.to_string_lossy(), main, &o).into_iter().filter(|d| d.severity == Severity::Error).collect()
    };
    let e = check("use pricing\nuse listing\nprint with_vat(100)\n");
    let d = e.iter().find(|d| d.code == "B0253").unwrap_or_else(|| panic!("{:?}", e.iter().map(|d| d.message.clone()).collect::<Vec<_>>()));
    assert!(d.message.contains("pricing") && d.message.contains("listing"), "{}", d.message);
    // the second one used under another name: no clash, both names call what they should
    let e = check("use pricing\nuse listing (with_vat as list_with_vat)\nprint with_vat(100)\nprint list_with_vat(100)\nprint label(1)\n");
    assert!(e.is_empty(), "{:?}", e.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>());
    let f = basic_check::format_source("t.bas", "use listing(with_vat as list_with_vat)\nprint 1\n").unwrap();
    assert!(f.starts_with("use listing (with_vat as list_with_vat)\n"), "{}", f);
    let _ = std::fs::remove_dir_all(&dir);
}
