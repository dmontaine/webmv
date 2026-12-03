// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Heavy work by slots (self-configuration stage 2a, `cleanroom/shared/selfconfig-design.md` section 3 and 3a; names rows 70-76, 95-105).
//!
//! A heavy request - a program run (`call`, a job), a handler or a computed field marked heavy - takes ONE slot before it starts and
//! gives it back when it ends; BASIC nested inside it (a CALL, a trigger) runs in that slot.  A request waits for a free slot, never
//! longer than `run.wait_seconds`, and never counts the wait as run time; past the waiters' bound it is refused at once with
//! `503 server.busy`, before anything ran.  The queue is served by principal, fewest running first, so one person cannot take every
//! slot; one slot is always a signed-in person's while one waits; a start waits for the memory it needs.

use auth::jx;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use text::json::Json;

/// Who asks: a signed-in person (a session, a token), or a job, an agent or the server's own maintenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Person,
    Job,
}

/// Why a heavy request was not admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Busy {
    /// Too many heavy requests are running and waiting already.
    Bound,
    /// The wait for a slot passed `run.wait_seconds`.
    Waited,
    /// The client of the waiting request went away: it never ran (names row 73).
    Gone,
}

struct Ticket {
    id: u64,
    principal: String,
    class: Class,
    granted: bool,
}

#[derive(Default)]
struct State {
    max: usize,
    bound: usize,
    workers: usize,
    running: usize,
    job_running: usize,
    by_principal: HashMap<String, (usize, usize)>,
    queue: Vec<Ticket>,
    next_id: u64,
    started: u64,
    dropped: u64,
    /// Large queries (a scan of more than 100,000 records) that took a slot of their own (also counted in `started`).
    large_queries: u64,
    peak_running: usize,
    peak_waiting: usize,
}

/// What admission asks of memory: `(free bytes, what one run costs)`; None: no limit is known.
pub type MemoryProbe = Arc<dyn Fn() -> Option<(u64, u64)> + Send + Sync>;

pub struct Heavy {
    st: Mutex<State>,
    cv: Condvar,
    probe: Mutex<Option<MemoryProbe>>,
}

thread_local! {
    /// True while this thread already holds a slot: BASIC nested in a heavy request shares its parent's slot and never takes another.
    static HOLDING: Cell<bool> = const { Cell::new(false) };
    /// Who the request being served on this thread is from (set by the router for the length of the request).
    static CURRENT: std::cell::RefCell<Option<(String, Class)>> = const { std::cell::RefCell::new(None) };
}

/// Sets the principal of the request on this thread until the guard drops.
pub struct CurrentGuard(Option<(String, Class)>);

pub fn set_current(principal: &str, class: Class) -> CurrentGuard {
    CurrentGuard(CURRENT.with(|c| c.replace(Some((principal.to_string(), class)))))
}

impl Drop for CurrentGuard {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = self.0.take());
    }
}

pub fn current() -> Option<(String, Class)> {
    CURRENT.with(|c| c.borrow().clone())
}

type ClientGone = Arc<dyn Fn() -> bool + Send + Sync>;

thread_local! {
    /// Asks whether the client of the request being served on this thread has hung up (set by the router for the length of the request).
    static CLIENT: std::cell::RefCell<Option<ClientGone>> = const { std::cell::RefCell::new(None) };
}

/// Sets the question "has the client of this request gone?" until the guard drops.
pub struct ClientGuard(Option<ClientGone>);

pub fn set_client(probe: Option<ClientGone>) -> ClientGuard {
    ClientGuard(CLIENT.with(|c| c.replace(probe)))
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        CLIENT.with(|c| *c.borrow_mut() = self.0.take());
    }
}

/// True when the request being served on this thread has a client that has hung up.
pub fn client_gone() -> bool {
    CLIENT.with(|c| c.borrow().as_ref().is_some_and(|f| f()))
}

