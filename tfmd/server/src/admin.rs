// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The command-line subcommands: `wmv serve`, `wmv user ...`, `wmv token ...`, `wmv db create`.
//! They work on the data directory (`--data-dir`, default `/var/lib/wmv`) with the master key
//! from `--key-file`, `WMV_MASTER_KEY_FILE`, or - when systemd started the process with the
//! credential `wmv.master` (the installed unit's `ImportCredential=`) - the file of that
//! name in `$CREDENTIALS_DIRECTORY`, as `conv` does for the first two.

use crate::{ServerConfig, DEFAULT_DATA_DIR, DEFAULT_SOCKET};
use auth::{Grant, Level, Rights, System};
use crypto::SecretKey;
use db::master::{self, Source};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Who audit entries name for what the command line does; "local administration, uid N" when the
/// running server carries the command out for a client.
pub fn actor() -> String {
    oslayer::capture::actor("wmv (command line)")
}

const SERVE_USAGE: &str = "Usage:
  wmv serve [--data-dir DIR] [--key-file FILE] [--socket PATH] [--socket-group GROUP] [--port N] [--no-socket] [--admin-socket PATH] [--i18n-dir DIR]
Serves the API on a Unix socket (default /run/wmv/wmv.sock, mode 0660) and, with --port, on 127.0.0.1.
The administration socket (default admin.sock beside the main socket, mode 0600) takes the command-line
tools: while the server runs, `wmv user`, `token`, `db`, `catalog`, `query`, `lists`, `audit`, `dump`,
`deploy`, `trust` and `job` run inside it for root and the wmv user.
--i18n-dir names a directory of interface catalogs (`<lang>.json`) the studio offers besides English.";

const USER_USAGE: &str = "Usage:
  wmv user add NAME [--admin] [--display TEXT] (--generate-password | --password-file FILE | --password-stdin) [--must-change]
  wmv user add NAME --service --owner PERSON [--display TEXT]   (a service user: no password, never signs in, tokens only)
  wmv user owner NAME PERSON   (hands a service user to another person; unlock it afterwards if it was disabled)
  wmv user passwd NAME (--generate-password | --password-file FILE | --password-stdin) [--must-change]
  wmv user lock NAME | unlock NAME | totp NAME | list
  (unlock also clears a sign-in lock-out and an admin-mode (elevation) lock)
  wmv user remove NAME     (deactivates: deletes password, second factor, grants and tokens; the record stays for the audit trail)
  wmv user role NAME admin|none   (the admin role: system-wide rights, used only in admin mode; `none` also forgets the admin password)
  wmv user role NAME developer|user --db DB   (the role in one database; keeps the files, encrypted fields and os of an existing grant)
  wmv user admin NAME (--privileges a,b,c | --all | --none)   (the admin privileges of a person: admin_grants_admin, agents_admin,
        audit_read, backup_make, backup_restore, breakglass, db_create_drop, grants_admin, keys_admin, settings_admin, trust_admin, users_admin; --all is Full
        administrator; the last person who can give and take them is never taken away: admin.last_holder)
  wmv user admin-password-reset NAME   (forgets the admin password; the person sets a new one at the next sign-in)
  wmv user grant NAME --db DB [--file FILE=read,create,update,...]... [--decrypt FILE=FIELD,FIELD...]... [--os]
                              [--default-files RIGHTS] [--default-programs RIGHTS] [--role NAME]... [--allow-lost]
        (replaces the grant the person has in DB - refused if there is none; the rights are read, create, update, delete and run, RIGHTS a
         comma list or `none`; a grant that names a file reaches only the files it names; --role holds a named role (`wmv role list`);
         a change that takes rights away is listed and refused without --allow-lost)
  wmv user revoke NAME --db DB
  wmv user ai NAME on|off
  wmv user api NAME on|off   (may hold API tokens; off as delivered; the database's `wmv db api` switch is also needed)
Locking or removing a person also disables the service users they own, unless they were handed to someone else first.
Every subcommand takes [--data-dir DIR] [--key-file FILE]. There are three roles: admin (the whole system, by elevation),
developer and user (per database). The roles reader, owner and per-database admin no longer exist.
These commands are local administration (root or the wmv user): they need no admin mode.";

const TOKEN_USAGE: &str = "Usage:
  wmv token create --user NAME --db DB --role ROLE [--scopes read,create,update,delete,run,deploy] [--name TEXT] [--days N]
  wmv token revoke ID | list
A token has the scope `read` unless more are named: a read token changes nothing, whatever it is told to.
(The scopes `write` and `call` do not exist any more: `write` is create, update and delete; `call` is run.)
Making or using a token needs the person's api flag (`wmv user api NAME on`) and the database's switch (`wmv db api DB on`);
both are off as delivered. A person's token lasts at most 365 days, a service user's at most 730.
Every subcommand takes [--data-dir DIR] [--key-file FILE].";

const DB_USAGE: &str = "Usage:
  wmv db create NAME [--data-dir DIR] [--key-file FILE]
  wmv db ai NAME on|off [--data-dir DIR] [--key-file FILE]   (AI agents through MCP in this database; off as delivered;
                                                              a person also needs `wmv user ai NAME on`)
  wmv db api NAME on|off [--data-dir DIR] [--key-file FILE]   (API tokens in this database, made and used; off as delivered;
                                                              a person also needs `wmv user api NAME on`; off stops its tokens at once)
  wmv db check-ids NAME [--data-dir DIR] [--key-file FILE]    (lists record ids that are not in NFC form or break the id rules;
                                                              renames nothing: either spelling finds the record; exit 1 if any)
  wmv db migrate [--dry-run] NAME | --all [--data-dir DIR] [--key-file FILE]   (moves a database made by an older build to the current
                                                              storage format (format 1 or 2 to 3: the key file becomes version 2 and the
                                                              archive starts a new file); NAME may be `system`, --all moves every database
                                                              and the system database last; --dry-run changes nothing and lists what
                                                              the move would do and what would refuse it, exit 1 if it would refuse;
                                                              the old files are kept in NAME.format1 (or NAME.format2) under their names;
                                                              any command that opens an older database does the move first)
  wmv db migrate --list-steps                                 (the names of the steps of the move, one per line)
  wmv db undo-migrate NAME --from DIR [--out FILE] [--data-dir DIR] [--key-file FILE]   (rebuilds a moved database's data file from the four old files
                                                              the move kept in DIR - `NAME.format1` or `NAME.format2` - and the live archive, into FILE (default
                                                              NAME.restored.wmv in the data directory), and compares it with the live data file
                                                              row by row; nothing live is written; exit 1 if they differ)";

pub(crate) struct Args {
    pub(crate) pos: Vec<String>,
    pub(crate) opts: HashMap<String, Vec<String>>,
    pub(crate) flags: HashSet<String>,
}

impl Args {
    pub(crate) fn parse(raw: &[Vec<u8>], values: &[&str], flags: &[&str]) -> Result<Args, String> {
        let mut a = Args { pos: Vec::new(), opts: HashMap::new(), flags: HashSet::new() };
        let mut it = raw.iter().map(|b| String::from_utf8_lossy(b).into_owned());
        while let Some(x) = it.next() {
            if let Some(name) = x.strip_prefix("--") {
                if flags.contains(&name) {
                    a.flags.insert(name.to_string());
                } else if values.contains(&name) {
                    let v = it.next().ok_or_else(|| format!("--{} needs a value", name))?;
                    a.opts.entry(name.to_string()).or_default().push(v);
                } else if name == "json" {
                    return Err("--json is retired: use --format json".to_string());
                } else if let Some(stem) = name.strip_suffix("-ms") {
                    return Err(format!("--{} is retired: use --{}-seconds (seconds, fractions allowed)", name, stem));
                } else if name == "key" {
                    return Err("--key is retired: use --key-file".to_string());
                } else {
                    return Err(format!("unknown option --{}", name));
                }
            } else {
                a.pos.push(x);
            }
        }
        Ok(a)
    }

    pub(crate) fn opt(&self, n: &str) -> Option<&str> {
        self.opts.get(n).and_then(|v| v.last()).map(String::as_str)
    }

    pub(crate) fn flag(&self, n: &str) -> bool {
        self.flags.contains(n)
    }

    pub(crate) fn data_dir(&self) -> PathBuf {
        PathBuf::from(self.opt("data-dir").unwrap_or(DEFAULT_DATA_DIR))
    }
}

/// The name of the credential the installed unit hands the service (E3c).
pub const CREDENTIAL_NAME: &str = "wmv.master";

/// The master key file systemd's credential directory holds: `<dir>/wmv.master`. `dir` is the
/// value of `$CREDENTIALS_DIRECTORY`; unset or empty means the process was not started with
/// credentials. The path is returned even when the file is missing, so a unit that lost its
/// credential fails with the file's name instead of quietly using another key.
pub fn credential_key_file(dir: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let d = dir.filter(|d| !d.is_empty())?;
    Some(PathBuf::from(d).join(CREDENTIAL_NAME))
}

/// The key file for this run when none was named with `--key-file`: the credential, unless
/// `WMV_MASTER_KEY_FILE` is set (which `master::resolve` then honours).
fn default_key_file() -> Option<PathBuf> {
    if text::wmvenv::var_os(master::ENV_KEY_FILE).is_some_and(|v| !v.is_empty()) {
        return None;
    }
    credential_key_file(std::env::var_os("CREDENTIALS_DIRECTORY"))
}

/// Reads the key from systemd's credential directory, on systemd's terms: the file is 0440 (or
/// 0400) and the key is protected by the per-unit directory around it, which must not be
/// accessible to others. Every other key file keeps the strict 0600 rule of `master::load`.
pub fn load_credential(path: &Path) -> Result<SecretKey, String> {
    use std::os::unix::fs::PermissionsExt;
    let reason = |e: std::io::Error| master::reason(&e);
    let dir = path.parent().ok_or("it has no directory")?;
    let dmode = std::fs::metadata(dir).map_err(reason)?.permissions().mode();
    if dmode & 0o007 != 0 {
        return Err(format!("its directory {} has mode {:03o}: a credentials directory must not be accessible to others", dir.display(), dmode & 0o777));
    }
    let mode = std::fs::metadata(path).map_err(reason)?.permissions().mode();
    if mode & 0o037 != 0 {
        return Err(format!("its mode is {:03o}: a credential may be read by its owner and group only, never written by the group or read by others", mode & 0o777));
    }
    let text = std::fs::read(path).map_err(reason)?;
    let t: Vec<u8> = text.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    if t.len() != 64 {
        return Err("it does not hold 64 hexadecimal digits".into());
    }
    let mut raw = [0u8; 32];
    for (i, pair) in t.chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16).ok_or("it does not hold 64 hexadecimal digits")?;
        let lo = (pair[1] as char).to_digit(16).ok_or("it does not hold 64 hexadecimal digits")?;
        raw[i] = (hi * 16 + lo) as u8;
    }
    let k = SecretKey::from_bytes(&raw);
    crypto::wipe(&mut raw);
    Ok(k)
}

/// As `master::resolve`, with the credential (when the process has one and no key file was named)
/// loaded through `load_credential`.
pub(crate) fn resolve_master(option: Option<&str>, base: &Path, make: bool) -> Result<(SecretKey, Source), master::Unusable> {
    if let Some((_, k)) = base.parent().and_then(crate::local::context_for) {
        return Ok((k, Source::Option(PathBuf::new())));
    }
    if option.is_none() {
        if let Some(p) = default_key_file() {
            return load_credential(&p)
                .map(|k| (k, Source::Environment(p.clone())))
                .map_err(|reason| master::Unusable { path: p, reason, named: true, made: false });
        }
    }
    // section 13 item 9: an installed machine with the service stopped - the sealed credential, opened in this process (root only)
    if option.is_none() {
        if let Some(found) = installed_master() {
            return found;
        }
    }
    master::resolve(option.map(Path::new), base, make)
}

/// The installed form's master (item 9), or None when this is not an installed machine with a sealed credential.
fn installed_master() -> Option<Result<(SecretKey, Source), master::Unusable>> {
    if crate::kitcli::installed_form_for(None) && std::fs::symlink_metadata(crate::kitcli::cred_path()).is_ok() {
        Some(resolve_installed(crate::kitcli::may_seal()))
    } else {
        None
    }
}

/// Section 13 item 12: whom the files a command makes in `data_dir` must belong to: the data directory's owner and group, when this
/// process is root and the directory belongs to someone else (the installed form: user `wmv`).  None otherwise.
fn data_owner_to_give(data_dir: &Path, euid: Option<u32>) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    if euid != Some(0) {
        return None;
    }
    let m = std::fs::metadata(data_dir).ok()?;
    (m.uid() != 0).then(|| (m.uid(), m.gid()))
}

/// The owner (uid, gid) a file this process makes in `data_dir` must be given (section 13 item 12), or None.
pub fn data_owner_of(data_dir: &Path) -> Option<(u32, u32)> {
    data_owner_to_give(data_dir, oslayer::effective_uid())
}

