// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The form designer in a real browser (W2b): headless Chrome driven over the DevTools protocol (the shared harness, `common/browser.rs`),
//! against a real server on a loopback port.  A developer opens a
//! form of the project in the designer, drags a field from the palette, moves controls with the mouse and with the keyboard (Alt and
//! the arrows), undoes and redoes, edits properties (the id checked as typed), sees the diagnostics at their controls and the changes
//! as the server's diff, makes a fragment, previews at three widths in light and dark on a masked sample record, and saves a
//! candidate (a refused candidate stores nothing).  The tests skip, saying so, when no Chrome / Chromium is installed.
#![allow(dead_code)]

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use common::browser::{chrome_path, Browser};
use text::json::{self, Json};

impl Browser {
    fn ids(&mut self) -> String {
        self.eval_str("T.ids()")
    }

    /// A key with modifiers (1 alt, 2 ctrl, 4 meta, 8 shift), as a keyboard sends it.
    fn press_mod(&mut self, key: &str, code: &str, vk: u32, modifiers: u32) {
        for ty in ["keyDown", "keyUp"] {
            self.call("Input.dispatchKeyEvent", &format!("{{\"type\":\"{}\",\"key\":\"{}\",\"code\":\"{}\",\"windowsVirtualKeyCode\":{},\"modifiers\":{}}}", ty, key, code, vk, modifiers), true);
        }
    }

    /// The box of the first element a selector matches, in the window's own coordinates, scrolled into view.
    fn rect(&mut self, sel: &str) -> (f64, f64, f64, f64) {
        self.eval(&format!("document.querySelector({}).scrollIntoView({{ block: 'center' }}); true", Json::Str(sel.into()).to_text()));
        let j = json::parse(&self.eval_str(&format!("T.rect({})", Json::Str(sel.into()).to_text()))).unwrap();
        let n = |k: &str| match j.get(k) {
            Some(Json::Num(v)) => v.parse::<f64>().unwrap(),
            _ => 0.0,
        };
        (n("x"), n("y"), n("w"), n("h"))
    }

    fn mouse(&mut self, ty: &str, x: f64, y: f64) {
        let (button, buttons) = if ty == "mouseMoved" && !self.pressed { ("none", 0) } else { ("left", 1) };
        self.call("Input.dispatchMouseEvent", &format!("{{\"type\":\"{}\",\"x\":{},\"y\":{},\"button\":\"{}\",\"buttons\":{},\"clickCount\":1}}", ty, x, y, button, buttons), true);
    }

    /// Drags what is at the centre of `from` to the point `(x, y)` (a pointer press, moves along the way, a release).
    fn drag_to(&mut self, from: &str, x: f64, y: f64) {
        let (fx, fy, fw, fh) = self.rect(from);
        let (sx, sy) = (fx + fw / 2.0, fy + fh / 2.0);
        self.pressed = false;
        self.mouse("mouseMoved", sx, sy);
        self.mouse("mousePressed", sx, sy);
        self.pressed = true;
        for i in 1..=6 {
            let k = i as f64 / 6.0;
            self.mouse("mouseMoved", sx + (x - sx) * k, sy + (y - sy) * k);
        }
        self.mouse("mouseReleased", x, y);
        self.pressed = false;
    }
}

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

const ORDERS_FORM: &str = r#"{"webmv":1,"title":"Orders","file":"ORDERS","allow":["read","create","update","delete"],"controls":[
  {"id":"main","kind":"section","label":"Order","controls":[
    {"id":"status","kind":"field","bind":{"field":"status"}},
    {"id":"qty","kind":"field","bind":{"field":"qty"},"anchor":{"desktop":2}}]},
  {"id":"intro","kind":"text","label":"Fill in the order"},
  {"id":"save","kind":"button","label":"Save it","action":"save"}]}"#;
const OLD_FORM: &str = r#"{"webmv":1,"title":"Old","file":"ORDERS","sections":[{"title":"Order","fields":["status","qty"]}]}"#;
const PAT_FORM: &str = r#"{"webmv":1,"file":"PAT","controls":[{"id":"name","kind":"field","bind":{"field":"name"}},{"id":"dx","kind":"field","bind":{"field":"dx"}}]}"#;
const SALES_APP: &str = r#"{"webmv":1,"title":"Sales","menu":[{"label":"Orders","form":"orders"}]}"#;

