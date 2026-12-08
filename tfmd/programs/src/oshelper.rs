// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The out-of-process helper (BASIC design section 10).  Sequential files and OSREAD / OSWRITE /
//! OSDELETE run in `wmv os-helper`, a separate process spawned for one run and one approved
//! program, speaking one JSON line each way over its standard input and output.
//!
//! The helper starts as an ordinary, single-threaded process with an empty environment.  Before it
//! reads its configuration it checks its standard descriptors (input and output must be pipes, error a
//! pipe, a file or /dev/null).  It then closes every inherited descriptor, refuses core dumps, changes
//! to the first approved path and confines itself (`oslayer::confine`): Landlock limits the files to
//! the approved paths (it cannot open the data directory, the master key, `/proc/<server>/mem` or
//! anything else outside them) and, where the kernel has them, TCP, abstract Unix sockets and signals
//! to other domains; a system-call filter (seccomp) answers "not permitted" to every socket call,
//! `io_uring`, the `ptrace` family, `pidfd_getfd` and `execve`, so it cannot reach the server's
//! administration socket nor run a program.  If the kernel offers no Landlock or no seccomp the helper
//! reports it and exits: it never runs unconfined.  A helper that makes a call of a foreign
//! architecture is killed by the kernel; the server then writes the audit event `os.helper.killed`.
//!
//! Only regular files are opened (DF-26).  Every file the helper opens for a program goes through
//! `open_regular`: the path is checked first (`std::fs::metadata`, links followed, so a known pipe,
//! socket, device or directory is refused without being opened); the file is then opened with
//! `O_NONBLOCK | O_NOCTTY` and never `O_TRUNC`, so an open cannot wait for a peer or a lease; and the
//! decision is taken on the OPENED descriptor (`fstat`), which closes the window between the check and
//! the open.  A write that replaces a file truncates only after that decision.  Symbolic links are
//! followed (Landlock judges the resolved file).  `O_NONBLOCK` stays set: it has no effect on a regular
//! file.  So a read cannot hang on a pipe, a socket or a device; it is not a promise about every
//! pseudo-file the kernel shows as regular.  The size limit is kept exactly: a read takes at most the
//! limit plus one byte.  OSDELETE keeps its check-then-remove: a swap in that window removes only a name
//! inside the approved folder and never blocks.  Accepted: a pipe swapped in between the check and a
//! read-write open is opened (Linux lets that open succeed) and then refused, which wakes a peer
//! blocked in its own open of that pipe.

use basic_vm::{OsPermit, OsReply, OsRequest, OsSession};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;
use text::json::{self, Json};

/// The longest a call to the helper may take before the helper is killed.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest file OSREAD returns, and the longest line READSEQ returns.
const MAX_FILE: u64 = limits::OS_FILE_BYTES;
const MAX_LINE: usize = limits::OS_LINE_BYTES;
const MAX_HANDLES: usize = limits::OS_HANDLES;

fn s(x: &str) -> Json {
    Json::Str(x.to_string())
}

fn encode_request(r: &OsRequest) -> String {
    Json::Obj(vec![
        ("op".into(), s(r.op)),
        ("path".into(), s(&r.path)),
        ("data".into(), s(&r.data)),
        ("handle".into(), Json::Num(r.handle.to_string())),
        ("mode".into(), Json::Num(r.mode.to_string())),
    ])
    .to_text()
}

fn get_str<'a>(j: &'a Json, k: &str) -> &'a str {
    match j {
        Json::Obj(m) => match m.iter().find(|(x, _)| x == k) {
            Some((_, Json::Str(v))) => v,
            _ => "",
        },
        _ => "",
    }
}

fn get_num(j: &Json, k: &str) -> u64 {
    match j {
        Json::Obj(m) => match m.iter().find(|(x, _)| x == k) {
            Some((_, Json::Num(v))) => v.parse().unwrap_or(0),
            _ => 0,
        },
        _ => 0,
    }
}