/// Gives every file and folder under `path` (and `path`) that does not already belong to `uid`:`gid` to them, links not followed, modes
/// untouched.  Returns how many it changed.
fn give_tree_to(path: &Path, uid: u32, gid: u32) -> usize {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(path) else { return 0 };
    let mut n = 0;
    if (m.uid() != uid || m.gid() != gid) && oslayer::set_owner(path, uid, gid).is_ok() {
        n += 1;
    }
    if m.is_dir() {
        if let Ok(rd) = std::fs::read_dir(path) {
            for e in rd.flatten() {
                n += give_tree_to(&e.path(), uid, gid);
            }
        }
    }
    n
}

/// Section 13 item 12, the one helper: after a command run by root on an installed machine (the data directory belongs to the service's
/// user), everything it made in the data directory - the backups root is inside it - is given back to that owner and group, so the service
/// can open it.  The service is stopped while root's command runs on the files; nothing else is touched.
pub fn give_data_dir_to_its_owner(data_dir: &Path) {
    if let Some((uid, gid)) = data_owner_to_give(data_dir, oslayer::effective_uid()) {
        give_tree_to(data_dir, uid, gid);
    }
}

/// The data directory a command line names (`--data-dir DIR` or `--data-dir=DIR`), else the default.
pub fn data_dir_of_args(args: &[Vec<u8>]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a.as_slice() == b"--data-dir" {
            if let Some(v) = it.next() {
                return PathBuf::from(std::ffi::OsStr::from_bytes(v));
            }
        } else if let Some(v) = a.strip_prefix(b"--data-dir=".as_slice()) {
            return PathBuf::from(std::ffi::OsStr::from_bytes(v));
        }
    }
    PathBuf::from(DEFAULT_DATA_DIR)
}

/// The last step of every command that is carried out in this process: a command that opened a database but not the system database
/// (`wmv dump`, `wmv query`, `wmv conv`, ...) may have renamed `NAME.tfmd` to `NAME.wmv` (`db::renamed`).  The system database is then
/// opened (it adopts its own old name too) to write ONE `db.data_file_renamed`
/// entry for each database renamed (the key the command used is tried first, then the system's key file).  A command that succeeded NEVER
/// fails here: when no key opens the system database yet, nothing is said and nothing is lost - every rename is recorded in the data
/// folder (`NAME.rename-pending`, written when the rename was made) and the next command or server start that opens the system
/// database writes its entry (`System::audit_renamed`).  Always returns 0, the command's own status is kept.
pub fn audit_unrecorded_renames() -> i32 {
    let mut dirs: Vec<(PathBuf, Vec<SecretKey>)> = Vec::new();
    for r in db::renamed::pending() {
        let at = match dirs.iter().position(|(d, _)| *d == r.dir) {
            Some(i) => i,
            None => {
                dirs.push((r.dir.clone(), Vec::new()));
                dirs.len() - 1
            }
        };
        if let Some(k) = r.key {
            dirs[at].1.push(k);
        }
    }
    for (dir, mut keys) in dirs {
        if let Ok((k, _)) = master::resolve(None, &dir.join(auth::SYSTEM_NAME), false) {
            keys.push(k);
        }
        for k in keys {
            // System::open writes the entries of everything noted or recorded for this directory
            if System::open(&dir, &k, auth::Config::default()).is_ok() {
                break;
            }
        }
    }
    0
}

/// Section 13 item 11: the binary calls this at start-up, so every command that finds the master through `db::master::resolve` (the
/// query commands, `audit verify`) reads the sealed credential too.
pub fn install_master_resolver() {
    master::install_resolver(installed_master);
}

/// The installed machine's master key: the sealed credential opened here when `root`, else a refusal naming sudo.  The empty path of the
/// source says no file holds it (nothing is tidied or removed through it).
fn resolve_installed(root: bool) -> Result<(SecretKey, Source), master::Unusable> {
    let p = PathBuf::from(crate::kitcli::cred_path());
    if !root {
        return Err(master::Unusable { path: p, reason: "it is sealed for root: run this with sudo".into(), named: true, made: false });
    }
    crate::rotcli::open_credential(false).map(|k| (k, Source::Option(PathBuf::new()))).map_err(|reason| master::Unusable { path: p, reason, named: true, made: false })
}

/// Section 13 item 9: the installed form's incoming key `wmv.master.next`, unsealed, when this is root on an installed machine and it exists.
fn installed_next() -> Option<SecretKey> {
    if !crate::kitcli::installed_form_for(None) || !crate::kitcli::may_seal() || std::fs::symlink_metadata(crate::rotcli::credential_path(true)).is_err() {
        return None;
    }
    crate::rotcli::open_credential(true).ok()
}

/// A well-formed command the system refuses (a duplicate, a missing person or database, a bad value, a switch that is off): exit 1.
pub(crate) fn fail(tool: &str, msg: &str) -> i32 {
    oslayer::errln!("wmv {}: {}", tool, msg);
    1
}

/// A command that is not one (an unknown word or flag, a missing argument, a bad --format, an old form of a command): exit 2.
pub(crate) fn usage(tool: &str, msg: &str) -> i32 {
    oslayer::errln!("wmv {}: {}", tool, msg);
    2
}

/// `--format text|json`: whether the answer is the API's JSON; any other value is a usage error.
pub(crate) fn json_format(a: &Args) -> Result<bool, String> {
    match a.opt("format") {
        None | Some("text") => Ok(false),
        Some("json") => Ok(true),
        Some(o) => Err(uerr(format!("--format is text or json, not {} (a document a command makes is --as KIND)", o))),
    }
}

/// `{"items": [...], "next": null}`, the API's shape for a list.
pub(crate) fn items_json(items: Vec<text::json::Json>) -> String {
    auth::jx::obj(vec![("items", text::json::Json::Arr(items)), ("next", text::json::Json::Null)]).to_text()
}

/// Marks an error text of an inner function as a usage error (the caller exits 2 for it).
pub(crate) fn uerr(msg: impl Into<String>) -> String {
    format!("\u{1}{}", msg.into())
}

/// `fail` or `usage`, by the mark `uerr` left.
pub(crate) fn fail_or_usage(tool: &str, msg: &str) -> i32 {
    match msg.strip_prefix('\u{1}') {
        Some(m) => usage(tool, m),
        None => fail(tool, msg),
    }
}

/// The master key and the system database of the data directory.
pub(crate) fn open_system(a: &Args, create: bool) -> Result<(Arc<System>, SecretKey), String> {
    open_system_with(a, create, false)
}

/// As `open_system`, for the commands that reassign: a stored role from before the three roles
/// does not stop the database opening (it is dropped from view and reported), so the operator can
/// grant, revoke or change the role of the person who held it.
pub(crate) fn open_system_with(a: &Args, create: bool, repair: bool) -> Result<(Arc<System>, SecretKey), String> {
    let dir = a.data_dir();
    if create {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {}", dir.display(), master::reason(&e)))?;
    }
    // Inside the running server (a command it carries out for a local client) the system
    // database is the one it has open, and its key is the one it holds.
    if let Some(ctx) = crate::local::context_for(&dir) {
        return Ok(ctx);
    }
    let base = dir.join(auth::SYSTEM_NAME);
    let (key, source) = resolve_master(a.opt("key-file"), &base, create).map_err(|u| format!("master key file {}: {}", u.path.display(), u.reason))?;
    if let Source::Generated(p) = &source {
        oslayer::errln!("made master key file {} (a development convenience: keep it apart from the data)", p.display());
    }
    let cfg = auth::Config { repair, ..auth::Config::default() };
    if System::exists(&dir) {
        // a rotation's second master key (`F.next`, a second credential) is loaded too: the master that opens the system key file is the
        // one its header names, and a rotation that was interrupted is finished (or abandoned) before anything else opens the data
        let (key, masters) = masters_for(&dir, &source, key);
        let sys = System::open(&dir, &key, cfg.clone())?;
        // databases made under the product's first name (`NAME.tfmd`) become `NAME.wmv` once; the system database did it (and
        // audited it) when it was opened, the others are said here AND audited in the system journal (a database opened under
        // the old name audits its own rename in its own journal as well)
        let adopted = db::adopt_dir(&dir);
        for line in &adopted.said {
            oslayer::errln!("wmv: {}", line);
        }
        sys.audit_renamed()?;
        let driven = match auth::rotation::drive(&dir, sys, key.clone(), &masters, &cfg) {
            Ok(d) => d,
            Err(m) => {
                // a rotation that cannot go on is WAITING (its record says where); the system still opens, so a server is never left down by it
                oslayer::errln!("wmv: a master key rotation could not go on and is waiting ({}): the next start finishes it", m);
                db::share::forget_dir(&dir);
                let (key, _) = masters_for(&dir, &source, key);
                let sys = System::open(&dir, &key, cfg)?;
                return Ok((Arc::new(sys), key));
            }
        };
        return match driven {
            auth::rotation::Driven::Abandoned(sys, key) => {
                forget_next(&dir, &source);
                Ok((Arc::new(sys), key))
            }
            other => {
                let (sys, key) = other.into_parts();
                let young = tidy_next(&dir, &source, &sys);
                let young_new = tidy_stray_new(&dir, &source, &sys);
                // section 13 item 13, the installed form: root's command tidies the credentials' temporary files too
                if matches!(&source, Source::Option(p) if p.as_os_str().is_empty()) && crate::kitcli::installed_form_for(None) && crate::kitcli::may_seal() {
                    crate::rotcli::tidy_installed_new(&dir, sys.rotation_active().is_some());
                }
                let sys = Arc::new(sys);
                look_again_later(dir.clone(), young, Arc::downgrade(&sys));
                look_again_later(dir.clone(), young_new, Arc::downgrade(&sys));
                Ok((sys, key))
            }
        };
    }
    if create {
        let sys = System::create(&dir, &key, cfg)?;
        return Ok((Arc::new(sys), key));
    }
    Err(format!("{} holds no system database; make one with `wmv user add NAME --admin`", dir.display()))
}

/// Where the development form keeps the incoming master key of a rotation: `F.next` beside the key file `F`.
pub(crate) fn next_key_path(f: &Path) -> PathBuf {
    let mut s = f.as_os_str().to_owned();
    s.push(".next");
    PathBuf::from(s)
}

/// Every master key loadable now: the one `resolve_master` found, the development form's `F.next` and the credentials of the unit
/// (`$CREDENTIALS_DIRECTORY/wmv.master` and, during a rotation, `wmv.master.next`).  The first returned is the one whose fingerprint the system key file's
/// header names (else the one found first); the list holds all of them.
fn masters_for(dir: &Path, source: &Source, first: SecretKey) -> (SecretKey, Vec<SecretKey>) {
    let mut all = vec![first.clone()];
    let mut add = |k: SecretKey| {
        if !all.iter().any(|x| crypto::ct_eq(x.as_bytes(), k.as_bytes())) {
            all.push(k);
        }
    };
    let file = match source {
        Source::Option(p) | Source::Environment(p) | Source::Generated(p) | Source::NextToDatabase(p) => Some(p.clone()),
    };
    if file.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
        // an empty path is the installed form read by root (or the running server's own key): `wmv.master.next` joins when there is one
        if let Some(k) = installed_next() {
            add(k);
        }
    }
    if let Some(p) = file.filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(k) = master::load(&next_key_path(&p)) {
            add(k);
        }
        if let Some(parent) = p.parent() {
            // the credentials of the pattern, next to the one in use
            if let Ok(rd) = std::fs::read_dir(parent) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    // section 13: the installed form's incoming key is the one fixed name `wmv.master.next` (the unit imports it when present)
                    if n == "wmv.master.next" && std::env::var_os("CREDENTIALS_DIRECTORY").is_some_and(|d| Path::new(&d) == parent) {
                        if let Ok(k) = load_credential(&e.path()) {
                            add(k);
                        }
                    }
                }
            }
        }
    }
    let want = std::fs::read(db::Paths::of(&dir.join(auth::SYSTEM_NAME)).key).ok().and_then(|b| db::keyfile::master_id_in(&b));
    let chosen = want.and_then(|w| all.iter().find(|k| db::keyfile::fingerprint_text(&db::keyfile::fingerprint(k)) == w).cloned()).unwrap_or(first);
    (chosen, all)
}

/// The development form after a start (item 7, N9): a rotation that reached `removing` with the command line gone has its old key taken
/// away here (`F.next` renamed over `F`, the record finished); an incoming key that no rotation claims (older than 20 seconds, so a command
/// between writing it and journaling the start is not caught) is removed.  An installed machine (credentials) is root's CLI's to tidy.
fn tidy_next(dir: &Path, source: &Source, sys: &System) -> Option<(PathBuf, PathBuf, u64)> {
    if std::env::var_os("CREDENTIALS_DIRECTORY").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let (Source::Option(p) | Source::Environment(p) | Source::Generated(p) | Source::NextToDatabase(p)) = source;
    if p.as_os_str().is_empty() {
        return None;
    }
    let next = next_key_path(p);
    if std::fs::symlink_metadata(&next).is_err() {
        return None;
    }
    match sys.rotation_active() {
        Some(r) if r.state == "removing" => {
            // section 12 item 3: `F.next` goes over `F` only when it IS the new key, and the record finishes only when `F` is the new key
            if auth::rotation::key_file_is(&next, &r.key_id) && std::fs::rename(&next, p).is_ok() {
                if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                    if let Ok(f) = std::fs::File::open(d) {
                        let _ = f.sync_all();
                    }
                }
            }
            if auth::rotation::key_file_is(p, &r.key_id) {
                let _ = sys.rotation_finish("wmv (start)", "local");
            }
        }
        Some(_) => {}
        None => {
            return unclaimed_incoming(dir, p, &next);
        }
    }
    None
}

