// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Listeners, the acceptor threads, the worker pool and the graceful stop.

use crate::gate::StreamGate;
use crate::wire::{self, Fail};
use crate::{Body, Conn, Handler, Limits, Response, Sink};
use std::io;
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Where the server listens.
pub enum Listener {
    /// The Unix socket and its path (for the callers that name it; a stop wakes the acceptor through the listener, never by the path).
    Unix(UnixListener, PathBuf),
    /// The administration socket: its connections are marked `admin` (and nothing else is).
    UnixAdmin(UnixListener, PathBuf),
    Tcp(TcpListener),
}

pub struct Server;

/// The stack of one worker thread: 32 MiB (the default thread has 2 MiB, too little for a program nested to its limit in a debug build).
const WORKER_STACK_BYTES: usize = 32 << 20;

/// A started server. `stop` ends it gracefully.
pub struct Running {
    stop: Arc<AtomicBool>,
    acceptors: Vec<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
    wakers: Vec<Box<dyn FnOnce() + Send>>,
    streams: Arc<StreamGate>,
    /// The threads that serve the administration socket: outside the worker pool, so a full queue never turns the administrator away.
    admin_threads: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

/// Administration connections served at once (an administrator's command line, a few at a time).
const ADMIN_MAX: usize = 16;
/// Refusals being drained at once (see `refuse_busy`).
static REFUSING: AtomicUsize = AtomicUsize::new(0);

impl Server {
    pub fn start(handler: Arc<dyn Handler>, listeners: Vec<Listener>, limits: Limits) -> io::Result<Running> {
        Self::start_with(handler, listeners, limits, |b, f| b.spawn(f))
    }

