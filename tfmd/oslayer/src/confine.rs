// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Confinement for the out-of-process helper (server design section 10).
//!
//! Linux without root: `prctl(PR_SET_NO_NEW_PRIVS)`, a system-call filter (`seccomp`: no socket of
//! any kind, no `io_uring`, no `ptrace` family, no `pidfd_getfd`, no `execve`; DF-24), Landlock (raw
//! system calls 444-446, the same numbers on every architecture; the file rules, from ABI 4 the TCP
//! rules, from ABI 6 the abstract-socket and signal scopes), closing inherited descriptors, and no
//! core dump of the helper.  `confine` runs only in a process with ONE thread (Landlock's
//! `restrict_self` binds the calling thread alone), in this order: thread check, no-new-privileges,
//! the filter, Landlock.  Landlock needs kernel 5.13 and the filter a kernel with seccomp; where either
//! is missing `confine` refuses, so the helper never runs unconfined.

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn prctl(option: i32, ...) -> i32;
    fn close(fd: i32) -> i32;
}

const SYS_LANDLOCK_CREATE_RULESET: i64 = 444;
const SYS_LANDLOCK_ADD_RULE: i64 = 445;
const SYS_LANDLOCK_RESTRICT_SELF: i64 = 446;
const SYS_CLOSE_RANGE: i64 = 436;
const PR_SET_DUMPABLE: i32 = 4;
const PR_SET_NO_NEW_PRIVS: i32 = 38;
const LANDLOCK_CREATE_RULESET_VERSION: u64 = 1;
const LANDLOCK_RULE_PATH_BENEATH: i64 = 1;

const LL_EXECUTE: u64 = 1 << 0;
const LL_WRITE_FILE: u64 = 1 << 1;
const LL_READ_FILE: u64 = 1 << 2;
const LL_READ_DIR: u64 = 1 << 3;
const LL_REMOVE_DIR: u64 = 1 << 4;
const LL_REMOVE_FILE: u64 = 1 << 5;
const LL_MAKE_CHAR: u64 = 1 << 6;
const LL_MAKE_DIR: u64 = 1 << 7;
const LL_MAKE_REG: u64 = 1 << 8;
const LL_MAKE_SOCK: u64 = 1 << 9;
const LL_MAKE_FIFO: u64 = 1 << 10;
const LL_MAKE_BLOCK: u64 = 1 << 11;
const LL_MAKE_SYM: u64 = 1 << 12;
const LL_REFER: u64 = 1 << 13;
const LL_TRUNCATE: u64 = 1 << 14;
const LL_IOCTL_DEV: u64 = 1 << 15;

const LL_NET_BIND_TCP: u64 = 1 << 0;
const LL_NET_CONNECT_TCP: u64 = 1 << 1;
const LL_SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
const LL_SCOPE_SIGNAL: u64 = 1 << 1;

/// Always passed whole (24 bytes): the kernel accepts a larger struct when the fields it does not know are zero.
#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

/// What the ruleset handles at a Landlock ABI: `(file accesses, TCP accesses, scopes, size of the attribute)`.  The size is always 24
/// bytes with zeros where the ABI does not know the field; TCP bind / connect are handled from ABI 4 (with no rule, so refused), the
/// abstract-socket and signal scopes from ABI 6.
pub fn ruleset_for_abi(abi: u32) -> (u64, u64, u64, usize) {
    let mut fs = LL_EXECUTE | LL_WRITE_FILE | LL_READ_FILE | LL_READ_DIR | LL_REMOVE_DIR | LL_REMOVE_FILE | LL_MAKE_CHAR | LL_MAKE_DIR | LL_MAKE_REG | LL_MAKE_SOCK | LL_MAKE_FIFO | LL_MAKE_BLOCK | LL_MAKE_SYM;
    if abi >= 2 {
        fs |= LL_REFER;
    }
    if abi >= 3 {
        fs |= LL_TRUNCATE;
    }
    if abi >= 5 {
        fs |= LL_IOCTL_DEV;
    }
    let net = if abi >= 4 { LL_NET_BIND_TCP | LL_NET_CONNECT_TCP } else { 0 };
    let scoped = if abi >= 6 { LL_SCOPE_ABSTRACT_UNIX_SOCKET | LL_SCOPE_SIGNAL } else { 0 };
    (fs, net, scoped, std::mem::size_of::<RulesetAttr>())
}

/// The `Threads:` count of a `/proc/self/status` text, if it has one.
pub fn threads_in_status(status: &str) -> Option<u32> {
    status.lines().find_map(|l| l.strip_prefix("Threads:")).and_then(|v| v.trim().parse().ok())
}

/// Checks the descriptors the helper was given: 0 and 1 must be pipes (FIFOs), 2 a pipe, a regular file or the null device.  A terminal
/// or a socket there is a way out (ioctl on a terminal, a socket to the server), so it is refused.
pub fn check_standard_fds() -> Result<(), String> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::os::unix::io::BorrowedFd;
    const SENTENCE: &str = "the helper's standard input and output must be pipes, and its error a pipe, a file or /dev/null";
    for fd in 0..3 {
        // SAFETY: descriptors 0-2 are not owned by this function; the borrow lasts only for the duplication below, in which the
        // kernel refuses a descriptor that is not open (a closed one is refused with the sentence).  The duplicate is OUR descriptor,
        // owned and closed by its `File`; the original is never closed.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        let f = std::fs::File::from(borrowed.try_clone_to_owned().map_err(|_| SENTENCE.to_string())?);
        let md = f.metadata().map_err(|_| SENTENCE.to_string())?;
        let t = md.file_type();
        let ok = t.is_fifo() || (fd == 2 && (t.is_file() || (t.is_char_device() && md.rdev() == 0x103)));
        if !ok {
            return Err(SENTENCE.to_string());
        }
    }
    Ok(())
}

