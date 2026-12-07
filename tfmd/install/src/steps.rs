// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `install` and `uninstall`: the steps of server design section 5, in order, through a `Host`.

use crate::host::{Host, Owner};
use crate::text::*;
use crypto::SecretKey;
use std::io::{BufRead, Write};

const ACTOR: &str = "wmv install";

/// What a finished installation tells the person.
#[derive(Debug)]
pub struct Report {
    /// The console address.
    pub address: String,
    /// The person the installer made the first admin: whoever ran it.
    pub admin: String,
    /// The first admin's one-time sign-in password. Shown once by the caller; not kept anywhere.
    pub password: String,
    /// Always true in a returned report: a service that does not answer `/health` fails the install.
    pub healthy: bool,
    /// True when `systemd-creds` reports a TPM (the key is bound to it).
    pub tpm: bool,
}

/// Everything the installer finds wrong before it changes anything, or an empty list.
pub fn preflight(host: &dyn Host, target: &Target) -> Vec<String> {
    let mut p = Vec::new();
    if !host.is_root() {
        p.push("wmv install must be run as root (for example with sudo); it is the only time WebMV runs as root".to_string());
    }
    // os-release(5): /etc/os-release, and only if that cannot be read /usr/lib/os-release. /etc/debian_version is always read (an
    // unreadable, non-UTF-8 or over-4096-byte file is None); which of them is USED is check_os's order.
    match host.read("/etc/os-release").or_else(|_| host.read("/usr/lib/os-release")) {
        Ok(b) => {
            let debian_version = host.read("/etc/debian_version").ok().filter(|v| v.len() <= 4096).and_then(|v| String::from_utf8(v).ok());
            if let Err(m) = check_os(&String::from_utf8_lossy(&b), debian_version.as_deref()) {
                p.push(m);
            }
        }
        Err(_) => p.push("cannot read /etc/os-release or /usr/lib/os-release: this does not look like Debian or Ubuntu".to_string()),
    }
    // sd_booted(3)'s own test: WebMV runs as a systemd service.
    if !host.exists("/run/systemd/system") {
        p.push("systemd is not running on this machine (/run/systemd/system is missing): WebMV runs as a systemd service".to_string());
    }
    if !host.have_tool("curl") && !host.have_tool("wget") {
        p.push("neither curl nor wget was found: one of them fetches Caddy's signing key (apt install curl)".to_string());
    }
    for (tool, hint) in [
        ("gpg", "it checks and converts Caddy's signing key (apt install gpg)"),
        ("apt-get", "WebMV installs Caddy with apt"),
        ("apt-cache", "WebMV checks where Caddy came from with apt"),
        ("systemd-creds", "it comes with systemd 250 or later"),
        ("systemctl", "WebMV runs as a systemd service"),
        ("useradd", "it comes with the passwd package"),
        ("id", "it comes with coreutils"),
    ] {
        if !host.have_tool(tool) {
            p.push(format!("{} was not found: {}", tool, hint));
        }
    }
    // An installation made under the product's first name ("tfmd") is not migrated: it is refused, naming what was found.
    let mut old = Vec::new();
    for (path, what) in [(OLD_UNIT_PATH, "the service unit"), (OLD_DATA_DIR, "the data directory")] {
        if host.exists(path) {
            old.push(format!("{} ({})", what, path));
        }
    }
    if !old.is_empty() {
        p.push(format!(
            "an installation made under the product's first name (tfmd) is here: found {}. WebMV does not migrate it and changed nothing; remove it (`tfmd uninstall --purge` with the old program) or install on another machine",
            old.join(", ")
        ));
    }
    // An existing installation (or what a failed one left) is never touched.
    let mut found = Vec::new();
    for (path, what) in [
        (UNIT_PATH, "the service unit"),
        (CRED_PATH, "the sealed master key"),
        (SNIPPET, "the Caddy configuration"),
    ] {
        if host.exists(path) {
            found.push(format!("{} ({})", what, path));
        }
    }
    if db::Paths::of(&host.path(DATA_DIR).join(auth::SYSTEM_NAME)).any_exists() {
        found.push(format!("the data ({})", DATA_DIR));
    }
    if !found.is_empty() {
        p.push(format!(
            "WebMV is installed already: found {}. Nothing was changed. To start over, run `wmv uninstall --purge` (it deletes the data and the key)",
            found.join(", ")
        ));
    }
    if let Ok(c) = host.read(CADDYFILE) {
        if defines_site(&String::from_utf8_lossy(&c), target.address()) {
            p.push(format!("{} already has a site for {}; WebMV never overwrites a site. Use another name or edit the Caddyfile", CADDYFILE, target.address()));
        }
    }
    p
}

