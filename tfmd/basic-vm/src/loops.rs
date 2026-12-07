// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 3 at run time: the walk over a file (`for each order in orders`), the matches a `where` keeps with their sort
//! keys, the quantifiers (`any order.tags = 'red'`) and `like` / `matches regex`.
//!
//! A walk is a select-list value held in a variable of the program (the compiler's hidden variable); the matches a loop keeps are
//! another, one string per row: a JSON array of the row (its id for a record, else the element in the encoding `for each` uses) and
//! its sort keys.

use crate::value::*;
use crate::vm::*;
use crate::Raise;
use basic_compile::{BinOp, Loc};
use std::cmp::Ordering;
use std::sync::Arc;
#[cfg(not(feature = "store"))]
use crate::nostore::Direction;
#[cfg(feature = "store")]
use store::Direction;
use text::json::Json;

/// The list a walk or an accumulator holds, taken out of its variable (a hidden variable is never Common).
fn list_slot<'a>(vm: &'a mut Vm, loc: Loc) -> Option<&'a mut Value> {
    match loc {
        Loc::Global(i) => vm.fr().vars.get_mut(i as usize),
        Loc::Local(i) => vm.fr().locals.last_mut().and_then(|l| l.vals.get_mut(i as usize)),
        Loc::Common(..) => None,
    }
}

/// A value of the program as one element of a walk: the encoding `for each` over a list reads back (`\0` then `j` + JSON or `s` + text).
fn encode_elem(v: &Value) -> R<String> {
    Ok(match v {
        Value::Tag(TagKind::Json, t) => format!("\u{0}j{}", t),
        other => format!("\u{0}s{}", sv(other)?),
    })
}

/// The text a sort key is compared as (an Invalid or an unset value sorts as empty text, which is first).
fn key_text(v: &Value) -> String {
    match v {
        Value::Invalid(_) | Value::Unassigned => String::new(),
        Value::Ref(_, id) => id.clone(),
        other => sv(other).map(|s| s.to_string()).unwrap_or_default(),
    }
}

fn is_list(v: &Value) -> Option<Vec<Json>> {
    match v {
        Value::Tag(TagKind::Json, s) if s.starts_with('[') => match text::json::parse(s) {
            Ok(Json::Arr(items)) => Some(items),
            _ => None,
        },
        _ => None,
    }
}

/// `x like 'A%'`: `%` any run of characters, `_` one character, `\` makes the next one itself.
pub(crate) fn like_match(pattern: &str, s: &str) -> bool {
    #[derive(PartialEq)]
    enum T {
        Any,
        One,
        Ch(char),
    }
    let mut toks: Vec<T> = Vec::new();
    let mut it = pattern.chars();
    while let Some(c) = it.next() {
        match c {
            '%' => {
                if toks.last() != Some(&T::Any) {
                    toks.push(T::Any)
                }
            }
            '_' => toks.push(T::One),
            '\\' => toks.push(T::Ch(it.next().unwrap_or('\\'))),
            c => toks.push(T::Ch(c)),
        }
    }
    let c: Vec<char> = s.chars().collect();
    let (mut ti, mut ci) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ci < c.len() {
        match toks.get(ti) {
            Some(T::Any) => {
                star = Some(ti);
                mark = ci;
                ti += 1;
            }
            Some(T::One) => {
                ti += 1;
                ci += 1;
            }
            Some(T::Ch(x)) if *x == c[ci] => {
                ti += 1;
                ci += 1;
            }
            _ => match star {
                Some(s) => {
                    ti = s + 1;
                    mark += 1;
                    ci = mark;
                }
                None => return false,
            },
        }
    }
    while let Some(T::Any) = toks.get(ti) {
        ti += 1;
    }
    ti == toks.len()
}

impl Vm {
    /// `EachIds`: the ids of the file named on the stack, in id order, as a walk in `tmp`.
    pub(crate) fn each_ids(&mut self, tmp: Loc) -> R<()> {
        let name = self.pop_s()?;
        let (winfo, fv) = self.file_named(&name)?;
        self.need(&fv, crate::Need::Read)?;
        let d = self.db.as_mut().ok_or_else(no_db)?;
        let rows = d.session.range(fv.ks, None, None, Direction::Forward, None).map_err(|e| Raise::new("sys.file.error", e.to_string()))?;
        let ids: Vec<String> = rows.into_iter().map(|(k, _)| String::from_utf8_lossy(&k).into_owned()).collect();
        let bytes: usize = ids.iter().map(|i| i.len() + 24).sum();
        self.account(0, bytes)?;
        self.account(bytes, 0)?;
        // (DF-15 P3) the walk keeps the id of the file it began on
        self.set_loc(tmp, Value::List(SelList::of_file(ids, winfo.file_id.clone())))
    }

