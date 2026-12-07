// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The fixed keyspaces: ONE numbering, 1 to 39, for every database including the system database
//! (no number has two meanings anywhere), and ONE record kind in each (`storage-step.md` 2 and 9,
//! `catalog-rework.md` "one kind of thing per file").  Files and their indexes start at
//! `FIRST_USER` (40) and above; the allocator in `catalog` never gives a number below it and
//! never reuses one.  (The spec's 1 to 31 grew to 1 to 39 when the settings and state stage (S5)
//! gave the settings, the catalog's and the journal's own state and the lock-out and second-factor
//! state a keyspace each.)
//!
//! The table `ALL` is the single list of them: the number, the name, the one kind of record, the
//! crates whose source may name it (the owner), and `accepts`, the shape of a key and value of
//! that kind.  `check_batch` applies `accepts` to every put of a commit (`journal` calls it before
//! anything is written), so a record of another kind written into a fixed keyspace is refused
//! where it is written, not found later; the keyspace-rule test (`cli/tests/keyspace_rule.rs`)
//! checks the table, the owners in the source, and that a planted mixed use is refused.  No
//! keyspace holds more than one kind: the one that did in the earlier stages (`SETTINGS`) is
//! gone.  The audit journal's two keyspaces live in its own file (`journal/src/audit.rs`) and are
//! outside this table.

use crate::{Batch, Keyspace, Op};

