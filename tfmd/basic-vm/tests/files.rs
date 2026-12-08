// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! Files, locks, transactions, select lists, legacy forms and tags against a real `txn` / `locks` /
//! `store` stack (in memory) with a stub catalog.
mod common;
use basic_vm::harness::*;
use basic_vm::*;
use common::*;
use locks::Mode;
use std::time::Duration;

fn plain_db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    cat.add("orders", vec![]);
    cat.add("items", vec![]);
    MemDb::new(cat)
}

fn typed_db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    cat.add(
        "orders",
        vec![
            FieldInfo { name: "ORDER.DATE".into(), ty: FieldType::Date, checked: false },
            FieldInfo { name: "AMOUNT".into(), ty: FieldType::Number { scale: 2 }, checked: false },
            FieldInfo { name: "CUSTOMER".into(), ty: FieldType::Text, checked: false },
        ],
    );
    MemDb::new(cat)
}

fn ks(db: &MemDb, name: &str) -> u32 {
    db.catalog.file(name).unwrap().keyspace
}

fn stored(db: &MemDb, name: &str, id: &str) -> Option<String> {
    let mut s = db.session();
    s.read(ks(db, name), id.as_bytes()).unwrap().map(|b| String::from_utf8(b).unwrap())
}

fn put(db: &MemDb, name: &str, id: &str, rec: &str) {
    let mut s = db.session();
    s.write(ks(db, name), id.as_bytes(), rec.as_bytes()).unwrap();
}

fn go(src: &str, db: &MemDb) -> Run {
    run_with(src, cfg(), &[], &[], Some(db), None)
}

fn go_ok(src: &str, db: &MemDb) -> String {
    let r = go(src, db);
    match r.result {
        Ok(Outcome::Finished) => r.out,
        o => panic!("{:?} (output {:?})", o, r.out),
    }
}

#[test]
fn s5_3_read_write_delete_and_status() {
    let db = plain_db();
    // (the old OPEN / READ ... THEN ... ELSE / status() 3006 and 3007 forms are refused since names stage 2 part B, rows 90-92, and
    // `names_stage2b.rs` in basic-check proves it; this test proves the same things in the current language: a file named where it is
    // used, a record that is there or not (`has`, `record.missing`), a field of a record, a file that does not exist)
    let src = "if has(orders, 'A1') then\n   print 'found'\nelse\n   print 'missing'\nend if\nwrite 'x':@fm:'y' to orders, 'A1'\nr = read(orders, 'A1')\nprint r<2>\nprint r<1>\nprint has(orders, 'A1')\ndelete orders, 'A1'\nprint has(orders, 'A1')\ntry\n   r = read(orders, 'A1')\ncatch 'record.missing'\n   print 'gone'\nend try\ntry\n   r = read(nosuch, 'A1')\ncatch 'file.unknown'\n   print 'no file'\nend try\n";
    assert_eq!(go_ok(src, &db), "missing\ny\nx\n1\n0\ngone\nno file\n");
    assert_eq!(stored(&db, "orders", "A1"), None);
}

#[test]
fn s5_4_writev_and_a_whole_record_read_and_written_back() {
    let db = plain_db();
    put(&db, "orders", "1", "a\u{1d}b\u{1d}c");
    let src = "open 'orders' to f then null else stop 'x'\nwritev 'B' to f, '1', 2\nread rec from f, '1' then print rec<1>:rec<2>:rec<3> else print 'no'\nrec<3> = 'C'\nwrite rec to f, '1'\n";
    assert_eq!(go_ok(src, &db), "aBc\n");
    assert_eq!(stored(&db, "orders", "1").unwrap(), "a\u{1d}B\u{1d}C");
}

#[test]
fn an_internal_file_is_named_catalog_braces_and_works_in_every_file_statement() {
    // `open '$savedlists' to f` of an old program becomes `catalog{'$savedlists'}` where f stood (names stage 2 part B)
    let mut cat = SimpleCatalog::default();
    cat.add("$savedlists", vec![]);
    let db = MemDb::new(cat);
    let src = "write 'a':@fm:'b' to catalog{'$savedlists'}, 'k'\nr = read(catalog{'$savedlists'}, 'k')\nprint r<2>\nprint has(catalog{'$savedlists'}, 'k')\nread q from catalog{'$savedlists'}, 'k' then print q<1> else print 'none'\n";
    let r = run_with(src, cfg(), &[], &[], Some(&db), None);
    assert!(compile_err(src).iter().any(|m| m.starts_with("B0258")), "the old READ is still refused");
    let src = src.replace("read q from catalog{'$savedlists'}, 'k' then print q<1> else print 'none'\n", "");
    let r2 = run_with(&src, cfg(), &[], &[], Some(&db), None);
    // (run_with converts first: the old READ runs as the converter writes it)
    assert_eq!(r.out, "b\n1\na\n", "{:?}", r.result);
    assert_eq!(r2.out, "b\n1\n", "{:?}", r2.result);
}

