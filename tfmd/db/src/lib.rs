// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A `Database`: one database as the server holds it (design section 1) - its SQLCipher file,
//! its key file (the database key wrapped by the master key), the store, a lock manager, the
//! audit journal and the transaction archive, with the transaction layer on top.
//!
//! Files, for a database named by the path `<base>`:
//! `<base>.wmv` (data; a file of the project's first name, `<base>.tfmd`, is renamed once when the database is opened), `<base>.key` (wrapped database key), `<base>.audit`, `<base>.wal-archive`.

pub mod backup;
pub mod dates;
pub mod health;
pub mod keyfile;
pub mod keys;
pub mod layout;
pub mod master;
pub mod migrate;
pub mod moverec;
pub mod recovery;
pub mod recoveryin;
pub mod rekey;
pub mod renamed;
pub mod sealedkit;
pub mod share;
mod verifymove;

pub use keyfile::{KeyFile, SystemKeys};
pub use keys::{field_key_v1, field_key_v2, field_root, new_db_id, purpose_key, Crypt, PURPOSE_LABELS};
pub use moverec::MoveRecord;

use crypto::SecretKey;
use journal::archive::{self, Archive};
use journal::audit::{self, Action, AuditJournal, Entry, Outcome, Verified, VerifyError};
use journal::{JournalError, Journals};
use locks::LockManager;
use std::ffi::OsString;
use std::fmt;
use std::fs::OpenOptions;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::{ks, ReadOnly, Reader, SqlStore, Store};

/// The key of the one record of the `DB_ID` keyspace, and of the one of `MOVE_RECORD`.
pub(crate) const DB_ID_KEY: &[u8] = b"db_id";
pub(crate) const MOVE_RECORD_KEY: &[u8] = b"move";

