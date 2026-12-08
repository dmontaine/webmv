// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `describe --json`: the machine-readable language reference, generated from the parser's and the
//! checker's own tables (nothing here is written out by hand twice).

use crate::codes::all_codes;
use crate::json::J;
use basic_syntax::tables::*;

/// What replaces a removed statement or function, for `explain` and the `replacement` member.
fn replacement(name: &str) -> Option<String> {
    REMOVED_STATEMENTS.iter().chain(REMOVED_FUNCTIONS_2A.iter()).chain(REMOVED_FUNCTIONS.iter()).find(|(n, _)| *n == name).map(|(_, r)| respell_text(r))
}

pub fn describe_json() -> J {
    let statements: Vec<J> = VERBS
        .iter()
        .map(|v| {
            let status = statement_status(v.name);
            let mut fields = vec![
                ("name", J::s(&spelled(v.name))),
                ("status", J::s(status)),
                ("category", J::s(v.category)),
                ("keywords", J::Arr(v.keywords.split(' ').filter(|k| !k.is_empty()).map(|k| J::s(&spelled(k))).collect())),
                ("takes_clauses", J::Bool(v.takes_clauses())),
                ("needs_then_or_else", J::Bool(v.needs_clause())),
                ("removed", J::Bool(status == "removed")),
                ("assigns", J::Arr(v.targets.split(' ').filter(|k| !k.is_empty()).map(J::s).collect())),
                // DF-27: the shapes the statement may take (groups, counts, kinds, and whether its clauses run); empty for a statement that has no row
                ("shapes", crate::shapes::shapes_json(v.name)),
            ];
            if status == "removed" {
                fields.push(("replacement", J::s(&replacement(v.name).unwrap_or_default())));
            }
            if status == "not_yet_available" {
                fields.push(("reason", J::s(not_yet_reason(v.name))));
            }
            // signature, meaning and example: written for the statements people use, derived from the tables for the rest
            match crate::reference::statement_entry(v.name) {
                Some(e) => {
                    fields.push(("signature", J::s(e.signature)));
                    fields.push(("meaning", J::s(e.line)));
                    fields.push(("example", J::s(e.example)));
                    fields.push(("described", J::Bool(true)));
                }
                None => {
                    let kws: Vec<&str> = v.keywords.split(' ').filter(|k| !k.is_empty()).collect();
                    let sig = if kws.is_empty() { v.name.to_string() } else { format!("{} ... [{}]", v.name, kws.join(" | ")) };
                    let meaning = match status {
                        "removed" => format!("removed: write {}", replacement(v.name).unwrap_or_else(|| "its replacement".to_string())),
                        "not_yet_available" => format!("a {} statement that is not yet available", v.category),
                        _ => format!("a {} statement", v.category),
                    };
                    fields.push(("signature", J::s(&sig)));
                    fields.push(("meaning", J::s(&meaning)));
                    fields.push(("example", J::s("")));
                    fields.push(("described", J::Bool(false)));
                }
            }
            J::obj(fields)
        })
        .collect();
    // every function the language knows, each marked `runs`, `not_yet_available` or `removed`
    let function_list: Vec<J> = FUNCTIONS
        .iter()
        .chain(REMOVED_FUNCTIONS_2A.iter().map(|(n, _)| n).filter(|n| !FUNCTIONS.contains(*n)))
        .map(|n| {
            let status = function_status(n);
            let mut fields = vec![("name", J::s(&spelled(n))), ("status", J::s(status))];
            if status == "removed" {
                fields.push(("replacement", J::s(&replacement(n).unwrap_or_default())));
            }
            match crate::reference::function_entry(n) {
                Some(e) => {
                    fields.push(("signature", J::s(e.signature)));
                    fields.push(("meaning", J::s(e.line)));
                    fields.push(("example", J::s(e.example)));
                    fields.push(("described", J::Bool(true)));
                }
                None => {
                    let meaning = match status {
                        "removed" => format!("removed: write {}", replacement(n).unwrap_or_else(|| "its replacement".to_string())),
                        "not_yet_available" => "a built-in function that is not yet available".to_string(),
                        _ => "a built-in function".to_string(),
                    };
                    fields.push(("signature", J::s(&format!("{}(...)", n))));
                    fields.push(("meaning", J::s(&meaning)));
                    fields.push(("example", J::s("")));
                    fields.push(("described", J::Bool(false)));
                }
            }
            J::obj(fields)
        })
        .collect();
    // the named values that stand where @ variables did, with the formats and kinds `format` and `parse` know
    let named_values: Vec<J> = NAMED_CONSTANTS
        .iter()
        .map(|(n, m)| ("constant", n, m))
        .chain(NAMED_VALUES.iter().map(|(n, m)| ("value", n, m)))
        .map(|(k, n, m)| J::obj(vec![("name", J::s(n)), ("kind", J::s(k)), ("meaning", J::s(m))]))
        .collect();
    let formats: Vec<J> = NAMED_FORMATS.iter().map(|(n, k, ex)| J::obj(vec![("name", J::s(n)), ("applies_to", J::s(k)), ("example", J::s(ex))])).collect();
    let removed_operators: Vec<J> = REMOVED_OPERATORS.iter().map(|(o, n)| J::obj(vec![("spelling", J::s(o)), ("replacement", J::s(n))])).collect();
    let structured: Vec<J> = STRUCTURED.iter().map(|(n, s)| J::obj(vec![("name", J::s(n)), ("syntax", J::s(s))])).collect();
    let clauses: Vec<J> = CLAUSES.iter().map(|(n, m)| J::obj(vec![("name", J::s(n)), ("meaning", J::s(m))])).collect();
    let operators: Vec<J> = OPERATORS.iter().map(|(s, m, p)| J::obj(vec![("spelling", J::s(s)), ("meaning", J::s(m)), ("precedence", J::Num(*p as i64))])).collect();
    let directives: Vec<J> = DIRECTIVES
        .iter()
        .map(|(n, m)| J::obj(vec![("name", J::s(&format!("${}", spelled(n)))), ("meaning", J::s(m)), ("removed", J::Bool(m.starts_with("REMOVED")))]))
        .collect();
    // an @ variable that has a named form (fm, today(), session.user ...) is removed; the writable ones are gone
    let at_vars: Vec<J> = AT_VARS
        .iter()
        .filter(|(n, _)| !AT_REPLACEMENTS.iter().any(|(r, _)| r == n) && !AT_WRITABLE_GONE.contains(n))
        .map(|(n, w)| J::obj(vec![("name", J::s(&format!("@{}", n))), ("assignable", J::Bool(*w))]))
        .collect();
    let removed_at: Vec<J> = AT_VARS
        .iter()
        .filter(|(n, _)| AT_REPLACEMENTS.iter().any(|(r, _)| r == n) || AT_WRITABLE_GONE.contains(n))
        .map(|(n, _)| {
            let r = AT_REPLACEMENTS.iter().find(|(x, _)| x == n).map(|(_, r)| *r).unwrap_or("a variable of the program's own");
            J::obj(vec![("name", J::s(&format!("@{}", n))), ("replacement", J::s(r))])
        })
        .collect();
    let removed_fns: Vec<J> = REMOVED_FUNCTIONS.iter().map(|(n, w)| J::obj(vec![("name", J::s(n)), ("replacement", J::s(w))])).collect();
    let codes: Vec<J> = all_codes()
        .iter()
        .map(|c| {
            J::obj(vec![
                ("code", J::s(c.code)),
                ("severity", J::s(c.severity.text())),
                ("stage", J::s(c.stage.text())),
                ("title", J::s(c.title)),
                ("explanation", J::s(&crate::codes::with_cli(c.explanation))),
                ("example", J::s(c.bad)),
                ("corrected_example", J::s(c.good)),
                ("fixable", J::Bool(c.fixable)),
            ])
        })
        .collect();
    let retired: Vec<J> = crate::codes::RETIRED_CODES
        .iter()
        .map(|r| J::obj(vec![("code", J::s(r.code)), ("successor", r.successor.map_or(J::Null, J::s)), ("reason", J::s(r.reason))]))
        .collect();
    J::obj(vec![
        ("language", J::s("WebMV BASIC")),
        ("reference_version", J::Num(2)),
        ("statements", J::Arr(statements)),
        ("structured_statements", J::Arr(structured)),
        ("clauses", J::Arr(clauses)),
        ("operators", J::Arr(operators)),
        ("operator_words", J::strs(OPERATOR_WORDS)),
        ("reserved_words", J::strs(RESERVED)),
        ("reserved_field_names", J::Arr(std::iter::once("id").chain(RESERVED_FIELD_LANGUAGE.iter().copied()).map(J::s).collect())),
        ("reserved_file_names", J::Arr(RESERVED_FILE_LANGUAGE.iter().chain(RESERVED_FIELD_LANGUAGE.iter()).map(|s| J::s(s)).collect())),
        ("reserved_program_names", J::strs(RESERVED_PROGRAM_NAMES)),
        ("directives", J::Arr(directives)),
        ("at_variables", J::Arr(at_vars)),
        ("removed_at_variables_with_replacement", J::Arr(removed_at)),
        ("removed_at_variables", J::strs(&AT_REMOVED.iter().map(|n| format!("@{}", n)).collect::<Vec<_>>())),
        ("functions", J::strs(&FUNCTIONS.iter().map(|f| spelled(f)).collect::<Vec<_>>())),
        ("function_list", J::Arr(function_list)),
        ("named_values", J::Arr(named_values)),
        ("named_formats", J::Arr(formats)),
        ("format_options", J::strs(FORMAT_OPTIONS)),
        ("parse_kinds", J::strs(PARSE_KINDS)),
        ("removed_operators", J::Arr(removed_operators)),
        ("restricted_functions", J::strs(RESTRICTED_FUNCTIONS)),
        ("removed_functions", J::Arr(removed_fns)),
        ("api_types", J::strs(API_TYPES)),
        // the first batch of enhancements: the types of LOCAL variables and ordinary parameters, and the argument-passing marks
        ("local_types", J::strs(LOCAL_TYPES)),
        ("parameter_marks", J::strs(&["byval", "byref"])),
        ("common_lifetimes", J::strs(&["session", "run"])),
        ("diagnostics", J::Arr(codes)),
        // DF-32 (C1): the numbers that are never emitted again, each with the code that took its cases (or null) and why; `diagnostics` stays registered codes only
        ("retired_codes", J::Arr(retired)),
    ])
}

