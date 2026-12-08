// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The first batch of language enhancements at run time: the check of a typed variable or parameter,
//! collections and lists (JSON text carrying the `json` tag), the text, date and number functions that
//! batch adds, and the loop over a collection's names and values.

use crate::conv;
use crate::value::*;
use crate::vm::*;
use crate::Raise;
use basic_syntax::tables::split_local_type;
use text::json::{self, Json};
use text::Decimal;

fn mismatch(var: &str, ty: &str, what: String) -> Raise {
    Raise::new("sys.program.datatype.mismatch", format!("{} is declared AS {} but was given {}", var.to_uppercase(), ty.to_uppercase(), what))
}

/// A value described for an error message.
fn show(v: &Value) -> String {
    match v {
        Value::Unassigned => "an unassigned value".into(),
        Value::Str(s) | Value::Rec(s, _) => format!("the text {:?}", crate::error::clip(s)),
        Value::Record(m, _) => format!("a record of {}", m.info.name),
        Value::Ref(f, i) => format!("a ref to {} {}", f, i),
        Value::Tag(TagKind::Json, _) => "a collection or list".into(),
        Value::Tag(k, s) => format!("the {} value {}", k.name(), s),
        _ => "a value of another kind".into(),
    }
}

/// `12.5` written with exactly `n` decimal places: `12.50`.
fn with_places(canonical: &str, n: u8) -> String {
    let (int, frac) = match canonical.split_once('.') {
        Some((i, f)) => (i, f.to_string()),
        None => (canonical, String::new()),
    };
    if n == 0 {
        return int.to_string();
    }
    let mut f = frac;
    while f.len() < n as usize {
        f.push('0');
    }
    format!("{}.{}", int, f)
}

/// The error of an element assignment that could not be made: braces on a list are the wrong kind of name (names row 12), any other
/// failure is an element that is not there.
fn set_path_error(e: String) -> Raise {
    if e.contains("this is a list") {
        Raise::new("value.wrong_kind", e)
    } else {
        Raise::new("collection.no_element", e)
    }
}

fn json_err(e: text::Error) -> Raise {
    Raise::new("sys.json.invalid", format!("not valid JSON: {}", e))
}

/// Does the text read as a JSON number (so a collection keeps it as a number, not as text)?
fn is_json_number(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && matches!(json::parse(s), Ok(Json::Num(_)))
}

/// The value of a JSON element as a BASIC value: numbers and text as they are, true / false as 1 / 0, null as empty,
/// a nested collection or list as a collection or list.
pub(crate) fn from_json(j: &Json) -> Value {
    match j {
        Json::Str(s) => Value::Str(s.clone()),
        Json::Num(n) => Value::Str(n.clone()),
        // a JSON true / false is a boolean and a null is a null: each is written back as itself (a round trip keeps them)
        Json::Bool(b) => Value::Tag(TagKind::Bool, (if *b { "1" } else { "0" }).to_string()),
        Json::Null => Value::Tag(TagKind::Null, String::new()),
        other => Value::Tag(TagKind::Json, other.to_text()),
    }
}

impl Vm {
    // ---------------------------------------------------------------- typed variables

