// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! One database's new database key and new field root (`cleanroom/shared/key-rotation-names.md` sections 14-16, step R2a: `wmv key rekey DB`).
//!
//! The per-database engine `--after-theft` (R2b) will run for every database; here `rekey` alone drives it.  Two phases:
//!
//! * **Phase 1, the files** (`rekey_files`): the new slots are written first, into the key file's `next` slots, under the CURRENT master key
//!   (the fingerprint rule is asserted in `write_next_slots`).  Then, with commits paused (the write hold: the API answers `409 backup.busy`
//!   to a write meanwhile) `NAME.wmv.next`, `NAME.audit.next` and `NAME.wal-archive.next` are built under the new database key - the data and
//!   the audit by SQLCipher-free row copy, the archive as a NEW file of the new key generation that continues the chain.  When all three are
//!   complete and fsynced `NAME.rotate.intent` says `swapping`; the old files' side files go; each `.next` is renamed in (the old archive first,
//!   to `NAME.wal-archive.G`: it is under the old key, counted by `after_theft_old_backups` and removed by `backup prune --retired`); the key
//!   file's `next` slots are promoted (the old field root moves to `kept`, the old database key is not kept); `.key.prev` goes; the intent is
//!   removed LAST.  An open that finds the intent finishes it forward (`swapping`) or discards the `.next` files (`building`): see `recover`.
//! * **Phase 2, the values** (`reseal_values`): per file with encrypted fields, in record-id order, every value of an older generation is
//!   opened with its own generation's key and sealed under the new root (`e3`), with its blind index entry replaced in the SAME commit; the
//!   cursor lives in `rotstate/` (`RotState`), a record someone holds is put on the revisit list and read again at the end, one `key.resealed`
//!   audit entry is written per file.  A verification scan then proves no value or index entry of an older generation remains, and the database
//!   is `done`: from then on the live read path accepts only the current generation.
//!
//! What this writes is frozen once it has run: the `e3` text, the generation-2 blind entry, the intent, data format 4.

use crate::backup::{self, make, names, BackupError, Kind};
use crate::keyfile::{self, KeyFile, Slot};
use crate::{Database, Paths};
use crypto::SecretKey;
use journal::archive::Archive;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use store::ks;
use store::Reader;
use text::json::{self, Json};

/// `NAME.rotate.intent` (mode 0600): the journal record of phase 1 (frozen name).
pub const INTENT_SUFFIX: &str = ".rotate.intent";
/// The rebuilt files of phase 1: `NAME.wmv.next`, `NAME.audit.next`, `NAME.wal-archive.next`.
pub const NEXT_SUFFIX: &str = ".next";
/// `rotstate/` record: phase 2 is running (the kept field roots may be read) / finished.
pub const PHASE_VALUES: &str = "values";
pub const PHASE_DONE: &str = "done";
/// The key of the database's rotation state, in its `ACTION_CONFIRMATIONS` keyspace (the prefix `rotstate/`, exempt from every expiry).
pub const STATE_KEY: &[u8] = b"rotstate/field-root";
/// The label of a database key's public id (the manifests' `keys.db_key_id`).
// historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
const DB_KEY_ID_LABEL: &str = "tfmd database key id v1";
/// Records re-sealed in one commit.
const BATCH: usize = 50;

fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut o = p.as_os_str().to_owned();
    o.push(s);
    PathBuf::from(o)
}

/// `NAME.rotate.intent` beside the database.
pub fn intent_path(paths: &Paths) -> PathBuf {
    with_suffix(&paths.base, INTENT_SUFFIX)
}

/// `PATH.next` of one of the database's files.
pub fn next_path(p: &Path) -> PathBuf {
    with_suffix(p, NEXT_SUFFIX)
}

/// `NAME.wal-archive.G`: the archive under the database key of generation `gen`, closed at the swap.
pub fn closed_archive_path(paths: &Paths, gen: u32) -> PathBuf {
    with_suffix(&paths.archive, &format!(".{}", gen))
}

fn io(e: std::io::Error) -> BackupError {
    BackupError::from(e)
}

fn sync_dir_of(p: &Path) -> Result<(), BackupError> {
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    make::sync_dir(dir).map_err(io)
}

/// The public id of a database key (16 lower-case hex digits): what the manifests call `keys.db_key_id`.
pub fn db_key_id(key: &SecretKey) -> String {
    backup::manifest::key_id(key, DB_KEY_ID_LABEL)
}

// ---- the intent (s15 item 4; kat.json `r2_intent`) ----------------------------------------------------------------------------------------

/// `NAME.rotate.intent`: one object, UTF-8, LF-terminated, written new / fsynced / renamed / directory fsynced BEFORE each step it names.
/// `building`: every `.next` is discarded and rebuilt; `swapping`: written only after all three `.next` are complete and fsynced - the opener
/// renames each `.next` that still exists, promotes the slots and removes the intent LAST.  It holds no key and no path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub db: String,
    pub db_id: String,
    pub state: String,
    pub db_key_from: u32,
    pub db_key_to: u32,
    pub db_key_id_from: String,
    pub db_key_id_to: String,
    pub field_root_from: u32,
    pub field_root_to: u32,
    /// The archive position the `.next` files were built at (the frame number and its chain hash), and the audit's head: a stale `.next` of an
    /// earlier attempt is never adopted.
    pub archive_seq: u64,
    pub archive_hash: String,
    pub audit_head: String,
}

impl Intent {
    /// The file's bytes: the members in the frozen order, `": "` and `", "` between them, one LF at the end.
    pub fn to_text(&self) -> String {
        let s = |v: &str| Json::Str(v.to_string()).to_text();
        let members: Vec<(&str, String)> = vec![
            ("kind", s("rotate.intent/1")),
            ("db", s(&self.db)),
            ("db_id", s(&self.db_id)),
            ("state", s(&self.state)),
            ("db_key_from", self.db_key_from.to_string()),
            ("db_key_to", self.db_key_to.to_string()),
            ("db_key_id_from", s(&self.db_key_id_from)),
            ("db_key_id_to", s(&self.db_key_id_to)),
            ("field_root_from", self.field_root_from.to_string()),
            ("field_root_to", self.field_root_to.to_string()),
            ("archive_seq", self.archive_seq.to_string()),
            ("archive_hash", s(&self.archive_hash)),
            ("audit_head", s(&self.audit_head)),
        ];
        let body: Vec<String> = members.into_iter().map(|(k, v)| format!("{}: {}", Json::Str(k.to_string()).to_text(), v)).collect();
        format!("{{{}}}\n", body.join(", "))
    }

    pub fn parse(text: &str) -> Option<Intent> {
        let Json::Obj(o) = json::parse(text.trim()).ok()? else { return None };
        let get = |k: &str| o.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let st = |k: &str| match get(k) {
            Some(Json::Str(v)) => Some(v.clone()),
            _ => None,
        };
        let nu = |k: &str| match get(k) {
            Some(Json::Num(v)) => v.parse::<u64>().ok(),
            _ => None,
        };
        if st("kind")? != "rotate.intent/1" {
            return None;
        }
        let state = st("state")?;
        if state != "building" && state != "swapping" {
            return None;
        }
        Some(Intent {
            db: st("db")?,
            db_id: st("db_id")?,
            state,
            db_key_from: nu("db_key_from")? as u32,
            db_key_to: nu("db_key_to")? as u32,
            db_key_id_from: st("db_key_id_from")?,
            db_key_id_to: st("db_key_id_to")?,
            field_root_from: nu("field_root_from")? as u32,
            field_root_to: nu("field_root_to")? as u32,
            archive_seq: nu("archive_seq")?,
            archive_hash: st("archive_hash")?,
            audit_head: st("audit_head")?,
        })
    }

    /// Written whole beside (mode 0600), fsynced, renamed over, and the directory fsynced.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let tmp = with_suffix(path, ".tmp");
        let _ = std::fs::remove_file(&tmp);
        {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            f.write_all(self.to_text().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            make::sync_dir(dir)?;
        }
        Ok(())
    }

