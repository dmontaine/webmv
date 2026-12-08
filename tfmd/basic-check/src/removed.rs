// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Batch 2a: the spellings and statements the language no longer has, each a compile error that names the
//! replacement, with the mechanical rewrite attached as a fix (the converter applies it) or the reason there
//! is none; and the new compile-time checks (duplicate CASE values, code after RETURN, a function that can
//! end without RETURN, a constant condition, a FOR variable assigned in its loop).

use crate::analysis::{root_name, target_indexes, Analysis};
use crate::checks::mk;
use crate::consts;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::SourceInfo;
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::walk::{walk_all_exprs, walk_expr, walk_stmts};
use basic_syntax::*;
use std::collections::BTreeSet;

/// The codes of the batch: what `wmv basic convert` acts on and counts.
pub const BATCH_CODES: &[&str] = &[
    "B0174", "B0175", "B0176", "B0177", "B0178", "B0179", "B0180", "B0181", "B0182", "B0183", "B0184", "B0185", "B0186", "B0187", "B0188", "B0189", "B0190", "B0191", "B0192",
    // batch 2b
    "B0198", "B0199", "B0201", "B0202", "B0203", "B0204", "B0205", "B0207",
    // names stage 3: the old pattern test `x matches '3A'` is the function `matches(x, '3A')`
    "B0233",
    // names stage 4: `local subroutine` -> `subroutine ... end subroutine` with its `shared` line, `pure` -> `safe`, `byval` dropped, `catch name` -> `catch 'name' as err`
    "B0240", "B0241", "B0242", "B0243", "B0246", "B0252", "B0254",
    // convert-safety: an `else` on its own line after a one-line `if` is written as a block
    "B0275",
    // batch 2c
    "B0208", "B0209", "B0210",
    // names stage 2 part B: `open` / `read x from f, id` / `delete ... else`, `exists`, locks and `begin transaction`, `date_add` ..., `is_empty`, `$legacy_forms`
    "B0258", "B0259", "B0260", "B0261", "B0262", "B0263",
    // names stage 7: a variable named like a word of the language gains `_`, one named like a file `_rec`
    "B0228", "B0229",
    // a numbered select list / saved list: rewritten where it is walked at once, listed with its line everywhere else
    "B0236", "B0238",
    // W0: terminal input and screens have no rewrite; each use is listed for a person (kind `terminal`)
    "B0276",
    // DF-27: ON in an OS or sequential write is written TO (B0147, a missing part, has no rewrite: a person says what is meant)
    "B0148",
    // DF-32: `execute query VALUE` is `execute VALUE`.  (B0160, `execute command`, is NOT here: convert lists it, a person writes the call)
    "B0159",
];

pub(crate) fn removed_diag(file: &str, span: Span, code: &'static str, severity: Severity, msg: String, desc: &str, edits: impl Into<std::sync::Arc<[Edit]>>, why: Option<String>) -> Diagnostic {
    let edits: std::sync::Arc<[Edit]> = edits.into();
    let mut d = mk(file, span, code, severity, msg);
    if !edits.is_empty() {
        d.fix = Some(Fix { description: desc.to_string(), edits });
    } else {
        d.fix_declined = why;
    }
    d
}

/// The rewrite of `execute query VALUE ...` (DF-32, E4): the word QUERY and the white space after it, up to the value, on one line -
/// and nothing else.  No rewrite (and why) when the word is not found where the keyword stands, or the result would be a statement of
/// its own error (E5: `execute query 'x' capturing`).
fn execute_query_fix(src: &str, verb_end: usize, items: &[Item]) -> (Vec<Edit>, String) {
    let b = src.as_bytes();
    let blank = |c: u8| c == b' ' || c == b'\t';
    let mut p = verb_end;
    while p < b.len() && blank(b[p]) {
        p += 1;
    }
    let word = src.get(p..p + 5).unwrap_or("");
    let after = b.get(p + 5).copied();
    if !word.eq_ignore_ascii_case("query") || after.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
        return (vec![], "the word QUERY is not written next to EXECUTE on its line".to_string());
    }
    let mut q = p + 5;
    while q < b.len() && blank(b[q]) {
        q += 1;
    }
    if q >= b.len() || b[q] == b'\n' || b[q] == b'\r' {
        return (vec![], "the value does not follow QUERY on the same line".to_string());
    }
    if crate::shapes::misfit_items("execute", &items[1..], false).is_some() {
        return (vec![], "the statement has a second defect of its own: without QUERY it would be refused as a statement missing a part, so QUERY was not removed".to_string());
    }
    (vec![Edit { start: p, end: q, replacement: String::new() }], String::new())
}

