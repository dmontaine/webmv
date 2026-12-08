// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 2 part B (30 Nov 2026): the refusals of the old forms of reading, writing and locking, of the old date and test
//! functions and of `$legacy_forms` (names rows 90-94, 104, 111, 116, 120).  Each is a compile error on its line that names the
//! form the language has now, with a fix where the rewrite is mechanical.  `wmv basic convert` applies the fixes (a fix of one
//! pass makes the next possible: the `open` is dropped and the file variable renamed first, then each `read x from f, id` is
//! written as `x = read(f, id)`).
//!
//! * `B0258` an old file statement: `open`, `read x from f, id`, `delete f, id else ...`, `write ... on error ...`.
//! * `B0259` `exists(f, id)` (it is `has(f, id)`).
//! * `B0260` a lock or an old transaction form: `begin transaction`, `commit`, `readu`, `readl`, `writeu`, `release`, `locked`.
//! * `B0261` `date_add`, `date_diff`, `date_format`.
//! * `B0262` `is_empty(x)`, `is_invalid(x)`.
//! * `B0263` `$legacy_forms`.

use crate::analysis::Analysis;
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::removed::{operand, removed_diag};
use crate::SourceInfo;
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::walk::{walk_all_exprs, walk_expr, walk_stmts};
use basic_syntax::*;
use std::collections::{BTreeMap, BTreeSet};

pub const FILE_CODE: &str = "B0258";
pub const EXISTS_CODE: &str = "B0259";
pub const LOCK_CODE: &str = "B0260";
pub const DATE_CODE: &str = "B0261";
pub const IS_CODE: &str = "B0262";
pub const LEGACY_CODE: &str = "B0263";

const OPEN_MESSAGE: &str = "OPEN is removed: a file is named where it is used (`x = read(orders, id)`, `write x to orders, id`, `delete orders, id`); `wmv basic convert` drops it";

/// The codes this file makes (the converter's batch).
pub const CODES: &[&str] = &[FILE_CODE, EXISTS_CODE, LOCK_CODE, DATE_CODE, IS_CODE, LEGACY_CODE];

fn slice(src: &str, sp: Span) -> &str {
    src.get(sp.start..sp.end).unwrap_or("")
}

fn etext<'a>(src: &'a str, e: &Expr) -> &'a str {
    slice(src, e.span())
}

fn line_start(src: &str, pos: usize) -> usize {
    src.get(..pos.min(src.len())).and_then(|h| h.rfind('\n')).map(|i| i + 1).unwrap_or(0)
}

/// The end of the line holding `pos`, after its newline when it has one.
fn line_end_incl(src: &str, pos: usize) -> usize {
    match src.get(pos.min(src.len())..).and_then(|t| t.find('\n')) {
        Some(i) => pos + i + 1,
        None => src.len(),
    }
}

fn indent_of(src: &str, pos: usize) -> String {
    let ls = line_start(src, pos);
    src.get(ls..).unwrap_or("").chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// The span is the only thing on its line(s).
fn alone(src: &str, sp: Span) -> bool {
    let ls = line_start(src, sp.start);
    let le = line_end_incl(src, sp.end);
    src.get(ls..sp.start).is_some_and(|h| h.trim().is_empty()) && src.get(sp.end..le).is_some_and(|t| t.trim().is_empty())
}

/// An edit that removes the line(s) of a statement that stands alone.
fn delete_line(src: &str, sp: Span) -> Edit {
    Edit { start: line_start(src, sp.start), end: line_end_incl(src, sp.end), replacement: String::new() }
}

/// Which item of a file statement is the file.
pub(crate) fn slot(verb: &str, items: &[Item]) -> Option<usize> {
    let after = |kw: &str| items.iter().position(|i| matches!(i, Item::Kw(k) if k == kw)).map(|p| p + 1).filter(|p| matches!(items.get(*p), Some(Item::Expr(_))));
    match verb {
        "read" | "readv" | "readl" | "readu" | "readvl" | "readvu" | "matread" | "matreadl" | "matreadu" => after("from"),
        "write" | "writeu" | "writev" | "writevu" | "matwrite" | "matwriteu" => after("to").or_else(|| after("on")),
        "delete" | "deleteu" | "close" | "clearfile" | "select" | "sselect" | "selectv" | "filelock" | "fileunlock" | "recordlockl" | "recordlocku" | "release" => {
            items.iter().position(|i| matches!(i, Item::Expr(_)))
        }
        _ => None,
    }
}

/// A file name that is one word (letters, digits, `_`; not starting with a digit).
fn plain_name(n: &str) -> bool {
    n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The file of a file statement written without a variable: a bare name, or `catalog{'name'}`.
fn named_file<'e>(a: &Analysis, e: Option<&'e Expr>) -> Option<&'e Expr> {
    match e? {
        x @ Expr::Name(n, _) if is_bare(a, n) => Some(x),
        x @ Expr::Coll(b, args, _) if args.len() == 1 && matches!(&**b, Expr::Name(c, _) if c == "catalog") => Some(x),
        _ => None,
    }
}