    /// Check `v` against the local type `ty` of variable `name`; a date, time, decimal or collection comes back tagged.
    /// An unassigned value passes (reading it is the error).  A wrong kind is an error, never a conversion.
    pub(crate) fn type_check(&self, ty: &str, name: &str, v: Value) -> R<Value> {
        if v == Value::Unassigned {
            return Ok(v);
        }
        // an Invalid value is data, not a mistake of the program: it is kept whatever the variable's type
        if matches!(v, Value::Invalid(_)) {
            return Ok(v);
        }
        let (base, scale) = split_local_type(ty).unwrap_or((ty, None));
        // a boolean is 1 or 0 wherever a number or text is wanted
        let v = match v {
            Value::Tag(TagKind::Bool, s) if base != "boolean" && base != "json" => Value::Str(s),
            v => v,
        };
        match base {
            "datetime" => match v {
                Value::Tag(TagKind::DateTime, _) => Ok(v),
                Value::Str(ref s) if conv::datetime_to_parts(s).is_some() => {
                    let (day, secs) = conv::datetime_to_parts(s).unwrap_or((0, 0));
                    // the ISO form is read, the stored form is kept (hundredths too)
                    let stored = if s.len() == 16 && s.bytes().all(|c| c.is_ascii_digit()) { s.clone() } else { conv::parts_to_stored_datetime(day, secs) };
                    Ok(Value::Tag(TagKind::DateTime, stored))
                }
                other => Err(mismatch(name, ty, format!("{} (a datetime is YYYYMMDDHHMMSSCC text or comes from NOW())", show(&other)))),
            },
            "integer" => {
                let s = match &v {
                    Value::Str(s) | Value::Tag(TagKind::Dec(_) | TagKind::Money(..), s) => s.clone(),
                    other => return Err(mismatch(name, ty, show(other))),
                };
                let d = Decimal::parse(&s).map_err(|_| mismatch(name, ty, show(&v)))?;
                if d != d.trunc() {
                    return Err(mismatch(name, ty, format!("{}, which has decimals (use INT or ROUND first)", s)));
                }
                Ok(self.dec_val(&d.trunc()))
            }
            "text" => match v {
                Value::Str(_) | Value::Rec(..) | Value::Ref(..) => Ok(v),
                other => Err(mismatch(name, ty, format!("{} (convert it explicitly: ISO_DATE, FORMAT, ...)", show(&other)))),
            },
            "number" => {
                let s = match &v {
                    Value::Str(s) | Value::Tag(TagKind::Dec(_) | TagKind::Money(..), s) => s.clone(),
                    other => return Err(mismatch(name, ty, show(other))),
                };
                let d = Decimal::parse(&s).map_err(|_| mismatch(name, ty, show(&v)))?;
                // NUMBER with no places takes any number as it is; NUMBER(n) keeps exactly n places and never rounds
                let Some(n) = scale else { return Ok(self.dec_val(&d)) };
                if d.round(n) != d {
                    return Err(mismatch(name, ty, format!("{}, which has more than {} decimal places (ROUND it first)", s, n)));
                }
                Ok(Value::Tag(TagKind::Dec(n), with_places(&d.round(n).to_string_precision(28), n)))
            }
            "date" => match v {
                Value::Tag(TagKind::Date, _) => Ok(v),
                Value::Str(ref s) if conv::date_to_mv(s).is_some() => Ok(Value::Tag(TagKind::Date, conv::mv_to_stored(conv::date_to_mv(s).unwrap_or(0)))),
                other => Err(mismatch(name, ty, format!("{} (a date is YYYYMMDD text or comes from ISO_DATE(n), TODAY())", show(&other)))),
            },
            "time" => match v {
                Value::Tag(TagKind::Time, _) => Ok(v),
                Value::Str(ref s) if conv::time_to_secs(s).is_some() => {
                    // hundredths of a second in a stored time are kept
                    let stored = if conv::stored_time_to_secs(s).is_some() { s.clone() } else { conv::secs_to_stored_time(conv::time_to_secs(s).unwrap_or(0)) };
                    Ok(Value::Tag(TagKind::Time, stored))
                }
                other => Err(mismatch(name, ty, show(&other))),
            },
            "boolean" => match v {
                Value::Tag(TagKind::Bool, _) => Ok(v),
                Value::Str(s) if s == "0" || s == "1" => Ok(Value::Tag(TagKind::Bool, s)),
                other => Err(mismatch(name, ty, format!("{} (a boolean is true or false, or 1 or 0)", show(&other)))),
            },
            "json" => match v {
                Value::Tag(TagKind::Json, _) => Ok(v),
                Value::Str(ref s) => match json::parse(s) {
                    Ok(j) => Ok(Value::Tag(TagKind::Json, j.to_text())),
                    Err(_) => Err(mismatch(name, ty, show(&v))),
                },
                other => Err(mismatch(name, ty, show(&other))),
            },
            // `f as file`: an open file or the name of one (names stage 4, row 158)
            "file" => match v {
                Value::File(_) | Value::Str(_) => Ok(v),
                other => Err(Raise::new("value.wrong_kind", format!("{} is declared AS FILE but was given {}", name.to_uppercase(), show(&other)))),
            },
            // `line as orders.lines`: a row of a group, a collection of its columns
            group if group.contains('.') => match v {
                Value::Tag(TagKind::Json, ref s) if s.trim_start().starts_with('{') => Ok(v),
                other => Err(Raise::new("value.wrong_kind", format!("{} is declared AS {} (a row of that group) but was given {}", name.to_uppercase(), ty.to_uppercase(), show(&other)))),
            },
            // `order as orders`: a record of that file (names stage 1, row 67)
            file => match v {
                Value::Record(ref m, _) if m.info.name.eq_ignore_ascii_case(file) => Ok(v),
                other => Err(Raise::new(
                    "value.wrong_kind",
                    format!("{} is declared AS {} (a record of the file {}) but was given {}", name.to_uppercase(), ty.to_uppercase(), file, show(&other)),
                )),
            },
        }
    }

