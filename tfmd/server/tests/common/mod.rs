// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The test harness: a real server on a temporary Unix socket, users seeded, and a small HTTP
//! client that speaks to it over that socket.
#![allow(dead_code)]

pub mod browser;
pub mod jschema;

use auth::jx::Get;
use auth::{Grant, Level, System};
use crypto::SecretKey;
use server::{Server, ServerConfig};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use text::json::{self, Json};

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub struct Opts {
    pub cfg: Box<dyn Fn(&mut ServerConfig)>,
    /// For a short sign-in lock (the setting's least is 15 minutes): the lock's length in milliseconds.
    pub lockout_ms: Option<u64>,
    /// The same for the admin-mode lock.
    pub elevate_lockout_ms: Option<u64>,
    /// System settings (name, value) set BEFORE the server starts, so it starts with them (the session times are read from them).
    pub settings: Vec<(&'static str, &'static str)>,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts { cfg: Box::new(|_| {}), lockout_ms: None, elevate_lockout_ms: None, settings: Vec::new() }
    }
}

pub struct Env {
    pub dir: PathBuf,
    pub master: SecretKey,
    pub server: Option<Server>,
    pub sock: PathBuf,
    pub acfg: auth::Config,
}

pub const PW: &str = "correct-horse-battery";
/// The admin password of the seeded admins (it differs from `PW`).
pub const ADMIN_PW: &str = "admin-tangerine-staple-9";

impl Env {
    pub fn new() -> Env {
        Env::with(Opts::default())
    }

    /// An environment in which developers may promote a deployment (the setting `developers_promote`
    /// of `main` is on), so a test of programs can deploy and make them live as developer dev1.
    pub fn promoting() -> Env {
        let e = Env::new();
        e.sys().set_developers_promote("main", true, "test", "local").unwrap();
        e
    }

