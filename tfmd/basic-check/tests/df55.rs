// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-55 (I1): adding a field to a file never produces a diagnostic.  `..` is always a member (the catalog only improves the message of
//! an error the member check raises anyway) and a bare name in a `where` is always the program's.  The invariant is checked over a set
//! of programs against a catalog and the same catalog with one more field: the second never has a code the first lacks.  The list of
//! the catalog-dependent codes a rebuild classifies by is held here too.

use basic_check::{catalog_breaking, catalog_dependent, check_source, Catalog, Options, ADDITION_CODES, CATALOG_CODES};
use basic_syntax::codes::Severity;

fn catalog(extra: &str) -> Catalog {
    let body = format!(
        r#"{{"time_zone":"UTC","files":[
 {{"name":"orders","fields":[
   {{"name":"amount","position":1,"type":"number(2)","shape":"single"}},
   {{"name":"status","position":2,"type":"text","shape":"single"}}{}],
  "relationships":[],"groups":[],"reverse_relationships":[]}}]}}"#,
        extra
    );
    Catalog::from_text(&body, "test").unwrap()
}

fn codes(src: &str, extra: &str) -> Vec<String> {
    let o = Options { catalog: Some(catalog(extra)), ..Default::default() };
    let mut v: Vec<String> = check_source("t.bas", src, &o).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.code.to_string()).collect();
    v.sort();
    v
}

/// The errors of a program after a field was ADDED are among the errors it had before.
fn adding_adds_nothing(src: &str, field: &str) {
    let extra = format!(r#",{{"name":"{}","position":3,"type":"text","shape":"single"}}"#, field);
    let before = codes(src, "");
    let after = codes(src, &extra);
    for c in &after {
        assert!(before.contains(c), "adding {} to ORDERS made {} appear in {:?}: before {:?}, after {:?}", field, c, src, before, after);
    }
}

const HEAD: &str = "o = read(orders, 'O1')\n";

#[test]
fn ex3_ex4_a_field_named_like_a_member_or_a_function_is_still_the_member_or_the_function() {
    // ex4 (E8): a field LEN and `o..len`; before this round: B0224 and the program left the deployment
    assert!(codes(&format!("{}print o..len\n", HEAD), r#",{"name":"len","position":3,"type":"text","shape":"single"}"#).is_empty());
    adding_adds_nothing(&format!("{}print o..len\n", HEAD), "len");
    // ex3: the program's own function `total`, called o..total, and a field TOTAL added
    let src = format!("function total(x)\n   return 1\nend function\n{}print o..total\n", HEAD);
    adding_adds_nothing(&src, "total");
    // a built-in member and a built-in function
    adding_adds_nothing(&format!("{}print o..upcase\n", HEAD), "upcase");
    adding_adds_nothing(&format!("{}x = 'a'\nprint x..upcase\n", HEAD), "upcase");
}

#[test]
fn the_catalog_still_improves_the_message_of_an_error_that_is_raised_anyway() {
    // `region` is a field and no member: `o..region` is B0224 with or without the field, and with the catalog it says what to write
    let o = Options { catalog: Some(catalog(r#",{"name":"region","position":3,"type":"text","shape":"single"}"#)), ..Default::default() };
    let ds: Vec<_> = check_source("t.bas", &format!("{}print o..region\n", HEAD), &o).into_iter().filter(|d| d.code == "B0224").collect();
    assert_eq!(ds.len(), 1, "{:?}", ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    assert!(ds[0].message.contains("o.region"), "{}", ds[0].message);
    adding_adds_nothing(&format!("{}print o..region\n", HEAD), "region");
    // without the catalog it is the same code
    let ds: Vec<_> = check_source("t.bas", &format!("{}print o..nothing\n", HEAD), &Options::default()).into_iter().filter(|d| d.code == "B0224").collect();
    assert_eq!(ds.len(), 1);
}

#[test]
fn ex5_a_bare_name_in_a_where_is_always_the_programs() {
    // an old program with an unresolved include (its names are unknown) and `where o.amount > limit`: adding a field `limit` is nothing
    let src = "$include missing\nfor each order in orders where order.amount > limit\n   print order.id\nnext order\nend\n";
    adding_adds_nothing(src, "limit");
    // and a bare name that is the program's own variable
    let src = "limit = 5\nfor each order in orders where order.amount > limit\n   print order.id\nnext order\nend\n";
    adding_adds_nothing(src, "limit");
    assert!(!codes(src, r#",{"name":"limit","position":3,"type":"text","shape":"single"}"#).contains(&"B0111".to_string()));
}

#[test]
fn the_catalog_dependent_codes_are_a_list_the_rebuild_can_use() {
    // B0224 and B0111 are NOT in it: after I1 they never depend on the catalog for whether they are raised
    for c in ["B0224", "B0111", "B0153", "B0271", "B0272", "B0273", "B0258"] {
        assert!(!catalog_dependent(c), "{}", c);
    }
    for c in ["B0222", "B0223", "B0225", "B0226", "B0227", "B0228", "B0264", "B0163", "B0140"] {
        assert!(catalog_dependent(c), "{}", c);
    }
    // an ADDITION (a file made with a variable's name) is a warning, never a break
    assert_eq!(ADDITION_CODES, &["B0228"]);
    assert!(!catalog_breaking("B0228") && catalog_breaking("B0222"));
    assert!(ADDITION_CODES.iter().all(|c| CATALOG_CODES.contains(c)));
}

#[test]
fn a_dropped_field_is_still_an_error_with_its_line() {
    // the other direction, which the rebuild holds a program for: B0222 at the line that names the field
    let o = Options { catalog: Some(catalog("")), ..Default::default() };
    let ds = check_source("t.bas", &format!("{}print 'a'\nprint o.discount\n", HEAD), &o);
    let d = ds.iter().find(|d| d.code == "B0222").expect("B0222");
    assert_eq!(d.line, 3);
}
