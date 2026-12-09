// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The tests of `decide` the black-box capture cannot reach (clarification A8): every lazy fact (a source that panics if asked too
//! early, one that errors, one that counts), one decision per request with no fact read twice, `allow_os` per door, a job through the
//! agent door, `file.run` on its own, and an allow and a refusal for every member of `Privilege`.

use super::*;
use crate::model::{Grant, OauthRef, Rights, State};
use std::cell::Cell;
use std::collections::BTreeMap;

fn user(name: &str, admin: bool, ai: bool, api: bool) -> User {
    User {
        name: name.to_string(),
        display: name.to_string(),
        hash: String::new(),
        totp: None,
        state: State::Active,
        created: 0,
        last_signin: 0,
        admin,
        admin_privileges: if admin { crate::AdminSet::FULL } else { crate::AdminSet::NONE },
        db_admin: Default::default(),
        admin_hash: None,
        ai,
        api,
        service: false,
        owner: None,
        locked_until: 0,
        grants: BTreeMap::new(),
        language: None,
        locale: None,
        retired: Vec::new(),
    }
}

fn token(db: &str, role: Level, scopes: &[&str]) -> Token {
    Token {
        id: "t1".into(),
        name: "t".into(),
        user: "ann".into(),
        db: db.into(),
        role,
        created: 0,
        expires: 0,
        revoked: false,
        hash: String::new(),
        key_gen: 1,
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        oauth: None,
    }
}

fn who(level: Level) -> Principal {
    Principal::for_test("ann", level, BTreeMap::new(), BTreeMap::new())
}

fn client(db: &str) -> Client {
    Client {
        id: "c1".into(),
        name: "app".into(),
        has_secret: false,
        secret_hash: None,
        secret_gen: 1,
        old_secret_gen: 1,
        old_secret: None,
        flows: vec![],
        redirects: vec![],
        allow_localhost: false,
        dbs: vec![db.into()],
        audiences: vec!["api".into(), "mcp".into()],
        scopes: vec!["read".into()],
        device_scopes: vec![],
        people: vec![],
        disabled: false,
        created_at: 0,
        created_by: String::new(),
        last_used_at: 0,
    }
}

/// A fact source that counts what is asked of it, answers from its fields, and can panic on any ask.
struct Spy {
    strict: bool,
    asked: Cell<u32>,
    file: Result<bool, String>,
    db: Result<bool, String>,
    promote: bool,
    apps_enabled: bool,
    apps_paused: bool,
    ai_enabled: bool,
    api_enabled: bool,
    gate: Result<(), TokenRefusal>,
    glass: bool,
    oauth_on: bool,
    client: Result<Option<Client>, String>,
    admin_only: Result<bool, String>,
}

impl Spy {
    fn open() -> Spy {
        Spy {
            strict: false,
            asked: Cell::new(0),
            file: Ok(true),
            db: Ok(true),
            promote: true,
            apps_enabled: true,
            apps_paused: false,
            ai_enabled: true,
            api_enabled: true,
            gate: Ok(()),
            glass: true,
            oauth_on: true,
            client: Ok(Some(client("main"))),
            admin_only: Ok(true),
        }
    }
    /// Panics if asked anything: the decision must not reach a fact.
    fn strict() -> Spy {
        Spy { strict: true, ..Spy::open() }
    }
    fn ask(&self, what: &str) {
        assert!(!self.strict, "the decision asked a fact too early: {}", what);
        self.asked.set(self.asked.get() + 1);
    }
    fn count(&self) -> u32 {
        self.asked.get()
    }
}

impl FactSource for Spy {
    fn db_exists(&self, _: &str) -> Result<bool, String> {
        self.ask("db_exists");
        self.db.clone()
    }
    fn file_exists(&self, _: &str, _: &str) -> Result<bool, String> {
        self.ask("file_exists");
        self.file.clone()
    }
    fn developers_promote(&self, _: &str) -> bool {
        self.ask("developers_promote");
        self.promote
    }
    fn apps_enabled(&self, _: &str) -> bool {
        self.ask("apps_enabled");
        self.apps_enabled
    }
    fn apps_paused(&self, _: &str) -> bool {
        self.ask("apps_paused");
        self.apps_paused
    }
    fn ai_enabled(&self, _: &str) -> bool {
        self.ask("ai_enabled");
        self.ai_enabled
    }
    fn api_enabled(&self, _: &str) -> bool {
        self.ask("api_enabled");
        self.api_enabled
    }
    fn token_gate(&self, _: &User, _: &str) -> Result<(), TokenRefusal> {
        self.ask("token_gate");
        self.gate.clone()
    }
    fn break_glass(&self, _: &str, _: &str, _: u32) -> bool {
        self.ask("break_glass");
        self.glass
    }
    fn oauth_enabled(&self) -> bool {
        self.ask("oauth_enabled");
        self.oauth_on
    }
    fn oauth_client(&self, _: &str) -> Result<Option<Client>, String> {
        self.ask("oauth_client");
        self.client.clone()
    }
    fn admin_only_op(&self) -> Result<bool, String> {
        self.ask("admin_only_op");
        self.admin_only.clone()
    }
}

fn reason(r: Result<(), Denied>) -> Option<&'static str> {
    r.err().and_then(|d| d.reason)
}

fn session_subject<'a>(u: &'a User, p: Option<&'a Principal>, elevated: bool) -> Subject<'a> {
    Subject::request(Door::Api, u, None, elevated).with_principal(p)
}

