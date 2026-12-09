// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Multivalue transactions over a `Store` and a `LockManager`: writes are buffered in the
//! session, reads see the session's own writes over a snapshot, COMMIT applies records, index
//! entries and sequence numbers as one store batch, nested BEGIN is a savepoint, triggers run
//! before the commit and their writes join the batch, ROLLBACK discards everything.
//!
//! A `Database` made with journals sends every commit through `Journals::commit`: the audit
//! entries of the transaction's record changes (trigger writes included), then the archive
//! frame, then the store batch, in that order. A journal failure fails the commit.

use journal::audit::{self, Action, Entry, Outcome};
use journal::{CommitError, Journals};
use locks::{LockError, LockManager, Mode, SessionId, Target, WriteToken};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Bound;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use store::{Batch, Direction, Keyspace, Pair, ReadOnly, Snapshot, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxnError {
    Store(store::Error),
    Lock(LockError),
    /// A trigger refused; the whole transaction was rolled back.
    Trigger(String),
    /// A stored sequence counter is not 8 bytes.
    BadSequence,
    /// The audit journal or the transaction archive could not be written: nothing was committed.
    Journal(String),
    /// A write would store text that is not sealed at an encrypted position (DF-8, B1): `record.encrypted`.
    Encrypted { file: String, pos: u32 },
    /// The record changed (an encryption, a re-seal) since this transaction first read it (DF-8, B2): `record.conflict`.
    Conflict { file: String, id: String },
    /// The write refers (through a checked ref) to records of a file the writer may not read (DF-74, R3): `permission.denied`, reason
    /// `reason` (`ref`).  `file` is the ref's target file, `field` the referring field, both catalog names.
    /// `written` is the file and record id being written (what the refused-write audit entry and a program's refusals log name).
    Refused { reason: &'static str, file: String, field: String, written: (String, String) },
}

/// Which files a person (or a run) may read: asked by file name.  A session that holds none reads NOTHING (closed by default); an
/// internal caller that acts for the operator opts in with `all_readable()` and says so where it does (DF-74, R1).
pub type Readable = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The operator's predicate: every file is readable.
pub fn all_readable() -> Readable {
    Arc::new(|_: &str| true)
}

impl fmt::Display for TxnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxnError::Refused { file, field, .. } => write!(f, "{} refers to records of {}, which you may not read", field, file),
            TxnError::Encrypted { file, pos } => write!(f, "field {} of {} is encrypted and the value written is not sealed: nothing was written", pos, file),
            TxnError::Conflict { file, id } => write!(f, "the record {} of {} changed while this transaction was open: read it again and retry", id, file),
            TxnError::Store(e) => write!(f, "{}", e),
            TxnError::Lock(e) => write!(f, "{}", e),
            TxnError::Trigger(m) => write!(f, "trigger refused: {}", m),
            TxnError::BadSequence => f.write_str("sequence counter is damaged"),
            TxnError::Journal(m) => write!(f, "journal failure: {}", m),
        }
    }
}

impl std::error::Error for TxnError {}

impl From<store::Error> for TxnError {
    fn from(e: store::Error) -> Self {
        TxnError::Store(e)
    }
}
impl From<LockError> for TxnError {
    fn from(e: LockError) -> Self {
        TxnError::Lock(e)
    }
}

pub type Result<T> = std::result::Result<T, TxnError>;

/// One record write as a trigger sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub ks: Keyspace,
    pub id: Vec<u8>,
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
    /// True for a write a trigger made (it is journaled but fires no trigger).
    pub by_trigger: bool,
}

/// Derives index values from a record: `(id, data) -> values`. One index entry per value.
pub type Extractor = Arc<dyn Fn(&[u8], &[u8]) -> Vec<Vec<u8>> + Send + Sync>;

#[derive(Clone)]
pub struct IndexDef {
    pub index_ks: Keyspace,
    pub extract: Extractor,
}

