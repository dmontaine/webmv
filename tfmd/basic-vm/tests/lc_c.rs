// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! LC-C in BASIC: money in the rows of a group (names table M11: each row follows its own row's currency, or the record's), the plain
//! number with grouped digits where the currency field is encrypted (clarifications 6, 21), and DF-4: a run that holds no field key
//! (the command line) reads an encrypted field as the mask `***` and cannot set or change it - nothing is written - while a record
//! written back as it was read keeps its seal.
mod common;
use basic_compile::{compile, CompileOptions, Deployment};
use basic_vm::harness::*;
use basic_vm::*;
use common::*;
use std::sync::Arc;

const FM: char = '\u{1d}';
const VM_: char = '\u{1e}';
const SEAL: &str = "\u{1}e2:abcdef";

/// INV: rcur, the group LINES (amt with its row's lcur, lcur, ramt with the record's rcur), secret (encrypted), total (money whose
/// currency field ecur is encrypted), ecur (encrypted).
fn db() -> MemDb {
    let mut cat = SimpleCatalog::default();
    let f = |n: &str, t: FieldType| FieldInfo { name: n.into(), ty: t, checked: false };
    let sh = |list: bool, group: Option<&str>| FieldShape { list, group: group.map(String::from), refto: None };
    cat.add_shaped(
        "inv",
        vec![
            f("rcur", FieldType::Text),
            f("amt", FieldType::Number { scale: 2 }),
            f("lcur", FieldType::Text),
            f("ramt", FieldType::Number { scale: 2 }),
            f("secret", FieldType::Text),
            f("total", FieldType::Number { scale: 2 }),
            f("ecur", FieldType::Text),
        ],
        vec![sh(false, None), sh(true, Some("lines")), sh(true, Some("lines")), sh(true, Some("lines")), sh(false, None), sh(false, None), sh(false, None)],
    );
    let info = cat.files.last_mut().unwrap();
    info.money = vec![
        None,
        Some(MoneySpec { code: None, from: None, row_from: Some(2) }),
        None,
        Some(MoneySpec { code: None, from: Some(0), row_from: None }),
        None,
        Some(MoneySpec { code: None, from: None, row_from: None }),
        None,
    ];
    info.encrypted = vec![false, false, false, false, true, false, true];
    // INV2: the same member names, but this person may not read the currency fields: no money spec at all (plain numbers)
    let mut inv2 = cat.files.last().unwrap().clone();
    inv2.name = "inv2".into();
    inv2.keyspace += 1;
    inv2.money = vec![None; 7];
    cat.files.push(inv2);
    let d = MemDb::new(cat);
    let ks = d.catalog.file("inv").unwrap().keyspace;
    let ks2 = d.catalog.file("inv2").unwrap().keyspace;
    let mut s = d.session();
    let same = |rcur: &str| format!("{rcur}{FM}10.00{VM_}20.00{FM}EUR{VM_}USD{FM}1.50{VM_}2.50{FM}{FM}{FM}");
    s.write(ks, b"I3", same("USD").as_bytes()).unwrap();
    s.write(ks, b"I4", same("GBP").as_bytes()).unwrap();
    s.write(ks2, b"J1", same("USD").as_bytes()).unwrap();
    let big = |f: &str| vec![f; 5000].join(&VM_.to_string());
    s.write(ks, b"BIG", format!("GBP{FM}{}{FM}{}{FM}{}{FM}{FM}{FM}", big("1.00"), big("EUR"), big("2.00")).as_bytes()).unwrap();
    // more than 4096 DISTINCT text currencies, one per row
    let texts: Vec<String> = (0..4200).map(|i| format!("pts{i}")).collect();
    s.write(ks, b"TXT", format!("GBP{FM}{}{FM}{}{FM}{}{FM}{FM}{FM}", vec!["1.00"; 4200].join(&VM_.to_string()), texts.join(&VM_.to_string()), vec!["2.00"; 4200].join(&VM_.to_string())).as_bytes()).unwrap();
    let rec = |rcur: &str, amt: &str, lcur: &str, ramt: &str, secret: &str, total: &str, ecur: &str| format!("{rcur}{FM}{amt}{FM}{lcur}{FM}{ramt}{FM}{secret}{FM}{total}{FM}{ecur}");
    s.write(ks, b"I1", rec("GBP", &format!("10.00{VM_}20.00"), &format!("EUR{VM_}USD"), &format!("1.50{VM_}2.50"), SEAL, "1234.50", "\u{1}e2:cur").as_bytes()).unwrap();
    s.write(ks, b"I2", rec("JPY", &format!("5.00{VM_}6.00"), &format!("{VM_}XYZ"), &format!("1.50{VM_}2.50"), "", "", "").as_bytes()).unwrap();
    d
}

fn go(d: &MemDb, src: &str) -> Result<String, RunError> {
    let prog = match compile("t.bas", src, &CompileOptions::default()) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|x| x.text()).collect::<Vec<_>>().join("\n")),
    };
    let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(d.context());
    match vm.run() {
        Ok(Outcome::Finished) => Ok(buf.text()),
        Err(e) => Err(e),
    }
}

