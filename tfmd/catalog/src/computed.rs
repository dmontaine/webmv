// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Computed fields (query design section 1): an expression in WebMV BASIC's expression syntax over
//! the fields of the same file, with a declared result type.
//!
//! The expression is written with the file's field names (or `@ID`, `@RECORD<n>` as an imported
//! I-type does). `build` turns it into the source of a BASIC function whose parameters are the
//! fields it reads (`cf.<name>`), checks the names and the functions it may use, and
//! `check` compiles it with the BASIC compiler, so a mistake is the compiler's own diagnostic.
//! Running it is the job of an [`Evaluator`] a process installs (the BASIC VM, in `basic-vm`):
//! the catalog sits below the VM, so the evaluator is a trait object in a process-wide slot.
//! A process with no evaluator refuses what needs one, loudly.

use crate::model::{FieldDef, FileDef};
use crate::value::FieldType;
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// What the request being served on this thread does to take a heavy slot for a computed field marked heavy: the router sets it for the length
/// of the request.  `Err` is the whole message the read or write is refused with (`server.busy: ...`).
pub type Gate = Arc<dyn Fn() -> Result<Box<dyn std::any::Any>, String>>;

thread_local! {
    static GATE: std::cell::RefCell<Option<Gate>> = const { std::cell::RefCell::new(None) };
    static HEAVY_NOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The gate of the request on this thread, until the guard drops.
pub struct GateGuard(Option<Gate>);

pub fn set_gate(g: Gate) -> GateGuard {
    GateGuard(GATE.with(|c| c.borrow_mut().replace(g)))
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        GATE.with(|c| *c.borrow_mut() = self.0.take());
    }
}

thread_local! {
    static SCAN_GATE: std::cell::RefCell<Option<Gate>> = const { std::cell::RefCell::new(None) };
}

/// What the request being served on this thread does to take a heavy slot for a LARGE query (a scan of a file of more than 100,000
/// records, self-configuration 2b names rows 133-135): the router sets it for the length of the request.  `Err` is the whole detail of the
/// `server.busy` answer.
pub struct ScanGateGuard(Option<Gate>);

pub fn set_scan_gate(g: Gate) -> ScanGateGuard {
    ScanGateGuard(SCAN_GATE.with(|c| c.borrow_mut().replace(g)))
}

impl Drop for ScanGateGuard {
    fn drop(&mut self) {
        SCAN_GATE.with(|c| *c.borrow_mut() = self.0.take());
    }
}

/// Takes the heavy slot a large query needs, held until the returned value drops; `Ok(None)` when this thread has no gate (the command
/// line, a job's own thread).
pub fn scan_slot() -> Result<Option<Box<dyn std::any::Any>>, String> {
    match SCAN_GATE.with(|c| c.borrow().clone()) {
        Some(g) => g().map(Some),
        None => Ok(None),
    }
}

/// True while a computed field marked heavy is being worked out on this thread: the VM gives its run the full memory of a run.
pub fn heavy_now() -> bool {
    HEAVY_NOW.with(|c| c.get())
}

struct HeavyScope {
    _slot: Option<Box<dyn std::any::Any>>,
    was: bool,
}

impl Drop for HeavyScope {
    fn drop(&mut self) {
        HEAVY_NOW.with(|c| c.set(self.was));
    }
}

/// Enters the heavy part of a computed field marked heavy: takes the request's slot (work already inside one shares it).
fn enter_heavy() -> Result<HeavyScope, String> {
    let was = heavy_now();
    if was {
        return Ok(HeavyScope { _slot: None, was });
    }
    let gate = GATE.with(|c| c.borrow().clone());
    let slot = match gate {
        Some(g) => Some(g()?),
        None => None,
    };
    HEAVY_NOW.with(|c| c.set(true));
    Ok(HeavyScope { _slot: slot, was })
}

/// The words a formula's refusal gets when it passed the light memory limit: which limit it was and what to do about it.
fn limit_hint(e: String, heavy: bool) -> String {
    if !heavy && e.contains("sys.limit.memory") {
        format!("{} (the formula passed run.light_memory, {} bytes: mark the computed field heavy)", e, limits::LIGHT_RUN_BYTES)
    } else {
        e
    }
}

/// Functions a computed field may not call: they reach the operating system, other processes,
/// the keyboard, the files of the run or the select lists.
const OS_REACHING: &[&str] = &[
    "execute", "sendmail", "ospath", "dir", "pyrun", "py_initialize", "py_runstring", "py_runfile", "accept.socket.connection", "read.socket", "write.socket", "close.socket",
    "sdpyobj", "getenv", "env", "system", "sleep", "keyin", "keyinc", "keyinr", "keyready", "bindkey", "spoolerinfo", "vocpath", "terminfo", "fcontrol", "readnext", "formlist",
    "getlist", "timeout", "selectinfo", "fileinfo", "file.status", "recordlocked", "kernel", "option", "pterm", "testlock", "getlocks", "ccall", "object", "objinfo",
];

/// Functions whose value changes with the clock or the dice: not for a stored field.
const NOT_DETERMINISTIC: &[&str] = &["date", "time", "timedate", "today", "now", "mvdate", "mvdate.time", "mvepoch", "mvtime", "epoch", "rnd", "gettime", "timing"];

