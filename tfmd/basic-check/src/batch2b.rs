// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Batch 2b (the parts that need no storage step): OCONV / ICONV / FMT folded into `format` and `parse`, the
//! `@` variables as named values, `$INCLUDE` / `$INSERT` as `use`, matrices and COMMON gone, one type
//! vocabulary.  Each removed form is a compile error naming its replacement, with the rewrite attached when
//! it is mechanical (`wmv basic convert` applies it) and the reason there is none when it is not.

use crate::analysis::{distance, Analysis};
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::removed::removed_diag;
use crate::SourceInfo;
use basic_syntax::codes::Severity;
use basic_syntax::mask::mask_to_options;
use basic_syntax::tables::{is_format_pattern, FORMAT_OPTIONS, AT_REPLACEMENTS, AT_WRITABLE_GONE, NAMED_CONSTANTS, NAMED_FORMATS, NAMED_VALUES, OLD_TYPE_NAMES, PARSE_KINDS};
use basic_syntax::walk::{walk_all_exprs, walk_stmts};
use basic_syntax::*;
use std::collections::BTreeSet;

/// The codes of this batch the converter acts on and counts.
pub const BATCH_2B_CODES: &[&str] = &["B0198", "B0199", "B0201", "B0202", "B0203", "B0204", "B0205"];

/// Is the dotted word at `toks[i]` a NAME (made or called as one) rather than a member of a value?  A name is made or called by
/// `const a.b`, `function a.b`, `call a.b`; it is a parameter of a routine's header, a label (defined `a.b:` or jumped to by `goto`,
/// `gosub`, `on ... gosub`), or a built-in called by its old dotted spelling (`date.add(...)`).
fn is_dotted_name_site(toks: &[basic_syntax::lexer::Token], i: usize, legacy: bool) -> bool {
    use basic_syntax::lexer::Tok;
    use basic_syntax::tables::DOTTED_BUILTINS;
    let first_is = |words: &[&str]| toks.first().is_some_and(|f| matches!(&f.tok, Tok::Name(p) if words.contains(&p.as_str())));
    // an old program (read with `legacy_dots`): every dotted word is a name
    if legacy {
        return true;
    }
    if i > 0 {
        let after_decl = matches!(&toks[i - 1].tok, Tok::Name(p) if matches!(p.as_str(), "const" | "enum" | "function" | "subroutine" | "program" | "local" | "shared" | "deffun" | "dim" | "call" | "use" | "equate" | "common" | "private"));
        let in_header = matches!(&toks[i - 1].tok, Tok::P('(') | Tok::P(',')) && first_is(&["function", "subroutine", "program", "test", "deffun", "local", "public", "private", "restricted"]);
        if after_decl || in_header || first_is(&["goto", "gosub", "on"]) {
            return true;
        }
    }
    if i == 0 && toks.get(1).is_some_and(|n| n.tok == Tok::P(':')) {
        return true;
    }
    DOTTED_BUILTINS.contains(&toks[i].raw.to_ascii_lowercase().as_str()) && toks.get(i + 1).is_some_and(|n| n.tok == Tok::P('(') && !n.space_before)
}

fn text<'a>(src: &'a str, e: &Expr) -> &'a str {
    src.get(e.span().start..e.span().end).unwrap_or("")
}

fn operand(src: &str, e: &Expr) -> String {
    match e {
        Expr::Name(..) | Expr::Num(..) | Expr::Str(..) | Expr::Call(..) | Expr::Paren(..) | Expr::Field(..) | Expr::At(..) | Expr::Substr(..) => text(src, e).to_string(),
        _ => format!("({})", text(src, e)),
    }
}

fn quoted(s: &str) -> String {
    if !s.contains('\'') {
        format!("'{}'", s)
    } else {
        format!("\"{}\"", s)
    }
}

fn is_call(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Call(n, a, _) if n == name && a.is_empty())
}

/// The program says it works on the old internal forms (`$LEGACY_FORMS`, any spelling): a scaled number is an integer there.
fn has_legacy_directive(src: &str) -> bool {
    src.lines().any(|l| {
        let l = l.trim_start().to_ascii_lowercase();
        l.starts_with("$legacy") && l[7..].starts_with(['.', '_', 'f'])
    })
}

/// A scaled number is only a scaled integer in a program that holds `$LEGACY_FORMS` (which the converter reads and drops); elsewhere a
/// number is already in its stored form (a decimal), and dividing it by 100 would be wrong - so the rewrite is not made, and the
/// reason is given (the directive itself is refused: the advice is the current way of each case).
fn scaled_form_unknown(code: &str) -> String {
    format!(
        "the money code {} needs to know the form of the value: a stored number (a decimal) is written format(x, decimals = 2) with no division, a scaled integer the program made (cents) is written format(x / 100, decimals = 2); the converter cannot tell which this value is, so write it by hand",
        code
    )
}

