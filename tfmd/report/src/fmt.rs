// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The display format of an element, in the words BASIC's `format` has: NAMED formats and NAMED OPTIONS, never a
//! mask string.  The one formatter is BASIC's (`basic_vm::format::format_value`): a report asks it, so a number or a
//! date reads the same in a program and on a page, and there is no second set of rules to drift.
//!
//! * a NUMBER or an integer: a named format (`money`, `number`, `percent`) and/or the options `decimals`, `thousands`,
//!   `negative` (`minus` / `parentheses`), `currency`; `chars` and `fill` pad to a fixed width in characters (BASIC's
//!   `width`: an element's own `width` is a percent of the line) and the element's `align` places the value in it.
//! * a DATE, time or datetime: a named format (`date.short`, `date.long`, `date.iso`, `time.short`, `time.iso`,
//!   `datetime.short`, `datetime.iso`) or a readable pattern (`dd mmm yyyy`, `yyyy-mm-dd hh:mm`, `dddd d mmmm`).
//! * TEXT: `upper` or `lower`.  A BOOLEAN: two words, `Yes/No`.
//!
//! A format that is a mask string (`#,##0.00`, `DD MMM YYYY`) is refused with the options that say the same thing
//! (`report.mask_string`).  A value the format cannot be applied to (text in a number field, say) is shown as it is,
//! never altered.  English only for now: the conventions are BASIC's locale table.

use crate::model::{Align, Element, FormatOpts};
use basic_vm::format::{self as bf, MoneyCur, Opts, Shown, Tk, EN};
use basic_vm::{TagKind, Value};
use text::Decimal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Text,
    Number,
    Date,
    Time,
    DateTime,
    Boolean,
}

impl Family {
    /// The family of a type name (`number(2)`, `integer`, `date`, ...).
    pub fn of(ty: &str) -> Family {
        if ty.starts_with("number") || ty == "integer" {
            Family::Number
        } else {
            match ty {
                "date" => Family::Date,
                "time" => Family::Time,
                "datetime" => Family::DateTime,
                "boolean" => Family::Boolean,
                _ => Family::Text,
            }
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Family::Text => "text",
            Family::Number => "number",
            Family::Date => "date",
            Family::Time => "time",
            Family::DateTime => "datetime",
            Family::Boolean => "boolean",
        }
    }
}

/// A display format as the file says it: a named format and/or the named options.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spec {
    pub name: Option<String>,
    pub opts: FormatOpts,
    /// The element's alignment, used to place a value inside `chars` characters.
    pub align: Option<Align>,
}

impl Spec {
    pub fn named(name: &str) -> Spec {
        Spec { name: Some(name.to_string()), ..Spec::default() }
    }

    /// The format an element asks for (None when it asks for none).
    pub fn of_element(e: &Element) -> Option<Spec> {
        if e.format.is_none() && !e.opts.any() {
            return None;
        }
        Some(Spec { name: e.format.clone(), opts: e.opts.clone(), align: e.align })
    }

