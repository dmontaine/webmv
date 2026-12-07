// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! E3c through the real binary: the server reading its master key from systemd's credential
//! directory, and `wmv install` / `uninstall` rehearsed under `--root` (no command is run, nothing
//! outside the scratch directory changes).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wmv() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wmv"));
    // The scratch runs must not see this machine's own settings.
    c.env_remove("WMV_MASTER_KEY_FILE").env_remove("CREDENTIALS_DIRECTORY").env_remove("SUDO_USER");
    c
}

fn scratch(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("tfmd-cli-install-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn out(o: &std::process::Output) -> (i32, String, String) {
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// A data directory with one user, made with `key`; returns the key file.
fn make_data(dir: &Path, tag: &str) -> PathBuf {
    let key = dir.join(format!("{}.keyfile", tag));
    let hex: String = (0..32).map(|i| format!("{:02x}", (i * 7 + tag.len() * 13) as u8)).collect();
    std::fs::write(&key, format!("{}\n", hex)).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let data = dir.join("data");
    let o = wmv().args(["user", "add", "alice", "--admin", "--generate-password", "--data-dir"]).arg(&data).arg("--key-file").arg(&key).output().unwrap();
    assert_eq!(out(&o).0, 0, "{:?}", out(&o));
    key
}

fn credentials_dir(dir: &Path, name: &str, key_file: &Path) -> PathBuf {
    let c = dir.join(name);
    std::fs::create_dir_all(&c).unwrap();
    let f = c.join("wmv.master");
    std::fs::copy(key_file, &f).unwrap();
    // systemd hands a credential over as 0440 inside a directory only the unit can reach.
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o440)).unwrap();
    std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o750)).unwrap();
    c
}

