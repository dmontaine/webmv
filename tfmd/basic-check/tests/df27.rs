// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
//! DF-27 (`cleanroom/shared/df27-names.md`): a statement missing a part it needs, or with one too many, is a compile error
//! (B0147), never dropped.  T1 (each row's short form), T2 (a complete form is accepted), T3 (ON for TO: B0148 and its fix),
//! T5 (every program the documents and the reference show checks clean), T6 (`describe` has `shapes`), T7 (IF alone), T11 / T12
//! (the loop and the clause rules), T13 (the words never name the forms that are not built).

use basic_check::{check_source, Diagnostic, Options};
use basic_syntax::codes::Severity;

fn errs(src: &str) -> Vec<Diagnostic> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

/// A program of `body` after the names it uses are assigned.
fn prog(body: &str) -> String {
    format!("x = 1\nf = 'f'\ng = 'g'\nid = 'a'\np = 'p'\nl = ''\nrec = 'r'\nn = 1\nfv = 'fv'\nm = ''\nout = ''\ny = ''\nd = ''\n{}\n", body)
}

/// The errors of the body's own lines (the preamble is six lines of assignments).
fn body_errs(body: &str) -> Vec<Diagnostic> {
    errs(&prog(body))
}

const PRE: u32 = 13;

fn only(body: &str) -> Diagnostic {
    let e = body_errs(body);
    assert_eq!(e.len(), 1, "{:?} -> {:?}", body, e.iter().map(|d| format!("{} {}", d.code, d.message)).collect::<Vec<_>>());
    e.into_iter().next().unwrap()
}

fn refused(body: &str, words: &str) {
    refused_as("B0147", body, words)
}

fn refused_as(code: &str, body: &str, words: &str) {
    let d = only(body);
    assert_eq!(d.code, code, "{:?}: {} {}", body, d.code, d.message);
    assert_eq!(d.message, words, "{:?}", body);
    assert!(d.line > PRE, "{:?} at line {}", body, d.line);
}

fn accepted(body: &str) {
    let e: Vec<String> = body_errs(body).into_iter().filter(|d| d.code == "B0147" || d.code == "B0148" || d.code == "B0146").map(|d| format!("{} {}", d.code, d.message)).collect();
    assert!(e.is_empty(), "{:?} refused: {:?}", body, e);
}

#[test]
fn t1_the_short_form_of_each_row_is_refused_with_the_rows_words() {
    let cases: &[(&str, &str)] = &[
        ("oswrite x", "OSWRITE needs a value and TO with the path: oswrite value to path"),
        ("oswrite x to p, g", "OSWRITE needs a value and TO with the path: oswrite value to path"),
        ("osread x else stop", "OSREAD needs a variable and FROM with the path: osread var from path else stop"),
        ("osdelete", "OSDELETE needs one path"),
        ("osdelete p, g", "OSDELETE needs one path"),
        ("deleteseq p, g else stop", "DELETESEQ needs one path: deleteseq path else stop"),
        ("openseq p else stop", "OPENSEQ needs the path and TO with a variable"),
        ("readseq x else stop", "READSEQ needs a variable and FROM with the file variable"),
        ("writeseq x", "WRITESEQ needs a value and TO with the file variable"),
        ("writeseqf x", "WRITESEQF needs a value and TO with the file variable"),
        ("writeblk x", "WRITEBLK needs a value and TO with the file variable"),
        ("closeseq", "CLOSESEQ needs one file variable"),
        ("closeseq f, g", "CLOSESEQ needs one file variable"),
        ("weofseq", "WEOFSEQ needs one file variable"),
        ("close", "CLOSE needs the file variable"),
        ("write rec on f", "WRITE needs the record, ON the file and the id: write rec on f, id"),
        ("write rec to f, id, g", "WRITE needs the record, ON the file and the id: write rec on f, id"),
        ("writev x on f, id", "WRITEV needs the value, ON the file, the id and the field"),
        ("delete orders", "DELETE needs the file and the id: delete file, id"),
        ("delete f, g, id", "DELETE needs the file and the id: delete file, id"),
        ("clearfile", "CLEARFILE needs the file"),
        ("transaction 1", "TRANSACTION needs START, COMMIT or ABORT"),
        ("select", "SELECT needs the file: select f"),
        ("sselect", "SSELECT needs the file: sselect f"),
        ("selectv f", "SELECTV needs the file and TO with a variable"),
        ("readnext else stop", "READNEXT needs a variable for the id"),
        ("readlist else stop", "READLIST needs a variable"),
        ("formlist", "FORMLIST needs the list"),
        ("formlistv l", "FORMLISTV needs the list and TO with a variable"),
        ("savelist else stop", "SAVELIST needs the list's name"),
        ("deletelist", "DELETELIST needs the list's name"),
        ("getlist else stop", "GETLIST needs the list's name"),
        ("heading", "HEADING needs the text"),
        ("footing", "FOOTING needs the text"),
        ("remove x", "REMOVE needs X[n], or a variable FROM a list variable"),
        ("remove x<2>", "REMOVE needs X[n], or a variable FROM a list variable"),
        ("execute", "EXECUTE needs the sentence: execute 'LIST ORDERS'"),
        ("hush", "HUSH needs ON, OFF or a value"),
        ("set_status", "SET.STATUS needs a value"),
        ("void", "VOID needs a value"),
        ("precision", "PRECISION needs a number"),
        ("if then x = 1", "IF needs a condition before THEN"),
        ("call", "CALL needs the name of the routine: call name(args)"),
        ("call 'x'", "CALL needs the name of the routine: call name(args)"),
        ("throw", "THROW needs the code: throw 'code', 'message'"),
        ("ins 'x'", "INS needs a value and BEFORE with a field: ins 'x' before rec<2>"),
        ("del rec", "DEL needs a field: del rec<2>"),
        ("convert 'a' to 'b'", "CONVERT needs the characters, TO and IN"),
        ("swap 'a' with 'b'", "SWAP needs the text, WITH and IN"),
        ("for i = 1\nnext i", "FOR needs a plain variable = start and TO with the last value"),
        ("for i = 1 to 3 while x\nnext i", "FOR takes no WHILE or UNTIL"),
        ("for each y\nnext y", "FOR EACH needs IN and the collection"),
        ("for each k, v in rec delimiter ','\nnext", "FOR EACH key, value takes no DELIMITER"),
        ("execute", "EXECUTE needs the sentence: execute 'LIST ORDERS'"),
    ];
    for (body, words) in cases {
        refused(body, words);
    }
}