// ---- lazy facts (X5) ----------------------------------------------------------------------------------------------------------

#[test]
fn a_decision_that_is_refused_before_its_fact_never_asks_it() {
    let strict = Spy::strict();
    let u = user("ann", false, true, true);
    let usr = who(Level::User);
    let dev = who(Level::Developer);
    // the file's existence comes after the role test and before the grant: a role refusal does not ask it
    let s = session_subject(&u, Some(&usr), false);
    assert_eq!(reason(decide(&s, Privilege::DbDevelop, &Object::db("main"), &strict)), Some("role"));
    // an unnamed file with a grant that does not allow the right is refused only after the existence check
    // developers_promote: after the level and token tests
    assert_eq!(reason(decide(&s, Privilege::DbPromote, &Object::db("main"), &strict)), Some("role"));
    let tok = token("main", Level::Developer, &["read"]);
    let st = Subject::request(Door::Api, &u, Some(&tok), false).with_principal(Some(&dev));
    let d = decide(&st, Privilege::DbPromote, &Object::db("main"), &strict).unwrap_err();
    assert_eq!((d.status, d.reason, d.detail.as_str()), (403, Some("role"), "An API token never promotes a deployment. Promote from a signed-in session."));
    // db_exists: only after the admin tests
    let s = session_subject(&u, None, false);
    assert_eq!(reason(decide(&s, Privilege::DbAdmin, &Object::db("main"), &strict)), Some("role"));
    let adm = user("root", true, false, false);
    let s = session_subject(&adm, None, false);
    assert_eq!(reason(decide(&s, Privilege::DbAdmin, &Object::db("main"), &strict)), Some("admin_mode"));
    // break glass: only on a decrypt miss, and only while elevated
    let mut granted = who(Level::Developer);
    granted.decrypt.insert("F".into(), vec![2]);
    let s = Subject::of_principal(Door::Api, &granted);
    assert!(decide(&s, Privilege::FieldDecrypt, &Object::db("main").file("F").field(2), &strict).is_ok());
    let s = Subject::of_principal(Door::Api, &dev);
    assert_eq!(reason(decide(&s, Privilege::FieldDecrypt, &Object::db("main").file("F").field(2), &strict)), Some("field"));
    // apps: the pause is asked only when the switch is on
    let off = Spy { apps_enabled: false, ..Spy::strict_but_apps() };
    let d = decide(&s, Privilege::AppOpen, &Object::db("main"), &off).unwrap_err();
    assert_eq!((d.reason, d.gate), (Some("gate"), Some("apps_enabled")));
    assert_eq!(off.count(), 1, "apps_paused is not asked when apps_enabled is off");
    // the agent door's order: the API gate first, then the role (the ai flag and ai_enabled come after)
    let tok = token("main", Level::User, &["read"]);
    let noai = user("ann", false, false, true);
    let st = Subject::request(Door::Mcp, &noai, Some(&tok), false).with_principal(Some(&usr));
    let gate_ok = Spy { strict: false, ..Spy::open() };
    let d = decide(&st, Privilege::McpUse, &Object::db("main"), &gate_ok).unwrap_err();
    assert_eq!(d.note, Some("developer only"));
    assert_eq!(gate_ok.count(), 1, "ai_enabled is not asked when the role refuses first");
    let st = Subject::request(Door::Mcp, &noai, Some(&tok), false).with_principal(Some(&dev));
    let gate_ok = Spy::open();
    let d = decide(&st, Privilege::McpUse, &Object::db("main"), &gate_ok).unwrap_err();
    assert_eq!(d.note, Some("ai flag off"));
    assert_eq!(gate_ok.count(), 1, "ai_enabled is not asked when the person's flag is off");
}

impl Spy {
    /// Open facts that do not panic but count (for the apps pair).
    fn strict_but_apps() -> Spy {
        Spy::open()
    }
}

#[test]
fn a_fact_that_errors_gives_the_store_s_words_as_a_500_and_never_a_refusal_before_it() {
    let u = user("ann", false, true, true);
    let usr = who(Level::User);
    let dev = who(Level::Developer);
    let broken = Spy { file: Err("catalog: the handle is closed".into()), db: Err("open failed".into()), client: Err("oauth read failed".into()), admin_only: Err("catalog read failed".into()), ..Spy::open() };
    // the file's existence read fails only AFTER the role test: a user's refusal is still the refusal
    let s = session_subject(&u, Some(&usr), false);
    assert_eq!(reason(decide(&s, Privilege::DbDevelop, &Object::db("main"), &broken)), Some("role"));
    let s = session_subject(&u, Some(&dev), false);
    let d = decide(&s, Privilege::FileRead, &Object::db("main").file("F").exists(), &broken).unwrap_err();
    assert_eq!((d.status, d.code, d.detail.as_str()), (500, "server.internal", "catalog: the handle is closed"));
    // an admin in admin mode: the database read fails after the admin tests
    let mut adm = user("root", true, false, false);
    adm.admin_hash = Some("h".into());
    let s = session_subject(&adm, None, true);
    let d = decide(&s, Privilege::DbAdmin, &Object::db("main"), &broken).unwrap_err();
    assert_eq!((d.status, d.detail.as_str()), (500, "open failed"));
    // an operation that needs admin mode, asked of an elevated caller, is never read
    let mut el = who(Level::Developer);
    el.elevated = true;
    el.privs = crate::AdminSet::FULL;
    let s = Subject::of_principal(Door::Api, &el);
    assert!(decide(&s, Privilege::CatalogAdminOp, &Object::db("main"), &broken).is_ok());
    let s = Subject::of_principal(Door::Api, &dev);
    let d = decide(&s, Privilege::CatalogAdminOp, &Object::db("main"), &broken).unwrap_err();
    assert_eq!((d.status, d.detail.as_str()), (500, "catalog read failed"));
    // an app's client read fails: the 500, after the switch was found on
    let mut tok = token("main", Level::Developer, &["read"]);
    tok.oauth = Some(OauthRef { authorization: "a".into(), audience: "api".into(), client: "c1".into() });
    let st = Subject::request(Door::Api, &u, Some(&tok), false);
    let d = decide(&st, Privilege::OauthGate, &Object::db("main").client("c1"), &broken).unwrap_err();
    assert_eq!((d.status, d.detail.as_str()), (500, "oauth read failed"));
}

