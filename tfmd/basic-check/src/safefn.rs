// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-50 (`cleanroom/shared/df50-names.md`): a `safe function` is safe by an ALLOW list.
//!
//! * the statements it may have (S1), the names it owns and the names it reads (S2, C10, C12), the functions it may call (S3), the
//!   files and records it may not reach (S4, S5): each refusal is the one code B0274 with one of three meanings - a statement, a
//!   call, a read (S6, C1);
//! * [`PURE`] is THE list of built-in functions that touch nothing and give the same answer for the same arguments: a formula, a
//!   `where` and a safe function all read it (S3); [`CLOCK`] and [`REFUSED`] are the rest of `tables::FUNCTIONS`, so a future
//!   built-in is closed until somebody places it (the partition test);
//! * a hit of what the checker of an older deployment accepted is the warning B0282 under `legacy_safe` (S10); a hit of the old
//!   deny list stays an error.

use crate::analysis::{assigned_names, Analysis};
use crate::checks::mk;
use crate::diag::Diagnostic;
use crate::project::Project;
use crate::{Catalog, Options};
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::{BinOp, CaseTest, Expr, Item, Param, Parsed, Span, Stmt, StmtKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// THE list (S3): built-in functions that give the same answer for the same arguments and touch nothing - no file, no clock, no
/// chance, no environment.  Canonical spellings (a name written `a_b` or `a.b` is the same entry).
pub const PURE: &[&str] = &[
    "abs", "add_days", "add.months", "alpha", "any", "atan", "ceil", "change", "char", "clamp", "coalesce", "collection", "compare", "convert", "cos", "count", "date.add",
    "date.diff", "date.format", "day", "day.number", "days_between", "dcount", "downcase", "dquote", "ends.with", "eq", "every", "exp", "field", "find", "first", "fix",
    "floor", "fold", "format", "frac", "ge", "gt", "index", "int", "iso.date", "join", "keys", "last", "le", "left", "len", "length", "list", "ln", "lower", "lt", "matches",
    "max", "mid", "min", "mod", "month", "ne", "nfc", "no", "num", "occurrences", "original", "parse", "quote", "replace", "right", "round", "select", "seq", "sin", "size",
    "sort", "soundex", "space", "split", "sqrt", "squote", "starts.with", "str", "sum", "swapcase", "tan", "trim", "trimb", "trimf", "upcase", "values", "weekday", "year",
];

/// The functions that read the clock: a formula may call one (it is then `volatile`); a `where` and a safe function may not (S3).
pub const CLOCK: &[&str] = &["today", "now", "date", "time", "timedate", "mvdate", "mvtime"];

/// The rest of `tables::FUNCTIONS`, refused in a safe function and a `where`: files, records, the system, chance, the environment,
/// sockets, Python, the matrix and dynamic-array families, the removed forms ... (`has` reads a file, `rnd` and `env` are not
/// the same answer twice, `is_empty` / `is_invalid` / `is_null` are B0262).
pub const REFUSED: &[&str] = &[
    "abss", "accept.socket.connection", "acos", "addrs", "adds", "ands", "arg.count", "arg.present", "ascii", "asin", "assigned", "base64", "bitand", "bitnot", "bitor",
    "bitreset", "bitset", "bittest", "bitxor", "bshift", "bxor", "bytelen", "catalogued", "caught", "ccall", "chars", "checksum", "close.socket", "col1", "col2", "counts",
    "crop", "csvbuild", "csvparse", "dcounts", "del", "digest", "dir", "disabled", "div", "divs", "dsort", "ebcdic", "element.exists", "enumerate", "env", "epoch", "eqs",
    "exchange", "execute", "extract", "fcontrol", "fieldinfo", "fields", "fieldstore", "file.status", "fileinfo", "findstr", "fmt", "fmts", "fold.dcount", "formcsv",
    "formlist", "ges", "getenv", "getlist", "getrem", "gettime", "getx", "glen", "groupstore", "gts", "has", "htmlescape", "iconv", "iconvs", "idiv", "ifs", "inmat", "ins",
    "insert.at", "insert.sorted", "is.empty", "is.invalid", "is.null", "ischar", "jboolean", "jbuild", "jmerge", "jnull", "jparse", "jpatch", "jpath", "jsonparse", "jtype",
    "jvalidate", "ldiv", "lens", "locate", "lts", "mapmul", "mat", "maximum", "minimum", "mods", "mvdate.time", "mvdatefmt", "mvepoch", "negs", "nes", "new", "nfd", "not",
    "nots", "nums", "object", "objinfo", "ocons", "oconv", "oconvs", "ors", "ospath", "partner", "pwr", "py_initialize", "py_runfile", "py_runstring", "pyrun", "raise",
    "rdiv", "read", "read.socket", "read_or_new", "readnext", "recordlocked", "regex", "rem", "remove", "replace.at", "reuse", "rnd", "sdpyobj", "selectinfo", "sendmail",
    "sentence", "seqs", "setrem", "sleep", "sortl", "sorts", "spaces", "splice", "spoolerinfo", "ssub", "status", "strs", "subs", "substrings", "sumall", "swap", "system",
    "timeout", "timing", "trimm", "trims", "unassigned", "urlencode", "vartype", "vocpath", "write.socket", "xbuild", "xlate", "xml", "xparse", "xpath",
];

/// What a FORMULA may call besides [`PURE`]: the clock functions the formula language has always had, and `has` (a formula's own
/// `has` reads a list it was given).  A formula is not a safe function: df50 changes nothing for it.
const FORMULA_EXTRA: &[&str] = &["today", "now", "date", "time", "timedate", "has"];

/// The statements the OLD checker (before df50) refused in a safe function: a hit of one stays an error under `legacy_safe`.
const OLD_DENY_VERBS: &[&str] = &[
    "read", "readv", "readu", "write", "writev", "delete", "clear", "clearfile", "transaction", "execute", "os_execute", "call", "print", "display", "input", "stop", "abort",
    "sleep", "chain", "perform", "rollback", "loop", "begin transaction", "openseq", "readseq", "writeseq", "writeseqf", "closeseq", "weofseq", "open", "close", "lock", "unlock",
    "release", "matread", "matwrite", "readblk", "writeblk", "osopen", "osclose", "osread", "oswrite", "osdelete", "osbread", "osbwrite", "deletelist", "sendmail", "getlist",
    "savelist", "formlist", "select", "selectv", "readnext", "readlist",
];

/// The `@` names that are constants (a constant reads nothing).
const AT_CONSTANTS: &[&str] = &["fm", "vm", "sm", "tm", "true", "false"];

/// The spelling the lists compare: lower case, `_` and `.` the same.
pub fn norm(s: &str) -> String {
    s.to_ascii_lowercase().replace('_', ".")
}

fn on(list: &[&str], name: &str) -> bool {
    let n = norm(name);
    list.iter().any(|p| norm(p) == n)
}

/// On THE pure list?
pub fn is_pure(name: &str) -> bool {
    on(PURE, name)
}

/// A clock function?
pub fn is_clock(name: &str) -> bool {
    on(CLOCK, name)
}

/// What a formula may call of the built-ins: THE list, the clock functions it has always had, and `has`.
pub fn formula_callable(name: &str) -> bool {
    is_pure(name) || on(FORMULA_EXTRA, name)
}

/// A built-in function of the language (any of `tables::FUNCTIONS`, or one the old checker also knew by name)?
fn is_builtin(name: &str) -> bool {
    let n = norm(name);
    tables::FUNCTIONS.iter().any(|f| norm(f) == n) || matches!(n.as_str(), "read" | "rnd" | "env") || on(PURE, name) || is_clock(name)
}

/// What the checker of before df50 accepted as a call in a safe function (a hit of the new rules only is B0282 under `legacy_safe`).
fn old_accepts_call(name: &str, same_file_safe: &BTreeSet<String>) -> bool {
    let l = name.to_ascii_lowercase();
    let n = norm(name);
    if on(PURE, name) || on(FORMULA_EXTRA, name) || same_file_safe.contains(&l) {
        return true;
    }
    !(tables::FUNCTIONS.iter().any(|f| norm(f) == n) || matches!(n.as_str(), "read" | "rnd" | "env"))
}

/// The three meanings of B0274 (S6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// A statement it may not have.
    Statement,
    /// A function it may not call.
    Call,
    /// A name, file or record it may not read.
    Read,
}

