// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `format(value [, format] [, decimals =, mask =])` and `parse(text, kind [, format])`: the named
//! conversions that replace the code strings of OCONV and ICONV (batch 2b).
//!
//! The conventions of a language live in a [`Locale`]: the separators and their grouping, the currency patterns and symbols, the
//! months and days and the AM / PM markers, and the pattern of each named date and time format.  They are DATA: the `locales`
//! crate holds the tables `cldr-gen` makes of Unicode CLDR 49.0.0 (names table `cleanroom/shared/lc-locales-currencies-names.md`);
//! `en-US` is today's English, byte for byte (L30, L31).  Which locale applies is the caller's: a program formats in the system
//! setting `formats.locale` unless a call passes `locale =` (L5).  Dates and times are stored as digits (`YYYYMMDD`, `HHMMSSCC`,
//! `YYYYMMDDHHMMSSCC`): `format` and `parse` work on the value's KIND, not on a stored layout, so the stored form is known only to
//! [`date_parts`], [`time_parts`] and the two places that build the stored text.

use crate::conv;
use crate::value::*;
use locales::Display;
use std::sync::LazyLock;
use text::Decimal;

/// The conventions of one locale (a resolved tag and its tables).
#[derive(Clone, Debug)]
pub struct Locale(pub locales::Locale);

impl Locale {
    /// The canonical tag (`en-US`).
    pub fn tag(&self) -> &str {
        &self.0.tag
    }
}

/// Today's English: the generated `en-US` (L31).
pub static EN: LazyLock<Locale> = LazyLock::new(|| Locale(locales::resolve("en-US").expect("the en-US table")));

/// The locale called `name` (`""` is the system's default, `formats.locale`); `None` when it has no table.
pub fn locale(name: &str) -> Option<Locale> {
    if name.is_empty() {
        return Some(default_locale());
    }
    locales::resolve(name).ok().map(Locale)
}

/// The locale a program formats in when no call names one (L5): the system setting `formats.locale`.
pub fn default_locale() -> Locale {
    Locale(locales::default_locale())
}

/// The words of a message by code, so a translation replaces the table, not the code that uses it (E11).
pub fn message(code: &str) -> &'static str {
    match code {
        "basic.invalid" => "<invalid: {text}>",
        _ => "{code}",
    }
}

/// How an Invalid value shows: `<invalid: 11/12/26>`.
pub fn invalid_display(original: &str) -> String {
    message("basic.invalid").replace("{text}", original)
}

/// The yes and no words `parse(..., 'boolean')` reads (clarification 12: today's English in every locale).
const YES: &[&str] = &["yes", "y", "true", "1", "on"];
const NO: &[&str] = &["no", "n", "false", "0", "off"];

/// The error codes a message may start with (`code: text`): the caller raises them as their own.
pub const ERROR_CODES: &[&str] = &["locale.unknown", "format.currency"];

/// The currency a catalog field's value shows in for one record (names table M10, M11, clarification 5): the plain number (no currency
/// asked for, an empty currency field, or one the reader may not read - section 9), a code, or the text of a currency field that is not
/// a code (shown after the number).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoneyCur {
    Plain,
    Code(String),
    Text(String),
}

impl MoneyCur {
    /// What the text of a currency field means: empty is plain, a code CLDR knows (any case) is that code, anything else is text.
    pub fn of_text(t: &str) -> MoneyCur {
        if t.is_empty() {
            return MoneyCur::Plain;
        }
        let up = t.to_ascii_uppercase();
        if locales::is_currency(&up) {
            MoneyCur::Code(up)
        } else {
            MoneyCur::Text(t.to_string())
        }
    }
}

/// A catalog field's value as a person reads it (M10, M14): `number` is the canonical text, `scale` the field's places.  A code writes
/// money in `loc` (places: the larger of the field's and the currency's, M14; `display` is the `currency_display` word), the plain
/// number is `loc`'s `number` format at the field's places (clarification 6), and the text of a currency field that is not a code
/// follows the plain number after one space.  Never raises: a value that is not a number is shown as it is.
pub fn money_text(loc: &Locale, number: &str, scale: usize, cur: &MoneyCur, display: Option<&str>) -> String {
    let v = Value::Str(number.to_string());
    let shown = |name: &str, o: &Opts| match format_value(loc, &v, Some(name), o) {
        Ok(Shown::Text(t)) => t,
        _ => number.to_string(),
    };
    let plain = || shown("number", &Opts { decimals: Some(scale as i64), thousands: Some(true), ..Default::default() });
    match cur {
        MoneyCur::Plain => plain(),
        MoneyCur::Text(t) => format!("{} {}", plain(), t),
        MoneyCur::Code(c) => {
            let places = scale.max(locales::currency_digits(c) as usize);
            shown("money", &Opts { decimals: Some(places as i64), currency_code: Some(c.clone()), currency_display: display.map(str::to_string), ..Default::default() })
        }
    }
}

/// A refusal that carries one of [`ERROR_CODES`].
fn coded(code: &str, text: impl std::fmt::Display) -> String {
    format!("{code}: {text}")
}

// ------------------------------------------------------------------ the pattern language

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tk {
    Lit(char),
    Y4,
    Y2,
    MonthName,
    MonthAbbr,
    DayName,
    DayAbbr,
    M2,
    M1,
    D2,
    D1,
    H24x2,
    H24x1,
    H12x2,
    H12x1,
    Min,
    Sec,
    AmPm,
}

/// Quoted literal text at `c[i]` (a `"`), as a pattern writes it (T5): `""` inside is one `"`; the quote that ends it is the first
/// one not doubled (so `""` straight after an opening quote at the start is an empty text).  Returns the text and where to go on.
fn quoted(c: &[char], i: usize) -> (String, usize) {
    let mut j = i + 1;
    let mut lit = String::new();
    while j < c.len() {
        if c[j] == '"' && c.get(j + 1) == Some(&'"') {
            lit.push('"');
            j += 2;
        } else if c[j] == '"' {
            return (lit, j + 1);
        } else {
            lit.push(c[j]);
            j += 1;
        }
    }
    (lit, j)
}

