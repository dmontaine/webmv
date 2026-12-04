// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! LC-A at run time, in BASIC: `locale =`, `currency =` as a code, `currency_display`, the AM / PM marker `am`, quoted text in a
//! pattern, `session.locale`, the integrity rule (a person's locale never changes what a program parses), and the refusals
//! (compile-time for a literal, run-time codes for a computed value).  Rows L5, L6, M1-M9, T1, T2, T5, E1-E12.
mod common;
use basic_vm::*;
use common::*;

fn out_in(src: &str, locale: Option<&str>, user: Option<&str>) -> String {
    let cfg = Config { locale: locale.map(|s| s.to_string()), user_locale: user.map(|s| s.to_string()), ..cfg() };
    let r = run_with(src, cfg, &[], &[], None, None);
    match r.result {
        Ok(Outcome::Finished) => r.out,
        other => panic!("run did not finish: {:?}\noutput so far: {:?}", other, r.out),
    }
}

#[test]
fn the_worked_examples_of_the_names_table() {
    // E1 / E2 / E3 / E4 / E5 / E6 / E7 / E8
    let src = "print format(123.4567, 'money', decimals = 4)\nprint format(123.4567, 'money')\n\
               print format(1234.5, 'money', currency = 'EUR', locale = 'de-DE')\n\
               print format(1234.5, 'money', currency = 'EUR', locale = 'fr-FR')\n\
               print format(1234.5, 'money', locale = 'de-CH')\n\
               print format(1234567, 'money', locale = 'en-IN')\n\
               print parse('\u{20b9}12,34,567.00', 'number(2)', 'money', locale = 'en-IN')\n\
               print format(1234.5, 'money', currency = 'JPY')\nprint format(1234.5, 'money', currency = 'JPY', locale = 'ja-JP')\n\
               print format(1234.5, 'money', currency = 'BHD')\n\
               print format(-1234.5, 'money', currency = 'EUR', locale = 'nl-NL')\nprint format(-1234.5, 'money', negative = 'parentheses')\n";
    let want = "$123.4567\n$123.46\n1.234,50\u{a0}\u{20ac}\n1\u{202f}234,50\u{a0}\u{20ac}\nCHF\u{a0}1'234.50\n\u{20b9}12,34,567.00\n1234567.00\n\u{a5}1,235\n\u{ffe5}1,235\nBHD\u{a0}1,234.500\n\u{20ac}\u{a0}-1.234,50\n($1,234.50)\n";
    assert_eq!(out(src), want);
}

#[test]
fn dates_and_times_follow_the_locale_and_the_am_marker_is_a_token() {
    let src = "d = parse('2026-11-23', 'date')\nt = parse('15:05', 'time')\n\
               print format(d, 'date.short', locale = 'en-GB'):'|':format(d, 'date.short', locale = 'de-DE'):'|':format(d, 'date.short', locale = 'ja-JP')\n\
               print format(d, 'date.long', locale = 'de-DE')\nprint format(t, 'time.short', locale = 'en-GB')\n\
               print format(t, 'h:mi am')\nprint format(parse('00:30', 'time'), 'h:mi am')\nprint format(parse('12:05', 'time'), 'h:mi am')\nprint format(t, 'hh:mi')\n\
               print format(d, 'dd \"am\" mmmm', locale = 'de-DE')\nprint format(d, 'd \"x\"\"y\" mmmm')\n\
               print parse('3:05 p.m.', 'time', 'h:mi am')\nprint parse('3:05 pm', 'time', 'h:mi am')\nprint is.invalid(parse('13:05 pm', 'time', 'h:mi am'))\n\
               print format(parse('2026-09-15', 'date'), 'mmm', locale = 'en-GB'):'|':format(d, 'mmmm', locale = 'ru-RU'):'|':format(d, 'd mmmm', locale = 'ru-RU')\n";
    let want = "23/11/2026|23.11.2026|2026/11/23\n23. November 2026\n15:05\n3:05 PM\n12:30 AM\n12:05 PM\n15:05\n23 am November\n23 x\"y November\n15050000\n15050000\n1\nSept|\u{43d}\u{43e}\u{44f}\u{431}\u{440}\u{44c}|23 \u{43d}\u{43e}\u{44f}\u{431}\u{440}\u{44f}\n";
    assert_eq!(out(src), want);
}

#[test]
fn the_system_locale_applies_to_a_program_and_a_persons_own_never_does() {
    // formats.locale de-DE: the program formats and parses in it
    let fmt = "print format(1234.5, 'number')\nprint parse('23.11.2026', 'date')\n";
    assert_eq!(out_in(fmt, Some("de-DE"), None), "1.234,5\n20261123\n");
    // E12: a person whose locale is en-GB runs a program: it still reads 03/04/2026 in formats.locale (en-US), never as 3 April
    let e12 = "print parse('03/04/2026', 'date')\nprint session.locale\nprint parse('03/04/2026', 'date', locale = session.locale)\n";
    assert_eq!(out_in(e12, Some("en-US"), Some("en-GB")), "20260304\nen-GB\n20260403\n");
    // session.locale is formats.locale when the person's tag has no table (or none is given)
    assert_eq!(out_in("print session.locale\n", Some("de-DE"), Some("xx")), "de-DE\n");
    assert_eq!(out_in("print session.locale\n", None, None), "en-US\n");
}

