// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-28 B2a / T22: the real `wmv serve` says, in its log (standard error, never standard output), what `main` did about the malloc arenas.
//! The line's whole text is the `msg` of one JSON log line; the operator's raw value is never printed.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wmv() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wmv"));
    c.env_remove("WMV_MASTER_KEY_FILE").env_remove("CREDENTIALS_DIRECTORY").env_remove("SUDO_USER").env_remove("MALLOC_ARENA_MAX").env_remove("GLIBC_TUNABLES");
    c
}

fn setup(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("wmv-arena-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("master.key");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
    f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let data = dir.join("data");
    for args in [&["user", "add", "boss", "--admin", "--generate-password"][..], &["db", "create", "main"][..]] {
        let o = wmv().args(args).arg("--data-dir").arg(&data).arg("--key-file").arg(&key).output().unwrap();
        assert!(o.status.success(), "{:?}: {}", args, String::from_utf8_lossy(&o.stderr));
    }
    (data, key)
}

/// Starts `wmv serve` with the given variables, reads its log to "listening", stops it; the log lines seen and what it wrote to stdout.
fn serve(data: &Path, key: &Path, envs: &[(&str, &str)]) -> (Vec<String>, String) {
    let mut c = wmv();
    c.args(["serve", "--no-socket", "--port", "0", "--data-dir"]).arg(data).arg("--key-file").arg(key).stderr(Stdio::piped()).stdout(Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut seen = Vec::new();
    let t0 = Instant::now();
    loop {
        let mut l = String::new();
        if err.read_line(&mut l).unwrap() == 0 || t0.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("wmv serve did not start: {:?}", seen);
        }
        let done = l.contains("\"msg\":\"listening\"");
        seen.push(l);
        if done {
            break;
        }
    }
    assert!(Command::new("kill").arg("-TERM").arg(child.id().to_string()).status().unwrap().success());
    let o = child.wait_with_output().unwrap();
    (seen, String::from_utf8_lossy(&o.stdout).into_owned())
}

fn arena_lines(seen: &[String]) -> Vec<String> {
    seen.iter().filter(|l| l.contains("\"msg\":\"memory arenas: ")).map(|l| l.trim().to_string()).collect()
}

fn says(seen: &[String], msg: &str) {
    let lines = arena_lines(seen);
    assert_eq!(lines.len(), 1, "{:?}", seen);
    let j = text::json::parse(&lines[0]).expect("a JSON log line");
    assert_eq!(auth::jx::Get::str(&j, "msg"), Some(msg), "{}", lines[0]);
}

#[test]
fn serve_says_what_it_did_about_the_malloc_arenas() {
    let (data, key) = setup("a");
    // a clean environment: WebMV's own bound
    let (seen, stdout) = serve(&data, &key, &[]);
    says(&seen, "memory arenas: 8 (WebMV)");
    assert!(!stdout.contains("memory arenas"), "never stdout: {}", stdout);
    // the operator's plain number stands
    let (seen, _) = serve(&data, &key, &[("MALLOC_ARENA_MAX", "2")]);
    says(&seen, "memory arenas: 2 (MALLOC_ARENA_MAX)");
    let (seen, _) = serve(&data, &key, &[("GLIBC_TUNABLES", "glibc.malloc.arena_max=3")]);
    says(&seen, "memory arenas: 3 (GLIBC_TUNABLES)");
    // anything else is not taken, and the raw value is never printed
    // (DF-40: the sentinel is long and not hex - `abc` once matched a random audit hash by chance)
    const BAD: &str = "zzq-not-a-number-zzq";
    let (seen, _) = serve(&data, &key, &[("MALLOC_ARENA_MAX", BAD)]);
    says(&seen, "memory arenas: 8 (WebMV; the operator's value was not a plain number)");
    // (glibc's own loader may warn about the value before `main`: that line is not WebMV's, C2)
    assert!(!seen.iter().filter(|l| l.starts_with('{')).any(|l| l.contains(BAD)), "{:?}", seen);
}