/// The internal patterns (the locales' and the named ISO ones), case-sensitive: `mm` is the minutes, `MM` the month.
fn tokens(p: &str) -> Vec<Tk> {
    let c: Vec<char> = p.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let at = |i: usize, s: &str| s.chars().enumerate().all(|(k, ch)| c.get(i + k) == Some(&ch));
    let table: [(&str, Tk); 17] = [
        ("YYYY", Tk::Y4),
        ("YY", Tk::Y2),
        ("MMMM", Tk::MonthName),
        ("MMM", Tk::MonthAbbr),
        ("MM", Tk::M2),
        ("M", Tk::M1),
        ("DD", Tk::D2),
        ("D", Tk::D1),
        ("EEEE", Tk::DayName),
        ("EEE", Tk::DayAbbr),
        ("HH", Tk::H24x2),
        ("H", Tk::H24x1),
        ("hh", Tk::H12x2),
        ("h", Tk::H12x1),
        ("mm", Tk::Min),
        ("ss", Tk::Sec),
        ("AM", Tk::AmPm),
    ];
    while i < c.len() {
        if c[i] == '"' {
            let (lit, next) = quoted(&c, i);
            out.extend(lit.chars().map(Tk::Lit));
            i = next;
            continue;
        }
        match table.iter().find(|(s, _)| at(i, s)) {
            Some((s, t)) => {
                out.push(*t);
                i += s.len();
            }
            None => {
                out.push(Tk::Lit(c[i]));
                i += 1;
            }
        }
    }
    out
}

#[derive(Clone, Copy, Default, Debug)]
struct Parts {
    y: Option<i64>,
    m: Option<i64>,
    d: Option<i64>,
    h: Option<i64>,
    mi: Option<i64>,
    s: Option<i64>,
    pm: Option<bool>,
}

/// A readable pattern as a person writes it (`yyyy-mm-dd`, `dd/mm/yyyy hh:mi`, `dddd, mmmm d`, `h:mi am`) as tokens.  `mm` is the
/// month, except straight after an hour (`hh:mm`), where it is the minutes; `mi` is always the minutes; `am` writes the locale's AM
/// or PM marker and makes `hh` / `h` of the pattern 12-hour (T1); `"text"` is literal text (T5).
pub fn user_tokens(p: &str) -> Vec<Tk> {
    let orig: Vec<char> = p.chars().collect();
    let low: Vec<char> = p.to_ascii_lowercase().chars().collect();
    let table: [(&str, Tk); 15] = [
        ("yyyy", Tk::Y4),
        ("yy", Tk::Y2),
        ("mmmm", Tk::MonthName),
        ("mmm", Tk::MonthAbbr),
        ("mm", Tk::M2),
        ("m", Tk::M1),
        ("dddd", Tk::DayName),
        ("ddd", Tk::DayAbbr),
        ("dd", Tk::D2),
        ("d", Tk::D1),
        ("hh", Tk::H24x2),
        ("h", Tk::H24x1),
        ("mi", Tk::Min),
        ("ss", Tk::Sec),
        ("am", Tk::AmPm),
    ];
    let mut out = Vec::new();
    let mut after_hour = false;
    let mut i = 0;
    while i < low.len() {
        if orig[i] == '"' {
            let (lit, next) = quoted(&orig, i);
            out.extend(lit.chars().map(Tk::Lit));
            after_hour = false;
            i = next;
            continue;
        }
        let hit = table.iter().filter(|(s, _)| s.chars().enumerate().all(|(k, ch)| low.get(i + k) == Some(&ch))).max_by_key(|(s, _)| s.len());
        match hit {
            Some((s, t)) => {
                let t = if *t == Tk::M2 && after_hour { Tk::Min } else { *t };
                after_hour = matches!(t, Tk::H24x2 | Tk::H24x1 | Tk::H12x2 | Tk::H12x1);
                out.push(t);
                i += s.len();
            }
            None => {
                if orig[i] != ':' {
                    after_hour = false;
                }
                out.push(Tk::Lit(orig[i]));
                i += 1;
            }
        }
    }
    // T1: a pattern with the AM / PM marker is a 12-hour clock
    if out.contains(&Tk::AmPm) {
        for t in out.iter_mut() {
            *t = match *t {
                Tk::H24x2 => Tk::H12x2,
                Tk::H24x1 => Tk::H12x1,
                o => o,
            };
        }
    }
    out
}

fn has_day(toks: &[Tk]) -> bool {
    toks.iter().any(|t| matches!(t, Tk::D1 | Tk::D2))
}

fn render(toks: &[Tk], f: &Parts, loc: &Locale) -> String {
    let mut o = String::new();
    let h24 = f.h.unwrap_or(0);
    let h12 = if h24 % 12 == 0 { 12 } else { h24 % 12 };
    let wd = match (f.y, f.m, f.d) {
        (Some(y), Some(m), Some(d)) => (conv::days_from_civil(y, m, d) + 4).rem_euclid(7) as usize,
        _ => 0,
    };
    // L7a: `mmmm` with no day in the pattern is the stand-alone form (ru `ноябрь`), written with a day the format form
    let alone = !has_day(toks);
    let month = |abbr: bool| loc.0.months(abbr, alone)[(f.m.unwrap_or(1) - 1).clamp(0, 11) as usize];
    for t in toks.iter().copied() {
        match t {
            Tk::DayName => o.push_str(loc.0.days(false)[wd]),
            Tk::DayAbbr => o.push_str(loc.0.days(true)[wd]),
            Tk::Lit(c) => o.push(c),
            Tk::Y4 => o.push_str(&format!("{:04}", f.y.unwrap_or(0))),
            Tk::Y2 => o.push_str(&format!("{:02}", f.y.unwrap_or(0).rem_euclid(100))),
            Tk::MonthName => o.push_str(month(false)),
            Tk::MonthAbbr => o.push_str(month(true)),
            Tk::M2 => o.push_str(&format!("{:02}", f.m.unwrap_or(0))),
            Tk::M1 => o.push_str(&f.m.unwrap_or(0).to_string()),
            Tk::D2 => o.push_str(&format!("{:02}", f.d.unwrap_or(0))),
            Tk::D1 => o.push_str(&f.d.unwrap_or(0).to_string()),
            Tk::H24x2 => o.push_str(&format!("{:02}", h24)),
            Tk::H24x1 => o.push_str(&h24.to_string()),
            Tk::H12x2 => o.push_str(&format!("{:02}", h12)),
            Tk::H12x1 => o.push_str(&h12.to_string()),
            Tk::Min => o.push_str(&format!("{:02}", f.mi.unwrap_or(0))),
            Tk::Sec => o.push_str(&format!("{:02}", f.s.unwrap_or(0))),
            Tk::AmPm => o.push_str(if h24 >= 12 { loc.0.cal().pm } else { loc.0.cal().am }),
        }
    }
    o
}

