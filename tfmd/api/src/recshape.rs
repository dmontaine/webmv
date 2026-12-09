// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The one record shape of a file's records (interface step V1, CONTRACT section 4).
//!
//! A stored record is positional bytes; the catalog says what each position is.  `Lens` turns the stored bytes into
//! `{"id", "etag", "fields": {NAME: text | [text] | [{group row}]}, "masked": [names], "invalid": {NAME: original}}` for the
//! person who asks (encrypted fields in clear for those who may decrypt them, masked for the rest), and a JSON `fields`
//! object - full or partial - back into the bytes to store (names checked against the catalog, values against the field's
//! type).  `?view=raw` is the positional form for a file with no described fields.  The ETag is ONE kind: the keyed ETag of
//! what the caller sees (an HMAC with the database's key over the shown record).

use crate::dbs::{DbHandle, FileInfo, MASK};
use crate::err::{ApiError, ApiResult};
use auth::jx;
use auth::Principal;
use catalog::{rec, FieldDef, FieldType, FileDef, Shape, State, Validity};
use record::{FIELD_MARK, SUBVALUE_MARK, VALUE_MARK};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use text::json::Json;

/// What a masked value shows.
pub(crate) const MASKED: &str = "***";

// ---- the keyed ETag ------------------------------------------------------------------------------

/// The keyed ETag of what a caller sees: an HMAC with the database's key over the scope (a file, or a form of an app), the
/// record's id and the shown record.  The same function serves the file routes, the app routes and MCP, so there is one kind.
pub(crate) fn record_etag(dbh: &DbHandle, scope: &str, id: &[u8], shown: &str) -> String {
    let key = dbh.db.crypt().bound_key("apps-etag");
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let mut data = format!("tfmd app etag v1\0{}\0{}\0", dbh.name, scope).into_bytes();
    data.extend_from_slice(id);
    data.push(0);
    data.extend_from_slice(shown.as_bytes());
    format!("\"{}\"", crypto::to_hex(&crypto::keyed_hash(&key, &data)[..16]))
}

/// A keyed tag of a stored record as `present` shows it to `p` (encrypted fields in clear for one who may decrypt them, masked for
/// the rest), over its STORED fields only: a virtual computed field is not evaluated.  Same key and file scope as the record ETag,
/// a distinct label.  Only bulk compares it (a plan, its run and its undo); it moves when what the caller can see moves.  A record
/// that is not there has the empty tag.  A value of a retired key generation is not noted (the read that ends a request as
/// `key.generation_retired` is the record GET's, not a bulk run's).
pub(crate) fn view_tag(dbh: &DbHandle, p: &Principal, file: &FileInfo, id: &[u8], stored: Option<&[u8]>) -> String {
    let Some(stored) = stored else { return String::new() };
    let earlier = record::enc::take_retired();
    let (shown, _, _) = dbh.present(p, file, id, stored);
    let _ = record::enc::take_retired();
    if let Some(g) = earlier {
        record::enc::note_retired(g);
    }
    let key = dbh.db.crypt().bound_key("apps-etag");
    let mut data = format!("tfmd bulk view v1\0{}\0{}\0", dbh.name, file.name).into_bytes();
    data.extend_from_slice(id);
    data.push(0);
    data.extend_from_slice(&shown);
    format!("\"{}\"", crypto::to_hex(&crypto::keyed_hash(&key, &data)[..16]))
}

// ---- names and positions -------------------------------------------------------------------------

/// The names of the encrypted fields of a file: the catalog's name where the position is described, else the positional
/// name `F<n>` (the name an undescribed field answers to).
pub(crate) fn encrypted_names(dbh: &DbHandle, file: &FileInfo) -> Vec<String> {
    let st = dbh.catalog.state();
    let def = st.files.get(&file.name).and_then(|m| m.def.as_ref());
    file.encrypted.iter().map(|&pos| def.and_then(|d| d.field_at(pos)).map_or_else(|| format!("F{}", pos), |f| f.name.clone())).collect()
}

/// The name of the field at `pos` of a file (the positional name `F<n>` when it is not described).
pub(crate) fn name_at(dbh: &DbHandle, file: &str, pos: u32) -> String {
    let st = dbh.catalog.state();
    st.files.get(file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_at(pos)).map_or_else(|| format!("F{}", pos), |f| f.name.clone())
}

/// The position of a field named `name` (a described field's name or an undescribed one's `F<n>`).
pub(crate) fn pos_of(dbh: &DbHandle, file: &str, name: &str) -> Option<u32> {
    let st = dbh.catalog.state();
    if let Some(f) = st.files.get(file).and_then(|m| m.def.as_ref()).and_then(|d| d.field(name)) {
        return if f.pos > 0 { Some(f.pos) } else { None };
    }
    match catalog::model::positional(name) {
        Some((f, None, None)) => Some(f),
        _ => None,
    }
}

// ---- values --------------------------------------------------------------------------------------

/// A stored value as it is shown: dates, times and datetimes ISO, numbers canonical (at the field's scale when it has one).
fn display(ty: &FieldType, s: &str) -> String {
    match ty {
        FieldType::Number(Some(sc)) => catalog::rules::with_scale(s, *sc).unwrap_or_else(|| s.to_string()),
        FieldType::Number(None) | FieldType::Integer => catalog::value::Num::parse(s).map(|n| n.canonical()).unwrap_or_else(|| s.to_string()),
        t if t.is_temporal() => catalog::value::to_iso(t, s).unwrap_or_else(|| s.to_string()),
        _ => s.to_string(),
    }
}

