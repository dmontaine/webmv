// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-28 part A: held query results per owner (`cleanroom/shared/df28-names.md` H1-H5, tests T1-T6, T10-T12, T14, T15).  One owner keeps
//! at most 6 held answers in one engine; a 7th lets go of the owner's own - one read to its end first, else the least recently used - and
//! never of another owner's.

use query::lists::{HeldBudget, Results};
use query::result::Selected;
use query::{Cell, ResultSet};
use std::sync::Arc;
use std::time::Duration;

/// An answer of `rows` rows of one cell each.
fn rs(rows: usize) -> ResultSet {
    ResultSet { rows: (0..rows).map(|i| vec![Cell::Text(format!("v{}", i))]).collect(), row_count: rows as u64, ..ResultSet::default() }
}

/// A SELECT's answer: no rows, a `selected` list.
fn select_rs() -> ResultSet {
    ResultSet { selected: Some(Selected { name: None, file: "F".into(), count: 3, generation: 0 }), ..ResultSet::default() }
}

fn results() -> (Results, Arc<HeldBudget>) {
    let b = HeldBudget::new(1_000_000);
    (Results::with_budget(Duration::from_secs(900), b.clone()), b)
}

fn put_n(r: &Results, owner: &str, n: usize) -> Vec<String> {
    (0..n).map(|_| r.put(owner, rs(2)).expect("held")).collect()
}

fn held(r: &Results, owner: &str, ids: &[String]) -> Vec<bool> {
    // `list` is not a use, so asking changes nothing
    let l = r.list(owner);
    ids.iter().map(|id| l.iter().any(|x| &x.0 == id)).collect()
}

#[test]
fn held_results_per_owner_lets_go_own_oldest() {
    let (r, b) = results();
    let ids = put_n(&r, "token a", 6);
    assert_eq!((b.usage().results, b.usage().cells), (6, 12));
    let seventh = r.put("token a", rs(5)).unwrap();
    // the first was let go: its 2 cells and its count are back, the 7th's 5 are taken
    assert_eq!((b.usage().results, b.usage().cells), (6, 10 + 5));
    assert!(r.get("token a", &ids[0]).is_none());
    for id in &ids[1..] {
        assert!(r.get("token a", id).is_some());
    }
    assert!(r.get("token a", &seventh).is_some());
}

#[test]
fn another_owners_answers_are_never_let_go() {
    let (r, b) = results();
    let a = put_n(&r, "token a", 6);
    let bb = put_n(&r, "token b", 6);
    assert_eq!(b.usage().results, 12);
    r.put("token a", rs(2)).unwrap();
    assert_eq!(r.count_for("token b"), 6);
    assert_eq!(r.count_for("token a"), 6);
    assert!(bb.iter().all(|id| r.get("token b", id).is_some()));
    assert!(r.get("token a", &a[0]).is_none());
    assert_eq!(b.usage().results, 12);
}

#[test]
fn a_fetch_is_a_use() {
    let (r, _) = results();
    let ids = put_n(&r, "u", 6);
    assert!(r.get("u", &ids[0]).is_some());
    r.put("u", rs(2)).unwrap();
    assert!(r.get("u", &ids[0]).is_some(), "the fetched one stays");
    assert!(r.get("u", &ids[1]).is_none(), "the second, now the least recently used, went");
}

#[test]
fn an_answer_read_to_its_end_goes_first() {
    let (r, _) = results();
    let ids = put_n(&r, "u", 6);
    r.served_to_end("u", &ids[3]);
    r.put("u", rs(2)).unwrap();
    assert!(r.get("u", &ids[3]).is_none(), "the done one went though the first is older");
    assert!(r.get("u", &ids[0]).is_some());
}

#[test]
fn a_full_budget_lets_nothing_go() {
    // 6 answers of 10 cells = 60; room for 65: a 7th of 10 cells does not fit, and nothing is let go for it
    let r = Results::new(Duration::from_secs(900), 65);
    let ids: Vec<String> = (0..6).map(|_| r.put("u", rs(10)).unwrap()).collect();
    let err = r.put("u", rs(10)).unwrap_err();
    assert_eq!(err.code, "server.busy");
    assert_eq!(r.count_for("u"), 6);
    assert!(ids.iter().all(|id| r.get("u", id).is_some()));
}

