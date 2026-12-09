// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Preparing a restore (backup design 3, 4a; `cleanroom/shared/backup-stage3-names.md`): the base backup and the
//! frames after it on the database's line are gathered, replayed into a NEW copy beside the live files
//! (`DATA/NAME.prepared/`), checked, and described.  A copy made with `--as NAME` is the same work ending as an
//! ordinary database NAME.  Nothing of the live database is touched; the swap is `super::swap`.
//!
//! The order of a restore is fixed (design 4a): (1) the copy is prepared, (2) the erasure ledger is applied to it (a
//! no-op until privacy exists: `apply_erasure_ledger`), (3) only then is it opened, checked and served.

use super::list::{self, Entry, State};
use super::manifest::Manifest;
use super::{lock, names, paths_in, BackupError, Kind};
use crate::backup::line::Line;
use crate::keyfile::{self, KeyFile, Slot, Slots};
use crate::Database;
use crypto::SecretKey;
use journal::archive::{self, Archive, Part, Until};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use text::json::{self, Json};

/// `DATA/NAME.prepared/`: the prepared copy of NAME (one per database).
pub const PREPARED_SUFFIX: &str = ".prepared";
/// `DATA/NAME.prepared.partial/`: where it is made; removed at a start.
pub const PARTIAL_SUFFIX: &str = ".prepared.partial";
/// The record inside a prepared copy.
pub const RECORD_FILE: &str = "PREPARED";
/// A prepared copy lives for 24 hours (fixed: no setting).
pub const EXPIRES_AFTER_MS: u64 = 24 * 3600 * 1000;

/// What to restore to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An instant (milliseconds since the epoch): everything committed at or before it.
    Time(u64),
    /// Just before the transaction (archive position) N.
    Before(u64),
    /// Everything the backups and the live archive hold.
    Latest,
    /// The backup alone, no frames after it.
    Backup(String),
}

/// A request to prepare a restore.
pub struct Request<'a> {
    /// The data directory.
    pub data_dir: &'a Path,
    /// Where the backups are read: `DATA/backups`, or the folder `--from` names.
    pub root: &'a Path,
    /// `DATA/backups`: where the database's lock is kept.
    pub lock_root: &'a Path,
    pub name: &'a str,
    pub target: Target,
    /// `--as NAME`: make an ordinary database NAME instead of a prepared copy.
    pub as_name: Option<&'a str>,
    pub master: &'a SecretKey,
    pub master_gen: u32,
    /// The live database, when there is one (its archive holds the frames after the newest backup).
    pub live: Option<&'a Database>,
    pub now_ms: u64,
}

/// What the erasure-ledger step did (design 4a): nothing, while no ledger exists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ledger {
    pub count: u64,
    pub head: Option<String>,
    pub applied: u64,
}

/// A prepared copy, or an `--as` copy, as it was made.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub db: String,
    pub as_name: Option<String>,
    pub restore_id: Option<String>,
    pub expires_ms: Option<u64>,
    pub backup: String,
    pub line: u64,
    pub records: u64,
    pub last_transaction: u64,
    pub lost_after: u64,
    pub instant_ms: u64,
    pub replaced: Option<String>,
    pub ledger: Ledger,
    pub bytes: u64,
    /// The position of the base backup (where the replay started).
    pub base_position: u64,
    /// The line number of the live database when the copy was made.
    pub from_line: u64,
    /// The copy was of a backup of a retired database key and was brought to the keys in use (the answer's `rotated`).
    pub rekeyed: bool,
    /// Where the copy's archive ends: `last_transaction`, or later when bringing it to the keys in use sealed its values again (those
    /// commits are frames of the new line after the fork point `last_transaction`).
    pub archive_position: u64,
}

pub fn valid_restore_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn js(s: &str) -> Json {
    Json::Str(s.to_string())
}
fn jn(n: u64) -> Json {
    Json::Num(n.to_string())
}
pub(crate) fn jget<'a>(o: &'a [(String, Json)], k: &str) -> Option<&'a Json> {
    o.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}
pub(crate) fn jstr(o: &[(String, Json)], k: &str) -> Option<String> {
    match jget(o, k) {
        Some(Json::Str(s)) => Some(s.clone()),
        _ => None,
    }
}
pub(crate) fn jnum(o: &[(String, Json)], k: &str) -> Option<u64> {
    match jget(o, k) {
        Some(Json::Num(t)) => t.parse().ok(),
        _ => None,
    }
}

/// A coded audit detail as the system stores one: `{"code":..,"params":{..},"text":..}`.
pub(crate) fn note_json(code: &str, text: &str, params: Vec<(&str, Json)>) -> String {
    Json::Obj(vec![("code".into(), js(code)), ("params".into(), Json::Obj(params.into_iter().map(|(k, v)| (k.to_string(), v)).collect())), ("text".into(), js(text))]).to_text()
}

pub(crate) fn jstring(s: &str) -> Json {
    js(s)
}
pub(crate) fn jnumber(n: u64) -> Json {
    jn(n)
}

pub(crate) fn hash_of_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

fn refused(m: impl Into<String>) -> BackupError {
    BackupError::new(Kind::Refused, m)
}

/// The erasure-ledger step (design 4a): the system's ledger of erased subjects would be applied to the copy here, so
/// every subject key it names is destroyed in the copy before the copy is opened.  Until privacy exists there is no
/// ledger: nothing is applied.  A copy that cannot read the ledger is not opened (`Kind::Ledger`).
pub fn apply_erasure_ledger(_copy_dir: &Path) -> Result<Ledger, BackupError> {
    Ok(Ledger::default())
}

/// The author of a notice in a journal made here.
pub(crate) fn event_entry(database: &str, subject: &str, now_ms: u64, detail: String) -> journal::audit::Entry {
    journal::audit::Entry {
        time_ms: now_ms,
        session: 0,
        actor: "system".into(),
        client: "local".into(),
        database: database.to_string(),
        file: 0,
        record_id: subject.as_bytes().to_vec(),
        fields: Vec::new(),
        action: journal::audit::Action::KeyEvent,
        outcome: journal::audit::Outcome::Success,
        before: None,
        after: Some(detail.into_bytes()),
    }
}

