// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The problem registry is the one table of the codes the API answers (interface step V1, section 3).  These checks hold
//! the table against everything that is made from it or answers from it:
//!
//! (a) every code answered in the sources (`ApiError::new(STATUS, "code", ..)`, `denied`, the http crate's refusals) is in
//!     the registry with the same status, and every code the registry lists is answered somewhere;
//! (c) the console's catalog has `problem.<code>` with the registry's message, for every code;
//! (d) the OpenAPI document's `x-webmv-codes` are all registry codes;
//! (e) the details written as literals follow the wording style: a capital first letter, a full stop or question mark last.
//!
//! (b), the markdown table of `docs/api.md`, is held by the unit test in `src/registry.rs` (it needs the generator, which is
//! private to the crate).
//!
//! Regenerating the console's `problem.*` lines after the registry changed:
//! `cargo test -p api --test registry -- --ignored regenerate_the_console_messages`.

use api::{PROBLEMS, REASONS};
use auth::jx::Get;
use std::path::{Path, PathBuf};
use text::json::{self, Json};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// The sources of the crates that answer problems: (display name, text up to its unit tests).
fn sources(crates: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for c in crates {
        let mut files = Vec::new();
        rs_files(&workspace().join(c).join("src"), &mut files);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            let cut = text.find("#[cfg(test)]").unwrap_or(text.len());
            out.push((format!("{}/src/{}", c, f.file_name().unwrap().to_string_lossy()), text[..cut].to_string()));
        }
    }
    out
}

// ---- a small reader of Rust call arguments -------------------------------------------------------------------------

/// What stands where a detail is given.
#[derive(Debug, PartialEq)]
enum Detail {
    /// A string literal.
    Literal(String),
    /// `format!("..", ..)`: the format string.
    Format(String),
    /// Anything else (a constant, a variable, a call).
    Other,
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] as char).is_whitespace() {
        i += 1;
    }
    i
}

/// A string literal starting at `i` (`"..."` or `r#"..."#`): its text and the index after it.
fn literal(b: &[u8], i: usize) -> Option<(String, usize)> {
    if b.get(i) == Some(&b'r') {
        let mut j = i + 1;
        let mut hashes = 0;
        while b.get(j) == Some(&b'#') {
            hashes += 1;
            j += 1;
        }
        if b.get(j) != Some(&b'"') {
            return None;
        }
        let start = j + 1;
        let mut k = start;
        while k < b.len() {
            if b[k] == b'"' && (0..hashes).all(|h| b.get(k + 1 + h) == Some(&b'#')) {
                return Some((String::from_utf8_lossy(&b[start..k]).into_owned(), k + 1 + hashes));
            }
            k += 1;
        }
        return None;
    }
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut out = Vec::new();
    let mut k = i + 1;
    while k < b.len() {
        match b[k] {
            b'"' => return Some((String::from_utf8_lossy(&out).into_owned(), k + 1)),
            b'\\' => {
                match b.get(k + 1) {
                    Some(b'n') => out.push(b'\n'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'"') => out.push(b'"'),
                    Some(b'\\') => out.push(b'\\'),
                    Some(b'\'') => out.push(b'\''),
                    // a line continuation: the line break and the next line's indentation are not part of the text
                    Some(b'\n') | Some(b'\r') => {
                        k = skip_ws(b, k + 1);
                        continue;
                    }
                    Some(c) => {
                        out.push(b'\\');
                        out.push(*c);
                    }
                    None => return None,
                }
                k += 2;
            }
            c => {
                out.push(c);
                k += 1;
            }
        }
    }
    None
}

fn detail_at(b: &[u8], i: usize) -> Detail {
    let i = skip_ws(b, i);
    if let Some((s, _)) = literal(b, i) {
        return Detail::Literal(s);
    }
    if b[i..].starts_with(b"format!(") {
        let j = skip_ws(b, i + 8);
        if let Some((s, _)) = literal(b, j) {
            return Detail::Format(s);
        }
    }
    Detail::Other
}