fn item_expr(items: &[Item], i: usize) -> Option<&Expr> {
    match items.get(i) {
        Some(Item::Expr(e)) => Some(e),
        _ => None,
    }
}

/// The record key of a statement whose file is at item `s` (`f, id`).
fn key_of(items: &[Item], s: usize) -> Option<&Expr> {
    match (items.get(s + 1), items.get(s + 2)) {
        (Some(Item::Comma), Some(Item::Expr(e))) => Some(e),
        _ => None,
    }
}

/// An expression that can be written twice (the `has` and the `read`) with the same value.
fn repeatable(e: &Expr) -> bool {
    const IMPURE: &[&str] = &["rnd", "execute", "readnext", "getlist", "formlist", "sleep", "sendmail", "status", "recordlocked", "caught", "system", "set.status", "iconv", "input", "keyin", "date", "time", "today", "now"];
    let mut ok = true;
    walk_expr(e, &mut |x| match x {
        Expr::Call(n, _, _) if !tables::FUNCTIONS.contains(&n.as_str()) || IMPURE.contains(&n.as_str()) => ok = false,
        Expr::Member(..) | Expr::Arrow(..) | Expr::Over { .. } | Expr::Mat(..) => ok = false,
        _ => {}
    });
    ok
}

fn exits(stmts: &[Stmt]) -> bool {
    matches!(stmts.last().map(|s| &s.kind), Some(StmtKind::Generic { verb, clauses, .. }) if clauses.is_empty() && matches!(verb.as_str(), "stop" | "abort" | "return" | "throw" | "exit" | "continue" | "goto" | "quit"))
}

fn is_null(s: &Stmt) -> bool {
    matches!(&s.kind, StmtKind::Generic { verb, items, clauses } if verb == "null" && items.is_empty() && clauses.is_empty())
}

/// A body written at `ind`, one string per line (a `null` is dropped).
fn body_lines(src: &str, stmts: &[Stmt], ind: &str) -> Vec<String> {
    body_lines_with(src, stmts, ind, false)
}

/// `body_lines`; with `block_last` a last one-line `if` is written as a block, because an `else` line follows the body (the converter's
/// output never holds an `else` on its own line right after a one-line statement).
fn body_lines_with(src: &str, stmts: &[Stmt], ind: &str, block_last: bool) -> Vec<String> {
    let mut out = Vec::new();
    let last = stmts.iter().rposition(|s| !is_null(s) && !matches!(s.kind, StmtKind::Comment { .. }));
    for (at, s) in stmts.iter().enumerate() {
        if is_null(s) {
            continue;
        }
        let blocked = if block_last && Some(at) == last { crate::safedrop::block_form(src, s) } else { None };
        let t = match &blocked {
            Some(b) => b.as_str(),
            None => slice(src, s.span),
        };
        let orig = indent_of(src, s.span.start);
        let mut first = true;
        for l in t.split('\n') {
            if first {
                out.push(format!("{}{}", ind, l));
                first = false;
            } else if let Some(rest) = l.strip_prefix(orig.as_str()) {
                out.push(format!("{}{}", ind, rest));
            } else if l.trim().is_empty() {
                out.push(String::new());
            } else {
                out.push(format!("{}{}", ind, l.trim_start()));
            }
        }
    }
    out
}

fn clause<'a>(clauses: &'a [Clause], k: ClauseKind) -> Option<&'a Clause> {
    clauses.iter().find(|c| c.kind == k)
}

fn fix_of(desc: &str, edits: Vec<Edit>) -> Fix {
    Fix { description: desc.to_string(), edits: edits.into() }
}

/// A body that only reports or leaves (what an `open ... else` held): nothing here says the file is optional.
fn leaves_only(stmts: &[Stmt]) -> bool {
    stmts.iter().all(|s| matches!(&s.kind, StmtKind::Generic { verb, clauses, .. } if clauses.is_empty() && matches!(verb.as_str(), "null" | "stop" | "abort" | "return" | "throw" | "print" | "crt" | "display")) || matches!(s.kind, StmtKind::Comment { .. }))
}

struct OpenSite {
    stmt: Span,
    var: String,
    var_start: usize,
    name: Option<String>,
    body_ok: bool,
    readonly_kw: bool,
}

