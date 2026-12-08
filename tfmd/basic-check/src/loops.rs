// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 3: loops and conditions over data.  The two shapes over rows (`count(line in order.lines where ...)` and
//! `sum(line.qty for line in order.lines)`), the quantifier prefix, the condition's words and what a `where` may hold: this pass
//! refuses the old shapes and the mistakes of the new ones, each naming the way that is right.

use crate::analysis::{distance, is_bound, Analysis};
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::{Options, SourceInfo};
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::walk::walk_stmts;
use basic_syntax::*;
use std::collections::BTreeSet;

/// The functions a `where` may call: they give the same answer for the same values and touch nothing, so the condition can be run
/// by the query engine and use an index.  A function of the program is safe when it is declared `safe function`.
pub const SAFE_FUNCTIONS: &[&str] = &[
    "abs", "alpha", "ceil", "floor", "int", "round", "fix", "frac", "mod", "sqrt", "exp", "ln", "sin", "cos", "tan", "atan", "len", "length", "upcase", "downcase", "trim", "trimb",
    "trimf", "left", "right", "mid", "index", "field", "dcount", "count", "sum", "min", "max", "num", "occurrences", "starts.with", "ends.with", "year", "month", "day", "weekday",
    "add_days", "days_between", "add.months", "date.add", "date.diff", "date.format", "format", "parse", "original", "is.empty", "is.invalid", "is.null", "coalesce", "clamp",
    "split", "join", "find", "sort", "keys", "has", "matches", "compare", "soundex", "swapcase", "space", "str", "seq", "char", "quote", "squote", "dquote", "any", "every", "no",
    "select", "list", "collection", "replace", "change", "convert", "fold", "nfc", "iso.date", "day.number", "eq", "ne", "lt", "gt", "le", "ge", "lower",
];

fn canon(n: &str) -> String {
    tables::canonical(n).map(|c| c.to_string()).unwrap_or_else(|| n.to_string())
}

fn is_safe(safe_routines: &BTreeSet<String>, n: &str) -> bool {
    let c = canon(n);
    SAFE_FUNCTIONS.contains(&c.as_str()) || SAFE_FUNCTIONS.contains(&n) || safe_routines.contains(n)
}

struct Pass<'a> {
    info: &'a SourceInfo<'a>,
    a: &'a Analysis,
    opts: &'a Options,
    out: Vec<Diagnostic>,
    /// The names the program gives whole values (the variables a binding must not shadow).
    program_names: BTreeSet<String>,
    /// The names a binding in brackets must not take: `program_names` less the variables only a `for each` gives a value.
    shadowable: BTreeSet<String>,
    /// The variables of the `for each` loops around the expression being read.
    each_active: Vec<String>,
    safe_routines: BTreeSet<String>,
    /// Open bindings (innermost last).
    bound: Vec<String>,
}

impl<'a> Pass<'a> {
    fn push(&mut self, sp: Span, code: &'static str, msg: String) {
        self.out.push(mk(self.info.file, sp, code, Severity::Error, msg));
    }

    fn text(&self, e: &Expr) -> String {
        self.info.src.get(e.span().start..e.span().end).unwrap_or("").to_string()
    }

    /// The catalog file a loop's source names: a bare name no statement gives a value, found in the catalog (ignoring case).
    fn file_of(&self, e: &Expr) -> Option<String> {
        let Expr::Name(n, _) = e else { return None };
        if self.program_names.contains(n) || self.a.equates.contains_key(n) || self.a.declared.contains(n) {
            return None;
        }
        self.opts.catalog.as_ref().and_then(|c| c.detail.get(n)).map(|d| d.name.to_ascii_lowercase())
    }

    /// The names of a file's fields (and `id`), in the catalog's spelling.
    fn field_names(&self, file: &str) -> Vec<String> {
        let Some(d) = self.opts.catalog.as_ref().and_then(|c| c.detail.get(file)) else { return Vec::new() };
        let mut v: Vec<String> = d.fields.values().map(|f| f.name.clone()).collect();
        v.extend(d.groups.values().map(|g| g.0.clone()));
        v.push("id".into());
        v
    }