fn text<'a>(src: &'a str, e: &Expr) -> &'a str {
    src.get(e.span().start..e.span().end).unwrap_or("")
}

/// The source of `e` as an operand: bracketed unless it is already one piece.
pub(crate) fn operand(src: &str, e: &Expr) -> String {
    match e {
        Expr::Name(..) | Expr::Num(..) | Expr::Str(..) | Expr::Call(..) | Expr::Paren(..) | Expr::Field(..) | Expr::At(..) | Expr::Substr(..) => text(src, e).to_string(),
        _ => format!("({})", text(src, e)),
    }
}

/// Does a statement list always leave the routine (RETURN, STOP, THROW on every path)?
fn exits(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_exits)
}

fn stmt_exits(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Generic { verb, clauses, items } => match verb.as_str() {
            "return" => !items.iter().any(|i| matches!(i, Item::Kw(k) if k == "to")),
            "stop" | "throw" | "abort" | "quit" => true,
            // IF, or any statement with a THEN and an ELSE (`writeseq ... then return 1 else return 0`): both ways leave
            _ => {
                let then = clauses.iter().find(|c| c.kind == ClauseKind::Then);
                let els = clauses.iter().find(|c| c.kind == ClauseKind::Else);
                matches!((then, els), (Some(t), Some(e)) if exits(&t.body) && exits(&e.body))
            }
        },
        StmtKind::Case { arms, leading, .. } => {
            exits(leading) || (arms.iter().any(|a| a.tests.iter().any(|t| matches!(t, CaseTest::Else))) && arms.iter().all(|a| exits(&a.body)))
        }
        StmtKind::Try { body, catches, finally } => finally.as_ref().is_some_and(|f| exits(f)) || (exits(body) && catches.iter().all(|c| exits(&c.body))),
        StmtKind::Block { verb, body, .. } if verb == "loop" => {
            // a LOOP with no WHILE / UNTIL of its own and no EXIT LOOP never falls out of the bottom
            let mut leaves = false;
            walk_stmts(body, &mut |x| {
                if let StmtKind::Generic { verb, .. } = &x.kind {
                    if verb == "while" || verb == "until" || verb == "exit" {
                        leaves = true;
                    }
                }
            });
            !leaves
        }
        _ => false,
    }
}

fn is_const_cond(e: &Expr) -> bool {
    matches!(e, Expr::Num(..) | Expr::Str(..)) || matches!(e, Expr::At(n, _) | Expr::Name(n, _) if n == "true" || n == "false")
}