    /// The text after the `|` of a `{...}` in a text element: a named format, then `option=value` words:
    /// `money`, `dd mmm yyyy`, `number decimals=2 thousands=true`, `decimals=2`.
    pub fn from_pipe(s: &str) -> Result<Spec, String> {
        let s = s.trim();
        // the name is everything before the first word that has an `=`
        let mut start = s.len();
        let mut pos = 0;
        for w in s.split_whitespace() {
            let at = s[pos..].find(w).map_or(pos, |i| pos + i);
            pos = at + w.len();
            if w.contains('=') {
                start = at;
                break;
            }
        }
        let (name, rest) = s.split_at(start);
        let name = name.trim();
        let mut spec = Spec { name: if name.is_empty() { None } else { Some(name.to_string()) }, ..Spec::default() };
        for w in rest.split_whitespace() {
            let Some((k, v)) = w.split_once('=') else { return Err(format!("{:?}: write option=value", w)) };
            let v = v.trim_matches(|c| c == '\'' || c == '"');
            let flag = |v: &str| match v {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(format!("{} is true or false, not {:?}", k, v)),
            };
            match k {
                "decimals" => spec.opts.decimals = Some(v.parse::<u8>().ok().filter(|n| *n <= 28).ok_or_else(|| format!("decimals is a number from 0 to 28, not {:?}", v))?),
                "chars" => spec.opts.chars = Some(v.parse::<u32>().ok().filter(|n| (1..=200).contains(n)).ok_or_else(|| format!("chars is a number from 1 to 200, not {:?}", v))?),
                "thousands" => spec.opts.thousands = Some(flag(v)?),
                "currency" if v != "true" && v != "false" => spec.opts.currency_code = Some(v.to_string()),
                "currency" => spec.opts.currency = Some(flag(v)?),
                "currency_display" => spec.opts.currency_display = Some(v.to_string()),
                "negative" => spec.opts.negative = Some(v.to_string()),
                "fill" => spec.opts.fill = Some(v.to_string()),
                "align" => {
                    spec.align = Some(match v {
                        "left" => Align::Left,
                        "right" => Align::Right,
                        "center" => Align::Center,
                        _ => return Err(format!("align is left, right or center, not {:?}", v)),
                    })
                }
                _ => return Err(format!("{} is not a format option (decimals, thousands, negative, currency, currency_display, fill, chars, align)", k)),
            }
        }
        Ok(spec)
    }
}

/// Why a format is refused: the code (`report.mask_string` or `report.format`), the words, and what to write instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub fix: Option<String>,
}

fn other(message: String) -> Refusal {
    Refusal { code: "report.format", message, fix: None }
}

const OLD_DATE_WORDS: &[&str] = &["YYYY", "YY", "MMMM", "MMM", "MM", "M", "DD", "D", "HH", "mm", "ss"];

/// Is `f` a mask string (a picture of the output such as `#,##0.00` or `DD MMM YYYY`) rather than a name?
pub fn is_mask(f: &str, fam: Family) -> bool {
    if fam == Family::Boolean || bf::is_known_format(f) || f == "upper" || f == "lower" {
        return false;
    }
    f.contains('#') || f.chars().any(|c| c.is_ascii_digit()) || ["YY", "MM", "DD", "HH", "SS"].iter().any(|w| f.contains(w))
}

/// The options or named format that say what a mask string said, as the words to write in the file.
pub fn rewrite_mask(f: &str, fam: Family) -> Option<String> {
    let date_like = matches!(fam, Family::Date | Family::Time | Family::DateTime) || f.chars().any(|c| c.is_ascii_uppercase());
    if date_like && !f.contains('#') {
        // the old date words, as the readable pattern
        let mut out = String::new();
        let mut rest = f;
        let mut after_hour = false;
        'outer: while !rest.is_empty() {
            for w in OLD_DATE_WORDS {
                if rest.starts_with(w) {
                    let new = match *w {
                        "YYYY" => "yyyy",
                        "YY" => "yy",
                        "MMMM" => "mmmm",
                        "MMM" => "mmm",
                        "MM" => "mm",
                        "M" => "m",
                        "DD" => "dd",
                        "D" => "d",
                        "HH" => "hh",
                        "mm" if after_hour => "mm",
                        "mm" => "mi",
                        _ => "ss",
                    };
                    out.push_str(new);
                    after_hour = *w == "HH";
                    rest = &rest[w.len()..];
                    continue 'outer;
                }
            }
            let c = rest.chars().next().unwrap_or(' ');
            if c != ':' {
                after_hour = false;
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        if out.is_empty() || out == f {
            return None;
        }
        let named = match out.as_str() {
            "yyyy-mm-dd" => Some("date.iso"),
            "hh:mm:ss" => Some("time.iso"),
            "yyyy-mm-ddThh:mm:ss" => Some("datetime.iso"),
            _ => None,
        };
        return Some(match named {
            Some(n) => format!("\"format\": \"{}\"", n),
            None => format!("\"format\": \"{}\"", out),
        });
    }
    // a number picture: text before, `#` `0` `,` `.`, text after
    let chars: Vec<char> = f.chars().collect();
    let is_pic = |c: &char| matches!(c, '#' | '0' | ',' | '.');
    let start = chars.iter().position(is_pic)?;
    let mut end = start;
    while end < chars.len() && is_pic(&chars[end]) {
        end += 1;
    }
    let core: String = chars[start..end].iter().collect();
    let (int, frac) = core.split_once('.').map_or((core.as_str(), ""), |(a, b)| (a, b));
    let prefix: String = chars[..start].iter().collect();
    let suffix: String = chars[end..].iter().collect();
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("\"decimals\": {}", frac.len()));
    if int.contains(',') {
        parts.push("\"thousands\": true".into());
    }
    if prefix == "$" {
        parts.push("\"currency\": true".into());
    }
    let min_int = int.matches('0').count();
    if min_int > 1 && !int.contains(',') {
        parts.push(format!("\"chars\": {}", min_int + if frac.is_empty() { 0 } else { frac.len() + 1 }));
        parts.push("\"fill\": \"0\"".into());
    }
    let mut s = parts.join(", ");
    let mut leftover: Vec<String> = Vec::new();
    if !prefix.is_empty() && prefix != "$" {
        leftover.push(format!("the text {:?} before the number goes in a text element beside it", prefix.trim()));
    }
    if !suffix.is_empty() {
        leftover.push(format!("the text {:?} after the number goes in a text element beside it", suffix.trim()));
    }
    if !leftover.is_empty() {
        s.push_str(&format!(" ({})", leftover.join("; ")));
    }
    Some(s)
}

