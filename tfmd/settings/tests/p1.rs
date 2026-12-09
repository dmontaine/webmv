// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1 (names table `shared/profiles-p1-names.md`): the registry's by-profile columns and
//! bounds (T1), the profile record (R1) and the overrides that keep an explicit value (R6).

use settings::*;

fn def(name: &str) -> &'static Def {
    find(name).unwrap_or_else(|| panic!("{} is not in the registry", name))
}

/// `a` is at least as tight as `b` for `d`.
fn at_least_as_tight(d: &Def, a: u64, b: u64) -> bool {
    match d.tighter {
        Tighter::Higher => a >= b,
        _ => a <= b,
    }
}

fn ty_range(d: &Def) -> (u64, u64) {
    match d.ty {
        Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::Bytes { min, max } => (min, max),
        _ => panic!("{} is not a number", d.name),
    }
}

#[test]
fn p1_t1_every_setting_with_a_tighter_direction_declares_by_profile_and_the_columns_are_monotone() {
    let by: Vec<&str> = ALL.iter().filter(|d| d.is_by_profile()).map(|d| d.name).collect();
    assert_eq!(by, vec!["elevate_window_seconds", "password_min_length", "lockout_seconds", "session_idle_seconds", "session_absolute_seconds"], "only V1-V5 say yes");
    for name in ["backup_security", "backup_kit_proof"] {
        assert_eq!(def(name).by_profile, ByProfile::Later("P3"), "{}", name);
    }
    assert_eq!(def("oauth_refresh_idle_seconds").by_profile, ByProfile::Later("P4"));
    for d in ALL {
        // a setting that affects results is never by profile
        if matches!(d.tighter, Tighter::Neither) {
            assert!(!d.is_by_profile(), "{} affects results or is no security matter", d.name);
        }
        let Some(_) = d.column(Column::Standard) else { continue };
        let (tmin, tmax) = ty_range(d);
        let get = |c: Column| d.column(c).expect("every column");
        // standard's value is the registry default
        assert_eq!(Value::Num(get(Column::Standard).value), d.default_value(), "{}: standard is the delivered value", d.name);
        for c in Column::ALL {
            let cv = get(c);
            // each value inside its own bound and inside Ty; each bound inside Ty
            assert!(!d.beyond_bound(c, cv.value), "{} {}: the value is inside its bound", d.name, c.key());
            assert!((tmin..=tmax).contains(&cv.value) && (tmin..=tmax).contains(&cv.bound), "{} {}: inside Ty", d.name, c.key());
        }
        // Ty reaches the loosest bound (the widest range)
        let loosest = |f: fn(ColVal) -> u64| Column::ALL.iter().map(|c| f(get(*c))).fold(None, |acc: Option<u64>, v| Some(acc.map_or(v, |a| if at_least_as_tight(d, a, v) { v } else { a }))).expect("columns");
        let (lv, lb) = (loosest(|c| c.value), loosest(|c| c.bound));
        let _ = lv;
        assert_eq!(if d.tighter == Tighter::Higher { tmin } else { tmax }, lb, "{}: Ty reaches the loosest bound and no further", d.name);
        // monotone values AND bounds: R at least as tight as S, S as every learning column; LI as LL, LL as LT
        for f in [(|c: ColVal| c.value) as fn(ColVal) -> u64, |c: ColVal| c.bound] {
            let (lt, ll, li, s, r) = (f(get(Column::LearningThisComputer)), f(get(Column::LearningLocalNetwork)), f(get(Column::LearningInternet)), f(get(Column::Standard)), f(get(Column::Regulated)));
            assert!(at_least_as_tight(d, r, s), "{}: regulated at least as tight as standard", d.name);
            for l in [lt, ll, li] {
                assert!(at_least_as_tight(d, s, l), "{}: standard at least as tight as learning", d.name);
            }
            assert!(at_least_as_tight(d, li, ll) && at_least_as_tight(d, ll, lt), "{}: LI as LL, LL as LT", d.name);
        }
    }
}

