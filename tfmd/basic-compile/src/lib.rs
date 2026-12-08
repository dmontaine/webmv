// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `basic-compile`: the checked syntax tree to bytecode for the simple stack VM of the design
//! (section 1).  A [`Program`] is plain data (no object code is ever persisted: programs are
//! compiled in memory, cached by source hash).  A [`Deployment`] is the set of programs one run
//! resolves its CALLs against - one consistent snapshot per run.

pub mod browser;
mod gen;
#[cfg(test)]
mod tests;

use basic_check::Diagnostic;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub use basic_syntax::BinOp;

/// Where a variable lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loc {
    /// A slot of the program's own variables (local routines see these).
    Global(u32),
    /// A slot of the running local routine (its parameters and `private` names).
    Local(u32),
    /// Position `.1` of common declaration `.0`.
    Common(u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chan {
    /// PRINT: the current print unit.
    Print,
    /// CRT / DISPLAY: always the run's own output.
    Crt,
}

/// Which of the optional clauses the statement was written with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clauses {
    pub locked: bool,
    pub error: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FileOp {
    /// `[name]` -> file variable.
    Open,
    Close,
    /// `[f, id, (field)]` -> value.  `lock`: 0 none, 1 shared (L), 2 update (U).
    Read { lock: u8, field: bool },
    /// `[value, f, id, (field)]`.
    Write { keep: bool, field: bool },
    /// `[f, id]`.
    Delete { keep: bool },
    ClearFile,
    RecordLock { update: bool },
    FileLock,
    FileUnlock,
    /// `[(f, (id))]` with `argc` operands.
    Release(u8),
    /// `[f, (n)]`; with `to_var` the list is pushed instead of stored.
    Select { sorted: bool, to_var: bool, has_n: bool },
    /// `[(from)]` -> (new from value when `from == 2`), id.  0 list 0, 1 numbered list, 2 list variable.
    ReadNext { from: u8 },
    /// `[(from)]` -> list as a dynamic array.
    ReadList { from: bool },
    /// `[array, (n)]`.
    FormList { has_n: bool, to_var: bool },
    ClearSelect { all: bool, has_n: bool },
    SaveList,
    GetList { has_n: bool },
    DeleteList,
    /// `[n]`: task lock.
    TaskLock,
    TaskUnlock(bool),
    // ---- names stage 2: the file is named by a constant pushed first (the catalog's name, matched ignoring case)
    /// `[file, id]` -> record value; `record.missing` when absent, or with `or_new` an empty record with that id.
    GetRec { or_new: bool },
    /// `[file, id]` -> 1 / 0.
    HasRec,
    /// `[file]` -> an empty record value with no id.
    NewRec,
    /// `[record, member name]` -> the record of the same-key member that shares the record's key (an empty record when there is none).
    Partner,
    /// `[record]` (`write order`) or `[record, id]` (`write order to id`) -> the record as written.
    PutRec { to: bool },
    /// `[file, id]`: `delete orders, id`; `record.missing` when absent.
    DelRec,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Instr {
    Const(u32),
    Unassigned,
    Load(Loc),
    LoadRaw(Loc),
    Store(Loc),
    LoadAt(u32),
    StoreAt(u32),
    Pop,
    Dup,
    Bin(BinOp),
    Not,
    Neg,
    Fmt,
    Func(u32, u8),
    Extract(u8),
    ReplaceField(u8),
    SubstrGet(u8),
    SubstrSet(u8),
    MatGet(u32, u8),
    MatSet(u32, u8),
    MatDim(u32, u8),
    MatFill(u32),
    MatCopy(u32, u32),
    MatParse(u32),
    MatBuild(u32),
    Jump(u32),
    JumpIf(u32),
    JumpIfNot(u32),
    Branch { then: u32, else_: u32, locked: u32, error: u32 },
    ForTest,
    ForEachInit(Loc),
    ForEachNext { var: Loc, tmp: Loc, end: u32 },
    Gosub(u32),
    Return,
    ReturnVal,
    ReturnTo(u32),
    OnJump { targets: Vec<u32>, gosub: bool, else_: Option<u32> },
    /// A catalogued subroutine: name constant, argument count, bit i set = argument i is written back.
    CallSub { name: u32, argc: u8, dynamic: bool, out_mask: u64 },
    CallLocal { routine: u32, argc: u8, func: bool, out_mask: u64 },
    CallExtFn { name: u32, argc: u8, out_mask: u64 },
    Emit(Chan),
    EmitTab(Chan),
    EmitNl(Chan),
    /// `print on n`: select the unit for the statement's output (pops n).
    Unit,
    Stop(bool),
    Abort(bool),
    End,
    Throw(u8),
    TryBegin(u32),
    TryEnd,
    Assert { text: u32, has_msg: bool },
    Sleep,
    File(FileOp, Clauses),
    TxnBegin,
    TxnEnd,
    Commit,
    Rollback,
    // ---- names stage 2: `transaction ... end transaction`
    /// Open the block's transaction, or join the one that is open.
    TxnJoin,
    /// Leave the block: commit when this block opened the transaction, nothing when it joined (or when `rollback` undid it).
    TxnLeave,
    /// `rollback` inside the block: undo the whole transaction and mark it undone, so every block it was joined by is left too.
    TxnUndo,
    /// Jump when a `rollback` undid the transaction (after a joined block, to leave the one it joined).
    JumpIfAborted(u32),
    /// A callee that hands every passed variable back (a program, a module's routine, `call @name`) gives a KEEP marker for a
    /// parameter that goes by value: when the top of the stack is that marker, drop it and jump (the variable keeps its value).
    JumpIfKeep(u32),
    /// `[command, using...]` pushes captured (if `capturing`), returning (if `returning`).
    /// `named`: bit i set means the i-th `using` argument is a pair (`limit = lim`: its name, then its value) - names stage 5.
    Execute { nusing: u8, named: u32, capturing: bool, returning: bool, silent: bool },
    /// `[item, array, args.., order]` pushes position; flag then/else.  `nargs` 0-2: the field / value path.
    Locate { nargs: u8 },
    /// `ins x before arr<f,v,s>` / `del arr<f,v,s>`: `[x, array, args..]` -> new array.
    InsField(u8),
    DelField(u8),
    /// `[from, to, string]` -> string.
    Convert,
    /// `[old, new, string]` -> string.
    Swap,
    /// `[array, pos]` -> element, flag; the compiler stores both and the new array.
    RemoveNext,
    Precision,
    SetStatus,
    /// `[flag]`: HUSH on / off (suppress all terminal output).
    Hush,
    /// `[text, (unit)]`: HEADING / FOOTING of a print unit.
    Heading { footing: bool, has_unit: bool },
    /// `[(unit), (n)]`: eject the page.
    Page { has_unit: bool, has_n: bool },
    /// CLEARCOMMON: unnamed common back to 0.
    ClearCommon,
    /// A feature that waits for a later build: a run-time error naming it.
    NotAvail(u32),
    /// Sequential files and OSREAD / OSWRITE: run in the out-of-process helper, and only for an approved program.
    Os(OsOp, Clauses),
    // ---- the first batch of language enhancements
    /// `[value]` -> value: check (and tag) it against a local type (`integer`, `decimal(2)` ...); consts name the type and the variable.
    TypeCheck { ty: u32, name: u32 },
    /// The parameters whose bits are set were left out by the caller and filled with their defaults: read by the
    /// call instruction that follows at once (ARG.PRESENT is false for them).
    OmitMask(u64),
    /// ARG.PRESENT of parameter `idx` of the running program (`local` false) or local routine (`local` true).
    ArgPresent { local: bool, idx: u8 },
    /// At the handler of a TRY ... FINALLY: keep the error being handled in a variable ...
    ExcSave(Loc),
    /// ... and raise it again once the FINALLY block has run.
    Rethrow(Loc),
    /// At the start of `catch ... as err`: store the error caught as a collection (`code`, `message`, `field`, `line`) in the variable.
    CatchVal(Loc),
    /// `[source]`: split a collection (names and values) or a list (positions and items) for FOR EACH key, value.
    ForEachPairInit(Loc),
    ForEachPairNext { key: Loc, val: Loc, tmp: Loc, end: u32 },
    // ---- names stage 3: loops over data
    /// `[file name]`: the ids of the file, in id order, as a walk held in `tmp`.
    EachIds(Loc),
    /// The next id of the walk in `tmp` that is still in the file (its name is in `file`): its record value goes to `var`;
    /// jump to `end` when the walk is done.
    EachRec { var: Loc, tmp: Loc, file: Loc, end: u32 },
    /// `[key1 .. keyN]`: add the value of `var` (a record: its id) with its sort keys to the matches held in `acc`.
    EachPush { acc: Loc, var: Loc, nkeys: u8, file: bool },
    /// Order the matches of `acc` by their keys (bit i of `desc` set: key i descending; the sort is stable) into the walk `tmp`.
    /// `desc` and `natural` hold one bit per key: descending, and digit runs compared by value.
    EachSort { acc: Loc, tmp: Loc, desc: u32, natural: u32 },
    /// The matches of `acc`, in the order they were added, as a list value (`select(...)`).
    EachToList(Loc),
    /// `[value, element]` -> boolean: a quantifier (0 any, 1 every, 2 no) over a list on either side of one comparison `test`
    /// (0 `=`, 1 `<>`, 2 `<`, 3 `>`, 4 `<=`, 5 `>=`, 6 like, 7 not like, 8 matches regex, 9 not matches regex).
    Quant { word: u8, test: u8 },
    /// `[value, pattern]` -> boolean: `like` (or `matches regex` when `regex`).
    Like { regex: bool, negated: bool },
}

/// What an `Instr::Os` does.  Operands on the stack: OpenSeq `[path]` -> handle; ReadSeq `[handle]` -> line;
/// WriteSeq `[data, handle]`; WeofSeq and CloseSeq `[handle]`; OsRead `[path]` -> data; OsWrite `[data, path]`;
/// OsDelete (also DELETESEQ) `[path]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsOp {
    /// `mode` bits: 1 append, 2 overwrite, 4 readonly, 8 creating.
    OpenSeq { mode: u8 },
    ReadSeq,
    WriteSeq { flush: bool },
    /// WRITEBLK: the data as it is, with no line end added.
    WriteBlk,
    WeofSeq,
    CloseSeq,
    OsRead,
    OsWrite,
    OsDelete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Program,
    Subroutine,
    Function,
    Test,
}

#[derive(Clone, Debug)]
pub struct CommonDecl {
    pub name: Option<String>,
    /// `SESSION` (kept for the console or API session) or `RUN` (one run).
    pub session: bool,
    pub size: usize,
}

#[derive(Clone, Debug)]
pub struct TryInfo {
    /// For each CATCH clause: its names (lower case) and the pc of its body.
    pub catches: Vec<(Vec<String>, u32)>,
}

#[derive(Clone, Debug)]
pub struct Routine {
    pub name: String,
    pub entry: u32,
    pub nparams: usize,
    pub nlocals: usize,
    pub is_function: bool,
    /// The parameter names, and how each is passed: `byval` unless the parameter says `byref`.
    pub pnames: Vec<String>,
    pub by: Vec<Option<String>>,
    /// Marked `safe function` and found safe by the checker (df50): while one is running the VM refuses a file, the operating system, a
    /// saved select list, `execute` and a call of a routine that is not safe (`sys.safe.violation`).  False for a function the checker of an
    /// older deployment accepted (B0282): it runs exactly as before.
    pub safe: bool,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub slot: u32,
    pub is_mat: bool,
    pub default: Option<String>,
    /// API signature type (`text`, `number` ...), lower case; None off the API.
    pub ty: Option<String>,
    /// `in`, `out` or `inout` as written; None means in.
    pub dir: Option<String>,
    /// `byref` (an alias; the caller must pass a variable); None or `byval`: by value, the rule (the callee owns a copy).
    pub by: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub file: String,
    pub kind: Kind,
    pub params: Vec<Param>,
    pub var_args: bool,
    pub api: bool,
    /// The program is a whole-file `safe function` that passed the checker (df50), as `Routine::safe` says of a routine of the program.
    pub safe: bool,
    /// `RUNS AS role`: the definer-rights declaration (effective only once an administrator approves the source).
    pub runs_as: Option<String>,
    pub nvars: usize,
    pub var_names: Vec<String>,
    pub mat_names: Vec<String>,
    pub code: Vec<Instr>,
    /// Line of each instruction (1-based; 0 = none).
    pub lines: Vec<u32>,
    pub consts: Vec<String>,
    pub commons: Vec<CommonDecl>,
    pub tries: Vec<TryInfo>,
    pub routines: Vec<Routine>,
    /// Lines that hold an executable statement (coverage's denominator).
    pub exec_lines: BTreeSet<u32>,
    pub source_hash: u64,
    /// The strong (BLAKE2b) digest of the source, set by whoever deploys it (zero otherwise):
    /// what approvals are matched against, since `source_hash` is only a cache key.
    pub digest: [u8; 32],
}

impl Program {
    pub fn line_at(&self, pc: usize) -> u32 {
        self.lines.get(pc).copied().unwrap_or(0)
    }
}

/// Options for compiling.
#[derive(Clone, Debug, Default)]
pub struct CompileOptions {
    pub check: basic_check::Options,
}

/// The result of compiling one source file.
pub struct Compiled {
    pub program: Program,
    pub warnings: Vec<Diagnostic>,
}

/// Compile one source file: the checker's errors stop it; otherwise code is generated.
pub fn compile(file: &str, src: &str, opts: &CompileOptions) -> Result<Compiled, Vec<Diagnostic>> {
    let mut o = opts.check.clone();
    if o.path.is_none() && std::path::Path::new(file).is_file() {
        o.path = Some(std::path::PathBuf::from(file));
    }
    let diags = basic_check::check_source(file, src, &o);
    let (errors, warnings): (Vec<_>, Vec<_>) = diags.into_iter().partition(|d| d.severity == basic_syntax::codes::Severity::Error);
    if !errors.is_empty() {
        return Err(errors);
    }
    let parsed = basic_syntax::parse_with(src, o.allow_dotted_names);
    // df50 (S10): a rebuild of an older deployment leaves unmarked the `safe` functions only the new rules refuse (B0282)
    let legacy = basic_check::legacy_safe_names(file, src, &o);
    let mut p = gen::generate_with(file, &parsed.program, &o, legacy).map_err(|mut e| {
        basic_check::diag::attach_source(&mut e, src);
        e
    })?;
    p.source_hash = hash(src);
    Ok(Compiled { program: p, warnings })
}

/// The source of a function program whose body is one expression: `params` are its parameter
/// names, `externals` the functions the expression calls (name, argument count), declared so
/// they resolve against the deployment. The expression must be one line.
pub fn expression_source(params: &[String], externals: &[(String, usize)], expr: &str) -> String {
    let mut src = format!("function cf_expression({})\n", params.join(", "));
    for (name, n) in externals {
        let args: Vec<String> = (1..=*n).map(|i| format!("a{}", i)).collect();
        src.push_str(&format!("deffun {}({})\n", name, args.join(", ")));
    }
    src.push_str(&format!("return ({})\nend\n", expr));
    src
}

/// Compiles one expression (a computed field's) as the body of a function over `params`. The
/// checker's errors come back as diagnostics, as for any program.
pub fn compile_expression(label: &str, params: &[String], externals: &[(String, usize)], expr: &str, opts: &CompileOptions) -> Result<Compiled, Vec<Diagnostic>> {
    compile(label, &expression_source(params, externals, expr), opts)
}

/// FNV-1a of the source text: the cache key (plus the catalog version).
pub fn hash(src: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in src.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// One consistent program set: a run resolves every CALL against the deployment that was current
/// when it started.
#[derive(Clone, Default)]
pub struct Deployment {
    programs: BTreeMap<String, Arc<Program>>,
    /// The sources of the programs (lower-case name to text): the formulas of a database read the `safe` functions of its modules
    /// from here.  Empty when the deployment was built without them.
    sources: Arc<BTreeMap<String, String>>,
    /// Programs the deployment holds as STUBS (DF-55): in the deployment, not runnable.  Lower-case name to the code of the diagnostic
    /// that holds it.  A call of one raises `sys.program.broken` before anything else is looked at.
    broken: BTreeMap<String, String>,
}

impl Deployment {
    pub fn new() -> Deployment {
        Deployment::default()
    }
    /// Holds `name` as a stub, for the reason of `code`.
    pub fn set_broken(&mut self, name: &str, code: &str) {
        self.broken.insert(name.to_ascii_lowercase(), code.to_string());
    }
    /// The code that holds `name` as a stub, when it is one.
    pub fn broken(&self, name: &str) -> Option<&str> {
        let n = name.to_ascii_lowercase();
        self.broken.get(&n).or_else(|| self.broken.get(n.trim_start_matches('!'))).map(|s| s.as_str())
    }
    /// Keeps the sources the programs were compiled from.
    pub fn set_sources(&mut self, sources: Arc<BTreeMap<String, String>>) {
        self.sources = sources;
    }
    pub fn sources(&self) -> Arc<BTreeMap<String, String>> {
        self.sources.clone()
    }
    /// Compile `src` and add it under `name` (lower case).
    pub fn add(&mut self, name: &str, file: &str, src: &str, opts: &CompileOptions) -> Result<(), Vec<Diagnostic>> {
        let c = compile(file, src, opts)?;
        self.programs.insert(name.to_ascii_lowercase(), Arc::new(c.program));
        Ok(())
    }
    pub fn insert(&mut self, name: &str, p: Program) {
        self.programs.insert(name.to_ascii_lowercase(), Arc::new(p));
    }
    /// A program by name; the system catalogue's `!` prefix is not part of a deployed name.
    pub fn get(&self, name: &str) -> Option<Arc<Program>> {
        let n = name.to_ascii_lowercase();
        self.programs.get(&n).or_else(|| self.programs.get(n.trim_start_matches('!'))).cloned()
    }
    pub fn names(&self) -> Vec<String> {
        self.programs.keys().cloned().collect()
    }
    /// Compile every program file of a directory tree (TEST programs are left out).
    pub fn from_dir(dir: &std::path::Path, opts: &CompileOptions) -> (Deployment, Vec<Diagnostic>) {
        let mut d = Deployment::new();
        let mut errs = Vec::new();
        for f in basic_check::collect_files(dir, false) {
            let Some(src) = basic_check::read_source(&f) else { continue };
            let stem = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let mut o = opts.clone();
            o.check.path = Some(f.clone());
            match compile(&f.to_string_lossy(), &src, &o) {
                Ok(c) => {
                    if c.program.kind != Kind::Test {
                        d.programs.insert(stem.to_ascii_lowercase(), Arc::new(c.program));
                    }
                }
                Err(e) => errs.extend(e),
            }
        }
        (d, errs)
    }
}

/// Built-in functions: name, minimum and maximum argument count.  The VM implements each one.
pub const BUILTINS: &[(&str, u8, u8)] = gen::BUILTINS;
