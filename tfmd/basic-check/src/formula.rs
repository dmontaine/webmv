// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Formulas (names stage 6, rows 195-213): a computed field written in the BASIC formula language.
//!
//! A formula is a body of the language - assignments to names of its own, `if`, `begin case`, `for each`, `return` - in which the
//! fields of the record are written bare (`amount`, `customer.vat_rate`, `lines.cost`).  [`translate`] reads the text, refuses
//! whatever is not safe (a formula has no side effects: it reads nothing but the record it is the field of and the records its
//! refs lead to) and writes the source of the BASIC function that computes it: each field it reads becomes a parameter, which
//! the evaluator gives the value of that field for one record.  The same translation serves the catalog (`catalog computed`),
//! the project's `formulas/FILE.bas` (`wmv basic check`, `project check`) and the evaluator.

use crate::checks::mk;
use crate::diag::Diagnostic;
use crate::{Catalog, FieldDetail, FileDetail, Options};
use basic_syntax::codes::Severity;
use basic_syntax::{Span, StmtKind};
use std::collections::BTreeSet;

/// The most refs one path in a formula may follow (`wmv limits`: `formula_ref_hops`).
pub const REF_HOPS: usize = limits::FORMULA_REF_HOPS;

/// Functions that read the clock: a formula that calls one is `volatile` (never `stored`).
const CLOCK: &[&str] = &["today", "now", "date", "time", "timedate", "mvdate", "mvtime"];

/// Words that begin a statement a formula may have.
const STATEMENTS: &[&str] = &["if", "else", "end", "begin", "case", "for", "next", "return", "let"];

/// Words of the language that are never a field.
const WORDS: &[&str] = &[
    "if", "then", "else", "and", "or", "not", "eq", "ne", "lt", "gt", "le", "ge", "case", "begin", "end", "for", "each", "next", "to", "step", "in", "where", "return", "true", "false", "is",
    "empty", "invalid", "missing", "like", "by", "desc", "asc", "as", "null", "of", "bound", "let", "use", "formula", "safe", "function", "matches", "while", "until", "loop", "repeat", "mod",
    "descending", "ascending", "natural", "do", "from", "with", "when", "any", "every", "no",
];

/// The quantifier words that stand before one comparison (`any lines.qty > 5`, row 131).
fn is_quant(t: &Tk) -> bool {
    t.k == K::Word && matches!(t.lo.as_str(), "any" | "every" | "no")
}

fn norm(s: &str) -> String {
    s.to_ascii_lowercase().replace('_', ".")
}

/// What a formula may call of the built-ins: THE one list of `safefn`, the clock functions and `has` (a formula is not a safe function).
fn is_pure(name: &str) -> bool {
    crate::safefn::formula_callable(name)
}

/// A problem found in a formula: where (line 1 is the formula's first line) and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub code: &'static str,
    pub message: String,
}

/// What a name read by the formula is, for the evaluator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PKind {
    /// The record's id.
    Id,
    /// A field of the record (the catalog's spelling); in a row formula, a member of the row.
    Field(String),
    /// A group: its rows, each a collection of the members' values.
    Group(String),
    /// A path of refs followed: the ref fields, then the last field of the file reached (catalog spelling).
    Path(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Par {
    pub name: String,
    pub kind: PKind,
}

/// The BASIC function a formula is.
#[derive(Debug, Clone)]
pub struct Translated {
    pub source: String,
    pub params: Vec<Par>,
    /// The `safe` functions of other programs it calls (lower case, argument count).
    pub externals: Vec<(String, usize)>,
    /// It reads the clock.
    pub volatile: bool,
    /// Lines the source holds before the formula's first line.
    pub header_lines: u32,
    /// The most refs one path follows.
    pub hops: usize,
}

/// What a formula is read against.
pub struct Env<'a> {
    pub cat: &'a Catalog,
    /// The file (lower case).
    pub file: &'a str,
    /// For a row formula, the group (catalog spelling) whose rows it computes.
    pub row_group: Option<&'a str>,
    /// The `safe` functions the formula may call: (lower-case name, the module that holds it).
    pub safe: &'a [(String, String)],
    /// The name of the formula, for messages.
    pub name: &'a str,
    /// The declared type (`number(2)`), for the type check; empty for none.
    pub ty: &'a str,
    /// The name of the file's id (`id` or the file's own word).
    pub id_name: &'a str,
    /// A formula that was saved (and so was checked when it was saved) is read again with the functions it calls taken as the safe
    /// ones it was given: the evaluator holds each call to the deployment's `safe` functions when it runs.
    pub trust_calls: bool,
}

// ---------------------------------------------------------------- reading the text

#[derive(Clone, Debug, PartialEq)]
enum K {
    Word,
    Num,
    Str,
    Op,
}

#[derive(Clone, Debug)]
struct Tk {
    k: K,
    text: String,
    lo: String,
    start: usize,
    end: usize,
    line: u32,
    col: u32,
}

fn is_ws(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\r'
}

fn scan(text: &str, problems: &mut Vec<Problem>) -> Vec<Vec<Tk>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let mut lines: Vec<Vec<Tk>> = Vec::new();
    let mut cur: Vec<Tk> = Vec::new();
    let mut line = 1u32;
    let mut col0 = 0usize; // index into chars of the line's first char
    let mut i = 0;
    let byte = |k: usize| if k < n { chars[k].0 } else { text.len() };
    let flush = |cur: &mut Vec<Tk>, lines: &mut Vec<Vec<Tk>>| {
        if !cur.is_empty() {
            // a trailing comma or tilde continues the logical line
            let last = cur.last().map(|t| t.text.clone()).unwrap_or_default();
            if last == "," || last == "~" {
                return;
            }
            lines.push(std::mem::take(cur));
        }
    };
    while i < n {
        let (b, c) = chars[i];
        if c == '\n' {
            flush(&mut cur, &mut lines);
            line += 1;
            col0 = i + 1;
            i += 1;
            continue;
        }
        if is_ws(c) {
            i += 1;
            continue;
        }
        let col = (i - col0 + 1) as u32;
        if c == '/' && i + 1 < n && chars[i + 1].1 == '/' {
            while i < n && chars[i].1 != '\n' {
                i += 1;
            }
            continue;
        }
        let push = |k: K, s: usize, e: usize, cur: &mut Vec<Tk>| {
            let t = text[byte(s)..byte(e)].to_string();
            cur.push(Tk { k, lo: t.to_lowercase(), text: t, start: byte(s), end: byte(e), line, col });
        };
        if c.is_alphabetic() || c == '_' || (c == '@' && i + 1 < n && chars[i + 1].1.is_alphabetic()) {
            let s = i;
            i += 1;
            while i < n && (chars[i].1.is_alphanumeric() || matches!(chars[i].1, '_' | '$' | '%')) {
                i += 1;
            }
            push(K::Word, s, i, &mut cur);
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < n && chars[i + 1].1.is_ascii_digit() && !(i > 0 && chars[i - 1].1 == '.')) {
            let s = i;
            while i < n && chars[i].1.is_ascii_digit() {
                i += 1;
            }
            if i + 1 < n && chars[i].1 == '.' && chars[i + 1].1.is_ascii_digit() {
                i += 1;
                while i < n && chars[i].1.is_ascii_digit() {
                    i += 1;
                }
            }
            push(K::Num, s, i, &mut cur);
            continue;
        }
        if c == '\'' || c == '"' || (c == '$' && i + 1 < n && matches!(chars[i + 1].1, '\'' | '"')) {
            let s = i;
            if c == '$' {
                problems.push(Problem {
                    line,
                    col,
                    start: b,
                    end: byte(i + 2),
                    code: "B0270",
                    message: "an interpolated string is not allowed in a formula yet: join the pieces with `:` (`'#' : id`)".into(),
                });
                i += 1;
            }
            let q = chars[i].1;
            i += 1;
            let mut closed = false;
            while i < n && chars[i].1 != '\n' {
                if chars[i].1 == q {
                    if i + 1 < n && chars[i + 1].1 == q {
                        i += 2;
                        continue;
                    }
                    closed = true;
                    i += 1;
                    break;
                }
                i += 1;
            }
            if !closed {
                problems.push(Problem { line, col, start: b, end: byte(i), code: "B0273", message: "a text is never closed".into() });
            }
            push(K::Str, s, i, &mut cur);
            continue;
        }
        // operators
        let two: String = chars[i..(i + 2).min(n)].iter().map(|x| x.1).collect();
        let len = if matches!(two.as_str(), ".." | "<=" | ">=" | "<>" | "><" | "+=" | "-=" | "*=" | "/=" | "**" | "->" | ":=" | "=<" | "=>") { 2 } else { 1 };
        let s = i;
        i += len;
        push(K::Op, s, i, &mut cur);
    }
    flush(&mut cur, &mut lines);
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn is_assign_op(t: &str) -> bool {
    matches!(t, "=" | "+=" | "-=" | "*=" | "/=" | ":=")
}

