// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 4: routines and errors.  The one routine grammar (`function` / `subroutine` ... `end function` / `end subroutine`), locals by
//! default and `shared`, the marks of a parameter (`byref` only), `try ... catch 'code' as err` and a developer's own error codes: this pass
//! refuses the old forms and the mistakes of the new ones, each naming the way that is right.  (The return on every path is B0195,
//! the named arguments B0167 / B0165, the bare `end` B0240 of the reader.)

use crate::analysis::{assigned_names, Analysis};
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::{Options, SourceInfo};
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::walk::{walk_all_exprs, walk_stmts};
use basic_syntax::*;
use std::collections::BTreeSet;

fn line_end(src: &str, pos: usize) -> usize {
    src[pos.min(src.len())..].find('\n').map(|i| pos + i).unwrap_or(src.len())
}

fn line_indent(src: &str, pos: usize) -> String {
    let start = src[..pos.min(src.len())].rfind('\n').map(|i| i + 1).unwrap_or(0);
    src[start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// The names a `shared` statement of the body lists.
fn shared_names(body: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk_stmts(body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb == "shared" {
                for it in items {
                    if let Item::Expr(Expr::Name(n, _)) = it {
                        out.insert(n.clone());
                    }
                }
            }
        }
    });
    out
}

/// The names `local` and `private` declare in the body.
fn declared_names(body: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk_stmts(body, &mut |s| match &s.kind {
        StmtKind::Local { decls } => {
            for d in decls {
                out.insert(d.name.clone());
            }
        }
        StmtKind::Generic { verb, items, .. } if verb == "private" => {
            for it in items {
                if let Item::Expr(Expr::Name(n, _) | Expr::Call(n, _, _)) = it {
                    out.insert(n.clone());
                }
            }
        }
        _ => {}
    });
    out
}

/// The variables bound inside the brackets of `sum(x for line in ...)` and the like.
fn over_vars(body: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk_all_exprs(body, &mut |_, e| {
        if let Expr::Over { var, .. } = e {
            out.insert(var.clone());
        }
    });
    out
}

/// The names of the program a routine of the old kind reads or writes without declaring them: what its `shared` line lists once it is
/// written the new way.
fn free_names(a: &Analysis, params: &[Param], body: &[Stmt]) -> BTreeSet<String> {
    let mut own: BTreeSet<String> = params.iter().map(|p| p.name.clone()).collect();
    own.extend(declared_names(body));
    own.extend(over_vars(body));
    let mut out = BTreeSet::new();
    walk_all_exprs(body, &mut |_, e| {
        if let Expr::Name(n, _) = e {
            if !own.contains(n) && !n.starts_with('@') && a.assigned.contains_key(n) && !a.consts.contains(n) && !a.functions.contains(n) && !a.equates.contains_key(n) && !a.bindings.contains(n) {
                out.insert(n.clone());
            }
        }
    });
    // the variable of a `for each` and the error a catch names are the routine's own names too, but they were the program's before
    walk_stmts(body, &mut |s| {
        if let StmtKind::Try { catches, .. } = &s.kind {
            for c in catches {
                if let Some(v) = c.var() {
                    if !own.contains(v) {
                        out.insert(v.to_string());
                    }
                }
            }
        }
    });
    out
}

/// The edits that write `byref ` before each unmarked parameter in `assigned` (the header is on the line at `start`).
fn byref_edits(src: &str, start: usize, params: &[Param], assigned: &BTreeSet<String>) -> Vec<Edit> {
    let mut edits = Vec::new();
    let hdr_end = line_end(src, start);
    let hdr = &src[start..hdr_end.min(src.len())];
    if let (Some(lp), Some(rp)) = (hdr.find('('), hdr.rfind(')')) {
        if lp < rp {
            let inner = &hdr[lp + 1..rp];
            let mut depth = 0i32;
            let mut seg_start = 0usize;
            let mut segs: Vec<(usize, &str)> = Vec::new();
            for (i, ch) in inner.char_indices() {
                match ch {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => depth -= 1,
                    ',' if depth == 0 => {
                        segs.push((seg_start, &inner[seg_start..i]));
                        seg_start = i + 1;
                    }
                    _ => {}
                }
            }
            segs.push((seg_start, &inner[seg_start..]));
            for (k, (off, seg)) in segs.iter().enumerate() {
                let lead = seg.len() - seg.trim_start().len();
                let word: String = seg.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
                if let Some(p) = params.get(k) {
                    if p.by.is_none() && p.dir.is_none() && p.default.is_none() && !p.is_mat && p.name == word && assigned.contains(&p.name) {
                        let at = start + lp + 1 + off + lead;
                        edits.push(Edit { start: at, end: at, replacement: "byref ".into() });
                    }
                }
            }
        }
    }
    edits
}

