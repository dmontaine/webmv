// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `cldr-gen [--cldr DIR] [--out DIR]`: regenerate the tables of the `locales` crate.  The default `--cldr` is the folder of the
//! four pinned CLDR 49.0.0 tarballs (`thirdparty/downloads`), checked against `cldr.sha256sum` first.

use std::path::PathBuf;

fn main() {
    let mut cldr = cldr_gen::pinned_dir();
    let mut out = cldr_gen::default_out_dir();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--cldr" => cldr = args.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--out" => out = args.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            _ => usage(),
        }
    }
    let g = match cldr_gen::generate(&cldr) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("cldr-gen: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = cldr_gen::write_all(&g, &out) {
        eprintln!("cldr-gen: {e}");
        std::process::exit(1);
    }
    for (name, text) in &g.files {
        println!("{name}: {} bytes", text.len());
    }
    print!("{}", g.report);
}

fn usage() -> ! {
    eprintln!("usage: cldr-gen [--cldr DIR] [--out DIR]");
    std::process::exit(2);
}
