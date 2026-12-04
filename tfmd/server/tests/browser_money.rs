// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Money in the studio, in a real browser (names table S1-S3, section 9; the shared harness `common/browser.rs`): a table and a form
//! show a field the catalog gives a currency as money in the person's locale (formatted from the stored decimal text), a form that
//! leaves the currency field out shows the plain number, the money editor accepts what the person's locale writes and keeps the
//! canonical decimal, and My access says which locale the server uses for the person's reports.  Skipped, saying so, when no Chrome
//! is installed.
#![allow(dead_code)]

mod common;

use auth::jx::Get;
use auth::Level;
use common::browser::{chrome_path, Browser};
use common::*;
use text::json::{self};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn change(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

const WITH: &str = r#"{"webmv":1,"title":"Invoices","file":"INV","allow":["read","create","update"],"sections":[{"fields":["amt","cur"]}],"list":{"columns":["amt","cur"]}}"#;
const WITHOUT: &str = r#"{"webmv":1,"title":"Amounts","file":"INV","allow":["read","update"],"sections":[{"fields":["amt"]}],"list":{"columns":["amt"]}}"#;
const APP: &str = r#"{"webmv":1,"title":"Money","menu":[{"label":"Invoices","form":"withcur"},{"label":"Amounts","form":"nocur"}]}"#;

const FORM_HELPERS: &str = r#"window.F = {
  ctl(label) { const l = [...document.querySelectorAll('main label')].find((x) => x.textContent.trim().toLowerCase().startsWith(label.toLowerCase())); if (!l) throw new Error('no label ' + label); return document.getElementById(l.htmlFor); },
  set(label, v) { const e = this.ctl(label); e.value = v; e.dispatchEvent(new Event('input', { bubbles: true })); e.dispatchEvent(new Event('change', { bubbles: true })); return true; },
  get(label) { return this.ctl(label).value; },
}; true"#;

#[test]
fn a_table_and_a_form_show_money_and_the_editor_reads_what_the_locale_writes() {
    let Some(chrome) = chrome_path() else {
        eprintln!("SKIPPED: no Chrome or Chromium is installed, so money in the studio was not driven in a browser");
        return;
    };
    let env = Env::with(Opts { cfg: Box::new(|c| c.port = Some(0)), ..Opts::default() });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(make_file(&dev, "INV", "").status, 201);
    change(&dev, r#"{"op":"define_field","file":"INV","name":"AMT","pos":1,"type":"number(2)"}"#);
    change(&dev, r#"{"op":"define_field","file":"INV","name":"CUR","pos":2,"type":"text"}"#);
    change(&dev, r#"{"op":"set_currency","file":"INV","field":"AMT","currency_field":"CUR"}"#);
    for (id, amt, cur) in [("i1", "1200.00", "EUR"), ("i2", "300.00", "USD"), ("i3", "50.50", ""), ("i4", "7.25", "XYZ")] {
        let r = dev.put(&format!("{}/files/INV/records/{}", DB, id), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"AMT":"{}","CUR":"{}"}}}}"#, amt, cur));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let files = [("forms/withcur.form.json", WITH), ("forms/nocur.form.json", WITHOUT), ("apps/money.app.json", APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    let r = admin.send("PUT", &format!("{}/apps/money/audience", DB), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let url = format!("http://localhost:{}/", env.server.as_ref().unwrap().tcp_addr().unwrap().port());
    let mut b = Browser::launch(chrome);

    b.navigate(&url);
    b.wait_sel("#signin-name");
    b.set("#signin-name", "dev1");
    b.set("#signin-password", PW);
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.eval(FORM_HELPERS);
    // S1: the table writes each amount in its record's own currency, from the decimal text; the plain number when there is none
    b.goto("#/db/main/apps/money/f/withcur");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 4", "four records");
    let html = b.eval_str("document.querySelector('#records-table tbody').innerHTML.slice(0, 900)");
    let cell = |b: &mut Browser, id: &str| b.eval_str(&format!("(document.querySelector('#records-table tbody tr[data-id=\"{}\"]') || {{cells: []}}).cells[1]?.textContent ?? 'NO ROW: ' + {:?}", id, html));
    assert_eq!(cell(&mut b, "i1"), "\u{20ac}1,200.00");
    assert_eq!(cell(&mut b, "i2"), "$300.00");
    assert_eq!(cell(&mut b, "i3"), "50.50");
    assert_eq!(cell(&mut b, "i4"), "7.25 XYZ");
    // section 9: a form that does not carry the currency field shows the plain number
    b.goto("#/db/main/apps/money/f/nocur");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 4 && document.querySelector('#records-table tbody tr[data-id=\"i1\"]').cells.length === 2", "the table of the second form");
    assert_eq!(cell(&mut b, "i1"), "1,200.00");
    assert_eq!(cell(&mut b, "i2"), "300.00");
    // the form shows the money, and an edit typed the way the locale writes it is kept canonical (S3)
    b.goto("#/db/main/apps/money/f/withcur/r/i2");
    b.wait_sel("#save");
    assert_eq!(b.eval_str("F.get('amt')"), "$300.00");
    b.eval("F.set('amt', '$1,234.5'); true");
    b.click("#save");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "a clean save");
    let r = dev.get(&format!("{}/files/INV/records/i2", DB)).json();
    assert_eq!(r.get("fields").unwrap().str("AMT"), Some("1234.50"), "the canonical decimal, never the typed text: {}", r.to_text());
    // S2: My access says which locale the server writes this person's reports in
    b.goto("#/access");
    b.wait_sel("#report-locale");
    assert!(b.text("#report-locale").contains("en-US"), "{}", b.text("#report-locale"));
    assert!(b.problems().is_empty(), "{:?}", b.problems());
}
