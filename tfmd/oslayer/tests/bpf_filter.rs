// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-24, S7 (f) / F11 and the pure functions around the filter: a small classic-BPF interpreter runs BOTH architectures' programs
//! over every call number 0..=1023, the same with the x32 bit, 0xFFFFFFFF, and a foreign architecture, against deny sets WRITTEN OUT here
//! from the kernel headers (`asm/unistd_64.h`, `asm-generic/unistd.h`) - not taken from the product's tables.

use oslayer::confine::{ruleset_for_abi, threads_in_status};
use oslayer::seccomp::{self, SockFilter};

const KILL: u32 = 0x8000_0000;
const ALLOW: u32 = 0x7FFF_0000;
const EPERM_RET: u32 = 0x0005_0001;

/// Runs `prog` on `(arch, nr)` as the kernel would: load-absolute, JEQ / JGE / JA, return.
fn run(prog: &[SockFilter], arch: u32, nr: u32) -> u32 {
    let data = |off: u32| -> u32 {
        match off {
            0 => nr,
            4 => arch,
            _ => panic!("the filter reads seccomp_data offset {}", off),
        }
    };
    let mut acc = 0u32;
    let mut pc = 0usize;
    for _ in 0..prog.len() + 1 {
        let i = prog[pc];
        match i.code {
            0x20 => {
                acc = data(i.k);
                pc += 1;
            }
            0x15 => pc += 1 + (if acc == i.k { i.jt } else { i.jf }) as usize,
            0x35 => pc += 1 + (if acc >= i.k { i.jt } else { i.jf }) as usize,
            0x05 => pc += 1 + i.k as usize,
            0x06 => return i.k,
            c => panic!("an instruction the interpreter does not know: {:#x}", c),
        }
    }
    panic!("the program does not end");
}

/// x86-64 (kernel header asm/unistd_64.h): socket 41 .. getsockopt 55 (the socket family), execve 59, ptrace 101, accept4 288,
/// recvmmsg 299, sendmmsg 307, process_vm_readv 310, process_vm_writev 311, execveat 322, io_uring_setup / enter / register 425-427,
/// pidfd_getfd 438.
fn deny_x86_64(nr: u32) -> bool {
    matches!(nr, 41..=55 | 59 | 101 | 288 | 299 | 307 | 310 | 311 | 322 | 425..=427 | 438)
}

/// aarch64 (asm-generic/unistd.h): ptrace 117, socket 198 .. recvmsg 212, execve 221, accept4 242, recvmmsg 243, sendmmsg 269,
/// process_vm_readv 270, process_vm_writev 271, execveat 281, io_uring 425-427, pidfd_getfd 438.
fn deny_aarch64(nr: u32) -> bool {
    matches!(nr, 117 | 198..=212 | 221 | 242 | 243 | 269 | 270 | 271 | 281 | 425..=427 | 438)
}

fn structure(prog: &[SockFilter]) {
    assert_eq!(prog.last().map(|i| i.code), Some(0x06), "the last instruction is a return");
    for (i, ins) in prog.iter().enumerate() {
        match ins.code {
            0x15 | 0x35 => {
                assert!(i + 1 + (ins.jt as usize) < prog.len(), "jt of {} lands outside", i);
                assert!(i + 1 + (ins.jf as usize) < prog.len(), "jf of {} lands outside", i);
            }
            0x05 => assert!(i + 1 + (ins.k as usize) < prog.len()),
            _ => {}
        }
    }
}

#[test]
fn the_x86_64_program_denies_exactly_its_set() {
    let prog = seccomp::build(&seccomp::X86_64);
    structure(&prog);
    let arch = 0xC000_003E;
    for n in 0..=1023u32 {
        let want = if deny_x86_64(n) { EPERM_RET } else { ALLOW };
        assert_eq!(run(&prog, arch, n), want, "nr {}", n);
        assert_eq!(run(&prog, arch, 0x4000_0000 | n), KILL, "x32 nr {}", n);
    }
    assert_eq!(run(&prog, arch, 0xFFFF_FFFF), KILL);
    for foreign in [0u32, 0x4000_0003, 0xC000_00B7, 0xC000_003F, 0x4000_003E, 0xFFFF_FFFF] {
        for n in [0u32, 1, 41, 59, 198, 425] {
            assert_eq!(run(&prog, foreign, n), KILL, "foreign arch {:#x} nr {}", foreign, n);
        }
    }
}

