// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Record values (names stages 1-2): `order.amount` reads a field by its catalog name, `order.lines` is a group's rows,
//! `order.tags` a list, `order.customer` a ref that `.name` follows; `order.status = x` sets one.  The record value is the
//! stored positional text plus [`RecMeta`], so everything positional keeps working.  A collection (`cfg.size`) and a list of
//! rows (a group's column, `rows[2]`) go through the same two words, `$dot` and `$idx`.

use crate::value::*;
use crate::vm::*;
use crate::Raise;
use std::sync::Arc;
use text::json::{self, Json};

const VM: char = '\u{1e}';

/// FNV-1a of the stored text: the ETag a record is read with.
pub(crate) fn etag_of(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// A list value (`order.lines.qty`, `['a', 'b']`) as the dynamic array the multivalue functions (`sum`, `min`, `max` ...) read:
/// the elements one after another, separated by the field mark.  None when the value is not a list of plain elements.
pub(crate) fn list_as_array(v: &Value) -> Option<Value> {
    let Value::Tag(TagKind::Json, s) = v else { return None };
    if !s.starts_with('[') {
        return None;
    }
    match json::parse(s) {
        Ok(Json::Arr(items)) if items.iter().all(|x| matches!(x, Json::Str(_) | Json::Num(_) | Json::Bool(_) | Json::Null)) => {
            Some(Value::Str(items.iter().map(json_text).collect::<Vec<_>>().join("\u{1d}")))
        }
        _ => None,
    }
}

/// The name nearest to `name` among `names` (ignoring case), if any is close.
pub(crate) fn nearest<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let limit = if lower.len() <= 3 { 1 } else { 2 };
    names
        .map(|n| (distance(&lower, &n.to_ascii_lowercase()), n))
        .filter(|(d, _)| *d <= limit)
        .min_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(y.1)))
        .map(|(_, n)| n.to_string())
}

enum Slot {
    Id,
    Field(usize),
    Group(String),
    /// A computed member that has no position: an index into `FileInfo::computed`.
    Computed(usize),
}

fn unknown_field(info: &FileInfo, name: &str) -> Raise {
    let mut names: Vec<&str> = info.fields.iter().map(|f| f.name.as_str()).chain(info.computed.iter().map(|c| c.0.as_str())).collect();
    names.push("id");
    let hint = nearest(name, names.into_iter()).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
    if info.fields.is_empty() {
        return Raise::new("field.unknown", format!("{} has no described fields, so {} is not one (read it by position: record<1>)", info.name, name));
    }
    Raise::new("field.unknown", format!("{} has no field {}{}", info.name, name, hint)).with_field(name)
}

fn resolve(info: &FileInfo, name: &str) -> Result<Slot, Raise> {
    if name.eq_ignore_ascii_case("id") {
        return Ok(Slot::Id);
    }
    if let Some(i) = info.fields.iter().position(|f| f.name.eq_ignore_ascii_case(name)) {
        return Ok(Slot::Field(i));
    }
    if let Some(i) = info.computed.iter().position(|c| c.0.eq_ignore_ascii_case(name)) {
        return Ok(Slot::Computed(i));
    }
    for i in 0..info.fields.len() {
        if let Some(g) = info.shape(i).group {
            if g.eq_ignore_ascii_case(name) {
                return Ok(Slot::Group(g));
            }
        }
    }
    Err(unknown_field(info, name))
}

fn members(info: &FileInfo, group: &str) -> Vec<usize> {
    (0..info.fields.len()).filter(|i| info.shape(*i).group.is_some_and(|g| g.eq_ignore_ascii_case(group))).collect()
}

/// The description of the group `g` of `info` as a file value of its own (`f{'g'}`): the parent's keyspace and the members renumbered.
fn group_info(info: &FileInfo, g: &str) -> FileInfo {
    let idx = members(info, g);
    FileInfo {
        name: format!("{}.{}", info.name, g),
        keyspace: info.keyspace,
        fields: idx.iter().map(|i| info.fields[*i].clone()).collect(),
        shapes: idx.iter().map(|i| info.shape(*i)).collect(),
        computed: Vec::new(),
        folds: idx.iter().map(|i| info.fold(*i)).collect(),
        money: Vec::new(),
        encrypted: idx.iter().map(|i| info.is_encrypted(*i)).collect(),
        file_id: info.file_id.clone(),
    }
}

fn field_text(text_: &str, i: usize) -> &str {
    text::darray::extract(text_, i as i64 + 1, 0, 0)
}

fn json_text(j: &Json) -> String {
    match j {
        Json::Str(s) | Json::Num(s) => s.clone(),
        Json::Bool(b) => (if *b { "1" } else { "0" }).to_string(),
        Json::Null => String::new(),
        other => other.to_text(),
    }
}

/// The notes of one row of a group: each money member (of `ms`, the group's members) and the currency THIS row was read with.  `cell(j)`
/// is the value of the row in member `j` of `ms`.
fn row_notes_of(info: &FileInfo, ms: &[usize], text_: &str, cell: &dyn Fn(usize) -> String) -> RowNotes {
    let mut row_notes: RowNotes = Vec::new();
    for i in ms.iter() {
        let (Some(spec), FieldType::Number { scale }) = (info.money_of(*i), info.fields[*i].ty) else { continue };
        let cur = match (&spec.code, spec.row_from, spec.from) {
            (Some(c), _, _) => crate::format::MoneyCur::Code(c.clone()),
            (None, Some(at), _) => match ms.iter().position(|m| *m == at) {
                Some(j) => crate::format::MoneyCur::of_text(&cell(j)),
                None => continue,
            },
            (None, None, Some(at)) => crate::format::MoneyCur::of_text(field_text(text_, at)),
            // money whose currency this run may not read (an encrypted currency field): the plain number, grouped
            _ => crate::format::MoneyCur::Plain,
        };
        row_notes.push((info.fields[*i].name.clone(), scale, Arc::new(cur)));
    }
    row_notes
}

fn wrong_kind(name: &str, what: &str) -> Raise {
    Raise::new("value.wrong_kind", format!("`.{}` reads the data a value holds, and {} holds none: a function of a value is written `..{}`", name, what, name))
}