/// Reads the clear `KEY` file of an open backup and builds the key file the backup would have had, so an open backup
/// is restored on a machine whose master key is not the one it was made under.  Refused (`MasterKey`) when the backup
/// was made before the field root was kept in `KEY`.
pub fn open_key_file(dir: &Path, name: &str, man: &Manifest, master: &SecretKey) -> Result<KeyFile, BackupError> {
    let text = std::fs::read_to_string(dir.join(super::OPEN_KEY_FILE)).map_err(|e| refused(format!("the KEY file of the open backup {} cannot be read: {}", man.stamp, crate::master::reason(&e))))?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{}=", k))).map(str::to_string);
    let key_of = |hex: Option<String>| hex.and_then(|h| hash_of_hex(&h)).map(|b| SecretKey::from_bytes(&b));
    let gen_of = |t: Option<String>| t.and_then(|t| t.parse::<u32>().ok());
    let no_root = || BackupError::new(Kind::MasterKey { id: man.master_id.clone() }, format!("the open backup {} of {} was made before its KEY file kept the field root: it restores only on a machine that holds the master key {} (its id)", man.stamp, name, man.master_id));
    if get("db_id").as_deref() != Some(man.db_id.as_str()) {
        return Err(refused(format!("the KEY file of the backup {} is not this database's", man.stamp)));
    }
    let db_key = key_of(get("database_key")).ok_or_else(|| refused("the KEY file holds no database key"))?;
    let db_gen = gen_of(get("generation")).ok_or_else(|| refused("the KEY file holds no key generation"))?;
    let root = key_of(get("field_root")).ok_or_else(no_root)?;
    let root_gen = gen_of(get("field_root_generation")).ok_or_else(no_root)?;
    Ok(KeyFile {
        name: name.to_string(),
        master_gen: man.master_gen,
        master_fp: keyfile::fingerprint(master),
        db_id: man.db_id.clone(),
        db_key: Slots { current: Slot { gen: db_gen, key: db_key }, next: None, kept: Vec::new() },
        field_root: Slots { current: Slot { gen: root_gen, key: root }, next: None, kept: Vec::new() },
        system: None,
    })
}

enum Arch<'a> {
    Own(Archive),
    Live(&'a Archive),
}

impl Arch<'_> {
    fn get(&self) -> &Archive {
        match self {
            Arch::Own(a) => a,
            Arch::Live(a) => a,
        }
    }
}

/// One archive the frames may come from: frames `base + 1 ..= end` of it, on `line`.
struct Src<'a> {
    arch: Arch<'a>,
    base: u64,
    end: u64,
    line: u64,
    /// The file's length (for the free-space check).
    bytes: u64,
}

pub(super) struct Chosen<'a> {
    pub(super) base: Entry,
    key: KeyFile,
    srcs: Vec<Src<'a>>,
    /// `(source, from, to)`: frames `from + 1 ..= to` of the source, in order.
    parts: Vec<(usize, u64, u64)>,
    pub(super) stop: u64,
    instant_ms: u64,
    last_line: u64,
    from_line: Line,
    /// The base backup is of a RETIRED database key (s15 D5: another `db_key_id` than the live database's, the same `db_id`): its copy is
    /// built under the old key and must be brought to the live keys before it can be swapped (`rekey_copy`).
    retired: bool,
}

fn key_file_of(req: &Request<'_>, e: &Entry) -> Result<KeyFile, BackupError> {
    let name = req.name;
    if e.manifest.data_format != store::FORMAT && e.manifest.data_format != store::FORMAT_ROTATED {
        return Err(refused(format!("the backup {} of {} is in storage format {}, and this build restores storage formats {} and {} only", e.stamp, name, e.manifest.data_format, store::FORMAT, store::FORMAT_ROTATED)));
    }
    match &e.state {
        State::Verified => {
            match super::verify::check_dir(&e.dir, name, &e.stamp, req.master, req.master_gen) {
                super::verify::Check::Verified(_) => {}
                super::verify::Check::Wrong(why) => return Err(BackupError::failed(format!("the backup {} of {} does not verify now, so it is not used: {}", e.stamp, name, why))),
                super::verify::Check::Unchecked(why) => return Err(BackupError::new(Kind::Unchecked, format!("the backup {} of {} could not be checked: {}", e.stamp, name, why))),
                super::verify::Check::NeedsKit(m) => return Err(BackupError::new(Kind::MasterKey { id: m.master_id.clone() }, format!("the backup {} needs the master key {}", e.stamp, m.master_id))),
            }
            // (K19: a backup of an earlier master whose kit is held opens with the master its own lock gives; the prepared copy is
            // sealed under the current master by `finish_copy`)
            let own = super::oldmaster::master_of(&e.manifest, req.master).unwrap_or_else(|| req.master.clone());
            keyfile::read_v2(&paths_in(&e.dir, name), &own).map_err(|x| BackupError::failed(format!("the backup's key file: {}", x)))
        }
        State::NeedsKit(_) if e.manifest.security == "open" => {
            let kf = open_key_file(&e.dir, name, &e.manifest, req.master)?;
            match super::verify::check_dir_given(&e.dir, name, &e.stamp, &kf) {
                super::verify::Check::Verified(_) => Ok(kf),
                super::verify::Check::Wrong(why) => Err(BackupError::failed(format!("the open backup {} of {} does not verify: {}", e.stamp, name, why))),
                super::verify::Check::Unchecked(why) => Err(BackupError::new(Kind::Unchecked, format!("the open backup {} could not be checked: {}", e.stamp, why))),
                super::verify::Check::NeedsKit(m) => Err(BackupError::new(Kind::MasterKey { id: m.master_id.clone() }, format!("the backup {} needs the master key {}", e.stamp, m.master_id))),
            }
        }
        State::NeedsKit(_) => Err(BackupError::new(
            Kind::MasterKey { id: e.manifest.master_id.clone() },
            format!("the backup {} of {} was made under the master key {} (its id), which is not this machine's: bring the machine's master key (or the recovery kit) back first. A backup of an older recovery kit restores with that kit: `wmv backup restore {} --backup {} --recovery-key-stdin` (the server stopped: the key is read in the command's own process)", e.stamp, name, e.manifest.master_id, name, e.stamp),
        )),
        State::Failed => Err(BackupError::new(Kind::NotFound, format!("the backup {} of {} is FAILED: it is never used (`wmv backup list`)", e.stamp, name))),
        State::Unverified(why) => Err(BackupError::new(Kind::NotFound, format!("the backup {} of {} is not verified ({}): `wmv backup verify {} {}`", e.stamp, name, why, name, e.stamp))),
    }
}