fn read_digits(c: &[char], i: &mut usize, min: usize, max: usize) -> Option<i64> {
    let st = *i;
    while *i < c.len() && *i - st < max && c[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i - st < min {
        return None;
    }
    c[st..*i].iter().collect::<String>().parse().ok()
}

/// The longest of `names` (any case) that `rest` starts with: (index, length in characters).
fn longest_name(rest: &str, names: &[(&str, usize)]) -> Option<(usize, usize)> {
    let rest = rest.to_lowercase();
    let mut hit: Option<(usize, usize)> = None;
    for (w, idx) in names {
        let w = w.to_lowercase();
        if !w.is_empty() && rest.starts_with(&w) && hit.is_none_or(|(_, l)| w.chars().count() > l) {
            hit = Some((*idx, w.chars().count()));
        }
    }
    hit
}

/// Read `text` by `pattern`; `None` when it does not fit.  Numbers take one or two digits where the pattern
/// says two, a year takes four, white space matches any white space, names match in any case.
fn read_pattern(text: &str, toks: &[Tk], loc: &Locale) -> Option<Parts> {
    let c: Vec<char> = text.trim().chars().collect();
    let mut i = 0;
    let mut f = Parts::default();
    for t in toks.iter().copied() {
        match t {
            Tk::DayName | Tk::DayAbbr => return None,
            Tk::Lit(l) if l.is_whitespace() => {
                if i >= c.len() || !c[i].is_whitespace() {
                    return None;
                }
                while i < c.len() && c[i].is_whitespace() {
                    i += 1;
                }
            }
            Tk::Lit(l) => {
                if c.get(i) != Some(&l) {
                    return None;
                }
                i += 1;
            }
            Tk::Y4 => f.y = Some(read_digits(&c, &mut i, 4, 4)?),
            Tk::Y2 => {
                let y = read_digits(&c, &mut i, 2, 2)?;
                f.y = Some(if y < 50 { 2000 + y } else { 1900 + y });
            }
            Tk::MonthName | Tk::MonthAbbr => {
                let rest: String = c[i..].iter().collect();
                // the wide names (either form) and the abbreviations of the locale: the longest that fits
                let mut names: Vec<(&str, usize)> = Vec::new();
                for (alone, abbr) in [(false, false), (true, false), (false, true)] {
                    for (k, m) in loc.0.months(abbr, alone).iter().enumerate() {
                        names.push((*m, k + 1));
                    }
                }
                let (m, len) = longest_name(&rest, &names)?;
                f.m = Some(m as i64);
                i += len;
            }
            Tk::M2 | Tk::M1 => f.m = Some(read_digits(&c, &mut i, 1, 2)?),
            Tk::D2 | Tk::D1 => f.d = Some(read_digits(&c, &mut i, 1, 2)?),
            Tk::H24x2 | Tk::H24x1 | Tk::H12x2 | Tk::H12x1 => f.h = Some(read_digits(&c, &mut i, 1, 2)?),
            Tk::Min => f.mi = Some(read_digits(&c, &mut i, 2, 2)?),
            Tk::Sec => f.s = Some(read_digits(&c, &mut i, 2, 2)?),
            Tk::AmPm => {
                // T2: the locale's markers in any case (of any length), and in English also a.m. / p.m.
                let rest: String = c[i..].iter().collect();
                let cal = loc.0.cal();
                let mut names: Vec<(&str, usize)> = vec![(cal.am, 0), (cal.pm, 1)];
                if loc.tag().starts_with("en") {
                    names.push(("a.m.", 0));
                    names.push(("p.m.", 1));
                }
                let (which, len) = longest_name(&rest, &names)?;
                f.pm = Some(which == 1);
                i += len;
            }
        }
    }
    if i != c.len() {
        return None;
    }
    // a 12-hour clock: the hour is 1 to 12 and AM / PM move it
    if let (Some(h), Some(pm)) = (f.h, f.pm) {
        if !(1..=12).contains(&h) {
            return None;
        }
        f.h = Some(match (pm, h) {
            (true, 12) => 12,
            (true, h) => h + 12,
            (false, 12) => 0,
            (false, h) => h,
        });
    }
    Some(f)
}

// ------------------------------------------------------------------ the kinds of value (the stored forms)

/// The year, month and day of a date, a datetime or text that reads as one in the stored form.
/// (The one place that knows today's stored form of a date: the storage step changes it here.)
pub fn date_parts(v: &Value) -> Option<(i64, i64, i64)> {
    let s = match v {
        Value::Tag(TagKind::Date, s) | Value::Tag(TagKind::DateTime, s) | Value::Str(s) => s.as_str(),
        _ => return None,
    };
    // the stored forms: YYYYMMDD, or a datetime YYYYMMDDHHMMSSCC whose first eight characters are its date
    if s.is_ascii() && (s.len() == 8 || (s.len() == 16 && conv::stored_time_to_secs(&s[8..]).is_some())) {
        if let Some(day) = conv::stored_to_mv(&s[..8]) {
            return Some(conv::mv_to_ymd(day));
        }
    }
    // text a program wrote in the ISO form means the same date
    let d = s.get(..10)?;
    let day = conv::iso_to_mv(d)?;
    if s.len() > 10 && !s[10..].starts_with('T') {
        return None;
    }
    Some(conv::mv_to_ymd(day))
}

/// The hour, minute and second of a time, a datetime or text that reads as one.
pub fn time_parts(v: &Value) -> Option<(i64, i64, i64)> {
    let s = match v {
        Value::Tag(TagKind::Time, s) | Value::Tag(TagKind::DateTime, s) | Value::Str(s) => s.as_str(),
        _ => return None,
    };
    // the stored forms: HHMMSSCC, or the last eight characters of a datetime
    let n = if s.len() == 16 && s.is_ascii() && conv::stored_to_mv(&s[..8]).is_some() {
        conv::stored_time_to_secs(&s[8..])
    } else if s.len() == 8 {
        conv::stored_time_to_secs(s)
    } else {
        // ISO text: a time, or a datetime's time after its T
        let t = if matches!(v, Value::Tag(TagKind::DateTime, _)) { s.split_once('T')?.1 } else { s };
        conv::iso_time_to_secs(t.trim_end_matches('Z').split('.').next().unwrap_or(t))
    }?;
    Some((n / 3600, n % 3600 / 60, n % 60))
}

fn stored_date(y: i64, m: i64, d: i64) -> Option<String> {
    if conv::valid_date(y, m, d) {
        Some(format!("{:04}{:02}{:02}", y, m, d))
    } else {
        None
    }
}

fn stored_time(h: i64, mi: i64, s: i64) -> Option<String> {
    if (0..=23).contains(&h) && (0..=59).contains(&mi) && (0..=59).contains(&s) {
        Some(format!("{:02}{:02}{:02}00", h, mi, s))
    } else {
        None
    }
}

// ------------------------------------------------------------------ format

/// What `format` makes: text to show, or an Invalid value (the data did not fit the format's kind).
pub enum Shown {
    Text(String),
    Invalid(String),
}

/// The named formats, with what each is (the same in every locale; the patterns of the date and time ones are the locale's).
const NAMED: &[(&str, &str)] = &[
    ("date.short", "date"),
    ("date.long", "date"),
    ("date.iso", "date"),
    ("time.short", "time"),
    ("time.iso", "time"),
    ("datetime.short", "datetime"),
    ("datetime.iso", "datetime"),
    ("money", "number"),
    ("number", "number"),
    ("percent", "number"),
];

fn kind_of_format(name: &str) -> Option<&'static str> {
    NAMED.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)
}

