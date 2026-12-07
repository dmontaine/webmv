// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv install` and `wmv uninstall` (server design section 5, E3c). The steps are in `steps`,
//! the texts they write in `text`, and every touch of the machine goes through `host::Host`, so
//! the tests and `--root DIR` never run a system command.

pub mod host;
pub mod steps;
pub mod text;

use host::{Host, RealHost, RehearsalHost};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use text::{valid_domain, Target};

const INSTALL_USAGE: &str = "Usage:
  wmv install DOMAIN       serve https://DOMAIN/ (Caddy gets the certificate; the name must point at this machine)
  wmv install --local      serve https://localhost/ for this machine only
  --user NAME              the person who becomes the first admin (default: the user who ran sudo, $SUDO_USER; never root)
Run as root, once, with sudo as yourself. Debian 13 or later, Ubuntu 26.04 or later, or a system based on either. On a machine with a TPM it also installs the system's TPM libraries. Without sudo, become root with su - and name the first admin with --user NAME. The install adds Caddy's own apt repository (its key is checked
against a fingerprint built into WebMV) and installs Caddy from it; it needs curl (or wget), gpg and apt.
  --root DIR               rehearse: write the files under DIR and only print the commands (nothing on this machine changes)
  --restore DIR            bring a whole installation back on this machine from backups carried here (DIR holds NAME/STAMP/ folders):
                           with --recovery-key-stdin, the typed recovery key becomes this machine's master key (sealed with systemd-creds)
                           and every database in DIR is restored, instead of a new first database and admin; never with --root
  --recovery-key-stdin     read the recovery key from standard input (one line, or group by group at a terminal): never an option or an argument
  --kit-file FILE          instead of --recovery-key-stdin: the key from a passphrase-sealed kit file (`wmv backup kit --out FILE --passphrase`);
                           the passphrase is read once from standard input, never an option
  (without DOMAIN and --local, `--restore DIR --recovery-key-stdin --data-dir D --key-file F` is the development form: no root, nothing of the machine changes)";

const UNINSTALL_USAGE: &str = "Usage:
  wmv uninstall            stop and remove the service and the Caddy configuration; keep the data, the sealed key, Caddy and its apt repository
  wmv uninstall --purge    also delete the data, the sealed key, the program, the system user and the repository files WebMV wrote
                           (asks you to type a sentence; the caddy package stays installed)
  --root DIR               rehearse under DIR (nothing on this machine changes)";

struct Parsed {
    positional: Vec<String>,
    local: bool,
    purge: bool,
    root: Option<PathBuf>,
    user: Option<String>,
    restore: Option<PathBuf>,
    key_stdin: bool,
    /// `--kit-file FILE`: the key from a passphrase-sealed kit file instead of the typed one.
    kit_file: Option<String>,
}

fn parse(raw: &[Vec<u8>], usage: &str) -> Result<Parsed, String> {
    let mut p = Parsed { positional: Vec::new(), local: false, purge: false, root: None, user: None, restore: None, key_stdin: false, kit_file: None };
    let mut it = raw.iter().map(|b| String::from_utf8_lossy(b).into_owned());
    while let Some(a) = it.next() {
        match a.as_str() {
            "--local" => p.local = true,
            "--purge" => p.purge = true,
            "--root" => p.root = Some(PathBuf::from(it.next().ok_or_else(|| format!("--root needs a directory\n{}", usage))?)),
            "--user" => p.user = Some(it.next().ok_or_else(|| format!("--user needs a name\n{}", usage))?),
            "--restore" => p.restore = Some(PathBuf::from(it.next().ok_or_else(|| format!("--restore needs the folder of backups\n{}", usage))?)),
            "--recovery-key-stdin" => p.key_stdin = true,
            "--kit-file" => p.kit_file = Some(it.next().ok_or_else(|| format!("--kit-file needs the sealed kit file\n{}", usage))?),
            "--help" | "-h" => return Err(usage.to_string()),
            s if s.starts_with("--") => return Err(format!("unknown option {}\n{}", s, usage)),
            _ => p.positional.push(a),
        }
    }
    Ok(p)
}

/// The host for a run: the machine, or a rehearsal under `--root`.
fn make_host(root: &Option<PathBuf>) -> Result<Box<dyn Host>, String> {
    match root {
        None => Ok(Box::new(RealHost::new())),
        Some(r) if r.as_os_str() == "/" => Ok(Box::new(RealHost::new())),
        Some(r) => {
            if !r.is_dir() {
                return Err(format!("--root {}: no such directory", r.display()));
            }
            Ok(Box::new(RehearsalHost::new(r)))
        }
    }
}

/// `wmv install`.
pub fn run_install(raw: &[Vec<u8>]) -> i32 {
    run_install_with(raw, &mut std::io::stdin().lock(), &mut std::io::stdout())
}