/// One refusal.
#[derive(Clone, Debug)]
pub struct Hit {
    /// The function (lower case).
    pub function: String,
    pub span: Span,
    pub rule: Rule,
    /// The old deny list refused this too (it stays an error under `legacy_safe`).
    pub old: bool,
    pub message: String,
}

/// What the checks of a function are made against.
pub struct Ctx<'a> {
    pub catalog: Option<&'a Catalog>,
    /// The `safe` functions of the modules the file `use`s, under the names the file gives them (lower case).
    pub module_safe: &'a BTreeSet<String>,
    /// Constants and enums the file or its modules define (a safe function may read them).
    pub consts: &'a BTreeSet<String>,
}

/// The `safe` functions and the constants of the modules a statement list `use`s (`dir` is where the file is).
pub fn scan_uses(stmts: &[Stmt], project: &Project, dir: Option<&Path>) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut safe = BTreeSet::new();
    let mut consts = BTreeSet::new();
    for s in stmts {
        let StmtKind::Generic { verb, items, .. } = &s.kind else { continue };
        if verb != "use" {
            continue;
        }
        let Some(Item::Expr(Expr::Name(m, _))) = items.first() else { continue };
        let mut aliases: Vec<(String, String)> = Vec::new();
        let rest: Vec<&Item> = items[1..].iter().filter(|i| !matches!(i, Item::Comma)).collect();
        for w in rest.chunks(3) {
            if let [Item::Expr(Expr::Name(a, _)), Item::Kw(k), Item::Expr(Expr::Name(b, _))] = w {
                if k == "as" {
                    aliases.push((a.clone(), b.clone()));
                }
            }
        }
        let Some((_, text)) = project.module_source(dir, m) else { continue };
        let text = basic_syntax::lexer::rename_names(&text, &aliases);
        let parsed = basic_syntax::parse(&text);
        for st in &parsed.program.body {
            match &st.kind {
                StmtKind::Routine { prefix, name, .. } if prefix.iter().any(|p| p == "safe") => {
                    safe.insert(name.to_ascii_lowercase());
                }
                StmtKind::Const { name, .. } | StmtKind::Enum { name, .. } => {
                    consts.insert(name.clone());
                }
                _ => {}
            }
        }
    }
    (safe, consts)
}

