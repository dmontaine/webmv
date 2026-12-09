// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The permission matrix: every role, elevated and not, against every endpoint of the routing
//! table, allowed or refused; and the OpenAPI document against the routing table.

mod common;

use api::ROUTES;
use auth::jx::Get;
use auth::Level;
use common::*;
use std::collections::BTreeSet;
use text::json::Json;

/// What a route asks of the caller, written out by hand apart from the code under test.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Need {
    /// Nobody needs to sign in.
    Open,
    /// Any signed-in person or token.
    Signed,
    /// A person who holds the admin role (a token never does), in admin mode or not.
    AdminRole,
    /// A person who holds the admin role and is in admin mode.
    Admin,
    /// Any role in the database: the app routes (what they show is the app's business).
    User,
    /// The developer role in the database (a user reaches code and data through an app).
    Dev,
    /// The developer role, or a person who holds the admin role and is in admin mode.
    DevOrAdmin,
    /// The developer role, or a user while the database's users_read_raw is on.
    Raw,
    /// A signed-in person in a cookie session; never a token (an agent's approvals).
    Person,
}

use Need::*;

const NEEDS: &[(&str, Need)] = &[
    ("health", Open),
    ("ready", Open),
    ("apiRoot", Open),
    ("version", Open),
    ("whoami", Signed),
    ("problems", Open),
    ("openapi", Open),
    ("signIn", Open),
    ("signOut", Signed),
    ("secondFactor", Signed),
    ("changePassword", Signed),
    ("getSession", Signed),
    ("elevate", AdminRole),
    ("leaveElevation", Signed),
    ("setAdminPassword", Admin),
    ("listDatabases", Signed),
    ("listFiles", Dev),
    ("createFile", Dev),
    ("configureFile", Admin),
    ("listRecords", Raw),
    ("createRecord", Dev),
    ("getRecord", Raw),
    ("putRecord", Dev),
    ("patchRecord", Dev),
    ("deleteRecord", Dev),
    ("batch", Dev),
    ("changes", Raw),
    ("listOperations", DevOrAdmin),
    ("getOperation", DevOrAdmin),
    ("cancelOperation", DevOrAdmin),
    ("getFile", Raw),
    ("recordsGet", Raw),
    ("createLock", Dev),
    ("releaseLock", DevOrAdmin),
    ("events", Raw),
    ("audit", Admin),
    ("breakGlass", Admin),
    ("createToken", Person),
    ("listTokens", Signed),
    ("revokeToken", Signed),
    ("systemAudit", Admin),
    ("verifySystemAudit", Admin),
    ("createBackups", Admin),
    ("listBackups", Admin),
    ("backupStatus", Admin),
    ("createRestore", Admin),
    ("swapRestore", Admin),
    ("verifyAudit", Admin),
    ("systemCapacity", Admin),
    ("systemUsage", Admin),
    ("systemHealth", Admin),
    ("getSystemProfile", Admin),
    ("getSystemSettings", Admin),
    ("getSettingsRegistry", Admin),
    ("getSystemLimits", Signed),
    ("listLocales", Signed),
    ("patchSystemSettings", Admin),
    ("getDbSettings", Admin),
    ("patchDbSettings", Admin),
    ("listUsers", Admin),
    ("createOauthClient", Admin),
    ("listOauthClients", Admin),
    ("getOauthClient", Admin),
    ("updateOauthClient", Admin),
    ("deleteOauthClient", Admin),
    ("rotateOauthClientSecret", Admin),
    ("listOauthAuthorizations", Admin),
    ("revokeOauthAuthorizations", Admin),
    ("revokeOauthAuthorization", Admin),
    ("listMyAuthorizations", Person),
    ("revokeMyAuthorization", Person),
    ("createUser", Admin),
    ("updateUser", Admin),
    ("removeUser", Admin),
    ("getDbAdmin", Admin),
    ("putDbAdmin", Admin),
    ("deleteDbAdmin", Admin),
    ("putGrant", Admin),
    ("deleteGrant", Admin),
    ("getGrant", Admin),
    ("getUserRights", Admin),
    ("getAdminPrivileges", Admin),
    ("putAdminPrivileges", Admin),
    ("listRoles", Admin),
    ("createRole", Admin),
    ("updateRole", Admin),
    ("deleteRole", Admin),
    ("listDbRoles", Admin),
    ("createDbRole", Admin),
    ("updateDbRole", Admin),
    ("deleteDbRole", Admin),
    ("sayRights", Admin),
    ("runQuery", Raw),
    ("explainQuery", Raw),
    ("querySentence", Raw),
    ("listQueryResults", Raw),
    ("getQueryResult", Raw),
    ("dropQueryResult", Raw),
    ("saveQueryResult", Dev),
    ("getCatalog", Dev),
    ("getCatalogHealth", Dev),
    ("getProjectTree", Dev),
    ("getProjectUses", Dev),
    ("diffProject", Dev),
    ("changeCatalog", Dev),
    ("suggestRelationships", Dev),
    // the side doors (studio API section 0): developer role; a user reaches code and data only through an app
    ("listSavedLists", Dev),
    ("deleteSavedList", Dev),
    ("createDeployment", Dev),
    ("listDeployments", Dev),
    ("getDeployment", Dev),
    // an elevated admin; developers only when the database's developers_promote is on (it is off here), never a token
    ("promoteDeployment", Admin),
    ("check", Dev),
    ("getSchema", Open),
    ("basicReference", Open),
    ("listPrograms", Dev),
    ("getProgram", Dev),
    // trust: a program's definer rights and os access by digest (an admin in admin mode)
    ("listTrust", Admin),
    ("putTrust", Admin),
    ("deleteTrust", Admin),
    ("callProgram", Dev),
    ("dbOpenapi", Dev),
    ("createJob", Dev),
    ("listJobs", Dev),
    ("cancelJob", Dev),
    ("runJob", Dev),
    ("listJobRuns", Dev),
    ("getJob", Dev),
    ("updateJob", Dev),
    ("jobNext", Dev),
    // reports: the developer door; a user reaches one through an app's menu
    ("listReports", Dev),
    ("getReport", Dev),
    ("runReport", Dev),
    ("runSavedQuery", Dev),
    ("defaultReport", Dev),
    ("appGetReport", User),
    ("appRunReport", User),
    // printing a report on a server printer: the developer's, the person's through an app, the list and a job's state; the admin keeps the list
    ("printReport", Dev),
    ("appPrintReport", User),
    ("getPrinters", User),
    ("getPrintJob", User),
    ("getAdminPrinters", Admin),
    ("putAdminPrinters", Admin),
    ("listApps", User),
    ("getApp", User),
    ("getAudience", Admin),
    ("putAudience", Admin),
    ("appListRecords", User),
    ("appGetRecord", User),
    ("appPutRecord", User),
    ("appPatchRecord", User),
    ("appDeleteRecord", User),
    ("appBatch", User),
    ("appLookup", User),
    ("appRunQuery", User),
    ("appResults", User),
    ("appTableQuery", User),
    ("appTableDistinct", User),
    ("appTableHeld", User),
    ("appTableRelease", User),
    ("appTableLayoutGet", User),
    ("appTableLayoutPut", User),
    ("appTableLayoutDelete", User),
    ("appTableViews", User),
    ("appTableViewPut", User),
    ("appTableViewDelete", User),
    ("bulkPlan", DevOrAdmin),
    ("bulkRun", DevOrAdmin),
    ("bulkUndo", DevOrAdmin),
    ("listAgentApprovals", Person),
    ("batchAgentApprovals", Person),
    ("getAgentApproval", Person),
    ("approveAgentApproval", Person),
    ("rejectAgentApproval", Person),
    ("listSessions", Admin),
    ("endSession", Admin),
    ("listLocks", DevOrAdmin),
    // the person's own standing, read only; and the names an admin grants by (E7c-1)
    ("myAccess", Person),
    ("setPreferences", Person),
    ("grantTargets", Admin),
    // the built-in AI helper: an elevated admin configures it; a person uses it where their grants allow
    ("listAiProviders", Admin),
    ("putAiProvider", Admin),
    ("deleteAiProvider", Admin),
    ("getAiLimits", Admin),
    ("patchAiLimits", Admin),
    ("getAiStanding", Admin),
    ("putAiStanding", Admin),
    ("deleteAiStanding", Admin),
    ("getAiDbSettings", Admin),
    ("patchAiDbSettings", Admin),
    ("getAiDbStanding", Admin),
    ("putAiDbStanding", Admin),
    ("deleteAiDbStanding", Admin),
    ("aiStatus", User),
    ("aiAsk", Raw),
    ("aiExplain", Raw),
    ("aiBasic", Dev),
];

