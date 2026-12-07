// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The one door between the installer and the machine. Everything the installer does to the
//! system - run a command, write a file with a mode and an owner, make a directory, create a
//! user, ask whether the service answers - goes through `Host`. Two implementations:
//!
//! - `RealHost`: root `/`, commands really run (`useradd`, `systemd-creds`, `systemctl`, `caddy`).
//! - `RehearsalHost`: files are really written, but under a scratch root directory; commands are
//!   NOT run: they are logged and a few are simulated. Used by the tests and by
//!   `wmv install --root DIR`, so nothing outside DIR can change.
//!
//! Paths given to a `Host` are LOGICAL (`/etc/systemd/system/wmv.service`); the host maps them
//! under its root.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A user and group that should own a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub user: String,
    pub group: String,
}

impl Owner {
    pub fn new(user: &str, group: &str) -> Owner {
        Owner { user: user.into(), group: group.into() }
    }

    pub fn root() -> Owner {
        Owner::new("root", "root")
    }
}

/// What a command did.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

pub trait Host {
    /// Where a logical path really is.
    fn path(&self, logical: &str) -> PathBuf;
    /// True when the process may change the system (root).
    fn is_root(&self) -> bool;
    /// True when the command can be found.
    fn have_tool(&self, name: &str) -> bool;
    fn exists(&self, logical: &str) -> bool;
    fn read(&self, logical: &str) -> std::io::Result<Vec<u8>>;
    /// Writes a new file, atomically (a temporary file, then a rename), with exactly this mode
    /// and owner, making missing parent directories (mode 0755).
    fn write_file(&mut self, logical: &str, data: &[u8], mode: u32, owner: &Owner) -> std::io::Result<()>;
    /// Replaces the contents of a file in place, keeping its inode, mode and owner (an existing
    /// configuration file of someone else's). A missing file is made as `write_file` would with 0644 root.
    fn rewrite_file(&mut self, logical: &str, data: &[u8]) -> std::io::Result<()>;
    /// Makes a directory (and parents) when missing; sets mode and owner of the directory itself.
    fn make_dir(&mut self, logical: &str, mode: u32, owner: &Owner) -> std::io::Result<()>;
    fn chmod(&mut self, logical: &str, mode: u32) -> std::io::Result<()>;
    /// Gives a directory and everything below it to `owner`.
    fn chown_tree(&mut self, logical: &str, owner: &Owner) -> std::io::Result<()>;
    /// Removes a file; a missing file is not an error.
    fn remove_file(&mut self, logical: &str) -> std::io::Result<()>;
    /// Removes a directory and everything below it; a missing one is not an error.
    fn remove_tree(&mut self, logical: &str) -> std::io::Result<()>;
    /// Installs the running program as `logical` (mode 0755, root), atomically.
    fn install_self(&mut self, logical: &str) -> std::io::Result<()>;
    /// Runs a command to the end. Err only when it could not be started.
    fn run(&mut self, cmd: &str, args: &[&str], stdin: Option<&[u8]>) -> std::io::Result<Output>;
    /// True when `GET /health` on the Unix socket answers 200; retried for about a minute.
    fn wait_health(&mut self, socket_logical: &str) -> bool;

    /// Creates the system user (no shell, no home, own group) unless it exists. Returns true
    /// when it made one.
    fn create_user(&mut self, name: &str) -> Result<bool, String> {
        let seen = self.run("id", &["-u", name], None).map_err(|e| format!("id: {}", e))?;
        if seen.code == 0 {
            return Ok(false);
        }
        let r = self
            .run("useradd", &["--system", "--user-group", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", name], None)
            .map_err(|e| format!("useradd: {}", e))?;
        if r.code != 0 {
            return Err(format!("useradd {} failed: {}", name, r.stderr.trim()));
        }
        Ok(true)
    }
}

// ---- the file side, shared by both hosts ------------------------------------------------------

struct Fs {
    root: PathBuf,
    /// Really change owners (only the real host, running as root).
    chown: bool,
}

impl Fs {
    fn path(&self, logical: &str) -> PathBuf {
        let rel = logical.trim_start_matches('/');
        if self.root == Path::new("/") {
            PathBuf::from(logical)
        } else {
            self.root.join(rel)
        }
    }

    fn set_owner(&self, p: &Path, o: &Owner) -> std::io::Result<()> {
        if !self.chown {
            return Ok(());
        }
        let uid = oslayer::user_id(&o.user).ok_or_else(|| std::io::Error::other(format!("no user {}", o.user)))?;
        let gid = oslayer::group_id(&o.group).ok_or_else(|| std::io::Error::other(format!("no group {}", o.group)))?;
        oslayer::set_owner(p, uid, gid)
    }

    fn make_parents(&self, p: &Path) -> std::io::Result<()> {
        if let Some(parent) = p.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
            }
        }
        Ok(())
    }