/// The names of `stmts` handed to a `byref` parameter of a routine written in the same file (`call inner(n)` with `inner(byref q)`):
/// before DF-45 the caller's variable followed such a hand-over, so it counts as assigned (U6).
fn passed_on(stmts: &[Stmt], file_body: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk_stmts(stmts, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb != "call" {
                return;
            }
            let Some(Item::Expr(Expr::Call(callee, args, _))) = items.first() else { return };
            let params: Option<&Vec<Param>> = file_body.iter().find_map(|r| match &r.kind {
                StmtKind::Routine { name, params, .. } if name == callee => Some(params),
                _ => None,
            });
            let Some(params) = params else { return };
            for (i, arg) in args.iter().enumerate() {
                let (p, arg) = match crate::calls::named_arg(arg, params) {
                    Some((label, _, val)) => (params.iter().find(|p| p.name == label), val),
                    None => (params.get(i), arg),
                };
                if let (Some(p), Expr::Name(n, _)) = (p, arg) {
                    if p.by.as_deref() == Some("byref") {
                        out.insert(n.clone());
                    }
                }
            }
        }
    });
    out
}

/// The words of B0254 for a function: it returns one value, so `byref` is not written for it (U7).
const B0254_FUNCTION: &str = "a parameter this function assigns is passed by value now (it was by reference): a function returns one value - return it, or make it a subroutine with a `byref` parameter";

/// The fix of `local subroutine name ... end`: the routine written the one way (names stage 4): no `local`, the program's names it
/// uses listed in a `shared` line, the closer `end subroutine`.
fn local_fix(info: &SourceInfo, a: &Analysis, s: &Stmt, kind: &str, name: &str, params: &[Param], body: &[Stmt], all: &[Stmt]) -> Option<Fix> {
    let src = info.src;
    let start = s.span.start;
    let head = src.get(start..start + 5)?;
    if !head.eq_ignore_ascii_case("local") {
        return None;
    }
    let mut i = 5;
    let bytes = src.as_bytes();
    while start + i < bytes.len() && (bytes[start + i] == b' ' || bytes[start + i] == b'\t') {
        i += 1;
    }
    let mut edits = vec![Edit { start, end: start + i, replacement: String::new() }];
    let end = s.span.end;
    if end >= 3 {
        let last = src.get(end - 3..end)?;
        let before_ok = end == 3 || !src.as_bytes()[end - 4].is_ascii_alphanumeric();
        if last.eq_ignore_ascii_case("end") && before_ok {
            edits.push(Edit { start: end - 3, end, replacement: format!("end {}", kind) });
        }
    }
    // a parameter the subroutine assigns was passed by reference: it is `byref` now (an argument goes by value unless it says so)
    if kind == "subroutine" {
        edits.extend(byref_edits(src, start, params, &assigned_names(body)));
    }
    // a subroutine named like a built-in function or a word of the language cannot keep its name (B0247 / B0229): it gains `_` where it
    // is written (its header and each CALL / GOSUB of it)
    if kind == "subroutine" && (is_builtin_name(name) && name != "status" || tables::RESERVED_PROGRAM_NAMES.contains(&name)) {
        let new = format!("{}_", name);
        let taken = a.assigned.contains_key(&new) || a.declared.contains(&new) || a.functions.contains(&new) || a.consts.contains(&new) || a.equates.contains_key(&new);
        if taken {
            return None;
        }
        let hdr = src.get(start..line_end(src, start))?;
        let low = hdr.to_ascii_lowercase();
        let at = low.find("subroutine")? + "subroutine".len();
        let gap = hdr[at..].len() - hdr[at..].trim_start().len();
        let ns = start + at + gap;
        if !low[at + gap..].starts_with(name) {
            return None;
        }
        edits.push(Edit { start: ns + name.len(), end: ns + name.len(), replacement: "_".into() });
        walk_stmts(all, &mut |x| {
            if let StmtKind::Generic { verb, items, .. } = &x.kind {
                if verb == "call" || verb == "gosub" {
                    match items.first() {
                        Some(Item::Expr(Expr::Name(n, sp))) | Some(Item::Expr(Expr::Call(n, _, sp))) if n == name => {
                            edits.push(Edit { start: sp.start + name.len(), end: sp.start + name.len(), replacement: "_".into() });
                        }
                        _ => {}
                    }
                }
            }
        });
    }
    let free = free_names(a, params, body);
    if !free.is_empty() {
        let at = line_end(src, start);
        let ind = line_indent(src, start);
        let list: Vec<&str> = free.iter().map(|x| x.as_str()).collect();
        edits.push(Edit { start: at, end: at, replacement: format!("\n{}   shared {}", ind, list.join(", ")) });
    }
    Some(Fix { description: format!("write the {} without `local`: it keeps the program's names it uses in a `shared` line and closes with `end {}`", kind, kind), edits: edits.into() })
}