#[test]
fn a_computed_refusal_has_its_own_code() {
    assert_eq!(fails("x = 'en_US'\nprint format(1, 'number', locale = x)\n").code, "locale.unknown");
    assert_eq!(fails("x = 'QQQ'\nprint format(1234.5, 'money', currency = x)\n").code, "format.currency");
    assert_eq!(fails("x = 'EUR'\nprint format(0.5, 'percent', currency = x)\n").code, "format.currency");
    assert_eq!(fails("x = 'es-419'\nprint format(1234.5, 'money', locale = x)\n").code, "format.currency");
    assert_eq!(fails("x = 'zz-ZZ'\nprint parse('1', 'number', locale = x)\n").code, "locale.unknown");
    // the message names the nearest tags
    let e = fails("x = 'en_US'\nprint format(1, 'number', locale = x)\n");
    assert!(e.message.contains("en-US"), "{}", e.message);
}

#[test]
fn a_literal_the_tables_refuse_is_a_compile_error() {
    for (src, names) in [
        ("x = format(1, 'number', locale = 'en_US')\n", "en-US"),
        ("x = format(1, 'number', locale = 'qx')\n", "locale.unknown"),
        ("x = format(1, 'money', currency = 'QQQ')\n", "ISO 4217"),
        ("x = format(1, 'money', currency_display = 'big')\n", "symbol"),
        ("x = format(0.5, 'percent', currency = 'EUR')\n", "format.currency"),
        ("x = format(1234.5, 'money', locale = 'es-419')\n", "format.currency"),
        ("x = parse('1', 'number', locale = 'xx-QQ')\n", "locale.unknown"),
        ("x = parse('1', 'number', currency = 'QQQ')\n", "ISO 4217"),
    ] {
        let e = compile_err(src);
        assert!(e.iter().any(|m| m.starts_with("B0200") && m.contains(names)), "{} -> {:?}", src, e);
    }
    // what is accepted: a code in any case, the locale's own currency, none
    assert_eq!(out("print format(1234.5, 'money', currency = 'eur')\nprint format(1234.5, 'money', currency = false)\nprint format(1234.5, 'number', currency = 'GBP')\n"), "\u{20ac}1,234.50\n1,234.50\n\u{a3}1,234.5\n");
}

#[test]
fn money_in_every_shape_of_the_options() {
    let src = "print format(1234.5, 'money', currency = 'USD', currency_display = 'code')\n\
               print format(1234.5, 'money', locale = 'en-CA', currency = 'USD')\n\
               print format(1234.5, 'money', locale = 'en-CA', currency = 'USD', currency_display = 'narrow')\n\
               print format(12.5, 'money', fill = '0', width = 8)\nprint format(-12.5, 'money', fill = '0', width = 9)\n\
               print format(12.5, 'money', fill = '0', width = 9, locale = 'de-DE')\n\
               print format(-1234.5, 'money', negative = 'parentheses', locale = 'de-DE')\n\
               print format(1234.5, 'money', currency = 'DEM', locale = 'de-DE'):'|':format(1234.5, 'money', currency = 'DEM')\n\
               print format(0.125, 'money'):'|':format(-0.125, 'money'):'|':format(2.5, 'money', currency = 'JPY')\n\
               print format(0.255, 'percent', locale = 'de-DE'):'|':format(0.255, 'percent')\n\
               print format(1234.5, 'number', locale = 'de-DE'):'|':format(1234567.5, 'number', locale = 'en-IN'):'|':format(-1234.5, 'number', locale = 'sv-SE')\n";
    let want = "USD\u{a0}1,234.50\nUS$1,234.50\n$1,234.50\n$0012.50\n-$0012.50\n0012,50\u{a0}\u{20ac}\n(1.234,50\u{a0}\u{20ac})\n1.234,50\u{a0}DM|DEM\u{a0}1,234.50\n$0.13|-$0.13|\u{a5}3\n25,5\u{a0}%|25.5%\n1.234,5|12,34,567.5|\u{2212}1\u{a0}234,5\n";
    assert_eq!(out(src), want);
}

#[test]
fn parse_of_money_reads_the_locales_forms_and_never_converts_between_currencies() {
    let src = "print parse('1.234,50\u{a0}\u{20ac}', 'number(2)', 'money', locale = 'de-DE')\n\
               print is.invalid(parse('$1,234.50', 'number(2)', 'money', locale = 'de-DE'))\n\
               print parse('1\u{202f}234,50\u{a0}\u{20ac}', 'number(2)', 'money', locale = 'fr-FR')\n\
               print parse('1 234,50 \u{20ac}', 'number(2)', 'money', locale = 'fr-FR')\n\
               print parse('CHF\u{a0}1\u{2019}234.50', 'number(2)', 'money', locale = 'de-CH')\n\
               print parse('($1,234.50)', 'number(2)', 'money')\n\
               print is.invalid(parse('\u{20ac}1,234.50', 'number(2)', 'money'))\n\
               print parse('\u{20ac}1,234.50', 'number(2)', 'money', currency = 'EUR')\n\
               print is.invalid(parse('$1,234.567', 'number(2)', 'money'))\n\
               print parse('1.234,5', 'number(1)', locale = 'de-DE')\n\
               print parse('25,5\u{a0}%', 'number', 'percent', locale = 'de-DE')\n\
               print parse('yes', 'boolean', locale = 'de-DE'):parse('off', 'boolean', locale = 'de-DE')\n";
    let want = "1234.50\n1\n1234.50\n1234.50\n1234.50\n-1234.50\n1\n1234.50\n1\n1234.5\n0.255\n10\n";
    assert_eq!(out(src), want);
}