fn stored(d: &MemDb, id: &str) -> Option<String> {
    let ks = d.catalog.file("inv").unwrap().keyspace;
    d.session().read(ks, id.as_bytes()).unwrap().map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn field(rec: &str, n: usize) -> String {
    rec.split(FM).nth(n).unwrap_or("").to_string()
}

#[test]
fn a_group_column_follows_its_own_rows_currency() {
    let d = db();
    let src = "o = read(inv, 'I1')\nprint format(o.lines[1].amt)\nprint format(o.lines[2].amt)\no2 = read(inv, 'I2')\nprint format(o2.lines[1].amt)\nprint format(o2.lines[2].amt)\n";
    // each row its own currency; an empty one is the plain number; a text that is not a code follows the number
    assert_eq!(go(&d, src).unwrap(), "\u{20ac}10.00\n$20.00\n5.00\n6.00 XYZ\n");
}

#[test]
fn a_group_column_whose_currency_field_is_the_records_follows_the_record() {
    let d = db();
    let src = "o = read(inv, 'I1')\nprint format(o.lines[1].ramt)\nprint format(o.lines[2].ramt)\no2 = read(inv, 'I2')\nprint format(o2.lines[1].ramt)\n";
    // the same two rows in two records: each record's own currency (the larger of the field's places and the currency's)
    assert_eq!(go(&d, src).unwrap(), "\u{a3}1.50\n\u{a3}2.50\n\u{a5}1.50\n");
}

#[test]
fn an_encrypted_currency_field_gives_the_plain_number_with_grouped_digits_on_the_command_line() {
    let d = db();
    // clarification 6 / 21: the plain number, grouped, with the field's places - never 1234.50, never the currency
    assert_eq!(go(&d, "o = read(inv, 'I1')\nprint format(o.total)\nprint o.total\n").unwrap(), "1,234.50\n1234.50\n");
}

#[test]
fn command_line_basic_reads_an_encrypted_field_as_the_mask() {
    let d = db();
    let out = go(&d, "o = read(inv, 'I1')\nprint o.secret\nprint o.ecur\nr = read(inv, 'I2')\nprint '[' : r.secret : ']'\n").unwrap();
    assert_eq!(out, "***\n***\n[]\n");
    assert!(!out.contains("e2:"), "{}", out);
    // a loop reads it as the mask too
    assert_eq!(go(&d, "for each o in inv\n   print o.id : ' ' : o.secret\nnext o\n").unwrap(), "BIG \nI1 ***\nI2 \nI3 \nI4 \nTXT \n");
}

#[test]
fn a_write_that_sets_or_changes_an_encrypted_field_is_refused_and_nothing_is_written() {
    let d = db();
    let before = stored(&d, "I1").unwrap();
    let e = go(&d, "o = read(inv, 'I1')\no.secret = 'ZZZ'\nwrite o\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted", "{:?}", e);
    assert!(e.message.contains("secret"), "{}", e.message);
    assert_eq!(stored(&d, "I1").unwrap(), before);
    // the currency field is one too
    let e = go(&d, "o = read(inv, 'I1')\no.ecur = 'ZZZ'\nwrite o\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted");
    assert_eq!(stored(&d, "I1").unwrap(), before);
    // a field of a record that has none yet is a set as well, and a new record is refused whole
    let e = go(&d, "o = read(inv, 'I2')\no.secret = 'ZZZ'\nwrite o\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted");
    assert_eq!(field(&stored(&d, "I2").unwrap(), 4), "");
    let e = go(&d, "o = new(inv)\no.rcur = 'USD'\no.secret = 'ZZZ'\nwrite o to 'I9'\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted");
    assert!(stored(&d, "I9").is_none());
    // clearing one is a change
    let e = go(&d, "o = read(inv, 'I1')\no.secret = ''\nwrite o\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted");
    assert_eq!(stored(&d, "I1").unwrap(), before);
}

#[test]
fn a_record_written_back_as_it_was_read_keeps_its_seal() {
    let d = db();
    // the mask sent back, or the field left alone: the sealed values stay exactly as they were
    go(&d, "o = read(inv, 'I1')\no.rcur = 'USD'\nwrite o\n").unwrap();
    let after = stored(&d, "I1").unwrap();
    assert_eq!(field(&after, 0), "USD");
    assert_eq!(field(&after, 4), SEAL);
    assert_eq!(field(&after, 6), "\u{1}e2:cur");
    go(&d, "o = read(inv, 'I1')\no.secret = o.secret\no.rcur = 'GBP'\nwrite o\n").unwrap();
    let after = stored(&d, "I1").unwrap();
    assert_eq!(field(&after, 4), SEAL);
    assert_eq!(field(&after, 0), "GBP");
    // a plain field of a record with no encrypted value still writes
    go(&d, "o = read(inv, 'I2')\no.rcur = 'CHF'\nwrite o\n").unwrap();
    assert_eq!(field(&stored(&d, "I2").unwrap(), 0), "CHF");
}

#[test]
fn a_rows_currency_travels_with_it_whatever_is_read_afterwards() {
    let d = db();
    // (a) records I3 (USD) and I4 (GBP) hold rows identical to I1's: reading them later never changes an earlier row held in a variable
    let src = "a = read(inv, 'I3')\nra = a.lines[1]\nb = read(inv, 'I4')\nrb = b.lines[1]\nc = read(inv, 'I3')\nrc = c.lines[2]\nprint format(ra.ramt)\nprint format(rb.ramt)\nprint format(rc.ramt)\nprint format(ra.ramt)\nprint format(ra.amt)\n";
    assert_eq!(go(&d, src).unwrap(), "$1.50\n\u{a3}1.50\n$2.50\n$1.50\n\u{20ac}10.00\n");
}

#[test]
fn a_file_whose_currency_this_person_may_not_read_is_always_plain_in_either_order() {
    let d = db();
    // (b) INV and INV2 share their group's member names; INV2 has no readable currency: its rows are plain, read before or after INV's
    let first = "b = read(inv2, 'J1')\nrb = b.lines[1]\na = read(inv, 'I3')\nra = a.lines[1]\nprint format(rb.amt)\nprint format(rb.ramt)\nprint format(ra.amt)\nprint format(ra.ramt)\n";
    let second = "a = read(inv, 'I3')\nra = a.lines[1]\nb = read(inv2, 'J1')\nrb = b.lines[1]\nprint format(rb.amt)\nprint format(rb.ramt)\nprint format(ra.amt)\nprint format(ra.ramt)\n";
    let want = "10.00\n1.50\n\u{20ac}10.00\n$1.50\n";
    assert_eq!(go(&d, first).unwrap(), want);
    assert_eq!(go(&d, second).unwrap(), want);
}

#[test]
fn a_group_of_more_than_4096_rows_is_all_money() {
    let d = db();
    let src = "o = read(inv, 'BIG')\nn = 0\nm = 0\nfor each l in o.lines\n   if format(l.amt) = '\u{20ac}1.00' then n += 1\n   if format(l.ramt) = '\u{a3}2.00' then m += 1\nnext l\nprint n : ' ' : m\n";
    assert_eq!(go(&d, src).unwrap(), "5000 5000\n");
}

/// ENCG: name, the group G with g1 (plain) and g2 (ENCRYPTED), two rows, both sealed.
fn db_enc_group() -> MemDb {
    let mut cat = SimpleCatalog::default();
    let f = |n: &str| FieldInfo { name: n.into(), ty: FieldType::Text, checked: false };
    let sh = |list: bool, group: Option<&str>| FieldShape { list, group: group.map(String::from), refto: None };
    let amt = FieldInfo { name: "g3".into(), ty: FieldType::Number { scale: 2 }, checked: false };
    cat.add_shaped("encg", vec![f("name"), f("g1"), f("g2"), amt], vec![sh(false, None), sh(true, Some("g")), sh(true, Some("g")), sh(true, Some("g"))]);
    let info = cat.files.last_mut().unwrap();
    info.encrypted = vec![false, false, true, false];
    // g3 is money whose currency field (g2) is encrypted: the catalog's view gives it a spec with no currency to read
    info.money = vec![None, None, None, Some(MoneySpec { code: None, from: None, row_from: None })];
    let d = MemDb::new(cat);
    let ks = d.catalog.file("encg").unwrap().keyspace;
    d.session().write(ks, b"E1", format!("N{FM}a{VM_}b{FM}\u{1}e2:one{VM_}\u{1}e2:two{FM}1234.50{VM_}2.25").as_bytes()).unwrap();
    // E2 as the API writes a multi-valued encrypted field: the WHOLE field is ONE sealed token, whatever the number of rows
    d.session().write(ks, b"E2", format!("N{FM}a{VM_}b{VM_}c{FM}\u{1}e2:whole{FM}1.00{VM_}2.00{VM_}3.00").as_bytes()).unwrap();
    d
}

#[test]
fn a_group_member_sealed_as_one_token_reads_as_a_mask_for_every_row() {
    let d = db_enc_group();
    let stored = || {
        let ks = d.catalog.file("encg").unwrap().keyspace;
        d.session().read(ks, b"E2").unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap()
    };
    let before = stored();
    let out = go(&d, "o = read(encg, 'E2')\nfor each r in o.g\n   print r.g1 : ' ' : r.g2\nnext r\nprint o.g2\n").unwrap();
    assert_eq!(out, "a ***\nb ***\nc ***\n[\"***\",\"***\",\"***\"]\n");
    // the masks sent back (and another field changed) keep the whole seal; a changed or an added row is refused naming the member
    go(&d, "o = read(encg, 'E2')\no.name = 'M'\no.g2 = o.g2\nwrite o\n").unwrap();
    assert_eq!(stored(), before.replacen('N', "M", 1));
    for src in ["o.g2 = ['***', 'X', '***']", "o.g2 = ['***', '***', '***', '***']", "o.g2 = ['***']"] {
        let e = go(&d, &format!("o = read(encg, 'E2')\n{src}\nwrite o\n")).unwrap_err();
        assert_eq!(e.code, "record.encrypted", "{src}");
        assert!(e.message.contains("g2"), "{}", e.message);
    }
    assert_eq!(stored(), before.replacen('N', "M", 1));
}

#[test]
fn a_group_money_member_with_an_encrypted_currency_is_the_plain_number_with_grouped_digits() {
    let d = db_enc_group();
    let out = go(&d, "o = read(encg, 'E1')\nfor each r in o.g\n   print format(r.g3)\nnext r\nprint format(o.g.g3[1])\n").unwrap_or_else(|e| panic!("{:?}", e));
    assert_eq!(out, "1,234.50\n2.25\n1,234.50\n");
}

#[test]
fn an_encrypted_group_member_reads_as_the_mask_per_row_and_a_write_that_changes_a_row_is_refused() {
    let d = db_enc_group();
    let stored = || {
        let ks = d.catalog.file("encg").unwrap().keyspace;
        d.session().read(ks, b"E1").unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap()
    };
    let before = stored();
    // every row reads as the mask, never the sealed token
    let out = go(&d, "o = read(encg, 'E1')\nfor each r in o.g\n   print r.g1 : ' ' : r.g2\nnext r\nprint o.g2\n").unwrap();
    assert_eq!(out, "a ***\nb ***\n[\"***\",\"***\"]\n");
    assert!(!out.contains("e2:"), "{}", out);
    // written back as read (the masks untouched, another field changed): every row keeps its seal
    go(&d, "o = read(encg, 'E1')\no.name = 'M'\nwrite o\n").unwrap();
    let after = stored();
    assert_eq!(after, before.replacen('N', "M", 1));
    go(&d, "o = read(encg, 'E1')\no.g2 = o.g2\nwrite o\n").unwrap();
    assert_eq!(stored(), after);
    // one row changed, a row added, a row removed, the whole member cleared: each refused whole, naming the member, nothing written
    for src in [
        "o = read(encg, 'E1')\no.g2 = ['***', 'CHANGED']\nwrite o\n",
        "o = read(encg, 'E1')\no.g2 = ['***', '***', 'NEW']\nwrite o\n",
        "o = read(encg, 'E1')\no.g2 = ['***']\nwrite o\n",
        "o = read(encg, 'E1')\no.g2 = ['', '']\nwrite o\n",
        "o = read(encg, 'E1')\no.g[1].g2 = 'X'\nwrite o\n",
    ] {
        let e = go(&d, src).unwrap_err();
        assert_eq!(e.code, "record.encrypted", "{src}: {:?}", e);
        assert!(e.message.contains("g2"), "{}", e.message);
        assert_eq!(stored(), after, "{src}");
    }
}

#[test]
fn more_than_4096_distinct_text_currencies_each_row_formats_with_its_own() {
    let d = db();
    // 4200 rows, a different non-code currency text on each: no table of currencies to fill up
    let src = "o = read(inv, 'TXT')\nn = 0\nfor each l in o.lines\n   if format(l.amt) = '1.00 ' : l.lcur then n += 1\nnext l\nprint n\nprint format(o.lines[4200].amt)\nprint format(o.lines[1].amt)\n";
    assert_eq!(go(&d, src).unwrap(), "4200\n1.00 pts4199\n1.00 pts0\n");
}

/// CPU seconds this thread has run (`/proc/thread-self/schedstat`, first field, nanoseconds): a load on the machine does not count; where
/// the file is missing, the wall clock since the first call.
fn cpu_secs() -> f64 {
    match std::fs::read_to_string("/proc/thread-self/schedstat").ok().and_then(|s| s.split_whitespace().next().and_then(|n| n.parse::<u64>().ok())) {
        Some(ns) => ns as f64 / 1e9,
        None => {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
        }
    }
}

#[test]
fn a_pass_over_a_group_by_index_does_not_rebuild_the_group_each_time() {
    let d = db();
    let src = "o = read(inv, 'TXT')\nn = 0\nfor i = 1 to 4200\n   l = o.lines[i]\n   if format(l.amt) = '1.00 ' : l.lcur then n += 1\nnext i\nprint n\nprint format(o.lines[4200].amt)\n";
    // the answers, one untimed pass: 4200 reads of one row each
    assert_eq!(go(&d, src).unwrap(), "4200\n1.00 pts4199\n");
    // (DF-66) the speed is a RATIO, never a wall-clock budget: the same 40 rows (every 105th) read two ways on the same record, each way doing
    // the same work per row.  SLOW rebuilds and parses the whole group for every row (`c = {rows: o.lines}` then `l = c.rows[i]`; the plain `g = o.lines; g[i]` is refused at compile time, B0191: what the indexed read used to
    // do - about 22 s for 4,200 rows); FAST is `o.lines[i]`, one row's read.  Interleaved, the minimum of three each, in thread CPU time.
    let pass = |slow: bool| {
        let get = if slow { "c = {rows: o.lines}\n   l = c.rows[i]" } else { "l = o.lines[i]" };
        format!("o = read(inv, 'TXT')\nn = 0\nfor i = 1 to 4200 step 105\n   {get}\n   if format(l.amt) = '1.00 ' : l.lcur then n += 1\nnext i\nprint n\n")
    };
    let (slow_src, fast_src) = (pass(true), pass(false));
    let (mut slow, mut fast) = (f64::MAX, f64::MAX);
    for _ in 0..3 {
        for is_slow in [true, false] {
            let t0 = cpu_secs();
            // (the slow pass's count is not pinned: the same work per row is what matters)
            let got = go(&d, if is_slow { &slow_src } else { &fast_src }).unwrap();
            assert!(if is_slow { got == "0\n" || got == "40\n" } else { got == "40\n" }, "{got:?}");
            let t = cpu_secs() - t0;
            let m = if is_slow { &mut slow } else { &mut fast };
            *m = m.min(t);
        }
    }
    // the bound: half the smallest ratio measured over three runs alone (DF-66 H3)
    // (measured 17.6 to 17.8 on 8 Dec 2026, 40 rows; the regression gives about 3 to 4, since the fast form then costs a rebuild too; R sits between,
    // so a fixed cost a later round adds to both passes does not fail the test)
    const R: f64 = 6.0;
    assert!(
        slow >= R * fast,
        "the indexed read of a group row is not cheaper than rebuilding the group: slow (c = {{rows: o.lines}}; l = c.rows[i]; the plain g = o.lines; g[i] is refused at compile time, B0191) {slow:.3} s, fast (o.lines[i]) {fast:.3} s, ratio {:.2}, needed {R}.  A regression rebuilds the group per index (ratio ~1); a ratio that fell because the whole-group read got faster (a cache) means this baseline must change, not the product",
        slow / fast
    );
    // the same answers as the whole-group read, an out of range position, and a row through a ref or a loop variable
    assert_eq!(go(&d, "o = read(inv, 'I1')\nprint o.lines[2].lcur : ' ' : format(o.lines[1].amt)\n").unwrap(), "USD \u{20ac}10.00\n");
    let e = go(&d, "o = read(inv, 'I1')\nprint o.lines[3].amt\n").unwrap_err();
    assert_eq!(e.code, "collection.no_element");
    assert!(e.message.contains("it has 2"), "{}", e.message);
}

#[test]
fn a_where_and_an_order_by_keep_each_rows_currency() {
    let d = db();
    let src = "o = read(inv, 'I1')\nfor each l in o.lines by l.amt desc\n   print format(l.amt)\nnext l\nfor each l in o.lines where l.lcur = 'USD'\n   print format(l.amt)\nnext l\nfor each l in o.lines where l.amt > 5 by l.amt\n   print format(l.amt) : ' ' : format(l.ramt)\nnext l\n";
    assert_eq!(go(&d, src).unwrap(), "$20.00\n\u{20ac}10.00\n$20.00\n\u{20ac}10.00 \u{a3}1.50\n$20.00 \u{a3}2.50\n");
    // the same over text currencies past the old table's size
    let src = "o = read(inv, 'TXT')\nn = 0\nfor each l in o.lines where l.lcur <> 'pts5' by l.lcur desc\n   if format(l.amt) = '1.00 ' : l.lcur then n += 1\nnext l\nprint n\n";
    assert_eq!(go(&d, src).unwrap(), "4199\n");
}

#[test]
fn a_group_column_read_as_a_list_gives_each_element_its_own_rows_currency() {
    let d = db();
    let src = "o = read(inv, 'I1')\nprint format(o.lines.amt[1])\nprint format(o.lines.amt[2])\nfor each a in o.lines.amt\n   print format(a)\nnext a\nfor each a in o.lines.ramt\n   print format(a)\nnext a\no2 = read(inv, 'I2')\nfor each a in o2.lines.amt\n   print format(a)\nnext a\n";
    assert_eq!(go(&d, src).unwrap(), "\u{20ac}10.00\n$20.00\n\u{20ac}10.00\n$20.00\n\u{a3}1.50\n\u{a3}2.50\n5.00\n6.00 XYZ\n");
    // the list itself prints as plain JSON, and sum works on the plain numbers
    assert_eq!(go(&d, "o = read(inv, 'I1')\nprint o.lines.amt\nprint sum(o.lines.amt)\n").unwrap(), "[\"10.00\",\"20.00\"]\n30\n");
}

#[test]
fn rows_of_a_group_with_an_encrypted_member_cannot_be_reordered_removed_or_inserted() {
    for id in ["E1", "E2"] {
        let d = db_enc_group();
        let ks = d.catalog.file("encg").unwrap().keyspace;
        let stored = || d.session().read(ks, id.as_bytes()).unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap();
        let before = stored();
        let rd = format!("o = read(encg, '{id}')\nr1 = o.g[1]\nr2 = o.g[2]\n");
        for (what, body) in [
            ("a swap", "o.g[1] = r2\no.g[2] = r1\n"),
            ("a swap together with an edit", "r2.g3 = '9.00'\no.g[1] = r2\no.g[2] = r1\n"),
            ("a row assigned back to its own place after an edit", "r1.g3 = '9.00'\no.g[1] = r1\n"),
            ("a row of another place assigned (edited or not)", "o.g[1] = r2\n"),
            ("the group assigned whole from a swapped copy", "x = []\nadd x, r2\nadd x, r1\no.g = x\n"),
            ("a row moved to the end", "x = o.g[1]\nremove o.g[1]\nadd o.g, x\n"),
            ("a row deleted", "remove o.g[1]\n"),
            ("a row inserted in the middle", "n = []\nadd n, r1\nadd n, {g1: 'new', g2: '***', g3: '9.00'}\nfor i = 2 to count(o.g)\n   add n, o.g[i]\nnext i\no.g = n\n"),
            ("a row added", "add o.g, {g1: 'new', g2: '***', g3: '9.00'}\n"),
            ("the group cleared", "o.g = []\n"),
        ] {
            let e = go(&d, &format!("{rd}{body}write o\n")).err().unwrap_or_else(|| panic!("{id} {what} was accepted; stored now {:?}", stored()));
            assert_eq!(e.code, "record.encrypted", "{id} {what}: {:?}", e);
            assert!(e.message.contains("g2"), "{id} {what}: {}", e.message);
            assert_eq!(stored(), before, "{id} {what}: the record must be unchanged");
        }
        // the same rows in the same order are fine
        go(&d, &format!("{rd}o.g[1] = r1\no.g[2] = r2\nwrite o\n")).unwrap();
        assert_eq!(stored(), before, "{id}");
        // the closed form (security review S5): ANY change to a plain member of such a group is refused, in place or not - plain members
        // of the group change through the API - and a change outside the group is fine and keeps every seal
        for (what, body) in [("one value in place", "o.g[1].g3 = '9.00'\n"), ("a column in place", "o.g3 = ['9.00', '2.25']\n")] {
            let e = go(&d, &format!("{rd}{body}write o\n")).unwrap_err();
            assert_eq!(e.code, "record.encrypted", "{id} {what}: {:?}", e);
            assert_eq!(stored(), before, "{id} {what}");
        }
        go(&d, &format!("{rd}o.name = 'M'\nwrite o\n")).unwrap();
        let after = stored();
        assert_eq!(after, before.replacen('N', "M", 1), "{id}");
    }
}

/// The review's programs (S2-S5): each is refused whole, naming the member, and the record is byte-identical afterwards.
#[test]
fn every_way_of_building_a_changed_group_is_refused_at_the_write() {
    for id in ["E1", "E2"] {
        let d = db_enc_group();
        let ks = d.catalog.file("encg").unwrap().keyspace;
        let stored = || d.session().read(ks, id.as_bytes()).unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap();
        let before = stored();
        let two = id == "E1";
        let rd = format!("o = read(encg, '{id}')\n");
        let progs: Vec<(&str, String)> = vec![
            ("S2 rows removed from the plain columns", format!("{rd}remove o.g1[1]\nremove o.g3[1]\nwrite o\n")),
            ("S2 the columns assigned longer", format!("{rd}o.g1 = ['new','a','b']\no.g3 = ['9.00','1234.50','2.25']\nwrite o\n")),
            ("S2 a column appended to", format!("{rd}add o.g1, 'z'\nwrite o\n")),
            ("S2 a column cleared", format!("{rd}o.g1 = []\nwrite o\n")),
            ("S3 the field by position, prepended", format!("{rd}o<2> = 'new' : vm : o<2>\no<4> = '9.00' : vm : o<4>\nwrite o\n")),
            ("S3 a value appended by position", format!("{rd}o<2,-1> = 'x'\nwrite o\n")),
            ("S3 the field emptied by position", format!("{rd}o<2> = ''\nwrite o\n")),
            ("S4 the text form of the write after a change", format!("{rd}r = '' : o\nr<2> = 'new' : vm : r<2>\nr<4> = '9.00' : vm : r<4>\nwrite r to encg, '{id}'\n")),
            ("S4 the text form after a value removed", format!("{rd}r = '' : o\nr<2> = 'b'\nwrite r to encg, '{id}'\n")),
            ("S4 writev of a plain column", format!("writev 'b' to encg, '{id}', 2\n")),
            ("S4 writev of the number column", format!("writev '2.25' to encg, '{id}', 4\n")),
            ("S4 a record of another id written here", format!("{rd}r = '' : o\nwrite r to encg, 'E9'\n")),
            ("S5 a swap spelt as two in-place edits", format!("{rd}o.g[1].g1 = 'b'\no.g[1].g3 = '9.00'\no.g[2].g1 = 'a'\no.g[2].g3 = '1234.50'\nwrite o\n")),
        ];
        for (what, src) in progs {
            if !two && what.contains("S5") {
                continue;
            }
            let r = go(&d, &src);
            let e = r.err().unwrap_or_else(|| panic!("{id} {what} was accepted; stored now {:?}", stored()));
            // (a program that reads a record that does not exist stops; the others are refused naming the member)
            assert_eq!(e.code, "record.encrypted", "{id} {what}: {:?}", e);
            assert!(e.message.contains("g2"), "{id} {what}: {}", e.message);
            assert_eq!(stored(), before, "{id} {what}: the record must be unchanged");
        }
        assert!(d.session().read(ks, b"E9").unwrap().is_none());
    }
}

#[test]
fn an_unchanged_write_succeeds_and_a_change_outside_the_group_keeps_every_seal() {
    let d = db_enc_group();
    let ks = d.catalog.file("encg").unwrap().keyspace;
    let stored = |id: &str| d.session().read(ks, id.as_bytes()).unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap();
    let before = stored("E1");
    // read and written back, by every spelling: the record is exactly as it was
    go(&d, "o = read(encg, 'E1')\nwrite o\n").unwrap();
    go(&d, "o = read(encg, 'E1')\no.g = o.g\nwrite o\n").unwrap();
    go(&d, "o = read(encg, 'E1')\nr = '' : o\nwrite r to encg, 'E1'\n").unwrap();
    go(&d, "o = read(encg, 'E1')\nn = o<1>\nwritev n to encg, 'E1', 1\n").unwrap();
    assert_eq!(stored("E1"), before);
    // a field outside the group changes (any path) and every seal stays
    go(&d, "o = read(encg, 'E1')\no.name = 'M'\nwrite o\n").unwrap();
    go(&d, "writev 'Q' to encg, 'E1', 1\n").unwrap();
    let after = stored("E1");
    assert_eq!(after, before.replacen('N', "Q", 1));
    let f: Vec<&str> = after.split(FM).collect();
    assert_eq!((f[1], f[2], f[3]), (format!("a{VM_}b").as_str(), format!("\u{1}e2:one{VM_}\u{1}e2:two").as_str(), format!("1234.50{VM_}2.25").as_str()));
}

#[test]
fn seals_with_fewer_values_than_rows_write_back_exactly_as_stored() {
    // S9: three rows, two per-value seals
    let d = db_enc_group();
    let ks = d.catalog.file("encg").unwrap().keyspace;
    let rec = format!("N{FM}a{VM_}b{VM_}c{FM}\u{1}e2:one{VM_}\u{1}e2:two{FM}1.00{VM_}2.00{VM_}3.00");
    d.session().write(ks, b"E4", rec.as_bytes()).unwrap();
    for src in ["o = read(encg, 'E4')\nwrite o\n", "o = read(encg, 'E4')\no.g = o.g\nwrite o\n", "o = read(encg, 'E4')\no.g[2] = o.g[2]\nwrite o\n"] {
        go(&d, src).unwrap_or_else(|e| panic!("{src}: {:?}", e));
        assert_eq!(String::from_utf8_lossy(&d.session().read(ks, b"E4").unwrap().unwrap()), rec, "{src}");
    }
}

#[test]
fn a_changed_row_is_a_new_row_and_never_keeps_the_old_rows_currency() {
    // S7 (clarification 23): a row put into a place is a new row: a record's group is read again from the record's text (the new row's own
    // currency member), a row copied out and changed is plain - never the old row's currency
    let d = db();
    let src = "o = read(inv, 'I1')\nr = o.lines[2]\no.lines[1] = r\nprint format(o.lines[1].amt)\nprint format(o.lines[2].amt)\nz = o.lines[1]\nz.lcur = 'GBP'\nprint format(z.amt)\n";
    assert_eq!(go(&d, src).unwrap(), "$20.00\n$20.00\n20.00\n");
}

#[test]
fn a_groups_file_value_is_no_file_to_read_write_or_clear() {
    // S1: `f{'g'}` carries the parent's keyspace; it is for `..fields` only, and refused in every record operation
    let d = db_enc_group();
    let ks = d.catalog.file("encg").unwrap().keyspace;
    let stored = |id: &str| d.session().read(ks, id.as_bytes()).unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap();
    let (e1, e2) = (stored("E1"), stored("E2"));
    let open = "gf = catalog{'encg'}{'g'}\n";
    assert_eq!(go(&d, &format!("{open}print join(gf..fields, ',')\n")).unwrap(), "g1,g2,g3\n");
    for body in [
        "r = read(gf, 'E1')\nprint r\n",
        "write 'x' to gf, 'E1'\n",
        "writev '9' to gf, 'E1', 3\n",
        "delete gf, 'E1'\n",
        "clearfile gf\n",
        "select gf\n",
    ] {
        let e = go(&d, &format!("{open}{body}")).err().unwrap_or_else(|| panic!("{body} was accepted"));
        assert_eq!(e.code, "value.wrong_kind", "{body}: {:?}", e);
        assert!(!e.message.contains("e2:"), "{}", e.message);
        assert_eq!((stored("E1"), stored("E2")), (e1.clone(), e2.clone()), "{body}");
    }
}

#[test]
fn a_column_held_in_a_variable_keeps_each_elements_currency() {
    let d = db();
    let src = "o = read(inv, 'I1')\nc = o.lines.amt\no = ''\nfor each a in c\n   print format(a)\nnext a\nfor each a in c where a > 15\n   print format(a)\nnext a\nfor each a in c by a desc\n   print format(a)\nnext a\n";
    assert_eq!(go(&d, src).unwrap(), "\u{20ac}10.00\n$20.00\n$20.00\n$20.00\n\u{20ac}10.00\n");
}

#[test]
fn identical_rows_of_two_records_each_format_with_their_own_currency() {
    let d = db();
    // I3 (USD) and I4 (GBP) hold identical rows; each row's record currency is its own, and so is its row currency (identical here)
    let src = "a = read(inv, 'I3')\nb = read(inv, 'I4')\nprint format(a.lines[1].ramt) : ' ' : format(b.lines[1].ramt)\nfor each x in b.lines\n   print format(x.ramt)\nnext x\nfor each x in a.lines\n   print format(x.ramt)\nnext x\n";
    assert_eq!(go(&d, src).unwrap(), "$1.50 \u{a3}1.50\n\u{a3}1.50\n\u{a3}2.50\n$1.50\n$2.50\n");
}

#[test]
fn a_printed_row_and_its_json_show_no_extra_member() {
    let d = db();
    let out = go(&d, "o = read(inv, 'I1')\nprint o.lines[1]\nprint o.lines\nr = o.lines[2]\nprint r\nprint '' : r\n").unwrap();
    assert!(!out.contains('\u{1}') && !out.contains("cur."), "{:?}", out);
    assert!(out.contains("\"amt\""), "{:?}", out);
    assert_eq!(out.lines().next().unwrap(), "{\"amt\":\"10.00\",\"lcur\":\"EUR\",\"ramt\":\"1.50\"}");
    assert_eq!(out.lines().nth(2).unwrap(), "{\"amt\":\"20.00\",\"lcur\":\"USD\",\"ramt\":\"2.50\"}");
    assert_eq!(out.lines().nth(3).unwrap(), out.lines().nth(2).unwrap());
}

#[test]
fn a_row_written_back_stores_nothing_extra() {
    let d = db();
    let before = stored(&d, "I1").unwrap();
    // the group (and a copied row inside it) put back as read: the stored text is exactly what it was
    go(&d, "o = read(inv, 'I1')\nr = o.lines[1]\nrows = o.lines\no.lines = rows\nwrite o\n").unwrap();
    assert_eq!(stored(&d, "I1").unwrap(), before);
    // a changed row stores only its columns
    go(&d, "o = read(inv, 'I1')\no.lines[1].amt = '7.00'\nwrite o\n").unwrap();
    let after = stored(&d, "I1").unwrap();
    assert!(!after.contains("cur.") && after.matches('\u{1}').count() == before.matches('\u{1}').count(), "{:?}", after);
    assert_eq!(field(&after, 1), format!("7.00{VM_}20.00"));
}

#[test]
fn a_noted_row_equals_a_plain_row_of_the_same_text_and_a_copy_keeps_its_read() {
    let d = db();
    // equality, a sort of comparison, sees only the text
    assert_eq!(go(&d, "o = read(inv, 'I1')\nr = o.lines[1]\nt = '' : o.lines[1]\nprint r = t\nprint o.lines[1] = o.lines[1]\n").unwrap(), "1\n1\n");
    // the copied-row rule: a plain assignment of a row keeps the notes of its read ...
    let keep = "o = read(inv, 'I1')\nr = o.lines[1]\ns = r\nq = o.lines[2]\nprint format(s.amt) : ' ' : format(q.amt)\n";
    assert_eq!(go(&d, keep).unwrap(), "\u{20ac}10.00 $20.00\n");
    // ... a row built from it, or a member set on it, is a new row with plain numbers; a row passed through text is plain
    let plain = "o = read(inv, 'I1')\nr = o.lines[1]\nr.ramt = r.ramt\nprint format(r.amt)\n";
    assert_eq!(go(&d, plain).unwrap(), "10.00\n");
}

// ---------------------------------------------------------------- the security delta review 2 (N1-N4, S6)

/// ORDR (name, c: a ref to CUST, e: a ref to ECUST), CUST (cname), ECUST (cname, secret - encrypted), ECHK (name, a CHECKED number, sec - encrypted).
fn db_refs() -> MemDb {
    let mut cat = SimpleCatalog::default();
    let f = |n: &str, t: FieldType, checked: bool| FieldInfo { name: n.into(), ty: t, checked };
    let sh = |refto: Option<&str>| FieldShape { list: false, group: None, refto: refto.map(String::from) };
    cat.add_shaped("ordr", vec![f("name", FieldType::Text, false), f("c", FieldType::Text, false), f("e", FieldType::Text, false)], vec![sh(None), sh(Some("cust")), sh(Some("ecust"))]);
    cat.add_shaped("cust", vec![f("cname", FieldType::Text, false)], vec![sh(None)]);
    cat.add_shaped("ecust", vec![f("cname", FieldType::Text, false), f("secret", FieldType::Text, false)], vec![sh(None), sh(None)]);
    cat.files.last_mut().unwrap().encrypted = vec![false, true];
    cat.add_shaped("echk", vec![f("name", FieldType::Text, false), f("amt", FieldType::Number { scale: 2 }, true), f("sec", FieldType::Text, false)], vec![sh(None), sh(None), sh(None)]);
    cat.files.last_mut().unwrap().encrypted = vec![false, false, true];
    let d = MemDb::new(cat);
    let put = |file: &str, id: &str, rec: String| {
        let ks = d.catalog.file(file).unwrap().keyspace;
        d.session().write(ks, id.as_bytes(), rec.as_bytes()).unwrap();
    };
    put("cust", "C1", "Acme".into());
    put("ecust", "E1", format!("Ann{FM}\u{1}e2:xx"));
    put("ordr", "O1", format!("one{FM}C1{FM}E1"));
    put("echk", "K1", format!("k{FM}1.50{FM}\u{1}e2:yy"));
    d
}

/// What a program run by the server holds: the files its grant names; a file with encrypted fields is out of reach for everyone.
struct Grants {
    named: Vec<&'static str>,
    encrypted: Vec<&'static str>,
}

impl Access for Grants {
    fn allow(&self, file: &str, _need: Need) -> Result<(), String> {
        if self.encrypted.iter().any(|f| f.eq_ignore_ascii_case(file)) {
            return Err(format!("{} has encrypted fields, which a program cannot read or change: use the API", file));
        }
        if self.named.iter().any(|f| f.eq_ignore_ascii_case(file)) {
            Ok(())
        } else {
            Err(format!("the grant does not name {}", file))
        }
    }
}

fn run_as(d: &MemDb, src: &str, access: Option<Arc<dyn Access>>) -> (Result<Outcome, RunError>, String, Vm) {
    let prog = match compile("t.bas", src, &CompileOptions::default()) {
        Ok(c) => Arc::new(c.program),
        Err(ds) => panic!("compile failed:\n{}", ds.iter().map(|x| x.text()).collect::<Vec<_>>().join("\n")),
    };
    let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), prog, vec![]);
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_db(d.context());
    if let Some(a) = access {
        vm.set_access(a);
    }
    let r = vm.run();
    (r, buf.text(), vm)
}

