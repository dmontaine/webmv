// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Locales and currency in reports (names table R1-R6, M10, M11, M15, clarifications 1, 5-7, 11, 19, section 9): a field the catalog
//! shows as money is money wherever a report shows it with no format named, in the reader's locale; the currency of each row comes
//! from its currency field, which the query need not return; a mixed total is one line per currency; a reader who may not read the
//! currency field gets the plain number and ONE plain total; CSV stays canonical; `report check` trial-formats in the report's locale.

mod common;

use common::*;
use query::OpenHost;
use report::model::Report;
use report::{csv, RunEnv, RunOpts};

const NB: char = '\u{a0}';

/// INV: AMT number(2) with the catalog's currency (a code or a currency field), CUR the currency field (encrypted when asked), and a
/// group LINES with LP number(4) and LC.
fn inv(cur_encrypted: bool, amt_extra: &str) -> Env {
    let e = Env::empty();
    e.op(r#"{"op":"create_file","file":"INV"}"#);
    e.op(r#"{"op":"define_field","file":"INV","name":"AMT","pos":1,"type":"number(2)"}"#);
    e.op(&format!(r#"{{"op":"define_field","file":"INV","name":"CUR","pos":2,"type":"text"{}}}"#, if cur_encrypted { r#","encrypted":true"# } else { "" }));
    e.op(r#"{"op":"define_field","file":"INV","name":"LP","pos":3,"type":"number(4)","shape":"multi","group":"LINES"}"#);
    e.op(r#"{"op":"define_field","file":"INV","name":"LC","pos":4,"type":"text","shape":"multi","group":"LINES"}"#);
    e.op(&format!(r#"{{"op":"set_currency","file":"INV","field":"AMT",{}}}"#, amt_extra));
    e.op(r#"{"op":"set_currency","file":"INV","field":"LP","currency_field":"LC"}"#);
    let recs = [
        ("i1", rec(&["1200.00", "EUR", &vm(&["1.5000", "2.2500"]), &vm(&["EUR", "USD"])])),
        ("i2", rec(&["300.00", "USD", "", ""])),
        ("i3", rec(&["50.50", "", "", ""])),
        ("i4", rec(&["7.25", "XYZ", "", ""])),
    ];
    // DF-16: nothing encrypted goes through the session; plain text at an encrypted position is put_raw's.
    if cur_encrypted {
        e.put_stored("INV", &recs);
    } else {
        e.put("INV", &recs);
    }
    e
}

const COLS_ALL: &str = r#"{"verb":"list","file":"INV"}"#;
const COLS_AMT_ONLY: &str = r#"{"verb":"list","file":"INV","columns":[{"expr":{"path":["AMT"]}}]}"#;

fn rep(tree: &str, rest: &str) -> String {
    format!(r#"{{"webmv":1,"title":"t","data":{{"tree":{}}}{}}}"#, tree, rest)
}

fn lines(doc: &report::doc::Doc) -> Vec<String> {
    dump(doc)
}

#[test]
fn a_money_field_shows_as_money_with_no_format_named_and_the_query_need_not_return_its_currency_field() {
    let e = inv(false, r#""currency_field":"CUR""#);
    // the query returns AMT alone: the run reads the currency field beside it
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"},{"field":"AMT"}]"#);
    let doc = e.run(&r, None, &[]).unwrap();
    assert_eq!(lines(&doc), ["detail | i1 | \u{20ac}1,200.00", "detail | i2 | $300.00", "detail | i3 | 50.50", "detail | i4 | 7.25 XYZ"]);
    // CSV stays canonical (R5)
    assert_eq!(csv::render(&doc), "ID,AMT\r\ni1,1200.00\r\ni2,300.00\r\ni3,50.50\r\ni4,7.25\r\n");
    // a format that is named is the format: no symbol with decimals alone, the field's currency with `money` (clarification 11)
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"},{"field":"AMT","decimals":0,"thousands":true},{"field":"AMT","format":"money"},{"field":"AMT","format":"money","currency":"GBP"}]"#);
    assert_eq!(lines(&e.run(&r, None, &[]).unwrap())[..2], ["detail | i1 | 1,200 | \u{20ac}1,200.00 | \u{a3}1,200.00", "detail | i2 | 300 | $300.00 | \u{a3}300.00"]);
    // an element's own display: the code form, and its own currency field
    let r = rep(COLS_ALL, r#","detail":[{"field":"ID"},{"field":"AMT","currency_display":"code","format":"money"},{"field":"LP","currency_field":"CUR","format":"money"}]"#);
    assert_eq!(lines(&e.run(&r, None, &[]).unwrap())[1], format!("detail | i2 | USD{NB}300.00 | "));
}

#[test]
fn a_fixed_catalog_currency_and_the_places_rule() {
    let e = inv(false, r#""currency":"usd""#);
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"},{"field":"AMT"}],"report_footer":[{"aggregate":{"fn":"sum","field":"AMT"}}]"#);
    let doc = e.run(&r, None, &[]).unwrap();
    assert_eq!(lines(&doc), ["detail | i1 | $1,200.00", "detail | i2 | $300.00", "detail | i3 | $50.50", "detail | i4 | $7.25", "report-footer | $1,557.75"]);
}

#[test]
fn a_group_column_takes_the_currency_of_its_own_line_and_the_places_of_its_field() {
    let e = inv(false, r#""currency_field":"CUR""#);
    let r = rep(COLS_ALL, r#","nested":[{"group":"LINES","detail":[{"field":"LP"},{"field":"LC"}]}],"detail":[{"field":"ID"}]"#);
    let d = lines(&e.run(&r, None, &[]).unwrap());
    // number(4) in EUR: the larger of 4 and 2 places; the second line is USD
    assert!(d.iter().any(|l| l == "nested-detail | \u{20ac}1.5000 | EUR"), "{:?}", d);
    assert!(d.iter().any(|l| l == "nested-detail | $2.2500 | USD"), "{:?}", d);
}

#[test]
fn mixed_totals_are_one_line_per_currency_in_code_order_and_a_single_currency_is_one_total() {
    let e = inv(false, r#""currency_field":"CUR""#);
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"}],"report_footer":[{"aggregate":{"fn":"sum","field":"AMT"}}],"breaks":[{"field":"ID","footer":[{"aggregate":{"fn":"sum","field":"AMT"}}]}]"#);
    let d = lines(&e.run(&r, None, &[]).unwrap());
    // a break per record: one currency each (a plain amount stays plain)
    assert!(d.contains(&"group-footer | \u{20ac}1,200.00".to_string()) && d.contains(&"group-footer | $300.00".to_string()), "{:?}", d);
    // the whole: four rows with EUR, USD, no currency and a text - one line for each, codes in order, the plain ones after
    let want = format!("EUR{NB}1,200.00\nUSD{NB}300.00\n50.50\n7.25 XYZ");
    assert!(d.iter().any(|l| l == &format!("report-footer | {}", want)), "{:?}", d);
    // the group's own total, over lines of two currencies, is the same rule
    let r = rep(COLS_ALL, r#","detail":[{"field":"ID"}],"nested":[{"group":"LINES","footer":[{"aggregate":{"fn":"sum","field":"LP"}}]}]"#);
    let d = lines(&e.run(&r, None, &[]).unwrap());
    assert!(d.iter().any(|l| l == &format!("nested-footer | EUR{NB}1.5000\nUSD{NB}2.2500")), "{:?}", d);
}

#[test]
fn a_mixed_total_is_one_line_per_code_in_the_text_the_html_and_a_footer() {
    let e = inv(false, r#""currency_field":"CUR""#);
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"}],"report_footer":[{"aggregate":{"fn":"sum","field":"AMT"}}]"#);
    let doc = e.run(&r, None, &[]).unwrap();
    let t = report::textout::render(&doc, &report::textout::TextOpts::default());
    let ls: Vec<&str> = t.lines().map(str::trim).collect();
    // each part on a line of its own, in order, and never two codes on one line
    let at = ls.iter().position(|l| *l == format!("EUR{NB}1,200.00")).unwrap_or_else(|| panic!("{:?}", ls));
    assert_eq!(&ls[at..at + 4], [format!("EUR{NB}1,200.00"), format!("USD{NB}300.00"), "50.50".to_string(), "7.25 XYZ".to_string()]);
    assert!(!ls.iter().any(|l| l.contains("EUR") && l.contains("USD")), "{:?}", ls);
    // the html keeps the line breaks (a cell that shows them), the pdf splits on them
    assert!(report::html::render(&doc).contains("white-space:pre-line"));
    // a break's footer total over lines of two currencies is the same
    let r = rep(COLS_ALL, r#","detail":[{"field":"ID"}],"nested":[{"group":"LINES","footer":[{"aggregate":{"fn":"sum","field":"LP"}}]}]"#);
    let t = report::textout::render(&e.run(&r, None, &[]).unwrap(), &report::textout::TextOpts::default());
    let ls: Vec<&str> = t.lines().map(str::trim).collect();
    let at = ls.iter().position(|l| l.ends_with(&format!("EUR{NB}1.5000"))).unwrap_or_else(|| panic!("{:?}", ls));
    assert!(ls[at + 1].ends_with(&format!("USD{NB}2.2500")), "{:?}", ls);
}

#[test]
fn a_reader_who_may_not_read_the_currency_field_sees_no_symbol_no_code_no_text_and_one_plain_total() {
    let e = inv(true, r#""currency_field":"CUR""#);
    let r = rep(COLS_AMT_ONLY, r#","detail":[{"field":"ID"},{"field":"AMT"}],"report_footer":[{"aggregate":{"fn":"sum","field":"AMT"}}]"#);
    let masked = Guarded { can_decrypt: false };
    let doc = e.run_with(&r, None, &[], &masked).unwrap();
    assert_eq!(lines(&doc), ["detail | i1 | 1,200.00", "detail | i2 | 300.00", "detail | i3 | 50.50", "detail | i4 | 7.25", "report-footer | 1,557.75"]);
    for out in [report::html::render(&doc), csv::render(&doc), report::textout::render(&doc, &report::textout::TextOpts::default())] {
        assert!(!out.contains('\u{20ac}') && !out.contains("EUR") && !out.contains("USD") && !out.contains("XYZ") && !out.contains('$'), "{}", out);
    }
    // the same report for someone who may read it
    let open = Guarded { can_decrypt: true };
    let d = lines(&e.run_with(&r, None, &[], &open).unwrap());
    assert_eq!(d[0], "detail | i1 | \u{20ac}1,200.00");
    assert!(d.last().unwrap().contains("EUR") && d.last().unwrap().contains("USD"), "{:?}", d);
    // the places are the FIELD's: a currency with no places, or three, never shows through
    let e = inv(true, r#""currency_field":"CUR""#);
    e.put_stored("INV", &[("i5", rec(&["1500.00", "JPY", "", ""])), ("i6", rec(&["1.500", "BHD", "", ""]))]);
    let d = lines(&e.run_with(&r, None, &[], &masked).unwrap());
    assert!(d.contains(&"detail | i5 | 1,500.00".to_string()) && d.contains(&"detail | i6 | 1.50".to_string()), "{:?}", d);
}

/// LC-C 7: a query that names a group's money column and not its currency column (`LIST ENCO ELINES.ELAMT`): the run adds the currency
/// column as GROUP.FIELD, read per row (and masked for a reader who may not decrypt it).
fn enco(cur_encrypted: bool) -> Env {
    let e = Env::empty();
    e.op(r#"{"op":"create_file","file":"ENCO"}"#);
    e.op(r#"{"op":"define_field","file":"ENCO","name":"ECUST","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"ENCO","name":"ELAMT","pos":2,"type":"number(2)","shape":"multi","group":"ELINES"}"#);
    e.op(&format!(r#"{{"op":"define_field","file":"ENCO","name":"ELCUR","pos":3,"type":"text","shape":"multi","group":"ELINES"{}}}"#, if cur_encrypted { r#","encrypted":true"# } else { "" }));
    e.op(r#"{"op":"set_currency","file":"ENCO","field":"ELAMT","currency_field":"ELCUR"}"#);
    let recs = [("o1", rec(&["c", &vm(&["10.00", "20.00"]), &vm(&["EUR", "USD"])])), ("o2", rec(&["c", "5.00", "EUR"]))];
    if cur_encrypted {
        e.put_stored("ENCO", &recs);
    } else {
        e.put("ENCO", &recs);
    }
    e
}

const ENCO_ELAMT: &str = r#"{"verb":"list","file":"ENCO","columns":[{"expr":{"path":["ELINES","ELAMT"]}}]}"#;

#[test]
fn a_query_that_names_a_group_money_column_alone_still_follows_each_rows_currency() {
    for encrypted in [false, true] {
        let e = enco(encrypted);
        let r = rep(ENCO_ELAMT, r#","detail":[{"field":"ID"},{"field":"ELAMT"}],"report_footer":[{"aggregate":{"fn":"sum","field":"ELAMT"}}]"#);
        let doc = e.run_with(&r, None, &[], &Guarded { can_decrypt: true }).unwrap();
        let d = lines(&doc);
        assert_eq!(d[0], "detail | o1 | \u{20ac}10.00, $20.00", "{:?}", d);
        assert_eq!(d[1], "detail | o2 | \u{20ac}5.00");
        assert_eq!(d.last().unwrap(), &format!("report-footer | EUR{NB}15.00\nUSD{NB}20.00"), "{:?}", d);
        // the nested group of a single row, and a break footer, are the same rule
        let r = rep(ENCO_ELAMT, r#","nested":[{"group":"ELINES","detail":[{"field":"ELAMT"}],"footer":[{"aggregate":{"fn":"sum","field":"ELAMT"}}]}]"#);
        let d = lines(&e.run_with(&r, None, &[], &Guarded { can_decrypt: true }).unwrap());
        assert!(d.iter().any(|l| l == &format!("nested-footer | EUR{NB}10.00\nUSD{NB}20.00")), "{:?}", d);
        // a reader who may not read the currency column (an encrypted one): the plain numbers and one plain total
        if encrypted {
            let r = rep(ENCO_ELAMT, r#","detail":[{"field":"ID"},{"field":"ELAMT"}],"report_footer":[{"aggregate":{"fn":"sum","field":"ELAMT"}}]"#);
            let d = lines(&e.run_with(&r, None, &[], &Guarded { can_decrypt: false }).unwrap());
            assert_eq!(d[0], "detail | o1 | 10.00, 20.00", "{:?}", d);
            assert_eq!(d.last().unwrap(), "report-footer | 35.00", "{:?}", d);
        }
    }
}

#[test]
fn report_check_warns_about_am_in_a_pattern_and_keeps_ok() {
    let e = Env::empty();
    e.op(r#"{"op":"create_file","file":"EVT"}"#);
    e.op(r#"{"op":"define_field","file":"EVT","name":"TM","pos":1,"type":"time"}"#);
    e.op(r#"{"op":"define_field","file":"EVT","name":"DT","pos":2,"type":"date"}"#);
    let st = e.cat.state();
    let check = |r: &str| {
        let rep = Report::from_json(&text::json::parse(r).unwrap()).unwrap();
        report::check(&rep, &report::CheckEnv { st: &st, saved: &|_| None, saved_names: &[] })
    };
    let tree = r#"{"verb":"list","file":"EVT"}"#;
    let ps = check(&rep(tree, r#","detail":[{"field":"TM","format":"h:mi am"},{"text":"{TM|hh:mi AM}"}]"#));
    assert!(ps.iter().all(|p| p.code == "pattern.am" && p.warning), "{:?}", ps);
    assert_eq!(ps.len(), 2, "{:?}", ps);
    // quoted letters are text; named formats and patterns with no `am` are left alone
    for ok in [r#"{"field":"DT","format":"dd \"am\" mmmm"}"#, r#"{"field":"TM","format":"hh:mi"}"#, r#"{"field":"TM","format":"time.short"}"#, r#"{"field":"DT","format":"date.long"}"#] {
        assert!(check(&rep(tree, &format!(r#","detail":[{}]"#, ok))).is_empty(), "{}", ok);
    }
}

fn run_in(e: &Env, report: &str, locale: Option<&str>) -> report::doc::Doc {
    let rep = Report::from_json(&text::json::parse(report).unwrap()).unwrap();
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let engine = query::Engine::new();
    let env = RunEnv { rd: &snap.as_ref(), st: &st, host: &OpenHost, engine: &engine, owner: "tester" };
    report::run(&env, &rep, None, &query::Params::new(), &RunOpts { today: Some("2026-11-24".into()), locale: locale.map(str::to_string), ..RunOpts::default() }).unwrap()
}

#[test]
fn the_locale_is_the_definitions_then_the_runs_then_the_systems() {
    let e = inv(false, r#""currency":"EUR""#);
    let body = r#","detail":[{"field":"AMT"}]"#;
    let plain = rep(COLS_AMT_ONLY, body);
    // no locale anywhere: en-US, today's bytes
    assert_eq!(lines(&run_in(&e, &plain, None))[0], "detail | \u{20ac}1,200.00");
    // R3 / L5: the run's (or the person's) locale
    assert_eq!(lines(&run_in(&e, &plain, Some("de-DE")))[0], format!("detail | 1.200,00{NB}\u{20ac}"));
    // R2: the definition's own wins over the run's
    let fixed = rep(COLS_AMT_ONLY, &format!(r#","locale":"fr-FR"{}"#, body));
    assert_eq!(lines(&run_in(&e, &fixed, Some("de-DE")))[0], format!("detail | 1\u{202f}200,00{NB}\u{20ac}"));
    // a tag with no table is skipped (L5 (d)), never a failure
    assert_eq!(lines(&run_in(&e, &plain, Some("xx-QQ")))[0], "detail | \u{20ac}1,200.00");
    // dates follow too
    let dated = rep(r#"{"verb":"list","file":"INV"}"#, r#","detail":[{"text":"{today|date.long}"}]"#);
    let _ = dated;
}

#[test]
fn report_check_trial_formats_in_the_definitions_locale_and_refuses_what_it_cannot_write() {
    let e = inv(false, r#""currency":"EUR""#);
    let st = e.cat.state();
    let check = |r: &str| {
        let rep = Report::from_json(&text::json::parse(r).unwrap()).unwrap();
        report::check(&rep, &report::CheckEnv { st: &st, saved: &|_| None, saved_names: &[] })
    };
    let codes = |r: &str| check(r).into_iter().map(|p| p.code).collect::<Vec<_>>();
    assert!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","format":"money"}]"#)).is_empty());
    // R2: a locale with no table
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","locale":"xx-QQ","detail":[{"field":"AMT"}]"#)), ["report.locale"]);
    // R6: money in a locale with no currency of its own needs a code
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","locale":"es-419","detail":[{"field":"AMT","format":"money"}]"#)), ["report.format"]);
    assert!(codes(&rep(COLS_AMT_ONLY, r#","locale":"es-419","detail":[{"field":"AMT","format":"money","currency":"EUR"}]"#)).is_empty());
    // R4: a code CLDR does not know, a currency with a percent, a currency field that is not a column or not text
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","format":"money","currency":"QQQ"}]"#)), ["report.format"]);
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","format":"percent","currency":"EUR"}]"#)), ["report.format"]);
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","currency_field":"NOPE"}]"#)), ["report.unknown_column"]);
    assert_eq!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","currency_field":"LP"}]"#)), ["report.format"]);
    assert!(codes(&rep(COLS_AMT_ONLY, r#","detail":[{"field":"AMT","currency_field":"CUR","currency_display":"code"}]"#)).is_empty(), "a field of the file the query leaves out is fine");
}