/// One use of an error constructor.
#[derive(Debug)]
struct Use {
    file: String,
    line: usize,
    /// `new`, `denied`, `gate`, `forbidden`, `bad`.
    kind: &'static str,
    status: Option<u16>,
    code: Option<String>,
    /// The `reason` of `denied` / the switch of `gate`.
    first: Option<String>,
    detail: Detail,
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].bytes().filter(|c| *c == b'\n').count() + 1
}

fn uses(file: &str, text: &str) -> Vec<Use> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    for (kind, pat) in [("new", "ApiError::new("), ("denied", "ApiError::denied("), ("gate", "ApiError::gate("), ("forbidden", "ApiError::forbidden("), ("bad", "ApiError::bad(")] {
        let mut from = 0;
        while let Some(p) = text[from..].find(pat) {
            let at = from + p;
            from = at + pat.len();
            // a definition (`pub fn new(`) is not a use; a use is never preceded by `fn `
            let line = line_of(text, at);
            let i = skip_ws(b, from);
            let mut u = Use { file: file.to_string(), line, kind, status: None, code: None, first: None, detail: Detail::Other };
            match kind {
                "new" => {
                    let mut j = i;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > i {
                        u.status = text[i..j].parse().ok();
                    }
                    let k = skip_ws(b, j);
                    if b.get(k) == Some(&b',') && j > i {
                        let k = skip_ws(b, k + 1);
                        if let Some((code, after)) = literal(b, k) {
                            u.code = Some(code);
                            let m = skip_ws(b, after);
                            if b.get(m) == Some(&b',') {
                                u.detail = detail_at(b, m + 1);
                            }
                        }
                    }
                }
                "denied" | "gate" => {
                    if let Some((first, after)) = literal(b, i) {
                        u.first = Some(first);
                        let m = skip_ws(b, after);
                        if b.get(m) == Some(&b',') {
                            u.detail = detail_at(b, m + 1);
                        }
                    }
                }
                _ => u.detail = detail_at(b, i),
            }
            out.push(u);
        }
    }
    out.sort_by_key(|u| (u.file.clone(), u.line));
    out
}

/// The http crate's refusals: `refuse(STATUS, "code", "detail")`.
fn http_refusals() -> Vec<(u16, String, String, usize)> {
    let mut out = Vec::new();
    for (file, text) in sources(&["http"]) {
        let _ = file;
        let b = text.as_bytes();
        let mut from = 0;
        while let Some(p) = text[from..].find("refuse(") {
            let at = from + p + 7;
            from = at;
            let i = skip_ws(b, at);
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j == i || b.get(skip_ws(b, j)) != Some(&b',') {
                continue;
            }
            let status: u16 = text[i..j].parse().unwrap();
            let k = skip_ws(b, skip_ws(b, j) + 1);
            let Some((code, after)) = literal(b, k) else { continue };
            let m = skip_ws(b, after);
            let detail = if b.get(m) == Some(&b',') { literal(b, skip_ws(b, m + 1)).map(|x| x.0).unwrap_or_default() } else { String::new() };
            out.push((status, code, detail, line_of(&text, at)));
        }
    }
    out
}

/// The administration socket answers its problems with `Response::problem(status, "code", ...)`: every one of them is a
/// code of the registry with the status it is sent with (the socket's answers are answers of the API like any other).
#[test]
fn the_administration_sockets_problems_are_in_the_registry_with_their_statuses() {
    let mut bad = Vec::new();
    let mut seen = 0;
    for (file, text) in sources(&["server"]) {
        let b = text.as_bytes();
        let mut from = 0;
        while let Some(p) = text[from..].find("Response::problem(") {
            let at = from + p + "Response::problem(".len();
            from = at;
            let i = skip_ws(b, at);
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j == i {
                continue;
            }
            let status: u16 = text[i..j].parse().unwrap();
            let Some((code, _)) = literal(b, skip_ws(b, skip_ws(b, j) + 1)) else { continue };
            seen += 1;
            match registry_status(&code) {
                None => bad.push(format!("{}:{}: the code {} is not in the registry", file, line_of(&text, at), code)),
                Some(r) if r != status => bad.push(format!("{}:{}: {} is sent {} but the registry says {}", file, line_of(&text, at), code, status, r)),
                _ => {}
            }
        }
    }
    assert!(seen >= 6, "the test found only {} socket problems", seen);
    assert!(bad.is_empty(), "\n{}\n", bad.join("\n"));
}