#[test]
fn s5_3_no_database_is_a_clear_error() {
    // (`open` is refused since names stage 2 part B: the same stop comes from the first use of a file)
    let e = fails("x = read(orders, '1')\n");
    assert_eq!(e.code, "sys.file.no_database");
}

#[test]
fn s6_mandatory_locks_refuse_a_write() {
    let db = plain_db();
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).unwrap();
    // WRITE on a record another session holds: a run-time error naming the holder
    let src = "open 'orders' to f then null else stop 'x'\nwrite 'a' to f, '1'\nprint 'not reached'\n";
    let r = go(src, &db);
    let e = r.result.unwrap_err();
    assert_eq!(e.code, "sys.lock.refused");
    assert!(e.message.contains(&format!("session {}", other.id())), "{}", e.message);
    assert_eq!(stored(&db, "orders", "1"), None);
    // (`write ... on error` is refused since names stage 2 part B, row 93) a `try` takes the refusal, and the message names the holder
    let src = "try\n   write 'a' to orders, '1'\ncatch 'sys.lock.refused'\n   print 'refused'\nend try\n";
    let out = go_ok(src, &db);
    assert_eq!(out, "refused\n");
}

#[test]
fn s6_readu_locked_clause_and_holder() {
    let db = plain_db();
    put(&db, "orders", "7", "old");
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"7", Mode::Update).unwrap();
    // (`readu ... locked`, `status()` of the holder and `recordlocked` are refused since names stage 2 part B, rows 94 and 116; the lock
    // another session holds is now met in a `transaction`: the record can still be read, and a write of it inside the block waits for the
    // lock (names stage 2 part B, decision 9) and, the holder keeping it, ends in `sys.lock.timeout` and undoes the block's other writes)
    db.db.set_lock_timeout(Duration::from_millis(60));
    let src = "print has(orders, '7')\nprint read(orders, '7')\ntry\n   transaction\n      write 'other' to orders, '8'\n      write 'new' to orders, '7'\n   end transaction\ncatch 'sys.lock.timeout' as err\n   print err.code\nend try\nprint has(orders, '8')\n";
    let out = go_ok(src, &db);
    assert_eq!(out, "1\nold\nsys.lock.timeout\n0\n", "{}", out);
    assert_eq!(stored(&db, "orders", "7").unwrap(), "old");
    drop(other);
}

#[test]
fn s6_lock_timeout_is_a_catchable_sys_lock_timeout() {
    let db = plain_db();
    db.db.set_lock_timeout(Duration::from_millis(60));
    put(&db, "orders", "1", "old");
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).unwrap();
    // (`readu` waited for the lock and ended in `sys.lock.timeout`; it is refused since names stage 2 part B, and the wait now belongs to
    // a `write` or `delete` inside a `transaction`: it waits up to the lock wait, then raises `sys.lock.timeout`.  Proven here: `readu` is a
    // compile error naming `transaction`; the wait really happens (the run takes at least the timeout, not an instant refusal); the error
    // is catchable and the block's earlier write is undone; uncaught it ends the run with `sys.lock.timeout`, never `sys.lock.refused`.)
    let e = compile_err("readu r from orders, '1' else stop\n");
    assert!(e.iter().any(|m| m.starts_with("B0260") && m.contains("transaction")), "{:?}", e);
    let src = "try\n   transaction\n      write 'z' to orders, '2'\n      write 'a' to orders, '1'\n   end transaction\ncatch 'sys.lock.timeout'\n   print 'timed out'\nend try\nprint has(orders, '2')\n";
    let t0 = std::time::Instant::now();
    let out = go_ok(src, &db);
    assert!(t0.elapsed() >= Duration::from_millis(55), "the write waited for the lock: {:?}", t0.elapsed());
    assert_eq!(out, "timed out\n0\n");
    let src = "transaction\n   write 'a' to orders, '1'\nend transaction\nprint 'not reached'\n";
    let t0 = std::time::Instant::now();
    let r = go(src, &db);
    assert!(t0.elapsed() >= Duration::from_millis(55), "{:?}", t0.elapsed());
    assert_eq!(r.out, "");
    assert_eq!(r.result.unwrap_err().code, "sys.lock.timeout", "uncaught, it ends the run");
    // a delete waits the same way
    let src = "try\n   transaction\n      delete orders, '1'\n   end transaction\ncatch 'sys.lock.timeout'\n   print 'delete timed out'\nend try\n";
    let t0 = std::time::Instant::now();
    assert_eq!(go_ok(src, &db), "delete timed out\n");
    assert!(t0.elapsed() >= Duration::from_millis(55), "{:?}", t0.elapsed());
}