#[test]
fn one_decision_reads_no_fact_twice() {
    let adm = user("root", true, false, false);
    let mut p = who(Level::Developer);
    p.elevated = true;
    let spy = Spy::open();
    let s = session_subject(&adm, Some(&p), true);
    assert!(decide(&s, Privilege::DbAdmin, &Object::db("main"), &spy).is_ok());
    assert_eq!(spy.count(), 1);
    let u = user("ann", false, true, true);
    let dev = who(Level::Developer);
    let s = session_subject(&u, Some(&dev), false);
    let spy = Spy::open();
    assert!(decide(&s, Privilege::FileRead, &Object::db("main").file("F").exists(), &spy).is_ok());
    assert_eq!(spy.count(), 1);
    let spy = Spy::open();
    assert!(decide(&s, Privilege::DbPromote, &Object::db("main"), &spy).is_ok());
    assert_eq!(spy.count(), 1);
    let spy = Spy::open();
    let mut tok = token("main", Level::Developer, &["read"]);
    tok.oauth = Some(OauthRef { authorization: "a".into(), audience: "mcp".into(), client: "c1".into() });
    let mut devu = user("ann", false, true, true);
    devu.grants.insert("main".into(), Grant::new(Level::Developer));
    let st = Subject::request(Door::Api, &devu, Some(&tok), false);
    assert!(decide(&st, Privilege::OauthGate, &Object::db("main").client("c1"), &spy).is_ok());
    // oauth_enabled, the client, token_gate, ai_enabled: each once
    assert_eq!(spy.count(), 4);
    let spy = Spy::open();
    let st = Subject::request(Door::Mcp, &devu, Some(&tok), false).with_principal(Some(&dev));
    assert!(decide(&st, Privilege::McpUse, &Object::db("main"), &spy).is_ok());
    assert_eq!(spy.count(), 2, "token_gate and ai_enabled, once each");
}

// ---- the doors (X12, X14) ------------------------------------------------------------------------------------------------------

#[test]
fn a_form_handler_never_reaches_the_operating_system_even_with_a_trusted_os_program() {
    let mut p = who(Level::Developer);
    p.os = true;
    let obj = Object::db("main").program("p").approved_os(true);
    let none = NoFacts;
    // the door step is an allow list: a form handler, an app and the local door are refused as Never
    for door in [Door::FormHandler, Door::App, Door::Local] {
        let d = decide(&Subject::of_principal(door, &p), Privilege::ProgramOs, &obj, &none).unwrap_err();
        assert_eq!(d.refusal, Some(ProgramRefusal::Never), "{:?} never reaches the operating system", door);
    }
    for door in [Door::Api, Door::Mcp, Door::Job] {
        let s = Subject::of_principal(door, &p);
        assert!(decide(&s, Privilege::ProgramOs, &obj, &none).is_ok(), "{:?} may, with the grant and the approval", door);
    }
    // the grant and the approval are each needed, in that order
    let plain = who(Level::Developer);
    let s = Subject::of_principal(Door::Api, &plain);
    assert_eq!(decide(&s, Privilege::ProgramOs, &obj, &none).unwrap_err().detail, "the person has no os grant");
    let s = Subject::of_principal(Door::Api, &p);
    let d = decide(&s, Privilege::ProgramOs, &Object::db("main").approved_os(false), &none).unwrap_err();
    assert_eq!((d.detail.as_str(), d.refusal), ("the program is not approved for the operating system", Some(ProgramRefusal::NotApproved)));
    // the approval is a fact the door must set: unset is a fault, never a quiet "no"
    assert_eq!(decide(&s, Privilege::ProgramOs, &Object::db("main"), &none).unwrap_err().status, 500);
}

#[test]
fn the_agent_door_reaches_the_os_test_and_is_told_it_has_no_grant() {
    // F1: MCP runs callProgram with the door open; its principal lost the `os` grant when it was made
    let agent = { let mut q = who(Level::Developer); q.os = true; q.for_agent() };
    let obj = Object::db("main").program("p").approved_os(true);
    let d = decide(&Subject::of_principal(Door::Mcp, &agent), Privilege::ProgramOs, &obj, &NoFacts).unwrap_err();
    assert_eq!(d.refusal, Some(ProgramRefusal::NoGrant));
    // and a person's own principal at the same door, were it ever to hold the grant, is not refused by the door
    let mut person = who(Level::Developer);
    person.os = true;
    assert!(decide(&Subject::of_principal(Door::Mcp, &person), Privilege::ProgramOs, &obj, &NoFacts).is_ok());
}

