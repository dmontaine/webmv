// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! E3c tests. No test runs a system command or touches anything outside its own scratch
//! directory: `RehearsalHost` writes files under a scratch root and only logs commands.

use install::host::{Host, RehearsalHost};
use install::steps::{self, install, preflight, purge_phrase, uninstall};
use install::text::*;
use std::io::Cursor;
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("wmv-install-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn put(root: &Path, logical: &str, text: &str) {
    let p = root.join(logical.trim_start_matches('/'));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A scratch root that looks like a fresh Debian 13 with caddy installed.
fn debian(tag: &str) -> (Scratch, RehearsalHost) {
    let s = Scratch::new(tag);
    put(&s.0, "/etc/os-release", "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\nVERSION_ID=\"13\"\nVERSION_CODENAME=trixie\n");
    put(&s.0, "/etc/debian_version", "13.2\n");
    // The directory systemd makes at boot (DB22); a directory, so the lists of files do not see it.
    std::fs::create_dir_all(s.0.join("run/systemd/system")).unwrap();
    put(&s.0, "/etc/group", "root:x:0:\ncaddy:x:998:\n");
    put(&s.0, "/etc/caddy/Caddyfile", ":80 {\n\troot * /usr/share/caddy\n\tfile_server\n}\n");
    let h = RehearsalHost::new(&s.0);
    (s, h)
}

fn domain() -> Target {
    Target::Domain("db.example.com".into())
}

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn run_install(h: &mut RehearsalHost, t: &Target) -> Result<steps::Report, String> {
    let mut out = Vec::new();
    install(h, t, "alice", &mut out)
}

// ---- the unit -------------------------------------------------------------------------------------

#[test]
fn unit_has_every_hardening_directive() {
    let u = unit(BINARY);
    // The directives of design section 5, spelled out here so the list in the code cannot shrink unseen.
    for want in [
        "User=wmv",
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        "PrivateTmp=yes",
        "ReadWritePaths=/var/lib/wmv",
        "CapabilityBoundingSet=\n",
        "LimitMEMLOCK=infinity",
        "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6",
        "SystemCallFilter=@system-service",
        "MemoryDenyWriteExecute=yes",
        "ImportCredential=wmv.master",
        "ImportCredential=wmv.master.next",
        "RuntimeDirectory=wmv",
        "MemoryHigh=1536M",
        "MemoryMax=2G",
        "ExecStart=/usr/local/bin/wmv serve --data-dir /var/lib/wmv --socket /run/wmv/wmv.sock --socket-group caddy",
        "SupplementaryGroups=caddy",
        "WantedBy=multi-user.target",
    ] {
        assert!(u.contains(want), "unit lacks {:?}:\n{}", want, u);
    }
    for (k, v) in SERVICE_DIRECTIVES {
        if *k != "ExecStart" {
            assert!(u.lines().any(|l| l == format!("{}={}", k, v)), "unit lacks {}={}", k, v);
        }
    }
    // Argon2: 4 hashes of 256 MiB fit under MemoryHigh.
    assert!(1536 > 4 * 256);
}

#[test]
fn unit_passes_systemd_analyze_verify_when_present() {
    let analyze = ["/usr/bin/systemd-analyze", "/bin/systemd-analyze"].iter().find(|p| Path::new(p).exists());
    let Some(analyze) = analyze else {
        eprintln!("systemd-analyze not present: skipped");
        return;
    };
    let s = Scratch::new("verify");
    // ExecStart must name an existing executable for `verify`; the test program itself will do.
    let exe = std::env::current_exe().unwrap();
    let unit_path = s.0.join("wmv.service");
    std::fs::write(&unit_path, unit(exe.to_str().unwrap())).unwrap();
    let o = std::process::Command::new(analyze).arg("verify").arg(&unit_path).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    // Complaints about the missing user or group on THIS machine are not about the file.
    let real: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter(|l| !l.contains("wmv") || l.contains("Unknown") || l.contains("not understood") || l.contains("Invalid"))
        .filter(|l| !l.contains("Failed to resolve") && !l.contains("Unit wmv.service") && !l.contains("Cannot resolve"))
        .collect();
    assert!(real.is_empty(), "systemd-analyze verify: {:?}\nfull output:\n{}", real, text);
    for bad in ["Unknown key", "Unknown lvalue", "Unknown assignment", "Failed to parse", "Invalid"] {
        assert!(!text.contains(bad), "systemd-analyze verify says {:?}:\n{}", bad, text);
    }
}

// ---- Caddy -------------------------------------------------------------------------------------------

#[test]
fn caddy_snippet_text() {
    let s = caddy_snippet(&domain());
    let want = "db.example.com {\n\theader {\n\t\tStrict-Transport-Security \"max-age=31536000; includeSubDomains\"\n\t\tX-Content-Type-Options \"nosniff\"\n\t\tReferrer-Policy \"no-referrer\"\n\t\tX-Frame-Options \"DENY\"\n\t\t?Content-Security-Policy \"frame-ancestors 'none'\"\n\t\t-Server\n\t}\n\treverse_proxy unix//run/wmv/wmv.sock\n}\n";
    assert!(s.ends_with(want), "{}", s);
    let l = caddy_snippet(&Target::Local);
    assert!(l.contains("\nlocalhost {\n"));
    assert!(!l.contains("Strict-Transport-Security"), "no HSTS on localhost");
    assert!(l.contains("reverse_proxy unix//run/wmv/wmv.sock"));
}

#[test]
fn domain_names_cannot_inject_configuration() {
    assert!(valid_domain("db.example.com"));
    assert!(valid_domain("a-b.example.org"));
    for bad in ["", "localhost", "example.com {", "a b.com", "evil.com\nimport /etc/passwd", "x.com;", "1.2.3.4", "-a.com", "a-.com", "a..com", "http://a.com", "a.com:8080", "a.com/x", "a\"b.com"] {
        assert!(!valid_domain(bad), "{:?} must be refused", bad);
    }
}

#[test]
fn main_caddyfile_import_is_added_and_removed_exactly() {
    let orig = ":80 {\n\tfile_server\n}\n";
    let added = add_import(Some(orig)).unwrap();
    assert!(added.starts_with(orig));
    assert!(added.contains(IMPORT_LINE));
    assert!(add_import(Some(&added)).is_none(), "adding twice does nothing");
    assert_eq!(remove_import(&added), orig);
    // No Caddyfile: ours is made, and removing leaves nothing.
    assert_eq!(remove_import(&add_import(None).unwrap()), "");
    // A site of the same address is recognised, a directive naming it is not.
    assert!(defines_site("db.example.com {\n}\n", "db.example.com"));
    assert!(defines_site("a.com, db.example.com {\n}\n", "db.example.com"));
    assert!(!defines_site("x.com {\n\treverse_proxy db.example.com\n}\n", "db.example.com"));
    assert!(!defines_site("# db.example.com {\n", "db.example.com"));
}

#[test]
fn install_writes_snippet_and_import_and_keeps_the_existing_site() {
    let (s, mut h) = debian("caddyfiles");
    run_install(&mut h, &domain()).unwrap();
    let main = std::fs::read_to_string(s.0.join("etc/caddy/Caddyfile")).unwrap();
    assert!(main.starts_with(":80 {\n\troot * /usr/share/caddy\n\tfile_server\n}\n"), "{}", main);
    assert!(main.contains(IMPORT_LINE));
    let snip = std::fs::read_to_string(s.0.join("etc/caddy/wmv.caddy")).unwrap();
    assert_eq!(snip, caddy_snippet(&domain()));
    assert!(h.log.iter().any(|l| l == "run caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile"));
}

#[test]
fn no_caddyfile_gets_one_that_imports_the_snippet() {
    let (s, mut h) = debian("nocaddyfile");
    std::fs::remove_file(s.0.join("etc/caddy/Caddyfile")).unwrap();
    run_install(&mut h, &Target::Local).unwrap();
    let main = std::fs::read_to_string(s.0.join("etc/caddy/Caddyfile")).unwrap();
    assert!(main.contains(IMPORT_LINE));
}

#[test]
fn a_caddy_that_refuses_stops_the_install_before_anything_is_made() {
    let (s, mut h) = debian("badcaddy");
    let before = std::fs::read(s.0.join("etc/caddy/Caddyfile")).unwrap();
    h.fail.push(("caddy validate".into(), 1));
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("Caddy would refuse") && e.contains("nothing was changed"), "{}", e);
    // Nothing was made: no user, no key, no data, no unit, no snippet, no temporary copy.
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd") || (l.starts_with("mkdir ") && !l.contains("wmv-gpg-")) || l.contains("systemd-creds") || l.contains("systemctl") || l.contains("install_self")), "{}", h.log.join("\n"));
    assert_eq!(std::fs::read(s.0.join("etc/caddy/Caddyfile")).unwrap(), before);
    let mut files = Vec::new();
    all_files(&s.0, &mut files);
    let mut names: Vec<String> = files.iter().map(|f| f.strip_prefix(&s.0).unwrap().display().to_string()).collect();
    names.sort();
    assert_eq!(names, ["etc/caddy/Caddyfile", "etc/debian_version", "etc/group", "etc/os-release"], "only what the test put there remains");
    assert!(!h.users.contains("wmv"));
    // The Caddyfile that was validated held our import, pointing at the temporary snippet.
    let main_write = h.log.iter().find(|l| l.contains(".wmv-check-") && l.contains("Caddyfile")).unwrap();
    assert!(main_write.starts_with("write /etc/caddy/.wmv-check-"), "{}", main_write);
}