#[test]
fn df14_write_record_on_a_plain_file_waits_the_block_wait_in_a_block_and_is_refused_at_once_outside() {
    let db = typed_db();
    put(&db, "orders", "1", "2026-01-01\u{1d}5.00\u{1d}ann");
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).unwrap();
    // outside a block: refused at once with the lock wait at 10 s (the write record's own lock no longer waits the 30 s / 10 s)
    db.db.set_lock_timeout(Duration::from_secs(10));
    let src = "o = read(orders, '1')\no.customer = 'bob'\ntry\n   write o\ncatch 'sys.lock.refused'\n   print 'refused'\nend try\n";
    let t0 = std::time::Instant::now();
    assert_eq!(go_ok(src, &db), "refused\n");
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    // `write x to FILE, id` outside a block: the same
    let src = "try\n   write 'x' to orders, '1'\ncatch 'sys.lock.refused'\n   print 'refused'\nend try\n";
    let t0 = std::time::Instant::now();
    assert_eq!(go_ok(src, &db), "refused\n");
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    // inside a block: it waits, then `sys.lock.timeout`
    db.db.set_lock_timeout(Duration::from_millis(300));
    let src = "o = read(orders, '1')\no.customer = 'bob'\ntry\n   transaction\n      write o\n   end transaction\ncatch 'sys.lock.timeout'\n   print 'timed out'\nend try\n";
    let t0 = std::time::Instant::now();
    assert_eq!(go_ok(src, &db), "timed out\n");
    assert!(t0.elapsed() >= Duration::from_millis(250), "{:?}", t0.elapsed());
    assert_eq!(stored(&db, "orders", "1").unwrap(), "2026-01-01\u{1d}5.00\u{1d}ann");
    drop(other);
}

#[test]
fn s6_write_in_a_transaction_waits_until_the_holder_lets_go() {
    let db = plain_db();
    db.db.set_lock_timeout(Duration::from_secs(10));
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).unwrap();
    let k = ks(&db, "orders");
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        other.unlock_record(k, b"1");
        other
    });
    let src = "transaction\n   write 'a' to orders, '2'\n   write 'b' to orders, '1'\nend transaction\nprint 'done'\n";
    let t0 = std::time::Instant::now();
    let out = go_ok(src, &db);
    let took = t0.elapsed();
    let _other = holder.join().unwrap();
    assert_eq!(out, "done\n");
    assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(8), "waited for the holder, not for the timeout: {:?}", took);
    assert_eq!(stored(&db, "orders", "1").unwrap(), "b");
    assert_eq!(stored(&db, "orders", "2").unwrap(), "a", "the block committed");
}

#[test]
fn s6_write_in_a_transaction_times_out_and_undoes_the_block() {
    let db = plain_db();
    db.db.set_lock_timeout(Duration::from_millis(200));
    let mut other = db.session();
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).unwrap();
    let src = "try\n   transaction\n      write 'a' to orders, '2'\n      write 'b' to orders, '1'\n   end transaction\ncatch 'sys.lock.timeout' as e\n   print 'caught ':e.code\nend try\nprint has(orders, '2')\n";
    let t0 = std::time::Instant::now();
    let out = go_ok(src, &db);
    assert!(t0.elapsed() >= Duration::from_millis(180), "{:?}", t0.elapsed());
    assert_eq!(out, "caught sys.lock.timeout\n0\n");
    assert_eq!(stored(&db, "orders", "1"), None);
    assert_eq!(stored(&db, "orders", "2"), None, "the block's other write is undone");
    drop(other);
}

#[test]
fn s6_locks_released_by_write_and_kept_in_transaction() {
    let db = plain_db();
    // (the READU / WRITE / WRITEU / RELEASE forms and `recordlocked` are refused since names stage 2 part B; the converter writes the
    // pair as a `transaction`, and this proves the same: the work of the block is done when it ends, and the record is free for another
    // session after it - after the write of the pair, and after a block that was rolled back)
    let mut other = db.session();
    let src = "transaction\n   r = read_or_new(orders, '1')\n   write 'v' to orders, '1'\nend transaction\ntransaction\n   write 'w' to orders, '1'\n   rollback\nend transaction\n";
    go_ok(src, &db);
    assert_eq!(stored(&db, "orders", "1").unwrap(), "v");
    other.lock_record(ks(&db, "orders"), b"1", Mode::Update).expect("the record is free after the blocks");
    // and the converter's rewrite of the old pair runs and writes
    let (t, reports) = {
        let r = basic_check::convert::convert_source("t.bas", "open 'orders' to f then null else stop 'x'\nreadu r from f, '2' then null else r = ''\nwrite 'v2' to f, '2'\nrelease f, '2'\n", &basic_check::Options::default(), None);
        (r.text, r.reports)
    };
    assert!(reports.is_empty(), "{:?}\n{}", reports, t);
    go_ok(&t, &db);
    assert_eq!(stored(&db, "orders", "2").unwrap(), "v2");
}

