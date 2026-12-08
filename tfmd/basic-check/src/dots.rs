// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 1: the dot and the members.  `.` is for the data a value holds (a record's field, a ref followed, a group's
//! column, a collection's key), `..` for a property or operation of the value (`d..year`: the function `year(d)`).  This pass
//! gives every value it can a *kind* - from the literal, the function, or the catalog's description of a field - and refuses
//! what the kind makes plain: a function after one dot, a field that is not there (with the nearest one), arithmetic on a date,
//! a column compared like a single value, a read-only id assigned.  Where a kind is not known (an untyped parameter, an answer
//! of a program of the project) it says nothing and the run says the same words when it gets there.

use crate::analysis::{distance, Analysis};
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::{Catalog, FileDetail, FieldDetail, Options, SourceInfo};
use basic_syntax::codes::Severity;
use basic_syntax::tables::{self, RESERVED_PROGRAM_NAMES};
use basic_syntax::walk::{walk_all_exprs, walk_stmts};
use basic_syntax::*;
use std::collections::{BTreeMap, BTreeSet};

/// What a value is, as far as the program text and the catalog say.
#[derive(Clone, Debug, PartialEq)]
enum K {
    Unknown,
    /// Some single value (text, number ...) no more precisely known.
    Scalar,
    Text,
    Number,
    Date,
    Time,
    DateTime,
    Bool,
    /// A record of a file (lower-case name).
    Record(String),
    /// A ref field: `.name` follows it into that file.
    Ref(String),
    /// A list (a list field, a column).
    List(Box<K>),
    /// A group's rows (file, group; lower case).
    Rows(String, String),
    /// One row of a group.
    Row(String, String),
    /// A collection literal.
    Coll,
}

impl K {
    fn is_date_like(&self) -> bool {
        matches!(self, K::Date | K::Time | K::DateTime)
    }
    fn is_plain_value(&self) -> bool {
        matches!(self, K::Scalar | K::Text | K::Number | K::Date | K::Time | K::DateTime | K::Bool)
    }
    fn word(&self) -> &'static str {
        match self {
            K::Number => "number",
            K::Text => "text",
            K::Date => "date",
            K::Time => "time",
            K::DateTime => "datetime",
            K::Bool => "boolean",
            _ => "value",
        }
    }
}

/// The names a value can have after `..`, as a program spells them (row 36 and every library function).
fn member_names(a: &Analysis) -> Vec<String> {
    let mut v: Vec<String> = tables::FUNCTIONS_RUN.iter().map(|f| tables::spelled(f)).collect();
    v.extend(["add_days", "days_between"].iter().map(|s| s.to_string()));
    v.extend(a.functions.iter().cloned());
    v.sort();
    v.dedup();
    v
}

fn near(name: &str, cands: &[String]) -> Option<String> {
    // a name that begins the candidate (`ad` for `add_days`) is the nearest there is: the shortest such candidate
    if name.len() >= 2 {
        if let Some(c) = cands.iter().filter(|c| c.len() > name.len() && c.starts_with(&name.to_ascii_lowercase())).min_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b))) {
            return Some(c.clone());
        }
    }
    let limit = if name.len() <= 3 { 1 } else { 2 };
    cands
        .iter()
        .filter(|c| c.as_str() != name)
        .map(|c| (distance(&name.to_ascii_lowercase(), &c.to_ascii_lowercase()), c))
        .filter(|(d, _)| *d <= limit)
        .min_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(y.1)))
        .map(|(_, c)| c.clone())
}

fn kind_of_type(f: &FieldDetail) -> K {
    let t = f.ty.to_ascii_lowercase();
    if t == "ref" {
        return match &f.refto {
            Some(r) => K::Ref(r.to_ascii_lowercase()),
            None => K::Text,
        };
    }
    if t.starts_with("number") || t == "integer" {
        K::Number
    } else if t == "date" {
        K::Date
    } else if t == "time" {
        K::Time
    } else if t == "datetime" {
        K::DateTime
    } else if t == "boolean" {
        K::Bool
    } else {
        K::Text
    }
}

fn field_kind(f: &FieldDetail) -> K {
    let k = kind_of_type(f);
    if f.list {
        K::List(Box::new(k))
    } else {
        k
    }
}

struct Pass<'a> {
    info: &'a SourceInfo<'a>,
    a: &'a Analysis,
    cat: Option<&'a Catalog>,
    vars: BTreeMap<String, K>,
    /// Names given a whole value by a statement (not only a member), parameters and locals included.
    plain_assigned: BTreeSet<String>,
    members: Vec<String>,
    out: Vec<Diagnostic>,
    /// Byte ranges that are not expressions of the language's data (the error codes a CATCH names).
    skip: Vec<(usize, usize)>,
    /// The program `use`s a module or calls the project's programs: their functions are members this pass cannot list.
    uses_modules: bool,
    /// The spans of the comparisons that follow `any` / `every` / `no`.
    quant_cmps: Vec<(usize, usize)>,
    /// Every place a plain name is written as a value or a target (lower-case name -> byte ranges); built once, for a rename.
    name_spans: BTreeMap<String, Vec<(usize, usize)>>,
    /// The names a parameter or a `local` declares (written where no span says: a rename of one cannot be made whole).
    declared_names: BTreeSet<String>,
}

impl<'a> Pass<'a> {
    /// The fix that writes `name` as `new` at every place the program writes it (one change, every place), or `None` when the
    /// name is also a parameter / local (its declaration cannot be edited here) or `new` is already a name of the program.
    fn rename_fix(&self, name: &str, new: &str) -> Option<Fix> {
        let low = name.to_ascii_lowercase();
        let spans = self.name_spans.get(&low)?;
        let newl = new.to_ascii_lowercase();
        if self.declared_names.contains(&low) || self.name_spans.contains_key(&newl) || self.plain_assigned.contains(&newl) || self.a.declared.contains(&newl) || self.a.functions.contains(&newl) || self.a.reads_all.contains(&newl) {
            return None;
        }
        let mut edits: Vec<Edit> = Vec::new();
        for (s, e) in spans {
            let written = self.info.src.get(*s..*e)?;
            let suffix = &new[name.len()..];
            edits.push(Edit { start: *s, end: *e, replacement: format!("{}{}", written, suffix) });
        }
        edits.sort_by_key(|e| e.start);
        edits.dedup_by_key(|e| e.start);
        Some(Fix { description: format!("write {}", new), edits: edits.into() })
    }

