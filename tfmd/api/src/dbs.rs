// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The databases the server serves: opening them, their catalog (files and their flags), the
//! records as the API shows and accepts them (masking and encrypting fields), and the hub that
//! wakes event streams.
//!
//! A file is described by its `file/1` record (the catalog crate): its name, keyspace, whether it
//! is *sensitive* (reads are audited), and the positions of its *encrypted* fields.

use crate::err::{ApiError, ApiResult};
use auth::Principal;
use crypto::SecretKey;
use db::Database;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use store::ks;

/// What a masked field shows in place of its value.
pub const MASK: &[u8] = b"***";

/// A file as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub ks: u32,
    /// The file's id (`FileRow::id`): what the keys of its encrypted fields derive from.
    pub id: String,
    pub sensitive: bool,
    pub encrypted: Vec<u32>,
    /// The id each encrypted position's key and sealed values are bound to (`FileRow::key_fids`).
    pub key_fids: std::collections::BTreeMap<u32, u32>,
}

impl FileInfo {
    pub fn of(row: &catalog::FileRow) -> FileInfo {
        FileInfo { name: row.name.clone(), ks: row.ks, id: row.id.clone(), sensitive: row.sensitive, encrypted: row.encrypted.clone(), key_fids: row.key_fids.clone() }
    }

    /// A file with no id: for code that names a file by its number and holds no encrypted field.
    pub fn new(name: &str, ks: u32, sensitive: bool, encrypted: Vec<u32>) -> FileInfo {
        FileInfo { name: name.to_string(), ks, id: String::new(), sensitive, encrypted, key_fids: std::collections::BTreeMap::new() }
    }

    /// The id the key of the encrypted field at `pos` and its sealed values are bound to.
    pub fn key_fid(&self, pos: u32) -> u32 {
        self.key_fids.get(&pos).copied().unwrap_or(catalog::state::LOOSE_KEY_FID + pos)
    }
}

/// An admin's temporary right to read one encrypted field, with the reason given.
#[derive(Debug, Clone)]
pub struct Glass {
    pub user: String,
    pub file: String,
    pub field: u32,
    pub until: Instant,
}

/// Wakes event streams after a commit through the API.
pub struct Hub {
    m: Mutex<u64>,
    cv: Condvar,
}

impl Hub {
    fn new() -> Hub {
        Hub { m: Mutex::new(0), cv: Condvar::new() }
    }
    pub fn notify(&self) {
        *self.m.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.cv.notify_all();
    }
    /// Waits up to `d` for a notification after `seen`; returns the current counter.
    pub fn wait(&self, seen: u64, d: Duration) -> u64 {
        let g = self.m.lock().unwrap_or_else(|e| e.into_inner());
        if *g != seen {
            return *g;
        }
        *self.cv.wait_timeout(g, d).unwrap_or_else(|e| e.into_inner()).0
    }
    pub fn current(&self) -> u64 {
        *self.m.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The subject of a decision the handle makes about a stored record (decrypt, a masked write) with no request in hand: the arms of
/// `decide` that these ask never read the door.  The one place the handle names a door (listed in the source scan).
fn store_subject(p: &Principal) -> auth::authz::Subject<'_> {
    auth::authz::Subject::of_principal(auth::authz::Door::Api, p)
}

pub struct DbHandle {
    pub name: String,
    pub db: Database,
    pub hub: Hub,
    /// Serialises creation of files (keyspace numbers).
    pub catalog_lock: Mutex<()>,
    pub glass: Mutex<Vec<Glass>>,
    /// The catalog's definitions, indexes and integrity rules, installed in the transaction layer.
    pub catalog: Arc<catalog::Catalog>,
    /// Select lists and held query results of this database.
    pub engine: query::Engine,
    /// The deployed programs, compiled and kept current.
    pub programs: programs::deploy::Registry,
    /// Job runs in progress (so a job can be cancelled).
    pub running: programs::jobs::Running,
    /// The answers of `/basic/check` by the hash of the source (bounded; cleared when full).
    pub basic_cache: Mutex<HashMap<[u8; 32], String>>,
}

impl DbHandle {
    /// Writes audit entries of this database.  While its files are rebuilt for a rekey (phase 1) nothing is appended: the call refuses
    /// at once and says so (`db::rekey::note_busy_read`), so the request is answered `409 backup.busy` with `Retry-After` instead of
    /// waiting on the journal.  Every audit write of the API goes through here.
    pub fn audit_append(&self, entries: &[journal::audit::Entry]) -> Result<(), String> {
        if db::rekey::is_held(&self.db) {
            db::rekey::note_busy_read();
            return Err("the database is being rekeyed".to_string());
        }
        self.db.journals().audit.append(entries).map(|_| ()).map_err(|e| e.to_string())
    }

