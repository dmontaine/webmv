// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! LC-A through the server: `GET /api/v1/locales` (rows L2, clarification 8), the system setting `formats.locale` (L4, L4a,
//! clarification 10): refused with `settings.invalid` naming the tag, an accepted change answered with the warning, kept in its
//! canonical form, and followed at once by what programs format in.

mod common;

use auth::jx::Get;
use common::*;
use text::json::Json;

fn locales_of(j: &Json) -> Vec<(String, Option<String>)> {
    let Some(Json::Arr(items)) = j.get("locales") else { panic!("no locales in {}", j.to_text()) };
    items.iter().map(|i| (i.str("tag").unwrap().to_string(), i.str("currency").map(|s| s.to_string()))).collect()
}

#[test]
fn the_locales_are_listed_for_anyone_signed_in() {
    let env = Env::new();
    let admin = env.elevated("admin1");
    let r = admin.get("/api/v1/locales");
    assert_eq!(r.status, 200, "{}", r.text());
    let l = locales_of(&r.json());
    assert!(l.len() > 400, "{} locales", l.len());
    let cur = |t: &str| l.iter().find(|(x, _)| x == t).unwrap_or_else(|| panic!("{t} is not listed")).1.clone();
    // clarification 8: the available locales AND the default-content tags
    assert_eq!(cur("en"), Some("USD".to_string()));
    assert_eq!(cur("en-US"), Some("USD".to_string()));
    assert_eq!(cur("de-CH"), Some("CHF".to_string()));
    assert_eq!(cur("es-419"), None, "a region with no currency is null");
    assert!(r.json().get("locales").is_some());
    // every entry has a name
    let Some(Json::Arr(items)) = r.json().get("locales").cloned() else { unreachable!() };
    assert!(items.iter().all(|i| i.str("name").is_some_and(|n| !n.is_empty())));
    // not for the anonymous
    assert_eq!(env.client().get("/api/v1/locales").status, 401);
}

#[test]
fn formats_locale_is_refused_warned_and_followed() {
    let env = Env::new();
    let admin = env.elevated("admin1");
    // delivered en-US
    assert_eq!(admin.get("/api/v1/system/settings").json().str("formats.locale"), Some("en-US"));
    // refused: 422 settings.invalid, naming the tag and the nearest
    for bad in ["en_US", "qx", "en-QQ", "en-US-u-nu-thai"] {
        let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(&format!(r#"{{"formats.locale":"{bad}"}}"#)));
        assert_eq!((r.status, r.code()), (422, "settings.invalid".to_string()), "{bad}: {}", r.text());
        assert!(r.text().contains("formats.locale"), "{}", r.text());
    }
    assert_eq!(admin.get("/api/v1/system/settings").json().str("formats.locale"), Some("en-US"), "nothing was changed");
    // accepted: kept canonical, answered with the warning, and followed at once
    let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"formats.locale":"de-ch"}"#));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.str("formats.locale"), Some("de-CH"));
    let Some(Json::Arr(w)) = j.get("warnings") else { panic!("no warnings in {}", r.text()) };
    assert!(w.iter().any(|x| x.str("code") == Some("formats.locale_changes_programs") && x.str("detail").is_some()), "{}", r.text());
    assert_eq!(locales::default_tag(), "de-CH");
    // the same value again is no change and no warning
    let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"formats.locale":"de-CH"}"#));
    assert_eq!(r.status, 200);
    assert!(r.json().get("warnings").is_none(), "{}", r.text());
    // back to the delivered value (the process-wide default is shared by the tests of this binary)
    let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"formats.locale":"en-US"}"#));
    assert_eq!(r.status, 200);
    assert_eq!(locales::default_tag(), "en-US");
}
