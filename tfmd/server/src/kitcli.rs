// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The recovery key and the recovery kit on the command line (backups stage 5; `cleanroom/shared/backup-stage5-names.md`):
//! `wmv backup kit [--out FILE | --verify [--mark-kept]]`, `wmv key restore --recovery-key-stdin` and
//! `wmv install --restore DIR --recovery-key-stdin` (the development form).
//!
//! THESE COMMANDS RUN IN THEIR OWN PROCESS, ALWAYS - never inside the running server, never over the administration socket (the
//! key does not cross it).  The server is told only what the table allows: the key's id, its generation, where the kit went, and
//! for `--mark-kept` a one-time proof that is no key and no hash a person could try offline (`backupcli`'s hidden `kit-note`).
//! Every verb that holds a key hardens the process first (`oslayer::secret::harden`), reads the typed key unbuffered into one
//! fixed 257-byte buffer that is wiped after use, and never prints, logs or stores any part of it.

use crate::admin::{fail, json_format, resolve_master, uerr, usage, Args};
use auth::jx::{self, Get};
use auth::System;
use crypto::SecretKey;
use db::recovery::{self, Printed, Secret};
use db::recoveryin::{read_key, Got};
use oslayer::secret;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use text::json::Json;

const KIT_USAGE: &str = "Usage:
  wmv backup kit                          show the recovery key on this terminal (a terminal is needed: the key is not data)
  wmv backup kit --out FILE [--format json|text]
                                           write the recovery kit to a NEW file (never over a file or a link, never inside the data
                                           directory or the backups; mode 0600, except at the kit level stick - the delivered one - where any
                                           storage off this machine is allowed: whoever can read that storage can read every backup)
  wmv backup kit --out FILE --passphrase [--format json|text]
                                           the same kit as a SEALED file: Argon2id and XChaCha20-Poly1305 under a passphrase (at least 15
                                           characters; asked twice at a terminal, one line from a pipe; never an option). A passphrase
                                           lost is a kit lost
  wmv backup kit --verify [--kit-file FILE] [--mark-kept] [--format json|text]
                                           type the key back (one line on standard input, or group by group at a terminal), or with
                                           --kit-file open a sealed kit file (the passphrase is read once), and say whether it is this
                                           installation's master key; --mark-kept records the kit as kept (a typed key; a sealed file only at the kit level `passphrase`, typed at a terminal)
The recovery key opens the master key: with any backup it opens everything, encrypted fields included. It is 25 characters in 5 groups of
5, shown as you type it. It is never an option, an argument or an environment variable. Every command takes [--data-dir DIR] [--key-file FILE].";

const KEY_USAGE: &str = "Usage:
  wmv key status [--format json|text]
                                           the master key's generation and id, the recovery kit, a rotation running, each database's
                                           generations and the kits no longer in use; read only, with or without the server running
  wmv key rotate [--format json|text]     a NEW master key for everything: every key file is sealed again under it, the server stops and
                                           starts once, the recovery kit you hold keeps opening every backup, old and new. Type ROTATE
                                           when asked (at a terminal, or as the first line of standard input)
  wmv key rotate --new-kit [--kit-out FILE [--passphrase]] [--format json|text]
                                           the same, with a NEW recovery key as well (the stricter choice): it is made first, written to
                                           FILE (or shown on the terminal) and, at the kit levels passphrase and paper, typed back; the old
                                           paper is void and the backups made before need it until they age out
  wmv key rotate --after-theft [--pause] [--revoke-tokens] [--kit-out FILE [--passphrase]] [--format json|text]
                                           the remedy after a theft: a NEW master key, a NEW recovery key, a new database key and field root
                                           for every database, new system keys, every encrypted value sealed again; nothing written after
                                           it opens with what was stolen. Type ROTATE when asked. --pause waits at the first database
                                           boundary; --revoke-tokens also ends every token, refresh token, code and OAuth client secret
  wmv key rotate --pause                  asks a rotation after a theft that is running to wait at its next database boundary
  wmv key rotate --resume                 finishes a rotation that stopped part way, or goes on with one that waits
  wmv key rekey DB [--format json|text]   a NEW database key and a NEW field root for one database (its master key and the kit do not
                                           change): its files are rebuilt under them and every encrypted value is sealed again. Type REKEY
                                           when asked (at a terminal, or as the first line of standard input)
  wmv key restore (--recovery-key-stdin | --kit-file FILE) [--format json|text]
                                           the same machine, its master key lost: type the recovery key (one line on standard input, or
                                           group by group at a terminal), or open a sealed kit file; the key is checked against this installation's system database
                                           before the key file is written (a key file that opens it is never replaced; one that does not
                                           is kept as FILE.replaced-STAMP)
Takes [--data-dir DIR] [--key-file FILE]. Installed, as root, it seals the key again with systemd-creds.";

const INSTALL_RESTORE_USAGE: &str = "Usage:
  wmv install --restore DIR (--recovery-key-stdin | --kit-file FILE) --data-dir D --key-file F [--format json|text]
                                           a whole installation back on a new machine from its backups (DIR holds NAME/STAMP/ folders)
                                           and the typed recovery key; D must hold no database and F must not exist
  wmv install DOMAIN | --local --restore DIR (--recovery-key-stdin | --kit-file FILE)
                                           the real install, adopting the recovery key as the machine's master key";

/// The warning the first printing carries: the owner's one sentence naming the tighter side.
pub const PRINT_WARNING: &str = "The recovery key opens the master key - the tighter alternative is no kit, and then losing the server loses the data.";

pub(crate) fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "this machine".to_string())
}

/// Options and variables never carry a key: `--recovery-key`, `--key`, `--code` and any `--NAME=VALUE` are unknown options, named up to the `=`.
pub(crate) fn scan_options(raw: &[Vec<u8>], tool: &str) -> Result<(), i32> {
    for a in raw {
        let s = String::from_utf8_lossy(a);
        if let Some(rest) = s.strip_prefix("--") {
            let name = rest.split('=').next().unwrap_or("");
            if matches!(name, "passphrase" | "passphrase-file" | "passphrase-stdin" | "pass" | "password") && (name != "passphrase" || rest.contains('=')) {
                oslayer::errln!("wmv {}:unknown option --{}: the passphrase is never given as an option or an argument (it is read from standard input only, and `--passphrase` takes no value). If you typed it, it is now in your shell's history and in the process list: treat it as exposed.", tool, name);
                return Err(2);
            }
            if rest.contains('=') || matches!(name, "recovery-key" | "recovery_key" | "key" | "code" | "kit") {
                oslayer::errln!("wmv {}:unknown option --{}: the recovery key is never given as an option or an argument (it is read from standard input only). If you typed it, it is now in your shell's history and in the process list: treat it as exposed.", tool, name);
                return Err(2);
            }
        }
    }
    Ok(())
}

/// The words after the options: none are expected; a word that could be the key is not echoed.
fn refuse_words(a: &Args, from: usize, tool: &str) -> Result<(), i32> {
    if a.pos.len() > from {
        let looks_like_a_key = a.pos[from..].iter().any(|w| { let u = w.to_ascii_uppercase(); u.starts_with("WMV") || u.starts_with("TFMD") } || w.len() > 40);
        oslayer::errln!(
            "wmv {}: unexpected words after the command{}",
            tool,
            if looks_like_a_key { " (what you typed looks like a recovery key: it is never an argument, it is now in your shell's history and in the process list: treat it as exposed)" } else { "" }
        );
        return Err(2);
    }
    Ok(())
}

// ---- the master key of this installation (the CLI's own copy) -------------------------------------------------------------------------

/// `systemd-creds`, through pipes only: its stdout and stderr are captured, and what a person sees is our sentence with its exit status.
pub(crate) fn creds(args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
    use std::process::{Command, Stdio};
    let program = if SEAMS_HONOURED { text::wmvenv::var_os("WMV_SYSTEMD_CREDS").filter(|v| !v.is_empty()) } else { None };
    let mut child = Command::new(program.unwrap_or_else(|| "systemd-creds".into()))
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("systemd-creds could not be run: {}", db::master::reason(&e)))?;
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let _ = pipe.write_all(data);
    }
    let out = child.wait_with_output().map_err(|e| format!("systemd-creds: {}", db::master::reason(&e)))?;
    if !out.status.success() {
        return Err(format!("`systemd-creds {}` did not work (exit status {}); its own message is not shown, so it cannot carry a key", args.first().copied().unwrap_or(""), out.status.code().map_or("none".to_string(), |c| c.to_string())));
    }
    Ok(out.stdout)
}

pub(crate) const CRED_NAME: &str = "wmv.master";