    fn skipped(&self, e: &Expr) -> bool {
        let sp = e.span();
        self.skip.iter().any(|(a, b)| sp.start >= *a && sp.end <= *b)
    }

    fn detail(&self, file: &str) -> Option<&'a FileDetail> {
        self.cat.and_then(|c| c.detail.get(file))
    }

    fn push(&mut self, sp: Span, code: &'static str, msg: String, fix: Option<Fix>) {
        let mut d = mk(self.info.file, sp, code, Severity::Error, msg);
        d.fix = fix;
        self.out.push(d);
    }

    /// Is the first name of a dotted chain something the program gave a whole value (so a dot after it is a member, not part of a name)?
    fn root_bound(&self, n: &str, root: &Expr) -> bool {
        let named_value = tables::NAMED_VALUES.iter().any(|(v, _)| *v == n);
        self.plain_assigned.contains(n)
            || self.a.bindings.contains(n)
            || self.a.declared.contains(n)
            || self.a.equates.contains_key(n)
            || self.a.functions.contains(n)
            || self.a.consts.contains(n)
            || named_value
            || matches!(n, "catalog" | "session" | "term" | "form")
            || self.a.matrices.contains(n)
            || self.a.params.contains(n)
            || !self.a.unresolved_includes.is_empty()
            || self.a.has_file_stmt
            || self.a.consts.iter().any(|c| c.starts_with(&format!("{}.", n)))
            || self.a.equates.keys().any(|c| c.starts_with(&format!("{}.", n)))
            || (self.file_arg(root).is_some() && self.cat.is_some_and(|c| c.files.contains_key(n)))
    }

    /// Is this first argument a catalog file (`read(orders, id)`)?  Its lower-case name.
    fn file_arg(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Name(n, _) if !self.plain_assigned.contains(n) && !self.a.equates.contains_key(n) && !self.a.declared.contains(n) => Some(n.clone()),
            Expr::Dot(b, n, None, _) if matches!(&**b, Expr::Name(c, _) if c == "catalog") => Some(n.to_ascii_lowercase()),
            _ => None,
        }
    }

    fn kind(&self, e: &Expr) -> K {
        match e {
            Expr::Num(..) => K::Number,
            Expr::Str(..) | Expr::Interp(..) => K::Text,
            Expr::Paren(x, _) => self.kind(x),
            Expr::CollLit(..) => K::Coll,
            Expr::ListLit(..) => K::List(Box::new(K::Unknown)),
            Expr::Name(n, _) => {
                if n == "true" || n == "false" {
                    return K::Bool;
                }
                self.vars.get(n).cloned().unwrap_or(K::Unknown)
            }
            Expr::Call(n, args, _) => match (n.as_str(), args.len()) {
                ("read" | "read_or_new", 2) | ("new", 1) => match args.first().and_then(|a| self.file_arg(a)) {
                    Some(f) => K::Record(f),
                    None => K::Unknown,
                },
                // (a same-key partner is a record of a file the run knows)
                ("partner", 2) => K::Unknown,
                // (kinds come from the catalog's fields and from literals; what a function gives is left to the run, which stops with the same words)
                ("add_days" | "add_months" | "add.months", _) => self.kind(&args[0]),
                ("year" | "month" | "day" | "weekday" | "len" | "count" | "index" | "days_between" | "abs" | "round" | "sum" | "min" | "max", _) => K::Number,
                ("format" | "upcase" | "downcase" | "left" | "right" | "mid" | "trim" | "join", _) => K::Text,
                ("collection" | "jparse" | "list" | "split" | "keys", _) => K::Unknown,
                (nm, _) if self.a.functions.contains(nm) || self.a.matrices.contains(nm) || self.a.declared.contains(nm) => K::Unknown,
                (nm, _) if tables::FUNCTIONS_RUN.contains(&nm) => K::Scalar,
                _ => K::Unknown,
            },
            Expr::Member(b, n, _, _) => match n.as_str() {
                "add_days" | "add_months" | "add.months" => self.kind(b),
                "year" | "month" | "day" | "weekday" | "len" | "count" | "index" | "days_between" | "abs" | "round" => K::Number,
                "format" | "upcase" | "downcase" | "left" | "right" => K::Text,
                _ => K::Unknown,
            },
            Expr::Binary(op, ..) => match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::IDiv | BinOp::Pow => K::Number,
                BinOp::Cat => K::Text,
                _ => K::Bool,
            },
            Expr::Dot(b, n, None, _) => self.dot_kind(&self.kind(b), n),
            Expr::Substr(b, args, _) if args.len() == 1 => match self.kind(b) {
                K::Rows(f, g) => K::Row(f, g),
                K::List(k) => *k,
                _ => K::Unknown,
            },
            _ => K::Unknown,
        }
    }

    /// The kind of one element of a collection a loop or a bracket form walks: a record of the catalog file it names, a row of a
    /// group, an element of a list.
    fn elem_kind(&self, src: &Expr) -> K {
        if let Some(f) = self.file_arg(src) {
            if self.detail(&f).is_some() {
                return K::Record(f);
            }
        }
        match self.kind(src) {
            K::Rows(f, g) => K::Row(f, g),
            K::List(k) => *k,
            _ => K::Unknown,
        }
    }

    /// The kind of `base.name`.
    fn dot_kind(&self, base: &K, name: &str) -> K {
        let lname = name.to_ascii_lowercase();
        match base {
            K::Record(f) | K::Ref(f) => {
                if lname == "id" {
                    return K::Text;
                }
                let Some(d) = self.detail(f) else { return K::Unknown };
                if let Some(fd) = d.fields.get(&lname) {
                    return field_kind(fd);
                }
                if d.groups.contains_key(&lname) {
                    return K::Rows(f.clone(), lname);
                }
                K::Unknown
            }
            K::Row(f, g) => {
                let Some(d) = self.detail(f) else { return K::Unknown };
                match d.fields.get(&lname) {
                    Some(fd) if fd.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)) => kind_of_type(fd),
                    _ => K::Unknown,
                }
            }
            K::Rows(f, g) => {
                let Some(d) = self.detail(f) else { return K::Unknown };
                match d.fields.get(&lname) {
                    Some(fd) if fd.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)) => K::List(Box::new(kind_of_type(fd))),
                    _ => K::Unknown,
                }
            }
            _ => K::Unknown,
        }
    }

    /// The names of the fields (and groups, and `id`) a record of `file` has, in the catalog's spelling.
    fn field_names(&self, file: &str) -> Vec<String> {
        let Some(d) = self.detail(file) else { return Vec::new() };
        let mut v: Vec<String> = d.fields.values().map(|f| f.name.clone()).collect();
        v.extend(d.groups.values().map(|g| g.0.clone()));
        v.push("id".to_string());
        v
    }

    /// Where the dot of `base.name` sits (the base ends where the dot begins: names touch their dots).
    fn dot_at(base: &Expr) -> usize {
        base.span().end
    }

    fn fix_dots(&self, e: &Expr, base: &Expr, from: usize, to: &str, what: String) -> Fix {
        let _ = e;
        let at = Self::dot_at(base);
        Fix { description: what, edits: vec![Edit { start: at, end: at + from, replacement: to.to_string() }].into() }
    }

    /// The source text of `e` (for messages), or its name chain.
    fn show(&self, e: &Expr) -> String {
        let sp = e.span();
        self.info.src.get(sp.start..sp.end).unwrap_or("").to_string()
    }

    fn dot(&mut self, e: &Expr, b: &Expr, name: &str, args: &Option<Vec<Expr>>) {
        let kb = self.kind(b);
        let shown_base = self.show(b);
        let sp = e.span();
        // a dotted word whose first name the program never gave a value is a dotted NAME of an old program: B0207 says so, once
        if args.is_none() && b.dotted_name().is_some() {
            let mut root = b;
            while let Expr::Dot(b2, ..) = root {
                root = b2;
            }
            if let Expr::Name(n, _) = root {
                if !self.root_bound(n, root) {
                    return;
                }
            }
        }
        // `x.name(args)`: a function after one dot, always (but `insert.sorted(...)` of an old program is a dotted NAME: B0207 says so)
        if args.is_some() {
            let mut root = b;
            while let Expr::Dot(b2, ..) = root {
                root = b2;
            }
            if let Expr::Name(n, _) = root {
                if b.dotted_name().is_some() && !self.root_bound(n, root) {
                    return;
                }
            }
            let fix = self.fix_dots(e, b, 1, "..", format!("write {}..{}", shown_base, name));
            self.push(
                sp,
                "B0223",
                format!("{}.{}(...) calls a function after a single dot, and the dot is for data a value holds: write {}..{}(...)", shown_base, name, shown_base, name),
                Some(fix),
            );
            return;
        }
        let lname = name.to_ascii_lowercase();
        let is_member = self.members.iter().any(|m| *m == lname);
        match &kb {
            K::Record(f) | K::Ref(f) => {
                let Some(d) = self.detail(f) else { return };
                let known = lname == "id" || d.fields.contains_key(&lname) || d.groups.contains_key(&lname);
                if known {
                    return;
                }
                if is_member {
                    let fix = self.fix_dots(e, b, 1, "..", format!("write {}..{}", shown_base, name));
                    self.push(sp, "B0223", format!("{}.{}: {} is a function, not a field of {}: write {}..{}", shown_base, name, name, d.name, shown_base, name), Some(fix));
                    return;
                }
                let names = self.field_names(f);
                let hint = near(name, &names);
                let msg = match &hint {
                    Some(h) => format!("{} has no field {} (did you mean {}?)", d.name, name, h),
                    None => format!("{} has no field {}", d.name, name),
                };
                let nsp = Span { start: sp.end - name.len(), ..sp };
                let fix = hint.map(|h| Fix { description: format!("write {}", h), edits: vec![Edit { start: sp.end - name.len(), end: sp.end, replacement: h }].into() });
                self.push(nsp, "B0222", msg, fix);
            }
            K::Row(f, g) | K::Rows(f, g) => {
                let Some(d) = self.detail(f) else { return };
                let ok = d.fields.get(&lname).is_some_and(|fd| fd.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)));
                if ok {
                    return;
                }
                if is_member {
                    let fix = self.fix_dots(e, b, 1, "..", format!("write {}..{}", shown_base, name));
                    self.push(sp, "B0223", format!("{}.{}: {} is a function, not data: write {}..{}", shown_base, name, name, shown_base, name), Some(fix));
                    return;
                }
                let cols: Vec<String> = d.groups.get(g).map(|x| x.1.clone()).unwrap_or_default();
                let hint = near(name, &cols);
                let msg = match &hint {
                    Some(h) => format!("{} has no column {} (did you mean {}?)", g, name, h),
                    None => format!("{} has no column {}", g, name),
                };
                let nsp = Span { start: sp.end - name.len(), ..sp };
                let fix = hint.map(|h| Fix { description: format!("write {}", h), edits: vec![Edit { start: sp.end - name.len(), end: sp.end, replacement: h }].into() });
                self.push(nsp, "B0222", msg, fix);
            }
            K::List(_) if is_member => {
                let fix = self.fix_dots(e, b, 1, "..", format!("write {}..{}", shown_base, name));
                self.push(sp, "B0223", format!("{}.{}: {} is a function of the list, not data in it: write {}..{}", shown_base, name, name, shown_base, name), Some(fix));
            }
            k if k.is_plain_value() => {
                // a value holding no data: only a function of it can follow
                if is_member {
                    let fix = self.fix_dots(e, b, 1, "..", format!("write {}..{}", shown_base, name));
                    self.push(sp, "B0223", format!("{}.{}: a {} holds no data to name with a dot, and {} is a function of it: write {}..{}", shown_base, name, k.word(), name, shown_base, name), Some(fix));
                } else {
                    self.push(sp, "B0223", format!("{}.{}: a {} holds no data to name with a dot (a field or a key is named on a record or a collection)", shown_base, name, k.word()), None);
                }
            }
            // (a value of an unknown kind may be a record or a collection with a key of that name: the run says it, row 71)
            _ => {}
        }
    }

    fn member(&mut self, e: &Expr, b: &Expr, name: &str, args: &Option<Vec<Expr>>) {
        let kb = self.kind(b);
        let shown_base = self.show(b);
        let sp = e.span();
        let lname = name.to_ascii_lowercase();
        // a member never changes its value
        if matches!(lname.as_str(), "add" | "remove" | "delete" | "write" | "insert" | "append" | "push") {
            self.push(
                sp,
                "B0224",
                format!("{}..{} cannot change {}: a member never changes its value; the `{}` statement does (a statement, not a member)", shown_base, name, shown_base, if lname == "remove" { "remove" } else { "add" }),
                None,
            );
            return;
        }
        // DF-55 (I1): `..` is always a member.  Adding a field to a file never makes a program that was right wrong, so the catalog
        // only IMPROVES the message of an error the member check below raises anyway (not a built-in member, not a function of the
        // program or a module, not a built-in function): a field named like a member (`len`) is still the member.
        let known = self.members.iter().any(|m| *m == lname) || self.a.functions.contains(&lname) || self.uses_modules;
        let a_member = known || tables::FUNCTIONS.contains(&lname.as_str());
        // `..` never reaches data
        if let K::Record(f) | K::Ref(f) = &kb {
            if let Some(d) = self.detail(f).filter(|_| !a_member) {
                // (a field and a function of one name need no warning: `.` is the data, `..` the function the program defines)
                if lname == "id" || d.fields.contains_key(&lname) || d.groups.contains_key(&lname) {
                    let fix = self.fix_dots(e, b, 2, ".", format!("write {}.{}", shown_base, name));
                    self.push(sp, "B0224", format!("{}..{}: `..` reaches a property or an operation of a value, never its data: write {}.{}", shown_base, name, shown_base, name), Some(fix));
                    return;
                }
            }
        }
        if matches!(b, Expr::Num(..)) {
            self.push(sp, "B0224", format!("{}..{}: a number takes the function form: write {}({})", shown_base, name, name, shown_base), None);
            return;
        }
        if args.as_ref().is_some_and(|a| a.is_empty()) {
            let at = Self::dot_at(b);
            let _ = at;
            self.push(
                sp,
                "B0224",
                format!("{}..{}() has empty brackets: a member that takes no other argument is written without brackets, {}..{}", shown_base, name, shown_base, name),
                None,
            );
            return;
        }
        // an unknown member of a known kind: the nearest one
        if !a_member {
            // the members of the value's own kind come first
            let own: Vec<String> = match &kb {
                K::Date | K::Time | K::DateTime => ["add_days", "add_months", "days_between", "year", "month", "day", "weekday", "format"].iter().map(|s| s.to_string()).collect(),
                K::Text => ["len", "upcase", "downcase", "left", "right", "mid", "index", "starts_with", "ends_with", "trim", "format"].iter().map(|s| s.to_string()).collect(),
                K::Number => ["abs", "round", "format", "int"].iter().map(|s| s.to_string()).collect(),
                K::List(_) | K::Rows(..) => ["count", "sort", "find", "join", "sum", "min", "max"].iter().map(|s| s.to_string()).collect(),
                _ => Vec::new(),
            };
            let hint = near(&lname, &own).or_else(|| near(&lname, &self.members));
            let msg = match &hint {
                Some(h) => format!("{} is not a member (a function) of anything: did you mean {}?", name, h),
                None => format!("{} is not a member (a function) of anything", name),
            };
            let nsp = Span { start: sp.start + shown_base.len() + 2, end: sp.start + shown_base.len() + 2 + name.len(), ..sp };
            let fix = hint.map(|h| Fix { description: format!("write {}", h), edits: vec![Edit { start: nsp.start, end: nsp.end, replacement: h }].into() });
            self.push(nsp, "B0224", msg, fix);
        }
    }

    fn check_expr(&mut self, e: &Expr) {
        match e {
            Expr::Arrow(b, n, _, sp) => {
                let shown = self.show(b);
                self.push(
                    *sp,
                    "B0221",
                    format!("`->` is not in the language: write `{}..{}` for a function of the value, `{}.{}` for the data it holds", shown, n, shown, n),
                    None,
                );
            }
            Expr::Dot(b, n, args, _) => self.dot(e, b, n, args),
            Expr::Member(b, n, args, _) => self.member(e, b, n, args),
            Expr::Binary(op, l, r, sp) => {
                if !self.quant_cmps.contains(&(sp.start, sp.end)) {
                    self.binary(*op, l, r, *sp)
                }
            }
            Expr::Between { value, low, high, span, .. } => {
                let kv = self.kind(value);
                for end in [low, high] {
                    let ke = self.kind(end);
                    if !matches!(**value, Expr::Dot(..)) {
                        break;
                    }
                    if (matches!(kv, K::Number) && matches!(ke, K::Text) && matches!(**end, Expr::Str(..))) || (matches!(kv, K::Text) && matches!(ke, K::Number)) {
                        self.push(*span, "B0225", format!("between compares values of one kind: {} is a {} and the end {} is {}: the kinds differ", self.show(value), kv.word(), self.show(end), ke.word()), None);
                        break;
                    }
                }
            }
            Expr::In { value, items, span, .. } => {
                let kv = if matches!(**value, Expr::Dot(..)) { self.kind(value) } else { K::Unknown };
                if let (K::Text, true) = (&kv, !items.is_empty()) {
                    let list: Vec<&Expr> = match items.as_slice() {
                        [Expr::ListLit(a, _)] => a.iter().collect(),
                        other => other.iter().collect(),
                    };
                    if !list.is_empty() && list.iter().all(|x| matches!(x, Expr::Num(..))) {
                        self.push(*span, "B0225", format!("in compares values of one kind: {} is text and the list holds numbers: the kinds differ", self.show(value)), None);
                    }
                }
                if let (K::Number, true) = (&kv, !items.is_empty()) {
                    let list: Vec<&Expr> = match items.as_slice() {
                        [Expr::ListLit(a, _)] => a.iter().collect(),
                        other => other.iter().collect(),
                    };
                    if !list.is_empty() && list.iter().all(|x| matches!(x, Expr::Str(s, ..) if s.parse::<f64>().is_err())) {
                        self.push(*span, "B0225", format!("in compares values of one kind: {} is a number and the list holds text: the kinds differ", self.show(value)), None);
                    }
                }
            }
            Expr::Substr(b, args, sp) if args.len() == 1 => {
                let kb = self.kind(b);
                if matches!(**b, Expr::Dot(..)) && kb.is_plain_value() {
                    self.push(*sp, "B0225", format!("{} is one {}, not a group or a list: an index [n] needs a group (or a list field); the field {} has no rows", self.show(b), kb.word(), self.show(b)), None);
                }
                if matches!(&args[0], Expr::Num(n, _) if n == "0") && matches!(kb, K::Rows(..) | K::List(_)) {
                    self.push(*sp, "B0225", "positions start at 1: [0] is not an element".into(), None);
                }
            }
            Expr::Field(b, args, sp) => {
                // `order<3>` on a described file: the name is the way
                if let (K::Record(f), Some(Expr::Num(n, _))) = (self.kind(b), args.first()) {
                    if let (Some(d), Ok(p)) = (self.detail(&f), n.parse::<u32>()) {
                        if !d.fields.is_empty() {
                            let name = d.fields.values().find(|x| x.pos == p).map(|x| x.name.clone());
                            let shown = self.show(b);
                            let msg = match name {
                                Some(nm) => format!("{}<{}> reads {} by position, and {} is described: write {}.{}", shown, p, nm, d.name, shown, nm),
                                None => format!("{}<{}> reads by position, and {} is described by field names: write {}.NAME", shown, p, d.name, shown),
                            };
                            // (the converter writes the name where the position is one number and the field is known)
                            let fix = match (&d.fields.values().find(|x| x.pos == p).map(|x| x.name.clone()), args.len()) {
                                (Some(nm), 1) => Some(Fix { description: format!("write {}.{}", shown, nm), edits: vec![Edit { start: sp.start, end: sp.end, replacement: format!("{}.{}", shown, nm) }].into() }),
                                _ => None,
                            };
                            self.push(*sp, "B0222", msg, fix);
                        }
                    }
                }
            }
            Expr::Call(n, args, sp) => {
                if matches!((n.as_str(), args.len()), ("read" | "read_or_new" | "has", 2) | ("new", 1)) {
                    self.file_ref_check(&args[0], *sp);
                }
            }
            Expr::Over { coll, span, .. } => {
                if self.a.unresolved_includes.is_empty() {
                    self.file_ref_check(coll, *span);
                }
            }
            Expr::Coll(b, args, sp) => {
                // `l{2}` on a list: positions are `l[2]`; where the kind is not known the run says the same (`order{f}` on a record stays)
                if matches!(self.kind(b), K::List(_) | K::Rows(..)) {
                    let shown = self.show(b);
                    let key = args.first().map(|k| self.show(k)).unwrap_or_default();
                    self.push(*sp, "B0264", format!("{}{{{}}} names a position in a list with braces: positions are written {}[{}]", shown, key, shown, key), None);
                }
            }
            Expr::Num(..) | Expr::Name(..) => {}
            _ => {}
        }
    }

    /// The first argument of `read(...)` and friends names a catalog file: with a catalog it must be one.
    fn file_ref_check(&mut self, arg: &Expr, _sp: Span) {
        let Some(cat) = self.cat else { return };
        let Expr::Name(n, nsp) = arg else { return };
        if self.plain_assigned.contains(n) || self.a.stmt_assigned.contains(n) || self.a.equates.contains_key(n) || self.a.declared.contains(n) || cat.files.contains_key(n) {
            return;
        }
        let names: Vec<String> = cat.detail.values().map(|d| d.name.clone()).collect();
        let hint = near(n, &names);
        let msg = match &hint {
            Some(h) => format!("the catalog has no file {} (did you mean {}?)", n, h),
            None => format!("the catalog has no file {}", n),
        };
        let fix = hint.map(|h| Fix { description: format!("write {}", h), edits: vec![Edit { start: nsp.start, end: nsp.end, replacement: h }].into() });
        self.push(*nsp, "B0227", msg, fix);
    }

    fn binary(&mut self, op: BinOp, l: &Expr, r: &Expr, sp: Span) {
        let (kl, kr) = (self.kind(l), self.kind(r));
        let arith = matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::IDiv | BinOp::Pow);
        if arith && (kl.is_date_like() || kr.is_date_like()) {
            let dl = if kl.is_date_like() { l } else { r };
            let k = if kl.is_date_like() { &kl } else { &kr };
            self.push(
                sp,
                "B0225",
                format!(
                    "arithmetic on {} (a {}) is refused: a date is not a number of days; write add_days({}, n) to move a date, days_between(a, b) for the distance",
                    self.show(dl),
                    k.word(),
                    self.show(dl)
                ),
                None,
            );
            return;
        }
        let cmp = matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge);
        if cmp {
            // a column or a list field is many values: `any`, `every` or `no` says which
            for (k, e) in [(&kl, l), (&kr, r)] {
                if let K::List(inner) = k {
                    let what = if matches!(e, Expr::Dot(b, ..) if matches!(self.kind(b), K::Rows(..))) { "a column holds many values" } else { "a list field holds many values" };
                    let word = if what.starts_with("a column") { "any, every or no" } else { "any" };
                    let _ = inner;
                    self.push(sp, "B0225", format!("{} ({}) is compared like one value: {} says which values must match (e.g. `{} {}`)", self.show(e), what, word, if what.starts_with("a column") { "any" } else { "any" }, self.show(e)), None);
                    return;
                }
            }
            // a date against a number literal
            for (k, o) in [(&kl, r), (&kr, l)] {
                if k.is_date_like() && matches!(o, Expr::Num(..)) {
                    self.push(sp, "B0225", format!("a {} is compared with the number literal {}: a date is compared with a date (write it as '2026-11-23')", k.word(), self.show(o)), None);
                    return;
                }
            }
            // a number field against text that is not a number
            for (k, o, side) in [(&kl, r, l), (&kr, l, r)] {
                // (only a FIELD is known to be a number: a variable that holds a number may be compared with empty text)
                if matches!(k, K::Number) && matches!(side, Expr::Dot(..)) {
                    if let Expr::Str(s, ..) = o {
                        if s.trim().parse::<f64>().is_err() {
                            self.push(sp, "B0225", format!("a number is compared with the text {:?}: a number compares with a number", s), None);
                            return;
                        }
                    }
                }
            }
        }
    }

    fn assign(&mut self, target: &Expr, value: &Expr, sp: Span) {
        if let Expr::Dot(b, name, None, _) = target {
            let kb = self.kind(b);
            let lname = name.to_ascii_lowercase();
            if lname == "id" && matches!(kb, K::Record(_) | K::Ref(_)) {
                self.push(target.span(), "B0226", format!("{} is read-only: a record's id is made by `write {} to 'ID'`", self.show(target), self.show(b)), None);
                return;
            }
            // a computed field (a formula's answer) is read, never assigned: `order.order_total`, `order.lines[2].cost`
            let file = match &kb {
                K::Record(f) | K::Ref(f) | K::Row(f, _) => Some(f.clone()),
                _ => None,
            };
            if let (Some(f), Some(cat)) = (file, self.cat) {
                if cat.detail.get(&f).and_then(|d| d.fields.get(&lname)).is_some_and(|fd| fd.computed) {
                    self.push(
                        target.span(),
                        "B0226",
                        format!("{} is computed: it is the answer of a formula, so it can be read but never assigned (change the formula with `wmv catalog computed`, or assign the fields it reads)", self.show(target)),
                        None,
                    );
                    return;
                }
            }
            // a value of a known wrong kind for the field
            let kt = self.kind(target);
            if let (K::Number, Expr::Str(s, ..)) = (&kt, value) {
                if s.trim().parse::<f64>().is_err() {
                    self.push(sp, "B0225", format!("{} is a number and {:?} is text: write a number, or parse('...', 'number(2)') for typed text", self.show(target), s), None);
                }
            }
            if let (K::Text, Expr::Num(..)) = (&kt, value) {
                let _ = kt;
            }
        }
        // a column is read-only: `order.lines.qty[2] = 5`
        if let Expr::Substr(b, args, tsp) = target {
            if let Expr::Dot(g, col, None, _) = &**b {
                if let K::Rows(..) = self.kind(g) {
                    if let Expr::Dot(root, gname, None, _) = &**g {
                        self.push(
                            *tsp,
                            "B0226",
                            format!(
                                "{} is a column (read-only): a cell is changed by its row, {}.{}[{}].{} = ...",
                                self.show(b),
                                self.show(root),
                                gname,
                                args.first().map(|a| self.show(a)).unwrap_or_default(),
                                col
                            ),
                            None,
                        );
                    }
                }
            }
        }
    }
}