    /// A write refused as stale (412 `record.conflict`) is noted in the audit journal as a failed write of that record, with no values:
    /// the data health counts these per file (`stale_writes`).  Best effort: a journal that cannot be written changes nothing for the
    /// caller, who gets the 412 either way.
    pub fn note_stale_write(&self, actor: &str, client: &str, ks: u32, id: &[u8]) {
        let entry = journal::audit::Entry {
            time_ms: journal::audit::now_ms(),
            session: 0,
            actor: actor.to_string(),
            client: client.to_string(),
            database: self.name.clone(),
            file: ks,
            record_id: id.to_vec(),
            fields: Vec::new(),
            action: journal::audit::Action::Write,
            outcome: journal::audit::Outcome::Failed,
            before: None,
            after: None,
        };
        let _ = self.audit_append(&[entry]);
    }

    /// `409 backup.busy` with `Retry-After`: what a request gets while phase 1 of a rekey of this database rebuilds its files.
    pub fn rekey_busy(&self) -> ApiError {
        ApiError::new(409, "backup.busy", format!("The database {} is being rekeyed: its files are rebuilt under a new key and it takes writes and audited reads again when that is done. Try again in a few seconds.", self.name)).header("Retry-After", "5")
    }

    /// The answer to a request that was in flight while the files of this database were swapped under it (a rekey, a restore): it did not
    /// commit; the same request a moment later is made on the new files.
    pub fn replaced_busy(&self) -> ApiError {
        ApiError::new(409, "backup.busy", format!("The files of the database {} were replaced a moment ago (a rekey or a restore) while this request ran, and it was not made. Try the same request again.", self.name)).header("Retry-After", "5")
    }

    /// The catalog as it stands now: read again when a file record was made or changed behind
    /// its back (`wmv conv` writes them too).
    pub fn catalog_state(&self) -> ApiResult<Arc<catalog::State>> {
        let st = self.catalog.state();
        let version = catalog::state::read_version(self.db.store().as_ref())?;
        let digest = catalog::filerec::digest(self.db.store().as_ref())?;
        if version == st.version && digest == st.files_digest {
            return Ok(st);
        }
        self.catalog.reload_newer().map_err(|e| ApiError::internal(format!("catalog: {}", e)))
    }

    /// The files as the store holds them now - read from the file records, never from the loaded
    /// catalog (a read that reloads the catalog could install an older state over a change that
    /// is being committed).
    pub fn files(&self) -> ApiResult<Vec<FileInfo>> {
        Ok(catalog::filerec::list(self.db.store().as_ref())?.iter().map(|(row, _)| FileInfo::of(row)).collect())
    }

    pub fn file(&self, name: &str) -> ApiResult<Option<FileInfo>> {
        Ok(catalog::filerec::get(self.db.store().as_ref(), name)?.map(|(row, _)| FileInfo::of(&row)))
    }

    pub fn file_by_ks(&self, files: &[FileInfo], k: u32) -> Option<String> {
        files.iter().find(|f| f.ks == k).map(|f| f.name.clone())
    }

