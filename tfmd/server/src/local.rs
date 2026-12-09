// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Local administration: while `wmv serve` owns the databases, the administration subcommands
//! (`user`, `token`, `db`, `catalog`, `query`, `lists`, `audit`, `dump`, `deploy`, `trust`,
//! `job`) do not open the files; they send the command to the running server, which carries it
//! out on the databases it already has open and answers with what the command printed.
//!
//! - The request goes to the ADMINISTRATION SOCKET (`/run/wmv/admin.sock`, mode 0600, made by
//!   the server). It is not the socket the reverse proxy is given, and the server answers
//!   `/admin/...` on no other listener: through Caddy, the loopback port or the public socket the
//!   path does not exist.
//! - The caller is identified by the kernel's record of the connecting process (SO_PEERCRED),
//!   never by anything it sends: uid 0 and the user the server runs as (`wmv`) may; anyone else
//!   is refused. Every command is logged and every audit entry it makes names
//!   `local administration, uid N` as its actor.
//!
//! Wire format of `POST /admin/run`: the body is the command name and arguments, each as a decimal
//! length, a newline and that many bytes (`cmd`, then the argument count, then the arguments), then
//! whatever follows is the command's standard input. The answer's headers `X-WebMV-Exit` and
//! `X-WebMV-Stdout-Length` frame its body: standard output, then standard error.

use api::Api;
use auth::System;
use crypto::SecretKey;
use http::{Handler, Request, Response};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The file in the data directory that names the administration socket of the server running there.
pub const DISCOVERY_FILE: &str = "wmv.admin";

/// A subcommand the server can carry out for a client.
pub type CommandFn = fn(&[Vec<u8>]) -> i32;

static COMMANDS: Mutex<Vec<(String, CommandFn)>> = Mutex::new(Vec::new());
type Contexts = HashMap<PathBuf, (Arc<System>, SecretKey)>;
static CONTEXTS: Mutex<Option<Contexts>> = Mutex::new(None);

/// Names the subcommands that may be sent to a running server (the `wmv` program registers them).
pub fn register_commands(list: &[(&str, CommandFn)]) {
    let mut c = COMMANDS.lock().unwrap_or_else(|e| e.into_inner());
    c.clear();
    c.extend(list.iter().map(|(n, f)| (n.to_string(), *f)));
}

/// The subcommands the server crate itself holds (the rest are added by the program).
pub fn builtin_commands() -> Vec<(&'static str, CommandFn)> {
    vec![
        ("user", crate::admin::run_user as CommandFn),
        ("role", crate::rolecli::run_role),
        ("token", crate::admin::run_token),
        ("oauth", crate::oauthcli::run_oauth),
        ("db", crate::admin::run_db),
        ("backup", crate::backupcli::run_backup),
        ("settings", crate::admin::run_settings),
        ("profile", crate::profilecli::run_profile),
        ("capacity", crate::admin::run_capacity),
        ("project", crate::progcli::run_project),
        ("deployment", crate::progcli::run_deployment),
        ("trust", crate::progcli::run_trust),
        ("job", crate::progcli::run_job),
    ]
}

fn canon(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Claims `dir` for the server being started: inserts the context only if no server in this process holds it, under the one lock
/// (DF-19 S1).  False: another server serves this directory and nothing was changed.
pub(crate) fn claim_context(dir: &Path, sys: Arc<System>, key: SecretKey) -> bool {
    let mut g = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    match g.get_or_insert_with(HashMap::new).entry(canon(dir)) {
        std::collections::hash_map::Entry::Occupied(_) => false,
        std::collections::hash_map::Entry::Vacant(v) => {
            v.insert((sys, key));
            true
        }
    }
}

pub(crate) fn clear_context(dir: &Path) {
    if let Some(m) = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&canon(dir));
    }
}

