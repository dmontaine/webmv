// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The settings registry (`settings-design.md`): the table is whole and agrees with itself; a name that
//! is not in it is refused with the nearest; a value that does not parse or lies outside its range is
//! refused, never made a default; the delivered value removes an override; the records, the
//! `settings/1` document and the old keys of storage format 1 read as they are meant to.

use settings::export::{self, Export};
use settings::legacy::{self, Key};
use settings::state::{self, CatalogState, Lock, LockKind};
use settings::*;
use text::json::Json;

fn def(name: &str) -> &'static Def {
    find(name).unwrap_or_else(|| panic!("{} is not in the registry", name))
}

#[test]
fn the_table_is_whole_and_agrees_with_itself() {
    let mut seen = std::collections::BTreeSet::new();
    for d in ALL {
        assert!(seen.insert(d.name), "{} is in the table twice", d.name);
        // lower-case letters, digits and `_`; a dot only in the namespaces a names table gives: `formats.` (the locale, LC-A), `programs.`, and
        // `rights.` (`rights.second_person`, authz-b2 B2-12)
        assert!(d.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || (c == '.' && (d.name.starts_with("formats.") || d.name.starts_with("programs.") || d.name.starts_with("rights.")))), "{}", d.name);
        assert!(d.meaning.ends_with('.') && d.meaning.len() > 20, "{} has a one-line meaning", d.name);
        // the delivered value is a value the setting accepts, and is what `is_default` says
        let v = d.default_value();
        assert_eq!(d.parse(&v.to_text()).as_ref(), Ok(&v), "{}: the delivered value must parse as itself", d.name);
        assert!(d.is_default(&v), "{}", d.name);
        // the tighter direction fits the type
        let fits = match (d.tighter, d.ty) {
            (Tighter::Lower | Tighter::Higher, Ty::Seconds { .. } | Ty::Count { .. } | Ty::Bytes { .. }) => true,
            (Tighter::Off | Tighter::On, Ty::Bool) => true,
            (Tighter::Empty, Ty::Text { .. }) => true,
            (Tighter::Later, Ty::Choice(_)) => true,
            (Tighter::Neither, _) => true,
            _ => false,
        };
        assert!(fits, "{}: the tighter direction {:?} does not fit its type {:?}", d.name, d.tighter, d.ty);
        // a setting that opens something says what it opens; a loosening switch is off as delivered
        if d.tighter == Tighter::Off {
            assert_eq!(d.default, Dflt::Bool(false), "{}: a switch that is tighter off is off as delivered", d.name);
            assert!(!d.opens.is_empty(), "{} says what turning it on opens", d.name);
        }
        if let Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::Bytes { min, max } = d.ty {
            assert!(min <= max && (min..=max).contains(&d.default_value().as_u64().unwrap()), "{}", d.name);
        }
        assert_eq!(d.code(), format!("setting.{}", d.name));
        assert!(d.shown, "{}: no setting is secret yet", d.name);
    }
    // the names the old code and tests use are there, in their scopes
    for n in ["elevate_window_seconds", "session_idle_seconds", "session_absolute_seconds", "http_max_body", "deployments_keep", "bulk_undo_days", "bulk_max_records", "table_count_cap", "table_min_count"] {
        assert_eq!(def(n).scope, Scope::System, "{}", n);
    }
    for n in ["users_read_raw", "developers_promote", "apps_enabled", "apps_paused", "ai_enabled", "api_enabled", "report_printers", "time_zone", "helper_enabled", "helper_provider", "helper_allow_outside"] {
        assert_eq!(def(n).scope, Scope::Database, "{}", n);
    }
    assert_eq!(def("elevate_window_seconds").default_value(), Value::Num(900));
    assert_eq!(def("users_read_raw").default_value(), Value::Bool(false));
    assert_eq!(def("time_zone").default_value(), Value::Text("UTC".into()));
    // the docs table has one row for each
    let t = docs_table();
    assert_eq!(t.lines().count(), ALL.len() + 2);
    for d in ALL {
        assert!(t.contains(&format!("| `{}` |", d.name)), "{}", d.name);
    }
}

