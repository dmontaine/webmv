// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The compile errors of the first batch of language enhancements: BYVAL / BYREF, parameter defaults
//! and named arguments, local types, CONST and ENUM, the loop-naming and TRY ... FINALLY rules.  Every
//! rule is a new error on a new construct: no program written before them can meet one.

use crate::analysis::{is_bound, root_name, Analysis};
use crate::calls::{bind_args, is_storage, program_sig, Sig};
use crate::checks::mk;
use crate::consts::{self, ConstMap};
use crate::diag::Diagnostic;
use crate::{Options, SourceInfo};
use basic_syntax::codes::Severity;
use basic_syntax::tables::{split_local_type, LOCAL_TYPES};
use basic_syntax::walk::{child_blocks, walk_all_exprs, walk_stmts};
use basic_syntax::*;
use std::collections::BTreeSet;

fn err(out: &mut Vec<Diagnostic>, file: &str, span: Span, code: &'static str, msg: impl Into<String>) {
    out.push(mk(file, span, code, Severity::Error, msg));
}

/// The constants of the program: EQUATEs, CONSTs and enum members.
pub fn const_map(program: &Program, a: &Analysis) -> (ConstMap, Vec<(Span, String)>) {
    let mut base = ConstMap::new();
    for (n, e) in &a.equates {
        if let (Some(e), false) = (e, a.consts.contains(n)) {
            base.insert(n.clone(), e.clone());
        }
    }
    consts::collect(&program.body, &base)
}

/// Is `ty` a legal LOCAL / non-API parameter type (`integer`, `decimal(2)` ...)?  `Err` says what is wrong.
pub fn local_type_error(ty: &str) -> Option<String> {
    let shown = ty.to_uppercase();
    let Some((base, scale)) = split_local_type(ty) else {
        return Some(format!("{} is not a type (write DECIMAL(2), with a whole number in the brackets)", shown));
    };
    // an old spelling (string, decimal, list) is reported by the batch-2b check, which names the catalog's word
    if basic_syntax::tables::OLD_TYPE_NAMES.iter().any(|(o, _)| *o == base) {
        return None;
    }
    if !LOCAL_TYPES.contains(&base) {
        return Some(format!("{} is not a type of a local variable or parameter (use {})", shown, LOCAL_TYPES.join(", ").to_uppercase()));
    }
    match (base, scale) {
        ("number", Some(s)) if s > 18 => Some("NUMBER(n) takes at most 18 decimal places".to_string()),
        ("number", _) => None,
        (_, Some(_)) => Some(format!("{} takes no number of places: only NUMBER(n) does", base.to_uppercase())),
        _ => None,
    }
}

struct Site<'a> {
    name: &'a str,
    args: &'a [Expr],
    span: Span,
    sig: Sig,
}

