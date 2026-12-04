// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `file/1`: the ONE typed record that describes a file, in the `FILES` keyspace (key: the file's
//! name).  It replaces the positional catalog row and the separate definition of storage format 1.
//!
//! ```text
//! (the `"tfmd"` marker is a historical identifier - the project was "tfmd"; kept: changing it would make existing data unreadable)
//! {"tfmd":"file/1","name":"ORDERS","id":"0f3a...32 hex digits","keyspace":33,"defined":true,"sensitive":false,
//!  "description":"...","id_type":"text","next_field_id":10,"next_pos":10,
//!  "fields":[{"fid":1,"name":"CUSTOMER","pos":1,"type":"ref","shape":"single","target":"CUSTOMERS",
//!             "reverse":"ORDERS.PLACED","indexed":true,"index":"ready","encrypted":false,...}],
//!  "computed":[{"fid":10,"name":"DOUBLE","pos":0,"type":"number(2)","shape":"single",
//!               "expr":"AMOUNT * 2","stored":false,"refs":[5]}],
//!  "groups":[{"name":"LINES","fields":[7,8]}]}
//! ```
//!
//! - `fields` are the stored fields (one per position), `computed` the computed ones (any number);
//!   `groups` list the field ids of each group (a group is a sub-table of list fields kept
//!   parallel).  There are no aliases.
//! - `next_field_id` and `next_pos` are high-water marks: a field id and a position are never
//!   given twice, so the data a dropped field left at its position cannot reappear.
//! - `id` is the file's id (random, 128 bits as 32 hex digits, never reused, kept by a rename).
//!   The keys of the file's encrypted fields derive from it and the values are bound to it.
//! - `encrypted_positions` holds only positions that no field describes (a field carries its own
//!   `encrypted` flag).  An encrypted field's key and sealed values are bound to its `fid`, or to
//!   its `key_fid` when that is given (the position was encrypted before a field was defined there).
//! - A file with `"defined":false` has a name, a keyspace and its flags and no description of
//!   its fields (an imported file: its fields are `F1`, `F2`, ...).

use crate::jx::{self, Get};
use crate::model::{ColumnList, Computed, FieldDef, FileDef, GroupDef, IndexState, RefSpec, Shape};
use crate::state::FileRow;
use crate::value::FieldType;
use std::collections::BTreeMap;
use store::{ks, Keyspace};
use text::json::Json;

pub const KIND: &str = "file/1";