    pub fn read(path: &Path) -> Option<Intent> {
        Intent::parse(&std::fs::read_to_string(path).ok()?)
    }
}

// ---- the database's rotation state (row 47, s9: `rotstate/`) ----------------------------------------------------------------------------

/// What a database keeps of a rotation so it travels through a backup, a restore and a crash: `rotstate/field-root` in its
/// `ACTION_CONFIRMATIONS` keyspace.  `phase` is `values` while phase 2 runs and `done` afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotState {
    pub master_to: u32,
    pub db_key_from: u32,
    pub db_key_to: u32,
    pub field_root_from: u32,
    pub field_root_to: u32,
    pub phase: String,
    /// The cursor, as two typed members: the file being re-sealed and the last record id done in it (None: not started).
    pub cursor_file: Option<String>,
    pub cursor_record: Option<Vec<u8>>,
    /// Records that were held when their turn came: read again at the end.
    pub revisit: Vec<Vec<u8>>,
    /// Values re-sealed so far, and the total counted at the start (for `key status`).
    pub resealed: u64,
    pub total: u64,
    pub started_ms: u64,
}

impl RotState {
    pub fn to_json(&self) -> Json {
        let n = |v: u64| Json::Num(v.to_string());
        let hex = |b: &[u8]| Json::Str(crypto::to_hex(b));
        Json::Obj(vec![
            ("kind".into(), Json::Str("rotstate/1".into())),
            ("master_to".into(), n(self.master_to as u64)),
            ("db_key_from".into(), n(self.db_key_from as u64)),
            ("db_key_to".into(), n(self.db_key_to as u64)),
            ("field_root_from".into(), n(self.field_root_from as u64)),
            ("field_root_to".into(), n(self.field_root_to as u64)),
            ("phase".into(), Json::Str(self.phase.clone())),
            ("cursor_file".into(), self.cursor_file.as_ref().map_or(Json::Null, |f| Json::Str(f.clone()))),
            ("cursor_record".into(), self.cursor_record.as_ref().map_or(Json::Null, |r| hex(r))),
            ("revisit".into(), Json::Arr(self.revisit.iter().map(|r| hex(r)).collect())),
            ("resealed".into(), n(self.resealed)),
            ("total".into(), n(self.total)),
            ("started_ms".into(), n(self.started_ms)),
        ])
    }

    pub fn from_json(j: &Json) -> Option<RotState> {
        let Json::Obj(o) = j else { return None };
        let get = |k: &str| o.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let nu = |k: &str| match get(k) {
            Some(Json::Num(v)) => v.parse::<u64>().ok(),
            _ => None,
        };
        let unhex = |s: &str| -> Option<Vec<u8>> {
            if s.len() % 2 != 0 {
                return None;
            }
            (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
        };
        if !matches!(get("kind"), Some(Json::Str(k)) if k == "rotstate/1") {
            return None;
        }
        Some(RotState {
            master_to: nu("master_to")? as u32,
            db_key_from: nu("db_key_from")? as u32,
            db_key_to: nu("db_key_to")? as u32,
            field_root_from: nu("field_root_from")? as u32,
            field_root_to: nu("field_root_to")? as u32,
            phase: match get("phase") {
                Some(Json::Str(p)) => p.clone(),
                _ => return None,
            },
            cursor_file: match get("cursor_file") {
                Some(Json::Str(f)) => Some(f.clone()),
                _ => None,
            },
            cursor_record: match get("cursor_record") {
                Some(Json::Str(r)) => Some(unhex(r)?),
                _ => None,
            },
            revisit: match get("revisit") {
                Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Str(s) = x { unhex(s) } else { None }).collect(),
                _ => Vec::new(),
            },
            resealed: nu("resealed").unwrap_or(0),
            total: nu("total").unwrap_or(0),
            started_ms: nu("started_ms").unwrap_or(0),
        })
    }

    fn put(&self, b: &mut store::Batch) {
        b.put(ks::ACTION_CONFIRMATIONS, STATE_KEY, self.to_json().to_text().as_bytes());
    }
}

/// What phase 2 still owes a database, from its rotation state, its current field root generation and whether it keeps older roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owed {
    /// Nothing: the values are of the current generation (or the database never was rekeyed).
    No,
    /// Phase 2 has not begun (the root was switched and nothing more is known): begin it from these generations.
    Begin { db_key_from: u32, field_root_from: u32 },
    /// Phase 2 has begun: the cursor says where it goes on.
    Resume,
}

/// The one rule that says whether phase 2 is owed.  `started_ms == 0` is the mark the swap writes BEFORE it promotes the key file's slots
/// (`owe_values`); a state of an earlier rekey (`field_root_to` below the current root) beside a kept root is what an older crash left.
pub fn owed_from(state: Option<&RotState>, current_root: u32, current_db_key: u32, keeps_older: bool) -> Owed {
    let begin = |from_root: u32| Owed::Begin { db_key_from: current_db_key.saturating_sub(1).max(1), field_root_from: from_root.max(1) };
    match state {
        None if keeps_older => begin(current_root.saturating_sub(1)),
        None => Owed::No,
        Some(s) if s.field_root_to != current_root && keeps_older => begin(current_root.saturating_sub(1)),
        Some(s) if s.phase == PHASE_VALUES && s.started_ms == 0 => Owed::Begin { db_key_from: s.db_key_from, field_root_from: s.field_root_from },
        Some(s) if s.phase == PHASE_VALUES => Owed::Resume,
        Some(_) => Owed::No,
    }
}

/// What phase 2 owes this database.
pub fn phase2_owed(db: &Database) -> Owed {
    let (_, dk, fr) = db.generations();
    owed_from(read_state(db.sql.as_ref()).as_ref(), fr, dk, !db.keyfile.field_root.kept.is_empty())
}

/// Runs whatever phase 2 is owed to its end (begins it when it has not begun, goes on from its cursor, ends `done`).  True when it ran.
pub fn finish_phase2(db: &Database, on_progress: &mut dyn FnMut(&RotState)) -> Result<bool, BackupError> {
    finish_phase2_with(db, on_progress, None)
}

/// As `finish_phase2`; `stop_after_commits` ends the re-seal as a crash would after that many commits of values (a test).
pub fn finish_phase2_with(db: &Database, on_progress: &mut dyn FnMut(&RotState), stop_after_commits: Option<usize>) -> Result<bool, BackupError> {
    match phase2_owed(db) {
        Owed::No => Ok(false),
        Owed::Begin { db_key_from, field_root_from } => {
            begin_values_from(db, db_key_from, field_root_from, names::ms_now())?;
            reseal_values_with(db, on_progress, stop_after_commits)?;
            Ok(true)
        }
        Owed::Resume => {
            reseal_values_with(db, on_progress, stop_after_commits)?;
            Ok(true)
        }
    }
}

/// What phase 2 owes the database whose files are `paths` and whose key file is `kf`, read from the data file WITHOUT opening the database
/// (no lock is taken: `wmv key status` asks while a server holds it).  A data file that cannot be read this way (a swap in the middle, the
/// file busy) is read as owing nothing: the caller has other words for those moments (`files`, `next`).
pub fn owed_on_disk(paths: &Paths, kf: &KeyFile) -> Owed {
    // (a write-ahead log with content must be read through a shared-memory file this asker may have to make - as root it would be root's, in
    // the service's directory: not touched; the record of the rekey says what runs then)
    if std::fs::metadata(with_suffix(&paths.data, "-wal")).is_ok_and(|m| m.len() > 0) {
        return Owed::No;
    }
    let Ok(raw) = store::RawFile::open(&paths.data, kf.db_key.key(), store::Access::ReadOnly) else { return Owed::No };
    let state = raw.get(ks::ACTION_CONFIRMATIONS, STATE_KEY).ok().flatten().and_then(|v| RotState::from_json(&json::parse(std::str::from_utf8(&v).ok()?).ok()?));
    owed_from(state.as_ref(), kf.field_root_gen(), kf.db_key_gen(), !kf.field_root.kept.is_empty())
}

