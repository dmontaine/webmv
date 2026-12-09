// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The studio pages in a real browser (E7b-1): headless Chrome driven over the DevTools protocol
//! (the shared harness, `common/browser.rs`),
//! against a real server on a loopback port. A user opens an app, lists, edits, saves and meets a
//! conflict; a developer builds a report and exports CSV; the sheet view loads with no CSP violation
//! and its edits write records; every page fits a phone in light and dark. The tests skip, saying so,
//! when no Chrome / Chromium is installed.
#![allow(dead_code)]

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use common::browser::{chrome_path, Browser};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use text::json::{self, Json};

fn totp_for(secret_b32: &str) -> String {
    let secret = auth::totp::base32_decode(secret_b32).unwrap();
    format!("{:06}", auth::totp::totp(&secret, http::timefmt::now_ms() / 1000, 6))
}

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

const ORDERS_FORM: &str = r#"{"webmv":1,"title":"Orders","file":"ORDERS","allow":["read","create","update","delete"],
 "sections":[{"title":"Order","fields":["status","qty","note","customer","item","lqty","tags"]}],
 "list":{"columns":["status","qty","note"],"filters":["status"]},
 "rules":[{"when":"status = 'rush'","then":"require","fields":["note"]}]}"#;
const OPEN_QUERY: &str = r#"{"webmv":1,"title":"By status","sentence":"LIST ORDERS STATUS QTY WHERE STATUS = :status","params":[{"name":"status","type":"text","required":true,"label":"Status"}]}"#;
const SALES_APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Orders","form":"orders"},{"label":"By status","query":"bystatus"}]}"#;