/// The text to store for a value a caller sent, checked against the field's type; `Err` holds nothing a person needs beyond
/// "it does not fit".
pub(crate) fn store_value(f: &FieldDef, encrypted: bool, s: &str) -> Result<String, ()> {
    if s.is_empty() {
        return Ok(String::new());
    }
    if encrypted && s == MASKED {
        return Ok(s.to_string());
    }
    match &f.ty {
        FieldType::Boolean => match s.to_ascii_lowercase().as_str() {
            "1" | "true" => Ok("1".into()),
            "0" | "false" => Ok("0".into()),
            _ => Err(()),
        },
        FieldType::Number(Some(sc)) => catalog::rules::with_scale(s, *sc).ok_or(()),
        t if t.is_temporal() => match catalog::value::from_iso(t, s) {
            Some(d) => Ok(d),
            None if t.validity(s) == Validity::Invalid => Err(()),
            None => Ok(s.to_string()),
        },
        t => {
            if t.validity(s) == Validity::Invalid {
                Err(())
            } else {
                Ok(s.to_string())
            }
        }
    }
}

/// The text of a JSON scalar a caller sent as a value: a text, a number or a boolean (a number or boolean in a text field is
/// stored as its text); null is the empty value.
fn scalar_text(f: &FieldDef, j: &Json) -> Result<String, ()> {
    let t = match j {
        Json::Str(s) => s.clone(),
        Json::Num(n) => n.clone(),
        Json::Bool(b) if f.ty == FieldType::Boolean => (if *b { "1" } else { "0" }).to_string(),
        Json::Bool(b) => (if *b { "true" } else { "false" }).to_string(),
        Json::Null => String::new(),
        _ => return Err(()),
    };
    if t.bytes().any(|b| matches!(b, FIELD_MARK | VALUE_MARK | SUBVALUE_MARK) || b == 0) {
        return Err(());
    }
    Ok(t)
}

fn bad_value(f: &FieldDef, group: Option<&str>) -> ApiError {
    let mut e = ApiError::new(422, "field.invalid", "The value does not fit the type of the field. Send a value of that type.").with("field", jx::s(&f.name)).with("expected", jx::s(&f.ty.name()));
    if let Some(g) = group {
        e = e.with("group", jx::s(g));
    }
    e
}

fn bad_shape(name: &str, detail: &str) -> ApiError {
    ApiError::new(422, "field.invalid", detail).with("field", jx::s(name))
}

fn computed_error(f: &FieldDef) -> ApiError {
    ApiError::new(422, "field.computed", "A computed field is never written. Leave it out.").with("field", jx::s(&f.name))
}

fn split(data: &[u8]) -> Vec<Vec<u8>> {
    if data.is_empty() {
        return Vec::new();
    }
    data.split(|&b| b == FIELD_MARK).map(|x| x.to_vec()).collect()
}

fn set_col(cols: &mut Vec<Vec<u8>>, pos: u32, bytes: Vec<u8>) {
    let i = pos as usize - 1;
    if cols.len() <= i {
        cols.resize(i + 1, Vec::new());
    }
    cols[i] = bytes;
}

fn col_of(cols: &[Vec<u8>], pos: u32) -> &[u8] {
    if pos == 0 {
        return &[];
    }
    cols.get(pos as usize - 1).map_or(&[][..], |v| v.as_slice())
}

// ---- the record as shown --------------------------------------------------------------------------

/// One record as a caller sees it.
pub(crate) struct Shown {
    #[allow(dead_code)]
    pub id: String,
    pub etag: String,
    /// The whole record: `id`, `etag`, `fields`, `masked` (and `invalid` in the described view).
    pub json: Json,
    /// The positions shown in clear that are encrypted (what a sensitive file's audit entry names).
    pub clear: Vec<u32>,
}

impl Shown {
    pub fn to_text(&self) -> String {
        self.json.to_text()
    }
}

/// The catalog and the caller, for the records of one file.
pub(crate) struct Lens<'a> {
    pub dbh: &'a DbHandle,
    pub p: &'a Principal,
    pub file: &'a FileInfo,
    st: Arc<State>,
    /// The door the request came through: what the lens asks `decide` at.
    pub door: auth::authz::Door,
}

struct Body {
    fields: Vec<(String, Json)>,
    masked: Vec<String>,
    invalid: Vec<(String, Vec<String>, bool)>,
    /// A computed field stopped at a limit (or the server was busy): the read is refused, never shown with the field shortened to nothing.
    refused: Option<String>,
}

/// The refusal of a read whose computed field passed a limit (names row 80) or found the server busy.
fn refused_read(why: &str) -> ApiError {
    if let Some(busy) = why.strip_prefix("server.busy: ") {
        return ApiError::new(503, "server.busy", busy.to_string()).header("Retry-After", &crate::heavy::retry_after().to_string());
    }
    ApiError::new(422, "query.limit", format!("A computed field of this record passed a limit, and the answer is never shortened: {}.", why.trim_end_matches('.')))
}