#[test]
fn s6_transactions_commit_and_rollback() {
    let db = plain_db();
    // (`begin transaction` ... `commit` is refused since names stage 2 part B, row 116: the block's end commits)
    let src = "transaction\n   write 'one' to orders, '1'\n   write 'two' to orders, '2'\nend transaction\ntransaction\n   write 'three' to orders, '3'\n   rollback\nend transaction\nif has(orders, '3') then print 'present' else print 'absent'\nif has(orders, '1') then print read(orders, '1') else print 'absent'\n";
    assert_eq!(go_ok(src, &db), "absent\none\n");
    assert_eq!(stored(&db, "orders", "2").unwrap(), "two");
    assert_eq!(stored(&db, "orders", "3"), None);
}

#[test]
fn s6_end_transaction_without_commit_is_a_loud_rollback() {
    let db = plain_db();
    // (the old block that ended without `commit` rolled back loudly; it is refused since names stage 2 part B, and the converter leaves
    // it for a person with the reason.  In the current language the end of the block commits, and only `rollback` or an error undoes it)
    let e = compile_err("begin transaction\n   write 'never' to orders, '9'\nend transaction\n");
    assert!(e.iter().any(|m| m.starts_with("B0260") && m.contains("transaction")), "{:?}", e);
    go_ok("transaction\n   write 'kept' to orders, '9'\nend transaction\n", &db);
    assert_eq!(stored(&db, "orders", "9").unwrap(), "kept", "the end of the block commits");
    let r = go("transaction\n   write 'never' to orders, '8'\n   x = 1 / 0\nend transaction\n", &db);
    assert!(r.result.is_err());
    assert_eq!(stored(&db, "orders", "8"), None, "an error undoes the block");
}

#[test]
fn s6_error_inside_try_rolls_back_a_transaction_begun_inside() {
    let db = plain_db();
    let src = "open 'orders' to f then null else stop 'x'\ntry\n   begin transaction\n      write 'a' to f, '5'\n      x = 1 / 0\n      commit\n   end transaction\ncatch sys.program.div_zero\n   print 'caught'\nend\nread r from f, '5' then print 'present' else print 'absent'\n";
    assert_eq!(go_ok(src, &db), "caught\nabsent\n");
}

#[test]
fn s6_open_transaction_at_run_end_is_rolled_back_and_reported() {
    let db = plain_db();
    let src = "open 'orders' to f then null else stop 'x'\ntransaction start\nwrite 'a' to f, '5'\n";
    let r = go(src, &db);
    assert!(r.result.is_ok());
    assert!(r.vm.warnings().iter().any(|w| w.contains("Rolling back uncommitted transactions")));
    assert_eq!(stored(&db, "orders", "5"), None);
}

#[test]
fn s5_5_select_orders_by_id_bytes_and_list_zero_within_a_run() {
    let db = plain_db();
    for id in ["10", "9", "2", "100"] {
        put(&db, "orders", id, "x");
    }
    let src = "open 'orders' to f then null else stop 'x'\nselect f\nloop\n   readnext id else exit\n   print id\nrepeat\n";
    // SELECT order is the id's byte order: 10 before 9
    assert_eq!(go_ok(src, &db), "10\n100\n2\n9\n");
    // the writable @SELECTED is gone (a compile error that says so; the converter keeps a variable of the program's own)
    let e = compile_err("select f\nprint @selected\n");
    assert!(e.iter().any(|m| m.starts_with("B0203") && m.contains("SELECTED")), "{:?}", e);
}

#[test]
fn s5_5_named_numbered_lists_and_list_variables() {
    let db = plain_db();
    for id in ["a", "b", "c"] {
        put(&db, "orders", id, "x");
    }
    // (the numbered forms `select f to 3`, `readnext i from 3`, `getlist 'mine' to 5` are refused since names stage 3, B0236 / B0238, and
    // `rows_138_and_139_numbered_lists_name_for_each_and_a_saved_query` in basic-check/tests/names_stage3.rs proves it; this test proves
    // the same lists - the default list, a list variable, a formed and read list, a saved and fetched list - without a number)
    let src = "open 'orders' to f then null else stop 'x'\nselect f\nreadnext i then print i\nselectv f to lv\nreadnext j from lv then print j\nreadnext j from lv then print j\nreadnext k then print k\nformlist 'x':@fm:'y' to 1\nreadlist all from 1 then print dcount(all, @fm) else print 'none'\nreadlist again from 1 then print 'again' else print 'consumed'\nselect f\nsavelist 'mine' then null else null\ngetlist 'mine' then print 'got' else print 'no'\nreadnext z then print z\n";
    assert_eq!(go_ok(src, &db), "a\na\nb\nb\n2\nconsumed\ngot\na\n");
}