/// An incoming key file that no rotation record claims: removed through the guard when older than 20 seconds (section 12 item 1); when
/// kept only for being young, the second look to ask for (section 13 item 10): (`F`, the file, seconds until it is 21 old).
fn unclaimed_incoming(dir: &Path, f: &Path, next: &Path) -> Option<(PathBuf, PathBuf, u64)> {
    let age = std::fs::metadata(next).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|e| e.as_secs());
    if age.is_some_and(|a| a > 20) {
        auth::rotation::remove_incoming(dir, f, next, false);
        None
    } else {
        age.map(|a| (f.to_path_buf(), next.to_path_buf(), 21 - a))
    }
}

/// Section 13 item 13: the temporary file of the incoming key (`F.next.new`, left by a kill inside `kitcli::write_key_file` between its
/// creation and its rename) is tidied exactly as an unclaimed `F.next`: the guard, the 20 second rule, the second look.  Only when no
/// rotation record is active.
fn tidy_stray_new(dir: &Path, source: &Source, sys: &System) -> Option<(PathBuf, PathBuf, u64)> {
    if std::env::var_os("CREDENTIALS_DIRECTORY").is_some_and(|v| !v.is_empty()) || sys.rotation_active().is_some() {
        return None;
    }
    let (Source::Option(p) | Source::Environment(p) | Source::Generated(p) | Source::NextToDatabase(p)) = source;
    if p.as_os_str().is_empty() {
        return None;
    }
    let mut stray = next_key_path(p).into_os_string();
    stray.push(".new");
    let stray = PathBuf::from(stray);
    std::fs::symlink_metadata(&stray).ok()?;
    // a damaged or partial one older than 20 seconds goes without a word: nothing can be sealed under it (the start is journaled only
    // after the rename to `F.next`), so there is no evidence in it to keep
    let old = std::fs::metadata(&stray).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() > 20);
    if old && db::master::load(&stray).is_err() {
        let _ = std::fs::remove_file(&stray);
        return None;
    }
    unclaimed_incoming(dir, p, &stray)
}

/// Section 13 item 10: the second look at a young unclaimed `F.next`: the rotation record is read again now, and the removal goes
/// through the same guard (a record that is active keeps it).
fn look_again_at_next(dir: &Path, f: &Path, next: &Path, sys: &System) {
    auth::rotation::remove_incoming(dir, f, next, sys.rotation_active().is_some());
}

/// Starts the one-shot timer of `look_again_at_next`.
/// It holds the system only weakly: a command that has finished (the system closed) has nothing left to look at, and the timer never keeps
/// the database open.
fn look_again_later(dir: PathBuf, young: Option<(PathBuf, PathBuf, u64)>, sys: std::sync::Weak<System>) {
    if let Some((f, next, secs)) = young {
        let _ = std::thread::Builder::new().name("wmv-young-next".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            if let Some(sys) = sys.upgrade() {
                look_again_at_next(&dir, &f, &next, &sys);
            }
        });
    }
}

/// A rotation abandoned: the incoming key `F.next` of the development form is removed - through the guard, like every removal.
fn forget_next(dir: &Path, source: &Source) {
    let (Source::Option(p) | Source::Environment(p) | Source::Generated(p) | Source::NextToDatabase(p)) = source;
    if !p.as_os_str().is_empty() {
        auth::rotation::remove_incoming(dir, p, &next_key_path(p), false);
    }
}

/// The password the command line asks for; the bool says it was generated (to be printed once; the system makes
/// it, at least as long as the setting `password_min_length`).
fn password_from(a: &Args, sys: &auth::System) -> Result<(String, bool), String> {
    if a.flag("generate-password") {
        return Ok((sys.generate_password(), true));
    }
    let line = if let Some(f) = a.opt("password-file") {
        let mut r = std::io::BufReader::new(std::fs::File::open(f).map_err(|e| format!("{}: {}", f, master::reason(&e)))?);
        let mut l = String::new();
        r.read_line(&mut l).map_err(|e| master::reason(&e))?;
        l
    } else if a.flag("password-stdin") {
        let mut l = String::new();
        oslayer::capture::read_line(&mut l).map_err(|e| master::reason(&e))?;
        l
    } else {
        return Err("give --generate-password, --password-file FILE or --password-stdin".into());
    };
    Ok((line.trim_end_matches(['\n', '\r']).to_string(), false))
}

pub fn run_serve(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "socket", "socket-group", "port", "admin-socket", "i18n-dir"], &["no-socket", "help"]) {
        Ok(a) => a,
        Err(m) => return usage("serve", &format!("{}\n{}", m, SERVE_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", SERVE_USAGE);
        return 0;
    }
    // One process owns the databases, and everything in it shares what it opens.
    db::share::enable();
    // A master key rotation asks for ONE restart (key-rotation-names.md section 9, N7): the server stops as it does for a signal and starts
    // again in this process, so it loads the new master key itself and finishes the rotation before it serves.
    loop {
        match serve_once(&a) {
            Ok(true) => continue,
            Ok(false) => return 0,
            Err(m) => return fail("serve", &m),
        }
    }
}

/// One run of the server: Ok(true) when it stopped for a rotation's restart, Ok(false) for a signal.
fn serve_once(a: &Args) -> Result<bool, String> {
    let (sys, key) = open_system(a, false)?;
    let mut cfg = ServerConfig::new(&a.data_dir());
    if !a.flag("no-socket") {
        cfg.socket = Some(PathBuf::from(a.opt("socket").unwrap_or(DEFAULT_SOCKET)));
    }
    cfg.socket_group = a.opt("socket-group").map(str::to_string);
    cfg.api.i18n_dir = a.opt("i18n-dir").map(PathBuf::from);
    // The administration socket: named, else beside the main socket.
    cfg.admin_socket = match (a.opt("admin-socket"), &cfg.socket) {
        (Some(p), _) => Some(PathBuf::from(p)),
        (None, Some(s)) => s.parent().map(|d| d.join("admin.sock")),
        (None, None) => None,
    };
    if let Some(p) = a.opt("port") {
        match p.parse::<u16>() {
            Ok(n) => cfg.port = Some(n),
            Err(_) => return Err("--port must be a number from 0 to 65535".to_string()),
        }
    }
    // The system settings (the registry's: `wmv settings list`) are what the server runs with; no
    // setting is needed to run (each is delivered with a value).
    cfg.limits.max_body = sys.system_num("http_max_body") as usize;
    // The workers and the queue of waiting connections are worked out from the machine (or pinned: they take effect at a start, so here).
    // The open-files limit is raised to the hard one first: a connection is a file.
    oslayer::raise_open_files();
    {
        use api::capacity::{derive, read_machine, Pins, Profile};
        let dir = a.data_dir();
        let (m, profile) = (read_machine(&dir), Profile::load(&dir));
        let pins = Pins::read(&sys);
        let d = derive(&m, profile.run_cost(), &pins);
        cfg.limits.workers = d.http_workers.value as usize;
        cfg.limits.queue = d.http_wait_queue.value as usize;
        // the body allowance is in force from the first request (the API follows the machine and the pins from then on)
        cfg.limits.bodies.set_allowance(d.http_body_allowance.value);
    }
    // A record is held to the request body limit and never above what the storage engine holds in one value.
    cfg.api.max_record = cfg.limits.max_body.min(limits::ENGINE_VALUE_BYTES as usize);
    cfg.api.log = Some(Arc::new(|line: &str| oslayer::errln!("{}", line)));
    // `os` features run in this very program started as `wmv os-helper`.
    cfg.api.os_helper = std::env::current_exe().ok();
    crate::serve_until_signal_or_restart(cfg, sys, key)
}

/// `wmv db migrate [--dry-run] NAME` and `wmv db migrate --list-steps`.
fn run_db_migrate(a: &Args) -> i32 {
    if a.flag("list-steps") {
        for (name, _) in db::migrate::STEPS {
            oslayer::outln!("{}", name);
        }
        return 0;
    }
    let r = (|| -> Result<i32, String> {
        let dir = a.data_dir();
        let names: Vec<String> = if a.flag("all") {
            if a.pos.len() != 1 {
                return Err(format!("`--all` takes no name\n{}", DB_USAGE));
            }
            databases_in(&dir, true)?
        } else {
            let name = a.pos.get(1).ok_or("name the database (the system database is `system`), or say --all")?;
            if a.pos.len() != 2 || !(name == auth::SYSTEM_NAME || auth::valid_name(name)) {
                return Err(format!("name one database\n{}", DB_USAGE));
            }
            vec![name.clone()]
        };
        let mut worst = 0;
        for name in &names {
            match migrate_one(&a, &dir, name) {
                Ok(c) => worst = worst.max(c),
                // one database that cannot be moved does not stop the others; the exit status says so
                Err(m) if names.len() > 1 => {
                    oslayer::errln!("wmv db: {}: {}", name, m);
                    worst = worst.max(1);
                }
                Err(m) => return Err(m),
            }
        }
        Ok(worst)
    })();
    match r {
        Ok(c) => c,
        Err(m) => fail("db", &m),
    }
}

/// The names of the databases in `dir` (a data file `NAME.wmv`, or `NAME.tfmd` not yet renamed, beside its key file), the system database
/// last when `system_last` (the system database holds what the others' moves take from it, and is moved after them).
fn databases_in(dir: &std::path::Path, system_last: bool) -> Result<Vec<String>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), master::reason(&e)))?;
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_suffix(".wmv").or_else(|| n.strip_suffix(db::OLD_DATA_EXT)).map(str::to_string)
        })
        .filter(|n| n != auth::SYSTEM_NAME && auth::valid_name(n))
        .filter(|n| dir.join(format!("{}.key", n)).exists())
        .collect();
    names.sort();
    names.dedup();
    if db::Paths::of(&dir.join(auth::SYSTEM_NAME)).any_exists() {
        if system_last {
            names.push(auth::SYSTEM_NAME.to_string());
        } else {
            names.insert(0, auth::SYSTEM_NAME.to_string());
        }
    }
    Ok(names)
}

/// `wmv db migrate [--dry-run] NAME` for one database: its outcome is printed and its exit status given.
fn migrate_one(a: &Args, dir: &std::path::Path, name: &str) -> Result<i32, String> {
    let paths = db::Paths::of(&dir.join(name));
    // Inside the running server a database that is open is in the current format already.
    if db::share::lookup(&paths.base).is_some() {
        oslayer::outln!("{} is open in this process, so it is in the current storage format ({}): there is nothing to move", name, store::FORMAT);
        return Ok(0);
    }
    // a database still under its first name (`NAME.tfmd`) is there: the migration adopts it (renames it once) as it opens it
    if !db::Paths::of_existing(&paths.base).data.exists() {
        return Err(format!("there is no database {} in {}", name, dir.display()));
    }
    let key = match resolve_master(a.opt("key-file"), &paths.base, false) {
        Ok((k, _)) => k,
        Err(first) => match resolve_master(a.opt("key-file"), &dir.join(auth::SYSTEM_NAME), false) {
            Ok((k, _)) => k,
            Err(_) => return Err(format!("master key file {}: {}", first.path.display(), first.reason)),
        },
    };
    let dry = a.flag("dry-run");
    match db::migrate::migrate_database(&paths.base, &key, dry, &db::migrate::Options::default()).map_err(|e| e.to_string())? {
        db::migrate::Outcome::Current => {
            oslayer::outln!("{} is in the current storage format ({}): there is nothing to move", name, store::FORMAT);
            Ok(0)
        }
        db::migrate::Outcome::Planned(p) => {
            oslayer::outln!("{}", p.render().trim_end());
            Ok(if p.format < store::FORMAT && !p.can_move() { 1 } else { 0 })
        }
        db::migrate::Outcome::Moved(r) => {
            oslayer::outln!("{}", r.render().trim_end());
            Ok(0)
        }
    }
}