/// Words that may stand before a `(` and are not functions.
const WORDS: &[&str] = &["if", "then", "else", "and", "or", "not", "eq", "ne", "lt", "le", "gt", "ge", "andalso", "orelse", "matches", "mat", "true", "false"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamKind {
    Id,
    Record,
    Field(u32),
    /// A group: its rows, each a collection of the members' values (a formula's `lines`).
    Group(String),
    /// A path of refs followed: the ref fields and then the last field of the file reached (a formula's `customer.vat_rate`).
    Path(Vec<String>),
}

/// An expression ready to compile and run.
#[derive(Debug, Clone)]
pub struct Built {
    /// The BASIC source of the function that evaluates it.
    pub source: String,
    pub params: Vec<ParamKind>,
    pub externals: Vec<(String, usize)>,
    /// The fields of the same file it reads.
    pub refs: Vec<u32>,
    pub hash: u64,
    pub label: String,
    /// The formula reads the clock (`today()`): never stored.
    pub volatile: bool,
    /// The most refs one path of it follows.
    pub hops: usize,
    /// It costs much to work out by what it reads: it follows a ref or walks a group (a formula over the record's own scalars does not).
    pub heavy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    None,
    Date,
    Time,
    DateTime,
    Dec(u8),
    /// The text is JSON (a list field, a group's rows).
    Json,
    /// The text is an Invalid value (data that does not fit its kind), or a value the formula cannot read.
    Invalid,
}

/// One argument of the function: the text of a field, tagged by the field's type.
#[derive(Debug, Clone)]
pub struct Arg {
    pub text: String,
    pub tag: Tag,
}

/// Runs a built expression. The VM implements it (`basic_vm::computed`).
pub trait Evaluator: Send + Sync {
    /// The value the function returns for `args`, within `limit`; `utc_offset` is the
    /// database's time zone offset (seconds) for the one clock of the run.
    fn run(&self, built: &Built, args: Vec<Arg>, limit: Duration, utc_offset: i32, scope: u64) -> Result<String, String>;
    /// As `run`, and whether the answer is an Invalid value (its text is then the value that did not fit).
    fn run_answer(&self, built: &Built, args: Vec<Arg>, limit: Duration, utc_offset: i32, scope: u64) -> Result<(String, bool), String> {
        self.run(built, args, limit, utc_offset, scope).map(|s| (s, false))
    }
    /// The `safe` functions and module sources of the programs of database `scope`: what a formula may call.
    fn scope_info(&self, _scope: u64) -> ScopeInfo {
        ScopeInfo::default()
    }
}

/// What the programs of a database give its formulas: the `safe` functions (name, module) and the sources of its modules.
#[derive(Debug, Clone, Default)]
pub struct ScopeInfo {
    pub safe: Vec<(String, String)>,
    pub sources: std::sync::Arc<std::collections::BTreeMap<String, String>>,
}

/// The programs a formula of database `scope` may call.
pub fn scope_info(scope: u64) -> ScopeInfo {
    evaluator().map(|e| e.scope_info(scope)).unwrap_or_default()
}

/// The catalog as one sentence's `EVAL "formula"` columns see it: `st` with each formula a virtual computed field of `file` (its name
/// is the column's), read and built as a defined one is.  The catalog itself changes not at all.
pub fn with_evals(st: &crate::state::State, file: &str, evals: &[(String, String)]) -> Result<crate::state::State, String> {
    let mut st2 = st.clone();
    let key = st2.files.keys().find(|k| k.eq_ignore_ascii_case(file)).cloned().ok_or_else(|| format!("there is no file {}", file))?;
    let cat0 = schema(&st2, None);
    let mut added: Vec<(u32, String)> = Vec::new();
    {
        let meta = st2.files.get_mut(&key).expect("file");
        let def = meta.def.as_mut().ok_or_else(|| format!("{} has no described fields, so EVAL has nothing to read: describe them with `catalog field`", key))?;
        for (i, (name, text)) in evals.iter().enumerate() {
            if def.field(name).is_some() {
                return Err(format!("{} is a field of {}: EVAL names its column with AS", name, key));
            }
            let ty = FieldType::parse(&basic_check::formula::guess_type(&cat0, &key, text)).unwrap_or(FieldType::Text);
            let mut f = FieldDef::new(60_000 + i as u32, 0, name, ty);
            f.computed = Some(crate::model::Computed { expr: text.clone(), stored: false, needs_review: false, error: None, source: None, refs: Vec::new(), heavy: false });
            added.push((f.id, text.clone()));
            def.fields.push(f);
        }
    }
    let cat = schema(&st2, None);
    let info = scope_info(st.scope);
    let meta = st2.files.get(&key).expect("file");
    let def = meta.def.as_ref().expect("def");
    let mut built = Vec::new();
    for (id, text) in &added {
        let f = def.field_by_id(*id).expect("added");
        let b = check(&cat, def, f, text, &meta.row.encrypted, Some(&info)).map_err(|e| format!("EVAL \"{}\" does not compile: {}", text, e))?;
        built.push((*id, b));
    }
    for (id, b) in built {
        st2.built.insert((key.clone(), id), Ok(Arc::new(b)));
    }
    Ok(st2)
}

/// The formulas of other files that follow a ref to `file` and read its field `field` (`orders.order_total` reads
/// `customer.vat_rate`): what stops the field being dropped or renamed away.
pub fn path_readers(st: &crate::state::State, file: &str, field: &str) -> Vec<String> {
    let mut out = Vec::new();
    for ((fname, fid), b) in &st.built {
        let Ok(b) = b else { continue };
        let Some(def) = st.files.get(fname).and_then(|m| m.def.as_ref()) else { continue };
        for p in &b.params {
            let ParamKind::Path(path) = p else { continue };
            let mut cur = fname.clone();
            let mut hit = false;
            for (i, name) in path.iter().enumerate() {
                let Some(d) = st.files.get(&cur).and_then(|m| m.def.as_ref()) else { break };
                if d.field(name).is_none() && i + 1 < path.len() {
                    if let Some(r) = st.same_key_reach(&cur, name) {
                        cur = r.file;
                        continue;
                    }
                }
                let Some(f) = d.field(name) else { break };
                if i + 1 == path.len() {
                    hit = cur.eq_ignore_ascii_case(file) && f.name.eq_ignore_ascii_case(field);
                } else if let Some(r) = &f.refspec {
                    cur = r.file.clone();
                } else {
                    break;
                }
            }
            if hit {
                if let Some(f) = def.field_by_id(*fid) {
                    let who = format!("{}.{}", fname, f.name);
                    if !out.contains(&who) {
                        out.push(who);
                    }
                }
            }
        }
    }
    out
}

/// The first file, other than its own, that the formula of computed field `f` of `file` reads through a ref or a same-key member and
/// that `readable` refuses: `(the file, the name followed to it)`.  A formula reads with the rights of whoever reads its answer, never
/// of whoever wrote it: a value computed through a file the caller may not read is not theirs to see.
pub fn first_unreadable(st: &crate::state::State, file: &str, f: &FieldDef, readable: &dyn Fn(&str) -> bool) -> Option<(String, String)> {
    let Some(Ok(b)) = st.built(file, f.id) else { return None };
    for p in &b.params {
        let ParamKind::Path(path) = p else { continue };
        let mut cur = file.to_string();
        for step in path {
            let Some(d) = st.files.get(&cur).and_then(|m| m.def.as_ref()) else { break };
            let next = match d.field(step) {
                Some(g) => match &g.refspec {
                    Some(r) => r.file.clone(),
                    None => break,
                },
                None => match st.same_key_reach(&cur, step) {
                    Some(r) => r.file,
                    None => break,
                },
            };
            if !readable(&next) {
                return Some((next, step.clone()));
            }
            cur = next;
        }
    }
    None
}

/// The modules that hold the safe functions a built formula calls.
pub fn formula_modules(b: &Built, s: &ScopeInfo) -> Vec<String> {
    let mut mods: Vec<String> = Vec::new();
    for (name, _) in &b.externals {
        if let Some((_, m)) = s.safe.iter().find(|(n, _)| n == name) {
            if !mods.contains(m) {
                mods.push(m.clone());
            }
        }
    }
    mods
}

/// The answer of one computed field of one record: its text, and whether it is an Invalid value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub invalid: bool,
}

