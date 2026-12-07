// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Profiles P1, C6 (design review P1-18): the Landlock-confined helper process cannot connect to the administration socket (`admin.sock`,
//! a pathname Unix socket outside every folder the helper is given).  The test confines a child process exactly as `wmv os-helper` does
//! (`oslayer::confine::confine`, one folder allowed) and has it try to connect to a listening socket that lies elsewhere.  If the child
//! CAN connect that is a defect of its own, reported, not fixed in P1.

use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;

const CHILD_ENV: &str = "WMV_P1_C6_CHILD";

/// Runs only in the child process (the parent sets the environment); in the parent it does nothing.
#[test]
fn p1_c6_child() {
    let Ok(spec) = std::env::var(CHILD_ENV) else { return };
    let (allowed, sock) = spec.split_once('|').expect("allowed|socket");
    oslayer::confine::close_inherited_fds();
    if let Err(e) = oslayer::confine::confine(&[(std::path::PathBuf::from(allowed), true)]) {
        println!("C6-RESULT: not-confined: {}", e);
        return;
    }
    match UnixStream::connect(sock) {
        Ok(_) => println!("C6-RESULT: connected"),
        Err(e) => println!("C6-RESULT: refused: {}", e),
    }
}

// FOUND 6 Dec 2026 (Linux 7.0.0-44, Landlock via `oslayer::confine`): the confined child DOES connect.  The ruleset handles file access
// only, and connect() to a pathname Unix socket is not one of the handled accesses.  A defect of its own, not fixed in P1 (the brief);
// the test stays, ignored: `cargo test -p oslayer -- --ignored p1_c6` fails today and passes the day the confinement is fixed.
#[test]
#[ignore = "C6 DEFECT DF-24 (shared/defects.md): a Landlock-confined process can connect to a pathname Unix socket outside its folders"]
fn p1_c6_the_confined_helper_cannot_connect_to_the_administration_socket() {
    let base = std::env::temp_dir().join(format!("wmv-p1c6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (allowed, elsewhere) = (base.join("allowed"), base.join("run"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let sock = elsewhere.join("admin.sock");
    let _listener = UnixListener::bind(&sock).unwrap();
    let exe = std::env::current_exe().unwrap();
    let o = Command::new(exe).args(["--exact", "p1_c6_child", "--nocapture", "--test-threads=1"]).env(CHILD_ENV, format!("{}|{}", allowed.display(), sock.display())).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&base);
    let line = out.lines().find(|l| l.contains("C6-RESULT:")).unwrap_or_else(|| panic!("the child said nothing: {}{}", out, String::from_utf8_lossy(&o.stderr)));
    assert!(!line.contains("not-confined"), "the child could not be confined, so nothing was tested: {}", line);
    assert!(line.contains("refused"), "C6 DEFECT: a Landlock-confined process connected to a pathname socket outside its folders: {}", line);
}