fn grants(named: &[&'static str]) -> Option<Arc<dyn Access>> {
    Some(Arc::new(Grants { named: named.to_vec(), encrypted: vec!["ecust", "echk", "encg"] }))
}

#[test]
fn following_a_ref_checks_the_callers_read_right_on_the_target_file() {
    // N1 (DF-6): a grant that leaves the target file out refuses the ref; one that names it reads the value; the command line has no grants
    let d = db_refs();
    let read_c = "o = read(ordr, 'O1')\nprint o.c.cname\n";
    let (r, out, _vm) = run_as(&d, read_c, None);
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "Acme\n");
    let (r, out, _vm) = run_as(&d, read_c, grants(&["ordr", "cust"]));
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "Acme\n");
    let (r, out, _vm) = run_as(&d, read_c, grants(&["ordr"]));
    let e = r.err().expect("a ref into a file the grant leaves out was followed");
    assert_eq!(e.code, "sys.permission.denied", "{:?}", e);
    assert!(!out.contains("Acme") && !e.message.contains("Acme"), "{} / {}", out, e.message);
    // not even in a try (it is the fatal form)
    let (r, out, _vm) = run_as(&d, "o = read(ordr, 'O1')\ntry\n   print o.c.cname\ncatch\n   print 'caught'\nend try\n", grants(&["ordr"]));
    assert_eq!(r.err().map(|e| e.code), Some("sys.permission.denied".to_string()));
    assert_eq!(out, "");
}