fn mask_refusal(f: &str, fam: Family) -> Refusal {
    let names = format!("{}, upper, lower", bf::format_names(&EN));
    let message = format!("{:?} is a mask string, and a report takes no mask: write named options (decimals, thousands, negative, currency, fill, chars, align) or a named format ({}), or a date pattern such as \"dd mmm yyyy\"", f, names);
    Refusal { code: "report.mask_string", message, fix: rewrite_mask(f, fam).map(|r| format!("write {} instead", r)) }
}

fn bopts(spec: &Spec) -> Opts {
    let o = &spec.opts;
    Opts {
        decimals: o.decimals.map(i64::from),
        width: o.chars.map(i64::from),
        align: if o.chars.is_some() { spec.align.map(|a| a.name().to_string()) } else { None },
        fill: if o.chars.is_some() { o.fill.clone() } else { None },
        thousands: o.thousands,
        negative: o.negative.clone(),
        currency: o.currency,
        currency_code: o.currency_code.clone(),
        currency_display: o.currency_display.clone(),
        ..Default::default()
    }
}

/// The words of a refusal of the formatter without the code it carries (`format.currency: ...`), for a report's message.
fn plain_words(m: &str) -> String {
    for c in bf::ERROR_CODES {
        if let Some(r) = m.strip_prefix(c).and_then(|r| r.strip_prefix(": ")) {
            return r.to_string();
        }
    }
    m.to_string()
}

/// A value of the family's kind that any format can be tried on (to learn whether a format fits the column).
fn sample(fam: Family) -> Value {
    match fam {
        Family::Date => Value::Tag(TagKind::Date, "20260102".into()),
        Family::Time => Value::Tag(TagKind::Time, "12304500".into()),
        Family::DateTime => Value::Tag(TagKind::DateTime, "2026010212304500".into()),
        _ => Value::Tag(TagKind::Dec(2), "1234.50".into()),
    }
}

/// Is `spec` a format for a field of this family?  The refusal when not (tried in `en-US`).
pub fn check_spec(spec: &Spec, fam: Family) -> Result<(), Refusal> {
    check_spec_in(spec, fam, &EN)
}