/// Who is calling, as far as the matrix cares.
#[derive(Clone, Copy)]
struct Who {
    signed: bool,
    admin_role: bool,
    elevated: bool,
    role: Option<Level>,
    raw_on: bool,
}

fn allowed(need: Need, w: Who) -> bool {
    match need {
        Open => true,
        Signed => w.signed,
        AdminRole => w.signed && w.admin_role,
        Admin => w.signed && w.admin_role && w.elevated,
        User => w.role.is_some(),
        Dev => w.role == Some(Level::Developer),
        DevOrAdmin => w.role == Some(Level::Developer) || (w.signed && w.admin_role && w.elevated),
        Raw => w.role == Some(Level::Developer) || (w.role == Some(Level::User) && w.raw_on),
        Person => w.signed,
    }
}

fn path_of(r: &api::Route) -> String {
    let p = r.path.replace("{db}", "main").replace("{file}", "f").replace("{id}", "r1").replace("{lock}", "1").replace("{token}", "deadbeef0000").replace("{name}", "ghost").replace("{version}", "1").replace("{schema}", "query-1.json").replace("{app}", "sales").replace("{form}", "orders").replace("{query}", "open").replace("{field}", "customer").replace("{plan}", "deadbeef").replace("{provider}", "ghost").replace("{printer}", "office").replace("{job}", "1");
    if r.root {
        p
    } else {
        format!("/api/v1{}", p)
    }
}

/// Refused means: not signed in, not allowed, or (to hide that it exists) no such database.
fn refused(r: &Resp) -> bool {
    r.status == 401 || r.status == 403 || r.code() == "db.not_found"
}

