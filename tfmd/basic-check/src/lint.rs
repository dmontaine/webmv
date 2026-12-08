// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv lint`: legal code worth a second look, one stable code per construct (B2xxx).  The lint is
//! what the counts report is built from; the mechanical fixes are the AND / OR and `**`
//! parentheses and COMMON's SESSION.

use crate::analysis::*;
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::exprcheck::{expr_findings, FindingKind};
use crate::SourceInfo;
use basic_syntax::codes::Severity;
use basic_syntax::tables::ARRAY_FUNCTIONS;
use basic_syntax::walk::{walk_all_exprs, walk_expr, walk_stmts};
use basic_syntax::*;
use std::collections::BTreeSet;

fn is_str_starting(e: &Expr, prefixes: &[&str]) -> bool {
    if let Expr::Str(s, _, _) = e {
        let l = s.to_ascii_lowercase();
        prefixes.iter().any(|p| l.starts_with(p))
    } else {
        false
    }
}

fn has_mark(e: &Expr) -> bool {
    let mut hit = false;
    walk_expr(e, &mut |x| {
        if let Expr::At(n, _) = x {
            if matches!(n.as_str(), "vm" | "sm" | "fm") {
                hit = true;
            }
        }
    });
    hit
}

fn arrayish(e: &Expr, arrays: &BTreeSet<String>) -> bool {
    match e {
        Expr::Paren(x, _) => arrayish(x, arrays),
        Expr::Call(n, _, _) => n != "extract" && ARRAY_FUNCTIONS.contains(&n.as_str()),
        Expr::Binary(BinOp::Cat, ..) => has_mark(e),
        Expr::Name(n, _) => arrays.contains(n),
        _ => false,
    }
}

fn daynum(e: &Expr, days: &BTreeSet<String>) -> bool {
    match e {
        Expr::Paren(x, _) => daynum(x, days),
        Expr::Call(n, args, _) => match n.as_str() {
            "date" | "today" | "day.number" => true,
            "iconv" => args.get(1).is_some_and(|c| is_str_starting(c, &["d"])),
            _ => false,
        },
        Expr::At(n, _) => n == "date",
        Expr::Name(n, _) => days.contains(n),
        _ => false,
    }
}

fn names_in(e: &Expr) -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    walk_expr(e, &mut |x| {
        if let Expr::Name(n, _) = x {
            v.insert(n.clone());
        }
    });
    v
}

fn lint_diag(info: &SourceInfo, span: Span, code: &'static str, msg: impl Into<String>) -> Diagnostic {
    mk(info.file, span, code, Severity::Lint, msg)
}