static STORES: RwLock<Vec<(u64, std::sync::Weak<txn::Database>)>> = RwLock::new(Vec::new());

/// Remembers the database of catalog `scope`, so a formula can follow a ref to another record of it.
pub(crate) fn register_scope(scope: u64, db: &Arc<txn::Database>) {
    let mut v = STORES.write().unwrap_or_else(|e| e.into_inner());
    v.retain(|(_, w)| w.strong_count() > 0);
    v.push((scope, Arc::downgrade(db)));
}

/// The record `key` of keyspace `ks` in the database of catalog `scope`, as it is now.
fn read_record(scope: u64, ks: store::Keyspace, key: &[u8]) -> Option<Vec<u8>> {
    let db = STORES.read().unwrap_or_else(|e| e.into_inner()).iter().find(|(s, _)| *s == scope).and_then(|(_, w)| w.upgrade())?;
    use store::Reader;
    db.store().get(ks, key).ok().flatten()
}

static EVALUATOR: RwLock<Option<Arc<dyn Evaluator>>> = RwLock::new(None);

static EVALUATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times this process has asked the evaluator for a value (a test of the per-query cache
/// reads the difference before and after one query).
pub fn evaluations() -> u64 {
    EVALUATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Installs the process's evaluator (replacing any).
pub fn set_evaluator(e: Option<Arc<dyn Evaluator>>) {
    *EVALUATOR.write().unwrap_or_else(|x| x.into_inner()) = e;
}

pub fn evaluator() -> Option<Arc<dyn Evaluator>> {
    EVALUATOR.read().unwrap_or_else(|x| x.into_inner()).clone()
}

// ---- reading the expression ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Lit(String),
    Word(String),
    At(String),
    Other(String),
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}
fn is_word_char(c: char) -> bool {
    // (a name holds no dot: `file.status` is still read as one word so the old spelling is refused, not misread)
    c.is_alphanumeric() || matches!(c, '.' | '_' | '$' | '%')
}

fn scan(expr: &str) -> Result<Vec<Item>, String> {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' || c == '\r' {
            return Err("an expression is one line".into());
        }
        if matches!(c, '"' | '\'' | '\\') {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != c {
                if chars[j] == '\n' || chars[j] == '\r' {
                    return Err("an expression is one line".into());
                }
                j += 1;
            }
            if j >= chars.len() {
                return Err(format!("the text starting at position {} has no closing {}", i + 1, c));
            }
            out.push(Item::Lit(chars[i..=j].iter().collect()));
            i = j + 1;
        } else if c == '@' && chars.get(i + 1).is_some_and(|x| is_word_start(*x)) {
            let mut j = i + 1;
            while j < chars.len() && is_word_char(chars[j]) {
                j += 1;
            }
            out.push(Item::At(chars[i + 1..j].iter().collect()));
            i = j;
        } else if is_word_start(c) {
            let mut j = i;
            while j < chars.len() && is_word_char(chars[j]) {
                j += 1;
            }
            out.push(Item::Word(chars[i..j].iter().collect()));
            i = j;
        } else if c.is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '.') {
                j += 1;
            }
            out.push(Item::Other(chars[i..j].iter().collect()));
            i = j;
        } else {
            out.push(Item::Other(c.to_string()));
            i += 1;
        }
    }
    Ok(out)
}

fn next_is_paren(items: &[Item], i: usize) -> bool {
    items[i + 1..].iter().find(|x| !matches!(x, Item::Other(s) if s.trim().is_empty())).is_some_and(|x| matches!(x, Item::Other(s) if s == "("))
}

/// The arithmetic operator (`* / + -`) written directly before or after the word `items[i]`, if there is one.
fn operator_beside(items: &[Item], i: usize) -> Option<char> {
    let blank = |x: &&Item| matches!(x, Item::Other(s) if s.trim().is_empty());
    let op = |x: &Item| match x {
        Item::Other(s) if matches!(s.as_str(), "*" | "/" | "+" | "-") => s.chars().next(),
        _ => None,
    };
    let before = items[..i].iter().rev().find(|x| !blank(x)).and_then(op);
    let after = items.get(i + 1..).and_then(|rest| {
        let mut it = rest.iter().filter(|x| !blank(x));
        let first = it.next()?;
        let c = op(first)?;
        // `->` is not a minus
        if c == '-' && matches!(it.next(), Some(Item::Other(n)) if n == ">") {
            return None;
        }
        Some(c)
    });
    before.or(after)
}

/// The number of arguments of the call whose name is `items[i]`.
fn arity(items: &[Item], i: usize) -> usize {
    let mut depth = 0i32;
    let mut commas = 0;
    let mut any = false;
    let mut started = false;
    for it in &items[i + 1..] {
        match it {
            Item::Other(s) if s == "(" => {
                if started {
                    any = true;
                }
                depth += 1;
                started = true;
            }
            Item::Other(s) if s == ")" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Item::Other(s) if s == "," && depth == 1 => commas += 1,
            Item::Other(s) if s.trim().is_empty() => {}
            _ => {
                if started {
                    any = true;
                }
            }
        }
    }
    if any {
        commas + 1
    } else {
        0
    }
}

/// What the expression may be named after: a problem with it as text, before any compiling.
fn plain_problems(expr: &str) -> Option<String> {
    if expr.trim().is_empty() {
        return Some("the expression is empty".into());
    }
    if expr.len() > limits::EXPRESSION_BYTES {
        return Some(format!("an expression is at most {} bytes", limits::EXPRESSION_BYTES));
    }
    None
}

/// The name a field's value has inside the generated function.
pub fn param_name(f: &FieldDef) -> String {
    format!("cf_{}", f.name.to_ascii_lowercase())
}