    fn write_file(&self, logical: &str, data: &[u8], mode: u32, owner: &Owner) -> std::io::Result<()> {
        let dest = self.path(logical);
        self.make_parents(&dest)?;
        let mut tmp = dest.clone().into_os_string();
        tmp.push(".wmv-new");
        let tmp = PathBuf::from(tmp);
        let _ = std::fs::remove_file(&tmp);
        let r = (|| {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode & 0o7777).open(&tmp)?;
            // The process umask may have taken bits off at creation.
            f.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777))?;
            self.set_owner(&tmp, owner)?;
            f.write_all(data)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &dest)
        })();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }

    fn rewrite_file(&self, logical: &str, data: &[u8]) -> std::io::Result<()> {
        let dest = self.path(logical);
        if std::fs::symlink_metadata(&dest).is_err() {
            return self.write_file(logical, data, 0o644, &Owner::root());
        }
        let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(&dest)?;
        f.write_all(data)?;
        f.sync_all()
    }

    fn make_dir(&self, logical: &str, mode: u32, owner: &Owner) -> std::io::Result<()> {
        let p = self.path(logical);
        std::fs::create_dir_all(&p)?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode & 0o7777))?;
        self.set_owner(&p, owner)
    }

    fn chmod(&self, logical: &str, mode: u32) -> std::io::Result<()> {
        std::fs::set_permissions(self.path(logical), std::fs::Permissions::from_mode(mode & 0o7777))
    }

    fn chown_tree(&self, logical: &str, owner: &Owner) -> std::io::Result<()> {
        fn walk(fs: &Fs, p: &Path, o: &Owner) -> std::io::Result<()> {
            fs.set_owner(p, o)?;
            let md = std::fs::symlink_metadata(p)?;
            if md.is_dir() {
                for e in std::fs::read_dir(p)? {
                    walk(fs, &e?.path(), o)?;
                }
            }
            Ok(())
        }
        walk(self, &self.path(logical), owner)
    }

    fn remove_file(&self, logical: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.path(logical)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    fn remove_tree(&self, logical: &str) -> std::io::Result<()> {
        let p = self.path(logical);
        // A symbolic link is removed, never followed.
        match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(md) if md.is_dir() => std::fs::remove_dir_all(&p),
            Ok(_) => std::fs::remove_file(&p),
        }
    }

    fn install_self(&self, logical: &str) -> std::io::Result<()> {
        let me = std::env::current_exe()?;
        let dest = self.path(logical);
        if let (Ok(a), Ok(b)) = (std::fs::canonicalize(&me), std::fs::canonicalize(&dest)) {
            if a == b {
                return Ok(());
            }
        }
        let mut data = Vec::new();
        std::fs::File::open(&me)?.read_to_end(&mut data)?;
        self.write_file(logical, &data, 0o755, &Owner::root())
    }
}

// ---- the real host ----------------------------------------------------------------------------

/// The machine itself. Needs root; nothing here can be tested without changing the system, which
/// the tests never do: they use `RehearsalHost`, which shares the file code above.
pub struct RealHost {
    fs: Fs,
}

impl RealHost {
    pub fn new() -> RealHost {
        RealHost { fs: Fs { root: PathBuf::from("/"), chown: true } }
    }
}

impl Default for RealHost {
    fn default() -> Self {
        RealHost::new()
    }
}

const TOOL_DIRS: &[&str] = &["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"];

fn find_tool(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return None;
    }
    for d in TOOL_DIRS {
        let p = Path::new(d).join(name);
        if std::fs::metadata(&p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false) {
            return Some(p);
        }
    }
    None
}

