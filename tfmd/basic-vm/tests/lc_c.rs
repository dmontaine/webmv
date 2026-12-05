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

#[test]
fn a_pass_over_a_group_by_index_does_not_rebuild_the_group_each_time() {
    let d = db();
    let src = "o = read(inv, 'TXT')\nn = 0\nfor i = 1 to 4200\n   l = o.lines[i]\n   if format(l.amt) = '1.00 ' : l.lcur then n += 1\nnext i\nprint n\nprint format(o.lines[4200].amt)\n";
    let t = std::time::Instant::now();
    assert_eq!(go(&d, src).unwrap(), "4200\n1.00 pts4199\n");
    // 4200 reads of one row each: it took about 22 s when each read rebuilt and parsed the whole group (limit of a run: 30 s)
    assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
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