/// The system database and master key of the server running in this process on `dir`, if any.
pub(crate) fn context_for(dir: &Path) -> Option<(Arc<System>, SecretKey)> {
    CONTEXTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&canon(dir)).cloned())
}

/// The discovery file this server wrote: the open handle that wrote it (its inode stays pinned, so a new file at the path cannot
/// reuse it) and what it says (DF-20 W3c).
pub(crate) struct Discovery {
    file: std::fs::File,
    path: PathBuf,
    text: String,
}

impl Discovery {
    /// Removes the file only if the path still holds this very file and it still names this server's admin socket.
    pub(crate) fn remove_if_own(&self) {
        use std::os::unix::fs::MetadataExt;
        let (Ok(mine), Ok(there)) = (self.file.metadata(), std::fs::symlink_metadata(&self.path)) else { return };
        if (mine.dev(), mine.ino()) != (there.dev(), there.ino()) || !there.file_type().is_file() {
            return;
        }
        if std::fs::read_to_string(&self.path).is_ok_and(|t| t == self.text) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn write_discovery(dir: &Path, socket: &Path) -> Result<Discovery, String> {
    use std::io::Write;
    let abs = std::fs::canonicalize(socket).unwrap_or_else(|_| socket.to_path_buf());
    let p = dir.join(DISCOVERY_FILE);
    let text = format!("{}\n", abs.display());
    let fail = |e: std::io::Error| format!("{}: {}", p.display(), db::master::reason(&e));
    let mut f = std::fs::File::create(&p).map_err(fail)?;
    // the mode is set on the handle that wrote the file, not on whatever the path names by then
    use std::os::unix::fs::PermissionsExt;
    let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    f.write_all(text.as_bytes()).map_err(fail)?;
    Ok(Discovery { file: f, path: p, text })
}

pub(crate) fn remove_discovery(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(DISCOVERY_FILE));
}

// ---- the server side -------------------------------------------------------------------------------

/// Carries commands out for local clients.
pub struct Admin {
    api: Arc<Api>,
    data_dir: PathBuf,
    uids: Vec<u32>,
    /// DF-33: this server's form (installed or development), decided once here at start and read by `wmv profile set`.
    installed: bool,
}

impl Admin {
    pub fn new(api: Arc<Api>, data_dir: PathBuf, uids: Vec<u32>) -> Admin {
        let installed = crate::profilecli::server_form_at_start(&data_dir);
        Admin { api, data_dir, uids, installed }
    }

    fn handle(&self, req: &Request) -> Response {
        if req.path != "/admin/run" {
            return Response::problem(404, "route.not_found", "There is nothing at that path. The administration socket answers POST /admin/run only.");
        }
        if req.method != "POST" {
            return Response::problem(405, "route.method_not_allowed", "Use POST for this path.");
        }
        // The kernel's record of who connected; a connection with none is refused.
        let Some(uid) = req.peer_uid else {
            return Response::problem(403, "admin.denied", "The connecting user cannot be identified. Connect as root or the wmv user.");
        };
        if !self.uids.contains(&uid) {
            self.api.log("warn", "local administration refused", vec![("uid", auth::jx::n(uid as u64))]);
            return Response::problem(403, "admin.denied", &format!("User {} may not administer this server. Only root and the wmv user may.", uid));
        }
        let Some((cmd, mut args, stdin)) = parse_request(&req.body) else {
            return Response::problem(400, "admin.malformed", "The administration request is malformed. Send the command and its arguments as the wire format says.");
        };
        let found = COMMANDS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(n, _)| *n == cmd).map(|(_, f)| *f);
        let Some(f) = found else {
            return Response::problem(404, "admin.unknown_command", &format!("{} is not a command that can be sent to a running server. Run it with the server stopped, or use the API.", cmd));
        };
        // The data directory is the server's: a different one is refused, none is filled in.
        let mut i = 0;
        while i < args.len() {
            if args[i] == b"--data-dir" {
                let given = args.get(i + 1).map(|v| PathBuf::from(String::from_utf8_lossy(v).into_owned()));
                if given.as_deref().map(canon) != Some(canon(&self.data_dir)) {
                    return Response::problem(400, "admin.other_data_dir", "That data directory is not the one this server is running on. Leave out --data-dir, or name the server's own.");
                }
                args.drain(i..(i + 2).min(args.len()));
            } else {
                i += 1;
            }
        }
        if cmd != "dump" {
            args.push(b"--data-dir".to_vec());
            args.push(self.data_dir.as_os_str().as_encoded_bytes().to_vec());
        }
        self.api.log("info", "local administration", vec![("uid", auth::jx::n(uid as u64)), ("command", auth::jx::s(&cmd))]);
        oslayer::capture::begin(stdin, &format!("local administration, uid {}", uid));
        let code = catch_unwind(AssertUnwindSafe(|| api::with_current_api(&self.api, || crate::profilecli::with_server_form(self.installed, || f(&args)))));
        let (out, err) = oslayer::capture::end();
        let code = match code {
            Ok(c) => c,
            Err(_) => return Response::problem(500, "server.internal", "The command failed inside the server. Look in the server log for the reason."),
        };
        let mut body = out.clone();
        body.extend_from_slice(&err);
        Response::new(200).header("X-WebMV-Exit", &code.to_string()).header("X-WebMV-Stdout-Length", &out.len().to_string()).bytes("application/octet-stream", body)
    }
}