/// Turns `expr` into the function that evaluates it. `me` is the computed field itself;
/// `encrypted` the positions of the file stored as ciphertext. Errors are plain sentences.
pub fn build_legacy(def: &FileDef, me: &FieldDef, expr: &str, encrypted: &[u32]) -> Result<Built, String> {
    if let Some(p) = plain_problems(expr) {
        return Err(p);
    }
    let items = scan(expr)?;
    let stored = me.is_stored_computed();
    let mut depth = 0i32;
    let mut out = String::new();
    let mut params: Vec<ParamKind> = Vec::new();
    let mut pnames: Vec<String> = Vec::new();
    let mut refs: Vec<u32> = Vec::new();
    let mut externals: Vec<(String, usize)> = Vec::new();
    let want = |kind: ParamKind, name: &str, params: &mut Vec<ParamKind>, pnames: &mut Vec<String>| {
        if !params.contains(&kind) {
            params.push(kind);
            pnames.push(name.to_string());
        }
    };
    for (i, it) in items.iter().enumerate() {
        match it {
            Item::Lit(s) => out.push_str(s),
            Item::At(w) => {
                let lw = w.to_ascii_lowercase();
                // a built-in is written with `_` (file_status); the lists below hold its canonical name
                let lw = basic_syntax::tables::canonical(&lw).map(String::from).unwrap_or(lw);
                if lw == "id" {
                    want(ParamKind::Id, "cf_id", &mut params, &mut pnames);
                    out.push_str("cf_id");
                } else if lw == "record" {
                    if !encrypted.is_empty() {
                        return Err("@RECORD cannot be used in a file with encrypted fields: name the fields it reads".into());
                    }
                    want(ParamKind::Record, "cf_record", &mut params, &mut pnames);
                    out.push_str("cf_record");
                } else {
                    if stored && NOT_DETERMINISTIC.contains(&lw.as_str()) {
                        return Err(format!("@{} changes with the clock: a stored computed field must give the same answer every time", w.to_uppercase()));
                    }
                    out.push('@');
                    out.push_str(w);
                }
            }
            Item::Other(s) => {
                match s.as_str() {
                    "(" => depth += 1,
                    ")" => {
                        depth -= 1;
                        if depth < 0 {
                            return Err("a ) has no ( before it".into());
                        }
                    }
                    ";" => return Err("an expression has no ; (one expression, no statements)".into()),
                    "-" if matches!(items.get(i + 1), Some(Item::Other(n)) if n == ">") => {
                        return Err("-> (a path through a ref) is not available in computed fields yet: read a field of this file".into());
                    }
                    _ => {}
                }
                out.push_str(s);
            }
            Item::Word(w) => {
                let lw = w.to_ascii_lowercase();
                // a built-in is written with `_` (file_status); the lists below hold its canonical name
                let lw = basic_syntax::tables::canonical(&lw).map(String::from).unwrap_or(lw);
                let call = next_is_paren(&items, i);
                let is_id = lw == "id" || def.id_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(w));
                if is_id && !call {
                    want(ParamKind::Id, "cf_id", &mut params, &mut pnames);
                    out.push_str("cf_id");
                    continue;
                }
                if call {
                    // SD's TRANS / XLATE read ANOTHER file; a computed field reads the fields of its own file only.  Left to the
                    // run-time they stop every query that names the field ("Unable to load trans"), so they are refused here
                    // (an import keeps the field with this reason, marked needs review, and a LIST leaves it out and says so)
                    if matches!(lw.as_str(), "trans" | "xlate") {
                        return Err(format!(
                            "{} reads another file, and a computed field reads only the fields of its own file: a ref field followed with a dot (order.customer.name) is the way, in a query, until computed fields can follow a ref",
                            lw.to_uppercase()
                        ));
                    }
                    if basic_syntax::tables::FUNCTIONS.contains(&lw.as_str()) {
                        if OS_REACHING.contains(&lw.as_str()) {
                            return Err(format!("{} cannot be used in a computed field (it reaches outside the database)", lw.to_uppercase()));
                        }
                        if stored && NOT_DETERMINISTIC.contains(&lw.as_str()) {
                            return Err(format!("{} changes with the clock or chance: a stored computed field must give the same answer every time (make it virtual)", lw.to_uppercase()));
                        }
                        out.push_str(w);
                    } else if WORDS.contains(&lw.as_str()) {
                        out.push_str(w);
                    } else {
                        if stored {
                            return Err(format!("{} is not a built-in function: a stored computed field calls none of your own (make it virtual)", w));
                        }
                        let n = arity(&items, i);
                        if !externals.iter().any(|(e, _)| *e == lw) {
                            externals.push((lw.clone(), n));
                        } else if externals.iter().any(|(e, k)| *e == lw && *k != n) {
                            return Err(format!("{} is called with different numbers of arguments", w));
                        }
                        out.push_str(&lw);
                    }
                    continue;
                }
                if let Some(f) = def.field(w) {
                    if f.id == me.id {
                        return Err(format!("{} reads itself", f.name));
                    }
                    if stored && f.computed.is_some() {
                        return Err(format!("{} is computed: a stored computed field reads stored values of this record only, not other computed fields (make it virtual)", f.name));
                    }
                    if encrypted.contains(&f.pos) && f.pos != 0 {
                        return Err(format!("{} is encrypted: a computed field cannot read it", f.name));
                    }
                    // A field with several values arrives as ONE text with value marks: an operator on it is not a sum over its values
                    // but a "non-numeric" stop at run time, for every record, so `sum(line_qty * line_price)` is refused here
                    if let (true, Some(op)) = (f.shape != crate::model::Shape::Single, operator_beside(&items, i)) {
                        return Err(format!(
                            "{} holds several values per record, so an operator ({}) cannot be applied to it: a computed field works on one value at a time. sum({}) and the other functions over the values are fine; a total over a product of two fields of a group is not available yet",
                            f.name,
                            op,
                            f.name.to_ascii_lowercase()
                        ));
                    }
                    if !refs.contains(&f.id) {
                        refs.push(f.id);
                    }
                    let pn = param_name(f);
                    want(ParamKind::Field(f.id), &pn, &mut params, &mut pnames);
                    out.push_str(&pn);
                    continue;
                }
                out.push_str(w);
            }
        }
    }
    if depth != 0 {
        return Err("a ( is never closed".into());
    }
    let source = basic_compile::expression_source(&pnames, &externals, &out);
    let hash = basic_compile::hash(&source);
    Ok(Built { source, params, externals, refs, hash, label: format!("{}.{}", def.name, me.name), volatile: false, hops: 0, heavy: false })
}

fn detail_of(f: &FieldDef) -> basic_check::FieldDetail {
    basic_check::FieldDetail {
        name: f.name.clone(),
        ty: f.ty.name(),
        list: f.shape != crate::model::Shape::Single,
        group: f.group.clone(),
        refto: f.refspec.as_ref().map(|r| r.file.clone()),
        computed: f.computed.is_some(),
        required: f.required,
        pos: f.pos,
        protected: if f.sensitive { Some("sensitive".to_string()) } else { None },
    }
}