#[test]
fn the_caddyfile_it_validates_first_is_the_real_one_plus_our_snippet() {
    let (s, mut h) = debian("checkcopy");
    // A Caddyfile Caddy would not accept even without WebMV: the user hears it before anything happens.
    put(&s.0, "/etc/caddy/Caddyfile", ":80 {\n");
    h.fail.push(("caddy validate".into(), 1));
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("Caddy would refuse"), "{}", e);
    assert_eq!(std::fs::read_to_string(s.0.join("etc/caddy/Caddyfile")).unwrap(), ":80 {\n");
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd")));
}

#[test]
fn a_late_validate_failure_still_restores_caddy() {
    // The first check passes, the second (on the real files) fails: the defence in depth.
    let (s, mut h) = debian("latebad");
    let before = std::fs::read(s.0.join("etc/caddy/Caddyfile")).unwrap();
    h.fail.push(("caddy validate --config /etc/caddy/Caddyfile".into(), 1));
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("Caddy refused"), "{}", e);
    assert!(e.contains("uninstall --purge"), "{}", e);
    assert_eq!(std::fs::read(s.0.join("etc/caddy/Caddyfile")).unwrap(), before);
    assert!(!s.0.join("etc/caddy/wmv.caddy").exists());
    assert!(!h.log.iter().any(|l| l.contains("enable --now")), "the service must not be started after a refused config");
}

// ---- order -------------------------------------------------------------------------------------------

#[test]
fn steps_run_in_the_order_of_the_design() {
    let (_s, mut h) = debian("order");
    run_install(&mut h, &domain()).unwrap();
    let at = |needle: &str| h.log.iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{} not in the log:\n{}", needle, h.log.join("\n")));
    let order = [
        // Caddy is asked first, on temporary copies, before anything is made.
        at("run curl "),
        at("--show-keys --with-colons"),
        at("--batch --dearmor"),
        at("run caddy validate --config /etc/caddy/.wmv-check-"),
        at("write /usr/share/keyrings/caddy-stable-archive-keyring.gpg mode=644 owner=root:root"),
        at("write /etc/apt/sources.list.d/caddy-stable.sources mode=644 owner=root:root"),
        at("run apt-get update"),
        at("run apt-get install -y"),
        at("run apt-cache policy caddy"),
        at("run useradd"),
        at("mkdir /var/lib/wmv mode=700 owner=wmv:wmv"),
        at("install_self /usr/local/bin/wmv"),
        at("mkdir /etc/credstore.encrypted mode=700"),
        at("run systemd-creds encrypt --with-key=auto --name=wmv.master - /etc/credstore.encrypted/wmv.master"),
        at("chmod /etc/credstore.encrypted/wmv.master 600"),
        at("run systemd-creds decrypt"),
        at("chown_tree /var/lib/wmv owner=wmv:wmv"),
        at("write /etc/systemd/system/wmv.service mode=644"),
        at("run systemctl daemon-reload"),
        at("write /etc/caddy/wmv.caddy"),
        at("run caddy validate --config /etc/caddy/Caddyfile"),
        at("run systemctl enable --now wmv.service"),
        at("run systemctl enable caddy.service"),
        at("run systemctl reload-or-restart caddy.service"),
        at("health /run/wmv/wmv.sock"),
    ];
    for w in order.windows(2) {
        assert!(w[0] < w[1], "steps out of order: {:?}\n{}", order, h.log.join("\n"));
    }
    // Only the system commands the design names are run.
    for l in h.log.iter().filter(|l| l.starts_with("run ")) {
        let c = l.split(' ').nth(1).unwrap();
        assert!(["id", "useradd", "systemd-creds", "systemctl", "caddy", "curl", "gpg", "apt-get", "apt-cache"].contains(&c), "unexpected command {}", l);
    }
}