pub(super) fn choose<'a>(req: &Request<'a>) -> Result<Chosen<'a>, BackupError> {
    choose_with(req, false)
}

/// As `choose`; `allow_retired` accepts a base backup of a retired database key (a prepared copy for a swap: it ends rekeyed).
fn choose_with<'a>(req: &Request<'a>, allow_retired: bool) -> Result<Chosen<'a>, BackupError> {
    let name = req.name;
    let all = list::of_database(req.root, name, Some(req.master));
    let from_line = list::current_line(req.root, name, &all);
    let lines = list::ancestry(&all, &from_line);
    let same_db = |e: &Entry| req.live.is_none_or(|l| e.manifest.db_id == l.db_id());
    let is_usable = |e: &Entry| (e.state == State::Verified || (matches!(e.state, State::NeedsKit(_)) && e.manifest.security == "open")) && list::on_ancestry(e, &lines) && same_db(e);
    let usable: Vec<&Entry> = all.iter().filter(|e| is_usable(e)).collect();
    if usable.is_empty() {
        if let Some(e) = all.iter().find(|e| matches!(e.state, State::NeedsKit(_)) && e.manifest.security != "open") {
            return Err(BackupError::new(Kind::MasterKey { id: e.manifest.master_id.clone() }, format!("the backups of {} were made under the master key {} (its id), which is not this machine's: bring that master key (or its recovery kit) back first", name, e.manifest.master_id)));
        }
        return Err(BackupError::new(Kind::NotFound, format!("there is no verified backup of {} to restore from: see `wmv backup list`", name)));
    }
    fn newest<'e>(v: Vec<&'e Entry>) -> Option<&'e Entry> {
        v.into_iter().max_by_key(|e| (e.manifest.line, e.manifest.position, e.stamp.clone()))
    }
    let oldest = usable.iter().min_by_key(|e| (e.created_ms(), e.stamp.clone())).map(|e| (e.stamp.clone(), e.created_ms()));
    let range_error = |what: String| {
        let o = oldest.as_ref().map_or(String::new(), |(s, ms)| format!(": the oldest usable backup is {} ({})", s, names::iso(*ms)));
        BackupError::new(Kind::TimeRange, format!("{}{}; `wmv backup list` shows them", what, o))
    };
    let base: &Entry = match &req.target {
        Target::Backup(stamp) => match all.iter().find(|e| &e.stamp == stamp) {
            None => return Err(BackupError::new(Kind::NotFound, format!("there is no backup {} of {}: `wmv backup list` shows what there is", stamp, name))),
            Some(e) if is_usable(e) => e,
            Some(e) if e.abandoned => return Err(BackupError::new(Kind::NotFound, format!("the backup {} of {} is on line {}, which is not this database's line (a swap left it): it is never used", stamp, name, e.manifest.line))),
            Some(e) if !same_db(e) => return Err(BackupError::new(Kind::NotFound, format!("the backup {} is of an earlier database of the name {}: it is never used", stamp, name))),
            Some(e) => {
                key_file_of(req, e)?;
                return Err(BackupError::new(Kind::NotFound, format!("the backup {} of {} cannot be restored from", stamp, name)));
            }
        },
        Target::Latest => newest(usable.clone()).expect("not empty"),
        Target::Before(n) => {
            if *n == 0 {
                return Err(range_error("transaction 0 is before every backup".to_string()));
            }
            let limit = n - 1;
            newest(usable.iter().copied().filter(|e| e.manifest.position <= limit).collect()).ok_or_else(|| range_error(format!("transaction {} is before the oldest usable backup", n)))?
        }
        Target::Time(t) => {
            if *t > req.now_ms {
                return Err(BackupError::new(Kind::TimeRange, format!("{} is in the future: the newest moment that can be restored to is now ({})", names::iso(*t), names::iso(req.now_ms))));
            }
            newest(usable.iter().copied().filter(|e| e.created_ms() <= *t).collect()).ok_or_else(|| range_error(format!("{} is before the oldest usable backup", names::iso(*t))))?
        }
    };
    let key = key_file_of(req, base)?;
    let db_key = key.db_key.key().clone();
    let mut retired = false;
    if let Some(l) = req.live {
        if l.db_id() != base.manifest.db_id {
            return Err(refused(format!("the backup {} is of another database than {} has now (it has another id)", base.stamp, name)));
        }
        // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
        let live_key_id = super::manifest::key_id(l.key_file().db_key.key(), "tfmd database key id v1");
        retired = l.generations().1 != base.manifest.db_key_gen || (!base.manifest.db_key_id.is_empty() && base.manifest.db_key_id != live_key_id);
        if retired && !allow_retired {
            return Err(refused(format!("the backup {} was made under another database key than {} has now (a `wmv key rekey` changed it since): prepare a restore of it with `wmv backup restore {} --backup {}` (without --as): the prepared copy is brought to the keys in use before it can be swapped in", base.stamp, name, name, base.stamp)));
        }
    }
    if base.manifest.state_position != base.manifest.position {
        return Err(BackupError::failed(format!("the backup {} stands at position {} in its data file and {} in its archive: it is not restored from", base.stamp, base.manifest.state_position, base.manifest.position)));
    }
    let base_pos = base.manifest.position;
    let base_hash = hash_of_hex(&base.manifest.chain_hash).ok_or_else(|| BackupError::failed("the backup's chain hash is not one"))?;
    // The archives the frames after the base may come from: later backups' segments, then the live archive.
    let mut srcs: Vec<Src<'a>> = Vec::new();
    for e in usable.iter().filter(|e| e.manifest.db_id == base.manifest.db_id && e.manifest.db_key_gen == base.manifest.db_key_gen && e.manifest.position > base_pos && e.stamp != base.stamp) {
        let p = paths_in(&e.dir, name).archive;
        let Ok(a) = Archive::open_read_only(&p, &db_key) else { continue };
        let limit = lines.iter().find(|(l, _)| *l == e.manifest.line).and_then(|(_, lim)| *lim);
        let end = limit.map_or(e.manifest.position, |l| l.min(e.manifest.position));
        srcs.push(Src { arch: Arch::Own(a), base: e.manifest.segment_base, end, line: e.manifest.line, bytes: super::make::file_len(&p) });
    }
    if let Some(l) = req.live {
        let a = &l.journals().archive;
        srcs.push(Src { arch: Arch::Live(a), base: a.base_seq(), end: a.last_seq(), line: from_line.number, bytes: super::make::file_len(&l.paths().archive) });
    }
    // Walk the chain: each part must start at the hash the one before it ended on.
    let limit = match &req.target {
        Target::Backup(_) => base_pos,
        Target::Before(n) => n.saturating_sub(1),
        _ => u64::MAX,
    };
    let time_limit = if let Target::Time(t) = &req.target { Some(*t) } else { None };
    let (mut at, mut hash) = (base_pos, base_hash);
    let mut parts: Vec<(usize, u64, u64)> = Vec::new();
    let mut last_line = base.manifest.line;
    let mut instant_ms = base.created_ms();
    let mut cut = false;
    let io = |e: journal::JournalError| BackupError::failed(e.to_string());
    while at < limit && !cut {
        let mut best: Option<(usize, u64)> = None;
        for (i, s) in srcs.iter().enumerate() {
            if s.base <= at && at < s.end && s.arch.get().chain_hash_at(at).ok().flatten() == Some(hash) {
                let end = s.end.min(limit);
                if best.is_none_or(|(_, b)| end > b) {
                    best = Some((i, end));
                }
            }
        }
        let Some((i, mut end)) = best else { break };
        if let Some(t) = time_limit {
            // Replay stops before the FIRST frame whose time is after the target (always a prefix).
            let (mut last_ok, mut last_time, mut passed) = (at, None, false);
            srcs[i]
                .arch
                .get()
                .for_each_frame(at + 1, &mut |f| {
                    if f.seq > end {
                        return Ok(false);
                    }
                    if f.time_ms > t {
                        passed = true;
                        return Ok(false);
                    }
                    last_ok = f.seq;
                    last_time = Some(f.time_ms);
                    Ok(true)
                })
                .map_err(io)?;
            end = last_ok;
            cut = passed;
            if let Some(ms) = last_time {
                instant_ms = ms;
            }
            if end <= at {
                break;
            }
        }
        let h = srcs[i].arch.get().chain_hash_at(end).map_err(io)?.ok_or_else(|| BackupError::failed("a frame the chain needs is not in its archive"))?;
        parts.push((i, at, end));
        at = end;
        hash = h;
        last_line = srcs[i].line;
    }
    let furthest = srcs.iter().map(|s| s.end).max().unwrap_or(at);
    if !cut && at < limit.min(furthest) {
        let to = srcs.iter().filter(|s| s.base > at).map(|s| s.base).min().unwrap_or(furthest);
        return Err(BackupError::new(
            Kind::Gap { from: at + 1, to },
            format!("the frames {} to {} of the archive are not in any backup or in the live archive, or do not chain to the frames before them: the restore cannot reach past transaction {} (an archive cut or changed by hand shows the same)", at + 1, to, at),
        ));
    }
    if time_limit.is_none() && at > base_pos {
        if let Some((i, _, _)) = parts.last() {
            let mut t = None;
            srcs[*i].arch.get().for_each_frame(at, &mut |f| {
                t = Some(f.time_ms);
                Ok(false)
            }).map_err(io)?;
            if let Some(ms) = t {
                instant_ms = ms;
            }
        }
    }
    Ok(Chosen { base: base.clone(), key, srcs, parts, stop: at, instant_ms, last_line, from_line, retired })
}

