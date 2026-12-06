// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-10, rule T9: the swap's discard of an expired prepared copy is made under the database's backup lock (tried, never waited
//! for), and removes nothing while another holds it.

use auth::{Config, System};
use crypto::SecretKey;
use std::path::PathBuf;

const ID: &str = "0123456789abcdef0123456789abcdef";

fn expired_entries(sys: &System) -> usize {
    sys.journals().audit.entries(0, 1_000_000).unwrap().iter().filter(|(_, e)| e.after.as_deref().is_some_and(|a| String::from_utf8_lossy(a).contains("backup.restore_expired"))).count()
}

#[test]
fn an_expired_copy_is_not_discarded_while_its_lock_is_held_and_is_when_it_is_free() {
    let dir = PathBuf::from(format!("/home/don/vs/df10-discard-{}", std::process::id()));
    let _ = db::backup::make::remove_tree(&dir);
    let master = SecretKey::generate();
    let sys = System::create(&dir, &master, Config { moderate_hash: false, ..Config::default() }).unwrap();
    let copy = db::backup::restore::prepared_dir(&dir, "main");
    std::fs::create_dir_all(&copy).unwrap();
    let record = format!("{{\"restore_id\":\"{}\",\"db\":\"main\",\"backup\":\"b\",\"last_transaction\":1,\"line\":1,\"instant_ms\":1,\"expires_ms\":5}}\n", ID);
    std::fs::write(copy.join("PREPARED"), record).unwrap();
    assert!(db::backup::restore::prepared_of(&dir, "main").is_some_and(|p| p.restore_id == ID));

    // the lock held: the swap is refused as expired, nothing is removed, nothing is audited
    let held = db::backup::lock(&sys.backups_root(), "main").unwrap();
    let e = sys.restore_swap("main", ID, false, "tester", "local").err().expect("refused");
    assert!(format!("{:?}", e).contains("expired"), "{:?}", e);
    assert!(copy.is_dir());
    assert_eq!(expired_entries(&sys), 0);
    drop(held);

    // free: removed and audited exactly once
    let _ = sys.restore_swap("main", ID, false, "tester", "local").err().expect("refused");
    assert!(!copy.exists());
    assert_eq!(expired_entries(&sys), 1);

    // a copy of another id (a fresh one in place of the expired) is never removed by a swap asked for the old id
    std::fs::create_dir_all(&copy).unwrap();
    let fresh = format!("{{\"restore_id\":\"{}\",\"db\":\"main\",\"backup\":\"b\",\"last_transaction\":1,\"line\":1,\"instant_ms\":1,\"expires_ms\":{}}}\n", "f".repeat(32), u64::MAX / 2);
    std::fs::write(copy.join("PREPARED"), fresh).unwrap();
    let _ = sys.restore_swap("main", ID, false, "tester", "local");
    assert!(copy.is_dir());
    assert_eq!(expired_entries(&sys), 1);
    drop(sys);
    let _ = db::backup::make::remove_tree(&dir);
}
