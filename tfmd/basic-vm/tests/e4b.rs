// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! E4b: computed fields (virtual and stored, through the VM as the evaluator), the blind index
//! on an encrypted field, and saved select lists, against a real database.
mod common;

use basic_compile::Deployment;
use basic_vm::harness::MemDb;
use basic_vm::*;
use crypto::SecretKey;
use query::{Engine, Host, Input, OpenHost, Output, Params, QueryError, ResultSet, RunCtx};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;
use text::json;

static N: AtomicU32 = AtomicU32::new(0);
static ONCE: Once = Once::new();

fn evaluator_with(dep: Deployment) {
    // One process-wide evaluator: every test installs the same one, with the programs they call.
    ONCE.call_once(|| {});
    basic_vm::computed::install(dep);
}

struct Env {
    dir: PathBuf,
    master: SecretKey,
    db: db::Database,
    eng: Engine,
}

fn rec(fields: &[&str]) -> Vec<u8> {
    fields.join("\u{1d}").into_bytes()
}

impl Env {
    fn new() -> Env {
        // (names stage 6: a formula calls only the `safe function`s of a module, so the two functions are a module's)
        let mut dep = Deployment::new();
        let module = "safe function double(n)\n   return n * 2\nend function\n\nsafe function spin(n)\n   for i = 1 to 2000000000\n   next i\n   return n\nend function\n";
        dep.set_sources(std::sync::Arc::new(std::collections::BTreeMap::from([("fns".to_string(), module.to_string())])));
        evaluator_with(dep);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/tfmd-e4b-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let master = SecretKey::generate();
        let db = db::Database::create(&dir.join("t"), &master).unwrap();
        Env { dir, master, db, eng: Engine::new() }
    }

    /// Closes the database and opens it again (a new engine, no memory of anything).
    fn restart(&mut self) {
        let placeholder = db::Database::create(&self.dir.join("placeholder"), &self.master).unwrap();
        let old = std::mem::replace(&mut self.db, placeholder);
        drop(old);
        self.db = db::Database::open(&self.dir.join("t"), &self.master).unwrap();
        self.eng = Engine::new();
    }

    fn try_op(&self, j: &str) -> Result<json::Json, catalog::Error> {
        self.db.catalog().apply("tester", "local", &json::parse(j).unwrap_or_else(|e| panic!("bad json {}: {}", j, e)))
    }

    fn op(&self, j: &str) {
        self.try_op(j).unwrap_or_else(|e| panic!("{} failed: {}", j, e));
    }

    fn ks(&self, file: &str) -> u32 {
        self.db.catalog().state().files[file].row.ks
    }

    fn put(&self, file: &str, id: &str, data: Vec<u8>) {
        let mut s = self.db.session();
        s.write(self.ks(file), id.as_bytes(), &data).unwrap_or_else(|e| panic!("write {} {}: {}", file, id, e));
    }

    fn raw(&self, file: &str, id: &str) -> String {
        let mut s = self.db.session();
        String::from_utf8(s.read(self.ks(file), id.as_bytes()).unwrap().unwrap()).unwrap()
    }