/// Run every enhancement rule over the parsed program.
pub fn check(info: &SourceInfo, program: &Program, a: &Analysis, opts: &Options, consts: &ConstMap, const_errors: &[(Span, String)]) -> (Vec<Diagnostic>, Vec<Span>) {
    let file = info.file;
    let mut out: Vec<Diagnostic> = Vec::new();
    let mut bad_labels: Vec<Span> = Vec::new();

    for (sp, why) in const_errors {
        err(&mut out, file, *sp, "B0166", why.clone());
    }

    // signatures: parameters, defaults, types, BYVAL / BYREF
    walk_stmts(&program.body, &mut |s| {
        let (params, flags, safe_fn) = match &s.kind {
            StmtKind::Header { params, flags, .. } => (params, flags, false),
            StmtKind::Routine { params, flags, kind, prefix, .. } => (params, flags, kind == "function" && prefix.iter().any(|p| p == "safe")),
            _ => return,
        };
        let api = flags.iter().any(|f| f == "api");
        for p in params {
            let who = p.name.to_uppercase();
            if let Some(d) = &p.default {
                if let Err(why) = consts::eval(d, consts) {
                    err(&mut out, file, d.span(), "B0166", format!("the default of parameter {} must be a constant expression: {}", who, why));
                }
            }
            if let Some(by) = &p.by {
                let word = by.to_uppercase();
                if api {
                    // one error only (DF-49 C9): an API signature has its own words
                    err(&mut out, file, s.span, "B0169", format!("{} on parameter {} of an API subroutine: an API signature uses IN, OUT and INOUT", word, who));
                } else if by == "byval byref" || by == "byref byval" {
                    err(&mut out, file, s.span, "B0279", format!("parameter {} says both BYVAL and BYREF: write one of them (BYREF to hand the value back to the caller's variable, BYVAL or nothing for a copy)", who));
                } else {
                    if by == "byref" && p.default.is_some() {
                        err(&mut out, file, s.span, "B0169", format!("parameter {} is BYREF and cannot have a default value: the caller must pass a variable", who));
                    }
                    if let Some(dir) = &p.dir {
                        if (by == "byval" && dir != "in") || (by == "byref" && dir == "in") {
                            err(&mut out, file, s.span, "B0169", format!("parameter {} is {} and {}: they contradict each other", who, word, dir.to_uppercase()));
                        }
                    }
                    if by == "byref" && safe_fn {
                        err(&mut out, file, s.span, "B0277", format!("BYREF parameter {} of a SAFE FUNCTION: a safe function changes nothing but the value it returns; make it a plain FUNCTION or a SUBROUTINE to hand a value back", who));
                    }
                }
            }
            if let Some(t) = &p.ty {
                // AS INTEGER, AS DECIMAL(2) ... on an ordinary routine; a name outside the local types is B0162
                if split_local_type(t).is_some_and(|(b, _)| LOCAL_TYPES.contains(&b)) {
                    if let Some(why) = local_type_error(t) {
                        err(&mut out, file, s.span, "B0168", format!("parameter {}: {}", who, why));
                    }
                }
            }
        }
    });

    // LOCAL declarations
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Local { decls } = &s.kind {
            let mut seen = BTreeSet::new();
            for d in decls {
                if !seen.insert(d.name.clone()) {
                    err(&mut out, file, s.span, "B0168", format!("{} is declared twice in this LOCAL statement", d.name.to_uppercase()));
                }
                if let Some(t) = &d.ty {
                    if let Some(why) = local_type_error(t) {
                        err(&mut out, file, s.span, "B0168", format!("LOCAL {}: {}", d.name.to_uppercase(), why));
                    }
                }
            }
        }
    });

    // CONST and enum members cannot be assigned
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target, .. } = &s.kind {
            // `e.a = 3`: an enum member is written with a dot (a chain of names)
            let word = target.dotted_name();
            if let Some(w) = word.as_ref().filter(|w| a.consts.contains(*w)) {
                err(&mut out, file, target.span(), "B0170", format!("{} is a CONST or an enum member and cannot be assigned", w.to_uppercase()));
            } else if let Some(n) = root_name(target) {
                if a.consts.contains(n) {
                    err(&mut out, file, target.span(), "B0170", format!("{} is a CONST or an enum member and cannot be assigned", n.to_uppercase()));
                } else if a.defines.contains(n) {
                    // DF-31 (R10): a `$define` name is a constant the program declares; only assignment statements are checked
                    err(&mut out, file, target.span(), "B0170", format!("{} is a $define constant and cannot be assigned", n.to_uppercase()));
                }
            }
        }
    });

    // calls: named arguments, defaults and BYREF
    let mut sites: Vec<Site> = Vec::new();
    let unbound_matters = a.unresolved_includes.is_empty() && !a.has_file_stmt && !a.has_dict;
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if let Some(Item::Expr(Expr::Call(name, args, _))) = items.first() {
                if verb == "call" && !name.starts_with('@') {
                    // a LOCAL routine of the file first (CALL is the one way to call it), then a program of the project
                    let sig = a.routines.get(name).cloned().or_else(|| a.sig_cache.get(name.as_str()).cloned().flatten()).or_else(|| program_sig(&opts.project, info.dir, name));
                    if let Some(sig) = sig {
                        sites.push(Site { name, args, span: s.span, sig });
                    }
                } else if verb == "gosub" {
                    if let Some(sig) = a.routines.get(name) {
                        sites.push(Site { name, args, span: s.span, sig: sig.clone() });
                    }
                }
            }
        }
    });
    walk_all_exprs(&program.body, &mut |s, e| {
        if let Expr::Call(name, args, sp) = e {
            if name.starts_with('@') || args.is_empty() {
                return;
            }
            let _ = s;
            if let Some(sig) = a.routines.get(name) {
                if sig.is_function {
                    sites.push(Site { name, args, span: *sp, sig: sig.clone() });
                }
            } else if a.functions.contains(name) && !a.matrices.contains(name) {
                if let Some(sig) = a.sig_cache.get(name.as_str()).cloned().flatten().or_else(|| program_sig(&opts.project, info.dir, name)) {
                    if sig.is_function {
                        sites.push(Site { name, args, span: *sp, sig });
                    }
                }
            }
        }
    });
    let is_matrix = |n: &str| a.matrices.contains(n) || a.declared.contains(n);
    let is_const = |n: &str| a.consts.contains(n) || a.equates.contains_key(n);
    let mut warned: BTreeSet<(usize, String)> = BTreeSet::new();
    for site in &sites {
        let bound = bind_args(&site.sig, site.args, site.name, &|n| !unbound_matters || is_bound(a, n));
        for (sp, msg) in &bound.errors {
            err(&mut out, file, *sp, "B0167", msg.clone());
        }
        bad_labels.extend(bound.bad_labels.iter().copied());
        for (i, p) in site.sig.params.iter().enumerate() {
            if p.by.as_deref() == Some("byref") {
                if let Some(arg) = bound.slots.get(i).copied().flatten() {
                    if !is_storage(arg, &is_matrix, &is_const) {
                        err(
                            &mut out,
                            file,
                            arg.span(),
                            "B0165",
                            format!("parameter {} of {} is BYREF, but this argument is an expression: pass a variable or a matrix element", p.name.to_uppercase(), site.name.to_uppercase()),
                        );
                    }
                }
            }
        }
        // DF-49 (R7): one variable in two argument positions of a call, at least one of them `byref`: the first `byref` parameter's value is kept
        let mut seen: Vec<(&str, bool)> = Vec::new();
        for (i, p) in site.sig.params.iter().enumerate() {
            if let Some(Expr::Name(n, _)) = bound.slots.get(i).copied().flatten() {
                let by_ref = p.by.as_deref() == Some("byref");
                if let Some(e) = seen.iter_mut().find(|(s, _)| *s == n.as_str()) {
                    if e.1 || by_ref {
                        if warned.insert((site.span.start, n.clone())) {
                            out.push(mk(file, site.span, "B0278", Severity::Warning, format!("{} is passed twice in this call and one of the parameters is BYREF: the variable ends with the value of the first BYREF parameter - pass a different variable for each", n.to_uppercase())));
                        }
                    }
                    e.1 = e.1 || by_ref;
                } else {
                    seen.push((n.as_str(), by_ref));
                }
            }
        }
    }

    // EXIT FOR / EXIT LOOP / CONTINUE FOR / CONTINUE LOOP, FOR EACH key, value, ADD, GOTO out of TRY ... FINALLY
    scan(&program.body, &mut Vec::new(), false, file, &mut out);

    (out, bad_labels)
}