/// The error of a row member that the group does not have (names decision 14): a row never takes a new key.
fn row_no_member(name: &str, kv: &[(String, Json)]) -> Raise {
    let hint = nearest(name, kv.iter().map(|(k, _)| k.as_str())).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
    let all: Vec<&str> = kv.iter().map(|(k, _)| k.as_str()).collect();
    Raise::new("collection.no_element", format!("there is no element {:?} in the row: its members are {}{}", name, all.join(", "), hint))
}

impl Vm {
    /// Element `at` of a group, a column or a loop that carries `notes`, as the value it is: a row keeps its own notes; an element of a
    /// money column is a money value in its own row's currency.  Without a note for it, the plain element.
    pub(crate) fn element_of(&self, notes: &Arc<Notes>, at: usize, v: Value) -> Value {
        let found = notes.rows.get(at).filter(|r| !r.is_empty());
        let Some(row) = found else { return v };
        match &v {
            Value::Tag(TagKind::Json, _) if !notes.col => Value::Noted(Arc::new(Notes { one: true, col: false, rows: vec![row.clone()], ..Default::default() }), Box::new(v)),
            Value::Str(n) if (notes.col || row[0].0.is_empty()) && !n.is_empty() => self.row_money_value(Some(row), &row[0].0, n),
            _ => v,
        }
    }

    /// The shape (member names in the catalog's spelling, and the file each ref member points at) of the group rows `kv` is one
    /// of: a row read out of a group keeps its members.  None for a collection of the program's own.
    fn row_shape_of(&self, kv: &[(String, Json)]) -> Option<&Vec<(String, Option<String>)>> {
        self.row_shapes.iter().find(|s| s.len() == kv.len() && s.iter().zip(kv.iter()).all(|(a, (k, _))| a.0 == *k))
    }

    /// Member `name` (the catalog's spelling) of a group row as the value it is: a money member carries the currency its own row was
    /// read with - the note the row's read made, held WITH the value read (`Value::Noted`), never in a table of the run - so nothing
    /// another record or file read can change it (names table M11, section 9).
    fn row_money_value(&self, notes: Option<&RowNotes>, name: &str, n: &str) -> Value {
        let plain = || crate::enhance::from_json(&Json::Str(n.to_string()));
        let Some((_, scale, cur)) = notes.and_then(|r| r.iter().find(|(k, _, _)| k.eq_ignore_ascii_case(name))) else { return plain() };
        if text::Decimal::parse(n).is_err() {
            return plain();
        }
        Value::Tag(TagKind::Money(*scale, cur.clone()), n.to_string())
    }

    /// `x.name` inside a `where`: as `dot_get`, but text of a case-blind or natural field keeps its collation.
    pub(crate) fn dot_get_where(&mut self, base: &Value, name: &str) -> R<Value> {
        let v = self.dot_get(base, name)?;
        let Value::Str(s) = &v else { return Ok(v) };
        let info = match base {
            Value::Record(meta, _) => meta.info.clone(),
            Value::Ref(file, _) => self.file_named(file)?.0,
            _ => return Ok(v),
        };
        if let Some(i) = info.fields.iter().position(|f| f.name.eq_ignore_ascii_case(name)) {
            let bits = info.fold(i);
            if bits != 0 && !info.shape(i).list && info.shape(i).refto.is_none() {
                return Ok(Value::Tag(TagKind::Fold(bits), s.clone()));
            }
        }
        Ok(v)
    }

    /// `x.name`: the data `x` holds.
    pub(crate) fn dot_get(&mut self, base: &Value, name: &str) -> R<Value> {
        match base {
            // a row read with its notes: its money members follow the row's own currency; a group's column is plain numbers
            Value::Noted(n, inner) if n.one => self.dot_get_in(inner, name, n.rows.first()),
            // a group's column of a money member: each element is money in its own row's currency
            Value::Noted(n, inner) if !n.col => {
                let column = self.dot_get_in(inner, name, None)?;
                let rows: Vec<RowNotes> = n.rows.iter().map(|r| r.iter().filter(|(k, _, _)| k.eq_ignore_ascii_case(name)).cloned().collect()).collect();
                if rows.iter().all(|r| r.is_empty()) {
                    return Ok(column);
                }
                Ok(Value::Noted(Arc::new(Notes { one: false, col: true, rows, ..Default::default() }), Box::new(column)))
            }
            Value::Noted(_, inner) => self.dot_get_in(inner, name, None),
            other => self.dot_get_in(other, name, None),
        }
    }