/// Written by the swap BEFORE the key file's slots are promoted: the data file in `paths` (already the new one, under `key`) says phase 2 is
/// owed - a state `values` of the generations the intent names, the cursor empty, `started_ms` 0 (not begun: `begin_values` sets the real
/// start).  Nothing then promotes the root without a state that owes phase 2.  Done again, it changes nothing.
fn owe_values(paths: &Paths, it: &Intent, key: &SecretKey, master_gen: u32) -> Result<(), BackupError> {
    let sql = store::SqlStore::open(&paths.data, Some(key))?;
    if read_state(&sql).is_some_and(|s| s.field_root_to == it.field_root_to && s.phase == PHASE_VALUES) {
        return Ok(());
    }
    let st = RotState {
        master_to: master_gen,
        db_key_from: it.db_key_from,
        db_key_to: it.db_key_to,
        field_root_from: it.field_root_from,
        field_root_to: it.field_root_to,
        phase: PHASE_VALUES.into(),
        cursor_file: None,
        cursor_record: None,
        revisit: Vec::new(),
        resealed: 0,
        total: 0,
        started_ms: 0,
    };
    let mut b = store::Batch::new();
    st.put(&mut b);
    store::Store::batch(&sql, b)?;
    Ok(())
}

/// The database's rotation state, when it has one.
pub fn read_state(r: &dyn store::Reader) -> Option<RotState> {
    let v = r.get(ks::ACTION_CONFIRMATIONS, STATE_KEY).ok().flatten()?;
    RotState::from_json(&json::parse(std::str::from_utf8(&v).ok()?).ok()?)
}

/// The date (`YYYY-MM-DD`) generation `gen`'s field root was retired, for `key.generation_retired`'s detail (row 30, N23): when the
/// database's last root switch began (its rotation state), else when its key file was last changed.
pub fn retired_on(db: &Database, _gen: u32) -> String {
    let ms = read_state(db.store().as_ref()).map(|s| s.started_ms).filter(|ms| *ms > 0).or_else(|| std::fs::metadata(&db.paths().key).and_then(|m| m.modified()).ok().map(|t| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)));
    match ms {
        Some(ms) => names::iso(ms)[..10].to_string(),
        None => "an unrecorded date".to_string(),
    }
}

/// True when the database, as it stands NOW (the live store, not the reader's snapshot), still holds a value of generation `gen` at field
/// `pos` (1-based) of record `id` of keyspace `ks`.  This is what makes a generation RETIRED for a reader (`key.generation_retired`): a
/// value that was read before phase 2 ended (a query or a list that began in phase 2 and ran past its end) is of a generation the live read
/// path stopped offering a moment later, but the database holds no such value any more - the re-seal replaced it - so the read is served,
/// never refused (R2b fix 4).  A record that is gone, or cannot be read now, is not held.
pub fn live_value_is_of(db: &Database, ks: u32, id: &[u8], pos: u32, gen: u32) -> bool {
    match store::Reader::get(db.store().as_ref(), ks, id) {
        Ok(Some(live)) => record::enc::value_generation(catalog::rec::field_slice(&live, pos)) == Some(gen),
        _ => false,
    }
}

/// A reader that shows no value in clear (the command line) still meets values it cannot open: notes each encrypted value of `stored` (the
/// fields at `encrypted`, 1-based) of record `id` of keyspace `ks` whose generation no key of the database reads AND which the database
/// still holds (`live_value_is_of`), for `take_retired_message`.
pub fn note_retired_values(db: &Database, ks: u32, id: &[u8], stored: &[u8], encrypted: &[u32]) {
    for pos in encrypted {
        let v = catalog::rec::field_slice(stored, *pos);
        if let Some(g) = record::enc::value_generation(v) {
            if !db.crypt().reads_generation(g) && live_value_is_of(db, ks, id, *pos, g) {
                record::enc::note_retired(g);
            }
        }
    }
}

/// The text of the `key.generation_retired` answer (`generation G, retired on DATE`) when a read of this thread met a retired value
/// since it was last taken, else None.
pub fn take_retired_message(db: &Database) -> Option<String> {
    let g = record::enc::take_retired()?;
    Some(format!("key.generation_retired: generation {}, retired on {}", g, retired_on(db, g)))
}

// ---- the write hold -----------------------------------------------------------------------------------------------------------------------

static HELD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// The write hold of phase 1: while it lives, `is_held` is true for the database at `base`, and the API answers `409 backup.busy` with a
/// `Retry-After` to a write (reads continue; one database at a time).
pub struct Hold(PathBuf);

/// Takes the write hold of the database at `base`.
pub fn hold(base: &Path) -> Hold {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).push(base.to_path_buf());
    Hold(base.to_path_buf())
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = g.iter().position(|p| *p == self.0) {
            g.remove(i);
        }
    }
}

thread_local! {
    static BUSY_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A read that would write an audit entry of a held database says so here instead of waiting on the journal (the layers it runs through
/// return their own errors); the layer that answers the request takes it with `take_busy_read` and answers `409 backup.busy`.
pub fn note_busy_read() {
    BUSY_READ.with(|c| c.set(true));
}

/// True when a read of this thread was refused for the hold since the last call; clears it.
pub fn take_busy_read() -> bool {
    BUSY_READ.with(|c| c.replace(false))
}

/// True while phase 1 of a rekey of this database runs.
pub fn is_held(db: &Database) -> bool {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| *p == db.paths().base)
}

// ---- phase 1 ------------------------------------------------------------------------------------------------------------------------------

/// What phase 1 did.
pub struct Phase1 {
    /// The database, opened again on the new files.
    pub db: Database,
    pub intent: Intent,
    pub closed_archive: PathBuf,
}

/// The new slots are written ONLY into a key file whose header names the current master key's fingerprint: the rule that nothing which opens
/// the new keys is ever sealed under a key of a stolen generation (for `rekey` the master does not change; `--after-theft` inherits the rule).
/// A `next` slot once written is only ever promoted: when the file has one it is used as it is, never regenerated.  Returns the new database
/// key and the new field root.
pub fn write_next_slots(paths: &Paths, master: &SecretKey, kf: &mut KeyFile) -> Result<(SecretKey, SecretKey), BackupError> {
    write_next_slots_with(paths, master, kf, false)
}

/// As `write_next_slots`; with `system_keys` the SYSTEM database's key file also gets a new token key, TOTP seal key and provider seal key in
/// their `next` slots, in the same write (an after-theft rotation, s15 item 7).
pub fn write_next_slots_with(paths: &Paths, master: &SecretKey, kf: &mut KeyFile, system_keys: bool) -> Result<(SecretKey, SecretKey), BackupError> {
    if kf.master_fp != keyfile::fingerprint(master) {
        return Err(BackupError::failed("the key file names another master key than the one in use: the new slots are written only into a key file sealed under the current master key"));
    }
    match (&kf.db_key.next, &kf.field_root.next) {
        (Some(d), Some(r)) => Ok((d.key.clone(), r.key.clone())),
        (None, None) => {
            let (nd, nr) = (SecretKey::generate(), SecretKey::generate());
            kf.db_key.next = Some(Slot { gen: kf.db_key.current.gen + 1, key: nd.clone() });
            kf.field_root.next = Some(Slot { gen: kf.field_root.current.gen + 1, key: nr.clone() });
            if system_keys {
                if let Some(s) = kf.system.as_mut() {
                    s.make_next();
                }
            }
            keyfile::rewrite(paths, master, kf)?;
            Ok((nd, nr))
        }
        _ => Err(BackupError::failed("the key file holds a next slot for only one of the database key and the field root: it is damaged")),
    }
}

fn remove_with_side_files(p: &Path) {
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(with_suffix(p, ext));
    }
}

