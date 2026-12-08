// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The compile errors and warnings of the design (sections 3 and 4) and the structural checks:
//! removed constructs, non-ASCII identifiers, names read but never assigned, labels, mixed AND / OR,
//! `**` chains, COMMON lifetimes, API signatures.

use crate::analysis::*;
use crate::calls::named_arg;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::exprcheck::{expr_findings, FindingKind};
use crate::{Options, SourceInfo};
use basic_syntax::codes::Severity;
use basic_syntax::lexer::{lex, Tok};
use basic_syntax::tables::{split_local_type, API_TYPES, AT_REMOVED, AT_VARS, LOCAL_TYPES, REMOVED_FUNCTIONS, RESTRICTED_FUNCTIONS, TERMINAL_AT, TERMINAL_FUNCTIONS, TERMINAL_STATEMENTS};
use basic_syntax::walk::{walk_all_exprs, walk_stmts};
use basic_syntax::*;
use std::collections::{BTreeMap, BTreeSet};

/// The old word or form a query sentence holds (outside its quoted values), with what it is now; `None` for a sentence in the new words
/// and for text that is not a sentence at all.
pub fn old_sentence_form(sentence: &str) -> Option<String> {
    let first = sentence.split_whitespace().next()?.to_ascii_lowercase();
    if !matches!(first.as_str(), "list" | "sort" | "count" | "sum" | "average" | "min" | "max" | "select" | "explain") {
        return None;
    }
    // drop the quoted values, so a value that holds a word is not judged
    let mut bare = String::new();
    let mut quote: Option<char> = None;
    for c in sentence.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, c) => bare.push(c),
            _ => {}
        }
    }
    let up = bare.to_ascii_uppercase();
    let words: Vec<&str> = up.split(|c: char| c.is_whitespace()).collect();
    let mut found: Vec<String> = Vec::new();
    for (w, new) in [
        ("WITH", "write WHERE"),
        ("SORT", "write LIST (with BY for the order)"),
        ("BY.DSND", "write BY key DESC"),
        ("BY.EXP", "write BY key EXPLODE"),
        ("BY.EXP.DSND", "write BY key EXPLODE DESC"),
        ("PER.EXP", "write PER key EXPLODE"),
        ("BREAK-ON", "write BREAK ON"),
        ("DET-SUPP", "write NO DETAIL"),
        ("ID-SUPP", "write NO ID"),
        ("SAMPLE", "write LIMIT"),
    ] {
        if words.contains(&w) {
            found.push(format!("{} is retired: {}", w, new));
        }
    }
    if up.contains("->") {
        found.push("-> is retired: follow a ref with the dot (customer.name)".into());
    }
    if up.contains(" IN (") {
        found.push("IN (a, b) is retired: write IN [a, b]".into());
    }
    if found.is_empty() {
        None
    } else {
        // every retired word, each with its new form
        Some(format!("{} (`wmv basic convert` rewrites it)", found.join("; ")))
    }
}

pub fn mk(file: &str, span: Span, code: &'static str, severity: Severity, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        file: file.to_string(),
        line: span.line,
        col: span.col,
        start: span.start,
        end: span.end,
        code,
        severity,
        message: message.into(),
        fix: None,
        fix_declined: None,
        snippet: None,
    }
}

fn program_header(program: &Program) -> Option<(&str, &[Param], &[String])> {
    for s in &program.body {
        if let StmtKind::Header { kind, params, flags, .. } = &s.kind {
            return Some((kind.as_str(), params.as_slice(), flags.as_slice()));
        }
    }
    None
}

