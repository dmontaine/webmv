// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A small shop in a real database (SQLCipher file, journals, indexes), and a way to run every
//! query twice - with its indexes and without - asserting identical answers.
#![allow(dead_code)]

use catalog::Catalog;
use crypto::SecretKey;
use query::{Engine, Host, Input, OpenHost, Output, Params, QueryError, ResultSet, RunCtx};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use text::json::{self, Json};

static N: AtomicU32 = AtomicU32::new(0);
pub static BOTH_RUNS: AtomicU32 = AtomicU32::new(0);

pub struct Env {
    pub dir: PathBuf,
    pub db: db::Database,
    pub cat: Arc<Catalog>,
    pub eng: Engine,
}

pub fn rec(fields: &[&str]) -> Vec<u8> {
    fields.join("\u{1d}").into_bytes()
}

impl Env {
    pub fn empty() -> Env {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/tfmd-q-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap();
        let cat = db.catalog().clone();
        Env { dir, db, cat, eng: Engine::new() }
    }

    pub fn op(&self, j: &str) {
        let v = json::parse(j).unwrap_or_else(|e| panic!("bad test json {}: {}", j, e));
        self.cat.apply("tester", "local", &v).unwrap_or_else(|e| panic!("{} failed: {}", j, e));
    }

    pub fn ks(&self, file: &str) -> u32 {
        self.cat.state().files[file].row.ks
    }

    /// Writes many records in one transaction.
    pub fn put(&self, file: &str, recs: &[(String, Vec<u8>)]) {
        let ks = self.ks(file);
        let mut s = self.db.session();
        s.begin();
        for (id, data) in recs {
            s.write(ks, id.as_bytes(), data).unwrap_or_else(|e| panic!("write {} {}: {}", file, id, e));
        }
        s.commit().unwrap_or_else(|e| panic!("commit {}: {}", file, e));
    }

    /// Test data at an ENCRYPTED position: plain text stored as it is (these tests model encryption as stored text masked by the
    /// host's `present`).  The storage backstop (DF-8 B1) refuses plain text through a session, so this commits the batch below the
    /// transaction layer (`Session::put_raw`, B6's door: DF-16 closed `Database::commit` to user keyspaces); for files with no
    /// index.  It leaves plain text at an encrypted position in a keyed database (the S10 / DF-13 state).
    pub fn one_stored(&self, file: &str, id: &str, fields: &[&str]) {
        assert!(self.cat.state().files[file].def.as_ref().map_or(true, |d| d.indexes.is_empty()), "{} has an index: put_raw does no index upkeep", file);
        let mut s = self.db.session();
        s.begin();
        s.put_raw(self.ks(file), id.as_bytes(), Some(&rec(fields))).unwrap_or_else(|e| panic!("put {}: {}", file, e));
        s.commit().unwrap_or_else(|e| panic!("commit {}: {}", file, e));
    }

    pub fn one(&self, file: &str, id: &str, fields: &[&str]) {
        self.put(file, &[(id.to_string(), rec(fields))]);
    }

