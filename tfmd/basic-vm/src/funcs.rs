// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The built-in functions (`basic_compile::BUILTINS` names every one).

use crate::conv;
use crate::value::*;
use crate::vm::*;
use crate::Raise;
use text::multi as mv;
use text::Decimal;

/// The only environment variables `ENV(name)` reads: settings of the process that hold no secret.  `HOME`, `PATH`, the
/// user name and everything else are not on the list.
pub const ENV_ALLOWED: &[&str] = &["TZ", "LANG", "LC_ALL"];

/// A refusal of `format` / `parse`: the codes of the locale rows (`locale.unknown`, `format.currency`) keep their own, the rest are
/// `sys.format.invalid`.
fn format_raise(what: &str, e: String) -> Raise {
    for code in crate::format::ERROR_CODES {
        if let Some(rest) = e.strip_prefix(&format!("{code}: ")) {
            return Raise::new(code, format!("{what}: {rest}"));
        }
    }
    Raise::new("sys.format.invalid", format!("{what}: {e}"))
}

impl Vm {
    fn next_rand(&mut self) -> u64 {
        // xorshift64*: deterministic from the configured seed
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    /// The conventions the run formats in (L5): the run's own locale when the host set one, else the system setting `formats.locale`.
    /// The person's own preference is never used here: a program passes `session.locale` on purpose.
    fn locale(&self) -> crate::format::Locale {
        match self.cfg.locale.as_deref().and_then(crate::format::locale) {
            Some(l) => l,
            None => crate::format::default_locale(),
        }
    }

    /// `session.locale` (L6): the person's own locale when it resolves, else `formats.locale`.
    fn session_locale(&self) -> String {
        match self.cfg.user_locale.as_deref().and_then(crate::format::locale) {
            Some(l) => l.tag().to_string(),
            None => self.locale().tag().to_string(),
        }
    }

    fn date_arg(&self, v: &Value) -> R<i64> {
        let s = sv(v)?;
        conv::date_to_mv(s).ok_or_else(|| Raise::new("value.not_date", format!("{:?} is not a date (YYYYMMDD, or ISO YYYY-MM-DD)", s)))
    }

    pub(crate) fn func(&mut self, name: &str, a: Vec<Value>) -> R<Value> {
        // df50 S9: a file value is not for a safe function - stopped before any argument is converted (`count(f)` would say "cannot be
        // converted to a string")
        if self.in_safe() && a.iter().any(|v| matches!(v, Value::File(_))) {
            self.guard_safe("a file value")?;
        }
        // `sum(order.lines.qty)`: a list read as the array of its elements by the functions that work over many values
        let a = if a.len() == 1 && matches!(name, "sum" | "max" | "min" | "maximum" | "minimum") {
            match crate::records::list_as_array(&a[0]) {
                Some(arr) => vec![arr],
                None => a,
            }
        } else {
            a
        };
        let prec = self.precision();
        macro_rules! s {
            ($i:expr) => {
                sv(&a[$i])?
            };
        }
        macro_rules! n {
            ($i:expr) => {
                self.to_i(&a[$i])?
            };
        }
        macro_rules! d {
            ($i:expr) => {
                self.dec(&a[$i])?
            };
        }
        macro_rules! st {
            ($e:expr) => {
                Ok(Value::Str($e))
            };
        }
        macro_rules! tx {
            ($e:expr) => {
                $e.map(Value::Str).map_err(Raise::text)
            };
        }
        // an Invalid argument: the questions about it are answered, a test is false, anything computed from it is Invalid
        if let Some(Value::Invalid(orig)) = a.iter().find(|v| matches!(v, Value::Invalid(_))) {
            match name {
                "is.invalid" | "original" | "format" | "assigned" | "unassigned" | "vartype" | "arg.present" | "is.empty" | "is.null" | "$dot.set" => {}
                "$between" | "$in" | "matches" | "eq" | "ne" | "lt" | "gt" | "le" | "ge" | "num" | "alpha" | "starts.with" | "ends.with" | "has" => return Ok(Value::bool(false)),
                // (a value the program computes from an Invalid one is made here, once per operation)
                _ => {
                    self.invalid.made += 1;
                    return Ok(Value::Invalid(orig.clone()));
                }
            }
        }
        match name {
            "is.invalid" => Ok(Value::bool(matches!(a[0], Value::Invalid(_)))),
            "original" => match &a[0] {
                Value::Unassigned => Err(Raise::unassigned("")),
                v => st!(sv(v)?.to_string()),
            },
            // format(value, name, then the options in the order of FORMAT_OPTIONS: decimals, width, align, fill, thousands,
            // negative, currency): the compiler supplies all nine, an unassigned one is "not given"
            "format" => {
                let opt_s = |v: &Value| -> R<Option<String>> {
                    match v {
                        Value::Unassigned => Ok(None),
                        o => Ok(Some(sv(o)?.to_string())),
                    }
                };
                let opt_i = |me: &Self, v: &Value| -> R<Option<i64>> {
                    match v {
                        Value::Unassigned => Ok(None),
                        o => Ok(Some(me.to_i(o)?)),
                    }
                };
                let opt_b = |v: &Value| -> R<Option<bool>> {
                    match v {
                        Value::Unassigned => Ok(None),
                        o => Ok(Some(text::compare::is_true(sv(o)?))),
                    }
                };
                let nm = opt_s(&a[1])?;
                // `currency` is true / false or an ISO 4217 code (M1)
                let (currency, currency_code) = match &a[8] {
                    Value::Unassigned => (None, None),
                    o => {
                        let t = sv(o)?;
                        if !t.is_empty() && t.chars().all(|c| c.is_ascii_alphabetic()) && !matches!(t.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n") {
                            (None, Some(t.to_string()))
                        } else {
                            (Some(text::compare::is_true(t)), None)
                        }
                    }
                };
                let o = crate::format::Opts {
                    decimals: opt_i(self, &a[2])?,
                    width: opt_i(self, &a[3])?,
                    align: opt_s(&a[4])?,
                    fill: opt_s(&a[5])?,
                    thousands: opt_b(&a[6])?,
                    negative: opt_s(&a[7])?,
                    currency,
                    currency_code,
                    currency_display: opt_s(&a[9])?,
                    locale: opt_s(&a[10])?,
                };
                if let Value::Invalid(orig) = &a[0] {
                    let shown = crate::format::invalid_display(orig);
                    let fitted = crate::format::format_value(&self.locale(), &Value::Str(shown), None, &crate::format::Opts { width: o.width, align: o.align.clone(), fill: o.fill.clone(), ..Default::default() })
                        .map_err(|e| format_raise("format", e))?;
                    return match fitted {
                        crate::format::Shown::Text(t) => Ok(Value::Str(t)),
                        crate::format::Shown::Invalid(t) => Ok(Value::Str(t)),
                    };
                }
                if a[0] == Value::Unassigned {
                    return Err(Raise::unassigned(""));
                }
                let loc = self.locale();
                // a computed number shows at the display precision (an explicit `decimals` rounds from the full value)
                let v0 = match &a[0] {
                    Value::Str(s) if o.decimals.is_none() => crate::vm::show_number(s, self.precision()).map(Value::Str).unwrap_or_else(|| a[0].clone()),
                    other => other.clone(),
                };
                match crate::format::format_value(&loc, &v0, nm.as_deref(), &o).map_err(|e| format_raise("format", e))? {
                    crate::format::Shown::Text(t) => Ok(Value::Str(t)),
                    crate::format::Shown::Invalid(o) => {
                        self.invalid.made += 1;
                        Ok(Value::Invalid(o))
                    }
                }
            }
            // parse(text, kind, format): the stored form, or an Invalid value that keeps the text
            "parse" => {
                if a[0] == Value::Unassigned {
                    return Err(Raise::unassigned(""));
                }
                let kind = s!(1).to_string();
                let fmt = match &a[2] {
                    Value::Unassigned => None,
                    o => Some(sv(o)?.to_string()),
                };
                let text_in = s!(0).to_string();
                let loc = self.locale();
                let po = crate::format::ParseOpts {
                    locale: match a.get(3) {
                        Some(Value::Unassigned) | None => None,
                        Some(o) => Some(sv(o)?.to_string()),
                    },
                    currency: match a.get(4) {
                        Some(Value::Unassigned) | None => None,
                        Some(o) => Some(sv(o)?.to_string()),
                    },
                };
                match crate::format::parse_value(&loc, &text_in, &kind, fmt.as_deref(), &po).map_err(|e| format_raise("parse", e))? {
                    // text that already is a value of the kind stays as it is (a date tag parsed as a date)
                    Some(v) => Ok(v),
                    None => {
                        self.invalid.made += 1;
                        Ok(Value::Invalid(text_in))
                    }
                }
            }
            "session.user" => st!(self.session.at_vars.get("session.user").or_else(|| self.session.at_vars.get("logname")).cloned().unwrap_or_default()),
            "session.database" => st!(self.session.at_vars.get("session.database").cloned().unwrap_or_default()),
            "session.language" => st!(self.session.at_vars.get("session.language").cloned().unwrap_or_else(|| "en".to_string())),
            "session.locale" => st!(self.session_locale()),
            "assigned" | "arg.present" => Ok(Value::bool(a[0] != Value::Unassigned)),
            // MIN(array) / MAX(array): the least / greatest value of a dynamic array
            "max" | "min" if a.len() == 1 => st!(if name == "max" { mv::maximum(s!(0)) } else { mv::minimum(s!(0)) }),
            "max" | "min" => {
                // two or more numbers: the greatest (or least), compared as exact decimals
                let mut best = d!(0);
                for i in 1..a.len() {
                    let y = d!(i);
                    let take_y = if name == "max" { y > best } else { y < best };
                    if take_y {
                        best = y;
                    }
                }
                Ok(self.dec_val(&best))
            }
            "unassigned" => Ok(Value::bool(a[0] == Value::Unassigned)),
            "vartype" => Ok(Value::int(a[0].type_code())),
            "abs" => {
                let x = d!(0);
                Ok(self.dec_val(&x.abs()))
            }
            "int" => {
                let x = d!(0);
                Ok(self.dec_val(&x.trunc()))
            }
            "ceil" => {
                let x = d!(0);
                let t = x.trunc();
                Ok(self.dec_val(&if x > t { t.add(&Decimal::from_i64(1)).map_err(Raise::text)? } else { t }))
            }
            "floor" => {
                let x = d!(0);
                let t = x.trunc();
                Ok(self.dec_val(&if x < t { t.sub(&Decimal::from_i64(1)).map_err(Raise::text)? } else { t }))
            }
            "frac" => {
                let x = d!(0);
                let r = x.sub(&x.trunc()).map_err(Raise::text)?;
                Ok(self.dec_val(&r))
            }
            "fix" => {
                let x = d!(0);
                let p = if a.len() > 1 { n!(1).clamp(0, 28) as u8 } else { 0 };
                Ok(Value::Str(x.round(p).to_string_precision(prec)))
            }
            "round" => {
                let x = d!(0);
                let p = n!(1).clamp(0, 28) as u8;
                Ok(Value::Str(x.round(p).to_string_precision(28)))
            }
            // MOD: the result takes the sign of the DIVISOR (mod(-7, 3) is 2, mod(7, -3) is -2), as most languages do;
            // `rem` is gone and the old function took the sign of the dividend
            "mod" => {
                let (x, y) = (d!(0), d!(1));
                let mut r = x.rem(&y).map_err(Raise::text)?;
                if !r.is_zero() && r.is_negative() != y.is_negative() {
                    r = r.add(&y).map_err(Raise::text)?;
                }
                Ok(self.dec_val(&r))
            }
            "div" => {
                let (x, y) = (d!(0), d!(1));
                let r = x.div(&y).map_err(Raise::text)?;
                Ok(self.dec_val(&r))
            }
            "idiv" => {
                let (x, y) = (d!(0), d!(1));
                let r = x.div(&y).map_err(Raise::text)?.trunc();
                Ok(self.dec_val(&r))
            }
            "sqrt" | "sin" | "cos" | "tan" | "atan" | "exp" | "ln" => {
                let x = d!(0);
                let r = match name {
                    "sqrt" => x.sqrt(),
                    "sin" => x.sin(),
                    "cos" => x.cos(),
                    "tan" => x.tan(),
                    "atan" => x.atan(),
                    "exp" => x.exp(),
                    _ => x.ln(),
                }
                .map_err(Raise::text)?;
                Ok(self.dec_val(&r))
            }
            "pwr" => {
                let (x, y) = (d!(0), d!(1));
                let r = x.pow(&y).map_err(Raise::text)?;
                Ok(self.dec_val(&r))
            }
            "rnd" => {
                let m = n!(0);
                if m <= 0 {
                    return Err(Raise::new("sys.program.invalid", "RND needs a positive limit"));
                }
                Ok(Value::int((self.next_rand() % (m as u64)) as i64))
            }
            "bitand" => Ok(Value::int(n!(0) & n!(1))),
            "bitor" => Ok(Value::int(n!(0) | n!(1))),
            "bitxor" => Ok(Value::int(n!(0) ^ n!(1))),
            "not" => Ok(Value::bool(!text::compare::is_true(s!(0)))),
            "num" => Ok(Value::bool(!s!(0).is_empty() && Decimal::parse(s!(0)).is_ok())),
            "alpha" => Ok(Value::bool(text::textfn::alpha(s!(0)))),
            "len" | "length" => Ok(Value::int(text::textfn::len(s!(0)) as i64)),
            "bytelen" => Ok(Value::int(s!(0).len() as i64)),
            "upcase" => st!(text::textfn::upcase(s!(0))),
            "downcase" => st!(text::textfn::downcase(s!(0))),
            "swapcase" => st!(text::textfn::swapcase(s!(0))),
            "nfc" => st!(text::normalize::nfc(s!(0))),
            "trim" => {
                if a.len() == 1 {
                    st!(text::textfn::trim(s!(0)))
                } else {
                    let m = if a.len() > 2 { s!(2).chars().next() } else { None };
                    tx!(text::textfn::trim_mode(s!(0), s!(1), m))
                }
            }
            "trimb" => st!(text::textfn::trimb(s!(0))),
            "trimf" => st!(text::textfn::trimf(s!(0))),
            "space" => tx!(text::textfn::space(n!(0))),
            "str" => tx!(text::textfn::str_repeat(s!(0), n!(1))),
            "char" => tx!(text::textfn::char_of(n!(0))),
            "seq" => Ok(Value::int(text::textfn::seq(s!(0)) as i64)),
            "soundex" => st!(text::textfn::soundex(s!(0))),
            "quote" | "dquote" => st!(format!("\"{}\"", s!(0))),
            "squote" => st!(format!("'{}'", s!(0))),
            "right" => st!(text::chars::last_chars(s!(0), n!(1)).to_string()),
            // COUNT(x [, mark]) counts ELEMENTS: those of a collection or list, or the pieces of a dynamic array cut at the
            // mark (fm, vm, sm or tm; with no mark at fm and vm, as `in` and `find` cut it); empty text has none.
            // OCCURRENCES(s, part) is the old two-argument count.
            "count" => match &a[0] {
                Value::Tag(TagKind::Json, t) => match text::json::parse(t) {
                    Ok(text::json::Json::Arr(v)) => Ok(Value::int(v.len() as i64)),
                    Ok(text::json::Json::Obj(v)) => Ok(Value::int(v.len() as i64)),
                    _ => Ok(Value::int(1)),
                },
                _ => {
                    let x = s!(0);
                    let marks: Vec<char> = if a.len() > 1 {
                        match s!(1) {
                            m @ ("\u{1d}" | "\u{1e}" | "\u{1f}" | "\u{1a}") => m.chars().collect(),
                            other => return Err(Raise::new("sys.program.invalid_mark", format!("count(x, mark): the mark is fm, vm, sm or tm, not {:?} (occurrences(s, part) counts how often a part occurs)", crate::error::clip(other)))),
                        }
                    } else {
                        vec!['\u{1d}', '\u{1e}']
                    };
                    Ok(Value::int(if x.is_empty() { 0 } else { x.split(marks.as_slice()).count() as i64 }))
                }
            },
            "$true" => Ok(Value::Tag(TagKind::Bool, "1".to_string())),
            "$false" => Ok(Value::Tag(TagKind::Bool, "0".to_string())),
            "occurrences" => Ok(Value::int(text::darray::count(s!(0), s!(1)) as i64)),
            // a null holds nothing either: is_empty is true for it, and is_null tells it from the empty text
            // a list or a collection holding nothing is empty (`order.tags is empty`), as an empty text is
            "is.empty" => Ok(Value::bool(match &a[0] {
                Value::Tag(TagKind::Json, t) => match text::json::parse(t) {
                    Ok(text::json::Json::Arr(v)) => v.is_empty(),
                    Ok(text::json::Json::Obj(v)) => v.is_empty(),
                    _ => t.is_empty(),
                },
                _ => s!(0).is_empty(),
            })),
            "is.null" => Ok(Value::bool(matches!(a[0], Value::Tag(TagKind::Null, _)))),
            "dcount" => Ok(Value::int(text::darray::dcount(s!(0), s!(1)) as i64)),
            "index" => Ok(Value::int(text::textfn::index(s!(0), s!(1), if a.len() > 2 { n!(2) } else { 1 }) as i64)),
            "field" => {
                let c = if a.len() > 3 { text::fields::Count::N(n!(3)) } else { text::fields::Count::N(1) };
                st!(text::fields::field(s!(0), s!(1), n!(2), c).text)
            }
            "fieldstore" => tx!(text::fields::fieldstore(s!(0), s!(1), n!(2), n!(3), s!(4))),
            "change" => {
                let (src, old, new) = (s!(0).to_string(), s!(1).to_string(), s!(2).to_string());
                if a.len() > 3 {
                    let count = n!(3);
                    let start = if a.len() > 4 { n!(4) } else { 1 };
                    st!(text::textfn::change_n(&src, &old, &new, count, start))
                } else {
                    let r = self.change_checked(&src, &old, &new)?;
                    Ok(Value::Str(r))
                }
            }
            "swap" => {
                let (src, old, new) = (s!(0).to_string(), s!(1).to_string(), s!(2).to_string());
                let r = self.change_checked(&src, &old, &new)?;
                Ok(Value::Str(r))
            }
            "convert" => st!(text::textfn::convert(s!(0), s!(1), s!(2))),
            "compare" => Ok(Value::int(text::compare::compare(s!(0), s!(1), if a.len() > 2 { s!(2) } else { "" }) as i64)),
            "matches" => Ok(Value::bool(text::matches::matches(s!(0), s!(1)).map_err(Raise::text)?)),
            "extract" => st!(text::darray::extract(s!(0), n!(1), n!(2), n!(3)).to_string()),
            // REPLACE(text, old, new) changes every occurrence (the same as CHANGE); with five arguments it replaces an element of a dynamic array
            "replace" if a.len() == 3 => {
                let (src, old, new) = (s!(0).to_string(), s!(1).to_string(), s!(2).to_string());
                let r = self.change_checked(&src, &old, &new)?;
                Ok(Value::Str(r))
            }
            "replace" => tx!(text::darray::replace(s!(0), n!(1), n!(2), n!(3), s!(4))),
            "ins" => tx!(text::darray::insert(s!(0), n!(1), n!(2), n!(3), s!(4))),
            "del" => st!(text::darray::delete(s!(0), n!(1), n!(2), n!(3))),
            "lower" => st!(mv::lower(s!(0))),
            "raise" => st!(mv::raise(s!(0))),
            "maximum" => st!(mv::maximum(s!(0))),
            "minimum" => st!(mv::minimum(s!(0))),
            "sum" => tx!(mv::sum(s!(0), prec)),
            "adds" => tx!(mv::add(s!(0), s!(1))),
            "subs" => tx!(mv::sub(s!(0), s!(1))),
            "divs" => tx!(mv::div(s!(0), s!(1))),
            "mods" => tx!(mv::mods(s!(0), s!(1))),
            "negs" => tx!(mv::negs(s!(0))),
            "abss" => tx!(mv::abss(s!(0))),
            "eqs" => tx!(mv::eqs(s!(0), s!(1))),
            "nes" => tx!(mv::nes(s!(0), s!(1))),
            "lts" => tx!(mv::lts(s!(0), s!(1))),
            "les" => tx!(mv::les(s!(0), s!(1))),
            "gts" => tx!(mv::gts(s!(0), s!(1))),
            "ges" => tx!(mv::ges(s!(0), s!(1))),
            "ands" => tx!(mv::ands(s!(0), s!(1))),
            "ors" => tx!(mv::ors(s!(0), s!(1))),
            "nots" => tx!(mv::nots(s!(0))),
            "ifs" => tx!(mv::ifs(s!(0), s!(1), s!(2))),
            "lens" => tx!(mv::lens(s!(0))),
            "spaces" => tx!(mv::spaces(s!(0))),
            "strs" => tx!(mv::strs(s!(0), s!(1))),
            "trims" => tx!(mv::trims(s!(0))),
            "fmts" => {
                let spec = s!(1).to_string();
                let src = s!(0).to_string();
                let mut out = String::new();
                let mut cur = String::new();
                for ch in src.chars() {
                    if matches!(ch, '\u{1d}' | '\u{1e}' | '\u{1f}') {
                        out.push_str(&conv::fmt(&cur, &spec).map_err(|e| Raise::new("sys.format.invalid", e))?);
                        out.push(ch);
                        cur.clear();
                    } else {
                        cur.push(ch);
                    }
                }
                out.push_str(&conv::fmt(&cur, &spec).map_err(|e| Raise::new("sys.format.invalid", e))?);
                Ok(Value::Str(out))
            }
            "eq" | "ne" | "lt" | "gt" | "le" | "ge" => {
                let Some(o) = self.cmp_data(&a[0], &a[1])? else { return Ok(Value::bool(false)) };
                use std::cmp::Ordering::*;
                Ok(Value::bool(match name {
                    "eq" => o == Equal,
                    "ne" => o != Equal,
                    "lt" => o == Less,
                    "gt" => o == Greater,
                    "le" => o != Greater,
                    _ => o != Less,
                }))
            }
            // FOLD(string, width [, delimiter]): pieces of at most `width` display columns, broken
            // at spaces where possible and never inside a grapheme (design section 8)
            "fold" => {
                let w = n!(1).max(0) as usize;
                let delim = if a.len() > 2 { Some(s!(2)) } else { None };
                tx!(text::layout::fold(s!(0), w, delim))
            }
            "glen" => Ok(Value::int(text::grapheme::glen(s!(0)) as i64)),
            "fmt" => {
                let r = conv::fmt(s!(0), s!(1)).map_err(|e| Raise::new("sys.format.invalid", e))?;
                Ok(Value::Str(r))
            }
            "oconv" => {
                let code = s!(1).to_string();
                let up = code.to_ascii_uppercase();
                let money_or_date = up.starts_with('D') || up.starts_with("MD") || up.starts_with("MR");
                if let Value::Tag(k, _) = &a[0] {
                    if money_or_date || up.starts_with("MT") {
                        return Err(Raise::tag(format!("OCONV(..., {:?}) on a {} value: it is already in its stored form; use FMT, ISO.DATE or DAY.NUMBER", code, k.name())));
                    }
                }
                if up.starts_with('D') && conv::date_to_mv(s!(0)).is_some() {
                    return Err(Raise::tag(format!("OCONV(date, {:?}): a date (YYYYMMDD or ISO) is not a day number; use DAY.NUMBER first or FORMAT", code)));
                }
                let r = conv::oconv(s!(0), &code).map_err(|e| Raise::new("sys.conversion.invalid", e))?;
                Ok(Value::Str(r))
            }
            "iconv" => {
                let code = s!(1).to_string();
                if let Value::Tag(k, _) = &a[0] {
                    return Err(Raise::tag(format!("ICONV(..., {:?}) on a {} value: it is already in its stored form", code, k.name())));
                }
                match conv::iconv(s!(0), &code).map_err(|e| Raise::new("sys.conversion.invalid", e))? {
                    Some(v) => {
                        self.status = 0;
                        Ok(Value::Str(v))
                    }
                    None => {
                        self.status = 1;
                        Ok(Value::s(""))
                    }
                }
            }
            // ---- the one clock of the run
            "date" => Ok(Value::int(self.cfg.clock.day_number())),
            "time" => Ok(Value::int(self.cfg.clock.seconds_of_day())),
            "timedate" => {
                let c = self.cfg.clock;
                let o = conv::oconv(&c.day_number().to_string(), "D").map_err(|e| Raise::new("sys.conversion.invalid", e))?;
                st!(format!("{} {}", conv::secs_to_iso_time(c.seconds_of_day()), o))
            }
            "today" => Ok(Value::Tag(TagKind::Date, conv::mv_to_stored(self.cfg.clock.day_number()))),
            "now" => {
                let c = self.cfg.clock;
                Ok(Value::Tag(TagKind::DateTime, conv::parts_to_stored_datetime(c.day_number(), c.seconds_of_day())))
            }
            "iso.date" => Ok(Value::Tag(TagKind::Date, conv::mv_to_stored(n!(0)))),
            "day.number" => Ok(Value::int(self.date_arg(&a[0])?)),
            "date.add" => {
                let day = self.date_arg(&a[0])?;
                let k = n!(1);
                let unit = if a.len() > 2 { s!(2).to_ascii_uppercase() } else { "D".to_string() };
                let (y, m, dd) = conv::mv_to_ymd(day);
                let r = match unit.as_str() {
                    "D" | "" => day + k,
                    "M" | "Y" => {
                        let months = if unit == "M" { k } else { k * 12 };
                        let t = y * 12 + (m - 1) + months;
                        let (ny, nm) = (t.div_euclid(12), t.rem_euclid(12) + 1);
                        let mut nd = dd;
                        while nd > 28 && conv::stored_to_mv(&format!("{:04}{:02}{:02}", ny, nm, nd)).is_none() {
                            nd -= 1;
                        }
                        conv::stored_to_mv(&format!("{:04}{:02}{:02}", ny, nm, nd)).unwrap_or(day)
                    }
                    _ => return Err(Raise::new("sys.program.invalid", "DATE_ADD unit must be D, M or Y")),
                };
                Ok(Value::Tag(TagKind::Date, conv::mv_to_stored(r)))
            }
            "date.diff" => {
                let (x, y) = (self.date_arg(&a[0])?, self.date_arg(&a[1])?);
                Ok(Value::int(x - y))
            }
            // ---- session and files
            "status" => Ok(Value::int(self.status)),
            "inmat" => Ok(Value::int(self.inmat)),
            "system" => Ok(Value::int(0)),
            "caught" => Ok(Value::bool(self.caught(&s!(0).to_ascii_lowercase()))),
            "catalogued" => Ok(Value::bool(self.deployment.get(s!(0)).is_some())),
            "sumall" | "ischar" => Err(Raise::not_available(&name.to_uppercase())),
            // ENV(name): a variable of the WebMV process, but ONLY from a fixed allow-list of settings that hold no secret
            // (the time zone and the locale); any other name is answered as an unset variable, so a program cannot probe
            // the environment (keys, tokens and paths are never reachable)
            "env" => {
                let wanted = s!(0).to_ascii_uppercase();
                if ENV_ALLOWED.contains(&wanted.as_str()) {
                    st!(std::env::var(&wanted).unwrap_or_default())
                } else {
                    st!(String::new())
                }
            }
            "selectinfo" => {
                let (l, key) = (n!(0), n!(1));
                let list = self.session.lists.get(l.max(0) as usize).and_then(|x| x.as_ref());
                Ok(Value::int(match (key, list) {
                    (1, Some(_)) => 1,
                    (3, Some(x)) => x.remaining() as i64,
                    _ => 0,
                }))
            }
            "recordlocked" => self.recordlocked(&a),
            _ => match self.func_enhanced(name, &a) {
                Some(r) => r,
                None => Err(Raise::new("sys.program.unknown_function", format!("The function {} is not implemented", name.to_uppercase()))),
            },
        }
    }
}