#[test]
fn t1_the_error_stands_at_the_header_not_the_body() {
    let d = only("for i = 1\n   print i\nnext i");
    assert_eq!(d.line, PRE + 1);
    let src = prog("for i = 1\n   print i\nnext i");
    assert_eq!(&src[d.start..d.end], "for i = 1");
    let d = only("oswrite x");
    let src = prog("oswrite x");
    assert_eq!(&src[d.start..d.end], "oswrite x");
    let d = only("closeseq");
    let src = prog("closeseq");
    assert_eq!(&src[d.start..d.end], "closeseq");
}

#[test]
fn t2_a_complete_form_is_accepted() {
    for body in [
        "oswrite x to p",
        "osread x from p else stop",
        "osdelete p",
        "deleteseq p else stop",
        "openseq p to fv else stop",
        "openseq p append to fv else stop",
        "openseq p overwrite to fv else stop",
        "readseq line from fv else stop",
        "writeseq x to fv",
        "writeseqf x to fv",
        "writeblk x to fv",
        "closeseq fv",
        "weofseq fv",
        "close f",
        "write rec",
        "write rec to id",
        "write rec on f, id",
        "write rec to f, id",
        "writev x on f, id, 2",
        "delete f, id",
        "clearfile f",
        "transaction start",
        "transaction commit",
        "transaction abort",
        "select f",
        "select f to l",
        "sselect f",
        "selectv f to l",
        "readnext id else stop",
        "readnext id from l else stop",
        "readlist l else stop",
        "readlist l from 'name' else stop",
        "formlist l",
        "formlist l to 2",
        "formlistv l to m",
        "savelist 'a' else stop",
        "deletelist 'a'",
        "getlist 'a' else stop",
        "heading 'text'",
        "heading 'text', 2",
        "heading 'text' on 2",
        "heading on 2 'text'",
        "footing 'text'",
        "remove rec[2]",
        "remove y from rec setting d",
        "execute 'list orders'",
        "execute 'list orders' using x",
        "execute 'list orders' capturing out",
        "execute 'list orders' returning out silent",
        "hush on",
        "hush off",
        "hush 1",
        "set_status 1",
        "void x",
        "precision 4",
        "if x = 1 then print 'a'",
        "if x = 1 then print 'a' else print 'b'",
        "call hello(1)",
        "throw 'shop.oops'",
        "throw 'shop.oops', 'no stock'",
        "ins 'x' before rec<2>",
        "del rec<2>",
        "convert 'a' to 'b' in rec",
        "swap 'a' with 'b' in rec",
        "for i = 1 to 3\nnext i",
        "for i = 1 to 9 step 2\nnext i",
        "for each y in rec\nnext y",
        "for each k, v in rec\nnext k",
        "for each y in rec delimiter ','\nnext y",
        "loop\n   x = x + 1\n   while x < 3\nrepeat",
        "loop\n   x = x + 1\n   until x > 3\nrepeat",
    ] {
        accepted(body);
    }
}