pub(crate) fn is_builtin_name(n: &str) -> bool {
    let c = tables::canonical(n).map(|c| c.to_string()).unwrap_or_else(|| n.to_string());
    tables::FUNCTIONS.contains(&c.as_str()) || tables::FUNCTIONS.contains(&n)
}

/// `wmv basic lint` (row 11): a value read from a field that is not `required` goes into arithmetic with no test that it is there
/// (a warning, B0255).  Needs the catalog (`--catalog`); a record is a variable given by `read(F, ...)`, `read_or_new` or `new(F)`.
pub fn unguarded_arithmetic(info: &SourceInfo, program: &Program, opts: &Options) -> Vec<Diagnostic> {
    let Some(cat) = opts.catalog.as_ref() else { return Vec::new() };
    let src = info.src;
    let mut recs: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::Name(n, _), value: Expr::Call(f, args, _), .. } = &s.kind {
            if matches!(f.as_str(), "read" | "read_or_new" | "new") {
                if let Some(Expr::Name(file, _)) = args.first() {
                    recs.insert(n.clone(), file.to_ascii_lowercase());
                }
            }
        }
    });
    // the field a member expression reads: (record variable, field in the catalog's spelling) when the field exists and is not required
    let optional_field = |e: &Expr| -> Option<(String, String)> {
        if let Expr::Dot(b, f, None, _) = e {
            if let Expr::Name(r, _) = &**b {
                let file = recs.get(r)?;
                let fd = cat.detail.get(file)?.fields.get(&f.to_ascii_lowercase())?;
                let numeric = fd.ty == "integer" || fd.ty.starts_with("number");
                if numeric && !fd.required && !fd.computed && !fd.list && fd.group.is_none() {
                    return Some((r.clone(), fd.name.clone()));
                }
            }
        }
        None
    };
    // variables given such a value, and the places that test a value for being there
    let mut held: std::collections::BTreeMap<String, (String, String)> = std::collections::BTreeMap::new();
    let mut guarded: BTreeSet<String> = BTreeSet::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::Name(n, _), value, op } = &s.kind {
            if op == "=" {
                if let Some(of) = optional_field(value) {
                    held.insert(n.clone(), of);
                }
            }
        }
    });
    walk_all_exprs(&program.body, &mut |_, e| {
        let tested = |x: &Expr| -> Option<String> {
            match x {
                Expr::Name(n, _) => Some(n.clone()),
                other => optional_field(other).map(|(r, f)| format!("{}.{}", r, f.to_ascii_lowercase())),
            }
        };
        match e {
            Expr::Is { value, .. } => {
                if let Some(t) = tested(value) {
                    guarded.insert(t);
                }
            }
            Expr::Binary(BinOp::Eq | BinOp::Ne, l, r, _) => {
                for (a, b) in [(l, r), (r, l)] {
                    if matches!(&**b, Expr::Str(t, _, _) if t.is_empty()) {
                        if let Some(t) = tested(a) {
                            guarded.insert(t);
                        }
                    }
                }
            }
            _ => {}
        }
    });
    let mut out: Vec<Diagnostic> = Vec::new();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, l, r, _) = e {
            for x in [l, r] {
                let who: Option<(String, String)> = match &**x {
                    Expr::Name(n, _) => held.get(n).cloned().map(|(_, f)| (n.clone(), f)),
                    other => optional_field(other).map(|(r, f)| (format!("{}.{}", r, f.to_ascii_lowercase()), f)),
                };
                if let Some((shown, field)) = who {
                    let key = if let Expr::Name(n, _) = &**x { n.clone() } else { shown.clone() };
                    let fkey = held.get(&key).map(|(r, f)| format!("{}.{}", r, f.to_ascii_lowercase())).unwrap_or_else(|| key.clone());
                    if guarded.contains(&key) || guarded.contains(&fkey) || !seen.insert(x.span().start) {
                        continue;
                    }
                    let t = src.get(x.span().start..x.span().end).unwrap_or("").to_string();
                    out.push(mk(
                        info.file,
                        x.span(),
                        "B0255",
                        Severity::Warning,
                        format!("{} comes from the field {}, which is not required: it can be empty, and arithmetic on an empty value stops the run or gives a wrong total; test it first (`{} is not empty`) or make the field required", t, field, t),
                    ));
                }
            }
        }
    });
    out
}

