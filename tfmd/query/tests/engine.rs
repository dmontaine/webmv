// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The engine around the language: EXPLAIN and the fixed-rule planner, select lists and list 0,
//! limits that error instead of truncating, held results paged after their snapshot has
//! expired, permissions and masking at name resolution, and the three renderings.

mod common;

use catalog::jx::Get;
use common::*;
use query::{Engine, Host, Input, Lists, Params, RunCtx};
use std::sync::Mutex;
use std::time::Duration;
use text::json::Json;

fn plan_str(p: &Json, k: &str) -> String {
    p.str(k).unwrap_or("").to_string()
}

fn chosen(p: &Json) -> Vec<String> {
    match p.get("candidates") {
        Some(Json::Arr(a)) => a.iter().filter(|c| c.boolean("chosen") == Some(true)).map(|c| c.str("field").unwrap_or("").to_string()).collect(),
        _ => vec![],
    }
}

#[test]
fn explain_shows_the_plan_and_the_probes() {
    let e = Env::shop();
    // Rule 1: an equality on an indexed field.
    let p = e.plan("LIST ORDERS WHERE STATUS = \"OPEN\" AND AMOUNT > 0");
    assert_eq!(plan_str(&p, "strategy"), "index");
    assert_eq!(chosen(&p), vec!["STATUS"]);
    assert_eq!(p.boolean("every_candidate_rechecked"), Some(true));
    // The probes are counts: 66 open orders, and the range over nearly the whole file.
    let c = match p.get("candidates") {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!(),
    };
    assert_eq!(c.iter().find(|x| x.str("kind") == Some("equality")).unwrap().num("probe"), Some(66));
    assert!(c.iter().any(|x| x.str("kind") == Some("range") && x.num("probe") == Some(199) && x.boolean("chosen") == Some(false)));
    // Rule 2: a narrow range is used, a wide one is not.
    let p = e.plan("LIST ORDERS WHERE AMOUNT > 190");
    assert_eq!(plan_str(&p, "strategy"), "index", "{}", p.to_text());
    let p = e.plan("LIST ORDERS WHERE AMOUNT > 0");
    assert_eq!(plan_str(&p, "strategy"), "scan", "{}", p.to_text());
    assert_eq!(p.num("base_file_probe"), Some(200));
    // No indexed condition at all, and a file with no catalog entry: a scan.
    assert_eq!(plan_str(&e.plan("LIST ORDERS WHERE NOTE = \"Rush\""), "strategy"), "scan");
    assert_eq!(plan_str(&e.plan("LIST plain WHERE F1 = \"a\""), "strategy"), "scan");
    // The probe is capped: past the cap a range is "too wide", whatever the file size.
    let mut small = Env::shop();
    small.eng.limits.probe_cap = 5;
    let p = small.plan("LIST ORDERS WHERE AMOUNT > 100");
    assert_eq!(plan_str(&p, "strategy"), "scan");
    let c = match p.get("candidates") {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!(),
    };
    assert_eq!(c[0].boolean("probe_capped"), Some(true));
    assert!(c[0].str("note").unwrap().contains("too wide"));
    assert_eq!(p.boolean("base_file_probe_capped"), Some(true));
    // Rule 3: through a relationship, from the side whose probe is smaller.
    let p = e.plan("COUNT ORDERS WHERE CUSTOMER.STATE = \"CA\"");
    assert_eq!(plan_str(&p, "strategy"), "relationship index", "{}", p.to_text());
    let ca_orders = (1..=197usize).filter(|i| ((i * 7) % 40 + 1) % 4 == 0).count() as u64;
    assert_eq!(p.get("candidates").map(|c| if let Json::Arr(a) = c { a[0].num("probe") } else { None }), Some(Some(ca_orders)), "the orders of the 10 CA customers");
    assert!(ca_orders < 200);
    // Reverse: 66 open orders against 40 customers - the customers are the smaller side, so scan them.
    let p = e.plan("COUNT CUSTOMERS WHERE any(X.STATUS = \"OPEN\" for X in ORDERS_PLACED)");
    assert_eq!(plan_str(&p, "strategy"), "scan", "{}", p.to_text());
    // A needle: one order has this amount, so drive from the orders.
    let p = e.plan("COUNT CUSTOMERS WHERE any(X.AMOUNT = 5.00 for X in ORDERS_PLACED)");
    assert_eq!(plan_str(&p, "strategy"), "relationship index", "{}", p.to_text());
    // Typed ids and lists name their records.
    assert_eq!(plan_str(&e.plan("LIST ORDERS \"o001\" \"o002\""), "strategy"), "ids");
    assert_eq!(plan_str(&e.plan("LIST ORDERS WHERE ID = \"o001\""), "strategy"), "index");
    // And every one of those answers is the same with the index and without (q checks both).
    for s in [
        "COUNT ORDERS WHERE CUSTOMER.STATE = \"CA\"",
        "COUNT CUSTOMERS WHERE any(X.STATUS = \"OPEN\" for X in ORDERS_PLACED)",
        "COUNT CUSTOMERS WHERE any(X.AMOUNT = 5.00 for X in ORDERS_PLACED)",
        "COUNT ORDERS WHERE AMOUNT > 190",
        "COUNT ORDERS WHERE STATUS IN [\"OPEN\", \"CLOSED\"] AND AMOUNT < 20",
        "LIST ORDERS WHERE ID = \"o001\"",
        "COUNT ORDERS WHERE AMOUNT IS INVALID",
        "COUNT CUSTOMERS WHERE TAGS = \"vip\"",
        "COUNT CUSTOMERS WHERE SINCE >= \"2021-01-01\" AND SINCE < \"2021-06-01\"",
        "COUNT ORDERS WHERE CUSTOMER.CREDIT >= 300",
    ] {
        let (_, out) = e.qp(s, &Params::new());
        let _ = out;
    }
    // EXPLAIN as a verb of the sentence.
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let out = e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "t", Input::Sentence("EXPLAIN LIST ORDERS WHERE STATUS = \"OPEN\""), &Params::new(), &mut RunCtx::default());
    assert!(out.unwrap().plan.strategy == "index");
}

