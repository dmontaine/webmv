// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! L5 / L4a for a program run from the command line: the system setting `formats.locale` is read from the data directory when
//! `wmv basic run` starts, so the program formats and parses in it as the server's programs do (the delivered en-US when unset, and
//! when the tag no longer resolves).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn wmv(args: &[&str], dir: &Path, key: &Path) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_wmv")).args(args).arg("--data-dir").arg(dir).arg("--key-file").arg(key).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn a_program_run_from_the_command_line_formats_in_the_system_locale() {
    let dir = PathBuf::from(format!("/home/don/vs/loc-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("master.key");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
    f.write_all(format!("{}\n", "cd".repeat(32)).as_bytes()).unwrap();
    drop(f);
    let data = dir.join("data");
    let (c, o, e) = wmv(&["user", "add", "boss", "--admin", "--generate-password"], &data, &key);
    assert_eq!(c, 0, "{}{}", o, e);
    let prog = dir.join("fmt.bas");
    std::fs::write(&prog, "print format(1234.5, 'money')\nd = parse('2026-11-23', 'date')\nprint format(d, 'date.short')\nprint parse('23.11.2026', 'date', 'date.short', locale = 'de-DE')\nx = parse('23.11.2026', 'date')\nif x is invalid then print 'bad' else print 'ok'\ny = parse('11/23/2026', 'date')\nif y is invalid then print 'bad' else print 'ok'\n").unwrap();
    let prog2 = dir.join("parse.bas");
    std::fs::write(&prog2, "print parse('23.11.2026', 'date')\n").unwrap();
    let run = |p: &Path, data: &Path| {
        let o = Command::new(env!("CARGO_BIN_EXE_wmv")).args(["basic", "run"]).arg(p).arg("--data-dir").arg(data).arg("--key-file").arg(&key).output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    // delivered: en-US
    let (c, o, e) = run(&prog, &data);
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "$1,234.50\n11/23/2026\n20261123\nbad\nok\n", "{}", e);
    // formats.locale de-DE
    let (c, o, e) = wmv(&["settings", "set", "formats.locale", "de-DE"], &data, &key);
    assert_eq!(c, 0, "{}{}", o, e);
    let (c, o, e) = run(&prog, &data);
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "1.234,50\u{a0}\u{20ac}\n23.11.2026\n20261123\nok\nbad\n", "{}", e);
    let (c, o, e) = run(&prog2, &data);
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "20261123\n", "{}", e);
    let _ = std::fs::remove_dir_all(&dir);
}