/// The internal pattern of a named date or time format in a locale (L10-L14).
fn named_pattern(loc: &Locale, name: &str) -> String {
    match name {
        "date.iso" => "YYYY-MM-DD".to_string(),
        "time.iso" => "HH:mm:ss".to_string(),
        "datetime.iso" => "YYYY-MM-DDTHH:mm:ss".to_string(),
        other => loc.0.pattern(other).unwrap_or_default(),
    }
}

/// The names `format` knows, for a message.
pub fn format_names(_loc: &Locale) -> String {
    NAMED.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
}

fn natural_places(d: &Decimal) -> usize {
    d.to_string_precision(28).split_once('.').map(|(_, f)| f.len()).unwrap_or(0)
}

/// A CLDR number pattern split into what comes before the digits, the digit pattern and what follows.
fn split_sub(p: &str) -> (&str, &str, &str) {
    let is_digit_char = |c: char| matches!(c, '#' | '0' | ',' | '.');
    let i = p.char_indices().find(|(_, c)| is_digit_char(*c)).map(|(k, _)| k).unwrap_or(p.len());
    let j = p[i..].char_indices().find(|(_, c)| !is_digit_char(*c)).map(|(k, _)| i + k).unwrap_or(p.len());
    (&p[..i], &p[i..j], &p[j..])
}

/// The primary and secondary grouping sizes of a digit pattern (`#,##0.00` is 3 and 3; `#,##,##0` is 3 and 2).
fn grouping(numpart: &str) -> (usize, usize) {
    let ip = numpart.split('.').next().unwrap_or("");
    let g: Vec<&str> = ip.split(',').collect();
    let primary = if g.len() > 1 { g[g.len() - 1].len() } else { 0 };
    let secondary = if g.len() > 2 { g[g.len() - 2].len() } else { primary };
    (primary, secondary)
}

fn group_digits(int: &str, primary: usize, secondary: usize, min_group: usize, sep: &str) -> String {
    if primary == 0 || int.len() < primary + min_group {
        return int.to_string();
    }
    let mut groups: Vec<&str> = vec![&int[int.len() - primary..]];
    let mut rest = &int[..int.len() - primary];
    while !rest.is_empty() {
        let cut = rest.len().saturating_sub(secondary.max(1));
        groups.push(&rest[cut..]);
        rest = &rest[..cut];
    }
    groups.reverse();
    groups.join(sep)
}

/// Is `c` a symbol or a separator (CLDR's `[:S:]` and `[:Z:]`)?  CLDR's currency spacing puts a no-break space between a currency
/// text that ends (or starts) with anything else and the digits (M2, L8).
fn is_symbol_or_separator(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~' | '\u{a2}'..='\u{a5}' | '\u{a6}' | '\u{a8}' | '\u{a9}' | '\u{ac}' | '\u{ae}'..='\u{b1}' | '\u{b4}' | '\u{b8}' | '\u{d7}' | '\u{f7}')
        || ('\u{20a0}'..='\u{20cf}').contains(&c)
        || matches!(c, '\u{58f}' | '\u{60b}' | '\u{9f2}' | '\u{9f3}' | '\u{af1}' | '\u{bf9}' | '\u{e3f}' | '\u{17db}' | '\u{fdfc}' | '\u{fe69}' | '\u{ff04}')
        || ('\u{ffe0}'..='\u{ffe6}').contains(&c)
}

/// A prefix or suffix of a CLDR pattern with the percent sign, the minus and the currency put in (and CLDR's currency spacing).
fn affix(text: &str, num: &locales::Num, cur: Option<&str>, prefix: bool) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '%' => out.push_str(num.percent),
            '-' => out.push_str(num.minus),
            '\u{a4}' => out.push_str(cur.unwrap_or("")),
            c => out.push(c),
        }
    }
    if let Some(cur) = cur {
        if prefix && text.ends_with('\u{a4}') && cur.chars().last().is_some_and(|c| !is_symbol_or_separator(c)) {
            out.push('\u{a0}');
        }
        if !prefix && text.starts_with('\u{a4}') && cur.chars().next().is_some_and(|c| !is_symbol_or_separator(c)) {
            out.insert(0, '\u{a0}');
        }
    }
    out
}

/// Write a number by a CLDR pattern (L7, L16, M2, M5).
struct Shape<'a> {
    pat: &'a str,
    cur: Option<&'a str>,
    percent: bool,
    places: usize,
    group: bool,
    parens: bool,
}

