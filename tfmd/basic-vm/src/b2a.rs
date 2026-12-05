// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Batch 2a at run time: `left`, `mid`, `find`, `insert.sorted`, `sort`, `replace.at`, and the tests behind
//! `a BETWEEN low AND high` and `a IN (...)` (the compiler lowers them to `$between` and `$in`).

use crate::conv;
use crate::value::*;
use crate::vm::*;
use crate::Raise;
use std::cmp::Ordering;
use text::json::{self, Json};
use text::Decimal;

#[cfg(feature = "store")]
use catalog::value::text_sortkey;
/// The sort key of a text (the same two calls as `catalog::value::text_sortkey`, which the browser build does not have).
#[cfg(not(feature = "store"))]
fn text_sortkey(s: &str, ci: bool) -> Vec<u8> {
    if ci {
        text::collate::sortkey(&text::compare::fold_full(s))
    } else {
        text::collate::sortkey(s)
    }
}

/// The orders `insert.sorted` and `sort` take.
pub const ORDERS: &[&str] = &["text", "text.desc", "number", "number.desc", "code", "code.desc", "natural", "natural.desc"];

fn json_err(e: text::Error) -> Raise {
    Raise::new("sys.json.invalid", format!("not valid JSON: {}", e))
}

fn bad_order(name: &str) -> Raise {
    Raise::new("sys.program.invalid_order", format!("{:?} is not a sort order: use {}", crate::error::clip(name), ORDERS.iter().map(|o| format!("'{}'", o)).collect::<Vec<_>>().join(", ")))
}

fn numeric(s: &str) -> Option<Decimal> {
    if s.is_empty() {
        None
    } else {
        Decimal::parse(s).ok()
    }
}

/// Text compared by the collation, in NFC: `é` as one character and as `e` with an accent are the same text, `a` comes
/// before `B`, and the one rule serves `=`, `<`, `between`, `in`, `find` and `sort(list, 'text')`.  Two texts the collation cannot tell
/// apart (they differ only in characters it ignores, such as the marks fm and vm) are told apart by their NFC character codes,
/// so they are never equal.
pub(crate) fn text_cmp(x: &str, y: &str) -> Ordering {
    if x == y {
        return Ordering::Equal;
    }
    text::collate::sortkey(x).cmp(&text::collate::sortkey(y)).then_with(|| text::normalize::nfc(x).chars().cmp(text::normalize::nfc(y).chars()))
}

/// How a list's items are held: the elements of a list value, or the fields of a dynamic array.
enum Items {
    List(Vec<Json>),
    Array(Vec<String>, char),
}

impl Vm {
    fn items_of(&self, v: &Value, mark: char, who: &str) -> R<Items> {
        match v {
            Value::Tag(TagKind::Json, t) => match json::parse(t).map_err(json_err)? {
                Json::Arr(items) => Ok(Items::List(items)),
                _ => Err(Raise::new("sys.collection.not_a_collection", format!("{} needs a list (LIST(...) or [...]) or a dynamic array, not a collection", who))),
            },
            other => {
                let s = sv(other)?;
                if s.is_empty() {
                    Ok(Items::Array(Vec::new(), mark))
                } else {
                    Ok(Items::Array(s.split(mark).map(|x| x.to_string()).collect(), mark))
                }
            }
        }
    }

    /// The text of one list element as a plain value.
    fn json_text(j: &Json) -> String {
        match j {
            Json::Str(s) | Json::Num(s) => s.clone(),
            Json::Bool(b) => (if *b { "1" } else { "0" }).to_string(),
            Json::Null => String::new(),
            other => other.to_text(),
        }
    }

    fn item_texts(items: &Items) -> Vec<String> {
        match items {
            Items::List(v) => v.iter().map(Vm::json_text).collect(),
            Items::Array(v, _) => v.clone(),
        }
    }