pub fn check(info: &SourceInfo, parsed: &Parsed, a: &Analysis) -> Vec<Diagnostic> {
    let file = info.file;
    let src = info.src;
    let program = &parsed.program;
    let mut out: Vec<Diagnostic> = Vec::new();

    // ---- every name's places, the `open` statements and the places a file variable may stand
    let mut occ: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Name(n, sp) = e {
            occ.entry(n.clone()).or_default().insert(sp.start);
        }
    });
    let mut slots: BTreeSet<usize> = BTreeSet::new();
    let mut opens: Vec<OpenSite> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        let StmtKind::Generic { verb, items, clauses } = &s.kind else { return };
        if let Some(i) = slot(verb, items) {
            if let Some(Expr::Name(_, sp)) = item_expr(items, i) {
                slots.insert(sp.start);
            }
        }
        if verb == "open" {
            let to = items.iter().position(|i| matches!(i, Item::Kw(k) if k == "to"));
            let (name, var) = match to {
                Some(t) => {
                    let before: Vec<&Expr> = items[..t].iter().filter_map(|i| if let Item::Expr(e) = i { Some(e) } else { None }).collect();
                    let name = match before.as_slice() {
                        [Expr::Str(n, _, _)] if !n.is_empty() && !n.chars().any(|c| c.is_whitespace() || c == '\'' || c == '"' || c == '{' || c == '}') => Some(n.clone()),
                        _ => None,
                    };
                    let var = match item_expr(items, t + 1) {
                        Some(Expr::Name(v, sp)) => Some((v.clone(), sp.start)),
                        _ => None,
                    };
                    (name, var)
                }
                None => (None, None),
            };
            let Some((var, var_start)) = var else {
                // DF-27 (C17): every form of OPEN is old, with or without a file variable (`open 'orders' else stop` is not dropped silently)
                let vsp = Span { end: s.span.start + 4, ..s.span };
                let why = "this OPEN names no file variable: the file is named where it is read or written".to_string();
                if parsed.errors.iter().any(|e| e.span.start == s.span.start) {
                    return;
                }
                out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, OPEN_MESSAGE.to_string(), "", vec![], Some(why)));
                return;
            };
            let then_ok = clause(clauses, ClauseKind::Then).is_none_or(|c| c.body.iter().all(is_null));
            let else_ok = clause(clauses, ClauseKind::Else).is_none_or(|c| leaves_only(&c.body));
            let other = clauses.iter().any(|c| !matches!(c.kind, ClauseKind::Then | ClauseKind::Else));
            let readonly_kw = items.iter().any(|i| matches!(i, Item::Kw(k) if k != "to" && k != "readonly" && k != "non.transactional" && k != "sync"));
            opens.push(OpenSite { stmt: s.span, var, var_start, name, body_ok: then_ok && else_ok && !other, readonly_kw });
        }
    });
    // `exists(f, id)` and `has(f, id)` name their file in the first argument
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Call(n, args, _) = e {
            if matches!(n.as_str(), "exists" | "has") {
                if let Some(Expr::Name(_, sp)) = args.first() {
                    slots.insert(sp.start);
                }
            }
        }
    });
    let mut open_count: BTreeMap<&str, usize> = BTreeMap::new();
    for o in &opens {
        *open_count.entry(o.var.as_str()).or_default() += 1;
    }

    // ---- `open`: the statement is dropped and the file variable is the file's name where it stands
    // (what the converter may rewrite: the variable's every other place is a file place)
    let mut dropped: BTreeMap<usize, String> = BTreeMap::new();
    for o in &opens {
        let sp = o.stmt;
        let why: Option<String> = (|| {
            let Some(name) = &o.name else { return Some("this OPEN does not name one file by a literal (a dictionary, or a name worked out): name the file where it is read".to_string()) };
            if !o.body_ok || o.readonly_kw {
                return Some("the THEN or ELSE of this OPEN does more than report or stop: the file is simply named where it is used, and an unknown file stops the run with `file.unknown`; wrap the use in `try` to handle it".to_string());
            }
            if open_count.get(o.var.as_str()).copied().unwrap_or(0) != 1 || a.params.contains(&o.var) {
                return Some(format!("the file variable {} is opened more than once", o.var.to_uppercase()));
            }
            let places = occ.get(&o.var).cloned().unwrap_or_default();
            if let Some(bad) = places.iter().find(|p| **p != o.var_start && !slots.contains(*p)) {
                let at = src.get(*bad..).unwrap_or("");
                let shown: String = at.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
                return Some(format!("the file variable {} is used as a value ({}): the file is named where it is read or written, so use the name {} there", o.var.to_uppercase(), shown, name));
            }
            if plain_name(name) && !o.var.eq_ignore_ascii_case(name) && occ.contains_key(&name.to_ascii_lowercase()) {
                return Some(format!("the program has a variable called {} already, and the file {} is named like it", name.to_uppercase(), name));
            }
            if !alone(src, sp) {
                return Some("the OPEN shares its line with other statements".to_string());
            }
            None
        })();
        let msg = OPEN_MESSAGE.to_string();
        let vsp = Span { end: sp.start + 4, ..sp };
        match (why, &o.name) {
            (None, Some(name)) => {
                let mut edits = vec![delete_line(src, sp)];
                // (a name that is not a plain word - `$savedlists` - is written the way a computed file is: `catalog{'$savedlists'}`)
                let written = if plain_name(name) { name.clone() } else { format!("catalog{{'{}'}}", name) };
                if !plain_name(name) || !o.var.eq_ignore_ascii_case(name) {
                    for p in occ.get(&o.var).into_iter().flatten().filter(|p| **p != o.var_start) {
                        edits.push(Edit { start: *p, end: *p + o.var.len(), replacement: written.clone() });
                    }
                }
                dropped.insert(sp.start, name.clone());
                out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "drop the OPEN; the file is named where it is used", edits, None));
            }
            (why, _) => out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "", vec![], why)),
        }
    }

    // ---- the lock pairs and the old transaction blocks (their fixes are shared by every statement they touch)
    let mut shared: BTreeMap<usize, Fix> = BTreeMap::new();
    let mut shared_why: BTreeMap<usize, String> = BTreeMap::new();
    lock_pairs(src, a, &program.body, &mut shared, &mut shared_why);
    walk_stmts(&program.body, &mut |s| {
        let StmtKind::Block { verb, body, .. } = &s.kind else { return };
        if verb != "begin transaction" {
            return;
        }
        let mut commits: Vec<&Stmt> = Vec::new();
        let mut nested = false;
        walk_stmts(body, &mut |x| match &x.kind {
            StmtKind::Generic { verb, .. } if verb == "commit" => commits.push(x),
            StmtKind::Block { verb, .. } if verb == "begin transaction" => nested = true,
            _ => {}
        });
        let low = src.get(s.span.start..).unwrap_or("").to_ascii_lowercase();
        let hdr = low.find("transaction").map(|p| s.span.start + p + "transaction".len());
        let last_commit = body.last().filter(|l| matches!(&l.kind, StmtKind::Generic { verb, items, clauses } if verb == "commit" && items.is_empty() && clauses.is_empty()));
        let why = if nested {
            Some("a BEGIN TRANSACTION inside another: a nested `transaction` joins the outer one, write it by hand".to_string())
        } else if commits.is_empty() {
            Some("this block ends without a COMMIT, so it rolled back (and said so): `transaction` commits at its end; write `rollback` where the work should be undone".to_string())
        } else if commits.len() != 1 || last_commit.is_none() {
            Some("a COMMIT that is not the last statement of the block: `transaction` commits where it ends, so the statements after the COMMIT, or the paths that skip it, need a person".to_string())
        } else if !last_commit.is_some_and(|c| alone(src, c.span)) || hdr.is_none() {
            Some("the COMMIT shares its line with another statement".to_string())
        } else {
            None
        };
        if why.is_none() {
            if let (Some(h), Some(c)) = (hdr, last_commit) {
                // (a block with no closer of its own - `begin transaction` ... `commit` alone - gets its `end transaction` where the COMMIT was)
                let closed = src.get(c.span.end..s.span.end).is_some_and(|t| t.to_ascii_lowercase().contains("end"));
                let tail = if closed { delete_line(src, c.span) } else { Edit { start: c.span.start, end: c.span.end, replacement: "end transaction".to_string() } };
                let f = fix_of("write `transaction`; its end commits", vec![Edit { start: s.span.start, end: h, replacement: "transaction".into() }, tail]);
                shared.insert(s.span.start, f.clone());
                shared.insert(c.span.start, f);
            }
        } else if let Some(w) = why {
            shared_why.insert(s.span.start, w.clone());
            for c in &commits {
                shared_why.insert(c.span.start, w.clone());
            }
        }
    });

    // ---- the statements
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Block { verb, .. } if verb == "begin transaction" => {
            let vsp = Span { end: s.span.start + "begin transaction".len().min(s.span.end - s.span.start), ..s.span };
            let msg = "BEGIN TRANSACTION is removed: write `transaction` ... `end transaction` (the end commits, `rollback` undoes it, a conflict raises `record.conflict`); `wmv basic convert` rewrites it".to_string();
            out.push(shared_diag(file, vsp, msg, shared.get(&s.span.start), shared_why.get(&s.span.start)));
        }
        StmtKind::Generic { verb, items, clauses } => {
            let vsp = Span { end: s.span.start + verb.len(), ..s.span };
            let verb = verb.as_str();
            let lock_msg = |what: &str| format!("{} is removed: a lock is a `transaction` ... `end transaction` block now (the work inside it is one unit and a change by someone else raises `record.conflict`); `wmv basic convert` rewrites the READU ... WRITE pair", what.to_uppercase());
            match verb {
                "commit" => {
                    let msg = "COMMIT is removed: the end of `transaction` ... `end transaction` commits; `wmv basic convert` writes the block".to_string();
                    out.push(shared_diag(file, vsp, msg, shared.get(&s.span.start), shared_why.get(&s.span.start)));
                }
                "readu" | "readl" | "readvu" | "readvl" | "matreadu" | "matreadl" | "writeu" | "writevu" | "matwriteu" | "deleteu" | "release" | "recordlockl" | "recordlocku" | "filelock" | "fileunlock" => {
                    if verb.starts_with("matread") || verb.starts_with("matwrite") {
                        return;
                    }
                    let mut d = shared_diag(file, vsp, lock_msg(verb), shared.get(&s.span.start), shared_why.get(&s.span.start));
                    if d.fix.is_none() && d.fix_declined.is_none() {
                        d.fix_declined = Some("a lock held over other work needs a person: put the work that must not be interrupted inside `transaction` ... `end transaction`".to_string());
                    }
                    out.push(d);
                }
                "read" | "readv" => {
                    if let Some(l) = clause(clauses, ClauseKind::Locked) {
                        let _ = l;
                        out.push(removed_diag(
                            file,
                            vsp,
                            LOCK_CODE,
                            Severity::Error,
                            "a LOCKED clause is removed: a record is read without a lock, and the work that must not be interrupted goes in `transaction` ... `end transaction`".into(),
                            "",
                            vec![],
                            Some("the LOCKED clause names a lock held by someone else, which `transaction` does not wait on: it needs a person".into()),
                        ));
                        return;
                    }
                    let Some(fs) = slot(verb, items) else {
                        // DF-27 (C17): READ and READV are old in every form, with or without FROM (`read r else stop`, `read r on f, id`)
                        let why = "this READ has no FROM with a file and an id: write `x = read(file, id)`".to_string();
                        if parsed.errors.iter().any(|e| e.span.start == s.span.start) {
                            return;
                        }
                        out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, "READ x FROM f, id is removed: write `x = read(f, id)`; `wmv basic convert` rewrites it".to_string(), "", vec![], Some(why)));
                        return;
                    };
                    let msg = if clauses.is_empty() {
                        "READ x FROM f, id is removed: write `x = read(f, id)`; `wmv basic convert` rewrites it".to_string()
                    } else {
                        "READ x FROM f, id THEN ... ELSE ... is removed: write `x = read(f, id)`, behind `if has(f, id) then` (or in a `try` that catches `record.missing`); `wmv basic convert` rewrites it".to_string()
                    };
                    match read_fix(src, a, s, verb, items, clauses, fs) {
                        Ok(edits) => out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "write `x = read(file, id)` with `has` where the record may be missing", edits, None)),
                        Err(why) => out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "", vec![], Some(why))),
                    }
                }
                "delete" if clause(clauses, ClauseKind::Else).is_some() || clause(clauses, ClauseKind::Then).is_some() => {
                    let msg = "DELETE f, id ELSE ... is removed: a record that is not there stops the run with `record.missing`; write the delete in a `try` and handle it in `catch 'record.missing'` (or test `has(f, id)` first); `wmv basic convert` rewrites it".to_string();
                    match delete_fix(src, a, s, items, clauses) {
                        Ok(edits) => out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "write the delete in a `try` with `catch 'record.missing'`", edits, None)),
                        Err(why) => out.push(removed_diag(file, vsp, FILE_CODE, Severity::Error, msg, "", vec![], Some(why))),
                    }
                }
                "write" | "writev" | "matwrite" if clause(clauses, ClauseKind::OnError).is_some() => {
                    out.push(removed_diag(
                        file,
                        vsp,
                        FILE_CODE,
                        Severity::Error,
                        "WRITE ... ON ERROR is removed: write the WRITE in a `try` and handle the error in `catch` (`catch 'record.invalid' as err`, `catch as err`)".into(),
                        "",
                        vec![],
                        Some("which errors the ON ERROR clause meant is for a person to say: name them in the `catch`".into()),
                    ));
                }
                _ => {
                    if clause(clauses, ClauseKind::Locked).is_some() {
                        out.push(removed_diag(
                            file,
                            vsp,
                            LOCK_CODE,
                            Severity::Error,
                            "a LOCKED clause is removed: put the work that must not be interrupted in `transaction` ... `end transaction`".into(),
                            "",
                            vec![],
                            Some("needs a person".into()),
                        ));
                    }
                }
            }
        }
        StmtKind::Directive { name, .. } if name.replace('_', ".") == "legacy.forms" => {
            let msg = "$LEGACY_FORMS is removed: the stored forms are the forms a program sees (a date is a date, a number is a number, a day number is `days_between`); `wmv basic convert` drops the line and lists the day-number and scaled-integer arithmetic to check".to_string();
            if alone(src, s.span) {
                out.push(removed_diag(file, s.span, LEGACY_CODE, Severity::Error, msg, "drop the line", vec![delete_line(src, s.span)], None));
            } else {
                out.push(removed_diag(file, s.span, LEGACY_CODE, Severity::Error, msg, "", vec![], Some("the directive shares its line".into())));
            }
        }
        _ => {}
    });

    // ---- functions: exists, date_add / date_diff / date_format, is_empty / is_invalid
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    walk_all_exprs(&program.body, &mut |_, e| {
        let Expr::Call(name, args, sp) = e else { return };
        if !seen.insert(sp.start) {
            return;
        }
        let raw_len = src.get(sp.start..sp.end).and_then(|t| t.find('(')).unwrap_or(name.len());
        let whole = |t: String| vec![Edit { start: sp.start, end: sp.end, replacement: t }];
        let rename = |to: &str| vec![Edit { start: sp.start, end: sp.start + raw_len, replacement: to.to_string() }];
        match (name.as_str(), args.len()) {
            ("exists", 2) => {
                let msg = "EXISTS() is removed: write has(file, id), true when the record is there; `wmv basic convert` rewrites it".to_string();
                out.push(removed_diag(file, *sp, EXISTS_CODE, Severity::Error, msg, "write has", rename("has"), None));
            }
            ("date.add", 2 | 3) => {
                let msg = "DATE_ADD() is removed: write add_days(date, n) (or add_months(date, n)); `wmv basic convert` rewrites it".to_string();
                let d = etext(src, &args[0]);
                let n = etext(src, &args[1]);
                let unit = args.get(2).map(|u| match u {
                    Expr::Str(s, _, _) => s.to_ascii_uppercase(),
                    _ => "?".to_string(),
                });
                match unit.as_deref() {
                    None | Some("D") => out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "write add_days", whole(format!("add_days({}, {})", d, n)), None)),
                    Some("M") => out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "write add_months", whole(format!("add_months({}, {})", d, n)), None)),
                    Some("Y") => out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "write add_months", whole(format!("add_months({}, {} * 12)", d, operand(src, &args[1]))), None)),
                    Some(_) => out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "", vec![], Some("the unit is not a literal 'D', 'M' or 'Y': choose add_days or add_months by hand".into()))),
                }
            }
            ("date.diff", 2) => {
                let msg = "DATE_DIFF() is removed: write days_between(a, b); `wmv basic convert` rewrites it".to_string();
                out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "write days_between", rename("days_between"), None));
            }
            ("date.format", 2) => {
                let msg = "DATE_FORMAT() is removed: write format(date, 'yyyy-mm-dd') (a named format or a pattern); `wmv basic convert` rewrites it".to_string();
                out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "write format", rename("format"), None));
            }
            ("date.add" | "date.diff" | "date.format", _) => {
                let msg = "DATE_ADD / DATE_DIFF / DATE_FORMAT are removed: write add_days, add_months, days_between and format".to_string();
                out.push(removed_diag(file, *sp, DATE_CODE, Severity::Error, msg, "", vec![], Some("the arguments are not the usual ones: write it by hand".into())));
            }
            ("is.empty", 1) => {
                let msg = "IS_EMPTY(x) is removed: write `x is empty`; `wmv basic convert` rewrites it".to_string();
                out.push(removed_diag(file, *sp, IS_CODE, Severity::Error, msg, "write `x is empty`", whole(format!("({} is empty)", operand(src, &args[0]))), None));
            }
            ("is.invalid", 1) => {
                let msg = "IS_INVALID(x) is removed: write `x is invalid`; `wmv basic convert` rewrites it".to_string();
                out.push(removed_diag(file, *sp, IS_CODE, Severity::Error, msg, "write `x is invalid`", whole(format!("({} is invalid)", operand(src, &args[0]))), None));
            }
            _ => {}
        }
    });
    out
}

