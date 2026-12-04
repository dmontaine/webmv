// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Rows L1-L3, L15, M1-M4 of the names table: tags, the parent chain, the currency of a region, the symbols.

use locales::{resolve, Display};

#[test]
fn a_tag_is_case_insensitive_and_written_canonically() {
    assert_eq!(resolve("en-us").unwrap().tag, "en-US");
    assert_eq!(resolve("EN-us").unwrap().tag, "en-US");
    assert_eq!(resolve("DE-ch").unwrap().tag, "de-CH");
    assert_eq!(resolve("es-419").unwrap().tag, "es-419");
    assert_eq!(resolve("en-001").unwrap().tag, "en-001");
}

#[test]
fn what_is_refused_is_refused_with_the_nearest_tags() {
    let e = resolve("en_US").unwrap_err();
    assert!(e.message.starts_with("locale.unknown"), "{e}");
    assert!(e.nearest.contains(&"en-US".to_string()), "{:?}", e.nearest);
    for bad in ["en-US-u-nu-thai", "en-QQ", "qx", "", "en--US", "e", "en-" /* empty part */, "x-private"] {
        assert!(resolve(bad).is_err(), "{bad:?} should be refused");
    }
    let long = format!("en-{}", "a".repeat(33));
    assert!(resolve(&long).is_err());
    assert!(resolve("en-U$").is_err());
}

#[test]
fn a_valid_tag_with_no_table_of_its_own_uses_the_parent_chain() {
    let fr_jp = resolve("fr-JP").unwrap();
    assert_eq!(fr_jp.tag, "fr-JP");
    assert_eq!(fr_jp.num().decimal, ",");
    assert_eq!(fr_jp.own_currency(), Some("JPY"));
    // parentLocales: en-AU reads en-001, then en
    assert_eq!(resolve("en-AU").unwrap().own_currency(), Some("AUD"));
}

#[test]
fn the_currency_of_a_region_and_of_likely_subtags() {
    assert_eq!(resolve("en-US").unwrap().own_currency(), Some("USD"));
    assert_eq!(resolve("en").unwrap().own_currency(), Some("USD"));
    assert_eq!(resolve("pt").unwrap().own_currency(), Some("BRL"));
    assert_eq!(resolve("zh").unwrap().own_currency(), Some("CNY"));
    assert_eq!(resolve("de").unwrap().own_currency(), Some("EUR"));
    assert_eq!(resolve("es-419").unwrap().own_currency(), None);
    assert_eq!(resolve("en-001").unwrap().own_currency(), None);
}

#[test]
fn symbols_digits_and_codes() {
    let us = resolve("en-US").unwrap();
    assert_eq!(us.currency_text("EUR", Display::Symbol), "\u{20ac}");
    assert_eq!(us.currency_text("USD", Display::Code), "USD");
    assert_eq!(us.currency_text("DEM", Display::Symbol), "DEM");
    assert_eq!(resolve("de-DE").unwrap().currency_text("DEM", Display::Symbol), "DM");
    let ca = resolve("en-CA").unwrap();
    assert_eq!(ca.currency_text("USD", Display::Symbol), "US$");
    assert_eq!(ca.currency_text("USD", Display::Narrow), "$");
    assert_eq!(locales::currency_digits("JPY"), 0);
    assert_eq!(locales::currency_digits("BHD"), 3);
    assert_eq!(locales::currency_digits("USD"), 2);
    assert!(locales::is_currency("DEM") && locales::is_currency("EUR") && !locales::is_currency("QQQ"));
    assert!(locales::nearest_currencies("EUQ").contains(&"EUR".to_string()));
}

#[test]
fn the_list_has_both_available_and_default_content_tags() {
    let l = locales::list();
    for t in ["en", "en-US", "de", "de-DE", "de-CH", "ja", "ja-JP", "fr-FR", "en-IN", "es-419", "pt", "ru-RU"] {
        assert!(l.iter().any(|(tag, _, _)| *tag == t), "{t} is missing");
    }
    assert!(l.len() > 400, "{} locales", l.len());
    let us = l.iter().find(|(t, _, _)| *t == "en-US").unwrap();
    assert_eq!((us.1, us.2), ("English (United States)", Some("USD")));
    assert!(l.iter().all(|(t, _, _)| !["he", "ar", "fa", "ur"].contains(t)), "right-to-left locales are out of L2");
}

#[test]
fn the_default_is_en_us_until_set() {
    assert_eq!(locales::default_tag(), "en-US");
    assert!(locales::set_default("xx-QQ").is_err());
    assert_eq!(locales::default_tag(), "en-US");
}

#[test]
fn named_patterns_follow_the_locale() {
    let gb = resolve("en-GB").unwrap();
    assert_eq!(gb.pattern("date.short").unwrap(), "DD/MM/YYYY");
    let us = resolve("en-US").unwrap();
    assert_eq!(us.pattern("date.short").unwrap(), "MM/DD/YYYY");
    assert_eq!(us.pattern("date.long").unwrap(), "MMMM D, YYYY");
    assert_eq!(us.pattern("time.short").unwrap(), "h:mm AM");
    assert_eq!(us.pattern("datetime.short").unwrap(), "MM/DD/YYYY h:mm AM");
    assert_eq!(us.months(false, false)[10], "November");
    assert_eq!(us.days(true)[0], "Sun");
}