/// The folders whose presence refuses a rekey (row 16, s16 item 5): a prepared restore copy (`NAME.prepared/`) and the folders a storage
/// move kept (`NAME.format1/`, `NAME.format2/`), in that order - EVERY one that exists, so a refusal names each of them.
pub fn leftover_folders(paths: &Paths, data_dir: &Path, name: &str) -> Vec<PathBuf> {
    [backup::restore::prepared_dir(data_dir, name), paths.backup_dir(), paths.backup_dir_v2()].into_iter().filter(|d| std::fs::symlink_metadata(d).is_ok()).collect()
}

/// The bytes one frame of phase 2's archive costs beyond the record it carries (header, nonce, tag, the blind entries' puts and deletes).
const FRAME_OVERHEAD_BYTES: u64 = 256;

/// The archive growth of phase 2: one frame per re-sealed record.  Estimated from the records that hold an encrypted value (each is
/// re-sealed once) - the record's stored size plus `FRAME_OVERHEAD_BYTES`.  A database with no encrypted field adds nothing.
pub fn phase2_archive_growth(db: &Database) -> Result<u64, BackupError> {
    let st = db.catalog.state();
    let mut total = 0u64;
    for m in st.files.values().filter(|m| !m.row.encrypted.is_empty()) {
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = db.sql.range(m.row.ks, from.as_deref(), None, store::Direction::Forward, Some(5000))?;
            if page.is_empty() {
                break;
            }
            for (_, data) in &page {
                if m.row.encrypted.iter().any(|pos| !catalog::rec::field_slice(data, *pos).is_empty()) {
                    total += data.len() as u64 + FRAME_OVERHEAD_BYTES;
                }
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 5000 {
                break;
            }
        }
    }
    Ok(total)
}

/// The space a rekey of `db` needs: the rebuilt data and audit files (and their logs), up to 1 MiB of the archive, the archive growth of
/// phase 2, and the margin.
pub fn space_needed(db: &Database) -> Result<u64, BackupError> {
    let paths = db.paths();
    Ok(make::file_len(&paths.data) + make::file_len(&with_suffix(&paths.data, "-wal")) + make::file_len(&paths.audit) + make::file_len(&with_suffix(&paths.audit, "-wal")) + make::file_len(&paths.archive).min(1 << 20) + phase2_archive_growth(db)? + backup::FREE_MARGIN_BYTES)
}

/// The space refusal (s15 "Space"), made BEFORE anything is: too little free space where the data is is `Kind::Space`, naming the bytes
/// needed and free.  The free space is the one `backup` sees (the file system's, lowered by `WMV_BACKUP_FREE_BYTES`); `free_hook` lowers it
/// further - what a command line process that holds the variable passes to the server that does the work.
pub fn check_space(db: &Database, free_hook: Option<u64>) -> Result<(), BackupError> {
    let paths = db.paths();
    let data_dir = paths.base.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf();
    let needed = space_needed(db)?;
    let free = match (make::free_bytes(&data_dir), free_hook) {
        (Some(f), Some(h)) => Some(f.min(h)),
        (f, h) => f.or(h),
    };
    if let Some(free) = free {
        if free < needed {
            return Err(BackupError::new(Kind::Space { needed, free }, format!("there is not enough free space to rebuild {}: it needs {} bytes and {} are free where the data is. Nothing was made", db.name(), needed, free)));
        }
    }
    Ok(())
}

/// Phase 1 for one database: its files rebuilt under a new database key, its field root changed.  The master key, the kit and the system keys
/// do not change.  `live` is closed and retired; the answer holds the database opened again.  Refused while `NAME.prepared/` or
/// `NAME.format1/` exists (row 16) and when there is too little space.
pub fn rekey_files(live: &Database, master: &SecretKey) -> Result<Phase1, BackupError> {
    rekey_files_with(live, master, None)
}

/// As `rekey_files`; `stop_after` is a test's way of ending phase 1 as a crash would, leaving the files as they are at that step:
/// `building` (the intent is written, no `.next` yet), `built` (every `.next` is complete, the intent still says `building`), `swapping`
/// (the intent says so, nothing is renamed), `data` (data and audit are in place), `archive` (the old archive is closed and the new one in
/// place), `promoted` (the key file's slots are promoted, the intent is not removed).  Always None outside tests.
pub fn rekey_files_with(live: &Database, master: &SecretKey, stop_after: Option<&'static str>) -> Result<Phase1, BackupError> {
    rekey_files_inner(live, master, stop_after, false)
}

/// Phase 1 of the SYSTEM database, run only by `wmv key rotate --after-theft` (inside the one restart, before the server listens): as
/// `rekey_files`, and the system key file's token, TOTP and provider keys get new `next` slots in the same write, promoted by the same swap
/// (the keys they replace move to `kept`).
pub fn rekey_system_files(live: &Database, master: &SecretKey) -> Result<Phase1, BackupError> {
    if live.name() != names::SYSTEM {
        return Err(BackupError::new(Kind::Refused, "only the system database is rekeyed with the system keys"));
    }
    rekey_files_inner(live, master, None, true)
}