fn shared_diag(file: &str, span: Span, msg: String, fix: Option<&Fix>, why: Option<&String>) -> Diagnostic {
    let mut d = mk(file, span, LOCK_CODE, Severity::Error, msg);
    d.fix = fix.cloned();
    if d.fix.is_none() {
        d.fix_declined = why.cloned();
    }
    d
}

/// `read x from f, id [then ...] [else ...]` as `x = read(f, id)`, behind `has` when the record may be missing.
fn read_fix(src: &str, a: &Analysis, s: &Stmt, verb: &str, items: &[Item], clauses: &[Clause], fs: usize) -> Result<Vec<Edit>, String> {
    let Some(fe) = named_file(a, item_expr(items, fs)) else {
        return Err(match item_expr(items, fs) {
            Some(Expr::Name(f, _)) => format!("{} holds the file by a variable: this READ is written once its OPEN is gone (the OPEN's own report says what keeps it)", f.to_uppercase()),
            _ => "the file is not a name: write `x = read(file, id)` by hand".to_string(),
        });
    };
    let file = etext(src, fe).to_string();
    let Some(key) = key_of(items, fs) else { return Err("the READ has no record id".into()) };
    if !repeatable(key) {
        return Err("the record id is worked out by a call: write the `has` test and the `read` by hand".into());
    }
    let Some(Item::Expr(target @ Expr::Name(..))) = items.first() else { return Err("the READ does not fill a plain variable".into()) };
    if !alone(src, s.span) {
        return Err("the READ shares its line with other statements".into());
    }
    let x = etext(src, target);
    let id = etext(src, key);
    let field = if verb == "readv" {
        match items.get(fs + 3).zip(items.get(fs + 4)) {
            Some((Item::Comma, Item::Expr(n))) => format!("<{}>", etext(src, n)),
            _ => return Err("the READV has no field number".into()),
        }
    } else {
        String::new()
    };
    let ind = indent_of(src, s.span.start);
    let inner = format!("{}   ", ind);
    let then_c = clause(clauses, ClauseKind::Then);
    let else_c = clause(clauses, ClauseKind::Else);
    // the `else` is written on a line of its own after the THEN body: a last statement that can take an ELSE (a `write`, a `delete`, an
    // `execute` ...) could be read as holding it (convert-safety CS6: declined, and said)
    if let (Some(t), Some(_)) = (then_c, else_c) {
        if let Some(Stmt { kind: StmtKind::Generic { verb, .. }, .. }) = t.body.iter().rev().find(|x| !is_null(x) && !matches!(x.kind, StmtKind::Comment { .. })) {
            if verb != "if" && tables::verb(verb).is_some_and(|v| v.takes_clauses()) {
                return Err(format!("the last statement of the THEN branch is {}, which can take the ELSE written after it of its own: a person decides how the two parts are written", verb.to_uppercase()));
            }
        }
    }
    let then_body = then_c.map(|c| body_lines_with(src, &c.body, &inner, else_c.is_some())).unwrap_or_default();
    let else_body = else_c.map(|c| body_lines(src, &c.body, &inner)).unwrap_or_default();
    let get = format!("{} = read({}, {}){}", x, file, id, field);
    let mut lines: Vec<String> = Vec::new();
    if then_body.is_empty() && else_c.is_some_and(|c| exits(&c.body)) {
        lines.push(format!("if not has({}, {}) then", file, id));
        lines.extend(else_body);
        lines.push(format!("{}end if", ind));
        lines.push(format!("{}{}", ind, get));
    } else {
        if else_c.is_none() {
            lines.push(format!("{} = ''", x));
            lines.push(format!("{}if has({}, {}) then", ind, file, id));
        } else {
            lines.push(format!("if has({}, {}) then", file, id));
        }
        lines.push(format!("{}{}", inner, get));
        lines.extend(then_body);
        if else_c.is_some() {
            lines.push(format!("{}else", ind));
            // (the `x = ''` that says the record is not there is not written when the branch gives x its own value first)
            let own_first = else_c.is_some_and(|c| match c.body.first().map(|f| &f.kind) {
                Some(StmtKind::Assign { target: Expr::Name(n, _), op, value }) if op == "=" && matches!(target, Expr::Name(t, _) if t == n) => {
                    let mut reads = false;
                    walk_expr(value, &mut |e| {
                        if matches!(e, Expr::Name(m, _) if m == n) {
                            reads = true;
                        }
                    });
                    !reads
                }
                _ => false,
            });
            if !own_first {
                lines.push(format!("{}{} = ''", inner, x));
            }
            lines.extend(else_body);
        }
        lines.push(format!("{}end if", ind));
    }
    Ok(vec![Edit { start: s.span.start, end: s.span.end, replacement: lines.join("\n") }])
}