/// `FILES`: one `file/1` record per file; the key is the file's name.
pub const FILES: Keyspace = 1;
/// `SEQUENCES`: an 8-byte counter; the key is the sequence name.
pub const SEQUENCES: Keyspace = 2;
/// `USERS` (system database): one user record; the key is the user name.
pub const USERS: Keyspace = 3;
/// `SYS_SETTINGS` (system database): the ONE settings record of the system, the values that differ
/// from the delivered ones (`settings` crate); the key is `settings`.
pub const SYS_SETTINGS: Keyspace = 4;
/// `TOKENS` (system database): one API token; the key is its id.
pub const TOKENS: Keyspace = 5;
/// `ACTION_CONFIRMATIONS` (system database): one agent approval; the key is its id.
pub const ACTION_CONFIRMATIONS: Keyspace = 6;
/// `PROGRAMS`: the source of one program of one deployed version.
pub const PROGRAMS: Keyspace = 7;
/// `PROJECT_FILES`: one form, app or query file of one deployed version.
pub const PROJECT_FILES: Keyspace = 8;
/// `DEPLOYMENT`: the one record that says which version is live and which is the latest.
pub const DEPLOYMENT: Keyspace = 9;
/// `DEPLOY_VERSIONS`: what is known of one deployed version (its programs, digest, who and when).
pub const DEPLOY_VERSIONS: Keyspace = 10;
/// `DEPLOY_FROZEN`: the forms of one version as they were resolved when it was deployed.
pub const DEPLOY_FROZEN: Keyspace = 11;
/// `TRUST`: one program's approval (definer rights or `os` access), by its source digest.
pub const TRUST: Keyspace = 12;
/// `JOBS`: one job.
pub const JOBS: Keyspace = 13;
/// `JOB_POLICIES`: the failure rules of one job.
pub const JOB_POLICIES: Keyspace = 14;
/// `JOB_RUNS`: one run of a job.
pub const JOB_RUNS: Keyspace = 15;
/// `LIST_HEADERS`: the header of one saved select list.
pub const LIST_HEADERS: Keyspace = 16;
/// `LIST_CHUNKS`: one chunk of the ids of a saved select list.
pub const LIST_CHUNKS: Keyspace = 17;
/// `BULK_UNDO`: the sealed rows one bulk change replaced.
pub const BULK_UNDO: Keyspace = 18;
/// `BULK_UNDO_META`: what one bulk change did and when its undo expires.
pub const BULK_UNDO_META: Keyspace = 19;
/// `BULK_PLAN_ROWS`: the sealed rows of one pending bulk plan.
pub const BULK_PLAN_ROWS: Keyspace = 20;
/// `BULK_PLAN_ROWS_EXPIRY`: when the rows of one pending bulk plan expire.
pub const BULK_PLAN_ROWS_EXPIRY: Keyspace = 21;
/// `BULK_PLANS_USED`: one bulk plan that was run (a plan runs once).
pub const BULK_PLANS_USED: Keyspace = 22;
/// `APP_AUDIENCES`: one app's audience.
pub const APP_AUDIENCES: Keyspace = 23;
/// `APP_VIEWS`: one saved table view or layout of an app.
pub const APP_VIEWS: Keyspace = 24;
/// `DB_ID`: the database's id (the one write-once record `db_id`, 32 hex digits, random at creation
/// and kept by a move): every key of the database derives from it (`db::field_key_v2`, `db::purpose_key`).
pub const DB_ID: Keyspace = 25;
/// `AI_PROVIDERS` (system database): one AI provider.
pub const AI_PROVIDERS: Keyspace = 26;
/// `AI_STANDING` (system database): one standing text of the AI helper.
pub const AI_STANDING: Keyspace = 27;
/// `AI_USAGE` (system database): the tokens one person used today.
pub const AI_USAGE: Keyspace = 28;
/// `QUARANTINE`: a value the move could not carry (a JSON record that says what and why): the
/// key is the old keyspace (4 bytes) and the old key.
pub const QUARANTINE: Keyspace = 29;
/// `MOVE_RECORD`: the write-once record of the move from storage format 1 (key `move`): what the
/// read-only opener of the audit's format-1 bodies needs.
pub const MOVE_RECORD: Keyspace = 30;
/// `DB_SETTINGS`: the ONE settings record of a database, kept IN that database (so the switches
/// travel with it in a backup and vanish with it); the key is `settings`.
pub const DB_SETTINGS: Keyspace = 31;
/// `CATALOG_STATE`: the catalog's own counters (the count of changes, the text index format); the key is `state`.  Also the same-key
/// sets (round C-SK), one record each, key `same-key/SET`.
pub const CATALOG_STATE: Keyspace = 32;
/// `JOURNAL_STATE`: the position in the transaction archive the data file has applied (8 bytes); the key is `state`.
pub const JOURNAL_STATE: Keyspace = 33;
/// `SIGNIN_STATE` (system database): one person's failed sign-ins in a row and when the lock-out
/// ends; the key is the user name.  Not on the user's record: it changes on every sign-in.
pub const SIGNIN_STATE: Keyspace = 34;
/// `ELEVATE_STATE` (system database): the same for entering admin mode.
pub const ELEVATE_STATE: Keyspace = 35;
/// `TOTP_STEPS` (system database): the last second-factor step accepted for one person and purpose,
/// so a code cannot be used twice; the key is `purpose/user` (`signin/ann`, `elev/ann`).
pub const TOTP_STEPS: Keyspace = 36;
/// `SETTINGS_HOLDING` (system database): the old switches of a database that has not moved yet,
/// kept by the move of the system database until that database reports storage format 2; the key
/// is the database's name.
pub const SETTINGS_HOLDING: Keyspace = 37;
/// `IDEMPOTENCY` (system database): one kept answer of a request that carried an `Idempotency-Key`
/// (key `idem/<hash of the credential and the key>`).  Storage format 3 gave it a keyspace of its own;
/// before, it lived in `ACTION_CONFIRMATIONS`.
pub const IDEMPOTENCY: Keyspace = 38;
/// `OPERATIONS` (system database): one finished or running operation (key `ops/<id>`).  Storage format 3
/// gave it a keyspace of its own; before, it lived in `ACTION_CONFIRMATIONS`.
pub const OPERATIONS: Keyspace = 39;
/// The first keyspace a file or an index may have.
pub const FIRST_USER: Keyspace = limits::FIRST_FILE_NUMBER;
/// The `file` an audit entry carries when it is about the project of a database, not about a file
/// (deployments, promotions, approvals, jobs, audiences, saved views, bulk changes): the number
/// the programs' keyspace has had since format 1, so entries made before the move still match.
/// It is a label of an entry, not a keyspace that is written.
pub const AUDIT_PROJECT: Keyspace = PROGRAMS;

