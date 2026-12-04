// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The LC known answers: every case of `cleanroom/shared/kat/lc-kat.json` (made from the pinned CLDR 49.0.0 by `make-lc-kat.py`)
//! through `format` and `parse`, byte for byte.

use basic_vm::format::{self, Opts, ParseOpts, Shown};
use basic_vm::{TagKind, Value};
use text::json::{self, Json};

fn get<'a>(j: &'a Json, k: &str) -> Option<&'a Json> {
    match j {
        Json::Obj(v) => v.iter().find(|(a, _)| a == k).map(|(_, b)| b),
        _ => None,
    }
}

fn s<'a>(j: &'a Json, k: &str) -> Option<&'a str> {
    match get(j, k) {
        Some(Json::Str(x)) => Some(x),
        _ => None,
    }
}

fn items<'a>(j: &'a Json, k: &str) -> &'a [Json] {
    match get(j, k) {
        Some(Json::Arr(v)) => v,
        _ => &[],
    }
}

fn kat() -> Json {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cleanroom/shared/kat/lc-kat.json");
    json::parse(&std::fs::read_to_string(p).expect("lc-kat.json")).expect("lc-kat.json is JSON")
}

fn value_of(typ: &str, v: &str) -> Value {
    match typ {
        "date" => Value::Tag(TagKind::Date, v.replace('-', "")),
        "time" => Value::Tag(TagKind::Time, format!("{}00", v.replace(':', ""))),
        "datetime" => {
            let (d, t) = v.split_once('T').unwrap();
            Value::Tag(TagKind::DateTime, format!("{}{}00", d.replace('-', ""), t.replace(':', "")))
        }
        _ => Value::Str(v.to_string()),
    }
}

fn opts_of(case: &Json, computed: bool) -> Opts {
    let mut o = Opts::default();
    let src = if computed { get(case, "computed") } else { get(case, "options") };
    if let Some(Json::Obj(v)) = src {
        for (k, val) in v {
            match (k.as_str(), val) {
                ("currency", Json::Bool(b)) => o.currency = Some(*b),
                ("currency", Json::Str(c)) => o.currency_code = Some(c.clone()),
                ("currency_display", Json::Str(c)) => o.currency_display = Some(c.clone()),
                ("decimals", Json::Num(n)) => o.decimals = n.parse().ok(),
                ("width", Json::Num(n)) => o.width = n.parse().ok(),
                ("negative", Json::Str(c)) => o.negative = Some(c.clone()),
                ("fill", Json::Str(c)) => o.fill = Some(c.clone()),
                ("locale", Json::Str(c)) => o.locale = Some(c.clone()),
                (other, _) => panic!("an option the test does not know: {other}"),
            }
        }
    }
    o
}

fn shown(v: &Value) -> String {
    match v {
        Value::Tag(TagKind::Date, d) => format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]),
        Value::Tag(TagKind::Time, t) => format!("{}:{}:{}", &t[0..2], &t[2..4], &t[4..6]),
        Value::Tag(_, t) | Value::Str(t) => t.clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn every_case_of_the_known_answers() {
    let k = kat();
    let mut bad: Vec<String> = Vec::new();
    let (mut nf, mut ne, mut np) = (0, 0, 0);
    // format
    for c in items(&k, "format") {
        nf += 1;
        let id = s(c, "id").unwrap();
        let mut o = opts_of(c, false);
        if let Some(t) = s(c, "locale") {
            o.locale = Some(t.to_string());
        }
        let v = value_of(s(c, "type").unwrap(), s(c, "value").unwrap());
        let want = s(c, "expect").unwrap();
        match format::format_value(&format::default_locale(), &v, s(c, "format"), &o) {
            Ok(Shown::Text(t)) if t == want => {}
            other => bad.push(format!("{id}: want {want:?}, got {:?}", other.map(|x| match x { Shown::Text(t) | Shown::Invalid(t) => t })))
        }
    }
    // the errors
    for c in items(&k, "errors") {
        ne += 1;
        let id = s(c, "id").unwrap();
        let mut o = opts_of(c, get(c, "computed").is_some());
        if let Some(t) = s(c, "locale") {
            o.locale = Some(t.to_string());
        }
        let v = value_of(s(c, "type").unwrap(), s(c, "value").unwrap());
        let code = s(c, "error").unwrap();
        match format::format_value(&format::default_locale(), &v, s(c, "format"), &o) {
            Err(e) if e.starts_with(&format!("{code}: ")) => {
                if let Some(names) = s(c, "names") {
                    if !e.contains(names) {
                        bad.push(format!("{id}: the message should name {names}: {e}"));
                    }
                }
            }
            other => bad.push(format!("{id}: want error {code}, got {:?}", other.map(|x| match x { Shown::Text(t) | Shown::Invalid(t) => t }))),
        }
    }
    // parse
    for c in items(&k, "parse") {
        np += 1;
        let id = s(c, "id").unwrap();
        let loc = format::locale(s(c, "locale").unwrap_or("en-US")).expect("locale");
        let po = ParseOpts { locale: None, currency: match get(c, "options") { Some(o) => s(o, "currency").map(|x| x.to_string()), None => None } };
        let want = s(c, "expect");
        let got = format::parse_value(&loc, s(c, "text").unwrap(), s(c, "kind").unwrap(), s(c, "format"), &po);
        match (got, want) {
            (Ok(Some(v)), Some(w)) => {
                let g = if s(c, "kind") == Some("boolean") { if v == Value::bool(true) { "1".to_string() } else { "0".to_string() } } else { shown(&v) };
                if g != w {
                    bad.push(format!("{id}: want {w:?}, got {g:?}"));
                }
            }
            (Ok(None), None) => {}
            (g, w) => bad.push(format!("{id}: want {w:?}, got {g:?}")),
        }
    }
    assert_eq!((nf, ne, np), (158, 10, 47), "the known answers are 215 cases");
    assert!(bad.is_empty(), "{} of {} cases differ:\n{}", bad.len(), nf + ne + np, bad.join("\n"));
}