/// A slot held; it is given back when this drops.  `None` inside means the thread already held one (nested work).
pub struct Slot {
    heavy: Option<Arc<Heavy>>,
    principal: String,
    class: Class,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(h) = self.heavy.take() {
            HOLDING.with(|x| x.set(false));
            h.release(&self.principal, self.class);
            // freed memory goes back to the system after a heavy run (names row 108)
            oslayer::give_memory_back();
        }
    }
}

impl Slot {
    /// True when this guard holds a slot of its own (it is false for work nested in a slot already held).
    pub fn own(&self) -> bool {
        self.heavy.is_some()
    }
}

impl Default for Heavy {
    fn default() -> Heavy {
        Heavy::new()
    }
}

impl Heavy {
    pub fn new() -> Heavy {
        Heavy { st: Mutex::new(State { max: 1, bound: 8, ..Default::default() }), cv: Condvar::new(), probe: Mutex::new(None) }
    }

    /// The slots there are and the most heavy requests (running plus waiting) there may be.
    pub fn configure(&self, max: usize, bound: usize) {
        let mut s = self.st.lock().unwrap_or_else(|e| e.into_inner());
        s.max = max.max(1);
        s.bound = bound.max(1);
        self.dispatch(&mut s);
        drop(s);
        self.cv.notify_all();
    }

