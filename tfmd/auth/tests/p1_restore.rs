// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1, R9 / P1D-4: a system restore never brings the backup's profile back (the LIVE profile record wins), the loosening
//! comparison is on effective values in the live column, and where the live value is kept the live STORED state is copied
//! (so a setting that followed the profile is not pinned).

use auth::jx::Get;
use auth::restores::{RestoreRequest, TargetText};
use auth::{Config, System};
use crypto::SecretKey;
use settings::{ProfileState, SecurityProfile, Value};

fn cfg() -> Config {
    Config { moderate_hash: false, ..Config::default() }
}

#[test]
fn p1_r9_the_live_profile_wins_a_restore_and_nothing_is_pinned() {
    let dir = std::env::temp_dir().join(format!("wmv-p1r-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let master = SecretKey::generate();
    let sys = System::create(&dir, &master, cfg()).unwrap();
    let idle = settings::find("session_idle_seconds").unwrap();
    // the backup is made under learning, with an explicit 3600 (inside every learning bound)
    sys.apply_profile(SecurityProfile::Learning, 1000, None, "local", true).unwrap();
    sys.set_system_setting("session_idle_seconds", "3600", "t", "local").unwrap();
    let made = sys.backup_one("system", "t", "local").unwrap();
    // afterwards the live system goes back to standard and its idle time follows the profile
    sys.reset_system_setting("session_idle_seconds", "t", "local").unwrap();
    sys.apply_profile(SecurityProfile::Standard, 1000, None, "local", true).unwrap();
    assert_eq!(sys.system_num("session_idle_seconds"), 900);

    let r = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = sys.restore_prepare(&r, "t", "local").unwrap();
    let d = p.get("security_difference").unwrap();
    let text = d.to_text();
    assert!(text.contains("the backup was made under learning; the system stays standard"), "{}", text);
    assert!(text.contains("session_idle_seconds"), "the restored 3600 would loosen the live 900: {}", text);
    let id = match p.get("restore_id") {
        Some(text::json::Json::Str(s)) => s.clone(),
        _ => panic!("no restore id"),
    };
    sys.restore_swap_system(&id, "t", "local").unwrap();
    drop(sys);
    let sys = System::open(&dir, &master, cfg()).unwrap();
    assert!(matches!(sys.profile_state(), ProfileState::Valid(r) if r.profile == SecurityProfile::Standard), "the live profile won");
    assert_eq!(sys.system_num("session_idle_seconds"), 900);
    assert_eq!(sys.system_overrides().unwrap().stored(idle), None, "P1D-4: the live stored state (none) was copied, nothing is pinned");
    assert_eq!(sys.effective(idle).value, Value::Num(900));
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}