/// Tests that set the process-wide seams take this first (one at a time).
#[cfg(test)]
pub(crate) static SEAM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The test seams `WMV_INSTALL_ROOT` and `WMV_SYSTEMD_CREDS` are read in DEBUG builds only: in a release binary an inherited environment
/// can neither choose the program the master key is piped into nor move what counts as the installation.
pub const SEAMS_HONOURED: bool = cfg!(debug_assertions);
#[cfg(not(debug_assertions))]
const _: () = assert!(!SEAMS_HONOURED, "a release build never reads the test seams");

/// Where an installation's files are looked for: `/`, or the folder `WMV_INSTALL_ROOT` names (a test's scratch layout, as `install --root`
/// is a rehearsal: it is how the tests fake an installed machine; the real machine never sets it).
fn install_root() -> Option<PathBuf> {
    if !SEAMS_HONOURED {
        return None;
    }
    text::wmvenv::var_os("WMV_INSTALL_ROOT").filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub(crate) fn under_root(p: &str) -> String {
    match install_root() {
        Some(r) => r.join(p.trim_start_matches('/')).display().to_string(),
        None => p.to_string(),
    }
}

/// The sealed credential's path (`/etc/credstore.encrypted/wmv.master`).
pub(crate) fn cred_path() -> String {
    under_root("/etc/credstore.encrypted/wmv.master")
}

/// This machine has WebMV INSTALLED: the install's own service unit is there.  Never decided from the credential, which is the very thing
/// `key restore` exists to bring back.
pub(crate) fn machine_is_installed() -> bool {
    Path::new(&under_root("/etc/systemd/system/wmv.service")).exists()
}

/// Whether this process may seal and open the machine's credential: root (a test's scratch layout needs no root).
pub(crate) fn may_seal() -> bool {
    install_root().is_some() || oslayer::effective_uid() == Some(0)
}

pub(crate) fn parse_hex_key(text: &[u8]) -> Option<SecretKey> {
    let t: Vec<u8> = text.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    if t.len() != 64 {
        return None;
    }
    let mut raw = [0u8; 32];
    for (i, pair) in t.chunks(2).enumerate() {
        raw[i] = ((pair[0] as char).to_digit(16)? * 16 + (pair[1] as char).to_digit(16)?) as u8;
    }
    let k = SecretKey::from_bytes(&raw);
    crypto::wipe(&mut raw);
    Some(k)
}

/// The installed machine's master key, in this process: the sealed credential opened with `systemd-creds` (root only).
fn unseal_credential() -> Result<SecretKey, String> {
    let mut out = creds(&["decrypt", &format!("--name={}", CRED_NAME), &cred_path(), "-"], None)?;
    let k = parse_hex_key(&out);
    crypto::wipe(&mut out);
    k.ok_or_else(|| "the sealed master key does not hold 64 hexadecimal digits".to_string())
}

pub(crate) fn installed_form(a: &Args) -> bool {
    installed_form_for(a.opt("key-file"))
}

/// `installed_form` from the `--key-file` option alone (what `resolve_master` has): no key file named, none in the environment, no
/// credentials directory (the service itself), and the install's unit is there.  Run directly (no server) this is right as it is
/// (DF-33, D2): on a machine with the unit, a non-root caller naming no key is refused "sealed for root" by `installed_master()` /
/// `resolve_installed(false)`, and naming a key makes it the development form.  (Known residual, DF-35: any `--key-file` reads
/// installed data as the development form on this path.)  Inside a server the form is the server's own (`profilecli::installed_in_server`).
pub(crate) fn installed_form_for(key_file: Option<&str>) -> bool {
    key_file.is_none() && text::wmvenv::var_os(db::master::ENV_KEY_FILE).is_none_or(|v| v.is_empty()) && std::env::var_os("CREDENTIALS_DIRECTORY").is_none_or(|v| v.is_empty()) && machine_is_installed()
}

/// The master key this command holds: as every command (`--key-file`, `WMV_MASTER_KEY_FILE`, the credential), and installed as root the
/// sealed credential opened here.
pub(crate) fn master_key(a: &Args) -> Result<SecretKey, String> {
    if installed_form(a) {
        return unseal_credential();
    }
    let base = a.data_dir().join(auth::SYSTEM_NAME);
    resolve_master(a.opt("key-file"), &base, false).map(|(k, _)| k).map_err(|u| format!("master key file {}: {}", u.path.display(), u.reason))
}

// ---- reading the typed key ----------------------------------------------------------------------------------------------------------

// ---- telling the system what was done ------------------------------------------------------------------------------------------------

/// A hidden `backup kit-note VERB ...` carried out by the running server when there is one, directly on the files when not.  Its answer is
/// the JSON it printed; what it says on a refusal is returned as the message.
fn note(a: &Args, verb: &str, kv: &[(&str, &str)]) -> Result<Json, String> {
    note_verb(a, "kit-note", verb, kv)
}

/// As `note`, for any of the hidden `backup` verbs that tell the system something (`kit-note`, `offsite-note`).
pub(crate) fn note_verb(a: &Args, cmd: &str, verb: &str, kv: &[(&str, &str)]) -> Result<Json, String> {
    let mut args: Vec<Vec<u8>> = vec![cmd.as_bytes().to_vec(), verb.as_bytes().to_vec()];
    for (k, v) in kv {
        args.push(format!("--{}", k).into_bytes());
        args.push(v.as_bytes().to_vec());
    }
    args.push(b"--format".to_vec());
    args.push(b"json".to_vec());
    args.push(b"--data-dir".to_vec());
    args.push(a.data_dir().as_os_str().as_encoded_bytes().to_vec());
    for k in ["key-file", "socket"] {
        if let Some(v) = a.opt(k) {
            args.push(format!("--{}", k).into_bytes());
            args.push(v.as_bytes().to_vec());
        }
    }
    oslayer::capture::begin(Vec::new(), "wmv (command line)");
    let code = crate::local::run_or_send("backup", crate::backupcli::run_backup, &args);
    let (out, err) = oslayer::capture::end();
    // what the opening of the data said on standard error (the guard's "kept because needed" line) reaches the person's terminal
    if code == 0 && !err.is_empty() {
        oslayer::capture::write_err_bytes(&err);
    }
    if code != 0 {
        let m = String::from_utf8_lossy(&err).trim().trim_start_matches("wmv backup: ").to_string();
        return Err(if m.is_empty() { format!("the system database could not be told (exit status {})", code) } else { m });
    }
    text::json::parse(String::from_utf8_lossy(&out).trim()).map_err(|_| "the system database's answer was not understood".to_string())
}

/// The server side of `kit-note` (also what the direct run does): made, verified, nonce, kept, key-restored.
pub(crate) fn run_note(a: &Args, sys: &System, who: &str) -> Result<i32, String> {
    let verb = a.pos.get(1).map(String::as_str).unwrap_or("");
    let need = |n: &str| a.opt(n).ok_or_else(|| uerr(format!("kit-note {} needs --{}", verb, n)));
    let client = "local";
    match verb {
        "recovery" => {
            // the SEALED record of the kit in use (never the secret in clear: the command opens it in its own process); `--make true`
            // makes the secret when there is none (K14) and leaves `DATA/recovery.lock` in place (K12)
            let make = a.opt("make") == Some("true");
            let rec = if make { sys.recovery_ensure(who, client)? } else { sys.recovery_current().ok_or_else(|| uerr("this installation has no recovery key yet: `wmv backup kit` makes it"))? };
            if make {
                sys.recovery_lock_current()?;
            }
            oslayer::outln!("{}", jx::obj(vec![("record", rec.to_json()), ("generation", jx::n(sys.kit_generation() as u64)), ("made_at", jx::s(&db::backup::names::iso(db::backup::names::ms_now())))]).to_text());
        }
        "made" => {
            let (id, no, at) = sys.kit_made_as(need("kit-id")?, need("where")?, a.opt("sealed") == Some("true"), who, client)?;
            oslayer::outln!("{}", jx::obj(vec![("kit_id", jx::s(&id)), ("kit_no", jx::n(no as u64)), ("generation", jx::n(sys.kit_generation() as u64)), ("made_at", jx::s(&db::backup::names::iso(at)))]).to_text());
        }
        "verified" => {
            let typed = need("typed-id")?;
            let ok = need("ok")? == "true";
            let reason = need("reason")?;
            let source = if a.opt("source") == Some("sealed_file") { "sealed_file" } else { "paper" };
            sys.kit_verified_from(if typed == "none" { None } else { Some(typed) }, ok, if reason == "none" { None } else { Some(reason) }, need("marked")? == "true", source, who, client)?;
            oslayer::outln!("{}", jx::obj(vec![("recorded", jx::b(true))]).to_text());
        }
        "level" => oslayer::outln!("{}", jx::obj(vec![("level", jx::s(&sys.kit_level())), ("offsite_folder", sys.offsite_folder().map_or(Json::Null, |p| jx::s(&p.display().to_string())))]).to_text()),
        "nonce" => oslayer::outln!("{}", jx::obj(vec![("nonce", jx::s(&sys.kit_nonce()))]).to_text()),
        "kept" => {
            let via = if a.opt("source") == Some("sealed_file") { "sealed_file" } else { "paper" };
            let at = sys.kit_mark_kept_via(need("nonce")?, need("proof")?, via, who, client)?;
            oslayer::outln!("{}", jx::obj(vec![("kept_at", jx::s(&db::backup::names::iso(at)))]).to_text());
        }
        "key-restored" => {
            let source = if a.opt("source") == Some("sealed_file") { "sealed_file" } else { "typed" };
            sys.kit_key_restored_from(need("kit-id")?, need("key-file-written")?, source, who, client)?;
            oslayer::outln!("{}", jx::obj(vec![("recorded", jx::b(true))]).to_text());
        }
        _ => return Err(uerr("the recovery kit is made, shown and checked by `wmv backup kit` in its own process: the server never holds the key")),
    }
    Ok(0)
}

// ---- the kit's text -----------------------------------------------------------------------------------------------------------------------

/// The kit as printed (`with_warning`) or written: the title, the server, the date, the version, the kit id and number, the key on ONE line (36
/// characters, 5 groups of 5), the three uses, and what holding it means.  ASCII, LF, lines of at most 100 characters.
pub(crate) fn kit_text(p: &Printed, kit_id: &str, kit_no: u32, master_id: &str, made_ms: u64, with_warning: bool) -> String {
    let mut t = String::new();
    if with_warning {
        t.push_str("The recovery key opens the master key - the tighter alternative is no kit,\nand then losing the server loses the data. Anyone who holds this paper and any backup\nreads everything. sudo's I/O log, `script` and the logs of tmux or screen cannot be seen\nfrom here and would keep a copy of what is shown below.\n\n");
    }
    t.push_str("WebMV recovery key\n");
    t.push_str(&format!("Server: {}\n", host_name()));
    t.push_str(&format!("Made: {} (UTC)\n", &db::backup::names::iso(made_ms)[..10]));
    t.push_str(&format!("WebMV version: {}\n", env!("CARGO_PKG_VERSION")));
    t.push_str(&format!("Kit id: {}  kit {}\n", kit_id, kit_no));
    t.push_str(&format!("Master key id: {}\n\n", master_id));
    t.push_str(p.line());
    t.push_str("\n\nThis secret opens the master key, through the lock every backup carries.\n25 characters, 5 groups of 5: the last two characters check the rest, so a mistyped\ngroup is named when you type it back.\n");
    t.push_str("\nWhat it is for - three uses:\n");
    t.push_str("  1. A new machine: install the same WebMV or a newer one, then\n     `wmv install --restore DIR --recovery-key-stdin` with the backups folder DIR, and type this\n     key. Everything comes back, encrypted fields included.\n");
    t.push_str("  2. The same machine, its master key lost:\n     `wmv key restore --recovery-key-stdin` puts the master key back (it is sealed again with\n     systemd-creds when installed - a re-seal after a TPM reset).\n");
    t.push_str("  3. An old backup: any backup made under this key opens with it, on any machine.\n\n");
    t.push_str("Anyone holding this and any backup reads everything, encrypted fields included.\n");
    t.push_str("If this paper is stolen, the data can be read by whoever also has a backup.\n");
    t.push_str("Keep it away from this machine and from its backups.\nProve it is kept: `wmv backup kit --verify --mark-kept`.\n");
    t
}

/// The kit in use, opened in THIS process: the system database hands over its SEALED record (the secret in clear never crosses the
/// administration socket), and the purpose key that opens it comes from the system key file this process reads with the master key.
/// `make` makes the secret when there is none (K14).
fn kit_material(a: &Args, master: &SecretKey, make: bool) -> Result<(auth::kit::RecoveryRecord, Secret, SecretKey, u32, u64), String> {
    let j = note(a, "recovery", &[("make", if make { "true" } else { "false" })])?;
    let rec = j.get("record").and_then(auth::kit::RecoveryRecord::from_json).ok_or("the system database's answer was not understood")?;
    let gen = j.num("generation").ok_or("the answer holds no generation")? as u32;
    let at = j.str("made_at").and_then(db::backup::names::ms_of_iso).ok_or("the answer holds no time")?;
    let kf = db::keyfile::read_v2(&db::Paths::of(&a.data_dir().join(auth::SYSTEM_NAME)), master).map_err(|e| format!("the system key file: {}", e))?;
    let purpose = db::purpose_key(kf.field_root.key(), &kf.db_id, "kit-wrap");
    let (secret, k) = recovery::unwrap_secret(&purpose, &rec.kit_id, &rec.sealed).ok_or("the recovery secret kept in the system database could not be opened with this machine's master key")?;
    Ok((rec, secret, k, gen, at))
}

// ---- wmv backup kit ----------------------------------------------------------------------------------------------------------------

/// The kit's text holds the key: its memory is wiped when it is done with.
pub(crate) fn wipe_string(s: String) {
    let mut b = s.into_bytes();
    crypto::wipe(&mut b);
}

pub(crate) fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

const O_DIRECTORY: i32 = 0o200000;
const O_NOFOLLOW: i32 = 0o400000;
const O_CLOEXEC: i32 = 0o2000000;

// ---- the passphrase-sealed kit file: reading it (backups stage 6) ----------------------------------------------------------------------

use db::sealedkit::Opened as Sealed;

/// Opens a sealed kit file (see `db::sealedkit::open_path`).
fn read_sealed(path: &str) -> Result<Sealed, (i32, String)> {
    db::sealedkit::open_path(path)
}

/// The key a command takes: typed (`--recovery-key-stdin`) or from a sealed file (`--kit-file FILE`), never both.  `Err` is the exit status.
pub(crate) fn key_for(a: &Args, tool: &str, what_missing: &str) -> Result<(Secret, &'static str), i32> {
    let kit_file = a.opt("kit-file");
    if kit_file.is_some() && a.flag("recovery-key-stdin") {
        return Err(usage(tool, "--kit-file and --recovery-key-stdin both read the key: say one of them. Nothing was made"));
    }
    match kit_file {
        Some(f) => match read_sealed(f) {
            Ok(Sealed::Key(t)) => Ok((t, "sealed_file")),
            Ok(Sealed::Bad(_, m)) | Ok(Sealed::Passphrase(m)) => Err(fail(tool, &format!("{}. Nothing was made", m))),
            Err((2, m)) => {
                oslayer::errln!("wmv {}:{}", tool, m);
                Err(2)
            }
            Err((_, m)) => Err(fail(tool, &format!("{}. Nothing was made", m))),
        },
        None if a.flag("recovery-key-stdin") => match read_key() {
            Got::Key(t) => Ok((t, "typed")),
            Got::Bad(_, m) => Err(fail(tool, &format!("{}. Nothing was made", m))),
        },
        None => Err(fail(tool, what_missing)),
    }
}

/// `backup restore DB --backup STAMP (--recovery-key-stdin | --kit-file FILE)` (`key-rotation-names.md` row 18, section 11 item 4): the
/// kit is read ONCE, in this process, and held for this run only.  It must be the kit the named backup's own lock names (another kit is
/// refused, both ids named); it then opens that backup's lock, so a backup made under an older master (`needs kit N`) is read through
/// it.  A backup this installation reads without the paper is accepted all the same.  The key is never sent to a running server.
pub(crate) fn register_restore_kit(a: &Args) -> Result<(), i32> {
    let Some(stamp) = a.opt("backup") else {
        return Err(usage("backup", "a recovery key given to `backup restore` is for ONE named backup: add --backup STAMP (not --to, --before or --latest). Nothing was made"));
    };
    let Some(name) = a.pos.get(1) else { return Err(usage("backup", "name the database: wmv backup restore DB --backup STAMP (--recovery-key-stdin | --kit-file FILE)")) };
    if !db::backup::names::valid_db_name(name) || !db::backup::names::valid_stamp(stamp) {
        return Err(usage("backup", "name a database and a backup stamp (YYYYMMDD-HHMMSS)"));
    }
    let (secret, _source) = key_for(a, "backup", "the recovery key is needed: add --recovery-key-stdin and type it, or --kit-file FILE for a sealed kit file")?;
    let path = db::backup::db_dir(&db::backup::root_of(&a.data_dir()), name).join(stamp).join(db::backup::MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| fail("backup", &format!("{}: {}. Nothing was made", path.display(), db::master::reason(&e))))?;
    let read = db::backup::manifest::parse(&text).map_err(|m| fail("backup", &format!("{}: {}. Nothing was made", path.display(), m)))?;
    let Some(member) = read.manifest.recovery.clone() else {
        return Err(fail("backup", &format!("the backup {} carries no recovery lock: no recovery key opens it, and it needs none. Nothing was made", stamp)));
    };
    let header = recovery::read_lock(&member.lock).map_err(|e| fail("backup", &format!("the backup's recovery lock: {}. Nothing was made", e.message())))?;
    let k = recovery::derive(&secret, &header.params).map_err(|mib| fail("backup", &format!("the recovery key cannot be derived here: {} MiB of memory are needed and could not be had. Nothing was made", mib)))?;
    drop(secret);
    let typed = recovery::kit_id_text(&k);
    if typed != member.kit_id.to_ascii_uppercase() {
        // restore.master_key: another kit than the one that made the backup (both ids named: a stranger's id cannot be told without its salt, so the typed one is this key's own)
        return Err(fail("backup", &format!("restore.master_key: that recovery key (kit id {}) is not the one the backup {} was made under (kit id {}, kit {}). Nothing was made", typed, stamp, member.kit_id, member.kit_no)));
    }
    if recovery::open_lock(&member.lock, &k).is_err() {
        return Err(fail("backup", &format!("that recovery key has the kit id of the backup {} but does not open its lock: the lock is damaged. Nothing was made", stamp)));
    }
    db::backup::oldmaster::register(&typed, &k);
    Ok(())
}

/// `backup restore ... (--recovery-key-stdin | --kit-file FILE)`: the kit is read and checked in THIS process (never sent to a running
/// server); what is then run - through the server when there is one, else here, where the kit is held - is the restore without it.
pub fn run_restore_with_kit(raw: &[Vec<u8>]) -> i32 {
    secret::harden_for_derivation();
    if let Err(c) = scan_options(raw, "backup") {
        return c;
    }
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "format", "to", "before", "backup", "as", "from", "socket", "kit-file"], &["latest", "recovery-key-stdin", "help", "swap", "yes", "exactly", "typed-swap", "show-lost"]) {
        Ok(a) => a,
        Err(m) => return usage("backup", &m),
    };
    if let Err(c) = register_restore_kit(&a) {
        return c;
    }
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        if x.as_slice() == b"--recovery-key-stdin" {
            continue;
        }
        if x.as_slice() == b"--kit-file" {
            it.next();
            continue;
        }
        kept.push(x.clone());
    }
    crate::local::run_or_send("backup", crate::backupcli::run_backup, &kept)
}

