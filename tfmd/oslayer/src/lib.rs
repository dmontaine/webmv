// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The OS layer (PROCESS.md, "Portability"): every operating-system-specific call, constant or
//! convention of the server lives here, so a port to another OS is a new layer and not a change
//! to the server. Linux today: signals through the C library, the group database in `/etc/group`.

pub mod capture;
pub mod confine;
pub mod malloc;
pub mod seccomp;
pub mod secret;
pub mod tz;

#[repr(C)]
struct Ucred {
    pid: i32,
    uid: u32,
    gid: u32,
}

extern "C" {
    fn getsockopt(fd: i32, level: i32, name: i32, value: *mut Ucred, len: *mut u32) -> i32;
}

const SOL_SOCKET: i32 = 1;
const SO_PEERCRED: i32 = 17;

/// The user id of the process at the other end of a Unix-domain connection, as the kernel
/// recorded it when the connection was made (SO_PEERCRED): it cannot be forged by the peer.
pub fn peer_uid(s: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd;
    let mut c = Ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<Ucred>() as u32;
    // SAFETY: `getsockopt` is given an open socket descriptor (borrowed from `s`), a pointer to a
    // properly sized and aligned `ucred` that lives for the call, and a pointer to its length.
    let r = unsafe { getsockopt(s.as_raw_fd(), SOL_SOCKET, SO_PEERCRED, &mut c, &mut len) };
    (r == 0 && len as usize == std::mem::size_of::<Ucred>()).then_some(c.uid)
}

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn flock(fd: i32, operation: i32) -> i32;
}

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

