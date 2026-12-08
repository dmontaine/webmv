// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-31 (`cleanroom/shared/df31-names.md`, D9): THE REGISTRY TEST.  One diagnostic code, one meaning.
//!
//! (a) every code literal (`"B0xxx"` / `"B2xxx"`, after a `//` comment is stripped) in the non-test source of basic-check,
//! basic-syntax and basic-compile, outside the two registry files, is registered, and no retired number is emitted;
//! (b) the generator's SITE INVENTORY: every code literal of basic-compile's source has a row (file, message stem, code, the registry's
//! title, role) and every row a literal; an `own` row's code is a compile-stage code, a `guard` row's a checker-stage code (the checker
//! refuses first), a `read` row is a comparison, not an emission; every compile-stage code has a literal in basic-compile and none in
//! basic-check outside the registry;
//! (c) every code named inside a registered title or explanation is registered or retired;
//! and every compile-stage code's bad and good example is run through `compile` (R6).

use basic_check::codes::{all_codes, RETIRED_CODES};
use basic_compile::{compile, CompileOptions};
use basic_syntax::codes::Stage;
use std::path::{Path, PathBuf};

fn crate_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name)
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {}", dir.display(), e)).map(|e| e.unwrap().path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// One code literal: the file (relative to its crate's src), the code and the line it stands on (comment stripped).
struct Lit {
    krate: &'static str,
    file: String,
    code: String,
    line: String,
}

