// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-15 P2 and P3 (unit tests: they use the test-only pause of `pause.rs`, which the release build never has): a read the catalog
//! overtook is dropped and made again by the file as it is now; three moves in one read are `record.conflict`; a walk keeps its file.

use crate::harness::MemDb;
use crate::*;
use basic_compile::{compile, CompileOptions, Deployment};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A catalog of one file that the test can change (its encrypted positions, its id) and whose generation it can move.
struct Flip {
    info: Mutex<FileInfo>,
    gen: AtomicU64,
    file_calls: AtomicU64,
}

impl CatalogView for Flip {
    fn file(&self, name: &str) -> Option<FileInfo> {
        self.file_calls.fetch_add(1, Ordering::SeqCst);
        let i = self.info.lock().unwrap().clone();
        i.name.eq_ignore_ascii_case(name).then_some(i)
    }
    fn names(&self) -> Vec<String> {
        vec![self.info.lock().unwrap().name.clone()]
    }
    fn generation(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }
}

/// A stub executor whose `mutate` call runs the closure.
struct Hook(Box<dyn FnMut() + Send>);

impl Executor for Hook {
    fn execute(&mut self, _req: &ExecRequest) -> Result<ExecResult, String> {
        Err("no EXECUTE here".into())
    }
    fn call_stub(&mut self, name: &str, _args: &[String]) -> Option<Result<Vec<Option<String>>, String>> {
        if name == "mutate" {
            (self.0)();
            return Some(Ok(vec![None]));
        }
        None
    }
}

fn flip(stored: &str) -> (Arc<Flip>, MemDb) {
    let mut cat = SimpleCatalog::default();
    cat.add("orders", vec![FieldInfo { name: "amount".into(), ty: FieldType::Text, checked: false }]);
    let mut info = cat.files[0].clone();
    info.file_id = "AAAA".into();
    info.encrypted = vec![false];
    let m = MemDb::new(cat);
    let mut s = m.session();
    s.write(info.keyspace, b"O1", stored.as_bytes()).unwrap();
    s.write(info.keyspace, b"O2", stored.as_bytes()).unwrap();
    (Arc::new(Flip { info: Mutex::new(info), gen: AtomicU64::new(1), file_calls: AtomicU64::new(0) }), m)
}

/// Runs `src` (older forms converted as the tests' `build` does); the output, or the output and the run's error.
fn run(f: &Arc<Flip>, m: &MemDb, src: &str, change: Box<dyn FnMut() + Send>) -> Result<String, (String, RunError)> {
    run_on(f.clone(), m, src, change)
}

fn run_on(cat: Arc<dyn CatalogView>, m: &MemDb, src: &str, change: Box<dyn FnMut() + Send>) -> Result<String, (String, RunError)> {
    // only the older form (`open` / `read ... from`) goes through the converter
    let src = if src.contains("open '") { basic_check::convert::convert_source("t.bas", src, &basic_check::Options::default(), None).text } else { src.to_string() };
    let prog = match compile("t.bas", &src, &CompileOptions::default()) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|d| d.text()).collect::<Vec<_>>().join("\n")),
    };
    let cfg = Config { clock: Clock::parse("2026-11-23T10:30:00", 0).unwrap(), seed: 7, ..Default::default() };
    let mut vm = Vm::new(cfg, Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(DbContext { db: m.db.clone(), session: m.db.session(), catalog: cat });
    vm.set_executor(Box::new(Hook(change)));
    match vm.run() {
        Ok(_) => Ok(buf.text()),
        Err(e) => Err((buf.text(), e)),
    }
}

/// What a catalog change that encrypts position 1 does: the view's `encrypted` flips and the generation moves.
fn encrypt(f: &Arc<Flip>) -> impl FnMut() + 'static {
    let f = f.clone();
    move || {
        f.info.lock().unwrap().encrypted = vec![true];
        f.gen.fetch_add(1, Ordering::SeqCst);
    }
}

