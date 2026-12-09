// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Restores as the system runs them (backup design 3, 3a; `cleanroom/shared/backup-stage3-names.md`): the engine is
//! `db::backup::restore` and `db::backup::swap`; this is what needs the system database - the time zone of a database
//! (a zoneless `--to`), the system audit (a prepare, a copy, a replaced or expired copy, a swap, a refusal), the opener
//! of the databases, the settings a restored database starts with - and the system database's own restore, whose
//! summary is a difference in security terms and whose swap keeps what is tighter in the live system.

use crate::jx::{self, Get};
use crate::system::{parse_token, parse_user, Note, System};
use db::backup::line::Line;
use db::backup::restore::{self, Prepared, PreparedInfo, Target};
use db::backup::swap::{self, SwapRequest};
use db::backup::{names, schedule, BackupError, Kind};
use journal::audit::Action;
use oslayer::tz::Zone;
use settings::{Overrides, Scope};
use std::collections::BTreeMap;
use std::path::Path;
use store::Reader;
use text::json::Json;

/// What to restore to, as the person said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetText {
    /// `--to TIME`: RFC 3339 with an offset, or a zoneless local time in the database's zone.
    To(String),
    Before(u64),
    Latest,
    Backup(String),
}

pub struct RestoreRequest<'a> {
    pub db: &'a str,
    pub target: TargetText,
    pub as_name: Option<&'a str>,
    pub from: Option<&'a Path>,
}

/// Why a restore command was not done.
#[derive(Debug)]
pub enum RestoreError {
    /// Not a command (a time that is not a time, `--from` without `--as`): exit 2, `400 request.invalid`.
    Usage(String),
    /// Refused: exit 1, the kind's own status.
    Backup(BackupError),
}

impl From<BackupError> for RestoreError {
    fn from(e: BackupError) -> RestoreError {
        RestoreError::Backup(e)
    }
}

impl RestoreError {
    pub fn message(&self) -> String {
        match self {
            RestoreError::Usage(m) => m.clone(),
            RestoreError::Backup(e) => e.message.clone(),
        }
    }
}

/// The answer of `parse_time`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeParse {
    Instant(u64),
    /// Not a time in either form.
    Bad,
    /// A local time that happens twice (the clocks go back).
    Ambiguous,
    /// A local time that does not happen (the clocks go forward).
    Missing,
}

/// A `--to` time: RFC 3339 with an offset (`2026-11-26T03:30:00Z`, `...+01:00`), or a local time in `zone`
/// (`YYYY-MM-DD HH:MM[:SS]` or `YYYY-MM-DDTHH:MM[:SS]`) that is refused when it is ambiguous or does not exist.
pub fn parse_time(text: &str, zone: &Zone) -> TimeParse {
    let t = text.trim();
    if let Some(ms) = names::ms_of_iso(t) {
        return TimeParse::Instant(ms);
    }
    let Some((date, clock)) = t.split_once([' ', 'T']) else { return TimeParse::Bad };
    let dp: Vec<&str> = date.split('-').collect();
    let cp: Vec<&str> = clock.split(':').collect();
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    if dp.len() != 3 || !digits(dp[0], 4) || !digits(dp[1], 2) || !digits(dp[2], 2) || !(2..=3).contains(&cp.len()) || !cp.iter().all(|c| digits(c, 2)) {
        return TimeParse::Bad;
    }
    let seconds = cp.get(2).copied().unwrap_or("00");
    let as_utc = format!("{}T{}:{}:{}Z", date, cp[0], cp[1], seconds);
    let Some(ms) = names::ms_of_iso(&as_utc) else { return TimeParse::Bad };
    let local = (ms / 1000) as i64;
    let mut found: Vec<i64> = Vec::new();
    for off in [zone.offset_at(local - 86_400), zone.offset_at(local), zone.offset_at(local + 86_400)] {
        let utc = local - off as i64;
        if zone.offset_at(utc) == off && !found.contains(&utc) {
            found.push(utc);
        }
    }
    match found.len() {
        1 if found[0] >= 0 => TimeParse::Instant(found[0] as u64 * 1000),
        0 => TimeParse::Missing,
        _ => TimeParse::Ambiguous,
    }
}

fn line_json(l: &Line) -> Json {
    l.to_json()
}

fn opt_s(v: Option<&str>) -> Json {
    v.map_or(Json::Null, jx::s)
}

fn read_all(st: &store::SqlStore, ks: u32) -> Result<Vec<(Vec<u8>, Vec<u8>)>, String> {
    st.range(ks, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())
}

impl System {
    /// The time zone of a database (UTC when it has none or is not a database).
    pub fn restore_zone(&self, db: &str) -> Zone {
        if db == names::SYSTEM {
            return Zone::server();
        }
        Zone::parse(self.db_value(db, "time_zone").as_text().unwrap_or("UTC")).unwrap_or(Zone::UTC)
    }

    /// `instant_local`: the instant in the database's zone, with its offset.
    pub fn restore_local_time(&self, db: &str, ms: u64) -> String {
        schedule::rfc3339_in(&self.restore_zone(db), (ms / 1000) as i64)
    }

