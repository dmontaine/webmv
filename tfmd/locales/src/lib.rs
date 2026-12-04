// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The locales WebMV formats in (names table `cleanroom/shared/lc-locales-currencies-names.md`, rows L1-L16).
//!
//! The data is generated: `tables.rs` is made by `cldr-gen` from the pinned Unicode CLDR 49.0.0 and checked in; nothing is read
//! at run time.  [`resolve`] turns a BCP 47 tag into a [`Locale`] (L1, L3: case-insensitive, written canonically, the parent chain
//! for a tag with no table of its own, `locale.unknown` with the nearest shipped tags otherwise); a `Locale` answers the
//! separators, the patterns, the names of months and days, the AM / PM markers and the currency symbols.

pub mod tables;

use tables::*;

/// How a locale writes numbers (CLDR patterns are kept as CLDR writes them; the formatter reads them).
pub struct Num {
    pub decimal: &'static str,
    pub group: &'static str,
    pub minus: &'static str,
    pub percent: &'static str,
    pub min_group: u8,
    pub decimal_pat: &'static str,
    pub percent_pat: &'static str,
    pub currency_pat: &'static str,
    pub currency_nocur_pat: &'static str,
    pub accounting_pat: &'static str,
}

/// How a locale writes dates and times: indexes into [`MONTHS`] and [`DAYS`], the markers and the internal patterns (L10-L13).
pub struct Cal {
    pub months_wide: u16,
    pub months_abbr: u16,
    pub months_alone: u16,
    pub days_wide: u16,
    pub days_abbr: u16,
    pub am: &'static str,
    pub pm: &'static str,
    pub date_short: &'static str,
    pub date_long: &'static str,
    pub time_short: &'static str,
}

/// One shipped locale.
pub struct Row {
    pub tag: &'static str,
    pub name: &'static str,
    pub num: u16,
    pub cal: u16,
    /// The symbol sets of this locale and its parents, nearest first.
    pub syms: &'static [u16],
}

/// Why a tag is refused: the code is always `locale.unknown`.
#[derive(Debug, Clone, PartialEq)]
pub struct LocaleError {
    pub message: String,
    /// The nearest shipped tags.
    pub nearest: Vec<String>,
}

impl std::fmt::Display for LocaleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// The code of the refusal.
pub const UNKNOWN: &str = "locale.unknown";

/// How a currency is written: its symbol, the narrow symbol, or the code (M4).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Display {
    Symbol,
    Narrow,
    Code,
}

/// A resolved locale: the canonical tag, its region, and the table that answers for it.
#[derive(Clone)]
pub struct Locale {
    pub tag: String,
    pub region: Option<String>,
    script: Option<String>,
    language: String,
    row: &'static Row,
}

impl std::fmt::Debug for Locale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Locale({})", self.tag)
    }
}

fn is_alpha(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic())
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn row_of(tag: &str) -> Option<&'static Row> {
    ROWS.iter().find(|r| r.tag.eq_ignore_ascii_case(tag))
}

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let c = (prev[j - 1] + usize::from(a[i - 1] != b[j - 1])).min(prev[j] + 1).min(cur[j - 1] + 1);
            cur.push(c);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The nearest of `names` to `x` (case-insensitive), at most `n`, the closest first.
pub fn nearest_of<'a>(x: &str, names: impl Iterator<Item = &'a str>, n: usize) -> Vec<String> {
    let xl = x.to_ascii_lowercase();
    let mut v: Vec<(usize, &str)> = names.map(|t| (lev(&xl, &t.to_ascii_lowercase()), t)).collect();
    v.sort();
    v.into_iter().take(n).map(|(_, t)| t.to_string()).collect()
}

/// The shipped tags nearest to `x` (the hint of a refusal).
pub fn nearest(x: &str) -> Vec<String> {
    nearest_of(x, ROWS.iter().map(|r| r.tag), 3)
}

/// The nearest currency codes to `x` (the hint of a refusal).
pub fn nearest_currencies(x: &str) -> Vec<String> {
    nearest_of(x, CURRENCIES.iter().copied(), 3)
}

fn unknown(tag: &str, why: &str) -> LocaleError {
    let near = nearest(tag);
    LocaleError { message: format!("locale.unknown: {tag:?} {why} (nearest: {})", near.join(", ")), nearest: near }
}