fn copy_new(from: &Path, to: &Path) -> std::io::Result<u64> {
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
    let n = std::io::copy(&mut src, &mut dst)?;
    dst.sync_all()?;
    Ok(n)
}

/// What the copy holds once it is built and checked.
pub(super) struct Built {
    pub(super) records: u64,
    bytes: u64,
    ledger: Ledger,
}

/// Builds the copy in `partial`.  `check_live_audit`: a prepared restore also checks that the live audit trail verifies (a
/// drill does not: it never reads the live database's audit, which a writer may be appending to while it runs).
pub(super) fn build(req: &Request<'_>, ch: &Chosen<'_>, target: &str, partial: &Path, check_live_audit: bool) -> Result<Built, BackupError> {
    let bpaths = paths_in(&ch.base.dir, req.name);
    let tpaths = crate::Paths::of(&partial.join(target));
    let db_key = ch.key.db_key.key().clone();
    // free space: the data file twice (the copy and what the replay adds), the archive pieces, the margin
    let needed = super::make::file_len(&bpaths.data) * 2 + ch.srcs.iter().map(|s| s.bytes).sum::<u64>() + super::FREE_MARGIN_BYTES;
    if let Some(free) = super::make::free_bytes(req.data_dir) {
        if free < needed {
            return Err(BackupError::new(
                Kind::Space { needed, free },
                format!("there is not enough free space to prepare a restore of {}: it needs {} bytes (the copy, the frames and a margin of {}) and {} are free", req.name, needed, super::FREE_MARGIN_BYTES, free),
            ));
        }
    }
    copy_new(&bpaths.data, &tpaths.data).map_err(|e| BackupError::failed(format!("the backup's data file cannot be copied: {}", crate::master::reason(&e))))?;
    // the archive: the base backup's chain hash and every frame after it up to the stop
    let base_hash = hash_of_hex(&ch.base.manifest.chain_hash).expect("checked when chosen");
    let pieces: Vec<Part<'_>> = ch.parts.iter().map(|(i, f, t)| Part { archive: ch.srcs[*i].arch.get(), from: *f, to: *t }).collect();
    archive::assemble(&tpaths.archive, &ch.base.manifest.db_id, ch.base.manifest.db_key_gen, ch.base.manifest.position, base_hash, &pieces)?;
    drop(pieces);
    // replay into the copy
    {
        let a = Archive::open_read_only(&tpaths.archive, &db_key)?;
        let st = store::SqlStore::open(&tpaths.data, Some(&db_key))?;
        archive::apply_archive(&st, &a, Until::Seq(ch.stop))?;
        if a.position().seq != ch.stop {
            return Err(BackupError::failed(format!("the archive of the copy ends at frame {} and the restore was to stop at {}", a.position().seq, ch.stop)));
        }
    }
    for ext in ["-wal", "-shm"] {
        let mut s = tpaths.data.as_os_str().to_owned();
        s.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
    // (2) the erasure ledger, before the copy is opened for anything else
    let ledger = apply_erasure_ledger(partial)?;
    // (3) opened and checked
    let (records, state) = {
        let st = store::SqlStore::open(&tpaths.data, Some(&db_key)).map_err(|e| BackupError::failed(format!("the prepared copy does not open: {}", e)))?;
        let problems = st.integrity_problems()?;
        if !problems.is_empty() {
            return Err(BackupError::failed(format!("the prepared copy fails its integrity check: {}", problems.iter().take(3).cloned().collect::<Vec<_>>().join("; "))));
        }
        let pin = st.backup_pin()?;
        let records = super::make::records_of_pin(&pin)?;
        let state = match pin.get(store::ks::JOURNAL_STATE, archive::SEQ_KEY)? {
            None => 0,
            Some(v) => <[u8; 8]>::try_from(v.as_slice()).map(u64::from_be_bytes).map_err(|_| BackupError::failed("the prepared copy's archive position is damaged"))?,
        };
        (records, state)
    };
    for ext in ["-wal", "-shm"] {
        let mut s = tpaths.data.as_os_str().to_owned();
        s.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
    if state > ch.stop {
        return Err(BackupError::failed(format!("the prepared copy stands at frame {}, past the restore point {}", state, ch.stop)));
    }
    // the live audit trail still verifies (a prepared copy has none of its own to check)
    if let (Some(l), true) = (req.live, check_live_audit) {
        l.verify_audit().map_err(|e| BackupError::failed(format!("the audit trail of {} does not verify, so a restore is not prepared from it: {}", req.name, e)))?;
    }
    let bytes = super::make::file_len(&tpaths.data) + super::make::file_len(&tpaths.archive);
    Ok(Built { records, bytes, ledger })
}

fn partial_dir(data_dir: &Path, target: &str) -> PathBuf {
    data_dir.join(format!("{}{}", target, PARTIAL_SUFFIX))
}

/// `DATA/NAME.prepared/`.
pub fn prepared_dir(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join(format!("{}{}", name, PREPARED_SUFFIX))
}

fn write_record(dir: &Path, p: &Prepared, db: &str) -> std::io::Result<()> {
    let id = p.restore_id.clone().unwrap_or_default();
    let body = Json::Obj(vec![
        ("restore_id".into(), js(&id)),
        ("db".into(), js(db)),
        ("backup".into(), js(&p.backup)),
        ("last_transaction".into(), jn(p.last_transaction)),
        ("line".into(), jn(p.line)),
        ("created_at".into(), js(&names::iso(p.expires_ms.unwrap_or(0).saturating_sub(EXPIRES_AFTER_MS)))),
        ("expires_at".into(), js(&names::iso(p.expires_ms.unwrap_or(0)))),
        ("expires_ms".into(), jn(p.expires_ms.unwrap_or(0))),
        ("instant_ms".into(), jn(p.instant_ms)),
        ("records".into(), jn(p.records)),
        ("bytes".into(), jn(p.bytes)),
        ("base_position".into(), jn(p.base_position)),
        ("from_line".into(), jn(p.from_line)),
        ("archive_position".into(), jn(p.archive_position)),
        ("rekeyed".into(), Json::Bool(p.rekeyed)),
    ]);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(RECORD_FILE))?;
    f.write_all(format!("{}\n", body.to_text()).as_bytes())?;
    f.sync_all()
}

/// A prepared copy as its record says.
#[derive(Debug, Clone)]
pub struct PreparedInfo {
    pub restore_id: String,
    pub db: String,
    pub backup: String,
    pub last_transaction: u64,
    pub line: u64,
    pub created_ms: u64,
    pub expires_ms: u64,
    pub instant_ms: u64,
    pub records: u64,
    pub bytes: u64,
    pub base_position: u64,
    pub from_line: u64,
    /// Where the copy's archive ends (the swap checks it): `last_transaction` unless the copy was brought to the keys in use.
    pub archive_position: u64,
    pub rekeyed: bool,
}

/// The prepared copy of `name`, when there is one whose record reads.
pub fn prepared_of(data_dir: &Path, name: &str) -> Option<PreparedInfo> {
    let t = std::fs::read_to_string(prepared_dir(data_dir, name).join(RECORD_FILE)).ok()?;
    let Json::Obj(o) = json::parse(t.trim()).ok()? else { return None };
    let expires_ms = jnum(&o, "expires_ms")?;
    let last_transaction = jnum(&o, "last_transaction")?;
    Some(PreparedInfo {
        restore_id: jstr(&o, "restore_id").filter(|s| valid_restore_id(s))?,
        db: jstr(&o, "db")?,
        backup: jstr(&o, "backup")?,
        last_transaction,
        line: jnum(&o, "line")?,
        created_ms: expires_ms.saturating_sub(EXPIRES_AFTER_MS),
        expires_ms,
        instant_ms: jnum(&o, "instant_ms")?,
        records: jnum(&o, "records").unwrap_or(0),
        bytes: jnum(&o, "bytes").unwrap_or(0),
        base_position: jnum(&o, "base_position").unwrap_or(0),
        from_line: jnum(&o, "from_line").unwrap_or(0),
        archive_position: jnum(&o, "archive_position").unwrap_or(last_transaction),
        rekeyed: matches!(jget(&o, "rekeyed"), Some(Json::Bool(true))),
    })
}

/// The folders a swap kept of the old data: `NAME.before-restore-STAMP`.
#[derive(Debug, Clone)]
pub struct Kept {
    pub folder: String,
    pub created_ms: u64,
    pub bytes: u64,
}

pub fn kept_of(data_dir: &Path, name: &str) -> Vec<Kept> {
    let prefix = format!("{}{}", name, super::swap::KEPT_INFIX);
    let mut v: Vec<Kept> = std::fs::read_dir(data_dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let f = e.file_name().to_string_lossy().into_owned();
                    let stamp = f.strip_prefix(&prefix)?;
                    let secs = names::secs_of_stamp(stamp)?;
                    let bytes = std::fs::read_dir(e.path()).map(|rd| rd.flatten().filter_map(|x| x.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0);
                    Some(Kept { folder: f.clone(), created_ms: secs.max(0) as u64 * 1000, bytes })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.folder.cmp(&b.folder));
    v
}

/// What a start does about the prepared copies: the ones past 24 hours are removed (each is returned: database and
/// restore id, for the audit), and a copy that was being made when the process stopped is removed.  A folder is looked at
/// without a lock; only to REMOVE one is the database's backup lock tried (`lock_root` is where `.locks` is; never waited
/// for): a held lock means a restore, backup or swap is at work on that name, and the folder is left for a later tick.
pub fn tidy(data_dir: &Path, lock_root: &Path, now_ms: u64) -> Vec<(String, String)> {
    let mut expired = Vec::new();
    let Ok(rd) = std::fs::read_dir(data_dir) else { return expired };
    for e in rd.flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        if let Some(name) = f.strip_suffix(PARTIAL_SUFFIX) {
            if names::valid_db_name(name) && e.path().is_dir() {
                let Ok(_held) = super::lock(lock_root, name) else { continue };
                if e.path().is_dir() {
                    let _ = super::make::remove_tree(&e.path());
                }
            }
        } else if let Some(name) = f.strip_suffix(PREPARED_SUFFIX) {
            if !(names::valid_db_name(name) && e.path().is_dir()) {
                continue;
            }
            // a swap that is half done owns the folder: recovery decides
            if super::swap::intent_path(data_dir, name).exists() {
                continue;
            }
            let would_remove = match prepared_of(data_dir, name) {
                Some(p) => p.expires_ms <= now_ms,
                // a folder with no readable record is not a prepared copy: it cannot be swapped, so it is removed
                None => true,
            };
            if !would_remove {
                continue;
            }
            let Ok(_held) = super::lock(lock_root, name) else { continue };
            // look again, now that nothing else can be changing it
            if !e.path().is_dir() || super::swap::intent_path(data_dir, name).exists() {
                continue;
            }
            match prepared_of(data_dir, name) {
                Some(p) if p.expires_ms <= now_ms => {
                    if super::make::remove_tree(&e.path()).is_ok() {
                        expired.push((name.to_string(), p.restore_id));
                    }
                }
                Some(_) => {}
                None => {
                    let _ = super::make::remove_tree(&e.path());
                }
            }
        }
    }
    expired
}

/// Test hook (not in a release build): `prepare --as` waits here, holding its locks, after it made its partial folder.
#[cfg(test)]
pub(crate) static PAUSE_AFTER_PARTIAL: std::sync::Mutex<Option<(String, std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn pause_point(target: &str) {
    let hook = {
        let mut g = PAUSE_AFTER_PARTIAL.lock().unwrap();
        if g.as_ref().is_some_and(|h| h.0 == target) { g.take() } else { None }
    };
    if let Some((_, reached, go)) = hook {
        let _ = reached.send(());
        let _ = go.recv();
    }
}

/// Prepares a restore (or, with `as_name`, makes the copy a database of its own).
pub fn prepare(req: &Request<'_>) -> Result<Prepared, BackupError> {
    if !names::valid_db_name(req.name) {
        return Err(BackupError::new(Kind::NotFound, format!("{} is not a database name", req.name)));
    }
    let target = req.as_name.unwrap_or(req.name);
    let exists_refusal = |a: &str| -> Result<(), BackupError> {
        let p = crate::Paths::of(&req.data_dir.join(a));
        if p.any_exists() || !p.move_leftovers().is_empty() || prepared_dir(req.data_dir, a).exists() {
            return Err(BackupError::new(Kind::Exists, format!("there is a database {} already: restore under another name, or swap the restore into {} itself with `wmv backup swap`", a, a)));
        }
        Ok(())
    };
    if let Some(a) = req.as_name {
        if !names::valid_new_db_name(a) {
            return Err(BackupError::new(Kind::Refused, format!("{:?} is not a name for a new database: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.', not `system`, not ending in .prepared and without .before-restore-", a)));
        }
        exists_refusal(a)?;
    }
    let _lock = lock(req.lock_root, req.name)?;
    // the target's own lock too (a second one, tried, never waited for), held until the copy is in place or removed
    let _target_lock = match req.as_name {
        Some(a) if a != req.name => {
            let l = lock(req.lock_root, a).map_err(|e| {
                if e.kind == Kind::Busy {
                    BackupError::new(Kind::Busy, format!("a restore, backup, verification or prune of {} is running now: try again when it has ended", a))
                } else {
                    e
                }
            })?;
            // the check again, now that no other maker can be at work on the name
            exists_refusal(a)?;
            Some(l)
        }
        _ => None,
    };
    // a backup of a retired database key is prepared too (a copy for a swap): it ends brought to the keys in use
    let ch = choose_with(req, req.as_name.is_none())?;
    let partial = partial_dir(req.data_dir, target);
    let _ = super::make::remove_tree(&partial);
    std::fs::create_dir(&partial).map_err(|e| BackupError::failed(format!("{}: {}", partial.display(), crate::master::reason(&e))))?;
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o700))?;
    #[cfg(test)]
    pause_point(target);
    let result = (|| -> Result<Prepared, BackupError> {
        let built = build(req, &ch, target, &partial, true)?;
        let (rekeyed, archive_position, bytes) = match (ch.retired, req.live) {
            (true, Some(live)) => {
                // (the copy is made in `partial`, which a start removes when it was left half made: a half-keyed copy is never visible)
                let pos = crate::rekey::rekey_copy(&partial, req.name, target, &ch.key, live, req.master, req.master_gen)?;
                let tp = crate::Paths::of(&partial.join(target));
                (true, pos, super::make::file_len(&tp.data) + super::make::file_len(&tp.archive))
            }
            _ => (false, ch.stop, built.bytes),
        };
        let live_last = req.live.map(|l| l.journals().archive.last_seq());
        let mut p = Prepared {
            db: req.name.to_string(),
            as_name: req.as_name.map(str::to_string),
            restore_id: None,
            expires_ms: None,
            backup: ch.base.stamp.clone(),
            line: ch.last_line,
            records: built.records,
            last_transaction: ch.stop,
            lost_after: live_last.map_or(0, |l| l.saturating_sub(ch.stop)),
            instant_ms: ch.instant_ms,
            replaced: None,
            ledger: built.ledger,
            bytes,
            base_position: ch.base.manifest.position,
            from_line: ch.from_line.number,
            rekeyed,
            archive_position,
        };
        match req.as_name {
            Some(a) => finish_copy(req, &ch, &p, &partial, a, false)?,
            None => {
                let id = crypto::to_hex(&crypto::random_bytes(16));
                p.restore_id = Some(id);
                p.expires_ms = Some(req.now_ms + EXPIRES_AFTER_MS);
                write_record(&partial, &p, req.name)?;
                super::make::sync_dir(&partial)?;
                let dest = prepared_dir(req.data_dir, req.name);
                p.replaced = prepared_of(req.data_dir, req.name).map(|o| o.restore_id);
                if dest.exists() {
                    super::make::remove_tree(&dest)?;
                }
                std::fs::rename(&partial, &dest)?;
                super::make::sync_dir(req.data_dir)?;
            }
        }
        Ok(p)
    })();
    if result.is_err() || req.as_name.is_some() {
        let _ = super::make::remove_tree(&partial);
    }
    result
}