/// The kind of a condition's value where the compiler knows it: `Some("number")` / `Some("text")`, or None (a boolean, or not known).
fn known_kind(e: &Expr) -> Option<&'static str> {
    const NUMBER_FUNCS: &[&str] = &["len", "length", "count", "dcount", "index", "occurrences", "int", "abs", "sqrt", "round", "mod", "idiv", "sum", "ceil", "floor"];
    const TEXT_FUNCS: &[&str] = &["upcase", "downcase", "trim", "left", "right", "mid", "str", "space", "char", "join", "format", "field", "trimf", "trimb"];
    match e {
        Expr::Num(n, _) if n != "0" && n != "1" => Some("number"),
        Expr::Str(t, _, _) if !t.is_empty() => Some("text"),
        Expr::Call(n, _, _) if NUMBER_FUNCS.contains(&n.as_str()) => Some("number"),
        Expr::Call(n, _, _) if TEXT_FUNCS.contains(&n.as_str()) => Some("text"),
        Expr::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow, _, _, _) => Some("number"),
        Expr::Binary(BinOp::Cat, _, _, _) => Some("text"),
        Expr::Paren(x, _) => known_kind(x),
        _ => None,
    }
}

/// The conditions in `e` (through `and`, `or` and `not`) whose value is a number or text of a known kind.
fn non_boolean_conditions<'a>(e: &'a Expr, out: &mut Vec<(&'a Expr, &'static str)>) {
    match e {
        Expr::Binary(BinOp::And | BinOp::Or, l, r, _) => {
            non_boolean_conditions(l, out);
            non_boolean_conditions(r, out);
        }
        Expr::Unary(UnOp::Not, x, _) => non_boolean_conditions(x, out),
        Expr::Paren(x, _) if matches!(&**x, Expr::Binary(BinOp::And | BinOp::Or, ..)) => non_boolean_conditions(x, out),
        other => {
            if let Some(k) = known_kind(other) {
                out.push((other, k));
            }
        }
    }
}

