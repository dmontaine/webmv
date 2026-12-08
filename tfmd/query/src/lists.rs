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
use std::sync::{Arc, Mutex, Weak};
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
    /// The cells this list holds in the budget (its ids and its name).
    cells: u64,
    /// The generation: the counter value at `put`.  A replacement is a new generation (also the tie-break of "least recently used").
    made: u64,
    /// The counter value at the last use (`put`, `get`); never a clock, so lists made within a millisecond still have one order.
    last: u64,
}

struct ListState {
    map: HashMap<(String, String), Entry>,
    /// The per-`Lists` counter `made` and `last` come from.
    seq: u64,
}

/// The cells one list holds: for each id ceil((len + 24) / 64), plus the same for its name (DF-29 L2).
pub fn list_cells(name: &str, ids: &[Vec<u8>]) -> u64 {
    let per = |n: usize| (n as u64 + 24).div_ceil(limits::HELD_CELL_BYTES);
    ids.iter().map(|i| per(i.len())).fold(per(name.len()), |a, c| a.saturating_add(c))
}

/// The in-memory select lists of one database (DF-29): at most `limits::LISTS_PER_OWNER` per owner, their cells taken from the server's
/// `HeldBudget` (a person's share and the lists' class bound as well), 24 hours from the SELECT.  The `Lists` lock is never held with
/// another `Lists` lock or with a `Results` lock.
pub struct Lists {
    ttl: Duration,
    budget: Arc<HeldBudget>,
    inner: Mutex<ListState>,
}

impl Lists {
    /// Lists last `ttl` (the design's default is `limits::LIST_LIFETIME_SECS`); a budget of their own, the engine's top of the `auto` range
    /// (the command line, tests).  Not known to a server's sweep (it has no `Arc`): `with_budget` makes the registered kind.
    pub fn new(ttl: Duration) -> Lists {
        Lists::unregistered(ttl, HeldBudget::new(limits::HELD_RESULT_CELLS as u64))
    }

    fn unregistered(ttl: Duration, budget: Arc<HeldBudget>) -> Lists {
        Lists { ttl, budget, inner: Mutex::new(ListState { map: HashMap::new(), seq: 0 }) }
    }

    /// Lists that draw their cells from the server's one budget and are known to its sweep of expired lists.
    pub fn with_budget(ttl: Duration, budget: Arc<HeldBudget>) -> Arc<Lists> {
        let l = Arc::new(Lists::unregistered(ttl, budget.clone()));
        budget.register_lists(&l);
        l
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl.as_secs()
    }

    /// Takes what has expired out of the map and gives its cells back (under the lock); the entries are freed by the caller after it.
    fn purge(&self, st: &mut ListState) -> Vec<Entry> {
        let now = Instant::now();
        let gone: Vec<(String, String)> = st.map.iter().filter(|(_, e)| e.expires <= now).map(|(k, _)| k.clone()).collect();
        let mut out = Vec::with_capacity(gone.len());
        for k in gone {
            if let Some(e) = st.map.remove(&k) {
                let _ = self.budget.exchange(e.cells, 0, &k.0);
                out.push(e);
            }
        }
        out
    }