    /// The HTTP workers there are: running plus waiting heavy requests never pass three quarters of them (a person with no place may
    /// take one beyond the bound).  Until it is set, twice the bound is assumed (the bound is half the workers).
    pub fn set_workers(&self, workers: usize) {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).workers = workers;
    }

    pub fn max(&self) -> usize {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).max
    }

    pub fn set_memory_probe(&self, p: Option<MemoryProbe>) {
        *self.probe.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }

    fn headroom(&self, running: usize) -> bool {
        if running == 0 {
            return true;
        }
        let p = self.probe.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match p.and_then(|f| f()) {
            Some((free, cost)) => free > cost,
            None => true,
        }
    }

    /// Hands free slots to the waiters that may have them; the caller holds the lock.
    fn dispatch(&self, s: &mut State) {
        loop {
            if s.running >= s.max || s.queue.iter().all(|t| t.granted) {
                return;
            }
            if !self.headroom(s.running) {
                return;
            }
            let person_waits = s.queue.iter().any(|t| !t.granted && t.class == Class::Person);
            let others_wait = |s: &State, who: &str| s.queue.iter().any(|t| !t.granted && t.principal != who);
            let job_cap = s.max.saturating_sub(1);
            let cap = s.max.saturating_sub(1).max(1);
            // With two slots or more one slot is never given to a job (or an agent, or maintenance), whether or not a person waits at that
            // moment: a person who arrives is served at once, not after a run ends.  A principal holds at most `max(1, slots - 1)` while
            // anyone else waits (a lone person may use every slot); the next free slot then goes to the one who holds the fewest.  With one
            // slot there is nothing to hold back: a person goes to the head of the queue.
            let reserve = s.max >= 2;
            let mut best: Option<usize> = None;
            for (i, t) in s.queue.iter().enumerate() {
                if t.granted {
                    continue;
                }
                // jobs, agents and maintenance together hold at most slots - 1 (with one slot a person goes first)
                if t.class == Class::Job && (if reserve { s.job_running >= job_cap } else { person_waits }) {
                    continue;
                }
                let mine = s.by_principal.get(&t.principal).map_or(0, |x| x.0);
                // one principal holds at most max(1, slots - 1)
                // (only while someone else waits - names rows 102 and 103: a lone person may use every slot the pin gives)
                if mine >= cap && others_wait(s, &t.principal) {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some(b) => {
                        let bt = &s.queue[b];
                        let bm = s.by_principal.get(&bt.principal).map_or(0, |x| x.0);
                        (mine, t.class != Class::Person) < (bm, bt.class != Class::Person)
                    }
                };
                if better {
                    best = Some(i);
                }
            }
            let Some(i) = best else { return };
            let (principal, class) = (s.queue[i].principal.clone(), s.queue[i].class);
            s.queue[i].granted = true;
            s.running += 1;
            if class == Class::Job {
                s.job_running += 1;
            }
            s.started += 1;
            s.peak_running = s.peak_running.max(s.running);
            let e = s.by_principal.entry(principal).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.saturating_sub(1);
            self.cv.notify_all();
        }
    }

    fn release(&self, principal: &str, class: Class) {
        let mut s = self.st.lock().unwrap_or_else(|e| e.into_inner());
        s.running = s.running.saturating_sub(1);
        if class == Class::Job {
            s.job_running = s.job_running.saturating_sub(1);
        }
        if let Some(e) = s.by_principal.get_mut(principal) {
            e.0 = e.0.saturating_sub(1);
            if *e == (0, 0) {
                s.by_principal.remove(principal);
            }
        }
        // (a granted ticket stays until its own waiter wakes and takes it: removing it here would leave that waiter waiting for ever)
        self.dispatch(&mut s);
        drop(s);
        self.cv.notify_all();
    }

    /// Takes a slot for `principal`.  `wait`: how long to wait for one (None: as long as it takes - a job); `bounded`: refuse at once
    /// when the heavy requests running and waiting already fill the bound (an HTTP request holds a worker while it waits, a job does not).
    pub fn acquire(self: &Arc<Heavy>, principal: &str, class: Class, wait: Option<Duration>, bounded: bool) -> Result<Slot, Busy> {
        self.acquire_unless_gone(principal, class, wait, bounded, None)
    }

    /// As `acquire`; `gone` tells whether the client of the waiting request has gone (looked at while it waits, a few times a second): a
    /// waiter whose client has gone leaves the queue, never runs and is counted in `dropped`.
    pub fn acquire_unless_gone(self: &Arc<Heavy>, principal: &str, class: Class, wait: Option<Duration>, bounded: bool, gone: Option<&dyn Fn() -> bool>) -> Result<Slot, Busy> {
        if HOLDING.with(|x| x.get()) {
            return Ok(Slot { heavy: None, principal: principal.to_string(), class });
        }
        let deadline = wait.map(|w| Instant::now() + w);
        let mut s = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let used = s.running + s.queue.iter().filter(|t| !t.granted).count();
        if bounded && used >= s.bound {
            // a principal holding no place at all (nothing running or waiting) is admitted one place even when the bound is full, as long
            // as running plus waiting stays at most three quarters of the workers (a quarter stays free of heavy work); anyone else is
            // refused at once
            let holds = s.by_principal.get(principal).is_some_and(|x| x.0 + x.1 > 0);
            let workers = if s.workers == 0 { s.bound * 2 } else { s.workers };
            if holds || (used + 1) * 4 > workers * 3 {
                return Err(Busy::Bound);
            }
        }
        // (no per-person cap: one person alone may use the whole bound)
        let id = s.next_id;
        s.next_id += 1;
        s.queue.push(Ticket { id, principal: principal.to_string(), class, granted: false });
        s.by_principal.entry(principal.to_string()).or_insert((0, 0)).1 += 1;
        let waiting = s.queue.iter().filter(|t| !t.granted).count();
        s.peak_waiting = s.peak_waiting.max(waiting);
        self.dispatch(&mut s);
        loop {
            if s.queue.iter().any(|t| t.id == id && t.granted) {
                s.queue.retain(|t| t.id != id);
                HOLDING.with(|x| x.set(true));
                return Ok(Slot { heavy: Some(self.clone()), principal: principal.to_string(), class });
            }
            if gone.is_some_and(|g| g()) {
                s.queue.retain(|t| t.id != id);
                if let Some(e) = s.by_principal.get_mut(principal) {
                    e.1 = e.1.saturating_sub(1);
                    if *e == (0, 0) {
                        s.by_principal.remove(principal);
                    }
                }
                s.dropped += 1;
                return Err(Busy::Gone);
            }
            let left = match deadline {
                Some(d) => match d.checked_duration_since(Instant::now()) {
                    Some(l) if !l.is_zero() => l,
                    _ => {
                        s.queue.retain(|t| t.id != id);
                        if let Some(e) = s.by_principal.get_mut(principal) {
                            e.1 = e.1.saturating_sub(1);
                            if *e == (0, 0) {
                                s.by_principal.remove(principal);
                            }
                        }
                        return Err(Busy::Waited);
                    }
                },
                None => Duration::from_secs(3600),
            };
            // memory may free up with no event of ours: look again a few times a second
            let step = left.min(Duration::from_millis(250));
            let (g, _) = self.cv.wait_timeout(s, step).unwrap_or_else(|e| e.into_inner());
            s = g;
            self.dispatch(&mut s);
        }
    }

    /// Counts a large query that took a slot of its own (names row 137).
    pub fn note_large_query(&self) {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).large_queries += 1;
    }

    /// The usage document (names rows 70-75; W0 removed `parked` and `parked_bytes`: a run never waits for a line).
    pub fn usage(&self) -> Json {
        let s = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let waiting = s.queue.iter().filter(|t| !t.granted).count();
        let mut who: Vec<(&String, &(usize, usize))> = s.by_principal.iter().collect();
        who.sort();
        jx::obj(vec![(
            "heavy",
            jx::obj(vec![
                ("running", jx::n(s.running as u64)),
                ("waiting", jx::n(waiting as u64)),
                ("max", jx::n(s.max as u64)),
                ("started", jx::n(s.started)),
                ("dropped", jx::n(s.dropped)),
                ("large_queries", jx::n(s.large_queries)),
                ("peak_running", jx::n(s.peak_running as u64)),
                ("peak_waiting", jx::n(s.peak_waiting as u64)),
                ("by_principal", Json::Obj(who.into_iter().map(|(k, (r, w))| (k.clone(), jx::obj(vec![("running", jx::n(*r as u64)), ("waiting", jx::n(*w as u64))]))).collect())),
            ]),
        )])
    }
}