    /// A bare name in a condition that is a field of the loop's record (`status` for `order.status`).
    fn field_hint(&self, name: &str, file: &str) -> Option<String> {
        let names = self.field_names(file);
        if let Some(f) = names.iter().find(|f| f.eq_ignore_ascii_case(name)) {
            return Some(f.clone());
        }
        let limit = if name.len() <= 3 { 1 } else { 2 };
        names.into_iter().map(|f| (distance(&name.to_ascii_lowercase(), &f.to_ascii_lowercase()), f)).filter(|(d, _)| *d <= limit).min_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(&y.1))).map(|(_, f)| f)
    }

    /// The rules of a condition (`where`): safe functions only, bare names are the program's, `matches` says what it matches.
    fn condition(&mut self, c: &Expr, var: &str, file: Option<&str>) {
        let mut names: Vec<(String, Span)> = Vec::new();
        let mut calls: Vec<(String, Span)> = Vec::new();
        collect(c, &mut names, &mut calls, &mut Vec::new());
        for (n, sp) in calls {
            if !is_safe(&self.safe_routines, &n) && !self.a.matrices.contains(&n) {
                self.push(
                    sp,
                    "B0234",
                    format!("{}(...) is not a `safe` function: a condition (`where`) may call only safe functions, so it can always be run by the query engine and use an index; a function of your own is declared `safe function {}(...)`", n, n),
                );
            }
        }
        for (n, sp) in names {
            if n == var || self.bound.contains(&n) || is_bound(self.a, &n) {
                continue;
            }
            // DF-55 (I1): a bare name in a `where` is always the program's; the catalog only gives the hint of an error the
            // read-but-never-assigned check (checks.rs) raises anyway, under the same guard - adding a field never adds a diagnostic
            if !self.a.unresolved_includes.is_empty() || self.a.has_file_stmt || self.a.has_dict {
                continue;
            }
            if let Some(f) = file {
                if let Some(h) = self.field_hint(&n, f) {
                    let fix = Fix { description: format!("write {}.{}", var, h), edits: vec![Edit { start: sp.start, end: sp.end, replacement: format!("{}.{}", var, h) }].into() };
                    let mut d = mk(self.info.file, sp, "B0111", Severity::Error, format!("{} is not a variable of the program: a field is reached through the loop's record (did you mean {}.{}?)", n.to_uppercase(), var, h));
                    d.fix = Some(fix);
                    self.out.push(d);
                }
            }
        }
    }

    fn stmts(&mut self, body: &[Stmt]) {
        for s in body {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        if let StmtKind::Block { verb, items, body, .. } = &s.kind {
            if verb == "for" && matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
                if let Some(parts) = basic_syntax::each_parts(items) {
                    if let Expr::Name(v, _) = parts.var {
                        self.expr(parts.src);
                        if let Some(d) = parts.delim {
                            self.expr(d);
                        }
                        self.each_active.push(v.clone());
                        if let Some(f) = parts.filter {
                            self.expr(f);
                        }
                        for (k, _) in &parts.keys {
                            self.expr(k);
                        }
                        self.stmts(body);
                        self.each_active.pop();
                        return;
                    }
                }
            }
        }
        for e in basic_syntax::walk::stmt_exprs(s) {
            self.expr(e);
        }
        for b in basic_syntax::walk::child_blocks(s) {
            self.stmts(b);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Call(n, args, sp) => {
                if let [Expr::Over { value, var, var_span, coll, filter, .. }] = args.as_slice() {
                    self.over(n, value, var, *var_span, coll, filter, *sp);
                    return;
                }
            }
            Expr::Binary(BinOp::Match, l, r, sp) => {
                // the same test as a function (`matches(x, '3A')`, the pattern language of the old operator) is what the converter writes
                let rewrite = format!("matches({}, {})", self.text(l), self.text(r));
                let mut d = mk(
                    self.info.file,
                    *sp,
                    "B0233",
                    Severity::Error,
                    "a bare `matches` is refused: write `matches regex 'a+'` for a regular expression, or `like 'A%'` for a pattern with % and _ (the old pattern language is the function `matches(x, '3A')`)",
                );
                d.fix = Some(Fix { description: format!("write {}", rewrite), edits: vec![Edit { start: sp.start, end: sp.end, replacement: rewrite }].into() });
                self.out.push(d);
            }
            Expr::Quant { word, cmp, span } => {
                let ok = matches!(&**cmp, Expr::Binary(op, ..) if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge)) || matches!(&**cmp, Expr::Like { .. });
                if !ok {
                    self.push(*span, "B0237", format!("{} takes one comparison of a list or a column: {} order.tags = 'red'", word, word));
                }
            }
            _ => {}
        }
        for c in e.children() {
            self.expr(c);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn over(&mut self, name: &str, value: &Option<Box<Expr>>, var: &str, var_span: Span, coll: &Expr, filter: &Option<Box<Expr>>, sp: Span) {
        let filter_shape = value.is_none();
        match (name, filter_shape) {
            ("any" | "every" | "no", true) => {
                let f = filter.as_ref().map(|f| self.text(f)).unwrap_or_default();
                let shown = if f.is_empty() { format!("{}.field = value", var) } else { f };
                self.push(
                    sp,
                    "B0230",
                    format!(
                        "{}({} in {} where ...) is refused: {} takes the value form, the test then `for`: {}({} for {} in {})",
                        name,
                        var,
                        self.text(coll),
                        name,
                        name,
                        shown,
                        var,
                        self.text(coll)
                    ),
                );
            }
            ("count" | "select", false) => {
                self.push(sp, "B0230", format!("{}(...) takes the filter shape `{} in COLLECTION where CONDITION`, not `EXPR for NAME in COLLECTION`", name, var));
            }
            ("sum", true) => {
                self.push(sp, "B0230", format!("sum(...) takes the value shape `EXPR for {} in COLLECTION`: the value to add comes first, then `for`", var));
            }
            _ => {}
        }
        // a binding that shadows a variable of the program (or of an enclosing binding)
        if self.shadowable.contains(var) || self.bound.iter().any(|b| b == var) || self.each_active.iter().any(|b| b == var) {
            self.push(
                var_span,
                "B0232",
                format!("{} shadows a variable of the program: a name bound inside the brackets lives only there, and a name the program already uses cannot be reused for it; choose another", var.to_uppercase()),
            );
        }
        // the collection is read outside the binding
        self.expr(coll);
        self.bound.push(var.to_string());
        let file = self.file_of(coll);
        if let Some(v) = value {
            self.expr(v);
        }
        if let Some(f) = filter {
            self.condition(f, var, file.as_deref());
            self.expr(f);
        }
        self.bound.pop();
    }
}