/// A trigger runs inside the commit; it may read and write through the session (its writes
/// join the batch and do not fire triggers), or return an error to refuse the commit.
pub type Trigger = Arc<dyn Fn(&mut Session, &Change) -> Result<()> + Send + Sync>;

#[derive(Default)]
struct Config {
    indexes: BTreeMap<Keyspace, Vec<IndexDef>>,
    triggers: BTreeMap<Keyspace, Vec<Trigger>>,
    /// Triggers owned by a layer above (the catalog), replaced as a whole by name.
    named_triggers: BTreeMap<(Keyspace, String), Trigger>,
}

/// Called before every record write; an error refuses the write. The catalog uses it to bring
/// its indexes and rules up to date with the database, so no write goes unindexed.
pub type BeforeWrite = Arc<dyn Fn() -> std::result::Result<(), String> + Send + Sync>;

pub struct Database {
    /// The writable store: private to this crate (a commit with no journals writes it here;
    /// with journals, `Journals::commit` is handed it).  Nothing hands it out.
    store: Arc<dyn Store>,
    /// The same store, reading half only: what `store()` returns.
    reader: Arc<ReadOnly>,
    locks: Arc<LockManager>,
    journals: Option<Arc<Journals>>,
    name: String,
    config: RwLock<Config>,
    before_write: RwLock<Option<BeforeWrite>>,
    next_session: AtomicU64,
    lock_timeout_ms: AtomicU64,
    /// The wait of a write inside a program's transaction (default 5 s; `set_lock_timeout` sets it too).
    block_wait_ms: AtomicU64,
}

impl Database {
    pub fn new(store: Arc<dyn Store>, locks: Arc<LockManager>) -> Arc<Database> {
        Database::build(store, locks, None, String::new())
    }

    /// A database whose every commit is journaled (audit entries and archive frame); `name` is
    /// written into each audit entry.
    pub fn with_journals(store: Arc<dyn Store>, locks: Arc<LockManager>, journals: Arc<Journals>, name: &str) -> Arc<Database> {
        Database::build(store, locks, Some(journals), name.to_string())
    }

    fn build(store: Arc<dyn Store>, locks: Arc<LockManager>, journals: Option<Arc<Journals>>, name: String) -> Arc<Database> {
        Arc::new(Database {
            reader: Arc::new(ReadOnly::new(store.clone())),
            store,
            locks,
            journals,
            name,
            config: RwLock::new(Config::default()),
            before_write: RwLock::new(None),
            next_session: AtomicU64::new(1),
            lock_timeout_ms: AtomicU64::new(30_000),
            block_wait_ms: AtomicU64::new(5_000),
        })
    }

    pub fn locks(&self) -> &Arc<LockManager> {
        &self.locks
    }

    /// The store for reading.  There is no write handle: durable writes go through a session's
    /// commit (or `Journals::commit`).
    pub fn store(&self) -> &Arc<ReadOnly> {
        &self.reader
    }

    pub fn journals(&self) -> Option<&Arc<Journals>> {
        self.journals.as_ref()
    }

