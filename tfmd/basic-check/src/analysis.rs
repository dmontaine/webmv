// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Name binding: which names a program assigns, reads, declares and equates; its labels and their
//! references; its calls; and what its `$include` records contribute (resolved from the project).

use crate::calls::{named_arg, program_sig, Sig};
use crate::project::Project;
use basic_syntax::tables::{self, FUNCTIONS};
use basic_syntax::walk::walk_expr;
use basic_syntax::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct LabelDef {
    pub scope: usize,
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CallRef {
    pub name: String,
    pub args: Vec<Expr>,
    pub span: Span,
}

#[derive(Default)]
pub struct Analysis {
    pub assigned: BTreeMap<String, Span>,
    pub assigned_here: BTreeMap<String, Span>,
    /// Names assigned by a statement (parameters excluded), in the file or its includes.
    pub stmt_assigned: BTreeSet<String>,
    pub declared: BTreeSet<String>,
    pub matrices: BTreeSet<String>,
    pub params: BTreeSet<String>,
    /// Equate and `$define` names (value expression when it is one).
    pub equates: BTreeMap<String, Option<Expr>>,
    pub functions: BTreeSet<String>,
    /// Reads in the analysed file (first occurrence kept per name later).
    pub reads: Vec<(String, Span)>,
    pub reads_all: BTreeSet<String>,
    pub labels: Vec<LabelDef>,
    pub label_refs: Vec<(usize, String, Span)>,
    pub unresolved_includes: Vec<(String, Span)>,
    /// The `safe` functions of the modules this file uses that are not safe: (module, function in lower case, what is wrong, the old
    /// rules of before df50 refused it too).
    pub unsafe_uses: Vec<(String, String, String, bool)>,
    pub include_depth_errors: Vec<Span>,
    pub include_files: Vec<PathBuf>,
    pub has_file_stmt: bool,
    pub has_dict: bool,
    /// Function-or-matrix references `name(...)`.
    pub fn_refs: Vec<(String, Span)>,
    /// `call name(args)` statements.
    pub calls: Vec<CallRef>,
    /// The LOCAL SUBROUTINEs and LOCAL FUNCTIONs of the file with their parameters.
    pub routines: BTreeMap<String, Sig>,
    /// Programs of the project already read for their signature.
    pub sig_cache: BTreeMap<String, Option<Sig>>,
    /// Names declared by `CONST` and `ENUM` (`enum.member`), which cannot be assigned.
    pub consts: BTreeSet<String>,
    /// Names declared by `$define` (here or in an include): constants the program declares, which cannot be assigned (B0170).
    pub defines: BTreeSet<String>,
    /// Names given a whole value (a plain name assigned), as against a member set (`order.status = x`, which assigns the dotted word).
    pub whole_assigned: BTreeSet<String>,
    /// Names bound inside brackets by `count(line in ...)` / `sum(x for line in ...)`: they live only there.
    pub bindings: BTreeSet<String>,
    /// Where (byte offset) a bare name stands as the collection of a loop or of a bracket form (`for each o in orders`,
    /// `select(o in orders where ...)`): a catalog file when the program never gives the name a value, not a variable read.
    pub file_src_spans: BTreeSet<usize>,
    /// The routines and constants the used modules define (under the names they have in the program), with the module that defined them.
    pub module_defs: BTreeMap<String, String>,
    /// A name two used modules define: (the name, the first module, the second module, the `use` of the second).
    pub module_clashes: Vec<(String, String, String, Span)>,
    scope_counter: usize,
}

struct Walker<'a> {
    a: &'a mut Analysis,
    project: &'a Project,
    dir: Option<PathBuf>,
    in_include: bool,
    /// The `$include` statement of the checked file that led here.
    origin: Option<Span>,
    depth: usize,
    visiting: &'a mut Vec<PathBuf>,
}

/// Analyse a parsed file.  `file` is its path when it has one (for resolving relative includes).
pub fn analyze(program: &Program, file: Option<&Path>, project: &Project) -> Analysis {
    let mut a = Analysis::default();
    // the LOCAL routines first: a call may come before the routine it names
    walk::walk_stmts(&program.body, &mut |s| {
        if let StmtKind::Routine { prefix, kind, name, params, flags, .. } = &s.kind {
            if !name.is_empty() && matches!(kind.as_str(), "subroutine" | "function") && !prefix.iter().any(|p| p == "public" || p == "private") {
                a.routines.insert(name.clone(), Sig { params: params.clone(), var_args: flags.iter().any(|f| f == "var.args"), local: true, is_function: kind == "function" });
            }
        }
    });
    let mut visiting: Vec<PathBuf> = Vec::new();
    if let Some(f) = file {
        visiting.push(f.to_path_buf());
    }
    {
        let mut w = Walker { a: &mut a, project, dir: file.and_then(|f| f.parent().map(|p| p.to_path_buf())), in_include: false, origin: None, depth: 0, visiting: &mut visiting };
        w.block(&program.body, 0);
    }
    a
}