/// Which databases hold a fixed keyspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Every,
    /// The system database only.
    System,
}

/// One fixed keyspace.
pub struct Info {
    pub ks: Keyspace,
    pub name: &'static str,
    /// The one kind of record it holds.
    pub kind: &'static str,
    pub scope: Scope,
    /// The crates whose non-test source may name it.
    pub owners: &'static [&'static str],
    /// True when a put of this key and value is of the kind this keyspace holds.
    pub accepts: fn(&[u8], &[u8]) -> bool,
}

fn json_record(k: &[u8], v: &[u8]) -> bool {
    !k.is_empty() && v.first() == Some(&b'{')
}

fn file_record(k: &[u8], v: &[u8]) -> bool {
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    !k.is_empty() && v.starts_with(b"{\"tfmd\":\"file/1\"")
}

fn counter(k: &[u8], v: &[u8]) -> bool {
    !k.is_empty() && v.len() == 8
}

fn sys_settings(k: &[u8], v: &[u8]) -> bool {
    // the settings record, or the profile record (names table P1 R1: two keys, as CATALOG_STATE has)
    settings::is_record(settings::Scope::System, k, v) || settings::is_profile_record(k, v)
}

fn db_settings(k: &[u8], v: &[u8]) -> bool {
    settings::is_record(settings::Scope::Database, k, v)
}

fn catalog_state(k: &[u8], v: &[u8]) -> bool {
    // the counters' record, or a same-key set (`catalog::samekey`: key `same-key/SET`)
    (k == settings::state::CATALOG_KEY && v.starts_with(settings::state::catalog_prefix().as_bytes())) || (k.starts_with(b"same-key/") && v.starts_with(b"{\"kind\":\"same-key/1\""))
}

fn journal_state(k: &[u8], v: &[u8]) -> bool {
    k == b"state" && v.len() == 8
}

fn signin_state(k: &[u8], v: &[u8]) -> bool {
    !k.is_empty() && v.starts_with(settings::state::lock_prefix(settings::state::LockKind::Signin).as_bytes())
}

fn elevate_state(k: &[u8], v: &[u8]) -> bool {
    !k.is_empty() && v.starts_with(settings::state::lock_prefix(settings::state::LockKind::Elevate).as_bytes())
}

fn totp_steps(k: &[u8], v: &[u8]) -> bool {
    settings::state::is_totp_key(k) && v.starts_with(settings::state::totp_prefix().as_bytes())
}

fn settings_holding(k: &[u8], v: &[u8]) -> bool {
    !k.is_empty() && v.starts_with(settings::legacy::held_prefix().as_bytes())
}

/// The key prefixes of the two kinds that lived in `ACTION_CONFIRMATIONS` before storage format 3 and
/// have a keyspace of their own now.
pub const IDEMPOTENCY_PREFIX: &[u8] = b"idem/";
pub const OPERATIONS_PREFIX: &[u8] = b"ops/";

/// An approval, a client, an authorization, a code ...: a JSON record whose key is none of the two kinds
/// that have keyspaces of their own.
fn action_confirmation(k: &[u8], v: &[u8]) -> bool {
    json_record(k, v) && !k.starts_with(IDEMPOTENCY_PREFIX) && !k.starts_with(OPERATIONS_PREFIX)
}

fn idempotency(k: &[u8], v: &[u8]) -> bool {
    k.starts_with(IDEMPOTENCY_PREFIX) && k.len() > IDEMPOTENCY_PREFIX.len() && v.first() == Some(&b'{')
}