/// Walk a block with the loops open around it and whether a TRY ... FINALLY body surrounds it.
fn scan(stmts: &[Stmt], loops: &mut Vec<(&'static str, Option<String>)>, in_finally_try: bool, file: &str, out: &mut Vec<Diagnostic>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Block { verb, items, body, .. } if verb == "for" || verb == "loop" => {
                if verb == "for" && matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
                    let in_pos = items.iter().position(|i| matches!(i, Item::Kw(k) if k == "in"));
                    let vars: Vec<&Item> = items[1..in_pos.unwrap_or(items.len())].iter().filter(|i| !matches!(i, Item::Comma)).collect();
                    if in_pos.is_some() && (vars.is_empty() || vars.len() > 2 || vars.iter().any(|v| !matches!(v, Item::Expr(Expr::Name(..))))) {
                        err(out, file, s.span, "B0173", "FOR EACH takes one variable, or two names for a collection: FOR EACH key, value IN collection");
                    }
                }
                let var = if verb == "for" { for_var(items) } else { None };
                loops.push((if verb == "for" { "for" } else { "loop" }, var));
                scan(body, loops, in_finally_try, file, out);
                loops.pop();
            }
            StmtKind::Generic { verb, items, .. } => {
                match verb.as_str() {
                    "exit" | "continue" => {
                        let word = match items.first() {
                            Some(Item::Kw(k)) if k == "for" || k == "loop" => Some(k.as_str()),
                            _ => None,
                        };
                        // DF-31 (R8): a plain EXIT / CONTINUE has nothing to leave outside every loop (the same loops the generator opens)
                        if word.is_none() && loops.is_empty() {
                            err(out, file, s.span, "B0146", format!("{} is outside every LOOP or FOR", verb.to_uppercase()));
                        }
                        if let Some(k) = word {
                            let var = items.iter().find_map(|i| if let Item::Expr(Expr::Name(n, _)) = i { Some(n.clone()) } else { None });
                            let ok = loops.iter().any(|(lk, lv)| *lk == k && (var.is_none() || lv == &var));
                            if !ok {
                                let what = match &var {
                                    Some(v) => format!("{} {} {}", verb.to_uppercase(), k.to_uppercase(), v.to_uppercase()),
                                    None => format!("{} {}", verb.to_uppercase(), k.to_uppercase()),
                                };
                                err(out, file, s.span, "B0172", format!("{} is outside a {} loop", what, k.to_uppercase()));
                            }
                        }
                    }
                    "add" => {
                        // a variable, or a path inside one (`add order.lines, { ... }`, `add order.tags, 'red'`)
                        let ok = matches!(items.first(), Some(Item::Expr(Expr::Name(..) | Expr::Dot(..)))) && items.iter().filter(|i| matches!(i, Item::Expr(_))).count() == 2;
                        if !ok {
                            err(out, file, s.span, "B0173", "ADD takes a variable holding a list and a value: ADD list, value");
                        }
                    }
                    "goto" | "on" | "return" if in_finally_try => {
                        let jumps = match verb.as_str() {
                            "goto" => true,
                            "on" => items.iter().any(|i| matches!(i, Item::Kw(k) if k == "goto")),
                            _ => items.iter().any(|i| matches!(i, Item::Kw(k) if k == "to")),
                        };
                        if jumps {
                            err(out, file, s.span, "B0171", "a jump to a label out of a TRY ... FINALLY block is not allowed: FINALLY could not run first (use RETURN, EXIT or CONTINUE, which do run it)");
                        }
                    }
                    _ => {}
                }
                for b in child_blocks(s) {
                    scan(b, loops, in_finally_try, file, out);
                }
            }
            StmtKind::Try { body, catches, finally } => {
                let inner = in_finally_try || finally.is_some();
                scan(body, loops, inner, file, out);
                for c in catches {
                    scan(&c.body, loops, inner, file, out);
                }
                if let Some(f) = finally {
                    scan(f, loops, in_finally_try, file, out);
                }
            }
            StmtKind::Routine { body, .. } => {
                let mut fresh = Vec::new();
                scan(body, &mut fresh, false, file, out);
            }
            _ => {
                for b in child_blocks(s) {
                    scan(b, loops, in_finally_try, file, out);
                }
            }
        }
    }
}
