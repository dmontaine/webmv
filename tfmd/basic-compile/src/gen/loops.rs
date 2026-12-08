// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Names stage 3: loops over data.  `for each order in orders where C by KEY [desc]`, the two shapes over rows (`count(line in
//! order.lines where C)`, `sum(line.qty for line in order.lines)`), the quantifier prefix and `like` / `matches regex`.
//!
//! A `for each` with a `where` or a `by` is two walks: the first reads every row once, keeps the ones the condition accepts with
//! their sort keys, and orders them; the second is the loop the body runs in.  So the condition always sees the program's values as
//! they were before the loop began, and a body that changes data cannot change which rows the loop visits.

use super::*;

use basic_syntax::EachParts;

impl Gen {
    /// Open a walk over `src` held in `tmp`: a file of the catalog (its ids; the file's name is kept in the returned location) or a
    /// list, a group's rows, a text.
    fn each_open(&mut self, src: &Expr, delim: Option<&Expr>, tmp: Loc) -> Option<Loc> {
        if let Some(fr) = self.file_ref(src) {
            let fl = self.tmp_loc();
            self.push_file_ref(&fr);
            self.emit(Instr::Dup);
            self.emit(Instr::Store(fl));
            self.emit(Instr::EachIds(tmp));
            return Some(fl);
        }
        self.expr(src);
        match delim {
            Some(d) => self.expr(d),
            None => self.push_str(""),
        }
        self.emit(Instr::ForEachInit(tmp));
        None
    }

    /// The step of a walk: the next row into `var`; jumps to the end (patched later) when there is none.
    fn each_next(&mut self, var: Loc, tmp: Loc, file: Option<Loc>) -> usize {
        match file {
            Some(f) => self.emit(Instr::EachRec { var, tmp, file: f, end: 0 }),
            None => self.emit(Instr::ForEachNext { var, tmp, end: 0 }),
        }
    }

    /// The condition of a `where`: its field reads keep the field's collation (a case-blind field compares ignoring case).
    fn where_expr(&mut self, f: &Expr) {
        self.in_where += 1;
        self.expr(f);
        self.in_where -= 1;
    }

    /// A `for each` that reads a file, or has a `where` or a `by`.
    pub(super) fn gen_each_data(&mut self, s: &Stmt, p: &EachParts, body: &[Stmt]) {
        // (DF-27: a loop variable that is not a plain name used to drop the whole loop and its body without a word)
        let Expr::Name(vn, _) = p.var else {
            self.dropped(s, "for each");
            return;
        };
        let vloc = self.loc(vn);
        let tmp = self.tmp_loc();
        let file = self.each_open(p.src, p.delim, tmp);
        if p.filter.is_some() || !p.keys.is_empty() {
            let acc = self.tmp_loc();
            self.emit(Instr::Unassigned);
            self.emit(Instr::Store(acc));
            let top1 = self.pc();
            let nx1 = self.each_next(vloc, tmp, file);
            if let Some(f) = p.filter {
                self.where_expr(f);
                let jf = self.emit(Instr::JumpIfNot(0));
                self.patch(jf, None, top1);
            }
            for (k, _) in &p.keys {
                self.expr(k);
            }
            self.emit(Instr::EachPush { acc, var: vloc, nkeys: p.keys.len() as u8, file: file.is_some() });
            self.emit(Instr::Jump(top1));
            self.patch_here(nx1);
            let mut desc = 0u32;
            for (i, (_, d)) in p.keys.iter().enumerate() {
                if *d && i < 32 {
                    desc |= 1 << i;
                }
            }
            let mut natural = 0u32;
            for (i, n) in p.natural.iter().enumerate() {
                if *n && i < 32 {
                    natural |= 1 << i;
                }
            }
            self.emit(Instr::EachSort { acc, tmp, desc, natural });
        }
        let top = self.pc();
        let nx = self.each_next(vloc, tmp, file);
        self.loops.push(LoopCtx { cont: Vec::new(), exit: Vec::new(), cont_to: Some(top), kind: "for", var: Some(vn.clone()), try_depth: self.try_ctx.len() });
        self.gen_block(body);
        self.emit(Instr::Jump(top));
        self.patch_here(nx);
        let ctx = self.loops.pop().unwrap();
        for e in ctx.exit {
            self.patch_here(e);
        }
    }

