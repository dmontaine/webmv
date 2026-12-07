// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1 (names table `shared/profiles-p1-names.md`, C1, C2, C-20): `wmv profile show` and `wmv profile set` through the real
//! binary on the files (the stopped-server path, the development form).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;

struct Fx {
    dir: PathBuf,
    data: PathBuf,
    key: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wmv() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wmv"));
    c.env_remove("WMV_MASTER_KEY_FILE").env_remove("CREDENTIALS_DIRECTORY").env_remove("SUDO_USER");
    c
}

impl Fx {
    fn new(tag: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("wmv-p1cli-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("master.key");
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
        f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
        drop(f);
        let fx = Fx { data: dir.join("data"), key, dir };
        assert_eq!(fx.run(&["db", "create", "main"], &[]).0, 0);
        assert_eq!(fx.run(&["user", "add", "admin1", "--admin", "--generate-password"], &[]).0, 0);
        fx
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let mut c = wmv();
        c.args(args).arg("--data-dir").arg(&self.data).arg("--key-file").arg(&self.key);
        for (k, v) in env {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }
}

#[test]
fn p1_a_system_before_p1_is_standard_and_show_says_what_is_not_yet_declared() {
    let fx = Fx::new("show");
    let (c, out, _) = fx.run(&["profile", "show"], &[]);
    assert_eq!(c, 0);
    assert!(out.contains("profile: standard") && out.contains("not yet declared - treated as the internet"), "{}", out);
    let (c, out, _) = fx.run(&["profile", "show", "--format", "json"], &[]);
    assert_eq!(c, 0);
    let j = text::json::parse(&out).unwrap();
    let get = |k: &str| match &j {
        text::json::Json::Obj(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v.to_text()),
        _ => None,
    };
    assert_eq!(get("profile").as_deref(), Some("\"standard\""));
    assert_eq!(get("use").as_deref(), Some("null"));
    assert_eq!(get("use_reading").as_deref(), Some("\"internet\""));
    assert_eq!(get("damaged").as_deref(), Some("false"));
    for k in ["set_by_uid", "claimed_user", "at"] {
        assert_eq!(get(k).as_deref(), Some("null"), "C-18: {} is present and null with no record", k);
    }
    assert!(get("settings").unwrap().contains("\"session_idle_seconds\""));
    // password 11 is refused by R6's sentence now
    let (c, _, err) = fx.run(&["settings", "set", "password_min_length", "11"], &[]);
    assert_eq!(c, 1);
    assert!(err.contains("may not be below 12 under standard on the internet."), "{}", err);
}

#[test]
fn p1_a_looser_profile_lists_what_loosens_and_needs_its_name() {
    let fx = Fx::new("loose");
    // without the name: listed, nothing changes, exit 1 (no terminal here)
    let (c, out, err) = fx.run(&["profile", "set", "learning"], &[]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(out.contains("session_idle_seconds: 900 -> 3600 (looser)"), "{}", out);
    assert!(out.contains("stay standard"), "the tighter alternative: {}", out);
    assert!(fx.run(&["profile", "show"], &[]).1.contains("profile: standard"));
    // a wrong --confirm refuses and changes nothing (C-20)
    let (c, _, err) = fx.run(&["profile", "set", "learning", "--confirm", "standard"], &[]);
    assert_ne!(c, 0, "{}", err);
    assert!(fx.run(&["profile", "show"], &[]).1.contains("profile: standard"));
    // a hand-typed marker does not confirm: the client drops it
    let (c, _, _) = fx.run(&["profile", "set", "learning", "--typed-profile", "learning"], &[]);
    assert_eq!(c, 1);
    assert!(fx.run(&["profile", "show"], &[]).1.contains("profile: standard"));
    // with --confirm: applied; the server was stopped, and says so
    let (c, out, err) = fx.run(&["profile", "set", "learning", "--confirm", "learning"], &[("SUDO_USER", "ann")]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("no sessions were running"), "{}", out);
    let (_, out, _) = fx.run(&["profile", "show"], &[]);
    assert!(out.contains("profile: learning") && out.contains("claimed: ann"), "{}", out);
    assert!(out.contains("session_idle_seconds = 3600 (the profile's)"), "{}", out);
    // R6: under learning the explicit 900 is kept; reset follows the profile
    let (c, out, _) = fx.run(&["settings", "set", "session_idle_seconds", "900"], &[]);
    assert_eq!(c, 0);
    assert!(out.contains("session_idle_seconds: 3600 (the profile's) -> 900 (set) (tighter)"), "{}", out);
    let (_, out, _) = fx.run(&["settings", "reset", "session_idle_seconds"], &[]);
    assert!(out.contains("session_idle_seconds: 900 (set) -> 3600 (the profile's) (looser)"), "{}", out);
    // the same profile again: nothing changes
    let (c, out, _) = fx.run(&["profile", "set", "learning", "--confirm", "learning"], &[]);
    assert_eq!(c, 0);
    assert!(out.contains("already learning"), "{}", out);
    // a pin of 1800 under learning, then a stricter move applies at once and lists it
    fx.run(&["settings", "set", "session_idle_seconds", "1800"], &[]);
    let (c, out, err) = fx.run(&["profile", "set", "standard"], &[]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("session_idle_seconds") && out.contains("1800 (set)") && out.contains("looser than the profile's 900"), "{}", out);
    assert!(out.contains("no sessions were running"));
    assert!(fx.run(&["settings", "show", "session_idle_seconds"], &[]).1.contains("1800 (set)"));
}

#[test]
fn p1_the_profile_name_may_follow_the_options_and_a_refused_set_is_audited() {
    let fx = Fx::new("order");
    // the name after an option and its value (PB-13)
    let (c, out, err) = fx.run(&["profile", "set", "--confirm", "learning", "learning"], &[]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(fx.run(&["profile", "show"], &[]).1.contains("profile: learning"));
    // a claimed user is capped to 64 printable characters (PB-14)
    let long = "u".repeat(100);
    let (c, _, err) = fx.run(&["profile", "set", "standard"], &[("SUDO_USER", &long)]);
    assert_eq!(c, 0, "{}", err);
    let (_, out, _) = fx.run(&["profile", "show"], &[]);
    assert!(out.contains(&format!("claimed: {})", "u".repeat(64))), "{}", out);
    // a refused set still exits 1 (its audit entry is tested in auth: `p1_pb9_pb14_...`)
    assert_eq!(fx.run(&["profile", "set", "regulated"], &[]).0, 1);
}

#[test]
fn p1_regulated_and_an_unknown_name_are_refused() {
    let fx = Fx::new("reg");
    let (c, _, err) = fx.run(&["profile", "set", "regulated"], &[]);
    assert_eq!(c, 1);
    assert!(err.contains("profile.unavailable") && err.contains("regulated comes with its file marking and audit retention; not yet built"), "{}", err);
    let (c, _, err) = fx.run(&["profile", "set", "paranoid"], &[]);
    assert_ne!(c, 0);
    assert!(err.contains("not a profile"), "{}", err);
    assert_eq!(fx.run(&["profile", "set", "standard", "--confirm", "learning"], &[]).0, 1, "C-20 holds for a stricter move too");
}