#[test]
fn following_a_ref_into_a_file_with_encrypted_fields_is_refused_as_reading_it_directly_is() {
    let d = db_refs();
    // the command line reads it (the encrypted field as the mask)
    let (r, out, _vm) = run_as(&d, "o = read(ordr, 'O1')\nprint o.e.cname\nprint o.e.secret\n", None);
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "Ann\n***\n");
    // a program run by the server never does, whatever its grant names
    let (r, out, _vm) = run_as(&d, "o = read(ordr, 'O1')\nprint o.e.cname\n", grants(&["ordr", "cust", "ecust"]));
    let by_ref = r.err().expect("followed");
    let (r, _, _vm) = run_as(&d, "o = read(ecust, 'E1')\nprint o.cname\n", grants(&["ordr", "cust", "ecust"]));
    let direct = r.err().expect("read");
    assert_eq!((by_ref.code.as_str(), direct.code.as_str()), ("sys.permission.denied", "sys.permission.denied"));
    assert!(!out.contains("Ann") && !by_ref.message.contains("Ann"), "{} / {}", out, by_ref.message);
}

#[test]
fn a_refusal_for_encrypted_fields_is_not_catchable_but_an_ordinary_grant_gap_is() {
    // N3 (clarification 21): never an `ok` run
    let d = db_refs();
    let g = || grants(&["ordr", "ecust"]);
    for catch in ["catch\n   print 'caught'\n", "catch 'sys.*' as err\n   print 'caught'\n", "catch 'permission.*' as err\n   print 'caught'\n", "catch 'permission.denied' as err\n   print 'caught'\n"] {
        for body in ["g = catalog{'ecust'}\nprint 'inside'\n", "n = 'ecust'\ng = catalog{n}\nprint 'inside'\n", "o = read(ecust, 'E1')\nprint 'inside'\n", "o = read(ordr, 'O1')\nprint o.e.cname\n", "f = catalog{'ecust'}\nprint 'x'\n"] {
            let src = format!("try\n   {}catch_marker\nend try\nprint 'after'\n", body.replace('\n', "\n   ")).replace("catch_marker\n", catch);
            let (r, out, _vm) = run_as(&d, &src, g());
            let e = r.err().unwrap_or_else(|| panic!("ended ok: {src}"));
            assert_eq!(e.code, "sys.permission.denied", "{src}: {:?}", e);
            assert!(!out.contains("caught") && !out.contains("inside") && !out.contains("Ann") && !out.contains("after"), "{src}: {out}");
        }
    }
    // a plain file the grant leaves out, named by catalog{}: the documented, catchable refusal
    let src = "try\n   g = catalog{'cust'}\n   print 'inside'\ncatch 'permission.*' as err\n   print 'caught'\nend try\nprint 'after'\n";
    let (r, out, _vm) = run_as(&d, src, grants(&["ordr"]));
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "caught\nafter\n");
}

