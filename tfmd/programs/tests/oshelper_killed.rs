// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-24 fix 1, B-2(b): the server's `on_killed` callback (the audit event `os.helper.killed`) fires exactly once when the helper ends
//! by SIGSYS - seen by a call that finds the pipe closed, or only by `Drop` when the helper died between calls - and never when it
//! ends any other way.  The stand-in executable is a shell script that answers the start line as the real helper does.

use basic_vm::{OsPermit, OsRequest};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\nread line\necho '{{\"r\":\"ok\"}}'\n{}\n", body)).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}

fn permit() -> OsPermit {
    OsPermit { program: "probe".into(), hash: 1, paths: Vec::new() }
}

fn req() -> OsRequest {
    OsRequest { op: "osread", path: "/nothing".into(), data: String::new(), handle: 0, mode: 0 }
}

#[test]
fn a_helper_ended_by_sigsys_is_reported_once_and_another_end_never() {
    let dir = std::env::temp_dir().join(format!("wmv-oshelper-killed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let hook = |c: &Arc<AtomicUsize>| -> Option<Box<dyn FnOnce() + Send>> {
        let c = c.clone();
        Some(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }))
    };

    // (1) it dies by SIGSYS while a call waits: the call fails, the callback fired once, Drop adds nothing
    let exe = script(&dir, "dies_in_a_call", "read line\nkill -SYS $$\nsleep 5");
    let mut s = programs::oshelper::spawn(&exe, &permit(), hook(&count)).expect("the stand-in starts");
    assert!(s.call(&req()).is_err());
    assert_eq!(count.load(Ordering::SeqCst), 1, "seen by the call");
    drop(s);
    assert_eq!(count.load(Ordering::SeqCst), 1, "once overall, Drop included");

    // (2) it dies by SIGSYS between calls and nobody calls: only Drop sees the status
    count.store(0, Ordering::SeqCst);
    let exe = script(&dir, "dies_between_calls", "sleep 0.2\nkill -SYS $$\nsleep 5");
    let s = programs::oshelper::spawn(&exe, &permit(), hook(&count)).expect("the stand-in starts");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(count.load(Ordering::SeqCst), 0, "nothing looked yet");
    drop(s);
    assert_eq!(count.load(Ordering::SeqCst), 1, "seen by Drop");

    // (3) it ends in an ordinary way: never reported
    count.store(0, Ordering::SeqCst);
    let exe = script(&dir, "exits", "read line\nexit 0");
    let mut s = programs::oshelper::spawn(&exe, &permit(), hook(&count)).expect("the stand-in starts");
    assert!(s.call(&req()).is_err());
    drop(s);
    assert_eq!(count.load(Ordering::SeqCst), 0);

    let _ = std::fs::remove_dir_all(&dir);
}