/// `oconv(x, code)` as the named conversions say it, or why the converter cannot.
fn rewrite_oconv(src: &str, arg: &Expr, code: &str, legacy: bool) -> Result<String, String> {
    let x = text(src, arg);
    let up = code.to_ascii_uppercase();
    // today() is already a date value: it is formatted as it is, never taken through iso_date (which wants a day number)
    let is_today = is_call(arg, "date") || matches!(arg, Expr::At(n, _) if n.trim_start_matches('@').eq_ignore_ascii_case("date")) || is_call(arg, "today");
    let day = if is_today { "today()".to_string() } else { format!("iso_date({})", x) };
    if let Some(rest) = up.strip_prefix('D') {
        // D, D2/, D4-, DE, D4Y, DY, DM, DD, DMA ...
        let rest_nodigit = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        match rest_nodigit {
            "Y" => return Ok(format!("year({})", day)),
            "M" => return Ok(format!("month({})", day)),
            "D" => return Ok(format!("day({})", day)),
            "MA" => return Ok(format!("upcase(format({}, 'MMM'))", day)),
            _ => {}
        }
        let mut yd = 4;
        let mut sep: Option<char> = None;
        let mut euro = false;
        for ch in rest.chars() {
            match ch {
                '2' => yd = 2,
                '4' => yd = 4,
                '/' | '-' | '.' | ' ' => sep = Some(ch),
                'E' => euro = true,
                _ => return Err(format!("the date code {} has no named form", code)),
            }
        }
        return Ok(match (rest.is_empty(), sep, euro, yd) {
            (true, _, _, _) => format!("upcase(format({}, 'DD MMM YYYY'))", day),
            (false, Some('/'), false, 4) => format!("format({}, 'date.short')", day),
            (false, None, false, _) if rest.chars().all(|c| c.is_ascii_digit()) => format!("upcase(format({}, 'DD MMM {}'))", day, if yd == 2 { "YY" } else { "YYYY" }),
            (false, s, e, y) => {
                let s = s.unwrap_or('/');
                let yy = if y == 2 { "YY" } else { "YYYY" };
                let pat = if e { format!("DD{s}MM{s}{yy}") } else { format!("MM{s}DD{s}{yy}") };
                format!("format({}, '{}')", day, pat)
            }
        });
    }
    if up.starts_with("MD") || up.starts_with("MR") {
        let rest = &up[2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let n: u32 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| "a scale that is not a number".to_string())? };
        let flags = &rest[digits.len()..];
        if flags.chars().any(|c| !matches!(c, ',' | '$')) {
            return Err(format!("the money code {} has a flag with no named form (Z, P and the like)", code));
        }
        if n > 0 && !legacy {
            return Err(scaled_form_unknown(code));
        }
        let scaled = if n == 0 { operand(src, arg) } else { format!("{} / {}", operand(src, arg), 10u64.pow(n.min(18))) };
        let (comma, dollar) = (flags.contains(','), flags.contains('$'));
        return Ok(match (comma, dollar) {
            (false, false) => format!("format({}, decimals = {})", scaled, n),
            (true, false) => format!("format({}, 'number', decimals = {})", scaled, n),
            (true, true) if n == 2 => format!("format({}, 'money')", scaled),
            (true, true) => format!("format({}, 'money', decimals = {})", scaled, n),
            (false, true) => return Err("a dollar sign without thousands separators has no named form".to_string()),
        });
    }
    match up.as_str() {
        "MCU" => return Ok(format!("upcase({})", x)),
        "MCL" => return Ok(format!("downcase({})", x)),
        "MCT" => return Err("MCT (capitalise each word) has no function yet".to_string()),
        // T6: MT hh:mi, MTS hh:mi:ss (24-hour), MTH hh:miam, MTHS hh:mi:ssam (12-hour with the AM / PM marker)
        "MTS" | "MT" | "MTH" | "MTHS" if is_call(arg, "time") => {
            let pattern = match up.as_str() {
                "MT" => "hh:mi",
                "MTS" => "hh:mi:ss",
                "MTH" => "hh:miam",
                _ => "hh:mi:ssam",
            };
            return Ok(format!("format(now(), '{pattern}')"));
        }
        "MTS" | "MT" | "MTH" | "MTHS" => return Err("a time in seconds has no named form unless it is time(): the stored time is a time value".to_string()),
        _ => {}
    }
    // G: group extract, G{skip}{delimiter}{count}
    if let Some(g) = up.strip_prefix('G') {
        let c: Vec<char> = code[1..].chars().collect();
        let _ = g;
        let skip: String = c.iter().take_while(|ch| ch.is_ascii_digit()).collect();
        let rest: Vec<char> = c.iter().skip(skip.len()).copied().collect();
        if let Some((d, cnt)) = rest.split_first() {
            let cnt: String = cnt.iter().collect();
            if !d.is_ascii_digit() && !cnt.is_empty() && cnt.chars().all(|ch| ch.is_ascii_digit()) {
                let s: usize = if skip.is_empty() { 0 } else { skip.parse().unwrap_or(0) };
                return Ok(format!("field({}, {}, {}, {})", x, quoted(&d.to_string()), s + 1, cnt));
            }
        }
        return Err(format!("the group code {} is not of the form G{{skip}}{{delimiter}}{{count}}", code));
    }
    // L, R, T masks are what a fixed-width column is
    if matches!(up.chars().next(), Some('L' | 'R' | 'T')) && code.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '%' | '*' | '.' | '-' | '(' | ')' | ' ')) && !code.contains('\'') {
        let o = mask_to_options(code)?;
        return Ok(if o.is_empty() { format!("format({})", x) } else { format!("format({}, {})", x, o) });
    }
    Err(format!("the code {} has no named form", code))
}