#[test]
fn an_old_style_write_that_fails_lets_the_record_go() {
    // N2: a CHECKED field refuses the text after the record was locked; the lock is released on that path
    let d = db_refs();
    let src = "o = read(echk, 'K1')\nr = '' : o\nr<2> = 'abc'\ntry\n   write r to echk, 'K1'\ncatch\n   print 'caught'\nend try\n";
    let (r, out, vm) = run_as(&d, src, None);
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "caught\n");
    let held: Vec<_> = d.db.locks().list().into_iter().filter(|l| !l.waiting).collect();
    assert!(held.is_empty(), "a refused write left locks: {:?}", held);
    drop(vm);
    // and the refusal of an encrypted field's change releases it too
    let src = "o = read(echk, 'K1')\nr = '' : o\nr<3> = 'ZZZ'\ntry\n   write r to echk, 'K1'\ncatch\n   print 'caught'\nend try\n";
    let (r, out, vm) = run_as(&d, src, None);
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "caught\n");
    assert!(d.db.locks().list().into_iter().all(|l| l.waiting), "locks held");
    drop(vm);
}

#[test]
fn a_group_written_back_unchanged_succeeds_even_when_its_stored_number_is_not_normalised() {
    // N4: a one-row group whose stored number is `2.5` (a write makes it `2.50`)
    let d = db_enc_group();
    let ks = d.catalog.file("encg").unwrap().keyspace;
    let rec = format!("N{FM}a{FM}\u{1}e2:one{FM}2.5");
    d.session().write(ks, b"E5", rec.as_bytes()).unwrap();
    go(&d, "o = read(encg, 'E5')\nwrite o\n").unwrap_or_else(|e| panic!("{:?}", e));
    let now = |d: &MemDb| String::from_utf8_lossy(&d.session().read(ks, b"E5").unwrap().unwrap()).into_owned();
    assert_eq!(now(&d), format!("N{FM}a{FM}\u{1}e2:one{FM}2.50"));
    d.session().write(ks, b"E5", rec.as_bytes()).unwrap();
    go(&d, "o = read(encg, 'E5')\nr = '' : o\nwrite r to encg, 'E5'\n").unwrap_or_else(|e| panic!("{:?}", e));
    assert_eq!(now(&d), format!("N{FM}a{FM}\u{1}e2:one{FM}2.50"));
    // a real change of the row is still refused
    d.session().write(ks, b"E5", rec.as_bytes()).unwrap();
    let e = go(&d, "o = read(encg, 'E5')\no.g[1].g1 = 'b'\nwrite o\n").unwrap_err();
    assert_eq!(e.code, "record.encrypted", "{:?}", e);
}