/// `delete f, id else ...` in a `try` that catches `record.missing`.
fn delete_fix(src: &str, a: &Analysis, s: &Stmt, items: &[Item], clauses: &[Clause]) -> Result<Vec<Edit>, String> {
    let Some(fs) = slot("delete", items) else { return Err("the DELETE names no file".into()) };
    let Some(fe) = named_file(a, item_expr(items, fs)) else {
        return Err(match item_expr(items, fs) {
            Some(Expr::Name(f, _)) => format!("{} holds the file by a variable: this DELETE is written once its OPEN is gone (the OPEN's own report says what keeps it)", f.to_uppercase()),
            _ => "the file is not a name".to_string(),
        });
    };
    let Some(key) = key_of(items, fs) else { return Err("the DELETE has no record id".into()) };
    if clause(clauses, ClauseKind::Then).is_some_and(|c| !c.body.iter().all(is_null)) {
        return Err("the THEN of the DELETE does more than nothing: write it by hand".into());
    }
    if !alone(src, s.span) {
        return Err("the DELETE shares its line with other statements".into());
    }
    let ind = indent_of(src, s.span.start);
    let inner = format!("{}   ", ind);
    let mut body = clause(clauses, ClauseKind::Else).map(|c| body_lines(src, &c.body, &inner)).unwrap_or_default();
    if body.is_empty() {
        body.push(format!("{}null", inner));
    }
    let mut lines = vec!["try".to_string(), format!("{}delete {}, {}", inner, etext(src, fe), etext(src, key)), format!("{}catch 'record.missing'", ind)];
    lines.extend(body);
    lines.push(format!("{}end try", ind));
    Ok(vec![Edit { start: s.span.start, end: s.span.end, replacement: lines.join("\n") }])
}

