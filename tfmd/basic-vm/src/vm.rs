// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The VM core: frames, the instruction loop, errors and TRY / CATCH, limits and cancellation.

use crate::error::*;
use crate::value::*;
use crate::*;
use basic_compile::{BinOp, Chan, Deployment, Instr, Kind, Loc, Program};
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;
use text::compare::is_true;
use text::Decimal;

#[cfg(not(feature = "store"))]
use crate::nostore::txn;

pub type R<T> = Result<T, Raise>;

/// The database side of a run: a transaction session and the catalog.
pub struct DbContext {
    pub db: Arc<txn::Database>,
    pub session: txn::Session,
    pub catalog: Arc<dyn CatalogView>,
}

pub(crate) struct LocalFrame {
    pub vals: Vec<Value>,
    pub ret_pc: usize,
    pub func: bool,
    pub out_mask: u64,
    pub argc: usize,
    pub gosub_base: usize,
    /// Parameters the caller left out (filled with their defaults).
    pub omitted: u64,
    /// BYVAL parameters: the value the caller passed (handed back unchanged, so the caller's variable is never touched).
    pub byval: Vec<(usize, Value)>,
    /// df50 (S9): this routine, or one that called it, is a `safe function`: the flag a frame INHERITS at its call (never a counter, so a
    /// `try` that unwinds cannot desynchronise it).
    pub in_safe: bool,
}

pub(crate) struct RetSpec {
    pub out_mask: u64,
    pub argc: usize,
    /// Pushes the RETURN value on the caller's stack (an external function).
    pub func: bool,
}

pub(crate) struct Frame {
    pub prog: Arc<Program>,
    pub pc: usize,
    pub vars: Vec<Value>,
    pub mats: Vec<Option<Mat>>,
    pub stack: Vec<Value>,
    pub gosubs: Vec<usize>,
    pub locals: Vec<LocalFrame>,
    pub precision: u8,
    pub ret: Option<RetSpec>,
    /// Definer rights: the grants this frame (and what it calls) runs with, in place of the caller's.
    pub access: Option<Arc<dyn Access>>,
    /// Parameters the caller left out (filled with their defaults).
    pub omitted: u64,
    /// BYVAL parameters: the value the caller passed (handed back unchanged, so the caller's variable is never touched).
    pub byval: Vec<(usize, Value)>,
    /// df50 (S9): this program is a `safe function`, or was called from one (inherited at the call).  The formula's own frame and the
    /// frame of a `where` stay unflagged: they read the record and follow refs; only a safe function's frames are flagged.
    pub in_safe: bool,
}

pub(crate) struct TryEntry {
    frame: usize,
    try_idx: usize,
    prog: Arc<Program>,
    gosubs: usize,
    locals: usize,
    stack: usize,
    txn_depth: usize,
    txn_marks: usize,
}

pub(crate) enum Flow {
    Next,
    Done,
}

pub struct Vm {
    pub(crate) cfg: Config,
    pub(crate) deployment: Arc<Deployment>,
    pub(crate) frames: Vec<Frame>,
    pub(crate) tries: Vec<TryEntry>,
    pub(crate) run_commons: HashMap<String, Vec<Value>>,
    pub(crate) session: SessionState,
    pub(crate) out: Box<dyn Output>,
    pub(crate) executor: Option<Box<dyn Executor>>,
    pub(crate) db: Option<DbContext>,
    pub(crate) access: Option<Arc<dyn Access>>,
    pub(crate) trust: Option<Arc<dyn Trust>>,
    /// The helper processes started in this run: the approved program's hash and the session.
    pub(crate) os: Vec<(u64, Box<dyn OsSession>)>,
    /// The main program's parameters as they stood when it ended (OUT parameters).
    pub(crate) main_out: Vec<Value>,
    pub(crate) flag: u8,
    pub(crate) status: i64,
    pub(crate) exc: (String, String, String),
    pub(crate) rng: u64,
    pub(crate) mem_used: usize,
    pub(crate) out_bytes: usize,
    deadline: Option<Instant>,
    pub(crate) cancel: CancelToken,
    pub(crate) unit: Option<i64>,
    pub(crate) unit_out: HashMap<i64, String>,
    pub(crate) inmat: i64,
    pub(crate) txn_marks: Vec<usize>,
    /// A `rollback` of a `transaction` block undid the transaction: the blocks joined to it are being left.
    pub(crate) txn_aborted: bool,
    /// The transaction depth the run began in (a run inside its caller's transaction): the run
    /// abandons what it began above this depth, never the caller's own.
    pub(crate) base_depth: usize,
    pub(crate) warnings: Vec<String>,
    pub(crate) coverage: HashMap<String, BTreeSet<u32>>,
    pub(crate) steps: u64,
    cur_pc: usize,
    pub(crate) system_return: i64,
    pub(crate) hush: bool,
    pub(crate) pages: HashMap<i64, PageState>,
    /// What the first frame returned when it ended (a function run as the program).
    pub(crate) result: Option<Value>,
    /// Parameters the next call fills with their defaults (set by `OmitMask`, read by the call that follows).
    pub(crate) pending_omit: u64,
    /// The error the latest handler took, whole (a FINALLY block raises it again after it has run).
    pub(crate) last_raise: Option<Raise>,
    /// How many Invalid values this run read, made and wrote.
    pub(crate) invalid: InvalidCounts,
    /// The described files this run has used, by lower-case name (record values share them).
    pub(crate) file_infos: HashMap<String, Arc<FileInfo>>,
    /// The catalog generation `file_infos` (and every view taken since) was read at (DF-8, V1, V2): when the catalog's moves, the
    /// cached views are dropped and each file is looked up again at its next use.
    pub(crate) view_gen: u64,
    /// The shapes of the group rows this run has read (members in the catalog's spelling, the file a ref member points at): a
    /// collection with exactly those keys is a row of its group.
    pub(crate) row_shapes: Vec<Vec<(String, Option<String>)>>,
}

/// How many Invalid values a run met: read from a typed field, made by `parse` (or a typed read that did not fit),
/// written to an unchecked field as their original text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InvalidCounts {
    pub read: u64,
    pub made: u64,
    pub written: u64,
}

impl InvalidCounts {
    pub fn total(&self) -> u64 {
        self.read + self.made + self.written
    }
}

/// HEADING / FOOTING state of one print unit.
#[derive(Clone, Default)]
pub(crate) struct PageState {
    pub heading: String,
    pub footing: String,
    pub line: usize,
    pub page: usize,
    pub started: bool,
}

