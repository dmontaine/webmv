// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-29: the in-memory select lists are bounded (`cleanroom/shared/df29-names.md` L1-L9, FD29-3, FD29-9..11, C17-C20).  Tests T1, T2, T4,
//! T5, T9 and the share and the class bound, against `Lists` and `HeldBudget` directly.

mod common;

use common::Env;
use query::lists::{list_cells, HeldBudget, Lists};
use query::{ListData, ListRefusal};
use std::sync::Arc;
use std::time::Duration;

fn data(n: usize) -> ListData {
    ListData { file: "F".into(), ids: Arc::new((0..n).map(|i| format!("id{:05}", i).into_bytes()).collect()) }
}

fn day() -> Duration {
    Duration::from_secs(limits::LIST_LIFETIME_SECS)
}

/// The cells of `n` ids of 7 bytes under a one-byte name: 1 cell each (31 bytes) plus 1 for the name.
fn cells(n: u64) -> u64 {
    n + 1
}

#[test]
fn the_cells_of_a_list_are_the_formula() {
    let ids = vec![vec![b'x'; 10], vec![b'y'; 41], vec![b'z'; 40]];
    // ceil(34/64) = 1, ceil(65/64) = 2, ceil(64/64) = 1; the name "abc": ceil(27/64) = 1
    assert_eq!(list_cells("abc", &ids), 1 + 2 + 1 + 1);
    assert_eq!(list_cells("a", &[]), 1);
}

#[test]
fn lists_per_owner_lets_go_own_oldest() {
    let b = HeldBudget::new(10_000_000);
    let l = Lists::with_budget(day(), b.clone());
    for i in 1..=20 {
        l.put("ann", &format!("l{}", i), data(2)).unwrap();
    }
    l.put("bob", "b1", data(2)).unwrap();
    // l1 is used, so the 21st lets l2 go instead (worked example 2)
    assert!(l.get("ann", "l1").is_some());
    l.put("ann", "l21", data(2)).unwrap();
    assert!(l.get("ann", "l1").is_some());
    assert!(l.get("ann", "l2").is_none(), "the least recently used went");
    assert!(l.get("ann", "l3").is_some());
    assert!(l.get("bob", "b1").is_some(), "another owner's is untouched");
    assert_eq!(l.names("ann").len(), 20);
    // the cells follow: 20 of ann's, 1 of bob's
    assert_eq!(b.usage().lists, 21 * cells(2));
    assert_eq!(b.person_cells("ann"), 20 * cells(2));
}

#[test]
fn replacing_a_held_name_at_twenty_lets_nothing_go() {
    let b = HeldBudget::new(10_000_000);
    let l = Lists::with_budget(day(), b.clone());
    for i in 1..=20 {
        l.put("ann", &format!("l{}", i), data(2)).unwrap();
    }
    let g1 = l.get_gen("ann", "l5").unwrap().1;
    let g2 = l.put("ann", "L5", data(5)).unwrap();
    assert!(g2 > g1, "a replacement is a new generation");
    assert_eq!(l.names("ann").len(), 20);
    assert!(l.get("ann", "l1").is_some());
    assert_eq!(l.get("ann", "l5").unwrap().ids.len(), 5);
    assert_eq!(b.usage().lists, 19 * cells(2) + cells(5));
}

#[test]
fn the_order_is_a_counter_never_a_clock() {
    let b = HeldBudget::new(10_000_000);
    let l = Lists::with_budget(day(), b);
    // made within a millisecond of each other, still one order
    for i in 1..=21 {
        l.put("ann", &format!("l{}", i), data(1)).unwrap();
    }
    assert!(l.get("ann", "l1").is_none());
    assert!(l.get("ann", "l2").is_some());
}

#[test]
fn lists_expire_and_give_their_cells_back_and_a_closed_database_gives_the_rest() {
    let b = HeldBudget::new(10_000_000);
    let l = Lists::with_budget(Duration::from_millis(100), b.clone());
    l.put("ann", "short", data(3)).unwrap();
    assert_eq!(b.usage().cells, cells(3));
    std::thread::sleep(Duration::from_millis(250));
    assert!(l.get("ann", "short").is_none());
    assert_eq!((b.usage().cells, b.usage().lists, b.person_cells("ann")), (0, 0, 0), "expiry gives the cells back");
    let l2 = Lists::with_budget(day(), b.clone());
    l2.put("ann", "kept", data(4)).unwrap();
    assert_eq!(b.usage().lists, cells(4));
    drop(l2);
    assert_eq!((b.usage().cells, b.usage().lists), (0, 0), "a database that is closed gives every cell back");
    assert_eq!(l.ttl_secs(), 0);
}