#[test]
fn the_master_key_goes_through_standard_input_and_never_lies_in_clear() {
    let (s, mut h) = debian("key");
    run_install(&mut h, &domain()).unwrap();
    let (cmdline, stdin) = h.stdins.iter().find(|(c, _)| c.starts_with("systemd-creds encrypt")).unwrap().clone();
    assert!(!cmdline.contains(String::from_utf8_lossy(&stdin).trim()), "the key must not be on a command line");
    assert_eq!(stdin.len(), 65, "64 hex digits and a newline");
    let hex = String::from_utf8(stdin).unwrap().trim().to_string();
    let mut files = Vec::new();
    all_files(&s.0, &mut files);
    for f in files {
        let b = std::fs::read(&f).unwrap();
        assert!(!contains(&b, hex.as_bytes()), "the master key is in clear in {}", f.display());
    }
    let sealed = std::fs::read(s.0.join("etc/credstore.encrypted/wmv.master")).unwrap();
    assert!(!sealed.is_empty());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(s.0.join("etc/credstore.encrypted/wmv.master")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(s.0.join("var/lib/wmv")).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn a_seal_that_does_not_open_again_stops_the_install_before_the_data() {
    let (s, mut h) = debian("badseal");
    h.corrupt_seal = true;
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("could not be opened again"), "{}", e);
    assert!(!s.0.join("var/lib/wmv/system.wmv").exists());
    assert!(!s.0.join("etc/systemd/system/wmv.service").exists());
}

// ---- the first admin and the one-time password ------------------------------------------------------

#[test]
fn the_first_admin_is_named_by_sudo_or_the_option_and_never_root() {
    use install::steps::first_admin_name;
    assert_eq!(first_admin_name(None, Some("alice")).unwrap(), "alice", "$SUDO_USER");
    assert_eq!(first_admin_name(Some("bob"), Some("alice")).unwrap(), "bob", "--user wins");
    assert_eq!(first_admin_name(Some("bob"), None).unwrap(), "bob");
    // Neither: refused, saying how to name one.
    let e = first_admin_name(None, None).unwrap_err();
    assert!(e.contains("first admin") && e.contains("--user") && e.contains("sudo"), "{}", e);
    let e = first_admin_name(None, Some("")).unwrap_err();
    assert!(e.contains("--user"), "{}", e);
    // root, by either road, is refused.
    for (opt, sudo) in [(Some("root"), None), (None, Some("root")), (Some("root"), Some("alice"))] {
        let e = first_admin_name(opt, sudo).unwrap_err();
        assert!(e.contains("cannot be root"), "{}", e);
    }
    // A name the system cannot hold (upper case, a space) is refused with the way out.
    let e = first_admin_name(None, Some("Alice Smith")).unwrap_err();
    assert!(e.contains("--user"), "{}", e);
}

#[test]
fn an_install_for_root_is_refused_before_anything_changes() {
    let (s, mut h) = debian("rootadmin");
    let mut out = Vec::new();
    let e = install(&mut h, &domain(), "root", &mut out).unwrap_err();
    assert_untouched(&h, &e, "cannot be root");
    assert!(!s.0.join("var/lib/wmv/system.wmv").exists());
}

#[test]
fn the_one_time_password_is_shown_once_and_stored_only_hashed() {
    let (s, mut h) = debian("password");
    let mut progress = Vec::new();
    let r = install(&mut h, &domain(), "alice", &mut progress).unwrap();
    assert_eq!(r.admin, "alice");
    let pw = r.password.clone();
    assert_eq!(pw.len(), 23, "20 characters in groups of five");
    let msg = steps::final_message(&r);
    assert_eq!(msg.matches(&pw).count(), 1, "printed once");
    assert!(!String::from_utf8_lossy(&progress).contains(&pw), "not in the progress lines");
    assert!(!h.log.join("\n").contains(&pw) && !h.stdins.iter().any(|(_, i)| contains(i, pw.as_bytes())), "not in any command");
    let mut files = Vec::new();
    all_files(&s.0, &mut files);
    for f in &files {
        assert!(!contains(&std::fs::read(f).unwrap(), pw.as_bytes()), "password in clear in {}", f.display());
    }
    // Open the system database with the key the installer sealed.
    let key_hex = String::from_utf8(h.stdins.iter().find(|(c, _)| c.starts_with("systemd-creds encrypt")).unwrap().1.clone()).unwrap();
    let mut raw = [0u8; 32];
    for (i, p) in key_hex.trim().as_bytes().chunks(2).enumerate() {
        raw[i] = u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap();
    }
    let key = crypto::SecretKey::from_bytes(&raw);
    let sys = auth::System::open(&s.0.join("var/lib/wmv"), &key, auth::Config::default()).unwrap();
    // The first admin is the person who ran the install: the admin role and developer of `main`; no account is called owner.
    assert!(sys.user("owner").unwrap().is_none(), "no account is called owner any more");
    let u = sys.user("alice").unwrap().expect("the first admin exists");
    assert!(u.admin);
    assert_eq!(u.grants.len(), 1);
    assert_eq!(u.grants["main"].own_level(), auth::Level::Developer);
    assert_eq!(sys.users().unwrap().len(), 1, "one person, and only one");
    assert_eq!(u.state, auth::State::MustChange, "must change at first sign-in");
    assert!(u.totp.is_none(), "enrolment happens at first sign-in (required for the admin role)");
    assert!(u.admin_hash.is_none(), "the admin password is set at the first sign-in, never by the installer");
    assert!(msg.contains("alice") && msg.contains("admin password") && msg.contains("admin mode"), "{}", msg);
    assert!(u.hash.starts_with("$argon2id$"), "{}", u.hash);
    assert!(!u.hash.contains(&pw));
    assert!(crypto::password_verify(&u.hash, pw.as_bytes()));
    assert!(db::Paths::of(&s.0.join("var/lib/wmv/main")).data.exists(), "the first database exists");
}

// ---- refusals ---------------------------------------------------------------------------------------

fn assert_untouched(h: &RehearsalHost, e: &str, needle: &str) {
    assert!(e.contains(needle), "message {:?} lacks {:?}", e, needle);
    assert!(h.log.is_empty(), "a refused install must change and run nothing, did:\n{}", h.log.join("\n"));
}

#[test]
fn refuses_when_not_root() {
    let (_s, mut h) = debian("notroot");
    h.root_user = false;
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert_untouched(&h, &e, "must be run as root");
}

#[test]
fn refuses_unsupported_systems() {
    for (os, why) in [
        ("ID=fedora\nVERSION_ID=\"41\"\n", "not supported"),
        ("ID=debian\nVERSION_ID=\"12\"\n", "WebMV needs Debian 13 or later"),
        ("ID=ubuntu\nVERSION_ID=\"24.04\"\n", "Ubuntu 26.04 or later"),
        ("ID=arch\n", "not supported"),
    ] {
        let (s, mut h) = debian("os");
        put(&s.0, "/etc/os-release", os);
        let e = run_install(&mut h, &domain()).unwrap_err();
        assert_untouched(&h, &e, why);
    }
    for (os, ok) in [
        ("ID=ubuntu\nVERSION_ID=\"26.04\"\n", true),
        ("ID=ubuntu\nVERSION_ID=\"26.10\"\n", true),
        ("ID=ubuntu\nVERSION_ID=\"28.04\"\n", true),
        ("ID=ubuntu\nVERSION_ID=\"25.10\"\n", false),
        ("ID=debian\nVERSION_ID=\"13\"\n", true),
        ("ID=debian\nVERSION_ID=\"14\"\n", true),
    ] {
        assert_eq!(check_os(os, None).is_ok(), ok, "{}", os);
    }
}

const NEEDS_DEB: &str = "WebMV needs a system based on Debian 13 or later";
const NEEDS_UBU: &str = "WebMV needs a system based on Ubuntu 26.04 or later";

/// Names table section 6 (E1-E17, E21-E24) and C4-C6: each example's answer, the refusals word for word, the Ok text for E1-E3 only.
#[test]
fn deb13_the_os_table_answers_every_example() {
    // E1, E2, E3: the exact Ok description (DB10d).
    assert_eq!(check_os("ID=debian\nVERSION_ID=\"13\"\n", Some("13.2\n")).unwrap(), "debian 13");
    assert_eq!(check_os("ID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"26.04\"\n", Some("forky/sid\n")).unwrap(), "ubuntu 26.04");
    assert_eq!(check_os("ID=\"Lilidog\"\nID_LIKE=\"debian\"\nVERSION_ID=\"13\"\n", Some("13.8\n")).unwrap(), "lilidog 13 (based on Debian 13)");
    // E4 DB11.
    assert_eq!(check_os("ID=debian\nVERSION_ID=\"12\"\n", Some("12.9")).unwrap_err(), "this is debian 12: WebMV needs Debian 13 or later");
    // E5 DB14: the derivative's own 23 never counts.
    assert_eq!(check_os("ID=examplos\nID_LIKE=debian\nVERSION_ID=\"23\"\n", Some("12.7")).unwrap_err(), format!("this is examplos, based on Debian 12: {}", NEEDS_DEB));
    // E6 DB13b (DB10a before DB10b).
    assert_eq!(
        check_os("ID=mintlike\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"22\"\nUBUNTU_CODENAME=noble\n", Some("trixie/sid")).unwrap_err(),
        format!("this is mintlike, based on Ubuntu noble: {}", NEEDS_UBU)
    );
    // E7 DB16.
    let unsupported = |id: &str| format!("this system ({}) is not supported: WebMV installs on Debian 13 or later, Ubuntu 26.04 or later, or a system based on either", id);
    assert_eq!(check_os("ID=fedora\nVERSION_ID=43\n", None).unwrap_err(), unsupported("fedora"));
    // E9 rule only, E10 DB15 (Ubuntu never reads the base).
    assert!(check_os("ID=raspbian\nID_LIKE=debian\nVERSION_ID=\"13\"\n", Some("13.1")).is_ok());
    assert_eq!(check_os("ID=ubuntu\nVERSION_ID=\"24.04\"\n", Some("13")).unwrap_err(), "this is ubuntu 24.04: WebMV needs Ubuntu 26.04 or later");
    // E11 DB13a.
    let no_codename = |id: &str| {
        format!("this is {}, which says it is based on Ubuntu, but its os-release names no Ubuntu release (UBUNTU_CODENAME): {}", id, NEEDS_UBU)
    };
    assert_eq!(check_os("ID=zorinlike\nID_LIKE=ubuntu\n", Some("trixie/sid")).unwrap_err(), no_codename("zorinlike"));
    // E12: no VERSION_ID, a bare base "13"; the description has one space only.
    assert_eq!(check_os("ID=nodotos\nID_LIKE=debian\n", Some("13")).unwrap(), "nodotos (based on Debian 13)");
    // E13: no ID is `linux` (DB4), then DB10b.
    assert_eq!(check_os("ID_LIKE=debian\n", Some("13.2")).unwrap(), "linux (based on Debian 13)");
    // E14 DB12.
    assert_eq!(
        check_os("ID=debian\nVERSION_ID=\"\"\n", Some("forky/sid")).unwrap_err(),
        "this is Debian without a release number (testing or unstable): WebMV needs a Debian release, 13 or later"
    );
    // E15 is the caller's fallback (see the next tests); E16: the last assignment wins.
    assert_eq!(check_os("ID=debian\nVERSION_ID=\"13\"\nID=fedora\n", Some("13.2")).unwrap_err(), unsupported("fedora"));
    // E17 DB8: nothing from the file reaches the message.
    assert_eq!(
        check_os("ID=\"bad$(echo)id\"\nID_LIKE=debian\n", Some("12.1")).unwrap_err(),
        format!("this is an unrecognised system, based on Debian 12: {}", NEEDS_DEB)
    );
    // E21, E22: accepted by codename; a release newer than WebMV knows too.
    assert_eq!(
        check_os("ID=mintlike\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"23\"\nUBUNTU_CODENAME=resolute\n", Some("forky/sid")).unwrap(),
        "mintlike 23 (based on Ubuntu resolute)"
    );
    assert!(check_os("ID=poplike\nID_LIKE=\"ubuntu debian\"\nUBUNTU_CODENAME=zzzfuture\n", Some("forky/sid")).is_ok());
    // E23 DB13a (not 2-20 letters), E24 DB13b.
    assert_eq!(check_os("ID=poplike\nID_LIKE=ubuntu\nUBUNTU_CODENAME=\"Bad Name\"\n", None).unwrap_err(), no_codename("poplike"));
    assert_eq!(check_os("ID=oldmint\nID_LIKE=ubuntu\nUBUNTU_CODENAME=xenial\n", None).unwrap_err(), format!("this is oldmint, based on Ubuntu xenial: {}", NEEDS_UBU));
    // DB13: a derivative with no base (no file, not numeric).
    for dv in [None, Some("forky/sid"), Some(""), Some("kali-rolling"), Some("\u{feff}13.2")] {
        assert_eq!(
            check_os("ID=lilidog\nID_LIKE=debian\n", dv).unwrap_err(),
            format!("this is lilidog, which says it is based on Debian, but /etc/debian_version does not name a Debian release: {}", NEEDS_DEB),
            "{:?}",
            dv
        );
    }
    // DB7: a trailing CR goes; `13.0` is 13; DB6 / C4: the text printed as written.
    assert!(check_os("ID=x\nID_LIKE=debian\n", Some("13.0\r\n")).is_ok());
    assert_eq!(check_os("ID=debian\nVERSION_ID=\"013\"\n", None).unwrap(), "debian 013");
    // C5: `26` is 26.0, below 26.04; `26.04.1` has no release number (DB15a).
    assert_eq!(check_os("ID=ubuntu\nVERSION_ID=\"26\"\n", None).unwrap_err(), "this is ubuntu 26: WebMV needs Ubuntu 26.04 or later");
    assert_eq!(check_os("ID=ubuntu\nVERSION_ID=\"26.04.1\"\n", None).unwrap_err(), "this is Ubuntu without a release number: WebMV needs Ubuntu 26.04 or later");
    // DB6 on Debian: not numeric, an overflow.
    for v in ["trixie", "13.x", "1.2.3", "99999999999"] {
        let os = format!("ID=debian\nVERSION_ID={}\n", v);
        assert!(check_os(&os, None).unwrap_err().starts_with("this is Debian without a release number"), "{}", v);
    }
    // C6: comments, blank lines, whitespace around the key and `=`, tab-separated ID_LIKE (DB5), one matching quote pair (DB3).
    assert_eq!(check_os("# ID=fedora\n\n  ID = debian  \n\t# a comment\n VERSION_ID =\t\"13\"\n", None).unwrap(), "debian 13");
    assert_eq!(check_os("ID=x\nID_LIKE=\"ubuntu\tdebian\"\nUBUNTU_CODENAME=resolute\n", None).unwrap(), "x (based on Ubuntu resolute)");
    assert_eq!(check_os("ID=\"debian'\nVERSION_ID=13\n", None).unwrap_err(), unsupported("an unrecognised system"));
    // DB10e: 43 names, the first and the last.
    let ok_after = check_os("ID=x\nID_LIKE=ubuntu\nUBUNTU_CODENAME=resolute\n", None);
    assert!(ok_after.is_ok());
    for old in ["warty", "questing"] {
        assert!(check_os(&format!("ID=x\nID_LIKE=ubuntu\nUBUNTU_CODENAME={}\n", old), None).is_err(), "{}", old);
    }
}

/// E8, E15, E18 and DB2, DB17, DB22 through `preflight`: which files are read, and every problem listed (C1, C2).
#[test]
fn deb13_preflight_reads_the_files_and_lists_every_problem() {
    // E8 DB17: neither os-release file; DB22 is still listed after it when the directory is missing (C1, C2).
    let (s, h) = debian("deb13-noosrelease");
    std::fs::remove_file(s.0.join("etc/os-release")).unwrap();
    let p = preflight(&h, &domain());
    assert_eq!(p, ["cannot read /etc/os-release or /usr/lib/os-release: this does not look like Debian or Ubuntu"]);
    std::fs::remove_dir_all(s.0.join("run")).unwrap();
    let p = preflight(&h, &domain());
    assert_eq!(p.len(), 2, "{:?}", p);
    assert!(p[0].starts_with("cannot read /etc/os-release") && p[1].starts_with("systemd is not running"), "{:?}", p);
    // E15: only /usr/lib/os-release.
    let (s, h) = debian("deb13-usrlib");
    std::fs::remove_file(s.0.join("etc/os-release")).unwrap();
    put(&s.0, "/usr/lib/os-release", "ID=debian\nVERSION_ID=\"13\"\n");
    assert!(preflight(&h, &domain()).is_empty());
    // /etc/os-release wins over /usr/lib/os-release when both are there.
    put(&s.0, "/etc/os-release", "ID=fedora\n");
    assert!(preflight(&h, &domain())[0].contains("(fedora)"));
    // E18 DB22: E1's files, no run/systemd/system: exactly the one line.
    let (s, h) = debian("deb13-nosystemd");
    std::fs::remove_dir_all(s.0.join("run")).unwrap();
    assert_eq!(preflight(&h, &domain()), ["systemd is not running on this machine (/run/systemd/system is missing): WebMV runs as a systemd service"]);
    // C2: fedora without systemd gives DB16's line, then DB22's.
    put(&s.0, "/etc/os-release", "ID=fedora\nVERSION_ID=43\n");
    let p = preflight(&h, &domain());
    assert_eq!(p.len(), 2);
    assert!(p[0].starts_with("this system (fedora) is not supported") && p[1].starts_with("systemd is not running"), "{:?}", p);
    // With the directory, DB22 passes.
    let (_s, h) = debian("deb13-systemd");
    assert!(preflight(&h, &domain()).is_empty());
    // DB2: an unreadable (a directory), an over-long or a non-UTF-8 /etc/debian_version is None - a derivative then refuses (DB13), Debian does not care.
    let (s, h) = debian("deb13-dv");
    put(&s.0, "/etc/os-release", "ID=lilidog\nID_LIKE=debian\n");
    assert!(preflight(&h, &domain()).is_empty());
    put(&s.0, "/etc/debian_version", &format!("13.2\n{}", "x".repeat(4100)));
    assert!(preflight(&h, &domain())[0].contains("does not name a Debian release"));
    std::fs::write(s.0.join("etc/debian_version"), b"13.2\n\xff").unwrap();
    assert!(preflight(&h, &domain())[0].contains("does not name a Debian release"));
    std::fs::remove_file(s.0.join("etc/debian_version")).unwrap();
    std::fs::create_dir(s.0.join("etc/debian_version")).unwrap();
    assert!(preflight(&h, &domain())[0].contains("does not name a Debian release"));
    // Debian itself never uses it.
    put(&s.0, "/etc/os-release", "ID=debian\nVERSION_ID=\"13\"\n");
    assert!(preflight(&h, &domain()).is_empty());
}

/// The old Ubuntu fixtures keep their answer on a Debian 13 machine (the Caddy policy reader looks only for dl.cloudsmith.io).
#[test]
fn deb13_the_policy_reader_gives_the_same_answer_for_debians_archive() {
    let from_repo = "caddy:\n  Installed: 2.10.0\n  Version table:\n *** 2.10.0 500\n        500 https://dl.cloudsmith.io/public/caddy/stable/deb/debian any-version/main amd64 Packages\n        100 /var/lib/dpkg/status\n     2.6.2 500\n        500 http://deb.debian.org/debian trixie/main amd64 Packages\n";
    assert!(caddy_installed_from_repository(from_repo));
    let other = "caddy:\n  Installed: 2.6.2\n  Version table:\n     2.10.0 500\n        500 https://dl.cloudsmith.io/public/caddy/stable/deb/debian any-version/main amd64 Packages\n *** 2.6.2 500\n        500 http://deb.debian.org/debian trixie/main amd64 Packages\n        100 /var/lib/dpkg/status\n";
    assert!(!caddy_installed_from_repository(other));
}

// ---- the TPM libraries (DB23-DB25e) ----------------------------------------------------------------------

use install::host::Output;
use std::collections::VecDeque;

/// dsk's measured `systemd-creds has-tpm2` (7 Dec 2026): partial, the libraries missing.
const PARTIAL: &str = "partial\n+firmware\n+driver\n-libraries\n+system\n+subsystem\n";
const FULL: &str = "yes\n+firmware\n+driver\n+libraries\n+system\n+subsystem\n";
/// dsk's names (`apt-cache pkgnames libtss2-`), with a -dev, a -doc and a -dbgsym that must be ignored.
const NAMES: &str = "libtss2-esys-3.0.2-0t64\nlibtss2-esys-3.0.2-0t64-dbgsym\nlibtss2-dev\nlibtss2-doc\nlibtss2-rc0t64\nlibtss2-rc-dev\nlibtss2-mu-4.0.1-0t64\nlibtss2-tcti-device0t64\nlibtss2-mu-dev\n";

/// The rehearsal host with `systemd-creds has-tpm2` and `apt-cache pkgnames` answered from scripts, one entry per call (DB25e); every
/// other command, and every call once a script has run out, is the rehearsal's own.
struct TpmHost {
    inner: RehearsalHost,
    tpm: VecDeque<(i32, String)>,
    names: VecDeque<(i32, String)>,
    /// The exit code of `apt-get install -y libtss2...`.
    apt_code: i32,
    /// Every `has-tpm2` call, in order with the position in the host's log, and the order of the sealing.
    tpm_calls: usize,
}

impl TpmHost {
    fn new(inner: RehearsalHost, tpm: &[(i32, &str)], names: &[(i32, &str)]) -> TpmHost {
        let f = |v: &[(i32, &str)]| v.iter().map(|(c, t)| (*c, t.to_string())).collect();
        TpmHost { inner, tpm: f(tpm), names: f(names), apt_code: 0, tpm_calls: 0 }
    }
}

impl Host for TpmHost {
    fn path(&self, l: &str) -> PathBuf {
        self.inner.path(l)
    }
    fn is_root(&self) -> bool {
        self.inner.is_root()
    }
    fn have_tool(&self, n: &str) -> bool {
        self.inner.have_tool(n)
    }
    fn exists(&self, l: &str) -> bool {
        self.inner.exists(l)
    }
    fn read(&self, l: &str) -> std::io::Result<Vec<u8>> {
        self.inner.read(l)
    }
    fn write_file(&mut self, l: &str, d: &[u8], m: u32, o: &install::host::Owner) -> std::io::Result<()> {
        self.inner.write_file(l, d, m, o)
    }
    fn rewrite_file(&mut self, l: &str, d: &[u8]) -> std::io::Result<()> {
        self.inner.rewrite_file(l, d)
    }
    fn make_dir(&mut self, l: &str, m: u32, o: &install::host::Owner) -> std::io::Result<()> {
        self.inner.make_dir(l, m, o)
    }
    fn chmod(&mut self, l: &str, m: u32) -> std::io::Result<()> {
        self.inner.chmod(l, m)
    }
    fn chown_tree(&mut self, l: &str, o: &install::host::Owner) -> std::io::Result<()> {
        self.inner.chown_tree(l, o)
    }
    fn remove_file(&mut self, l: &str) -> std::io::Result<()> {
        self.inner.remove_file(l)
    }
    fn remove_tree(&mut self, l: &str) -> std::io::Result<()> {
        self.inner.remove_tree(l)
    }
    fn install_self(&mut self, l: &str) -> std::io::Result<()> {
        self.inner.install_self(l)
    }
    fn run(&mut self, cmd: &str, args: &[&str], stdin: Option<&[u8]>) -> std::io::Result<Output> {
        let scripted = match (cmd, args) {
            ("systemd-creds", ["has-tpm2"]) => {
                self.tpm_calls += 1;
                self.tpm.pop_front()
            }
            ("apt-cache", ["pkgnames", "libtss2-"]) => self.names.pop_front(),
            _ => None,
        };
        if let Some((code, text)) = scripted {
            // Logged as the rehearsal logs, so the order of the steps can be read from `inner.log`.
            self.inner.log.push(format!("run {} {}", cmd, args.join(" ")));
            return Ok(Output { code, stdout: text.into_bytes(), stderr: String::new() });
        }
        if cmd == "apt-get" && args.len() == 4 && args[0] == "install" && args[2].starts_with("libtss2-") {
            self.inner.log.push(format!("run {} {}", cmd, args.join(" ")));
            return Ok(Output { code: self.apt_code, stdout: Vec::new(), stderr: "apt said no".to_string() });
        }
        self.inner.run(cmd, args, stdin)
    }
    fn wait_health(&mut self, s: &str) -> bool {
        self.inner.wait_health(s)
    }
}

fn tpm_install(h: &mut TpmHost) -> (Result<steps::Report, String>, String) {
    let mut out = Vec::new();
    let r = install(h, &domain(), "alice", &mut out);
    (r, String::from_utf8(out).unwrap())
}

const TPM_APT: &str = "run apt-get install -y libtss2-esys-3.0.2-0t64 libtss2-rc0t64";

/// E19: the libraries are installed once, after Caddy and before the key is sealed, and the install goes on.
#[test]
fn deb13_e19_the_tpm_libraries_are_installed_before_the_key_is_sealed() {
    let (_s, rh) = debian("deb13-e19");
    // the probe, the re-probe, and seal_key's own probe
    let mut h = TpmHost::new(rh, &[(16, PARTIAL), (0, FULL), (0, FULL)], &[(0, NAMES)]);
    let (r, said) = tpm_install(&mut h);
    let r = r.unwrap();
    assert!(r.tpm, "the key was sealed with the TPM");
    assert_eq!(h.tpm_calls, 3);
    let log = &h.inner.log;
    assert_eq!(log.iter().filter(|l| *l == TPM_APT).count(), 1);
    let at = |n: &str| log.iter().position(|l| l.contains(n)).unwrap_or_else(|| panic!("{} missing:\n{}", n, log.join("\n")));
    let caddy_policy = at("run apt-cache policy caddy");
    let pkgnames = at("run apt-cache pkgnames libtss2-");
    let apt = at(TPM_APT);
    let encrypt = at("run systemd-creds encrypt");
    let user = at("run useradd");
    assert!(caddy_policy < pkgnames && pkgnames < apt && apt < user && user < encrypt,"{}", log.join("\n"));
    assert!(said.contains("  the TPM libraries: installing libtss2-esys-3.0.2-0t64 libtss2-rc0t64 (this machine has a TPM, and systemd needs them to bind the master key to it)\n"), "{}", said);
    assert!(said.contains("  the TPM libraries: installed\n"), "{}", said);
    assert!(said.contains("bound to this machine's TPM"), "{}", said);
    // uninstall never removes them (DB25).
    let apt_before = h.inner.log.iter().filter(|l| l.starts_with("run apt-get")).count();
    let mut out = Vec::new();
    uninstall(&mut h, true, &mut Cursor::new(format!("{}\n", purge_phrase()).into_bytes()), &mut out).unwrap();
    assert_eq!(h.inner.log.iter().filter(|l| l.starts_with("run apt-get")).count(), apt_before, "uninstall runs no apt-get");
    assert!(!String::from_utf8(out).unwrap().contains("libtss2"));
}

/// E20 and DB23: any answer but `+firmware` with `-libraries` and no other `-` line changes nothing.
#[test]
fn deb13_e20_other_tpm_answers_install_nothing() {
    let cases: [(i32, &str); 6] = [
        (1, "no\n-firmware\n-driver\n-libraries\n"),
        (0, FULL),
        (16, "partial\n+firmware\n-driver\n-libraries\n+system\n+subsystem\n"), // a -driver machine: packages cannot help (DB23)
        (16, "partial\n+firmware\n+driver\n-libraries\n+system\n-subsystem\n"),
        (16, "partial\n-firmware\n+driver\n-libraries\n"),
        (16, ""),
    ];
    for (i, (code, text)) in cases.iter().enumerate() {
        let (_s, rh) = debian(&format!("deb13-e20-{}", i));
        let mut h = TpmHost::new(rh, &[(*code, text), (1, "no\n")], &[(0, NAMES)]);
        let (r, _) = tpm_install(&mut h);
        r.unwrap_or_else(|e| panic!("case {}: {}", i, e));
        assert!(!h.inner.log.iter().any(|l| l.contains("libtss2")), "case {}: {}", i, h.inner.log.join("\n"));
    }
    // The rehearsal's own answer (`no`, exit 1): no TPM was found, as before.
    let (_s, rh) = debian("deb13-e20-stub");
    let mut h = rh;
    let mut out = Vec::new();
    let r = install(&mut h, &domain(), "alice", &mut out).unwrap();
    assert!(!r.tpm);
    assert!(String::from_utf8(out).unwrap().contains("no TPM was found"));
    assert!(!h.log.iter().any(|l| l.contains("libtss2")));
}

fn nothing_of_wmv(s: &Scratch, h: &TpmHost) {
    for p in ["var/lib/wmv", "etc/credstore.encrypted", "etc/systemd/system/wmv.service", "etc/caddy/wmv.caddy", "usr/local/bin/wmv"] {
        assert!(!s.0.join(p).exists(), "{} was made", p);
    }
    assert!(!h.inner.log.iter().any(|l| l.starts_with("run useradd") || l.starts_with("run systemd-creds encrypt")), "{}", h.inner.log.join("\n"));
}

/// E19a, DB25c: still `-libraries` afterwards.
#[test]
fn deb13_e19a_libraries_installed_but_still_unusable_stops() {
    let (s, rh) = debian("deb13-e19a");
    let mut h = TpmHost::new(rh, &[(16, PARTIAL), (16, PARTIAL)], &[(0, NAMES)]);
    let (r, _) = tpm_install(&mut h);
    let e = r.unwrap_err();
    assert_eq!(
        e,
        "the TPM libraries were installed, but systemd still cannot use this machine's TPM (systemd-creds has-tpm2). This run made nothing of WebMV's but Caddy's repository and Caddy (wmv uninstall --purge removes the repository)"
    );
    assert!(!e.contains("What was done stays"), "DB25d");
    nothing_of_wmv(&s, &h);
    // a re-probe with no `+libraries` line at all stops too
    let (s, rh) = debian("deb13-e19a2");
    let mut h = TpmHost::new(rh, &[(16, PARTIAL), (1, "no\n-firmware\n")], &[(0, NAMES)]);
    assert!(tpm_install(&mut h).0.unwrap_err().starts_with("the TPM libraries were installed, but"));
    nothing_of_wmv(&s, &h);
}

/// E19b, DB24, DB25b: not exactly one of each, never a guess; apt-get never run for them.
#[test]
fn deb13_e19b_names_that_cannot_be_told_apart_stop_before_apt() {
    let stop = "this machine has a TPM, but its TPM libraries are not installed and WebMV could not tell which packages hold them (apt-cache pkgnames libtss2-). Install the libtss2-esys and libtss2-rc packages, then run wmv install again. This run made nothing of WebMV's but Caddy's repository and Caddy (wmv uninstall --purge removes the repository)";
    let lists: [(i32, &str); 5] = [
        (0, "libtss2-esys-3.0.2-0t64\nlibtss2-mu-4.0.1-0t64\n"),                                    // no rc
        (0, "libtss2-rc0t64\n"),                                                                    // no esys
        (0, "libtss2-esys-3.0.2-0t64\nlibtss2-esys-4.0-0t64\nlibtss2-rc0t64\n"),                    // two esys
        (0, "libtss2-esys-3.0.2-0t64\nlibtss2-rc0t64\nlibtss2-rc1t64\n"),                           // two rc
        (100, ""),                                                                                  // apt-cache failed
    ];
    for (i, l) in lists.iter().enumerate() {
        let (s, rh) = debian(&format!("deb13-e19b-{}", i));
        let mut h = TpmHost::new(rh, &[(16, PARTIAL)], &[*l]);
        let e = tpm_install(&mut h).0.unwrap_err();
        assert_eq!(e, stop, "case {}", i);
        assert!(!h.inner.log.iter().any(|l| l.contains("libtss2-esys") || l.starts_with("run apt-get install -y libtss2")), "case {}", i);
        nothing_of_wmv(&s, &h);
    }
}

/// DB25a: apt-get fails.
#[test]
fn deb13_apt_failure_for_the_tpm_libraries_stops_with_the_code() {
    let (s, rh) = debian("deb13-apt");
    let mut h = TpmHost::new(rh, &[(16, PARTIAL)], &[(0, NAMES)]);
    h.apt_code = 100;
    let e = tpm_install(&mut h).0.unwrap_err();
    assert_eq!(
        e,
        "the TPM libraries (libtss2-esys-3.0.2-0t64 libtss2-rc0t64) could not be installed (apt-get exit 100); the master key would not be bound to this machine's TPM. This run made nothing of WebMV's but Caddy's repository and Caddy (wmv uninstall --purge removes the repository)"
    );
    assert!(!e.contains("What was done stays"));
    nothing_of_wmv(&s, &h);
}

#[test]
fn refuses_missing_tools_naming_each() {
    for tool in ["gpg", "apt-get", "apt-cache", "systemd-creds", "systemctl", "useradd"] {
        let (_s, mut h) = debian("tool");
        h.tools.remove(tool);
        let e = run_install(&mut h, &domain()).unwrap_err();
        assert_untouched(&h, &e, &format!("{} was not found", tool));
    }
    let (_s, mut h) = debian("two");
    h.tools.remove("gpg");
    h.tools.remove("systemd-creds");
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("gpg was not found") && e.contains("systemd-creds was not found"), "all problems at once: {}", e);
    // curl or wget: one is enough; neither is a refusal. Caddy itself need not be there yet.
    let (_s, mut h) = debian("nocurl");
    h.tools.remove("curl");
    h.tools.remove("caddy");
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert_untouched(&h, &e, "neither curl nor wget");
}