    /// `EachRec`: the next row of the walk in `tmp` that is still in the file goes to `var`; false when the walk is done.
    pub(crate) fn each_rec(&mut self, var: Loc, tmp: Loc, file: Loc) -> R<bool> {
        let fname = match self.get_loc(file, true)? {
            Value::Str(s) => s,
            _ => return Err(internal("a walk over a file lost the file's name")),
        };
        let key = fname.to_ascii_lowercase();
        // (V2) each row of the walk is read by the file as it is now: a file encrypted since the walk began is refused as one that was
        // encrypted before
        self.sync_views();
        let mut info: Arc<FileInfo> = match self.file_infos.get(&key) {
            Some(i) => i.clone(),
            None => self.file_named(&fname)?.0,
        };
        if info.has_encrypted() {
            let fv = FileVar { name: info.name.clone(), ks: info.keyspace, info: None, gen: self.view_gen };
            self.need(&fv, crate::Need::Read)?;
        }
        loop {
            let (next, walk_file) = match list_slot(self, tmp) {
                Some(Value::List(sl)) => (sl.next_id(), sl.file_id.clone()),
                _ => match self.get_loc(tmp, true)? {
                    Value::List(mut sl) => {
                        let n = sl.next_id();
                        let wf = sl.file_id.clone();
                        self.set_loc(tmp, Value::List(sl))?;
                        (n, wf)
                    }
                    _ => (None, None),
                },
            };
            let Some(id) = next else { return Ok(false) };
            // (DF-15 P3) a file dropped and made again under the name is not the file this walk began on: it ends here, and no id of the
            // new file reaches the program
            if walk_file.as_deref().is_some_and(|w| w != info.file_id) {
                return Err(Raise::new("file.unknown", format!("the file {} is not the file this walk began on: it was dropped, or made again under the name", info.name)));
            }
            // (DF-15 P2) a catalog change during the read: the value is dropped and read again by the file as it is now, at most three reads
            let mut attempt = 1;
            let read = loop {
                crate::pause::pause();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                let r = d.session.read(info.keyspace, id.as_bytes());
                if !matches!(r, Ok(Some(_))) || !self.view_moved() {
                    break r;
                }
                if attempt == 3 {
                    return Err(Vm::view_conflict(&info.name, &id));
                }
                attempt += 1;
                self.sync_views();
                info = self.file_named(&fname)?.0;
                if walk_file.as_deref().is_some_and(|w| w != info.file_id) {
                    return Err(Raise::new("file.unknown", format!("the file {} is not the file this walk began on: it was dropped, or made again under the name", info.name)));
                }
                if info.has_encrypted() {
                    let fv = FileVar { name: info.name.clone(), ks: info.keyspace, info: None, gen: self.view_gen };
                    self.need(&fv, crate::Need::Read)?;
                }
            };
            match read {
                Ok(Some(b)) => {
                    let t = Vm::bytes_to_text(b)?;
                    let etag = crate::records::etag_of(&t);
                    let rv = Value::Record(Arc::new(RecMeta { info: info.clone(), id: Some(id), etag: Some(etag), gen: self.view_gen }), info.shield(&t));
                    self.set_loc(var, rv)?;
                    return Ok(true);
                }
                // deleted since the walk began: not a row of it any more
                Ok(None) => continue,
                Err(e) => return Err(Raise::new("sys.file.error", e.to_string())),
            }
        }
    }

