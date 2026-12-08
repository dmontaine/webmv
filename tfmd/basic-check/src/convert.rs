// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv basic convert PATH... [--write] [--format json|text]`: rewrites every old form of batch 2a that has a mechanical
//! rewrite, and reports (file, line, why) what it leaves alone.  Without `--write` it prints the edits and
//! changes nothing.  Each pass applies the rewrites the checker attached to its errors, then checks the result:
//! a rewrite that makes a program gain a diagnostic of its own (one the program did not have before) is not
//! written, and is reported instead.

use crate::json::J;
use crate::removed::BATCH_CODES;
use crate::*;
use basic_syntax::tables;
use basic_syntax::walk::walk_all_exprs;
use basic_syntax::{parse, BinOp, Expr};
use std::collections::BTreeMap;

/// A second opinion on a rewritten program: the errors the compiler finds (the code generator, beyond the checker).
pub type Validator<'a> = &'a dyn Fn(&str, &str, &Options) -> Vec<Diagnostic>;

#[derive(Clone, Debug)]
pub struct AppliedEdit {
    pub code: &'static str,
    pub line: u32,
    pub col: u32,
    pub description: String,
    pub original: String,
    pub replacement: String,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub code: String,
    pub line: u32,
    pub col: u32,
    pub kind: String,
    pub why: String,
}

#[derive(Debug)]
pub struct FileResult {
    pub file: String,
    pub original: String,
    pub text: String,
    pub edits: Vec<AppliedEdit>,
    pub reports: Vec<Report>,
    /// Errors the program had before and after, by code (what the rewrite did not touch).
    pub errors_before: usize,
    pub errors_after: usize,
    /// The source line of each line of `text` (1-based): what a report's `line` is made from.
    pub line_map: Vec<u32>,
}

fn is_batch(d: &Diagnostic) -> bool {
    BATCH_CODES.contains(&d.code) || positional(d)
}

/// `r<2>` on a record of a described file (B0222's "reads ... by position"): an old form the converter writes by name.
fn positional(d: &Diagnostic) -> bool {
    d.code == "B0222" && d.message.contains(" by position")
}

/// B0116 (an include not found in the project) is the same finding after `$include x` becomes `use x`; only its text names the form.
fn same_finding_renamed(d: &Diagnostic) -> bool {
    d.code == "B0116"
}

/// The diagnostics of `after` that are not in `before` (by code and message), batch codes aside.
fn gained(before: &[Diagnostic], after: &[Diagnostic]) -> Vec<Diagnostic> {
    // a message that names a program's variable or routine names it as it is spelled now: `a.b` and `a_b` are one finding
    let norm = |m: &str| m.replace('.', "_");
    // (an "assigned but never used" warning is not damage: a dotted word set as a member before may be a plain variable after the rename)
    let mut pool: BTreeMap<(&str, String), usize> = BTreeMap::new();
    // (B0241 is the stop on the way: a GOSUB block is made a `local subroutine` first, and that is then written the one way)
    // (B0211 is the warning on a pattern that holds `am`: the converter writes `am` itself for MTH and MTHS - names table T6)
    for d in before.iter().filter(|d| !is_batch(d) && !same_finding_renamed(d) && d.code != "B0150" && d.code != "B0241" && d.code != "B0211") {
        *pool.entry((d.code, norm(&d.message))).or_default() += 1;
    }
    let mut out = Vec::new();
    for d in after.iter().filter(|d| !is_batch(d) && !same_finding_renamed(d) && d.code != "B0150" && d.code != "B0241" && d.code != "B0211") {
        match pool.get_mut(&(d.code, norm(&d.message))) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(d.clone()),
        }
    }
    out
}

/// An old AND / OR whose right side calls a function that may do something other than answer.
fn short_circuit_reports(file: &str, src: &str, opts: &Options) -> Vec<Report> {
    let parsed = parse(src);
    let path = opts.path.clone();
    let a = analysis::analyze(&parsed.program, path.as_deref(), &opts.project);
    let impure = ["rnd", "execute", "readnext", "getlist", "formlist", "sleep", "sendmail", "status", "recordlocked", "caught", "system", "set.status", "iconv"];
    let mut out = Vec::new();
    walk_all_exprs(&parsed.program.body, &mut |_, e| {
        if let Expr::Binary(op @ (BinOp::And | BinOp::Or), _, r, sp) = e {
            let mut risky: Option<String> = None;
            basic_syntax::walk::walk_expr(r, &mut |x| {
                if let Expr::Call(n, _, _) = x {
                    if n.starts_with('@') || a.matrices.contains(n) {
                        return;
                    }
                    if !tables::FUNCTIONS.contains(&n.as_str()) || impure.contains(&n.as_str()) {
                        risky = Some(n.to_uppercase());
                    }
                }
            });
            if let Some(n) = risky {
                out.push(Report {
                    code: "short-circuit".into(),
                    line: sp.line,
                    col: sp.col,
                    kind: "short-circuit".into(),
                    why: format!("the right side of {} calls {}: AND / OR stop at the first answer now, so a side effect of {} may not happen", op.text().to_uppercase(), n, n),
                });
            }
        }
    });
    let _ = file;
    out
}