/// `wmv db undo-migrate NAME --from DIR [--out FILE]`.
fn run_db_restore(a: &Args) -> i32 {
    let r = (|| -> Result<i32, String> {
        let name = a.pos.get(1).ok_or("name the database")?;
        if a.pos.len() != 2 || !(name == auth::SYSTEM_NAME || auth::valid_name(name)) {
            return Err(format!("name one database\n{}", DB_USAGE));
        }
        let from = a.opt("from").ok_or("say where the old files are: --from DIR (the `NAME.format1` directory the move made)")?;
        let dir = a.data_dir();
        let base = dir.join(name);
        let key = match resolve_master(a.opt("key-file"), &base, false) {
            Ok((k, _)) => k,
            Err(first) => match resolve_master(a.opt("key-file"), &dir.join(auth::SYSTEM_NAME), false) {
                Ok((k, _)) => k,
                Err(_) => return Err(format!("master key file {}: {}", first.path.display(), first.reason)),
            },
        };
        let out = match a.opt("out") {
            Some(o) => std::path::PathBuf::from(o),
            None => dir.join(format!("{}.restored.wmv", name)),
        };
        let r = db::migrate::restore(&base, std::path::Path::new(from), &key, &out).map_err(|e| e.to_string())?;
        oslayer::outln!("restored {} into {}: {} row(s) after replaying {} batch(es) of the live archive", name, r.file.display(), r.rows, r.batches);
        if r.differences.is_empty() {
            oslayer::outln!("the restored file equals the live data file, row for row");
            Ok(0)
        } else {
            for d in &r.differences {
                oslayer::outln!("  {}", d);
            }
            oslayer::outln!("the restored file DIFFERS from the live data file ({} difference(s) shown, at most 50; the live database may have been written since the archive was read)", r.differences.len());
            Ok(1)
        }
    })();
    match r {
        Ok(c) => c,
        Err(m) => fail("db", &m),
    }
}

/// What is worked out now: by the running server when this command is carried out for one, else by this shell's own reading of the machine.
fn derived_now(sys: &auth::System, dir: &std::path::Path) -> api::capacity::Derived {
    if let Some(api) = api::current_api() {
        return api.capacity_parts().1;
    }
    use api::capacity::{derive, read_machine, Pins, Profile};
    let (m, profile) = (read_machine(dir), Profile::load(dir));
    let pins = Pins::read(sys);
    derive(&m, profile.run_cost(), &pins)
}

fn derived_entry<'d>(d: &'d api::capacity::Derived, name: &str) -> Option<&'d api::capacity::Entry> {
    match name {
        "heavy_slots" => Some(&d.heavy_slots),
        "http_workers" => Some(&d.http_workers),
        "http_wait_queue" => Some(&d.http_wait_queue),
        "http_body_allowance" => Some(&d.http_body_allowance),
        "query_held_cells" => Some(&d.query_held_cells),
        _ => None,
    }
}

const SETTINGS_USAGE: &str = "Usage:
  wmv settings show [NAME] [--db DATABASE] [--data-dir DIR] [--key-file FILE]
                                                                   every setting, its value, and the value it is delivered with; or one
                                                                   setting's value (a database setting names its database)
  wmv settings set NAME VALUE [--db DATABASE]                     change one; a name that is not a setting, a value that does not read
                                                                   and a value out of range are refused, and the delivered value removes
                                                                   the override; audited with the old and the new value
  wmv settings reset NAME [--db DATABASE]                         back to the delivered value
  wmv settings table                                              the registry as a Markdown table (what the documentation shows)
  wmv settings export [--out FILE]                                the overrides of the system and of each database, as a settings/1 JSON
                                                                   document (to standard output, or to FILE, which must not exist)
  wmv settings apply FILE [--apply]                               the plan of making the system as FILE says (each change, called tighter or
                                                                   looser); with --apply it is applied, audited; a scope the file names is made
                                                                   exactly as listed, a scope it does not name is left alone";

const LIMITS_USAGE: &str = "Usage:
  wmv limits [--format json]    every limit of the system - what it bounds, its value, where the number comes from, whether an administrator
                                 can change it and what happens at the limit; as text, or as JSON (the same as GET /api/v1/system/limits)
  wmv limits table              the limits as the Markdown tables of docs/limits.md (the registry is the one source of both)
It reads no database and needs no data directory.";

const CAPACITY_USAGE: &str = "Usage:
  wmv capacity [--explain] [--format json|text]    what the machine is, the values WebMV works out from it (and the rule of each), and how many
                                                    people can work at once; read only.  Of the running server's machine when a server runs, else
                                                    of this shell's (it says so)
  wmv capacity measure                             measure this machine (a durable write, a BASIC run at its limit; about a minute at most) and
                                                    keep the result beside the data";