fn registry_status(code: &str) -> Option<u16> {
    PROBLEMS.iter().find(|p| p.code == code).map(|p| p.status)
}

/// The files that make a code up at run time (a variable where a literal would stand), and why.  Each is checked by its own
/// test below: the family of codes it makes must be in the registry.
const DYNAMIC: &[(&str, &str)] = &[
    ("api/src/progs.rs", "deploy.compile_errors / deploy.project_errors (a parameter of the diagnostics helper), and a BASIC run-time error's own code (ApiError::dynamic)"),
    ("api/src/signin.rs", "role.retired / scope.retired (a helper that takes the code)"),
    ("api/src/rights.rs", "the codes of a refusal the auth crate made (auth::rights::Refusal carries its own registered status and code)"),
    ("api/src/reports.rs", "the report.* codes of a printer or report failure (a helper that takes the code)"),
    ("api/src/queries.rs", "the query crate's own codes (QueryError::code), all of the query.* family"),
    ("api/src/mcp.rs", "the refusals of the agent door take their error from ApiError::gate / denied (no dynamic code)"),
];

// ---- (a) the sources and the registry -------------------------------------------------------------------------------

#[test]
fn every_code_answered_in_the_sources_is_in_the_registry_with_the_same_status() {
    let mut bad = Vec::new();
    let mut answered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (file, text) in sources(&["api", "server", "auth"]) {
        for u in uses(&file, &text) {
            match u.kind {
                "new" => match (&u.status, &u.code) {
                    (Some(s), Some(c)) => {
                        answered.insert(c.clone());
                        match registry_status(c) {
                            None => bad.push(format!("{}:{}: the code {} is not in the registry", u.file, u.line, c)),
                            Some(r) if r != *s && !api::ALSO.iter().any(|(c2, s2)| c2 == c && s2 == s) => bad.push(format!("{}:{}: {} is answered {} but the registry says {}", u.file, u.line, c, s, r)),
                            _ => {}
                        }
                    }
                    _ => {
                        if !DYNAMIC.iter().any(|(f, _)| *f == u.file) {
                            bad.push(format!("{}:{}: a code or status that is not a literal, in a file that is not in the DYNAMIC list of this test", u.file, u.line));
                        }
                    }
                },
                "denied" => {
                    answered.insert("permission.denied".into());
                    match &u.first {
                        Some(r) if REASONS.contains(&r.as_str()) => {}
                        Some(r) => bad.push(format!("{}:{}: the reason {} is not one of the registry's", u.file, u.line, r)),
                        None => {}
                    }
                }
                "gate" | "forbidden" => {
                    answered.insert("permission.denied".into());
                }
                _ => {}
            }
        }
    }
    for (status, code, _, line) in http_refusals() {
        answered.insert(code.clone());
        match registry_status(&code) {
            None => bad.push(format!("http/src: line {}: the code {} is not in the registry", line, code)),
            Some(r) if r != status => bad.push(format!("http/src: line {}: {} is answered {} but the registry says {}", line, code, status, r)),
            _ => {}
        }
    }
    assert!(bad.is_empty(), "\n{}\n", bad.join("\n"));
}

/// A code the registry lists must be answered by something: a literal in the sources of the crates that answer (the query
/// crate's own codes, the BASIC and the program crates' families included).  A code nobody answers is dropped.
#[test]
fn every_code_the_registry_lists_is_answered_somewhere() {
    let mut all = String::new();
    for (_, text) in sources(&["api", "server", "auth", "http", "query", "programs", "catalog", "db", "studio", "report"]) {
        all.push_str(&text);
    }
    // the registry itself does not count
    let registry_src = std::fs::read_to_string(workspace().join("api/src/registry.rs")).unwrap();
    let all = all.replace(&registry_src, "");
    let mut unanswered = Vec::new();
    for p in PROBLEMS {
        let quoted = format!("\"{}\"", p.code);
        if !all.contains(&quoted) {
            unanswered.push(p.code);
        }
    }
    assert!(unanswered.is_empty(), "the registry lists codes that no source answers: {:?}", unanswered);
}