    /// The shop: customers, products, suppliers, countries, orders (with a group of lines),
    /// employees, and a file with no definition.
    pub fn shop() -> Env {
        let e = Env::empty();
        e.op(r#"{"op":"create_file","file":"COUNTRIES"}"#);
        e.op(r#"{"op":"define_field","file":"COUNTRIES","name":"CODE","pos":1,"type":"text","unique":true}"#);
        e.op(r#"{"op":"define_field","file":"COUNTRIES","name":"TITLE","pos":2,"type":"text"}"#);
        e.put("COUNTRIES", &[("1".into(), rec(&["US", "United States"])), ("2".into(), rec(&["CA", "Canada"]))]);
        e.op(r#"{"op":"create_file","file":"SUPPLIERS"}"#);
        e.op(r#"{"op":"define_field","file":"SUPPLIERS","name":"NAME","pos":1,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"SUPPLIERS","name":"COUNTRY","pos":2,"type":"ref","ref":{"file":"COUNTRIES","key":["CODE"],"reverse":"COUNTRIES_SUPPLIERS"}}"#);
        e.put("SUPPLIERS", &[("s1".into(), rec(&["Acme", "US"])), ("s2".into(), rec(&["Maple", "CA"])), ("s3".into(), rec(&["Zenith", "US"]))]);
        e.op(r#"{"op":"create_file","file":"PRODUCTS"}"#);
        e.op(r#"{"op":"define_field","file":"PRODUCTS","name":"TITLE","pos":1,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"PRODUCTS","name":"SUPPLIER","pos":2,"type":"ref","ref":{"file":"SUPPLIERS","reverse":"SUPPLIERS_SUPPLIES"}}"#);
        e.op(r#"{"op":"define_field","file":"PRODUCTS","name":"PRICE","pos":3,"type":"number(2)","indexed":true}"#);
        let prods: Vec<(String, Vec<u8>)> = (1..=10).map(|i| (format!("p{}", i), rec(&[&format!("Product {}", i), &format!("s{}", i % 3 + 1), &format!("{}.50", i * 3)]))).collect();
        e.put("PRODUCTS", &prods);
        e.op(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text","description":"full name"}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"STATE","pos":2,"type":"text","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"REGION","pos":3,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"SINCE","pos":4,"type":"date","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"CREDIT","pos":5,"type":"number(2)","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"TAGS","pos":6,"type":"text","shape":"multi","indexed":true}"#);
        let states = ["CA", "NY", "TX", "WA"];
        let custs: Vec<(String, Vec<u8>)> = (1..=40)
            .map(|i| {
                let st = states[i % 4];
                let region = match st {
                    "CA" | "WA" => "West",
                    "NY" => "East",
                    _ => "South",
                };
                let since = catalog::value::format_date(catalog::value::days_from_civil(2020, 1, 1) + i as i64 * 30);
                let tags = if i % 3 == 0 {
                    "vip\u{1e}early"
                } else if i % 5 == 0 {
                    "early"
                } else {
                    ""
                };
                (format!("c{:02}", i), rec(&[&format!("Cust {:02}", i), st, region, &since, &format!("{}.50", i * 10), tags]))
            })
            .collect();
        e.put("CUSTOMERS", &custs);
        e.op(r#"{"op":"create_file","file":"ORDERS"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"ORDER_DATE","pos":2,"type":"date","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":3,"type":"number(2)","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":4,"type":"text","indexed":true}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"ITEMS","pos":5,"type":"ref","shape":"multi","group":"LINES","ref":{"file":"PRODUCTS","reverse":"PRODUCTS_ORDERED"}}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"QTY","pos":6,"type":"integer","shape":"multi","group":"LINES"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":7,"type":"text","ci":true}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"SHIP_TO","pos":8,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_SHIPPED"}}"#);
        let base = catalog::value::days_from_civil(2026, 1, 1);
        let orders: Vec<(String, Vec<u8>)> = (1..=200)
            .map(|i| {
                let cust = match i {
                    198 => "".to_string(),
                    199 | 200 => "zz".to_string(),
                    _ => format!("c{:02}", (i * 7) % 40 + 1),
                };
                let mut amount = format!("{}.{:02}", 5 + (i % 17) * 12, (i * 25) % 100);
                let mut date = catalog::value::format_date(base + i as i64);
                if i == 150 {
                    amount = "n/a".into();
                }
                if i == 151 {
                    date = "bad-date".into();
                }
                let status = ["OPEN", "SHIPPED", "CLOSED"][i % 3];
                let n = i % 4;
                let items: Vec<String> = (0..n).map(|k| format!("p{}", (i + k) % 10 + 1)).collect();
                let qty: Vec<String> = (0..n).map(|k| format!("{}", k + 1)).collect();
                let note = if i % 10 == 0 { "Rush" } else { "" };
                let ship = if i % 5 == 0 { format!("c{:02}", i % 40 + 1) } else { String::new() };
                (format!("o{:03}", i), rec(&[&cust, &date, &amount, status, &items.join("\u{1e}"), &qty.join("\u{1e}"), note, &ship]))
            })
            .collect();
        e.put("ORDERS", &orders);
        e.op(r#"{"op":"create_file","file":"EMPLOYEES"}"#);
        e.op(r#"{"op":"define_field","file":"EMPLOYEES","name":"NAME","pos":1,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"EMPLOYEES","name":"MANAGER","pos":2,"type":"ref","ref":{"file":"EMPLOYEES","reverse":"REPORTS"}}"#);
        e.put(
            "EMPLOYEES",
            &[
                ("e1".into(), rec(&["Ann", ""])),
                ("e2".into(), rec(&["Bob", "e1"])),
                ("e3".into(), rec(&["Cy", "e1"])),
                ("e4".into(), rec(&["Di", "e2"])),
                ("e5".into(), rec(&["Ed", "e4"])),
            ],
        );
        // A file nobody described: positions only. The row is what `wmv conv` writes.
        let mut s = e.db.session();
        let ks = e.cat.state().files.values().map(|m| m.row.ks).max().unwrap() + 1;
        s.write(store::ks::FILES, b"plain", &catalog::filerec::bare("plain", ks)).unwrap();
        s.begin();
        for (id, f) in [("r1", ["a", "10", "x\u{1e}y\u{1f}z"]), ("r2", ["b", "9", "q"]), ("r3", ["c", "100", ""]), ("r4", ["", "abc", "w"])] {
            s.write(ks, id.as_bytes(), &rec(&f)).unwrap();
        }
        s.commit().unwrap();
        drop(s);
        e.cat.reload().unwrap();
        e
    }

    /// Runs the sentence with the indexes and without, asserts the same answer, returns it.
    pub fn q(&self, sentence: &str) -> ResultSet {
        self.qp(sentence, &Params::new()).0
    }

    pub fn qp(&self, sentence: &str, params: &Params) -> (ResultSet, Output) {
        self.run_both(Input::Sentence(sentence), params, &OpenHost)
    }

    pub fn run_both(&self, input: Input, params: &Params, host: &dyn Host) -> (ResultSet, Output) {
        let st = self.cat.state();
        let with = {
            let snap = self.db.store().snapshot().unwrap();
            self.eng.run(&snap.as_ref(), &st, host, "tester", Input::clone_of(&input), params, &mut RunCtx::default())
        };
        let without = {
            let snap = self.db.store().snapshot().unwrap();
            let mut ctx = RunCtx { no_indexes: true, ..RunCtx::default() };
            self.eng.run(&snap.as_ref(), &st, host, "tester", Input::clone_of(&input), params, &mut ctx)
        };
        BOTH_RUNS.fetch_add(1, Ordering::SeqCst);
        match (with, without) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a.result.rows, b.result.rows, "rows differ with and without indexes");
                assert_eq!(a.result.totals.len(), b.result.totals.len());
                assert_eq!(a.result.row_count, b.result.row_count);
                assert!(b.indexes_used.is_empty(), "the run without indexes used one: {:?}", b.indexes_used);
                let ca: Vec<&str> = a.result.columns.iter().map(|c| c.name.as_str()).collect();
                let cb: Vec<&str> = b.result.columns.iter().map(|c| c.name.as_str()).collect();
                assert_eq!(ca, cb);
                (a.result.clone(), a)
            }
            (Err(a), Err(b)) => panic!("both runs failed: {} / {}", a, b),
            (a, b) => panic!("the runs disagree: with {:?}, without {:?}", a.map(|o| o.result.rows.len()).map_err(|e| e.to_string()), b.map(|o| o.result.rows.len()).map_err(|e| e.to_string())),
        }
    }

    pub fn err(&self, sentence: &str) -> QueryError {
        self.err_p(sentence, &Params::new())
    }

    pub fn err_p(&self, sentence: &str, params: &Params) -> QueryError {
        let st = self.cat.state();
        let snap = self.db.store().snapshot().unwrap();
        match self.eng.run(&snap.as_ref(), &st, &OpenHost, "tester", Input::Sentence(sentence), params, &mut RunCtx::default()) {
            Ok(o) => panic!("{:?} should have been refused; it gave {} rows", sentence, o.result.rows.len()),
            Err(e) => e,
        }
    }

    pub fn plan(&self, sentence: &str) -> Json {
        let st = self.cat.state();
        let snap = self.db.store().snapshot().unwrap();
        self.eng.explain(&snap.as_ref(), &st, &OpenHost, "tester", Input::Sentence(sentence), &Params::new(), &RunCtx::default()).unwrap_or_else(|e| panic!("{}: {}", sentence, e))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // The count of queries run both ways so far in this test binary (read with --nocapture).
        eprintln!("BOTH_RUNS {}", BOTH_RUNS.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `Input` is borrowed data: this copies the borrow, not the data.
pub trait CloneOf {
    fn clone_of(i: &Self) -> Self;
}
impl CloneOf for Input<'_> {
    fn clone_of(i: &Self) -> Self {
        match i {
            Input::Sentence(s) => Input::Sentence(s),
            Input::Tree(t) => Input::Tree(t),
        }
    }
}

/// Every cell of a column, as text, flattened.
pub fn col(rs: &ResultSet, name: &str) -> Vec<String> {
    let i = rs.columns.iter().position(|c| c.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| panic!("no column {} in {:?}", name, rs.columns.iter().map(|c| &c.name).collect::<Vec<_>>()));
    rs.rows
        .iter()
        .map(|r| {
            let mut v = Vec::new();
            r[i].flat(&mut v);
            v.join(",")
        })
        .collect()
}

pub fn ids(rs: &ResultSet) -> Vec<String> {
    col(rs, "ID")
}

pub fn param(items: &[(&str, Json)]) -> Params {
    items.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

pub fn s(x: &str) -> Json {
    Json::Str(x.to_string())
}