    /// `start` with the thread spawner a parameter (DF-19 S2): a unit test makes one spawn fail and counts the threads left.
    /// A failure after the first thread goes through `Running::stop`, the one stop path, so no thread of this start is left.
    fn start_with<S>(handler: Arc<dyn Handler>, listeners: Vec<Listener>, limits: Limits, mut spawn: S) -> io::Result<Running>
    where
        S: FnMut(std::thread::Builder, Box<dyn FnOnce() + Send + 'static>) -> io::Result<JoinHandle<()>>,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let limits = Arc::new(limits);
        // the streams open are counted in the gate the limits carry (the API asks it before a route that answers a stream runs)
        let streams = limits.streams.clone();
        streams.set_max(limits.max_streams);
        let (tx, rx) = sync_channel::<Box<dyn Conn>>(limits.queue);
        let rx = Arc::new(Mutex::new(rx));
        let (htx, hrx) = sync_channel::<Box<dyn Conn>>(8);
        let admin_threads: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let mut running = Running { stop: stop.clone(), acceptors: Vec::new(), workers: Vec::new(), wakers: Vec::new(), streams: streams.clone(), admin_threads: admin_threads.clone() };
        // `tx` and `htx` are moved into this closure and dropped when it returns, on every path: the workers and the health thread
        // end when every sender is gone, so they must not be held while `Running::stop` joins them.
        let built = (|| -> io::Result<()> {
        {
            let (limits, stop) = (limits.clone(), stop.clone());
            running.workers.push(spawn(std::thread::Builder::new().name("http-health".into()), Box::new(move || health_thread(hrx, limits, stop)))?);
        }
        for i in 0..limits.workers {
            let (rx, handler, limits, stop, streams) = (rx.clone(), handler.clone(), limits.clone(), stop.clone(), streams.clone());
            // A worker runs the parsers (the query language, BASIC) on input from outside.  Each holds its own nesting limit
            // (`limits::QUERY_DEPTH`, `limits::BASIC_DEPTH`) and counts it on the way down; the stack is the room those limits are
            // sized for, a debug build included (address space only: pages are used as they are touched).
            running.workers.push(spawn(std::thread::Builder::new().name(format!("http-worker-{}", i)).stack_size(WORKER_STACK_BYTES), Box::new(move || worker(rx, handler, limits, stop, streams)))?);
        }
        for l in listeners {
            let tx = tx.clone();
            let htx = htx.clone();
            let stop2 = stop.clone();
            let is_admin = matches!(l, Listener::UnixAdmin(..));
            let (handler, limits, streams, admin_threads) = (handler.clone(), limits.clone(), streams.clone(), admin_threads.clone());
            match l {
                Listener::Unix(l, _path) | Listener::UnixAdmin(l, _path) => {
                    let admin = is_admin;
                    // DF-20 W1: a second descriptor of the same socket, owned by the waker, taken before `l` moves into the acceptor
                    let clone = l.try_clone()?;
                    running.acceptors.push(spawn(std::thread::Builder::new().name("http-accept-unix".into()), Box::new(move || {
                        for c in l.incoming() {
                            if stop2.load(Ordering::SeqCst) {
                                break;
                            }
                            if let Ok(c) = c {
                                if admin {
                                    // The administration socket is outside the worker pool: its own thread serves each connection.
                                    let mut g = admin_threads.lock().unwrap_or_else(|e| e.into_inner());
                                    g.retain(|h| !h.is_finished());
                                    if g.len() >= ADMIN_MAX {
                                        drop(g);
                                        refuse_busy(Box::new(crate::conn::AdminUnix(c)));
                                        continue;
                                    }
                                    let (handler, limits, stop, streams) = (handler.clone(), limits.clone(), stop2.clone(), streams.clone());
                                    if let Ok(h) = std::thread::Builder::new().name("http-admin".into()).stack_size(WORKER_STACK_BYTES).spawn(move || serve(Box::new(crate::conn::AdminUnix(c)), &handler, &limits, &stop, &streams)) {
                                        g.push(h);
                                    }
                                } else {
                                    hand_over(&tx, &htx, Box::new(c));
                                }
                            }
                        }
                    }))?);
                    // the waker only after its acceptor exists (DF-19 S2)
                    running.wakers.push(wake_through(WakeClone::Unix(clone)));
                }
                Listener::Tcp(l) => {
                    let clone = l.try_clone()?;
                    running.acceptors.push(spawn(std::thread::Builder::new().name("http-accept-tcp".into()), Box::new(move || {
                        for c in l.incoming() {
                            if stop2.load(Ordering::SeqCst) {
                                break;
                            }
                            if let Ok(c) = c {
                                hand_over(&tx, &htx, Box::new(c));
                            }
                        }
                    }))?);
                    running.wakers.push(wake_through(WakeClone::Tcp(clone)));
                }
            }
        }
        drop(tx);
        drop(htx);
        Ok(())
        })();
        match built {
            Ok(()) => Ok(running),
            Err(e) => {
                running.stop();
                Err(e)
            }
        }
    }
}

/// A second descriptor of a listening socket, held by its waker.
enum WakeClone {
    Unix(UnixListener),
    Tcp(TcpListener),
}

/// DF-20 W1: the waker of one acceptor.  It never connects to anything: it shuts the listener down for reading
/// (`oslayer::shutdown_read`), which ends the blocked `accept` whether or not the socket's file still exists.
fn wake_through(c: WakeClone) -> Box<dyn FnOnce() + Send> {
    Box::new(move || {
        let r = match &c {
            WakeClone::Unix(l) => oslayer::shutdown_read(l),
            WakeClone::Tcp(l) => oslayer::shutdown_read(l),
        };
        if let Err(e) = r {
            eprintln!("stop: cannot wake an acceptor: {}", e);
        }
    })
}

/// Queues the connection for a worker; with every worker busy and the queue full, it goes to the one thread outside the pool, which
/// answers `GET /health` and refuses the rest with 503 (so the liveness answer survives a burst).
fn hand_over(tx: &SyncSender<Box<dyn Conn>>, health: &SyncSender<Box<dyn Conn>>, conn: Box<dyn Conn>) {
    if let Err(TrySendError::Full(c)) | Err(TrySendError::Disconnected(c)) = tx.try_send(conn) {
        if let Err(TrySendError::Full(c)) | Err(TrySendError::Disconnected(c)) = health.try_send(c) {
            refuse_busy(c);
        }
    }
}

/// `503 server.busy`, the registry's problem (JSON) with a `Retry-After` of 2 seconds and a random 0 to 3: what every refusal for want of
/// room is - the full queue here, the open streams, a heavy request past its bound.
pub fn busy_response(detail: &str) -> Response {
    Response::problem(503, "server.busy", detail).header("Retry-After", &crate::retry_after_seconds().to_string())
}

/// Sends the 503 `busy_response` and closes.  A client that is still sending its request (a body, or a request the thread has not read) would be
/// answered with a reset by the kernel if the connection were closed with its data unread, and it would lose the answer: so the answer is
/// written, the sending side is closed, and what the client sends is read for a moment - on a thread of its own, so the acceptor goes on.
fn refuse_busy(mut c: Box<dyn Conn>) {
    let r = busy_response("The server is busy with other work, and nothing was done. Wait for the time in Retry-After and send the request again.");
    if let Body::Bytes(b) = &r.body {
        let _ = c.set_write_timeout(Some(Duration::from_millis(500)));
        let mut out = wire::head_text(503, &r.headers, Some(b.len()), false);
        out.extend_from_slice(b);
        let _ = wire::write_all(c.as_mut(), &out);
    }
    if REFUSING.fetch_add(1, Ordering::SeqCst) < 64 {
        let spawned = std::thread::Builder::new().name("http-refuse".into()).spawn(move || {
            drain_and_close(c);
            REFUSING.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            REFUSING.fetch_sub(1, Ordering::SeqCst);
        }
    } else {
        REFUSING.fetch_sub(1, Ordering::SeqCst);
        c.shutdown_both();
    }
}

/// Reads what the client still sends (at most 1 MiB, at most half a second) so that closing does not reset the connection, then closes.
fn drain_and_close(mut c: Box<dyn Conn>) {
    let end = Instant::now() + Duration::from_millis(500);
    let mut left: usize = 1 << 20;
    let mut buf = [0u8; 16 * 1024];
    let _ = c.set_read_timeout(Some(Duration::from_millis(100)));
    while left > 0 && Instant::now() < end {
        match c.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => left = left.saturating_sub(n),
            Err(_) => break,
        }
    }
    c.shutdown_both();
}

/// The one thread outside the worker pool: a connection the full queue turned away is read here (with the same client timeouts, the
/// header one capped at two seconds so a slow client cannot hold the thread); `GET /health` is answered `{"status":"ok"}`, anything
/// else is `503 server.busy`.
fn health_thread(rx: Receiver<Box<dyn Conn>>, limits: Arc<Limits>, stop: Arc<AtomicBool>) {
    while let Ok(mut conn) = rx.recv() {
        let mut lim = (*limits).clone();
        lim.header_timeout = lim.header_timeout.min(Duration::from_secs(2));
        // this one thread reads one request at a time and answers it 503 or `/health`: it never waits for the body allowance
        lim.bodies = crate::gate::BodyAllowance::unlimited();
        let _ = conn.set_write_timeout(Some(lim.write_timeout));
        let peer = conn.peer_text();
        let chan = wire::Chan { via_unix: conn.is_unix(), peer_uid: conn.peer_uid(), admin: false };
        let mut buf: Vec<u8> = Vec::new();
        match wire::read_request(conn.as_mut(), &mut buf, &lim, &stop, true, &peer, chan) {
            Ok(p) if p.req.method == "GET" && p.req.path == "/health" => {
                let body = b"{\"status\":\"ok\"}".to_vec();
                let mut out = wire::head_text(200, &[("Content-Type".into(), "application/json".into())], Some(body.len()), false);
                out.extend_from_slice(&body);
                let _ = wire::write_all(conn.as_mut(), &out);
                conn.shutdown_both();
            }
            Ok(_) => refuse_busy(conn),
            Err(_) => conn.shutdown_both(),
        }
    }
}

impl Running {
    /// True once a stop has begun.
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// The flag a signal handler may set to ask for a stop (then the owner calls `stop`).
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// Stops accepting, lets requests in flight finish, ends idle connections and streams, and
    /// returns when every thread has gone (streams get 5 seconds).
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        for w in self.wakers {
            w();
        }
        for a in self.acceptors {
            let _ = a.join();
        }
        for w in self.workers {
            let _ = w.join();
        }
        let admin: Vec<JoinHandle<()>> = std::mem::take(&mut *self.admin_threads.lock().unwrap_or_else(|e| e.into_inner()));
        for a in admin {
            let _ = a.join();
        }
        let until = Instant::now() + Duration::from_secs(5);
        while self.streams.open() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn worker(rx: Arc<Mutex<Receiver<Box<dyn Conn>>>>, handler: Arc<dyn Handler>, limits: Arc<Limits>, stop: Arc<AtomicBool>, streams: Arc<StreamGate>) {
    loop {
        let conn = {
            let g = rx.lock().unwrap_or_else(|e| e.into_inner());
            g.recv()
        };
        match conn {
            Ok(c) => {
                if stop.load(Ordering::SeqCst) {
                    c.shutdown_both();
                    continue;
                }
                serve(c, &handler, &limits, &stop, &streams);
            }
            Err(_) => return,
        }
    }
}

/// After a refusal the client may still be sending (a request line or a body larger than the limit): closing at once with
/// that data unread makes the kernel reset the connection, and the client loses the answer.  Read what it sends, for a short
/// time and a bounded amount, until it closes or has read the answer; then the close is clean.
fn linger(conn: &mut dyn Conn) {
    let end = Instant::now() + Duration::from_secs(2);
    let mut left: usize = 8 << 20;
    let mut buf = [0u8; 16 * 1024];
    let _ = conn.set_read_timeout(Some(Duration::from_millis(200)));
    while left > 0 && Instant::now() < end {
        match conn.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => left = left.saturating_sub(n),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => break,
            Err(_) => break,
        }
    }
}

fn serve(mut conn: Box<dyn Conn>, handler: &Arc<dyn Handler>, lim: &Arc<Limits>, stop: &Arc<AtomicBool>, streams: &Arc<StreamGate>) {
    let _ = conn.set_write_timeout(Some(lim.write_timeout));
    let peer = conn.peer_text();
    let chan = wire::Chan { via_unix: conn.is_unix(), peer_uid: conn.peer_uid(), admin: conn.admin_channel() };
    let mut buf: Vec<u8> = Vec::new();
    let mut first = true;
    loop {
        let mut parsed = match wire::read_request(conn.as_mut(), &mut buf, lim, stop, first, &peer, chan) {
            Ok(p) => p,
            Err(Fail::Silent) => break,
            Err(Fail::Busy) => {
                // no room in the body allowance: said before the body is read, and the connection closes
                handler.protocol_error(&peer, 503, "server.busy");
                let r = busy_response("The server holds as many large request bodies as it may, and nothing was done. Wait for the time in Retry-After and send the request again.");
                if let Body::Bytes(b) = &r.body {
                    let mut out = wire::head_text(503, &r.headers, Some(b.len()), false);
                    out.extend_from_slice(b);
                    let _ = wire::write_all(conn.as_mut(), &out);
                }
                linger(conn.as_mut());
                break;
            }
            Err(Fail::Refuse { status, code, detail }) => {
                handler.protocol_error(&peer, status, code);
                let r = Response::problem(status, code, detail);
                if let Body::Bytes(b) = &r.body {
                    let mut out = wire::head_text(status, &r.headers, Some(b.len()), false);
                    out.extend_from_slice(b);
                    let _ = wire::write_all(conn.as_mut(), &out);
                }
                linger(conn.as_mut());
                break;
            }
        };
        first = false;
        // While the request is handled the handler may ask whether the client has hung up (a waiting request does); the descriptor is
        // asked about only until the handler returns.
        let handling = Arc::new(AtomicBool::new(true));
        if let Some(fd) = conn.raw_fd() {
            let h = handling.clone();
            parsed.req.client = crate::ClientProbe::new(Arc::new(move || h.load(Ordering::SeqCst) && oslayer::peer_hung_up(fd)));
        }
        let resp = match catch_unwind(AssertUnwindSafe(|| handler.handle(&parsed.req))) {
            Ok(r) => r,
            Err(_) => Response::problem(500, "server.internal", "an internal error occurred"),
        };
        handling.store(false, Ordering::SeqCst);
        let keep = parsed.keep_alive && !stop.load(Ordering::SeqCst);
        match resp.body {
            Body::Bytes(b) => {
                let head = wire::head_text(resp.status, &resp.headers, Some(b.len()), keep);
                let mut out = head;
                if !parsed.head_only && resp.status != 204 && resp.status != 304 {
                    out.extend_from_slice(&b);
                }
                if wire::write_all(conn.as_mut(), &out).is_err() {
                    break;
                }
            }
            Body::Stream(f) => {
                if !streams.try_open() {
                    let r = busy_response("Too many streams are open, and nothing was done. Wait for the time in Retry-After and send the request again.");
                    if let Body::Bytes(b) = &r.body {
                        let mut out = wire::head_text(503, &r.headers, Some(b.len()), false);
                        out.extend_from_slice(b);
                        let _ = wire::write_all(conn.as_mut(), &out);
                    }
                    break;
                }
                let mut headers = resp.headers.clone();
                headers.push(("Cache-Control".into(), "no-store".into()));
                let head = wire::head_text(resp.status, &headers, None, false);
                if wire::write_all(conn.as_mut(), &head).is_err() {
                    streams.close();
                    break;
                }
                let Ok(clone) = conn.try_clone_conn() else {
                    streams.close();
                    break;
                };
                let mut sink = Sink { conn: clone, stop: stop.clone() };
                let counter = streams.clone();
                let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
                    let c2 = counter.clone();
                    let _ = catch_unwind(AssertUnwindSafe(|| f(&mut sink)));
                    sink.conn.shutdown_both();
                    c2.close();
                });
                if spawned.is_err() {
                    streams.close();
                }
                // The stream thread owns the connection from here; this worker is free.
                return;
            }
        }
        if !keep {
            break;
        }
    }
    conn.shutdown_both();
}

