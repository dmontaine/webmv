// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The BASIC tools, as `wmv basic check|lint|fmt|describe|explain` and, as an alias,
//! `wmv-basic...`:
//!
//! ```text
//! wmv-basic check [--format json|text] [--project DIR] PATH...
//! wmv-basic lint  [--format json|text] [--fix] [--project DIR] PATH...
//! wmv-basic lint  --counts DIR [--all] [--project DIR]
//! wmv-basic fmt   [--check | --write] FILE...
//! wmv-basic convert [--write] [--format json|text] [--project DIR] PATH...
//! wmv-basic describe [--format json]
//! wmv-basic explain CODE
//! ```

use crate::*;
use std::path::PathBuf;

static PROG: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn usage() -> i32 {
    let p = PROG.get().map(String::as_str).unwrap_or("wmv basic");
    eprintln!(
        "usage: {p} check [--format json|text] [--project DIR] [--catalog FILE] PATH...\n       {p} lint [--format json|text] [--fix] [--project DIR] [--catalog FILE] PATH...\n       {p} lint --counts DIR [--all] [--project DIR]\n       {p} fmt [--check | --write] FILE...\n       {p} convert [--write] [--format json|text] [--project DIR] [--catalog FILE] PATH...\n       {p} describe [--format json]\n       {p} explain CODE"
    );
    2
}

/// Runs one of the BASIC tools: `args` is the command line after the program's name
/// (`check`, `lint`, `fmt`, `convert`, `describe`, `explain` and their arguments).
pub fn run(prog: &str, args: &[String]) -> i32 {
    run_with(prog, args, None)
}

/// As [`run`], with a compiler's opinion for `convert` (a rewrite is also refused when it makes the compiler find a new error).
pub fn run_with(prog: &str, args: &[String], validator: Option<convert::Validator>) -> i32 {
    let _ = PROG.set(prog.to_string());
    let Some(cmd) = args.first() else { return usage() };
    let rest = &args[1..];
    match cmd.as_str() {
        "check" => run_diag(rest, false),
        "lint" => run_diag(rest, true),
        "fmt" => run_fmt(rest),
        "convert" => convert::run(prog, rest, validator),
        "describe" => {
            let _ = rest;
            println!("{}", describe::describe_json().pretty());
            0
        }
        "explain" if matches!(rest.first().map(String::as_str), Some("--help") | Some("-h")) => {
            println!("usage: {} explain CODE", PROG.get().map(String::as_str).unwrap_or("wmv basic"));
            0
        }
        "explain" if rest.is_empty() => {
            // (no code given: the usage, naming the command, as every other subcommand answers)
            eprintln!("usage: {} explain CODE", PROG.get().map(String::as_str).unwrap_or("wmv basic"));
            2
        }
        "explain" => match rest.first().and_then(|c| describe::explain(c).or_else(|| describe::explain_removed(c))) {
            Some(t) => {
                print!("{}", t);
                0
            }
            None => {
                eprintln!("unknown code");
                2
            }
        },
        _ => usage(),
    }
}

/// A file of a project's `formulas` folder: formula blocks, not a program.
pub fn is_formulas_file(p: &std::path::Path) -> bool {
    p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "formulas") && p.extension().is_some_and(|e| e == "bas")
}

