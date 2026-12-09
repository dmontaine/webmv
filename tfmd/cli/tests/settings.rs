// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Settings and state (storage step S5), through the `wmv` binary on COPIES of the format-1 fixture
//! (`cleanroom/fixtures/format1`, read and never written): the registry is the one table the page, the
//! documentation and the catalog's words are made from; the move takes every old key to its record (a
//! database's switches through the system database's holding record, in either order, and across a crash
//! between the two moves); a setting that does not read refuses the move; `wmv settings` refuses a
//! misspelt name and a value out of range, audits each change once, and exports and applies a `settings/1`
//! file; and the lock-out of the fixture is a lock after the move, kept off the user's record.

use crypto::SecretKey;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use store::{Access, RawFile};
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);
const BIN: &str = env!("CARGO_BIN_EXE_wmv");
const FIELD_MARK: u8 = 0x1D;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

// ---- the registry against the studio's words and the documentation ---------------------------------------

#[test]
fn every_setting_has_its_words_in_the_studios_catalog() {
    let catalog = std::fs::read_to_string(root().join("tfmd/console/i18n/en.json")).unwrap();
    let Json::Obj(top) = json::parse(&catalog).unwrap() else { panic!("the catalog is an object") };
    let Some((_, Json::Obj(items))) = top.into_iter().find(|(k, _)| k == "messages") else { panic!("the catalog has messages") };
    let has = |k: &str| items.iter().any(|(n, _)| n == k);
    for d in settings::ALL {
        assert!(has(&format!("{}.label", d.code())), "{} has no label in console/i18n/en.json", d.name);
        assert!(has(&format!("{}.help", d.code())), "{} has no help in console/i18n/en.json", d.name);
        if d.ty == settings::Ty::Bool {
            assert!(has(&format!("{}.onmeans", d.code())), "{} says nothing of what turning it on means", d.name);
        }
    }
    for k in ["audit.setting.changed", "audit.setting.changed_db", "audit.settings.held_released"] {
        assert!(has(k), "{} is missing: an audit entry the server writes would show as English text only", k);
    }
}

#[test]
fn the_table_in_the_documentation_is_the_one_the_registry_makes() {
    let page = std::fs::read_to_string(root().join("docs/api.md")).unwrap();
    let from = page.find("<!-- settings-table:begin -->\n").expect("the begin marker") + "<!-- settings-table:begin -->\n".len();
    let to = page.find("<!-- settings-table:end -->").expect("the end marker");
    assert_eq!(&page[from..to], settings::docs_table(), "docs/api.md holds a table that is not the registry's: `wmv settings table` prints it");
    // the second table, "Values by profile", between its own markers (names table C4, C-5)
    let from = page.find("<!-- settings-profile-table:begin -->\n").expect("the profile table's begin marker") + "<!-- settings-profile-table:begin -->\n".len();
    let to = page.find("<!-- settings-profile-table:end -->").expect("the profile table's end marker");
    assert_eq!(&page[from..to], settings::docs_profile_table(), "docs/api.md holds a Values by profile table that is not the registry's: `wmv settings table` prints it");
    // and the binary prints both: the settings table, a blank line, the profile table
    let o = Command::new(BIN).args(["settings", "table"]).output().unwrap();
    assert_eq!(text(&o.stdout), format!("{}\n{}", settings::docs_table(), settings::docs_profile_table()));
}

// ---- a copy of the fixture --------------------------------------------------------------------------------

struct Copy {
    root: PathBuf,
}

