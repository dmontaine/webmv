// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog as storage format 1 kept it, read ONLY by the move (`db::migrate`): a positional
//! row per file in keyspace 1 (`CATALOG`) and a JSON definition per file in keyspace 5 (`DEFS`).
//! Nothing writes this form any more.  The definition may carry aliases, which format 2 does
//! not: they are returned beside the definition so the move can list each one.

use crate::jx::Get;
use crate::model::{Computed, FieldDef, FileDef, GroupDef, IndexState, RefSpec, Shape};
use crate::value::FieldType;
use std::collections::BTreeMap;
use store::Keyspace;
use text::json::Json;

/// The keyspace of the catalog rows in storage format 1.
pub const V1_CATALOG: Keyspace = 1;
/// The keyspace of the definitions in storage format 1.
pub const V1_DEFS: Keyspace = 5;
/// The first keyspace of a file in storage format 1.
pub const V1_FIRST_USER: Keyspace = 16;
/// The keyspace of the settings and the database's own state in storage format 1 (it held both).
pub const V1_SETTINGS: Keyspace = 4;
/// The key, in it, of the archive position the data file had applied (8 bytes).
pub const V1_ARCHIVE_SEQ: &[u8] = b"archive.seq";
/// The key, in it, of the text index format (8 bytes).
pub const V1_INDEX_FORMAT: &[u8] = b"catalog.index_format";

/// The keyspace of the index of field `field_id` of the file in `file_ks`, as format 1 made it.
/// A field id above 2047 shares the number of another one.
pub fn v1_index_ks(file_ks: Keyspace, field_id: u32) -> Keyspace {
    0x8000_0000 | ((file_ks & 0xF_FFFF) << 11) | (field_id & 0x7FF)
}

/// `(file keyspace, field id)` of a format-1 index keyspace; None for any other number.
pub fn v1_split_index_ks(k: Keyspace) -> Option<(Keyspace, u32)> {
    (k & 0x8000_0000 != 0).then_some(((k >> 11) & 0xF_FFFF, k & 0x7FF))
}

/// One catalog row of format 1: `keyspace, records written, SD next sequential id, SD flags,
/// SD trigger name, sensitive, encrypted positions` separated by the field mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub ks: Keyspace,
    /// What an SD import left in fields 2-5 (the API and the catalog write `0 0 0 ""`).
    pub records_written: String,
    pub sd_next_seq: String,
    pub sd_flags: String,
    pub sd_trigger: String,
    pub sensitive: bool,
    pub encrypted: Vec<u32>,
}

pub fn parse_row(name: &[u8], row: &[u8]) -> Option<Row> {
    let parts: Vec<&[u8]> = row.split(|&b| b == record::FIELD_MARK).collect();
    let ks: u32 = std::str::from_utf8(parts.first()?).ok()?.parse().ok()?;
    let text = |i: usize| parts.get(i).map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
    let mut encrypted: Vec<u32> = parts.get(6).map(|p| String::from_utf8_lossy(p).split(',').filter_map(|n| n.trim().parse().ok()).collect()).unwrap_or_default();
    encrypted.sort_unstable();
    encrypted.dedup();
    Some(Row {
        name: String::from_utf8_lossy(name).into_owned(),
        ks,
        records_written: text(1),
        sd_next_seq: text(2),
        sd_flags: text(3),
        sd_trigger: text(4),
        sensitive: parts.get(5).is_some_and(|p| *p == b"1"),
        encrypted,
    })
}

/// An alias of a field, as format 1 held it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAlias {
    /// The field it was an alias of (that field's name).
    pub field: String,
    pub name: String,
    pub heading: Option<String>,
    pub width: Option<u32>,
    pub pattern: Option<String>,
}

