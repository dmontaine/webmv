// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Server objects of the query layer: select lists (ids bound to their file, with an expiry)
//! and materialised results (sorted, grouped or aggregated answers held for paging after the
//! snapshot that made them has gone).
//!
//! List 0 is not here: it belongs to one run or console session (`RunCtx`) and never crosses
//! an API call (query design section 7).
//!
//! Held results are kept per OWNER, at most `limits::HELD_RESULTS_PER_OWNER` (6) of one owner's in one engine (one database) (DF-28).  The
//! owner is whatever string the caller passes; the callers use three keys that cannot collide, because a user name is lower-case letters,
//! digits and `_ - .` only: the API's `result_owner` (`token ...` when the call came with a token, else the bare user name, shared by all
//! that user's sessions and studio tabs), and the app routes' `session_owner` (`app:...`: app, session and user).  A 7th answer lets go of
//! one of the owner's OWN (never another owner's): one already served to its end first, else the least recently used (ties by the older
//! making); a SELECT's answer is never counted as served to its end, as it is held to be saved.  A fetch racing a let-go is safe: `get`
//! hands back an `Arc`, so a page being written finishes from it, though its cells are already given back (the budget bounds what is
//! HELD, not what is being written).  What is let go (or expires) is moved out of the map under the lock, its cells given back inside
//! it, and freed only after the lock is released.

use crate::error::{QResult, QueryError};
use crate::result::ResultSet;
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A list of ids of one file.
#[derive(Debug, Clone)]
pub struct ListData {
    pub file: String,
    pub ids: Arc<Vec<Vec<u8>>>,
}

struct Entry {
    data: ListData,
    expires: Instant,
}

pub struct Lists {
    ttl: Duration,
    inner: Mutex<HashMap<(String, String), Entry>>,
}

impl Lists {
    /// Lists last `ttl` (the design's default is 24 hours).
    pub fn new(ttl: Duration) -> Lists {
        Lists { ttl, inner: Mutex::new(HashMap::new()) }
    }

    fn purge(m: &mut HashMap<(String, String), Entry>) {
        let now = Instant::now();
        m.retain(|_, e| e.expires > now);
    }

    pub fn put(&self, owner: &str, name: &str, data: ListData) {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Lists::purge(&mut m);
        m.insert((owner.to_string(), name.to_ascii_lowercase()), Entry { data, expires: Instant::now() + self.ttl });
    }

    pub fn get(&self, owner: &str, name: &str) -> Option<ListData> {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Lists::purge(&mut m);
        m.get(&(owner.to_string(), name.to_ascii_lowercase())).map(|e| e.data.clone())
    }

    pub fn drop_list(&self, owner: &str, name: &str) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).remove(&(owner.to_string(), name.to_ascii_lowercase())).is_some()
    }

    pub fn names(&self, owner: &str) -> Vec<(String, String, usize)> {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Lists::purge(&mut m);
        let mut v: Vec<(String, String, usize)> = m.iter().filter(|((o, _), _)| o == owner).map(|((_, n), e)| (n.clone(), e.data.file.clone(), e.data.ids.len())).collect();
        v.sort();
        v
    }
}

/// What is held in memory for paging, counted in cells: the held query results of every database and the held tables of every session
/// together (self-configuration 2b names rows 113, 124).  One budget serves the whole server; each holder takes cells before it holds
/// anything and gives them back when it lets go.
#[derive(Debug)]
pub struct HeldBudget {
    cap: AtomicU64,
    cells: AtomicU64,
    results: AtomicU64,
    tables: AtomicU64,
    refused: AtomicU64,
    table_fallbacks: AtomicU64,
}

/// What `GET /system/usage` says of the held results and tables (names row 129).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldUsage {
    pub cells: u64,
    pub cap: u64,
    pub results: u64,
    pub tables: u64,
    pub refused: u64,
    pub table_fallbacks: u64,
}

/// Which holder takes cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Result,
    Table,
}

impl HeldBudget {
    pub fn new(cap: u64) -> Arc<HeldBudget> {
        Arc::new(HeldBudget { cap: AtomicU64::new(cap), cells: AtomicU64::new(0), results: AtomicU64::new(0), tables: AtomicU64::new(0), refused: AtomicU64::new(0), table_fallbacks: AtomicU64::new(0) })
    }