fn rekey_files_inner(live: &Database, master: &SecretKey, stop_after: Option<&'static str>, system_keys: bool) -> Result<Phase1, BackupError> {
    let stopped = |at: &str| BackupError::failed(format!("stopped after {} (a test)", at));
    let paths = live.paths().clone();
    let name = live.name().to_string();
    if name == names::SYSTEM && !system_keys {
        return Err(BackupError::new(Kind::Refused, "the system database is rekeyed with the whole installation (`wmv key rotate --after-theft`), not alone"));
    }
    let data_dir = paths.base.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf();
    let left = leftover_folders(&paths, &data_dir, &name);
    if !left.is_empty() {
        let each: Vec<String> = left.iter().map(|d| d.display().to_string()).collect();
        return Err(BackupError::new(Kind::Refused, format!("{} exist{}: a prepared restore copy waits (swap it in or remove it) or a storage move's old files are kept (remove them); then run this again. Nothing was made", each.join(" and "), if each.len() == 1 { "s" } else { "" })));
    }
    let ipath = intent_path(&paths);
    if std::fs::symlink_metadata(&ipath).is_ok() {
        return Err(BackupError::new(Kind::Refused, format!("{} exists: a rekey of {} was interrupted; opening the database finishes or discards it", ipath.display(), name)));
    }
    // the space the rebuilt files and phase 2's archive frames need
    check_space(live, None)?;
    // from here until it returns, a write to this database is refused (`409 backup.busy`, `Retry-After`): the copy is proportional to its size
    let _hold = hold(&paths.base);
    let mut kf = keyfile::read_v2(&paths, master)?;
    let (new_key, _new_root) = write_next_slots_with(&paths, master, &mut kf, system_keys)?;
    let (Some(nd), Some(nr)) = (kf.db_key.next.clone(), kf.field_root.next.clone()) else { return Err(BackupError::failed("the key file holds no next slots")) };
    let mut intent = Intent {
        db: name.clone(),
        db_id: kf.db_id.clone(),
        state: "building".into(),
        db_key_from: kf.db_key.current.gen,
        db_key_to: nd.gen,
        db_key_id_from: db_key_id(&kf.db_key.current.key),
        db_key_id_to: db_key_id(&nd.key),
        field_root_from: kf.field_root.current.gen,
        field_root_to: nr.gen,
        archive_seq: 0,
        archive_hash: String::new(),
        audit_head: String::new(),
    };
    // Paused: nothing is committed or audited while the three files are built under the new key; then the old handle is closed and retired.
    let (built, closed) = live.replace_under_pause(|| -> Result<Intent, BackupError> {
        let mut it = intent.clone();
        for p in [&paths.data, &paths.audit, &paths.archive] {
            // a stale `.next` of an earlier attempt is never adopted
            remove_with_side_files(&next_path(p));
        }
        it.write(&ipath).map_err(io)?;
        // (a debug build's test seam: a real process told to wait here is killed by the test with the intent saying `building`)
        #[cfg(debug_assertions)]
        if text::wmvenv::var("WMV_TEST_REKEY_PAUSE").is_some_and(|v| v == "building") {
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
        if stop_after == Some("building") {
            return Err(stopped("the intent was written"));
        }
        let built = (|| -> Result<(), BackupError> {
            let data_pin = live.sql.backup_pin()?;
            let audit_pin = live.journals.audit.backup_pin()?;
            let apos = live.journals.archive.position();
            data_pin.copy_rekeyed_to(&next_path(&paths.data), &new_key, store::FORMAT_ROTATED)?;
            let audit_key = journal::audit::file_key(&new_key);
            let audit_format = audit_pin.file.format()?;
            audit_pin.file.copy_rekeyed_to(&next_path(&paths.audit), &audit_key, audit_format)?;
            drop(Archive::create_continuing_for(&next_path(&paths.archive), &new_key, &kf.db_id, nd.gen, apos.seq, apos.hash)?);
            // each rebuilt file opens under the new key before anything is renamed
            let d = store::RawFile::open(&next_path(&paths.data), &new_key, store::Access::ReadOnly)?;
            if d.format()? != store::FORMAT_ROTATED {
                return Err(BackupError::failed("the rebuilt data file does not declare storage format 4"));
            }
            store::RawFile::open(&next_path(&paths.audit), &audit_key, store::Access::ReadOnly)?;
            Archive::open_read_only(&next_path(&paths.archive), &new_key)?;
            for p in [&paths.data, &paths.audit, &paths.archive] {
                std::fs::File::open(next_path(p)).and_then(|f| f.sync_all()).map_err(io)?;
            }
            sync_dir_of(&paths.base)?;
            it.archive_seq = apos.seq;
            it.archive_hash = crypto::to_hex(&apos.hash);
            it.audit_head = crypto::to_hex(&audit_pin.head);
            Ok(())
        })();
        if let Err(e) = built {
            for p in [&paths.data, &paths.audit, &paths.archive] {
                remove_with_side_files(&next_path(p));
            }
            let _ = std::fs::remove_file(&ipath);
            return Err(e);
        }
        if stop_after == Some("built") {
            return Err(stopped("the files were built"));
        }
        it.state = "swapping".into();
        it.write(&ipath).map_err(io)?;
        if stop_after == Some("swapping") {
            return Err(stopped("the intent said swapping"));
        }
        // (a debug build's test seam: a real process told to wait here is killed by the test, as a power cut would)
        #[cfg(debug_assertions)]
        if text::wmvenv::var("WMV_TEST_REKEY_PAUSE").is_some_and(|v| v == "swapping") {
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
        Ok(it)
    })?;
    intent = built;
    let audit_closed = live.journals.audit.close_for_replacement(std::time::Duration::from_secs(10));
    let base = paths.base.clone();
    let lock_file = with_suffix(&base, ".lock");
    if !closed || !audit_closed {
        // nothing was renamed: the old files open again, the `.next` files and the intent go
        for p in [&paths.data, &paths.audit, &paths.archive] {
            remove_with_side_files(&next_path(p));
        }
        let _ = std::fs::remove_file(&ipath);
        let _ = std::fs::remove_file(&lock_file);
        let _ = Database::open(&base, master);
        return Err(BackupError::new(Kind::Busy, format!("{} still had reads in progress after ten seconds, so it was not rekeyed: try again", name)));
    }
    let swapped = finish_swap_stop(&paths, &intent, master, stop_after);
    // a new lock file for the new open: the old handle keeps the old one, and is stale from now on
    let _ = std::fs::remove_file(&lock_file);
    swapped?;
    let db = Database::open(&base, master).map_err(|e| BackupError::failed(format!("{} was rekeyed but cannot be opened: {}", name, e)))?;
    let closed_archive = closed_archive_path(&paths, intent.db_key_from);
    Ok(Phase1 { db, intent, closed_archive })
}

/// Finishes a swap forward from its intent (idempotent: every step can be done again): the old side files go, each `.next` that still exists
/// is renamed in (the old archive first, to its closed name), the key file's `next` slots are promoted, `.key.prev` goes, the intent is
/// removed LAST.
pub(crate) fn finish_swap(paths: &Paths, it: &Intent, master: &SecretKey) -> Result<(), BackupError> {
    finish_swap_stop(paths, it, master, None)
}

fn finish_swap_stop(paths: &Paths, it: &Intent, master: &SecretKey, stop_after: Option<&'static str>) -> Result<(), BackupError> {
    let stopped = |at: &str| BackupError::failed(format!("stopped after {} (a test)", at));
    for p in [&paths.data, &paths.audit] {
        let n = next_path(p);
        if std::fs::symlink_metadata(&n).is_ok() {
            // the side files of the old file: checkpointed (the old handle is closed) and removed before the new file takes the name
            for ext in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(with_suffix(p, ext));
            }
            std::fs::rename(&n, p).map_err(io)?;
        }
        for ext in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(with_suffix(&n, ext));
        }
    }
    if stop_after == Some("data") {
        return Err(stopped("the data and the audit were put in place"));
    }
    let n = next_path(&paths.archive);
    if std::fs::symlink_metadata(&n).is_ok() {
        let closed = closed_archive_path(paths, it.db_key_from);
        if std::fs::symlink_metadata(&paths.archive).is_ok() {
            if std::fs::symlink_metadata(&closed).is_ok() {
                return Err(BackupError::failed(format!("{} exists already: it is the archive of an earlier generation {} and is never replaced", closed.display(), it.db_key_from)));
            }
            std::fs::rename(&paths.archive, &closed).map_err(io)?;
        }
        std::fs::rename(&n, &paths.archive).map_err(io)?;
    }
    sync_dir_of(&paths.base)?;
    if stop_after == Some("archive") {
        return Err(stopped("the archive was put in place"));
    }
    // the slots: the next database key becomes current (the old one is not kept), the next field root becomes current (the old one is kept for
    // reading: audit bodies already written hold ciphertext under it)
    let mut kf = keyfile::read_v2(paths, master)?;
    if kf.db_key.current.gen == it.db_key_from {
        let (Some(nd), Some(nr)) = (kf.db_key.next.take(), kf.field_root.next.take()) else {
            return Err(BackupError::failed("the key file holds no next slots to promote"));
        };
        if nd.gen != it.db_key_to || nr.gen != it.field_root_to {
            return Err(BackupError::failed("the key file's next slots are not the generations the intent names"));
        }
        // phase 2 is owed from the moment the root is promoted: the new data file says so BEFORE the key file does (a crash between the two
        // leaves a state that owes phase 2 beside a key file that is not promoted yet, and the next finish promotes it)
        owe_values(paths, it, &nd.key, kf.master_gen)?;
        if stop_after == Some("owed") {
            return Err(stopped("the data file said phase 2 is owed"));
        }
        let old_root = std::mem::replace(&mut kf.field_root.current, nr);
        kf.field_root.kept.retain(|k| k.gen != old_root.gen);
        kf.field_root.kept.push(old_root);
        kf.field_root.kept.sort_by_key(|k| k.gen);
        kf.db_key.current = nd;
        kf.db_key.kept.clear();
        // the system keys of an after-theft rotation come in with the same write
        if let Some(s) = kf.system.as_mut() {
            s.promote_next();
        }
        keyfile::rewrite(paths, master, &kf)?;
    }
    if stop_after == Some("promoted") {
        return Err(stopped("the slots were promoted"));
    }
    // `.key.prev` holds the old database key under the master: it goes at EVERY finish (s16 item 8)
    keyfile::drop_prev(paths);
    let ipath = intent_path(paths);
    std::fs::remove_file(&ipath).map_err(io)?;
    sync_dir_of(&ipath)?;
    Ok(())
}

