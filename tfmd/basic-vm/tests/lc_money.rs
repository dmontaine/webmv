// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! A field the catalog shows as money, in BASIC (names table M10, M11, M14, clarifications 5, 6, 11): `format(rec.FIELD)` with no
//! format named writes money in the field's currency (a code, or the record's own currency field); `format(x, 'money')` takes the
//! field's currency rather than the locale's; an empty currency field or one that is not a code gives the plain number; the value
//! stays the canonical decimal everywhere else (arithmetic, JSON).
mod common;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::harness::*;
use basic_vm::*;
use common::*;
use std::sync::Arc;

const FM: char = '\u{1d}';

fn db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    let f = |n: &str, t: FieldType| FieldInfo { name: n.into(), ty: t, checked: false };
    cat.add("orders", vec![f("amount", FieldType::Number { scale: 2 }), f("cur", FieldType::Text), f("whole", FieldType::Number { scale: 0 }), f("four", FieldType::Number { scale: 4 })]);
    let info = cat.files.last_mut().unwrap();
    info.money = vec![Some(MoneySpec { code: None, from: Some(1), row_from: None }), None, Some(MoneySpec { code: Some("USD".into()), from: None, row_from: None }), Some(MoneySpec { code: Some("USD".into()), from: None, row_from: None })];
    let d = MemDb::new(cat);
    let ks = d.catalog.file("orders").unwrap().keyspace;
    let mut s = d.session();
    for (id, cur) in [("O1", "EUR"), ("O2", ""), ("O3", "XYZ"), ("O4", "eur")] {
        s.write(ks, id.as_bytes(), format!("1234.50{FM}{cur}{FM}1235{FM}123.4567").as_bytes()).unwrap();
    }
    d
}

fn out(src: &str, locale: Option<&str>) -> String {
    let d = db();
    let prog = match compile("t.bas", src, &CompileOptions::default()) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|x| x.text()).collect::<Vec<_>>().join("\n")),
    };
    let cfg = Config { locale: locale.map(str::to_string), ..cfg() };
    let mut vm = Vm::new(cfg, Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(d.context());
    match vm.run() {
        Ok(Outcome::Finished) => buf.text(),
        o => panic!("{:?} (output {:?})", o, buf.text()),
    }
}

#[test]
fn a_money_field_formats_as_money_with_no_format_named() {
    let src = "o = read(orders, 'O1')\nprint format(o.amount)\nprint format(o.whole)\nprint format(o.four)\nprint format(o.amount, 'money')\nprint format(o.amount, 'number')\nprint format(o.amount, 'money', currency = 'GBP')\nprint o.amount + 1\nprint o.amount\n";
    // the field's currency (here the record's own EUR), places the larger of the field's and the currency's (M14), the explicit currency
    // winning, and the stored value untouched
    assert_eq!(out(src, None), "\u{20ac}1,234.50\n$1,235.00\n$123.4567\n\u{20ac}1,234.50\n1,234.50\n\u{a3}1,234.50\n1235.5\n1234.50\n");
    assert_eq!(out("o = read(orders, 'O1')\nprint format(o.amount)\n", Some("de-DE")), "1.234,50\u{a0}\u{20ac}\n");
}

#[test]
fn an_empty_or_unknown_currency_field_gives_the_plain_number_or_the_text() {
    let src = "for each o in orders\n   print o.id : ' ' : format(o.amount)\nnext o\n";
    assert_eq!(out(src, None), "O1 \u{20ac}1,234.50\nO2 1,234.50\nO3 1,234.50 XYZ\nO4 \u{20ac}1,234.50\n");
    // 'money' on such a field is the same: the field's currency, not the locale's
    assert_eq!(out("o = read(orders, 'O2')\nprint format(o.amount, 'money')\n", None), "1,234.50\n");
    assert_eq!(out("o = read(orders, 'O3')\nprint format(o.amount, 'money')\n", None), "1,234.50 XYZ\n");
}