    // ---------------------------------------------------------------- collections and lists

    fn json_of(&self, v: &Value, who: &str) -> R<Json> {
        if matches!(v, Value::File(_)) {
            self.guard_safe("a file value")?;
        }
        match v {
            Value::Tag(TagKind::Json, s) => json::parse(s).map_err(json_err),
            other => Err(Raise::new(
                "sys.collection.not_a_collection",
                format!("{} needs a collection or a list, got {} (build one with COLLECTION {{...}}, LIST(...) or JPARSE(text))", who, show(other)),
            )),
        }
    }

    /// An element value written into a collection or list; `mode` says how the source wrote it.
    pub(crate) fn to_json(&self, v: &Value, mode: char) -> R<Json> {
        Ok(match mode {
            's' => Json::Str(sv(v)?.to_string()),
            'n' => {
                // a computed number goes into a collection as it is shown
                let s = self.shown(sv(v)?).into_owned();
                let d = Decimal::parse(&s).map_err(|_| Raise::not_numeric(&s))?;
                Json::Num(d.to_string_precision(28))
            }
            'b' => Json::Bool(sv(v)? == "1"),
            _ => match v {
                Value::Tag(TagKind::Json, s) => json::parse(s).map_err(json_err)?,
                Value::Tag(TagKind::Bool, s) => Json::Bool(s == "1"),
                Value::Tag(TagKind::Null, _) => Json::Null,
                Value::Tag(TagKind::Dec(_) | TagKind::Money(..), s) if is_json_number(s) => Json::Num(s.clone()),
                Value::Tag(..) | Value::Rec(..) | Value::Record(..) | Value::Ref(..) => Json::Str(sv(v)?.to_string()),
                other => {
                    let s = self.shown(sv(other)?).into_owned();
                    if is_json_number(&s) {
                        Json::Num(s)
                    } else {
                        Json::Str(s)
                    }
                }
            },
        })
    }

    /// The position of `key` in a collection (by name) or list (by 1-based position).
    fn step_key(j: &Json, key: &str) -> Option<usize> {
        match j {
            Json::Obj(v) => v.iter().position(|(k, _)| k == key),
            Json::Arr(v) => key.parse::<usize>().ok().filter(|i| *i >= 1 && *i <= v.len()).map(|i| i - 1),
            _ => None,
        }
    }

    fn coll_get(&mut self, a: &[Value]) -> R<Value> {
        // names stage 5: `order{f}` on a record, a ref or a file reads the member whose name `f` holds; the rest of the keys walk on
        if matches!(a[0], Value::Record(..) | Value::Ref(..) | Value::File(_)) {
            let first = self.named_member(&a[0], &a[1])?;
            return if a.len() == 2 { Ok(first) } else { self.coll_walk(first, &a[2..]) };
        }
        self.coll_walk(a[0].clone(), &a[1..])
    }