fn problem(t: &Tk, code: &'static str, message: impl Into<String>) -> Problem {
    Problem { line: t.line, col: t.col, start: t.start, end: t.end, code, message: message.into() }
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn nearest<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let limit = if lower.len() <= 3 { 1 } else { 2 };
    names.map(|n| (distance(&lower, &n.to_ascii_lowercase()), n)).filter(|(d, _)| *d <= limit).min_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(y.1))).map(|(_, n)| n.to_string())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ty {
    Num,
    Text,
    Date,
    Time,
    Bool,
}

fn class_of(ty: &str) -> Option<Ty> {
    let t = ty.to_ascii_lowercase();
    if t.starts_with("number") || t.starts_with("integer") || t == "auto" {
        Some(Ty::Num)
    } else if t == "text" {
        Some(Ty::Text)
    } else if t == "date" || t == "datetime" {
        Some(Ty::Date)
    } else if t == "time" {
        Some(Ty::Time)
    } else if t == "boolean" {
        Some(Ty::Bool)
    } else {
        None
    }
}

fn ty_word(t: Ty) -> &'static str {
    match t {
        Ty::Num => "number",
        Ty::Text => "text",
        Ty::Date => "date",
        Ty::Time => "time",
        Ty::Bool => "boolean",
    }
}

// ---------------------------------------------------------------- the translation

struct Tr<'a> {
    env: &'a Env<'a>,
    det: Option<&'a FileDetail>,
    locals: BTreeSet<String>,
    problems: Vec<Problem>,
    repl: Vec<(usize, usize, String)>,
    params: Vec<Par>,
    externals: Vec<(String, usize)>,
    volatile: bool,
    hops: usize,
    /// The tokens before this index of the line are inside a call that was refused: they are not read.
    skip_to: usize,
    /// Token ranges of the line that belong to a refused statement.
    skip_ranges: Vec<(usize, usize)>,
    /// `first(...)` / `last(...)` found (written at the end).
    wraps: Vec<Wrap>,
}

/// One `first(X)` or `last(X)`, with the member read after it, by byte positions of the text.
struct Wrap {
    start: usize,
    arg_start: usize,
    arg_end: usize,
    end: usize,
    member: Option<String>,
    last: bool,
}

fn type_class(f: &FieldDetail) -> Option<Ty> {
    class_of(&f.ty)
}

impl<'a> Tr<'a> {
    fn param(&mut self, kind: PKind) -> String {
        if let Some(p) = self.params.iter().find(|p| p.kind == kind) {
            return p.name.clone();
        }
        let base = match &kind {
            PKind::Id => "cf_id".to_string(),
            // a list or a group holds a list: `cfl_` (the checker reads `cfl_lines[1]` as a position, not the removed substring)
            PKind::Group(n) => format!("cfl_{}", n.to_ascii_lowercase()),
            PKind::Field(n) if self.lookup(n).is_some_and(|f| f.list && f.group.is_none()) => format!("cfl_{}", n.to_ascii_lowercase()),
            PKind::Field(n) => format!("cf_{}", n.to_ascii_lowercase()),
            PKind::Path(p) => format!("cf_{}", p.iter().map(|x| x.to_ascii_lowercase()).collect::<Vec<_>>().join("_")),
        };
        let mut name = base.clone();
        let mut k = 2;
        while self.params.iter().any(|p| p.name == name) {
            name = format!("{}_{}", base, k);
            k += 1;
        }
        self.params.push(Par { name: name.clone(), kind });
        name
    }

    fn field_names(&self, file: &str) -> Vec<String> {
        self.env.cat.detail.get(&file.to_ascii_lowercase()).map(|d| d.fields.values().map(|f| f.name.clone()).chain(d.groups.values().map(|g| g.0.clone())).collect()).unwrap_or_default()
    }