/// Old code whose MEANING changed in batch 2c although it still compiles: the converter lists each one (it cannot say
/// whether the old behaviour was wanted).  `mod` / `rem` with a negative operand it can see, a PRECISION statement,
/// an ordering comparison with a text literal, and a bare collection key written with capitals.
fn meaning_reports(src: &str) -> Vec<Report> {
    use basic_syntax::lexer::{lex, Tok};
    use basic_syntax::{StmtKind, UnOp};
    let parsed = parse(src);
    let mut out = Vec::new();
    let negative = |e: &Expr| match e {
        Expr::Unary(UnOp::Neg, ..) => true,
        Expr::Num(n, _) => n.starts_with('-'),
        Expr::Paren(x, _) => matches!(&**x, Expr::Unary(UnOp::Neg, ..)),
        _ => false,
    };
    walk_all_exprs(&parsed.program.body, &mut |_, e| match e {
        Expr::Call(n, args, sp) if matches!(n.as_str(), "mod" | "rem") && args.iter().any(negative) => out.push(Report {
            code: "mod-sign".into(),
            line: sp.line,
            col: sp.col,
            kind: "mod / rem sign".into(),
            why: "mod now takes the sign of the divisor (mod(-7, 3) is 2); rem and the old mod took the sign of the dividend (-1): check that this negative operand still gives what the program needs".into(),
        }),
        Expr::Binary(BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge, l, r, sp) => {
            let word = |x: &Expr| matches!(x, Expr::Str(s, _, _) if s.chars().any(|c| c.is_alphabetic()));
            if word(l) || word(r) {
                out.push(Report {
                    code: "text-order".into(),
                    line: sp.line,
                    col: sp.col,
                    kind: "text order".into(),
                    why: "text is ordered by the collation now, the order of a sorted report ('apple' comes before 'Zebra'); it was ordered by character code, capitals first".into(),
                });
            }
        }
        _ => {}
    });
    basic_syntax::walk::walk_stmts(&parsed.program.body, &mut |s| {
        if let StmtKind::Generic { verb, .. } = &s.kind {
            if verb == "precision" {
                out.push(Report {
                    code: "precision".into(),
                    line: s.span.line,
                    col: s.span.col,
                    kind: "PRECISION".into(),
                    why: "PRECISION sets only how many places a computed number SHOWS; arithmetic keeps the full decimal and no longer rounds each step: write round(x, n) where the program relied on the rounding".into(),
                });
            }
        }
    });
    // `collection { userName: 1 }`: the key was folded to lower case before; it keeps the case it is written in now
    let lexed = lex(src);
    for l in &lexed.lines {
        for (i, t) in l.toks.iter().enumerate() {
            if let Tok::Name(n) = &t.tok {
                let bare_key = t.raw != *n
                    && t.raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && i > 0
                    && matches!(&l.toks[i - 1].tok, Tok::P('{') | Tok::P(','))
                    && matches!(l.toks.get(i + 1).map(|x| &x.tok), Some(Tok::P(':')))
                    && l.toks.iter().any(|x| matches!(&x.tok, Tok::Name(w) if w == "collection"));
                if bare_key {
                    out.push(Report {
                        code: "key-case".into(),
                        line: t.span.line,
                        col: t.span.col,
                        kind: "collection key case".into(),
                        why: format!("the bare key {} keeps its case now (it was folded to {}): a program that reads it with c{{'{}'}} must write the key the same way", t.raw, n, n),
                    });
                }
            }
        }
    }
    out
}

fn snippet(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    t.replace('\n', "\\n")
}

/// Convert one source text.  `validator`, when given, must also find no new error in the result.

/// The converter of query sentences (`query::convert`), given by the program that has the query crate: a sentence in, the sentence in the new
/// words out (or why it cannot be).
pub type SentenceHook = fn(&str) -> Result<String, String>;

static SENTENCE_HOOK: std::sync::OnceLock<SentenceHook> = std::sync::OnceLock::new();

/// Installs the sentence converter `convert` uses for the literal sentences of `execute '...'`.
pub fn set_sentence_hook(h: SentenceHook) {
    let _ = SENTENCE_HOOK.set(h);
}

/// The literal sentences of `execute '...'` (and `execute query '...'`) in the new words: quote doubling kept; a sentence built up at run
/// time (`'list ' : name`), a quoted value and `sort()` are never touched; one that cannot be rewritten is reported with its line.
fn convert_execute_literals(text: &str) -> (String, Vec<AppliedEdit>, Vec<Report>) {
    let Some(hook) = SENTENCE_HOOK.get() else { return (text.to_string(), Vec::new(), Vec::new()) };
    let mut out = String::new();
    let mut edits = Vec::new();
    let mut reports = Vec::new();
    for (ln, line) in text.split_inclusive('\n').enumerate() {
        let lower = line.to_ascii_lowercase();
        let mut done = false;
        let mut from = 0;
        while let Some(rel) = lower[from..].find("execute") {
            let at = from + rel;
            let before_ok = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric() && lower.as_bytes()[at - 1] != b'_' && lower.as_bytes()[at - 1] != b'.';
            let mut j = at + "execute".len();
            from = j;
            if !before_ok || lower.as_bytes().get(j).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                continue;
            }
            let skip_ws = |j: &mut usize| {
                while *j < line.len() && (line.as_bytes()[*j] == b' ' || line.as_bytes()[*j] == b'\t') {
                    *j += 1;
                }
            };
            skip_ws(&mut j);
            if lower[j..].starts_with("query") && !lower.as_bytes().get(j + 5).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                j += 5;
                skip_ws(&mut j);
            }
            let Some(&q) = line.as_bytes().get(j) else { continue };
            if q != b'\'' && q != b'"' {
                continue;
            }
            let start = j + 1;
            let mut k = start;
            let mut raw = String::new();
            let mut closed = false;
            while k < line.len() {
                let c = line.as_bytes()[k];
                if c == q {
                    if line.as_bytes().get(k + 1) == Some(&q) {
                        raw.push(q as char);
                        k += 2;
                        continue;
                    }
                    closed = true;
                    break;
                }
                let ch = line[k..].chars().next().unwrap_or(' ');
                raw.push(ch);
                k += ch.len_utf8();
            }
            if !closed {
                continue;
            }
            let mut after = k + 1;
            while after < line.len() && (line.as_bytes()[after] == b' ' || line.as_bytes()[after] == b'\t') {
                after += 1;
            }
            let first = raw.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            let is_sentence = matches!(first.as_str(), "list" | "sort" | "count" | "sum" | "average" | "min" | "max" | "select" | "explain");
            // a sentence built up at run time is never touched; it is reported with its line, to be rewritten by hand
            if line.as_bytes().get(after) == Some(&b':') {
                if is_sentence {
                    reports.push(Report { code: "SENTENCE".into(), line: ln as u32 + 1, col: start as u32 + 1, kind: "query sentence".into(), why: "left as it was: a sentence built from parts; rewrite it by hand".into() });
                }
                continue;
            }
            if !is_sentence {
                continue;
            }
            match hook(&raw) {
                Ok(new) if new != raw => {
                    let doubled = new.replace(q as char, &format!("{0}{0}", q as char));
                    let mut l = String::new();
                    l.push_str(&line[..start]);
                    l.push_str(&doubled);
                    l.push_str(&line[k..]);
                    edits.push(AppliedEdit { code: "SENTENCE", line: ln as u32 + 1, col: start as u32 + 1, description: "the query sentence in the new words".into(), original: raw.clone(), replacement: new });
                    out.push_str(&l);
                    done = true;
                }
                Ok(_) => {}
                Err(why) => reports.push(Report { code: "SENTENCE".into(), line: ln as u32 + 1, col: start as u32 + 1, kind: "query sentence".into(), why: format!("the sentence could not be rewritten: {}", why) }),
            }
            break;
        }
        if !done {
            out.push_str(line);
        }
    }
    (out, edits, reports)
}

