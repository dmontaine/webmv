// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The rules a definition states, applied to one record: type validity, required, unique,
//! allowed values, pattern, and ref integrity. The commit trigger applies them to the fields
//! marked `checked`; `catalog check` applies them to every field and counts the violations.

use crate::model::{FieldDef, Shape};
use crate::rec;
use crate::state::{decode_index_key, FileMeta, State};
use crate::value::{self, FieldType, Validity};
use store::{Direction, Keyspace};

/// Reads the database as the caller sees it: a transaction's own view, or one snapshot.
pub trait Lookup {
    fn read(&mut self, ks: Keyspace, id: &[u8]) -> Option<Vec<u8>>;
    /// Ids whose index `index_ks` holds the entry (the value part), in id order, at most `limit`.
    fn index_ids(&mut self, index_ks: Keyspace, entry: &[u8], limit: usize) -> Vec<Vec<u8>>;
    /// Every record of a file (a fallback when an index is not ready).
    fn all(&mut self, ks: Keyspace) -> Vec<(Vec<u8>, Vec<u8>)>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub field: String,
    /// invalid, required, unique, allowed, pattern or missing_ref
    pub kind: &'static str,
    pub value: String,
    pub message: String,
}

fn key_of(f: &FieldDef, s: &str) -> Option<Vec<u8>> {
    f.key(s)
}

/// The key fields a ref matches in its target, as definitions.
fn target_key_fields<'a>(state: &'a State, f: &FieldDef) -> Vec<&'a FieldDef> {
    let Some(r) = &f.refspec else { return Vec::new() };
    let Some(t) = state.files.get(&r.file).and_then(|m| m.def.as_ref()) else { return Vec::new() };
    r.key.iter().filter_map(|k| t.field(k)).collect()
}

/// The values of the source record that make up the ref's key at value index `vi`: the field's
/// own value and the `via` fields' values at the same position.
fn source_key_parts(meta: &FileMeta, f: &FieldDef, data: &[u8], vi: u32, value: &str) -> Vec<String> {
    let mut parts = vec![value.to_string()];
    if let (Some(r), Some(d)) = (&f.refspec, &meta.def) {
        for v in &r.via {
            if let Some(vf) = d.field(v) {
                let nested = rec::nested(rec::field_slice(data, vf.pos), vf.shape);
                parts.push(nested.get(vi as usize - 1).and_then(|x| x.first().cloned()).unwrap_or_default());
            }
        }
    }
    parts
}

/// True when the record a ref names exists.
pub fn ref_target_exists(state: &State, l: &mut dyn Lookup, meta: &FileMeta, f: &FieldDef, data: &[u8], vi: u32, value: &str) -> bool {
    let Some(r) = &f.refspec else { return true };
    let Some(target) = state.files.get(&r.file) else { return false };
    if r.key.is_empty() {
        return l.read(target.row.ks, value.as_bytes()).is_some();
    }
    let keyf = target_key_fields(state, f);
    if keyf.len() != r.key.len() {
        return false;
    }
    let parts = source_key_parts(meta, f, data, vi, value);
    let first = keyf[0];
    let Some(k0) = key_of(first, &parts[0]) else { return false };
    let spec = state.ready_index(&r.file, first.id);
    let cands: Vec<Vec<u8>> = match spec {
        Some(sp) => l.index_ids(sp.ks, &value::valid_entry(&k0), 1000),
        None => l
            .all(target.row.ks)
            .into_iter()
            .filter(|(_, d)| rec::leaves(rec::field_slice(d, first.pos), first.shape).iter().any(|(_, _, v)| key_of(first, v).as_deref() == Some(k0.as_slice())))
            .map(|(id, _)| id)
            .collect(),
    };
    if keyf.len() == 1 {
        return !cands.is_empty();
    }
    for c in cands {
        let Some(d) = l.read(target.row.ks, &c) else { continue };
        let ent: Vec<Vec<Vec<String>>> = keyf.iter().map(|kf| rec::nested(rec::field_slice(&d, kf.pos), kf.shape)).collect();
        let n = ent.iter().map(|e| e.len()).max().unwrap_or(0);
        for j in 0..n {
            let ok = keyf.iter().enumerate().all(|(i, kf)| {
                let have = ent[i].get(j).and_then(|x| x.first()).cloned().unwrap_or_default();
                key_of(kf, &have).is_some() && key_of(kf, &have) == key_of(kf, &parts[i])
            });
            if ok {
                return true;
            }
        }
    }
    false
}