/// The dynamic sites make codes of known families: every literal of such a code in those files is in the registry.
#[test]
fn the_codes_made_at_run_time_belong_to_registry_families() {
    let families: std::collections::BTreeSet<&str> = PROBLEMS.iter().filter_map(|p| p.code.split('.').next()).collect();
    // An audit action, a note kind, a file name or a code that is turned into another before it is answered (the query crate's
    // `query.permission` becomes `permission.denied` with reason grant) that looks like a code but is not a problem's.
    const NOT_PROBLEMS: &[&str] = &["query.permission", "program.bas", "report.run", "report.print", "report.check", "report.printed", "report.printers", "call.run", "deploy.promoted", "deploy.made", "deploy.candidate", "role.set", "role.removed", "format.unknown_key", "catalog.program_affected", "job.run_right_missing", "job.token_gone", "job.door_off"];
    let mut bad = Vec::new();
    for (file, text) in sources(&["api"]) {
        if !DYNAMIC.iter().any(|(f, _)| *f == file) {
            continue;
        }
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'"' {
                if let Some((s, after)) = literal(b, i) {
                    let looks = s.contains('.')
                        && !s.contains(' ')
                        && s.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
                        && s.split('.').count() == 2
                        && s.split('.').all(|p| !p.is_empty())
                        && families.contains(s.split('.').next().unwrap())
                        && !s.starts_with("sys.");
                    if looks && !PROBLEMS.iter().any(|p| p.code == s) && !NOT_PROBLEMS.contains(&s.as_str()) {
                        bad.push(format!("{}:{}: {}", file, line_of(&text, i), s));
                    }
                    i = after;
                    continue;
                }
            }
            i += 1;
        }
    }
    assert!(bad.is_empty(), "literals that look like problem codes of a registry family but are not in it (add them, or list them as not problems in this test):\n{}", bad.join("\n"));
}

/// The query crate's codes are the query.* family the registry lists, except the one that is a permission.
#[test]
fn the_query_crates_codes_are_in_the_registry() {
    let mut bad = Vec::new();
    for (file, text) in sources(&["query"]) {
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'"' {
                if let Some((s, after)) = literal(b, i) {
                    if s.starts_with("query.") && !s.contains(' ') && s.len() < 40 && s != "query.permission" && registry_status(&s).is_none() {
                        bad.push(format!("{}: {}", file, s));
                    }
                    i = after;
                    continue;
                }
            }
            i += 1;
        }
    }
    assert!(bad.is_empty(), "query codes missing from the registry: {:?}", bad);
}