/// `wmv capacity ...`: the machine, what is derived from it and the estimate; `measure` measures it.
pub fn run_capacity(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["format", "data-dir", "key-file"], &["explain", "help"]) {
        Ok(a) => a,
        Err(m) => return usage("capacity", &format!("{}\n{}", m, CAPACITY_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", CAPACITY_USAGE);
        return 0;
    }
    let r = (|| -> Result<i32, String> {
        let json = json_format(&a)?;
        let dir = a.data_dir();
        match a.pos.first().map(String::as_str) {
            None => {}
            Some("measure") if a.pos.len() == 1 => {
                // in the running server it takes a heavy slot (measuring never overcommits the machine it measures)
                let _slot = match api::current_api() {
                    Some(api) => Some(api.heavy_slot("wmv", api::heavy::Class::Job).map_err(|e| e.detail)?),
                    None => None,
                };
                let p = api::capacity::measure(&dir)?;
                if let Some(api) = api::current_api() {
                    api.refresh_capacity();
                }
                oslayer::outln!(
                    "measured: a durable write takes {:.2} ms (99th percentile {:.2} ms); a BASIC run at its limit takes {} MiB",
                    p.commit_median_seconds.unwrap_or(0.0) * 1000.0,
                    p.commit_p99_seconds.unwrap_or(0.0) * 1000.0,
                    p.run_cost_bytes.unwrap_or(0) >> 20
                );
                return Ok(0);
            }
            Some(_) => return Err(uerr(format!("say `measure`, or nothing\n{}", CAPACITY_USAGE))),
        }
        let (source, m, d, p) = match api::current_api() {
            Some(api) => {
                let (m, d, p) = api.capacity_parts();
                ("server", m, d, p)
            }
            None => {
                use api::capacity::{derive, read_machine, Pins, Profile};
                let (m, p) = (read_machine(&dir), Profile::load(&dir));
                // the pins are the system database's: read when it can be opened, else everything is at auto
                let pins = match open_system(&a, false) {
                    Ok((sys, _)) => Pins::read(&sys),
                    Err(_) => Pins::default(),
                };
                let d = derive(&m, p.run_cost(), &pins);
                ("shell", m, d, p)
            }
        };
        if json {
            oslayer::outln!("{}", api::capacity::document(source, &m, &d, &p).to_text());
        } else {
            oslayer::out!("{}", api::capacity::text(source, &m, &d, &p, a.flag("explain")));
        }
        Ok(0)
    })();
    match r {
        Ok(c) => c,
        Err(m) => fail_or_usage("capacity", &m),
    }
}

const LOCALES_USAGE: &str = "Usage:
  wmv locales [--format text|json]     the locales WebMV formats in (set the system's with `wmv settings set formats.locale TAG`)";

/// `wmv locales`: the locales of the tables made from Unicode CLDR (names table L2): tag, English name and the currency of the region.
pub fn run_locales(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["format", "data-dir", "key-file"], &["help"]) {
        Ok(a) => a,
        Err(m) => return usage("locales", &format!("{}\n{}", m, LOCALES_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", LOCALES_USAGE);
        return 0;
    }
    if !a.pos.is_empty() {
        return fail("locales", &format!("it takes no argument\n{}", LOCALES_USAGE));
    }
    let list = locales::list();
    match a.opt("format") {
        None | Some("text") => {
            for (tag, name, cur) in &list {
                oslayer::outln!("{}\t{}\t{}", tag, name, cur.unwrap_or("-"));
            }
        }
        Some("json") => {
            let items: Vec<text::json::Json> = list
                .iter()
                .map(|(tag, name, cur)| auth::jx::obj(vec![("tag", auth::jx::s(tag)), ("name", auth::jx::s(name)), ("currency", cur.map_or(text::json::Json::Null, auth::jx::s))]))
                .collect();
            oslayer::outln!("{}", auth::jx::obj(vec![("locales", text::json::Json::Arr(items))]).to_text());
        }
        Some(other) => return fail("locales", &format!("--format is text or json, not {}\n{}", other, LOCALES_USAGE)),
    }
    0
}

/// `wmv limits ...`: the limits registry on the command line (`limits`).
pub fn run_limits(raw: &[Vec<u8>]) -> i32 {
    // (the global flags every command takes: `limits` reads no database, so they say nothing here)
    let a = match Args::parse(raw, &["format", "data-dir", "key-file"], &["help"]) {
        Ok(a) => a,
        Err(m) => return usage("limits", &format!("{}\n{}", m, LIMITS_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", LIMITS_USAGE);
        return 0;
    }
    match (a.pos.first().map(String::as_str), a.opt("format")) {
        (Some("table"), None) => oslayer::out!("{}", limits::docs_body()),
        (None, None | Some("text")) => oslayer::out!("{}", limits::list_text()),
        (None, Some("json")) => {
            // the rows worked out from the machine carry the value they have now: the running server's, else this shell's own reading
            let d = match api::current_api() {
                Some(api) => api.capacity_parts().1,
                None => {
                    use api::capacity::{derive, read_machine, Pins, Profile};
                    let dir = a.data_dir();
                    let (m, profile) = (read_machine(&dir), Profile::load(&dir));
                    derive(&m, profile.run_cost(), &Pins::default())
                }
            };
            oslayer::outln!("{}", limits::json_with(&|s| derived_entry(&d, s).map(|e| e.value)))
        }
        (None, Some(other)) => return fail("limits", &format!("--format is text or json, not {}\n{}", other, LIMITS_USAGE)),
        _ => return fail("limits", &format!("say what to show\n{}", LIMITS_USAGE)),
    }
    0
}

/// `wmv settings ...`: the settings registry on the command line (`settings`).
pub fn run_settings(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "out", "format"], &["apply", "help"]) {
        Ok(a) => a,
        Err(m) => return usage("settings", &format!("{}\n{}", m, SETTINGS_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", SETTINGS_USAGE);
        return 0;
    }
    let cmd = a.pos.first().map(String::as_str).unwrap_or("");
    if cmd == "list" || cmd == "get" {
        return usage("settings", &format!("`settings {}` is retired: it is `wmv settings show{}`", cmd, if cmd == "get" { " NAME" } else { "" }));
    }
    let cmd = if cmd == "show" { if a.pos.len() > 1 { "get" } else { "list" } } else { cmd };
    let r = (|| -> Result<i32, String> {
        match cmd {
            "table" => {
                oslayer::out!("{}", settings::docs_tables());
                return Ok(0);
            }
            "list" | "get" | "set" | "reset" | "export" | "apply" => {}
            _ => return Err(uerr(format!("say what to do\n{}", SETTINGS_USAGE))),
        }
        let (sys, _) = open_system(&a, false)?;
        let who = actor();
        let scope_of = |name: &str| -> Result<(settings::Scope, &'static settings::Def), String> {
            let d = settings::find(name).ok_or_else(|| settings::unknown(name, if a.opt("db").is_some() { settings::Scope::Database } else { settings::Scope::System }))?;
            match (d.scope, a.opt("db")) {
                (settings::Scope::Database, None) => Err(settings::unknown(name, settings::Scope::System)),
                (settings::Scope::System, Some(_)) => Err(settings::unknown(name, settings::Scope::Database)),
                (s, _) => Ok((s, d)),
            }
        };
        let show = |d: &settings::Def, v: &settings::Value| -> String {
            let t = if v.to_text().is_empty() { "(none)".to_string() } else { v.to_text() };
            if d.is_default(v) {
                t
            } else {
                format!("{} (delivered {})", t, settings::docs_default(d))
            }
        };
        // names table R5 / C-15: a by-profile setting reads its effective value, with its source and whether it is held to the bound
        let by_profile_words = |e: &settings::Effective| -> String { format!("{} ({}){}", e.value.to_text(), if e.set { "set" } else { "the profile's" }, if e.held { " held to the bound" } else { "" }) };
        let by_profile_json = |d: &settings::Def, e: &settings::Effective| {
            auth::jx::obj(vec![
                ("name", auth::jx::s(d.name)),
                ("value", auth::jx::s(&e.value.to_text())),
                ("source", auth::jx::s(e.source())),
                ("held", text::json::Json::Bool(e.held)),
            ])
        };
        match cmd {
            "list" if json_format(&a)? => {
                let mut items: Vec<text::json::Json> = Vec::new();
                let o = sys.system_overrides()?;
                let one = |d: &settings::Def, v: &settings::Value, db: Option<&str>| {
                    auth::jx::obj(vec![
                        ("name", auth::jx::s(d.name)),
                        ("scope", auth::jx::s(if db.is_some() { "database" } else { "system" })),
                        ("database", db.map_or(text::json::Json::Null, auth::jx::s)),
                        ("value", auth::jx::s(&v.to_text())),
                        ("delivered", text::json::Json::Bool(d.is_default(v))),
                    ])
                };
                for d in settings::defs(settings::Scope::System) {
                    if d.is_by_profile() {
                        let e = sys.effective(d);
                        items.push(auth::jx::obj(vec![
                            ("name", auth::jx::s(d.name)),
                            ("scope", auth::jx::s("system")),
                            ("database", text::json::Json::Null),
                            ("value", auth::jx::s(&e.value.to_text())),
                            ("source", auth::jx::s(e.source())),
                            ("held", text::json::Json::Bool(e.held)),
                        ]));
                        continue;
                    }
                    items.push(one(d, &o.value(d), None));
                }
                for name in sys.database_names() {
                    if let Ok(o) = sys.db_overrides(&name) {
                        for d in settings::defs(settings::Scope::Database) {
                            items.push(one(d, &o.value(d), Some(&name)));
                        }
                    }
                }
                oslayer::outln!("{}", items_json(items));
                Ok(0)
            }
            "get" if json_format(&a)? => {
                let name = a.pos.get(1).ok_or("name the setting")?;
                let (scope, d) = scope_of(name)?;
                if d.is_by_profile() {
                    oslayer::outln!("{}", by_profile_json(d, &sys.effective(d)).to_text());
                    return Ok(0);
                }
                let v = match scope {
                    settings::Scope::System => sys.system_overrides()?.value(d),
                    settings::Scope::Database => sys.db_overrides(a.opt("db").unwrap_or(""))?.value(d),
                };
                oslayer::outln!("{}", auth::jx::obj(vec![("name", auth::jx::s(d.name)), ("value", auth::jx::s(&v.to_text())), ("delivered", text::json::Json::Bool(d.is_default(&v)))]).to_text());
                Ok(0)
            }
            "list" => {
                let mut code = 0;
                oslayer::outln!("system settings:");
                let o = sys.system_overrides()?;
                let derived = derived_now(&sys, &a.data_dir());
                for d in settings::defs(settings::Scope::System) {
                    match derived_entry(&derived, d.name) {
                        Some(e) => oslayer::outln!("{}", api::capacity::settings_line(d.name, e)),
                        None if d.is_by_profile() => oslayer::outln!("  {} = {}", d.name, by_profile_words(&sys.effective(d))),
                        None => oslayer::outln!("  {} = {}", d.name, show(d, &o.value(d))),
                    }
                }
                if sys.profile_state().is_damaged() {
                    oslayer::outln!("the profile record is damaged (or names an unknown profile): read as regulated");
                }
                for name in sys.database_names() {
                    match sys.db_overrides(&name) {
                        Ok(o) => {
                            oslayer::outln!("database {}:", name);
                            for d in settings::defs(settings::Scope::Database) {
                                oslayer::outln!("  {} = {}", d.name, show(d, &o.value(d)));
                            }
                        }
                        Err(m) => {
                            oslayer::outln!("database {}: its settings cannot be read: {}", name, m);
                            code = 1;
                        }
                    }
                }
                let held = sys.held_databases();
                if !held.is_empty() {
                    oslayer::outln!("the system database still holds the old switches of {} (they have not moved to storage format 2 yet; each takes its own when it moves)", held.join(", "));
                }
                Ok(code)
            }
            "get" => {
                let name = a.pos.get(1).ok_or("name the setting")?;
                let (scope, d) = scope_of(name)?;
                if d.is_by_profile() {
                    oslayer::outln!("{}", by_profile_words(&sys.effective(d)));
                    return Ok(0);
                }
                let v = match scope {
                    settings::Scope::System => sys.system_overrides()?.value(d),
                    settings::Scope::Database => sys.db_overrides(a.opt("db").unwrap_or(""))?.value(d),
                };
                match derived_entry(&derived_now(&sys, &a.data_dir()), d.name) {
                    Some(e) if scope == settings::Scope::System => oslayer::outln!("{}", api::capacity::settings_line(d.name, e)),
                    _ => oslayer::outln!("{}", show(d, &v)),
                }
                Ok(0)
            }
            "set" | "reset" => {
                let name = a.pos.get(1).ok_or("name the setting")?;
                let (scope, d) = scope_of(name)?;
                if cmd == "reset" && d.is_by_profile() {
                    // names table R6 / C-16: reset REMOVES the explicit value; the value follows the profile again
                    if a.pos.len() != 2 {
                        return Err("`reset` takes the name only".into());
                    }
                    let change = sys.reset_system_setting(name, &who, "local")?;
                    if let Some(api) = api::current_api() {
                        api.refresh_capacity();
                    }
                    if let Some(c) = change {
                        oslayer::outln!("{}", c.line());
                    }
                    return Ok(0);
                }
                let text = if cmd == "reset" {
                    if a.pos.len() != 2 {
                        return Err("`reset` takes the name only".into());
                    }
                    settings::docs_default(d).replace("(none)", "")
                } else {
                    if a.pos.len() != 3 {
                        return Err(format!("say the value: wmv settings set {} VALUE", name));
                    }
                    a.pos[2].clone()
                };
                let change = match scope {
                    settings::Scope::System => sys.set_system_setting(name, &text, &who, "local")?,
                    settings::Scope::Database => sys.set_db_setting(a.opt("db").unwrap_or(""), name, &text, &who, "local")?,
                };
                // a running server follows a pin of heavy_slots at once
                if let Some(api) = api::current_api() {
                    api.refresh_capacity();
                }
                match change {
                    Some(c) if c.def.name == "backup_security" => {
                        oslayer::outln!("{}", c.line());
                        oslayer::outln!("The next backups are sealed. The open backups already made stay readable by anyone who has a copy until they age out: `wmv backup prune --open` removes them early.");
                    }
                    Some(c) if matches!(c.def.name, "http_workers" | "http_wait_queue") => oslayer::outln!("{} - takes effect at restart", c.line()),
                    Some(c) => oslayer::outln!("{}", c.line()),
                    None if d.is_by_profile() => oslayer::outln!("{} is {} (set) already: nothing was changed", name, d.parse(&text)?.to_text()),
                    None => oslayer::outln!("{} is {} already: nothing was changed", name, show(d, &d.parse(&text)?)),
                }
                Ok(0)
            }
            "export" => {
                let doc = sys.export_settings()?;
                let text = settings::export::to_text(&doc);
                match a.opt("out") {
                    None => oslayer::out!("{}", text),
                    Some(f) => {
                        use std::io::Write;
                        use std::os::unix::fs::OpenOptionsExt;
                        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(f).map_err(|e| format!("{}: {} (an existing file is never overwritten)", f, master::reason(&e)))?;
                        file.write_all(text.as_bytes()).and_then(|_| file.sync_all()).map_err(|e| format!("{}: {}", f, master::reason(&e)))?;
                        oslayer::outln!("wrote {}: {} system override(s), {} database(s) with overrides", f, doc.system.as_ref().map_or(0, |s| s.len()), doc.databases.len());
                    }
                }
                Ok(0)
            }
            _ => {
                // apply
                let file = a.pos.get(1).ok_or("name the settings/1 file")?;
                if a.pos.len() != 2 {
                    return Err("name one file".into());
                }
                let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {}", file, master::reason(&e)))?;
                let refuse = |what: &str, problems: &[String]| -> i32 {
                    oslayer::outln!("{}: nothing was changed", what);
                    for p in problems {
                        oslayer::outln!("  - {}", p);
                    }
                    1
                };
                let doc = match settings::export::parse(&text) {
                    Ok(d) => d,
                    Err(p) => return Ok(refuse(&format!("{} is not acceptable", file), &p)),
                };
                let plan = match sys.plan_settings(&doc) {
                    Ok(p) => p,
                    Err(p) => return Ok(refuse(&format!("{} cannot be applied", file), &p)),
                };
                if plan.is_empty() {
                    oslayer::outln!("no change: the system already has the settings {} lists", file);
                    return Ok(0);
                }
                oslayer::outln!("the plan ({} change(s); tighter = narrows what WebMV allows, looser = opens something):", plan.len());
                for c in &plan {
                    oslayer::outln!("  {}", c.line());
                }
                if !a.flag("apply") {
                    oslayer::outln!("nothing was changed: run it again with --apply to make these changes");
                    return Ok(0);
                }
                match sys.apply_settings(&doc, &who, "local") {
                    Ok(done) => {
                        oslayer::outln!("applied {} change(s), each audited", done.len());
                        Ok(0)
                    }
                    Err(p) => Ok(refuse("applying failed", &p)),
                }
            }
        }
    })();
    match r {
        Ok(c) => c,
        Err(m) => fail_or_usage("settings", &m),
    }
}

pub fn run_db(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "from", "out"], &["dry-run", "list-steps", "all"]) {
        Ok(a) => a,
        Err(m) => return usage("db", &format!("{}\n{}", m, DB_USAGE)),
    };
    if a.pos.first().map(String::as_str) == Some("migrate") {
        return run_db_migrate(&a);
    }
    if a.pos.first().map(String::as_str) == Some("undo-migrate") {
        return run_db_restore(&a);
    }
    if a.pos.first().map(String::as_str) == Some("restore") {
        oslayer::errln!("wmv db: `db restore` is now `wmv db undo-migrate NAME --from DIR`");
        return 2;
    }
    if a.flag("dry-run") || a.flag("list-steps") || a.flag("all") {
        return fail("db", &format!("--dry-run, --all and --list-steps belong to `db migrate`\n{}", DB_USAGE));
    }
    if a.pos.first().map(String::as_str) == Some("api") {
        let r = (|| -> Result<(), String> {
            let name = a.pos.get(1).ok_or("name the database")?;
            let on = match a.pos.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(uerr("say `on` or `off`")),
            };
            let (sys, _) = open_system(&a, false)?;
            if !db::Paths::of(&a.data_dir().join(name)).data.exists() {
                return Err(format!("there is no database {} in {}", name, a.data_dir().display()));
            }
            sys.set_api_enabled(name, on, &actor(), "local")?;
            oslayer::outln!("API tokens in {} are {}", name, if on { "on" } else { "off (existing tokens stop working; they are kept)" });
            Ok(())
        })();
        return match r {
            Ok(()) => 0,
            Err(m) => fail_or_usage("db", &m),
        };
    }
    if a.pos.first().map(String::as_str) == Some("ai") {
        let r = (|| -> Result<(), String> {
            let name = a.pos.get(1).ok_or("name the database")?;
            let on = match a.pos.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(uerr("say `on` or `off`")),
            };
            let (sys, _) = open_system(&a, false)?;
            if !db::Paths::of(&a.data_dir().join(name)).data.exists() {
                return Err(format!("there is no database {} in {}", name, a.data_dir().display()));
            }
            sys.set_ai_enabled(name, on, &actor(), "local")?;
            oslayer::outln!("AI agents (MCP) in {} are {}", name, if on { "on" } else { "off" });
            Ok(())
        })();
        return match r {
            Ok(()) => 0,
            Err(m) => fail_or_usage("db", &m),
        };
    }
    if a.pos.first().map(String::as_str) == Some("check-ids") {
        let r = (|| -> Result<i32, String> {
            let name = a.pos.get(1).ok_or("name the database")?;
            let dir = a.data_dir();
            let paths = db::Paths::of(&dir.join(name));
            let database = match db::share::lookup(&paths.base) {
                Some(d) => d,
                None => {
                    if !paths.data.exists() {
                        return Err(format!("there is no database {} in {}", name, dir.display()));
                    }
                    let key = match resolve_master(a.opt("key-file"), &paths.base, false) {
                        Ok((k, _)) => k,
                        Err(first) => match resolve_master(a.opt("key-file"), &dir.join(auth::SYSTEM_NAME), false) {
                            Ok((k, _)) => k,
                            Err(_) => return Err(format!("master key file {}: {}", first.path.display(), first.reason)),
                        },
                    };
                    db::Database::open(&paths.base, &key).map_err(|e| e.to_string())?
                }
            };
            let problems = database.catalog().check_ids().map_err(|e| e.to_string())?;
            if problems.is_empty() {
                oslayer::outln!("{}: every record id is in NFC form and follows the id rules", name);
                return Ok(0);
            }
            for p in &problems {
                oslayer::outln!("{}", p);
            }
            oslayer::outln!("{} id(s) to look at; none was renamed (a record is found by either spelling; `wmv catalog rename-id` renames one)", problems.len());
            Ok(1)
        })();
        return match r {
            Ok(c) => c,
            Err(m) => fail_or_usage("db", &m),
        };
    }
    let (Some("create"), Some(name)) = (a.pos.first().map(String::as_str), a.pos.get(1)) else {
        oslayer::errln!("{}", DB_USAGE);
        return 2;
    };
    if a.pos.len() != 2 || !auth::valid_name(name) || name == auth::SYSTEM_NAME || !db::backup::names::valid_new_db_name(name) {
        return fail("db", "a database name has 1 to 64 characters: lower-case letters, digits, '_', '-' and '.'; `system` is taken, and a name cannot end in .prepared or hold .before-restore- (WebMV makes folders by those names beside a database)");
    }
    let dir = a.data_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail("db", &format!("{}: {}", dir.display(), master::reason(&e)));
    }
    let (key, source) = match resolve_master(a.opt("key-file"), &dir.join(auth::SYSTEM_NAME), true) {
        Ok(x) => x,
        Err(u) => return fail("db", &format!("master key file {}: {}", u.path.display(), u.reason)),
    };
    if let Source::Generated(p) = &source {
        oslayer::errln!("made master key file {} (a development convenience: keep it apart from the data)", p.display());
    }
    match db::Database::create_at(&dir.join(name), &key, master_generation_in_use(&dir, &key)) {
        Ok(d) => {
            oslayer::outln!("created database {}", name);
            // authz-b2 F2: a database made now inherits no administrator from an earlier one of the same name
            if System::exists(&a.data_dir()) {
                if let Ok((sys, _)) = open_system(&a, false) {
                    if let Err(e) = sys.clear_db_admin_name(name, &actor(), "local") {
                        oslayer::errln!("wmv db: could not clear the name {} from the db_admin lists: {}", name, e);
                    }
                }
            }
            first_backup(&a, &d);
            0
        }
        Err(e) => fail("db", &e.to_string()),
    }
}