    fn lookup(&self, name: &str) -> Option<&'a FieldDetail> {
        self.det.and_then(|d| d.fields.get(&name.to_ascii_lowercase()))
    }

    fn group_of(&self, name: &str) -> Option<&'a (String, Vec<String>)> {
        self.det.and_then(|d| d.groups.get(&name.to_ascii_lowercase()))
    }

    fn unknown(&mut self, t: &Tk, file: &str, what: &str) {
        let names = self.field_names(file);
        let hint = nearest(&t.text, names.iter().map(String::as_str)).map(|n| format!(" (did you mean `{}`?)", n)).unwrap_or_default();
        self.problems.push(problem(t, "B0271", format!("{} `{}` is not a field of {}{}", what, t.text, file, hint)));
    }

    /// The tokens of one logical line.
    fn line(&mut self, toks: &[Tk]) {
        // statement starts: the first token, and the token after `then` and `else`
        let mut starts = vec![0usize];
        for (i, t) in toks.iter().enumerate() {
            if t.k == K::Word && (t.lo == "then" || t.lo == "else") && i + 1 < toks.len() {
                starts.push(i + 1);
            }
        }
        self.skip_ranges.clear();
        for (k, &s) in starts.iter().enumerate() {
            let before = self.problems.len();
            self.statement(toks, s);
            // a statement that was refused is refused whole: what follows its first word is not read as fields
            let assign = toks.get(s + 1).is_some_and(|n| n.k == K::Op && is_assign_op(&n.text));
            if self.problems.len() > before && !assign {
                self.skip_ranges.push((s + 1, starts.get(k + 1).copied().unwrap_or(toks.len())));
            }
        }
        let mut i = 0;
        self.skip_to = 0;
        while i < toks.len() {
            i = self.token(toks, i, &starts);
        }
    }

    fn statement(&mut self, toks: &[Tk], s: usize) {
        let t = &toks[s];
        if t.k != K::Word {
            self.problems.push(problem(t, "B0270", "this is not a statement a formula may have: a formula is safe, it may not have side effects"));
            return;
        }
        let assign = toks.get(s + 1).is_some_and(|n| n.k == K::Op && is_assign_op(&n.text));
        if assign {
            if self.lookup(&t.lo).is_some() {
                self.problems.push(problem(
                    t,
                    "B0270",
                    format!(
                        "a formula may not assign to a field: `{}` is a field of {} (a side effect, and not allowed in {}); give the result a name of its own",
                        t.text, self.env.file, if self.env.name.is_empty() { "a formula".to_string() } else { format!("formula {}", self.env.name) }
                    ),
                ));
            } else if self.group_of(&t.lo).is_some() || t.lo == self.env.id_name.to_ascii_lowercase() || t.lo == "id" {
                self.problems.push(problem(t, "B0270", format!("a formula may not assign to `{}`: it is a field of {} (a side effect, not allowed)", t.text, self.env.file)));
            }
            return;
        }
        if STATEMENTS.contains(&t.lo.as_str()) {
            if t.lo == "begin" {
                let n = toks.get(s + 1).map(|x| x.lo.as_str()).unwrap_or("");
                if n != "case" {
                    self.problems.push(problem(t, "B0270", format!("`begin {}` is not allowed in a formula: a formula is safe, it may not have side effects (it has no transaction)", n)));
                }
            }
            return;
        }
        // an indexed or member assignment (`x[2] = 1`, `x.y = 1`) of a name of its own
        if toks.get(s + 1).is_some_and(|n| n.k == K::Op && matches!(n.text.as_str(), "[" | ".")) && toks[s..].iter().any(|x| x.k == K::Op && is_assign_op(&x.text)) {
            return;
        }
        let msg = match t.lo.as_str() {
            "loop" => "an open-ended `loop` is not allowed in a formula: it may not end (use `for each` over the record's lists, or `loop` with `bound`)".to_string(),
            "read" | "readv" | "readu" | "write" | "writev" | "delete" | "clear" | "clearfile" | "transaction" | "execute" | "os_execute" | "call" | "print" | "display" | "input" | "stop" | "abort" | "sleep"
            | "chain" | "perform" | "rollback" | "send" | "sendmail" => {
                format!("`{}` is not allowed in a formula: a formula is safe, it may not have side effects (it cannot read other records, write, print, ask a person a question or stop)", t.text)
            }
            _ => format!("`{}` is not allowed in a formula: a formula is safe, it may not have side effects, and only assignments to its own names, `if`, `begin case`, `for each` and `return` are statements it has", t.text),
        };
        self.problems.push(problem(t, "B0270", msg));
    }

    /// One token (and what follows it that belongs to it); the index to go on from.
    fn token(&mut self, toks: &[Tk], i: usize, starts: &[usize]) -> usize {
        if i < self.skip_to || self.skip_ranges.iter().any(|(a, b)| i >= *a && i < *b) {
            return i + 1;
        }
        let t = &toks[i];
        if t.k != K::Word {
            return i + 1;
        }
        let prev_op = i > 0 && toks[i - 1].k == K::Op && matches!(toks[i - 1].text.as_str(), "." | ".." | "->");
        let next_paren = toks.get(i + 1).is_some_and(|n| n.k == K::Op && n.text == "(");
        if prev_op {
            // a member function after `..` is a function of the value: it must be a safe one
            if toks[i - 1].text == ".." && next_paren {
                self.function(toks, i, true);
            }
            return i + 1;
        }
        if next_paren {
            if matches!(t.lo.as_str(), "first" | "last") && self.lookup(&t.lo).is_none() {
                self.first_of(toks, i);
            }
            self.function(toks, i, false);
            return i + 1;
        }
        if t.text.starts_with('@') {
            if t.lo == "@ans" {
                self.problems.push(problem(t, "B0270", "`@ans` is not allowed in a formula: the answer is given by `return`"));
            } else if t.lo == "@id" {
                let p = self.param(PKind::Id);
                self.repl.push((t.start, t.end, p));
            } else {
                self.problems.push(problem(t, "B0270", format!("`{}` is not allowed in a formula: a formula may not reach outside the record", t.text)));
            }
            return i + 1;
        }
        if WORDS.contains(&t.lo.as_str()) && self.lookup(&t.lo).is_none() && self.group_of(&t.lo).is_none() {
            return i + 1;
        }
        // computed names: a catalog, a form or a session reached by name
        if matches!(t.lo.as_str(), "catalog" | "session" | "term" | "form") && self.lookup(&t.lo).is_none() {
            self.problems.push(problem(t, "B0270", format!("`{}` may not be used in a formula: computed names (`catalog{{...}}`, `form{{...}}`) are not allowed, a formula reads the fields it names", t.text)));
            return i + 1;
        }
        if self.locals.contains(&t.lo) {
            if toks.get(i + 1).is_some_and(|n| n.k == K::Word && n.lo == "in") && (self.lookup(&t.lo).is_some() || self.group_of(&t.lo).is_some()) {
                let nm = if self.env.name.is_empty() { "a formula".to_string() } else { format!("formula {}", self.env.name) };
                self.problems.push(problem(t, "B0270", format!("`{}` is a field of {}: {} may not use its name for a name of its own (it would hide the field)", t.text, self.env.file, nm)));
            }
            return i + 1;
        }
        if t.lo == "id" || t.lo == self.env.id_name.to_ascii_lowercase() {
            let p = self.param(PKind::Id);
            self.repl.push((t.start, t.end, p));
            return i + 1;
        }
        if let Some(f) = self.lookup(&t.lo) {
            return self.field(toks, i, f);
        }
        if let Some(g) = self.group_of(&t.lo) {
            return self.group(toks, i, g);
        }
        // a record name before a field (`order.amount`): the field is bare
        if toks.get(i + 1).is_some_and(|n| n.k == K::Op && n.text == ".") {
            if let Some(n) = toks.get(i + 2).filter(|n| n.k == K::Word) {
                if self.lookup(&n.lo).is_some() || self.group_of(&n.lo).is_some() {
                    let nm = self.lookup(&n.lo).map(|f| f.name.clone()).or_else(|| self.group_of(&n.lo).map(|g| g.0.clone())).unwrap_or_default();
                    self.problems.push(problem(t, "B0271", format!("`{}.{}`: the fields of a formula's own record are written bare - did you mean `{}`?", t.text, n.text, nm)));
                    return i + 3;
                }
            }
        }
        // a word that opens a statement and is none of the language's was refused by `statement`, once
        if starts.contains(&i) {
            return i + 1;
        }
        // (a file the catalog does not describe: its names are not looked up)
        if self.det.is_some() {
            let file = self.env.file.to_string();
            self.unknown(t, &file, "unknown field:");
        } else {
            let p = self.param(PKind::Field(t.text.clone()));
            self.repl.push((t.start, t.end, p));
        }
        i + 1
    }

    /// `first(lines).product`: BASIC has no `first`; the first row of a group, or the first value of a list, is the element `[1]` of it.
    /// `first(X)` is written as `X[1]`.
    fn first_of(&mut self, toks: &[Tk], i: usize) {
        let mut depth = 0;
        let mut j = i + 1;
        while j < toks.len() {
            if toks[j].k == K::Op && toks[j].text == "(" {
                depth += 1;
            } else if toks[j].k == K::Op && toks[j].text == ")" {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if depth == 1 && toks[j].k == K::Op && toks[j].text == "," {
                return;
            }
            j += 1;
        }
        if j >= toks.len() || j == i + 2 {
            return;
        }
        // `first(G).member` reads the member of that row; its text is made at the end (`finish_wraps`), when the names inside are replaced
        let member = match (toks.get(j + 1), toks.get(j + 2)) {
            (Some(d), Some(m)) if d.k == K::Op && d.text == "." && m.k == K::Word => Some((m.text.clone(), m.end)),
            _ => None,
        };
        let end = member.as_ref().map(|m| m.1).unwrap_or(toks[j].end);
        self.wraps.push(Wrap { start: toks[i].start, arg_start: toks[i + 1].end, arg_end: toks[j].start, end, member: member.map(|m| m.0), last: toks[i].lo == "last" });
    }

    fn function(&mut self, toks: &[Tk], i: usize, member: bool) {
        let t = &toks[i];
        let lo = t.lo.as_str();
        if matches!(lo, "any" | "every" | "no") {
            // any(x in rows where ...) is the form of a program; a formula's is any(condition for x in rows)
            let mut depth = 0;
            let mut j = i + 1;
            while j < toks.len() {
                if toks[j].k == K::Op && toks[j].text == "(" {
                    depth += 1;
                } else if toks[j].k == K::Op && toks[j].text == ")" {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if depth == 1 && toks[j].k == K::Word && toks[j].lo == "where" {
                    self.problems.push(problem(&toks[j], "B0270", format!("`{}(x in rows where ...)` is not the form a formula has: write `{}(condition for x in rows)` (it names `for`)", t.text, t.text)));
                    break;
                }
                j += 1;
            }
        }
        if CLOCK.contains(&lo) {
            self.volatile = true;
        }
        if is_pure(lo) {
            return;
        }
        let builtin = basic_syntax::tables::FUNCTIONS.iter().any(|f| norm(f) == norm(lo)) || matches!(lo, "read" | "rnd" | "env" | "execute" | "os_execute");
        if self.env.safe.iter().any(|(s, _)| s.as_str() == lo) || (self.env.trust_calls && !builtin) {
            if member {
                return;
            }
            // count the arguments
            let mut depth = 0;
            let mut n = 0;
            let mut j = i + 1;
            let mut any = false;
            while j < toks.len() {
                let x = &toks[j];
                if x.k == K::Op && x.text == "(" {
                    depth += 1;
                } else if x.k == K::Op && x.text == ")" {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if depth == 1 {
                    if x.k == K::Op && x.text == "," {
                        n += 1;
                    } else {
                        any = true;
                    }
                }
                j += 1;
            }
            let count = if any { n + 1 } else { 0 };
            if !self.externals.iter().any(|(e, _)| e == lo) {
                self.externals.push((lo.to_string(), count));
            }
            return;
        }
        let known = basic_syntax::tables::FUNCTIONS.iter().any(|f| norm(f) == norm(lo)) || matches!(lo, "read" | "rnd" | "env" | "execute" | "os_execute");
        // what is refused is refused whole: its arguments (`read(orders, 'O1')`) are not read as fields
        let mut depth = 0;
        let mut j = i + 1;
        while j < toks.len() {
            if toks[j].k == K::Op && toks[j].text == "(" {
                depth += 1;
            } else if toks[j].k == K::Op && toks[j].text == ")" {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            j += 1;
        }
        self.skip_to = j + 1;
        if known {
            self.problems.push(problem(t, "B0270", format!("`{}` is not allowed in a formula: it is not safe (it may reach other records, the system or chance); a formula may call only safe functions", t.text)));
        } else {
            self.problems.push(problem(
                t,
                "B0270",
                format!("`{}` is not a safe function: a formula may call only the built-in functions that touch nothing and the `safe function`s of a module it `use`s", t.text),
            ));
        }
    }

    fn adjacent(&mut self, toks: &[Tk], a: usize, b: usize, what: &str) {
        let prev = if a > 0 { Some(&toks[a - 1]) } else { None };
        // `any lines.qty > 5`: the quantifier makes the comparison on the values the one reading of them
        if prev.is_some_and(is_quant) {
            return;
        }
        let next = toks.get(b + 1);
        let is_assign = |t: &Tk, idx: usize| idx == 1 && t.k == K::Op && is_assign_op(&t.text);
        let arith = |t: &Tk| t.k == K::Op && matches!(t.text.as_str(), "+" | "-" | "*" | "/" | "^" | ":" | "**");
        let cmp = |t: &Tk| (t.k == K::Op && matches!(t.text.as_str(), "<" | ">" | "=" | "<>" | "><" | "<=" | ">=" | "=<" | "=>")) || (t.k == K::Word && matches!(t.lo.as_str(), "eq" | "ne" | "lt" | "gt" | "le" | "ge"));
        let mut cmp_hit = None;
        let mut arith_hit = None;
        if let Some(p) = prev {
            if arith(p) {
                arith_hit = Some(p);
            } else if cmp(p) && !is_assign(p, a) {
                cmp_hit = Some(p);
            }
        }
        if let Some(n) = next {
            if arith(n) {
                arith_hit = Some(n);
            } else if cmp(n) {
                cmp_hit = Some(n);
            }
        }
        if let Some(op) = arith_hit {
            self.problems.push(problem(
                op,
                "B0270",
                format!("{} holds several values, and an operator works on one: use `sum`, `first` or a row formula - `sum(lines.qty)`, `first(...)`, or compute per row with `formula GROUP.NAME` (it names sum, first and row)", what),
            ));
        } else if let Some(op) = cmp_hit {
            self.problems.push(problem(
                op,
                "B0270",
                format!("{} holds several values, and a comparison works on one: use `any(condition for x in ...)`, `every(...)` or `no(...)` (it names any, every and no)", what),
            ));
        }
    }

    /// A formula that is being defined may not read a field that is sensitive or encrypted (names decision 10): it would copy protected
    /// data into a field that is read without that field's audit or key.  (A formula that was saved is only translated: the run says,
    /// with an Invalid value, if what it follows became protected since.)
    fn protect(&mut self, t: &Tk, f: &FieldDetail, file: &str, file_sensitive: bool) -> bool {
        if self.env.trust_calls {
            return false;
        }
        let why = match (&f.protected, file_sensitive) {
            (Some(w), _) => format!("the field `{}` of {} is {}", f.name, file, w),
            (None, true) => format!("the file {} is sensitive, so its field `{}`", file, f.name),
            _ => return false,
        };
        self.problems.push(problem(t, "B0270", format!("{}: a formula may not read it - it is not allowed to copy protected data into a field that is read without its audit or its key", why)));
        true
    }

    fn field(&mut self, toks: &[Tk], i: usize, f: &'a FieldDetail) -> usize {
        let t = &toks[i];
        if self.protect(t, f, self.env.file, false) {
            return i + 1;
        }
        let dot_next = toks.get(i + 1).is_some_and(|n| n.k == K::Op && n.text == ".");
        if let Some(target) = &f.refto {
            if dot_next && toks.get(i + 2).is_some_and(|n| n.k == K::Word) {
                // follow the refs
                let mut path = vec![f.name.clone()];
                let mut file = target.clone();
                let mut j = i + 2;
                let mut hops = 1;
                loop {
                    let w = &toks[j];
                    let Some(det) = self.env.cat.detail.get(&file.to_ascii_lowercase()) else {
                        self.problems.push(problem(w, "B0271", format!("`{}` is not in the catalog: the file {} is not described", w.text, file)));
                        return j + 1;
                    };
                    let Some(g) = det.fields.get(&w.lo) else {
                        self.unknown(w, &file.clone(), "unknown field:");
                        return j + 1;
                    };
                    if self.protect(w, g, &file, det.sensitive) {
                        return j + 1;
                    }
                    path.push(g.name.clone());
                    if let (Some(next_file), true, true) = (g.refto.clone(), toks.get(j + 1).is_some_and(|n| n.k == K::Op && n.text == "."), toks.get(j + 2).is_some_and(|n| n.k == K::Word)) {
                        hops += 1;
                        if hops > REF_HOPS {
                            self.problems.push(problem(w, "B0270", format!("a path follows at most {} refs (`formula_ref_hops`): this one follows more", REF_HOPS)));
                            return j + 3;
                        }
                        file = next_file;
                        j += 2;
                        continue;
                    }
                    if g.list || g.group.is_some() {
                        self.problems.push(problem(w, "B0270", format!("`{}` holds several values in {}: a formula follows a ref to a single value", g.name, file)));
                    }
                    break;
                }
                self.hops = self.hops.max(path.len() - 1);
                let p = self.param(PKind::Path(path));
                self.repl.push((t.start, toks[j].end, p));
                return j + 1;
            }
            let p = self.param(PKind::Field(f.name.clone()));
            self.repl.push((t.start, t.end, p));
            return i + 1;
        }
        if let Some(g) = &f.group {
            if self.env.row_group.is_some_and(|rg| rg.eq_ignore_ascii_case(g)) {
                let p = self.param(PKind::Field(f.name.clone()));
                self.repl.push((t.start, t.end, p));
                return i + 1;
            }
            self.problems.push(problem(t, "B0270", format!("`{}` is a member of the group {}: write `{}.{}` for the column of all rows, or compute it per row with `formula {}.NAME`", f.name, g, g, f.name, g)));
            return i + 1;
        }
        if f.list {
            self.adjacent(toks, i, i, &format!("`{}`", f.name));
            let p = self.param(PKind::Field(f.name.clone()));
            self.repl.push((t.start, t.end, p));
            return i + 1;
        }
        // a plain value: `odate.year` reads data the value does not hold
        if dot_next {
            if let Some(m) = toks.get(i + 2).filter(|n| n.k == K::Word) {
                self.problems.push(problem(m, "B0270", format!("`{}.{}`: a field's value holds no data, and `.{}` reads data - a function of a value is written `{}..{}` (it names `..{}`)", t.text, m.text, m.text, t.text, m.text, m.text)));
                return i + 3;
            }
        }
        let p = self.param(PKind::Field(f.name.clone()));
        self.repl.push((t.start, t.end, p));
        i + 1
    }

    fn group(&mut self, toks: &[Tk], i: usize, g: &'a (String, Vec<String>)) -> usize {
        let t = &toks[i];
        let dot_next = toks.get(i + 1).is_some_and(|n| n.k == K::Op && n.text == ".");
        let mut end = i;
        if dot_next {
            if let Some(m) = toks.get(i + 2).filter(|n| n.k == K::Word) {
                let known = g.1.iter().any(|x| x.eq_ignore_ascii_case(&m.lo)) || self.det.is_some_and(|d| d.fields.get(&m.lo).is_some_and(|f| f.group.as_deref().is_some_and(|fg| fg.eq_ignore_ascii_case(&g.0))));
                if !known {
                    let hint = nearest(&m.text, g.1.iter().map(String::as_str)).map(|n| format!(" (did you mean `{}`?)", n)).unwrap_or_default();
                    self.problems.push(problem(m, "B0271", format!("unknown column: `{}` is not a member of the group {}{}", m.text, g.0, hint)));
                }
                end = i + 2;
                if let Some(mf) = self.lookup(&m.lo) {
                    let file = self.env.file;
                    if self.protect(m, mf, file, false) {
                        return end + 1;
                    }
                }
                self.adjacent(toks, i, end, &format!("`{}.{}`", g.0, m.text));
            }
        } else {
            let before = i > 0 && toks[i - 1].k == K::Word && toks[i - 1].lo == "in";
            if !before {
                self.adjacent(toks, i, i, &format!("`{}`", g.0));
            }
        }
        let p = self.param(PKind::Group(g.0.clone()));
        self.repl.push((t.start, t.end, p));
        end + 1
    }
}

/// The names a body gives values to: assigned, or bound by a loop or a quantifier.
fn collect_locals(lines: &[Vec<Tk>]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for toks in lines {
        let mut starts = vec![0usize];
        for (i, t) in toks.iter().enumerate() {
            if t.k == K::Word && (t.lo == "then" || t.lo == "else") && i + 1 < toks.len() {
                starts.push(i + 1);
            }
        }
        // `for i = 1 to 10`: the counter is the formula's own
        if toks[0].k == K::Word && toks[0].lo == "for" && toks.get(1).is_some_and(|n| n.k == K::Word && n.lo != "each") && toks.get(2).is_some_and(|n| n.k == K::Op && n.text == "=") {
            out.insert(toks[1].lo.clone());
        }
        // `let x = 5` is no statement of the language (the compiler says so, B0001); the name is still the formula's own
        if toks[0].k == K::Word && toks[0].lo == "let" && toks.get(1).is_some_and(|n| n.k == K::Word) && toks.get(2).is_some_and(|n| n.k == K::Op && is_assign_op(&n.text)) {
            out.insert(toks[1].lo.clone());
        }
        for s in starts {
            if toks[s].k == K::Word && !WORDS.contains(&toks[s].lo.as_str()) && toks.get(s + 1).is_some_and(|n| n.k == K::Op && is_assign_op(&n.text)) {
                out.insert(toks[s].lo.clone());
            }
        }
        for (i, t) in toks.iter().enumerate() {
            if t.k == K::Word && toks.get(i + 1).is_some_and(|n| n.k == K::Word && n.lo == "in") && !WORDS.contains(&t.lo.as_str()) {
                out.insert(t.lo.clone());
            }
            if t.k == K::Word && t.lo == "next" {
                if let Some(n) = toks.get(i + 1).filter(|n| n.k == K::Word) {
                    out.insert(n.lo.clone());
                }
            }
        }
    }
    out
}

/// A rough kind of the answer of `return` (None when it cannot tell).
fn infer(toks: &[Tk], det: Option<&FileDetail>, row_group: Option<&str>) -> Option<Ty> {
    let mut operands: Vec<Ty> = Vec::new();
    let mut ops: Vec<String> = Vec::new();
    let mut i = 0;
    let mut expect_operand = true;
    while i < toks.len() {
        let t = &toks[i];
        if expect_operand {
            match t.k {
                K::Num => operands.push(Ty::Num),
                K::Str => operands.push(Ty::Text),
                K::Word => {
                    if toks.get(i + 1).is_some_and(|n| n.k == K::Op && matches!(n.text.as_str(), "(" | "." | "..")) {
                        return None;
                    }
                    let f = det?.fields.get(&t.lo)?;
                    if f.list || f.refto.is_some() || (f.group.is_some() && !row_group.is_some_and(|g| f.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)))) {
                        return None;
                    }
                    operands.push(type_class(f)?);
                }
                K::Op if t.text == "-" => {
                    i += 1;
                    continue;
                }
                _ => return None,
            }
            expect_operand = false;
        } else {
            if t.k != K::Op || !matches!(t.text.as_str(), "+" | "-" | "*" | "/" | ":") {
                return None;
            }
            ops.push(t.text.clone());
            expect_operand = true;
        }
        i += 1;
    }
    if expect_operand || operands.is_empty() {
        return None;
    }
    if ops.iter().any(|o| o == ":") {
        return Some(Ty::Text);
    }
    if operands.len() == 1 {
        return Some(operands[0]);
    }
    let dates = operands.iter().filter(|t| matches!(t, Ty::Date)).count();
    if dates > 0 {
        if ops.iter().any(|o| o == "*" || o == "/") {
            return Some(Ty::Date);
        }
        // date - date is a count of days; date plus or minus a number is a date
        if dates == 2 && ops.len() == 1 && ops[0] == "-" {
            return Some(Ty::Num);
        }
        return Some(Ty::Date);
    }
    Some(Ty::Num)
}

/// The type an ad-hoc formula (`EVAL "..."`) gets when nobody declared one: what its answer looks like (`number`, `date`, `time`), else
/// `text`.
pub fn guess_type(cat: &Catalog, file: &str, text: &str) -> String {
    let mut ps = Vec::new();
    let lines = scan(text, &mut ps);
    let det = cat.detail.get(&file.to_ascii_lowercase());
    let toks: Vec<Tk> = match lines.as_slice() {
        [one] if one.first().is_some_and(|t| t.lo != "return") => one.clone(),
        [one] => one[1..].to_vec(),
        many => many.iter().rev().find(|l| l.first().is_some_and(|t| t.lo == "return")).map(|l| l[1..].to_vec()).unwrap_or_default(),
    };
    match infer(&toks, det, None) {
        Some(Ty::Num) => "number".to_string(),
        Some(Ty::Date) => "date".to_string(),
        Some(Ty::Time) => "time".to_string(),
        _ => "text".to_string(),
    }
}

fn type_problems(lines: &[Vec<Tk>], tr: &mut Tr, declared: &str) {
    let Some(want) = class_of(declared) else { return };
    for toks in lines {
        for (i, t) in toks.iter().enumerate() {
            if t.k == K::Word && t.lo == "return" && i + 1 < toks.len() {
                // the answer of the statement, up to a `then`/`else` boundary of its line
                let e = &toks[i + 1..];
                let got = infer(e, tr.det, tr.env.row_group);
                let Some(got) = got else { continue };
                let bad = match want {
                    Ty::Num => matches!(got, Ty::Text | Ty::Date | Ty::Time),
                    Ty::Date => matches!(got, Ty::Text | Ty::Num),
                    Ty::Time => matches!(got, Ty::Text | Ty::Date),
                    Ty::Text | Ty::Bool => false,
                };
                if bad {
                    tr.problems.push(problem(
                        &toks[i + 1],
                        "B0272",
                        format!("the answer is {}, and the formula is declared `{}` ({}): they do not fit", ty_word(got), declared, ty_word(want)),
                    ));
                }
            }
        }
    }
}

/// Reads a formula's text against the catalog: the BASIC function it is, or what is wrong with it.  `text` is a body ending in
/// `return`, or one expression (which is the answer).
pub fn translate<'a>(env: &'a Env<'a>, text: &str) -> Result<Translated, Vec<Problem>> {
    translate_in(env, text, false)
}

