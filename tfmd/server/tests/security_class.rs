// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The security class (3 Dec 2026): a member no route takes is refused on EVERY JSON-body route (a test that walks the routing table, so a
//! route added tomorrow is covered the day it is added), a POST with an id uses it, and a refused write leaves its entry in the audit trail.

mod common;

use api::{Access, ROUTES};
use auth::jx::Get;
use auth::Level;
use common::*;
use text::json::Json;

/// A path of the routing table with a value for each placeholder.
fn fill(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let j = rest[i..].find('}').unwrap() + i;
        let name = &rest[i + 1..j];
        out.push_str(match name {
            "db" => "main",
            "file" => "F",
            "id" => "1",
            "app" => "sales",
            "form" => "f",
            "version" => "1",
            "lock" => "1",
            "name" if path.starts_with("/system/users") => "dev2",
            _ => "x",
        });
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    out
}

/// The body that carries the one unknown member (the members the route needs to be told apart are sent too).
fn body_for(request: Option<&str>) -> &'static str {
    match request {
        Some("CatalogChange") => r#"{"op":"create_file","file":"Z","zzz_unknown":1}"#,
        Some("QuerySentenceRequest") => r#"{"tree":{"verb":"list","file":"F"},"zzz_unknown":1}"#,
        Some("Check") => r#"{"kind":"basic","source":"x","zzz_unknown":1}"#,
        _ => r#"{"zzz_unknown":1}"#,
    }
}

/// The walk: every route of the table that takes a JSON body (POST, PUT, PATCH), the route's own sender, one unknown member, and the
/// refusal that names it.  The routes it covers are listed in the failure message when one is missed.
#[test]
fn every_json_body_route_refuses_a_member_it_does_not_take() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    let admin = env.elevated("admin1");
    let mut session = env.client();
    session.sign_in_fully("dev1");
    assert_eq!(make_file(&dev, "F", "").status, 201);
    let anon = env.client();
    let mut missed: Vec<String> = Vec::new();
    let mut covered: Vec<&str> = Vec::new();
    for route in ROUTES.iter().filter(|r| matches!(r.method, "POST" | "PUT" | "PATCH")) {
        let client = match route.access {
            Access::Public | Access::Anonymous => &anon,
            Access::Pending | Access::Session | Access::Active => &session,
            Access::Admin | Access::AdminDb | Access::Promote => &admin,
            Access::Agent => continue,
            _ => &dev,
        };
        let path = format!("{}{}", if route.root { "" } else { "/api/v1" }, fill(route.path));
        let r = client.send(route.method, &path, &[], Some(body_for(route.request)));
        let text = r.text();
        // the routes whose own code names the member: the settings (`settings.invalid`) and the helper's limits (`ai.invalid`)
        let own = match route.request {
            Some("SystemSettings") | Some("DbSettings") => Some("settings.invalid"),
            Some("AiLimitsPatch") => Some("ai.invalid"),
            _ => None,
        };
        let named = text.to_ascii_lowercase().contains("zzz_unknown");
        let ok = if let Some(code) = own { r.status == 422 && r.code() == code && named } else { r.status == 400 && r.code() == "request.invalid" && r.json().str("member") == Some("zzz_unknown") };
        if ok {
            covered.push(route.id);
        } else {
            missed.push(format!("{} {} ({}): {} {}", route.method, route.path, route.id, r.status, text));
        }
    }
    assert!(missed.is_empty(), "routes that did not refuse the unknown member:\n{}", missed.join("\n"));
    eprintln!("the walk covered {} routes: {}", covered.len(), covered.join(" "));
    assert!(covered.len() >= 60,"the walk covered only {} routes: {:?}", covered.len(), covered);
}

/// The members a route DOES take still work: the rule refuses what is unknown and nothing else.
#[test]
fn the_members_a_route_takes_are_accepted() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    assert_eq!(make_file(&dev, "F", "").status, 201);
    define_fields(&dev, "F", &[("A", "text")]);
    let r = dev.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"define_field","file":"F","name":"B","pos":2,"type":"text","description":"b"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // an unknown member of a catalog change changes nothing
    let r = dev.post("/api/v1/dbs/main/catalog/changes", r#"{"op":"define_field","file":"F","name":"C","pos":3,"type":"text","colour":"red"}"#);
    assert_eq!((r.status, r.code()), (400, "request.invalid".to_string()), "{}", r.text());
    assert_eq!(r.json().str("member"), Some("colour"));
    let cat = dev.get("/api/v1/dbs/main/catalog");
    assert!(!cat.text().contains("\"C\""), "{}", cat.text());
}