    /// Lets go of what has expired (the server's sweep of every open database).
    pub fn sweep(&self) {
        let dead;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            dead = self.purge(&mut st);
        }
        drop(dead);
    }

    /// Makes (or replaces) the list `name` of `owner`; the generation of the new entry.  The owner's own least recently used lists are let go
    /// to stay within `LISTS_PER_OWNER` and the person's share; ONE exchange with the budget decides, and a refusal lets nothing go.
    /// `422 query.limit` when the list alone is over the share, or the person's lists in other databases hold the share;
    /// `503 server.busy` when the server's budget or the lists' class bound is full.
    pub fn put(&self, owner: &str, name: &str, data: ListData) -> QResult<u64> {
        let key = (owner.to_string(), name.to_ascii_lowercase());
        let new_cells = list_cells(&key.1, &data.ids);
        let share = self.budget.list_share();
        if new_cells > share {
            return Err(QueryError::new(
                "query.limit",
                format!(
                    "the list is larger than one person may hold ({} cells; one person's lists together may hold {}, an eighth of the setting query_held_cells): narrow the SELECT, or ask an administrator to raise query_held_cells",
                    new_cells, share
                ),
            ));
        }
        let mut swept = false;
        loop {
            let dead;
            let outcome;
            {
                let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let mut gone = self.purge(&mut st);
                outcome = self.attempt(&mut st, &key, &data, new_cells, &mut gone);
                dead = gone;
            }
            drop(dead);
            match outcome {
                Ok(gen) => return Ok(gen),
                Err(ListRefusal::Share | ListRefusal::Class) if !swept => {
                    // the expired lists of every open database are let go once, with no `Lists` lock held, and the exchange tried again
                    swept = true;
                    self.budget.sweep_lists();
                }
                Err(ListRefusal::Share) => {
                    return Err(QueryError::new(
                        "query.limit",
                        format!(
                            "the person's select lists in other databases hold their share ({} cells, an eighth of the setting query_held_cells): delete a list in the other database, wait for it to expire, or narrow the SELECT",
                            share
                        ),
                    ));
                }
                Err(ListRefusal::Class) => {
                    return Err(QueryError::new("server.busy", format!("the select lists are full: all lists together may hold {} cells; wait for some to expire, or narrow the SELECT", self.budget.list_class())));
                }
                Err(ListRefusal::Budget) => {
                    return Err(QueryError::new("server.busy", format!("the held results are full: holding this list would pass {} cells for the whole server; wait for some to expire, or narrow the SELECT", self.budget.cap())));
                }
            }
        }
    }

    fn attempt(&self, st: &mut ListState, key: &(String, String), data: &ListData, new_cells: u64, dead: &mut Vec<Entry>) -> Result<u64, ListRefusal> {
        let replaced = st.map.get(key).map_or(0, |e| e.cells);
        let is_new = !st.map.contains_key(key);
        // the owner's others, least recently used first
        let mut others: Vec<(&(String, String), &Entry)> = st.map.iter().filter(|(k, _)| k.0 == key.0 && *k != key).collect();
        others.sort_by_key(|(_, e)| (e.last, e.made));
        let mut victims: Vec<(String, String)> = Vec::new();
        let mut victim_cells = 0u64;
        if is_new {
            while others.len() - victims.len() >= limits::LISTS_PER_OWNER {
                let (k, e) = others[victims.len()];
                victims.push(k.clone());
                victim_cells = victim_cells.saturating_add(e.cells);
            }
        }
        let share = self.budget.list_share();
        let person = self.budget.person_cells(&key.0);
        while person.saturating_sub(replaced).saturating_sub(victim_cells).saturating_add(new_cells) > share && victims.len() < others.len() {
            let (k, e) = others[victims.len()];
            victims.push(k.clone());
            victim_cells = victim_cells.saturating_add(e.cells);
        }
        self.budget.exchange(replaced.saturating_add(victim_cells), new_cells, &key.0)?;
        for v in victims {
            if let Some(e) = st.map.remove(&v) {
                dead.push(e);
            }
        }
        st.seq += 1;
        let made = st.seq;
        if let Some(old) = st.map.insert(key.clone(), Entry { data: data.clone(), expires: Instant::now() + self.ttl, cells: new_cells, made, last: made }) {
            dead.push(old);
        }
        Ok(made)
    }

    pub fn get(&self, owner: &str, name: &str) -> Option<ListData> {
        self.get_gen(owner, name).map(|(d, _)| d)
    }

    /// The list and its generation.  A use: the list is the owner's most recently used.
    pub fn get_gen(&self, owner: &str, name: &str) -> Option<(ListData, u64)> {
        let dead;
        let out;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            dead = self.purge(&mut st);
            st.seq += 1;
            let seq = st.seq;
            out = st.map.get_mut(&(owner.to_string(), name.to_ascii_lowercase())).map(|e| {
                e.last = seq;
                (e.data.clone(), e.made)
            });
        }
        drop(dead);
        out
    }

    /// Is there a list of that name for `owner`?  Not a use.
    pub fn has(&self, owner: &str, name: &str) -> bool {
        let dead;
        let out;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            dead = self.purge(&mut st);
            out = st.map.contains_key(&(owner.to_string(), name.to_ascii_lowercase()));
        }
        drop(dead);
        out
    }

    /// Lets go of the list, giving its cells back.
    pub fn drop_list(&self, owner: &str, name: &str) -> bool {
        let gone;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            gone = st.map.remove(&(owner.to_string(), name.to_ascii_lowercase()));
            if let Some(e) = &gone {
                let _ = self.budget.exchange(e.cells, 0, owner);
            }
        }
        gone.is_some()
    }

    pub fn names(&self, owner: &str) -> Vec<(String, String, usize)> {
        let dead;
        let mut v: Vec<(String, String, usize)>;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            dead = self.purge(&mut st);
            v = st.map.iter().filter(|((o, _), _)| o == owner).map(|((_, n), e)| (n.clone(), e.data.file.clone(), e.data.ids.len())).collect();
        }
        drop(dead);
        v.sort();
        v
    }
}

impl Drop for Lists {
    /// A database that is closed (a restore, a rekey) gives every cell back.
    fn drop(&mut self) {
        let st = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        for (k, e) in st.map.iter() {
            let _ = self.budget.exchange(e.cells, 0, &k.0);
        }
    }
}