/// L1 and L3: a locale from a BCP 47 tag.
pub fn resolve(input: &str) -> Result<Locale, LocaleError> {
    if input.chars().count() > 35 {
        return Err(LocaleError { message: format!("locale.unknown: a locale tag is at most 35 characters (this one has {})", input.chars().count()), nearest: Vec::new() });
    }
    if input.contains('_') {
        let hint = input.replace('_', "-");
        let near = nearest(&hint);
        return Err(LocaleError { message: format!("locale.unknown: {input:?} is written with a hyphen, like {:?}", near.first().cloned().unwrap_or(hint)), nearest: near });
    }
    if input.is_empty() || !input.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(unknown(input, "is not a BCP 47 tag (letters, digits and hyphens)"));
    }
    let subs: Vec<&str> = input.split('-').collect();
    if subs.iter().any(|s| s.is_empty()) {
        return Err(unknown(input, "has an empty part"));
    }
    if subs.iter().skip(1).any(|s| s.len() == 1) {
        return Err(unknown(input, "has an extension (-u-, -t-, -x-), which WebMV does not read"));
    }
    let language = subs[0].to_ascii_lowercase();
    if !((2..=3).contains(&language.len()) || (5..=8).contains(&language.len())) || !is_alpha(&language) {
        return Err(unknown(input, "does not start with a language"));
    }
    // the canonical form (L1)
    let mut canon = vec![language.clone()];
    let mut script = None;
    let mut region = None;
    let mut other = false;
    for p in &subs[1..] {
        if p.len() == 4 && is_alpha(p) && script.is_none() && region.is_none() && !other {
            let t = format!("{}{}", p[..1].to_ascii_uppercase(), p[1..].to_ascii_lowercase());
            script = Some(t.clone());
            canon.push(t);
        } else if ((p.len() == 2 && is_alpha(p)) || (p.len() == 3 && is_digits(p))) && region.is_none() && !other {
            let t = p.to_ascii_uppercase();
            region = Some(t.clone());
            canon.push(t);
        } else {
            other = true;
            canon.push(p.to_ascii_lowercase());
        }
    }
    let canon = canon.join("-");
    if let Some(row) = row_of(&canon) {
        let rsubs: Vec<&str> = row.tag.split('-').collect();
        let region = rsubs.iter().skip(1).find(|p| (p.len() == 2 && is_alpha(p)) || (p.len() == 3 && is_digits(p))).map(|p| p.to_string());
        let script = rsubs.iter().skip(1).find(|p| p.len() == 4 && is_alpha(p)).map(|p| p.to_string());
        return Ok(Locale { tag: row.tag.to_string(), region, script, language: rsubs[0].to_string(), row });
    }
    if !ROWS.iter().any(|r| r.tag == language || r.tag.starts_with(&format!("{language}-"))) {
        return Err(unknown(input, "names a language WebMV has no table for"));
    }
    if let Some(s) = &script {
        if SCRIPTS.binary_search(&s.as_str()).is_err() {
            return Err(unknown(input, "names a script that does not exist"));
        }
    }
    if let Some(r) = &region {
        if REGIONS.binary_search(&r.as_str()).is_err() {
            return Err(unknown(input, "names a region that is not an ISO 3166 or UN M.49 code"));
        }
    }
    if other {
        return Err(unknown(input, "names a variant WebMV has no table for"));
    }
    // the parent chain: parentLocales, then truncation
    let mut x = canon.clone();
    loop {
        if let Some(row) = row_of(&x) {
            return Ok(Locale { tag: canon, region, script, language, row });
        }
        if let Some((_, p)) = PARENTS.iter().find(|(c, _)| *c == x) {
            x = p.to_string();
        } else if let Some((h, _)) = x.rsplit_once('-') {
            x = h.to_string();
        } else {
            break;
        }
    }
    Err(unknown(input, "has no table of its own and no parent with one"))
}

/// The locale a program formats in when no call names one (L4, L5): the system setting `formats.locale`, kept here by the server
/// (at start-up and at every change of the setting).  Delivered `en-US`.
pub const DELIVERED: &str = "en-US";

static DEFAULT: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Set the default locale (the value of `formats.locale`); refused when the tag does not resolve.
pub fn set_default(tag: &str) -> Result<(), LocaleError> {
    let l = resolve(tag)?;
    *DEFAULT.write().unwrap_or_else(|e| e.into_inner()) = l.tag;
    Ok(())
}

/// The tag of the default locale now.
pub fn default_tag() -> String {
    let g = DEFAULT.read().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        DELIVERED.to_string()
    } else {
        g.clone()
    }
}

