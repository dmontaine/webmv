// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog (query design sections 1-3): files and fields described by name (a position is
//! given to a field, the next free one, unless the data already has a layout), types with stored
//! forms, typed indexes, relationships with mandatory reverse names, rules applied only when
//! `checked`, integrity at commit, transactional audited changes, and `catalog check`.
//!
//! Definitions are DESCRIPTIONS: a file works without one (fields are `F1`, `F2`...).  A file is
//! ONE `file/1` record in the `FILES` keyspace (`filerec`): its name, keyspace and flags, and
//! its description when it has one.

pub mod change;
pub mod check;
pub mod computed;
pub mod filerec;
pub mod health;
pub mod idrule;
pub mod jx;
pub mod legacy;
pub mod model;
pub mod rec;
pub mod rules;
pub mod samekey;
pub mod schema;
pub mod state;
pub mod suggest;
pub mod value;

use std::fmt;
use std::sync::{Arc, RwLock};
use txn::{Change, IndexDef, Session, Trigger, TxnError};

pub use model::{Computed, FieldDef, FileDef, GroupDef, IndexState, RefSpec, Shape};
pub use state::{blind_entries, blind_entry, blind_entry_gen, decode_index_key, index_ks, index_values, index_values_for, index_values_try, BlindKeys, FieldKeys, FileMeta, FileRow, IndexSpec, Rev, State};
pub use value::{FieldType, Validity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Store(store::Error),
    Txn(TxnError),
    /// The change asked for is not acceptable; the message says why.
    Invalid(String),
    NotFound(String),
    Exists(String),
    /// Natural numeric order was asked for on a field that is not text (`catalog.natural_not_text`).
    NaturalNotText(String),
    /// A guard refused the change (it would break the live deployment); the text is the reason,
    /// a JSON document of what breaks.
    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Store(e) => write!(f, "{}", e),
            Error::Txn(e) => write!(f, "{}", e),
            Error::Invalid(m) | Error::NotFound(m) | Error::Exists(m) | Error::NaturalNotText(m) | Error::Refused(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<store::Error> for Error {
    fn from(e: store::Error) -> Self {
        Error::Store(e)
    }
}
impl From<TxnError> for Error {
    fn from(e: TxnError) -> Self {
        Error::Txn(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

type Cell = Arc<RwLock<Arc<State>>>;

/// The catalog of one open database: the loaded state, kept current by the changes made
/// through it, with its indexes and integrity triggers installed in the transaction layer.
pub struct Catalog {
    pub(crate) db: Arc<txn::Database>,
    cell: Cell,
    /// Catalog changes take turns.
    pub(crate) change_lock: std::sync::Mutex<()>,
    /// Records indexed so far by the index build in progress (for a progress display).
    pub progress: std::sync::atomic::AtomicU64,
    /// The keys of encrypted fields, when this process holds them.
    pub(crate) keys: FieldKeys,
    /// Stored computed fields (file, field id) whose values the change in progress must fill.
    pub(crate) backfill: std::sync::Mutex<Vec<(String, u32)>>,
    /// Phase 2 of a rekey is running: no change adds or removes encryption or changes a key id (`backup.busy`).
    pub(crate) encryption_frozen: std::sync::atomic::AtomicBool,
    /// A number for this open catalog, unique in the process: the evaluator of computed fields
    /// keeps one program set per scope (one per database).
    pub scope: u64,
    /// What opening the database did that a person should know (the text indexes rebuilt for the
    /// current key format); each line was also written to standard error.
    pub notices: std::sync::Mutex<Vec<String>>,
    /// The most members a same-key set may have (the system setting `same_key_members`; the server sets it before a change).
    pub same_key_max: std::sync::atomic::AtomicU64,
    /// What the same-key change in progress would break among the catalog's formulas, and a rule of its own it breaks: both told when
    /// it commits, after the live deployment's guard has had its say.
    pub(crate) sk_breaks: std::sync::Mutex<Vec<text::json::Json>>,
    pub(crate) sk_rule: std::sync::Mutex<Option<String>>,
    /// Bumped by every installed state (DF-8, V2): a run's cached view of a file is as current as the generation it was taken at.
    pub(crate) generation: std::sync::atomic::AtomicU64,
}

static NEXT_SCOPE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Catalog {
    /// Loads the catalog of the database and installs its indexes and triggers.
    pub fn attach(db: &Arc<txn::Database>) -> Result<Arc<Catalog>> {
        Catalog::attach_with(db, FieldKeys::default())
    }

    /// As `attach`, with the keys of encrypted fields (an index on one is kept with them).
    pub fn attach_with(db: &Arc<txn::Database>, keys: FieldKeys) -> Result<Arc<Catalog>> {
        let st = State::load(&db.store().as_ref())?;
        let c = Arc::new(Catalog {
            db: db.clone(),
            cell: Arc::new(RwLock::new(Arc::new(State::default()))),
            change_lock: std::sync::Mutex::new(()),
            progress: std::sync::atomic::AtomicU64::new(0),
            keys,
            backfill: std::sync::Mutex::new(Vec::new()),
            encryption_frozen: std::sync::atomic::AtomicBool::new(false),
            scope: NEXT_SCOPE.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            notices: std::sync::Mutex::new(Vec::new()),
            same_key_max: std::sync::atomic::AtomicU64::new(limits::SAME_KEY_MEMBERS),
            sk_breaks: std::sync::Mutex::new(Vec::new()),
            sk_rule: std::sync::Mutex::new(None),
            generation: std::sync::atomic::AtomicU64::new(1),
        });
        computed::register_scope(c.scope, db);
        c.install(st);
        c.upgrade_index_format();
        // Every write first checks that the catalog it indexes by is the database's current one.
        let w = Arc::downgrade(&c);
        db.set_before_write(Some(Arc::new(move || match w.upgrade() {
            Some(c) => c.refresh().map_err(|e| e.to_string()),
            None => Ok(()),
        })));
        Ok(c)
    }

    /// Sets the most members a same-key set may have (the system setting `same_key_members`).
    pub fn set_same_key_max(&self, n: u64) {
        self.same_key_max.store(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// While a database's values are being sealed again after a rekey, a catalog change that adds or removes encryption or changes a
    /// key id is refused (`backup.busy`).
    pub fn set_encryption_frozen(&self, on: bool) {
        self.encryption_frozen.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Text indexes written before format 2 hold the bytes of the text, not collation keys, so
    /// an old database is never read with them: they are rebuilt here, once, and the format is
    /// recorded.  A database with no text index, or already current, costs one read.
    fn upgrade_index_format(&self) {
        let have = state::read_index_format(&self.db.store().as_ref()).unwrap_or(state::INDEX_FORMAT);
        if have >= state::INDEX_FORMAT {
            return;
        }
        let st = self.state();
        let stale = st.files.keys().any(|f| st.index_specs(f).iter().any(|i| i.state == IndexState::Ready && state::is_text_keyed(&i.ty)));
        if !stale {
            return;
        }
        let note = |m: String| {
            eprintln!("wmv: {}", m);
            self.notices.lock().unwrap_or_else(|e| e.into_inner()).push(m);
        };
        let op = jx::obj(vec![("op", jx::s("reindex_text"))]);
        match self.apply("wmv", "index-format-upgrade", &op) {
            Ok(r) => {
                let list = |k: &str| -> Vec<String> {
                    use crate::jx::Get;
                    match r.get(k) {
                        Some(text::json::Json::Arr(a)) => a.iter().filter_map(|x| if let text::json::Json::Str(s) = x { Some(s.clone()) } else { None }).collect(),
                        _ => Vec::new(),
                    }
                };
                let (done, deferred) = (list("rebuilt"), list("deferred"));
                if !done.is_empty() {
                    note(format!("this database's text indexes were built in the old key format (byte order); rebuilt {} in the Unicode collation order: {}", done.len(), done.join(", ")));
                }
                if !deferred.is_empty() {
                    note(format!("text indexes on encrypted fields need the field keys to be rebuilt in the Unicode collation order; they are switched off until a process that holds the keys opens the database: {}", deferred.join(", ")));
                }
            }
            Err(e) => note(format!("the text indexes are in the old key format (byte order) and could not be rebuilt on open: {}; `wmv catalog verify-indexes` shows them and `wmv catalog build-index` rebuilds one", e)),
        }
    }

    /// Reloads the catalog when another process (or session) changed it since it was loaded.
    pub fn refresh(&self) -> Result<()> {
        if state::read_version(&self.db.store().as_ref())? != self.state().version {
            self.reload_newer()?;
        }
        Ok(())
    }

    /// Reads the catalog again and installs it unless it is OLDER than the one loaded: a change
    /// installs its state just before its commit lands, so a read that meets the store in that
    /// moment must not put the older state back over it.
    ///
    /// The catalog is read from ONE frozen view of the store: read piece by piece from the live
    /// store, a commit landing between the pieces gave the new version number with the old files.
    pub fn reload_newer(&self) -> Result<Arc<State>> {
        let snap = self.db.store().snapshot()?;
        let st = State::load(&snap.as_ref())?;
        self.install_state(st, true);
        Ok(self.state())
    }

    /// The number of states installed so far in this process (DF-8, V2): it moves with every installed state, a change's included
    /// (a change installs its state before its commit lands).  One process owns a database, so every change is seen by it.
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn state(&self) -> Arc<State> {
        self.cell.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Reads the catalog again from the store (after any change to file rows, from the API
    /// too) and reinstalls the hooks.
    pub fn reload(&self) -> Result<Arc<State>> {
        let snap = self.db.store().snapshot()?;
        let st = State::load(&snap.as_ref())?;
        self.install(st);
        Ok(self.state())
    }

    /// Like `reload`, from a given view.
    pub fn reload_from(&self, r: &dyn store::Rd) -> Result<Arc<State>> {
        let st = State::load(r)?;
        self.install(st);
        Ok(self.state())
    }

    pub(crate) fn install(&self, st: State) {
        self.install_state(st, false);
    }

    /// Installs `st`; with `only_newer`, not when the state in place is of a later version (the
    /// check and the replacement are one step under the lock, so a state read before a change
    /// was installed cannot be put back over it).
    pub(crate) fn install_state(&self, mut st: State, only_newer: bool) {
        st.keys = self.keys.clone();
        st.scope = self.scope;
        let st = Arc::new(st);
        let old = {
            let mut cell = self.cell.write().unwrap_or_else(|e| e.into_inner());
            if only_newer && st.version < cell.version {
                return;
            }
            std::mem::replace(&mut *cell, st.clone())
        };
        // bumped AFTER the state is in place, and a reader takes the generation BEFORE the state it caches: a view can be tagged
        // too old (dropped at the next check), never too new
        self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Files that lost their definition (or went away) lose their hooks.
        for (name, m) in &old.files {
            if !st.files.contains_key(name) {
                self.db.set_indexes(m.row.ks, Vec::new());
                self.db.set_trigger(m.row.ks, "catalog", None);
            }
        }
        for (name, m) in &st.files {
            let defs: Vec<IndexDef> = st
                .index_specs(name)
                .into_iter()
                .map(|spec| {
                    let s2 = spec.clone();
                    IndexDef { index_ks: spec.ks, extract: Arc::new(move |id: &[u8], data: &[u8]| index_values_for(&s2, id, data)) }
                })
                .collect();
            self.db.set_indexes(m.row.ks, defs);
            self.db.set_trigger(m.row.ks, "catalog", if needs_trigger(&st, name) { Some(self.trigger()) } else { None });
        }
    }

    fn trigger(&self) -> Trigger {
        let cell = self.cell.clone();
        Arc::new(move |s: &mut Session, ch: &Change| -> txn::Result<()> {
            let st = cell.read().unwrap_or_else(|e| e.into_inner()).clone();
            run_trigger(&st, s, ch)
        })
    }
}

/// True when changes to the file must be checked at commit.
fn needs_trigger(st: &State, name: &str) -> bool {
    let Some(m) = st.files.get(name) else { return false };
    // a file with an encrypted position: storage refuses plain text there (DF-8, B4)
    if !m.row.encrypted.is_empty() {
        return true;
    }
    if m.def.as_ref().is_some_and(|d| d.fields.iter().any(|f| f.checked || f.is_stored_computed())) {
        return true;
    }
    // An index on an encrypted field needs the keys: without them nothing may write the file.
    if st.keys.0.is_none() && m.def.as_ref().is_some_and(|d| d.indexes.keys().any(|id| d.field_by_id(*id).is_some_and(|f| m.is_encrypted(f.pos)))) {
        return true;
    }
    // A blind index is kept from the values as they open: a value that does not open must refuse the write, never leave the index short
    // (key-rotation-names.md s15 item 2: the silent skip of the index writer is an error on write paths).
    if st.keys.0.is_some() && m.def.as_ref().is_some_and(|d| d.indexes.keys().any(|id| d.field_by_id(*id).is_some_and(|f| m.is_encrypted(f.pos)))) {
        return true;
    }
    st.reverse_of(name).iter().any(|r| st.field_of(&r.file, r.field_id).is_some_and(|f| f.checked))
}

/// The storage backstop (DF-8, B1, B2, B5): the text a commit will store at each encrypted position of a record must be what is
/// stored now (byte for byte), empty, or a seal that opens for this file, position and record - else the whole transaction is
/// refused, whatever view the writer had.  Judged after the trigger's own rewrites (the text the commit stores), once the record's
/// lock is won (the live text is read, never the transaction's snapshot).
fn judge_encrypted(st: &State, s: &mut Session, meta: &FileMeta, ch: &Change) -> txn::Result<()> {
    // the text the commit will store: the transaction's pending value after the rewrites above
    // P9: a snapshot that expired under the two reads of it is the record changing under the writer: `record.conflict`, as B2's
    let conflict = || TxnError::Conflict { file: meta.row.name.clone(), id: String::from_utf8_lossy(&ch.id).into_owned() };
    let expired = |e: TxnError| if matches!(e, TxnError::Store(store::Error::SnapshotExpired)) { conflict() } else { e };
    let Some(fin) = s.read(ch.ks, &ch.id).map_err(expired)? else { return Ok(()) };
    let live = s.read_committed(ch.ks, &ch.id)?;
    let first = s.read_first(ch.ks, &ch.id).map_err(expired)?;
    // P5: the spelling the record is stored under (`ch.id`); else its NFC spelling, only when that is another spelling and not a live
    // record of its own - never any other (a seal made for a twin's or a raw spelling does not open here)
    let mut candidates = vec![ch.id.clone()];
    let nfc = txn::id_candidates(ch.ks, &ch.id).swap_remove(0);
    if nfc != ch.id && s.read_committed(ch.ks, &nfc)?.is_none() {
        candidates.push(nfc);
    }
    for pos in meta.row.encrypted.iter().copied() {
        let now = rec::field_slice(&fin, pos);
        let stored_now = live.as_deref().map_or(&[][..], |l| rec::field_slice(l, pos));
        // B2: the value this transaction read first is not what is stored now (an encryption or a re-seal came in between)
        let was = first.as_deref().map_or(&[][..], |f| rec::field_slice(f, pos));
        if was != stored_now {
            return Err(TxnError::Conflict { file: meta.row.name.clone(), id: String::from_utf8_lossy(&ch.id).into_owned() });
        }
        // B1: as stored, empty, or a seal that opens
        if now == stored_now {
            continue;
        }
        let refused = || TxnError::Encrypted { file: meta.row.name.clone(), pos };
        // a keyless process (the in-memory harness) passes only what is byte-identical
        let Some(keys) = st.keys.0.as_ref() else { return Err(refused()) };
        if now.is_empty() {
            continue;
        }
        // B5: a prefix, no mark inside (a seal is one token), and it OPENS (the shape of e1, a short body, a bad e3 all fail there)
        if !record::enc::is_encrypted(now) || record::enc::is_v1(now) || now.iter().any(|b| matches!(*b, record::VALUE_MARK | record::SUBVALUE_MARK)) {
            return Err(refused());
        }
        let kfid = meta.row.key_fid(pos);
        let ring = keys(&meta.row.id, kfid);
        let bound = record::enc::Bound { file_id: &meta.row.id, fid: kfid };
        if !candidates.iter().any(|c| record::enc::open_value(&ring, bound, c, now).is_ok()) {
            return Err(refused());
        }
    }
    Ok(())
}

/// The field a stored computed field's failure names (`computed field NAME of FILE ...`).
fn computed_field_of(e: &str) -> Option<&str> {
    e.strip_prefix("computed field ")?.split_whitespace().next().filter(|n| !n.is_empty())
}

/// DF-74 (R3): a checked ref value this write adds or changes (the new leaves against the old, by value; a stored computed ref
/// included, since `data` is the record as it will be stored) whose TARGET file the access in force at the write may not read is
/// refused, whether or not the id exists - so the answer says nothing about the target.  A ref already stored is never held against the
/// writer; clearing one is never refused.  No predicate on the session: nothing is readable.
fn ref_refusal(st: &State, s: &Session, meta: &state::FileMeta, id: &[u8], old: Option<&[u8]>, data: &[u8]) -> txn::Result<()> {
    let _ = st;
    let Some(def) = &meta.def else { return Ok(()) };
    for f in &def.fields {
        if !f.checked || !f.is_ref() || f.is_virtual() || meta.is_encrypted(f.pos) {
            continue;
        }
        let Some(r) = &f.refspec else { continue };
        if s.write_may_read(&r.file) {
            continue;
        }
        let was: Vec<String> = old.map(|o| rec::leaves(rec::field_slice(o, f.pos), f.shape).into_iter().map(|(_, _, v)| v).collect()).unwrap_or_default();
        let changed = rec::leaves(rec::field_slice(data, f.pos), f.shape).into_iter().any(|(_, _, v)| !v.is_empty() && !was.contains(&v));
        if changed {
            return Err(TxnError::Refused { reason: "ref", file: r.file.clone(), field: f.name.clone(), written: (meta.row.name.clone(), String::from_utf8_lossy(id).into_owned()) });
        }
    }
    Ok(())
}

fn run_trigger(st: &State, s: &mut Session, ch: &Change) -> txn::Result<()> {
    let Some(meta) = st.file_by_ks(ch.ks) else { return Ok(()) };
    let mut problems: Vec<String> = Vec::new();
    if st.keys.0.is_none() && meta.def.as_ref().is_some_and(|d| d.indexes.keys().any(|id| d.field_by_id(*id).is_some_and(|f| meta.is_encrypted(f.pos)))) {
        return Err(TxnError::Trigger(format!("{} has an index on an encrypted field, and this process holds no field keys, so the index could not be kept: write through the server", meta.row.name)));
    }
    if let Some(new) = &ch.new {
        if st.keys.0.is_some() {
            for spec in st.index_specs(&meta.row.name).iter().filter(|s| s.encrypted && s.blind.is_some()) {
                if let Err(e) = state::index_values_try(spec, &ch.id, new) {
                    return Err(TxnError::Trigger(format!("an encrypted value of {} {} does not open ({}), so its index cannot be kept: nothing is written", meta.row.name, String::from_utf8_lossy(&ch.id), e)));
                }
            }
        }
        let mut data = new.clone();
        // A checked fixed-scale number is stored with exactly its scale, whoever wrote it.
        if let Some(fixed) = rules::normalise_checked(meta, new) {
            s.write(ch.ks, &ch.id, &fixed)?;
            data = fixed;
        }
        if let Some(cleared) = rules::clear_group_entries(meta, ch.old.as_deref(), &data) {
            s.write(ch.ks, &ch.id, &cleared)?;
            data = cleared;
        }
        match computed::apply_stored(st, meta, &ch.id, &data) {
            Ok(Some(d)) => {
                s.write(ch.ks, &ch.id, &d)?;
                data = d;
            }
            Ok(None) => {}
            Err(e) => {
                // rights before rules (S6): a ref the writer may not read is refused even when the formula fails
                ref_refusal(st, s, meta, &ch.id, ch.old.as_deref(), &data)?;
                // R7, S9: the inner text (which may name another file's data) goes to the server's log, never to the caller or the audit
                eprintln!("wmv: {} {}: a stored computed field could not be computed: {}", meta.row.name, String::from_utf8_lossy(&ch.id), e);
                let field = computed_field_of(&e).map(str::to_string).or_else(|| meta.def.as_ref().and_then(|d| d.fields.iter().find(|f| f.is_stored_computed()).map(|f| f.name.clone()))).unwrap_or_default();
                return Err(TxnError::Trigger(format!("{} {}: {} could not be computed - `wmv catalog check` shows why", meta.row.name, String::from_utf8_lossy(&ch.id), field)));
            }
        }
        if !meta.row.encrypted.is_empty() {
            judge_encrypted(st, s, meta, ch)?;
        }
        // R3: before any lookup, and ahead of the record's own rule violations
        ref_refusal(st, s, meta, &ch.id, ch.old.as_deref(), &data)?;
        let may_read_own = s.may_read(&meta.row.name);
        let mut l = rules::SessionLookup(s);
        problems.extend(rules::check_record_for(st, meta, &ch.id, &data, &mut l, true, may_read_own).into_iter().map(|v| v.message));
    }
    if let Some(old) = &ch.old {
        let readable = s.readable();
        let seen = move |f: &str| readable.as_ref().is_some_and(|r| r(f));
        let mut l = rules::SessionLookup(s);
        let refs = rules::referrers(st, &mut l, meta, &ch.id, old, ch.new.as_deref(), 6, &seen);
        if !refs.named.is_empty() || refs.hidden {
            let what = if ch.new.is_none() { "delete" } else { "change" };
            let unseen = "records in files you may not read";
            let tail = if refs.named.is_empty() {
                unseen.to_string()
            } else {
                let shown: Vec<String> = refs.named.iter().take(5).map(|(f, i, fld)| format!("{} {} (field {})", f, i, fld)).collect();
                let more = if refs.named.len() > 5 {
                    if refs.hidden {
                        " and more, some in files you may not read".to_string()
                    } else {
                        " and more".to_string()
                    }
                } else if refs.hidden {
                    format!(" and {}", unseen)
                } else {
                    String::new()
                };
                format!("{}{}", shown.join(", "), more)
            };
            problems.push(format!("cannot {} {} {}: referred to by {}", what, meta.row.name, String::from_utf8_lossy(&ch.id), tail));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        problems.truncate(8);
        Err(TxnError::Trigger(problems.join("; ")))
    }
}