/// The generation of the master key `key` as the system database's key file names it (a database made now is made under this master and
/// carries its number, rotation or no rotation: key-rotation-names.md N31); the first generation when there is no system database or its key
/// file is under another master.
fn master_generation_in_use(dir: &Path, key: &SecretKey) -> u32 {
    std::fs::read(db::Paths::of(&dir.join(auth::SYSTEM_NAME)).key)
        .ok()
        .and_then(|b| db::keyfile::header_of(&b))
        .filter(|(_, _, fp)| *fp == db::keyfile::fingerprint(key))
        .map_or(db::keyfile::MASTER_GEN, |(_, gen, _)| gen)
}

/// A new database gets its first backup when it is created (backup design 2), when there is a system database to hold
/// the settings and the audit entry and the nightly backup is on.  A failure is told, never fails the creation.
fn first_backup(a: &Args, d: &db::Database) {
    if !System::exists(&a.data_dir()) && crate::local::context_for(&a.data_dir()).is_none() {
        return;
    }
    let Ok((sys, _)) = open_system(a, false) else { return };
    if !sys.backup_settings().enabled {
        return;
    }
    match sys.backup_handle(d, &actor(), "local") {
        Ok(m) => oslayer::outln!("first backup of {}: {} (verified)", m.db, m.stamp),
        Err(e) => oslayer::errln!("wmv db: the first backup of {} was not made: {} (`wmv backup status` says what to do)", d.name(), e),
    }
}

fn parse_rights(list: &str) -> Result<Rights, String> {
    let mut v = Vec::new();
    for n in list.split(',').filter(|s| !s.is_empty()) {
        v.push(auth::Right::parse(n).ok_or_else(|| auth::Right::refuse(n))?);
    }
    Ok(Rights::of(&v))
}

fn run_user_inner(a: &Args) -> Result<(), String> {
    let cmd = a.pos.first().map(String::as_str).unwrap_or("");
    let name = a.pos.get(1).map(String::as_str).unwrap_or("");
    match cmd {
        "add" if a.flag("service") => {
            let owner = a.opt("owner").ok_or("a service user needs --owner PERSON: the person who answers for it")?;
            if a.flag("admin") || a.flag("generate-password") || a.flag("password-stdin") || a.flag("must-change") || a.opt("password-file").is_some() {
                return Err("a service user has no password, never holds the admin role and never signs in".into());
            }
            let (sys, _) = open_system(a, true)?;
            sys.add_service_user(name, a.opt("display").unwrap_or(""), owner, &actor())?;
            oslayer::outln!("created service user {} owned by {}; it has no password and never signs in", name, owner);
            oslayer::outln!("next: give it a grant (`wmv user grant`), turn on its api flag (`wmv user api {} on`), then make its token (`wmv token create --user {} ...`)", name, name);
        }
        "owner" => {
            let owner = a.pos.get(2).ok_or("name the new owner")?;
            let (sys, _) = open_system(a, false)?;
            sys.set_owner(name, owner, &actor(), "local")?;
            oslayer::outln!("{} is now owned by {}; if it was disabled, unlock it (`wmv user unlock {}`)", name, owner, name);
        }
        "api" => {
            let on = match a.pos.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(uerr("say `on` or `off`")),
            };
            let (sys, _) = open_system(a, false)?;
            sys.set_api(name, on, &actor())?;
            oslayer::outln!("api access of {} is {}", name, if on { "on" } else { "off (its existing tokens stop working; they are kept)" });
        }
        "add" => {
            if a.opt("owner").is_some() {
                return Err(format!("--owner names the person who answers for a service user: use it with --service. There is no owner account: give the admin role with --admin. {}", auth::ROLES));
            }
            let (sys, _) = open_system(a, true)?;
            let (pw, generated) = password_from(a, &sys)?;
            let must_change = generated || a.flag("must-change");
            sys.add_user(name, a.opt("display").unwrap_or(""), &pw, a.flag("admin"), must_change, &actor())?;
            oslayer::outln!("created user {}{}", name, if a.flag("admin") { " with the admin role (the admin password and the second factor are set at the first sign-in)" } else { "" });
            if generated {
                oslayer::outln!("one-time password: {}", pw);
                oslayer::outln!("it is shown only now; it must be changed at the first sign-in");
            }
        }
        "passwd" => {
            let (sys, _) = open_system(a, false)?;
            let (pw, generated) = password_from(a, &sys)?;
            sys.set_password(name, &pw, generated || a.flag("must-change"), &actor())?;
            oslayer::outln!("changed the password of {}", name);
            if generated {
                oslayer::outln!("one-time password: {}", pw);
            }
        }
        "tier" => return Err(uerr("`user tier` is retired: it is `wmv user role NAME developer|user --db DB` (the role in one database) or `wmv user role NAME admin|none`")),
        "role" if a.pos.len() >= 4 => return Err(uerr(format!("the form `user role NAME DB ROLE` is retired: write `wmv user role {} {} --db {}`", name, a.pos[3], a.pos[2]))),
        "role" if a.opt("db").is_some() => {
            // The role in one database, `wmv user role NAME developer|user --db DB`: an existing grant keeps its files, encrypted
            // fields and os; with none, the grant is the role alone.
            let db_name = a.opt("db").unwrap_or("");
            let role = a.pos.get(2).ok_or_else(|| uerr("name the role: developer or user"))?;
            if role == "none" || role == "admin" || !matches!(role.as_str(), "developer" | "user") {
                return Err(format!("\"{}\" is not a role in a database. A database is given developer or user: `wmv user role {} developer|user --db {}` ({}).", role, name, db_name, auth::ROLES));
            }
            let (sys, _) = open_system_with(a, false, true)?;
            let level = Level::check_role(role)?;
            if !db::Paths::of(&a.data_dir().join(db_name)).data.exists() {
                return Err(format!("There is no database {} in {}. Name an existing one.", db_name, a.data_dir().display()));
            }
            let user = sys.user(name)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", name))?;
            let mut g = user.grants.get(db_name).cloned().unwrap_or_else(|| Grant::new(level));
            g.set_own_level(level);
            sys.set_grant(name, db_name, Some(g), &actor())?;
            oslayer::outln!("{} is {} of {}", name, level.name(), db_name);
        }
        "role" => {
            let (sys, _) = open_system_with(a, false, true)?;
            let admin = match a.pos.get(2).map(String::as_str) {
                Some("admin") => true,
                Some("none") => false,
                Some(other) => return Err(format!("\"{}\" is not a role to give to a person as a whole. Say `admin` or `none`; for the role in one database say `wmv user role NAME developer|user --db DB`. {}", other, auth::ROLES)),
                None => return Err(uerr("Say `admin` or `none`, or a role in a database: `wmv user role NAME developer|user --db DB`.")),
            };
            use std::os::unix::fs::MetadataExt;
            let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
            let (old, new) = sys.set_admin_privileges(name, if admin { auth::AdminSet::FULL } else { auth::AdminSet::NONE }, &actor(), "local", "local", uid)?;
            let _ = sys.audit_note(&actor(), "local", journal::audit::Action::PermissionChange, journal::audit::Outcome::Success, name, &auth::Note::new("user.role", if admin { "admin role given" } else { "admin role taken" }).b("admin", admin));
            // W14, W17: a local change is told to every usable holder
            if old != new {
                for h in sys.usable_holders().unwrap_or_default() {
                    let _ = sys.credential_notice(&h, &format!("the admin privileges of {} were changed at the machine", name), "local administration");
                }
            }
            if admin {
                oslayer::outln!("{} holds the admin role; the admin password and the second factor are set at the next sign-in", name);
            } else {
                oslayer::outln!("{} no longer holds the admin role (the admin password is forgotten)", name);
            }
        }
        "admin" => {
            // authz-b1 B11, B13: local administration - not limited by "no self-widening" (root acts as the local actor, not as the
            // person), still guarded: the last usable holder of admin_grants_admin is never taken away
            let set = if a.flag("all") {
                auth::AdminSet::FULL
            } else if a.flag("none") {
                auth::AdminSet::NONE
            } else if let Some(list) = a.opt("privileges") {
                auth::AdminSet::from_names(list.split(',').map(str::trim).filter(|s| !s.is_empty())).map_err(|bad| {
                    format!("admin.privilege_unknown: {} is not an admin privilege. The privileges are: {}.", bad, auth::AdminPrivilege::ALL.map(|p| p.name()).join(", "))
                })?
            } else {
                return Err(uerr("say what to give: --privileges a,b,c | --all | --none"));
            };
            let (sys, _) = open_system_with(a, false, true)?;
            use std::os::unix::fs::MetadataExt;
            let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
            let (old, new) = sys.set_admin_privileges(name, set, &actor(), "local", "local", uid)?;
            // W14, W17: a local change is told to every usable holder
            if old != new {
                for h in sys.usable_holders().unwrap_or_default() {
                    let _ = sys.credential_notice(&h, &format!("the admin privileges of {} were changed at the machine", name), "local administration");
                }
            }
            oslayer::outln!("{} now holds: {} ({})", name, if new.is_empty() { "no admin privilege".to_string() } else { new.names().join(", ") }, new.preset_name());
        }
        "admin-password-reset" => {
            let (sys, _) = open_system_with(a, false, true)?;
            sys.reset_admin_password(name, &actor())?;
            oslayer::outln!("the admin password of {} is forgotten; a new one is set at the next sign-in (after the sign-in password and the second factor)", name);
        }
        "remove" => {
            let (sys, _) = open_system_with(a, false, true)?;
            let owned = sys.service_users_of(name)?;
            let n = sys.remove_user(name, &actor(), "local")?;
            oslayer::outln!("removed {} ({} tokens revoked); the record stays so the audit trail still names it", name, n);
            for s in owned {
                oslayer::outln!("service user {} (owned by {}) is disabled with it; hand it to another person (`wmv user owner {} PERSON`) and unlock it to use it again", s, name, s);
            }
        }
        "lock" | "unlock" => {
            let (sys, _) = open_system(a, false)?;
            sys.set_locked(name, cmd == "lock", &actor())?;
            oslayer::outln!("{}ed {}", cmd, name);
            if cmd == "lock" {
                for s in sys.service_users_of(name)? {
                    oslayer::outln!("service user {} (owned by {}) is disabled with it; hand it to another person (`wmv user owner {} PERSON`) and unlock it to use it again", s, name, s);
                }
            }
        }
        "totp" => {
            let (sys, _) = open_system(a, false)?;
            sys.user(name)?.ok_or_else(|| format!("no user {}", name))?;
            let secret = System::new_totp_secret();
            let b32 = sys.set_totp(name, &secret, &actor())?;
            oslayer::outln!("secret: {}", b32);
            oslayer::outln!("uri: otpauth://totp/WebMV:{}?secret={}&issuer=WebMV&algorithm=SHA1&digits=6&period=30", name, b32);
        }
        "ai" => {
            let on = match a.pos.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(uerr("say `on` or `off`")),
            };
            let (sys, _) = open_system(a, false)?;
            sys.set_ai(name, on, &actor())?;
            oslayer::outln!("ai access of {} is {}", name, if on { "on" } else { "off" });
        }
        "grant" => {
            if a.pos.len() >= 3 {
                return Err(uerr(format!("the form `user grant NAME DB ROLE` is retired: give the role with `wmv user role {} ROLE --db {}`, then narrow it with `wmv user grant {} --db {} --file FILE=read,...`", name, a.pos[2], name, a.pos[2])));
            }
            let db_name = a.opt("db").ok_or_else(|| uerr("name the database with --db DB"))?;
            let (sys, _) = open_system_with(a, false, true)?;
            if !db::Paths::of(&a.data_dir().join(db_name)).data.exists() {
                return Err(format!("there is no database {} in {}", db_name, a.data_dir().display()));
            }
            // a grant narrows the role the person has in the database: with none there is nothing to narrow
            let user = sys.user(name)?.ok_or_else(|| format!("There is no user {}. Name an existing user.", name))?;
            let Some(existing) = user.grants.get(db_name).cloned() else {
                return Err(format!("{} has no role in {}: give one first with `wmv user role {} developer|user --db {}`", name, db_name, name, db_name));
            };
            let level = existing.own_level();
            let role = level.name();
            let mut g = Grant::new(level);
            for f in a.opts.get("file").into_iter().flatten() {
                let (file, rights) = f.split_once('=').ok_or("--file is FILE=right,right")?;
                g.files.insert(file.to_string(), parse_rights(rights)?);
            }
            // `--decrypt FILE=FIELD,FIELD`: the encrypted fields are named by FIELD NAME (a grant stores their positions)
            let mut dec: BTreeMap<String, Vec<u32>> = BTreeMap::new();
            for d in a.opts.get("decrypt").into_iter().flatten() {
                let (file, names) = d.split_once('=').ok_or("--decrypt is FILE=FIELD,FIELD: name the file and the fields to read in clear.")?;
                let dbase = sys.open_database(db_name)?.ok_or_else(|| format!("there is no database {} in {}", db_name, a.data_dir().display()))?;
                let state = dbase.catalog().state();
                let def = state.files.get(file).and_then(|m| m.def.as_ref()).ok_or_else(|| format!("The file {} has no described fields, so there is no field to name. Describe the fields first.", file))?;
                let mut v = Vec::new();
                for n in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    let f = def.field(n).ok_or_else(|| format!("The file {} has no field {}. Name a field of the file; --decrypt takes field names, not numbers.", file, n))?;
                    v.push(f.pos);
                }
                dec.insert(file.to_string(), v);
            }
            g.decrypt = dec;
            g.os = a.flag("os");
            // authz-b2 B2-15: the deployer's right (a developer's grant only; refused on a user-level grant by check_defaults)
            g.promote = a.flag("promote");
            // the roles held, and the rights on every other file and program (RIGHTS is a comma list, or `none`); a grant rebuilt from its flags
            // carries what the flags say, today's rule applied to them where they say nothing (authz-a X1), and always both defaults (Y2)
            g.set_roles(a.opts.get("role").cloned().unwrap_or_default());
            let (mut df, mut dp) = g.defaults();
            let rights_list = |s: &str| if s == "none" { Ok(Rights::NONE) } else { parse_rights(s) };
            if let Some(s) = a.opt("default-files") {
                df = rights_list(s)?;
            }
            if let Some(s) = a.opt("default-programs") {
                dp = rights_list(s)?;
            }
            g.set_defaults(df, dp);
            sys.check_grant_roles(&g, db_name).map_err(|r| r.detail)?;
            auth::rights::check_defaults(&g).map_err(|r| r.detail)?;
            // what the change takes away: told, and refused without --allow-lost (a tightening for operators, authz-a C4)
            let diff = auth::rights::diff_named(Some(&sys.grant_effective(&existing, db_name)), Some(&sys.grant_effective(&g, db_name)), &|_| false, &sys.field_namer(db_name));
            // today's flags (--file, --decrypt, --os) replace as they always did, and the losses are told on stderr; a new flag, or a stored grant an old
            // client could not have written, follows C4: refused unless --allow-lost (C45 2, 3)
            let new_flags = a.opt("default-files").is_some() || a.opt("default-programs").is_some() || a.opts.contains_key("role") || a.flag("allow-lost");
            let old_contract = !new_flags && !existing.beyond_old_shape();
            if !diff.nothing_lost() {
                if old_contract {
                    oslayer::errln!("wmv user: this takes rights away: {}.", diff.lost_words());
                } else if !a.flag("allow-lost") {
                    return Err(format!("this takes rights away: {}. Say --allow-lost to make the change anyway.", diff.lost_words()));
                }
            }
            sys.set_grant(name, db_name, Some(g), &actor())?;
            oslayer::outln!("{} is {} of {}{}", name, role, db_name, if a.flag("os") { " with the os grant (programs an administrator trusted may reach the operating system, in their trusted paths)" } else { "" });
        }
        // authz-b2 B2-2: `wmv user db-admin NAME --db DB --give | --take` (local administration: no step-up, no typed name; audited)
        "db-admin" => {
            let db_name = a.opt("db").ok_or_else(|| uerr("name the database with --db DB"))?;
            let give = match (a.flag("give"), a.flag("take")) {
                (true, false) => true,
                (false, true) => false,
                _ => return Err(uerr("say --give or --take (one of them)")),
            };
            let (sys, _) = open_system_with(a, false, true)?;
            if !db::Paths::of(&a.data_dir().join(db_name)).data.exists() {
                return Err(format!("there is no database {} in {}", db_name, a.data_dir().display()));
            }
            if !give && !sys.user(name)?.is_some_and(|u| u.db_admin.contains(db_name)) {
                return Err(format!("{} does not administer {}", name, db_name));
            }
            let changed = sys.set_db_admin(name, db_name, give, &actor(), "local")?;
            oslayer::outln!("{}", match (give, changed) {
                (true, true) => format!("{} administers {} now", name, db_name),
                (true, false) => format!("{} administered {} already", name, db_name),
                (false, _) => format!("{} does not administer {} any more", name, db_name),
            });
        }
        "revoke" => {
            let (sys, _) = open_system_with(a, false, true)?;
            let db_name = a.opt("db").ok_or_else(|| uerr("name the database with --db DB"))?;
            sys.set_grant(name, db_name, None, &actor())?;
            oslayer::outln!("{} has no grant in {} any more", name, db_name);
        }
        "list" => {
            let json = json_format(a)?;
            let (sys, _) = open_system_with(a, false, true)?;
            if json {
                let items: Vec<text::json::Json> = sys
                    .users()?
                    .iter()
                    .map(|u| {
                        let grants: Vec<text::json::Json> = u.grants.iter().map(|(d, g)| auth::jx::obj(vec![("db", auth::jx::s(d)), ("role", auth::jx::s(sys.level_in(u, d).unwrap_or(g.own_level()).name())), ("preset", auth::jx::s(g.preset()))])).collect();
                        auth::jx::obj(vec![
                            ("name", auth::jx::s(&u.name)),
                            ("state", auth::jx::s(u.state.name())),
                            ("admin", text::json::Json::Bool(u.admin)),
                            ("admin_privileges", auth::jx::arr_s(u.admin_privileges.names())),
                            ("db_admin", auth::jx::arr_s(u.db_admin.iter().map(|s| s.as_str()))),
                            ("totp", text::json::Json::Bool(u.totp.is_some())),
                            ("grants", text::json::Json::Arr(grants)),
                            ("kind", auth::jx::s(u.kind())),
                            ("owner", u.owner.as_deref().map_or(text::json::Json::Null, auth::jx::s)),
                            ("api", text::json::Json::Bool(u.api)),
                        ])
                    })
                    .collect();
                oslayer::outln!("{}", items_json(items));
                return Ok(());
            }
            for u in sys.users()? {
                // a grant that names files says so: `main=user (only CUSTOMERS (read))`
                let grants: Vec<String> = u
                    .grants
                    .iter()
                    .map(|(d, g)| {
                        let level = sys.level_in(&u, d).unwrap_or(g.own_level());
                        match auth::model::narrowing_words(&g.files) {
                            Some(n) => format!("{}={} ({})", d, level.name(), n),
                            None => format!("{}={}", d, level.name()),
                        }
                    })
                    .collect();
                let admin = match (u.admin, u.admin_hash.is_some()) {
                    (true, true) => "admin",
                    (true, false) => "admin(no-admin-password)",
                    _ => "-",
                };
                // The last three columns: the kind, the owner of a service user ("-" for a person) and the api flag.
                oslayer::outln!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", u.name, u.state.name(), admin, if u.totp.is_some() { "totp" } else { "no-totp" }, grants.join(","), u.kind(), u.owner.as_deref().unwrap_or("-"), if u.api { "api" } else { "no-api" });
                for r in &u.retired {
                    oslayer::errln!("retired role: {}", r);
                }
            }
        }
        _ => return Err(uerr(format!("unknown subcommand\n{}", USER_USAGE))),
    }
    Ok(())
}