/// DF-20: a stop returns even when its socket's file or folder is gone (a hang fails the test, it never hangs the run).
#[cfg(test)]
mod df20_tests {
    use super::*;
    use crate::Request;

    struct Nil;
    impl Handler for Nil {
        fn handle(&self, _req: &Request) -> Response {
            Response::problem(404, "none", "none")
        }
    }

    fn limits() -> Limits {
        let mut l = Limits::default();
        l.workers = 2;
        l
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wmv-df20-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Runs the stop on a thread and waits for it at most 10 seconds.
    fn stops_within_10s(run: Running) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            run.stop();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(10)).is_ok()
    }

    #[test]
    fn df20_a_unix_server_stops_with_its_folder_removed() {
        let dir = scratch("a");
        let sock = dir.join("s");
        let ls = vec![Listener::Unix(UnixListener::bind(&sock).unwrap(), sock.clone())];
        let run = Server::start(Arc::new(Nil), ls, limits()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(stops_within_10s(run), "the stop did not return");
    }

    #[test]
    fn df20_b_a_tcp_server_stops() {
        let ls = vec![Listener::Tcp(TcpListener::bind(("127.0.0.1", 0)).unwrap())];
        let run = Server::start(Arc::new(Nil), ls, limits()).unwrap();
        assert!(stops_within_10s(run), "the stop did not return");
    }

    #[test]
    fn df20_c_an_admin_socket_server_stops_with_its_folder_removed() {
        let dir = scratch("c");
        let (s, a) = (dir.join("s"), dir.join("admin.sock"));
        let ls = vec![Listener::Unix(UnixListener::bind(&s).unwrap(), s.clone()), Listener::UnixAdmin(UnixListener::bind(&a).unwrap(), a.clone())];
        let run = Server::start(Arc::new(Nil), ls, limits()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(stops_within_10s(run), "the stop did not return");
    }

    #[test]
    fn df20_h_a_failed_start_with_its_folder_removed_returns() {
        let dir = scratch("h");
        let sock = dir.join("s");
        let ls = vec![Listener::Unix(UnixListener::bind(&sock).unwrap(), sock.clone()), Listener::Tcp(TcpListener::bind(("127.0.0.1", 0)).unwrap())];
        let (tx, rx) = std::sync::mpsc::channel();
        let d2 = dir.clone();
        std::thread::spawn(move || {
            let mut calls = 0usize;
            // health + two workers + the Unix acceptor = four spawns; the fifth (the TCP acceptor) removes the folder, then fails
            let r = Server::start_with(Arc::new(Nil), ls, limits(), |b, f| {
                calls += 1;
                if calls == 5 {
                    let _ = std::fs::remove_dir_all(&d2);
                    return Err(io::Error::other("injected spawn failure"));
                }
                b.spawn(f)
            });
            let _ = tx.send(r.is_err());
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).expect("the failed start did not return"), true);
    }
}

/// DF-19 S2: a spawn that fails leaves no thread of the start behind.
#[cfg(test)]
mod df19_tests {
    use super::*;
    use crate::Request;

    struct Nil;
    impl Handler for Nil {
        fn handle(&self, _req: &Request) -> Response {
            Response::problem(404, "none", "none")
        }
    }

    /// Counts the threads of one start that are alive: a guard moves into each thread's closure and goes with it, run or not.
    struct Live(Arc<AtomicUsize>);
    impl Live {
        fn new(n: &Arc<AtomicUsize>) -> Live {
            n.fetch_add(1, Ordering::SeqCst);
            Live(n.clone())
        }
    }
    impl Drop for Live {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// One health thread, two workers, a Unix and two TCP acceptors: six spawns.
    fn listeners(sock: &std::path::Path) -> (Vec<Listener>, Vec<std::net::SocketAddr>) {
        let (a, b) = (TcpListener::bind(("127.0.0.1", 0)).unwrap(), TcpListener::bind(("127.0.0.1", 0)).unwrap());
        let addrs = vec![a.local_addr().unwrap(), b.local_addr().unwrap()];
        let _ = std::fs::remove_file(sock);
        (vec![Listener::Unix(UnixListener::bind(sock).unwrap(), sock.to_path_buf()), Listener::Tcp(a), Listener::Tcp(b)], addrs)
    }

    #[test]
    fn df19_c_a_spawn_failing_at_any_position_leaves_no_thread_and_frees_the_port() {
        let sock = std::env::temp_dir().join(format!("wmv-df19-{}.sock", std::process::id()));
        for k in 1..=7usize {
            let (ls, addrs) = listeners(&sock);
            let live = Arc::new(AtomicUsize::new(0));
            let mut calls = 0usize;
            let mut limits = Limits::default();
            limits.workers = 2;
            let counter = live.clone();
            let r = Server::start_with(Arc::new(Nil), ls, limits, |b, f| {
                calls += 1;
                if calls == k {
                    return Err(io::Error::other("injected spawn failure"));
                }
                let g = Live::new(&counter);
                b.spawn(move || {
                    let _g = g;
                    f()
                })
            });
            if k <= 6 {
                assert!(r.is_err(), "K={}: the start was expected to fail", k);
                assert_eq!(live.load(Ordering::SeqCst), 0, "K={}: a thread of the failed start is left", k);
                for a in &addrs {
                    drop(TcpListener::bind(a).unwrap_or_else(|e| panic!("K={}: the port is not free: {}", k, e)));
                }
            } else {
                // no failure: the start works and stops clean
                let run = r.unwrap_or_else(|e| panic!("K={}: {}", k, e));
                assert!(live.load(Ordering::SeqCst) > 0);
                run.stop();
                assert_eq!(live.load(Ordering::SeqCst), 0);
            }
        }
        let _ = std::fs::remove_file(&sock);
    }
}