fn change(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

/// The studio's world: the database with ORDERS (a ref, a group, a list) and three records, one
/// app published to the users and developers, and the browser.  dev1 and user1 sign in with PW.
fn setup() -> Option<(Env, Browser, String, Client)> {
    setup_in(None)
}

/// `setup`, with an operator directory of language catalogs when one is given (`i18n_dir`).
fn setup_in(i18n_dir: Option<PathBuf>) -> Option<(Env, Browser, String, Client)> {
    let Some(chrome) = chrome_path() else {
        eprintln!("SKIPPED: no Chrome or Chromium is installed, so the studio was not driven in a browser");
        return None;
    };
    let env = Env::with(Opts { cfg: Box::new(move |c| { c.port = Some(0); c.api.i18n_dir = i18n_dir.clone(); }), ..Opts::default() });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    for f in ["CUSTOMERS", "ORDERS", "PAT"] {
        assert_eq!(make_file(&dev, f, "").status, 201);
    }
    change(&dev, r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
    // PAT holds an encrypted field (the admin pages narrow a grant on it); it is made encrypted below, by name, in admin mode.
    change(&dev, r#"{"op":"define_field","file":"PAT","name":"NAME","pos":1,"type":"text"}"#);
    change(&dev, r#"{"op":"define_field","file":"PAT","name":"DX","pos":2,"type":"text"}"#);
    for (n, pos, ty, extra) in [
        ("STATUS", 1, "text", ""),
        ("QTY", 2, "integer", ""),
        ("NOTE", 3, "text", ""),
        ("CUSTOMER", 4, "ref", r#","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}"#),
        ("ITEM", 5, "text", r#","shape":"multi","group":"LINES""#),
        ("LQTY", 6, "integer", r#","shape":"multi","group":"LINES""#),
        ("TAGS", 7, "text", r#","shape":"multi""#),
    ] {
        change(&dev, &format!(r#"{{"op":"define_field","file":"ORDERS","name":"{}","pos":{},"type":"{}"{}}}"#, n, pos, ty, extra));
    }
    assert_eq!(dev.put(&format!("{}/files/CUSTOMERS/records/C1", DB), &[("If-None-Match", "*")], &recn(&[("NAME", "Acme")])).status, 201);
    for (id, status, qty) in [("O1", "open", "5"), ("O2", "open", "6"), ("O3", "closed", "7")] {
        let r = dev.put(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-None-Match", "*")], &order_body(status, qty));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let files = [("forms/orders.form.json", ORDERS_FORM), ("queries/bystatus.query.json", OPEN_QUERY), ("apps/sales.app.json", SALES_APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    encrypt_fields(&admin, "PAT", &["DX"]);
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    let r = admin.send("PUT", &format!("{}/apps/sales/audience", DB), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let url = format!("http://localhost:{}/", env.server.as_ref().unwrap().tcp_addr().unwrap().port());
    let b = Browser::launch(chrome);
    Some((env, b, url, dev))
}

impl Browser {
    /// A key with modifiers (1 alt, 2 ctrl, 4 meta, 8 shift), as a keyboard sends it.
    fn press_mod(&mut self, key: &str, code: &str, vk: u32, modifiers: u32) {
        for ty in ["keyDown", "keyUp"] {
            self.call("Input.dispatchKeyEvent", &format!("{{\"type\":\"{}\",\"key\":\"{}\",\"code\":\"{}\",\"windowsVirtualKeyCode\":{},\"modifiers\":{}}}", ty, key, code, vk, modifiers), true);
        }
    }
    fn blur(&mut self) {
        self.eval("document.activeElement && document.activeElement.blur(); true");
    }
    fn status(&mut self) -> String {
        self.eval_str("(document.querySelector('#status, #sheet-status, #rb-status') || {textContent: ''}).textContent")
    }
}

/// A whole ORDERS record by field name: the group LINES is rows, the list TAGS a list.
fn order_body(status: &str, qty: &str) -> String {
    format!(
        r#"{{"fields":{{"STATUS":{},"QTY":{},"NOTE":"n-1","CUSTOMER":"C1","LINES":[{{"ITEM":"a","LQTY":"1"}},{{"ITEM":"b","LQTY":"2"}}],"TAGS":["t1","t2"]}}}}"#,
        esc(status),
        esc(qty)
    )
}

/// What ORDERS record `id` holds in field `name`, as JSON text (`"open"`, `["t1","t2"]`, `[{"ITEM":"a",...}]`).
fn order_field(dev: &Client, id: &str, name: &str) -> String {
    let r = dev.get(&format!("{}/files/ORDERS/records/{}", DB, id));
    assert_eq!(r.status, 200, "{}", r.text());
    r.json().get("fields").and_then(|f| f.get(name)).unwrap_or_else(|| panic!("no field {} in {}", name, r.text())).to_text()
}

/// The STATUS of ORDERS record `id`, as JSON text (`"open"`).
fn raw_status(dev: &Client, id: &str) -> String {
    order_field(dev, id, "STATUS")
}

/// Changes fields of an ORDERS record the way another person's client would: a PATCH with the record's current ETag.
fn patch_order(dev: &Client, id: &str, fields: &str) {
    let etag = dev.get(&format!("{}/files/ORDERS/records/{}", DB, id)).header("etag").unwrap().to_string();
    let r = dev.patch(&format!("{}/files/ORDERS/records/{}", DB, id), &[("If-Match", &etag)], &format!("{{\"fields\":{}}}", fields));
    assert_eq!(r.status, 200, "{}", r.text());
}

fn sign_in_ui(b: &mut Browser, name: &str, pw: &str) {
    b.wait_sel("#signin-name");
    b.set("#signin-name", name);
    b.set("#signin-password", pw);
    b.click("button[type=submit]");
}

/// Helpers for filling a generated form as a person does: by the label.
const FORM_HELPERS: &str = r#"window.F = {
  ctl(label) { const l = [...document.querySelectorAll('main label')].find((x) => x.textContent.trim().toLowerCase().startsWith(label.toLowerCase())); if (!l) throw new Error('no label ' + label + ' on: ' + document.body.innerText.slice(0, 300)); return document.getElementById(l.htmlFor); },
  set(label, v) { const e = this.ctl(label); e.value = v; e.dispatchEvent(new Event('input', { bubbles: true })); e.dispatchEvent(new Event('change', { bubbles: true })); return true; },
  get(label) { return this.ctl(label).value; },
}; true"#;

fn user_into_form(b: &mut Browser, url: &str, who: &str, hash: &str, ready: &str) {
    b.navigate(url);
    sign_in_ui(b, who, PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.eval(FORM_HELPERS);
    b.goto(hash);
    b.wait_sel(ready);
}

fn saved(b: &mut Browser) {
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "a clean save");
}

#[test]
fn a_user_opens_an_app_lists_edits_saves_and_meets_a_conflict() {
    let Some((env, mut b, url, dev)) = setup() else { return };
    b.navigate(&url);
    sign_in_ui(&mut b, "user1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.eval(FORM_HELPERS);
    // The home of a user: the apps published to them, from GET /db/main/apps.
    b.goto("#/apps");
    b.wait_sel("#app-cards a[data-app=sales]");
    assert!(b.text("main").contains("Sales"), "{}", b.text("main"));
    b.click("#app-cards a[data-app=sales]");
    b.wait_sel("#app-menu a[data-form=orders]");
    assert_eq!(b.count("#app-menu a[data-query=bystatus]"), 1);
    b.click("#app-menu a[data-form=orders]");
    b.wait_sel("#records-table");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 3", "three records");
    // The list is the table control: a grid with its roles, one tab stop, the count the server gave.
    assert_eq!(b.eval_str("document.querySelector('.tbl-grid').getAttribute('role') + ' ' + document.querySelector('.tbl-grid').getAttribute('aria-rowcount')"), "grid 4");
    assert_eq!(b.eval_str("document.querySelector('#tbl-count').textContent"), "3 records");
    // The menu bar, the finder and the help come from the page's action table.
    assert!(b.count("#menubar .menu") >= 3);
    assert_eq!(b.eval_str("[...document.querySelectorAll('#menubar .menu > button')].map(x => x.textContent).join()"), "File,Edit,View,Go,Help");
    b.click("#menubar [data-menu=File] > button");
    assert_eq!(b.eval_str("String(document.querySelector('#menubar [data-menu=File] ul').hidden)"), "false");
    b.click("#menubar [data-menu=File] > button");
    // Search, filter and sort (only visible fields).
    b.set("#list-q", "closed");
    b.eval("T.submit('[role=search]')");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 1", "one record for closed");
    assert!(b.text("#records-table").contains("O3"));
    b.goto("#/db/main/apps/sales/f/orders");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 3 && document.getElementById('list-q').value === ''", "a fresh list");
    // A header filter: the status column's own, with its chip.
    b.click("th button[data-filter=status]");
    b.wait_sel("#tblf-status-value");
    b.set("#tblf-status-value", "open");
    b.click("#tbl-apply");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 2", "two open records");
    assert_eq!(b.text(".tbl-chip span"), "STATUS is open", "the chip says the column as the form labels it");
    assert_eq!(b.eval_str("document.querySelector('th button[data-filter=status]').getAttribute('aria-pressed')"), "true");
    b.click("th button[data-sort=qty]");
    b.wait_for("location.hash.includes('sort=qty') && !location.hash.includes('sort=-qty')", "ascending");
    b.wait_sel("th[aria-sort=ascending]");
    b.wait_for("document.querySelector('#records-table tbody tr td a')?.textContent === 'O1'", "O1 first");
    b.click("th button[data-sort=qty]");
    b.wait_for("location.hash.includes('sort=-qty')", "descending");
    b.wait_for("document.querySelector('#records-table tbody tr td a')?.textContent === 'O2'", "O2 first");
    // A sort by a field that is not on the form is refused by the server: the page never asks.
    assert_eq!(user_get(&env, "/api/v1/dbs/main/apps/sales/forms/orders/records?sort=secret").status, 400);
    // The context menu of a row.
    b.eval("document.querySelector('#records-table tbody tr').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 })); true");
    b.wait_sel(".ctxmenu [data-action=open]");
    b.click(".ctxmenu [data-action=open]");
    b.wait_sel("#save");
    // The form: labels, fields from the frozen form, the group as a nested grid.
    assert_eq!(b.count("[data-group] table"), 1);
    assert_eq!(b.count("[data-group] tbody tr"), 2);
    assert_eq!(b.eval_str("F.get('status')"), "open");
    // A rule: rush needs a note. The page says so first; Ctrl-S is the keyboard's way to save.
    b.eval("F.set('status', 'rush'); F.set('note', ''); F.ctl('note').focus(); true");
    b.press_mod("s", "KeyS", 83, 2);
    b.wait_for("document.querySelector('#status')?.textContent.includes('need a value')", "the rule's refusal");
    assert_eq!(raw_status(&dev, "O2"), "\"open\"");
    b.eval("F.set('note', 'rushed'); true");
    b.press_mod("s", "KeyS", 83, 2);
    saved(&mut b);
    assert_eq!(raw_status(&dev, "O2"), "\"rush\"");
    // A line added to the group goes whole: every column.
    b.click(".group-add");
    b.eval("(() => { const r = [...document.querySelectorAll('[data-group] tbody tr')].pop(); const i = r.querySelectorAll('input'); i[0].value = 'c'; i[0].dispatchEvent(new Event('input', { bubbles: true })); i[1].value = '3'; i[1].dispatchEvent(new Event('input', { bubbles: true })); return true; })()");
    b.click("#save");
    saved(&mut b);
    assert_eq!(order_field(&dev, "O2", "LINES"), r#"[{"ITEM":"a","LQTY":"1"},{"ITEM":"b","LQTY":"2"},{"ITEM":"c","LQTY":"3"}]"#);
    // A ref field looks its target up through the lookup route.
    b.eval("F.set('customer', 'A'); true");
    b.wait_for("[...document.querySelectorAll('main datalist option')].some(o => o.value === 'C1')", "the lookup offers C1");
    // Someone else changes the record: saving shows both versions and asks.
    patch_order(&dev, "O2", r#"{"STATUS":"theirs"}"#);
    b.eval("F.set('customer', ''); F.set('qty', '9'); true");
    b.click("#save");
    b.wait_sel("#conflict-table");
    assert!(b.text("#conflict-table").contains("theirs") && b.text("#conflict-table").contains("rush"), "{}", b.text("#conflict-table"));
    // Overwriting is never the nudged choice: Cancel is focused and the primary button; the two choices are equal.
    assert_eq!(b.eval_str("document.activeElement.id"), "cancel-conflict");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#conflict button')].map(x => x.id + ':' + x.classList.contains('primary')).join()"), "take-theirs:false,keep-mine:false,cancel-conflict:true");
    assert_eq!(b.count("#etag"), 0, "no raw version hash on the page");
    assert!(!b.text("main").contains("Version"), "{}", b.text("main"));
    // Esc cancels the conflict and stays on the record; the next save meets it again.
    b.press("Escape", "Escape", 27, "");
    b.wait_for("document.getElementById('conflict').children.length === 0 && location.hash.includes('/r/')", "Esc dismissed the conflict");
    b.click("#save");
    b.wait_sel("#conflict-table");
    b.click("#keep-mine");
    saved(&mut b);
    assert_eq!((raw_status(&dev, "O2"), order_field(&dev, "O2", "QTY")), ("\"theirs\"".to_string(), "\"9\"".to_string()), "their field kept, mine written");
    // A second conflict: take theirs.
    patch_order(&dev, "O2", r#"{"NOTE":"third party"}"#);
    b.eval("F.set('qty', '11'); true");
    b.click("#save");
    b.wait_sel("#take-theirs");
    b.click("#take-theirs");
    b.wait_for("document.getElementById('conflict').children.length === 0 && F.get('note') === 'third party'", "their version in the form");
    // Markup in a value is text: saved, read back, never run.
    b.eval("F.set('note', '<img src=x onerror=\"window.pwned=1\"><script>window.pwned=2</script>'); true");
    b.click("#save");
    saved(&mut b);
    b.navigate(&format!("{}#/db/main/apps/sales/f/orders/r/O2", url));
    b.wait_sel("#save");
    assert_eq!(b.count("main img, main script"), 0);
    assert_eq!(b.eval_str("String(window.pwned)"), "undefined");
    assert!(b.eval_str("F.get('note')").contains("<img src=x onerror"));
    // The finder (Ctrl-Shift-P), help (F1) and the keys that are typing in a field.
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    b.set("#finder-q", "list");
    b.press("Enter", "Enter", 13, "\r");
    b.wait_for("location.hash.endsWith('/f/orders')", "the finder went back to the list");
    b.wait_sel("#records-table");
    b.blur();
    b.press("F1", "F1", 112, "");
    b.wait_sel("#help");
    assert!(b.text("#help").contains("New record") && b.text("#help").contains("Ctrl+Shift+P"), "{}", b.text("#help"));
    b.press("Escape", "Escape", 27, "");
    b.wait_for("!document.querySelector('dialog[open]')", "the help closed with Escape");
    b.blur();
    b.press("/", "Slash", 191, "/");
    b.wait_sel("#finder-q");
    b.press("Escape", "Escape", 27, "");
    b.wait_for("!document.querySelector('dialog[open]')", "the finder closed");
    // Typing '/' or '?' into the search box is typing.
    b.eval("document.getElementById('list-q').focus(); true");
    b.press("/", "Slash", 191, "/");
    assert_eq!(b.count("dialog[open]"), 0);
    // A new record: the keys of the table (n).
    b.blur();
    b.press("n", "KeyN", 78, "n");
    b.wait_sel("#record-id");
    b.set("#record-id", "O9");
    b.eval("F.set('status', 'open'); F.set('qty', '3'); F.set('note', 'fresh'); true");
    b.click("#save");
    b.wait_for("location.hash.endsWith('/r/O9')", "the new record's form");
    assert_eq!(raw_status(&dev, "O9"), "\"open\"");
    // Delete is confirmed, with Cancel the default; typing nothing is needed for one record.
    b.wait_sel("#delete");
    b.click("#delete");
    b.wait_sel("#confirm-cancel");
    assert_eq!(b.eval_str("document.activeElement.id"), "confirm-cancel");
    b.click("#confirm-cancel");
    b.wait_for("!document.querySelector('dialog[open]') && !document.getElementById('confirm')", "cancelled and gone");
    assert_eq!(dev.get(&format!("{}/files/ORDERS/records/O9", DB)).status, 200);
    b.click("#delete");
    b.wait_sel("dialog[open] #confirm-ok");
    b.click("#confirm-ok");
    b.wait_for("location.hash.endsWith('/f/orders')", "the list after delete");
    // The page the delete went back to loads on its own: wait until it is drawn (three records now) before leaving it,
    // or its late answer would be drawn over the next page (the order of two page loads is not the order they were asked in).
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 3", "the list drawn after the delete");
    assert_eq!(dev.get(&format!("{}/files/ORDERS/records/O9", DB)).status, 404);
    // The saved query of the app.
    b.goto("#/db/main/apps/sales/q/bystatus");
    b.wait_sel("#qp-status");
    b.set("#qp-status", "closed");
    b.click("#run-query");
    b.wait_for("document.querySelectorAll('#query-table tbody tr').length === 1", "the saved query's row");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

/// DF-1: a list page whose first load is still in flight never writes its address over the page the
/// person has gone to (New record, a breadcrumb, Back).
#[test]
fn a_list_page_still_loading_never_rewrites_the_address_after_the_person_has_left_it() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    b.navigate(&url);
    sign_in_ui(&mut b, "user1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.goto("#/db/main/apps/sales");
    b.wait_sel("#app-menu");
    // The layout request waits for a release; the list's first page request (POST .../table, made by reload() after updateAddress()) sets a flag.
    b.eval(
        r#"(() => {
  const f = window.fetch.bind(window);
  let release; const gate = new Promise((r) => { release = r; });
  window.__release = () => release(true);
  window.__records = false;
  let released = false;
  gate.then(() => { released = true; });
  window.fetch = (u, o) => {
    const s = String(u);
    if (s.includes('/table/layout') && (!o || !o.method || o.method === 'GET')) return gate.then(() => f(u, o));
    if (released && s.endsWith('/forms/orders/table')) window.__records = true;
    return f(u, o);
  };
  return true;
})()"#,
    );
    b.goto("#/db/main/apps/sales/f/orders");
    b.wait_sel("#records-table");
    b.goto("#/db/main/apps/sales/f/orders/r/O1");
    b.wait_sel("#save");
    b.eval("window.__release(); true");
    b.wait_for("window.__records === true", "the list's first records request after the release");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(b.eval_str("location.hash"), "#/db/main/apps/sales/f/orders/r/O1", "the address was rewritten by the page that was left");
    assert_eq!(b.count("#save"), 1, "the record form is still shown");
}

/// The tests reach the sheet's state through a function THEY hand the page; the served page
/// exposes nothing of its own.
fn test_hook(b: &mut Browser) {
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("window.__webmv_test_hook = (s) => { window.sheetDebug = s; };".into()).to_text()), true);
}

/// Waits (up to 15 s) for something outside the page to become true.
fn until(what: &str, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(15), "waited 15 s for {}", what);
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn user_get(env: &Env, path: &str) -> Resp {
    env.token_client("user1", Level::User).get(path)
}

#[test]
fn a_developer_builds_a_report_runs_it_pages_through_it_and_exports_csv() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    for i in 0..30 {
        let r = dev.put(&format!("{}/files/ORDERS/records/P{:02}", DB, i), &[("If-None-Match", "*")], &format!(r#"{{"fields":{{"STATUS":"paged","QTY":"{}","NOTE":"x, \"quoted\""}}}}"#, i));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    user_into_form(&mut b, &url, "dev1", "#/db/main", "a.report-link");
    b.click("a.report-link[aria-label='Report on ORDERS']");
    b.wait_sel("#rb-file");
    assert_eq!(b.eval_str("document.getElementById('rb-file').value"), "ORDERS");
    // the sentence is the server's (POST .../query/sentence): it arrives a moment after the change
    b.wait_for("document.getElementById('rb-sentence').textContent.startsWith('LIST ORDERS')", "the server's sentence for the file");
    assert_eq!(b.eval_str("String(performance.getEntriesByType('resource').some((e) => e.name.includes('/query/sentence')))"), "true", "the page asked the server for the sentence");
    // A condition: typed, with the sentence live beside it.
    b.click("#add-condition");
    b.eval("(() => { const r = document.querySelector('[data-cond=\"0\"]'); const s = r.querySelectorAll('select'); s[0].value = 'STATUS'; s[0].dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
    b.wait_sel("[data-cond=\"0\"] input[aria-label='Value of condition 1']");
    b.set("[data-cond=\"0\"] input[aria-label='Value of condition 1']", "paged");
    b.wait_for("document.getElementById('rb-sentence').textContent.includes('WHERE STATUS = \"paged\"')", "the sentence follows the condition");
    // A value that does not fit the type is refused in words, and the report will not run.
    b.click("#add-condition");
    b.eval("(() => { const r = document.querySelector('[data-cond=\"1\"]'); const s = r.querySelectorAll('select'); s[0].value = 'QTY'; s[0].dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
    b.wait_sel("[data-cond=\"1\"] input[aria-label='Value of condition 2']");
    b.set("[data-cond=\"1\"] input[aria-label='Value of condition 2']", "many");
    b.wait_for("document.getElementById('cond-msg-1').textContent.includes('not a number')", "the typed refusal");
    b.click("#rb-run");
    b.wait_for("document.querySelector('#rb-status .error')", "the refusal to run");
    b.set("[data-cond=\"1\"] input[aria-label='Value of condition 2']", "10");
    b.eval("(() => { const s = document.querySelector('[data-cond=\"1\"] select[aria-label=\"Comparison 2\"]'); s.value = '>='; s.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
    b.wait_sel("[data-cond=\"1\"] input[aria-label='Value of condition 2']");
    b.set("[data-cond=\"1\"] input[aria-label='Value of condition 2']", "10");
    b.wait_for("document.getElementById('rb-sentence').textContent.includes('QTY >= 10')", "the second condition");
    // A sort, largest first, and a total of QTY.
    b.click("#add-sort");
    b.eval("(() => { const r = document.querySelector('[data-sort=\"0\"]'); const s = r.querySelector('select'); s.value = 'QTY'; s.dispatchEvent(new Event('change', { bubbles: true })); r.querySelector('input[type=checkbox]').click(); return true; })()");
    b.wait_for("document.getElementById('rb-sentence').textContent.includes('BY QTY DESC')", "the sort");
    b.eval("(() => { const r = document.querySelector('[data-col]'); r.querySelector('select[aria-label^=\"Total\"]'); return true; })()");
    b.click("#rb-run");
    b.wait_sel("#rb-table");
    // The sentence shown is the same query as the tree that ran: run it as a sentence, count the rows.
    assert_eq!(b.eval_str("(async () => { const s = (await (await fetch('/api/v1/system/session')).json()).csrf; const r = await fetch('/api/v1/dbs/main/query', {method:'POST', headers:{'Content-Type':'application/json','X-CSRF-Token':s}, body: JSON.stringify({sentence: document.getElementById('rb-sentence').textContent})}); return String((await r.json()).row_count); })()"), "20", "the sentence and the tree disagree");
    // 30 paged records, QTY >= 10: 20 of them; 25 per page: one page, no further.
    assert_eq!(b.count("#rb-table tbody tr"), 20, "{}", b.text("#rb-count"));
    assert_eq!(b.count("#rb-next"), 0);
    // Without the QTY condition the answer is 30 records and a second page.
    b.click("[data-cond=\"1\"] button[aria-label='Remove condition 2']");
    b.click("#rb-run");
    b.wait_for("document.querySelectorAll('#rb-table tbody tr').length === 25", "the first page of 25");
    b.click("#rb-next");
    b.wait_for("document.querySelectorAll('#rb-table tbody tr').length === 30", "both pages");
    // CSV: the whole answer, the cells quoted properly.
    b.eval("window.__csv = null; const orig = URL.createObjectURL; URL.createObjectURL = (blob) => { blob.text().then((t) => { window.__csv = t; }); return orig.call(URL, blob); }; true");
    b.click("#rb-csv");
    b.wait_for("window.__csv !== null", "the CSV export");
    let csv = b.eval_str("window.__csv");
    let lines: Vec<&str> = csv.trim_end().split("\r\n").collect();
    assert_eq!(lines.len(), 31, "{}", &csv[..200.min(csv.len())]);
    assert!(lines[0].starts_with("ID,") || lines[0].contains("STATUS"), "{}", lines[0]);
    assert!(csv.contains("\"x, \"\"quoted\"\"\""), "{}", &csv[..300.min(csv.len())]);
    // Print opens the browser's own print box (checked by a stub).
    b.eval("window.__printed = 0; window.print = () => { window.__printed += 1; }; true");
    b.click("#rb-print");
    assert_eq!(b.eval_str("String(window.__printed)"), "1");
    // The action finder of this page lists its actions and says why one is not available.
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    b.set("#finder-q", "csv");
    b.wait_for("document.querySelector('#finder .finder-list [data-action=csv]')", "the csv action in the finder");
    b.press("Escape", "Escape", 27, "");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn the_sheet_loads_without_csp_violations_and_its_edits_write_records_and_plan_bulk_changes() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("window.__csp = []; document.addEventListener('securitypolicyviolation', (e) => window.__csp.push(e.violatedDirective + ' ' + e.blockedURI), true);".into()).to_text()), true);
    test_hook(&mut b);
    user_into_form(&mut b, &url, "dev1", "#/db/main", "a.sheet-link");
    let href = b.eval_str("document.querySelector(\"a.sheet-link[aria-label='Sheet of ORDERS']\").getAttribute('href')");
    assert_eq!(href, "/console/sheet.html#/db/main/f/ORDERS");
    b.navigate(&format!("{}console/sheet.html#/db/main/f/ORDERS", url));
    b.wait_for("window.sheetDebug && sheetDebug.M.rows.length === 3", "the sheet's three records");
    b.wait_for("document.querySelectorAll('canvas').length > 0", "Univer drew");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    assert_eq!(b.eval_str("String(document.querySelectorAll('style').length)"), "0", "no style element was inserted");
    assert!(b.eval_str("getComputedStyle(document.documentElement).getPropertyValue('--univer-primary-500')").trim().starts_with('#'), "Univer's theme variables reached the page");
    assert_eq!(b.eval_str("sheetDebug.M.cols.map(c => c.name).join()"), "ID,STATUS,QTY,NOTE,CUSTOMER,LINES (lines),TAGS");
    assert_eq!(b.eval_str("JSON.stringify(sheetDebug.readGrid()[0])"), "[\"O1\",\"open\",\"5\",\"n-1\",\"C1\",\"2 lines\",\"t1; t2\"]");
    // An edit of one cell is a record write with its ETag.
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(1, 1, 1, 1).setValue('shipped'); true");
    b.wait_for("document.querySelector('#sheet-status')?.textContent.includes('Saved record O1')", "the edit saved");
    assert_eq!(raw_status(&dev, "O1"), "\"shipped\"");
    assert_eq!(order_field(&dev, "O1", "LINES"), r#"[{"ITEM":"a","LQTY":"1"},{"ITEM":"b","LQTY":"2"}]"#, "the group was not touched");
    // Text stays text: 007 is not 7.
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(1, 3, 1, 1).setValue('007'); true");
    until("007 stored for NOTE", || order_field(&dev, "O1", "NOTE") == "\"007\"");
    // The id and the repeats cannot be changed: the cell goes back, with the reason.
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(1, 0, 1, 1).setValue('X9'); true");
    b.wait_for("document.querySelector('#sheet-status .error')?.textContent.includes('id of a record')", "the id refused");
    b.wait_for("sheetDebug.readGrid()[0][0] === 'O1'", "the id put back");
    // Someone else changes the record first: the sheet shows both versions.
    patch_order(&dev, "O2", r#"{"STATUS":"theirs"}"#);
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(2, 1, 1, 1).setValue('mine'); true");
    b.wait_sel("#sheet-conflict-table");
    assert!(b.text("#sheet-conflict-table").contains("mine") && b.text("#sheet-conflict-table").contains("theirs"));
    assert_eq!(raw_status(&dev, "O2"), "\"theirs\"");
    b.click("#sheet-keep-theirs");
    // A paste across records: planned as a dry run first, run only on a yes.
    // Someone else changes O3 behind the loaded sheet: the paste over it must not overwrite that.
    patch_order(&dev, "O3", r#"{"STATUS":"theirs3"}"#);
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(1, 1, 3, 1).setValues([['bulk'], ['bulk'], ['other']]); true");
    b.wait_sel("#bulk-table");
    assert_eq!(b.count("#bulk-table tbody tr"), 2, "{}", b.text("#bulk-panel"));
    assert!(b.text("#bulk-total").contains("2 record(s)"), "{}", b.text("#bulk-total"));
    assert!(b.text("#bulk-skipped").contains("O3"), "the changed record is listed: {}", b.text("#bulk-panel"));
    assert_eq!(raw_status(&dev, "O3"), "\"theirs3\"", "nothing is written before the run");
    b.click("#bulk-run");
    b.wait_sel("#confirm-ok");
    assert_eq!(b.eval_str("document.activeElement.id"), "confirm-cancel", "Cancel is the default");
    // A bulk change is wide: the file's name must be typed before the button works.
    assert_eq!(b.eval_str("String(document.getElementById('confirm-ok').disabled)"), "true");
    b.eval("document.getElementById('confirm-ok').click(); true");
    assert_eq!(b.count("dialog[open]"), 1, "a disabled button does not run it");
    b.set("#confirm-typed", "orders");
    assert_eq!(b.eval_str("String(document.getElementById('confirm-ok').disabled)"), "true", "the name is typed exactly");
    b.set("#confirm-typed", "ORDERS");
    assert_eq!(b.eval_str("String(document.getElementById('confirm-ok').disabled)"), "false");
    assert_eq!(raw_status(&dev, "O1"), "\"shipped\"", "nothing is written before the confirmed run");
    b.click("#confirm-ok");
    b.wait_for("document.querySelector('#sheet-status')?.textContent.includes('Ran 1 plan')", "the bulk change ran as ONE plan, however many values were pasted");
    assert_eq!(b.eval_str("String(performance.getEntriesByType('resource').filter((e) => e.name.includes('/bulk/plan')).length)"), "1", "one plan request for the paste");
    assert_eq!((raw_status(&dev, "O1"), raw_status(&dev, "O3")), ("\"bulk\"".to_string(), "\"theirs3\"".to_string()), "the changed row kept the other person's value");
    assert_eq!(raw_status(&dev, "O2"), "\"bulk\"", "the other pasted row was written");
    // A planned change can be dropped: the old values come back and nothing is written.
    b.wait_for("sheetDebug.M.rows.length === 3 && sheetDebug.readGrid()[2][1] === 'theirs3'", "the reloaded sheet");
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(1, 1, 2, 1).setValues([['x1'], ['x2']]); true");
    b.wait_sel("#bulk-drop");
    b.click("#bulk-drop");
    b.wait_for("sheetDebug.readGrid()[0][1] === 'bulk' && !document.querySelector('#bulk-panel #bulk-table')", "dropped and restored");
    assert_eq!(raw_status(&dev, "O1"), "\"bulk\"");
    // The three views of multivalues.
    b.click("#view-exploded");
    b.wait_for("sheetDebug.M.view === 'exploded' && sheetDebug.M.rows.length === 6", "one row per line (2 + 2 + 2)");
    assert_eq!(b.eval_str("sheetDebug.M.cols.map(c => c.name).join()"), "ID,STATUS,QTY,NOTE,CUSTOMER,ITEM,LQTY,TAGS");
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(2, 1, 1, 1).setValue('forked'); true");
    b.wait_for("document.querySelector('#sheet-status .error')?.textContent.includes('repeat')", "a repeated cell is read only");
    b.eval("sheetDebug.api.univerAPI.getActiveWorkbook().getActiveSheet().getRange(2, 6, 1, 1).setValue('22'); true");
    until("a line edited", || order_field(&dev, "O1", "LINES") == r#"[{"ITEM":"a","LQTY":"1"},{"ITEM":"b","LQTY":"22"}]"#);
    b.click("#view-listed");
    b.wait_for("sheetDebug.M.view === 'listed' && sheetDebug.readGrid()[0].includes('a; b')", "lists in cells");
    b.click("#view-nested");
    b.wait_sel("#detail-table");
    b.eval("document.getElementById('detail-record').value = 'O1'; document.getElementById('detail-record').dispatchEvent(new Event('change')); true");
    b.wait_for("document.querySelectorAll('#detail-table tbody tr').length === 2", "the lines of O1 beneath");
    b.click("#detail-add");
    b.eval("(() => { const r = [...document.querySelectorAll('#detail-table tbody tr')].pop(); const i = r.querySelectorAll('input'); i[0].value = 'z'; i[0].dispatchEvent(new Event('input')); i[1].value = '9'; i[1].dispatchEvent(new Event('input')); return true; })()");
    b.click("#detail-save");
    b.wait_for("document.querySelector('#sheet-status')?.textContent.includes('Saved 3 line')", "the lines saved");
    assert_eq!(order_field(&dev, "O1", "LINES"), r#"[{"ITEM":"a","LQTY":"1"},{"ITEM":"b","LQTY":"22"},{"ITEM":"z","LQTY":"9"}]"#);
    assert_eq!(b.eval_str("sheetDebug.readGrid()[0][5]"), "3 lines");
    // The sheet's keys: Ctrl-Shift-P opens the finder, which lists the sheet's own actions.
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    b.set("#finder-q", "exploded");
    b.wait_for("document.querySelector('#finder .finder-list [data-action=\"view.exploded\"]')", "the sheet's action in the finder");
    b.press("Escape", "Escape", 27, "");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations after use");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn every_studio_page_fits_a_phone_in_light_and_dark_and_has_named_controls() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    test_hook(&mut b);
    b.navigate(&url);
    let checks = r#"(() => {
      const wide = document.documentElement.scrollWidth > window.innerWidth + 1;
      const unnamed = [...document.querySelectorAll('input, select, textarea')].filter(e => e.type !== 'hidden' && !(e.labels && e.labels.length) && !e.getAttribute('aria-label')).map(e => e.outerHTML.slice(0, 80));
      const unnamedBtn = [...document.querySelectorAll('button, a')].filter(e => !e.textContent.trim() && !e.getAttribute('aria-label')).length;
      const tiny = [...document.querySelectorAll('button, input, select, textarea, .button')].filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 30 && !e.classList.contains('small')).length;
      return JSON.stringify({wide, unnamed, unnamedBtn, tiny});
    })()"#;
    let check = |b: &mut Browser, what: &str, dark: bool| {
        b.call("Emulation.setEmulatedMedia", &format!("{{\"features\":[{{\"name\":\"prefers-color-scheme\",\"value\":\"{}\"}}]}}", if dark { "dark" } else { "light" }), true);
        let r = json::parse(&b.eval_str(checks)).unwrap();
        assert_eq!(r.boolean("wide"), Some(false), "{} scrolls sideways ({}): {}", what, if dark { "dark" } else { "light" }, r.to_text());
        assert_eq!(r.arr("unnamed").map(|a| a.len()), Some(0), "{} has controls without a label: {}", what, r.to_text());
        assert_eq!(r.num("unnamedBtn"), Some(0), "{} has a nameless button or link", what);
        assert_eq!(r.num("tiny"), Some(0), "{} has controls too small to touch: {}", what, r.to_text());
    };
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    for (hash, ready, what) in [
        ("#/apps", "#app-cards", "the apps home"),
        ("#/db/main/apps/sales", "#app-menu", "an app's menu"),
        ("#/db/main/apps/sales/f/orders", "#records-table", "a form's list"),
        ("#/db/main/apps/sales/f/orders/r/O1", "#save", "a form"),
        ("#/db/main/apps/sales/f/orders/new", "#record-id", "a new record's form"),
        ("#/db/main/apps/sales/q/bystatus", "#run-query", "a saved query"),
        ("#/db/main", ".report-link", "the files"),
        ("#/db/main/report/ORDERS", "#rb-run", "the report builder"),
    ] {
        b.goto(hash);
        b.wait_sel(ready);
        check(&mut b, what, false);
        check(&mut b, what, true);
    }
    // The report builder with conditions open, an answer showing, and the finder dialog open.
    b.goto("#/db/main/report/ORDERS");
    b.wait_sel("#add-condition");
    b.click("#add-sort");
    b.click("#rb-run");
    b.wait_sel("#rb-table");
    check(&mut b, "the report builder with an answer", false);
    b.click("#add-condition");
    check(&mut b, "the report builder with a condition", true);
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    check(&mut b, "the finder", true);
    b.press("Escape", "Escape", 27, "");
    // Light and dark really differ.
    b.call("Emulation.setEmulatedMedia", "{\"features\":[{\"name\":\"prefers-color-scheme\",\"value\":\"light\"}]}", true);
    let light = b.eval_str("getComputedStyle(document.body).backgroundColor");
    b.call("Emulation.setEmulatedMedia", "{\"features\":[{\"name\":\"prefers-color-scheme\",\"value\":\"dark\"}]}", true);
    let dark = b.eval_str("getComputedStyle(document.body).backgroundColor");
    assert_ne!(light, dark);
    // The sheet page too: no sideways scrolling of the page itself.
    b.call("Emulation.setEmulatedMedia", "{\"features\":[{\"name\":\"prefers-color-scheme\",\"value\":\"light\"}]}", true);
    b.navigate(&format!("{}console/sheet.html#/db/main/f/ORDERS", url));
    b.wait_for("window.sheetDebug && sheetDebug.M.rows.length === 3", "the sheet");
    for dark in [false, true] {
        b.call("Emulation.setEmulatedMedia", &format!("{{\"features\":[{{\"name\":\"prefers-color-scheme\",\"value\":\"{}\"}}]}}", if dark { "dark" } else { "light" }), true);
        assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false", "the sheet page scrolls sideways (dark: {})", dark);
    }
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

// ---- a form of controls and the Project page (W2a) -------------------------------------------------------

const CTL_FORM: &str = r#"{"webmv":1,"title":"Order","file":"ORDERS","allow":["read","create","update","delete"],
 "controls":[
  {"id":"main","kind":"section","label":"Order","controls":[
    {"id":"status","kind":"field","bind":{"field":"status"},"anchor":{"tablet":2,"desktop":2}},
    {"id":"qty","kind":"field","bind":{"field":"qty"},"anchor":{"tablet":2,"desktop":2}},
    {"id":"intro","kind":"text","label":"Fill in the order","anchor":{"phone":"hide"}}]},
  {"id":"tabs1","kind":"tabs","controls":[
    {"id":"t_lines","kind":"tab","label":"Lines","controls":[{"id":"lines","kind":"table","bind":{"group":"LINES"}}]},
    {"id":"t_more","kind":"tab","label":"More","controls":[{"id":"cols","kind":"columns","count":2,"controls":[
      {"id":"note","kind":"field","bind":{"field":"note"}},{"id":"tags","kind":"field","bind":{"field":"tags"}}]}]}]},
  {"id":"btn_save","kind":"button","action":"save"},
  {"id":"btn_next","kind":"button","action":"next","label":"Go on"}
 ]}"#;
const CTL_APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Orders","form":"orders"},{"label":"Order card","form":"ctl"},{"label":"By status","query":"bystatus"}]}"#;

/// The rectangle of the first element that matches, as "top,left-ish,width" (rounded), by a selector.
fn rect(b: &mut Browser, sel: &str) -> (i64, i64, i64) {
    let s = b.eval_str(&format!("(() => {{ const r = document.querySelector({}).getBoundingClientRect(); return [Math.round(r.top), Math.round(r.x), Math.round(r.width)].join(','); }})()", Json::Str(sel.into()).to_text()));
    let v: Vec<i64> = s.split(',').map(|x| x.parse().unwrap()).collect();
    (v[0], v[1], v[2])
}

#[test]
fn a_form_of_controls_follows_its_anchors_tabs_and_buttons_and_the_project_page_is_a_tree_the_keyboard_walks() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    // the project: the first deployment's files, a form of controls, and the app that lists it
    let files = [("forms/orders.form.json", ORDERS_FORM), ("forms/ctl.form.json", CTL_FORM), ("queries/bystatus.query.json", OPEN_QUERY), ("apps/sales.app.json", CTL_APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":1280,\"height\":900,\"deviceScaleFactor\":1,\"mobile\":false}", true);
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.eval(FORM_HELPERS);

    // ---- the form: DOM order is the list's order, the anchors place the controls at each width
    b.goto("#/db/main/apps/sales/f/ctl/r/O1");
    b.wait_sel("[data-control=main]");
    let order = b.eval_str("[...document.querySelectorAll('main [data-control]')].map((e) => e.dataset.control).join(' ')");
    assert_eq!(order, "main status qty intro tabs1 t_lines lines t_more cols note tags btn_save btn_next", "the page's order is the list's order");
    assert_eq!(b.eval_str("document.querySelector('[data-control=main] h2').textContent"), "Order");
    // desktop: status and qty each take two of the four columns, side by side
    let (s, q) = (rect(&mut b, "[data-control=status]"), rect(&mut b, "[data-control=qty]"));
    assert_eq!(s.0, q.0, "on a desktop status and qty share a row: {:?} {:?}", s, q);
    assert!(q.1 > s.1 && (s.2 - q.2).abs() <= 1 && s.2 > 250, "two halves of the row: {:?} {:?}", s, q);
    assert!(rect(&mut b, "[data-control=intro]").2 > s.2 + q.2 - 10, "the text keeps the full width");
    // the field still holds its value and the rules of the form still work through the same controls
    assert_eq!(b.eval_str("F.get('status')"), "open");
    // tabs: the first tab shows the group, the arrow keys move along the tab list, the other panel shows its columns
    assert_eq!(b.eval_str("[...document.querySelectorAll('[role=tab]')].map((x) => x.textContent + ':' + x.getAttribute('aria-selected')).join(' ')"), "Lines:true More:false");
    assert_eq!(b.eval_str("String(document.querySelector('[role=tabpanel][data-control=t_more]').hidden)"), "true");
    b.eval("document.querySelector('[role=tab][aria-selected=true]').focus(); true");
    b.press("ArrowRight", "ArrowRight", 39, "");
    assert_eq!(b.eval_str("[...document.querySelectorAll('[role=tab]')].map((x) => x.getAttribute('aria-selected')).join(' ')"), "false true");
    assert_eq!(b.eval_str("String(document.querySelector('[role=tabpanel][data-control=t_more]').hidden)"), "false");
    assert_eq!(b.eval_str("String(document.activeElement.getAttribute('role'))"), "tab", "the focus follows");
    let (n, t) = (rect(&mut b, "[data-control=note]"), rect(&mut b, "[data-control=tags]"));
    assert_eq!(n.0, t.0, "two columns, side by side: {:?} {:?}", n, t);
    b.press("ArrowLeft", "ArrowLeft", 37, "");
    assert_eq!(b.eval_str("String(document.querySelector('[role=tabpanel][data-control=t_lines]').hidden)"), "false");
    // a button saves: change the status through its field, press the form's own Save button
    b.eval("F.set('status', 'shipped')");
    b.click("[data-control=btn_save] button");
    saved(&mut b);
    assert_eq!(raw_status(&dev, "O1"), "\"shipped\"");
    // next: the form's own button goes to the record after this one
    b.click("[data-control=btn_next] button");
    b.wait_for("location.hash.endsWith('/f/ctl/r/O2')", "the next record");
    b.wait_for("document.querySelector('[data-control=status] input')?.value === 'open'", "the next record's status");
    // the phone: everything stacks, the text marked hide is gone, nothing scrolls sideways
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    let (s, q) = (rect(&mut b, "[data-control=status]"), rect(&mut b, "[data-control=qty]"));
    assert!(q.0 > s.0 && (s.2 - q.2).abs() <= 1 && s.2 > 250, "stacked at full width on a phone: {:?} {:?}", s, q);
    assert_eq!(b.eval_str("String(document.querySelector('[data-control=intro]').getClientRects().length)"), "0", "hidden on a phone");
    assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false");
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":1280,\"height\":900,\"deviceScaleFactor\":1,\"mobile\":false}", true);

    // ---- the Project page
    b.goto("#/db/main");
    b.wait_sel("#project-link");
    b.click("#project-link");
    b.wait_sel("#project-tree li[data-kind=forms]");
    for g in ["files", "forms", "reports", "queries", "dashboards", "programs", "apps", "jobs", "diagrams", "fragments"] {
        assert_eq!(b.count(&format!("#project-tree > li[data-kind={}]", g)), 1, "the group {}", g);
    }
    assert!(b.text("#project-tree").contains("Files") && b.text("#project-tree").contains("Forms"));
    // a click selects the file and opens it; the arrow keys go in to its fields
    b.click("li[data-kind=file][data-name=ORDERS] > .prj-row");
    b.wait_sel("li[data-kind=field][data-name=STATUS]");
    assert_eq!(b.count("li[data-kind=ref][data-name=CUSTOMER]"), 1);
    assert_eq!(b.eval_str("document.querySelector('li[data-kind=file][data-name=ORDERS]').getAttribute('aria-expanded')"), "true");
    assert_eq!(b.eval_str("document.activeElement.dataset.name"), "ORDERS", "the focus stays in the tree");
    b.press("ArrowDown", "ArrowDown", 40, "");
    assert_eq!(b.eval_str("document.querySelector('#project-tree [aria-selected=true]').dataset.name"), "STATUS");
    b.press("ArrowDown", "ArrowDown", 40, "");
    assert_eq!(b.eval_str("document.activeElement.dataset.name"), "QTY");
    b.press("ArrowUp", "ArrowUp", 38, "");
    assert_eq!(b.eval_str("document.activeElement.dataset.name"), "STATUS");
    // where is a field used: U on STATUS lists the forms that show it, each a link
    b.press("u", "KeyU", 85, "u");
    b.wait_sel("#project-used-list");
    let used = b.eval_str("[...document.querySelectorAll('#project-used-list li')].map((x) => x.dataset.kind + ':' + x.dataset.name).join(' ')");
    for want in ["form:orders", "form:ctl", "query:bystatus"] {
        assert!(used.contains(want), "{} is not in {}", want, used);
    }
    assert!(b.eval_str("document.querySelector('#project-used-list li[data-name=ctl] a').getAttribute('href')").ends_with("/apps/sales/f/ctl"));
    // Left goes up from a leaf, then closes the branch, which takes its fields away
    b.press("ArrowLeft", "ArrowLeft", 37, "");
    assert_eq!(b.eval_str("document.activeElement.dataset.name"), "ORDERS");
    b.press("ArrowLeft", "ArrowLeft", 37, "");
    assert_eq!(b.count("li[data-kind=field][data-name=STATUS]"), 0);
    // a form lists its controls, nested
    b.click("li[data-kind=form][data-name=ctl] > .prj-row");
    b.wait_sel("li[data-kind=control][data-name=tabs1]");
    assert_eq!(b.count("li[data-kind=control][data-name=t_lines]"), 0, "a closed branch shows none of its children");
    b.click("li[data-kind=control][data-name=tabs1] > .prj-row");
    b.wait_sel("li[data-kind=control][data-name=t_lines]");
    // Enter opens the editor of the file: its own page
    b.click("li[data-kind=file][data-name=CUSTOMERS] > .prj-row");
    b.wait_for("document.activeElement.dataset.name === 'CUSTOMERS'", "the customers row");
    b.press("Enter", "Enter", 13, "\r");
    b.wait_for("location.hash === '#/db/main/f/CUSTOMERS'", "the file's page");
    // a link may name a node: the page opens to it and selects it
    // (a form named this way opens in the designer since W2b - browser_designer holds that - so the node here is a query)
    b.goto("#/db/main/project?node=query/bystatus");
    b.wait_for("document.querySelector('#project-tree [aria-selected=true]')?.dataset.name === 'bystatus'", "the named node");
    assert!(b.text("#project-detail").contains("query bystatus"), "{}", b.text("#project-detail"));
    // the page fits a phone, and no page reported a script error or a CSP violation
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
    assert_eq!(b.eval_str("String(window.__csp.length)"), "0", "a content security policy violation: {}", b.eval_str("window.__csp.join(';')"));
}

// ---- the approvals page (E6b, agents design principle 4) ------------------------------------------------

/// The client's own name is whatever it says: here it holds markup, which must stay text.
const AGENT_META: &str = r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"tester <b>x</b>","version":"1.2"},"io.modelcontextprotocol/clientCapabilities":{}}"#;

/// One MCP tool call as the agent, answered with the tool's own JSON.
fn agent_tool(c: &Client, name: &str, args: &str) -> Json {
    let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":{},\"arguments\":{},\"_meta\":{}}}}}", esc(name), args, AGENT_META);
    let h = vec![("Accept", "application/json, text/event-stream"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", name)];
    let r = c.send("POST", "/mcp", &h, Some(&body));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let text = j.get("result").and_then(|x| x.arr("content")).and_then(|c| c.first()).and_then(|c| c.str("text")).unwrap_or_else(|| panic!("no result: {}", r.text())).to_string();
    json::parse(&text).unwrap_or(Json::Str(text))
}

/// The whole record ORDERS holds in `setup`, by field name, with a status and a quantity as the agent wants them.
fn order_fields(status: &str, qty: &str) -> String {
    format!(
        r#"{{"STATUS":{},"QTY":{},"NOTE":"n-1","CUSTOMER":"C1","LINES":[{{"ITEM":"a","LQTY":"1"}},{{"ITEM":"b","LQTY":"2"}}],"TAGS":["t1","t2"]}}"#,
        esc(status),
        esc(qty)
    )
}

fn agent_put(c: &Client, id: &str, status: &str, qty: &str) -> String {
    let j = agent_tool(c, "put_record", &format!(r#"{{"db":"main","file":"ORDERS","id":{},"fields":{}}}"#, esc(id), order_fields(status, qty)));
    assert_eq!(j.str("status"), Some("pending_approval"), "{}", j.to_text());
    j.str("approval_id").unwrap().to_string()
}

#[test]
fn an_agents_request_shows_up_live_on_the_approvals_page_and_is_approved_rejected_and_batched_there() {
    let Some((env, mut b, url, dev)) = setup() else { return };
    env.sys().set_ai("dev1", true, "test").unwrap();
    env.sys().set_ai_enabled("main", true, "test", "local").unwrap();
    let agent = env.token_client_scoped("dev1", "main", Level::Developer, &["create".to_string(), "update".to_string(), "delete".to_string()]);
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    // A developer has the link; nothing waits yet, so no count and no notice.
    assert_eq!(b.count("#nav-approvals"), 1);
    b.wait_for("document.getElementById('approvals-notice') && document.getElementById('approvals-notice').hidden === true", "the quiet notice");
    assert_eq!(b.count("#approvals-count"), 0);
    // The agent asks: the home page's notice and the top bar's count appear by themselves (the event stream).
    let first = agent_put(&agent, "O1", "agent-set", "5");
    b.wait_for("document.getElementById('approvals-notice').hidden === false && document.getElementById('approvals-count')?.textContent === '1'", "the notice and the count");
    assert!(b.text("#approvals-notice").contains("waiting for your approval"), "{}", b.text("#approvals-notice"));
    assert_eq!(raw_status(&dev, "O1"), "\"open\"", "asking changes nothing");
    b.click("#notice-link");
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 1", "the waiting approval");
    let card = b.text("#approvals-waiting .approval");
    assert!(card.contains("put_record") && card.contains("agent-set") && card.contains("O1"), "{}", card);
    // plain words for a person: the change reads STATUS: "open" -> "agent-set", with no stored arrays and no ETag; the technical detail is behind a toggle
    assert!(card.contains("STATUS: \"open\" -> \"agent-set\"") && !card.contains("[[") && !card.contains("ETag"), "{}", card);
    assert_eq!(b.count("#approvals-waiting .approval details.tech"), 1);
    assert!(b.eval_str("document.querySelector('#approvals-waiting .approval details.tech').open") == "false" && b.eval_str("document.querySelector('#approvals-waiting .approval details.tech').textContent").contains("PATCH /api/v1/dbs/main/files/ORDERS/records/O1"));
    assert!(b.eval_str("document.querySelector('#approvals-waiting .approval time').getAttribute('title')").ends_with('Z'), "the ISO time is in the tooltip");
    assert!(card.contains("(unverified)") && card.contains("tester <b>x</b>"), "the client's own words, as text: {}", card);
    assert!(has_time_left(&card), "the time left is shown: {}", card);
    assert_eq!(b.count("#approvals-waiting b, #approvals-waiting script, #approvals-waiting img"), 0, "no markup was made of what the agent said");
    assert_eq!(b.eval_str("document.querySelector('#approvals-waiting .approval').dataset.id"), first);
    // Cancel-first and the keyboard: the finder lists the page's own actions.
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    b.set("#finder-q", "approve");
    b.wait_for("document.querySelector('#finder .finder-list [data-action=\"approve.selected\"]')", "the page's action in the finder");
    b.press("Escape", "Escape", 27, "");
    // Approve it, here: an ordinary record write is decided with one click.
    b.click("#approvals-waiting .approval button.approve");
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 0", "the approval decided");
    until("the record changed by the approval", || raw_status(&dev, "O1") == "\"agent-set\"");
    // (the event stream may redraw the cards before the answer has been said: wait for the sentence)
    b.wait_for("document.getElementById('approvals-status').textContent.includes('approved and made')", "the sentence of the approval");
    b.wait_for("document.querySelectorAll('#approvals-history-table tr[data-state=\"done\"]').length === 1", "the history row");
    b.wait_for("!document.getElementById('approvals-count')", "the count is gone");
    let hist = b.text("#approvals-history-table");
    assert!(hist.contains("Done") && hist.contains("put_record") && hist.contains("dev1"), "{}", hist);
    assert!(hist.contains("Changed.") && !hist.contains("answered"), "what came of it is said in plain words: {}", hist);
    // A batch of two: both appear live, Alt+A ticks them, the button names the count, Cancel is the default.
    let (p2, p3) = (agent_put(&agent, "O2", "batch-two", "6"), agent_put(&agent, "O3", "batch-three", "7"));
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 2 && document.getElementById('approvals-count')?.textContent === '2'", "two waiting");
    assert_eq!(b.text("#approve-selected"), "Approve the selected");
    b.blur();
    b.press_mod("a", "KeyA", 65, 1);
    b.wait_for("document.getElementById('approve-selected').textContent === 'Approve 2 selected'", "the batch button names its count");
    assert_eq!(b.text("#reject-selected"), "Reject 2 selected");
    b.click("#approve-selected");
    b.wait_sel("#confirm-ok");
    assert_eq!(b.eval_str("document.activeElement.id"), "confirm-cancel", "Cancel is the default");
    let shown = b.text("#confirm");
    assert!(shown.contains("batch-two") && shown.contains("batch-three"), "each is still shown: {}", shown);
    b.click("#confirm-cancel");
    b.wait_for("!document.querySelector('dialog[open]') && !document.getElementById('confirm')", "the box closed and gone");
    assert_eq!((raw_status(&dev, "O2"), raw_status(&dev, "O3")), ("\"open\"".to_string(), "\"closed\"".to_string()), "Cancel approved nothing");
    b.click("#approve-selected");
    b.wait_sel("dialog[open] #confirm-ok");
    b.click("#confirm-ok");
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 0", "the batch decided");
    until("both records changed", || raw_status(&dev, "O2") == "\"batch-two\"" && raw_status(&dev, "O3") == "\"batch-three\"");
    // (the event stream may redraw the cards before the answer of the batch has been said: wait for the sentence)
    b.wait_for("document.getElementById('approvals-status').textContent.includes('2 of 2 approvals approved')", "the batch's sentence");
    for id in [&p2, &p3] {
        assert_eq!(agent_tool(&agent, "get_approval", &format!(r#"{{"id":"{}"}}"#, id)).str("state"), Some("done"));
    }
    // Reject: a delete is refused, here, and the record stays.
    let del = agent_tool(&agent, "delete_record", r#"{"db":"main","file":"ORDERS","id":"O1"}"#);
    assert_eq!(del.str("status"), Some("pending_approval"), "{}", del.to_text());
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 1", "the delete request");
    assert!(b.text("#approvals-waiting .approval").contains("delete_record"));
    b.click("#approvals-waiting .approval button.reject");
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 0", "the delete rejected");
    b.wait_for("document.querySelectorAll('#approvals-history-table tr[data-state=\"rejected\"]').length === 1", "the rejected row");
    assert_eq!(raw_status(&dev, "O1"), "\"agent-set\"", "a rejected delete leaves the record");
    assert_eq!(agent_tool(&agent, "get_approval", &format!(r#"{{"id":"{}"}}"#, del.str("approval_id").unwrap())).str("state"), Some("rejected"));
    // Phone width, light and dark, with one waiting: nothing scrolls sideways, every control is named and big enough.
    agent_put(&agent, "O2", "phone", "6");
    b.wait_for("document.querySelectorAll('#approvals-waiting .approval').length === 1", "one waiting again");
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    let checks = r#"(() => {
      const wide = document.documentElement.scrollWidth > window.innerWidth + 1;
      const unnamed = [...document.querySelectorAll('input, select, textarea')].filter(e => e.type !== 'hidden' && !(e.labels && e.labels.length) && !e.getAttribute('aria-label')).map(e => e.outerHTML.slice(0, 80));
      const unnamedBtn = [...document.querySelectorAll('button, a')].filter(e => !e.textContent.trim() && !e.getAttribute('aria-label')).length;
      const tiny = [...document.querySelectorAll('button, input, select, textarea, .button')].filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 30 && !e.classList.contains('small')).length;
      return JSON.stringify({wide, unnamed, unnamedBtn, tiny});
    })()"#;
    for dark in [false, true] {
        b.call("Emulation.setEmulatedMedia", &format!("{{\"features\":[{{\"name\":\"prefers-color-scheme\",\"value\":\"{}\"}}]}}", if dark { "dark" } else { "light" }), true);
        let r = json::parse(&b.eval_str(checks)).unwrap();
        assert_eq!(r.boolean("wide"), Some(false), "the approvals page scrolls sideways (dark: {}): {}", dark, r.to_text());
        assert_eq!(r.arr("unnamed").map(|a| a.len()), Some(0), "{}", r.to_text());
        assert_eq!((r.num("unnamedBtn"), r.num("tiny")), (Some(0), Some(0)), "{}", r.to_text());
    }
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

/// "N min N s left" or "N s left" is in the text.
fn has_time_left(text: &str) -> bool {
    text.split_whitespace().collect::<Vec<_>>().windows(2).any(|w| w[1] == "s" && w[0].chars().all(|c| c.is_ascii_digit()) && !w[0].is_empty())
}

// ---- the administration pages (E7c-1): people, my access, activity, system --------------------------------------------

/// Collects the content security policy violations of every page the browser opens (read as `window.__csp`).
fn csp_watch(b: &mut Browser) {
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("window.__csp = []; document.addEventListener('securitypolicyviolation', (e) => window.__csp.push(e.violatedDirective + ' ' + e.blockedURI), true);".into()).to_text()), true);
}

/// Signs in as someone who holds the admin role (password, then the authenticator's code).
fn sign_in_admin(b: &mut Browser, name: &str) {
    sign_in_ui(b, name, PW);
    b.wait_sel("#totp-code");
    b.set("#totp-code", &code_now(name));
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the admin signed in");
}

/// From the bar: admin password and the code, then the bar offers the way out.
fn enter_admin_mode(b: &mut Browser, name: &str) {
    b.click("#enter-admin");
    b.wait_sel("#elevate-form");
    b.set("#elevate-password", ADMIN_PW);
    b.set("#elevate-code", &code_now(name));
    b.click("#elevate-go");
    b.wait_sel("#leave-admin");
}

/// Opens a person's page and waits for THAT person's page (not the page that was there before it: its buttons would match too).
fn open_person(b: &mut Browser, name: &str) {
    b.goto(&format!("#/people/{}", name));
    b.wait_for(&format!("document.querySelector('main h1')?.textContent.startsWith('{}') && document.getElementById('person-facts') && document.getElementById('access-table')", name), "the person's page");
}

/// A confirmation box is open: its text, with Cancel the focused default.
fn confirm_box(b: &mut Browser) -> String {
    // an OPEN box: a closed one stays in the page until its `close` event removes it (DF-71)
    b.wait_sel("dialog[open] #confirm-ok");
    assert_eq!(b.eval_str("document.activeElement.id"), "confirm-cancel", "Cancel is the default");
    b.text("#confirm")
}

/// Cancels the open box and waits for it to go (out of the page, not only closed).
fn cancel_box(b: &mut Browser) {
    b.click("#confirm-cancel");
    b.wait_for("!document.querySelector('dialog[open]') && !document.getElementById('confirm')", "the box closed and gone");
}

/// Confirms the open box (typing `typed` first when it asks for a name) and waits for it to go.
fn confirm_ok(b: &mut Browser, typed: Option<&str>) {
    if let Some(t) = typed {
        assert!(b.eval_str("document.getElementById('confirm-ok').disabled") == "true", "the confirming button waits for the name");
        b.set("#confirm-typed", t);
    }
    b.click("#confirm-ok");
    b.wait_for("!document.querySelector('dialog[open]') && !document.getElementById('confirm')", "the box closed and gone");
}

const PHONE_CHECKS: &str = r#"(() => {
  const wide = document.documentElement.scrollWidth > window.innerWidth + 1;
  const unnamed = [...document.querySelectorAll('input, select, textarea')].filter(e => e.type !== 'hidden' && !(e.labels && e.labels.length) && !e.getAttribute('aria-label')).map(e => e.outerHTML.slice(0, 80));
  const unnamedBtn = [...document.querySelectorAll('button, a')].filter(e => !e.textContent.trim() && !e.getAttribute('aria-label')).length;
  const tiny = [...document.querySelectorAll('button, input, select, textarea, .button')].filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 30 && !e.classList.contains('small')).length;
  return JSON.stringify({wide, unnamed, unnamedBtn, tiny});
})()"#;

fn fits_phone(b: &mut Browser, what: &str) {
    for dark in [false, true] {
        b.call("Emulation.setEmulatedMedia", &format!("{{\"features\":[{{\"name\":\"prefers-color-scheme\",\"value\":\"{}\"}}]}}", if dark { "dark" } else { "light" }), true);
        let r = json::parse(&b.eval_str(PHONE_CHECKS)).unwrap();
        assert_eq!(r.boolean("wide"), Some(false), "{} scrolls sideways (dark: {}): {}", what, dark, r.to_text());
        assert_eq!(r.arr("unnamed").map(|a| a.len()), Some(0), "{} has controls without a label: {}", what, r.to_text());
        assert_eq!(r.num("unnamedBtn"), Some(0), "{} has a nameless button or link", what);
        assert_eq!(r.num("tiny"), Some(0), "{} has controls too small to touch: {}", what, r.to_text());
    }
}

#[test]
fn an_admin_gives_narrows_and_revokes_access_then_ends_a_session_frees_a_lock_reads_the_audit_and_checks_it() {
    let Some((env, mut b, url, dev)) = setup() else { return };
    // (the file PAT, with the encrypted field DX, is part of the world `setup` makes: a grant is narrowed on it and decrypts by it)
    // a record that changes (the audit will show before -> after), a lock someone holds, and a person signed in
    patch_order(&dev, "O1", r#"{"STATUS":"changed"}"#);
    assert_eq!(dev.post(&format!("{}/locks", DB), r#"{"file":"ORDERS","id":"O2","mode":"update"}"#).status, 201);
    let mut other = env.client();
    other.sign_in_fully("user1");
    // the viewer is in Tokyo: times show in their own zone, the ISO form in the tooltip
    b.call("Emulation.setTimezoneOverride", r#"{"timezoneId":"Asia/Tokyo"}"#, true);
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_admin(&mut b, "admin2");
    // out of admin mode the page says why and offers the way in (the elevation form), reading nothing
    b.goto("#/people");
    b.wait_sel("#admin-locked");
    assert!(b.text("main").contains("Administration works only in admin mode") && b.count("#elevate-form") == 1 && b.count("#people-table") == 0);
    assert_eq!(b.eval_str("[...document.querySelectorAll('#bar nav a.disabled')].map(a => a.textContent).join()"), "People,Roles,Activity,System");
    // in admin mode (from the form on the page itself) the people appear, with the elevation state shown
    b.set("#elevate-password", ADMIN_PW);
    b.set("#elevate-code", &code_now("admin2"));
    b.click("#elevate-go");
    b.wait_sel("#people-table");
    assert!(b.text("#elevation-note").contains("Admin mode is on"), "{}", b.text("#elevation-note"));
    assert_eq!(b.count("#bar nav a.disabled"), 0);
    let table = b.text("#people-table");
    assert!(["user1", "dev1", "admin1", "nobody"].iter().all(|n| table.contains(n)) && table.contains("developer in main"), "{}", table);
    // give nobody developer in main, narrow ORDERS to read, and let them read DX in clear: the box shows exactly what will be sent
    b.click("tr[data-user=nobody] a.person-link");
    b.wait_sel("#access-table");
    b.click("tr[data-db=main] [data-action=edit-access]");
    b.wait_sel("#grant-form");
    b.set("#grant-role-field", "developer");
    for r in ["create", "update", "delete", "run"] {
        b.click(&format!("input[data-file=\"ORDERS\"][data-right=\"{}\"]", r));
    }
    b.click("input[data-file=\"PAT\"][data-decrypt=\"DX\"]");
    b.click("#grant-review");
    let said = confirm_box(&mut b);
    assert!(said.contains("Give the access of nobody to main?") && said.contains("Give nobody the role developer in main") && said.contains("ORDERS: only read (not create, update, delete, run)") && said.contains("PAT: DX"), "{}", said);
    assert!(said.contains("PUT /api/v1/system/users/nobody/grants/main"), "the exact request is there: {}", said);
    cancel_box(&mut b);
    assert!(env.sys().user("nobody").unwrap().unwrap().grants.get("main").is_none(), "Cancel changed nothing");
    b.click("#grant-review");
    confirm_box(&mut b);
    // authz-b2: reading an encrypted field in clear is a wide give: the box asks for a fresh authenticator code, and waits for it
    assert!(b.eval_str("document.getElementById('confirm-ok').disabled") == "true", "the confirming button waits for the code");
    b.set("#confirm-stepup", &code_at("admin2", 1));
    confirm_ok(&mut b, None);
    until("the grant saved", || env.sys().user("nobody").unwrap().unwrap().grants.contains_key("main"));
    b.wait_for("document.querySelector('#person-status')?.textContent.includes('was saved')", "the page says so");
    let g = env.sys().user("nobody").unwrap().unwrap().grants["main"].clone();
    assert_eq!((g.own_level(), g.files.get("ORDERS").copied(), g.files.len()), (Level::Developer, Some(auth::Rights::of(&[auth::Right::Read])), 1));
    assert_eq!(g.decrypt.get("PAT"), Some(&vec![2u32]));
    // it is in words on the page, and revoking asks first
    b.wait_for("document.querySelector('tr[data-db=main]')?.textContent.includes('only read')", "the access in words");
    b.click("tr[data-db=main] [data-action=revoke-access]");
    let said = confirm_box(&mut b);
    assert!(said.contains("Take away the access of nobody to main?") && said.contains("DELETE /api/v1/system/users/nobody/grants/main"), "{}", said);
    confirm_ok(&mut b, None);
    until("the grant revoked", || env.sys().user("nobody").unwrap().unwrap().grants.get("main").is_none());
    // Activity: signed in now (end one), the locks (force a release), the audit of the system and of a record, the check of the chain
    b.goto("#/activity");
    b.wait_sel("#sessions-table");
    assert!(b.text("#sessions-table").contains("user1") && b.text("#sessions-table").contains("API token"), "{}", b.text("#sessions-table"));
    b.wait_for("document.querySelector('#locks-table tr[data-file=ORDERS]')", "the lock listed");
    assert!(b.text("#locks-table").contains("O2") && b.text("#locks-table").contains("dev1"), "{}", b.text("#locks-table"));
    b.click("#locks-table [data-action=release-lock]");
    let said = confirm_box(&mut b);
    assert!(said.contains("record O2 of ORDERS") && said.contains("DELETE /api/v1/dbs/main/locks/"), "{}", said);
    cancel_box(&mut b);
    assert_eq!(env.token_client("dev2", Level::Developer).post(&format!("{}/locks", DB), r#"{"file":"ORDERS","id":"O2","mode":"update"}"#).status, 423, "Cancel left the lock held");
    b.click("#locks-table [data-action=release-lock]");
    confirm_box(&mut b);
    confirm_ok(&mut b, None);
    b.wait_for("document.querySelector('#locks-box')?.textContent.includes('Nobody holds a lock')", "the lock released");
    assert_eq!(env.token_client("dev2", Level::Developer).post(&format!("{}/locks", DB), r#"{"file":"ORDERS","id":"O2","mode":"update"}"#).status, 201);
    b.click("#sessions-table tr[data-user=user1] [data-action=end-session]");
    let said = confirm_box(&mut b);
    assert!(said.contains("End the session of user1?"), "{}", said);
    confirm_ok(&mut b, None);
    until("user1's session ended", || other.get("/api/v1/dbs").status == 401);
    // the audit of the system by person: the grant changes, in words
    b.set("#audit-user", "admin2");
    b.click("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0", "audit rows");
    let audit = b.text("#audit-table");
    assert!(audit.contains("grant developer on main") && audit.contains("grant removed on main") && audit.contains("nobody"), "{}", audit);
    assert!(b.eval_str("(() => { const t = document.querySelector('#audit-table time'); const utc = new Date(t.getAttribute('title')); const hh = Number(t.textContent.slice(11, 13)); return (utc.getUTCHours() + 9) % 24 === hh && t.getAttribute('title').endsWith('Z') && /JST|GMT\\+9/.test(t.textContent); })()") == "true", "the time is the viewer's (Tokyo), the ISO form in the tooltip");
    // who saw or changed this record: before -> after, in plain words
    b.set("#audit-user", "");
    b.set("#audit-db", "main");
    b.wait_for("document.querySelector('#audit-file option[value=ORDERS]')", "the files of the database");
    b.set("#audit-file", "ORDERS");
    b.set("#audit-id", "O1");
    b.click("#audit-record");
    b.wait_for("document.querySelector('#audit-table')?.textContent.includes('\"changed\"')", "the change of O1");
    let audit = b.text("#audit-table");
    assert!(audit.contains("STATUS: \"open\" -> \"changed\"") && !audit.contains("[["), "{}", audit);
    assert_eq!(b.eval_str("[...document.querySelectorAll('#audit-table tbody tr')].every(r => r.children[4].textContent === 'ORDERS' && r.children[5].textContent === 'O1') ? 'yes' : 'no'"), "yes", "only that record");
    // the check of the chain, for the database and for the system: the head is shown
    b.click("#verify-db");
    b.wait_sel("#verify-head");
    assert_eq!(b.text("#verify-head").len(), 64);
    assert!(b.text("#verify-result").contains("The audit trail of main is intact"), "{}", b.text("#verify-result"));
    b.click("#verify-system");
    b.wait_for("document.querySelector('#verify-result')?.textContent.includes('of the system is intact')", "the system's chain checked");
    assert_eq!(b.text("#verify-head").len(), 64);
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn an_admin_locks_a_person_resets_their_authenticator_and_changes_a_setting_after_reading_what_it_means() {
    let Some((env, mut b, url, _dev)) = setup() else { return };
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_admin(&mut b, "admin2");
    enter_admin_mode(&mut b, "admin2");
    // lock user1: the plan first, Cancel changes nothing, then it locks and they cannot sign in; then unlock
    open_person(&mut b, "user1");
    b.click("#act-lock");
    let said = confirm_box(&mut b);
    assert!(said.contains("Lock user1?") && said.contains("PATCH /api/v1/system/users/user1"), "{}", said);
    cancel_box(&mut b);
    assert_eq!(env.sys().user("user1").unwrap().unwrap().state, auth::State::Active);
    b.click("#act-lock");
    confirm_box(&mut b);
    confirm_ok(&mut b, None);
    until("user1 locked", || env.sys().user("user1").unwrap().unwrap().state == auth::State::Locked);
    b.wait_for("document.querySelector('#act-lock')?.textContent === 'Unlock'", "the page says Unlock now");
    assert_ne!(env.client().sign_in("user1", PW).status, 200, "a locked person cannot sign in");
    b.click("#act-lock");
    confirm_box(&mut b);
    confirm_ok(&mut b, None);
    until("user1 unlocked", || env.sys().user("user1").unwrap().unwrap().state == auth::State::Active);
    // the ai flag
    b.wait_for("document.querySelector('#act-ai')?.textContent === 'Turn the ai flag on'", "the flag button");
    b.click("#act-ai");
    confirm_box(&mut b);
    confirm_ok(&mut b, None);
    until("the ai flag on", || env.sys().user("user1").unwrap().unwrap().ai);
    // reset admin1's authenticator: the name must be typed
    open_person(&mut b, "admin1");
    assert_eq!(b.count("#act-admin-password"), 1);
    b.click("#act-totp");
    let said = confirm_box(&mut b);
    assert!(said.contains("Reset the authenticator of admin1?") && said.contains("This cannot be undone") && said.contains("\"reset_totp\": true"), "{}", said);
    b.set("#confirm-typed", "admin");
    assert_eq!(b.eval_str("document.getElementById('confirm-ok').disabled"), "true", "a part of the name is not the name");
    cancel_box(&mut b);
    assert!(env.sys().user("admin1").unwrap().unwrap().totp.is_some());
    b.click("#act-totp");
    confirm_box(&mut b);
    confirm_ok(&mut b, Some("admin1"));
    until("admin1's authenticator reset", || env.sys().user("admin1").unwrap().unwrap().totp.is_none());
    b.wait_for("document.querySelector('#act-totp') === null", "the page no longer offers a reset");
    // a person is removed only with the name typed, and a removed person's page offers nothing
    open_person(&mut b, "nobody");
    b.click("#act-remove");
    confirm_box(&mut b);
    confirm_ok(&mut b, Some("nobody"));
    until("nobody removed", || env.sys().user("nobody").unwrap().unwrap().state == auth::State::Removed);
    b.wait_for("document.querySelector('#person-actions') === null && document.querySelector('main').textContent.includes('This person was removed')", "a removed person's page");
    // the system page: every setting has a [?]; the explanation is shown; a change is shown first and then made
    b.goto("#/system");
    b.wait_sel("#health-text");
    assert!(b.text("#health-text").contains("The server is up"), "{}", b.text("#health-text"));
    assert!(b.text("#version").len() >= 5, "the version is shown: {}", b.text("#version"));
    // the seven health settings of the Data model page, with their words; five say which way is tighter (a lower number), two have no tighter way
    for (key, label, lower) in [
        ("group_notice_rows", "Group rows that earn a notice", true),
        ("group_notice_bytes", "Group bytes that earn a notice", true),
        ("group_warning_rows", "Group rows that earn a warning", true),
        ("group_warning_bytes", "Group bytes that earn a warning", true),
        ("group_serious_share", "Share of the record limit that is serious (percent)", true),
        ("health_sample", "Records the data health reads of a file", false),
        ("health_window_days", "Days of the growth look", false),
        ("same_key_members", "Files one same-key set may join", true),
    ] {
        let row = format!(".setting[data-key={}]", key);
        assert_eq!(b.text(&format!("{} label", row)), label, "{}", key);
        b.click(&format!("{} .help-toggle", row));
        let help = b.text(&format!("{} .help", row));
        assert!(help.contains("As delivered"), "{}: {}", key, help);
        assert_eq!(help.contains("A lower number"), lower, "{}: the tighter direction in its words: {}", key, help);
    }
    // The page is made from the registry: every system setting of a number and every switch of a database is on it with its label
    // and its help (the words of the shipped catalog), and nothing else is.
    let en = json::parse(include_str!("../../console/i18n/en.json")).unwrap();
    let word = |key: String| -> String { en.get("messages").and_then(|m| m.str(&key)).unwrap_or_else(|| panic!("the catalog has no {}", key)).to_string() };
    let numeric: Vec<&settings::Def> = settings::defs(settings::Scope::System).filter(|d| matches!(d.ty, settings::Ty::Seconds { .. } | settings::Ty::Count { .. } | settings::Ty::Bytes { .. })).collect();
    let switches: Vec<&settings::Def> = settings::defs(settings::Scope::Database).filter(|d| matches!(d.ty, settings::Ty::Bool)).collect();
    assert!(!numeric.is_empty() && !switches.is_empty());
    for d in &numeric {
        let row = format!("#system-settings .setting[data-key={}]", d.name);
        assert_eq!(b.text(&format!("{} label", row)), word(format!("setting.{}.label", d.name)), "{}", d.name);
        let help = b.text(&format!("{} .help", row));
        assert!(help.contains(&word(format!("setting.{}.help", d.name))), "{}: {}", d.name, help);
    }
    for d in &switches {
        let row = format!("section[data-db=main] .setting[data-key={}]", d.name);
        assert_eq!(b.text(&format!("{} label", row)), word(format!("setting.{}.label", d.name)), "{}", d.name);
        let help = b.text(&format!("{} .help", row));
        assert!(help.contains(&word(format!("setting.{}.help", d.name))), "{}: {}", d.name, help);
    }
    let dbs = b.count("section.db-settings");
    assert!(dbs >= 1);
    assert_eq!(b.count("#system-settings .setting"), numeric.len(), "the numeric settings of the registry, and nothing else, are on the page");
    assert_eq!(b.count("section.db-settings .setting"), switches.len() * dbs, "the switches of the registry for each database, and nothing else");
    assert_eq!(b.count(".setting .help-toggle"), numeric.len() + switches.len() * dbs);
    let raw = "section[data-db=main] .setting[data-key=users_read_raw]";
    assert_eq!(b.eval_str(&format!("document.querySelector('{} .help').hidden", raw)), "true", "the help is closed until asked for");
    b.click(&format!("{} .help-toggle", raw));
    assert_eq!(b.eval_str(&format!("document.querySelector('{} .help-toggle').getAttribute('aria-expanded')", raw)), "true");
    let help = b.text(&format!("{} .help", raw));
    assert!(help.contains("Off as delivered") && help.contains("Every user of this database may read, directly and by query"), "{}", help);
    assert!(!env.sys().users_read_raw("main"));
    b.click("#db-main-users_read_raw");
    let said = confirm_box(&mut b);
    assert!(said.contains("Turn on \"Users may read raw records\" in main?") && said.contains("PATCH /api/v1/dbs/main/settings") && said.contains("\"users_read_raw\": true"), "{}", said);
    cancel_box(&mut b);
    b.wait_for("document.getElementById('db-main-users_read_raw').checked === false", "Cancel puts the switch back");
    assert!(!env.sys().users_read_raw("main"));
    b.click("#db-main-users_read_raw");
    confirm_box(&mut b);
    confirm_ok(&mut b, None);
    until("users_read_raw on", || env.sys().users_read_raw("main"));
    b.wait_for("document.querySelector('#system-status')?.textContent.includes('is now on')", "the page says so (its sentence must not land on the next message)");
    // a number: out of range is refused in words, in range is shown and made
    b.set("#setting-bulk_undo_days", "999");
    b.click(".setting[data-key=bulk_undo_days] button.save");
    b.wait_for("document.querySelector('#system-status')?.textContent.includes('is a whole number from 1 to 365')", "the refusal in words");
    assert_eq!(env.sys().bulk_undo_days(), 7);
    b.set("#setting-bulk_undo_days", "30");
    b.click(".setting[data-key=bulk_undo_days] button.save");
    let said = confirm_box(&mut b);
    assert!(said.contains("7 -> 30") && said.contains("PATCH /api/v1/system/settings"), "{}", said);
    confirm_ok(&mut b, None);
    until("bulk_undo_days 30", || env.sys().bulk_undo_days() == 30);
    // every change is audited under the admin's name in admin mode
    let audit = env.sys().journals().audit.entries(0, 5000).unwrap();
    assert!(audit.iter().any(|(_, e)| e.actor.contains("admin2") && e.actor.contains("elevated")), "the changes are audited as the elevated admin");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn a_person_who_is_no_admin_sees_the_admin_pages_greyed_with_the_reason_and_reads_their_own_access() {
    let Some((env, mut b, url, _dev)) = setup() else { return };
    // dev1 is a developer of main, narrowed on ORDERS to read, and may read nothing encrypted in clear
    let mut g = auth::Grant::new(Level::Developer);
    g.files.insert("ORDERS".into(), auth::Rights::of(&[auth::Right::Read]));
    env.sys().set_grant("dev1", "main", Some(g), "test").unwrap();
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#bar nav a.disabled')].map(a => a.textContent).join()"), "People,Roles,Activity,System", "shown, greyed, not hidden");
    assert!(b.eval_str("document.querySelector('#bar nav a.disabled').getAttribute('title')").contains("do not hold the admin role"));
    assert_eq!(b.eval_str("document.querySelector('#bar nav a.disabled').getAttribute('aria-disabled')"), "true");
    for hash in ["#/people", "#/people/user1", "#/activity", "#/system"] {
        b.goto(hash);
        b.wait_sel("#admin-locked");
        assert!(b.text("#admin-locked").contains("This page is for administrators. You do not hold the admin role."), "{}: {}", hash, b.text("main"));
        assert_eq!(b.count("main table, main #elevate-form"), 0, "{} reads and offers nothing", hash);
    }
    // my access: in words, read only
    b.click("#nav-access");
    b.wait_sel("[data-section=you]");
    b.wait_sel("[data-section=db-main]");
    let you = b.text("[data-section=you]");
    assert!(you.contains("You are signed in as dev1") && you.contains("do not hold the admin role") && you.contains("ai flag is off"), "{}", you);
    let main_db = b.text("[data-section=db-main]");
    assert!(main_db.contains("developer: designs and writes in the database") && main_db.contains("Narrowed: ORDERS: only read (not create, update, delete, run)") && main_db.contains("Every encrypted field stays masked as *** for this person") && main_db.contains("AI agents cannot work for you here: your ai flag is off"), "{}", main_db);
    // What the person may do is shown, never changed here; the one form is their own language and locale.
    assert_eq!(b.count("[data-section=you] button, [data-section=you] input, [data-section=you] select, [data-section^=db-] button, [data-section^=db-] input, [data-section^=db-] select, [data-section=tokens] button, [data-section=tokens] input, [data-section=tokens] select"), 0, "no control that could change a permission");
    assert_eq!(b.count("#language-form button, #language-form input, #language-form select"), 3, "the language and the locale, and one button");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn the_admin_pages_fit_a_phone_in_light_and_dark_and_the_keyboard_finds_their_actions() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_admin(&mut b, "admin2");
    b.goto("#/people");
    b.wait_sel("#elevate-form");
    fits_phone(&mut b, "the page that asks for admin mode");
    enter_admin_mode(&mut b, "admin2");
    b.goto("#/people");
    b.wait_sel("#people-table");
    fits_phone(&mut b, "people");
    open_person(&mut b, "admin1");
    fits_phone(&mut b, "a person");
    b.click("tr[data-db=main] [data-action=edit-access]");
    b.wait_sel("#grant-form");
    fits_phone(&mut b, "the access editor");
    b.click("#grant-review");
    confirm_box(&mut b);
    fits_phone(&mut b, "a confirmation box");
    cancel_box(&mut b);
    b.goto("#/access");
    b.wait_sel("[data-section=you]");
    fits_phone(&mut b, "my access");
    b.goto("#/activity");
    b.wait_sel("#sessions-table");
    b.click("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0", "audit rows");
    fits_phone(&mut b, "activity");
    b.goto("#/system");
    b.wait_sel("#health-text");
    b.click(".setting[data-key=ai_enabled] .help-toggle");
    fits_phone(&mut b, "system");
    // the keyboard: the finder lists the page's own actions, and help lists them with their keys
    b.goto("#/people");
    b.wait_sel("#people-table");
    b.blur();
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    b.set("#finder-q", "add a person");
    b.wait_for("document.querySelector('#finder .finder-list [data-action=\"add\"]')", "the page's action in the finder");
    b.press("Escape", "Escape", 27, "");
    b.wait_for("!document.querySelector('dialog[open]')", "the finder closed");
    open_person(&mut b, "admin1");
    b.blur();
    b.press("F1", "F1", 112, "");
    b.wait_sel("#help");
    assert!(b.text("#help").contains("Reset the authenticator") && b.text("#help").contains("Remove this person"), "{}", b.text("#help"));
    b.press("Escape", "Escape", 27, "");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

// ---- the interface in another language (E11a) ------------------------------------------------------------

/// The test language `xx`: every English message of the shipped catalog wrapped in [[ ]] (placeholders and
/// plural syntax untouched), as the catalog test does in memory.  An operator would drop such a file in the
/// `i18n_dir` directory; so does this test.
fn xx_catalog() -> String {
    let en = json::parse(include_str!("../../console/i18n/en.json")).unwrap();
    let Some(Json::Obj(messages)) = en.get("messages").cloned() else { panic!("the English catalog has no messages") };
    let Some(Json::Obj(mut meta)) = en.get("meta").cloned() else { panic!("the English catalog has no meta") };
    for (k, v) in meta.iter_mut() {
        if k == "lang" {
            *v = Json::Str("xx".into());
        }
        if k == "name" {
            *v = Json::Str("Test language".into());
        }
    }
    let wrapped: Vec<(String, Json)> = messages.into_iter().map(|(k, v)| (k, if let Json::Str(s) = v { Json::Str(format!("[[{}]]", s)) } else { v })).collect();
    Json::Obj(vec![("meta".into(), Json::Obj(meta)), ("messages".into(), Json::Obj(wrapped))]).to_text()
}

/// The words on the page that are not wrapped: every text node and every label, title or placeholder a person
/// reads, except what is not the studio's own - the vendored sheet library's screen, a key cap, the server's
/// query sentence, an ISO time in a tooltip.
const STRAY_TEXT: &str = r#"(() => {
  const out = [];
  // The studio's own parts of the page; the sheet library puts its menus and tooltips elsewhere in the body.
  const own = '#skip, #bar, #menubar, #main, dialog, .ctxmenu';
  const outside = (el) => el.closest('#univer, kbd, script, style, noscript, #rb-sentence, #live') !== null || el.closest(own) === null;
  const shown = (el) => el.getClientRects().length > 0 || el.closest('dialog[open]') !== null;
  const wrapped = (s) => s.includes('[[') || s.includes(']]');
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = w.nextNode(); n; n = w.nextNode()) {
    const el = n.parentElement;
    const s = n.textContent.trim();
    if (!el || !s || !/[A-Za-z]/.test(s) || outside(el) || !shown(el)) continue;
    if (!wrapped(s)) out.push(s);
  }
  for (const el of document.querySelectorAll('[aria-label], [title], [placeholder]')) {
    if (outside(el) || el.tagName === 'TIME') continue;
    for (const a of ['aria-label', 'title', 'placeholder']) {
      const s = (el.getAttribute(a) || '').trim();
      if (s && /[A-Za-z]/.test(s) && !wrapped(s)) out.push(a + ': ' + s);
    }
  }
  return JSON.stringify(out);
})()"#;

/// What the test world puts on a page as data (a name, a file, an id, a field, a title a developer wrote), which no
/// catalog words.
fn is_data(s: &str) -> bool {
    const DATA: &[&str] = &[
        "admin1", "admin2", "dev1", "dev2", "user1", "nobody", "main", "other", "ORDERS", "CUSTOMERS", "PAT", "O1", "O2", "O3", "C1", "Acme", "open", "closed", "n-1", "t1", "t2", "a", "b", "Sales", "Orders", "By status", "Status", "STATUS", "QTY",
        "NOTE", "CUSTOMER", "ITEM", "LQTY", "TAGS", "LINES", "NAME", "ID", "DX", "WebMV",
        // names a developer wrote: the dashboard's menu label, its file name and the app's name
        "Board", "board", "sales",
        // a language is named in itself (the catalog's own meta.name)
        "English", "Test language",
    ];
    let t = s.trim();
    let bare = t.trim_start_matches("aria-label: ").trim_start_matches("title: ").trim_start_matches("placeholder: ").trim_start_matches("/ ");
    let digit_start = |x: &str| x.chars().take(4).all(|c| c.is_ascii_digit()) && x.len() >= 10;
    DATA.contains(&t)
        || DATA.contains(&bare)
        // a time (the viewer's zone, or ISO), a digest or an id: no words
        || digit_start(bare)
        || (bare.len() >= 12 && bare.chars().all(|c| c.is_ascii_hexdigit() || c == '"'))
        // what the server's audit trail and an expert's request carry: the actor, the route, the records as stored
        || bare.ends_with(" (elevated)") || bare.starts_with("setting.") || bare.starts_with("{\"") || bare.starts_with("GET ") || bare.starts_with("PUT ") || bare.starts_with("PATCH ") || bare.starts_with("DELETE ") || bare.starts_with("POST ")
        // a right's name as the grant's examples spell it, and the examples the form shows in an empty box
        || ["invoices: read", "patients: 3, 4", "fr-CA", "2026-11-2"].iter().any(|e| bare.starts_with(e))
        // names a developer wrote (a form's title and section) or the library of the record, and a format name
        || bare.starts_with("Orders: ") || bare.starts_with("Order") && bare.len() <= 6 || bare == "JSON" || bare.starts_with("TAGS ") || bare.starts_with("ITEM ") || bare.starts_with("LQTY ")
        // the audit trail's own subjects, routes and clients
        || ["basic", "test", "unix", "system", "putAudience", "patchDbSettings", "key event", "database created", "read, write"].contains(&bare)
        || !t.chars().any(|c| c.is_alphabetic())
}

fn stray(b: &mut Browser) -> Vec<String> {
    let found = json::parse(&b.eval_str(STRAY_TEXT)).unwrap();
    let all: Vec<String> = match found {
        Json::Arr(v) => v.into_iter().filter_map(|j| if let Json::Str(s) = j { Some(s) } else { None }).collect(),
        _ => Vec::new(),
    };
    all.into_iter().filter(|s| !is_data(s)).collect()
}

#[test]
fn a_person_chooses_a_language_and_a_locale_on_my_access_and_the_studio_follows_everywhere() {
    let dir = std::env::temp_dir().join(format!("wmv-xp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("xx.json"), xx_catalog()).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| chooses_a_language(&dir)));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// Presses "save language and formats" and waits until the page has been drawn again (the old form is gone).
fn save_language(b: &mut Browser) {
    b.eval("window.__old = document.getElementById('language-form'); true");
    b.click("#language-save");
    b.wait_for("document.getElementById('language-form') && document.getElementById('language-form') !== window.__old", "the page drawn again");
}

fn chooses_a_language(dir: &PathBuf) {
    let Some((env, mut b, url, _dev)) = setup_in(Some(dir.clone())) else { return };
    csp_watch(&mut b);
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the databases, in English");
    assert_eq!(b.eval_str("document.documentElement.lang"), "en");
    b.goto("#/access");
    b.wait_sel("#language-form");
    // the languages on offer: English and the one the operator added
    assert_eq!(b.eval_str("[...document.querySelectorAll('#language-pick option')].map((o) => o.value + ':' + o.textContent).join('|')"), ":Follow my browser|en:English|xx:Test language");
    b.set("#language-pick", "xx");
    b.click("#language-save");
    b.wait_for("document.querySelector('main h1')?.textContent === '[[My access]]'", "the page in the chosen language");
    assert_eq!(b.eval_str("document.documentElement.lang"), "xx");
    assert_eq!(b.text("#nav-access"), "[[My access]]", "the bar follows at once");
    assert_eq!(env.sys().user("dev1").unwrap().unwrap().language.as_deref(), Some("xx"), "kept with the account");
    // it is the account's: a reload (the browser says English) still shows the chosen language
    b.navigate(&url);
    b.wait_for("document.querySelector('main h1')?.textContent === '[[Databases]]'", "the chosen language after a reload");
    // the locale: dates in that locale's own form (Intl), numbers too
    b.goto("#/access");
    b.wait_sel("#language-form");
    b.set("#locale-pick", "de-DE");
    save_language(&mut b);
    let time = b.eval_str("import('/console/timelib.js').then((m) => m.localTime(Date.UTC(2026, 10, 23, 10, 15, 30), 'UTC'))");
    assert!(time.contains("23.11.2026") && time.ends_with("UTC"), "a German date: {}", time);
    // back to following the browser, in the unambiguous form
    b.set("#language-pick", "");
    b.set("#locale-pick", "");
    save_language(&mut b);
    b.wait_for("document.querySelector('main h1')?.textContent === 'My access'", "English again");
    assert_eq!(b.eval_str("import('/console/timelib.js').then((m) => m.localTime(Date.UTC(2026, 10, 23, 10, 15, 30), 'UTC'))"), "2026-11-23 10:15:30 UTC");
    assert_eq!(env.sys().user("dev1").unwrap().unwrap().language, None);
    // a language tag that is none is refused in words, and nothing changes
    b.set("#locale-pick", "not a tag");
    b.click("#language-save");
    b.wait_for("document.querySelector('#language-status [role=alert], #language-status .error')", "the refusal");
    assert_eq!(env.sys().user("dev1").unwrap().unwrap().locale, None);
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn every_page_of_the_studio_shows_only_catalog_words_proved_with_a_test_language() {
    let dir = std::env::temp_dir().join(format!("wmv-xx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("xx.json"), xx_catalog()).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| every_page_in_xx(&dir)));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

fn every_page_in_xx(dir: &PathBuf) {
    let Some((_env, mut b, url, dev)) = setup_in(Some(dir.clone())) else { return };
    deploy_board(&dev, SMALL_BOARD);
    // The browser asks for the test language, as a person's browser asks for theirs.
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("Object.defineProperty(Navigator.prototype, 'languages', { get: () => ['xx'] }); Object.defineProperty(Navigator.prototype, 'language', { get: () => 'xx' });".into()).to_text()), true);
    csp_watch(&mut b);
    let mut strays: Vec<String> = Vec::new();
    macro_rules! see {
        ($what:expr) => {
            for s in stray(&mut b) {
                strays.push(format!("{}: {}", $what, s));
            }
        };
    }
    macro_rules! page {
        ($hash:expr, $ready:expr, $what:expr) => {
            b.goto($hash);
            b.wait_sel($ready);
            see!($what);
        };
    }
    b.navigate(&url);
    b.wait_sel("#signin-name");
    assert_eq!(b.eval_str("document.documentElement.lang"), "xx", "lang comes from the catalog");
    assert_eq!(b.eval_str("document.documentElement.dir"), "ltr", "dir comes from the catalog");
    see!("the sign-in page");
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === '[[Databases]]'", "the databases, in the test language");
    see!("the databases");
    for (hash, ready, what) in [
        ("#/apps", "#app-cards", "the apps home"),
        ("#/tokens", "#token-form", "the tokens"),
        ("#/access", "#language-form", "my access"),
        ("#/db/main", ".report-link", "the files"),
        ("#/db/main/f/ORDERS", "#new-record", "the records"),
        ("#/db/main/f/ORDERS/r/O1", "#save", "the record editor"),
        ("#/db/main/f/ORDERS/new", "#save", "a new record"),
        ("#/db/main/apps/sales", "#app-menu", "an app's menu"),
        ("#/db/main/apps/sales/f/orders", "#records-table", "a form's list"),
        ("#/db/main/apps/sales/f/orders/r/O1", "#save", "a form"),
        ("#/db/main/apps/sales/f/orders/new", "#record-id", "a new record's form"),
        ("#/db/main/apps/sales/q/bystatus", "#run-query", "a saved query"),
        ("#/db/main/report/ORDERS", "#rb-run", "the report builder"),
        ("#/approvals", "#approvals-history", "the approvals"),
        ("#/db/main/dashboards", "#dashboard-list", "the dashboards"),
        ("#/db/main/dashboards/board", "#dash-done", "a dashboard"),
        ("#/db/main/apps/sales/d/board", "#dash-done", "a dashboard through an app"),
    ] {
        page!(hash, ready, what);
    }
    // the report with a condition, a sort and an answer; the keyboard's help and finder
    b.goto("#/db/main/report/ORDERS");
    b.wait_sel("#add-condition");
    b.click("#add-sort");
    b.click("#rb-run");
    b.wait_sel("#rb-table");
    see!("the report with an answer");
    b.click("#rb-chart-open");
    b.wait_sel("#rb-chart .chart-box svg");
    b.eval("document.querySelector('#rb-chart .chart-data-toggle').click(); true");
    see!("the chart panel");
    b.click("#add-condition");
    see!("the report with a condition");
    b.blur();
    b.press("F1", "F1", 112, "");
    b.wait_sel("#help");
    see!("the help box");
    b.press("Escape", "Escape", 27, "");
    b.wait_for("!document.querySelector('dialog[open]')", "the help closed");
    b.press_mod("P", "KeyP", 80, 10);
    b.wait_sel("#finder-q");
    see!("the finder");
    b.press("Escape", "Escape", 27, "");
    b.wait_for("!document.querySelector('dialog[open]')", "the finder closed");
    // a form's conflict is shown by the page; the record's own delete box
    b.goto("#/db/main/apps/sales/f/orders/r/O1");
    b.wait_sel("#delete");
    b.click("#delete");
    b.wait_sel("#confirm-ok");
    see!("the delete box");
    cancel_box(&mut b);
    // the sheet, a page of its own
    b.navigate(&format!("{}console/sheet.html#/db/main/f/ORDERS", url));
    b.wait_sel("#view-nested");
    see!("the sheet");
    // an admin: the pages that ask for admin mode, then the pages themselves
    b.navigate(&url);
    b.wait_sel("#signout");
    b.click("#signout");
    b.wait_sel("#signin-name");
    sign_in_ui(&mut b, "admin2", PW);
    b.wait_sel("#totp-code");
    b.set("#totp-code", &code_now("admin2"));
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === '[[Databases]]'", "the admin signed in");
    b.goto("#/people");
    b.wait_sel("#elevate-form");
    see!("the page that asks for admin mode");
    enter_admin_mode(&mut b, "admin2");
    for (hash, ready, what) in [
        ("#/people", "#people-table", "people"),
        ("#/activity", "#sessions-table", "activity"),
        ("#/system", "#health-text", "the system"),
        ("#/users", "#users-table", "the users page"),
        ("#/settings", "#window-form", "the settings page"),
        ("#/audit", "#audit-table", "the audit page"),
        ("#/tokens?all=true", "#tokens-table", "all tokens"),
    ] {
        page!(hash, ready, what);
    }
    b.goto("#/activity");
    b.wait_sel("#sessions-table");
    b.click("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0", "audit rows");
    see!("activity with the audit");
    b.click("#verify-system");
    b.wait_sel("#verify-head");
    see!("the audit check");
    b.goto("#/system");
    b.wait_sel("#health-text");
    b.click(".setting[data-key=ai_enabled] .help-toggle");
    see!("a setting's help");
    open_person(&mut b, "admin1");
    see!("a person");
    b.click("tr[data-db=main] [data-action=edit-access]");
    b.wait_sel("#grant-form");
    see!("the access editor");
    b.click("#grant-review");
    confirm_box(&mut b);
    see!("a grant's confirmation box");
    cancel_box(&mut b);
    b.click("#act-lock");
    confirm_box(&mut b);
    see!("the lock confirmation box");
    cancel_box(&mut b);
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
    assert!(strays.is_empty(), "text that is not a catalog message, shown in the test language:\n{}", strays.join("\n"));
}

// ---- the table control's budgets (table design 8), measured in the browser -------------------------------------------

/// A list of 3,000 records of 30 columns, one app, and the browser.
fn big_list_world(count_cap: Option<u64>) -> Option<(Env, Browser, String)> {
    let Some(chrome) = chrome_path() else {
        eprintln!("SKIPPED: no Chrome or Chromium is installed, so the table's budgets were not measured");
        return None;
    };
    let env = Env::with(Opts { cfg: Box::new(move |c| { c.port = Some(0); }), ..Opts::default() });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(make_file(&dev, "BIG", "").status, 201);
    for i in 1..=30 {
        change(&dev, &format!(r#"{{"op":"define_field","file":"BIG","name":"COL{:02}","pos":{},"type":"text"}}"#, i, i));
    }
    for r in 0..3000 {
        let cells: Vec<(String, String)> = (1..=30).map(|c| (format!("COL{:02}", c), format!("v{}-{}", r, c))).collect();
        let refs: Vec<(&str, &str)> = cells.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = dev.put(&format!("{}/files/BIG/records/B{:05}", DB, r), &[("If-None-Match", "*")], &recn(&refs));
        assert_eq!(res.status, 201, "{}", res.text());
    }
    let names: Vec<String> = (1..=30).map(|i| format!("\"col{:02}\"", i)).collect();
    let form = format!(r#"{{"webmv":1,"title":"Big","file":"BIG","list":{{"columns":[{}]}}}}"#, names.join(","));
    let app = r#"{"webmv":1,"title":"Shop","menu":[{"label":"Big","form":"big"}]}"#;
    let files = [("forms/big.form.json", form.as_str()), ("apps/shop.app.json", app)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    assert_eq!(admin.send("PATCH", &format!("{}/settings", DB), &[], Some(r#"{"apps_enabled":true}"#)).status, 200);
    let r = admin.send("PUT", &format!("{}/apps/shop/audience", DB), &[], Some(r#"{"roles":["user"],"people":["dev1"]}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    if let Some(cap) = count_cap {
        // a cap below the count: the list is above it, so keyset mode
        assert_eq!(admin.send("PATCH", "/api/v1/system/settings", &[], Some(&format!("{{\"table_count_cap\":{}}}", cap))).status, 200);
    }
    let url = format!("http://localhost:{}/", env.server.as_ref().unwrap().tcp_addr().unwrap().port());
    let b = Browser::launch(chrome);
    Some((env, b, url))
}

/// Counts requests in flight and times them, and times the work of every animation frame (the page's own
/// frame callbacks, with a forced layout after each) - what a scroll costs on the main thread.
const INSTRUMENT: &str = r#"(() => {
  window.__net = { out: 0, max: 0, n: 0, ms: [], frames: [] };
  const f = window.fetch.bind(window);
  window.fetch = (u, o) => {
    const t0 = performance.now(); __net.out += 1; __net.n += 1; __net.max = Math.max(__net.max, __net.out);
    const done = () => { __net.out -= 1; __net.ms.push(performance.now() - t0); };
    return f(u, o).then((r) => { done(); return r; }, (e) => { done(); throw e; });
  };
  const raf = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (cb) => raf((ts) => { const t0 = performance.now(); cb(ts); void document.body.offsetHeight; __net.frames.push(performance.now() - t0); });
  return true;
})()"#;

#[test]
fn the_table_holds_its_budgets_on_a_long_list_of_thirty_columns() {
    let Some((_env, mut b, url)) = big_list_world(None) else { return };
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.goto("#/db/main/apps/shop/f/big");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length > 5", "the first rows");
    // snapshot mode: the exact count, a scroll bar for all 3,000 rows, 30 columns
    assert_eq!(b.eval_str("document.querySelector('#tbl-count').textContent"), "3,000 records");
    assert_eq!(b.eval_str("document.querySelector('.tbl-grid').getAttribute('aria-rowcount') + ' ' + document.querySelector('.tbl-grid').getAttribute('aria-colcount')"), "3001 31");
    b.eval(INSTRUMENT);
    // a fling: 240 scroll steps, a frame apart, from the top to the bottom and back
    let fling = r#"(async () => {
      const s = document.querySelector('.tbl-scroll');
      const max = s.scrollHeight - s.clientHeight;
      let worst = 0;
      const rowsIn = () => document.querySelectorAll('#records-table tbody tr').length;
      for (let k = 0; k <= 240; k += 1) {
        s.scrollTop = k <= 120 ? (max * k) / 120 : (max * (240 - k)) / 120;
        await new Promise((r) => requestAnimationFrame(() => r()));
        worst = Math.max(worst, rowsIn());
      }
      const viewRows = Math.ceil(s.clientHeight / 36);
      return JSON.stringify({ worst, viewRows, max, height: s.scrollHeight });
    })()"#;
    let r = json::parse(&b.eval_str(fling)).unwrap();
    let (worst, view) = (r.num("worst").unwrap(), r.num("viewRows").unwrap());
    eprintln!("table budget: {} rows in the page at most, a viewport is {} rows, scroll height {}px", worst, view, r.num("height").unwrap());
    assert!(worst <= 3 * view, "{} rows rendered for a viewport of {}", worst, view);
    // let the last window settle, then read the numbers
    b.wait_for("window.__net.out === 0", "the requests to settle");
    std::thread::sleep(Duration::from_millis(300));
    let n = json::parse(&b.eval_str("JSON.stringify({ max: __net.max, n: __net.n, ms: __net.ms, frames: __net.frames })")).unwrap();
    let nums = |k: &str| -> Vec<f64> { n.arr(k).unwrap().iter().map(|x| if let Json::Num(s) = x { s.parse().unwrap_or(0.0) } else { 0.0 }).collect() };
    let p95 = |mut v: Vec<f64>| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[(((v.len() as f64) * 0.95) as usize).min(v.len() - 1)]
    };
    let (frames, ms) = (nums("frames"), nums("ms"));
    eprintln!(
        "table budget: {} requests in flight at most, {} requests for the fling; page fetch p95 {:.1} ms; {} frames, p95 {:.2} ms, worst {:.2} ms (30 columns)",
        n.num("max").unwrap(),
        n.num("n").unwrap(),
        p95(ms.clone()),
        frames.len(),
        p95(frames.clone()),
        frames.iter().cloned().fold(0.0, f64::max)
    );
    assert!(n.num("max").unwrap() <= 2, "{} requests in flight at once", n.num("max").unwrap());
    assert!(n.num("n").unwrap() <= 40, "{} requests for one fling", n.num("n").unwrap());
    assert!(p95(ms) < 150.0, "page fetch p95 over the budget");
    assert!(frames.len() >= 100, "the frames were measured ({})", frames.len());
    assert!(p95(frames) < 16.0, "a scroll frame over the budget at 30 columns");
    // the keyboard: one tab stop; arrows move the active cell; End and Ctrl-End reach the last row
    b.eval("document.querySelector('.tbl-scroll').scrollTop = 0; document.querySelector('.tbl-grid').focus(); true");
    b.press("ArrowDown", "ArrowDown", 40, "");
    b.press("ArrowDown", "ArrowDown", 40, "");
    b.wait_for("document.querySelector('.tbl-grid').getAttribute('aria-activedescendant').endsWith('r4c0')", "the active cell moved two rows down");
    b.press_mod("End", "End", 35, 2);
    b.wait_for("document.querySelector('.tbl-grid').getAttribute('aria-activedescendant').endsWith('r3001c30')", "the last cell of the last row");
    b.wait_for("document.querySelector('#records-table tr[aria-rowindex=\"3001\"][data-id]')", "the last row is in the page, loaded");
    // the whole page: no script error, no CSP violation, a fling is no memory leak the page can see
    assert_eq!(b.eval_str("JSON.stringify(window.__csp ?? [])"), "[]", "CSP violations");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn the_table_shows_paged_cards_on_a_phone_and_a_keyset_list_a_page_at_a_time() {
    let Some((_env, mut b, url)) = big_list_world(Some(1000)) else { return };
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.goto("#/db/main/apps/shop/f/big");
    b.wait_for("document.querySelectorAll('#records-table tbody tr[data-id]').length === 50", "the first page");
    assert_eq!(b.eval_str("document.querySelector('.tbl-grid').getAttribute('aria-rowcount')"), "-1", "no proportional bar above the cap");
    assert_eq!(b.eval_str("document.querySelector('.tbl-capped').textContent"), "More than 1,000 records - filter to narrow");
    assert_eq!(b.eval_str("document.querySelector('#tbl-count').textContent"), "More than 1,000 records - filter to narrow");
    b.click("#next-page");
    b.wait_for("document.querySelector('#records-table tbody tr[data-id]')?.getAttribute('data-id') === 'B00050'", "the next page by cursor");
    b.click("#prev-page");
    b.wait_for("document.querySelector('#records-table tbody tr[data-id]')?.getAttribute('data-id') === 'B00000'", "back");
    // a phone: cards, not a grid
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    b.goto("#/db/main/apps/shop");
    b.goto("#/db/main/apps/shop/f/big");
    b.wait_for("document.querySelectorAll('.tbl-cards li').length === 50", "paged cards");
    assert_eq!(b.eval_str("String(document.querySelector('.tbl-grid').hidden)"), "true");
    assert_eq!(b.eval_str("document.querySelector('.tbl-cards').getAttribute('role')"), "list");
    assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false", "no sideways scrolling on a phone");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

// ---- charts and dashboards (W1a) ----------------------------------------------------------------------------

const DASH_QUERY: &str = r#"{"webmv":1,"title":"All orders","sentence":"LIST ORDERS STATUS QTY"}"#;
const DASH_BOARD: &str = r#"{"webmv":1,"title":"Board","params":[{"name":"status","type":"text","default":"open","label":"Status"}],"tiles":[
 {"title":"Quantity","query":"allorders","figure":{"column":"QTY","aggregate":"sum"},"width":1},
 {"title":"Bars","query":"allorders","chart":{"chart":"bar","x":"STATUS","y":["QTY"],"title":"Quantity by status","x_label":"Status","y_label":"Quantity"},"width":3},
 {"title":"Lines","query":"allorders","chart":{"chart":"line","x":"STATUS","y":["QTY"]}},
 {"title":"Areas","query":"allorders","chart":{"chart":"area","x":"STATUS","y":["QTY"]}},
 {"title":"Pie","query":"allorders","chart":{"chart":"pie","x":"STATUS","y":["QTY"]}},
 {"title":"Scatter","query":"allorders","chart":{"chart":"scatter","x":"QTY","y":["QTY"]}},
 {"title":"Heat","query":"allorders","chart":{"chart":"heatmap","x":"STATUS","y":["QTY"],"series_by":"STATUS"}},
 {"title":"Gauge","query":"allorders","chart":{"chart":"gauge","x":"STATUS","y":["QTY"]}},
 {"title":"Funnel","query":"allorders","chart":{"chart":"funnel","x":"STATUS","y":["QTY"]}},
 {"title":"Tree","query":"allorders","chart":{"chart":"treemap","x":"STATUS","y":["QTY"]}},
 {"title":"Rows","query":"allorders","table":{"columns":["STATUS","QTY"],"rows":5},"width":4},
 {"title":"Chosen","query":"bystatus","params":{"status":":status"},"table":{},"width":4}]}"#;
const DASH_APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Orders","form":"orders"},{"label":"By status","query":"bystatus"},{"label":"Board","dashboard":"board"}]}"#;

/// The project of `setup` with the dashboard files added (and the app that lists the board), made live.
fn deploy_board(dev: &Client, board: &str) {
    let files = [("forms/orders.form.json", ORDERS_FORM), ("queries/bystatus.query.json", OPEN_QUERY), ("queries/allorders.query.json", DASH_QUERY), ("dashboards/board.dashboard.json", board), ("apps/sales.app.json", DASH_APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
}

/// A small board whose titles are names the studio's test language leaves as data.
const SMALL_BOARD: &str = r#"{"webmv":1,"title":"Orders","tiles":[
 {"title":"Orders","query":"allorders","chart":{"chart":"bar","x":"STATUS","y":["QTY"]}},
 {"title":"Status","query":"allorders","figure":{"column":"QTY","aggregate":"sum"},"width":1},
 {"title":"By status","query":"allorders","table":{}}]}"#;

fn csp_listener(b: &mut Browser) {
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("window.__csp = []; document.addEventListener('securitypolicyviolation', (e) => window.__csp.push(e.violatedDirective + ' ' + e.blockedURI), true);".into()).to_text()), true);
}

fn media(b: &mut Browser, dark: bool) {
    b.call("Emulation.setEmulatedMedia", &format!("{{\"features\":[{{\"name\":\"prefers-color-scheme\",\"value\":\"{}\"}}]}}", if dark { "dark" } else { "light" }), true);
}

/// Waits until the dashboard's twelve tiles are there and the nine charts are drawn, with none refused.
fn dashboard_drawn(b: &mut Browser) {
    b.wait_sel("#dash-done");
    b.wait_for("document.querySelectorAll('.chart-box svg').length === 9", "the nine charts drawn");
    assert_eq!(b.count("#dash-grid > section"), 12);
    let errors = b.eval_str("[...document.querySelectorAll('#dash-grid .error')].map((e) => e.textContent).join(' | ')");
    assert_eq!(errors, "", "a tile failed");
}

#[test]
fn a_dashboard_and_the_chart_panel_draw_in_the_console_with_no_csp_violation_in_light_dark_phone_and_rtl() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    csp_listener(&mut b);
    deploy_board(&dev, DASH_BOARD);
    let live_before = dev.get(&format!("{}/deployments", DB)).json().num("live").unwrap();

    // a developer: the list of dashboards, then the board - twelve tiles, nine charts, a figure and two tables
    user_into_form(&mut b, &url, "dev1", "#/db/main", "#dashboards-link");
    b.click("#dashboards-link");
    b.wait_sel("#dashboard-list");
    assert_eq!(b.count("#dashboard-list li"), 1);
    b.click("a[data-dashboard=board]");
    dashboard_drawn(&mut b);
    assert_eq!(b.text("[data-figure='0'] .figure-value"), "18", "5 + 6 + 7");
    assert_eq!(b.eval_str("document.querySelector('#dash-grid > section:nth-child(11) tbody').children.length.toString()"), "3");
    // the tile that took the dashboard's own value ("open") shows two orders
    assert_eq!(b.eval_str("document.querySelector('#dash-grid > section:nth-child(12) tbody').children.length.toString()"), "2");
    // every chart is an image with a name and a summary, in a box that reads left to right
    assert_eq!(b.eval_str("String([...document.querySelectorAll('.chart-box')].every((e) => e.getAttribute('role') === 'img' && e.getAttribute('aria-label').length > 30 && e.getAttribute('dir') === 'ltr'))"), "true");
    assert!(b.text("#tile-1 .chart-summary").starts_with("Bar chart (Quantity by status): 3 rows of QTY by STATUS."), "{}", b.text("#tile-1 .chart-summary"));
    // the data behind a chart is one button away, as a table of text; the key shows them all
    assert_eq!(b.count(".chart-table:not([hidden])"), 0);
    b.eval("document.querySelector('#tile-1 .chart-data-toggle').click(); true");
    assert_eq!(b.eval_str("document.querySelector('#tile-1 .chart-data-toggle').getAttribute('aria-expanded')"), "true");
    assert_eq!(b.count("#tile-1 .chart-table:not([hidden]) tbody tr"), 3);
    assert_eq!(b.eval_str("[...document.querySelectorAll('#tile-1 .chart-table tbody tr')].map((r) => r.textContent).join('/')"), "open5/open6/closed7");
    b.blur();
    b.press_mod("t", "KeyT", 84, 1);
    b.wait_for("document.querySelectorAll('.chart-table:not([hidden])').length === 9", "every chart's data shown by the key");
    // a hover draws the tooltip inside the picture: no violation
    b.eval("document.querySelector('#tile-1 .chart-box').scrollIntoView({block: 'center'}); true");
    let at = b.eval_str("(() => { const r = document.querySelector('#tile-1 .chart-box').getBoundingClientRect(); return Math.round(r.x + r.width / 2) + ',' + Math.round(r.y + r.height / 2); })()");
    let (x, y) = at.split_once(',').unwrap();
    for dx in [0, 40, 80, 120] {
        b.call("Input.dispatchMouseEvent", &format!("{{\"type\":\"mouseMoved\",\"x\":{},\"y\":{}}}", x.parse::<i64>().unwrap() - 60 + dx, y.parse::<i64>().unwrap() - 20), true);
    }
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]", "CSP violations after drawing and hovering");
    // light and dark: the chart's text follows the page's colours
    media(&mut b, false);
    let light = b.eval_str("document.querySelector('#tile-1 svg text').getAttribute('fill')");
    media(&mut b, true);
    b.wait_for(&format!("document.querySelector('#tile-1 svg text').getAttribute('fill') !== {}", Json::Str(light.clone()).to_text()), "the chart redrawn in dark colours");
    let dark = b.eval_str("document.querySelector('#tile-1 svg text').getAttribute('fill')");
    assert_ne!(light, dark);
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]");
    // a phone: the grid is one column, nothing scrolls sideways, the charts still fit
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    b.click("#dash-run");
    dashboard_drawn(&mut b);
    assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false", "the dashboard scrolls sideways on a phone");
    assert_eq!(b.eval_str("String(getComputedStyle(document.getElementById('dash-grid')).gridTemplateColumns.trim().split(/\\s+/).length)"), "1");
    assert_eq!(b.eval_str("String([...document.querySelectorAll('.chart-box svg')].every((s) => s.getBoundingClientRect().width <= window.innerWidth + 1))"), "true");
    assert_eq!(b.eval_str("String([...document.querySelectorAll('input, select, textarea')].filter((e) => e.type !== 'hidden' && !(e.labels && e.labels.length) && !e.getAttribute('aria-label')).length)"), "0", "a control without a name");
    b.call("Emulation.clearDeviceMetricsOverride", "{}", true);
    // a right-to-left page: the charts stay left to right
    b.eval("document.documentElement.dir = 'rtl'; true");
    b.click("#dash-run");
    dashboard_drawn(&mut b);
    assert_eq!(b.eval_str("String([...document.querySelectorAll('.chart-box')].every((e) => e.getAttribute('dir') === 'ltr'))"), "true");
    b.eval("document.documentElement.dir = 'ltr'; true");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]");

    // a person who only uses the app: the board through the app, each tile through the app's route
    b.click("#signout");
    b.wait_sel("#signin-name");
    sign_in_ui(&mut b, "user1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.eval("performance.clearResourceTimings(); true");
    b.goto("#/db/main/apps/sales");
    b.wait_sel("a[data-dashboard=board]");
    b.click("a[data-dashboard=board]");
    dashboard_drawn(&mut b);
    assert_eq!(b.text("[data-figure='0'] .figure-value"), "18");
    assert!(b.eval_str("performance.getEntriesByType('resource').map((e) => e.name).filter((n) => n.includes('/apps/sales/queries/')).length.toString()").parse::<i64>().unwrap() >= 12, "the tiles ran through the app's route");
    assert_eq!(b.eval_str("String(performance.getEntriesByType('resource').some((e) => e.name.includes('/dbs/main/queries/')))"), "false", "no tile used the developer's route");
    // "Chart this result" on a saved query of the app: type, columns, the data behind it; no way to save for a person who deploys nothing
    b.goto("#/db/main/apps/sales/q/bystatus");
    b.wait_sel("#run-query");
    b.set("#qp-status", "open");
    b.click("#run-query");
    b.wait_sel("#query-table");
    b.click("#query-chart-open");
    b.wait_sel("#chart-area .chart-box svg");
    assert_eq!(b.eval_str("document.querySelector('#chart-area figure').getAttribute('data-chart')"), "bar");
    b.set("#chart-controls [data-control=type] select", "pie");
    b.wait_sel("#chart-area figure[data-chart=pie] svg");
    b.eval("document.querySelector('#chart-area .chart-data-toggle').click(); true");
    assert_eq!(b.count("#chart-area .chart-table tbody tr"), 2);
    assert_eq!(b.count("#chart-save-go"), 0);
    // the keyboard: Alt+G on the page opens the panel again
    b.set("#qp-status", "closed");
    b.click("#run-query");
    b.wait_for("document.querySelectorAll('#query-table tbody tr').length === 1 && !document.querySelector('#chart-area')", "the answer for closed orders, the chart put away");
    b.blur();
    b.press_mod("g", "KeyG", 71, 1);
    b.wait_sel("#chart-area .chart-box svg");
    assert_eq!(b.count("#chart-area .chart-table tbody tr"), 1);

    // a developer charts the answer of the report builder and saves it as a tile: a candidate, never live on its own
    b.click("#signout");
    b.wait_sel("#signin-name");
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    b.goto("#/db/main/report/ORDERS");
    b.wait_sel("#rb-run");
    b.click("#rb-run");
    b.wait_sel("#rb-table");
    b.click("#rb-chart-open");
    b.wait_sel("#rb-chart .chart-box svg");
    b.set("#chart-controls [data-control=type] select", "line");
    b.wait_sel("#chart-area figure[data-chart=line] svg");
    b.set("#chart-save [data-control=dash] input", "saved");
    b.set("#chart-save [data-control=tile] input", "Orders by status");
    b.set("#chart-save [data-control=query] input", "by_builder");
    b.click("#chart-save-go");
    b.wait_sel("#chart-saved");
    let latest = dev.get(&format!("{}/deployments", DB)).json();
    assert_eq!(latest.num("live"), Some(live_before), "the saved tile did not go live");
    let v = latest.num("latest").unwrap();
    assert!(v > live_before);
    let src = dev.get(&format!("{}/deployments/{}?source=true", DB, v)).json();
    assert_eq!(src.get("deployment").unwrap().str("state"), Some("candidate"));
    let paths: Vec<String> = src.arr("files").unwrap().iter().map(|f| f.str("path").unwrap().to_string()).collect();
    for p in ["dashboards/saved.dashboard.json", "queries/by_builder.query.json", "dashboards/board.dashboard.json", "queries/allorders.query.json", "apps/sales.app.json", "forms/orders.form.json"] {
        assert!(paths.contains(&p.to_string()), "{} is not in the candidate: {:?}", p, paths);
    }
    let saved = src.arr("files").unwrap().iter().find(|f| f.str("path") == Some("dashboards/saved.dashboard.json")).unwrap().str("text").unwrap().to_string();
    let sj = json::parse(&saved).unwrap();
    assert_eq!(sj.arr("tiles").unwrap()[0].str("title"), Some("Orders by status"));
    assert_eq!(sj.arr("tiles").unwrap()[0].get("chart").unwrap().str("chart"), Some("line"));
    assert_eq!(sj.arr("tiles").unwrap()[0].str("query"), Some("by_builder"));
    // the candidate promotes like any change and the new dashboard then draws
    assert_eq!(dev.promote_as_dev1("main", v).status, 200);
    b.goto("#/db/main/dashboards/saved");
    b.wait_sel("#dash-done");
    b.wait_for("document.querySelectorAll('.chart-box svg').length === 1", "the saved tile drawn");
    assert_eq!(b.eval_str("JSON.stringify(window.__csp)"), "[]");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