/// `translate`; `block` says the text is the body of a `formula ... end formula` block (a routine body: its one line is a statement,
/// and it ends in `return`) rather than the text a tool was given (one line is the expression of the answer).
pub fn translate_in<'a>(env: &'a Env<'a>, text: &str, block: bool) -> Result<Translated, Vec<Problem>> {
    let mut problems = Vec::new();
    let lines = scan(text, &mut problems);
    let det = env.cat.detail.get(&env.file.to_ascii_lowercase());
    // a single line that is no statement is the expression of the answer
    let single_expr = lines.len() == 1 && {
        let t = &lines[0];
        let first = &t[0];
        // (one line with no `return` is an expression: `tags = 'red'` is a comparison, row 197; `x += 1` and `x := 1` are statements)
        let is_stmt = first.k == K::Word && (STATEMENTS.contains(&first.lo.as_str()) || t.get(1).is_some_and(|n| n.k == K::Op && (block || n.text != "=") && is_assign_op(&n.text)));
        !is_stmt
    };
    let mut body_text = text.to_string();
    let mut offset = 0usize;
    let mut lines = lines;
    if single_expr {
        let prefix = "return ";
        body_text = format!("{}{}", prefix, text);
        offset = prefix.len();
        let mut p2 = Vec::new();
        lines = scan(&body_text, &mut p2);
    } else if !lines.iter().any(|l| l[0].k == K::Word && l[0].lo == "return") {
        let line = lines.last().and_then(|l| l.last()).map(|t| (t.line, t.col, t.start, t.end)).unwrap_or((1, 1, 0, 0));
        problems.push(Problem { line: line.0, col: line.1, start: line.2, end: line.3, code: "B0270", message: "a formula answers with `return`: it needs a `return` as its last statement (it may not leave the answer in `@ans`)".into() });
    }
    let mut tr = Tr { env, det, locals: collect_locals(&lines), problems: Vec::new(), repl: Vec::new(), params: Vec::new(), externals: Vec::new(), volatile: false, hops: 0, skip_to: 0, skip_ranges: Vec::new(), wraps: Vec::new() };
    for toks in &lines {
        tr.line(toks);
    }
    type_problems(&lines, &mut tr, env.ty);
    let mut ps = std::mem::take(&mut problems);
    ps.append(&mut tr.problems);
    // the problems the offset of the added `return ` moved
    if offset > 0 {
        for p in ps.iter_mut() {
            if p.line == 1 {
                p.col = p.col.saturating_sub(offset as u32).max(1);
            }
            p.start = p.start.saturating_sub(offset);
            p.end = p.end.saturating_sub(offset);
        }
    }
    if !ps.is_empty() {
        ps.sort_by_key(|p| (p.line, p.col));
        ps.dedup();
        return Err(ps);
    }
    // `first(X)` / `last(X)`: the first or last element of what X holds, and an empty value (never an error) where X holds none
    tr.repl.sort_by_key(|r| r.0);
    let wraps = std::mem::take(&mut tr.wraps);
    for w in &wraps {
        let mut a = String::new();
        let mut at = w.arg_start;
        for (s, e, r) in tr.repl.iter().filter(|r| r.0 >= w.arg_start && r.1 <= w.arg_end) {
            a.push_str(&body_text[at..*s]);
            a.push_str(r);
            at = *e;
        }
        a.push_str(&body_text[at..w.arg_end]);
        let a = match &w.member {
            Some(m) => format!("{}.{}", a.trim(), m),
            None => a.trim().to_string(),
        };
        let pick = if w.last { format!("{}[count({})]", a, a) } else { format!("{}[1]", a) };
        let new = format!("(if count({}) > 0 then {} else '')", a, pick);
        tr.repl.retain(|r| !(r.0 >= w.start && r.1 <= w.end));
        tr.repl.push((w.start, w.end, new));
    }
    tr.repl.sort_by_key(|r| r.0);
    // the source: the replacements applied to the text
    let mut body = String::new();
    let mut at = 0usize;
    for (s, e, r) in &tr.repl {
        if *s < at {
            continue;
        }
        body.push_str(&body_text[at..*s]);
        body.push_str(r);
        at = *e;
    }
    body.push_str(&body_text[at..]);
    // `//` comments are dropped by the compiler's own reading; the body keeps its lines
    let mut src = format!("function cf_expression({})\n", tr.params.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", "));
    src.push_str(&body);
    if !body.ends_with('\n') {
        src.push('\n');
    }
    src.push_str("end\n");
    Ok(Translated { source: src, params: tr.params, externals: tr.externals, volatile: tr.volatile, header_lines: 1, hops: tr.hops })
}

