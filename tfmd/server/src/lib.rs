// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv serve`: the process of server design section 1. It wires the HTTP server to the API,
//! listens on a Unix socket (mode 0660, a named group) and optionally on 127.0.0.1 - never on
//! another address - writes JSON log lines to standard error, publishes every audit journal's
//! head at start, stop and on an interval, and stops gracefully on SIGTERM.
//!
//! The administration subcommands (`user`, `token`, `db`) are in `admin`.

pub mod admin;
pub mod backupcli;
pub mod kitcli;
pub mod local;
pub mod oauthcli;
pub mod offsitecli;
pub mod profilecli;
pub mod progcli;
pub mod rolecli;
pub mod rotcli;

use api::Api;
use auth::System;
use crypto::SecretKey;
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// True when this build has the test seams compiled in (api's `TEST_HOOKS`): `wmv --version` then says so.
pub const TEST_HOOKS: bool = api::TEST_HOOKS;
/// The default data directory.
pub const DEFAULT_DATA_DIR: &str = "/var/lib/wmv";
/// The default Unix socket.
pub const DEFAULT_SOCKET: &str = "/run/wmv/wmv.sock";
/// How often the nightly backup looks whether a database is due.
const BACKUP_POLL: Duration = Duration::from_secs(10);

pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub socket: Option<PathBuf>,
    /// The group that may connect to the socket (the reverse proxy's); None leaves the owner only.
    pub socket_group: Option<String>,
    /// A port on 127.0.0.1 for local tools (0: any free port).
    pub port: Option<u16>,
    pub limits: http::Limits,
    pub api: api::Config,
    /// How often the audit heads are published (design: hourly).
    pub head_interval: Duration,
    /// The administration socket (mode 0600): the command line's way to a running server. It is
    /// never the socket Caddy is given and nothing is served on it but local administration.
    pub admin_socket: Option<PathBuf>,
    /// The user ids that may use it. None: root and the user this server runs as (`wmv`).
    pub admin_uids: Option<Vec<u32>>,
}

impl ServerConfig {
    pub fn new(data_dir: &Path) -> ServerConfig {
        ServerConfig {
            data_dir: data_dir.to_path_buf(),
            socket: None,
            socket_group: None,
            port: None,
            limits: http::Limits::default(),
            api: api::Config::default(),
            head_interval: Duration::from_secs(3600),
            admin_socket: None,
            admin_uids: None,
        }
    }
}

/// A running server.
pub struct Server {
    running: Option<http::Running>,
    api: Arc<Api>,
    bg: Vec<JoinHandle<()>>,
    quit: Arc<AtomicBool>,
    socket: Option<PathBuf>,
    tcp: Option<SocketAddr>,
    admin_socket: Option<PathBuf>,
    data_dir: PathBuf,
    /// The (device, inode) of each socket file at bind, and the discovery file this server wrote: the stop removes a file only if it is still its own.
    socket_ident: Option<(u64, u64)>,
    admin_ident: Option<(u64, u64)>,
    discovery: Option<local::Discovery>,
}

fn bind_unix(path: &Path, group: Option<&str>) -> Result<UnixListener, String> {
    bind_unix_mode(path, group, 0o660)
}

fn bind_unix_mode(path: &Path, group: Option<&str>, mode: u32) -> Result<UnixListener, String> {
    let err = |what: &str, e: std::io::Error| format!("{}: {}: {}", path.display(), what, db::master::reason(&e));
    // DF-18 S1a: the group is resolved before anything is made, so an unknown one leaves no file.
    let gid = match group {
        Some(g) => match oslayer::group_id(g) {
            Some(gid) => Some(gid),
            None => return Err(format!("the group {} does not exist (needed for {})", g, path.display())),
        },
        None => None,
    };
    if let Ok(md) = std::fs::symlink_metadata(path) {
        use std::os::unix::fs::FileTypeExt;
        if !md.file_type().is_socket() {
            return Err(format!("{} exists and is not a socket", path.display()));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(format!("{}: another server is listening there", path.display()));
        }
        std::fs::remove_file(path).map_err(|e| err("cannot remove the stale socket", e))?;
    }
    let l = UnixListener::bind(path).map_err(|e| err("cannot listen", e))?;
    // Only the owner and the group may connect (0660; the administration socket 0600); the bind
    // itself used the process's umask.
    // A failure from here on removes the file just made, while the listener `l` is still held (DF-18 S1a).
    if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)) {
        let _ = std::fs::remove_file(path);
        return Err(err("cannot set the mode", e));
    }
    if let Some(gid) = gid {
        if let Err(e) = oslayer::set_group(path, gid) {
            let _ = std::fs::remove_file(path);
            return Err(err("cannot give the socket to its group", e));
        }
    }
    Ok(l)
}