/// The pass.
pub fn check(info: &SourceInfo, program: &Program, a: &Analysis, opts: &Options) -> Vec<Diagnostic> {
    let mut p = Pass {
        info,
        a,
        cat: opts.catalog.as_ref(),
        vars: BTreeMap::new(),
        plain_assigned: BTreeSet::new(),
        members: member_names(a),
        out: Vec::new(),
        skip: Vec::new(),
        uses_modules: false,
        quant_cmps: Vec::new(),
        name_spans: BTreeMap::new(),
        declared_names: BTreeSet::new(),
    };
    {
        let mut spans: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
        walk_all_exprs(&program.body, &mut |_, e| {
            if let Expr::Name(n, sp) = e {
                spans.entry(n.to_ascii_lowercase()).or_default().push((sp.start, sp.end));
            }
        });
        p.name_spans = spans;
        let mut declared: BTreeSet<String> = BTreeSet::new();
        walk_stmts(&program.body, &mut |s| match &s.kind {
            StmtKind::Local { decls } => declared.extend(decls.iter().map(|d| d.name.to_ascii_lowercase())),
            StmtKind::Header { params, .. } | StmtKind::Routine { params, .. } => declared.extend(params.iter().map(|x| x.name.to_ascii_lowercase())),
            _ => {}
        });
        p.declared_names = declared;
    }
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Generic { verb, .. } = &s.kind {
            if verb == "use" || verb == "deffun" {
                p.uses_modules = true;
            }
        }
    });
    // names given a whole value: assignments to a plain name, parameters, locals, loop variables, other verbs' targets
    walk_stmts(&program.body, &mut |s| match &s.kind {
        StmtKind::Assign { target: Expr::Name(n, _), .. } => {
            p.plain_assigned.insert(n.clone());
        }
        StmtKind::Generic { verb, items, .. } => {
            if let Some(v) = tables::verb(verb) {
                for i in crate::analysis::target_indexes(v, items) {
                    if let Item::Expr(Expr::Name(n, _)) = &items[i] {
                        p.plain_assigned.insert(n.clone());
                    }
                }
            }
        }
        StmtKind::Block { verb, items, .. } if verb == "for" => {
            if let Some(v) = for_var(items) {
                p.plain_assigned.insert(v);
            }
        }
        StmtKind::Local { decls } => {
            for d in decls {
                p.plain_assigned.insert(d.name.clone());
            }
        }
        // `catch 'code' as err`: the error is a value the clause names
        StmtKind::Try { catches, .. } => {
            for c in catches {
                let mut after_as = false;
                for it in &c.items {
                    match it {
                        Item::Kw(k) if k == "as" => after_as = true,
                        Item::Expr(Expr::Name(n, _)) if after_as => {
                            p.plain_assigned.insert(n.clone());
                        }
                        _ => {}
                    }
                }
            }
        }
        StmtKind::Header { params, .. } | StmtKind::Routine { params, .. } => {
            for pr in params {
                p.plain_assigned.insert(pr.name.clone());
            }
        }
        _ => {}
    });
    // a variable's kind: from what it is assigned (several different kinds: unknown)
    let mut seen: BTreeMap<String, Vec<K>> = BTreeMap::new();
    let mut order: Vec<(String, &Expr)> = Vec::new();
    // (`x = ''` says "nothing yet" - what the converter writes where a record may be missing - and gives the variable no kind of its
    // own: a variable that is a record elsewhere stays a record; one that is only ever set to '' is text)
    let mut empties: Vec<String> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target: Expr::Name(n, _), op, value } = &s.kind {
            if op == "=" {
                if matches!(value, Expr::Str(t, _, _) if t.is_empty()) {
                    empties.push(n.clone());
                } else {
                    order.push((n.clone(), value));
                }
            }
        }
    });
    for n in &empties {
        if !order.iter().any(|(m, _)| m == n) {
            p.vars.insert(n.clone(), K::Text);
            seen.entry(n.clone()).or_default().push(K::Text);
        }
    }
    for (n, v) in &order {
        let k = p.kind(v);
        p.vars.insert(n.clone(), k.clone());
        seen.entry(n.clone()).or_default().push(k);
    }
    // the second round gives the variables the kinds their own assignments settle (a copy of a copy)
    for (n, v) in &order {
        let k = p.kind(v);
        p.vars.insert(n.clone(), k);
    }
    // the variable of a loop and the name bound in brackets: a record of the file walked, a row of the group, an element of the list
    let mut binds: Vec<(String, Expr)> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Block { verb, items, .. } = &s.kind {
            if verb == "for" {
                if let Some(parts) = each_parts(items) {
                    if let Expr::Name(v, _) = parts.var {
                        binds.push((v.clone(), parts.src.clone()));
                    }
                }
            }
        }
    });
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Over { var, coll, .. } = e {
            binds.push((var.clone(), (**coll).clone()));
        }
    });
    for round in 0..2 {
        for (n, src) in &binds {
            let k = p.elem_kind(src);
            p.vars.insert(n.clone(), k.clone());
            if round == 0 {
                seen.entry(n.clone()).or_default().push(k);
            }
        }
    }
    // the comparison a quantifier is in front of takes a list or a column by design (`any order.tags = 'red'`)
    walk_all_exprs(&program.body, &mut |_, e| {
        if let Expr::Quant { cmp, .. } = e {
            p.quant_cmps.push((cmp.span().start, cmp.span().end));
        }
    });
    for (n, ks) in &seen {
        if ks.iter().any(|k| *k != ks[0]) {
            p.vars.insert(n.clone(), K::Unknown);
        }
    }
    // `subroutine s(order as orders)`: the catalog's checks hold inside the routine
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Header { params, .. } | StmtKind::Routine { params, .. } = &s.kind {
            for pr in params {
                if let Some(t) = &pr.ty {
                    if p.cat.is_some_and(|c| c.detail.contains_key(&t.to_ascii_lowercase())) {
                        p.vars.insert(pr.name.clone(), K::Record(t.to_ascii_lowercase()));
                    }
                }
            }
        }
    });
    // what a CATCH names is an error code (`catch record.invalid`), which keeps its dots: not a value and not a name
    let mut catch_spans: Vec<(usize, usize)> = Vec::new();
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Try { catches, .. } = &s.kind {
            for c in catches {
                for it in &c.items {
                    if let Item::Expr(e) = it {
                        catch_spans.push((e.span().start, e.span().end));
                    }
                }
            }
        }
    });
    p.skip = catch_spans;
    // a name not given a whole value anywhere, only members (`total.cost = 1`): the old dotted name
    let mut dotted_words: Vec<(Span, String, usize)> = Vec::new();
    walk_all_exprs(&program.body, &mut |_, e| {
        if p.skipped(e) {
            return;
        }
        if let Expr::Dot(b, name, args, _) = e {
            // `insert.sorted(list, x)`, `my.func(x)`: a dotted function name is the call of a name with a dot in it
            let (word_expr, word): (&Expr, Option<String>) = match args {
                Some(_) => (b, b.dotted_name().map(|d| format!("{}.{}", d, name))),
                None => (e, e.dotted_name()),
            };
            let mut root = word_expr;
            while let Expr::Dot(b2, ..) = root {
                root = b2;
            }
            if let (Expr::Name(n, nsp), Some(dn)) = (root, word) {
                if !p.root_bound(n, root) {
                    let end = if args.is_some() { b.span().end + 1 + name.len() } else { e.span().end };
                    let sp = Span { end, ..e.span() };
                    dotted_words.push((sp, dn, nsp.start));
                }
            }
        }
    });
    // the longest word of each start (the outermost chain) is the one named; a rename is ONE change: every place the name is
    // written gets the same fix (all the edits together), so the converter never renames one occurrence and leaves another
    let mut longest: BTreeMap<usize, usize> = BTreeMap::new();
    for (sp, _, start) in &dotted_words {
        let e = longest.entry(*start).or_insert(sp.end);
        *e = (*e).max(sp.end);
    }
    let outer: Vec<&(Span, String, usize)> = dotted_words.iter().filter(|(sp, _, start)| longest.get(start).is_none_or(|m| *m <= sp.end)).collect();
    let mut all_edits: BTreeMap<String, Vec<Edit>> = BTreeMap::new();
    for (sp, dn, _) in &outer {
        all_edits.entry(dn.clone()).or_default().push(Edit { start: sp.start, end: sp.end, replacement: dn.replace('.', "_") });
    }
    let all: BTreeMap<String, std::sync::Arc<[Edit]>> = all_edits.into_iter().map(|(k, v)| (k, v.into())).collect();
    for (sp, dn, _) in outer {
        let target = dn.replace('.', "_");
        let used = p.plain_assigned.contains(&target) || p.a.declared.contains(&target) || p.a.functions.contains(&target) || p.a.reads_all.contains(&target);
        let msg = format!(
            "{} has a dot in its name: the dot means only \"a member of\" (order.amount, session.user), so names are letters, digits and _ ; write {}; `wmv basic convert` rewrites it",
            dn.to_uppercase(),
            target
        );
        let fix = if used { None } else { Some(Fix { description: format!("write {}", target), edits: all.get(dn).cloned().unwrap_or_else(|| Vec::new().into()) }) };
        p.push(*sp, "B0207", msg, fix);
        if used {
            if let Some(d) = p.out.last_mut() {
                d.fix_declined = Some(format!("the name {} is already used in this program: choose the new name by hand", target.to_ascii_uppercase()));
            }
        }
    }
    walk_all_exprs(&program.body, &mut |_, e| {
        if !p.skipped(e) {
            p.check_expr(e)
        }
    });
    walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Assign { target, value, .. } = &s.kind {
            p.assign(target, value, s.span);
            if let Expr::Name(n, nsp) = target {
                p.name_taken(n, *nsp, true);
            }
        }
        // the variable a statement fills (`read parts from f, id`, `input parts`) is named like a catalog file as an assigned one is
        // (only the file case: a statement word as a target has always been read as the statement's own)
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if let Some(v) = tables::verb(verb) {
                for i in crate::analysis::target_indexes(v, items) {
                    if let Some(Item::Expr(Expr::Name(n, nsp))) = items.get(i) {
                        if !RESERVED_PROGRAM_NAMES.contains(&n.as_str()) {
                            p.name_taken(n, *nsp, true);
                        }
                    }
                }
            }
        }
        if let StmtKind::Block { verb, items, .. } = &s.kind {
            if verb == "for" {
                if let Some(v) = for_var(items) {
                    if let Some(Item::Expr(Expr::Name(_, nsp))) = items.iter().find(|i| matches!(i, Item::Expr(Expr::Name(..)))) {
                        p.name_taken(&v, *nsp, true);
                    }
                }
                // `for each order in orders`: the source names a catalog file when the program gives the name no value
                if let Some(parts) = each_parts(items) {
                    if p.a.unresolved_includes.is_empty() {
                        p.file_ref_check(parts.src, s.span);
                    }
                }
            }
        }
        if let StmtKind::Const { name, .. } | StmtKind::Enum { name, .. } = &s.kind {
            p.name_taken(name, s.span, false);
        }
        if let StmtKind::Routine { name, .. } | StmtKind::Header { name, .. } = &s.kind {
            if !name.is_empty() {
                p.name_taken(name, s.span, false);
            }
        }
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb == "delete" {
                if let Some(Item::Expr(e @ Expr::Name(..))) = items.first() {
                    p.file_ref_check(e, s.span);
                }
            }
        }
        // `add order.lines, { prodct: 'pen' }`: the keys are the group's columns
        if let StmtKind::Generic { verb, items, .. } = &s.kind {
            if verb == "add" {
                let ex: Vec<&Expr> = items.iter().filter_map(|i| if let Item::Expr(e) = i { Some(e) } else { None }).collect();
                if let [t, Expr::CollLit(entries, _)] = ex.as_slice() {
                    p.check_row_keys(t, entries);
                }
            }
        }
    });
    p.out
}