    /// `EachPush`: keep the row in `var` with the sort keys on the stack.
    pub(crate) fn each_push(&mut self, acc: Loc, var: Loc, nkeys: u8, file: bool) -> R<()> {
        let mut keys: Vec<String> = Vec::with_capacity(nkeys as usize);
        for _ in 0..nkeys {
            keys.push(key_text(&self.pop()?));
        }
        keys.reverse();
        let raw = self.get_loc(var, false)?;
        // a row of a group keeps the notes of its read through a `where` and an `order by` (they change which rows and in what order,
        // never which record a row was read from)
        let note: RowNotes = match &raw {
            Value::Noted(n, _) if n.one => n.rows.first().cloned().unwrap_or_default(),
            // an element of a money column carries its own row's currency: the note has the one nameless member
            Value::Tag(TagKind::Money(scale, cur), _) => vec![(String::new(), *scale, cur.clone())],
            _ => Vec::new(),
        };
        let row = raw.strip();
        let elem = if file {
            match &row {
                Value::Record(meta, _) => meta.id.clone().unwrap_or_default(),
                _ => return Err(internal("a walk over a file holds something else than a record")),
            }
        } else {
            encode_elem(&row)?
        };
        let mut entry = vec![Json::Str(elem)];
        entry.extend(keys.into_iter().map(Json::Str));
        let text = Json::Arr(entry).to_text();
        let sz = text.len() + 24;
        self.account(0, sz)?;
        match list_slot(self, acc) {
            Some(slot) => match slot {
                Value::List(sl) if note.is_empty() => sl.ids.push(text),
                // the first row with a note: the matches so far had none
                Value::List(sl) => {
                    let mut ids = std::mem::take(&mut sl.ids);
                    let mut rows: Vec<RowNotes> = vec![Vec::new(); ids.len()];
                    ids.push(text);
                    rows.push(note);
                    *slot = Value::Noted(Arc::new(Notes { one: false, col: false, rows, ..Default::default() }), Box::new(Value::List(SelList::from_ids(ids))));
                }
                Value::Noted(n, inner) => {
                    if let Value::List(sl) = &mut **inner {
                        sl.ids.push(text);
                    }
                    Arc::make_mut(n).rows.push(note);
                }
                other => {
                    *other = if note.is_empty() {
                        Value::List(SelList::from_ids(vec![text]))
                    } else {
                        Value::Noted(Arc::new(Notes { one: false, col: false, rows: vec![note], ..Default::default() }), Box::new(Value::List(SelList::from_ids(vec![text]))))
                    }
                }
            },
            None => return Err(internal("the matches of a loop are held in a hidden variable")),
        }
        Ok(())
    }

    /// The matches of `acc` taken out of it: each entry (the element and its sort keys) with its row's notes (empty for none).
    fn entries(&mut self, acc: Loc) -> Vec<(Vec<String>, RowNotes)> {
        let (raw, notes): (Vec<String>, Vec<RowNotes>) = match list_slot(self, acc) {
            Some(Value::List(sl)) => (std::mem::take(&mut sl.ids), Vec::new()),
            Some(Value::Noted(n, inner)) => {
                let rows = std::mem::take(&mut Arc::make_mut(n).rows);
                match &mut **inner {
                    Value::List(sl) => (std::mem::take(&mut sl.ids), rows),
                    _ => (Vec::new(), Vec::new()),
                }
            }
            _ => (Vec::new(), Vec::new()),
        };
        let mut notes = notes.into_iter();
        raw.iter()
            .map(|t| {
                let e: Vec<String> = match text::json::parse(t) {
                    Ok(Json::Arr(items)) => items.into_iter().map(|j| if let Json::Str(s) = j { s } else { String::new() }).collect(),
                    _ => Vec::new(),
                };
                (e, notes.next().unwrap_or_default())
            })
            .collect()
    }

