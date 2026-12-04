// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv locales`: the locales of the tables (names table L2, clarification 8), as text and as JSON; no data directory is read.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_wmv");

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(BIN).args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn the_command_lists_the_locales_as_text_and_json() {
    let (code, out, err) = run(&["locales"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.lines().any(|l| l == "en-US\tEnglish (United States)\tUSD"), "{}", &out[..out.len().min(400)]);
    assert!(out.lines().any(|l| l.starts_with("es-419\t") && l.ends_with("\t-")), "a region with no currency");
    assert!(out.lines().count() > 400);
    let (code, out, err) = run(&["locales", "--format", "json"]);
    assert_eq!(code, 0, "{}", err);
    let j = text::json::parse(out.trim_end()).unwrap();
    let text::json::Json::Obj(o) = &j else { panic!("an object") };
    let text::json::Json::Arr(items) = &o[0].1 else { panic!("a list") };
    assert!(items.len() > 400 && o[0].0 == "locales");
    assert!(items.iter().any(|i| i.to_text().contains("\"tag\":\"de-CH\"") && i.to_text().contains("\"currency\":\"CHF\"")));
    // the same list as the API's: the one table
    assert_eq!(items.len(), locales::list().len());
}

#[test]
fn a_bad_form_is_refused() {
    assert_ne!(run(&["locales", "--format", "xml"]).0, 0);
    assert_ne!(run(&["locales", "extra"]).0, 0);
    assert_eq!(run(&["locales", "--help"]).0, 0);
}
