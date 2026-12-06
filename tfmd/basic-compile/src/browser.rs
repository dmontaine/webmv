// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The browser subset (trial of 2 Dec 2026): what a program that runs in the page may do.
//!
//! A browser program is the SAME language, compiled by the same compiler; [`check`] compiles it and then reads the instructions
//! it made, so a refusal is exact (a `for each` over a file is found though its source is a bare name).  A browser program works
//! with the form's values and says what changes on the screen; it has no files, records, transactions, operating system,
//! `execute` or `sleep` (B0280) and calls nothing but its own local routines and the host's [`HOST`] calls (B0281).

use crate::{compile, CompileOptions, Compiled, FileOp, Instr};
use basic_check::checks::mk;
use basic_check::Diagnostic;
use basic_syntax::codes::Severity;
use basic_syntax::Span;

/// One call the page provides: its name, the fewest and most arguments, and whether it answers (a function).
pub struct HostCall {
    pub name: &'static str,
    pub min: usize,
    pub max: usize,
    pub function: bool,
}

/// The calls of the page, the whole of a browser program's reach beyond its own routines.
pub const HOST: &[HostCall] = &[
    HostCall { name: "form_get", min: 1, max: 1, function: true },
    HostCall { name: "form_set", min: 2, max: 2, function: false },
    HostCall { name: "form_message", min: 1, max: 1, function: false },
    HostCall { name: "form_focus", min: 1, max: 1, function: false },
    HostCall { name: "form_show", min: 2, max: 2, function: false },
    HostCall { name: "form_enable", min: 2, max: 2, function: false },
    HostCall { name: "form_server", min: 1, max: 8, function: false },
];

/// The declaration of the page's functions, put before the program's own text: `deffun` is the language's way to say a function
/// lives outside the program.
const PRELUDE: &str = "deffun form_get(name)\n";

/// The host call named `name` (any case).
pub fn host_call(name: &str) -> Option<&'static HostCall> {
    HOST.iter().find(|h| h.name.eq_ignore_ascii_case(name))
}

/// Functions of the language that reach the catalog or the deployment.
const REFUSED_FUNCS: &[&str] = &["recordlocked", "$catalog.file", "$catalog.name", "$catalog.name.w", "catalogued"];

fn span_of_line(src: &str, line: u32) -> Span {
    let mut start = 0usize;
    for (i, l) in src.split_inclusive('\n').enumerate() {
        if i as u32 + 1 == line {
            let body = l.trim_end_matches(['\n', '\r']);
            let lead = body.len() - body.trim_start().len();
            return Span { start: start + lead, end: start + body.len(), line, col: lead as u32 + 1 };
        }
        start += l.len();
    }
    Span { start: 0, end: 0, line: line.max(1), col: 1 }
}

