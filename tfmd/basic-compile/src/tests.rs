// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-27 inside the crate (`generate` is `pub(crate)`): T4 (the generator refuses a statement missing a part, with the checker
//! skipped; every site of `gen.rs` that used to return in silence ends in an error), T8 (every verb of the table, given its shortest
//! form, is an error or emits code) and T9 (what the checker accepts the generator emits, and a clause body that runs is compiled).

use super::*;
use basic_check::shapes::{self, Clauses as Cl, Kind};
use basic_syntax::codes::Severity;

const PRE: &str = "x = 1\nf = 'f'\ng = 'g'\nid = 'a'\np = 'p'\nl = ''\nrec = 'r'\nn = 1\nfv = 'fv'\nm = ''\nout = ''\ny = ''\nd = ''\n";
const PRE_LINES: u32 = 13;

fn source(body: &str) -> String {
    format!("{}{}\n", PRE, body)
}

/// The statement through the generator alone (the checker is not asked).
fn generate_only(body: &str) -> Result<crate::Program, Vec<Diagnostic>> {
    let src = source(body);
    let parsed = basic_syntax::parse(&src);
    gen::generate("t.bas", &parsed.program, &basic_check::Options::default())
}

fn without_shapes<R>(f: impl FnOnce() -> R) -> R {
    gen::SKIP_SHAPES.with(|c| c.set(true));
    let r = f();
    gen::SKIP_SHAPES.with(|c| c.set(false));
    r
}

fn codes(r: &Result<crate::Program, Vec<Diagnostic>>) -> Vec<&'static str> {
    match r {
        Err(e) => e.iter().map(|d| d.code).collect(),
        Ok(_) => Vec::new(),
    }
}

/// Short forms, each missing a part (or with one too many).
const SHORT: &[&str] = &[
    "oswrite x",
    "oswrite",
    "osread else stop",
    "osread x else stop",
    "osdelete",
    "deleteseq else stop",
    "openseq p else stop",
    "openseq else stop",
    "readseq else stop",
    "readseq x else stop",
    "writeseq x",
    "writeseq",
    "writeseqf x",
    "writeblk x",
    "writeblk",
    "closeseq",
    "weofseq",
    "close",
    "write",
    "clearfile",
    "select",
    "sselect",
    "selectv f",
    "readnext else stop",
    "readlist else stop",
    "formlist",
    "formlistv l",
    "savelist else stop",
    "getlist else stop",
    "deletelist",
    "heading",
    "footing",
    "remove x",
    "execute",
    "hush",
    "set_status",
    "void",
    "precision",
    "call",
    "call 'x'",
    "throw",
    "assert",
    "ins 'x'",
    "del rec",
    "convert 'a' to 'b'",
    "swap 'a' with 'b'",
    "if then x = 1",
    "for i = 1\nnext i",
    "for each y\nnext y",
    "loop\n   while\nrepeat",
    "closeseq f, g",
    "osdelete p, g",
    "delete f, g, id",
    "write rec on f",
    "writev x on f, id",
    "transaction 1",
    "for each k, v in rec delimiter ','\nnext k",
    "execute query 'list orders'",
];

#[test]
fn t4_the_generator_refuses_a_statement_missing_a_part() {
    // with the table asked (the usual way) every form is an error of DF-27
    for body in SHORT {
        let r = generate_only(body);
        let c = codes(&r);
        assert!(c.iter().any(|c| matches!(*c, "B0147" | "B0148")), "{:?} -> {:?}", body, c);
    }
}

#[test]
fn t4_every_site_of_the_generator_ends_in_an_error_when_the_table_is_not_asked() {
    // the second guard: the table is skipped, so the let-else sites of gen.rs themselves are reached.  A form that is missing a part
    // only by its COUNT or its KIND (the table's own job) reaches no site and is listed
    let mut silent: Vec<&str> = Vec::new();
    for body in SHORT {
        let r = without_shapes(|| generate_only(body));
        let c = codes(&r);
        if !c.iter().any(|c| matches!(*c, "B0147" | "B0148")) && !body_is_counted_by_the_table_only(body) {
            silent.push(body);
        }
    }
    assert!(silent.is_empty(), "sites that still return in silence: {:?}", silent);
}

/// Forms the TABLE refuses by count or kind and no site of gen.rs ever looked at (an extra item gen.rs ignores, a kind it accepts).
fn body_is_counted_by_the_table_only(body: &str) -> bool {
    matches!(
        body,
        "closeseq f, g" | "osdelete p, g" | "delete f, g, id" | "write rec on f" | "writev x on f, id" | "transaction 1" | "for each k, v in rec delimiter ','\nnext k" | "close"
    )
}

#[test]
fn t4_the_read_guard_pushes_nothing_before_it_refuses() {
    // `read r from f` (no id): the old guard gave up AFTER the file operand was pushed
    let r = without_shapes(|| generate_only("read rec from f else stop"));
    assert!(codes(&r).contains(&"B0147"), "{:?}", codes(&r));
}