fn encode_reply(r: &OsReply) -> String {
    let items: Vec<(String, Json)> = match r {
        OsReply::Ok => vec![("r".into(), s("ok"))],
        OsReply::Handle { handle, existed } => vec![("r".into(), s("handle")), ("h".into(), Json::Num(handle.to_string())), ("existed".into(), Json::Bool(*existed))],
        OsReply::Text(t) => vec![("r".into(), s("text")), ("t".into(), s(t))],
        OsReply::Missing => vec![("r".into(), s("missing"))],
        OsReply::Failed(m) => vec![("r".into(), s("failed")), ("m".into(), s(m))],
    };
    Json::Obj(items).to_text()
}

fn decode_reply(line: &str) -> Result<OsReply, String> {
    let j = json::parse(line).map_err(|e| format!("the helper's answer is not JSON: {}", e))?;
    Ok(match get_str(&j, "r") {
        "ok" | "ready" => OsReply::Ok,
        "handle" => OsReply::Handle { handle: get_num(&j, "h") as u32, existed: matches!(&j, Json::Obj(m) if m.iter().any(|(k, v)| k == "existed" && *v == Json::Bool(true))) },
        "text" => OsReply::Text(get_str(&j, "t").to_string()),
        "missing" => OsReply::Missing,
        "failed" => OsReply::Failed(get_str(&j, "m").to_string()),
        other => return Err(format!("the helper's answer {:?} is not understood", other)),
    })
}

// ---------------------------------------------------------------------------------- the client

/// The server's end: the child process of one approved program for one run.
pub struct HelperClient {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Result<String, String>>,
    /// Called once when the helper is seen to have ended by SIGSYS (the system-call filter killed it): the server's audit event.
    on_killed: Option<Box<dyn FnOnce() + Send>>,
}

/// The signal a seccomp kill arrives as.
const SIGSYS: i32 = 31;

/// Starts `exe os-helper`, confined to the permit's paths, and waits until it says it is.  `on_killed` is called once if the helper
/// ends by SIGSYS.
pub fn spawn(exe: &Path, permit: &OsPermit, on_killed: Option<Box<dyn FnOnce() + Send>>) -> Result<Box<dyn OsSession>, String> {
    let mut child = Command::new(exe)
        .arg("os-helper")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {}: {}", exe.display(), e))?;
    let stdin = child.stdin.take().ok_or("no pipe to the helper")?;
    let stdout = child.stdout.take().ok_or("no pipe from the helper")?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            match r.read_line(&mut line) {
                Ok(0) => {
                    let _ = tx.send(Err("the helper process ended".to_string()));
                    return;
                }
                Ok(_) => {
                    if tx.send(Ok(line.trim_end().to_string())).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    return;
                }
            }
        }
    });
    let mut c = HelperClient { child, stdin, rx, on_killed };
    let cfg = Json::Obj(vec![(
        "paths".into(),
        Json::Arr(permit.paths.iter().map(|(p, w)| Json::Obj(vec![("path".into(), s(p)), ("write".into(), Json::Bool(*w))])).collect()),
    )])
    .to_text();
    c.send_line(&cfg)?;
    match c.recv(START_TIMEOUT)? {
        OsReply::Ok => Ok(Box::new(c)),
        OsReply::Failed(m) => Err(m),
        other => Err(format!("the helper started with {:?}", other)),
    }
}

impl HelperClient {
    fn send_line(&mut self, line: &str) -> Result<(), String> {
        let r = self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.write_all(b"\n")).and_then(|_| self.stdin.flush());
        if r.is_err() {
            self.note_end();
        }
        r.map_err(|e| format!("cannot write to the helper: {}", e))
    }

    /// The helper's pipe closed: if it ended by SIGSYS (killed by the system-call filter), say so once to the server's audit.
    fn note_end(&mut self) {
        if self.on_killed.is_none() {
            return;
        }
        for _ in 0..20 {
            match self.child.try_wait() {
                Ok(Some(st)) => {
                    use std::os::unix::process::ExitStatusExt;
                    if st.signal() == Some(SIGSYS) {
                        if let Some(f) = self.on_killed.take() {
                            f();
                        }
                    }
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return,
            }
        }
    }

    fn recv(&mut self, wait: Duration) -> Result<OsReply, String> {
        match self.rx.recv_timeout(wait) {
            Ok(Ok(line)) => decode_reply(&line),
            Ok(Err(e)) => {
                self.note_end();
                Err(e)
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = self.child.kill();
                Err("the helper did not answer in time and was stopped".into())
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.note_end();
                Err("the helper process ended".into())
            }
        }
    }
}