struct Checker<'a> {
    ctx: &'a Ctx<'a>,
    function: String,
    owned: BTreeSet<String>,
    consts: BTreeSet<String>,
    same_safe: &'a BTreeSet<String>,
    /// Every routine of the file: its parameter names (the labels of a named argument).
    routine_params: &'a BTreeMap<String, Vec<String>>,
    /// Parameters typed with a described file: name to the file's lower-case name.
    records: BTreeMap<String, String>,
    hits: Vec<Hit>,
}

impl<'a> Checker<'a> {
    fn hit(&mut self, span: Span, rule: Rule, old: bool, message: String) {
        self.hits.push(Hit { function: self.function.clone(), span, rule, old, message });
    }

    fn refuse_statement(&mut self, span: Span, what: &str, old: bool) {
        let m = format!(
            "a `safe` function ({}) may not have the statement `{}`: a safe function has no side effects, so its statements are assignments to its own names, `local`, `const`, `if`, `begin case`, `for`, `for each` over a list, `try`, `return`, `throw`, `add` and `remove`",
            self.function, what
        );
        self.hit(span, Rule::Statement, old, m);
    }

    fn refuse_read(&mut self, span: Span, what: &str, why: &str) {
        let m = format!("a `safe` function ({}) may not read {}: {}", self.function, what, why);
        self.hit(span, Rule::Read, false, m);
    }

    fn stmts(&mut self, list: &[Stmt]) {
        for s in list {
            self.stmt(s);
        }
    }