#[test]
fn the_aarch64_program_denies_exactly_its_set() {
    let prog = seccomp::build(&seccomp::AARCH64);
    structure(&prog);
    let arch = 0xC000_00B7;
    for n in 0..=1023u32 {
        let want = if deny_aarch64(n) { EPERM_RET } else { ALLOW };
        assert_eq!(run(&prog, arch, n), want, "nr {}", n);
    }
    assert_eq!(run(&prog, arch, 0xFFFF_FFFF), ALLOW, "no x32 on aarch64: the kernel answers ENOSYS");
    for foreign in [0u32, 0x4000_0003, 0xC000_003E, 0xC000_00B8, 0x4000_00B7, 0xFFFF_FFFF] {
        for n in [0u32, 1, 41, 59, 198, 425] {
            assert_eq!(run(&prog, foreign, n), KILL, "foreign arch {:#x} nr {}", foreign, n);
        }
    }
}

#[test]
fn the_tables_agree_with_the_written_out_sets() {
    let from_table = |t: &seccomp::ArchTable| -> Vec<u32> {
        let mut v = t.deny.to_vec();
        v.sort_unstable();
        v
    };
    let x: Vec<u32> = (0..=1023).filter(|n| deny_x86_64(*n)).collect();
    let a: Vec<u32> = (0..=1023).filter(|n| deny_aarch64(*n)).collect();
    assert_eq!(from_table(&seccomp::X86_64), x);
    assert_eq!(from_table(&seccomp::AARCH64), a);
    assert_eq!((seccomp::X86_64.seccomp_nr, seccomp::AARCH64.seccomp_nr), (317, 277));
}

#[test]
fn an_install_error_becomes_its_sentence() {
    let kernel = "this kernel cannot filter system calls (seccomp), so the helper cannot be confined";
    assert_eq!(seccomp::install_error_message(22), kernel); // EINVAL
    assert_eq!(seccomp::install_error_message(38), kernel); // ENOSYS
    assert_eq!(seccomp::install_error_message(1), "an outer system-call filter (the service unit or a container) refuses seccomp, so the helper cannot be confined");
    let other = seccomp::install_error_message(12);
    assert!(other.starts_with("cannot install the system-call filter (") && other.ends_with(')'), "{}", other);
    assert_eq!(seccomp::NO_TABLE, "this architecture has no system-call filter written, so the helper cannot be confined");
}

#[test]
fn the_ruleset_by_abi() {
    // (abi, handled_access_net, scoped)
    for abi in 1..=7u32 {
        let (fs, net, scoped, size) = ruleset_for_abi(abi);
        assert_eq!(size, 24, "abi {}", abi);
        assert_eq!(net, if abi >= 4 { 0b11 } else { 0 }, "net, abi {}", abi);
        assert_eq!(scoped, if abi >= 6 { 0b11 } else { 0 }, "scoped, abi {}", abi);
        assert_eq!(fs & (1 << 13) != 0, abi >= 2, "REFER, abi {}", abi);
        assert_eq!(fs & (1 << 14) != 0, abi >= 3, "TRUNCATE, abi {}", abi);
        assert_eq!(fs & (1 << 15) != 0, abi >= 5, "IOCTL_DEV, abi {}", abi);
        assert_eq!(fs & 0x1FFF, 0x1FFF, "the 13 ABI-1 accesses, abi {}", abi);
    }
}

#[test]
fn the_thread_count_is_read_from_the_status_text() {
    assert_eq!(threads_in_status("Name:\twmv\nThreads:\t1\nSigQ:\t0/1\n"), Some(1));
    assert_eq!(threads_in_status("Threads:\t12\n"), Some(12));
    assert_eq!(threads_in_status("Name:\twmv\n"), None);
    assert_eq!(threads_in_status("Threads:\tmany\n"), None);
    assert_eq!(threads_in_status(""), None);
}
