// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-b2 over HTTP: the administrator of one database (`db_admin`) and its routes, the step-up (one code, one act, in the order R11 / F8
//! sets), the deployer's `promote`, the system setting `rights.second_person`, and the clearing of a database name at creation.

mod common;

use auth::jx::Get;
use auth::AdminSet;
use common::*;
use text::json::Json;

const USERS: &str = "/api/v1/system/users";

/// The member that spends the person's next code (elevation used this step's; the next is the one step-up of the minute).
fn step_up(name: &str) -> String {
    format!("\"step_up\":{{\"code\":\"{}\"}}", code_at(name, 1))
}

/// A person who may enter admin mode (a second factor and an admin password) and holds no privilege.
fn plain(env: &Env, name: &str, dbs: &[&str]) {
    let sys = env.sys();
    sys.add_user(name, "", PW, false, false, "test").unwrap();
    sys.set_totp(name, &secret_of(name), "test").unwrap();
    for d in dbs {
        sys.set_db_admin(name, d, true, "test", "local").unwrap();
    }
    sys.set_admin_password(name, ADMIN_PW, "test").unwrap();
}

fn etag_of(c: &Client, user: &str) -> String {
    c.get(&format!("{}/{}/db-admin", USERS, user)).header("etag").expect("an ETag").to_string()
}