/// What the server hands to the HTTP layer: the API, plus the administration endpoint on the
/// administration socket and nowhere else.
pub struct Front {
    api: Arc<Api>,
    admin: Option<Admin>,
}

impl Front {
    pub fn new(api: Arc<Api>, admin: Option<Admin>) -> Front {
        Front { api, admin }
    }
}

impl Handler for Front {
    fn handle(&self, req: &Request) -> Response {
        if req.admin {
            // an answer of the administration socket carries an X-Request-Id too (a problem: also as its `instance`), and a log line
            let t0 = std::time::Instant::now();
            let resp = match &self.admin {
                Some(a) => a.handle(req),
                None => Response::problem(404, "route.not_found", "There is nothing at that path. The administration socket answers POST /admin/run only."),
            };
            // a problem was made with its id (`Response::problem`); an answer that is not one gets one here
            let have = resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-request-id")).map(|(_, v)| v.clone());
            let id = have.clone().unwrap_or_else(api::new_request_id);
            let resp = if have.is_some() { resp } else { resp.header("X-Request-Id", &id) };
            self.api.log(
                if resp.status >= 500 { "error" } else { "info" },
                "request",
                vec![
                    ("request_id", auth::jx::s(&id)),
                    ("method", auth::jx::s(&req.method)),
                    ("path", auth::jx::s(&req.path)),
                    ("route", auth::jx::s("admin")),
                    ("status", auth::jx::n(resp.status as u64)),
                    ("ms", auth::jx::n(t0.elapsed().as_millis() as u64)),
                    ("via", auth::jx::s("admin")),
                ],
            );
            return resp;
        }
        // Whatever the headers say, `/admin` does not exist on the public listeners.
        if req.path == "/admin" || req.path.starts_with("/admin/") {
            return Response::problem(404, "route.not_found", "There is no such path. The API is under /api/v1.");
        }
        self.api.handle(req)
    }

    fn protocol_error(&self, peer: &str, status: u16, code: &str) {
        self.api.protocol_error(peer, status, code)
    }
}

// ---- the wire format ---------------------------------------------------------------------------------

/// Encodes a command, its arguments and the standard input for `POST /admin/run`.
pub fn encode_request(cmd: &str, args: &[Vec<u8>], stdin: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    let put = |b: &mut Vec<u8>, x: &[u8]| {
        b.extend_from_slice(format!("{}\n", x.len()).as_bytes());
        b.extend_from_slice(x);
    };
    put(&mut b, cmd.as_bytes());
    put(&mut b, args.len().to_string().as_bytes());
    for a in args {
        put(&mut b, a);
    }
    b.extend_from_slice(stdin);
    b
}

