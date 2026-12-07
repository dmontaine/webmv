// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1, the build review's fixes over HTTP: R1's health line (PB-5) and R8's session times following the settings (PB-2).

mod common;

use auth::jx::Get;
use common::*;
use text::json::Json;

fn put_profile(env: &Env, bytes: &[u8]) {
    let mut b = store::Batch::new();
    b.put(store::ks::SYS_SETTINGS, settings::PROFILE_KEY, bytes);
    env.sys().database().commit(b, &[]).unwrap();
}

fn codes(c: &Client) -> Vec<String> {
    let r = c.get("/api/v1/system/health");
    assert_eq!(r.status, 200, "{}", r.text());
    match r.json().get("items") {
        Some(Json::Arr(a)) => a.iter().filter_map(|i| i.str("code").map(str::to_string)).collect(),
        _ => panic!("no items: {}", r.text()),
    }
}

#[test]
fn a_damaged_profile_record_is_a_health_line_with_the_words_of_r1_and_a_good_one_is_not() {
    let env = Env::new();
    let admin = env.elevated("admin1");
    assert!(!codes(&admin).contains(&"profile.damaged".to_string()));
    put_profile(&env, br#"{"tfmd":"profile/1","profile":"paranoid","set_by_uid":0,"at":1}"#);
    let r = admin.get("/api/v1/system/health");
    assert!(codes(&admin).contains(&"profile.damaged".to_string()), "{}", r.text());
    assert!(r.text().contains("the profile record is damaged (or names an unknown profile): read as regulated"), "{}", r.text());
    // and the profile route says so too
    assert_eq!(admin.get("/api/v1/system/profile").json().boolean("damaged"), Some(true));
}

#[test]
fn the_session_registry_follows_a_changed_setting_after_the_refresh() {
    // R8: the live limit of a session is the setting's effective value
    let env = Env::new();
    let api = env.server.as_ref().unwrap().api();
    assert_eq!(api.sessions.absolute_ms(), 43_200_000, "the delivered absolute time");
    env.sys().set_system_setting("session_absolute_seconds", "7200", "test", "local").unwrap();
    api.refresh_capacity();
    assert_eq!(api.sessions.absolute_ms(), 7_200_000, "a changed setting changes the live limit");
    env.sys().reset_system_setting("session_absolute_seconds", "test", "local").unwrap();
    api.refresh_capacity();
    assert_eq!(api.sessions.absolute_ms(), 43_200_000, "following the profile again");
}
