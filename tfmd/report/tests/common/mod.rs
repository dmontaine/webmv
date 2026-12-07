// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A small shop in a real database: customers, orders with a group of lines, people with encrypted fields.
#![allow(dead_code)]

use catalog::Catalog;
use crypto::SecretKey;
use query::{Engine, Host, OpenHost};
use report::doc::{Content, Doc};
use report::model::{Report, SavedQuery};
use report::{ReportError, RunEnv, RunOpts};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);

pub struct Env {
    pub dir: PathBuf,
    pub db: db::Database,
    pub cat: Arc<Catalog>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn rec(fields: &[&str]) -> Vec<u8> {
    fields.join("\u{1d}").into_bytes()
}

/// A multi-valued field's value.
pub fn vm(values: &[&str]) -> String {
    values.join("\u{1e}")
}

/// What `Host` says for a caller who may read everything and decrypt `can_decrypt`.
pub struct Guarded {
    pub can_decrypt: bool,
}

impl Host for Guarded {
    fn may_read(&self, _file: &str) -> bool {
        true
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
    fn audit_read(&self, _file: &str, _id: &[u8], _fields: &[u32]) -> bool {
        true
    }
}

impl Env {
    pub fn empty() -> Env {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/tfmd-rep-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let cat = db.catalog().clone();
        Env { dir, db, cat }
    }

    pub fn op(&self, j: &str) {
        let v = json::parse(j).unwrap_or_else(|e| panic!("bad test json {}: {}", j, e));
        self.cat.apply("tester", "local", &v).unwrap_or_else(|e| panic!("{} failed: {}", j, e));
    }

    pub fn put(&self, file: &str, recs: &[(&str, Vec<u8>)]) {
        let ks = self.cat.state().files[file].row.ks;
        let mut s = self.db.session();
        s.begin();
        for (id, data) in recs {
            s.write(ks, id.as_bytes(), data).unwrap_or_else(|e| panic!("write {} {}: {}", file, id, e));
        }
        s.commit().unwrap_or_else(|e| panic!("commit {}: {}", file, e));
    }

