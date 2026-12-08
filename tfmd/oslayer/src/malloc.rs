// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The malloc arena bound (DF-28 part B, `cleanroom/shared/df28-names.md` B0-B2a).
//!
//! glibc's malloc keeps up to 8 x the cores arenas, and each arena keeps the high-water of the transient copies made by the threads that
//! used it, so the server's memory grew with the machine's core count.  `bound_arenas(n)` asks glibc for at most `n` (`mallopt(M_ARENA_MAX)`)
//! unless the operator already set a plain number in `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES`, and records what happened ONCE; `arena_bound()`
//! reads that record, and `log_line` words it, so the line the server logs is never re-derived from the environment.
//!
//! It must run before any thread but the main one is started: glibc fixes its arena limit once more than 8 arenas exist (or, with an
//! operator's value, at the first second thread) and then accepts and ignores the call; it never removes arenas already made.

use std::sync::OnceLock;

/// Which variable the operator's value was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    MallocArenaMax,
    GlibcTunables,
}

/// What `bound_arenas` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArenaBound {
    /// The bound of WebMV was set: `mallopt` took it.
    Ours(usize),
    /// As `Ours`, and an operator's value was present but is not a plain number, so it was not taken (the raw value is never kept).
    OursIgnoring(usize),
    /// A plain number the operator set was left in force.
    Operator { how: How, n: u64 },
    /// `mallopt` returned 0: the bound was refused.
    NotTaken,
    /// Not Linux with glibc: the allocator's own.
    NoGlibc,
}

/// What the operator's environment says (B2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// A plain number `[1-9][0-9]{0,5}`: glibc applies exactly it, and WebMV stands aside.
    Stands { how: How, n: u64 },
    /// A value is present and is not a plain number (empty, 0, -1, abc, 4x, 0x10, 010 ...): WebMV applies its own.
    NotPlain,
    /// Neither variable names an arena maximum.
    Absent,
}

const KEY: &[u8] = b"glibc.malloc.arena_max=";

/// `[1-9][0-9]{0,5}` and nothing else.
fn plain_number(v: &[u8]) -> Option<u64> {
    if v.is_empty() || v.len() > 6 || !(b'1'..=b'9').contains(&v[0]) || !v.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(v).ok()?.parse().ok()
}

/// B2: the operator's value is the LAST `glibc.malloc.arena_max=` item (whole `:`-separated items) of `GLIBC_TUNABLES`; else `MALLOC_ARENA_MAX`'s
/// value; else none.  The tunables come first because glibc 2.41 lets them win.
pub fn read_operator(tunables: Option<&[u8]>, max: Option<&[u8]>) -> Reading {
    if let Some(t) = tunables {
        if let Some(v) = t.split(|b| *b == b':').filter(|item| item.starts_with(KEY)).map(|item| &item[KEY.len()..]).last() {
            return match plain_number(v) {
                Some(n) => Reading::Stands { how: How::GlibcTunables, n },
                None => Reading::NotPlain,
            };
        }
    }
    match max {
        Some(v) => match plain_number(v) {
            Some(n) => Reading::Stands { how: How::MallocArenaMax, n },
            None => Reading::NotPlain,
        },
        None => Reading::Absent,
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn apply(n: usize, ignoring: bool) -> ArenaBound {
    use std::ffi::c_int;
    extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
    }
    // glibc's malloc.h: M_ARENA_MAX
    const M_ARENA_MAX: c_int = -8;
    let Ok(v) = c_int::try_from(n) else { return ArenaBound::NotTaken };
    // SAFETY: `mallopt` takes two integers, touches no memory of ours and returns 1 when it took the value, 0 when it did not.
    let r = unsafe { mallopt(M_ARENA_MAX, v) };
    if r == 1 {
        if ignoring {
            ArenaBound::OursIgnoring(n)
        } else {
            ArenaBound::Ours(n)
        }
    } else {
        ArenaBound::NotTaken
    }
}

static RECORD: OnceLock<ArenaBound> = OnceLock::new();

/// Bounds the malloc arenas of this process at `n` unless the operator set a plain number, and records the outcome once; a second call
/// returns the first record.  Call it first in `main`, before any thread is started.
pub fn bound_arenas(n: usize) -> &'static ArenaBound {
    RECORD.get_or_init(|| {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            use std::os::unix::ffi::OsStrExt;
            let t = std::env::var_os("GLIBC_TUNABLES");
            let m = std::env::var_os("MALLOC_ARENA_MAX");
            match read_operator(t.as_deref().map(|s| s.as_bytes()), m.as_deref().map(|s| s.as_bytes())) {
                Reading::Stands { how, n } => ArenaBound::Operator { how, n },
                Reading::NotPlain => apply(n, true),
                Reading::Absent => apply(n, false),
            }
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        {
            let _ = n;
            ArenaBound::NoGlibc
        }
    })
}