#[test]
fn s9_list_zero_survives_in_a_console_session_but_never_into_an_api_run() {
    let db = plain_db();
    put(&db, "orders", "1", "x");
    let r = go("open 'orders' to f then null else stop 'x'\nselect f\n", &db);
    let mut r = r;
    let sess = r.vm.take_session();
    // a console command continues the session: a bare READNEXT sees the list
    let mut vm = Vm::new(cfg(), std::sync::Arc::new(Default::default()), build("readnext id then print 'next ':id else print 'none'\n"), vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_session(sess);
    vm.run().unwrap();
    assert_eq!(buf.text(), "next 1\n");
    // an API run starts with no lists
    let mut vm = Vm::new(cfg(), std::sync::Arc::new(Default::default()), build("readnext id then print 'next ':id else print 'none'\n"), vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.run().unwrap();
    assert_eq!(buf.text(), "none\n");
}

#[test]
fn s9_execute_select_then_bare_readnext_sets_list_zero() {
    let mut st = StubExecutor::default();
    st.execs.push(("SELECT ORDERS".into(), ExecResult { list: Some(vec!["q1".into(), "q2".into()]), ..Default::default() }));
    let r = run_with("execute 'SELECT ORDERS'\nloop\n   readnext id else exit\n   print id\nrepeat\n", cfg(), &[], &[], None, Some(st));
    assert!(r.result.is_ok(), "{:?}", r.result);
    assert_eq!(r.out, "q1\nq2\n");
}

#[test]
fn s9_execute_runs_its_stub_and_an_unknown_command_fails() {
    let mut st = StubExecutor::default();
    st.execs.push(("ASK".into(), ExecResult { output: "ok\n".into(), ..Default::default() }));
    let r = run_with("execute 'ASK' capturing out\nprint out\n", cfg(), &[], &[], None, Some(st));
    assert_eq!(r.out, "ok\n");
    assert!(r.result.is_ok());
    let st2 = StubExecutor::default();
    let r = run_with("execute 'UNKNOWN'\n", cfg(), &[], &[], None, Some(st2));
    assert_eq!(r.result.unwrap_err().code, "sys.execute.failed");
}

#[test]
fn s4_7_call_stub_replaces_a_subroutine() {
    let mut st = StubExecutor::default();
    st.calls.insert("price_order".into(), Ok(vec![None, Some("42.50".into())]));
    let r = run_with("total = 0\ncall price_order('o1', total)\nprint total\n", cfg(), &[], &[], None, Some(st));
    assert_eq!(r.out, "42.50\n");
}

// ---- legacy forms (design section 7): an old money and date program, unchanged
const MONEY_PROGRAM: &str = "$legacy.forms\nopen 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then null else stop 'no record'\nprint oconv(r<1>, 'D4/')\nprint oconv(r<2>, 'MD2')\nr<2> = r<2> + 250\nr<1> = r<1> + 30\nwrite r to f, 'O2'\nread s from f, 'O2' then print oconv(s<1>, 'D2/'):' ':oconv(s<2>, 'MD2,')\n";

#[test]
fn s7_legacy_forms_end_to_end() {
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    // (`$legacy_forms` is refused since names stage 2 part B, row 120: a date is not a day number and a scaled number is not an integer
    // any more.  The same money program in the current language reads the stored forms, adds a day count and an amount by name, and
    // writes the same stored forms back.)
    let e = compile_err("$legacy_forms\nprint 1\n");
    assert!(e.iter().any(|m| m.starts_with("B0263") && m.contains("LEGACY_FORMS")), "{:?}", e);
    let src = "r = read(orders, 'O1')\nprint format(r<1>, 'date.short')\nprint r<2>\nr<2> = r<2> + 2.5\nr<1> = add_days(r<1>, 30)\nwrite r to orders, 'O2'\ns = read(orders, 'O2')\nprint format(s<1>, 'date.short'):' ':format(s<2>, 'money')\n";
    let out = go_ok(src, &db);
    assert_eq!(out, "11/23/2026\n12.00\n12/23/2026 $14.50\n");
    assert_eq!(stored(&db, "orders", "O2").unwrap(), "20261223\u{1d}14.50\u{1d}ACME", "stored forms are digits and fixed scale");
}

#[test]
fn s7_legacy_forms_compile_option_applies_to_imported_code() {
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    // (the directive is refused, so imported code arrives through the converter: it drops the line, rewrites the conversions it can,
    // lists the money code that needs the form of the value, and the converted program compiles as a current one)
    let r = basic_check::convert::convert_source("t.bas", MONEY_PROGRAM, &basic_check::Options::default(), None);
    assert!(!r.text.to_lowercase().contains("legacy"), "{}", r.text);
    assert!(!r.text.contains("open ") && !r.text.contains("read r from"), "{}", r.text);
    assert!(r.errors_after == 0 || r.reports.iter().any(|x| x.why.contains("LEGACY_FORMS") || x.code == "B0198"), "{:?}\n{}", r.reports, r.text);
    let _ = db;
}

#[test]
fn s7_new_programs_see_stored_forms_and_tags() {
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    let src = "open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then null else stop 'no record'\nd = r<1>\nprint d\nprint r<2>\nprint d = '2026-11-23'\nprint fmt(r<2>, 'R#8')\ntotal = r<2> * 2\nprint total\n";
    // the date is the stored digits; a literal in ISO form means the same date
    assert_eq!(go_ok(src, &db), "20261123\n12.00\n1\n   12.00\n24\n");
}

fn tag_error(src: &str) -> RunError {
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    let full = format!("open 'orders' to f then null else stop 'no file'\nread r from f, 'O1' then null else stop 'no record'\n{}", src);
    let e = go(&full, &db).result.unwrap_err();
    assert_eq!(e.code, "value.wrong_kind", "{} -> {}", src, e.message);
    e
}

#[test]
fn s7_tags_forbidden_conversions_are_refused() {
    // what OCONV was given a date value is what `wmv basic convert` writes: iso.date wants a day number, so a date value is refused
    tag_error("x = oconv(r<1>, 'D4/')\n");
    tag_error("d = r<1>\nx = oconv(d, 'D')\n");
    // the named conversions take the typed values themselves
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    let ok = "open 'orders' to f then null else stop 'x'\nread r from f, 'O1' then null else stop 'x'\nprint format(r<1>, 'date.short'):' ':format(r<1>, 'yyyy-mm-dd'):' ':format(r<2>, 'money'):' ':format(r<2>)\n";
    assert_eq!(go_ok(ok, &db), "11/23/2026 2026-11-23 $12.00 12.00\n");
}

#[test]
fn s7_tags_forbidden_comparisons_and_arithmetic_are_refused() {
    tag_error("if r<1> > 20000 then print 'x'\n");
    tag_error("d = r<1>\nif 20000 < d then print 'x'\n");
    tag_error("x = r<1> + 1\n");
    tag_error("d = r<1>\nx = date() - d\n");
    tag_error("x = today() > date()\n");
    // allowed: same kind, ISO text, explicit conversion
    let db = typed_db();
    put(&db, "orders", "O1", "20261123\u{1d}12.00\u{1d}ACME");
    let ok = "open 'orders' to f then null else stop 'x'\nread r from f, 'O1' then null else stop 'x'\nprint r<1> = today()\nprint r<1> < '2027-01-01'\nprint date.diff(r<1>, '2026-11-01')\nprint day.number(r<1>) - 1\nprint iso.date(day.number(r<1>) + 1)\nprint date.add(r<1>, 7)\n";
    assert_eq!(go_ok(ok, &db), "1\n1\n22\n21511\n20261124\n20261130\n");
}

fn checked_db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    cat.add(
        "orders",
        vec![
            FieldInfo { name: "ORDER.DATE".into(), ty: FieldType::Date, checked: true },
            FieldInfo { name: "AMOUNT".into(), ty: FieldType::Number { scale: 2 }, checked: false },
            FieldInfo { name: "CUSTOMER".into(), ty: FieldType::Text, checked: false },
        ],
    );
    MemDb::new(cat)
}

#[test]
fn a_checked_field_refuses_a_value_that_does_not_fit_and_an_unchecked_one_keeps_its_text() {
    // checked: record.invalid, naming the field; nothing stored
    let db = checked_db();
    let w = "open 'orders' to f then null else stop 'x'\nrec = ''\nrec<1> = parse('11/12/26', 'date')\nwrite rec to f, 'N1'\n";
    let r = go(w, &db);
    let e = r.result.unwrap_err();
    assert_eq!(e.code, "record.invalid");
    assert!(e.message.contains("ORDER.DATE") && e.message.contains("11/12/26"), "{}", e.message);
    assert_eq!(stored(&db, "orders", "N1"), None);
    // a record built with `:` from a piece that is Invalid reaches the same refusal (the verifier's repro, AMOUNT checked)
    let mut cat = SimpleCatalog::default();
    cat.add(
        "orders",
        vec![FieldInfo { name: "ODATE".into(), ty: FieldType::Date, checked: false }, FieldInfo { name: "AMOUNT".into(), ty: FieldType::Number { scale: 2 }, checked: true }],
    );
    let db = MemDb::new(cat);
    let src = "open 'orders' to f else stop 'no'\nr = '2026-01-01':fm:parse('twelve', 'number(2)')\ntry\n   write r to f, 'O2'\ncatch record.invalid\n   print 'refused'\nend try\n";
    let r = go(src, &db);
    assert_eq!(r.out, "refused\n", "{:?}", r.result);
    assert_eq!(stored(&db, "orders", "O2"), None);
    let e = go("open 'orders' to f else stop 'no'\nr = '2026-01-01':fm:parse('twelve', 'number(2)')\nwrite r to f, 'O2'\n", &db).result.unwrap_err();
    assert_eq!(e.code, "record.invalid");
    assert!(e.message.contains("AMOUNT"), "{}", e.message);
    // unchecked: stored as its original text (the catalog allows it), and the run counts it as written
    let db = typed_db();
    let r = go("open 'orders' to f then null else stop 'x'\nrec = ''\nrec<1> = parse('11/12/26', 'date')\nwrite rec to f, 'N1'\n", &db);
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert_eq!(stored(&db, "orders", "N1").unwrap(), "11/12/26");
    assert_eq!(r.vm.invalid_counts(), InvalidCounts { read: 0, made: 1, written: 1 });
}

#[test]
fn reading_a_typed_field_that_does_not_fit_gives_an_invalid_value_that_propagates() {
    let db = typed_db();
    put(&db, "orders", "B1", "11/12/26\u{1d}twelve\u{1d}ACME");
    // the measurement of 24 Nov 2026 (basic-batch2b.md section 0), repeated: it used to stop the program
    let src = "open 'orders' to f then null else stop 'x'\nread r from f, 'B1' then null else stop 'x'\nd = r<1>\namt = r<2>\nprint is.invalid(d):is.invalid(amt)\nprint original(d):' ':original(amt)\nprint d\nprint (amt + 1)\nprint (date.add(d, 3))\nprint (d = d):(d <> d):(d < '2026-01-01')\nprint is.invalid(amt * 2 + 1)\nprint '[':format(d):']'\nprint r<3>\n";
    let r = go(src, &db);
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?}", r.result);
    assert_eq!(r.out, "11\n11/12/26 twelve\n<invalid: 11/12/26>\n<invalid: twelve>\n<invalid: 11/12/26>\n000\n1\n[<invalid: 11/12/26>]\nACME\n");
    assert_eq!(r.vm.invalid_counts(), InvalidCounts { read: 2, made: 4, written: 0 });
    // (made: `amt + 1`, `date.add(d, 3)`, and the two later computations from an Invalid value - each operation once)
}