fn show_number(loc: &Locale, d: &Decimal, sh: &Shape) -> String {
    let num = loc.0.num();
    let d = if sh.percent { d.mul(&Decimal::from_i64(100)).unwrap_or(*d) } else { *d };
    let s = conv::pad_dec(&d, sh.places);
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.as_str()),
    };
    let (ip, fp) = match body.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (body, None),
    };
    let (pos, negp) = match sh.pat.split_once(';') {
        Some((a, b)) => (a, Some(b)),
        None => (sh.pat, None),
    };
    let (pre, numpart, suf) = split_sub(pos);
    let (pri, sec) = grouping(numpart);
    let ip = if sh.group { group_digits(ip, pri, sec, num.min_group as usize, num.group) } else { ip.to_string() };
    let digits = format!("{}{}", ip, fp.map(|f| format!("{}{}", num.decimal, f)).unwrap_or_default());
    let render = |p: &str, s: &str| format!("{}{}{}", affix(p, num, sh.cur, true), digits, affix(s, num, sh.cur, false));
    match (neg, sh.parens) {
        (false, _) => render(pre, suf),
        (true, true) => format!("({})", render(pre, suf)),
        (true, false) => match negp {
            Some(n) => {
                let (np, _, ns) = split_sub(n);
                render(np, ns)
            }
            None => format!("{}{}", num.minus, render(pre, suf)),
        },
    }
}

/// The keyword options of `format`.
#[derive(Default, Debug, Clone)]
pub struct Opts {
    pub decimals: Option<i64>,
    pub width: Option<i64>,
    pub align: Option<String>,
    pub fill: Option<String>,
    pub thousands: Option<bool>,
    pub negative: Option<String>,
    /// `currency = true` (the locale's own) or `false` (no symbol).
    pub currency: Option<bool>,
    /// `currency = 'EUR'`: an ISO 4217 code (any case; it wins over `currency`).
    pub currency_code: Option<String>,
    /// `currency_display`: `symbol` (default), `narrow` or `code`.
    pub currency_display: Option<String>,
    /// `locale = 'de-CH'` (L6): this call's locale instead of the caller's.
    pub locale: Option<String>,
}

/// The keyword options of `parse` (L6, M6).
#[derive(Default, Debug, Clone)]
pub struct ParseOpts {
    pub locale: Option<String>,
    /// The currency in force for reading money: a code, else the locale's own.
    pub currency: Option<String>,
}

/// Pad or cut `s` to `width` display columns: numbers right-aligned and everything else left unless `align` says.
fn fit_width(s: String, o: &Opts, numeric: bool) -> Result<String, String> {
    let Some(w) = o.width else {
        if o.align.is_some() || o.fill.is_some() {
            return Err("align and fill need a width".to_string());
        }
        return Ok(s);
    };
    let w = w.clamp(0, 10_000) as usize;
    let align = match o.align.as_deref() {
        Some(a @ ("left" | "right" | "center")) => a,
        Some(other) => return Err(format!("align is 'left', 'right' or 'center', not {:?}", other)),
        None if numeric => "right",
        None => "left",
    };
    let fill = match o.fill.as_deref() {
        None => ' ',
        Some(f) if f.chars().count() == 1 => f.chars().next().unwrap_or(' '),
        Some(f) => return Err(format!("fill is one character, not {:?}", f)),
    };
    let mut v = s;
    let mut len = text::width::display_width(&v);
    if len > w {
        // a fixed-width column cuts what does not fit (never in the middle of a character with its accents)
        let gs: Vec<&str> = text::grapheme::graphemes(&v).collect();
        let mut kept: Vec<&str> = Vec::new();
        let mut cols = 0;
        let order: Box<dyn Iterator<Item = &&str>> = if align == "right" { Box::new(gs.iter().rev()) } else { Box::new(gs.iter()) };
        for g in order {
            let gw = text::width::cluster_width(g);
            if cols + gw > w {
                break;
            }
            cols += gw;
            kept.push(g);
        }
        if align == "right" {
            kept.reverse();
        }
        v = kept.concat();
        len = cols;
    }
    let pad = w - len;
    let f = |n: usize| std::iter::repeat_n(fill, n).collect::<String>();
    Ok(match align {
        "right" => {
            // zeros go between the symbol / sign and the digits, wherever the locale puts them (M8)
            match (fill == '0' && numeric).then(|| v.find(|c: char| c.is_ascii_digit())).flatten() {
                Some(i) => format!("{}{}{}", &v[..i], f(pad), &v[i..]),
                None => format!("{}{}", f(pad), v),
            }
        }
        "center" => format!("{}{}{}", f(pad / 2), v, f(pad - pad / 2)),
        _ => format!("{}{}", v, f(pad)),
    })
}

/// What `currency =` asks for.
enum CurReq {
    Unset,
    Off,
    Own,
    Code(String),
}

fn currency_request(o: &Opts) -> Result<CurReq, String> {
    if let Some(c) = &o.currency_code {
        let up = c.to_ascii_uppercase();
        if !locales::is_currency(&up) {
            let near = locales::nearest_currencies(&up);
            return Err(coded("format.currency", format!("{:?} is not an ISO 4217 currency code CLDR knows (nearest: {})", c, near.join(", "))));
        }
        return Ok(CurReq::Code(up));
    }
    Ok(match o.currency {
        None => CurReq::Unset,
        Some(false) => CurReq::Off,
        Some(true) => CurReq::Own,
    })
}

fn display_of(o: &Opts) -> Result<Display, String> {
    match o.currency_display.as_deref() {
        None | Some("symbol") => Ok(Display::Symbol),
        Some("narrow") => Ok(Display::Narrow),
        Some("code") => Ok(Display::Code),
        Some(other) => Err(format!("currency_display is 'symbol', 'narrow' or 'code', not {:?}", other)),
    }
}

