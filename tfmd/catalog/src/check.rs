// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `catalog check FILE`: counts, by field, the values that do not fit their definition
//! (invalid, required but empty, not unique, not allowed, not matching, refs to nothing). It
//! must report zero for a field before that field can be turned `checked`. Also: index
//! verification (every index equals what the records give).

use crate::jx;
use crate::rec;
use crate::rules::{self, ReaderLookup};
use crate::state::{decode_index_key, FileMeta, State};
use crate::{Catalog, Error, FieldDef, Result};
use std::collections::{BTreeMap, BTreeSet};
use store::Direction;
use text::json::Json;

#[derive(Debug, Clone, Default)]
pub struct FieldReport {
    pub field: String,
    pub counts: BTreeMap<&'static str, u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub file: String,
    pub records: u64,
    pub fields: Vec<FieldReport>,
    pub total: u64,
    pub examples: Vec<String>,
    pub notes: Vec<String>,
}

impl Report {
    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("file", jx::s(&self.file)),
            ("records", jx::n(self.records)),
            ("violations", jx::n(self.total)),
            (
                "fields",
                Json::Arr(
                    self.fields
                        .iter()
                        .map(|f| {
                            let counts: Vec<(&str, Json)> = f.counts.iter().map(|(k, v)| (*k, jx::n(*v))).collect();
                            jx::obj(vec![("field", jx::s(&f.field)), ("counts", jx::obj(counts))])
                        })
                        .collect(),
                ),
            ),
            ("examples", jx::arr_s(self.examples.iter().map(|s| s.as_str()))),
            ("notes", jx::arr_s(self.notes.iter().map(|s| s.as_str()))),
        ])
    }

    pub fn text(&self) -> String {
        let mut o = format!("catalog check {}: {} record(s), {} violation(s)\n", self.file, self.records, self.total);
        for f in &self.fields {
            let parts: Vec<String> = f.counts.iter().map(|(k, v)| format!("{} {}", v, k)).collect();
            o.push_str(&format!("  {}: {}\n", f.field, parts.join(", ")));
        }
        for e in &self.examples {
            o.push_str(&format!("  e.g. {}\n", e));
        }
        for n in &self.notes {
            o.push_str(&format!("  note: {}\n", n));
        }
        o
    }
}

fn check(state: &State, r: &dyn store::Rd, meta: &FileMeta, only: Option<&FieldDef>, max_examples: usize) -> Result<Report> {
    let mut rep = Report { file: meta.row.name.clone(), ..Report::default() };
    if meta.def.is_none() {
        rep.notes.push("the file has no definition: nothing to check".into());
    }
    let mut by_field: BTreeMap<String, BTreeMap<&'static str, u64>> = BTreeMap::new();
    let mut l = ReaderLookup(r);
    let mut from: Option<Vec<u8>> = None;
    loop {
        let page = r.range(meta.row.ks, from.as_deref(), None, Direction::Forward, Some(10_000))?;
        if page.is_empty() {
            break;
        }
        for (id, data) in &page {
            rep.records += 1;
            // a money field's currency field: a non-empty value that is not a currency code is counted (names table M11, clarification
            // 5); an encrypted one is never read (no oracle on encrypted content), and a check of one field leaves it out
            if only.is_none() {
                if let Some(def) = &meta.def {
                    let mut counted: Vec<u32> = Vec::new();
                    for f in def.fields.iter().filter(|f| f.currency_field.is_some()) {
                        let Some(cf) = f.currency_field.as_deref().and_then(|n| def.field(n)) else { continue };
                        if cf.is_virtual() || meta.is_encrypted(cf.pos) || counted.contains(&cf.id) {
                            continue;
                        }
                        counted.push(cf.id);
                        for (_, _, v) in rec::leaves(rec::field_slice(data, cf.pos), cf.shape) {
                            if !v.is_empty() && !locales::is_currency(&v.to_ascii_uppercase()) {
                                *by_field.entry(f.name.clone()).or_default().entry("currency_not_code").or_default() += 1;
                                rep.total += 1;
                                if rep.examples.len() < max_examples {
                                    rep.examples.push(format!("{} {}: {} holds '{}', which is not an ISO 4217 currency code", meta.row.name, String::from_utf8_lossy(id), cf.name, v));
                                }
                            }
                        }
                    }
                }
            }
            // an encrypted field's value that is not sealed (DF-4: an earlier command-line BASIC stored it as written): counted, never shown
            if let Some(def) = &meta.def {
                for f in def.fields.iter().filter(|f| f.pos >= 1 && !f.is_virtual() && meta.is_encrypted(f.pos) && only.map_or(true, |o| o.name == f.name)) {
                    for (_, _, v) in rec::leaves(rec::field_slice(data, f.pos), f.shape) {
                        if !record::enc::is_encrypted(v.as_bytes()) {
                            *by_field.entry(f.name.clone()).or_default().entry("unsealed").or_default() += 1;
                            rep.total += 1;
                            if rep.examples.len() < max_examples {
                                rep.examples.push(format!("{} {}: {} is an encrypted field and holds a value that is not sealed (stored by an earlier version); set it again through the API as a person who may decrypt it", meta.row.name, String::from_utf8_lossy(id), f.name));
                            }
                        }
                    }
                }
            }
            for v in rules::check_record(state, meta, id, data, &mut l, false) {
                if only.is_some_and(|f| f.name != v.field) {
                    continue;
                }
                *by_field.entry(v.field.clone()).or_default().entry(v.kind).or_default() += 1;
                rep.total += 1;
                if rep.examples.len() < max_examples {
                    rep.examples.push(v.message);
                }
            }
        }
        let mut last = page.last().expect("not empty").0.clone();
        last.push(0);
        from = Some(last);
        if page.len() < 10_000 {
            break;
        }
    }
    rep.fields = by_field.into_iter().map(|(field, counts)| FieldReport { field, counts }).collect();
    Ok(rep)
}