#[repr(C, packed)]
struct PathBeneath {
    allowed_access: u64,
    parent_fd: i32,
}

/// The Landlock ABI version of this kernel, or None when Landlock is not available.
pub fn landlock_abi() -> Option<u32> {
    // SAFETY: with a null attribute, size 0 and the VERSION flag the call only returns the ABI
    // version number; it reads and writes no memory.
    let v = unsafe { syscall(SYS_LANDLOCK_CREATE_RULESET, 0usize, 0usize, LANDLOCK_CREATE_RULESET_VERSION) };
    if v >= 1 {
        Some(v as u32)
    } else {
        None
    }
}

/// Every descriptor above standard error is closed (what the server held open is not the helper's).
pub fn close_inherited_fds() {
    // SAFETY: `close_range` takes two descriptor numbers and flags; it touches no memory.
    let r = unsafe { syscall(SYS_CLOSE_RANGE, 3u32, u32::MAX, 0u32) };
    if r != 0 {
        for fd in 3..4096 {
            // SAFETY: closing a descriptor number; one that is not open just returns an error.
            unsafe {
                close(fd);
            }
        }
    }
}

/// The process leaves no core dump and cannot be inspected by another process of the same user
/// through `ptrace` or `/proc/<pid>/mem`.
pub fn set_undumpable() {
    // SAFETY: `prctl` with PR_SET_DUMPABLE takes integers and touches no memory.
    unsafe {
        prctl(PR_SET_DUMPABLE, 0u64, 0u64, 0u64, 0u64);
    }
}

/// Confines this process, for the rest of its life: no new privileges, and the file system
/// reachable only through `paths` (each `(path, write)`: read-only, or read and write). Everything
/// else, the data directory included, answers "permission denied". Errors say why; the caller must
/// not run unconfined.
pub fn confine(paths: &[(std::path::PathBuf, bool)]) -> Result<(), String> {
    use std::os::unix::io::AsRawFd;
    let abi = landlock_abi().ok_or_else(|| "this kernel has no Landlock (needs Linux 5.13 or later), so the helper cannot be confined".to_string())?;
    // Landlock's restrict_self binds only the calling thread, so a second thread would escape the file rules: one thread or no
    // confinement.  Only the process itself makes threads, so there is no race with this read.
    match std::fs::read_to_string("/proc/self/status").ok().as_deref().and_then(threads_in_status) {
        Some(1) => {}
        Some(_) => return Err("the helper must be confined before any thread starts".into()),
        None => return Err("cannot tell whether the helper has one thread".into()),
    }
    if crate::seccomp::native_table().is_none() {
        return Err(crate::seccomp::NO_TABLE.into());
    }
    let (handled, net, scoped, size) = ruleset_for_abi(abi);
    // SAFETY: no new privileges is a one-way switch taking integers only.
    if unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1u64, 0u64, 0u64, 0u64) } != 0 {
        return Err("cannot set no-new-privileges".into());
    }
    crate::seccomp::install()?;
    let attr = RulesetAttr { handled_access_fs: handled, handled_access_net: net, scoped };
    // SAFETY: `attr` is a live `#[repr(C)]` struct of the size passed (`size` is its size).
    let fd = unsafe { syscall(SYS_LANDLOCK_CREATE_RULESET, &attr as *const RulesetAttr, size, 0u64) };
    if fd < 0 {
        return Err(format!("landlock_create_ruleset failed ({})", std::io::Error::last_os_error()));
    }
    let fd = fd as i32;
    let mut result = Ok(());
    for (path, write) in paths {
        let Ok(f) = std::fs::File::open(path) else { continue }; // not there: nothing is allowed under it
        let Ok(md) = f.metadata() else { continue };
        let mut allowed = LL_READ_FILE | LL_READ_DIR;
        if *write {
            allowed |= LL_WRITE_FILE | LL_REMOVE_DIR | LL_REMOVE_FILE | LL_MAKE_DIR | LL_MAKE_REG | LL_TRUNCATE;
        }
        if md.is_file() {
            allowed &= LL_READ_FILE | LL_WRITE_FILE | LL_TRUNCATE;
        }
        allowed &= handled;
        let rule = PathBeneath { allowed_access: allowed, parent_fd: f.as_raw_fd() };
        // SAFETY: `rule` is a live packed struct of the layout the kernel documents; `fd` is the
        // ruleset made above and `f` stays open for the call.
        let r = unsafe { syscall(SYS_LANDLOCK_ADD_RULE, fd as i64, LANDLOCK_RULE_PATH_BENEATH, &rule as *const PathBeneath, 0u64) };
        if r != 0 {
            result = Err(format!("landlock_add_rule for {} failed ({})", path.display(), std::io::Error::last_os_error()));
            break;
        }
    }
    if result.is_ok() {
        // SAFETY: restricts the CALLING THREAD only (flags 0) with the ruleset `fd`; integers only.  That is why `confine` first
        // refuses unless the process has exactly one thread.
        if unsafe { syscall(SYS_LANDLOCK_RESTRICT_SELF, fd as i64, 0u64) } != 0 {
            result = Err(format!("landlock_restrict_self failed ({})", std::io::Error::last_os_error()));
        }
    }
    // SAFETY: closing the ruleset descriptor made above.
    unsafe {
        close(fd);
    }
    result
}