    /// `count(x in c where F)`, `select(x in c where F)`, `sum(e for x in c where F)`, `any(...)`, `every(...)`, `no(...)`.
    pub(super) fn over_call(&mut self, name: &str, o: &Expr) {
        let Expr::Over { value, var, coll, filter, span, .. } = o else { return };
        let shape_ok = match name {
            "count" | "select" => value.is_none(),
            _ => value.is_some(),
        };
        if !shape_ok {
            self.err(*span, "B0230", format!("{}(...) takes {} here", name, if value.is_none() { "the value shape `EXPR for NAME in COLLECTION`" } else { "the filter shape `NAME in COLLECTION where CONDITION`" }));
            self.emit(Instr::Unassigned);
            return;
        }
        let vloc = self.loc(var);
        let tmp = self.tmp_loc();
        let file = self.each_open(coll, None, tmp);
        let acc = self.tmp_loc();
        let seen = self.tmp_loc();
        match name {
            "select" => {
                self.emit(Instr::Unassigned);
                self.emit(Instr::Store(acc));
            }
            "any" | "count" | "sum" => {
                self.push_str("0");
                self.emit(Instr::Store(acc));
            }
            _ => {
                self.push_str("1");
                self.emit(Instr::Store(acc));
                self.push_str("0");
                self.emit(Instr::Store(seen));
            }
        }
        let top = self.pc();
        let nx = self.each_next(vloc, tmp, file);
        if let Some(f) = filter {
            self.where_expr(f);
            let jf = self.emit(Instr::JumpIfNot(0));
            self.patch(jf, None, top);
        }
        let mut leave: Option<usize> = None;
        match name {
            "select" => {
                self.emit(Instr::EachPush { acc, var: vloc, nkeys: 0, file: file.is_some() });
            }
            "count" => {
                self.emit(Instr::Load(acc));
                self.push_str("1");
                self.emit(Instr::Bin(ast::BinOp::Add));
                self.emit(Instr::Store(acc));
            }
            "sum" => {
                self.emit(Instr::Load(acc));
                if let Some(v) = value {
                    self.expr(v);
                }
                self.emit(Instr::Bin(ast::BinOp::Add));
                self.emit(Instr::Store(acc));
            }
            "any" => {
                if let Some(v) = value {
                    self.expr(v);
                }
                let jn = self.emit(Instr::JumpIfNot(0));
                self.patch(jn, None, top);
                self.push_str("1");
                self.emit(Instr::Store(acc));
                leave = Some(self.emit(Instr::Jump(0)));
            }
            "every" | "no" => {
                if name == "every" {
                    self.push_str("1");
                    self.emit(Instr::Store(seen));
                }
                if let Some(v) = value {
                    self.expr(v);
                }
                // every: a row that fails ends it; no: a row that passes ends it
                let j = self.emit(if name == "every" { Instr::JumpIf(0) } else { Instr::JumpIfNot(0) });
                self.patch(j, None, top);
                self.push_str("0");
                self.emit(Instr::Store(acc));
                leave = Some(self.emit(Instr::Jump(0)));
            }
            _ => {}
        }
        self.emit(Instr::Jump(top));
        self.patch_here(nx);
        if let Some(l) = leave {
            self.patch_here(l);
        }
        match name {
            "select" => {
                self.emit(Instr::EachToList(acc));
            }
            "every" => {
                self.emit(Instr::Load(acc));
                self.emit(Instr::Load(seen));
                self.emit(Instr::Bin(ast::BinOp::And));
            }
            _ => {
                self.emit(Instr::Load(acc));
            }
        }
    }

    /// `any a = b` / `every a > b` / `no a like b`: the quantifier prefix on one comparison.
    pub(super) fn quant_expr(&mut self, word: &str, cmp: &Expr, sp: ast::Span) {
        let w = match word {
            "any" => 0u8,
            "every" => 1,
            _ => 2,
        };
        match cmp {
            Expr::Binary(op, l, r, _) if matches!(op, ast::BinOp::Eq | ast::BinOp::Ne | ast::BinOp::Lt | ast::BinOp::Gt | ast::BinOp::Le | ast::BinOp::Ge) => {
                let test = match op {
                    ast::BinOp::Eq => 0u8,
                    ast::BinOp::Ne => 1,
                    ast::BinOp::Lt => 2,
                    ast::BinOp::Gt => 3,
                    ast::BinOp::Le => 4,
                    _ => 5,
                };
                self.expr(l);
                self.expr(r);
                self.emit(Instr::Quant { word: w, test });
            }
            Expr::Like { value, pattern, regex, negated, .. } => {
                self.expr(value);
                self.expr(pattern);
                self.emit(Instr::Quant { word: w, test: 6 + if *regex { 2 } else { 0 } + u8::from(*negated) });
            }
            _ => {
                self.err(sp, "B0237", format!("{} takes one comparison (`{} order.tags = 'red'`)", word, word));
                self.emit(Instr::Unassigned);
            }
        }
    }
}