/// The seconds a refused burst is told to wait: 2 and a random 0 to 3, so it does not return as one (names row 77).
pub fn retry_after() -> u64 {
    http::retry_after_seconds()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heavy(max: usize, bound: usize) -> Arc<Heavy> {
        let h = Arc::new(Heavy::new());
        h.configure(max, bound);
        h
    }

    /// Asks for a slot as another request (its own thread) would; the slot is given back at once.  (A thread that holds a slot shares it with
    /// whatever it asks for next, so a second party is always another thread.)
    fn other(h: &Arc<Heavy>, who: &'static str, class: Class, wait: Option<Duration>, bounded: bool) -> Result<bool, Busy> {
        let h = h.clone();
        std::thread::spawn(move || h.acquire(who, class, wait, bounded).map(|s| s.own())).join().unwrap()
    }

    #[test]
    fn a_slot_is_taken_and_given_back_and_counted() {
        let h = heavy(1, 4);
        let s = h.acquire("ann", Class::Person, Some(Duration::from_secs(1)), true).expect("a free slot");
        assert!(s.own());
        let u = h.usage().to_text();
        assert!(u.contains("\"running\":1") && u.contains("\"started\":1") && u.contains("\"ann\":{\"running\":1,\"waiting\":0}"), "{}", u);
        drop(s);
        let u = h.usage().to_text();
        assert!(u.contains("\"running\":0") && u.contains("\"peak_running\":1") && u.contains("\"by_principal\":{}"), "{}", u);
    }

    #[test]
    fn a_large_query_is_counted_in_the_usage_beside_started() {
        // row 137: `large_queries` counts the large queries that took a slot of their own (they count in `started` too)
        let h = heavy(1, 4);
        assert!(h.usage().to_text().contains("\"large_queries\":0"));
        let s = h.acquire("ann", Class::Person, Some(Duration::from_millis(100)), true).unwrap();
        assert!(s.own());
        h.note_large_query();
        let u = h.usage().to_text();
        assert!(u.contains("\"large_queries\":1") && u.contains("\"started\":1"), "{}", u);
    }

    #[test]
    fn work_nested_in_a_slot_shares_it() {
        let h = heavy(1, 4);
        let outer = h.acquire("ann", Class::Person, Some(Duration::from_millis(100)), true).unwrap();
        let inner = h.acquire("ann", Class::Person, Some(Duration::from_millis(100)), true).expect("nested: no second slot, no deadlock");
        assert!(outer.own() && !inner.own());
        drop(inner);
        assert!(h.usage().to_text().contains("\"running\":1"));
    }

    #[test]
    fn a_second_request_waits_and_one_past_the_wait_is_refused() {
        let h = heavy(1, 4);
        let h2 = h.clone();
        let t = std::thread::spawn(move || {
            let s = h2.acquire("ann", Class::Person, Some(Duration::from_secs(1)), true).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            drop(s);
        });
        std::thread::sleep(Duration::from_millis(60));
        // bob waits for ann's slot and gets it
        let t0 = Instant::now();
        let s = h.acquire("bob", Class::Person, Some(Duration::from_secs(5)), true).expect("waits, then runs");
        assert!(t0.elapsed() >= Duration::from_millis(150), "{:?}", t0.elapsed());
        // a third, with the slot held for longer than it will wait, is refused
        let r = other(&h, "cy", Class::Person, Some(Duration::from_millis(100)), true);
        assert_eq!(r.err(), Some(Busy::Waited));
        drop(s);
        t.join().unwrap();
    }

    #[test]
    fn past_the_bound_the_refusal_is_at_once() {
        let h = heavy(1, 1);
        let s = h.acquire("ann", Class::Person, Some(Duration::from_secs(1)), true).unwrap();
        let t0 = Instant::now();
        assert_eq!(other(&h, "bob", Class::Person, Some(Duration::from_secs(30)), true).err(), Some(Busy::Bound));
        assert!(t0.elapsed() < Duration::from_secs(1));
        // a job is not held to the bound: it waits
        let h2 = h.clone();
        let j = std::thread::spawn(move || h2.acquire("nightly", Class::Job, None, false).map(|s| s.own()));
        std::thread::sleep(Duration::from_millis(100));
        drop(s);
        assert_eq!(j.join().unwrap().ok(), Some(true));
    }

    #[test]
    fn with_one_slot_a_person_goes_before_a_job_and_with_two_one_is_kept_for_a_person() {
        let h = heavy(1, 8);
        let first = h.acquire("ann", Class::Person, Some(Duration::from_secs(1)), true).unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut ts = Vec::new();
        for (who, class) in [("nightly", Class::Job), ("bob", Class::Person)] {
            let (h, order) = (h.clone(), order.clone());
            ts.push(std::thread::spawn(move || {
                let s = h.acquire(who, class, Some(Duration::from_secs(10)), false).unwrap();
                order.lock().unwrap().push(who);
                std::thread::sleep(Duration::from_millis(50));
                drop(s);
            }));
            std::thread::sleep(Duration::from_millis(80));
        }
        drop(first);
        for t in ts {
            t.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec!["bob", "nightly"], "the person, who came second, went first");
        // two slots: two jobs hold one slot only while a person waits
        let h = heavy(2, 8);
        let j1 = h.acquire("n1", Class::Job, None, false).unwrap();
        let h2 = h.clone();
        let j2 = std::thread::spawn(move || {
            let s = h2.acquire("n2", Class::Job, None, false).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            drop(s);
        });
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(other(&h, "ann", Class::Person, Some(Duration::from_secs(5)), true), Ok(true), "the person gets the second slot");
        drop(j1);
        j2.join().unwrap();
    }

    /// Holds a slot of `who` for `hold`, from its own thread: Ok(waited) or the refusal.
    fn hold_from_thread(h: &Arc<Heavy>, who: &'static str, class: Class, wait: Option<Duration>, hold: Duration) -> std::thread::JoinHandle<Result<Duration, Busy>> {
        let h = h.clone();
        std::thread::spawn(move || {
            let t = Instant::now();
            let s = h.acquire(who, class, wait, class == Class::Person)?;
            let waited = t.elapsed();
            std::thread::sleep(hold);
            drop(s);
            Ok(waited)
        })
    }

    /// A run on its own thread that asks for a slot, says when it has one (`running`), and holds it until it is told to let go (`release`).
    struct Held {
        acquired: std::sync::mpsc::Receiver<()>,
        let_go: std::sync::mpsc::Sender<()>,
        thread: std::thread::JoinHandle<Result<(), Busy>>,
    }

    impl Held {
        fn start(h: &Arc<Heavy>, who: &'static str) -> Held {
            let h = h.clone();
            let (tx, acquired) = std::sync::mpsc::channel();
            let (let_go, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let s = h.acquire(who, Class::Person, Some(Duration::from_secs(30)), true)?;
                tx.send(()).unwrap();
                let _ = rx.recv();
                drop(s);
                Ok(())
            });
            Held { acquired, let_go, thread }
        }
        /// Waits (without a clock to be wrong) until the run holds its slot.
        fn running(&self) {
            self.acquired.recv_timeout(Duration::from_secs(30)).expect("the run was given its slot");
        }
        fn release(&self) {
            let _ = self.let_go.send(());
        }
        fn finish(self) -> Result<(), Busy> {
            self.thread.join().unwrap()
        }
    }

    /// Waits until the usage shows `want`, and returns it; a state that never comes fails the test after thirty seconds.
    fn until_usage(h: &Arc<Heavy>, want: &str) -> String {
        let t0 = Instant::now();
        loop {
            let u = h.usage().to_text();
            if u.contains(want) {
                return u;
            }
            assert!(t0.elapsed() < Duration::from_secs(30), "waited for {} in {}", want, u);
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_lone_persons_burst_fills_the_bound_and_a_person_with_no_place_gets_one_more() {
        // fix round 2 item 2: bound 8 (16 workers), three slots; ann sends 8 at once, bob one run after them
        let h = heavy(3, 8);
        h.set_workers(16);
        let ann: Vec<_> = (0..8).map(|_| hold_from_thread(&h, "ann", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(300))).collect();
        std::thread::sleep(Duration::from_millis(100));
        // nobody else waits: a lone person uses every slot there is
        let u = h.usage().to_text();
        assert!(u.contains("\"ann\":{\"running\":3,"), "{}", u);
        let t = Instant::now();
        let bob = hold_from_thread(&h, "bob", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(400));
        std::thread::sleep(Duration::from_millis(50));
        // running plus waiting is the whole bound for her (8 of 8), and bob's run is the ninth place
        let u = h.usage().to_text();
        assert!(u.contains("\"running\":3,\"waiting\":6,"), "{}", u);
        // a second run of bob's while the bound is full, and a ninth of ann's, are refused at once
        assert_eq!(other(&h, "bob", Class::Person, Some(Duration::from_secs(10)), true).err(), Some(Busy::Bound));
        assert_eq!(other(&h, "ann", Class::Person, Some(Duration::from_secs(10)), true).err(), Some(Busy::Bound));
        let waited = bob.join().unwrap().expect("bob's single run is admitted and served");
        // bob goes ahead of ann's five queued runs: the first slot that frees (at 300 ms from the start) is his, not after 600 ms
        assert!(waited < Duration::from_millis(400), "the next free slot is bob's: {:?} / {:?}", waited, t.elapsed());
        let rs: Vec<_> = ann.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(rs.iter().all(|r| r.is_ok()), "all eight of a lone person's runs are served: {:?}", rs);
        let u = h.usage().to_text();
        assert!(u.contains("\"peak_running\":3"), "{}", u);
    }

    #[test]
    fn a_lone_persons_eight_runs_in_a_bound_of_eight_are_never_refused() {
        // fix round 2 item 2 (the regression): nobody else asks, so all eight queue and finish
        let h = heavy(2, 8);
        h.set_workers(16);
        let ann: Vec<_> = (0..8).map(|_| hold_from_thread(&h, "ann", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(50))).collect();
        std::thread::sleep(Duration::from_millis(20));
        let u = h.usage().to_text();
        assert!(u.contains("\"running\":2,\"waiting\":6,"), "all eight are in: {}", u);
        for r in ann.into_iter().map(|t| t.join().unwrap()) {
            assert!(r.is_ok(), "{:?}", r);
        }
    }

    #[test]
    fn past_three_quarters_of_the_workers_even_a_person_with_no_place_is_refused() {
        // bound 2 (4 workers): 3 places is three quarters; the fourth is refused whoever asks
        let h = heavy(1, 2);
        h.set_workers(4);
        let first = hold_from_thread(&h, "ann", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(30));
        let second = hold_from_thread(&h, "ann", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(30));
        let third = hold_from_thread(&h, "bob", Class::Person, Some(Duration::from_secs(10)), Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(other(&h, "cy", Class::Person, Some(Duration::from_secs(10)), true).err(), Some(Busy::Bound));
        for t in [first, second, third] {
            assert!(t.join().unwrap().is_ok());
        }
    }

    #[test]
    fn the_caps_are_kept_at_start_a_freed_slot_goes_to_the_waiter() {
        // fix round 2 item 3: three slots, ann holds all three (nobody waits: allowed), bob arrives; when one of ann's runs ends the slot is
        // bob's, and until he is served ann holds at most two
        // D-2026-12-03-1: no clock decides anything.  Every run holds its slot until the test sends it a signal, and the test moves on
        // only when the usage shows the state it waits for (it cannot be "late": a late thread only makes the wait longer).
        let h = heavy(3, 8);
        h.set_workers(16);
        let mut ann = Vec::new();
        for _ in 0..3 {
            ann.push(Held::start(&h, "ann"));
        }
        for a in &ann {
            a.running();
        }
        for _ in 0..2 {
            ann.push(Held::start(&h, "ann"));
        }
        let u = until_usage(&h, "\"ann\":{\"running\":3,\"waiting\":2}");
        assert!(u.contains("\"ann\":{\"running\":3,\"waiting\":2}"), "a lone person is not stopped: {}", u);
        let bob = Held::start(&h, "bob");
        let u = until_usage(&h, "\"bob\":{\"running\":0,\"waiting\":1}");
        assert!(u.contains("\"ann\":{\"running\":3,"), "a run going is never stopped: {}", u);
        // one of ann's runs ends: the freed slot is bob's, and ann holds two of the three until bob is served
        ann[0].release();
        bob.running();
        let u = h.usage().to_text();
        assert!(u.contains("\"bob\":{\"running\":1,\"waiting\":0}") && u.contains("\"ann\":{\"running\":2,\"waiting\":2}"), "{}", u);
        bob.release();
        for a in &ann {
            a.release();
        }
        assert!(bob.finish().is_ok());
        for a in ann {
            assert!(a.finish().is_ok());
        }
    }

    #[test]
    fn while_someone_else_waits_one_person_holds_at_most_slots_minus_one() {
        // fix round 1 item 8 (b): two slots; ann has one running and one more waiting, bob waits for a slot: the freed slot is bob's
        let h = heavy(2, 8);
        let a1 = h.acquire("ann", Class::Person, Some(Duration::from_secs(5)), true).unwrap();
        let a2 = h.acquire("ann", Class::Person, Some(Duration::from_secs(5)), true).unwrap();
        let (h1, h2) = (h.clone(), h.clone());
        let ann3 = std::thread::spawn(move || h1.acquire("ann", Class::Person, Some(Duration::from_secs(5)), true).map(|s| s.own()).is_ok());
        std::thread::sleep(Duration::from_millis(50));
        let bob = std::thread::spawn(move || {
            let t = Instant::now();
            let s = h2.acquire("bob", Class::Person, Some(Duration::from_secs(5)), true).unwrap();
            let w = t.elapsed();
            drop(s);
            w
        });
        std::thread::sleep(Duration::from_millis(100));
        drop(a1);
        let w = bob.join().unwrap();
        assert!(w < Duration::from_millis(500), "bob took the slot ann gave back: {:?}", w);
        drop(a2);
        assert!(ann3.join().unwrap());
    }

    #[test]
    fn jobs_hold_at_most_slots_minus_one_so_a_person_who_arrives_is_served_at_once() {
        // fix round 1 item 8 (c): three slots, three jobs at once, then a person
        let h = heavy(3, 8);
        let jobs: Vec<_> = (0..3).map(|i| hold_from_thread(&h, ["j1", "j2", "j3"][i], Class::Job, None, Duration::from_millis(500))).collect();
        std::thread::sleep(Duration::from_millis(100));
        let u = h.usage().to_text();
        assert!(u.contains("\"running\":2,\"waiting\":1,"), "two jobs run, the third waits: {}", u);
        let p = hold_from_thread(&h, "ann", Class::Person, Some(Duration::from_secs(5)), Duration::from_millis(20));
        let waited = p.join().unwrap().unwrap();
        assert!(waited < Duration::from_millis(150), "served at once, not after a job: {:?}", waited);
        for j in jobs {
            j.join().unwrap().unwrap();
        }
    }

    #[test]
    fn a_waiter_whose_client_has_gone_is_dropped_and_counted_and_never_runs() {
        // fix round 1 item 10
        let h = heavy(1, 8);
        let first = h.acquire("ann", Class::Person, Some(Duration::from_secs(5)), true).unwrap();
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (h2, g2) = (h.clone(), gone.clone());
        let t = std::thread::spawn(move || h2.acquire_unless_gone("bob", Class::Person, Some(Duration::from_secs(30)), true, Some(&|| g2.load(std::sync::atomic::Ordering::SeqCst))).map(|s| s.own()));
        std::thread::sleep(Duration::from_millis(150));
        let t0 = Instant::now();
        gone.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(t.join().unwrap().err(), Some(Busy::Gone));
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        let u = h.usage().to_text();
        assert!(u.contains("\"dropped\":1") && u.contains("\"waiting\":0") && u.contains("\"by_principal\":{\"ann\":{\"running\":1,\"waiting\":0}}"), "{}", u);
        drop(first);
        assert!(h.usage().to_text().contains("\"started\":1"), "bob never ran");
    }

    #[test]
    fn a_start_waits_for_memory_but_the_first_run_is_always_admitted() {
        let h = heavy(2, 8);
        let free = Arc::new(std::sync::atomic::AtomicU64::new(100));
        let f2 = free.clone();
        h.set_memory_probe(Some(Arc::new(move || Some((f2.load(std::sync::atomic::Ordering::SeqCst), 500)))));
        let first = h.acquire("ann", Class::Person, Some(Duration::from_millis(200)), true).expect("with nothing running one is admitted");
        // free memory 100 is under one run's cost 500: the second waits ...
        assert_eq!(other(&h, "bob", Class::Person, Some(Duration::from_millis(400)), true).err(), Some(Busy::Waited));
        // ... and starts once memory frees
        let f3 = free.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            f3.store(10_000, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(other(&h, "bob", Class::Person, Some(Duration::from_secs(5)), true), Ok(true), "admitted when memory is free");
        drop(first);
    }
}