#[test]
fn s7_typed_writes_that_are_not_data_problems_are_still_checked() {
    let db = typed_db();
    let w = |v: &str| format!("open 'orders' to f then null else stop 'x'\nrec = ''\nrec<1> = {}\nwrite rec to f, 'N1'\n", v);
    let _ = w;
    // an ISO text, or a tagged value, is accepted; a number field is held at its fixed scale
    go_ok("open 'orders' to f then null else stop 'x'\nrec = ''\nrec<1> = '2026-11-23'\nrec<2> = 12\nrec<3> = 'ACME'\nwrite rec to f, 'N2'\nrec<1> = today()\nwrite rec to f, 'N3'\n", &db);
    assert_eq!(stored(&db, "orders", "N2").unwrap(), "20261123\u{1d}12.00\u{1d}ACME", "an ISO date is stored as digits, and 12 as 12.00, never 12");
    assert_eq!(stored(&db, "orders", "N3").unwrap(), "20261123\u{1d}12.00\u{1d}ACME");
    let e = go("open 'orders' to f then null else stop 'x'\nrec = ''\nrec<2> = 1.234\nwrite rec to f, 'N4'\n", &db).result.unwrap_err();
    assert_eq!(e.code, "sys.data.scale", "a number with more decimals than the scale would lose digits");
}