#[test]
fn an_index_in_an_assignment_target_is_evaluated_once() {
    // S6: `o.g[f()].g1 = v` walks the path in and back, and `f` runs once
    let d = db_enc_group();
    let src = "n = 0\no = read(encg, 'E1')\no.g[bump()].g1 = 'z'\nprint n\nprint o.g[1].g1\no.g[bump()] = o.g[bump()]\nprint n\nend\nfunction bump()\n   shared n\n   n = n + 1\n   return 1\nend function\n";
    assert_eq!(go(&d, src).unwrap(), "1\nz\n3\n");
}

// ---------------------------------------------------------------- the security delta review 3 (T1-T5, DF-7)

/// LOOSE in the REAL catalog: created with `"encrypted":[2]`, a field at 1 (name) and at 3 (note), and NO field at 2.
fn db_loose() -> MemDb {
    use text::json::Json;
    let store: Arc<dyn store::Store> = Arc::new(store::MemStore::new());
    let db = txn::Database::new(store, Arc::new(locks::LockManager::new()));
    let c = catalog::Catalog::attach(&db).expect("attach");
    let obj = |v: Vec<(&str, Json)>| Json::Obj(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect());
    let st = |x: &str| Json::Str(x.to_string());
    c.apply("test", "local", &obj(vec![("op", st("create_file")), ("file", st("loose")), ("encrypted", Json::Arr(vec![Json::Num("2".into())]))])).expect("create");
    for (n, p) in [("name", "1"), ("note", "3")] {
        c.apply("test", "local", &obj(vec![("op", st("define_field")), ("file", st("loose")), ("name", st(n)), ("pos", Json::Num(p.into())), ("type", st("text")), ("required", Json::Bool(n == "note"))])).expect("field");
    }
    // required is judged at the commit of a CHECKED field
    c.apply("test", "local", &obj(vec![("op", st("set_checked")), ("file", st("loose")), ("field", st("note"))])).expect("checked");
    let d = MemDb { db, catalog: c };
    let ks = d.catalog.file("loose").unwrap().keyspace;
    // seeded as data an earlier build stored: the storage backstop (DF-8) refuses a keyless process's write of a new seal
    let mut s = d.session();
    s.begin();
    s.put_raw(ks, b"X", Some(format!("one{FM}{SEAL}{FM}memo").as_bytes())).unwrap();
    s.commit().unwrap();
    d
}