impl Copy {
    fn new() -> Option<Copy> {
        let src = root().join("cleanroom/fixtures/format1");
        if !src.join("data").is_dir() {
            eprintln!("the format-1 fixture is not at {}: the settings tests are skipped", src.display());
            return None;
        }
        let root = std::env::temp_dir().join(format!("tfmd-clisettings-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(root.join("data")).unwrap();
        for e in std::fs::read_dir(src.join("data")).unwrap() {
            let e = e.unwrap();
            // the fixture's databases are `NAME.tfmd`; a copy carries the current extension
            let name = e.file_name().to_string_lossy().into_owned();
            let target = match name.strip_suffix(".tfmd") {
                Some(stem) => format!("{}.wmv", stem),
                None => name,
            };
            std::fs::copy(e.path(), root.join("data").join(target)).unwrap();
        }
        std::fs::copy(src.join("master.hex"), root.join("master.hex")).unwrap();
        std::fs::set_permissions(root.join("master.hex"), std::fs::Permissions::from_mode(0o600)).unwrap();
        Some(Copy { root })
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn key_file(&self) -> PathBuf {
        self.root.join("master.hex")
    }

    fn file(&self, name: &str, ext: &str) -> PathBuf {
        self.data().join(format!("{}.{}", name, ext))
    }

    fn master(&self) -> SecretKey {
        db::master::load(&self.key_file()).unwrap()
    }

    fn db_key(&self, name: &str) -> SecretKey {
        db::keyfile::read_any(&db::Paths::of(&self.data().join(name)), &self.master()).unwrap().db_key().clone()
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(BIN);
        c.args(args).arg("--data-dir").arg(self.data()).arg("--key-file").arg(self.key_file());
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    /// Every file of the data directory with its bytes (the `.lock` files, which record a pid, left out).
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        let mut m = BTreeMap::new();
        for e in std::fs::read_dir(self.data()).unwrap() {
            let e = e.unwrap();
            let n = e.file_name().to_string_lossy().into_owned();
            if !e.path().is_dir() && !n.ends_with(".lock") {
                m.insert(n, std::fs::read(e.path()).unwrap());
            }
        }
        m
    }

    fn format_of(&self, name: &str) -> u32 {
        RawFile::open(&self.file(name, "wmv"), &self.db_key(name), Access::ReadOnly).unwrap().format().unwrap()
    }

    fn get(&self, name: &str, ks: u32, key: &[u8]) -> Option<Vec<u8>> {
        RawFile::open(&self.file(name, "wmv"), &self.db_key(name), Access::ReadOnly).unwrap().get(ks, key).unwrap()
    }

    /// Takes `main` and `blocker` out of the data directory: what is left is the system database alone.
    fn system_only(&self) {
        for n in ["main", "blocker"] {
            for e in std::fs::read_dir(self.data()).unwrap() {
                let p = e.unwrap().path();
                if p.file_name().unwrap().to_string_lossy().starts_with(&format!("{}.", n)) {
                    std::fs::remove_file(p).unwrap();
                }
            }
        }
    }

    /// Sets O2's time and datetime to the forms the new stored forms keep (the acceptance run does it with the
    /// old build; the records of ORDERS have no index on either field, so what is written here is what the old
    /// build would have written), and takes `blocker` away.
    fn main_without_its_refusal(&self) {
        for e in std::fs::read_dir(self.data()).unwrap() {
            let p = e.unwrap().path();
            if p.file_name().unwrap().to_string_lossy().starts_with("blocker.") {
                std::fs::remove_file(p).unwrap();
            }
        }
        let (path, key) = (self.file("main", "wmv"), self.db_key("main"));
        // ORDERS is keyspace 17 in format 1: id, then the record's fields from position 1
        let old = RawFile::open(&path, &key, Access::ReadOnly).unwrap().get(17, b"O2").unwrap().expect("the fixture's order O2");
        let mut cells: Vec<Vec<u8>> = old.split(|b| *b == FIELD_MARK).map(<[u8]>::to_vec).collect();
        assert!(cells[2].starts_with(b"07:05:00."), "OTIME of O2 is {:?}", text(&cells[2]));
        cells[2] = b"07:05:00".to_vec();
        cells[3] = b"2026-04-09T22:30:15".to_vec();
        let new = cells.join(&FIELD_MARK);
        RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(store::FORMAT).unwrap();
        {
            let s = store::SqlStore::open(&path, Some(&key)).unwrap();
            let mut b = store::Batch::new();
            b.put(17, b"O2", &new);
            store::Store::batch(&s, b).unwrap();
        }
        RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(1).unwrap();
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn parse(out: &Output) -> Json {
    json::parse(&text(&out.stdout)).unwrap_or_else(|e| panic!("{}: {}{}", e, text(&out.stdout), text(&out.stderr)))
}

fn member<'a>(j: &'a Json, k: &str) -> &'a Json {
    match j {
        Json::Obj(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v).unwrap_or_else(|| panic!("no {} in {}", k, j.to_text())),
        _ => panic!("not an object: {}", j.to_text()),
    }
}

// ---- the move -----------------------------------------------------------------------------------------------

/// What `settings export` must say of the fixture once `main` can move.
fn assert_the_fixtures_settings(doc: &Json) {
    assert_eq!(member(doc, "webmv"), &Json::Str("settings/1".into()));
    assert_eq!(member(doc, "system").to_text(), r#"{"elevate_window_seconds":600}"#, "the fixture's one system setting, and no default");
    let main = member(member(doc, "databases"), "main");
    for (k, v) in [("users_read_raw", Json::Bool(true)), ("apps_enabled", Json::Bool(true)), ("time_zone", Json::Str("+02:00".into()))] {
        assert_eq!(member(main, k), &v, "main {}", k);
    }
    // no default is listed
    for (k, v) in match main {
        Json::Obj(m) => m.clone(),
        _ => unreachable!(),
    } {
        let d = settings::find(&k).unwrap_or_else(|| panic!("{} is no setting", k));
        assert!(!d.is_default(&d.from_json(&v).unwrap()), "{} is listed with its delivered value", k);
    }
    assert_eq!(member(doc, "databases").to_text().matches("\"main\"").count(), 1);
}

#[test]
fn the_fixtures_settings_are_in_their_records_after_the_move_whichever_database_moves_first() {
    // the system database first (the usual order: the server opens it first), then main takes its switches from the holding record
    let Some(c) = Copy::new() else { return };
    c.main_without_its_refusal();
    let o = c.run(&["db", "migrate", "system"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    assert!(text(&o.stdout).contains("moved system"), "{}", text(&o.stdout));
    // the system database holds main's old switches, whole, until main has moved
    let held = c.get("system", store::ks::SETTINGS_HOLDING, b"main").expect("main's switches are held");
    let held = settings::legacy::decode_held(&held).unwrap();
    assert_eq!(held.database, "main");
    assert!(held.rows.iter().any(|(k, v)| k == "setting.db.main.users_read_raw" && v == "1"), "{:?}", held);
    assert_eq!(c.format_of("main"), 1);
    let o = c.run(&["db", "migrate", "--dry-run", "main"], &[]);
    let said = text(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}", said);
    assert!(said.contains("taken from the system database's holding record: 3 old row(s)"), "{}", said);
    let o = c.run(&["db", "migrate", "main"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    assert_eq!(c.format_of("main"), 3);
    // main's record is its own, in main; the key it came from is nowhere in main
    let rec = c.get("main", store::ks::DB_SETTINGS, settings::KEY).expect("main's settings record");
    let rec = settings::Overrides::decode(settings::Scope::Database, &rec).unwrap();
    assert_eq!(rec.get("users_read_raw"), Some(&settings::Value::Bool(true)));
    assert_eq!(rec.get("time_zone"), Some(&settings::Value::Text("+02:00".into())));
    assert!(c.get("main", store::ks::SYS_SETTINGS, settings::KEY).is_none(), "a database holds no system settings");
    // the system database's next open sees main at format 2 and releases what it held for it
    let o = c.run(&["settings", "export"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_the_fixtures_settings(&parse(&o));
    assert!(c.get("system", store::ks::SETTINGS_HOLDING, b"main").is_none(), "main moved: its switches are not held any longer");
    let o = c.run(&["settings", "show"], &[]);
    assert!(!text(&o.stdout).contains("still holds"), "{}", text(&o.stdout));
    // and the catalog reports the time zone as before
    let o = c.run(&["catalog", "show", "--db", "main"], &[]);
    assert!(text(&o.stdout).starts_with("{\"time_zone\":\"+02:00\""), "{}", text(&o.stdout));

    // main first, then the system database: the same settings
    let c = Copy::new().unwrap();
    c.main_without_its_refusal();
    let o = c.run(&["db", "migrate", "main"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    let o = c.run(&["settings", "export"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_the_fixtures_settings(&parse(&o));
    assert!(c.get("system", store::ks::SETTINGS_HOLDING, b"main").is_none(), "main had moved: the system database holds nothing for it");

    // the old keys are gone from every database: no keyspace holds more than one kind
    for name in ["system", "main"] {
        let f = RawFile::open(&c.file(name, "wmv"), &c.db_key(name), Access::ReadOnly).unwrap();
        for k in f.keyspaces().unwrap() {
            assert!(k.ks != 4 || name == "system", "{} has rows in the system settings keyspace", name);
        }
    }
}

#[test]
fn a_crash_between_the_move_of_the_system_database_and_a_databases_leaves_both_whole_and_the_next_open_finishes() {
    let Some(c) = Copy::new() else { return };
    c.main_without_its_refusal();
    let o = c.run(&["db", "migrate", "system"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let steps = text(&Command::new(BIN).args(["db", "migrate", "--list-steps"]).output().unwrap().stdout);
    assert!(steps.lines().any(|l| l.contains("hold")), "the crash point is listed: {}", steps);
    let before = c.snapshot();
    let o = c.run(&["db", "migrate", "main"], &[("WMV_TEST_CRASH_AT", "hold-pull")]);
    assert_eq!(o.status.signal(), Some(6), "the process was to abort at hold-pull: {:?} {}", o.status, text(&o.stderr));
    // system in format 2 holding main's switches; main exactly as it was, in format 1
    assert_eq!(c.format_of("system"), 3);
    assert_eq!(c.format_of("main"), 1);
    assert!(c.get("system", store::ks::SETTINGS_HOLDING, b"main").is_some());
    let after = c.snapshot();
    for n in after.keys().chain(before.keys()) {
        assert_eq!(after.get(n), before.get(n), "{} changed by a crash at hold-pull", n);
    }
    // the next open of main moves it and takes the switches
    let o = c.run(&["settings", "export"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_the_fixtures_settings(&parse(&o));
    assert_eq!(c.format_of("main"), 3);
    assert!(c.get("system", store::ks::SETTINGS_HOLDING, b"main").is_none());
}

#[test]
fn a_databases_switches_come_back_from_the_old_files_when_it_is_restored() {
    let Some(c) = Copy::new() else { return };
    c.main_without_its_refusal();
    for n in ["system", "main"] {
        let o = c.run(&["db", "migrate", n], &[]);
        assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    }
    // `db restore` rebuilds main from the old files and the live archive and compares it with the live file row by row:
    // the settings record is part of what must be equal, and the system database no longer holds the switches it came from
    let o = c.run(&["settings", "export"], &[]);
    assert_eq!(o.status.code(), Some(0));
    assert!(c.get("system", store::ks::SETTINGS_HOLDING, b"main").is_none());
    let o = c.run(&["db", "undo-migrate", "main", "--from", c.data().join("main.format1").to_str().unwrap(), "--out", c.root.join("main.restored.wmv").to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    assert!(text(&o.stdout).contains("equals the live data file"), "{}", text(&o.stdout));
}

#[test]
fn a_setting_that_does_not_read_refuses_the_move_and_a_key_nothing_reads_is_kept_not_lost() {
    let Some(c) = Copy::new() else { return };
    c.system_only();
    let (path, key) = (c.file("system", "wmv"), c.db_key("system"));
    let put = |rows: &[(&[u8], &[u8])]| {
        RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(store::FORMAT).unwrap();
        {
            let s = store::SqlStore::open(&path, Some(&key)).unwrap();
            let mut b = store::Batch::new();
            for (k, v) in rows {
                b.put(4, k, v);
            }
            store::Store::batch(&s, b).unwrap();
        }
        RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(1).unwrap();
    };
    // known settings with values that do not read: out of range, not a number, a switch that is neither 1 nor 0, an AI limit out of range
    put(&[
        (b"setting.session.idle_secs", b"0"),
        (b"setting.http.max_body", b"lots"),
        (b"setting.db.main.api_enabled", b"yes"),
    ]);
    let before = c.snapshot();
    let o = c.run(&["db", "migrate", "--dry-run", "system"], &[]);
    let said = text(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{}", said);
    for want in ["REFUSED", "setting.session.idle_secs", "session_idle_seconds", "setting.http.max_body", "setting.db.main.api_enabled", "1 or 0"] {
        assert!(said.contains(want), "{} is not in:\n{}", want, said);
    }
    let o = c.run(&["db", "migrate", "system"], &[]);
    assert_ne!(o.status.code(), Some(0));
    assert!(text(&o.stderr).contains("setting.session.idle_secs"), "{}", text(&o.stderr));
    assert_eq!(c.snapshot(), before, "a refused move changed a file");
    assert_eq!(c.format_of("system"), 1);

    // the same copy, the three corrected and others nothing reads: the move goes, and the rows are kept whole
    let c = Copy::new().unwrap();
    c.system_only();
    let (path, key) = (c.file("system", "wmv"), c.db_key("system"));
    RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(store::FORMAT).unwrap();
    {
        let s = store::SqlStore::open(&path, Some(&key)).unwrap();
        let mut b = store::Batch::new();
        b.put(4, b"setting.mystery.key", b"1");
        b.put(4, b"setting.signin.fail.ann", b"many");
        b.put(4, b"setting.session.idle_secs", b"1800");
        store::Store::batch(&s, b).unwrap();
    }
    RawFile::open(&path, &key, Access::ReadWrite).unwrap().set_format(1).unwrap();
    let o = c.run(&["db", "migrate", "system"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    assert!(text(&o.stdout).contains("2 value(s) quarantined"), "{}", text(&o.stdout));
    let mut kept = Vec::new();
    for want in ["setting.mystery.key", "setting.signin.fail.ann"] {
        let mut k = 4u32.to_be_bytes().to_vec();
        k.extend_from_slice(want.as_bytes());
        let row = c.get("system", store::ks::QUARANTINE, &k).unwrap_or_else(|| panic!("{} was not kept", want));
        kept.push(text(&row));
    }
    assert!(kept[0].contains("no part of WebMV reads"), "{}", kept[0]);
    assert!(kept[1].contains("not a number"), "{}", kept[1]);
    let o = c.run(&["settings", "show", "session_idle_seconds"], &[]);
    // P1: a by-profile setting reads its effective value and its source (a value stored before P1 is explicit: source set)
    assert_eq!(text(&o.stdout).trim(), "1800 (set)");
}

// ---- the lock-out -------------------------------------------------------------------------------------------

#[test]
fn the_fixtures_lock_out_is_a_lock_after_the_move_kept_off_the_users_record_and_unlock_clears_it() {
    let Some(c) = Copy::new() else { return };
    c.system_only();
    let o = c.run(&["user", "list"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let state = c.get("system", store::ks::SIGNIN_STATE, b"lockme").expect("lockme's lock-out is in SIGNIN_STATE");
    let lock = settings::state::decode_lock(settings::state::LockKind::Signin, &state).unwrap();
    assert!(lock.locked_until > 0, "{:?}", lock);
    let user = text(&c.get("system", store::ks::USERS, b"lockme").unwrap());
    assert!(!user.contains("locked_until"), "the user's record does not carry the lock-out: {}", user);
    // the second-factor steps of the fixture are in their keyspace, one record each
    let steps: Vec<String> = RawFile::open(&c.file("system", "wmv"), &c.db_key("system"), Access::ReadOnly)
        .unwrap()
        .page(store::ks::TOTP_STEPS, None, 100, 1 << 20)
        .unwrap()
        .into_iter()
        .map(|r| text(&r.key))
        .collect();
    assert_eq!(steps.len(), 2, "{:?}", steps);
    assert!(steps.iter().all(|k| k.starts_with("signin/") || k.starts_with("elev/")), "{:?}", steps);
    // the system reads it as a lock, and it survives a restart (a new open)
    let sys = auth::System::open(&c.data(), &c.master(), auth::Config::default()).unwrap();
    let u = sys.user("lockme").unwrap().unwrap();
    assert_eq!(u.locked_until, lock.locked_until);
    assert!(sys.users().unwrap().iter().any(|u| u.name == "lockme" && u.locked_until > 0));
    drop(sys);
    // the lock can only be seen as locked until it is cleared
    let o = c.run(&["user", "unlock", "lockme"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert!(c.get("system", store::ks::SIGNIN_STATE, b"lockme").is_none(), "unlock removes the record");
    let sys = auth::System::open(&c.data(), &c.master(), auth::Config::default()).unwrap();
    assert_eq!(sys.user("lockme").unwrap().unwrap().locked_until, 0);
}

// ---- `wmv settings` ------------------------------------------------------------------------------------------

#[test]
fn a_misspelt_name_and_a_value_out_of_range_are_refused_changing_nothing_and_a_change_is_one_audit_entry() {
    let Some(c) = Copy::new() else { return };
    c.system_only();
    assert_eq!(c.run(&["settings", "show"], &[]).status.code(), Some(0)); // the move
    // (the next successful open removes the key file the move kept as `.key.prev`)
    assert_eq!(c.run(&["settings", "show"], &[]).status.code(), Some(0));
    let before = c.snapshot();
    for (args, why) in [
        (vec!["settings", "set", "elevate_window_sec", "300"], "did you mean elevate_window_seconds?"),
        (vec!["settings", "set", "elevate_window_seconds", "0"], "a whole number of seconds, 1 to 86400"),
        (vec!["settings", "set", "elevate_window_seconds", "86401"], "1 to 86400"),
        (vec!["settings", "set", "elevate_window_seconds", "-5"], "1 to 86400"),
        (vec!["settings", "set", "elevate_window_seconds", "soon"], "1 to 86400"),
        (vec!["settings", "set", "users_read_raw", "true"], "is a database setting"),
        (vec!["settings", "set", "elevate_window_seconds", "300", "--db", "main"], "is a system setting"),
        (vec!["settings", "show", "no_such_setting"], "not a system setting"),
        (vec!["settings", "set", "ai_egress_base", "http://example.com:8180"], "on this machine"),
    ] {
        let o = c.run(&args, &[]);
        assert_eq!(o.status.code(), Some(1), "{:?}: {}{}", args, text(&o.stdout), text(&o.stderr));
        assert!(text(&o.stderr).contains(why), "{:?}: {}", args, text(&o.stderr));
    }
    assert_eq!(c.snapshot(), before, "a refused setting changed a file");

    // a change: one audit entry, old and new
    let o = c.run(&["settings", "set", "elevate_window_seconds", "300"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout).trim(), "elevate_window_seconds: 600 (set) -> 300 (set) (tighter)");
    let o = c.run(&["settings", "set", "elevate_window_seconds", "300"], &[]);
    assert!(text(&o.stdout).contains("already: nothing was changed"), "{}", text(&o.stdout));
    let o = c.run(&["settings", "set", "table_min_count", "9"], &[]);
    assert_eq!(text(&o.stdout).trim(), "table_min_count: 5 (delivered) -> 9 (tighter)");
    let o = c.run(&["settings", "reset", "elevate_window_seconds"], &[]);
    // P1 (R6, C-16): reset REMOVES the explicit value; the setting follows the profile
    assert_eq!(text(&o.stdout).trim(), "elevate_window_seconds: 300 (set) -> 900 (the profile's) (looser)");
    let o = c.run(&["settings", "show", "elevate_window_seconds"], &[]);
    assert_eq!(text(&o.stdout).trim(), "900 (the profile's)");
    // the record holds only what differs: table_min_count now, and the delivered elevate window is no override
    let rec = c.get("system", store::ks::SYS_SETTINGS, settings::KEY).unwrap();
    assert_eq!(text(&rec), r#"{"tfmd":"settings/1","scope":"system","overrides":{"table_min_count":9}}"#);
    let sys = auth::System::open(&c.data(), &c.master(), auth::Config::default()).unwrap();
    let entries: Vec<String> = sys.journals().audit.entries(0, 100_000).unwrap().into_iter().filter(|(_, e)| e.record_id == b"elevate_window_seconds" || e.record_id == b"table_min_count").map(|(_, e)| text(e.after.as_deref().unwrap_or(b""))).collect();
    assert_eq!(entries.len(), 3, "one audit entry for each change, none for the one that changed nothing: {:?}", entries);
    assert!(entries[0].contains("\"text\":\"elevate_window_seconds 300 (was 600)\"") && entries[0].contains("\"code\":\"setting.changed\""), "{}", entries[0]);
    assert!(entries[0].contains("\"old\":\"600\"") && entries[0].contains("\"new\":\"300\"") && entries[0].contains("\"direction\":\"tighter\""), "{}", entries[0]);
    assert!(entries[1].contains("table_min_count 9 (was 5)"), "{}", entries[1]);
    assert!(entries[2].contains("elevate_window_seconds 900 (was 300)") && entries[2].contains("looser"), "{}", entries[2]);
}

/// authz-b1 B3 as amended by C26: the fixture's `ann` is an administrator stored with no `admin_privileges` member; she reads as
/// holding all twelve, and no open path writes the member or an entry - after the move has settled, every command that opens the
/// system database leaves every file as it was, however often it runs.
#[test]
fn an_administrator_stored_before_the_privileges_reads_as_full_and_no_open_writes_anything() {
    let Some(c) = Copy::new() else { return };
    c.main_without_its_refusal();
    for n in ["system", "main"] {
        let o = c.run(&["db", "migrate", n], &[]);
        assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    }
    let key = c.key_file();
    let paths: Vec<Vec<String>> = vec![
        vec!["user".into(), "list".into()],
        vec!["settings".into(), "export".into()],
        vec!["token".into(), "list".into()],
        vec!["catalog".into(), "show".into(), "--db".into(), "main".into()],
        vec!["db".into(), "migrate".into(), "system".into()],
        vec!["db".into(), "migrate".into(), "main".into()],
    ];
    let run_all = |c: &Copy| {
        for p in &paths {
            let a: Vec<&str> = p.iter().map(String::as_str).collect();
            let o = c.run(&a, &[]);
            assert_eq!(o.status.code(), Some(0), "{:?}: {}{}", p, text(&o.stdout), text(&o.stderr));
        }
        let o = Command::new(BIN).args(["dump", "--catalog", "--key-file"]).arg(&key).arg(c.data().join("system")).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "dump: {}", text(&o.stderr));
    };
    // the first pass may write what the move of the fixture writes (the old keys' settlement); it never writes the member
    run_all(&c);
    let ann = c.get("system", store::ks::USERS, b"ann").expect("the fixture's ann");
    let ann = String::from_utf8_lossy(&ann).into_owned();
    assert!(ann.contains("\"admin\":true"), "{}", ann);
    assert!(!ann.contains("admin_privileges"), "an open wrote the member: {}", ann);
    let listed = text(&c.run(&["user", "list"], &[]).stdout);
    assert!(listed.lines().any(|l| l.starts_with("ann\t") && l.contains("admin")), "{}", listed);
    let after_first = c.snapshot();
    run_all(&c);
    run_all(&c);
    let after_more = c.snapshot();
    let changed: Vec<&String> = after_first.iter().filter(|(k, v)| after_more.get(*k) != Some(*v)).map(|(k, _)| k).collect();
    assert!(changed.is_empty() && after_first.len() == after_more.len(), "a later open wrote: {:?}", changed);
    for (name, bytes) in &after_more {
        if name.ends_with(".audit") {
            assert!(!String::from_utf8_lossy(bytes).contains("privileges_upgraded"));
        }
    }
}

#[test]
fn an_export_applies_to_nothing_and_a_changed_file_shows_its_plan_and_applies_only_with_apply() {
    let Some(c) = Copy::new() else { return };
    c.main_without_its_refusal();
    let file = c.root.join("settings.json");
    let o = c.run(&["settings", "export", "--out", file.to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    let exported = std::fs::read_to_string(&file).unwrap();
    assert_the_fixtures_settings(&json::parse(&exported).unwrap());
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // an existing file is never overwritten
    let o = c.run(&["settings", "export", "--out", file.to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), exported);
    // applying an export of the same system plans no change and writes nothing
    let before = c.snapshot();
    let o = c.run(&["settings", "apply", file.to_str().unwrap(), "--apply"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert!(text(&o.stdout).contains("no change"), "{}", text(&o.stdout));
    assert_eq!(c.snapshot(), before);

    // a changed file: the plan names each change and calls it tighter or looser
    let changed = c.root.join("changed.json");
    std::fs::write(&changed, r#"{"webmv":"settings/1","system":{"elevate_window_seconds":1200,"http_max_body":1048576},"databases":{"main":{"users_read_raw":true,"time_zone":"+02:00","apps_paused":true}}}"#).unwrap();
    let o = c.run(&["settings", "apply", changed.to_str().unwrap()], &[]);
    let plan = text(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}{}", plan, text(&o.stderr));
    for want in [
        "elevate_window_seconds: 600 (set) -> 1200 (set) (looser)",
        "http_max_body: 67108864 (delivered) -> 1048576 (tighter)",
        "apps_enabled in main: true -> false (delivered) (tighter)",
        "apps_paused in main: false (delivered) -> true (tighter)",
        "ai_enabled in main: true -> false (delivered) (tighter)",
        "nothing was changed: run it again with --apply",
    ] {
        assert!(plan.contains(want), "{} is not in:\n{}", want, plan);
    }
    assert!(!plan.contains("users_read_raw") && !plan.contains("time_zone"), "what does not change is not in the plan:\n{}", plan);
    assert_eq!(c.snapshot(), before, "the plan wrote a file");
    let o = c.run(&["settings", "apply", changed.to_str().unwrap(), "--apply"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stdout), text(&o.stderr));
    assert!(text(&o.stdout).contains("applied 5 change(s), each audited"), "{}", text(&o.stdout));
    let o = c.run(&["settings", "export"], &[]);
    let doc = parse(&o);
    assert_eq!(member(&doc, "system").to_text(), r#"{"elevate_window_seconds":1200,"http_max_body":1048576}"#);
    assert_eq!(member(member(&doc, "databases"), "main").to_text(), r#"{"apps_paused":true,"time_zone":"+02:00","users_read_raw":true}"#);
    // the same file again plans no change
    let o = c.run(&["settings", "apply", changed.to_str().unwrap()], &[]);
    assert!(text(&o.stdout).contains("no change"), "{}", text(&o.stdout));
    // and the exports round-trip
    let o = c.run(&["settings", "export", "--out", c.root.join("again.json").to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(0));
    let o = c.run(&["settings", "apply", c.root.join("again.json").to_str().unwrap()], &[]);
    assert!(text(&o.stdout).contains("no change"), "{}", text(&o.stdout));
    // the time zone is the catalog's too
    let o = c.run(&["catalog", "show", "--db", "main"], &[]);
    assert!(text(&o.stdout).starts_with("{\"time_zone\":\"+02:00\""));

    // a file with problems changes nothing and lists every one
    let bad = c.root.join("bad.json");
    std::fs::write(&bad, r#"{"webmv":"settings/1","system":{"elevate_window_sec":5,"http_max_body":5},"databases":{"nope":{"users_read_raw":true},"main":{"users_read_raw":"yes"}}}"#).unwrap();
    let before = c.snapshot();
    let o = c.run(&["settings", "apply", bad.to_str().unwrap(), "--apply"], &[]);
    let said = text(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{}", said);
    for want in ["nothing was changed", "did you mean elevate_window_seconds?", "http_max_body is a whole number of bytes", "users_read_raw is true or false"] {
        assert!(said.contains(want), "{} is not in:\n{}", want, said);
    }
    assert_eq!(c.snapshot(), before, "a refused file changed something");
    // a database the file names that is not there refuses the whole file (this one is otherwise good)
    let nodb = c.root.join("nodb.json");
    // (an export written before the rename, with the key "tfmd", is still read)
    std::fs::write(&nodb, r#"{"tfmd":"settings/1","system":{"elevate_window_seconds":60},"databases":{"nope":{"users_read_raw":true}}}"#).unwrap();
    let o = c.run(&["settings", "apply", nodb.to_str().unwrap(), "--apply"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stdout).contains("there is no database nope"), "{}", text(&o.stdout));
    assert_eq!(c.snapshot(), before, "the system's part was applied although the file was refused");
    // a file of another version is refused by name
    let v2 = c.root.join("v2.json");
    std::fs::write(&v2, r#"{"webmv":"settings/2"}"#).unwrap();
    let o = c.run(&["settings", "apply", v2.to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stdout).contains("this build reads settings/1"), "{}", text(&o.stdout));
}