#[test]
fn a_missing_caddy_group_after_the_package_stops_the_install_after_the_repository_only() {
    let (s, mut h) = debian("nogroup");
    put(&s.0, "/etc/group", "root:x:0:\n");
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("the group caddy does not exist"), "{}", e);
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd") || l.starts_with("mkdir /var/lib/wmv")), "{}", h.log.join("\n"));
}

#[test]
fn refuses_an_existing_installation_whatever_part_exists() {
    for part in ["/etc/systemd/system/wmv.service", "/etc/credstore.encrypted/wmv.master", "/etc/caddy/wmv.caddy", "/var/lib/wmv/system.wmv"] {
        let (s, mut h) = debian("existing");
        put(&s.0, part, "x");
        let e = run_install(&mut h, &domain()).unwrap_err();
        assert_untouched(&h, &e, "installed already");
        assert!(e.contains("uninstall --purge"), "{}", e);
        assert_eq!(std::fs::read_to_string(s.0.join(part.trim_start_matches('/'))).unwrap(), "x", "never touched");
    }
}

#[test]
fn an_installation_made_under_the_first_name_is_refused_and_named() {
    for (part, named) in [("/etc/systemd/system/tfmd.service", "/etc/systemd/system/tfmd.service"), ("/var/lib/tfmd/system.tfmd", "/var/lib/tfmd")] {
        let (s, mut h) = debian("oldname");
        put(&s.0, part, "x");
        let e = run_install(&mut h, &domain()).unwrap_err();
        assert_untouched(&h, &e, "first name (tfmd)");
        assert!(e.contains(named), "the refusal names {}: {}", named, e);
        assert_eq!(std::fs::read_to_string(s.0.join(part.trim_start_matches('/'))).unwrap(), "x", "never touched");
    }
}