#[test]
fn a_credential_is_trusted_on_systemds_terms_other_key_files_stay_strict() {
    let d = scratch("terms");
    let key = make_data(&d, "a");
    let data = d.join("data");
    let list = |creds: Option<&Path>, key_file: Option<&Path>| {
        let mut c = wmv();
        c.args(["user", "list", "--data-dir"]).arg(&data);
        if let Some(k) = key_file {
            c.arg("--key-file").arg(k);
        }
        if let Some(c2) = creds {
            c.env("CREDENTIALS_DIRECTORY", c2);
        }
        out(&c.output().unwrap())
    };
    // 0440 in a 0750 directory: accepted (what systemd delivers).
    let creds = credentials_dir(&d, "creds", &key);
    assert_eq!(list(Some(&creds), None).0, 0);
    // The directory open to others: refused.
    std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, _, se) = list(Some(&creds), None);
    assert_ne!(code, 0);
    assert!(se.contains("must not be accessible to others"), "{}", se);
    // The file readable by others: refused even in a closed directory.
    std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::set_permissions(creds.join("wmv.master"), std::fs::Permissions::from_mode(0o444)).unwrap();
    assert_ne!(list(Some(&creds), None).0, 0);
    // Any other key file: 0600 only. 0440 and 0640 are refused.
    for mode in [0o440, 0o640] {
        let k2 = d.join("other.key");
        let _ = std::fs::remove_file(&k2);
        std::fs::copy(&key, &k2).unwrap();
        std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(mode)).unwrap();
        let (code, _, se) = list(None, Some(&k2));
        assert_ne!(code, 0, "mode {:o}", mode);
        assert!(se.contains("only its owner may have access"), "{}", se);
    }
    assert_eq!(list(None, Some(&key)).0, 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_server_side_tools_read_the_master_key_from_the_credentials_directory() {
    let d = scratch("cred");
    let key = make_data(&d, "a");
    let data = d.join("data");
    let creds = credentials_dir(&d, "creds", &key);

    // With the credential and no key file named anywhere: works.
    let o = wmv().args(["user", "list", "--data-dir"]).arg(&data).env("CREDENTIALS_DIRECTORY", &creds).output().unwrap();
    let (code, so, se) = out(&o);
    assert_eq!(code, 0, "{}", se);
    assert!(so.starts_with("alice\t"), "{}", so);

    // Without it: no key (the file next to the data does not exist).
    let o = wmv().args(["user", "list", "--data-dir"]).arg(&data).output().unwrap();
    assert_ne!(out(&o).0, 0);

    // A credential directory that lacks the file fails naming it, and does not fall back.
    let empty = d.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let o = wmv().args(["user", "list", "--data-dir"]).arg(&data).env("CREDENTIALS_DIRECTORY", &empty).output().unwrap();
    let (code, _, se) = out(&o);
    assert_ne!(code, 0);
    assert!(se.contains("wmv.master"), "{}", se);

    // A credential holding another key cannot open the data.
    let other = make_data(&scratch("cred-other"), "bb");
    let wrong = credentials_dir(&d, "wrong", &other);
    let o = wmv().args(["user", "list", "--data-dir"]).arg(&data).env("CREDENTIALS_DIRECTORY", &wrong).output().unwrap();
    assert_ne!(out(&o).0, 0);

    // An explicit --key-file still wins over the credential.
    let o = wmv().args(["user", "list", "--data-dir"]).arg(&data).arg("--key-file").arg(&key).env("CREDENTIALS_DIRECTORY", &wrong).output().unwrap();
    assert_eq!(out(&o).0, 0, "{:?}", out(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn serve_started_with_a_credential_listens() {
    let d = scratch("serve");
    let key = make_data(&d, "a");
    let creds = credentials_dir(&d, "creds", &key);
    let sock = d.join("s.sock");
    let mut child = wmv()
        .args(["serve", "--no-socket", "--port", "0", "--data-dir"])
        .arg(d.join("data"))
        .env("CREDENTIALS_DIRECTORY", &creds)
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let t0 = Instant::now();
    let mut listening = false;
    let mut seen = String::new();
    while t0.elapsed() < Duration::from_secs(30) {
        let mut l = String::new();
        if err.read_line(&mut l).unwrap_or(0) == 0 {
            break;
        }
        seen.push_str(&l);
        if l.contains("listening") {
            listening = true;
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&d);
    let _ = sock;
    assert!(listening, "serve did not start with the credential:\n{}", seen);
}

/// A scratch root that looks like a fresh Debian 13 with caddy.
fn debian_root(tag: &str) -> PathBuf {
    let r = scratch(tag);
    for (f, t) in [
        ("etc/os-release", "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\nVERSION_ID=\"13\"\nVERSION_CODENAME=trixie\n"),
        ("etc/debian_version", "13.2\n"),
        ("etc/group", "root:x:0:\ncaddy:x:998:\n"),
        ("etc/caddy/Caddyfile", ":80 {\n\tfile_server\n}\n"),
    ] {
        let p = r.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    // The directory systemd makes at boot (names table DB22: the installer refuses where it is missing).
    std::fs::create_dir_all(r.join("run/systemd/system")).unwrap();
    r
}

fn run_with_stdin(args: &[&str], root: &Path, input: &str) -> (i32, String, String) {
    let mut c = wmv().args(args).arg("--root").arg(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    out(&c.wait_with_output().unwrap())
}

#[test]
fn install_and_uninstall_rehearsed_under_a_scratch_root() {
    let r = debian_root("rehearse");
    // Nobody ran sudo here and no name is given: there is no first admin to make, and nothing is touched.
    let (code, _, se) = run_with_stdin(&["install", "DB.Example.com"], &r, "");
    assert_eq!(code, 1);
    assert!(se.contains("first admin") && se.contains("--user"), "{}", se);
    assert!(!r.join("etc/systemd/system/wmv.service").exists());
    let (code, _, se) = run_with_stdin(&["install", "DB.Example.com", "--user", "root"], &r, "");
    assert_eq!(code, 1);
    assert!(se.contains("cannot be root"), "{}", se);
    let (code, so, se) = run_with_stdin(&["install", "DB.Example.com", "--user", "alice"], &r, "");
    assert_eq!(code, 0, "{}{}", so, se);
    assert!(so.contains("rehearsal"), "{}", so);
    assert!(so.contains("https://db.example.com/"), "{}", so);
    assert!(so.contains("Sign in as alice") && so.contains("one-time password"), "{}", so);
    let unit = std::fs::read_to_string(r.join("etc/systemd/system/wmv.service")).unwrap();
    assert!(unit.contains("MemoryDenyWriteExecute=yes"));
    assert!(std::fs::read_to_string(r.join("etc/caddy/wmv.caddy")).unwrap().starts_with("# WebMV"));
    assert!(r.join("var/lib/wmv/system.wmv").exists());

    // Installing again is refused.
    let (code, _, se) = run_with_stdin(&["install", "--local", "--user", "alice"], &r, "");
    assert_eq!(code, 1);
    assert!(se.contains("installed already"), "{}", se);

    // A purge without the sentence changes nothing; a plain uninstall keeps the data.
    let (code, so, se) = run_with_stdin(&["uninstall", "--purge"], &r, "no\n");
    assert_eq!(code, 1, "{}{}", so, se);
    assert!(r.join("etc/systemd/system/wmv.service").exists());
    let (code, _, _) = run_with_stdin(&["uninstall"], &r, "");
    assert_eq!(code, 0);
    assert!(!r.join("etc/systemd/system/wmv.service").exists());
    assert!(r.join("var/lib/wmv/system.wmv").exists());
    let phrase = "delete everything in /var/lib/wmv and the master key\n";
    let (code, so, _) = run_with_stdin(&["uninstall", "--purge"], &r, phrase);
    assert_eq!(code, 0, "{}", so);
    assert!(!r.join("var/lib/wmv").exists());
    let _ = std::fs::remove_dir_all(&r);
}

/// Names table DB22 and E18 through the real command: a root without `run/systemd/system` is refused with the line, and nothing is made.
#[test]
fn deb13_install_refuses_where_systemd_is_not_running() {
    let r = debian_root("deb13nosystemd");
    std::fs::remove_dir_all(r.join("run")).unwrap();
    let (code, _, se) = run_with_stdin(&["install", "--local", "--user", "alice"], &r, "");
    assert_eq!(code, 1, "{}", se);
    assert!(se.contains("systemd is not running on this machine (/run/systemd/system is missing): WebMV runs as a systemd service"), "{}", se);
    assert!(!r.join("etc/systemd/system/wmv.service").exists());
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn install_asks_for_a_domain_and_refuses_a_bad_one() {
    let r = debian_root("domain");
    let (code, so, _) = run_with_stdin(&["install", "--user", "alice"], &r, "evil.com {\n");
    assert_eq!(code, 1);
    assert!(so.contains("Domain name"), "{}", so);
    assert!(!r.join("etc/caddy/wmv.caddy").exists());
    let (code, _, se) = run_with_stdin(&["install", "--local", "also.example.com", "--user", "alice"], &r, "");
    assert_eq!(code, 1);
    assert!(se.contains("not both"), "{}", se);
    let _ = std::fs::remove_dir_all(&r);
}