#[test]
fn the_registry_is_well_formed() {
    let mut seen = std::collections::BTreeSet::new();
    for p in PROBLEMS {
        assert!(seen.insert(p.code), "{} is listed twice", p.code);
        assert!(p.code.contains('.') && p.code.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.'), "{}: a code is lower-case words with dots", p.code);
        assert!((400..600).contains(&p.status), "{}: a problem has an error status", p.code);
        let m = p.message;
        assert!(m.chars().next().is_some_and(|c| c.is_ascii_uppercase() || c == '{'), "{}: the message starts with a capital: {}", p.code, m);
        assert!(m.ends_with('.') || m.ends_with('?'), "{}: the message ends with a full stop: {}", p.code, m);
        for param in p.params {
            let _ = param;
        }
        // every {placeholder} of the message is a declared param
        let mut rest = m;
        while let Some(s) = rest.find('{') {
            let e = rest[s..].find('}').expect("a placeholder is closed") + s;
            let name = &rest[s + 1..e];
            assert!(p.params.contains(&name), "{}: the placeholder {{{}}} is not in its params", p.code, name);
            rest = &rest[e + 1..];
        }
        assert_eq!(!p.reasons.is_empty(), p.code == "permission.denied", "{}: only permission.denied has reasons", p.code);
    }
    for tier_word in ["tier", "approval needed"] {
        for p in PROBLEMS {
            assert!(!p.message.to_ascii_lowercase().contains(tier_word) || p.code.starts_with("approval."), "{}: a retired word in the message", p.code);
        }
    }
}

// ---- (e) the wording of the details written as literals ---------------------------------------------------------------

#[test]
fn the_details_written_as_literals_follow_the_wording_style() {
    let mut bad = Vec::new();
    let check = |u: &Use, text: &str, is_format: bool, bad: &mut Vec<String>| {
        let t = text.trim_end();
        let first = t.chars().next();
        if is_format && first == Some('{') {
            return;
        }
        if first.is_some_and(|c| !c.is_uppercase()) {
            bad.push(format!("{}:{}: starts without a capital: {:?}", u.file, u.line, text));
        }
        let last = t.chars().last();
        let ends_in_placeholder = is_format && last == Some('}');
        if !ends_in_placeholder && !matches!(last, Some('.') | Some('?')) {
            bad.push(format!("{}:{}: does not end with a full stop or a question mark: {:?}", u.file, u.line, text));
        }
        if t.to_ascii_lowercase().contains(" line ") && t.to_ascii_lowercase().contains("file ") {
            bad.push(format!("{}:{}: names a file and a line in the detail: {:?}", u.file, u.line, text));
        }
    };
    for (file, text) in sources(&["api", "server"]) {
        for u in uses(&file, &text) {
            match &u.detail {
                Detail::Literal(s) => check(&u, s, false, &mut bad),
                Detail::Format(s) => check(&u, s, true, &mut bad),
                Detail::Other => {}
            }
        }
    }
    for (status, code, detail, line) in http_refusals() {
        // the http crate's refusals are lower-level text, held to the same style
        if !detail.is_empty() && !(detail.chars().next().unwrap().is_uppercase() && detail.ends_with('.')) {
            bad.push(format!("http/src: line {}: {} {}: {:?}", line, status, code, detail));
        }
    }
    assert!(bad.is_empty(), "\n{} details break the wording style:\n{}\n", bad.len(), bad.join("\n"));
}

// ---- (c) the console's messages -----------------------------------------------------------------------------------------

const EN_JSON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../console/i18n/en.json");

fn console_messages() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(EN_JSON).expect("the console's English catalog");
    let j = json::parse(&text).expect("en.json is JSON");
    match j.get("messages") {
        Some(Json::Obj(items)) => items.iter().filter_map(|(k, v)| if let Json::Str(s) = v { Some((k.clone(), s.clone())) } else { None }).collect(),
        _ => panic!("en.json has no messages"),
    }
}

#[test]
fn the_consoles_problem_messages_are_the_registrys() {
    let msgs = console_messages();
    let mut bad = Vec::new();
    for p in PROBLEMS {
        let key = format!("problem.{}", p.code);
        match msgs.iter().find(|(k, _)| *k == key) {
            None => bad.push(format!("{}: missing from en.json", key)),
            Some((_, m)) if m != p.message => bad.push(format!("{}: en.json says {:?}, the registry {:?}", key, m, p.message)),
            _ => {}
        }
    }
    for (k, _) in &msgs {
        if let Some(code) = k.strip_prefix("problem.") {
            // `problem.network` and the like are the console's own words (no dot: not a code)
            if code.contains('.') && !PROBLEMS.iter().any(|p| p.code == code) {
                bad.push(format!("{}: en.json has a message for a code the registry lacks", k));
            }
        }
    }
    assert!(bad.is_empty(), "\n{}\n(regenerate: cargo test -p api --test registry -- --ignored regenerate_the_console_messages)\n", bad.join("\n"));
}