#[test]
fn indexes_that_are_not_ready_are_scanned_and_the_answer_does_not_change() {
    let e = Env::shop();
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"COLOUR","pos":9,"type":"text"}"#);
    let mut recs = Vec::new();
    for i in 1..=200usize {
        let st = e.db.store();
        let mut d = {
            use store::Reader;
            st.get(e.ks("ORDERS"), format!("o{:03}", i).as_bytes()).unwrap().unwrap()
        };
        d.extend_from_slice(format!("\u{1d}{}", ["red", "green", "blue"][i % 3]).as_bytes());
        recs.push((format!("o{:03}", i), d));
    }
    e.put("ORDERS", &recs);
    let want = col(&e.q("COUNT ORDERS WHERE COLOUR = \"red\""), "COUNT");
    e.op(r#"{"op":"index","file":"ORDERS","field":"COLOUR","on":true,"build":false}"#);
    let (r, out) = e.qp("COUNT ORDERS WHERE COLOUR = \"red\"", &Params::new());
    assert_eq!(col(&r, "COUNT"), want);
    assert!(out.indexes_used.is_empty(), "building: the query scans");
    assert_eq!(plan_str(&e.plan("COUNT ORDERS WHERE COLOUR = \"red\""), "strategy"), "scan");
    e.op(r#"{"op":"build_index","file":"ORDERS","field":"COLOUR"}"#);
    let (r, out) = e.qp("COUNT ORDERS WHERE COLOUR = \"red\"", &Params::new());
    assert_eq!(col(&r, "COUNT"), want);
    assert!(!out.indexes_used.is_empty(), "ready: the query uses it");
    assert!(e.cat.verify_indexes("ORDERS").unwrap().is_empty());
}

#[test]
fn select_lists_are_bound_to_their_file_and_expire() {
    let mut e = Env::shop();
    let owner = "tester";
    let run = |e: &Env, s: &str, ctx: &mut RunCtx| {
        let st = e.cat.state();
        let snap = e.db.store().snapshot().unwrap();
        e.eng.run(&snap.as_ref(), &st, &query::OpenHost, owner, Input::Sentence(s), &Params::new(), ctx)
    };
    let mut ctx = RunCtx { may_make_list: true, ..RunCtx::default() };
    let o = run(&e, "SELECT ORDERS WHERE STATUS = \"OPEN\" TO open.orders", &mut ctx).unwrap();
    assert_eq!(o.result.selected.as_ref().unwrap().count, 66);
    assert!(ctx.list0.is_none(), "TO a name does not touch list 0");
    // Use it, narrowing further; the clauses still apply to each id.
    let o = run(&e, "COUNT ORDERS USING open.orders WHERE AMOUNT > 100", &mut ctx).unwrap();
    let want = (1..=200usize).filter(|i| i % 3 == 0 && *i != 150 && (5 + (i % 17) * 12) * 100 + (i * 25) % 100 > 10000).count();
    assert_eq!(col(&o.result, "COUNT"), vec![want.to_string()]);
    // Bound to ORDERS: another file refuses it.
    let err = run(&e, "LIST CUSTOMERS USING open.orders", &mut ctx).err().unwrap();
    assert_eq!(err.code, "query.list_mismatch");
    assert!(err.message.contains("ORDERS ids"));
    assert_eq!(run(&e, "LIST ORDERS USING nope", &mut ctx).err().unwrap().code, "query.list_missing");
    // Another user cannot use it.
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let other = e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "someone else", Input::Sentence("LIST ORDERS USING open.orders"), &Params::new(), &mut RunCtx::default());
    assert_eq!(other.err().unwrap().code, "query.list_missing");
    // A sorted list keeps its order.
    run(&e, "SELECT ORDERS BY AMOUNT DESC WHERE LINES.QTY > 2 TO top", &mut ctx).unwrap();
    let l = e.eng.lists.get(owner, "top").unwrap();
    assert_eq!(l.file, "ORDERS");
    assert_eq!(l.ids.len(), 50);
    let o = run(&e, "LIST ORDERS USING top NO ID AMOUNT", &mut ctx).unwrap();
    assert_eq!(o.result.rows.len(), 50);
    assert_eq!(e.eng.lists.names(owner).len(), 2);
    // List 0 belongs to the run (console session): used by the next command, once.
    let mut console = RunCtx::default();
    let o = run(&e, "SELECT ORDERS WHERE STATUS = \"CLOSED\"", &mut console).unwrap();
    assert_eq!(o.result.selected.as_ref().unwrap().count, 67);
    assert_eq!(console.list0.as_ref().unwrap().ids.len(), 67);
    let o = run(&e, "COUNT ORDERS", &mut console).unwrap();
    assert_eq!(col(&o.result, "COUNT"), vec!["67"], "the active list narrows the next command");
    assert!(console.list0.is_none(), "and is used up");
    assert_eq!(col(&run(&e, "COUNT ORDERS", &mut console).unwrap().result, "COUNT"), vec!["200"]);
    // A list 0 on another file is an error and stays.
    run(&e, "SELECT ORDERS WHERE STATUS = \"CLOSED\"", &mut console).unwrap();
    assert_eq!(run(&e, "COUNT CUSTOMERS", &mut console).err().unwrap().code, "query.list_mismatch");
    assert!(console.list0.is_some());
    // It never crosses to another run: an API call has a context of its own.
    assert_eq!(col(&run(&e, "COUNT ORDERS", &mut RunCtx::default()).unwrap().result, "COUNT"), vec!["200"]);
    // Lists expire.
    e.eng.lists = std::sync::Arc::new(Lists::new(Duration::from_millis(100)));
    run(&e, "SELECT ORDERS WHERE STATUS = \"OPEN\" TO short", &mut ctx).unwrap();
    assert!(e.eng.lists.get(owner, "short").is_some());
    std::thread::sleep(Duration::from_millis(250));
    assert!(e.eng.lists.get(owner, "short").is_none());
}