fn io(what: &str, e: std::io::Error) -> String {
    format!("{}: {}", what, db::master::reason(&e))
}

fn cmd(host: &mut dyn Host, c: &str, args: &[&str]) -> Result<(), String> {
    let o = host.run(c, args, None).map_err(|e| io(c, e))?;
    if o.code != 0 {
        return Err(format!("`{} {}` failed (exit {}): {}", c, args.join(" "), o.code, o.stderr.trim()));
    }
    Ok(())
}

/// Runs `caddy validate` on a temporary copy of the Caddyfile (with our import) and a temporary
/// copy of our snippet, both beside the real files so relative imports resolve alike, and removes
/// them again. A broken Caddyfile (its own or ours) stops the install before anything is made.
fn check_caddy_first(host: &mut dyn Host, target: &Target) -> Result<(), String> {
    let root = Owner::root();
    let tag = std::process::id();
    let tmp_main = format!("/etc/caddy/.wmv-check-{}.Caddyfile", tag);
    let tmp_snip = format!("/etc/caddy/.wmv-check-{}.caddy", tag);
    let original = host.read(CADDYFILE).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    let with_import = add_import(original.as_deref()).unwrap_or_else(|| original.clone().unwrap_or_default());
    // The copy imports the temporary snippet, not the real (not yet existing) one.
    let main_text = with_import.replace(IMPORT_LINE, &format!("import {}", tmp_snip));
    let r = (|| -> Result<(), String> {
        host.write_file(&tmp_snip, caddy_snippet(target).as_bytes(), 0o644, &root).map_err(|e| io(&tmp_snip, e))?;
        host.write_file(&tmp_main, main_text.as_bytes(), 0o644, &root).map_err(|e| io(&tmp_main, e))?;
        cmd(host, "caddy", &["validate", "--config", &tmp_main, "--adapter", "caddyfile"])
    })();
    let _ = host.remove_file(&tmp_main);
    let _ = host.remove_file(&tmp_snip);
    r.map_err(|m| format!("Caddy would refuse the configuration WebMV adds (nothing was changed): {}", m))
}

/// What the repository step has to do, found out before anything is created.
pub struct RepoPlan {
    /// The dearmored key (what `gpg --dearmor` made of the checked download).
    keyring: Vec<u8>,
    write_source: bool,
    write_keyring: bool,
    /// Which of the two files WebMV wrote, now or in an earlier run of the installer.
    source_ours: bool,
    keyring_ours: bool,
}

/// Downloads Caddy's key to a temporary file with the system's curl (or wget), checks its
/// fingerprint against the pinned one, converts it, and compares what is on disk already with what
/// would be written. Creates nothing that stays; any problem is an Err naming it.
pub fn plan_repository(host: &mut dyn Host) -> Result<RepoPlan, String> {
    let tmp = format!("/run/wmv-caddy-key-{}.asc", std::process::id());
    let fetched = fetch_key(host, &tmp);
    let key = fetched.and_then(|_| host.read(&tmp).map_err(|e| io(&tmp, e)));
    let _ = host.remove_file(&tmp);
    let key = key?;
    // gpg gets a throw-away home directory, so it never makes /root/.gnupg; it is removed on every path.
    let home = format!("/run/wmv-gpg-{}", std::process::id());
    let made = host.make_dir(&home, 0o700, &Owner::root()).map_err(|e| io(&home, e));
    let keyring = made.and_then(|_| checked_keyring(host, &key, &home));
    let _ = host.remove_tree(&home);
    let keyring = keyring?;
    let source = caddy_source();
    let (source_ours, keyring_ours) = host.read(REPO_STATE).map(|b| parse_repo_state(&String::from_utf8_lossy(&b))).unwrap_or((false, false));
    let mut clashes = Vec::new();
    let write_source = match host.read(CADDY_SOURCE) {
        Ok(b) if b == source.as_bytes() => false,
        Ok(_) => {
            clashes.push(format!("{} (another repository definition)", CADDY_SOURCE));
            false
        }
        Err(_) if host.exists(CADDY_SOURCE) => {
            clashes.push(format!("{} (not a readable file)", CADDY_SOURCE));
            false
        }
        Err(_) => true,
    };
    let write_keyring = match host.read(CADDY_KEYRING) {
        Ok(b) if b == keyring => false,
        Ok(_) => {
            clashes.push(format!("{} (another key)", CADDY_KEYRING));
            false
        }
        Err(_) if host.exists(CADDY_KEYRING) => {
            clashes.push(format!("{} (not a readable file)", CADDY_KEYRING));
            false
        }
        Err(_) => true,
    };
    if !clashes.is_empty() {
        return Err(format!(
            "found {} and it differs from what WebMV needs (Caddy's repository with the key {}). WebMV never overwrites a file it did not write. Nothing was changed; move the file(s) aside or remove them, and run the install again",
            clashes.join(" and "),
            CADDY_KEY_FINGERPRINT
        ));
    }
    Ok(RepoPlan { keyring, write_source, write_keyring, source_ours, keyring_ours })
}