    /// `EachSort`: the matches of `acc` ordered by their keys, as a walk in `tmp`.
    pub(crate) fn each_sort(&mut self, acc: Loc, tmp: Loc, desc: u32, natural: u32) -> R<()> {
        let mut rows = self.entries(acc);
        let mut err: Option<Raise> = None;
        rows.sort_by(|(a, _), (b, _)| {
            for i in 1..a.len().min(b.len()) {
                // a key written `natural` compares its text with digit runs by value; an empty one still comes first
                let o = if natural & (1 << (i - 1)) != 0 && !a[i].is_empty() && !b[i].is_empty() {
                    text::natural::natural_compare(&a[i], &b[i], false)
                } else {
                    match self.cmp_by_kind(&Value::Str(a[i].clone()), &Value::Str(b[i].clone())) {
                        Ok(o) => o,
                        Err(e) => {
                            err.get_or_insert(e);
                            Ordering::Equal
                        }
                    }
                };
                let o = if desc & (1 << (i - 1)) != 0 { o.reverse() } else { o };
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        if let Some(e) = err {
            return Err(e);
        }
        // (an entry without an element is dropped, with its notes)
        let (ids, notes): (Vec<String>, Vec<RowNotes>) = rows.into_iter().filter_map(|(r, n)| r.into_iter().next().map(|e| (e, n))).unzip();
        let list = Value::List(SelList::from_ids(ids));
        if notes.iter().all(|n| n.is_empty()) {
            return self.set_loc(tmp, list);
        }
        self.set_loc(tmp, Value::Noted(Arc::new(Notes { one: false, col: false, rows: notes, ..Default::default() }), Box::new(list)))
    }

    /// `EachToList`: the matches of `acc` as a list value (the ids of a file's rows, or the elements).
    pub(crate) fn each_to_list(&mut self, acc: Loc) -> R<Value> {
        let rows = self.entries(acc);
        let mut items: Vec<Json> = Vec::new();
        for (r, _) in rows {
            let Some(e) = r.into_iter().next() else { continue };
            items.push(match e.strip_prefix('\u{0}') {
                Some(enc) => match Vm::pair_value(enc) {
                    Value::Tag(TagKind::Json, t) => text::json::parse(&t).unwrap_or(Json::Null),
                    other => Json::Str(sv(&other)?.to_string()),
                },
                None => Json::Str(e),
            });
        }
        Ok(Value::Tag(TagKind::Json, Json::Arr(items).to_text()))
    }

    /// One test of a quantifier: `value test other` where either may be a list (the list's elements are tried one by one).
    pub(crate) fn quant(&mut self, word: u8, test: u8) -> R<Value> {
        let r = self.pop()?;
        let l = self.pop()?;
        let (left_list, right_list) = (is_list(&l), is_list(&r));
        // the elements as values, and which side they stand for
        let (elems, list_left): (Vec<Value>, bool) = match (left_list, right_list) {
            (Some(items), _) => (items.iter().map(crate::enhance::from_json).collect(), true),
            (None, Some(items)) => (items.iter().map(crate::enhance::from_json).collect(), false),
            // not a list: one value, the one the quantifier tests (an unset value is none)
            (None, None) => (vec![l.clone()], true),
        };
        let mut hits = 0usize;
        for e in &elems {
            let ok = if list_left { self.quant_test(test, e, &r)? } else { self.quant_test(test, &l, e)? };
            if ok {
                hits += 1;
            }
        }
        let n = elems.len();
        let answer = match word {
            0 => hits > 0,
            // every of none is false (a list of nothing has no row that is all it must be)
            1 => n > 0 && hits == n,
            _ => hits == 0,
        };
        Ok(Value::bool(answer))
    }

    fn quant_test(&mut self, test: u8, a: &Value, b: &Value) -> R<bool> {
        match test {
            0..=5 => {
                let op = [BinOp::Eq, BinOp::Ne, BinOp::Lt, BinOp::Gt, BinOp::Le, BinOp::Ge][test as usize];
                let v = self.binop(op, a.clone(), b.clone())?;
                Ok(text::compare::is_true(sv(&v)?))
            }
            _ => {
                let regex = test >= 8;
                let negated = test % 2 == 1;
                self.like_test(a, b, regex, negated)
            }
        }
    }

    /// `x like pattern` / `x matches regex pattern`.  An Invalid or unset value matches no test (`not like` included).
    pub(crate) fn like_test(&mut self, v: &Value, pat: &Value, regex: bool, negated: bool) -> R<bool> {
        if matches!(v, Value::Invalid(_)) || matches!(pat, Value::Invalid(_)) {
            return Ok(false);
        }
        let (s, p) = (sv(v)?.to_string(), sv(pat)?.to_string());
        let hit = if regex {
            let re = text::regex::Regex::new(&p).map_err(|e| Raise::new("value.wrong_kind", format!("the pattern is not a valid regular expression: {}", e)))?;
            re.is_match(&s)
        } else {
            like_match(&p, &s)
        };
        Ok(hit != negated)
    }
}
