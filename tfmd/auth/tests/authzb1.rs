// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-b1: the admin role as a set of twelve privileges - the model, the upgrade of a stored record, the last-holder guard
//! (W8, C11), and what `decide` asks of a partial administrator (B6, C1, C3, W1, W2).

use auth::authz::{admin_or, decide, Door, NoFacts, Object, Privilege, Subject};
use auth::jx::Get;
use auth::{AdminNeed, AdminPrivilege as P, AdminSet, Config, Grant, Level, System, User, LAST_HOLDER};
use crypto::SecretKey;
use std::path::PathBuf;
use text::json::Json;

fn sys(tag: &str) -> System {
    let dir = PathBuf::from(format!("/tmp/wmv-azb1-{}-{}", tag, std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    System::create(&dir, &SecretKey::generate(), Config { moderate_hash: false, ..Config::default() }).unwrap()
}

const PW: &str = "a-long-sign-in-password";
const APW: &str = "a-different-admin-password";

/// A person with the set, an admin password and a second factor (a usable holder when the set has admin_grants_admin).
fn person(s: &System, name: &str, set: AdminSet, usable: bool) {
    s.add_user(name, "", PW, false, false, "t").unwrap();
    if !set.is_empty() {
        s.set_admin_privileges(name, set, "t", "local", "local", None).unwrap();
    }
    if usable {
        s.set_admin_password(name, APW, "t").unwrap();
        s.set_totp(name, &System::new_totp_secret(), "t").unwrap();
    }
}

fn user(s: &System, name: &str) -> User {
    s.user(name).unwrap().unwrap()
}

#[test]
fn the_admin_role_is_all_twelve_and_admin_is_derived() {
    let s = sys("full");
    s.add_user("ann", "", PW, true, false, "t").unwrap();
    let a = user(&s, "ann");
    assert!(a.admin && a.admin_privileges.is_full() && a.admin_privileges.names().len() == 12);
    assert_eq!(a.admin_privileges.preset_name(), "full_admin");
    s.set_admin_privileges("ann", AdminSet::of(&[P::AuditRead]), "t", "local", "local", None).unwrap();
    let a = user(&s, "ann");
    assert!(a.admin && a.admin_privileges.preset_name() == "auditor");
    s.set_admin_privileges("ann", AdminSet::of(&[P::AuditRead, P::UsersAdmin]), "t", "local", "local", None).unwrap();
    assert_eq!(user(&s, "ann").admin_privileges.preset_name(), "custom");
    s.set_admin_privileges("ann", AdminSet::NONE, "t", "local", "local", None).unwrap();
    let a = user(&s, "ann");
    assert!(!a.admin && a.admin_privileges.is_empty() && a.admin_hash.is_none());
    // the old form: role admin = all twelve, none = none
    s.set_admin_role("ann", true, "t").unwrap();
    assert!(user(&s, "ann").admin_privileges.is_full());
    s.set_admin_role("ann", false, "t").unwrap();
    assert!(!user(&s, "ann").admin);
}

#[test]
fn a_record_from_before_the_privileges_reads_as_full_and_an_unknown_name_is_refused() {
    let old = text::json::parse(r#"{"name":"ann","display":"ann","hash":"h","state":"active","created":1,"last_signin":0,"admin":true}"#).unwrap();
    let u = User::from_json(&old, false).unwrap();
    assert!(u.admin && u.admin_privileges.is_full());
    let none = text::json::parse(r#"{"name":"bob","display":"bob","hash":"h","state":"active","created":1,"last_signin":0,"admin":false}"#).unwrap();
    assert!(User::from_json(&none, false).unwrap().admin_privileges.is_empty());
    let bad = text::json::parse(r#"{"name":"cy","display":"cy","hash":"h","state":"active","created":1,"last_signin":0,"admin":true,"admin_privileges":["users_admin","root"]}"#).unwrap();
    assert!(User::from_json(&bad, false).is_err());
    // what is stored round-trips
    let again = User::from_json(&u.to_json(), false).unwrap();
    assert_eq!(again.admin_privileges, AdminSet::FULL);
    assert!(matches!(u.to_json().get("admin_privileges"), Some(Json::Arr(a)) if a.len() == 12));
}

#[test]
fn a_service_user_never_holds_a_privilege() {
    let s = sys("svc");
    person(&s, "ann", AdminSet::FULL, true);
    s.add_service_user("bot", "", "ann", "t").unwrap();
    assert!(s.set_admin_privileges("bot", AdminSet::of(&[P::AuditRead]), "t", "local", "local", None).is_err());
}

#[test]
fn the_last_usable_holder_is_never_taken_away() {
    let s = sys("guard");
    person(&s, "ann", AdminSet::FULL, true);
    // bob holds the privilege but has no admin password and no second factor: not a usable holder
    person(&s, "bob", AdminSet::FULL, false);
    let refused = |r: Result<(), String>| {
        let e: String = r.err().expect("refused");
        assert!(e.starts_with(LAST_HOLDER), "{}", e);
    };
    refused(s.set_admin_privileges("ann", AdminSet::of(&[P::AuditRead]), "t", "local", "local", None).map(|_| ()));
    refused(s.set_admin_privileges("ann", AdminSet::NONE, "t", "local", "local", None).map(|_| ()));
    refused(s.set_admin_role("ann", false, "t"));
    refused(s.set_locked("ann", true, "t"));
    refused(s.remove_user("ann", "t", "local").map(|_| ()));
    refused(s.reset_totp("ann", "t"));
    refused(s.reset_admin_password("ann", "t"));
    // nothing was stored
    let a = user(&s, "ann");
    assert!(a.admin_privileges.is_full() && a.totp.is_some() && a.admin_hash.is_some() && a.state == auth::State::Active);
    // changing the admin password to a new one is not a clearing (C11)
    s.set_admin_password("ann", "yet-another-admin-password", "t").unwrap();
    // narrowing to another set that still holds admin_grants_admin is fine
    s.set_admin_privileges("ann", AdminSet::of(&[P::AdminGrantsAdmin]), "t", "local", "local", None).unwrap();
    // give bob a way to be usable, then ann may go
    s.set_admin_password("bob", APW, "t").unwrap();
    s.set_totp("bob", &System::new_totp_secret(), "t").unwrap();
    s.set_admin_privileges("ann", AdminSet::NONE, "t", "local", "local", None).unwrap();
    // now bob is the last one
    refused(s.set_locked("bob", true, "t"));
    refused(s.remove_user("bob", "t", "local").map(|_| ()));
}

#[test]
fn a_store_with_no_usable_holder_is_not_frozen() {
    let s = sys("nofreeze");
    person(&s, "ann", AdminSet::FULL, false);
    s.set_admin_privileges("ann", AdminSet::NONE, "t", "local", "local", None).unwrap();
    s.add_user("bob", "", PW, true, false, "t").unwrap();
    s.set_locked("bob", true, "t").unwrap();
    s.remove_user("bob", "t", "local").unwrap();
    assert!(user(&s, "bob").admin_privileges.is_empty());
}

fn elevated_subject<'a>(u: &'a User) -> Subject<'a> {
    Subject::request(Door::Api, u, None, true)
}

#[test]
fn a_partial_administrator_is_refused_by_privilege_and_the_order_is_token_role_mode_privilege() {
    let s = sys("decide");
    person(&s, "pat", AdminSet::of(&[P::AuditRead]), false);
    person(&s, "nobody", AdminSet::NONE, false);
    let pat = user(&s, "pat");
    let obj = |p: P| Object::db("").admin(AdminNeed::One(p));
    // the privilege it holds
    assert!(decide(&elevated_subject(&pat), Privilege::SystemAdmin, &obj(P::AuditRead), &NoFacts).is_ok());
    assert!(decide(&elevated_subject(&pat), Privilege::SystemAdmin, &Object::db("").admin(AdminNeed::Any), &NoFacts).is_ok());
    // one it does not (C1): 403 permission.denied, reason privilege, named
    let d = decide(&elevated_subject(&pat), Privilege::SystemAdmin, &obj(P::UsersAdmin), &NoFacts).unwrap_err();
    assert_eq!((d.status, d.code, d.reason, d.privilege), (403, "permission.denied", Some("privilege"), Some("users_admin")));
    assert_eq!(d.detail, "This needs the admin privilege users_admin.");
    // a door that asks all twelve (C3), and the closed default of an unmapped door
    let d = decide(&elevated_subject(&pat), Privilege::SystemAdmin, &Object::db("").admin(AdminNeed::All), &NoFacts).unwrap_err();
    assert_eq!((d.reason, d.privilege), (Some("privilege"), Some("all")));
    assert_eq!(d.detail, "This needs every admin privilege (Full administrator).");
    let d = decide(&elevated_subject(&pat), Privilege::SystemAdmin, &Object::db(""), &NoFacts).unwrap_err();
    assert_eq!(d.privilege, Some("all"));
    // not in admin mode: today's answer, whatever the privilege
    let d = decide(&Subject::request(Door::Api, &pat, None, false), Privilege::SystemAdmin, &obj(P::UsersAdmin), &NoFacts).unwrap_err();
    assert_eq!(d.reason, Some("admin_mode"));
    // no privilege: today's answer
    let nobody = user(&s, "nobody");
    let d = decide(&elevated_subject(&nobody), Privilege::SystemAdmin, &obj(P::AuditRead), &NoFacts).unwrap_err();
    assert_eq!((d.reason, d.detail.as_str()), (Some("role"), "This needs the admin role."));
    // a token never carries a privilege
    let t = auth::Token { id: "t1".into(), name: "t".into(), user: "pat".into(), db: "main".into(), role: Level::Developer, created: 0, expires: 0, revoked: false, hash: String::new(), key_gen: 1, scopes: vec!["read".into()], oauth: None };
    let d = decide(&Subject::request(Door::Api, &pat, Some(&t), true), Privilege::SystemAdmin, &obj(P::AuditRead), &NoFacts).unwrap_err();
    assert_eq!(d.reason, Some("role"));
}

#[test]
fn the_admin_arm_of_a_developer_or_admin_route_is_taken_only_by_all_twelve() {
    let s = sys("arm");
    person(&s, "full", AdminSet::FULL, false);
    person(&s, "part", AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin, P::AdminGrantsAdmin, P::SettingsAdmin, P::KeysAdmin, P::AuditRead, P::BackupMake, P::BackupRestore, P::DbCreateDrop, P::TrustAdmin, P::Breakglass]), false);
    let (full, part) = (user(&s, "full"), user(&s, "part"));
    assert_eq!(admin_or(&elevated_subject(&full), Privilege::DbDevelop), Privilege::DbAdmin);
    assert_eq!(admin_or(&elevated_subject(&part), Privilege::DbDevelop), Privilege::DbDevelop);
    assert_eq!(admin_or(&Subject::request(Door::Api, &full, None, false), Privilege::DbDevelop), Privilege::DbDevelop);
}

#[test]
fn the_inner_checks_ask_a_named_privilege_of_the_live_set() {
    let s = sys("inner");
    person(&s, "bg", AdminSet::of(&[P::Breakglass]), false);
    person(&s, "other", AdminSet::of(&[P::AuditRead]), false);
    person(&s, "trust", AdminSet::of(&[P::TrustAdmin]), false);
    for n in ["bg", "other", "trust"] {
        let mut u = user(&s, n);
        u.grants.insert("main".into(), Grant::new(Level::Developer));
        let _ = u;
    }
    let ask = |name: &str, privilege: Privilege| -> Result<(), auth::authz::Denied> {
        let mut u = user(&s, name);
        u.grants.insert("main".into(), Grant::new(Level::Developer));
        let p = s.principal(&u, "main", None, true).expect("a principal");
        decide(&Subject::of_principal(Door::Api, &p), privilege, &Object::db("main"), &NoFacts)
    };
    // break glass: its privilege only
    assert!(ask("bg", Privilege::BreakGlass).is_ok());
    let d = ask("other", Privilege::BreakGlass).unwrap_err();
    assert_eq!((d.reason, d.privilege), (Some("privilege"), Some("breakglass")));
    // a catalog operation of admin mode: all twelve
    let mut u = user(&s, "bg");
    u.grants.insert("main".into(), Grant::new(Level::Developer));
    let p = s.principal(&u, "main", None, true).unwrap();
    let d = decide(&Subject::of_principal(Door::Api, &p), Privilege::CatalogAdminOp, &Object::db("main").admin_only(Some(true)), &NoFacts).unwrap_err();
    assert_eq!((d.reason, d.privilege), (Some("privilege"), Some("all")), "in admin mode with some privileges: the privilege is what is missing");
    assert_eq!(d.detail, "This needs every admin privilege (Full administrator).");
    // undoing another person's bulk run: the same
    let d = decide(&Subject::of_principal(Door::Api, &p), Privilege::BulkCancel, &Object::db("main").owner(Some("someone")), &NoFacts).unwrap_err();
    assert_eq!((d.reason, d.privilege), (Some("privilege"), Some("all")));
    assert_eq!(d.detail, "This needs every admin privilege (Full administrator).");
    // the person's own run is still theirs to undo
    assert!(decide(&Subject::of_principal(Door::Api, &p), Privilege::BulkCancel, &Object::db("main").owner(Some("bg")), &NoFacts).is_ok());
    // the admin principal carries the live set
    let u = user(&s, "trust");
    let p = s.admin_principal(&u, "main");
    assert!(decide(&Subject::of_principal(Door::Api, &p), Privilege::BreakGlass, &Object::db("main"), &NoFacts).is_err());
    // approvals: trust_admin sees another's
    let see = |name: &str| {
        let u = user(&s, name);
        decide(&Subject::request(Door::Api, &u, None, true), Privilege::ApprovalSee, &Object::db("main").owner(Some("someone")), &NoFacts)
    };
    assert!(see("trust").is_ok());
    assert!(see("other").is_err());
}

#[test]
fn a_full_administrator_passes_every_inner_check_as_before() {
    let s = sys("fulladm");
    person(&s, "ann", AdminSet::FULL, false);
    let mut u = user(&s, "ann");
    u.grants.insert("main".into(), Grant::new(Level::Developer));
    let p = s.principal(&u, "main", None, true).unwrap();
    let sub = Subject::of_principal(Door::Api, &p);
    for privilege in [Privilege::BreakGlass, Privilege::CatalogAdminOp, Privilege::BulkCancel] {
        assert!(decide(&sub, privilege, &Object::db("main").owner(Some("x")).admin_only(Some(true)), &NoFacts).is_ok(), "{:?}", privilege);
    }
    assert!(decide(&Subject::request(Door::Api, &u, None, true), Privilege::OpsAll, &Object::db("main"), &NoFacts).is_ok());
    assert!(decide(&Subject::request(Door::Api, &u, None, true), Privilege::SystemAdmin, &Object::db(""), &NoFacts).is_ok());
}

#[test]
fn a_restore_keeps_a_live_persons_set_and_brings_an_absent_person_back_with_none_and_one_entry_after_the_swap() {
    use auth::restores::{RestoreRequest, TargetText};
    let master = SecretKey::generate();
    let cfg = || Config { moderate_hash: false, ..Config::default() };
    // `ghost` (a full administrator) and `live` are in the backup; afterwards `ghost` is absent from the live system
    let b_dir = PathBuf::from(format!("/tmp/wmv-azb1-rb-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&b_dir);
    let b = System::create(&b_dir, &master, cfg()).unwrap();
    person(&b, "ghost", AdminSet::FULL, true);
    person(&b, "live", AdminSet::of(&[P::AuditRead, P::AdminGrantsAdmin]), true);
    // a forged restore-audit row, carried in the backup: the merge deletes it, the open never believes it (C25 e)
    {
        let mut s = b.database().session();
        s.set_identity("t", "local");
        s.write(store::ks::ACTION_CONFIRMATIONS, b"restore-audit/forged", br#"{"person":"forged","privileges":["audit_read"],"actor":"mallory","client":"x"}"#).unwrap();
    }
    let made = b.backup_one("system", "t", "local").unwrap();
    // afterwards: `ghost`'s record is gone from the live system (the store row itself), and `live` holds a different set
    {
        let mut s = b.database().session();
        s.set_identity("t", "local");
        s.delete(store::ks::USERS, b"ghost").unwrap();
    }
    b.set_admin_privileges("live", AdminSet::of(&[P::BackupMake, P::AdminGrantsAdmin]), "t", "local", "local", None).unwrap();
    let req = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = b.restore_prepare(&req, "t", "local").unwrap();
    assert!(p.to_text().contains("admin_privileges_dropped"), "{}", p.to_text());
    let id = p.str("restore_id").unwrap().to_string();
    let entries = |s: &System| -> usize { s.journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|x| { let t = String::from_utf8_lossy(x); t.contains("admin.privileges_changed") && t.contains("\"door\":\"restore\"") })).count() };
    assert_eq!(entries(&b), 0, "the prepare writes none");
    b.restore_swap_system(&id, "t", "local").unwrap();
    drop(b);
    let b = System::open(&b_dir, &master, cfg()).unwrap();
    assert_eq!(entries(&b), 1, "one entry, written by the open after the swap");
    let text = |b: &System| b.journals().audit.entries(0, 100_000).unwrap().iter().filter_map(|(_, e)| e.after.as_ref().map(|x| String::from_utf8_lossy(x).into_owned())).collect::<Vec<_>>().join("\n");
    assert!(!text(&b).contains("forged") && !text(&b).contains("mallory"), "a carried row is never believed");
    assert!(!text(&b).contains("admin.no_holder"), "somebody can still give privileges");
    assert!(user(&b, "ghost").admin_privileges.is_empty() && user(&b, "ghost").admin_hash.is_none(), "the absent person returns with none");
    assert_eq!(user(&b, "live").admin_privileges, AdminSet::of(&[P::BackupMake, P::AdminGrantsAdmin]), "a live person's set stays exactly");
    drop(b);
    let b = System::open(&b_dir, &master, cfg()).unwrap();
    assert_eq!(entries(&b), 1, "a later open writes no second entry");
    drop(b);
    let _ = db::backup::make::remove_tree(&b_dir);
}

/// Every file of the data directory (path, bytes), sorted.
fn bytes_of(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    fn walk(d: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if let Ok(b) = std::fs::read(&p) {
                out.push((p.display().to_string(), b));
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, &mut v);
    v.sort();
    v
}

#[test]
fn a_second_open_of_an_unchanged_store_writes_nothing() {
    let master = SecretKey::generate();
    let cfg = || Config { moderate_hash: false, ..Config::default() };
    let dir = PathBuf::from(format!("/tmp/wmv-azb1-open-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let s = System::create(&dir, &master, cfg()).unwrap();
    person(&s, "boss", AdminSet::FULL, true);
    person(&s, "aud", AdminSet::of(&[P::AuditRead]), true);
    person(&s, "plain", AdminSet::NONE, false);
    // an administrator stored as before this round: no `admin_privileges` member at all
    {
        let mut j = text::json::parse(&s.user("boss").unwrap().unwrap().to_json().to_text()).unwrap();
        if let Json::Obj(m) = &mut j {
            m.retain(|(k, _)| k != "admin_privileges");
        }
        let mut sess = s.database().session();
        sess.set_identity("t", "local");
        sess.write(store::ks::USERS, b"boss", j.to_text().as_bytes()).unwrap();
    }
    drop(s);
    // opening is a reading rule (C26): no open writes a record or an entry, so the stored record keeps no member, whatever opens it
    drop(System::open(&dir, &master, cfg()).unwrap());
    let after_first = bytes_of(&dir);
    drop(System::open(&dir, &master, cfg()).unwrap());
    let after_second = bytes_of(&dir);
    let changed: Vec<&str> = after_first.iter().zip(after_second.iter()).filter(|(a, b)| a != b).map(|(a, _)| a.0.as_str()).collect();
    assert!(changed.is_empty() && after_first.len() == after_second.len(), "a second open wrote: {:?}", changed);
    use store::Reader;
    let s = System::open(&dir, &master, cfg()).unwrap();
    let stored = s.database().store().get(store::ks::USERS, b"boss").unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("admin_privileges"), "an open wrote the member");
    assert!(user(&s, "boss").admin_privileges.is_full(), "it reads as all twelve");
    let entries = |s: &System, what: &str| s.journals().audit.entries(0, 100_000).unwrap().iter().filter(|(_, e)| e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains(what))).count();
    assert_eq!(entries(&s, "privileges_upgraded"), 0);
    // the next change of the set writes the member, and its entry says the old set was all twelve
    s.set_admin_privileges("boss", AdminSet::of(&[P::AdminGrantsAdmin, P::AuditRead]), "t", "local", "local", None).unwrap();
    let stored = s.database().store().get(store::ks::USERS, b"boss").unwrap().unwrap();
    assert!(String::from_utf8_lossy(&stored).contains("admin_privileges"));
    let changes: Vec<String> = s.journals().audit.entries(0, 100_000).unwrap().iter().filter_map(|(_, e)| e.after.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())).filter(|t| t.contains("admin.privileges_changed") && t.contains("\"lost\"")).collect();
    assert!(changes.last().unwrap().contains("\"old\":[\"admin_grants_admin\",\"agents_admin\""), "{:?}", changes.last());
    drop(s);
    let _ = db::backup::make::remove_tree(&dir);
}