#[test]
fn a_misspelt_name_is_refused_with_the_nearest_never_made_a_setting() {
    assert_eq!(nearest("elevate_window_sec", None), Some("elevate_window_seconds"));
    assert_eq!(nearest("users-read-raw", None), Some("users_read_raw"));
    assert_eq!(nearest("Apps_Enabled", None), Some("apps_enabled"));
    assert_eq!(nearest("zzzzzzzz", None), None);
    assert_eq!(unknown("elevate_window_sec", Scope::System), "elevate_window_sec is not a system setting: did you mean elevate_window_seconds?");
    assert!(unknown("users_read_raw", Scope::System).contains("is a database setting"));
    assert!(unknown("elevate_window_seconds", Scope::Database).contains("is a system setting"));
    assert!(unknown("zzzzzzzz", Scope::System).contains("not a system setting"));
    assert!(lookup(Scope::System, "elevate_window_seconds").is_ok());
    assert!(lookup(Scope::Database, "elevate_window_seconds").is_err());
    assert!(lookup(Scope::System, "elevate.window_secs").is_err(), "the dotted name of format 1 is not a name now");
}

#[test]
fn a_value_that_does_not_parse_or_is_out_of_range_is_refused() {
    let d = def("elevate_window_seconds");
    assert_eq!(d.parse("600"), Ok(Value::Num(600)));
    assert_eq!(d.parse("1"), Ok(Value::Num(1)));
    assert_eq!(d.parse("86400"), Ok(Value::Num(86_400)));
    for bad in ["", "0", "86401", "-5", "+5", "1.5", "1e2", " 5", "5 ", "abc", "99999999999999999999999", "0x10"] {
        let e = d.parse(bad).expect_err(bad);
        assert!(e.contains("elevate_window_seconds") && e.contains("1 to 86400"), "{}: {}", bad, e);
    }
    let b = def("users_read_raw");
    for (t, v) in [("true", true), ("false", false), ("ON", true), ("off", false), ("1", true), ("0", false)] {
        assert_eq!(b.parse(t), Ok(Value::Bool(v)), "{}", t);
    }
    assert!(b.parse("maybe").is_err() && b.parse("").is_err());
    // JSON: a number is a number, a switch a boolean - a string for a number is not guessed
    assert_eq!(d.from_json(&Json::Num("600".into())), Ok(Value::Num(600)));
    assert!(d.from_json(&Json::Str("600".into())).is_err());
    assert!(d.from_json(&Json::Num("6.5".into())).is_err());
    assert!(b.from_json(&Json::Str("true".into())).is_err());
    assert_eq!(b.from_json(&Json::Bool(true)), Ok(Value::Bool(true)));
    // the time zone: written in the one way
    let z = def("time_zone");
    assert_eq!(z.parse("utc"), Ok(Value::Text("UTC".into())));
    assert_eq!(z.parse("+02:00"), Ok(Value::Text("+02:00".into())));
    assert!(z.parse("Mars/Olympus").unwrap_err().contains("not a time zone"));
    // the AI egress base stays on this machine; a provider's name is a name
    let e = def("ai_egress_base");
    assert_eq!(e.parse("http://127.0.0.1:8180/"), Ok(Value::Text("http://127.0.0.1:8180".into())));
    for bad in ["https://127.0.0.1:8180", "http://example.com:8180", "http://127.0.0.1:8180/x", "http://u@127.0.0.1", ""] {
        assert!(e.parse(bad).is_err(), "{}", bad);
    }
    let p = def("helper_provider");
    assert_eq!(p.parse(""), Ok(Value::Text(String::new())));
    assert!(p.parse("Bad Name").is_err());
    // the printers
    let pr = def("report_printers");
    assert_eq!(pr.parse(r#" [ {"queue":"Office_1","name":"office"} ] "#.trim()), Ok(Value::Text(r#"[{"queue":"Office_1","name":"office"}]"#.into())));
    for bad in ["{}", r#"[{"queue":"a"}]"#, r#"[{"queue":"a b","name":"x"}]"#, r#"[{"queue":"a","name":" x"}]"#, r#"[{"queue":"a","name":"x","more":1}]"#, r#"[{"queue":"a","name":"x"},{"queue":"a","name":"y"}]"#, "nonsense"] {
        assert!(pr.parse(bad).is_err(), "{}", bad);
    }
}

#[test]
fn a_change_is_called_tighter_or_looser_by_the_registrys_direction() {
    let n = |a: u64, b: u64, name: &str| def(name).direction(&Value::Num(a), &Value::Num(b));
    assert_eq!(n(900, 600, "elevate_window_seconds"), Direction::Tighter);
    assert_eq!(n(600, 900, "elevate_window_seconds"), Direction::Looser);
    assert_eq!(n(5, 10, "table_min_count"), Direction::Tighter, "a total withheld below more rows");
    assert_eq!(n(10, 5, "table_min_count"), Direction::Looser);
    assert_eq!(n(100_000, 200_000, "table_count_cap"), Direction::Neither);
    assert_eq!(n(900, 900, "elevate_window_seconds"), Direction::Neither);
    let b = |a: bool, c: bool, name: &str| def(name).direction(&Value::Bool(a), &Value::Bool(c));
    assert_eq!(b(false, true, "users_read_raw"), Direction::Looser, "opening a switch is looser");
    assert_eq!(b(true, false, "users_read_raw"), Direction::Tighter);
    assert_eq!(b(false, true, "apps_paused"), Direction::Tighter, "pausing the apps withdraws them: tighter");
    let t = |a: &str, c: &str, name: &str| def(name).direction(&Value::Text(a.into()), &Value::Text(c.into()));
    assert_eq!(t("", "claude", "helper_allow_outside"), Direction::Looser);
    assert_eq!(t("claude", "", "helper_allow_outside"), Direction::Tighter);
    assert_eq!(t("UTC", "+02:00", "time_zone"), Direction::Neither);
    // a change reads as one line, with the database for a database setting
    let c = Change::new(Scope::System, None, def("elevate_window_seconds"), Value::Num(900), Value::Num(600));
    assert_eq!(c.line(), "elevate_window_seconds: 900 (delivered) -> 600 (tighter)");
    let c = Change::new(Scope::Database, Some("main"), def("users_read_raw"), Value::Bool(false), Value::Bool(true));
    assert_eq!(c.line(), "users_read_raw in main: false (delivered) -> true (looser)");
}

#[test]
fn the_record_holds_only_what_differs_and_reads_strictly() {
    let mut o = Overrides::new();
    o.set(def("elevate_window_seconds"), Value::Num(600));
    o.set(def("http_max_body"), Value::Num(1024 * 1024));
    assert_eq!(o.len(), 2);
    // the delivered value removes the override
    o.set(def("http_max_body"), Value::Num(64 * 1024 * 1024));
    assert_eq!(o.len(), 1);
    assert_eq!(o.value(def("http_max_body")), Value::Num(64 * 1024 * 1024));
    assert_eq!(o.stored(def("elevate_window_seconds")), Some(Value::Num(600)));
    let bytes = o.encode(Scope::System);
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), r#"{"tfmd":"settings/1","scope":"system","overrides":{"elevate_window_seconds":600}}"#);
    assert_eq!(Overrides::decode(Scope::System, &bytes), Ok(o));
    assert!(is_record(Scope::System, KEY, &bytes) && !is_record(Scope::Database, KEY, &bytes) && !is_record(Scope::System, b"other", &bytes));
    // strict: a record of the other scope, an unknown name, a value out of range, a wrong type, text that is not a record
    let bad = |s: &str| Overrides::decode(Scope::System, s.as_bytes()).expect_err(s);
    assert!(bad(r#"{"tfmd":"settings/1","scope":"database","overrides":{}}"#).contains("not a settings/1 record"));
    assert!(bad(r#"{"tfmd":"settings/1","scope":"system","overrides":{"nope":1}}"#).contains("not a system setting"));
    assert!(bad(r#"{"tfmd":"settings/1","scope":"system","overrides":{"users_read_raw":true}}"#).contains("database setting"));
    assert!(bad(r#"{"tfmd":"settings/1","scope":"system","overrides":{"elevate_window_seconds":0}}"#).contains("1 to 86400"));
    assert!(bad(r#"{"tfmd":"settings/1","scope":"system","overrides":{"elevate_window_seconds":"600"}}"#).contains("is a number"));
    assert!(bad("600").contains("damaged"));
    // a database's record
    let mut d = Overrides::new();
    d.set(def("apps_enabled"), Value::Bool(true));
    d.set(def("time_zone"), Value::Text("+02:00".into()));
    assert_eq!(Overrides::decode(Scope::Database, &d.encode(Scope::Database)), Ok(d));
}

#[test]
fn a_settings_file_round_trips_and_every_problem_in_it_is_told() {
    let mut sys = Overrides::new();
    sys.set(def("elevate_window_seconds"), Value::Num(600));
    let mut main = Overrides::new();
    main.set(def("users_read_raw"), Value::Bool(true));
    main.set(def("apps_enabled"), Value::Bool(true));
    main.set(def("time_zone"), Value::Text("+02:00".into()));
    let e = Export { system: Some(sys), databases: [("main".to_string(), main)].into_iter().collect() };
    let text = export::to_text(&e);
    assert_eq!(
        text,
        "{\n  \"webmv\": \"settings/1\",\n  \"system\": {\n    \"elevate_window_seconds\": 600\n  },\n  \"databases\": {\n    \"main\": {\n      \"apps_enabled\": true,\n      \"time_zone\": \"+02:00\",\n      \"users_read_raw\": true\n    }\n  }\n}\n"
    );
    assert_eq!(export::parse(&text), Ok(e));
    // a document with nothing in it
    assert_eq!(export::parse(&export::to_text(&Export::default())), Ok(Export::default()));
    // every problem at once, with the nearest names
    let p = export::parse(r#"{"tfmd":"settings/1","system":{"elevate_window_sec":1,"http_max_body":5,"users_read_raw":true},"databases":{"main":{"users_read_raw":"yes","bogus":1,"apps_enabled":true,"apps_enabled":false}},"extra":1}"#).unwrap_err();
    let all = p.join("\n");
    assert!(all.contains("did you mean elevate_window_seconds?"), "{}", all);
    assert!(all.contains("http_max_body is a whole number of bytes"), "{}", all);
    assert!(all.contains("users_read_raw is a database setting"), "{}", all);
    assert!(all.contains("database main: users_read_raw is true or false"), "{}", all);
    assert!(all.contains("bogus is not a database setting"), "{}", all);
    assert!(all.contains("apps_enabled is there twice"), "{}", all);
    assert!(all.contains("\"extra\""), "{}", all);
    // not this format
    assert!(export::parse(r#"{"tfmd":"settings/2"}"#).unwrap_err()[0].contains("this build reads settings/1"));
    assert!(export::parse(r#"{"system":{}}"#).unwrap_err().join(" ").contains("no \"webmv\""));
    assert!(export::parse("not json").unwrap_err()[0].contains("not JSON"));
}

#[test]
fn an_export_kept_from_before_the_rename_is_still_read() {
    // RN15: the file is written with the key "webmv"; one written with the old key "tfmd" is still imported, and means the same
    let new = export::parse(r#"{"webmv":"settings/1","system":{"elevate_window_seconds":600}}"#);
    let old = export::parse(r#"{"tfmd":"settings/1","system":{"elevate_window_seconds":600}}"#);
    assert!(new.is_ok(), "{:?}", new);
    assert_eq!(new, old);
}

#[test]
fn the_keys_of_format_1_are_told_apart_and_nothing_is_guessed() {
    use Key::*;
    assert!(matches!(legacy::classify("setting.elevate.window_secs"), System(d) if d.name == "elevate_window_seconds"));
    assert!(matches!(legacy::classify("setting.http.max_body"), System(d) if d.name == "http_max_body"));
    assert!(matches!(legacy::classify("setting.db.main.users_read_raw"), Database { database, def } if database == "main" && def.name == "users_read_raw"));
    assert!(matches!(legacy::classify("setting.db.my.shop.report.printers"), Database { database, def } if database == "my.shop" && def.name == "report_printers"));
    assert!(matches!(legacy::classify("setting.db.main.mystery"), Unknown));
    assert!(matches!(legacy::classify("setting.signin.fail.ann"), SigninFail(u) if u == "ann"));
    assert!(matches!(legacy::classify("setting.elev.fail.ann"), ElevFail(u) if u == "ann"));
    assert!(matches!(legacy::classify("setting.totp.signin.ann"), Totp { purpose, user } if purpose == "signin" && user == "ann"));
    assert!(matches!(legacy::classify("setting.totp.other.ann"), Unknown));
    assert!(matches!(legacy::classify("catalog.version"), CatalogVersion));
    assert!(matches!(legacy::classify("catalog.timezone"), CatalogTimezone));
    assert!(matches!(legacy::classify("archive.seq"), ArchiveSeq));
    assert!(matches!(legacy::classify("setting.nothing.here"), Unknown));
    assert!(matches!(legacy::classify("something"), Unknown));
    // the values: a switch was 1 or 0; a number its digits; nothing else
    let d = def("users_read_raw");
    assert_eq!(legacy::old_value(d, b"1"), Ok(Value::Bool(true)));
    assert_eq!(legacy::old_value(d, b"0"), Ok(Value::Bool(false)));
    assert!(legacy::old_value(d, b"true").unwrap_err().contains("1 or 0"));
    let e = def("elevate_window_seconds");
    assert_eq!(legacy::old_value(e, b"600"), Ok(Value::Num(600)));
    assert!(legacy::old_value(e, b"0").is_err() && legacy::old_value(e, b"abc").is_err() && legacy::old_value(e, &[0xff]).is_err());
    assert_eq!(legacy::old_elevate(b"3,1700"), Some((3, 1700)));
    assert_eq!(legacy::old_elevate(b"3"), None);
    // the helper's old records
    let limits = legacy::ai_limits(br#"{"tokens_per_day":5000,"egress_base":"http://127.0.0.1:9000"}"#).unwrap();
    assert_eq!(limits.iter().map(|(d, v)| (d.name, v.clone())).collect::<Vec<_>>(), vec![("ai_tokens_per_day", Value::Num(5000)), ("ai_egress_base", Value::Text("http://127.0.0.1:9000".into()))]);
    assert!(legacy::ai_limits(br#"{"tokens_per_day":0,"bogus":1}"#).unwrap_err().len() == 2);
    let db = legacy::ai_database(br#"{"enabled":true,"provider":"local","allow_outside":null}"#).unwrap();
    assert_eq!(db.iter().map(|(d, v)| (d.name, v.clone())).collect::<Vec<_>>(), vec![("helper_enabled", Value::Bool(true)), ("helper_provider", Value::Text("local".into()))]);
    assert!(legacy::ai_database(br#"{"enabled":"yes"}"#).is_err());
    // what the system database holds for a database, and what that database makes of it
    let h = legacy::Held { database: "main".into(), rows: vec![("setting.db.main.users_read_raw".into(), "1".into()), ("setting.db.main.apps_paused".into(), "0".into()), ("ai.db.main".into(), r#"{"enabled":false,"provider":"local","allow_outside":"local"}"#.into())] };
    assert_eq!(legacy::decode_held(&legacy::encode_held(&h)), Some(h.clone()));
    let (o, problems) = legacy::db_overrides(&h.rows);
    assert!(problems.is_empty(), "{:?}", problems);
    assert_eq!(o.len(), 3, "the switch that is the delivered one is no override: {:?}", o);
    assert_eq!(o.get("users_read_raw"), Some(&Value::Bool(true)));
    assert_eq!(o.get("helper_provider"), Some(&Value::Text("local".into())));
    let (_, problems) = legacy::db_overrides(&[("setting.db.main.users_read_raw".into(), "yes".into()), ("setting.elevate.window_secs".into(), "5".into())]);
    assert_eq!(problems.len(), 2, "{:?}", problems);
}

#[test]
fn the_state_records_round_trip_and_tell_their_kinds_apart() {
    let l = Lock { failures: 3, locked_until: 1_700_000_000_000 };
    for k in [LockKind::Signin, LockKind::Elevate] {
        let b = state::encode_lock(k, &l);
        assert!(b.starts_with(state::lock_prefix(k).as_bytes()));
        assert_eq!(state::decode_lock(k, &b), Some(l));
    }
    assert_eq!(state::decode_lock(LockKind::Elevate, &state::encode_lock(LockKind::Signin, &l)), None);
    assert!(Lock::default().is_clear() && !l.is_clear());
    assert_eq!(state::decode_totp(&state::encode_totp(57_000_000)), Some(57_000_000));
    assert_eq!(state::totp_key("signin", "ann"), b"signin/ann");
    assert!(state::is_totp_key(b"elev/ann") && !state::is_totp_key(b"ann") && !state::is_totp_key(b"other/ann") && !state::is_totp_key(b"signin/"));
    let c = CatalogState { version: 23, index_format: Some(2) };
    assert_eq!(state::decode_catalog(&state::encode_catalog(&c)), Some(c));
    let c = CatalogState { version: 0, index_format: None };
    assert_eq!(state::decode_catalog(&state::encode_catalog(&c)), Some(c));
}

#[test]
fn p0_the_three_security_settings_have_their_ranges_and_directions() {
    // (name, least, greatest, delivered, tighter, unit)
    for (name, lo, hi, dflt, tighter, unit) in [
        // P1 (R4): a by-profile setting's range is the widest over every column; the 12-character and 900-second
        // floors of standard are the column's bound now (R6), tested in p1.rs and in the auth crate
        ("password_min_length", 8u64, 64u64, 12u64, Tighter::Higher, "characters"),
        ("lockout_failures", 3, 5, 5, Tighter::Lower, "failures"),
        ("lockout_seconds", 60, 86_400, 900, Tighter::Higher, "seconds"),
    ] {
        let d = def(name);
        assert_eq!(d.scope, Scope::System, "{}", name);
        assert_eq!((d.tighter, d.unit), (tighter, unit), "{}", name);
        assert_eq!(d.default_value(), Value::Num(dflt), "{}", name);
        assert!(d.parse(&lo.to_string()).is_ok() && d.parse(&(lo + 1).to_string()).is_ok(), "{}: the least end", name);
        assert!(d.parse(&hi.to_string()).is_ok() && d.parse(&(hi - 1).to_string()).is_ok(), "{}: the greatest end", name);
        assert!(d.parse(&(lo - 1).to_string()).is_err(), "{}: one below", name);
        assert!(d.parse(&(hi + 1).to_string()).is_err(), "{}: one above", name);
    }
    assert_eq!(def("password_min_length").meaning, "The fewest characters a new password may have (it may not be the person's name either).");
    assert_eq!(def("lockout_failures").meaning, "Failed sign-ins in a row that lock the person out (the same count for entering admin mode).");
    assert_eq!(def("lockout_seconds").meaning, "How long a lock-out lasts, after sign-in failures or admin-mode failures.");
    // an apply that moves one back to its delivered value is marked looser, with the name, the old and the new value
    let c = Change::new(Scope::System, None, def("password_min_length"), Value::Num(16), Value::Num(12));
    assert_eq!(c.line(), "password_min_length: 16 -> 12 (delivered) (looser)");
    let c = Change::new(Scope::System, None, def("lockout_failures"), Value::Num(3), Value::Num(5));
    assert_eq!(c.direction, Direction::Looser);
    let c = Change::new(Scope::System, None, def("lockout_seconds"), Value::Num(1800), Value::Num(900));
    assert_eq!(c.direction, Direction::Looser);
}