pub fn root_name(e: &Expr) -> Option<&str> {
    match e {
        Expr::Name(n, _) => Some(n),
        Expr::Call(n, _, _) => Some(n),
        Expr::Field(b, ..) | Expr::Substr(b, ..) | Expr::Coll(b, ..) | Expr::Member(b, ..) | Expr::Arrow(b, ..) | Expr::Dot(b, ..) => root_name(b),
        Expr::Paren(x, _) => root_name(x),
        _ => None,
    }
}

/// Indexes of the expression items that a statement assigns, from the verb's target table.
pub fn target_indexes(verb: &tables::Verb, items: &[Item]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for spec in verb.targets.split(' ').filter(|s| !s.is_empty()) {
        if spec == "first" {
            if let Some(i) = items.iter().position(|i| matches!(i, Item::Expr(_))) {
                out.insert(i);
            }
        } else if spec == "all" {
            for (i, it) in items.iter().enumerate() {
                if matches!(it, Item::Expr(_)) {
                    out.insert(i);
                }
            }
        } else if let Some(kw) = spec.strip_prefix("after:") {
            if let Some(k) = items.iter().position(|i| matches!(i, Item::Kw(w) if w == kw)) {
                if let Some(off) = items[k + 1..].iter().position(|i| matches!(i, Item::Expr(_))) {
                    out.insert(k + 1 + off);
                }
            }
        } else if let Some(kw) = spec.strip_prefix("until:") {
            let end = items.iter().position(|i| matches!(i, Item::Kw(w) if w == kw)).unwrap_or(items.len());
            for (i, it) in items[..end].iter().enumerate() {
                if matches!(it, Item::Expr(_)) {
                    out.insert(i);
                }
            }
        }
    }
    out
}

impl<'a> Walker<'a> {
    fn note_assigned(&mut self, name: &str, span: Span) {
        if !name.contains('.') {
            self.a.whole_assigned.insert(name.to_string());
        }
        self.a.stmt_assigned.insert(name.to_string());
        self.a.assigned.entry(name.to_string()).or_insert(span);
        if !self.in_include {
            self.a.assigned_here.entry(name.to_string()).or_insert(span);
        }
    }

    fn note_read(&mut self, name: &str, span: Span) {
        self.a.reads_all.insert(name.to_string());
        if !self.in_include {
            self.a.reads.push((name.to_string(), span));
        }
    }

    /// The signature of the program `name` of the project (read once).
    fn ext_sig(&mut self, name: &str) -> Option<Sig> {
        if !self.a.sig_cache.contains_key(name) {
            let s = program_sig(self.project, self.dir.as_deref(), name);
            self.a.sig_cache.insert(name.to_string(), s);
        }
        self.a.sig_cache.get(name).cloned().flatten()
    }

    /// The signature a call of `name` binds to: a LOCAL routine of the file, else a program of the project.
    fn any_sig(&mut self, name: &str) -> Option<Sig> {
        if let Some(s) = self.a.routines.get(name) {
            return Some(s.clone());
        }
        self.ext_sig(name)
    }

