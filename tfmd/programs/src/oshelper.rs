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
//! reports it and exits: it never runs unconfined.  Only regular files are opened, so a read cannot
//! hang on a pipe or a device.  A helper that makes a call of a foreign architecture is killed by the
//! kernel; the server then writes the audit event `os.helper.killed`.

use basic_vm::{OsPermit, OsReply, OsRequest, OsSession};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, Write};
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
            let f = OpenOptions::new().read(true).write(true).create(true).append(self.append).truncate(false).open(&self.path).map_err(describe)?;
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
            "osread" => match File::open(path) {
                Err(e) if is_missing(&e) => OsReply::Missing,
                Err(e) => OsReply::Failed(describe(e)),
                Ok(f) => match f.metadata() {
                    Err(e) => OsReply::Failed(describe(e)),
                    Ok(md) if !md.is_file() => OsReply::Failed("not a regular file".into()),
                    Ok(md) if md.len() > MAX_FILE => OsReply::Failed("the file is larger than the limit".into()),
                    Ok(_) => {
                        let mut bytes = Vec::new();
                        match f.take(MAX_FILE).read_to_end(&mut bytes) {
                            Err(e) => OsReply::Failed(describe(e)),
                            Ok(_) => match String::from_utf8(bytes) {
                                Ok(t) => OsReply::Text(t),
                                Err(_) => OsReply::Failed("the file is not valid UTF-8".into()),
                            },
                        }
                    }
                },
            },
            "oswrite" => match std::fs::metadata(path) {
                Ok(md) if !md.is_file() => OsReply::Failed("not a regular file".into()),
                _ => match std::fs::write(path, data.as_bytes()) {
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
                match File::open(&p) {
                    Ok(f) => q.reader = Some(BufReader::new(f)),
                    Err(e) => return OsReply::Failed(describe(e)),
                }
            } else {
                let mut o = OpenOptions::new();
                o.read(true).write(true);
                if append {
                    o.append(true);
                }
                if overwrite {
                    o.truncate(true);
                }
                match o.open(&p) {
                    Ok(f) => q.file = Some(f),
                    Err(e) => return OsReply::Failed(describe(e)),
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
