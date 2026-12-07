// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-24 (S7 a-e, h; F8-F10) and the old Profiles P1 C6: what the confined os-helper process can and cannot do.  A harness-less test
//! program: `main` is the PARENT, or a CHILD when the first argument is `--child` (libtest's arguments are ignored; the program reports by
//! exit code - one program, not N tests).  Every child is a plain single-threaded process started as `wmv os-helper` is: stdin and
//! stdout pipes, stderr null, then `set_undumpable`, `close_inherited_fds`, `confine` - or, as the CONTROL, nothing of it.  Each probe
//! runs unconfined first (it must succeed - a control that fails prints "not provable on this machine" and FAILS the program) and then
//! confined, where the answer must be exactly what the row says (`raw_os_error() == Some(1)`, EPERM, where a refusal is expected).
//! (c) proves "refused", not which layer refuses (the filter answers first).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn socketpair(domain: i32, ty: i32, protocol: i32, sv: *mut i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn getppid() -> i32;
    fn close(fd: i32) -> i32;
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn word(r: std::io::Result<()>) -> String {
    match r {
        Ok(()) => "ok".into(),
        Err(e) => format!("errno={}", e.raw_os_error().unwrap_or(-1)),
    }
}

fn code(r: i64) -> String {
    if r >= 0 {
        "ok".into()
    } else {
        format!("errno={}", errno())
    }
}

// ------------------------------------------------------------------------------------------------ the child

fn confine_child(allowed: &Path) -> Result<(), String> {
    oslayer::confine::set_undumpable();
    oslayer::confine::close_inherited_fds();
    oslayer::confine::confine(&[(allowed.to_path_buf(), true)])
}

/// `--child MODE PROBE ALLOWED ARG`: prints one line `RESULT word` on stdout.
fn child(args: &[String]) {
    let (mode, probe, allowed, arg) = (args[0].as_str(), args[1].as_str(), PathBuf::from(&args[2]), args[3].as_str());
    let confined = mode == "confined";
    let say = |w: String| {
        println!("RESULT {}", w);
        let _ = std::io::stdout().flush();
    };
    if probe == "fds" {
        say(match oslayer::confine::check_standard_fds() {
            Ok(()) => "ok".into(),
            Err(e) => format!("refused:{}", e),
        });
        return;
    }
    if probe == "thread" {
        // a second thread, parked, while confine runs
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let _ = rx.recv();
        });
        if confined {
            say(match confine_child(&allowed) {
                Ok(()) => "ok".into(),
                Err(e) => format!("refused:{}", e),
            });
        } else {
            say("ok".into());
        }
        let _ = tx.send(());
        let _ = t.join();
        return;
    }
    if confined {
        if let Err(e) = confine_child(&allowed) {
            say(format!("not-confined:{}", e));
            return;
        }
    }
    let w = match probe {
        "unix" => word(UnixStream::connect(arg).map(|_| ())),
        "tcp" => word(std::net::TcpStream::connect(arg).map(|_| ())),
        "socketpair" => {
            let mut sv = [0i32; 2];
            // SAFETY: `sv` is a live array of two ints, which is what socketpair writes.
            let r = unsafe { socketpair(1, 1, 0, sv.as_mut_ptr()) };
            if r == 0 {
                // SAFETY: closing the two descriptors just made.
                unsafe {
                    close(sv[0]);
                    close(sv[1]);
                }
                "ok".into()
            } else {
                format!("errno={}", errno())
            }
        }
        "uring" => {
            let mut params = [0u8; 120];
            // SAFETY: io_uring_setup reads and writes a 120-byte `io_uring_params`, which `params` provides.
            let r = unsafe { syscall(425, 4u32, params.as_mut_ptr()) };
            if r >= 0 {
                // SAFETY: closing the ring descriptor just returned.
                unsafe {
                    close(r as i32);
                }
            }
            code(r)
        }
        "execve" => word(Command::new("/bin/true").status().and_then(|s| if s.success() { Ok(()) } else { Err(std::io::Error::other("true failed")) })),
        "pidfd" => {
            let target: i32 = arg.parse().expect("a descriptor number");
            // SAFETY: pidfd_open takes a pid and flags; pidfd_getfd takes the pidfd, the target's descriptor number and flags.
            let pfd = unsafe { syscall(434, getppid() as i64, 0u32) };
            if pfd < 0 {
                format!("open-errno={}", errno())
            } else {
                // SAFETY: as above; the pidfd is the one just made.
                let r = unsafe { syscall(438, pfd, target as i64, 0u32) };
                let w = code(r);
                // SAFETY: closing the descriptors just made.
                unsafe {
                    if r >= 0 {
                        close(r as i32);
                    }
                    close(pfd as i32);
                }
                w
            }
        }
        "foreign" => {
            // getpid through the x32 table of x86-64: the filter ends the confined process (SIGSYS); unconfined the kernel answers
            #[cfg(target_arch = "x86_64")]
            {
                // SAFETY: a system-call number with the x32 bit and no arguments; getpid (39) reads no memory.
                let r = unsafe { syscall(0x4000_0000i64 | 39) };
                code(r)
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                "skip".to_string()
            }
        }
        "kill" => {
            // SAFETY: signal 0 only checks that the process could be signalled; it delivers nothing.
            let r = unsafe { kill(getppid(), 0) };
            code(r as i64)
        }
        "files" => {
            let inside = allowed.join("probe.txt");
            let ok_inside = std::fs::write(&inside, b"inside").and_then(|_| std::fs::read(&inside)).map(|b| b == b"inside").unwrap_or(false);
            let outside = match std::fs::read(arg) {
                Ok(_) => 0,
                Err(e) => e.raw_os_error().unwrap_or(-1),
            };
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            format!("inside={} outside={} stdin={}", if ok_inside { "ok" } else { "failed" }, outside, line.trim())
        }
        other => panic!("no probe {}", other),
    };
    say(w);
}