/// The function's source with `use MODULE` lines after its header: the modules whose `safe` functions it calls.  (The evaluator does
/// the same, with the modules of the deployment it runs in.)
pub fn with_uses(source: &str, modules: &[String]) -> String {
    if modules.is_empty() {
        return source.to_string();
    }
    match source.split_once('\n') {
        Some((head, rest)) => format!("{}\n{}\n{}", head, modules.iter().map(|m| format!("use {}", m)).collect::<Vec<_>>().join("\n"), rest),
        None => source.to_string(),
    }
}

/// The modules that hold the `safe` functions a translation calls.
pub fn modules_of(t: &Translated, safe: &[(String, String)]) -> Vec<String> {
    let mut mods: Vec<String> = Vec::new();
    for (name, _) in &t.externals {
        if let Some((_, m)) = safe.iter().find(|(n, _)| n == name) {
            if !mods.contains(m) {
                mods.push(m.clone());
            }
        }
    }
    mods
}

/// `translate`, then the compiler's reading of the function: every problem, the compiler's among them, with its line in the formula.
/// `opts` says where the modules are (`project`).
pub fn check<'a>(env: &'a Env<'a>, text: &str, opts: &Options) -> Result<Translated, Vec<Problem>> {
    check_in(env, text, opts, false)
}