#[test]
fn t3_on_for_to_is_b0148_with_a_fix() {
    for (body, name) in [("oswrite x on p", "OSWRITE"), ("writeseq x on fv", "WRITESEQ"), ("writeseqf x on fv", "WRITESEQF"), ("writeblk x on fv", "WRITEBLK")] {
        let d = only(body);
        assert_eq!(d.code, "B0148", "{}", body);
        let want = if name == "OSWRITE" { "OSWRITE takes TO, not ON: oswrite value to path".to_string() } else { format!("{} takes TO, not ON: {} value to f", name, name.to_lowercase()) };
        assert_eq!(d.message, want);
        let fix = d.fix.as_ref().expect("a fix");
        assert_eq!(fix.edits.len(), 1);
        let src = prog(body);
        assert_eq!(&src[fix.edits[0].start..fix.edits[0].end], "on");
        assert_eq!(fix.edits[0].replacement, "to");
    }
    // converted, the program is accepted
    let src = prog("oswrite x on p");
    let out = basic_check::convert::convert_source("t.bas", &src, &Options::default(), None);
    assert!(out.text.contains("oswrite x to p"), "{}", out.text);
}

#[test]
fn t7_if_alone_is_b0005() {
    let e = errs("x = 1\nif x = 1\nprint x\n");
    assert!(e.iter().any(|d| d.code == "B0005"), "{:?}", e.iter().map(|d| d.code).collect::<Vec<_>>());
}

#[test]
fn t11_while_and_until_outside_every_loop_are_refused() {
    refused_as("B0146", "while x < 3", "WHILE is only allowed inside a loop");
    refused_as("B0146", "until x < 3", "UNTIL is only allowed inside a loop");
    accepted("for i = 1 to 5\n   while i < 3\nnext i");
    accepted("for i = 1 to 5\n   until i > 2\nnext i");
    accepted("for each y in rec\n   while x = 1\nnext y");
}

#[test]
fn t12_while_and_until_take_no_on_error_and_the_clause_keyword_is_the_place() {
    for (v, w) in [("until", "UNTIL"), ("while", "WHILE")] {
        let body = format!("loop\n   x = x + 1\n   {} 1 on error print 'y'\nrepeat", v);
        let d = only(&body);
        assert_eq!(d.code, "B0147");
        assert_eq!(d.message, format!("{} takes no ON ERROR: use try ... catch", w));
        let src = prog(&body);
        assert_eq!(&src[d.start..d.end].to_lowercase(), "on");
        assert!(src[d.end..].trim_start().to_lowercase().starts_with("error"));
        assert_eq!(d.col as usize, format!("   {} 1 ", v).len() + 1);
    }
    // the keyword of the clause, not the `on` that is the statement's own
    let d = only("hush on on error print 'y'");
    assert_eq!(d.message, "HUSH takes no ON ERROR: use try ... catch");
    assert_eq!(d.col, 9);
    let src = prog("hush on on error print 'y'");
    assert_eq!(&src[d.start..d.end], "on");
    assert!(src[d.end..].trim_start().starts_with("error"));
}

#[test]
fn t12_clauses_a_row_does_not_take_are_refused_at_the_clause() {
    let d = only("select f then print 'a'");
    assert_eq!(d.message, "SELECT takes no THEN or ELSE");
    let src = prog("select f then print 'a'");
    assert_eq!(&src[d.start..d.end], "then");
    let d = only("closeseq fv on error print 'a'");
    assert_eq!(d.message, "CLOSESEQ takes no ON ERROR: use try ... catch");
    let src = prog("closeseq fv on error print 'a'");
    assert_eq!(&src[d.start..d.end].to_lowercase(), "on");
    let d = only("write rec else print 'a'");
    assert_eq!(d.message, "WRITE takes no THEN or ELSE");
    let d = only("print x on error print 'a'");
    assert_eq!(d.message, "PRINT takes no ON ERROR: use try ... catch");
    // a `yes` row runs its body
    // the one exception: UNLOCK's ON ERROR body is emitted
    accepted("unlock 1 on error print 'a'");
    accepted("oswrite x to p then print 'a' else print 'b'");
    accepted("osread y from p else print 'b'");
    // the statement used as a loop condition
    let d = only("loop\n   until formlist 'a' do\n   x = 2\nrepeat");
    assert_eq!(d.message, "FORMLIST cannot be a loop's condition");
    accepted("loop\n   while readseq line from fv do\n   x = 2\nrepeat");
}

