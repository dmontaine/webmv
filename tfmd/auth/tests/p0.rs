// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P0: the settings `password_min_length`, `lockout_failures` and `lockout_seconds` are read live where the
//! password is set, a sign-in fails and admin mode fails (names table profiles-p0-names.md, Q1-Q4, C5, C6).

use auth::{AuthError, Config, ElevateError, System};
use crypto::SecretKey;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn make(tag: &str, cfg: Config) -> System {
    let dir = PathBuf::from(std::env::temp_dir()).join(format!("wmv-p0-auth-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    System::create(&dir, &SecretKey::generate(), Config { moderate_hash: false, ..cfg }).unwrap()
}

fn set(sys: &System, name: &str, value: &str) {
    sys.set_system_setting(name, value, "tester", "local").unwrap();
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

#[test]
fn p0_check_password_follows_the_setting_on_all_three_setters() {
    let sys = make("pw", Config::default());
    let pw = |n: usize| (0..n).map(|i| (b'a' + (i % 26) as u8) as char).collect::<String>();
    // delivered: 12
    assert!(sys.check_password("ann", &pw(11)).unwrap_err().contains("at least 12 characters"));
    assert!(sys.check_password("ann", &pw(12)).is_ok());
    // a password of 12 set before the change still signs in after it
    sys.add_user("old", "", &pw(12), true, false, "tester").unwrap();
    set(&sys, "password_min_length", "16");
    assert!(sys.authenticate("old", &pw(12), "local").is_ok(), "a stored shorter password still signs in");
    let short = pw(15);
    let long = pw(16);
    // add_user
    let e = sys.add_user("bob", "", &short, false, false, "tester").unwrap_err();
    assert_eq!(e, "The password must have at least 16 characters. Choose a longer one.");
    sys.add_user("bob", "", &long, false, false, "tester").unwrap();
    // set_password
    assert!(sys.set_password("bob", &short, false, "tester").unwrap_err().contains("at least 16 characters"));
    sys.set_password("bob", &pw(17), false, "tester").unwrap();
    // set_admin_password
    assert!(sys.set_admin_password("old", &short, "tester").unwrap_err().contains("at least 16 characters"));
    sys.set_admin_password("old", &format!("{}!", pw(16)), "tester").unwrap();
    // lowering it again
    set(&sys, "password_min_length", "12");
    assert!(sys.check_password("ann", &pw(12)).is_ok());
}

#[test]
fn p0_a_generated_password_passes_at_any_allowed_value() {
    let sys = make("gen", Config::default());
    assert_eq!(sys.generate_password().chars().count(), 23, "as delivered: 20 characters and 3 dashes");
    for least in ["12", "23", "24", "40", "64"] {
        set(&sys, "password_min_length", least);
        let n: usize = least.parse().unwrap();
        for _ in 0..5 {
            let p = sys.generate_password();
            assert!(p.chars().count() >= n, "{} at {}", p, n);
            assert!(sys.check_password("ann", &p).is_ok(), "{} at {}", p, n);
        }
    }
    // a one-time password made at 40 is accepted as the first password of a user and signs in
    set(&sys, "password_min_length", "40");
    let p = sys.generate_password();
    sys.add_user("gen1", "", &p, false, true, "tester").unwrap();
    assert!(sys.authenticate("gen1", &p, "local").is_ok());
}

#[test]
fn p0_a_lock_comes_at_the_set_number_of_failures_and_lasts_the_set_seconds() {
    let sys = make("lock", Config::default());
    set(&sys, "lockout_failures", "3");
    set(&sys, "lockout_seconds", "1800");
    sys.add_user("cy", "", "correct-horse-battery", false, false, "tester").unwrap();
    sys.add_user("di", "", "correct-horse-battery", false, false, "tester").unwrap();
    // two failures: the right password still works (C6)
    for _ in 0..2 {
        assert!(matches!(sys.authenticate("di", "wrong-password-here", "local"), Err(AuthError::Invalid)));
    }
    assert!(sys.authenticate("di", "correct-horse-battery", "local").is_ok());
    // three lock
    for _ in 0..3 {
        let _ = sys.authenticate("cy", "wrong-password-here", "local");
    }
    let Err(AuthError::Locked { until }) = sys.authenticate("cy", "correct-horse-battery", "local") else { panic!("locked after three failures") };
    let left = until.saturating_sub(now_ms());
    assert!((1_790_000..=1_800_500).contains(&left), "the lock lasts 1800 seconds: {} ms left", left);
}

#[test]
fn p0_a_running_lock_keeps_its_end_and_a_failure_during_it_counts_for_nothing() {
    // sign-in: a short lock (the test hook), 5 failures as delivered
    let sys = make("run", Config { lockout_ms: Some(600), elevate_lockout_ms: Some(600), ..Config::default() });
    sys.add_user("eve", "", "correct-horse-battery", false, false, "tester").unwrap();
    for _ in 0..5 {
        let _ = sys.authenticate("eve", "wrong-password-here", "local");
    }
    let Err(AuthError::Locked { until }) = sys.authenticate("eve", "correct-horse-battery", "local") else { panic!("locked") };
    for _ in 0..3 {
        let Err(AuthError::Locked { until: again }) = sys.authenticate("eve", "wrong-password-here", "local") else { panic!("still locked") };
        assert_eq!(again, until, "a failure during the lock does not move its end");
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    // the lock has run out: the failures during it did not count toward a new one - four failures do not lock
    for _ in 0..4 {
        assert!(matches!(sys.authenticate("eve", "wrong-password-here", "local"), Err(AuthError::Invalid)));
    }
    assert!(sys.authenticate("eve", "correct-horse-battery", "local").is_ok());

    // admin mode: the same
    sys.add_user("fay", "", "correct-horse-battery", true, false, "tester").unwrap();
    sys.set_admin_password("fay", "another-long-admin-password", "tester").unwrap();
    sys.set_totp("fay", &System::new_totp_secret(), "tester").unwrap();
    let wrong = |sys: &System| sys.check_elevation("fay", "not-the-admin-password", "000000", "local");
    for _ in 0..4 {
        assert!(matches!(wrong(&sys), Err(ElevateError::Invalid)));
    }
    let Err(ElevateError::Locked { until }) = wrong(&sys) else { panic!("the fifth failure locks") };
    for _ in 0..3 {
        let Err(ElevateError::Locked { until: again }) = wrong(&sys) else { panic!("still locked") };
        assert_eq!(again, until);
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    for _ in 0..4 {
        assert!(matches!(wrong(&sys), Err(ElevateError::Invalid)), "four failures after the lock ran out do not lock");
    }
}

#[test]
fn p0_a_wrong_elevation_during_a_lock_is_audited_and_leaves_the_lock_alone() {
    let sys = make("audit", Config::default());
    sys.add_user("hal", "", "correct-horse-battery", true, false, "tester").unwrap();
    sys.set_admin_password("hal", "another-long-admin-password", "tester").unwrap();
    sys.set_totp("hal", &System::new_totp_secret(), "tester").unwrap();
    let refused = |sys: &System| sys.journals().audit.entries(0, 1_000_000).unwrap().iter().filter(|(_, e)| e.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains("elevate.refused"))).count();
    let wrong = |sys: &System| sys.check_elevation("hal", "not-the-admin-password", "000000", "local");
    for _ in 0..4 {
        let _ = wrong(&sys);
    }
    let Err(ElevateError::Locked { until }) = wrong(&sys) else { panic!("locked") };
    let before = refused(&sys);
    let Err(ElevateError::Locked { until: again }) = wrong(&sys) else { panic!("still locked") };
    assert_eq!(again, until, "the lock's end is unchanged");
    assert_eq!(refused(&sys), before + 1, "the attempt during the lock is an audit entry");
}

#[test]
fn p0_admin_mode_locks_at_the_set_number_of_failures() {
    let sys = make("elev", Config::default());
    set(&sys, "lockout_failures", "3");
    sys.add_user("gus", "", "correct-horse-battery", true, false, "tester").unwrap();
    sys.set_admin_password("gus", "another-long-admin-password", "tester").unwrap();
    sys.set_totp("gus", &System::new_totp_secret(), "tester").unwrap();
    for _ in 0..2 {
        assert!(matches!(sys.check_elevation("gus", "not-the-admin-password", "000000", "local"), Err(ElevateError::Invalid)));
    }
    let Err(ElevateError::Locked { until }) = sys.check_elevation("gus", "not-the-admin-password", "000000", "local") else { panic!("the third failure locks") };
    let left = until.saturating_sub(now_ms());
    assert!((890_000..=900_500).contains(&left), "{} ms left", left);
}