impl Host for RealHost {
    fn path(&self, logical: &str) -> PathBuf {
        self.fs.path(logical)
    }
    fn is_root(&self) -> bool {
        oslayer::effective_uid() == Some(0)
    }
    fn have_tool(&self, name: &str) -> bool {
        find_tool(name).is_some()
    }
    fn exists(&self, logical: &str) -> bool {
        std::fs::symlink_metadata(self.fs.path(logical)).is_ok()
    }
    fn read(&self, logical: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.fs.path(logical))
    }
    fn write_file(&mut self, logical: &str, data: &[u8], mode: u32, owner: &Owner) -> std::io::Result<()> {
        self.fs.write_file(logical, data, mode, owner)
    }
    fn rewrite_file(&mut self, logical: &str, data: &[u8]) -> std::io::Result<()> {
        self.fs.rewrite_file(logical, data)
    }
    fn make_dir(&mut self, logical: &str, mode: u32, owner: &Owner) -> std::io::Result<()> {
        self.fs.make_dir(logical, mode, owner)
    }
    fn chmod(&mut self, logical: &str, mode: u32) -> std::io::Result<()> {
        self.fs.chmod(logical, mode)
    }
    fn chown_tree(&mut self, logical: &str, owner: &Owner) -> std::io::Result<()> {
        self.fs.chown_tree(logical, owner)
    }
    fn remove_file(&mut self, logical: &str) -> std::io::Result<()> {
        self.fs.remove_file(logical)
    }
    fn remove_tree(&mut self, logical: &str) -> std::io::Result<()> {
        self.fs.remove_tree(logical)
    }
    fn install_self(&mut self, logical: &str) -> std::io::Result<()> {
        self.fs.install_self(logical)
    }
    fn run(&mut self, cmd: &str, args: &[&str], stdin: Option<&[u8]>) -> std::io::Result<Output> {
        use std::process::{Command, Stdio};
        let exe = find_tool(cmd).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("{}: command not found", cmd)))?;
        let mut child = Command::new(exe)
            .args(args)
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
            // The child may exit before reading everything; its exit code tells the story.
            let _ = si.write_all(data);
        }
        let o = child.wait_with_output()?;
        Ok(Output { code: o.status.code().unwrap_or(-1), stdout: o.stdout, stderr: String::from_utf8_lossy(&o.stderr).into_owned() })
    }
    fn wait_health(&mut self, socket_logical: &str) -> bool {
        let sock = self.fs.path(socket_logical);
        for _ in 0..30 {
            if health_once(&sock) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        false
    }
}

/// One `GET /health` over the Unix socket.
pub fn health_once(sock: &Path) -> bool {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let Ok(mut s) = UnixStream::connect(sock) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    if s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200")
}

// ---- the rehearsal host -----------------------------------------------------------------------

/// A scratch root and no system commands. Commands are logged in `log` (with files written, in
/// order) and a few are simulated: `id`, `useradd`, `userdel`, `systemd-creds encrypt|decrypt`
/// (a reversible scrambling, so the key never lies in clear on disk), `caddy validate`.
pub struct RehearsalHost {
    fs: Fs,
    pub root_user: bool,
    pub tools: BTreeSet<String>,
    pub users: BTreeSet<String>,
    pub healthy: bool,
    /// Commands (`cmd arg arg ...` text) containing one of these fail with the given code.
    pub fail: Vec<(String, i32)>,
    /// Make `systemd-creds decrypt` return something else than what was sealed.
    pub corrupt_seal: bool,
    /// Every operation, in order: `run ...`, `write ...`, `mkdir ...`, ...
    pub log: Vec<String>,
    /// The standard input of every command run, in order (for tests; never printed).
    pub stdins: Vec<(String, Vec<u8>)>,
    /// What the stubbed `curl` / `wget` "downloads" as Caddy's key file.
    pub key_bytes: Vec<u8>,
    /// The primary-key fingerprints the stubbed `gpg --show-keys` finds in that file, in order.
    pub key_fingerprints: Vec<String>,
    /// What the stubbed `apt-cache policy caddy` reports: the installed version from Caddy's
    /// repository (true) or from the system's own archive (false).
    pub policy_from_repository: bool,
}

/// What the stubbed `gpg --dearmor` puts in front of its input.
pub const DEARMOR_TAG: &[u8] = b"DEARMORED:";

const SCRAMBLE: u8 = 0x5a;
const SEAL_TAG: &[u8] = b"SEALED-BY-DOUBLE:";