/// Does the text show a sign of the new language (a `..` member, `read(file, id)`, a `transaction` block, a row `{ key: v }`)?
/// A program with none is read as an old one: its dotted words are names (`a.b` becomes `a_b`), not members.
fn shows_new_language(src: &str) -> bool {
    // (a catalog does not make a program new: whether its dotted words are names is told by the program's own text, the same with
    // or without a catalog, so a dotted file variable is renamed before the file statements are paired)
    use basic_syntax::lexer::{lex, Tok};
    lex(src).lines.iter().any(|ln| {
        let first_alone = ln.toks.len() == 1 && matches!(&ln.toks[0].tok, Tok::Name(w) if w == "transaction");
        // (a routine closed `end subroutine` / `end function` is written in the current language: its dots are members)
        let closer = ln.toks.len() == 2 && matches!(&ln.toks[0].tok, Tok::Name(w) if w == "end") && matches!(&ln.toks[1].tok, Tok::Name(w) if w == "subroutine" || w == "function");
        first_alone
            || closer
            || ln.toks.iter().enumerate().any(|(i, t)| {
                matches!(t.tok, Tok::Op(".."))
                    // (`read(file, id)` is the function; `obj->read(...)` and `x.read(...)` are a method of an object, not a sign of the new language - CS8)
                    || (matches!(&t.tok, Tok::Name(w) if matches!(w.as_str(), "read" | "read_or_new" | "new"))
                        && !(i > 0 && matches!(&ln.toks[i - 1].tok, Tok::Op("->") | Tok::Op("..") | Tok::P('.')))
                        && ln.toks.get(i + 1).is_some_and(|n| n.tok == Tok::P('(') && !n.space_before))
            })
    })
}

