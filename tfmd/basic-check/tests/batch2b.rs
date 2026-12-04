// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! BASIC batch 2b, the checker and the converter: masks as options, what the converter rewrites and what it reports,
//! and `describe`'s signature, meaning and example for each statement and function.

use basic_check::convert::convert_source;
use basic_check::reference::{FUNCTIONS, STATEMENTS};
use basic_check::*;
use basic_syntax::codes::Severity;
use basic_syntax::mask::mask_to_options;
use basic_syntax::tables;

fn errors(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

fn convert(src: &str) -> (String, basic_check::convert::FileResult) {
    let r = convert_source("t.bas", src, &Options::default(), None);
    (r.text.clone(), r)
}

#[test]
fn a_fmt_mask_becomes_the_options_it_says() {
    for (mask, want) in [
        ("R2#10", "decimals = 2, width = 10"),
        ("R2", "decimals = 2"),
        ("R#5", "width = 5, align = 'right'"),
        ("L#20", "width = 20, align = 'left'"),
        ("10L", "width = 10, align = 'left'"),
        ("5R", "width = 5, align = 'right'"),
        ("C#20", "width = 20, align = 'center'"),
        ("R2,#12", "decimals = 2, thousands = true, width = 12"),
        ("R%6", "width = 6, align = 'right', fill = '0'"),
        ("L*8", "width = 8, align = 'left', fill = '*'"),
    ] {
        assert_eq!(mask_to_options(mask).unwrap(), want, "{}", mask);
    }
    assert!(mask_to_options("T#20").is_err(), "a text-justification mask has no option form");
    assert!(mask_to_options("??").is_err());
}

#[test]
fn the_converter_writes_options_for_masks_and_reports_what_it_cannot() {
    let (t, r) = convert("w = 8\nx = 1\nprint fmt(x, 'R2#10')\nprint fmt(x, w : 'L')\nprint fmt(x, (w - 1))\nm = 'R2'\nprint fmt(x, m)\nprint fmt(x, 'T#20')\n");
    assert!(t.contains("print format(x, decimals = 2, width = 10)"), "{}", t);
    assert!(t.contains("print format(x, width = w, align = 'left')"), "{}", t);
    assert!(t.contains("print format(x, width = (w - 1), align = 'left')"), "{}", t);
    // a mask in a variable, and a T mask, are left for a person, with the reason
    assert!(t.contains("fmt(x, m)") && t.contains("fmt(x, 'T#20')"), "{}", t);
    let why: Vec<&str> = r.reports.iter().filter(|x| x.code == "B0199").map(|x| x.why.as_str()).collect();
    assert_eq!(why.len(), 2, "{:?}", r.reports);
    assert!(why.iter().any(|w| w.contains("not a literal")) && why.iter().any(|w| w.contains("fold")), "{:?}", why);
}

#[test]
fn oconv_and_iconv_codes_are_rewritten_where_they_have_a_named_form() {
    let src = "$legacy_forms\nn = 1234\nd = 20000\ns = 'abc'\nprint oconv(d, 'D4/')\nprint oconv(date(), 'D4/')\nprint oconv(@date, 'D4/')\nprint oconv(n, 'MD2')\nprint oconv(n, 'MD2,')\nprint oconv(n, 'MD2,$')\nprint oconv(s, 'MCU')\nprint oconv(s, 'MCL')\n\
               print oconv(time(), 'MTS')\nprint oconv(time(), 'MT')\nprint oconv(time(), 'MTH')\nprint oconv(time(), 'MTHS')\nprint oconv('a*b*c', 'G1*1')\nprint oconv(s, 'L#10')\nprint oconv(d, 'DY')\nprint iconv('23', 'MD2')\nprint iconv('01/02/2026', 'D')\n";
    let (t, r) = convert(src);
    for want in [
        "format(iso_date(d), 'date.short')",
        "format(today(), 'date.short')",
        "format(n / 100, decimals = 2)",
        "format(n / 100, 'number', decimals = 2)",
        "format(n / 100, 'money')",
        "upcase(s)",
        "downcase(s)",
        "format(now(), 'hh:mi:ss')",
        "format(now(), 'hh:mi')",
        "format(now(), 'hh:miam')",
        "format(now(), 'hh:mi:ssam')",
        "field('a*b*c', '*', 2, 1)",
        "format(s, width = 10, align = 'left')",
        "year(iso_date(d))",
        "(parse('23', 'number(2)') * 100)",
        "day_number(parse('01/02/2026', 'date'))",
    ] {
        assert!(t.contains(want), "missing {:?} in\n{}", want, t);
    }
    assert!(r.reports.iter().all(|x| x.code != "B0198"), "{:?}", r.reports);
    // today() is a date value: formatted as it is, never through iso_date (a day number is what that wants)
    assert_eq!(t.matches("format(today(), 'date.short')").count(), 2, "{}", t);
    assert!(!t.contains("iso_date(today())") && !t.contains("iso_date(@date)"), "{}", t);
    assert!(errors(&t).is_empty(), "{:?}", errors(&t).iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    // outside a program that held $LEGACY_FORMS a number is a stored decimal, so there is no / 100 to write: it is reported, not rewritten wrongly
    // (names s2c: the report names the current ways - format(x, decimals = 2), format(x / 100, decimals = 2) - and never advises the directive)
    let (t, r) = convert("n = 12.5\nprint oconv(n, 'MD2')\nprint iconv('23', 'MD2')\nprint oconv(n, 'MD0')\n");
    assert!(t.contains("oconv(n, 'MD2')") && t.contains("iconv('23', 'MD2')") && !t.contains("/ 100"), "{}", t);
    assert!(t.contains("format(n, decimals = 0)"), "{}", t);
    assert_eq!(r.reports.iter().filter(|x| x.code == "B0198" && x.why.contains("format(x / 100, decimals = 2)") && x.why.contains("format(x, decimals = 2)")).count(), 2, "{:?}", r.reports);
    assert!(r.reports.iter().all(|x| !x.why.contains("LEGACY_FORMS") && !x.why.contains("put $")), "{:?}", r.reports);
    // what has no named form is reported with the reason, and left alone
    let (t, r) = convert("s = 'ab'\nprint oconv(s, 'MCT')\nprint oconv(s, 'MX0C')\nc = 'MCU'\nprint oconv(s, c)\n");
    assert!(t.contains("oconv(s, 'MCT')") && t.contains("oconv(s, c)"));
    assert_eq!(r.reports.iter().filter(|x| x.code == "B0198").count(), 3, "{:?}", r.reports);
    // ICONV set STATUS: a program that asks for it is not rewritten silently
    let (t, r) = convert("x = iconv('1', 'MD2')\nif status() then print 'bad'\n");
    assert!(t.contains("iconv('1', 'MD2')"));
    assert!(r.reports.iter().any(|x| x.code == "B0198" && x.why.contains("status()")), "{:?}", r.reports);
}

#[test]
fn at_variables_become_named_values_and_a_written_one_becomes_a_variable_of_the_program() {
    // (`@date + @time` was day-number arithmetic: names stage 1 refuses it where the kind is seen, so the converter would not
    // write a rewrite that gains an error; the case is checked in names_stage1.rs, and this one joins the two with `:`)
    let (t, r) = convert("x = 'a' : @fm : 'b' : @vm : 'c' : @sm : 'd'\ny = @date : @time\nz = @day : @month : @year4\nu = @logname\n@selected = 3\nprint @selected\nprint x:y:z:u\n");
    assert!(t.contains("x = 'a' : fm : 'b' : vm : 'c' : sm : 'd'"), "{}", t);
    assert!(t.contains("y = today() : time()"), "{}", t);
    assert!(t.contains("z = day(today()) : month(today()) : year(today())"), "{}", t);
    assert!(t.contains("u = session.user"), "{}", t);
    assert!(t.contains("at_selected = 3") && t.contains("print at_selected"), "{}", t);
    assert!(r.reports.is_empty(), "{:?}", r.reports);
    assert!(errors(&t).is_empty(), "{:?}", errors(&t).iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    // a program with a variable called FM of its own is not rewritten: the converter says why
    let (t, r) = convert("fm = 1\nx = @fm\nprint fm:x\n");
    assert!(t.contains("@fm"));
    assert!(r.reports.iter().any(|x| x.code == "B0203" && x.why.contains("variable of its own")), "{:?}", r.reports);
    // @true and @false are removed with the other @ variables (batch 2c): true and false are the constants
    assert!(errors("x = @true : @false\nprint x\n").iter().filter(|d| d.code == "B0203").count() == 2);
    let (t, _) = convert("x = @true : @false\nprint x\n");
    assert!(t.contains("x = true : false"), "{}", t);
    assert!(errors("x = true : false\nprint x\n").is_empty());
    // an @ variable with no named form and no assignment is reported
    let (_, r) = convert("print @id\n");
    assert!(r.reports.iter().any(|x| x.code == "B0203" && x.why.contains("no named form")), "{:?}", r.reports);
}

#[test]
fn matrices_and_common_are_reported_never_rewritten() {
    let (t, r) = convert("dim a(3)\ncommon /blk/ n session\nmatread m from f, 'k' else null\nclearcommon\n");
    assert!(t.contains("dim a(3)") && t.contains("common /blk/"), "{}", t);
    assert_eq!(r.reports.iter().filter(|x| x.code == "B0201").count(), 2, "{:?}", r.reports);
    assert_eq!(r.reports.iter().filter(|x| x.code == "B0202").count(), 2, "{:?}", r.reports);
}

#[test]
fn include_becomes_use_even_when_the_record_is_not_in_the_project() {
    let (t, r) = convert("$include syscom keys.h\n$include int$more.h\nprint 1\n");
    assert!(t.contains("use keys\n") && t.contains("use int$more\n"), "{}", t);
    assert!(r.reports.is_empty(), "{:?}", r.reports);
    // and still only the warning that the module is not in the project
    assert!(errors(&t).is_empty());
}

#[test]
fn the_old_type_names_are_rewritten_to_the_catalogs() {
    let (t, r) = convert("local a as string, b as decimal(2) = 1, c as integer\nprint a:b:c\nend\nlocal subroutine s(x as list, y as string)\n   return\nend\n");
    assert!(t.contains("local a as text, b as number(2) = 1, c as integer"), "{}", t);
    assert!(t.contains("subroutine s(x as json, y as text)"), "{}", t);
    assert!(r.reports.is_empty(), "{:?}", r.reports);
}

#[test]
fn the_dot_has_one_meaning_so_a_dotted_name_is_an_error_naming_the_underscore_form() {
    // a name of the program, a built-in, a label, a directive: each is B0207 with the `_` spelling
    for (src, names) in [
        ("total.cost = 1\nprint total.cost\n", "total_cost"),
        ("x = date.add('2026-01-01', 1)\nprint x\n", "date_add"),
        ("x = is.invalid(1)\nprint x\n", "is_invalid"),
        ("call with.vat(1)\nend\nlocal subroutine with.vat(a)\n   return\nend\n", "with_vat"),
        ("$legacy.forms\nprint 1\n", "legacy_forms"),
    ] {
        let e = errors(src);
        let d = e.iter().find(|d| d.code == "B0207").unwrap_or_else(|| panic!("{}: {:?}", src, e.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>()));
        assert!(d.message.contains(names) && d.fix.is_some(), "{}: {}", src, d.message);
    }
    // the `_` spellings of the built-ins are the language (`date_add` and `is_invalid` are not: they are `add_days` and `x is invalid` now,
    // names stage 2 part B, row 104 / 111, proved below)
    assert!(errors("x = add_months('2026-01-01', 1)\nprint x\nprint starts_with('ab', 'a')\nprint ends_with('ab', 'b')\nprint (x is invalid)\n").is_empty());
    assert!(errors("x = date_add('2026-01-01', 1)\nprint x\nprint is_invalid(x)\n").iter().filter(|e| e.code == "B0261" || e.code == "B0262").count() == 2);
    // what keeps its dot: a member of the built-in session, an error code in CATCH, strings
    assert!(errors("print session.user\ntry\n   throw 'shop.invalid'\ncatch 'shop.invalid' as err\n   print 'date.short'\nend try\n").is_empty());
    // the converter renames exactly, in every pass, and does not change again
    let (t, r) = convert("fm.w = 5\nx = date.add('2026-01-01', fm.w)\nprint x : 'date.short' : fm.w\n");
    assert!(t.contains("fm_w = 5") && t.contains("add_days('2026-01-01', fm_w)") && t.contains("'date.short'"), "{}", t);
    assert!(r.reports.is_empty(), "{:?}", r.reports);
    assert_eq!(convert(&t).0, t, "idempotent");
    // a rename that would collide is reported and not written
    let (t, r) = convert("a.b = 1\na_b = 2\nprint a.b : a_b\n");
    assert!(t.contains("a.b = 1"), "{}", t);
    assert!(r.reports.iter().any(|x| x.code == "B0207" && x.why.contains("already used")), "{:?}", r.reports);
    // the formatter writes the built-ins with `_`
    let f = format_source("t.bas", "x = date_add('2026-01-01', 1)\nprint x\n").unwrap();
    assert!(f.contains("date_add(") && !f.contains("date.add"), "{}", f);
}

#[test]
fn describe_gives_every_statement_and_function_a_signature_a_meaning_and_an_example() {
    let json = describe::describe_json().pretty();
    // each of the statements and functions has the three members, written or derived
    let stmts = json.split("\"statements\"").nth(1).unwrap().split("\"structured_statements\"").next().unwrap();
    assert_eq!(stmts.matches("\"signature\"").count(), tables::VERBS.len());
    assert_eq!(stmts.matches("\"meaning\"").count(), tables::VERBS.len());
    assert_eq!(stmts.matches("\"example\"").count(), tables::VERBS.len());
    let fns = json.split("\"function_list\"").nth(1).unwrap().split("\"named_values\"").next().unwrap();
    assert!(fns.matches("\"signature\"").count() >= tables::FUNCTIONS.len());
    assert_eq!(fns.matches("\"signature\"").count(), fns.matches("\"meaning\"").count());
    assert_eq!(fns.matches("\"signature\"").count(), fns.matches("\"example\"").count());
    // format, parse and the named values are in it
    for want in ["\"name\": \"format\"", "\"name\": \"parse\"", "\"name\": \"is_invalid\"", "\"name\": \"session.user\"", "\"name\": \"date.short\"", "\"format_options\"", "\"thousands\""] {
        assert!(json.contains(want), "{} missing", want);
    }
    // the removed ones say what replaces them
    assert!(json.contains("\"replacement\": \"format(x, decimals = 2, width = 10, align = 'right')"), "fmt's replacement is named");
}

#[test]
fn describe_says_execute_does_not_run_and_gives_the_reason() {
    assert_eq!(tables::statement_status("execute"), "not_yet_available");
    let json = describe::describe_json().pretty();
    let at = json.find("\"name\": \"execute\"").expect("execute is described");
    let entry = &json[at..json[at..].find("\n    }").map(|e| at + e).unwrap_or(json.len())];
    assert!(entry.contains("\"status\": \"not_yet_available\""), "{}", entry);
    assert!(entry.contains("\"reason\":") && entry.contains("command processor"), "{}", entry);
}

#[test]
fn every_written_entry_names_something_that_runs_and_its_example_checks_clean() {
    for e in STATEMENTS {
        assert_eq!(tables::statement_status(e.name), "runs", "statement {} does not run", e.name);
        assert!(tables::verb(e.name).is_some() || tables::STRUCTURED.iter().any(|(n, _)| *n == e.name), "{} is not a statement", e.name);
        let bad = errors(e.example);
        assert!(bad.is_empty(), "the example of {} has errors: {:?}", e.name, bad.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
    }
    for e in FUNCTIONS {
        assert_eq!(tables::function_status(e.name), "runs", "function {} does not run", e.name);
        let bad = errors(e.example);
        assert!(bad.is_empty(), "the example of {} has errors: {:?}", e.name, bad.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>());
        assert!(!e.signature.is_empty() && !e.line.is_empty());
    }
}
