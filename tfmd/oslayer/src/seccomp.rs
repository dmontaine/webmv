// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The system-call filter of the confined helper (DF-24).  A classic-BPF program, made by ONE builder from a per-architecture table
//! of denied call numbers: a foreign architecture, or an x32 call on x86-64, ends the process; a denied native call answers `EPERM`;
//! everything else is allowed.  The denied calls are the whole socket family, `io_uring` (it can make sockets itself), the `ptrace`
//! family and `pidfd_getfd` (they reach the server's descriptors) and `execve` / `execveat`.  The helper needs none of them.
//!
//! Both architectures' tables exist on every build (the host-side test runs both programs through an interpreter); only the one of
//! the build architecture is installed.  On another architecture `install` refuses, so the helper never runs unconfined.

/// One classic-BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// `struct sock_fprog`.
#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

pub const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
pub const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
/// The x32 system-call bit of x86-64.
pub const X32_BIT: u32 = 0x4000_0000;

pub const BPF_LD_W_ABS: u16 = 0x20;
pub const BPF_JEQ_K: u16 = 0x15;
pub const BPF_JGE_K: u16 = 0x35;
pub const BPF_RET_K: u16 = 0x06;

pub const RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const RET_ALLOW: u32 = 0x7FFF_0000;
pub const RET_ERRNO: u32 = 0x0005_0000;
pub const EPERM: u32 = 1;

/// Offsets in `struct seccomp_data`.
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;

const SECCOMP_SET_MODE_FILTER: u64 = 1;
const SECCOMP_FILTER_FLAG_TSYNC: u64 = 1;
const SECCOMP_FILTER_FLAG_LOG: u64 = 2;

/// What differs between architectures: the audit value, whether an x32 bit exists, the number of `seccomp(2)` itself, the denied calls.
pub struct ArchTable {
    pub audit_arch: u32,
    pub x32: bool,
    pub seccomp_nr: i64,
    pub deny: &'static [u32],
}

/// x86-64: 41-55 the socket family, 59 execve, 101 ptrace, 288 accept4, 299 recvmmsg, 307 sendmmsg, 310 / 311 process_vm_*,
/// 322 execveat, 425-427 io_uring, 438 pidfd_getfd.
pub const X86_64: ArchTable = ArchTable {
    audit_arch: AUDIT_ARCH_X86_64,
    x32: true,
    seccomp_nr: 317,
    deny: &[
        41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, // socket .. getsockopt
        59,  // execve
        101, // ptrace
        288, // accept4
        299, // recvmmsg
        307, // sendmmsg
        310, 311, // process_vm_readv, process_vm_writev
        322, // execveat
        425, 426, 427, // io_uring_setup, enter, register
        438, // pidfd_getfd
    ],
};

/// aarch64: 198-212 the socket family, 117 ptrace, 221 execve, 242 accept4, 243 recvmmsg, 269 sendmmsg, 270 / 271 process_vm_*,
/// 281 execveat, 425-427 io_uring, 438 pidfd_getfd.
pub const AARCH64: ArchTable = ArchTable {
    audit_arch: AUDIT_ARCH_AARCH64,
    x32: false,
    seccomp_nr: 277,
    deny: &[
        117, // ptrace
        198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211, 212, // socket .. recvmsg
        221, // execve
        242, // accept4
        243, // recvmmsg
        269, // sendmmsg
        270, 271, // process_vm_readv, process_vm_writev
        281, // execveat
        425, 426, 427, // io_uring_setup, enter, register
        438, // pidfd_getfd
    ],
};

/// The table of the architecture this program was built for, if one is written.
pub fn native_table() -> Option<&'static ArchTable> {
    #[cfg(target_arch = "x86_64")]
    {
        Some(&X86_64)
    }
    #[cfg(target_arch = "aarch64")]
    {
        Some(&AARCH64)
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        None
    }
}

fn ins(code: u16, jt: u8, jf: u8, k: u32) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

/// The one builder: both architectures' programs differ only in the table.
///
/// ```text
/// ld arch ; jeq AUDIT_ARCH else KILL ; ld nr ; [jge 0x40000000 then KILL] ; jeq d1 then ERRNO ; ... ; ALLOW ; ERRNO ; KILL
/// ```
pub fn build(t: &ArchTable) -> Vec<SockFilter> {
    let d = t.deny.len();
    let head = if t.x32 { 4 } else { 3 }; // ld arch, jeq arch, ld nr, [jge x32]
    let allow = head + d;
    let errno = allow + 1;
    let kill = errno + 1;
    // the offset of a jump at index `i` to index `to`
    let off = |i: usize, to: usize| -> u8 {
        let o = to - i - 1;
        assert!(o <= 255, "a jump too long for classic BPF");
        o as u8
    };
    let mut p = Vec::with_capacity(kill + 1);
    p.push(ins(BPF_LD_W_ABS, 0, 0, OFF_ARCH));
    p.push(ins(BPF_JEQ_K, 0, off(1, kill), t.audit_arch));
    p.push(ins(BPF_LD_W_ABS, 0, 0, OFF_NR));
    if t.x32 {
        p.push(ins(BPF_JGE_K, off(3, kill), 0, X32_BIT));
    }
    for (n, nr) in t.deny.iter().enumerate() {
        let i = head + n;
        p.push(ins(BPF_JEQ_K, off(i, errno), 0, *nr));
    }
    p.push(ins(BPF_RET_K, 0, 0, RET_ALLOW));
    p.push(ins(BPF_RET_K, 0, 0, RET_ERRNO | EPERM));
    p.push(ins(BPF_RET_K, 0, 0, RET_KILL_PROCESS));
    p
}

/// The sentence for a failed install (`errno` as the kernel gave it).
pub fn install_error_message(errno: i32) -> String {
    match errno {
        22 | 38 => "this kernel cannot filter system calls (seccomp), so the helper cannot be confined".to_string(),
        1 => "an outer system-call filter (the service unit or a container) refuses seccomp, so the helper cannot be confined".to_string(),
        e => format!("cannot install the system-call filter ({})", std::io::Error::from_raw_os_error(e)),
    }
}

/// The sentence when no table is written for the build architecture.
pub const NO_TABLE: &str = "this architecture has no system-call filter written, so the helper cannot be confined";

extern "C" {
    fn syscall(num: i64, ...) -> i64;
}

/// Installs the native filter for every thread of the process, for the rest of its life (the caller has set no-new-privileges).
pub fn install() -> Result<(), String> {
    let t = native_table().ok_or_else(|| NO_TABLE.to_string())?;
    let prog = build(t);
    let fprog = SockFprog { len: prog.len() as u16, filter: prog.as_ptr() };
    // SAFETY: `fprog` is a live `#[repr(C)]` `sock_fprog` whose `filter` points at `len` live `sock_filter` instructions of `prog`;
    // the kernel copies the program during the call.
    let r = unsafe { syscall(t.seccomp_nr, SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC | SECCOMP_FILTER_FLAG_LOG, &fprog as *const SockFprog) };
    if r == 0 {
        Ok(())
    } else if r < 0 {
        Err(install_error_message(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)))
    } else {
        // with TSYNC a positive return is the id of a thread that could not take the filter
        Err(format!("cannot install the system-call filter (thread {} would not take it)", r))
    }
}