    fn items() -> Env {
        let e = Env::new();
        e.op(r#"{"op":"create_file","file":"ITEMS"}"#);
        e.op(r#"{"op":"define_field","file":"ITEMS","name":"QTY","pos":1,"type":"integer"}"#);
        e.op(r#"{"op":"define_field","file":"ITEMS","name":"PRICE","pos":2,"type":"number(2)"}"#);
        e.op(r#"{"op":"define_field","file":"ITEMS","name":"NAME","pos":3,"type":"text"}"#);
        for i in 1..=12 {
            e.put("ITEMS", &format!("i{:02}", i), rec(&[&format!("{}", i % 5 + 1), &format!("{}.25", i * 3), &format!("item {}", i)]));
        }
        e
    }

    fn run(&self, host: &dyn Host, sentence: &str, no_index: bool) -> Result<Output, QueryError> {
        let st = self.db.catalog().state();
        let snap = self.db.store().snapshot().unwrap();
        let mut ctx = RunCtx { no_indexes: no_index, ..RunCtx::default() };
        self.eng.run(&snap.as_ref(), &st, host, "tester", Input::Sentence(sentence), &Params::new(), &mut ctx)
    }

    /// With the indexes and without: the same rows. Returns the first run.
    fn q(&self, sentence: &str) -> Output {
        self.q_host(&OpenHost, sentence)
    }

    fn q_host(&self, host: &dyn Host, sentence: &str) -> Output {
        let a = self.run(host, sentence, false).unwrap_or_else(|e| panic!("{}: {}", sentence, e));
        let b = self.run(host, sentence, true).unwrap_or_else(|e| panic!("{} (no index): {}", sentence, e));
        assert_eq!(a.result.rows, b.result.rows, "rows differ with and without indexes: {}", sentence);
        assert!(b.indexes_used.is_empty());
        a
    }

}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn col(rs: &ResultSet, name: &str) -> Vec<String> {
    let i = rs.columns.iter().position(|c| c.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| panic!("no column {}", name));
    rs.rows
        .iter()
        .map(|r| {
            let mut v = Vec::new();
            r[i].flat(&mut v);
            v.join(",")
        })
        .collect()
}

/// A BASIC program run against the database; its output.
fn basic(e: &Env, src: &str) -> String {
    let mut vm = common::build_vm(src);
    vm.set_db(DbContext { db: e.db.txn().clone(), session: e.db.session(), catalog: e.db.catalog().clone() });
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    match vm.run() {
        Ok(Outcome::Finished) => buf.text(),
        other => panic!("the program did not finish: {:?} {}", other, buf.text()),
    }
}

// ---- virtual computed fields -------------------------------------------------------------

#[test]
fn a_virtual_computed_field_equals_the_expression_run_in_basic() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"TOT","type":"number","computed":{"expr":"QTY * PRICE","mode":"virtual"}}"#);
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"LABEL","type":"text","computed":{"expr":"upcase(NAME) : '-' : @ID"}}"#);
    let out = e.q("LIST ITEMS TOT LABEL BY ID");
    let totals = col(&out.result, "TOT");
    let labels = col(&out.result, "LABEL");
    assert_eq!(totals.len(), 12);
    for (n, id) in (1..=12).map(|i| (i, format!("i{:02}", i))) {
        let src = format!(
            "open 'ITEMS' to f else print 'no file' ; stop\nread r from f, '{id}' else print 'no record' ; stop\nqty = r<1> ; price = r<2> ; name = r<3>\nprint qty * price\nprint upcase(name) : '-' : '{id}'\n",
            id = id
        );
        let o = basic(&e, &src);
        let lines: Vec<&str> = o.lines().collect();
        assert_eq!(lines[0], totals[n - 1], "TOT of {} (BASIC said {})", id, lines[0]);
        assert_eq!(lines[1], labels[n - 1], "LABEL of {}", id);
    }
    // Usable in WITH and BY, with and without indexes (a virtual field has none).
    let big = e.q("LIST ITEMS TOT WHERE TOT > 40 BY TOT DESC");
    let vals: Vec<f64> = col(&big.result, "TOT").iter().map(|v| v.parse().unwrap()).collect();
    assert!(!vals.is_empty() && vals.windows(2).all(|w| w[0] >= w[1]) && vals.iter().all(|v| *v > 40.0), "{:?}", vals);
    let n_big = (1..=12).filter(|i| ((i % 5 + 1) as f64) * (*i as f64 * 3.0 + 0.25) > 40.0).count();
    assert_eq!(vals.len(), n_big);
    // A default LIST shows it, and the catalog document describes it.
    assert!(e.q("LIST ITEMS").result.columns.iter().any(|c| c.name == "TOT"));
    let doc = catalog::schema::describe(&e.db.catalog().state(), &|_| true).to_text();
    assert!(doc.contains("\"computed\"") && doc.contains("QTY * PRICE"), "{}", doc);
    // A fixed scale shows with its scale; a date result is read through its type.
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"TAX","type":"number(2)","computed":{"expr":"QTY * PRICE / 10"}}"#);
    assert!(col(&e.q("LIST ITEMS TAX BY ID").result, "TAX").iter().all(|v| v.split_once('.').is_some_and(|(_, f)| f.len() == 2)));
    // A computed field that reads another virtual one.
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"DOUBLE_TOT","type":"number","computed":{"expr":"TOT * 2"}}"#);
    let d = col(&e.q("LIST ITEMS TOT DOUBLE_TOT BY ID").result, "DOUBLE_TOT");
    assert_eq!(d[0].parse::<f64>().unwrap(), totals[0].parse::<f64>().unwrap() * 2.0);
}

