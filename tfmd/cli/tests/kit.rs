// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The recovery key K2 and the recovery kit on the real binary (backups stage 5 as changed by `recovery-k2-names.md`): `backup kit`
//! (print, `--out`, `--verify`, `--mark-kept`), `key restore` and `install --restore`; what they refuse, what they never print, and what
//! they leave behind.  The recovery key is a 25-character secret in 5 groups of 5 that OPENS the master key through a lock in every
//! backup.  Every test works in a scratch directory with a made-up master key.  These tests REPLACE the K1 tests of the same names and
//! are at least as strict: the 102-character key, its 11 groups and numbered block, and the id and checksum groups are gone with it.

use auth::jx::Get;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use text::json::Json;

static N: AtomicU32 = AtomicU32::new(0);
const BIN: &str = env!("CARGO_BIN_EXE_wmv");

/// After `script` ends, wait until the `wmv` it started (its pid written to `pidfile`) has ended too: under load it can outlive
/// `script` a moment and still hold the system database.  Fails the test rather than go on if it is still there after 10 s.
fn wait_wmv_gone(pidfile: &Path) {
    let Ok(t) = std::fs::read_to_string(pidfile) else { return };
    let proc = format!("/proc/{}", t.trim());
    let start = std::time::Instant::now();
    while Path::new(&proc).exists() {
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "the wmv started under `script` (pid {}) is still running 10 s after `script` ended", t.trim());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
const AL: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

struct Env {
    root: PathBuf,
}

impl Env {
    fn new() -> Env {
        let root = PathBuf::from(format!("/tmp/tfmd-kit-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = db::backup::make::remove_tree(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.join("master.key")).unwrap();
        f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
        let e = Env { root };
        assert_eq!(e.run(&["user", "add", "boss", "--admin", "--generate-password"]).0, 0);
        assert_eq!(e.run(&["db", "create", "main"]).0, 0);
        // SPEC CHANGE (names table section 6, owner's N9): these stage-5 tests assert the standing `kit` entry and the paper-only proof,
        // which now hold at the `paper` level; the delivered level is `media` (tested in sealed_offsite.rs)
        assert_eq!(e.run(&["settings", "set", "backup_kit_proof", "paper"]).0, 0);
        // the first sealed backup makes the recovery secret (K14) and every backup carries its lock
        assert_eq!(e.run(&["backup", "now", "--all"]).0, 0);
        e
    }
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    fn key(&self) -> PathBuf {
        self.root.join("master.key")
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args).arg("--data-dir").arg(self.data()).arg("--key-file").arg(self.key());
        c.current_dir(&self.root);
        c
    }
    fn run_in(&self, args: &[&str], stdin: &str) -> (i32, String, String) {
        let mut ch = self.cmd(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let _ = ch.stdin.take().unwrap().write_all(stdin.as_bytes());
        let o = ch.wait_with_output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_in(args, "")
    }
    fn json_in(&self, args: &[&str], stdin: &str) -> (i32, Json) {
        let mut a = args.to_vec();
        a.extend(["--format", "json"]);
        let (c, out, err) = self.run_in(&a, stdin);
        (c, text::json::parse(out.trim()).unwrap_or_else(|e| panic!("not JSON ({}): {}{}", e, out, err)))
    }
    /// The master key of this installation.
    fn master(&self) -> crypto::SecretKey {
        db::master::load(&self.key()).unwrap()
    }
    fn system(&self) -> auth::System {
        // A child another test thread forked (`Command::spawn`) while this one's previous `System` was still open holds a copy of its lock
        // file until it execs - a moment, longer under load - so "in use by pid <this very process>" is waited out (10 s at most).
        let me = format!("(pid {},", std::process::id());
        let start = std::time::Instant::now();
        loop {
            match auth::System::open(&self.data(), &self.master(), auth::Config { moderate_hash: false, ..auth::Config::default() }) {
                Ok(s) => return s,
                Err(e) => {
                    let t = e.to_string();
                    if t.contains("in use by another wmv process") && t.contains(&me) && start.elapsed() < std::time::Duration::from_secs(10) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        continue;
                    }
                    panic!("{}", t);
                }
            }
        }
    }
    /// The recovery secret, opened as the command line opens it (the sealed record, the purpose key of the system key file).  Never call it
    /// while a server holds the data directory.
    fn secret(&self) -> db::recovery::Secret {
        let rec = self.system().recovery_current().expect("the first backup made the recovery secret");
        let kf = db::keyfile::read_v2(&db::Paths::of(&self.data().join("system")), &self.master()).unwrap();
        let purpose = db::purpose_key(kf.field_root.key(), &kf.db_id, "kit-wrap");
        db::recovery::unwrap_secret(&purpose, &rec.kit_id, &rec.sealed).expect("the record opens").0
    }
    /// The paper's line: `WMV-K2-` and 5 groups of 5.
    fn code(&self) -> String {
        self.secret().paper().line().to_string()
    }
    /// The kit id of this installation (8 upper-case hexadecimal characters).
    fn kit_id(&self) -> String {
        self.system().kit_current_id().expect("a kit id")
    }
    fn health(&self) -> Vec<Json> {
        let j = self.json_in(&["backup", "status"], "").1;
        match j.get("health") {
            Some(Json::Arr(a)) => a.clone(),
            _ => Vec::new(),
        }
    }
    fn kit_entries(&self) -> Vec<String> {
        self.health().iter().filter_map(|h| h.str("code").map(str::to_string)).filter(|c| c.starts_with("kit")).collect()
    }
    /// Every system audit entry's code and its whole stored text.
    fn audit(&self) -> Vec<(String, String)> {
        let sys = self.system();
        let count = sys.database().journals().audit.count();
        let rows = sys.database().journals().audit.entries(0, count as usize).unwrap();
        rows.iter()
            .filter_map(|(_, e)| e.after.as_deref())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .map(|t| (auth::Note::parse(t.as_bytes()).map(|n| n.code).unwrap_or_default(), t))
            .collect()
    }
    /// A command at a terminal (`script`), with `input` typed; None when the machine has no `script`.  What the person sees (their own
    /// typing, echoed by the terminal) is in the answer.
    fn at_terminal(&self, args: &[&str], input: &str) -> Option<(i32, String)> {
        Command::new("script").arg("--version").output().ok()?;
        let pidfile = self.root.join("terminal.pid");
        let _ = std::fs::remove_file(&pidfile);
        let line = format!("echo $$ > {}; exec {} {} --data-dir {} --key-file {}", pidfile.display(), BIN, args.join(" "), self.data().display(), self.key().display());
        let mut ch = Command::new("script").args(["-qec", &line, "/dev/null"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // Each typed line goes in only when the program has shown its prompt (what a person does), never all at once before the program asks.
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let mut stdout = ch.stdout.take().unwrap();
        let s2 = seen.clone();
        let reader = std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            while let Ok(n) = std::io::Read::read(&mut stdout, &mut b) {
                if n == 0 {
                    break;
                }
                s2.lock().unwrap().extend_from_slice(&b[..n]);
            }
        });
        let mut stdin = ch.stdin.take().unwrap();
        for l in input.split_inclusive('\n') {
            let before = seen.lock().unwrap().len();
            for _ in 0..100 {
                let s = seen.lock().unwrap();
                if s.len() > before && s.ends_with(b": ") {
                    break;
                }
                drop(s);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = stdin.write_all(l.as_bytes());
        }
        drop(stdin);
        let status = ch.wait().unwrap();
        let _ = reader.join();
        wait_wmv_gone(&pidfile);
        let out = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
        Some((status.code().unwrap_or(-1), out))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = db::backup::make::remove_tree(&self.root);
    }
}

/// The directory pass (`db::adopt_dir`, run after the system database opens): another database's `NAME.tfmd` becomes `NAME.wmv` once, said
/// on standard error AND audited in the SYSTEM journal (the database's name is the subject).
#[test]
fn a_database_renamed_from_its_old_extension_by_the_directory_pass_is_audited_in_the_system_journal() {
    let e = Env::new();
    std::fs::rename(e.data().join("main.wmv"), e.data().join("main.tfmd")).unwrap();
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert!(e.data().join("main.wmv").is_file() && !e.data().join("main.tfmd").exists(), "renamed: {}", err);
    assert!(err.contains("main.tfmd was renamed to main.wmv"), "{}", err);
    let moved: Vec<_> = e.audit().into_iter().filter(|(c, _)| c == "db.data_file_renamed").collect();
    assert_eq!(moved.len(), 1, "{:?}", moved);
    assert!(moved[0].1.contains("data file renamed from main.tfmd to main.wmv"), "{}", moved[0].1);
    // a second command finds nothing to rename and adds nothing
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert!(!err.contains("was renamed"), "{}", err);
    assert_eq!(e.audit().into_iter().filter(|(c, _)| c == "db.data_file_renamed").count(), 1);
}

/// One system-audit entry for each database renamed (the system database's own rename included) and NOTHING written into the others:
/// a command that is then refused leaves the adopted database's four files byte for byte.
#[test]
fn the_adopt_writes_one_system_entry_each_and_nothing_into_the_database_even_when_the_command_is_refused() {
    let e = Env::new();
    let files = ["main.key", "main.audit", "main.wal-archive"];
    let before: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(e.data().join(f)).unwrap()).collect();
    let data_before = std::fs::read(e.data().join("main.wmv")).unwrap();
    std::fs::rename(e.data().join("main.wmv"), e.data().join("main.tfmd")).unwrap();
    std::fs::rename(e.data().join("system.wmv"), e.data().join("system.tfmd")).unwrap();
    let (c, _, err) = e.run(&["user", "remove", "nobody_by_that_name"]);
    assert_ne!(c, 0, "the command is refused: {}", err);
    assert!(e.data().join("main.wmv").is_file() && e.data().join("system.wmv").is_file(), "the adopted names stay: {}", err);
    assert!(!e.data().join("main.tfmd").exists() && !e.data().join("system.tfmd").exists());
    assert_eq!(std::fs::read(e.data().join("main.wmv")).unwrap(), data_before, "the data file is the same bytes");
    for (f, b) in files.iter().zip(&before) {
        assert_eq!(&std::fs::read(e.data().join(f)).unwrap(), b, "{} is the same bytes", f);
    }
    let moved: Vec<String> = e.audit().into_iter().filter(|(c, _)| c == "db.data_file_renamed").map(|(_, t)| t).collect();
    assert_eq!(moved.len(), 2, "{:?}", moved);
    assert!(moved.iter().any(|t| t.contains("renamed from system.tfmd to system.wmv")) && moved.iter().any(|t| t.contains("renamed from main.tfmd to main.wmv")), "{:?}", moved);
}

fn old_names(e: &Env) {
    for n in ["main", "shop", "system"] {
        std::fs::rename(e.data().join(format!("{}.wmv", n)), e.data().join(format!("{}.tfmd", n))).unwrap();
    }
}

fn renamed_entries(e: &Env) -> Vec<String> {
    let mut v: Vec<String> = e.audit().into_iter().filter(|(c, _)| c == "db.data_file_renamed").map(|(_, t)| t).collect();
    v.sort();
    v
}

fn all_chains_verify(e: &Env) {
    for n in ["main", "shop", "system"] {
        let (c, out, err) = e.run(&["audit", "verify", "--db", n]);
        assert_eq!(c, 0, "audit verify {}: {}{}", n, out, err);
    }
}

/// Every command that opens the data folder audits what it renamed: `wmv user list` and `wmv dump` each write ONE system entry for each of the
/// three databases (the system database's included), none into the databases' own trails, none on a second open.
#[test]
fn every_command_that_opens_the_data_folder_audits_its_renames_once() {
    for command in ["user list", "dump"] {
        let e = Env::new();
        assert_eq!(e.run(&["db", "create", "shop"]).0, 0);
        old_names(&e);
        let (c, err) = if command == "dump" {
            let o = Command::new(BIN).args(["dump", "--catalog", "--key-file"]).arg(e.key()).arg(e.data().join("main")).current_dir(&e.root).output().unwrap();
            (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned())
        } else {
            let (c, _, err) = e.run(&["user", "list"]);
            (c, err)
        };
        assert_eq!(c, 0, "{}: {}", command, err);
        // `user list` adopts the whole folder; `dump` adopts only the database it opens (and the system database, to audit it)
        let expect: &[&str] = if command == "dump" { &["main", "system"] } else { &["main", "shop", "system"] };
        for n in expect {
            assert!(e.data().join(format!("{}.wmv", n)).is_file() && !e.data().join(format!("{}.tfmd", n)).exists(), "{} renamed by {}: {}", n, command, err);
        }
        let moved = renamed_entries(&e);
        assert_eq!(moved.len(), expect.len(), "{}: {:?}", command, moved);
        for n in expect {
            assert_eq!(moved.iter().filter(|t| t.contains(&format!("renamed from {}.tfmd to {}.wmv", n, n))).count(), 1, "{} {:?}", n, moved);
        }
        if command == "user list" {
            all_chains_verify(&e);
        }
        // a second open adds nothing new for what was done; the rest is adopted by `user list`, once each
        let (c, _, err) = e.run(&["user", "list"]);
        assert_eq!(c, 0, "{}", err);
        assert_eq!(renamed_entries(&e).len(), 3);
        all_chains_verify(&e);
    }
}

fn rename_entries_for(e: &Env, n: &str) -> usize {
    renamed_entries(e).iter().filter(|t| t.contains(&format!("renamed from {}.tfmd to {}.wmv", n, n))).count()
}

/// `wmv db migrate main` renames `main.tfmd` and succeeds even though no key opens the system database at the end of the command (the
/// command line gave none to the last step): the rename is RECORDED in the folder, and the next command that opens the system database
/// writes its one entry and removes the record; a further open adds nothing.
#[test]
fn a_migrate_that_renames_succeeds_and_its_rename_is_audited_by_the_next_open() {
    let e = Env::new();
    assert_eq!(e.run(&["db", "create", "shop"]).0, 0);
    std::fs::rename(e.data().join("main.wmv"), e.data().join("main.tfmd")).unwrap();
    let (c, out, err) = e.run(&["db", "migrate", "main"]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(e.data().join("main.wmv").is_file() && !e.data().join("main.tfmd").exists(), "{}", err);
    let rec = e.data().join("main.rename-pending");
    assert!(rec.is_file(), "the rename is recorded durably when the trail could not be written");
    assert_eq!(mode_of(&rec), 0o600);
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert_eq!(rename_entries_for(&e, "main"), 1, "{:?}", renamed_entries(&e));
    assert!(!rec.exists(), "the record is removed once the entry is written");
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert_eq!(renamed_entries(&e).len(), 1, "{:?}", renamed_entries(&e));
    all_chains_verify(&e);
}

/// `wmv db migrate --all` with main, shop and system old-named: one entry each.
#[test]
fn a_migrate_all_audits_every_rename_once() {
    let e = Env::new();
    assert_eq!(e.run(&["db", "create", "shop"]).0, 0);
    old_names(&e);
    let (c, out, err) = e.run(&["db", "migrate", "--all"]);
    assert_eq!(c, 0, "{}{}", out, err);
    for n in ["main", "shop", "system"] {
        assert!(e.data().join(format!("{}.wmv", n)).is_file() && !e.data().join(format!("{}.tfmd", n)).exists(), "{} {}", n, err);
    }
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    for n in ["main", "shop", "system"] {
        assert_eq!(rename_entries_for(&e, n), 1, "{} {:?}", n, renamed_entries(&e));
    }
    assert_eq!(renamed_entries(&e).len(), 3);
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert_eq!(renamed_entries(&e).len(), 3);
    all_chains_verify(&e);
}

/// A crash between writing the entry and removing the record leaves the record behind: the next open finds the entry in the trail and
/// writes nothing more.
#[test]
fn a_record_left_behind_after_its_entry_was_written_adds_no_second_entry() {
    let e = Env::new();
    assert_eq!(e.run(&["db", "create", "shop"]).0, 0);
    std::fs::rename(e.data().join("main.wmv"), e.data().join("main.tfmd")).unwrap();
    assert_eq!(e.run(&["db", "migrate", "main"]).0, 0);
    let rec = e.data().join("main.rename-pending");
    let id = std::fs::read_to_string(&rec).unwrap();
    assert_eq!(e.run(&["user", "list"]).0, 0);
    assert_eq!(rename_entries_for(&e, "main"), 1);
    // the crash: the record is still there
    std::fs::write(&rec, &id).unwrap();
    let (c, _, err) = e.run(&["user", "list"]);
    assert_eq!(c, 0, "{}", err);
    assert_eq!(rename_entries_for(&e, "main"), 1, "{:?}", renamed_entries(&e));
    assert!(!rec.exists(), "the stale record is removed");
    all_chains_verify(&e);
}

/// `n` characters in a row of `secret` (or more) in `text`: part of a key leaked.
fn holds_a_run_of(text: &str, secret: &str, n: usize) -> bool {
    let t = text.to_ascii_uppercase();
    let s: Vec<char> = secret.to_ascii_uppercase().chars().filter(|c| *c != '-').collect();
    s.windows(n).any(|w| t.contains(&w.iter().collect::<String>()))
}

fn mode_of(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

/// The 25 typed characters of a paper line.
fn typed25(code: &str) -> String {
    code[7..].replace('-', "")
}

/// The paper line with the character at `pos` (0-24 of the 25) replaced by another one of the alphabet.
fn with_substituted(code: &str, pos: usize) -> String {
    let mut t = typed25(code).into_bytes();
    t[pos] = if t[pos] == b'7' { b'8' } else { b'7' };
    let t = String::from_utf8(t).unwrap();
    format!("WMV-K2-{}", t.as_bytes().chunks(5).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-"))
}

#[test]
fn the_print_needs_a_terminal_and_a_key_is_not_data() {
    let e = Env::new();
    let (c, out, err) = e.run(&["backup", "kit"]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains("terminal") && err.contains("--out"), "{}", err);
    assert!(!out.contains("WMV-K2-") && !err.contains("WMV-K2-"));
    // --format json with the print is a usage error, even where standard output is a pipe
    let (c, out, err) = e.run(&["backup", "kit", "--format", "json"]);
    assert_eq!(c, 2, "{}{}", out, err);
    assert!(!out.contains("WMV-K2-"));
    // nothing was made, and nothing was recorded as made
    assert_eq!(std::fs::read_dir(&e.root).unwrap().count(), 2, "master.key and data only");
    assert!(!e.audit().iter().any(|(c, _)| c == "backup.kit_made"));
}

#[test]
fn the_kit_file_is_made_exclusively_with_the_one_line_key_and_the_master_key_is_in_no_form_in_it() {
    let e = Env::new();
    let (c, a) = e.json_in(&["backup", "kit", "--out", "kit.txt"], "");
    assert_eq!(c, 0, "{:?}", a);
    assert_eq!(a.str("state"), Some("written"));
    assert_eq!(a.str("out"), Some("kit.txt"));
    assert_eq!(a.str("kit_id"), Some(e.kit_id().as_str()));
    assert_eq!(a.num("kit_no"), Some(1));
    assert_eq!(a.str("master_id").unwrap(), db::recovery::id_of(&e.master()));
    assert!(a.str("made_at").unwrap().ends_with('Z'));
    assert!(!a.to_text().contains("WMV-K2-"), "the answer holds no key");
    let path = e.root.join("kit.txt");
    assert_eq!(mode_of(&path), 0o600);
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("WMV-K2-")).collect();
    assert_eq!(lines, vec![e.code().as_str()], "one line, and it is the secret's");
    assert_eq!(lines[0].len(), 36, "the paper line is 36 characters");
    let groups: Vec<&str> = lines[0][7..].split('-').collect();
    assert_eq!(groups.len(), 5);
    assert!(groups.iter().all(|g| g.len() == 5 && g.bytes().all(|b| AL.contains(&b))), "5 groups of 5 in the alphabet: {}", lines[0]);
    for want in ["WebMV recovery key", "Kit id: ", "kit 1", "new machine", "same machine", "everything", "stolen", "Server: ", "WebMV version: ", "Made: "] {
        assert!(text.contains(want), "{} in {}", want, text);
    }
    assert!(text.contains(&format!("Kit id: {}  kit 1", e.kit_id())), "{}", text);
    assert!(!text.contains("tighter alternative"), "the first-time warning is the print's, not the file's");
    assert!(!text.contains("cannot yet"), "the K1 line about rotation is gone");
    assert!(!text.contains("numbered block"), "no numbered block");
    assert!(text.is_ascii() && !text.contains('\r'), "ASCII, LF only");
    for l in text.lines() {
        assert!(l.len() <= 100, "a line of {} columns: {}", l.len(), l);
    }
    // the master key is in no form in the kit: hex text, raw bytes, base64 and the 52-character form of the old key
    let master = e.master();
    for form in [crypto::to_hex(master.as_bytes()), "ab".repeat(32), text::encode::base64url_encode(master.as_bytes()), text::encode::base64_encode(master.as_bytes())] {
        assert!(!text.contains(&form), "the master key is in the kit as {}", form);
    }
    assert!(!text.as_bytes().windows(32).any(|w| w == master.as_bytes()), "not raw either");
    // the audit says it, with the kit id and never the key or a group
    let audit = e.audit();
    let made: Vec<_> = audit.iter().filter(|(c, _)| c == "backup.kit_made").collect();
    assert_eq!(made.len(), 1);
    assert!(made[0].1.contains(&e.kit_id()) && made[0].1.contains("\"where\":\"file\""), "{}", made[0].1);
    let paper = e.code();
    for (_, t) in &audit {
        assert!(!holds_a_run_of(t, &paper[7..], 8) && !t.contains("WMV-K2"), "no part of the key in the audit: {}", t);
    }
    // the data directory holds no copy and no temporary file
    assert!(!e.data().join("kit.txt").exists());
}

#[test]
fn the_kit_file_is_refused_over_anything_inside_the_data_or_where_it_cannot_be_private() {
    let e = Env::new();
    std::fs::write(e.root.join("taken.txt"), "decoy").unwrap();
    std::os::unix::fs::symlink(e.root.join("decoy-target"), e.root.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(e.data(), e.root.join("into-data")).unwrap();
    std::fs::create_dir(e.root.join("open-dir")).unwrap();
    std::fs::set_permissions(e.root.join("open-dir"), std::fs::Permissions::from_mode(0o777)).unwrap();
    std::fs::create_dir(e.root.join("sticky-dir")).unwrap();
    std::fs::set_permissions(e.root.join("sticky-dir"), std::fs::Permissions::from_mode(0o1777)).unwrap();
    for (target, why) in [
        ("taken.txt", "an existing file"),
        ("link.txt", "a link, even one that points nowhere"),
        (&format!("{}/kit2.txt", e.data().display()), "inside the data directory"),
        (&format!("{}/backups/kit3.txt", e.data().display()), "inside the backups"),
        ("into-data/kit4.txt", "a link into the data directory (the parent is resolved)"),
        ("no-such-folder/kit5.txt", "a missing parent"),
        ("open-dir/kit6.txt", "a folder anyone can write in, with no sticky bit"),
    ] {
        let (c, out, err) = e.run(&["backup", "kit", "--out", target]);
        assert_eq!(c, 1, "{}: {}{}", why, out, err);
        assert!(!out.contains("WMV-K2-") && !err.contains("WMV-K2-"));
    }
    assert_eq!(std::fs::read_to_string(e.root.join("taken.txt")).unwrap(), "decoy");
    assert!(!e.root.join("decoy-target").exists(), "no link was followed");
    for f in ["kit2.txt", "kit3.txt", "kit4.txt"] {
        assert!(!e.data().join(f).exists() && !e.data().join("backups").join(f).exists(), "{}", f);
    }
    assert!(std::fs::read_dir(e.root.join("open-dir")).unwrap().next().is_none());
    // a sticky world-writable folder (a person's /tmp) is allowed
    assert_eq!(e.run(&["backup", "kit", "--out", "sticky-dir/ok.txt"]).0, 0);
    assert_eq!(mode_of(&e.root.join("sticky-dir/ok.txt")), 0o600);
    // none of the refusals was audited as a kit made (only the one that was written)
    assert_eq!(e.audit().iter().filter(|(c, _)| c == "backup.kit_made").count(), 1);
}

#[test]
fn every_backup_carries_the_lock_and_the_lock_file_is_0600_and_opens_to_the_master_key_with_the_secret() {
    let e = Env::new();
    let code = e.code();
    let kit_id = e.kit_id();
    // the MANIFEST's top-level `recovery` member: kit id, kit number, the 134-byte lock (base64url), covered by the MAC
    for dbn in ["main", "system"] {
        let stamp = std::fs::read_dir(e.data().join("backups").join(dbn)).unwrap().flatten().next().unwrap().file_name();
        let m = std::fs::read_to_string(e.data().join("backups").join(dbn).join(&stamp).join("MANIFEST")).unwrap();
        let j = text::json::parse(m.trim()).unwrap();
        let rec = j.get("recovery").unwrap_or_else(|| panic!("no recovery member in the manifest of {}", dbn));
        assert_eq!((rec.str("kit_id"), rec.num("kit_no")), (Some(kit_id.as_str()), Some(1)));
        let lock = text::encode::base64url_decode(rec.str("lock").unwrap()).unwrap();
        assert_eq!(lock.len(), 134, "the lock is 134 bytes");
        assert_eq!(&lock[..8], b"TFMD-RL1");
        // the MAC covers it: the manifest read back by the engine holds under the backup's own key
        let r = db::backup::manifest::parse(&m).unwrap();
        assert_eq!(r.manifest.recovery.as_ref().map(|x| x.lock.clone()), Some(lock.clone()));
        // opening it with the secret gives the master key
        let h = db::recovery::read_lock(&lock).unwrap();
        let k = db::recovery::derive(&db::recovery::decode(code.as_bytes()).unwrap(), &h.params).unwrap();
        assert_eq!(db::recovery::open_lock(&lock, &k).unwrap().as_bytes(), e.master().as_bytes());
    }
    // DATA/recovery.lock: 0600, 134 bytes, the same kit
    let f = e.data().join("recovery.lock");
    assert_eq!(mode_of(&f), 0o600);
    let lock = std::fs::read(&f).unwrap();
    assert_eq!(lock.len(), 134);
    assert_eq!(db::recovery::read_lock(&lock).unwrap().kit_id_text(), kit_id);
    assert!(!e.data().join("recovery.lock.new").exists());
    // `backup verify` proves "your kit opens this backup" without the paper: the audit counts the locks it opened
    let (c, out, err) = e.run(&["backup", "verify", "main"]);
    assert_eq!(c, 0, "{}{}", out, err);
    let audit = e.audit();
    let verified: Vec<_> = audit.iter().filter(|(c, _)| c == "backup.verified").collect();
    assert!(verified.iter().any(|(_, t)| !t.contains("\"kit_opens\":0") && t.contains("\"kit_opens\":") && t.contains("\"kit_not_opening\":0")), "{:?}", verified);
    // and so does the drill
    let (c, out, err) = e.run(&["backup", "drill", "main"]);
    assert_eq!(c, 0, "{}{}", out, err);
    let drilled: Vec<_> = e.audit().into_iter().filter(|(c, _)| c == "backup.drill_ok").collect();
    assert!(drilled.iter().any(|(_, t)| t.contains("the recovery kit opens this backup")), "{:?}", drilled);
}

#[test]
fn the_very_first_backups_carry_the_lock_and_restore_with_a_kit_made_afterwards_and_the_kit_text_has_its_lines() {
    let root = PathBuf::from(format!("/tmp/tfmd-kit-{}-first", std::process::id()));
    let _ = db::backup::make::remove_tree(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.join("master.key")).unwrap();
    f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let e = Env { root };
    // a fresh installation: no `backup now` first; the system database's backup and the first database's backup come before any kit
    assert_eq!(e.run(&["user", "add", "boss", "--admin", "--generate-password"]).0, 0);
    assert_eq!(e.run(&["backup", "now", "system"]).0, 0);
    assert_eq!(e.run(&["db", "create", "main"]).0, 0);
    let mut seen = 0;
    for dbn in ["system", "main"] {
        for stamp in std::fs::read_dir(e.data().join("backups").join(dbn)).unwrap().flatten() {
            let m = std::fs::read_to_string(stamp.path().join("MANIFEST")).unwrap();
            assert!(db::backup::manifest::parse(&m).unwrap().manifest.recovery.is_some(), "the first backup of {} carries the recovery member", dbn);
            seen += 1;
        }
    }
    assert!(seen >= 2);
    // the kit is made AFTERWARDS
    assert_eq!(e.run(&["backup", "kit", "--out", "kit.txt"]).0, 0);
    let text = std::fs::read_to_string(e.root.join("kit.txt")).unwrap();
    let code = e.code();
    let kit_id = e.kit_id();
    let (carry, data, kf) = new_machine(&e);
    let (c, out, err) = install_restore(&carry, &data, &kf, &format!("{}\n", code), &[]);
    assert_eq!(c, 0, "{}{}", out, err);
    assert!(data.join("recovery.lock").exists());
    // the kit text: each on its own line
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.contains(&format!("Kit id: {}  kit 1", kit_id).as_str()), "{}", text);
    let m = std::fs::read_to_string(std::fs::read_dir(e.data().join("backups/main")).unwrap().flatten().next().unwrap().path().join("MANIFEST")).unwrap();
    assert_eq!(db::backup::manifest::parse(&m).unwrap().manifest.recovery.unwrap().kit_id, kit_id, "the kit id is the manifest's");
    for want in ["1. A new machine", "2. The same machine, its master key lost", "3. An old backup"] {
        assert!(lines.iter().any(|l| l.trim_start().starts_with(want)), "{} in {}", want, text);
    }
    assert!(text.contains("opens the master key"), "{}", text);
    assert!(!text.contains("cannot yet change the master key") && !text.contains("cannot yet"), "{}", text);
}

/// Every MANIFEST under a backups folder carries the `recovery` member.
fn every_manifest_carries_recovery(backups: &Path) -> usize {
    let mut n = 0;
    for d in std::fs::read_dir(backups).unwrap().flatten().filter(|d| d.path().is_dir()) {
        for s in std::fs::read_dir(d.path()).unwrap().flatten() {
            let m = s.path().join("MANIFEST");
            if let Ok(t) = std::fs::read_to_string(&m) {
                assert!(db::backup::manifest::parse(&t).unwrap().manifest.recovery.is_some(), "no recovery member in {}", m.display());
                n += 1;
            }
        }
    }
    n
}

#[test]
fn every_path_that_makes_a_backup_carries_the_lock_a_system_swap_and_an_as_copy_included_and_restore_works_from_them() {
    let e = Env::new();
    let (c, out, err) = e.run(&["backup", "now", "system"]);
    assert_eq!(c, 0, "{}{}", out, err);
    // a copy `--as`, whose first backup is made at once
    let (c, out, err) = e.run(&["backup", "restore", "main", "--latest", "--as", "cp"]);
    assert_eq!(c, 0, "{}{}", out, err);
    // the system database swapped: the base backup made at once after the swap
    let (_, p) = e.json_in(&["backup", "restore", "system", "--latest"], "");
    let id = p.str("restore_id").unwrap().to_string();
    let Some((c, out)) = e.at_terminal(&["backup", "swap", "system", &id], "swap\n") else { return };
    assert_eq!(c, 0, "{}", out);
    assert_eq!(e.run(&["backup", "now", "--all"]).0, 0);
    assert_eq!(e.run(&["backup", "drill", "main"]).0, 0);
    assert!(every_manifest_carries_recovery(&e.data().join("backups")) >= 6);
    // the kit is made afterwards, and the carried backups restore with it
    assert_eq!(e.run(&["backup", "kit", "--out", "kit.txt"]).0, 0);
    let (carry, data, kf) = new_machine(&e);
    let (c, out, err) = install_restore(&carry, &data, &kf, &format!("{}\n", e.code()), &[]);
    assert_eq!(c, 0, "{}{}", out, err);
}

#[test]
fn the_audit_entries_of_the_kit_carry_their_members() {
    let e = Env::new();
    let code = e.code();
    let (kit_id, master_id) = (e.kit_id(), db::recovery::id_of(&e.master()));
    assert_eq!(e.run(&["backup", "kit", "--out", "k1.txt"]).0, 0);
    assert_eq!(e.run_in(&["backup", "kit", "--out", "k2.txt", "--passphrase"], &format!("{}\n", "a long enough phrase for it")).0, 0);
    assert_eq!(e.run_in(&["backup", "kit", "--verify", "--mark-kept"], &format!("{}\n", code)).0, 0);
    let other = db::recovery::Secret::generate().paper().line().to_string();
    assert_eq!(e.run_in(&["backup", "kit", "--verify"], &format!("{}\n", other)).0, 1);
    assert_eq!(e.run_in(&["backup", "kit", "--verify", "--kit-file", "k2.txt"], "wrong wrong wrong wrong\n").0, 1);
    let params = |code: &str| -> Vec<Json> {
        e.audit()
            .into_iter()
            .filter(|(c, _)| c == code)
            .map(|(_, t)| text::json::parse(&t).unwrap().get("params").cloned().unwrap())
            .collect()
    };
    let made = params("backup.kit_made");
    assert_eq!(made.len(), 2);
    for (m, (wh, sealed)) in made.iter().zip([("file", false), ("file", true)]) {
        assert_eq!((m.str("kit_id"), m.num("kit_no"), m.str("master_id"), m.str("where"), m.boolean("sealed")), (Some(kit_id.as_str()), Some(1), Some(master_id.as_str()), Some(wh), Some(sealed)), "{}", m.to_text());
    }
    let kept = params("backup.kit_kept");
    assert_eq!((kept[0].str("kit_id"), kept[0].str("master_id")), (Some(kit_id.as_str()), Some(master_id.as_str())));
    let ver = params("backup.kit_verified");
    assert_eq!(ver.len(), 3, "{:?}", ver);
    assert_eq!((ver[0].str("kit_id"), ver[0].boolean("ok"), ver[0].str("source")), (Some(kit_id.as_str()), Some(true), Some("paper")));
    assert_eq!((ver[1].boolean("ok"), ver[1].str("reason"), ver[1].str("source")), (Some(false), Some("other_key"), Some("paper")));
    assert_eq!((ver[2].boolean("ok"), ver[2].str("reason"), ver[2].str("source")), (Some(false), Some("passphrase"), Some("sealed_file")));
    // the print: where is `terminal`
    if let Some((c, _)) = e.at_terminal(&["backup", "kit"], "\n") {
        assert_eq!(c, 0);
        assert!(params("backup.kit_made").iter().any(|m| m.str("where") == Some("terminal") && m.boolean("sealed") == Some(false)));
    }
}

#[test]
fn verify_says_yes_to_the_secret_in_any_way_it_is_typed_and_no_to_the_rest() {
    let e = Env::new();
    let code = e.code();
    let kit_id = e.kit_id();
    let (c, v) = e.json_in(&["backup", "kit", "--verify"], &format!("{}\n", code));
    assert_eq!(c, 0, "{:?}", v);
    assert_eq!((v.boolean("ok"), v.boolean("marked")), (Some(true), Some(false)));
    assert_eq!(v.str("kit_id"), Some(kit_id.as_str()));
    assert_eq!(v.str("installation_kit_id"), Some(kit_id.as_str()));
    assert_eq!(v.get("reason"), Some(&Json::Null));
    assert_eq!(v.get("group"), Some(&Json::Null));
    assert_eq!(v.get("kept_at"), Some(&Json::Null));
    // lower case, spaces, no prefix, no separators, white space around
    for typed in [code.to_ascii_lowercase(), code.replace('-', " "), code[7..].to_string(), code.replace('-', ""), typed25(&code)] {
        assert_eq!(e.run_in(&["backup", "kit", "--verify"], &format!("  {}\n", typed)).0, 0, "{}", typed.len());
    }
    // a paper printed before the rename starts `TFMD-K2-` (typed `TFMDK2`): still accepted
    let old_paper = code.replacen("WMV-K2-", "TFMD-K2-", 1);
    for typed in [old_paper.clone(), old_paper.replace('-', ""), old_paper.to_ascii_lowercase()] {
        assert_eq!(e.run_in(&["backup", "kit", "--verify"], &format!("{}\n", typed)).0, 0, "an old-prefixed paper: {}", typed.len());
    }
    // I L O read as 1 1 0 (an `8` is not touched): swap a character of the secret for its look-alike when it has one
    let look = code.replace('0', "O").replace('1', "l");
    assert_eq!(e.run_in(&["backup", "kit", "--verify"], &format!("{}\n", look)).0, 0, "I, L and O read as 1, 1 and 0");
    // a plain verify does not make the kit kept
    assert_eq!(e.kit_entries(), vec!["kit"]);
    // a wrong character in group 3 is named by its number, and nothing typed comes back
    let typed = with_substituted(&code, 12);
    let (c, out, err) = e.run_in(&["backup", "kit", "--verify"], &format!("{}\n", typed));
    assert_eq!(c, 1);
    assert!(err.contains("group 3 of 5") && err.contains("recovery key"), "{}", err);
    assert!(!holds_a_run_of(&format!("{}{}", out, err), &typed25(&typed), 5) && !out.contains("WMV-K2-") && !err.contains("WMV-K2-"));
    let (c, v) = e.json_in(&["backup", "kit", "--verify"], &format!("{}\n", typed));
    assert_eq!((c, v.str("reason"), v.num("group"), v.boolean("ok"), v.get("kit_id")), (1, Some("group"), Some(3), Some(false), Some(&Json::Null)));
    // every position of the 25: one wrong character is named at its group
    for pos in [0usize, 4, 5, 9, 10, 14, 15, 19, 20, 22, 23, 24] {
        let (c, v) = e.json_in(&["backup", "kit", "--verify"], &format!("{}\n", with_substituted(&code, pos)));
        assert_eq!((c, v.str("reason"), v.num("group")), (1, Some("group"), Some(pos as u64 / 5 + 1)), "position {}", pos);
    }
    // two characters swapped, or two mistakes: `checksum`, no group named
    let t = typed25(&code);
    let tb = t.as_bytes();
    let i = (0..24).find(|i| tb[*i] != tb[*i + 1]).unwrap();
    let mut sw = tb.to_vec();
    sw.swap(i, i + 1);
    let (c, v) = e.json_in(&["backup", "kit", "--verify"], &format!("{}\n", String::from_utf8(sw).unwrap()));
    assert_eq!((c, v.str("reason"), v.get("group")), (1, Some("checksum"), Some(&Json::Null)));
    // not a key at all, an empty input, a line over 256 bytes, a pasted whole kit, the wrong length, a U
    for (input, why) in [
        ("hello\n".to_string(), "words"),
        (String::new(), "nothing"),
        (format!("{}\n", "A".repeat(300)), "too long"),
        (format!("WebMV recovery key\n{}\n", code), "a pasted kit"),
        (format!("{}\n", &typed25(&code)[..24]), "24 characters"),
        (format!("{}A\n", typed25(&code)), "26 characters"),
        (format!("{}\n", code.replacen("WMV-K2-", "WMV-K1-", 1)), "a K1 prefix"),
        (format!("{}\n", typed25(&code).replacen(&typed25(&code)[..1], "U", 1)), "a U"),
    ] {
        let (c, v) = e.json_in(&["backup", "kit", "--verify"], &input);
        assert_eq!((c, v.str("reason"), v.boolean("ok")), (1, Some("form"), Some(false)), "{}", why);
    }
    // another installation's paper, well formed: `other_key`, naming THIS installation's kit id only (a stranger's cannot be computed)
    let other = db::recovery::Secret::generate();
    let other_paper = other.paper().line().to_string();
    let (c, out, err) = e.run_in(&["backup", "kit", "--verify"], &format!("{}\n", other_paper));
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains(&kit_id), "{}", err);
    assert!(!holds_a_run_of(&format!("{}{}", out, err), &typed25(&other_paper), 5), "nothing typed comes back");
    let (_, v) = e.json_in(&["backup", "kit", "--verify"], &format!("{}\n", other_paper));
    assert_eq!((v.str("reason"), v.get("kit_id"), v.str("installation_kit_id")), (Some("other_key"), Some(&Json::Null), Some(kit_id.as_str())));
    // the audit: the right key and the wrong key left a trace; a malformed line left none
    let verified: Vec<_> = e.audit().into_iter().filter(|(c, _)| c == "backup.kit_verified").collect();
    assert_eq!(verified.iter().filter(|(_, t)| t.contains("\"ok\":false")).count(), 2, "the other paper, twice");
    assert!(verified.iter().all(|(_, t)| !t.contains("\"reason\":\"form\"") && !t.contains("\"reason\":\"group\"") && !t.contains("\"reason\":\"checksum\"")), "{:?}", verified);
}

#[test]
fn mark_kept_needs_verify_and_the_right_key_and_ends_the_kit_entry() {
    let e = Env::new();
    let code = e.code();
    // the entry stands from the first status, and says no kit was made
    let h = e.health();
    let kit = h.iter().find(|x| x.str("code") == Some("kit")).expect("a `kit` entry");
    assert!(kit.str("detail").unwrap().contains("no recovery key"), "{:?}", kit);
    assert!(kit.str("remedy").unwrap().contains("wmv backup kit"));
    // nothing else holds `kit` in its code or its detail, and the words of the kit entry are not those of other entries
    for x in &h {
        if x.str("code") != Some("kit") {
            assert!(!format!("{} {}", x.str("code").unwrap(), x.str("detail").unwrap()).contains("kit"), "{:?}", x);
        } else {
            let d = x.str("detail").unwrap().to_ascii_lowercase();
            assert!(["fail", "open", "drill", "paus", "quiet", "restor"].iter().all(|w| !d.contains(w)), "{}", d);
        }
    }
    let (c, out, err) = e.run(&["backup", "kit", "--mark-kept"]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains("--verify"));
    assert_eq!(e.run(&["backup", "kit", "--out", "kit.txt"]).0, 0);
    let h = e.health();
    assert!(h.iter().find(|x| x.str("code") == Some("kit")).unwrap().str("detail").unwrap().contains("made on"), "after the file: made, not proven");
    // a wrong key marks nothing
    let other = db::recovery::Secret::generate().paper().line().to_string();
    let (c, v) = e.json_in(&["backup", "kit", "--verify", "--mark-kept"], &format!("{}\n", other));
    assert_eq!((c, v.boolean("marked"), v.get("kept_at")), (1, Some(false), Some(&Json::Null)));
    assert_eq!(e.kit_entries(), vec!["kit"]);
    // the right key does, and a second making never resets it
    let (c, v) = e.json_in(&["backup", "kit", "--verify", "--mark-kept"], &format!("{}\n", code));
    assert_eq!((c, v.boolean("ok"), v.boolean("marked")), (0, Some(true), Some(true)));
    assert!(v.str("kept_at").unwrap().ends_with('Z'));
    assert!(e.kit_entries().is_empty(), "no `kit` and no `kit_yearly`: {:?}", e.health());
    assert_eq!(e.run(&["backup", "kit", "--out", "kit2.txt"]).0, 0);
    assert!(e.kit_entries().is_empty(), "a later kit made does not undo `kept`");
    let codes: Vec<String> = e.audit().into_iter().map(|(c, _)| c).collect();
    assert!(codes.iter().any(|c| c == "backup.kit_kept") && codes.iter().any(|c| c == "backup.kit_made"));
    // the status in text carries the entry as `code: detail - remedy` while it stands
    let e2 = Env::new();
    let (_, out, _) = e2.run(&["backup", "status"]);
    assert!(out.lines().any(|l| l.starts_with("kit: ") && l.contains(" - ")), "{}", out);
}

#[test]
fn a_key_is_never_an_option_or_an_argument_and_never_echoed() {
    let e = Env::new();
    let secret = "SECRETVALUE12345";
    for args in [
        vec!["backup", "kit", "--verify", "--recovery-key", secret],
        vec!["backup", "kit", "--verify", "--recovery-key=SECRETVALUE12345"],
        vec!["backup", "kit", "--verify", "--key", secret],
        vec!["backup", "kit", "--verify", "--code=SECRETVALUE12345"],
        vec!["key", "restore", "--recovery-key-stdin", "--recovery-key=SECRETVALUE12345"],
        vec!["install", "--restore", "/nonexistent", "--recovery-key=SECRETVALUE12345"],
    ] {
        let (c, out, err) = e.run(&args);
        assert_eq!(c, 2, "{:?}: {}{}", args, out, err);
        assert!(!out.contains(secret) && !err.contains(secret), "{:?} echoed its value: {}{}", args, out, err);
        assert!(err.contains("shell"), "{}", err);
    }
    // a word that looks like a key as an argument is not echoed either
    let (c, out, err) = e.run(&["backup", "kit", "--verify", "WMV-K2-SECRETVALUE12345"]);
    assert_eq!(c, 2);
    assert!(!out.contains("SECRETVALUE") && !err.contains("SECRETVALUE") && err.contains("exposed"), "{}{}", out, err);
    // stage 6 built the passphrase (names table A1): `--passphrase` is an option now, read from standard input only; with
    // nothing on standard input it is refused (exit 1) and nothing is made
    let (c, _, _) = e.run(&["backup", "kit", "--passphrase", "--out", "kitp.txt"]);
    assert_eq!(c, 1);
    assert!(!e.root.join("kitp.txt").exists());
    // `--verify` with `--out`, `key` alone, another key verb
    assert_eq!(e.run_in(&["backup", "kit", "--verify", "--out", "x.txt"], &e.code()).0, 2);
    assert_eq!(e.run(&["key"]).0, 2);
    // rotation is built (names table section 3a A1): `key rotate` with no word on standard input is a refusal (exit 1), an unknown
    // option or verb is still a usage error (exit 2)
    assert_eq!(e.run(&["key", "rotate"]).0, 1);
    assert_eq!(e.run(&["key", "rotate", "--nonsense"]).0, 2);
    assert_eq!(e.run(&["key", "frobnicate"]).0, 2);
    // the usage names the kit line and the key noun, and holds no example key
    let (_, out, _) = e.run(&["backup", "--help"]);
    assert!(out.contains("backup kit") && !out.contains("WMV-K2-"), "{}", out);
    let (_, out, _) = Command::new(BIN).output().map(|o| (0, String::from_utf8_lossy(&o.stdout).into_owned(), ())).unwrap();
    assert!(out.contains("key ") && !out.contains("WMV-K2-"), "{}", out);
}

#[test]
fn a_command_holding_a_key_is_hardened_while_it_waits_for_it() {
    let e = Env::new();
    let code = e.code();
    let mut ch = e.cmd(&["backup", "kit", "--verify"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let limits = format!("/proc/{}/limits", ch.id());
    let mut core_off = false;
    for _ in 0..100 {
        if let Ok(t) = std::fs::read_to_string(&limits) {
            if let Some(l) = t.lines().find(|l| l.starts_with("Max core file size")) {
                core_off = l.split_whitespace().rev().take(3).collect::<Vec<_>>()[1..] == ["0", "0"];
                if core_off {
                    break;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", ch.id())).unwrap_or_default();
    ch.stdin.take().unwrap().write_all(format!("{}\n", code).as_bytes()).unwrap();
    let o = ch.wait_with_output().unwrap();
    assert!(core_off, "the core file size limit is 0 in a command that holds a key");
    assert!(!String::from_utf8_lossy(&cmdline).contains("WMV-K2"));
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn the_terminal_print_and_the_visible_group_by_group_entry_on_the_alternate_screen() {
    let e = Env::new();
    let Some((c, out)) = e.at_terminal(&["backup", "kit"], "\n") else { return };
    assert_eq!(c, 0, "{}", out);
    assert!(out.contains("tighter alternative is no kit"), "the owner's sentence first: {}", out);
    assert!(out.contains("opens the master key"), "the sentence says the key opens the master key: {}", out);
    assert!(out.contains("sudo's I/O log"), "{}", out);
    let code = e.code();
    assert!(out.contains(&code), "the key on one line");
    assert!(out.contains("\u{1b}[?1049h") && out.contains("\u{1b}[?1049l"), "on the alternate screen");
    assert!(out.contains("scrollback"));
    let made: Vec<_> = e.audit().into_iter().filter(|(c, _)| c == "backup.kit_made").collect();
    assert!(made.len() == 1 && made[0].1.contains("\"where\":\"terminal\""), "{:?}", made);
    // typed back group by group: VISIBLE as it is typed, on the alternate screen, a wrong group is named when group 5 is in and only that
    // one is asked again, and only then does it prove the paper
    let groups: Vec<&str> = code[7..].split('-').collect();
    let mut bad3 = groups[2].to_string();
    bad3.replace_range(0..1, if &bad3[0..1] == "7" { "8" } else { "7" });
    let mut typed = String::new();
    for (i, g) in groups.iter().enumerate() {
        if i == 1 {
            typed.push_str("ab\n"); // not five characters: asked again at once
        }
        typed.push_str(&format!("{}\n", if i == 2 { bad3.clone() } else { g.to_ascii_lowercase() }));
    }
    typed.push_str(&format!("{}\n", groups[2].to_ascii_lowercase()));
    let (c, out) = e.at_terminal(&["backup", "kit", "--verify", "--mark-kept"], &typed).unwrap();
    assert_eq!(c, 0, "{}", out);
    assert!(out.contains("Group 1 of 5:") && out.contains("Group 5 of 5:"), "one prompt per group: {}", out);
    assert!(out.contains("group 2 is 5 characters"), "a group of the wrong form is asked again at once: {}", out);
    assert!(out.contains("group 3 of 5 does not check") && out.contains("yes"), "{}", out);
    assert_eq!(out.matches("Group 3 of 5:").count(), 2, "only group 3 is asked again: {}", out);
    assert_eq!(out.matches("Group 1 of 5:").count(), 1, "{}", out);
    // visible: the characters typed are on the screen (the terminal echoes them)
    let low = out.to_ascii_lowercase();
    for g in [groups[0], groups[3], groups[4]] {
        assert!(low.contains(&g.to_ascii_lowercase()), "the typed group {} is echoed: {}", g, out);
    }
    // the screen is entered and cleared and left, the clear after the last echo
    let enter = out.find("\u{1b}[?1049h").expect("the alternate screen is entered");
    let leave = out.rfind("\u{1b}[?1049l").expect("and left");
    assert!(enter < leave, "{}", out);
    let last_typed = low.rfind(&groups[4].to_ascii_lowercase()).unwrap();
    assert!(["\u{1b}[2J", "\u{1b}[3J", "\u{1b}[J", "\u{1b}c"].iter().any(|c| out[last_typed..].contains(c)), "the screen is cleared after the entry: {}", out);
    assert!(e.kit_entries().is_empty());
}

#[test]
fn an_interrupt_at_the_entry_clears_the_screen_and_keeps_nothing() {
    let e = Env::new();
    let code = e.code();
    let groups: Vec<&str> = code[7..].split('-').collect();
    // two groups typed, then Ctrl-C at the third prompt
    let input = format!("{}\n{}\n\u{3}", groups[0], groups[1]);
    let Some((c, out)) = e.at_terminal(&["backup", "kit", "--verify", "--mark-kept"], &input) else { return };
    assert_ne!(c, 0, "an aborted entry is not a success: {}", out);
    let enter = out.rfind("\u{1b}[?1049h").expect("entered");
    let after = &out[enter..];
    assert!(after.contains("\u{1b}[2J") && after.contains("\u{1b}[?1049l"), "the screen is cleared and left on abort: {:?}", after);
    // nothing was kept: no kit marked kept, no audit entry for it
    assert_eq!(e.kit_entries(), vec!["kit"]);
    assert!(!e.audit().iter().any(|(c, _)| c == "backup.kit_kept"));
}

#[test]
fn health_stands_while_backups_are_open_only_once_a_sealed_backup_is_held() {
    let e = Env::new();
    assert_eq!(e.kit_entries(), vec!["kit"]);
    // open backups with no sealed one retained: the kit protects nothing those backups do not already give
    db::backup::make::remove_tree(&e.data().join("backups")).unwrap();
    {
        let sys = e.system();
        sys.set_backup_security_open_at_terminal("test", "local").unwrap();
    }
    assert_eq!(e.run(&["backup", "now", "--all"]).0, 0);
    assert!(e.kit_entries().is_empty(), "{:?}", e.health());
    // sealed again: the next backups are sealed and the entry returns
    {
        let sys = e.system();
        sys.set_backup_security_sealed("test", "local").unwrap();
    }
    // SPEC CHANGE (names table 6a): going from open backups back to sealed puts the kit level at `stick` (no standing entry), so the
    // administrator who wants the stage-5 entry raises the level to `paper` again
    assert_eq!(e.run(&["settings", "set", "backup_kit_proof", "paper"]).0, 0);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(e.run(&["backup", "now", "--all"]).0, 0);
    assert_eq!(e.kit_entries(), vec!["kit"]);
}

// ---- install --restore and key restore -------------------------------------------------------------------------------------------------

/// A new machine: a data directory and key file path that do not exist yet, and the carried backups of `e`.
fn new_machine(e: &Env) -> (PathBuf, PathBuf, PathBuf) {
    let carry = e.root.join("carry");
    let _ = db::backup::make::remove_tree(&carry);
    copy_tree(&e.data().join("backups"), &carry);
    let m = e.root.join("nm");
    std::fs::create_dir_all(&m).unwrap();
    (carry, m.join("data"), m.join("master.hex"))
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for en in std::fs::read_dir(from).unwrap().flatten() {
        let (f, t) = (en.path(), to.join(en.file_name()));
        if f.is_dir() {
            copy_tree(&f, &t);
        } else {
            std::fs::copy(&f, &t).unwrap();
        }
    }
}

fn install_restore(carry: &Path, data: &Path, kf: &Path, stdin: &str, extra: &[&str]) -> (i32, String, String) {
    let mut c = Command::new(BIN);
    c.args(["install", "--restore"]).arg(carry).args(["--recovery-key-stdin", "--data-dir"]).arg(data).arg("--key-file").arg(kf).args(extra);
    let mut ch = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = ch.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = ch.wait_with_output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// Changes the MANIFEST of a carried backup (the folder and file are made writable first); `f` gets the text.
fn change_manifest(backup_dir: &Path, f: &dyn Fn(String) -> String) {
    std::fs::set_permissions(backup_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let m = backup_dir.join("MANIFEST");
    std::fs::set_permissions(&m, std::fs::Permissions::from_mode(0o600)).unwrap();
    let t = std::fs::read_to_string(&m).unwrap();
    std::fs::write(&m, f(t)).unwrap();
}

#[test]
fn install_restore_brings_the_whole_installation_back_under_the_typed_key() {
    let e = Env::new();
    let code = e.code();
    let kit_id = e.kit_id();
    let (carry, data, kf) = new_machine(&e);
    // without the key flag: exit 1 naming the recovery key, and nothing at all is made
    let o = Command::new(BIN).args(["install", "--restore"]).arg(&carry).arg("--data-dir").arg(&data).arg("--key-file").arg(&kf).stdin(Stdio::null()).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("recovery key"));
    assert!(!kf.exists() && !data.exists());
    // a mistyped key, an empty input, another installation's paper: exit 1 and nothing made
    let typo = with_substituted(&code, 7);
    let other = db::recovery::Secret::generate().paper().line().to_string();
    for (input, why) in [(format!("{}\n", typo), "mistyped"), (String::new(), "empty"), (format!("{}\n", other), "another key")] {
        let (c, out, err) = install_restore(&carry, &data, &kf, &input, &[]);
        assert_eq!(c, 1, "{}: {}{}", why, out, err);
        if input.len() > 20 {
            assert!(!holds_a_run_of(&format!("{}{}", out, err), &typed25(&input), 5), "{}: nothing typed comes back", why);
        }
        assert!(!kf.exists() && std::fs::read_dir(&data).map(|d| d.count()).unwrap_or(0) == 0, "{}: nothing made", why);
    }
    // the other paper's refusal names THIS installation's kit id only
    let (_, _, err) = install_restore(&carry, &data, &kf, &format!("{}\n", other), &[]);
    assert!(err.contains(&kit_id), "{}", err);
    // a flipped byte of a lock and a missing `recovery` member refuse the whole restore, naming the database; nothing is made
    {
        let carry_b = e.root.join("carry-b");
        copy_tree(&carry, &carry_b);
        let main_dir = std::fs::read_dir(carry_b.join("main")).unwrap().flatten().next().unwrap().path();
        change_manifest(&main_dir, &|t| {
            let at = t.find("\"lock\":\"").unwrap() + 12;
            let mut b = t.into_bytes();
            b[at] = if b[at] == b'A' { b'B' } else { b'A' };
            String::from_utf8(b).unwrap()
        });
        let (c, out, err) = install_restore(&carry_b, &data, &kf, &format!("{}\n", code), &[]);
        assert_eq!(c, 1, "{}{}", out, err);
        assert!(err.contains("main"), "{}", err);
        assert!(!kf.exists() && std::fs::read_dir(&data).map(|d| d.count()).unwrap_or(0) == 0, "a flipped lock byte: nothing made");
        change_manifest(&main_dir, &|t| {
            // a manifest as an older build wrote it: no `recovery` member at all (the lock is put back, then taken out)
            let at = t.find(",\"recovery\":").map(|a| a).unwrap_or_else(|| t.find("\"recovery\":").unwrap());
            let end = t[at..].find('}').unwrap() + at + 1;
            format!("{}{}", &t[..at], &t[end..])
        });
        let (c, out, err) = install_restore(&carry_b, &data, &kf, &format!("{}\n", code), &[]);
        assert_eq!(c, 1, "{}{}", out, err);
        assert!(err.contains("main") && err.contains("no recovery lock"), "a backup with no recovery member is refused by name: {}", err);
        assert!(!kf.exists() && std::fs::read_dir(&data).map(|d| d.count()).unwrap_or(0) == 0, "a missing member: nothing made");
        let _ = db::backup::make::remove_tree(&carry_b);
    }
    // the right key
    let (c, out, err) = install_restore(&carry, &data, &kf, &format!("{}\n", code), &["--format", "json"]);
    assert_eq!(c, 0, "{}{}", out, err);
    let j = text::json::parse(out.trim()).unwrap();
    assert_eq!(j.str("state"), Some("restored"));
    assert_eq!(j.boolean("quiet"), Some(true));
    assert_eq!((j.str("kit_id"), j.num("kit_no")), (Some(kit_id.as_str()), Some(1)));
    assert_eq!(j.str("master_id"), Some(db::recovery::id_of(&e.master()).as_str()));
    let dbs = j.arr("databases").unwrap();
    assert_eq!(dbs[0].str("db"), Some("system"), "the system database first");
    assert!(dbs.iter().any(|d| d.str("db") == Some("main")));
    assert_eq!(mode_of(&kf), 0o600);
    assert_eq!(std::fs::read_to_string(&kf).unwrap().trim(), "ab".repeat(32), "the new master key is the old one");
    for f in ["system.wmv", "main.wmv", "main.key", "main.audit", "main.wal-archive", "recovery.lock"] {
        assert!(data.join(f).exists(), "{}", f);
        assert_eq!(mode_of(&data.join(f)), 0o600, "{}", f);
    }
    assert!(!data.join(".install-restore.partial").exists());
    // the new machine reads: the person is back, and the database is quiet
    let mut c = Command::new(BIN);
    c.args(["user", "list", "--data-dir"]).arg(&data).arg("--key-file").arg(&kf);
    let o = c.stdin(Stdio::null()).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("boss"), "{}", String::from_utf8_lossy(&o.stdout));
    let mut c = Command::new(BIN);
    c.args(["backup", "status", "--format", "json", "--data-dir"]).arg(&data).arg("--key-file").arg(&kf);
    let st = String::from_utf8_lossy(&c.stdin(Stdio::null()).output().unwrap().stdout).into_owned();
    assert!(st.contains("restored_quiet"), "{}", st);
    // the audit history comes with it: the backup's own audit copy, verifiable, with the restore's entry appended last
    let o = Command::new(BIN).args(["audit", "verify", "--db", "main", "--data-dir"]).arg(&data).arg("--key-file").arg(&kf).stdin(Stdio::null()).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    {
        let d = db::Database::open(&data.join("main"), &db::master::load(&kf).unwrap()).unwrap();
        let n = d.journals().audit.count();
        let rows = d.journals().audit.entries(0, n as usize).unwrap();
        assert!(n >= 2, "an entry from before the backup and the restore's: {}", n);
        let note = |e: &journal::audit::Entry| e.after.as_deref().and_then(auth::Note::parse).map(|n| n.code);
        assert_eq!(note(&rows.last().unwrap().1).as_deref(), Some("backup.restore_origin"));
        assert!(rows[..rows.len() - 1].iter().all(|(_, e)| note(e).as_deref() != Some("backup.restore_origin")), "everything before the last is the old history");
    }
    // the same paper still prints and proves the kit on the new machine (its record came back with the system database)
    let mut c = Command::new(BIN);
    c.args(["backup", "kit", "--verify", "--format", "json", "--data-dir"]).arg(&data).arg("--key-file").arg(&kf);
    let mut ch = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    ch.stdin.take().unwrap().write_all(format!("{}\n", code).as_bytes()).unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    // a second run is refused over the existing databases and key file, and changes nothing
    let (c, _, err) = install_restore(&carry, &data, &kf, &format!("{}\n", code), &[]);
    assert_eq!(c, 1, "{}", err);
    assert_eq!(std::fs::read_to_string(&kf).unwrap().trim(), "ab".repeat(32));
    // the installation audit names the entry, with the kit id
    let sys = auth::System::open(&data, &db::master::load(&kf).unwrap(), auth::Config { moderate_hash: false, ..auth::Config::default() }).unwrap();
    let n = sys.database().journals().audit.count();
    let rows = sys.database().journals().audit.entries(0, n as usize).unwrap();
    assert!(rows.iter().any(|(_, en)| en.after.as_deref().and_then(auth::Note::parse).is_some_and(|n| n.code == "backup.install_restored")));
    let all: String = rows.iter().filter_map(|(_, en)| en.after.as_deref()).map(|b| String::from_utf8_lossy(b).into_owned()).collect();
    assert!(all.contains(&kit_id) && !all.contains("WMV-K2"), "the kit id, never the key");
    // a rehearsal never reads a key, and --restore alone is a usage error
    assert_eq!(Command::new(BIN).args(["install", "--restore"]).arg(&carry).args(["--root", "/tmp", "--recovery-key-stdin"]).stdin(Stdio::null()).output().unwrap().status.code(), Some(2));
    assert_eq!(Command::new(BIN).args(["install", "--restore"]).arg(&carry).arg("--recovery-key-stdin").stdin(Stdio::null()).output().unwrap().status.code(), Some(2));
}

#[test]
fn install_restore_ignores_failed_and_partial_folders_and_refuses_a_whole_restore_for_another_installations_backup() {
    let e = Env::new();
    let code = e.code();
    let (carry, data, kf) = new_machine(&e);
    // FAILED- and .partial folders, and a stray file, are ignored
    let stamp = std::fs::read_dir(carry.join("main")).unwrap().flatten().next().unwrap().file_name().to_string_lossy().into_owned();
    copy_tree(&carry.join("main").join(&stamp), &carry.join("main").join("FAILED-20000101-000000"));
    std::fs::create_dir_all(carry.join("main").join("20000101-000001.partial")).unwrap();
    std::fs::write(carry.join("README.txt"), "not a database").unwrap();
    let (c, out, err) = install_restore(&carry, &data, &kf, &format!("{}\n", code), &[]);
    assert_eq!(c, 0, "{}{}", out, err);
    // a database whose backups were made under another installation's lock refuses the WHOLE restore, naming the database
    let f2 = e.root.join("nm2");
    std::fs::create_dir_all(&f2).unwrap();
    let key2 = crypto::SecretKey::generate();
    let (data2, kf2) = (f2.join("data"), f2.join("master.hex"));
    // another installation, made by the binary in its own processes (a database made and opened in this process may still hold its lock)
    let okf = f2.join("other.key");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&okf).unwrap();
    f.write_all(format!("{}\n", crypto::to_hex(key2.as_bytes())).as_bytes()).unwrap();
    drop(f);
    for args in [vec!["user", "add", "zed", "--admin", "--generate-password"], vec!["db", "create", "alien"], vec!["backup", "now", "--all"]] {
        let o = Command::new(BIN).args(&args).arg("--data-dir").arg(&data2).arg("--key-file").arg(&okf).stdin(Stdio::null()).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{:?}: {}", args, String::from_utf8_lossy(&o.stderr));
    }
    let carry2 = e.root.join("carry2");
    copy_tree(&e.data().join("backups"), &carry2);
    copy_tree(&data2.join("backups").join("alien"), &carry2.join("alien"));
    let (data3, kf3) = (f2.join("data3"), f2.join("master3.hex"));
    let (c, out, err) = install_restore(&carry2, &data3, &kf3, &format!("{}\n", code), &[]);
    assert_eq!(c, 1, "{}{}", out, err);
    assert!(err.contains("alien") && err.contains("does not open"), "{}", err);
    assert!(!kf3.exists() && std::fs::read_dir(&data3).map(|d| d.count()).unwrap_or(0) == 0);
    assert!(!kf2.exists());
}

#[test]
fn key_restore_opens_the_lock_proves_the_master_against_the_system_key_file_and_never_destroys_one_that_opens_it() {
    let e = Env::new();
    let code = e.code();
    let kit_id = e.kit_id();
    let kf = e.key();
    let master_id = db::recovery::id_of(&e.master());
    let flags = ["--recovery-key-stdin"];
    let run = |stdin: &str| {
        let mut a = vec!["key", "restore"];
        a.extend(flags);
        e.run_in(&a, stdin)
    };
    // the file is there and opens the system database: refused, untouched
    let before = std::fs::read(&kf).unwrap();
    let (c, _, err) = run(&format!("{}\n", code));
    assert_eq!(c, 1, "{}", err);
    assert_eq!(std::fs::read(&kf).unwrap(), before);
    // without the flag: exit 1 naming the recovery key; mistyped: exit 1
    assert_eq!(e.run(&["key", "restore"]).0, 1);
    assert!(e.run(&["key", "restore"]).2.contains("recovery key"));
    // the file is lost: the key is put back, 0600, and it is the old one
    std::fs::remove_file(&kf).unwrap();
    let typo = with_substituted(&code, 17);
    let (c, _, _) = run(&format!("{}\n", typo));
    assert_eq!(c, 1);
    assert!(!kf.exists(), "no file for a mistyped key");
    let other = db::recovery::Secret::generate().paper().line().to_string();
    let (c, out, err) = run(&format!("{}\n", other));
    assert_eq!(c, 1);
    assert!(err.contains(&kit_id), "names THIS installation's kit id: {}", err);
    assert!(!holds_a_run_of(&format!("{}{}", out, err), &typed25(&other), 5));
    assert!(!kf.exists());
    // the lock file is gone: the lock of the newest backup under DATA/backups opens, the same way
    let lock = std::fs::read(e.data().join("recovery.lock")).unwrap();
    std::fs::remove_file(e.data().join("recovery.lock")).unwrap();
    let (c, v) = e.json_in(&["key", "restore", "--recovery-key-stdin"], &format!("{}\n", code));
    assert_eq!(c, 0, "{:?}", v);
    assert_eq!((v.str("state"), v.str("kit_id"), v.num("kit_no"), v.str("master_id")), (Some("resealed"), Some(kit_id.as_str()), Some(1), Some(master_id.as_str())));
    assert!(!v.to_text().contains("WMV-K2"));
    assert_eq!(std::fs::read_to_string(&kf).unwrap().trim(), "ab".repeat(32));
    assert_eq!(mode_of(&kf), 0o600);
    std::fs::write(e.data().join("recovery.lock"), &lock).unwrap();
    // a key file that does NOT open the system database is replaced, and kept as F.replaced-STAMP (0600)
    std::fs::remove_file(&kf).unwrap();
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&kf).unwrap();
    f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let (c, v) = e.json_in(&["key", "restore", "--recovery-key-stdin"], &format!("{}\n", code));
    assert_eq!(c, 0, "{:?}", v);
    let kept = v.str("replaced").expect("the answer names the kept file").to_string();
    assert!(kept.contains(".replaced-"), "{}", kept);
    assert_eq!(std::fs::read_to_string(&kept).unwrap().trim(), "cd".repeat(32));
    assert_eq!(mode_of(Path::new(&kept)), 0o600);
    assert_eq!(std::fs::read_to_string(&kf).unwrap().trim(), "ab".repeat(32));
    // an empty data directory has nothing to prove the key against (and no lock to open)
    let empty = e.root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let mut c = Command::new(BIN);
    c.args(["key", "restore", "--recovery-key-stdin", "--data-dir"]).arg(&empty).arg("--key-file").arg(e.root.join("empty.hex"));
    let mut ch = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    ch.stdin.take().unwrap().write_all(format!("{}\n", code).as_bytes()).unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(!e.root.join("empty.hex").exists());
    // a lock that was changed does not open: refused, nothing written
    std::fs::remove_file(&kf).unwrap();
    let mut bent = lock.clone();
    bent[100] ^= 1;
    std::fs::write(e.data().join("recovery.lock"), &bent).unwrap();
    let (c, _, _) = run(&format!("{}\n", code));
    assert_eq!(c, 1);
    assert!(!kf.exists());
    // (the master key file is put back by hand so the audit can be read)
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&kf).unwrap();
    f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
    drop(f);
    // the audit holds the entry, the kit id and the file, never the key
    let audit = e.audit();
    let k = audit.iter().filter(|(c, _)| c == "backup.key_restored").count();
    assert!(k >= 1, "backup.key_restored in the audit");
    assert!(audit.iter().filter(|(c, _)| c == "backup.key_restored").all(|(_, t)| t.contains(&kit_id) && !t.contains("WMV-K2")));
}

// ---- the installed form of `key restore` (a scratch layout stands in for /etc; a script stands in for systemd-creds) -------------------

/// `key restore` on a machine whose install's own unit is there, with `cred` as the credential's state; returns (exit, answer, the folder).
fn installed_key_restore(e: &Env, cred: Option<&str>) -> (i32, String, PathBuf) {
    let root = e.root.join("fakeroot");
    let _ = db::backup::make::remove_tree(&root);
    std::fs::create_dir_all(root.join("etc/systemd/system")).unwrap();
    std::fs::create_dir_all(root.join("etc/credstore.encrypted")).unwrap();
    std::fs::write(root.join("etc/systemd/system/wmv.service"), "[Service]\n").unwrap();
    if let Some(c) = cred {
        std::fs::write(root.join("etc/credstore.encrypted/wmv.master"), c).unwrap();
    }
    let script = e.root.join("fake-creds.sh");
    std::fs::write(
        &script,
        "#!/bin/bash\ncmd=$1\nif [ \"$cmd\" = encrypt ]; then out=\"${@: -1}\"; { printf 'SEALED:'; cat; } > \"$out\"; exit 0; fi\nif [ \"$cmd\" = decrypt ]; then f=\"${@: -2:1}\"; [ \"$(head -c 7 \"$f\")\" = 'SEALED:' ] || exit 1; tail -c +8 \"$f\"; exit 0; fi\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let code = e.code();
    let mut ch = Command::new(BIN)
        .args(["key", "restore", "--recovery-key-stdin", "--format", "json", "--data-dir"])
        .arg(e.data())
        .env("WMV_INSTALL_ROOT", &root)
        .env("WMV_SYSTEMD_CREDS", &script)
        .env_remove("WMV_MASTER_KEY_FILE")
        .env_remove("CREDENTIALS_DIRECTORY")
        .current_dir(&e.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin.take().unwrap().write_all(format!("{}\n", code).as_bytes()).unwrap();
    let o = ch.wait_with_output().unwrap();
    (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), root)
}

/// No plain master key file anywhere in the scratch folder but the original `master.key` of the test's own installation.
fn no_plain_key_file(e: &Env) {
    let hex = "ab".repeat(32);
    fn walk(d: &Path, hex: &str, keep: &Path, bad: &mut Vec<PathBuf>) {
        for en in std::fs::read_dir(d).unwrap().flatten() {
            let p = en.path();
            if p.is_dir() {
                walk(&p, hex, keep, bad);
            } else if p != keep && std::fs::read_to_string(&p).map(|t| t.contains(hex) && !t.starts_with("SEALED:")).unwrap_or(false) {
                bad.push(p);
            }
        }
    }
    let mut bad = Vec::new();
    walk(&e.root, &hex, &e.key(), &mut bad);
    assert!(bad.is_empty(), "a plain master key file was written: {:?}", bad);
    assert!(!e.data().join("system.master").exists());
}

#[test]
fn key_restore_on_an_installed_machine_with_the_credential_missing_seals_it_and_writes_no_plain_key_file() {
    let e = Env::new();
    let (c, out, root) = installed_key_restore(&e, None);
    assert_eq!(c, 0, "{}", out);
    assert!(out.contains("\"state\":\"resealed\"") && !out.contains("WMV-K2"), "{}", out);
    let cred = root.join("etc/credstore.encrypted/wmv.master");
    assert!(out.contains(&cred.display().to_string()), "the answer names the credential: {}", out);
    assert_eq!(std::fs::read_to_string(&cred).unwrap(), format!("SEALED:{}\n", "ab".repeat(32)), "the seal path was taken");
    assert!(!root.join("etc/credstore.encrypted/wmv.master.new").exists());
    no_plain_key_file(&e);
}

#[test]
fn key_restore_on_an_installed_machine_with_an_unreadable_credential_keeps_it_and_writes_no_plain_key_file() {
    let e = Env::new();
    let (c, out, root) = installed_key_restore(&e, Some("not a sealed credential"));
    assert_eq!(c, 0, "{}", out);
    let kept: Vec<_> = std::fs::read_dir(root.join("etc/credstore.encrypted")).unwrap().flatten().map(|d| d.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".replaced-")).collect();
    assert_eq!(kept.len(), 1, "{:?}", kept);
    assert_eq!(std::fs::read_to_string(root.join("etc/credstore.encrypted").join(&kept[0])).unwrap(), "not a sealed credential");
    assert_eq!(std::fs::read_to_string(root.join("etc/credstore.encrypted/wmv.master")).unwrap(), format!("SEALED:{}\n", "ab".repeat(32)));
    no_plain_key_file(&e);
}

#[test]
fn key_restore_on_an_installed_machine_refuses_a_credential_that_works() {
    let e = Env::new();
    let (c, _, root) = installed_key_restore(&e, Some(&format!("SEALED:{}\n", "ab".repeat(32))));
    assert_eq!(c, 1);
    assert!(std::fs::read_dir(root.join("etc/credstore.encrypted")).unwrap().flatten().all(|d| !d.file_name().to_string_lossy().contains(".replaced-")));
    no_plain_key_file(&e);
}

#[test]
fn nothing_the_kit_commands_do_leaves_the_secret_in_the_data_the_backups_or_a_log() {
    let e = Env::new();
    let code = e.code();
    let secret = e.secret();
    let data23 = String::from_utf8(secret.data().to_vec()).unwrap();
    drop(secret);
    // a running server for the log
    let sock = e.root.join("s.sock");
    let log = std::fs::File::create(e.root.join("serve.log")).unwrap();
    let mut server = e.cmd(&["serve", "--socket", sock.to_str().unwrap()]).stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
    for _ in 0..100 {
        if sock.exists() && e.data().join("wmv.admin").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(e.run(&["backup", "kit", "--out", "kit.txt"]).0, 0);
    let (c, v) = e.json_in(&["backup", "kit", "--verify", "--mark-kept"], &format!("{}\n", code));
    assert_eq!((c, v.boolean("marked")), (0, Some(true)), "{:?}", v);
    assert!(e.run(&["backup", "now", "--all"]).0 == 0);
    assert!(e.kit_entries().is_empty());
    // with the server running the audit entries were made inside it
    let _ = server.kill();
    let _ = server.wait();
    let mut everything = String::new();
    fn walk(d: &Path, out: &mut String, skip: &Path) {
        for en in std::fs::read_dir(d).unwrap().flatten() {
            let p = en.path();
            if p == skip {
                continue;
            }
            if p.is_dir() {
                walk(&p, out, skip);
            } else if let Ok(b) = std::fs::read(&p) {
                out.push_str(&String::from_utf8_lossy(&b));
            }
        }
    }
    walk(&e.data(), &mut everything, &e.root.join("kit.txt"));
    everything.push_str(&std::fs::read_to_string(e.root.join("serve.log")).unwrap_or_default());
    assert!(!everything.contains("WMV-K2-"), "no printed key in the data, the backups or the server log");
    assert!(!everything.contains(&data23), "the 23 characters are in no file");
    assert!(!holds_a_run_of(&everything, &typed25(&code), 8), "no 8-character run of the key in the data, the backups or the server log");
    // the master key in its two plain forms: hex text and the raw bytes
    assert!(!everything.contains(&"ab".repeat(32)));
}