/// The bare names and the functions a condition reads (a binding of its own inside, `count(x in c where ...)`, is not a name of the program).
fn collect(e: &Expr, names: &mut Vec<(String, Span)>, calls: &mut Vec<(String, Span)>, inner: &mut Vec<String>) {
    match e {
        Expr::Name(n, sp) => {
            if !inner.contains(n) {
                names.push((n.clone(), *sp));
            }
        }
        Expr::Call(n, args, sp) => {
            if !n.starts_with('@') {
                calls.push((n.clone(), *sp));
            }
            for a in args {
                collect(a, names, calls, inner);
            }
        }
        Expr::Member(b, n, args, sp) => {
            calls.push((n.clone(), *sp));
            collect(b, names, calls, inner);
            if let Some(args) = args {
                for a in args {
                    collect(a, names, calls, inner);
                }
            }
        }
        Expr::Over { value, var, coll, filter, .. } => {
            collect(coll, names, calls, inner);
            inner.push(var.clone());
            if let Some(v) = value {
                collect(v, names, calls, inner);
            }
            if let Some(f) = filter {
                collect(f, names, calls, inner);
            }
            inner.pop();
        }
        // `order.status`: only the root is a name of the program
        Expr::Dot(b, _, None, _) => collect(b, names, calls, inner),
        other => {
            for c in other.children() {
                collect(c, names, calls, inner);
            }
        }
    }
}