impl<'a> Lens<'a> {
    /// The lens of a request's file: the catalog as it stands now.
    pub fn of(ctx: &'a crate::Ctx) -> ApiResult<Lens<'a>> {
        let dbh: &'a DbHandle = ctx.dbh()?;
        Lens::new(dbh, ctx.principal()?, ctx.file()?, ctx.door())
    }

    pub fn new(dbh: &'a DbHandle, p: &'a Principal, file: &'a FileInfo, door: auth::authz::Door) -> ApiResult<Lens<'a>> {
        Ok(Lens { dbh, p, file, st: dbh.catalog_state()?, door })
    }

    /// A lens over a catalog state read before (a stream shows many records of one state).
    pub fn with_state(dbh: &'a DbHandle, p: &'a Principal, file: &'a FileInfo, st: Arc<State>, door: auth::authz::Door) -> Lens<'a> {
        Lens { dbh, p, file, st, door }
    }

    fn def(&self) -> Option<&FileDef> {
        self.st.files.get(&self.file.name).and_then(|m| m.def.as_ref())
    }

    /// True when the file has described fields (its records have the named shape).
    pub fn described(&self) -> bool {
        self.def().is_some_and(|d| !d.fields.is_empty())
    }

    /// The described fields: name and type, in position order (computed fields last).
    pub fn field_types(&self) -> Vec<(String, String)> {
        let Some(def) = self.def() else { return Vec::new() };
        let mut v: Vec<&catalog::FieldDef> = def.fields.iter().collect();
        v.sort_by_key(|f| (f.pos == 0, f.pos, f.id));
        v.iter().map(|f| (f.name.clone(), f.ty.name())).collect()
    }

    /// Ok when `name` is a field of the file; else the 422 `field.unknown` with its did-you-mean.
    pub fn check_field_name(&self, name: &str) -> ApiResult<()> {
        let names: Vec<String> = self.field_types().into_iter().map(|(n, _)| n).collect();
        if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            Ok(())
        } else {
            Err(self.unknown(name, &names))
        }
    }

    /// The error for the default view of an undescribed file.
    pub fn undescribed(&self) -> ApiError {
        ApiError::new(409, "file.undescribed", "This file has no described fields. Describe them first, or ask for the raw view with ?view=raw.").with("file", jx::s(&self.file.name))
    }

    /// Ok when records may be shown in the requested view (the named shape needs described fields).
    pub fn check_view(&self, raw: bool) -> ApiResult<()> {
        if !raw && !self.described() {
            return Err(self.undescribed());
        }
        Ok(())
    }

    /// The record in the view asked for (`raw` for the positional form).
    pub fn show(&self, id: &[u8], stored: &[u8], raw: bool) -> ApiResult<Shown> {
        self.show_inner(id, stored, raw, false)
    }

    /// The answer of a write that has committed: a computed field that stopped at a limit is shown `null` with the reason in
    /// `invalid`, never an error after the commit (names section 5, item 9).
    pub fn show_written(&self, id: &[u8], stored: &[u8], raw: bool) -> ApiResult<Shown> {
        self.show_inner(id, stored, raw || !self.described(), true)
    }

    fn show_inner(&self, id: &[u8], stored: &[u8], raw: bool, committed: bool) -> ApiResult<Shown> {
        self.check_view(raw)?;
        // a computed field whose formula reads, through a ref or a same-key member, a file the caller may not read is not theirs to see:
        // the whole answer is refused, with the reason a direct ref to that file gives
        if let Some(def) = self.def() {
            for f in def.fields.iter().filter(|f| f.computed.is_some()) {
                if let Some((target, step)) = catalog::computed::first_unreadable(&self.st, &self.file.name, f, &|n| crate::facts::may(self.door, self.p, auth::Right::Read, &self.dbh.name, n)) {
                    return Err(ApiError::denied("grant", format!("The computed field {} reads the file {} through {}, which you may not read. Ask an administrator for the read right on it.", f.name, target, step)).with("field", jx::s(&f.name)).with("file", jx::s(&target)));
                }
            }
        }
        let (data, masked_pos, clear) = self.dbh.present(self.p, self.file, id, stored);
        let id_text = String::from_utf8_lossy(id).into_owned();
        let (etag, json) = match self.def().filter(|d| !d.fields.is_empty()) {
            Some(def) => {
                let mut reading = Reading::new(&self.st, &self.file.name, def, id, &data, &masked_pos);
                reading.committed = committed;
                let body = reading.run();
                if let Some(why) = &body.refused {
                    return Err(refused_read(why));
                }
                let canon = Json::Obj(vec![("fields".into(), Json::Obj(body.fields.clone())), ("masked".into(), names(&body.masked)), ("invalid".into(), invalid_json(&body.invalid))]).to_text();
                let etag = record_etag(self.dbh, &self.file.name, id, &canon);
                if raw {
                    (etag.clone(), raw_json(id, &data, &masked_pos, &etag))
                } else {
                    let json = jx::obj(vec![("id", jx::s(&id_text)), ("etag", jx::s(&etag)), ("fields", Json::Obj(body.fields)), ("masked", names(&body.masked)), ("invalid", invalid_json(&body.invalid))]);
                    (etag, json)
                }
            }
            None => {
                let canon = raw_json(id, &data, &masked_pos, "").to_text();
                let etag = record_etag(self.dbh, &self.file.name, id, &canon);
                let json = raw_json(id, &data, &masked_pos, &etag);
                (etag, json)
            }
        };
        Ok(Shown { id: id_text, etag, json, clear })
    }

    /// As `show`, in the raw view when the file has no described fields (a conflict's current record, an event).
    pub fn show_auto(&self, id: &[u8], stored: &[u8], raw: bool) -> ApiResult<Shown> {
        self.show(id, stored, raw || !self.described())
    }

    /// The keyed ETag of the record as the caller sees it.
    pub fn etag_of(&self, id: &[u8], stored: &[u8]) -> ApiResult<String> {
        Ok(self.show_auto(id, stored, false)?.etag)
    }

    // ---- writing ----

    /// The positional bytes a raw-view body (`fields` as `[[["v"]], ...]`) holds.
    pub fn raw_incoming(&self, fields: &Json) -> ApiResult<Vec<u8>> {
        text::json::from_json_fields(&fields.to_text()).map(String::into_bytes).map_err(|e| ApiError::new(422, "record.not_canonical", format!("The fields are not in the positional form. Send a list of fields, each a list of values, each a list of subvalues ({}).", e)))
    }

    /// The bytes to hand to `prepare` for a write of the named `fields`.  `existing` is the stored record being changed (None
    /// for a new one).  With `replace` the fields not sent become empty (a field masked for this caller keeps its mask); without
    /// it they stay as they are.
    pub fn incoming(&self, id: &[u8], fields: &Json, existing: Option<&[u8]>, replace: bool) -> ApiResult<Vec<u8>> {
        let Some(def) = self.def().filter(|d| !d.fields.is_empty()) else { return Err(self.undescribed()) };
        let Json::Obj(members) = fields else {
            return Err(ApiError::new(422, "record.not_canonical", "The fields are an object of field names to values. Send them that way."));
        };
        let mut cols: Vec<Vec<u8>> = Vec::new();
        let mut masked_pos: Vec<u32> = Vec::new();
        if let Some(e) = existing {
            let (data, m, _) = self.dbh.present(self.p, self.file, id, e);
            cols = split(&data);
            let stored = split(e);
            for &pos in &m {
                // masked for this caller: what is stored stays (an empty field stays empty)
                let keep = if col_of(&stored, pos).is_empty() { Vec::new() } else { MASK.to_vec() };
                set_col(&mut cols, pos, keep);
            }
            masked_pos = m;
        }
        if replace {
            for f in def.fields.iter().filter(|f| f.pos > 0 && f.computed.as_ref().is_none_or(|c| c.stored)) {
                if !masked_pos.contains(&f.pos) {
                    set_col(&mut cols, f.pos, Vec::new());
                }
            }
        }
        let stored_cols = existing.map(split).unwrap_or_default();
        let top_names: Vec<String> = top_level_names(def);
        for (name, value) in members {
            if let Some(f) = def.field(name) {
                if f.computed.is_some() {
                    return Err(computed_error(f));
                }
                if f.group.as_deref().is_some_and(|g| def.groups.iter().any(|x| x.name == g)) {
                    // a group member is written inside its group, never at the top
                    return Err(self.unknown(name, &top_names));
                }
                let bytes = self.field_bytes(f, value, None)?;
                set_col(&mut cols, f.pos, bytes);
            } else if let Some(g) = def.groups.iter().find(|g| g.parent.is_none() && catalog::model::same_name(&g.name, name)) {
                self.write_group(def, &g.name, value, &mut cols)?;
            } else {
                return Err(self.unknown(name, &top_names));
            }
        }
        // an encrypted field whose every value is the mask is the mask itself (a list or a group member sent back as shown); a
        // mask for a field that holds nothing is an empty field when the caller may not read it
        for &pos in &self.file.encrypted {
            let c = col_of(&cols, pos).to_vec();
            if c.is_empty() {
                continue;
            }
            let all_mask = c.split(|&b| b == VALUE_MARK).all(|v| v.split(|&b| b == SUBVALUE_MARK).all(|s| s == MASK));
            if all_mask {
                let keep = if col_of(&stored_cols, pos).is_empty() && !self.dbh.may_decrypt(self.p, &self.file.name, pos) { Vec::new() } else { MASK.to_vec() };
                set_col(&mut cols, pos, keep);
            }
        }
        while cols.last().is_some_and(|c| c.is_empty()) {
            cols.pop();
        }
        Ok(cols.join(&FIELD_MARK))
    }

    fn unknown(&self, name: &str, names: &[String]) -> ApiError {
        let suggestions = query::error::nearest(name, names);
        ApiError::new(422, "field.unknown", "There is no such field in this file. The suggestions member names the closest fields.").with("field", jx::s(name)).with("suggestions", Json::Arr(suggestions.iter().map(|s| jx::s(s)).collect()))
    }

    fn is_encrypted(&self, f: &FieldDef) -> bool {
        f.pos > 0 && self.file.encrypted.contains(&f.pos)
    }

    /// The stored bytes of one field from its JSON, every value checked against the type.
    fn field_bytes(&self, f: &FieldDef, j: &Json, group: Option<&str>) -> ApiResult<Vec<u8>> {
        let enc = self.is_encrypted(f);
        let one = |x: &Json| -> ApiResult<String> { scalar_text(f, x).and_then(|t| store_value(f, enc, &t)).map_err(|_| bad_value(f, group)) };
        match f.shape {
            Shape::Single => {
                if matches!(j, Json::Arr(_) | Json::Obj(_)) {
                    return Err(bad_shape(&f.name, "This field holds one value. Send a text, not a list."));
                }
                Ok(one(j)?.into_bytes())
            }
            Shape::Multi => match j {
                Json::Null => Ok(Vec::new()),
                Json::Arr(a) => {
                    let mut parts = Vec::new();
                    for x in a {
                        parts.push(one(x)?);
                    }
                    Ok(parts.join(&(VALUE_MARK as char).to_string()).into_bytes())
                }
                _ => Err(bad_shape(&f.name, "This field holds a list. Send a JSON list of texts.")),
            },
            Shape::Multi2 => match j {
                Json::Null => Ok(Vec::new()),
                Json::Arr(a) => {
                    let mut vals = Vec::new();
                    for v in a {
                        let Json::Arr(sv) = v else { return Err(bad_shape(&f.name, "This field holds a list of lists. Send a JSON list of lists of texts.")) };
                        let mut subs = Vec::new();
                        for x in sv {
                            subs.push(one(x)?);
                        }
                        vals.push(subs.join(&(SUBVALUE_MARK as char).to_string()));
                    }
                    Ok(vals.join(&(VALUE_MARK as char).to_string()).into_bytes())
                }
                _ => Err(bad_shape(&f.name, "This field holds a list of lists. Send a JSON list of lists of texts.")),
            },
        }
    }

    /// A group is written whole: every member of every row (members not named in a row are empty).
    fn write_group(&self, def: &FileDef, g: &str, value: &Json, cols: &mut Vec<Vec<u8>>) -> ApiResult<()> {
        let mut out: BTreeMap<u32, Vec<Vec<String>>> = BTreeMap::new();
        self.collect_rows(def, g, value, None, g, &mut out)?;
        let mut all: Vec<&FieldDef> = Vec::new();
        collect_members(def, g, &mut all);
        for f in all {
            if f.pos == 0 || f.is_virtual() {
                continue;
            }
            let vals = out.remove(&f.pos).unwrap_or_default();
            let bytes = match f.shape {
                Shape::Single => vals.first().and_then(|v| v.first()).cloned().unwrap_or_default(),
                Shape::Multi => vals.iter().map(|v| v.first().cloned().unwrap_or_default()).collect::<Vec<_>>().join(&(VALUE_MARK as char).to_string()),
                Shape::Multi2 => vals.iter().map(|v| v.join(&(SUBVALUE_MARK as char).to_string())).collect::<Vec<_>>().join(&(VALUE_MARK as char).to_string()),
            };
            if f.shape == Shape::Single && vals.len() > 1 && vals.iter().skip(1).any(|v| v.iter().any(|s| !s.is_empty())) {
                return Err(bad_shape(&f.name, "This group member holds one value, so the group can have one row. Send one row."));
            }
            // a group with no row at all leaves its members empty; rows that hold nothing are not kept at the end
            set_col(cols, f.pos, bytes.into_bytes());
        }
        Ok(())
    }

    /// Reads the rows of group `g` into `out` (position -> values -> subvalues).  `parent` is the value a nested group's rows
    /// belong to.
    fn collect_rows(&self, def: &FileDef, g: &str, value: &Json, parent: Option<usize>, top: &str, out: &mut BTreeMap<u32, Vec<Vec<String>>>) -> ApiResult<()> {
        let none: Vec<Json> = Vec::new();
        let rows = match value {
            Json::Arr(r) => r,
            Json::Null => &none,
            _ => return Err(bad_shape(top, "A group is a list of rows. Send a JSON list of objects.")),
        };
        let members: Vec<&FieldDef> = def.fields.iter().filter(|f| f.group.as_deref() == Some(g)).collect();
        let children: Vec<&str> = def.groups.iter().filter(|c| c.parent.as_deref() == Some(g)).map(|c| c.name.as_str()).collect();
        for m in &members {
            if m.pos > 0 {
                out.entry(m.pos).or_default();
            }
        }
        for (i, row) in rows.iter().enumerate() {
            let Json::Obj(ms) = row else { return Err(bad_shape(top, "A group is a list of rows. Send each row as an object of member names to values.")) };
            for (k, v) in ms {
                if let Some(m) = members.iter().find(|m| catalog::model::same_name(&m.name, k)) {
                    if m.computed.is_some() {
                        return Err(computed_error(m));
                    }
                    if m.pos == 0 {
                        continue;
                    }
                    let enc = self.is_encrypted(m);
                    let one = |x: &Json| -> ApiResult<String> { scalar_text(m, x).and_then(|t| store_value(m, enc, &t)).map_err(|_| bad_value(m, Some(top))) };
                    let slot = out.entry(m.pos).or_default();
                    match parent {
                        None => {
                            if slot.len() <= i {
                                slot.resize(i + 1, Vec::new());
                            }
                            if m.shape == Shape::Multi2 {
                                match v {
                                    Json::Arr(a) => {
                                        let mut subs = Vec::new();
                                        for x in a {
                                            subs.push(one(x)?);
                                        }
                                        slot[i] = subs;
                                    }
                                    Json::Null => {}
                                    _ => return Err(bad_shape(&m.name, "This group member holds a list. Send a JSON list of texts.")),
                                }
                            } else {
                                if matches!(v, Json::Arr(_) | Json::Obj(_)) {
                                    return Err(bad_shape(&m.name, "This group member holds one value per row. Send a text."));
                                }
                                slot[i] = vec![one(v)?];
                            }
                        }
                        Some(pi) => {
                            if matches!(v, Json::Arr(_) | Json::Obj(_)) {
                                return Err(bad_shape(&m.name, "This group member holds one value per row. Send a text."));
                            }
                            if slot.len() <= pi {
                                slot.resize(pi + 1, Vec::new());
                            }
                            if slot[pi].len() <= i {
                                slot[pi].resize(i + 1, String::new());
                            }
                            slot[pi][i] = one(v)?;
                        }
                    }
                } else if let (Some(c), None) = (children.iter().find(|c| catalog::model::same_name(c, k)), parent) {
                    self.collect_rows(def, c, v, Some(i), top, out)?;
                } else {
                    let names: Vec<String> = members.iter().map(|m| m.name.clone()).chain(children.iter().map(|c| c.to_string())).collect();
                    return Err(self.unknown(k, &names).with("group", jx::s(top)));
                }
            }
        }
        for c in children {
            // a nested group nobody wrote is empty too
            for m in def.fields.iter().filter(|f| f.group.as_deref() == Some(c) && f.pos > 0) {
                out.entry(m.pos).or_default();
            }
        }
        Ok(())
    }
}

/// The `fields` of a record held as stored bytes `data` (encrypted fields already masked or opened by the caller; `masked` are
/// their positions) in the named shape, as `{"fields": {...}, "masked": [...], "invalid": {...}}`; None when the file has no
/// described fields.  What the audit trail shows of the record a change held.
pub(crate) fn named_view(dbh: &DbHandle, file: &str, id: &[u8], data: &[u8], masked: &[u32]) -> Option<Json> {
    let st = dbh.catalog.state();
    let def = st.files.get(file).and_then(|m| m.def.as_ref()).filter(|d| !d.fields.is_empty())?;
    let body = Reading::new(&st, file, def, id, data, masked).run();
    Some(jx::obj(vec![("fields", Json::Obj(body.fields)), ("masked", names(&body.masked)), ("invalid", invalid_json(&body.invalid))]))
}

fn names(v: &[String]) -> Json {
    Json::Arr(v.iter().map(|s| jx::s(s)).collect())
}

fn invalid_json(v: &[(String, Vec<String>, bool)]) -> Json {
    Json::Obj(v.iter().map(|(n, o, list)| (n.clone(), if *list { Json::Arr(o.iter().map(|s| jx::s(s)).collect()) } else { jx::s(o.first().map_or("", |s| s.as_str())) })).collect())
}

/// The positional form: `{"id", "etag", "fields": [[["v"]], ...], "masked": [pos, ...]}` (the etag member only when given).
fn raw_json(id: &[u8], data: &[u8], masked: &[u32], etag: &str) -> Json {
    let mut line = record::encode_line(id, data);
    line.truncate(line.len() - 2);
    line.push(b'}');
    let mut j = text::json::parse(&String::from_utf8_lossy(&line)).unwrap_or(Json::Obj(Vec::new()));
    if let Json::Obj(m) = &mut j {
        if !etag.is_empty() {
            m.insert(1.min(m.len()), ("etag".into(), jx::s(etag)));
        }
        m.push(("masked".into(), Json::Arr(masked.iter().map(|n| jx::n(*n as u64)).collect())));
    }
    j
}

/// The names the top level of a record shows: the fields that are in no group, and the top-level groups.
fn top_level_names(def: &FileDef) -> Vec<String> {
    let mut v: Vec<String> = def.fields.iter().filter(|f| !f.group.as_deref().is_some_and(|g| def.groups.iter().any(|x| x.name == g))).map(|f| f.name.clone()).collect();
    v.extend(def.groups.iter().filter(|g| g.parent.is_none()).map(|g| g.name.clone()));
    v
}

/// Every field of group `g` and of the groups nested in it.
fn collect_members<'d>(def: &'d FileDef, g: &str, out: &mut Vec<&'d FieldDef>) {
    out.extend(def.fields.iter().filter(|f| f.group.as_deref() == Some(g)));
    for c in def.groups.iter().filter(|c| c.parent.as_deref() == Some(g)) {
        collect_members(def, &c.name, out);
    }
}

/// The outermost group `g` is inside.
fn root_group<'d>(def: &'d FileDef, g: &'d str) -> &'d str {
    let mut cur = g;
    for _ in 0..8 {
        match def.groups.iter().find(|x| x.name == cur).and_then(|x| x.parent.as_deref()) {
            Some(p) => cur = p,
            None => break,
        }
    }
    cur
}

// ---- reading -------------------------------------------------------------------------------------

enum Cell {
    Leaf(String),
    List(Vec<String>),
}

struct Reading<'l> {
    st: &'l State,
    fname: &'l str,
    def: &'l FileDef,
    id: &'l [u8],
    data: &'l [u8],
    cols: Vec<&'l [u8]>,
    masked_pos: &'l [u32],
    masked: Vec<String>,
    invalid: Vec<(String, Vec<String>, bool)>,
    refused: Option<String>,
    /// The record is already written: a limit shows the field `null` and says why in `invalid`, it never refuses.
    committed: bool,
    /// Set by `answer` when the field just asked for was nulled for a limit (committed mode).
    nulled: bool,
}