// ----------------------------------------------------------------------------------------------- the parent

fn run_child(exe: &Path, mode: &str, probe: &str, allowed: &Path, arg: &str) -> String {
    let mut c = Command::new(exe).args(["--child", mode, probe]).arg(allowed).arg(arg).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("the child starts");
    // the child may end (or be killed by the filter) before it reads stdin: a broken pipe is not an error here
    let _ = c.stdin.take().expect("stdin").write_all(b"hello\n");
    // a hung child fails the program instead of hanging it: its output is read in a thread, and this thread gives the child 10 seconds
    let mut stdout = c.stdout.take().expect("stdout");
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        match c.try_wait().expect("wait") {
            Some(st) => break st,
            None if std::time::Instant::now() >= deadline => {
                let _ = c.kill(); // std does not signal a child it has already reaped
                break c.wait().expect("wait");
            }
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let out = reader.join().unwrap_or_default();
    out.lines().find_map(|l| l.strip_prefix("RESULT ")).map(str::to_string).unwrap_or_else(|| format!("no-answer (status {})", status))
}

struct Report {
    failures: Vec<String>,
}

impl Report {
    /// One probe: the control's answer must satisfy `control`, then the confined answer must satisfy `want`.
    fn probe(&mut self, name: &str, control: &str, confined: &str, control_ok: impl Fn(&str) -> bool, want: impl Fn(&str) -> bool, want_text: &str) {
        if !control_ok(control) {
            println!("{:<34} control: {:<28} NOT PROVABLE ON THIS MACHINE (the control failed)", name, control);
            self.failures.push(format!("{}: the control failed ({})", name, control));
            return;
        }
        if want(confined) {
            println!("{:<34} control: {:<28} confined: {:<28} ok", name, control, confined);
        } else {
            println!("{:<34} control: {:<28} confined: {:<28} FAILED (wanted {})", name, control, confined, want_text);
            self.failures.push(format!("{}: confined answer {:?}, wanted {}", name, confined, want_text));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--child") {
        child(&args[1..]);
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let base = std::env::temp_dir().join(format!("wmv-probes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (allowed, elsewhere) = (base.join("allowed"), base.join("run"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let outside_file = elsewhere.join("outside.txt");
    std::fs::write(&outside_file, "outside").unwrap();
    let abi = oslayer::confine::landlock_abi();
    println!("confine_probes: Landlock ABI {:?}, architecture {}", abi, std::env::consts::ARCH);
    let mut rep = Report { failures: Vec::new() };
    let is = |w: &'static str| move |a: &str| a == w;
    let eperm = "errno=1";

    // (a) the pathname socket of the administration protocol (the old P1 C6)
    let sock = elsewhere.join("admin.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    listener.set_nonblocking(true).unwrap();
    let drain = |l: &UnixListener| loop {
        match l.accept() {
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return true,
            Err(_) => return false,
        }
    };
    let c = run_child(&exe, "control", "unix", &allowed, sock.to_str().unwrap());
    let accepted_by_control = !matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock);
    let _ = drain(&listener);
    let k = run_child(&exe, "confined", "unix", &allowed, sock.to_str().unwrap());
    let accepted_by_confined = !matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock);
    rep.probe("p1_c6 pathname Unix connect", &c, &k, |a| a == "ok" && accepted_by_control, |a| a == eperm && !accepted_by_confined, "errno=1 and nothing accepted");
    drop(listener);

    // (b) TCP, socketpair, io_uring, execve
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let (c, k) = (run_child(&exe, "control", "tcp", &allowed, &addr), run_child(&exe, "confined", "tcp", &allowed, &addr));
    rep.probe("TCP connect to 127.0.0.1", &c, &k, is("ok"), is(eperm), eperm);
    drop(tcp);
    let (c, k) = (run_child(&exe, "control", "socketpair", &allowed, "-"), run_child(&exe, "confined", "socketpair", &allowed, "-"));
    rep.probe("socketpair", &c, &k, is("ok"), is(eperm), eperm);
    let (c, k) = (run_child(&exe, "control", "uring", &allowed, "-"), run_child(&exe, "confined", "uring", &allowed, "-"));
    rep.probe("io_uring_setup", &c, &k, |a| a != eperm && !a.starts_with("no-answer"), is(eperm), eperm);
    let (c, k) = (run_child(&exe, "control", "execve", &allowed, "-"), run_child(&exe, "confined", "execve", &allowed, "-"));
    rep.probe("execve of /bin/true", &c, &k, is("ok"), is(eperm), eperm);

    // (c) pidfd_getfd of the parent's listener
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fd = std::os::unix::io::AsRawFd::as_raw_fd(&held).to_string();
    let (c, k) = (run_child(&exe, "control", "pidfd", &allowed, &fd), run_child(&exe, "confined", "pidfd", &allowed, &fd));
    rep.probe("pidfd_open + pidfd_getfd", &c, &k, is("ok"), is(eperm), eperm);
    drop(held);

    // (h) signalling the parent: scoped from Landlock ABI 6
    let (c, k) = (run_child(&exe, "control", "kill", &allowed, "-"), run_child(&exe, "confined", "kill", &allowed, "-"));
    if abi.unwrap_or(0) >= 6 {
        rep.probe("kill(getppid(), 0)", &c, &k, is("ok"), is(eperm), eperm);
    } else {
        println!("kill(getppid(), 0)                 SKIPPED: Landlock ABI {:?} is below 6, signals are not scoped (control {}, confined {})", abi, c, k);
    }

    // B-2(a): a foreign-table call (x32) ends the confined process by SIGSYS; unconfined it is not a kill
    #[cfg(target_arch = "x86_64")]
    {
        let (c, k) = (run_child(&exe, "control", "foreign", &allowed, "-"), run_child(&exe, "confined", "foreign", &allowed, "-"));
        rep.probe("x32 call (foreign table)", &c, &k, |a| a == "ok" || a.starts_with("errno="), |a| a.contains("signal: 31"), "the child ended by signal 31 (SIGSYS)");
    }
    #[cfg(not(target_arch = "x86_64"))]
    println!("x32 call (foreign table)           SKIPPED: x32 exists on x86-64 only");

    // (e) a second thread when confine runs
    let (c, k) = (run_child(&exe, "control", "thread", &allowed, "-"), run_child(&exe, "confined", "thread", &allowed, "-"));
    rep.probe("a second thread", &c, &k, is("ok"), is("refused:the helper must be confined before any thread starts"), "refused: the helper must be confined before any thread starts");

    // (d) what the helper needs still works
    let o = outside_file.to_str().unwrap();
    let (c, k) = (run_child(&exe, "control", "files", &allowed, o), run_child(&exe, "confined", "files", &allowed, o));
    rep.probe("file in the folder, stdin, stdout", &c, &k, is("inside=ok outside=0 stdin=hello"), is("inside=ok outside=13 stdin=hello"), "inside=ok outside=13 stdin=hello");

    // S8 / F5: the descriptors it is started with
    let fds = |stdin: Stdio, stdout: Stdio, stderr: Stdio| -> String {
        let mut c = Command::new(&exe).args(["--child", "control", "fds"]).arg(&allowed).arg("-").stdin(stdin).stdout(stdout).stderr(stderr).spawn().expect("child");
        let mut text = String::new();
        if let Some(mut o) = c.stdout.take() {
            let _ = o.read_to_string(&mut text);
        }
        let _ = c.wait();
        text
    };
    let pipes = fds(Stdio::piped(), Stdio::piped(), Stdio::null());
    let null_in = fds(Stdio::null(), Stdio::piped(), Stdio::null());
    let err_pipe = fds(Stdio::piped(), Stdio::piped(), Stdio::piped());
    let err_file = fds(Stdio::piped(), Stdio::piped(), Stdio::from(std::fs::File::create(base.join("err.txt")).unwrap()));
    let (mine, theirs) = UnixStream::pair().unwrap();
    let mut sock_out = Command::new(&exe).args(["--child", "control", "fds"]).arg(&allowed).arg("-").stdin(Stdio::piped()).stdout(Stdio::from(std::os::fd::OwnedFd::from(theirs))).stderr(Stdio::null()).spawn().expect("child");
    let mut on_socket = String::new();
    let _ = BufReader::new(&mine).read_line(&mut on_socket);
    let _ = sock_out.wait();
    let file_out_path = base.join("out.txt");
    let file_out = Command::new(&exe)
        .args(["--child", "control", "fds"])
        .arg(&allowed)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(std::fs::File::create(&file_out_path).unwrap()))
        .stderr(Stdio::null())
        .status()
        .map(|_| std::fs::read_to_string(&file_out_path).unwrap_or_default())
        .unwrap_or_default();
    let sentence = "refused:the helper's standard input and output must be pipes, and its error a pipe, a file or /dev/null";
    let lines = [
        ("fds: pipe, pipe, /dev/null", pipes, "RESULT ok"),
        ("fds: pipe, pipe, pipe", err_pipe, "RESULT ok"),
        ("fds: pipe, pipe, regular file", err_file, "RESULT ok"),
        ("fds: /dev/null as stdin", null_in, ""),
        ("fds: a socket as stdout", on_socket, ""),
        ("fds: a regular file as stdout", file_out, ""),
    ];
    for (name, got, want) in lines {
        let got = got.trim().to_string();
        let ok = if want.is_empty() { got == format!("RESULT {}", sentence) } else { got == want };
        if ok {
            println!("{:<34} {}", name, if want.is_empty() { "refused with the sentence  ok" } else { "accepted  ok" });
        } else {
            println!("{:<34} FAILED: got {:?}", name, got);
            rep.failures.push(format!("{}: got {:?}", name, got));
        }
    }

    let _ = std::fs::remove_dir_all(&base);
    if rep.failures.is_empty() {
        println!("confine_probes: all probes passed");
    } else {
        println!("confine_probes: FAILED");
        for f in &rep.failures {
            println!("  {}", f);
        }
        std::process::exit(1);
    }
}