fn parse_request(body: &[u8]) -> Option<(String, Vec<Vec<u8>>, Vec<u8>)> {
    let mut at = 0usize;
    let take = |at: &mut usize| -> Option<Vec<u8>> {
        let nl = body[*at..].iter().position(|b| *b == b'\n')?;
        let n: usize = std::str::from_utf8(&body[*at..*at + nl]).ok()?.parse().ok()?;
        let start = *at + nl + 1;
        let end = start.checked_add(n)?;
        let v = body.get(start..end)?.to_vec();
        *at = end;
        Some(v)
    };
    let cmd = String::from_utf8(take(&mut at)?).ok()?;
    let n: usize = String::from_utf8(take(&mut at)?).ok()?.parse().ok()?;
    if n > 4096 {
        return None;
    }
    let mut args = Vec::new();
    for _ in 0..n {
        args.push(take(&mut at)?);
    }
    Some((cmd, args, body[at..].to_vec()))
}

// ---- the client side ---------------------------------------------------------------------------------

/// What came back from the server.
pub struct Answer {
    pub exit: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Sends a command to the server listening on the administration socket `sock`. Err is a
/// message; `Refused` carries the server's own words (a 4xx/5xx problem).
pub enum SendError {
    /// Could not connect: no server is listening there.
    NoServer(String),
    /// The server answered no.
    Refused(String),
}

pub fn send(sock: &Path, cmd: &str, args: &[Vec<u8>], stdin: &[u8]) -> Result<Answer, SendError> {
    let mut s = UnixStream::connect(sock).map_err(|e| SendError::NoServer(format!("{}: {}", sock.display(), db::master::reason(&e))))?;
    let body = encode_request(cmd, args, stdin);
    let head = format!("POST /admin/run HTTP/1.1\r\nHost: wmv\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n", body.len());
    let refused = |m: String| SendError::Refused(m);
    s.write_all(head.as_bytes()).and_then(|_| s.write_all(&body)).map_err(|e| refused(format!("cannot send the command: {}", db::master::reason(&e))))?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| refused(format!("cannot read the answer: {}", db::master::reason(&e))))?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| refused("the server's answer is malformed".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = &raw[split + 4..];
    let status: u16 = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let header = |name: &str| head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
    if status != 200 {
        let text = String::from_utf8_lossy(body);
        let detail = text.split("\"detail\":\"").nth(1).and_then(|d| d.split('"').next()).unwrap_or("").to_string();
        return Err(refused(format!("the server refused the command (status {}): {}", status, detail)));
    }
    let exit: i32 = header("x-webmv-exit").and_then(|v| v.parse().ok()).unwrap_or(1);
    let n: usize = header("x-webmv-stdout-length").and_then(|v| v.parse().ok()).unwrap_or(0).min(body.len());
    Ok(Answer { exit, stdout: body[..n].to_vec(), stderr: body[n..].to_vec() })
}

/// Options only the client reads.
const PATH_OPTIONS: &[&str] = &["--data-dir", "--key-file", "--password-file", "--tree", "--out", "--from"];

/// Options whose value is a name or a text and is passed on exactly as typed.
const NAME_OPTIONS: &[&str] = &[
    "--db", "--user", "--hash", "--schedule", "--arg", "--file", "--name", "--display", "--reverse", "--group", "--shape", "--type", "--key", "--via", "--heading", "--description",
    "--allowed", "--regex", "--decrypt", "--printer", "--role",
];

/// The arguments as the server must receive them: a relative path means what the person at this shell meant, so it is made
/// absolute against `cwd`; a name or a text (the value of `--db`, `--user` ...) is left exactly as typed - `--db main` must
/// stay `main` even when the shell's directory holds a `main` (a project folder, say), or the server is asked for a database
/// called "/cwd/main".
pub fn absolute_paths(cmd: &str, text: &[String], cwd: &Path) -> Vec<Vec<u8>> {
    let mut sent = Vec::new();
    let mut after_path_option = false;
    let mut after_name_option = false;
    for a in text {
        let is_path = after_path_option
            || (!after_name_option
                && !a.starts_with('-')
                && Path::new(a).is_relative()
                && cwd.join(a).exists()
                // A project directory or a database file may be a plain word; elsewhere only path-like words are taken for paths.
                && (a.contains('/') || a.contains('.') || matches!(cmd, "project" | "dump")));
        after_path_option = PATH_OPTIONS.contains(&a.as_str());
        after_name_option = NAME_OPTIONS.contains(&a.as_str());
        if is_path && Path::new(a).is_relative() {
            sent.push(cwd.join(a).into_os_string().into_encoded_bytes());
        } else {
            sent.push(a.clone().into_bytes());
        }
    }
    sent
}

/// The administration socket of the server running on one of the directories in `dirs`: the one
/// the data directory's discovery file names.
fn discover(dirs: &[PathBuf]) -> Option<PathBuf> {
    for d in dirs {
        if let Ok(t) = std::fs::read_to_string(d.join(DISCOVERY_FILE)) {
            let p = PathBuf::from(t.trim());
            if !p.as_os_str().is_empty() {
                return Some(p);
            }
        }
    }
    None
}

/// Runs a subcommand the way a person at a shell wants: through the running server when there is
/// one, directly on the files when there is not. `--socket PATH` names the administration socket
/// (else the data directory's discovery file does) and is not passed on.
pub fn run_or_send(cmd: &str, direct: CommandFn, raw: &[Vec<u8>]) -> i32 {
    let mut args = Vec::new();
    let mut socket: Option<PathBuf> = None;
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b"--socket" {
            match raw.get(i + 1) {
                Some(v) => socket = Some(PathBuf::from(String::from_utf8_lossy(v).into_owned())),
                None => {
                    oslayer::errln!("wmv {}: --socket needs a path", cmd);
                    return 1;
                }
            }
            i += 2;
        } else {
            args.push(raw[i].clone());
            i += 1;
        }
    }
    // The directories a server might own: --data-dir, else the default, and the places the
    // arguments point at (`dump` names a database file).
    let text: Vec<String> = args.iter().map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let mut dirs = Vec::new();
    match text.iter().position(|a| a == "--data-dir").and_then(|p| text.get(p + 1)) {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => dirs.push(PathBuf::from(crate::DEFAULT_DATA_DIR)),
    }
    for a in &text {
        if !a.starts_with('-') && a.contains('/') {
            if let Some(p) = Path::new(a).parent() {
                dirs.push(p.to_path_buf());
            }
        }
    }
    let explicit = socket.is_some();
    let Some(sock) = socket.or_else(|| discover(&dirs)) else {
        return direct(&args);
    };
    // Relative paths mean what the person at this shell meant, not what the server's directory has.
    let cwd = std::env::current_dir().unwrap_or_default();
    let sent = absolute_paths(cmd, &text, &cwd);
    let mut stdin = Vec::new();
    if text.iter().any(|a| a == "--password-stdin") {
        let _ = std::io::stdin().lock().read_to_end(&mut stdin);
    }
    match send(&sock, cmd, &sent, &stdin) {
        Ok(a) => {
            oslayer::capture::write_out_bytes(&a.stdout);
            oslayer::capture::write_err_bytes(&a.stderr);
            a.exit
        }
        // No server behind the socket (a stale file, or it stopped): the files are free.
        Err(SendError::NoServer(_)) if !explicit => direct(&args),
        Err(SendError::NoServer(m)) | Err(SendError::Refused(m)) => {
            oslayer::errln!("wmv {}: {}", cmd, m);
            1
        }
    }
}