fn file_detail(d: &FileDef) -> basic_check::FileDetail {
    let mut det = basic_check::FileDetail { name: d.name.clone(), ..Default::default() };
    for f in &d.fields {
        det.fields.insert(f.name.to_ascii_lowercase(), detail_of(f));
    }
    for g in &d.groups {
        let members: Vec<String> = d.fields.iter().filter(|f| f.group.as_deref() == Some(g.name.as_str())).map(|f| f.name.clone()).collect();
        det.groups.insert(g.name.to_ascii_lowercase(), (g.name.clone(), members));
    }
    det
}

/// What the formulas of the files are read against: the catalog's files, with `replace` (a definition not saved yet) in place of its own.
pub fn schema(st: &crate::state::State, replace: Option<&FileDef>) -> basic_check::Catalog {
    let files = &st.files;
    let mut cat = basic_check::Catalog::default();
    for (name, m) in files {
        let def = match replace {
            Some(r) if r.name == *name => Some(r),
            _ => m.def.as_ref(),
        };
        if let Some(d) = def {
            cat.files.insert(name.to_ascii_lowercase(), d.fields.iter().map(|f| f.name.to_ascii_lowercase()).collect());
            let mut fd = file_detail(d);
            // a same-key member is reached as a ref is (one hop): it reads as a ref field named for the member (round C-SK, K12)
            for r in st.same_key_reaches(name) {
                if let Some(names) = cat.files.get_mut(&name.to_ascii_lowercase()) {
                    names.insert(r.name.to_ascii_lowercase());
                }
                fd.fields.entry(r.name.to_ascii_lowercase()).or_insert_with(|| basic_check::FieldDetail { name: r.name.clone(), ty: "ref".to_string(), refto: Some(r.file.clone()), ..Default::default() });
            }
            // what a formula may not read (decision 10): the file marked sensitive, a field marked sensitive or encrypted
            fd.sensitive = m.row.sensitive;
            for f in d.fields.iter().filter(|f| f.pos > 0 && m.is_encrypted(f.pos)) {
                if let Some(x) = fd.fields.get_mut(&f.name.to_ascii_lowercase()) {
                    x.protected = Some("encrypted".to_string());
                }
            }
            cat.detail.insert(name.to_ascii_lowercase(), fd);
            // a safe function may not read a computed field whose formula follows a ref (DF-50 S4)
            let formulas: Vec<(String, String)> = d.fields.iter().filter_map(|f| f.computed.as_ref().map(|c| (f.name.clone(), c.expr.clone()))).collect();
            if !formulas.is_empty() {
                basic_check::mark_follows_ref(&mut cat, name, &formulas);
            }
        }
    }
    if let Some(r) = replace {
        if !cat.detail.contains_key(&r.name.to_ascii_lowercase()) {
            cat.files.insert(r.name.to_ascii_lowercase(), r.fields.iter().map(|f| f.name.to_ascii_lowercase()).collect());
            cat.detail.insert(r.name.to_ascii_lowercase(), file_detail(r));
        }
    }
    cat
}

/// Turns the formula `expr` of `me` into the function that evaluates it (names stage 6): `cat` is `schema(..)`, `safe` the safe
/// functions it may call.  A formula imported from another system (`source` set) keeps the reading of imported expressions.
pub fn build(cat: &basic_check::Catalog, def: &FileDef, me: &FieldDef, expr: &str, encrypted: &[u32], scope: Option<&ScopeInfo>) -> Result<Built, String> {
    if me.computed.as_ref().is_some_and(|c| c.source.is_some()) {
        return build_legacy(def, me, expr, encrypted);
    }
    if let Some(p) = plain_problems(expr) {
        return Err(p);
    }
    use basic_check::formula::{self, PKind};
    let stored = me.is_stored_computed();
    let id_name = def.id_name.clone().unwrap_or_else(|| "id".to_string());
    let env = formula::Env { cat, file: &def.name, row_group: me.group.as_deref(), safe: scope.map(|s| &s.safe[..]).unwrap_or(&[]), name: &me.name, ty: &me.ty.name(), id_name: &id_name, trust_calls: scope.is_none() };
    // a formula that is saved was read in full when it was saved; read again (a catalog loads) it is only translated
    let read = match scope {
        Some(s) => {
            let opts = basic_check::Options { project: basic_check::Project::from_sources(s.sources.clone()), ..Default::default() };
            formula::check(&env, expr, &opts)
        }
        None => formula::translate(&env, expr),
    };
    let t = read.map_err(|ps| {
        // (the formula's own refusals say what is wrong in words; the compiler's come with their code)
        let shown = |p: &basic_check::formula::Problem| if matches!(p.code, "B0270" | "B0271" | "B0272" | "B0273") { p.message.clone() } else { format!("{}: {}", p.code, p.message) };
        // (a function of yours is only found in a live deployment: with none, say so)
        let hint = if scope.is_some_and(|s| s.sources.is_empty()) && ps.iter().any(|p| p.message.contains("is not a safe function")) {
            " (no deployment is live in this database, so there is no `safe function` to call: `wmv project deploy DIR --db DB --promote` makes one)"
        } else {
            ""
        };
        if ps.len() == 1 && ps[0].line <= 1 {
            format!("{}{}", shown(&ps[0]), hint)
        } else {
            format!("{}{}", ps.iter().map(|p| format!("line {}: {}", p.line, shown(p))).collect::<Vec<_>>().join("; "), hint)
        }
    })?;
    if stored {
        if me.group.is_some() {
            return Err("a row formula is virtual: it is worked out for each row when it is read (a stored formula is one value of the record)".into());
        }
        if t.volatile {
            return Err("the formula reads the clock (`today()`), and a stored formula must give the same answer every time: make it virtual (it is `volatile`)".into());
        }
        if !t.externals.is_empty() {
            return Err("a stored formula calls no function of yours: make it virtual".into());
        }
    }
    let mut params: Vec<ParamKind> = Vec::new();
    let mut refs: Vec<u32> = Vec::new();
    for p in &t.params {
        match &p.kind {
            PKind::Id => params.push(ParamKind::Id),
            PKind::Field(n) => {
                let Some(f) = def.field(n) else { return Err(format!("{} is not a field of {}", n, def.name)) };
                if f.id == me.id {
                    return Err(format!("{} reads itself", f.name));
                }
                if stored && f.computed.is_some() {
                    return Err(format!("{} is computed: a stored formula reads stored values of this record only, not other computed fields (make it virtual)", f.name));
                }
                if encrypted.contains(&f.pos) && f.pos != 0 {
                    return Err(format!("{} is encrypted: a formula cannot read it", f.name));
                }
                if !refs.contains(&f.id) {
                    refs.push(f.id);
                }
                params.push(ParamKind::Field(f.id));
            }
            PKind::Group(g) => {
                for f in def.fields.iter().filter(|f| f.group.as_deref() == Some(g.as_str())) {
                    if f.id == me.id {
                        return Err(format!("{} reads itself", f.name));
                    }
                    if stored && f.computed.is_some() {
                        return Err(format!("{} is computed: a stored formula reads stored values of this record only (make it virtual)", f.name));
                    }
                    if encrypted.contains(&f.pos) && f.pos != 0 {
                        return Err(format!("{} is encrypted: a formula cannot read it", f.name));
                    }
                    if !refs.contains(&f.id) {
                        refs.push(f.id);
                    }
                }
                params.push(ParamKind::Group(g.clone()));
            }
            PKind::Path(path) => {
                if stored {
                    return Err(format!("the formula follows a ref ({}): a stored formula reads this record only, and a ref is followed when the formula is read - make it virtual", path.join(".")));
                }
                if let Some(f) = def.field(&path[0]) {
                    if !refs.contains(&f.id) {
                        refs.push(f.id);
                    }
                }
                params.push(ParamKind::Path(path.clone()));
            }
        }
    }
    let hash = basic_compile::hash(&t.source);
    let heavy = t.hops > 0 || params.iter().any(|p| matches!(p, ParamKind::Group(_) | ParamKind::Path(_)));
    Ok(Built { source: t.source, params, externals: t.externals, refs, hash, label: format!("{}.{}", def.name, me.name), volatile: t.volatile, hops: t.hops, heavy })
}