/// What `bound_arenas` recorded; `None` when it was never called in this process.
pub fn arena_bound() -> Option<&'static ArenaBound> {
    RECORD.get()
}

/// The one line `wmv serve` logs (B2a): a fixed text or an integer WebMV parsed, never the operator's raw value.
pub fn log_line(b: Option<&ArenaBound>) -> String {
    match b {
        Some(ArenaBound::Ours(n)) => format!("memory arenas: {} (WebMV)", n),
        Some(ArenaBound::OursIgnoring(n)) => format!("memory arenas: {} (WebMV; the operator's value was not a plain number)", n),
        Some(ArenaBound::Operator { how: How::MallocArenaMax, n }) => format!("memory arenas: {} (MALLOC_ARENA_MAX)", n),
        Some(ArenaBound::Operator { how: How::GlibcTunables, n }) => format!("memory arenas: {} (GLIBC_TUNABLES)", n),
        Some(ArenaBound::NotTaken) => "memory arenas: not bounded (mallopt refused)".to_string(),
        Some(ArenaBound::NoGlibc) => "memory arenas: the allocator's own".to_string(),
        None => "memory arenas: unknown (not set at start)".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(t: Option<&str>, m: Option<&str>) -> Reading {
        read_operator(t.map(|s| s.as_bytes()), m.map(|s| s.as_bytes()))
    }
    fn stands(how: How, n: u64) -> Reading {
        Reading::Stands { how, n }
    }

    #[test]
    fn b2b_rows_that_a_parser_can_decide() {
        // none
        assert_eq!(read(None, None), Reading::Absent);
        // MALLOC_ARENA_MAX
        assert_eq!(read(None, Some("16")), stands(How::MallocArenaMax, 16));
        assert_eq!(read(None, Some("2")), stands(How::MallocArenaMax, 2));
        for bad in ["0", "", "abc", "0x10", "010", "4x", "-1", " 4", "+4", "1234567", "4 "] {
            assert_eq!(read(None, Some(bad)), Reading::NotPlain, "MALLOC_ARENA_MAX={:?}", bad);
        }
        assert_eq!(read(None, Some("999999")), stands(How::MallocArenaMax, 999_999));
        // GLIBC_TUNABLES
        assert_eq!(read(Some("glibc.malloc.arena_max=2"), None), stands(How::GlibcTunables, 2));
        assert_eq!(read(Some("glibc.malloc.arena_max=16"), None), stands(How::GlibcTunables, 16));
        assert_eq!(read(Some("glibc.malloc.arena_max=0"), None), Reading::NotPlain);
        assert_eq!(read(Some("glibc.malloc.arena_max=2:glibc.malloc.arena_max=40"), None), stands(How::GlibcTunables, 40));
        assert_eq!(read(Some("junk:glibc.malloc.arena_max=2"), None), stands(How::GlibcTunables, 2));
        assert_eq!(read(Some("glibc.x=1:glibc.malloc.arena_max=2"), None), stands(How::GlibcTunables, 2));
        // the tunables come before the variable
        assert_eq!(read(Some("glibc.malloc.arena_max=2"), Some("40")), stands(How::GlibcTunables, 2));
        // an item that only ends like the key is not the key; a tunables string without the key leaves the variable
        assert_eq!(read(Some("xglibc.malloc.arena_max=2"), None), Reading::Absent);
        assert_eq!(read(Some("glibc.malloc.tcache_count=7"), Some("4")), stands(How::MallocArenaMax, 4));
        // the last item decides, even when it is not plain
        assert_eq!(read(Some("glibc.malloc.arena_max=2:glibc.malloc.arena_max=abc"), None), Reading::NotPlain);
    }

    #[test]
    fn the_line_is_fixed_words_or_a_parsed_integer() {
        assert_eq!(log_line(Some(&ArenaBound::Ours(8))), "memory arenas: 8 (WebMV)");
        assert_eq!(log_line(Some(&ArenaBound::OursIgnoring(8))), "memory arenas: 8 (WebMV; the operator's value was not a plain number)");
        assert_eq!(log_line(Some(&ArenaBound::Operator { how: How::MallocArenaMax, n: 2 })), "memory arenas: 2 (MALLOC_ARENA_MAX)");
        assert_eq!(log_line(Some(&ArenaBound::Operator { how: How::GlibcTunables, n: 16 })), "memory arenas: 16 (GLIBC_TUNABLES)");
        assert_eq!(log_line(Some(&ArenaBound::NotTaken)), "memory arenas: not bounded (mallopt refused)");
        assert_eq!(log_line(Some(&ArenaBound::NoGlibc)), "memory arenas: the allocator's own");
        assert_eq!(log_line(None), "memory arenas: unknown (not set at start)");
    }
}
