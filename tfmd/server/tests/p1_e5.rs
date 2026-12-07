// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1, names table E5 (and the build review's PB-3): a promoter who is not in admin mode may not do by promotion what needs
//! admin mode on the direct route.  The admin check judges the very operations the promotion applies; a refusal applies nothing.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use text::json::{self, Json};

const DB: &str = "/api/v1/dbs/main";

fn esc(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, s);
    o
}

fn deploy_file(c: &Client, text: &str) -> u64 {
    let r = c.post(&format!("{}/deployments", DB), &format!("{{\"programs\":{{}},\"files\":{{\"files/orders.file.json\":{}}}}}", esc(text)));
    assert_eq!(r.status, 201, "{}", r.text());
    r.json().num("version").unwrap()
}

fn catalog_text(c: &Client) -> String {
    c.get(&format!("{}/catalog", DB)).text()
}

#[test]
fn a_promotion_with_a_sealing_declaration_needs_admin_mode_and_applies_nothing_without_it() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    let v = deploy_file(&dev, r#"{"webmv":1,"description":"Orders","fields":[{"name":"note","type":"text"},{"name":"tax_id","type":"text","encrypted":true}]}"#);
    // a developer (a console session, not in admin mode) is refused, the operations listed
    let r = dev.promote_as_dev1("main", v);
    assert_denied(&r, "admin_mode", "a sealing promotion without admin mode");
    let ops = r.json().get("ops").cloned().expect("the refusal lists the operations");
    assert!(ops.to_text().contains("\"define_field\"") && ops.to_text().contains("tax_id"), "{}", r.text());
    assert!(!catalog_text(&dev).contains("orders"), "nothing was applied: {}", catalog_text(&dev));
    // an administrator in admin mode promotes it
    let admin = env.elevated("admin1");
    let r = admin.post(&format!("{}/deployments/{}/promote", DB, v), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(catalog_text(&dev).contains("orders"), "applied in admin mode");
}

#[test]
fn a_promotion_with_a_retype_needs_admin_mode_and_applies_nothing_without_it() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    let v1 = deploy_file(&dev, r#"{"webmv":1,"description":"Orders","fields":[{"name":"note","type":"text"},{"name":"qty","type":"integer"}]}"#);
    let r = dev.promote_as_dev1("main", v1);
    assert_eq!(r.status, 200, "plain declarations promote without admin mode: {}", r.text());
    let before = catalog_text(&dev);
    assert!(before.contains("\"integer\""), "{}", before);
    let v2 = deploy_file(&dev, r#"{"webmv":1,"description":"Orders","fields":[{"name":"note","type":"text"},{"name":"qty","type":"text"}]}"#);
    let r = dev.promote_as_dev1("main", v2);
    assert_denied(&r, "admin_mode", "a retype promotion without admin mode");
    assert!(r.text().contains("retype_field") && r.text().contains("qty"), "{}", r.text());
    assert_eq!(catalog_text(&dev), before, "nothing was applied");
    let admin = env.elevated("admin1");
    let r = admin.post(&format!("{}/deployments/{}/promote", DB, v2), "{}");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_ne!(catalog_text(&dev), before, "applied in admin mode");
}

#[test]
fn promoting_a_project_that_matches_the_catalog_is_never_refused_for_admin_mode() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    let text = r#"{"webmv":1,"description":"Orders","fields":[{"name":"note","type":"text"}]}"#;
    let v1 = deploy_file(&dev, text);
    assert_eq!(dev.promote_as_dev1("main", v1).status, 200);
    let v2 = deploy_file(&dev, text);
    let r = dev.promote_as_dev1("main", v2);
    assert_eq!(r.status, 200, "{}", r.text());
    let _: Json = r.json();
}