impl OsSession for HelperClient {
    fn call(&mut self, req: &OsRequest) -> Result<OsReply, String> {
        self.send_line(&encode_request(req))?;
        self.recv(CALL_TIMEOUT)
    }
}

impl Drop for HelperClient {
    fn drop(&mut self) {
        use std::os::unix::process::ExitStatusExt;
        let _ = self.child.kill();
        // a child already ended keeps its status (SIGKILL to a dead child changes nothing; std caches a reaped status), so a helper
        // the filter killed between calls, or while the server waited, is still seen here
        if let Ok(st) = self.child.wait() {
            if st.signal() == Some(SIGSYS) {
                if let Some(f) = self.on_killed.take() {
                    f();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------- the helper

struct Seq {
    path: PathBuf,
    file: Option<File>,
    reader: Option<BufReader<File>>,
    readonly: bool,
    append: bool,
}

impl Seq {
    fn read_line(&mut self) -> Result<Option<String>, String> {
        let mut buf: Vec<u8> = Vec::new();
        if let Some(r) = self.reader.as_mut() {
            let mut limited = r.by_ref().take(MAX_LINE as u64 + 1);
            let n = limited.read_until(b'\n', &mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
            }
        } else if let Some(f) = self.file.as_mut() {
            // read and write share one position, so read byte by byte (no read-ahead to lose)
            let mut one = [0u8; 1];
            loop {
                let n = f.read(&mut one).map_err(|e| e.to_string())?;
                if n == 0 {
                    if buf.is_empty() {
                        return Ok(None);
                    }
                    break;
                }
                buf.push(one[0]);
                if one[0] == b'\n' || buf.len() > MAX_LINE {
                    break;
                }
            }
        } else {
            return Ok(None); // not created yet: nothing to read
        }
        if buf.len() > MAX_LINE {
            return Err("the line is longer than the limit".into());
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        }
        String::from_utf8(buf).map(Some).map_err(|_| "the line is not valid UTF-8".to_string())
    }

    fn writer(&mut self) -> Result<&mut File, String> {
        if self.readonly {
            return Err("the file was opened READONLY".into());
        }
        if self.file.is_none() {
            let f = open_regular(&self.path, How { read: true, write: true, create: true, append: self.append }).map_err(Open::text)?;
            self.file = Some(f);
        }
        Ok(self.file.as_mut().expect("just opened"))
    }
}

/// An I/O error as the program sees it: the reason, never the path of the helper's own files.
fn describe(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "permission denied: the path is outside what an administrator approved for this program".to_string(),
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        _ => e.to_string(),
    }
}

struct Helper {
    handles: HashMap<u32, Seq>,
    next: u32,
}

fn is_missing(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}

// Linux values, the same on x86-64 and aarch64 (asm-generic/fcntl.h, errno-base.h); declared here so the product needs no libc crate.
/// Open without waiting for a peer or a lease; left set afterwards (no effect on a regular file).
const O_NONBLOCK: i32 = 0o4000;
/// Never make the opened file this process's controlling terminal.
const O_NOCTTY: i32 = 0o400;
const ENXIO: i32 = 6;
const EAGAIN: i32 = 11; // EWOULDBLOCK is the same number
const ENODEV: i32 = 19;
const EISDIR: i32 = 21;

const NOT_REGULAR: &str = "not a regular file";
const IN_USE: &str = "the file is in use by another program; try again later";
const TOO_BIG: &str = "the file is larger than the limit";
/// The reply to APPEND with OVERWRITE, the product's own words (they were std's until DF-26).
const APPEND_AND_OVERWRITE: &str = "append and truncate cannot both be enabled";

/// How a file is opened; never truncating (the caller truncates after the decision, R6).
#[derive(Clone, Copy)]
struct How {
    read: bool,
    write: bool,
    create: bool,
    append: bool,
}

/// Why an open did not give a file.
enum Open {
    /// The path does not exist.
    Missing,
    Failed(String),
}

impl Open {
    fn text(self) -> String {
        match self {
            Open::Missing => describe(std::io::Error::from(std::io::ErrorKind::NotFound)),
            Open::Failed(m) => m,
        }
    }

    fn reply(self) -> OsReply {
        OsReply::Failed(self.text())
    }
}

/// The inner step: open without O_TRUNC, with O_NONBLOCK and O_NOCTTY, then decide on the opened descriptor.
fn open_regular_inner(path: &Path, how: How) -> Result<File, Open> {
    let mut o = OpenOptions::new();
    o.read(how.read).write(how.write).create(how.create).append(how.append).truncate(false).custom_flags(O_NONBLOCK | O_NOCTTY);
    let f = match o.open(path) {
        Ok(f) => f,
        Err(e) => {
            return Err(match e.raw_os_error() {
                Some(ENXIO) | Some(ENODEV) | Some(EISDIR) => Open::Failed(NOT_REGULAR.into()),
                Some(EAGAIN) => Open::Failed(IN_USE.into()),
                _ if is_missing(&e) => Open::Missing,
                _ => Open::Failed(describe(e)),
            })
        }
    };
    match f.metadata() {
        Ok(md) if md.is_file() => Ok(f),
        Ok(_) => Err(Open::Failed(NOT_REGULAR.into())), // dropped here: closed, nothing written or truncated
        Err(e) => Err(Open::Failed(describe(e))),
    }
}

/// The one opener of every file a program names: the path check (a known non-regular file is refused without being opened;
/// any other metadata error is left for the open to report), then the inner step.
fn open_regular(path: &Path, how: How) -> Result<File, Open> {
    if let Ok(md) = std::fs::metadata(path) {
        if !md.is_file() {
            return Err(Open::Failed(NOT_REGULAR.into()));
        }
    }
    open_regular_inner(path, how)
}

/// Reads at most `max` bytes; one more byte than that means the source is longer than the limit.
fn read_capped(r: impl Read, max: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    r.take(max + 1).read_to_end(&mut bytes).map_err(describe)?;
    if bytes.len() as u64 > max {
        return Err(TOO_BIG.into());
    }
    Ok(bytes)
}

impl Helper {
    fn handle(&mut self, op: &str, path: &str, data: &str, h: u32, mode: u8) -> OsReply {
        match op {
            "openseq" => self.open(path, mode),
            "readseq" => match self.handles.get_mut(&h) {
                None => OsReply::Failed("not an open sequential file".into()),
                Some(q) => match q.read_line() {
                    Ok(Some(l)) => OsReply::Text(l),
                    Ok(None) => OsReply::Missing,
                    Err(e) => OsReply::Failed(e),
                },
            },
            "writeseq" | "writeseqf" | "writeblk" => match self.handles.get_mut(&h) {
                None => OsReply::Failed("not an open sequential file".into()),
                Some(q) => match q.writer() {
                    Err(e) => OsReply::Failed(e),
                    Ok(f) => {
                        let mut line = data.as_bytes().to_vec();
                        if op != "writeblk" {
                            line.push(b'\n');
                        }
                        match f.write_all(&line).and_then(|_| if op == "writeseqf" { f.flush() } else { Ok(()) }) {
                            Ok(()) => OsReply::Ok,
                            Err(e) => OsReply::Failed(describe(e)),
                        }
                    }
                },
            },
            "weofseq" => match self.handles.get_mut(&h) {
                None => OsReply::Failed("not an open sequential file".into()),
                Some(q) => match q.writer() {
                    Err(e) => OsReply::Failed(e),
                    Ok(f) => match f.stream_position().and_then(|p| f.set_len(p)) {
                        Ok(()) => OsReply::Ok,
                        Err(e) => OsReply::Failed(describe(e)),
                    },
                },
            },
            "closeseq" => {
                self.handles.remove(&h);
                OsReply::Ok
            }
            "osread" => match open_regular(Path::new(path), How { read: true, write: false, create: false, append: false }) {
                Err(Open::Missing) => OsReply::Missing,
                Err(e) => e.reply(),
                Ok(f) => match f.metadata() {
                    Err(e) => OsReply::Failed(describe(e)),
                    Ok(md) if md.len() > MAX_FILE => OsReply::Failed(TOO_BIG.into()),
                    Ok(_) => match read_capped(f, MAX_FILE) {
                        Err(m) => OsReply::Failed(m),
                        Ok(bytes) => match String::from_utf8(bytes) {
                            Ok(t) => OsReply::Text(t),
                            Err(_) => OsReply::Failed("the file is not valid UTF-8".into()),
                        },
                    },
                },
            },
            "oswrite" => match open_regular(Path::new(path), How { read: false, write: true, create: true, append: false }) {
                Err(e) => e.reply(),
                Ok(mut f) => match f.set_len(0).and_then(|_| f.write_all(data.as_bytes())) {
                    Ok(()) => OsReply::Ok,
                    Err(e) => OsReply::Failed(describe(e)),
                },
            },
            "osdelete" => match std::fs::metadata(path) {
                Ok(md) if !md.is_file() => OsReply::Failed("not a regular file".into()),
                _ => match std::fs::remove_file(path) {
                    Ok(()) => OsReply::Ok,
                    Err(e) if is_missing(&e) => OsReply::Missing,
                    Err(e) => OsReply::Failed(describe(e)),
                },
            },
            other => OsReply::Failed(format!("the helper does not do {:?}", other)),
        }
    }

    fn open(&mut self, path: &str, mode: u8) -> OsReply {
        let (append, overwrite, readonly, creating) = (mode & 1 != 0, mode & 2 != 0, mode & 4 != 0, mode & 8 != 0);
        if self.handles.len() >= MAX_HANDLES {
            return OsReply::Failed("too many files are open".into());
        }
        let p = PathBuf::from(path);
        let existed = match std::fs::metadata(&p) {
            Ok(md) => {
                if !md.is_file() {
                    return OsReply::Failed("not a regular file".into());
                }
                true
            }
            Err(e) if is_missing(&e) => false,
            Err(e) => return OsReply::Failed(describe(e)),
        };
        let mut q = Seq { path: p.clone(), file: None, reader: None, readonly, append };
        if existed {
            if readonly {
                // READONLY with OVERWRITE never truncates
                match open_regular(&p, How { read: true, write: false, create: false, append: false }) {
                    Ok(f) => q.reader = Some(BufReader::new(f)),
                    Err(e) => return e.reply(),
                }
            } else {
                if append && overwrite {
                    return OsReply::Failed(APPEND_AND_OVERWRITE.into());
                }
                match open_regular(&p, How { read: true, write: true, create: false, append }) {
                    Ok(f) => {
                        if overwrite {
                            // after the decision on the opened file, never at the open
                            if let Err(e) = f.set_len(0) {
                                return OsReply::Failed(describe(e));
                            }
                        }
                        q.file = Some(f);
                    }
                    Err(e) => return e.reply(),
                }
            }
        } else if readonly {
            return OsReply::Missing;
        } else if creating {
            if let Err(e) = q.writer() {
                return OsReply::Failed(e);
            }
        }
        let id = self.next;
        self.next += 1;
        self.handles.insert(id, q);
        OsReply::Handle { handle: id, existed: existed || creating }
    }
}

fn say(out: &mut impl Write, r: &OsReply) -> bool {
    out.write_all(encode_reply(r).as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush()).is_ok()
}

/// `wmv os-helper`: confine, then serve requests until the server closes the pipe.
pub fn run_helper(_args: &[Vec<u8>]) -> i32 {
    // FIRST, before anything is read: what the helper was given as its standard descriptors (a terminal or a socket there is a way out)
    if let Err(m) = oslayer::confine::check_standard_fds() {
        say(&mut std::io::stdout(), &OsReply::Failed(m.clone()));
        let _ = writeln!(std::io::stderr(), "{}", m);
        return 3;
    }
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    let mut first = String::new();
    if input.read_line(&mut first).unwrap_or(0) == 0 {
        return 2;
    }
    let cfg = match json::parse(first.trim()) {
        Ok(j) => j,
        Err(_) => {
            say(&mut out, &OsReply::Failed("the helper was given no configuration".into()));
            return 2;
        }
    };
    let mut paths: Vec<(PathBuf, bool)> = Vec::new();
    if let Json::Obj(m) = &cfg {
        if let Some((_, Json::Arr(list))) = m.iter().find(|(k, _)| k == "paths") {
            for p in list {
                let w = matches!(p, Json::Obj(m) if m.iter().any(|(k, v)| k == "write" && *v == Json::Bool(true)));
                paths.push((PathBuf::from(get_str(p, "path")), w));
            }
        }
    }
    // a working directory inside the approved area, so relative paths mean something
    if let Some((first_path, _)) = paths.first() {
        let _ = std::env::set_current_dir(if first_path.is_dir() { first_path.clone() } else { first_path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/")) });
    }
    oslayer::confine::set_undumpable();
    oslayer::confine::close_inherited_fds();
    if let Err(e) = oslayer::confine::confine(&paths) {
        say(&mut out, &OsReply::Failed(e));
        return 3;
    }
    if !say(&mut out, &OsReply::Ok) {
        return 2;
    }
    let mut h = Helper { handles: HashMap::new(), next: 1 };
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return 0,
            Ok(_) => {}
        }
        let reply = match json::parse(line.trim()) {
            Err(_) => OsReply::Failed("the request is not JSON".into()),
            Ok(j) => h.handle(get_str(&j, "op"), get_str(&j, "path"), get_str(&j, "data"), get_num(&j, "handle") as u32, get_num(&j, "mode") as u8),
        };
        if !say(&mut out, &reply) {
            return 2;
        }
    }
}

// DF-26: the helper called directly, unconfined.  Every op runs in a thread whose answer is awaited for 5 s, so a regression fails
// instead of hanging the test run.
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, FileTypeExt};
    use std::os::unix::io::AsRawFd;
    use std::process::Command;

    extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        fn signal(sig: i32, handler: usize) -> usize;
    }
    const F_SETLEASE: i32 = 1024;
    const F_RDLCK: i32 = 0;
    const SIGIO: i32 = 29;
    const SIG_IGN: usize = 1;

    /// Runs `f` in a thread and waits at most 5 s for its answer.
    fn timed<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(5)).expect("the call did not answer within 5 s")
    }

    fn new_helper() -> Helper {
        Helper { handles: HashMap::new(), next: 1 }
    }

    fn op(name: &'static str, path: &Path, data: &'static str, mode: u8) -> OsReply {
        let p = path.to_str().unwrap().to_string();
        timed(move || new_helper().handle(name, &p, data, 0, mode))
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wmv-df26-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn make_fifo(p: &Path) {
        let c = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
        // SAFETY: `c` is a valid NUL-terminated path that outlives the call; mkfifo only reads it.
        assert_eq!(unsafe { mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
    }

    fn still_fifo(p: &Path) {
        assert!(std::fs::symlink_metadata(p).unwrap().file_type().is_fifo(), "the FIFO is still a FIFO");
    }

    fn refused() -> OsReply {
        OsReply::Failed(NOT_REGULAR.into())
    }

    /// Every op of the helper on `p`, each of which must answer "not a regular file".
    fn every_op_refuses(p: &Path) {
        assert_eq!(op("osread", p, "", 0), refused(), "osread");
        assert_eq!(op("oswrite", p, "x", 0), refused(), "oswrite");
        for (mode, what) in [(4u8, "read-only"), (0, "read-write"), (2, "overwrite"), (1, "append"), (3, "append and overwrite"), (8, "create")] {
            assert_eq!(op("openseq", p, "", mode), refused(), "sequential {}", what);
        }
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    fn handle_of(r: OsReply) -> u32 {
        match r {
            OsReply::Handle { handle, .. } => handle,
            other => panic!("wanted a handle, got {:?}", other),
        }
    }

    #[test]
    fn t1_fifo_is_refused_at_once() {
        let d = scratch("t1");
        let p = d.join("pipe");
        make_fifo(&p);
        every_op_refuses(&p);
        still_fifo(&p);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t2_directory_is_refused() {
        let d = scratch("t2");
        every_op_refuses(&d);
        assert!(d.is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t3_regular_file_as_before() {
        let d = scratch("t3");
        let p = d.join("f.txt");
        let ps = p.to_str().unwrap().to_string();
        std::fs::write(&p, "hello world").unwrap();
        assert_eq!(op("osread", &p, "", 0), OsReply::Text("hello world".into()));
        assert_eq!(op("oswrite", &p, "abc", 0), OsReply::Ok);
        assert_eq!(read(&p), "abc");
        // overwrite: emptied, then the program's lines
        std::fs::write(&p, "one\ntwo\nthree\n").unwrap();
        let q = ps.clone();
        let r = timed(move || {
            let mut h = new_helper();
            let id = handle_of(h.handle("openseq", &q, "", 0, 2));
            assert_eq!(h.handle("writeseq", "", "new", id, 0), OsReply::Ok);
            h.handle("closeseq", "", "", id, 0)
        });
        assert_eq!(r, OsReply::Ok);
        assert_eq!(read(&p), "new\n");
        // append: kept and added
        let q = ps.clone();
        timed(move || {
            let mut h = new_helper();
            let id = handle_of(h.handle("openseq", &q, "", 0, 1));
            assert_eq!(h.handle("writeseq", "", "more", id, 0), OsReply::Ok);
            h.handle("closeseq", "", "", id, 0)
        });
        assert_eq!(read(&p), "new\nmore\n");
        // append with overwrite: today's reply, the file untouched
        assert_eq!(op("openseq", &p, "", 3), OsReply::Failed("append and truncate cannot both be enabled".into()));
        assert_eq!(read(&p), "new\nmore\n");
        // read-only with overwrite never truncates
        let q = ps.clone();
        let first = timed(move || {
            let mut h = new_helper();
            let id = handle_of(h.handle("openseq", &q, "", 0, 6));
            h.handle("readseq", "", "", id, 0)
        });
        assert_eq!(first, OsReply::Text("new".into()));
        assert_eq!(read(&p), "new\nmore\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t4_symlinks() {
        let d = scratch("t4");
        let target = d.join("target.txt");
        std::fs::write(&target, "linked").unwrap();
        let link = d.join("link");
        symlink(&target, &link).unwrap();
        assert_eq!(op("osread", &link, "", 0), OsReply::Text("linked".into()));
        assert_eq!(op("oswrite", &link, "changed", 0), OsReply::Ok);
        assert_eq!(read(&target), "changed");
        let fifo = d.join("pipe");
        make_fifo(&fifo);
        let flink = d.join("flink");
        symlink(&fifo, &flink).unwrap();
        assert_eq!(op("osread", &flink, "", 0), refused());
        assert_eq!(op("oswrite", &flink, "x", 0), refused());
        still_fifo(&fifo);
        let made = d.join("made.txt");
        let dangling = d.join("dangling");
        symlink(&made, &dangling).unwrap();
        assert!(!made.exists());
        assert_eq!(op("oswrite", &dangling, "new", 0), OsReply::Ok);
        assert_eq!(read(&made), "new");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t5_missing_file() {
        let d = scratch("t5");
        let p = d.join("none.txt");
        assert_eq!(op("osread", &p, "", 0), OsReply::Missing);
        assert_eq!(op("openseq", &p, "", 4), OsReply::Missing);
        assert!(!p.exists());
        assert!(matches!(op("openseq", &p, "", 8), OsReply::Handle { existed: true, .. }));
        assert!(p.is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t6_dev_null() {
        let p = Path::new("/dev/null");
        assert_eq!(op("osread", p, "", 0), refused());
        assert_eq!(op("oswrite", p, "x", 0), refused());
        assert_eq!(op("openseq", p, "", 4), refused());
        assert_eq!(op("openseq", p, "", 0), refused());
    }

    #[test]
    fn t7_socket_file() {
        // a short path: sun_path holds 108 bytes
        let p = std::env::temp_dir().join(format!("w26-{}.s", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = std::os::unix::net::UnixListener::bind(&p).expect("bind a socket file");
        every_op_refuses(&p);
        assert!(std::fs::symlink_metadata(&p).unwrap().file_type().is_socket());
        drop(l);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn t8_the_inner_step_decides_on_the_descriptor() {
        let d = scratch("t8");
        let p = d.join("pipe");
        make_fifo(&p);
        for (how, what) in [
            (How { read: true, write: false, create: false, append: false }, "read"),
            (How { read: true, write: true, create: false, append: false }, "read-write"),
            (How { read: false, write: true, create: false, append: false }, "write, no reader"),
        ] {
            let q = p.clone();
            match timed(move || open_regular_inner(&q, how)) {
                Err(Open::Failed(m)) => assert_eq!(m, NOT_REGULAR, "{}", what),
                _ => panic!("{}: a FIFO was not refused", what),
            }
        }
        still_fifo(&p);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn t9_the_cap_is_exercised() {
        let longer = read_capped(std::io::repeat(b'a').take(MAX_FILE + 1), MAX_FILE);
        assert_eq!(longer, Err(TOO_BIG.to_string()));
        let exact = read_capped(std::io::repeat(b'a').take(MAX_FILE), MAX_FILE).unwrap();
        assert_eq!(exact.len() as u64, MAX_FILE);
        assert_eq!(read_capped(&b"abcdef"[..], 5), Err(TOO_BIG.to_string()));
        assert_eq!(read_capped(&b"abcde"[..], 5), Ok(b"abcde".to_vec()));
    }

    /// The child of T10: takes a read lease on the file named in the environment, says so, and waits for its input to close.
    #[test]
    fn df26_lease_child() {
        let Ok(path) = std::env::var("WMV_DF26_LEASE_FILE") else { return };
        let f = File::open(&path).unwrap();
        // SAFETY: signal and fcntl are called with plain integers on a descriptor this process owns; SIGIO is ignored so the lease
        // break does not end the child.
        let rc = unsafe {
            signal(SIGIO, SIG_IGN);
            fcntl(f.as_raw_fd(), F_SETLEASE, F_RDLCK)
        };
        if rc != 0 {
            println!("WMV-DF26 nolease {}", std::io::Error::last_os_error());
        } else {
            println!("WMV-DF26 ready");
        }
        let _ = std::io::stdout().flush();
        let mut sink = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut sink);
    }

    #[test]
    fn t10_a_lease_is_reported_not_waited_on() {
        let d = scratch("t10");
        let p = d.join("leased.txt");
        std::fs::write(&p, "held").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["df26_lease_child", "--nocapture", "--test-threads=1"])
            .env("WMV_DF26_LEASE_FILE", &p)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                // the harness prints "test NAME ... " first on the same line
                if let Some(at) = line.find("WMV-DF26") {
                    let _ = tx.send(line[at..].to_string());
                    return;
                }
            }
            let _ = tx.send("WMV-DF26 child ended".to_string());
        });
        let said = rx.recv_timeout(Duration::from_secs(20)).expect("the child did not report");
        if said == "WMV-DF26 ready" {
            assert_eq!(op("oswrite", &p, "x", 0), OsReply::Failed(IN_USE.into()));
            assert_eq!(read(&p), "held");
        } else {
            println!("t10 SKIPPED: a lease cannot be taken here ({})", said);
        }
        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&d);
    }
}