/// As [`check_spec`], trial-formatting in the locale the report is written in (R6).
pub fn check_spec_in(spec: &Spec, fam: Family, loc: &bf::Locale) -> Result<(), Refusal> {
    let o = &spec.opts;
    if let Some(n) = spec.name.as_deref() {
        if is_mask(n, fam) {
            return Err(mask_refusal(n, fam));
        }
    }
    if o.fill.as_deref().is_some_and(|f| f.chars().count() != 1) {
        return Err(other("fill is one character".into()));
    }
    if o.fill.is_some() && o.chars.is_none() {
        return Err(other("fill needs chars (the width in characters to fill up to)".into()));
    }
    match fam {
        Family::Text => {
            if o.numeric() {
                return Err(other("decimals, thousands, negative and currency are for numbers, and the column is text".into()));
            }
            match spec.name.as_deref() {
                None | Some("upper") | Some("lower") => Ok(()),
                Some(n) => Err(other(format!("{:?} is not a text format (upper or lower) (the type is text)", n))),
            }
        }
        Family::Boolean => {
            if o.any() {
                return Err(other("a yes/no column takes only a format of two words, like Yes/No".into()));
            }
            match spec.name.as_deref() {
                None => Ok(()),
                Some(n) => match n.split_once('/') {
                    Some((a, b)) if !a.is_empty() && !b.is_empty() && !b.contains('/') => Ok(()),
                    _ => Err(other(format!("{:?} is not a yes/no format (two words with a / between, like Yes/No) (the type is boolean)", n))),
                },
            }
        }
        _ => {
            if let Some(n) = spec.name.as_deref() {
                // a readable pattern must be of the column's kind: a time word cannot be written for a date
                if !bf::is_known_format(n) && bf::format_names(&EN).split(", ").all(|k| k != n) {
                    let toks = bf::user_tokens(n);
                    let has_date = toks.iter().any(|t| matches!(t, Tk::Y4 | Tk::Y2 | Tk::MonthName | Tk::MonthAbbr | Tk::M2 | Tk::M1 | Tk::D2 | Tk::D1 | Tk::DayName | Tk::DayAbbr));
                    let has_time = toks.iter().any(|t| matches!(t, Tk::H24x2 | Tk::H24x1 | Tk::H12x2 | Tk::H12x1 | Tk::Min | Tk::Sec | Tk::AmPm));
                    if !has_date && !has_time {
                        return Err(other(format!("{:?} is not a named format (the formats are {}) and has no date or time word (the type is {})", n, bf::format_names(&EN), fam.name())));
                    }
                    if fam == Family::Number {
                        return Err(other(format!("{:?} is a date pattern and the column is a number (the type is number)", n)));
                    }
                    if fam == Family::Date && has_time {
                        return Err(other(format!("{:?} has a time word and the column is a date (the type is date)", n)));
                    }
                    if fam == Family::Time && has_date {
                        return Err(other(format!("{:?} has a date word and the column is a time (the type is time)", n)));
                    }
                }
            }
            match bf::format_value(loc, &sample(fam), spec.name.as_deref(), &bopts(spec)) {
                Ok(_) => Ok(()),
                Err(m) => Err(other(format!("{} (the type is {})", plain_words(&m), fam.name()))),
            }
        }
    }
}

/// `check_spec` for a format given by name only (the form the tests and the CLI use).
pub fn check(f: &str, fam: Family) -> Result<(), String> {
    check_spec(&Spec::named(f), fam).map_err(|r| r.message)
}

/// The number as `places` decimals exactly, rounded (half away from zero).
pub fn fixed(d: &Decimal, places: usize) -> String {
    let r = d.round(places.min(28) as u8);
    let s = r.to_string_precision(28);
    let (int, frac) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s.clone(), String::new()),
    };
    let mut frac = frac;
    while frac.len() < places {
        frac.push('0');
    }
    if places == 0 {
        int
    } else {
        format!("{}.{}", int, frac)
    }
}

/// Applies a format that passed `check_spec` for this family; the value as it is when it cannot be applied (in `en-US`).
pub fn apply_spec(spec: &Spec, value: &str, fam: Family) -> String {
    apply_spec_in(spec, value, fam, &EN)
}

