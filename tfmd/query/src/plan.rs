// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The fixed-rule planner (query design section 6): no optimiser, no statistics.
//!
//! 1. an equality (or IN, or IS INVALID) on an indexed field;
//! 2. the narrowest indexed range, by a capped count probe of each candidate range;
//! 3. a relationship index from the side whose probe is smaller;
//! 4. else a scan.
//!
//! An index only NARROWS: every candidate is checked against the whole condition, so the
//! answer is the same with or without an index. `EXPLAIN` shows what was chosen and the probes.

use crate::eval::Run;
use crate::error::QResult;
use crate::resolve::*;
use catalog::jx;
use catalog::rules::Lookup;
use catalog::value::{self, FieldType};
use catalog::{decode_index_key, IndexSpec};
use std::ops::Bound;
use store::Direction;
use text::json::Json;

pub enum Cands {
    All,
    /// Visit these ids, in this order.
    Ids(std::sync::Arc<Vec<Vec<u8>>>),
}

#[derive(Debug, Clone)]
pub struct AccessInfo {
    pub kind: &'static str,
    pub field: String,
    pub probe: usize,
    pub capped: bool,
    pub chosen: bool,
    pub note: String,
}

#[derive(Debug, Clone, Default)]
pub struct PlanInfo {
    pub strategy: String,
    pub file: String,
    pub accesses: Vec<AccessInfo>,
    pub base_probe: Option<usize>,
    pub base_capped: bool,
    pub notes: Vec<String>,
    pub sorted: bool,
    /// The plan is a scan, because of a condition or a sort no index serves, of a file of more than `large_records` records (names row 133).
    pub large: bool,
    /// What each partner of a same-key set is read by: `{"kind": "same_key", "member", "file", "read": "key" | "index"}` (round C-SK, K13).
    pub steps: Vec<Json>,
}

fn path_hops(p: &RPath, out: &mut Vec<Hop>) {
    out.extend(p.hops.iter().cloned());
}

fn cond_hops(c: &RCond, out: &mut Vec<Hop>) {
    match c {
        RCond::And(v) | RCond::Or(v) => v.iter().for_each(|x| cond_hops(x, out)),
        RCond::Not(x) => cond_hops(x, out),
        RCond::Test(t) => {
            path_hops(t.expr.path(), out);
            if let ROp::CmpField(_, right, _) = &t.op {
                path_hops(right.path(), out);
            }
        }
        RCond::Group { hops, cond, .. } => {
            out.extend(hops.iter().cloned());
            cond_hops(cond, out);
        }
        RCond::Rows { cond, .. } => cond_hops(cond, out),
    }
}