#[test]
fn the_three_os_refusals_are_told_apart_by_a_typed_member_at_every_door() {
    let mut granted = who(Level::Developer);
    granted.os = true;
    let plain = who(Level::Developer);
    for door in [Door::Api, Door::Mcp, Door::App, Door::Job, Door::Local, Door::FormHandler] {
        let never = os_door_refused(door);
        let no_grant = decide(&Subject::of_principal(door, &plain), Privilege::ProgramOs, &Object::db("main").approved_os(true), &NoFacts).unwrap_err().refusal;
        let not_approved = decide(&Subject::of_principal(door, &granted), Privilege::ProgramOs, &Object::db("main").approved_os(false), &NoFacts).unwrap_err().refusal;
        assert_eq!(no_grant, Some(if never { ProgramRefusal::Never } else { ProgramRefusal::NoGrant }), "{:?}", door);
        assert_eq!(not_approved, Some(if never { ProgramRefusal::Never } else { ProgramRefusal::NotApproved }), "{:?}", door);
    }
}

#[test]
fn a_definer_program_is_decided_by_its_approval_and_its_role_and_never_by_the_callers_grants() {
    // the caller's grants play no part: a principal with no rights at all, and one with all, answer the same
    let mut nothing = who(Level::User);
    nothing.name_file_for_test("F".into(), Rights::NONE);
    let all = who(Level::Developer);
    for p in [&nothing, &all] {
        let s = Subject::of_principal(Door::Api, p);
        assert!(decide(&s, Privilege::ProgramDefiner, &Object::db("main").approved_definer(true).runs_as(true), &NoFacts).is_ok());
        // not approved (an untrusted program): refused
        let d = decide(&s, Privilege::ProgramDefiner, &Object::db("main").approved_definer(false).runs_as(true), &NoFacts).unwrap_err();
        assert_eq!(d.refusal, Some(ProgramRefusal::Definer));
        // a `runs_as` that names no role falls back to the caller's grants (today's answer): refused here
        assert!(decide(&s, Privilege::ProgramDefiner, &Object::db("main").approved_definer(true).runs_as(false), &NoFacts).is_err());
    }
    // both facts are the door's to set
    let s = Subject::of_principal(Door::Api, &all);
    assert_eq!(decide(&s, Privilege::ProgramDefiner, &Object::db("main").runs_as(true), &NoFacts).unwrap_err().status, 500);
    assert_eq!(decide(&s, Privilege::ProgramDefiner, &Object::db("main").approved_definer(true), &NoFacts).unwrap_err().status, 500);
}

#[test]
fn a_program_is_refused_a_file_with_encrypted_fields_before_any_grant() {
    // the encrypted-file test is its own decision and needs no principal: it answers the same for one who holds every right
    let all = who(Level::Developer);
    let s = Subject::of_principal(Door::Api, &all);
    let d = decide(&s, Privilege::ProgramFileEncrypted, &Object::db("main").file("SECRETS").encrypted(true), &NoFacts).unwrap_err();
    assert_eq!((d.refusal, d.reason), (Some(ProgramRefusal::FileEncrypted), Some("field")));
    assert!(decide(&s, Privilege::ProgramFileEncrypted, &Object::db("main").file("SECRETS").encrypted(false), &NoFacts).is_ok());
    // the write test says nothing of encryption: the order is the program side's, encryption first
    assert!(decide(&s, Privilege::ProgramWrite, &Object::db("main").file("SECRETS"), &NoFacts).is_ok());
}

#[test]
fn beyond_the_caller_is_a_plain_question_true_for_a_definer_run_and_an_os_grant() {
    let plain = who(Level::Developer);
    let mut os = who(Level::Developer);
    os.os = true;
    assert!(runs_beyond_caller(&plain, true), "a RUNS AS run is audited");
    assert!(runs_beyond_caller(&os, false), "an os grant is audited");
    assert!(!runs_beyond_caller(&plain, false), "a run that does no more than its caller is not");
}

#[test]
fn only_the_api_the_agent_and_the_job_doors_reach_the_os_test() {
    for door in [Door::Api, Door::Mcp, Door::Job] {
        assert!(!os_door_refused(door), "{:?}", door);
    }
    for door in [Door::FormHandler, Door::App, Door::Local] {
        assert!(os_door_refused(door), "{:?}", door);
        let mut p = who(Level::Developer);
        p.os = true;
        let d = decide(&Subject::of_principal(door, &p), Privilege::ProgramOs, &Object::db("main").program("p").approved_os(true), &NoFacts).unwrap_err();
        assert_eq!(d.refusal, Some(ProgramRefusal::Never), "{:?}", door);
    }
}

#[test]
fn the_agent_definer_test_asserts_its_door() {
    let obj = Object::db("main").runs_as(false);
    assert!(decide(&Subject::at_door(Door::Mcp), Privilege::AgentDefiner, &obj, &NoFacts).is_ok());
    assert_eq!(decide(&Subject::at_door(Door::Mcp), Privilege::AgentDefiner, &Object::db("main").runs_as(true), &NoFacts).unwrap_err().code, "mcp.definer_rights");
    for door in [Door::Api, Door::App, Door::Job, Door::FormHandler, Door::Local] {
        let d = decide(&Subject::at_door(door), Privilege::AgentDefiner, &obj, &NoFacts).unwrap_err();
        assert_eq!((d.status, d.code), (500, "server.internal"), "{:?} is not the agent door", door);
    }
}