/// Writes the kit to a new file: created exclusively with no link followed at any level, mode 0600 at creation, checked afterwards (a
/// file system that gives other modes or owners - vfat, FUSE - is refused and the file removed), fsynced, removed again if the write fails.
pub(crate) fn create_kit_file(a: &Args, out: &str, relaxed: bool, offsite: Option<PathBuf>) -> Result<KitFile, String> {
    let p = Path::new(out);
    if std::fs::symlink_metadata(p).is_ok() {
        return Err(format!("{} exists already (a file or a link): the kit is never written over anything", out));
    }
    let name = p.file_name().filter(|n| *n != "..").ok_or_else(|| format!("{:?} is not a file name", out))?;
    let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let real = std::fs::canonicalize(parent).map_err(|e| format!("the folder {} cannot be used: {}", parent.display(), db::master::reason(&e)))?;
    if !real.is_dir() {
        return Err(format!("{} is not a folder", parent.display()));
    }
    let data = a.data_dir();
    let guarded = [std::fs::canonicalize(&data).unwrap_or(data.clone()), std::fs::canonicalize(db::backup::root_of(&data)).unwrap_or(db::backup::root_of(&data))];
    if guarded.iter().any(|g| real.starts_with(g)) {
        return Err("the kit is never written inside the data directory or the backups: a copy of the recovery key beside the data it opens protects nothing. Choose a folder elsewhere (a USB stick, another machine)".to_string());
    }
    // the strict levels (passphrase, paper) also keep the kit out of the off-site folder, beside the copies it opens; at `stick` it may be there
    if !relaxed {
        if let Some(f) = offsite.and_then(|f| std::fs::canonicalize(f).ok()) {
            if real.starts_with(&f) {
                return Err("the kit is not written inside the off-site folder at this kit level (it would sit beside the copies it opens): choose another folder. At the level stick it is allowed".to_string());
            }
        }
    }
    let meta = std::fs::metadata(&real).map_err(|e| format!("{}: {}", real.display(), db::master::reason(&e)))?;
    if !relaxed && meta.mode() & 0o002 != 0 && meta.mode() & 0o1000 == 0 {
        return Err(format!("{} can be written by anyone and has no sticky bit: another person could replace the file; choose another folder", real.display()));
    }
    let dir = std::fs::OpenOptions::new().read(true).custom_flags(O_DIRECTORY).open(&real).map_err(|e| format!("{}: {}", real.display(), db::master::reason(&e)))?;
    let via = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name);
    let target = if Path::new("/proc/self/fd").exists() { via } else { real.join(name) };
    let f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(O_NOFOLLOW).open(&target).map_err(|e| format!("{}: {}", out, db::master::reason(&e)))?;
    let named = real.join(name);
    let kit = KitFile { file: f, target, real, named, out: out.to_string() };
    let m = kit.file.metadata().map_err(|e| {
        kit.remove();
        format!("{}: {}", out, db::master::reason(&e))
    })?;
    // at `stick` the file is made on a file system that cannot keep a mode or an owner (vfat, exFAT, FUSE, a network or cloud mount)
    if !relaxed && (m.mode() & 0o777 != 0o600 || Some(m.uid()) != oslayer::effective_uid()) {
        kit.remove();
        return Err(format!("{} could not be made private (this file system does not keep a file's mode or owner: a USB stick formatted for Windows, a network folder): the kit is not written there", out));
    }
    Ok(kit)
}