/// `POST /files/{file}/records` with an `id` uses it (as PUT does), and refuses one that exists or breaks the id rule.
#[test]
fn a_post_with_an_id_makes_that_record() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "F", &[("A", "text")]);
    let r = dev.post("/api/v1/dbs/main/files/F/records", r#"{"id":"abc","fields":{"A":"one"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json().str("id"), Some("abc"));
    assert!(r.header("Location").unwrap_or("").ends_with("/records/abc"), "{:?}", r.header("Location"));
    assert_eq!(dev.get("/api/v1/dbs/main/files/F/records/abc").status, 200);
    // the same id again is refused and the record is not replaced
    let again = dev.post("/api/v1/dbs/main/files/F/records", r#"{"id":"abc","fields":{"A":"two"}}"#);
    assert_eq!((again.status, again.code()), (409, "record.duplicate".to_string()), "{}", again.text());
    assert!(dev.get("/api/v1/dbs/main/files/F/records/abc").text().contains("one"));
    // an id that breaks the rule
    let bad = dev.post("/api/v1/dbs/main/files/F/records", "{\"id\":\"a\\u0001b\",\"fields\":{\"A\":\"x\"}}");
    assert_eq!((bad.status, bad.code()), (422, "record.bad_id".to_string()), "{}", bad.text());
    // no id: the next sequential one, as before
    let seq = dev.post("/api/v1/dbs/main/files/F/records", r#"{"fields":{"A":"x"}}"#);
    assert_eq!(seq.status, 201, "{}", seq.text());
}

/// The audit trail of `main`: its entries as the API shows them.
fn audit_items(admin: &Client) -> Vec<Json> {
    let r = admin.get("/api/v1/dbs/main/audit?page_size=500");
    assert_eq!(r.status, 200, "{}", r.text());
    match r.json().get("items") {
        Some(Json::Arr(a)) => a.clone(),
        _ => Vec::new(),
    }
}

/// Entries of a refused write of `file`: (the refusal's code, the door), oldest first.
fn refusals(admin: &Client, file: &str) -> Vec<(String, String)> {
    audit_items(admin)
        .iter()
        .filter(|e| e.str("file") == Some(file) && e.str("code") == Some("write.refused"))
        .map(|e| (e.get("params").and_then(|p| p.str("refusal")).unwrap_or("").to_string(), e.get("params").and_then(|p| p.str("door")).unwrap_or("").to_string()))
        .collect()
}

#[test]
fn a_refused_write_leaves_one_entry_and_never_its_values() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    let admin = env.elevated("admin1");
    make_described(&dev, "F", &[("A", "text")]);
    // an unknown member of the body
    let r = dev.put("/api/v1/dbs/main/files/F/records/1", &[("If-None-Match", "*")], r#"{"fields":{"A":"secret-value"},"zzz":1}"#);
    assert_eq!(r.status, 400, "{}", r.text());
    // a field the file does not have
    let r = dev.put("/api/v1/dbs/main/files/F/records/2", &[("If-None-Match", "*")], r#"{"fields":{"NOPE":"secret-value"}}"#);
    assert_eq!(r.status, 422, "{}", r.text());
    // a write the person's rights do not allow (a user of main may not write a file of a developer)
    let user = env.token_client("user1", auth::Level::User);
    let r = user.put("/api/v1/dbs/main/files/F/records/3", &[("If-None-Match", "*")], r#"{"fields":{"A":"secret-value"}}"#);
    assert_eq!(r.status, 403, "{}", r.text());
    // an atomic batch refused whole
    let r = dev.post("/api/v1/dbs/main/batch", r#"{"items":[{"op":"put","file":"F","id":"4","fields":{"A":"secret-value"}},{"op":"put","file":"F","id":"5","fields":{"NOPE":"x"}}]}"#);
    assert!(r.status >= 400 && r.status < 500, "{}", r.text());
    let got = refusals(&admin, "F");
    assert_eq!(got.len(), 4, "{:?}", got);
    assert_eq!(got[0], ("request.invalid".to_string(), "api".to_string()));
    assert_eq!(got[1].0, "field.unknown");
    assert_eq!(got[2].0, "permission.denied");
    assert!(got.iter().all(|(_, door)| door == "api"));
    // never the refused values
    let all = dev.get("/api/v1/dbs/main/audit?page_size=500");
    assert!(!admin.get("/api/v1/dbs/main/audit?page_size=500").text().contains("secret-value"), "{}", all.text());
    // an accepted write still leaves exactly its one entry
    let before = audit_items(&admin).len();
    let r = dev.put("/api/v1/dbs/main/files/F/records/9", &[("If-None-Match", "*")], r#"{"fields":{"A":"fine"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let after = audit_items(&admin).iter().filter(|e| e.str("file") == Some("F") && e.str("id") == Some("9")).count();
    assert_eq!(after, 1);
    assert!(audit_items(&admin).len() > before);
    assert_eq!(refusals(&admin, "F").len(), 4);
}

#[test]
fn a_non_atomic_batch_notes_each_refused_item() {
    let env = Env::new();
    let dev = env.token_client("dev1", auth::Level::Developer);
    let admin = env.elevated("admin1");
    make_described(&dev, "F", &[("A", "text")]);
    let r = dev.post("/api/v1/dbs/main/batch", r#"{"atomic":false,"items":[{"op":"put","file":"F","id":"1","fields":{"A":"x"}},{"op":"put","file":"F","id":"2","fields":{"NOPE":"x"}},{"op":"put","file":"F","id":"3","fields":{"ALSO":"x"}}]}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let got = refusals(&admin, "F");
    assert_eq!(got.len(), 2, "{:?}", got);
}

// ---- the agent door -----------------------------------------------------------------------------------------------------------

const META: &str = r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"tester","version":"1.2"},"io.modelcontextprotocol/clientCapabilities":{}}"#;

fn rpc(c: &Client, method: &str, top: &str, params: &str) -> Resp {
    let b = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{}\"{},\"params\":{{{}\"_meta\":{}}}}}", method, top, params, META);
    c.send("POST", "/mcp", &[("Accept", "application/json, text/event-stream"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", method)], Some(&b))
}

fn agent_env() -> (Env, Client) {
    let env = Env::new();
    env.sys().set_ai("dev2", true, "test").unwrap();
    env.sys().set_ai_enabled("main", true, "test", "local").unwrap();
    let c = env.token_client_in("dev2", "main", Level::Developer);
    (env, c)
}

#[test]
fn an_mcp_message_or_its_params_with_an_unknown_member_is_refused() {
    let (_env, agent) = agent_env();
    let ok = rpc(&agent, "tools/list", "", "");
    assert_eq!(ok.status, 200, "{}", ok.text());
    let top = rpc(&agent, "tools/list", ",\"zzz\":1", "");
    assert_eq!(top.status, 400, "{}", top.text());
    assert!(top.text().contains("zzz"), "{}", top.text());
    let params = rpc(&agent, "tools/list", "", "\"zzz\":1,");
    assert_eq!(params.status, 400, "{}", params.text());
    assert!(params.text().contains("zzz"), "{}", params.text());
}

#[test]
fn a_refused_put_record_of_an_agent_leaves_one_entry_in_the_database() {
    let (env, agent) = agent_env();
    let dev = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    make_described(&dev, "F", &[("A", "text")]);
    assert_eq!(dev.put("/api/v1/dbs/main/files/F/records/1", &[("If-None-Match", "*")], &recn(&[("A", "x")])).status, 201);
    let name = "put_record";
    let b = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"{}\",\"arguments\":{{\"db\":\"main\",\"file\":\"F\",\"id\":\"1\",\"fields\":{{\"NOPE\":\"secret-value\"}}}},\"_meta\":{}}}}}",
        name, META
    );
    let r = agent.send("POST", "/mcp", &[("Accept", "application/json, text/event-stream"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", name)], Some(&b));
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("field.unknown"), "{}", r.text());
    let got = refusals(&admin, "F");
    assert_eq!(got, vec![("field.unknown".to_string(), "mcp".to_string())]);
    assert!(!admin.get("/api/v1/dbs/main/audit?page_size=500").text().contains("secret-value"));
}

// ---- BASIC: the formula rule, last door ---------------------------------------------------------------------------------------

fn change(c: &Client, body: &str) -> Resp {
    c.post("/api/v1/dbs/main/catalog/changes", body)
}

fn esc(s: &str) -> String {
    let mut o = String::new();
    text::json::write_string(&mut o, s);
    o
}

/// Deploys the programs and makes them live as dev1 (the environment has developers_promote on).
fn deploy_live(c: &Client, programs: &[(&str, &str)]) {
    let items: Vec<String> = programs.iter().map(|(n, s)| format!("{}:{}", esc(n), esc(s))).collect();
    let r = c.post("/api/v1/dbs/main/deployments", &format!("{{\"programs\":{{{}}}}}", items.join(",")));
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json().num("version").unwrap();
    let p = c.promote_as_dev1("main", v);
    assert_eq!(p.status, 200, "{}", p.text());
}

const PEEK_NAME: &str = "subroutine peek_name(id as text, v as text out) api\n   v = read(orders, id).custname\n   return\nend\n";
const PEEK_AMOUNT: &str = "subroutine peek_amount(id as text, v as text out) api\n   v = read(orders, id).amount\n   return\nend\n";
const POKE: &str = "subroutine poke(id as text) api\n   n = new(customers)\n   n.name = 'secret-value'\n   write n to id\n   return\nend\n";

fn shop(d: &Client) {
    make_described(d, "CUSTOMERS", &[("NAME", "text"), ("VAT", "text")]);
    make_described(d, "ORDERS", &[("AMOUNT", "text")]);
    assert_eq!(change(d, r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":2,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#).status, 200);
    let r = change(d, r#"{"op":"define_field","file":"ORDERS","name":"CUSTNAME","type":"text","computed":{"expr":"customer.name","mode":"virtual"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(d.put("/api/v1/dbs/main/files/CUSTOMERS/records/c1", &[("If-None-Match", "*")], &recn(&[("NAME", "Ann"), ("VAT", "19")])).status, 201);
    assert_eq!(d.put("/api/v1/dbs/main/files/ORDERS/records/o1", &[("If-None-Match", "*")], &recn(&[("AMOUNT", "5"), ("CUSTOMER", "c1")])).status, 201);
}

fn narrowed(env: &Env, customers: auth::Rights) {
    let mut g = auth::Grant::new(Level::Developer);
    g.files.insert("ORDERS".into(), auth::Rights::ALL);
    g.files.insert("CUSTOMERS".into(), customers);
    env.sys().set_grant("dev2", "main", Some(g), "test").unwrap();
}

#[test]
fn a_program_run_as_a_person_never_reads_a_formula_through_a_file_the_person_may_not_read() {
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let d = env.token_client("dev1", Level::Developer);
    shop(&d);
    deploy_live(&d, &[("peek_name", PEEK_NAME), ("peek_amount", PEEK_AMOUNT)]);
    let call = |c: &Client, name: &str| c.post(&format!("/api/v1/dbs/main/call/{}", name), r#"{"args":{"ID":"o1"}}"#);
    // the control: who may read CUSTOMERS gets the value
    let r = call(&d, "peek_name");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("out").and_then(|o| o.str("V")), Some("Ann"), "{}", r.text());
    // dev2 may read ORDERS and not CUSTOMERS: the formula's field is the named exception, never the value
    narrowed(&env, auth::Rights::NONE);
    let u = env.token_client_scoped("dev2", "main", Level::Developer, &all_scopes());
    let r = call(&u, "peek_name");
    assert_denied(&r, "grant", "the formula read in BASIC");
    assert_eq!(r.json().str("basic_code"), Some("sys.permission.denied"), "{}", r.text());
    assert!(!r.text().contains("Ann"), "nothing leaks: {}", r.text());
    // a field of the file itself is still theirs
    let r = call(&u, "peek_amount");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().get("out").and_then(|o| o.str("V")), Some("5"));
    // the right to read the target is all it takes
    narrowed(&env, auth::Rights::of(&[auth::Right::Read]));
    let r = call(&u, "peek_name");
    assert_eq!(r.json().get("out").and_then(|o| o.str("V")), Some("Ann"), "{}", r.text());
}

#[test]
fn a_call_that_writes_a_file_it_may_not_leaves_one_entry_of_its_own() {
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let d = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    shop(&d);
    deploy_live(&d, &[("poke", POKE)]);
    narrowed(&env, auth::Rights::of(&[auth::Right::Read]));
    let u = env.token_client_scoped("dev2", "main", Level::Developer, &all_scopes());
    let r = u.post("/api/v1/dbs/main/call/poke", r#"{"args":{"ID":"c9"}}"#);
    assert_denied(&r, "grant", "a call that writes a file the person may only read");
    let got = refusals(&admin, "CUSTOMERS");
    // (DF-8 / J2: the entry says the code the program was given - `sys.permission.denied` - not always `permission.denied`)
    assert_eq!(got, vec![("sys.permission.denied".to_string(), "call".to_string())], "{}", admin.get("/api/v1/dbs/main/audit?page_size=500").text());
    assert!(!admin.get("/api/v1/dbs/main/audit?page_size=500").text().contains("secret-value"));
    // read back by the file and the record the program tried to write: exactly one entry, door call, the program named
    let r = admin.get("/api/v1/dbs/main/audit?file=CUSTOMERS&id=c9");
    assert_eq!(r.status, 200, "{}", r.text());
    let items = r.json().arr("items").cloned().unwrap_or_default();
    assert_eq!(items.len(), 1, "{}", r.text());
    let p = items[0].get("params").unwrap();
    assert_eq!((items[0].str("code"), p.str("door"), p.str("program"), p.str("file")), (Some("write.refused"), Some("call"), Some("poke"), Some("CUSTOMERS")), "{}", r.text());
}

/// A live formula is retyped out of its family through the API's alter as through the command line: refused, `catalog.breaks_live`, naming the
/// live query; within the family, and with a new text, it goes.
#[test]
fn a_live_formula_is_not_retyped_out_of_its_family_through_the_api() {
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let d = env.token_client("dev1", Level::Developer);
    make_described(&d, "ORDERS", &[("AMOUNT", "text")]);
    let r = change(&d, r#"{"op":"define_field","file":"ORDERS","name":"NUM","type":"text","computed":{"expr":"1","mode":"virtual"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let q = esc(r#"{"webmv":1,"title":"Nums","sentence":"LIST ORDERS NUM"}"#);
    let r = d.post("/api/v1/dbs/main/deployments", &format!("{{\"programs\":{{}},\"files\":{{\"queries/nq.query.json\":{}}}}}", q));
    assert_eq!(r.status, 201, "{}", r.text());
    let p = d.promote_as_dev1("main", r.json().num("version").unwrap());
    assert_eq!(p.status, 200, "{}", p.text());
    let r = change(&d, r#"{"op":"alter_field","file":"ORDERS","name":"NUM","type":"integer"}"#);
    assert_eq!((r.status, r.code()), (409, "catalog.breaks_live".to_string()), "{}", r.text());
    assert!(r.text().contains("query nq"), "{}", r.text());
    // nothing changed; a new text of the same type goes
    let r = change(&d, r#"{"op":"alter_field","file":"ORDERS","name":"NUM","computed":{"expr":"2"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    // a formula nothing live uses may change type
    let r = change(&d, r#"{"op":"define_field","file":"ORDERS","name":"OTHER","type":"text","computed":{"expr":"1","mode":"virtual"}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let r = change(&d, r#"{"op":"alter_field","file":"ORDERS","name":"OTHER","type":"integer"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
}

const POKE_JOB: &str = "subroutine poke_job()\n   n = new(customers)\n   n.name = 'secret-value'\n   write n to 'j9'\n   return\nend\n";

#[test]
fn a_job_that_writes_a_file_it_may_not_leaves_one_entry_under_that_file_and_record() {
    basic_vm::computed::install_default();
    let env = Env::promoting();
    let d = env.token_client("dev1", Level::Developer);
    let admin = env.elevated("admin1");
    shop(&d);
    deploy_live(&d, &[("poke_job", POKE_JOB)]);
    narrowed(&env, auth::Rights::of(&[auth::Right::Read]));
    let u = env.token_client_scoped("dev2", "main", Level::Developer, &all_scopes());
    let r = u.post("/api/v1/dbs/main/jobs", r#"{"id":"jj","program":"poke_job","schedule":"manual"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let _ = u.post("/api/v1/dbs/main/jobs/jj/run", "{}");
    let mut items = Vec::new();
    for _ in 0..50 {
        let r = admin.get("/api/v1/dbs/main/audit?file=CUSTOMERS&id=j9");
        items = r.json().arr("items").cloned().unwrap_or_default();
        if !items.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(items.len(), 1, "{:?}", items.len());
    let p = items[0].get("params").unwrap();
    assert_eq!((p.str("door"), p.str("program")), (Some("job"), Some("poke_job")));
}