/// The same-key steps a query takes, once for each member it reaches (from the file it reaches it from).
fn same_key_steps(rq: &Resolved) -> Vec<Json> {
    let mut hops: Vec<Hop> = Vec::new();
    for c in &rq.columns {
        if let Some(e) = &c.expr {
            path_hops(e.path(), &mut hops);
        }
    }
    if let Some(c) = &rq.select {
        cond_hops(c, &mut hops);
    }
    for w in &rq.when {
        cond_hops(&w.cond, &mut hops);
    }
    for s in rq.sort.iter().chain(rq.breaks.iter()) {
        if let Some(e) = &s.expr {
            path_hops(e.path(), &mut hops);
        }
    }
    for (e, _, _) in &rq.per {
        if let Some(e) = e {
            path_hops(e.path(), &mut hops);
        }
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for h in &hops {
        if let Hop::SameKey { from, name, file, by, .. } = h {
            if seen.iter().any(|(f, n)| f == from && n == name) {
                continue;
            }
            seen.push((from.clone(), name.clone()));
            out.push(jx::obj(vec![("kind", jx::s("same_key")), ("member", jx::s(name)), ("file", jx::s(file)), ("read", jx::s(if by.is_some() { "index" } else { "key" }))]));
        }
    }
    out
}

impl PlanInfo {
    pub fn to_json(&self) -> Json {
        let acc: Vec<Json> = self
            .accesses
            .iter()
            .map(|a| {
                jx::obj(vec![
                    ("kind", jx::s(a.kind)),
                    ("field", jx::s(&a.field)),
                    ("probe", jx::n(a.probe as u64)),
                    ("probe_capped", jx::b(a.capped)),
                    ("chosen", jx::b(a.chosen)),
                    ("note", jx::s(&a.note)),
                ])
            })
            .collect();
        let mut doc = jx::obj(vec![
            ("file", jx::s(&self.file)),
            ("strategy", jx::s(&self.strategy)),
            ("candidates", Json::Arr(acc)),
            ("base_file_probe", self.base_probe.map_or(Json::Null, |n| jx::n(n as u64))),
            ("base_file_probe_capped", jx::b(self.base_capped)),
            ("every_candidate_rechecked", jx::b(true)),
            ("materialised_sort", jx::b(self.sorted)),
            ("notes", jx::arr_s(self.notes.iter().map(|s| s.as_str()))),
        ]);
        if let (Json::Obj(items), false) = (&mut doc, self.steps.is_empty()) {
            items.push(("steps".to_string(), Json::Arr(self.steps.clone())));
        }
        doc
    }
}

enum Acc {
    Keys(Vec<Vec<u8>>),
    Range(Bound<Vec<u8>>, Bound<Vec<u8>>),
    Invalid,
    /// Records of the base file named by the ids of another file's matching records.
    ViaFwd { target_acc: Box<Acc>, target_spec: IndexSpec, source: IndexSpec },
    ViaRev { src_acc: Box<Acc>, src_spec: IndexSpec, src_ks: u32, ref_pos: u32, ref_shape: catalog::Shape },
    IdKeys(Vec<Vec<u8>>),
    /// Entries (keyed hashes) of a blind index on an encrypted field.
    Blind(Vec<Vec<u8>>),
}

struct Cand {
    acc: Acc,
    spec: Option<IndexSpec>,
    kind: &'static str,
    field: String,
    rel: bool,
}

fn flatten(c: &RCond, out: &mut Vec<RCond>) {
    match c {
        RCond::And(v) => v.iter().for_each(|x| flatten(x, out)),
        other => out.push(other.clone()),
    }
}

impl Run<'_> {
    fn index_scan(&self, spec: &IndexSpec, lo: &Bound<Vec<u8>>, hi: &Bound<Vec<u8>>, limit: Option<usize>) -> QResult<Vec<Vec<u8>>> {
        let from = match lo {
            Bound::Unbounded => vec![value::SECTION_VALID],
            Bound::Included(k) => txn::index_prefix(&value::valid_entry(k)),
            Bound::Excluded(k) => store::prefix_end(&txn::index_prefix(&value::valid_entry(k))).unwrap_or_else(|| vec![0xFF]),
        };
        let to = match hi {
            Bound::Unbounded => vec![value::SECTION_INVALID],
            Bound::Included(k) => store::prefix_end(&txn::index_prefix(&value::valid_entry(k))).unwrap_or_else(|| vec![0xFF]),
            Bound::Excluded(k) => txn::index_prefix(&value::valid_entry(k)),
        };
        let rows = self.r.range(spec.ks, Some(&from), Some(&to), Direction::Forward, limit)?;
        Ok(rows.into_iter().filter_map(|(k, _)| decode_index_key(&k).map(|(_, id)| id)).collect())
    }

    fn acc_ids(&self, acc: &Acc, spec: &IndexSpec, limit: Option<usize>) -> QResult<Vec<Vec<u8>>> {
        match acc {
            Acc::Keys(keys) => {
                let mut out = Vec::new();
                let mut l = catalog::rules::ReaderLookup(self.r);
                for k in keys {
                    let rem = limit.map(|n| n.saturating_sub(out.len()));
                    if rem == Some(0) {
                        break;
                    }
                    out.extend(l.index_ids(spec.ks, &value::valid_entry(k), rem.unwrap_or(usize::MAX / 2)));
                }
                Ok(out)
            }
            Acc::Blind(entries) => {
                let mut out = Vec::new();
                let mut l = catalog::rules::ReaderLookup(self.r);
                for e in entries {
                    let rem = limit.map(|n| n.saturating_sub(out.len()));
                    if rem == Some(0) {
                        break;
                    }
                    out.extend(l.index_ids(spec.ks, e, rem.unwrap_or(usize::MAX / 2)));
                }
                Ok(out)
            }
            Acc::Range(lo, hi) => self.index_scan(spec, lo, hi, limit),
            Acc::Invalid => {
                let from = vec![value::SECTION_INVALID];
                let to = vec![value::SECTION_INVALID + 1];
                let rows = self.r.range(spec.ks, Some(&from), Some(&to), Direction::Forward, limit)?;
                Ok(rows.into_iter().filter_map(|(k, _)| decode_index_key(&k).map(|(_, id)| id)).collect())
            }
            Acc::IdKeys(ids) => Ok(ids.clone()),
            Acc::ViaFwd { target_acc, target_spec, source, .. } => {
                // Matching target records -> the records of this file whose ref names them.
                let tids = self.acc_ids(target_acc, target_spec, limit)?;
                let mut out = Vec::new();
                let mut l = catalog::rules::ReaderLookup(self.r);
                for t in tids {
                    out.extend(l.index_ids(source.ks, &value::valid_entry(&source.ty.key_n(&String::from_utf8_lossy(&t), source.ci, source.natural).unwrap_or_default()), usize::MAX / 2));
                }
                Ok(out)
            }
            Acc::ViaRev { src_acc, src_spec, src_ks, ref_pos, ref_shape } => {
                // Matching source records -> the ids their ref field holds.
                let sids = self.acc_ids(src_acc, src_spec, limit)?;
                let mut out = Vec::new();
                for sid in sids {
                    if let Some(d) = self.r.get(*src_ks, &sid)? {
                        for (_, _, v) in catalog::rec::leaves(catalog::rec::field_slice(&d, *ref_pos), *ref_shape) {
                            out.push(v.into_bytes());
                        }
                    }
                }
                Ok(out)
            }
        }
    }

    fn probe(&self, c: &Cand) -> QResult<(usize, bool)> {
        let cap = self.limits.probe_cap;
        let ids = match (&c.spec, &c.acc) {
            (Some(spec), acc) => self.acc_ids(acc, spec, Some(cap + 1))?,
            (None, Acc::IdKeys(v)) => v.clone(),
            _ => Vec::new(),
        };
        Ok((ids.len().min(cap), ids.len() > cap))
    }

    fn collect(&self, rq: &Resolved) -> Vec<Cand> {
        let Some(sel) = &rq.select else { return Vec::new() };
        let mut conj = Vec::new();
        flatten(sel, &mut conj);
        let mut out = Vec::new();
        for c in &conj {
            // Through one reverse relationship, one related record satisfying a test on an
            // indexed field: drive from the related file.
            if let RCond::Group { hops, cond, .. } = c {
                if let [Hop::Rev { field, spec, ks, file, .. }] = hops.as_slice() {
                    let mut inner = Vec::new();
                    flatten(cond, &mut inner);
                    for ic in &inner {
                        let RCond::Test(t) = ic else { continue };
                        let RExpr::Path(p) = &t.expr else { continue };
                        let Last::Field { field_id: Some(fid), value_pos: None, .. } = &p.last else { continue };
                        if !p.hops.is_empty() || p.masked() || p.encrypted() || !spec.key.is_empty() || !matches!(t.quant, crate::ast::Quant::Any) {
                            continue;
                        }
                        let Some(src_spec) = self.st.ready_index(file, *fid) else { continue };
                        let a = match &t.op {
                            ROp::Cmp(Cmp::Eq, l) => Some(Acc::Keys(vec![l.key.clone()])),
                            ROp::In(list) => Some(Acc::Keys(list.iter().map(|l| l.key.clone()).collect())),
                            ROp::Cmp(Cmp::Lt, l) => Some(Acc::Range(Bound::Unbounded, Bound::Excluded(l.key.clone()))),
                            ROp::Cmp(Cmp::Le, l) => Some(Acc::Range(Bound::Unbounded, Bound::Included(l.key.clone()))),
                            ROp::Cmp(Cmp::Gt, l) => Some(Acc::Range(Bound::Excluded(l.key.clone()), Bound::Unbounded)),
                            ROp::Cmp(Cmp::Ge, l) => Some(Acc::Range(Bound::Included(l.key.clone()), Bound::Unbounded)),
                            ROp::Between(x, y) => Some(Acc::Range(Bound::Included(x.key.clone()), Bound::Included(y.key.clone()))),
                            _ => None,
                        };
                        if let Some(a) = a {
                            out.push(Cand {
                                acc: Acc::ViaRev { src_acc: Box::new(a), src_spec: src_spec.clone(), src_ks: *ks, ref_pos: field.pos, ref_shape: field.shape },
                                spec: Some(src_spec),
                                kind: "relationship",
                                field: format!("{}->{}", file, p.text),
                                rel: true,
                            });
                            break;
                        }
                    }
                }
                continue;
            }
            let RCond::Test(t) = c else { continue };
            let RExpr::Path(p) = &t.expr else { continue };
            if p.masked() {
                continue;
            }
            if !matches!(t.quant, crate::ast::Quant::Any) || t.natural_leaf {
                continue;
            }
            // An encrypted field the caller may decrypt: equality through its blind index.
            if p.encrypted() {
                if !p.hops.is_empty() {
                    continue;
                }
                let Last::Field { field_id: Some(fid), value_pos: None, .. } = &p.last else { continue };
                let Some(spec) = self.st.ready_index(&rq.file, *fid) else { continue };
                let Some(bk) = spec.blind.as_ref() else { continue };
                let entries: Option<Vec<Vec<u8>>> = match &t.op {
                    // every generation the database may read: while a key rotation re-seals the values both generations' entries exist
                    ROp::Cmp(Cmp::Eq, l) => Some(catalog::blind_entries(bk, &l.key)),
                    ROp::In(list) => Some(list.iter().flat_map(|l| catalog::blind_entries(bk, &l.key)).collect()),
                    _ => None,
                };
                if let Some(e) = entries {
                    out.push(Cand { acc: Acc::Blind(e), spec: Some(spec), kind: "equality", field: format!("{} (blind index)", p.text), rel: false });
                }
                continue;
            }
            // A direct field of the base file.
            if p.hops.is_empty() {
                match &p.last {
                    Last::Field { field_id: Some(fid), value_pos: None, .. } => {
                        let Some(spec) = self.st.ready_index(&rq.file, *fid) else { continue };
                        let name = p.text.clone();
                        let acc = match &t.op {
                            ROp::Cmp(Cmp::Eq, l) => Some((Acc::Keys(vec![l.key.clone()]), "equality")),
                            ROp::In(list) => Some((Acc::Keys(list.iter().map(|l| l.key.clone()).collect()), "equality")),
                            ROp::IsInvalid => Some((Acc::Invalid, "invalid")),
                            ROp::Cmp(Cmp::Lt, l) => Some((Acc::Range(Bound::Unbounded, Bound::Excluded(l.key.clone())), "range")),
                            ROp::Cmp(Cmp::Le, l) => Some((Acc::Range(Bound::Unbounded, Bound::Included(l.key.clone())), "range")),
                            ROp::Cmp(Cmp::Gt, l) => Some((Acc::Range(Bound::Excluded(l.key.clone()), Bound::Unbounded), "range")),
                            ROp::Cmp(Cmp::Ge, l) => Some((Acc::Range(Bound::Included(l.key.clone()), Bound::Unbounded), "range")),
                            ROp::Between(a, b) => Some((Acc::Range(Bound::Included(a.key.clone()), Bound::Included(b.key.clone())), "range")),
                            _ => None,
                        };
                        if let Some((acc, kind)) = acc {
                            out.push(Cand { acc, spec: Some(spec), kind, field: name, rel: false });
                        }
                    }
                    Last::Id => {
                        if rq.id_type == FieldType::Text && !p.ci {
                            let ids: Option<Vec<Vec<u8>>> = match &t.op {
                                // the id is the literal's text (a text key is a collation key, which is
                                // one-way); either spelling of it is found when the record is read
                                ROp::Cmp(Cmp::Eq, l) => Some(vec![l.text.as_bytes().to_vec()]),
                                ROp::In(list) => Some(list.iter().map(|l| l.text.as_bytes().to_vec()).collect()),
                                _ => None,
                            };
                            if let Some(ids) = ids {
                                out.push(Cand { acc: Acc::IdKeys(ids), spec: None, kind: "id", field: "ID".into(), rel: false });
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // Through one forward relationship by id: drive from the target.
            if p.hops.len() == 1 {
                if let Hop::Fwd { field, spec, target, .. } = &p.hops[0] {
                    if !spec.key.is_empty() || field.checked && false {
                        continue;
                    }
                    let Last::Field { field_id: Some(tfid), value_pos: None, .. } = &p.last else { continue };
                    let Some(source) = self.st.ready_index(&rq.file, field.id) else { continue };
                    let Some(target_spec) = self.st.ready_index(target, *tfid) else { continue };
                    let inner = match &t.op {
                        ROp::Cmp(Cmp::Eq, l) => Some(Acc::Keys(vec![l.key.clone()])),
                        ROp::In(list) => Some(Acc::Keys(list.iter().map(|l| l.key.clone()).collect())),
                        ROp::Cmp(Cmp::Lt, l) => Some(Acc::Range(Bound::Unbounded, Bound::Excluded(l.key.clone()))),
                        ROp::Cmp(Cmp::Le, l) => Some(Acc::Range(Bound::Unbounded, Bound::Included(l.key.clone()))),
                        ROp::Cmp(Cmp::Gt, l) => Some(Acc::Range(Bound::Excluded(l.key.clone()), Bound::Unbounded)),
                        ROp::Cmp(Cmp::Ge, l) => Some(Acc::Range(Bound::Included(l.key.clone()), Bound::Unbounded)),
                        ROp::Between(a, b) => Some(Acc::Range(Bound::Included(a.key.clone()), Bound::Included(b.key.clone()))),
                        _ => None,
                    };
                    if let Some(inner) = inner {
                        out.push(Cand {
                            acc: Acc::ViaFwd { target_acc: Box::new(inner), target_spec: target_spec.clone(), source },
                            spec: Some(target_spec),
                            kind: "relationship",
                            field: p.text.clone(),
                            rel: true,
                        });
                    }
                }
            }
        }
        out
    }

    /// Whether a scan of the base file is a LARGE one (names rows 133, 135 and clarification (e)): the query has a condition, or a sort that
    /// the key order does not give (the id), and the file holds more than `large_records` records.  The records are counted by a key probe
    /// of the base file, extended from the planner's own cap to `large_records` + 1 and read a page at a time, so nothing big is held.
    fn scan_is_large(&self, rq: &Resolved) -> QResult<bool> {
        let by_id = |s: &RSort| match &s.expr {
            None => true,
            Some(RExpr::Path(p)) => p.hops.is_empty() && matches!(p.last, Last::Id),
            Some(_) => false,
        };
        if rq.select.is_none() && rq.sort.iter().all(by_id) {
            return Ok(false);
        }
        let big = self.limits.large_records;
        let mut seen = 0usize;
        let mut from: Option<Vec<u8>> = None;
        loop {
            let want = (big + 1 - seen).min(5000);
            let page = self.r.range(rq.ks, from.as_deref(), None, Direction::Forward, Some(want))?;
            seen += page.len();
            if seen > big {
                return Ok(true);
            }
            if page.len() < want {
                return Ok(false);
            }
            let mut last = page.last().expect("a full page").0.clone();
            last.push(0);
            from = Some(last);
        }
    }

    /// Picks the candidate ids. `explicit` (typed ids or a list) overrides the planner.
    pub fn plan(&self, rq: &Resolved, explicit: Option<std::sync::Arc<Vec<Vec<u8>>>>) -> QResult<(Cands, PlanInfo)> {
        let mut info = PlanInfo { file: rq.file.clone(), sorted: !rq.sort.is_empty() || rq.verb.aggregates(), steps: same_key_steps(rq), ..PlanInfo::default() };
        if let Some(ids) = explicit {
            info.strategy = "ids".into();
            info.notes.push("the query names its records (ids typed or a select list); selection clauses still apply to each".into());
            return Ok((Cands::Ids(ids), info));
        }
        if !self.use_indexes {
            info.strategy = "scan".into();
            info.notes.push("indexes were switched off for this run".into());
            info.large = self.scan_is_large(rq)?;
            return Ok((Cands::All, info));
        }
        let cands = self.collect(rq);
        // Probe each candidate (capped), the base file too.
        let cap = self.limits.probe_cap;
        let mut probes: Vec<(usize, bool)> = Vec::new();
        for c in &cands {
            probes.push(self.probe(c)?);
        }
        let base = self.r.range(rq.ks, None, None, Direction::Forward, Some(cap + 1))?.len();
        info.base_probe = Some(base.min(cap));
        info.base_capped = base > cap;
        let mut choice: Option<usize> = None;
        // Rule 1: the smallest equality (or IS INVALID, or id) candidate.
        for (i, c) in cands.iter().enumerate() {
            if matches!(c.kind, "equality" | "invalid" | "id") && choice.is_none_or(|j| probes[i].0 < probes[j].0) {
                choice = Some(i);
            }
        }
        // Rule 2: the narrowest range that is narrow.
        if choice.is_none() {
            for (i, c) in cands.iter().enumerate() {
                // A range is worth an index only when it holds at most half the file.
                let narrow = info.base_capped || probes[i].0 * 2 <= info.base_probe.unwrap_or(0);
                if c.kind == "range" && !probes[i].1 && narrow && choice.is_none_or(|j| probes[i].0 < probes[j].0) {
                    choice = Some(i);
                }
            }
        }
        // Rule 3: a relationship from the side whose probe is smaller.
        if choice.is_none() {
            for (i, c) in cands.iter().enumerate() {
                if c.rel && !probes[i].1 && (probes[i].0 < info.base_probe.unwrap_or(0) || !info.base_capped && probes[i].0 < base) && choice.is_none_or(|j| probes[i].0 < probes[j].0) {
                    choice = Some(i);
                }
            }
        }
        for (i, c) in cands.iter().enumerate() {
            info.accesses.push(AccessInfo {
                kind: c.kind,
                field: c.field.clone(),
                probe: probes[i].0,
                capped: probes[i].1,
                chosen: choice == Some(i),
                note: match (c.kind, probes[i].1) {
                    ("range", true) => "too wide: more than the probe cap".into(),
                    ("relationship", _) => "driven from the related file's index".into(),
                    _ => String::new(),
                },
            });
        }
        let Some(i) = choice else {
            info.strategy = "scan".into();
            info.notes.push(if cands.is_empty() { "no indexed condition: scan of the file".into() } else { "no candidate narrower than the file: scan".into() });
            // the probe already knows a small file (not capped, and no more than `large_records`): only a bigger one is counted further
            info.large = (info.base_capped || info.base_probe.unwrap_or(0) > self.limits.large_records) && self.scan_is_large(rq)?;
            return Ok((Cands::All, info));
        };
        let c = &cands[i];
        let mut ids = match (&c.spec, &c.acc) {
            (Some(spec), acc) => self.acc_ids(acc, spec, None)?,
            (None, Acc::IdKeys(v)) => v.clone(),
            _ => Vec::new(),
        };
        self.index_used.borrow_mut().push(c.field.clone());
        ids.sort();
        ids.dedup();
        info.strategy = if c.rel { "relationship index".into() } else { "index".into() };
        info.notes.push(format!("{} on {} gave {} candidate(s)", c.kind, c.field, ids.len()));
        Ok((Cands::Ids(std::sync::Arc::new(ids)), info))
    }
}