#[test]
fn the_local_door_decides_a_file_read_as_the_api_does() {
    let mut only = who(Level::User);
    only.name_file_for_test("A".into(), Rights::of(&[Right::Read]));
    let s = Subject::of_principal(Door::Local, &only);
    assert!(decide(&s, Privilege::FileRead, &Object::db("main").file("A"), &NoFacts).is_ok());
    assert_eq!(reason(decide(&s, Privilege::FileRead, &Object::db("main").file("B"), &NoFacts)), Some("grant"));
}

#[test]
fn the_agent_door_never_writes_and_a_job_made_through_it_is_refused_by_its_door() {
    let p = who(Level::Developer);
    let none = NoFacts;
    let obj = Object::db("main");
    assert!(decide(&Subject::of_principal(Door::Mcp, &p), Privilege::AgentWrite, &obj, &none).is_err());
    for door in [Door::Api, Door::App, Door::Job, Door::FormHandler] {
        assert!(decide(&Subject::of_principal(door, &p), Privilege::AgentWrite, &obj, &none).is_ok());
    }
    // a job runs as its owner: never with a token, never in admin mode
    assert!(decide(&Subject::of_principal(Door::Job, &p), Privilege::JobRunAs, &obj, &none).is_ok());
    let mut elevated = who(Level::Developer);
    elevated.elevated = true;
    assert!(decide(&Subject::of_principal(Door::Job, &elevated), Privilege::JobRunAs, &obj, &none).is_err());
    let mut tokened = who(Level::Developer);
    tokened.token = Some("t1".into());
    assert!(decide(&Subject::of_principal(Door::Job, &tokened), Privilege::JobRunAs, &obj, &none).is_err());
    // no standing at all: the 404 a database nobody may use gives
    let u = user("ann", false, false, false);
    assert_eq!(decide(&Subject::person(Door::Job, &u), Privilege::JobRunAs, &obj, &none).unwrap_err().status, 404);
}

#[test]
fn the_run_right_decides_file_run_on_its_own() {
    let u = user("ann", false, false, false);
    let mut p = who(Level::User);
    p.name_file_for_test("ORDERS".into(), Rights::of(&[Right::Run]));
    let s = session_subject(&u, Some(&p), false);
    let spy = Spy::open();
    assert!(decide(&s, Privilege::FileRun, &Object::db("main").file("ORDERS"), &spy).is_ok());
    for refused in [Privilege::FileRead, Privilege::FileCreate, Privilege::FileUpdate, Privilege::FileDelete] {
        let d = decide(&s, refused, &Object::db("main").file("ORDERS"), &spy).unwrap_err();
        assert_eq!((d.status, d.reason), (403, Some("grant")), "{:?}", refused);
    }
    // a file the grant does not name gives no right at all, run included
    assert!(decide(&s, Privilege::FileRun, &Object::db("main").file("OTHER"), &spy).is_err());
    assert_eq!(spy.count(), 0, "no existence check was asked for");
}

// ---- the words are today's -------------------------------------------------------------------------------------------------------

#[test]
fn the_refusals_say_what_they_said() {
    let u = user("ann", false, true, true);
    let usr = who(Level::User);
    let s = session_subject(&u, Some(&usr), false);
    let spy = Spy::open();
    let d = decide(&s, Privilege::DbDevelop, &Object::db("main"), &spy).unwrap_err();
    assert_eq!((d.status, d.code, d.reason, d.detail.as_str()), (403, "permission.denied", Some("role"), "This needs the developer role in main."));
    let d = decide(&s, Privilege::DbRawRead, &Object::db("main"), &spy).unwrap_err();
    assert_eq!((d.reason, d.gate), (Some("gate"), Some("users_read_raw")));
    let d = decide(&session_subject(&u, None, false), Privilege::DbUse, &Object::db("zz"), &spy).unwrap_err();
    assert_eq!((d.status, d.code, d.reason, d.detail.as_str()), (404, "db.not_found", None, "There is no database zz that you may use."));
    let mut dev = who(Level::Developer);
    dev.name_file_for_test("F".into(), Rights::of(&[Right::Read]));
    let s = session_subject(&u, Some(&dev), false);
    let spy = Spy { file: Ok(false), ..Spy::open() };
    let d = decide(&s, Privilege::FileUpdate, &Object::db("main").file("G").exists(), &spy).unwrap_err();
    assert_eq!((d.status, d.code, d.detail.as_str()), (404, "file.not_found", "There is no file G in main."));
    let d = decide(&s, Privilege::FileUpdate, &Object::db("main").file("F"), &spy).unwrap_err();
    assert_eq!(d.detail, "You may not update the file F. An administrator may give you that right.");
    // a token's scope refuses with the challenge header
    let tok = token("main", Level::User, &["read"]);
    let st = Subject::request(Door::Api, &u, Some(&tok), false);
    let d = decide(&st, Privilege::TokenScope, &Object::db("main").scope("update"), &spy).unwrap_err();
    assert_eq!(d.headers, vec![("WWW-Authenticate", "Bearer error=\"insufficient_scope\", scope=\"update\"".to_string())]);
    assert_eq!(d.detail, "This token's scopes (read) do not include update, which this needs. Make a token with that scope.");
    // a closed token gate names its switch
    let off = Spy { gate: Err(TokenRefusal { code: "token.api_disabled", detail: "x" }), ..Spy::open() };
    let d = decide(&st, Privilege::TokenGate, &Object::db("main"), &off).unwrap_err();
    assert_eq!(d.gate, Some("api_enabled"));
    // the apps pause carries Retry-After
    let paused = Spy { apps_paused: true, ..Spy::open() };
    let d = decide(&st, Privilege::AppOpen, &Object::db("main"), &paused).unwrap_err();
    assert_eq!((d.status, d.code, d.headers), (503, "app.paused", vec![("Retry-After", "60".to_string())]));
}