#[test]
fn the_db_admin_routes_give_and_take_in_the_order_the_table_sets() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let path = format!("{}/user1/db-admin/main", USERS);
    let g = a.get(&format!("{}/user1/db-admin", USERS));
    assert_eq!(g.status, 200, "{}", g.text());
    assert!(g.text().contains("\"databases\":[]"), "{}", g.text());
    let tag = g.header("etag").unwrap().to_string();
    // 404 first (person, then database), then the precondition, then the body, then the typed name, then the step-up
    assert_eq!(a.put(&format!("{}/nobody-here/db-admin/main", USERS), &[("If-Match", &tag)], "{}").status, 404);
    assert_eq!(a.put(&format!("{}/user1/db-admin/nodb", USERS), &[("If-Match", &tag)], "{}").status, 404);
    assert_eq!(a.put(&path, &[], "{}").status, 428);
    assert_eq!(a.put(&path, &[("If-Match", "\"stale\"")], "{}").status, 412);
    let r = a.put(&path, &[("If-Match", &tag)], "{}");
    assert_eq!((r.status, r.code()), (422, "rights.confirm".to_string()), "{}", r.text());
    let r = a.put(&path, &[("If-Match", &tag)], r#"{"confirm_name":"user1"}"#);
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    assert!(env.sys().user("user1").unwrap().unwrap().db_admin.is_empty(), "a refused give stores nothing");
    // a wrong code is 401 and does not spend the person's code; the right one gives
    let r = a.put(&path, &[("If-Match", &tag)], r#"{"confirm_name":"user1","step_up":{"code":"000000"}}"#);
    assert_eq!(r.status, 401, "{}", r.text());
    let body = format!(r#"{{"confirm_name":"user1",{}}}"#, step_up("admin1"));
    let r = a.put(&path, &[("If-Match", &tag)], &body);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("\"databases\":[\"main\"]"), "{}", r.text());
    assert!(env.sys().user("user1").unwrap().unwrap().db_admin.contains("main"));
    // the same code is spent: one code, one act
    let tag = etag_of(&a, "user1");
    let r = a.put(&format!("{}/user1/db-admin/other", USERS), &[("If-Match", &tag)], &body);
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    // taking needs no code and no typed name; taking what is not held is 404
    assert_eq!(a.delete(&path, &[]).status, 428);
    let r = a.delete(&path, &[("If-Match", &tag)]);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(env.sys().user("user1").unwrap().unwrap().db_admin.is_empty());
    let tag = etag_of(&a, "user1");
    let r = a.delete(&path, &[("If-Match", &tag)]);
    assert_eq!((r.status, r.code()), (404, "db_admin.not_held".to_string()), "{}", r.text());
}

#[test]
fn nobody_gives_themself_db_admin_and_a_db_admin_reaches_only_its_own_database() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    let c = env.elevated("sam");
    let a = env.elevated("admin1");
    // a marked route of its own database answers; another database is refused by privilege; an unmarked route is too
    let grant = "/api/v1/system/users/user1/grants/main";
    assert_eq!(c.get(grant).status, 200, "{}", c.get(grant).text());
    let r = c.get("/api/v1/system/users/user1/grants/other");
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    let r = c.get(USERS);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    // it gives no db_admin (no admin_grants_admin) and never to itself
    let tag = etag_of(&a, "sam");
    let r = c.put(&format!("{}/sam/db-admin/main", USERS), &[("If-Match", &tag)], &format!(r#"{{"confirm_name":"sam",{}}}"#, step_up("sam")));
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    // the session and whoami say so; a person without it sees an empty list
    assert!(c.get("/api/v1/system/session").text().contains("\"db_admin\":[\"main\"]"));
    assert!(a.get("/api/v1/system/session").text().contains("\"db_admin\":[]"));
    // taking it ends the admin mode of a person with nothing else
    env.sys().set_db_admin("sam", "main", false, "test", "local").unwrap();
    assert_ne!(c.get(grant).status, 200);
}

#[test]
fn second_person_required_refuses_self_widening_and_is_loosened_only_at_the_command_line() {
    let env = Env::new();
    let a = env.elevated("admin1");
    // delivered as self; the web may tighten it (it is a loosening to say self again, so the web refuses that)
    let r = a.patch("/api/v1/system/settings", &[], r#"{"rights.second_person":"required"}"#);
    assert!(r.status == 200 || r.status == 202, "{}", r.text());
    assert!(env.sys().second_person_required());
    let r = a.patch("/api/v1/system/settings", &[], r#"{"rights.second_person":"self"}"#);
    assert_eq!((r.status, r.reason()), (403, "second_person".to_string()), "{}", r.text());
    assert!(env.sys().second_person_required());
    // a full administrator widens their own grant: refused as self-widening under required
    let r = a.put("/api/v1/system/users/admin1/grants/main", &[], &format!(r#"{{"role":"developer","files":{{}},"os":true,{}}}"#, step_up("admin1")));
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    // another person's grant is not
    let r = a.put("/api/v1/system/users/user1/grants/main", &[], &format!(r#"{{"role":"user","files":{{}},"os":true,{}}}"#, step_up("admin1")));
    assert_eq!(r.status, 200, "{}", r.text());
    env.sys().set_system_setting("rights.second_person", "self", "test", "local").unwrap();
    assert!(!env.sys().second_person_required());
}

#[test]
fn a_deployer_promotes_in_a_session_whatever_developers_promote_says_and_the_grant_says_deployer() {
    let env = Env::new();
    let a = env.elevated("admin1");
    // promote is a developer's right only
    let r = a.put("/api/v1/system/users/user1/grants/main", &[], r#"{"role":"user","files":{},"promote":true}"#);
    assert_eq!((r.status, r.code()), (422, "rights.invalid".to_string()), "{}", r.text());
    // giving it is wide: the step-up
    let body = r#"{"role":"developer","files":{},"promote":true}"#;
    let r = a.put("/api/v1/system/users/dev2/grants/main", &[], body);
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    let with = format!(r#"{{"role":"developer","files":{{}},"promote":true,{}}}"#, step_up("admin1"));
    let r = a.put("/api/v1/system/users/dev2/grants/main", &[], &with);
    assert_eq!(r.status, 200, "{}", r.text());
    let g = env.sys().user("dev2").unwrap().unwrap().grants.get("main").cloned().unwrap();
    assert!(g.promote && g.preset() == "deployer");
    assert!(a.get("/api/v1/system/users/dev2/grants/main").text().contains("\"promote\":true"));
    // the stored record of a person who never had it carries no promote member (C26)
    let t = env.sys().user("dev1").unwrap().unwrap().to_json().to_text();
    assert!(!t.contains("promote") && !t.contains("db_admin"), "{}", t);
}

#[test]
fn a_database_made_again_under_a_name_inherits_no_administrator() {
    let env = Env::new();
    plain(&env, "sam", &["gone", "main"]);
    env.sys().clear_db_admin_name("gone", "test", "local").unwrap();
    let u = env.sys().user("sam").unwrap().unwrap();
    assert_eq!(u.db_admin.iter().cloned().collect::<Vec<_>>(), vec!["main"]);
    // the list answers state, not stored text: an ordinary person's record never grows
    let before = env.sys().user("user1").unwrap().unwrap().to_json().to_text();
    let _ = env.sys().user("user1");
    assert_eq!(env.sys().user("user1").unwrap().unwrap().to_json().to_text(), before);
    let _ = (AdminSet::NONE, Json::Null);
}

/// F3 over HTTP: under `required`, a person made by `admin1` (and given the admin privileges by them) may not widen `admin1`'s rights for 24
/// hours, but may widen anyone else's.
#[test]
fn the_puppet_rule_refuses_the_person_a_holder_made_widening_that_holder() {
    let env = Env::new();
    env.sys().set_system_setting("rights.second_person", "required", "test", "local").unwrap();
    let sys = env.sys();
    sys.add_user("pup", "", PW, false, false, "admin1 (elevated)").unwrap();
    sys.set_totp("pup", &secret_of("pup"), "pup").unwrap();
    sys.set_admin_privileges("pup", AdminSet::FULL, "admin1 (elevated)", "local", "local", None).unwrap();
    sys.set_admin_password("pup", ADMIN_PW, "pup").unwrap();
    let c = env.elevated("pup");
    let os = |step: String| format!(r#"{{"role":"developer","files":{{}},"os":true,{}}}"#, step);
    // admin1 made pup: pup widening admin1 is refused, before the code is looked at
    let r = c.put("/api/v1/system/users/admin1/grants/main", &[], &os(step_up("pup")));
    assert_eq!((r.status, r.reason()), (403, "second_person".to_string()), "{}", r.text());
    assert!(!env.sys().user("admin1").unwrap().unwrap().grants["main"].os, "nothing was stored");
    // anyone else's rights, pup may widen (the code was not spent by the refusal)
    let r = c.put("/api/v1/system/users/user1/grants/main", &[], &os(step_up("pup")));
    assert_eq!(r.status, 200, "{}", r.text());
    // and after the wait it is over: the rule is the record's age
    assert!(env.sys().was_acted_on_by("pup", "admin1"));
    // F3's window: an act older than 24 hours no longer counts; just inside it still does
    let now = http::timefmt::now_ms();
    assert!(env.sys().was_acted_on_by_at("pup", "admin1", now + auth::User::PUPPET_WAIT_MS - 60_000));
    assert!(!env.sys().was_acted_on_by_at("pup", "admin1", now + auth::User::PUPPET_WAIT_MS + 60_000));
    // C24: removing the person deletes their entries, as subject and as actor
    env.sys().remove_user("pup", "test", "local").unwrap();
    assert!(!env.sys().was_acted_on_by("pup", "admin1"));
}

/// F12: `acted_by` is in no answer (the users made by the harness all carry one).
#[test]
fn acted_by_is_in_no_answer() {
    let env = Env::new();
    let a = env.elevated("admin1");
    assert!(env.sys().was_acted_on_by("user1", "test"), "the record has it");
    let stored = env.sys().user("user1").unwrap().unwrap().to_json().to_text();
    assert!(!stored.contains("acted_by"), "not on the user record: {}", stored);
    for path in ["/api/v1/system/users", "/api/v1/system/users/user1", "/api/v1/system/session", "/api/v1/system/whoami"] {
        let r = a.get(path);
        assert!(!r.text().contains("acted_by"), "{}: {}", path, r.text());
    }
    let json = settings_cmd_user(&env, &["list", "--format", "json"]);
    assert!(!json.contains("acted_by") && json.contains("db_admin"), "{}", json);
}

fn settings_cmd_user(env: &Env, args: &[&str]) -> String {
    use std::sync::Once;
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| server::local::register_commands(&server::local::builtin_commands()));
    let mut all: Vec<Vec<u8>> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
    all.push(b"--data-dir".to_vec());
    all.push(env.dir.display().to_string().into_bytes());
    match server::local::send(&env.dir.join("admin.sock"), "user", &all, b"") {
        Ok(x) => String::from_utf8_lossy(&x.stdout).into_owned(),
        Err(server::local::SendError::NoServer(m)) | Err(server::local::SendError::Refused(m)) => panic!("{:?}: {}", args, m),
    }
}

/// R6: a role edit is wide when a holder's decrypt reach grows (they hold decrypt on a file's field and the role now reads that file).
#[test]
fn a_role_edit_that_grows_a_holders_decrypt_reach_needs_the_step_up_and_other_edits_do_not() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "f", &[("A", "text"), ("B", "text")]);
    let a = env.elevated("admin1");
    encrypt_fields(&a, "f", &["B"]);
    // a role with no read on f; nobody holds it yet, so the creation needs nothing (a step_up sent is ignored)
    let r = a.post("/api/v1/system/roles", &format!(r#"{{"name":"clerk","level":"user","files":{{"f":[]}},{}}}"#, step_up("admin1")));
    assert_eq!(r.status, 201, "{}", r.text());
    let mut g = auth::Grant::new(auth::Level::User);
    g.set_defaults(auth::Rights::NONE, auth::Rights::NONE);
    g.set_roles(vec!["clerk".to_string()]);
    g.decrypt.insert("f".into(), vec![2]);
    env.sys().set_grant("nobody", "main", Some(g), "test").unwrap();
    let list = a.get("/api/v1/system/roles").json();
    let etag = match auth::jx::Get::get(&list, "items") {
        Some(Json::Arr(v)) => v.iter().find(|x| auth::jx::Get::str(*x, "name") == Some("clerk")).and_then(|x| auth::jx::Get::str(x, "etag").map(str::to_string)).unwrap(),
        _ => panic!("{}", list.to_text()),
    };
    let wider = |step: Option<String>| format!(r#"{{"name":"clerk","level":"user","files":{{"f":["read"]}},"confirm_name":"clerk"{}}}"#, step.map(|s| format!(",{}", s)).unwrap_or_default());
    let r = a.put("/api/v1/system/roles/clerk", &[("If-Match", &etag)], &wider(None));
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    let r = a.put("/api/v1/system/roles/clerk", &[("If-Match", &etag)], &wider(Some(step_up("admin1"))));
    assert_eq!(r.status, 200, "{}", r.text());
}

/// R8: a person with db_admin and no system privilege lists their set, and what their grants reach - not every database.
#[test]
fn a_db_admin_lists_their_databases_and_not_every_database() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    let names = |c: &Client| -> Vec<String> {
        match auth::jx::Get::get(&c.get("/api/v1/dbs").json(), "items") {
            Some(Json::Arr(v)) => v.iter().filter_map(|x| auth::jx::Get::str(x, "name").map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    };
    let c = env.elevated("sam");
    assert_eq!(names(&c), vec!["main"], "the set only");
    env.sys().set_grant("sam", "other", Some(auth::Grant::new(auth::Level::User)), "test").unwrap();
    assert_eq!(names(&c), vec!["main", "other"], "the set and what their grants reach");
    assert_eq!(names(&env.elevated("admin1")), vec!["main", "other"], "a system privilege lists every database, as before");
}

/// F4, the audience half: a db_admin may narrow an app's audience; widening it needs admin_grants_admin (403 reason privilege).
#[test]
fn a_db_admin_may_narrow_an_audience_and_not_widen_it() {
    fn esc(s: &str) -> String {
        let mut o = String::new();
        text::json::write_string(&mut o, s);
        o
    }
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let dev = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(dev.post("/api/v1/dbs/main/files", r#"{"name":"ORDERS"}"#).status, 201);
    let r = dev.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":1,"type":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let form = r#"{"webmv":1,"file":"ORDERS","allow":["read"],"sections":[{"fields":["status"]}]}"#;
    let app = r#"{"webmv":1,"title":"Shop","menu":[{"label":"Orders","form":"orders"}]}"#;
    let files = [("forms/orders.form.json", form), ("apps/shop.app.json", app)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post("/api/v1/dbs/main/deployments", &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", auth::jx::Get::num(&r.json(), "version").unwrap()).status, 200);
    let a = env.elevated("admin1");
    assert_eq!(a.patch("/api/v1/dbs/main/settings", &[], r#"{"apps_enabled":true}"#).status, 200);
    let aud = "/api/v1/dbs/main/apps/shop/audience";
    assert_eq!(a.put(aud, &[], r#"{"roles":["user"]}"#).status, 200);
    plain(&env, "sam", &["main"]);
    let s = env.elevated("sam");
    let r = s.put(aud, &[], r#"{"roles":["user","developer"]}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "widening: {}", r.text());
    let r = s.put(aud, &[], r#"{"roles":["user"],"people":["dev1"]}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "adding a person widens: {}", r.text());
    let r = s.put(aud, &[], r#"{"roles":[]}"#);
    assert_eq!(r.status, 200, "narrowing: {}", r.text());
}

/// `wmv settings set rights.second_person required`, once, at the machine.
#[test]
fn the_command_line_sets_second_person_required() {
    let env = Env::new();
    let r = settings_cmd(&env, &["set", "rights.second_person", "required"]);
    assert_eq!(r.exit, 0, "{:?}", String::from_utf8_lossy(&r.stdout));
    assert!(env.sys().second_person_required());
}

/// P1, P2: the step-up refusal's detail is exactly one sentence; a code used already says `reused` in the Problem's `params`.
#[test]
fn the_step_up_refusal_is_one_sentence_and_a_reused_code_is_in_params() {
    let env = Env::new();
    let a = env.elevated("admin1");
    let path = format!("{}/user1/db-admin/main", USERS);
    let tag = etag_of(&a, "user1");
    let r = a.put(&path, &[("If-Match", &tag)], r#"{"confirm_name":"user1"}"#);
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    assert_eq!(r.json().str("detail"), Some("This change needs a fresh second-factor code."), "{}", r.text());
    let body = format!(r#"{{"confirm_name":"user1",{}}}"#, step_up("admin1"));
    assert_eq!(a.put(&path, &[("If-Match", &tag)], &body).status, 200);
    let tag = etag_of(&a, "user1");
    let r = a.put(&format!("{}/user1/db-admin/other", USERS), &[("If-Match", &tag)], &body);
    assert_eq!((r.status, r.reason()), (403, "step_up".to_string()), "{}", r.text());
    let j = r.json();
    assert_eq!(j.get("params").and_then(|p| p.boolean("reused")), Some(true), "{}", r.text());
    assert!(j.get("reused").is_none(), "not at the top level: {}", r.text());
}

/// P3: `GET /system/session/access` does not carry `db_admin` (the session, whoami and the user objects do).
#[test]
fn the_access_answer_does_not_carry_db_admin_and_the_others_do() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    let c = env.elevated("sam");
    let r = c.get("/api/v1/system/session/access");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!r.text().contains("db_admin"), "{}", r.text());
    assert!(c.get("/api/v1/whoami").text().contains("\"db_admin\":[\"main\"]"), "{}", c.get("/api/v1/whoami").text());
    assert!(c.get("/api/v1/system/session").text().contains("\"db_admin\":[\"main\"]"));
}

/// A person with some admin privileges and no db_admin, in admin mode.
fn partial(env: &Env, name: &str, privs: &[auth::AdminPrivilege]) {
    let sys = env.sys();
    sys.add_user(name, "", PW, false, false, "test").unwrap();
    sys.set_totp(name, &secret_of(name), "test").unwrap();
    sys.set_admin_privileges(name, AdminSet::of(privs), "test", "local", "local", None).unwrap();
    sys.set_admin_password(name, ADMIN_PW, "test").unwrap();
}

/// P10 (R9): a person who administers a database is privileged: the acts on them need admin_grants_admin, as for one with a privilege.
#[test]
fn a_person_with_only_db_admin_is_privileged_for_the_acts_on_people() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    partial(&env, "pa", &[auth::AdminPrivilege::UsersAdmin]);
    let c = env.elevated("pa");
    let r = c.patch(&format!("{}/sam", USERS), &[], r#"{"locked":true}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert!(r.text().contains("admin_grants_admin"), "{}", r.text());
    assert!(env.sys().user("sam").unwrap().unwrap().state != auth::State::Locked, "nothing was stored");
    // an ordinary person is users_admin's to lock
    let r = c.patch(&format!("{}/user1", USERS), &[], r#"{"locked":true}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // a person's own tokens for a db_admin are an admin_grants_admin act too
    let r = c.post("/api/v1/system/tokens", r#"{"user":"sam","db":"main","role":"user","name":"x","days":1}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
}

/// P6 (B2-5): a db_admin's loosening is refused naming settings_admin first; its tightening passes.
#[test]
fn a_db_admins_loosening_is_refused_naming_settings_admin() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    let c = env.elevated("sam");
    let a = env.elevated("admin1");
    let r = c.patch("/api/v1/dbs/main/settings", &[], r#"{"users_read_raw":true}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert!(r.text().contains("settings_admin"), "{}", r.text());
    // a full administrator turns it on; the db_admin tightens it again
    assert_eq!(a.patch("/api/v1/dbs/main/settings", &[], r#"{"users_read_raw":true}"#).status, 200);
    let r = c.patch("/api/v1/dbs/main/settings", &[], r#"{"users_read_raw":false}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // un-marking a file sensitive is a loosening too
    let dev = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(make_file(&dev, "S", "").status, 201);
    assert_eq!(a.patch("/api/v1/dbs/main/files/S", &[], r#"{"sensitive":true}"#).status, 200);
    let r = c.patch("/api/v1/dbs/main/files/S", &[], r#"{"sensitive":false}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert!(r.text().contains("settings_admin"), "{}", r.text());
}

/// P7, P8, P9: a role edit by a db_admin follows the grant path (self: rights.self; a peer holder: admin_grants_admin); X3's detail and a
/// named role's `promote`.
#[test]
fn a_db_admins_role_edit_follows_the_grant_rules_and_a_named_role_has_no_promote() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "f", &[("A", "text")]);
    let a = env.elevated("admin1");
    let roles = "/api/v1/dbs/main/roles";
    let r = a.post(roles, r#"{"name":"clerk","level":"user","files":{"f":[]}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    // P9: a role holds no promote
    let r = a.post(roles, r#"{"name":"deploys","level":"developer","files":{},"promote":true}"#);
    assert_eq!((r.status, r.code()), (422, "role.invalid".to_string()), "{}", r.text());
    plain(&env, "sam", &["main"]);
    plain(&env, "pee", &["main"]);
    let holds = |name: &str| {
        let mut g = auth::Grant::new(auth::Level::User);
        g.set_defaults(auth::Rights::NONE, auth::Rights::NONE);
        g.set_roles(vec!["clerk".to_string()]);
        env.sys().set_grant(name, "main", Some(g), "test").unwrap();
    };
    let etag = || {
        let list = a.get(roles).json();
        match Get::get(&list, "items") {
            Some(Json::Arr(v)) => v.iter().find(|x| Get::str(*x, "name") == Some("clerk")).and_then(|x| Get::str(x, "etag").map(str::to_string)).unwrap(),
            _ => panic!("{}", list.to_text()),
        }
    };
    let wider = r#"{"name":"clerk","level":"user","files":{"f":["read"]}}"#;
    let s = env.elevated("sam");
    holds("sam");
    let r = s.put(&format!("{}/clerk", roles), &[("If-Match", &etag())], wider);
    assert_eq!((r.status, r.code()), (403, "rights.self".to_string()), "{}", r.text());
    // sam holds nothing now; a peer (an administrator of the database) holds the role
    env.sys().set_grant("sam", "main", None, "test").unwrap();
    holds("pee");
    let r = s.put(&format!("{}/clerk", roles), &[("If-Match", &etag())], wider);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert!(r.text().contains("admin_grants_admin"), "{}", r.text());
    // nobody privileged holds it: the db_admin edits
    env.sys().set_grant("pee", "main", None, "test").unwrap();
    let r = s.put(&format!("{}/clerk", roles), &[("If-Match", &etag())], wider);
    assert_eq!(r.status, 200, "{}", r.text());
    // P8: X3's detail
    assert_eq!(a.put("/api/v1/system/users/user1/grants/main", &[], r#"{"role":"user","files":{}}"#).status, 200);
    let r = a.post("/api/v1/system/rights/say", r#"{"say":"revoke update on f in main from user1"}"#);
    assert_eq!((r.status, r.code()), (409, "rights.revoke_too_wide".to_string()), "{}", r.text());
    assert!(r.text().contains("make it Custom: name every file, or give files made later with admin_grants_admin"), "{}", r.text());
}

/// C21: a db_admin has no data arm: records, and bulk plans and runs, are decided by their own grant; another person's operation is seen
/// as status and counts only.
#[test]
fn a_db_admin_has_no_data_arm_and_sees_another_persons_operation_without_its_content() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "f", &[("A", "text")]);
    plain(&env, "sam", &["main"]);
    let s = env.elevated("sam");
    for (what, r) in [
        ("a record", s.get("/api/v1/dbs/main/files/f/records/1")),
        ("a bulk plan", s.post("/api/v1/dbs/main/bulk/plan", "{}")),
        ("a catalog change", s.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"define_field","file":"f","name":"B","pos":2,"type":"text"}"#)),
    ] {
        assert!(r.status == 403 || r.status == 404, "{}: {} {}", what, r.status, r.text());
    }
    // with a developer grant the bulk plan is decided by it: the body is looked at (422), not the person's role
    env.sys().set_grant("sam", "main", Some(auth::Grant::new(auth::Level::Developer)), "test").unwrap();
    let r = s.post("/api/v1/dbs/main/bulk/plan", "{}");
    assert!(r.status != 403 && r.status != 404, "{} {}", r.status, r.text());
    // another person's operation: status and counts, never the result
    let a = env.elevated("admin1");
    let r = a.send("GET", "/api/v1/dbs/main/audit/verify", &[("Prefer", "respond-async")], None);
    assert_eq!(r.status, 202, "{}", r.text());
    let loc = r.header("Location").unwrap().to_string();
    let t0 = std::time::Instant::now();
    loop {
        let own = a.get(&loc).json();
        if own.str("state") == Some("succeeded") {
            assert!(own.get("result").is_some(), "the owner sees the result");
            break;
        }
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "{}", own.to_text());
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let r = s.get(&loc);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.json().get("result").is_none() && r.json().get("problem").is_none() && r.json().get("progress").is_some(), "{}", r.text());
    let list = s.get("/api/v1/dbs/main/operations").json();
    assert!(matches!(Get::get(&list, "items"), Some(Json::Arr(v)) if v.iter().any(|o| Get::str(o, "id") == r.json().str("id") && o.get("result").is_none())), "{}", list.to_text());
    // a person who is not an administrator of the database finds nothing
    let d = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(d.get(&loc).status, 404);
}

/// C22: a door marked "any privilege" answers a person with db_admin and nothing else with its own refusal first.
#[test]
fn a_db_admin_only_person_at_the_any_privilege_door_gets_the_doors_own_refusal() {
    let env = Env::new();
    plain(&env, "sam", &["main"]);
    let r = env.elevated("sam").patch(&format!("{}/user1", USERS), &[], r#"{"role":"admin"}"#);
    assert_eq!((r.status, r.reason()), (403, "privilege".to_string()), "{}", r.text());
    assert_eq!(r.json().str("detail"), Some("This needs an admin privilege."), "{}", r.text());
}

/// C25: only a db_admin's audience edit is narrow-only; a holder of the system's grants_admin adds people as before.
#[test]
fn a_grants_admin_holder_widens_an_audience_and_a_db_admin_does_not() {
    fn esc(s: &str) -> String {
        let mut o = String::new();
        text::json::write_string(&mut o, s);
        o
    }
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let dev = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(dev.post("/api/v1/dbs/main/files", r#"{"name":"ORDERS"}"#).status, 201);
    let r = dev.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":1,"type":"text"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let form = r#"{"webmv":1,"file":"ORDERS","allow":["read"],"sections":[{"fields":["status"]}]}"#;
    let app = r#"{"webmv":1,"title":"Shop","menu":[{"label":"Orders","form":"orders"}]}"#;
    let files = [("forms/orders.form.json", form), ("apps/shop.app.json", app)];
    let f: Vec<String> = files.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = dev.post("/api/v1/dbs/main/deployments", &format!("{{\"programs\":{{}},\"files\":{{{}}}}}", f.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", Get::num(&r.json(), "version").unwrap()).status, 200);
    let a = env.elevated("admin1");
    assert_eq!(a.patch("/api/v1/dbs/main/settings", &[], r#"{"apps_enabled":true}"#).status, 200);
    let aud = "/api/v1/dbs/main/apps/shop/audience";
    assert_eq!(a.put(aud, &[], r#"{"roles":["user"]}"#).status, 200);
    // grants_admin alone (no admin_grants_admin, no db_admin) adds people and roles
    partial(&env, "ga", &[auth::AdminPrivilege::GrantsAdmin]);
    let g = env.elevated("ga");
    let r = g.put(aud, &[], r#"{"roles":["user","developer"],"people":["dev1"]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // a db_admin who also holds grants_admin is judged as that holder
    env.sys().set_db_admin("ga", "main", true, "test", "local").unwrap();
    let r = g.put(aud, &[], r#"{"roles":["user","developer"],"people":["dev1","dev2"]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
}

fn settings_cmd(env: &Env, args: &[&str]) -> server::local::Answer {
    use std::sync::Once;
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| server::local::register_commands(&server::local::builtin_commands()));
    let mut all: Vec<Vec<u8>> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
    all.push(b"--data-dir".to_vec());
    all.push(env.dir.display().to_string().into_bytes());
    match server::local::send(&env.dir.join("admin.sock"), "settings", &all, b"") {
        Ok(x) => x,
        Err(server::local::SendError::NoServer(m)) | Err(server::local::SendError::Refused(m)) => panic!("{:?}: {}", args, m),
    }
}