/// The name an error shows for a program: its own name, or the file's name without directories or
/// extension (never an OS path).
fn display_name(p: &Program) -> String {
    if !p.name.is_empty() {
        return p.name.clone();
    }
    std::path::Path::new(&p.file).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

pub(crate) fn internal(msg: &str) -> Raise {
    Raise::fatal("sys.internal", format!("internal error: {}", msg))
}

/// `s` rounded to `prec` places when it is a COMPUTED number (a decimal point and more than `SETTLE_PLACES` decimals);
/// None for every other text.
pub fn show_number(s: &str, prec: u8) -> Option<String> {
    let dot = s.find('.')?;
    if s.len() - dot - 1 <= text::decimal::SETTLE_PLACES as usize {
        return None;
    }
    let d = Decimal::parse(s).ok()?;
    Some(d.round(prec).to_string_precision(prec))
}

pub fn sv(v: &Value) -> R<&str> {
    match v {
        // an Invalid value gives its original text where only text can be used (a field of a record, an id); the
        // operators and functions that compute check for it first and give Invalid
        Value::Str(s) | Value::Tag(_, s) | Value::Rec(s, _) | Value::Invalid(s) | Value::Record(_, s) => Ok(s),
        // a ref shows as the id it holds
        Value::Ref(_, id) => Ok(id),
        Value::Noted(_, v) => sv(v),
        Value::Unassigned => Err(Raise::unassigned("")),
        _ => Err(Raise::data_type()),
    }
}

impl Vm {
    pub fn new(cfg: Config, deployment: Arc<Deployment>, prog: Arc<Program>, args: Vec<String>) -> Vm {
        // the browser build has no `Instant` (it panics on wasm32-unknown-unknown): its bound is the step budget, `limits.steps`
        #[cfg(not(feature = "store"))]
        let deadline: Option<Instant> = None;
        #[cfg(feature = "store")]
        let deadline = cfg.limits.time.map(|d| Instant::now() + d);
        let seed = cfg.seed.max(1);
        let mut session = SessionState::default();
        session.lists = vec![None; 11];
        let mut vm = Vm {
            cfg,
            deployment,
            frames: Vec::new(),
            tries: Vec::new(),
            run_commons: HashMap::new(),
            session,
            out: Box::new(SharedBuffer::new()),
            executor: None,
            db: None,
            access: None,
            trust: None,
            os: Vec::new(),
            main_out: Vec::new(),
            flag: 0,
            status: 0,
            exc: Default::default(),
            rng: seed,
            mem_used: 0,
            out_bytes: 0,
            deadline,
            cancel: CancelToken::new(),
            unit: None,
            unit_out: HashMap::new(),
            inmat: 0,
            txn_marks: Vec::new(),
            txn_aborted: false,
            base_depth: 0,
            warnings: Vec::new(),
            coverage: HashMap::new(),
            steps: 0,
            cur_pc: 0,
            system_return: 0,
            hush: false,
            pages: HashMap::new(),
            result: None,
            pending_omit: 0,
            last_raise: None,
            invalid: InvalidCounts::default(),
            file_infos: HashMap::new(),
            view_gen: 0,
            row_shapes: Vec::new(),
        };
        let mut f = Vm::new_frame(prog, None);
        for (i, a) in args.into_iter().enumerate() {
            if let Some(p) = f.prog.params.get(i) {
                f.vars[p.slot as usize] = Value::Str(a);
            }
        }
        vm.frames.push(f);
        vm
    }

    pub fn set_output(&mut self, o: Box<dyn Output>) {
        self.out = o;
    }
    pub fn set_executor(&mut self, e: Box<dyn Executor>) {
        self.executor = Some(e);
    }
    pub fn set_db(&mut self, db: DbContext) {
        self.db = Some(db);
    }
    /// As `set_db`, with a session that is already inside its caller's transaction: the run's own
    /// transactions are savepoints above it, and neither its end nor an error of it ends the
    /// caller's.  `take_db` gives the session back.
    pub fn set_db_within(&mut self, db: DbContext) {
        self.base_depth = db.session.depth();
        self.db = Some(db);
    }
    /// The database side of the run, handed back (the session of `set_db_within`).
    pub fn take_db(&mut self) -> Option<DbContext> {
        self.db.take()
    }
    /// The grants the run is held to (None: unrestricted).
    pub fn set_access(&mut self, a: Arc<dyn Access>) {
        self.access = Some(a);
    }
    /// Definer rights and `os` approvals (None: no program has either).
    pub fn set_trust(&mut self, t: Arc<dyn Trust>) {
        self.trust = Some(t);
    }
    /// The value of parameter `i` of the main program after it ended (an OUT parameter), as text.
    pub fn out_arg(&self, i: usize) -> Option<String> {
        match self.main_out.get(i) {
            Some(Value::Str(s)) | Some(Value::Tag(_, s)) | Some(Value::Rec(s, _)) => Some(s.clone()),
            _ => None,
        }
    }
    /// Is parameter `i` of the main program unassigned (never set)?
    pub fn arg_unassigned(&self, i: usize) -> bool {
        matches!(self.main_out.get(i), Some(Value::Unassigned) | None)
    }
    /// Sets parameter `i` of the main program to `v` (a typed value, where `new` takes text).
    pub fn set_arg(&mut self, i: usize, v: Value) {
        if let Some(f) = self.frames.first_mut() {
            if let Some(p) = f.prog.params.get(i) {
                f.vars[p.slot as usize] = v;
            }
        }
    }
    /// The value the main program (a function) returned, once it has finished.
    pub fn take_result_value(&mut self) -> Option<Value> {
        self.result.take()
    }
    pub fn take_result(&mut self) -> Option<String> {
        match self.result.take() {
            Some(Value::Str(s)) | Some(Value::Tag(_, s)) | Some(Value::Rec(s, _)) => Some(s),
            _ => None,
        }
    }
    pub fn set_cancel(&mut self, c: CancelToken) {
        self.cancel = c;
    }
    pub fn set_session(&mut self, mut s: SessionState) {
        if s.lists.len() < 11 {
            s.lists.resize(11, None);
        }
        self.session = s;
    }
    pub fn take_session(&mut self) -> SessionState {
        std::mem::take(&mut self.session)
    }
    pub fn db(&mut self) -> Option<&mut DbContext> {
        self.db.as_mut()
    }
    /// The Invalid values this run read, made and wrote (`wmv basic run` shows them when not zero).
    pub fn invalid_counts(&self) -> InvalidCounts {
        self.invalid
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn coverage(&self) -> &HashMap<String, BTreeSet<u32>> {
        &self.coverage
    }
    pub fn printer_output(&self, unit: i64) -> Option<&String> {
        self.unit_out.get(&unit)
    }
    /// Memory the run holds in variables, in bytes (allocation accounting).
    pub fn memory_used(&self) -> usize {
        self.mem_used
    }
    pub fn out_bytes(&self) -> usize {
        self.out_bytes
    }

    fn new_frame(prog: Arc<Program>, ret: Option<RetSpec>) -> Frame {
        Frame {
            vars: vec![Value::Unassigned; prog.nvars],
            mats: vec![None; prog.mat_names.len()],
            prog,
            pc: 0,
            stack: Vec::new(),
            gosubs: Vec::new(),
            locals: Vec::new(),
            precision: text::decimal::DISPLAY_PRECISION,
            ret,
            access: None,
            omitted: 0,
            byval: Vec::new(),
            in_safe: false,
        }
    }

    /// Is the code now running a `safe function`, or called by one (df50 S9)?  The innermost routine's flag.
    pub(crate) fn in_safe(&self) -> bool {
        match self.frames.last() {
            Some(f) => f.locals.last().map(|l| l.in_safe).unwrap_or(f.in_safe),
            None => false,
        }
    }

    /// df50 (S9): the run-time backstop of a `safe function`.  A safe function reads nothing but its arguments and touches nothing, so
    /// while one is running (or something it called) a file, the operating system, EXECUTE, a saved select list and a call of a routine
    /// that is not safe stop the run: `sys.safe.violation`, fatal (a `try` and a bare `catch` never take it).
    pub(crate) fn guard_safe(&self, what: &str) -> R<()> {
        if self.in_safe() {
            return Err(Raise::fatal(
                "sys.safe.violation",
                format!("{} is not allowed while a `safe function` runs: a safe function reads nothing but its arguments and touches nothing (`wmv basic explain B0274`)", what),
            ));
        }
        Ok(())
    }

    /// Remembers the main program's parameters (OUT values) as the program ends.
    fn capture_main(&mut self) {
        if let Some(f) = self.frames.first() {
            self.main_out = f.prog.params.iter().map(|p| f.vars[p.slot as usize].clone().strip()).collect();
        }
    }

    /// The grants in force: the innermost definer frame's, else the run's own.
    pub(crate) fn access_now(&self) -> Option<Arc<dyn Access>> {
        for f in self.frames.iter().rev() {
            if let Some(a) = &f.access {
                return Some(a.clone());
            }
        }
        self.access.clone()
    }

    pub(crate) fn fr(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("a running frame")
    }

    pub(crate) fn push(&mut self, v: Value) {
        self.fr().stack.push(v);
    }
    /// The top of the stack as the plain value every operation sees (a group's read-time notes are dropped here).
    pub(crate) fn pop(&mut self) -> R<Value> {
        self.pop_keep().map(Value::strip)
    }
    /// The top of the stack with its notes, for the few operations that read a member, an element or a loop of a group.
    pub(crate) fn pop_keep(&mut self) -> R<Value> {
        self.fr().stack.pop().ok_or_else(|| internal("operand stack empty"))
    }
    pub(crate) fn pop_s(&mut self) -> R<String> {
        let v = self.pop()?;
        Ok(sv(&v)?.to_string())
    }
    pub(crate) fn pop_i(&mut self) -> R<i64> {
        let v = self.pop()?;
        self.to_i(&v)
    }
    pub(crate) fn to_i(&self, v: &Value) -> R<i64> {
        let d = self.dec(v)?;
        Ok(d.trunc().to_i64().unwrap_or(0))
    }
    pub(crate) fn dec(&self, v: &Value) -> R<Decimal> {
        // a date, time or datetime is never a number: say what to use, not "non-numeric"
        self.reject_date_tag(v)?;
        let s = sv(v)?;
        Decimal::parse(s).map_err(|e| match e {
            text::Error::NonNumeric => Raise::not_numeric(s),
            o => Raise::text(o),
        })
    }
    /// The display precision of the running routine (`PRECISION n`; 6 by default, as queries show).
    pub(crate) fn precision(&self) -> u8 {
        self.frames.last().map(|f| f.precision).unwrap_or(text::decimal::DISPLAY_PRECISION)
    }
    /// A computed number as a value: the FULL decimal (up to 28 places).  Rounding to the display precision happens only
    /// where the number is shown ([`Vm::shown`]): printed, joined with `:`, formatted, or written into a record or a collection.
    pub(crate) fn dec_val(&self, d: &Decimal) -> Value {
        Value::Str(d.to_string_precision(28))
    }
    /// The text of a number as it is SHOWN: a computed number (more than `SETTLE_PLACES` decimals) rounds to the display
    /// precision; anything else, typed numbers and money included, is shown as it is.
    pub(crate) fn shown<'a>(&self, s: &'a str) -> std::borrow::Cow<'a, str> {
        match show_number(s, self.precision()) {
            Some(t) => std::borrow::Cow::Owned(t),
            None => std::borrow::Cow::Borrowed(s),
        }
    }

    // ---------------------------------------------------------------- limits

    pub(crate) fn tick(&mut self) -> R<()> {
        if self.cancel.is_cancelled() {
            return Err(Raise::fatal("sys.cancelled", "The run was cancelled"));
        }
        if let Some(d) = self.deadline {
            if Instant::now() > d {
                return Err(Raise::fatal("sys.limit.time", "The run exceeded its time limit"));
            }
        }
        Ok(())
    }

    pub(crate) fn account(&mut self, old: usize, new: usize) -> R<()> {
        self.mem_used = self.mem_used.saturating_sub(old) + new;
        if self.mem_used > self.cfg.limits.memory {
            return Err(Raise::fatal("sys.limit.memory", format!("The run exceeded its memory limit of {} bytes", self.cfg.limits.memory)));
        }
        Ok(())
    }

    /// The bytes a select list holds: each id and its 24 bytes of bookkeeping (what SELECT has always charged as its peak).
    pub(crate) fn sel_bytes(ids: &[String]) -> usize {
        ids.iter().map(|i| i.len() + 24).sum()
    }

    /// Stores `new` in numbered list slot `n` (DF-29 FD29-7): a list is charged to the run's memory with `account(0, bytes)` BEFORE it is
    /// stored (past `run.memory` the run stops and nothing is stored), and the list it replaces is refunded with `account(bytes, 0)`.
    pub(crate) fn put_slot(&mut self, n: usize, new: SelList) -> R<()> {
        self.account(0, Vm::sel_bytes(&new.ids))?;
        let old = self.session.lists[n].replace(new);
        if let Some(o) = old {
            self.account(Vm::sel_bytes(&o.ids), 0)?;
        }
        Ok(())
    }

    /// Empties numbered list slot `n`, refunding what it held (READLIST's take, CLEARSELECT).  READNEXT frees nothing: it only moves `pos`.
    pub(crate) fn take_slot(&mut self, n: usize) -> R<Option<SelList>> {
        let old = self.session.lists[n].take();
        if let Some(o) = &old {
            self.account(Vm::sel_bytes(&o.ids), 0)?;
        }
        Ok(old)
    }

    pub(crate) fn write_out(&mut self, s: &str) -> R<()> {
        self.out_bytes += s.len();
        if self.out_bytes > self.cfg.limits.output {
            return Err(Raise::fatal("sys.limit.output", format!("The run exceeded its output limit of {} bytes", self.cfg.limits.output)));
        }
        match self.unit {
            Some(u) if u != 0 => self.unit_out.entry(u).or_default().push_str(s),
            _ => {
                if !self.hush {
                    self.out.write(s)
                }
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------- variables

    fn common_key(prog: &Program, decl: u32) -> (String, bool) {
        let d = &prog.commons[decl as usize];
        (d.name.clone().unwrap_or_default(), d.session)
    }

    pub(crate) fn get_loc(&mut self, loc: Loc, raw: bool) -> R<Value> {
        let v = match loc {
            Loc::Global(i) => self.fr().vars[i as usize].clone(),
            Loc::Local(i) => {
                let f = self.fr();
                f.locals.last().and_then(|l| l.vals.get(i as usize)).cloned().unwrap_or(Value::Unassigned)
            }
            Loc::Common(d, p) => {
                let prog = self.fr().prog.clone();
                let (key, session) = Vm::common_key(&prog, d);
                let size = prog.commons[d as usize].size;
                let store = if session { &mut self.session.commons } else { &mut self.run_commons };
                let e = store.entry(key).or_default();
                if e.len() < size.max(p as usize + 1) {
                    e.resize(size.max(p as usize + 1), Value::s("0"));
                }
                e[p as usize].clone()
            }
        };
        if !raw && v == Value::Unassigned {
            let name = match loc {
                Loc::Global(i) => self.fr().prog.var_names[i as usize].clone(),
                _ => "variable".to_string(),
            };
            return Err(Raise::unassigned(&name));
        }
        Ok(v)
    }

    pub(crate) fn set_loc(&mut self, loc: Loc, v: Value) -> R<()> {
        let new = v.size();
        let old;
        match loc {
            Loc::Global(i) => {
                old = std::mem::replace(&mut self.fr().vars[i as usize], v).size();
            }
            Loc::Local(i) => {
                let f = self.fr();
                match f.locals.last_mut() {
                    Some(l) => {
                        if (i as usize) >= l.vals.len() {
                            l.vals.resize(i as usize + 1, Value::Unassigned);
                        }
                        old = std::mem::replace(&mut l.vals[i as usize], v).size();
                    }
                    None => return Err(internal("local variable outside a local routine")),
                }
            }
            Loc::Common(d, p) => {
                let prog = self.fr().prog.clone();
                let (key, session) = Vm::common_key(&prog, d);
                let size = prog.commons[d as usize].size;
                let store = if session { &mut self.session.commons } else { &mut self.run_commons };
                let e = store.entry(key).or_default();
                if e.len() < size.max(p as usize + 1) {
                    e.resize(size.max(p as usize + 1), Value::s("0"));
                }
                old = std::mem::replace(&mut e[p as usize], v).size();
            }
        }
        self.account(old, new)
    }

    pub(crate) fn mat(&mut self, m: u32) -> R<&mut Mat> {
        let name = self.fr().prog.mat_names[m as usize].to_uppercase();
        self.fr().mats[m as usize].as_mut().ok_or_else(|| Raise::new("sys.program.invalid_matrix_index", format!("Matrix {} has not been dimensioned", name)))
    }

    // ---------------------------------------------------------------- errors

    fn stack_of(&self) -> Vec<StackEntry> {
        let mut v: Vec<StackEntry> = self
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let pc = if i + 1 == self.frames.len() { self.cur_pc } else { f.pc.saturating_sub(1) };
                StackEntry { program: display_name(&f.prog), line: f.prog.line_at(pc) }
            })
            .collect();
        v.reverse();
        v
    }

    fn run_error(&mut self, r: Raise) -> RunError {
        let stack = self.stack_of();
        // abandon an open transaction: nothing of it survives an error
        let base = self.base_depth;
        if let Some(d) = self.db.as_mut() {
            let mut n = 0;
            while d.session.depth() > base && n < 64 {
                d.session.rollback();
                n += 1;
            }
            if n > 0 {
                self.warnings.push("Rolling back uncommitted transactions".to_string());
            }
        }
        let (program, line) = stack.first().map(|e| (e.program.clone(), e.line)).unwrap_or_default();
        RunError { code: r.code, message: r.message, data: r.data, program, line, stack }
    }

    fn name_covers(name: &str, code: &str) -> bool {
        // `catch 'sys.*'` names a whole family
        let n = name.to_ascii_lowercase();
        let n = n.strip_suffix(".*").or_else(|| n.strip_suffix('*')).map(str::to_string).unwrap_or(n);
        let c = code.to_ascii_lowercase();
        c == n || (c.starts_with(&n) && c.as_bytes().get(n.len()) == Some(&b'.'))
    }

    /// Does handler `k` of the try stack take `code`?  `sys$unhandled` takes it only when no
    /// handler further out names it.
    fn handler_clause(&self, k: usize, code: &str) -> Option<usize> {
        let e = &self.tries[k];
        let info = &e.prog.tries[e.try_idx];
        for (ci, (names, _)) in info.catches.iter().enumerate() {
            for n in names {
                if n == "sys$any" || n == "sys$finally" || Vm::name_covers(n, code) {
                    return Some(ci);
                }
                // a bare `catch` takes what the data and the system answer (the registry's codes, `value.*`), never a program's own
                // mistake (`sys.*`): that stops the run unless a `catch` names it
                if n == "sys$reg" && !code.starts_with("sys.") {
                    return Some(ci);
                }
                if n == "sys$unhandled" {
                    let outer = (0..k).any(|j| {
                        let o = &self.tries[j];
                        o.prog.tries[o.try_idx].catches.iter().any(|(ns, _)| ns.iter().any(|x| x == "sys$any" || (x != "sys$unhandled" && Vm::name_covers(x, code))))
                    });
                    if !outer {
                        return Some(ci);
                    }
                }
            }
        }
        None
    }

    /// Would a THROW or run-time error named `code` be handled?  (`CAUGHT`.)
    pub(crate) fn caught(&self, code: &str) -> bool {
        (0..self.tries.len()).rev().any(|k| self.handler_clause(k, code).is_some())
    }

    /// Unwind to a handler for `r`, if there is one.
    fn handle(&mut self, r: &Raise) -> bool {
        if !r.catchable {
            return false;
        }
        for k in (0..self.tries.len()).rev() {
            if let Some(ci) = self.handler_clause(k, &r.code) {
                let e = self.tries.drain(k..).next().expect("entry");
                let prog = e.prog.clone();
                let target = prog.tries[e.try_idx].catches[ci].1 as usize;
                let origin = {
                    let f = &self.frames[self.frames.len() - 1];
                    format!("{}\u{1d}{}", f.prog.name, f.prog.line_at(self.cur_pc))
                };
                self.frames.truncate(e.frame + 1);
                if let Some(d) = self.db.as_mut() {
                    while d.session.depth() > e.txn_depth {
                        d.session.rollback();
                    }
                }
                self.txn_marks.truncate(e.txn_marks);
                let f = self.fr();
                f.gosubs.truncate(e.gosubs);
                f.locals.truncate(e.locals);
                f.stack.truncate(e.stack);
                f.pc = target;
                self.exc = (r.code.clone(), r.data.clone(), origin);
                if self.exc.1.is_empty() {
                    self.exc.1 = r.message.clone();
                }
                self.last_raise = Some(r.clone());
                return true;
            }
        }
        false
    }

    // ---------------------------------------------------------------- running

    /// Run until the program ends or fails.
    pub fn run(&mut self) -> Result<Outcome, RunError> {
        loop {
            match self.step() {
                Ok(Flow::Next) => {}
                Ok(Flow::Done) => return self.finish(),
                Err(r) => {
                    if !self.handle(&r) {
                        return Err(self.run_error(r));
                    }
                }
            }
        }
    }

    fn finish(&mut self) -> Result<Outcome, RunError> {
        // a page in progress ends with its footing
        let units: Vec<i64> = self.pages.iter().filter(|(_, p)| p.started && !p.footing.is_empty()).map(|(u, _)| *u).collect();
        for u in units {
            let r = self.page_text(u, true).and_then(|f| self.raw_unit_write(u, &f));
            if let Err(e) = r {
                return Err(self.run_error(e));
            }
        }
        let base = self.base_depth;
        if let Some(d) = self.db.as_mut() {
            if d.session.depth() > base {
                while d.session.depth() > base {
                    d.session.rollback();
                }
                self.warnings.push("Rolling back uncommitted transactions".to_string());
            }
        }
        Ok(Outcome::Finished)
    }

    /// Pop the current frame: the program ended or returned.  `value` is a function's result.
    fn leave_frame(&mut self, value: Option<Value>) -> R<Flow> {
        if self.frames.len() == 1 {
            self.capture_main();
        }
        let f = self.frames.pop().expect("frame");
        self.tries.retain(|t| t.frame < self.frames.len());
        if self.frames.is_empty() {
            self.result = value;
            return Ok(Flow::Done);
        }
        if let Some(r) = f.ret {
            for i in 0..r.argc.min(64) {
                if r.out_mask & (1 << i) != 0 {
                    // a by-value parameter (and a position past the declared ones) hands back the KEEP marker: the caller's store skips it,
                    // so its variable is left as it was, even when the same variable is also in a `byref` position (DF-53)
                    let v = match f.byval.iter().find(|(k, _)| *k == i) {
                        Some(_) => Value::keep(),
                        None => f.prog.params.get(i).map(|p| f.vars[p.slot as usize].clone()).unwrap_or_else(Value::keep),
                    };
                    self.push(v);
                }
            }
            if r.func {
                self.push(value.unwrap_or_else(|| Value::s("")));
            }
        }
        Ok(Flow::Next)
    }

    fn call_program(&mut self, name: &str, mut args: Vec<Value>, out_mask: u64, func: bool) -> R<Flow> {
        let omit_mask = std::mem::take(&mut self.pending_omit);
        self.tick()?;
        if self.frames.len() >= self.cfg.limits.call_depth {
            // catchable only by name (`catch 'sys.limit.call_depth'`): a bare `catch` never takes a `sys.*` code
            return Err(Raise::new("sys.limit.call_depth", format!("CALLs nested too deeply (limit {})", self.cfg.limits.call_depth)));
        }
        let plain: Vec<String> = args.iter().map(|a| sv(a).unwrap_or("").to_string()).collect();
        if let Some(ex) = self.executor.as_mut() {
            if let Some(res) = ex.call_stub(name, &plain) {
                let outs = res.map_err(|e| Raise::new("sys.call.stub", e))?;
                if func {
                    let v = outs.first().cloned().flatten().unwrap_or_default();
                    self.push(Value::Str(v));
                    return Ok(Flow::Next);
                }
                for (i, _) in args.iter().enumerate() {
                    if out_mask & (1 << i) != 0 {
                        let v = match outs.get(i).cloned().flatten() {
                            Some(n) => Value::Str(n),
                            None => args[i].clone(),
                        };
                        self.push(v);
                    }
                }
                return Ok(Flow::Next);
            }
        }
        // DF-55: a program a catalog change broke is held as a stub.  Checked before the kind and before RUNS AS (a stub has neither),
        // and a `sys.*` code: a bare `catch` does not take it, so a program never carries on as if the call had worked.  Only the
        // name and the code: the diagnostic's message quotes source text and the catalog's names.
        if let Some(code) = self.deployment.broken(name) {
            let mut r = Raise::new("sys.program.broken", format!("The program {} is held and does not run ({}): its source no longer fits the catalog or this version of wmv", name.to_uppercase(), code));
            // the held program's name and the diagnostic's code, for a caller that answers with them (`NAME CODE`)
            r.data = format!("{} {}", name.to_ascii_lowercase(), code);
            return Err(r);
        }
        let Some(prog) = self.deployment.get(name) else {
            return Err(Raise::new("sys.program.not_found", format!("Unable to load '{}' object code: the subroutine is not in the deployment", name)));
        };
        // `call f(p)` of a function runs it, hands back its `byref` parameters and drops the result (DF-49 C3)
        // df50 (S9): a safe function calls only what is safe (a module redeployed without `safe` is another program now)
        let caller_safe = self.in_safe();
        if caller_safe && !prog.safe {
            return Err(Raise::fatal(
                "sys.safe.violation",
                format!("the call of {} is not allowed while a `safe function` runs: {} is not a `safe function` (a safe function calls only safe functions)", name.to_uppercase(), name.to_uppercase()),
            ));
        }
        let wanted = if func { Kind::Function } else { Kind::Subroutine };
        if prog.kind != wanted && !(prog.kind == Kind::Function && !func) {
            return Err(Raise::new("sys.program.not_found", format!("{} is not a {}", name.to_uppercase(), if func { "function" } else { "subroutine" })));
        }
        let np = prog.params.len();
        if args.len() != np && !prog.var_args {
            let missing_ok = args.len() < np && prog.params[args.len()..].iter().all(|p| p.default.is_some());
            if !missing_ok {
                return Err(Raise::new("sys.program.invalid_argct", format!("Argument count mismatch calling {} (Call={}, subr={})", name.to_uppercase(), args.len(), np)));
            }
        }
        let argc = args.len();
        // BYREF: the parameter's value is handed back to the caller's variable when the routine returns, so the caller must have passed one
        for (i, p) in prog.params.iter().enumerate() {
            if p.by.as_deref() == Some("byref") && i < argc && i < 64 && out_mask & (1 << i) == 0 && omit_mask & (1 << i) == 0 {
                return Err(Raise::new(
                    "sys.program.byref",
                    format!("Parameter {} of {} is BYREF: the caller passed an expression, not a variable", p.name.to_uppercase(), name.to_uppercase()),
                ));
            }
        }
        let mut f = Vm::new_frame(prog.clone(), Some(RetSpec { out_mask, argc, func }));
        if prog.runs_as.is_some() {
            if let Some(t) = &self.trust {
                f.access = t.definer(&prog);
            }
        }
        f.omitted = omit_mask;
        f.in_safe = caller_safe || prog.safe;
        for (i, p) in prog.params.iter().enumerate() {
            if i < args.len() {
                // an argument goes by value unless the parameter says `byref` (an API parameter marked OUT / INOUT hands its value back)
                if p.by.as_deref() != Some("byref") && matches!(p.dir.as_deref(), None | Some("in")) {
                    f.byval.push((i, args[i].clone()));
                }
                f.vars[p.slot as usize] = std::mem::replace(&mut args[i], Value::Unassigned);
            } else if let Some(d) = &p.default {
                f.vars[p.slot as usize] = Value::Str(d.clone());
                if i < 64 {
                    f.omitted |= 1 << i;
                }
            }
        }
        self.frames.push(f);
        Ok(Flow::Next)
    }

    fn call_local(&mut self, routine: u32, argc: usize, func: bool, out_mask: u64) -> R<Flow> {
        let omit_mask = std::mem::take(&mut self.pending_omit);
        self.tick()?;
        let mut args = Vec::with_capacity(argc);
        for _ in 0..argc {
            args.push(self.pop()?);
        }
        args.reverse();
        let r = self.fr().prog.routines.get(routine as usize).cloned().ok_or_else(|| internal("no such routine"))?;
        if self.fr().locals.len() + self.frames.len() >= self.cfg.limits.call_depth {
            return Err(Raise::new("sys.limit.call_depth", format!("CALLs nested too deeply (limit {})", self.cfg.limits.call_depth)));
        }
        // df50 (S9): the flag is inherited, never counted: caller.in_safe || routine.safe
        let caller_safe = self.in_safe();
        if caller_safe && !r.safe {
            return Err(Raise::fatal(
                "sys.safe.violation",
                format!("the call of {} is not allowed while a `safe function` runs: {} is not a `safe function` (a safe function calls only safe functions)", r.name.to_uppercase(), r.name.to_uppercase()),
            ));
        }
        if argc != r.nparams {
            return Err(Raise::new("sys.program.invalid_argct", format!("Argument count mismatch calling {} (Call={}, subr={})", r.name.to_uppercase(), argc, r.nparams)));
        }
        let mut byval: Vec<(usize, Value)> = Vec::new();
        for (i, p) in r.by.iter().enumerate() {
            if i >= argc {
                break;
            }
            match p.as_deref() {
                Some("byref") if i < 64 && out_mask & (1 << i) == 0 && omit_mask & (1 << i) == 0 => {
                    let who = r.pnames.get(i).map(|n| n.to_uppercase()).unwrap_or_default();
                    return Err(Raise::new("sys.program.byref", format!("Parameter {} of {} is BYREF: the caller passed an expression, not a variable", who, r.name.to_uppercase())));
                }
                // by value is the rule (a `byval` mark or none)
                Some("byref") => {}
                _ => byval.push((i, args[i].clone())),
            }
        }
        let mut vals = vec![Value::Unassigned; r.nlocals.max(r.nparams)];
        for (i, a) in args.into_iter().enumerate() {
            vals[i] = a;
        }
        let f = self.fr();
        let gosub_base = f.gosubs.len();
        let ret_pc = f.pc;
        f.locals.push(LocalFrame { vals, ret_pc, func, out_mask, argc, gosub_base, omitted: omit_mask, byval, in_safe: caller_safe || r.safe });
        f.pc = r.entry as usize;
        Ok(Flow::Next)
    }

    /// RETURN: back from a GOSUB, a local routine or (in the main program) the end.
    fn do_return(&mut self, value: Option<Value>) -> R<Flow> {
        let f = self.fr();
        let base = f.locals.last().map(|l| l.gosub_base).unwrap_or(0);
        if f.gosubs.len() > base {
            f.pc = f.gosubs.pop().expect("gosub");
            return Ok(Flow::Next);
        }
        if let Some(l) = f.locals.pop() {
            f.pc = l.ret_pc;
            // the hand-backs first, then (for a function) the value on top of them: the caller parks the value, stores them, reloads it
            for i in 0..l.argc.min(64) {
                if l.out_mask & (1 << i) != 0 {
                    // the mask holds the `byref` positions of this routine; a by-value one (never in it) would hand back KEEP
                    let v = match l.byval.iter().find(|(k, _)| *k == i) {
                        Some(_) => Value::keep(),
                        None => l.vals.get(i).cloned().unwrap_or(Value::Unassigned),
                    };
                    f.stack.push(v);
                }
            }
            if l.func {
                f.stack.push(value.unwrap_or_else(|| Value::s("")));
            }
            return Ok(Flow::Next);
        }
        // RETURN with no GOSUB active ends the program (a subroutine returns to its caller)
        self.leave_frame(value)
    }

    fn step(&mut self) -> R<Flow> {
        let (prog, pc) = {
            let f = self.fr();
            (f.prog.clone(), f.pc)
        };
        if pc >= prog.code.len() {
            return self.leave_frame(None);
        }
        self.cur_pc = pc;
        self.fr().pc = pc + 1;
        self.steps += 1;
        if let Some(max) = self.cfg.limits.steps {
            if self.steps > max {
                return Err(Raise::fatal("sys.limit.steps", format!("The formula exceeded its limit of {} steps (`formula_steps`)", max)));
            }
        }
        if self.cfg.coverage {
            let l = prog.line_at(pc);
            if l > 0 {
                self.coverage.entry(prog.name.clone()).or_default().insert(l);
            }
        }
        match &prog.code[pc] {
            Instr::Const(c) => self.push(Value::Str(prog.consts[*c as usize].clone())),
            Instr::Unassigned => self.push(Value::Unassigned),
            Instr::Load(l) => {
                let v = self.get_loc(*l, false)?;
                self.push(v);
            }
            Instr::LoadRaw(l) => {
                let v = self.get_loc(*l, true)?;
                self.push(v);
            }
            Instr::Store(l) => {
                // a copy of a group or of a row (`r = order.lines[1]`) is the same read, so it keeps its notes
                let v = self.pop_keep()?;
                self.set_loc(*l, v)?;
            }
            Instr::LoadAt(c) => {
                let v = self.at_var(&prog.consts[*c as usize])?;
                self.push(v);
            }
            Instr::StoreAt(c) => {
                let v = self.pop_s()?;
                self.session.at_vars.insert(prog.consts[*c as usize].clone(), v);
            }
            Instr::Pop => {
                self.pop()?;
            }
            Instr::Dup => {
                let v = self.fr().stack.last().cloned().ok_or_else(|| internal("dup on empty stack"))?;
                self.push(v);
            }
            Instr::Bin(op) => {
                let b = self.pop()?;
                let a = self.pop()?;
                let r = self.binop(*op, a, b)?;
                self.push(r);
            }
            Instr::Not => {
                let a = self.pop()?;
                if let Value::Invalid(_) = a {
                    self.push(a);
                } else {
                    let t = is_true(sv(&a)?);
                    self.push(Value::bool(!t));
                }
            }
            Instr::Neg => {
                let a = self.pop()?;
                if let Value::Invalid(_) = a {
                    self.invalid.made += 1;
                    self.push(a);
                    return Ok(Flow::Next);
                }
                if let Value::Tag(TagKind::Null, _) = a {
                    self.invalid.made += 1;
                    self.push(Value::Invalid(String::new()));
                    return Ok(Flow::Next);
                }
                self.reject_date_tag(&a)?;
                let d = self.dec(&a)?;
                let r = self.dec_val(&d.neg());
                self.push(r);
            }
            Instr::Fmt => {
                let spec = self.pop_s()?;
                let v = self.pop()?;
                let r = crate::conv::fmt(sv(&v)?, &spec).map_err(|e| Raise::new("sys.format.invalid", e))?;
                self.push(Value::Str(r));
            }
            Instr::Func(n, argc) => {
                let mut args = Vec::with_capacity(*argc as usize);
                for _ in 0..*argc {
                    args.push(self.pop_keep()?);
                }
                args.reverse();
                // only the read of a member, an element or a loop of a group sees a value's notes; every other word gets it plain
                let fname = &prog.consts[*n as usize];
                // (and the put of an element into a group read with its notes, which keeps the other rows' currency)
                if !matches!(fname.as_str(), "$dot" | "$dot.w" | "$idx" | "$dot.idx" | "$idx.set") {
                    args = args.into_iter().map(Value::strip).collect();
                }
                let r = self.func(fname, args)?;
                self.push(r);
            }
            Instr::Extract(n) => self.op_extract(*n as usize)?,
            Instr::ReplaceField(n) => {
                let new = self.pop_s()?;
                // a field of a record holds text: a computed number is stored as it is shown
                let new = show_number(&new, self.precision()).unwrap_or(new);
                let (f, v, s) = self.subs3(*n as usize)?;
                let base = self.pop()?;
                let b = if base == Value::Unassigned { String::new() } else { sv(&base)?.to_string() };
                let r = text::darray::replace(&b, f, v, s, &new).map_err(Raise::text)?;
                // a record value stays a record value (it keeps its names, its id and its ETag)
                match &base {
                    Value::Record(meta, _) => self.push(Value::Record(meta.clone(), r)),
                    _ => self.push(Value::Str(r)),
                }
            }
            Instr::SubstrGet(n) => self.op_substr(*n as usize)?,
            Instr::SubstrSet(n) => self.op_substr_set(*n as usize)?,
            Instr::MatGet(m, n) => {
                let mut subs = Vec::new();
                for _ in 0..*n {
                    subs.push(self.pop_i()?);
                }
                subs.reverse();
                let name = prog.mat_names[*m as usize].to_uppercase();
                let mat = self.mat(*m)?;
                let idx = mat.index(subs[0], subs.get(1).copied().unwrap_or(0));
                let Some(idx) = idx else {
                    return Err(Raise::new("sys.program.invalid_matrix_index", format!("Array subscript out of range in variable {}", name)));
                };
                let v = mat.data[idx].clone();
                if v == Value::Unassigned {
                    let subs: Vec<String> = subs.iter().map(|x| x.to_string()).collect();
                    return Err(Raise::unassigned(&format!("{}({})", name, subs.join(","))));
                }
                self.push(v);
            }
            Instr::MatSet(m, n) => {
                let v = self.pop()?;
                let mut subs = Vec::new();
                for _ in 0..*n {
                    subs.push(self.pop_i()?);
                }
                subs.reverse();
                let name = prog.mat_names[*m as usize].to_uppercase();
                let newsz = v.size();
                let mat = self.mat(*m)?;
                let Some(idx) = mat.index(subs[0], subs.get(1).copied().unwrap_or(0)) else {
                    return Err(Raise::new("sys.program.invalid_matrix_index", format!("Array subscript out of range in variable {}", name)));
                };
                let old = std::mem::replace(&mut mat.data[idx], v).size();
                self.account(old, newsz)?;
            }
            Instr::MatDim(m, n) => {
                let mut d = Vec::new();
                for _ in 0..*n {
                    d.push(self.pop_i()?);
                }
                d.reverse();
                if d.iter().any(|x| *x < 1) || d.len() > 2 {
                    return Err(Raise::new("sys.program.invalid_matrix_index", "Matrix dimensions must be 1 or more"));
                }
                let (r, c) = (d[0] as usize, d.get(1).copied().unwrap_or(0) as usize);
                if r.saturating_mul(c.max(1)).saturating_mul(16) > self.cfg.limits.memory {
                    return Err(Raise::fatal("sys.limit.memory", "The matrix is larger than the memory limit"));
                }
                let mut nm = Mat::new(r, c);
                if let Some(old) = self.fr().mats[*m as usize].take() {
                    // growing keeps the old elements
                    for i in 1..=old.rows {
                        if old.cols == 0 {
                            if c == 0 && i <= r {
                                nm.data[i] = old.data[i].clone();
                            }
                        } else {
                            for j in 1..=old.cols {
                                if let (Some(a), Some(b)) = (old.index(i as i64, j as i64), nm.index(i as i64, j as i64)) {
                                    nm.data[b] = old.data[a].clone();
                                }
                            }
                        }
                    }
                }
                let sz = nm.data.len() * 16;
                self.account(0, sz)?;
                self.fr().mats[*m as usize] = Some(nm);
            }
            Instr::MatFill(m) => {
                let v = self.pop()?;
                let mat = self.mat(*m)?;
                for e in mat.data.iter_mut().skip(1) {
                    *e = v.clone();
                }
            }
            Instr::MatCopy(d, s) => {
                let src = self.mat(*s)?.clone();
                let dst = self.mat(*d)?;
                let n = dst.data.len().min(src.data.len());
                for i in 1..n {
                    dst.data[i] = src.data[i].clone();
                }
            }
            Instr::MatParse(m) => {
                let pv = self.pop()?;
                let types: Option<Arc<Vec<FieldType>>> = match &pv {
                    Value::Rec(_, t) => Some(t.clone()),
                    _ => None,
                };
                let s = sv(&pv)?.to_string();
                let parts: Vec<&str> = s.split('\u{1d}').collect();
                let mat = self.mat(*m)?;
                let n = mat.data.len() - 1;
                let mut filled = 0;
                for i in 1..=n {
                    match parts.get(i - 1) {
                        Some(p) => {
                            mat.data[i] = match types.as_ref().and_then(|t| t.get(i - 1)) {
                                Some(FieldType::Date) if !p.is_empty() => Value::Tag(TagKind::Date, p.to_string()),
                                Some(FieldType::Time) if !p.is_empty() => Value::Tag(TagKind::Time, p.to_string()),
                                Some(FieldType::DateTime) if !p.is_empty() => Value::Tag(TagKind::DateTime, p.to_string()),
                                Some(FieldType::Number { scale }) if !p.is_empty() => Value::Tag(TagKind::Dec(*scale), p.to_string()),
                                _ => Value::s(*p),
                            };
                            filled = i;
                        }
                        None => mat.data[i] = Value::s(""),
                    }
                }
                if mat.cols == 0 && parts.len() > n {
                    mat.data[0] = Value::s(parts[n..].join("\u{1d}"));
                }
                self.inmat = filled as i64;
            }
            Instr::MatBuild(m) => {
                let mat = self.mat(*m)?.clone();
                let mut last = 0;
                for i in 1..mat.data.len() {
                    if mat.data[i] != Value::Unassigned && sv(&mat.data[i]).map(|s| !s.is_empty()).unwrap_or(true) {
                        last = i;
                    }
                }
                let mut parts = Vec::new();
                for i in 1..=last {
                    parts.push(match &mat.data[i] {
                        Value::Unassigned => String::new(),
                        v => sv(v)?.to_string(),
                    });
                }
                self.inmat = last as i64;
                self.push(Value::Str(parts.join("\u{1d}")));
            }
            Instr::Jump(t) => self.jump(*t as usize, pc)?,
            // an Invalid value matches no test: as a condition it is false
            Instr::JumpIf(t) => {
                let v = self.pop()?;
                if !matches!(v, Value::Invalid(_)) && is_true(sv(&v)?) {
                    self.jump(*t as usize, pc)?;
                }
            }
            Instr::JumpIfNot(t) => {
                let v = self.pop()?;
                if matches!(v, Value::Invalid(_)) || !is_true(sv(&v)?) {
                    self.jump(*t as usize, pc)?;
                }
            }
            Instr::Branch { then, else_, locked, error } => {
                let t = match self.flag {
                    0 => *then,
                    1 => *else_,
                    2 => *locked,
                    _ => *error,
                };
                self.flag = 0;
                self.fr().pc = t as usize;
            }
            Instr::ForTest => {
                let step = self.pop()?;
                let limit = self.pop()?;
                let v = self.pop()?;
                let (s, l, x) = (self.dec(&step)?, self.dec(&limit)?, self.dec(&v)?);
                let ok = if s.is_negative() { x >= l } else { x <= l };
                self.push(Value::bool(ok));
            }
            Instr::ForEachInit(tmp) => {
                let delim = self.pop_s()?;
                let kept = self.pop_keep()?;
                // a group read with its notes: each row of the loop keeps the notes of its own row
                let (sval, notes) = match kept {
                    Value::Noted(n, inner) if !n.one => (*inner, Some(n)),
                    other => (other.strip(), None),
                };
                // df50 S9: a file value is not for a safe function, whatever walks it - before the value is converted
                if matches!(sval, Value::File(_)) {
                    self.guard_safe("a file value")?;
                }
                // a list value (`[a, b]`, `list(...)`): each element in turn, not the whole list once
                if let Value::Tag(TagKind::Json, t) = &sval {
                    if let Ok(text::json::Json::Arr(_)) = text::json::parse(t) {
                        let all = self.pairs_of(&sval)?;
                        // pairs_of gives position, element, position, element ...: keep the elements, marked so the
                        // loop turns each back into a value (a nested list stays a list)
                        let items: Vec<String> = all.into_iter().skip(1).step_by(2).map(|e| format!("\u{0}{}", e)).collect();
                        let list = Value::List(SelList::from_ids(items));
                        self.set_loc(*tmp, match notes {
                            Some(n) => Value::Noted(n, Box::new(list)),
                            None => list,
                        })?;
                        return Ok(Flow::Next);
                    }
                }
                let s = sv(&sval)?.to_string();
                let items: Vec<String> = if s.is_empty() {
                    Vec::new()
                } else if delim.is_empty() {
                    s.split(|c| matches!(c, '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{1f}')).map(|x| x.to_string()).collect()
                } else {
                    s.split(delim.as_str()).map(|x| x.to_string()).collect()
                };
                self.set_loc(*tmp, Value::List(SelList::from_ids(items)))?;
            }
            Instr::ForEachNext { var, tmp, end } => {
                let mut l = self.get_loc(*tmp, true)?;
                let mut row_note: Option<(Arc<Notes>, usize)> = None;
                let next = match &mut l {
                    Value::List(sl) => sl.next_id(),
                    Value::Noted(n, inner) => match &mut **inner {
                        Value::List(sl) => {
                            let at = sl.pos;
                            let x = sl.next_id();
                            row_note = Some((n.clone(), at));
                            x
                        }
                        _ => None,
                    },
                    _ => None,
                };
                self.set_loc(*tmp, l)?;
                match next {
                    Some(x) => match x.strip_prefix('\u{0}') {
                        Some(enc) => {
                            let v = Vm::pair_value(enc);
                            let v = match row_note {
                                Some((n, at)) => self.element_of(&n, at, v),
                                None => v,
                            };
                            self.set_loc(*var, v)?
                        }
                        None => self.set_loc(*var, Value::Str(x))?,
                    },
                    None => self.fr().pc = *end as usize,
                }
            }
            // ---- names stage 3: loops over data
            Instr::EachIds(tmp) => self.each_ids(*tmp)?,
            Instr::EachRec { var, tmp, file, end } => {
                if !self.each_rec(*var, *tmp, *file)? {
                    self.fr().pc = *end as usize;
                }
            }
            Instr::EachPush { acc, var, nkeys, file } => self.each_push(*acc, *var, *nkeys, *file)?,
            Instr::EachSort { acc, tmp, desc, natural } => self.each_sort(*acc, *tmp, *desc, *natural)?,
            Instr::EachToList(acc) => {
                let v = self.each_to_list(*acc)?;
                self.push(v);
            }
            Instr::Quant { word, test } => {
                let v = self.quant(*word, *test)?;
                self.push(v);
            }
            Instr::Like { regex, negated } => {
                let p = self.pop()?;
                let v = self.pop()?;
                let b = self.like_test(&v, &p, *regex, *negated)?;
                self.push(Value::bool(b));
            }
            Instr::Gosub(t) => {
                if self.fr().gosubs.len() >= self.cfg.limits.gosub_depth {
                    return Err(Raise::new("sys.program.limit.gosub_depth", "GOSUBs nested too deeply"));
                }
                let f = self.fr();
                f.gosubs.push(pc + 1);
                self.jump(*t as usize, pc)?;
            }
            Instr::Return => return self.do_return(None),
            Instr::ReturnVal => {
                let v = self.pop()?;
                return self.do_return(Some(v));
            }
            Instr::ReturnTo(t) => {
                let f = self.fr();
                let base = f.locals.last().map(|l| l.gosub_base).unwrap_or(0);
                if f.gosubs.len() > base {
                    f.gosubs.pop();
                }
                f.pc = *t as usize;
            }
            Instr::OnJump { targets, gosub, else_ } => {
                let n = self.pop_i()?;
                let len = targets.len() as i64;
                if len == 0 {
                    return Ok(Flow::Next);
                }
                let target = if (n < 1 || n > len) && else_.is_some() { else_.unwrap() } else { targets[(n.clamp(1, len) - 1) as usize] };
                if *gosub && !((n < 1 || n > len) && else_.is_some()) {
                    if self.fr().gosubs.len() >= self.cfg.limits.gosub_depth {
                        return Err(Raise::new("sys.program.limit.gosub_depth", "GOSUBs nested too deeply"));
                    }
                    self.fr().gosubs.push(pc + 1);
                }
                self.jump(target as usize, pc)?;
            }
            Instr::CallSub { name, argc, dynamic, out_mask } => {
                let mut args = Vec::with_capacity(*argc as usize);
                for _ in 0..*argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                let n = if *dynamic { self.pop_s()?.to_ascii_lowercase() } else { prog.consts[*name as usize].clone() };
                return self.call_program(&n, args, *out_mask, false);
            }
            Instr::CallLocal { routine, argc, func, out_mask } => return self.call_local(*routine, *argc as usize, *func, *out_mask),
            Instr::CallExtFn { name, argc, out_mask } => {
                let mut args = Vec::with_capacity(*argc as usize);
                for _ in 0..*argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                return self.call_program(&prog.consts[*name as usize], args, *out_mask, true);
            }
            Instr::Emit(c) => {
                let v = self.pop()?;
                let s = match &v {
                    Value::Invalid(o) => crate::format::invalid_display(o),
                    other => self.shown(sv(other)?).into_owned(),
                };
                if *c == Chan::Print {
                    self.print_out(&s)?;
                } else {
                    self.write_out(&s)?;
                }
            }
            Instr::EmitTab(c) => {
                if *c == Chan::Print {
                    self.print_out("\t")?
                } else {
                    self.write_out("\t")?
                }
            }
            Instr::EmitNl(c) => {
                if *c == Chan::Print {
                    self.print_out("\n")?;
                    self.unit = None;
                } else {
                    self.write_out("\n")?;
                }
            }
            Instr::Hush => {
                let v = self.pop()?;
                self.hush = is_true(sv(&v)?);
            }
            Instr::Heading { footing, has_unit } => {
                let u = if *has_unit { self.pop_i()? } else { self.unit.unwrap_or(0) };
                let t = self.pop_s()?;
                self.expand_heading(&t, 1)?; // refuse an unknown control code now, not at the first page
                let st = self.pages.entry(u).or_default();
                if *footing {
                    st.footing = t;
                } else {
                    st.heading = t;
                }
            }
            Instr::Page { has_unit, has_n } => {
                let n = if *has_n { Some(self.pop_i()?) } else { None };
                let u = if *has_unit { self.pop_i()? } else { self.unit.unwrap_or(0) };
                self.eject(u, n)?;
            }
            Instr::ClearCommon => {
                if let Some(b) = self.run_commons.get_mut("") {
                    for x in b.iter_mut() {
                        *x = Value::s("0");
                    }
                }
            }
            Instr::Unit => {
                let n = self.pop_i()?;
                if !(0..=255).contains(&n) {
                    return Err(Raise::new("sys.program.invalid_unit", "Invalid print unit"));
                }
                self.unit = Some(n);
            }
            Instr::Stop(msg) => {
                if *msg {
                    let m = self.pop_s()?;
                    self.write_out(&format!("{}\n", m))?;
                }
                self.capture_main();
                self.frames.clear();
                return Ok(Flow::Done);
            }
            Instr::Abort(msg) => {
                let m = if *msg { self.pop_s()? } else { String::new() };
                if !m.is_empty() {
                    self.write_out(&format!("{}\n", m))?;
                }
                return Err(Raise::fatal("sys.abort", if m.is_empty() { "Abort".to_string() } else { m }));
            }
            Instr::End => return self.leave_frame(None),
            Instr::Throw(n) => {
                let data = if *n == 2 { self.pop_s()? } else { String::new() };
                let name = self.pop_s()?;
                let first = name.split('.').next().unwrap_or("").to_ascii_lowercase();
                if basic_syntax::tables::RESERVED_ERROR_FAMILIES.contains(&first.as_str()) {
                    return Err(Raise::new("throw.forged_code", format!("throw {:?}: a program's own error code may not begin with `{}` (that word belongs to WebMV's own errors); use the project's own word, for example `shop.oops`", crate::error::clip(&name), first)));
                }
                let mut r = Raise::new(&name.to_ascii_lowercase(), if data.is_empty() { format!("Unhandled exception {}", name) } else { data.clone() });
                r.data = data;
                return Err(r);
            }
            Instr::TryBegin(i) => {
                if self.tries.len() >= 64 {
                    return Err(Raise::new("sys.program.limit.try_depth", "Too many nested TRY statements (64)"));
                }
                let txn_depth = self.db.as_ref().map(|d| d.session.depth()).unwrap_or(0);
                let f = self.frames.len() - 1;
                let (g, l, s) = {
                    let fr = self.fr();
                    (fr.gosubs.len(), fr.locals.len(), fr.stack.len())
                };
                self.tries.push(TryEntry { frame: f, try_idx: *i as usize, prog: prog.clone(), gosubs: g, locals: l, stack: s, txn_depth, txn_marks: self.txn_marks.len() });
            }
            Instr::TryEnd => {
                self.tries.pop();
            }
            Instr::Assert { text, has_msg } => {
                let msg = if *has_msg { Some(self.pop_s()?) } else { None };
                let c = self.pop()?;
                if !is_true(sv(&c)?) {
                    let mut r = Raise::fatal("test.assert", format!("ASSERT failed: {}", prog.consts[*text as usize]));
                    if let Some(m) = msg {
                        r.message.push_str(&format!(" - {}", m));
                        r.data = m;
                    }
                    return Err(r);
                }
            }
            Instr::Sleep => {
                let secs = self.pop()?;
                let d = self.dec(&secs)?.to_f64().clamp(0.0, 3600.0);
                // the browser has no clock to wait on (`Instant::now()` panics there) and must never block the page
                #[cfg(not(feature = "store"))]
                {
                    let _ = d;
                    return Err(Raise::new("browser.no_sleep", "SLEEP is not available in the browser: a page never waits (use a server event or a timer of the form)"));
                }
                #[cfg(feature = "store")]
                {
                    let end = Instant::now() + std::time::Duration::from_secs_f64(d);
                    while Instant::now() < end {
                        self.tick()?;
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
            Instr::File(op, cl) => self.file_op(op, *cl)?,
            Instr::TxnBegin => {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                d.session.begin();
                let depth = d.session.depth();
                self.txn_marks.push(depth);
            }
            Instr::TxnEnd => {
                let mark = self.txn_marks.pop();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if let Some(m) = mark {
                    if d.session.depth() >= m && d.session.in_transaction() {
                        d.session.rollback();
                        self.status = 1021;
                        return Err(Raise::new("sys.txn.end_without_commit", "END TRANSACTION reached without COMMIT or ROLLBACK: the work was rolled back"));
                    }
                }
                self.status = 0;
            }
            Instr::TxnJoin => {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if d.session.in_transaction() {
                    self.txn_marks.push(usize::MAX);
                } else {
                    d.session.begin();
                    let depth = d.session.depth();
                    self.txn_marks.push(depth);
                    self.txn_aborted = false;
                }
            }
            Instr::TxnLeave => {
                let mark = self.txn_marks.pop();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match mark {
                    // this block opened the transaction: it ends here, undone by a `rollback` or committed
                    Some(m) if m != usize::MAX => {
                        if self.txn_aborted {
                            self.txn_aborted = false;
                        } else if d.session.in_transaction() {
                            if let Err(e) = d.session.commit() {
                                if let txn::TxnError::Encrypted { .. } = &e {
                                    return Err(Raise::new("record.encrypted", e.to_string()));
                                }
                                if let txn::TxnError::Refused { .. } = &e {
                                    return Err(self.ref_refused(&e));
                                }
                                return Err(Raise::new("record.conflict", format!("the transaction could not commit and was undone: {}", e)));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Instr::TxnUndo => {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                while d.session.in_transaction() {
                    d.session.rollback();
                }
                self.txn_aborted = true;
            }
            Instr::JumpIfKeep(t) => {
                if self.fr().stack.last().is_some_and(|v| v.is_keep()) {
                    self.fr().stack.pop();
                    self.jump(*t as usize, pc)?;
                }
            }
            Instr::JumpIfAborted(t) => {
                if self.txn_aborted {
                    self.jump(*t as usize, pc)?;
                }
            }
            Instr::Commit => {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if let Err(e) = d.session.commit() {
                    self.status = 1021;
                    // storage's own refusals keep their codes (DF-8 B8), not `sys.txn.commit_failed`
                    match &e {
                        txn::TxnError::Encrypted { .. } => return Err(Raise::new("record.encrypted", e.to_string())),
                        txn::TxnError::Conflict { .. } => return Err(Raise::new("record.conflict", e.to_string())),
                        txn::TxnError::Refused { .. } => return Err(self.ref_refused(&e)),
                        _ => {}
                    }
                    return Err(Raise::fatal("sys.txn.commit_failed", format!("COMMIT failed: {}", e)));
                }
                self.status = 0;
            }
            Instr::Rollback => {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                d.session.rollback();
                self.status = 1021;
            }
            Instr::Execute { nusing, named, capturing, returning, silent } => self.op_execute(*nusing as usize, *named, *capturing, *returning, *silent)?,
            Instr::Locate { nargs } => {
                let order = self.pop_s()?;
                let mut a = Vec::new();
                for _ in 0..*nargs {
                    a.push(self.pop_i()?);
                }
                a.reverse();
                let base = self.pop()?;
                let item = self.pop_s()?;
                let b = if base == Value::Unassigned { String::new() } else { sv(&base)?.to_string() };
                let at = match a.len() {
                    0 => text::locate::At::Fields { start: 1 },
                    1 => text::locate::At::Values { field: a[0], start: 1 },
                    _ => text::locate::At::Subvalues { field: a[0], value: a[1], start: 1 },
                };
                let r = text::locate::locate(&item, &b, at, &order).map_err(Raise::text)?;
                self.flag = if r.found { 0 } else { 1 };
                self.push(Value::int(r.pos as i64));
            }
            Instr::InsField(n) => {
                let (f, v, s) = self.subs3(*n as usize)?;
                let base = self.pop()?;
                let x = self.pop_s()?;
                let b = if base == Value::Unassigned { String::new() } else { sv(&base)?.to_string() };
                let r = text::darray::insert(&b, f, v, s, &x).map_err(Raise::text)?;
                self.push(Value::Str(r));
            }
            Instr::DelField(n) => {
                let (f, v, s) = self.subs3(*n as usize)?;
                let base = self.pop_s()?;
                self.push(Value::Str(text::darray::delete(&base, f, v, s)));
            }
            Instr::Convert => {
                let s = self.pop_s()?;
                let to = self.pop_s()?;
                let from = self.pop_s()?;
                self.push(Value::Str(text::textfn::convert(&from, &to, &s)));
            }
            Instr::Swap => {
                let s = self.pop_s()?;
                let new = self.pop_s()?;
                let old = self.pop_s()?;
                let r = self.change_checked(&s, &old, &new)?;
                self.push(Value::Str(r));
            }
            Instr::RemoveNext => {
                let ptr = self.pop()?;
                let s = self.pop_s()?;
                let p = if ptr == Value::Unassigned { 0 } else { self.to_i(&ptr)? };
                let mut rm = text::darray::Remover::new(&s);
                rm.setrem(p.max(0) as usize);
                let (elem, code) = rm.remove();
                let np = rm.getrem();
                self.push(Value::s(elem));
                self.push(Value::int(code as i64));
                self.push(Value::int(if code == 0 { 0 } else { np as i64 }));
            }
            Instr::Precision => {
                let n = self.pop_i()?;
                if !(0..=28).contains(&n) {
                    return Err(Raise::new("sys.program.invalid_precision", "PRECISION must be 0 to 28"));
                }
                self.fr().precision = n as u8;
            }
            Instr::SetStatus => {
                self.status = self.pop_i()?;
            }
            Instr::Os(op, cl) => self.os_op(*op, *cl)?,
            Instr::OmitMask(m) => self.pending_omit = *m,
            Instr::ArgPresent { local, idx } => {
                let i = *idx as usize;
                let (omitted, v) = if *local {
                    let f = self.fr();
                    match f.locals.last() {
                        Some(l) => (l.omitted, l.vals.get(i).cloned().unwrap_or(Value::Unassigned)),
                        None => (0, Value::Unassigned),
                    }
                } else {
                    let f = self.fr();
                    let slot = f.prog.params.get(i).map(|p| p.slot as usize);
                    (f.omitted, slot.map(|s| f.vars[s].clone()).unwrap_or(Value::Unassigned))
                };
                let left_out = i < 64 && omitted & (1 << i) != 0;
                self.push(Value::bool(!left_out && v != Value::Unassigned));
            }
            Instr::TypeCheck { ty, name } => {
                let v = self.pop()?;
                let r = self.type_check(&prog.consts[*ty as usize], &prog.consts[*name as usize], v)?;
                self.push(r);
            }
            Instr::CatchVal(loc) => {
                let r = self.last_raise.clone().unwrap_or_else(|| Raise::new(&self.exc.0, self.exc.1.clone()));
                let line = self.exc.2.rsplit('\u{1d}').next().and_then(|l| l.parse::<i64>().ok()).unwrap_or(0);
                let mut o = String::from("{\"code\":");
                text::json::write_string(&mut o, &r.code);
                o.push_str(",\"message\":");
                text::json::write_string(&mut o, &r.message);
                o.push_str(",\"field\":");
                text::json::write_string(&mut o, &r.field);
                o.push_str(&format!(",\"line\":{}}}", line));
                self.set_loc(*loc, Value::Tag(TagKind::Json, o))?;
            }
            Instr::ExcSave(loc) => {
                let r = self.last_raise.clone().unwrap_or_else(|| Raise::new(&self.exc.0, self.exc.1.clone()));
                let enc = format!("{}:{}:{}{}{}", r.code.len(), r.message.len(), r.code, r.message, r.data);
                self.set_loc(*loc, Value::Str(enc))?;
            }
            Instr::Rethrow(loc) => {
                let enc = match self.get_loc(*loc, true)? {
                    Value::Str(s) => s,
                    _ => String::new(),
                };
                let mut it = enc.splitn(3, ':');
                let (cl, ml) = (it.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0), it.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0));
                let body = it.next().unwrap_or("");
                let code = body.get(..cl).unwrap_or("").to_string();
                let message = body.get(cl..cl + ml).unwrap_or("").to_string();
                let data = body.get(cl + ml..).unwrap_or("").to_string();
                return Err(Raise { code, message, data, catchable: true, field: String::new() });
            }
            Instr::ForEachPairInit(tmp) => {
                let src = self.pop()?;
                let items = self.pairs_of(&src)?;
                self.set_loc(*tmp, Value::List(SelList::from_ids(items)))?;
            }
            Instr::ForEachPairNext { key, val, tmp, end } => {
                let mut l = self.get_loc(*tmp, true)?;
                let next = match &mut l {
                    Value::List(sl) => sl.next_id().and_then(|k| sl.next_id().map(|v| (k, v))),
                    _ => None,
                };
                self.set_loc(*tmp, l)?;
                match next {
                    Some((k, v)) => {
                        self.set_loc(*key, Value::Str(k))?;
                        self.set_loc(*val, Vm::pair_value(&v))?;
                    }
                    None => self.fr().pc = *end as usize,
                }
            }
            Instr::NotAvail(c) => return Err(Raise::new("sys.feature.not_yet_available", prog.consts[*c as usize].clone())),
        }
        Ok(Flow::Next)
    }

    /// Heading and footing text with the control codes between quotes: `P` page number, `PL` page number and a
    /// new line, `D` date, `T` time, `L` new line.  Any other code is refused.
    pub(crate) fn expand_heading(&self, text: &str, page: usize) -> R<String> {
        let mut out = String::new();
        let mut code = String::new();
        let mut in_code = false;
        for ch in text.chars() {
            if ch == '\'' {
                if in_code {
                    match code.to_ascii_uppercase().as_str() {
                        "P" => out.push_str(&page.to_string()),
                        "PL" => {
                            out.push_str(&page.to_string());
                            out.push('\n');
                        }
                        "L" => out.push('\n'),
                        "D" => out.push_str(&crate::conv::oconv(&self.cfg.clock.day_number().to_string(), "D").unwrap_or_default()),
                        "T" => out.push_str(&crate::conv::secs_to_iso_time(self.cfg.clock.seconds_of_day())),
                        other => return Err(Raise::not_available(&format!("the heading control code '{}'", other))),
                    }
                    code.clear();
                }
                in_code = !in_code;
            } else if in_code {
                code.push(ch);
            } else {
                out.push(ch);
            }
        }
        Ok(out)
    }

    fn page_text(&mut self, u: i64, footing: bool) -> R<String> {
        let st = self.pages.get(&u).cloned().unwrap_or_default();
        let t = if footing { &st.footing } else { &st.heading };
        let mut s = self.expand_heading(t, st.page)?;
        if !s.is_empty() {
            s.push('\n');
        }
        Ok(s)
    }

    fn raw_unit_write(&mut self, u: i64, s: &str) -> R<()> {
        let saved = self.unit;
        self.unit = Some(u);
        let r = self.write_out(s);
        self.unit = saved;
        r
    }

    /// Output to the print unit: with a heading or footing set, lines are counted and pages break.
    pub(crate) fn print_out(&mut self, s: &str) -> R<()> {
        let u = self.unit.unwrap_or(0);
        if !self.pages.contains_key(&u) {
            return self.write_out(s);
        }
        let mut rest = s;
        loop {
            if !self.pages[&u].started {
                let st = self.pages.get_mut(&u).unwrap();
                st.started = true;
                st.page = st.page.max(1);
                let h = self.page_text(u, false)?;
                self.pages.get_mut(&u).unwrap().line += h.matches('\n').count();
                self.raw_unit_write(u, &h)?;
            }
            let (seg, nl) = match rest.find('\n') {
                Some(i) => (&rest[..i], true),
                None => (rest, false),
            };
            self.raw_unit_write(u, seg)?;
            if nl {
                self.raw_unit_write(u, "\n")?;
                let foot = self.page_text(u, true)?.matches('\n').count();
                let st = self.pages.get_mut(&u).unwrap();
                st.line += 1;
                if st.line + foot >= self.cfg.page_length {
                    self.eject(u, None)?;
                }
                rest = &rest[seg.len() + 1..];
            } else {
                break;
            }
            if rest.is_empty() {
                break;
            }
        }
        Ok(())
    }

    /// PAGE: footing, form feed, the next page's heading.
    pub(crate) fn eject(&mut self, u: i64, n: Option<i64>) -> R<()> {
        if !self.pages.contains_key(&u) {
            return self.raw_unit_write(u, "\u{c}");
        }
        let f = self.page_text(u, true)?;
        self.raw_unit_write(u, &f)?;
        self.raw_unit_write(u, "\u{c}")?;
        let st = self.pages.get_mut(&u).unwrap();
        st.page = match n {
            Some(n) if n > 0 => n as usize,
            _ => st.page + 1,
        };
        st.line = 0;
        let h = self.page_text(u, false)?;
        self.pages.get_mut(&u).unwrap().line += h.matches('\n').count();
        self.raw_unit_write(u, &h)
    }

    fn jump(&mut self, t: usize, from: usize) -> R<()> {
        if t <= from {
            self.tick()?;
        }
        self.fr().pc = t;
        Ok(())
    }

    fn op_execute(&mut self, nusing: usize, named: u32, capturing: bool, returning: bool, silent: bool) -> R<()> {
        // df50 (S9): EXECUTE stops a `safe function`
        self.guard_safe("EXECUTE")?;
        if self.cfg.read_only {
            return Err(Raise::new("sys.read_only", "this run is read-only (a computed field): it cannot EXECUTE"));
        }
        // the using arguments, last first: a pair (`limit = lim`) is its value then its name on the stack
        let mut using = Vec::new();
        let mut pairs = Vec::new();
        for i in (0..nusing).rev() {
            let v = self.pop_s()?;
            if i < 32 && named & (1 << i) != 0 {
                let n = self.pop_s()?;
                pairs.push((n, v));
            } else {
                using.push(v);
            }
        }
        using.reverse();
        pairs.reverse();
        let text_ = self.pop_s()?;
        let list0 = self.session.lists[0].as_ref().map(|l| l.ids[l.pos..].to_vec());
        let req = ExecRequest { text: text_.clone(), using, named: pairs, list0 };
        let Some(ex) = self.executor.as_mut() else {
            return Err(Raise::not_available("EXECUTE (the query engine and command processor)"));
        };
        let res = ex.execute(&req).map_err(|e| Raise::new("sys.execute.failed", e))?;
        self.system_return = res.status;
        if let Some(l) = res.list {
            self.session.at_vars.insert("selected".into(), l.len().to_string());
            // the returned list is charged before it is stored; the list it replaces is refunded (DF-29 FD29-7)
            self.put_slot(0, SelList::from_ids(l))?;
        }
        if capturing {
            let out = res.output.trim_end_matches('\n').replace('\n', "\u{1d}");
            self.push(Value::Str(out));
        } else if !silent && !res.output.is_empty() {
            self.write_out(&res.output)?;
        }
        if returning {
            self.push(Value::Str(res.returning));
        }
        Ok(())
    }

    // ---------------------------------------------------------------- operators

    fn reject_date_tag(&self, v: &Value) -> R<()> {
        if let Value::Tag(k, _) = v {
            if *k == TagKind::Json {
                return Err(Raise::tag("a collection or list is not a number: read an element with c{'key'} first"));
            }
            // a boolean is 1 or 0 in arithmetic
            if *k == TagKind::Null {
                return Err(Raise::tag("a null value is not a number: test it with is_null first"));
            }
            if !matches!(k, TagKind::Dec(_) | TagKind::Money(..) | TagKind::Bool) {
                return Err(Raise::tag(format!("a {} value is not a number: use add_days to add days, days_between for the days between, day_number and iso_date to convert", k.name())));
            }
        }
        Ok(())
    }

    pub(crate) fn binop(&mut self, op: BinOp, a: Value, b: Value) -> R<Value> {
        use BinOp::*;
        // a JSON null is data: anything computed from it is Invalid (original text ''), and it matches no test
        let from_null = op != Cat && [&a, &b].iter().any(|v| matches!(v, Value::Tag(TagKind::Null, _)));
        let (a, b) = if from_null {
            self.invalid.made += 1;
            let inv = |v: Value| if matches!(v, Value::Tag(TagKind::Null, _)) { Value::Invalid(String::new()) } else { v };
            (inv(a), inv(b))
        } else {
            (a, b)
        };
        // Invalid values: a test (= <> < > <= >= matches ~=) is false, anything computed from one is Invalid
        // (`:` is the exception: it builds text, and a record is built with it; the Invalid value's original text goes in,
        // and the field it lands in is what accepts it, stores it as typed or refuses it with record.invalid)
        if let Some(inv) = [&a, &b].into_iter().find(|v| matches!(v, Value::Invalid(_))).filter(|_| op != Cat) {
            return Ok(match op {
                Eq | Ne | Lt | Gt | Le | Ge | ICaseEq | Match => Value::bool(false),
                _ => {
                    // arithmetic on an Invalid value makes another, once per operation (a null turned Invalid just above counted already)
                    if !from_null {
                        self.invalid.made += 1;
                    }
                    inv.clone()
                }
            });
        }
        match op {
            Add | Sub | Mul | Div | IDiv | Pow => {
                self.reject_date_tag(&a)?;
                self.reject_date_tag(&b)?;
                let (x, y) = (self.dec(&a)?, self.dec(&b)?);
                let r = match op {
                    Add => x.add(&y),
                    Sub => x.sub(&y),
                    Mul => x.mul(&y),
                    Div => x.div(&y),
                    IDiv => x.div(&y).map(|q| q.trunc()),
                    _ => x.pow(&y),
                }
                .map_err(Raise::text)?;
                // a computed number (a quotient or a root, more than 20 decimals) in a sum, difference or product settles the
                // result to 20 places, so the guard digits cancel: (1 / 3) * 3 is 1, 22 / 7 * 7 is 22
                let settle = matches!(op, Add | Sub | Mul) && (x.scale() > text::decimal::SETTLE_PLACES || y.scale() > text::decimal::SETTLE_PLACES);
                Ok(self.dec_val(&if settle { r.round(text::decimal::SETTLE_PLACES) } else { r }))
            }
            Cat => {
                // joining makes text: a computed number is shown at the display precision
                let (x, y) = (self.shown(sv(&a)?), self.shown(sv(&b)?));
                if x.len() + y.len() > text::MAX_STRING_BYTES {
                    return Err(Raise::fatal("sys.limit.memory", "Operation exceeds the maximum string size"));
                }
                let mut s = String::with_capacity(x.len() + y.len());
                s.push_str(&x);
                s.push_str(&y);
                Ok(Value::Str(s))
            }
            Eq | Ne | Lt | Gt | Le | Ge => {
                // a comparison takes single values: a list or a column says which of its values must match (names stage 3)
                let is_list = |v: &Value| matches!(v, Value::Tag(TagKind::Json, s) if s.starts_with('['));
                if is_list(&a) != is_list(&b) {
                    return Err(Raise::new(
                        "value.wrong_kind",
                        "a list (or a column of a group) holds many values and is compared like one: say which must match - `any x = 'red'`, `every x > 0` or `no x = 0`",
                    ));
                }
                let Some(o) = self.compare(&a, &b)? else { return Ok(Value::bool(false)) };
                use std::cmp::Ordering::*;
                let r = match op {
                    Eq => o == Equal,
                    Ne => o != Equal,
                    Lt => o == Less,
                    Gt => o == Greater,
                    Le => o != Greater,
                    _ => o != Less,
                };
                Ok(Value::bool(r))
            }
            ICaseEq => Ok(Value::bool(text::compare::eq_nocase(sv(&a)?, sv(&b)?))),
            Match => Ok(Value::bool(text::matches::matches(sv(&a)?, sv(&b)?).map_err(Raise::text)?)),
            And => Ok(Value::bool(is_true(sv(&a)?) && is_true(sv(&b)?))),
            Or => Ok(Value::bool(is_true(sv(&a)?) || is_true(sv(&b)?))),
            AndAlso | OrElse => Err(internal("short-circuit operator reached the VM")),
        }
    }

    fn compare(&self, a: &Value, b: &Value) -> R<Option<std::cmp::Ordering>> {
        // ONE comparison for `=` `<>` `<` `>` `<=` `>=`, `between`, `in`, `find`, `case` and the sorts (batch 2c)
        // None: untyped text that is not a date, against a date: no test is true (bad data, not bad code)
        self.cmp_data(a, b)
    }

    pub(crate) fn subs3(&mut self, n: usize) -> R<(i64, i64, i64)> {
        let mut v = [0i64; 3];
        let mut got = Vec::new();
        for _ in 0..n {
            got.push(self.pop_i()?);
        }
        got.reverse();
        for (i, x) in got.into_iter().enumerate().take(3) {
            v[i] = x;
        }
        Ok((v[0], v[1], v[2]))
    }

    fn op_extract(&mut self, n: usize) -> R<()> {
        let (f, v, s) = self.subs3(n)?;
        let base = self.pop()?;
        let r = match &base {
            Value::Unassigned => return Err(Raise::unassigned("")),
            Value::Invalid(_) => base.clone(),
            Value::Rec(text_, types) => {
                let x = text::darray::extract(text_, f, v, s).to_string();
                match (v, s, f >= 1 && (f as usize) <= types.len()) {
                    (0, 0, true) if !x.is_empty() => self.typed_read(types[f as usize - 1], x),
                    _ => Value::Str(x),
                }
            }
            // a record value read by position: the field of that number, typed as the catalog types it
            Value::Record(meta, text_) => {
                let x = text::darray::extract(text_, f, v, s).to_string();
                match (v, s, f >= 1 && (f as usize) <= meta.info.fields.len()) {
                    (0, 0, true) if !x.is_empty() => {
                        let ty = meta.info.fields[f as usize - 1].ty;
                        self.typed_read(ty, x)
                    }
                    _ => Value::Str(x),
                }
            }
            other => Value::Str(text::darray::extract(sv(other)?, f, v, s).to_string()),
        };
        self.push(r);
        Ok(())
    }

    fn op_substr(&mut self, n: usize) -> R<()> {
        let mut args = Vec::new();
        for _ in 0..n {
            args.push(self.pop()?);
        }
        args.reverse();
        let base = self.pop()?;
        if let Value::Invalid(_) = base {
            self.push(base);
            return Ok(());
        }
        let s = sv(&base)?.to_string();
        let r = match n {
            1 => {
                let k = self.to_i(&args[0])?;
                text::chars::last_chars(&s, k).to_string()
            }
            2 => {
                let (a, b) = (self.to_i(&args[0])?, self.to_i(&args[1])?);
                text::chars::substr(&s, a, b).to_string()
            }
            3 => {
                let d = sv(&args[0])?.to_string();
                let i = self.to_i(&args[1])?;
                let c = if sv(&args[2])? == "*" { text::fields::Count::ToEnd } else { text::fields::Count::N(self.to_i(&args[2])?) };
                text::fields::field(&s, &d, i, c).text
            }
            _ => return Err(Raise::new("sys.program.invalid", "bad substring")),
        };
        self.push(Value::Str(r));
        Ok(())
    }

    fn op_substr_set(&mut self, n: usize) -> R<()> {
        let new = self.pop_s()?;
        let mut args = Vec::new();
        for _ in 0..n {
            args.push(self.pop_i()?);
        }
        args.reverse();
        let base = self.pop()?;
        let s = if base == Value::Unassigned { String::new() } else { sv(&base)?.to_string() };
        let r = match n {
            1 => text::chars::overlay_last(&s, args[0], &new),
            2 => text::chars::overlay(&s, args[0], args[1], &new),
            _ => return Err(Raise::not_available("assigning to a delimited substring x[d,i,n]")),
        };
        self.push(Value::Str(r));
        Ok(())
    }

    pub(crate) fn at_var(&mut self, name: &str) -> R<Value> {
        let c = self.cfg.clock;
        Ok(match name {
            "date" if !self.session.at_vars.contains_key("date") => Value::int(c.day_number()),
            "time" if !self.session.at_vars.contains_key("time") => Value::int(c.seconds_of_day()),
            "year4" => Value::int(crate::conv::mv_to_ymd(c.day_number()).0),
            "year" => Value::int(crate::conv::mv_to_ymd(c.day_number()).0 % 100),
            "month" => Value::int(crate::conv::mv_to_ymd(c.day_number()).1),
            "day" => Value::int(crate::conv::mv_to_ymd(c.day_number()).2),
            "level" => Value::int(1),
            "userno" => Value::int(0),
            "line" => {
                let cp = self.cur_pc;
                Value::int(self.fr().prog.line_at(cp) as i64)
            }
            "exception" => Value::s(self.exc.0.clone()),
            "exception.data" => Value::s(self.exc.1.clone()),
            "exception.origin" => Value::s(self.exc.2.clone()),
            "exception.stack" => Value::s(""),
            "transaction.level" => Value::int(self.db.as_ref().map(|d| d.session.depth() as i64).unwrap_or(0)),
            "transaction.id" => Value::int(0),
            "system.return.code" => Value::int(self.system_return),
            "selected" => Value::s(self.session.at_vars.get("selected").cloned().unwrap_or_else(|| "0".into())),
            "lptrwide" => Value::int(80),
            "lptrhigh" => Value::int(66),
            "ans" | "user0" | "user1" | "user2" | "user3" | "user4" | "id" | "record" | "file.name" | "user.return.code" | "trigger.return.code" | "pstat" | "date" | "time" => {
                Value::s(self.session.at_vars.get(name).cloned().unwrap_or_default())
            }
            _ => Value::s(self.session.at_vars.get(name).cloned().unwrap_or_default()),
        })
    }

    /// CHANGE / SWAP of every occurrence, in chunks so a very long string honours cancellation and limits.
    pub(crate) fn change_checked(&mut self, s: &str, old: &str, new: &str) -> R<String> {
        if old.is_empty() {
            return Ok(s.to_string());
        }
        let mut out = String::with_capacity(s.len());
        let mut last = 0;
        let mut n = 0u32;
        for (b, _) in s.match_indices(old) {
            out.push_str(&s[last..b]);
            out.push_str(new);
            last = b + old.len();
            n += 1;
            if n & 0x3fff == 0 {
                self.tick()?;
                if out.len() > self.cfg.limits.memory {
                    return Err(Raise::fatal("sys.limit.memory", "The result of CHANGE exceeds the memory limit"));
                }
            }
        }
        out.push_str(&s[last..]);
        if out.len() > text::MAX_STRING_BYTES {
            return Err(Raise::fatal("sys.limit.memory", "Operation exceeds the maximum string size"));
        }
        Ok(out)
    }
}

pub(crate) fn no_db() -> Raise {
    Raise::new("sys.file.no_database", "This run has no database: file statements need one (use wmv basic test fixtures or a database)")
}