/// Applies the rules of the file's definition to one record. `only_checked` limits the rules
/// to fields marked `checked` (the commit); otherwise every rule of every field is tried.
pub fn check_record(state: &State, meta: &FileMeta, id: &[u8], data: &[u8], l: &mut dyn Lookup, only_checked: bool) -> Vec<Violation> {
    check_record_for(state, meta, id, data, l, only_checked, true)
}

/// As `check_record`; `may_read_own` is whether the writer may read this file: when not, the unique rule's text does not name the other
/// record's id (DF-74, S5).
pub fn check_record_for(state: &State, meta: &FileMeta, id: &[u8], data: &[u8], l: &mut dyn Lookup, only_checked: bool, may_read_own: bool) -> Vec<Violation> {
    let mut out = Vec::new();
    let Some(def) = &meta.def else { return out };
    let ids = String::from_utf8_lossy(id).into_owned();
    for f in &def.fields {
        if only_checked && !f.checked {
            continue;
        }
        if f.is_virtual() || meta.is_encrypted(f.pos) {
            continue;
        }
        let field = rec::field_slice(data, f.pos);
        let leaves = rec::leaves(field, f.shape);
        if f.required && leaves.is_empty() {
            out.push(Violation { field: f.name.clone(), kind: "required", value: String::new(), message: format!("{} {}: {} is required", meta.row.name, ids, f.name) });
        }
        if f.ty == FieldType::Binary {
            continue;
        }
        // an `allowed` list written in ISO (before the stored forms became digits) means the same values
        let allowed_keys: Vec<Option<Vec<u8>>> = f.allowed.iter().map(|a| f.key_input(a)).collect();
        let re = f.regex.as_deref().and_then(|p| text::regex::Regex::new(p).ok());
        for (vi, _si, v) in &leaves {
            if f.ty.validity(v) == Validity::Invalid {
                out.push(Violation { field: f.name.clone(), kind: "invalid", value: v.clone(), message: format!("{} {}: {} holds '{}', which is not a valid {}", meta.row.name, ids, f.name, v, f.ty.name()) });
                continue;
            }
            if !f.allowed.is_empty() {
                let k = key_of(f, v);
                if !allowed_keys.iter().any(|a| a.is_some() && *a == k) {
                    out.push(Violation { field: f.name.clone(), kind: "allowed", value: v.clone(), message: format!("{} {}: {} holds '{}', which is not one of {}", meta.row.name, ids, f.name, v, f.allowed.join(", ")) });
                }
            }
            if let Some(re) = &re {
                if !re.is_match(v) {
                    out.push(Violation { field: f.name.clone(), kind: "pattern", value: v.clone(), message: format!("{} {}: {} holds '{}', which does not match the pattern", meta.row.name, ids, f.name, v) });
                }
            }
            if f.is_ref() && !ref_target_exists(state, l, meta, f, data, *vi, v) {
                let target = f.refspec.as_ref().map(|r| r.file.as_str()).unwrap_or("");
                out.push(Violation { field: f.name.clone(), kind: "missing_ref", value: v.clone(), message: format!("{} {}: {} refers to '{}', which is not in {}", meta.row.name, ids, f.name, v, target) });
            }
        }
        if f.unique {
            let mut seen: Vec<Vec<u8>> = Vec::new();
            for (_, _, v) in &leaves {
                let Some(k) = key_of(f, v) else { continue };
                if seen.contains(&k) {
                    continue;
                }
                seen.push(k.clone());
                let others: Vec<Vec<u8>> = match state.ready_index(&meta.row.name, f.id) {
                    Some(sp) => l.index_ids(sp.ks, &value::valid_entry(&k), 3),
                    None => l
                        .all(meta.row.ks)
                        .into_iter()
                        .filter(|(_, d)| rec::leaves(rec::field_slice(d, f.pos), f.shape).iter().any(|(_, _, x)| key_of(f, x).as_deref() == Some(k.as_slice())))
                        .map(|(i, _)| i)
                        .collect(),
                };
                if let Some(o) = others.iter().find(|o| o.as_slice() != id) {
                    let holder = if may_read_own { String::from_utf8_lossy(o).into_owned() } else { "another record".to_string() };
                    out.push(Violation {
                        field: f.name.clone(),
                        kind: "unique",
                        value: v.clone(),
                        message: format!("{} {}: {} '{}' is already held by {}", meta.row.name, ids, f.name, v, holder),
                    });
                }
            }
        }
    }
    out
}