/// The non-test source files of the three crates, without the two registry files.
fn literals() -> Vec<Lit> {
    let mut out = Vec::new();
    for krate in ["basic-check", "basic-syntax", "basic-compile"] {
        let src = crate_dir(krate).join("src");
        let mut files = Vec::new();
        rs_files(&src, &mut files);
        for f in files {
            let rel = f.strip_prefix(&src).unwrap().to_string_lossy().to_string();
            if (krate != "basic-compile" && rel == "codes.rs") || (krate == "basic-compile" && rel == "tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            for raw in text.lines() {
                let line = match raw.find("//") {
                    Some(i) => &raw[..i],
                    None => raw,
                };
                let b = line.as_bytes();
                let mut i = 0;
                while i + 7 <= b.len() {
                    // "B0ddd" or "B2ddd"
                    if b[i] == b'"' && b[i + 1] == b'B' && (b[i + 2] == b'0' || b[i + 2] == b'2') && b[i + 3..i + 6].iter().all(u8::is_ascii_digit) && b.get(i + 6) == Some(&b'"') {
                        out.push(Lit { krate, file: rel.clone(), code: line[i + 1..i + 6].to_string(), line: line.to_string() });
                        i += 7;
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }
    out
}

fn registered() -> Vec<basic_syntax::codes::CodeInfo> {
    all_codes()
}

fn is_retired(code: &str) -> bool {
    RETIRED_CODES.iter().any(|r| r.code == code)
}

#[test]
fn a_every_code_literal_is_registered_and_no_retired_number_is_emitted() {
    let reg = registered();
    let lits = literals();
    assert!(lits.len() > 300, "the scan found only {} literals: the folders are not being walked", lits.len());
    for l in &lits {
        assert!(!is_retired(&l.code), "{}/{}: {} is retired and must not be emitted: {}", l.krate, l.file, l.code, l.line.trim());
        assert!(reg.iter().any(|c| c.code == l.code), "{}/{}: {} is not registered: {}", l.krate, l.file, l.code, l.line.trim());
    }
}

#[derive(PartialEq, Debug)]
enum Role {
    /// The site's code is a compile-stage code: only the generator reports it.
    Own,
    /// A second guard behind a checker rule: the checker's own code, reported by the generator only when the checker was skipped.
    Guard,
    /// A comparison, not an emission.
    Read,
}

use Role::{Guard, Own, Read};

/// THE SITE INVENTORY of basic-compile/src: (file, a stem of the line it stands on, code, the registry's title of that code, role).
/// A new generator site, or an old code given a new meaning, needs a reviewed edit here.
#[rustfmt::skip]
fn inventory() -> Vec<(&'static str, &'static str, &'static str, &'static str, Role)> {
    vec![
        ("gen.rs", "label {} not found", "B0113", "label referenced but not defined", Guard),
        ("gen.rs", "words_of(verb)", "B0147", "a statement is missing a part it needs (or has one too many)", Guard),
        ("gen.rs", "is not supported in WebMV BASIC", "B0145", "$MODE (other than UV.LOCATE) and $DICT are not supported", Guard),
        ("gen.rs", "is only allowed inside a loop", "B0146", "EXIT, CONTINUE, WHILE or UNTIL outside every loop", Guard),
        ("gen.rs", "is outside a LOOP or FOR", "B0172", "EXIT / CONTINUE names a loop that is not open", Guard),
        ("gen.rs", "is outside a LOOP or FOR", "B0146", "EXIT, CONTINUE, WHILE or UNTIL outside every loop", Guard),
        ("gen.rs", "ADD takes a variable holding a list", "B0173", "FOR EACH or ADD used wrongly", Guard),
        ("gen.rs", "local subroutine {} not found", "B0113", "label referenced but not defined", Guard),
        ("gen.rs", "a label was expected", "B0149", "the compiler met a form the checker should have refused", Own),
        ("gen.rs", "\"fm\" | \"vm\"", "B0206", "a constant or a named value is assigned", Guard),
        ("gen.rs", "\"fm\" | \"vm\"", "B0170", "a constant the program declares is assigned (CONST, enum member, EQUATE, $define name)", Guard),
        ("gen.rs", "is not a matrix", "B0153", "this cannot be assigned to", Own),
        ("gen.rs", "this cannot be assigned to", "B0153", "this cannot be assigned to", Own),
        ("gen.rs", "is a matrix and needs a subscript", "B0149", "the compiler met a form the checker should have refused", Own),
        ("gen.rs", "`NAME in COLLECTION where", "B0149", "the compiler met a form the checker should have refused", Own),
        ("gen.rs", "this cannot be used as a value here", "B0149", "the compiler met a form the checker should have refused", Own),
        ("gen.rs", "is not a call", "B0223", "a function after a single dot", Guard),
        ("gen.rs", "an @-variable cannot be called", "B0149", "the compiler met a form the checker should have refused", Own),
        ("gen.rs", "arguments before any named one", "B0144", "a built-in function given the wrong number of arguments, or a named argument it does not take", Own),
        ("gen.rs", "PARSE takes only", "B0144", "a built-in function given the wrong number of arguments, or a named argument it does not take", Own),
        ("gen.rs", "arguments, {} given", "B0144", "a built-in function given the wrong number of arguments, or a named argument it does not take", Own),
        ("gen.rs", "is not a function, a DEFFUN", "B0158", "no function, DEFFUN or routine of this name to call", Own),
        ("gen/loops.rs", "(...) takes {} here", "B0230", "a count, select, sum, any, every or no over rows in the wrong shape", Guard),
        ("gen/loops.rs", "takes one comparison", "B0237", "a quantifier without a comparison", Guard),
        ("browser.rs", "is not available in the browser: a browser program works", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "a loop over a file is not available", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "files of the operating system", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "a transaction is not available", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "execute is not available", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "sleep is not available", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "reaches the catalog", "B0280", "a statement the browser does not have", Own),
        ("browser.rs", "takes {} argument(s), not {}", "B0281", "a program the browser cannot call", Own),
        ("browser.rs", "answers a value", "B0281", "a program the browser cannot call", Own),
        ("browser.rs", "is a statement: write call", "B0281", "a program the browser cannot call", Own),
        ("browser.rs", "the program {} is not available", "B0281", "a program the browser cannot call", Own),
        ("browser.rs", "the function {} is not available", "B0281", "a program the browser cannot call", Own),
        ("browser.rs", "d.code == ", "B0117", "unknown function or undimensioned matrix", Read),
    ]
}

#[test]
fn b_the_generators_site_inventory_matches_the_source_and_the_registry() {
    let reg = registered();
    let inv = inventory();
    let lits: Vec<Lit> = literals().into_iter().filter(|l| l.krate == "basic-compile").collect();
    // each row: the registry's title, and the role against the code's stage
    for (file, stem, code, title, role) in &inv {
        let c = reg.iter().find(|c| c.code == *code).unwrap_or_else(|| panic!("{} {}: {} is not registered", file, stem, code));
        assert_eq!(c.title, *title, "{} {}: {}'s registered title changed - revisit the row", file, stem, code);
        match role {
            Own => assert_eq!(c.stage, Stage::Compile, "{} {}: an own row's code {} must be a compile-stage code", file, stem, code),
            Guard => assert_eq!(c.stage, Stage::Checker, "{} {}: a guard row's code {} must be a checker-stage code", file, stem, code),
            Read => {}
        }
    }
    // every literal has a row
    for l in &lits {
        let ok = inv.iter().any(|(file, stem, code, _, _)| *file == l.file && *code == l.code && l.line.contains(stem));
        assert!(ok, "{}: {} is not in the site inventory: {}", l.file, l.code, l.line.trim());
    }
    // every row has a literal
    for (file, stem, code, _, _) in &inv {
        let ok = lits.iter().any(|l| l.file == *file && l.code == *code && l.line.contains(stem));
        assert!(ok, "inventory row {} {} {} has no literal in the source", file, stem, code);
    }
    // every compile-stage code is emitted by the generator and by nothing in the checker
    let all = literals();
    for c in reg.iter().filter(|c| c.stage == Stage::Compile) {
        assert!(lits.iter().any(|l| l.code == c.code), "{} is a compile-stage code with no literal in basic-compile/src", c.code);
        assert!(!all.iter().any(|l| l.krate != "basic-compile" && l.code == c.code), "{} is a compile-stage code but basic-check or basic-syntax names it", c.code);
    }
}

#[test]
fn c_every_code_named_in_a_title_or_an_explanation_is_registered_or_retired() {
    let reg = registered();
    let mut texts: Vec<(String, String)> = reg.iter().flat_map(|c| [(c.code.to_string(), c.title.to_string()), (c.code.to_string(), c.explanation.to_string())]).collect();
    for r in RETIRED_CODES {
        texts.push((r.code.to_string(), r.reason.to_string()));
    }
    for (who, t) in texts {
        let b = t.as_bytes();
        for i in 0..b.len().saturating_sub(4) {
            if b[i] == b'B' && b[i + 1..i + 5].iter().all(u8::is_ascii_digit) && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
                let named = &t[i..i + 5];
                assert!(reg.iter().any(|c| c.code == named) || is_retired(named), "{}'s text names {}, which is neither registered nor retired", who, named);
            }
        }
    }
}

#[test]
fn compile_stage_codes_bad_and_good_examples_go_through_compile() {
    let opts = CompileOptions::default();
    let mut n = 0;
    for c in all_codes().iter().filter(|c| c.stage == Stage::Compile) {
        if c.bad.is_empty() {
            // a guard or a code that needs files: no program shows it (R6: the generator's guard tests drive its sites)
            assert!(c.good.is_empty(), "{}: a good example without a bad one", c.code);
            continue;
        }
        n += 1;
        let bad = match compile("t.bas", c.bad, &opts) {
            Ok(_) => panic!("{}: its bad example compiles: {:?}", c.code, c.bad),
            Err(e) => e,
        };
        assert!(bad.iter().any(|d| d.code == c.code), "{}: its bad example gives {:?}", c.code, bad.iter().map(|d| d.code).collect::<Vec<_>>());
        match compile("t.bas", c.good, &opts) {
            Ok(_) => {}
            Err(e) => panic!("{}: its good example {:?} does not compile: {:?}", c.code, c.good, e.iter().map(|d| (d.code, d.message.clone())).collect::<Vec<_>>()),
        }
    }
    assert!(n >= 3,"only {} compile-stage examples ran", n);
}

#[test]
fn the_guard_code_has_no_example_and_says_it_is_a_defect() {
    let c = all_codes().into_iter().find(|c| c.code == "B0149").unwrap();
    assert!(c.bad.is_empty() && c.good.is_empty());
    assert!(c.explanation.contains("defect") && c.explanation.contains("report it"));
    assert_eq!(c.stage, Stage::Compile);
}

#[test]
fn a_program_that_gives_each_moved_code_meets_it_through_run() {
    // worked examples 1-5 of the names table, through compile (the checker, then the generator)
    let opts = CompileOptions::default();
    let code = |src: &str| -> Vec<&'static str> {
        match compile("t.bas", src, &opts) {
            Ok(_) => Vec::new(),
            Err(e) => e.iter().map(|d| d.code).collect(),
        }
    };
    assert_eq!(code("exit\n"), vec!["B0146"]);
    assert_eq!(code("x = 1\nwhile x > 0\n"), vec!["B0146"]);
    assert_eq!(code("$mode foo\nx = 1\n"), vec!["B0145"]);
    assert_eq!(code("y = nosuch(1)\nprint y\n"), vec!["B0158"]);
    assert_eq!(code("x = len()\nprint x\n"), vec!["B0144"]);
    assert_eq!(code("x(1) = 5\nprint x\n"), vec!["B0153"]);
    assert_eq!(code("$define k 1\nk = 2\nprint k\n"), vec!["B0170"]);
    assert_eq!(code("$define k 1\nk += 2\nprint k\n"), vec!["B0170"]);
    assert_eq!(code("loop\n   exit for\nrepeat\n"), vec!["B0172"]);
    // a loop of every form the generator opens compiles with an EXIT, a CONTINUE, a WHILE and an UNTIL inside it
    for (open, close) in [("loop", "repeat"), ("for i = 1 to 3", "next i"), ("for each y in [1, 2]", "next y"), ("for each k, v in c", "next k"), ("for each o in orders", "next o")] {
        for stmt in ["exit", "continue", "while x < 3", "until x > 3"] {
            let src = format!("x = 1\nc = {{ a: 1 }}\n{}\n   {}\n{}\nprint x\n", open, stmt, close);
            let c = code(&src);
            assert!(!c.contains(&"B0146"), "{:?}: {:?}", src, c);
        }
    }
}