    pub fn with(o: Opts) -> Env {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(format!("/tmp/wmv-t-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let master = SecretKey::generate();
        let cfg = auth::Config { moderate_hash: false, lockout_ms: o.lockout_ms, elevate_lockout_ms: o.elevate_lockout_ms, ..auth::Config::default() };
        let acfg = cfg.clone();
        let sys = System::create(&dir, &master, cfg).unwrap();
        for d in ["main", "other"] {
            db::Database::create(&dir.join(d), &master).unwrap();
        }
        // admin1 holds the admin role and is a developer of main; admin2 holds the admin role and
        // nothing else; dev1 and dev2 are developers of main, user1 is a user of main, nobody has no grant.
        for (name, admin) in [("admin1", true), ("admin2", true), ("dev1", false), ("dev2", false), ("user1", false), ("nobody", false)] {
            sys.add_user(name, "", PW, admin, false, "test").unwrap();
        }
        for (name, lvl) in [("admin1", Level::Developer), ("dev1", Level::Developer), ("dev2", Level::Developer), ("user1", Level::User)] {
            sys.set_grant(name, "main", Some(Grant::new(lvl)), "test").unwrap();
        }
        // The admins' second factor (fixed secrets, so tests can compute codes) and admin password.
        for name in ["admin1", "admin2"] {
            sys.set_totp(name, &secret_of(name), "test").unwrap();
            sys.set_admin_password(name, ADMIN_PW, "test").unwrap();
        }
        for (name, value) in &o.settings {
            sys.set_system_setting(name, value, "test", "local").unwrap();
        }
        let sock = dir.join("s.sock");
        let mut scfg = ServerConfig::new(&dir);
        scfg.socket = Some(sock.clone());
        scfg.admin_socket = Some(dir.join("admin.sock"));
        scfg.api.signin_per_min = 10_000;
        scfg.api.lock_wait_default_ms = 300;
        scfg.api.sse_ping = Duration::from_millis(300);
        (o.cfg)(&mut scfg);
        let server = Server::start(scfg, Arc::new(sys), master.clone()).unwrap();
        Env { dir, master, server: Some(server), sock, acfg }
    }

    pub fn sys(&self) -> &Arc<System> {
        self.server.as_ref().unwrap().system()
    }

    pub fn client(&self) -> Client {
        Client { sock: self.sock.clone(), bearer: None, cookie: None, csrf: None }
    }

    /// A token client for a user in `main` (role at most the user's own).
    /// Waits for a fresh 30-second TOTP step when fewer than 12 seconds of the current one remain,
    /// so a test that takes a code, restarts or works, and takes the "same" code again never
    /// straddles a step boundary (the cause of the flake in the replay tests).
    pub fn stable_step() {
        let left = 30_000 - (auth_now() % 30_000);
        if left < 12_000 {
            std::thread::sleep(Duration::from_millis(left + 50));
        }
    }

    pub fn token_client(&self, user: &str, role: Level) -> Client {
        self.token_client_in(user, "main", role)
    }

    /// A token client with every scope (the plain-API tests write with it).
    pub fn token_client_in(&self, user: &str, db: &str, role: Level) -> Client {
        self.token_client_scoped(user, db, role, &all_scopes())
    }

    /// Turns on what a token needs, as an administrator would: the person's `api` flag and the
    /// database's `api_enabled` switch (both are off as delivered).
    pub fn api_on(&self, user: &str, db: &str) {
        self.sys().set_api(user, true, "test").unwrap();
        self.sys().set_api_enabled(db, true, "test", "local").unwrap();
    }

    /// A token client with exactly these scopes (`read` is always added).
    pub fn token_client_scoped(&self, user: &str, db: &str, role: Level, scopes: &[String]) -> Client {
        self.api_on(user, db);
        let (_, text) = self.sys().create_token(user, db, role, scopes, "test", auth_now() + 3_600_000, "test", "local").unwrap();
        let mut c = self.client();
        c.bearer = Some(text);
        c
    }

    /// A cookie client of `name`, signed in fully and in admin mode.
    pub fn elevated(&self, name: &str) -> Client {
        let mut c = self.client();
        c.sign_in_fully(name);
        let r = c.elevate(name);
        assert_eq!(r.status, 200, "{}", r.text());
        c
    }

    pub fn stop(&mut self) {
        if let Some(s) = self.server.take() {
            s.stop();
        }
    }

    /// Stops the server and starts a new one on the same data directory, key and socket: a restart
    /// (every session is gone; whatever is stored in the databases is not).
    pub fn restart(&mut self) {
        self.stop();
        let sys = System::open(&self.dir, &self.master, self.acfg.clone()).unwrap();
        let mut scfg = ServerConfig::new(&self.dir);
        scfg.socket = Some(self.sock.clone());
        scfg.admin_socket = Some(self.dir.join("admin.sock"));
        scfg.api.signin_per_min = 10_000;
        self.server = Some(Server::start(scfg, Arc::new(sys), self.master.clone()).unwrap());
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.stop();
        // a verified backup is 0500 / 0400: the folders are opened up first, as the prune does
        let _ = db::backup::make::remove_tree(&self.dir);
    }
}

/// Every scope a token may carry.
pub fn all_scopes() -> Vec<String> {
    auth::SCOPES.iter().map(|s| s.to_string()).collect()
}

pub fn auth_now() -> u64 {
    http::timefmt::now_ms()
}

pub fn secret_of(name: &str) -> Vec<u8> {
    let mut v = name.as_bytes().to_vec();
    v.resize(20, b'x');
    v
}

pub fn code_now(name: &str) -> String {
    code_at(name, 0)
}

/// The code of the step `steps` away from now (the server accepts one either side).
pub fn code_at(name: &str, steps: i64) -> String {
    let t = (auth_now() / 1000) as i64 + steps * 30;
    format!("{:06}", auth::totp::totp(&secret_of(name), t as u64, 6))
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> Json {
        json::parse(&self.text()).unwrap_or_else(|e| panic!("not JSON ({}): {}", e, self.text()))
    }
    /// The `reason` of a `permission.denied` problem ("" when there is none).
    pub fn reason(&self) -> String {
        match json::parse(&self.text()) {
            Ok(j) => j.str("reason").unwrap_or("").to_string(),
            Err(_) => String::new(),
        }
    }
    /// The `code` of a problem document.
    pub fn code(&self) -> String {
        match json::parse(&self.text()) {
            Ok(j) => j.str("code").unwrap_or("").to_string(),
            Err(_) => String::new(),
        }
    }
}

fn parse_response(raw: &[u8]) -> Resp {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or_else(|| panic!("no response head in {:?}", String::from_utf8_lossy(raw)));
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    Resp { status, headers, body: raw[split + 4..].to_vec() }
}

/// Sends exactly these bytes and reads the answer until the server closes.
pub fn raw(sock: &Path, bytes: &[u8]) -> Resp {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(bytes).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    parse_response(&out)
}

pub struct Client {
    pub sock: PathBuf,
    pub bearer: Option<String>,
    pub cookie: Option<String>,
    pub csrf: Option<String>,
}

impl Client {
    pub fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Resp {
        let mut req = format!("{} {} HTTP/1.1\r\nHost: wmv\r\nConnection: close\r\n", method, path);
        if let Some(b) = &self.bearer {
            req.push_str(&format!("Authorization: Bearer {}\r\n", b));
        }
        if let Some(c) = &self.cookie {
            req.push_str(&format!("Cookie: __Host-wmv={}\r\n", c));
        }
        if let Some(c) = &self.csrf {
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-csrf-token")) {
                req.push_str(&format!("X-CSRF-Token: {}\r\n", c));
            }
        }
        for (k, v) in headers {
            req.push_str(&format!("{}: {}\r\n", k, v));
        }
        if let Some(b) = body {
            req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", b.len(), b));
        } else {
            req.push_str("\r\n");
        }
        raw(&self.sock, req.as_bytes())
    }

    /// Promotes version `v` of `db` as developer dev1 in a signed-in session (a token never
    /// promotes; this needs `developers_promote` on, as `Env::promoting` has it).
    pub fn promote_as_dev1(&self, db: &str, v: u64) -> Resp {
        let mut p = Client { sock: self.sock.clone(), bearer: None, cookie: None, csrf: None };
        p.sign_in_fully("dev1");
        p.post(&format!("/api/v1/dbs/{}/deployments/{}/promote", db, v), "{}")
    }

    pub fn get(&self, path: &str) -> Resp {
        self.send("GET", path, &[], None)
    }
    pub fn post(&self, path: &str, body: &str) -> Resp {
        self.send("POST", path, &[], Some(body))
    }
    pub fn put(&self, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
        self.send("PUT", path, headers, Some(body))
    }
    pub fn delete(&self, path: &str, headers: &[(&str, &str)]) -> Resp {
        self.send("DELETE", path, headers, None)
    }
    pub fn patch(&self, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
        self.send("PATCH", path, headers, Some(body))
    }

    /// Signs in; on success the cookie and the CSRF token are kept for later requests.
    pub fn sign_in(&mut self, name: &str, password: &str) -> Resp {
        let r = self.post("/api/v1/system/session", &format!("{{\"name\":\"{}\",\"password\":\"{}\"}}", name, password));
        if r.status == 200 {
            if let Some(sc) = r.header("set-cookie") {
                let v = sc.split(';').next().unwrap().split_once('=').unwrap().1.to_string();
                self.cookie = Some(v);
            }
            self.csrf = r.json().str("csrf").map(str::to_string);
        }
        r
    }

    /// Enters admin mode with the seeded admin password and the person's current code.
    pub fn elevate(&self, name: &str) -> Resp {
        self.elevate_with(ADMIN_PW, &code_now(name))
    }

    pub fn elevate_with(&self, admin_password: &str, code: &str) -> Resp {
        self.post("/api/v1/system/session/elevate", &format!("{{\"admin_password\":\"{}\",\"code\":\"{}\"}}", admin_password, code))
    }

    /// Signs in fully, giving the second factor when it is owed.
    pub fn sign_in_fully(&mut self, name: &str) -> Resp {
        self.sign_in_fully_at(name, 0)
    }

    /// As `sign_in_fully`, with the code of the step `steps` from now: a code works once, so a
    /// second sign-in of the same person within a minute uses the next step.
    pub fn sign_in_fully_at(&mut self, name: &str, steps: i64) -> Resp {
        let r = self.sign_in(name, PW);
        assert_eq!(r.status, 200, "{}", r.text());
        if r.json().str("state") == Some("mfa_required") {
            let r2 = self.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code_at(name, steps)));
            assert_eq!(r2.status, 200, "{}", r2.text());
            return r2;
        }
        r
    }
}

