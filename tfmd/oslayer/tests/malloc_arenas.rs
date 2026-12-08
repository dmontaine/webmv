// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-28 part B (`cleanroom/shared/df28-names.md` B4, tests T20 and T21): the arena bound asks glibc itself.  Each case runs in a CHILD
//! process - this test binary run again with the marker variable `WMV_ARENA_CHILD` - because glibc fixes its arena limit once per process.
//! The binary has no libtest harness (as `confine_probes`): libtest starts a thread before any test, and the bound is made before any
//! thread, as `wmv`'s `main` makes it.  The child starts 64 threads that are all alive at once (each allocates, then waits on a barrier),
//! counts glibc's arenas with `malloc_info` (the `<heap nr=` entries, main arena included) while they wait, and prints one line.

// (glibc on Linux, the product's server; the bound itself is a no-op elsewhere and has its own unit tests)
fn main() {
    match std::env::var(MARKER).as_deref() {
        Ok("bound") => work(true),
        Ok("control") => work(false),
        _ => {
            for (name, f) in [("main_bounds_malloc_arenas", main_bounds_malloc_arenas as fn()), ("the_operators_plain_number_wins_and_anything_else_is_eight", the_operators_plain_number_wins_and_anything_else_is_eight as fn())] {
                f();
                println!("test {} ... ok", name);
            }
        }
    }
}

use std::ffi::{c_char, c_int, c_void};
use std::process::Command;
use std::sync::{Arc, Barrier};

const MARKER: &str = "WMV_ARENA_CHILD";
const THREADS: usize = 64;

extern "C" {
    fn malloc_info(options: c_int, stream: *mut c_void) -> c_int;
    fn open_memstream(buf: *mut *mut c_char, size: *mut usize) -> *mut c_void;
    fn fclose(stream: *mut c_void) -> c_int;
    fn free(p: *mut c_void);
}

/// glibc's arenas now: the `<heap nr=` entries of `malloc_info`.
fn count_arenas() -> usize {
    let mut buf: *mut c_char = std::ptr::null_mut();
    let mut size: usize = 0;
    // SAFETY: `open_memstream` is given two live out-pointers; the stream it returns is closed below, before the buffer is read.
    let f = unsafe { open_memstream(&mut buf, &mut size) };
    assert!(!f.is_null(), "open_memstream");
    // SAFETY: `f` is the open stream just made; `malloc_info` writes XML to it.
    let r = unsafe { malloc_info(0, f) };
    assert_eq!(r, 0, "malloc_info");
    // SAFETY: `fclose` flushes the stream and fills `buf` and `size`; `f` is not used again.
    unsafe { fclose(f) };
    // SAFETY: after `fclose`, `buf` points to `size` bytes written by the stream.
    let text = unsafe { std::slice::from_raw_parts(buf as *const u8, size) }.to_vec();
    // SAFETY: `buf` was allocated by `open_memstream` for the caller to free, once, and is not read after this.
    unsafe { free(buf as *mut c_void) };
    String::from_utf8_lossy(&text).matches("<heap nr=").count()
}

/// The child's work: 64 threads alive at once, then the count.
fn work(call: bool) {
    if call {
        oslayer::malloc::bound_arenas(8);
    }
    let up = Arc::new(Barrier::new(THREADS + 1));
    let go = Arc::new(Barrier::new(THREADS + 1));
    let hs: Vec<_> = (0..THREADS)
        .map(|_| {
            let (up, go) = (up.clone(), go.clone());
            std::thread::spawn(move || {
                let big = vec![1u8; 1 << 20];
                let small: Vec<Box<[u8; 64]>> = (0..100).map(|_| Box::new([2u8; 64])).collect();
                up.wait();
                go.wait();
                big.len() + small.len()
            })
        })
        .collect();
    up.wait();
    let n = count_arenas();
    go.wait();
    for h in hs {
        h.join().unwrap();
    }
    println!("WMV-ARENAS {} {}", n, oslayer::malloc::log_line(oslayer::malloc::arena_bound()));
}

/// Runs the child with exactly these variables of the two the allocator reads; (arenas counted, the log line).
fn child(case: &str, envs: &[(&str, &str)]) -> (usize, String) {
    let exe = std::env::current_exe().unwrap();
    let mut c = Command::new(exe);
    c.env_remove("MALLOC_ARENA_MAX").env_remove("GLIBC_TUNABLES").env(MARKER, case);
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let line = text.lines().find(|l| l.starts_with("WMV-ARENAS ")).unwrap_or_else(|| panic!("the child printed no count: {} / {}", text, String::from_utf8_lossy(&out.stderr)));
    let rest = &line["WMV-ARENAS ".len()..];
    let (n, said) = rest.split_once(' ').unwrap();
    (n.parse().unwrap(), said.to_string())
}

fn main_bounds_malloc_arenas() {
    // 64 threads alive (main besides, and no other thread before the call): exactly the bound, and the record says WebMV did it
    let (n, said) = child("bound", &[]);
    eprintln!("T20: bound child arenas={} line={:?}", n, said);
    // (8 is `limits::MALLOC_ARENAS`; the limits crate is a leaf that depends on this one in its tests, so the number is written here)
    assert_eq!(n, 8, "{}", said);
    assert_eq!(said, "memory arenas: 8 (WebMV)");
    // the control, without the call: more than 8, where this process may use two processors or more
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    if cpus < 2 {
        eprintln!("T20 control skipped: this process may use {} processor(s); glibc's own limit is then 8", cpus);
        return;
    }
    let (c, said) = child("control", &[]);
    eprintln!("T20: control child arenas={} line={:?}", c, said);
    assert!(c > 8, "without the call glibc made {} arenas", c);
    assert_eq!(said, "memory arenas: unknown (not set at start)");
}

fn the_operators_plain_number_wins_and_anything_else_is_eight() {
    // T21: B2b's rows a test can repeat
    let rows: &[(&[(&str, &str)], usize, &str)] = &[
        (&[("MALLOC_ARENA_MAX", "2")], 2, "memory arenas: 2 (MALLOC_ARENA_MAX)"),
        (&[("MALLOC_ARENA_MAX", "16")], 16, "memory arenas: 16 (MALLOC_ARENA_MAX)"),
        (&[("GLIBC_TUNABLES", "glibc.malloc.arena_max=2")], 2, "memory arenas: 2 (GLIBC_TUNABLES)"),
        (&[("GLIBC_TUNABLES", "glibc.malloc.arena_max=2:glibc.malloc.arena_max=16")], 16, "memory arenas: 16 (GLIBC_TUNABLES)"),
        (&[("GLIBC_TUNABLES", "glibc.malloc.arena_max=2"), ("MALLOC_ARENA_MAX", "40")], 2, "memory arenas: 2 (GLIBC_TUNABLES)"),
    ];
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    for (envs, want, line) in rows {
        // 16 arenas need glibc's own limit (8 x processors) to reach 16: skip that one row on a one-processor allowance
        if *want > 8 && cpus < 2 {
            eprintln!("T21 row {:?} skipped: fewer than 2 processors", envs);
            continue;
        }
        let (n, said) = child("bound", envs);
        assert_eq!((n, said.as_str()), (*want, *line), "{:?}", envs);
    }
    for bad in ["0", "", "abc", "0x10"] {
        let (n, said) = child("bound", &[("MALLOC_ARENA_MAX", bad)]);
        assert_eq!(n, 8, "MALLOC_ARENA_MAX={:?}", bad);
        assert_eq!(said, "memory arenas: 8 (WebMV; the operator's value was not a plain number)", "MALLOC_ARENA_MAX={:?}", bad);
    }
}