#[test]
fn t13_the_words_never_name_the_forms_that_are_not_built() {
    for c in ["B0141", "B2012", "B0238"] {
        let info = basic_check::codes::lookup(c).expect(c);
        let text = format!("{} {}", info.title, info.explanation);
        assert!(!text.to_lowercase().contains("execute query") && !text.to_lowercase().contains("execute command"), "{}: {}", c, text);
    }
    // DF-32 (X5): B0147 keeps only "a statement is missing a part"; the two forms are B0159 / B0160 now
    let text = basic_check::codes::lookup("B0147").expect("B0147").explanation.to_lowercase();
    assert!(!text.contains("not built yet") && !text.contains("execute query"), "{}", text);
    let d = check_source("t.bas", "subroutine s(a as text) api\nexecute 'list ' : a\nreturn\nend\n", &Options::default());
    let m = d.iter().find(|d| d.code == "B0141").expect("B0141").message.to_lowercase();
    assert!(!m.contains("execute query") && !m.contains("execute command"), "{}", m);
    let d = check_source("t.bas", "x = 'a'\ngetlist 'n' to 3 else stop\n", &Options::default());
    if let Some(d) = d.iter().find(|d| d.code == "B0238") {
        assert!(!d.message.to_lowercase().contains("execute query"), "{}", d.message);
    }
}

#[test]
fn every_message_example_checks_clean() {
    // an example is the text after the colon of a row's words: `{v} ...`; it must itself be accepted by the shapes
    for row in basic_check::shapes::ROWS {
        if row.guard_only || row.custom {
            continue;
        }
        let verb = row.verbs[0];
        let w = basic_check::shapes::words(row, verb);
        let Some((_, ex)) = w.split_once(": ") else { continue };
        let body = format!("{}\n", ex);
        let all: Vec<String> = check_source("t.bas", &prog(&body), &Options::default())
            .into_iter()
            .filter(|d| d.severity == Severity::Error && matches!(d.code, "B0147" | "B0148" | "B0005" | "B0001"))
            .map(|d| format!("{} {}", d.code, d.message))
            .collect();
        // (an example may name a variable or a routine the program does not have; it must not be refused for its SHAPE)
        assert!(all.is_empty(), "the example of {:?} ({:?}) is refused: {:?}", verb, ex, all);
    }
}

#[test]
fn t6_describe_has_shapes_per_verb() {
    let j = basic_check::describe::describe_json().text();
    assert!(j.contains("\"shapes\""), "no shapes in describe");
    assert!(j.contains("\"keyword\":\"to\""), "{}", &j[..200.min(j.len())]);
}

// ---------------------------------------------------------------------------------------------------------------- T5

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// Every fenced block of a document that is BASIC or bare: (line of the fence, text).
fn blocks(path: &std::path::Path) -> Vec<(usize, String)> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut out = Vec::new();
    let mut open: Option<(usize, bool, String)> = None;
    for (i, line) in text.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("```") {
            match open.take() {
                Some((at, true, body)) => out.push((at, body)),
                Some(_) => {}
                None => {
                    let tag = rest.trim();
                    open = Some((i + 1, tag.is_empty() || tag.starts_with("wmv-basic") || tag == "basic", String::new()));
                }
            }
        } else if let Some((_, _, body)) = open.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

fn bad_codes(src: &str) -> Vec<String> {
    check_source("t.bas", src, &Options::default()).into_iter().filter(|d| matches!(d.code, "B0147" | "B0148")).map(|d| format!("{} {} (line {})", d.code, d.message, d.line)).collect()
}

#[test]
fn t5_no_new_b0147_on_the_documents_programs() {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for dir in ["docs", "docs/book"] {
        for e in std::fs::read_dir(root().join(dir)).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "md") {
                files.push(p);
            }
        }
    }
    files.sort();
    let mut bad = Vec::new();
    let mut seen = 0;
    for f in &files {
        for (at, body) in blocks(f) {
            seen += 1;
            let b = bad_codes(&body);
            if !b.is_empty() {
                bad.push(format!("{}:{}: {:?}", f.display(), at, b));
            }
        }
    }
    assert!(seen > 300, "only {} blocks read: the walk is broken", seen);
    assert!(bad.is_empty(), "documents with a refused statement:\n{}", bad.join("\n"));
}