    fn dot_get_in(&mut self, base: &Value, name: &str, notes: Option<&RowNotes>) -> R<Value> {
        match base {
            Value::Unassigned => Err(Raise::unassigned("")),
            Value::Record(meta, text_) => self.rec_get(meta, text_, name),
            Value::Ref(file, id) => {
                let (mut info, mut fv) = self.file_named(file)?;
                // following a ref reads the target file: the grants in force must allow it, and a file with encrypted fields is closed to a
                // program run by the server, as reading it directly is (DF-6)
                self.need_id(&fv, crate::Need::Read, id)?;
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
                        return Err(Vm::view_conflict(&info.name, id));
                    }
                    attempt += 1;
                    (info, fv) = self.file_named(file)?;
                    self.need_id(&fv, crate::Need::Read, id)?;
                };
                match read {
                    Ok(Some(b)) => {
                        let t = Vm::bytes_to_text(b)?;
                        let meta = Arc::new(RecMeta { info, id: Some(id.clone()), etag: Some(etag_of(&t)), gen: self.view_gen });
                        let shown = meta.info.shield(&t);
                        self.rec_get(&meta, &shown, name)
                    }
                    Ok(None) => Err(Raise::new("record.missing", format!("the ref points at {} {}, which is not in the file", file, id))),
                    Err(e) => Err(Raise::new("sys.file.error", e.to_string())),
                }
            }
            Value::Tag(TagKind::Json, s) => {
                let j = json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?;
                match &j {
                    Json::Obj(v) => {
                        // a row of a group: its members are the group's, matched ignoring case, a ref member followed
                        if let Some(shape) = self.row_shape_of(v) {
                            let at = v.iter().position(|(k, _)| k == name).or_else(|| v.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)));
                            return match at {
                                Some(i) => Ok(match (&shape[i].1, &v[i].1) {
                                    (Some(file), Json::Str(id)) if !id.is_empty() => Value::Ref(file.clone(), id.clone()),
                                    (_, Json::Str(n)) if !n.is_empty() => self.row_money_value(notes, &v[i].0, n),
                                    _ => crate::enhance::from_json(&v[i].1),
                                }),
                                None => Err(row_no_member(name, v)),
                            };
                        }
                        match v.iter().find(|(k, _)| k == name) {
                            Some((_, x)) => Ok(crate::enhance::from_json(x)),
                            None => Err(Raise::new("collection.no_element", format!("there is no element {:?} in the collection (HAS(c, key) tests for one)", name))),
                        }
                    }
                    // a group's rows: the column of one member
                    Json::Arr(rows) if rows.iter().all(|r| matches!(r, Json::Obj(_))) => {
                        let mut out = Vec::new();
                        for r in rows {
                            if let Json::Obj(kv) = r {
                                let hit = kv.iter().find(|(k, _)| k == name).or_else(|| kv.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)));
                                match hit {
                                    Some((_, x)) => out.push(x.clone()),
                                    None => {
                                        let hint = nearest(name, kv.iter().map(|(k, _)| k.as_str())).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
                                        return Err(Raise::new("field.unknown", format!("the rows have no column {}{}", name, hint)));
                                    }
                                }
                            }
                        }
                        Ok(Value::Tag(TagKind::Json, Json::Arr(out).to_text()))
                    }
                    _ => Err(wrong_kind(name, "a list")),
                }
            }
            Value::Str(_) | Value::Tag(..) | Value::Invalid(_) | Value::Rec(..) => Err(wrong_kind(name, "a single value")),
            _ => Err(wrong_kind(name, "this value")),
        }
    }

    fn rec_get(&mut self, meta: &Arc<RecMeta>, text_: &str, name: &str) -> R<Value> {
        let info = &meta.info;
        match resolve(info, name)? {
            Slot::Id => Ok(Value::Str(meta.id.clone().unwrap_or_default())),
            Slot::Computed(k) => {
                let (cname, group, ty) = info.computed[k].clone();
                let (t, invalid) = self.computed_answer(meta, text_, &cname)?;
                if invalid {
                    return Ok(Value::Invalid(t));
                }
                if group.is_some() {
                    let items: Vec<Json> = if t.is_empty() { Vec::new() } else { t.split(VM).map(|v| Json::Str(v.to_string())).collect() };
                    return Ok(Value::Tag(TagKind::Json, Json::Arr(items).to_text()));
                }
                if t.is_empty() {
                    return Ok(Value::Str(String::new()));
                }
                Ok(self.typed_read(ty, t))
            }
            Slot::Field(i) => {
                let mut x = field_text(text_, i).to_string();
                let sh = info.shape(i);
                if info.is_encrypted(i) {
                    // no field key is held here (the command line): the mask, never the sealed token (DF-4)
                    x = info.masked_member(text_, i);
                    if !sh.list && !x.is_empty() {
                        return Ok(Value::Str(x));
                    }
                }
                if sh.list {
                    let items: Vec<Json> = if x.is_empty() { Vec::new() } else { x.split(VM).map(|v| Json::Str(v.to_string())).collect() };
                    return Ok(Value::Tag(TagKind::Json, Json::Arr(items).to_text()));
                }
                if x.is_empty() {
                    return Ok(Value::Str(String::new()));
                }
                if let Some(f) = sh.refto {
                    return Ok(Value::Ref(f, x));
                }
                let v = self.typed_read(info.fields[i].ty, x);
                // a field the catalog shows as money carries the currency THIS record gives it (names table M10, M11)
                if let (Value::Tag(TagKind::Dec(scale), n), Some(spec)) = (&v, info.money_of(i)) {
                    let cur = match (&spec.code, spec.from) {
                        (Some(c), _) => crate::format::MoneyCur::Code(c.clone()),
                        (None, Some(at)) => crate::format::MoneyCur::of_text(field_text(text_, at)),
                        _ => crate::format::MoneyCur::Plain,
                    };
                    return Ok(Value::Tag(TagKind::Money(*scale, Arc::new(cur)), n.clone()));
                }
                Ok(v)
            }
            Slot::Group(g) => {
                let ms = members(info, &g);
                let cols: Vec<Vec<String>> = ms
                    .iter()
                    .map(|i| {
                        let x = if info.is_encrypted(*i) { info.masked_member(text_, *i) } else { field_text(text_, *i).to_string() };
                        if x.is_empty() { Vec::new() } else { x.split(VM).map(|s| s.to_string()).collect() }
                    })
                    .collect();
                let n = cols.iter().map(|c| c.len()).max().unwrap_or(0);
                // the row formulas of the group: one answer for each row, a member of the row like the others
                let mut extra: Vec<(String, Vec<String>)> = Vec::new();
                for (cname, cg, _) in info.computed.clone() {
                    if cg.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&g)) {
                        let (t, _) = self.computed_answer(meta, text_, &cname)?;
                        extra.push((cname, if t.is_empty() { Vec::new() } else { t.split(VM).map(str::to_string).collect() }));
                    }
                }
                let shape: Vec<(String, Option<String>)> = ms.iter().map(|i| (info.fields[*i].name.clone(), info.shape(*i).refto)).chain(extra.iter().map(|(n, _)| (n.clone(), None))).collect();
                if !self.row_shapes.contains(&shape) {
                    self.row_shapes.push(shape);
                }
                let mut all_notes: Vec<RowNotes> = Vec::with_capacity(n);
                let rows: Vec<Json> = (0..n)
                    .map(|r| {
                        let mut kv: Vec<(String, Json)> = ms.iter().enumerate().map(|(k, i)| (info.fields[*i].name.clone(), Json::Str(cols[k].get(r).cloned().unwrap_or_default()))).collect();
                        kv.extend(extra.iter().map(|(n, v)| (n.clone(), Json::Str(v.get(r).cloned().unwrap_or_default()))));
                        // the money members of the row (M11) carry the currency THIS row was read with: its own row's currency member, the
                        // record's currency field, or the catalog's code - decided here for this record (a currency field this person may
                        // not read has no spec, so the amount stays plain).  The decision travels WITH the value as its notes - never in
                        // the row's text or members, never in a table of the run - so nothing is shared between records or files.
                        all_notes.push(row_notes_of(info, &ms, text_, &|j| cols[j].get(r).cloned().unwrap_or_default()));
                        Json::Obj(kv)
                    })
                    .collect();
                let list = Value::Tag(TagKind::Json, Json::Arr(rows).to_text());
                if all_notes.iter().all(|r| r.is_empty()) {
                    return Ok(list);
                }
                Ok(Value::Noted(Arc::new(Notes { one: false, col: false, rows: all_notes, ..Default::default() }), Box::new(list)))
            }
        }
    }

    /// The answer of a computed member of a record value: its text, and whether it is an Invalid value.
    fn computed_answer(&mut self, meta: &Arc<RecMeta>, text_: &str, name: &str) -> R<(String, bool)> {
        let id = meta.id.clone().unwrap_or_default();
        // (DF-15 P3) the record's file is the file it was read from, not one made again under the name
        #[cfg(feature = "store")]
        self.fresh_info(&meta.info, meta.gen)?;
        let d = self.db.as_ref().ok_or_else(no_db)?;
        // the same rule as a query and a record read: a computed field whose formula reads, through a ref or a same-key member, a file the
        // run's person may not read is not theirs to see - the named exception, never the value
        if let Some(a) = self.access_now() {
            if let Some((target, step)) = d.catalog.computed_unreadable(&meta.info.name, name, &|n| a.allow(n, crate::Need::Read).is_ok()) {
                a.refused(&target, crate::Need::Read, "", "sys.permission.denied");
                return Err(Raise::fatal("sys.permission.denied", format!("The computed field {} of {} reads the file {} through {}, which you may not read: ask an administrator for the read right on it", name, meta.info.name, target, step)));
            }
        }
        match d.catalog.computed_member(&meta.info.name, &id, text_, name) {
            Some(Ok(a)) => Ok(a),
            Some(Err(e)) => Err(Raise::new("field.computed", format!("{} is computed and could not be worked out: {}", name, e))),
            None => Err(unknown_field(&meta.info, name)),
        }
    }

    /// `x.name = v`: `x` with the member set (the compiler stores the result back where `x` came from).
    pub(crate) fn dot_set(&mut self, base: &Value, name: &str, v: &Value) -> R<Value> {
        let v = match v {
            Value::Noted(_, inner) => &**inner,
            other => other,
        };
        let base_plain = base.clone().strip();
        let base = &base_plain;
        match base {
            Value::Record(meta, text_) => {
                let info = meta.info.clone();
                match resolve(&info, name)? {
                    Slot::Computed(_) => Err(Raise::new("field.computed", format!("{} is computed: it is the answer of a formula, so it can be read and never assigned", name))),
                    Slot::Id => Err(Raise::new("record.id_readonly", "the id of a record is read-only: `write record to 'ID'` makes a record with another id")),
                    Slot::Field(i) => {
                        let sh = info.shape(i);
                        let stored = if sh.list {
                            self.list_text(v, name)?
                        } else {
                            match v {
                                Value::Tag(TagKind::Json, _) => return Err(Raise::new("value.wrong_kind", format!("{} holds one value, not a list or a collection", info.fields[i].name))),
                                other => sv(other)?.to_string(),
                            }
                        };
                        let t = text::darray::replace(text_, i as i64 + 1, 0, 0, &stored).map_err(Raise::text)?;
                        Ok(Value::Record(meta.clone(), t))
                    }
                    Slot::Group(g) => {
                        let ms = members(&info, &g);
                        let rows = match v {
                            Value::Tag(TagKind::Json, s) => json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?,
                            _ => return Err(Raise::new("value.wrong_kind", format!("{} is a group: it takes a list of rows", g))),
                        };
                        let Json::Arr(rows) = rows else { return Err(Raise::new("value.wrong_kind", format!("{} is a group: it takes a list of rows", g))) };
                        let mut cols: Vec<Vec<String>> = vec![Vec::new(); ms.len()];
                        for r in &rows {
                            let Json::Obj(kv) = r else { return Err(Raise::new("value.wrong_kind", format!("a row of {} is a collection of its columns", g))) };
                            for (k, _) in kv.iter() {
                                if !ms.iter().any(|i| info.fields[*i].name.eq_ignore_ascii_case(k)) {
                                    let hint = nearest(k, ms.iter().map(|i| info.fields[*i].name.as_str())).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
                                    return Err(Raise::new("field.unknown", format!("{} has no column {}{}", g, k, hint)));
                                }
                            }
                            for (c, i) in ms.iter().enumerate() {
                                let cell = kv.iter().find(|(k, _)| info.fields[*i].name.eq_ignore_ascii_case(k)).map(|(_, x)| json_text(x)).unwrap_or_default();
                                cols[c].push(cell);
                            }
                        }
                        let mut t = text_.clone();
                        for (c, i) in ms.iter().enumerate() {
                            let joined = if cols[c].iter().all(|x| x.is_empty()) && cols[c].len() <= 1 { cols[c].join("") } else { cols[c].join(&VM.to_string()) };
                            t = text::darray::replace(&t, *i as i64 + 1, 0, 0, &joined).map_err(Raise::text)?;
                        }
                        Ok(Value::Record(meta.clone(), t))
                    }
                }
            }
            Value::Unassigned => self.dot_set(&Value::Tag(TagKind::Json, "{}".into()), name, v),
            Value::Tag(TagKind::Json, s) => {
                let mut j = json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?;
                let val = self.json_value(v)?;
                match &mut j {
                    // a row of a group has the group's members and no others: one that is not there is an error, never a new key
                    Json::Obj(kv) if self.row_shape_of(kv).is_some() => match kv.iter().position(|(k, _)| k == name).or_else(|| kv.iter().position(|(k, _)| k.eq_ignore_ascii_case(name))) {
                        Some(i) => kv[i].1 = val,
                        None => return Err(row_no_member(name, kv)),
                    },
                    Json::Obj(kv) => match kv.iter().position(|(k, _)| k == name) {
                        Some(i) => kv[i].1 = val,
                        None => kv.push((name.to_string(), val)),
                    },
                    _ => return Err(wrong_kind(name, "a list")),
                }
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            }
            Value::Str(s) if s.is_empty() => self.dot_set(&Value::Tag(TagKind::Json, "{}".into()), name, v),
            _ => Err(wrong_kind(name, "a single value")),
        }
    }

    fn json_value(&self, v: &Value) -> R<Json> {
        self.to_json(v, 'a')
    }

    /// The stored text of a list field's new value (a list of values joined by the value mark).
    fn list_text(&self, v: &Value, name: &str) -> R<String> {
        match v {
            Value::Tag(TagKind::Json, s) => match json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))? {
                Json::Arr(items) => Ok(items.iter().map(json_text).collect::<Vec<_>>().join(&VM.to_string())),
                _ => Err(Raise::new("value.wrong_kind", format!("{} is a list: it takes a list", name))),
            },
            Value::Str(s) if s.is_empty() => Ok(String::new()),
            _ => Err(Raise::new("value.wrong_kind", format!("{} is a list: it takes a list ([...], not one value)", name))),
        }
    }

    /// `record.group[i]`: one row of a record's group, read without building the others - so a pass over a group by index costs the row
    /// read (a few scans of the stored text), not a rebuild and a parse of the whole group each time.  Anything else (a ref, a
    /// collection, a group with row formulas) is the two steps: `dot_get`, then `idx_get`.
    pub(crate) fn dot_idx(&mut self, base: &Value, name: &str, i: &Value) -> R<Value> {
        if let Value::Record(meta, text_) = base {
            let info = &meta.info;
            if let Ok(Slot::Group(g)) = resolve(info, name) {
                if !info.computed.iter().any(|(_, cg, _)| cg.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&g))) {
                    let pos = self.to_i(i)?;
                    let ms = members(info, &g);
                    let texts: Vec<String> = ms.iter().map(|m| if info.is_encrypted(*m) { info.masked_member(text_, *m) } else { field_text(text_, *m).to_string() }).collect();
                    let count = |t: &str| if t.is_empty() { 0 } else { t.bytes().filter(|b| *b == VM as u8).count() + 1 };
                    let n = texts.iter().map(|t| count(t)).max().unwrap_or(0);
                    if pos < 1 || pos as usize > n {
                        return Err(Raise::new("collection.no_element", format!("there is no element {} in the list (it has {}; positions start at 1)", pos, n)));
                    }
                    let r = pos as usize - 1;
                    let cells: Vec<String> = texts.iter().map(|t| if t.is_empty() { String::new() } else { t.split(VM).nth(r).unwrap_or("").to_string() }).collect();
                    let shape: Vec<(String, Option<String>)> = ms.iter().map(|m| (info.fields[*m].name.clone(), info.shape(*m).refto)).collect();
                    if !self.row_shapes.contains(&shape) {
                        self.row_shapes.push(shape);
                    }
                    let kv: Vec<(String, Json)> = ms.iter().zip(&cells).map(|(m, c)| (info.fields[*m].name.clone(), Json::Str(c.clone()))).collect();
                    let row = Value::Tag(TagKind::Json, Json::Obj(kv).to_text());
                    let notes = row_notes_of(info, &ms, text_, &|j| cells[j].clone());
                    if notes.is_empty() {
                        return Ok(row);
                    }
                    return Ok(Value::Noted(Arc::new(Notes { one: true, col: false, rows: vec![notes], ..Default::default() }), Box::new(row)));
                }
            }
        }
        let v = self.dot_get(base, name)?;
        self.idx_get(&v, i)
    }

    /// `x[i]`: the element at a position of a list or of a group's rows (positions start at 1).
    pub(crate) fn idx_get(&mut self, base: &Value, i: &Value) -> R<Value> {
        let pos = self.to_i(i)?;
        // a group read with its notes: the row at a position keeps the notes of its own row
        let (base, notes) = match base {
            Value::Noted(n, inner) if !n.one => (&**inner, Some(n.clone())),
            Value::Noted(_, inner) => (&**inner, None),
            other => (other, None),
        };
        match base {
            Value::Tag(TagKind::Json, s) => {
                let j = json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?;
                match j {
                    Json::Arr(mut v) => {
                        if pos < 1 || pos as usize > v.len() {
                            return Err(Raise::new("collection.no_element", format!("there is no element {} in the list (it has {}; positions start at 1)", pos, v.len())));
                        }
                        let one = crate::enhance::from_json(&v.swap_remove(pos as usize - 1));
                        Ok(match &notes {
                            Some(n) => self.element_of(n, pos as usize - 1, one),
                            None => one,
                        })
                    }
                    _ => Err(Raise::new("value.wrong_kind", "[n] takes a position in a list; a collection is read by its names: c.name")),
                }
            }
            Value::Unassigned => Err(Raise::unassigned("")),
            _ => Err(Raise::new("value.wrong_kind", "[n] takes a position in a list or in a group's rows: this value is not one")),
        }
    }

    /// `x[i] = v`.
    /// `list[i] = v` where the list may be a group read from a record (it then carries its notes): the other rows keep their own row's
    /// currency; the row put in is a new plain row (clarification 23), so its note is blank.
    pub(crate) fn idx_set_row(&mut self, base: &Value, i: &Value, v: &Value) -> R<Value> {
        let (gn, inner) = match base {
            Value::Noted(n, inner) if !n.one && !n.col => (Some(n.clone()), &**inner),
            Value::Noted(_, inner) => (None, &**inner),
            other => (None, other),
        };
        let pos = self.to_i(i)?;
        let r = self.idx_set(inner, i, &v.clone().strip())?;
        Ok(match gn {
            Some(n) if pos >= 1 => {
                let mut n = (*n).clone();
                let at = pos as usize - 1;
                if n.rows.len() <= at {
                    n.rows.resize(at + 1, Vec::new());
                }
                n.rows[at] = Vec::new();
                Value::Noted(Arc::new(n), Box::new(r))
            }
            _ => r,
        })
    }

    pub(crate) fn idx_set(&mut self, base: &Value, i: &Value, v: &Value) -> R<Value> {
        let pos = self.to_i(i)?;
        // (a list that came back as its JSON text - a value read out of a collection - is still a list)
        let as_list: Option<Value> = match base {
            Value::Str(s) if s.starts_with('[') && matches!(json::parse(s), Ok(Json::Arr(_))) => Some(Value::Tag(TagKind::Json, s.clone())),
            _ => None,
        };
        let base = as_list.as_ref().unwrap_or(base);
        match base {
            Value::Tag(TagKind::Json, s) => {
                let mut j = json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?;
                let val = self.json_value(v)?;
                match &mut j {
                    Json::Arr(items) => {
                        if pos < 1 || pos as usize > items.len() + 1 {
                            return Err(Raise::new("collection.no_element", format!("there is no position {} in the list (it has {}; positions start at 1)", pos, items.len())));
                        }
                        if pos as usize == items.len() + 1 {
                            items.push(val);
                        } else {
                            items[pos as usize - 1] = val;
                        }
                    }
                    _ => return Err(Raise::new("value.wrong_kind", "[n] takes a position in a list")),
                }
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            }
            _ => Err(Raise::new("value.wrong_kind", "[n] takes a position in a list or in a group's rows: this value is not one")),
        }
    }

    /// `remove list[i]`: the list without that element.
    pub(crate) fn idx_remove(&mut self, base: &Value, i: &Value) -> R<Value> {
        let pos = self.to_i(i)?;
        match base {
            Value::Tag(TagKind::Json, s) => {
                let mut j = json::parse(s).map_err(|e| Raise::new("sys.json.invalid", format!("not valid JSON: {}", e)))?;
                match &mut j {
                    Json::Arr(items) => {
                        if pos < 1 || pos as usize > items.len() {
                            return Err(Raise::new("collection.no_element", format!("there is no element {} to remove (the list has {}; positions start at 1)", pos, items.len())));
                        }
                        items.remove(pos as usize - 1);
                    }
                    _ => return Err(Raise::new("value.wrong_kind", "remove takes a position in a list")),
                }
                Ok(Value::Tag(TagKind::Json, j.to_text()))
            }
            _ => Err(Raise::new("value.wrong_kind", "remove takes a position in a list or in a group's rows: this value is not one")),
        }
    }

    /// (DF-8, V2) Before a statement or function that uses a file view: when the catalog's generation moved since the views were
    /// taken (a change was made - an administrator encrypted a field, a file was dropped), every cached view is dropped and each file is
    /// looked up again at its next use.  `row_shapes` stays (values already held depend on it).  A run with no database, or with no
    /// change, makes no catalog read.
    pub(crate) fn sync_views(&mut self) {
        let Some(d) = self.db.as_ref() else { return };
        let g = d.catalog.generation();
        if g != self.view_gen {
            self.file_infos.clear();
            self.view_gen = g;
        }
    }

    /// (DF-15 P2) True when the catalog changed since the run's views were taken: a value read in between was read through a view that
    /// may be too old (never shown - the read is done again).
    pub(crate) fn view_moved(&self) -> bool {
        self.db.as_ref().is_some_and(|d| d.catalog.generation() != self.view_gen)
    }

    /// (DF-15 P2) A read the catalog overtook three times running.
    pub(crate) fn view_conflict(file: &str, id: &str) -> Raise {
        Raise::new("record.conflict", format!("the catalog changed while {} {} was being read: read it again", file, id))
    }

    /// (V2a) A view looked up again must describe the file it was taken of: a file dropped and made again under the name has another id.
    fn same_file(old: &FileInfo, new: &FileInfo) -> R<()> {
        // (clarification 14) the same file only when both ids are present and equal, or both empty (a file older than the key stage)
        if old.file_id != new.file_id {
            return Err(Raise::new("file.unknown", format!("the file {} is not the file this value was taken of: it was dropped, or made again under the name", old.name)));
        }
        Ok(())
    }

    /// (V1, V2a) The view `info`, taken at generation `gen`, as it is now: the same when the catalog has not moved, else the file looked
    /// up again (`file.unknown` when it is gone or is another file).
    #[cfg(feature = "store")]
    pub(crate) fn fresh_info(&mut self, info: &Arc<FileInfo>, gen: u64) -> R<Arc<FileInfo>> {
        self.sync_views();
        if gen == self.view_gen {
            return Ok(info.clone());
        }
        let (new, _) = self.file_named(&info.name)?;
        Vm::same_file(info, &new)?;
        Ok(new)
    }

    /// (V1, V2a) An open file (a `FileVar`) as it is now: itself when the catalog has not moved since it was taken, else the file looked
    /// up again by its name.
    pub(crate) fn fresh_file_var(&mut self, f: &Arc<FileVar>) -> R<Arc<FileVar>> {
        // df50 (S9): a file value handed to a `safe function` is not one it may use (it reads nothing but its arguments' VALUES)
        self.guard_safe(&format!("the file {}", f.name.to_uppercase()))?;
        self.sync_views();
        let Some(info) = &f.info else { return Ok(f.clone()) };
        if f.gen == self.view_gen {
            return Ok(f.clone());
        }
        let (base, group) = match f.name.split_once('.') {
            Some((b, g)) => (b.to_string(), Some(g.to_string())),
            None => (f.name.clone(), None),
        };
        let (new, fv) = self.file_named(&base)?;
        Vm::same_file(info, &new)?;
        match group {
            None => Ok(Arc::new(fv)),
            Some(g) => {
                let gi = group_info(&new, &g);
                Ok(Arc::new(FileVar { name: gi.name.clone(), ks: gi.keyspace, info: Some(gi), gen: self.view_gen }))
            }
        }
    }

    /// The description of a file by catalog name (ignoring case), cached for the run.
    pub(crate) fn file_named(&mut self, name: &str) -> R<(Arc<FileInfo>, FileVar)> {
        // df50 (S9): a file handle made from a name (`catalog{...}`, a ref followed, a record read) stops a `safe function`
        self.guard_safe(&format!("the file {}", name.to_uppercase()))?;
        // (V2) the generation first, then the view: a view can be tagged too old, never too new
        self.sync_views();
        let key = name.to_ascii_lowercase();
        if let Some(i) = self.file_infos.get(&key) {
            let fv = FileVar { name: i.name.clone(), ks: i.keyspace, info: Some((**i).clone()), gen: self.view_gen };
            return Ok((i.clone(), fv));
        }
        let d = self.db.as_ref().ok_or_else(no_db)?;
        match d.catalog.file(name) {
            Some(info) => {
                let a = Arc::new(info);
                self.file_infos.insert(key, a.clone());
                let fv = FileVar { name: a.name.clone(), ks: a.keyspace, info: Some((*a).clone()), gen: self.view_gen };
                Ok((a, fv))
            }
            None => {
                let all = d.catalog.names();
                let hint = nearest(name, all.iter().map(|s| s.as_str())).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
                Err(Raise::new("file.unknown", format!("the catalog has no file {}{}", name, hint)))
            }
        }
    }

    // ---------------------------------------------------------------- names computed while running (names stage 5)

    /// A computed name: the value must be a name (letters, digits and `_`), else `name.invalid`.
    pub(crate) fn member_name(&self, v: &Value, what: &str) -> R<String> {
        let s = match v {
            Value::Unassigned => return Err(Raise::new("name.invalid", format!("{} is named by an unassigned value: a name is letters, digits and _ only", what))),
            Value::Str(_) | Value::Tag(..) => sv(v)?.to_string(),
            _ => return Err(Raise::new("name.invalid", format!("{} is named by a value that is not text: a name is letters, digits and _ only", what))),
        };
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(Raise::new("name.invalid", format!("{:?} cannot name {}: a name is letters, digits and _ only (one word, no dot or space)", crate::error::clip(&s), what)));
        }
        Ok(s)
    }

    /// The grants in force must let the run read `info` (a narrowing grant refuses a file outside it).
    /// `need` and `id` are the statement's own access and record (`catalog{}` names none: read, no id): a refusal is raised AT ONCE
    /// and audited once - a file refused for being encrypted under the statement's access, a grant gap as the lookup's `read.refused`
    /// (clarifications 10, 11, 12).
    fn grant_to_open(&self, info: &FileInfo, need: crate::Need, id: &str) -> R<()> {
        let Some(a) = self.access_now() else { return Ok(()) };
        let Err(why) = a.allow(&info.name, crate::Need::Read) else { return Ok(()) };
        // a file with encrypted fields is refused for that, whatever the program's `try`: the fatal form, never an `ok` run (clarification 21)
        if info.has_encrypted() {
            a.refused(&info.name, need, id, "sys.permission.denied");
            return Err(Raise::fatal("sys.permission.denied", format!("File {}: {}", info.name, why)));
        }
        // the statement's own access where the lookup knows the statement (an old-form write); `catalog{}` and `$catalog.name` ask to read
        a.refused(&info.name, need, id, "permission.denied");
        let mut r = Raise::new("permission.denied", format!("catalog{{...}} may not open {}: {} (reason: grant)", info.name, why));
        r.data = "{\"reason\":\"grant\"}".to_string();
        Err(r)
    }

    /// `catalog{name}`: the file the value names (a name; the catalog's spelling is used from here on).
    fn catalog_file(&mut self, v: &Value, need: crate::Need, id: &str) -> R<(Arc<FileInfo>, FileVar)> {
        let name = match v {
            Value::File(f) if !f.name.contains('.') => f.name.clone(),
            // an internal file (`$savedlists`) keeps its `$`: `open '$savedlists'` of an old program is `catalog{'$savedlists'}` now
            Value::Str(t) if t.strip_prefix('$').is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) => t.clone(),
            other => self.member_name(other, "a file")?,
        };
        let (info, fv) = self.file_named(&name)?;
        // (V2a) a file value kept from before the catalog changed names the file it was taken of: a file made again under the name is
        // another file
        if let Value::File(old) = v {
            if let Some(oi) = &old.info {
                Vm::same_file(oi, &info)?;
            }
        }
        self.grant_to_open(&info, need, id)?;
        Ok((info, fv))
    }

    /// `x{name}` on a record, a ref or a file: the member whose name the value holds, matched ignoring case.
    pub(crate) fn named_member(&mut self, base: &Value, key: &Value) -> R<Value> {
        match base {
            Value::File(fv) => {
                let name = self.member_name(key, "a group")?;
                let Some(info) = fv.info.as_ref() else { return Err(Raise::new("field.unknown", format!("{} has no described fields", fv.name))) };
                if fv.name.contains('.') {
                    return Err(Raise::new("value.wrong_kind", format!("{} is a group: its members are listed by `..fields`", fv.name)));
                }
                for i in 0..info.fields.len() {
                    if let Some(g) = info.shape(i).group {
                        if g.eq_ignore_ascii_case(&name) {
                            let gi = group_info(info, &g);
                            return Ok(Value::File(Arc::new(FileVar { name: gi.name.clone(), ks: gi.keyspace, info: Some(gi), gen: fv.gen })));
                        }
                    }
                }
                if let Some(f) = info.fields.iter().find(|f| f.name.eq_ignore_ascii_case(&name)) {
                    return Err(Raise::new("value.wrong_kind", format!("{} is a field of {}, not a group: only a group has members", f.name, info.name)));
                }
                let groups: Vec<String> = (0..info.fields.len()).filter_map(|i| info.shape(i).group).collect();
                let hint = nearest(&name, groups.iter().map(|s| s.as_str())).map(|n| format!(" (did you mean {}?)", n)).unwrap_or_default();
                Err(Raise::new("field.unknown", format!("{} has no group {}{}", info.name, name, hint)).with_field(&name))
            }
            other => {
                let name = self.member_name(key, "a field")?;
                self.dot_get(other, &name)
            }
        }
    }

    /// `x..fields`: the names of the file's own fields and groups in catalog order (a group once); of a group, its members.
    fn fields_of(&mut self, v: &Value) -> R<Value> {
        // a file value taken before the catalog changed lists the fields it has now (V1, V2a)
        let fresh: Option<Arc<FileVar>> = match v {
            Value::File(f) => Some(self.fresh_file_var(f)?),
            _ => None,
        };
        let (info, group_of): (&FileInfo, bool) = match (v, fresh.as_ref()) {
            (Value::File(_), Some(f)) => match f.info.as_ref() {
                Some(i) => (i, f.name.contains('.')),
                None => return Err(Raise::new("field.unknown", format!("{} has no described fields", f.name))),
            },
            (Value::Record(m, _), _) => (&m.info, false),
            (Value::Unassigned, _) => return Err(Raise::unassigned("")),
            (_, _) => return Err(Raise::new("value.wrong_kind", "`..fields` lists the fields of a file (catalog{name}) or of a record: this value is neither")),
        };
        self.fields_listing(info, group_of)
    }

    fn fields_listing(&self, info: &FileInfo, group_of: bool) -> R<Value> {
        let mut out: Vec<Json> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for i in 0..info.fields.len() {
            match info.shape(i).group {
                Some(g) if !group_of => {
                    if !seen.contains(&g) {
                        seen.push(g.clone());
                        out.push(Json::Str(g));
                    }
                }
                _ => out.push(Json::Str(info.fields[i].name.clone())),
            }
        }
        Ok(Value::Tag(TagKind::Json, Json::Arr(out).to_text()))
    }

    pub(crate) fn func_records(&mut self, name: &str, a: &[Value]) -> Option<R<Value>> {
        let r = match name {
            // `catalog{name}` as a value, and as the file of `read` / `for each` (the name checked, the file known, the grant allowing it)
            "$catalog.file" => self.catalog_file(&a[0], crate::Need::Read, "").map(|(_, fv)| Value::File(Arc::new(fv))),
            "$catalog.name" => self.catalog_file(&a[0], crate::Need::Read, "").map(|(info, _)| Value::Str(info.name.clone())),
            // the file operand of an old-form `write x to f, id`: the id was compiled before it and is the top of the stack now, so a
            // refusal of the lookup is raised at once and audited with the id and the write (clarification 12)
            "$catalog.name.w" => {
                let id = match self.fr().stack.last() {
                    Some(v) => sv(v).map(|s| s.to_string()).unwrap_or_default(),
                    None => String::new(),
                };
                self.catalog_file(&a[0], crate::Need::Write, &id).map(|(info, _)| Value::Str(info.name.clone()))
            }
            "fields" => self.fields_of(&a[0]),
            // a `{...}` of a sentence in `execute $'...'`: a name (the file one is looked up and allowed), never code
            "$sentence.name" => (|| -> R<Value> {
                if sv(&a[1])? == "file" {
                    let (info, _) = self.catalog_file(&a[0], crate::Need::Read, "")?;
                    return Ok(Value::Str(info.name.clone()));
                }
                Ok(Value::Str(self.member_name(&a[0], "a name in the sentence")?))
            })(),
            // `form{'qty_' : i}`: a control of the form the program runs in (a name checked when it runs)
            "$form.control" => self.member_name(&a[0], "a form control").and_then(|n| {
                Err(Raise::new("form.unavailable", format!("form{{{:?}}} reaches a control of the form the program runs in, and this run is not in a form", n)))
            }),
            "$dot" => match sv(&a[1]) {
                Ok(n) => {
                    let n = n.to_string();
                    self.dot_get(&a[0], &n)
                }
                Err(e) => Err(e),
            },
            "$dot.w" => match sv(&a[1]) {
                Ok(n) => {
                    let n = n.to_string();
                    self.dot_get_where(&a[0], &n)
                }
                Err(e) => Err(e),
            },
            "$dot.set" => match sv(&a[1]) {
                Ok(n) => {
                    let n = n.to_string();
                    self.dot_set(&a[0], &n, &a[2])
                }
                Err(e) => Err(e),
            },
            // `read(x, id)` with a first argument that is not a file named in the program: the file is named, never held by a variable
            "read" | "read_or_new" | "new" => Err(Raise::new(
                "value.wrong_kind",
                format!("{}(...) takes a file of the catalog as its first argument: write {}(orders{}), or {}(catalog{{name}}{}) for a file whose name a variable holds", name, name, if name == "new" { "" } else { ", id" }, name, if name == "new" { "" } else { ", id" }),
            )),
            // names stage 2: date arithmetic by name
            "add_days" => self.func("date.add", vec![a[0].clone(), a[1].clone()]),
            "days_between" => self.func("date.diff", vec![a[0].clone(), a[1].clone()]),
            "$idx" => self.idx_get(&a[0], &a[1]),
            "$dot.idx" => match sv(&a[1]) {
                Ok(n) => {
                    let n = n.to_string();
                    self.dot_idx(&a[0], &n, &a[2])
                }
                Err(e) => Err(e),
            },
            "$idx.set" => self.idx_set_row(&a[0], &a[1], &a[2]),
            "$idx.remove" => self.idx_remove(&a[0], &a[1]),
            _ => return self.func_b2a(name, a),
        };
        Some(r)
    }
}

#[cfg(all(test, feature = "store"))]
mod same_file_tests {
    use super::*;

    fn info(id: &str) -> FileInfo {
        FileInfo { name: "orders".into(), keyspace: 1, fields: Vec::new(), shapes: Vec::new(), computed: Vec::new(), folds: Vec::new(), money: Vec::new(), encrypted: Vec::new(), file_id: id.into() }
    }

    /// Clarification 14: an empty file id on exactly ONE side is another file; both empty (older than the key stage) or equal is the same.
    #[test]
    fn an_empty_file_id_on_exactly_one_side_is_another_file() {
        assert!(Vm::same_file(&info("a1"), &info("a1")).is_ok());
        assert!(Vm::same_file(&info(""), &info("")).is_ok());
        for (old, new) in [("", "a1"), ("a1", ""), ("a1", "b2")] {
            let e = Vm::same_file(&info(old), &info(new)).unwrap_err();
            assert_eq!(e.code, "file.unknown", "{:?} then {:?}", old, new);
        }
    }
}