const SEAL: &str = "\u{1}e2:abcdef";

#[test]
fn p2_a_read_the_catalog_overtook_is_dropped_and_read_again_never_showing_the_seal() {
    // `read r from f, id`
    let (f, m) = flip(SEAL);
    let n = Arc::new(AtomicU64::new(0));
    let (n2, mut enc) = (n.clone(), encrypt(&f));
    // the change commits between the lookup and the store read - once
    pause::set(Some(Box::new(move || {
        if n2.fetch_add(1, Ordering::SeqCst) == 0 {
            enc();
        }
    })));
    let out = run(&f, &m, "open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then print r else print 'none'\n", Box::new(|| {})).unwrap();
    pause::set(None);
    assert_eq!(out, "***\n", "the value is masked by the new view");
    assert!(!out.contains("e2:"));
    assert_eq!(n.load(Ordering::SeqCst), 2, "read twice");
    // `read(file, id)`
    let (f, m) = flip(SEAL);
    let n = Arc::new(AtomicU64::new(0));
    let (n2, mut enc) = (n.clone(), encrypt(&f));
    pause::set(Some(Box::new(move || {
        if n2.fetch_add(1, Ordering::SeqCst) == 0 {
            enc();
        }
    })));
    let out = run(&f, &m, "r = read(orders, 'O1')\nprint r<1>\n", Box::new(|| {})).unwrap();
    pause::set(None);
    assert_eq!(out, "***\n");
    assert_eq!(n.load(Ordering::SeqCst), 2);
}

#[test]
fn p2_three_moves_inside_one_read_are_record_conflict_with_its_message() {
    for src in ["open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then print r else print 'none'\n", "r = read(orders, 'O1')\nprint r<1>\n"] {
        let (f, m) = flip("19.99");
        let f2 = f.clone();
        pause::set(Some(Box::new(move || {
            f2.gen.fetch_add(1, Ordering::SeqCst);
        })));
        let r = run(&f, &m, src, Box::new(|| {}));
        pause::set(None);
        let (_, e) = r.unwrap_err();
        assert_eq!(e.code, "record.conflict", "{e:?}");
        assert_eq!(e.message, "the catalog changed while orders O1 was being read: read it again");
    }
}