    fn restore_target(&self, r: &RestoreRequest<'_>) -> Result<Target, RestoreError> {
        Ok(match &r.target {
            TargetText::Latest => Target::Latest,
            TargetText::Before(n) => Target::Before(*n),
            TargetText::Backup(s) => {
                if !names::valid_stamp(s) {
                    return Err(RestoreError::Usage(format!("{:?} is not a backup stamp: YYYYMMDD-HHMMSS (see `wmv backup list`)", s)));
                }
                Target::Backup(s.clone())
            }
            TargetText::To(t) => match parse_time(t, &self.restore_zone(r.db)) {
                TimeParse::Instant(ms) => Target::Time(ms),
                TimeParse::Bad => return Err(RestoreError::Usage(format!("{:?} is not a time: RFC 3339 with an offset (2026-11-26T03:30:00Z, 2026-11-26T03:30:00+01:00), or a local time in the database's zone (2026-11-26 03:30)", t))),
                TimeParse::Ambiguous => return Err(BackupError::new(Kind::TimeAmbiguous, format!("{} happens twice in the zone of {} (the clocks go back): say which with an offset, such as {}+01:00 or {}+00:00", t, r.db, t.replace(' ', "T"), t.replace(' ', "T"))).into()),
                TimeParse::Missing => return Err(BackupError::new(Kind::TimeAmbiguous, format!("{} does not happen in the zone of {} (the clocks go forward): say the time with an offset, such as {}+01:00", t, r.db, t.replace(' ', "T"))).into()),
            },
        })
    }

    /// Prepares a restore of `r.db` (or, with `as_name`, makes the copy a database of its own): the answer of
    /// `backup restore` and `POST /system/restores`, and one audit entry.
    pub fn restore_prepare(&self, r: &RestoreRequest<'_>, actor: &str, client: &str) -> Result<Json, RestoreError> {
        let name = r.db;
        let is_system = name == names::SYSTEM;
        if !names::valid_db_name(name) {
            return Err(BackupError::new(Kind::NotFound, format!("{} is not a database name (lower-case letters, digits, '_', '-' and '.')", name)).into());
        }
        if is_system {
            if let Some(e) = self.rotation_blocks_system_restore() {
                return Err(self.refused(actor, client, name, e));
            }
        }
        // while a rekey is active a restore (or `--as` copy) of ANY database is refused (key-rotation-names.md s15 "Restores")
        if let Some(e) = self.rekey_blocks_restore() {
            return Err(self.refused(actor, client, name, e));
        }
        if is_system && (r.as_name.is_some() || r.from.is_some()) {
            return Err(BackupError::new(Kind::Refused, "the system database is restored in place only, from the machine: a second system database of people and tokens is never made (no --as, no --from)").into());
        }
        if r.from.is_some() && r.as_name.is_none() {
            return Err(RestoreError::Usage("--from takes the backups from another folder and makes a NEW database from one: it needs --as NAME".into()));
        }
        let target = self.restore_target(r).inspect_err(|e| {
            if let RestoreError::Backup(b) = e {
                self.audit_restore_refused(actor, client, name, &b.kind);
            }
        })?;
        let live = if r.from.is_some() { None } else { Some(self.backup_target(name).map_err(|e| self.refused(actor, client, name, e))?) };
        let lock_root = self.backups_root();
        let root = r.from.map(Path::to_path_buf).unwrap_or_else(|| lock_root.clone());
        let req = restore::Request {
            data_dir: &self.dir,
            root: &root,
            lock_root: &lock_root,
            name,
            target,
            as_name: r.as_name,
            master: &self.master,
            master_gen: self.db.key_file().master_gen,
            live: live.as_ref(),
            now_ms: names::ms_now(),
        };
        let p = restore::prepare(&req).map_err(|e| self.refused(actor, client, name, e))?;
        let mut diff = None;
        match (&p.as_name, &p.restore_id) {
            (Some(copy), _) => {
                self.audit_backup(actor, client, true, name, "backup.restore_copied", format!("{} was restored from the backup {} of {} at position {} as the database {}", copy, p.backup, name, p.last_transaction, copy), |n| n.s("as", copy).s("backup", &p.backup).n("last_transaction", p.last_transaction));
                // A copy starts quiet, and has its first backup (as every database made has).
                if let Ok(Some(d)) = self.open_database(copy) {
                    let _ = swap::apply_quiet(&d);
                    let _ = self.backup_handle(&d, actor, client);
                }
            }
            (None, Some(id)) => {
                if let Some(old) = &p.replaced {
                    self.audit_backup(actor, client, true, name, "backup.restore_replaced", format!("the prepared copy {} of {} was replaced by a newer one", old, name), |n| n.s("restore_id", old));
                }
                self.audit_backup(actor, client, true, name, "backup.restore_prepared", format!("a restore of {} to the backup {} at position {} was prepared (restore id {})", name, p.backup, p.last_transaction, id), |n| {
                    let mut n = n.s("restore_id", id).s("backup", &p.backup).n("last_transaction", p.last_transaction);
                    n.params.push(("replaced".into(), opt_s(p.replaced.as_deref())));
                    n
                });
                if is_system {
                    diff = self.system_security_difference(name).ok();
                }
            }
            _ => {}
        }
        Ok(self.prepared_json(&p, diff))
    }

    /// Section 12 item 4: the system database is neither restored nor swapped while a master key rotation is running (`backup.busy`).
    fn rotation_blocks_system_restore(&self) -> Option<BackupError> {
        self.rotation_active().map(|r| BackupError::new(Kind::Busy, format!("a master key rotation (to generation {}) is {}: the system database is neither restored nor swapped until it has finished; `wmv key status` says where it stands, `wmv key rotate --resume` finishes it", r.to, r.state)))
    }

    /// While a rekey is running no database is restored, swapped or copied (`backup.busy`): its files are being rebuilt under new keys.
    fn rekey_blocks_restore(&self) -> Option<BackupError> {
        // an after-theft rotation rebuilds every database under new keys: no database is restored, swapped or copied until it has finished
        if let Some(r) = self.after_theft_active() {
            return Some(BackupError::new(Kind::Busy, format!("a master key rotation after a theft (to generation {}) is {}: no restore or swap is made until it has finished; `wmv key rotate --resume` goes on with it", r.to, r.state)));
        }
        self.rekey_active().map(|r| BackupError::new(Kind::Busy, format!("a rekey of {} is running: no restore or swap is made until it has finished; `wmv key rekey {}` goes on with it", r.db, r.db)))
    }