#[test]
fn the_constant_is_the_one_the_engine_uses() {
    assert_eq!(query::Engine::new().lists.ttl_secs(), limits::LIST_LIFETIME_SECS);
    assert_eq!(limits::LIST_LIFETIME_SECS, 86_400);
}

#[test]
fn exchange_under_two_threads_never_passes_the_cap() {
    // the cap is 800 cells; two threads make and give back lists while a third takes cells for held results, all at once
    let b = HeldBudget::new(800);
    let mut hs = Vec::new();
    for t in 0..2 {
        let b = b.clone();
        hs.push(std::thread::spawn(move || {
            let person = format!("p{}", t);
            let mut held = 0u64;
            let mut peak = 0u64;
            for _ in 0..20_000 {
                if b.exchange(0, 1, &person).is_ok() {
                    held += 1;
                }
                peak = peak.max(b.usage().cells);
                if held > 40 && b.exchange(5, 0, &person).is_ok() {
                    held -= 5;
                }
            }
            (held, peak)
        }));
    }
    let taker = {
        let b = b.clone();
        std::thread::spawn(move || {
            let mut got = 0u64;
            let mut peak = 0u64;
            for _ in 0..20_000 {
                if b.take(query::Holder::Result, 7) {
                    got += 7;
                }
                peak = peak.max(b.usage().cells);
                if got > 300 {
                    b.give_back(query::Holder::Result, 7);
                    got -= 7;
                }
            }
            (got, peak)
        })
    };
    let mut total = 0;
    for h in hs {
        let (held, peak) = h.join().unwrap();
        assert!(peak <= 800, "the cap was passed: {}", peak);
        total += held;
    }
    let (got, peak) = taker.join().unwrap();
    assert!(peak <= 800, "the cap was passed: {}", peak);
    assert_eq!(b.usage().cells, total + got);
    assert_eq!(b.usage().lists, total);
}

#[test]
fn a_shrinking_exchange_always_succeeds_even_past_a_lowered_cap() {
    let b = HeldBudget::new(80_000);
    b.exchange(0, 10_000, "ann").unwrap();
    b.set_cap(800);
    assert_eq!(b.exchange(10_000, 9_000, "ann"), Ok(()), "the cap was lowered under what is held");
    assert_eq!(b.exchange(9_000, 9_001, "ann"), Err(ListRefusal::Share));
    assert_eq!(b.person_cells("ann"), 9_000);
    assert_eq!(b.exchange(9_000, 0, "ann"), Ok(()));
    assert_eq!((b.usage().cells, b.person_cells("ann")), (0, 0));
}

#[test]
fn list_share_refuses_past_an_eighth() {
    // cap 8,000 cells: a person's share is 1,000 and the class bound 4,000
    let b = HeldBudget::new(8_000);
    assert_eq!((b.list_share(), b.list_class()), (1_000, 4_000));
    let l = Lists::with_budget(day(), b.clone());
    // a list larger than the share alone: 422 query.limit naming the setting, nothing changes
    let e = l.put("ann", "big", data(1_000)).unwrap_err();
    assert_eq!(e.code, "query.limit");
    assert!(e.message.contains("query_held_cells"), "{}", e.message);
    // exactly the share is allowed (<=): 999 ids and the name's cell
    l.put("ann", "fits", data(999)).unwrap();
    assert_eq!(b.person_cells("ann"), 1_000);
    // past the share the person's own least recently used goes: a second list of 600 lets "fits" go
    l.put("ann", "second", data(599)).unwrap();
    assert!(l.get("ann", "fits").is_none());
    assert_eq!(b.person_cells("ann"), 600);
    // a replacement that fits only by the exchange: 600 -> 1,000
    l.put("ann", "second", data(999)).unwrap();
    assert_eq!(b.person_cells("ann"), 1_000);
}

#[test]
fn a_refusal_lets_nothing_go() {
    let b = HeldBudget::new(8_000);
    let l1 = Lists::with_budget(day(), b.clone());
    let l2 = Lists::with_budget(day(), b.clone());
    // ann holds 700 cells in the other database and 200 in this one
    l2.put("ann", "elsewhere", data(699)).unwrap();
    l1.put("ann", "here", data(199)).unwrap();
    // 300 more cannot fit even with "here" let go (700 + 300 > 1,000 is false: 1,000 fits), so 400 more cannot
    let e = l1.put("ann", "more", data(399)).unwrap_err();
    assert_eq!(e.code, "query.limit", "the rest is held in another database: 422, no Retry-After");
    assert!(e.message.contains("other database") && e.message.contains("query_held_cells"), "{}", e.message);
    assert!(l1.get("ann", "here").is_some(), "a refusal lets nothing go");
    assert!(l2.get("ann", "elsewhere").is_some());
    // 300 fits once "here" goes
    l1.put("ann", "fits", data(299)).unwrap();
    assert!(l1.get("ann", "here").is_none());
}