    pub fn set_cap(&self, cap: u64) {
        self.cap.store(cap, Ordering::SeqCst);
    }

    pub fn cap(&self) -> u64 {
        self.cap.load(Ordering::SeqCst)
    }

    /// Takes `cells` for one more holder of the kind; false (and nothing taken) when they would pass the cap.  A holder of no cells is always
    /// taken.
    pub fn take(&self, holder: Holder, cells: u64) -> bool {
        let mut cur = self.cells.load(Ordering::SeqCst);
        loop {
            if cells > 0 && cur.saturating_add(cells) > self.cap() {
                return false;
            }
            match self.cells.compare_exchange(cur, cur + cells, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(c) => cur = c,
            }
        }
        match holder {
            Holder::Result => self.results.fetch_add(1, Ordering::SeqCst),
            Holder::Table => self.tables.fetch_add(1, Ordering::SeqCst),
        };
        true
    }

    /// Gives back what a holder of the kind took.
    pub fn give_back(&self, holder: Holder, cells: u64) {
        let _ = self.cells.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| Some(c.saturating_sub(cells)));
        let n = match holder {
            Holder::Result => &self.results,
            Holder::Table => &self.tables,
        };
        let _ = n.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| Some(c.saturating_sub(1)));
    }

    /// Counts a result the budget had no room for (the caller answers busy).
    pub fn note_refused(&self) {
        self.refused.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts a table that did not fit and is paged by keyset instead.
    pub fn note_table_fallback(&self) {
        self.table_fallbacks.fetch_add(1, Ordering::SeqCst);
    }

    pub fn usage(&self) -> HeldUsage {
        HeldUsage {
            cells: self.cells.load(Ordering::SeqCst),
            cap: self.cap(),
            results: self.results.load(Ordering::SeqCst),
            tables: self.tables.load(Ordering::SeqCst),
            refused: self.refused.load(Ordering::SeqCst),
            table_fallbacks: self.table_fallbacks.load(Ordering::SeqCst),
        }
    }
}

struct Held {
    owner: String,
    rs: Arc<ResultSet>,
    expires: Instant,
    cells: usize,
    /// The engine's sequence number at `put` (the tie-break of "least recently used").
    made: u64,
    /// The last use: `put`, `get`.
    last: Instant,
    /// Served to its end (the page that told the client there is no more); never a SELECT's answer.
    done: bool,
}

/// Answers held for paging.
pub struct Results {
    ttl: Duration,
    budget: Arc<HeldBudget>,
    seq: AtomicU64,
    state: RandomState,
    inner: Mutex<HashMap<String, Held>>,
}

impl Results {
    /// Results of their own budget of `max_cells` (the command line, tests).
    pub fn new(ttl: Duration, max_cells: usize) -> Results {
        Results::with_budget(ttl, HeldBudget::new(max_cells as u64))
    }

    /// Results that draw their cells from the server's one budget.
    pub fn with_budget(ttl: Duration, budget: Arc<HeldBudget>) -> Results {
        Results { ttl, budget, seq: AtomicU64::new(1), state: RandomState::new(), inner: Mutex::new(HashMap::new()) }
    }

    /// The cells all held results (and tables) together may hold, and how long one waits to be fetched.
    pub fn caps(&self) -> (usize, Duration) {
        (self.budget.cap() as usize, self.ttl)
    }

    /// Lets go of what has expired, giving its cells back; the answers are returned so the caller frees them after the lock is released.
    fn sweep(&self, m: &mut HashMap<String, Held>) -> Vec<Held> {
        let now = Instant::now();
        let gone: Vec<String> = m.iter().filter(|(_, h)| h.expires <= now).map(|(id, _)| id.clone()).collect();
        let mut out = Vec::with_capacity(gone.len());
        for id in gone {
            if let Some(h) = m.remove(&id) {
                self.budget.give_back(Holder::Result, h.cells as u64);
                out.push(h);
            }
        }
        out
    }

    fn make_id(&self) -> String {
        let mut out = String::new();
        for salt in 0..2u64 {
            let mut h = self.state.build_hasher();
            h.write_u64(self.seq.fetch_add(1, Ordering::Relaxed));
            h.write_u64(salt);
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            out.push_str(&format!("{:016x}", h.finish()));
        }
        out
    }