#[test]
fn an_expression_that_does_not_compile_blocks_the_change_with_the_diagnostic() {
    let e = Env::items();
    let before = e.db.catalog().state().version;
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"number","computed":{"expr":"QTY * NOSUCH"}}"#).unwrap_err().to_string();
    assert!(err.contains("unknown field") && err.contains("NOSUCH"), "{}", err);
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"number","computed":{"expr":"QTY * (PRICE"}}"#).unwrap_err().to_string();
    assert!(err.contains("B0"), "the BASIC diagnostic of the unclosed bracket: {}", err);
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"number","computed":{"expr":"QTY +"}}"#).unwrap_err().to_string();
    assert!(err.contains("B0"), "the BASIC diagnostic: {}", err);
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"text","computed":{"expr":"getenv('HOME')"}}"#).unwrap_err().to_string();
    assert!(err.contains("getenv") && err.contains("not allowed"), "{}", err);
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"text","computed":{"expr":"QTY ; 1"}}"#).unwrap_err().to_string();
    // (a `;` is not an expression's: the BASIC diagnostic of the statement it starts says so)
    assert!(err.contains("does not compile") && err.contains("B0"), "{}", err);
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"BAD","type":"number","computed":{"expr":"BAD + 1"}}"#).unwrap_err().to_string();
    assert!(err.contains("BAD"), "{}", err);
    assert_eq!(e.db.catalog().state().version, before, "nothing changed");
    assert!(e.db.catalog().state().files["ITEMS"].def.as_ref().unwrap().field("BAD").is_none());
}

#[test]
fn dependencies_are_tracked_a_rename_follows_a_drop_is_refused() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"TOT","type":"number","computed":{"expr":"QTY * PRICE"}}"#);
    let err = e.try_op(r#"{"op":"drop_field","file":"ITEMS","name":"QTY"}"#).unwrap_err().to_string();
    assert!(err.contains("TOT"), "{}", err);
    let before = col(&e.q("LIST ITEMS TOT BY ID").result, "TOT");
    e.op(r#"{"op":"alter_field","file":"ITEMS","name":"QTY","rename":"COUNT_OF"}"#);
    let st = e.db.catalog().state();
    let f = st.files["ITEMS"].def.as_ref().unwrap().field("TOT").unwrap();
    assert_eq!(f.computed.as_ref().unwrap().expr, "COUNT_OF * PRICE", "the expression was rewritten");
    assert_eq!(col(&e.q("LIST ITEMS TOT BY ID").result, "TOT"), before);
    // A field dropped from under an expression is refused too.
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"COST","type":"number(2)","pos":9}"#);
    e.op(r#"{"op":"alter_field","file":"ITEMS","name":"TOT","computed":{"expr":"COUNT_OF * COST"}}"#);
    let err = e.try_op(r#"{"op":"drop_field","file":"ITEMS","name":"COST"}"#).unwrap_err().to_string();
    assert!(err.contains("COST") && err.contains("TOT"), "{}", err);
    // A cycle is refused.
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"A1","type":"number","computed":{"expr":"COUNT_OF + 1"}}"#);
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"A2","type":"number","computed":{"expr":"A1 + 1"}}"#);
    let err = e.try_op(r#"{"op":"alter_field","file":"ITEMS","name":"A1","computed":{"expr":"A2 + 1"}}"#).unwrap_err().to_string();
    assert!(err.contains("itself"), "{}", err);
}

#[test]
fn a_function_called_by_a_computed_field_runs_read_only_and_is_cancelled_by_the_time_limit() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"TWICE","type":"number","computed":{"expr":"double(QTY)"}}"#);
    let qty = col(&e.q("LIST ITEMS QTY BY ID").result, "QTY");
    let twice = col(&e.q("LIST ITEMS TWICE BY ID").result, "TWICE");
    for (q, t) in qty.iter().zip(&twice) {
        assert_eq!(q.parse::<i64>().unwrap() * 2, t.parse::<i64>().unwrap());
    }
    // The time limit of the query cancels a function that does not end.
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"STUCK","type":"number","computed":{"expr":"spin(QTY)"}}"#);
    let st = e.db.catalog().state();
    let snap = e.db.store().snapshot().unwrap();
    let mut eng = Engine::new();
    eng.limits.max_seconds = 2;
    let t0 = std::time::Instant::now();
    let r = eng.run(&snap.as_ref(), &st, &OpenHost, "tester", Input::Sentence("LIST ITEMS STUCK"), &Params::new(), &mut RunCtx::default());
    let err = r.err().expect("the query was stopped");
    // (a formula has a step budget as well as the query's time: whichever comes first stops it)
    assert!(err.code == "query.limit" || err.message.contains("time limit") || err.message.contains("formula_steps"), "{} {}", err.code, err.message);
    assert!(t0.elapsed().as_secs() < 30);
    // A stored field may not call a function of its own.
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"S2","type":"number","computed":{"expr":"double(QTY)","mode":"stored"}}"#).unwrap_err().to_string();
    assert!(err.contains("stored") && err.contains("virtual"), "{}", err);
}

