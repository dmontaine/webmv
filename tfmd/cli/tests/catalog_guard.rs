// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The command line's catalog commands are guarded like the API's (3 Dec 2026): `wmv catalog drop`, `retype --apply` and `computed`
//! (redefining a live formula) with the server stopped are refused `catalog.breaks_live` when the LIVE deployment uses what they change,
//! naming everything they would break - the live uses AND the formulas that read the field - and nothing is changed.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

fn wmv(args: &[&str], dir: &Path, key: &Path) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_wmv")).args(args).arg("--data-dir").arg(dir).arg("--key-file").arg(key).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

fn ok(args: &[&str], dir: &Path, key: &Path) -> String {
    let (c, o, e) = wmv(args, dir, key);
    assert_eq!(c, 0, "{:?}: {}{}", args, o, e);
    o
}

fn scrub(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = std::fs::symlink_metadata(p) {
        if m.is_dir() {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    scrub(&e.path());
                }
            }
        }
    }
    let _ = std::fs::remove_file(p);
    let _ = std::fs::remove_dir(p);
}

#[test]
fn a_drop_from_the_command_line_is_refused_when_the_live_version_uses_the_field_and_names_everything() {
    let dir = std::path::PathBuf::from(format!("/home/don/vs/catalog-guard-{}", std::process::id()));
    scrub(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("master.key");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
    f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let data = dir.join("data");
    ok(&["user", "add", "boss", "--admin", "--generate-password"], &data, &key);
    ok(&["db", "create", "shop"], &data, &key);
    ok(&["catalog", "define", "orders", "--db", "shop"], &data, &key);
    ok(&["catalog", "field", "orders", "STATUS", "--type", "text", "--pos", "1", "--db", "shop"], &data, &key);
    ok(&["catalog", "field", "orders", "AMOUNT", "--type", "text", "--pos", "2", "--db", "shop"], &data, &key);
    ok(&["catalog", "computed", "orders", "LABEL", "--formula", "status", "--type", "text", "--db", "shop"], &data, &key);
    // the live version has a saved query that lists STATUS
    let proj = dir.join("proj");
    std::fs::create_dir_all(proj.join("queries")).unwrap();
    std::fs::write(proj.join("queries/by_status.query.json"), r#"{"webmv":1,"title":"By status","sentence":"LIST orders STATUS"}"#).unwrap();
    std::fs::write(proj.join("queries/by_label.query.json"), r#"{"webmv":1,"title":"By label","sentence":"LIST orders LABEL"}"#).unwrap();
    ok(&["project", "deploy", proj.to_str().unwrap(), "--db", "shop", "--promote"], &data, &key);

    // a live formula cannot be retyped out of its family from the command line; its text may change within the family
    let (c, _, e) = wmv(&["catalog", "computed", "orders", "LABEL", "--formula", "1", "--type", "integer", "--db", "shop"], &data, &key);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("catalog.breaks_live") && e.contains("query by_label"), "{}", e);
    let show = ok(&["catalog", "show", "orders", "--db", "shop"], &data, &key);
    assert!(show.contains("\"expr\":\"status\""), "nothing was changed: {}", show);
    ok(&["catalog", "computed", "orders", "LABEL", "--formula", "status", "--type", "text", "--db", "shop"], &data, &key);

    // the live formula's field, which a live query lists, cannot be dropped from under it either (every catalog command is one guard)
    let (c, _, e) = wmv(&["catalog", "drop", "orders", "LABEL", "--db", "shop"], &data, &key);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("catalog.breaks_live") && e.contains("query by_label"), "{}", e);
    // and a formula is still defined and changed through it (a change nothing live uses goes)
    ok(&["catalog", "computed", "orders", "LABEL", "--formula", "status", "--type", "text", "--db", "shop"], &data, &key);

    // the drop: ONE refusal names the live query and the formula that reads the field; nothing is changed
    let (c, _, e) = wmv(&["catalog", "drop", "orders", "STATUS", "--db", "shop"], &data, &key);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("catalog.breaks_live"), "{}", e);
    assert!(e.contains("query by_status"), "the live use is named: {}", e);
    assert!(e.contains("formula orders.LABEL"), "the formula that reads the field is named in the same refusal: {}", e);
    let show = ok(&["catalog", "show", "orders", "--db", "shop"], &data, &key);
    assert!(show.contains("\"name\":\"STATUS\""), "nothing was changed: {}", show);

    // a field nothing uses still goes
    let (c, _, e) = wmv(&["catalog", "drop", "orders", "AMOUNT", "--db", "shop"], &data, &key);
    assert_eq!(c, 0, "{}", e);

    // redefining the live formula's field away from what the query reads, or retyping the field out of its family, is refused too
    let (c, _, e) = wmv(&["catalog", "retype", "orders", "STATUS", "number", "--apply", "--db", "shop"], &data, &key);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("catalog.breaks_live") || e.contains("catalog.invalid"), "{}", e);
    let show = ok(&["catalog", "show", "orders", "--db", "shop"], &data, &key);
    assert!(show.contains("\"name\":\"STATUS\""), "nothing was changed: {}", show);
    scrub(&dir);
}

/// With no live deployment, a formula that reads the field still stops the drop, and is named as what the drop would break.
#[test]
fn a_formula_that_reads_a_field_stops_its_drop_and_is_named_as_a_break() {
    let dir = std::path::PathBuf::from(format!("/home/don/vs/catalog-guard2-{}", std::process::id()));
    scrub(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("master.key");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
    f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let data = dir.join("data");
    ok(&["user", "add", "boss", "--admin", "--generate-password"], &data, &key);
    ok(&["db", "create", "shop"], &data, &key);
    ok(&["catalog", "define", "orders", "--db", "shop"], &data, &key);
    ok(&["catalog", "field", "orders", "STATUS", "--type", "text", "--pos", "1", "--db", "shop"], &data, &key);
    ok(&["catalog", "computed", "orders", "LABEL", "--formula", "status", "--type", "text", "--db", "shop"], &data, &key);
    // no live deployment at all: only the formula stands in the way, and it is named as a break
    let (c, _, e) = wmv(&["catalog", "drop", "orders", "STATUS", "--db", "shop"], &data, &key);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("catalog.breaks_live") && e.contains("formula orders.LABEL"), "{}", e);
    scrub(&dir);
}