fn field_from_json(j: &Json, aliases: &mut Vec<LegacyAlias>) -> Option<FieldDef> {
    let mut ty = FieldType::parse(j.str("type")?)?;
    let refspec = match j.get("ref") {
        Some(r) => Some(RefSpec { file: r.str("file")?.to_string(), key: r.strs("key").unwrap_or_default(), via: r.strs("via").unwrap_or_default(), reverse: r.str("reverse")?.to_string() }),
        None => None,
    };
    if refspec.is_some() {
        ty = FieldType::Ref;
    }
    let name = j.str("name")?.to_string();
    if let Some(Json::Arr(a)) = j.get("aliases") {
        for x in a {
            aliases.push(LegacyAlias {
                field: name.clone(),
                name: x.str("name")?.to_string(),
                heading: x.str("heading").map(str::to_string),
                width: x.num("width").map(|w| w as u32),
                pattern: x.str("pattern").map(str::to_string),
            });
        }
    }
    Some(FieldDef {
        id: j.num("id")? as u32,
        pos: j.num("pos")? as u32,
        computed: j.get("computed").and_then(Computed::from_json),
        name,
        ty,
        refspec,
        shape: Shape::parse(j.str("shape").unwrap_or("single"))?,
        group: j.str("group").map(str::to_string),
        heading: j.str("heading").map(str::to_string),
        width: j.num("width").map(|w| w as u32),
        pattern: j.str("pattern").map(str::to_string),
        required: j.boolean("required").unwrap_or(false),
        unique: j.boolean("unique").unwrap_or(false),
        allowed: j.strs("allowed").unwrap_or_default(),
        regex: j.str("regex").map(str::to_string),
        ci: j.boolean("ci").unwrap_or(false),
        natural: false,
        checked: j.boolean("checked").unwrap_or(false),
        indexed: j.boolean("indexed").unwrap_or(false),
        sensitive: j.boolean("sensitive").unwrap_or(false),
        description: j.str("description").unwrap_or("").to_string(),
        currency: None,
        currency_field: None,
    })
}

/// A definition of format 1 with the aliases it held.  `next_pos` is the position after the
/// highest one a field holds (format 1 did not record the positions of dropped fields).
pub fn parse_def(text: &str) -> Option<(FileDef, Vec<LegacyAlias>)> {
    let j = text::json::parse(text).ok()?;
    let mut aliases = Vec::new();
    let mut fields = Vec::new();
    if let Some(Json::Arr(a)) = j.get("fields") {
        for x in a {
            fields.push(field_from_json(x, &mut aliases)?);
        }
    }
    let mut column_lists = Vec::new();
    if let Some(Json::Arr(a)) = j.get("column_lists") {
        for x in a {
            column_lists.push(crate::model::ColumnList { name: x.str("name")?.to_string(), columns: x.strs("columns").unwrap_or_default(), source: x.str("source").map(str::to_string) });
        }
    }
    let mut groups = Vec::new();
    if let Some(Json::Arr(a)) = j.get("groups") {
        for x in a {
            groups.push(GroupDef { name: x.str("name")?.to_string(), parent: x.str("parent").map(str::to_string) });
        }
    }
    let mut indexes = BTreeMap::new();
    if let Some(Json::Arr(a)) = j.get("indexes") {
        for x in a {
            let st = match x.str("state")? {
                "ready" => IndexState::Ready,
                _ => IndexState::Building,
            };
            indexes.insert(x.num("field")? as u32, st);
        }
    }
    let next_pos = fields.iter().map(|f| f.pos).max().unwrap_or(0) + 1;
    let next_field_id = j.num("next_field_id").unwrap_or(1) as u32;
    let top = fields.iter().map(|f| f.id + 1).max().unwrap_or(1);
    let def = FileDef {
        name: j.str("name")?.to_string(),
        description: j.str("description").unwrap_or("").to_string(),
        column_lists,
        id_name: j.str("id_name").map(str::to_string),
        id_type: FieldType::parse(j.str("id_type").unwrap_or("text"))?,
        // a high-water mark can never be below a field id in use
        next_field_id: next_field_id.max(top),
        next_pos,
        dropped_pos: Vec::new(),
        fields,
        groups,
        indexes,
    };
    Some((def, aliases))
}
