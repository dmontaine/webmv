// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The keyspace rule (storage step S2, `cleanroom/shared/storage-step.md` 2 and 9): the fixed
//! keyspaces are ONE numbering, 1 to 39 (the settings and state stage, S5, left none mixed), for every database; each holds ONE kind of record; every
//! one is named in `store::ks`; and a keyspace is written only by the crate that owns it.  Four
//! checks, each of which FAILS on a planted mixed use:
//!
//! 1. the table is whole: numbers below 40 each at most once, names once, a kind and an owner for each;
//! 2. the shape of a key and value of each kind is refused by the keyspaces of every other kind
//!    (a record of one kind put into another keyspace is refused where it is written);
//! 3. the same through the one commit path of a real database;
//! 4. the source: no crate but its owner names a fixed keyspace, and no keyspace is a number
//!    written out.  The scan runs on the workspace and on a planted source that breaks both.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use store::ks::{self, Scope};

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A sample key and value of the kind each keyspace holds (None: it holds nothing yet).
fn sample(k: store::Keyspace) -> Option<(Vec<u8>, Vec<u8>)> {
    let be = |n: u32| n.to_be_bytes();
    let (key, value): (&[u8], &[u8]) = match k {
        ks::FILES => (b"ORDERS", br#"{"tfmd":"file/1","name":"ORDERS","keyspace":33}"#),
        ks::SEQUENCES => (b"id:33", &[0, 0, 0, 0, 0, 0, 0, 1]),
        ks::USERS => (b"ann", b"{}"),
        ks::SYS_SETTINGS => (b"settings", br#"{"tfmd":"settings/1","scope":"system","overrides":{"elevate_window_secs":600}}"#),
        ks::DB_SETTINGS => (b"settings", br#"{"tfmd":"settings/1","scope":"database","overrides":{"apps_enabled":true}}"#),
        ks::CATALOG_STATE => (b"state", br#"{"kind":"catalog-state/1","version":3}"#),
        ks::JOURNAL_STATE => (b"state", &[0, 0, 0, 0, 0, 0, 0, 7]),
        ks::SIGNIN_STATE => (b"ann", br#"{"kind":"signin-state/1","failures":2,"locked_until":0}"#),
        ks::ELEVATE_STATE => (b"ann", br#"{"kind":"elevate-state/1","failures":1,"locked_until":0}"#),
        ks::TOTP_STEPS => (b"signin/ann", br#"{"kind":"totp-step/1","step":5}"#),
        ks::SETTINGS_HOLDING => (b"main", br#"{"kind":"held/1","database":"main","rows":[]}"#),
        ks::TOKENS => (b"t1", b"{}"),
        ks::ACTION_CONFIRMATIONS => (b"a1", b"{}"),
        ks::IDEMPOTENCY => (b"idem/0a1b2c", br#"{"kind":"idempotency/1"}"#),
        ks::OPERATIONS => (b"ops/op1", br#"{"kind":"operation/1"}"#),
        ks::PROGRAMS => (b"v/00000001/src/greet", b"print 1"),
        ks::PROJECT_FILES => (b"v/00000001/file/query/q1", b"{}"),
        ks::DEPLOYMENT => (b"meta", b"{}"),
        ks::DEPLOY_VERSIONS => (b"v/00000001/meta", b"{}"),
        ks::DEPLOY_FROZEN => (b"v/00000001/frozen", b"{}"),
        ks::TRUST => (b"appr/greet", b"{}"),
        ks::JOBS => (b"job/nightly", b"{}"),
        ks::JOB_POLICIES => (b"policy/nightly", b"{}"),
        ks::JOB_RUNS => (b"run/nightly/000000000001", b"{}"),
        ks::LIST_HEADERS => (b"ann\0open", b"{}"),
        ks::LIST_CHUNKS => (b"ann\0open\0\0\0\0\0", b"ids"),
        ks::BULK_UNDO => (b"bulk/u1", b"sealed"),
        ks::BULK_UNDO_META => (b"bulkmeta/u1", b"{}"),
        ks::BULK_PLAN_ROWS => (b"bulkrows/r1", b"sealed"),
        ks::BULK_PLAN_ROWS_EXPIRY => (b"bulkrowsexp/r1", b"1"),
        ks::BULK_PLANS_USED => (b"bulkplan/p1", b"1"),
        ks::APP_AUDIENCES => (b"aud/shop", b"{}"),
        ks::APP_VIEWS => (b"tbl\x01layout\x01shop", b"{}"),
        ks::DB_ID => (b"db_id", b"0123456789abcdef0123456789abcdef"),
        ks::MOVE_RECORD => (b"move", br#"{"kind":"move/1","v1_names":[],"audit_last_v1":0,"files":[]}"#),
        ks::AI_PROVIDERS => (b"provider.local", b"{}"),
        ks::AI_STANDING => (b"standing.system", b"text"),
        ks::AI_USAGE => (b"usage.ann", b"{}"),
        ks::QUARANTINE => {
            let mut key = be(7).to_vec();
            key.extend_from_slice(b"zzz");
            return Some((key, br#"{"kind":"row","keyspace":7}"#.to_vec()));
        }
        _ => return None,
    };
    Some((key.to_vec(), value.to_vec()))
}

#[test]
fn the_table_of_fixed_keyspaces_is_whole() {
    let mut numbers = BTreeSet::new();
    let mut names = BTreeSet::new();
    for i in ks::ALL {
        assert!(i.ks >= 1 && i.ks < ks::FIRST_USER, "{} is not a fixed number", i.name);
        assert!(numbers.insert(i.ks), "keyspace {} is in the table twice", i.ks);
        assert!(names.insert(i.name), "the name {} is in the table twice", i.name);
        assert!(!i.kind.is_empty() && !i.owners.is_empty(), "{} has no kind or no owner", i.name);
        assert!(i.name.chars().all(|c| c.is_ascii_uppercase() || c == '_'), "{}", i.name);
    }
    assert_eq!(ks::FIRST_USER, 40, "the fixed keyspaces fill 1 to 39 and users' files start at 40");
    assert!(ks::ALL.windows(2).all(|w| w[0].ks < w[1].ks), "the table is in order of number");
    assert!(ks::ALL.len() <= 39);
    // The system database's own records.
    let system: Vec<&str> = ks::ALL.iter().filter(|i| i.scope == Scope::System).map(|i| i.name).collect();
    assert_eq!(
        system,
        vec!["USERS", "SYS_SETTINGS", "TOKENS", "ACTION_CONFIRMATIONS", "AI_PROVIDERS", "AI_STANDING", "AI_USAGE", "SIGNIN_STATE", "ELEVATE_STATE", "TOTP_STEPS", "SETTINGS_HOLDING", "IDEMPOTENCY", "OPERATIONS"]
    );
    // No keyspace holds more than one kind: the one that did (`SETTINGS`: settings AND the database's own state) is gone,
    // and the kinds it held each have a keyspace.
    assert!(ks::ALL.iter().all(|i| i.name != "SETTINGS"));
    for n in ["SYS_SETTINGS", "DB_SETTINGS", "CATALOG_STATE", "JOURNAL_STATE", "SIGNIN_STATE", "ELEVATE_STATE", "TOTP_STEPS", "SETTINGS_HOLDING"] {
        assert!(ks::ALL.iter().any(|i| i.name == n), "{} is a keyspace", n);
    }
    // An index keyspace and a file are above every fixed one.
    assert!(catalog::index_ks(ks::FIRST_USER, 1) > ks::FIRST_USER);
    assert!(ks::check_put(0, b"x", b"y").is_err(), "an unassigned number below the first user keyspace is refused");
    // idempotency answers and operations have a keyspace each (storage format 3); the approvals' keyspace takes neither
    assert!(ks::check_put(ks::ACTION_CONFIRMATIONS, b"idem/x", b"{}").is_err() && ks::check_put(ks::ACTION_CONFIRMATIONS, b"ops/x", b"{}").is_err());
    assert!(ks::check_put(ks::IDEMPOTENCY, b"ops/x", b"{}").is_err() && ks::check_put(ks::OPERATIONS, b"idem/x", b"{}").is_err());
    assert!(ks::check_put(ks::ACTION_CONFIRMATIONS, b"oauth/c/x", b"{}").is_ok(), "the OAuth records stay beside the approvals (QUESTIONS.md of the backup build)");
    assert!(ks::check_put(ks::FIRST_USER, b"any id", b"any record").is_ok(), "a file's records are not the table's business");
}

#[test]
fn a_record_of_one_kind_put_into_a_keyspace_of_another_is_refused() {
    // Every keyspace takes its own kind.
    for i in ks::ALL {
        if let Some((k, v)) = sample(i.ks) {
            assert!(ks::check_put(i.ks, &k, &v).is_ok(), "{} refuses its own sample", i.name);
        }
    }
    // The ones told apart by the SHAPE of a key (the system's own records of the same JSON shape are
    // told apart by the database that holds them): none takes another's record.
    let by_shape: Vec<u32> = ks::ALL
        .iter()
        .map(|i| i.ks)
        .filter(|k| ![ks::USERS, ks::TOKENS, ks::ACTION_CONFIRMATIONS, ks::SEQUENCES, ks::QUARANTINE, ks::MOVE_RECORD].contains(k))
        .collect();
    for a in &by_shape {
        let (k, v) = sample(*a).unwrap();
        for b in &by_shape {
            if a != b {
                let e = ks::check_put(*b, &k, &v).err();
                assert!(e.is_some(), "a record of {} was taken by {}", ks::info_of(*a).unwrap().name, ks::info_of(*b).unwrap().name);
            }
        }
    }
    // The planted mixed uses of the old layout: an approval, a job, a bulk undo, an audience, a
    // saved list chunk and a token, each in the keyspace they all shared (the programs').
    for (key, value) in [(&b"appr/greet"[..], &b"{}"[..]), (b"job/nightly", b"{}"), (b"bulk/u1", b"sealed"), (b"aud/shop", b"{}"), (b"h\0ann\0open", b"{}"), (b"appkey", b"sealed"), (b"meta", b"{}")] {
        let e = ks::check_put(ks::PROGRAMS, key, value).expect_err("a record of another kind in PROGRAMS");
        assert!(e.contains("PROGRAMS") && e.contains("one kind of record in each keyspace"), "{}", e);
    }
    // The mixed use of format 1's settings keyspace: a setting, the catalog's counter, the archive position,
    // a lock-out count and a second-factor step, each put where another kind lives, are refused.
    let rec = |ks_: u32, k: &[u8], v: &[u8]| ks::check_put(ks_, k, v).expect_err("a record of another kind");
    for (space, key, value) in [
        (ks::SYS_SETTINGS, &b"setting.elevate.window_secs"[..], &b"600"[..]),
        (ks::SYS_SETTINGS, b"settings", br#"{"tfmd":"settings/1","scope":"database","overrides":{}}"#),
        (ks::DB_SETTINGS, b"settings", br#"{"tfmd":"settings/1","scope":"system","overrides":{}}"#),
        // the profile record belongs under its own key in SYS_SETTINGS only
        (ks::SYS_SETTINGS, b"profile", br#"{"tfmd":"settings/1","scope":"system","overrides":{}}"#),
        (ks::SYS_SETTINGS, b"settings", br#"{"tfmd":"profile/1","profile":"standard","set_by_uid":0,"at":1}"#),
        (ks::DB_SETTINGS, b"profile", br#"{"tfmd":"profile/1","profile":"standard","set_by_uid":0,"at":1}"#),
        (ks::DB_SETTINGS, b"catalog.timezone", b"+02:00"),
        (ks::CATALOG_STATE, b"archive.seq", &[0, 0, 0, 0, 0, 0, 0, 7]),
        (ks::CATALOG_STATE, b"state", &[0, 0, 0, 0, 0, 0, 0, 7]),
        (ks::JOURNAL_STATE, b"catalog.version", &[0, 0, 0, 0, 0, 0, 0, 3]),
        (ks::JOURNAL_STATE, b"state", b"a setting"),
        (ks::SIGNIN_STATE, b"ann", br#"{"kind":"elevate-state/1","failures":1,"locked_until":0}"#),
        (ks::SIGNIN_STATE, b"ann", b"3"),
        (ks::ELEVATE_STATE, b"ann", b"3,0"),
        (ks::TOTP_STEPS, b"totp.signin.ann", b"7"),
        (ks::TOTP_STEPS, b"ann", br#"{"kind":"totp-step/1","step":5}"#),
        (ks::SETTINGS_HOLDING, b"main", b"1"),
    ] {
        let e = rec(space, key, value);
        assert!(e.contains("one kind of record in each keyspace"), "{}", e);
    }
    assert!(ks::check_put(ks::SYS_SETTINGS, b"profile", br#"{"tfmd":"profile/1","profile":"standard","set_by_uid":0,"at":1}"#).is_ok(), "the profile record is taken by SYS_SETTINGS");
    // The old positional catalog row is not a file.
    assert!(ks::check_put(ks::FILES, b"orders", b"16\x1d0\x1d0\x1d0\x1d").is_err());
    // A value that is not the kind: a counter is 8 bytes; a quarantine record says what it is.
    assert!(ks::check_put(ks::SEQUENCES, b"n", b"1").is_err());
    assert!(ks::check_put(ks::QUARANTINE, b"\0\0\0\x07zzz", b"just text").is_err());
    // The move record takes only its own record.
    assert!(ks::check_put(ks::MOVE_RECORD, b"x", b"{}").is_err());
    // The database's id and the move record are written once and never deleted.
    for k in [ks::DB_ID, ks::MOVE_RECORD] {
        let mut b = store::Batch::new();
        b.delete(k, if k == ks::DB_ID { b"db_id" } else { b"move" });
        let e = ks::check_batch(&b).expect_err("a delete of a write-once record");
        assert!(e.contains("write-once") && e.contains("never deleted"), "{}", e);
    }
    // (and a delete in any other fixed keyspace is not the rule's business)
    let mut b = store::Batch::new();
    b.delete(ks::TRUST, b"appr/greet");
    assert!(ks::check_batch(&b).is_ok());
}

#[test]
fn a_planted_mixed_use_is_refused_at_the_commit_of_a_real_database() {
    let dir = std::env::temp_dir().join(format!("tfmd-ksrule-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = db::Database::create(&dir.join("t"), &crypto::SecretKey::generate()).unwrap();
    // A record of its own kind commits.
    let mut b = store::Batch::new();
    let (k, v) = sample(ks::TRUST).unwrap();
    b.put(ks::TRUST, &k, &v);
    d.commit(b, &[]).unwrap();
    // The database's id is written once: neither deleted nor written again.
    let mut b = store::Batch::new();
    b.delete(ks::DB_ID, b"db_id");
    assert!(d.commit(b, &[]).is_err(), "the id is never deleted");
    let mut b = store::Batch::new();
    b.put(ks::DB_ID, b"db_id", b"0123456789abcdef0123456789abcdef");
    assert!(d.commit(b, &[]).is_err(), "the id is never written again");
    // The same approval put into the programs' keyspace - the mixed use of format 1 - is refused,
    // and nothing of the batch is written, journaled or archived.
    let frames = d.journals().archive.last_seq();
    let mut b = store::Batch::new();
    b.put(ks::TRUST, b"appr/other", b"{}");
    b.put(ks::PROGRAMS, b"appr/greet", b"{}");
    let e = d.commit(b, &[]).unwrap_err().to_string();
    assert!(e.contains("keyspace rule") && e.contains("one kind of record"), "{}", e);
    assert_eq!(d.journals().archive.last_seq(), frames, "no frame was written");
    assert!(store::Reader::get(d.store().as_ref(), ks::TRUST, b"appr/other").unwrap().is_none(), "nothing of the batch was applied");
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

// ---- the source -------------------------------------------------------------------------------

/// The `.rs` files under `<root>/*/src`, with the crate each belongs to; never a test file.
fn sources(root: &Path) -> Vec<(String, PathBuf)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let n = p.file_name().unwrap().to_string_lossy().into_owned();
                if !(n == "tests.rs" || n.ends_with("_tests.rs")) {
                    out.push(p);
                }
            }
        }
    }
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else { return v };
    for e in rd.flatten() {
        let krate = e.file_name().to_string_lossy().into_owned();
        let src = e.path().join("src");
        if krate != "target" && src.is_dir() {
            let mut files = Vec::new();
            walk(&src, &mut files);
            v.extend(files.into_iter().map(|f| (krate.clone(), f)));
        }
    }
    v.sort();
    v
}

/// The text of a source file without its comments.
fn code_of(text: &str) -> String {
    text.lines().map(|l| l.split_once("//").map_or(l, |(code, _)| code)).collect::<Vec<_>>().join("\n")
}

/// The names `ks::NAME` and `ks::{A, B}` mention in a file.
fn mentioned(code: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = code;
    while let Some(i) = rest.find("ks::") {
        let after = &rest[i + 4..];
        if let Some(list) = after.strip_prefix('{') {
            let end = list.find('}').unwrap_or(list.len());
            out.extend(list[..end].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        } else {
            let ident: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !ident.is_empty() {
                out.insert(ident);
            }
        }
        rest = &rest[i + 4..];
    }
    out
}

/// What breaks the rule in the sources under `root`: a fixed keyspace named outside its owners, a
/// keyspace written as a number.  Gives one line for each.
fn violations(root: &Path) -> Vec<String> {
    // The move names every keyspace it routes rows to; the audit journal's own file has two
    // keyspaces of its own (`journal/src/audit.rs`), outside the table.
    let moves = ["db/src/migrate.rs", "db/src/layout.rs", "db/src/verifymove.rs"];
    // Files that write keyspace NUMBERS on purpose: the audit journal's own file (two keyspaces
    // outside the table) and the numbers of storage format 1, which only the move reads.
    let numbers_allowed = ["journal/src/audit.rs", "catalog/src/legacy.rs", "db/src/layout.rs"];
    let mut out = Vec::new();
    for (krate, path) in sources(root) {
        if krate == "store" {
            continue;
        }
        let rel = format!("{}/{}", krate, path.strip_prefix(root.join(&krate)).unwrap().display());
        let text = std::fs::read_to_string(&path).unwrap();
        let code = code_of(&text);
        if !moves.contains(&rel.as_str()) {
            for name in mentioned(&code) {
                if let Some(i) = ks::ALL.iter().find(|i| i.name == name) {
                    if !i.owners.contains(&krate.as_str()) {
                        out.push(format!("{}: names ks::{}, which only {:?} may write", rel, name, i.owners));
                    }
                }
            }
        }
        if !numbers_allowed.contains(&rel.as_str()) {
            for (n, line) in code.lines().enumerate() {
                let t = line.trim();
                // a limit (`MAX_FILE_KS`) is a number, not a keyspace
                let numeric_const = !t.contains("const MAX_") && (t.contains(": Keyspace = ") || (t.contains("KS") && t.contains(": u32 = "))) && t.split("= ").nth(1).is_some_and(|v| v.trim_start().starts_with(|c: char| c.is_ascii_digit()));
                let numeric_call = ["get(", "range(", "put(", "delete(", "write(", "read(", "put_raw("].iter().any(|f| {
                    t.match_indices(f).any(|(i, _)| {
                        let before_ok = t[..i].ends_with('.');
                        let arg = t[i + f.len()..].trim_start();
                        let digits = arg.chars().take_while(|c| c.is_ascii_digit()).count();
                        before_ok && digits > 0 && arg[digits..].trim_start().starts_with(',')
                    })
                });
                if numeric_const || numeric_call {
                    out.push(format!("{}:{}: a keyspace written as a number: {}", rel, n + 1, t));
                }
            }
        }
    }
    out
}

#[test]
fn only_the_owner_names_a_fixed_keyspace_and_none_is_written_as_a_number() {
    let v = violations(&workspace());
    assert!(v.is_empty(), "{}", v.join("\n"));
}

#[test]
fn the_source_scan_fails_on_a_planted_mixed_use() {
    let root = std::env::temp_dir().join(format!("tfmd-ksrule-src-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("approvals/src")).unwrap();
    std::fs::create_dir_all(root.join("programs/src")).unwrap();
    // a crate that is not the owner writes an approval into the programs' keyspace, and a number
    std::fs::write(
        root.join("approvals/src/lib.rs"),
        "use store::ks::{PROGRAMS, TRUST};\nfn f(b: &mut Batch) { b.put(store::ks::JOBS, k, v); db.store().get(7, k); }\nconst THE_KS: u32 = 9;\n",
    )
    .unwrap();
    // the owner of those keyspaces does the same and is not told off for the names
    std::fs::write(root.join("programs/src/lib.rs"), "use store::ks::{PROGRAMS, TRUST, JOBS};\n// ks::USERS is only a comment here\nfn g() {}\n").unwrap();
    let v = violations(&root);
    let text = v.join("\n");
    assert!(v.iter().any(|l| l.contains("approvals/src/lib.rs") && l.contains("ks::PROGRAMS")), "{}", text);
    assert!(v.iter().any(|l| l.contains("ks::TRUST")), "{}", text);
    assert!(v.iter().any(|l| l.contains("ks::JOBS")), "{}", text);
    assert!(v.iter().any(|l| l.contains("a keyspace written as a number") && l.contains("get(7")), "{}", text);
    assert!(v.iter().any(|l| l.contains("THE_KS")), "{}", text);
    assert!(!v.iter().any(|l| l.starts_with("programs/")), "the owner is not told off: {}", text);
    let _ = std::fs::remove_dir_all(root);
}
