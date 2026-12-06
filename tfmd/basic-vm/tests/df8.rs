// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-8 in the VM (V1, V2, V2a, V4): a run's view of a file follows the catalog.  The catalog change is made from inside the run - a
//! `call mutate('x')` that a stub executor answers by changing the catalog of the same process, as an administrator's `encrypt_fields`
//! does on a server - so the run has looked the file up before the change and uses it after.
mod common;
use basic_vm::harness::MemDb;
use basic_vm::*;
use common::*;
use crypto::SecretKey;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static N: AtomicU32 = AtomicU32::new(0);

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

struct Env {
    dir: PathBuf,
    db: Arc<db::Database>,
}

impl Env {
    fn new() -> Env {
        let dir = PathBuf::from(format!("/tmp/tfmd-df8vm-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(db::Database::create(&dir.join("t"), &SecretKey::generate()).unwrap());
        let e = Env { dir, db };
        e.op(r#"{"op":"create_file","file":"ORDERS"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":1,"type":"text"}"#);
        e.op(r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":2,"type":"text"}"#);
        let ks = e.db.catalog().state().files["ORDERS"].row.ks;
        e.db.session().write(ks, b"O1", "19.99\u{1d}new".as_bytes()).unwrap();
        e
    }

    fn op(&self, j: &str) {
        self.db.catalog().apply("admin", "local", &text::json::parse(j).unwrap()).unwrap_or_else(|e| panic!("{}: {}", j, e));
    }

    /// Runs `src`; `change` is what the program's `call mutate('x')` does.  The output, or the run's error text.
    fn run(&self, src: &str, change: impl FnMut() + Send + 'static) -> String {
        let mut vm = Vm::new(cfg(), Arc::new(Default::default()), build(src), vec![]);
        let buf = SharedBuffer::new();
        vm.set_output(Box::new(buf.clone()));
        vm.set_db(DbContext { db: self.db.txn().clone(), session: self.db.session(), catalog: self.db.catalog().clone() });
        vm.set_executor(Box::new(Hook(Box::new(change))));
        let r = vm.run();
        let out = buf.text();
        match r {
            Ok(_) => out,
            Err(e) => format!("{}ERROR {:?}", out, e),
        }
    }

    fn encrypt(&self) -> impl FnMut() + Send + 'static {
        let db = self.db.clone();
        move || {
            db.catalog().apply("admin", "local", &text::json::parse(r#"{"op":"encrypt_fields","file":"ORDERS","positions":[1]}"#).unwrap()).unwrap();
        }
    }

    fn stored(&self) -> Vec<u8> {
        let ks = self.db.catalog().state().files["ORDERS"].row.ks;
        store::Reader::get(self.db.store().as_ref(), ks, b"O1").unwrap().unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_view_taken_before_a_change_is_dropped_and_a_read_after_encrypt_fields_masks() {
    let e = Env::new();
    let src = "r = read(orders, 'O1')\nprint r<1>\ncall mutate('x')\nr = read(orders, 'O1')\nprint r<1>\n";
    let out = e.run(src, e.encrypt());
    assert_eq!(out, "19.99\n***\n", "the second read is masked, never the seal in clear");
    assert!(e.stored().starts_with(b"\x01e2:"), "the change sealed the value");
}

#[test]
fn a_write_after_the_change_is_judged_by_the_view_as_it_is_now_and_refused_record_encrypted() {
    let e = Env::new();
    let src = "open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then null else stop 'no record'\ncall mutate('x')\ntry\n   write '20.00':@fm:'new' to f, 'O1'\ncatch 'record.encrypted'\n   print 'refused'\nend try\n";
    let out = e.run(src, e.encrypt());
    assert_eq!(out, "refused\n");
    assert!(e.stored().starts_with(b"\x01e2:"), "plain text did not reach the encrypted position");
}

#[test]
fn a_record_value_read_before_the_change_is_not_written_back_over_the_seal() {
    let e = Env::new();
    let src = "r = read(orders, 'O1')\ncall mutate('x')\ntry\n   write r\ncatch 'record.conflict'\n   print 'conflict'\ncatch 'record.encrypted'\n   print 'encrypted'\nend try\n";
    let out = e.run(src, e.encrypt());
    assert!(out == "conflict\n" || out == "encrypted\n", "{}", out);
    assert!(e.stored().starts_with(b"\x01e2:"), "the seal is still there");
}

/// A catalog whose one file changes its id (dropped and made again under the name) when the program says, and which counts its reads.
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

fn flip() -> (Arc<Flip>, MemDb) {
    let mut cat = SimpleCatalog::default();
    cat.add("orders", vec![FieldInfo { name: "amount".into(), ty: FieldType::Text, checked: false }]);
    let mut info = cat.files[0].clone();
    info.file_id = "AAAA".into();
    let m = MemDb::new(cat);
    let mut s = m.session();
    s.write(info.keyspace, b"O1", b"19.99").unwrap();
    (Arc::new(Flip { info: Mutex::new(info), gen: AtomicU64::new(1), file_calls: AtomicU64::new(0) }), m)
}

fn run_flip(f: &Arc<Flip>, m: &MemDb, src: &str, change: impl FnMut() + Send + 'static) -> String {
    let mut vm = Vm::new(cfg(), Arc::new(Default::default()), build(src), vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(DbContext { db: m.db.clone(), session: m.db.session(), catalog: f.clone() });
    vm.set_executor(Box::new(Hook(Box::new(change))));
    let r = vm.run();
    let out = buf.text();
    match r {
        Ok(_) => out,
        Err(e) => format!("{}ERROR {:?}", out, e),
    }
}

#[test]
fn a_file_made_again_under_its_name_answers_file_unknown_never_the_new_files_records() {
    let (f, m) = flip();
    let f2 = f.clone();
    let src = "f = catalog{'orders'}\nprint read(catalog{f}, 'O1')\ncall mutate('x')\ntry\n   print read(catalog{f}, 'O1')\ncatch 'file.unknown'\n   print 'unknown'\nend try\n";
    let out = run_flip(&f, &m, src, move || {
        f2.info.lock().unwrap().file_id = "BBBB".into();
        f2.gen.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(out, "19.99\nunknown\n");
}

#[test]
fn a_change_that_leaves_the_file_as_it_was_is_followed_by_a_new_view_of_the_same_file() {
    let (f, m) = flip();
    let f2 = f.clone();
    let src = "open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then print r\ncall mutate('x')\nread r from f, 'O1' then print r\n";
    let out = run_flip(&f, &m, src, move || {
        f2.gen.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(out, "19.99\n19.99\n");
}

#[test]
fn a_run_with_no_change_makes_no_extra_catalog_read() {
    let (f, m) = flip();
    let src = "for i = 1 to 500\n   r = read(orders, 'O1')\n   x = has(orders, 'O1')\nnext i\nprint 'done'\n";
    let out = run_flip(&f, &m, src, || {});
    assert_eq!(out, "done\n");
    assert_eq!(f.file_calls.load(Ordering::SeqCst), 1, "the file was looked up once for the whole run");
}

#[test]
fn a_run_looks_a_file_up_again_once_after_each_change_not_at_every_use() {
    let (f, m) = flip();
    let f2 = f.clone();
    let src = "for i = 1 to 50\n   r = read(orders, 'O1')\nnext i\ncall mutate('x')\nfor i = 1 to 50\n   r = read(orders, 'O1')\nnext i\nprint 'done'\n";
    let out = run_flip(&f, &m, src, move || {
        f2.gen.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(out, "done\n");
    assert_eq!(f.file_calls.load(Ordering::SeqCst), 2, "once before the change, once after");
}