pub fn run_install_with(raw: &[Vec<u8>], stdin: &mut dyn BufRead, out: &mut dyn Write) -> i32 {
    let fail = |m: &str| {
        eprintln!("wmv install: {}", m);
        1
    };
    let p = match parse(raw, INSTALL_USAGE) {
        Ok(p) => p,
        Err(m) => return fail(&m),
    };
    // Bringing an installation back: the key is typed, never read from an option; a rehearsal never reads one.
    let adopt_from = p.restore.clone();
    if adopt_from.is_some() {
        // a run that derives (the recovery lock's Argon2id at 64 MiB, a sealed file's key) never pins its future memory (backups stage 6, row 118)
        oslayer::secret::harden_for_derivation();
        if p.root.is_some() {
            eprintln!("wmv install: a rehearsal (--root) never reads a recovery key: leave out --restore, or run it for real");
            return 2;
        }
        if p.kit_file.is_some() && p.key_stdin {
            eprintln!("wmv install: --kit-file and --recovery-key-stdin both read the key: say one of them");
            return 2;
        }
        if !p.key_stdin && p.kit_file.is_none() {
            return fail("the recovery key is needed: add --recovery-key-stdin and type it (at a terminal) or pipe it in, or --kit-file FILE for a sealed kit file; it is never an option or an argument. Nothing was changed");
        }
    }
    // Who becomes the first admin is settled before anything is asked or changed.
    let admin = if adopt_from.is_some() {
        String::new()
    } else {
        match steps::first_admin_name(p.user.as_deref(), std::env::var("SUDO_USER").ok().as_deref()) {
            Ok(n) => n,
            Err(m) => return fail(&m),
        }
    };
    let target = if p.local {
        if !p.positional.is_empty() {
            return fail(&format!("give a domain or --local, not both\n{}", INSTALL_USAGE));
        }
        Target::Local
    } else {
        let name = match p.positional.as_slice() {
            [d] => d.clone(),
            [] => {
                // The one question the installer asks.
                let _ = write!(out, "Domain name for this WebMV (for example db.example.com), or `local` for this machine only: ");
                let _ = out.flush();
                let mut l = String::new();
                if stdin.read_line(&mut l).unwrap_or(0) == 0 {
                    return fail(&format!("no domain given\n{}", INSTALL_USAGE));
                }
                l.trim().to_string()
            }
            _ => return fail(&format!("one domain only\n{}", INSTALL_USAGE)),
        };
        if name == "local" {
            Target::Local
        } else {
            let d = name.to_ascii_lowercase();
            if !valid_domain(&d) {
                return fail(&format!("`{}` is not a domain name (letters, digits, hyphens and dots, like db.example.com); use --local for this machine only", name));
            }
            Target::Domain(d)
        }
    };
    let mut host = match make_host(&p.root) {
        Ok(h) => h,
        Err(m) => return fail(&m),
    };
    if p.root.as_ref().is_some_and(|r| r.as_os_str() != "/") {
        let _ = writeln!(out, "(rehearsal under {}: files are written there, no command is run)", p.root.as_ref().unwrap().display());
    }
    // the key, typed (the real install is root's, on a machine that has no WebMV yet)
    let typed = match &adopt_from {
        Some(_) => match p.kit_file.as_deref() {
            Some(f) => match db::sealedkit::open_path(f) {
                Ok(db::sealedkit::Opened::Key(t)) => Some(t),
                Ok(db::sealedkit::Opened::Bad(_, m)) | Ok(db::sealedkit::Opened::Passphrase(m)) => return fail(&format!("{}. Nothing was changed", m)),
                Err((_, m)) => return fail(&format!("{}. Nothing was changed", m)),
            },
            None => match db::recoveryin::read_key() {
                db::recoveryin::Got::Key(t) => Some(t),
                db::recoveryin::Got::Bad(_, m) => return fail(&format!("{}. Nothing was changed", m)),
            },
        },
        None => None,
    };
    let adopt = match (&adopt_from, &typed) {
        (Some(dir), Some(t)) => Some(steps::Adopt { secret: t, backups: dir }),
        _ => None,
    };
    match steps::install_with(host.as_mut(), &target, &admin, adopt, out) {
        Ok(r) => {
            let _ = write!(out, "{}", steps::final_message(&r));
            0
        }
        Err(m) => fail(&m),
    }
}

/// `wmv uninstall`.
pub fn run_uninstall(raw: &[Vec<u8>]) -> i32 {
    run_uninstall_with(raw, &mut std::io::stdin().lock(), &mut std::io::stdout())
}

pub fn run_uninstall_with(raw: &[Vec<u8>], stdin: &mut dyn BufRead, out: &mut dyn Write) -> i32 {
    let fail = |m: &str| {
        eprintln!("wmv uninstall: {}", m);
        1
    };
    let p = match parse(raw, UNINSTALL_USAGE) {
        Ok(p) => p,
        Err(m) => return fail(&m),
    };
    if p.local || !p.positional.is_empty() {
        return fail(UNINSTALL_USAGE);
    }
    let mut host = match make_host(&p.root) {
        Ok(h) => h,
        Err(m) => return fail(&m),
    };
    match steps::uninstall(host.as_mut(), p.purge, stdin, out) {
        Ok(()) => 0,
        Err(m) => fail(&m),
    }
}