#[test]
fn the_offer_of_no_open_gate_counts_a_user_and_the_scopes_run_and_deploy_are_a_developer_s() {
    let none = NoFacts;
    for (level, scope, ok) in [
        (Some(Level::Developer), "run", true),
        (Some(Level::Developer), "deploy", true),
        (Some(Level::User), "run", false),
        (Some(Level::User), "deploy", false),
        (Some(Level::User), "create", true),
        (None, "read", true),
        (None, "run", false),
        (None, "deploy", false),
    ] {
        let r = decide(&Subject::offered_to(Door::Api, level), Privilege::OauthOffer, &Object::db("").scope(scope), &none);
        assert_eq!(r.is_ok(), ok, "{:?} {}", level, scope);
    }
}

#[test]
fn consent_proves_the_level_it_returns_and_keeps_its_own_order() {
    let mut u = user("ann", false, false, true);
    let spy = Spy::open();
    let none: &[String] = &[];
    // no role: the role gate, before anything else is asked
    let strict = Spy::strict();
    let s = Subject::person(Door::Api, &u);
    let d = consent(&s, &Object::db("main").people(none).audience_name("mcp"), &strict).unwrap_err();
    assert_eq!((d.gate, d.reason), (Some("role"), Some("gate")));
    u.grants.insert("main".into(), Grant::new(Level::User));
    let s = Subject::person(Door::Api, &u);
    // an agent through MCP: the role before the ai flag
    let d = consent(&s, &Object::db("main").people(none).audience_name("mcp"), &spy).unwrap_err();
    assert_eq!(d.gate, Some("role"));
    assert_eq!(consent(&s, &Object::db("main").people(none).audience_name("api"), &spy), Ok(Level::User));
    // a client limited to other people
    let only = ["bob".to_string()];
    assert_eq!(consent(&s, &Object::db("main").people(&only).audience_name("api"), &Spy::strict()).unwrap_err().gate, Some("people"));
}

// ---- every member: one allow and one refusal ----------------------------------------------------------------------------------