/// A kit file just created (empty, mode 0600, checked), waiting for its text.
pub(crate) struct KitFile {
    file: std::fs::File,
    target: PathBuf,
    real: PathBuf,
    pub(crate) named: PathBuf,
    out: String,
}

impl KitFile {
    pub(crate) fn remove(&self) {
        if std::fs::remove_file(&self.named).is_err() {
            let _ = std::fs::remove_file(&self.target);
        }
    }

    /// Writes the text, fsyncs the file and its folder; the file is removed again when that fails.
    fn write(self, text: &str) -> Result<(), String> {
        self.write_bytes(text.as_bytes(), false)
    }

    /// As `write`; with `read_back` the file is read again from the folder and compared with `bytes` before it counts as written
    /// (the sealed file, row 120): a difference removes the file.
    pub(crate) fn write_bytes(mut self, bytes: &[u8], read_back: bool) -> Result<(), String> {
        if let Err(e) = self.file.write_all(bytes).and_then(|_| self.file.sync_all()) {
            self.remove();
            return Err(format!("{}: {}", self.out, db::master::reason(&e)));
        }
        sync_dir(&self.real);
        if read_back {
            use std::io::Read;
            let mut back = Vec::new();
            let r = std::fs::OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_CLOEXEC).open(&self.named).and_then(|f| f.take(bytes.len() as u64 + 1).read_to_end(&mut back));
            let same = r.is_ok() && crypto::ct_eq(&back, bytes);
            crypto::wipe(&mut back);
            if !same {
                self.remove();
                return Err(format!("{} did not read back as what was written: the file was removed, nothing was made", self.out));
            }
        }
        Ok(())
    }
}

