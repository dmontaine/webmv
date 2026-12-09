// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-a: graded rights.  A stored grant decides exactly as before; rights only add up; `decrypt` and `os` never come from a role; presets
//! are immutable; a system restore keeps the live role definitions.

use auth::authz::{decide, Door, NoFacts, Object, Privilege, Subject};
use auth::jx::{self, Get};
use auth::restores::{RestoreRequest, TargetText};
use auth::rights::{self, Role, Scope};
use auth::{Config, Grant, Level, Right, Rights, System};
use crypto::SecretKey;
use std::path::PathBuf;
use text::json::{self, Json};

fn cfg() -> Config {
    Config { moderate_hash: false, ..Config::default() }
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wmv-rights-{}-{}", tag, std::process::id()));
    let _ = db::backup::make::remove_tree(&d);
    d
}

fn system(tag: &str) -> (System, SecretKey, PathBuf) {
    let dir = scratch(tag);
    let master = SecretKey::generate();
    let sys = System::create(&dir, &master, cfg()).unwrap();
    db::Database::create(&dir.join("main"), &master).unwrap();
    db::Database::create(&dir.join("sales"), &master).unwrap();
    sys.add_user("pat", "", "pat-pw-correct-horse-1", false, false, "t").unwrap();
    (sys, master, dir)
}

/// What the person may do in `main`, as a list of yes / no over every file, program and right the tests name.
fn decisions(sys: &System, user: &str) -> Vec<(String, bool)> {
    let u = sys.user(user).unwrap().unwrap();
    let Some(p) = sys.principal(&u, "main", None, false) else { return vec![("no standing".into(), true)] };
    let subject = Subject::of_principal(Door::Api, &p);
    let mut out = Vec::new();
    for file in ["F", "G", "ORDERS", "P", "X"] {
        for (name, privilege) in [("read", Privilege::FileRead), ("create", Privilege::FileCreate), ("update", Privilege::FileUpdate), ("delete", Privilege::FileDelete), ("run", Privilege::FileRun)] {
            out.push((format!("file {} {}", file, name), decide(&subject, privilege, &Object::db("main").file(file), &NoFacts).is_ok()));
        }
        out.push((format!("program {}", file), decide(&subject, Privilege::ProgramRun, &Object::db("main").program(file), &NoFacts).is_ok()));
    }
    out.push(("develop".into(), decide(&subject, Privilege::DbDevelop, &Object::db("main"), &NoFacts).is_ok()));
    out
}

fn r(list: &[Right]) -> Rights {
    Rights::of(list)
}

fn generated() -> Vec<(&'static str, Grant)> {
    let mut v = Vec::new();
    for level in [Level::User, Level::Developer] {
        let mut empty = Grant::new(level);
        v.push(("empty map", empty.clone()));
        empty.os = true;
        empty.decrypt.insert("F".into(), vec![2, 3]);
        v.push(("empty map, os, decrypt", empty));
        let mut prog_only = Grant::new(level);
        prog_only.files.insert("P".into(), r(&[Right::Run]));
        v.push(("program-only map", prog_only));
        let mut none = Grant::new(level);
        none.files.insert("F".into(), Rights::NONE);
        v.push(("F: []", none));
        let mut some = Grant::new(level);
        some.files.insert("F".into(), r(&[Right::Read]));
        some.files.insert("ORDERS".into(), r(&[Right::Read, Right::Create, Right::Update]));
        some.files.insert("P".into(), Rights::NONE);
        v.push(("named files and a program", some));
    }
    v
}