#[test]
fn an_idle_databases_expired_lists_are_swept_before_a_refusal() {
    let b = HeldBudget::new(8_000);
    let idle = Lists::with_budget(Duration::from_millis(100), b.clone());
    let busy = Lists::with_budget(day(), b.clone());
    idle.put("ann", "old", data(900)).unwrap();
    std::thread::sleep(Duration::from_millis(250));
    // nobody touched the idle database; its expired list still holds the share
    assert_eq!(b.person_cells("ann"), 901);
    busy.put("ann", "new", data(500)).unwrap();
    assert_eq!(b.person_cells("ann"), 501, "the sweep gave the idle database's cells back, then the exchange was tried again");
}

#[test]
fn list_class_keeps_half_for_results_and_tables() {
    // cap 800: share 100, class 400.  Five people hold 100 each: the sixth is refused by the class bound with a 503 (server.busy)
    let b = HeldBudget::new(800);
    let l = Lists::with_budget(day(), b.clone());
    for p in 0..4 {
        l.put(&format!("p{}", p), "x", data(99)).unwrap();
    }
    assert_eq!(b.usage().lists, 400);
    let e = l.put("p4", "x", data(10)).unwrap_err();
    assert_eq!(e.code, "server.busy");
    assert_eq!(b.usage().lists, 400);
    // the class bound is inclusive: a shrink then an exact fit
    assert!(l.drop_list("p0", "x"));
    l.put("p4", "x", data(99)).unwrap();
    assert_eq!(b.usage().lists, 400);
    // the other half is the results' and the tables'
    assert!(b.take(query::Holder::Result, 400));
    assert!(!b.take(query::Holder::Result, 1));
    // and the server's budget being full is busy too
    l.drop_list("p4", "x");
    assert!(b.take(query::Holder::Result, 90));
    let e = l.put("p5", "x", data(10)).unwrap_err();
    assert_eq!(e.code, "server.busy");
}

#[test]
fn a_default_context_refuses_to_and_a_run_context_may() {
    // FD29-3, T9: every caller that passes `RunCtx::default()` (an app, bulk, a table, a report, a saved query) refuses TO in the engine
    let e = Env::shop();
    let err = e.err("SELECT ORDERS WHERE STATUS = \"OPEN\" TO tmp");
    assert_eq!(err.code, "query.select_to");
    assert!(e.eng.lists.names("tester").is_empty());
    // USING of a name still works as an ordinary refusal, and EXPLAIN of a TO sentence is allowed
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let ex = e.eng.explain(&snap.as_ref(), &st, &query::OpenHost, "tester", query::Input::Sentence("SELECT ORDERS TO tmp"), &query::Params::new(), &query::RunCtx::default());
    assert!(ex.is_ok(), "{:?}", ex.err().map(|e| e.message));
    let mut ctx = query::RunCtx { may_make_list: true, ..query::RunCtx::default() };
    let out = e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "tester", query::Input::Sentence("SELECT ORDERS TO tmp"), &query::Params::new(), &mut ctx).unwrap();
    assert!(out.result.selected.as_ref().unwrap().generation > 0);
    assert_eq!(e.eng.lists.names("tester").len(), 1);
}

#[test]
fn list_names_are_bounded() {
    let e = Env::shop();
    let st = e.cat.state();
    let snap = e.db.store().snapshot().unwrap();
    let mut ctx = query::RunCtx { may_make_list: true, ..query::RunCtx::default() };
    let mut run = |tree: &str| {
        let j = text::json::parse(tree).unwrap();
        e.eng.run(&snap.as_ref(), &st, &query::OpenHost, "tester", query::Input::Tree(&j), &query::Params::new(), &mut ctx).map(|_| ())
    };
    assert_eq!(run(r#"{"verb":"select","file":"ORDERS","to":"a b"}"#).unwrap_err().code, "query.list_name");
    assert_eq!(run(&format!(r#"{{"verb":"select","file":"ORDERS","to":"{}"}}"#, "n".repeat(129))).unwrap_err().code, "query.list_name");
    assert_eq!(run(r#"{"verb":"select","file":"ORDERS","using":"a\tb"}"#).unwrap_err().code, "query.list_name");
    assert!(run(r#"{"verb":"select","file":"ORDERS","to":"open.orders"}"#).is_ok());
    assert!(run(&format!(r#"{{"verb":"select","file":"ORDERS","to":"{}"}}"#, "n".repeat(128))).is_ok());
}