/// `iconv(x, code)`: text into the old internal forms, by `parse`.
fn rewrite_iconv(src: &str, arg: &Expr, code: &str, legacy: bool) -> Result<String, String> {
    let x = text(src, arg);
    let up = code.to_ascii_uppercase();
    if up.starts_with('D') {
        return Ok(format!("day_number(parse({}, 'date'))", x));
    }
    if up.starts_with("MD") || up.starts_with("MR") {
        let rest = &up[2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let n: u32 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| "a scale that is not a number".to_string())? };
        if rest[digits.len()..].chars().any(|c| !matches!(c, ',' | '$')) {
            return Err(format!("the money code {} has a flag with no named form", code));
        }
        if n > 0 && !legacy {
            return Err(scaled_form_unknown(code));
        }
        return Ok(if n == 0 { format!("parse({}, 'integer')", x) } else { format!("(parse({}, 'number({})') * {})", x, n, 10u64.pow(n.min(18))) });
    }
    Err(format!("the code {} has no named form", code))
}

fn quoted_end(src: &str, from: usize) -> usize {
    src[from..].find('\n').map(|i| from + i).unwrap_or(src.len())
}

/// T3: a literal date pattern that holds the letters `am` outside double quotes (any case) meant text and a month before `am` was a
/// token.  The warning goes until 1 June 2027.
pub fn pattern_am_warning(f: &str) -> Option<String> {
    if !is_format_pattern(f) {
        return None;
    }
    // outside the quoted text only
    let mut outside = String::new();
    let mut quoted = false;
    for c in f.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted {
            outside.push(c);
        }
    }
    if outside.to_ascii_lowercase().contains("am") {
        Some(format!("pattern.am: {:?} holds am, which writes the AM or PM marker now (and makes hh and h a 12-hour clock); to write the letters as text put them in double quotes, \"am\"", f))
    } else {
        None
    }
}

/// The names of the formats, for a did-you-mean.
fn near_format(n: &str) -> Option<&'static str> {
    NAMED_FORMATS.iter().map(|(f, _, _)| (distance(n, f), *f)).filter(|(d, _)| *d <= 3).min_by_key(|(d, _)| *d).map(|(_, f)| f)
}