/// `explain CODE`.
pub fn explain(code: &str) -> Option<String> {
    let Some(c) = crate::codes::lookup(code) else { return crate::codes::explain_retired(code) };
    let reported = match c.stage {
        basic_syntax::codes::Stage::Checker => format!("{} check", crate::codes::CLI),
        basic_syntax::codes::Stage::Compile => format!("the compiler ({} run, deploy, test) - not by {} check", crate::codes::CLI, crate::codes::CLI),
    };
    let mut s = format!("{} ({}): {}\n\nReported by: {}\n\n{}\n", c.code, c.severity.text(), c.title, reported, crate::codes::with_cli(c.explanation));
    if !c.bad.is_empty() {
        s.push_str("\nExample that produces it:\n");
        for l in c.bad.lines() {
            s.push_str(&format!("    {}\n", l));
        }
        s.push_str("\nCorrected:\n");
        for l in c.good.lines() {
            s.push_str(&format!("    {}\n", l));
        }
    }
    if crate::removed::BATCH_CODES.contains(&c.code) {
        s.push_str(&format!("\n`{} convert PATH... --write` rewrites this where it can and lists the rest.\n", crate::codes::CLI));
    } else if c.fixable {
        s.push_str(&format!("\n`{} lint --fix` repairs this mechanically.\n", crate::codes::CLI));
    }
    Some(s)
}