#[test]
fn the_unit_carries_the_tagline_as_its_description() {
    assert!(install::text::unit("/usr/local/bin/wmv").contains("\nDescription=WebMV - Web Multi-value Database\n"));
}

#[test]
fn a_second_install_over_a_finished_one_is_refused() {
    let (_s, mut h) = debian("twice");
    run_install(&mut h, &domain()).unwrap();
    h.log.clear();
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert_untouched(&h, &e, "installed already");
}

#[test]
fn never_overwrites_an_existing_site() {
    let (s, mut h) = debian("site");
    put(&s.0, "/etc/caddy/Caddyfile", "db.example.com {\n\trespond \"mine\"\n}\n");
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert_untouched(&h, &e, "already has a site for db.example.com");
    assert!(preflight(&h, &Target::Domain("other.example.com".into())).is_empty());
}

// ---- idempotence of the safe steps -------------------------------------------------------------------

#[test]
fn an_existing_user_and_directories_are_reused() {
    let (s, mut h) = debian("reuse");
    h.users.insert("wmv".into());
    std::fs::create_dir_all(s.0.join("var/lib/wmv")).unwrap();
    std::fs::create_dir_all(s.0.join("etc/credstore.encrypted")).unwrap();
    run_install(&mut h, &domain()).unwrap();
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd")), "the user exists: no useradd");
    // And the safe steps can be repeated: the directory and user steps again change nothing.
    h.log.clear();
    assert!(!h.create_user("wmv").unwrap());
    h.make_dir(DATA_DIR, 0o700, &install::host::Owner::new("wmv", "wmv")).unwrap();
    h.make_dir(CRED_DIR, 0o700, &install::host::Owner::root()).unwrap();
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd")));
}