thread_local! {
    static CHECK_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many whole-program checks `convert_source` has run on this thread since `reset_check_runs` (what a test of the converter's
/// work reads: the work must grow with the number of passes and refused rewrites, never with the number of rewrites).
pub fn check_runs() -> usize {
    CHECK_RUNS.with(|c| c.get())
}

pub fn reset_check_runs() {
    CHECK_RUNS.with(|c| c.set(0));
}

fn counted_check(file: &str, src: &str, opts: &Options) -> Vec<Diagnostic> {
    CHECK_RUNS.with(|c| c.set(c.get() + 1));
    check_source(file, src, opts)
}

/// The byte offsets where each line of `t` begins.
fn line_starts(t: &str) -> Vec<usize> {
    let mut v = vec![0];
    for (i, b) in t.bytes().enumerate() {
        if b == b'\n' && i + 1 < t.len() {
            v.push(i + 1);
        }
    }
    v
}

/// The source line of each line of the text after `edits` (`(start, end, replacement length)` in `old`, in order of place) were applied
/// to it, given the source line of each line of `old`.  A line a rewrite wrote says the line the rewrite began at.
fn remap_lines(lm: &[u32], old: &str, new: &str, edits: &[(usize, usize, usize)]) -> Vec<u32> {
    let old_starts = line_starts(old);
    let old_line = |off: usize| -> usize { old_starts.partition_point(|s| *s <= off).saturating_sub(1) };
    // where each edit's replacement begins in the new text, and the shift after it
    let mut news: Vec<(usize, usize, usize, isize)> = Vec::with_capacity(edits.len());
    let mut delta: isize = 0;
    for (s, e, r) in edits {
        let ns = (*s as isize + delta) as usize;
        delta += *r as isize - (*e as isize - *s as isize);
        news.push((ns, *r, *s, delta));
    }
    let mut out = Vec::new();
    for p in line_starts(new) {
        let i = news.partition_point(|n| n.0 <= p);
        let off = if i == 0 {
            p
        } else {
            let (ns, rlen, es, after) = news[i - 1];
            if p < ns + rlen {
                es
            } else {
                (p as isize - after).max(0) as usize
            }
        };
        let l = old_line(off.min(old.len().saturating_sub(1)));
        out.push(lm.get(l).or(lm.last()).copied().unwrap_or(1));
    }
    out
}

/// The line map of a text that kept its line structure (or lost the odd line): the lines it has, the source lines they had.
fn same_lines(lm: &[u32], new: &str) -> Vec<u32> {
    let n = line_starts(new).len();
    (0..n).map(|i| lm.get(i).or(lm.last()).copied().unwrap_or(1)).collect()
}

fn source_line(lm: &[u32], line: u32) -> u32 {
    if line == 0 {
        return 0;
    }
    lm.get(line as usize - 1).copied().unwrap_or(line)
}

/// Does an `open` of the text fill a dotted file variable (`open 'ORDERS' to ORDERS.F`)?  (That is a name, not a member: only
/// the old language writes a dot there.)
fn has_dotted_file_variable(src: &str) -> bool {
    use basic_syntax::lexer::{lex, Tok};
    lex(src).lines.iter().any(|ln| {
        ln.toks.first().is_some_and(|t| matches!(&t.tok, Tok::Name(w) if w.eq_ignore_ascii_case("open")))
            && ln.toks.windows(2).any(|w| matches!(&w[0].tok, Tok::Name(k) if k.eq_ignore_ascii_case("to")) && matches!(&w[1].tok, Tok::Name(v) if v.contains('.')))
    })
}

pub fn convert_source(file: &str, src: &str, opts: &Options, validator: Option<Validator>) -> FileResult {
    // An old program with dotted names, converted with a catalog: its dotted words are names (`ORDERS.F` is a variable) until they are
    // renamed, but a position rename writes members (`order.order_date`).  So it is converted in two phases: first as without a
    // catalog (the dotted names, the OPEN and the file statements, exactly as that conversion does them), then, as the new language,
    // with the catalog (the positions).  A dotted file variable is thereby never left behind by the catalog.
    if opts.catalog.is_some() && !shows_new_language(src) && has_dotted_file_variable(src) {
        let mut plain = opts.clone();
        plain.catalog = None;
        let a = convert_inner(file, src, &plain, None, false);
        let mut b = convert_inner(file, &a.text, opts, validator, true);
        let map_edit = |e: &mut AppliedEdit| e.line = source_line(&a.line_map, e.line);
        b.edits.iter_mut().for_each(map_edit);
        let mut reports: Vec<Report> = b.reports.drain(..).collect();
        for r in &mut reports {
            r.line = source_line(&a.line_map, r.line);
        }
        let keep: Vec<Report> = a.reports.iter().filter(|r| !reports.iter().any(|x| x.code == r.code && x.line == r.line && x.kind == r.kind)).cloned().collect();
        reports.extend(keep);
        reports.sort_by(|x, y| (x.line, x.col, &x.code).cmp(&(y.line, y.col, &y.code)));
        let mut edits = a.edits;
        edits.append(&mut b.edits);
        let line_map: Vec<u32> = b.line_map.iter().map(|l| source_line(&a.line_map, *l)).collect();
        return FileResult { file: file.to_string(), original: src.to_string(), text: b.text, edits, reports, errors_before: a.errors_before, errors_after: b.errors_after, line_map };
    }
    convert_inner(file, src, opts, validator, opts.catalog.is_some())
}

fn convert_inner(file: &str, src: &str, opts: &Options, validator: Option<Validator>, force_new: bool) -> FileResult {
    let mut own = opts.clone();
    own.old_dotted_names = !(force_new || shows_new_language(src));
    own.old_else = true;
    let opts = &own;
    // a variable named `to` / `in` / `for` is renamed before anything reads the program (the language cannot read its assignment)
    let orig = src;
    let (worded, word_edits) = crate::convert7::statement_words(src);
    let src = worded.as_str();
    let before = counted_check(file, src, opts);
    let errors_before = if word_edits.is_empty() { before.iter().filter(|d| d.severity == basic_syntax::codes::Severity::Error).count() } else { check_source(file, orig, opts).iter().filter(|d| d.severity == basic_syntax::codes::Severity::Error).count() };
    let mut text = src.to_string();
    let mut edits: Vec<AppliedEdit> = word_edits;
    let mut last_after = before.clone();
    // the source line of each line of `text` (what every report's line is read from)
    let mut lm: Vec<u32> = (1..=line_starts(src).len() as u32).collect();
    let mut settled = false;

    // acceptable: nothing gained that the program did not already have (by the checker, and by the compiler when given)
    // ... and nothing the rewrite did not touch is in another block than before (CS7: `base` is the text the rewrite starts from and
    // `placed` its edits, so the statements it left alone are found again in `cand`)
    let acceptable = |base: &str, cand: &str, placed: &[(usize, usize, usize)]| -> (bool, Vec<Diagnostic>, Option<String>) {
        let after = counted_check(file, cand, opts);
        let g = gained(&before, &after);
        let _ = &after;
        let legacy = opts.allow_dotted_names || opts.old_dotted_names;
        let structure = crate::structure::changed(base, cand, legacy, placed).or_else(|| crate::structure::adds_ambiguous_else(base, cand, legacy));        (g.is_empty() && structure.is_none(), g, structure)
    };

    // (a rewrite the program refused is tried again in every later pass: it is often accepted once other rewrites have changed the
    // program, e.g. a GOSUB block whose callers were rewritten first)
    let mut refused_why: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for _pass in 0..16 {
        let ds = counted_check(file, &text, opts);
        let fixes: Vec<&Diagnostic> = distinct_fixes(ds.iter().filter(|d| is_batch(d) && d.fix.is_some()));
        let owned: Vec<Diagnostic> = fixes.iter().map(|d| (*d).clone()).collect();
        if owned.is_empty() {
            last_after = ds;
            settled = true;
            break;
        }
        let (cand, applied, placed) = apply_fixes_mapped(&text, &owned);
        if applied == 0 || cand == text {
            last_after = ds;
            settled = true;
            break;
        }
        let (ok, _, _) = acceptable(&text, &cand, &placed);
        if ok {
            let n0 = edits.len();
            record(&mut edits, &text, &owned, &cand);
            for e in &mut edits[n0..] {
                e.line = source_line(&lm, e.line);
            }
            lm = remap_lines(&lm, &text, &cand, &placed);
            text = cand;
            continue;
        }
        // one at a time: keep each rewrite the program can take
        // (by halves: a run of rewrites the program can take is tried with ONE check, so the work is the number of
        // refused rewrites times the log of the number tried, not a whole check per rewrite)
        let mut kept: Vec<Diagnostic> = Vec::new();
        let mut turned_down: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        // (one kind of rewrite at a time: the rewrites of one code belong together - every bare `end` of a program is written or
        // none is - so a kind is tried whole and split only when the program refuses it)
        let mut kinds: Vec<(&'static str, Vec<Diagnostic>)> = Vec::new();
        for d in &owned {
            match kinds.iter_mut().find(|(c, _)| *c == d.code) {
                Some((_, v)) => v.push(d.clone()),
                None => kinds.push((d.code, vec![d.clone()])),
            }
        }
        for (_, group) in &kinds {
            keep_acceptable(&text, group, &mut kept, &mut turned_down, &acceptable, false);
        }
        refused_why.extend(turned_down);
        if kept.is_empty() {
            last_after = ds;
            settled = true;
            break;
        }
        let (t, _, placed) = apply_fixes_mapped(&text, &kept);
        let n0 = edits.len();
        record(&mut edits, &text, &kept, &t);
        for e in &mut edits[n0..] {
            e.line = source_line(&lm, e.line);
        }
        lm = remap_lines(&lm, &text, &t, &placed);
        text = t;
    }
    let mut passes_report: Vec<Report> = Vec::new();
    if !settled {
        passes_report.push(Report {
            code: "passes".into(),
            line: 1,
            col: 1,
            kind: "passes".into(),
            why: "the converter stopped after 16 passes with rewrites still to make: the program changes at every pass; the first lines of it are the place to look".into(),
        });
    }
    let (stext, mut sedits, mut sreports) = convert_execute_literals(&text);
    for e in &mut sedits {
        e.line = source_line(&lm, e.line);
    }
    for r in &mut sreports {
        r.line = source_line(&lm, r.line);
    }
    lm = same_lines(&lm, &stext);
    text = stext;
    edits.extend(sedits);
    // the rewrites the checker has no finding for (it still accepts the old spelling): the `*` comment, `dcount`
    let (t7, mut e7) = crate::convert7::star_comments(&text);
    for e in &mut e7 {
        e.line = source_line(&lm, e.line);
    }
    lm = same_lines(&lm, &t7);
    text = t7;
    edits.extend(e7);
    let (t7, mut e7) = crate::convert7::dcount(&text);
    for e in &mut e7 {
        e.line = source_line(&lm, e.line);
    }
    lm = same_lines(&lm, &t7);
    text = t7;
    edits.extend(e7);
    let after = counted_check(file, &text, opts);
    let _ = last_after;
    let errors_after = after.iter().filter(|d| d.severity == basic_syntax::codes::Severity::Error).count();

    // what is left: the old forms the checker still finds, and the rewrites the program could not take
    let mut reports: Vec<Report> = Vec::new();
    for d in after.iter().filter(|d| is_batch(d) || d.code == "B0160") {
        let why = match (&d.fix, &d.fix_declined) {
            (_, Some(w)) => w.clone(),
            (Some(_), None) => {
                let base = "the rewrite would make the program gain a diagnostic of its own, so it was not applied";
                match refused_why.get(&fix_signature(&text, d)) {
                    Some(w) if w.starts_with('!') => format!("{}, so it was not applied", &w[1..]),
                    Some(w) => format!("{} ({})", base, w),
                    None => base.to_string(),
                }
            }
            (None, None) if d.code == "B0192" => "a person must say whether this was a division or a comment".to_string(),
            (None, None) => "no mechanical rewrite".to_string(),
        };
        reports.push(Report { code: d.code.to_string(), line: d.line, col: d.col, kind: kind_of(d.code).to_string(), why });
    }
    // df50 S8: a `safe function` the checker refuses is listed for a person; `safe` is never removed and a body never rewritten
    for d in after.iter().filter(|d| d.code == "B0274" || d.code == "B0282") {
        reports.push(Report { code: d.code.to_string(), line: d.line, col: d.col, kind: "safe function".into(), why: format!("left as it is (convert never removes `safe` and never rewrites a body): {}", d.message) });
    }
    // a program whose whole purpose is a screen (a position on a screen, a SCREEN dialogue): said once for the program (W0, T14)
    if after.iter().any(|d| d.code == "B0276" && crate::terminal::is_screen_use(&d.message)) {
        reports.push(Report { code: "B0276".into(), line: 1, col: 1, kind: "terminal".into(), why: crate::terminal::SCREEN_PROGRAM.to_string() });
    }
    // the compiler's opinion of the result: an error it finds that the checker does not name (the code generator's own)
    // is reported, not undone: it may have been in the program all along, hidden behind the old forms
    if let Some(v) = validator {
        if text != src && !after.iter().any(|d| d.severity == basic_syntax::codes::Severity::Error) {
            for d in v(file, &text, opts) {
                reports.push(Report { code: d.code.to_string(), line: d.line, col: d.col, kind: "compiler".into(), why: format!("the compiler refuses the converted program: {}", d.message) });
            }
        }
    }
    // a report's line is the line of the program as the person wrote it (names row 13): the converted text's lines are mapped back
    if edits.iter().any(|e| e.code == "B0263") {
        reports.extend(crate::convert7::day_numbers(&text));
    }
    reports.extend(short_circuit_reports(file, &text, opts));
    for r in &mut reports {
        r.line = source_line(&lm, r.line);
    }
    reports.extend(passes_report);
    reports.extend(sreports);
    // a variable named like a file was renamed: said once for each, with its line, so a person can look at the new name
    for e in edits.iter().filter(|e| e.code == "B0228") {
        reports.push(Report {
            code: "B0228".into(),
            line: e.line,
            col: e.col,
            kind: kind_of("B0228").into(),
            why: format!("the variable {} was named like a file; it is {} everywhere in the program now, and its fields are read by name", e.original, e.replacement),
        });
    }
    // (read from the program as it was given: the old `collection {` word that shows a key's case is meant is gone from the rewritten text)
    reports.extend(meaning_reports(orig));
    reports.sort_by(|a, b| (a.line, a.col, &a.code).cmp(&(b.line, b.col, &b.code)));
    FileResult { file: file.to_string(), original: orig.to_string(), text, edits, reports, errors_before, errors_after, line_map: lm }
}

/// Adds to `kept` the rewrites of `slice` the program can take on top of what `kept` holds already.  `known_bad`: the whole
/// slice was tried and refused, so it is split without trying it again.
type Acceptable<'a> = &'a dyn Fn(&str, &str, &[(usize, usize, usize)]) -> (bool, Vec<Diagnostic>, Option<String>);

fn keep_acceptable(text: &str, slice: &[Diagnostic], kept: &mut Vec<Diagnostic>, turned_down: &mut std::collections::HashMap<String, String>, acceptable: Acceptable, known_bad: bool) {
    if slice.is_empty() {
        return;
    }
    if !known_bad {
        let mut trial = kept.clone();
        trial.extend(slice.iter().cloned());
        let (t, n, placed) = apply_fixes_mapped(text, &trial);
        if n == trial.len() {
            let (okk, gg, structure) = acceptable(text, &t, &placed);
            if okk {
                *kept = trial;
                return;
            }
            // (a rewrite that only lost its place to one already kept is not refused: the next pass finds it again)
            if slice.len() == 1 {
                // what the rewrite would have added, for the report: the person is told why it was left
                let mut codes: Vec<&str> = gg.iter().map(|d| d.code).collect();
                codes.dedup();
                let first = gg.first().map(|d| d.message.clone()).unwrap_or_default();
                let why = match (structure, gg.is_empty()) {
                    // (the leading mark: this text is the whole reason, it is not "a diagnostic of its own")
                    (Some(s), true) => format!("!{}", s),
                    (Some(s), false) => format!("!{}; it would also add {}: {}", s, codes.join(", "), first),
                    (None, _) => format!("it would add {}: {}", codes.join(", "), first),
                };
                turned_down.insert(fix_signature(text, &slice[0]), why);
                return;
            }
        } else if slice.len() == 1 {
            return;
        }
    } else if slice.len() == 1 {
        return;
    }
    let (a, b) = slice.split_at(slice.len() / 2);
    keep_acceptable(text, a, kept, turned_down, acceptable, false);
    keep_acceptable(text, b, kept, turned_down, acceptable, false);
}

/// The findings with a fix, each fix (by its edits) once, the first finding that holds it.  Bucketed by the first edit's place, so
/// the work grows with the number of fixes, not with its square.
fn distinct_fixes<'a>(ds: impl Iterator<Item = &'a Diagnostic>) -> Vec<&'a Diagnostic> {
    let mut buckets: std::collections::HashMap<(usize, usize, usize), Vec<usize>> = std::collections::HashMap::new();
    let mut out: Vec<&Diagnostic> = Vec::new();
    for d in ds {
        let Some(f) = &d.fix else { continue };
        let key = f.edits.first().map(|e| (f.edits.len(), e.start, e.end)).unwrap_or((0, 0, 0));
        let b = buckets.entry(key).or_default();
        if b.iter().any(|i| out[*i].fix.as_ref().is_some_and(|g| g.edits == f.edits)) {
            continue;
        }
        b.push(out.len());
        out.push(d);
    }
    out
}

/// What identifies a rewrite across passes (for the report): its code and the lines it changes.
fn fix_signature(text: &str, d: &Diagnostic) -> String {
    let mut s = d.code.to_string();
    if let Some(f) = &d.fix {
        for e in f.edits.iter().take(2) {
            let ls = text.get(..e.start).and_then(|h| h.rfind('\n')).map(|i| i + 1).unwrap_or(0);
            let le = text.get(e.start..).and_then(|t| t.find('\n')).map(|i| e.start + i).unwrap_or(text.len());
            s.push('\u{1}');
            s.push_str(text.get(ls..le).unwrap_or("").trim());
        }
    }
    s
}

fn record(edits: &mut Vec<AppliedEdit>, text: &str, fixes: &[Diagnostic], _result: &str) {
    for d in distinct_fixes(fixes.iter()) {
        let Some(f) = &d.fix else { continue };
        let first = f.edits.first();
        edits.push(AppliedEdit {
            code: d.code,
            line: d.line,
            col: d.col,
            description: f.description.clone(),
            original: first.map(|e| snippet(&text[e.start.min(text.len())..e.end.min(text.len())])).unwrap_or_default(),
            replacement: first.map(|e| snippet(&e.replacement)).unwrap_or_default(),
        });
    }
}

/// The kind of old form a code stands for (the converter's counts are by kind).
pub fn kind_of(code: &str) -> &'static str {
    match code {
        "B0174" => "GOTO",
        "B0175" => "GOSUB",
        "B0176" => "label",
        "B0177" => "comparison spelling",
        "B0178" => "AND / OR spelling",
        "B0179" => "power spelling",
        "B0180" => "CAT",
        "B0181" => "~=",
        "B0182" => "format after a value",
        "B0183" => "CRT / DISPLAY",
        "B0184" => "comment form",
        "B0185" => "ABORT",
        "B0186" => "CHAIN / ENTER",
        "B0187" => "CASE 1",
        "B0188" => "EQUATE",
        "B0189" => "function name",
        "B0190" => "LOCATE",
        "B0191" => "substring / extract",
        "B0192" => "// division",
        "B0198" => "OCONV / ICONV",
        "B0199" => "FMT",
        "B0201" => "matrix (DIM / MAT)",
        "B0202" => "COMMON",
        "B0203" => "@ variable",
        "B0204" => "$INCLUDE / $INSERT",
        "B0205" => "type name",
        "B0207" => "dotted name",
        "B0208" => "count(s, part)",
        "B0209" => "name spelling",
        "B0222" => "positional field",
        "B0228" => "name like a file",
        "B0229" => "reserved name",
        "B0210" => "backslash string",
        "B0236" => "numbered select list",
        "B0238" => "numbered saved list",
        "B0258" => "file statement",
        "B0259" => "exists",
        "B0260" => "lock / transaction",
        "B0261" => "date function",
        "B0262" => "is_empty / is_invalid",
        "B0263" => "$LEGACY_FORMS",
        "B0240" => "bare end",
        "B0007" | "B0275" => "else on its own line",
        "B0241" => "local routine",
        "B0242" => "pure function",
        "B0243" => "parameter mark",
        "B0246" => "catch form",
        "B0252" => "collection / list form",
        "B0254" => "by-reference parameter",
        "B0276" => "terminal",
        "B0148" => "ON for TO",
        "B0159" => "EXECUTE QUERY",
        "B0160" => "EXECUTE COMMAND",
        _ => "other",
    }
}