    /// CUSTOMERS c1 Acme Tools (West), c2 Blue Fox (East), c3 Cyan Co (West, no orders); ORDERS o1..o5 with
    /// lines (group LINES: ITEM, QTY, PRICE) and a second group NOTES (TAG, NQTY) left empty.
    pub fn shop() -> Env {
        let e = Env::empty();
        e.op(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"REGION","pos":2,"type":"text"}"#);
        e.put("CUSTOMERS", &[("c1", rec(&["Acme Tools", "West"])), ("c2", rec(&["Blue Fox", "East"])), ("c3", rec(&["Cyan Co", "West"]))]);
        e.op(r#"{"op":"create_file","file":"ORDERS"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"ORDER_DATE","pos":2,"type":"date"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":3,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":4,"type":"number(2)"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"ITEM","pos":5,"type":"text","shape":"multi","group":"LINES"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"QTY","pos":6,"type":"integer","shape":"multi","group":"LINES"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"PRICE","pos":7,"type":"number(2)","shape":"multi","group":"LINES"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"TAG","pos":8,"type":"text","shape":"multi","group":"NOTES"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"NQTY","pos":9,"type":"integer","shape":"multi","group":"NOTES"}"#);
        let order = |c: &str, d: &str, s: &str, a: &str, items: &[&str], qty: &[&str], price: &[&str]| rec(&[c, d, s, a, &vm(items), &vm(qty), &vm(price), "", ""]);
        e.put(
            "ORDERS",
            &[
                ("o1", order("c1", "2026-04-01", "OPEN", "100.00", &["Widget", "Gadget"], &["2", "1"], &["25.00", "50.00"])),
                ("o2", order("c1", "2026-04-09", "PAID", "250.50", &["Bolt", "Panel"], &["10", "3"], &["1.50", "78.50"])),
                ("o3", order("c2", "2026-04-10", "OPEN", "75.25", &["Hinge"], &["1"], &["75.25"])),
                ("o4", order("c2", "2026-04-12", "PAID", "20.00", &[], &[], &[])),
                ("o5", order("c1", "2026-05-02", "OPEN", "10.00", &["Glue"], &["4"], &["2.50"])),
            ],
        );
        e
    }

    /// PEOPLE with an encrypted SSN (text) and an encrypted SALARY (number).
    pub fn with_people(self) -> Env {
        self.op(r#"{"op":"create_file","file":"PEOPLE"}"#);
        self.op(r#"{"op":"define_field","file":"PEOPLE","name":"NAME","pos":1,"type":"text"}"#);
        self.op(r#"{"op":"define_field","file":"PEOPLE","name":"SSN","pos":2,"type":"text","encrypted":true}"#);
        self.op(r#"{"op":"define_field","file":"PEOPLE","name":"SALARY","pos":3,"type":"number(2)","encrypted":true}"#);
        self.op(r#"{"op":"define_field","file":"PEOPLE","name":"AGE","pos":4,"type":"integer"}"#);
        self.put_stored("PEOPLE", &[("p1", rec(&["Ann", "111-22-3333", "1000.00", "40"])), ("p2", rec(&["Bob", "444-55-6666", "2500.50", "30"]))]);
        self
    }

    /// Test data at ENCRYPTED positions: plain text stored as it is (these tests model encryption as stored text masked by the
    /// host's `present`).  The storage backstop (DF-8 B1) refuses plain text through a session, so this commits the batch below the
    /// transaction layer (`Session::put_raw`, B6's door: DF-16 closed `Database::commit` to user keyspaces); for files with no
    /// index.  It leaves plain text at an encrypted position in a keyed database (the S10 / DF-13 state).
    pub fn put_stored(&self, file: &str, recs: &[(&str, Vec<u8>)]) {
        assert!(self.cat.state().files[file].def.as_ref().map_or(true, |d| d.indexes.is_empty()), "{} has an index: put_raw does no index upkeep", file);
        let ks = self.cat.state().files[file].row.ks;
        let mut s = self.db.session();
        s.begin();
        for (id, data) in recs {
            s.put_raw(ks, id.as_bytes(), Some(data)).unwrap_or_else(|e| panic!("put {}: {}", file, e));
        }
        s.commit().unwrap_or_else(|e| panic!("commit {}: {}", file, e));
    }

    pub fn run_with(&self, report: &str, saved: Option<&str>, given: &[(&str, &str)], host: &dyn Host) -> Result<Doc, ReportError> {
        let rep = Report::from_json(&json::parse(report).unwrap()).unwrap_or_else(|e| panic!("{}", e));
        let sq = saved.map(|s| SavedQuery::from_json(&json::parse(s).unwrap()));
        let given: Vec<(String, String)> = given.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let params = report::params::typed(&report::params::declared(&rep, sq.as_ref()), &given).map_err(|m| ReportError { code: "report.params", message: m })?;
        self.run_report(&rep, sq.as_ref(), &params, host)
    }

    pub fn run_report(&self, rep: &Report, sq: Option<&SavedQuery>, params: &query::Params, host: &dyn Host) -> Result<Doc, ReportError> {
        let st = self.cat.state();
        let snap = self.db.store().snapshot().unwrap();
        let engine = Engine::new();
        let env = RunEnv { rd: &snap.as_ref(), st: &st, host, engine: &engine, owner: "tester" };
        report::run(&env, rep, sq, params, &RunOpts { today: Some("2026-11-24".into()), ..RunOpts::default() })
    }

    pub fn run(&self, report: &str, saved: Option<&str>, given: &[(&str, &str)]) -> Result<Doc, ReportError> {
        self.run_with(report, saved, given, &OpenHost)
    }

    pub fn default_doc(&self, file: &str, host: &dyn Host) -> Doc {
        let rep = report::default::default_report(&self.cat.state(), host, file).unwrap();
        self.run_report(&rep, None, &query::Params::new(), host).unwrap()
    }
}

/// Every row of the body as `band | cell | cell`, the page numbers as 1 of 1.
pub fn dump(doc: &Doc) -> Vec<String> {
    let mut out = Vec::new();
    for b in &doc.body {
        for r in &b.rows {
            let cells: Vec<String> = r.iter().map(|c| if matches!(c.content, Content::Rule) { "-----".to_string() } else { c.text(1, 1) }).collect();
            out.push(format!("{} | {}", b.kind.class(), cells.join(" | ")));
        }
    }
    out
}

pub fn parse(t: &str) -> Json {
    json::parse(t).unwrap()
}