fn operation(k: &[u8], v: &[u8]) -> bool {
    k.starts_with(OPERATIONS_PREFIX) && k.len() > OPERATIONS_PREFIX.len() && v.first() == Some(&b'{')
}

/// `v/<8 digits>/<tail>...` : the rest after the version, when the key is of that shape.
fn after_version(k: &[u8]) -> Option<&[u8]> {
    let rest = k.strip_prefix(b"v/")?;
    if rest.len() < 9 || !rest[..8].iter().all(u8::is_ascii_digit) || rest[8] != b'/' {
        return None;
    }
    Some(&rest[9..])
}

fn program(k: &[u8], v: &[u8]) -> bool {
    let _ = v;
    // `src/<name>` is the layout before candidates, which a registry still moves up when it opens one.
    after_version(k).is_some_and(|r| r.starts_with(b"src/") && r.len() > 4) || (k.starts_with(b"src/") && k.len() > 4)
}

fn project_file(k: &[u8], _: &[u8]) -> bool {
    after_version(k).is_some_and(|r| r.starts_with(b"file/") && r.len() > 5)
}

fn deployment(k: &[u8], v: &[u8]) -> bool {
    k == b"meta" && v.first() == Some(&b'{')
}

fn version_info(k: &[u8], v: &[u8]) -> bool {
    after_version(k) == Some(b"meta") && v.first() == Some(&b'{')
}

fn frozen(k: &[u8], _: &[u8]) -> bool {
    after_version(k) == Some(b"frozen")
}

fn prefixed(k: &[u8], p: &[u8]) -> bool {
    k.starts_with(p) && k.len() > p.len()
}

fn trust(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"appr/") && v.first() == Some(&b'{')
}

fn job(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"job/") && v.first() == Some(&b'{')
}

fn job_policy(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"policy/") && v.first() == Some(&b'{')
}

fn job_run(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"run/") && v.first() == Some(&b'{')
}

/// `owner NUL name`
fn list_header(k: &[u8], v: &[u8]) -> bool {
    v.first() == Some(&b'{') && k.iter().filter(|b| **b == 0).count() == 1 && k.last() != Some(&0)
}

/// `owner NUL name NUL chunk-number (4 bytes)`
fn list_chunk(k: &[u8], _: &[u8]) -> bool {
    k.len() > 5 && k[k.len() - 5] == 0 && k.iter().filter(|b| **b == 0).count() >= 2
}

fn bulk_undo(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"bulk/")
}

fn bulk_undo_meta(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"bulkmeta/") && v.first() == Some(&b'{')
}

fn bulk_plan_rows(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"bulkrows/")
}

fn bulk_plan_rows_expiry(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"bulkrowsexp/")
}

fn bulk_plan_used(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"bulkplan/")
}

fn audience(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"aud/") && v.first() == Some(&b'{')
}

fn app_view(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"tbl\x01")
}

fn db_id(k: &[u8], v: &[u8]) -> bool {
    k == b"db_id" && v.len() == 32 && v.iter().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn ai_provider(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"provider.") && v.first() == Some(&b'{')
}

fn ai_standing(k: &[u8], _: &[u8]) -> bool {
    prefixed(k, b"standing.")
}

fn ai_usage(k: &[u8], v: &[u8]) -> bool {
    prefixed(k, b"usage.") && v.first() == Some(&b'{')
}

fn quarantined(k: &[u8], v: &[u8]) -> bool {
    k.len() >= 4 && v.starts_with(b"{\"kind\":\"")
}

fn move_record(k: &[u8], v: &[u8]) -> bool {
    k == b"move" && v.starts_with(b"{\"kind\":\"move/1\"")
}

const fn info(ks: Keyspace, name: &'static str, kind: &'static str, scope: Scope, owners: &'static [&'static str], accepts: fn(&[u8], &[u8]) -> bool) -> Info {
    Info { ks, name, kind, scope, owners, accepts }
}