    fn coll_walk(&self, base: Value, keys: &[Value]) -> R<Value> {
        let mut cur = self.json_of(&base, "a collection element read")?;
        for k in keys {
            let key = sv(k)?.to_string();
            // braces name a key of a collection (or a field of a record by a computed name); a position in a list is `l[2]` (names row 12)
            if matches!(cur, Json::Arr(_)) {
                return Err(Raise::new(
                    "value.wrong_kind",
                    format!("{{{}}} names a key, and this is a list: a position in a list is written with square brackets, l[{}]", crate::error::clip(&key), crate::error::clip(&key)),
                ));
            }
            let Some(i) = Vm::step_key(&cur, &key) else {
                return Err(Raise::new("collection.no_element", format!("there is no element {:?} in the collection or list (HAS(c, key) tests for one)", crate::error::clip(&key))));
            };
            cur = match cur {
                Json::Obj(mut v) => v.swap_remove(i).1,
                Json::Arr(mut v) => v.swap_remove(i),
                other => other,
            };
        }
        Ok(from_json(&cur))
    }

    fn set_path(j: &mut Json, keys: &[String], val: Json) -> Result<(), String> {
        let (first, rest) = keys.split_first().ok_or("no key")?;
        match j {
            Json::Obj(v) => {
                let at = v.iter().position(|(k, _)| k == first);
                if rest.is_empty() {
                    match at {
                        Some(i) => v[i].1 = val,
                        None => v.push((first.clone(), val)),
                    }
                    Ok(())
                } else {
                    match at {
                        Some(i) => Vm::set_path(&mut v[i].1, rest, val),
                        None => Err(format!("there is no element {:?} to set inside", first)),
                    }
                }
            }
            Json::Arr(_) => Err(format!("{{{}}} names a key, and this is a list: a position in a list is written with square brackets, [{}]", crate::error::clip(first), crate::error::clip(first))),
            _ => Err("the element is neither a collection nor a list".into()),
        }
    }

    /// The names and values of a collection (or positions and items of a list) for FOR EACH key, value:
    /// each value carries a leading `s` (a plain value) or `j` (a collection or list).
    pub(crate) fn pairs_of(&self, v: &Value) -> R<Vec<String>> {
        let j = self.json_of(v, "FOR EACH key, value")?;
        let enc = |x: &Json| match x {
            Json::Arr(_) | Json::Obj(_) => format!("j{}", x.to_text()),
            other => format!("s{}", sv(&from_json(other)).unwrap_or("")),
        };
        let mut out = Vec::new();
        match &j {
            Json::Obj(items) => {
                for (k, x) in items {
                    out.push(k.clone());
                    out.push(enc(x));
                }
            }
            Json::Arr(items) => {
                for (i, x) in items.iter().enumerate() {
                    out.push((i + 1).to_string());
                    out.push(enc(x));
                }
            }
            _ => return Err(Raise::new("sys.collection.not_a_collection", "FOR EACH key, value needs a collection or a list")),
        }
        Ok(out)
    }

    /// Undo `pairs_of`'s encoding of one value.
    pub(crate) fn pair_value(enc: &str) -> Value {
        match enc.strip_prefix('j') {
            Some(t) => Value::Tag(TagKind::Json, t.to_string()),
            None => Value::Str(enc.strip_prefix('s').unwrap_or(enc).to_string()),
        }
    }

    // ---------------------------------------------------------------- the functions of the batch

    /// (year, month, day, MV day number) of a date argument.
    fn date_part(&self, v: &Value) -> R<(i64, i64, i64, i64)> {
        let s = sv(v)?;
        let day = conv::date_to_mv(s).ok_or_else(|| Raise::new("value.not_date", format!("{:?} is not a date (YYYYMMDD, or ISO YYYY-MM-DD)", s)))?;
        let (y, m, d) = conv::mv_to_ymd(day);
        Ok((y, m, d, day))
    }