fn run_diag(rest: &[String], lint: bool) -> i32 {
    let mut json = false;
    let mut fix = false;
    let mut all = false;
    let mut counts: Option<PathBuf> = None;
    let mut project: Option<PathBuf> = None;
    let mut catalog_file: Option<PathBuf> = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => {
                eprintln!("--json is retired: use --format json");
                return 2;
            }
            "--format" => {
                i += 1;
                match rest.get(i).map(String::as_str) {
                    Some("json") => json = true,
                    Some("text") => json = false,
                    _ => {
                        eprintln!("--format is text or json");
                        return 2;
                    }
                }
            }
            // the global flags every command takes: they say where a database is, which a check does not open
            "--data-dir" | "--key-file" => i += 1,
            "--fix" if lint => fix = true,
            "--all" => all = true,
            "--counts" if lint => {
                i += 1;
                match rest.get(i) {
                    Some(d) => counts = Some(PathBuf::from(d)),
                    None => return usage(),
                }
            }
            "--project" => {
                i += 1;
                match rest.get(i) {
                    Some(d) => project = Some(PathBuf::from(d)),
                    None => return usage(),
                }
            }
            "--catalog" => {
                i += 1;
                match rest.get(i) {
                    Some(d) => catalog_file = Some(PathBuf::from(d)),
                    None => return usage(),
                }
            }
            other if other.starts_with("--") => return usage(),
            other => paths.push(PathBuf::from(other)),
        }
        i += 1;
    }
    let mut opts = Options { project: Project::new(project.clone()), ..Default::default() };
    if let Some(cf) = &catalog_file {
        match Catalog::load(cf) {
            Ok(c) => opts.catalog = Some(c),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    }
    // the files the project declares (`files/NAME.file.json`) are known to the check as the catalog's are
    if let Some(root) = &project {
        let had = opts.catalog.is_some();
        let mut c = opts.catalog.take().unwrap_or_default();
        if c.declare_project(root) || had {
            opts.catalog = Some(c);
        }
    }
    if let Some(dir) = counts {
        if project.is_none() {
            opts.project = Project::new(Some(dir.clone()));
        }
        let c = lint_counts(&dir, &opts, all);
        println!("{}", c.json().pretty());
        return 0;
    }
    if paths.is_empty() {
        return usage();
    }
    let mut files = Vec::new();
    for p in &paths {
        files.extend(collect_files(p, all));
    }
    let mut all_diags: Vec<Diagnostic> = Vec::new();
    // the terminal form of each file's findings, rendered against the text they were found in
    let mut rendered = String::new();
    let mut failed = false;
    for f in files {
        let Some(src) = read_source(&f) else { continue };
        let mut o = opts.clone();
        o.path = Some(f.clone());
        let name = f.to_string_lossy().to_string();
        let ds = if is_formulas_file(&f) {
            // `formulas/FILE.bas`: the computed fields of the file FILE (names stage 6); lint has nothing to say of a block file
            let stem = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let ds = if lint { Vec::new() } else { formula::check_file(&name, &stem, &src, &o) };
            for d in &ds {
                rendered.push_str(&d.render(&src));
                rendered.push('\n');
            }
            ds
        } else if lint && fix {
            let r = fix_source(&name, &src, &o);
            if r.applied > 0 {
                if let Err(e) = std::fs::write(&f, &r.text) {
                    eprintln!("{}: {}", name, e);
                    return 2;
                }
                eprintln!("{}: {} fix(es) applied", name, r.applied);
            }
            // what remains is found in the text that was written
            for d in &r.remaining {
                rendered.push_str(&d.render(&r.text));
                rendered.push('\n');
            }
            r.remaining
        } else if lint {
            let ds = lint_source(&name, &src, &o);
            for d in &ds {
                rendered.push_str(&d.render(&src));
                rendered.push('\n');
            }
            ds
        } else {
            let mut ds = check_source(&name, &src, &o);
            // names computed while the program runs are counted, once per program (names stage 5)
            if let Some(c) = computed::count(&name, &src, o.allow_dotted_names) {
                ds.push(c);
            }
            for d in &ds {
                rendered.push_str(&d.render(&src));
                rendered.push('\n');
            }
            ds
        };
        all_diags.extend(ds);
    }
    if all_diags.iter().any(|d| d.severity == basic_syntax::codes::Severity::Error) || (lint && all_diags.iter().any(|d| d.severity == basic_syntax::codes::Severity::Lint)) {
        failed = true;
    }
    {
        use std::io::Write;
        let mut out = String::new();
        if json {
            out.push_str(&diagnostics_json(&all_diags));
        } else {
            out.push_str(&rendered);
        }
        // one write and an explicit flush: a large report through a pipe is delivered whole
        let so = std::io::stdout();
        let mut lock = so.lock();
        let _ = lock.write_all(out.as_bytes());
        let _ = lock.flush();
    }
    if failed {
        1
    } else {
        0
    }
}

fn run_fmt(rest: &[String]) -> i32 {
    let mut check = false;
    let mut write = false;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut skip = false;
    for a in rest {
        if skip {
            skip = false;
            continue;
        }
        match a.as_str() {
            "--data-dir" | "--key-file" | "--format" => skip = true,
            "--check" => check = true,
            "--write" => write = true,
            other if other.starts_with("--") => return usage(),
            other => files.push(PathBuf::from(other)),
        }
    }
    if files.is_empty() {
        return usage();
    }
    let mut code = 0;
    for f in files {
        let Some(src) = read_source(&f) else {
            eprintln!("{}: cannot read", f.display());
            return 2;
        };
        let name = f.to_string_lossy().to_string();
        match format_source(&name, &src) {
            Err(ds) => {
                for d in ds {
                    eprintln!("{}", d.render(&src));
                }
                code = 1;
            }
            Ok(text) => {
                if check {
                    if text != src {
                        println!("{}: would be reformatted", name);
                        code = 1;
                    }
                } else if write {
                    if text != src {
                        if let Err(e) = std::fs::write(&f, &text) {
                            eprintln!("{}: {}", name, e);
                            return 2;
                        }
                    }
                } else {
                    print!("{}", text);
                }
            }
        }
    }
    code
}