fn field_items(f: &FieldDef, encrypted: bool, key_fid: Option<u32>, index: Option<IndexState>) -> Vec<(&'static str, Json)> {
    let mut v: Vec<(&'static str, Json)> = vec![("fid", jx::n(f.id as u64)), ("name", jx::s(&f.name)), ("pos", jx::n(f.pos as u64)), ("type", jx::s(&f.ty.name())), ("shape", jx::s(f.shape.name()))];
    if let Some(r) = &f.refspec {
        v.push(("target", jx::s(&r.file)));
        v.push(("reverse", jx::s(&r.reverse)));
        if !r.key.is_empty() {
            v.push(("key", jx::arr_s(r.key.iter().map(|s| s.as_str()))));
        }
        if !r.via.is_empty() {
            v.push(("via", jx::arr_s(r.via.iter().map(|s| s.as_str()))));
        }
    }
    for (k, val) in [("required", f.required), ("unique", f.unique), ("indexed", f.indexed), ("ci", f.ci), ("natural", f.natural), ("checked", f.checked), ("sensitive", f.sensitive), ("encrypted", encrypted)] {
        if val {
            v.push((k, jx::b(true)));
        }
    }
    if encrypted {
        if let Some(k) = key_fid.filter(|k| *k != f.id) {
            v.push(("key_fid", jx::n(k as u64)));
        }
    }
    if let Some(i) = index {
        v.push(("index", jx::s(i.name())));
    }
    if !f.allowed.is_empty() {
        v.push(("allowed", jx::arr_s(f.allowed.iter().map(|s| s.as_str()))));
    }
    if let Some(r) = &f.regex {
        v.push(("regex", jx::s(r)));
    }
    if let Some(p) = &f.pattern {
        v.push(("pattern", jx::s(p)));
    }
    if let Some(w) = f.width {
        v.push(("width", jx::n(w as u64)));
    }
    if let Some(h) = &f.heading {
        v.push(("heading", jx::s(h)));
    }
    if !f.description.is_empty() {
        v.push(("description", jx::s(&f.description)));
    }
    if let Some(c) = &f.currency {
        v.push(("currency", jx::s(c)));
    }
    if let Some(c) = &f.currency_field {
        v.push(("currency_field", jx::s(c)));
    }
    if let Some(c) = &f.computed {
        v.push(("expr", jx::s(&c.expr)));
        v.push(("stored", jx::b(c.stored)));
        if c.needs_review {
            v.push(("needs_review", jx::b(true)));
        }
        if let Some(e) = &c.error {
            v.push(("error", jx::s(e)));
        }
        if let Some(s) = &c.source {
            v.push(("source", jx::s(s)));
        }
        v.push(("refs", Json::Arr(c.refs.iter().map(|r| jx::n(*r as u64)).collect())));
        if c.heavy {
            v.push(("heavy", jx::b(true)));
        }
    }
    v
}

/// The `file/1` text of a file.  Positions that are encrypted and that no field describes are kept
/// as `encrypted_positions`.
pub fn encode(row: &FileRow, def: Option<&FileDef>) -> String {
    let mut items: Vec<(&str, Json)> = vec![
        // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
        ("tfmd", jx::s(KIND)),
        ("name", jx::s(&row.name)),
        ("id", jx::s(&row.id)),
        ("keyspace", jx::n(row.ks as u64)),
        ("defined", jx::b(def.is_some())),
        ("sensitive", jx::b(row.sensitive)),
    ];
    let described: Vec<u32> = def.map(|d| d.fields.iter().filter(|f| f.pos > 0).map(|f| f.pos).collect()).unwrap_or_default();
    let loose: Vec<u32> = row.encrypted.iter().copied().filter(|p| !described.contains(p)).collect();
    if !loose.is_empty() {
        items.push(("encrypted_positions", Json::Arr(loose.iter().map(|p| jx::n(*p as u64)).collect())));
        // a loose position keeps a key id that is not the default (a field that is about to be defined there)
        let keyed: Vec<Json> = loose.iter().filter(|p| row.key_fid(**p) != crate::state::LOOSE_KEY_FID + **p).map(|p| Json::Arr(vec![jx::n(*p as u64), jx::n(row.key_fid(*p) as u64)])).collect();
        if !keyed.is_empty() {
            items.push(("encrypted_keys", Json::Arr(keyed)));
        }
    }
    if let Some(d) = def {
        items.push(("description", jx::s(&d.description)));
        if let Some(n) = &d.id_name {
            items.push(("id_name", jx::s(n)));
        }
        items.push(("id_type", jx::s(&d.id_type.name())));
        items.push(("next_field_id", jx::n(d.next_field_id as u64)));
        items.push(("next_pos", jx::n(d.next_pos as u64)));
        if !d.dropped_pos.is_empty() {
            items.push(("dropped_pos", Json::Arr(d.dropped_pos.iter().map(|p| jx::n(*p as u64)).collect())));
        }
        let field = |f: &FieldDef| {
            let enc = f.pos > 0 && row.encrypted.contains(&f.pos);
            jx::obj(field_items(f, enc, enc.then(|| row.key_fid(f.pos)), d.indexes.get(&f.id).copied()))
        };
        items.push(("fields", Json::Arr(d.fields.iter().filter(|f| f.computed.is_none()).map(field).collect())));
        items.push(("computed", Json::Arr(d.fields.iter().filter(|f| f.computed.is_some()).map(field).collect())));
        let groups: Vec<Json> = d
            .groups
            .iter()
            .map(|g| {
                let mut v = vec![("name", jx::s(&g.name)), ("fields", Json::Arr(d.fields.iter().filter(|f| f.group.as_deref() == Some(g.name.as_str())).map(|f| jx::n(f.id as u64)).collect()))];
                if let Some(p) = &g.parent {
                    v.push(("parent", jx::s(p)));
                }
                jx::obj(v)
            })
            .collect();
        if !groups.is_empty() {
            items.push(("groups", Json::Arr(groups)));
        }
        if !d.column_lists.is_empty() {
            items.push((
                "column_lists",
                Json::Arr(
                    d.column_lists
                        .iter()
                        .map(|l| {
                            let mut v = vec![("name", jx::s(&l.name)), ("columns", jx::arr_s(l.columns.iter().map(|c| c.as_str())))];
                            if let Some(s) = &l.source {
                                v.push(("source", jx::s(s)));
                            }
                            jx::obj(v)
                        })
                        .collect(),
                ),
            ));
        }
    }
    jx::obj(items).to_text()
}

fn field_of(j: &Json, computed: bool) -> Option<(FieldDef, bool, Option<IndexState>, Option<u32>)> {
    let mut ty = FieldType::parse(j.str("type")?)?;
    let refspec = match j.str("target") {
        Some(t) => Some(RefSpec { file: t.to_string(), key: j.strs("key").unwrap_or_default(), via: j.strs("via").unwrap_or_default(), reverse: j.str("reverse")?.to_string() }),
        None => None,
    };
    if refspec.is_some() {
        ty = FieldType::Ref;
    }
    let comp = if computed {
        Some(Computed {
            expr: j.str("expr")?.to_string(),
            stored: j.boolean("stored").unwrap_or(false),
            needs_review: j.boolean("needs_review").unwrap_or(false),
            error: j.str("error").map(str::to_string),
            source: j.str("source").map(str::to_string),
            refs: match j.get("refs") {
                Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect(),
                _ => Vec::new(),
            },
            heavy: j.boolean("heavy").unwrap_or(false),
        })
    } else {
        None
    };
    let index = match j.str("index") {
        Some("ready") => Some(IndexState::Ready),
        Some("building") => Some(IndexState::Building),
        _ => None,
    };
    let f = FieldDef {
        id: j.num("fid")? as u32,
        pos: j.num("pos")? as u32,
        computed: comp,
        name: j.str("name")?.to_string(),
        ty,
        refspec,
        shape: Shape::parse(j.str("shape").unwrap_or("single"))?,
        group: None,
        heading: j.str("heading").map(str::to_string),
        width: j.num("width").map(|w| w as u32),
        pattern: j.str("pattern").map(str::to_string),
        required: j.boolean("required").unwrap_or(false),
        unique: j.boolean("unique").unwrap_or(false),
        allowed: j.strs("allowed").unwrap_or_default(),
        regex: j.str("regex").map(str::to_string),
        ci: j.boolean("ci").unwrap_or(false),
        natural: j.boolean("natural").unwrap_or(false),
        checked: j.boolean("checked").unwrap_or(false),
        indexed: j.boolean("indexed").unwrap_or(false),
        sensitive: j.boolean("sensitive").unwrap_or(false),
        description: j.str("description").unwrap_or("").to_string(),
        currency: j.str("currency").map(str::to_string),
        currency_field: j.str("currency_field").map(str::to_string),
    };
    let key_fid = j.num("key_fid").map(|k| k as u32);
    Some((f, j.boolean("encrypted").unwrap_or(false), index, key_fid))
}

/// Reads a `file/1` record; None when it is not one, is damaged, or is not the record of `name`.
pub fn decode(name: &[u8], bytes: &[u8]) -> Option<(FileRow, Option<FileDef>)> {
    let j = text::json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    if j.str("tfmd") != Some(KIND) || j.str("name")?.as_bytes() != name {
        return None;
    }
    let file = j.str("name")?.to_string();
    let ks = j.num("keyspace")? as Keyspace;
    let mut encrypted: Vec<u32> = match j.get("encrypted_positions") {
        Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect(),
        _ => Vec::new(),
    };
    // A file has an id (32 hex digits): a record without a valid one is not read (it is damaged), never
    // read as a file whose keys derive from an empty id.
    let id = j.str("id").unwrap_or("");
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut row = FileRow {
        name: file.clone(),
        ks,
        id: id.to_string(),
        sensitive: j.boolean("sensitive").unwrap_or(false),
        encrypted: Vec::new(),
        key_fids: BTreeMap::new(),
    };
    if let Some(Json::Arr(a)) = j.get("encrypted_keys") {
        for x in a {
            if let Json::Arr(pair) = x {
                if let [Json::Num(p), Json::Num(k)] = pair.as_slice() {
                    if let (Ok(p), Ok(k)) = (p.parse::<u32>(), k.parse::<u32>()) {
                        row.set_key_fid(p, k);
                    }
                }
            }
        }
    }
    if j.boolean("defined") != Some(true) {
        encrypted.sort_unstable();
        encrypted.dedup();
        row.encrypted = encrypted;
        return Some((row, None));
    }
    let mut fields: Vec<FieldDef> = Vec::new();
    let mut indexes: BTreeMap<u32, IndexState> = BTreeMap::new();
    for (key, computed) in [("fields", false), ("computed", true)] {
        if let Some(Json::Arr(a)) = j.get(key) {
            for x in a {
                let (f, enc, idx, kfid) = field_of(x, computed)?;
                if enc && f.pos > 0 {
                    encrypted.push(f.pos);
                    row.set_key_fid(f.pos, kfid.unwrap_or(f.id));
                }
                if let Some(i) = idx {
                    indexes.insert(f.id, i);
                }
                fields.push(f);
            }
        }
    }
    fields.sort_by_key(|f| (f.pos, f.id));
    let mut groups = Vec::new();
    if let Some(Json::Arr(a)) = j.get("groups") {
        for x in a {
            let name = x.str("name")?.to_string();
            if let Some(Json::Arr(ids)) = x.get("fields") {
                for id in ids {
                    let Json::Num(n) = id else { return None };
                    let fid: u32 = n.parse().ok()?;
                    fields.iter_mut().find(|f| f.id == fid)?.group = Some(name.clone());
                }
            }
            groups.push(GroupDef { name, parent: x.str("parent").map(str::to_string) });
        }
    }
    let mut column_lists = Vec::new();
    if let Some(Json::Arr(a)) = j.get("column_lists") {
        for x in a {
            column_lists.push(ColumnList { name: x.str("name")?.to_string(), columns: x.strs("columns").unwrap_or_default(), source: x.str("source").map(str::to_string) });
        }
    }
    encrypted.sort_unstable();
    encrypted.dedup();
    row.encrypted = encrypted;
    let def = FileDef {
        name: file,
        description: j.str("description").unwrap_or("").to_string(),
        column_lists,
        id_name: j.str("id_name").map(str::to_string),
        id_type: FieldType::parse(j.str("id_type").unwrap_or("text"))?,
        next_field_id: j.num("next_field_id").unwrap_or(1) as u32,
        next_pos: j.num("next_pos").unwrap_or(1) as u32,
        dropped_pos: match j.get("dropped_pos") {
            Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect(),
            _ => Vec::new(),
        },
        fields,
        groups,
        indexes,
    };
    Some((row, Some(def)))
}

/// The record of a file that holds data and has no description yet (the one `wmv conv` writes
/// for an import, and a test's file): its name, keyspace and flags.
pub fn bare(name: &str, ks: Keyspace) -> Vec<u8> {
    encode(&FileRow::new(name, ks), None).into_bytes()
}

/// Every file of the database: its row and its description, by name.
pub fn list(r: &dyn store::Rd) -> store::Result<Vec<(FileRow, Option<FileDef>)>> {
    let mut out = Vec::new();
    for (k, v) in r.range(ks::FILES, None, None, store::Direction::Forward, None)? {
        if let Some(x) = decode(&k, &v) {
            out.push(x);
        }
    }
    Ok(out)
}

/// The keyspaces of the files' records (what a backup counts as records), read through `range`, a way of reading
/// one keyspace's rows that is not a `Reader` (a pinned file, a file opened for reading only).
pub fn data_keyspaces(range: &dyn Fn(Keyspace) -> store::Result<Vec<store::Pair>>) -> store::Result<Vec<Keyspace>> {
    Ok(range(ks::FILES)?.iter().filter_map(|(k, v)| decode(k, v)).map(|(row, _)| row.ks).collect())
}

/// The `file/1` records as stored, by file name (`wmv dump --catalog` prints them).
pub fn rows(r: &dyn store::Rd) -> store::Result<Vec<store::Pair>> {
    r.range(ks::FILES, None, None, store::Direction::Forward, None)
}

/// One file's row and description.
pub fn get(r: &dyn store::Rd, name: &str) -> store::Result<Option<(FileRow, Option<FileDef>)>> {
    Ok(r.get(ks::FILES, name.as_bytes())?.and_then(|v| decode(name.as_bytes(), &v)))
}

/// A digest of every `file/1` record as stored: the catalog is loaded again when it changes,
/// whoever changed it.
pub fn digest(r: &dyn store::Rd) -> store::Result<[u8; 32]> {
    let mut all: Vec<u8> = Vec::new();
    for (k, v) in r.range(ks::FILES, None, None, store::Direction::Forward, None)? {
        all.extend_from_slice(&(k.len() as u64).to_be_bytes());
        all.extend_from_slice(&k);
        all.extend_from_slice(&(v.len() as u64).to_be_bytes());
        all.extend_from_slice(&v);
    }
    Ok(crypto::hash(&all))
}