#[test]
fn p2_a_read_the_catalog_did_not_overtake_is_read_once() {
    let (f, m) = flip("19.99");
    let n = Arc::new(AtomicU64::new(0));
    let n2 = n.clone();
    pause::set(Some(Box::new(move || {
        n2.fetch_add(1, Ordering::SeqCst);
    })));
    let out = run(&f, &m, "r = read(orders, 'O1')\nprint r<1>\n", Box::new(|| {})).unwrap();
    pause::set(None);
    assert_eq!(out, "19.99\n");
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn p3_a_walk_over_a_file_made_again_under_its_name_ends_with_file_unknown() {
    let (f, m) = flip("19.99");
    let f2 = f.clone();
    let change: Box<dyn FnMut() + Send> = Box::new(move || {
        f2.info.lock().unwrap().file_id = "BBBB".into();
        f2.gen.fetch_add(1, Ordering::SeqCst);
    });
    let r = run(&f, &m, "for each o in orders\n   print o.id\n   call mutate('x')\nnext o\nprint 'after'\n", change);
    let (out, e) = r.unwrap_err();
    assert_eq!(out, "O1\n", "no id of the new file appears");
    assert_eq!(e.code, "file.unknown", "{e:?}");
}

#[test]
fn p3_a_walk_over_a_file_a_change_left_as_it_was_goes_on() {
    let (f, m) = flip("19.99");
    let f2 = f.clone();
    let change: Box<dyn FnMut() + Send> = Box::new(move || {
        f2.gen.fetch_add(1, Ordering::SeqCst);
    });
    let out = run(&f, &m, "for each o in orders\n   print o.id\n   call mutate('x')\nnext o\n", change).unwrap();
    assert_eq!(out, "O1\nO2\n");
}

/// Two files: ORDERS (field `cust` is a ref to CUSTOMERS) and CUSTOMERS (field `name`); CUSTOMERS can be encrypted by the test, and
/// it is the same-key partner of itself by id (a stand-in for a same-key set).
struct Two {
    customers: Mutex<FileInfo>,
    orders: FileInfo,
    gen: AtomicU64,
}

impl CatalogView for Two {
    fn file(&self, name: &str) -> Option<FileInfo> {
        let c = self.customers.lock().unwrap().clone();
        if name.eq_ignore_ascii_case("customers") {
            Some(c)
        } else if name.eq_ignore_ascii_case("orders") {
            Some(self.orders.clone())
        } else {
            None
        }
    }
    fn generation(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }
    fn partner_ref(&self, _file: &str, _name: &str, id: &str, _record: &str) -> Option<Result<PartnerRef, String>> {
        let file = self.customers.lock().unwrap().clone();
        Some(Ok(PartnerRef { file, key: id.to_string(), by_id: true, index: None }))
    }
}

fn two() -> (Arc<Two>, MemDb) {
    let mut cat = SimpleCatalog::default();
    cat.add("customers", vec![FieldInfo { name: "name".into(), ty: FieldType::Text, checked: false }]);
    let sh = FieldShape { list: false, group: None, refto: Some("customers".into()) };
    cat.add_shaped("orders", vec![FieldInfo { name: "cust".into(), ty: FieldType::Text, checked: false }], vec![sh]);
    let mut customers = cat.files[0].clone();
    customers.file_id = "CCCC".into();
    customers.encrypted = vec![false];
    let mut orders = cat.files[1].clone();
    orders.file_id = "OOOO".into();
    let m = MemDb::new(cat);
    let mut s = m.session();
    s.write(customers.keyspace, b"C1", SEAL.as_bytes()).unwrap();
    s.write(orders.keyspace, b"O1", b"C1").unwrap();
    (Arc::new(Two { customers: Mutex::new(customers), orders, gen: AtomicU64::new(1) }), m)
}

/// The second store read of the run (the first is the program's own `read(...)`) is the one the encryption overtakes.
fn encrypt_on_second_pause(t: &Arc<Two>, n: &Arc<AtomicU64>) {
    let (t, n) = (t.clone(), n.clone());
    pause::set(Some(Box::new(move || {
        if n.fetch_add(1, Ordering::SeqCst) == 1 {
            t.customers.lock().unwrap().encrypted = vec![true];
            t.gen.fetch_add(1, Ordering::SeqCst);
        }
    })));
}

#[test]
fn p2_a_followed_ref_the_catalog_overtook_is_read_again_never_showing_the_seal() {
    let (t, m) = two();
    let n = Arc::new(AtomicU64::new(0));
    encrypt_on_second_pause(&t, &n);
    let out = run_on(t.clone(), &m, "o = read(orders, 'O1')\nc = o.cust\nprint c.name\n", Box::new(|| {}));
    pause::set(None);
    let out = out.unwrap();
    assert_eq!(out, "***\n");
    assert!(!out.contains("e2:"));
    assert_eq!(n.load(Ordering::SeqCst), 3, "the program's read, the ref's read, the ref read again");
}

#[test]
fn p2_partner_the_catalog_overtook_is_read_again_never_showing_the_seal() {
    let (t, m) = two();
    let n = Arc::new(AtomicU64::new(0));
    encrypt_on_second_pause(&t, &n);
    let out = run_on(t.clone(), &m, "c = read(customers, 'C1')\np = partner(c, 'mate')\nprint p.name\n", Box::new(|| {}));
    pause::set(None);
    let out = out.unwrap();
    assert_eq!(out, "***\n");
    assert!(!out.contains("e2:"));
    assert_eq!(n.load(Ordering::SeqCst), 3, "the program's read, the partner's read, the partner read again");
}
