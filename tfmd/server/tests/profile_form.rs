// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-33 (names table `shared/df33-names.md`, T2, T2b, T3): a server decides its own form - installed or development - not the machine.
//! Each test runs a SPAWNED debug `wmv serve` with its own environment (the `WMV_INSTALL_ROOT` seam holding the install's unit, and
//! `CREDENTIALS_DIRECTORY` only for the child that is to have it - never in this process, which would flip `default_key_file` for
//! the sibling tests).  The person asking is this test's own user, never root (a test run as root has nothing to show and returns).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The debug `wmv` the workspace built (the seams are honoured only in a debug build).
fn wmv_bin() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/debug/wmv");
    assert!(p.exists(), "{} is not built: `cargo build --offline -p wmv` first", p.display());
    p
}

const DENIED: &str = "profile.denied: the profile is set by root at the machine; user";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    data: PathBuf,
    key: PathBuf,
    server: Option<Child>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(mut c) = self.server.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// `installed_data`: the server's data is the seam's `var/lib/wmv` (the installation's), else its own folder.  The unit is present either way.
    fn new(tag: &str, installed_data: bool) -> Fx {
        let dir = PathBuf::from(format!("/home/don/vs/df33-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("etc/systemd/system")).unwrap();
        std::fs::create_dir_all(root.join("var/lib")).unwrap();
        std::fs::write(root.join("etc/systemd/system/wmv.service"), "[Unit]\nDescription=WebMV (a test's stand-in)\n").unwrap();
        let key = dir.join("master.key");
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
        f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
        drop(f);
        let data = if installed_data { root.join("var/lib/wmv") } else { dir.join("data") };
        let fx = Fx { dir, root, data, key, server: None };
        let o = fx.cmd().args(["db", "create", "main"]).arg("--data-dir").arg(&fx.data).arg("--key-file").arg(&fx.key).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let o = fx.cmd().args(["user", "add", "admin1", "--admin", "--generate-password"]).arg("--data-dir").arg(&fx.data).arg("--key-file").arg(&fx.key).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        fx
    }

    /// A child's command: the seam set, nothing of the machine's credential or key.
    fn cmd(&self) -> Command {
        let mut c = Command::new(wmv_bin());
        c.env_remove("WMV_MASTER_KEY_FILE").env_remove("CREDENTIALS_DIRECTORY").env("WMV_INSTALL_ROOT", &self.root);
        c
    }

    /// Starts the server; `credentials`: a folder to hand it as `CREDENTIALS_DIRECTORY` (and then it names no key file).
    fn start(&mut self, credentials: Option<&Path>) {
        let sock = self.dir.join("wmv.sock");
        let mut c = self.cmd();
        c.args(["serve", "--port", "0", "--socket"]).arg(&sock).arg("--data-dir").arg(&self.data);
        match credentials {
            Some(d) => {
                c.env("CREDENTIALS_DIRECTORY", d);
            }
            None => {
                c.arg("--key-file").arg(&self.key);
            }
        }
        let mut child = c.stderr(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let mut err = BufReader::new(child.stderr.take().unwrap());
        let t0 = Instant::now();
        let mut seen = String::new();
        loop {
            let mut l = String::new();
            if err.read_line(&mut l).unwrap() == 0 || t0.elapsed() > Duration::from_secs(30) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("wmv serve did not start: {}", seen);
            }
            if l.contains("\"msg\":\"listening\"") {
                break;
            }
            seen.push_str(&l);
        }
        std::mem::forget(err);
        self.server = Some(child);
    }

    /// A command by this user against the running server (no key: only the server can answer).
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = self.cmd().args(args).arg("--data-dir").arg(&self.data).output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    /// The system audit chain's entry count, as `wmv audit verify --db system` says it.
    fn system_entries(&self) -> u64 {
        let (c, out, err) = self.run(&["audit", "verify", "--db", "system"]);
        assert_eq!(c, 0, "{}{}", out, err);
        let n = out.split("audit chain of ").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse().ok());
        n.unwrap_or_else(|| panic!("no entry count in {:?}", out))
    }
}

fn not_root() -> bool {
    oslayer::effective_uid() != Some(0)
}

#[test]
fn t2_a_development_server_on_its_own_data_lets_its_owner_set_the_profile_though_the_unit_is_present() {
    if !not_root() {
        return;
    }
    let mut fx = Fx::new("t2", false);
    fx.start(None);
    let before = fx.system_entries();
    let (c, out, err) = fx.run(&["profile", "set", "learning", "--confirm", "learning"]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("-> learning"), "{}", out);
    let (c, out, err) = fx.run(&["profile", "show"]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(out.contains("profile: learning"), "{}", out);
    // one profile.changed entry (the verify itself adds none; the change adds one or more journal entries, never none)
    assert!(fx.system_entries() > before, "the change was audited");
}

#[test]
fn t2b_a_server_with_no_credential_on_the_installations_data_refuses_its_non_root_owner() {
    if !not_root() {
        return;
    }
    let mut fx = Fx::new("t2b", true);
    fx.start(None);
    let (c, out, err) = fx.run(&["profile", "set", "learning", "--confirm", "learning"]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains(DENIED) && err.contains("may not"), "{}", err);
    let (_, out, _) = fx.run(&["profile", "show"]);
    assert!(out.contains("profile: standard"), "unchanged: {}", out);
}

#[test]
fn t3_a_server_started_with_its_credential_refuses_its_non_root_owner_whatever_its_data() {
    if !not_root() {
        return;
    }
    let mut fx = Fx::new("t3", false);
    let cred = fx.dir.join("cred");
    std::fs::create_dir_all(&cred).unwrap();
    std::fs::set_permissions(&cred, std::fs::Permissions::from_mode(0o750)).unwrap();
    let file = cred.join("wmv.master");
    std::fs::write(&file, format!("{}\n", "ab".repeat(32))).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).unwrap();
    fx.start(Some(&cred));
    let (c, out, err) = fx.run(&["profile", "set", "learning", "--confirm", "learning"]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains(DENIED) && err.contains("may not"), "{}", err);
    let (_, out, _) = fx.run(&["profile", "show"]);
    assert!(out.contains("profile: standard"), "unchanged: {}", out);
}