pub fn check(info: &SourceInfo, parsed: &Parsed, a: &Analysis) -> Vec<Diagnostic> {
    let file = info.file;
    let src = info.src;
    let program = &parsed.program;
    let mut out: Vec<Diagnostic> = Vec::new();
    let legacy_program = has_legacy_directive(src);
    let user_defined = |n: &str| a.functions.contains(n) || a.matrices.contains(n) || a.declared.contains(n) || a.routines.contains_key(n);
    let uses_status = {
        let mut u = false;
        walk_all_exprs(&program.body, &mut |_, e| {
            if matches!(e, Expr::Call(n, _, _) if n == "status") {
                u = true;
            }
        });
        u
    };

    // ---- FMT, OCONV, ICONV, and the names `format` and `parse` take
    walk_all_exprs(&program.body, &mut |_, e| {
        let Expr::Call(name, args, sp) = e else { return };
        if user_defined(name) || name.starts_with('@') {
            return;
        }
        let name_end = sp.start + name.len();
        match (name.as_str(), args.len()) {
            ("fmt", 2) => {
                let msg = "FMT() is removed: write format(x, decimals = 2, width = 10, align = 'right') (the options replace the mask string); `wmv basic convert` rewrites a literal mask";
                let opts = match &args[1] {
                    Expr::Str(m, _, _) => mask_to_options(m),
                    // a width worked out (`w : 'L'`, `(w - 1)`): the width is an expression, the justification a letter
                    Expr::Binary(BinOp::Cat, w, j, _) if matches!(&**j, Expr::Str(l, _, _) if matches!(l.to_ascii_uppercase().as_str(), "L" | "R" | "C")) => {
                        let Expr::Str(l, _, _) = &**j else { unreachable!() };
                        let a = match l.to_ascii_uppercase().as_str() {
                            "R" => "right",
                            "C" => "center",
                            _ => "left",
                        };
                        Ok(format!("width = {}, align = '{}'", text(src, w), a))
                    }
                    Expr::Num(n, _) => Ok(format!("width = {}, align = 'left'", n)),
                    Expr::Paren(..) => Ok(format!("width = {}, align = 'left'", text(src, &args[1]))),
                    _ => Err("the mask is not a literal: write the options of format by hand".to_string()),
                };
                let outcome = opts.map(|o| if o.is_empty() { format!("format({})", text(src, &args[0])) } else { format!("format({}, {})", text(src, &args[0]), o) });
                match outcome {
                    Ok(t) => out.push(removed_diag(file, *sp, "B0199", Severity::Error, msg.into(), "write the options of format", vec![Edit { start: sp.start, end: sp.end, replacement: t }], None)),
                    Err(why) => out.push(removed_diag(file, *sp, "B0199", Severity::Error, msg.into(), "", vec![], Some(why))),
                }
            }
            ("oconv", 2) | ("iconv", 2) => {
                let is_o = name == "oconv";
                let msg = if is_o {
                    "OCONV() is removed: write format(value, 'date.short') and the other named formats, or upcase / downcase / field; `wmv basic convert` rewrites the common codes"
                } else {
                    "ICONV() is removed: write parse(text, 'date') or parse(text, 'number(2)'); `wmv basic convert` rewrites the common codes"
                };
                let outcome = match &args[1] {
                    Expr::Str(code, _, _) if !is_o && uses_status => Err(format!("the program calls status(), which ICONV set and parse does not ({} not rewritten)", code)),
                    Expr::Str(code, _, _) if is_o => rewrite_oconv(src, &args[0], code, legacy_program),
                    Expr::Str(code, _, _) => rewrite_iconv(src, &args[0], code, legacy_program),
                    _ => Err("the conversion code is not a literal: choose the named format by hand".to_string()),
                };
                match outcome {
                    Ok(t) => out.push(removed_diag(file, *sp, "B0198", Severity::Error, msg.into(), "write format / parse", vec![Edit { start: sp.start, end: sp.end, replacement: t }], None)),
                    Err(why) => out.push(removed_diag(file, *sp, "B0198", Severity::Error, msg.into(), "", vec![], Some(why))),
                }
                let _ = name_end;
            }
            ("format", n) if n >= 2 => {
                if let Some(Expr::Str(f, _, fsp)) = args.get(1) {
                    if let Some(w) = pattern_am_warning(f) {
                        out.push(mk(file, *fsp, "B0211", Severity::Warning, w));
                    }
                    if !NAMED_FORMATS.iter().any(|(x, _, _)| x == f) && !is_format_pattern(f) {
                        let hint = near_format(f).map(|h| format!(" (did you mean {}?)", h)).unwrap_or_default();
                        let names: Vec<&str> = NAMED_FORMATS.iter().map(|(x, _, _)| *x).collect();
                        out.push(mk(file, *fsp, "B0200", Severity::Error, format!("{:?} is not a named format or a date pattern{}: the formats are {}; a pattern is written with yyyy mm dd hh mi ss", f, hint, names.join(", "))));
                    }
                }
                // the options: name = value, after the value and the format
                for arg in args.iter().skip(1) {
                    let Expr::Binary(BinOp::Eq, l, r, _) = arg else { continue };
                    let Expr::Name(k, ksp) = &**l else { continue };
                    if !FORMAT_OPTIONS.contains(&k.as_str()) {
                        let near = FORMAT_OPTIONS.iter().map(|o| (distance(k, o), *o)).filter(|(d, _)| *d <= 3).min_by_key(|(d, _)| *d).map(|(_, o)| format!(" (did you mean {}?)", o)).unwrap_or_default();
                        out.push(mk(file, *ksp, "B0200", Severity::Error, format!("{} is not an option of format{}: the options are {}", k.to_uppercase(), near, FORMAT_OPTIONS.join(", "))));
                        continue;
                    }
                    let bad = |why: String, out: &mut Vec<Diagnostic>| out.push(mk(file, r.span(), "B0200", Severity::Error, format!("{}: {}", k, why)));
                    match (k.as_str(), &**r) {
                        ("decimals" | "width", Expr::Num(v, _)) if v.parse::<u32>().is_err() => bad("a whole number of 0 or more".into(), &mut out),
                        ("align", Expr::Str(v, _, _)) if !matches!(v.as_str(), "left" | "right" | "center") => bad(format!("{:?} is not an alignment: 'left', 'right' or 'center'", v), &mut out),
                        ("negative", Expr::Str(v, _, _)) if !matches!(v.as_str(), "minus" | "parentheses") => bad(format!("{:?} is not a way to show a negative number: 'minus' or 'parentheses'", v), &mut out),
                        ("fill", Expr::Str(v, _, _)) if v.chars().count() != 1 => bad("one character".into(), &mut out),
                        ("decimals" | "width" | "thousands", Expr::Str(..)) => bad("not text".into(), &mut out),
                        // LC-A (M1): a literal code must be one CLDR knows
                        ("currency", Expr::Str(v, _, _)) if !locales::is_currency(&v.to_ascii_uppercase()) => {
                            bad(format!("{:?} is not an ISO 4217 currency code CLDR knows (nearest: {})", v, locales::nearest_currencies(&v.to_ascii_uppercase()).join(", ")), &mut out)
                        }
                        ("currency_display", Expr::Str(v, _, _)) if !matches!(v.as_str(), "symbol" | "narrow" | "code") => bad(format!("{:?} is not a way to show a currency: 'symbol', 'narrow' or 'code'", v), &mut out),
                        ("locale", Expr::Str(v, _, _)) => {
                            if let Err(e) = locales::resolve(v) {
                                bad(e.message, &mut out)
                            }
                        }
                        _ => {}
                    }
                }
                // M9, L15 / clarification 18: a percent with a currency, and money in a locale that has no currency
                let named_expr = |key: &str| args.iter().skip(1).find_map(|a| match a {
                    Expr::Binary(BinOp::Eq, l, r, _) if matches!(&**l, Expr::Name(k, _) if k == key) => Some(&**r),
                    _ => None,
                });
                let has_currency = match named_expr("currency") {
                    Some(Expr::Str(..)) => Some(true),
                    Some(Expr::Name(n, _)) if n == "true" => Some(true),
                    Some(Expr::Name(n, _)) if n == "false" => Some(false),
                    Some(_) => None,
                    None => Some(false),
                };
                if let (Some(Expr::Str(f, _, fsp)), Some(true)) = (args.get(1), has_currency) {
                    if f == "percent" {
                        out.push(mk(file, *fsp, "B0200", Severity::Error, "format.currency: a percent has no currency: leave currency out of a percent".to_string()));
                    }
                }
                if let (Some(Expr::Str(f, _, fsp)), Some(false), Some(Expr::Str(tag, _, _))) = (args.get(1), has_currency, named_expr("locale")) {
                    if f == "money" && named_expr("currency").is_none() {
                        if let Ok(l) = locales::resolve(tag) {
                            if l.own_currency().is_none() {
                                out.push(mk(file, *fsp, "B0200", Severity::Error, format!("format.currency: the locale {} has no currency of its own: write currency = 'EUR' (an ISO 4217 code)", l.tag)));
                            }
                        }
                    }
                }
            }
            ("parse", n) if n >= 2 => {
                if let Some(Expr::Str(k, _, ksp)) = args.get(1) {
                    let base = k.split('(').next().unwrap_or("");
                    if !PARSE_KINDS.contains(&base) {
                        out.push(mk(file, *ksp, "B0200", Severity::Error, format!("{:?} is not a kind parse can make: the kinds are {}", k, PARSE_KINDS.join(", "))));
                    }
                }
                if let Some(Expr::Str(f, _, fsp)) = args.get(2) {
                    if let Some(w) = pattern_am_warning(f) {
                        out.push(mk(file, *fsp, "B0211", Severity::Warning, w));
                    }
                    if !NAMED_FORMATS.iter().any(|(x, _, _)| x == f) && !is_format_pattern(f) {
                        let hint = near_format(f).map(|h| format!(" (did you mean {}?)", h)).unwrap_or_default();
                        out.push(mk(file, *fsp, "B0200", Severity::Error, format!("{:?} is not a named format{}", f, hint)));
                    }
                }
                // LC-A: literal `locale =` and `currency =` of parse
                for arg in args.iter().skip(2) {
                    let Expr::Binary(BinOp::Eq, l, r, _) = arg else { continue };
                    let (Expr::Name(k, _), Expr::Str(v, _, vsp)) = (&**l, &**r) else { continue };
                    match k.as_str() {
                        "locale" => {
                            if let Err(e) = locales::resolve(v) {
                                out.push(mk(file, *vsp, "B0200", Severity::Error, format!("locale: {}", e.message)));
                            }
                        }
                        "currency" if !locales::is_currency(&v.to_ascii_uppercase()) => {
                            out.push(mk(file, *vsp, "B0200", Severity::Error, format!("currency: {:?} is not an ISO 4217 currency code CLDR knows (nearest: {})", v, locales::nearest_currencies(&v.to_ascii_uppercase()).join(", "))));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    });

    // ---- matrices, MAT statements and COMMON
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Generic { verb, .. } => {
            let (code, msg) = match verb.as_str() {
                "dim" | "redim" | "mat" | "matparse" | "matbuild" => ("B0201", format!("{} is removed: a matrix is a list, a collection or a record value", verb.to_uppercase())),
                "matread" | "matreadl" | "matreadu" => ("B0201", format!("{} is removed: READ the record into a variable (a record value once fields have names)", verb.to_uppercase())),
                "matwrite" | "matwriteu" => ("B0201", format!("{} is removed: WRITE the record from a variable", verb.to_uppercase())),
                "clearcommon" => ("B0202", "CLEARCOMMON is removed with COMMON: module-level variables and session values have no common block to clear".to_string()),
                _ => return,
            };
            let vsp = Span { end: s.span.start + verb.len(), ..s.span };
            out.push(removed_diag(file, vsp, code, Severity::Error, msg, "", vec![], Some(format!("{} needs a person: the shape of the data decides the list, collection or record value that replaces it", verb.to_uppercase()))));
        }
        StmtKind::Common { name, .. } => {
            let shown = name.as_ref().map(|n| format!(" /{}/", n.to_uppercase())).unwrap_or_default();
            out.push(removed_diag(
                file,
                Span { end: s.span.start + 6.min(s.span.end - s.span.start), ..s.span },
                "B0202",
                Severity::Error,
                format!("COMMON{} is removed: share state through module-level variables of a module (USE) or session values", shown),
                "",
                vec![],
                Some("COMMON needs a person: which program owns each variable, and for how long it lives, decides the module".to_string()),
            ));
        }
        _ => {}
    });
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Mat(n, sp) = e {
            out.push(removed_diag(file, *sp, "B0201", Severity::Error, format!("MAT {} is removed: a matrix is a list, a collection or a record value", n.to_uppercase()), "", vec![], Some("MAT needs a person".to_string())));
        }
    });

    // ---- @ variables
    let mut assigned_at: BTreeSet<String> = BTreeSet::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::At(n, _), .. } = &s.kind {
            assigned_at.insert(n.clone());
        }
    });
    let mut seen_at: BTreeSet<usize> = BTreeSet::new();
    walk_all_exprs(&program.body, &mut |_, e| {
        let Expr::At(n, sp) = e else { return };
        if !seen_at.insert(sp.start) {
            return;
        }
        // the span covers `@name`
        let upper = n.to_uppercase();
        if AT_WRITABLE_GONE.contains(&n.as_str()) && assigned_at.contains(n) {
            out.push(removed_diag(
                file,
                *sp,
                "B0203",
                Severity::Error,
                format!("@{} is removed: it was a writable system variable, and a program keeps its own variable instead (`wmv basic convert` writes at_{})", upper, n.replace('.', "_")),
                &format!("write the variable at_{}", n.replace('.', "_")),
                vec![Edit { start: sp.start, end: sp.end, replacement: format!("at_{}", n.replace('.', "_")) }],
                None,
            ));
            return;
        }
        if let Some((_, to)) = AT_REPLACEMENTS.iter().find(|(x, _)| x == n) {
            let is_const = NAMED_CONSTANTS.iter().any(|(c, _)| c == n);
            let clash = is_const && (a.assigned.contains_key(*to) || a.declared.contains(*to));
            let what = if is_const { "a constant of the language" } else { "a named value" };
            let msg = if n.starts_with("exception") {
                format!("@{} is removed: the error a catch takes is a value the catch names: `catch 'record.missing' as err`, then `{}` (err.code, err.message, err.field, err.line); `wmv basic convert` rewrites it", upper, to)
            } else {
                format!("@{} is removed: write {} ({}); `wmv basic convert` rewrites it", upper, to, what)
            };
            if clash {
                out.push(removed_diag(file, *sp, "B0203", Severity::Error, msg, "", vec![], Some(format!("the program has a variable of its own called {}", to.to_uppercase()))));
            } else {
                out.push(removed_diag(file, *sp, "B0203", Severity::Error, msg, &format!("write {}", to), vec![Edit { start: sp.start, end: sp.end, replacement: to.to_string() }], None));
            }
            return;
        }
        if AT_WRITABLE_GONE.contains(&n.as_str()) {
            out.push(removed_diag(file, *sp, "B0203", Severity::Error, format!("@{} is removed: writable system variables are gone, and this one has no named form (the host sets it)", upper), "", vec![], Some(format!("@{} has no named form: the program needs a person to say where the value now comes from", upper))));
        }
    });

    // ---- a constant or a named value is not assigned
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: t @ Expr::Name(n, sp), .. } = &s.kind {
            let _ = t;
            if NAMED_CONSTANTS.iter().any(|(c, _)| c == n) {
                out.push(mk(file, *sp, "B0206", Severity::Error, format!("{} is a constant of the language (a mark) and cannot be assigned: choose another name for the variable", n.to_uppercase())));
            } else if NAMED_VALUES.iter().any(|(c, _)| c == n) {
                out.push(mk(file, *sp, "B0206", Severity::Error, format!("{} is a named value of the session and cannot be assigned", n.to_uppercase())));
            }
        }
    });

    // ---- $INCLUDE and $INSERT: use
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Directive { name, args } = &s.kind {
            if name == "include" || name == "insert" {
                // a module is named by letters, digits and _ : the record's extension (keys.h) is not part of its name
                let last = args.split_whitespace().last().unwrap_or("");
                let stem = [".h", ".inc", ".bas"].iter().find_map(|e| last.strip_suffix(e)).unwrap_or(last);
                let module = stem.replace('.', "_");
                let msg = format!("${} is removed: write USE {} (a module's procedures and constants are callable once it is used); `wmv basic convert` rewrites it", name.to_uppercase(), module);
                let dsp = Span { end: s.span.start + name.len() + 1, ..s.span };
                if module.is_empty() {
                    out.push(removed_diag(file, dsp, "B0204", Severity::Error, msg, "", vec![], Some("the include names no record".to_string())));
                } else {
                    out.push(removed_diag(file, dsp, "B0204", Severity::Error, msg, "write USE", vec![Edit { start: s.span.start, end: s.span.end, replacement: format!("use {}", module) }], None));
                }
            }
        }
    });

    // ---- the dot has one meaning ("a member of"): a name written with one is an error naming the `_` form (B0207)
    {
        use basic_syntax::lexer::{lex, Tok};
        use basic_syntax::tables::{dot_allowed, DOTTED_BUILTINS};
        let lexed = lex(src);
        let mut used: BTreeSet<String> = BTreeSet::new();
        for l in &lexed.lines {
            for t in &l.toks {
                if let Tok::Name(n) = &t.tok {
                    used.insert(n.clone());
                }
            }
        }
        // the underscore spellings of the built-ins are words of the language too
        let builtin_words: BTreeSet<String> = DOTTED_BUILTINS.iter().map(|d| d.replace('.', "_")).collect();
        let mut found: Vec<(Span, String, String, bool, String)> = Vec::new();
        let mut claimed: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        // `status.paid`: the dot of an enum member says "a member of", which is what the dot is for
        let mut enum_names: BTreeSet<String> = BTreeSet::new();
        walk_stmts(&program.body, &mut |s| {
            if let StmtKind::Enum { name, .. } = &s.kind {
                enum_names.insert(name.clone());
            }
        });
        // `err.code`, `err.message`, `err.field`, `err.line` of a `catch ... as err`: members of the error value, not dotted names
        let mut catch_vars: BTreeSet<String> = BTreeSet::new();
        walk_stmts(&program.body, &mut |s| {
            if let StmtKind::Try { catches, .. } = &s.kind {
                for c in catches {
                    if let Some(v) = c.var() {
                        catch_vars.insert(v.to_ascii_lowercase());
                    }
                }
            }
        });
        for l in &lexed.lines {
            for (i, t) in l.toks.iter().enumerate() {
                let (raw, offset): (&str, usize) = match &t.tok {
                    // a dotted word is a member in an expression (names stage 1); it is a dotted NAME only where a name is made or called:
                    // `const a.b`, `function a.b`, `call a.b` ... (a member of a variable that is never assigned is checked with the dots)
                    Tok::Name(_) if t.raw.contains('.') && is_dotted_name_site(&l.toks, i, parsed.legacy_dots) => {
                        (t.raw.as_str(), 0)
                    }
                    // `$define TK.COLS 3` defines a name: it is a name like any other
                    Tok::Dir(n, args) if matches!(n.as_str(), "define" | "ifdef" | "ifndef") => {
                        let w = args.split_whitespace().next().unwrap_or("");
                        match (w.contains('.'), t.raw.find(w)) {
                            (true, Some(at)) if at > 0 => (&t.raw[at..at + w.len()], at),
                            _ => continue,
                        }
                    }
                    // a directive: `$legacy.forms`
                    Tok::Dir(..) => {
                        let w = t.raw.split_whitespace().next().unwrap_or("");
                        if !w.contains('.') {
                            continue;
                        }
                        (&w[1..], 1)
                    }
                    _ => continue,
                };
                let low = raw.to_ascii_lowercase();
                // `session.user` is a member of the built-in session; a CATCH names an error code, which keeps its dots
                if dot_allowed(&low)
                    || low.split_once('.').is_some_and(|(e, m)| enum_names.contains(e) || (catch_vars.contains(e) && matches!(m, "code" | "message" | "field" | "line")))
                    || (i > 0 && matches!(&l.toks[i - 1].tok, Tok::Name(p) if p == "catch")) {
                    continue;
                }
                let target = raw.replace('.', "_");
                let builtin = DOTTED_BUILTINS.contains(&low.as_str());
                let tl = target.to_ascii_lowercase();
                let sp = Span { start: t.span.start + offset, end: t.span.start + offset + raw.len(), line: t.span.line, col: t.span.col + offset as u32 };
                let msg = format!("{} has a dot in its name: the dot means only \"a member of\" (order.amount, session.user), so names are letters, digits and _ ; write {}; `wmv basic convert` rewrites it", raw.to_uppercase(), target.to_ascii_lowercase());
                // two different dotted names that would become one (a.b_c and a_b.c) collide too
                let other_dotted = claimed.get(&tl).is_some_and(|l| *l != low);
                claimed.entry(tl.clone()).or_insert_with(|| low.clone());
                let collides = !builtin && (used.contains(&tl) || builtin_words.contains(&tl) || other_dotted);
                found.push((sp, msg, low, collides, target));
            }
        }
        // a rename is ONE change: every place the name is written gets the same fix (all the edits together), so the
        // converter never renames one occurrence and leaves another
        let mut all_edits: std::collections::BTreeMap<String, Vec<Edit>> = std::collections::BTreeMap::new();
        for (sp, _, low, _, target) in &found {
            all_edits.entry(low.clone()).or_default().push(Edit { start: sp.start, end: sp.end, replacement: target.clone() });
        }
        // (one shared list per name: a name written a thousand times is a thousand findings holding ONE list)
        let all: std::collections::BTreeMap<String, std::sync::Arc<[Edit]>> = all_edits.into_iter().map(|(k, v)| (k, v.into())).collect();
        for (sp, msg, low, collides, target) in found {
            if collides {
                out.push(removed_diag(file, sp, "B0207", Severity::Error, msg, "", vec![], Some(format!("the name {} is already used in this program: choose the new name by hand", target.to_ascii_uppercase()))));
            } else {
                let edits: std::sync::Arc<[Edit]> = all.get(&low).cloned().unwrap_or_else(|| Vec::new().into());
                out.push(removed_diag(file, sp, "B0207", Severity::Error, msg, &format!("write {}", target.to_ascii_lowercase()), edits, None));
            }
        }
    }

    // ---- the old spellings of a type: string, decimal, list
    let mut type_sites: Vec<(usize, usize)> = Vec::new(); // (start, end) of the text to scan
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Header { .. } | StmtKind::Routine { .. } => type_sites.push((s.span.start, quoted_end(src, s.span.start))),
        StmtKind::Local { .. } => type_sites.push((s.span.start, s.span.end)),
        _ => {}
    });
    for (st, en) in type_sites {
        let seg = &src[st..en.min(src.len())];
        let bytes = seg.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            // the word AS, on its own
            let is_as = i + 2 <= bytes.len() && seg.get(i..).and_then(|r| r.get(..2)).is_some_and(|w| w.eq_ignore_ascii_case("as")) && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && !matches!(bytes[i - 1], b'.' | b'_' | b'$')) && bytes.get(i + 2).is_some_and(|c| c.is_ascii_whitespace());
            if is_as {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let w0 = j;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.') {
                    j += 1;
                }
                let word = seg[w0..j].to_ascii_lowercase();
                if let Some((old, new)) = OLD_TYPE_NAMES.iter().find(|(o, _)| *o == word) {
                    let sp = Span { start: st + w0, end: st + j, ..Span::default() };
                    let line = src[..st + w0].matches('\n').count() as u32 + 1;
                    let col = (st + w0 - src[..st + w0].rfind('\n').map(|p| p + 1).unwrap_or(0)) as u32 + 1;
                    let sp = Span { line, col, ..sp };
                    out.push(removed_diag(
                        file,
                        sp,
                        "B0205",
                        Severity::Error,
                        format!("the type {} is removed: write {} (one vocabulary, the catalog's: {}); `wmv basic convert` rewrites it", old.to_uppercase(), new.to_uppercase(), basic_syntax::tables::LOCAL_TYPES.join(", ")),
                        &format!("write {}", new),
                        vec![Edit { start: st + w0, end: st + j, replacement: new.to_string() }],
                        None,
                    ));
                }
                i = j.max(i + 2);
            } else {
                i += 1;
            }
        }
    }
    // ---- batch 2c: a string in backslashes is removed (B0210); one name, one spelling (B0209)
    {
        use basic_syntax::lexer::{lex, Tok};
        let lexed = lex(src);
        for l in &lexed.lines {
            for t in &l.toks {
                if let Tok::Str(s, '\\') = &t.tok {
                    let q = if !s.contains('\'') {
                        format!("'{}'", s)
                    } else if !s.contains('"') {
                        format!("\"{}\"", s)
                    } else {
                        format!("'{}'", s.replace('\'', "''"))
                    };
                    out.push(removed_diag(
                        file,
                        t.span,
                        "B0210",
                        Severity::Error,
                        format!("a string in backslashes is removed: write it in quotes, {} (a quote inside a string is doubled: 'O''Brien'); `wmv basic convert` rewrites it", q),
                        "write the string in quotes",
                        vec![Edit { start: t.span.start, end: t.span.end, replacement: q }],
                        None,
                    ));
                }
            }
        }
        // a name the program defines (a variable, a parameter, a routine, a constant, a label) is written one way: Total and
        // total are one variable here, and the data keys, ids and catalog names around the program are exact
        let mut user: BTreeSet<String> = BTreeSet::new();
        user.extend(a.assigned.keys().cloned());
        user.extend(a.params.iter().cloned());
        user.extend(a.routines.keys().cloned());
        user.extend(a.consts.iter().cloned());
        user.extend(a.equates.keys().cloned());
        user.extend(a.declared.iter().cloned());
        user.extend(a.labels.iter().map(|l| l.name.clone()));
        let mut spellings: std::collections::BTreeMap<String, Vec<(String, Span)>> = std::collections::BTreeMap::new();
        for l in &lexed.lines {
            for t in &l.toks {
                if let Tok::Name(n) = &t.tok {
                    if user.contains(n) && t.raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && t.raw.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                        spellings.entry(n.clone()).or_default().push((t.raw.clone(), t.span));
                    }
                }
            }
        }
        for (n, uses) in spellings {
            let distinct: BTreeSet<&str> = uses.iter().map(|(r, _)| r.as_str()).collect();
            if distinct.len() < 2 {
                continue;
            }
            let shown = distinct.iter().cloned().collect::<Vec<_>>().join(", ");
            let edits: Vec<Edit> = uses.iter().filter(|(r, _)| *r != n).map(|(_, sp)| Edit { start: sp.start, end: sp.end, replacement: n.clone() }).collect();
            for (_, sp) in uses.iter().filter(|(r, _)| *r != n) {
                out.push(removed_diag(
                    file,
                    *sp,
                    "B0209",
                    Severity::Error,
                    format!("the name {} is written {} ways in this program ({}): a name has one spelling, written in lower case ({}); `wmv basic convert` rewrites it", n.to_uppercase(), distinct.len(), shown, n),
                    &format!("write {}", n),
                    edits.clone(),
                    None,
                ));
            }
        }
    }
    let _ = Fix { description: String::new(), edits: Vec::new().into() };
    out
}