pub fn run_user(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(
        raw,
        &["data-dir", "key-file", "display", "password-file", "file", "decrypt", "owner", "db", "format", "role", "default-files", "default-programs", "privileges"],
        &["admin", "service", "generate-password", "password-stdin", "must-change", "os", "allow-lost", "all", "none", "promote", "give", "take"],
    ) {
        Ok(a) => a,
        Err(m) => return usage("user",&format!("{}\n{}", m, USER_USAGE)),
    };
    match run_user_inner(&a) {
        Ok(()) => 0,
        Err(m) => fail_or_usage("user", &m),
    }
}

fn run_token_inner(a: &Args) -> Result<(), String> {
    let (sys, _) = open_system_with(a, false, true)?;
    match a.pos.first().map(String::as_str).unwrap_or("") {
        "create" => {
            let need = |n: &str| a.opt(n).ok_or_else(|| uerr(format!("--{} is required", n)));
            let role = Level::check_role(need("role")?)?;
            let days: u64 = a.opt("days").unwrap_or("90").parse().map_err(|_| "--days is a number")?;
            // A person's token lasts up to a year, a service user's up to two.
            let max = sys.user(need("user")?)?.map_or(auth::TOKEN_MAX_DAYS, |u| u.max_token_days());
            if !(1..=max).contains(&days) {
                return Err(format!("--days is 1 to {}", max));
            }
            let expires = http::timefmt::now_ms() + days * 86_400_000;
            let wanted: Vec<String> = a.opt("scopes").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
            let (t, text) = sys.create_token(need("user")?, need("db")?, role, &wanted, a.opt("name").unwrap_or(""), expires, &actor(), "local")?;
            oslayer::outln!("{}", text);
            oslayer::errln!("token {} created for {} on {} as {} with scopes {}; it is shown only now and expires {}", t.id, t.user, t.db, t.role.name(), t.scopes.join(","), http::timefmt::iso8601(t.expires));
        }
        "revoke" => {
            let id = a.pos.get(1).ok_or_else(|| uerr("name the token id"))?;
            sys.revoke_token(id, &actor(), "local")?;
            oslayer::outln!("revoked token {}", id);
        }
        "list" => {
            if json_format(a)? {
                let items: Vec<text::json::Json> = sys
                    .tokens()?
                    .iter()
                    .map(|t| {
                        auth::jx::obj(vec![
                            ("id", auth::jx::s(&t.id)),
                            ("user", auth::jx::s(&t.user)),
                            ("db", auth::jx::s(&t.db)),
                            ("role", auth::jx::s(t.role.name())),
                            ("expires_at", auth::jx::s(&http::timefmt::iso8601(t.expires))),
                            ("state", auth::jx::s(if t.revoked { "revoked" } else { "active" })),
                            ("scopes", auth::jx::arr_s(t.scopes.iter().map(|s| s.as_str()))),
                        ])
                    })
                    .collect();
                oslayer::outln!("{}", items_json(items));
                return Ok(());
            }
            for t in sys.tokens()? {
                oslayer::outln!("{}\t{}\t{}\t{}\t{}\t{}\t{}", t.id, t.user, t.db, t.role.name(), http::timefmt::iso8601(t.expires), if t.revoked { "revoked" } else { "active" }, t.scopes.join(","));
            }
        }
        _ => return Err(uerr(format!("unknown subcommand\n{}", TOKEN_USAGE))),
    }
    Ok(())
}

pub fn run_token(raw: &[Vec<u8>]) -> i32 {
    match Args::parse(raw, &["data-dir", "key-file", "user", "db", "role", "name", "days", "scopes", "format"], &[]) {
        Ok(a) => match run_token_inner(&a) {
            Ok(()) => 0,
            Err(m) => fail_or_usage("token", &m),
        },
        Err(m) => usage("token", &format!("{}\n{}", m, TOKEN_USAGE)),
    }
}