/// The default locale (`en-US` when none was set).
pub fn default_locale() -> Locale {
    resolve(&default_tag()).unwrap_or_else(|_| resolve(DELIVERED).expect("the en-US table"))
}

/// Every shipped locale: tag, English name, the currency of its region.
pub fn list() -> Vec<(&'static str, &'static str, Option<&'static str>)> {
    ROWS.iter().map(|r| (r.tag, r.name, resolve(r.tag).ok().and_then(|l| l.own_currency()))).collect()
}

/// Is `code` an ISO 4217 code CLDR knows (M1; upper case)?
pub fn is_currency(code: &str) -> bool {
    CURRENCIES.binary_search(&code).is_ok()
}

/// The places ISO 4217 gives a currency (M3).
pub fn currency_digits(code: &str) -> u8 {
    match CURRENCY_DIGITS.binary_search_by(|(c, _)| (*c).cmp(code)) {
        Ok(i) => CURRENCY_DIGITS[i].1,
        Err(_) => DEFAULT_DIGITS,
    }
}

impl Locale {
    pub fn num(&self) -> &'static Num {
        &NUMS[self.row.num as usize]
    }

    pub fn cal(&self) -> &'static Cal {
        &CALS[self.row.cal as usize]
    }

    /// The month names, January first: wide (format), abbreviated (format) or wide stand-alone.
    pub fn months(&self, abbr: bool, alone: bool) -> &'static [&'static str; 12] {
        let c = self.cal();
        &MONTHS[(if abbr { c.months_abbr } else if alone { c.months_alone } else { c.months_wide }) as usize]
    }

    /// The day names, Sunday first.
    pub fn days(&self, abbr: bool) -> &'static [&'static str; 7] {
        let c = self.cal();
        &DAYS[(if abbr { c.days_abbr } else { c.days_wide }) as usize]
    }

    /// The internal pattern of a named date or time format of the locale (`date.short`, `date.long`, `time.short`; the
    /// `datetime.short` is the date, one space, the time - L13).
    pub fn pattern(&self, name: &str) -> Option<String> {
        let c = self.cal();
        match name {
            "date.short" => Some(c.date_short.to_string()),
            "date.long" => Some(c.date_long.to_string()),
            "time.short" => Some(c.time_short.to_string()),
            "datetime.short" => Some(format!("{} {}", c.date_short, c.time_short)),
            _ => None,
        }
    }

    /// The currency of the locale's region (L15): the tag's own region, else the one of CLDR's likely subtags.
    pub fn own_currency(&self) -> Option<&'static str> {
        let region = match &self.region {
            Some(r) => Some(r.as_str()),
            None => {
                let by_script = self.script.as_ref().map(|s| format!("{}-{}", self.language, s));
                let key = by_script.as_deref().filter(|k| LIKELY_REGION.iter().any(|(a, _)| a == k)).unwrap_or(&self.language);
                LIKELY_REGION.iter().find(|(a, _)| *a == key).map(|(_, r)| *r)
            }
        }?;
        REGION_CURRENCY.binary_search_by(|(r, _)| (*r).cmp(region)).ok().map(|i| REGION_CURRENCY[i].1)
    }

    /// CLDR's symbol or narrow symbol of a currency in this locale, if it has one (the code is then the answer).
    fn symbol_of(&self, code: &str, narrow: bool) -> Option<&'static str> {
        for id in self.row.syms {
            let set = SYMSETS[*id as usize];
            if let Ok(i) = set.binary_search_by(|(c, _, _)| (*c).cmp(code)) {
                let v = if narrow { set[i].2 } else { set[i].1 };
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
        None
    }

    /// The text that stands for `code` (M2, M4): CLDR's symbol, else the code.
    pub fn currency_text(&self, code: &str, display: Display) -> String {
        match display {
            Display::Code => code.to_string(),
            Display::Symbol => self.symbol_of(code, false).unwrap_or(code).to_string(),
            Display::Narrow => self.symbol_of(code, true).or_else(|| self.symbol_of(code, false)).unwrap_or(code).to_string(),
        }
    }

    /// Every text that stands for `code` here (the symbol, the narrow symbol, the code): what `parse` accepts (M6).
    pub fn currency_texts(&self, code: &str) -> Vec<String> {
        let mut v = vec![self.currency_text(code, Display::Symbol), self.currency_text(code, Display::Narrow), code.to_string()];
        v.dedup();
        v
    }
}