/// The numbered select list that is walked at once: `select orders to 2` then `loop` / `readnext id from 2 else exit` ... `repeat`
/// is `ids = select(row in orders)` then `for each id in ids` ... `next id` (one fix, held by both statements).  Any other use of
/// the number, or any other shape, is left for a person.
fn numbered_loops(src: &str, all: &[Stmt], stmts: &[Stmt], fixes: &mut std::collections::BTreeMap<usize, Fix>) {
    for s in stmts {
        for b in basic_syntax::walk::child_blocks(s) {
            numbered_loops(src, all, b, fixes);
        }
    }
    let live: Vec<&Stmt> = stmts.iter().filter(|s| !matches!(s.kind, StmtKind::Comment { .. })).collect();
    for w in live.windows(2) {
        let (sel, lp) = (w[0], w[1]);
        let StmtKind::Generic { verb, items, clauses } = &sel.kind else { continue };
        if verb != "select" || !clauses.is_empty() {
            continue;
        }
        let (Some(Item::Expr(file @ Expr::Name(..))), Some(Item::Kw(to)), Some(Item::Expr(Expr::Num(n, _))), 3) = (items.first(), items.get(1), items.get(2), items.len()) else { continue };
        if to != "to" {
            continue;
        }
        let StmtKind::Block { verb: bv, items: bi, body, closer } = &lp.kind else { continue };
        if bv != "loop" || !bi.is_empty() || !closer.is_empty() {
            continue;
        }
        let Some(first) = body.first() else { continue };
        let StmtKind::Generic { verb: rv, items: ri, clauses: rc } = &first.kind else { continue };
        if rv != "readnext" || ri.len() != 3 || rc.len() != 1 || rc[0].kind != ClauseKind::Else {
            continue;
        }
        let (Some(Item::Expr(var @ Expr::Name(..))), Some(Item::Kw(from)), Some(Item::Expr(Expr::Num(m, _)))) = (ri.first(), ri.get(1), ri.get(2)) else { continue };
        if from != "from" || m != n || !rc[0].body.iter().all(|x| matches!(&x.kind, StmtKind::Generic { verb, .. } if verb == "exit")) || rc[0].body.is_empty() {
            continue;
        }
        // no other statement reads or fills this number
        let mut uses = 0;
        walk_stmts(all, &mut |x| {
            if let StmtKind::Generic { items, .. } = &x.kind {
                if items.iter().any(|i| matches!(i, Item::Expr(Expr::Num(k, _)) if k == n)) && matches!(&x.kind, StmtKind::Generic { verb, .. } if matches!(verb.as_str(), "select" | "readnext" | "getlist" | "savelist" | "readlist" | "formlist")) {
                    uses += 1;
                }
            }
        });
        if uses != 2 {
            continue;
        }
        let text = |sp: Span| src.get(sp.start..sp.end).unwrap_or("");
        let lower = src.to_ascii_lowercase();
        let fresh = |base: String| {
            let mut name = base;
            while lower.contains(&name.to_ascii_lowercase()) {
                name.push('_');
            }
            name
        };
        let row = fresh(format!("row{}", n));
        let (ft, vt) = (text(file.span()), text(var.span()));
        // the lines of the `select` and of the `readnext` must be their own, the `loop` and `repeat` words must stand where expected
        let own_line = |sp: Span| {
            let ls = src[..sp.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let le = src[sp.end..].find('\n').map(|i| sp.end + i + 1).unwrap_or(src.len());
            (src[ls..sp.start].trim().is_empty() && src[sp.end..le].trim().is_empty()).then_some((ls, le))
        };
        let (Some((sls, sle)), Some(_)) = (own_line(sel.span), own_line(first.span)) else { continue };
        let whole = text(lp.span);
        let trimmed = whole.trim_end();
        if !whole.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("loop")) || !trimmed.to_ascii_lowercase().ends_with("repeat") {
            continue;
        }
        let rep_at = lp.span.start + trimmed.len() - 6;
        let edits = vec![
            Edit { start: sls, end: sle, replacement: String::new() },
            Edit { start: lp.span.start, end: lp.span.start + 4, replacement: format!("for each {} in {}", row, ft) },
            Edit { start: first.span.start, end: first.span.end, replacement: format!("{} = {}.id", vt, row) },
            Edit { start: rep_at, end: rep_at + 6, replacement: format!("next {}", row) },
        ];
        let fix = Fix { description: format!("walk the rows of {} with `for each {} in {}`", ft, row, ft), edits: edits.into() };
        fixes.insert(sel.span.start, fix.clone());
        fixes.insert(first.span.start, fix);
    }
}