fn need(id: &str) -> Need {
    NEEDS.iter().find(|(i, _)| *i == id).unwrap_or_else(|| panic!("route {} is not in the matrix", id)).1
}

#[test]
fn the_matrix_covers_exactly_the_routes() {
    let routes: BTreeSet<&str> = ROUTES.iter().map(|r| r.id).collect();
    let table: BTreeSet<&str> = NEEDS.iter().map(|(i, _)| *i).collect();
    assert_eq!(routes, table);
}

fn call(c: &Client, r: &api::Route) -> Resp {
    let path = path_of(r);
    if r.id == "events" {
        // A stream: only the answer's head matters here.
        let s = Sse::open(c, &path, None);
        if s.status == 200 {
            return Resp { status: 200, headers: vec![], body: b"{}".to_vec() };
        }
        return c.get(&path);
    }
    let body = if matches!(r.method, "POST" | "PUT" | "PATCH") { Some("{}") } else { None };
    c.send(r.method, &path, &[("If-Match", "\"x\"")], body)
}

/// The routes in the order a session can take them: the ones that end the session or leave admin
/// mode come last.
fn ordered() -> Vec<&'static api::Route> {
    let last = ["leaveElevation", "signOut"];
    let mut order: Vec<&api::Route> = ROUTES.iter().filter(|r| !last.contains(&r.id)).collect();
    for id in last {
        order.extend(ROUTES.iter().filter(|r| r.id == id));
    }
    order
}

fn prepare(env: &Env) {
    // the apps switch is closed as delivered; the matrix asks every app route, so it is open here
    env.sys().set_apps_enabled("main", true, "test", "local").unwrap();
    let dev = env.token_client("dev1", Level::Developer);
    make_described(&dev, "f", &[("A", "text")]);
    dev.put(&format!("{}/f/records/r1", RECS), &[("If-None-Match", "*")], &recn(&[("A", "v")]));
}