/// Run by an open once it holds the database's lock, before the key file is read: an intent left by an interrupted phase 1 is finished
/// forward (`swapping`) or its `.next` files are discarded (`building`; the key file's `next` slots stay: the next start resumes).
/// True when there was one.
pub(crate) fn recover(paths: &Paths, master: &SecretKey) -> crate::Result<bool> {
    let ipath = intent_path(paths);
    if std::fs::symlink_metadata(&ipath).is_err() {
        return Ok(false);
    }
    let Some(it) = Intent::read(&ipath) else {
        return Err(crate::Error::File { file: ipath, detail: "the rekey's journal record cannot be read: look at it and the `.next` files beside the database".into() });
    };
    let failed = |e: BackupError| crate::Error::File { file: ipath.clone(), detail: e.message };
    if it.state == "building" {
        for p in [&paths.data, &paths.audit, &paths.archive] {
            remove_with_side_files(&next_path(p));
        }
        std::fs::remove_file(&ipath).map_err(|e| crate::Error::Io(crate::master::reason(&e)))?;
        return Ok(true);
    }
    finish_swap(paths, &it, master).map_err(failed)?;
    Ok(true)
}

/// A database whose key file holds a `next` slot and no intent: a rekey stopped between writing the slots and the swap.  The next
/// `rekey_files` reuses the slots as they are.
pub fn rekey_waiting(db: &Database) -> bool {
    db.key_file().db_key.next.is_some()
}

// ---- a restore of a backup of a retired key ----------------------------------------------------------------------------------------------

/// Brings the prepared copy in `partial` (built under the OLD database key of a retired backup: `old` is that backup's key file) to the keys
/// the live database uses now, so the swap that follows installs a database on post-rekey keys (s15 "Restores", N27).
///
/// The copy is made a database of its own in a scratch folder inside `partial` (the old key file with the live database's current database
/// key and field root as its `next` slots), and the ENGINE runs on it as it runs on a live database: phase 1 rebuilds its files under the new
/// database key, phase 2 seals every encrypted value again under the new field root and replaces its blind index entries.  The result - the
/// data file and the archive, under the live keys - takes the place of the copy's files.  Everything happens in `partial`, which a start removes
/// when it was left half made: a half-keyed copy is never visible to a swap.  Returns the position the copy's archive ends at (the copy's
/// restore point plus the frames of the values sealed again).
pub(crate) fn rekey_copy(partial: &Path, name: &str, target: &str, old: &KeyFile, live: &Database, master: &SecretKey, master_gen: u32) -> Result<u64, BackupError> {
    let live_kf = live.key_file();
    if live_kf.db_key.current.gen <= old.db_key.current.gen || live_kf.field_root.current.gen <= old.field_root.current.gen {
        return Err(BackupError::new(Kind::Refused, format!("the backup is of database key generation {} and field root generation {}, which are not older than the ones in use ({} and {}): it cannot be brought to them", old.db_key.current.gen, old.field_root.current.gen, live_kf.db_key.current.gen, live_kf.field_root.current.gen)));
    }
    let tp = Paths::of(&partial.join(target));
    let scratch = partial.join("rekey");
    std::fs::create_dir(&scratch).map_err(io)?;
    std::fs::set_permissions(&scratch, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(io)?;
    let sp = Paths::of(&scratch.join(name));
    let result = (|| -> Result<u64, BackupError> {
        std::fs::rename(&tp.data, &sp.data).map_err(io)?;
        std::fs::rename(&tp.archive, &sp.archive).map_err(io)?;
        let mut kf = old.clone();
        kf.name = name.to_string();
        kf.master_fp = keyfile::fingerprint(master);
        kf.master_gen = master_gen;
        kf.db_key.next = Some(live_kf.db_key.current.clone());
        kf.field_root.next = Some(live_kf.field_root.current.clone());
        keyfile::write_new(&sp, master, &kf)?;
        {
            let audit = journal::audit::AuditJournal::create(&sp.audit, old.db_key.key()).map_err(|e| BackupError::failed(e.to_string()))?;
            let detail = backup::restore::note_json("backup.restore_origin", &format!("the copy of {} brought to the keys in use", name), vec![("source", Json::Str(name.to_string()))]);
            audit.append(&[backup::restore::event_entry(name, name, names::ms_now(), detail)]).map_err(|e| BackupError::failed(e.to_string()))?;
        }
        let d = Database::open(&sp.base, master).map_err(|e| BackupError::failed(format!("the copy cannot be opened to be brought to the keys in use: {}", e)))?;
        let p1 = rekey_files(&d, master)?;
        begin_values(&p1.db, &p1.intent, names::ms_now())?;
        reseal_values(&p1.db, &mut |_| {})?;
        let (_, dk, fr) = p1.db.generations();
        if dk != live_kf.db_key.current.gen || fr != live_kf.field_root.current.gen {
            return Err(BackupError::failed("the copy was not brought to the generations in use"));
        }
        drop(p1);
        drop(d);
        // the copy's files, under the keys in use, in the places of the old-key ones
        for ext in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(with_suffix(&sp.data, ext));
        }
        let live_key = live_kf.db_key.key().clone();
        let end = Archive::open_read_only(&sp.archive, &live_key).map_err(|e| BackupError::failed(format!("the archive of the rekeyed copy does not authenticate: {}", e)))?.position().seq;
        store::RawFile::open(&sp.data, &live_key, store::Access::ReadOnly).map_err(|e| BackupError::failed(format!("the data file of the rekeyed copy does not open: {}", e)))?;
        std::fs::rename(&sp.data, &tp.data).map_err(io)?;
        std::fs::rename(&sp.archive, &tp.archive).map_err(io)?;
        sync_dir_of(&tp.data)?;
        Ok(end)
    })();
    let _ = backup::make::remove_tree(&scratch);
    result
}

// ---- phase 2 ------------------------------------------------------------------------------------------------------------------------------

fn event(db: &str, code: &str, text: &str, params: Vec<(&str, Json)>) -> journal::audit::Entry {
    backup::restore::event_entry(db, code, journal::audit::now_ms(), backup::restore::note_json(code, text, params))
}

/// The audit entry `key.rekeyed` (row 73): `db, db_key_generation, field_root_generation`.
pub fn rekeyed_entry(db: &Database) -> journal::audit::Entry {
    let (_, dk, fr) = db.generations();
    event(
        db.name(),
        "key.rekeyed",
        &format!("{} was rekeyed: database key generation {}, field root generation {}", db.name(), dk, fr),
        vec![("db", Json::Str(db.name().to_string())), ("db_key_generation", Json::Num(dk.to_string())), ("field_root_generation", Json::Num(fr.to_string()))],
    )
}

/// The start of phase 2, at the root switch: the rotation state is written (phase `values`, the cursor empty), every `BULK_UNDO` and
/// `BULK_PLAN_ROWS` record of the database expires (sealed under the old root's `bulk-plan` key: D4, `410 bulk.undo_expired`), the audit
/// notes `key.rekeyed`; the live read path may open the kept generations from now until `done`.
pub fn begin_values(db: &Database, from: &Intent, now_ms: u64) -> Result<RotState, BackupError> {
    begin_values_from(db, from.db_key_from, from.field_root_from, now_ms)
}

/// As `begin_values`, from the generations the database was on before its swap (a restart that finds a database swapped and not yet in
/// phase 2 knows them from the key file: one below the current).
pub fn begin_values_from(db: &Database, db_key_from: u32, field_root_from: u32, now_ms: u64) -> Result<RotState, BackupError> {
    let total = count_encrypted_values(db)?;
    let (master, dk, fr) = db.generations();
    let st = RotState {
        master_to: master,
        db_key_from,
        db_key_to: dk,
        field_root_from,
        field_root_to: fr,
        phase: PHASE_VALUES.into(),
        cursor_file: None,
        cursor_record: None,
        revisit: Vec::new(),
        resealed: 0,
        total,
        started_ms: now_ms,
    };
    let mut b = store::Batch::new();
    st.put(&mut b);
    // (their sealed rows are removed; an undo's meta record stays with its expiry set to now, so the undo answers `410 bulk.undo_expired`
    // as an expired one does, not `404`)
    for k in [ks::BULK_UNDO, ks::BULK_PLAN_ROWS, ks::BULK_PLAN_ROWS_EXPIRY] {
        for (key, _) in db.sql.range(k, None, None, store::Direction::Forward, None)? {
            b.delete(k, &key);
        }
    }
    for (key, v) in db.sql.range(ks::BULK_UNDO_META, None, None, store::Direction::Forward, None)? {
        let Some(Json::Obj(mut members)) = std::str::from_utf8(&v).ok().and_then(|t| json::parse(t).ok()) else {
            b.delete(ks::BULK_UNDO_META, &key);
            continue;
        };
        members.retain(|(k, _)| k != "expires");
        members.push(("expires".into(), Json::Num("0".into())));
        b.put(ks::BULK_UNDO_META, &key, Json::Obj(members).to_text().as_bytes());
    }
    // the live path may read the kept root from here (a request that opened this database in the moment between its swap and now got
    // the same shared roots)
    db.crypt.set_accept_kept(true);
    db.catalog.set_encryption_frozen(true);
    let _ = db.catalog.reload();
    db.commit(b, &[rekeyed_entry(db)]).map_err(|e| BackupError::failed(format!("the rotation state could not be written: {}", e)))?;
    Ok(st)
}

