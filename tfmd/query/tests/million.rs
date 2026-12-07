// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A report over one million records within a time bound. Run it in release mode:
//! `cargo test --release -p query --test million -- --nocapture`. In a debug build the same
//! test runs over 30 000 records with a proportionally larger allowance, so the plain
//! `cargo test` stays quick; the bound below applies to the release run.

mod common;

use common::*;
use std::time::Instant;

/// Seconds allowed in a release run on the reference machine (12 cores, NVMe, 1M orders
/// and 10 000 customers, four typed indexes on the orders).
const RELEASE_BOUND_SECS: f64 = 60.0;

#[test]
fn a_report_over_a_million_records_within_a_time_bound() {
    let release = !cfg!(debug_assertions);
    let (mut n_orders, mut n_cust) = if release { (1_000_000usize, 10_000usize) } else { (30_000, 300) };
    // A smaller run for measuring: WMV_ORDERS=100000 (customers are 1 per 100 orders).
    if let Some(n) = std::env::var("WMV_ORDERS").ok().and_then(|v| v.parse::<usize>().ok()) {
        n_orders = n;
        n_cust = (n / 100).max(8);
    }
    let e = Env::empty();
    e.op(r#"{"op":"create_file","file":"CUSTOMERS"}"#);
    e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"NAME","pos":1,"type":"text"}"#);
    e.op(r#"{"op":"define_field","file":"CUSTOMERS","name":"REGION","pos":2,"type":"text","indexed":true}"#);
    e.op(r#"{"op":"create_file","file":"ORDERS"}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"CUSTOMER","pos":1,"type":"ref","ref":{"file":"CUSTOMERS","reverse":"ORDERS_PLACED"}}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"ORDER_DATE","pos":2,"type":"date","indexed":true}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"AMOUNT","pos":3,"type":"number(2)","indexed":true}"#);
    e.op(r#"{"op":"define_field","file":"ORDERS","name":"STATUS","pos":4,"type":"text","indexed":true}"#);
    let regions = ["North", "South", "East", "West", "Central", "Coast", "Hills", "Lakes"];
    let custs: Vec<(String, Vec<u8>)> = (0..n_cust).map(|i| (format!("c{:06}", i), rec(&[&format!("Cust {}", i), regions[i % 8]]))).collect();
    e.put("CUSTOMERS", &custs);

    // Bulk load: records and their index entries in the same batch, straight to the store.
    let t_load = Instant::now();
    let st = e.cat.state();
    let specs = st.index_specs("ORDERS");
    let ks = e.ks("ORDERS");
    let base = catalog::value::days_from_civil(2024, 1, 1);
    let mut state: u64 = 0x9E3779B97F4A7C15;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut expected_open_big = 0u64;
    let mut expected_sum_cents: i128 = 0;
    // DF-16: Database::commit refuses user keyspaces; the load goes through Session::put_raw, a commit per chunk.
    let mut s = e.db.session();
    s.begin();
    let mut pending = 0usize;
    for i in 0..n_orders {
        let r = next();
        let cust = format!("c{:06}", (r % n_cust as u64) as usize);
        let date = catalog::value::format_date(base + ((r >> 20) % 800) as i64);
        let cents = ((r >> 32) % 100_000) as i64; // 0.00 .. 999.99
        let amount = format!("{}.{:02}", cents / 100, cents % 100);
        let status = ["OPEN", "SHIPPED", "CLOSED", "RETURNED"][((r >> 50) % 4) as usize];
        if status == "OPEN" && cents > 99_000 {
            expected_open_big += 1;
        }
        expected_sum_cents += cents as i128;
        let id = format!("o{:07}", i);
        let data = rec(&[&cust, &date, &amount, status]);
        s.put_raw(ks, id.as_bytes(), Some(&data)).unwrap();
        pending += 1;
        for spec in &specs {
            for entry in catalog::index_values(spec, &data) {
                s.put_raw(spec.ks, &txn::index_key(&entry, id.as_bytes()), Some(&[])).unwrap();
                pending += 1;
            }
        }
        if pending > 50_000 {
            s.commit().unwrap();
            s.begin();
            pending = 0;
        }
    }
    s.commit().unwrap();
    let load = t_load.elapsed().as_secs_f64();
    assert!(e.cat.verify_indexes("CUSTOMERS").unwrap().is_empty());
    if !release {
        assert!(e.cat.verify_indexes("ORDERS").unwrap().is_empty(), "bulk-loaded index entries are the ones the hooks would write");
    }

    {
        // What one record read costs here, in id order and in random order.
        let snap = e.db.store().snapshot().unwrap();
        let probe = 50_000.min(n_orders);
        let t = Instant::now();
        for i in 0..probe {
            snap.get(ks, format!("o{:07}", i).as_bytes()).unwrap().unwrap();
        }
        let seq = t.elapsed().as_secs_f64() / probe as f64 * 1e6;
        let t = Instant::now();
        for i in 0..probe {
            let j = (i * 7919 + 13) % n_orders;
            snap.get(ks, format!("o{:07}", j).as_bytes()).unwrap().unwrap();
        }
        let rnd = t.elapsed().as_secs_f64() / probe as f64 * 1e6;
        println!("one get on a snapshot: {:.1} us in id order, {:.1} us in random order", seq, rnd);
    }
    let timed = |label: &str, sentence: &str| {
        let t = Instant::now();
        let r = e.q(sentence);
        let secs = t.elapsed().as_secs_f64();
        println!("{:<64} {:>8.2}s  ({} row(s))", label, secs / 2.0, r.rows.len());
        (r, secs)
    };
    let mut total = 0.0;
    // 1. A grouped aggregate over a path: every order finds its customer's region.
    let (r, s) = timed("SUM ORDERS AMOUNT PER CUSTOMER.REGION", "SUM ORDERS AMOUNT PER CUSTOMER.REGION");
    total += s;
    assert_eq!(r.rows.len(), 8);
    let cents_total: i128 = col(&r, "SUM(AMOUNT)").iter().map(|v| v.replace('.', "").parse::<i128>().unwrap()).sum();
    assert_eq!(cents_total, expected_sum_cents, "the sums of the regions add up to the sum of every order");
    // 2. An indexed selection, narrowed by a range.
    let (r, s) = timed("COUNT ORDERS WHERE STATUS = \"OPEN\" AND AMOUNT > 990", "COUNT ORDERS WHERE STATUS = \"OPEN\" AND AMOUNT > 990");
    total += s;
    assert_eq!(col(&r, "COUNT"), vec![expected_open_big.to_string()]);
    // 3. A per-record aggregate over a reverse relationship, selected on.
    let (r, s) = timed("LIST CUSTOMERS COUNT(ORDERS_PLACED) SUM(ORDERS_PLACED.AMOUNT)", "LIST CUSTOMERS COUNT(ORDERS_PLACED) SUM(ORDERS_PLACED.AMOUNT) WHERE COUNT(ORDERS_PLACED) > 0");
    total += s;
    assert_eq!(r.rows.len(), n_cust);
    let orders_seen: usize = col(&r, "COUNT(ORDERS_PLACED)").iter().map(|v| v.parse::<usize>().unwrap()).sum();
    assert_eq!(orders_seen, n_orders, "every order is counted under exactly one customer");
    // 4. A sorted, materialised answer: the biggest open orders.
    let (r, s) = timed("SORT ORDERS ... BY.DSND AMOUNT (the largest open ones)", "LIST ORDERS CUSTOMER.NAME AMOUNT STATUS WHERE AMOUNT > 995 AND STATUS = \"OPEN\" BY AMOUNT DESC LIMIT 100");
    total += s;
    assert_eq!(r.rows.len(), 100.min(r.row_count as usize));
    let amounts: Vec<f64> = col(&r, "AMOUNT").iter().map(|v| v.parse().unwrap()).collect();
    assert!(amounts.windows(2).all(|w| w[0] >= w[1]));
    // 5. Buckets by month over a date index range.
    let (r, s) = timed("COUNT ORDERS WHERE ORDER_DATE >= ... PER MONTH(ORDER_DATE)", "COUNT ORDERS WHERE ORDER_DATE >= \"2024-06-01\" AND ORDER_DATE < \"2024-09-01\" PER MONTH(ORDER_DATE)");
    total += s;
    assert_eq!(r.rows.len(), 3);
    println!("bulk load of {} orders with 4 indexes: {:.1}s; the five reports, each run twice (indexed and not): {:.1}s in all", n_orders, load, total);
    let allowed = if release { RELEASE_BOUND_SECS } else { RELEASE_BOUND_SECS * 20.0 };
    assert!(total < allowed, "the reports took {:.1}s, the bound is {:.0}s", total, allowed);
}
