// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P0 (names table profiles-p0-names.md, E1 and E3): a catalog change that makes a field encrypted, or that sets a
//! read audit on a file that exists with no description (an adopted one), needs admin mode, with the refusal `encrypt_fields`
//! already makes.  The three password and lock-out settings over HTTP: a short password is refused with the setting's number,
//! a generated one-time password is as long as the setting asks.

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;

const CHANGES: &str = "/api/v1/dbs/main/catalog/changes";

#[test]
fn p0_encrypting_forms_of_the_catalog_need_admin_mode() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    make_described(&dev, "ORD", &[("NAME", "text"), ("TAX", "text")]);
    // define_field with encrypted: true
    let define = r#"{"op":"define_field","file":"ORD","name":"SSN","pos":3,"type":"text","encrypted":true}"#;
    let r = dev.post(CHANGES, define);
    assert_denied(&r, "admin_mode", "define_field encrypted by a developer");
    assert_eq!(r.json().str("op"), Some("define_field"), "{}", r.text());
    assert_eq!(admin.post(CHANGES, define).status, 200);
    // encrypted: false by the developer is as before
    let plain = r#"{"op":"define_field","file":"ORD","name":"NOTE","pos":4,"type":"text","encrypted":false}"#;
    assert_eq!(dev.post(CHANGES, plain).status, 200);
    // alter_field with encrypted: true
    let alter = r#"{"op":"alter_field","file":"ORD","name":"TAX","encrypted":true}"#;
    assert_denied(&dev.post(CHANGES, alter), "admin_mode", "alter_field encrypted by a developer");
    assert_eq!(admin.post(CHANGES, alter).status, 200);
    // create_file with a non-empty encrypted list; an empty list is as before
    let create = r#"{"op":"create_file","file":"SEALED","encrypted":[1]}"#;
    assert_denied(&dev.post(CHANGES, create), "admin_mode", "create_file with encrypted by a developer");
    assert_eq!(dev.post(CHANGES, r#"{"op":"create_file","file":"OPEN","encrypted":[]}"#).status, 200);
    assert_eq!(admin.post(CHANGES, create).status, 200);
    // an administrator who has not entered admin mode gets the same refusal
    let mut plain_admin = env.client();
    plain_admin.sign_in_fully_at("admin1", 1);
    assert_denied(&plain_admin.post(CHANGES, r#"{"op":"create_file","file":"SEALED2","encrypted":[1]}"#), "admin_mode", "an administrator outside admin mode");
}

#[test]
fn p0_create_file_with_sensitive_on_an_adopted_file_needs_admin_mode() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    // a file that exists with records and no description, as `wmv conv --into` leaves it
    let dbh = env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap();
    for (name, ks) in [("ADOPTED1", 61u32), ("ADOPTED2", 62)] {
        let mut s = dbh.db.session();
        s.write(store::ks::FILES, name.as_bytes(), &catalog::filerec::bare(name, ks)).unwrap();
        s.write(ks, b"r1", "Ann".as_bytes()).unwrap();
    }
    // sensitive (true or false) on the adopted file: admin mode
    for (file, flag) in [("ADOPTED1", "true"), ("ADOPTED2", "false")] {
        let body = format!(r#"{{"op":"create_file","file":"{}","sensitive":{}}}"#, file, flag);
        let r = dev.post(CHANGES, &body);
        assert_denied(&r, "admin_mode", &body);
    }
    // adopted with no `sensitive` word: as before
    assert_eq!(dev.post(CHANGES, r#"{"op":"create_file","file":"ADOPTED1","description":"people"}"#).status, 200);
    // in admin mode the flag is applied
    assert_eq!(admin.post(CHANGES, r#"{"op":"create_file","file":"ADOPTED2","sensitive":true}"#).status, 200);
    // a brand-new file: sensitive stays as it is for a developer
    assert_eq!(dev.post(CHANGES, r#"{"op":"create_file","file":"BRANDNEW","sensitive":true}"#).status, 200);
}

#[test]
fn p0_the_password_setting_reaches_the_api_and_the_generated_password() {
    let env = Env::new();
    let admin = env.elevated("admin1");
    // delivered: 12
    let r = admin.post("/api/v1/system/users", r#"{"name":"short1","password":"elevenchars"}"#);
    assert_eq!((r.status, r.code()), (422, "user.invalid".to_string()), "{}", r.text());
    assert!(r.text().contains("at least 12 characters"), "{}", r.text());
    assert_eq!(admin.post("/api/v1/system/users", r#"{"name":"ok12","password":"twelve-chars"}"#).status, 201);
    env.sys().set_system_setting("password_min_length", "40", "test", "local").unwrap();
    let r = admin.post("/api/v1/system/users", r#"{"name":"gen40"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let pw = r.json().str("one_time_password").unwrap().to_string();
    assert!(pw.chars().count() >= 40, "{}", pw.len());
    let mut c = env.client();
    assert_eq!(c.sign_in("gen40", &pw).status, 200);
}