/// Compile `src` as a browser program: the usual errors, then each use of what the page does not have.  A host call that the
/// checker does not know as a function (`form_get(...)`) is not reported as an unknown function.
pub fn check(file: &str, src: &str, opts: &CompileOptions) -> Result<Compiled, Vec<Diagnostic>> {
    // the page's function (`form_get`) is declared for the program, one line above its own first (the lines are put back after)
    let full = format!("{}{}", PRELUDE, src);
    let shift = |ds: &mut Vec<Diagnostic>| {
        for d in ds.iter_mut() {
            d.line = d.line.saturating_sub(1);
            d.start = d.start.saturating_sub(PRELUDE.len());
            d.end = d.end.saturating_sub(PRELUDE.len());
        }
    };
    let mut c = match compile(file, &full, opts) {
        Ok(c) => c,
        Err(mut ds) => {
            shift(&mut ds);
            basic_check::diag::attach_source(&mut ds, src);
            return Err(ds);
        }
    };
    shift(&mut c.warnings);
    for l in c.program.lines.iter_mut() {
        *l = l.saturating_sub(1);
    }
    c.program.exec_lines = c.program.exec_lines.iter().map(|l| l.saturating_sub(1)).collect();
    let p = &c.program;
    let mut found: Vec<Diagnostic> = Vec::new();
    let mut seen: Vec<(u32, &'static str)> = Vec::new();
    let mut add = |pc: usize, code: &'static str, msg: String, found: &mut Vec<Diagnostic>| {
        let line = p.line_at(pc);
        if seen.contains(&(line, code)) && line != 0 {
            return;
        }
        seen.push((line, code));
        found.push(mk(file, span_of_line(src, line), code, Severity::Error, msg));
    };
    for (pc, ins) in p.code.iter().enumerate() {
        match ins {
            Instr::File(op, _) => {
                let w = match op {
                    FileOp::Open | FileOp::Close => "open / close of a file",
                    FileOp::Read { .. } | FileOp::ReadNext { .. } | FileOp::ReadList { .. } | FileOp::GetRec { .. } | FileOp::HasRec | FileOp::NewRec | FileOp::Partner => "reading a file or a record",
                    FileOp::Write { .. } | FileOp::PutRec { .. } | FileOp::Delete { .. } | FileOp::DelRec | FileOp::ClearFile => "writing or deleting",
                    _ => "a file, a select list or a lock",
                };
                add(pc, "B0280", format!("{} is not available in the browser: a browser program works with the form's values; ask the server with form_server('event', args)", w), &mut found);
            }
            Instr::EachIds(_) | Instr::EachRec { .. } => add(pc, "B0280", "a loop over a file is not available in the browser: ask the server with form_server('event', args)".to_string(), &mut found),
            Instr::Os(..) => add(pc, "B0280", "files of the operating system are not available in the browser".to_string(), &mut found),
            Instr::TxnBegin | Instr::TxnEnd | Instr::Commit | Instr::Rollback | Instr::TxnJoin | Instr::TxnLeave | Instr::TxnUndo => {
                add(pc, "B0280", "a transaction is not available in the browser: the server's event does the work in one and the server checks it on save".to_string(), &mut found)
            }
            Instr::Execute { .. } => add(pc, "B0280", "execute is not available in the browser: ask the server with form_server('event', args)".to_string(), &mut found),
            Instr::Sleep => add(pc, "B0280", "sleep is not available in the browser: a page never waits".to_string(), &mut found),
            Instr::Func(n, _) if REFUSED_FUNCS.contains(&p.consts[*n as usize].as_str()) => {
                add(pc, "B0280", format!("{} reaches the catalog, and the browser has none", p.consts[*n as usize].trim_start_matches('$').to_uppercase()), &mut found)
            }
            Instr::CallSub { name, argc, dynamic, .. } => {
                let n = &p.consts[*name as usize];
                match host_call(n) {
                    Some(h) if !*dynamic && !h.function && (h.min..=h.max).contains(&(*argc as usize)) => {}
                    Some(h) if !*dynamic && !h.function => add(pc, "B0281", format!("{} takes {} argument(s), not {}", h.name, if h.min == h.max { h.min.to_string() } else { format!("{} to {}", h.min, h.max) }, argc), &mut found),
                    Some(h) if !*dynamic => add(pc, "B0281", format!("{} answers a value: write it as a function, x = {}(...)", h.name, h.name), &mut found),
                    _ => add(pc, "B0281", format!("the program {} is not available in the browser: only the form's calls are (form_get, form_set, form_message, form_focus, form_show, form_enable, form_server)", n.to_uppercase()), &mut found),
                }
            }
            Instr::CallExtFn { name, argc, .. } => {
                let n = &p.consts[*name as usize];
                match host_call(n) {
                    Some(h) if h.function && (h.min..=h.max).contains(&(*argc as usize)) => {}
                    Some(h) if h.function => add(pc, "B0281", format!("{} takes {} argument(s), not {}", h.name, if h.min == h.max { h.min.to_string() } else { format!("{} to {}", h.min, h.max) }, argc), &mut found),
                    Some(h) => add(pc, "B0281", format!("{} is a statement: write call {}(...)", h.name, h.name), &mut found),
                    None => add(pc, "B0281", format!("the function {} is not available in the browser: only the form's calls are (form_get, form_set, form_message, form_focus, form_show, form_enable, form_server)", n.to_uppercase()), &mut found),
                }
            }
            _ => {}
        }
    }
    if !found.is_empty() {
        basic_check::diag::attach_source(&mut found, src);
        return Err(found);
    }
    // `form_get(...)` is a function the checker does not know: its warning is the page's own call, not a mistake
    c.warnings.retain(|d| !(d.code == "B0117" && HOST.iter().any(|h| d.message.to_ascii_lowercase().starts_with(h.name))));
    Ok(c)
}