/// For the tests: the path of a database in a data directory.
pub fn db_base(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// Section 13 item 9: root's commands on an installed machine with the service stopped read the sealed credential.
#[cfg(all(test, debug_assertions))]
mod installed_master_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn root_with_no_server_unseals_the_installed_credential_and_adds_the_incoming_one() {
        let _seams = crate::kitcli::SEAM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = PathBuf::from(format!("/home/don/vs/r1f5-t{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("etc/credstore.encrypted")).unwrap();
        std::fs::create_dir_all(dir.join("etc/systemd/system")).unwrap();
        // a stand-in for `systemd-creds decrypt`: prints the file
        let creds = dir.join("creds.sh");
        std::fs::write(&creds, "#!/bin/sh\nfor a; do case \"$a\" in decrypt|--name=*|-) ;; *) in=\"$a\" ;; esac; done\ncat \"$in\"\n").unwrap();
        std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("WMV_SYSTEMD_CREDS", &creds);
        std::env::set_var("WMV_INSTALL_ROOT", &dir);
        let hex = |k: &SecretKey| format!("{}\n", crypto::to_hex(k.as_bytes()));
        let (cur, nxt) = (dir.join("etc/credstore.encrypted/wmv.master"), dir.join("etc/credstore.encrypted/wmv.master.next"));
        let (m1, m2) = (SecretKey::generate(), SecretKey::generate());
        let data = dir.join("data");
        let base = data.join(auth::SYSTEM_NAME);

        // no unit: not an installed machine, today's behaviour (the development key file is missing)
        std::fs::write(&cur, hex(&m1)).unwrap();
        assert!(resolve_master(None, &base, false).is_err());

        // the installed form: the credential's key, found with no file path
        std::fs::write(dir.join("etc/systemd/system/wmv.service"), "[Service]\n").unwrap();
        let (k, source) = resolve_master(None, &base, false).unwrap();
        assert!(crypto::ct_eq(k.as_bytes(), m1.as_bytes()));
        assert!(matches!(&source, Source::Option(p) if p.as_os_str().is_empty()), "no file holds it: nothing is tidied through it");
        let (_, all) = masters_for(&data, &source, k.clone());
        assert_eq!(all.len(), 1, "no incoming key yet");

        // `wmv.master.next` joins the masters when present
        std::fs::write(&nxt, hex(&m2)).unwrap();
        let (_, all) = masters_for(&data, &source, k.clone());
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|x| crypto::ct_eq(x.as_bytes(), m2.as_bytes())));

        // the system database whose key file is sealed under the incoming key opens with the right master chosen
        drop(System::create(&data, &m2, auth::Config { moderate_hash: false, ..auth::Config::default() }).unwrap());
        db::share::forget_dir(&data);
        let (chosen, all) = masters_for(&data, &source, k.clone());
        assert!(crypto::ct_eq(chosen.as_bytes(), m2.as_bytes()) && all.len() == 2);

        // item 11: the hook the binary installs for `db::master::resolve` answers the same key
        let hooked = installed_master().expect("installed").unwrap().0;
        assert!(crypto::ct_eq(hooked.as_bytes(), m1.as_bytes()));

        // a named key file keeps the old way (the named file is the one reported)
        let named = resolve_master(Some("/home/don/vs/r1f5-none/key"), &base, false).unwrap_err();
        assert!(named.path.ends_with("r1f5-none/key"));

        // nothing was written in the clear beside the credentials
        assert!(!dir.join("data").join("wmv.master").exists());

        // a non-root caller is refused, naming sudo, and nothing is opened
        let refused = resolve_installed(false).err().expect("refused");
        assert!(refused.reason.contains("sudo") && refused.path.ends_with("wmv.master"), "{}", refused.reason);

        for v in ["WMV_SYSTEMD_CREDS", "WMV_INSTALL_ROOT"] {
            std::env::remove_var(v);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Section 13 item 12: what root makes in an installed data directory is given to the directory's owner.
#[cfg(test)]
mod ownership_tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn only_root_in_a_data_directory_owned_by_another_user_gives_files_away() {
        let dir = PathBuf::from(format!("/home/don/vs/r1f5-own{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("backups/main/20261130-000000")).unwrap();
        std::fs::write(dir.join("backups/main/20261130-000000/MANIFEST"), "x").unwrap();
        std::fs::write(dir.join("rold.wmv"), "x").unwrap();
        let m = std::fs::metadata(&dir).unwrap();
        // not root: nothing to give; root with the directory owned by root (a development run): nothing either
        assert_eq!(data_owner_to_give(&dir, Some(m.uid().max(1))), None);
        assert_eq!(data_owner_to_give(&dir, None), None);
        // root, directory owned by this (non-root) user: gives to that user and group
        if m.uid() != 0 {
            assert_eq!(data_owner_to_give(&dir, Some(0)), Some((m.uid(), m.gid())));
        }
        // everything already belongs to them: no change, modes untouched
        assert_eq!(give_tree_to(&dir, m.uid(), m.gid()), 0);
        // running as root, a file root made (here: another owner) is given to the directory's owner
        if oslayer::effective_uid() == Some(0) {
            std::os::unix::fs::lchown(dir.join("rold.wmv"), Some(0), Some(0)).unwrap();
            std::os::unix::fs::lchown(dir.join("backups/main"), Some(0), Some(0)).unwrap();
            assert_eq!(give_tree_to(&dir, 4242, 4242), 6);
            assert_eq!(std::fs::metadata(dir.join("rold.wmv")).unwrap().uid(), 4242);
        }
        // the data directory a command line names
        let a = |v: &[&str]| v.iter().map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>();
        assert_eq!(data_dir_of_args(&a(&["backup", "restore", "--data-dir", "/x/d"])), PathBuf::from("/x/d"));
        assert_eq!(data_dir_of_args(&a(&["user", "--data-dir=/y"])), PathBuf::from("/y"));
        assert_eq!(data_dir_of_args(&a(&["user"])), PathBuf::from(DEFAULT_DATA_DIR));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod next_key_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_key(p: &Path, k: &SecretKey) {
        std::fs::write(p, format!("{}\n", crypto::to_hex(k.as_bytes()))).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn age(p: &Path, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs)).unwrap();
    }

    fn args(dir: &Path, f: &Path) -> Args {
        let mut a = Args { pos: Vec::new(), opts: HashMap::new(), flags: HashSet::new() };
        a.opts.insert("data-dir".into(), vec![dir.display().to_string()]);
        a.opts.insert("key-file".into(), vec![f.display().to_string()]);
        a
    }

    fn cfg() -> auth::Config {
        auth::Config { moderate_hash: false, ..auth::Config::default() }
    }

    /// An installation under `m1` (a `main` database too); the key folder is made, `F` and `F.next` are the caller's.
    fn installation(tag: &str) -> (PathBuf, PathBuf, SecretKey) {
        let root = std::env::temp_dir().join(format!("wmv-nk-{}-{}", tag, std::process::id()));
        let _ = db::backup::make::remove_tree(&root);
        let (dir, keys) = (root.join("data"), root.join("keys"));
        std::fs::create_dir_all(&keys).unwrap();
        let m1 = SecretKey::generate();
        let sys = System::create(&dir, &m1, cfg()).unwrap();
        drop(db::Database::create(&dir.join("main"), &m1).unwrap());
        drop(sys);
        db::share::forget_dir(&dir);
        (dir, keys, m1)
    }

    /// Section 13 item 10: an unclaimed `F.next` kept only for being under 20 seconds old is looked at again when it has turned 20, and
    /// goes through the same guard (a `F.next` that a key file is sealed under stays).
    #[test]
    fn a_young_unclaimed_incoming_key_is_looked_at_again_when_it_has_turned_twenty_seconds_old() {
        let (dir, keys, m1) = installation("young");
        let (f, next) = (keys.join("master.key"), keys.join("master.key.next"));
        write_key(&f, &m1);
        write_key(&next, &SecretKey::generate());
        let sys = System::open(&dir, &m1, cfg()).unwrap();
        let source = Source::Option(f.clone());
        // young: kept now, and the second look is asked for, no later than 21 seconds from its making
        let young = tidy_next(&dir, &source, &sys).expect("a second look is asked for");
        assert!(next.exists() && young.1 == next && young.2 >= 1 && young.2 <= 21);
        look_again_at_next(&dir, &f, &next, &sys);
        assert!(!next.exists(), "nothing names it: removed by the second look");
        // aged by its mtime: the first look removes it at once and asks for no second
        write_key(&next, &SecretKey::generate());
        age(&next, 30);
        assert!(tidy_next(&dir, &source, &sys).is_none() && !next.exists());
        // the guard still holds at the second look: an incoming key the system's key files are sealed under stays
        write_key(&f, &SecretKey::generate());
        write_key(&next, &m1);
        assert!(tidy_next(&dir, &source, &sys).is_some());
        age(&next, 30);
        look_again_at_next(&dir, &f, &next, &sys);
        assert!(next.exists(), "a key file is sealed under it");
        drop(sys);
        let _ = db::backup::make::remove_tree(dir.parent().unwrap());
    }

    /// Section 13 item 13: `F.next.new` (a kill inside `write_key_file`) is tidied as an unclaimed `F.next`.
    #[test]
    fn a_leftover_temporary_incoming_key_is_tidied_like_an_unclaimed_incoming_key() {
        let (dir, keys, m1) = installation("stray-new");
        let f = keys.join("master.key");
        let stray = keys.join("master.key.next.new");
        write_key(&f, &m1);
        write_key(&stray, &SecretKey::generate());
        let sys = System::open(&dir, &m1, cfg()).unwrap();
        let source = Source::Option(f.clone());
        // young: kept, a second look asked for; the second look removes it
        let young = tidy_stray_new(&dir, &source, &sys).expect("a second look is asked for");
        assert!(stray.exists() && young.1 == stray);
        look_again_at_next(&dir, &f, &stray, &sys);
        assert!(!stray.exists());
        // older than 20 seconds: removed at once
        write_key(&stray, &SecretKey::generate());
        age(&stray, 30);
        assert!(tidy_stray_new(&dir, &source, &sys).is_none() && !stray.exists());
        // the guard: a key file sealed under it keeps it
        write_key(&f, &SecretKey::generate());
        write_key(&stray, &m1);
        age(&stray, 30);
        assert!(tidy_stray_new(&dir, &source, &sys).is_none() && stray.exists(), "a key file is sealed under it");
        // a damaged (partial) one: kept while young, removed once older than 20 seconds
        std::fs::write(&stray, "partial\n").unwrap();
        std::fs::set_permissions(&stray, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(tidy_stray_new(&dir, &source, &sys).is_some() || stray.exists(), "young: not touched");
        assert!(stray.exists());
        age(&stray, 30);
        assert!(tidy_stray_new(&dir, &source, &sys).is_none() && !stray.exists(), "damaged and old: removed");
        drop(sys);
        let _ = db::backup::make::remove_tree(dir.parent().unwrap());
    }

    /// The black-box case (section 12 item 1): `F` replaced by a random key while every key file is sealed under the master in `F.next`,
    /// its mtime 120 s back: any command that opens the data leaves `F.next` as it was, and says so.
    #[test]
    fn a_replaced_key_file_with_every_key_file_under_the_incoming_key_leaves_it_byte_for_byte_after_a_start() {
        let (dir, keys, m1) = installation("blackbox");
        let (f, next) = (keys.join("master.key"), keys.join("master.key.next"));
        write_key(&f, &SecretKey::generate());
        write_key(&next, &m1);
        age(&next, 120);
        let before = std::fs::read(&next).unwrap();
        oslayer::capture::begin(Vec::new(), "test");
        let opened = open_system(&args(&dir, &f), false);
        let (_, err) = oslayer::capture::end();
        assert!(opened.is_ok(), "the data opens with the master in F.next");
        drop(opened);
        assert_eq!(std::fs::read(&next).unwrap(), before, "F.next survives byte for byte");
        let said = String::from_utf8_lossy(&err).to_string();
        assert!(said.contains("master.key.next") && said.contains("wmv key status"), "{}", said);
        let _ = db::backup::make::remove_tree(dir.parent().unwrap());
    }

    /// The kill test's other half: an unclaimed `F.next` that nothing names is still removed after 20 s, and kept before.
    #[test]
    fn an_unclaimed_incoming_key_that_nothing_names_is_still_removed_after_twenty_seconds_and_not_before() {
        let (dir, keys, m1) = installation("stray");
        let (f, next) = (keys.join("master.key"), keys.join("master.key.next"));
        write_key(&f, &m1);
        write_key(&next, &SecretKey::generate());
        drop(open_system(&args(&dir, &f), false).unwrap());
        assert!(next.exists(), "a fresh one may be a command between writing it and journaling the start");
        age(&next, 120);
        drop(open_system(&args(&dir, &f), false).unwrap());
        assert!(!next.exists(), "nothing names it: removed");
        // a damaged one is evidence: never removed
        std::fs::write(&next, "damaged\n").unwrap();
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o600)).unwrap();
        age(&next, 120);
        drop(open_system(&args(&dir, &f), false).unwrap());
        assert!(next.exists(), "a damaged incoming key is never removed");
        let _ = db::backup::make::remove_tree(dir.parent().unwrap());
    }

    /// Section 12 item 3: in `removing`, `F.next` goes over `F` and the record finishes only when it IS the new key.
    #[test]
    fn the_removing_branch_renames_and_finishes_only_for_the_new_key() {
        let (dir, keys, m1) = installation("removing");
        let (f, next) = (keys.join("master.key"), keys.join("master.key.next"));
        write_key(&f, &m1);
        let m2 = SecretKey::generate();
        let sys = System::open(&dir, &m1, cfg()).unwrap();
        sys.rotation_begin("routine", sys.rotation_next_generation(), &auth::rotation::id_text(&m2), None, "t", "local").unwrap();
        let masters = [m1.clone(), m2.clone()];
        let sys = match auth::rotation::drive(&dir, sys, m1.clone(), &masters, &cfg()).unwrap() {
            auth::rotation::Driven::Moved(s, _) => s,
            _ => panic!("the rotation did not move"),
        };
        assert_eq!(sys.rotation_active().map(|r| r.state), Some("removing".to_string()));
        let source = Source::Option(f.clone());
        // a key that is not the new one: nothing is renamed, nothing finishes
        write_key(&next, &SecretKey::generate());
        tidy_next(&dir, &source, &sys);
        assert_eq!(sys.rotation_active().map(|r| r.state), Some("removing".to_string()), "not finished");
        assert!(next.exists() && auth::rotation::key_file_is(&f, &auth::rotation::id_text(&m1)), "F untouched, F.next kept");
        // the new key: renamed over F, finished
        write_key(&next, &m2);
        tidy_next(&dir, &source, &sys);
        assert!(!next.exists() && auth::rotation::key_file_is(&f, &auth::rotation::id_text(&m2)));
        assert!(sys.rotation_active().is_none(), "finished");
        drop(sys);
        let _ = db::backup::make::remove_tree(dir.parent().unwrap());
    }
}