/// A file's (device, inode), to recognise the socket this call made (DF-18 S2a).
fn file_ident(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// Removes the socket at `p` only if it is still the one this server bound: a socket (not a file, a folder or a link) with the
/// recorded (device, inode).  A missing file or any other is left (DF-20 W3b).
fn unlink_own_socket(p: &Path, id: Option<(u64, u64)>) {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    // one answer for both tests
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if id.is_some() && m.file_type().is_socket() && Some((m.dev(), m.ino())) == id {
        let _ = std::fs::remove_file(p);
    }
}

/// What a failed `Server::start` undoes (DF-18 S2): armed right after a successful `local::claim_context` (DF-19 S1: the directory
/// is this call's alone, so there is no earlier context to put back), disarmed at `Ok`.
struct StartUndo {
    dir: PathBuf,
    /// The socket files this call bound, each with its (device, inode) at bind time.
    sockets: Vec<(PathBuf, Option<(u64, u64)>)>,
    discovery: bool,
    armed: bool,
}

impl StartUndo {
    fn bound(&mut self, p: &Path) {
        self.sockets.push((p.to_path_buf(), file_ident(p)));
    }

    /// Removes the socket files this call made - only a path that still holds the file it bound.
    fn unlink_sockets(&mut self) {
        for (p, id) in self.sockets.drain(..) {
            unlink_own_socket(&p, id);
        }
    }
}

impl Drop for StartUndo {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.unlink_sockets();
        if self.discovery {
            local::remove_discovery(&self.dir);
        }
        local::clear_context(&self.dir);
        // declared before `api` in `Server::start`, so the API is already dropped here
        db::share::forget_dir(&self.dir);
    }
}