#[test]
fn limits_stop_the_query_with_an_error_and_never_shorten_an_answer() {
    let mut e = Env::shop();
    e.eng.limits.max_scanned = 50;
    for s in ["LIST ORDERS AMOUNT", "COUNT ORDERS", "SUM ORDERS AMOUNT", "LIST ORDERS BY AMOUNT", "SUM ORDERS AMOUNT PER STATUS", "COUNT ORDERS WHERE NOTE = \"Rush\""] {
        let err = e.err(s);
        assert_eq!(err.code, "query.limit", "{}", s);
        assert!(err.message.contains("rather than return a shortened answer"));
    }
    // A query that fits is not touched.
    assert_eq!(col(&e.q("COUNT ORDERS \"o001\""), "COUNT"), vec!["1"]);
    // The size limit: an answer is never cut to fit.
    let mut e2 = Env::shop();
    e2.eng.limits.max_cells = 100;
    let err = e2.err("LIST ORDERS AMOUNT NOTE STATUS");
    assert_eq!(err.code, "query.limit");
    assert!(err.message.contains("100 cells"));
    // A time limit of zero seconds stops a scan of more than a thousand records.
    let mut e3 = Env::shop();
    e3.eng.limits.max_seconds = 0;
    let big: Vec<(String, Vec<u8>)> = (0..3000).map(|i| (format!("b{:05}", i), rec(&["x", "1"]))).collect();
    e3.op(r#"{"op":"create_file","file":"BIG"}"#);
    e3.put("BIG", &big);
    assert_eq!(e3.err("COUNT BIG").code, "query.limit");
    // Held results are bounded too, and say so: the server is busy (the cap is the server's and shared; 2b names row 125), the answer is never shortened.
    let mut e4 = Env::shop();
    e4.eng = Engine { results: query::Results::new(Duration::from_secs(60), 50), ..Engine::new() };
    let r = e4.q("LIST ORDERS AMOUNT");
    let err = e4.eng.results.put("tester", r).unwrap_err();
    assert_eq!(err.code, "server.busy");
    assert!(err.message.contains("held") && err.message.contains("narrow the query"), "{}", err.message);
}

#[test]
fn held_results_page_after_their_snapshot_has_expired() {
    let e = Env::shop();
    e.db.set_snapshot_limit(Duration::from_millis(400));
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let out = e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "tester", Input::Sentence("LIST ORDERS BY AMOUNT DESC"), &Params::new(), &mut RunCtx::default()).unwrap();
    assert_eq!(out.result.rows.len(), 200);
    let id = e.eng.results.put("tester", out.result).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    // The snapshot is past its lifetime: a query on it is refused, loudly.
    let err = e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "tester", Input::Sentence("COUNT ORDERS"), &Params::new(), &mut RunCtx::default()).err().unwrap();
    assert_eq!(err.code, "query.snapshot_expired");
    // The held answer pages on, whatever happened to the snapshot or to the data.
    e.one("ORDERS", "o999", &["c01", "2026-01-01", "1.00", "OPEN", "", "", "", ""]);
    let held = e.eng.results.get("tester", &id).unwrap();
    let page = held.to_json(50, 25);
    assert_eq!(page.num("offset"), Some(50));
    match page.get("rows") {
        Some(Json::Arr(r)) => assert_eq!(r.len(), 25),
        _ => panic!(),
    }
    assert_eq!(page.num("row_count"), Some(200), "the answer is that of its snapshot");
    // Held for its owner alone; and it can be dropped.
    assert!(e.eng.results.get("another", &id).is_none());
    assert!(!e.eng.results.drop_result("another", &id));
    assert!(e.eng.results.drop_result("tester", &id));
    assert!(e.eng.results.get("tester", &id).is_none());
    // Held results expire.
    let short = query::Results::new(Duration::from_millis(100), 1_000_000);
    let id = short.put("tester", e.q("COUNT ORDERS")).unwrap();
    assert!(short.get("tester", &id).is_some());
    std::thread::sleep(Duration::from_millis(250));
    assert!(short.get("tester", &id).is_none());
}

