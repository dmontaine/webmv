// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The claim that matters (L31a): regenerating from the pinned CLDR 49.0.0 gives the checked-in `locales/src/tables.rs` byte for
//! byte; the tarballs are verified against `cldr.sha256sum` first; the report names what was left out.

#[test]
fn regenerating_gives_the_checked_in_tables_byte_for_byte() {
    let g = cldr_gen::generate(&cldr_gen::pinned_dir()).expect("generate");
    assert_eq!(g.files.len(), 1);
    let (name, text) = &g.files[0];
    let have = std::fs::read(cldr_gen::default_out_dir().join(name)).expect("the checked-in tables");
    assert!(have == text.as_bytes(), "locales/src/{name} differs from what cldr-gen makes: re-run `cargo run -p cldr-gen`");
    // the report says how many shipped and what was left out, and why
    assert!(g.report.contains("locales shipped"), "{}", g.report);
    assert!(g.report.contains("left out by L2"), "{}", g.report);
    assert!(g.report.contains("left out by L31a"), "{}", g.report);
}

#[test]
fn a_tarball_that_does_not_match_the_pinned_sum_is_refused() {
    let src = cldr_gen::pinned_dir();
    let tmp = std::env::temp_dir().join(format!("cldr-gen-sum-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let sums = std::fs::read_to_string(src.join("cldr.sha256sum")).unwrap();
    // every file as pinned, but the sum of the first one wrong
    let mut first = true;
    let mut bad = String::new();
    for l in sums.lines() {
        if first && !l.trim().is_empty() {
            bad.push_str(&format!("{}{}\n", "0".repeat(8), &l[8..]));
            first = false;
        } else {
            bad.push_str(l);
            bad.push('\n');
        }
    }
    std::fs::write(tmp.join("cldr.sha256sum"), bad).unwrap();
    for l in sums.lines() {
        if let Some(n) = l.split_whitespace().nth(1) {
            let n = n.trim_start_matches('*');
            std::fs::copy(src.join(n), tmp.join(n)).unwrap();
        }
    }
    let r = cldr_gen::generate(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    match r {
        Err(e) => assert!(e.contains("does not match cldr.sha256sum"), "{e}"),
        Ok(_) => panic!("a tarball with a wrong sum was accepted"),
    }
}