#[derive(Debug)]
pub enum Error {
    /// A file of the database exists already (create).
    Exists(PathBuf),
    /// `<base>.wmv` or another of its files is missing (open).
    Missing(PathBuf),
    /// The master key does not unwrap the key file, or the key file is damaged.
    KeyFile(String),
    Store(store::Error),
    Journal(JournalError),
    /// A failure that is about one file of the database: it is named.
    File { file: PathBuf, detail: String },
    /// The archive is shorter than the database says it should be (frames were removed).
    ArchiveBehind { database: u64, archive: u64 },
    /// The archive ends before the last frame the audit journal anchored.
    ArchiveShort { anchored: u64, archive: u64 },
    /// The archive's frame at the anchored number is not the one the audit journal anchored.
    ArchiveMismatch { frame: u64 },
    Io(String),
    /// The catalog (definitions, indexes, rules) cannot be loaded: nothing may write unindexed.
    Catalog(String),
    /// Another process owns the database (it holds the lock).
    InUse { name: String, pid: Option<u32>, command: String },
    /// The move to the current storage format failed; nothing of the old files was lost.
    Move(String),
    /// The database is in an older storage format and the move refuses it, for these reasons;
    /// nothing was changed.
    Refused { database: String, reasons: Vec<String> },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Exists(p) => write!(f, "{} already exists", p.display()),
            Error::Missing(p) => write!(f, "{} is missing", p.display()),
            Error::KeyFile(m) => write!(f, "key file: {}", m),
            Error::Store(e) => write!(f, "{}", e),
            Error::Journal(e) => write!(f, "{}", e),
            Error::File { file, detail } => write!(f, "{}: {}", file.display(), detail),
            Error::ArchiveBehind { database, archive } => write!(
                f,
                "the transaction archive ends at batch {} but the database has applied batch {}",
                archive, database
            ),
            Error::ArchiveShort { anchored, archive } => write!(
                f,
                "the transaction archive ends at frame {} but the audit journal anchored frame {}",
                archive, anchored
            ),
            Error::ArchiveMismatch { frame } => {
                write!(f, "frame {} of the transaction archive is not the frame the audit journal anchored", frame)
            }
            Error::Io(m) => write!(f, "i/o error: {}", m),
            Error::InUse { name, pid, command } => {
                let who = match (pid, command.is_empty()) {
                    (Some(p), false) => format!(" (pid {}, {})", p, command),
                    (Some(p), true) => format!(" (pid {})", p),
                    _ => String::new(),
                };
                write!(f, "{} is in use by another wmv process{}: use the API, or stop that process", name, who)
            }
            Error::Catalog(m) => write!(f, "the catalog cannot be loaded, so the database is not opened for writing: {}", m),
            Error::Move(m) => write!(f, "moving the database to the current storage format failed: {}", m),
            Error::Refused { database, reasons } => {
                write!(f, "{} is in an older storage format and cannot be moved to the current one yet; nothing was changed:", database)?;
                for r in reasons {
                    write!(f, "\n  - {}", r)?;
                }
                write!(f, "\nfix these (docs/upgrading.md says how) and open it again; `wmv db migrate --dry-run {}` lists them without changing anything", database)
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<store::Error> for Error {
    fn from(e: store::Error) -> Self {
        Error::Store(e)
    }
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self {
        Error::Journal(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The extension the data file had before the product was renamed to WebMV (adopted once, `Paths::adopt_old_name`).
pub const OLD_DATA_EXT: &str = ".tfmd";

/// The one-time rename of a data directory's databases made under the project's first name: every top-level regular file
/// `NAME.tfmd` that has no `NAME.wmv` beside it becomes `NAME.wmv` (folders of kept old files, `NAME.format2/`, are not touched).
/// Returns one line for each rename done and for each refusal (both names present, a rename that failed) - for the log - and the
/// names of the databases renamed, so the caller can audit each move in the SYSTEM audit journal.
/// A database that is OPENED under its old name renames itself and audits the move in its own journal (`Paths::adopt_old_name`);
/// this is the pass of a command that opens the directory but not every database in it.
pub fn adopt_dir(dir: &Path) -> Adopted {
    let mut said = Vec::new();
    let mut renamed = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return Adopted { said, renamed } };
    let mut stems: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(OLD_DATA_EXT).map(str::to_string))
        .filter(|n| !n.is_empty())
        .collect();
    stems.sort();
    for stem in stems {
        let p = Paths::of(&dir.join(&stem));
        match p.adopt_old_name() {
            Ok(true) => {
                said.push(format!("{}{} was renamed to {}.wmv (the product's new name)", stem, OLD_DATA_EXT, stem));
                renamed.push(stem);
            }
            Ok(false) => {}
            Err(m) => said.push(m),
        }
    }
    Adopted { said, renamed }
}

/// What `adopt_dir` did: the lines for the log, and the databases whose data file it renamed.
#[derive(Debug, Default)]
pub struct Adopted {
    pub said: Vec<String>,
    pub renamed: Vec<String>,
}

/// The four files of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub base: PathBuf,
    pub data: PathBuf,
    pub key: PathBuf,
    pub audit: PathBuf,
    pub archive: PathBuf,
}

impl Paths {
    /// The files of the database whose path (without extension) is `base`.
    pub fn of(base: &Path) -> Paths {
        let with = |ext: &str| -> PathBuf {
            let mut s: OsString = base.as_os_str().to_owned();
            s.push(ext);
            PathBuf::from(s)
        };
        Paths { base: base.to_path_buf(), data: with(".wmv"), key: with(".key"), audit: with(".audit"), archive: with(".wal-archive") }
    }

    /// As `of`, for READING without renaming anything: when `<base>.wmv` is not there and `<base>.tfmd` is (a database made under
    /// the project's first name, not opened yet), the data file is the old one.
    pub fn of_existing(base: &Path) -> Paths {
        let mut p = Paths::of(base);
        if std::fs::symlink_metadata(&p.data).is_err() && std::fs::symlink_metadata(p.old_data()).is_ok() {
            p.data = p.old_data();
        }
        p
    }

    /// As `of`, but a path ending in `.wmv` (or in `.tfmd`, the name of the data file before the product was renamed) names
    /// the data file and is cut back to the base.
    pub fn from_arg(arg: &Path) -> Paths {
        use std::os::unix::ffi::OsStrExt;
        let bytes = arg.as_os_str().as_bytes();
        match bytes.strip_suffix(b".wmv").or_else(|| bytes.strip_suffix(b".tfmd")) {
            Some(rest) if !rest.is_empty() => Paths::of(Path::new(std::ffi::OsStr::from_bytes(rest))),
            _ => Paths::of(arg),
        }
    }

    /// `<base>.tfmd`: where the data file was kept before the product was renamed to WebMV.
    pub fn old_data(&self) -> PathBuf {
        let mut s: OsString = self.base.as_os_str().to_owned();
        s.push(OLD_DATA_EXT);
        PathBuf::from(s)
    }

    /// The one-time rename of a database made under the project's first name: `<base>.tfmd` becomes `<base>.wmv` (and the
    /// SQLite side files beside it, when a stop left any).  Ok(true) when it renamed, Ok(false) when there was nothing to
    /// rename; Err names the two files when BOTH exist (nothing is chosen for the administrator).
    pub fn adopt_old_name(&self) -> std::result::Result<bool, String> {
        let old = self.old_data();
        if std::fs::symlink_metadata(&old).is_err() {
            return Ok(false);
        }
        if std::fs::symlink_metadata(&self.data).is_ok() {
            return Err(format!("both {} and {} exist: the first is the old name of the data file; remove or move one of them", old.display(), self.data.display()));
        }
        match std::fs::rename(&old, &self.data) {
            Ok(()) => {}
            // another process opening the same database renamed it first
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(&self.data).is_ok() => return Ok(false),
            Err(e) => return Err(format!("{} could not be renamed to {}: {}", old.display(), self.data.display(), master::reason(&e))),
        }
        renamed::note(&self.base);
        for side in ["-wal", "-shm"] {
            let (mut from, mut to): (OsString, OsString) = (old.as_os_str().to_owned(), self.data.as_os_str().to_owned());
            from.push(side);
            to.push(side);
            if std::fs::symlink_metadata(&from).is_ok() {
                let _ = std::fs::rename(&from, &to);
            }
        }
        Ok(true)
    }

    pub fn all(&self) -> [&Path; 4] {
        [&self.data, &self.key, &self.audit, &self.archive]
    }

    /// True when any of the four files (or a link by that name), or the data file under its old name, exists.
    pub fn any_exists(&self) -> bool {
        self.all().iter().any(|p| std::fs::symlink_metadata(p).is_ok()) || std::fs::symlink_metadata(self.old_data()).is_ok()
    }

    /// The directory a move from storage format 1 keeps the old files in (`<base>.format1`).
    pub fn backup_dir(&self) -> PathBuf {
        migrate::backup_dir_of(self)
    }

    /// The directory the move from storage format 2 keeps the old files in (`<base>.format2`).
    pub fn backup_dir_v2(&self) -> PathBuf {
        migrate::backup_dir_v2_of(self)
    }

    /// `<base>.key.prev`: the key file a rewrite replaced, kept until the next successful open.
    pub fn key_prev(&self) -> PathBuf {
        keyfile::prev_path(self)
    }

    /// What a move that did not finish leaves beside the database, and that exists now: the
    /// `.new` files, the move-ready marker and the `.partial` backup directory.  A database is
    /// never made, and nothing is adopted, while any of it is there.
    pub fn move_leftovers(&self) -> Vec<PathBuf> {
        migrate::leftovers_of(self).into_iter().filter(|p| std::fs::symlink_metadata(p).is_ok()).collect()
    }

    /// Removes the four files and what SQLite, the archive and an unfinished move leave beside
    /// them (`-wal`, `-shm`, `.torn` and `.torn.N`, the `.new` files, the move-ready marker, the
    /// `.partial` directory).  It REFUSES, removing nothing, when `<base>.format1/` exists: the
    /// old files a move kept are removed only by `remove_all_and_backup`.  Err is the reason.
    pub fn remove_all(&self) -> std::result::Result<(), String> {
        for backup in [self.backup_dir(), self.backup_dir_v2()] {
            if std::fs::symlink_metadata(&backup).is_ok() {
                return Err(format!(
                    "{} exists (the old files a move to a newer storage format kept): nothing was removed; remove that directory yourself, or ask for it to be removed too",
                    backup.display()
                ));
            }
        }
        self.remove_files()
    }

    /// As `remove_all`, and the directories of old files too (only the four files the move put
    /// there; anything else in them stops the removal, which names it).
    pub fn remove_all_and_backup(&self) -> std::result::Result<(), String> {
        self.remove_files()?;
        migrate::remove_backup_dir(self)?;
        migrate::remove_backup_dir_v2(self)
    }

    /// The removal itself, without the backup directory.
    fn remove_files(&self) -> std::result::Result<(), String> {
        let mut first: Option<String> = None;
        let mut note = |p: &Path, e: std::io::Error| {
            if e.kind() != std::io::ErrorKind::NotFound && first.is_none() {
                first = Some(format!("{}: {}", p.display(), master::reason(&e)));
            }
        };
        // the key file a rewrite kept
        if let Err(e) = std::fs::remove_file(self.key_prev()) {
            note(&self.key_prev(), e);
        }
        // the line a swap wrote (a database made again under the name starts at line 0)
        let line = backup::line::path_of(&self.base);
        if let Err(e) = std::fs::remove_file(&line) {
            note(&line, e);
        }
        for p in self.all() {
            for ext in ["", "-wal", "-shm"] {
                let mut s = p.as_os_str().to_owned();
                s.push(ext);
                let s = PathBuf::from(s);
                if let Err(e) = std::fs::remove_file(&s) {
                    note(&s, e);
                }
            }
            // `.torn`, `.torn.1`, ...: what the archive set aside, every one.
            if let (Some(dir), Some(name)) = (p.parent(), p.file_name()) {
                let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
                let prefix = format!("{}.torn", name.to_string_lossy());
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for e in entries.flatten() {
                        let n = e.file_name().to_string_lossy().into_owned();
                        let rest = n.strip_prefix(&prefix);
                        if rest.is_some_and(|r| r.is_empty() || (r.starts_with('.') && r[1..].chars().all(|c| c.is_ascii_digit()) && r.len() > 1)) {
                            if let Err(err) = std::fs::remove_file(e.path()) {
                                note(&e.path(), err);
                            }
                        }
                    }
                }
            }
        }
        if let Err(e) = migrate::remove_partials(self) {
            if first.is_none() {
                first = Some(e.to_string());
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// Becomes the one owner of the database: an exclusive, non-blocking flock on `<base>.lock`,
/// held as long as the returned file lives. The holder's pid and command are written into the
/// file for the message a second process gets; the lock, not the text, is the truth.
fn take_lock(paths: &Paths, name: &str) -> Result<std::fs::File> {
    let mut lp = paths.base.as_os_str().to_owned();
    lp.push(".lock");
    let lp = PathBuf::from(lp);
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&lp).map_err(io)?;
    if !oslayer::try_lock_exclusive(&f) {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut f, &mut text);
        let mut lines = text.lines();
        let pid = lines.next().and_then(|l| l.trim().parse().ok());
        let command = lines.next().unwrap_or("").to_string();
        return Err(Error::InUse { name: name.to_string(), pid, command });
    }
    let args: Vec<String> = std::env::args().take(3).map(|a| {
        if a.contains('/') { a.rsplit('/').next().unwrap_or("").to_string() } else { a }
    }).collect();
    let command = args.iter().filter(|a| !a.starts_with("--")).take(2).cloned().collect::<Vec<_>>().join(" ");
    f.set_len(0).map_err(io)?;
    std::io::Write::write_all(&mut f, format!("{}\n{}\n", std::process::id(), command).as_bytes()).map_err(io)?;
    Ok(f)
}

/// A file inside a backup is never opened as a database (backup design 1 [B 18]): a backup is read by the restore.
pub(crate) fn refuse_backup(base: &Path) -> Result<()> {
    if backup::is_inside_a_backup(base) {
        return Err(Error::File {
            file: Paths::of(base).data,
            detail: "is a file of a backup, and a backup is never opened as a database; put it back with `wmv backup restore` (check it with `wmv backup verify`)".into(),
        });
    }
    Ok(())
}

fn io(e: std::io::Error) -> Error {
    Error::Io(master::reason(&e))
}

/// The database key of the key file of `paths`, of either version (the move and the readers of old files).
pub(crate) fn read_key_file(paths: &Paths, master_key: &SecretKey) -> Result<SecretKey> {
    Ok(keyfile::read_any(paths, master_key)?.db_key().clone())
}

/// A handle to an open database. Clones share everything, including the file lock (see `share`).
#[derive(Clone)]
pub struct Database {
    name: String,
    paths: Paths,
    sql: Arc<SqlStore>,
    locks: Arc<LockManager>,
    journals: Arc<Journals>,
    txn: Arc<txn::Database>,
    catalog: Arc<catalog::Catalog>,
    /// The keys this process can derive for the database (from the master key and the database's id).
    crypt: Crypt,
    /// The key file as it was read when the database was opened (version 2): the generations, the slots, the
    /// system database's keys.
    keyfile: Arc<KeyFile>,
    /// The exclusive lock on `<base>.lock`: one owner per database, for as long as it is open.
    _lock: Arc<std::fs::File>,
}

impl Database {
    /// Makes a new database (see `create_files`); with sharing on (`share::enable`) the new
    /// database is the process's open one from then on.
    pub fn create(base: &Path, master: &SecretKey) -> Result<Database> {
        Database::create_at(base, master, keyfile::MASTER_GEN)
    }

    /// As `create`, for a master key that is generation `master_gen` (the number the key file's header names: a database made after a
    /// master key rotation, or while one runs, is made under the master in use and carries its number).
    pub fn create_at(base: &Path, master: &SecretKey, master_gen: u32) -> Result<Database> {
        let mut g = share::gate();
        let d = Database::create_files(base, master, master_gen)?;
        g.publish(base, &d);
        Ok(d)
    }

    /// Opens an existing database; with sharing on, a database this process has open already is
    /// shared instead of refused.
    pub fn open(base: &Path, master: &SecretKey) -> Result<Database> {
        let mut g = share::gate();
        if let Some(d) = g.lookup(base) {
            return Ok(d);
        }
        let d = Database::open_files(base, master)?;
        g.publish(base, &d);
        Ok(d)
    }

    /// Makes a new database: a fresh random database key wrapped by `master` into the key
    /// file, the data file, the audit journal and the archive. Refuses if any of the four
    /// files exists; if making one fails, the ones made are removed.
    fn create_files(base: &Path, master: &SecretKey, master_gen: u32) -> Result<Database> {
        refuse_backup(base)?;
        let paths = Paths::of(base);
        if let Some(p) = paths.all().into_iter().find(|p| std::fs::symlink_metadata(p).is_ok()) {
            return Err(Error::Exists(p.to_path_buf()));
        }
        if std::fs::symlink_metadata(paths.old_data()).is_ok() {
            return Err(Error::Exists(paths.old_data()));
        }
        // What an unfinished move of an earlier database of this name left is never adopted by
        // a new one (`remove_all` clears it).
        if let Some(p) = paths.move_leftovers().into_iter().next() {
            return Err(Error::Exists(p));
        }
        let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lock = take_lock(&paths, &name)?;
        // The database's id is a recorded fact: 128 random bits, written once in the key file, the data file and
        // the header of every archive file - never derived again.
        let db_id = keys::new_db_id();
        let kf = KeyFile::create_at(&name, master, &db_id, name == migrate::SYSTEM_NAME, master_gen);
        let db_key = kf.db_key.key().clone();
        let made = (|| -> Result<Database> {
            keyfile::write_new(&paths, master, &kf)?;
            let sql = Arc::new(SqlStore::create(&paths.data, &db_key)?);
            // Written once without a frame of its own: every key of the database derives from it.
            let mut first = store::Batch::new();
            first.put(ks::DB_ID, DB_ID_KEY, db_id.as_bytes());
            Store::batch(sql.as_ref(), first)?;
            let audit = AuditJournal::create(&paths.audit, &db_key)?;
            // Only the owner reads the files (the key and the archive are made 0600 already).
            for p in [&paths.data, &paths.audit] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
            }
            let arch = Archive::create_for(&paths.archive, &db_key, &db_id, kf.db_key_gen())?;
            let db = Database::assemble(name.clone(), paths.clone(), sql, Journals::new(audit, arch), lock, kf.clone())?;
            db.journals.record(db.event("database created"))?;
            Ok(db)
        })();
        if made.is_err() {
            let _ = paths.remove_files();
        }
        made
    }

    /// Opens an existing database. A batch that the archive holds and the data file lacks (a
    /// stop between the two) is applied; an archive shorter than the data file is refused.
    fn open_files(base: &Path, master: &SecretKey) -> Result<Database> {
        refuse_backup(base)?;
        let paths = Paths::of(base);
        // A database made under the project's first name is renamed once (`NAME.tfmd` -> `NAME.wmv`); the move is audited in the system journal, not here.
        let renamed = paths.adopt_old_name().map_err(|detail| Error::File { file: paths.old_data(), detail })?;
        for p in [&paths.data, &paths.audit, &paths.archive] {
            if std::fs::symlink_metadata(p).is_err() {
                return Err(Error::Missing(p.to_path_buf()));
            }
        }
        let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Only the owner may open the journals: opening them repairs their tails.
        let lock = take_lock(&paths, &name)?;
        // A swap that stopped half way is undone or finished before anything is opened (backup design 3).
        let pending = backup::swap::recover(&paths, &name)?;
        // a rekey that stopped part way is finished forward (its `.next` files are complete) or discarded (they are not) before the key
        // file is read: the key file's slots and the files must agree
        rekey::recover(&paths, master)?;
        let read = keyfile::read_any(&paths, master)?;
        let db_key = read.db_key().clone();
        let mut moved_now = false;
        // A file of storage format 1 or 2 is refused by `SqlStore::open` before anything is written to it: the
        // move runs (it holds the lock taken above), then the open is made again.
        let sql = match SqlStore::open(&paths.data, Some(&db_key)) {
            Err(store::Error::OldFormat(from)) => {
                if matches!(read, keyfile::Read::V2(_)) {
                    return Err(Error::KeyFile(format!(
                        "{} is a version 2 key file but {} is in storage format {}: the two do not belong together (the previous key file may be {})",
                        paths.key.display(),
                        paths.data.display(),
                        from,
                        paths.key_prev().display()
                    )));
                }
                // Run as another user (root), the move would leave files the service cannot
                // open: refused, naming `wmv db migrate`, which hands them back.
                migrate::refuse_foreign_owner(&paths, &name)?;
                // the master key opens the encrypted dates the move rewrites
                // and the switches the system database holds for this database, which the move takes into its own settings
                let held = migrate::held_for(&paths.base, &name, master)?;
                let opts = migrate::Options { field_root: Some(field_root(master)), held: Some(held), master: Some(master.clone()), ..migrate::Options::default() };
                migrate::move_database(&paths, &name, &db_key, &opts)?;
                moved_now = true;
                SqlStore::open(&paths.data, Some(&db_key))?
            }
            other => other?,
        };
        // A move that stopped after its commit: the new journals and the new key file take their places
        // before either is opened (when they are the ones that move built).
        if migrate::finish_pending(&paths, &db_key, master)? {
            moved_now = true;
        }
        // From here the database is in the current format, and so is its key file (version 2).
        let kf = match keyfile::read_any(&paths, master)? {
            keyfile::Read::V2(k) => *k,
            keyfile::Read::V1 { .. } => {
                return Err(Error::KeyFile(format!(
                    "{} is a version 1 key file beside a data file in the current storage format: the key file was not moved with it (the one the move replaced is kept in {} or in {})",
                    paths.key.display(),
                    paths.backup_dir_v2().display(),
                    paths.backup_dir().display()
                )))
            }
        };
        let sql = Arc::new(sql);
        let named = |p: &Path| {
            let p = p.to_path_buf();
            move |e: JournalError| Error::File { file: p.clone(), detail: e.to_string() }
        };
        let audit = AuditJournal::open(&paths.audit, &db_key).map_err(named(&paths.audit))?;
        let arch = Archive::open(&paths.archive, &db_key).map_err(named(&paths.archive))?;
        // The fork a swap made is written into the audit journal before the journal and the archive are compared.
        if let Some(p) = &pending {
            backup::swap::finish_in_open(&paths, p, &audit, &arch)?;
        }
        // The database's id is ONE recorded fact kept in three places: the data file, the key file and the header
        // of the archive.  Open compares them and refuses on a difference, naming the files.
        let data_id = match sql.get(ks::DB_ID, DB_ID_KEY)? {
            Some(v) => Some(String::from_utf8(v).ok().filter(|s| keys::is_id(s)).ok_or_else(|| Error::File { file: paths.data.clone(), detail: "the record of the database's id is damaged".into() })?),
            None => None,
        };
        let differ = |data: &str| Error::File {
            file: paths.key.clone(),
            detail: format!(
                "the database's id differs between its files: the data file {} says {}, the key file {} says {} and the archive {} says {}; they are not the files of one database",
                paths.data.display(),
                data,
                paths.key.display(),
                kf.db_id,
                paths.archive.display(),
                arch.db_id()
            ),
        };
        if let Some(d) = &data_id {
            if *d != kf.db_id || arch.db_id() != kf.db_id {
                return Err(differ(d));
            }
        } else if arch.db_id() != kf.db_id {
            // (a data file rebuilt from an empty base by replaying the archive has no record of it: the key file
            // and the archive, which agree, give it back; they never derive it)
            return Err(differ("(no record of it)"));
        }
        if arch.key_gen() != kf.db_key_gen() {
            return Err(Error::File {
                file: paths.archive.clone(),
                detail: format!("the archive is sealed under database key generation {} and the key file {} holds generation {} as the current one", arch.key_gen(), paths.key.display(), kf.db_key_gen()),
            });
        }
        if let Some((frame, hash)) = audit.last_anchor().map_err(named(&paths.audit))? {
            if arch.last_seq() < frame {
                return Err(Error::ArchiveShort { anchored: frame, archive: arch.last_seq() });
            }
            // An anchor of a frame before the archive's base names a frame of the archive this
            // one replaced (a move's): that archive is not here to compare with, and the move
            // anchored its head as the base itself, which is checked when it is the last.
            if frame >= arch.base_seq() && arch.hash_of(frame).map_err(named(&paths.archive))? != Some(hash) {
                return Err(Error::ArchiveMismatch { frame });
            }
        }
        let applied = match sql.get(ks::JOURNAL_STATE, archive::SEQ_KEY)? {
            None => 0,
            Some(v) => <[u8; 8]>::try_from(v.as_slice()).map(u64::from_be_bytes).map_err(|_| Error::KeyFile("the archive position is damaged".into()))?,
        };
        if applied > arch.last_seq() {
            return Err(Error::ArchiveBehind { database: applied, archive: arch.last_seq() });
        }
        archive::recover(sql.as_ref(), &arch)?;
        let key_paths = paths.clone();
        let db = Database::assemble(name, paths, sql, Journals::new(audit, arch), lock, kf)?;
        if let Some(p) = &pending {
            backup::swap::finish_after_open(&db, p);
        }
        // the rename writes NOTHING into this database (a command that is then refused leaves its files byte for byte); the move is
        // audited once in the SYSTEM journal by whoever holds the system database (`System::open`, the directory pass)
        if renamed {
            self::renamed::note_key(base, master);
        }
        if data_id.is_none() {
            let mut b = store::Batch::new();
            b.put(ks::DB_ID, DB_ID_KEY, db.keyfile.db_id.as_bytes());
            db.commit(b, &[]).map_err(|e| Error::Move(format!("the database's id could not be written: {}", e)))?;
        }
        // The key file a rewrite replaced was kept until now: this open succeeded (the move's own read-back of the
        // new key file does not count, so an open that moved the database leaves it for the next one).
        if !moved_now {
            keyfile::drop_prev(&key_paths);
        }
        Ok(db)
    }

    fn assemble(name: String, paths: Paths, sql: Arc<SqlStore>, journals: Journals, lock: std::fs::File, kf: KeyFile) -> Result<Database> {
        let locks = Arc::new(LockManager::new());
        let journals = Arc::new(journals);
        let store: Arc<dyn Store> = sql.clone();
        let txn = txn::Database::with_journals(store, locks.clone(), journals.clone(), &name);
        // The catalog's indexes and integrity rules are live in EVERY process that opens the
        // database, before any write can happen; if they cannot be loaded, it is not opened.
        // The keys of encrypted fields come with the master key, so an index on one is kept by
        // every process that can write the database.
        // the field roots: the one in use seals; the kept ones are read only while this database's values are being re-sealed
        // (`rotstate/` says phase 2 is running) - once it is `done` the live read path accepts only the current generation
        let kept: Vec<(u32, SecretKey)> = kf.field_root.kept.iter().map(|s| (s.gen, s.key.clone())).collect();
        // (a database swapped to a new root that has no state record yet - a stop between the swap and the first commit of phase 2 - is in
        // phase 2 as well: its values are still of the older generation)
        // (a state of an EARLIER rekey beside a root that is newer, with a kept root, is phase 2 owed as well: the old crash that left it must
        // not make the values unreadable - `rekey::owed_from` is the one rule)
        let reseal_running = rekey::owed_from(rekey::read_state(sql.as_ref()).as_ref(), kf.field_root.gen(), kf.db_key_gen(), !kept.is_empty()) != rekey::Owed::No;
        let crypt = Crypt::with_roots(kf.field_root.gen(), kf.field_root.key().clone(), kept, reseal_running, &kf.db_id, &name);
        let c = crypt.clone();
        let keys = catalog::FieldKeys(Some(Arc::new(move |file_id, fid| c.field_ring(file_id, fid))));
        let catalog = catalog::Catalog::attach_with(&txn, keys).map_err(|e| Error::Catalog(e.to_string()))?;
        catalog.set_encryption_frozen(reseal_running);
        Ok(Database { name, paths, sql, locks, journals, txn, catalog, crypt, keyfile: Arc::new(kf), _lock: Arc::new(lock) })
    }

    /// The keys of this database (field keys by file id and field key id, purpose keys by label).
    pub fn crypt(&self) -> &Crypt {
        &self.crypt
    }

    /// The database's id: a recorded fact, the same in the data file, the key file and the archive's header.
    pub fn db_id(&self) -> &str {
        &self.keyfile.db_id
    }

    /// The generations in use: `(master_gen, db_key_gen, field_root_gen)` (key-rotation-design.md 11 N4).
    pub fn generations(&self) -> (u32, u32, u32) {
        (self.keyfile.master_gen, self.keyfile.db_key_gen(), self.keyfile.field_root_gen())
    }

    /// The keys only the system database's key file holds (the token key, the TOTP seal key and the AI provider
    /// seal key); None for every other database.
    pub fn system_keys(&self) -> Option<&SystemKeys> {
        self.keyfile.system.as_ref()
    }

    /// The key file as it was read when the database was opened (its generations and keys).
    pub fn key_file(&self) -> &KeyFile {
        &self.keyfile
    }

    /// Pins the database for a backup (backup design 1): while commits are paused (microseconds), a read
    /// transaction on the data file and one on the audit file are opened on connections of their own, and the
    /// archive's position and the audit's count and head are noted.  Everything the backup copies afterwards is
    /// that one moment, whatever is written meanwhile.  The pin is not a snapshot of the store: it has no
    /// 5-minute limit, and the data file's write-ahead log grows while it is held.
    pub fn backup_pin(&self) -> Result<backup::Pin> {
        let taken = self.journals.with_commits_paused(|| -> Result<backup::Pin> {
            let data = self.sql.backup_pin()?;
            let audit = self.journals.audit.backup_pin()?;
            let archive = self.journals.archive.position();
            let state_seq = match data.get(ks::JOURNAL_STATE, archive::SEQ_KEY)? {
                None => 0,
                Some(v) => <[u8; 8]>::try_from(v.as_slice()).map(u64::from_be_bytes).map_err(|_| Error::KeyFile("the archive position is damaged".into()))?,
            };
            Ok(backup::Pin { data, audit, archive, state_seq, taken_ms: audit::now_ms() })
        });
        taken
    }

    /// The line the database stands on (backup design 3): 0 when it has never been swapped.
    pub fn line(&self) -> backup::line::Line {
        backup::line::read(&self.paths.base)
    }

    /// A restore's swap: runs `f` with commits paused (it keeps the old data, writes the swap's journal record); when
    /// `f` succeeds the journals are retired and every connection of the data file is closed, so this handle can
    /// never write into files that are about to be replaced.  The answer is `f`'s and whether every connection closed
    /// in time (a read in progress that does not end holds the swap).
    pub(crate) fn replace_under_pause<R>(&self, f: impl FnOnce() -> std::result::Result<R, backup::BackupError>) -> std::result::Result<(R, bool), backup::BackupError> {
        self.journals.retire_on_ok(|| {
            let r = f()?;
            let closed = self.sql.close_for_replacement(Duration::from_secs(10));
            Ok((r, closed))
        })
    }

    /// What the move from storage format 1 recorded, when this database was moved: the maps the
    /// read-only opener of the audit's old bodies needs.  None for a database made in format 2.
    pub fn move_record(&self) -> Option<MoveRecord> {
        let v = self.sql.get(ks::MOVE_RECORD, MOVE_RECORD_KEY).ok().flatten()?;
        MoveRecord::parse(&v)
    }

    /// The catalog of this database, with its hooks installed in the transaction layer.
    pub fn catalog(&self) -> &Arc<catalog::Catalog> {
        &self.catalog
    }

    /// A key-management audit entry for this database.
    fn event(&self, what: &str) -> Entry {
        Entry {
            time_ms: audit::now_ms(),
            session: 0,
            actor: "system".into(),
            client: "local".into(),
            database: self.name.clone(),
            file: 0,
            record_id: what.as_bytes().to_vec(),
            fields: Vec::new(),
            action: Action::KeyEvent,
            outcome: Outcome::Success,
            before: None,
            after: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    /// True while this handle is the database that is there: its lock file is still the file at
    /// `<base>.lock` (the database was not deleted and made again behind a registry's back).
    pub fn is_current(&self) -> bool {
        self.holds_lock_at(&self.paths.base)
    }

    /// True while the lock file this handle holds is still the file at `<base>.lock` (the
    /// database was not deleted and made again behind the registry's back).
    pub(crate) fn holds_lock_at(&self, base: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let mut lp = base.as_os_str().to_owned();
        lp.push(".lock");
        match (self._lock.metadata(), std::fs::metadata(PathBuf::from(lp))) {
            (Ok(a), Ok(b)) => a.ino() == b.ino() && a.dev() == b.dev(),
            _ => false,
        }
    }

    /// The transaction layer: sessions, indexes, triggers, sequences.
    pub fn txn(&self) -> &Arc<txn::Database> {
        &self.txn
    }

    pub fn session(&self) -> txn::Session {
        self.txn.session()
    }

    /// The data file for reading.  It has no write method, and nothing returns the writable
    /// store: a durable write that is not a record write goes through [`Database::commit`].
    ///
    /// ```compile_fail
    /// fn bypass(db: &db::Database) {
    ///     let mut b = store::Batch::new();
    ///     b.put(7, b"k", b"v");
    ///     db.store().batch(b).unwrap(); // no method `batch`: this does not compile
    /// }
    /// ```
    pub fn store(&self) -> &Arc<ReadOnly> {
        self.txn.store()
    }

    /// The one way to write something durable that is not a record of a user file: `batch`
    /// goes through the journals (the archive frame, then the data file), so a restore from the
    /// archive replays it.  `entries` are the audit entries the write carries (none is fine).
    ///
    /// **One kind of record in each fixed keyspace** (`store::ks`): a put whose key and value are
    /// not of the kind of the keyspace it names is refused here, before anything is journaled.
    ///
    /// **Refused at a user keyspace (DF-16)**: a put or a delete at a keyspace from
    /// `store::ks::FIRST_USER` up (a user file's records or an index) refuses the whole batch;
    /// those are written through a session.
    pub fn commit(&self, batch: store::Batch, entries: &[journal::audit::Entry]) -> std::result::Result<(), journal::CommitError> {
        for op in &batch.ops {
            let k = match op {
                store::Op::Put { ks: k, .. } => *k,
                store::Op::Delete { ks: k, .. } => *k,
            };
            if k >= store::ks::FIRST_USER {
                return Err(journal::CommitError::Store(store::Error::KeyspaceRule(format!(
                    "keyspace {} is a user file's: write it through a session - nothing was written",
                    k
                ))));
            }
        }
        store::ks::check_batch(&batch).map_err(|m| journal::CommitError::Store(store::Error::KeyspaceRule(m)))?;
        // The database's id and the move's record are written once (by the creation, the move, or the
        // open of a file that has no id) and never again.
        for op in &batch.ops {
            if let store::Op::Put { ks: k, key, .. } = op {
                let written = match *k {
                    ks::MOVE_RECORD => true,
                    ks::DB_ID => self.sql.get(ks::DB_ID, key).map_err(|e| journal::CommitError::Store(e))?.is_some(),
                    _ => false,
                };
                if written {
                    return Err(journal::CommitError::Store(store::Error::KeyspaceRule(format!("keyspace {} holds a write-once record, which is written already", k))));
                }
            }
        }
        self.journals.commit(self.sql.as_ref(), batch, entries)
    }

    pub fn locks(&self) -> &Arc<LockManager> {
        &self.locks
    }

    pub fn journals(&self) -> &Arc<Journals> {
        &self.journals
    }

    /// How long a snapshot may be read (design 7a item 4; default 5 minutes).
    pub fn set_snapshot_limit(&self, d: Duration) {
        self.sql.set_snapshot_limit(d);
    }

    /// Recomputes the audit journal's hash chain.
    pub fn verify_audit(&self) -> std::result::Result<Verified, VerifyError> {
        self.journals.audit.verify()
    }
}