/// Compiles a built expression with the BASIC compiler. The error is the compiler's own
/// diagnostics (code and message), with the expression.
pub fn compile_check(b: &Built, expr: &str) -> Result<(), String> {
    match basic_compile::compile(&b.label, &b.source, &basic_compile::CompileOptions::default()) {
        Ok(_) => Ok(()),
        Err(ds) => {
            let parts: Vec<String> = ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect();
            Err(format!("{} (in: {})", parts.join("; "), expr))
        }
    }
}

/// `build`, then `compile_check`.
pub fn check(cat: &basic_check::Catalog, def: &FileDef, me: &FieldDef, expr: &str, encrypted: &[u32], scope: Option<&ScopeInfo>) -> Result<Built, String> {
    let b = build(cat, def, me, expr, encrypted, scope)?;
    if me.computed.as_ref().is_some_and(|c| c.source.is_some()) {
        compile_check(&b, expr)?;
    } else if let Some(s) = scope {
        // the formula's own reading compiled the function; the code generator may still refuse what the checker let by
        let mods = formula_modules(&b, s);
        let src = basic_check::formula::with_uses(&b.source, &mods);
        let mut o = basic_compile::CompileOptions::default();
        o.check.project = basic_check::Project::from_sources(s.sources.clone());
        match basic_compile::compile(&b.label, &src, &o) {
            Ok(_) => {}
            Err(ds) => return Err(ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>().join("; ")),
        }
    }
    Ok(b)
}

/// Writes `expr` again with the names the fields of `new` have, for the fields it reads in
/// `old` (a rename changes the text, not the meaning).
pub fn rename_in(old: &FileDef, new: &FileDef, expr: &str) -> String {
    rename_in_text(old, new, expr)
}

/// `rename_in` for a formula of several lines: each word that is not a member (`x.word`), not in a text and not in a `//` comment, and
/// not called, is written with the name its field has now.
fn rename_in_text(old: &FileDef, new: &FileDef, expr: &str) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut prev_dot = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if c == '\'' || c == '"' {
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == c {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_dot = false;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let s = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '$' | '%')) {
                i += 1;
            }
            let w: String = chars[s..i].iter().collect();
            let called = chars[i..].iter().find(|x| !x.is_whitespace() || **x == '\n') == Some(&'(');
            if !prev_dot && !called {
                if let Some(f) = old.field(&w) {
                    if let Some(g) = new.field_by_id(f.id) {
                        if !g.answers_to(&w) {
                            out.push_str(&g.name);
                            prev_dot = false;
                            continue;
                        }
                    }
                }
            }
            out.push_str(&w);
            prev_dot = false;
            continue;
        }
        prev_dot = c == '.';
        out.push(c);
        i += 1;
    }
    out
}

/// True when following the reads of virtual computed fields from `start` comes back to it.
pub fn has_cycle(def: &FileDef, start: u32, extra: Option<(&FieldDef, &[u32])>) -> bool {
    fn refs_of<'a>(def: &'a FileDef, id: u32, extra: Option<(&FieldDef, &'a [u32])>) -> Vec<u32> {
        if let Some((f, r)) = extra {
            if f.id == id {
                return r.to_vec();
            }
        }
        def.field_by_id(id).and_then(|f| f.computed.as_ref()).map(|c| c.refs.clone()).unwrap_or_default()
    }
    let mut stack = refs_of(def, start, extra);
    let mut seen: Vec<u32> = Vec::new();
    while let Some(n) = stack.pop() {
        if n == start {
            return true;
        }
        if seen.contains(&n) {
            continue;
        }
        seen.push(n);
        stack.extend(refs_of(def, n, extra));
    }
    false
}

// ---- running it ---------------------------------------------------------------------------

fn tag_of(ty: &FieldType) -> Tag {
    match ty {
        FieldType::Date => Tag::Date,
        FieldType::Time => Tag::Time,
        FieldType::DateTime => Tag::DateTime,
        FieldType::Number(Some(s)) => Tag::Dec(*s),
        _ => Tag::None,
    }
}

/// A number with exactly `scale` decimals (rounded), or None when `raw` is not a number.
pub fn fixed_scale(raw: &str, scale: u8) -> Option<String> {
    let d = text::Decimal::parse(raw).ok()?;
    let s = d.round(scale).to_string_precision(28);
    let (ip, fp) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s, String::new()),
    };
    if scale == 0 {
        return Some(ip);
    }
    let mut f = fp;
    while f.len() < scale as usize {
        f.push('0');
    }
    f.truncate(scale as usize);
    Some(format!("{}.{}", ip, f))
}

/// The value the function gave, in the stored form of the field's type.
pub fn finish(ty: &FieldType, raw: String) -> String {
    match ty {
        FieldType::Number(Some(s)) if !raw.is_empty() => fixed_scale(&raw, *s).unwrap_or(raw),
        // an expression that wrote an ISO date, time or datetime (a text literal) gives the stored digits
        t if t.is_temporal() => crate::value::from_iso(t, &raw).unwrap_or(raw),
        _ => raw,
    }
}

/// The text of a plain field of the record (all its values, with their marks).
fn field_text(f: &FieldDef, data: &[u8]) -> String {
    crate::rec::text(crate::rec::field_slice(data, f.pos))
}