/// Takes an exclusive advisory lock on the open file without waiting; true when it is held.
/// The lock belongs to the open file and ends with it - or with the process that holds it, so a
/// crashed owner leaves no lock behind.
pub fn try_lock_exclusive(f: &std::fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `flock` takes a descriptor that is open for as long as `f` is borrowed and two
    // flag bits; it touches no memory.
    unsafe { flock(f.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 }
}

extern "C" {
    fn shutdown(fd: i32, how: i32) -> i32;
}

const SHUT_RD: i32 = 0;

/// Wakes a thread blocked in `accept` on this listening socket (DF-20): `shutdown(SHUT_RD)` on a descriptor of the listener makes the
/// blocked `accept` fail at once - the Unix socket's file already unlinked or not - and every later `accept` fail too, so no wake-up is lost.
/// The descriptor is borrowed, never a bare number.  This is the one place that knows how a listener is woken: another OS must wake its
/// acceptor its own way here.
pub fn shutdown_read(l: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: `shutdown` takes a descriptor that stays open while `l` is borrowed and a constant; it touches no memory.
    let r = unsafe { shutdown(l.as_fd().as_raw_fd(), SHUT_RD) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::shutdown_read;

    #[test]
    fn shutdown_read_wakes_a_blocked_accept_on_unix_and_tcp() {
        let dir = std::env::temp_dir().join(format!("wmv-oslayer-sd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let u = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let t = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let (u2, t2) = (u.try_clone().unwrap(), t.try_clone().unwrap());
        let hu = std::thread::spawn(move || u2.accept().is_err());
        let ht = std::thread::spawn(move || t2.accept().is_err());
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::remove_file(&path).unwrap();
        shutdown_read(&u).unwrap();
        shutdown_read(&t).unwrap();
        assert!(hu.join().unwrap());
        assert!(ht.join().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

extern "C" {
    fn isatty(fd: i32) -> i32;
}

/// True when file descriptor `fd` (0 standard input, 1 standard output) is a terminal.
pub fn is_terminal(fd: i32) -> bool {
    // SAFETY: `isatty` takes a descriptor number and touches no memory; a descriptor that is not open gives 0.
    unsafe { isatty(fd) == 1 }
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

extern "C" {
    fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
}

const POLLERR: i16 = 0x008;
const POLLHUP: i16 = 0x010;
const POLLNVAL: i16 = 0x020;
const POLLRDHUP: i16 = 0x2000;

/// True when the other end of the socket `fd` has closed it (or the connection broke): asked without waiting and without reading, so nothing
/// the client sent is taken from the connection.  A client that only shut down its sending side (it waits for the answer) looks closed too.
pub fn peer_hung_up(fd: i32) -> bool {
    let mut p = PollFd { fd, events: POLLRDHUP, revents: 0 };
    // SAFETY: `p` is one properly aligned `struct pollfd` that lives for the call; the timeout is 0, so `poll` returns at once and keeps nothing.
    let n = unsafe { poll(&mut p, 1, 0) };
    n > 0 && p.revents & (POLLRDHUP | POLLHUP | POLLERR | POLLNVAL) != 0
}

/// The leading fields of the C library's `struct statvfs` on 64-bit Linux (glibc and musl), then
/// room for the rest of it (the real structure is 112 bytes).
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[repr(C)]
struct StatVfs {
    f_bsize: u64,
    f_frsize: u64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    rest: [u64; 16],
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
extern "C" {
    fn statvfs(path: *const std::os::raw::c_char, buf: *mut StatVfs) -> i32;
}

/// The bytes a process without special rights can still write on the file system that holds
/// `path` (which must exist); None when the system does not say.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s = StatVfs { f_bsize: 0, f_frsize: 0, f_blocks: 0, f_bfree: 0, f_bavail: 0, rest: [0; 16] };
    // SAFETY: `p` is a valid NUL-terminated path that outlives the call; `s` is a properly
    // aligned writable buffer larger than the C structure the call fills in.
    let r = unsafe { statvfs(p.as_ptr(), &mut s) };
    (r == 0).then(|| s.f_bavail.saturating_mul(if s.f_frsize != 0 { s.f_frsize } else { s.f_bsize }))
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// The size in bytes of the file system that holds `path` (which must exist); None when the system does not say.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn total_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s = StatVfs { f_bsize: 0, f_frsize: 0, f_blocks: 0, f_bfree: 0, f_bavail: 0, rest: [0; 16] };
    // SAFETY: as in `free_bytes`: a valid NUL-terminated path and a writable buffer larger than the structure.
    let r = unsafe { statvfs(p.as_ptr(), &mut s) };
    (r == 0).then(|| s.f_blocks.saturating_mul(if s.f_frsize != 0 { s.f_frsize } else { s.f_bsize }))
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn total_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Asks the C library to give freed memory back to the system (`malloc_trim(0)`): called when a heavy run has ended, so a burst
/// does not leave the process holding what it no longer uses.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn give_memory_back() {
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: `malloc_trim` takes a number and only returns free heap pages to the kernel; it touches no memory the caller holds.
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn give_memory_back() {}

#[repr(C)]
struct RLimit {
    cur: u64,
    max: u64,
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
extern "C" {
    fn getrlimit(resource: i32, rlim: *mut RLimit) -> i32;
    fn setrlimit(resource: i32, rlim: *const RLimit) -> i32;
}

/// Raises the soft limit on open files to the hard one (the server holds a file per connection and per database); returns the
/// limit now in force, None when the system does not say.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn raise_open_files() -> Option<u64> {
    const RLIMIT_NOFILE: i32 = 7;
    let mut r = RLimit { cur: 0, max: 0 };
    // SAFETY: `r` is a properly aligned writable structure of the two numbers `getrlimit` fills in.
    if unsafe { getrlimit(RLIMIT_NOFILE, &mut r) } != 0 {
        return None;
    }
    if r.cur < r.max {
        let up = RLimit { cur: r.max, max: r.max };
        // SAFETY: `up` is a valid structure that outlives the call; a refused raise leaves the limit as it was.
        if unsafe { setrlimit(RLIMIT_NOFILE, &up) } == 0 {
            return Some(up.cur);
        }
    }
    Some(r.cur)
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn raise_open_files() -> Option<u64> {
    None
}

/// The `f_type` of `statfs` for `path` (which must exist): the kind of file system that holds it (tmpfs 0x01021994, ramfs 0x858458f6,
/// overlayfs 0x794c7630 ...); None when the system does not say.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn fs_type(path: &Path) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn statfs(path: *const std::os::raw::c_char, buf: *mut u8) -> i32;
    }
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // `struct statfs` is 120 bytes on 64-bit Linux and starts with the type as one `long`; a larger buffer is safe.
    let mut buf = [0u8; 512];
    // SAFETY: `p` is a valid NUL-terminated path that outlives the call; `buf` is a writable buffer larger than the structure the call fills.
    let r = unsafe { statfs(p.as_ptr(), buf.as_mut_ptr()) };
    (r == 0).then(|| i64::from_ne_bytes(buf[..8].try_into().expect("eight bytes")))
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn fs_type(_path: &Path) -> Option<i64> {
    None
}

extern "C" fn on_signal(_signum: i32) {
    // Only an atomic store: that is all a signal handler may safely do.
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

/// From now on SIGTERM and SIGINT only set the flag `stop_requested` reports. (The standard
/// library has no way to catch a signal.)
pub fn install_stop_signals() {
    let handler = on_signal as extern "C" fn(i32) as usize;
    // SAFETY: `signal` is given two valid signal numbers and the address of an `extern "C"`
    // function with the signature a handler needs, which touches nothing but an atomic. The
    // return values (the old handlers) are not used.
    unsafe {
        signal(SIGTERM, handler);
        signal(SIGINT, handler);
    }
}

pub fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::SeqCst)
}

/// The numeric id of a group, from the system's group file.
pub fn group_id(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/group").ok()?;
    text.lines()
        .filter_map(|l| {
            let mut p = l.split(':');
            let (n, _, g) = (p.next()?, p.next()?, p.next()?);
            (n == name).then(|| g.parse().ok()).flatten()
        })
        .next()
}

/// The numeric id of a user, from the system's password file.
pub fn user_id(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    text.lines()
        .filter_map(|l| {
            let mut p = l.split(':');
            let (n, _, u) = (p.next()?, p.next()?, p.next()?);
            (n == name).then(|| u.parse().ok()).flatten()
        })
        .next()
}

/// The effective user id of this process (0 is root), read from `/proc/self/status`.
pub fn effective_uid() -> Option<u32> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

/// Gives a file or directory to a user and a group, without following a symbolic link.
pub fn set_owner(path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))
}

/// Gives a file (a socket) to a group.
pub fn set_group(path: &Path, gid: u32) -> std::io::Result<()> {
    std::os::unix::fs::chown(path, None, Some(gid))
}
