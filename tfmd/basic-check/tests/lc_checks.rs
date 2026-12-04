// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! LC-A in the checker: the compile-time refusals of literal locales, currencies and the percent + currency pair (B0200, rows L6, M1,
//! M9, clarification 18), and the warning `pattern.am` (T3, B0211) for a literal pattern that holds `am`.

use basic_check::*;
use basic_syntax::codes::Severity;

fn found(src: &str, code: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.code == code).collect()
}

#[test]
fn a_literal_pattern_with_am_is_warned_until_the_summer_of_2027() {
    for src in ["x = format(today(), 'dd am yyyy')\nprint x\n", "x = format(now(), 'h:mi AM')\nprint x\n", "x = parse('3:05 pm', 'time', 'h:mi am')\nprint x\n"] {
        let w = found(src, "B0211");
        assert_eq!(w.len(), 1, "{src}");
        assert_eq!(w[0].severity, Severity::Warning);
        assert!(w[0].message.starts_with("pattern.am"), "{}", w[0].message);
    }
    // quoted `am`, and patterns with no am, have none; a name is not a pattern
    for src in ["x = format(today(), 'dd \"am\" yyyy')\nprint x\n", "x = format(today(), 'dd/mm/yyyy')\nprint x\n", "x = format(1, 'money')\nprint x\n"] {
        assert!(found(src, "B0211").is_empty(), "{src}");
    }
}

#[test]
fn a_literal_the_tables_refuse_is_b0200_with_the_nearest_words() {
    let msg = |src: &str| -> String { found(src, "B0200").iter().map(|d| d.message.clone()).collect::<Vec<_>>().join(" | ") };
    assert!(msg("x = format(1, 'number', locale = 'en_US')\nprint x\n").contains("en-US"));
    assert!(msg("x = format(1, 'money', currency = 'EUQ')\nprint x\n").contains("EUR"));
    assert!(msg("x = format(0.5, 'percent', currency = 'EUR')\nprint x\n").contains("format.currency"));
    assert!(msg("x = format(0.5, 'percent', currency = true)\nprint x\n").contains("format.currency"));
    assert!(msg("x = format(5, 'money', locale = 'en-001')\nprint x\n").contains("format.currency"));
    assert!(msg("x = format(5, 'money', locale = 'en-001', currency = 'GBP')\nprint x\n").is_empty());
    assert!(msg("x = format(5, 'money', locale = 'de-CH')\nprint x\n").is_empty());
    assert!(msg("x = parse('1', 'number', locale = 'de_CH')\nprint x\n").contains("de-CH"));
    assert!(msg("x = format(5, 'money', currency_display = 'wide')\nprint x\n").contains("narrow"));
}

#[test]
fn the_converter_writes_the_time_codes_of_t6() {
    let r = convert::convert_source("t.bas", "$legacy_forms\nprint oconv(time(), 'MT')\nprint oconv(time(), 'MTS')\nprint oconv(time(), 'MTH')\nprint oconv(time(), 'MTHS')\n", &Options::default(), None);
    for want in ["format(now(), 'hh:mi')", "format(now(), 'hh:mi:ss')", "format(now(), 'hh:miam')", "format(now(), 'hh:mi:ssam')"] {
        assert!(r.text.contains(want), "{want} in\n{}", r.text);
    }
}