/// `check`; `block` as in [`translate_in`].
pub fn check_in<'a>(env: &'a Env<'a>, text: &str, opts: &Options, block: bool) -> Result<Translated, Vec<Problem>> {
    let t = translate_in(env, text, block)?;
    let mods = modules_of(&t, env.safe);
    let src = with_uses(&t.source, &mods);
    let ds = crate::check_source("formula", &src, opts);
    let mut out = Vec::new();
    let header = t.header_lines + mods.len() as u32;
    for d in ds {
        if d.severity != Severity::Error {
            continue;
        }
        if d.line <= header {
            // the header is ours: a refusal of a parameter name or of the function line
            out.push(Problem { line: 1, col: 1, start: 0, end: 0, code: d.code, message: d.message });
            continue;
        }
        out.push(Problem { line: d.line - header, col: d.col, start: 0, end: 0, code: d.code, message: d.message });
    }
    if out.is_empty() {
        Ok(t)
    } else {
        Err(out)
    }
}

// ---------------------------------------------------------------- formulas/FILE.bas

/// One `formula NAME as TYPE ... end formula` block of a formulas file.
#[derive(Debug, Clone)]
pub struct Block {
    pub name: String,
    pub group: Option<String>,
    pub ty: String,
    /// The line of the header (1-based); the body starts on the next.
    pub line: u32,
    pub body: String,
}