    /// An expression in a reading position.
    fn reads(&mut self, e: &Expr) {
        // the labels of named arguments (`ship('A1', insured = @true)`) are parameter names, not reads
        let mut cands: Vec<(String, Vec<Expr>)> = Vec::new();
        walk_expr(e, &mut |x| {
            if let Expr::Call(n, args, _) = x {
                if !n.starts_with('@') && args.iter().any(|a| matches!(a, Expr::Binary(BinOp::Eq, l, _, _) if matches!(&**l, Expr::Name(..)))) {
                    cands.push((n.clone(), args.clone()));
                }
            }
        });
        let mut skip: Vec<usize> = Vec::new();
        for (n, args) in &cands {
            // format(x, 'money', decimals = 2) and format(x, mask = 'R2'): the labels are not reads
            if (n == "format" || n == "parse") && self.any_sig(n).is_none() {
                for a in args.iter().skip(1) {
                    if let Expr::Binary(BinOp::Eq, l, _, _) = a {
                        if let Expr::Name(label, sp) = &**l {
                            // an unknown option is reported by B0200, not as a variable read but never assigned
                            if n == "format" || basic_syntax::tables::PARSE_OPTIONS.contains(&label.as_str()) {
                                skip.push(sp.start);
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(sig) = self.any_sig(n) {
                for a in args {
                    if let Some((_, sp, _)) = named_arg(a, &sig.params) {
                        skip.push(sp.start);
                    }
                }
            }
        }
        // DF-49 (R14): a plain variable handed to a `byref` parameter of a function is given its value by the call, as `call` does for a
        // subroutine: it is assigned there, not "read but never assigned" (`ok = parse_line(line, out)`)
        let mut fn_calls: Vec<(String, Vec<Expr>)> = Vec::new();
        walk_expr(e, &mut |x| {
            if let Expr::Call(n, args, _) = x {
                if !n.starts_with('@') && !args.is_empty() {
                    fn_calls.push((n.clone(), args.clone()));
                }
            }
        });
        let mut handed: Vec<Expr> = Vec::new();
        for (n, args) in &fn_calls {
            // a built-in function (and a matrix) takes no `byref`: no search of the project for it
            if !self.a.routines.contains_key(n) && (FUNCTIONS.contains(&n.as_str()) || COLLECTION_FUNCTIONS.contains(&n.as_str()) || self.a.matrices.contains(n) || self.a.declared.contains(n)) {
                continue;
            }
            let Some(sig) = self.any_sig(n) else { continue };
            if !sig.is_function {
                continue;
            }
            for (i, a) in args.iter().enumerate() {
                let (p, val) = match named_arg(a, &sig.params) {
                    Some((label, _, val)) => (sig.params.iter().find(|p| p.name == label), val),
                    None => (sig.params.get(i), a),
                };
                if let (Some(p), Expr::Name(..)) = (p, val) {
                    if p.by.as_deref() == Some("byref") {
                        handed.push(val.clone());
                    }
                }
            }
        }
        for h in &handed {
            self.target(h);
        }
        let mut names: Vec<(String, Span)> = Vec::new();
        let mut fns: Vec<(String, Span)> = Vec::new();
        // `status.paid`: a member of an enum is one constant, not a read of `status`
        let enum_members: Vec<(usize, String)> = {
            let mut v = Vec::new();
            walk_expr(e, &mut |x| {
                if let Expr::Dot(..) = x {
                    if let Some(dn) = x.dotted_name() {
                        if self.a.equates.contains_key(&dn) {
                            v.push((x.span().start, dn));
                        }
                    }
                }
            });
            v
        };
        // `read(orders, id)`, `has(orders, id)`, `new(orders)`: the first argument names a catalog file, not a variable
        let mut file_args: Vec<usize> = Vec::new();
        walk_expr(e, &mut |x| {
            if let Expr::Call(n, args, _) = x {
                if matches!((n.as_str(), args.len()), ("read" | "read_or_new" | "has" | "exists", 2) | ("new", 1)) {
                    if let Some(Expr::Name(_, s)) = args.first() {
                        file_args.push(s.start);
                    }
                }
            }
        });
        walk_expr(e, &mut |x| match x {
            Expr::Over { var, coll, .. } => {
                self.a.bindings.insert(var.clone());
                if let Expr::Name(_, s) = &**coll {
                    self.a.file_src_spans.insert(s.start);
                }
            }
            Expr::Name(n, s) => {
                if file_args.contains(&s.start) {
                    self.a.reads_all.insert(n.clone());
                } else if !skip.contains(&s.start) && !enum_members.iter().any(|(st, _)| *st == s.start) {
                    names.push((n.clone(), *s))
                }
            }
            Expr::Member(_, n, _, s) => fns.push((n.clone(), *s)),
            Expr::Mat(n, s) => names.push((n.clone(), *s)),
            Expr::Call(n, _, s) => {
                if let Some(var) = n.strip_prefix('@') {
                    names.push((var.to_string(), *s));
                } else {
                    fns.push((n.clone(), *s));
                }
            }
            _ => {}
        });
        for (n, s) in names {
            self.note_read(&n, s);
        }
        for (n, s) in fns {
            self.a.reads_all.insert(n.clone());
            if !self.in_include {
                self.a.fn_refs.push((n, s));
            }
        }
    }

    /// An expression in an assigning position: the root is assigned, the subscripts are read.
    fn target(&mut self, e: &Expr) {
        match e {
            Expr::Name(n, s) => self.note_assigned(n, *s),
            Expr::Call(n, args, s) => {
                self.note_assigned(n, *s);
                self.a.matrices.insert(n.clone());
                for x in args {
                    self.reads(x);
                }
            }
            Expr::Field(b, args, _) | Expr::Substr(b, args, _) | Expr::Coll(b, args, _) => {
                self.target(b);
                for x in args {
                    self.reads(x);
                }
            }
            // `order.status = x` sets a member of the value `order` holds: `order` is bound (it may be read), and the dotted word is the
            // thing assigned, as a dotted name of an old program was (`list.var = ''`)
            Expr::Dot(b, _, _, _) => {
                if let Some(dn) = e.dotted_name() {
                    if let Some(root) = root_name(b) {
                        self.a.assigned.entry(root.to_string()).or_insert(e.span());
                        self.a.stmt_assigned.insert(root.to_string());
                    }
                    self.note_assigned(&dn, e.span());
                } else {
                    self.target(b)
                }
            }
            Expr::Member(b, _, args, _) | Expr::Arrow(b, _, args, _) => {
                self.reads(b);
                if let Some(args) = args {
                    for x in args {
                        self.reads(x);
                    }
                }
            }
            Expr::Catalog { rec, .. } => self.target(rec),
            Expr::Paren(x, _) => self.target(x),
            other => self.reads(other),
        }
    }

    fn label_ref(&mut self, e: &Expr, scope: usize) {
        match e {
            Expr::Name(n, s) => {
                if !self.in_include {
                    self.a.label_refs.push((scope, n.clone(), *s));
                }
            }
            Expr::Num(n, s) => {
                if !self.in_include {
                    self.a.label_refs.push((scope, n.clone(), *s));
                }
            }
            Expr::Call(_, args, _) => {
                // a local subroutine or function call written with arguments
                for x in args {
                    self.reads(x);
                }
            }
            other => self.reads(other),
        }
    }

    fn block(&mut self, stmts: &[Stmt], scope: usize) {
        for s in stmts {
            self.stmt(s, scope);
        }
    }

    fn include(&mut self, args: &str, span: Span) {
        self.include_as(args, &[], span);
    }

    /// `use module (name as other)`: `aliases` are the names the program gives the module's routines and constants.
    fn include_as(&mut self, args: &str, aliases: &[(String, String)], span: Span) {
        let origin = self.origin.unwrap_or(span);
        if self.depth >= 10 {
            self.a.include_depth_errors.push(origin);
            return;
        }
        match self.project.module_source(self.dir.as_deref(), args) {
            None => {
                if !self.in_include {
                    self.a.unresolved_includes.push((args.to_string(), span));
                }
            }
            Some((path, text)) => {
                if self.visiting.contains(&path) {
                    self.a.include_depth_errors.push(origin);
                    return;
                }
                // the module's names are the ones the program gives them (`use pricing (with_vat as list_with_vat)`)
                let text = basic_syntax::lexer::rename_names(&text, aliases);
                let parsed = parse(&text);
                // what this module defines, against what the modules used before it define
                if !self.in_include {
                    for (f, _, m, old) in crate::safefn::module_hits(&parsed, self.project, path.parent()) {
                        self.a.unsafe_uses.push((args.to_string(), f, m, old));
                    }
                    let mut defs: Vec<String> = Vec::new();
                    for st in &parsed.program.body {
                        match &st.kind {
                            StmtKind::Routine { kind, name, params, flags, .. } if !name.is_empty() && matches!(kind.as_str(), "function" | "subroutine") => {
                                self.a.functions.insert(name.clone());
                                self.a.routines.entry(name.clone()).or_insert(Sig { params: params.clone(), var_args: flags.iter().any(|f| f == "var.args"), local: true, is_function: kind == "function" });
                                defs.push(name.clone());
                            }
                            StmtKind::Header { kind, name, .. } if !name.is_empty() && matches!(kind.as_str(), "function" | "subroutine") => defs.push(name.clone()),
                            StmtKind::Const { name, .. } => defs.push(name.clone()),
                            StmtKind::Enum { name, .. } => defs.push(name.clone()),
                            _ => {}
                        }
                    }
                    for d in defs {
                        match self.a.module_defs.get(&d) {
                            Some(prev) if prev != args => self.a.module_clashes.push((d, prev.clone(), args.to_string(), span)),
                            Some(_) => {}
                            None => {
                                self.a.module_defs.insert(d, args.to_string());
                            }
                        }
                    }
                }
                // a module written as a `function name(...)` or `subroutine name(...)` file brings that routine in as a local one
                for st in &parsed.program.body {
                    if let StmtKind::Header { kind, name, params, flags } = &st.kind {
                        if !name.is_empty() && matches!(kind.as_str(), "function" | "subroutine") {
                            self.a.routines.entry(name.clone()).or_insert(Sig { params: params.clone(), var_args: flags.iter().any(|f| f == "var.args"), local: true, is_function: kind == "function" });
                        }
                    }
                }
                self.a.include_files.push(path.clone());
                self.visiting.push(path.clone());
                let saved_dir = self.dir.clone();
                let saved_in = self.in_include;
                self.dir = path.parent().map(|p| p.to_path_buf());
                self.in_include = true;
                let saved_origin = self.origin;
                self.origin = Some(origin);
                self.depth += 1;
                self.block(&parsed.program.body, 0);
                self.depth -= 1;
                self.origin = saved_origin;
                self.in_include = saved_in;
                self.dir = saved_dir;
                self.visiting.pop();
            }
        }
    }

    fn stmt(&mut self, s: &Stmt, scope: usize) {
        match &s.kind {
            StmtKind::Comment { .. } | StmtKind::Error { .. } => {}
            StmtKind::Label(l) => {
                self.a.labels.push(LabelDef { scope, name: l.clone(), span: s.span });
            }
            StmtKind::Directive { name, args } => match name.as_str() {
                "include" => self.include(args, s.span),
                "define" => {
                    if let Some(w) = args.split_whitespace().next() {
                        self.a.equates.insert(w.to_ascii_lowercase(), None);
                        self.a.defines.insert(w.to_ascii_lowercase());
                    }
                }
                "dict" => self.a.has_dict = true,
                _ => {}
            },
            StmtKind::Assign { target, op, value } => {
                self.target(target);
                if op != "=" {
                    if let Some(n) = root_name(target) {
                        self.note_read(n, target.span());
                    }
                }
                self.reads(value);
            }
            StmtKind::ExprStmt(e) => self.reads(e),
            // `use name`: the module's procedures and constants, found where an include is
            StmtKind::Generic { verb, items, .. } if verb == "use" => {
                if let Some(Item::Expr(Expr::Name(m, _))) = items.first() {
                    // `use pricing (with_vat as list_with_vat)`: the pairs after the module's name
                    let mut aliases: Vec<(String, String)> = Vec::new();
                    let rest: Vec<&Item> = items[1..].iter().filter(|i| !matches!(i, Item::Comma)).collect();
                    for w in rest.chunks(3) {
                        if let [Item::Expr(Expr::Name(a, _)), Item::Kw(k), Item::Expr(Expr::Name(b, _))] = w {
                            if k == "as" {
                                aliases.push((a.clone(), b.clone()));
                            }
                        }
                    }
                    self.include_as(m, &aliases, s.span);
                }
            }
            StmtKind::Generic { verb, items, clauses } => {
                // `read x from orders, id`, `write x to orders, id`, `delete orders, id`: a bare name the program never gives a value is a catalog file
                if let Some(Item::Expr(Expr::Name(_, sp))) = crate::oldforms::slot(verb, items).and_then(|i| items.get(i)) {
                    self.a.file_src_spans.insert(sp.start);
                }
                self.generic(verb, items, scope, s.span);
                for c in clauses {
                    self.block(&c.body, scope);
                }
            }
            StmtKind::Block { verb, items, body, closer } => {
                match verb.as_str() {
                    "for" => {
                        if matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
                            // `for each v in s` assigns v; `for each key, value in c` assigns both
                            let in_pos = items.iter().position(|i| matches!(i, Item::Kw(k) if k == "in")).unwrap_or(0);
                            for (i, it) in items.iter().enumerate() {
                                if let Item::Expr(e) = it {
                                    if i == 1 || (i > 1 && i < in_pos) {
                                        self.target(e);
                                    } else {
                                        if i == in_pos + 1 {
                                            if let Expr::Name(_, s) = e {
                                                self.a.file_src_spans.insert(s.start);
                                            }
                                        }
                                        self.reads(e);
                                    }
                                }
                            }
                        } else {
                            for (i, it) in items.iter().enumerate() {
                                if let Item::Expr(e) = it {
                                    if i == 0 {
                                        if let Expr::Binary(BinOp::Eq, l, r, _) = e {
                                            self.target(l);
                                            self.reads(r);
                                        } else {
                                            self.reads(e);
                                        }
                                    } else {
                                        self.reads(e);
                                    }
                                }
                            }
                        }
                        let _ = closer;
                    }
                    "class" => {}
                    _ => {
                        for it in items {
                            if let Item::Expr(e) = it {
                                self.reads(e);
                            }
                        }
                    }
                }
                let inner = if verb == "class" { self.new_scope() } else { scope };
                self.block(body, inner);
            }
            StmtKind::Case { subject, leading, arms } => {
                if let Some(sub) = subject {
                    self.reads(sub);
                }
                self.block(leading, scope);
                for a in arms {
                    for t in &a.tests {
                        match t {
                            CaseTest::Bool(e) | CaseTest::Value(e) | CaseTest::Is(_, e) => self.reads(e),
                            CaseTest::Range(x, y) => {
                                self.reads(x);
                                self.reads(y);
                            }
                            CaseTest::Else => {}
                        }
                    }
                    self.block(&a.body, scope);
                }
            }
            StmtKind::Try { body, catches, finally } => {
                self.block(body, scope);
                for c in catches {
                    // `catch ... as err`: the caught error is a value the clause gives a name
                    if let Some(v) = c.var() {
                        self.a.declared.insert(v.to_string());
                        self.note_assigned(v, s.span);
                    }
                    self.block(&c.body, scope);
                }
                if let Some(f) = finally {
                    self.block(f, scope);
                }
            }
            StmtKind::Local { decls } => {
                for d in decls {
                    self.a.declared.insert(d.name.clone());
                    self.note_assigned(&d.name, s.span);
                    if let Some(i) = &d.init {
                        self.reads(i);
                    }
                }
            }
            StmtKind::Const { name, value } => {
                self.reads(value);
                self.a.equates.insert(name.clone(), Some(value.clone()));
                self.a.consts.insert(name.clone());
            }
            StmtKind::Enum { name, members, .. } => {
                for m in members {
                    let full = format!("{}.{}", name, m.name);
                    self.a.equates.insert(full.clone(), None);
                    self.a.consts.insert(full);
                    if let Some(v) = &m.value {
                        self.reads(v);
                    }
                }
            }
            StmtKind::Header { params, .. } => {
                for p in params {
                    self.param(p, s.span);
                }
            }
            StmtKind::Routine { kind, name, params, body, .. } => {
                if kind == "function" && !name.is_empty() {
                    self.a.functions.insert(name.clone());
                }
                if !name.is_empty() {
                    self.a.functions.insert(name.clone());
                }
                let inner = self.new_scope();
                for p in params {
                    self.param(p, s.span);
                }
                self.block(body, inner);
            }
            StmtKind::Common { vars, .. } => {
                for v in vars {
                    match v {
                        Expr::Name(n, sp) => {
                            self.a.declared.insert(n.clone());
                            self.note_assigned(n, *sp);
                        }
                        Expr::Call(n, args, sp) => {
                            self.a.declared.insert(n.clone());
                            self.a.matrices.insert(n.clone());
                            self.note_assigned(n, *sp);
                            for x in args {
                                self.reads(x);
                            }
                        }
                        other => self.reads(other),
                    }
                }
            }
        }
    }

    fn new_scope(&mut self) -> usize {
        self.a.scope_counter += 1;
        self.a.scope_counter
    }

    fn param(&mut self, p: &Param, span: Span) {
        self.a.declared.insert(p.name.clone());
        self.a.params.insert(p.name.clone());
        self.a.assigned.entry(p.name.clone()).or_insert(span);
        if !self.in_include {
            self.a.assigned_here.entry(p.name.clone()).or_insert(span);
        }
        if p.is_mat {
            self.a.matrices.insert(p.name.clone());
        }
        if let Some(d) = &p.default {
            self.reads(d);
        }
    }

    fn generic(&mut self, verb: &str, items: &[Item], scope: usize, span: Span) {
        let info = tables::verb(verb);
        match verb {
            // `delete orders, id`: the first name is a catalog file, as in `read(orders, id)`
            "delete" if matches!(items, [Item::Expr(Expr::Name(..)), Item::Comma, Item::Expr(_)]) => {
                if let [Item::Expr(Expr::Name(n, _)), Item::Comma, Item::Expr(id)] = items {
                    self.a.reads_all.insert(n.clone());
                    self.reads(id);
                }
                return;
            }
            "gosub" if matches!(items.first(), Some(Item::Expr(Expr::Call(..)))) => {
                // a local subroutine: its arguments go by reference
                if let Some(Item::Expr(Expr::Call(gname, args, _))) = items.first() {
                    let sig = self.a.routines.get(gname).cloned();
                    for x in args {
                        let x = match sig.as_ref().and_then(|sg| named_arg(x, &sg.params)) {
                            Some((_, _, val)) => val,
                            None => x,
                        };
                        match x {
                            Expr::Name(n, sp) => {
                                self.target(x);
                                self.note_read(n, *sp);
                            }
                            other => self.reads(other),
                        }
                    }
                }
                return;
            }
            "goto" | "gosub" => {
                for it in items {
                    if let Item::Expr(e) = it {
                        self.label_ref(e, scope);
                    }
                }
                return;
            }
            "on" | "inputtrap" => {
                let mut after = false;
                for it in items {
                    match it {
                        Item::Kw(k) if k == "goto" || k == "gosub" => after = true,
                        Item::Expr(e) => {
                            if after {
                                self.label_ref(e, scope);
                            } else {
                                self.reads(e);
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            "return" => {
                let mut after = false;
                for it in items {
                    match it {
                        Item::Kw(k) if k == "to" => after = true,
                        Item::Expr(e) => {
                            if after {
                                self.label_ref(e, scope);
                            } else {
                                self.reads(e);
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            "call" => {
                if let Some(Item::Expr(e)) = items.first() {
                    match e {
                        Expr::Call(name, args, sp) => {
                            let local = self.a.routines.contains_key(name);
                            if let Some(var) = name.strip_prefix('@') {
                                self.note_read(var, *sp);
                            } else if !self.in_include && !local {
                                self.a.calls.push(CallRef { name: name.clone(), args: args.clone(), span: span });
                            }
                            // arguments go by reference: a plain variable may be assigned by the callee
                            let sig = if name.starts_with('@') {
                                None
                            } else if local {
                                self.a.routines.get(name).cloned()
                            } else {
                                self.ext_sig(name)
                            };
                            for x in args {
                                let x = match sig.as_ref().and_then(|sg| named_arg(x, &sg.params)) {
                                    Some((_, _, val)) => val,
                                    None => x,
                                };
                                match x {
                                    Expr::Name(n, sp) => {
                                        self.target(x);
                                        self.note_read(n, *sp);
                                    }
                                    other => self.reads(other),
                                }
                            }
                        }
                        // CALL name with no argument list
                        Expr::Name(name, _) => {
                            if !self.in_include && !self.a.routines.contains_key(name) {
                                self.a.calls.push(CallRef { name: name.clone(), args: Vec::new(), span: span });
                            }
                        }
                        other => self.reads(other),
                    }
                }
                for it in items.iter().skip(1) {
                    if let Item::Expr(e) = it {
                        self.reads(e);
                    }
                }
                return;
            }
            "equate" => {
                let mut name: Option<String> = None;
                let mut after_to = false;
                for it in items {
                    match it {
                        Item::Expr(Expr::Name(n, _)) if !after_to && name.is_none() => name = Some(n.clone()),
                        Item::Kw(k) if k == "to" => after_to = true,
                        Item::Expr(e) if after_to => {
                            if let Some(n) = name.take() {
                                self.reads(e);
                                self.a.equates.insert(n, Some(e.clone()));
                            }
                            after_to = false;
                        }
                        Item::Comma => {
                            name = None;
                            after_to = false;
                        }
                        _ => {}
                    }
                }
                return;
            }
            "dim" | "redim" => {
                for it in items {
                    if let Item::Expr(e) = it {
                        match e {
                            Expr::Call(n, args, _) => {
                                self.a.declared.insert(n.clone());
                                self.a.matrices.insert(n.clone());
                                for x in args {
                                    self.reads(x);
                                }
                            }
                            Expr::Name(n, _) => {
                                self.a.declared.insert(n.clone());
                            }
                            other => self.reads(other),
                        }
                    }
                }
                return;
            }
            "deffun" => {
                if let Some(Item::Expr(Expr::Call(n, _, _))) = items.first() {
                    self.a.functions.insert(n.clone());
                }
                return;
            }
            "file" => {
                self.a.has_file_stmt = true;
                for it in items {
                    if let Item::Expr(Expr::Name(n, _)) = it {
                        self.a.declared.insert(n.clone());
                    }
                }
                return;
            }
            "private" | "public" | "restricted" => {
                for it in items {
                    if let Item::Expr(e) = it {
                        let inner = if let Expr::Binary(BinOp::Eq, l, r, _) = e {
                            self.reads(r);
                            &**l
                        } else {
                            e
                        };
                        match inner {
                            Expr::Name(n, sp) => {
                                self.a.declared.insert(n.clone());
                                self.note_assigned(n, *sp);
                            }
                            Expr::Call(n, _, sp) => {
                                self.a.declared.insert(n.clone());
                                self.a.matrices.insert(n.clone());
                                self.note_assigned(n, *sp);
                            }
                            other => self.reads(other),
                        }
                    }
                }
                return;
            }
            "screen" => {
                // the dialogue verb and the clause words are keywords; every other item is an
                // expression that is read, and the RETURNING target is an assignment
                let targets = info.map(|v| target_indexes(v, items)).unwrap_or_default();
                for (i, it) in items.iter().enumerate() {
                    if let Item::Expr(e) = it {
                        if targets.contains(&i) {
                            self.target(e);
                        } else {
                            self.reads(e);
                        }
                    }
                }
                return;
            }
            "mat" => {
                for it in items {
                    if let Item::Expr(e) = it {
                        if let Expr::Binary(BinOp::Eq, l, r, _) = e {
                            if let Expr::Name(n, sp) = &**l {
                                self.note_assigned(n, *sp);
                                self.a.matrices.insert(n.clone());
                            } else {
                                self.reads(l);
                            }
                            self.reads(r);
                        } else {
                            self.reads(e);
                        }
                    }
                }
                return;
            }
            "input" | "inputfield" => {
                for (i, it) in items.iter().enumerate() {
                    if let Item::Expr(e) = it {
                        match e {
                            Expr::Name(n, sp) if i == 0 => self.note_assigned(n, *sp),
                            Expr::AtCall(..) => self.reads(e),
                            Expr::Binary(BinOp::Cat, l, r, _) => {
                                self.reads(l);
                                if let Expr::Name(n, sp) = &**r {
                                    self.note_assigned(n, *sp);
                                } else {
                                    self.reads(r);
                                }
                            }
                            other => self.reads(other),
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        let targets = info.map(|v| target_indexes(v, items)).unwrap_or_default();
        // `execute '...:limit' using limit = lim`: the name before `=` names the sentence's parameter, it is not a read
        let mut after_using = false;
        for (i, it) in items.iter().enumerate() {
            match it {
                Item::Kw(k) if verb == "execute" => after_using = k == "using" || k == "with",
                Item::Expr(Expr::Binary(BinOp::Eq, l, r, _)) if verb == "execute" && after_using && !targets.contains(&i) && matches!(&**l, Expr::Name(..)) => self.reads(r),
                Item::Expr(e) => {
                    if targets.contains(&i) {
                        self.target(e);
                    } else {
                        self.reads(e);
                    }
                }
                Item::Stmt(s) => self.stmt(s, scope),
                _ => {}
            }
        }
    }
}

/// Root names assigned by statements of `stmts` (and everything nested in them).
/// The plain names the program knows to hold a LIST: every whole-value assignment to the name is a list written out (`[a, b]`,
/// `[]`) or made by `split`, `select` or `keys`, and no parameter, loop or other statement gives the name a value.  `l[2]` on such
/// a name is the second element (a position), not the removed substring of text (names row 12, 30 Nov 2026).
pub fn list_names(stmts: &[Stmt]) -> BTreeSet<String> {
    let mut all_lists: BTreeMap<String, bool> = BTreeMap::new();
    let mut other: BTreeSet<String> = BTreeSet::new();
    walk::walk_stmts(stmts, &mut |s| match &s.kind {
        StmtKind::Assign { target: Expr::Name(n, _), op, value } => {
            let list = op == "=" && (matches!(value, Expr::ListLit(..)) || matches!(value, Expr::Call(f, _, _) if matches!(f.as_str(), "split" | "select" | "keys")));
            let e = all_lists.entry(n.clone()).or_insert(true);
            *e = *e && list;
        }
        // (`add` / `remove` change the list a name holds; they do not give the name another kind of value)
        StmtKind::Generic { verb, items, .. } if verb != "add" && verb != "remove" => {
            if let Some(v) = tables::verb(verb) {
                for i in target_indexes(v, items) {
                    if let Item::Expr(Expr::Name(n, _)) = &items[i] {
                        other.insert(n.clone());
                    }
                }
            }
        }
        StmtKind::Block { verb, items, .. } if verb == "for" => {
            if let Some(v) = for_var(items) {
                other.insert(v);
            }
        }
        StmtKind::Header { params, .. } | StmtKind::Routine { params, .. } => {
            for p in params {
                other.insert(p.name.clone());
            }
        }
        _ => {}
    });
    let mut out: BTreeSet<String> = all_lists.into_iter().filter(|(n, l)| *l && !other.contains(n)).map(|(n, _)| n).collect();
    // the function a formula is (`formula.rs`): the parameters it makes for a list field or a group are named `cfl_...`, and hold lists
    walk::walk_stmts(stmts, &mut |s| {
        if let StmtKind::Routine { name, params, .. } | StmtKind::Header { name, params, .. } = &s.kind {
            if name.eq_ignore_ascii_case("cf_expression") {
                out.extend(params.iter().filter(|p| p.name.starts_with("cfl_")).map(|p| p.name.clone()));
            }
        }
    });
    out
}

pub fn assigned_names(stmts: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk::walk_stmts(stmts, &mut |s| match &s.kind {
        StmtKind::Assign { target, .. } => {
            if let Some(n) = root_name(target) {
                out.insert(n.to_string());
            }
        }
        StmtKind::Generic { verb, items, .. } => {
            if let Some(v) = tables::verb(verb) {
                for i in target_indexes(v, items) {
                    if let Item::Expr(e) = &items[i] {
                        if let Some(n) = root_name(e) {
                            out.insert(n.to_string());
                        }
                    }
                }
            }
        }
        StmtKind::Block { verb, items, .. } if verb == "for" => {
            if let Some(v) = for_var(items) {
                out.insert(v);
            }
        }
        StmtKind::Try { catches, .. } => {
            for c in catches {
                if let Some(v) = c.var() {
                    out.insert(v.to_string());
                }
            }
        }
        _ => {}
    });
    out
}

/// Is `name` a name the program may use as a value (assigned, declared, equated, a function)?
pub fn is_bound(a: &Analysis, name: &str) -> bool {
    a.assigned.contains_key(name)
        || a.bindings.contains(name)
        || a.declared.contains(name)
        || a.equates.contains_key(name)
        || a.functions.contains(name)
        // the built-in objects: `catalog.orders`, `catalog{name}`, `term`, `form`, `session`
        || matches!(name, "catalog" | "term" | "form" | "session")
        || basic_syntax::tables::NAMED_CONSTANTS.iter().any(|(n, _)| *n == name)
        || basic_syntax::tables::NAMED_VALUES.iter().any(|(n, _)| *n == name)
}

/// A function the language provides, or one the program defines.
pub fn is_known_function(a: &Analysis, name: &str) -> bool {
    FUNCTIONS.contains(&name) || COLLECTION_FUNCTIONS.contains(&name) || a.functions.contains(name) || a.matrices.contains(name) || a.declared.contains(name)
}

/// The functions of the language that take rows (`select(o in orders where ...)`, `any(l.qty > 1 for l in o.lines)`): known with or
/// without a catalog (names decision 15).  There is no `all(`: it is `every(`.
pub const COLLECTION_FUNCTIONS: &[&str] = &["select", "count", "sum", "any", "every", "no"];

/// Edit distance, for did-you-mean.
pub fn distance(a: &str, b: &str) -> usize {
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

/// The closest bound name within a small distance.
pub fn did_you_mean(a: &Analysis, name: &str) -> Option<String> {
    let limit = if name.len() <= 3 { 1 } else { 2 };
    let mut best: Option<(usize, String)> = None;
    let candidates = a.assigned.keys().chain(a.declared.iter()).chain(a.equates.keys());
    for c in candidates {
        if c == name {
            continue;
        }
        let d = distance(name, c);
        if d <= limit && best.as_ref().is_none_or(|(bd, bn)| d < *bd || (d == *bd && c < bn)) {
            best = Some((d, c.clone()));
        }
    }
    best.map(|(_, n)| n)
}
