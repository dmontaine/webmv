// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-b2: the administrator of one database (`db_admin`), the deployer's `promote`, the step-up, the clearing of a database name and
//! what `decide` asks of a db_admin (B2-1..B2-6, B2-15, R4, R16, F2, F6, F14, C26).

use auth::jx::Get;
use auth::authz::{decide, Door, FactSource, NoFacts, Object, Privilege, Subject};
use auth::{AdminNeed, AdminPrivilege as P, AdminSet, Config, Grant, Level, StepUpError, System, User};
use crypto::SecretKey;
use std::path::PathBuf;
use text::json::Json;

fn sys(tag: &str) -> System {
    let dir = PathBuf::from(format!("/tmp/wmv-azb2-{}-{}", tag, std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    System::create(&dir, &SecretKey::generate(), Config { moderate_hash: false, ..Config::default() }).unwrap()
}

const PW: &str = "a-long-sign-in-password";
const APW: &str = "a-different-admin-password";
const SECRET: &[u8] = b"12345678901234567890";

fn person(s: &System, name: &str, set: AdminSet) {
    s.add_user(name, "", PW, false, false, "t").unwrap();
    if !set.is_empty() {
        s.set_admin_privileges(name, set, "t", "local", "local", None).unwrap();
    }
    s.set_admin_password(name, APW, "t").ok();
    s.set_totp(name, SECRET, "t").unwrap();
}

fn user(s: &System, name: &str) -> User {
    s.user(name).unwrap().unwrap()
}

/// The code of the 30-second step `offset` steps from now.
fn code_at(offset: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    format!("{:06}", auth::totp::totp(SECRET, (now + offset * 30) as u64, 6))
}

struct Db(&'static str);
impl FactSource for Db {
    fn db_exists(&self, db: &str) -> Result<bool, String> {
        Ok(db == self.0)
    }
}

#[test]
fn db_admin_is_omitted_when_empty_so_nothing_stored_changes_and_round_trips_sorted() {
    let s = sys("store");
    s.add_user("sam", "", PW, false, false, "t").unwrap();
    let u = user(&s, "sam");
    let j = u.to_json();
    assert!(matches!(&j, Json::Obj(m) if !m.iter().any(|(k, _)| k == "db_admin")), "an empty set is not stored (C26)");
    // reading a record that has none, and writing it again, is byte-identical
    assert_eq!(User::from_json(&j, false).unwrap().to_json().to_text(), j.to_text());
    s.set_db_admin("sam", "sales", true, "t", "local").unwrap();
    s.set_db_admin("sam", "main", true, "t", "local").unwrap();
    assert!(!s.set_db_admin("sam", "main", true, "t", "local").unwrap(), "giving it again changes nothing");
    let u = user(&s, "sam");
    assert_eq!(u.db_admin.iter().cloned().collect::<Vec<_>>(), vec!["main", "sales"]);
    assert_eq!(User::from_json(&u.to_json(), false).unwrap().db_admin, u.db_admin);
    assert!(u.may_elevate() && !u.admin);
    assert!(s.set_db_admin("sam", "main", false, "t", "local").unwrap());
    assert!(!s.set_db_admin("sam", "main", false, "t", "local").unwrap());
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

/// C26: opening is a reading rule - a stored record that carries none of the new members is not rewritten by an open, and a second open of any
/// store writes nothing.
#[test]
fn a_second_open_writes_nothing_and_no_open_adds_the_new_members_to_a_record() {
    let master = SecretKey::generate();
    let cfg = || Config { moderate_hash: false, ..Config::default() };
    let dir = PathBuf::from(format!("/tmp/wmv-azb2-open-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let s = System::create(&dir, &master, cfg()).unwrap();
    person(&s, "boss", AdminSet::FULL);
    s.add_user("plain", "", PW, false, false, "t").unwrap();
    s.set_db_admin("plain", "main", true, "t", "local").unwrap();
    drop(s);
    drop(System::open(&dir, &master, cfg()).unwrap());
    let first = bytes_of(&dir);
    drop(System::open(&dir, &master, cfg()).unwrap());
    let second = bytes_of(&dir);
    let changed: Vec<&str> = first.iter().zip(second.iter()).filter(|(a, b)| a != b).map(|(a, _)| a.0.as_str()).collect();
    assert!(changed.is_empty() && first.len() == second.len(), "a second open wrote: {:?}", changed);
    use store::Reader;
    let s = System::open(&dir, &master, cfg()).unwrap();
    let boss = s.database().store().get(store::ks::USERS, b"boss").unwrap().unwrap();
    let boss = String::from_utf8_lossy(&boss).into_owned();
    assert!(!boss.contains("db_admin") && !boss.contains("promote") && !boss.contains("made_by"), "an open wrote a new member: {}", boss);
    drop(s);
    let _ = db::backup::make::remove_tree(&dir);
}

/// F3: what the puppet rule needs is stored on the person acted on, omitted when empty, dropped after 24 hours.
#[test]
fn an_act_on_a_person_is_remembered_for_the_puppet_rule_and_a_person_acting_on_themself_is_not() {
    let s = sys("puppet");
    s.add_user("boss", "", PW, false, false, "boss").unwrap();
    assert!(!s.was_acted_on_by("boss", "boss"), "made by themself: nothing to remember");
    s.add_user("pup", "", PW, false, false, "boss (elevated)").unwrap();
    assert!(s.was_acted_on_by("pup", "boss"), "created by boss");
    assert!(!s.was_acted_on_by("pup", "other"));
    // each of the acts the rule names
    s.add_user("p2", "", PW, false, false, "t").unwrap();
    s.set_admin_privileges("p2", AdminSet::of(&[P::AuditRead]), "ann", "local", "local", None).unwrap();
    assert!(s.was_acted_on_by("p2", "ann"), "an admin privilege given");
    s.set_db_admin("p2", "main", true, "bea", "local").unwrap();
    assert!(s.was_acted_on_by("p2", "bea"), "db_admin given");
    s.set_totp("p2", SECRET, "cy").unwrap();
    assert!(s.was_acted_on_by("p2", "cy"), "a credential enrolled");
    s.reset_totp("p2", "di").unwrap();
    assert!(s.was_acted_on_by("p2", "di"), "a credential reset");
    // taking something away is not an act the rule remembers
    s.set_admin_privileges("p2", AdminSet::NONE, "eve", "local", "local", None).unwrap();
    assert!(!s.was_acted_on_by("p2", "eve"));
    // C24: nothing of it is on the person's record
    assert!(!user(&s, "p2").to_json().to_text().contains("acted_by"));
    // unlock and a sign-in clearing never clear it; removing the person deletes it, as subject and as actor
    s.set_locked("p2", true, "t").unwrap();
    s.set_locked("p2", false, "t").unwrap();
    assert!(s.was_acted_on_by("p2", "ann"), "unlock keeps it");
    s.remove_user("pup", "t", "local").unwrap();
    assert!(!s.was_acted_on_by("pup", "boss"), "the removed person's record is gone");
    s.add_user("q", "", PW, false, false, "p2").unwrap();
    s.remove_user("p2", "t", "local").unwrap();
    assert!(!s.was_acted_on_by("q", "p2"), "a removed person is gone as an actor too");
    // the token form of an actor names the person
    assert_eq!(User::actor_key("token t1 (ann)").as_deref(), Some("ann"));
    assert_eq!(User::actor_key("local"), None);
}

/// F9: an import, a restore and a profile change keep `required` when it is the live value.
#[test]
fn an_import_a_restore_and_a_profile_change_keep_second_person_required() {
    use auth::restores::{RestoreRequest, TargetText};
    let dir = PathBuf::from(format!("/tmp/wmv-azb2-f9-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let master = SecretKey::generate();
    let s = System::create(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    person(&s, "boss", AdminSet::FULL);
    // a backup made while it is `self`, then `required`
    let made = s.backup_one("system", "t", "local").unwrap();
    s.set_system_setting("rights.second_person", "required", "t", "local").unwrap();
    assert!(s.second_person_required());
    // an import that says self
    let doc = settings::export::parse(r#"{"webmv":"settings/1","system":{"rights.second_person":"self"}}"#).unwrap();
    s.apply_settings(&doc, "t", "local").unwrap();
    assert!(s.second_person_required(), "the import kept the live, tighter value");
    // a profile change does not name it
    let plan = s.plan_profile(settings::SecurityProfile::Learning).unwrap();
    assert!(!plan.moved.iter().any(|m| m.name == "rights.second_person") && !plan.follows.contains(&"rights.second_person"));
    assert!(s.second_person_required());
    // a system restore of the backup that held `self`
    let req = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = s.restore_prepare(&req, "t", "local").unwrap();
    let id = p.str("restore_id").unwrap().to_string();
    s.restore_swap_system(&id, "t", "local").unwrap();
    drop(s);
    let s = System::open(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    assert!(s.second_person_required(), "the restore kept the live, tighter value");
    drop(s);
    let _ = db::backup::make::remove_tree(&dir);
}

/// F4, the program half: a db_admin's arm gives no `run` on a program and no `os`: a definer-rights or os-approved program is run only as the
/// person's own grant gives it (the run decisions read the grant's principal, which carries no admin arm for a db_admin).
#[test]
fn a_db_admin_runs_programs_only_as_their_own_grant_gives() {
    let s = sys("f4");
    person(&s, "sam", AdminSet::NONE);
    s.set_db_admin("sam", "main", true, "t", "local").unwrap();
    // no grant in main: no standing there to run anything with, whatever the db_admin arm says
    let sam = user(&s, "sam");
    if let Some(p) = s.principal(&sam, "main", None, true) {
        let sub = Subject::of_principal(Door::Api, &p);
        assert!(decide(&sub, Privilege::ProgramRun, &Object::db("main").program("p"), &NoFacts).is_err(), "no grant, no run");
        assert!(decide(&sub, Privilege::ProgramOs, &Object::db("main").program("p").approved_os(true), &NoFacts).is_err(), "no grant, no os");
    }
    // a user grant with no rights on programs: still nothing to run, and an approved os program is refused by the missing os grant
    let mut g = Grant::new(Level::User);
    g.set_defaults(auth::Rights::NONE, auth::Rights::NONE);
    s.set_grant("sam", "main", Some(g), "t").unwrap();
    let sam = user(&s, "sam");
    // the precondition: sam's OWN grant gives no run on the program p (no named rights for it, and the default for programs is none).
    // (`Principal::rights_for_program` is crate-private, so the stored grant is read; it is what the principal is made from.)
    let own = sam.grants.get("main").expect("sam's grant");
    assert!(!own.files.contains_key("p") && own.defaults().1 == auth::Rights::NONE && !own.os, "the grant gives no run and no os on p");
    assert!(sam.is_db_admin("main") && s.principal(&sam, "main", None, true).is_some());
    let p = s.principal(&sam, "main", None, true).expect("a principal with a grant");
    let sub = Subject::of_principal(Door::Api, &p);
    assert!(decide(&sub, Privilege::ProgramRun, &Object::db("main").program("p"), &NoFacts).is_err(), "the db_admin arm withholds run");
    let os = decide(&sub, Privilege::ProgramOs, &Object::db("main").program("p").approved_os(true), &NoFacts);
    assert!(os.is_err(), "an approved os program still needs the person's own os grant");
    // a definer-rights program: approval is the program's, the run right is still the grant's
    assert!(decide(&sub, Privilege::ProgramRun, &Object::db("main").program("p").runs_as(true).approved_definer(true), &NoFacts).is_err());
    // with the grant giving run, it runs (the grant, not the arm)
    let mut g = Grant::new(Level::User);
    g.set_defaults(auth::Rights::NONE, auth::Rights::ALL);
    s.set_grant("sam", "main", Some(g), "t").unwrap();
    let p = s.principal(&user(&s, "sam"), "main", None, true).unwrap();
    assert!(decide(&Subject::of_principal(Door::Api, &p), Privilege::ProgramRun, &Object::db("main").program("p"), &NoFacts).is_ok());
}

/// authz-b1 C13: a notice's `by` is the person's user name, never the audit actor text (`ann (elevated)`, `token t1 (ann)`).
#[test]
fn a_notice_names_the_person_by_user_name_not_by_the_audit_actor_text() {
    let s = sys("noticeby");
    s.add_user("sam", "", PW, false, false, "t").unwrap();
    s.credential_notice("sam", "a token was made for you", "ann (elevated)").unwrap();
    s.credential_notice("sam", "a token was made for you", "token t1 (bea)").unwrap();
    s.credential_notice("sam", "a token was made for you", "cy").unwrap();
    let by: Vec<String> = s.credential_notices_take("sam").unwrap().iter().map(|n| Get::str(n, "by").unwrap().to_string()).collect();
    assert_eq!(by.len(), 3);
    for who in ["ann", "bea", "cy"] {
        assert!(by.iter().any(|b| b == who), "{:?}", by);
    }
}

/// F3, F12: `acted_by` is in no answer, and the next write of a record drops entries past 24 hours.
#[test]
fn acted_by_is_in_no_answer_and_old_entries_go_at_the_next_write() {
    let s = sys("actedby");
    s.add_user("pup", "", PW, false, false, "boss").unwrap();
    assert!(s.was_acted_on_by("pup", "boss"));
    assert!(!user(&s, "pup").public_json().to_text().contains("acted_by"));
    // an entry from long ago (the epoch): not counted when read, kept by a read, dropped by the next write of the person
    {
        let mut sess = s.database().session();
        sess.set_identity("t", "local");
        sess.write(store::ks::ACTION_CONFIRMATIONS, b"acted/pup", br#"{"kind":"acted-by/1","by":{"old":1,"boss":99999999999999}}"#).unwrap();
    }
    assert!(!s.was_acted_on_by("pup", "old"), "past 24 hours it does not count");
    let raw = |s: &System| {
        use store::Reader;
        String::from_utf8_lossy(&s.database().store().get(store::ks::ACTION_CONFIRMATIONS, b"acted/pup").unwrap().unwrap()).into_owned()
    };
    assert!(raw(&s).contains("\"old\""), "reading drops nothing");
    s.set_password("pup", "another-long-password", false, "t").unwrap();
    let r = raw(&s);
    assert!(!r.contains("\"old\"") && r.contains("boss"), "{}", r);
}

/// B2-10: a restore keeps a live person's db_admin and acted_by as they are, and brings an absent person back with neither.
#[test]
fn a_restore_keeps_the_live_db_admin_and_returns_an_absent_person_with_none() {
    use auth::restores::{RestoreRequest, TargetText};
    let master = SecretKey::generate();
    let cfg = || Config { moderate_hash: false, ..Config::default() };
    let dir = PathBuf::from(format!("/tmp/wmv-azb2-rb-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let b = System::create(&dir, &master, cfg()).unwrap();
    person(&b, "boss", AdminSet::FULL);
    for n in ["ghost", "live"] {
        b.add_user(n, "", PW, false, false, "boss").unwrap();
        b.set_db_admin(n, "main", true, "boss", "local").unwrap();
    }
    let made = b.backup_one("system", "t", "local").unwrap();
    {
        let mut s = b.database().session();
        s.set_identity("t", "local");
        s.delete(store::ks::USERS, b"ghost").unwrap();
    }
    b.set_db_admin("live", "main", false, "t", "local").unwrap();
    b.set_db_admin("live", "sales", true, "t", "local").unwrap();
    let req = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
    let p = b.restore_prepare(&req, "t", "local").unwrap();
    let id = p.str("restore_id").unwrap().to_string();
    b.restore_swap_system(&id, "t", "local").unwrap();
    drop(b);
    let b = System::open(&dir, &master, cfg()).unwrap();
    assert!(user(&b, "ghost").db_admin.is_empty(), "the absent person returns with no db_admin");
    assert_eq!(user(&b, "live").db_admin.iter().cloned().collect::<Vec<_>>(), vec!["sales"], "the live set stays");
    assert!(b.was_acted_on_by("live", "boss"), "the live puppet record stays");
    drop(b);
    let _ = db::backup::make::remove_tree(&dir);
}

#[test]
fn a_service_user_never_administers_a_database() {
    let s = sys("svc");
    person(&s, "ann", AdminSet::FULL);
    s.add_service_user("bot", "", "ann", "t").unwrap();
    assert!(s.set_db_admin("bot", "main", true, "t", "local").is_err());
}

#[test]
fn clearing_a_database_name_takes_it_from_every_set() {
    let s = sys("clear");
    for n in ["a", "b", "c"] {
        s.add_user(n, "", PW, false, false, "t").unwrap();
    }
    s.set_db_admin("a", "main", true, "t", "local").unwrap();
    s.set_db_admin("b", "main", true, "t", "local").unwrap();
    s.set_db_admin("b", "sales", true, "t", "local").unwrap();
    let cleared = s.clear_db_admin_name("main", "t", "local").unwrap();
    assert_eq!(cleared, vec!["a", "b"]);
    assert!(user(&s, "a").db_admin.is_empty());
    assert_eq!(user(&s, "b").db_admin.iter().cloned().collect::<Vec<_>>(), vec!["sales"]);
    assert!(s.clear_db_admin_name("main", "t", "local").unwrap().is_empty());
}

#[test]
fn deployer_is_a_developer_grant_with_promote_omitted_when_false() {
    let mut g = Grant::new(Level::Developer);
    g.set_defaults(auth::Rights::ALL, auth::Rights::ALL);
    assert_eq!(g.preset(), "developer");
    assert!(matches!(g.to_json(), Json::Obj(m) if !m.iter().any(|(k, _)| k == "promote")));
    g.promote = true;
    assert_eq!(g.preset(), "deployer");
    let back = Grant::from_json(&g.to_json()).unwrap();
    assert!(back.promote && back.preset() == "deployer");
    // a user-level grant cannot carry it
    let mut u = Grant::new(Level::User);
    u.promote = true;
    assert_eq!(auth::rights::check_defaults(&u).unwrap_err().code, "rights.invalid");
}

#[test]
fn a_step_up_code_is_spent_once_and_a_wrong_one_is_told_apart() {
    let s = sys("step");
    person(&s, "ann", AdminSet::FULL);
    assert_eq!(s.check_step_up("ann", &code_at(2), "t"), Err(StepUpError::Wrong), "a code of no step in reach is wrong");
    let c = code_at(0);
    assert_eq!(s.check_step_up("ann", &c, "t"), Ok(()));
    assert_eq!(s.check_step_up("ann", &c, "t"), Err(StepUpError::Reused), "one code, one act");
    // the next step's code is accepted (elevation's tolerance); the first again is reused, not wrong
    assert_eq!(s.check_step_up("ann", &code_at(1), "t"), Ok(()));
    assert_eq!(s.check_step_up("ann", &c, "t"), Err(StepUpError::Reused));
}

#[test]
fn the_step_up_obeys_the_elevation_lock() {
    let s = sys("lock");
    person(&s, "ann", AdminSet::FULL);
    let mut locked = false;
    for _ in 0..20 {
        if let Err(StepUpError::Locked { .. }) = s.check_step_up("ann", &code_at(2), "t") {
            locked = true;
            break;
        }
    }
    assert!(locked, "wrong codes count toward elevation's lock");
    // a running lock refuses even a good code, before the code is looked at
    assert!(matches!(s.check_step_up("ann", &code_at(0), "t"), Err(StepUpError::Locked { .. })));
}

fn decide_db(u: &User, elevated: bool, door: Door, db: &str, mark: bool, need: AdminNeed, facts: &dyn FactSource) -> bool {
    let subject = Subject::request(door, u, None, elevated);
    decide(&subject, Privilege::DbAdmin, &Object::db(db).admin(need).db_admin_ok(mark), facts).is_ok()
}

#[test]
fn a_db_admin_passes_a_marked_route_of_its_own_database_only_in_admin_mode() {
    let s = sys("decide");
    person(&s, "sam", AdminSet::NONE);
    s.set_db_admin("sam", "main", true, "t", "local").unwrap();
    let sam = user(&s, "sam");
    let facts = Db("main");
    let all = AdminNeed::All;
    assert!(decide_db(&sam, true, Door::Api, "main", true, all, &facts), "marked, own database, admin mode");
    assert!(!decide_db(&sam, false, Door::Api, "main", true, all, &facts), "not in admin mode");
    assert!(!decide_db(&sam, true, Door::Api, "main", false, all, &facts), "an unmarked route is never reached by db_admin alone");
    assert!(!decide_db(&sam, true, Door::Api, "sales", true, all, &Db("sales")), "another database");
    assert!(!decide_db(&sam, true, Door::Mcp, "main", true, all, &facts), "never at the agent door");
    assert!(!decide_db(&sam, true, Door::Api, "main", true, all, &NoFacts), "an entry naming no database is ignored");
    // a database that does not exist any more
    assert!(!decide_db(&sam, true, Door::Api, "main", true, all, &Db("other")));
    // the refusal for another database is the privilege's, not a missing role
    let subject = Subject::request(Door::Api, &sam, None, true);
    let d = decide(&subject, Privilege::DbAdmin, &Object::db("sales").admin(AdminNeed::One(P::GrantsAdmin)).db_admin_ok(true), &Db("sales")).unwrap_err();
    assert_eq!((d.status, d.reason), (403, Some("privilege")));
    // a token never carries it
    let t = auth::Token { id: "t1".into(), name: "n".into(), user: "sam".into(), db: "main".into(), role: Level::Developer, created: 0, expires: 0, revoked: false, hash: String::new(), key_gen: 1, scopes: vec!["read".into()], oauth: None };
    let subject = Subject::request(Door::Api, &sam, Some(&t), true);
    assert!(decide(&subject, Privilege::DbAdmin, &Object::db("main").admin(all).db_admin_ok(true), &facts).is_err());
}

#[test]
fn taking_the_last_db_admin_of_a_person_with_no_privilege_ends_their_ability_to_elevate() {
    let s = sys("last");
    person(&s, "sam", AdminSet::NONE);
    s.set_db_admin("sam", "main", true, "t", "local").unwrap();
    assert!(user(&s, "sam").may_elevate());
    s.set_db_admin("sam", "main", false, "t", "local").unwrap();
    assert!(!user(&s, "sam").may_elevate());
    assert!(user(&s, "sam").mfa_required() == user(&s, "sam").may_elevate());
}

#[test]
fn second_person_is_a_system_setting_delivered_as_self() {
    let s = sys("second");
    assert!(!s.second_person_required());
    s.set_system_setting_value("rights.second_person", settings::Value::Text("required".into()), "t", "local").unwrap();
    assert!(s.second_person_required());
}