    fn refused(&self, actor: &str, client: &str, db: &str, e: BackupError) -> RestoreError {
        self.audit_restore_refused(actor, client, db, &e.kind);
        RestoreError::Backup(e)
    }

    /// `backup.restore_refused`: who tried, which database, and the code of the refusal.
    pub fn audit_restore_refused(&self, actor: &str, client: &str, db: &str, kind: &Kind) {
        let code = kind.code();
        self.audit_backup(actor, client, false, db, "backup.restore_refused", format!("a restore of {} was refused: {}", db, code), |n| n.s("code", code));
    }

    fn prepared_json(&self, p: &Prepared, diff: Option<Json>) -> Json {
        let id = p.restore_id.as_deref();
        let mut items = vec![
            ("db", jx::s(&p.db)),
            ("as", opt_s(p.as_name.as_deref())),
            ("state", jx::s(if p.as_name.is_some() { "copied" } else { "prepared" })),
            ("restore_id", opt_s(id)),
            ("expires_at", p.expires_ms.map_or(Json::Null, |ms| jx::s(&names::iso(ms)))),
            ("backup", jx::s(&p.backup)),
            ("line", jx::n(p.line)),
            ("records", jx::n(p.records)),
            ("last_transaction", jx::n(p.last_transaction)),
            ("lost_after", jx::n(p.lost_after)),
            ("instant_utc", jx::s(&names::iso(p.instant_ms))),
            ("instant_local", jx::s(&self.restore_local_time(&p.db, p.instant_ms))),
            ("replaced", opt_s(p.replaced.as_deref())),
            ("erasure_ledger", jx::obj(vec![("count", jx::n(p.ledger.count)), ("head", opt_s(p.ledger.head.as_deref())), ("applied", jx::n(p.ledger.applied))])),
            ("bytes", jx::n(p.bytes)),
        ];
        // N27 / item 14: `rotated` is true only when the backup needed an OLD kit (it is of a kit this installation no longer holds); a backup
        // the current kit's K opens answers false.  `kit_generation` is the number of the kit that made the backup (its lock's `kit_no`).
        let man = std::fs::read_to_string(self.backups_root().join(&p.db).join(&p.backup).join(db::backup::MANIFEST_FILE)).ok().and_then(|t| db::backup::manifest::parse(&t).ok()).map(|r| r.manifest);
        let (rotated, kit_gen) = match &man {
            Some(m) => {
                let old_kit = m.recovery.as_ref().is_some_and(|r| !self.kit_current_id().is_some_and(|c| c.eq_ignore_ascii_case(&r.kit_id)));
                (old_kit, jx::n(m.kit_number() as u64))
            }
            None => (false, Json::Null),
        };
        // (a prepared copy of a backup of a retired database key was brought to the keys in use: s15 "Restores")
        items.push(("rotated", jx::b(rotated || p.rekeyed)));
        items.push(("kit_generation", kit_gen));
        if let Some(d) = diff {
            items.push(("security_difference", d));
        }
        jx::obj(items)
    }

    /// What `restore_swap` would lose, read only: the lost count against the live position now and what the prepared copy
    /// is (what a person is shown before they type `swap`).
    pub fn restore_swap_preview(&self, db: &str, id: &str) -> Result<Json, RestoreError> {
        if !names::valid_db_name(db) {
            return Err(BackupError::new(Kind::NotFound, format!("{} is not a database name", db)).into());
        }
        let info = self.restore_info(db, id)?;
        let live = self.backup_target(db)?;
        let lost = live.journals().archive.last_seq().saturating_sub(info.last_transaction);
        Ok(jx::obj(vec![
            ("db", jx::s(db)),
            ("restore_id", jx::s(id)),
            ("backup", jx::s(&info.backup)),
            ("instant_utc", jx::s(&names::iso(info.instant_ms))),
            ("instant_local", jx::s(&self.restore_local_time(db, info.instant_ms))),
            ("last_transaction", jx::n(info.last_transaction)),
            ("lost_after", jx::n(lost)),
        ]))
    }

    /// The prepared copy `id` of `db`, or the reason there is none: unknown (404), replaced or expired (410, from what
    /// the system audit remembers).
    pub fn restore_info(&self, db: &str, id: &str) -> Result<PreparedInfo, RestoreError> {
        let none = |k: Kind, m: String| RestoreError::Backup(BackupError::new(k, m));
        if !restore::valid_restore_id(id) {
            return Err(none(Kind::RestoreNotFound, format!("{:?} is not a restore id: it is the 32 hexadecimal digits `wmv backup restore` answered", id)));
        }
        match restore::prepared_of(&self.dir, db) {
            Some(p) if p.restore_id == id => {
                if p.expires_ms <= names::ms_now() {
                    return Err(none(Kind::RestoreExpired, format!("the restore {} of {} expired at {}: prepare a new one", id, db, names::iso(p.expires_ms))));
                }
                Ok(p)
            }
            _ => Err(match self.restore_id_history(id) {
                Some("backup.restore_replaced") => none(Kind::RestoreReplaced, format!("the restore {} of {} was replaced by a later prepare: use the newer restore id (`wmv backup status`)", id, db)),
                Some(_) => none(Kind::RestoreExpired, format!("the restore {} of {} expired and was removed: prepare a new one", id, db)),
                None => none(Kind::RestoreNotFound, format!("there is no prepared copy {} of {}: prepare one with `wmv backup restore {} ...`", id, db, db)),
            }),
        }
    }