    /// Two values compared by kind: dates (and times) as dates, numbers as numbers, text by the collation.
    /// A date against text reads the text as an ISO date; text that is not one is an error that names it.
    pub(crate) fn cmp_by_kind(&self, a: &Value, b: &Value) -> R<Ordering> {
        // text of a case-blind or natural field (read inside a `where`): compared on the field's own keys, as the query compares it
        if let Some(bits) = [a, b].iter().find_map(|v| if let Value::Tag(TagKind::Fold(bits), _) = v { Some(*bits) } else { None }) {
            let (x, y) = (sv(a)?, sv(b)?);
            let (ci, natural) = (bits & 1 != 0, bits & 2 != 0);
            let key = |s: &str| if natural { text::natural::natural_key(s, ci) } else { text_sortkey(s, ci) };
            return Ok(key(x).cmp(&key(y)));
        }
        let kind = |v: &Value| match v {
            Value::Tag(k @ (TagKind::Date | TagKind::Time | TagKind::DateTime), _) => Some(k.clone()),
            _ => None,
        };
        let as_kind = |k: TagKind, v: &Value| -> R<String> {
            if let Value::Tag(k2, s) = v {
                if *k2 == k {
                    return Ok(s.clone());
                }
                return Err(Raise::tag(format!("comparing a {} value with a {} value", k.name(), k2.name())));
            }
            let s = sv(v)?;
            // text is read as the value it names (the stored digits, or ISO) and compared in the stored form,
            // so a program that wrote an ISO literal before the stored forms became digits means the same now
            let stored: Option<String> = match k {
                TagKind::Date => conv::date_to_mv(s).map(conv::mv_to_stored),
                TagKind::Time => {
                    if conv::stored_time_to_secs(s).is_some() {
                        Some(s.to_string())
                    } else {
                        conv::iso_time_to_secs(s).map(conv::secs_to_stored_time)
                    }
                }
                _ => match conv::datetime_to_parts(s) {
                    Some((d, t)) if s.len() == 16 && s.bytes().all(|c| c.is_ascii_digit()) => {
                        let _ = (d, t);
                        Some(s.to_string())
                    }
                    Some((d, t)) => Some(conv::parts_to_stored_datetime(d, t)),
                    // a date alone compares as the start of its day
                    None => conv::date_to_mv(s).map(conv::mv_to_stored),
                },
            };
            match stored {
                Some(t) => Ok(t),
                None => Err(Raise::new("value.not_date", format!("{:?} is not a {} (write it as digits, for example 20200131, or as ISO text, 2020-01-31)", crate::error::clip(s), k.name()))),
            }
        };
        let (x, y) = (sv(a)?, sv(b)?);
        // an empty value orders before every other and equals only another empty one (an empty date field has no date yet);
        // `''` is not 0: `'' = 0` is false
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return Ok(Ordering::Equal),
            (true, false) => return Ok(Ordering::Less),
            (false, true) => return Ok(Ordering::Greater),
            _ => {}
        }
        match (kind(a), kind(b)) {
            (Some(k1), Some(k2)) if k1 != k2 => Err(Raise::tag(format!("comparing a {} value with a {} value", k1.name(), k2.name()))),
            (Some(k), _) | (None, Some(k)) => {
                // a plain number is no date: say what to use (text that names a date is read as one)
                for (v, s, left) in [(a, x, true), (b, y, false)] {
                    if kind(v).is_none() && as_kind(k.clone(), v).is_err() && numeric(s).is_some() {
                        return Err(Raise::tag(if left {
                            format!("comparing the plain number {} with a {} value: convert it with DAY_NUMBER or ISO_DATE", s, k.name())
                        } else {
                            format!("comparing a {} value with the plain number {}: convert it with DAY_NUMBER or ISO_DATE", k.name(), s)
                        }));
                    }
                }
                let p = as_kind(k.clone(), a)?;
                let q = as_kind(k, b)?;
                Ok(p.cmp(&q))
            }
            (None, None) => match (numeric(x), numeric(y)) {
                (Some(p), Some(q)) => Ok(p.cmp(&q)),
                _ => Ok(text_cmp(x, y)),
            },
        }
    }

    /// `cmp_by_kind` for DATA: text that is not a date, set against a date, has no order with it (None: every test is
    /// false, as with an Invalid value) instead of stopping the run.  A plain number against a date stays a mistake of the program.
    pub(crate) fn cmp_data(&self, a: &Value, b: &Value) -> R<Option<Ordering>> {
        match self.cmp_by_kind(a, b) {
            Ok(o) => Ok(Some(o)),
            Err(e) if e.code == "value.not_date" => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn order_cmp(order: &str, x: &str, y: &str) -> R<Ordering> {
        let (base, desc) = match order.strip_suffix(".desc") {
            Some(b) => (b, true),
            None => (order, false),
        };
        let o = match base {
            "text" => text_cmp(x, y),
            "code" => x.chars().cmp(y.chars()),
            // digit runs by value (file2 before file10); text runs by the collation
            "natural" => text::natural::natural_compare(x, y, false),
            "number" => {
                let p = numeric(x).ok_or_else(|| Raise::not_numeric(x))?;
                let q = numeric(y).ok_or_else(|| Raise::not_numeric(y))?;
                p.cmp(&q)
            }
            _ => return Err(bad_order(order)),
        };
        Ok(if desc { o.reverse() } else { o })
    }

    /// The functions of batch 2a; None when `name` is not one of them.
    pub(crate) fn func_b2a(&mut self, name: &str, a: &[Value]) -> Option<R<Value>> {
        let r: R<Value> = match name {
            "left" => (|| -> R<Value> {
                let n = self.to_i(&a[1])?;
                Ok(Value::Str(text::chars::substr(sv(&a[0])?, 1, n).to_string()))
            })(),
            "mid" => (|| -> R<Value> {
                let start = self.to_i(&a[1])?;
                let n = if a.len() > 2 { self.to_i(&a[2])? } else { i64::MAX / 4 };
                Ok(Value::Str(text::chars::substr(sv(&a[0])?, start, n).to_string()))
            })(),
            "replace.at" => (|| -> R<Value> {
                let (f, v, s) = (self.to_i(&a[1])?, self.to_i(&a[2])?, self.to_i(&a[3])?);
                text::darray::replace(sv(&a[0])?, f, v, s, sv(&a[4])?).map(Value::Str).map_err(Raise::text)
            })(),
            "$between" => (|| -> R<Value> {
                let (Some(lo), Some(hi)) = (self.cmp_data(&a[0], &a[1])?, self.cmp_data(&a[0], &a[2])?) else { return Ok(Value::bool(false)) };
                Ok(Value::bool(lo != Ordering::Less && hi != Ordering::Greater))
            })(),
            "$in" => (|| -> R<Value> {
                // a single item may be a list value or a dynamic array: each element is a candidate
                let mut cands: Vec<Value> = Vec::new();
                for v in &a[1..] {
                    match v {
                        Value::Tag(TagKind::Json, _) => {
                            for t in Vm::item_texts(&self.items_of(v, '\u{1d}', "IN")?) {
                                cands.push(Value::Str(t));
                            }
                        }
                        other if a.len() == 2 && sv(other).map(|s| s.contains('\u{1d}') || s.contains('\u{1e}')).unwrap_or(false) => {
                            for t in sv(other)?.split(['\u{1d}', '\u{1e}']) {
                                cands.push(Value::Str(t.to_string()));
                            }
                        }
                        other => cands.push(other.clone()),
                    }
                }
                for c in &cands {
                    if self.cmp_data(&a[0], c)? == Some(Ordering::Equal) {
                        return Ok(Value::bool(true));
                    }
                }
                Ok(Value::bool(false))
            })(),
            "find" => (|| -> R<Value> {
                // with no mark a dynamic array is split at fm and vm, as `in` splits it; each element is compared as `=` compares
                let texts = if a.len() > 2 {
                    let mark = sv(&a[2])?.chars().next().unwrap_or('\u{1d}');
                    Vm::item_texts(&self.items_of(&a[0], mark, "FIND")?)
                } else {
                    match &a[0] {
                        Value::Tag(TagKind::Json, _) => Vm::item_texts(&self.items_of(&a[0], '\u{1d}', "FIND")?),
                        other => {
                            let s = sv(other)?;
                            if s.is_empty() {
                                Vec::new()
                            } else {
                                s.split(['\u{1d}', '\u{1e}']).map(|x| x.to_string()).collect()
                            }
                        }
                    }
                };
                let mut pos = 0;
                for (i, t) in texts.iter().enumerate() {
                    if self.cmp_data(&Value::Str(t.clone()), &a[1])? == Some(Ordering::Equal) {
                        pos = i + 1;
                        break;
                    }
                }
                Ok(Value::int(pos as i64))
            })(),
            // INSERT.AT(list, value, order [, mark]): the place `insert.sorted` would put the value (the first element that is
            // not before it, so a value already there gives its own position); one past the end when every element is before it
            "insert.at" => (|| -> R<Value> {
                let order = sv(&a[2])?.to_string();
                if !ORDERS.contains(&order.as_str()) {
                    return Err(bad_order(&order));
                }
                let mark = if a.len() > 3 { sv(&a[3])?.chars().next().unwrap_or('\u{1d}') } else { '\u{1d}' };
                let items = Vm::item_texts(&self.items_of(&a[0], mark, "INSERT_AT")?);
                let val = sv(&a[1])?;
                let mut at = items.len() + 1;
                for (i, x) in items.iter().enumerate() {
                    if Vm::order_cmp(&order, x, val)? != Ordering::Less {
                        at = i + 1;
                        break;
                    }
                }
                Ok(Value::int(at as i64))
            })(),
            "insert.sorted" | "sort" => (|| -> R<Value> {
                let is_sort = name == "sort";
                let order = if a.len() > if is_sort { 1 } else { 2 } { sv(&a[if is_sort { 1 } else { 2 }])?.to_string() } else { "text".to_string() };
                if !ORDERS.contains(&order.as_str()) {
                    return Err(bad_order(&order));
                }
                let items = self.items_of(&a[0], '\u{1d}', if is_sort { "SORT" } else { "INSERT_SORTED" })?;
                match items {
                    Items::List(mut v) => {
                        if is_sort {
                            let mut err = None;
                            v.sort_by(|x, y| match Vm::order_cmp(&order, &Vm::json_text(x), &Vm::json_text(y)) {
                                Ok(o) => o,
                                Err(e) => {
                                    err.get_or_insert(e);
                                    Ordering::Equal
                                }
                            });
                            if let Some(e) = err {
                                return Err(e);
                            }
                        } else {
                            let val = sv(&a[1])?.to_string();
                            let mut at = v.len();
                            for (i, x) in v.iter().enumerate() {
                                if Vm::order_cmp(&order, &Vm::json_text(x), &val)? == Ordering::Greater {
                                    at = i;
                                    break;
                                }
                            }
                            let elem = match &a[1] {
                                Value::Tag(TagKind::Json, t) => json::parse(t).map_err(json_err)?,
                                Value::Tag(TagKind::Dec(_) | TagKind::Money(..), t) if numeric(t).is_some() => Json::Num(t.clone()),
                                other => {
                                    let s = sv(other)?.to_string();
                                    if !s.is_empty() && s == s.trim() && matches!(json::parse(&s), Ok(Json::Num(_))) {
                                        Json::Num(s)
                                    } else {
                                        Json::Str(s)
                                    }
                                }
                            };
                            v.insert(at, elem);
                        }
                        Ok(Value::Tag(TagKind::Json, Json::Arr(v).to_text()))
                    }
                    Items::Array(mut v, mark) => {
                        if is_sort {
                            let mut err = None;
                            v.sort_by(|x, y| match Vm::order_cmp(&order, x, y) {
                                Ok(o) => o,
                                Err(e) => {
                                    err.get_or_insert(e);
                                    Ordering::Equal
                                }
                            });
                            if let Some(e) = err {
                                return Err(e);
                            }
                        } else {
                            let val = sv(&a[1])?.to_string();
                            let mut at = v.len();
                            for (i, x) in v.iter().enumerate() {
                                if Vm::order_cmp(&order, x, &val)? == Ordering::Greater {
                                    at = i;
                                    break;
                                }
                            }
                            v.insert(at, val);
                        }
                        Ok(Value::Str(v.join(&mark.to_string())))
                    }
                }
            })(),
            _ => return None,
        };
        Some(r)
    }
}