/// The arguments of the function for one record. `virt` gives the value of a virtual computed
/// field this one reads.
pub fn args_for(def: &FileDef, b: &Built, id: &[u8], data: &[u8], virt: &mut dyn FnMut(&FieldDef) -> Result<String, String>) -> Result<Vec<Arg>, String> {
    args_row(None, def, b, id, data, None, virt)
}

/// The values of a field as the list of its values (a list field, or the column of a group member).
fn values_of(f: &FieldDef, data: &[u8], virt: &mut dyn FnMut(&FieldDef) -> Result<String, String>) -> Result<Vec<String>, String> {
    let t = if f.is_virtual() { virt(f)? } else { field_text(f, data) };
    Ok(if t.is_empty() { Vec::new() } else { t.split('\u{1e}').map(str::to_string).collect() })
}

/// The rows of a group as JSON: one object per row, a member's name and its value in that row.
fn group_rows(def: &FileDef, g: &str, data: &[u8], virt: &mut dyn FnMut(&FieldDef) -> Result<String, String>) -> Result<String, String> {
    use text::json::Json;
    let members: Vec<&FieldDef> = def.fields.iter().filter(|f| f.group.as_deref() == Some(g)).collect();
    let mut cols: Vec<(&FieldDef, Vec<String>)> = Vec::new();
    for f in members {
        cols.push((f, values_of(f, data, virt)?));
    }
    let n = cols.iter().filter(|(f, _)| !f.is_virtual()).map(|(_, v)| v.len()).max().unwrap_or_else(|| cols.iter().map(|(_, v)| v.len()).max().unwrap_or(0));
    let rows: Vec<Json> = (0..n).map(|r| Json::Obj(cols.iter().map(|(f, v)| (f.name.clone(), Json::Str(v.get(r).cloned().unwrap_or_default()))).collect())).collect();
    Ok(Json::Arr(rows).to_text())
}

/// Why a formula may not read this field of this file: `sensitive` or `encrypted`.
fn protected(f: &FieldDef, meta: &crate::state::FileMeta) -> Option<&'static str> {
    if f.pos > 0 && meta.is_encrypted(f.pos) {
        Some("encrypted")
    } else if f.sensitive || meta.row.sensitive {
        Some("sensitive")
    } else {
        None
    }
}

/// The value a path of refs ends at: `path` is the ref fields and then the last field (catalog spelling), `data` the record it starts
/// from.  A file or field that is sensitive or encrypted is not followed (a formula reads what its definer could not hide).
#[allow(clippy::too_many_arguments)]
fn follow(st: &crate::state::State, file: &str, def: &FileDef, id: &[u8], data: &[u8], path: &[String], virt: &mut dyn FnMut(&FieldDef) -> Result<String, String>, limit: Duration, depth: u32) -> Result<Arg, String> {
    let none = Arg { text: String::new(), tag: Tag::None };
    let mut cur_file = file.to_string();
    let mut cur_def = def.clone();
    let mut cur_data = data.to_vec();
    let mut cur_id = id.to_vec();
    let mut first = true;
    for (i, name) in path.iter().enumerate() {
        // a same-key member: one hop, to the record that shares this one's key (no partner: nothing)
        if cur_def.field(name).is_none() {
            if let Some(r) = st.same_key_reach(&cur_file, name) {
                if i + 1 == path.len() {
                    return Ok(none);
                }
                let Some((pid, prec)) = partner_record(st, &cur_file, &cur_def, &cur_id, &cur_data, &r) else { return Ok(none) };
                let tdef = st.files.get(&r.file).and_then(|m| m.def.clone()).ok_or_else(|| format!("there is no file {}", r.file))?;
                cur_file = r.file.clone();
                cur_def = tdef;
                cur_data = prec;
                cur_id = pid;
                first = false;
                continue;
            }
        }
        let f = cur_def.field(name).ok_or_else(|| format!("{} is not a field of {}", name, cur_file))?;
        let meta = st.files.get(&cur_file).ok_or_else(|| format!("there is no file {}", cur_file))?;
        // (decision 10: the value is Invalid and says why - never empty; defining the formula was refused when the path was known then)
        if let Some(why) = protected(f, meta) {
            return Ok(Arg { text: format!("{}.{} is {}: a formula may not read it", cur_file, f.name, why), tag: Tag::Invalid });
        }
        let text = if f.is_virtual() {
            if first {
                virt(f)?
            } else {
                compute(st, &cur_file, f, b"", &cur_data, limit, depth + 1)?
            }
        } else {
            field_text(f, &cur_data)
        };
        if i + 1 == path.len() {
            let tag = if text.is_empty() || f.shape != crate::model::Shape::Single { Tag::None } else { tag_of(&f.ty) };
            return Ok(Arg { text, tag });
        }
        let Some(r) = &f.refspec else { return Ok(none) };
        if text.is_empty() {
            return Ok(none);
        }
        let target = st.files.get(&r.file).ok_or_else(|| format!("there is no file {}", r.file))?;
        let Some(tdef) = target.def.as_ref() else { return Ok(none) };
        let Some(rec) = read_record(st.scope, target.row.ks, text.as_bytes()) else { return Ok(none) };
        cur_file = r.file.clone();
        cur_def = tdef.clone();
        cur_data = rec;
        cur_id = text.as_bytes().to_vec();
        first = false;
    }
    Ok(none)
}

/// The partner of record `id` (`data`) of `file` in the same-key member `r`: the partner's id and its record, as they are now.  The key the
/// two share is this record's id (or its joining field's value); the partner is read by its id, or through the unique index of its joining
/// field.  None when there is no partner.
pub fn partner_record(st: &crate::state::State, file: &str, def: &FileDef, id: &[u8], data: &[u8], r: &crate::samekey::Reach) -> Option<(Vec<u8>, Vec<u8>)> {
    let key: Vec<u8> = match r.from_by {
        None => id.to_vec(),
        Some(fid) => field_text(def.field_by_id(fid)?, data).into_bytes(),
    };
    let _ = file;
    if key.is_empty() {
        return None;
    }
    let target = st.files.get(&r.file)?;
    match r.by {
        None => read_record(st.scope, target.row.ks, &key).map(|rec| (key, rec)),
        Some(fid) => {
            let f = target.def.as_ref()?.field_by_id(fid)?;
            let spec = st.ready_index(&r.file, fid)?;
            let entry = crate::value::valid_entry(&f.key(&String::from_utf8_lossy(&key))?);
            let ids = {
                use crate::rules::Lookup;
                let db = STORES.read().unwrap_or_else(|e| e.into_inner()).iter().find(|(s, _)| *s == st.scope).and_then(|(_, w)| w.upgrade())?;
                let mut l = crate::rules::ReaderLookup(db.store().as_ref());
                l.index_ids(spec.ks, &entry, 2)
            };
            let pid = ids.into_iter().next()?;
            read_record(st.scope, target.row.ks, &pid).map(|rec| (pid, rec))
        }
    }
}