/// Makes the database `req.name` itself (the system database too) under its own name in `req.data_dir`, from the backups in
/// `req.root` and the frames after them (`req.target`; `req.live` is None): what `wmv install --restore` stages for each
/// database of a carried backups folder.  `req.lock_root` is a folder the caller owns (its `.locks` is made there).  Nothing
/// outside `req.data_dir` is written; anything made is removed again when a step fails.
pub fn prepare_as_is(req: &Request<'_>) -> Result<Prepared, BackupError> {
    if !names::valid_db_name(req.name) {
        return Err(BackupError::new(Kind::NotFound, format!("{} is not a database name", req.name)));
    }
    let target = req.name;
    let paths = crate::Paths::of(&req.data_dir.join(target));
    if paths.any_exists() {
        return Err(BackupError::new(Kind::Exists, format!("there is a database {} in {} already", target, req.data_dir.display())));
    }
    let _lock = lock(req.lock_root, req.name)?;
    let ch = choose(req)?;
    let partial = partial_dir(req.data_dir, target);
    let _ = super::make::remove_tree(&partial);
    std::fs::create_dir(&partial).map_err(|e| BackupError::failed(format!("{}: {}", partial.display(), crate::master::reason(&e))))?;
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o700))?;
    let result = (|| -> Result<Prepared, BackupError> {
        let built = build(req, &ch, target, &partial, false)?;
        let p = Prepared {
            db: req.name.to_string(),
            as_name: Some(target.to_string()),
            restore_id: None,
            expires_ms: None,
            backup: ch.base.stamp.clone(),
            line: ch.last_line,
            records: built.records,
            last_transaction: ch.stop,
            lost_after: 0,
            instant_ms: ch.instant_ms,
            replaced: None,
            ledger: built.ledger,
            bytes: built.bytes,
            base_position: ch.base.manifest.position,
            from_line: ch.from_line.number,
            rekeyed: false,
            archive_position: ch.stop,
        };
        finish_copy(req, &ch, &p, &partial, target, true)?;
        Ok(p)
    })();
    let _ = super::make::remove_tree(&partial);
    result
}