    /// The wait for locks taken by sessions (default 30 s); it is also the wait of a write inside a
    /// program's transaction (default 5 s until this is called).
    pub fn set_lock_timeout(&self, d: Duration) {
        self.lock_timeout_ms.store(d.as_millis() as u64, Ordering::Relaxed);
        self.block_wait_ms.store(d.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn set_before_write(&self, f: Option<BeforeWrite>) {
        *self.before_write.write().unwrap_or_else(|e| e.into_inner()) = f;
    }

    pub fn register_index(&self, data_ks: Keyspace, def: IndexDef) {
        self.config.write().unwrap_or_else(|e| e.into_inner()).indexes.entry(data_ks).or_default().push(def);
    }

    /// Replaces every index of `data_ks` by `defs` (the catalog does this each time it changes).
    pub fn set_indexes(&self, data_ks: Keyspace, defs: Vec<IndexDef>) {
        let mut c = self.config.write().unwrap_or_else(|e| e.into_inner());
        if defs.is_empty() {
            c.indexes.remove(&data_ks);
        } else {
            c.indexes.insert(data_ks, defs);
        }
    }

    /// Sets (or with None removes) the trigger of `data_ks` called `name`.
    pub fn set_trigger(&self, data_ks: Keyspace, name: &str, t: Option<Trigger>) {
        let mut c = self.config.write().unwrap_or_else(|e| e.into_inner());
        match t {
            Some(t) => {
                c.named_triggers.insert((data_ks, name.to_string()), t);
            }
            None => {
                c.named_triggers.remove(&(data_ks, name.to_string()));
            }
        }
    }

    pub fn register_trigger(&self, data_ks: Keyspace, t: Trigger) {
        self.config.write().unwrap_or_else(|e| e.into_inner()).triggers.entry(data_ks).or_default().push(t);
    }

    pub fn session(self: &Arc<Self>) -> Session {
        Session {
            db: self.clone(),
            id: self.next_session.fetch_add(1, Ordering::Relaxed),
            txn: None,
            in_trigger: false,
            actor: "system".to_string(),
            client: "local".to_string(),
            readable: None,
            write_access: None,
        }
    }
}

type Pending = BTreeMap<(Keyspace, Vec<u8>), Option<Vec<u8>>>;

struct Save {
    pending: Pending,
    changes: Vec<Change>,
    access: Vec<Option<Readable>>,
}

struct TxnState {
    snapshot: Option<Box<dyn Snapshot>>,
    pending: Pending,
    changes: Vec<Change>,
    /// DF-74 (S1): for each change (same index), the access in force when it was written - what its ref check at commit is judged by.
    access: Vec<Option<Readable>>,
    saves: Vec<Save>,
    tokens: Vec<WriteToken>,
    taken: Vec<Target>,
    deferred_unlocks: Vec<Target>,
}

/// A session: owns its locks and at most one transaction (with savepoints).
pub struct Session {
    db: Arc<Database>,
    id: SessionId,
    txn: Option<TxnState>,
    in_trigger: bool,
    actor: String,
    client: String,
    /// The files the run's principal may read: what the texts of a refusal may name (DF-74).  None reads nothing.
    readable: Option<Readable>,
    /// The files the access in force AT THE WRITE may read (a definer's frame in a program): what a checked ref may point at (DF-74, R3).
    /// None: the principal's `readable`.
    write_access: Option<Readable>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.txn = None;
        self.db.locks.end_session(self.id);
    }
}

impl Session {
    /// True when this session was made by `db` (not by an earlier incarnation of the database of that name: a restore's
    /// swap puts other files under the name, and a session kept from before must not be used on them).
    pub fn is_of(&self, db: &Arc<Database>) -> bool {
        Arc::ptr_eq(&self.db, db)
    }
}

/// The key of an index entry: the value (NUL escaped, order preserving), a terminator, the id.
pub fn index_key(value: &[u8], id: &[u8]) -> Vec<u8> {
    let mut k = index_prefix(value);
    k.extend_from_slice(id);
    k
}

/// The common start of all entries of one index value.
pub fn index_prefix(value: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(value.len() + 2);
    for &b in value {
        k.push(b);
        if b == 0 {
            k.push(0xFF);
        }
    }
    k.push(0);
    k.push(1);
    k
}

/// The spellings a record id may be stored under, best first: its NFC form, then as given, then
/// its NFD form.  Only one (the id itself) for system keyspaces, ASCII ids and bytes that are
/// not UTF-8 (those are never touched).
pub fn id_candidates(ks: Keyspace, id: &[u8]) -> Vec<Vec<u8>> {
    if ks < store::ks::FIRST_USER || ks >= 0x8000_0000 || id.is_ascii() {
        return vec![id.to_vec()];
    }
    let Ok(s) = std::str::from_utf8(id) else { return vec![id.to_vec()] };
    let mut out: Vec<Vec<u8>> = Vec::with_capacity(3);
    for c in [text::normalize::nfc(s).into_bytes(), id.to_vec(), text::normalize::nfd(s).into_bytes()] {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

fn u64_from(v: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(v.try_into().ok()?))
}

impl Session {
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Who is acting and from where, as the audit journal records it (the user, API token or
    /// AI agent, and the client address).
    pub fn set_identity(&mut self, actor: &str, client: &str) {
        self.actor = actor.to_string();
        self.client = client.to_string();
    }

    /// Sets the principal's readable-files predicate (None: nothing is readable) and clears the write's own access (DF-74).
    pub fn set_readable(&mut self, r: Option<Readable>) {
        self.readable = r;
        self.write_access = None;
    }

    /// The principal's predicate, to save before a nested run sets its own.
    pub fn readable(&self) -> Option<Readable> {
        self.readable.clone()
    }

    /// Sets the access in force at the write (a program's frame); None falls back to the principal's predicate.
    pub fn set_write_access(&mut self, r: Option<Readable>) {
        self.write_access = r;
    }

    /// The write's own access, to save and restore.
    pub fn write_access(&self) -> Option<Readable> {
        self.write_access.clone()
    }

    /// True when the principal may read `file` (what a refusal's text may name).  A session with no predicate reads nothing.
    pub fn may_read(&self, file: &str) -> bool {
        self.readable.as_ref().is_some_and(|r| r(file))
    }

    /// True when the access in force at the write may read `file` (R3).  No predicate at all: nothing.
    pub fn write_may_read(&self, file: &str) -> bool {
        self.write_access.as_ref().or(self.readable.as_ref()).is_some_and(|r| r(file))
    }

    pub fn in_transaction(&self) -> bool {
        self.txn.is_some()
    }

    /// 0 outside a transaction, 1 in the outermost, 2 and up in savepoints.
    pub fn depth(&self) -> usize {
        self.txn.as_ref().map_or(0, |t| t.saves.len() + 1)
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.db.lock_timeout_ms.load(Ordering::Relaxed))
    }

    // ---- transaction control -------------------------------------------------------------

    pub fn begin(&mut self) {
        match &mut self.txn {
            None => {
                self.txn = Some(TxnState {
                    snapshot: None,
                    pending: Pending::new(),
                    changes: Vec::new(),
                    access: Vec::new(),
                    saves: Vec::new(),
                    tokens: Vec::new(),
                    taken: Vec::new(),
                    deferred_unlocks: Vec::new(),
                });
            }
            Some(t) => {
                let s = Save { pending: t.pending.clone(), changes: t.changes.clone(), access: t.access.clone() };
                t.saves.push(s);
            }
        }
    }

    /// Commits the innermost level. A savepoint is committed into its parent; the outermost
    /// level runs the triggers and applies one store batch. On any failure the transaction is
    /// rolled back whole and the error returned.
    pub fn commit(&mut self) -> Result<()> {
        let Some(t) = self.txn.as_mut() else { return Ok(()) };
        if t.saves.pop().is_some() {
            return Ok(());
        }
        match self.commit_outer() {
            Ok(()) => {
                self.finish();
                Ok(())
            }
            Err(e) => {
                self.finish();
                Err(e)
            }
        }
    }

    fn commit_outer(&mut self) -> Result<()> {
        // Triggers first: they see the transaction's view and add to it.
        let triggers = {
            let t = self.txn.as_ref().expect("in transaction");
            let cfg = self.db.config.read().unwrap_or_else(|e| e.into_inner());
            let mut list: Vec<(usize, Trigger)> = Vec::new();
            for (i, c) in t.changes.iter().enumerate().filter(|(_, c)| !c.by_trigger) {
                if let Some(ts) = cfg.triggers.get(&c.ks) {
                    for tr in ts {
                        list.push((i, tr.clone()));
                    }
                }
                for ((k, _), tr) in cfg.named_triggers.range((c.ks, String::new())..) {
                    if *k != c.ks {
                        break;
                    }
                    list.push((i, tr.clone()));
                }
            }
            list
        };
        self.in_trigger = true;
        let kept_access = self.write_access.clone();
        for (i, tr) in triggers {
            let (change, access) = {
                let t = self.txn.as_ref().expect("in transaction");
                (t.changes[i].clone(), t.access.get(i).cloned().flatten())
            };
            // the trigger judges this change by the access in force when it was WRITTEN (S1), whatever frame commits
            self.write_access = access;
            if let Err(e) = tr(self, &change) {
                self.in_trigger = false;
                self.write_access = kept_access;
                return Err(e);
            }
        }
        self.in_trigger = false;
        self.write_access = kept_access;
        let t = self.txn.as_ref().expect("in transaction");
        if t.pending.is_empty() {
            return Ok(());
        }
        let mut batch = Batch::new();
        for ((ks, k), v) in &t.pending {
            match v {
                Some(v) => batch.put(*ks, k, v),
                None => batch.delete(*ks, k),
            };
        }
        match &self.db.journals {
            // Only a `Database::new` (no journals: tests and the BASIC test harness) gets here;
            // a database that is opened from disk always has journals.
            None => self.db.store.batch(batch)?,
            Some(j) => {
                // One kind of record in each fixed keyspace: refused before anything is journaled.
                store::ks::check_batch(&batch).map_err(|m| TxnError::Store(store::Error::KeyspaceRule(m)))?;
                let entries = self.audit_entries();
                j.commit(self.db.store.as_ref(), batch, &entries).map_err(|e| match e {
                    CommitError::Store(e) => TxnError::Store(e),
                    other => TxnError::Journal(other.to_string()),
                })?;
            }
        }
        Ok(())
    }

    /// One audit entry per record change of the transaction, in the order the changes were made.
    fn audit_entries(&self) -> Vec<Entry> {
        let t = self.txn.as_ref().expect("in transaction");
        let now = audit::now_ms();
        t.changes
            .iter()
            .map(|c| Entry {
                time_ms: now,
                session: self.id,
                actor: self.actor.clone(),
                client: self.client.clone(),
                database: self.db.name.clone(),
                file: c.ks,
                record_id: c.id.clone(),
                fields: audit::changed_fields(c.old.as_deref(), c.new.as_deref()),
                action: if c.new.is_some() { Action::Write } else { Action::Delete },
                outcome: Outcome::Success,
                before: c.old.clone(),
                after: c.new.clone(),
            })
            .collect()
    }

    /// Rolls back the innermost level: a savepoint back to where it began, the outermost level
    /// to nothing.
    pub fn rollback(&mut self) {
        let Some(t) = self.txn.as_mut() else { return };
        match t.saves.pop() {
            Some(s) => {
                t.pending = s.pending;
                t.changes = s.changes;
                t.access = s.access;
            }
            None => self.finish(),
        }
    }

    /// Ends the outermost transaction: drops the buffer and the snapshot, and releases the
    /// locks the transaction took.
    fn finish(&mut self) {
        let Some(t) = self.txn.take() else { return };
        drop(t.snapshot);
        for tok in t.tokens {
            self.db.locks.finish_write(tok);
        }
        for tg in t.taken {
            self.db.locks.release(self.id, &tg);
        }
        for tg in t.deferred_unlocks {
            self.db.locks.release(self.id, &tg);
        }
    }

    // ---- locks ---------------------------------------------------------------------------

    /// READL / READU of one record. Inside a transaction the lock is held to its end.
    pub fn lock_record(&mut self, file: Keyspace, id: &[u8], mode: Mode) -> Result<()> {
        let id = self.resolve_id(file, id)?;
        let tgt = Target::Record(file, id);
        let before = self.db.locks.held_mode(self.id, &tgt);
        self.db.locks.acquire(self.id, tgt.clone(), mode, self.timeout())?;
        if let Some(t) = self.txn.as_mut() {
            if before.is_none() {
                t.taken.push(tgt);
            }
        }
        Ok(())
    }

    /// The lock a program's write takes on its own behalf: the wait of `write_waiting` (the
    /// block wait inside a transaction, none outside), the lock recorded in the transaction as
    /// `lock_record` does.
    pub fn lock_record_waiting(&mut self, file: Keyspace, id: &[u8], mode: Mode) -> Result<()> {
        let id = self.resolve_id(file, id)?;
        let tgt = Target::Record(file, id);
        let before = self.db.locks.held_mode(self.id, &tgt);
        let w = if self.txn.is_some() { self.block_wait() } else { Duration::ZERO };
        self.db.locks.acquire(self.id, tgt.clone(), mode, w)?;
        if let Some(t) = self.txn.as_mut() {
            if before.is_none() {
                t.taken.push(tgt);
            }
        }
        Ok(())
    }

    pub fn lock_file(&mut self, file: Keyspace) -> Result<()> {
        let tgt = Target::File(file);
        let before = self.db.locks.held_mode(self.id, &tgt);
        self.db.locks.acquire(self.id, tgt.clone(), Mode::Exclusive, self.timeout())?;
        if let Some(t) = self.txn.as_mut() {
            if before.is_none() {
                t.taken.push(tgt);
            }
        }
        Ok(())
    }

    /// RELEASE of one record; inside a transaction it takes effect at the end.
    pub fn unlock_record(&mut self, file: Keyspace, id: &[u8]) {
        let id = self.resolve_id(file, id).unwrap_or_else(|_| id.to_vec());
        let tgt = Target::Record(file, id);
        match self.txn.as_mut() {
            Some(t) => t.deferred_unlocks.push(tgt),
            None => {
                self.db.locks.release(self.id, &tgt);
            }
        }
    }

    // ---- reads ---------------------------------------------------------------------------

    fn ensure_snapshot(&mut self) -> Result<()> {
        let t = self.txn.as_mut().expect("in transaction");
        if t.snapshot.is_none() {
            t.snapshot = Some(self.db.store.snapshot()?);
        }
        Ok(())
    }

    /// The record as this session sees it: its own pending writes over the snapshot (inside a
    /// transaction) or the latest committed state (outside).
    pub fn read(&mut self, ks: Keyspace, id: &[u8]) -> Result<Option<Vec<u8>>> {
        let id = self.resolve_id(ks, id)?;
        self.read_exact(ks, &id)
    }

    /// The spelling of a record id this session uses (design section 2): ids are NFC.  A record
    /// that exists under another spelling of the same text (an id stored before ids were
    /// normalised, in NFD) is found by either spelling and is never renamed; a new id is NFC.
    /// Only user-file keyspaces and non-ASCII UTF-8 ids cost anything.
    pub fn resolve_id(&mut self, ks: Keyspace, id: &[u8]) -> Result<Vec<u8>> {
        let cands = id_candidates(ks, id);
        if cands.len() <= 1 {
            return Ok(cands.into_iter().next().unwrap_or_else(|| id.to_vec()));
        }
        for c in &cands {
            if self.read_exact(ks, c)?.is_some() {
                return Ok(c.clone());
            }
        }
        Ok(cands[0].clone())
    }

    /// The latest COMMITTED text of a record, outside this transaction's snapshot and its own pending writes (DF-8: the commit
    /// trigger compares a write with what is stored now, after the record's lock is won).  `id` is used as given.
    pub fn read_committed(&mut self, ks: Keyspace, id: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.db.store.get(ks, id)?)
    }

    /// The text of a record as this transaction FIRST saw it (its snapshot, or the committed state when it has none yet), ignoring
    /// its own pending writes: B2 compares it with `read_committed`.  `id` is used as given.
    pub fn read_first(&mut self, ks: Keyspace, id: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.txn.is_some() {
            self.ensure_snapshot()?;
            let t = self.txn.as_ref().expect("in transaction");
            return Ok(t.snapshot.as_ref().expect("opened").get(ks, id)?);
        }
        Ok(self.db.store.get(ks, id)?)
    }

    fn read_exact(&mut self, ks: Keyspace, id: &[u8]) -> Result<Option<Vec<u8>>> {
        if let Some(t) = &self.txn {
            if let Some(v) = t.pending.get(&(ks, id.to_vec())) {
                return Ok(v.clone());
            }
            self.ensure_snapshot()?;
            let t = self.txn.as_ref().expect("in transaction");
            return Ok(t.snapshot.as_ref().expect("opened").get(ks, id)?);
        }
        Ok(self.db.store.get(ks, id)?)
    }

    pub fn range(
        &mut self,
        ks: Keyspace,
        from: Option<&[u8]>,
        to: Option<&[u8]>,
        dir: Direction,
        limit: Option<usize>,
    ) -> Result<Vec<Pair>> {
        if self.txn.is_none() {
            return Ok(self.db.store.range(ks, from, to, dir, limit)?);
        }
        let own: Vec<(Vec<u8>, Option<Vec<u8>>)> = {
            let t = self.txn.as_ref().expect("in transaction");
            let lo = Bound::Included((ks, from.map(|f| f.to_vec()).unwrap_or_default()));
            t.pending
                .range((lo, Bound::Unbounded))
                .take_while(|((k, key), _)| *k == ks && to.is_none_or(|e| key.as_slice() < e))
                .map(|((_, key), v)| (key.clone(), v.clone()))
                .collect()
        };
        self.ensure_snapshot()?;
        let snap = self.txn.as_ref().expect("in transaction").snapshot.as_ref().expect("opened");
        if own.is_empty() {
            return Ok(snap.range(ks, from, to, dir, limit)?);
        }
        let mut merged: BTreeMap<Vec<u8>, Vec<u8>> = snap.range(ks, from, to, Direction::Forward, None)?.into_iter().collect();
        for (k, v) in own {
            match v {
                Some(v) => {
                    merged.insert(k, v);
                }
                None => {
                    merged.remove(&k);
                }
            }
        }
        let n = limit.unwrap_or(usize::MAX);
        Ok(match dir {
            Direction::Forward => merged.into_iter().take(n).collect(),
            Direction::Reverse => merged.into_iter().rev().take(n).collect(),
        })
    }

    /// Ids of the records whose index `index_ks` holds `value`, in id order.
    pub fn index_lookup(&mut self, index_ks: Keyspace, value: &[u8]) -> Result<Vec<Vec<u8>>> {
        let prefix = index_prefix(value);
        let end = store::prefix_end(&prefix);
        let rows = self.range(index_ks, Some(&prefix), end.as_deref(), Direction::Forward, None)?;
        Ok(rows.into_iter().map(|(k, _)| k[prefix.len()..].to_vec()).collect())
    }

    // ---- writes --------------------------------------------------------------------------

    /// Runs `f` inside a transaction; outside one it is a one-operation transaction of its own.
    fn auto<T>(&mut self, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
        if self.txn.is_some() {
            return f(self);
        }
        self.begin();
        match f(self) {
            Ok(v) => {
                self.commit()?;
                Ok(v)
            }
            Err(e) => {
                self.finish();
                Err(e)
            }
        }
    }

    fn put_pending(&mut self, ks: Keyspace, key: Vec<u8>, v: Option<Vec<u8>>) {
        self.txn.as_mut().expect("in transaction").pending.insert((ks, key), v);
    }

    /// Buffers one raw put (`Some`) or delete (`None`) of a key that is not a record: an index
    /// entry built in bulk. It joins the commit batch and is not audited.
    ///
    /// It is B6's door (DF-16): no backstop, no trigger, no index upkeep, no audit.
    pub fn put_raw(&mut self, ks: Keyspace, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.auto(|s| {
            s.put_pending(ks, key.to_vec(), value.map(|v| v.to_vec()));
            Ok(())
        })
    }

    fn write_record(&mut self, ks: Keyspace, id: &[u8], new: Option<&[u8]>, wait: Duration) -> Result<()> {
        // Mandatory lock check: refused when another session holds a lock on the record (after
        // waiting up to `wait`, when there is one).
        let tok = self.db.locks.begin_write_wait(self.id, ks, id, wait)?;
        self.txn.as_mut().expect("in transaction").tokens.push(tok);
        // After the lock is won: a catalog change that held the file has committed by now.
        let hook = self.db.before_write.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(h) = hook {
            h().map_err(|m| TxnError::Trigger(format!("the catalog could not be brought up to date, so nothing is written: {}", m)))?;
        }
        let old = self.read(ks, id)?;
        let defs: Vec<IndexDef> = self
            .db
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .indexes
            .get(&ks)
            .cloned()
            .unwrap_or_default();
        for d in &defs {
            if let Some(o) = &old {
                for v in (d.extract)(id, o) {
                    self.put_pending(d.index_ks, index_key(&v, id), None);
                }
            }
            if let Some(n) = new {
                for v in (d.extract)(id, n) {
                    self.put_pending(d.index_ks, index_key(&v, id), Some(Vec::new()));
                }
            }
        }
        self.put_pending(ks, id.to_vec(), new.map(|n| n.to_vec()));
        let by_trigger = self.in_trigger;
        // (no predicate at all: nothing readable, captured as such so a predicate set later does not widen it)
        let access: Option<Readable> = Some(self.write_access.clone().or_else(|| self.readable.clone()).unwrap_or_else(|| Arc::new(|_: &str| false)));
        self.txn.as_mut().expect("in transaction").access.push(access);
        self.txn.as_mut().expect("in transaction").changes.push(Change {
            ks,
            id: id.to_vec(),
            old,
            new: new.map(|n| n.to_vec()),
            by_trigger,
        });
        Ok(())
    }

    /// WRITE. Inside a transaction it is buffered; outside it is its own atomic commit.
    pub fn write(&mut self, ks: Keyspace, id: &[u8], data: &[u8]) -> Result<()> {
        let id = self.resolve_id(ks, id)?;
        self.auto(|s| s.write_record(ks, &id, Some(data), Duration::ZERO))
    }

    /// DELETE.
    pub fn delete(&mut self, ks: Keyspace, id: &[u8]) -> Result<()> {
        let id = self.resolve_id(ks, id)?;
        self.auto(|s| s.write_record(ks, &id, None, Duration::ZERO))
    }

    /// The wait of a write or delete inside a transaction a program opened (default 5 seconds,
    /// as a lock request of the API; `set_lock_timeout` sets it).
    pub fn block_wait(&self) -> Duration {
        Duration::from_millis(self.db.block_wait_ms.load(Ordering::Relaxed))
    }

    /// WRITE inside a transaction a program opened: a record another session holds is waited for
    /// up to `block_wait()` (then `LockError::Timeout`).  Outside a transaction it is as `write`.
    pub fn write_waiting(&mut self, ks: Keyspace, id: &[u8], data: &[u8]) -> Result<()> {
        let id = self.resolve_id(ks, id)?;
        let w = if self.txn.is_some() { self.block_wait() } else { Duration::ZERO };
        self.auto(|s| s.write_record(ks, &id, Some(data), w))
    }

    /// DELETE with the wait of `write_waiting`.
    pub fn delete_waiting(&mut self, ks: Keyspace, id: &[u8]) -> Result<()> {
        let id = self.resolve_id(ks, id)?;
        let w = if self.txn.is_some() { self.block_wait() } else { Duration::ZERO };
        self.auto(|s| s.write_record(ks, &id, None, w))
    }

    /// The next number of the named sequence (first is 1). The sequence is locked until the
    /// transaction ends, and the new counter is part of the commit batch, so a rolled-back
    /// transaction gives its numbers back.
    pub fn next_sequence(&mut self, name: &[u8]) -> Result<u64> {
        self.auto(|s| {
            let ks = store::ks::SEQUENCES;
            s.lock_record(ks, name, Mode::Update)?;
            let cur = match s.read(ks, name)? {
                None => 0,
                Some(v) => u64_from(&v).ok_or(TxnError::BadSequence)?,
            };
            let next = cur + 1;
            s.put_pending(ks, name.to_vec(), Some(next.to_be_bytes().to_vec()));
            Ok(next)
        })
    }
}