/// As [`apply_spec`], in the locale the report is written in (R1).
pub fn apply_spec_in(spec: &Spec, value: &str, fam: Family, loc: &bf::Locale) -> String {
    let shown = |v: Value| match bf::format_value(loc, &v, spec.name.as_deref(), &bopts(spec)) {
        Ok(Shown::Text(t)) => t,
        _ => value.to_string(),
    };
    match fam {
        Family::Number => {
            if value.trim().is_empty() {
                return String::new();
            }
            shown(Value::Str(value.trim().to_string()))
        }
        Family::Date => shown(Value::Tag(TagKind::Date, value.to_string())),
        Family::Time => shown(Value::Tag(TagKind::Time, value.to_string())),
        Family::DateTime => shown(Value::Tag(TagKind::DateTime, value.to_string())),
        Family::Text => {
            let t = match spec.name.as_deref() {
                Some("upper") => value.to_uppercase(),
                Some("lower") => value.to_lowercase(),
                _ => value.to_string(),
            };
            if spec.opts.chars.is_some() {
                match bf::format_value(loc, &Value::Str(t.clone()), None, &bopts(spec)) {
                    Ok(Shown::Text(p)) => p,
                    _ => t,
                }
            } else {
                t
            }
        }
        Family::Boolean => spec
            .name
            .as_deref()
            .and_then(|f| f.split_once('/'))
            .and_then(|(a, b)| match value {
                "1" | "true" => Some(a.to_string()),
                "0" | "false" => Some(b.to_string()),
                _ => None,
            })
            .unwrap_or_else(|| value.to_string()),
    }
}

/// A money value under an element's format, in the currency its own record gave it (R4, M10, M11): a code writes money in it (the
/// format's own `decimals`, `negative` and `currency_display` still apply); the plain number, and the text of a currency field that is
/// not a code, write the number in the locale's `number` format at the field's places (clarification 6) - the text after it.
pub fn apply_money_in(spec: &Spec, value: &str, scale: usize, cur: &MoneyCur, loc: &bf::Locale) -> String {
    let mut o = bopts(spec);
    let v = Value::Str(value.to_string());
    let name = match cur {
        MoneyCur::Code(c) => {
            o.currency_code = Some(c.clone());
            o.currency = None;
            spec.name.clone().unwrap_or_else(|| "money".into())
        }
        _ => {
            o.currency_code = None;
            o.currency = None;
            o.currency_display = None;
            if o.decimals.is_none() {
                o.decimals = Some(scale as i64);
            }
            match spec.name.as_deref() {
                None | Some("money") => "number".into(),
                Some(n) => n.to_string(),
            }
        }
    };
    let text = match bf::format_value(loc, &v, Some(&name), &o) {
        Ok(Shown::Text(t)) => t,
        _ => value.to_string(),
    };
    match cur {
        MoneyCur::Text(t) => format!("{} {}", text, t),
        _ => text,
    }
}

/// `apply_spec` for a format given by name only.
pub fn apply(format: &str, value: &str, fam: Family) -> String {
    apply_spec(&Spec::named(format), value, fam)
}

/// The text of a value with no format given: booleans as `true` / `false`, a stored date, time or
/// datetime in ISO 8601 (for a person; `raw`, the CSV file's, keeps the stored digits), the rest as stored.
pub fn plain(value: &str, fam: Family, raw: bool) -> String {
    if fam == Family::Boolean {
        match value {
            "1" => return "true".into(),
            "0" => return "false".into(),
            _ => {}
        }
    }
    if !raw {
        if let Some(t) = temporal_type(fam) {
            return catalog::value::to_iso(&t, value).unwrap_or_else(|| value.to_string());
        }
    }
    value.to_string()
}

fn temporal_type(fam: Family) -> Option<catalog::FieldType> {
    match fam {
        Family::Date => Some(catalog::FieldType::Date),
        Family::Time => Some(catalog::FieldType::Time),
        Family::DateTime => Some(catalog::FieldType::DateTime),
        _ => None,
    }
}