/// Encrypted values of every file that are not yet of the current generation (what phase 2 has to do).
fn count_encrypted_values(db: &Database) -> Result<u64, BackupError> {
    let cur = db.crypt.root_gen();
    let st = db.catalog.state();
    let mut n = 0u64;
    for m in st.files.values().filter(|m| !m.row.encrypted.is_empty()) {
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = db.sql.range(m.row.ks, from.as_deref(), None, store::Direction::Forward, Some(5000))?;
            if page.is_empty() {
                break;
            }
            for (_, data) in &page {
                for pos in &m.row.encrypted {
                    let v = catalog::rec::field_slice(data, *pos);
                    if !v.is_empty() && record::enc::value_generation(v).is_some_and(|g| g != cur) {
                        n += 1;
                    }
                }
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 5000 {
                break;
            }
        }
    }
    Ok(n)
}

/// What phase 2 did, per file: `(file, values re-sealed, records put on the revisit list)`.
pub type Resealed = Vec<(String, u64, u64)>;

/// Re-seals every value of an older generation under the new root, file by file, in record-id order (resuming at the cursor), then proves
/// that none is left and marks the database `done`.  `on_progress` is told after each commit.
pub fn reseal_values(db: &Database, on_progress: &mut dyn FnMut(&RotState)) -> Result<Resealed, BackupError> {
    reseal_values_with(db, on_progress, None)
}

/// As `reseal_values`; `stop_after_commits` ends it with an error after that many commits of values, leaving the cursor where those commits
/// put it, as a crash would (a test; None outside tests).
pub fn reseal_values_with(db: &Database, on_progress: &mut dyn FnMut(&RotState), stop_after_commits: Option<usize>) -> Result<Resealed, BackupError> {
    let mut commits = 0usize;
    let Some(mut st) = read_state(db.sql.as_ref()) else { return Ok(Vec::new()) };
    if st.phase != PHASE_VALUES {
        return Ok(Vec::new());
    }
    db.crypt.set_accept_kept(true);
    let _ = db.catalog.reload();
    let cur = db.crypt.root_gen();
    let mut report: Resealed = Vec::new();
    let catalog_state = db.catalog.state();
    let mut files: Vec<_> = catalog_state.files.values().filter(|m| !m.row.encrypted.is_empty()).cloned().collect();
    files.sort_by(|a, b| a.row.name.cmp(&b.row.name));
    let mut session = db.txn.session();
    session.set_identity("system", "local");
    // DF-74 (S4): the re-seal is the operator's own act: every file is readable to it
    session.set_readable(Some(txn::all_readable()));
    for m in &files {
        // a file before the cursor's file is done already
        if let Some(cf) = &st.cursor_file {
            if m.row.name.as_str() < cf.as_str() {
                continue;
            }
        }
        let mut from: Option<Vec<u8>> = match (&st.cursor_file, &st.cursor_record) {
            (Some(f), Some(r)) if *f == m.row.name => {
                let mut r = r.clone();
                r.push(0);
                Some(r)
            }
            _ => None,
        };
        let (mut values, mut revisited) = (0u64, st.revisit.len() as u64);
        loop {
            let page = db.sql.range(m.row.ks, from.as_deref(), None, store::Direction::Forward, Some(BATCH))?;
            if page.is_empty() {
                break;
            }
            let last_id = page.last().expect("not empty").0.clone();
            let ids: Vec<Vec<u8>> = page.iter().filter(|(_, d)| needs_reseal(m, d, cur)).map(|(id, _)| id.clone()).collect();
            let (n, held) = reseal_batch(db, &mut session, &catalog_state, m, &ids, cur, &mut st, Some(&last_id))?;
            values += n;
            revisited += held.len() as u64;
            st.resealed += n;
            on_progress(&st);
            commits += 1;
            if stop_after_commits.is_some_and(|n| commits >= n) {
                return Err(BackupError::failed(format!("stopped after {} commits of values (a test)", commits)));
            }
            from = Some({
                let mut l = last_id;
                l.push(0);
                l
            });
            if page.len() < BATCH {
                break;
            }
        }
        // the records that were held: read again, waiting for them this time
        let again = std::mem::take(&mut st.revisit);
        let mut still = Vec::new();
        for chunk in again.chunks(BATCH) {
            let (n, held) = reseal_batch_waiting(db, &mut session, &catalog_state, m, chunk, cur, &mut st)?;
            values += n;
            st.resealed += n;
            still.extend(held);
        }
        st.revisit = still;
        st.cursor_file = Some(m.row.name.clone());
        st.cursor_record = None;
        let mut b = store::Batch::new();
        st.put(&mut b);
        let entry = event(
            db.name(),
            "key.resealed",
            &format!("{} values of {} were sealed again under field root generation {}", values, m.row.name, cur),
            vec![
                ("file", Json::Str(m.row.name.clone())),
                ("values", Json::Num(values.to_string())),
                ("revisit", Json::Num(revisited.to_string())),
                ("from", Json::Num(st.field_root_from.to_string())),
                ("to", Json::Num(cur.to_string())),
            ],
        );
        db.commit(b, &[entry]).map_err(|e| BackupError::failed(format!("the rotation state could not be written: {}", e)))?;
        report.push((m.row.name.clone(), values, revisited));
    }
    verify_resealed(db, &catalog_state, cur)?;
    // done: from now on the live read path accepts only the current generation
    st.phase = PHASE_DONE.into();
    st.cursor_file = None;
    st.cursor_record = None;
    let mut b = store::Batch::new();
    st.put(&mut b);
    db.commit(b, &[]).map_err(|e| BackupError::failed(format!("the rotation state could not be written: {}", e)))?;
    db.crypt.set_accept_kept(false);
    db.catalog.set_encryption_frozen(false);
    let _ = db.catalog.reload();
    on_progress(&st);
    Ok(report)
}

/// True when some encrypted value of the record is of another generation than `cur`.
fn needs_reseal(m: &catalog::FileMeta, data: &[u8], cur: u32) -> bool {
    m.row.encrypted.iter().any(|pos| {
        let v = catalog::rec::field_slice(data, *pos);
        !v.is_empty() && record::enc::value_generation(v).is_some_and(|g| g != cur)
    })
}

/// The record's data with every value of another generation opened under its own generation's key and sealed under the current one.
fn resealed_data(db: &Database, m: &catalog::FileMeta, id: &[u8], data: &[u8], cur: u32) -> Result<Vec<u8>, BackupError> {
    let mut out = data.to_vec();
    for pos in &m.row.encrypted {
        let v = catalog::rec::field_slice(&out, *pos).to_vec();
        if v.is_empty() || !record::enc::value_generation(&v).is_some_and(|g| g != cur) {
            continue;
        }
        let fid = m.row.key_fid(*pos);
        let ring = db.crypt.field_ring(&m.row.id, fid);
        let b = record::enc::Bound { file_id: &m.row.id, fid };
        let plain = record::enc::open_value(&ring, b, id, &v).map_err(|e| BackupError::failed(format!("an encrypted value of {} {} does not open ({}): it is not re-sealed", m.row.name, String::from_utf8_lossy(id), e)))?;
        let sealed = record::enc::seal_value(&ring, b, id, &plain);
        out = catalog::rec::set_field(&out, *pos, &sealed);
    }
    Ok(out)
}