/// `{"fields":[[["a"]],[["b1"],["b2"]]]}` for a list of fields, each a list of value texts.
pub fn rec(fields: &[&[&str]]) -> String {
    let f: Vec<String> = fields.iter().map(|vals| format!("[{}]", vals.iter().map(|v| format!("[\"{}\"]", v)).collect::<Vec<_>>().join(","))).collect();
    format!("{{\"fields\":[{}]}}", f.join(","))
}

/// One Server-Sent Events connection.
pub struct Sse {
    r: BufReader<UnixStream>,
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: Option<String>,
    pub name: String,
    pub data: String,
}

impl Sse {
    pub fn open(c: &Client, path: &str, last_id: Option<&str>) -> Sse {
        let mut s = UnixStream::connect(&c.sock).unwrap();
        let mut req = format!("GET {} HTTP/1.1\r\nHost: wmv\r\nAccept: text/event-stream\r\n", path);
        if let Some(b) = &c.bearer {
            req.push_str(&format!("Authorization: Bearer {}\r\n", b));
        }
        if let Some(ck) = &c.cookie {
            req.push_str(&format!("Cookie: __Host-wmv={}\r\n", ck));
        }
        if let Some(i) = last_id {
            req.push_str(&format!("Last-Event-ID: {}\r\n", i));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let mut r = BufReader::new(s);
        let mut status_line = String::new();
        let t0 = Instant::now();
        loop {
            match r.read_line(&mut status_line) {
                Ok(_) => break,
                Err(_) if t0.elapsed() < Duration::from_secs(10) => continue,
                Err(e) => panic!("no response: {}", e),
            }
        }
        let status: u16 = status_line.split(' ').nth(1).unwrap().parse().unwrap();
        loop {
            let mut l = String::new();
            loop {
                match r.read_line(&mut l) {
                    Ok(_) => break,
                    Err(_) if t0.elapsed() < Duration::from_secs(10) => continue,
                    Err(e) => panic!("no head: {}", e),
                }
            }
            if l == "\r\n" {
                break;
            }
        }
        Sse { r, status }
    }

    /// The next real event (comments and retry lines skipped), or None after `wait`.
    pub fn next(&mut self, wait: Duration) -> Option<Event> {
        let t0 = Instant::now();
        let (mut id, mut name, mut data) = (None, String::new(), String::new());
        let mut partial = String::new();
        loop {
            if t0.elapsed() > wait {
                return None;
            }
            match self.r.read_line(&mut partial) {
                Ok(0) => return None,
                Ok(_) => {
                    let l = std::mem::take(&mut partial);
                    let l = l.trim_end_matches(['\r', '\n']).to_string();
                    if l.is_empty() {
                        if !name.is_empty() || !data.is_empty() {
                            return Some(Event { id, name, data });
                        }
                    } else if let Some(v) = l.strip_prefix("id: ") {
                        id = Some(v.to_string());
                    } else if let Some(v) = l.strip_prefix("event: ") {
                        name = v.to_string();
                    } else if let Some(v) = l.strip_prefix("data: ") {
                        data = v.to_string();
                    }
                }
                Err(_) => continue,
            }
        }
    }

    /// True when the server has closed the stream (reads see the end).
    pub fn closed(&mut self, wait: Duration) -> bool {
        let t0 = Instant::now();
        let mut b = String::new();
        while t0.elapsed() < wait {
            match self.r.read_line(&mut b) {
                Ok(0) => return true,
                Ok(_) => b.clear(),
                Err(_) => continue,
            }
        }
        false
    }
}

/// Creates a file as `dev` (a developer token client) and returns the response.
pub fn make_file(dev: &Client, name: &str, extra: &str) -> Resp {
    let body = if extra.is_empty() { format!("{{\"name\":\"{}\"}}", name) } else { format!("{{\"name\":\"{}\",{}}}", name, extra) };
    dev.post("/api/v1/dbs/main/files", &body)
}

/// The data file as a restore from the archive rebuilds it: an empty data file (the base copy
/// taken before the database was ever written) brought forward by every frame of the archive of
/// the database at `paths`, which is still open and running.  The returned store is the copy.
pub fn restored_from_archive(env: &Env, paths: &db::Paths) -> store::SqlStore {
    // the database key: the key file's wrapped key, opened with the master key
    let db_key = db::keyfile::read_any(paths, &env.master).unwrap().db_key().clone();
    let copy = env.dir.join(format!("restore-{}.wmv", paths.data.file_name().unwrap().to_string_lossy()));
    let _ = std::fs::remove_file(&copy);
    drop(store::SqlStore::create(&copy, &db_key).unwrap());
    journal::archive::replay(&copy, &db_key, &paths.archive, journal::archive::Until::End).unwrap();
    store::SqlStore::open(&copy, Some(&db_key)).unwrap()
}

pub const RECS: &str = "/api/v1/dbs/main/files";

/// Defines the fields of `file` (already created) by name: `[(name, type)]` at positions 1, 2, ...
/// through `POST /dbs/main/catalog/changes`, as `dev` (a developer).  Asserts every change is accepted.
pub fn define_fields(dev: &Client, file: &str, fields: &[(&str, &str)]) {
    for (i, (name, ty)) in fields.iter().enumerate() {
        let body = format!("{{\"op\":\"define_field\",\"file\":\"{}\",\"name\":\"{}\",\"pos\":{},\"type\":\"{}\"}}", file, name, i + 1, ty);
        let r = dev.post("/api/v1/dbs/main/catalog/changes", &body);
        assert_eq!(r.status, 200, "define_field {} {}: {}", file, name, r.text());
    }
}

/// Creates the file `name` in `main` and defines its fields (all `text` unless `name:type` is given as `(name, type)`).
pub fn make_described(dev: &Client, name: &str, fields: &[(&str, &str)]) {
    let r = make_file(dev, name, "");
    assert_eq!(r.status, 201, "{}", r.text());
    define_fields(dev, name, fields);
}

/// Makes fields of `file` encrypted, by name (`PATCH /dbs/main/files/{file}` is an admin's act, in admin mode):
/// `admin` is a client in admin mode (`env.elevated("admin1")`).  Asserts it is accepted.
pub fn encrypt_fields(admin: &Client, file: &str, names: &[&str]) {
    let list: Vec<String> = names.iter().map(|n| format!("\"{}\"", n)).collect();
    let r = admin.patch(&format!("/api/v1/dbs/main/files/{}", file), &[], &format!("{{\"encrypted\":[{}]}}", list.join(",")));
    assert_eq!(r.status, 200, "encrypt {} {:?}: {}", file, names, r.text());
}

/// Asserts `r` is the one 403: `permission.denied` with this `reason`.
pub fn assert_denied(r: &Resp, reason: &str, what: &str) {
    assert_eq!((r.status, r.code(), r.reason()), (403, "permission.denied".to_string(), reason.to_string()), "{}: {}", what, r.text());
}

/// Asserts `r` is `permission.denied` with `reason: "gate"` naming this switch.
pub fn assert_gate(r: &Resp, switch: &str, what: &str) {
    assert_denied(r, "gate", what);
    assert_eq!(r.json().str("gate"), Some(switch), "{}: {}", what, r.text());
}

/// Whole seconds from now to the RFC 3339 time in `key` of `j` (None when it is null or missing).
pub fn seconds_until(j: &Json, key: &str) -> Option<i64> {
    let t = http::timefmt::parse_iso8601(j.str(key)?)?;
    Some((t as i64 - auth_now() as i64) / 1000)
}

/// `{"fields":{"A":"x","B":"y"}}` for a record by field name (every value a text).
pub fn recn(fields: &[(&str, &str)]) -> String {
    let f: Vec<String> = fields.iter().map(|(k, v)| format!("\"{}\":\"{}\"", k, v)).collect();
    format!("{{\"fields\":{{{}}}}}", f.join(","))
}