    /// The key of the encrypted field at position `pos`: derived from the installation's key, the
    /// database's id, the file's id and the field's key id, so no key is stored.
    pub fn field_key(&self, file: &FileInfo, pos: u32) -> SecretKey {
        self.db.crypt().field_key(&file.id, file.key_fid(pos))
    }

    /// The keys of the encrypted field at `pos` across key generations: the one in use seals, and the live read path opens a value of the
    /// generation it names (an older one only while the database's values are being sealed again after a rekey).
    pub fn field_ring(&self, file: &FileInfo, pos: u32) -> record::enc::FieldRing {
        self.db.crypt().field_ring(&file.id, file.key_fid(pos))
    }

    /// What a value at the encrypted position `pos` is bound to, besides the record id.
    pub fn bound<'a>(&self, file: &'a FileInfo, pos: u32) -> record::enc::Bound<'a> {
        record::enc::Bound { file_id: &file.id, fid: file.key_fid(pos) }
    }

    /// True when the caller may read this field in clear: granted, or an elevated admin's break glass.
    pub fn may_decrypt(&self, p: &Principal, file: &str, field: u32) -> bool {
        // (`field.decrypt`: granted; else, in admin mode, a live break-glass entry - asked only on a miss)
        let subject = store_subject(p);
        auth::authz::decide(&subject, auth::authz::Privilege::FieldDecrypt, &auth::authz::Object::db(&self.name).file(file).field(field), &crate::facts::GlassFacts(self)).is_ok()
    }

    /// A live break-glass entry of this person for this field (the fact `field.decrypt` asks, only for a person in admin mode).
    pub(crate) fn live_glass(&self, user: &str, file: &str, field: u32) -> bool {
        let now = Instant::now();
        let mut g = self.glass.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|x| x.until > now);
        g.iter().any(|x| x.user == user && x.file == file && x.field == field)
    }

    /// The stored bytes of a record as the caller may see them: encrypted fields in clear for
    /// those who may decrypt, masked for the rest. Returns the data and the numbers of the
    /// fields that were masked and of those shown in clear.
    pub fn present(&self, p: &Principal, file: &FileInfo, id: &[u8], stored: &[u8]) -> (Vec<u8>, Vec<u32>, Vec<u32>) {
        let mut data = stored.to_vec();
        let (mut masked, mut clear) = (Vec::new(), Vec::new());
        let nfields = stored.split(|&b| b == record::FIELD_MARK).count() as u32;
        for &f in &file.encrypted {
            if f > nfields {
                continue;
            }
            if self.may_decrypt(p, &file.name, f) {
                match record::enc::decrypt_field_ring(&self.field_ring(file, f), self.bound(file, f), id, f as usize, &data) {
                    Ok(d) => {
                        data = d;
                        clear.push(f);
                    }
                    // an empty field holds nothing to open
                    Err(_) if catalog::rec::field_slice(&data, f).is_empty() => clear.push(f),
                    // a value of a generation no key of this database opens (retired): the request is answered `key.generation_retired`
                    // (row 30) by the layer that answers it, not shown masked
                    Err(record::enc::FieldError::Retired(g)) => {
                        // (a value this read took before phase 2 of a rekey ended, and the database no longer holds - the re-seal replaced
                        // it - is not retired: it opens with the kept root it was sealed under, R2b fix 4)
                        let seen_before_the_end_of_phase_2 = if db::rekey::live_value_is_of(&self.db, file.ks, id, f, g) {
                            None
                        } else {
                            let mut ring = self.field_ring(file, f);
                            ring.accept_kept = true;
                            record::enc::decrypt_field_ring(&ring, self.bound(file, f), id, f as usize, &data).ok()
                        };
                        if let Some(d) = seen_before_the_end_of_phase_2 {
                            data = d;
                            clear.push(f);
                            continue;
                        }
                        record::enc::note_retired(g);
                        if let Ok(d) = record::enc::mask_field(f as usize, &data, MASK) {
                            data = d;
                        }
                        masked.push(f);
                    }
                    // a value that does not open is never shown as it is stored (it may be plaintext put there,
                    // or a value that is not this record's): it is masked, and listed as masked
                    Err(_) => {
                        if let Ok(d) = record::enc::mask_field(f as usize, &data, MASK) {
                            data = d;
                        }
                        masked.push(f);
                    }
                }
            } else if let Ok(d) = record::enc::mask_field(f as usize, &data, MASK) {
                data = d;
                masked.push(f);
            }
        }
        (data, masked, clear)
    }

    /// The date, time and datetime fields of `file` as the catalog holds them now (what the JSON
    /// view converts and the input conversion reads).
    pub fn temporal(&self, file: &FileInfo) -> catalog::rules::Temporal {
        self.catalog.state().files.get(&file.name).map(catalog::rules::Temporal::of).unwrap_or_default()
    }

    /// `present`, then the stored digits of date, time and datetime fields shown in the ISO form (the
    /// default view); `raw` keeps the digits (`?view=raw`).  What is masked or not valid is shown as it is.
    pub fn present_view(&self, p: &Principal, file: &FileInfo, id: &[u8], stored: &[u8], tp: &catalog::rules::Temporal, raw: bool) -> (Vec<u8>, Vec<u32>, Vec<u32>) {
        let (data, masked, clear) = self.present(p, file, id, stored);
        if raw || tp.is_empty() {
            return (data, masked, clear);
        }
        let data = tp.to_iso(&data).unwrap_or(data);
        (data, masked, clear)
    }

    /// The bytes to store for a write by `p`: encrypted fields sealed. A field sent back as the
    /// mask stays as it was; changing an encrypted field needs the right to decrypt it.  A date,
    /// time or datetime given in the ISO form is stored as the digits.
    pub fn prepare(&self, p: &Principal, file: &FileInfo, id: &[u8], incoming: &[u8], existing: Option<&[u8]>) -> ApiResult<Vec<u8>> {
        let tp = self.temporal(file);
        let converted = tp.from_input(incoming);
        let incoming: &[u8] = converted.as_deref().unwrap_or(incoming);
        let mut data = incoming.to_vec();
        for &f in &file.encrypted {
            let inc: Vec<Vec<u8>> = incoming.split(|&b| b == record::FIELD_MARK).map(|x| x.to_vec()).collect();
            let new_field = inc.get(f as usize - 1).cloned().unwrap_or_default();
            let old_field: Option<Vec<u8>> = existing
                .and_then(|e| e.split(|&b| b == record::FIELD_MARK).nth(f as usize - 1).map(|x| x.to_vec()))
                .filter(|x| !x.is_empty());
            let set = |data: &mut Vec<u8>, text: Vec<u8>| {
                let mut fields: Vec<Vec<u8>> = data.split(|&b| b == record::FIELD_MARK).map(|x| x.to_vec()).collect();
                if fields.len() < f as usize {
                    fields.resize(f as usize, Vec::new());
                }
                fields[f as usize - 1] = text;
                *data = fields.join(&record::FIELD_MARK);
            };
            if new_field == MASK {
                match old_field {
                    Some(o) => set(&mut data, o),
                    // the mask of a field that holds nothing: it stays empty (a client may send a whole shown record back)
                    None => set(&mut data, Vec::new()),
                }
            } else if !self.may_decrypt(p, &file.name, f) {
                if !new_field.is_empty() || old_field.is_some() {
                    // (`field.write_encrypted`: a field masked for this caller is not changed by them)
                    let subject = store_subject(p);
                    if let Err(d) = auth::authz::decide(&subject, auth::authz::Privilege::FieldWriteEncrypted, &auth::authz::Object::db(&self.name).masked(true), &auth::authz::NoFacts) {
                        return Err(ApiError::from(d).with("field", auth::jx::s(&crate::recshape::name_at(self, &file.name, f))));
                    }
                }
            } else if !new_field.is_empty() {
                data = record::enc::encrypt_field_ring(&self.field_ring(file, f), self.bound(file, f), id, f as usize, &data).map_err(ApiError::internal)?;
            }
        }
        Ok(data)
    }

    /// The next free keyspace number for a new file.
    pub fn next_ks(&self) -> ApiResult<u32> {
        Ok(self.files()?.iter().map(|f| f.ks).max().unwrap_or(ks::FIRST_USER - 1).max(ks::FIRST_USER - 1) + 1)
    }
}