/// T1 made able to fail (PB-11): the registry says "no" by default, so a new setting with a tighter direction would pass the test above
/// without a decision.  This pins the exact list that says `No` (and the one that says `Later`): a new tighter setting must be added
/// here on purpose - or declare its columns.
#[test]
fn p1_t1_the_settings_with_a_tighter_direction_that_say_no_are_exactly_this_list() {
    let mut no: Vec<&str> = ALL.iter().filter(|d| !matches!(d.tighter, Tighter::Neither) && d.by_profile == ByProfile::No).map(|d| d.name).collect();
    no.sort();
    let mut later: Vec<&str> = ALL.iter().filter(|d| matches!(d.by_profile, ByProfile::Later(_))).map(|d| d.name).collect();
    later.sort();
    assert_eq!(no, PINNED_NO.to_vec(), "a setting with a tighter direction must choose: declare its columns, or be added to PINNED_NO with the reason");
    // `rights.second_person` (authz-b2 B2-12): `required` under the regulated profile, said `later` - the profile never sets it
    assert_eq!(later, vec!["backup_kit_proof", "backup_security", "oauth_refresh_idle_seconds", "rights.second_person"]);
}

const PINNED_NO: &[&str] = &[
    "ai_check_rounds", "ai_enabled", "ai_max_answer_tokens", "ai_reply_bytes", "ai_request_bytes", "ai_timeout_seconds", "ai_tokens_per_day", "api_enabled",
    "apps_enabled", "apps_paused", "backup_offsite_folder", "bulk_max_records", "bulk_undo_days", "cors_origins", "deployments_keep", "developers_promote",
    "group_notice_bytes", "group_notice_rows", "group_serious_share", "group_warning_bytes", "group_warning_rows", "helper_allow_outside", "helper_enabled",
    "http_max_body", "jobs_paused", "lockout_failures", "oauth_access_seconds", "oauth_authorization_max_seconds", "oauth_device_code_seconds",
    "oauth_device_pending_max", "oauth_enabled", "oauth_recent_signin_seconds", "programs.on_catalog_break", "report_printers", "same_key_members", "table_min_count", "users_read_raw",
];

#[test]
fn p1_t1_regulated_is_the_tightest_column_the_fail_closed_reading() {
    for d in ALL.iter().filter(|d| d.is_by_profile()) {
        let r = d.column(Column::Regulated).expect("regulated");
        for c in Column::ALL {
            let x = d.column(c).expect("column");
            assert!(at_least_as_tight(d, r.value, x.value) && at_least_as_tight(d, r.bound, x.bound), "{} {}", d.name, c.key());
        }
    }
}

#[test]
fn p1_the_widened_ranges_and_the_allowed_words() {
    assert_eq!(def("password_min_length").ty, Ty::Count { min: 8, max: 64 });
    assert_eq!(def("lockout_seconds").ty, Ty::Seconds { min: 60, max: 86_400 });
    assert_eq!(def("password_min_length").allowed(), "12 to 64 (8 under learning on this computer or a local network)");
    assert_eq!(def("lockout_seconds").allowed(), "900 to 86400 (60 under learning on this computer)");
    assert_eq!(def("session_idle_seconds").allowed(), "1 to 604800", "V1-V3 words unchanged (C-4)");
    assert_eq!(def("elevate_window_seconds").allowed(), "1 to 86400");
}

#[test]
fn p1_hold_clamps_to_the_bound_and_the_range_of_a_column() {
    let idle = def("session_idle_seconds");
    assert_eq!(idle.hold(Column::Regulated, &Value::Num(3600)), Some(Value::Num(900)), "a looser value reads as the bound");
    assert_eq!(idle.hold(Column::Standard, &Value::Num(3600)), Some(Value::Num(3600)));
    let pw = def("password_min_length");
    assert_eq!(pw.hold(Column::Standard, &Value::Num(8)), Some(Value::Num(12)));
    assert_eq!(pw.column_range(Column::Standard), Some((12, 64)));
    assert_eq!(pw.column_range(Column::LearningThisComputer), Some((8, 64)));
    assert_eq!(idle.column_range(Column::Regulated), Some((1, 900)));
    assert!(pw.beyond_bound(Column::Standard, 11) && !pw.beyond_bound(Column::Standard, 12));
    assert!(idle.beyond_bound(Column::Regulated, 901));
    assert_eq!(def("http_max_body").hold(Column::Standard, &Value::Num(5)), None, "not by profile");
}