/// For each member: an allowing setup and a refusing one, run through `decide`.  Written whole so a new member is a compile error
/// here too.
fn pair(p: Privilege) -> (Result<(), Denied>, Result<(), Denied>) {
    let open = Spy::open();
    let u = user("ann", false, true, true);
    let mut devu = user("ann", false, true, true);
    devu.grants.insert("main".into(), Grant::new(Level::Developer));
    let mut adm = user("root", true, false, false);
    adm.admin_hash = Some("h".into());
    let usr = who(Level::User);
    let dev = who(Level::Developer);
    let mut elev = who(Level::Developer);
    elev.elevated = true;
    elev.privs = crate::AdminSet::FULL;
    let mut rawp = who(Level::User);
    rawp.raw_read = true;
    let mut aip = who(Level::Developer);
    aip.ai = true;
    let mut osp = who(Level::Developer);
    osp.os = true;
    let tok_ro = token("main", Level::Developer, &["read"]);
    let tok_rw = token("main", Level::Developer, &["read", "update"]);
    let mut oauth_tok = token("main", Level::Developer, &["read"]);
    oauth_tok.oauth = Some(OauthRef { authorization: "a".into(), audience: "mcp".into(), client: "c1".into() });
    let obj = Object::db("main");
    let none = NoFacts;
    fn any_s(pr: &Principal) -> Subject<'_> {
        Subject::of_principal(Door::Api, pr)
    }
    match p {
        Privilege::DbUse => (decide(&any_s(&usr), p, &obj, &none), decide(&session_subject(&u, None, false), p, &obj, &none)),
        Privilege::DbDevelop => (decide(&any_s(&dev), p, &obj, &none), decide(&any_s(&usr), p, &obj, &none)),
        Privilege::DbRawRead => (decide(&any_s(&rawp), p, &obj, &none), decide(&any_s(&usr), p, &obj, &none)),
        Privilege::FileRead | Privilege::FileCreate | Privilege::FileUpdate | Privilege::FileDelete | Privilege::FileRun => {
            let mut only = who(Level::Developer);
            only.name_file_for_test("F".into(), Rights::ALL);
            let mut nothing = who(Level::Developer);
            nothing.name_file_for_test("F".into(), Rights::NONE);
            (decide(&any_s(&only), p, &obj.clone().file("F").exists(), &open), decide(&any_s(&nothing), p, &obj.clone().file("F"), &open))
        }
        Privilege::ProgramRun => {
            let mut denied = who(Level::User);
            denied.name_file_for_test("prog".into(), Rights::NONE);
            (decide(&any_s(&usr), p, &obj.clone().program("prog"), &none), decide(&any_s(&denied), p, &obj.clone().program("prog"), &none))
        }
        Privilege::DbPromote => {
            let off = Spy { promote: false, ..Spy::open() };
            (decide(&session_subject(&u, Some(&dev), false), p, &obj, &open), decide(&session_subject(&u, Some(&dev), false), p, &obj, &off))
        }
        Privilege::SystemAdmin => (decide(&session_subject(&adm, None, true), p, &obj, &none), decide(&session_subject(&adm, None, false), p, &obj, &none)),
        Privilege::DbAdmin => (decide(&session_subject(&adm, None, true), p, &obj, &open), decide(&session_subject(&u, None, true), p, &obj, &open)),
        Privilege::SessionPerson => (decide(&session_subject(&u, None, false), p, &obj, &none), decide(&Subject::request(Door::Api, &u, Some(&tok_ro), false), p, &obj, &none)),
        Privilege::AppPreview => (decide(&any_s(&dev), p, &obj, &none), decide(&any_s(&usr), p, &obj, &none)),
        Privilege::AppOpen => {
            let off = Spy { apps_enabled: false, ..Spy::open() };
            (decide(&any_s(&dev), p, &obj, &open), decide(&any_s(&dev), p, &obj, &off))
        }
        Privilege::AppUse => {
            let aud = Audience { people: vec!["ann".into()], roles: vec![] };
            let other = Audience { people: vec!["bob".into()], roles: vec![Level::Developer] };
            (decide(&any_s(&usr), p, &obj.clone().audience(Some(&aud)), &none), decide(&any_s(&usr), p, &obj.clone().audience(Some(&other)), &none))
        }
        Privilege::McpUse => {
            let ok = Subject::request(Door::Mcp, &devu, Some(&tok_ro), false).with_principal(Some(&dev));
            let off = Subject::request(Door::Mcp, &devu, Some(&tok_ro), false).with_principal(Some(&usr));
            (decide(&ok, p, &obj, &open), decide(&off, p, &obj, &open))
        }
        Privilege::AiPerson => (decide(&any_s(&aip), p, &obj, &none), decide(&any_s(&dev), p, &obj, &none)),
        Privilege::AiData => (decide(&any_s(&rawp), p, &obj, &none), decide(&any_s(&usr), p, &obj, &none)),
        Privilege::AiDev => (decide(&any_s(&dev), p, &obj, &none), decide(&any_s(&rawp), p, &obj, &none)),
        Privilege::OauthOffer => (
            decide(&Subject::offered_to(Door::Api, Some(Level::Developer)), p, &obj.clone().scope("run"), &none),
            decide(&Subject::offered_to(Door::Api, None), p, &obj.clone().scope("run"), &none),
        ),
        Privilege::OauthGate => {
            let ok = Subject::request(Door::Api, &devu, Some(&oauth_tok), false);
            let off = Spy { oauth_on: false, ..Spy::open() };
            (decide(&ok, p, &obj.clone().client("c1"), &open), decide(&ok, p, &obj.clone().client("c1"), &off))
        }
        Privilege::OauthConsent => {
            let s = Subject::person(Door::Api, &devu);
            let none_people: &[String] = &[];
            let off = Spy { gate: Err(TokenRefusal { code: "token.api_off", detail: "x" }), ..Spy::open() };
            (decide(&s, p, &obj.clone().people(none_people).audience_name("api"), &open), decide(&s, p, &obj.clone().people(none_people).audience_name("api"), &off))
        }
        Privilege::OpsAll => (decide(&session_subject(&adm, None, true), p, &obj, &none), decide(&session_subject(&adm, None, false), p, &obj, &none)),
        Privilege::BulkCancel => (decide(&any_s(&dev), p, &obj.clone().owner(Some("ann")), &none), decide(&any_s(&dev), p, &obj.clone().owner(Some("bob")), &none)),
        Privilege::BulkPlan => (
            decide(&any_s(&dev), p, &obj.clone().owner(Some("ann")).plan_db(Some("main")), &none),
            decide(&any_s(&dev), p, &obj.clone().owner(Some("ann")).plan_db(Some("other")), &none),
        ),
        Privilege::ApprovalSee => (decide(&session_subject(&u, None, false), p, &obj.clone().owner(Some("ann")), &none), decide(&session_subject(&u, None, false), p, &obj.clone().owner(Some("bob")), &none)),
        Privilege::ApprovalApprove => (decide(&session_subject(&u, None, false), p, &obj.clone().owner(Some("ann")), &none), decide(&session_subject(&adm, None, true), p, &obj.clone().owner(Some("ann")), &none)),
        Privilege::ApprovalAgentGates => {
            let off = Spy { ai_enabled: false, ..Spy::open() };
            (decide(&session_subject(&u, None, false), p, &obj, &open), decide(&session_subject(&u, None, false), p, &obj, &off))
        }
        Privilege::CatalogAdminOp => (decide(&any_s(&elev), p, &obj.clone().admin_only(Some(true)), &none), decide(&any_s(&dev), p, &obj.clone().admin_only(Some(true)), &none)),
        Privilege::BreakGlass => (decide(&any_s(&elev), p, &obj, &none), decide(&any_s(&dev), p, &obj, &none)),
        Privilege::FieldDecrypt => {
            let mut granted = who(Level::Developer);
            granted.decrypt.insert("F".into(), vec![1]);
            (decide(&any_s(&granted), p, &obj.clone().file("F").field(1), &none), decide(&any_s(&dev), p, &obj.clone().file("F").field(1), &none))
        }
        Privilege::FieldWriteEncrypted => (decide(&any_s(&dev), p, &obj.clone().masked(false), &none), decide(&any_s(&dev), p, &obj.clone().masked(true), &none)),
        Privilege::TokenScope => (
            decide(&Subject::request(Door::Api, &u, Some(&tok_rw), false), p, &obj.clone().scope("update"), &none),
            decide(&Subject::request(Door::Api, &u, Some(&tok_ro), false), p, &obj.clone().scope("update"), &none),
        ),
        Privilege::TokenGate => {
            let off = Spy { gate: Err(TokenRefusal { code: "token.api_off", detail: "x" }), ..Spy::open() };
            (decide(&session_subject(&u, None, false), p, &obj, &open), decide(&session_subject(&u, None, false), p, &obj, &off))
        }
        Privilege::AgentWrite => (decide(&Subject::of_principal(Door::Api, &dev), p, &obj, &none), decide(&Subject::of_principal(Door::Mcp, &dev), p, &obj, &none)),
        Privilege::AgentDefiner => (decide(&Subject::of_principal(Door::Mcp, &dev), p, &obj.clone().runs_as(false), &none), decide(&Subject::of_principal(Door::Mcp, &dev), p, &obj.clone().runs_as(true), &none)),
        Privilege::CorsCookie => (decide(&any_s(&dev), p, &obj.clone().cross_cookie(false), &none), decide(&any_s(&dev), p, &obj.clone().cross_cookie(true), &none)),
        Privilege::ProgramWrite => {
            let mut ro = who(Level::Developer);
            ro.name_file_for_test("F".into(), Rights::of(&[Right::Read]));
            (decide(&any_s(&dev), p, &obj.clone().file("F"), &none), decide(&any_s(&ro), p, &obj.clone().file("F"), &none))
        }
        Privilege::ProgramFileEncrypted => (decide(&any_s(&dev), p, &obj.clone().encrypted(false), &none), decide(&any_s(&dev), p, &obj.clone().encrypted(true), &none)),
        Privilege::ProgramDefiner => (decide(&any_s(&dev), p, &obj.clone().approved_definer(true).runs_as(true), &none), decide(&any_s(&dev), p, &obj.clone().approved_definer(false).runs_as(true), &none)),
        Privilege::ProgramOs => (decide(&any_s(&osp), p, &obj.clone().approved_os(true), &none), decide(&any_s(&dev), p, &obj.clone().approved_os(true), &none)),
        Privilege::JobRunAs => (decide(&any_s(&dev), p, &obj, &none), decide(&any_s(&elev), p, &obj, &none)),
    }
}