#[test]
fn t4_while_and_until_outside_every_loop_are_an_error_not_an_unpatched_jump() {
    for body in ["while x < 3", "until x > 3"] {
        let r = without_shapes(|| generate_only(body));
        assert!(codes(&r).contains(&"B0147"), "{:?}: {:?}", body, codes(&r));
        let r = generate_only(body);
        assert!(codes(&r).contains(&"B0147"), "{:?}: {:?}", body, codes(&r));
    }
    // inside a loop it compiles
    assert!(generate_only("for i = 1 to 3\n   while x < 3\nnext i").is_ok());
}

#[test]
fn t8_every_verb_given_its_shortest_form_is_an_error_or_emits_code() {
    // statements that rightly emit nothing (declarations and markers)
    const QUIET: &[&str] = &["null", "file", "deffun", "public", "private", "restricted", "shared", "use", "equate", "dim", "redim", "mat", "common", "clearcommon", "casing", "end", "inherit", "disinherit", "set.trigger", "precision"];
    let mut silent: Vec<String> = Vec::new();
    for v in basic_syntax::tables::VERBS {
        if v.removed() || QUIET.contains(&v.name) || basic_syntax::tables::REMOVED_STATEMENTS.iter().any(|(n, _)| *n == v.name) {
            continue;
        }
        let verb = basic_syntax::tables::spelled(v.name);
        for tail in ["", " x"] {
            let clause = if v.needs_clause() { " else stop" } else { "" };
            let body = format!("{}{}{}", verb, tail, clause);
            let src = source(&body);
            let opts = CompileOptions::default();
            match compile("t.bas", &src, &opts) {
                Err(_) => {}
                Ok(c) => {
                    if !c.program.lines.iter().any(|l| *l == PRE_LINES + 1) {
                        silent.push(body);
                    }
                }
            }
        }
    }
    assert!(silent.is_empty(), "verbs whose shortest form compiles to nothing: {:?}", silent);
}

/// A minimal instance of a shape: the verb, the items of its first group, then each required keyword group.
fn instance(verb: &str, shape: &shapes::Shape) -> String {
    let item = |k: Kind| match k {
        Kind::Field => "rec<2>",
        Kind::Indexed => "rec[2]",
        Kind::Callee => "hello(1)",
        _ => "x",
    };
    let mut s = verb.to_string();
    for g in shape.groups {
        if g.kw.is_empty() {
            if g.min > 0 {
                s.push(' ');
                s.push_str(&vec![item(g.kind); g.min as usize].join(", "));
            }
        } else if g.required {
            s.push(' ');
            s.push_str(g.kw);
            if g.min > 0 {
                s.push(' ');
                s.push_str(&vec![item(g.kind); g.min as usize].join(", "));
            }
        }
    }
    s
}

#[test]
fn t9_what_the_checker_accepts_the_generator_emits() {
    let mut bad: Vec<String> = Vec::new();
    let mut tried = 0;
    for row in shapes::ROWS {
        if row.guard_only || row.custom || matches!(row.verbs[0], "while" | "transaction" | "call" | "assert") {
            continue;
        }
        for verb in row.verbs {
            let v = basic_syntax::tables::spelled(verb);
            for shape in row.shapes {
                let mut body = instance(&v, shape);
                if basic_syntax::tables::verb(verb).is_some_and(|t| t.needs_clause()) {
                    body.push_str(" else print 'BODYRAN'");
                } else if shape.clauses == Cl::Yes && basic_syntax::tables::verb(verb).is_some_and(|t| t.takes_clauses()) {
                    body.push_str(" then print 'BODYRAN'");
                }
                let src = source(&body);
                let ds: Vec<_> = basic_check::check_source("t.bas", &src, &basic_check::Options::default()).into_iter().filter(|d| d.severity == Severity::Error && matches!(d.code, "B0147" | "B0148")).collect();
                if !ds.is_empty() {
                    bad.push(format!("checker refuses its own shape: {:?} -> {}", body, ds[0].message));
                    continue;
                }
                tried += 1;
                let parsed = basic_syntax::parse(&src);
                match gen::generate("t.bas", &parsed.program, &basic_check::Options::default()) {
                    Err(e) => {
                        if e.iter().any(|d| d.code == "B0147") {
                            bad.push(format!("generator refuses what the checker accepts: {:?} -> {}", body, e[0].message));
                        }
                    }
                    Ok(p) => {
                        if !p.lines.iter().any(|l| *l == PRE_LINES + 1) {
                            bad.push(format!("emits nothing: {:?}", body));
                        }
                        if body.contains("BODYRAN") && !p.consts.iter().any(|c| c == "BODYRAN") {
                            bad.push(format!("body not compiled: {:?}", body));
                        }
                    }
                }
            }
        }
    }
    assert!(tried > 40, "only {} instances tried", tried);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn every_row_names_a_verb_of_the_table() {
    for row in shapes::ROWS {
        for v in row.verbs {
            assert!(basic_syntax::tables::verb(v).is_some() || matches!(*v, "for" | "for each"), "{} is not a verb", v);
        }
    }
}