#[test]
fn every_role_elevated_or_not_against_every_endpoint_with_a_console_session() {
    let env = Env::new();
    prepare(&env);
    // (label, person, sign-in code step, enter admin mode, raw reading on for users, who)
    let none = |signed, admin_role, elevated, role| Who { signed, admin_role, elevated, role, raw_on: false };
    let cases: Vec<(&str, Option<&str>, i64, bool, bool, Who)> = vec![
        ("anonymous", None, 0, false, false, none(false, false, false, None)),
        ("signed in, no grant", Some("nobody"), 0, false, false, none(true, false, false, None)),
        ("user", Some("user1"), 0, false, false, none(true, false, false, Some(Level::User))),
        ("user, raw reading on", Some("user1"), 0, false, true, Who { signed: true, admin_role: false, elevated: false, role: Some(Level::User), raw_on: true }),
        ("developer", Some("dev1"), 0, false, false, none(true, false, false, Some(Level::Developer))),
        ("admin with no grant, not in admin mode", Some("admin2"), 0, false, false, none(true, true, false, None)),
        ("admin with no grant, in admin mode", Some("admin2"), 1, true, false, none(true, true, true, None)),
        ("admin and developer, not in admin mode", Some("admin1"), 0, false, false, none(true, true, false, Some(Level::Developer))),
        ("admin and developer, in admin mode", Some("admin1"), 1, true, false, none(true, true, true, Some(Level::Developer))),
    ];
    let mut checked = 0;
    for (label, user, step, elevate, raw_on, who) in cases {
        env.sys().set_users_read_raw("main", raw_on, "test", "local").unwrap();
        let mut c = env.client();
        if let Some(u) = user {
            c.sign_in_fully_at(u, step);
            if elevate {
                assert_eq!(c.elevate(u).status, 200, "{}", label);
            }
        }
        for r in ordered() {
            let resp = call(&c, r);
            let want = allowed(need(r.id), who);
            assert_eq!(
                !refused(&resp),
                want,
                "{} on {} {}: expected {} but got {} {}",
                label,
                r.method,
                r.path,
                if want { "allowed" } else { "refused" },
                resp.status,
                resp.text()
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 9 * ROUTES.len());
}

#[test]
fn every_role_against_every_database_endpoint_with_a_token_which_is_never_admin() {
    let env = Env::new();
    prepare(&env);
    // Tokens: a role at most the person's own. The session-only routes, and token creation (a token
    // may not make tokens), have their own tests.
    let skip = ["signIn", "signOut", "secondFactor", "changePassword", "createToken", "elevate", "leaveElevation", "setAdminPassword"];
    for (label, user, level, who) in [
        ("user", "user1", Level::User, Who { signed: true, admin_role: false, elevated: false, role: Some(Level::User), raw_on: false }),
        ("developer", "dev1", Level::Developer, Who { signed: true, admin_role: false, elevated: false, role: Some(Level::Developer), raw_on: false }),
        // A person who holds the admin role carries at most their developer role in a token.
        ("developer who is also an admin", "admin1", Level::Developer, Who { signed: true, admin_role: false, elevated: false, role: Some(Level::Developer), raw_on: false }),
    ] {
        let c = env.token_client(user, level);
        for r in ROUTES.iter().filter(|r| !skip.contains(&r.id)) {
            let resp = call(&c, r);
            // An agent's approvals are a person's, in a cookie session: a token is refused whatever it holds.
            let want = need(r.id) != Person && allowed(need(r.id), who);
            assert_eq!(!refused(&resp), want, "token {} on {} {}: got {} {}", label, r.method, r.path, resp.status, resp.text());
        }
    }
    // A token's role may be lower than its person's: a developer's user token cannot create files.
    let low = env.token_client("dev1", Level::User);
    assert_eq!(low.post("/api/v1/dbs/main/files", "{\"name\":\"zzz\"}").status, 403);
    // An admin's token is a developer's at most, and no admin route opens to it, whatever the person holds.
    let ot = env.token_client("admin1", Level::Developer);
    for p in ["/api/v1/system/audit", "/api/v1/dbs/main/audit", "/api/v1/system/users", "/api/v1/system/settings", "/api/v1/dbs/main/settings"] {
        let r = ot.get(p);
        assert_denied(&r, "role", p);
    }
    // Nor can one be made: the admin role is not a token's role, whoever asks and however it is spelled.
    env.api_on("admin1", "main");
    assert!(env.sys().create_token("admin1", "main", Level::Developer, &all_scopes(), "x", auth_now() + 60_000, "t", "local").is_ok());
    assert!(auth::Level::parse_role("admin").is_none());
    let c = env.elevated("admin2");
    let r = c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"admin\",\"user\":\"admin1\"}");
    assert_eq!((r.status, r.code()), (422, "role.retired".to_string()), "{}", r.text());
}

#[test]
fn the_two_refusals_of_an_admin_route_say_which_it_is() {
    let env = Env::new();
    prepare(&env);
    let mut person = env.client();
    person.sign_in_fully("dev1");
    let mut admin = env.client();
    admin.sign_in_fully("admin1");
    for r in ROUTES.iter().filter(|r| need(r.id) == Admin && !matches!(r.id, "setAdminPassword")) {
        let by_person = call(&person, r);
        assert_denied(&by_person, "role", &format!("a person without the role on {}", r.id));
        let by_admin = call(&admin, r);
        assert_denied(&by_admin, "admin_mode", &format!("an admin out of admin mode on {}", r.id));
    }
}

#[test]
fn anything_not_in_the_table_is_not_found_or_not_allowed() {
    let env = Env::new();
    let c = env.token_client("dev1", Level::Developer);
    assert_eq!(c.get("/api/v1/nothing").status, 404);
    let anon = env.client();
    let r = anon.get("/api/v1/nothing");
    assert_eq!((r.status, r.code()), (404, "route.not_found".to_string()));
    let r = anon.send("PATCH", "/health", &[], None);
    assert_eq!((r.status, r.code()), (405, "route.method_not_allowed".to_string()));
    assert!(r.header("allow").unwrap().contains("GET"));
    assert_eq!(anon.get("/elsewhere").status, 404);
}

#[test]
fn the_old_api_and_the_retired_routes_are_refused_naming_the_new_form_and_carrying_no_data() {
    let env = Env::new();
    prepare(&env);
    let dev = env.token_client("dev1", Level::Developer);
    let anon = env.client();
    let old: &[(&str, &str)] = &[
        ("GET", "/api/v0/databases"),
        ("GET", "/api/v0/db/main/files"),
        ("GET", "/api/v0/db/main/files/f/records/r1"),
        ("POST", "/api/v0/session"),
        ("GET", "/api/v0/tokens"),
        ("GET", "/api/v0/users"),
        ("GET", "/api/v0/system/settings"),
        ("GET", "/api/v0/openapi.json"),
        ("GET", "/api/v0/approvals"),
        ("GET", "/api/v0/nothing"),
        // retired inside v1
        ("POST", "/api/v1/dbs/main/deploy"),
        ("POST", "/api/v1/dbs/main/basic/check"),
        ("POST", "/api/v1/dbs/main/reports/check"),
        ("POST", "/api/v1/dbs/main/catalog/check"),
        ("POST", "/api/v1/dbs/main/locks/release"),
        ("GET", "/api/v1/dbs/main/query/results/1"),
        ("GET", "/api/v1/databases"),
        ("GET", "/api/v1/db/main/files"),
        ("GET", "/api/v1/session"),
        ("GET", "/api/v1/users"),
    ];
    for (who, c) in [("nobody", &anon), ("developer token", &dev)] {
        for (m, p) in old {
            let r = c.send(m, p, &[], if *m == "GET" { None } else { Some("{}") });
            assert_eq!((r.status, r.code()), (404, "route.retired".to_string()), "{} {} {}: {}", who, m, p, r.text());
            assert!(r.text().contains("/api/v1"), "{} {}: the refusal must name /api/v1: {}", m, p, r.text());
            let j = r.json();
            assert!(j.get("items").is_none() && j.get("fields").is_none() && j.get("id").is_none(), "{} {}: no data in a refusal: {}", m, p, r.text());
            assert!(j.str("route").is_some(), "{} {}: {}", m, p, r.text());
        }
    }
    // The new names are named for the ones that have one.
    let r = anon.get("/api/v0/databases");
    assert!(r.json().str("route").unwrap().contains("/api/v1/dbs"), "{}", r.text());
    let r = anon.get("/api/v0/db/main/files");
    assert!(r.json().str("route").unwrap().contains("/api/v1/dbs/main/files"), "{}", r.text());
    let r = anon.get("/api/v0/users");
    assert!(r.json().str("route").unwrap().contains("/api/v1/system/users"), "{}", r.text());
    let r = anon.send("POST", "/api/v1/dbs/main/deploy", &[], Some("{}"));
    assert!(r.json().str("route").unwrap().contains("deployments"), "{}", r.text());
    let r = anon.send("POST", "/api/v1/dbs/main/reports/check", &[], Some("{}"));
    assert!(r.json().str("route").unwrap().contains("check"), "{}", r.text());
    // The registry knows the code, and the status is the one the answers carry.
    let list = anon.get("/api/v1/problems").json();
    let item = list.arr("items").unwrap().iter().find(|p| p.str("code") == Some("route.retired")).expect("route.retired is listed");
    assert_eq!(item.num("status"), Some(404));
}

#[test]
fn every_answer_carries_x_request_id_and_a_problem_names_it_as_its_instance() {
    let env = Env::new();
    prepare(&env);
    let dev = env.token_client("dev1", Level::Developer);
    let user = env.token_client("user1", Level::User);
    let anon = env.client();
    let mut seen = BTreeSet::new();
    let mut check = |label: &str, r: Resp| {
        let id = r.header("x-request-id").unwrap_or_else(|| panic!("{} has no X-Request-Id: {} {}", label, r.status, r.text())).to_string();
        assert!(id.len() == 20 && id.starts_with("req_") && id[4..].chars().all(|c| c.is_ascii_hexdigit()), "{}: odd id {}", label, id);
        assert!(seen.insert(id.clone()), "{}: the id {} was used before", label, id);
        if r.status >= 400 {
            let j = r.json();
            assert_eq!(j.str("instance"), Some(id.as_str()), "{}: the problem's instance is the request id: {}", label, r.text());
            assert_eq!(j.num("status"), Some(r.status as u64), "{}", r.text());
            assert!(j.str("type").unwrap().starts_with("urn:webmv:problem:"), "{}", r.text());
        }
    };
    check("health", anon.get("/health"));
    check("problems", anon.get("/api/v1/problems"));
    check("openapi", anon.get("/api/v1/openapi.json"));
    check("200 list", dev.get("/api/v1/dbs"));
    check("200 record", dev.get(&format!("{}/f/records/r1", RECS)));
    check("201 create", dev.post("/api/v1/dbs/main/files", "{\"name\":\"g\"}"));
    check("204 delete", dev.delete(&format!("{}/f/records/r1", RECS), &[("If-Match", dev.get(&format!("{}/f/records/r1", RECS)).header("etag").unwrap())]));
    check("401", anon.get("/api/v1/dbs"));
    check("401 bad token", Client { bearer: Some("nonsense-token".into()), ..env.client() }.get("/api/v1/dbs"));
    check("403", user.get("/api/v1/dbs/main/files"));
    check("404 route", anon.get("/api/v1/nothing"));
    check("404 retired", anon.get("/api/v0/databases"));
    check("404 record", dev.get(&format!("{}/f/records/nothere", RECS)));
    check("405", anon.send("PATCH", "/health", &[], None));
    check("422", dev.post("/api/v1/dbs/main/files", "{\"name\":\"\"}"));
    check("400 body", dev.post("/api/v1/dbs/main/files", "not json"));
    // A client's own X-Request-Id is ignored: the server makes the id.
    let r = anon.send("GET", "/api/v1/nothing", &[("X-Request-Id", "mine-123")], None);
    assert_ne!(r.header("x-request-id"), Some("mine-123"));
    assert_eq!(r.json().str("instance"), r.header("x-request-id"));
    // A request in a cookie session carries one too, and so does a refused sign-in.
    let mut c = env.client();
    check("refused sign-in", c.sign_in("dev1", "wrong-wrong-wrong"));
    check("sign-in", c.sign_in_fully("dev1"));
}

#[test]
fn the_problems_list_is_public_and_holds_only_codes_statuses_and_texts() {
    let env = Env::new();
    let r = env.client().get("/api/v1/problems");
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    let items = j.arr("items").unwrap();
    assert!(items.len() > 50, "the registry's codes: {}", items.len());
    assert_eq!(j.get("next"), Some(&Json::Null));
    for p in items {
        assert!(p.str("code").is_some() && p.num("status").is_some() && p.str("message").is_some(), "{}", p.to_text());
        let msg = p.str("message").unwrap();
        assert!(msg.ends_with('.') && msg.chars().next().map_or(false, |c| c.is_uppercase() || c == '{'), "a message is a sentence: {}", msg);
    }
    let denied = items.iter().find(|p| p.str("code") == Some("permission.denied")).unwrap();
    assert_eq!(denied.num("status"), Some(403));
    let reasons: Vec<&str> = denied.arr("reasons").unwrap().iter().filter_map(|r| if let Json::Str(s) = r { Some(s.as_str()) } else { None }).collect();
    assert_eq!(reasons, ["role", "grant", "scope", "admin_mode", "row_scope", "field", "gate", "sensitive", "machine", "privilege", "step_up", "second_person", "ref"]);
    // a code sent with more than one status lists them all: `status` the usual one, `statuses` every one
    let dup = items.iter().find(|p| p.str("code") == Some("record.duplicate")).unwrap();
    assert_eq!(dup.num("status"), Some(409));
    let sts: Vec<u64> = dup.arr("statuses").unwrap().iter().filter_map(|s| if let Json::Num(n) = s { n.parse().ok() } else { None }).collect();
    assert_eq!(sts, [409, 412]);
    for p in items {
        assert!(p.arr("statuses").is_some_and(|s| s.iter().any(|x| matches!(x, Json::Num(n) if Some(n.parse::<u64>().unwrap()) == p.num("status")))), "statuses holds status: {}", p.to_text());
    }
    // The old split codes are gone from it.
    for gone in ["auth.forbidden", "auth.elevation_required", "auth.scope_missing", "token.invalid", "record.exists", "auth.raw_access_off"] {
        assert!(items.iter().all(|p| p.str("code") != Some(gone)), "{} is still a code", gone);
    }
    // Public means public: the same with a token, and no secrets in it (a registry has none to give).
    let dev = env.token_client("dev1", Level::Developer);
    assert_eq!(dev.get("/api/v1/problems").text(), r.text());
}

#[test]
fn the_one_403_names_its_reason_role_grant_scope_admin_mode_and_gate() {
    let env = Env::new();
    prepare(&env);
    // role: a user may not create files.
    let user = env.token_client("user1", Level::User);
    assert_denied(&user.post("/api/v1/dbs/main/files", "{\"name\":\"zz\"}"), "role", "a user creates a file");
    // admin_mode: an admin outside admin mode, and (role) a person who is no admin.
    let mut admin = env.client();
    admin.sign_in_fully("admin1");
    assert_denied(&admin.get("/api/v1/system/users"), "admin_mode", "an admin outside admin mode");
    let mut person = env.client();
    person.sign_in_fully("dev1");
    assert_denied(&person.get("/api/v1/system/users"), "role", "a developer on an admin route");
    // scope: a token that holds only read.
    let reader = env.token_client_scoped("dev1", "main", Level::Developer, &[]);
    assert_eq!(reader.get(&format!("{}/f/records/r1", RECS)).status, 200);
    let r = reader.post("/api/v1/dbs/main/files", "{\"name\":\"zz\"}");
    assert_denied(&r, "scope", "a read-only token creates a file");
    let tag = reader.get(&format!("{}/f/records/r1", RECS)).header("etag").unwrap().to_string();
    assert_denied(&reader.patch(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)], &recn(&[("A", "x")])), "scope", "a read-only token updates");
    assert_denied(&reader.delete(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)]), "scope", "a read-only token deletes");
    // grant: a developer whose grant gives the file read and nothing else.
    let mut g = auth::Grant::new(Level::Developer);
    g.files.insert("f".into(), auth::Rights::of(&[auth::Right::Read]));
    env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
    let narrow = env.token_client("dev2", Level::Developer);
    assert_eq!(narrow.get(&format!("{}/f/records/r1", RECS)).status, 200);
    assert_denied(&narrow.patch(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)], &recn(&[("A", "x")])), "grant", "no update right");
    assert_denied(&narrow.put(&format!("{}/f/records/r9", RECS), &[("If-None-Match", "*")], &recn(&[("A", "x")])), "grant", "no create right");
    assert_denied(&narrow.delete(&format!("{}/f/records/r1", RECS), &[("If-Match", &tag)]), "grant", "no delete right");
    // gate: apps switched off; the database's API switch off, then the person's.
    env.sys().set_apps_enabled("main", false, "test", "local").unwrap();
    assert_gate(&user.get("/api/v1/dbs/main/apps/sales"), "apps_enabled", "apps are off");
    env.sys().set_apps_enabled("main", true, "test", "local").unwrap();
    let mut c = env.client();
    c.sign_in_fully("dev1");
    env.sys().set_api_enabled("main", false, "test", "local").unwrap();
    assert_gate(&c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\"}"), "api_enabled", "the database's API switch is off");
    env.sys().set_api_enabled("main", true, "test", "local").unwrap();
    env.sys().set_api("dev1", false, "test").unwrap();
    assert_gate(&c.post("/api/v1/system/tokens", "{\"db\":\"main\",\"role\":\"developer\"}"), "api", "the person's API flag is off");
}