struct Guarded {
    deny: Vec<&'static str>,
    can_decrypt: bool,
    audits: Mutex<Vec<(String, String)>>,
}

impl Host for Guarded {
    fn may_read(&self, file: &str) -> bool {
        !self.deny.contains(&file)
    }
    fn may_decrypt(&self, _file: &str, _pos: u32) -> bool {
        self.can_decrypt
    }
    fn present(&self, _file: &str, _ks: u32, _id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8> {
        let mut fields: Vec<Vec<u8>> = stored.split(|&b| b == 0x1d).map(|f| f.to_vec()).collect();
        if !self.can_decrypt {
            for p in encrypted {
                if let Some(f) = fields.get_mut(*p as usize - 1) {
                    if !f.is_empty() {
                        *f = b"***".to_vec();
                    }
                }
            }
        }
        fields.join(&0x1du8)
    }
    fn audit_read(&self, file: &str, id: &[u8], _fields: &[u32]) -> bool {
        self.audits.lock().unwrap().push((file.to_string(), String::from_utf8_lossy(id).into_owned()));
        true
    }
}

#[test]
fn permissions_and_masking_apply_at_name_resolution() {
    let e = Env::shop();
    e.op(r#"{"op":"create_file","file":"PEOPLE"}"#);
    e.op(r#"{"op":"define_field","file":"PEOPLE","name":"NAME","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"PEOPLE","name":"SSN","pos":2,"type":"text","encrypted":true}"#);
    e.op(r#"{"op":"define_field","file":"PEOPLE","name":"AGE","pos":3,"type":"integer"}"#);
    e.one_stored("PEOPLE", "p1", &["Ann", "111-22-3333", "40"]);
    e.one_stored("PEOPLE", "p2", &["Bob", "444-55-6666", "30"]);
    let st = e.cat.state();
    let run = |host: &dyn Host, s: &str| {
        let snap = e.db.store().snapshot().unwrap();
        e.eng.run(&snap.as_ref(), &st, host, "tester", Input::Sentence(s), &Params::new(), &mut RunCtx::default())
    };
    // A file the caller may not read: an error naming it, in a path too.
    let deny = Guarded { deny: vec!["CUSTOMERS"], can_decrypt: true, audits: Mutex::new(vec![]) };
    let err = run(&deny, "LIST CUSTOMERS NAME").err().unwrap();
    assert_eq!(err.code, "query.permission");
    assert!(err.message.contains("CUSTOMERS"));
    let err = run(&deny, "LIST ORDERS CUSTOMER.NAME").err().unwrap();
    assert_eq!(err.code, "query.permission");
    assert!(run(&deny, "LIST ORDERS CUSTOMER").is_ok(), "the ref value itself is the order's own");
    // A caller who may not decrypt: the field is masked as a column, and cannot select or sort.
    let masked = Guarded { deny: vec![], can_decrypt: false, audits: Mutex::new(vec![]) };
    let r = run(&masked, "LIST PEOPLE NAME SSN").unwrap().result;
    assert_eq!(col(&r, "SSN"), vec!["***", "***"]);
    for s in ["LIST PEOPLE WHERE SSN = \"111-22-3333\"", "LIST PEOPLE BY SSN", "LIST PEOPLE BY SSN DESC", "COUNT PEOPLE PER SSN", "LIST PEOPLE WHERE SSN IS EMPTY"] {
        let err = run(&masked, s).err().unwrap();
        assert_eq!(err.code, "query.encrypted", "{}", s);
    }
    // A caller who may: equality works, a range or a sort does not (equality only).
    let open = Guarded { deny: vec![], can_decrypt: true, audits: Mutex::new(vec![]) };
    let r = run(&open, "LIST PEOPLE NAME SSN WHERE SSN = \"111-22-3333\"").unwrap().result;
    assert_eq!(col(&r, "NAME"), vec!["Ann"]);
    assert_eq!(col(&r, "SSN"), vec!["111-22-3333"]);
    assert_eq!(run(&open, "LIST PEOPLE WHERE SSN IN [\"x\", \"444-55-6666\"]").unwrap().result.rows.len(), 1);
    for s in ["LIST PEOPLE WHERE SSN > \"1\"", "LIST PEOPLE WHERE SSN LIKE \"1%\"", "LIST PEOPLE BY SSN", "COUNT PEOPLE PER SSN", "MIN PEOPLE SSN"] {
        assert_eq!(run(&open, s).err().unwrap().code, "query.encrypted", "{}", s);
    }
    // Reads of a sensitive file are audited, one entry per record returned.
    let stored = store::Reader::get(e.db.store().as_ref(), store::ks::FILES, b"PEOPLE").unwrap().unwrap();
    let (mut row, def) = catalog::filerec::decode(b"PEOPLE", &stored).unwrap();
    row.sensitive = true;
    let mut s = e.db.session();
    s.write(store::ks::FILES, b"PEOPLE", catalog::filerec::encode(&row, def.as_ref()).as_bytes()).unwrap();
    drop(s);
    e.cat.reload().unwrap();
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let h = Guarded { deny: vec![], can_decrypt: true, audits: Mutex::new(vec![]) };
    e.eng.run(&snap.as_ref(), &st, &h, "tester", Input::Sentence("LIST PEOPLE NAME"), &Params::new(), &mut RunCtx::default()).unwrap();
    assert_eq!(h.audits.lock().unwrap().clone(), vec![("PEOPLE".to_string(), "p1".to_string()), ("PEOPLE".to_string(), "p2".to_string())]);
    // A count reads no record's content: nothing to audit; a not-sensitive file audits nothing.
    let h = Guarded { deny: vec![], can_decrypt: true, audits: Mutex::new(vec![]) };
    e.eng.run(&snap.as_ref(), &st, &h, "tester", Input::Sentence("LIST CUSTOMERS NAME"), &Params::new(), &mut RunCtx::default()).unwrap();
    assert!(h.audits.lock().unwrap().is_empty());
}


#[test]
fn results_render_as_json_csv_and_text() {
    let e = Env::shop();
    let r = e.q("LIST CUSTOMERS NAME TOTAL CREDIT TAGS SINCE WHERE ID IN [\"c03\", \"c04\"]");
    let j = r.to_json(0, 100);
    assert_eq!(j.num("row_count"), Some(2));
    let text = j.to_text();
    // Typed cells: a decimal is its text at the field's scale (never a JSON number), a date a string, a multivalued
    // field an array.
    assert!(text.contains("[\"c03\",\"Cust 03\",\"30.50\",[\"vip\",\"early\"],\"20200331\"]"), "{}", text);
    // the view for a person: the same result with the date in ISO, and the digits again with raw
    let shown = r.shown(false).to_json(0, 100).to_text();
    assert!(shown.contains("\"2020-03-31\"]") && !shown.contains("20200331"), "{}", shown);
    assert_eq!(r.shown(true).to_json(0, 100).to_text(), text);
    assert!(text.contains("\"name\":\"CREDIT\"") && text.contains("\"type\":\"number(2)\""), "{}", text);
    assert!(text.contains("\"totals\":[{\"column\":\"CREDIT\",\"function\":\"sum\",\"value\":\"71.00\"}]"), "{}", text);
    // CSV: quotes doubled, commas and line breaks quoted, several values joined.
    e.one("CUSTOMERS", "q1", &["Smith, \"Bob\"", "CA", "West", "2020-01-01", "5", "a\u{1e}b"]);
    let r = e.q("LIST CUSTOMERS NAME TAGS WHERE ID = \"q1\"");
    assert_eq!(r.to_csv(), "ID,NAME,TAGS\r\nq1,\"Smith, \"\"Bob\"\"\",a; b\r\n");
    // Text: width aware; long values wrap, never cut.
    let r = e.q("LIST CUSTOMERS NAME TAGS WHERE ID IN [\"c03\", \"q1\"]");
    let t = r.to_text(30);
    for line in t.lines() {
        assert!(line.chars().count() <= 30, "{:?}", line);
    }
    assert!(t.contains("Smith, \"Bob\"") || (t.contains("Smith,") && t.contains("\"Bob\"")), "{}", t);
    assert!(t.contains("2 record(s) listed"));
    let wide = r.to_text(200);
    assert!(wide.contains("Cust 03") && wide.lines().next().unwrap().contains("NAME"));
    // Numbers align right.
    let r = e.q("LIST CUSTOMERS CREDIT WHERE ID IN [\"c01\", \"c10\"] NO ID");
    let t = r.to_text(80);
    assert!(t.lines().any(|l| l.ends_with("10.50")) && t.lines().any(|l| l.ends_with("100.50")), "{}", t);
    // A selected list is reported.
    let t = e.q("COUNT ORDERS").to_text(80);
    assert!(t.contains("COUNT"));
    // The names in JSON are field names, never headings (a field has one name and its own heading).
    e.op(r#"{"op":"alter_field","file":"CUSTOMERS","name":"NAME","heading":"Who"}"#);
    let r2 = e.q("LIST CUSTOMERS NAME WHERE ID = \"c01\"");
    assert!(r2.to_json(0, 10).to_text().contains("\"name\":\"NAME\",\"heading\":\"Who\""));
}

#[test]
fn csv_writes_a_boolean_as_true_or_false_and_a_blank_as_blank() {
    use query::eval::Cell;
    use query::result::{ColMeta, ResultSet};
    let col = |n: &str, ty: &str| ColMeta { name: n.into(), heading: n.into(), ty: ty.into(), many: false };
    let t = |s: &str| Cell::Text(s.into());
    let r = ResultSet {
        columns: vec![col("ID", "text"), col("OK", "boolean"), col("N", "integer")],
        rows: vec![vec![t("a"), t("1"), t("1")], vec![t("b"), t("0"), t("0")], vec![t("c"), Cell::Null, t("")]],
        ..ResultSet::default()
    };
    assert_eq!(r.to_csv(), "ID,OK,N\r\na,true,1\r\nb,false,0\r\nc,,\r\n");
}

#[test]
fn a_database_made_by_conv_reads_back() {
    // `wmv conv` writes a `file/1` record with no fields, and records at keyspace 32 or so.
    let e = Env::empty();
    let mut s = e.db.session();
    s.write(store::ks::FILES, b"people", &catalog::filerec::bare("people", 40)).unwrap();
    s.write(40, b"p1", &rec(&["Ann", "40"])).unwrap();
    s.write(40, b"p2", &rec(&["Bob", "30"])).unwrap();
    drop(s);
    e.cat.reload().unwrap();
    let r = e.q("LIST people F1 F2 BY F2");
    assert_eq!(col(&r, "F1"), vec!["Bob", "Ann"]);
    assert_eq!(col(&e.q("COUNT people WHERE F2 > 35"), "COUNT"), vec!["1"]);
    // Describing it later changes nothing about its data.
    e.op(r#"{"op":"define_field","file":"people","name":"NAME","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"people","name":"AGE","pos":2,"type":"integer","indexed":true}"#);
    let r = e.q("LIST people NAME AGE BY AGE");
    assert_eq!(col(&r, "NAME"), vec!["Bob", "Ann"]);
    assert_eq!(e.cat.state().files["people"].row.ks, 40);
}

#[test]
fn the_catalog_describes_itself_as_json_schema() {
    let e = Env::shop();
    let st = e.cat.state();
    let doc = catalog::schema::describe(&st, &|f| f != "EMPLOYEES");
    let text = doc.to_text();
    assert!(!text.contains("\"EMPLOYEES\""), "a file the caller may not read is not described");
    assert!(text.contains("\"time_zone\":\"UTC\""));
    assert!(text.contains("https://json-schema.org/draft/2020-12/schema"));
    // The relationships and their reverse names.
    assert!(text.contains("\"reverse\":\"ORDERS_PLACED\"") && text.contains("\"cardinality\":\"many-to-one\""));
    let files = match doc.get("files") {
        Some(Json::Arr(a)) => a.clone(),
        _ => panic!(),
    };
    let customers = files.iter().find(|f| f.str("name") == Some("CUSTOMERS")).unwrap();
    let rev = match customers.get("reverse_relationships") {
        Some(Json::Arr(a)) => a.iter().filter_map(|r| r.str("name")).collect::<Vec<_>>(),
        _ => panic!(),
    };
    assert!(rev.contains(&"ORDERS_PLACED") && rev.contains(&"ORDERS_SHIPPED"));
    // A file with no definition is listed, undefined.
    let plain = files.iter().find(|f| f.str("name") == Some("plain")).unwrap();
    assert_eq!(plain.boolean("defined"), Some(false));
    // Multivalued fields are arrays in the schema.
    assert!(text.contains("\"TAGS\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}"), "{}", text);
}

#[test]
fn text_output_with_breaks_and_totals_never_wraps_a_label_letter_by_letter() {
    let e = Env::shop();
    let r = e.q("LIST ORDERS AMOUNT STATUS WHERE ID LIKE \"o00%\" BREAK ON STATUS TOTAL AMOUNT");
    for width in [12, 20, 24, 30, 40, 60, 80, 120] {
        let t = r.to_text(width);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines.iter().any(|l| l.trim_start().starts_with("TOTAL")), "{} wide:\n{}", width, t);
        for st in ["CLOSED", "OPEN", "SHIPPED"] {
            assert!(lines.iter().any(|l| l.trim_start().starts_with(&format!("total {}", st))), "{} wide, {}:\n{}", width, st, t);
        }
        // No line holds a lone letter of a label (the wrap that used to give TO / TA / L).
        assert!(!lines.iter().any(|l| matches!(l.trim(), "TO" | "TA" | "L" | "T" | "O")), "{} wide:\n{}", width, t);
        // (Narrower than the labels plus four columns of four, a line must run over.)
        if width >= 40 {
            assert!(lines.iter().all(|l| l.chars().count() <= width), "{} wide:\n{}", width, t);
        }
    }
    // The same with the id suppressed, so the label sits in a data column.
    let r = e.q("LIST ORDERS NO ID STATUS AMOUNT WHERE ID LIKE \"o00%\" BREAK ON STATUS TOTAL AMOUNT");
    for width in [20, 40] {
        let t = r.to_text(width);
        assert!(t.lines().any(|l| l.trim_start().starts_with("TOTAL")), "{}", t);
    }
}

/// I1: in a query tree the key `ids` absent or null means no restriction (every record); an empty
/// list means no records, never all; a list is exactly those records.
#[test]
fn a_tree_ids_absent_or_null_is_all_and_an_empty_list_is_none() {
    let e = Env::shop();
    let all = e.q("LIST ORDERS").row_count;
    assert!(all > 3);
    let count = |tree: &str| -> u64 {
        let j = text::json::parse(tree).unwrap();
        e.run_both(Input::Tree(&j), &Params::new(), &query::OpenHost).0.row_count
    };
    assert_eq!(count(r#"{"verb":"list","file":"ORDERS"}"#), all, "absent");
    assert_eq!(count(r#"{"verb":"list","file":"ORDERS","ids":null}"#), all, "null");
    assert_eq!(count(r#"{"verb":"list","file":"ORDERS","ids":[]}"#), 0, "[] is none");
    assert_eq!(count(r#"{"verb":"list","file":"ORDERS","ids":["o001","o002"]}"#), 2, "a list");
    assert_eq!(count(r#"{"verb":"list","file":"ORDERS","ids":["o001","nosuch"]}"#), 1, "an unknown id names nothing");
    // a list of anything but strings is refused, not read as all
    for bad in [r#"{"verb":"list","file":"ORDERS","ids":[1]}"#, r#"{"verb":"list","file":"ORDERS","ids":"o001"}"#] {
        let j = text::json::parse(bad).unwrap();
        assert!(query::Query::from_json(&j).is_err(), "{}", bad);
    }
    // the sentence parser: no ids is null in its tree; typed ids are a list; [] has no sentence
    let q = query::parse::parse("LIST ORDERS").unwrap();
    assert!(q.to_json().to_text().contains(r#""ids":null"#));
    let q = query::parse::parse("LIST ORDERS \"o001\"").unwrap();
    assert!(q.to_json().to_text().contains(r#""ids":["o001"]"#));
    let j = text::json::parse(r#"{"verb":"list","file":"ORDERS","ids":[]}"#).unwrap();
    assert_eq!(query::render::sentence_of_tree(&j).unwrap_err().code, "query.not_expressible");
}