impl Server {
    /// Starts serving. `sys` is the open system database and `master` the installation's key.
    pub fn start(cfg: ServerConfig, sys: Arc<System>, master: SecretKey) -> Result<Server, String> {
        // From here on this process is the one owner of every database: what it has open is shared
        // with the administration commands it carries out for local clients.
        // One server per directory per process (DF-19 S1): the claim comes first, so a refused start makes nothing and undoes nothing.
        if !local::claim_context(&cfg.data_dir, sys.clone(), master.clone()) {
            return Err(format!("A server in this process already serves {}. Stop it first.", cfg.data_dir.display()));
        }
        // Declared before `api`, so on every return it drops after it (DF-18 S2).
        let mut undo = StartUndo { dir: cfg.data_dir.clone(), sockets: Vec::new(), discovery: false, armed: true };
        db::share::enable();
        // the API reads and sets the very allowance and stream count the HTTP server draws from
        let mut api_cfg = cfg.api.clone();
        api_cfg.bodies = cfg.limits.bodies.clone();
        api_cfg.streams = cfg.limits.streams.clone();
        let api = Api::new(sys, &cfg.data_dir, master, api_cfg);
        // `GET /health/ready` answers 503 from the moment the server listens until everything it serves is up
        api.set_ready(false);
        // A prepared copy past its 24 hours, or one that was being made when the last process stopped, is removed.
        api.sys.restore_tidy("system", "local");
        // The server owns every database it serves from the start: it takes each one's lock now,
        // so no other process can open them while it runs.
        for name in api.dbs.names() {
            api.dbs.get(&name).map_err(|e| format!("database {}: {}", name, e.detail))?;
        }
        let mut listeners = Vec::new();
        let mut socket = None;
        let mut tcp = None;
        // The port binds first: a taken port fails before any file exists (DF-18 S1).
        let tcp_listener = match cfg.port {
            Some(port) => {
                let l = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{}: cannot listen: {}", port, db::master::reason(&e)))?;
                tcp = l.local_addr().ok();
                Some(l)
            }
            None => None,
        };
        if let Some(p) = &cfg.socket {
            listeners.push(http::Listener::Unix(bind_unix(p, cfg.socket_group.as_deref())?, p.clone()));
            undo.bound(p);
            socket = Some(p.clone());
        }
        if let Some(l) = tcp_listener {
            listeners.push(http::Listener::Tcp(l));
        }
        if listeners.is_empty() {
            return Err("nowhere to listen: give a socket or a port".into());
        }
        let mut admin = None;
        if let Some(p) = &cfg.admin_socket {
            // the listeners are still held here, so the file is removed with no one able to replace it
            let l = match bind_unix_mode(p, None, 0o600) {
                Ok(l) => l,
                Err(e) => {
                    undo.unlink_sockets();
                    return Err(e);
                }
            };
            undo.bound(p);
            listeners.push(http::Listener::UnixAdmin(l, p.clone()));
            let uids = cfg.admin_uids.clone().unwrap_or_else(|| vec![0, oslayer::effective_uid().unwrap_or(0)]);
            admin = Some(local::Admin::new(api.clone(), cfg.data_dir.clone(), uids));
        }
        let front: Arc<dyn http::Handler> = Arc::new(local::Front::new(api.clone(), admin));
        api.publish_audit_heads("start");
        let running = match http::Server::start(front, listeners, cfg.limits.clone()) {
            Ok(r) => r,
            // the listeners moved into the failed start: the files go only where the path still holds what this call bound (S2a)
            Err(e) => return Err(format!("cannot start: {}", e)),
        };
        let mut discovery = None;
        if let Some(p) = &cfg.admin_socket {
            // The tools find the socket here (the data directory is the server's, mode 0700); only a server that is serving is found.
            match local::write_discovery(&cfg.data_dir, p) {
                Ok(d) => discovery = Some(d),
                Err(e) => {
                    undo.discovery = true;
                    // the sockets go before the wake (DF-20 W3d), while the listeners are still held
                    undo.unlink_sockets();
                    running.stop();
                    return Err(e);
                }
            }
            undo.discovery = true;
        }
        let quit = Arc::new(AtomicBool::new(false));
        let mut bg = vec![api.start_reaper()];
        {
            let (api, quit, every) = (api.clone(), quit.clone(), cfg.head_interval);
            bg.push(std::thread::spawn(move || {
                let mut last = Instant::now();
                while !quit.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(100));
                    if last.elapsed() >= every {
                        api.publish_audit_heads("interval");
                        last = Instant::now();
                    }
                }
            }));
        }
        {
            let (api, quit) = (api.clone(), quit.clone());
            bg.push(std::thread::spawn(move || {
                // Jobs that are due start, each on its own thread; once a second is fine for a simple schedule.
                while !quit.load(Ordering::SeqCst) && !api.is_shutdown() {
                    api::tick_jobs(&api);
                    for _ in 0..10 {
                        if quit.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }));
        }
        {
            // The nightly backup: a system job (backup design 2) with the missed-run rule `run once`.  It looks every
            // few seconds whether a database is due; one that is gets a backup and, only after that backup verified,
            // its prune.
            let (api, quit) = (api.clone(), quit.clone());
            let started_ms = db::backup::names::ms_now();
            bg.push(std::thread::spawn(move || {
                let mut last: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
                let mut last_drill: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
                // a start removes what a killed drill left behind (its scratch folder and its markers)
                api.sys.drill_tidy();
                let mut waited = Duration::from_secs(3600);
                while !quit.load(Ordering::SeqCst) && !api.is_shutdown() {
                    if waited >= BACKUP_POLL {
                        waited = Duration::ZERO;
                        api.sys.restore_tidy("system", "local");
                        for (name, r) in api.sys.backup_tick(db::backup::names::ms_now(), started_ms, &mut last) {
                            match r {
                                Ok(m) => api.log("info", "backup made", vec![("db", auth::jx::s(&name)), ("stamp", auth::jx::s(&m.stamp)), ("archive_position", auth::jx::n(m.archive_position))]),
                                Err(e) => api.log("error", "backup failed", vec![("db", auth::jx::s(&name)), ("reason", auth::jx::s(&e.message))]),
                            }
                        }
                        // the weekly restore drill (Sunday 04:30; a server that was off then drills when it starts)
                        for (name, r) in api.sys.drill_tick(db::backup::names::ms_now(), started_ms, &mut last_drill) {
                            match r {
                                Ok(d) => api.log(if d.verdict == db::backup::drill::Verdict::Failed { "error" } else { "info" }, "restore drill", vec![("db", auth::jx::s(&name)), ("state", auth::jx::s(d.verdict.word())), ("detail", d.detail.as_deref().map_or(text::json::Json::Null, auth::jx::s))]),
                                Err(e) => api.log("error", "restore drill refused", vec![("db", auth::jx::s(&name)), ("reason", auth::jx::s(&e.message))]),
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    waited += Duration::from_millis(100);
                }
            }));
        }
        {
            // a rekey that stopped part way (its record says `started`) goes on at every start, from wherever its database stands
            let api = api.clone();
            bg.push(std::thread::spawn(move || api.sys.rekey_resume("system", "local")));
        }
        {
            // a rotation after a theft that was running (and is not waiting at a boundary) goes on at every start, forward, from where its
            // record and its databases say it stands; the older token keys that nothing names any more are dropped
            let api = api.clone();
            bg.push(std::thread::spawn(move || {
                if api.sys.after_theft_active().is_some_and(|r| !r.paused) {
                    match api.sys.after_theft_run("wmv (start)", "local") {
                        auth::theft::Run::Stopped(m) => eprintln!("wmv: the rotation after a theft stopped and is waiting: {}", m),
                        _ => {}
                    }
                }
                let _ = api.sys.drop_unused_kept_token_keys();
            }));
        }
        api.set_ready(true);
        // DF-28 B2a: what `wmv`'s main recorded of the malloc arena bound - the record only, never re-derived from the environment (a server
        // started by a test, which never ran `main`, says it was not set); to the log, never stdout
        api.log("info", &oslayer::malloc::log_line(oslayer::malloc::arena_bound()), vec![]);
        api.log("info", "listening", vec![("socket", socket.as_ref().map_or(text::json::Json::Null, |p| auth::jx::s(&p.display().to_string()))), ("port", tcp.map_or(text::json::Json::Null, |a| auth::jx::n(a.port() as u64)))]);
        // what this start bound, to be removed at the stop only if it is still its own (DF-20 W3a)
        let ident_of = |p: &Option<PathBuf>| p.as_ref().and_then(|p| undo.sockets.iter().find(|(q, _)| q == p).and_then(|(_, id)| *id));
        let (socket_ident, admin_ident) = (ident_of(&socket), ident_of(&cfg.admin_socket));
        undo.armed = false;
        Ok(Server { running: Some(running), api, bg, quit, socket, tcp, admin_socket: cfg.admin_socket.clone(), data_dir: cfg.data_dir.clone(), socket_ident, admin_ident, discovery })
    }

    pub fn api(&self) -> &Arc<Api> {
        &self.api
    }

    pub fn system(&self) -> &Arc<System> {
        &self.api.sys
    }

    /// The loopback address when a port was asked for.
    pub fn tcp_addr(&self) -> Option<SocketAddr> {
        self.tcp
    }

    pub fn socket_path(&self) -> Option<&Path> {
        self.socket.as_deref()
    }

    /// The graceful stop: no new connections, requests in flight finish, every session ends
    /// (its locks are released), the audit heads are published, the socket file is removed.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let Some(running) = self.running.take() else { return };
        self.api.log("info", "stopping", vec![]);
        // DF-20 W3: each file only if it is still this server's, and BEFORE the wake (after it a rival's probe is refused and it
        // would remove this path and bind its own)
        if let Some(p) = &self.socket {
            unlink_own_socket(p, self.socket_ident);
        }
        if let Some(p) = &self.admin_socket {
            unlink_own_socket(p, self.admin_ident);
        }
        if let Some(d) = self.discovery.take() {
            d.remove_if_own();
        }
        running.stop();
        self.api.shutdown();
        self.api.publish_audit_heads("stop");
        self.quit.store(true, Ordering::SeqCst);
        for h in self.bg.drain(..) {
            let _ = h.join();
        }
        local::clear_context(&self.data_dir);
        self.api.log("info", "stopped", vec![]);
        // The databases are released with the server (their locks end when the last handle goes).
        db::share::forget_dir(&self.data_dir);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// Set by a master key rotation that has journaled its start: the server stops as it does for a signal and `wmv serve` starts it again
/// in the same process (the one restart of `key-rotation-names.md` section 9, N7).
pub(crate) static RESTART: AtomicBool = AtomicBool::new(false);

/// Runs the server until SIGTERM or SIGINT, then stops it gracefully. For `wmv serve`.
pub fn serve_until_signal(cfg: ServerConfig, sys: Arc<System>, master: SecretKey) -> Result<(), String> {
    serve_until_signal_or_restart(cfg, sys, master).map(|_| ())
}

/// As `serve_until_signal`; Ok(true) when the server stopped because a master key rotation asked for its restart.
pub fn serve_until_signal_or_restart(cfg: ServerConfig, sys: Arc<System>, master: SecretKey) -> Result<bool, String> {
    oslayer::install_stop_signals();
    RESTART.store(false, Ordering::SeqCst);
    let s = Server::start(cfg, sys, master)?;
    while !oslayer::stop_requested() && !RESTART.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let restart = RESTART.swap(false, Ordering::SeqCst) && !oslayer::stop_requested();
    s.stop();
    Ok(restart)
}

/// DF-18: a server that cannot start leaves nothing behind.
#[cfg(test)]
mod df18_tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static N: AtomicU32 = AtomicU32::new(0);

    struct Env {
        dir: PathBuf,
        master: SecretKey,
        sys: Arc<System>,
    }

    impl Env {
        fn new() -> Env {
            let n = N.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("wmv-df18-{}-{}", std::process::id(), n));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let master = SecretKey::generate();
            let cfg = auth::Config { moderate_hash: false, ..auth::Config::default() };
            let sys = Arc::new(System::create(&dir, &master, cfg).unwrap());
            db::Database::create(&dir.join("main"), &master).unwrap();
            // a database made while sharing is on (another test of this process turned it on) is registered; the start's own opening is what is tested
            db::share::forget_dir(&dir);
            Env { dir, master, sys }
        }

        fn cfg(&self) -> ServerConfig {
            ServerConfig::new(&self.dir)
        }

        fn start(&self, cfg: ServerConfig) -> Result<Server, String> {
            Server::start(cfg, self.sys.clone(), self.master.clone())
        }

        fn main_db(&self) -> PathBuf {
            self.dir.join("main")
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            db::share::forget_dir(&self.dir);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn taken_port() -> (TcpListener, u16) {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }

    fn err_of(r: Result<Server, String>) -> String {
        match r {
            Ok(s) => {
                s.stop();
                panic!("the start was expected to fail")
            }
            Err(e) => e,
        }
    }

    fn nothing_left(e: &Env) {
        assert!(local::context_for(&e.dir).is_none(), "the context stays");
        assert!(db::share::lookup(&e.main_db()).is_none(), "the database stays registered");
        assert!(!e.dir.join(local::DISCOVERY_FILE).exists(), "the discovery file stays");
    }

    #[test]
    fn df18_a_taken_port_leaves_no_socket_no_context_no_database() {
        let e = Env::new();
        let (_held, port) = taken_port();
        let sock = e.dir.join("s.sock");
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.port = Some(port);
        let m = err_of(e.start(cfg));
        assert!(m.contains("cannot listen"), "{}", m);
        assert!(m.contains(&format!("127.0.0.1:{}", port)), "{}", m);
        assert!(!sock.exists());
        nothing_left(&e);
    }

    #[test]
    fn df18_b_with_an_admin_socket_neither_socket_nor_discovery_file_stays() {
        let e = Env::new();
        let (_held, port) = taken_port();
        let (sock, admin) = (e.dir.join("s.sock"), e.dir.join("admin.sock"));
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.admin_socket = Some(admin.clone());
        cfg.port = Some(port);
        err_of(e.start(cfg));
        assert!(!sock.exists() && !admin.exists());
        nothing_left(&e);
    }

    #[test]
    fn df18_b2_a_refused_admin_socket_removes_the_socket_made_before_it() {
        let e = Env::new();
        let (sock, admin) = (e.dir.join("s.sock"), e.dir.join("admin.sock"));
        // a regular file where the admin socket should go: refused, and never removed
        std::fs::write(&admin, "not a socket").unwrap();
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.admin_socket = Some(admin.clone());
        let m = err_of(e.start(cfg));
        assert!(m.contains("exists and is not a socket"), "{}", m);
        assert!(!sock.exists(), "the first socket stays");
        assert_eq!(std::fs::read_to_string(&admin).unwrap(), "not a socket");
        nothing_left(&e);
    }

    #[test]
    fn df18_c_an_unknown_group_is_refused_and_makes_no_file() {
        let e = Env::new();
        let sock = e.dir.join("s.sock");
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.socket_group = Some("nosuchgroupdf18".into());
        let m = err_of(e.start(cfg));
        assert!(m.contains("the group nosuchgroupdf18 does not exist"), "{}", m);
        assert!(!sock.exists());
        nothing_left(&e);
        // the helper on its own
        let own = e.dir.join("own.sock");
        let m = bind_unix_mode(&own, Some("nosuchgroupdf18"), 0o660).err().unwrap();
        assert!(m.contains("does not exist"), "{}", m);
        assert!(!own.exists());
    }

    #[test]
    fn df18_d_the_same_configuration_starts_and_stops_after_a_failed_start() {
        let e = Env::new();
        let (held, port) = taken_port();
        let (sock, admin) = (e.dir.join("s.sock"), e.dir.join("admin.sock"));
        let mk = |port: Option<u16>| {
            let mut cfg = e.cfg();
            cfg.socket = Some(sock.clone());
            cfg.admin_socket = Some(admin.clone());
            cfg.port = port;
            cfg
        };
        err_of(e.start(mk(Some(port))));
        drop(held);
        let s = e.start(mk(Some(0))).unwrap_or_else(|m| panic!("{}", m));
        assert!(s.tcp_addr().is_some());
        assert!(UnixStream::connect(&sock).is_ok());
        assert!(local::context_for(&e.dir).is_some());
        assert!(e.dir.join(local::DISCOVERY_FILE).exists());
        s.stop();
        assert!(!sock.exists() && !admin.exists());
        nothing_left(&e);
    }

    #[test]
    fn df18_e_a_second_directory_on_the_same_socket_leaves_the_first_server_whole() {
        let a = Env::new();
        let b = Env::new();
        let sock = a.dir.join("s.sock");
        let mut cfg = a.cfg();
        cfg.socket = Some(sock.clone());
        cfg.admin_socket = Some(a.dir.join("admin.sock"));
        let first = a.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let mut cfg = b.cfg();
        cfg.socket = Some(sock.clone());
        let m = err_of(b.start(cfg));
        assert!(m.contains("another server is listening there"), "{}", m);
        assert!(sock.exists());
        assert!(UnixStream::connect(&sock).is_ok(), "the first server no longer answers");
        assert!(local::context_for(&a.dir).is_some());
        assert!(a.dir.join(local::DISCOVERY_FILE).exists());
        assert!(db::share::lookup(&a.main_db()).is_some());
        nothing_left(&b);
        first.stop();
    }

    #[test]
    fn df18_f_a_second_start_on_a_running_directory_leaves_the_first_server_whole() {
        let a = Env::new();
        let mut cfg = a.cfg();
        cfg.socket = Some(a.dir.join("s.sock"));
        cfg.admin_socket = Some(a.dir.join("admin.sock"));
        let first = a.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let (_held, port) = taken_port();
        let other = Env::new();
        let mut cfg = a.cfg();
        cfg.port = Some(port);
        // the refused start (DF-19 S1) carries ANOTHER System: the first server's context must be the one that stays
        let m = err_of(Server::start(cfg, other.sys.clone(), other.master.clone()));
        assert!(m.contains("already serves"), "{}", m);
        let (sys, _) = local::context_for(&a.dir).expect("the first server's context");
        assert!(Arc::ptr_eq(&sys, &a.sys), "the context is not the live server's");
        assert!(!Arc::ptr_eq(&sys, &other.sys));
        assert!(a.dir.join(local::DISCOVERY_FILE).exists());
        assert!(db::share::lookup(&a.main_db()).is_some());
        assert!(UnixStream::connect(a.dir.join("s.sock")).is_ok());
        first.stop();
    }

    fn admin_ident(dir: &Path) -> ((u64, u64), String) {
        let p = dir.join(local::DISCOVERY_FILE);
        (file_ident(&p).expect("wmv.admin"), std::fs::read_to_string(&p).unwrap())
    }

    #[test]
    fn df19_a_a_second_start_on_a_served_directory_is_refused_and_touches_nothing() {
        use std::os::unix::fs::symlink;
        let a = Env::new();
        let mut cfg = a.cfg();
        cfg.socket = Some(a.dir.join("s.sock"));
        cfg.admin_socket = Some(a.dir.join("admin.sock"));
        let first = a.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let before = admin_ident(&a.dir);
        let other = Env::new();
        // the directory as given, through a symlink, and through a `..` alias
        std::fs::create_dir(a.dir.join("sub")).unwrap();
        let link = other.dir.join("link-to-a");
        symlink(&a.dir, &link).unwrap();
        for d in [a.dir.clone(), link, a.dir.join("sub").join("..")] {
            let mut cfg = ServerConfig::new(&d);
            cfg.socket = Some(other.dir.join("o.sock"));
            cfg.admin_socket = Some(other.dir.join("oadmin.sock"));
            let m = err_of(Server::start(cfg, other.sys.clone(), other.master.clone()));
            assert_eq!(m, format!("A server in this process already serves {}. Stop it first.", d.display()));
            let (sys, _) = local::context_for(&a.dir).expect("the first server's context");
            assert!(Arc::ptr_eq(&sys, &a.sys) && !Arc::ptr_eq(&sys, &other.sys));
            assert!(db::share::lookup(&a.main_db()).is_some());
            assert_eq!(admin_ident(&a.dir), before, "wmv.admin changed");
            assert!(UnixStream::connect(a.dir.join("s.sock")).is_ok());
            assert!(UnixStream::connect(a.dir.join("admin.sock")).is_ok());
            assert!(!other.dir.join("o.sock").exists() && !other.dir.join("oadmin.sock").exists());
        }
        first.stop();
    }

    #[test]
    fn df19_b_after_the_first_stops_a_start_succeeds() {
        let a = Env::new();
        let mut cfg = a.cfg();
        cfg.socket = Some(a.dir.join("s.sock"));
        let first = a.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        first.stop();
        let mut cfg = a.cfg();
        cfg.socket = Some(a.dir.join("s.sock"));
        let second = a.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        assert!(local::context_for(&a.dir).is_some());
        second.stop();
    }

    #[test]
    fn df18_g_a_discovery_failure_after_the_http_start_removes_both_sockets_and_the_context() {
        let e = Env::new();
        let (sock, admin) = (e.dir.join("s.sock"), e.dir.join("admin.sock"));
        // a directory where the discovery file goes: the write fails once the server is already serving
        std::fs::create_dir(e.dir.join(local::DISCOVERY_FILE)).unwrap();
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.admin_socket = Some(admin.clone());
        let _ = err_of(e.start(cfg));
        assert!(!sock.exists() && !admin.exists(), "a socket file stays");
        assert!(local::context_for(&e.dir).is_none());
        assert!(db::share::lookup(&e.main_db()).is_none());
    }

    // ---- DF-20: a stop returns when its files are gone, and removes only its own ----

    /// A config with the log collected into the returned list (the stop's lines are read from it).
    fn logged(cfg: &mut ServerConfig) -> Arc<std::sync::Mutex<Vec<String>>> {
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let l2 = lines.clone();
        cfg.api.log = Some(Arc::new(move |s: &str| l2.lock().unwrap().push(s.to_string())));
        lines
    }

    /// Stops the server on a thread; false when it has not returned in 10 seconds (a hang fails the test, it never hangs the run).
    fn stops_within_10s(s: Server) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(10)).is_ok()
    }

    /// Binds a socket at `path` whose inode is not `old` (a file system may give a freed inode number to the next file made).
    fn bind_other_inode(path: &Path, old: (u64, u64), keep: &mut Vec<UnixListener>) -> UnixListener {
        for i in 0..50 {
            let l = UnixListener::bind(path).unwrap();
            if file_ident(path) != Some(old) {
                return l;
            }
            let aside = path.with_extension(format!("aside{}", i));
            std::fs::rename(path, &aside).unwrap();
            keep.push(l);
        }
        panic!("every new socket reused the old inode");
    }

    fn with_admin(e: &Env) -> (ServerConfig, PathBuf, PathBuf) {
        let (sock, admin) = (e.dir.join("s.sock"), e.dir.join("admin.sock"));
        let mut cfg = e.cfg();
        cfg.socket = Some(sock.clone());
        cfg.admin_socket = Some(admin.clone());
        (cfg, sock, admin)
    }

    #[test]
    fn df20_d_a_stop_returns_with_the_data_directory_removed_and_publishes_the_open_heads() {
        let e = Env::new();
        let (mut cfg, _sock, _admin) = with_admin(&e);
        let lines = logged(&mut cfg);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        // the backup thread's first look is over
        std::thread::sleep(Duration::from_millis(500));
        std::fs::remove_dir_all(&e.dir).unwrap();
        assert!(stops_within_10s(s), "the stop did not return");
        let all = lines.lock().unwrap().clone();
        assert_eq!(all.iter().filter(|l| l.contains("\"msg\":\"stopped\"")).count(), 1, "{:?}", all);
        assert!(all.last().unwrap().contains("\"msg\":\"stopped\""), "{:?}", all);
        for db in ["system", "main"] {
            let n = all.iter().filter(|l| l.contains("\"msg\":\"audit head\"") && l.contains("\"why\":\"stop\"") && l.contains(&format!("\"database\":\"{}\"", db))).count();
            assert_eq!(n, 1, "{} {:?}", db, all);
        }
        assert!(local::context_for(&e.dir).is_none());
        assert!(!e.dir.exists(), "the stop made something at the removed path");
    }

    #[test]
    fn df20_s_a_handle_whose_files_were_replaced_publishes_no_stop_head_and_a_warning_says_so() {
        let e = Env::new();
        let (mut cfg, _sock, _admin) = with_admin(&e);
        let lines = logged(&mut cfg);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        // the background threads' first look at the databases is over (a later `get` would open the database afresh, hiding the case)
        std::thread::sleep(Duration::from_millis(300));
        // another lock file at the path: the open handle is no longer the database that is there (as after a restore's swap)
        let lock = e.dir.join("main.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::write(&lock, "").unwrap();
        lines.lock().unwrap().clear();
        s.api().publish_audit_heads("stop");
        let all = lines.lock().unwrap().clone();
        assert!(stops_within_10s(s), "the stop did not return");
        let head = |db: &str| all.iter().filter(|l| l.contains("\"msg\":\"audit head\"") && l.contains("\"why\":\"stop\"") && l.contains(&format!("\"database\":\"{}\"", db))).count();
        assert_eq!((head("main"), head("system")), (0, 1), "{:?}", all);
        assert!(all.iter().any(|l| l.contains("\"level\":\"warn\"") && l.contains("\"database\":\"main\"") && l.contains("replaced")), "{:?}", all);
    }

    #[test]
    fn df20_e_a_socket_another_process_bound_at_the_path_is_neither_connected_to_nor_removed() {
        let e = Env::new();
        let (cfg, sock, admin) = with_admin(&e);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let old = file_ident(&sock).unwrap();
        std::fs::remove_file(&sock).unwrap();
        let mut keep = Vec::new();
        let other = bind_other_inode(&sock, old, &mut keep);
        other.set_nonblocking(true).unwrap();
        assert!(stops_within_10s(s), "the stop did not return");
        assert_eq!(other.accept().err().map(|e| e.kind()), Some(std::io::ErrorKind::WouldBlock), "the stop connected to the other socket");
        assert!(sock.exists(), "the other socket was removed");
        // each file is judged on its own: the admin socket and the discovery file were the server's
        assert!(!admin.exists());
        assert!(!e.dir.join(local::DISCOVERY_FILE).exists());
    }

    #[test]
    fn df20_f_a_regular_file_put_at_the_socket_path_is_kept() {
        let e = Env::new();
        let (cfg, sock, admin) = with_admin(&e);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        std::fs::remove_file(&sock).unwrap();
        std::fs::write(&sock, "not mine").unwrap();
        assert!(stops_within_10s(s), "the stop did not return");
        assert_eq!(std::fs::read_to_string(&sock).unwrap(), "not mine");
        assert!(!admin.exists());
    }

    #[test]
    fn df20_g1_a_discovery_file_made_anew_is_kept() {
        let e = Env::new();
        let (cfg, _sock, _admin) = with_admin(&e);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let p = e.dir.join(local::DISCOVERY_FILE);
        let text = std::fs::read_to_string(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        // the same words in a new file: the old inode is pinned by the server's handle, so this one is another
        std::fs::write(&p, &text).unwrap();
        assert!(stops_within_10s(s), "the stop did not return");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
    }

    #[test]
    fn df20_g2_a_discovery_file_overwritten_in_place_naming_another_socket_is_kept() {
        let e = Env::new();
        let (cfg, _sock, _admin) = with_admin(&e);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        let p = e.dir.join(local::DISCOVERY_FILE);
        std::fs::write(&p, "/somewhere/else.sock\n").unwrap();
        assert!(stops_within_10s(s), "the stop did not return");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "/somewhere/else.sock\n");
    }

    #[test]
    fn df20_a_normal_stop_removes_its_own_files() {
        let e = Env::new();
        let (cfg, sock, admin) = with_admin(&e);
        let s = e.start(cfg).unwrap_or_else(|m| panic!("{}", m));
        assert!(stops_within_10s(s));
        assert!(!sock.exists() && !admin.exists() && !e.dir.join(local::DISCOVERY_FILE).exists());
    }
}