/// Compile errors and warnings for a parsed file.
pub fn check_all(info: &SourceInfo, parsed: &Parsed, a: &Analysis, opts: &Options) -> Vec<Diagnostic> {
    let file = info.file;
    let program = &parsed.program;
    let mut out: Vec<Diagnostic> = Vec::new();

    // syntax errors
    for (e, late) in parsed.errors.iter().map(|e| (e, false)).chain(parsed.late_errors.iter().map(|e| (e, true))) {
        // (B0275 is a warning where an `else` on its own line continues a one-line statement, an error where it could be two readings)
        let mut d = mk(file, e.span, e.code, if e.code == "B0275" && late { Severity::Warning } else { Severity::Error }, e.message.clone());
        // a bare `end` that closes a block: the closer that says what it closes (names stage 4)
        if e.code == "B0240" && info.src.get(e.span.start..e.span.end).is_some_and(|t| t.eq_ignore_ascii_case("end")) {
            let word = if e.message.starts_with("an `end` before") {
                Some(String::new())
            } else {
                e.message.split('`').skip(1).step_by(2).find(|w| w.starts_with("end ")).map(|w| w.to_string())
            };
            if let Some(replacement) = word {
                // (the `end` before `else` goes with the white space after it, so `else` keeps the block's indentation)
                let mut end = e.span.end;
                if replacement.is_empty() {
                    while info.src.as_bytes().get(end).is_some_and(|c| *c == b' ' || *c == b'\t') {
                        end += 1;
                    }
                    if !info.src.get(end..).is_some_and(|t| t.len() >= 4 && t[..4].eq_ignore_ascii_case("else")) {
                        end = e.span.end;
                    }
                }
                d.fix = Some(Fix { description: if replacement.is_empty() { "drop the `end` before `else`".into() } else { format!("write `{}`", replacement) }, edits: vec![Edit { start: e.span.start, end, replacement }].into() });
            }
        }
        out.push(d);
    }

    // a `safe` function is called from formulas: it has no side effects (names stage 6, row 212)
    out.extend(crate::formula::check_safe_routines(file, parsed));
    // ... and a program that calls such a function of a module it `use`s is told so where it calls it (names row 212)
    if !a.unsafe_uses.is_empty() {
        basic_syntax::walk::walk_all_exprs(&program.body, &mut |_, e| {
            basic_syntax::walk::walk_expr(e, &mut |x| {
                if let basic_syntax::Expr::Call(n, _, sp) = x {
                    let l = n.to_ascii_lowercase();
                    for (module, f, msg) in &a.unsafe_uses {
                        if *f == l {
                            out.push(mk(file, *sp, "B0274", Severity::Error, format!("`{}` is a `safe` function of the module {} and is not safe: {}", n, module, msg)));
                        }
                    }
                }
            });
        });
    }

    // the first batch of language enhancements: BYVAL / BYREF, defaults, named arguments, local types, CONST, ENUM, loops, FINALLY
    let (consts, const_errors) = crate::enhance::const_map(program, a);
    let (enh, bad_labels) = crate::enhance::check(info, program, a, opts, &consts, &const_errors);
    out.extend(enh);

    // batch 2a: removed spellings and statements, GOTO / GOSUB / labels, the new compile-time checks
    out.extend(crate::removed::check(info, parsed, a));

    // names stage 1: the dot and the members, the kinds the catalog gives, the reserved names
    let dot_findings = crate::dots::check(info, program, a, opts);
    // a dotted NAME of an old program (`total.cost`, `insert.sorted(...)`) is one finding, B0207: the first part is not also "read but never assigned"
    let dotted_starts: Vec<usize> = dot_findings.iter().filter(|d| d.code == "B0207").map(|d| d.start).collect();
    out.extend(dot_findings);
    // names stage 3: loops and conditions over data (a bare name in a `where` that is a field of the loop's record is said once, with its fix)
    let loop_findings = crate::loops::check(info, program, a, opts);
    let hinted: Vec<usize> = loop_findings.iter().filter(|d| d.code == "B0111").map(|d| d.start).collect();
    out.extend(loop_findings);
    // names stage 4: routines and errors
    out.extend(crate::routines::check(info, program, a, opts));
    // the current language for every program: rollback outside a transaction, `write` of a record that has no id yet
    out.extend(crate::current::check(info, program, a));

    // B0110 non-ASCII identifiers
    for line in lex(info.src).lines {
        for t in &line.toks {
            if let Tok::Name(_) = &t.tok {
                if !t.raw.is_ascii() {
                    out.push(mk(
                        file,
                        t.span,
                        "B0110",
                        Severity::Error,
                        format!("the identifier {} contains non-ASCII characters; names are ASCII (strings and data may be any Unicode text)", t.raw),
                    ));
                }
            }
        }
    }

    let header = program_header(program);
    let is_test = matches!(header, Some(("test", _, _)));
    let is_api = matches!(header, Some((_, _, flags)) if flags.iter().any(|f| f == "api"));

    // removed directives and statements
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Directive { name, args } => match name.as_str() {
            "execute" => out.push(mk(file, s.span, "B0101", Severity::Error, "$EXECUTE (compile-time commands) is removed: run the command before compiling, or use EXECUTE at run time")),
            "nocase.strings" => out.push(mk(file, s.span, "B0102", Severity::Error, "$NOCASE.STRINGS is removed: compare with the ~= operator, or UPCASE() / DOWNCASE() where the comparison is made")),
            "mode" if args.to_ascii_lowercase().split(|c: char| c == ',' || c.is_whitespace()).any(|w| w == "uv.locate") => {
                out.push(mk(file, s.span, "B0103", Severity::Error, "$MODE UV.LOCATE is removed: LOCATE has one grammar in WebMV"))
            }
            // DF-31 (R9): any other $MODE and $DICT never compiled; the checker says so too, not only `run`
            "mode" | "dict" => out.push(mk(file, s.span, "B0145", Severity::Error, format!("${} is not supported in WebMV BASIC", name.to_uppercase()))),
            "debug" => out.push(mk(file, s.span, "B0107", Severity::Error, "$DEBUG: the debugging objects are removed; use `wmv basic test` and the structured run-time errors")),
            "internal" | "flags" | "recursive" | "explist" => {
                out.push(mk(file, s.span, "B0108", Severity::Error, format!("${} is for system programs only", name.to_uppercase())))
            }
            _ => {}
        },
        StmtKind::Generic { verb, .. } => match verb.as_str() {
            "ttyset" => out.push(mk(file, s.span, "B0104", Severity::Error, "TTYSET is removed: WebMV has no terminal, so there are no terminal modes to set")),
            // W0: no terminal applications - keyboard input, stacked answers, screens and the break key
            v if TERMINAL_STATEMENTS.contains(&v) => out.push(crate::terminal::statement(file, s.span, v)),
            "debug" | "pdump" => out.push(mk(file, s.span, "B0107", Severity::Error, "the debugging statements are removed; use `wmv basic test` and the structured run-time errors")),
            "printer.pass" => out.push(mk(file, s.span, "B0105", Severity::Error, "printer pass-through is removed: produce a document (PDF or text) instead")),
            "assert" if !is_test => out.push(mk(file, s.span, "B0164", Severity::Error, "ASSERT belongs in a TEST program (start the file with TEST name)")),
            _ => {}
        },
        _ => {}
    });

    // expression-level removed constructs and @ variables
    let at_vars: BTreeMap<&str, bool> = AT_VARS.iter().cloned().collect();
    walk_all_exprs(&program.body, &mut |s, e| {
        match e {
            Expr::Call(name, args, sp) => {
                if name == "system" && matches!(args.first(), Some(Expr::Num(..))) {
                    out.push(mk(file, *sp, "B0106", Severity::Error, "system(n) magic keys are removed: use a named function (for example @userno for system(18))"));
                }
                if TERMINAL_FUNCTIONS.contains(&name.as_str()) {
                    out.push(crate::terminal::function(file, *sp, name));
                } else if let Some((_, why)) = REMOVED_FUNCTIONS.iter().find(|(n, _)| n == name) {
                    let code = if name == "ttyget" { "B0104" } else { "B0107" };
                    out.push(mk(file, *sp, code, Severity::Error, format!("{}() is removed: {}", name.to_uppercase(), why)));
                }
                if RESTRICTED_FUNCTIONS.contains(&name.as_str()) {
                    out.push(mk(file, *sp, "B0108", Severity::Error, format!("{}() is for system programs only", name.to_uppercase())));
                }
            }
            Expr::AtCall(args, sp) => {
                let mut printer = false;
                if let Some(Expr::Unary(UnOp::Neg, inner, _)) = args.first() {
                    if let Expr::Num(n, _) = &**inner {
                        if n == "23" || n == "24" {
                            printer = true;
                            out.push(mk(file, *sp, "B0105", Severity::Error, "printer pass-through (@(-23), @(-24)) is removed: produce a document (PDF or text) instead"));
                        }
                    }
                }
                if !printer {
                    out.push(crate::terminal::position(file, *sp));
                }
            }
            Expr::At(n, sp) => {
                if TERMINAL_AT.contains(&n.as_str()) {
                    out.push(crate::terminal::at_name(file, *sp, n));
                } else if AT_REMOVED.contains(&n.as_str()) {
                    out.push(mk(file, *sp, "B0109", Severity::Error, format!("@{} is removed", n.to_uppercase())));
                } else if !at_vars.contains_key(n.as_str()) {
                    out.push(mk(file, *sp, "B0109", Severity::Error, format!("unrecognized @ variable @{}", n.to_uppercase())));
                }
            }
            Expr::Catalog { file: f, field, span, .. } => {
                if let Some(cat) = &opts.catalog {
                    match cat.files.get(f) {
                        None => out.push(mk(file, *span, "B0140", Severity::Error, format!("the catalog has no file {}", f.to_uppercase()))),
                        Some(fields) if !fields.contains(field) => {
                            out.push(mk(file, *span, "B0140", Severity::Error, format!("file {} has no field {}", f.to_uppercase(), field.to_uppercase())))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let _ = s;
    });
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::At(n, sp), .. } = &s.kind {
            if at_vars.get(n.as_str()) == Some(&false) {
                out.push(mk(file, *sp, "B0118", Severity::Error, format!("illegal use of @{} as an assignment target", n.to_uppercase())));
            }
        }
    });

    // unknown functions
    let mut seen_fn: BTreeSet<&str> = BTreeSet::new();
    for (n, sp) in &a.fn_refs {
        if is_known_function(a, n) || RESTRICTED_FUNCTIONS.contains(&n.as_str()) || REMOVED_FUNCTIONS.iter().any(|(r, _)| r == n) || TERMINAL_FUNCTIONS.contains(&n.as_str()) {
            continue;
        }
        if seen_fn.insert(n) {
            // a known function or a name of the program within two letters of it
            let limit = if n.len() <= 3 { 1 } else { 2 };
            let near = basic_syntax::tables::FUNCTIONS_RUN
                .iter()
                .map(|f| f.to_string())
                .chain(a.functions.iter().cloned())
                .chain(a.matrices.iter().cloned())
                .filter(|f| f != n)
                .map(|f| (distance(n, &f), f))
                .filter(|(d, _)| *d <= limit)
                .min_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(&y.1)));
            let hint = near.map(|(_, f)| format!(" (did you mean {}?)", basic_syntax::tables::spelled(&f).to_uppercase())).unwrap_or_default();
            out.push(mk(
                file,
                *sp,
                "B0117",
                Severity::Warning,
                format!("{} is not a built-in function, DEFFUN or dimensioned matrix (SD reports this as a matrix error at the end of the program){}", n.to_uppercase(), hint),
            ));
        }
    }

    // includes
    for (args, sp) in &a.unresolved_includes {
        out.push(mk(file, *sp, "B0116", Severity::Warning, format!("$INCLUDE {} not found in the project; names it defines are unknown", args)));
    }
    for sp in &a.include_depth_errors {
        out.push(mk(file, *sp, "B0119", Severity::Error, "$INCLUDE nested too deeply or circular"));
    }

    // read but never assigned
    if a.unresolved_includes.is_empty() && !a.has_file_stmt && !a.has_dict {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        // `err.code` of `catch ... as err` in a program read with dotted names (an old program being converted): a member of the error value
        let mut catch_vars: BTreeSet<String> = BTreeSet::new();
        walk_stmts(&program.body, &mut |s| {
            if let StmtKind::Try { catches, .. } = &s.kind {
                for c in catches {
                    if let Some(v) = c.var() {
                        catch_vars.insert(v.to_string());
                    }
                }
            }
        });
        let err_member = |n: &str| n.split_once('.').is_some_and(|(v, m)| catch_vars.contains(v) && matches!(m, "code" | "message" | "field" | "line"));
        for (n, sp) in &a.reads {
            if err_member(n) || is_bound(a, n) || a.file_src_spans.contains(&sp.start) || hinted.contains(&sp.start) || !seen.insert(n) || bad_labels.iter().any(|b| b.start == sp.start) {
                continue;
            }
            let hint = did_you_mean(a, n);
            let mut d = mk(
                file,
                *sp,
                "B0111",
                Severity::Error,
                match &hint {
                    Some(h) => format!("{} is read but never assigned (did you mean {}?)", n.to_uppercase(), h.to_uppercase()),
                    None => format!("{} is read but never assigned", n.to_uppercase()),
                },
            );
            if let Some(h) = hint {
                d.fix = Some(Fix { description: format!("replace {} by {}", n.to_uppercase(), h.to_uppercase()), edits: vec![Edit { start: sp.start, end: sp.end, replacement: h }].into() });
            }
            out.push(d);
        }
    }

    // labels
    let mut defs: BTreeMap<(usize, &str), Span> = BTreeMap::new();
    for l in &a.labels {
        if defs.insert((l.scope, l.name.as_str()), l.span).is_some() {
            out.push(mk(file, l.span, "B0112", Severity::Error, format!("duplicate label {}", l.name.to_uppercase())));
        }
    }
    if a.unresolved_includes.is_empty() {
        for (scope, name, sp) in &a.label_refs {
            if !defs.contains_key(&(*scope, name.as_str())) && !a.functions.contains(name) {
                out.push(mk(file, *sp, "B0113", Severity::Error, format!("label {} referenced but not defined", name.to_uppercase())));
            }
        }
    }

    // mixed AND / OR, ** chains, unary minus with **
    for f in expr_findings(program, info.src, a) {
        let (code, what) = match f.kind {
            FindingKind::MixedLogic => ("B0120", "parenthesise the left part"),
            FindingKind::PowChain => ("B0121", "parenthesise the left part"),
            FindingKind::PowUnary => ("B0122", "parenthesise the unary part"),
        };
        let mut d = mk(file, f.span, code, Severity::Error, f.message.clone());
        if !f.edits.is_empty() {
            d.fix = Some(Fix { description: format!("{} to keep SD's meaning", what), edits: f.edits.clone().into() });
        }
        d.fix_declined = f.declined.clone();
        out.push(d);
    }

    // COMMON lifetimes
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Common { name: Some(_), lifetime: None, .. } = &s.kind {
            let mut d = mk(file, s.span, "B0130", Severity::Error, "COMMON has no lifetime: end it with SESSION (the console or API session) or RUN (one run)");
            d.fix = Some(Fix {
                description: "add SESSION (SD's behaviour)".into(),
                edits: vec![Edit { start: s.span.end, end: s.span.end, replacement: " session".into() }].into(),
            });
            out.push(d);
        }
    });

    // API signatures
    walk_stmts(&program.body, &mut |s| {
        let (params, api) = match &s.kind {
            StmtKind::Header { params, flags, .. } => (params, flags.iter().any(|f| f == "api")),
            StmtKind::Routine { params, flags, .. } => (params, flags.iter().any(|f| f == "api")),
            _ => return,
        };
        for p in params {
            match (&p.ty, api) {
                (None, true) => out.push(mk(file, s.span, "B0161", Severity::Error, format!("parameter {} of an API subroutine needs a type (AS TEXT, AS NUMBER ...)", p.name.to_uppercase()))),
                // one vocabulary (batch 2b): the catalog's types for every parameter; string, decimal and list are batch-2b removals
                // `order as orders`: the type may name a catalog file (names stage 1, row 67) where the catalog is known
                (Some(t), _) if opts.catalog.as_ref().map_or(false, |c| c.files.contains_key(&t.to_ascii_lowercase())) && !LOCAL_TYPES.contains(&t.as_str()) => {}
                // `f as file`: a file; `line as orders.lines`: a row of a group of a file of the catalog (names stage 4, row 158)
                (Some(t), false) if t == "file" => {}
                (Some(t), _)
                    if t.split_once('.').is_some_and(|(f, g)| opts.catalog.as_ref().is_some_and(|c| c.detail.get(&f.to_ascii_lowercase()).is_some_and(|d| d.groups.keys().any(|k| k.eq_ignore_ascii_case(g))))) => {}
                (Some(t), _) if !split_local_type(t).is_some_and(|(b, _)| LOCAL_TYPES.contains(&b) || basic_syntax::tables::OLD_TYPE_NAMES.iter().any(|(o, _)| *o == b)) => {
                    out.push(mk(file, s.span, "B0163", Severity::Error, format!("unknown type {} (use {})", t.to_uppercase(), API_TYPES.join(", ").to_uppercase())))
                }
                _ => {}
            }
        }
    });

    // an old query sentence in a literal EXECUTE: an error on its line, naming the new words
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb != "execute" {
                return;
            }
            let strs: Vec<&Expr> = items.iter().filter_map(|i| if let Item::Expr(e) = i { Some(e) } else { None }).collect();
            // only a literal that stands alone: a sentence built up from parts is never judged
            if let [Expr::Str(text, ..)] = strs.as_slice() {
                if let Some(new) = old_sentence_form(text) {
                    out.push(mk(file, s.span, "B0142", Severity::Error, format!("the query sentence in this EXECUTE uses a word of the old query language: {}", new)));
                }
            }
        }
    });

    // an interpolated sentence directly in EXECUTE: every `{...}` is a name; a value goes through `using` (names stage 5, row 190)
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb != "execute" {
                return;
            }
            let Some(Expr::Interp(parts, ..)) = items.iter().find_map(|i| if let Item::Expr(e) = i { Some(e) } else { None }) else { return };
            let roles = basic_syntax::sentence::holes(parts);
            let exprs = parts.iter().filter_map(|p| if let InterpPart::Expr(e) = p { Some(e) } else { None });
            for (e, r) in exprs.zip(roles) {
                match r {
                    basic_syntax::sentence::Hole::Value => out.push(mk(
                        file,
                        e.span(),
                        "B0256",
                        Severity::Error,
                        "a {...} in an EXECUTE sentence stands where a value goes: only names (a file, a field) are computed. Put `:name` in the sentence and pass the value with `using name = value`",
                    )),
                    basic_syntax::sentence::Hole::Word => out.push(mk(
                        file,
                        e.span(),
                        "B0256",
                        Severity::Error,
                        "a {...} in an EXECUTE sentence stands where the sentence's own word goes (its verb or a keyword): only names are computed, never the words of the query language. Write the word out; pass a value with `using name = value`",
                    )),
                    _ => {}
                }
            }
        }
    });

    // EXECUTE of built text in API-reachable programs
    if is_api || opts.api_reachable {
        walk_stmts(&program.body, &mut |s| {
            if let StmtKind::Generic { verb, items, .. } = &s.kind {
                if verb != "execute" {
                    return;
                }
                // (DF-32 X6: no bare name is trusted because the statement once said `command`; that form is B0160 now)
                let first = items.iter().find_map(|i| if let Item::Expr(e) = i { Some(e) } else { None });
                let safe = match first {
                    Some(Expr::Str(..)) => true,
                    // a sentence written in place whose every `{...}` is a name is not built-up text (names stage 5, row 188)
                    Some(Expr::Interp(parts, ..)) => basic_syntax::sentence::holes(parts).iter().all(|h| matches!(h, basic_syntax::sentence::Hole::File | basic_syntax::sentence::Hole::Name)),
                    _ => false,
                };
                if !safe {
                    let mut msg = String::from("EXECUTE of text built at run time is refused in an API-reachable program: write the sentence in place, execute 'sentence', and pass values with USING params");
                    // a sentence built in a variable first is built-up text; written in place, with a name in each hole, it is not
                    if matches!(first, Some(Expr::Name(..))) {
                        msg.push_str(". A sentence built in a variable is built-up text: put the sentence directly in execute, as execute $'LIST {fname} BY {sort_field}' (a name in each {...}), and pass values with `using name = value`");
                    }
                    out.push(mk(file, s.span, "B0141", Severity::Error, msg));
                }
            }
        });
    }

    // assigned but never read
    if !a.has_file_stmt && a.unresolved_includes.is_empty() {
        for (n, sp) in &a.assigned_here {
            // at.NAME is what the converter writes for a writable @ variable: the program hands the value to its host
            if n.starts_with("at_") || a.reads_all.contains(n) || a.params.contains(n) || a.declared.contains(n) || a.equates.contains_key(n) || a.functions.contains(n) {
                continue;
            }
            // `order.status = x` sets a member of a value the program holds: not a name that goes unused
            if n.split_once('.').is_some_and(|(root, _)| a.whole_assigned.contains(root) || a.params.contains(root) || a.declared.contains(root)) {
                continue;
            }
            out.push(mk(file, *sp, "B0150", Severity::Warning, format!("{} is assigned a value but never used", n.to_uppercase())));
        }
    }

    // (no final END is asked of any program: a program of the current language ends where it ends - B0151 is gone, 30 Nov 2026)

    // expressions passed to parameters the callee assigns
    for c in &a.calls {
        let Some(path) = opts.project.find_program(info.dir, &c.name) else { continue };
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let callee = parse(&text);
        let Some((_, params, _)) = program_header(&callee.program) else { continue };
        let ca = analyze(&callee.program, Some(&path), &opts.project);
        for (i, arg) in c.args.iter().enumerate() {
            // a named argument goes to the parameter it names; BYVAL promises the callee works on a copy
            let (p, arg) = match named_arg(arg, params) {
                Some((label, _, val)) => (params.iter().find(|p| p.name == label), val),
                None => (params.get(i), arg),
            };
            let Some(p) = p else { break };
            if p.by.as_deref() == Some("byval") {
                continue;
            }
            let storage = matches!(arg, Expr::Name(..) | Expr::Mat(..) | Expr::Call(..));
            if !storage && ca.stmt_assigned.contains(&p.name) {
                out.push(mk(
                    file,
                    arg.span(),
                    "B0152",
                    Severity::Warning,
                    format!("argument {} of CALL {} is an expression, but the subroutine assigns its parameter {}: the assignment is lost", i + 1, c.name.to_uppercase(), p.name.to_uppercase()),
                ));
            }
        }
    }

    // a bare `end` that closes a clause of an old file statement the converter leaves to a person (`readu ... locked ... end else ... end`)
    // closes no `if`: it stays as it is until the statement itself is written
    // (a closer of the statement's own, not of a block written inside one of its clauses)
    let mut owners: Vec<(usize, usize, Vec<(usize, usize)>, String)> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, clauses, .. } = &s.kind {
            if !clauses.is_empty()
                && matches!(verb.as_str(), "read" | "readu" | "readl" | "readv" | "readvu" | "readvl" | "matread" | "matreadu" | "matreadl" | "write" | "writeu" | "writev" | "delete" | "open")
                && out.iter().any(|d| matches!(d.code, "B0258" | "B0260") && d.start == s.span.start && d.fix.is_none())
            {
                let mut inner: Vec<(usize, usize)> = Vec::new();
                for c in clauses {
                    walk_stmts(&c.body, &mut |x| inner.push((x.span.start, x.span.end)));
                }
                // (why the statement itself is left, when it says: the last statement of its THEN branch, for one)
                let why = out.iter().find(|d| matches!(d.code, "B0258" | "B0260") && d.start == s.span.start && d.fix.is_none()).and_then(|d| d.fix_declined.clone()).unwrap_or_default();
                owners.push((s.span.start, s.span.end, inner, why));
            }
        }
    });
    if !owners.is_empty() {
        for d in out.iter_mut().filter(|d| d.code == "B0240" && d.fix.is_some()) {
            if let Some((_, _, _, why)) = owners.iter().find(|(a, b, inner, _)| d.start >= *a && d.start < *b && !inner.iter().any(|(x, y)| d.start >= *x && d.start < *y)) {
                d.fix = None;
                d.fix_declined = Some(if why.is_empty() { "the statement it closes is left for a person: its closer stays with it".to_string() } else { format!("the statement it closes is left for a person, its closer stays with it ({})", why) });
            }
        }
    }
    // the drop of an `end` before `else` never hands the `else` to the statement above it (convert-safety CS6)
    crate::safedrop::make_safe(info.src, program, &mut out);
    crate::safedrop::block_line_elses(info.src, program, &mut out);
    // DF-27: a statement missing a part it needs (or with one too many) is refused, never dropped (B0147, B0148); a statement that
    // already has an error of its own is left alone
    let misfits = crate::shapes::check(info, program, a, &out);
    out.extend(misfits);
    out.retain(|d| !(d.code == "B0111" && dotted_starts.contains(&d.start)));
    // DF-32 (E3): a statement refused with B0160 carries no other ERROR (the program's name, a bare name in an API program ...);
    // warnings elsewhere are unaffected
    let mut command_spans: Vec<(usize, usize)> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb == "execute" && matches!(items.first(), Some(Item::Kw(k)) if k == "command") {
                command_spans.push((s.span.start, s.span.end));
            }
        }
    });
    if !command_spans.is_empty() {
        out.retain(|d| d.code == "B0160" || d.severity != Severity::Error || !command_spans.iter().any(|(a, b)| d.start >= *a && d.start <= *b));
    }
    out.sort_by(|x, y| x.start.cmp(&y.start).then(x.code.cmp(y.code)));
    out
}