/// Lint findings of a parsed file.
pub fn lint_all(info: &SourceInfo, parsed: &Parsed, a: &Analysis) -> Vec<Diagnostic> {
    let program = &parsed.program;
    let mut out: Vec<Diagnostic> = Vec::new();

    // names assigned from an array-valued or day-number expression
    let mut arrays: BTreeSet<String> = BTreeSet::new();
    let mut days: BTreeSet<String> = BTreeSet::new();
    for _ in 0..2 {
        walk_stmts(&program.body, &mut |s| {
            if let StmtKind::Assign { target: Expr::Name(n, _), op, value } = &s.kind {
                if op == "=" {
                    if arrayish(value, &arrays) {
                        arrays.insert(n.clone());
                    }
                    if daynum(value, &days) {
                        days.insert(n.clone());
                    }
                }
            }
        });
    }

    // expression findings with fixes
    for f in expr_findings(program, info.src, a) {
        let (code, what) = match f.kind {
            FindingKind::MixedLogic => ("B2001", "parenthesise the left part"),
            FindingKind::PowChain => ("B2002", "parenthesise the left part"),
            FindingKind::PowUnary => ("B2003", "parenthesise the unary part"),
        };
        let mut d = lint_diag(info, f.span, code, f.message.clone());
        if !f.edits.is_empty() {
            d.fix = Some(Fix { description: format!("{} to keep SD's meaning", what), edits: f.edits.clone().into() });
        }
        d.fix_declined = f.declined.clone();
        out.push(d);
    }

    let is_sub_file = program.body.iter().any(|s| matches!(&s.kind, StmtKind::Header { kind, .. } if kind == "subroutine" || kind == "function"));

    // expression-level lint
    walk_all_exprs(&program.body, &mut |_, e| match e {
        Expr::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::IDiv), l, r, sp) => {
            let la = arrayish(l, &arrays);
            let ra = arrayish(r, &arrays);
            if la != ra {
                out.push(lint_diag(info, *sp, "B2005", "arithmetic between a dynamic array and a scalar pairs values by position and does not broadcast; use MAPMUL() and its family to broadcast"));
            }
            if matches!(op, BinOp::Add | BinOp::Sub) && (daynum(l, &days) || daynum(r, &days)) {
                out.push(lint_diag(info, *sp, "B2006", "arithmetic on day numbers (SD's day 0 is 31 Dec 1967); new programs use DATE_ADD and DATE_DIFF on tagged dates"));
            }
        }
        Expr::Call(name, args, sp) => {
            let n = name.as_str();
            if matches!(n, "oconv" | "iconv" | "oconvs" | "iconvs") && args.get(1).is_some_and(|c| is_str_starting(c, &["d", "md", "mr"])) {
                out.push(lint_diag(info, *sp, "B2007", "D / MD / MR conversion: on a value read from a typed catalog field this is an error (a date is a date, a number is a number): write format(x, ...) to show a value and parse(text, 'date') or parse(text, 'number(2)') to read one"));
            }
            match n {
                "object" | "objinfo" => out.push(lint_diag(info, *sp, "B2015", "object created or inspected: classes and objects are kept only if the counts show use")),
                "collection" | "jparse" | "jbuild" | "jpath" | "jpatch" | "jmerge" | "jvalidate" | "jtype" | "jboolean" | "jnull" | "xparse" | "xbuild" | "xpath" | "csvparse" | "csvbuild" | "element.exists" | "enumerate" => {
                    out.push(lint_diag(info, *sp, "B2016", "data collection, JSON, XML or CSV function"))
                }
                "pyrun" | "sdpyobj" | "ospath" | "env" | "getenv" | "py_initialize" | "py_runstring" | "py_runfile" => {
                    out.push(lint_diag(info, *sp, "B2013", "OS, shell, Python or file-system access"))
                }
                "system" if matches!(args.first(), Some(Expr::Num(..))) => out.push(lint_diag(info, *sp, "B2022", "system(n) magic keys are removed")),
                "ttyget" | "debugging" | "kernel" | "option" | "pterm" | "testlock" | "getlocks" => out.push(lint_diag(info, *sp, "B2022", format!("{}() is removed or restricted", n.to_uppercase()))),
                "char" => {
                    if let Some(Expr::Num(v, _)) = args.first() {
                        if v.parse::<u32>().is_ok_and(|x| (251..=255).contains(&x)) {
                            out.push(lint_diag(info, *sp, "B2032", format!("CHAR({}) was one of the old marks", v)));
                        }
                    }
                }
                "field" | "fieldstore" => {
                    if let Some(Expr::Str(s, _, dsp)) = args.get(1) {
                        if s.len() > 1 {
                            out.push(lint_diag(info, *dsp, "B2032", "multi-byte delimiter: SD cut it to its first byte, WebMV uses the whole string"));
                        }
                    }
                }
                _ => {}
            }
            if n.starts_with("py_") {
                out.push(lint_diag(info, *sp, "B2013", "embedded Python"));
            }
        }
        // `x.name` and `x..name` are the language's own members now (names stage 1); only the retired `->` is counted
        Expr::Arrow(_, _, _, sp) => out.push(lint_diag(info, *sp, "B2015", "object member access (->)")),
        Expr::Member(..) | Expr::Dot(..) => {}
        Expr::Coll(_, _, sp) => out.push(lint_diag(info, *sp, "B2016", "data collection element")),
        Expr::AtCall(args, sp) => {
            if let Some(Expr::Unary(UnOp::Neg, inner, _)) = args.first() {
                if matches!(&**inner, Expr::Num(n, _) if n == "23" || n == "24") {
                    out.push(lint_diag(info, *sp, "B2022", "printer pass-through is removed"));
                }
            }
        }
        Expr::Format(l, r, sp) => {
            if matches!(&**l, Expr::Num(..)) && matches!(&**r, Expr::Name(..)) {
                out.push(lint_diag(info, *sp, "B2031", "a number followed by a name is read as a format qualifier (1e3 is not a thousand)"));
            }
        }
        Expr::Field(_, args, _) => {
            for x in args {
                if let Some(n) = x.dotted_name().filter(|n| n.contains('.')) {
                    if !a.equates.contains_key(&n) {
                        out.push(lint_diag(info, x.span(), "B2011", format!("<{}> reads the field whose number is the variable {}; the catalog form is rec<file::field>", n, n.to_uppercase())));
                    }
                }
            }
        }
        _ => {}
    });

    // statement-level lint
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Assign { target, .. } => {
            if matches!(target, Expr::Substr(..)) {
                out.push(lint_diag(info, target.span(), "B2004", "substring assignment overlays in place (fixed length, space padded); SPLICE() is the explicit form"));
            }
        }
        StmtKind::Directive { name, args } => match name.as_str() {
            "execute" | "nocase.strings" | "debug" | "internal" | "flags" | "recursive" | "explist" => {
                out.push(lint_diag(info, s.span, "B2022", format!("${} is removed", name.to_uppercase())))
            }
            "mode" if args.to_ascii_lowercase().contains("uv.locate") => out.push(lint_diag(info, s.span, "B2022", "$MODE UV.LOCATE is removed")),
            _ => {}
        },
        StmtKind::Common { name: Some(_), lifetime: None, .. } => {
            let mut d = lint_diag(info, s.span, "B2009", "COMMON has no lifetime; SD's behaviour is SESSION");
            d.fix = Some(Fix { description: "add SESSION (SD's behaviour)".into(), edits: vec![Edit { start: s.span.end, end: s.span.end, replacement: " session".into() }].into() });
            out.push(d);
        }
        StmtKind::Block { verb, items, body, .. } => match verb.as_str() {
            "class" => out.push(lint_diag(info, s.span, "B2015", "class module")),
            "for" => {
                let mut watched: BTreeSet<String> = BTreeSet::new();
                let mut after = false;
                for it in items {
                    match it {
                        Item::Kw(k) if k == "to" || k == "step" => after = true,
                        Item::Kw(_) => after = false,
                        Item::Expr(e) if after => {
                            watched.extend(names_in(e));
                            after = false;
                        }
                        _ => {}
                    }
                }
                if let Some(v) = for_var(items) {
                    watched.insert(v);
                }
                let assigned = assigned_names(body);
                let hit: Vec<&String> = watched.iter().filter(|n| assigned.contains(*n)).collect();
                if !hit.is_empty() {
                    out.push(lint_diag(info, s.span, "B2023", format!("the loop body assigns {}, which FOR reads again on every pass", hit.iter().map(|n| n.to_uppercase()).collect::<Vec<_>>().join(", "))));
                }
            }
            "begin transaction" => {
                let mut ends = false;
                walk_stmts(body, &mut |b| {
                    if let StmtKind::Generic { verb, items, .. } = &b.kind {
                        if verb == "commit" || verb == "rollback" || (verb == "transaction" && items.iter().any(|i| matches!(i, Item::Kw(k) if k == "commit" || k == "abort"))) {
                            ends = true;
                        }
                    }
                });
                if !ends {
                    out.push(lint_diag(info, s.span, "B2029", "the transaction block has no COMMIT or ROLLBACK: reaching END TRANSACTION rolls back with a run-time error"));
                }
            }
            _ => {}
        },
        StmtKind::Routine { prefix, kind, body, .. } => {
            if prefix.iter().any(|p| p != "local") || matches!(kind.as_str(), "get" | "set" | "create.object" | "destroy.object") {
                out.push(lint_diag(info, s.span, "B2015", "class member"));
            }
            walk_stmts(body, &mut |b| {
                if let StmtKind::Generic { verb, .. } = &b.kind {
                    if verb == "stop" {
                        out.push(lint_diag(info, b.span, "B2026", "STOP in a routine ends the whole run; RETURN returns to the caller"));
                    }
                }
            });
        }
        StmtKind::Generic { verb, items, clauses } => {
            let v = verb.as_str();
            let has_clause = |k: ClauseKind| clauses.iter().any(|c| c.kind == k);
            match v {
                "readnext" if !items.iter().any(|i| matches!(i, Item::Kw(k) if k == "from")) => {
                    out.push(lint_diag(info, s.span, "B2008", "READNEXT with no FROM reads select list 0"))
                }
                "execute" => {
                    let first = items.iter().find_map(|i| if let Item::Expr(e) = i { Some(e) } else { None });
                    // (DF-32 X6: no bare name is trusted because of the word `command`; E3: a B0160 statement carries no other finding)
                    let removed_command = matches!(items.first(), Some(Item::Kw(k)) if k == "command");
                    // a sentence written in place with a name in each `{...}` is not built-up text (names stage 5)
                    let names_only = matches!(first, Some(Expr::Interp(parts, ..)) if basic_syntax::sentence::holes(parts).iter().all(|h| matches!(h, basic_syntax::sentence::Hole::File | basic_syntax::sentence::Hole::Name)));
                    let literal = matches!(first, Some(Expr::Str(..))) || names_only || removed_command;
                    if !literal {
                        out.push(lint_diag(info, s.span, "B2012", "EXECUTE of text built at run time; write the sentence in place, execute 'sentence', and pass values with USING params"));
                    }
                }
                "os.execute" | "openpath" | "opentemp" | "osread" | "oswrite" | "osdelete" | "deleteseq" => {
                    out.push(lint_diag(info, s.span, "B2013", format!("{} reaches the OS and needs the `os` grant", v.to_uppercase())))
                }
                "open.socket" | "create.server.socket" | "accept.socket.connection" | "read.socket" | "write.socket" | "close.socket" | "select.socket" => {
                    out.push(lint_diag(info, s.span, "B2014", "TCP socket use"))
                }
                "inherit" | "disinherit" => out.push(lint_diag(info, s.span, "B2015", "object inheritance")),
                "chain" => out.push(lint_diag(info, s.span, "B2017", "CHAIN")),
                "phantom" => out.push(lint_diag(info, s.span, "B2018", "PHANTOM is replaced by `wmv job`")),
                "printer" | "heading" | "footing" | "page" | "setpu" | "getpu" | "printer.setting" => out.push(lint_diag(info, s.span, "B2020", "print unit / heading statement")),
                "sendmail" => out.push(lint_diag(info, s.span, "B2021", "SENDMAIL")),
                "ttyset" | "debug" | "pdump" | "printer.pass" => out.push(lint_diag(info, s.span, "B2022", format!("{} is removed", v.to_uppercase()))),
                "on" if items.iter().any(|i| matches!(i, Item::Kw(k) if k == "goto" || k == "gosub")) && !has_clause(ClauseKind::Else) => {
                    out.push(lint_diag(info, s.span, "B2024", "an out-of-range ON ... GOTO value is clamped to the first or last label; add ELSE"))
                }
                "stop" if is_sub_file => out.push(lint_diag(info, s.span, "B2026", "STOP in a subroutine ends the whole run; RETURN returns to the caller")),
                "readu" | "readvu" | "matreadu" | "recordlocku" | "readl" | "readvl" | "matreadl" | "recordlockl" if !has_clause(ClauseKind::Locked) => {
                    out.push(lint_diag(info, s.span, "B2027", format!("{} without LOCKED waits for the lock and can raise sys.lock.timeout", v.to_uppercase())))
                }
                "lock" if !has_clause(ClauseKind::Else) => out.push(lint_diag(info, s.span, "B2028", "LOCK without ELSE retries every second for ever in SD")),
                "throw" => {
                    if let Some(Item::Expr(e @ (Expr::Name(..) | Expr::Dot(..)))) = items.first() {
                        if let Some(n) = e.dotted_name() {
                            out.push(lint_diag(info, e.span(), "B2030", format!("THROW {} reads the variable {}; write THROW '{}' to throw the exception of that name", n.to_uppercase(), n.to_uppercase(), n)));
                        }
                    }
                }
                _ => {}
            }
            for c in clauses {
                if c.inline.0 {
                    let real: Vec<&Stmt> = c.body.iter().filter(|b| !matches!(b.kind, StmtKind::Comment { .. })).collect();
                    if real.len() > 1 && c.kind == ClauseKind::Then {
                        out.push(lint_diag(info, real[1].span, "B2025", "this statement after ; belongs to THEN, not to the line after the IF"));
                    }
                }
            }
        }
        _ => {}
    });

    out.sort_by(|x, y| x.start.cmp(&y.start).then(x.code.cmp(y.code)));
    out
}