    /// What the system audit remembers of a restore id: `backup.restore_replaced` or `backup.restore_expired`.
    fn restore_id_history(&self, id: &str) -> Option<&'static str> {
        let rows = self.backup_audit_window()?;
        for (_, e) in rows.into_iter().rev() {
            if e.action != Action::KeyEvent {
                continue;
            }
            let Some(note) = e.after.as_deref().and_then(Note::parse) else { continue };
            let said = note.params.iter().any(|(k, v)| k == "restore_id" && matches!(v, Json::Str(s) if s == id));
            if said && note.code == "backup.restore_replaced" {
                return Some("backup.restore_replaced");
            }
            if said && note.code == "backup.restore_expired" {
                return Some("backup.restore_expired");
            }
        }
        None
    }

    /// Swaps the prepared copy `id` in for the database `db` (never the system database: `restore_swap_system`).  The
    /// answer is the swap's: the abandoned tail, the kept folder, the new line and the verified backup taken at once.
    pub fn restore_swap(&self, db: &str, id: &str, exactly: bool, actor: &str, client: &str) -> Result<Json, RestoreError> {
        if db == names::SYSTEM {
            return Err(BackupError::new(Kind::Refused, "the system database is swapped from the machine with the server stopped: `wmv backup swap system ID`").into());
        }
        if !names::valid_db_name(db) {
            return Err(BackupError::new(Kind::NotFound, format!("{} is not a database name", db)).into());
        }
        if let Some(e) = self.rekey_blocks_restore() {
            return Err(self.refused(actor, client, db, e));
        }
        let info = match self.restore_info(db, id) {
            Ok(i) => i,
            Err(RestoreError::Backup(e)) => {
                if e.kind == Kind::RestoreExpired {
                    // an expired copy is removed, and the audit remembers its id - under the database's backup lock (tried, never
                    // waited for: held means something is at work on the name, and nothing is removed), and only when it is
                    // still that copy and still expired once the lock is held
                    if restore::prepared_of(&self.dir, db).is_some_and(|p| p.restore_id == id) {
                        if let Ok(_held) = db::backup::lock(&self.backups_root(), db) {
                            let now = names::ms_now();
                            if restore::prepared_of(&self.dir, db).is_some_and(|p| p.restore_id == id && p.expires_ms <= now) {
                                let _ = restore::discard(&self.dir, db);
                                self.audit_backup(actor, client, true, db, "backup.restore_expired", format!("the prepared copy {} of {} expired and was removed", id, db), |n| n.s("restore_id", id));
                            }
                        }
                    }
                }
                return Err(self.refused(actor, client, db, e));
            }
            Err(e) => return Err(e),
        };
        let live = self.backup_target(db).map_err(|e| self.refused(actor, client, db, e))?;
        let lock_root = self.backups_root();
        let req = SwapRequest { data_dir: &self.dir, lock_root: &lock_root, name: db, restore_id: id, exactly, master: &self.master, now_ms: names::ms_now(), live: &live, stop_after: None };
        let (s, newdb) = swap::swap(&req).map_err(|e| self.refused(actor, client, db, e))?;
        // the system audit: who, the restore id, the backup, where it went back to, what was left behind
        self.audit_backup(
            actor,
            client,
            true,
            db,
            "backup.restore_swapped",
            format!("{} was restored to the backup {} at position {} ({}): {} transaction(s) after it are not in the database, kept in {}", db, s.backup, s.last_transaction, names::iso(s.instant_ms), s.lost_after, s.kept),
            |n| {
                let mut n = n.s("restore_id", id).s("backup", &s.backup).n("position", s.last_transaction).s("instant_utc", &names::iso(s.instant_ms));
                n.params.push(("abandoned".into(), jx::obj(vec![("position", jx::n(s.abandoned_position)), ("chain_hash", jx::s(&s.abandoned_hash))])));
                n.params.push(("kept".into(), jx::s(&s.kept)));
                n.params.push(("line".into(), line_json(&s.line)));
                n.n("lost_after", s.lost_after)
            },
        );
        self.audit_recovered_swaps(actor, client);
        // right after a swap a verified backup is taken: the new line's base
        let base = self.backup_handle(&newdb, actor, client).ok().map(|m| m.stamp);
        let _ = info;
        Ok(self.swapped_json(&s, base.as_deref()))
    }

    fn swapped_json(&self, s: &swap::Swapped, line_base: Option<&str>) -> Json {
        jx::obj(vec![
            ("db", jx::s(&s.db)),
            ("restore_id", jx::s(&s.restore_id)),
            ("state", jx::s("swapped")),
            ("backup", jx::s(&s.backup)),
            ("instant_utc", jx::s(&names::iso(s.instant_ms))),
            ("instant_local", jx::s(&self.restore_local_time(&s.db, s.instant_ms))),
            ("last_transaction", jx::n(s.last_transaction)),
            ("lost_after", jx::n(s.lost_after)),
            ("abandoned", jx::obj(vec![("position", jx::n(s.abandoned_position)), ("chain_hash", jx::s(&s.abandoned_hash))])),
            ("kept", jx::s(&s.kept)),
            ("line", line_json(&s.line)),
            ("line_base", opt_s(line_base)),
        ])
    }

    /// The swap of the SYSTEM database, from the machine with the server stopped: what is tighter in the live system
    /// stays (revoked tokens, disabled people, the live passwords and second factors, lock-outs and replay steps; a
    /// setting that would loosen), what is only in the prepared copy returns; then the swap.  The system database is
    /// the one this `System` holds: it is closed by the swap, and this `System` must not be used afterwards.
    pub fn restore_swap_system(&self, id: &str, actor: &str, client: &str) -> Result<Json, RestoreError> {
        if let Some(e) = self.rotation_blocks_system_restore() {
            return Err(self.refused(actor, client, names::SYSTEM, e));
        }
        if let Some(e) = self.rekey_blocks_restore() {
            return Err(self.refused(actor, client, names::SYSTEM, e));
        }
        let info = self.restore_info(names::SYSTEM, id)?;
        let paths = db::Paths::of(&restore::prepared_dir(&self.dir, names::SYSTEM).join(names::SYSTEM));
        let (merge_diff, mut batch) = self.system_merge(&paths.data).map_err(|m| BackupError::failed(format!("the security of the live system could not be merged into the prepared copy: {}", m)))?;
        // authz-b1 W5, C8: a person who returns without the admin privileges the backup held: one entry each, door `restore`.  The rows
        // go into the prepared copy, so they exist only if the swap happens; the first open of the swapped system writes the entries.
        // a marker row always: the first open after the swap checks that somebody can give privileges (admin.no_holder)
        batch.put(store::ks::ACTION_CONFIRMATIONS, format!("{}#swap", Self::RESTORE_AUDIT_PREFIX).as_bytes(), jx::obj(vec![("marker", Json::Bool(true))]).to_text().as_bytes());
        for d in merge_diff.arr("admin_privileges_dropped").into_iter().flatten() {
            if let (Some(person), Some(list)) = (d.str("person"), d.arr("privileges")) {
                let row = jx::obj(vec![("person", jx::s(person)), ("privileges", Json::Arr(list.to_vec()))]);
                batch.put(store::ks::ACTION_CONFIRMATIONS, format!("{}{}", Self::RESTORE_AUDIT_PREFIX, person).as_bytes(), row.to_text().as_bytes());
            }
        }
        {
            let st = store::SqlStore::open(&paths.data, Some(self.db.key_file().db_key.key())).map_err(|e| BackupError::failed(e.to_string()))?;
            store::Store::batch(&st, batch).map_err(|e| BackupError::failed(e.to_string()))?;
        }
        for ext in ["-wal", "-shm"] {
            let mut s = paths.data.as_os_str().to_owned();
            s.push(ext);
            let _ = std::fs::remove_file(std::path::PathBuf::from(s));
        }
        let lock_root = self.backups_root();
        let req = SwapRequest { data_dir: &self.dir, lock_root: &lock_root, name: names::SYSTEM, restore_id: id, exactly: false, master: &self.master, now_ms: names::ms_now(), live: &self.db, stop_after: None };
        // every sealed backup carries the lock (K14), the base backup after a swap too: made (and the secret with it) before the swap
        let open = self.backup_settings().open;
        let member = self.recovery_member(!open, actor, client).map_err(BackupError::failed)?;
        let carry = self.recovery_carry();
        let (s, newdb) = swap::swap(&req)?;
        let _ = Self::recovery_carry_into(&newdb, &carry);
        let base = db::backup::make::backup_now(&lock_root, &newdb, &self.master, &db::backup::make::Options { open, now_ms: None, recovery: member }).ok().map(|m| m.stamp);
        let _ = (info, actor, client);
        Ok(self.swapped_json(&s, base.as_deref()))
    }

    /// The system database's restore as a difference in security terms (design 3a): the people, grants and tokens that
    /// would return, the settings that would loosen, and how many of the live system's tighter values are kept.
    pub fn system_security_difference(&self, db: &str) -> Result<Json, String> {
        let paths = db::Paths::of(&restore::prepared_dir(&self.dir, db).join(db));
        self.system_merge(&paths.data).map(|(d, _)| d)
    }

    /// The difference, and the batch that makes the prepared system data hold the merged security state.
    fn system_merge(&self, prepared_data: &Path) -> Result<(Json, store::Batch), String> {
        use store::ks;
        let st = store::SqlStore::open(prepared_data, Some(self.db.key_file().db_key.key())).map_err(|e| format!("the prepared copy does not open: {}", e))?;
        let repair = true;
        let mut r_users: BTreeMap<String, crate::User> = BTreeMap::new();
        for (_, v) in read_all(&st, ks::USERS)? {
            let u = parse_user(&v, repair)?;
            r_users.insert(u.name.clone(), u);
        }
        let mut l_users: BTreeMap<String, crate::User> = BTreeMap::new();
        for u in self.users()? {
            l_users.insert(u.name.clone(), u);
        }
        let mut r_tokens: BTreeMap<String, crate::Token> = BTreeMap::new();
        for (_, v) in read_all(&st, ks::TOKENS)? {
            let t = parse_token(&v, repair)?;
            r_tokens.insert(t.id.clone(), t);
        }
        let mut l_tokens: BTreeMap<String, crate::Token> = BTreeMap::new();
        for t in self.tokens()? {
            l_tokens.insert(t.id.clone(), t);
        }
        let mut batch = store::Batch::new();
        // C25 e: a `restore-audit/` row carried in the backup is never believed: it is deleted before this restore writes its own
        let carried_end = store::prefix_end(Self::RESTORE_AUDIT_PREFIX.as_bytes());
        for (k, _) in st.range(ks::ACTION_CONFIRMATIONS, Some(Self::RESTORE_AUDIT_PREFIX.as_bytes()), carried_end.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())? {
            batch.delete(ks::ACTION_CONFIRMATIONS, &k);
        }
        // the named roles (authz-a X14): the live definitions win; a role only in the backup comes back only when no live role has its
        // name; a restore never replaces a live role with another
        let role_end = store::prefix_end(crate::rights::ROLES_PREFIX.as_bytes());
        let r_rows: BTreeMap<Vec<u8>, Vec<u8>> = st.range(ks::ACTION_CONFIRMATIONS, Some(crate::rights::ROLES_PREFIX.as_bytes()), role_end.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())?.into_iter().collect();
        let l_rows: BTreeMap<Vec<u8>, Vec<u8>> = self.all_stored_roles().into_iter().collect();
        let mut merged_roles: BTreeMap<String, crate::rights::Role> = BTreeMap::new();
        let mut role_actions: Vec<(crate::rights::Role, &'static str)> = Vec::new();
        for (k, v) in &l_rows {
            if let Some(r) = crate::rights::Role::from_row(k, v) {
                if r_rows.get(k).is_none_or(|x| x != v) {
                    role_actions.push((r.clone(), "kept_live"));
                }
                merged_roles.insert(r.key(), r);
            }
        }
        for (k, v) in &r_rows {
            batch.delete(ks::ACTION_CONFIRMATIONS, k);
            if l_rows.contains_key(k) {
                continue;
            }
            let Some(r) = crate::rights::Role::from_row(k, v) else { continue };
            if merged_roles.values().any(|m| m.name == r.name) {
                role_actions.push((r, "not_brought_back"));
            } else {
                batch.put(ks::ACTION_CONFIRMATIONS, k, v);
                merged_roles.insert(r.key(), r.clone());
                role_actions.push((r, "brought_back"));
            }
        }
        for (k, v) in &l_rows {
            batch.put(ks::ACTION_CONFIRMATIONS, k, v);
        }
        let lookup_in = |db: &str, name: &str| -> Option<crate::rights::Role> {
            merged_roles.values().find(|r| r.name == name && r.scope == crate::rights::Scope::Db(db.to_string())).or_else(|| merged_roles.values().find(|r| r.name == name && r.scope == crate::rights::Scope::System)).cloned()
        };
        let grant_entry = |name: &str, d: &str, g: &crate::Grant| -> Json {
            let eff = crate::rights::effective_by(g, &|n| lookup_in(d, n));
            let (effective, sources, _) = eff.json(&|_| false, None);
            jx::obj(vec![("user", jx::s(name)), ("db", jx::s(d)), ("role", jx::s(eff.level.name())), ("preset", jx::s(g.preset())), ("effective", effective), ("sources", sources)])
        };
        let mut final_users: BTreeMap<String, crate::User> = BTreeMap::new();
        let (mut people, mut grants, mut tokens, mut set_diff) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut tokens_revoked, mut people_disabled, mut passwords, mut second_factors) = (0u64, 0u64, 0u64, 0u64);
        let mut admin_dropped: Vec<Json> = Vec::new();
        for (name, ru) in &r_users {
            match l_users.get(name) {
                None => {
                    people.push(jx::s(name));
                    for (d, g) in &ru.grants {
                        grants.push(grant_entry(name, d, g));
                    }
                    // authz-b1 W5: a person absent live comes back with NO admin privileges (a restore never gives anyone administration)
                    let mut back = ru.clone();
                    // authz-b2 B2-10: nor db_admin (the puppet-rule record is not on the person: the live ones stay, C24)
                    let stale = !back.db_admin.is_empty();
                    back.db_admin.clear();
                    let had_privileges = !back.admin_privileges.is_empty();
                    if had_privileges {
                        admin_dropped.push(jx::obj(vec![("person", jx::s(name)), ("privileges", jx::arr_s(back.admin_privileges.names()))]));
                        back.admin_privileges = crate::AdminSet::NONE;
                        back.admin = false;
                        back.admin_hash = None;
                    }
                    if had_privileges || stale {
                        batch.put(ks::USERS, name.as_bytes(), back.to_json().to_text().as_bytes());
                    }
                    final_users.insert(name.clone(), back);
                }
                Some(lu) => {
                    passwords += 1;
                    if lu.totp.is_some() {
                        second_factors += 1;
                    }
                    if lu.state != crate::State::Active && ru.state == crate::State::Active {
                        people_disabled += 1;
                    }
                    let mut merged = lu.clone();
                    for (d, g) in &ru.grants {
                        if !lu.grants.contains_key(d) {
                            grants.push(grant_entry(name, d, g));
                            merged.grants.insert(d.clone(), g.clone());
                        }
                    }
                    batch.put(ks::USERS, name.as_bytes(), merged.to_json().to_text().as_bytes());
                    final_users.insert(name.clone(), merged);
                }
            }
        }
        for (name, lu) in &l_users {
            if !r_users.contains_key(name) {
                batch.put(ks::USERS, name.as_bytes(), lu.to_json().to_text().as_bytes());
                final_users.insert(name.clone(), lu.clone());
            }
        }
        // the roles that differ, each with what the restore did and the people reached (their effective difference, live against merged)
        let roles_diff: Vec<Json> = role_actions
            .iter()
            .map(|(r, action)| {
                let mut reached = Vec::new();
                for (pname, fu) in &final_users {
                    for (d, g) in &fu.grants {
                        let held = g.held_roles().iter().any(|x| *x == r.name) && (r.scope == crate::rights::Scope::System || r.scope == crate::rights::Scope::Db(d.clone()));
                        if !held {
                            continue;
                        }
                        let before = l_users.get(pname).and_then(|lu| lu.grants.get(d)).map(|lg| self.grant_effective(lg, d));
                        let after = crate::rights::effective_by(g, &|n| lookup_in(d, n));
                        let df = crate::rights::diff(before.as_ref(), Some(&after), &|_| false);
                        reached.push(jx::obj(vec![("person", jx::s(pname)), ("db", jx::s(d)), ("gained", df.gained_json()), ("lost", df.lost_json())]));
                    }
                }
                jx::obj(vec![("role", jx::s(&r.name)), ("scope", jx::s(r.scope.text())), ("action", jx::s(action)), ("reached", Json::Arr(reached))])
            })
            .collect();
        for (id, rt) in &r_tokens {
            match l_tokens.get(id) {
                None if !rt.revoked => tokens.push(jx::s(id)),
                Some(lt) if lt.revoked && !rt.revoked => tokens_revoked += 1,
                _ => {}
            }
        }
        for (id, lt) in &l_tokens {
            batch.put(ks::TOKENS, id.as_bytes(), lt.to_json().to_text().as_bytes());
        }
        // settings: the restored record, except that a value that would loosen stays the live one
        let r_set = match st.get(ks::SYS_SETTINGS, settings::KEY).map_err(|e| e.to_string())? {
            None => Overrides::new(),
            Some(v) => Overrides::decode(Scope::System, &v)?,
        };
        let l_set = self.system_overrides()?;
        let mut merged = r_set.clone();
        // R9: the LIVE profile always wins; the comparison is on effective values in the live column
        let live_profile = self.db.store().get(ks::SYS_SETTINGS, settings::PROFILE_KEY).map_err(|e| e.to_string())?;
        let restored_profile = st.get(ks::SYS_SETTINGS, settings::PROFILE_KEY).map_err(|e| e.to_string())?;
        let col = settings::ProfileState::decode(live_profile.as_deref()).column();
        for def in settings::defs(Scope::System) {
            if def.is_by_profile() {
                let (le, re) = (settings::effective(def, l_set.stored(def), col), settings::effective(def, r_set.stored(def), col));
                if le.value != re.value && def.direction(&le.value, &re.value) == settings::Direction::Looser {
                    set_diff.push(jx::obj(vec![("name", jx::s(def.name)), ("live", jx::s(&le.value.to_text())), ("restored", jx::s(&re.value.to_text()))]));
                    // P1D-4: the live STORED state is copied (its explicit value, or none), never the effective value, which would pin it
                    match l_set.stored(def) {
                        Some(v) => merged.set(def, v),
                        None => {
                            merged.remove(def.name);
                        }
                    }
                }
                continue;
            }
            let (lv, rv) = (l_set.value(def), r_set.value(def));
            if lv != rv && def.direction(&lv, &rv) == settings::Direction::Looser {
                set_diff.push(jx::obj(vec![("name", jx::s(def.name)), ("live", jx::s(&lv.to_text())), ("restored", jx::s(&rv.to_text()))]));
                merged.set(def, lv);
            }
        }
        if merged.is_empty() {
            batch.delete(ks::SYS_SETTINGS, settings::KEY);
        } else {
            batch.put(ks::SYS_SETTINGS, settings::KEY, &merged.encode(Scope::System));
        }
        // the profile record: the restored copy's is replaced by the live one (or deleted when the live has none)
        match &live_profile {
            Some(v) => batch.put(ks::SYS_SETTINGS, settings::PROFILE_KEY, v),
            None => batch.delete(ks::SYS_SETTINGS, settings::PROFILE_KEY),
        };
        let profile_note = {
            let (l, r) = (settings::ProfileState::decode(live_profile.as_deref()), settings::ProfileState::decode(restored_profile.as_deref()));
            if l.name() != r.name() {
                Some(format!("the backup was made under {}; the system stays {}", r.name(), l.name()))
            } else {
                None
            }
        };
        // the rotation records: the live ones are newer and win - a rotation's history never goes back with a restore (section 12 item 4)
        for prefix in [crate::rotation::PREFIX, crate::rekey::PREFIX, "after_theft/", crate::system::ACTED_PREFIX] {
            let end = store::prefix_end(prefix.as_bytes());
            for (key, _) in st.range(ks::ACTION_CONFIRMATIONS, Some(prefix.as_bytes()), end.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())? {
                batch.delete(ks::ACTION_CONFIRMATIONS, &key);
            }
            for (key, v) in self.db.store().range(ks::ACTION_CONFIRMATIONS, Some(prefix.as_bytes()), end.as_deref(), store::Direction::Forward, None).map_err(|e| e.to_string())? {
                batch.put(ks::ACTION_CONFIRMATIONS, &key, &v);
            }
        }
        // lock-outs and second-factor replay steps keep their live values
        for k in [ks::SIGNIN_STATE, ks::ELEVATE_STATE, ks::TOTP_STEPS] {
            for (key, _) in read_all(&st, k)? {
                batch.delete(k, &key);
            }
            for (key, v) in self.db.store().range(k, None, None, store::Direction::Forward, None).map_err(|e| e.to_string())? {
                batch.put(k, &key, &v);
            }
        }
        let mut diff_items = vec![
            ("people", Json::Arr(people)),
            ("grants", Json::Arr(grants)),
            ("tokens", Json::Arr(tokens)),
            ("roles", Json::Arr(roles_diff)),
            ("settings", Json::Arr(set_diff)),
            (
                "kept_live",
                jx::obj(vec![("tokens_revoked", jx::n(tokens_revoked)), ("people_disabled", jx::n(people_disabled)), ("passwords", jx::n(passwords)), ("second_factors", jx::n(second_factors))]),
            ),
        ];
        if let Some(n) = &profile_note {
            diff_items.push(("profile", jx::s(n)));
        }
        // authz-b1 W5: the people who return without the admin privileges the backup held, and whether anyone can give them back
        if !admin_dropped.is_empty() {
            diff_items.push(("admin_privileges_dropped", Json::Arr(admin_dropped)));
        }
        let diff = jx::obj(diff_items);
        Ok((diff, batch))
    }

    /// The prepared copies past 24 hours are removed (each is one audit entry); and the swaps an open found interrupted
    /// are put in the audit.  Run at a start and about every ten seconds by the server's backup thread.
    pub fn restore_tidy(&self, actor: &str, client: &str) {
        for (db, id) in restore::tidy(&self.dir, &self.backups_root(), names::ms_now()) {
            self.audit_backup(actor, client, true, &db, "backup.restore_expired", format!("the prepared copy {} of {} expired and was removed", id, db), |n| n.s("restore_id", &id));
        }
        self.audit_recovered_swaps(actor, client);
    }

    /// The swaps found interrupted when a database was opened, and finished or undone then: one entry each.
    pub fn audit_recovered_swaps(&self, actor: &str, client: &str) {
        for r in swap::take_recovered() {
            let code = if r.outcome == "finished" { "backup.restore_swap_finished" } else { "backup.restore_swap_undone" };
            let text = format!("the swap of {} (restore {}) was found interrupted at a start and was {}", r.db, r.restore_id, r.outcome);
            self.audit_backup(actor, client, true, &r.db, code, text, |n| n.s("restore_id", &r.restore_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_with_an_offset_is_an_instant_and_nonsense_is_not_a_time() {
        let z = Zone::UTC;
        assert_eq!(parse_time("2026-11-26T03:30:00Z", &z), TimeParse::Instant(names::ms_of_iso("2026-11-26T03:30:00Z").unwrap()));
        assert_eq!(parse_time("2026-11-26T04:30:00+01:00", &z), parse_time("2026-11-26T03:30:00Z", &z));
        for bad in ["next tuesday", "", "2026-13-45 99:99", "2026-11-26", "26-11-26 03:30", "2026-11-26 3:30"] {
            assert_eq!(parse_time(bad, &z), TimeParse::Bad, "{}", bad);
        }
    }

    /// Section 12 item 4: the system swap's merge puts the live `rotation/` records into the prepared copy (the live ones win).
    #[test]
    fn the_system_swaps_merge_carries_the_live_rotation_records_into_the_prepared_copy() {
        let dir = std::env::temp_dir().join(format!("wmv-rcarry-{}", std::process::id()));
        let _ = db::backup::make::remove_tree(&dir);
        let m1 = crypto::SecretKey::generate();
        let sys = System::create(&dir, &m1, crate::Config { moderate_hash: false, ..crate::Config::default() }).unwrap();
        let made = sys.backup_one("system", "t", "local").unwrap();
        let r = RestoreRequest { db: "system", target: TargetText::Backup(made.stamp.clone()), as_name: None, from: None };
        sys.restore_prepare(&r, "t", "local").unwrap();
        let prepared = db::Paths::of(&restore::prepared_dir(&dir, names::SYSTEM).join(names::SYSTEM));
        let has_record = |st: &store::SqlStore| st.get(store::ks::ACTION_CONFIRMATIONS, b"rotation/2").unwrap().is_some();
        {
            let st = store::SqlStore::open(&prepared.data, Some(sys.db.key_file().db_key.key())).unwrap();
            assert!(!has_record(&st), "the prepared copy was made before the rotation began");
        }
        let new = crypto::SecretKey::generate();
        sys.rotation_begin("routine", 2, &crate::rotation::id_text(&new), None, "t", "local").unwrap();
        let (_, batch) = sys.system_merge(&prepared.data).unwrap();
        let st = store::SqlStore::open(&prepared.data, Some(sys.db.key_file().db_key.key())).unwrap();
        store::Store::batch(&st, batch).unwrap();
        assert!(has_record(&st), "the live record is in the prepared copy after the merge");
        drop(st);
        // and no system restore or swap while the rotation is active
        let busy = |e: RestoreError| matches!(e, RestoreError::Backup(b) if b.kind == Kind::Busy);
        assert!(busy(sys.restore_prepare(&r, "t", "local").unwrap_err()));
        assert!(busy(sys.restore_swap_system("anything", "t", "local").unwrap_err()));
        drop(sys);
        let _ = db::backup::make::remove_tree(&dir);
    }

    #[test]
    fn a_local_time_is_read_in_the_zone_and_a_repeated_or_missing_one_is_refused() {
        let utc = Zone::UTC;
        let want = names::ms_of_iso("2026-11-26T03:30:00Z").unwrap();
        for t in ["2026-11-26 03:30", "2026-11-26 03:30:00", "2026-11-26T03:30", "2026-11-26T03:30:00"] {
            assert_eq!(parse_time(t, &utc), TimeParse::Instant(want), "{}", t);
        }
        let plus = Zone::parse("+02:00").unwrap();
        assert_eq!(parse_time("2026-11-26 05:30", &plus), TimeParse::Instant(want));
        // a zone with a clock change: the hour that repeats and the hour that does not happen
        if let Some(z) = Zone::parse("Europe/Zurich") {
            assert_eq!(parse_time("2026-10-25 02:30", &z), TimeParse::Ambiguous);
            assert_eq!(parse_time("2026-03-29 02:30", &z), TimeParse::Missing);
            assert!(matches!(parse_time("2026-10-25 02:30+02:00", &z), TimeParse::Bad | TimeParse::Instant(_)));
            assert!(matches!(parse_time("2026-10-25T02:30:00+02:00", &z), TimeParse::Instant(_)));
        }
    }
}