pub fn check(info: &SourceInfo, program: &Program, a: &Analysis, _opts: &Options) -> Vec<Diagnostic> {
    let file = info.file;
    let src = info.src;
    let mut out: Vec<Diagnostic> = Vec::new();
    let push = |out: &mut Vec<Diagnostic>, sp: Span, code: &'static str, msg: String, fix: Option<Fix>| {
        let mut d = mk(file, sp, code, Severity::Error, msg);
        d.fix = fix;
        out.push(d);
    };

    // two used modules that define one name (names stage 1 row 70)
    for (name, first, second, sp) in &a.module_clashes {
        push(
            &mut out,
            *sp,
            "B0253",
            format!("{} is defined by the module {} and by the module {}: use one of them under another name, `use {} ({} as other_{})`", name.to_uppercase(), first, second, second, name, name),
            None,
        );
    }

    // the enum names, for "taken twice"
    let mut enums: BTreeSet<String> = BTreeSet::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Enum { name, .. } = &s.kind {
            enums.insert(name.clone());
            if a.whole_assigned.contains(name) {
                out.push(mk(file, s.span, "B0248", Severity::Error, format!("{} names an enum and a variable: a name is taken once (rename one of them)", name.to_uppercase())));
            }
        }
    });

    walk_stmts(&program.body, &mut |s| match &s.kind {
        // ---- the marks of a parameter (`byref` is the only one), on a routine or on the program's own header
        StmtKind::Header { params, flags, .. } | StmtKind::Routine { params, flags, .. } => {
            let api = flags.iter().any(|f| f == "api");
            let hdr_end = line_end(src, s.span.start);
            let hdr = &src[s.span.start..hdr_end.min(src.len())];
            for p in params {
                if p.by.as_deref() == Some("byval") {
                    let mut edits = Vec::new();
                    if let Some(i) = hdr.find("byval") {
                        let mut j = i + 5;
                        while hdr.as_bytes().get(j) == Some(&b' ') {
                            j += 1;
                        }
                        edits.push(Edit { start: s.span.start + i, end: s.span.start + j, replacement: String::new() });
                    }
                    let fix = if edits.is_empty() { None } else { Some(Fix { description: "arguments go by value unless `byref`: drop `byval`".into(), edits: edits.into() }) };
                    push(&mut out, s.span, "B0243", format!("byval is gone (parameter {}): an argument goes by value unless the parameter says `byref`", p.name.to_uppercase()), fix);
                }
                if !api {
                    if let Some(d) = &p.dir {
                        push(&mut out, s.span, "B0243", format!("{} is gone (parameter {}): an argument goes by value unless the parameter says `byref`", d.to_uppercase(), p.name.to_uppercase()), None);
                    }
                }
            }
        }
        _ => {}
    });

    // the whole-file `subroutine X(a, b)` or `function X(a, b)`: an argument goes by value like every other, so a parameter it assigns
    // says `byref` if the caller's variable is meant to change (the old rule was by reference): said once, with the fix, for a program of the old kind
    if let Some(h) = program.body.iter().find(|s| matches!(&s.kind, StmtKind::Header { kind, name, .. } if (kind == "subroutine" || kind == "function") && !name.is_empty())) {
        if let StmtKind::Header { params, flags, kind, .. } = &h.kind {
            if !flags.iter().any(|f| f == "api") {
                let main: Vec<Stmt> = program.body.iter().filter(|s| !matches!(s.kind, StmtKind::Header { .. } | StmtKind::Routine { .. })).cloned().collect();
                let mut assigned = assigned_names(&main);
                assigned.extend(passed_on(&main, &program.body));
                let edits = byref_edits(src, h.span.start, params, &assigned);
                if !edits.is_empty() {
                    if kind == "function" {
                        // a function cannot take `byref` (it returns one value): said, with no edit
                        out.push(mk(file, h.span, "B0254", Severity::Warning, B0254_FUNCTION.to_string()));
                    } else {
                        let mut d = mk(file, h.span, "B0254", Severity::Warning, format!("a parameter this {} assigns is passed by value now (it was by reference): write `byref` before it if the caller's variable should change", kind));
                        d.fix = Some(Fix { description: "write `byref` before the parameters it assigns".into(), edits: edits.into() });
                        out.push(d);
                    }
                }
            }
        }
    }

    // a file of routines only (a library a program CALLs): each of its closed subroutines takes its arguments by value now too, so a
    // parameter it assigns - also through a path (`rec.amount = 5`, `rec<3> = x`) - says `byref` where the caller's variable is meant to change
    let routines_only = !program.body.is_empty()
        && program.body.iter().any(|s| matches!(&s.kind, StmtKind::Routine { .. }))
        && program.body.iter().all(|s| matches!(&s.kind, StmtKind::Routine { .. } | StmtKind::Comment { .. } | StmtKind::Directive { .. }));
    if routines_only {
        for s in &program.body {
            if let StmtKind::Routine { prefix, kind, name, params, flags, body } = &s.kind {
                if kind != "subroutine" || name.is_empty() || prefix.iter().any(|p| p == "local") || flags.iter().any(|f| f == "api") {
                    continue;
                }
                let mut assigned = assigned_names(body);
                assigned.extend(passed_on(body, &program.body));
                let edits = byref_edits(src, s.span.start, params, &assigned);
                if !edits.is_empty() {
                    let mut d = mk(file, s.span, "B0254", Severity::Warning, format!("a parameter this {} assigns is passed by value now (it was by reference): write `byref` before it if the caller's variable should change", kind));
                    d.fix = Some(Fix { description: "write `byref` before the parameters it assigns".into(), edits: edits.into() });
                    out.push(d);
                }
            }
        }
    }

    walk_stmts(&program.body, &mut |s| {
        match &s.kind {
            StmtKind::Routine { prefix, kind, name, params, flags, body } if matches!(kind.as_str(), "subroutine" | "function") && !name.is_empty() => {
                let local = prefix.iter().any(|p| p == "local");
                let safe = prefix.iter().any(|p| p == "safe");
                // ---- `local subroutine` / `local function`
                if local {
                    let fix = local_fix(info, a, s, kind, name, params, body, &program.body);
                    push(
                        &mut out,
                        s.span,
                        "B0241",
                        format!(
                            "`local {}` is gone: write `{} {}(...)` closed by `end {}`; its names are its own, and `shared` reaches the program's",
                            kind, kind, name, kind
                        ),
                        fix,
                    );
                }
                // ---- the trailing `pure`
                if flags.iter().any(|f| f == "pure") {
                    let hdr_end = line_end(src, s.span.start);
                    let hdr = &src[s.span.start..hdr_end.min(src.len())];
                    let mut edits = Vec::new();
                    if let Some(i) = hdr.rfind("pure") {
                        let mut st = i;
                        while st > 0 && hdr.as_bytes()[st - 1] == b' ' {
                            st -= 1;
                        }
                        edits.push(Edit { start: s.span.start + st, end: s.span.start + i + 4, replacement: String::new() });
                        edits.push(Edit { start: s.span.start, end: s.span.start, replacement: "safe ".into() });
                    }
                    let fix = if edits.len() == 2 { Some(Fix { description: "write `safe function`".into(), edits: edits.into() }) } else { None };
                    push(&mut out, s.span, "B0242", "`pure` after the header is gone: write `safe function NAME(...)` (a safe function reads its arguments and nothing else)".into(), fix);
                }
                // ---- a name taken twice
                if enums.contains(name) || a.consts.contains(name) {
                    push(&mut out, s.span, "B0248", format!("{} names a routine and an enum or a constant: a name is taken once", name.to_uppercase()), None);
                } else if a.stmt_assigned.contains(name) && !local {
                    push(&mut out, s.span, "B0248", format!("{} names a routine and a variable: a name is taken once (rename one of them)", name.to_uppercase()), None);
                }
                // ---- a routine named like a built-in function
                // (`status` is the one exception: its old meaning, the status register of the file statements, went with them, and a
                // record's field `status` is the commonest name for a function of the same word: `order.status` data, `order..status` the function)
                if !local && is_builtin_name(name) && name != "status" {
                    push(&mut out, s.span, "B0247", format!("{} is the name of a built-in function: choose another name for the routine", name.to_uppercase()), None);
                }
                // ---- a safe function with a record parameter must type it
                if safe {
                    for p in params {
                        if p.ty.is_none() {
                            let mut member = false;
                            walk_all_exprs(body, &mut |_, e| {
                                if let Expr::Dot(b, _, _, _) | Expr::Member(b, _, _, _) = e {
                                    if matches!(&**b, Expr::Name(n, _) if *n == p.name) && matches!(e, Expr::Dot(..)) {
                                        member = true;
                                    }
                                }
                            });
                            if member {
                                push(
                                    &mut out,
                                    s.span,
                                    "B0249",
                                    format!("parameter {} of the safe function {} is a record: type it with `as` and the file's name (`{} as orders`)", p.name.to_uppercase(), name.to_uppercase(), p.name),
                                    None,
                                );
                            }
                        }
                    }
                }
                // ---- a name read in a routine that is neither its own nor shared
                if !local {
                    let mut own: BTreeSet<String> = params.iter().map(|p| p.name.clone()).collect();
                    own.extend(assigned_names(body));
                    own.extend(declared_names(body));
                    own.extend(shared_names(body));
                    own.extend(over_vars(body));
                    let mut seen: BTreeSet<String> = BTreeSet::new();
                    walk_all_exprs(body, &mut |_, e| {
                        if let Expr::Name(n, sp) = e {
                            if !own.contains(n)
                                && !n.contains('.')
                                && !n.starts_with('@')
                                && a.assigned.contains_key(n)
                                && !a.consts.contains(n)
                                && !a.functions.contains(n)
                                && !a.equates.contains_key(n)
                                && !a.bindings.contains(n)
                                && !a.file_src_spans.contains(&sp.start)
                                && seen.insert(n.clone())
                            {
                                push(
                                    &mut out,
                                    *sp,
                                    "B0244",
                                    format!("{} is a variable of the program, not of this {}: a routine's names are its own, so say `shared {}` at the top of it", n.to_uppercase(), kind, n),
                                    None,
                                );
                            }
                        }
                    });
                }
            }
            // ---- a developer's own error code may not forge WebMV's
            StmtKind::Generic { verb, items, .. } if verb == "throw" => {
                if let Some(Item::Expr(Expr::Str(code, _, sp))) = items.first() {
                    let first = code.split('.').next().unwrap_or("").to_ascii_lowercase();
                    if tables::RESERVED_ERROR_FAMILIES.contains(&first.as_str()) {
                        push(
                            &mut out,
                            *sp,
                            "B0245",
                            format!(
                                "throw '{}': `{}` begins WebMV's own (registry) error codes, and `sys` is the program's own mistakes; a program's code is its own word, for example `shop.oops`",
                                code, first
                            ),
                            None,
                        );
                    }
                }
            }
            // ---- `catch record.missing` (no quotes) and a clause that names no error value
            StmtKind::Try { catches, .. } => {
                for c in catches {
                    let unquoted: Vec<(&Expr, String)> = c
                        .items
                        .iter()
                        .take_while(|i| !matches!(i, Item::Kw(k) if k == "as"))
                        .filter_map(|i| if let Item::Expr(e) = i { e.dotted_name().map(|n| (e, n)) } else { None })
                        .collect();
                    if let Some((e, n)) = unquoted.first() {
                        let mut edits: Vec<Edit> = unquoted.iter().map(|(e, n)| Edit { start: e.span().start, end: e.span().end, replacement: format!("'{}'", n) }).collect();
                        if c.var().is_none() {
                            let last = c.items.last().map(|i| if let Item::Expr(x) = i { x.span().end } else { c.span.0.end }).unwrap_or(c.span.0.end);
                            edits.push(Edit { start: last, end: last, replacement: " as err".into() });
                        }
                        push(
                            &mut out,
                            e.span(),
                            "B0246",
                            format!("`catch {}` is written with quotes and names the error it takes: `catch '{}' as err`, then `err.code`, `err.message`", n, n),
                            Some(Fix { description: format!("write `catch '{}' as err`", n), edits: edits.into() }),
                        );
                    } else if c.var().is_none() {
                        // a bare catch whose body reads the old `@exception`: the converter names the error
                        let mut uses = false;
                        walk_all_exprs(&c.body, &mut |_, e| {
                            if matches!(e, Expr::At(n, _) if n.starts_with("exception")) {
                                uses = true;
                            }
                        });
                        if uses {
                            let at = c.span.0.end;
                            push(
                                &mut out,
                                c.span.0,
                                "B0246",
                                "a catch that reads the error names it: `catch as err`, then `err.code`, `err.message`".into(),
                                Some(Fix { description: "write `catch as err`".into(), edits: vec![Edit { start: at, end: at, replacement: " as err".into() }].into() }),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    });

    // ---- the old collection forms: `collection { ... }`, `LIST(a, b)`, `jparse(t)`
    walk_all_exprs(&program.body, &mut |_, e| match e {
        Expr::CollLit(_, sp) => {
            let text = src.get(sp.start..sp.end).unwrap_or("");
            if text.get(..10).is_some_and(|w| w.eq_ignore_ascii_case("collection")) {
                if let Some(brace) = text.find('{') {
                    if text.get(10..brace).is_some_and(|gap| gap.trim().is_empty()) {
                        let fix = Fix { description: "write the collection as `{ ... }`".into(), edits: vec![Edit { start: sp.start, end: sp.start + brace, replacement: String::new() }].into() };
                        push(&mut out, *sp, "B0252", "`collection { ... }` is written `{ ... }`: the braces are the collection".to_string(), Some(fix));
                    }
                }
            }
        }
        Expr::Call(n, args, sp) if n == "list" || n == "jparse" => {
            let text = src.get(sp.start..sp.end).unwrap_or("");
            if text.len() > n.len() && text.get(..n.len()).is_some_and(|w| w.eq_ignore_ascii_case(n)) && text.ends_with(')') && text.get(n.len()..).is_some_and(|r| r.trim_start().starts_with('(')) {
                let open = sp.start + text.find('(').unwrap_or(n.len());
                let close = sp.end - 1;
                if n == "list" {
                    let fix = Fix {
                        description: "write the list as `[a, b]`".into(),
                        edits: vec![Edit { start: sp.start, end: open + 1, replacement: "[".into() }, Edit { start: close, end: sp.end, replacement: "]".into() }].into(),
                    };
                    push(&mut out, *sp, "B0252", "`LIST(a, b)` is written `[a, b]`".to_string(), Some(fix));
                } else if args.len() == 1 {
                    let fix = Fix {
                        description: "write `parse(text, 'json')`".into(),
                        edits: vec![Edit { start: sp.start, end: open, replacement: "parse".into() }, Edit { start: close, end: close, replacement: ", 'json'".into() }].into(),
                    };
                    push(&mut out, *sp, "B0252", "`jparse(t)` is written `parse(t, 'json')`".to_string(), Some(fix));
                }
            }
        }
        _ => {}
    });

    // ---- `'Total: ' + n`: text is joined with `:` (or `$'...'`), `+` is for numbers
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Binary(BinOp::Add, l, r, sp) = e {
            let words = |x: &Expr| matches!(x, Expr::Str(t, _, _) if !t.is_empty() && t.trim().parse::<f64>().is_err());
            let literal = |x: &Expr| matches!(x, Expr::Str(..) | Expr::Num(..));
            if (words(l) && !literal(r)) || (words(r) && !literal(l)) {
                let gap_start = l.span().end.min(src.len());
                let gap_end = r.span().start.min(src.len()).max(gap_start);
                let fix = src[gap_start..gap_end].find('+').map(|i| Fix {
                    description: "join the text with `:`".into(),
                    edits: vec![Edit { start: gap_start + i, end: gap_start + i + 1, replacement: ":".into() }].into(),
                });
                push(&mut out, *sp, "B0251", "`+` adds numbers: text is joined with `:` or written `$'Total: {n}'`".to_string(), fix);
            }
        }
    });

    // ---- a condition is a comparison, 1, 0 or empty: a number or a text of a known kind is not (`if len(x) then`)
    let mut conds: Vec<&Expr> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if matches!(verb.as_str(), "if" | "while" | "until") {
                if let Some(Item::Expr(e)) = items.first() {
                    conds.push(e);
                }
            }
        }
    });
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::IfExpr(c, _, _, _) = e {
            conds.push(c);
        }
    });
    let mut seen_at: BTreeSet<usize> = BTreeSet::new();
    for c in conds {
        let mut found: Vec<(&Expr, &'static str)> = Vec::new();
        non_boolean_conditions(c, &mut found);
        for (e, kind) in found {
            if !seen_at.insert(e.span().start) {
                continue;
            }
            let t = src.get(e.span().start..e.span().end).unwrap_or("").to_string();
            let numeric_count = matches!(e, Expr::Call(n, _, _) if matches!(n.as_str(), "len" | "length" | "count" | "dcount" | "index" | "occurrences"));
            let fix = if numeric_count { Some(Fix { description: format!("write `{} > 0`", t), edits: vec![Edit { start: e.span().end, end: e.span().end, replacement: " > 0".into() }].into() }) } else { None };
            let want = if kind == "number" { format!("`{} > 0` or `{} <> 0`", t, t) } else { format!("`{} <> ''`", t) };
            push(&mut out, e.span(), "B0250", format!("a condition is a comparison, 1, 0 or empty, and `{}` is a {}: write {} (a test of a number or a text says what it asks)", t, kind, want), fix);
        }
    }
    out
}