pub fn run_kit(raw: &[Vec<u8>]) -> i32 {
    // every kit command derives (the lock's Argon2id at 64 MiB, here or in the server): never `mlockall(MCL_FUTURE)` (row 118)
    secret::harden_for_derivation();
    if let Err(c) = scan_options(raw, "backup kit") {
        return c;
    }
    let a = match Args::parse(raw, &["data-dir", "key-file", "out", "format", "socket", "kit-file"], &["verify", "mark-kept", "help", "passphrase"]) {
        Ok(a) => a,
        Err(m) => return usage("backup", &format!("{}\n{}", m, KIT_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", KIT_USAGE);
        return 0;
    }
    if a.flag("passphrase") && !a.pos.is_empty() {
        oslayer::errln!("wmv backup kit: `--passphrase` takes no value: the passphrase is read from standard input only. If you typed it, it is now in your shell's history and in the process list: treat it as exposed. Nothing was made");
        return 2;
    }
    if let Err(c) = refuse_words(&a, 0, "backup kit") {
        return c;
    }
    let json = match json_format(&a) {
        Ok(j) => j,
        Err(m) => return crate::admin::fail_or_usage("backup", &m),
    };
    if a.flag("mark-kept") && !a.flag("verify") {
        return fail("backup", "--mark-kept needs --verify: the paper is proven kept only by typing the key back in the same run (wmv backup kit --verify --mark-kept)");
    }
    if a.flag("verify") && a.opt("out").is_some() {
        return usage("backup", "--verify reads a key and --out writes one: say one of them");
    }
    if a.flag("passphrase") && (a.opt("out").is_none() || a.flag("verify")) {
        return usage("backup", "--passphrase seals the kit file that --out writes: say `--out FILE --passphrase` (not with --verify: to check a sealed file use --verify --kit-file FILE). Nothing was made");
    }
    if a.opt("kit-file").is_some() && (!a.flag("verify") || a.opt("out").is_some()) {
        return usage("backup", "--kit-file is read by --verify: say `--verify --kit-file FILE` (not with --out). Nothing was made");
    }
    if let (Some(kf), true) = (a.opt("kit-file"), a.flag("mark-kept")) {
        // the three levels of proof (backup_kit_proof, names table rows 129-133): a sealed file marks the kit kept only at `passphrase`
        let level = note(&a, "level", &[]).ok().and_then(|j| j.str("level").map(str::to_string)).unwrap_or_else(|| "media".to_string());
        if level != "passphrase" {
            return usage("backup", &format!("--mark-kept with --kit-file is refused: the kit level is {} (setting backup_kit_proof) and only the level passphrase accepts a sealed file{}. Nothing was recorded", level, if level == "paper" { "; at paper only the key typed from the paper counts" } else { " (at media nothing is asked of you)" }));
        }
        if !oslayer::is_terminal(0) {
            return usage("backup", "--mark-kept with --kit-file needs the passphrase typed at a terminal, never piped. Nothing was recorded");
        }
        let data = a.data_dir();
        let dev_of = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        let kf_dir = Path::new(kf).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let bad_fs = oslayer::fs_type(kf_dir).is_some_and(|t| [0x0102_1994i64, 0x8584_58f6, 0x794c_7630].contains(&t));
        let same = dev_of(kf_dir).is_some() && (dev_of(kf_dir) == dev_of(&data) || dev_of(kf_dir) == dev_of(&db::backup::root_of(&data)));
        if bad_fs || same {
            return usage("backup", "--mark-kept with --kit-file needs the file on another file system than the data and the backups, and not on a RAM disk or an overlay: it must be where the kit is really kept. Nothing was recorded");
        }
    }
    let master = match master_key(&a) {
        Ok(k) => k,
        Err(m) => return usage("backup", &format!("could not get this installation's master key: {}", m)),
    };
    if a.flag("verify") {
        return run_verify(&a, &master, json);
    }
    let master_id = recovery::id_of(&master);
    match a.opt("out") {
        Some(out) => {
            let sealed = a.flag("passphrase");
            // a sealed file: the passphrase is read and checked FIRST, so a refusal makes nothing at all
            let pass = if sealed {
                match db::sealedkit::entry::making() {
                    Ok(p) => Some(p),
                    Err(m) => return fail("backup", &format!("{}. Nothing was made", m)),
                }
            } else {
                None
            };
            // the file is made first (every refusal of the path comes before anything is recorded), then the system is told, then the text is written
            let lv = note(&a, "level", &[]).ok();
            let level = lv.as_ref().and_then(|j| j.str("level").map(str::to_string)).unwrap_or_else(|| "stick".to_string());
            let offsite = lv.as_ref().and_then(|j| j.str("offsite_folder").map(PathBuf::from));
            // the delivered level `stick` (and `open`) relaxes where the file may be made (rows 131')
            let relaxed = level == "stick" || level == "open";
            let kit = match create_kit_file(&a, out, relaxed, offsite) {
                Ok(k) => k,
                Err(m) => return fail("backup", &m),
            };
            // the kit is counted as made only AFTER the file is written and read back: here the secret is opened in this process (made first
            // when there is none), and the generation and the day are taken
            let (rec, secret, _k, gen, made_ms) = match kit_material(&a, &master, true) {
                Ok(x) => x,
                Err(m) => {
                    kit.remove();
                    return fail("backup", &m);
                }
            };
            let (id, kit_no) = (rec.kit_id.clone(), rec.kit_no);
            let named = kit.named.clone();
            let p = secret.paper();
            drop(secret);
            let text = kit_text(&p, &id, kit_no, &master_id, made_ms, false);
            let written = match &pass {
                // the sealed bytes are made in memory first: the plaintext kit text is NEVER written to any file in a sealed run
                Some(pass) => match db::sealedkit::seal(pass, text.as_bytes()) {
                    Ok(bytes) => kit.write_bytes(&bytes, true),
                    Err(db::sealedkit::Refused::Memory(m)) => {
                        kit.remove();
                        wipe_string(text);
                        oslayer::errln!("wmv backup: {}. Nothing was made", db::sealedkit::Refused::Memory(m).message());
                        return 2;
                    }
                    Err(r) => {
                        kit.remove();
                        wipe_string(text);
                        return fail("backup", &format!("{}. Nothing was made", r.message()));
                    }
                },
                None => kit.write(&text),
            };
            wipe_string(text);
            drop(p);
            if let Err(m) = written {
                return fail("backup", &m);
            }
            if let Err(m) = tell_made(&a, &id, "file", sealed) {
                let _ = std::fs::remove_file(&named);
                return fail("backup", &m);
            }
            // at the delivered level `stick` a plain kit may sit on any storage off this machine: say in one line what that means
            let risk = (level == "stick" && !sealed).then_some("whoever can read the storage this kit is on - a USB stick or other removable drive, a network share, a cloud drive - and also holds the backups can read every backup and the system database");
            if json {
                let mut members = vec![
                    ("state", jx::s("written")),
                    ("out", jx::s(out)),
                    ("kit_id", jx::s(&id)),
                    ("kit_no", jx::n(kit_no as u64)),
                    ("master_id", jx::s(&master_id)),
                    ("generation", jx::n(gen as u64)),
                    ("made_at", jx::s(&db::backup::names::iso(made_ms))),
                    ("sealed", jx::b(sealed)),
                ];
                if let Some(r) = risk {
                    members.push(("note", jx::s(r)));
                }
                oslayer::outln!("{}", jx::obj(members).to_text());
            } else if sealed {
                oslayer::outln!("wrote the sealed recovery kit to {} (kit id {}, kit {}). It opens only with the passphrase: a passphrase lost is a kit lost. Check it with `wmv backup kit --verify --kit-file {}`.", out, id, kit_no, out);
            } else {
                oslayer::outln!("wrote the recovery kit to {} (kit id {}, kit {}). Keep it away from this machine, then prove it with `wmv backup kit --verify --mark-kept`.", out, id, kit_no);
                if let Some(r) = risk {
                    oslayer::outln!("Note: {}.", r);
                }
            }
            0
        }
        None => {
            if json {
                return usage("backup", "--format json is not offered with the print: a key is not data. Use --out FILE to write the kit");
            }
            if !oslayer::is_terminal(1) {
                return fail("backup", "the recovery key is shown only on a terminal, and standard output is not one: use --out FILE to write the kit to a new file");
            }
            let (rec, secret, _k, _gen, made_ms) = match kit_material(&a, &master, true) {
                Ok(x) => x,
                Err(m) => return fail("backup", &m),
            };
            let (id, kit_no) = (rec.kit_id.clone(), rec.kit_no);
            if let Err(m) = tell_made(&a, &id, "terminal", false) {
                return fail("backup", &m);
            }
            let p = secret.paper();
            drop(secret);
            let text = kit_text(&p, &id, kit_no, &master_id, made_ms, true);
            // on the terminal's alternate screen, waiting for Enter: it leaves no trace in the scrollback
            print!("\x1b[?1049h\x1b[H\x1b[2J{}\nPress Enter when you have copied it to paper (the screen is then cleared): ", text);
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            wipe_string(text);
            drop(p);
            print!("\x1b[2J\x1b[3J\x1b[H\x1b[?1049l");
            let _ = std::io::stdout().flush();
            println!("The recovery key (kit id {}, kit {}) was shown once. Next: type it back from the paper with `wmv backup kit --verify --mark-kept`.", id, kit_no);
            println!("Clear this terminal's scrollback now (and any log of this session).");
            0
        }
    }
}

/// Tells the system a kit is being made: its kit id (only the id).  The server (or the direct run) refuses an id that is not the kit in use.
fn tell_made(a: &Args, id: &str, where_: &str, sealed: bool) -> Result<(), String> {
    note(a, "made", &[("kit-id", id), ("where", where_), ("sealed", if sealed { "true" } else { "false" })]).map(|_| ())
}

/// What a typed secret proves about this installation (K17): Argon2id with the record's salt, the kit id compared, the live lock opened,
/// constant-time equality with the live master key.  `Ok((K, kit id))` when it is this installation's; `Err((reason, sentence))` when not.
/// What a typed VOID paper told: its kit id, since when, until when it is still needed (for the answer of `--verify`).
static VOID_INFO: std::sync::Mutex<Option<(String, Option<String>, Option<String>)>> = std::sync::Mutex::new(None);

fn prove_secret(a: &Args, master: &SecretKey, secret: &Secret) -> Result<(SecretKey, String), (&'static str, String)> {
    let other = |m: String| ("other_key", m);
    let rec = match note(a, "recovery", &[("make", "false")]).ok().and_then(|j| j.get("record").and_then(auth::kit::RecoveryRecord::from_json)) {
        Some(r) => r,
        None => return Err(other("this installation has no recovery key yet: `wmv backup kit` makes it".to_string())),
    };
    let k = recovery::derive(secret, &rec.params).map_err(|mib| other(format!("the recovery key cannot be derived here: {} MiB of memory are needed and could not be had; stop the wmv service or use a larger machine", mib)))?;
    let id = recovery::kit_id_text(&k);
    if id != rec.kit_id {
        // a paper this installation made and a rotation voided (`--new-kit`): its public numbers are kept, so its id CAN be computed (rows 57 / K20)
        if let Ok(j) = note_verb(a, "rotate-note", "retired", &[]) {
            if let Some(Json::Arr(list)) = j.get("records") {
                for r in list {
                    let Some(old) = auth::kit::RecoveryRecord::from_json(r) else { continue };
                    if let Ok(kk) = recovery::derive(secret, &old.params) {
                        if recovery::kit_id_text(&kk) == old.kit_id {
                            let (since, until) = (r.str("void_since").map(str::to_string), r.str("needed_until").map(str::to_string));
                            let msg = format!("that recovery key (kit id {}, kit {}) is void since {}{}: this installation's kit id is now {}", old.kit_id, old.kit_no, since.as_deref().unwrap_or("?"), until.as_deref().map_or(String::new(), |u| format!(", still needed for backups up to {}", &u[..u.len().min(10)])), rec.kit_id);
                            *VOID_INFO.lock().unwrap_or_else(|e| e.into_inner()) = Some((old.kit_id.clone(), since, until));
                            return Err(("void", msg));
                        }
                    }
                }
            }
        }
        // a stranger's id cannot be computed without its salt: only this installation's kit id is named
        return Err(other(format!("that is a recovery key, but not this installation's: this installation's kit id is {}", rec.kit_id)));
    }
    let lock_path = a.data_dir().join(auth::kit::LOCK_FILE);
    if !lock_path.exists() {
        // the live lock is made at the first backup or the first kit; make sure it is there
        let _ = note(a, "recovery", &[("make", "true")]);
    }
    let lock = std::fs::read(&lock_path).map_err(|e| other(format!("{}: {}", lock_path.display(), db::master::reason(&e))))?;
    match recovery::open_lock(&lock, &k) {
        Ok(m) if crypto::ct_eq(m.as_bytes(), master.as_bytes()) => Ok((k, id)),
        _ => Err(other(format!("that recovery key has this installation's kit id {} but does not open the live lock to this installation's master key", rec.kit_id))),
    }
}

fn run_verify(a: &Args, master: &SecretKey, json: bool) -> i32 {
    let master_id = recovery::id_of(master);
    let (ok, typed_id, reason, group, mut marked, mut kept_at): (bool, Option<String>, Option<&str>, Option<u8>, bool, Option<String>);
    let mut proved: Option<SecretKey> = None;
    let mut installation = String::new();
    let mut installation_no: Option<u32> = None;
    let mut message = String::new();
    let mut wrong_passphrase = false;
    let source = if a.opt("kit-file").is_some() { "sealed_file" } else { "typed" };
    let got = match a.opt("kit-file") {
        None => read_key(),
        Some(f) => match read_sealed(f) {
            Ok(Sealed::Key(t)) => Got::Key(t),
            Ok(Sealed::Bad(e, m)) => Got::Bad(e, m),
            Ok(Sealed::Passphrase(m)) => {
                wrong_passphrase = true;
                Got::Bad(recovery::FormError::form(), m)
            }
            Err((2, m)) => {
                oslayer::errln!("wmv backup: {}", m);
                return 2;
            }
            Err((_, m)) => return fail("backup", &m),
        },
    };
    // this installation's kit id is told in every answer (a stranger's cannot be computed, so it is only ever this one)
    if let Ok(j) = note(a, "recovery", &[("make", "false")]) {
        if let Some(r) = j.get("record").and_then(auth::kit::RecoveryRecord::from_json) {
            installation_no = Some(r.kit_no);
            installation = r.kit_id;
        }
    }
    match got {
        Got::Bad(e, m) => {
            ok = false;
            typed_id = None;
            reason = Some(if wrong_passphrase { "passphrase" } else { e.reason.word() });
            group = e.group;
            marked = false;
            kept_at = None;
            message = m;
        }
        Got::Key(t) => {
            match prove_secret(a, master, &t) {
                Ok((k, id)) => {
                    ok = true;
                    reason = None;
                    typed_id = Some(id);
                    proved = Some(k);
                }
                Err((r, m)) => {
                    ok = false;
                    reason = Some(r);
                    typed_id = if r == "void" { VOID_INFO.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|v| v.0.clone()) } else { None };
                    message = m;
                }
            }
            group = None;
            marked = false;
            kept_at = None;
        }
    }
    // --mark-kept: only with the right key typed in this very run, proven to the server by a one-time nonce
    if ok && a.flag("mark-kept") {
        let k = proved.as_ref().expect("a proved key");
        let done = (|| -> Result<String, String> {
            let n = note(a, "nonce", &[])?;
            let nonce = n.str("nonce").ok_or("no nonce was given")?.to_string();
            let bytes: Vec<u8> = (0..nonce.len() / 2).map(|i| u8::from_str_radix(&nonce[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
            let proof = crypto::to_hex(&recovery::proof(k, &installation, &bytes));
            let k = note(a, "kept", &[("nonce", &nonce), ("proof", &proof), ("source", source)])?;
            Ok(k.str("kept_at").unwrap_or("").to_string())
        })();
        match done {
            Ok(at) => {
                marked = true;
                kept_at = Some(at);
            }
            Err(m) => {
                oslayer::errln!("wmv backup: the key is right, but it could not be recorded as kept: {}", m);
                let _ = note(a, "verified", &[("typed-id", typed_id.as_deref().unwrap_or("none")), ("ok", "true"), ("reason", "none"), ("marked", "false"), ("source", source)]);
                return 1;
            }
        }
    }
    // the trace: a wrong key leaves one, a right one too; a malformed line (form, group, checksum) none
    if (typed_id.is_some() || wrong_passphrase || reason == Some("other_key") || reason == Some("void")) && !(ok && marked) {
        let r = note(a, "verified", &[("typed-id", typed_id.as_deref().unwrap_or("none")), ("ok", if ok { "true" } else { "false" }), ("reason", reason.unwrap_or("none")), ("marked", "false"), ("source", source)]);
        if let Err(m) = r {
            oslayer::errln!("wmv backup: the check could not be written to the audit: {}", m);
        }
    } else if ok && marked {
        // the kept entry is the trace; the verification entry says it was marked
        let _ = note(a, "verified", &[("typed-id", typed_id.as_deref().unwrap_or("none")), ("ok", "true"), ("reason", "none"), ("marked", "true"), ("source", source)]);
    }
    drop(proved);
    if json {
        let g = |v: Option<String>| v.map_or(Json::Null, |s| jx::s(&s));
        let void = if reason == Some("void") { VOID_INFO.lock().unwrap_or_else(|e| e.into_inner()).clone() } else { None };
        let mut extra: Vec<(&str, Json)> = Vec::new();
        if let Some((_, since, until)) = &void {
            extra.push(("void_since", g(since.clone())));
            extra.push(("needed_until", g(until.clone())));
        }
        let mut members = vec![
                ("ok", jx::b(ok)),
                ("kit_no", if ok { installation_no.map_or(Json::Null, |n| jx::n(n as u64)) } else { Json::Null }),
                ("kit_id", g(typed_id)),
                ("installation_kit_id", jx::s(&installation)),
                ("master_id", jx::s(&master_id)),
                ("reason", reason.map_or(Json::Null, jx::s)),
                ("group", group.map_or(Json::Null, |n| jx::n(n as u64))),
                ("marked", jx::b(marked)),
                ("kept_at", g(kept_at.take())),
                ("source", jx::s(source)),
        ];
        members.extend(extra);
        oslayer::outln!("{}", jx::obj(members).to_text());
    } else if ok {
        oslayer::outln!("yes: this is the recovery key of this installation (kit id {}){}", installation, if marked { "; recorded as kept" } else { "" });
    } else {
        oslayer::errln!("wmv backup: no: {}", message);
        oslayer::outln!("no: {}", message);
    }
    if ok {
        0
    } else {
        1
    }
}

// ---- wmv key restore ----------------------------------------------------------------------------------------------------------------

fn stamp_now() -> String {
    db::backup::names::stamp_of(db::backup::names::ms_now())
}

/// Writes the key file `f` (64 hexadecimal characters and a newline, mode 0600) through `f.new`, read back and compared, renamed in place.
pub(crate) fn write_key_file(f: &Path, key: &SecretKey) -> Result<(), String> {
    let mut new = f.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let _ = std::fs::remove_file(&new);
    let mut t = crypto::to_hex(key.as_bytes()).into_bytes();
    t.push(b'\n');
    let r = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new).and_then(|mut h| h.write_all(&t).and_then(|_| h.sync_all()));
    crypto::wipe(&mut t);
    r.map_err(|e| format!("{}: {}", new.display(), db::master::reason(&e)))?;
    let back = db::master::load(&new).map_err(|m| format!("the new key file {} could not be read back: {}", new.display(), m));
    match back {
        Ok(k) if crypto::ct_eq(k.as_bytes(), key.as_bytes()) => {}
        Ok(_) => {
            let _ = std::fs::remove_file(&new);
            return Err(format!("the new key file {} did not read back as the key written", new.display()));
        }
        Err(m) => {
            let _ = std::fs::remove_file(&new);
            return Err(m);
        }
    }
    std::fs::rename(&new, f).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("{}: {}", f.display(), db::master::reason(&e))
    })?;
    sync_dir(f.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")));
    Ok(())
}

/// True when `key` opens the system database's key file in `data_dir` (authenticated).
pub(crate) fn opens_system(data_dir: &Path, key: &SecretKey) -> Result<bool, String> {
    let paths = db::Paths::of(&data_dir.join(auth::SYSTEM_NAME));
    match db::keyfile::read_v2(&paths, key) {
        Ok(_) => Ok(true),
        Err(db::Error::Missing(_)) => Err(format!("{} holds no system database to prove the key against: restore the databases first (`wmv install --restore`)", data_dir.display())),
        Err(_) => Ok(false),
    }
}

/// K16: the typed secret opens `DATA/recovery.lock` (else, when that file is gone, the lock of the newest backup under `DATA/backups`) and
/// gives the master key, the kit id and the kit's number.  The sentence on a refusal names THIS installation's kit id only: a stranger's
/// cannot be computed without its salt.
fn master_from_lock(data: &Path, secret: &Secret) -> Result<(SecretKey, String, u32), String> {
    let path = data.join(auth::kit::LOCK_FILE);
    match std::fs::read(&path) {
        Ok(lock) => {
            let h = recovery::read_lock(&lock).map_err(|e| format!("{}: {}", path.display(), e.message()))?;
            let k = recovery::derive(secret, &h.params).map_err(|mib| format!("the recovery key cannot be derived here: {} MiB of memory are needed and could not be had; stop the wmv service or use a larger machine", mib))?;
            match recovery::open_lock(&lock, &k) {
                Ok(master) => Ok((master, h.kit_id_text(), h.kit_no)),
                Err(recovery::LockError::Wrong) => Err(format!("that recovery key does not open this installation's lock: this installation's kit id is {}. Nothing was changed", h.kit_id_text())),
                Err(e) => Err(format!("{}: {}", path.display(), e.message())),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let un = recovery::unlock_backups(&db::backup::root_of(data), secret).map_err(|m| format!("{} is missing and the backups do not give a lock: {}", path.display(), m))?;
            Ok((un.master, un.kit_id, un.kit_no))
        }
        Err(e) => Err(format!("{}: {}", path.display(), db::master::reason(&e))),
    }
}

pub fn run_key(raw: &[Vec<u8>]) -> i32 {
    secret::harden_for_derivation();
    if let Err(c) = scan_options(raw, "key") {
        return c;
    }
    let a = match Args::parse(raw, &["data-dir", "key-file", "format", "socket", "kit-file", "kit-out"], &["recovery-key-stdin", "help", "passphrase", "new-kit", "resume", "after-theft", "pause", "revoke-tokens"]) {
        Ok(a) => a,
        Err(m) => return usage("key", &format!("{}\n{}", m, KEY_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", KEY_USAGE);
        return 0;
    }
    match a.pos.first().map(String::as_str) {
        Some("restore") => {}
        Some("status") => return crate::rotcli::run_status(&a),
        Some("rotate") => return crate::rotcli::run_rotate(&a),
        Some("rekey") => return crate::rotcli::run_rekey(&a),
        Some(other) => return usage("key", &format!("{:?} is not a key command: there are `restore`, `status`, `rotate` and `rekey`\n{}", if { let u = other.to_ascii_uppercase(); u.starts_with("WMV") || u.starts_with("TFMD") } { "(that)" } else { other }, KEY_USAGE)),
        None => return usage("key", &format!("say what to do\n{}", KEY_USAGE)),
    }
    if let Err(c) = refuse_words(&a, 1, "key") {
        return c;
    }
    let json = match json_format(&a) {
        Ok(j) => j,
        Err(m) => return crate::admin::fail_or_usage("key", &m),
    };
    let (secret, source) = match key_for(&a, "key", "the recovery key is needed: add --recovery-key-stdin and type it (at a terminal) or pipe it in, or --kit-file FILE for a sealed kit file; the key is never an option or an argument") {
        Ok(x) => x,
        Err(c) => return c,
    };
    let data = a.data_dir();
    // the secret opens the lock `DATA/recovery.lock` (K16), or the lock of the newest backup in DATA/backups, and gives the master key
    let (master, kit_id, kit_no) = match master_from_lock(&data, &secret) {
        Ok(x) => x,
        Err(m) => return fail("key", &m),
    };
    drop(secret);
    // installed is the installation's own unit being there - never the credential's existence (a lost credential is what this is for)
    let installed = installed_form(&a);
    if !installed && a.opt("key-file").is_none() && text::wmvenv::var_os(db::master::ENV_KEY_FILE).is_none_or(|v| v.is_empty()) && machine_is_installed() {
        return fail("key", "this machine has WebMV installed, and the master key's place cannot be told from here (a credentials directory is set): name a key file with --key-file FILE, or run it without CREDENTIALS_DIRECTORY; no plain key file is written on an installed machine");
    }
    // the typed key must open this installation's system key file before anything is written
    let master_id = recovery::id_of(&master);
    match opens_system(&data, &master) {
        Ok(true) => {}
        Ok(false) => {
            let theirs = std::fs::read(db::Paths::of(&data.join(auth::SYSTEM_NAME)).key).ok().and_then(|b| db::keyfile::master_id_in(&b)).map(|s| s.to_ascii_uppercase()).unwrap_or_else(|| "(unreadable)".to_string());
            return fail("key", &format!("the recovery key (kit id {}) opens a lock, but its master key (id {}) does not open this installation's system key file: that file was made under the master key {} (its id)", kit_id, master_id, theirs));
        }
        Err(m) => return fail("key", &m),
    }
    let stamp = stamp_now();
    let (written, replaced): (String, Option<String>) = if installed {
        if !may_seal() {
            return fail("key", "re-sealing the machine's key needs root: run it with sudo");
        }
        // the credential is replaced only when it is missing, cannot be opened or does not open `system`
        let cred = cred_path();
        let current = Path::new(&cred);
        let mut replaced = None;
        if current.exists() {
            match unseal_credential() {
                Ok(k) if opens_system(&data, &k).unwrap_or(false) => return fail("key", &format!("{} opens this installation's system database already: nothing to restore", cred)),
                _ => {
                    let kept = format!("{}.replaced-{}", cred, stamp);
                    if let Err(e) = std::fs::rename(current, &kept) {
                        return fail("key", &format!("{}: {}", kept, db::master::reason(&e)));
                    }
                    replaced = Some(kept);
                }
            }
        }
        let new = format!("{}.new", cred);
        let _ = std::fs::remove_file(&new);
        if let Some(dir) = Path::new(&cred).parent() {
            if !dir.exists() {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        let mut hex = crypto::to_hex(master.as_bytes()).into_bytes();
        hex.push(b'\n');
        let sealed = creds(&["encrypt", "--with-key=auto", &format!("--name={}", CRED_NAME), "-", &new], Some(&hex));
        let checked = sealed.and_then(|_| creds(&["decrypt", &format!("--name={}", CRED_NAME), &new, "-"], None)).and_then(|mut back| {
            let same = crypto::ct_eq(&back, &hex);
            crypto::wipe(&mut back);
            if same {
                Ok(())
            } else {
                Err("the sealed credential did not read back as the key".to_string())
            }
        });
        crypto::wipe(&mut hex);
        if let Err(m) = checked.and_then(|_| std::fs::rename(&new, &cred).map_err(|e| format!("{}: {}", cred, db::master::reason(&e)))) {
            let _ = std::fs::remove_file(&new);
            if let Some(k) = &replaced {
                let _ = std::fs::rename(k, &cred);
            }
            return fail("key", &m);
        }
        (cred.clone(), replaced)
    } else {
        let f = match a.opt("key-file") {
            Some(f) => PathBuf::from(f),
            None => match text::wmvenv::var_os(db::master::ENV_KEY_FILE).filter(|v| !v.is_empty()) {
                Some(v) => PathBuf::from(v),
                None => db::master::next_to(&data.join(auth::SYSTEM_NAME)),
            },
        };
        let mut replaced = None;
        if std::fs::symlink_metadata(&f).is_ok() {
            let opens = db::master::load(&f).ok().map(|k| opens_system(&data, &k).unwrap_or(false)).unwrap_or(false);
            if opens {
                return fail("key", &format!("the key file {} opens this installation's system database already: nothing to restore", f.display()));
            }
            // a wrong folder must not cost a key that still opens something: the old file is kept
            let mut kept = f.as_os_str().to_owned();
            kept.push(format!(".replaced-{}", stamp));
            let kept = PathBuf::from(kept);
            if let Err(e) = std::fs::rename(&f, &kept) {
                return fail("key", &format!("{}: {}", kept.display(), db::master::reason(&e)));
            }
            replaced = Some(kept.display().to_string());
        }
        if let Err(m) = write_key_file(&f, &master) {
            if let Some(k) = &replaced {
                let _ = std::fs::rename(k, &f);
            }
            return fail("key", &m);
        }
        (f.display().to_string(), replaced)
    };
    // every database whose key file this key does not open is said
    let mut unopened: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&data) {
        for e in rd.flatten() {
            if let Some(n) = e.file_name().to_str().and_then(|n| n.strip_suffix(".wmv").or_else(|| n.strip_suffix(db::OLD_DATA_EXT))) {
                if db::keyfile::read_any(&db::Paths::of(&data.join(n)), &master).is_err() && data.join(format!("{}.key", n)).exists() {
                    unopened.push(n.to_string());
                }
            }
        }
    }
    unopened.sort();
    // the audit entry (the key is in the file now: the system database can be opened here, or the running server told)
    let mut tell = Args { pos: Vec::new(), opts: a.opts.clone(), flags: Default::default() };
    if installed {
        tell.opts.remove("key-file");
    } else {
        tell.opts.insert("key-file".to_string(), vec![written.clone()]);
    }
    let _ = note(&tell, "key-restored", &[("kit-id", &kit_id), ("key-file-written", &written), ("source", source)]);
    if json {
        oslayer::outln!(
            "{}",
            jx::obj(vec![
                ("state", jx::s("resealed")),
                ("source", jx::s(source)),
                ("kit_id", jx::s(&kit_id)),
                ("kit_no", jx::n(kit_no as u64)),
                ("master_id", jx::s(&master_id)),
                ("key_file", jx::s(&written)),
                ("replaced", replaced.as_deref().map_or(Json::Null, jx::s)),
                ("unopened", Json::Arr(unopened.iter().map(|n| jx::s(n)).collect())),
            ])
            .to_text()
        );
    } else {
        oslayer::outln!("the master key (id {}) is back in {}{}", master_id, written, replaced.as_ref().map_or(String::new(), |r| format!("; the file it replaced is kept as {}", r)));
        if installed {
            oslayer::outln!("restart the service so it reads the new credential: sudo systemctl restart wmv");
        }
        if !unopened.is_empty() {
            oslayer::outln!("this key does not open the key files of: {}", unopened.join(", "));
        }
    }
    0
}

// ---- wmv install --restore -----------------------------------------------------------------------------------------------------------

/// `wmv install --restore DIR --recovery-key-stdin --data-dir D --key-file F`: the development form (no root, nothing of the machine
/// changes).  The key becomes THIS installation's master key (the key file F) and every database found in DIR is restored into D.
pub fn run_install_restore(raw: &[Vec<u8>]) -> i32 {
    secret::harden_for_derivation();
    if let Err(c) = scan_options(raw, "install") {
        return c;
    }
    let a = match Args::parse(raw, &["restore", "data-dir", "key-file", "format", "user", "socket", "kit-file"], &["recovery-key-stdin", "help", "local"]) {
        Ok(a) => a,
        Err(m) => return usage("install", &format!("{}\n{}", m, INSTALL_RESTORE_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", INSTALL_RESTORE_USAGE);
        return 0;
    }
    if let Err(c) = refuse_words(&a, 0, "install") {
        return c;
    }
    let json = match json_format(&a) {
        Ok(j) => j,
        Err(m) => return crate::admin::fail_or_usage("install", &m),
    };
    let dir = match a.opt("restore") {
        Some(d) => PathBuf::from(d),
        None => return usage("install", INSTALL_RESTORE_USAGE),
    };
    if a.opt("data-dir").is_none() {
        return usage("install", &format!("--restore with neither DOMAIN, --local nor --data-dir: name a domain or --local (the real install, as root), or --data-dir D --key-file F (the development form)\n{}", INSTALL_RESTORE_USAGE));
    }
    let (secret, source) = match key_for(&a, "install", "the recovery key is needed: add --recovery-key-stdin and type it (at a terminal) or pipe it in, or --kit-file FILE for a sealed kit file; the key is never an option or an argument. Nothing was made") {
        Ok(x) => x,
        Err(c) => return c,
    };
    let data = a.data_dir();
    let f = match a.opt("key-file") {
        Some(f) => PathBuf::from(f),
        None => db::master::next_to(&data.join(auth::SYSTEM_NAME)),
    };
    // every chosen backup's lock is opened with the typed secret before anything is written; a backup with no `recovery` member is refused by name
    let unlocked = match recovery::unlock_backups(&dir, &secret) {
        Ok(u) => u,
        Err(m) => return fail("install", &format!("{}. Nothing was made", m)),
    };
    let kit = auth::instrestore::Adopted { secret: &secret, unlocked: &unlocked };
    let done = match auth::instrestore::restore_from(&data, &dir, &kit, auth::instrestore::KeyTarget::File(&f), &oslayer::capture::actor("wmv install (command line)"), source, None) {
        Ok(d) => d,
        Err(m) => return fail("install", &format!("{}. Nothing was made", m)),
    };
    let master_id = recovery::id_of(&unlocked.master);
    let dbs: Vec<Json> = done.databases.iter().map(|d| jx::obj(vec![("db", jx::s(&d.db)), ("stamp", jx::s(&d.stamp)), ("line", jx::n(d.line)), ("archive_position", jx::n(d.archive_position)), ("records", jx::n(d.records))])).collect();
    if json {
        oslayer::outln!(
            "{}",
            jx::obj(vec![
                ("state", jx::s("restored")),
                ("source", jx::s(source)),
                ("kit_id", jx::s(&unlocked.kit_id)),
                ("kit_no", jx::n(unlocked.kit_no as u64)),
                ("master_id", jx::s(&master_id)),
                ("key_file", jx::s(&f.display().to_string())),
                ("databases", Json::Arr(dbs)),
                ("quiet", jx::b(true)),
                ("system_database", jx::s(if done.system_new { "new" } else { "restored" })),
            ])
            .to_text()
        );
    } else {
        oslayer::outln!("restored {} database(s) into {} under the master key {} (written to {})", done.databases.len(), data.display(), master_id, f.display());
        for d in &done.databases {
            oslayer::outln!("  {}\tbackup {}\tposition {}\t{} records", d.db, if d.stamp.is_empty() { "(new)" } else { &d.stamp }, d.archive_position, d.records);
        }
        if done.system_new {
            oslayer::outln!("the folder held no backup of the system database: a new one was made, with no people in it (`wmv user add NAME --admin`)");
        }
        oslayer::outln!("the databases start quiet: jobs paused and the AI, API and helper switches off (`wmv backup status` says what to turn on)");
    }
    0
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_test_seams_are_honoured_in_debug_builds_only() {
        assert_eq!(super::SEAMS_HONOURED, cfg!(debug_assertions));
        // (a release build also fails to compile if the constant were true: the `const _` assertion above)
    }
}

/// The usage a person sees for `wmv key` and the kit's text, for the tests.
pub fn texts() -> (&'static str, &'static str, &'static str) {
    (KIT_USAGE, KEY_USAGE, INSTALL_RESTORE_USAGE)
}