/// Re-seals `ids` in one commit; a record someone holds is left (returned as held).  The state's cursor moves to `cursor` in the same commit.
fn reseal_batch(db: &Database, s: &mut txn::Session, cs: &catalog::State, m: &catalog::FileMeta, ids: &[Vec<u8>], cur: u32, st: &mut RotState, cursor: Option<&[u8]>) -> Result<(u64, Vec<Vec<u8>>), BackupError> {
    // a page with nothing to seal costs no commit: the cursor moves in memory and is written with the next commit (a stop rescans a page)
    if ids.is_empty() {
        st.cursor_file = Some(m.row.name.clone());
        if let Some(c) = cursor {
            st.cursor_record = Some(c.to_vec());
        }
        return Ok((0, Vec::new()));
    }
    let mut tokens = Vec::new();
    let mut held = Vec::new();
    let mut n = 0u64;
    s.begin();
    let specs: Vec<catalog::IndexSpec> = cs.index_specs(&m.row.name).into_iter().filter(|x| x.encrypted && x.blind.is_some()).collect();
    let work = (|| -> Result<(), BackupError> {
        for id in ids {
            // the mandatory write check: nobody else is writing (or holds) the record while it is re-sealed; a held record is read again later
            let tok = match db.locks.begin_write(s.id(), m.row.ks, id) {
                Ok(t) => t,
                Err(_) => {
                    held.push(id.clone());
                    continue;
                }
            };
            tokens.push(tok);
            // read again under the check: a client that wrote since the page was read is seen
            let Some(data) = db.sql.get(m.row.ks, id)? else { continue };
            if !needs_reseal(m, &data, cur) {
                continue;
            }
            let new = resealed_data(db, m, id, &data, cur)?;
            let ix = |s: &mut txn::Session, spec: &catalog::IndexSpec| -> Result<(), BackupError> {
                let old = catalog::index_values_try(spec, id, &data).map_err(|e| BackupError::failed(e.to_string()))?;
                let newe = catalog::index_values_try(spec, id, &new).map_err(|e| BackupError::failed(e.to_string()))?;
                for e in old.iter().filter(|e| !newe.contains(e)) {
                    s.put_raw(spec.ks, &txn::index_key(e, id), None).map_err(|e| BackupError::failed(e.to_string()))?;
                }
                for e in newe.iter().filter(|e| !old.contains(e)) {
                    s.put_raw(spec.ks, &txn::index_key(e, id), Some(&[])).map_err(|e| BackupError::failed(e.to_string()))?;
                }
                Ok(())
            };
            for spec in &specs {
                ix(s, spec)?;
            }
            s.put_raw(m.row.ks, id, Some(&new)).map_err(|e| BackupError::failed(e.to_string()))?;
            n += 1;
        }
        Ok(())
    })();
    let res = match work {
        Ok(()) => {
            st.revisit.extend(held.iter().cloned());
            st.cursor_file = Some(m.row.name.clone());
            if let Some(c) = cursor {
                st.cursor_record = Some(c.to_vec());
            }
            // the state record rides in the same commit as the values: a crash leaves the cursor where the values are
            s.put_raw(ks::ACTION_CONFIRMATIONS, STATE_KEY, Some(st.to_json().to_text().as_bytes())).map_err(|e| BackupError::failed(e.to_string()))?;
            s.commit().map_err(|e| BackupError::failed(format!("a batch of re-sealed values could not be committed: {}", e)))
        }
        Err(e) => {
            s.rollback();
            Err(e)
        }
    };
    for t in tokens {
        db.locks.finish_write(t);
    }
    res.map(|_| (n, held))
}

/// As `reseal_batch` for the revisit list: each record is waited for (up to 30 seconds), then done alone.
fn reseal_batch_waiting(db: &Database, s: &mut txn::Session, cs: &catalog::State, m: &catalog::FileMeta, ids: &[Vec<u8>], cur: u32, st: &mut RotState) -> Result<(u64, Vec<Vec<u8>>), BackupError> {
    let mut n = 0u64;
    let mut still = Vec::new();
    for id in ids {
        let mut done = false;
        for _ in 0..60 {
            let (k, held) = reseal_batch(db, s, cs, m, std::slice::from_ref(id), cur, st, None)?;
            // `reseal_batch` pushed a held record onto the state's revisit list: take it off again, it is being waited for
            st.revisit.retain(|r| r != id);
            if held.is_empty() {
                n += k;
                done = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if !done {
            still.push(id.clone());
        }
    }
    Ok((n, still))
}

/// The verification pass of the finish: no encrypted value of an older generation, and no blind index entry of an older generation, remains.
fn verify_resealed(db: &Database, cs: &catalog::State, cur: u32) -> Result<(), BackupError> {
    for m in cs.files.values().filter(|m| !m.row.encrypted.is_empty()) {
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = db.sql.range(m.row.ks, from.as_deref(), None, store::Direction::Forward, Some(5000))?;
            if page.is_empty() {
                break;
            }
            for (id, data) in &page {
                if needs_reseal(m, data, cur) {
                    return Err(BackupError::failed(format!("the verification found a value of {} {} that is not of field root generation {}: the rekey waits (`wmv key rekey` again finishes it)", m.row.name, String::from_utf8_lossy(id), cur)));
                }
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 5000 {
                break;
            }
        }
        for spec in cs.index_specs(&m.row.name).into_iter().filter(|x| x.encrypted) {
            let mut from: Option<Vec<u8>> = None;
            loop {
                let page = db.sql.range(spec.ks, from.as_deref(), None, store::Direction::Forward, Some(5000))?;
                if page.is_empty() {
                    break;
                }
                for (k, _) in &page {
                    let ok = catalog::decode_index_key(k).is_some_and(|(v, _)| {
                        cur >= 2 && v.len() == 37 && v[0] == catalog::state::SECTION_BLIND_GEN && v[1..5] == cur.to_be_bytes() || cur == 1 && v.first() == Some(&catalog::state::SECTION_BLIND)
                    });
                    if !ok {
                        return Err(BackupError::failed(format!("the verification found an index entry of {} that is not of field root generation {}: the rekey waits", m.row.name, cur)));
                    }
                }
                let mut last = page.last().expect("not empty").0.clone();
                last.push(0);
                from = Some(last);
                if page.len() < 5000 {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_intent_reads_back_as_written_and_has_the_frozen_members_in_order() {
        let it = Intent {
            db: "main".into(),
            db_id: "0123456789abcdef0123456789abcdef".into(),
            state: "swapping".into(),
            db_key_from: 1,
            db_key_to: 2,
            db_key_id_from: "00112233445566ff".into(),
            db_key_id_to: "8899aabbccddeeff".into(),
            field_root_from: 1,
            field_root_to: 2,
            archive_seq: 42,
            archive_hash: "ab".repeat(32),
            audit_head: "cd".repeat(32),
        };
        let t = it.to_text();
        assert!(t.starts_with("{\"kind\": \"rotate.intent/1\", \"db\": \"main\", \"db_id\": "), "{}", t);
        assert!(t.ends_with("}\n"));
        assert_eq!(Intent::parse(&t), Some(it));
        assert_eq!(Intent::parse("{\"kind\": \"other\"}"), None);
    }

    #[test]
    fn a_rotation_state_reads_back() {
        let st = RotState {
            master_to: 1,
            db_key_from: 1,
            db_key_to: 2,
            field_root_from: 1,
            field_root_to: 2,
            phase: PHASE_VALUES.into(),
            cursor_file: Some("ORDERS".into()),
            cursor_record: Some(b"A0007".to_vec()),
            revisit: vec![b"A0003".to_vec()],
            resealed: 5,
            total: 9,
            started_ms: 7,
        };
        assert_eq!(RotState::from_json(&json::parse(&st.to_json().to_text()).unwrap()), Some(st));
    }
}