/// `format(value [, name or pattern] [, options])`.  An Err is a mistake of the program (an unknown format, an option
/// that does not fit the value's kind); data that does not fit is [`Shown::Invalid`].
pub fn format_value(loc: &Locale, v: &Value, name: Option<&str>, o: &Opts) -> Result<Shown, String> {
    // L6: a call's own locale
    let own_loc;
    let loc = match &o.locale {
        Some(t) => {
            own_loc = Locale(locales::resolve(t).map_err(|e| e.message)?);
            &own_loc
        }
        None => loc,
    };
    let text = match v {
        Value::Str(s) | Value::Tag(_, s) | Value::Rec(s, _) | Value::Record(_, s) => s.clone(),
        Value::Ref(_, id) => id.clone(),
        _ => String::new(),
    };
    let numeric_opts = o.decimals.is_some() || o.thousands.is_some() || o.currency.is_some() || o.currency_code.is_some() || o.currency_display.is_some() || o.negative.is_some();
    // a user pattern (yyyy-mm-dd): the date or time it asks for, from the stored value
    if let Some(p) = name.filter(|n| kind_of_format(n).is_none() && basic_syntax::tables::is_format_pattern(n)) {
        if numeric_opts {
            return Err("decimals, thousands, currency and negative are for numbers, and a pattern writes a date or a time".to_string());
        }
        if text.is_empty() {
            return Ok(Shown::Text(fit_width(String::new(), o, false)?));
        }
        let toks = user_tokens(p);
        let want_date = toks.iter().any(|t| matches!(t, Tk::Y4 | Tk::Y2 | Tk::MonthName | Tk::MonthAbbr | Tk::M2 | Tk::M1 | Tk::D2 | Tk::D1 | Tk::DayName | Tk::DayAbbr));
        let want_time = toks.iter().any(|t| matches!(t, Tk::H24x2 | Tk::H24x1 | Tk::H12x2 | Tk::H12x1 | Tk::Min | Tk::Sec | Tk::AmPm));
        let mut f = Parts::default();
        if want_date {
            match date_parts(v) {
                Some((y, m, d)) => (f.y, f.m, f.d) = (Some(y), Some(m), Some(d)),
                None => return Ok(Shown::Invalid(text)),
            }
        }
        if want_time {
            match time_parts(v) {
                Some((h, mi, s)) => (f.h, f.mi, f.s) = (Some(h), Some(mi), Some(s)),
                None => return Ok(Shown::Invalid(text)),
            }
        }
        return Ok(Shown::Text(fit_width(render(&toks, &f, loc), o, false)?));
    }
    // the format a typed value shows in when none is named
    let given_name = name;
    let name: Option<String> = match (name, v) {
        (Some(n), _) => Some(n.to_string()),
        (None, Value::Tag(TagKind::Date, _)) => Some("date.short".into()),
        (None, Value::Tag(TagKind::Time, _)) => Some("time.short".into()),
        (None, Value::Tag(TagKind::DateTime, _)) => Some("datetime.short".into()),
        // a value read from a field the catalog shows as money is written as money when no format is named (M10)
        (None, Value::Tag(TagKind::Money(..), _)) if !numeric_opts => Some("money".into()),
        (None, Value::Tag(TagKind::Dec(_) | TagKind::Money(..), _)) => Some("number".into()),
        (None, _) if numeric_opts => Some("number".into()),
        (None, _) => None,
    };
    // a number shown without a named format is plain: no grouping and no symbol, unless an option asks (or the catalog says money)
    let implicit_number = given_name.is_none() && !(matches!(v, Value::Tag(TagKind::Money(..), _)) && !numeric_opts);
    let numeric_value = matches!(v, Value::Tag(TagKind::Dec(_) | TagKind::Money(..), _)) || (!text.is_empty() && Decimal::parse(&text).is_ok() && !matches!(v, Value::Tag(..)));
    let base = match &name {
        None => Shown::Text(text.clone()),
        Some(n) if text.is_empty() => {
            let _ = kind_of_format(n).ok_or_else(|| unknown_format(loc, n))?;
            Shown::Text(String::new())
        }
        Some(n) => {
            let kind = kind_of_format(n).ok_or_else(|| unknown_format(loc, n))?;
            if kind != "number" && numeric_opts {
                return Err(format!("decimals, thousands, currency and negative are for numbers, and {} writes a {}", n, kind));
            }
            // a typed value of another kind is a mistake of the program, not bad data
            if let Value::Tag(t, _) = v {
                let ok = match (kind, t) {
                    ("date", TagKind::Date | TagKind::DateTime) | ("time", TagKind::Time | TagKind::DateTime) | ("datetime", TagKind::DateTime) | ("number", TagKind::Dec(_) | TagKind::Money(..)) => true,
                    _ => false,
                };
                if !ok {
                    return Err(format!("{} is a {} format and the value is a {}: convert it first (parse, date.add, ...)", n, kind, t.name()));
                }
            }
            match kind {
                "date" | "time" | "datetime" => {
                    let pat = tokens(&named_pattern(loc, n));
                    let mut f = Parts::default();
                    let mut good = true;
                    if matches!(kind, "date" | "datetime") {
                        match date_parts(v) {
                            Some((y, m, d)) => (f.y, f.m, f.d) = (Some(y), Some(m), Some(d)),
                            None => good = false,
                        }
                    }
                    if good && matches!(kind, "time" | "datetime") {
                        match time_parts(v) {
                            Some((h, mi, s)) => (f.h, f.mi, f.s) = (Some(h), Some(mi), Some(s)),
                            None => good = false,
                        }
                    }
                    if good {
                        Shown::Text(render(&pat, &f, loc))
                    } else {
                        Shown::Invalid(text.clone())
                    }
                }
                _ => match Decimal::parse(&text) {
                    Err(_) => Shown::Invalid(text.clone()),
                    Ok(d) => {
                        let percent = n == "percent";
                        let mut money = n == "money";
                        let num = loc.0.num();
                        // the currency (M1, M2, M4, M9): which one, and how it is written
                        let req = currency_request(o)?;
                        let display = display_of(o)?;
                        if percent && matches!(req, CurReq::Own | CurReq::Code(_)) {
                            return Err(coded("format.currency", "a percent has no currency: leave currency out of a percent"));
                        }
                        // a value of a field the catalog shows as money: its own currency stands in for the locale's where none was
                        // asked for (clarification 11); the text of a currency field that is not a code follows the plain number (M11)
                        let mut field_code: Option<String> = None;
                        let mut suffix: Option<String> = None;
                        if let (Value::Tag(TagKind::Money(_, cur), _), true, false) = (v, money, o.currency.is_some() || o.currency_code.is_some()) {
                            match &**cur {
                                MoneyCur::Code(c) => field_code = Some(c.clone()),
                                MoneyCur::Text(t) => {
                                    suffix = Some(t.clone());
                                    money = false;
                                }
                                MoneyCur::Plain => money = false,
                            }
                        }
                        let code: Option<String> = match req {
                            CurReq::Code(c) => Some(c),
                            CurReq::Own => Some(own_currency(loc)?),
                            CurReq::Unset if field_code.is_some() => field_code.clone(),
                            CurReq::Unset if money => Some(own_currency(loc)?),
                            CurReq::Off | CurReq::Unset => None,
                        };
                        let cur_text = code.as_deref().map(|c| loc.0.currency_text(c, display));
                        let places = match (o.decimals, v) {
                            (Some(p), _) => p.clamp(0, 28) as usize,
                            // M14: the larger of the field's places and its currency's
                            (None, Value::Tag(TagKind::Money(s, _), _)) if field_code.is_some() => (*s as usize).max(code.as_deref().map(|c| locales::currency_digits(c) as usize).unwrap_or(0)),
                            (None, Value::Tag(TagKind::Money(s, _), _)) if !money => *s as usize,
                            _ if money => code.as_deref().map(|c| locales::currency_digits(c) as usize).unwrap_or(2),
                            (None, Value::Tag(TagKind::Dec(s), _)) => *s as usize,
                            _ => {
                                let nat = natural_places(&d);
                                if percent {
                                    nat.saturating_sub(2)
                                } else {
                                    nat
                                }
                            }
                        };
                        let group = o.thousands.unwrap_or(!implicit_number);
                        let parens = match o.negative.as_deref() {
                            None | Some("minus") => false,
                            Some("parentheses") => true,
                            Some(other) => return Err(format!("negative is 'minus' or 'parentheses', not {:?}", other)),
                        };
                        let pat = if percent {
                            num.percent_pat
                        } else if cur_text.is_some() {
                            num.currency_pat
                        } else if money {
                            num.currency_nocur_pat
                        } else {
                            num.decimal_pat
                        };
                        let mut shown = show_number(loc, &d, &Shape { pat, cur: cur_text.as_deref(), percent, places, group, parens });
                        if let Some(t) = suffix {
                            shown.push(' ');
                            shown.push_str(&t);
                        }
                        Shown::Text(shown)
                    }
                },
            }
        }
    };
    match base {
        Shown::Text(t) => Ok(Shown::Text(fit_width(t, o, numeric_value || (name.as_deref().is_some_and(|n| kind_of_format(n) == Some("number")) && !text.is_empty())).map_err(|e| e.to_string())?)),
        b => Ok(b),
    }
}