impl<'l> Reading<'l> {
    fn new(st: &'l State, fname: &'l str, def: &'l FileDef, id: &'l [u8], data: &'l [u8], masked_pos: &'l [u32]) -> Reading<'l> {
        let cols = if data.is_empty() { Vec::new() } else { data.split(|&b| b == FIELD_MARK).collect() };
        Reading { st, fname, def, id, data, cols, masked_pos, masked: Vec::new(), invalid: Vec::new(), refused: None, committed: false, nulled: false }
    }

    /// The answer of a virtual computed field.  A formula that stopped at a limit, or that found the server busy, refuses the whole read
    /// (the first such reason is kept); any other failure shows the field empty, as before.
    fn answer(&mut self, f: &FieldDef) -> Option<catalog::computed::Answer> {
        match catalog::computed::compute_answer(self.st, self.fname, f, self.id, self.data, std::time::Duration::from_secs(5), 0) {
            Ok(a) => Some(a),
            Err(e) => {
                if e.contains("sys.limit.") || e.contains("server.busy:") {
                    let why = e.rsplit_once("server.busy: ").map_or(e.clone(), |(_, w)| format!("server.busy: {}", w));
                    if self.committed {
                        self.bad(&f.name, &why, false);
                        self.nulled = true;
                    } else {
                        self.refused.get_or_insert(why);
                    }
                }
                None
            }
        }
    }

    fn run(mut self) -> Body {
        let mut fields: Vec<(String, Json)> = Vec::new();
        let mut done: BTreeSet<String> = BTreeSet::new();
        let def = self.def;
        for f in &def.fields {
            if let Some(g) = f.group.as_deref().filter(|g| def.groups.iter().any(|x| x.name == *g)) {
                let top = root_group(def, g).to_string();
                if done.insert(top.clone()) {
                    let rows = self.group(&top, None);
                    fields.push((top, rows));
                }
                continue;
            }
            let v = self.plain(f);
            fields.push((f.name.clone(), v));
        }
        Body { fields, masked: self.masked, invalid: self.invalid, refused: self.refused }
    }

    fn col(&self, pos: u32) -> &'l [u8] {
        if pos == 0 {
            return &[];
        }
        self.cols.get(pos as usize - 1).copied().unwrap_or(&[])
    }

    fn bad(&mut self, name: &str, original: &str, list: bool) {
        match self.invalid.iter_mut().find(|(n, _, _)| n == name) {
            Some(e) => e.1.push(original.to_string()),
            None => self.invalid.push((name.to_string(), vec![original.to_string()], list)),
        }
    }

    fn leaf(&mut self, f: &FieldDef, s: &str, list: bool) -> Json {
        match f.ty.validity(s) {
            Validity::Empty => jx::s(""),
            Validity::Value => Json::Str(display(&f.ty, s)),
            Validity::Invalid => {
                self.bad(&f.name, s, list);
                Json::Null
            }
        }
    }

    fn mask_name(&mut self, name: &str) {
        if !self.masked.iter().any(|m| m == name) {
            self.masked.push(name.to_string());
        }
    }

    fn masked_value(f: &FieldDef) -> Json {
        match f.shape {
            Shape::Single => jx::s(MASKED),
            Shape::Multi => Json::Arr(vec![jx::s(MASKED)]),
            Shape::Multi2 => Json::Arr(vec![Json::Arr(vec![jx::s(MASKED)])]),
        }
    }

    fn plain(&mut self, f: &FieldDef) -> Json {
        if f.is_virtual() {
            // the answer of the formula, shown as a stored value of its type is; an Invalid one is null and says why in `invalid`
            self.nulled = false;
            let a = self.answer(f).unwrap_or(catalog::computed::Answer { text: String::new(), invalid: false });
            if self.nulled {
                self.nulled = false;
                return Json::Null;
            }
            if a.invalid {
                self.bad(&f.name, &a.text, false);
                return Json::Null;
            }
            return self.leaf(f, &a.text, false);
        }
        if f.pos == 0 {
            return jx::s("");
        }
        if self.masked_pos.contains(&f.pos) {
            self.mask_name(&f.name);
            return Reading::masked_value(f);
        }
        let field = self.col(f.pos);
        match f.shape {
            Shape::Single => {
                let first = field.split(|&b| b == VALUE_MARK).next().unwrap_or(&[]);
                self.leaf(f, &rec::text(first), false)
            }
            Shape::Multi => {
                if field.is_empty() {
                    return Json::Arr(Vec::new());
                }
                Json::Arr(field.split(|&b| b == VALUE_MARK).map(|v| self.leaf(f, &rec::text(v), true)).collect::<Vec<_>>())
            }
            Shape::Multi2 => {
                if field.is_empty() {
                    return Json::Arr(Vec::new());
                }
                let mut vals = Vec::new();
                for v in field.split(|&b| b == VALUE_MARK) {
                    vals.push(Json::Arr(v.split(|&b| b == SUBVALUE_MARK).map(|x| self.leaf(f, &rec::text(x), true)).collect::<Vec<_>>()));
                }
                Json::Arr(vals)
            }
        }
    }

    /// The rows of group `g` (`parent`: the value a nested group's rows are the subvalues of).
    fn group(&mut self, g: &str, parent: Option<usize>) -> Json {
        let def = self.def;
        // (a row formula - a virtual member - has an answer for each row: it is worked out once for the record)
        let members: Vec<&FieldDef> = def.fields.iter().filter(|f| f.group.as_deref() == Some(g) && ((!f.is_virtual() && f.pos > 0) || (f.is_virtual() && parent.is_none()))).collect();
        let children: Vec<&str> = def.groups.iter().filter(|c| c.parent.as_deref() == Some(g)).map(|c| c.name.as_str()).collect();
        let mut cells: Vec<Option<Vec<Cell>>> = Vec::new();
        for m in &members {
            if m.is_virtual() {
                let a = self.answer(m);
                if a.as_ref().is_some_and(|a| a.invalid) {
                    self.invalid.push((m.name.clone(), Vec::new(), true));
                }
                let vals: Vec<Cell> = a.map(|a| if a.text.is_empty() { Vec::new() } else { a.text.split('\u{1e}').map(|s| Cell::Leaf(s.to_string())).collect() }).unwrap_or_default();
                cells.push(Some(vals));
                continue;
            }
            if self.masked_pos.contains(&m.pos) {
                self.mask_name(&m.name);
                cells.push(None);
                continue;
            }
            let nested = rec::nested(self.col(m.pos), m.shape);
            let list: Vec<Cell> = match parent {
                None => nested.into_iter().map(|v| if m.shape == Shape::Multi2 { Cell::List(v) } else { Cell::Leaf(v.into_iter().next().unwrap_or_default()) }).collect(),
                Some(pi) => nested.get(pi).map(|v| v.iter().map(|x| Cell::Leaf(x.clone())).collect()).unwrap_or_default(),
            };
            cells.push(Some(list));
        }
        let mut n = cells.iter().flatten().map(|c| c.len()).max().unwrap_or(0);
        if n == 0 && cells.iter().any(|c| c.is_none()) {
            n = 1;
        }
        let mut rows = Vec::new();
        for i in 0..n {
            let mut row: Vec<(String, Json)> = Vec::new();
            let mut done: BTreeSet<&str> = BTreeSet::new();
            for f in &def.fields {
                let Some(fg) = f.group.as_deref() else { continue };
                if fg == g && ((f.pos > 0 && !f.is_virtual()) || (f.is_virtual() && parent.is_none())) {
                    let idx = members.iter().position(|m| m.id == f.id).unwrap_or(0);
                    let v = match &cells[idx] {
                        None => Reading::masked_value(f),
                        Some(c) => match c.get(i) {
                            None => match f.shape {
                                Shape::Multi2 if parent.is_none() => Json::Arr(Vec::new()),
                                _ => jx::s(""),
                            },
                            Some(Cell::Leaf(s)) => self.leaf(f, s, true),
                            Some(Cell::List(l)) => Json::Arr(l.iter().map(|s| self.leaf(f, s, true)).collect()),
                        },
                    };
                    row.push((f.name.clone(), v));
                } else if let Some(c) = children.iter().copied().find(|c| *c == fg) {
                    if parent.is_none() && done.insert(c) {
                        let sub = self.group(c, Some(i));
                        row.push((c.to_string(), sub));
                    }
                }
            }
            rows.push(Json::Obj(row));
        }
        Json::Arr(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fd(name: &str, ty: FieldType) -> FieldDef {
        FieldDef::new(1, 1, name, ty)
    }

    #[test]
    fn a_decimal_is_shown_at_its_scale_and_a_date_in_iso() {
        assert_eq!(display(&FieldType::Number(Some(2)), "1234.5"), "1234.50");
        assert_eq!(display(&FieldType::Number(Some(2)), "-7"), "-7.00");
        assert_eq!(display(&FieldType::Number(Some(0)), "42"), "42");
        assert_eq!(display(&FieldType::Number(None), "007.50"), "7.5");
        assert_eq!(display(&FieldType::Date, "20260401"), "2026-04-01");
        assert_eq!(display(&FieldType::Text, "x"), "x");
    }

    #[test]
    fn values_are_checked_against_the_type_and_stored_in_the_stored_form() {
        let amount = fd("AMOUNT", FieldType::Number(Some(2)));
        assert_eq!(store_value(&amount, false, "100"), Ok("100.00".to_string()));
        assert_eq!(store_value(&amount, false, "1.234"), Err(()));
        assert_eq!(store_value(&amount, false, "abc"), Err(()));
        let date = fd("ODATE", FieldType::Date);
        assert_eq!(store_value(&date, false, "2026-04-01"), Ok("20260401".to_string()));
        assert_eq!(store_value(&date, false, "11/12/26"), Err(()));
        let flag = fd("OK", FieldType::Boolean);
        assert_eq!(store_value(&flag, false, "true"), Ok("1".to_string()));
        assert_eq!(store_value(&flag, false, "maybe"), Err(()));
        let secret = fd("TAXID", FieldType::Number(None));
        assert_eq!(store_value(&secret, true, "***"), Ok("***".to_string()));
        assert_eq!(store_value(&secret, false, "***"), Err(()));
    }

    #[test]
    fn a_json_number_or_boolean_is_a_text_value() {
        let t = fd("NOTE", FieldType::Text);
        assert_eq!(scalar_text(&t, &Json::Num("12".into())), Ok("12".to_string()));
        assert_eq!(scalar_text(&t, &Json::Bool(true)), Ok("true".to_string()));
        assert_eq!(scalar_text(&t, &Json::Null), Ok(String::new()));
        assert_eq!(scalar_text(&t, &Json::Arr(vec![])), Err(()));
        let b = fd("OK", FieldType::Boolean);
        assert_eq!(scalar_text(&b, &Json::Bool(false)), Ok("0".to_string()));
        assert_eq!(scalar_text(&t, &Json::Str("a\u{1e}b".into())), Err(()));
    }

    #[test]
    fn the_raw_form_has_id_etag_fields_and_masked() {
        let data = b"a\x1d1\x1e2";
        let j = raw_json(b"R1", data, &[3], "\"e\"");
        assert_eq!(j.to_text(), "{\"id\":\"R1\",\"etag\":\"\\\"e\\\"\",\"fields\":[[[\"a\"]],[[\"1\"],[\"2\"]]],\"masked\":[3]}");
    }
}