/// The designer's world: ORDERS (a ref, a group, a list) and PAT (an encrypted field) with a record each, three forms and an app,
/// the browser, and dev1 (who signs in with PW).
fn setup() -> Option<(Env, Browser, String, Client)> {
    let Some(chrome) = chrome_path() else {
        eprintln!("SKIPPED: no Chrome or Chromium is installed, so the designer was not driven in a browser");
        return None;
    };
    let env = Env::with(Opts { cfg: Box::new(move |c| { c.port = Some(0); }), ..Opts::default() });
    env.sys().set_developers_promote("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    for f in ["CUSTOMERS", "ORDERS", "PAT"] {
        assert_eq!(make_file(&dev, f, "").status, 201);
    }
    change(&dev, r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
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
    let r = dev.put(&format!("{}/files/ORDERS/records/O1", DB), &[("If-None-Match", "*")], r#"{"fields":{"STATUS":"open","QTY":"5","NOTE":"n-1","CUSTOMER":"C1","LINES":[{"ITEM":"a","LQTY":"1"}],"TAGS":["t1","t2"]}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.put(&format!("{}/files/PAT/records/P1", DB), &[("If-None-Match", "*")], &recn(&[("NAME", "Pat One"), ("DX", "SECRET123")])).status, 201);
    let files = [("forms/orders.form.json", ORDERS_FORM), ("forms/old.form.json", OLD_FORM), ("forms/pat.form.json", PAT_FORM), ("apps/sales.app.json", SALES_APP)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    let admin = env.elevated("admin1");
    encrypt_fields(&admin, "PAT", &["DX"]);
    let url = format!("http://localhost:{}/", env.server.as_ref().unwrap().tcp_addr().unwrap().port());
    let mut b = Browser::launch(chrome);
    b.call("Page.addScriptToEvaluateOnNewDocument", &format!("{{\"source\":{}}}", Json::Str("window.__csp = []; document.addEventListener('securitypolicyviolation', (e) => window.__csp.push(e.violatedDirective + ' ' + e.blockedURI), true);".into()).to_text()), true);
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":1280,\"height\":1600,\"deviceScaleFactor\":1,\"mobile\":false}", true);
    Some((env, b, url, dev))
}

fn sign_in(b: &mut Browser, url: &str) {
    b.navigate(url);
    b.wait_sel("#signin-name");
    b.set("#signin-name", "dev1");
    b.set("#signin-password", PW);
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
}

fn open_designer(b: &mut Browser, name: &str) {
    b.goto(&format!("#/db/main/project?node=form/{}", name));
    b.wait_for("document.querySelector('#designer') && document.querySelector('#fd-status[data-checked]')", "the designer, checked");
}

fn deployments(dev: &Client) -> Json {
    let r = dev.get(&format!("{}/deployments", DB));
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

fn source_of(dev: &Client, version: u64, path: &str) -> Option<String> {
    let r = dev.get(&format!("{}/deployments/{}?source=true", DB, version));
    assert_eq!(r.status, 200, "{}", r.text());
    r.json().arr("files").unwrap().iter().find(|f| f.str("path") == Some(path)).and_then(|f| f.str("text")).map(String::from)
}

#[test]
fn a_form_opens_in_the_designer_with_its_palette_from_the_catalog_and_the_greyed_kinds_named() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    sign_in(&mut b, &url);
    open_designer(&mut b, "orders");
    // B1: the form's controls, nested, as an outline of treeitems
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    assert_eq!(b.eval_str("document.querySelector('#fd-tree').getAttribute('role')"), "tree");
    assert_eq!(b.eval_str("document.querySelector('li[data-control=status]').getAttribute('data-parent')"), "main");
    assert!(b.text("h1").contains("orders"), "{}", b.text("h1"));
    // B4: the file's fields first, a group once, refs through to their target; the containers and the others; lookups greyed with their round
    let fields = b.eval_str("[...document.querySelectorAll('#fd-pal-fields button')].map((x) => x.dataset.name).join()");
    assert_eq!(fields, "STATUS,QTY,NOTE,TAGS");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#fd-pal-groups button')].map((x) => x.dataset.name).join()"), "LINES");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#fd-pal-refs button')].map((x) => x.dataset.name).join()"), "CUSTOMER,CUSTOMER.NAME");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#fd-pal-containers button')].map((x) => x.dataset.kind).join()"), "section,tabs,tab,columns");
    for kind in ["lookup", "list_lookup"] {
        assert_eq!(b.eval_str(&format!("String(document.querySelector('#fd-pal-other button[data-kind={}]').disabled)", kind)), "true");
        assert!(b.text(&format!("#fd-pal-other button[data-kind={}]", kind)).contains("W2d"), "{}", b.text("#fd-pal-other"));
    }
    // what is in the form already is marked in the palette
    assert!(b.text("#fd-pal-fields button[data-name=STATUS]").contains("in the form"));
    // the properties of a control: its events are greyed with the round that builds them
    b.click("li[data-control=status] .fd-head");
    b.wait_sel("#fd-events-hint");
    assert!(b.text("#fd-events-hint").contains("W2c"), "{}", b.text("#fd-events-hint"));
    // the words are catalog words: the controls of the toolbar
    assert_eq!(b.eval_str("[...document.querySelectorAll('#designer .fd-toolbar > button')].map((x) => x.textContent).join()"), "Undo,Redo,Copy,Remove,Make a fragment,Save");
    // New form: from the Project page, a file and a name; the generated form as controls, one for each field, a group once
    b.goto("#/db/main/project");
    b.wait_sel("#project-tree");
    b.click("li[data-kind=forms] > .prj-row");
    b.wait_sel("#project-new-form");
    b.set("#project-new-name", "Bad Name");
    b.click("#project-new-go");
    assert!(b.text("#project-new-error").contains("lower-case"), "{}", b.text("#project-new-error"));
    b.set("#project-new-name", "orders");
    b.click("#project-new-go");
    assert!(b.text("#project-new-error").contains("already"), "{}", b.text("#project-new-error"));
    b.set("#project-new-name", "fresh");
    b.set("#project-new-file", "ORDERS");
    b.click("#project-new-go");
    b.wait_for("document.querySelector('#designer') && document.querySelector('#fd-status[data-checked]')", "the new form");
    assert_eq!(b.ids(), "status,qty,note,tags,lines");
    assert!(b.text("#fd-converted").contains("ORDERS"));
    // an old form written with sections opens as controls, said so
    b.goto("#/db/main/project?node=form/old");
    b.wait_for("document.querySelector('#designer[data-form=old]') && document.querySelector('#fd-status[data-checked]')", "the old form");
    assert_eq!(b.ids(), "section,status,qty");
    assert_eq!(b.eval_str("document.querySelector('li[data-control=section]').dataset.kind"), "section");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
    assert_eq!(b.eval_str("String(window.__csp.length)"), "0", "a content security policy violation: {}", b.eval_str("window.__csp.join(';')"));
}

#[test]
fn controls_are_dragged_from_the_palette_and_moved_by_mouse_and_by_keyboard_with_undo_and_redo() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    sign_in(&mut b, &url);
    open_designer(&mut b, "orders");
    // B5: drag NOTE from the palette to just under the words: a new control, id made from its bind, right after them
    let (x, y, w, h) = b.rect("li[data-control=intro] .fd-head");
    b.drag_to("#fd-pal-fields button[data-name=NOTE]", x + w / 2.0, y + h - 2.0);
    b.wait_sel("li[data-control=note]");
    assert_eq!(b.ids(), "main,status,qty,intro,note,save");
    assert_eq!(b.eval_str("document.querySelector('li[data-control=note]').dataset.kind"), "field");
    // a control is dragged to another place: qty goes above status inside the section
    let (x, y, w, _h) = b.rect("li[data-control=status] .fd-head");
    b.drag_to("li[data-control=qty] .fd-head", x + w / 2.0, y + 2.0);
    b.wait_for("document.querySelector('#fd-tree').dataset && T.ids() === 'main,qty,status,intro,note,save'", "qty moved above status");
    // the keyboard: Alt and the arrows (the root of the form holds main, the words, note and the button)
    b.click("li[data-control=note] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'note'", "note selected and focused");
    b.press_mod("ArrowUp", "ArrowUp", 38, 1);
    b.wait_for("T.ids() === 'main,qty,status,note,intro,save'", "note above the words");
    b.press_mod("ArrowRight", "ArrowRight", 39, 1);
    b.wait_for("document.querySelector('li[data-control=note]').dataset.parent === 'main'", "note went in to the section");
    assert_eq!(b.ids(), "main,qty,status,note,intro,save");
    b.press_mod("ArrowLeft", "ArrowLeft", 37, 1);
    b.wait_for("document.querySelector('li[data-control=note]').dataset.parent === ''", "note came out");
    b.press_mod("ArrowDown", "ArrowDown", 40, 1);
    b.wait_for("T.ids() === 'main,qty,status,intro,note,save'", "note down");
    // undo and redo of every change: Ctrl+Z, Ctrl+Y, and the toolbar's buttons
    b.press_mod("z", "KeyZ", 90, 2);
    b.wait_for("T.ids() === 'main,qty,status,note,intro,save'", "undo");
    assert_eq!(b.eval_str("String(document.querySelector('#fd-redo').disabled)"), "false");
    b.press_mod("y", "KeyY", 89, 2);
    b.wait_for("T.ids() === 'main,qty,status,intro,note,save'", "redo");
    // every change is a step: six of them (add, drag, up, in, out, down) take the form back to where it opened
    let mut undone = 0;
    while b.eval_str("String(document.querySelector('#fd-undo').disabled)") == "false" {
        b.click("#fd-undo");
        undone += 1;
        assert!(undone <= 10, "the history does not end");
    }
    assert_eq!(undone, 6);
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    while b.eval_str("String(document.querySelector('#fd-redo').disabled)") == "false" {
        b.click("#fd-redo");
    }
    assert_eq!(b.ids(), "main,qty,status,intro,note,save");
    // Delete removes (with undo); a copy gets a new id; Enter opens the properties
    b.click("li[data-control=note] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'note'", "note focused");
    b.press_mod("Delete", "Delete", 46, 0);
    b.wait_for("T.ids() === 'main,qty,status,intro,save'", "note removed");
    b.press_mod("z", "KeyZ", 90, 2);
    b.wait_for("T.ids() === 'main,qty,status,intro,note,save'", "note back");
    b.click("li[data-control=note] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'note'", "note focused again");
    b.press_mod("d", "KeyD", 68, 2);
    b.wait_for("T.ids() === 'main,qty,status,intro,note,note_2,save'", "a copy with a new id");
    b.press_mod("Enter", "Enter", 13, 0);
    b.wait_for("document.activeElement.id === 'fd-p-id'", "the properties open on the id");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
    assert_eq!(b.eval_str("String(window.__csp.length)"), "0", "a content security policy violation: {}", b.eval_str("window.__csp.join(';')"));
}

#[test]
fn the_properties_change_a_control_the_id_is_checked_as_typed_and_each_change_can_be_undone() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    sign_in(&mut b, &url);
    open_designer(&mut b, "orders");
    // B6: label, help, anchor per width, grow
    b.click("li[data-control=qty] .fd-head");
    b.wait_sel("#fd-p-label");
    b.set("#fd-p-label", "How many");
    b.wait_for("document.querySelector('li[data-control=qty] .fd-what').textContent.includes('How many')", "the label on the canvas");
    b.set("#fd-p-help", "Units ordered");
    b.set("#fd-p-tablet", "2");
    b.set("#fd-p-phone", "hide");
    b.eval("document.querySelector('#fd-p-grow').click(); true");
    b.wait_for("document.querySelector('#fd-p-grow').checked", "grow on");
    // the id is checked as typed: a bad one says so and changes nothing; a taken one too; a good one renames
    b.set("#fd-p-id", "Bad Id");
    b.wait_for("document.querySelector('#fd-p-id-error').textContent.includes('lower-case')", "the id rule");
    assert_eq!(b.eval_str("document.querySelector('#fd-p-id').getAttribute('aria-invalid')"), "true");
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    b.set("#fd-p-id", "status");
    b.wait_for("document.querySelector('#fd-p-id-error').textContent.includes('Another control')", "the id is taken");
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    b.set("#fd-p-id", "quantity");
    b.wait_for("T.ids() === 'main,status,quantity,intro,save'", "renamed");
    // a button offers only the actions the form allows (this form allows them all; a form that reads only does not offer save)
    b.click("li[data-control=save] .fd-head");
    b.wait_sel("#fd-p-action");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#fd-p-action option')].map((x) => x.value).join()"), "save,cancel,new,delete,next,previous");
    // the form's own properties: allow, closed by default
    b.click("#fd-form-props-open");
    b.wait_sel("#fd-f-title");
    b.eval("document.querySelector('#fd-f-allow-delete').click(); document.querySelector('#fd-f-allow-create').click(); true");
    b.click("li[data-control=save] .fd-head");
    b.wait_sel("#fd-p-action");
    b.eval("document.querySelector('#fd-p-action').focus(); true");
    // the diff names what changed, by id, and the JSON lines
    b.wait_for("document.querySelector('#fd-diff-files li[data-path=\"forms/orders.form.json\"] .fd-counts')", "the diff lists the form with the server's counts");
    let diff = b.text("#fd-diff-files");
    assert!(diff.contains("quantity") && diff.contains("1 added") && diff.contains("1 removed"), "{}", diff);
    assert!(b.count("#fd-diff-files .fd-line.add") > 0 && b.count("#fd-diff-files .fd-line.del") > 0);
    // each change can be undone, back to the beginning
    while b.eval_str("String(document.querySelector('#fd-undo').disabled)") == "false" {
        b.click("#fd-undo");
    }
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    b.wait_for("document.querySelector('#fd-diff-none')", "no changes after undoing everything");
    // unsaved work is never lost silently: back at the saved state nothing is asked, neither in the studio nor by the browser
    assert_eq!(b.eval_str("String((() => { const e = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented; })())"), "false");
    b.goto("#/db/main/project");
    b.wait_sel("#project-tree");
    assert_eq!(b.count("#confirm-ok"), 0);
    // a change, then another page: the studio's own box asks; "no" keeps the page, the form and the change
    open_designer(&mut b, "orders");
    b.click("li[data-control=intro] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'intro'", "intro focused");
    b.press_mod("Delete", "Delete", 46, 0);
    b.wait_for("T.ids() === 'main,status,qty,save'", "intro removed");
    assert_eq!(b.eval_str("String((() => { const e = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented; })())"), "true");
    b.goto("#/db/main/project");
    b.wait_sel("#confirm-ok");
    assert!(b.text("dialog").contains("changes that are not saved"), "{}", b.text("dialog"));
    b.click("#confirm-cancel");
    b.wait_for("location.hash.includes('node=form/orders') && !document.querySelector('#confirm-ok')", "back on the form");
    assert_eq!(b.ids(), "main,status,qty,save");
    // undo to the saved state: nothing is asked any more
    b.click("#fd-undo");
    b.wait_for("T.ids() === 'main,status,qty,intro,save'", "undone");
    b.goto("#/db/main/project");
    b.wait_sel("#project-tree");
    assert_eq!(b.count("#confirm-ok"), 0);
    // and "leave" really leaves
    open_designer(&mut b, "orders");
    b.click("li[data-control=intro] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'intro'", "intro focused again");
    b.press_mod("Delete", "Delete", 46, 0);
    b.wait_for("T.ids() === 'main,status,qty,save'", "intro removed again");
    b.goto("#/db/main/project");
    b.wait_sel("#confirm-ok");
    b.click("#confirm-ok");
    b.wait_sel("#project-tree");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn problems_show_at_their_controls_a_refused_save_stores_nothing_and_a_clean_one_is_the_next_candidate() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    sign_in(&mut b, &url);
    open_designer(&mut b, "orders");
    let before = deployments(&dev);
    let live = before.num("live").unwrap();
    let latest = before.num("latest").unwrap();
    // B2 / B5: the same field twice (ids status_2) is refused by the check, and the diagnostic is at that control
    b.click("#fd-pal-fields button[data-name=NOTE]");
    b.wait_sel("li[data-control=note]");
    b.click("#fd-pal-fields button[data-name=NOTE]");
    b.wait_sel("li[data-control=note_2]");
    b.wait_for("document.querySelector('li[data-control=note_2].fd-bad .fd-diag')", "the diagnostic at the control");
    assert!(b.text("li[data-control=note_2] .fd-diag").contains("twice"), "{}", b.text("li[data-control=note_2] .fd-diag"));
    assert_eq!(b.count("li[data-control=note].fd-bad"), 0);
    assert!(b.text("#fd-diag-list").contains("note_2"));
    // the preview says it is of the last version without errors
    assert!(b.count("#fd-preview-stale") == 1);
    // Save is refused: nothing is stored
    b.click("#fd-save");
    b.wait_for("document.querySelector('#fd-status').textContent.includes('Nothing was saved')", "the refusal");
    assert_eq!(deployments(&dev).num("latest").unwrap(), latest, "a refused candidate changes nothing");
    // put it right (remove the copy) and save: the next candidate, not live
    b.click("li[data-control=note_2] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'note_2'", "note_2 focused");
    b.press_mod("Delete", "Delete", 46, 0);
    b.wait_for("document.querySelector('li[data-control=note_2]') === null && document.querySelector('#fd-diag-none')", "no more problems");
    // B8: a fragment from a run of controls: status and qty together
    b.click("li[data-control=status] .fd-head");
    b.eval("document.querySelector('li[data-control=qty] .fd-head').dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true })); true");
    b.wait_for("document.querySelectorAll('li.fd-sel').length === 2", "a run selected");
    b.click("#fd-make-fragment");
    b.wait_sel("#fd-fragment-name");
    b.set("#fd-fragment-name", "Bad Name");
    b.click("#fd-fragment-make");
    assert!(b.text("#fd-fragment-error").contains("lower-case"), "{}", b.text("#fd-fragment-error"));
    b.set("#fd-fragment-name", "pair");
    b.click("#fd-fragment-make");
    b.wait_sel("li[data-control=pair][data-kind=fragment]");
    assert_eq!(b.ids(), "main,pair,intro,save,note");
    assert_eq!(b.eval_str("document.querySelector('#fd-pal-fragments button').dataset.name"), "pair");
    // the preview is still the whole form: the placement is replaced by what it places
    b.wait_for("document.querySelector('#fd-status[data-checked]') && document.querySelector('#fd-preview [data-control=status]') && document.querySelector('#fd-preview [data-control=qty]')", "the preview of the placed fragment");
    b.click("#fd-save");
    b.wait_for("document.querySelector('#fd-status[data-saved]')", "the candidate");
    let saved = b.eval_str("document.querySelector('#fd-status').dataset.saved").parse::<u64>().unwrap();
    assert_eq!(saved, latest + 1);
    let after = deployments(&dev);
    assert_eq!(after.num("live").unwrap(), live, "the live version did not change");
    let items = after.arr("items").unwrap();
    assert_eq!(items[0].str("state"), Some("candidate"), "{}", after.to_text());
    // the candidate holds the form, the fragment and everything else of the live version
    let form = source_of(&dev, saved, "forms/orders.form.json").expect("the form");
    assert!(form.contains(r#""use": "pair""#) && form.contains("note"), "{}", form);
    let frag = source_of(&dev, saved, "fragments/pair.fragment.json").expect("the fragment");
    assert!(frag.contains("status") && frag.contains("qty"), "{}", frag);
    assert!(source_of(&dev, saved, "forms/old.form.json").is_some() && source_of(&dev, saved, "apps/sales.app.json").is_some());
    // the live version's form is as it was
    assert!(!source_of(&dev, live, "forms/orders.form.json").unwrap().contains("pair"));
    // the resolved form is shown beside the file's lines
    assert_eq!(b.count("#fd-resolved"), 1);
    // a fragment placed again from the palette gets the id of its placement in front of its controls; its fields repeat the first
    // placement's, and the problem is shown at the placement, not lost
    b.click("#fd-pal-fragments button[data-name=pair]");
    b.wait_sel("li[data-control=pair_2][data-kind=fragment]");
    b.wait_for("document.querySelector('li[data-control=pair_2].fd-bad .fd-diag')", "the problem at the second placement");
    assert!(b.text("#fd-diag-list").contains("pair_2__"), "{}", b.text("#fd-diag-list"));
    b.press_mod("z", "KeyZ", 90, 2);
    b.wait_for("document.querySelector('li[data-control=pair_2]') === null", "the second placement undone");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
    assert_eq!(b.eval_str("String(window.__csp.length)"), "0", "a content security policy violation: {}", b.eval_str("window.__csp.join(';')"));
}

#[test]
fn the_preview_shows_the_form_at_three_widths_in_light_and_dark_and_never_a_masked_value() {
    let Some((_env, mut b, url, _dev)) = setup() else { return };
    sign_in(&mut b, &url);
    open_designer(&mut b, "orders");
    b.wait_sel("#fd-preview [data-control=status]");
    // the renderer of the app on a sample record: the value of the record, the field's own label
    assert!(b.text("#fd-preview").contains("STATUS"), "{}", b.text("#fd-preview"));
    assert_eq!(b.eval_str("document.querySelector('#fd-preview [data-control=status] input').value"), "open");
    // B7: widths
    let width = |b: &mut Browser| b.eval_str("String(Math.round(document.querySelector('#fd-preview').getBoundingClientRect().width))").parse::<u32>().unwrap();
    b.click("button[data-width=phone]");
    b.wait_for("document.querySelector('#fd-preview').dataset.width === 'phone'", "phone");
    assert_eq!(width(&mut b), 352);
    assert_eq!(b.eval_str("document.querySelector('button[data-width=phone]').getAttribute('aria-pressed')"), "true");
    // at a phone's width the controls stack: qty (two of four columns on a desktop) takes the whole row
    let stacked = b.eval_str("String(Math.abs(document.querySelector('#fd-preview [data-control=qty]').getBoundingClientRect().width - document.querySelector('#fd-preview .ctl-root').getBoundingClientRect().width) < 60)");
    assert_eq!(stacked, "true");
    b.click("button[data-width=tablet]");
    b.wait_for("document.querySelector('#fd-preview').dataset.width === 'tablet'", "tablet");
    assert_eq!(width(&mut b), 640);
    b.click("button[data-width=desktop]");
    b.wait_for("document.querySelector('#fd-preview').dataset.width === 'desktop'", "desktop");
    assert_eq!(width(&mut b), 1024);
    // on a desktop qty takes two columns of four: about half the row
    let half = b.eval_str("String(document.querySelector('#fd-preview [data-control=qty]').getBoundingClientRect().width < document.querySelector('#fd-preview .ctl-root').getBoundingClientRect().width * 0.6)");
    assert_eq!(half, "true");
    // light and dark
    b.click("button[data-scheme=dark]");
    b.wait_for("document.querySelector('#fd-preview').dataset.scheme === 'dark'", "dark");
    assert_eq!(b.eval_str("getComputedStyle(document.querySelector('#fd-preview')).backgroundColor"), "rgb(20, 24, 29)");
    b.click("button[data-scheme=light]");
    b.wait_for("document.querySelector('#fd-preview').dataset.scheme === 'light'", "light");
    assert_eq!(b.eval_str("getComputedStyle(document.querySelector('#fd-preview')).backgroundColor"), "rgb(246, 247, 249)");
    // the preview never writes: nothing of it is a way to save, and the sample is a masked one
    assert_eq!(b.count("#fd-preview button:not([disabled])[data-action=save]") <= 1, true);
    open_designer(&mut b, "pat");
    b.wait_sel("#fd-preview [data-control=dx]");
    assert!(!b.text("#fd-preview").contains("SECRET123") && !b.eval_str("document.body.innerHTML").contains("SECRET123"), "a masked value is in the page");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn on_a_phone_the_form_opens_read_only_with_its_preview() {
    let Some((_env, mut b, url, dev)) = setup() else { return };
    sign_in(&mut b, &url);
    let latest = deployments(&dev).num("latest").unwrap();
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":800,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    b.goto("#/");
    b.wait_for("document.querySelector('main h1')", "the home page");
    open_designer(&mut b, "orders");
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    assert!(b.text("#fd-palette").contains("phone"), "{}", b.text("#fd-palette"));
    assert_eq!(b.eval_str("String([...document.querySelectorAll('#fd-palette button')].every((x) => x.disabled))"), "true");
    assert_eq!(b.eval_str("String(document.querySelector('#fd-save').disabled)"), "true");
    assert_eq!(b.eval_str("String(document.querySelector('#fd-remove').disabled)"), "true");
    // the keyboard does not edit either
    b.click("li[data-control=intro] .fd-head");
    b.wait_for("document.activeElement.dataset.control === 'intro'", "intro focused");
    b.press_mod("Delete", "Delete", 46, 0);
    assert_eq!(b.ids(), "main,status,qty,intro,save");
    // the preview is there
    b.wait_sel("#fd-preview [data-control=status]");
    assert_eq!(b.eval_str("String(document.documentElement.scrollWidth > window.innerWidth + 1)"), "false", "the page fits a phone");
    assert_eq!(deployments(&dev).num("latest").unwrap(), latest);
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}