/// The currency of a locale's region (L15), or the refusal: money there needs `currency =` (clarification 18).
fn own_currency(loc: &Locale) -> Result<String, String> {
    loc.0.own_currency().map(|c| c.to_string()).ok_or_else(|| coded("format.currency", format!("the locale {} has no currency of its own: write currency = 'EUR' (an ISO 4217 code)", loc.tag())))
}

fn unknown_format(loc: &Locale, n: &str) -> String {
    format!("{:?} is not a named format (the formats are {})", n, format_names(loc))
}

// ------------------------------------------------------------------ parse

/// `parse(text, kind [, format])`: the value in its stored form, `Ok(None)` when the text does not convert (the
/// caller makes an Invalid value), or an Err for a mistake of the program (an unknown kind or format).
pub fn parse_value(loc: &Locale, text: &str, kind: &str, format: Option<&str>, po: &ParseOpts) -> Result<Option<Value>, String> {
    let own_loc;
    let loc = match &po.locale {
        Some(t) => {
            own_loc = Locale(locales::resolve(t).map_err(|e| e.message)?);
            &own_loc
        }
        None => loc,
    };
    let (base, places) = match kind.split_once('(') {
        None => (kind, None),
        Some((b, r)) => (b, Some(r.strip_suffix(')').and_then(|n| n.trim().parse::<u8>().ok()).ok_or_else(|| format!("{:?} is not a kind: write number(2) with the places in the brackets", kind))?)),
    };
    if !basic_syntax::tables::PARSE_KINDS.contains(&base) {
        return Err(format!("{:?} is not a kind parse can make (the kinds are {})", kind, basic_syntax::tables::PARSE_KINDS.join(", ")));
    }
    if places.is_some() && base != "number" {
        return Err(format!("{} takes no number of places: only number(n) does", base));
    }
    // a named format, or a readable pattern (yyyy-mm-dd) for a date or a time
    let user_pat: Option<Vec<Tk>> = match format {
        Some(f) if kind_of_format(f).is_none() && basic_syntax::tables::is_format_pattern(f) => Some(user_tokens(f)),
        _ => None,
    };
    let fk = match format {
        Some(_) if user_pat.is_some() => None,
        Some(f) => Some((f, kind_of_format(f).ok_or_else(|| unknown_format(loc, f))?)),
        None => None,
    };
    if user_pat.is_some() && !matches!(base, "date" | "time" | "datetime") {
        return Err(format!("a pattern reads a date or a time, not a {}", base));
    }
    if let Some((f, k)) = fk {
        let want = if base == "integer" { "number" } else { base };
        if k != want {
            return Err(format!("{} is a {} format and cannot parse a {}", f, k, base));
        }
    }
    let t = text.trim();
    if t.is_empty() {
        return Ok(Some(Value::Str(String::new())));
    }
    let pats = |named: &[&str], iso: &[&str]| -> Vec<Vec<Tk>> {
        if let Some(p) = &user_pat {
            return vec![p.clone()];
        }
        match fk {
            Some((f, _)) => vec![tokens(&named_pattern(loc, f))],
            None => iso.iter().map(|s| tokens(s)).chain(named.iter().map(|n| tokens(&named_pattern(loc, n)))).collect(),
        }
    };
    Ok(match base {
        "text" => Some(Value::Str(text.to_string())),
        "date" => pats(&["date.short", "date.long"], &["YYYY-MM-DD", "D MMM YYYY"]).iter().find_map(|p| {
            let f = read_pattern(t, p, loc)?;
            stored_date(f.y?, f.m?, f.d?).map(|s| Value::Tag(TagKind::Date, s))
        }),
        "time" => pats(&["time.short"], &["HH:mm:ss", "HH:mm", "h:mm:ss AM"]).iter().find_map(|p| {
            let f = read_pattern(t, p, loc)?;
            stored_time(f.h?, f.mi?, f.s.unwrap_or(0)).map(|s| Value::Tag(TagKind::Time, s))
        }),
        "datetime" => pats(&["datetime.short"], &["YYYY-MM-DDTHH:mm:ss", "YYYY-MM-DD HH:mm:ss", "YYYY-MM-DD HH:mm"]).iter().find_map(|p| {
            let f = read_pattern(t, p, loc)?;
            let d = stored_date(f.y?, f.m?, f.d?)?;
            let tm = stored_time(f.h?, f.mi?, f.s.unwrap_or(0))?;
            Some(Value::Tag(TagKind::DateTime, format!("{}{}", d, tm)))
        }),
        "boolean" => {
            let l = t.to_lowercase();
            if YES.contains(&l.as_str()) {
                Some(Value::bool(true))
            } else if NO.contains(&l.as_str()) {
                Some(Value::bool(false))
            } else {
                None
            }
        }
        "json" => text::json::parse(t).ok().map(|j| Value::Tag(TagKind::Json, j.to_text())),
        _ => {
            let nk = fk.map(|(f, _)| f);
            let currency = match po.currency.as_deref() {
                Some(c) => {
                    let up = c.to_ascii_uppercase();
                    if !locales::is_currency(&up) {
                        return Err(coded("format.currency", format!("{:?} is not an ISO 4217 currency code CLDR knows (nearest: {})", c, locales::nearest_currencies(&up).join(", "))));
                    }
                    Some(up)
                }
                None => loc.0.own_currency().map(|c| c.to_string()),
            };
            let Some(d) = read_number(loc, t, nk, currency.as_deref()) else { return Ok(None) };
            if base == "integer" {
                if d != d.trunc() {
                    return Ok(None);
                }
                return Ok(Some(Value::Str(d.to_string_precision(28))));
            }
            match places {
                Some(n) => {
                    // never rounds: more places than the kind keeps do not convert
                    if d.round(n) != d {
                        return Ok(None);
                    }
                    Some(Value::Tag(TagKind::Dec(n), conv::pad_dec(&d, n as usize)))
                }
                None => Some(Value::Str(d.to_string_precision(28))),
            }
        }
    })
}