/// A file named where it is used: a name the program never gives a value.
pub fn is_bare(a: &Analysis, n: &str) -> bool {
    !a.assigned.contains_key(n) && !a.declared.contains(n) && !a.equates.contains_key(n) && !a.matrices.contains(n) && !a.params.contains(n)
}

/// `readu x from f, id` ... `write x to f, id` with no input between: the pair (and the statements between) becomes a `transaction`.
fn lock_pairs(src: &str, a: &Analysis, stmts: &[Stmt], fixes: &mut BTreeMap<usize, Fix>, why: &mut BTreeMap<usize, String>) {
    for (i, s) in stmts.iter().enumerate() {
        for b in basic_syntax::walk::child_blocks(s) {
            lock_pairs(src, a, b, fixes, why);
        }
        let StmtKind::Generic { verb, items, clauses } = &s.kind else { continue };
        if !matches!(verb.as_str(), "readu" | "readl") {
            continue;
        }
        let no = |why: &mut BTreeMap<usize, String>, t: &str| {
            why.insert(s.span.start, t.to_string());
        };
        if clause(clauses, ClauseKind::Locked).is_some() {
            no(why, "the LOCKED clause names a lock held by someone else, which `transaction` does not wait on: it needs a person");
            continue;
        }
        let Some(fs) = slot(verb, items) else { continue };
        let (Some(Expr::Name(f, _)), Some(key)) = (item_expr(items, fs), key_of(items, fs)) else {
            no(why, "the file or the id of this READU is not plain: it needs a person");
            continue;
        };
        if !alone(src, s.span) {
            no(why, "the READU shares its line with other statements");
            continue;
        }
        let key_text = etext(src, key).to_string();
        let same = |x: &Stmt| -> bool {
            let StmtKind::Generic { verb: v, items: it, .. } = &x.kind else { return false };
            if !matches!(v.as_str(), "write" | "writeu") {
                return false;
            }
            let Some(xs) = slot(v, it) else { return false };
            matches!(item_expr(it, xs), Some(Expr::Name(g, _)) if g == f) && key_of(it, xs).is_some_and(|k| etext(src, k) == key_text)
        };
        let is_release = |x: &Stmt| matches!(&x.kind, StmtKind::Generic { verb: v, items: it, .. } if v == "release" && matches!(it.first(), Some(Item::Expr(Expr::Name(g, _))) if g == f));
        // the write inside this statement's own clauses: the READ is the whole unit
        let mut inside: Vec<&Stmt> = Vec::new();
        let mut inner_stop = false;
        for c in clauses {
            walk_stmts(&c.body, &mut |x| {
                if same(x) {
                    inside.push(x);
                }
                if let StmtKind::Generic { verb: v, .. } = &x.kind {
                    if matches!(v.as_str(), "input" | "inputif" | "inputfield" | "keyin" | "readu" | "readl") {
                        inner_stop = true;
                    }
                }
            });
        }
        let mut edits: Vec<Edit> = Vec::new();
        let verb_edit = |x: &Stmt, v: &str, to: &str| Edit { start: x.span.start, end: x.span.start + v.len(), replacement: to.to_string() };
        let ind = indent_of(src, s.span.start);
        let (last_end, extra_release): (usize, Option<&Stmt>);
        if !inside.is_empty() && !inner_stop {
            last_end = s.span.end;
            extra_release = None;
            for w in &inside {
                if let StmtKind::Generic { verb: wv, .. } = &w.kind {
                    if wv == "writeu" {
                        edits.push(verb_edit(w, wv, "write"));
                    }
                }
            }
        } else {
            let mut found: Option<usize> = None;
            for (j, x) in stmts.iter().enumerate().skip(i + 1) {
                if same(x) {
                    found = Some(j);
                    break;
                }
                let mut stop = false;
                walk_stmts(std::slice::from_ref(x), &mut |y| {
                    if let StmtKind::Generic { verb: v, .. } = &y.kind {
                        if matches!(v.as_str(), "input" | "inputif" | "inputfield" | "keyin" | "readu" | "readl" | "sleep") {
                            stop = true;
                        }
                    }
                });
                if stop {
                    break;
                }
            }
            let Some(j) = found else {
                no(why, "no WRITE of this record follows without other work or input between: a lock held over other work needs a person (put the work that must not be interrupted in `transaction` ... `end transaction`)");
                continue;
            };
            let w = &stmts[j];
            if !alone(src, w.span) {
                no(why, "the WRITE shares its line with other statements");
                continue;
            }
            if let StmtKind::Generic { verb: wv, .. } = &w.kind {
                if wv == "writeu" {
                    edits.push(verb_edit(w, wv, "write"));
                }
            }
            last_end = w.span.end;
            extra_release = stmts.get(j + 1).filter(|x| is_release(x));
            // a `release` of the record between the two
            for x in &stmts[i + 1..j] {
                if is_release(x) && alone(src, x.span) {
                    edits.push(delete_line(src, x.span));
                }
            }
        }
        if let Some(r) = extra_release {
            if alone(src, r.span) {
                edits.push(delete_line(src, r.span));
            }
        }
        // readu -> read (the next pass writes the `read(...)`), the block around it
        edits.push(Edit { start: line_start(src, s.span.start), end: line_start(src, s.span.start), replacement: format!("{}transaction\n", ind) });
        edits.push(verb_edit(s, verb, "read"));
        edits.push(Edit { start: last_end, end: last_end, replacement: format!("\n{}end transaction", ind) });
        let f = fix_of("write the work in `transaction` ... `end transaction`", edits);
        fixes.insert(s.span.start, f.clone());
        for w in &inside {
            fixes.insert(w.span.start, f.clone());
        }
        if inside.is_empty() {
            for x in stmts.iter().skip(i + 1) {
                if same(x) {
                    fixes.insert(x.span.start, f.clone());
                    break;
                }
            }
        }
    }
}