#[test]
fn a_list_pages_with_next_and_a_link_and_page_size_is_bounded_not_clamped() {
    let env = Env::new();
    prepare(&env);
    let dev = env.token_client("dev1", Level::Developer);
    for i in 2..=7 {
        let r = dev.put(&format!("{}/f/records/r{}", RECS, i), &[("If-None-Match", "*")], &recn(&[("A", "v")]));
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let base = format!("{}/f/records", RECS);
    // The first page: two items, a `next`, and a Link header naming the same path with the cursor.
    let r = dev.get(&format!("{}?page_size=2", base));
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.arr("items").unwrap().len(), 2);
    let next = j.str("next").expect("a next page").to_string();
    let link = r.header("link").expect("a Link header with a next page").to_string();
    assert!(link.starts_with('<') && link.ends_with("; rel=\"next\""), "{}", link);
    assert!(link.contains(&base) && link.contains("cursor=") && link.contains("page_size=2"), "{}", link);
    // Follow the Links to the end: every record once, in order; the last page has `next` null and no Link.
    let mut ids: Vec<String> = j.arr("items").unwrap().iter().map(|x| x.str("id").unwrap().to_string()).collect();
    let mut link = Some(link);
    let mut pages = 1;
    while let Some(l) = link {
        let url = l.trim_start_matches('<').split('>').next().unwrap().to_string();
        let r = dev.get(&url);
        assert_eq!(r.status, 200, "{}: {}", url, r.text());
        let j = r.json();
        ids.extend(j.arr("items").unwrap().iter().map(|x| x.str("id").unwrap().to_string()));
        link = r.header("link").map(str::to_string);
        assert_eq!(link.is_some(), j.str("next").is_some(), "Link and next go together: {}", r.text());
        pages += 1;
        assert!(pages < 20);
    }
    assert_eq!(ids, ["r1", "r2", "r3", "r4", "r5", "r6", "r7"]);
    assert_eq!(pages, 4);
    // The cursor by hand: `?cursor=<next>&page_size=N`.
    let r = dev.get(&format!("{}?cursor={}&page_size=3", base, next));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().arr("items").unwrap()[0].str("id"), Some("r3"));
    // page_size 1000 is the most; more is a 400, not a clamp; 0 and text are 400 too; a bad cursor is a 400.
    assert_eq!(dev.get(&format!("{}?page_size=1000", base)).status, 200);
    for bad in ["page_size=1001", "page_size=0", "page_size=-1", "page_size=many", "cursor=!!!!", "cursor=bm90YWN1cnNvcg"] {
        let r = dev.get(&format!("{}?{}", base, bad));
        assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}: {}", bad, r.text());
    }
    // The same rule on the other lists.
    for p in ["/api/v1/dbs", "/api/v1/dbs/main/files", "/api/v1/system/tokens"] {
        let r = dev.get(&format!("{}?page_size=1001", p));
        assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}: {}", p, r.text());
        let r = dev.get(&format!("{}?page_size=1", p));
        assert_eq!(r.status, 200, "{}: {}", p, r.text());
        assert!(r.json().arr("items").is_some(), "{}: lists are {{items, next}}: {}", p, r.text());
    }
}