#[test]
fn a_service_that_does_not_answer_fails_the_install_with_the_journal() {
    let (_s, mut h) = debian("unhealthy");
    h.healthy = false;
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("did not answer /health"), "{}", e);
    assert!(e.contains("simulated journal line"), "the last journal lines are shown: {}", e);
    assert!(h.log.iter().any(|l| l == "run journalctl -u wmv.service -n 20 --no-pager"));
    // Through the binary's entry point the exit status is non-zero too (see cli tests); here no password is returned.
}

#[test]
fn the_unit_does_not_restart_for_ever() {
    let u = unit(BINARY);
    for want in ["RestartSec=5\n", "StartLimitIntervalSec=60\n", "StartLimitBurst=3\n"] {
        assert!(u.contains(want), "unit lacks {:?}", want);
    }
    // The start limit belongs to [Unit] (systemd reads it there).
    let unit_sec = u.split("[Service]").next().unwrap();
    assert!(unit_sec.contains("StartLimitBurst=3"));
}

#[test]
fn a_failed_command_stops_with_the_command_named() {
    let (_s, mut h) = debian("fail");
    h.fail.push(("systemctl enable --now".into(), 1));
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("systemctl enable --now wmv.service"), "{}", e);
    assert!(e.contains("uninstall --purge"));
}