/// The key values a record offers to refs by key at `f` (its id when the ref is by id).
pub fn referable_values(state: &State, target: &FileMeta, r_key: &[String], id: &[u8], data: &[u8]) -> Vec<String> {
    let _ = state;
    if r_key.is_empty() {
        return vec![String::from_utf8_lossy(id).into_owned()];
    }
    let Some(d) = &target.def else { return Vec::new() };
    let Some(kf) = d.field(&r_key[0]) else { return Vec::new() };
    rec::leaves(rec::field_slice(data, kf.pos), kf.shape).into_iter().map(|(_, _, v)| v).collect()
}

/// Records of other files that refer to `value` of `target` through checked refs. Each is
/// `(file, id, field)`; at most `limit` are returned.
///
/// The referrers the person may read are named (`named`, at most `limit`); that some referrer in a file they may not read exists is
/// only a flag (`hidden`): never its file, id, field or number (DF-74, R2).  Every referrer is still FOUND - the restrict holds.  The
/// scan skips the remaining unreadable files once `hidden` is set (S7), and past `limit` readable referrers it goes on only to look
/// for an unreadable one.
pub struct Referrers {
    pub named: Vec<(String, String, String)>,
    pub hidden: bool,
}

pub fn referrers(state: &State, l: &mut dyn Lookup, target: &FileMeta, id: &[u8], data: &[u8], new: Option<&[u8]>, limit: usize, readable: &dyn Fn(&str) -> bool) -> Referrers {
    let mut out = Referrers { named: Vec::new(), hidden: false };
    for rev in state.reverse_of(&target.row.name) {
        let Some(src) = state.files.get(&rev.file) else { continue };
        let Some(f) = state.field_of(&rev.file, rev.field_id) else { continue };
        if !f.checked {
            continue;
        }
        let Some(r) = &f.refspec else { continue };
        let visible = readable(&rev.file);
        if !visible && out.hidden {
            continue;
        }
        if visible && out.named.len() >= limit {
            continue;
        }
        let keep: Vec<String> = new.map(|n| referable_values(state, target, &r.key, id, n)).unwrap_or_default();
        let values = referable_values(state, target, &r.key, id, data);
        for v in values {
            if keep.contains(&v) {
                continue;
            }
            let key = f.key(&v);
            let Some(k) = key else { continue };
            let want = if visible { limit + 2 } else { 3 };
            let ids: Vec<Vec<u8>> = match state.ready_index(&rev.file, f.id) {
                Some(sp) => l.index_ids(sp.ks, &value::valid_entry(&k), want),
                None => l
                    .all(src.row.ks)
                    .into_iter()
                    .filter(|(_, d)| rec::leaves(rec::field_slice(d, f.pos), f.shape).iter().any(|(_, _, x)| f.key(x).as_deref() == Some(k.as_slice())))
                    .map(|(i, _)| i)
                    .collect(),
            };
            for rid in ids {
                if rev.file == target.row.name && rid.as_slice() == id {
                    continue;
                }
                if !visible {
                    out.hidden = true;
                    break;
                }
                out.named.push((rev.file.clone(), String::from_utf8_lossy(&rid).into_owned(), f.name.clone()));
                if out.named.len() >= limit {
                    break;
                }
            }
            if (!visible && out.hidden) || (visible && out.named.len() >= limit) {
                break;
            }
        }
    }
    out
}

/// A `Lookup` over a transaction session (the commit trigger).
pub struct SessionLookup<'a>(pub &'a mut txn::Session);