/// A hash of a record's stored bytes.  Never an answer's ETag (that is the keyed ETag of what the caller sees,
/// `recshape::record_etag`); only a private tag a bulk plan and its undo compare, and what stored bytes are tested against.
pub fn etag(stored: &[u8]) -> String {
    format!("\"{}\"", crypto::to_hex(&crypto::hash(stored)[..16]))
}

/// The databases of one data directory, opened when first used.
pub struct Databases {
    dir: PathBuf,
    /// The system: THE opener of databases (`System::open_database`), so what it reads of a
    /// database's settings is the open database this registry serves.
    sys: Arc<auth::System>,
    open: Mutex<HashMap<String, Arc<DbHandle>>>,
    /// The cells held for paging, the one budget every database's held results draw from (the whole server's).
    held: Arc<query::HeldBudget>,
    /// How many records a file holds before a scan of it is a large query (`query.large_records`; only the tests change it).
    large_records: std::sync::atomic::AtomicUsize,
}

impl Databases {
    /// The keys of a database come from its own handle (`Database::crypt`: the master key and the
    /// database's id); the databases are opened through `sys`.
    pub fn new(dir: &Path, sys: Arc<auth::System>, held: Arc<query::HeldBudget>) -> Databases {
        Databases { dir: dir.to_path_buf(), sys, open: Mutex::new(HashMap::new()), held, large_records: std::sync::atomic::AtomicUsize::new(limits::QUERY_LARGE_RECORDS) }
    }