#[test]
fn the_openapi_document_is_generated_from_the_routes_and_is_valid() {
    let env = Env::new();
    let r = env.client().get("/api/v1/openapi.json");
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").unwrap().starts_with("application/json"));
    let doc = r.json(); // valid JSON, or the test fails here
    assert_eq!(doc.str("openapi"), Some("3.1.0"));
    assert!(doc.get("info").unwrap().str("title").is_some() && doc.get("info").unwrap().str("version").is_some());
    let paths = doc.object("paths").expect("paths");
    // Every route is in the document, with its method, its operation id and every path parameter.
    let mut ops = BTreeSet::new();
    for route in ROUTES.iter().chain(api::AGENT_ROUTES.iter()) {
        let item = paths.iter().find(|(p, _)| p == route.path).unwrap_or_else(|| panic!("path {} missing", route.path)).1.clone();
        let op = item.get(&route.method.to_ascii_lowercase()).unwrap_or_else(|| panic!("{} {} missing", route.method, route.path));
        assert_eq!(op.str("operationId"), Some(route.id));
        assert!(ops.insert(route.id), "operationId {} is used twice", route.id);
        let declared: Vec<&str> = op.arr("parameters").unwrap().iter().filter(|p| p.str("in") == Some("path")).map(|p| p.str("name").unwrap()).collect();
        let in_path: Vec<&str> = route.path.split('/').filter_map(|s| s.strip_prefix('{').and_then(|x| x.strip_suffix('}'))).collect();
        assert_eq!(declared, in_path, "{}", route.path);
        assert!(op.get("responses").is_some() && op.str("summary").is_some());
    }
    // And nothing else: every operation in the document is a route.
    let mut in_doc = 0;
    for (p, item) in paths {
        let Json::Obj(members) = item else { panic!("a path item is not an object") };
        for (m, op) in members {
            if m == "servers" {
                continue;
            }
            in_doc += 1;
            let id = op.str("operationId").unwrap();
            let route = ROUTES.iter().chain(api::AGENT_ROUTES.iter()).find(|r| r.id == id).unwrap_or_else(|| panic!("{} {} is not a route", m, p));
            assert_eq!((route.path, route.method.to_ascii_lowercase()), (p.as_str(), m.clone()));
            // The agent door is marked as not part of the JSON API; the JSON routes are not.
            assert_eq!(op.get("x-webmv-json-api").is_some(), api::AGENT_ROUTES.iter().any(|r| r.id == id), "{}", id);
        }
    }
    assert_eq!(in_doc, ROUTES.len() + api::AGENT_ROUTES.len());
    // Every $ref resolves, and the security schemes the operations name exist.
    let schemas = doc.get("components").unwrap().object("schemas").unwrap();
    let mut refs = Vec::new();
    collect_refs(&doc, &mut refs);
    assert!(!refs.is_empty());
    let shared = doc.get("components").unwrap().object("parameters").unwrap();
    for r in refs {
        // V3: the paging parameters are shared (`components.parameters`)
        if let Some(p) = r.strip_prefix("#/components/parameters/") {
            assert!(shared.iter().any(|(n, _)| n == p), "dangling parameter ref {}", r);
            continue;
        }
        let name = r.strip_prefix("#/components/schemas/").unwrap_or_else(|| panic!("odd ref {}", r));
        assert!(schemas.iter().any(|(n, _)| n == name), "dangling ref {}", r);
    }
    let sec = doc.get("components").unwrap().object("securitySchemes").unwrap();
    assert!(sec.iter().any(|(n, _)| n == "bearerAuth") && sec.iter().any(|(n, _)| n == "cookieAuth"));
    // The text is canonical JSON: parsing and writing it again changes nothing.
    assert_eq!(text::json::parse(&r.text()).unwrap().to_text(), r.text());
    // Public routes declare no security; the others name both schemes.
    let health = paths.iter().find(|(p, _)| p == "/health").unwrap().1.get("get").unwrap().clone();
    assert_eq!(health.arr("security").map(|s| s.len()), Some(0));
    let files = paths.iter().find(|(p, _)| p == "/dbs/{db}/files").unwrap().1.get("get").unwrap().clone();
    assert_eq!(files.arr("security").map(|s| s.len()), Some(2));
    // The three roles and admin mode are in the document: the routes, the access words, the retired roles gone.
    let elevate = paths.iter().find(|(p, _)| p == "/system/session/elevate").expect("the elevation path").1.clone();
    assert!(elevate.get("post").is_some() && elevate.get("delete").is_some());
    let admin_op = paths.iter().find(|(p, _)| p == "/system/users").unwrap().1.get("get").unwrap().clone();
    assert!(admin_op.str("x-webmv-access").unwrap().contains("admin mode"), "{}", admin_op.to_text());
    let text = r.text();
    assert!(text.contains("admin_mode") || text.contains("admin mode"), "the document must speak of admin mode");
    assert!(!text.contains("/api/v0") && !text.contains("\"tier\"") && !text.contains("auth.elevation_required") && !text.contains("auth.forbidden"), "a retired word is still in the document");
    assert!(!text.contains("\"reader\"") && !text.contains("installation owner"), "a retired role is still in the document");
}

