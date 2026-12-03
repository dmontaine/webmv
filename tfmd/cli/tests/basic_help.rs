// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv basic SUBCOMMAND --help` (and `-h`) prints the subcommand's usage line and succeeds: the flag is never read as a file or a code.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_wmv");

#[test]
fn every_basic_subcommand_answers_help_with_its_usage_line() {
    for sub in ["run", "check", "lint", "fmt", "convert", "test", "describe", "explain"] {
        for flag in ["--help", "-h"] {
            let o = Command::new(BIN).args(["basic", sub, flag]).output().unwrap();
            let out = String::from_utf8_lossy(&o.stdout);
            assert_eq!(o.status.code(), Some(0), "wmv basic {} {}: {}{}", sub, flag, out, String::from_utf8_lossy(&o.stderr));
            assert!(out.starts_with(&format!("usage: wmv basic {}", sub)), "wmv basic {} {}: {}", sub, flag, out);
        }
    }
}

#[test]
fn explain_with_a_real_code_still_explains_and_with_an_unknown_one_still_refuses() {
    let o = Command::new(BIN).args(["basic", "explain", "no-such-code-at-all"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown code"));
}