/// Checks the key's fingerprint and returns its dearmored form; both gpg calls use `home`.
fn checked_keyring(host: &mut dyn Host, key: &[u8], home: &str) -> Result<Vec<u8>, String> {
    let real_home = host.path(home).to_string_lossy().into_owned();
    let listing = host
        .run("gpg", &["--homedir", &real_home, "--no-autostart", "--batch", "--show-keys", "--with-colons"], Some(key))
        .map_err(|e| io("gpg", e))?;
    if listing.code != 0 {
        return Err(format!("`gpg --show-keys` could not read the key downloaded from {} (exit {}): {}", CADDY_KEY_URL, listing.code, listing.stderr.trim()));
    }
    check_key_listing(&String::from_utf8_lossy(&listing.stdout))?;
    let dearmored = host.run("gpg", &["--homedir", &real_home, "--no-autostart", "--batch", "--dearmor"], Some(key)).map_err(|e| io("gpg", e))?;
    if dearmored.code != 0 || dearmored.stdout.is_empty() {
        return Err(format!("`gpg --dearmor` failed (exit {}): {}", dearmored.code, dearmored.stderr.trim()));
    }
    Ok(dearmored.stdout)
}

fn fetch_key(host: &mut dyn Host, tmp: &str) -> Result<(), String> {
    let (tool, args): (&str, Vec<&str>) = if host.have_tool("curl") {
        ("curl", vec!["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "-o", tmp, CADDY_KEY_URL])
    } else {
        ("wget", vec!["--quiet", "--https-only", "-O", tmp, CADDY_KEY_URL])
    };
    let o = host.run(tool, &args, None).map_err(|e| io(tool, e))?;
    if o.code != 0 {
        return Err(format!("could not download Caddy's key from {} with {} (exit {}): {}", CADDY_KEY_URL, tool, o.code, o.stderr.trim()));
    }
    Ok(())
}

fn record_repo(host: &mut dyn Host, source: bool, keyring: bool) -> Result<(), String> {
    let root = Owner::root();
    host.make_dir(REPO_STATE_DIR, 0o755, &root).map_err(|e| io(REPO_STATE_DIR, e))?;
    host.write_file(REPO_STATE, repo_state_text(source, keyring).as_bytes(), 0o644, &root).map_err(|e| io(REPO_STATE, e))
}

/// Writes what the plan says (the keyring, the source), records it, and installs (or upgrades)
/// Caddy from the repository, then checks that the installed version really came from there.
fn install_repository_and_caddy(host: &mut dyn Host, plan: &RepoPlan, out: &mut dyn Write) -> Result<(), String> {
    let root = Owner::root();
    let _ = writeln!(out, "Caddy's own apt repository and the caddy package");
    let (mut source_ours, mut keyring_ours) = (plan.source_ours, plan.keyring_ours);
    if plan.write_keyring {
        host.write_file(CADDY_KEYRING, &plan.keyring, 0o644, &root).map_err(|e| io(CADDY_KEYRING, e))?;
        keyring_ours = true;
        record_repo(host, source_ours, keyring_ours)?;
        let _ = writeln!(out, "    wrote {} (key {})", CADDY_KEYRING, CADDY_KEY_FINGERPRINT);
    } else {
        let _ = writeln!(out, "    {} is in place already", CADDY_KEYRING);
    }
    if plan.write_source {
        host.write_file(CADDY_SOURCE, caddy_source().as_bytes(), 0o644, &root).map_err(|e| io(CADDY_SOURCE, e))?;
        source_ours = true;
        record_repo(host, source_ours, keyring_ours)?;
        let _ = writeln!(out, "    wrote {}", CADDY_SOURCE);
    } else {
        let _ = writeln!(out, "    {} is in place already", CADDY_SOURCE);
    }
    cmd(host, "apt-get", &["update"])?;
    cmd(host, "apt-get", &["install", "-y", "-o", "Dpkg::Options::=--force-confold", "caddy"])?;
    let policy = host.run("apt-cache", &["policy", "caddy"], None).map_err(|e| io("apt-cache", e))?;
    if policy.code != 0 || !caddy_installed_from_repository(&String::from_utf8_lossy(&policy.stdout)) {
        return Err(format!(
            "the caddy package installed is not the one from {} (see `apt-cache policy caddy`); WebMV needs Caddy's own build. Look at what else defines a caddy package, then run the install again",
            CADDY_REPO_HOST
        ));
    }
    if let Ok(g) = host.read("/etc/group") {
        if !group_exists(&String::from_utf8_lossy(&g), PROXY_GROUP) {
            return Err(format!("the group {} does not exist after installing Caddy; the caddy package makes it", PROXY_GROUP));
        }
    }
    let _ = writeln!(out, "    caddy is installed from {}", CADDY_REPO_HOST);
    Ok(())
}

/// What `systemd-creds has-tpm2` printed, as its trimmed lines (its exit code is ignored: Debian 13 exits 16 for `partial`).
/// None when the command could not be run at all.
fn tpm_lines(host: &mut dyn Host) -> Option<Vec<String>> {
    let o = host.run("systemd-creds", &["has-tpm2"], None).ok()?;
    Some(String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_string()).collect())
}

/// The sentence every stop of `install_tpm_libraries` ends with: what this run made, and the way to remove it (names table DB25a-c).
const TPM_STOP_TAIL: &str = "This run made nothing of WebMV's but Caddy's repository and Caddy (wmv uninstall --purge removes the repository)";

/// Names table DB24: from `apt-cache pkgnames libtss2-`, the one ESYS package (`libtss2-esys-` and a digit) and the one RC package
/// (`libtss2-rc` and a digit), never a `-dev`, `-doc` or `-dbgsym` one. Not exactly one of each is None: never a guess.
fn tpm_packages(names: &str) -> Option<(String, String)> {
    let starts_digit = |n: &str, prefix: &str| n.strip_prefix(prefix).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    let mut esys = Vec::new();
    let mut rc = Vec::new();
    for n in names.lines().map(|l| l.trim()) {
        if n.ends_with("-dev") || n.ends_with("-doc") || n.ends_with("-dbgsym") {
            continue;
        }
        if starts_digit(n, "libtss2-esys-") {
            esys.push(n.to_string());
        } else if starts_digit(n, "libtss2-rc") {
            rc.push(n.to_string());
        }
    }
    if esys.len() == 1 && rc.len() == 1 {
        Some((esys.remove(0), rc.remove(0)))
    } else {
        None
    }
}

/// Names table DB23-DB25d. On a machine whose TPM systemd could use but for its missing libraries (`systemd-creds has-tpm2` says
/// `+firmware` and `-libraries` and no other `-` line), installs the system's own two packages for them before the master key is
/// sealed, so the key is bound to the TPM. Any other answer changes nothing. The three stops are returned as they are, for the caller
/// to pass on without the general "What was done stays" sentence.
fn install_tpm_libraries(host: &mut dyn Host, out: &mut dyn Write) -> Result<(), String> {
    let Some(lines) = tpm_lines(host) else { return Ok(()) };
    let has = |w: &str| lines.iter().any(|l| l == w);
    if !has("+firmware") || !has("-libraries") || lines.iter().any(|l| l.starts_with('-') && l != "-libraries") {
        return Ok(());
    }
    let names = host.run("apt-cache", &["pkgnames", "libtss2-"], None).ok().filter(|o| o.code == 0);
    let Some((esys, rc)) = names.and_then(|o| tpm_packages(&String::from_utf8_lossy(&o.stdout))) else {
        return Err(format!(
            "this machine has a TPM, but its TPM libraries are not installed and WebMV could not tell which packages hold them (apt-cache pkgnames libtss2-). Install the libtss2-esys and libtss2-rc packages, then run wmv install again. {}",
            TPM_STOP_TAIL
        ));
    };
    let _ = writeln!(out, "  the TPM libraries: installing {} {} (this machine has a TPM, and systemd needs them to bind the master key to it)", esys, rc);
    let code = host.run("apt-get", &["install", "-y", &esys, &rc], None).map(|o| o.code).unwrap_or(-1);
    if code != 0 {
        return Err(format!(
            "the TPM libraries ({} {}) could not be installed (apt-get exit {}); the master key would not be bound to this machine's TPM. {}",
            esys, rc, code, TPM_STOP_TAIL
        ));
    }
    let usable = tpm_lines(host).is_some_and(|l| l.iter().any(|x| x == "+libraries") && !l.iter().any(|x| x.starts_with('-')));
    if !usable {
        return Err(format!("the TPM libraries were installed, but systemd still cannot use this machine's TPM (systemd-creds has-tpm2). {}", TPM_STOP_TAIL));
    }
    let _ = writeln!(out, "  the TPM libraries: installed");
    Ok(())
}

/// Installs. `out` receives the progress lines (never a secret). On Err, nothing is rolled back
/// except the Caddy edits; the message says how to start over.
pub fn install(host: &mut dyn Host, target: &Target, admin_user: &str, out: &mut dyn Write) -> Result<Report, String> {
    install_with(host, target, admin_user, None, out)
}

/// What `wmv install --restore DIR --recovery-key-stdin` adopts: the typed recovery key (it becomes the machine's master key, sealed by
/// `systemd-creds`) and the carried folder of backups every database is restored from (instead of a new system database, a first database
/// and a first admin).
pub struct Adopt<'a> {
    pub secret: &'a db::recovery::Secret,
    pub backups: &'a std::path::Path,
}