#[test]
fn every_privilege_has_an_allow_and_a_refusal() {
    let mut seen = std::collections::HashSet::new();
    for p in Privilege::ALL {
        assert!(seen.insert(p.name()), "the name {} is used twice", p.name());
        let (allow, refuse) = pair(p);
        assert!(allow.is_ok(), "{} should allow: {:?}", p.name(), allow);
        assert!(refuse.is_err(), "{} should refuse", p.name());
    }
    assert_eq!(seen.len(), Privilege::ALL.len());
}

// ---- an unset fact is a fault, never a quiet answer (S4) -----------------------------------------------------------------------

#[test]
fn a_fact_the_door_did_not_set_is_a_fault_and_never_a_quiet_answer() {
    let dev = who(Level::Developer);
    let none = NoFacts;
    let s = Subject::of_principal(Door::Mcp, &dev);
    for p in [Privilege::FieldWriteEncrypted, Privilege::AgentDefiner, Privilege::CorsCookie, Privilege::ProgramFileEncrypted, Privilege::ProgramDefiner] {
        let d = decide(&s, p, &Object::db("main"), &none).unwrap_err();
        assert_eq!(d.status, 500, "{:?}", p);
    }
    // an app's gate asked about a token that is not an app's
    let u = user("ann", false, true, true);
    let tok = token("main", Level::User, &["read"]);
    let st = Subject::request(Door::Api, &u, Some(&tok), false);
    assert_eq!(decide(&st, Privilege::OauthGate, &Object::db("main").client("c1"), &Spy::open()).unwrap_err().status, 500);
    // a scope check for a principal that carries a token the door did not hand over
    let mut tp = who(Level::User);
    tp.token = Some("t1".to_string());
    let sp = Subject::of_principal(Door::Api, &tp);
    assert_eq!(decide(&sp, Privilege::TokenScope, &Object::db("main").scope("read"), &none).unwrap_err().status, 500);
}

// ---- Principal's privacy (X6, X7) ----------------------------------------------------------------------------------------------

#[test]
fn an_agent_principal_has_lost_decrypt_os_and_admin_mode_and_nothing_else() {
    let mut p = who(Level::Developer);
    p.decrypt.insert("F".into(), vec![1]);
    p.os = true;
    p.elevated = true;
    p.raw_read = true;
    p.name_file_for_test("F".into(), Rights::of(&[Right::Read]));
    let a = p.clone().for_agent();
    assert!(a.decrypt.is_empty() && !a.os && !a.elevated);
    assert!(a.raw_read && a.level == Level::Developer && a.parts == p.parts && a.user == p.user);
}

// ---- authz-b2 C21 ------------------------------------------------------------------------------------------------------------

/// A db_admin whose promotion holds a change only admin mode makes is told what it lacks (every admin privilege), not to "enter admin mode".
#[test]
fn a_db_admins_refused_catalog_admin_operation_names_the_privilege_it_lacks() {
    let mut p = who(Level::Developer);
    p.elevated = true;
    p.db_admin = true;
    let s = Subject::of_principal(Door::Api, &p);
    let d = decide(&s, Privilege::CatalogAdminOp, &Object::db("main").admin_only(Some(true)), &NoFacts).unwrap_err();
    assert_eq!((d.status, d.reason), (403, Some("privilege")), "{}", d.detail);
    assert!(d.detail.contains("every admin privilege"), "{}", d.detail);
}