fn collect_refs(j: &Json, out: &mut Vec<String>) {
    match j {
        Json::Obj(m) => {
            for (k, v) in m {
                if k == "$ref" {
                    if let Json::Str(s) = v {
                        out.push(s.clone());
                    }
                } else {
                    collect_refs(v, out);
                }
            }
        }
        Json::Arr(a) => a.iter().for_each(|x| collect_refs(x, out)),
        _ => {}
    }
}

#[test]
fn every_documented_route_is_served() {
    // Each route of the table answers something other than "no such route" - the routing and
    // the document are one table, so a documented route is a served one.
    let env = Env::new();
    let c = env.client();
    for r in ROUTES {
        let resp = c.send(r.method, &path_of(r), &[], Some("{}"));
        assert!(resp.code() != "route.not_found" && resp.code() != "route.method_not_allowed", "{} {} is documented but not served", r.method, r.path);
    }
    // The agent door's routes are served too: not a 404 or a 405.
    for r in api::AGENT_ROUTES {
        let resp = c.send(r.method, r.path, &[], if r.method == "GET" { None } else { Some("{}") });
        assert!(resp.status != 404 && resp.status != 405, "{} {} is in the table but not served", r.method, r.path);
    }
}

#[test]
fn the_agent_routes_follow_the_matrix_for_every_identity() {
    use auth::Level;
    let env = Env::new();
    for u in ["dev1", "user1"] {
        env.sys().set_ai(u, true, "test").unwrap();
    }
    env.sys().set_ai_enabled("main", true, "test", "local").unwrap();
    let mut cookie = env.client();
    cookie.sign_in_fully("dev1");
    let user = env.token_client_scoped("user1", "main", Level::User, &[]);
    let ai_off = env.token_client_scoped("dev2", "main", Level::Developer, &[]);
    let ok = env.token_client_scoped("dev1", "main", Level::Developer, &[]);
    // (identity, what /mcp answers, what /llms.txt answers)
    let anon = env.client();
    let who: Vec<(&str, &Client, u16, u16)> = vec![("nobody", &anon, 401, 200), ("cookie session", &cookie, 401, 200), ("user token", &user, 403, 200), ("developer, ai off", &ai_off, 403, 200), ("developer, ai on", &ok, 200, 200)];
    let meta = r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{{\"_meta\":{}}}}}", meta);
    for r in api::AGENT_ROUTES {
        for (label, c, mcp, llms) in &who {
            let (resp, want) = match r.id {
                "mcp" => (c.send("POST", r.path, &[("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/list")], Some(&body)), *mcp),
                "llmsTxt" => (c.send("GET", r.path, &[], None), *llms),
                other => panic!("the agent route {} has no entry in this matrix", other),
            };
            assert_eq!(resp.status, want, "{} on {} {}: {}", label, r.method, r.path, resp.text());
        }
    }
    // Every agent route is documented and curated like the rest.
    let curation = api::curation_problems();
    assert!(curation.is_empty(), "{:?}", curation);
}