#[test]
fn a_read_only_run_may_read_but_not_write() {
    let mut cat = SimpleCatalog::default();
    cat.add("f", vec![]);
    let db = MemDb::new(cat);
    let cfg = Config { read_only: true, ..Default::default() };
    let r = common::run_with("open 'f' to x else stop\nwrite 'a' on x, 'k'\n", cfg.clone(), &[], &[], Some(&db), None);
    let err = r.result.expect_err("a write is refused");
    assert_eq!(err.code, "sys.read_only");
    let r = common::run_with("open 'f' to x else stop\nread r from x, 'k' else print 'none'\n", cfg, &[], &[], Some(&db), None);
    assert!(matches!(r.result, Ok(Outcome::Finished)));
    assert_eq!(r.out, "none\n");
}

// ---- stored computed fields -----------------------------------------------------------------

#[test]
fn a_stored_computed_field_is_kept_in_the_commit_and_indexed_like_any_field() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"STOT","pos":4,"type":"number(2)","indexed":true,"computed":{"expr":"QTY * PRICE","mode":"stored"}}"#);
    // The existing records were filled by the change.
    let raw = e.raw("ITEMS", "i01");
    assert!(raw.split('\u{1d}').nth(3).is_some_and(|v| v == "6.50"), "{:?}", raw);
    // New writes and updates keep it, whatever the writer put there.
    e.put("ITEMS", "i50", rec(&["4", "100.00", "big", "999"]));
    assert_eq!(e.raw("ITEMS", "i50").split('\u{1d}').nth(3), Some("400.00"));
    e.put("ITEMS", "i51", rec(&["2", "1.00"]));
    assert_eq!(e.raw("ITEMS", "i51").split('\u{1d}').nth(3), Some("2.00"));
    e.put("ITEMS", "i51", rec(&["3", "1.50", "x"]));
    assert_eq!(e.raw("ITEMS", "i51").split('\u{1d}').nth(3), Some("4.50"));
    // With and without the index: the same rows (q asserts it); the first used the index.
    let with = e.q("LIST ITEMS STOT WHERE STOT > 100 BY STOT");
    assert!(!with.indexes_used.is_empty(), "the stored field's index was used: {:?}", with.indexes_used);
    let vals: Vec<f64> = col(&with.result, "STOT").iter().map(|v| v.parse().unwrap()).collect();
    assert!(vals.iter().all(|v| *v > 100.0) && vals.contains(&400.0));
    let eq = e.q("LIST ITEMS WHERE STOT = 400");
    assert_eq!(col(&eq.result, "ID"), vec!["i50"]);
    assert!(e.db.catalog().verify_indexes("ITEMS").unwrap().is_empty());
    // A delete and an update leave the index right.
    e.put("ITEMS", "i50", rec(&["1", "100.00", "big"]));
    assert!(e.q("LIST ITEMS WHERE STOT = 400").result.rows.is_empty());
    assert_eq!(col(&e.q("LIST ITEMS WHERE STOT = 100").result, "ID"), vec!["i50"]);
    assert!(e.db.catalog().verify_indexes("ITEMS").unwrap().is_empty());
    // It is deterministic: the clock is refused.
    let err = e.try_op(r#"{"op":"define_field","file":"ITEMS","name":"STAMP","pos":6,"type":"text","computed":{"expr":"date()","mode":"stored"}}"#).unwrap_err().to_string();
    assert!(err.contains("clock"), "{}", err);
    // Changing the expression refills it.
    e.op(r#"{"op":"alter_field","file":"ITEMS","name":"STOT","computed":{"expr":"QTY * PRICE + 1"}}"#);
    assert_eq!(e.raw("ITEMS", "i50").split('\u{1d}').nth(3), Some("101.00"));
    assert!(e.db.catalog().verify_indexes("ITEMS").unwrap().is_empty());
    assert_eq!(col(&e.q("LIST ITEMS WHERE STOT = 101").result, "ID"), vec!["i50"]);
}

#[test]
fn a_stored_computed_field_that_fails_refuses_the_write() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"RATIO","pos":4,"type":"number","computed":{"expr":"PRICE / QTY","mode":"stored"}}"#);
    let mut s = e.db.session();
    let err = s.write(e.ks("ITEMS"), b"zero", &rec(&["0", "5.00", "z"])).unwrap_err().to_string();
    assert!(err.contains("RATIO") && err.contains("zero"), "{}", err);
    assert!(s.read(e.ks("ITEMS"), b"zero").unwrap().is_none());
}