#[test]
fn t5_no_new_b0147_on_the_books_example_programs() {
    let base = root().join("docs").join("book");
    let mut bad = Vec::new();
    let mut seen = 0;
    let mut stack = vec![base.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| matches!(x.to_str(), Some("bas" | "b" | "bp" | "basic"))) || p.parent().is_some_and(|q| q.file_name().is_some_and(|n| n == "BP" || n == "programs" || n == "tests")) {
                let Ok(src) = std::fs::read_to_string(&p) else { continue };
                seen += 1;
                let b = bad_codes(&src);
                if !b.is_empty() {
                    bad.push(format!("{}: {:?}", p.display(), b));
                }
            }
        }
    }
    assert!(seen > 5, "only {} programs read: the walk is broken", seen);
    assert!(bad.is_empty(), "example programs with a refused statement:\n{}", bad.join("\n"));
}

/// The string literals of a Rust source (plain and raw): the programs the tests embed.
fn literals(src: &str) -> Vec<String> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // a line comment
        if b[i] == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // a raw string r"..." / r#"..."#
        if b[i] == 'r' && (i == 0 || !(b[i - 1].is_alphanumeric() || b[i - 1] == '_')) {
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) == Some(&'"') {
                j += 1;
                let start = j;
                loop {
                    if j >= b.len() {
                        break;
                    }
                    if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                        break;
                    }
                    j += 1;
                }
                out.push(b[start..j.min(b.len())].iter().collect());
                i = j + 1 + hashes;
                continue;
            }
        }
        if b[i] == '"' {
            let mut j = i + 1;
            let mut s = String::new();
            while j < b.len() && b[j] != '"' {
                if b[j] == '\\' {
                    j += 1;
                    match b.get(j) {
                        Some('n') => s.push('\n'),
                        Some('t') => s.push('\t'),
                        Some('\n') => {
                            // a line continuation: the white space that starts the next line goes
                            while b.get(j + 1).is_some_and(|c| c.is_whitespace()) {
                                j += 1;
                            }
                        }
                        Some(c) => s.push(*c),
                        None => {}
                    }
                } else {
                    s.push(b[j]);
                }
                j += 1;
            }
            out.push(s);
            i = j + 1;
            continue;
        }
        // a char literal such as '"' must not open a string
        if b[i] == '\'' && b.get(i + 2) == Some(&'\'') {
            i += 3;
            continue;
        }
        i += 1;
    }
    out
}

#[test]
fn t5_no_new_b0147_on_the_test_sources_programs() {
    let mut bad = Vec::new();
    let mut seen = 0;
    for dir in ["basic-syntax/tests", "basic-check/tests", "basic-check/src"] {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(dir);
        let mut files: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs")).collect();
        files.sort();
        for f in files {
            // this file shows the refused forms on purpose, and the shapes table and the codes' own examples are tested by their own tests
            if f.file_name().is_some_and(|n| n == "df27.rs" || n == "shapes.rs" || n == "codes.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            for lit in literals(&text) {
                if !lit.contains('\n') && lit.split_whitespace().count() < 2 {
                    continue;
                }
                seen += 1;
                // Not programs that run, and refused rightly: samples that are only PARSED (a `close f on error`, a `for v = 1, 2, 3` that
                // gen.rs dropped, a `del c{'a'}`, an STOP with ON ERROR), prose that happens to parse, and format strings of messages
                const PARSE_ONLY: &[&str] = &[
                    "close f on error null",
                    "for v = 1, 2, 3",
                    "read v from f, id then crt 'yes'",
                    "c = collection()\nc{'a'} = 1\nc{'a/b'}",
                    "select first, then remove",
                    "write //",
                    "call {}",
                ];
                if PARSE_ONLY.iter().any(|p| lit.starts_with(p)) {
                    continue;
                }
                let b = bad_codes(&lit);
                if !b.is_empty() {
                    bad.push(format!("{}: {:?} in {:?}", f.display(), b, lit.chars().take(80).collect::<String>()));
                }
            }
        }
    }
    assert!(seen > 500, "only {} literals read: the walk is broken", seen);
    assert!(bad.is_empty(), "test sources with a refused statement:\n{}", bad.join("\n"));
}

#[test]
fn t5_no_new_b0147_on_the_reference_examples_and_signatures() {
    let mut bad = Vec::new();
    for e in basic_check::reference::STATEMENTS.iter().chain(basic_check::reference::FUNCTIONS.iter()) {
        let b = bad_codes(e.example);
        if !b.is_empty() {
            bad.push(format!("{}: example {:?}", e.name, b));
        }
        let b = bad_codes(e.signature);
        if !b.is_empty() {
            bad.push(format!("{}: signature {:?}", e.name, b));
        }
    }
    assert!(bad.is_empty(), "reference entries with a refused statement:\n{}", bad.join("\n"));
}