#[test]
fn select_answers_count_and_are_never_done() {
    // a SELECT's answer served to its end stays not done: the done non-SELECT answer goes before it
    let (r, _) = results();
    let n0 = r.put("u", rs(2)).unwrap();
    let s1 = r.put("u", select_rs()).unwrap();
    let rest: Vec<String> = (0..4).map(|_| r.put("u", rs(2)).unwrap()).collect();
    r.get("u", &s1); // the SELECT is not the least recently used
    r.served_to_end("u", &s1);
    r.served_to_end("u", &rest[1]);
    r.put("u", rs(2)).unwrap();
    assert!(r.get("u", &rest[1]).is_none(), "the done non-SELECT answer went");
    assert!(r.get("u", &s1).is_some());
    assert!(r.get("u", &n0).is_some());

    // with no other answer done, the SELECT is not preferred either: the least recently used goes (n0), not s1
    let (r, _) = results();
    let n0 = r.put("u", rs(2)).unwrap();
    let s1 = r.put("u", select_rs()).unwrap();
    for _ in 0..4 {
        r.put("u", rs(2)).unwrap();
    }
    r.get("u", &s1);
    r.served_to_end("u", &s1);
    r.put("u", rs(2)).unwrap();
    assert!(r.get("u", &n0).is_none(), "the least recently used went, not the SELECT's answer that was 'served to its end'");
    assert!(r.get("u", &s1).is_some());

    // among only SELECTs the least recently used goes, and they count as held
    let (r, b) = results();
    let ids: Vec<String> = (0..6).map(|_| r.put("u", select_rs()).unwrap()).collect();
    r.get("u", &ids[0]);
    r.put("u", select_rs()).unwrap();
    assert!(r.get("u", &ids[1]).is_none());
    assert!(r.get("u", &ids[0]).is_some());
    assert_eq!(b.usage().results, 6);
}

#[test]
fn eight_threads_of_one_owner_never_hold_more_than_six() {
    let (r, b) = results();
    let r = Arc::new(r);
    let hs: Vec<_> = (0..8)
        .map(|t| {
            let r = r.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    let id = r.put("u", rs(1 + (t + i) % 4)).unwrap();
                    if i % 3 == 0 {
                        r.served_to_end("u", &id);
                    }
                    let _ = r.get("u", &id);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    let held = r.list("u");
    assert_eq!(held.len(), 6);
    assert_eq!(r.count_for("u"), 6);
    let u = b.usage();
    assert_eq!(u.results, 6, "the count given back matches the count held");
    // every answer is 1 to 4 cells of one column; the cells held are the sum of the held answers' cells
    let sum: u64 = held.iter().map(|(id, ..)| r.get("u", id).unwrap().cells() as u64).sum();
    assert_eq!(u.cells, sum);
}

#[test]
fn the_lifetime_does_not_slide() {
    let r = Results::new(Duration::from_millis(400), 1000);
    let id = r.put("u", rs(2)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(r.get("u", &id).is_some());
    std::thread::sleep(Duration::from_millis(350));
    assert!(r.get("u", &id).is_none(), "gone at the ttl from the put, though fetched at half-life");
}

#[test]
fn list_is_not_a_use_and_a_get_is() {
    let (r, _) = results();
    let ids = put_n(&r, "u", 6);
    assert_eq!(r.list("u").len(), 6);
    r.put("u", rs(2)).unwrap();
    assert_eq!(held(&r, "u", &ids)[0], false, "listing did not keep the first");
    // `save` of the API route only gets (a use): the same shape with a get keeps it
    let (r, _) = results();
    let ids = put_n(&r, "u", 6);
    let _ = r.get("u", &ids[0]);
    r.put("u", rs(2)).unwrap();
    assert_eq!(held(&r, "u", &ids)[0], true);
    assert_eq!(held(&r, "u", &ids)[1], false);
}

#[test]
fn among_two_done_answers_the_least_recently_used_goes() {
    let (r, _) = results();
    let ids = put_n(&r, "u", 6);
    r.served_to_end("u", &ids[2]);
    r.served_to_end("u", &ids[4]);
    r.get("u", &ids[2]); // 2 is now the more recently used of the two done ones
    r.put("u", rs(2)).unwrap();
    assert!(r.get("u", &ids[4]).is_none());
    assert!(r.get("u", &ids[2]).is_some());
}

#[test]
fn the_limit_is_per_database() {
    // each database has its own engine and so its own `Results`; they share the server's budget
    let b = HeldBudget::new(1_000_000);
    let first = Results::with_budget(Duration::from_secs(900), b.clone());
    let second = Results::with_budget(Duration::from_secs(900), b.clone());
    put_n(&first, "u", 6);
    let others = put_n(&second, "u", 6);
    first.put("u", rs(2)).unwrap();
    assert_eq!(first.count_for("u"), 6);
    assert_eq!(second.count_for("u"), 6);
    assert!(others.iter().all(|id| second.get("u", id).is_some()));
    assert_eq!(b.usage().results, 12);
}

#[test]
fn a_seventh_of_the_same_size_leaves_the_server_wide_usage_unchanged() {
    let (r, b) = results();
    put_n(&r, "u", 6);
    let before = b.usage();
    r.put("u", rs(2)).unwrap();
    let after = b.usage();
    assert_eq!((before.results, before.cells), (after.results, after.cells));
}