/// Every fixed keyspace, by number.
pub const ALL: &[Info] = &[
    // `conv` writes the file record of an import and the counter of its next sequential id.
    info(FILES, "FILES", "file/1: one file's description (fields, groups, computed fields, indexes)", Scope::Every, &["catalog", "conv"], file_record),
    // `db` raises the counters of a restored database to the live values when it finishes a swap (backup stage 3).
    info(SEQUENCES, "SEQUENCES", "an 8-byte counter", Scope::Every, &["txn", "conv", "db"], counter),
    info(USERS, "USERS", "one user", Scope::System, &["auth"], json_record),
    info(SYS_SETTINGS, "SYS_SETTINGS", "the one settings record of the system (settings/1)", Scope::System, &["auth"], sys_settings),
    info(TOKENS, "TOKENS", "one API token", Scope::System, &["auth"], json_record),
    // `db` keeps a database's rotation state here (`rotstate/`, key-rotation-names.md section 9: every fixed keyspace is taken)
    info(ACTION_CONFIRMATIONS, "ACTION_CONFIRMATIONS", "one agent approval (and the sign-in records of OAuth)", Scope::System, &["api", "auth", "db"], action_confirmation),
    info(PROGRAMS, "PROGRAMS", "the source of one program of one version", Scope::Every, &["programs"], program),
    info(PROJECT_FILES, "PROJECT_FILES", "one form, app or query file of one version", Scope::Every, &["programs"], project_file),
    info(DEPLOYMENT, "DEPLOYMENT", "which version is live and which is the latest", Scope::Every, &["programs"], deployment),
    info(DEPLOY_VERSIONS, "DEPLOY_VERSIONS", "what is known of one deployed version", Scope::Every, &["programs"], version_info),
    info(DEPLOY_FROZEN, "DEPLOY_FROZEN", "the forms of one version as they were resolved at deploy time", Scope::Every, &["programs"], frozen),
    info(TRUST, "TRUST", "one program's approval", Scope::Every, &["programs"], trust),
    info(JOBS, "JOBS", "one job", Scope::Every, &["programs"], job),
    info(JOB_POLICIES, "JOB_POLICIES", "the failure rules of one job", Scope::Every, &["programs"], job_policy),
    info(JOB_RUNS, "JOB_RUNS", "one run of a job", Scope::Every, &["programs"], job_run),
    info(LIST_HEADERS, "LIST_HEADERS", "the header of one saved select list", Scope::Every, &["query"], list_header),
    info(LIST_CHUNKS, "LIST_CHUNKS", "one chunk of the ids of a saved select list", Scope::Every, &["query"], list_chunk),
    // (`db` expires these at a rekey's root switch: their rows are sealed under the old root)
    info(BULK_UNDO, "BULK_UNDO", "the sealed rows one bulk change replaced", Scope::Every, &["api", "db"], bulk_undo),
    info(BULK_UNDO_META, "BULK_UNDO_META", "what one bulk change did and when its undo expires", Scope::Every, &["api", "db"], bulk_undo_meta),
    info(BULK_PLAN_ROWS, "BULK_PLAN_ROWS", "the sealed rows of one pending bulk plan", Scope::Every, &["api", "db"], bulk_plan_rows),
    info(BULK_PLAN_ROWS_EXPIRY, "BULK_PLAN_ROWS_EXPIRY", "when the rows of one pending bulk plan expire", Scope::Every, &["api", "db"], bulk_plan_rows_expiry),
    info(BULK_PLANS_USED, "BULK_PLANS_USED", "one bulk plan that was run", Scope::Every, &["api"], bulk_plan_used),
    info(APP_AUDIENCES, "APP_AUDIENCES", "one app's audience", Scope::Every, &["api"], audience),
    info(APP_VIEWS, "APP_VIEWS", "one saved table view or layout of an app", Scope::Every, &["api"], app_view),
    info(DB_ID, "DB_ID", "the database's id (write-once)", Scope::Every, &["db"], db_id),
    info(AI_PROVIDERS, "AI_PROVIDERS", "one AI provider", Scope::System, &["auth"], ai_provider),
    info(AI_STANDING, "AI_STANDING", "one standing text of the AI helper", Scope::System, &["auth"], ai_standing),
    info(AI_USAGE, "AI_USAGE", "the tokens one person used today", Scope::System, &["auth"], ai_usage),
    info(QUARANTINE, "QUARANTINE", "a value the move could not carry", Scope::Every, &["db"], quarantined),
    info(MOVE_RECORD, "MOVE_RECORD", "the write-once record of the move from storage format 1", Scope::Every, &["db"], move_record),
    // `db` writes it when a swap finishes: a restored database starts quiet (the AI, API and helper off, jobs paused).
    info(DB_SETTINGS, "DB_SETTINGS", "the one settings record of a database (settings/1)", Scope::Every, &["auth", "catalog", "db"], db_settings),
    info(CATALOG_STATE, "CATALOG_STATE", "the catalog's own counters (catalog-state/1)", Scope::Every, &["catalog"], catalog_state),
    info(JOURNAL_STATE, "JOURNAL_STATE", "the archive position the data file has applied (8 bytes)", Scope::Every, &["journal", "db"], journal_state),
    info(SIGNIN_STATE, "SIGNIN_STATE", "one person's failed sign-ins and lock-out", Scope::System, &["auth"], signin_state),
    info(ELEVATE_STATE, "ELEVATE_STATE", "one person's failed elevations and lock", Scope::System, &["auth"], elevate_state),
    info(TOTP_STEPS, "TOTP_STEPS", "the last second-factor step accepted for one person and purpose", Scope::System, &["auth"], totp_steps),
    info(SETTINGS_HOLDING, "SETTINGS_HOLDING", "the old switches of a database that has not moved yet", Scope::System, &["auth", "db"], settings_holding),
    info(IDEMPOTENCY, "IDEMPOTENCY", "one kept answer of a request with an Idempotency-Key", Scope::System, &["api", "db"], idempotency),
    info(OPERATIONS, "OPERATIONS", "one operation (running or finished)", Scope::System, &["api", "db"], operation),
];