// ---- uninstall ---------------------------------------------------------------------------------------

fn installed(tag: &str) -> (Scratch, RehearsalHost) {
    let (s, mut h) = debian(tag);
    run_install(&mut h, &domain()).unwrap();
    h.log.clear();
    (s, h)
}

fn run_uninstall(h: &mut RehearsalHost, purge: bool, typed: &str) -> Result<String, String> {
    let mut out = Vec::new();
    let r = uninstall(h, purge, &mut Cursor::new(typed.as_bytes().to_vec()), &mut out);
    let text = String::from_utf8(out).unwrap();
    r.map(|_| text)
}

#[test]
fn uninstall_keeps_the_data_and_the_sealed_key() {
    let (s, mut h) = installed("keep");
    let before = std::fs::read_to_string(s.0.join("etc/caddy/Caddyfile")).unwrap();
    assert!(before.contains(IMPORT_LINE));
    let text = run_uninstall(&mut h, false, "").unwrap();
    assert!(!s.0.join("etc/systemd/system/wmv.service").exists());
    assert!(!s.0.join("etc/caddy/wmv.caddy").exists());
    assert_eq!(std::fs::read_to_string(s.0.join("etc/caddy/Caddyfile")).unwrap(), ":80 {\n\troot * /usr/share/caddy\n\tfile_server\n}\n");
    assert!(s.0.join("var/lib/wmv/system.wmv").exists());
    assert!(s.0.join("var/lib/wmv/main.wmv").exists());
    assert!(s.0.join("etc/credstore.encrypted/wmv.master").exists());
    assert!(text.contains("are kept"), "{}", text);
    assert!(h.log.iter().any(|l| l == "run systemctl disable --now wmv.service"));
    let stop = h.log.iter().position(|l| l.contains("disable --now")).unwrap();
    let rm = h.log.iter().position(|l| l == "remove /etc/systemd/system/wmv.service").unwrap();
    assert!(stop < rm, "stop before removing the unit");
    assert!(!h.log.iter().any(|l| l.contains("userdel")), "no purge: the user stays");
}

#[test]
fn uninstall_needs_root() {
    let (_s, mut h) = installed("uroot");
    h.root_user = false;
    assert!(run_uninstall(&mut h, false, "").unwrap_err().contains("must be run as root"));
    assert!(h.log.is_empty());
}

#[test]
fn purge_refuses_without_the_exact_phrase_and_changes_nothing() {
    for typed in ["", "\n", "yes\n", "delete everything\n", &format!("{} \n", purge_phrase()), &purge_phrase().to_uppercase()] {
        let (s, mut h) = installed("purge-no");
        let e = run_uninstall(&mut h, true, typed).unwrap_err();
        assert!(e.contains("nothing was changed"), "{}", e);
        assert!(h.log.is_empty(), "typed {:?}: did {:?}", typed, h.log);
        assert!(s.0.join("var/lib/wmv/system.wmv").exists());
        assert!(s.0.join("etc/systemd/system/wmv.service").exists(), "not even the unit goes without the phrase");
    }
}

#[test]
fn purge_with_the_phrase_deletes_what_it_named() {
    let (s, mut h) = installed("purge-yes");
    let mut out = Vec::new();
    let phrase = purge_phrase();
    uninstall(&mut h, true, &mut Cursor::new(format!("{}\n", phrase).into_bytes()), &mut out).unwrap();
    let said = String::from_utf8(out).unwrap();
    assert!(said.contains(&phrase), "the phrase is printed");
    assert!(said.contains("/var/lib/wmv") && said.contains("/etc/credstore.encrypted/wmv.master"), "{}", said);
    assert!(!s.0.join("var/lib/wmv").exists());
    assert!(!s.0.join("etc/credstore.encrypted/wmv.master").exists());
    assert!(!s.0.join("etc/systemd/system/wmv.service").exists());
    assert!(!s.0.join("usr/local/bin/wmv").exists());
    assert!(h.log.iter().any(|l| l == "run userdel wmv"));
    // With CRLF line ends too, and a second purge has nothing to do.
    let text = run_uninstall(&mut h, true, &format!("{}\r\n", phrase)).unwrap();
    assert!(text.contains("not installed"), "{}", text);
}

#[test]
fn uninstall_after_a_half_install_works() {
    let (s, mut h) = debian("half");
    h.fail.push(("systemctl enable --now".into(), 1));
    assert!(run_install(&mut h, &domain()).is_err());
    run_uninstall(&mut h, true, &format!("{}\n", purge_phrase())).unwrap();
    assert!(!s.0.join("var/lib/wmv").exists());
    assert!(!s.0.join("etc/caddy/wmv.caddy").exists());
    // ... and after that an install goes through.
    h.fail.clear();
    run_install(&mut h, &domain()).unwrap();
}

#[test]
fn a_caddyfile_made_by_the_install_goes_with_it() {
    let (s, mut h) = debian("ownedcaddyfile");
    std::fs::remove_file(s.0.join("etc/caddy/Caddyfile")).unwrap();
    run_install(&mut h, &Target::Local).unwrap();
    run_uninstall(&mut h, false, "").unwrap();
    assert!(!s.0.join("etc/caddy/Caddyfile").exists());
}

// ---- Caddy's own apt repository -----------------------------------------------------------------------

const KEYRING: &str = "usr/share/keyrings/caddy-stable-archive-keyring.gpg";
const SOURCE: &str = "etc/apt/sources.list.d/caddy-stable.sources";
const WRONG_FPR: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

fn mode_of(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

/// Nothing of the repository, the user, the data or Caddy's configuration was made.
fn assert_nothing_created(s: &Scratch, h: &RehearsalHost) {
    let mut files = Vec::new();
    all_files(&s.0, &mut files);
    let mut names: Vec<String> = files.iter().map(|f| f.strip_prefix(&s.0).unwrap().display().to_string()).collect();
    names.sort();
    assert_eq!(names, ["etc/caddy/Caddyfile", "etc/debian_version", "etc/group", "etc/os-release"], "only what the test put there remains");
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd") || l.starts_with("run apt-get") || (l.starts_with("mkdir ") && !l.contains("wmv-gpg-")) || l.starts_with("write ")), "{}", h.log.join("\n"));
}

/// Every gpg call carries `--homedir` of one directory that is gone again when install returns.
fn assert_gpg_home_gone(s: &Scratch, h: &RehearsalHost) {
    let calls: Vec<&String> = h.log.iter().filter(|l| l.starts_with("run gpg ")).collect();
    assert!(!calls.is_empty());
    let mut homes = std::collections::BTreeSet::new();
    for c in &calls {
        assert!(c.contains("--no-autostart"), "{}", c);
        let w: Vec<&str> = c.split(' ').collect();
        let i = w.iter().position(|x| *x == "--homedir").unwrap_or_else(|| panic!("no --homedir: {}", c));
        homes.insert(w[i + 1].to_string());
    }
    assert_eq!(homes.len(), 1, "{:?}", homes);
    let home = homes.into_iter().next().unwrap();
    assert!(home.starts_with(s.0.to_str().unwrap()) && home.contains("wmv-gpg-"), "{}", home);
    assert!(!Path::new(&home).exists(), "gpg home left behind: {}", home);
}

#[test]
fn gpg_runs_in_a_temporary_home_that_is_gone_afterwards() {
    let (s, mut h) = debian("gpghome");
    run_install(&mut h, &domain()).unwrap();
    assert_gpg_home_gone(&s, &h);
    let (s, mut h) = debian("gpghomewrong");
    h.key_fingerprints = vec![WRONG_FPR.to_string()];
    assert!(run_install(&mut h, &domain()).is_err());
    assert_gpg_home_gone(&s, &h);
}

#[test]
fn repository_good_key_writes_the_files_with_exact_contents_and_modes() {
    let (s, mut h) = debian("repogood");
    h.tools.remove("caddy"); // Ubuntu's own package is not installed yet; the apt stub brings caddy in
    run_install(&mut h, &domain()).unwrap();
    let mut dearmored = install::host::DEARMOR_TAG.to_vec();
    dearmored.extend_from_slice(&h.key_bytes);
    assert_eq!(std::fs::read(s.0.join(KEYRING)).unwrap(), dearmored);
    assert_eq!(mode_of(&s.0.join(KEYRING)), 0o644);
    assert_eq!(
        std::fs::read_to_string(s.0.join(SOURCE)).unwrap(),
        "Types: deb\nURIs: https://dl.cloudsmith.io/public/caddy/stable/deb/debian\nSuites: any-version\nComponents: main\nSigned-By: /usr/share/keyrings/caddy-stable-archive-keyring.gpg\n"
    );
    assert_eq!(mode_of(&s.0.join(SOURCE)), 0o644);
    assert!(!std::fs::read_to_string(s.0.join(SOURCE)).unwrap().contains("deb-src"));
    // The download goes to a temporary file that is gone again, from the one URL, over https.
    let curl = h.log.iter().find(|l| l.starts_with("run curl ")).unwrap();
    assert!(curl.ends_with("https://dl.cloudsmith.io/public/caddy/stable/gpg.key") && curl.contains("--proto =https"), "{}", curl);
    let mut files = Vec::new();
    all_files(&s.0, &mut files);
    assert!(!files.iter().any(|f| f.to_string_lossy().contains("wmv-caddy-key")), "temporary key file left behind");
    // The record of what WebMV wrote.
    let state = std::fs::read_to_string(s.0.join("etc/wmv/caddy-repository")).unwrap();
    assert_eq!(parse_repo_state(&state), (true, true));
    // The package is installed with one apt command, after an update.
    let upd = h.log.iter().position(|l| l == "run apt-get update").unwrap();
    let ins = h.log.iter().position(|l| l.starts_with("run apt-get install -y")).unwrap();
    assert!(upd < ins && h.log[ins].ends_with(" caddy"));
}

#[test]
fn repository_wrong_fingerprint_is_refused_with_nothing_created() {
    let (s, mut h) = debian("repowrong");
    h.key_fingerprints = vec![WRONG_FPR.to_string()];
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains(WRONG_FPR) && e.contains(CADDY_KEY_FINGERPRINT), "both fingerprints named: {}", e);
    assert_nothing_created(&s, &h);
}