/// `explain NAME` for a removed statement, function or operator: what replaces it.
pub fn explain_removed(name: &str) -> Option<String> {
    let n = name.to_ascii_lowercase();
    let n = canonical(&n).map(String::from).unwrap_or(n);
    if TERMINAL_STATEMENTS.contains(&n.as_str()) || TERMINAL_FUNCTIONS.contains(&n.as_str()) || TERMINAL_AT.contains(&n.trim_start_matches('@')) {
        return Some(format!(
            "{} is removed (B0276): WebMV has no terminal.  Write {} instead.\n\n`{} convert PATH...` never drops such a line: it lists it for a person.\n",
            spelled(&n).to_uppercase(),
            replacement(&n).unwrap_or_else(|| "a parameter for a value the program needs, a form for a person's answer".to_string()),
            crate::codes::CLI
        ));
    }
    if let Some(r) = replacement(&n) {
        return Some(format!("{} is removed: write {} instead.\n\n`{} convert PATH... --write` rewrites it where it can.\n", spelled(&n).to_uppercase(), r, crate::codes::CLI));
    }
    REMOVED_OPERATORS
        .iter()
        .find(|(o, _)| o.split(' ').any(|w| w.eq_ignore_ascii_case(name)))
        .map(|(o, r)| format!("{} is removed: write {} instead.\n\n`{} convert PATH... --write` rewrites it.\n", o, r, crate::codes::CLI))
}
