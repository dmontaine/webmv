// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The renames of data files made under the project's first name (`NAME.tfmd` -> `NAME.wmv`) that nobody has yet written into the SYSTEM
//! audit trail.  `Paths::adopt_old_name` (the one place a rename is made) notes each here; whoever then holds the system database
//! (`auth::System::open`, a command's last step) takes the notes for its directory and writes ONE entry for each.  A rename writes nothing
//! into the database itself.

use crypto::SecretKey;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A rename done and not yet audited: the data directory, the database's name, and the key the database was being opened with (when it
/// was opened: the command's last step may need it to open the system database).
#[derive(Clone)]
pub struct Renamed {
    pub dir: PathBuf,
    pub name: String,
    pub key: Option<SecretKey>,
    /// A random id of this rename: the pending record on disk and the system entry both carry it, so a rename is never written twice.
    pub id: String,
}

static PENDING: Mutex<Vec<Renamed>> = Mutex::new(Vec::new());

/// The suffix of the durable pending record of a rename, `<dir>/NAME.rename-pending` (its text is the rename's id).  It is written when
/// the rename is made and removed once the system trail holds the entry, so a rename survives a command that cannot open the system
/// database (no key yet) and is audited by the next command or server start that does.
pub const PENDING_SUFFIX: &str = ".rename-pending";

fn pending_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{}{}", name, PENDING_SUFFIX))
}

/// Writes the record atomically: a temporary file (owner-only), fsync, rename, fsync of the folder.
fn write_record(dir: &Path, name: &str, id: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let to = pending_path(dir, name);
    let tmp = dir.join(format!("{}{}.tmp", name, PENDING_SUFFIX));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(id.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, &to)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// The renames recorded in `dir` and not yet audited: `(database name, id)`, by name.
pub fn recorded_in(dir: &Path) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return v };
    for e in rd.flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        if let Some(name) = file.strip_suffix(PENDING_SUFFIX) {
            if let Ok(id) = std::fs::read_to_string(e.path()) {
                if !name.is_empty() && !id.trim().is_empty() {
                    v.push((name.to_string(), id.trim().to_string()));
                }
            }
        }
    }
    v.sort();
    v
}

/// Removes the record of the rename `id` of `name` (a newer record of the same name is left).
pub fn clear_record(dir: &Path, name: &str, id: &str) {
    let p = pending_path(dir, name);
    if std::fs::read_to_string(&p).is_ok_and(|t| t.trim() == id) {
        let _ = std::fs::remove_file(&p);
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn split(base: &Path) -> Option<(PathBuf, String)> {
    let name = base.file_name()?.to_string_lossy().into_owned();
    let dir = base.parent().filter(|d| !d.as_os_str().is_empty()).map(canon).unwrap_or_else(|| canon(Path::new(".")));
    Some((dir, name))
}

/// Notes that the database at `base` has just been renamed.
pub(crate) fn note(base: &Path) {
    if let Some((dir, name)) = split(base) {
        let id: String = crypto::random_bytes(12).iter().map(|b| format!("{:02x}", b)).collect();
        // durable first: when this record cannot be written the in-memory note still serves the command's own last step
        let _ = write_record(&dir, &name, &id);
        if let Ok(mut p) = PENDING.lock() {
            p.push(Renamed { dir, name, key: None, id });
        }
    }
}

/// Gives the note of `base` the key it was opened with.
pub(crate) fn note_key(base: &Path, key: &SecretKey) {
    if let Some((dir, name)) = split(base) {
        if let Ok(mut p) = PENDING.lock() {
            for r in p.iter_mut().filter(|r| r.dir == dir && r.name == name && r.key.is_none()) {
                r.key = Some(key.clone());
            }
        }
    }
}

/// Takes (removes and returns) the notes of the renames made in `dir`.
pub fn take_in(dir: &Path) -> Vec<Renamed> {
    let dir = canon(dir);
    let Ok(mut p) = PENDING.lock() else { return Vec::new() };
    let (mine, rest): (Vec<Renamed>, Vec<Renamed>) = p.drain(..).partition(|r| r.dir == dir);
    *p = rest;
    mine
}

/// The notes still held, not removed: for a command's last step, to learn which data directories (and with which keys) need an entry.
pub fn pending() -> Vec<Renamed> {
    PENDING.lock().map(|p| p.clone()).unwrap_or_default()
}
