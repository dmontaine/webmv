// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! How the arguments of a call meet the parameters of a routine whose signature is known at compile
//! time (a LOCAL routine of the same file, or a program of the project): named arguments
//! (`CALL ship('A1', insured = @true)`), parameter defaults and the BYREF rule.  The checker reports
//! what is wrong; the compiler uses the same binding to lay the arguments out.
//!
//! A call whose callee cannot be found keeps the old rules exactly: arguments by position, `a = b`
//! is a comparison, the count is checked when the call runs.

use crate::analysis::distance;
use crate::project::Project;
use basic_syntax::*;
use std::path::Path;

/// The parameters of a routine.
#[derive(Clone, Debug)]
pub struct Sig {
    pub params: Vec<Param>,
    pub var_args: bool,
    /// A LOCAL routine of the same file (a call of it is GOSUB or a function call).
    pub local: bool,
    /// A FUNCTION (a plain one may take BYREF, a `safe` one may not: DF-49).
    pub is_function: bool,
}

/// The signature of the program `name` found in the project (None when it is not there or has no header).
pub fn program_sig(project: &Project, from_dir: Option<&Path>, name: &str) -> Option<Sig> {
    if let Some(src) = project.sources.as_ref().and_then(|m| m.get(&name.to_ascii_lowercase())) {
        return sig_of_source(src);
    }
    let path = project.find_program(from_dir, name)?;
    let text = crate::read_source(&path)?;
    sig_of_source(&text)
}

/// The signature a program's source declares (None for a PROGRAM or a TEST: they are not called).
pub fn sig_of_source(text: &str) -> Option<Sig> {
    let parsed = parse(text);
    for s in &parsed.program.body {
        if let StmtKind::Header { kind, params, flags, .. } = &s.kind {
            if kind == "program" || kind == "test" {
                return None;
            }
            return Some(Sig { params: params.clone(), var_args: flags.iter().any(|f| f == "var.args"), local: false, is_function: kind == "function" });
        }
    }
    None
}

/// `label = value` where `label` is a parameter of the callee: (label, its span, the value).
pub fn named_arg<'a>(arg: &'a Expr, params: &[Param]) -> Option<(&'a str, Span, &'a Expr)> {
    if let Expr::Binary(BinOp::Eq, l, r, _) = arg {
        if let Expr::Name(n, sp) = &**l {
            if params.iter().any(|p| &p.name == n) {
                return Some((n, *sp, r));
            }
        }
    }
    None
}

/// Is the argument something the callee can assign through: a variable or a matrix element?
pub fn is_storage(e: &Expr, is_matrix: &dyn Fn(&str) -> bool, is_constant: &dyn Fn(&str) -> bool) -> bool {
    match e {
        Expr::Name(n, _) => !is_constant(n),
        Expr::Call(n, _, _) => is_matrix(n),
        Expr::Mat(..) => true,
        _ => false,
    }
}

/// The arguments laid against the parameters.
#[derive(Debug, Default)]
pub struct Bound<'a> {
    /// For each parameter: the argument expression, or None when it was left out.
    pub slots: Vec<Option<&'a Expr>>,
    /// Arguments past the parameters of a VAR.ARGS callee.
    pub extra: Vec<&'a Expr>,
    pub errors: Vec<(Span, String)>,
    /// Names were used or the callee has defaults: the count is a compile-time rule.
    pub strict: bool,
    /// The spans of labels that are not parameters of the callee (reported here, so not as read-never-assigned).
    pub bad_labels: Vec<Span>,
}

/// Lay `args` against `sig`'s parameters.  `bound_var` says whether the caller defines a name (a label
/// that is not a parameter and not a name the caller knows is a mistyped parameter name, not a comparison).
pub fn bind_args<'a>(sig: &Sig, args: &'a [Expr], callee: &str, bound_var: &dyn Fn(&str) -> bool) -> Bound<'a> {
    let n = sig.params.len();
    let mut b = Bound { slots: vec![None; n], ..Default::default() };
    let has_default = sig.params.iter().any(|p| p.default.is_some());
    let mut named_seen = false;
    let mut next_pos = 0usize;
    let shown = callee.to_uppercase();
    for arg in args {
        if let Some((label, _, val)) = named_arg(arg, &sig.params) {
            named_seen = true;
            let idx = sig.params.iter().position(|p| p.name == label).unwrap_or(0);
            if b.slots[idx].is_some() {
                b.errors.push((arg.span(), format!("parameter {} of {} is given twice", label.to_uppercase(), shown)));
            } else {
                b.slots[idx] = Some(val);
            }
            continue;
        }
        if let Expr::Binary(BinOp::Eq, l, _, _) = arg {
            if let Expr::Name(label, lsp) = &**l {
                if (named_seen || !bound_var(label)) && n > 0 {
                    let best = sig.params.iter().map(|p| (distance(label, &p.name), &p.name)).min_by_key(|(d, _)| *d);
                    let hint = match best {
                        Some((d, p)) if d <= 2.max(label.len() / 3) => format!(" (did you mean {}?)", p.to_uppercase()),
                        _ => String::new(),
                    };
                    b.errors.push((*lsp, format!("{} is not a parameter of {}{}", label.to_uppercase(), shown, hint)));
                    b.bad_labels.push(*lsp);
                    named_seen = true;
                    continue;
                }
            }
        }
        if named_seen {
            b.errors.push((arg.span(), format!("a positional argument cannot follow a named one in the call of {}", shown)));
        } else if next_pos < n {
            b.slots[next_pos] = Some(arg);
            next_pos += 1;
        } else if sig.var_args {
            b.extra.push(arg);
        } else {
            // the callee is known, so a call with too many arguments is a compile error, not a run-time one
            let _ = has_default;
            b.errors.push((arg.span(), format!("{} takes at most {} argument(s), and this call gives more", shown, n)));
        }
    }
    b.strict = named_seen || has_default;
    if b.strict {
        let too_many = !b.extra.is_empty() && !sig.var_args;
        if too_many {
            b.errors.push((b.extra[0].span(), format!("{} takes at most {} argument(s)", shown, n)));
        }
        for (i, p) in sig.params.iter().enumerate() {
            if b.slots[i].is_none() && p.default.is_none() && !sig.var_args {
                let sp = args.first().map(|a| a.span()).unwrap_or_default();
                b.errors.push((sp, format!("argument {} ({}) of {} is missing and has no default", i + 1, p.name.to_uppercase(), shown)));
            }
        }
    }
    b
}