impl Lookup for SessionLookup<'_> {
    fn read(&mut self, ks: Keyspace, id: &[u8]) -> Option<Vec<u8>> {
        self.0.read(ks, id).ok().flatten()
    }
    fn index_ids(&mut self, index_ks: Keyspace, entry: &[u8], limit: usize) -> Vec<Vec<u8>> {
        let mut v = self.0.index_lookup(index_ks, entry).unwrap_or_default();
        v.truncate(limit);
        v
    }
    fn all(&mut self, ks: Keyspace) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.0.range(ks, None, None, Direction::Forward, None).unwrap_or_default()
    }
}

/// A `Lookup` over a frozen view (`catalog check`, and the queries).
pub struct ReaderLookup<'a>(pub &'a dyn store::Reader);

impl Lookup for ReaderLookup<'_> {
    fn read(&mut self, ks: Keyspace, id: &[u8]) -> Option<Vec<u8>> {
        self.0.get(ks, id).ok().flatten()
    }
    fn index_ids(&mut self, index_ks: Keyspace, entry: &[u8], limit: usize) -> Vec<Vec<u8>> {
        let prefix = txn::index_prefix(entry);
        let end = store::prefix_end(&prefix);
        let rows = self.0.range(index_ks, Some(&prefix), end.as_deref(), Direction::Forward, Some(limit)).unwrap_or_default();
        rows.into_iter().filter_map(|(k, _)| decode_index_key(&k).map(|(_, id)| id)).collect()
    }
    fn all(&mut self, ks: Keyspace) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.0.range(ks, None, None, Direction::Forward, None).unwrap_or_default()
    }
}

/// Clears whole parallel entries of a group whose ref value was emptied: returns the changed
/// record data, or None when nothing needed clearing.
pub fn clear_group_entries(meta: &FileMeta, old: Option<&[u8]>, data: &[u8]) -> Option<Vec<u8>> {
    let def = meta.def.as_ref()?;
    let old = old?;
    let mut cur = data.to_vec();
    let mut changed = false;
    for f in def.fields.iter().filter(|f| f.is_ref() && f.checked && f.group.is_some() && f.shape != Shape::Single) {
        let g = f.group.as_deref().unwrap_or("");
        let members = def.group_members(g);
        let own = rec::nested(rec::field_slice(&cur, f.pos), f.shape);
        let was = rec::nested(rec::field_slice(old, f.pos), f.shape);
        let mut clear_idx: Vec<usize> = Vec::new();
        for m in &members {
            if m.id == f.id {
                continue;
            }
            let theirs = rec::nested(rec::field_slice(&cur, m.pos), m.shape);
            for (i, v) in theirs.iter().enumerate() {
                let own_empty = own.get(i).is_none_or(|x| x.iter().all(|s| s.is_empty()));
                let was_set = was.get(i).is_some_and(|x| x.iter().any(|s| !s.is_empty()));
                if own_empty && was_set && v.iter().any(|s| !s.is_empty()) && !clear_idx.contains(&i) {
                    clear_idx.push(i);
                }
            }
        }
        if clear_idx.is_empty() {
            continue;
        }
        for m in &members {
            let mut theirs = rec::nested(rec::field_slice(&cur, m.pos), m.shape);
            for &i in &clear_idx {
                if let Some(v) = theirs.get_mut(i) {
                    for s in v.iter_mut() {
                        s.clear();
                    }
                }
            }
            let joined: Vec<String> = theirs.iter().map(|v| v.join("\u{1f}")).collect();
            let text = joined.join("\u{1e}");
            cur = rec::set_field(&cur, m.pos, text.as_bytes());
        }
        changed = true;
    }
    if changed {
        Some(cur)
    } else {
        None
    }
}

/// A number written with exactly `scale` decimals (`5` -> `5.00`); None when it is not a number
/// or has more decimals than the scale.
pub fn with_scale(text: &str, scale: u8) -> Option<String> {
    let n = value::Num::parse(text)?;
    if n.frac.len() > scale as usize {
        return None;
    }
    let c = n.canonical();
    let (int, frac) = c.split_once('.').unwrap_or((c.as_str(), ""));
    Some(if scale == 0 { int.to_string() } else { format!("{}.{:0<w$}", int, frac, w = scale as usize) })
}