#[test]
fn p1_overrides_keep_an_explicit_value_equal_to_the_delivered_one_for_a_by_profile_setting_only() {
    let idle = def("session_idle_seconds");
    let mut o = Overrides::new();
    o.set(idle, Value::Num(900));
    assert_eq!(o.stored(idle), Some(Value::Num(900)), "a pin is kept");
    let back = Overrides::decode(Scope::System, &o.encode(Scope::System)).expect("reads");
    assert_eq!(back.stored(idle), Some(Value::Num(900)), "and survives the record");
    o.remove("session_idle_seconds");
    assert_eq!(o.stored(idle), None);
    let other = def("deployments_keep");
    o.set(other, other.default_value());
    assert_eq!(o.stored(other), None, "the others keep today's rule");
}

#[test]
fn p1_a_by_profile_value_is_written_and_read_by_an_export_as_it_is() {
    let text = "{\"webmv\":\"settings/1\",\"system\":{\"session_idle_seconds\":900}}";
    let e = export::parse(text).expect("reads");
    assert_eq!(e.system.as_ref().expect("system").stored(def("session_idle_seconds")), Some(Value::Num(900)), "R7: kept as written");
    let again = export::parse(&export::to_text(&e)).expect("round trip");
    assert_eq!(again, e);
}

#[test]
fn p1_the_profile_record_reads_absent_valid_damaged_and_unknown() {
    assert_eq!(ProfileState::decode(None), ProfileState::Absent);
    assert_eq!(ProfileState::Absent.reads_as(), SecurityProfile::Standard);
    let rec = ProfileRecord { profile: SecurityProfile::Learning, set_by_uid: 1000, claimed_user: Some("ann".into()), at: 5 };
    let st = ProfileState::decode(Some(&rec.encode()));
    assert_eq!(st, ProfileState::Valid(rec.clone()));
    assert_eq!(st.column(), Column::LearningInternet);
    assert!(is_profile_record(PROFILE_KEY, &rec.encode()));
    let none = ProfileRecord { claimed_user: None, ..rec };
    assert_eq!(ProfileState::decode(Some(&none.encode())), ProfileState::Valid(none));
    for bad in [&b"not json"[..], br#"{"tfmd":"profile/1","profile":"paranoid","set_by_uid":0,"at":1}"#, br#"{"tfmd":"profile/1","profile":"standard"}"#, br#"{"tfmd":"settings/1"}"#] {
        let st = ProfileState::decode(Some(bad));
        assert!(st.is_damaged(), "{:?}", String::from_utf8_lossy(bad));
        assert_eq!(st.reads_as(), SecurityProfile::Regulated, "R1: damaged or unknown reads as the tightest column");
        assert_eq!(st.name(), "damaged");
    }
    // a stored `use` member (a later build's record) is ignored
    let with_use = br#"{"tfmd":"profile/1","profile":"standard","set_by_uid":0,"at":1,"use":"this_computer"}"#;
    assert_eq!(ProfileState::decode(Some(with_use)).reads_as(), SecurityProfile::Standard);
}

#[test]
fn p1_the_change_line_names_the_source_of_each_side() {
    let idle = def("session_idle_seconds");
    let c = Change::by_profile(idle, Value::Num(900), false, Value::Num(1800), true);
    assert_eq!(c.line(), "session_idle_seconds: 900 (the profile's) -> 1800 (set) (looser)");
    let same = Change::by_profile(idle, Value::Num(900), false, Value::Num(900), true);
    assert_eq!(same.line(), "session_idle_seconds: 900 (the profile's) -> 900 (set)", "C-7: no direction mark");
}