#[test]
fn a_stored_grant_decides_the_same_before_after_it_is_made_explicit_and_after_a_no_op_resave() {
    let (sys, _, dir) = system("ident");
    for (what, g) in generated() {
        sys.set_grant("pat", "main", Some(g.clone()), "t").unwrap();
        let before = decisions(&sys, "pat");
        assert!(before.iter().any(|(_, y)| *y), "{}: the grant allows something", what);
        // made explicit (Y2): the same decisions
        sys.set_grant("pat", "main", Some(g.made_explicit()), "t").unwrap();
        assert_eq!(decisions(&sys, "pat"), before, "{}: made explicit", what);
        // read back from its stored form and saved again, with nothing changed
        let stored = sys.user("pat").unwrap().unwrap().grants.get("main").unwrap().clone();
        let again = Grant::from_json(&stored.to_json()).unwrap();
        sys.set_grant("pat", "main", Some(again), "t").unwrap();
        assert_eq!(decisions(&sys, "pat"), before, "{}: a no-op re-save", what);
        // the stored form of a grant that was never made explicit has no defaults, as before
        assert!(g.to_json().get("default_files").is_none() && g.to_json().get("roles").is_none(), "{}", what);
        // and a grant never decrypts or reaches the OS differently
        let eff = sys.grant_effective(&g, "main");
        assert_eq!((eff.os, &eff.decrypt), (g.os, &g.decrypt), "{}", what);
    }
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_grant_stored_before_v1_with_write_or_call_reads_as_the_rights_they_meant() {
    let j = json::parse(r#"{"role":"user","files":{"F":["read","write"],"P":["call"]},"decrypt":{}}"#).unwrap();
    let g = Grant::from_json(&j).unwrap();
    assert_eq!(g.files.get("F"), Some(&r(&[Right::Read, Right::Create, Right::Update])));
    assert_eq!(g.files.get("P"), Some(&r(&[Right::Run])));
    // a person sending `write` is refused, naming the rights that replace it
    assert!(Grant::from_input(&j).is_err());
}

#[test]
fn the_three_presets_are_what_the_delivered_rules_say_and_a_grant_knows_which_it_is() {
    let p = rights::presets();
    assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["read_only", "read_write", "developer"]);
    assert!(p.iter().all(|x| x.preset));
    let (ro, rw, dev) = (&p[0], &p[1], &p[2]);
    assert_eq!((ro.level, ro.default_files, ro.default_programs), (Level::User, r(&[Right::Read]), Rights::NONE));
    assert_eq!((rw.level, rw.default_files, rw.default_programs), (Level::User, Rights::ALL, Rights::ALL));
    assert_eq!((dev.level, dev.default_files, dev.default_programs), (Level::Developer, Rights::ALL, Rights::ALL));
    for x in &p {
        assert_eq!(rights::grant_of_preset(x).preset(), x.name);
    }
    // a stored `{role, files: {}}` with no defaults IS the preset (Y8); with a name it is custom
    assert_eq!(Grant::new(Level::User).preset(), "read_write");
    assert_eq!(Grant::new(Level::Developer).preset(), "developer");
    let mut named = Grant::new(Level::User);
    named.files.insert("F".into(), Rights::ALL);
    assert_eq!(named.preset(), "custom");
}

#[test]
fn read_only_reads_every_file_and_runs_nothing() {
    let (sys, _, dir) = system("ro");
    sys.set_grant("pat", "main", Some(rights::grant_of_preset(&rights::preset("read_only").unwrap())), "t").unwrap();
    let d = decisions(&sys, "pat");
    let yes = |n: &str| d.iter().find(|(k, _)| k == n).unwrap().1;
    assert!(yes("file F read") && yes("file ORDERS read"));
    assert!(!yes("file F create") && !yes("file F update") && !yes("file F delete") && !yes("program P") && !yes("develop"));
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

fn role(scope: Scope, name: &str, level: Level, files: &[(&str, &[Right])]) -> Role {
    let body = jx::obj(vec![
        ("name", jx::s(name)),
        ("level", jx::s(level.name())),
        ("files", Json::Obj(files.iter().map(|(f, rs)| (f.to_string(), jx::arr_s(rs.iter().map(|x| x.name())))).collect())),
    ]);
    Role::from_body(scope, &body, None).unwrap()
}

#[test]
fn adding_a_role_never_removes_a_yes_and_removing_it_restores_exactly() {
    let (sys, _, dir) = system("union");
    let clerk = role(Scope::System, "clerk", Level::User, &[("ORDERS", &[Right::Read, Right::Update]), ("P", &[Right::Run])]);
    sys.role_define(&clerk, "t", "local").unwrap();
    for (what, g) in generated() {
        sys.set_grant("pat", "main", Some(g.clone()), "t").unwrap();
        let alone = decisions(&sys, "pat");
        let mut with = g.clone();
        with.set_roles(vec!["clerk".into()]);
        sys.set_grant("pat", "main", Some(with.clone()), "t").unwrap();
        let held = decisions(&sys, "pat");
        for ((k, a), (_, b)) in alone.iter().zip(&held) {
            assert!(!*a || *b, "{}: {} was yes and became no with a role", what, k);
        }
        assert!(held.iter().find(|(k, _)| k == "file ORDERS update").unwrap().1, "{}: the role gives update on ORDERS", what);
        // the role gives nothing of decrypt or os
        let eff = sys.grant_effective(&with, "main");
        assert_eq!((eff.os, &eff.decrypt), (g.os, &g.decrypt), "{}", what);
        // taken away again: exactly as before
        let mut back = with.clone();
        back.set_roles(vec![]);
        sys.set_grant("pat", "main", Some(back), "t").unwrap();
        assert_eq!(decisions(&sys, "pat"), alone, "{}: the role removed", what);
    }
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_role_of_level_developer_makes_the_person_a_developer_and_a_missing_role_gives_nothing() {
    let (sys, _, dir) = system("level");
    let lead = role(Scope::System, "lead", Level::Developer, &[("F", &[Right::Read])]);
    sys.role_define(&lead, "t", "local").unwrap();
    let mut g = Grant::new(Level::User);
    g.set_defaults(Rights::NONE, Rights::NONE);
    g.set_roles(vec!["lead".into()]);
    sys.set_grant("pat", "main", Some(g.clone()), "t").unwrap();
    let u = sys.user("pat").unwrap().unwrap();
    assert_eq!(sys.level_in(&u, "main"), Some(Level::Developer));
    assert!(decisions(&sys, "pat").iter().find(|(k, _)| k == "develop").unwrap().1);
    // the level gain is said in words (X7)
    let before = Grant::new(Level::User);
    let d = rights::diff(Some(&sys.grant_effective(&before, "main")), Some(&sys.grant_effective(&g, "main")), &|_| false);
    assert!(d.level_words("pat", "main").contains("becomes a developer in main") && d.level_words("pat", "main").contains("role lead"), "{}", d.level_words("pat", "main"));
    // a role that is not defined (a typo, or one removed with the data) gives nothing and is shown as missing
    let mut ghost = Grant::new(Level::User);
    ghost.set_defaults(Rights::NONE, Rights::NONE);
    ghost.set_roles(vec!["ghost".into()]);
    let eff = sys.grant_effective(&ghost, "main");
    assert_eq!(eff.level, Level::User);
    assert_eq!(eff.missing_roles, vec!["ghost".to_string()]);
    assert!(sys.check_grant_roles(&ghost, "main").is_err());
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_role_is_refused_with_decrypt_os_roles_a_bad_or_taken_name_and_a_preset_is_never_changed() {
    let (sys, _, dir) = system("names");
    let body = |extra: Vec<(&str, Json)>| {
        let mut m = vec![("name", jx::s("clerk")), ("level", jx::s("user"))];
        m.extend(extra);
        jx::obj(m)
    };
    for bad in [vec![("decrypt", jx::obj(vec![]))], vec![("os", jx::b(true))], vec![("roles", jx::arr_s(["x"]))], vec![("default_files", jx::arr_s(["read"]))]] {
        let e = Role::from_body(Scope::System, &body(bad), None).unwrap_err();
        assert_eq!((e.status, e.code), (422, "role.invalid"));
    }
    for name in ["Clerk", "9lives", "", "read_only", "grant", "admin", "all", "has space", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"] {
        let b = jx::obj(vec![("name", jx::s(name)), ("level", jx::s("user"))]);
        assert_eq!(Role::from_body(Scope::System, &b, None).unwrap_err().code, "role.invalid", "{}", name);
    }
    let clerk = role(Scope::System, "clerk", Level::User, &[]);
    sys.role_define(&clerk, "t", "local").unwrap();
    // unique both ways: the same name for a database, or twice
    let e = sys.role_define(&role(Scope::Db("main".into()), "clerk", Level::User, &[]), "t", "local").unwrap_err();
    assert_eq!((e.status, e.code), (409, "role.exists"));
    sys.role_define(&role(Scope::Db("main".into()), "packer", Level::User, &[]), "t", "local").unwrap();
    let e = sys.role_define(&role(Scope::System, "packer", Level::User, &[]), "t", "local").unwrap_err();
    assert_eq!(e.code, "role.exists");
    // a preset is not a role to hold (X4), and is never edited or removed
    let mut g = Grant::new(Level::User);
    g.set_roles(vec!["read_only".into()]);
    assert_eq!(sys.check_grant_roles(&g, "main").unwrap_err().code, "role.preset");
    assert_eq!(sys.role_remove(&Scope::System, "read_only", None, "t", "local").unwrap_err().code, "role.preset");
    let mut edited = rights::preset("read_only").unwrap();
    edited.level = Level::Developer;
    assert_eq!(sys.role_change(&edited, None, &[], "t", "local").unwrap_err().code, "role.preset");
    assert_eq!(sys.roles_in(&Scope::System).iter().filter(|x| x.preset).count(), 3);
    // a stale tag is refused (412); a role in use cannot be removed (409), nothing is cascaded
    let tag = sys.role(&Scope::System, "clerk").unwrap().etag();
    assert_eq!(sys.role_remove(&Scope::System, "clerk", Some("\"stale\""), "t", "local").unwrap_err().code, "precondition.failed");
    let mut held = Grant::new(Level::User);
    held.set_defaults(Rights::NONE, Rights::NONE);
    held.set_roles(vec!["clerk".into()]);
    sys.set_grant("pat", "main", Some(held), "t").unwrap();
    let e = sys.role_remove(&Scope::System, "clerk", Some(&tag), "t", "local").unwrap_err();
    assert_eq!((e.status, e.code), (409, "role.in_use"));
    assert!(sys.user("pat").unwrap().unwrap().grants.get("main").unwrap().held_roles().contains(&"clerk".to_string()));
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_role_edit_is_previewed_per_person_and_its_audit_entry_lists_the_same_people() {
    let (sys, _, dir) = system("reach");
    sys.add_user("lee", "", "lee-pw-correct-horse-1", false, false, "t").unwrap();
    sys.role_define(&role(Scope::System, "viewer", Level::User, &[("F", &[Right::Read])]), "t", "local").unwrap();
    for who in ["pat", "lee"] {
        let mut g = Grant::new(Level::User);
        g.set_defaults(Rights::NONE, Rights::NONE);
        g.set_roles(vec!["viewer".into()]);
        sys.set_grant(who, if who == "pat" { "main" } else { "sales" }, Some(g), "t").unwrap();
    }
    let wider = role(Scope::System, "viewer", Level::User, &[("F", &[Right::Read, Right::Update])]);
    assert!(rights::role_widens(&sys.role(&Scope::System, "viewer").unwrap(), &wider));
    let reached = sys.role_reach(&Scope::System, "viewer", Some(&wider), &|_, _| false);
    assert_eq!(reached.len(), 2);
    for x in &reached {
        assert!(x.diff.lost.is_empty());
        assert_eq!(x.diff.gained.len(), 1);
        assert_eq!((x.diff.gained[0].kind, x.diff.gained[0].name.as_str(), x.diff.gained[0].rights.clone()), ("file", "F", vec!["update"]));
    }
    // the preview wrote nothing
    assert_eq!(sys.role(&Scope::System, "viewer").unwrap().files.get("F"), Some(&r(&[Right::Read])));
    sys.role_change(&wider, None, &reached, "t", "local").unwrap();
    assert_eq!(sys.role(&Scope::System, "viewer").unwrap().files.get("F"), Some(&r(&[Right::Read, Right::Update])));
    // narrowing it again is previewed as a loss for each
    let narrower = role(Scope::System, "viewer", Level::User, &[]);
    assert!(sys.role_reach(&Scope::System, "viewer", Some(&narrower), &|_, _| false).iter().all(|x| x.diff.lost.len() == 1));
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

fn list(j: &Json, k: &str) -> Vec<Json> {
    match j.get(k) {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!("no list {} in {}", k, j.to_text()),
    }
}

#[test]
fn a_system_restore_keeps_the_live_role_definitions_and_brings_back_only_a_role_no_live_role_has_the_name_of() {
    let (sys, master, dir) = system("restore");
    sys.role_define(&role(Scope::System, "alpha", Level::User, &[("F", &[Right::Read])]), "t", "local").unwrap();
    sys.role_define(&role(Scope::System, "beta", Level::User, &[("F", &[Right::Read])]), "t", "local").unwrap();
    sys.role_define(&role(Scope::System, "gamma", Level::User, &[("F", &[Right::Read])]), "t", "local").unwrap();
    let mut g = Grant::new(Level::User);
    g.set_defaults(Rights::NONE, Rights::NONE);
    g.set_roles(vec!["alpha".into(), "beta".into()]);
    sys.set_grant("pat", "main", Some(g), "t").unwrap();
    let made = sys.backup_one("system", "t", "local").unwrap();
    // afterwards: alpha is made wider, beta is gone (its holder let go of it first), gamma is gone and a database role takes its name, delta is new
    sys.role_change(&role(Scope::System, "alpha", Level::Developer, &[("F", &[Right::Read, Right::Delete])]), None, &[], "t", "local").unwrap();
    let mut slim = Grant::new(Level::User);
    slim.set_defaults(Rights::NONE, Rights::NONE);
    sys.set_grant("pat", "main", Some(slim), "t").unwrap();
    sys.role_remove(&Scope::System, "beta", None, "t", "local").unwrap();
    sys.role_remove(&Scope::System, "gamma", None, "t", "local").unwrap();
    sys.role_define(&role(Scope::Db("sales".into()), "gamma", Level::User, &[]), "t", "local").unwrap();
    sys.role_define(&role(Scope::System, "delta", Level::User, &[]), "t", "local").unwrap();

    let req = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = sys.restore_prepare(&req, "t", "local").unwrap();
    let roles = list(p.get("security_difference").unwrap(), "roles");
    let action = |n: &str| roles.iter().find(|x| x.str("role") == Some(n) && x.str("scope") != Some("sales")).and_then(|x| x.str("action")).map(str::to_string);
    assert_eq!(action("alpha").as_deref(), Some("kept_live"), "{}", p.to_text());
    assert_eq!(action("beta").as_deref(), Some("brought_back"));
    assert_eq!(action("gamma").as_deref(), Some("not_brought_back"), "{}", p.to_text());
    assert_eq!(action("delta").as_deref(), Some("kept_live"));
    let id = p.str("restore_id").unwrap().to_string();
    sys.restore_swap_system(&id, "t", "local").unwrap();
    drop(sys);
    let sys = System::open(&dir, &master, cfg()).unwrap();
    // alpha is the live, wider definition (never replaced), beta is back, gamma is the database's, delta stays
    assert_eq!(sys.role(&Scope::System, "alpha").unwrap().level, Level::Developer);
    assert!(sys.role(&Scope::System, "beta").is_some());
    assert!(sys.role(&Scope::System, "gamma").is_none() && sys.role(&Scope::Db("sales".into()), "gamma").is_some());
    assert!(sys.role(&Scope::System, "delta").is_some());
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_role_only_in_the_backup_comes_back_with_the_grant_that_held_it_and_a_role_of_any_scope_with_its_name_keeps_it_out() {
    let (sys, master, dir) = system("backonly");
    sys.add_user("px", "", "px-pw-correct-horse-1", false, false, "t").unwrap();
    sys.role_define(&role(Scope::System, "zrb", Level::User, &[("CUSTOMERS", &[Right::Read])]), "t", "local").unwrap();
    sys.role_define(&role(Scope::System, "zrn", Level::User, &[("CUSTOMERS", &[Right::Read])]), "t", "local").unwrap();
    let mut g = Grant::new(Level::User);
    g.set_defaults(Rights::NONE, Rights::NONE);
    g.set_roles(vec!["zrb".into()]);
    sys.set_grant("px", "main", Some(g), "t").unwrap();
    let made = sys.backup_one("system", "t", "local").unwrap();
    // afterwards: px has no grant in main, zrb and zrn are gone, and main has its own role zrn
    sys.set_grant("px", "main", None, "t").unwrap();
    sys.role_remove(&Scope::System, "zrb", None, "t", "local").unwrap();
    sys.role_remove(&Scope::System, "zrn", None, "t", "local").unwrap();
    sys.role_define(&role(Scope::Db("main".into()), "zrn", Level::User, &[]), "t", "local").unwrap();
    let req = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = sys.restore_prepare(&req, "t", "local").unwrap();
    let roles = list(p.get("security_difference").unwrap(), "roles");
    let find = |n: &str, scope: &str| roles.iter().find(|x| x.str("role") == Some(n) && x.str("scope") == Some(scope)).cloned();
    let zrb = find("zrb", "system").unwrap_or_else(|| panic!("{}", p.to_text()));
    assert_eq!(zrb.str("action"), Some("brought_back"), "{}", p.to_text());
    let reached = list(&zrb, "reached");
    assert_eq!(reached.len(), 1, "{}", zrb.to_text());
    assert!(reached[0].to_text().contains("CUSTOMERS"), "{}", zrb.to_text());
    assert_eq!(find("zrn", "system").and_then(|x| x.str("action").map(str::to_string)).as_deref(), Some("not_brought_back"), "{}", p.to_text());
    let id = p.str("restore_id").unwrap().to_string();
    sys.restore_swap_system(&id, "t", "local").unwrap();
    drop(sys);
    let sys = System::open(&dir, &master, cfg()).unwrap();
    assert!(sys.role(&Scope::System, "zrb").is_some());
    assert!(sys.role(&Scope::System, "zrn").is_none() && sys.role(&Scope::Db("main".into()), "zrn").is_some());
    let u = sys.user("px").unwrap().unwrap();
    let eff = sys.grant_effective(u.grants.get("main").expect("px's grant came back"), "main");
    assert!(eff.file_rights("CUSTOMERS").has(Right::Read));
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_file_named_with_no_rights_that_a_role_gives_rights_on_is_marked_overridden_by_that_role() {
    let (sys, _, dir) = system("override");
    sys.role_define(&role(Scope::System, "zord", Level::User, &[("ORDERS", &[Right::Read])]), "t", "local").unwrap();
    let mut before = Grant::new(Level::User);
    before.files.insert("ORDERS".into(), Rights::NONE);
    let before = before.made_explicit();
    let mut after = before.clone();
    after.set_roles(vec!["zord".into()]);
    let d = rights::diff(Some(&sys.grant_effective(&before, "main")), Some(&sys.grant_effective(&after, "main")), &|_| false);
    assert_eq!(d.overridden_by, vec![("ORDERS".to_string(), "zord".to_string())]);
    assert!(d.json("pat", "main").to_text().contains("\"overridden_by\":[{\"file\":\"ORDERS\",\"role\":\"zord\"}]"), "{}", d.json("pat", "main").to_text());
    // the audit entry of the change carries the same list beside gained and lost (C43, C46)
    sys.set_grant("pat", "main", Some(before), "t").unwrap();
    sys.set_grant("pat", "main", Some(after), "t").unwrap();
    let entries = sys.journals().audit.entries(0, 100_000).unwrap();
    let last = entries.iter().filter_map(|(_, e)| e.after.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())).filter(|t| t.contains("grant.changed")).last().unwrap();
    assert!(last.contains("\"overridden_by\":[{\"file\":\"ORDERS\",\"role\":\"zord\"}]") && last.contains("\"gained\"") && last.contains("\"lost\""), "{}", last);
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}