impl<'a> Pass<'a> {
    fn check_row_keys(&mut self, target: &Expr, entries: &[(String, Expr)]) {
        let K::Rows(f, g) = self.kind(target) else { return };
        let Some(d) = self.detail(&f) else { return };
        let cols: Vec<String> = d.groups.get(&g).map(|x| x.1.clone()).unwrap_or_default();
        for (k, v) in entries {
            if !cols.iter().any(|c| c.eq_ignore_ascii_case(k)) {
                let hint = near(k, &cols);
                let msg = match &hint {
                    Some(h) => format!("{} has no column {} (did you mean {}?)", d.groups.get(&g).map(|x| x.0.clone()).unwrap_or(g.clone()), k, h),
                    None => format!("{} has no column {}", d.groups.get(&g).map(|x| x.0.clone()).unwrap_or(g.clone()), k),
                };
                self.push(v.span(), "B0222", msg, None);
            }
        }
    }

    /// A variable, constant, enum, routine or module named like a catalog file, or like a reserved program name.
    fn name_taken(&mut self, n: &str, sp: Span, variable: bool) {
        if RESERVED_PROGRAM_NAMES.contains(&n) {
            // a variable gains `_` everywhere it is written (the converter's rename)
            let fix = if variable { self.rename_fix(n, &format!("{}_", n)) } else { None };
            self.push(
                sp,
                "B0229",
                format!("{} is reserved: it is a word of the language ({}); choose another name for this one", n, if matches!(n, "session" | "term" | "form" | "catalog") { "a built-in object" } else { "a statement word" }),
                fix,
            );
            return;
        }
        if let Some(cat) = self.cat {
            if let Some(d) = cat.detail.get(&n.to_ascii_lowercase()) {
                // a variable named like a file is `NAME_rec` everywhere
                let fix = if variable { self.rename_fix(n, &format!("{}_rec", n)) } else { None };
                self.push(
                    sp,
                    "B0228",
                    format!("{} is the name of the catalog file {}: a program's name cannot be a file's (the file stays reachable as catalog.{}); choose another name", n, d.name, n),
                    fix,
                );
            }
        }
    }
}