/// The fixed keyspace `ks`, when it is one.
pub fn info_of(ks: Keyspace) -> Option<&'static Info> {
    ALL.iter().find(|i| i.ks == ks)
}

/// `Err(why)` when a put of `key` and `value` into `ks` is not a record of the kind that keyspace
/// holds.  A keyspace from `FIRST_USER` up (a file or an index) is not checked here; a number
/// below it that is not in `ALL` is refused.
pub fn check_put(ks: Keyspace, key: &[u8], value: &[u8]) -> Result<(), String> {
    if ks >= FIRST_USER {
        return Ok(());
    }
    match info_of(ks) {
        None => Err(format!("keyspace {} is not assigned: the numbers below {} are the fixed keyspaces (store::ks)", ks, FIRST_USER)),
        Some(i) if (i.accepts)(key, value) => Ok(()),
        Some(i) => Err(format!(
            "the key {:?} is not a record of the kind keyspace {} ({}) holds ({}): one kind of record in each keyspace",
            String::from_utf8_lossy(&key[..key.len().min(40)]),
            i.ks,
            i.name,
            i.kind
        )),
    }
}

/// Applies `check_put` to every put of the batch.
pub fn check_batch(batch: &Batch) -> Result<(), String> {
    for op in &batch.ops {
        match op {
            Op::Put { ks, key, value } => check_put(*ks, key, value)?,
            // the database's id and the move's record are written once and never removed
            Op::Delete { ks, .. } if *ks == DB_ID || *ks == MOVE_RECORD => {
                return Err(format!("keyspace {} ({}) holds a write-once record, which is never deleted", ks, info_of(*ks).map_or("?", |i| i.name)));
            }
            Op::Delete { .. } => {}
        }
    }
    Ok(())
}