pub fn check(info: &SourceInfo, parsed: &Parsed, a: &Analysis) -> Vec<Diagnostic> {
    let file = info.file;
    let src = info.src;
    let program = &parsed.program;
    let mut out: Vec<Diagnostic> = Vec::new();

    // ---- the old spellings the reader recorded (operators, comment forms)
    for r in &parsed.removed {
        let sev = if r.warning { Severity::Warning } else { Severity::Error };
        let edits: Vec<Edit> = r.edits.iter().map(|e| Edit { start: e.start, end: e.end, replacement: e.replacement.clone() }).collect();
        let desc = match r.edits.as_slice() {
            [e] if e.replacement.trim().len() <= 40 && !e.replacement.contains('\n') => format!("write `{}`", e.replacement.trim()),
            _ => "write the one spelling the language has now".to_string(),
        };
        out.push(removed_diag(file, r.span, r.code, sev, r.message.clone(), &desc, edits, r.why_not.clone()));
    }

    // ---- GOTO, GOSUB, labels
    out.extend(crate::jumps::check(info, program, a));

    // does the program use pages, headings or print units?  CRT and PRINT only differ there.
    let mut print_units = false;
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if matches!(verb.as_str(), "heading" | "footing" | "page" | "printer" | "setpu" | "getpu" | "printer.setting") || (verb == "print" && items.iter().any(|i| matches!(i, Item::Kw(k) if k == "on"))) {
                print_units = true;
            }
        }
    });
    let cmap: consts::ConstMap = a.equates.iter().filter_map(|(n, e)| e.as_ref().map(|e| (n.clone(), e.clone()))).collect();

    // ---- statements
    walk_stmts(&program.body, &mut |s| {
        let StmtKind::Generic { verb, items, clauses } = &s.kind else { return };
        let sp = s.span;
        let verb_end = sp.start + verb.len();
        // the finding is the statement word; the rewrite may take the whole statement
        let vsp = Span { end: verb_end, ..sp };
        let verb_edit = |new: &str| vec![Edit { start: sp.start, end: verb_end, replacement: new.to_string() }];
        match verb.as_str() {
            "crt" | "display" => {
                let why = print_units.then(|| "the program uses headings, pages or print units, where CRT and PRINT go to different places".to_string());
                let edits = if why.is_some() { vec![] } else { verb_edit("print") };
                out.push(removed_diag(file, vsp, "B0183", Severity::Error, format!("{} is removed: write print (one output statement); `wmv basic convert` rewrites it", verb.to_uppercase()), "write print", edits, why));
            }
            "abort" => out.push(removed_diag(
                file,
                vsp,
                "B0185",
                Severity::Error,
                "ABORT is removed: write stop (end the run, with its message) or throw (an error a TRY can catch); `wmv basic convert` rewrites it as stop".into(),
                "write stop",
                verb_edit("stop"),
                None,
            )),
            "chain" | "enter" => out.push(removed_diag(
                file,
                vsp,
                "B0186",
                Severity::Error,
                format!("{} is removed: write call (and return, stop or throw to leave); `wmv basic convert` lists it for a person to change", verb.to_uppercase()),
                "",
                vec![],
                Some(format!("{} hands the run to another program and never comes back: whether CALL fits depends on the program", verb.to_uppercase())),
            )),
            // DF-32: `execute query VALUE ...` is `execute VALUE ...`; `execute command NAME with ARGS` is `call NAME(ARGS)` (a person writes it)
            "execute" => match items.first() {
                Some(Item::Kw(k)) if k == "query" => {
                    let (edits, why) = execute_query_fix(src, verb_end, items);
                    let why = if edits.is_empty() { Some(why) } else { None };
                    out.push(removed_diag(file, vsp, "B0159", Severity::Error, crate::shapes::EXECUTE_QUERY_REMOVED.to_string(), "write execute 'sentence'", edits, why));
                }
                Some(Item::Kw(k)) if k == "command" => out.push(removed_diag(
                    file,
                    vsp,
                    "B0160",
                    Severity::Error,
                    crate::shapes::EXECUTE_COMMAND_REMOVED.to_string(),
                    "",
                    vec![],
                    Some("EXECUTE COMMAND ran a program by name with arguments: call passes them by reference and has no CAPTURING or RETURNING, so what fits depends on the program".to_string()),
                )),
                _ => {}
            },
            "equate" => {
                // EQUATE name TO value [, name TO value]: CONST when every value is a constant expression
                let mut parts: Vec<(String, &Expr)> = Vec::new();
                let mut ok = true;
                let mut why = String::new();
                let mut i = 0;
                while i < items.len() {
                    match (items.get(i), items.get(i + 1), items.get(i + 2)) {
                        (Some(Item::Expr(Expr::Name(n, _))), Some(Item::Kw(k)), Some(Item::Expr(v))) if k == "to" => {
                            match consts::eval(v, &cmap) {
                                Ok(_) => parts.push((n.clone(), v)),
                                Err(e) => {
                                    ok = false;
                                    why = format!("the value of {} is not a constant ({}): an EQUATE that stands for a variable or an expression with variables is a textual alias", n.to_uppercase(), e);
                                }
                            }
                            i += 3;
                        }
                        (Some(Item::Comma), _, _) => i += 1,
                        _ => {
                            ok = false;
                            why = "the EQUATE is not of the form name TO value".into();
                            break;
                        }
                    }
                }
                let (ind, first) = crate::jumps::line_indent(src, sp.start);
                let shared = !first && parts.len() > 1;
                let (edits, why) = if ok && !parts.is_empty() && !shared && clauses.is_empty() {
                    let lines: Vec<String> = parts.iter().map(|(n, v)| format!("const {} = {}", n, text(src, v))).collect();
                    (vec![Edit { start: sp.start, end: sp.end, replacement: lines.join(&format!("\n{}", ind)) }], None)
                } else if shared {
                    (vec![], Some("several names on a line that holds other statements".to_string()))
                } else {
                    (vec![], Some(why))
                };
                out.push(removed_diag(file, vsp, "B0188", Severity::Error, "EQUATE is removed: write CONST name = value (a constant); `wmv basic convert` rewrites an EQUATE whose value is a constant".into(), "write CONST", edits, why));
            }
            "locate" => {
                let msg = "LOCATE is removed: write find(list, value) for the position (0 when absent) or insert_sorted(list, value, order); `wmv basic convert` rewrites the forms it can".to_string();
                let (edits, why) = locate_fix(src, program, s, items, clauses);
                out.push(removed_diag(file, vsp, "B0190", Severity::Error, msg, "write find(list, value)", edits, why));
            }
            _ => {}
        }
    });

    // ---- CASE: the default written as a constant, duplicate values
    walk_stmts(&program.body, &mut |s| {
        let StmtKind::Case { subject, arms, .. } = &s.kind else { return };
        if subject.is_none() {
            for arm in arms {
                if let [CaseTest::Bool(e)] = arm.tests.as_slice() {
                    let always = match e {
                        Expr::Num(n, _) => n.parse::<f64>().is_ok_and(|x| x != 0.0),
                        Expr::At(n, _) | Expr::Name(n, _) => n == "true",
                        _ => false,
                    };
                    if always {
                        out.push(removed_diag(
                            file,
                            e.span(),
                            "B0187",
                            Severity::Error,
                            "CASE with a constant that is always true is removed: write CASE ELSE for the default; `wmv basic convert` rewrites it".into(),
                            "write CASE ELSE",
                            vec![Edit { start: e.span().start, end: e.span().end, replacement: "else".into() }],
                            None,
                        ));
                    }
                }
            }
        } else {
            let mut seen: BTreeSet<String> = BTreeSet::new();
            for arm in arms {
                for t in &arm.tests {
                    if let CaseTest::Value(e) = t {
                        let key = match e {
                            Expr::Num(n, _) => Some(format!("n:{}", n.trim_start_matches('0').trim_end_matches('0').trim_end_matches('.'))),
                            Expr::Str(s, _, _) => Some(format!("s:{}", s)),
                            _ => None,
                        };
                        if let Some(k) = key {
                            if !seen.insert(k) {
                                out.push(mk(file, e.span(), "B0193", Severity::Error, format!("the value {} is already tested by an earlier CASE of this BEGIN CASE, so this one can never run", text(src, e))));
                            }
                        }
                    }
                }
            }
        }
    });

    // ---- expressions: function names, substrings
    let user_defined = |n: &str| a.functions.contains(n) || a.matrices.contains(n) || a.declared.contains(n);
    let list_vars = crate::analysis::list_names(&program.body);
    let mut substr_targets: BTreeSet<usize> = BTreeSet::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::Substr(_, _, sp), .. } = &s.kind {
            substr_targets.insert(sp.start);
        }
    });
    walk_all_exprs(&program.body, &mut |_, e| match e {
        Expr::Call(name, args, sp) if !name.starts_with('@') && !user_defined(name) => {
            let nm = name.as_str();
            let name_end = sp.start + nm.len();
            let rename = |to: &str| vec![Edit { start: sp.start, end: name_end, replacement: to.to_string() }];
            let msg = |to: &str, how: &str| format!("{}() is removed: write {}; `wmv basic convert` {}", nm.to_uppercase(), to, how);
            let bump = |code: &'static str, m: String, desc: &str, edits: Vec<Edit>, why: Option<String>, out: &mut Vec<Diagnostic>| out.push(removed_diag(file, *sp, code, Severity::Error, m, desc, edits, why));
            match (nm, args.len()) {
                ("minimum", _) | ("maximum", _) | ("length", _) | ("jsonparse", _) | ("getenv", _) => {
                    let to = tables::REMOVED_FUNCTIONS_2A.iter().find(|(n, _)| n == &nm).map(|(_, t)| *t).unwrap_or("");
                    bump("B0189", msg(&format!("{}(...)", to), "rewrites it"), "use the one name", rename(to), None, &mut out);
                }
                // batch 2c: one remainder function; the result takes the sign of the divisor (`rem` took the dividend's)
                ("rem", 2) => bump(
                    "B0189",
                    "REM() is removed: write mod(a, b), the one remainder function (its result takes the sign of the divisor: mod(-7, 3) is 2, where rem gave -1); `wmv basic convert` rewrites it and lists each one with a negative operand".into(),
                    "write mod",
                    rename("mod"),
                    None,
                    &mut out,
                ),
                // batch 2c: count(x, mark) counts elements; the old count(s, part) is occurrences(s, part)
                ("count", 2) if !matches!(&args[1], Expr::Name(m, _) if matches!(m.as_str(), "fm" | "vm" | "sm" | "tm")) => bump(
                    "B0208",
                    "COUNT(s, part) counted the occurrences of part and is removed: write occurrences(s, part); count(x, mark) now counts the elements of x split at the mark fm, vm, sm or tm (n, where occurrences of the mark is n - 1); `wmv basic convert` rewrites it".into(),
                    "write occurrences",
                    rename("occurrences"),
                    None,
                    &mut out,
                ),
                ("swap", 3) | ("change", 3) => bump("B0189", msg("replace(s, old, new)", "rewrites it"), "write replace", rename("replace"), None, &mut out),
                ("change", _) => bump("B0189", msg("replace(s, old, new)", "lists it for a person to change"), "", vec![], Some("CHANGE with a count and a start has no 3-argument form".into()), &mut out),
                ("replace", 5) => bump("B0189", "the 5-argument REPLACE is removed: write replace_at(s, f, v, sv, new); `wmv basic convert` rewrites it".into(), "write replace_at", rename("replace_at"), None, &mut out),
                ("div", 2) => {
                    let t = format!("({} / {})", operand(src, &args[0]), operand(src, &args[1]));
                    bump("B0189", msg("a / b for an exact quotient (idiv(a, b) for the whole part)", "rewrites it as a / b"), "write a / b", vec![Edit { start: sp.start, end: sp.end, replacement: t }], None, &mut out);
                }
                ("pwr", 2) => {
                    let t = format!("({} ** {})", operand(src, &args[0]), operand(src, &args[1]));
                    bump("B0189", msg("a ** b", "rewrites it"), "write a ** b", vec![Edit { start: sp.start, end: sp.end, replacement: t }], None, &mut out);
                }
                ("sortl", _) | ("sorts", _) | ("dsort", _) => bump(
                    "B0189",
                    msg("sort(list, order) with a named order ('text', 'number', 'code', each with .desc)", "lists it for a person to change"),
                    "",
                    vec![],
                    Some("the order of this sort is not named: choose 'text', 'number' or 'code' (with .desc to reverse)".into()),
                    &mut out,
                ),
                ("extract", 4) => {
                    let zero = |e: &Expr| matches!(e, Expr::Num(n, _) if n == "0");
                    let mut idx: Vec<String> = vec![text(src, &args[1]).to_string()];
                    if !(zero(&args[2]) && zero(&args[3])) {
                        idx.push(text(src, &args[2]).to_string());
                        if !zero(&args[3]) {
                            idx.push(text(src, &args[3]).to_string());
                        }
                    }
                    let t = format!("{}<{}>", operand(src, &args[0]), idx.join(", "));
                    bump("B0191", "EXTRACT() is removed: write s<f, v, sv>; `wmv basic convert` rewrites it".into(), "write the <> form", vec![Edit { start: sp.start, end: sp.end, replacement: t }], None, &mut out);
                }
                ("locate", _) => bump(
                    "B0190",
                    "the LOCATE function is removed: write find(list, value) or insert_sorted(list, value, order); `wmv basic convert` lists it for a person to change".into(),
                    "",
                    vec![],
                    Some("the LOCATE function's position and order need a person".into()),
                    &mut out,
                ),
                _ => {}
            }
        }
        // `order.lines[2]`, `x..parts[1]`, `rows[1][2]`: a position in a list or in a group's rows, not the removed substring
        Expr::Substr(base, args, sp) if args.len() == 1 && matches!(&**base, Expr::Dot(..) | Expr::Member(..) | Expr::Substr(..) | Expr::Coll(..)) && !substr_targets.contains(&sp.start) => {
            let _ = sp;
        }
        // `l[2]` of a name the program holds only lists in: a position (names row 12)
        Expr::Substr(base, args, _) if args.len() == 1 && matches!(&**base, Expr::Name(n, _) if list_vars.contains(n)) => {}
        Expr::Substr(base, args, sp) if !substr_targets.contains(&sp.start) => {
            let b = operand(src, base);
            let (t, why): (Option<String>, Option<String>) = match args.as_slice() {
                [n] => (Some(format!("right({}, {})", b, text(src, n))), None),
                [st, n] if matches!(st, Expr::Num(x, _) if x == "1") => (Some(format!("left({}, {})", b, text(src, n))), None),
                [st, n] => (Some(format!("mid({}, {}, {})", b, text(src, st), text(src, n))), None),
                [d, i, n] if !matches!(n, Expr::Star(_)) => (Some(format!("field({}, {}, {}, {})", b, text(src, d), text(src, i), text(src, n))), None),
                _ => (None, Some("a substring that runs to the end of a delimited field has no function form".into())),
            };
            let shown = match args.len() {
                1 => "right(s, n)",
                2 => "left(s, n) or mid(s, start, n)",
                _ => "field(s, delimiter, i, n)",
            };
            let edits = t.map(|t| vec![Edit { start: sp.start, end: sp.end, replacement: t }]).unwrap_or_default();
            out.push(removed_diag(file, *sp, "B0191", Severity::Error, format!("the substring s[...] is removed: write {}; `wmv basic convert` rewrites it", shown), "write the function", edits, why));
        }
        _ => {}
    });

    // ---- code after RETURN / STOP / THROW in one block
    fn after_exit(stmts: &[Stmt], file: &str, out: &mut Vec<Diagnostic>) {
        let mut dead = false;
        for s in stmts {
            if matches!(s.kind, StmtKind::Label(_) | StmtKind::Routine { .. }) {
                dead = false;
            } else if dead && !matches!(s.kind, StmtKind::Comment { .. } | StmtKind::Directive { .. } | StmtKind::Error { .. } | StmtKind::Const { .. } | StmtKind::Enum { .. }) {
                if !matches!(&s.kind, StmtKind::Generic { verb, .. } if verb == "end") {
                    out.push(mk(file, s.span, "B0194", Severity::Warning, "this statement can never run: the statement above leaves the block (RETURN, STOP or THROW)"));
                }
                dead = false;
            }
            if let StmtKind::Generic { verb, items, clauses } = &s.kind {
                if clauses.is_empty() && matches!(verb.as_str(), "return" | "stop" | "throw") && !items.iter().any(|i| matches!(i, Item::Kw(k) if k == "to")) {
                    dead = true;
                }
            }
        }
    }
    fn blocks(stmts: &[Stmt], file: &str, out: &mut Vec<Diagnostic>) {
        after_exit(stmts, file, out);
        for s in stmts {
            for b in basic_syntax::walk::child_blocks(s) {
                blocks(b, file, out);
            }
        }
    }
    blocks(&program.body, file, &mut out);

    // ---- a function whose path can end without RETURN
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Routine { kind, name, body, prefix, .. } = &s.kind {
            if kind == "function" && !name.is_empty() && !prefix.iter().any(|p| p == "public" || p == "private") && !exits(body) {
                out.push(mk(file, s.span, "B0195", Severity::Error, format!("the function {} can reach its end without a return: a function returns a value on every path (a `return` before `end function`)", name.to_uppercase())));
            }
        }
    });
    if let Some(Stmt { kind: StmtKind::Header { kind, name, .. }, span, .. }) = program.body.iter().find(|s| matches!(s.kind, StmtKind::Header { .. })) {
        if kind == "function" {
            let main: Vec<Stmt> = program.body.iter().filter(|s| !matches!(s.kind, StmtKind::Routine { .. } | StmtKind::Header { .. })).cloned().collect();
            if !exits(&main) {
                out.push(mk(file, *span, "B0195", Severity::Error, format!("the function {} can reach its end without a return: a function returns a value on every path", name.to_uppercase())));
            }
        }
    }

    // ---- a condition that is a constant; the FOR variable assigned inside its loop
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Generic { verb, items, .. } if matches!(verb.as_str(), "if" | "while" | "until") => {
            if let Some(Item::Expr(e)) = items.first() {
                if is_const_cond(e) {
                    out.push(mk(file, e.span(), "B0196", Severity::Warning, format!("the condition {} never changes: the test is always the same", text(src, e))));
                }
            }
        }
        StmtKind::Block { verb, items, body, .. } if verb == "for" => {
            if let Some(v) = for_var(items) {
                walk_stmts(body, &mut |x| {
                    let hit = match &x.kind {
                        StmtKind::Assign { target, .. } => root_name(target) == Some(v.as_str()) && matches!(target, Expr::Name(..)),
                        StmtKind::Generic { verb, items, .. } => tables::verb(verb).is_some_and(|vb| {
                            target_indexes(vb, items).iter().any(|i| matches!(&items[*i], Item::Expr(Expr::Name(n, _)) if *n == v))
                        }),
                        _ => false,
                    };
                    if hit {
                        out.push(mk(file, x.span, "B0197", Severity::Warning, format!("{} is the FOR variable of the loop around this statement: assigning it changes the sequence of the loop", v.to_uppercase())));
                    }
                });
            }
        }
        _ => {}
    });

    // between / in compare like with like: nothing more is known at compile time without the catalog
    let _ = walk_expr;
    // batch 2b: format and parse, @ variables, USE, matrices and COMMON, one type vocabulary
    out.extend(crate::batch2b::check(info, parsed, a));
    // names stage 2 part B: the old file, lock, date and test forms
    out.extend(crate::oldforms::check(info, parsed, a));
    out
}