/// Does the text open with a formula block (`formula NAME as TYPE`) - after comments, blank lines and `use` lines?
pub fn looks_like_formulas(src: &str) -> bool {
    for raw in src.lines() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with("//") || t.to_ascii_lowercase().starts_with("use ") {
            continue;
        }
        let lo = t.to_ascii_lowercase();
        return lo.starts_with("formula ") && lo.contains(" as ");
    }
    false
}

/// The blocks of a formulas file, the modules it `use`s, and the structural problems (lines are the file's).
pub fn blocks(src: &str) -> (Vec<Block>, Vec<String>, Vec<(u32, &'static str, String)>) {
    let mut out: Vec<Block> = Vec::new();
    let mut uses = Vec::new();
    let mut problems = Vec::new();
    let mut cur: Option<(Block, Vec<String>)> = None;
    for (idx, raw) in src.lines().enumerate() {
        let n = idx as u32 + 1;
        let t = raw.trim();
        if let Some((b, body)) = cur.as_mut() {
            if t.eq_ignore_ascii_case("end formula") {
                b.body = body.join("\n");
                out.push(b.clone());
                cur = None;
            } else if t.eq_ignore_ascii_case("end") {
                // a bare `end` closes no block of this language (B0240's way): it names the closer, and the block is closed at it
                problems.push((n, "B0240", format!("a bare `end` closes nothing here: the formula {} ends with `end formula`", b.name)));
                b.body = body.join("\n");
                out.push(b.clone());
                cur = None;
            } else {
                body.push(raw.to_string());
            }
            continue;
        }
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        let lo = t.to_ascii_lowercase();
        if let Some(rest) = lo.strip_prefix("use ") {
            uses.push(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = t.strip_prefix("formula ").or_else(|| t.strip_prefix("FORMULA ")) {
            let lower_rest = rest.to_ascii_lowercase();
            let Some(p) = lower_rest.find(" as ") else {
                problems.push((n, "B0273", "a formula's header is `formula NAME as TYPE` (a row formula: `formula GROUP.NAME as TYPE`)".to_string()));
                continue;
            };
            let name = rest[..p].trim().to_string();
            let ty = rest[p + 4..].trim().to_string();
            let (group, nm) = match name.split_once('.') {
                Some((g, m)) => (Some(g.trim().to_string()), m.trim().to_string()),
                None => (None, name.clone()),
            };
            if nm.is_empty() || ty.is_empty() || nm.contains(|c: char| !(c.is_alphanumeric() || c == '_')) {
                problems.push((n, "B0273", "a formula's header is `formula NAME as TYPE` (a row formula: `formula GROUP.NAME as TYPE`)".to_string()));
                continue;
            }
            cur = Some((Block { name: nm, group, ty, line: n, body: String::new() }, Vec::new()));
            continue;
        }
        problems.push((n, "B0273", "a formulas file holds `use MODULE` lines and `formula NAME as TYPE ... end formula` blocks, and nothing else".to_string()));
    }
    if let Some((b, _)) = cur {
        problems.push((b.line, "B0273", format!("the formula {} is never closed: it ends with `end formula`", b.name)));
    }
    (out, uses, problems)
}

/// The `safe` functions a module's text declares: (lower-case name, parameter count).
pub fn safe_functions_of(src: &str) -> Vec<(String, usize)> {
    let parsed = basic_syntax::parse(src);
    let mut out = Vec::new();
    for s in &parsed.program.body {
        if let StmtKind::Routine { prefix, kind, name, params, .. } = &s.kind {
            if kind == "function" && prefix.iter().any(|p| p == "safe") {
                out.push((name.to_ascii_lowercase(), params.len()));
            }
        }
    }
    out
}

/// The module's source: `programs/NAME.bas` of the project, or `NAME.bas` beside it.
pub fn module_source(root: &std::path::Path, name: &str) -> Option<String> {
    for p in [root.join("programs").join(format!("{}.bas", name)), root.join(format!("{}.bas", name))] {
        if let Ok(s) = std::fs::read_to_string(&p) {
            return Some(s);
        }
    }
    None
}

/// The findings of a formulas file (`formulas/FILE.bas`) read against the catalog.
pub fn check_file(file_label: &str, file: &str, src: &str, opts: &Options) -> Vec<Diagnostic> {
    let (bl, uses, structural) = blocks(src);
    let mut out = Vec::new();
    let span = |line: u32, col: u32, start: usize, end: usize| Span { line, col, start, end };
    let line_start = |n: u32| -> usize { src.split_inclusive('\n').take(n.saturating_sub(1) as usize).map(str::len).sum() };
    for (n, code, m) in structural {
        out.push(mk(file_label, span(n, 1, line_start(n), line_start(n)), code, Severity::Error, m));
    }
    // the safe functions of the modules it uses
    let mut safe: Vec<(String, String)> = Vec::new();
    let mut module_texts: Vec<(String, String)> = Vec::new();
    for u in &uses {
        let text = opts.project.root.as_ref().and_then(|r| module_source(r, u)).or_else(|| opts.project.sources.as_ref().and_then(|m| m.get(u).cloned()));
        match text {
            Some(s) => {
                safe.extend(safe_functions_of(&s).into_iter().map(|x| (x.0, u.clone())));
                module_texts.push((u.clone(), s));
            }
            None => {
                let l = src.lines().position(|l| l.trim().to_ascii_lowercase() == format!("use {}", u)).map(|p| p as u32 + 1).unwrap_or(1);
                out.push(mk(file_label, span(l, 1, line_start(l), line_start(l)), "B0273", Severity::Error, format!("the module {} is not in the project (`programs/{}.bas`)", u, u)));
            }
        }
    }
    let empty = Catalog::default();
    let cat = opts.catalog.as_ref().unwrap_or(&empty);
    let key = file.to_ascii_lowercase();
    // `formulas/FILE.bas` holds the computed fields of the file FILE: a file the catalog (when it says anything) does not describe is an error
    if opts.catalog.as_ref().is_some_and(|c| !c.files.is_empty() && !c.files.contains_key(&key) && !c.detail.contains_key(&key)) {
        out.push(mk(file_label, span(1, 1, 0, 0), "B0273", Severity::Error, format!("this formulas file is named for the file `{}`, and the catalog describes no file of that name: `formulas/NAME.bas` holds the formulas of the described file NAME", file)));
    }
    // the file's own formulas are fields to each other: add them to what the catalog says (a file the catalog does not have is read
    // for what a formula may not do, and its names are not looked up)
    let mut cat2 = cat.clone();
    if let Some(det) = cat2.detail.get_mut(&key) {
        for b in &bl {
            let mut fd = FieldDetail { name: b.name.clone(), ty: b.ty.clone(), computed: true, ..Default::default() };
            if let Some(g) = &b.group {
                fd.group = Some(g.clone());
                if let Some(ent) = det.groups.get_mut(&g.to_ascii_lowercase()) {
                    ent.1.push(b.name.clone());
                }
            }
            det.fields.entry(b.name.to_ascii_lowercase()).or_insert(fd);
        }
    }
    let id_name = cat2.detail.get(&key).map(|_| "id").unwrap_or("id").to_string();
    for b in &bl {
        let env = Env { cat: &cat2, file: &key, row_group: b.group.as_deref(), safe: &safe, name: &b.name, ty: &b.ty, id_name: &id_name, trust_calls: false };
        if let Some(g) = &b.group {
            if cat2.detail.get(&key).is_some_and(|d| !d.groups.contains_key(&g.to_ascii_lowercase())) {
                out.push(mk(file_label, span(b.line, 1, line_start(b.line), line_start(b.line)), "B0271", Severity::Error, format!("`{}` is not a group of {}: a row formula is `formula GROUP.NAME` of a group the file has", g, file)));
                continue;
            }
        }
        if class_of(&b.ty).is_none() {
            out.push(mk(file_label, span(b.line, 1, line_start(b.line), line_start(b.line)), "B0272", Severity::Error, format!("the type `{}` of formula {} is not a type of the catalog (text, integer, number(2), date, time, datetime, boolean)", b.ty, b.name)));
            continue;
        }
        if let Err(ps) = check_in(&env, &b.body, opts, true) {
            for p in ps {
                let line = b.line + p.line;
                out.push(mk(file_label, span(line, p.col, line_start(line), line_start(line)), p.code, Severity::Error, format!("formula {}: {}", b.name, p.message)));
            }
        }
        // a formula that calls a `safe function` the allow list refuses (DF-50 S12, C3): strict here; B0282 for an older deployment
        let body_lc = b.body.to_ascii_lowercase();
        for (m, text) in &module_texts {
            let parsed = basic_syntax::parse(text);
            for (func, _, msg, old) in crate::safefn::module_hits(&parsed, &opts.project, None) {
                let calls = body_lc.match_indices(&func).any(|(i, w)| {
                    let before = body_lc[..i].chars().next_back();
                    before.map_or(true, |c| !(c.is_alphanumeric() || c == '_' || c == '.')) && body_lc[i + w.len()..].trim_start().starts_with('(')
                });
                // (a module held in memory is already reported by the check of the translated source)
                let said = out.iter().any(|d| (d.code == "B0274" || d.code == "B0282") && d.message.contains(&format!("({})", func)));
                if !calls || said {
                    continue;
                }
                let (code, sev) = if opts.legacy_safe && !old { ("B0282", Severity::Warning) } else { ("B0274", Severity::Error) };
                out.push(mk(file_label, span(b.line, 1, line_start(b.line), line_start(b.line)), code, sev, format!("formula {} calls `{}` of the module {}, which is not safe: {}", b.name, func, m, msg)));
            }
        }
    }
    out
}