/// The record with every leaf value of field `f` that `conv` gives a new text for replaced by it;
/// None when nothing changes.  The shape of the field is kept.
pub fn map_field_leaves(f: &FieldDef, data: &[u8], mut conv: impl FnMut(&str) -> Option<String>) -> Option<Vec<u8>> {
    let field = rec::field_slice(data, f.pos);
    if field.is_empty() {
        return None;
    }
    let nested = rec::nested(field, f.shape);
    let mut changed = false;
    let fixed: Vec<Vec<String>> = nested
        .iter()
        .map(|v| {
            v.iter()
                .map(|x| match conv(x) {
                    Some(n) if !x.is_empty() && n != *x => {
                        changed = true;
                        n
                    }
                    _ => x.clone(),
                })
                .collect()
        })
        .collect();
    if !changed {
        return None;
    }
    let text = match f.shape {
        Shape::Single => fixed.concat().concat(),
        Shape::Multi => fixed.iter().map(|v| v.concat()).collect::<Vec<_>>().join("\u{1e}"),
        Shape::Multi2 => fixed.iter().map(|v| v.join("\u{1f}")).collect::<Vec<_>>().join("\u{1e}"),
    };
    Some(rec::set_field(data, f.pos, text.as_bytes()))
}

/// The record with the values of a fixed-scale number field stored with exactly that scale, and
/// the values of a date, time or datetime field given in the ISO form stored as digits; None when
/// nothing changes.
pub fn normalise_field(f: &FieldDef, data: &[u8]) -> Option<Vec<u8>> {
    match &f.ty {
        FieldType::Number(Some(scale)) => {
            let scale = *scale;
            map_field_leaves(f, data, |x| with_scale(x, scale))
        }
        t if t.is_temporal() => map_field_leaves(f, data, |x| value::from_iso(t, x)),
        _ => None,
    }
}

/// The date, time and datetime fields of one file: what a view of its records converts to the ISO
/// form (the JSON API, `format=csv`) and what input in the ISO form is converted from, so that
/// the stored digits are the only thing kept (storage format 2).
#[derive(Debug, Clone, Default)]
pub struct Temporal {
    fields: Vec<FieldDef>,
}

impl Temporal {
    /// The stored temporal fields of `meta` (encrypted ones too: a view converts after decrypting,
    /// input before sealing).
    pub fn of(meta: &FileMeta) -> Temporal {
        let fields = meta.def.as_ref().map(|d| d.fields.iter().filter(|f| f.ty.is_temporal() && f.pos > 0).cloned().collect()).unwrap_or_default();
        Temporal { fields }
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    fn map(&self, data: &[u8], conv: impl Fn(&FieldType, &str) -> Option<String>) -> Option<Vec<u8>> {
        let mut cur: Option<Vec<u8>> = None;
        for f in &self.fields {
            if let Some(n) = map_field_leaves(f, cur.as_deref().unwrap_or(data), |x| conv(&f.ty, x)) {
                cur = Some(n);
            }
        }
        cur
    }

    /// The record with each valid stored value shown in the ISO form; None when nothing changes.
    /// A value that is not valid is shown as it is.
    pub fn to_iso(&self, data: &[u8]) -> Option<Vec<u8>> {
        self.map(data, value::to_iso)
    }

    /// The record with each value given in the ISO form converted to the stored digits; None when
    /// nothing changes.  A value that is not valid ISO is kept as it was given.
    pub fn from_input(&self, data: &[u8]) -> Option<Vec<u8>> {
        self.map(data, value::from_iso)
    }
}

/// Applies `normalise_field` to every fixed-scale number field marked `checked`.
pub fn normalise_checked(meta: &FileMeta, data: &[u8]) -> Option<Vec<u8>> {
    let def = meta.def.as_ref()?;
    let mut cur: Option<Vec<u8>> = None;
    for f in def.fields.iter().filter(|f| f.checked && !meta.is_encrypted(f.pos)) {
        if let Some(n) = normalise_field(f, cur.as_deref().unwrap_or(data)) {
            cur = Some(n);
        }
    }
    cur
}
