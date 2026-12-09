// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The studio API, second round: bulk update (plan, run, undo; studio API section 6) and the
//! operations views (sessions, locks, the studio's events; section 8).

mod common;

use auth::jx::Get;
use auth::Level;
use common::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
const DB: &str = "/api/v1/dbs/main";

fn change(dev: &Client, body: &str) {
    let r = dev.post(&format!("{}/catalog/changes", DB), body);
    assert_eq!(r.status, 200, "{} -> {}", body, r.text());
}

fn items(dev: &Client) {
    assert_eq!(dev.post(&format!("{}/files", DB), r#"{"name":"ITEMS"}"#).status, 201);
    change(dev, r#"{"op":"define_field","file":"ITEMS","name":"STATUS","pos":1,"type":"text"}"#);
    change(dev, r#"{"op":"define_field","file":"ITEMS","name":"QTY","pos":2,"type":"integer"}"#);
    change(dev, r#"{"op":"define_field","file":"ITEMS","name":"TAGS","pos":3,"type":"text","shape":"multi"}"#);
    for (id, status, qty) in [("I1", "open", "1"), ("I2", "open", "2"), ("I3", "open", "3"), ("I4", "done", "4"), ("I5", "done", "5")] {
        put_item(dev, id, status, qty);
    }
}

fn put_item(dev: &Client, id: &str, status: &str, qty: &str) {
    let r = dev.put(&format!("{}/files/ITEMS/records/{}", DB, id), &[("If-None-Match", "*")], &item_body(status, qty, "t"));
    assert_eq!(r.status, 201, "{}", r.text());
}

/// An item as the one record shape takes it: fields by name, the list field a list.
fn item_body(status: &str, qty: &str, tag: &str) -> String {
    format!(r#"{{"fields":{{"STATUS":"{}","QTY":"{}","TAGS":["{}"]}}}}"#, status, qty, tag)
}

fn plan(c: &Client, where_: &str, set: &str) -> Resp {
    c.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ITEMS","where":"{}","set":{}}}"#, where_, set))
}

fn status_of(dev: &Client, id: &str) -> String {
    let r = dev.get(&format!("{}/files/ITEMS/records/{}", DB, id));
    r.json().get("fields").map(|f| f.to_text()).unwrap_or_default()
}

const CLOSE: &str = r#"[{"field":"STATUS","value":"closed"}]"#;

#[test]
fn a_bulk_update_is_planned_run_audited_and_undone_by_its_runner() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    let r = plan(&dev, "STATUS = 'open'", CLOSE);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!((j.num("selected"), j.str("file")), (Some(3), Some("ITEMS")));
    assert_eq!(j.arr("sample").unwrap().len(), 3);
    let s0 = &j.arr("sample").unwrap()[0];
    assert_eq!((s0.get("before").unwrap().str("STATUS"), s0.get("after").unwrap().str("STATUS")), (Some("open"), Some("closed")));
    assert!(j.str("expires_at").unwrap_or("").ends_with('Z'), "{}", r.text());
    // planning changed nothing
    assert!(status_of(&dev, "I1").contains("open"));
    let token = j.str("plan").unwrap().to_string();
    let run = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!(run.status, 200, "{}", run.text());
    let rj = run.json();
    assert_eq!((rj.num("selected"), rj.num("changed")), (Some(3), Some(3)), "{}", run.text());
    assert_eq!(rj.arr("conflicts").map(|a| a.len()), Some(0));
    for id in ["I1", "I2", "I3"] {
        assert!(status_of(&dev, id).contains("closed"), "{}", id);
    }
    assert!(status_of(&dev, "I4").contains("done"), "the others are not touched");
    assert!(status_of(&dev, "I1").contains("\"1\""), "a field not set is kept");
    // every plan and run is on the audit trail with its counts
    let admin = env.elevated("admin1");
    let audit = admin.get(&format!("{}/audit?page_size=1000", DB)).text();
    assert!(audit.contains("bulk plan ITEMS selected 3") && audit.contains("bulk run") && audit.contains("ITEMS selected 3 changed 3 conflicts 0 rejected 0"), "{}", audit);
    // the before-images are kept encrypted in the database, not readable as they are
    let undo = rj.str("undo").unwrap().to_string();
    assert!(rj.str("undo_expires_at").unwrap_or("").ends_with('Z'), "{}", run.text());
    let sealed = store::Reader::get(env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.store().as_ref(), store::ks::BULK_UNDO, format!("bulk/{}", undo).as_bytes()).unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("open") && !sealed.windows(4).any(|w| w == b"I1\"}"), "the undo record is sealed");
    // undo: the runner restores them, triggers and all
    let u = dev.post(&format!("{}/bulk/{}/undo", DB, undo), "{}");
    assert_eq!(u.status, 200, "{}", u.text());
    assert_eq!(u.json().num("restored"), Some(3));
    for id in ["I1", "I2", "I3"] {
        assert!(status_of(&dev, id).contains("open"), "{}", id);
    }
    let again = dev.post(&format!("{}/bulk/{}/undo", DB, undo), "{}");
    assert_eq!((again.status, again.code().as_str()), (409, "bulk.already_undone"));
    assert_eq!(dev.post(&format!("{}/bulk/{}/undo", DB, "00ff00ff00ff00ff"), "{}").status, 404);
    // a plan runs once: the records are back as they were, and the same token is still refused
    let second = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!((second.status, second.code().as_str()), (409, "bulk.plan_used"), "{}", second.text());
    for id in ["I1", "I2", "I3"] {
        assert!(status_of(&dev, id).contains("open"), "{}", id);
    }
    // users have no bulk
    assert_eq!(env.token_client("user1", Level::User).post(&format!("{}/bulk/plan", DB), "{}").status, 403);
}

#[test]
fn a_plan_token_is_bound_to_its_caller_and_cannot_be_tampered_with_or_used_late() {
    let mut o = Opts::default();
    o.cfg = Box::new(|c| c.api.bulk_plan_ms = 600);
    let env = Env::with(o);
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    let token = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    // another developer cannot use it
    let dev2 = env.token_client("dev2", Level::Developer);
    let r = dev2.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert_eq!(r.json().str("reason"), Some("role"));
    // a changed payload (the where, the set) fails its MAC; so does a made-up token
    let (payload, mac) = token.split_once('.').unwrap();
    let mut tampered = payload.to_string();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    for t in [format!("{}.{}", tampered, mac), format!("{}.{}", payload, "0".repeat(64)), "nonsense".to_string(), format!("{}.", payload)] {
        let r = dev.post(&format!("{}/bulk/{}/run", DB, t), "{}");
        assert_eq!((r.status, r.code().as_str()), (422, "bulk.bad_plan"), "{}: {}", t, r.text());
    }
    assert!(status_of(&dev, "I1").contains("open"), "nothing was written");
    // a records that joined the selection: refused, nothing written
    let fresh = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    put_item(&dev, "I6", "open", "6");
    let r = dev.post(&format!("{}/bulk/{}/run", DB, fresh), "{}");
    assert_eq!((r.status, r.code().as_str()), (409, "bulk.selection_changed"), "{}", r.text());
    // a record that changed: also a changed selection
    let fresh = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    let tag = dev.get(&format!("{}/files/ITEMS/records/I2", DB)).header("etag").unwrap().to_string();
    assert_eq!(dev.put(&format!("{}/files/ITEMS/records/I2", DB), &[("If-Match", &tag)], &item_body("open", "22", "t")).status, 200);
    assert_eq!(dev.post(&format!("{}/bulk/{}/run", DB, fresh), "{}").code(), "bulk.selection_changed");
    assert!(status_of(&dev, "I1").contains("open") && status_of(&dev, "I6").contains("open"));
    // expired
    let old = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    std::thread::sleep(Duration::from_millis(900));
    let r = dev.post(&format!("{}/bulk/{}/run", DB, old), "{}");
    assert_eq!((r.status, r.code().as_str()), (410, "bulk.plan_expired"), "{}", r.text());
}

#[test]
fn a_bulk_plan_takes_constants_only_in_unencrypted_stored_single_valued_fields_within_a_limit() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    for (set, code) in [
        (r#"[{"field":"TAGS","value":"x"}]"#, "bulk.field_not_settable"),
        (r#"[{"field":"NOSUCH","value":"x"}]"#, "bulk.field_not_settable"),
        (r#"[{"field":"QTY","value":{"expr":"QTY + 1"}}]"#, "bulk.value_not_constant"),
        (r#"[{"field":"QTY","value":"many"}]"#, "bulk.invalid_value"),
    ] {
        let r = plan(&dev, "STATUS = 'open'", set);
        assert_eq!((r.status, r.code().as_str()), (422, code), "{}: {}", set, r.text());
    }
    assert_eq!(dev.post(&format!("{}/bulk/plan", DB), r#"{"file":"ITEMS","where":"","set":[{"field":"QTY","value":1}]}"#).code(), "bulk.where_required");
    assert_eq!(dev.post(&format!("{}/bulk/plan", DB), r#"{"file":"ITEMS","where":"NOSUCH = 1","set":[{"field":"QTY","value":1}]}"#).status, 400);
    assert_eq!(dev.post(&format!("{}/bulk/plan", DB), r#"{"file":"NOFILE","where":"A = 1","set":[{"field":"QTY","value":1}]}"#).status, 404);
    // a number is a constant too
    assert_eq!(plan(&dev, "STATUS = 'done'", r#"[{"field":"QTY","value":0}]"#).status, 200);
    // the most records is a setting of the system, an elevated admin's
    let admin = env.elevated("admin1");
    assert_eq!(dev.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"bulk_max_records":2}"#)).status, 403);
    let r = admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"bulk_max_records":2,"bulk_undo_days":3}"#));
    assert_eq!((r.status, r.json().num("bulk_max_records"), r.json().num("bulk_undo_days")), (200, Some(2), Some(3)), "{}", r.text());
    let r = plan(&dev, "STATUS = 'open'", CLOSE);
    assert_eq!((r.status, r.code().as_str()), (422, "bulk.too_many"), "{}", r.text());
    assert_eq!(plan(&dev, "STATUS = 'done'", CLOSE).status, 200, "two records are within the limit");
    // an elevated admin may plan too
    let r = plan(&admin, "STATUS = 'done'", CLOSE);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"bulk_undo_days":0}"#)).status, 422);
}

#[test]
fn a_run_lists_the_conflicts_and_undo_is_for_the_runner_or_an_elevated_admin_and_skips_changed_records() {
    let shared: Arc<Mutex<Option<(PathBuf, String)>>> = Arc::new(Mutex::new(None));
    let hook_state = shared.clone();
    let mut o = Opts::default();
    o.cfg = Box::new(move |c| {
        let s = hook_state.clone();
        c.api.test_hook = Some(Arc::new(move |what: &str| {
            // between the selection and the writes another person changes a record of it
            if what == "bulk.before_write" {
                if let Some((sock, bearer)) = s.lock().unwrap().clone() {
                    let c = Client { sock, bearer: Some(bearer), cookie: None, csrf: None };
                    let r = c.get("/api/v1/dbs/main/files/ITEMS/records/I2");
                    let tag = r.header("etag").unwrap().to_string();
                    c.put("/api/v1/dbs/main/files/ITEMS/records/I2", &[("If-Match", &tag)], &item_body("open", "2", "changed"));
                }
            }
        }));
    });
    let env = Env::with(o);
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    *shared.lock().unwrap() = Some((dev.sock.clone(), dev.bearer.clone().unwrap()));
    let token = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    let run = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!(run.status, 200, "{}", run.text());
    let rj = run.json();
    assert_eq!((rj.num("selected"), rj.num("changed")), (Some(3), Some(2)), "{}", run.text());
    assert_eq!(rj.get("conflicts").unwrap().to_text(), "[\"I2\"]", "the record that changed meanwhile is listed and left as it was");
    assert!(status_of(&dev, "I2").contains("changed") && status_of(&dev, "I2").contains("open"));
    assert!(status_of(&dev, "I1").contains("closed") && status_of(&dev, "I3").contains("closed"));
    *shared.lock().unwrap() = None;
    let undo = rj.str("undo").unwrap().to_string();
    // another developer may not undo it; neither may a user
    let dev2 = env.token_client("dev2", Level::Developer);
    let r = dev2.post(&format!("{}/bulk/{}/undo", DB, undo), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert_eq!(r.json().str("reason"), Some("role"));
    assert_eq!(env.token_client("user1", Level::User).post(&format!("{}/bulk/{}/undo", DB, undo), "{}").status, 403);
    // a record whose set field changed after the run keeps its newer version: the undo lists it (df72: the undo is judged by the
    // positions the run set - a change to STATUS conflicts, a change to another field alone would not)
    let tag = dev.get(&format!("{}/files/ITEMS/records/I3", DB)).header("etag").unwrap().to_string();
    assert_eq!(dev.put(&format!("{}/files/ITEMS/records/I3", DB), &[("If-Match", &tag)], &item_body("closed2", "33", "t")).status, 200);
    // an admin in admin mode may undo another's run
    let admin = env.elevated("admin2");
    let u = admin.post(&format!("{}/bulk/{}/undo", DB, undo), "{}");
    assert_eq!(u.status, 200, "{}", u.text());
    assert_eq!((u.json().num("restored"), u.json().get("conflicts").map(|c| c.to_text())), (Some(1), Some("[\"I3\"]".to_string())), "{}", u.text());
    assert!(status_of(&dev, "I1").contains("open") && status_of(&dev, "I3").contains("33") && status_of(&dev, "I3").contains("closed2"));
}

// ---- per-record plans for a paste (the `rows` form) -------------------------------------------------------

fn rows_plan(c: &Client, rows: &str) -> Resp {
    c.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ITEMS","rows":{}}}"#, rows))
}

fn etag_of(c: &Client, id: &str) -> String {
    c.get(&format!("{}/files/ITEMS/records/{}", DB, id)).header("etag").unwrap().to_string()
}

fn q(s: &str) -> String {
    text::json::Json::Str(s.to_string()).to_text()
}

#[test]
fn a_rows_plan_is_planned_run_audited_and_undone_like_any_plan() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    let rows = format!(r#"[{{"id":"I1","fields":{{"STATUS":"a"}},"if_match":{}}},{{"id":"I2","fields":{{"STATUS":"b","QTY":20}}}},{{"id":"I4","fields":{{"STATUS":"c"}}}}]"#, q(&etag_of(&dev, "I1")));
    let r = rows_plan(&dev, &rows);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!((j.str("mode"), j.num("selected"), j.str("file")), (Some("rows"), Some(3), Some("ITEMS")), "{}", r.text());
    assert_eq!(j.arr("conflicts").map(|c| c.len()), Some(0));
    assert!(j.str("selection_digest").is_some() && j.str("expires_at").unwrap_or("").ends_with('Z'));
    let sample = j.arr("sample").unwrap();
    assert_eq!(sample.len(), 3);
    assert_eq!((sample[0].str("id"), sample[0].get("before").unwrap().str("STATUS"), sample[0].get("after").unwrap().str("STATUS")), (Some("I1"), Some("open"), Some("a")));
    assert_eq!(sample[1].get("after").unwrap().str("QTY"), Some("20"), "a number is a constant too");
    // planning wrote nothing
    assert!(status_of(&dev, "I1").contains("open") && status_of(&dev, "I2").contains("open") && status_of(&dev, "I4").contains("done"));
    // the rows are kept sealed, never in the token (a thousand rows would not fit in a URL)
    let token = j.str("plan").unwrap().to_string();
    assert!(token.len() < 900, "the token is small: {} bytes", token.len());
    let payload = String::from_utf8(token.split_once('.').unwrap().0.as_bytes().chunks(2).map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap()).collect()).unwrap();
    let rid = text::json::parse(&payload).unwrap().str("rows_id").unwrap().to_string();
    assert!(!payload.contains("\"STATUS\""), "{}", payload);
    let kept = store::Reader::get(env.server.as_ref().unwrap().api().dbs.get("main").unwrap().unwrap().db.store().as_ref(), store::ks::BULK_PLAN_ROWS, format!("bulkrows/{}", rid).as_bytes()).unwrap().unwrap();
    assert!(!kept.windows(6).any(|w| w == b"STATUS") && !kept.windows(2).any(|w| w == b"I1"), "the kept rows are sealed");
    // run: written with the version each was planned against; triggers and checked rules as for any write
    let run = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!(run.status, 200, "{}", run.text());
    let rj = run.json();
    assert_eq!((rj.num("selected"), rj.num("changed")), (Some(3), Some(3)), "{}", run.text());
    assert_eq!(rj.arr("conflicts").map(|a| a.len()), Some(0));
    assert!(status_of(&dev, "I1").contains("\"a\""), "{}", status_of(&dev, "I1"));
    assert!(status_of(&dev, "I2").contains("\"b\"") && status_of(&dev, "I2").contains("\"20\""), "{}", status_of(&dev, "I2"));
    assert!(status_of(&dev, "I4").contains("\"c\"") && status_of(&dev, "I4").contains("\"4\""), "a field not set is kept");
    assert!(status_of(&dev, "I3").contains("open"), "a record not in the rows is not touched");
    let admin = env.elevated("admin1");
    let audit = admin.get(&format!("{}/audit?page_size=1000", DB)).text();
    assert!(audit.contains("bulk plan ITEMS selected 3") && audit.contains("ITEMS selected 3 changed 3 conflicts 0 rejected 0"), "{}", audit);
    // single use, like any plan
    let again = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!((again.status, again.code().as_str()), (409, "bulk.plan_used"), "{}", again.text());
    // undo by the runner restores the three
    let undo = rj.str("undo").unwrap().to_string();
    let u = dev.post(&format!("{}/bulk/{}/undo", DB, undo), "{}");
    assert_eq!((u.status, u.json().num("restored")), (200, Some(3)), "{}", u.text());
    assert!(status_of(&dev, "I1").contains("open") && status_of(&dev, "I2").contains("\"2\"") && status_of(&dev, "I4").contains("done"));
    assert_eq!(dev.post(&format!("{}/bulk/{}/undo", DB, undo), "{}").code(), "bulk.already_undone");
    // a plan whose undo restored the records still does not run again
    assert_eq!(dev.post(&format!("{}/bulk/{}/run", DB, token), "{}").code(), "bulk.plan_used");
}

#[test]
fn a_rows_plan_lists_the_rows_whose_version_differs_and_the_run_lists_what_changed_meanwhile() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    // I2 changed after the person read it (their if_match is old); NOPE is not a record
    let old = etag_of(&dev, "I2");
    assert_eq!(dev.put(&format!("{}/files/ITEMS/records/I2", DB), &[("If-Match", &old)], &item_body("open", "22", "t")).status, 200);
    let rows = format!(r#"[{{"id":"I1","fields":{{"STATUS":"x"}}}},{{"id":"I2","fields":{{"STATUS":"x"}},"if_match":{}}},{{"id":"NOPE","fields":{{"STATUS":"x"}}}},{{"id":"I3","fields":{{"STATUS":"x"}}}}]"#, q(&old));
    let r = rows_plan(&dev, &rows);
    assert_eq!(r.status, 200, "{}", r.text());
    let j = r.json();
    assert_eq!(j.num("selected"), Some(2), "{}", r.text());
    let cs = j.arr("conflicts").unwrap();
    assert_eq!(cs.len(), 2);
    assert!(cs.iter().any(|c| c.str("id") == Some("I2") && c.str("reason") == Some("changed")) && cs.iter().any(|c| c.str("id") == Some("NOPE") && c.str("reason") == Some("missing")), "{}", r.text());
    // between the plan and the run another person changes I3: it is listed, the other is written
    let token = j.str("plan").unwrap().to_string();
    let tag = etag_of(&dev, "I3");
    assert_eq!(dev.put(&format!("{}/files/ITEMS/records/I3", DB), &[("If-Match", &tag)], &item_body("open", "33", "t")).status, 200);
    let run = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!(run.status, 200, "{}", run.text());
    let rj = run.json();
    assert_eq!((rj.num("selected"), rj.num("changed")), (Some(2), Some(1)), "{}", run.text());
    assert_eq!(rj.get("conflicts").unwrap().to_text(), "[\"I3\"]");
    assert!(status_of(&dev, "I1").contains("\"x\"") && status_of(&dev, "I3").contains("open") && status_of(&dev, "I3").contains("33") && status_of(&dev, "I2").contains("\"22\""));
    // a plan of nothing but conflicts is a plan of nothing
    let r = rows_plan(&dev, r#"[{"id":"NOPE","fields":{"STATUS":"x"}}]"#);
    assert_eq!((r.status, r.json().num("selected")), (200, Some(0)), "{}", r.text());
    let run = dev.post(&format!("{}/bulk/{}/run", DB, r.json().str("plan").unwrap()), "{}");
    assert_eq!((run.status, run.json().num("changed")), (200, Some(0)), "{}", run.text());
}

#[test]
fn a_rows_plan_token_is_bound_to_its_caller_cannot_be_tampered_with_or_used_late_and_the_rows_are_checked() {
    let mut o = Opts::default();
    o.cfg = Box::new(|c| c.api.bulk_plan_ms = 600);
    let env = Env::with(o);
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    let token = rows_plan(&dev, r#"[{"id":"I1","fields":{"STATUS":"x"}}]"#).json().str("plan").unwrap().to_string();
    // another developer cannot run it; a user has no bulk at all
    let dev2 = env.token_client("dev2", Level::Developer);
    let r = dev2.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert_eq!(r.json().str("reason"), Some("role"));
    assert_eq!(rows_plan(&env.token_client("user1", Level::User), r#"[{"id":"I1","fields":{"STATUS":"x"}}]"#).status, 403);
    // a changed token fails its MAC
    let (payload, mac) = token.split_once('.').unwrap();
    let mut tampered = payload.to_string();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    for t in [format!("{}.{}", tampered, mac), format!("{}.{}", payload, "0".repeat(64)), format!("{}.", payload)] {
        let r = dev.post(&format!("{}/bulk/{}/run", DB, t), "{}");
        assert_eq!((r.status, r.code().as_str()), (422, "bulk.bad_plan"), "{}: {}", t, r.text());
    }
    assert!(status_of(&dev, "I1").contains("open"), "nothing was written");
    // too late
    std::thread::sleep(Duration::from_millis(900));
    let r = dev.post(&format!("{}/bulk/{}/run", DB, token), "{}");
    assert_eq!((r.status, r.code().as_str()), (410, "bulk.plan_expired"), "{}", r.text());
    // the rows are checked in words, naming the row
    let big: String = (0..1001).map(|i| format!(r#"{{"id":"X{}","fields":{{"STATUS":"x"}}}}"#, i)).collect::<Vec<_>>().join(",");
    for (rows, status, code, mention) in [
        ("[]".to_string(), 422, "bulk.too_many", ""),
        (format!("[{}]", big), 422, "bulk.too_many", "\"count\":1001"),
        (r#"[{"id":"I1","fields":{"STATUS":"x"}},{"id":"I1","fields":{"STATUS":"y"}}]"#.to_string(), 422, "bulk.duplicate_row", "\"index\":1"),
        (r#"[{"id":"I1","fields":{"STATUS":"x"}},{"id":"I2","fields":{"NOSUCH":"y"}}]"#.to_string(), 422, "bulk.field_not_settable", "\"index\":1"),
        (r#"[{"id":"I1","fields":{"TAGS":"y"}}]"#.to_string(), 422, "bulk.field_not_settable", "\"index\":0"),
        (r#"[{"id":"I1","fields":{"QTY":"many"}}]"#.to_string(), 422, "bulk.invalid_value", "\"index\":0"),
        (r#"[{"id":"I1","fields":{"QTY":{"expr":"QTY + 1"}}}]"#.to_string(), 422, "bulk.value_not_constant", "\"index\":0"),
        (r#"[{"id":"I1","fields":{}}]"#.to_string(), 400, "request.invalid", "at least one field"),
        (r#"[{"fields":{"STATUS":"x"}}]"#.to_string(), 400, "request.invalid", "needs the id"),
        (r#"[{"id":"I1","fields":{"STATUS":"x"},"if_match":5}]"#.to_string(), 400, "request.invalid", "if_match"),
        (r#"[{"id":"I1"}]"#.to_string(), 400, "request.invalid", "needs fields"),
    ] {
        let r = rows_plan(&dev, &rows);
        assert_eq!(r.status, status, "{}: {}", &rows[..rows.len().min(80)], r.text());
        if status == 422 {
            assert_eq!(r.code(), code, "{}", r.text());
        }
        assert!(r.text().contains(mention), "{} should say {:?}: {}", code, mention, r.text());
    }
    // either where and set, or rows: not both
    let r = dev.post(&format!("{}/bulk/plan", DB), r#"{"file":"ITEMS","where":"STATUS = 'open'","set":[{"field":"QTY","value":1}],"rows":[{"id":"I1","fields":{"STATUS":"x"}}]}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "bulk.plan_form"), "{}", r.text());
    assert_eq!(dev.post(&format!("{}/bulk/plan", DB), r#"{"file":"NOFILE","rows":[{"id":"I1","fields":{"STATUS":"x"}}]}"#).status, 404);
    // the most records is still the setting of the system
    let admin = env.elevated("admin1");
    assert_eq!(admin.send("PATCH", "/api/v1/system/settings", &[], Some(r#"{"bulk_max_records":2}"#)).status, 200);
    let r = rows_plan(&dev, r#"[{"id":"I1","fields":{"STATUS":"x"}},{"id":"I2","fields":{"STATUS":"x"}},{"id":"I3","fields":{"STATUS":"x"}}]"#);
    assert_eq!((r.status, r.code().as_str()), (422, "bulk.too_many"), "{}", r.text());
}

// ---- section 8 ----------------------------------------------------------------------------------------

#[test]
fn an_elevated_admin_sees_and_ends_sessions_and_sees_and_force_releases_locks() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    let mut person = env.client();
    person.sign_in_fully("dev2");
    let admin = env.elevated("admin1");
    // sessions
    let list = admin.get("/api/v1/system/sessions");
    assert_eq!(list.status, 200, "{}", list.text());
    let sessions = list.json().arr("items").unwrap().clone();
    assert!(sessions.iter().any(|s| s.str("user") == Some("dev2") && s.str("kind") == Some("cookie")), "{}", list.text());
    assert!(sessions.iter().any(|s| s.str("user") == Some("admin1") && s.boolean("admin_mode") == Some(true)));
    assert!(!list.text().contains(person.cookie.as_deref().unwrap()), "a session's secret is never shown");
    // locks: own for a developer, all for an elevated admin
    let r = person.post(&format!("{}/locks", DB), r#"{"file":"ITEMS","id":"I1","mode":"update"}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    let mine = person.get(&format!("{}/locks", DB)).json();
    assert_eq!(mine.arr("items").unwrap().len(), 1);
    let n = mine.arr("items").unwrap()[0].num("lock").unwrap();
    assert_eq!(dev.get(&format!("{}/locks", DB)).json().arr("items").unwrap().len(), 0, "another developer sees none of them");
    let r = dev.get(&format!("{}/locks?all=true", DB));
    assert_eq!((r.status, r.code().as_str()), (403, "permission.denied"), "{}", r.text());
    assert_eq!(r.json().str("reason"), Some("admin_mode"));
    assert_eq!(dev.get(&format!("{}/locks?all=1", DB)).status, 400, "booleans are true or false");
    let all = admin.get(&format!("{}/locks?all=true", DB)).json();
    let l = &all.arr("items").unwrap()[0];
    assert_eq!((l.str("file"), l.str("id"), l.str("holder")), (Some("ITEMS"), Some("I1"), Some("dev2")), "{}", all.to_text());
    // another session cannot take it; the admin forces the release
    let blocked = dev.post(&format!("{}/locks", DB), r#"{"file":"ITEMS","id":"I1","mode":"update"}"#);
    assert_eq!(blocked.status, 423, "{}", blocked.text());
    // the lock is the number the list shows, the same to every session; only its holder or an admin in admin mode releases it
    let r = dev.delete(&format!("{}/locks/{}", DB, n), &[]);
    assert_eq!((r.status, r.code().as_str()), (404, "lock.not_found"), "forcing is an admin's: {}", r.text());
    let r = admin.delete(&format!("{}/locks/{}", DB, n), &[]);
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(dev.post(&format!("{}/locks", DB), r#"{"file":"ITEMS","id":"I1","mode":"update"}"#).status, 201);
    assert_eq!(admin.delete(&format!("{}/locks/{}", DB, n), &[]).status, 404);
    // end the person's session: their next request is refused, and what they held is gone
    let id = sessions.iter().find(|s| s.str("user") == Some("dev2")).unwrap().str("id").unwrap().to_string();
    assert_eq!(person.post(&format!("{}/locks", DB), r#"{"file":"ITEMS","id":"I2","mode":"update"}"#).status, 201);
    assert_eq!(admin.delete(&format!("/api/v1/system/sessions/{}", id), &[]).status, 204);
    assert_eq!(person.get("/api/v1/dbs").status, 401);
    assert_eq!(dev.post(&format!("{}/locks", DB), r#"{"file":"ITEMS","id":"I2","mode":"update"}"#).status, 201, "the ended session's locks were released");
    assert_eq!(admin.delete(&format!("/api/v1/system/sessions/{}", id), &[]).status, 404);
    // both are audited, and only an admin in admin mode may
    let audit = env.sys().journals().audit.entries(0, 100_000).unwrap();
    let text: String = audit.iter().map(|(_, e)| format!("{} {}", String::from_utf8_lossy(&e.record_id), String::from_utf8_lossy(&e.after.clone().unwrap_or_default()))).collect::<Vec<_>>().join("\n");
    assert!(text.contains("ended the session") && text.contains("released the lock") && text.contains("on ITEMS I1"), "{}", text);
    assert_eq!(dev.get("/api/v1/system/sessions").status, 403);
    assert_eq!(dev.delete("/api/v1/system/sessions/abc", &[]).status, 403);
}

#[test]
fn the_event_stream_carries_deploy_promote_job_and_bulk_events_to_developers_only() {
    let env = Env::promoting();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    env.sys().set_users_read_raw("main", true, "test", "local").unwrap();
    let user = env.token_client("user1", Level::User);
    let mut dev_stream = Sse::open(&dev, &format!("{}/events", DB), None);
    let mut user_stream = Sse::open(&user, &format!("{}/events", DB), None);
    assert_eq!((dev_stream.status, user_stream.status), (200, 200));
    // a deploy, a promotion, a job run and a bulk update
    let r = dev.post(&format!("{}/deployments", DB), r#"{"programs":{"tick":"print 'tick'\nend\n"}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(dev.promote_as_dev1("main", r.json().num("version").unwrap()).status, 200);
    assert_eq!(dev.post(&format!("{}/jobs", DB), r#"{"id":"t","program":"tick"}"#).status, 201);
    assert_eq!(dev.post(&format!("{}/jobs/t/run", DB), "{}").status, 200);
    let token = plan(&dev, "STATUS = 'open'", CLOSE).json().str("plan").unwrap().to_string();
    assert_eq!(dev.post(&format!("{}/bulk/{}/run", DB, token), "{}").status, 200);
    let mut seen: Vec<String> = Vec::new();
    while let Some(e) = dev_stream.next(Duration::from_secs(3)) {
        seen.push(e.name.clone());
        if ["deploy", "promote", "job", "bulk"].iter().all(|k| seen.iter().any(|s| s == k)) {
            break;
        }
    }
    for k in ["deploy", "promote", "job", "bulk"] {
        assert!(seen.iter().any(|s| s == k), "no {} event in {:?}", k, seen);
    }
    // the user, who may read raw records here, sees record events only
    let mut user_seen = Vec::new();
    while let Some(e) = user_stream.next(Duration::from_millis(1500)) {
        user_seen.push(e.name);
    }
    assert!(user_seen.iter().all(|n| n == "record"), "{:?}", user_seen);
}

#[test]
fn a_bulk_where_is_the_query_condition_with_me_and_today_a_tree_and_a_list_compared_with_any() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    // :me and :today are the system's: the person and the database's day (neither is a status, so all five are selected)
    for w in ["STATUS <> :me", "STATUS <> :today"] {
        let r = plan(&dev, w, CLOSE);
        assert_eq!((r.status, r.json().num("selected")), (200, Some(5)), "{}: {}", w, r.text());
    }
    // a tree is taken as the sentence's words are
    let tree = r#"{"file":"ITEMS","where":{"test":{"quant":"any","expr":{"path":["STATUS"]},"op":"=","value":{"string":"open"}}},"set":[{"field":"STATUS","value":"closed"}]}"#;
    let r = dev.post(&format!("{}/bulk/plan", DB), tree);
    assert_eq!((r.status, r.json().num("selected")), (200, Some(3)), "{}", r.text());
    let token = r.json().str("plan").unwrap().to_string();
    assert_eq!(dev.post(&format!("{}/bulk/{}/run", DB, token), "{}").status, 200);
    assert!(status_of(&dev, "I1").contains("closed"));
    // a bare comparison of a list is refused, naming ANY; with ANY it is planned
    let r = plan(&dev, "TAGS = 't'", CLOSE);
    assert!(r.status >= 400 && r.status < 500, "{}", r.text());
    assert!(r.text().contains("ANY"), "{}", r.text());
    assert_eq!(plan(&dev, "ANY TAGS = 't'", CLOSE).status, 200);
}

#[test]
fn a_bulk_where_may_compare_a_field_with_another_field_in_a_sentence_or_a_tree() {
    let env = Env::new();
    let dev = env.token_client("dev1", Level::Developer);
    items(&dev);
    change(&dev, r#"{"op":"define_field","file":"ITEMS","name":"REORDER","pos":4,"type":"integer"}"#);
    // QTY is 1..5; REORDER is 3, 2, 3, 9, 5
    for (id, status, qty, reorder) in [("I1", "open", "1", "3"), ("I2", "open", "2", "2"), ("I3", "open", "3", "3"), ("I4", "done", "4", "9"), ("I5", "done", "5", "5")] {
        let body = format!(r#"{{"fields":{{"STATUS":"{}","QTY":"{}","REORDER":"{}","TAGS":["t"]}}}}"#, status, qty, reorder);
        let r = dev.put(&format!("{}/files/ITEMS/records/{}", DB, id), &[("If-Match", "*")], &body);
        assert!(r.status == 200 || r.status == 204, "{}", r.text());
    }
    let selected = |where_: &str| plan(&dev, where_, CLOSE).json().num("selected");
    assert_eq!(selected("QTY < REORDER"), Some(2));
    assert_eq!(selected("QTY <= REORDER"), Some(5));
    assert_eq!(selected("QTY = REORDER"), Some(3));
    assert_eq!(selected("QTY <> REORDER"), Some(2));
    // a tree, in the long and the short shape, selects the same
    for cond in [r#"{"test":{"quant":"any","expr":{"path":["QTY"]},"op":"<","field_right":"REORDER"}}"#, r#"{"field":"QTY","op":"<","field_right":"REORDER"}"#] {
        let r = dev.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ITEMS","where":{},"set":{}}}"#, cond, CLOSE));
        assert_eq!((r.status, r.json().num("selected")), (200, Some(2)), "{}: {}", cond, r.text());
    }
    // refused: kinds that cannot be compared (naming both), and a list on the right with no ANY, EVERY or NO
    let r = plan(&dev, "QTY < STATUS", CLOSE);
    assert!(r.status >= 400 && r.status < 500 && r.text().contains("QTY") && r.text().contains("STATUS"), "{}", r.text());
    let r = plan(&dev, "QTY = TAGS", CLOSE);
    assert!(r.status >= 400 && r.status < 500, "{}", r.text());
    let r = plan(&dev, "STATUS = TAGS", CLOSE);
    assert!(r.status >= 400 && r.status < 500 && r.text().contains("ANY"), "{}", r.text());
    assert_eq!(plan(&dev, "STATUS = ANY TAGS", CLOSE).status, 200);
    let tree_plan = |cond: &str| dev.post(&format!("{}/bulk/plan", DB), &format!(r#"{{"file":"ITEMS","where":{},"set":{}}}"#, cond, CLOSE));
    // D1: a tree `<>` selects what the sentence does, an empty side included (I6 has no REORDER)
    let r = dev.put(&format!("{}/files/ITEMS/records/I6", DB), &[("If-None-Match", "*")], r#"{"fields":{"STATUS":"open","QTY":"6","TAGS":["t"]}}"#);
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(selected("QTY <> REORDER"), Some(3), "I1, I4 and I6 (an empty REORDER is not equal to a filled QTY)");
    for cond in [r#"{"field":"QTY","op":"<>","field_right":"REORDER"}"#, r#"{"test":{"quant":"any","expr":{"path":["QTY"]},"op":"<>","field_right":"REORDER"}}"#] {
        let r = tree_plan(cond);
        assert_eq!((r.status, r.json().num("selected")), (200, selected("QTY <> REORDER")), "{}: {}", cond, r.text());
    }
    // D4: a tree with no quant on a list is refused naming ANY (on either side); with the words it plans
    for cond in [r#"{"field":"TAGS","op":"=","field_right":"STATUS"}"#, r#"{"field":"STATUS","op":"=","field_right":"TAGS"}"#, r#"{"field":"TAGS","op":"=","value":{"string":"t"}}"#] {
        let r = tree_plan(cond);
        assert!(r.status >= 400 && r.status < 500 && r.text().contains("ANY"), "{}: {}", cond, r.text());
    }
    let r = tree_plan(r#"{"field":"TAGS","op":"=","field_right":"STATUS","quant":"any","quant_right":"any"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
}