fn is_space_mark(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}')
}

/// A sign at the start of `t`: the hyphen, U+2212, the locale's minus (negative) or a plus.
fn strip_sign<'a>(t: &mut &'a str, neg: &mut bool, minus: &str) -> bool {
    for m in ["-", "\u{2212}", minus] {
        if let Some(r) = t.strip_prefix(m) {
            *neg = true;
            *t = r.trim_start_matches(is_space_mark);
            return true;
        }
    }
    if let Some(r) = t.strip_prefix('+') {
        *t = r.trim_start_matches(is_space_mark);
        return true;
    }
    false
}

/// A number as a person writes it in the locale (M6): the sign (`-`, U+2212 or the locale's, or the whole in brackets), the
/// currency's symbol, narrow symbol or code for `money`, the locale's grouping (or plain groups of three, or none), the locale's
/// decimal mark.  Never rounds.
fn read_number(loc: &Locale, s: &str, fmt: Option<&str>, currency: Option<&str>) -> Option<Decimal> {
    let num = loc.0.num();
    let mut t = s.trim().trim_matches(is_space_mark);
    let mut neg = false;
    if let Some(inner) = t.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        neg = true;
        t = inner.trim().trim_matches(is_space_mark);
    }
    strip_sign(&mut t, &mut neg, num.minus);
    let percent = fmt == Some("percent");
    if fmt == Some("money") {
        if let Some(code) = currency {
            let mut texts = loc.0.currency_texts(code);
            texts.sort_by_key(|x| std::cmp::Reverse(x.chars().count()));
            let mut found = false;
            for x in &texts {
                if let Some(r) = t.strip_prefix(x.as_str()) {
                    t = r.trim_start_matches(is_space_mark);
                    found = true;
                    break;
                }
                if let Some(r) = t.strip_suffix(x.as_str()) {
                    t = r.trim_end_matches(is_space_mark);
                    found = true;
                    break;
                }
            }
            if !found {
                return None;
            }
            if !neg {
                strip_sign(&mut t, &mut neg, num.minus);
            }
        }
    }
    if percent {
        let mut sign_texts = vec![num.percent.to_string(), "%".to_string()];
        sign_texts.dedup();
        let mut found = false;
        for x in &sign_texts {
            if let Some(r) = t.strip_suffix(x.as_str()) {
                t = r.trim_end_matches(is_space_mark);
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    let (ip, fp) = match t.split_once(num.decimal) {
        Some((a, b)) => (a, Some(b)),
        None => (t, None),
    };
    let digits = |x: &str| x.chars().all(|c| c.is_ascii_digit());
    // the group marks this locale's text may carry: its own, and the look-alikes of a space or an apostrophe
    let group = num.group;
    let marks: Vec<char> = {
        let g: Vec<char> = group.chars().collect();
        let mut m = g.clone();
        if g.iter().any(|c| is_space_mark(*c)) {
            m.extend([' ', '\u{a0}', '\u{202f}']);
        }
        if g.iter().any(|c| matches!(c, '\'' | '\u{2019}')) {
            m.extend(['\'', '\u{2019}']);
        }
        m.sort();
        m.dedup();
        m
    };
    let ip_clean = if ip.chars().any(|c| marks.contains(&c)) {
        let groups: Vec<&str> = ip.split(|c| marks.contains(&c)).collect();
        if groups.iter().any(|g| g.is_empty() || !digits(g)) {
            return None;
        }
        let (pri, sec) = grouping(split_sub(num.decimal_pat).1);
        let (pri, sec) = if pri == 0 { (3, 3) } else { (pri, sec) };
        let last_ok = |n: usize| groups[1..].iter().all(|g| g.len() == n);
        let threes = groups[0].len() <= 3 && last_ok(3);
        let by_locale = {
            let k = groups.len();
            groups[k - 1].len() == pri && groups[1..k - 1].iter().all(|g| g.len() == sec) && groups[0].len() <= sec.max(pri)
        };
        if !(threes || by_locale) {
            return None;
        }
        groups.concat()
    } else {
        if !digits(ip) {
            return None;
        }
        ip.to_string()
    };
    if let Some(f) = fp {
        if f.is_empty() || !digits(f) {
            return None;
        }
    }
    if ip_clean.is_empty() && fp.is_none() {
        return None;
    }
    let numtext = format!("{}{}.{}", if neg { "-" } else { "" }, if ip_clean.is_empty() { "0" } else { &ip_clean }, fp.unwrap_or("0"));
    let d = Decimal::parse(&numtext).ok()?;
    if percent {
        return d.div(&Decimal::from_i64(100)).ok();
    }
    Some(d)
}

// ------------------------------------------------------------------ OCONV and ICONV codes, for the converter's table

/// The named conversion a common OCONV code stands for (`format(x, name)` or a function), used by the checker's
/// message and by the converter.  Defined next to the table of formats so the two stay together.
pub fn is_known_format(name: &str) -> bool {
    kind_of_format(name).is_some()
}