/// Ends an `--as` copy: the key file, the audit journal and the archive are put in place, the data file LAST (it is the
/// file a database is listed by).  Anything made is removed when a step fails.
fn finish_copy(req: &Request<'_>, ch: &Chosen<'_>, p: &Prepared, partial: &Path, as_name: &str, keep_audit: bool) -> Result<(), BackupError> {
    let paths = crate::Paths::of(&req.data_dir.join(as_name));
    let from = crate::Paths::of(&partial.join(as_name));
    let mut made: Vec<PathBuf> = Vec::new();
    let r = (|| -> Result<(), BackupError> {
        let mut kf = ch.key.clone();
        kf.name = as_name.to_string();
        kf.master_fp = keyfile::fingerprint(req.master);
        kf.master_gen = req.master_gen;
        keyfile::write_new(&paths, req.master, &kf).map_err(|e| BackupError::failed(e.to_string()))?;
        made.push(paths.key.clone());
        {
            // a restore on a new machine keeps the backup's own audit copy and continues its hash chain
            let audit = if keep_audit {
                std::fs::copy(paths_in(&ch.base.dir, req.name).audit, &paths.audit)?;
                made.push(paths.audit.clone());
                std::fs::set_permissions(&paths.audit, std::fs::Permissions::from_mode(0o600))?;
                journal::audit::AuditJournal::open(&paths.audit, ch.key.db_key.key())?
            } else {
                let a = journal::audit::AuditJournal::create(&paths.audit, ch.key.db_key.key())?;
                made.push(paths.audit.clone());
                a
            };
            let text = format!("database {} made from the backup {} of {} at position {}", as_name, p.backup, req.name, p.last_transaction);
            let detail = note_json(
                "backup.restore_origin",
                &text,
                vec![("source", js(req.name)), ("backup", js(&p.backup)), ("position", jn(p.last_transaction)), ("source_audit_head", js(&ch.base.manifest.audit_head))],
            );
            audit.append(&[event_entry(as_name, as_name, req.now_ms, detail)])?;
        }
        std::fs::set_permissions(&paths.audit, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&from.archive, &paths.archive)?;
        made.push(paths.archive.clone());
        std::fs::set_permissions(&paths.archive, std::fs::Permissions::from_mode(0o600))?;
        std::fs::set_permissions(&from.data, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&from.data, &paths.data)?;
        made.push(paths.data.clone());
        super::make::sync_dir(req.data_dir)?;
        Ok(())
    })();
    if r.is_err() {
        for f in made.iter().rev() {
            let _ = std::fs::remove_file(f);
        }
    }
    r
}