/// Checks one field of a file against its whole definition.
pub fn check_field(state: &State, r: &dyn store::Rd, meta: &FileMeta, f: &FieldDef) -> Result<Report> {
    check(state, r, meta, Some(f), 5)
}

impl Catalog {
    /// `catalog check FILE`.
    pub fn check_file(&self, file: &str) -> Result<Report> {
        let st = self.state();
        let meta = match st.file(file) {
            Ok(Some(m)) => m.clone(),
            Ok(None) => return Err(Error::NotFound(format!("there is no file {}", file))),
            Err(n) => return Err(Error::Invalid(format!("{} names several files ({})", file, n.join(", ")))),
        };
        let snap = self.db.store().snapshot()?;
        check(&st, &snap.as_ref(), &meta, None, 10)
    }

    /// `db check-ids`: the record ids of every file that are not in NFC (stored before ids were
    /// normalised, or written around the API) or that break the id rules.  Nothing is renamed:
    /// a stored id is found by either spelling, and renaming one is `catalog rename-id`.
    /// One line per id: `FILE: id "..." ...`.
    pub fn check_ids(&self) -> Result<Vec<String>> {
        let st = self.state();
        let snap = self.db.store().snapshot()?;
        let mut out = Vec::new();
        for (name, meta) in &st.files {
            let mut from: Option<Vec<u8>> = None;
            loop {
                let page = snap.range(meta.row.ks, from.as_deref(), None, Direction::Forward, Some(10_000))?;
                for (id, _) in &page {
                    let Ok(text) = std::str::from_utf8(id) else {
                        out.push(format!("{}: id {:?} breaks the id rules: a record id is text (UTF-8)", name, String::from_utf8_lossy(id)));
                        continue;
                    };
                    // the one id rule (`idrule`), whatever the spelling; the NFC form is reported beside it
                    if let Err(e) = crate::idrule::check(text) {
                        out.push(format!("{}: id {:?} breaks the id rules: {}", name, text, e));
                    } else {
                        let nfc = text::normalize::nfc(text);
                        if nfc != text {
                            out.push(format!("{}: id {:?} is not in NFC form (the NFC spelling is {:?}); it is still found by either spelling", name, text, nfc));
                        }
                    }
                }
                if page.len() < 10_000 {
                    break;
                }
                let mut last = page.last().expect("not empty").0.clone();
                last.push(0);
                from = Some(last);
            }
        }
        Ok(out)
    }

    /// Compares every index of a file with what its records give. Returns the differences
    /// (empty: the indexes are exactly right).
    pub fn verify_indexes(&self, file: &str) -> Result<Vec<String>> {
        let st = self.state();
        let Some(meta) = st.files.get(file) else { return Err(Error::NotFound(file.to_string())) };
        let snap = self.db.store().snapshot()?;
        let mut out = Vec::new();
        if crate::state::read_index_format(&snap.as_ref())? < crate::state::INDEX_FORMAT && st.index_specs(file).iter().any(|i| crate::state::is_text_keyed(&i.ty)) {
            out.push("the text indexes are in the old key format (byte order, before the Unicode collation); opening the database with this version rebuilds them".to_string());
        }
        for spec in st.index_specs(file) {
            let mut want: BTreeSet<Vec<u8>> = BTreeSet::new();
            for (id, data) in snap.range(meta.row.ks, None, None, Direction::Forward, None)? {
                for e in crate::state::index_values_for(&spec, &id, &data) {
                    want.insert(txn::index_key(&e, &id));
                }
            }
            let have: BTreeSet<Vec<u8>> = snap.range(spec.ks, None, None, Direction::Forward, None)?.into_iter().map(|(k, _)| k).collect();
            if spec.state == crate::IndexState::Ready && want != have {
                let missing = want.difference(&have).count();
                let extra = have.difference(&want).count();
                out.push(format!("index of field {} differs: {} missing, {} extra", spec.field_id, missing, extra));
            }
            for k in &have {
                if decode_index_key(k).is_none() {
                    out.push(format!("index of field {} holds a key that is not an index key", spec.field_id));
                    break;
                }
            }
        }
        Ok(out)
    }
}