#[test]
fn s7_one_clock_across_a_run_and_frozen_in_tests() {
    // two reads of the clock agree even if the real clock moves between them: it is read once
    let src = "a = now()\nsleep 0\nb = now()\nprint a = b\n";
    let r = run_with(src, Config { clock: Clock::system(), ..cfg() }, &[], &[], None, None);
    assert_eq!(r.out, "1\n");
}

#[test]
fn real_on_disk_database_runs_a_program() {
    // the same statements against a real encrypted database file, through the `db` crate
    let dir = std::env::temp_dir().join(format!("tfmd-bvm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.join("shop");
    let keyf = db::master::next_to(&base);
    let key = db::master::generate(&keyf).unwrap();
    let d = std::sync::Arc::new(db::Database::create(&base, &key).unwrap());
    {
        use store::Reader;
        let _ = d.store().get(store::ks::FILES, b"x");
        d.catalog().apply("t", "t", &text::json::parse(r#"{"op":"create_file","file":"orders"}"#).unwrap()).unwrap();
    }
    let prog = build("open 'orders' to f then null else stop 'no file'\nwrite 'hello' to f, 'K1'\nread r from f, 'K1' then print r\nselect f\nreadnext id then print id\n");
    let mut vm = Vm::new(cfg(), std::sync::Arc::new(Default::default()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(DbContext { db: d.txn().clone(), session: d.session(), catalog: d.catalog().clone() });
    let r = vm.run();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(r.is_ok(), "{:?}", r);
    assert_eq!(buf.text(), "hello\nK1\n");
}

// ---- DF-29 (FD29-7, T12): a list a run holds is charged to its memory until it leaves ----------------------------------------------

fn df29_db() -> MemDb {
    let db = plain_db();
    for i in 0..100 {
        put(&db, "orders", &format!("id{:04}", i), "x");
    }
    db
}

fn df29_run(src: &str, memory: usize, db: &MemDb) -> Run {
    let mut c = cfg();
    c.limits.memory = memory;
    run_with(src, c, &[], &[], Some(db), None)
}

#[test]
fn df29_saving_lists_without_end_stops_with_the_memory_error() {
    let db = df29_db();
    // each list is 100 ids of 24 + 6 bytes = 3,000 bytes; 100,000 bytes hold about 30 of them
    let src = "open 'orders' to f then null else stop 'x'\nn = 0\nloop\n   n = n + 1\n   select f\n   savelist 'n':n then null else null\n   if n >= 500 then\n      exit\n   end if\nrepeat\nprint 'done'\n";
    let r = df29_run(src, 100_000, &db);
    assert_eq!(r.result.unwrap_err().code, "sys.limit.memory", "{:?}", r.out);
}

#[test]
fn df29_a_run_that_saves_and_deletes_in_a_loop_does_not_stop() {
    let db = df29_db();
    let src = "open 'orders' to f then null else stop 'x'\nn = 0\nloop\n   n = n + 1\n   select f\n   savelist 'n' then null else null\n   getlist 'n' then null else null\n   readlist all then null else null\n   deletelist 'n' then null else null\n   if n >= 500 then\n      exit\n   end if\nrepeat\nprint 'done'\n";
    let r = df29_run(src, 100_000, &db);
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?} {:?}", r.result, r.out);
    assert_eq!(r.out, "done\n");
}

#[test]
fn df29_replacing_and_clearing_a_held_list_refunds_it() {
    let db = df29_db();
    // a hundred SELECTs into slot 0 each replace the last; CLEARSELECT empties it; READNEXT frees nothing but moves the position
    let src = "open 'orders' to f then null else stop 'x'\nn = 0\nloop\n   n = n + 1\n   select f\n   readnext id then null else null\n   if n >= 500 then\n      exit\n   end if\nrepeat\nclearselect\nselect f\nformlist 'a':@fm:'b'\nclearselect\nprint 'done'\n";
    let r = df29_run(src, 100_000, &db);
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?} {:?}", r.result, r.out);
    assert_eq!(r.out, "done\n");
}

/// An executor that leaves a list of 100 ids active, as an EXECUTEd SELECT does (C22: `wmv basic run` has no EXECUTE yet).
struct Selecting;
impl Executor for Selecting {
    fn execute(&mut self, _req: &ExecRequest) -> Result<ExecResult, String> {
        Ok(ExecResult { list: Some((0..100).map(|i| format!("id{:04}", i)).collect()), ..Default::default() })
    }
}

fn df29_exec(src: &str, memory: usize) -> Run {
    let db = df29_db();
    let prog = build(src);
    let mut c = cfg();
    c.limits.memory = memory;
    let mut vm = Vm::new(c, std::sync::Arc::new(Default::default()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(db.context());
    vm.set_executor(Box::new(Selecting));
    let result = vm.run();
    Run { result, out: buf.text(), vm }
}

#[test]
fn df29_an_executed_selects_list_is_charged_and_refunded() {
    // each EXECUTE replaces list 0: the old list is refunded, the new one charged first - 500 of them fit in 100,000 bytes
    let r = df29_exec("n = 0\nloop\n   n = n + 1\n   execute 'SELECT ORDERS'\n   if n >= 500 then\n      exit\n   end if\nrepeat\nprint 'done'\n", 100_000);
    assert!(matches!(r.result, Ok(Outcome::Finished)), "{:?} {:?}", r.result, r.out);
    // kept by SAVELIST under a name each time, the lists add up and the run stops with the memory error
    let r = df29_exec("n = 0\nloop\n   n = n + 1\n   execute 'SELECT ORDERS'\n   savelist 'n':n then null else null\n   if n >= 500 then\n      exit\n   end if\nrepeat\nprint 'done'\n", 100_000);
    assert_eq!(r.result.unwrap_err().code, "sys.limit.memory");
}

#[test]
fn df29_a_list_that_does_not_fit_is_not_stored() {
    let db = df29_db();
    // one list of 3,000 bytes against a memory of 2,000 more than the run's own baseline cannot be held: the error comes at the SELECT
    let src = "open 'orders' to f then null else stop 'x'\nselect f\nprint 'not reached'\n";
    let r = df29_run(src, 2_000, &db);
    assert_eq!(r.result.unwrap_err().code, "sys.limit.memory");
    assert_eq!(r.out, "");
}