/// Removes the prepared copy of `name` (an expired one, or one a swap used).
pub fn discard(data_dir: &Path, name: &str) -> std::io::Result<()> {
    super::make::remove_tree(&prepared_dir(data_dir, name))
}

/// The newest verified backup of the database as a restore would pick for `--latest`, if any: (stamp, position).
pub fn newest_usable(root: &Path, name: &str, master: &SecretKey) -> Option<(String, u64)> {
    list::newest_verified(root, name, Some(master)).map(|e| (e.stamp, e.manifest.position))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restore_id_is_32_lower_case_hex_digits() {
        assert!(valid_restore_id(&"0".repeat(32)));
        assert!(valid_restore_id("0123456789abcdef0123456789abcdef"));
        for bad in ["", "no-such-id", &"A".repeat(32), &"0".repeat(31), &"0".repeat(33), "../0123456789abcdef0123456789abc"] {
            assert!(!valid_restore_id(bad), "{}", bad);
        }
    }

    #[test]
    fn hex_hashes_read_back() {
        let h = [7u8; 32];
        assert_eq!(hash_of_hex(&crypto::to_hex(&h)), Some(h));
        assert_eq!(hash_of_hex("zz"), None);
    }

    #[test]
    fn a_coded_note_has_exactly_the_three_members_the_audit_reads() {
        let t = note_json("backup.restore_origin", "text", vec![("position", jn(3))]);
        let Json::Obj(o) = json::parse(&t).unwrap() else { panic!() };
        assert_eq!(o.len(), 3);
        assert_eq!(jstr(&o, "code").as_deref(), Some("backup.restore_origin"));
    }

    #[test]
    fn a_restore_being_made_is_not_tidied_away_and_a_second_into_the_same_name_is_busy() {
        let dir = std::env::temp_dir().join(format!("wmv-df10-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let backups = dir.join("backups");
        let m = SecretKey::from_bytes(&[22; 32]);
        let src = crate::Database::create(&dir.join("crm"), &m).unwrap();
        {
            let mut s = src.session();
            s.set_readable(Some(txn::all_readable()));
            s.write(store::ks::FIRST_USER, b"a", b"1").unwrap();
        }
        super::super::make::backup_now(&backups, &src, &m, &super::super::make::Options::default()).unwrap();
        let mk = |as_name: &'static str| {
            let (dir, backups, m) = (dir.clone(), backups.clone(), m.clone());
            std::thread::spawn(move || {
                let req = Request { data_dir: &dir, root: &backups, lock_root: &backups, name: "crm", target: Target::Latest, as_name: Some(as_name), master: &m, master_gen: 1, live: None, now_ms: names::ms_now() };
                prepare(&req).map(|_| ()).map_err(|e| (e.kind, e.message))
            })
        };
        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        *PAUSE_AFTER_PARTIAL.lock().unwrap() = Some(("rold".to_string(), reached_tx, go_rx));
        let first = mk("rold");
        reached_rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
        let partial = dir.join("rold.prepared.partial");
        assert!(partial.is_dir());
        // a tidy leaves the folder being made, and takes no lock of its own on it
        assert!(tidy(&dir, &backups, names::ms_now() + 1).is_empty());
        assert!(partial.is_dir());
        // a second restore into the same name is busy, with the sentence, and does not touch the first one's folder
        // (from another source database: the same source would meet the first one's source lock instead)
        let other = crate::Database::create(&dir.join("other"), &m).unwrap();
        super::super::make::backup_now(&backups, &other, &m, &super::super::make::Options::default()).unwrap();
        let second = {
            let (dir, backups, m) = (dir.clone(), backups.clone(), m.clone());
            std::thread::spawn(move || {
                let req = Request { data_dir: &dir, root: &backups, lock_root: &backups, name: "other", target: Target::Latest, as_name: Some("rold"), master: &m, master_gen: 1, live: None, now_ms: names::ms_now() };
                prepare(&req).map(|_| ()).map_err(|e| (e.kind, e.message))
            })
        };
        let e = second.join().unwrap().unwrap_err();
        assert_eq!(e.0, Kind::Busy);
        assert_eq!(e.1, "a restore, backup, verification or prune of rold is running now: try again when it has ended");
        assert!(partial.is_dir());
        go_tx.send(()).unwrap();
        first.join().unwrap().unwrap();
        // done: the partial folder is gone, and the lock is free
        assert!(!partial.exists());
        assert!(super::super::lock(&backups, "rold").is_ok());
        drop(src);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tidy_skips_a_held_name_removes_a_free_one_and_locks_nothing_it_keeps() {
        let dir = std::env::temp_dir().join(format!("wmv-df10t-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backups = dir.join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        let record = |db: &str, id: &str, expires: u64| {
            let d = prepared_dir(&dir, db);
            std::fs::create_dir_all(&d).unwrap();
            let text = format!("{{\"restore_id\":\"{}\",\"db\":\"{}\",\"backup\":\"b\",\"last_transaction\":1,\"line\":1,\"instant_ms\":1,\"expires_ms\":{}}}\n", id, db, expires);
            std::fs::write(d.join(RECORD_FILE), text).unwrap();
        };
        let id_a = "a".repeat(32);
        let id_b = "b".repeat(32);
        let id_k = "c".repeat(32);
        record("held", &id_a, 100);
        record("free", &id_b, 100);
        record("fresh", &id_k, u64::MAX / 2);
        std::fs::create_dir_all(dir.join("held2.prepared.partial")).unwrap();
        std::fs::create_dir_all(dir.join("free2.prepared.partial")).unwrap();
        let h1 = super::super::lock(&backups, "held").unwrap();
        let h2 = super::super::lock(&backups, "held2").unwrap();
        let gone = tidy(&dir, &backups, 1000);
        assert_eq!(gone, vec![("free".to_string(), id_b.clone())]);
        assert!(prepared_dir(&dir, "held").is_dir() && !prepared_dir(&dir, "free").exists());
        assert!(dir.join("held2.prepared.partial").is_dir() && !dir.join("free2.prepared.partial").exists());
        // the one it kept (not expired) was never locked: a lock of that name succeeds
        assert!(super::super::lock(&backups, "fresh").is_ok());
        drop((h1, h2));
        // released: the held ones go, the expired one is returned once
        let gone = tidy(&dir, &backups, 1000);
        assert_eq!(gone, vec![("held".to_string(), id_a)]);
        assert!(!dir.join("held2.prepared.partial").exists());
        assert!(tidy(&dir, &backups, 1000).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_erasure_ledger_step_is_a_no_op_until_privacy_exists() {
        assert_eq!(apply_erasure_ledger(Path::new("/nonexistent")).unwrap(), Ledger { count: 0, head: None, applied: 0 });
    }
}