#[test]
fn df74_r7_a_failing_stored_formula_says_which_field_and_keeps_the_reason_to_itself() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"RATIO","pos":4,"type":"number","computed":{"expr":"PRICE / QTY","mode":"stored"}}"#);
    let mut s = e.db.session();
    s.set_readable(Some(txn::all_readable()));
    let err = s.write(e.ks("ITEMS"), b"zero", &rec(&["0", "5.00", "z"])).unwrap_err().to_string();
    assert_eq!(err, "trigger refused: ITEMS zero: RATIO could not be computed - `wmv catalog check` shows why");
    assert!(s.read(e.ks("ITEMS"), b"zero").unwrap().is_none());
}

// ---- the blind index ------------------------------------------------------------------------------

/// A host that decrypts for callers it is told may, and masks for the rest.
#[derive(Clone)]
struct EncHost {
    crypt: db::Crypt,
    /// The file's id and the key ids of its encrypted positions (storage format 2: a value is bound to them).
    row: catalog::FileRow,
    may: bool,
}

impl EncHost {
    fn bound(&self, p: u32) -> (SecretKey, record::enc::Bound<'_>) {
        (self.crypt.field_key(&self.row.id, self.row.key_fid(p)), record::enc::Bound { file_id: &self.row.id, fid: self.row.key_fid(p) })
    }
    fn seal(&self, id: &[u8], pos: usize, data: &[u8]) -> Vec<u8> {
        let (k, b) = self.bound(pos as u32);
        record::enc::encrypt_field_v2(&k, b, id, pos, data).unwrap()
    }
}

