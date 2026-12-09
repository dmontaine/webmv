// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The console in a real browser: headless Chrome driven over the DevTools protocol (through a
//! pipe, no extra tooling), against a real server on a loopback port. The tests skip, saying so,
//! when no Chrome / Chromium is installed.

mod common;

use auth::jx::Get;
use auth::{Grant, Level};
use common::*;
use common::browser::{chrome_path, Browser};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use text::json;

fn totp_for(secret_b32: &str) -> String {
    let secret = auth::totp::base32_decode(secret_b32).unwrap();
    format!("{:06}", auth::totp::totp(&secret, http::timefmt::now_ms() / 1000, 6))
}

fn setup() -> Option<(Env, Browser, String)> {
    let Some(chrome) = chrome_path() else {
        eprintln!("SKIPPED: no Chrome or Chromium is installed, so the console was not driven in a browser");
        return None;
    };
    let env = Env::with(Opts { cfg: Box::new(|c| c.port = Some(0)), ..Opts::default() });
    env.sys().add_user("newbie", "", "temporary-secret", false, true, "test").unwrap();
    env.sys().set_grant("newbie", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    // A new admin: the admin role and developer of main; the second factor and the admin password
    // are set in the page at the first sign-in.
    env.sys().add_user("newadmin", "", PW, true, false, "test").unwrap();
    env.sys().set_grant("newadmin", "main", Some(Grant::new(Level::Developer)), "test").unwrap();
    let url = format!("http://localhost:{}/", env.server.as_ref().unwrap().tcp_addr().unwrap().port());
    let b = Browser::launch(chrome);
    Some((env, b, url))
}

fn sign_in_ui(b: &mut Browser, name: &str, pw: &str) {
    b.wait_sel("#signin-name");
    b.set("#signin-name", name);
    b.set("#signin-password", pw);
    b.click("button[type=submit]");
}

#[test]
fn a_person_signs_in_changes_the_password_browses_edits_with_a_conflict_and_deletes() {
    let Some((env, mut b, url)) = setup() else { return };
    b.navigate(&url);
    // The sign-in page: focus is in the first field; the keyboard alone signs in.
    b.wait_sel("#signin-name");
    assert_eq!(b.eval_str("document.activeElement.id"), "signin-name");
    b.set("#signin-name", "newbie");
    b.set("#signin-password", "temporary-secret");
    b.eval("document.getElementById('signin-password').focus(); true");
    b.press("Enter", "Enter", 13, "\r");
    // First sign-in: a new password is required before anything else.
    b.wait_sel("#pw-current");
    assert!(b.text("main").contains("Choose a new password"));
    b.set("#pw-current", "temporary-secret");
    b.set("#pw-new", "my-own-long-password");
    b.set("#pw-new2", "something-different");
    b.click("button[type=submit]");
    b.wait_sel("#form-message .error");
    assert!(b.text("#form-message").contains("differ"));
    b.set("#pw-new2", "my-own-long-password");
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the databases page");
    assert!(b.text("main").contains("main"), "{}", b.text("main"));
    // A file, then a record created in the form.
    b.click("a.card-link");
    b.wait_sel("#new-file-name");
    b.set("#new-file-name", "notes");
    b.click("form.card button[type=submit]");
    b.wait_for("[...document.querySelectorAll('main td a')].some(a => a.textContent === 'notes')", "the new file in the list");
    b.click_text("notes");
    b.wait_sel("#new-record");
    b.click("#new-record");
    b.wait_sel("#record-id");
    b.set("#record-id", "r1");
    b.set("textarea[aria-label='Field 1 value 1 subvalue 1']", "hello");
    b.click("#add-field");
    b.set("textarea[aria-label='Field 2 value 1 subvalue 1']", "second");
    b.click("#save");
    b.wait_for("location.hash.endsWith('/r/r1')", "the editor of the new record");
    b.wait_sel("#etag");
    let api = env.token_client("dev1", Level::Developer);
    // (a file made in the page has no described fields yet: its records are read and written in the raw view, a developer's)
    let r = api.get(&format!("{}/notes/records/r1?view=raw", RECS));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("fields"), Some(&json::parse("[[[\"hello\"]],[[\"second\"]]]").unwrap()), "{}", r.text());
    // Someone else changes the record; saving now shows the conflict with their version.
    let theirs_etag = r.header("etag").unwrap().to_string();
    let r2 = api.put(&format!("{}/notes/records/r1?view=raw", RECS), &[("If-Match", &theirs_etag)], &rec(&[&["hello"], &["theirs"]]));
    assert_eq!(r2.status, 200);
    b.set("textarea[aria-label='Field 1 value 1 subvalue 1']", "mine");
    b.click("#save");
    b.wait_sel("#conflict-title");
    assert!(b.text("#their-version").contains("theirs"));
    assert!(b.text("#conflict").contains("Fields that differ: 1, 2"), "{}", b.text("#conflict"));
    // Choice 1: take theirs - the editor now shows their value and saves cleanly.
    b.click("#take-theirs");
    b.wait_for("document.querySelector(\"textarea[aria-label='Field 2 value 1 subvalue 1']\")?.value === 'theirs'", "their version in the editor");
    b.set("textarea[aria-label='Field 1 value 1 subvalue 1']", "after theirs");
    b.click("#save");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "a clean save");
    // A second conflict; choice 2: keep mine and overwrite.
    let cur = api.get(&format!("{}/notes/records/r1?view=raw", RECS)).header("etag").unwrap().to_string();
    assert_eq!(api.put(&format!("{}/notes/records/r1?view=raw", RECS), &[("If-Match", &cur)], &rec(&[&["third party"]])).status, 200);
    b.set("textarea[aria-label='Field 1 value 1 subvalue 1']", "mine wins");
    b.click("#save");
    b.wait_sel("#keep-mine");
    b.click("#keep-mine");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "the overwrite");
    let r = api.get(&format!("{}/notes/records/r1?view=raw", RECS));
    assert!(r.text().contains("mine wins") && !r.text().contains("third party"), "{}", r.text());
    // The JSON view: invalid text is refused, valid text applied and saved.
    b.click("#mode-json");
    b.wait_sel("#json-text");
    b.set("#json-text", "[[[\"a\"");
    b.click("#apply-json");
    b.wait_for("document.querySelector('#status .error')", "the JSON error");
    b.set("#json-text", "[[[\"x\",\"y\"],[\"z\"]],[[\"w\"]]]");
    b.click("#apply-json");
    b.click("#mode-form");
    b.click("#save");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "the JSON edit saved");
    assert_eq!(api.get(&format!("{}/notes/records/r1?view=raw", RECS)).json().get("fields"), Some(&json::parse("[[[\"x\",\"y\"],[\"z\"]],[[\"w\"]]]").unwrap()));
    // Id search and paging in the browser.
    for id in ["apple", "apricot", "banana"] {
        assert_eq!(api.put(&format!("{}/notes/records/{}?view=raw", RECS, id), &[("If-None-Match", "*")], &rec(&[&[id]])).status, 201);
    }
    b.goto("#/db/main/f/notes");
    b.wait_sel("#search-prefix");
    b.set("#search-prefix", "ap");
    b.eval("T.submit('[role=search]')");
    b.wait_for("[...document.querySelectorAll('main tbody tr')].length === 2", "two matches");
    assert!(b.text("main tbody").contains("apple") && b.text("main tbody").contains("apricot") && !b.text("main tbody").contains("banana"));
    // Delete, with the confirmation.
    b.goto("#/db/main/f/notes/r/r1");
    b.wait_sel("#delete");
    b.click("#delete");
    b.click("#confirm-delete");
    b.wait_for("location.hash === '#/db/main/f/notes'", "the list after delete");
    assert_eq!(api.get(&format!("{}/notes/records/r1?view=raw", RECS)).status, 404);
    // Sign out returns to the sign-in page, and the session is really gone.
    b.click("#signout");
    b.wait_sel("#signin-name");
    assert_eq!(api.get("/api/v1/dbs").status, 200);
    let cookie_check = b.eval_str("fetch('/api/v1/dbs').then(r => String(r.status))");
    assert_eq!(cookie_check, "401");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn enrolment_shows_a_valid_qr_code_and_an_admin_uses_audit_users_and_tokens() {
    let Some((env, mut b, url)) = setup() else { return };
    let api = env.token_client("dev1", Level::Developer);
    make_described(&api, "docs", &[("TITLE", "text")]);
    assert_eq!(api.put(&format!("{}/docs/records/d1", RECS), &[("If-None-Match", "*")], &recn(&[("TITLE", "one")])).status, 201);
    b.navigate(&url);
    sign_in_ui(&mut b, "newadmin", PW);
    // An admin needs a second factor: set it up in the page.
    b.wait_sel("#enrol-start");
    b.click("#enrol-start");
    b.wait_sel("#enrol-secret");
    let secret = b.text("#enrol-secret");
    let uri = b.text("#enrol-uri");
    assert!(uri.starts_with("otpauth://totp/WebMV:newadmin?secret=") && uri.contains(&secret), "{}", uri);
    assert_eq!(b.eval_str("document.querySelectorAll('svg.qr path').length + ':' + (document.querySelector('svg.qr path').getAttribute('d').length > 100)"), "1:true");
    // The QR code must be a real one: compare the page's matrix with an independent encoder.
    let rows = b.eval_str("import('/console/qr.js').then(m => JSON.stringify({text: document.getElementById('enrol-uri').textContent, rows: m.encode(document.getElementById('enrol-uri').textContent).map(r => r.map(v => v ? '1' : '0').join(''))}))");
    let oracle = project_root().join("tests/qr_oracle.py");
    let mut py = Command::new("python3").arg("-I").arg(&oracle).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    py.stdin.take().unwrap().write_all(rows.as_bytes()).unwrap();
    let out = py.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    match out.status.code() {
        Some(0) => eprintln!("QR code matches the qrcode package: {}", said.trim()),
        Some(2) => eprintln!("QR oracle unavailable: {}", said.trim()),
        _ => panic!("the QR code differs from the qrcode package's: {}", said),
    }
    // A wrong code is refused; the right one signs in.
    b.set("#enrol-code", "000000");
    b.click("#enrol form button[type=submit]");
    b.wait_sel("#form-message .error");
    b.set("#enrol-code", &totp_for(&secret));
    b.click("#enrol form button[type=submit]");
    // The last step of the first sign-in: the admin password, which must differ from the sign-in one.
    b.wait_sel("#ap-password");
    assert!(b.text("main").contains("Choose your admin password") && b.text("ol.steps").contains("authenticator"), "{}", b.text("main"));
    assert_eq!(b.eval_str("document.querySelector('ol.steps [aria-current=step]').textContent"), "Choose your admin password");
    assert!(env.sys().user("newadmin").unwrap().unwrap().totp.is_some());
    b.set("#ap-password", PW);
    b.set("#ap-new", PW);
    b.set("#ap-new2", PW);
    b.click("button[type=submit]");
    b.wait_sel("#form-message .error");
    assert!(b.text("#form-message").contains("differ"), "{}", b.text("#form-message"));
    b.set("#ap-new", ADMIN_PW);
    b.set("#ap-new2", ADMIN_PW);
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the databases page after the admin password");
    assert!(env.sys().user("newadmin").unwrap().unwrap().admin_hash.is_some());
    // The person's role is shown; administration is greyed, with the plain reason, until admin mode is entered.
    assert_eq!(b.text("#role"), "admin");
    assert!(b.text("#mode").contains("your own rights"), "{}", b.text("#mode"));
    assert_eq!(b.eval_str("[...document.querySelectorAll('#bar nav a.disabled')].map(a => a.textContent).join()"), "People,Roles,Activity,System");
    b.goto("#/users");
    b.wait_sel("#admin-locked");
    assert!(b.text("#admin-locked").contains("admin mode"), "{}", b.text("#admin-locked"));
    // A wrong admin password or code is refused in the page and nothing is entered.
    b.set("#elevate-password", "not-the-admin-password");
    b.set("#elevate-code", &totp_for(&secret));
    b.click("#elevate-go");
    b.wait_for("document.querySelector('#elevate-message .error')", "the refusal");
    assert!(b.text("#elevate-message").contains("auth.elevation_invalid"), "{}", b.text("#elevate-message"));
    assert!(b.text("#mode").contains("your own rights"));
    // The right ones enter admin mode: the page draws, the bar shows the time left and the way out.
    b.set("#elevate-password", ADMIN_PW);
    b.set("#elevate-code", &totp_for(&secret));
    b.eval("document.getElementById('elevate-password').focus(); true");
    b.press("Enter", "Enter", 13, "\r");
    b.wait_sel("#users-table");
    assert!(b.text("#mode").contains("Admin mode") && b.text("#mode").contains("left"), "{}", b.text("#mode"));
    assert!(b.text("#admin-left").contains(':'), "{}", b.text("#admin-left"));
    assert_eq!(b.eval_str("String(document.querySelectorAll('#bar nav a.disabled').length)"), "0");
    // The audit viewer, with a filter.
    b.goto("#/db/main/audit");
    b.wait_sel("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0", "audit rows");
    let all_rows = b.eval_str("String(document.querySelectorAll('#audit-table tbody tr').length)");
    b.set("#audit-user", "dev1");
    b.set("#audit-file", "docs");
    b.click("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0 && [...document.querySelectorAll('#audit-table tbody tr')].every(r => r.children[2].textContent.includes('(dev1)'))", "rows of dev1 only");
    assert_eq!(b.eval_str("[...document.querySelectorAll('#audit-table tbody tr')].map(r => r.children[5].textContent + '/' + r.children[6].textContent).join()"), "docs/d1");
    assert!(all_rows.parse::<usize>().unwrap() > 1);
    // Users: the grant form gives a person a role in a database.
    b.goto("#/users");
    b.wait_sel("#users-table");
    assert!(b.text("#users-table").contains("user1") && b.text("#users-table").contains("admin1"));
    b.set("#grant-user", "nobody");
    b.set("#grant-role", "user");
    b.set("#grant-files", "docs: read");
    b.click("#grant-save");
    b.wait_for("document.querySelector('#user-result .ok')", "the grant saved");
    let g = env.sys().user("nobody").unwrap().unwrap().grants["main"].clone();
    assert_eq!(g.own_level(), Level::User);
    assert_eq!(g.files["docs"], auth::Rights::of(&[auth::Right::Read]));
    // Settings: users may read raw records - off as delivered, changed here (and audited).
    b.goto("#/settings");
    b.wait_sel("#raw-main");
    assert_eq!(b.eval_str("String(document.querySelector('#raw-main').checked)"), "false");
    b.click("#raw-main");
    b.click("[data-db=main] [data-action=save-db-settings]");
    b.wait_for("document.querySelector('#settings-result .ok')", "the setting saved");
    assert!(env.sys().users_read_raw("main"));
    // A token: created in the page, shown once, and it works.
    // (Token access is closed as delivered: an administrator turns on the person's flag and the database's switch first.)
    env.api_on("newadmin", "main");
    b.goto("#/tokens");
    b.wait_sel("#token-form");
    b.set("#token-name", "from the console");
    b.set("#token-role", "developer");
    b.click("#create-token");
    b.wait_sel("#new-token");
    let token = b.text("#new-token");
    assert!(token.starts_with("wmv_"));
    let mut t = env.client();
    t.bearer = Some(token);
    assert_eq!(t.get("/api/v1/dbs/main/files").status, 200);
    b.click("#tokens-table [data-action=revoke]");
    b.wait_for("[...document.querySelectorAll('#tokens-table td')].some(td => td.textContent === 'revoked')", "the token revoked");
    assert_eq!(t.get("/api/v1/dbs/main/files").status, 401);
    // Leaving admin mode: the bar says so, and the administration pages are out of reach again.
    b.click("#leave-admin");
    b.wait_sel("#enter-admin");
    assert!(b.text("#mode").contains("your own rights"), "{}", b.text("#mode"));
    b.goto("#/users");
    b.wait_sel("#admin-locked");
    assert!(!b.text("main").contains("Create user"));
    // Sign out; an admin who has no role in any database (a second factor from the seeded secret)
    // enters admin mode from the bar and manages users.
    b.click("#signout");
    b.wait_sel("#signin-name");
    sign_in_ui(&mut b, "admin2", PW);
    b.wait_sel("#totp-code");
    b.set("#totp-code", &code_now("admin2"));
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the admin signed in");
    assert!(b.text("main").contains("no access to any database"), "{}", b.text("main"));
    b.click("#enter-admin");
    b.wait_sel("#elevate-form");
    b.set("#elevate-password", ADMIN_PW);
    b.set("#elevate-code", &code_now("admin2"));
    // The keyboard alone enters admin mode: Enter in a field of the form submits it (the test that checks it is enrolment_shows_a_valid_qr_code_and_an_admin_uses_audit_users_and_tokens).
    b.eval("document.getElementById('elevate-code').focus(); true");
    b.press("Enter", "Enter", 13, "\r");
    b.wait_for("location.hash === '#/'", "back to the databases");
    b.wait_sel("#leave-admin");
    b.goto("#/users");
    b.wait_sel("#user-form");
    b.set("#new-user-name", "dora");
    b.click("#create-user");
    b.wait_sel("#one-time");
    let one_time = b.text("#one-time");
    assert!(env.client().sign_in("dora", &one_time).json().str("state") == Some("password_change"));
    b.wait_sel("tr[data-user=dora] [data-action=remove]");
    b.click("tr[data-user=dora] [data-action=remove]");
    b.click("#confirm-remove");
    b.wait_for("document.querySelector('tr[data-user=dora] td:nth-child(3)')?.textContent === 'removed'", "dora removed");
    b.goto("#/audit");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0", "system audit rows");
    // What the admin did in admin mode is under their name, filterable by it.
    b.set("#audit-user", "admin2");
    b.click("#audit-search");
    b.wait_for("document.querySelectorAll('#audit-table tbody tr').length > 0 && [...document.querySelectorAll('#audit-table tbody tr')].every(r => r.children[2].textContent.startsWith('admin2'))", "rows of admin2 only");
    assert!(b.text("#audit-table").contains("dora") && b.text("#audit-table").contains("elevated"), "{}", b.text("#audit-table"));
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

#[test]
fn a_described_file_is_edited_by_field_name_saved_as_a_patch_and_a_conflict_offers_both_versions() {
    let Some((env, mut b, url)) = setup() else { return };
    let api = env.token_client("dev1", Level::Developer);
    make_described(&api, "memo", &[("TITLE", "text"), ("BODY", "text")]);
    assert_eq!(api.put(&format!("{}/memo/records/m1", RECS), &[("If-None-Match", "*")], &recn(&[("TITLE", "first"), ("BODY", "b0")])).status, 201);
    b.navigate(&url);
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    // The editor shows the fields under their names, not positions.
    b.goto("#/db/main/f/memo/r/m1");
    b.wait_sel("#save");
    b.wait_sel("textarea[aria-label='TITLE']");
    assert_eq!(b.eval_str("document.querySelector(\"textarea[aria-label='BODY']\").value"), "b0");
    assert_eq!(b.eval_str("String(!!document.querySelector('#raw-note'))"), "false", "a described file is not shown in the raw form");
    // Someone else changes BODY; this person changes TITLE and saves: the answer is a conflict with their version.
    let etag = api.get(&format!("{}/memo/records/m1", RECS)).header("etag").unwrap().to_string();
    let r = api.patch(&format!("{}/memo/records/m1", RECS), &[("If-Match", &etag)], &recn(&[("BODY", "theirs")]));
    assert_eq!(r.status, 200, "{}", r.text());
    b.set("textarea[aria-label='TITLE']", "mine");
    b.click("#save");
    b.wait_sel("#conflict-title");
    assert!(b.text("#their-version").contains("theirs"), "{}", b.text("#their-version"));
    assert!(b.text("#conflict").contains("BODY") && b.text("#conflict").contains("TITLE"), "{}", b.text("#conflict"));
    // Use their version: the editor now shows their BODY, and a change of TITLE alone is a PATCH that leaves BODY as it is.
    b.click("#take-theirs");
    b.wait_for("document.querySelector(\"textarea[aria-label='BODY']\")?.value === 'theirs'", "their version in the editor");
    b.set("textarea[aria-label='TITLE']", "mine");
    b.click("#save");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "a clean save after taking theirs");
    let now = api.get(&format!("{}/memo/records/m1", RECS)).json();
    assert_eq!(now.get("fields").unwrap().str("TITLE"), Some("mine"), "{}", now.to_text());
    assert_eq!(now.get("fields").unwrap().str("BODY"), Some("theirs"), "{}", now.to_text());
    // A second conflict: "Keep mine and overwrite" puts the person's whole version over theirs.
    let etag = now.str("etag").unwrap().to_string();
    assert_eq!(api.patch(&format!("{}/memo/records/m1", RECS), &[("If-Match", &etag)], &recn(&[("BODY", "third party")])).status, 200);
    b.set("textarea[aria-label='TITLE']", "mine wins");
    b.click("#save");
    b.wait_sel("#keep-mine");
    b.click("#keep-mine");
    b.wait_for("document.querySelector('#status')?.textContent.includes('Saved')", "the overwrite");
    let now = api.get(&format!("{}/memo/records/m1", RECS)).json();
    assert_eq!(now.get("fields").unwrap().str("TITLE"), Some("mine wins"), "{}", now.to_text());
    // A new record: the id and the named fields, created with the next save; the page goes to its editor.
    b.goto("#/db/main/f/memo/new");
    b.wait_sel("#record-id");
    b.set("#record-id", "m2");
    b.set("textarea[aria-label='TITLE']", "second");
    b.click("#save");
    b.wait_for("location.hash.endsWith('/r/m2')", "the editor of the new record");
    let m2 = api.get(&format!("{}/memo/records/m2", RECS)).json();
    assert_eq!(m2.get("fields").unwrap().str("TITLE"), Some("second"), "{}", m2.to_text());
    assert_eq!(m2.get("fields").unwrap().str("BODY"), Some(""), "{}", m2.to_text());
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[test]
fn the_console_is_usable_at_phone_width_in_light_and_dark_and_by_keyboard() {
    let Some((env, mut b, url)) = setup() else { return };
    let api = env.token_client("dev1", Level::Developer);
    make_described(&api, "f", &[("A", "text")]);
    for i in 0..30 {
        let r = api.put(&format!("{}/f/records/id-{:02}", RECS, i), &[("If-None-Match", "*")], &recn(&[("A", "a fairly long first field value that must not break the layout of a narrow screen")]));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    b.call("Emulation.setDeviceMetricsOverride", "{\"width\":375,\"height\":700,\"deviceScaleFactor\":2,\"mobile\":true}", true);
    b.navigate(&url);
    // Every page fits the width (no sideways scrolling of the page itself) and every control has a name.
    let checks = r#"(() => {
      const wide = document.documentElement.scrollWidth > window.innerWidth + 1;
      const unnamed = [...document.querySelectorAll('input, select, textarea')].filter(e => e.type !== 'hidden' && !(e.labels && e.labels.length) && !e.getAttribute('aria-label')).map(e => e.outerHTML.slice(0, 80));
      const unnamedBtn = [...document.querySelectorAll('button, a')].filter(e => !e.textContent.trim() && !e.getAttribute('aria-label')).length;
      const tiny = [...document.querySelectorAll('button, input, select, textarea, .button')].filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 30 && !e.classList.contains('small')).length;
      return JSON.stringify({wide, unnamed, unnamedBtn, tiny, h1: document.querySelector('h1')?.textContent});
    })()"#;
    let check = |b: &mut Browser, what: &str| {
        let r = json::parse(&b.eval_str(checks)).unwrap();
        assert_eq!(r.boolean("wide"), Some(false), "{} scrolls sideways: {}", what, r.to_text());
        assert_eq!(r.arr("unnamed").map(|a| a.len()), Some(0), "{} has controls without a label: {}", what, r.to_text());
        assert_eq!(r.num("unnamedBtn"), Some(0), "{} has a nameless button or link", what);
        assert_eq!(r.num("tiny"), Some(0), "{} has controls too small to touch: {}", what, r.to_text());
    };
    b.wait_sel("#signin-name");
    check(&mut b, "sign-in");
    sign_in_ui(&mut b, "dev1", PW);
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "databases");
    check(&mut b, "databases");
    for (hash, ready, what) in [
        ("#/db/main", "#new-file-name", "files"),
        ("#/db/main/f/f", "#new-record", "records"),
        ("#/db/main/f/f/r/id-01", "#save", "the editor"),
        ("#/db/main/f/f/new", "#record-id", "a new record"),
        ("#/tokens", "#token-form", "tokens"),
    ] {
        b.goto(hash);
        b.wait_sel(ready);
        check(&mut b, what);
    }
    // Keyboard: the skip link and the tab order reach the record's controls in order, and the
    // focus ring is visible (an outline style is set on :focus-visible).
    b.goto("#/db/main/f/f/r/id-01");
    b.wait_sel("#save");
    let focusable = b.eval_str("String([...document.querySelectorAll('main a, main button, main input, main textarea')].filter(e => !e.disabled && e.tabIndex >= 0).length)");
    assert!(focusable.parse::<usize>().unwrap() >= 5, "{}", focusable);
    assert_eq!(b.eval_str("String([...document.querySelectorAll('[onclick], [role=button]:not(button)')].length)"), "0");
    b.eval("document.getElementById('save').focus(); true");
    assert_eq!(b.eval_str("(() => { const s = getComputedStyle(document.getElementById('save')); return s.outlineStyle + ' ' + (parseFloat(s.outlineWidth) >= 2); })()"), "solid true");
    // Light and dark follow the system's setting.
    b.call("Emulation.setEmulatedMedia", "{\"features\":[{\"name\":\"prefers-color-scheme\",\"value\":\"light\"}]}", true);
    let light = b.eval_str("getComputedStyle(document.body).backgroundColor");
    b.call("Emulation.setEmulatedMedia", "{\"features\":[{\"name\":\"prefers-color-scheme\",\"value\":\"dark\"}]}", true);
    let dark = b.eval_str("getComputedStyle(document.body).backgroundColor");
    assert_ne!(light, dark);
    assert_eq!(light, "rgb(246, 247, 249)");
    // The admin-mode form and the administration pages fit a phone as well.
    b.click("#signout");
    b.wait_sel("#signin-name");
    sign_in_ui(&mut b, "admin1", PW);
    b.wait_sel("#totp-code");
    b.set("#totp-code", &code_now("admin1"));
    b.click("button[type=submit]");
    b.wait_for("document.querySelector('main h1')?.textContent === 'Databases'", "the admin signed in");
    check(&mut b, "databases of an admin");
    b.goto("#/users");
    b.wait_sel("#elevate-form");
    check(&mut b, "the page that asks for admin mode");
    b.set("#elevate-password", ADMIN_PW);
    b.set("#elevate-code", &code_now("admin1"));
    b.click("#elevate-go");
    b.wait_sel("#users-table");
    check(&mut b, "users");
    for (hash, ready, what) in [("#/settings", "#window-form", "settings"), ("#/audit", "#audit-table", "the system audit"), ("#/tokens", "#token-form", "tokens of an admin")] {
        b.goto(hash);
        b.wait_sel(ready);
        check(&mut b, what);
    }
    // A reload keeps the session (the cookie), and the router shows the same page again.
    b.navigate(&format!("{}#/db/main/f/f", url));
    b.wait_sel("#new-record");
    let bad = b.problems();
    assert!(bad.is_empty(), "the page reported problems: {:?}", bad);
}