impl RehearsalHost {
    pub fn new(root: &Path) -> RehearsalHost {
        let tools = ["caddy", "systemd-creds", "systemctl", "useradd", "userdel", "id", "curl", "gpg", "apt-get", "apt-cache"].iter().map(|s| s.to_string()).collect();
        RehearsalHost {
            fs: Fs { root: root.to_path_buf(), chown: false },
            root_user: true,
            tools,
            users: BTreeSet::new(),
            healthy: true,
            fail: Vec::new(),
            corrupt_seal: false,
            log: Vec::new(),
            stdins: Vec::new(),
            key_bytes: b"-----BEGIN PGP PUBLIC KEY BLOCK-----\nrehearsal stand-in for Caddy's key\n-----END PGP PUBLIC KEY BLOCK-----\n".to_vec(),
            key_fingerprints: vec![crate::text::CADDY_KEY_FINGERPRINT.to_string()],
            policy_from_repository: true,
        }
    }

    pub fn root_dir(&self) -> &Path {
        &self.fs.root
    }

    fn note(&mut self, s: String) {
        self.log.push(s);
    }
}

fn scramble(b: &[u8]) -> Vec<u8> {
    b.iter().map(|x| x ^ SCRAMBLE).collect()
}

impl Host for RehearsalHost {
    fn path(&self, logical: &str) -> PathBuf {
        self.fs.path(logical)
    }
    fn is_root(&self) -> bool {
        self.root_user
    }
    fn have_tool(&self, name: &str) -> bool {
        self.tools.contains(name)
    }
    fn exists(&self, logical: &str) -> bool {
        std::fs::symlink_metadata(self.fs.path(logical)).is_ok()
    }
    fn read(&self, logical: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.fs.path(logical))
    }
    fn write_file(&mut self, logical: &str, data: &[u8], mode: u32, owner: &Owner) -> std::io::Result<()> {
        self.note(format!("write {} mode={:o} owner={}:{}", logical, mode, owner.user, owner.group));
        self.fs.write_file(logical, data, mode, owner)
    }
    fn rewrite_file(&mut self, logical: &str, data: &[u8]) -> std::io::Result<()> {
        self.note(format!("rewrite {}", logical));
        self.fs.rewrite_file(logical, data)
    }
    fn make_dir(&mut self, logical: &str, mode: u32, owner: &Owner) -> std::io::Result<()> {
        self.note(format!("mkdir {} mode={:o} owner={}:{}", logical, mode, owner.user, owner.group));
        self.fs.make_dir(logical, mode, owner)
    }
    fn chmod(&mut self, logical: &str, mode: u32) -> std::io::Result<()> {
        self.note(format!("chmod {} {:o}", logical, mode));
        self.fs.chmod(logical, mode)
    }
    fn chown_tree(&mut self, logical: &str, owner: &Owner) -> std::io::Result<()> {
        self.note(format!("chown_tree {} owner={}:{}", logical, owner.user, owner.group));
        self.fs.chown_tree(logical, owner)
    }
    fn remove_file(&mut self, logical: &str) -> std::io::Result<()> {
        self.note(format!("remove {}", logical));
        self.fs.remove_file(logical)
    }
    fn remove_tree(&mut self, logical: &str) -> std::io::Result<()> {
        self.note(format!("remove_tree {}", logical));
        self.fs.remove_tree(logical)
    }
    fn install_self(&mut self, logical: &str) -> std::io::Result<()> {
        self.note(format!("install_self {}", logical));
        // A stand-in: the scratch root gets a marker, not a copy of this (large) program.
        self.fs.write_file(logical, b"wmv program (rehearsal stand-in)\n", 0o755, &Owner::root())
    }
    fn run(&mut self, cmd: &str, args: &[&str], stdin: Option<&[u8]>) -> std::io::Result<Output> {
        let text = if args.is_empty() { cmd.to_string() } else { format!("{} {}", cmd, args.join(" ")) };
        self.note(format!("run {}", text));
        self.stdins.push((text.clone(), stdin.map(|s| s.to_vec()).unwrap_or_default()));
        let ok = Output::default();
        let bad = |code: i32, msg: &str| Output { code, stdout: Vec::new(), stderr: msg.to_string() };
        if let Some((_, code)) = self.fail.iter().find(|(pat, _)| text.contains(pat.as_str())) {
            return Ok(bad(*code, "failure injected by the test"));
        }
        Ok(match (cmd, args.first().copied()) {
            ("id", Some("-u")) => {
                if self.users.contains(args.get(1).copied().unwrap_or("")) {
                    Output { stdout: b"999\n".to_vec(), ..ok }
                } else {
                    bad(1, "no such user")
                }
            }
            ("useradd", _) => {
                self.users.insert(args.last().copied().unwrap_or("").to_string());
                ok
            }
            ("userdel", _) => {
                self.users.remove(args.last().copied().unwrap_or(""));
                ok
            }
            ("systemd-creds", Some("encrypt")) => {
                let dest = args.last().copied().unwrap_or("");
                let mut sealed = SEAL_TAG.to_vec();
                sealed.extend(scramble(stdin.unwrap_or(&[])));
                self.fs.write_file(dest, &sealed, 0o600, &Owner::root())?;
                ok
            }
            ("systemd-creds", Some("decrypt")) => {
                let src = args.iter().rev().nth(1).copied().unwrap_or("");
                let data = self.fs.path(src);
                match std::fs::read(data) {
                    Ok(d) if d.starts_with(SEAL_TAG) && !self.corrupt_seal => Output { stdout: scramble(&d[SEAL_TAG.len()..]), ..ok },
                    Ok(_) => Output { stdout: b"something else\n".to_vec(), ..ok },
                    Err(e) => bad(1, &e.to_string()),
                }
            }
            ("systemd-creds", Some("has-tpm2")) => Output { stdout: b"no\n".to_vec(), ..bad(1, "") },
            // The download: the stand-in key goes to the file named after -o / -O, from the key URL only.
            ("curl", _) | ("wget", _) => {
                let dest = args.iter().position(|a| *a == "-o" || *a == "-O").and_then(|i| args.get(i + 1)).copied().unwrap_or("");
                if args.last().copied() != Some(crate::text::CADDY_KEY_URL) || dest.is_empty() {
                    bad(2, "the rehearsal serves only Caddy's key URL")
                } else {
                    self.fs.write_file(dest, &self.key_bytes, 0o600, &Owner::root())?;
                    ok
                }
            }
            ("gpg", _) if args.contains(&"--show-keys") => {
                let mut s = String::new();
                for f in &self.key_fingerprints {
                    s.push_str("pub:-:255:22:155B6D79CA56EA34:1:::-:::scESCA:::::ed25519:::0:\n");
                    s.push_str(&format!("fpr:::::::::{}:\n", f));
                    s.push_str("uid:-::::1:::::Caddy Web Server <rehearsal>::::::::::0:\n");
                    s.push_str("sub:-:255:18:AAAAAAAAAAAAAAAA:1:::::e::::::cv25519::\n");
                    s.push_str("fpr:::::::::0000000000000000000000000000000000000000:\n");
                }
                Output { stdout: s.into_bytes(), ..ok }
            }
            ("gpg", _) if args.contains(&"--dearmor") => {
                let mut o = DEARMOR_TAG.to_vec();
                o.extend_from_slice(stdin.unwrap_or(&[]));
                Output { stdout: o, ..ok }
            }
            ("apt-get", _) if args.contains(&"install") => {
                self.tools.insert("caddy".to_string());
                ok
            }
            // Harmless if ever asked (the `has-tpm2` answer `no` means the TPM step never asks): no package names.
            ("apt-cache", Some("pkgnames")) => ok,
            ("apt-cache", Some("policy")) => {
                let origin = if self.policy_from_repository {
                    "        500 https://dl.cloudsmith.io/public/caddy/stable/deb/debian any-version/main amd64 Packages"
                } else {
                    "        500 http://archive.ubuntu.com/ubuntu resolute/universe amd64 Packages"
                };
                let text = format!(
                    "caddy:\n  Installed: 2.10.0\n  Candidate: 2.10.0\n  Version table:\n *** 2.10.0 500\n{}\n        100 /var/lib/dpkg/status\n     2.6.2-1 500\n        500 http://archive.ubuntu.com/ubuntu resolute/universe amd64 Packages\n",
                    origin
                );
                Output { stdout: text.into_bytes(), ..ok }
            }
            ("journalctl", _) =>Output { stdout: b"wmv serve: simulated journal line\n".to_vec(), ..ok },
            _ => ok,
        })
    }
    fn wait_health(&mut self, socket_logical: &str) -> bool {
        self.note(format!("health {}", socket_logical));
        self.healthy
    }
}