/// The rewrite of one LOCATE statement into `find`, or why there is none.
fn locate_fix(src: &str, program: &Program, s: &Stmt, items: &[Item], clauses: &[Clause]) -> (Vec<Edit>, Option<String>) {
    let no = |why: &str| (Vec::new(), Some(why.to_string()));
    let kw = |k: &str| items.iter().position(|i| matches!(i, Item::Kw(w) if w == k));
    let expr_at = |i: usize| match items.get(i) {
        Some(Item::Expr(e)) => Some(e),
        _ => None,
    };
    let (Some(search), Some(in_at)) = (items.iter().find_map(|i| if let Item::Expr(e) = i { Some(e) } else { None }), kw("in")) else {
        return no("the LOCATE is not of the form LOCATE value IN list");
    };
    let Some(list) = expr_at(in_at + 1) else { return no("the list is missing") };
    if kw("before").is_some() {
        return no("LOCATE ... BEFORE is not a form the converter knows");
    }
    if let Some(b) = kw("by") {
        match expr_at(b + 1) {
            Some(Expr::Str(..)) => {}
            _ => return no("the sort code is not a constant: write find(list, value) for a search, or insert_sorted(list, value, order) with a named order"),
        }
    }
    let pos = kw("setting").and_then(|k| expr_at(k + 1));
    let mark = match list {
        Expr::Field(_, a, _) if a.len() == 1 => ", @vm",
        Expr::Field(_, a, _) if a.len() == 2 => ", @sm",
        Expr::Field(..) => return no("the list is a field of a field of a field"),
        _ => "",
    };
    let find = format!("find({}, {}{})", text(src, list), text(src, search), mark);
    let last = items.iter().rev().find_map(|i| if let Item::Expr(e) = i { Some(e) } else { None });
    let Some(last) = last else { return no("the LOCATE has no items") };
    let head_end = last.span().end;
    let head = match pos {
        Some(Expr::Name(p, psp)) => {
            // the position is 0 for a miss, where LOCATE gave the place to insert: only a use inside THEN is safe
            let then_range: Vec<(usize, usize)> = clauses.iter().filter(|c| c.kind == ClauseKind::Then).filter_map(|c| Some((c.body.first()?.span.start, c.body.last()?.span.end))).collect();
            let mut other_uses = 0;
            walk_all_exprs(&program.body, &mut |_, e| {
                if let Expr::Name(n, nsp) = e {
                    if n == p && nsp.start != psp.start && !then_range.iter().any(|(a, b)| nsp.start >= *a && nsp.start < *b) {
                        other_uses += 1;
                    }
                }
            });
            let (ind, first) = crate::jumps::line_indent(src, s.span.start);
            if other_uses > 0 {
                // a sorted LOCATE gives the place to insert on a miss: insert_at(list, value, order) is that place
                let order = kw("by").and_then(|b| match expr_at(b + 1) {
                    Some(Expr::Str(c, _, _)) => match c.as_str() {
                        "AL" => Some("code"),
                        "DL" => Some("code.desc"),
                        "AR" => Some("number"),
                        "AU" => Some("text"),
                        "DU" => Some("text.desc"),
                        "DR" => Some("number.desc"),
                        _ => None,
                    },
                    _ => None,
                });
                let Some(order) = order else {
                    return no(&format!("{} is used outside the THEN part: find gives 0 for a miss where an unsorted LOCATE gave the end of the list", p.to_uppercase()));
                };
                if !first {
                    return no("the LOCATE shares its line with other statements");
                }
                let mk = if mark.is_empty() { String::new() } else { mark.to_string() };
                let at = format!("insert_at({}, {}, '{}'{})", text(src, list), text(src, search), order, mk);
                return (vec![Edit { start: s.span.start, end: head_end, replacement: format!("{} = {}\n{}if {} <> 0", p, at, ind, find) }], None);
            }
            if !first {
                return no("the LOCATE shares its line with other statements");
            }
            format!("{} = {}\n{}if {} <> 0", p, find, ind, p)
        }
        Some(_) => return no("the position is not a plain variable"),
        None => format!("if {} <> 0", find),
    };
    (vec![Edit { start: s.span.start, end: head_end, replacement: head }], None)
}
