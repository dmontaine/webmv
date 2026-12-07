// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-16: `Database::commit` refuses a put or a delete at a user keyspace (a user file's records or
//! an index), whole batch, before anything is written or journalled.  A session still writes there.

use store::ks;

fn open(tag: &str) -> (db::Database, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("wmv-df16-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = db::Database::create(&dir.join("t"), &crypto::SecretKey::generate()).unwrap();
    (d, dir)
}

const SETTINGS: &[u8] = br#"{"tfmd":"settings/1","scope":"database","overrides":{"apps_enabled":true}}"#;

#[test]
fn df16_put_at_a_user_keyspace_is_refused_and_nothing_changes() {
    let (d, dir) = open("one");
    let frames = d.journals().archive.last_seq();
    let mut b = store::Batch::new();
    b.put(ks::FIRST_USER, b"rec", b"x");
    let e = d.commit(b, &[]).unwrap_err().to_string();
    assert!(e.starts_with("keyspace rule: keyspace 40 is a user file's"), "{}", e);
    assert_eq!(d.journals().archive.last_seq(), frames, "no frame was written");
    assert!(store::Reader::get(d.store().as_ref(), ks::FIRST_USER, b"rec").unwrap().is_none());
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn df16_a_mixed_batch_with_an_index_delete_is_refused_whole() {
    let (d, dir) = open("two");
    let frames = d.journals().archive.last_seq();
    let mut b = store::Batch::new();
    b.put(ks::DB_SETTINGS, b"settings", SETTINGS);
    b.delete(ks::FIRST_USER + 1, b"idx");
    let e = d.commit(b, &[]).unwrap_err().to_string();
    assert!(e.contains("keyspace rule") && e.contains("user file's"), "{}", e);
    assert_eq!(d.journals().archive.last_seq(), frames);
    assert!(store::Reader::get(d.store().as_ref(), ks::DB_SETTINGS, b"settings").unwrap().is_none(), "the fixed put was not written");
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn df16_a_batch_of_fixed_keyspaces_is_committed() {
    let (d, dir) = open("three");
    let mut b = store::Batch::new();
    b.put(ks::DB_SETTINGS, b"settings", SETTINGS);
    d.commit(b, &[]).unwrap();
    assert!(store::Reader::get(d.store().as_ref(), ks::DB_SETTINGS, b"settings").unwrap().is_some());
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn df16_put_raw_at_a_user_keyspace_is_committed_and_journalled() {
    let (d, dir) = open("four");
    let frames = d.journals().archive.last_seq();
    let mut s = d.session();
    s.begin();
    s.put_raw(ks::FIRST_USER, b"rec", Some(b"x")).unwrap();
    s.commit().unwrap();
    assert_eq!(store::Reader::get(d.store().as_ref(), ks::FIRST_USER, b"rec").unwrap().as_deref(), Some(&b"x"[..]));
    assert!(d.journals().archive.last_seq() > frames, "the write was journalled");
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}