fn stored_loose(d: &MemDb) -> String {
    let ks = d.catalog.file("loose").unwrap().keyspace;
    d.session().read(ks, b"X").unwrap().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

#[test]
fn a_position_encrypted_by_the_file_with_no_field_is_encrypted_for_every_basic_rule() {
    // T2 (DF-7)
    let d = db_loose();
    let info = d.catalog.file("loose").unwrap();
    assert!(info.has_encrypted() && info.is_encrypted(1) && !info.is_encrypted(0) && !info.is_encrypted(2), "{:?}", info.encrypted);
    // read: the mask, never the token
    let out = go(&d, "o = read(loose, 'X')\nr = '' : o\nprint r<2>\nprint r<3>\nprint o.f2\n").unwrap();
    assert_eq!(out, "***\nmemo\n***\n");
    assert!(!out.contains("e2:"), "{}", out);
    let before = stored_loose(&d);
    // an old-style write that sets or changes it: refused, nothing written
    for src in [
        "r = '' : read(loose, 'X')\nr<2> = 'plain'\nwrite r to loose, 'X'\n",
        "r = 'a'\nr<2> = 'plain'\nwrite r to loose, 'X'\n",
        "o = read(loose, 'X')\no.f2 = 'ZZZ'\nwrite o\n",
        "o = read(loose, 'X')\no.f2 = ''\nwrite o\n",
    ] {
        let e = go(&d, src).unwrap_err();
        assert_eq!(e.code, "record.encrypted", "{src}: {:?}", e);
        assert_eq!(stored_loose(&d), before, "{src}");
    }
    assert!(d.db.locks().list().into_iter().all(|l| l.waiting), "a refused write left a lock");
    // an unchanged write (the mask back) keeps the seal and changes the plain fields
    go(&d, "o = read(loose, 'X')\no.name = 'two'\nwrite o\n").unwrap();
    assert_eq!(stored_loose(&d), format!("two{FM}{SEAL}{FM}memo"));
    go(&d, "r = '' : read(loose, 'X')\nr<3> = 'note2'\nwrite r to loose, 'X'\n").unwrap();
    assert_eq!(stored_loose(&d), format!("two{FM}{SEAL}{FM}note2"));
    go(&d, "o = read(loose, 'X')\nwrite o\n").unwrap();
    assert_eq!(stored_loose(&d), format!("two{FM}{SEAL}{FM}note2"));
}

#[test]
fn a_file_with_only_an_undescribed_encrypted_position_is_refused_fatally_to_a_program_run_by_the_server() {
    // T2 (b): the refusal is the fatal 403 form, whatever the program's catch
    let d = db_loose();
    for body in ["g = catalog{'loose'}\nprint 'inside'\n", "o = read(loose, 'X')\nprint 'inside'\n", "o = new(loose)\nprint 'inside'\n"] {
        // the grant names the file, so the VM's own flags decide: no grant gap, but a program run by the server never reads it
        let src = format!("try\n   {}catch\n   print 'caught'\nend try\nprint 'after'\n", body.replace('\n', "\n   "));
        let (r, out, _vm) = run_as(&d, &src, grants_denying(&["loose"]));
        let e = r.err().unwrap_or_else(|| panic!("ended ok: {src}"));
        assert_eq!(e.code, "sys.permission.denied", "{src}: {:?}", e);
        assert!(out.is_empty(), "{src}: {out}");
    }
}

/// A grant that refuses `names` as a file with encrypted fields (the server's `denied_files`) and names every other file.
fn grants_denying(names: &[&'static str]) -> Option<Arc<dyn Access>> {
    Some(Arc::new(Grants { named: vec!["loose", "ordr", "cust", "ecust", "echk", "encg", "inv"], encrypted: names.to_vec() }))
}

#[test]
fn a_caught_storage_refusal_lets_the_record_go_on_both_write_forms_but_a_held_record_stays_held() {
    // T1 / T3: the file has an encrypted position and a REQUIRED plain field; the storage refuses the empty one
    let d = db_loose();
    let ks = d.catalog.file("loose").unwrap().keyspace;
    let none_held = |d: &MemDb| d.db.locks().list().into_iter().all(|l| l.waiting);
    for src in [
        "r = '' : read(loose, 'X')\nr<3> = ''\ntry\n   write r to loose, 'X'\ncatch\n   print 'caught'\nend try\n",
        "o = read(loose, 'X')\no.note = ''\ntry\n   write o\ncatch\n   print 'caught'\nend try\n",
    ] {
        let out = go(&d, src).unwrap_or_else(|e| panic!("{src}: {:?}", e));
        assert_eq!(out, "caught\n", "{src}");
        assert!(none_held(&d), "{src}: a refused write left a lock: {:?}", d.db.locks().list());
        assert_eq!(stored_loose(&d), format!("one{FM}{SEAL}{FM}memo"), "{src}");
    }
    // a record the program already holds stays held after a refused write (it took no lock of its own)
    for src in [
        "r = '' : read(loose, 'X')\nr<3> = ''\ntry\n   write r to loose, 'X'\ncatch\n   print 'caught'\nend try\n",
        "o = read(loose, 'X')\no.note = ''\ntry\n   write o\ncatch\n   print 'caught'\nend try\n",
    ] {
        let mut s = d.db.session();
        s.lock_record(ks, b"X", locks::Mode::Update).unwrap();
        let prog = Arc::new(compile("t.bas", src, &CompileOptions::default()).unwrap_or_else(|_| panic!("compile")).program);
        let mut vm = Vm::new(cfg(), Arc::new(Deployment::new()), prog, vec![]);
        let buf = SharedBuffer::new();
        vm.set_output(Box::new(buf.clone()));
        // the same session as the lock: the program holds the record when its statement runs
        vm.set_db(DbContext { db: d.db.clone(), session: s, catalog: d.catalog.clone() });
        assert!(vm.run().is_ok(), "{src}");
        assert_eq!(buf.text(), "caught\n", "{src}");
        let held: Vec<_> = d.db.locks().list().into_iter().filter(|l| !l.waiting).collect();
        assert_eq!(held.len(), 1, "{src}: the held record was let go: {:?}", held);
        drop(vm);
        assert!(none_held(&d), "{src}: the lock outlives the session");
    }
}

#[test]
fn new_of_a_file_checks_the_read_right_as_catalog_does() {
    // T4: `new(F)` with a literal name is refused for a file the grant leaves out or that has encrypted fields; the command line is unaffected
    let d = db_refs();
    let (r, out, _vm) = run_as(&d, "o = new(cust)\nprint 'made'\n", None);
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "made\n");
    let (r, out, _vm) = run_as(&d, "o = new(cust)\nprint 'made'\n", grants(&["ordr", "cust"]));
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(out, "made\n");
    for (src, g) in [("o = new(cust)\nprint o..fields\n", grants(&["ordr"])), ("o = new(ecust)\nprint o..fields\n", grants(&["ordr", "cust", "ecust"]))] {
        let (r, out, _vm) = run_as(&d, src, g);
        let e = r.err().unwrap_or_else(|| panic!("ended ok: {src}"));
        assert_eq!(e.code, "sys.permission.denied", "{src}: {:?}", e);
        assert!(out.is_empty(), "{src}: {out}");
    }
}