    /// Holds `rs` for its owner; `server.busy` when the cells would pass the server's budget (the answer is not shortened and not held: the
    /// caller says the server is busy).
    pub fn put(&self, owner: &str, rs: ResultSet) -> QResult<String> {
        let cells = rs.cells();
        // declared before the guard, so it is freed after the lock is released (the guard drops first)
        let mut dead: Vec<Held>;
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        dead = self.sweep(&mut m);
        if !self.budget.take(Holder::Result, cells as u64) {
            self.budget.note_refused();
            return Err(QueryError::new(
                "server.busy",
                format!("the held results are full: holding this answer would pass {} cells for the whole server; fetch or let the earlier ones expire, or narrow the query", self.budget.cap()),
            ));
        }
        // the cells are taken; the owner is charged for one more than it holds, for this moment (accepted, DF-28 H1).  Let go of the owner's
        // own until fewer than the limit are held besides the new one: done first, then the least recently used, ties by the older making.
        let mut mine = m.values().filter(|h| h.owner == owner).count();
        while mine >= limits::HELD_RESULTS_PER_OWNER {
            let victim = m.iter().filter(|(_, h)| h.owner == owner).min_by_key(|(_, h)| (!h.done, h.last, h.made)).map(|(id, _)| id.clone());
            let Some(victim) = victim else { break };
            if let Some(h) = m.remove(&victim) {
                self.budget.give_back(Holder::Result, h.cells as u64);
                dead.push(h);
            }
            mine -= 1;
        }
        let id = self.make_id();
        let made = self.seq.fetch_add(1, Ordering::Relaxed);
        m.insert(id.clone(), Held { owner: owner.to_string(), rs: Arc::new(rs), expires: Instant::now() + self.ttl, cells, made, last: Instant::now(), done: false });
        drop(m);
        drop(dead);
        Ok(id)
    }

    /// The held result of `owner` (another owner's id is as good as unknown).  A fetch is a use.
    pub fn get(&self, owner: &str, id: &str) -> Option<Arc<ResultSet>> {
        let dead: Vec<Held>;
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        dead = self.sweep(&mut m);
        let out = m.get_mut(id).filter(|h| h.owner == owner).map(|h| {
            h.last = Instant::now();
            h.rs.clone()
        });
        drop(m);
        drop(dead);
        out
    }

    /// The page about to be sent carries no `next`: the answer has been read to its end, so it is the first to be let go when the owner holds
    /// too many.  A SELECT's answer is held to be saved and is never done.
    pub fn served_to_end(&self, owner: &str, id: &str) {
        let dead: Vec<Held>;
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        dead = self.sweep(&mut m);
        if let Some(h) = m.get_mut(id).filter(|h| h.owner == owner && h.rs.selected.is_none()) {
            h.done = true;
        }
        drop(m);
        drop(dead);
    }

    /// The held results of `owner`: (id, file it selected from or "", rows, seconds left).  Not a use.
    pub fn list(&self, owner: &str) -> Vec<(String, String, u64, u64)> {
        let dead: Vec<Held>;
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        dead = self.sweep(&mut m);
        let mut v: Vec<(String, String, u64, u64)> =
            m.iter().filter(|(_, h)| h.owner == owner).map(|(id, h)| (id.clone(), h.rs.selected.as_ref().map(|s| s.file.clone()).unwrap_or_default(), h.rs.row_count, h.expires.saturating_duration_since(now).as_secs())).collect();
        drop(m);
        drop(dead);
        v.sort();
        v
    }

    pub fn drop_result(&self, owner: &str, id: &str) -> bool {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(id).is_some_and(|h| h.owner == owner) {
            let gone = m.remove(id);
            if let Some(h) = &gone {
                self.budget.give_back(Holder::Result, h.cells as u64);
            }
            drop(m);
            drop(gone);
            return true;
        }
        false
    }

    /// How many results `owner` holds.
    pub fn count_for(&self, owner: &str) -> usize {
        let m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        m.values().filter(|h| h.owner == owner).count()
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl.as_secs()
    }
}

impl Drop for Results {
    /// A database that is closed lets go of what it held.
    fn drop(&mut self) {
        let m = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        for h in m.values() {
            self.budget.give_back(Holder::Result, h.cells as u64);
        }
    }
}