    /// The functions of the first batch of enhancements; None when `name` is not one of them.
    pub(crate) fn func_enhanced(&mut self, name: &str, a: &[Value]) -> Option<R<Value>> {
        let r: R<Value> = match name {
            "$obj" => (|| -> R<Value> {
                let modes: Vec<char> = sv(&a[0])?.chars().collect();
                let mut out: Vec<(String, Json)> = Vec::new();
                for (i, pair) in a[1..].chunks(2).enumerate() {
                    let key = sv(&pair[0])?.to_string();
                    if out.iter().any(|(k, _)| *k == key) {
                        return Err(Raise::new("sys.collection.duplicate_key", format!("the collection literal names {:?} twice", key)));
                    }
                    let v = self.to_json(&pair[1], modes.get(i).copied().unwrap_or('a'))?;
                    out.push((key, v));
                }
                Ok(Value::Tag(TagKind::Json, Json::Obj(out).to_text()))
            })(),
            "$list" => (|| -> R<Value> {
                let modes: Vec<char> = sv(&a[0])?.chars().collect();
                let mut out = Vec::new();
                for (i, v) in a[1..].iter().enumerate() {
                    out.push(self.to_json(v, modes.get(i).copied().unwrap_or('a'))?);
                }
                Ok(Value::Tag(TagKind::Json, Json::Arr(out).to_text()))
            })(),
            "$coll.get" => self.coll_get(a),
            "$coll.set" if matches!(a[0], Value::Record(..)) => (|| -> R<Value> {
                // names stage 5: `order{f} = v` sets the field named by `f` as `order.amount = v` does; deeper keys go inside it
                let n = a.len();
                let mode = sv(&a[n - 1])?.chars().next().unwrap_or('a');
                let name = self.member_name(&a[1], "a field")?;
                if n == 4 {
                    return self.dot_set(&a[0], &name, &a[2]);
                }
                let inner = self.dot_get(&a[0], &name)?;
                let mut j = self.json_of(&inner, "an element assignment")?;
                let val = self.to_json(&a[n - 2], mode)?;
                let keys: Vec<String> = a[2..n - 2].iter().map(|k| sv(k).map(|s| s.to_string())).collect::<R<_>>()?;
                Vm::set_path(&mut j, &keys, val).map_err(set_path_error)?;
                self.dot_set(&a[0], &name, &Value::Tag(TagKind::Json, j.to_text()))
            })(),
            "$coll.set" => (|| -> R<Value> {
                let mut j = self.json_of(&a[0], "an element assignment")?;
                let n = a.len();
                let mode = sv(&a[n - 1])?.chars().next().unwrap_or('a');
                let val = self.to_json(&a[n - 2], mode)?;
                let keys: Vec<String> = a[1..n - 2].iter().map(|k| sv(k).map(|s| s.to_string())).collect::<R<_>>()?;
                Vm::set_path(&mut j, &keys, val).map_err(set_path_error)?;
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            })(),
            "$coll.add" => (|| -> R<Value> {
                let mut j = self.json_of(&a[0], "ADD")?;
                let mode = if a.len() > 2 { sv(&a[2])?.chars().next().unwrap_or('a') } else { 'a' };
                let val = self.to_json(&a[1], mode)?;
                match &mut j {
                    Json::Arr(v) => v.push(val),
                    _ => return Err(Raise::new("sys.collection.not_a_collection", "ADD appends to a list (LIST(...) or [...]); a collection takes c{'key'} = value")),
                }
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            })(),
            "collection" => (|| -> R<Value> {
                if a.is_empty() {
                    return Ok(Value::Tag(TagKind::Json, "{}".into()));
                }
                let j = self.json_of(&a[0], "COLLECTION")?;
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            })(),
            "jparse" => (|| -> R<Value> {
                let j = json::parse(sv(&a[0])?).map_err(json_err)?;
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            })(),
            "keys" => (|| -> R<Value> {
                let j = self.json_of(&a[0], "KEYS")?;
                let ks: Vec<String> = match &j {
                    Json::Obj(v) => v.iter().map(|(k, _)| k.clone()).collect(),
                    Json::Arr(v) => (1..=v.len()).map(|i| i.to_string()).collect(),
                    _ => return Err(Raise::new("sys.collection.not_a_collection", "KEYS needs a collection or a list")),
                };
                Ok(Value::Str(ks.join("\u{1d}")))
            })(),
            "has" => (|| -> R<Value> {
                let j = self.json_of(&a[0], "HAS")?;
                Ok(Value::bool(Vm::step_key(&j, sv(&a[1])?).is_some()))
            })(),
            "split" => (|| -> R<Value> {
                let (s, sep) = (sv(&a[0])?, sv(&a[1])?);
                if sep.is_empty() {
                    return Err(Raise::new("sys.program.invalid", "SPLIT needs a separator that is not empty"));
                }
                let parts: Vec<Json> = s.split(sep).map(|p| Json::Str(p.to_string())).collect();
                Ok(Value::Tag(TagKind::Json, Json::Arr(parts).to_text()))
            })(),
            "join" => (|| -> R<Value> {
                let sep = sv(&a[1])?;
                match &a[0] {
                    Value::Tag(TagKind::Json, s) => match json::parse(s).map_err(json_err)? {
                        Json::Arr(items) => {
                            let parts: Vec<String> = items.iter().map(|x| sv(&from_json(x)).map(|s| s.to_string())).collect::<R<_>>()?;
                            Ok(Value::Str(parts.join(sep)))
                        }
                        _ => Err(Raise::new("sys.collection.not_a_collection", "JOIN needs a list (or a dynamic array); a collection has names and values")),
                    },
                    // a dynamic array: its fields
                    other => Ok(Value::Str(sv(other)?.split('\u{1d}').collect::<Vec<_>>().join(sep))),
                }
            })(),
            "starts.with" => (|| -> R<Value> { Ok(Value::bool(sv(&a[0])?.starts_with(sv(&a[1])?))) })(),
            "ends.with" => (|| -> R<Value> { Ok(Value::bool(sv(&a[0])?.ends_with(sv(&a[1])?))) })(),
            "clamp" => (|| -> R<Value> {
                let (x, lo, hi) = (self.dec(&a[0])?, self.dec(&a[1])?, self.dec(&a[2])?);
                if lo > hi {
                    return Err(Raise::new("sys.program.invalid", "CLAMP: the lower limit is greater than the upper limit"));
                }
                let r = if x < lo {
                    lo
                } else if x > hi {
                    hi
                } else {
                    x
                };
                Ok(self.dec_val(&r))
            })(),
            "coalesce" => {
                let mut found = Value::Str(String::new());
                for v in a {
                    if !matches!(v, Value::Unassigned) && !sv(v).map(|s| s.is_empty()).unwrap_or(false) {
                        found = v.clone();
                        break;
                    }
                }
                Ok(found)
            }
            "add.months" => self.func("date.add", vec![a[0].clone(), a[1].clone(), Value::s("M")]),
            "year" => self.date_part(&a[0]).map(|p| Value::int(p.0)),
            "month" => self.date_part(&a[0]).map(|p| Value::int(p.1)),
            "day" => self.date_part(&a[0]).map(|p| Value::int(p.2)),
            // 1 is Monday, 7 is Sunday (MV day 0, 31 Dec 1967, was a Sunday)
            "weekday" => self.date_part(&a[0]).map(|p| Value::int((p.3 - 1).rem_euclid(7) + 1)),
            "date.format" => (|| -> R<Value> {
                let (y, m, d, day) = self.date_part(&a[0])?;
                Ok(Value::Str(format_date(sv(&a[1])?, y, m, d, (day - 1).rem_euclid(7))))
            })(),
            _ => return self.func_records(name, a),
        };
        Some(r)
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// `YYYY YY MMMM MMM MM DDDD DDD DD` (any case) are replaced; every other character is copied.  English names.
fn format_date(fmt: &str, y: i64, m: i64, d: i64, wd: i64) -> String {
    let chars: Vec<char> = fmt.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].to_ascii_lowercase();
        let n = if matches!(c, 'y' | 'm' | 'd') { chars[i..].iter().take_while(|x| x.to_ascii_lowercase() == c).count() } else { 0 };
        let piece = match (c, n) {
            ('y', 4..) => Some((4, format!("{:04}", y))),
            ('y', 2..=3) => Some((2, format!("{:02}", y.rem_euclid(100)))),
            ('m', 4..) => Some((4, MONTHS[(m - 1) as usize].to_string())),
            ('m', 3) => Some((3, MONTHS[(m - 1) as usize][..3].to_string())),
            ('m', 2) => Some((2, format!("{:02}", m))),
            ('d', 4..) => Some((4, DAYS[wd as usize].to_string())),
            ('d', 3) => Some((3, DAYS[wd as usize][..3].to_string())),
            ('d', 2) => Some((2, format!("{:02}", d))),
            _ => None,
        };
        match piece {
            Some((used, text)) => {
                out.push_str(&text);
                i += used;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}