/// As `install`, adopting a recovery key and restoring from backups when `adopt` is given (`admin_user` is not used then).
pub fn install_with(host: &mut dyn Host, target: &Target, admin_user: &str, adopt: Option<Adopt<'_>>, out: &mut dyn Write) -> Result<Report, String> {
    let mut problems = preflight(host, target);
    if adopt.is_none() {
        if let Err(m) = check_admin_name(admin_user) {
            problems.push(m);
        }
    }
    // read only, before anything is changed: every chosen backup is proven under the typed key
    if let Some(a) = &adopt {
        match db::recovery::unlock_backups(a.backups, a.secret) {
            Ok(un) => {
                if let Err(m) = auth::instrestore::survey(a.backups, &un) {
                    problems.push(m);
                }
            }
            Err(m) => problems.push(m),
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    // Before anything is made: is the signing key the pinned one, and do the repository's files
    // not clash with something else? Then: would Caddy accept what is about to be added to it?
    let plan = plan_repository(host)?;
    let caddy_there = host.have_tool("caddy");
    if caddy_there {
        check_caddy_first(host, target)?;
    }
    install_repository_and_caddy(host, &plan, out)?;
    if !caddy_there {
        // Caddy came with the package just installed; nothing of WebMV's was made yet but the repository.
        check_caddy_first(host, target)?;
    }
    // Before the key is sealed, so it is bound to a TPM systemd could not otherwise use (DB23-DB25d: its stops carry no "stays" sentence).
    install_tpm_libraries(host, out)?;
    let r = install_steps(host, target, admin_user, adopt.as_ref(), out);
    r.map_err(|m| format!("{}\nThe installation stopped. What was done stays; run `wmv uninstall --purge` to remove it before trying again.", m))
}

/// The person the installer makes the first admin: `--user NAME` when given, else the user who ran
/// `sudo` (`$SUDO_USER`). Neither is an error (a root login has no person behind it), and so is
/// root itself: the first admin is a person, not the machine's account.
pub fn first_admin_name(option: Option<&str>, sudo_user: Option<&str>) -> Result<String, String> {
    let name = match option.or(sudo_user.filter(|s| !s.is_empty())) {
        Some(n) => n.to_string(),
        None => return Err("who is the first admin? Run the install with sudo as yourself (the installer reads $SUDO_USER), or name the person with --user NAME".into()),
    };
    check_admin_name(&name)?;
    Ok(name)
}

fn check_admin_name(name: &str) -> Result<(), String> {
    if name == "root" {
        return Err("the first admin cannot be root: run the install with sudo as yourself, or name a person with --user NAME".into());
    }
    if !auth::valid_name(name) {
        return Err(format!("`{}` cannot be a WebMV user name (1 to 64 characters: lower-case letters, digits, '_', '-' and '.'); name the first admin with --user NAME", name));
    }
    Ok(())
}

/// Seals the master key with `systemd-creds` and proves it opens again (the install's step 2).
fn seal_key(host: &mut dyn Host, key: &SecretKey, out: &mut dyn Write) -> Result<bool, String> {
    let root = Owner::root();
    let mut hex = crypto::to_hex(key.as_bytes()).into_bytes();
    hex.push(b'\n');
    host.make_dir(CRED_DIR, 0o700, &root).map_err(|e| io(CRED_DIR, e))?;
    let sealed = host.run("systemd-creds", &["encrypt", "--with-key=auto", &format!("--name={}", CRED_NAME), "-", CRED_PATH], Some(&hex));
    let checked = (|| -> Result<(), String> {
        let o = sealed.map_err(|e| io("systemd-creds", e))?;
        if o.code != 0 {
            return Err(format!("`systemd-creds encrypt` failed (exit {})", o.code));
        }
        host.chmod(CRED_PATH, 0o600).map_err(|e| io(CRED_PATH, e))?;
        // Prove the sealed key can be opened again before anything depends on it.
        let back = host.run("systemd-creds", &["decrypt", &format!("--name={}", CRED_NAME), CRED_PATH, "-"], None).map_err(|e| io("systemd-creds", e))?;
        if back.code != 0 || !crypto::ct_eq(&back.stdout, &hex) {
            return Err("the sealed master key could not be opened again with `systemd-creds decrypt`; not going on".to_string());
        }
        Ok(())
    })();
    crypto::wipe(&mut hex);
    checked?;
    let tpm = host.run("systemd-creds", &["has-tpm2"], None).map(|o| o.code == 0).unwrap_or(false);
    let _ = writeln!(out, "    sealed into {} ({})", CRED_PATH, if tpm { "bound to this machine's TPM" } else { "bound to this machine; no TPM was found" });
    Ok(tpm)
}

fn install_steps(host: &mut dyn Host, target: &Target, admin_user: &str, adopt: Option<&Adopt<'_>>, out: &mut dyn Write) -> Result<Report, String> {
    let svc = Owner::new(SERVICE_USER, SERVICE_USER);
    let say = |out: &mut dyn Write, s: &str| {
        let _ = writeln!(out, "{}", s);
    };

    say(out, "1/6 the wmv system user, the data directory and the program");
    if host.create_user(SERVICE_USER)? {
        say(out, "    made the system user wmv (no shell, no home)");
    } else {
        say(out, "    the system user wmv exists already");
    }
    host.make_dir(DATA_DIR, 0o700, &svc).map_err(|e| io(DATA_DIR, e))?;
    host.install_self(BINARY).map_err(|e| io(BINARY, e))?;

    // an adopted recovery key is sealed AFTER the databases are staged and BEFORE they are renamed into place (backup stage 5, row 84)
    if let Some(a) = adopt {
        say(out, "2/6 the recovery key becomes the master key; 3/6 the databases come back from the backups (all or nothing)");
        let dir = host.path(DATA_DIR);
        let mut tpm_seen = false;
        // the typed secret opens the locks of the carried backups: the master key it gives is what is sealed
        let unlocked = db::recovery::unlock_backups(a.backups, a.secret)?;
        let mut seal = || {
            tpm_seen = seal_key(host, &unlocked.master, &mut *out)?;
            Ok(())
        };
        let kit = auth::instrestore::Adopted { secret: a.secret, unlocked: &unlocked };
        let done = auth::instrestore::restore(&dir, a.backups, &kit, auth::instrestore::KeyTarget::None, ACTOR, Some(&mut seal))?;
        host.chown_tree(DATA_DIR, &svc).map_err(|e| io(DATA_DIR, e))?;
        say(out, &format!("    restored {}{}; they start quiet (jobs paused, the AI, API and helper switches off)", done.databases.iter().map(|d| d.db.as_str()).collect::<Vec<_>>().join(", "), if done.system_new { " (the folder held no system backup: a new system database was made, with no people in it)" } else { "" }));
        return finish_steps(host, target, String::new(), String::new(), tpm_seen, out);
    }
    say(out, "2/6 the master key, sealed with systemd-creds");
    let key = SecretKey::generate();
    let tpm = seal_key(host, &key, out)?;

    say(out, "3/6 the system database, the first database and the first admin");
    let password;
    {
        let dir = host.path(DATA_DIR);
        let sys = auth::System::create(&dir, &key, auth::Config::default())?;
        password = sys.generate_password();
        db::Database::create(&dir.join(FIRST_DATABASE), &key).map_err(|e| format!("database {}: {}", FIRST_DATABASE, e))?;
        // The person who ran the install: the admin role, and developer of the first database.
        sys.add_user(admin_user, admin_user, &password, true, true, ACTOR)?;
        sys.set_grant(admin_user, FIRST_DATABASE, Some(auth::Grant::new(auth::Level::Developer)), ACTOR)?;
    }
    drop(key);
    host.chown_tree(DATA_DIR, &svc).map_err(|e| io(DATA_DIR, e))?;
    say(out, &format!("    made system.wmv and the database {}, and the first admin {} (developer of {}; the sign-in password is shown at the end)", FIRST_DATABASE, admin_user, FIRST_DATABASE));

    finish_steps(host, target, admin_user.to_string(), password, tpm, out)
}

/// Steps 4 to 6 (the unit, Caddy, starting), the same whether the databases were made or brought back.
fn finish_steps(host: &mut dyn Host, target: &Target, admin: String, password: String, tpm: bool, out: &mut dyn Write) -> Result<Report, String> {
    let root = Owner::root();
    let say = |out: &mut dyn Write, s: &str| {
        let _ = writeln!(out, "{}", s);
    };
    say(out, "4/6 the service unit");
    host.write_file(UNIT_PATH, unit(BINARY).as_bytes(), 0o644, &root).map_err(|e| io(UNIT_PATH, e))?;
    cmd(host, "systemctl", &["daemon-reload"])?;

    say(out, "5/6 the Caddy configuration");
    let original = host.read(CADDYFILE).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    host.write_file(SNIPPET, caddy_snippet(target).as_bytes(), 0o644, &root).map_err(|e| io(SNIPPET, e))?;
    let edited = add_import(original.as_deref());
    if let Some(new) = &edited {
        host.rewrite_file(CADDYFILE, new.as_bytes()).map_err(|e| io(CADDYFILE, e))?;
    }
    let valid = cmd(host, "caddy", &["validate", "--config", CADDYFILE, "--adapter", "caddyfile"]);
    if let Err(m) = valid {
        // Leave Caddy as it was: our snippet goes, the main file is put back.
        let _ = host.remove_file(SNIPPET);
        match &original {
            Some(o) if edited.is_some() => {
                let _ = host.rewrite_file(CADDYFILE, o.as_bytes());
            }
            None => {
                let _ = host.remove_file(CADDYFILE);
            }
            _ => {}
        }
        return Err(format!("Caddy refused the generated configuration (it was removed again): {}", m));
    }
    say(out, &format!("    {} for {}, imported by {}", SNIPPET, target.address(), CADDYFILE));

    say(out, "6/6 starting");
    cmd(host, "systemctl", &["enable", "--now", "wmv.service"])?;
    cmd(host, "systemctl", &["enable", "caddy.service"])?;
    cmd(host, "systemctl", &["reload-or-restart", "caddy.service"])?;
    let healthy = host.wait_health(SOCKET);
    if !healthy {
        // A service that does not come up is a failed install, with the journal's last lines as the reason.
        let log = host.run("journalctl", &["-u", "wmv.service", "-n", "20", "--no-pager"], None).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        return Err(format!("WebMV did not answer /health in time. The last lines of its journal:\n{}", log.trim_end()));
    }
    say(out, "    WebMV answers /health");

    Ok(Report { address: target.url(), admin, password, healthy, tpm })
}

/// The text printed after a good install (the password is here and only here).
pub fn final_message(r: &Report) -> String {
    let mut s = String::new();
    s.push_str(&format!("\nWebMV is installed. Open {} in a browser.\n", r.address));
    if r.password.is_empty() {
        // brought back from backups: the people of the restored system database sign in as before
        s.push_str("This installation was brought back from its backups: the people in its system database sign in as they did before. Its databases started quiet - jobs paused, the AI, API and helper switches off (`sudo wmv backup status` says what to turn on).\n");
    } else {
        s.push_str(&format!("Sign in as {} (you, the first admin) with this one-time password (shown only now; write it down):\n\n    {}\n\n", r.admin, r.password));
        s.push_str("At the first sign-in you will change this password, set up a second factor (an authenticator app) and choose a separate admin password.\n");
        s.push_str("You work with your own rights; to administer, enter admin mode in the console (admin password and an authenticator code).\n");
    }
    s.push_str("From a shell, as root, with the running server (a lost admin password is reset this way):\n  sudo wmv user list\n  sudo wmv user admin-password-reset NAME\n");
    s.push_str("If this machine is lost, its backups cannot be read without the recovery key: print it now with `sudo wmv backup kit` (the install shows no key).\n");
    s
}

/// The sentence a person must type to purge.
pub fn purge_phrase() -> String {
    format!("delete everything in {} and the master key", DATA_DIR)
}

/// Removes Caddy's repository files, but only those the install state says WebMV wrote (the source
/// file only while it still has the text WebMV wrote). The caddy package is left installed.
fn purge_repository(host: &mut dyn Host, out: &mut dyn Write) -> Result<(), String> {
    let Ok(state) = host.read(REPO_STATE) else { return Ok(()) };
    let (source_ours, keyring_ours) = parse_repo_state(&String::from_utf8_lossy(&state));
    if source_ours {
        if host.read(CADDY_SOURCE).map(|b| b == caddy_source().as_bytes()).unwrap_or(true) {
            host.remove_file(CADDY_SOURCE).map_err(|e| io(CADDY_SOURCE, e))?;
            let _ = writeln!(out, "removed Caddy's repository source {}", CADDY_SOURCE);
        } else {
            let _ = writeln!(out, "{} was changed after WebMV wrote it; left alone", CADDY_SOURCE);
        }
    }
    if keyring_ours {
        host.remove_file(CADDY_KEYRING).map_err(|e| io(CADDY_KEYRING, e))?;
        let _ = writeln!(out, "removed Caddy's key {}", CADDY_KEYRING);
    }
    host.remove_tree(REPO_STATE_DIR).map_err(|e| io(REPO_STATE_DIR, e))
}

/// Uninstalls. Keeps the data and the sealed key unless `purge`, which needs `purge_phrase()` as
/// the first line of `stdin` and asks nothing else. A wrong phrase changes nothing.
pub fn uninstall(host: &mut dyn Host, purge: bool, stdin: &mut dyn BufRead, out: &mut dyn Write) -> Result<(), String> {
    if !host.is_root() {
        return Err("wmv uninstall must be run as root (for example with sudo)".into());
    }
    if purge {
        let phrase = purge_phrase();
        let _ = writeln!(out, "--purge deletes, for good and with no way back:");
        let _ = writeln!(out, "  - every database in {} (the records, the audit trails, the users and tokens)", DATA_DIR);
        let _ = writeln!(out, "  - the sealed master key {} (without it no backup of the data can be opened)", CRED_PATH);
        let _ = writeln!(out, "  - the program {} and the system user {}", BINARY, SERVICE_USER);
        let _ = writeln!(out, "  - Caddy's apt source and key, if WebMV wrote them (the caddy package itself stays installed)");
        let _ = writeln!(out, "To go on, type exactly this sentence and press Enter:\n\n  {}\n", phrase);
        let _ = out.flush();
        let mut line = String::new();
        stdin.read_line(&mut line).map_err(|e| format!("cannot read the confirmation: {}", e))?;
        if line.trim_end_matches(['\n', '\r']) != phrase {
            return Err("that is not the sentence; nothing was changed".into());
        }
    }
    let say = |out: &mut dyn Write, s: &str| {
        let _ = writeln!(out, "{}", s);
    };
    let present = [UNIT_PATH, SNIPPET, DATA_DIR, CRED_PATH, REPO_STATE].iter().any(|p| host.exists(p));
    if !present {
        say(out, "WebMV is not installed; nothing to do");
        return Ok(());
    }
    say(out, "stopping and disabling the service");
    if host.exists(UNIT_PATH) {
        // The service may be stopped or half-installed: a failure here must not stop the removal.
        let _ = host.run("systemctl", &["disable", "--now", "wmv.service"], None);
    }
    host.remove_file(UNIT_PATH).map_err(|e| io(UNIT_PATH, e))?;
    let _ = host.run("systemctl", &["daemon-reload"], None);

    say(out, "removing the Caddy configuration");
    host.remove_file(SNIPPET).map_err(|e| io(SNIPPET, e))?;
    if let Ok(b) = host.read(CADDYFILE) {
        let text = String::from_utf8_lossy(&b).into_owned();
        let cleaned = remove_import(&text);
        if cleaned != text {
            if cleaned.is_empty() {
                host.remove_file(CADDYFILE).map_err(|e| io(CADDYFILE, e))?;
            } else {
                host.rewrite_file(CADDYFILE, cleaned.as_bytes()).map_err(|e| io(CADDYFILE, e))?;
            }
            let _ = host.run("systemctl", &["reload", "caddy.service"], None);
        }
    }

    if purge {
        say(out, "deleting the data, the sealed key, the program and the user");
        host.remove_tree(DATA_DIR).map_err(|e| io(DATA_DIR, e))?;
        host.remove_file(CRED_PATH).map_err(|e| io(CRED_PATH, e))?;
        host.remove_file(BINARY).map_err(|e| io(BINARY, e))?;
        let _ = host.run("userdel", &[SERVICE_USER], None);
        purge_repository(host, out)?;
        say(out, "WebMV is removed, with its data");
        say(out, "The caddy package stays installed (other sites may use it); remove it yourself with `apt remove caddy` if nothing else needs it.");
    } else {
        say(out, &format!("WebMV is removed. The data in {} and the sealed key {} are kept; `wmv uninstall --purge` deletes them.", DATA_DIR, CRED_PATH));
        say(out, "Caddy and its apt repository stay installed (other sites may use them).");
    }
    Ok(())
}