#[test]
fn repository_key_file_with_two_primary_keys_is_refused() {
    let (s, mut h) = debian("repotwo");
    h.key_fingerprints = vec![CADDY_KEY_FINGERPRINT.to_string(), WRONG_FPR.to_string()];
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("2 primary keys"), "{}", e);
    assert_nothing_created(&s, &h);
}

#[test]
fn the_pinned_fingerprint_is_checked_on_the_first_fpr_after_pub_only() {
    let good = format!("pub:-:255:22:X:1:::-:::scESCA:::::ed25519:::0:\nfpr:::::::::{}:\nsub:-:255:18:Y:1:::::e::::::cv25519::\nfpr:::::::::{}:\n", CADDY_KEY_FINGERPRINT, WRONG_FPR);
    assert!(check_key_listing(&good).is_ok());
    let bad = format!("pub:-:255:22:X:1:::-:::scESCA:::::ed25519:::0:\nfpr:::::::::{}:\nsub:-:255:18:Y:1:::::e::::::cv25519::\nfpr:::::::::{}:\n", WRONG_FPR, CADDY_KEY_FINGERPRINT);
    assert!(check_key_listing(&bad).is_err(), "a matching SUBkey fingerprint must not do");
    assert!(check_key_listing("").is_err());
}

#[test]
fn repository_files_that_match_are_reused() {
    let (s, mut h) = debian("reporeuse");
    let mut dearmored = install::host::DEARMOR_TAG.to_vec();
    dearmored.extend_from_slice(&h.key_bytes);
    let k = s.0.join(KEYRING);
    std::fs::create_dir_all(k.parent().unwrap()).unwrap();
    std::fs::write(&k, &dearmored).unwrap();
    put(&s.0, "/etc/apt/sources.list.d/caddy-stable.sources", &caddy_source());
    run_install(&mut h, &domain()).unwrap();
    assert!(!h.log.iter().any(|l| l.starts_with("write ") && (l.contains("caddy-stable"))), "matching files are not rewritten:\n{}", h.log.join("\n"));
    // They were not WebMV's, so they are not in its record and a purge leaves them.
    assert!(!s.0.join("etc/wmv/caddy-repository").exists() || parse_repo_state(&std::fs::read_to_string(s.0.join("etc/wmv/caddy-repository")).unwrap()) == (false, false));
    run_uninstall(&mut h, true, &format!("{}\n", purge_phrase())).unwrap();
    assert!(s.0.join(KEYRING).exists() && s.0.join(SOURCE).exists());
}

#[test]
fn repository_files_that_differ_are_refused_naming_them() {
    let (s, mut h) = debian("repodiffer");
    put(&s.0, "/etc/apt/sources.list.d/caddy-stable.sources", "Types: deb\nURIs: https://example.org/other\n");
    put(&s.0, "/usr/share/keyrings/caddy-stable-archive-keyring.gpg", "another key");
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains(SOURCE) && e.contains(KEYRING) && e.contains("never overwrites"), "{}", e);
    assert_eq!(std::fs::read_to_string(s.0.join(SOURCE)).unwrap(), "Types: deb\nURIs: https://example.org/other\n");
    assert_eq!(std::fs::read_to_string(s.0.join(KEYRING)).unwrap(), "another key");
    assert!(!h.log.iter().any(|l| l.starts_with("write ") || l.starts_with("run apt-get") || l.starts_with("run useradd")), "{}", h.log.join("\n"));
}

#[test]
fn a_caddy_package_not_from_the_repository_is_refused() {
    let (s, mut h) = debian("repoubuntu");
    h.policy_from_repository = false;
    let e = run_install(&mut h, &domain()).unwrap_err();
    assert!(e.contains("not the one from dl.cloudsmith.io"), "{}", e);
    assert!(!h.log.iter().any(|l| l.starts_with("run useradd") || l.starts_with("mkdir /var/lib/wmv")), "{}", h.log.join("\n"));
    assert!(!s.0.join("etc/caddy/wmv.caddy").exists());
}

#[test]
fn the_policy_reader_looks_at_the_installed_version_only() {
    let from_repo = "caddy:\n  Installed: 2.10.0\n  Version table:\n *** 2.10.0 500\n        500 https://dl.cloudsmith.io/public/caddy/stable/deb/debian any-version/main amd64 Packages\n        100 /var/lib/dpkg/status\n     2.6.2 500\n        500 http://archive.ubuntu.com/ubuntu resolute/universe amd64 Packages\n";
    assert!(caddy_installed_from_repository(from_repo));
    // The repository offers a version, but the installed one is Ubuntu's.
    let other = "caddy:\n  Installed: 2.6.2\n  Version table:\n     2.10.0 500\n        500 https://dl.cloudsmith.io/public/caddy/stable/deb/debian any-version/main amd64 Packages\n *** 2.6.2 500\n        500 http://archive.ubuntu.com/ubuntu resolute/universe amd64 Packages\n        100 /var/lib/dpkg/status\n";
    assert!(!caddy_installed_from_repository(other));
    assert!(!caddy_installed_from_repository("caddy:\n  Installed: (none)\n"));
}

#[test]
fn uninstall_keeps_caddy_and_its_repository_and_purge_removes_only_what_wmv_wrote() {
    // Plain uninstall keeps both files and the record.
    let (s, mut h) = installed("repokeep");
    let out = run_uninstall(&mut h, false, "").unwrap();
    assert!(s.0.join(KEYRING).exists() && s.0.join(SOURCE).exists() && s.0.join("etc/wmv/caddy-repository").exists());
    assert!(out.contains("Caddy and its apt repository stay installed"), "{}", out);
    assert!(!h.log.iter().any(|l| l.starts_with("run apt-get")), "uninstall never removes the package");
    // Purge removes both (WebMV wrote them) and says the package stays.
    let out = run_uninstall(&mut h, true, &format!("{}\n", purge_phrase())).unwrap();
    assert!(!s.0.join(KEYRING).exists() && !s.0.join(SOURCE).exists() && !s.0.join("etc/wmv").exists());
    assert!(out.contains("caddy package stays installed"), "{}", out);
    assert!(!h.log.iter().any(|l| l.starts_with("run apt-get")), "purge never removes the package");

    // Purge leaves a source file that was changed after WebMV wrote it, and a keyring WebMV did not write.
    let (s, mut h) = installed("repopartial");
    std::fs::write(s.0.join(SOURCE), "Types: deb\nURIs: https://mirror.example/changed\n").unwrap();
    put(&s.0, "/etc/wmv/caddy-repository", &repo_state_text(true, false));
    let out = run_uninstall(&mut h, true, &format!("{}\n", purge_phrase())).unwrap();
    assert!(s.0.join(SOURCE).exists(), "{}", out);
    assert!(s.0.join(KEYRING).exists(), "a keyring not in the record stays");
}