    /// A test build's seam: the records a scan passes to be large.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_large_records(&self, n: usize) {
        self.large_records.store(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// The names of the databases in the data directory (the system database excluded).
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".wmv")).map(str::to_string))
                    .filter(|n| n != auth::SYSTEM_NAME && auth::valid_name(n))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// The database, opened on first use; None when there is no such database.
    pub fn get(&self, name: &str) -> ApiResult<Option<Arc<DbHandle>>> {
        if name == auth::SYSTEM_NAME || !auth::valid_name(name) {
            return Ok(None);
        }
        let mut m = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = m.get(name) {
            // a restore's swap replaced the files behind this handle: it is closed, and the database is opened again
            if h.db.is_current() {
                return Ok(Some(h.clone()));
            }
            m.remove(name);
        }
        let Some(db) = self.sys.open_database(name).map_err(ApiError::internal)? else { return Ok(None) };
        let catalog = db.catalog().clone();
        let h = Arc::new(DbHandle {
            name: name.to_string(),
            db,
            hub: Hub::new(),
            catalog_lock: Mutex::new(()),
            glass: Mutex::new(Vec::new()),
            programs: programs::deploy::Registry::new(catalog.scope),
            running: programs::jobs::Running::default(),
            basic_cache: Mutex::new(HashMap::new()),
            catalog,
            engine: {
                let mut e = query::Engine::with_budget(self.held.clone());
                e.limits.large_records = self.large_records.load(std::sync::atomic::Ordering::SeqCst);
                e
            },
        });
        m.insert(name.to_string(), h.clone());
        // DF-55: what a catalog change does to a program it breaks is the database's setting, read at every load
        let (sys, dbname) = (self.sys.clone(), name.to_string());
        h.programs.set_hold_source(Arc::new(move || sys.db_value(&dbname, "programs.on_catalog_break").to_text() != "run"));
        // The computed fields of this database may call its deployed functions from the start.
        if let Ok(st) = h.catalog_state() {
            let _ = h.programs.current(&h.db, st.version);
        }
        Ok(Some(h))
    }

    pub fn opened(&self) -> Vec<Arc<DbHandle>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect()
    }
}