fn report_json(r: &Report) -> J {
    J::obj(vec![("code", J::s(&r.code)), ("kind", J::s(&r.kind)), ("line", J::Num(r.line as i64)), ("column", J::Num(r.col as i64)), ("message", J::s(&r.why)), ("why", J::s(&r.why))])
}

fn edit_json(e: &AppliedEdit) -> J {
    J::obj(vec![
        ("code", J::s(e.code)),
        ("kind", J::s(kind_of(e.code))),
        ("line", J::Num(e.line as i64)),
        ("column", J::Num(e.col as i64)),
        ("description", J::s(&e.description)),
        ("original", J::s(&e.original)),
        ("replacement", J::s(&e.replacement)),
    ])
}

/// The files a text includes (`$include NAME`, `$insert NAME`) that the project finds.
fn includes_of(src: &str, from_dir: Option<&std::path::Path>, project: &Project) -> Vec<std::path::PathBuf> {
    use basic_syntax::lexer::{lex, Tok};
    let mut out = Vec::new();
    for l in &lex(src).lines {
        for t in &l.toks {
            if let Tok::Dir(n, args) = &t.tok {
                if matches!(n.as_str(), "include" | "insert") {
                    if let Some(p) = project.resolve_include(from_dir, args) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

/// `convert` on the command line (`args` is what follows the word `convert`).
pub fn run(prog: &str, args: &[String], validator: Option<Validator>) -> i32 {
    let mut write = false;
    let mut json = false;
    let mut all = false;
    let mut project: Option<std::path::PathBuf> = None;
    let mut catalog_file: Option<std::path::PathBuf> = None;
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--write" => write = true,
            "--json" => {
                eprintln!("{prog}: --json is retired: use --format json");
                return 2;
            }
            "--format" => {
                i += 1;
                match args.get(i).map(String::as_str) {
                    Some("json") => json = true,
                    Some("text") => json = false,
                    _ => return usage(prog),
                }
            }
            "--data-dir" | "--key-file" => i += 1,
            "--all" => all = true,
            "--project" => {
                i += 1;
                match args.get(i) {
                    Some(d) => project = Some(std::path::PathBuf::from(d)),
                    None => return usage(prog),
                }
            }
            "--catalog" => {
                i += 1;
                match args.get(i) {
                    Some(d) => catalog_file = Some(std::path::PathBuf::from(d)),
                    None => return usage(prog),
                }
            }
            other if other.starts_with("--") => return usage(prog),
            other => paths.push(std::path::PathBuf::from(other)),
        }
        i += 1;
    }
    if paths.is_empty() {
        return usage(prog);
    }
    let mut opts = Options { project: Project::new(project.clone()), ..Default::default() };
    if let Some(cf) = &catalog_file {
        match crate::Catalog::load(cf) {
            Ok(c) => opts.catalog = Some(c),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    }
    let mut results: Vec<FileResult> = Vec::new();
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    // the files to convert, each program after the files it includes (a dotted name its include defines is renamed in both or in neither)
    let mut order: Vec<std::path::PathBuf> = Vec::new();
    {
        let mut seen: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
        fn visit(f: &std::path::Path, opts: &Options, seen: &mut std::collections::HashSet<std::path::PathBuf>, order: &mut Vec<std::path::PathBuf>, depth: usize) {
            let key = std::fs::canonicalize(f).unwrap_or_else(|_| f.to_path_buf());
            if !seen.insert(key) {
                return;
            }
            if depth < 4 {
                if let Some(src) = read_source(f) {
                    for inc in includes_of(&src, f.parent(), &opts.project) {
                        visit(&inc, opts, seen, order, depth + 1);
                    }
                }
            }
            order.push(f.to_path_buf());
        }
        for p in &paths {
            for f in collect_files(p, all) {
                visit(&f, &opts, &mut seen, &mut order, 0);
            }
        }
    }
    {
        for f in order {
            let Some(src) = read_source(&f) else { continue };
            let mut o = opts.clone();
            o.path = Some(f.clone());
            let name = f.to_string_lossy().to_string();
            let r = convert_source(&name, &src, &o, validator);
            if write && r.text != r.original {
                if let Err(e) = std::fs::write(&f, &r.text) {
                    eprintln!("{}: {}", name, e);
                    return 2;
                }
            }
            files.push(f);
            results.push(r);
        }
    }
    // A rename that a program could not take because a file it includes had not been converted yet (the include defines
    // the old dotted name) is tried again once the other files are written: up to three more rounds, while anything changes.
    if write {
        for _round in 0..3 {
            let mut progressed = false;
            for (i, f) in files.iter().enumerate() {
                if !results[i].reports.iter().any(|r| r.code == "B0207") {
                    continue;
                }
                let Some(src) = read_source(f) else { continue };
                let mut o = opts.clone();
                o.path = Some(f.clone());
                let name = f.to_string_lossy().to_string();
                let mut r = convert_source(&name, &src, &o, validator);
                if r.text != src {
                    if let Err(e) = std::fs::write(f, &r.text) {
                        eprintln!("{}: {}", name, e);
                        return 2;
                    }
                    progressed = true;
                }
                // one result per file: the first round's findings plus what this round did, and the reports of the last
                // (this round read the text the first round wrote: its lines go back through the first round's map to the source)
                let first_map = results[i].line_map.clone();
                for rep in &mut r.reports {
                    rep.line = source_line(&first_map, rep.line);
                }
                for e in &mut r.edits {
                    e.line = source_line(&first_map, e.line);
                }
                r.line_map = r.line_map.iter().map(|l| source_line(&first_map, *l)).collect();
                let prev = std::mem::replace(&mut results[i].edits, Vec::new());
                r.edits.splice(0..0, prev);
                r.original = results[i].original.clone();
                r.errors_before = results[i].errors_before;
                results[i] = r;
            }
            if !progressed {
                break;
            }
        }
    }
    let mut by_kind: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
    let (mut changed, mut n_edits, mut n_reports) = (0, 0, 0);
    for r in &results {
        if r.text != r.original {
            changed += 1;
        }
        for e in &r.edits {
            by_kind.entry(kind_of(e.code)).or_default().0 += 1;
            n_edits += 1;
        }
        for rep in &r.reports {
            let k: &'static str = match rep.kind.as_str() {
                "short-circuit" => "short-circuit AND / OR",
                "mod / rem sign" => "mod / rem sign",
                "text order" => "text order",
                "PRECISION" => "PRECISION",
                "collection key case" => "collection key case",
                _ => kind_of(&rep.code),
            };
            by_kind.entry(k).or_default().1 += 1;
            n_reports += 1;
        }
    }
    let mut out = String::new();
    if json {
        let files: Vec<J> = results
            .iter()
            .map(|r| {
                J::obj(vec![
                    ("file", J::s(&r.file)),
                    ("changed", J::Bool(r.text != r.original)),
                    ("written", J::Bool(write && r.text != r.original)),
                    ("errors_before", J::Num(r.errors_before as i64)),
                    ("errors_after", J::Num(r.errors_after as i64)),
                    ("edits", J::Arr(r.edits.iter().map(edit_json).collect())),
                    ("reports", J::Arr(r.reports.iter().map(report_json).collect())),
                ])
            })
            .collect();
        let kinds: Vec<(String, J)> = by_kind.iter().map(|(k, (e, r))| (k.to_string(), J::obj(vec![("rewritten", J::Num(*e as i64)), ("reported", J::Num(*r as i64))]))).collect();
        out.push_str(
            &J::obj(vec![
                ("write", J::Bool(write)),
                ("files", J::Arr(files)),
                (
                    "summary",
                    J::obj(vec![
                        ("files", J::Num(results.len() as i64)),
                        ("files_changed", J::Num(changed as i64)),
                        ("rewrites", J::Num(n_edits as i64)),
                        ("reported", J::Num(n_reports as i64)),
                        ("by_kind", J::Obj(kinds)),
                    ]),
                ),
            ])
            .pretty(),
        );
        out.push('\n');
    } else {
        for r in &results {
            for e in &r.edits {
                out.push_str(&format!("{}:{}:{}: {}: {} -> {}\n", r.file, e.line, e.col, e.description, e.original, e.replacement));
            }
            for rep in &r.reports {
                out.push_str(&format!("{}:{}:{}: not rewritten [{}] {}: {}\n", r.file, rep.line, rep.col, rep.code, rep.kind, rep.why));
            }
        }
        out.push_str(&format!(
            "{} file(s), {} rewrite(s){}, {} item(s) left for a person\n",
            results.len(),
            n_edits,
            if write { format!(", {} file(s) written", changed) } else { " (nothing written: add --write)".to_string() },
            n_reports
        ));
        for (k, (e, r)) in &by_kind {
            out.push_str(&format!("  {:<24} rewritten {:>5}   left {:>5}\n", k, e, r));
        }
    }
    {
        use std::io::Write;
        let so = std::io::stdout();
        let mut lock = so.lock();
        let _ = lock.write_all(out.as_bytes());
        let _ = lock.flush();
    }
    // (exit 0 also with reports: the answer lists what is left for a person; names row 12)
    0
}

fn usage(prog: &str) -> i32 {
    eprintln!("usage: {prog} convert [--write] [--format json|text] [--all] [--project DIR] [--catalog FILE] PATH...");
    2
}