/// Writes the registry's messages into en.json (the block of the dotted `problem.` keys, in the registry's alphabetical order).
#[test]
#[ignore]
fn regenerate_the_console_messages() {
    let text = std::fs::read_to_string(EN_JSON).unwrap();
    let mut codes: Vec<&api::Problem> = PROBLEMS.iter().collect();
    codes.sort_by(|a, b| a.code.cmp(b.code));
    let line = |p: &api::Problem| format!("\"problem.{}\": {}", p.code, Json::Str(p.message.to_string()).to_text());
    let mut out: Vec<String> = Vec::new();
    let mut placed = false;
    for l in text.lines() {
        let is_code_line = l.strip_prefix("\"problem.").is_some_and(|r| r.split('"').next().is_some_and(|k| k.contains('.')));
        if is_code_line {
            if !placed {
                for p in &codes {
                    out.push(format!("{},", line(p)));
                }
                placed = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    assert!(placed, "the catalog had no problem. lines to replace");
    let mut s = out.join("\n");
    s.push('\n');
    std::fs::write(EN_JSON, s).unwrap();
}

// ---- (d) the OpenAPI document ---------------------------------------------------------------------------------------------

/// `x-webmv-codes` of a route are exact: every error status the route declares has a code of that status among them, and no code
/// of a status the route does not declare (beyond the generic 400, 401, 403, 404, 415, 429 and 500) is listed.
#[test]
fn a_routes_codes_are_exact_for_the_statuses_it_declares() {
    let doc = api::openapi_document();
    let Some(Json::Obj(paths)) = doc.get("paths") else { panic!("no paths") };
    let generic = [400u16, 401, 403, 404, 415, 429, 500];
    let mut bad = Vec::new();
    for (path, ops) in paths {
        let Json::Obj(ops) = ops else { continue };
        for (method, op) in ops {
            if op.get("x-webmv-json-api") == Some(&Json::Bool(false)) {
                continue;
            }
            let at = format!("{} {}", method.to_ascii_uppercase(), path);
            let codes: Vec<String> = match op.get("x-webmv-codes") {
                Some(Json::Arr(a)) => a.iter().filter_map(|c| if let Json::Str(s) = c { Some(s.clone()) } else { None }).collect(),
                _ => continue,
            };
            let declared: Vec<u16> = match op.get("responses") {
                Some(Json::Obj(r)) => r.iter().filter_map(|(k, _)| k.parse::<u16>().ok()).filter(|s| *s >= 400).collect(),
                _ => Vec::new(),
            };
            let status_of = |c: &str| PROBLEMS.iter().find(|p| p.code == c).map(|p| p.status).unwrap_or(0);
            for s in &declared {
                if !generic.contains(s) && !codes.iter().any(|c| status_of(c) == *s || api::ALSO.iter().any(|(a, st)| a == c && st == s)) {
                    bad.push(format!("{}: declares {} but lists no code with that status", at, s));
                }
            }
            for c in &codes {
                let s = status_of(c);
                if !generic.contains(&s) && !declared.contains(&s) && !api::ALSO.iter().any(|(a, st)| a == c && declared.contains(st)) {
                    bad.push(format!("{}: lists {} ({}) but does not declare that status", at, c, s));
                }
            }
        }
    }
    assert!(bad.is_empty(), "\n{}\n", bad.join("\n"));
}

#[test]
fn the_openapi_codes_are_registry_codes() {
    let doc = api::openapi_document();
    let Some(Json::Obj(paths)) = doc.get("paths") else { panic!("no paths") };
    let mut bad = Vec::new();
    for (path, ops) in paths {
        let Json::Obj(ops) = ops else { continue };
        for (method, op) in ops {
            if method == "servers" {
                continue;
            }
            let at = format!("{} {}", method.to_ascii_uppercase(), path);
            match op.get("x-webmv-codes") {
                Some(Json::Arr(codes)) => {
                    for c in codes {
                        match c {
                            Json::Str(c) if PROBLEMS.iter().any(|p| p.code == c) => {}
                            other => bad.push(format!("{}: {:?} is not a registry code", at, other)),
                        }
                    }
                }
                _ => {
                    if op.get("x-webmv-json-api") != Some(&Json::Bool(false)) {
                        bad.push(format!("{}: no x-webmv-codes", at));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "\n{}\n", bad.join("\n"));
}
