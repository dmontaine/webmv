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
}

static PENDING: Mutex<Vec<Renamed>> = Mutex::new(Vec::new());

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
        if let Ok(mut p) = PENDING.lock() {
            p.push(Renamed { dir, name, key: None });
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