impl Host for EncHost {
    fn may_read(&self, _f: &str) -> bool {
        true
    }
    fn may_decrypt(&self, _f: &str, _p: u32) -> bool {
        self.may
    }
    fn present(&self, _file: &str, _ks: u32, id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8> {
        let mut data = stored.to_vec();
        for &p in encrypted {
            data = if self.may {
                let (k, b) = self.bound(p);
                record::enc::decrypt_field_v2(&k, b, id, p as usize, &data).unwrap_or(data)
            } else {
                record::enc::mask_field(p as usize, &data, b"***").unwrap_or(data)
            };
        }
        data
    }
    fn audit_read(&self, _f: &str, _i: &[u8], _x: &[u32]) -> bool {
        true
    }
}

fn patients() -> (Env, EncHost) {
    let e = Env::new();
    e.op(r#"{"op":"create_file","file":"PATIENTS"}"#);
    e.op(r#"{"op":"define_field","file":"PATIENTS","name":"NAME","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"PATIENTS","name":"SSN","pos":2,"type":"text","encrypted":true,"indexed":true}"#);
    e.op(r#"{"op":"define_field","file":"PATIENTS","name":"DOB","pos":3,"type":"date","encrypted":true}"#);
    let host = EncHost { crypt: e.db.crypt().clone(), row: e.db.catalog().state().files["PATIENTS"].row.clone(), may: true };
    for i in 1..=30 {
        let id = format!("p{:02}", i);
        let ssn = format!("123-45-{:04}", i % 10 * 7);
        let plain = rec(&[&format!("Pat {}", i), &ssn, &format!("1990-01-{:02}", i % 28 + 1)]);
        let mut data = plain;
        for pos in [2usize, 3] {
            data = host.seal(id.as_bytes(), pos, &data);
        }
        e.put("PATIENTS", &id, data);
    }
    (e, host)
}

#[test]
fn a_blind_index_finds_what_a_decrypting_scan_finds_and_refuses_ranges_and_sorts() {
    let (e, host) = patients();
    // The index was built on an empty file; make it again over the data to prove building too.
    e.op(r#"{"op":"build_index","file":"PATIENTS","field":"SSN"}"#);
    let with = e.run(&host, "LIST PATIENTS NAME SSN WHERE SSN = \"123-45-0007\" BY ID", false).unwrap();
    let without = e.run(&host, "LIST PATIENTS NAME SSN WHERE SSN = \"123-45-0007\" BY ID", true).unwrap();
    assert_eq!(with.result.rows, without.result.rows);
    assert!(!with.indexes_used.is_empty(), "the blind index served the lookup: {:?}", with.plan);
    assert!(without.indexes_used.is_empty());
    let found = col(&with.result, "ID");
    // Truth: decrypt every record and compare.
    let mut want = Vec::new();
    for i in 1..=30 {
        if format!("123-45-{:04}", i % 10 * 7) == "123-45-0007" {
            want.push(format!("p{:02}", i));
        }
    }
    assert_eq!(found, want);
    assert_eq!(col(&with.result, "SSN"), vec!["123-45-0007"; want.len()], "the answer is shown decrypted");
    // IN uses it too, and a value nobody has finds nothing.
    let many = e.q_host(&host, "LIST PATIENTS WHERE SSN IN [\"123-45-0007\", \"123-45-0014\"] BY ID");
    assert_eq!(many.result.rows.len(), 6);
    assert!(!many.indexes_used.is_empty());
    assert!(e.q_host(&host, "LIST PATIENTS WHERE SSN = \"000-00-0000\"").result.rows.is_empty());
    // Written later, changed, deleted: the index follows (every write goes through the hook).
    let ks = e.ks("PATIENTS");
    let mut d = rec(&["New", "999-99-9999", "2000-02-02"]);
    for pos in [2usize, 3] {
        d = host.seal(b"new", pos, &d);
    }
    e.put("PATIENTS", "new", d);
    assert_eq!(col(&e.q_host(&host, "LIST PATIENTS WHERE SSN = \"999-99-9999\"").result, "ID"), vec!["new"]);
    let mut s = e.db.session();
    s.delete(ks, b"new").unwrap();
    assert!(e.q_host(&host, "LIST PATIENTS WHERE SSN = \"999-99-9999\"").result.rows.is_empty());
    assert!(e.db.catalog().verify_indexes("PATIENTS").unwrap().is_empty());
    // The index holds hashes, not the value: nothing of the SSN is in the index keyspace.
    let idx_ks = catalog::index_ks(ks, e.db.catalog().state().files["PATIENTS"].def.as_ref().unwrap().field("SSN").unwrap().id);
    let snap = e.db.store().snapshot().unwrap();
    for (key, _) in snap.range(idx_ks, None, None, store::Direction::Forward, None).unwrap() {
        assert!(!String::from_utf8_lossy(&key).contains("123-45"));
    }
    // Ranges, sorting and pattern tests on an encrypted field are errors that say why.
    for s in ["LIST PATIENTS WHERE SSN > \"100\"", "LIST PATIENTS WHERE SSN BETWEEN \"1\" AND \"2\"", "LIST PATIENTS BY SSN", "LIST PATIENTS WHERE SSN LIKE \"123%\""] {
        let err = e.run(&host, s, false).err().unwrap_or_else(|| panic!("{} should be refused", s));
        assert_eq!(err.code, "query.encrypted", "{}: {}", s, err);
        assert!(err.message.contains("encrypted") && (err.message.contains("only") || err.message.contains("equality")), "{}", err.message);
    }
    // A caller who may not decrypt is refused at once (the index is not a way round it).
    let masked = EncHost { may: false, ..host.clone() };
    let err = e.run(&masked, "LIST PATIENTS WHERE SSN = \"123-45-0007\"", false).err().unwrap();
    assert_eq!(err.code, "query.encrypted");
}

// ---- discovery ----------------------------------------------------------------------------------

#[test]
fn discovery_finds_planted_refs_at_their_match_rate_and_applies_nothing() {
    let e = Env::new();
    e.op(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
    e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"EMAIL","pos":2,"type":"text","unique":true}"#);
    e.op(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"CUST","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"BUYER","pos":2,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"NOTE","pos":3,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"QTY","pos":4,"type":"integer"}"#);
    for i in 1..=40 {
        e.put("CUSTOMERS", &format!("c{:02}", i), rec(&[&format!("Cust {}", i), &format!("u{}@x.org", i)]));
    }
    for i in 1..=50 {
        // One of fifty customer ids is not a customer: a 98% match. The e-mail field matches by a unique field.
        let cust = if i == 25 { "zz".to_string() } else { format!("c{:02}", i % 40 + 1) };
        e.put("ORDERS", &format!("o{:02}", i), rec(&[&cust, &format!("u{}@x.org", i % 40 + 1), &format!("note {}", i), &format!("{}", i % 3 + 1)]));
    }
    let rep = e.db.catalog().suggest(Some("ORDERS")).unwrap();
    let find = |field: &str, by: Option<&str>| rep.suggestions.iter().find(|s| s.field == field && s.target == "CUSTOMERS" && s.by.as_deref() == by);
    let c = find("CUST", None).unwrap_or_else(|| panic!("{}", rep.text()));
    assert_eq!((c.values, c.matched), (50, 49));
    assert!((c.rate() - 0.98).abs() < 1e-9);
    assert_eq!(c.sample_missing, vec!["zz"]);
    assert!(c.command().contains("catalog ref DB ORDERS CUST CUSTOMERS --reverse ORDERS_CUST"), "{}", c.command());
    let b = find("BUYER", Some("EMAIL")).unwrap_or_else(|| panic!("{}", rep.text()));
    assert_eq!((b.values, b.matched), (50, 50));
    assert!(b.command().contains("--key EMAIL"));
    // Free text and a few numbers are not relationships.
    assert!(rep.suggestions.iter().all(|s| s.field != "NOTE" && s.field != "QTY"), "{}", rep.text());
    // Nothing was applied; the whole database gives the same suggestions for ORDERS.
    let st = e.db.catalog().state();
    assert!(st.files["ORDERS"].def.as_ref().unwrap().fields.iter().all(|f| !f.is_ref()));
    assert!(st.reverse.is_empty());
    let all = e.db.catalog().suggest(None).unwrap();
    assert!(all.suggestions.iter().filter(|s| s.file == "ORDERS").count() >= rep.suggestions.len());
    assert!(rep.to_json().to_text().contains("\"applied\":false") && rep.text().ends_with("nothing was applied\n"));
    // A file with no definition: positions are looked at, and the command asks for a name.
    e.op(r#"{"op":"create_file","file":"RAW"}"#);
    let ks = e.ks("RAW");
    let mut s = e.db.session();
    s.begin();
    for i in 1..=10 {
        s.write(ks, format!("r{}", i).as_bytes(), &rec(&["x", &format!("c{:02}", i)])).unwrap();
    }
    s.commit().unwrap();
    let raw = e.db.catalog().suggest(Some("RAW")).unwrap();
    let f2 = raw.suggestions.iter().find(|s| s.pos == 2 && s.target == "CUSTOMERS").unwrap_or_else(|| panic!("{}", raw.text()));
    assert_eq!(f2.field, "F2");
    assert!(f2.command().contains("NAME CUSTOMERS --pos 2"), "{}", f2.command());
}

// ---- saved lists --------------------------------------------------------------------------------

fn save_list(e: &Env, sentence: &str, owner: &str, keep: bool) -> Output {
    let st = e.db.catalog().state();
    let snap = e.db.store().snapshot().unwrap();
    let mut ctx = RunCtx { may_make_list: true, ..RunCtx::default() };
    let out = e.eng.run(&snap.as_ref(), &st, &OpenHost, owner, Input::Sentence(sentence), &Params::new(), &mut ctx).unwrap();
    drop(snap);
    // a SELECT's list is held; keeping it is a separate call (the API's POST /results/{id}/save): here, the sentence's own name
    if let Some(sel) = out.result.selected.as_ref().filter(|_| keep) {
        let name = sel.name.clone().unwrap();
        let data = e.eng.lists.get(owner, &name).unwrap();
        let mut s = e.db.session();
        s.begin();
        query::saved::save(&mut s, owner, &name, &data, "").unwrap();
        s.commit().unwrap();
    }
    out
}

#[test]
fn saved_lists_survive_a_restart_and_are_bound_to_their_file() {
    let mut e = Env::items();
    let out = save_list(&e, "SELECT ITEMS WHERE QTY > 2 TO bigq", "ann", true);
    let n = out.result.selected.as_ref().unwrap().count;
    assert!(n > 0 && true);
    // A select with no SAVE is not kept.
    save_list(&e, "SELECT ITEMS WHERE QTY = 1 TO tmp", "ann", false);
    let want = col(&e.q("LIST ITEMS WHERE QTY > 2 BY ID").result, "ID");
    e.restart();
    let snap = e.db.store().snapshot().unwrap();
    assert_eq!(query::saved::names(&snap.as_ref(), Some("ann")).unwrap().len(), 1);
    drop(snap);
    let st = e.db.catalog().state();
    let snap = e.db.store().snapshot().unwrap();
    let out = e.eng.run(&snap.as_ref(), &st, &OpenHost, "ann", Input::Sentence("LIST ITEMS USING bigq BY ID"), &Params::new(), &mut RunCtx::default()).unwrap();
    assert_eq!(col(&out.result, "ID"), want, "the saved list gave the same ids after a restart");
    // Another user does not see it; it is bound to its file; names are listed and deleted.
    let other = e.eng.run(&snap.as_ref(), &st, &OpenHost, "bob", Input::Sentence("LIST ITEMS USING bigq"), &Params::new(), &mut RunCtx::default());
    assert_eq!(other.err().unwrap().code, "query.list_missing");
    drop(snap);
    e.op(r#"{"op":"create_file","file":"OTHER"}"#);
    let st2 = e.db.catalog().state();
    let snap = e.db.store().snapshot().unwrap();
    let wrong = e.eng.run(&snap.as_ref(), &st2, &OpenHost, "ann", Input::Sentence("LIST OTHER USING bigq"), &Params::new(), &mut RunCtx::default());
    assert_eq!(wrong.err().unwrap().code, "query.list_mismatch");
    let info = query::saved::names(&snap.as_ref(), Some("ann")).unwrap();
    assert_eq!(info.len(), 1);
    assert_eq!((info[0].name.as_str(), info[0].file.as_str(), info[0].count), ("bigq", "ITEMS", want.len()));
    drop(snap);
    let mut s = e.db.session();
    s.begin();
    assert!(query::saved::delete(&mut s, "ann", "bigq").unwrap());
    assert!(!query::saved::delete(&mut s, "ann", "bigq").unwrap());
    s.commit().unwrap();
    let snap = e.db.store().snapshot().unwrap();
    assert!(query::saved::names(&snap.as_ref(), None).unwrap().is_empty());
    assert!(query::saved::load(&snap.as_ref(), "ann", "bigq").unwrap().is_none());
    // No chunk of the deleted list is left behind.
    assert!(snap.range(store::ks::LIST_CHUNKS, None, None, store::Direction::Forward, None).unwrap().is_empty());
    assert!(snap.range(store::ks::LIST_HEADERS, None, None, store::Direction::Forward, None).unwrap().is_empty());
}

#[test]
fn a_large_saved_list_round_trips() {
    let e = Env::new();
    e.op(r#"{"op":"create_file","file":"BIG"}"#);
    let ks = e.ks("BIG");
    let mut s = e.db.session();
    s.begin();
    for i in 0..2500 {
        s.write(ks, format!("k{:05}", i).as_bytes(), b"x").unwrap();
    }
    s.commit().unwrap();
    drop(s);
    let out = save_list(&e, "SELECT BIG TO everything", "ann", true);
    assert_eq!(out.result.selected.as_ref().unwrap().count, 2500);
    let snap = e.db.store().snapshot().unwrap();
    let l = query::saved::load(&snap.as_ref(), "ann", "everything").unwrap().unwrap();
    assert_eq!(l.ids.len(), 2500);
    assert_eq!(l.ids[2499], b"k02499");
    assert_eq!(l.file, "BIG");
}

/// DF-8 B7: the position of a stored computed field cannot be encrypted (the commit rewrites it with the plain formula answer): the
/// change is refused, nothing sealed, the catalog version not moved.
#[test]
fn encrypt_fields_refuses_the_position_of_a_stored_computed_field() {
    let e = Env::items();
    e.op(r#"{"op":"define_field","file":"ITEMS","name":"STOT","pos":4,"type":"number(2)","computed":{"expr":"QTY * PRICE","mode":"stored"}}"#);
    let version = e.db.catalog().state().version;
    let err = e.try_op(r#"{"op":"encrypt_fields","file":"ITEMS","positions":[4]}"#).unwrap_err().to_string();
    assert!(err.contains("cannot be encrypted while it is unique, a ref or computed"), "{}", err);
    assert_eq!(e.db.catalog().state().version, version);
    assert!(e.db.catalog().state().files["ITEMS"].row.encrypted.is_empty());
    assert!(e.raw("ITEMS", "i01").split('\u{1d}').nth(3).is_some_and(|v| v == "6.50"), "nothing was sealed");
}