/// Why `HeldBudget::exchange` said no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListRefusal {
    /// The person's lists would pass their share.
    Share,
    /// All lists together would pass the class bound.
    Class,
    /// The server's held cells would pass the cap.
    Budget,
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
    /// The cells select lists hold (a part of `cells`), changed only under `shares`' lock.
    lists: AtomicU64,
    /// Person -> the cells of their select lists in every database (DF-29 FD29-11).
    shares: Mutex<HashMap<String, u64>>,
    /// The open databases' lists, for the sweep of expired ones before a refusal.
    registry: Mutex<Vec<Weak<Lists>>>,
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
    /// The cells the select lists hold (part of `cells`).
    pub lists: u64,
}

/// Which holder takes cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Result,
    Table,
    /// A select list: `take` / `give_back` move only its cells (the person's share and the lists' own bound are `exchange`'s).
    List,
}

impl HeldBudget {
    pub fn new(cap: u64) -> Arc<HeldBudget> {
        Arc::new(HeldBudget {
            cap: AtomicU64::new(cap),
            cells: AtomicU64::new(0),
            results: AtomicU64::new(0),
            tables: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            table_fallbacks: AtomicU64::new(0),
            lists: AtomicU64::new(0),
            shares: Mutex::new(HashMap::new()),
            registry: Mutex::new(Vec::new()),
        })
    }

    /// One person's share of the cells, over the whole server: the cap divided by `limits::LIST_SHARE_DIVISOR`.
    pub fn list_share(&self) -> u64 {
        self.cap() / limits::LIST_SHARE_DIVISOR
    }

    /// What all select lists together may hold: the cap divided by `limits::LIST_CLASS_DIVISOR`.
    pub fn list_class(&self) -> u64 {
        self.cap() / limits::LIST_CLASS_DIVISOR
    }

    /// The cells of `person`'s select lists, in every database.
    pub fn person_cells(&self, person: &str) -> u64 {
        self.shares.lock().unwrap_or_else(|e| e.into_inner()).get(person).copied().unwrap_or(0)
    }

    pub(crate) fn register_lists(&self, l: &Arc<Lists>) {
        let mut r = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|w| w.strong_count() > 0);
        r.push(Arc::downgrade(l));
    }

    /// Lets go of the expired lists of every open database, one `Lists` lock at a time.
    pub fn sweep_lists(&self) {
        let live: Vec<Arc<Lists>> = self.registry.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|w| w.upgrade()).collect();
        for l in live {
            l.sweep();
        }
    }

    /// One exchange of a select list's cells: `old` (the list replaced and the lists let go with it) become `new`, for `person`.  ONE
    /// decision: a shrinking exchange (`new <= old`) always succeeds (the cap may have been lowered under what is held); a growing one
    /// needs the person's share (`<=` cap / 8), the lists' class bound (`<=` cap / 2) and the server's cap.  Saturating arithmetic.
    pub fn exchange(&self, old: u64, new: u64, person: &str) -> Result<(), ListRefusal> {
        let mut shares = self.shares.lock().unwrap_or_else(|e| e.into_inner());
        let mine = shares.get(person).copied().unwrap_or(0);
        if new > old {
            if mine.saturating_sub(old).saturating_add(new) > self.list_share() {
                return Err(ListRefusal::Share);
            }
            if self.lists.load(Ordering::SeqCst).saturating_sub(old).saturating_add(new) > self.list_class() {
                return Err(ListRefusal::Class);
            }
        }
        let mut cur = self.cells.load(Ordering::SeqCst);
        loop {
            let next = cur.saturating_sub(old).saturating_add(new);
            if new > old && next > self.cap() {
                return Err(ListRefusal::Budget);
            }
            match self.cells.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(c) => cur = c,
            }
        }
        let _ = self.lists.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| Some(c.saturating_sub(old).saturating_add(new)));
        let now = mine.saturating_sub(old).saturating_add(new);
        if now == 0 {
            shares.remove(person);
        } else {
            shares.insert(person.to_string(), now);
        }
        Ok(())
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
            Holder::List => self.lists.fetch_add(cells, Ordering::SeqCst),
        };
        true
    }

    /// Gives back what a holder of the kind took.
    pub fn give_back(&self, holder: Holder, cells: u64) {
        let _ = self.cells.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| Some(c.saturating_sub(cells)));
        let (n, by) = match holder {
            Holder::Result => (&self.results, 1),
            Holder::Table => (&self.tables, 1),
            Holder::List => (&self.lists, cells),
        };
        let _ = n.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| Some(c.saturating_sub(by)));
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
            lists: self.lists.load(Ordering::SeqCst),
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