pub fn check(info: &SourceInfo, program: &Program, a: &Analysis, opts: &Options) -> Vec<Diagnostic> {
    let mut p = Pass { info, a, opts, out: Vec::new(), program_names: BTreeSet::new(), shadowable: BTreeSet::new(), each_active: Vec::new(), safe_routines: BTreeSet::new(), bound: Vec::new() };
    p.program_names.extend(a.stmt_assigned.iter().filter(|n| !n.contains('.')).cloned());
    p.program_names.extend(a.params.iter().cloned());
    p.program_names.extend(a.declared.iter().cloned());
    // the variable of a `for each` lives in its loop: a name the program gives a value in no other way may be bound again outside it
    let mut each_vars: BTreeSet<String> = BTreeSet::new();
    let mut given: BTreeSet<String> = a.params.iter().chain(a.declared.iter()).cloned().collect();
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Routine { prefix, name, .. } => {
            if prefix.iter().any(|x| x == "safe") {
                p.safe_routines.insert(name.clone());
            }
        }
        StmtKind::Block { verb, items, .. } if verb == "for" && matches!(items.first(), Some(Item::Kw(k)) if k == "each") => {
            if let Some(Expr::Name(v, _)) = basic_syntax::each_parts(items).map(|x| x.var) {
                each_vars.insert(v.clone());
            }
        }
        StmtKind::Assign { target: Expr::Name(n, _), .. } => {
            given.insert(n.clone());
        }
        _ => {}
    });
    for n in p.program_names.iter() {
        if !each_vars.contains(n) || given.contains(n) {
            p.shadowable.insert(n.clone());
        }
    }
    // the expressions of every statement (a `for each` variable is in scope in its condition, its keys and its body)
    p.stmts(&program.body);
    // `for each` with its condition, its variable and what the body may not do to it
    let mut each: Vec<(String, Option<Expr>, Expr, Vec<Stmt>)> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Block { verb, items, body, .. } = &s.kind {
            if verb == "for" && matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
                if let Some(parts) = basic_syntax::each_parts(items) {
                    if let Expr::Name(v, _) = parts.var {
                        each.push((v.clone(), parts.filter.cloned(), parts.src.clone(), body.clone()));
                    }
                }
            }
        }
    });
    for (var, filter, src, body) in &each {
        let file = p.file_of(src);
        if let Some(f) = filter {
            p.condition(f, var, file.as_deref());
        }
        // the loop's variable is the row the loop is on; the rows are not removed from what is being walked
        walk_stmts(body, &mut |s| {
            match &s.kind {
                StmtKind::Assign { target: Expr::Name(n, _), .. } if n == var => {
                    p.push(
                        s.span,
                        "B0235",
                        format!("{} is the `for each` variable: it is the row the loop is on, and assigning it changes nothing the loop reads (select first, then remove or change: ids = select(...), then walk the ids)", var.to_uppercase()),
                    );
                }
                StmtKind::Generic { verb, items, .. } if verb == "remove" => {
                    if let Some(Item::Expr(t)) = items.first() {
                        let target = match t {
                            Expr::Substr(b, args, _) if args.len() == 1 => Some(&**b),
                            _ => None,
                        };
                        if target.is_some_and(|b| b == src) {
                            p.push(s.span, "B0235", format!("a row is removed from {}, the collection this loop is walking (select first, then remove: ids = select(...), then walk the ids)", p.text(src)));
                        }
                    }
                }
                _ => {}
            }
        });
    }
    // numbered select lists and saved lists
    let mut num_fixes: std::collections::BTreeMap<usize, Fix> = std::collections::BTreeMap::new();
    numbered_loops(info.src, &program.body, &program.body, &mut num_fixes);
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            let num_after = |kw: &str| items.windows(2).any(|w| matches!((&w[0], &w[1]), (Item::Kw(k), Item::Expr(Expr::Num(..))) if k == kw));
            match verb.as_str() {
                "readnext" if num_after("from") => {
                    p.push(s.span, "B0236", "readnext from a numbered select list is refused: walk the rows with `for each order in orders where ...`, or the ids of a list with `for each id in ids`".into());
                    p.out.last_mut().map(|d| d.fix = num_fixes.get(&s.span.start).cloned());
                }
                "select" if num_after("to") => {
                    p.push(s.span, "B0236", "select ... to N (a numbered select list) is refused: walk the rows with `for each order in orders where ...`, or keep ids with `ids = select(order in orders where ...)`".into());
                    p.out.last_mut().map(|d| d.fix = num_fixes.get(&s.span.start).cloned());
                }
                "getlist" if num_after("to") => p.push(s.span, "B0238", "getlist ... to N is refused: a saved list is a saved query; run it by name (`execute 'sentence'`)".into()),
                "savelist" if num_after("from") => p.push(s.span, "B0238", "savelist ... from N is refused: a saved list is a saved query; save the sentence as a query (`wmv query save`)".into()),
                _ => {}
            }
        }
    });
    p.out
}