    fn items(&mut self, items: &[Item]) {
        for it in items {
            match it {
                Item::Expr(e) => self.expr(e),
                Item::Stmt(s) => self.stmt(s),
                _ => {}
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Comment { .. } | StmtKind::Error { .. } | StmtKind::Header { .. } => {}
            StmtKind::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            StmtKind::Local { decls } => {
                for d in decls {
                    if let Some(i) = &d.init {
                        self.expr(i);
                    }
                }
            }
            StmtKind::Const { value, .. } => self.expr(value),
            StmtKind::Case { subject, leading, arms } => {
                if let Some(x) = subject {
                    self.expr(x);
                }
                self.stmts(leading);
                for a in arms {
                    for t in &a.tests {
                        match t {
                            CaseTest::Bool(e) | CaseTest::Value(e) | CaseTest::Is(_, e) => self.expr(e),
                            CaseTest::Range(x, y) => {
                                self.expr(x);
                                self.expr(y);
                            }
                            CaseTest::Else => {}
                        }
                    }
                    self.stmts(&a.body);
                }
            }
            StmtKind::Try { body, catches, finally } => {
                self.stmts(body);
                for c in catches {
                    self.stmts(&c.body);
                }
                if let Some(f) = finally {
                    self.stmts(f);
                }
            }
            StmtKind::Generic { verb, items, clauses } => match verb.as_str() {
                "if" | "return" | "throw" | "exit" | "continue" | "add" | "remove" => {
                    self.items(items);
                    for c in clauses {
                        self.stmts(&c.body);
                    }
                }
                other => self.refuse_statement(s.span, other, OLD_DENY_VERBS.contains(&other)),
            },
            StmtKind::Block { verb, items, body, .. } => {
                if verb == "for" {
                    self.items(items);
                    self.stmts(body);
                } else {
                    self.refuse_statement(s.span, verb, OLD_DENY_VERBS.contains(&verb.as_str()));
                }
            }
            StmtKind::Directive { name, .. } => self.refuse_statement(s.span, &format!("${}", name), false),
            StmtKind::Label(_) => self.refuse_statement(s.span, "a label", false),
            StmtKind::ExprStmt(_) => self.refuse_statement(s.span, "an expression used as a statement", false),
            StmtKind::Enum { .. } => self.refuse_statement(s.span, "enum", false),
            StmtKind::Routine { .. } => self.refuse_statement(s.span, "a routine inside a routine", false),
            StmtKind::Common { .. } => self.refuse_statement(s.span, "common", false),
        }
    }

    fn args(&mut self, callee: &str, args: &[Expr]) {
        let c = callee.to_ascii_lowercase();
        for a in args {
            if let Expr::Binary(BinOp::Eq, l, r, _) = a {
                if let Expr::Name(label, _) = &**l {
                    let is_label = match c.as_str() {
                        "format" => tables::FORMAT_OPTIONS.contains(&label.as_str()),
                        "parse" => tables::PARSE_OPTIONS.contains(&label.as_str()),
                        _ => self.routine_params.get(&c).is_some_and(|p| p.iter().any(|x| x == label)),
                    };
                    if is_label {
                        self.expr(r);
                        continue;
                    }
                }
            }
            self.expr(a);
        }
    }

    fn name(&mut self, n: &str, display: &str, sp: Span) {
        let root = n.split('.').next().unwrap_or(n);
        if self.owned.contains(root) || self.consts.contains(root) || self.consts.contains(n) || tables::NAMED_CONSTANTS.iter().any(|(c, _)| *c == root) {
            return;
        }
        let is_file = self.ctx.catalog.is_some_and(|c| c.detail.contains_key(root) || c.files.contains_key(root));
        if is_file {
            self.refuse_read(sp, &format!("the file `{}`", display), "a file is reached with a name that is not its own: pass the value or the list the function needs as an argument");
        } else if root == "session" {
            self.refuse_read(sp, &format!("`{}`", display), "the session is not its argument: pass the value as an argument");
        } else {
            self.refuse_read(sp, &format!("`{}`", display), "it is not a parameter, a name the function assigns or a constant: pass the value as an argument (a name of the program is not shared with a safe function)");
        }
    }

    fn call(&mut self, n: &str, sp: Span) {
        if n.starts_with('@') {
            let m = format!("a `safe` function ({}) may not call `{}`: a computed callee names its function only when it runs, so nothing can say it is safe", self.function, n);
            self.hit(sp, Rule::Call, false, m);
            return;
        }
        let l = n.to_ascii_lowercase();
        if self.same_safe.contains(&l) || self.ctx.module_safe.contains(&l) || is_pure(&l) {
            return;
        }
        if is_clock(&l) {
            let old = !old_accepts_call(&l, self.same_safe);
            let m = format!(
                "a `safe` function ({}) may not call `{}`: it asks the clock, so the answer is not the same for the same arguments; take the value once in a program variable (`t = {}()`) and pass it to the function",
                self.function, n, l
            );
            self.hit(sp, Rule::Call, old, m);
            return;
        }
        // an owned name followed by brackets is an element of a value it holds, not a function
        if self.owned.contains(&l) && !is_builtin(&l) && !self.routine_params.contains_key(&l) {
            return;
        }
        let old = !old_accepts_call(&l, self.same_safe);
        let what = if self.routine_params.contains_key(&l) {
            "a function of this file that is not `safe`"
        } else if is_builtin(&l) {
            "a built-in function that touches something besides its arguments"
        } else {
            "a plain or external function"
        };
        let m = format!(
            "a `safe` function ({}) may not call `{}` ({}): it may call only the built-in functions that touch nothing, the `safe` functions of its own file and those of a module it `use`s - make `{}` a `safe function`, or pass its answer as an argument",
            self.function, n, what, n
        );
        self.hit(sp, Rule::Call, old, m);
    }

    fn dot(&mut self, e: &Expr) {
        let mut members: Vec<String> = Vec::new();
        let mut cur = e;
        while let Expr::Dot(b, m, None, _) = cur {
            members.push(m.clone());
            cur = b;
        }
        members.reverse();
        match cur {
            Expr::Name(root, sp) => {
                let display = format!("{}.{}", root, members.join("."));
                if let (Some(file), Some(cat)) = (self.records.get(root).cloned(), self.ctx.catalog) {
                    if let Some(det) = cat.detail.get(&file) {
                        for (i, m) in members.iter().enumerate() {
                            let k = m.to_ascii_lowercase();
                            if det.groups.contains_key(&k) {
                                break;
                            }
                            let Some(f) = det.fields.get(&k) else { break };
                            if f.computed && cat.follows_ref.contains(&format!("{}.{}", file, k)) {
                                let m2 = format!(
                                    "a `safe` function ({}) may not read the computed member `{}.{}`: its formula follows a ref, so reading it reaches another file; pass the value as an argument (a `where` already follows refs itself)",
                                    self.function, root, members[..=i].join(".")
                                );
                                self.hit(*sp, Rule::Read, false, m2);
                                return;
                            }
                            if (f.refto.is_some() || f.ty == "ref") && i + 1 < members.len() {
                                let followed = format!("{}.{}", root, members[..=i].join("."));
                                let m2 = format!(
                                    "a `safe` function ({}) may not read through the ref `{}`: the record it points at is another file; pass `{}.{}` as an argument (a `where` already follows refs itself)",
                                    self.function,
                                    followed,
                                    followed,
                                    members[i + 1]
                                );
                                self.hit(*sp, Rule::Read, false, m2);
                                return;
                            }
                        }
                    }
                }
                self.name(root, &display, *sp);
            }
            other => self.expr(other),
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Name(n, sp) => self.name(n, n, *sp),
            Expr::At(n, sp) => {
                if !AT_CONSTANTS.contains(&n.as_str()) {
                    self.refuse_read(*sp, &format!("`@{}`", n), "an `@` variable belongs to the run, not to the function: pass the value as an argument");
                }
            }
            Expr::AtCall(_, sp) => self.refuse_read(*sp, "an `@(...)` variable", "it belongs to the run, not to the function"),
            Expr::Mat(n, sp) => self.refuse_read(*sp, &format!("the matrix `{}`", n), "a safe function has no matrix of the program"),
            Expr::DictField(n, sp) => self.refuse_read(*sp, &format!("the dictionary field `{{{}}}`", n), "it belongs to the program's record, not to the function"),
            Expr::Call(n, args, sp) => {
                self.call(n, *sp);
                self.args(n, args);
            }
            Expr::Member(b, n, args, sp) => {
                // `x..name(args)` is the call `name(x, args)`
                self.call(n, *sp);
                self.expr(b);
                if let Some(a) = args {
                    self.args(n, a);
                }
            }
            Expr::Dot(b, m, Some(args), sp) => {
                self.call(m, *sp);
                self.expr(b);
                self.args(m, args);
            }
            Expr::Dot(_, _, None, _) => self.dot(e),
            Expr::Arrow(b, m, args, sp) => {
                self.call(m, *sp);
                self.expr(b);
                if let Some(a) = args {
                    self.args(m, a);
                }
            }
            Expr::Coll(b, args, sp) => {
                // `catalog{'orders'}` with a literal names the file it opens (P2); a computed argument still names `catalog`
                if let (Expr::Name(n, _), Some(Expr::Str(file, _, _))) = (&**b, args.first()) {
                    if n == "catalog" && args.len() == 1 {
                        self.refuse_read(*sp, &format!("the file `{}`", file), "a file is reached with a name that is not its own: pass the value or the list the function needs as an argument");
                        return;
                    }
                }
                if let Expr::Name(n, _) = &**b {
                    if self.records.contains_key(n) {
                        self.refuse_read(*sp, &format!("`{}{{...}}`, a path on a record", n), "a `{ }` path on a record can follow a ref; write the field with a dot (`o.amount`) or pass the value as an argument");
                    }
                }
                self.expr(b);
                for a in args {
                    self.expr(a);
                }
            }
            _ => {
                for c in e.children() {
                    self.expr(c);
                }
            }
        }
    }
}

/// The names a function owns: its parameters, every name it assigns, its locals, loop variables, caught errors and the names bound in
/// brackets (S2).
fn owned_names(params: &[Param], body: &[Stmt]) -> BTreeSet<String> {
    let mut o: BTreeSet<String> = params.iter().map(|p| p.name.clone()).collect();
    o.extend(assigned_names(body));
    basic_syntax::walk::walk_stmts(body, &mut |s| match &s.kind {
        StmtKind::Local { decls } => {
            for d in decls {
                o.insert(d.name.clone());
            }
        }
        StmtKind::Block { verb, items, .. } if verb == "for" && matches!(items.first(), Some(Item::Kw(k)) if k == "each") => {
            for it in items.iter().skip(1) {
                match it {
                    Item::Kw(k) if k == "in" => break,
                    Item::Expr(Expr::Name(n, _)) => {
                        o.insert(n.clone());
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    });
    basic_syntax::walk::walk_all_exprs(body, &mut |_, e| {
        if let Expr::Over { var, .. } = e {
            o.insert(var.clone());
        }
    });
    // `session.tags = ...`, `add session.tags, x` assign THROUGH the session: it never becomes a name the function owns (P1)
    o.remove("session");
    o
}

/// Every refusal of the `safe` functions of a parsed file.
pub fn check_routines(parsed: &Parsed, ctx: &Ctx) -> Vec<Hit> {
    let mut same_safe: BTreeSet<String> = BTreeSet::new();
    let mut routine_params: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut consts: BTreeSet<String> = ctx.consts.clone();
    for s in &parsed.program.body {
        match &s.kind {
            StmtKind::Routine { prefix, name, params, .. } => {
                if prefix.iter().any(|p| p == "safe") {
                    same_safe.insert(name.to_ascii_lowercase());
                }
                routine_params.insert(name.to_ascii_lowercase(), params.iter().map(|p| p.name.clone()).collect());
            }
            StmtKind::Const { name, .. } | StmtKind::Enum { name, .. } => {
                consts.insert(name.clone());
            }
            _ => {}
        }
    }
    let mut out: Vec<Hit> = Vec::new();
    for s in &parsed.program.body {
        let StmtKind::Routine { prefix, name, params, body, .. } = &s.kind else { continue };
        if !prefix.iter().any(|p| p == "safe") {
            continue;
        }
        let mut records: BTreeMap<String, String> = BTreeMap::new();
        if let Some(cat) = ctx.catalog {
            for p in params {
                if let Some(t) = &p.ty {
                    let k = t.to_ascii_lowercase();
                    if cat.detail.contains_key(&k) {
                        records.insert(p.name.clone(), k);
                    }
                }
            }
        }
        let mut c = Checker {
            ctx,
            function: name.to_ascii_lowercase(),
            owned: owned_names(params, body),
            consts: consts.clone(),
            same_safe: &same_safe,
            routine_params: &routine_params,
            records,
            hits: Vec::new(),
        };
        c.stmts(body);
        out.extend(c.hits);
    }
    out
}

/// The safe functions of a module that are not safe, for a program that `use`s it: (function, where, what is wrong, the old rules refused it too).
/// The catalog is not known here: a ref followed is the module's own deployment's to refuse.
pub fn module_hits(parsed: &Parsed, project: &Project, dir: Option<&Path>) -> Vec<(String, Span, String, bool)> {
    let (module_safe, uses_consts) = scan_uses(&parsed.program.body, project, dir);
    let ctx = Ctx { catalog: None, module_safe: &module_safe, consts: &uses_consts };
    check_routines(parsed, &ctx).into_iter().map(|h| (h.function, h.span, h.message, h.old)).collect()
}

/// The context of the file being checked: the modules it uses, the constants it can read.
fn file_ctx(parsed: &Parsed, a: &Analysis, opts: &Options, dir: Option<&Path>) -> (BTreeSet<String>, BTreeSet<String>) {
    let (module_safe, mut consts) = scan_uses(&parsed.program.body, &opts.project, dir);
    consts.extend(a.consts.iter().cloned());
    consts.extend(a.defines.iter().cloned());
    consts.extend(a.equates.keys().cloned());
    (module_safe, consts)
}

/// The text B0282 adds to a hit: the old checker let it through.
fn legacy_text(message: &str) -> String {
    format!(
        "{} - the checker of the deployment this program was made in accepted it, so it still runs exactly as before; a new deployment, `wmv basic check` and a promotion refuse it as B0274 (make the function safe and deploy it again)",
        message
    )
}

/// Without the catalog the checker cannot tell a ref from a field (S5, C2): a path of two members or more on a record parameter is not
/// refused, it is noted - the run stops a followed ref (`sys.safe.violation`).  One note for each function: (the function, the path's place).
fn unchecked_paths(parsed: &Parsed) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    for s in &parsed.program.body {
        let StmtKind::Routine { prefix, name, params, body, .. } = &s.kind else { continue };
        if !prefix.iter().any(|p| p == "safe") {
            continue;
        }
        let typed: BTreeSet<&str> = params
            .iter()
            .filter(|p| p.ty.as_deref().is_some_and(|t| tables::split_local_type(t).is_some_and(|(b, _)| !tables::LOCAL_TYPES.contains(&b))))
            .map(|p| p.name.as_str())
            .collect();
        if typed.is_empty() {
            continue;
        }
        let mut found: Option<Span> = None;
        basic_syntax::walk::walk_all_exprs(body, &mut |_, e| {
            if found.is_some() {
                return;
            }
            if let Expr::Dot(_, _, None, sp) = e {
                let mut members = 0;
                let mut cur = e;
                while let Expr::Dot(b, _, None, _) = cur {
                    members += 1;
                    cur = b;
                }
                if members >= 2 && matches!(cur, Expr::Name(r, _) if typed.contains(r.as_str())) {
                    found = Some(*sp);
                }
            }
        });
        if let Some(sp) = found {
            out.push((name.to_ascii_lowercase(), sp));
        }
    }
    out
}

/// The diagnostics of the safe functions of a file (B0274, or B0282 under `legacy_safe` where only the new rules refuse), and of the
/// functions of the modules it `use`s that it calls.
pub fn diagnostics(file: &str, parsed: &Parsed, a: &Analysis, opts: &Options, dir: Option<&Path>) -> Vec<Diagnostic> {
    let (module_safe, consts) = file_ctx(parsed, a, opts, dir);
    let ctx = Ctx { catalog: opts.catalog.as_ref(), module_safe: &module_safe, consts: &consts };
    let hits = check_routines(parsed, &ctx);
    let mut out: Vec<Diagnostic> = Vec::new();
    // a function that has one hit of the old deny list is refused whole: the old checker refused it, so it is an error as it always was
    let old_fns: BTreeSet<String> = hits.iter().filter(|h| h.old).map(|h| h.function.clone()).collect();
    for h in &hits {
        if opts.legacy_safe && !old_fns.contains(&h.function) {
            out.push(mk(file, h.span, "B0282", Severity::Warning, legacy_text(&h.message)));
        } else {
            out.push(mk(file, h.span, "B0274", Severity::Error, h.message.clone()));
        }
    }
    if opts.catalog.is_none() {
        for (f, sp) in unchecked_paths(parsed) {
            out.push(mk(
                file,
                sp,
                crate::computed::CODE,
                Severity::Info,
                format!("checked when the function runs: without the catalog (`--catalog`) the safe function {} may be following a ref here, and a ref followed stops the run with sys.safe.violation", f),
            ));
        }
    }
    // ... and a program that calls such a function of a module it `use`s is told so where it calls it (names row 212)
    if !a.unsafe_uses.is_empty() {
        let mut module_old: BTreeMap<(String, String), bool> = BTreeMap::new();
        for (m, f, _, old) in &a.unsafe_uses {
            let e = module_old.entry((m.clone(), f.clone())).or_insert(false);
            *e = *e || *old;
        }
        basic_syntax::walk::walk_all_exprs(&parsed.program.body, &mut |_, e| {
            basic_syntax::walk::walk_expr(e, &mut |x| {
                if let Expr::Call(n, _, sp) = x {
                    let l = n.to_ascii_lowercase();
                    for (module, f, msg, _) in &a.unsafe_uses {
                        if *f == l {
                            let old = module_old.get(&(module.clone(), f.clone())).copied().unwrap_or(false);
                            let text = format!("`{}` is a `safe` function of the module {} and is not safe: {}", n, module, msg);
                            if opts.legacy_safe && !old {
                                out.push(mk(file, *sp, "B0282", Severity::Warning, legacy_text(&text)));
                            } else {
                                out.push(mk(file, *sp, "B0274", Severity::Error, text));
                            }
                        }
                    }
                }
            });
        });
    }
    out
}

/// Under `legacy_safe`: the safe functions of this file, and of the modules it uses, that only the new rules refuse - they compile with
/// `Routine.safe` false, so the run-time backstop never stops them (S10).
pub fn legacy_names(parsed: &Parsed, a: &Analysis, opts: &Options, dir: Option<&Path>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if !opts.legacy_safe {
        return out;
    }
    let (module_safe, consts) = file_ctx(parsed, a, opts, dir);
    let ctx = Ctx { catalog: opts.catalog.as_ref(), module_safe: &module_safe, consts: &consts };
    let hits = check_routines(parsed, &ctx);
    let old_fns: BTreeSet<String> = hits.iter().filter(|h| h.old).map(|h| h.function.clone()).collect();
    for h in &hits {
        if !old_fns.contains(&h.function) {
            out.insert(h.function.clone());
        }
    }
    let mut module_old: BTreeMap<String, bool> = BTreeMap::new();
    for (_, f, _, old) in &a.unsafe_uses {
        let e = module_old.entry(f.clone()).or_insert(false);
        *e = *e || *old;
    }
    for (f, old) in module_old {
        if !old {
            out.insert(f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_is_on_exactly_one_of_pure_clock_refused() {
        let mut seen = BTreeSet::new();
        for f in tables::FUNCTIONS {
            let n = norm(f);
            if !seen.insert(n.clone()) {
                continue;
            }
            let places = [on(PURE, f), on(CLOCK, f), on(REFUSED, f)].iter().filter(|x| **x).count();
            assert_eq!(places, 1, "{} is on {} of pure / clock / refused", f, places);
        }
        // a name on one list is not on another
        for p in PURE {
            assert!(!on(CLOCK, p) && !on(REFUSED, p), "{}", p);
        }
        for c in CLOCK {
            assert!(!on(REFUSED, c), "{}", c);
        }
    }

    #[test]
    fn the_old_lists_are_gone_into_the_one_list() {
        for n in ["has", "rnd", "env", "is_empty", "is_invalid", "is_null", "today", "now", "date", "time", "timedate", "mvdate", "mvtime"] {
            assert!(!is_pure(n), "{} must not be pure", n);
        }
        for n in ["round", "format", "parse", "original", "sum", "keys", "count", "add_days", "starts_with"] {
            assert!(is_pure(n), "{} must be pure", n);
        }
        assert!(formula_callable("today") && formula_callable("has") && formula_callable("round"));
    }
}
