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
pub mod progcli;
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
}

fn bind_unix(path: &Path, group: Option<&str>) -> Result<UnixListener, String> {
    bind_unix_mode(path, group, 0o660)
}

fn bind_unix_mode(path: &Path, group: Option<&str>, mode: u32) -> Result<UnixListener, String> {
    let err = |what: &str, e: std::io::Error| format!("{}: {}: {}", path.display(), what, db::master::reason(&e));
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
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| err("cannot set the mode", e))?;
    if let Some(g) = group {
        match oslayer::group_id(g) {
            Some(gid) => oslayer::set_group(path, gid).map_err(|e| err("cannot give the socket to its group", e))?,
            None => return Err(format!("the group {} does not exist (needed for {})", g, path.display())),
        }
    }
    Ok(l)
}

impl Server {
    /// Starts serving. `sys` is the open system database and `master` the installation's key.
    pub fn start(cfg: ServerConfig, sys: Arc<System>, master: SecretKey) -> Result<Server, String> {
        // From here on this process is the one owner of every database: what it has open is shared
        // with the administration commands it carries out for local clients.
        db::share::enable();
        local::set_context(&cfg.data_dir, sys.clone(), master.clone());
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
        if let Some(p) = &cfg.socket {
            listeners.push(http::Listener::Unix(bind_unix(p, cfg.socket_group.as_deref())?, p.clone()));
            socket = Some(p.clone());
        }
        if let Some(port) = cfg.port {
            let l = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{}: cannot listen: {}", port, db::master::reason(&e)))?;
            tcp = l.local_addr().ok();
            listeners.push(http::Listener::Tcp(l));
        }
        if listeners.is_empty() {
            return Err("nowhere to listen: give a socket or a port".into());
        }
        let mut admin = None;
        if let Some(p) = &cfg.admin_socket {
            listeners.push(http::Listener::UnixAdmin(bind_unix_mode(p, None, 0o600)?, p.clone()));
            let uids = cfg.admin_uids.clone().unwrap_or_else(|| vec![0, oslayer::effective_uid().unwrap_or(0)]);
            admin = Some(local::Admin::new(api.clone(), cfg.data_dir.clone(), uids));
            // The tools find the socket here (the data directory is the server's, mode 0700).
            local::write_discovery(&cfg.data_dir, p)?;
        }
        let front: Arc<dyn http::Handler> = Arc::new(local::Front::new(api.clone(), admin));
        api.publish_audit_heads("start");
        let running = http::Server::start(front, listeners, cfg.limits.clone()).map_err(|e| format!("cannot start: {}", e))?;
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
        api.log("info", "listening", vec![("socket", socket.as_ref().map_or(text::json::Json::Null, |p| auth::jx::s(&p.display().to_string()))), ("port", tcp.map_or(text::json::Json::Null, |a| auth::jx::n(a.port() as u64)))]);
        Ok(Server { running: Some(running), api, bg, quit, socket, tcp, admin_socket: cfg.admin_socket.clone(), data_dir: cfg.data_dir.clone() })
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
        running.stop();
        self.api.shutdown();
        self.api.publish_audit_heads("stop");
        self.quit.store(true, Ordering::SeqCst);
        for h in self.bg.drain(..) {
            let _ = h.join();
        }
        if let Some(p) = &self.socket {
            let _ = std::fs::remove_file(p);
        }
        if let Some(p) = &self.admin_socket {
            let _ = std::fs::remove_file(p);
            local::remove_discovery(&self.data_dir);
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