/// The arguments for one record, or for one row of a group (`row`: the group and the 0-based row), from the state `st` of the file `file`.
fn args_row(
    st: Option<(&crate::state::State, &str, Duration, u32)>,
    def: &FileDef,
    b: &Built,
    id: &[u8],
    data: &[u8],
    row: Option<(&str, usize)>,
    virt: &mut dyn FnMut(&FieldDef) -> Result<String, String>,
) -> Result<Vec<Arg>, String> {
    let mut out = Vec::with_capacity(b.params.len());
    for p in &b.params {
        out.push(match p {
            ParamKind::Id => Arg { text: String::from_utf8_lossy(id).into_owned(), tag: Tag::None },
            ParamKind::Record => Arg { text: String::from_utf8_lossy(data).into_owned(), tag: Tag::None },
            ParamKind::Field(fid) => {
                let f = def.field_by_id(*fid).ok_or_else(|| "a field the expression reads was dropped".to_string())?;
                if let Some((_, r)) = row.filter(|(g, _)| f.group.as_deref() == Some(*g)) {
                    let vals = values_of(f, data, virt)?;
                    let text = vals.get(r).cloned().unwrap_or_default();
                    let tag = if text.is_empty() { Tag::None } else { tag_of(&f.ty) };
                    Arg { text, tag }
                } else if f.shape != crate::model::Shape::Single {
                    let vals = values_of(f, data, virt)?;
                    let j = text::json::Json::Arr(vals.into_iter().map(text::json::Json::Str).collect());
                    Arg { text: j.to_text(), tag: Tag::Json }
                } else {
                    let text = if f.is_virtual() { virt(f)? } else { field_text(f, data) };
                    let tag = if text.is_empty() { Tag::None } else { tag_of(&f.ty) };
                    Arg { text, tag }
                }
            }
            ParamKind::Group(g) => Arg { text: group_rows(def, g, data, virt)?, tag: Tag::Json },
            ParamKind::Path(path) => match st {
                Some((st, file, limit, depth)) => follow(st, file, def, id, data, path, virt, limit, depth)?,
                None => Arg { text: String::new(), tag: Tag::None },
            },
        });
    }
    Ok(out)
}

/// The value of one computed field of one record, by the installed evaluator. `data` is the
/// record as the caller sees it; reads of virtual fields go deeper (the definition has no cycles).
pub fn compute(st: &crate::state::State, file: &str, f: &FieldDef, id: &[u8], data: &[u8], limit: Duration, depth: u32) -> Result<String, String> {
    compute_answer(st, file, f, id, data, limit, depth).map(|a| a.text)
}

/// As `compute`, and whether the answer is an Invalid value (data that did not fit its kind went into the formula, or the formula
/// divided by nothing); a row formula gives the values of its rows joined by the value mark.
pub fn compute_answer(st: &crate::state::State, file: &str, f: &FieldDef, id: &[u8], data: &[u8], limit: Duration, depth: u32) -> Result<Answer, String> {
    if depth > 32 {
        return Err(format!("computed field {} reads computed fields nested too deeply", f.name));
    }
    let meta = st.files.get(file).ok_or_else(|| format!("there is no file {}", file))?;
    let def = meta.def.as_ref().ok_or_else(|| format!("{} has no definition", file))?;
    let c = f.computed.as_ref().ok_or_else(|| format!("{} is not computed", f.name))?;
    if let Some(e) = &c.error {
        return Err(format!("computed field {} of {} does not compile yet ({}): fix it with `wmv catalog computed`", f.name, file, e));
    }
    let built = st.built(file, f.id).ok_or_else(|| format!("computed field {} of {} was not built", f.name, file))?;
    let built = built.map_err(|e| format!("computed field {} of {}: {}", f.name, file, e))?;
    let ev = evaluator().ok_or_else(|| "this process has no evaluator for computed fields".to_string())?;
    EVALUATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let offset = st.tz.offset_at(crate::value::now_secs());
    // a field marked heavy takes a heavy slot (when the request has a gate) and its run gets the full memory of a run; one that is not has
    // the light allowance, whatever its formula's text suggests (names rows 94-96)
    let _heavy = if c.heavy { Some(enter_heavy()?) } else { None };
    let marked = c.heavy;
    let fail = |e: String| format!("computed field {} of {}, record {}: {}", f.name, file, String::from_utf8_lossy(id), limit_hint(e, marked));
    // a row formula: one answer for each row of its group
    if let (Some(g), true) = (f.group.as_deref(), f.is_virtual()) {
        let rows = def.fields.iter().filter(|x| x.group.as_deref() == Some(g) && !x.is_virtual()).map(|x| values_of(x, data, &mut |_| Ok(String::new())).map(|v| v.len()).unwrap_or(0)).max().unwrap_or(0);
        let mut vals: Vec<String> = Vec::new();
        let mut invalid = false;
        for r in 0..rows {
            let args = args_row(Some((st, file, limit, depth)), def, &built, id, data, Some((g, r)), &mut |x| compute(st, file, x, id, data, limit, depth + 1))?;
            let (raw, inv) = ev.run_answer(&built, args, limit, offset, st.scope).map_err(fail)?;
            invalid |= inv;
            vals.push(finish(&f.ty, raw));
        }
        return Ok(Answer { text: vals.join("\u{1e}"), invalid });
    }
    let args = args_row(Some((st, file, limit, depth)), def, &built, id, data, None, &mut |g| compute(st, file, g, id, data, limit, depth + 1))?;
    let (raw, invalid) = ev.run_answer(&built, args, limit, offset, st.scope).map_err(fail)?;
    Ok(Answer { text: finish(&f.ty, raw), invalid })
}

/// The record with every stored computed field of `meta` brought up to date; None when none
/// changes. An error names the field and the record.
pub fn apply_stored(st: &crate::state::State, meta: &crate::state::FileMeta, id: &[u8], data: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let Some(def) = &meta.def else { return Ok(None) };
    let mut cur: Option<Vec<u8>> = None;
    for f in def.fields.iter().filter(|f| f.is_stored_computed()) {
        let now = cur.as_deref().unwrap_or(data);
        let v = compute(st, &meta.row.name, f, id, now, Duration::from_secs(5), 0)?;
        if v.as_bytes() != crate::rec::field_slice(now, f.pos) {
            cur = Some(crate::rec::set_field(now, f.pos, v.as_bytes()));
        }
    }
    Ok(cur)
}
