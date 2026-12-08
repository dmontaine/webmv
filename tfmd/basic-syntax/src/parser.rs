// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A recovering parser for the whole language.  An error is recorded once and the parser resumes at the
//! next statement boundary (`;` or end of line); clause and block structure is kept so one mistake
//! does not make every later `END` an error.

use crate::ast::*;
use crate::lexer::{lex, Line, Tok, Token};
use crate::tables::{self, OPERATOR_WORDS, RESERVED};

struct Parser<'a> {
    /// Read a line-leading `else` the MultiValue way inside an open block `if` too (an old program).
    old_else: bool,
    /// The nesting depths whose body is the THEN part of an open block `if` (a line-leading `else` there is the block's, in WebMV text).
    if_then_at: Vec<usize>,
    /// The next `parse_clauses` is an `if` statement's.
    clauses_of_if: bool,
    /// A dotted word is one name (a program deployed before names held no dot).
    legacy_dots: bool,
    src: &'a str,
    lines: Vec<Line>,
    li: usize,
    ti: usize,
    errors: Vec<ParseError>,
    kwctx: Vec<String>,
    no_fmt: bool,
    last_end: Span,
    /// Token indexes (in the current line) of the `>` closing an open field reference.
    closers: Vec<(usize, usize)>,
    depth: usize,
    exec_seen: bool,
    header_seen: bool,
    /// The header was `test 'name'`, and whether its one `subroutine NAME(a, b)` line for parameters has come.
    test_header: bool,
    test_params: bool,
    in_cond: bool,
    eof_reported: bool,
    /// Bracket nesting: inside brackets a reserved word may be a variable (`not(on)`).
    nest: usize,
    only_err: bool,
    /// Old spellings met while reading (see [`Removed`]).
    removed: Vec<Removed>,
    /// `IN` belongs to the statement (`for each v in s`, `locate x in y`), not to a membership test.
    no_in: bool,
    /// The header of a `for` is being read: `where` and `by KEY [desc]` are its clauses.
    for_hdr: bool,
    /// How many levels (blocks, brackets, unary operators, links of an operator chain) enclose the cursor: counted on the way DOWN.
    level: usize,
    /// The cursor is inside an expression: another expression met here is nested (the outermost one of a statement is not a level).
    in_expr: bool,
    /// The nesting passed `MAX_DEPTH`: the parser has stopped reading (every cursor test says end of file) and records nothing more.
    aborted: bool,
    /// The program shows a closer or a form of the new language (`end if`, `end function`, `shared`, `catch ... as err`).  Nothing
    /// is decided by it any more (every program is read in the current language, 30 Nov 2026); it is only reported.
    new_forms: bool,
    /// Each bare `end` that closed a block, with the word its closer would carry (`if`, `try`, `function` ...).
    bare_ends: Vec<(Span, String)>,
    /// The next `parse_clauses` is a `read ...` statement's: its bare `end` is refused whatever the program.
    strict_clauses: bool,
    strict_ends: Vec<(Span, String)>,
    /// Each `else` that started a line and continued a one-line statement (B0275, a warning).
    line_elses: Vec<Span>,
}


/// Parse a whole source file.  Never fails: errors are returned beside the tree.
pub fn parse(src: &str) -> Parsed {
    parse_with(src, false)
}

/// Parse with `legacy_dots`: a word written with dots stays ONE name (`no.case` is a variable), as in a program already deployed under
/// dotted names (`Options::allow_dotted_names`); otherwise the dot is a member (`order.amount`).
pub fn parse_with(src: &str, legacy_dots: bool) -> Parsed {
    parse_with_opts(src, legacy_dots, false)
}

/// Parse an OLD (MultiValue) program as the converter reads it: a line-leading `else` right after a one-line statement continues that
/// statement even inside an open block `if`'s THEN part (where WebMV's own text reads it as the block's `else`, or B0275).
pub fn parse_old(src: &str) -> Parsed {
    parse_with_opts(src, false, true)
}

/// `parse_with`, and `old_else`: read a line-leading `else` the MultiValue way everywhere (see `parse_old`).
pub fn parse_with_opts(src: &str, legacy_dots: bool, old_else: bool) -> Parsed {
    let lexed = lex(src);
    let mut p = Parser {
        old_else,
        if_then_at: Vec::new(),
        clauses_of_if: false,
        legacy_dots,
        src,
        lines: lexed.lines,
        li: 0,
        ti: 0,
        errors: lexed.errors,
        removed: lexed.removed,
        no_in: false,
        for_hdr: false,
        kwctx: Vec::new(),
        no_fmt: false,
        last_end: Span::default(),
        closers: Vec::new(),
        depth: 0,
        exec_seen: false,
        header_seen: false,
        test_header: false,
        test_params: false,
        in_cond: false,
        eof_reported: false,
        nest: 0,
        only_err: false,
        level: 0,
        in_expr: false,
        aborted: false,
        new_forms: false,
        bare_ends: Vec::new(),
        strict_clauses: false,
        strict_ends: Vec::new(),
        line_elses: Vec::new(),
    };
    let body = p.parse_block_body(&[]);
    let mut late_errors: Vec<ParseError> = Vec::new();
    {
        let bare_msg = |word: &str| {
            if word.is_empty() {
                "an `end` before `else` is not needed: `else` closes the block (`if c then` ... `else` ... `end if`)".to_string()
            } else {
                format!("a bare `end` does not say what it closes: write `end {}`", word)
            }
        };
        // the closers of a `read ... else` block are refused by the checker in every program (they are not a reading error)
        for (sp, word) in std::mem::take(&mut p.strict_ends) {
            late_errors.push(ParseError { code: "B0240", span: sp, message: bare_msg(&word) });
        }
        // every program is read in the current language: a bare `end` that closes a block is refused whatever else it shows
        // (`wmv basic convert` writes the closers of an old program).  It is a late error: the checker reports it, but the
        // program is still read and formatted (the formatter writes the `end` as it stands; the converter writes the closer)
        for (sp, word) in std::mem::take(&mut p.bare_ends) {
            late_errors.push(ParseError { code: "B0240", span: sp, message: bare_msg(&word) });
        }
        // an `else` on its own line after a one-line statement continues that statement; it is easy to misread (a warning, not an error)
        for sp in std::mem::take(&mut p.line_elses) {
            late_errors.push(ParseError {
                code: "B0275",
                span: sp,
                message: "an `else` on its own line after a one-line statement is easy to misread: it belongs to that statement, not to a block around it; write the statement as a block (`if ... then`, the statements, `end if`)".into(),
            });
        }
    }
    // text after the final END (other than comments, labels-less local routines, directives)
    let mut after_end = false;
    // a SUBROUTINE or FUNCTION line first, a bare `end`, and more statements after it: a routine among other statements, closed the old way
    let routine_first = matches!(body.iter().find(|s| !matches!(s.kind, StmtKind::Comment { .. } | StmtKind::Directive { .. })), Some(Stmt { kind: StmtKind::Header { kind, .. }, .. }) if kind == "subroutine" || kind == "function");
    for s in &body {
        match &s.kind {
            StmtKind::Generic { verb, .. } if verb == "end" => after_end = true,
            StmtKind::Comment { .. } | StmtKind::Routine { .. } | StmtKind::Directive { .. } | StmtKind::Block { .. } if after_end => {}
            StmtKind::Error { .. } => {}
            _ if after_end => {
                let message = if routine_first {
                    "text found after the final END statement: a subroutine or function among other statements is written `subroutine NAME(...)` ... `end subroutine` (`end function`), never closed by `return` and a bare `end`"
                } else {
                    "text found after the final END statement"
                };
                p.errors.push(ParseError { code: "B0009", span: s.span, message: message.into() });
                break;
            }
            _ => {}
        }
    }
    let new_forms = p.new_forms;
    let mut errors = p.errors;
    errors.sort_by_key(|e| e.span.start);
    errors.dedup_by(|a, b| a.code == b.code && a.span.start == b.span.start);
    let mut removed = p.removed;
    removed.sort_by_key(|r| (r.span.start, r.code));
    removed.dedup_by(|a, b| a.code == b.code && a.span.start == b.span.start);
    Parsed { legacy_dots, program: Program { body }, errors, removed, new_forms, late_errors }
}

fn is_clause_word(t: &Tok) -> bool {
    matches!(t, Tok::Name(w) if w == "then" || w == "else" || w == "locked")
}

impl<'a> Parser<'a> {
    // ---------------------------------------------------------------- cursor

    fn eof(&self) -> bool {
        self.aborted || self.li >= self.lines.len()
    }

    /// One level deeper (a block, a bracket, a unary operator, a link of a chain); false, with the parser stopped and the
    /// diagnostic `basic.too_deep` recorded once, where the depth passes `MAX_DEPTH`.  The caller returns at once.
    fn descend(&mut self, at: Span) -> bool {
        if self.aborted {
            return false;
        }
        if self.level >= crate::MAX_DEPTH {
            let message = format!(
                "line {}: this is nested more than {} levels deep (brackets, operators in a chain, blocks); the program is not read past here - split it into smaller parts",
                at.line,
                crate::MAX_DEPTH
            );
            self.errors.push(ParseError { code: crate::TOO_DEEP, span: at, message });
            self.aborted = true;
            return false;
        }
        self.level += 1;
        true
    }
    fn ascend(&mut self, n: usize) {
        self.level = self.level.saturating_sub(n);
    }
    fn at_eol(&self) -> bool {
        self.eof() || self.ti >= self.lines[self.li].toks.len()
    }
    fn tok(&self) -> Option<&Token> {
        if self.eof() {
            None
        } else {
            self.lines[self.li].toks.get(self.ti)
        }
    }
    fn peek(&self, n: usize) -> Option<&Token> {
        if self.eof() {
            None
        } else {
            self.lines[self.li].toks.get(self.ti + n)
        }
    }
    fn bump(&mut self) -> Token {
        if self.eof() {
            // stopped (nesting too deep) or at the end: nothing to take
            return Token { tok: Tok::Bad('\0'), span: self.last_end, space_before: false, raw: String::new() };
        }
        let t = self.lines[self.li].toks[self.ti].clone();
        self.ti += 1;
        self.last_end = t.span;
        t
    }
    fn name_is(&self, w: &str) -> bool {
        matches!(self.tok(), Some(Token { tok: Tok::Name(n), .. }) if n == w)
    }
    fn peek_name_is(&self, n: usize, w: &str) -> bool {
        matches!(self.peek(n), Some(Token { tok: Tok::Name(x), .. }) if x == w)
    }
    fn is_p(&self, c: char) -> bool {
        matches!(self.tok(), Some(Token { tok: Tok::P(x), .. }) if *x == c)
    }
    fn peek_p(&self, n: usize, c: char) -> bool {
        matches!(self.peek(n), Some(Token { tok: Tok::P(x), .. }) if *x == c)
    }
    fn is_op(&self, o: &str) -> bool {
        matches!(self.tok(), Some(Token { tok: Tok::Op(x), .. }) if *x == o)
    }
    fn cur_span(&self) -> Span {
        match self.tok() {
            Some(t) => t.span,
            None => {
                if self.last_end.line != 0 {
                    Span { start: self.last_end.end, end: self.last_end.end, line: self.last_end.line, col: self.last_end.col + (self.last_end.end - self.last_end.start) as u32 }
                } else {
                    Span { start: 0, end: 0, line: 1, col: 1 }
                }
            }
        }
    }
    fn err(&mut self, code: &'static str, span: Span, msg: impl Into<String>) {
        if self.aborted {
            return;
        }
        self.errors.push(ParseError { code, span, message: msg.into() });
    }
    fn pos(&self) -> (usize, usize) {
        (self.li, self.ti)
    }

    fn is_kw(&self, w: &str) -> bool {
        RESERVED.contains(&w) || OPERATOR_WORDS.contains(&w) || self.kwctx.iter().any(|k| k == w)
    }

    /// `on` followed by an operator is a variable named ON, not the keyword (`if on # '' then`).
    fn on_is_variable(&self) -> bool {
        match self.peek(1) {
            Some(Token { tok: Tok::P(c), .. }) => "#=<>&!),+-*/:".contains(*c),
            Some(Token { tok: Tok::Name(w), .. }) => matches!(w.as_str(), "and" | "or" | "andalso" | "orelse" | "then" | "eq" | "ne" | "lt" | "gt" | "le" | "ge"),
            Some(Token { tok: Tok::Op(_), .. }) => true,
            None => false,
            _ => false,
        }
    }

    fn only_semis_left(&self) -> bool {
        !self.eof() && self.lines[self.li].toks[self.ti..].iter().all(|t| t.tok == Tok::P(';'))
    }

    fn skip_to_stmt_end(&mut self) {
        while !self.at_eol() && !self.is_p(';') {
            self.bump();
        }
    }

    fn skip_to_clause_or_end(&mut self) {
        while !self.at_eol() && !self.is_p(';') {
            if let Some(t) = self.tok() {
                if is_clause_word(&t.tok) || (matches!(&t.tok, Tok::Name(w) if w == "on") && self.peek_name_is(1, "error")) {
                    break;
                }
            }
            self.bump();
        }
    }

    fn text_between(&self, a: Span, b: Span) -> String {
        let s = a.start.min(self.src.len());
        let e = b.end.min(self.src.len()).max(s);
        self.src[s..e].to_string()
    }

    /// End the current line: its comment becomes a statement, and the cursor moves to the next line.
    fn finish_line(&mut self, out: &mut Vec<Stmt>) {
        if self.eof() {
            return;
        }
        let line = &mut self.lines[self.li];
        let has_toks = !line.toks.is_empty();
        let blank = line.blank_before;
        if let Some(c) = line.comment.take() {
            out.push(Stmt {
                kind: StmtKind::Comment { marker: c.marker, text: c.text, trailing: has_toks },
                span: c.span,
                blank_before: Layout(!has_toks && blank),
            });
        }
        self.li += 1;
        self.ti = 0;
    }

    // ---------------------------------------------------------------- blocks

    fn is_stop(&self, stops: &[&str]) -> bool {
        if stops.is_empty() {
            return false;
        }
        match self.tok() {
            Some(Token { tok: Tok::Name(w), .. }) if stops.contains(&w.as_str()) => {
                // FINALLY stands alone on its line; a variable of that name (`finally = 1`) is not a stop word
                if w == "finally" && !(self.peek(1).is_none() || self.peek_p(1, ';')) {
                    return false;
                }
                // a label such as `end:` is not a stop word
                !(self.peek_p(1, ':') && self.ti == 0)
            }
            _ => false,
        }
    }

    /// A block nested in a statement: one level.
    fn parse_block(&mut self, stops: &[&str]) -> Vec<Stmt> {
        let at = self.cur_span();
        if !self.descend(at) {
            return Vec::new();
        }
        let body = self.parse_block_body(stops);
        self.ascend(1);
        body
    }

    /// The statements of a block, up to a stop word (the whole program when `stops` is empty).
    fn parse_block_body(&mut self, stops: &[&str]) -> Vec<Stmt> {
        let mut out: Vec<Stmt> = Vec::new();
        loop {
            if self.eof() {
                break;
            }
            if self.at_eol() {
                self.finish_line(&mut out);
                continue;
            }
            if self.is_p(';') {
                self.bump();
                continue;
            }
            if self.is_stop(stops) {
                break;
            }
            let before = self.pos();
            self.parse_statement(&mut out);
            if self.pos() == before {
                // no progress: drop one token so the loop ends
                let sp = self.cur_span();
                if !self.at_eol() {
                    self.bump();
                }
                self.err("B0001", sp, "this text is not a statement");
            }
        }
        out
    }

    /// An inline clause body: statements on the clause's own line.
    fn parse_inline_body(&mut self) -> Vec<Stmt> {
        let at = self.cur_span();
        if !self.descend(at) {
            return Vec::new();
        }
        let body = self.parse_inline_body_inner();
        self.ascend(1);
        body
    }

    fn parse_inline_body_inner(&mut self) -> Vec<Stmt> {
        let mut body = Vec::new();
        let start_li = self.li;
        loop {
            if self.eof() || self.li != start_li || self.at_eol() {
                break;
            }
            if self.is_p(';') {
                self.bump();
                continue;
            }
            if let Some(t) = self.tok() {
                if is_clause_word(&t.tok) {
                    break;
                }
                if matches!(&t.tok, Tok::Name(w) if w == "on") && self.peek_name_is(1, "error") {
                    break;
                }
            }
            let before = self.pos();
            self.parse_statement(&mut body);
            if self.pos() == before {
                break;
            }
        }
        body
    }

    /// Consume the `end` that closes a block (not `end case` / `end transaction` when `plain`).
    fn expect_end(&mut self, what: &str, opener: Span) -> bool {
        if self.name_is("end") && !(self.peek_name_is(1, "case") || self.peek_name_is(1, "transaction")) {
            let sp = self.cur_span();
            self.bump();
            if what == "TRY" {
                self.bare_ends.push((sp, "try".into()));
            }
            true
        } else {
            self.report_unclosed(what, opener);
            false
        }
    }

    fn report_unclosed(&mut self, what: &str, opener: Span) {
        if self.eof() {
            if self.eof_reported {
                return;
            }
            self.eof_reported = true;
        }
        if what.ends_with("TRANSACTION") {
            self.err("B0006", opener, format!("{} is not closed: write `end transaction` where the work that belongs together ends", what));
        } else {
            self.err("B0006", opener, format!("{} is not closed", what));
        }
    }

    // ---------------------------------------------------------------- statements

    fn parse_statement(&mut self, out: &mut Vec<Stmt>) {
        let blank = self.ti == 0 && self.lines[self.li].blank_before;
        let first = self.tok().cloned().expect("statement token");
        let start = first.span;
        let mk = |p: &Parser, kind: StmtKind| Stmt { kind, span: start.join(p.last_end), blank_before: Layout(blank) };

        // labels
        if self.ti == 0 {
            match &first.tok {
                Tok::Name(w) if self.peek_p(1, ':') => {
                    let w = w.clone();
                    self.bump();
                    self.bump();
                    let s = mk(self, StmtKind::Label(w));
                    out.push(s);
                    return;
                }
                Tok::Num(n) => {
                    let n = n.clone();
                    self.bump();
                    if self.is_p(':') {
                        self.bump();
                    }
                    let s = mk(self, StmtKind::Label(n));
                    out.push(s);
                    return;
                }
                _ => {}
            }
        }
        let stmt = match first.tok.clone() {
            Tok::Dir(name, args) => {
                self.bump();
                if name == "include" || name == "define" {
                    // directives that bring in names count as declarations, not executable statements
                } else if !matches!(name.as_str(), "catalog" | "mode" | "ifdef" | "ifndef" | "else" | "endif" | "dict") {
                    self.exec_seen = self.exec_seen || self.depth > 0;
                }
                mk(self, StmtKind::Directive { name, args })
            }
            Tok::Name(w) => match self.parse_word_statement(&w, start, blank) {
                Some(s) => s,
                None => return,
            },
            Tok::At(_) | Tok::P('@') => {
                self.exec_seen = true;
                self.parse_assignment_or_error(start, blank)
            }
            _ => {
                self.err("B0001", start, "unrecognized statement");
                self.skip_to_stmt_end();
                let text = self.text_between(start, self.last_end);
                mk(self, StmtKind::Error { text })
            }
        };
        out.push(stmt);
    }

    fn parse_word_statement(&mut self, w: &str, start: Span, blank: bool) -> Option<Stmt> {
        let mk = |p: &Parser, kind: StmtKind| Stmt { kind, span: start.join(p.last_end), blank_before: Layout(blank) };
        match w {
            "program" | "subroutine" | "function" | "test" => {
                // `program = 3`, `function<2> = x`: a variable that has a header word's name is a variable, not a second header
                let assigned = self.peek_p(1, '=') || self.peek_p(1, '<') || matches!(self.peek(1), Some(Token { tok: Tok::Op(o), .. }) if o.ends_with('=') && *o != "<=" && *o != ">=" && *o != "<>" && *o != "=<" && *o != "=>");
                if self.depth == 0 && !assigned {
                    if matches!(w, "subroutine" | "function") && self.closer_ahead(w) {
                        return Some(self.parse_routine(start, blank));
                    }
                    return Some(self.parse_header(w, start, blank));
                }
            }
            // `shared total, count`: at the top of a routine, the program's or module's variables the routine reaches
            "shared" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && !self.peek_p(1, '=') && !self.peek_p(2, '=') => {
                self.new_forms = true;
                self.exec_seen = true;
                if let Some(v) = tables::verb("shared") {
                    return Some(self.parse_generic(v, start, blank));
                }
            }
            "local" | "public" | "private" | "restricted" | "safe" => {
                if self.peek_name_is(1, "subroutine") || self.peek_name_is(1, "function") {
                    return Some(self.parse_routine(start, blank));
                }
                // `LOCAL a, b = 0, c AS INTEGER`: a declaration, only where a name follows (`local = 1` is a variable)
                if w == "local" && self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) {
                    self.exec_seen = true;
                    return Some(self.parse_local(start, blank));
                }
            }
            // `transaction` alone on its line opens a block closed by `end transaction` (names stage 2); `transaction start` is the old statement
            "transaction" if self.peek(1).is_none() || self.peek_p(1, ';') => {
                self.exec_seen = true;
                self.bump();
                self.depth += 1;
                let body = self.parse_block(&["end"]);
                self.depth -= 1;
                if self.name_is("end") && self.peek_name_is(1, "transaction") {
                    self.bump();
                    self.bump();
                } else if self.name_is("end") {
                    self.bump();
                    self.err("B0006", start, "END TRANSACTION expected to close TRANSACTION");
                } else {
                    self.report_unclosed("TRANSACTION", start);
                }
                return Some(mk(self, StmtKind::Block { verb: "transaction".into(), items: vec![], body, closer: vec![] }));
            }
            "get" => {
                if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && self.peek(2).is_none() {
                    return Some(self.parse_routine(start, blank));
                }
            }
            "set" => {
                if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) {
                    return Some(self.parse_routine(start, blank));
                }
            }
            "create.object" | "destroy.object" => return Some(self.parse_routine(start, blank)),
            // new words: each is a statement only where the next token makes it unmistakable, so a variable of
            // the same spelling (`local = 1`, `const(3) = 2`, `add = 5`) keeps its old meaning
            "const" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && self.peek_p(2, '=') => {
                return Some(self.parse_const(start, blank));
            }
            "enum" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && (self.peek(2).is_none() || self.peek_p(2, ';')) => {
                return Some(self.parse_enum(start, blank));
            }
            "add" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && self.peek_p(2, ',') => {
                self.exec_seen = true;
                if let Some(v) = tables::verb("add") {
                    return Some(self.parse_generic(v, start, blank));
                }
            }
            // `GO TO label` and `GO SUB label` are GOTO and GOSUB written as two words
            "go" if self.peek_name_is(1, "to") || self.peek_name_is(1, "sub") => {
                let which = if self.peek_name_is(1, "to") { "goto" } else { "gosub" };
                self.exec_seen = true;
                self.bump();
                if let Some(v) = tables::verb(which) {
                    return Some(self.parse_generic(v, start, blank));
                }
            }
            // `use pricing (with_vat as list_with_vat)`: the module's routine or constant under another name here (names stage 1 row 70)
            "use" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && self.peek_p(2, '(') => {
                self.bump();
                let mut items: Vec<Item> = Vec::new();
                let take_name = |p: &mut Parser, items: &mut Vec<Item>| -> bool {
                    let sp = p.cur_span();
                    if let Some(Token { tok: Tok::Name(n), .. }) = p.tok() {
                        let n = n.clone();
                        p.bump();
                        items.push(Item::Expr(Expr::Name(n, sp)));
                        true
                    } else {
                        p.err("B0013", sp, "a name was expected");
                        false
                    }
                };
                take_name(self, &mut items);
                self.bump();
                loop {
                    if !take_name(self, &mut items) {
                        break;
                    }
                    if self.name_is("as") {
                        self.bump();
                        items.push(Item::Kw("as".into()));
                        if !take_name(self, &mut items) {
                            break;
                        }
                    } else {
                        let sp = self.cur_span();
                        self.err("B0013", sp, "`use module (name as other_name)`: each name says `as` and the name it takes here");
                        break;
                    }
                    if self.is_p(',') {
                        self.bump();
                        items.push(Item::Comma);
                        continue;
                    }
                    break;
                }
                if self.is_p(')') {
                    self.bump();
                } else {
                    let sp = self.cur_span();
                    self.err("B0004", sp, "the closing ) of `use module (...)` is missing");
                    self.skip_to_stmt_end();
                }
                return Some(mk(self, StmtKind::Generic { verb: "use".into(), items, clauses: Vec::new() }));
            }
            // `use module` is a declaration, as the include it replaces was: a header may follow it
            "use" if self.peek(1).is_some_and(|t| matches!(t.tok, Tok::Name(_))) && self.peek(2).is_none() => {
                if let Some(v) = tables::verb("use") {
                    return Some(self.parse_generic(v, start, blank));
                }
            }
            "common" => {
                self.exec_seen = self.exec_seen || self.depth > 0;
                return Some(self.parse_common(start, blank));
            }
            "begin" => {
                if self.peek_name_is(1, "case") {
                    self.exec_seen = true;
                    return Some(self.parse_case(start, blank));
                }
                if self.peek_name_is(1, "transaction") {
                    self.exec_seen = true;
                    self.bump();
                    self.bump();
                    self.depth += 1;
                    let body = self.parse_block(&["end"]);
                    self.depth -= 1;
                    if self.name_is("end") && self.peek_name_is(1, "transaction") {
                        self.bump();
                        self.bump();
                    } else if self.name_is("end") {
                        self.bump();
                        self.err("B0006", start, "END TRANSACTION expected to close BEGIN TRANSACTION");
                    } else {
                        self.report_unclosed("BEGIN TRANSACTION", start);
                    }
                    return Some(mk(self, StmtKind::Block { verb: "begin transaction".into(), items: vec![], body, closer: vec![] }));
                }
                let sp = start;
                self.err("B0001", sp, "BEGIN must be followed by CASE or TRANSACTION");
                self.skip_to_stmt_end();
                let text = self.text_between(start, self.last_end);
                return Some(mk(self, StmtKind::Error { text }));
            }
            "loop" => {
                self.exec_seen = true;
                self.bump();
                self.depth += 1;
                let body = self.parse_block(&["repeat"]);
                self.depth -= 1;
                if self.name_is("repeat") {
                    self.bump();
                } else {
                    self.report_unclosed("LOOP", start);
                }
                return Some(mk(self, StmtKind::Block { verb: "loop".into(), items: vec![], body, closer: vec![] }));
            }
            "for" => {
                self.exec_seen = true;
                return Some(self.parse_for(start, blank));
            }
            "try" => {
                self.exec_seen = true;
                return Some(self.parse_try(start, blank));
            }
            "class" => {
                self.bump();
                let mark = self.kwctx.len();
                for k in ["inherits", "max.args", "as"] {
                    self.kwctx.push(k.into());
                }
                let items = self.parse_items();
                self.kwctx.truncate(mark);
                self.depth += 1;
                let body = self.parse_block(&["end"]);
                self.depth -= 1;
                self.expect_end("CLASS", start);
                return Some(mk(self, StmtKind::Block { verb: "class".into(), items, body, closer: vec![] }));
            }
            "else" | "then" | "locked" | "next" | "repeat" | "case" | "catch" => {
                let msg = match w {
                    "next" => "NEXT not matched by FOR".to_string(),
                    "repeat" => "REPEAT not matched by LOOP".to_string(),
                    "case" => "CASE outside BEGIN CASE".to_string(),
                    "catch" => "CATCH outside TRY".to_string(),
                    other => format!("{} without a statement that takes it", other.to_uppercase()),
                };
                self.err("B0007", start, msg);
                self.skip_to_stmt_end();
                let text = self.text_between(start, self.last_end);
                return Some(mk(self, StmtKind::Error { text }));
            }
            _ => {}
        }
        // a variable that shares a statement word's spelling (`status = 0`, `data = ''`)
        let assign_next = matches!(self.peek(1), Some(Token { tok: Tok::P('='), .. }))
            || matches!(self.peek(1), Some(Token { tok: Tok::P('<' | '['), space_before: false, .. }))
            || matches!(self.peek(1), Some(Token { tok: Tok::Op(o), .. }) if matches!(*o, "+=" | "-=" | "*=" | "/=" | ":="));
        if let (Some(v), false) = (tables::verb(w), assign_next) {
            if !matches!(w, "equate" | "dim" | "file" | "deffun" | "precision" | "casing") || self.depth > 0 {
                self.exec_seen = true;
            }
            return Some(self.parse_generic(v, start, blank));
        }
        self.exec_seen = true;
        Some(self.parse_assignment_or_error(start, blank))
    }

    fn parse_assignment_or_error(&mut self, start: Span, blank: bool) -> Stmt {
        let mk = |p: &Parser, kind: StmtKind| Stmt { kind, span: start.join(p.last_end), blank_before: Layout(blank) };
        let first_is_name = matches!(self.tok(), Some(Token { tok: Tok::Name(_), .. }));
        let save = self.pos();
        let target = self.parse_postfix_primary();
        let op = if self.is_p('=') {
            Some("=".to_string())
        } else if let Some(Token { tok: Tok::Op(o), .. }) = self.tok() {
            if matches!(*o, "+=" | "-=" | "*=" | "/=" | ":=") {
                Some(o.to_string())
            } else {
                None
            }
        } else {
            None
        };
        let valid_target = matches!(
            target,
            Expr::Name(..) | Expr::At(..) | Expr::Call(..) | Expr::Field(..) | Expr::Substr(..) | Expr::Coll(..) | Expr::Dot(..) | Expr::Arrow(..) | Expr::Catalog { .. }
        );
        if op.is_none() && matches!(target, Expr::Member(..) | Expr::Arrow(..)) {
            return mk(self, StmtKind::ExprStmt(target));
        }
        match op {
            Some(op) if valid_target => {
                self.bump();
                let value = self.parse_expr();
                if matches!(value, Expr::Error(_)) {
                    self.skip_to_stmt_end();
                }
                mk(self, StmtKind::Assign { target, op, value })
            }
            _ => {
                if self.pos() == save && !self.at_eol() {
                    self.bump();
                }
                let what = if first_is_name {
                    let name = self.text_between(start, start);
                    let _ = name;
                    let raw = self.src.get(start.start..start.end).unwrap_or("").to_string();
                    format!("unrecognized statement {}", raw.to_uppercase())
                } else {
                    "unrecognized statement".to_string()
                };
                self.err("B0001", start, what);
                self.skip_to_stmt_end();
                let text = self.text_between(start, self.last_end);
                mk(self, StmtKind::Error { text })
            }
        }
    }

    // ---------------------------------------------------------------- generic statements

    fn parse_generic(&mut self, v: &'static tables::Verb, start: Span, blank: bool) -> Stmt {
        self.bump();
        let mark = self.kwctx.len();
        for k in v.keywords.split(' ').filter(|k| !k.is_empty()) {
            self.kwctx.push(k.to_string());
        }
        let was_cond = self.in_cond;
        let errs = self.errors.len();
        let mut lead = Vec::new();
        if v.name == "screen" {
            // the dialogue verb (`msgbox`, `box`, `text` ...) is a word of the statement, not a variable
            if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() {
                if !self.is_kw(w) || w == "returning" {
                    if w != "returning" {
                        lead.push(Item::Kw(w.clone()));
                        self.bump();
                    }
                }
            }
        }
        let saved_in = self.no_in;
        if v.has_keyword("in") {
            self.no_in = true;
        }
        // DF-32 (E1): `execute query ...` / `execute command ...` - the word is the removed form ONLY as the first item and only when a
        // value starts right after it; anywhere else `query` / `command` is an ordinary name.  The checker refuses it (B0159 / B0160).
        if v.name == "execute" {
            if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() {
                if matches!(w.as_str(), "query" | "command") && self.value_starts_at(1) {
                    lead.push(Item::Kw(w.clone()));
                    self.bump();
                }
            }
        }
        let mut items = if v.name == "while" || v.name == "until" { self.parse_cond_items() } else { self.parse_items() };
        self.no_in = saved_in;
        if !lead.is_empty() {
            lead.append(&mut items);
            items = lead;
        }
        let mut clauses = Vec::new();
        if self.errors.len() > errs {
            self.skip_to_clause_or_end();
        }
        if v.takes_clauses() {
            // `read ... else ... end`: the closer of an if-like block is `end if`, in every program (decision 4, 30 Nov 2026)
            self.strict_clauses = v.name.starts_with("read") || v.name.starts_with("matread");
            self.clauses_of_if = v.name == "if";
            clauses = self.parse_clauses();
            if v.needs_clause() && clauses.is_empty() && !was_cond {
                let sp = start;
                self.err("B0005", sp, format!("{} needs a THEN or an ELSE clause", v.name.to_uppercase()));
            }
        } else if self.name_is("on") && self.peek_name_is(1, "error") {
            // every file-ish statement may take ON ERROR (`weofseq f on error ... end`)
            self.only_err = true;
            clauses = self.parse_clauses();
            self.only_err = false;
        }
        self.kwctx.truncate(mark);
        self.in_cond = was_cond;
        Stmt { kind: StmtKind::Generic { verb: v.name.to_string(), items, clauses }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// Items of `while` / `until`: a condition expression, or a statement used as the condition.
    fn parse_cond_items(&mut self) -> Vec<Item> {
        if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() {
            let w = w.clone();
            if let Some(v) = tables::verb(&w) {
                if v.takes_clauses() && w != "if" {
                    let start = self.cur_span();
                    self.in_cond = true;
                    let s = self.parse_generic(v, start, false);
                    self.in_cond = false;
                    let mut items = vec![Item::Stmt(Box::new(s))];
                    items.extend(self.parse_items());
                    return items;
                }
            }
        }
        self.parse_items()
    }

    fn parse_items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        loop {
            if self.at_eol() || self.is_p(';') {
                break;
            }
            let tok = self.tok().cloned().unwrap();
            match &tok.tok {
                Tok::Name(w)
                    if self.is_kw(w)
                        && !OPERATOR_WORDS.contains(&w.as_str())
                        && !(w == "on" && self.on_is_variable()) =>
                {
                    if matches!(w.as_str(), "then" | "else" | "locked" | "repeat") {
                        break;
                    }
                    if w == "on" {
                        if self.peek_name_is(1, "error") {
                            break;
                        }
                        self.bump();
                        items.push(Item::Kw("on".into()));
                        // a print unit number: no format juxtaposition
                        let saved = self.no_fmt;
                        self.no_fmt = true;
                        if !self.at_eol() && !self.is_p(';') && !matches!(self.tok(), Some(Token { tok: Tok::Name(x), .. }) if self.is_kw(x)) {
                            let e = self.parse_expr();
                            items.push(Item::Expr(e));
                        }
                        self.no_fmt = saved;
                        continue;
                    }
                    let w = w.clone();
                    self.bump();
                    items.push(Item::Kw(w.clone()));
                    // `loop while c do stmt repeat`: DO ends the condition; the body statement follows
                    if w == "do" {
                        break;
                    }
                    // `for each x in s where CONDITION`: the condition is a whole expression (`in` is a test inside it)
                    if self.for_hdr && w == "where" {
                        let saved = self.no_in;
                        self.no_in = false;
                        let before = self.pos();
                        let e = self.parse_expr();
                        self.no_in = saved;
                        let failed = matches!(e, Expr::Error(_));
                        items.push(Item::Expr(e));
                        if failed || self.pos() == before {
                            break;
                        }
                    }
                    // `by KEY [desc], KEY [asc]`: no format reading, so `desc` is a word of the clause
                    if self.for_hdr && w == "by" {
                        loop {
                            let saved = (self.no_fmt, self.no_in);
                            self.no_fmt = true;
                            self.no_in = false;
                            let before = self.pos();
                            let e = self.parse_expr();
                            (self.no_fmt, self.no_in) = saved;
                            let failed = matches!(e, Expr::Error(_));
                            items.push(Item::Expr(e));
                            if failed || self.pos() == before {
                                break;
                            }
                            // `natural` (digit runs by value) and `desc` / `asc`, in either order
                            while self.name_is("desc") || self.name_is("asc") || self.name_is("natural") {
                                let Token { tok: Tok::Name(d), .. } = self.bump() else { break };
                                items.push(Item::Kw(d));
                            }
                            if self.is_p(',') {
                                self.bump();
                                items.push(Item::Comma);
                                continue;
                            }
                            break;
                        }
                    }
                }
                Tok::P(',') => {
                    self.bump();
                    items.push(Item::Comma);
                }
                Tok::P(':') => {
                    self.bump();
                    items.push(Item::Colon);
                }
                Tok::P('_') => {
                    self.bump();
                    items.push(Item::Kw("_".into()));
                }
                Tok::P(')') | Tok::P(']') | Tok::P('}') => {
                    let sp = tok.span;
                    self.err("B0004", sp, "mismatched brackets");
                    self.bump();
                }
                _ => {
                    let before = self.pos();
                    let e = self.parse_expr();
                    let failed = matches!(e, Expr::Error(_));
                    items.push(Item::Expr(e));
                    if failed || self.pos() == before {
                        break;
                    }
                }
            }
        }
        items
    }

    // ---------------------------------------------------------------- clauses

    /// Is a clause keyword next (possibly at the start of the next line)?  Moves to it.
    ///
    /// An `else` that STARTS a line continues the statement just before it (the MultiValue meaning, convert-safety 3b): never an
    /// enclosing block, whose ELSE is written `end else`.  `after_block` says the clause before it is a block closed by a bare `end`
    /// (the old `end` / `else` pair); otherwise the statement is a one-line one and the form is B0275, a warning (easy to misread).
    fn clause_ahead(&mut self, after_block: bool) -> Option<ClauseKind> {
        if self.only_err {
            return if self.name_is("on") && self.peek_name_is(1, "error") { Some(ClauseKind::OnError) } else { None };
        }
        if self.at_eol() && !self.eof() && self.lines[self.li].comment.is_none() && self.li + 1 < self.lines.len() {
            let next = &self.lines[self.li + 1];
            if let Some(t) = next.toks.first() {
                // (inside an open block `if`'s THEN part a line-leading `else` is the block's own - unless an old program is read:
                // convert-safety 3b; after a block closed by a bare `end` it is the old `end` / `else` pair either way)
                let inside_then = self.if_then_at.contains(&self.depth);
                let is_clause = match &t.tok {
                    Tok::Name(w) if w == "else" => after_block || !inside_then || self.old_else,
                    Tok::Name(w) if w == "then" || w == "locked" => true,
                    Tok::Name(w) if w == "on" => matches!(next.toks.get(1), Some(Token { tok: Tok::Name(e), .. }) if e == "error"),
                    _ => false,
                };
                if is_clause && !next.blank_before {
                    let warn = matches!(&t.tok, Tok::Name(w) if w == "else") && !after_block;
                    let sp = t.span;
                    self.li += 1;
                    self.ti = 0;
                    if warn {
                        self.line_elses.push(sp);
                    }
                }
            }
        }
        match self.tok().map(|t| &t.tok) {
            Some(Tok::Name(w)) if w == "then" => Some(ClauseKind::Then),
            Some(Tok::Name(w)) if w == "else" => Some(ClauseKind::Else),
            Some(Tok::Name(w)) if w == "locked" => Some(ClauseKind::Locked),
            Some(Tok::Name(w)) if w == "on" && self.peek_name_is(1, "error") => Some(ClauseKind::OnError),
            _ => None,
        }
    }

    fn parse_clauses(&mut self) -> Vec<Clause> {
        let strict = std::mem::take(&mut self.strict_clauses);
        let is_if = std::mem::take(&mut self.clauses_of_if);
        let mut clauses: Vec<Clause> = Vec::new();
        // (each bare `end` with the number of the clause it closes: the last clause's is `end if`, any other is dropped before `else`)
        let mut bare_here: Vec<(Span, usize)> = Vec::new();
        loop {
            let else_line = clauses.last().is_some_and(|c: &Clause| !c.inline.0 && c.closer.0 == 0);
            let Some(kind) = self.clause_ahead(else_line) else { break };
            let opener = self.cur_span();
            let restrict = self.only_err;
            self.only_err = false;
            self.bump();
            if kind == ClauseKind::OnError {
                self.bump();
            }
            let inline;
            let body;
            let mut closer = 0u8;
            while self.is_p(';') && self.only_semis_left() {
                self.bump();
            }
            if self.at_eol() {
                inline = false;
                self.depth += 1;
                let open_then = is_if && kind == ClauseKind::Then;
                if open_then {
                    self.if_then_at.push(self.depth);
                }
                body = self.parse_block(&["end", "else"]);
                if open_then {
                    self.if_then_at.pop();
                }
                self.depth -= 1;
                if self.name_is("end") && !(self.peek_name_is(1, "case") || self.peek_name_is(1, "transaction")) {
                    let end_sp = self.cur_span();
                    self.bump();
                    // `end if` closes the whole `if` (names stage 4); a bare `end` is the old form
                    if self.name_is("if") && kind != ClauseKind::OnError {
                        self.bump();
                        self.new_forms = true;
                        closer = 1;
                    } else if kind != ClauseKind::OnError && kind != ClauseKind::Locked {
                        bare_here.push((end_sp, clauses.len()));
                    }
                } else if self.name_is("else") && kind == ClauseKind::Then {
                    // `if c then` ... `else` ... `end if`: the else closes the then-block and opens its own
                    self.new_forms = true;
                    closer = 2;
                    // convert-safety CS2: right after a one-line `if` this `else` could be the inner `if`'s (the MultiValue reading) or
                    // the block's (WebMV's own): never bound silently
                    if let Some(Stmt { kind: StmtKind::Generic { verb, clauses: inner, .. }, span: inner_sp, .. }) = body.last() {
                        if verb == "if" && inner.last().is_some_and(|c| c.inline.0) {
                            let inner_line = inner_sp.line;
                            let outer_line = opener.line;
                            let at = self.cur_span();
                            self.err(
                                "B0275",
                                at,
                                format!(
                                    "an `else` on its own line after a one-line `if` is ambiguous: it could belong to the one-line `if` on line {} or to the `if` block that starts on line {}; write the inner `if` as a block (`if ... then`, the statements, `end if`) so the `else` belongs to the outer `if`",
                                    inner_line, outer_line
                                ),
                            );
                        }
                    }
                } else if self.name_is("else") {
                    self.err("B0006", opener, "a THEN block must be closed by END before ELSE");
                } else {
                    self.report_unclosed("this block", opener);
                }
            } else {
                inline = true;
                self.depth += 1;
                body = self.parse_inline_body();
                self.depth -= 1;
            }
            self.only_err = restrict;
            clauses.push(Clause { kind, body, inline: Layout(inline), closer: Layout(closer) });
            if closer == 1 {
                break;
            }
        }
        // a bare `end` that closes the last clause is `end if`; one before the next clause (`end else`) is not needed (`else` closes it)
        let n = clauses.len();
        for (sp, at) in bare_here.into_iter() {
            let entry = (sp, if at + 1 == n { "if".to_string() } else { String::new() });
            if strict {
                self.strict_ends.push(entry);
            } else {
                self.bare_ends.push(entry);
            }
        }
        clauses
    }

    // ---------------------------------------------------------------- structured statements

    fn parse_for(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        let mark = self.kwctx.len();
        for k in ["step", "each", "delimiter"] {
            self.kwctx.push(k.into());
        }
        // `for each x in SOURCE where CONDITION by KEY [desc]`: the two clauses belong to a `for each` only
        let each = self.name_is("each");
        if each {
            self.kwctx.push("where".into());
            self.kwctx.push("by".into());
        }
        let saved_in = self.no_in;
        let saved_hdr = self.for_hdr;
        self.no_in = true;
        self.for_hdr = each;
        let items = self.parse_items();
        self.no_in = saved_in;
        self.for_hdr = saved_hdr;
        self.kwctx.truncate(mark);
        let var = for_var(&items);
        self.depth += 1;
        let body = self.parse_block(&["next"]);
        self.depth -= 1;
        let mut closer = Vec::new();
        if self.name_is("next") {
            let nsp = self.cur_span();
            self.bump();
            if !self.at_eol() && !self.is_p(';') {
                if let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
                    if !self.is_kw(n) {
                        let e = self.parse_postfix_primary();
                        if let (Expr::Name(a, _), Some(b)) = (&e, &var) {
                            if a != b {
                                self.err("B0008", nsp, format!("NEXT {} does not match FOR {}", a.to_uppercase(), b.to_uppercase()));
                            }
                        }
                        closer.push(Item::Expr(e));
                    }
                }
            }
        } else {
            self.report_unclosed("FOR", start);
        }
        Stmt { kind: StmtKind::Block { verb: "for".into(), items, body, closer }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// One test of a `CASE` line of `BEGIN CASE expr`: `ELSE`, `IS > v`, `lo TO hi` or a value.
    fn parse_case_test(&mut self) -> CaseTest {
        if self.name_is("else") {
            self.bump();
            return CaseTest::Else;
        }
        if self.name_is("is") && !self.at_closer() {
            let save = self.pos();
            self.bump();
            if let Some((op, n)) = self.peek_cmp() {
                if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge) {
                    for _ in 0..n {
                        self.bump();
                    }
                    let v = self.parse_cat();
                    return CaseTest::Is(op, v);
                }
            }
            self.ti = save.1;
        }
        let lo = self.parse_cat();
        if self.name_is("to") {
            self.bump();
            let hi = self.parse_cat();
            return CaseTest::Range(lo, hi);
        }
        CaseTest::Value(lo)
    }

    fn parse_case(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        self.bump();
        // `BEGIN CASE expr`: value cases; the bare form has boolean cases
        let subject = if !self.at_eol() && !self.is_p(';') {
            let e = self.parse_expr();
            if matches!(e, Expr::Error(_)) {
                self.skip_to_stmt_end();
            }
            Some(e)
        } else {
            None
        };
        self.depth += 1;
        let leading = self.parse_block(&["case", "end"]);
        let mut arms = Vec::new();
        while self.name_is("case") {
            self.bump();
            let mut tests = Vec::new();
            if subject.is_some() {
                loop {
                    let before = self.pos();
                    let t = self.parse_case_test();
                    let bad = matches!(&t, CaseTest::Value(Expr::Error(_)));
                    tests.push(t);
                    if bad || self.pos() == before {
                        self.skip_to_stmt_end();
                        break;
                    }
                    if self.is_p(',') {
                        self.bump();
                        continue;
                    }
                    break;
                }
            } else if self.name_is("else") && (self.peek(1).is_none() || self.peek_p(1, ';')) {
                // CASE ELSE in the bare form is CASE 1
                self.bump();
                tests.push(CaseTest::Else);
            } else {
                let expr = self.parse_expr();
                if matches!(expr, Expr::Error(_)) {
                    self.skip_to_stmt_end();
                }
                tests.push(CaseTest::Bool(expr));
            }
            let body = self.parse_block(&["case", "end"]);
            arms.push(CaseArm { tests, body });
        }
        self.depth -= 1;
        if self.name_is("end") && self.peek_name_is(1, "case") {
            self.bump();
            self.bump();
        } else if self.name_is("end") && !self.peek_name_is(1, "transaction") {
            // a bare `end` closes nothing the language has a word for here: it names the closer (names row 118)
            let sp = self.cur_span();
            self.bump();
            self.bare_ends.push((sp, "case".into()));
        } else {
            self.report_unclosed("BEGIN CASE", start);
        }
        Stmt { kind: StmtKind::Case { subject, leading, arms }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    fn parse_try(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        self.depth += 1;
        let body = self.parse_block(&["catch", "finally", "end"]);
        let mut catches = Vec::new();
        while self.name_is("catch") {
            let catch_sp = self.cur_span();
            self.bump();
            let mark = self.kwctx.len();
            for k in ["dumping", "saving.stack"] {
                self.kwctx.push(k.into());
            }
            let items = self.parse_items();
            self.kwctx.truncate(mark);
            if items.iter().any(|i| matches!(i, Item::Kw(k) if k == "as")) {
                self.new_forms = true;
            }
            let cbody = self.parse_block(&["catch", "finally", "end"]);
            catches.push(Catch { items, body: cbody, span: Layout(catch_sp) });
        }
        let mut finally = None;
        if self.name_is("finally") {
            self.bump();
            finally = Some(self.parse_block(&["end"]));
        }
        self.depth -= 1;
        if self.name_is("end") && self.peek_name_is(1, "try") {
            self.bump();
            self.bump();
        } else {
            self.expect_end("TRY", start);
        }
        Stmt { kind: StmtKind::Try { body, catches, finally }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// `AS type` after the AS: a type name, with `(n)` for DECIMAL(n).  `None` after reporting a missing name.
    fn parse_type_name(&mut self) -> Option<String> {
        if let Some(Token { tok: Tok::Name(t), .. }) = self.tok() {
            let mut t = t.clone();
            self.bump();
            if self.is_p('(') && !self.tok().unwrap().space_before {
                if let (Some(Token { tok: Tok::Num(n), .. }), true) = (self.peek(1).cloned(), self.peek_p(2, ')')) {
                    self.bump();
                    self.bump();
                    self.bump();
                    t = format!("{}({})", t, n);
                }
            }
            Some(t)
        } else {
            let sp = self.cur_span();
            self.err("B0013", sp, "a type name was expected after AS");
            None
        }
    }

    /// `LOCAL a, b = 0, c AS INTEGER`: each name takes its own `AS type` and `= initial value`.
    fn parse_local(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        let mut decls = Vec::new();
        loop {
            if self.at_eol() || self.is_p(';') {
                break;
            }
            let name = match self.tok() {
                Some(Token { tok: Tok::Name(n), .. }) => {
                    let n = n.clone();
                    self.bump();
                    n
                }
                _ => {
                    let sp = self.cur_span();
                    self.err("B0013", sp, "a variable name was expected in LOCAL");
                    self.skip_to_stmt_end();
                    break;
                }
            };
            let mut d = LocalDecl { name, ty: None, init: None };
            loop {
                if self.name_is("as") {
                    self.bump();
                    d.ty = self.parse_type_name();
                } else if self.is_p('=') && d.init.is_none() {
                    self.bump();
                    let e = self.parse_expr();
                    if matches!(e, Expr::Error(_)) {
                        self.skip_to_stmt_end();
                    }
                    d.init = Some(e);
                } else {
                    break;
                }
            }
            decls.push(d);
            if self.is_p(',') {
                self.bump();
                continue;
            }
            break;
        }
        if !self.at_eol() && !self.is_p(';') {
            let sp = self.cur_span();
            self.err("B0003", sp, "unexpected text after the LOCAL declaration");
            self.skip_to_stmt_end();
        }
        Stmt { kind: StmtKind::Local { decls }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// `CONST name = constant-expression`.
    fn parse_const(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        let name = match self.tok() {
            Some(Token { tok: Tok::Name(n), .. }) => n.clone(),
            _ => String::new(),
        };
        self.bump();
        self.bump();
        let value = self.parse_expr();
        if matches!(value, Expr::Error(_)) {
            self.skip_to_stmt_end();
        }
        Stmt { kind: StmtKind::Const { name, value }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// `ENUM name` ... `END ENUM`: members separated by commas or lines, each with an optional `= value`.
    fn parse_enum(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        let name = match self.tok() {
            Some(Token { tok: Tok::Name(n), .. }) => n.clone(),
            _ => String::new(),
        };
        self.bump();
        let mut members: Vec<EnumMember> = Vec::new();
        let mut notes: Vec<(String, String)> = Vec::new();
        let mut closed = false;
        loop {
            if self.eof() {
                break;
            }
            if self.at_eol() {
                let mut c = Vec::new();
                self.finish_line(&mut c);
                for s in c {
                    if let StmtKind::Comment { marker, text, .. } = s.kind {
                        notes.push((marker, text));
                    }
                }
                continue;
            }
            if self.is_p(';') || self.is_p(',') {
                self.bump();
                continue;
            }
            if self.name_is("end") && self.peek_name_is(1, "enum") {
                self.bump();
                self.bump();
                closed = true;
                break;
            }
            match self.tok().map(|t| t.tok.clone()) {
                Some(Tok::Name(m)) => {
                    self.bump();
                    let mut v = None;
                    if self.is_p('=') {
                        self.bump();
                        let e = self.parse_expr();
                        if matches!(e, Expr::Error(_)) {
                            self.skip_to_stmt_end();
                        }
                        v = Some(e);
                    }
                    members.push(EnumMember { name: m, value: v, notes: std::mem::take(&mut notes) });
                }
                _ => {
                    let sp = self.cur_span();
                    self.err("B0013", sp, "an ENUM member name was expected");
                    self.skip_to_stmt_end();
                }
            }
        }
        if !closed {
            self.report_unclosed("ENUM", start);
        }
        Stmt { kind: StmtKind::Enum { name, members, tail: notes }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    fn parse_common(&mut self, start: Span, blank: bool) -> Stmt {
        self.bump();
        let mut name = None;
        if self.is_op("//") {
            self.bump();
        } else if self.is_p('/') {
            self.bump();
            if let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
                name = Some(n.clone());
                self.bump();
            } else {
                let sp = self.cur_span();
                self.err("B0013", sp, "a common block name was expected after /");
            }
            if self.is_p('/') {
                self.bump();
            } else {
                let sp = self.cur_span();
                self.err("B0004", sp, "the closing / of the common block name is missing");
            }
        }
        let mark = self.kwctx.len();
        self.kwctx.push("session".into());
        self.kwctx.push("run".into());
        let mut vars = Vec::new();
        let mut lifetime = None;
        loop {
            if self.at_eol() || self.is_p(';') {
                break;
            }
            if self.is_p(',') {
                self.bump();
                continue;
            }
            if self.name_is("session") || self.name_is("run") {
                if let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
                    lifetime = Some(n.clone());
                }
                self.bump();
                continue;
            }
            let before = self.pos();
            let e = self.parse_postfix_primary();
            let failed = matches!(e, Expr::Error(_));
            vars.push(e);
            if failed || self.pos() == before {
                self.skip_to_stmt_end();
                break;
            }
        }
        self.kwctx.truncate(mark);
        Stmt { kind: StmtKind::Common { name, vars, lifetime }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    fn parse_params(&mut self) -> Vec<Param> {
        let mut params = Vec::new();
        // the opening parenthesis is current
        self.bump();
        if self.is_p(')') {
            self.bump();
            return params;
        }
        loop {
            let mut is_mat = false;
            // BYVAL / BYREF mark how the argument is passed; a parameter that is itself named byval or byref has no name after it
            let mut by = None;
            if (self.name_is("byval") || self.name_is("byref")) && matches!(self.peek(1), Some(Token { tok: Tok::Name(_), .. })) {
                if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() {
                    by = Some(w.clone());
                }
                self.bump();
                // both words on one parameter (`byval byref n`) are kept as written, as `by`'s one text: the checker refuses them (DF-49)
                if (self.name_is("byval") || self.name_is("byref")) && matches!(self.peek(1), Some(Token { tok: Tok::Name(_), .. })) {
                    if let (Some(first), Some(Token { tok: Tok::Name(w), .. })) = (by.as_mut(), self.tok()) {
                        first.push(' ');
                        first.push_str(w);
                    }
                    self.bump();
                }
            }
            if self.name_is("mat") && matches!(self.peek(1), Some(Token { tok: Tok::Name(_), .. })) {
                self.bump();
                is_mat = true;
            }
            let name = match self.tok() {
                Some(Token { tok: Tok::Name(n), .. }) => {
                    let n = n.clone();
                    self.bump();
                    n
                }
                _ => {
                    let sp = self.cur_span();
                    self.err("B0013", sp, "a parameter name was expected");
                    self.skip_to_stmt_end();
                    return params;
                }
            };
            let mut p = Param { is_mat, name, default: None, ty: None, dir: None, by };
            loop {
                if self.is_p('=') {
                    self.bump();
                    // a default is a constant expression: `-1`, `'A'`, `@true`, `1 + 2` (join text with `('a' : 'b')`)
                    let d = self.parse_add();
                    p.default = Some(d);
                } else if self.name_is("as") {
                    self.bump();
                    if let Some(t) = self.parse_type_name() {
                        p.ty = Some(t);
                    }
                } else if self.name_is("in") || self.name_is("out") || self.name_is("inout") {
                    if let Some(Token { tok: Tok::Name(t), .. }) = self.tok() {
                        p.dir = Some(t.clone());
                    }
                    self.bump();
                } else {
                    break;
                }
            }
            params.push(p);
            if self.is_p(',') {
                self.bump();
                continue;
            }
            break;
        }
        if self.is_p(')') {
            self.bump();
        } else {
            let sp = self.cur_span();
            self.err("B0004", sp, "the closing ) of the parameter list is missing");
            self.skip_to_stmt_end();
        }
        params
    }

    fn parse_flags(&mut self) -> Vec<String> {
        let mut flags = Vec::new();
        while let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
            if n == "var.args" || n == "api" {
                flags.push(n.clone());
                self.bump();
            } else if n == "runs" && matches!(self.peek(1), Some(Token { tok: Tok::Name(a), .. }) if a == "as") && matches!(self.peek(2), Some(Token { tok: Tok::Name(_), .. })) {
                // `RUNS AS role`: the definer-rights declaration, kept as one flag `runs as <role>`.
                self.bump();
                self.bump();
                if let Some(Token { tok: Tok::Name(r), .. }) = self.tok() {
                    flags.push(format!("runs as {}", r));
                }
                self.bump();
            } else {
                break;
            }
        }
        flags
    }

    fn parse_header(&mut self, kind: &str, start: Span, blank: bool) -> Stmt {
        // a test declares its parameters with one top-level `subroutine NAME(a, b)` right after its `test 'name'` line (W0)
        let test_params = self.header_seen && self.test_header && !self.test_params && !self.exec_seen && kind == "subroutine";
        if test_params {
            self.test_params = true;
        } else if self.header_seen {
            self.err("B0012", start, "a PROGRAM, SUBROUTINE, FUNCTION or TEST statement has already been processed");
        } else if self.exec_seen {
            if matches!(kind, "subroutine" | "function") {
                self.err(
                    "B0012",
                    start,
                    format!("{} must appear before any executable statement; a routine among other statements is written `{} NAME(...)` ... `end {}` (never closed by `return` or a bare `end`)", kind.to_uppercase(), kind, kind),
                );
            } else {
                self.err("B0012", start, format!("{} must appear before any executable statement", kind.to_uppercase()));
            }
        }
        self.header_seen = true;
        if kind == "test" {
            self.test_header = true;
        }
        self.bump();
        let name = match self.tok() {
            Some(Token { tok: Tok::Name(n), .. }) => {
                let n = n.clone();
                self.bump();
                n
            }
            Some(Token { tok: Tok::Str(s, _), .. }) if kind == "test" => {
                let s = s.clone();
                self.bump();
                s
            }
            _ => {
                if kind != "program" {
                    let sp = self.cur_span();
                    self.err("B0013", sp, format!("a name was expected after {}", kind.to_uppercase()));
                }
                String::new()
            }
        };
        let params = if self.is_p('(') { self.parse_params() } else { Vec::new() };
        let flags = self.parse_flags();
        if !self.at_eol() && !self.is_p(';') {
            let sp = self.cur_span();
            self.err("B0003", sp, "unexpected text after the program header");
            self.skip_to_stmt_end();
        }
        Stmt { kind: StmtKind::Header { kind: kind.to_string(), name, params, flags }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    fn parse_routine(&mut self, start: Span, blank: bool) -> Stmt {
        let mut prefix = Vec::new();
        let mut kind = String::new();
        while let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
            let n = n.clone();
            if matches!(n.as_str(), "local" | "public" | "private" | "restricted" | "safe") {
                prefix.push(n);
                self.bump();
            } else {
                kind = n;
                self.bump();
                break;
            }
        }
        let mut name = String::new();
        if !matches!(kind.as_str(), "create.object" | "destroy.object") {
            if let Some(Token { tok: Tok::Name(n), .. }) = self.tok() {
                name = n.clone();
                self.bump();
            } else {
                let sp = self.cur_span();
                self.err("B0013", sp, "a routine name was expected");
            }
        }
        let params = if self.is_p('(') { self.parse_params() } else { Vec::new() };
        let mut flags = Vec::new();
        // `function name(params) as TYPE`: the kind of the value it returns, kept as the flag `as TYPE`
        if matches!(kind.as_str(), "function") && self.name_is("as") {
            self.bump();
            if let Some(t) = self.parse_type_name() {
                flags.push(format!("as {}", t));
            }
        }
        flags.extend(self.parse_flags());
        // `pure` after the header is the old spelling of `safe` (the checker names it)
        if self.name_is("pure") && matches!(kind.as_str(), "function" | "subroutine") {
            self.bump();
            flags.push("pure".into());
        }
        // the one routine grammar: no `local`, no class member: closed by `end function` / `end subroutine`
        let routine_form = matches!(kind.as_str(), "function" | "subroutine") && prefix.iter().all(|p| p == "safe");
        self.depth += 1;
        let body = self.parse_block(&["end"]);
        self.depth -= 1;
        if self.name_is("end") && self.peek_name_is(1, &kind) {
            self.bump();
            self.bump();
            if routine_form {
                self.new_forms = true;
            }
        } else if self.name_is("end") && !self.peek_name_is(1, "case") && !self.peek_name_is(1, "transaction") && !self.peek_name_is(1, "if") && !self.peek_name_is(1, "try") {
            let sp = self.cur_span();
            self.bump();
            if routine_form {
                self.err("B0240", sp, format!("a {} closes with `end {}`, not a bare `end` (and never `return`)", kind, kind));
            }
        } else {
            self.expect_end("this routine", start);
        }
        Stmt { kind: StmtKind::Routine { prefix, kind, name, params, flags, body }, span: start.join(self.last_end), blank_before: Layout(blank) }
    }

    /// Does `end KIND` close the routine opened on this line (before another routine opens)?  Tells the routine of a file with other
    /// statements (`subroutine name ... end subroutine`) from the old whole-file header (`subroutine name`, no closer of that name).
    fn closer_ahead(&self, kind: &str) -> bool {
        for l in self.lines.iter().skip(self.li + 1) {
            let mut it = l.toks.iter().map(|t| &t.tok);
            match (it.next(), it.next()) {
                (Some(Tok::Name(a)), Some(Tok::Name(b))) if a == "end" && b == kind => return true,
                // another routine's header (`local subroutine b`) before any closer: the `end subroutine` after it is that routine's
                (Some(Tok::Name(a)), Some(Tok::Name(b))) if matches!(a.as_str(), "local" | "public" | "private" | "restricted" | "safe") && matches!(b.as_str(), "subroutine" | "function") => return false,
                // (a variable of a header word's name - `program = 3` - is no header)
                (Some(Tok::Name(a)), next) if matches!(a.as_str(), "function" | "subroutine" | "program") && !matches!(next, Some(Tok::P('=')) | Some(Tok::P('<'))) => return false,
                _ => {}
            }
        }
        false
    }

    // ---------------------------------------------------------------- expressions

    /// Replacement text for the token at `sp` that keeps it apart from the characters around it.
    fn spaced(&self, sp: Span, word: &str) -> String {
        let before = self.src[..sp.start.min(self.src.len())].chars().next_back().is_some_and(|c| !c.is_whitespace());
        let after = self.src[sp.end.min(self.src.len())..].chars().next().is_some_and(|c| !c.is_whitespace());
        format!("{}{}{}", if before { " " } else { "" }, word, if after { " " } else { "" })
    }

    /// Record an old spelling with a one-token (or one-range) rewrite.
    fn old_spelling(&mut self, code: &'static str, from: Span, to: Span, old: &str, new: &str, why: &str) {
        let span = from.join(to);
        let rep = self.spaced(span, new);
        self.removed.push(Removed {
            code,
            span,
            message: format!("{} is removed: write `{}` {}; `wmv basic convert` rewrites it", old, new, why),
            edits: vec![TextEdit { start: span.start, end: span.end, replacement: rep }],
            why_not: None,
            warning: false,
        });
    }

    pub(crate) fn parse_expr(&mut self) -> Expr {
        // an expression inside an expression (a bracket, an argument, an IF's branch, an interpolation) is one level deeper
        let nested = self.in_expr;
        if nested {
            let at = self.cur_span();
            if !self.descend(at) {
                return Expr::Error(at);
            }
        }
        self.in_expr = true;
        let e = self.parse_or_chain();
        self.in_expr = nested;
        if nested {
            self.ascend(1);
        }
        e
    }

    fn parse_or_chain(&mut self) -> Expr {
        let mut lhs = self.parse_cmp();
        let mut links = 0usize;
        loop {
            let tsp = self.cur_span();
            let (op, old): (BinOp, Option<(&str, &str)>) = match self.tok().map(|t| &t.tok) {
                Some(Tok::Name(w)) if w == "and" => (BinOp::And, None),
                Some(Tok::Name(w)) if w == "or" => (BinOp::Or, None),
                Some(Tok::Name(w)) if w == "andalso" => (BinOp::AndAlso, Some(("ANDALSO", "and"))),
                Some(Tok::Name(w)) if w == "orelse" => (BinOp::OrElse, Some(("ORELSE", "or"))),
                Some(Tok::P('&')) => (BinOp::And, Some(("&", "and"))),
                Some(Tok::P('!')) => (BinOp::Or, Some(("!", "or"))),
                _ => break,
            };
            if let Some((o, n)) = old {
                self.old_spelling("B0178", tsp, tsp, o, n, "(and / or stop at the first answer now)");
            }
            self.bump();
            if !self.descend(tsp) {
                break;
            }
            links += 1;
            let rhs = self.parse_cmp();
            let sp = lhs.span().join(rhs.span());
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    fn touching(&self, n: usize, c: char) -> bool {
        matches!(self.peek(n), Some(t) if !t.space_before && t.tok == Tok::P(c))
    }

    fn at_closer(&self) -> bool {
        self.closers.iter().any(|&(l, t)| l == self.li && t == self.ti)
    }

    fn peek_cmp(&self) -> Option<(BinOp, usize)> {
        if self.at_closer() {
            return None;
        }
        let t = self.tok()?;
        match &t.tok {
            Tok::P('=') => {
                if self.touching(1, '<') {
                    Some((BinOp::Le, 2))
                } else if self.touching(1, '>') {
                    Some((BinOp::Ge, 2))
                } else {
                    Some((BinOp::Eq, 1))
                }
            }
            Tok::P('#') => {
                if self.touching(1, '<') {
                    Some((BinOp::Ge, 2))
                } else if self.touching(1, '>') {
                    Some((BinOp::Le, 2))
                } else {
                    Some((BinOp::Ne, 1))
                }
            }
            Tok::P('<') => {
                if self.touching(1, '>') {
                    Some((BinOp::Ne, 2))
                } else if self.touching(1, '=') {
                    Some((BinOp::Le, 2))
                } else {
                    Some((BinOp::Lt, 1))
                }
            }
            Tok::P('>') => {
                if self.touching(1, '<') {
                    Some((BinOp::Ne, 2))
                } else if self.touching(1, '=') {
                    Some((BinOp::Ge, 2))
                } else {
                    Some((BinOp::Gt, 1))
                }
            }
            Tok::P('~') if self.touching(1, '=') => Some((BinOp::ICaseEq, 2)),
            Tok::Name(w) => match w.as_str() {
                "eq" => Some((BinOp::Eq, 1)),
                "ne" => Some((BinOp::Ne, 1)),
                "lt" => Some((BinOp::Lt, 1)),
                "gt" => Some((BinOp::Gt, 1)),
                "le" => Some((BinOp::Le, 1)),
                "ge" => Some((BinOp::Ge, 1)),
                "match" | "matches" => Some((BinOp::Match, 1)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `BETWEEN low AND high` / `IN (a, b)` / `IN list`, each with an optional `NOT` before it: the test the cursor is on.
    fn parse_between_in(&mut self, lhs: Expr) -> Result<Expr, Expr> {
        // `x is invalid`, `x is not empty`: a test of the value itself
        if self.name_is("is") {
            let (neg, at) = if self.peek_name_is(1, "not") { (true, 2) } else { (false, 1) };
            if let Some(Token { tok: Tok::Name(w), .. }) = self.peek(at) {
                if matches!(w.as_str(), "invalid" | "empty") {
                    let what = w.clone();
                    for _ in 0..=at {
                        self.bump();
                    }
                    let sp = lhs.span().join(self.last_end);
                    return Ok(Expr::Is { value: Box::new(lhs), what, negated: neg, span: sp });
                }
            }
        }
        // `x like 'A%'`, `x matches regex 'a+'`, each with an optional `not` before it
        {
            let neg = self.name_is("not");
            let at = usize::from(neg);
            let is_like = self.peek_name_is(at, "like") && self.operand_at(at + 1);
            let is_re = self.peek_name_is(at, "matches") && self.peek_name_is(at + 1, "regex") && self.operand_at(at + 2);
            if is_like || is_re {
                for _ in 0..(at + if is_re { 2 } else { 1 }) {
                    self.bump();
                }
                let pattern = self.parse_cat();
                let sp = lhs.span().join(pattern.span());
                return Ok(Expr::Like { value: Box::new(lhs), pattern: Box::new(pattern), regex: is_re, negated: neg, span: sp });
            }
        }
        let neg =self.name_is("not") && (self.peek_name_is(1, "between") || (self.peek_name_is(1, "in") && !self.no_in));
        let word = if neg { self.peek(1).and_then(|t| if let Tok::Name(w) = &t.tok { Some(w.clone()) } else { None }) } else if self.name_is("between") || (self.name_is("in") && !self.no_in && !self.at_closer()) {
            if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() { Some(w.clone()) } else { None }
        } else {
            None
        };
        let Some(word) = word else { return Err(lhs) };
        if neg {
            self.bump();
        }
        self.bump();
        if word == "between" {
            let low = self.parse_cat();
            if self.name_is("and") {
                self.bump();
            } else {
                let sp = self.cur_span();
                self.err("B0003", sp, "BETWEEN needs AND between its two limits: a between low and high");
            }
            let high = self.parse_cat();
            let sp = lhs.span().join(high.span());
            return Ok(Expr::Between { value: Box::new(lhs), low: Box::new(low), high: Box::new(high), negated: neg, span: sp });
        }
        let items = if self.is_p('(') {
            self.bump();
            self.parse_args(')', false)
        } else {
            vec![self.parse_cat()]
        };
        let sp = lhs.span().join(self.last_end);
        Ok(Expr::In { value: Box::new(lhs), items, negated: neg, span: sp })
    }

    /// Does the token `n` ahead begin an operand (a value, not a word of the statement)?
    fn operand_at(&self, n: usize) -> bool {
        match self.peek(n) {
            Some(Token { tok: Tok::Str(..) | Tok::Num(..) | Tok::At(_) | Tok::IStr(..), .. }) => true,
            Some(Token { tok: Tok::Name(w), .. }) => !self.is_kw(w) && !matches!(w.as_str(), "not" | "is" | "like" | "then" | "else" | "end" | "next" | "where" | "by" | "for"),
            Some(Token { tok: Tok::P(c), .. }) => matches!(c, '(' | '@' | '-' | '+' | '['),
            _ => false,
        }
    }

    /// Does a VALUE start at the token `n` ahead: a string, `$'...'`, a number, a name that is no keyword of the statement, or `(`?
    fn value_starts_at(&self, n: usize) -> bool {
        match self.peek(n) {
            Some(Token { tok: Tok::Str(..) | Tok::IStr(..) | Tok::Num(..), .. }) => true,
            Some(Token { tok: Tok::Name(w), .. }) => !self.is_kw(w),
            Some(Token { tok: Tok::P('('), .. }) => true,
            _ => false,
        }
    }

    fn parse_cmp(&mut self) -> Expr {
        // `any order.tags = 'red'`, `every order.lines.qty > 0`, `no order.lines.shipped = false`: a quantifier on ONE comparison
        if let Some(Token { tok: Tok::Name(w), .. }) = self.tok() {
            if matches!(w.as_str(), "any" | "every" | "no") && !self.at_closer() && self.operand_at(1) && !self.touching(1, '(') {
                let word = w.clone();
                let start = self.cur_span();
                self.bump();
                let cmp = self.parse_cmp();
                let sp = start.join(cmp.span());
                return Expr::Quant { word, cmp: Box::new(cmp), span: sp };
            }
        }
        let mut lhs = self.parse_cat();
        let mut links = 0usize;
        loop {
            let at = self.cur_span();
            match self.parse_between_in(lhs) {
                Ok(e) => {
                    lhs = e;
                    if !self.descend(at) {
                        break;
                    }
                    links += 1;
                    continue;
                }
                Err(e) => lhs = e,
            }
            let Some((op, n)) = self.peek_cmp() else { break };
            let from = self.cur_span();
            for _ in 0..n {
                self.bump();
            }
            let to = self.last_end;
            if !self.descend(from) {
                break;
            }
            links += 1;
            let rhs = self.parse_cat();
            let sp = lhs.span().join(rhs.span());
            let text = self.src.get(from.start..to.end).unwrap_or("").to_string();
            let canon = if op == BinOp::Match { "matches" } else { op.text() };
            if op == BinOp::ICaseEq {
                self.removed.push(self.icase_removed(&lhs, &rhs, sp));
            } else if !text.eq_ignore_ascii_case(canon) {
                let old = text.to_ascii_uppercase();
                self.old_spelling("B0177", from, to, &old, canon, "(one spelling for each comparison)");
            }
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    /// `a ~= b` is removed: `upcase(a) = upcase(b)` says the same.  Rewritten when both sides are plain values
    /// (a name, a literal, a field of one): a function call on a side would run twice.
    fn icase_removed(&self, l: &Expr, r: &Expr, sp: Span) -> Removed {
        fn plain(e: &Expr) -> bool {
            match e {
                Expr::Name(..) | Expr::Num(..) | Expr::Str(..) | Expr::At(..) => true,
                Expr::Field(b, a, _) | Expr::Substr(b, a, _) => plain(b) && a.iter().all(plain),
                Expr::Paren(x, _) => plain(x),
                _ => false,
            }
        }
        let text = |e: &Expr| self.src.get(e.span().start..e.span().end).unwrap_or("").to_string();
        let message = "~= (compare ignoring case) is removed: write `upcase(a) = upcase(b)`, or a compare function; `wmv basic convert` rewrites it when both sides are plain values".to_string();
        if plain(l) && plain(r) {
            Removed {
                code: "B0181",
                span: sp,
                message,
                edits: vec![TextEdit { start: sp.start, end: sp.end, replacement: format!("upcase({}) = upcase({})", text(l), text(r)) }],
                why_not: None,
                warning: false,
            }
        } else {
            Removed { code: "B0181", span: sp, message, edits: vec![], why_not: Some("a side of ~= calls a function, which would run twice".into()), warning: false }
        }
    }

    fn colon_is_trailing(&self) -> bool {
        match self.peek(1) {
            None => true,
            Some(t) => match &t.tok {
                Tok::P(';') | Tok::P(',') | Tok::P(')') => true,
                Tok::Name(w) => RESERVED.contains(&w.as_str()) && !matches!(w.as_str(), "next") || self.kwctx.iter().any(|k| k == w),
                _ => false,
            },
        }
    }

    fn parse_cat(&mut self) -> Expr {
        let mut lhs = self.parse_fmt();
        let mut links = 0usize;
        loop {
            let is_cat = self.is_p(':') || self.name_is("cat");
            if !is_cat || (self.is_p(':') && self.colon_is_trailing()) {
                break;
            }
            let at = self.cur_span();
            if self.name_is("cat") {
                self.old_spelling("B0180", at, at, "CAT", ":", "(one spelling for joining text)");
            }
            self.bump();
            if !self.descend(at) {
                break;
            }
            links += 1;
            let rhs = self.parse_fmt();
            let sp = lhs.span().join(rhs.span());
            lhs = Expr::Binary(BinOp::Cat, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    fn juxtaposition_ahead(&self) -> bool {
        if self.no_fmt || self.at_closer() {
            return false;
        }
        match self.tok() {
            Some(Token { tok: Tok::Str(..), .. }) => true,
            Some(Token { tok: Tok::P('('), space_before: true, .. }) => true,
            Some(Token { tok: Tok::Name(w), .. }) => {
                !self.is_kw(w)
                    && self.name_can_follow(w)
                    && !(w == "not" && (self.peek_name_is(1, "between") || self.peek_name_is(1, "in") || self.peek_name_is(1, "like") || self.peek_name_is(1, "matches")))
                    && !(w == "like" && self.operand_at(1))
                    && !(w == "is" && (self.peek_name_is(1, "invalid") || self.peek_name_is(1, "empty") || self.peek_name_is(1, "not")))
            }
            _ => false,
        }
    }

    fn name_can_follow(&self, w: &str) -> bool {
        // statement-starting words after a value on the same line are not format qualifiers
        !matches!(w, "end" | "begin" | "case" | "catch")
    }

    fn parse_fmt(&mut self) -> Expr {
        let mut lhs = self.parse_add();
        let mut links = 0usize;
        while self.juxtaposition_ahead() {
            let at = self.cur_span();
            if !self.descend(at) {
                break;
            }
            links += 1;
            let rhs = self.parse_add();
            if matches!(rhs, Expr::Error(_)) {
                break;
            }
            let sp = lhs.span().join(rhs.span());
            let l_text = self.src.get(lhs.span().start..lhs.span().end).unwrap_or("").to_string();
            let r_text = self.src.get(rhs.span().start..rhs.span().end).unwrap_or("").to_string();
            // a literal mask becomes the options it says; any other right side has no rewrite
            let rewrite: Result<String, String> = match &rhs {
                Expr::Str(m, _, _) => crate::mask::mask_to_options(m).map(|o| if o.is_empty() { format!("format({})", l_text) } else { format!("format({}, {})", l_text, o) }),
                _ => Err("the format is not a literal mask: write the options of format (decimals, width, align, fill) by hand".to_string()),
            };
            let _ = &r_text;
            let (edits, why_not) = match rewrite {
                Ok(t) => (vec![TextEdit { start: sp.start, end: sp.end, replacement: t }], None),
                Err(w) => (vec![], Some(w)),
            };
            self.removed.push(Removed {
                code: "B0182",
                span: sp,
                message: "a value followed by a format (`x 'R2'`) is removed: write format(x, decimals = 2, width = 8) (the options replace the mask); `wmv basic convert` rewrites it".into(),
                edits,
                why_not,
                warning: false,
            });
            lhs = Expr::Format(Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    fn parse_add(&mut self) -> Expr {
        let mut lhs = self.parse_mul();
        let mut links = 0usize;
        loop {
            let op = match self.tok().map(|t| &t.tok) {
                Some(Tok::P('+')) => BinOp::Add,
                Some(Tok::P('-')) => BinOp::Sub,
                _ => break,
            };
            let at = self.cur_span();
            self.bump();
            if !self.descend(at) {
                break;
            }
            links += 1;
            let rhs = self.parse_mul();
            let sp = lhs.span().join(rhs.span());
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    fn parse_mul(&mut self) -> Expr {
        let mut lhs = self.parse_pow();
        let mut links = 0usize;
        loop {
            let op = match self.tok().map(|t| &t.tok) {
                Some(Tok::P('*')) => BinOp::Mul,
                Some(Tok::P('/')) => BinOp::Div,
                Some(Tok::Op("//")) => BinOp::IDiv,
                _ => break,
            };
            let at = self.cur_span();
            self.bump();
            if !self.descend(at) {
                break;
            }
            links += 1;
            let rhs = self.parse_pow();
            let sp = lhs.span().join(rhs.span());
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    fn parse_pow(&mut self) -> Expr {
        let mut lhs = self.parse_unary_item();
        let mut links = 0usize;
        loop {
            if !(self.is_op("**") || self.is_p('^')) {
                break;
            }
            let at = self.cur_span();
            if self.is_p('^') {
                self.old_spelling("B0179", at, at, "^", "**", "(one spelling for power)");
            }
            self.bump();
            if !self.descend(at) {
                break;
            }
            links += 1;
            let rhs = self.parse_unary_item();
            let sp = lhs.span().join(rhs.span());
            lhs = Expr::Binary(BinOp::Pow, Box::new(lhs), Box::new(rhs), sp);
        }
        self.ascend(links);
        lhs
    }

    pub(crate) fn parse_unary_item(&mut self) -> Expr {
        let sp0 = self.cur_span();
        if self.is_p('-') || self.is_p('+') {
            let op = if self.is_p('-') { UnOp::Neg } else { UnOp::Plus };
            self.bump();
            if !self.descend(sp0) {
                return Expr::Error(sp0);
            }
            let e = self.parse_unary_item();
            self.ascend(1);
            let sp = sp0.join(e.span());
            return Expr::Unary(op, Box::new(e), sp);
        }
        if self.name_is("not") && !(self.peek_p(1, '(') && !self.peek(1).unwrap().space_before) {
            self.bump();
            if !self.descend(sp0) {
                return Expr::Error(sp0);
            }
            let e = self.parse_unary_item();
            self.ascend(1);
            let sp = sp0.join(e.span());
            return Expr::Unary(UnOp::Not, Box::new(e), sp);
        }
        self.parse_postfix_primary()
    }

    /// Scan for the `>` that closes a field reference opened at the current `<`.
    fn find_field_close(&self) -> Option<usize> {
        let toks = &self.lines[self.li].toks;
        let mut depth = 0i32;
        let mut angle = 1i32;
        let mut i = self.ti + 1;
        // `<>` and `<=` are comparison operators, not the start of a reference
        match toks.get(i) {
            Some(t) if !t.space_before && (t.tok == Tok::P('>') || t.tok == Tok::P('=')) => return None,
            None => return None,
            _ => {}
        }
        while i < toks.len() {
            let t = &toks[i];
            match &t.tok {
                Tok::P('(') | Tok::P('[') | Tok::P('{') => depth += 1,
                Tok::P(')') | Tok::P(']') | Tok::P('}') => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                Tok::P('<') if depth == 0 => {
                    let prev = &toks[i - 1];
                    let operand_before = matches!(prev.tok, Tok::Name(_) | Tok::At(_) | Tok::P('>') | Tok::P(')') | Tok::P(']') | Tok::P('}') | Tok::Str(..));
                    let nxt_op = toks.get(i + 1).is_some_and(|n| !n.space_before && (n.tok == Tok::P('>') || n.tok == Tok::P('=')));
                    if !t.space_before && operand_before && !nxt_op {
                        angle += 1;
                    }
                }
                Tok::P('>') if depth == 0 => {
                    // `><` is a comparison between two parts, not a close followed by `<`
                    angle -= 1;
                    if angle == 0 {
                        return Some(i);
                    }
                }
                Tok::Name(w) if depth == 0 && matches!(w.as_str(), "then" | "else" | "to" | "from" | "locked" | "do" | "until" | "while") => return None,
                _ => {}
            }
            i += 1;
        }
        None
    }

    fn postfixable(e: &Expr) -> bool {
        matches!(
            e,
            Expr::Name(..)
                | Expr::At(..)
                | Expr::Call(..)
                | Expr::Field(..)
                | Expr::Catalog { .. }
                | Expr::Substr(..)
                | Expr::Coll(..)
                | Expr::Member(..)
                | Expr::Arrow(..)
                | Expr::Dot(..)
                | Expr::Paren(..)
                | Expr::Str(..)
        )
    }

    /// The links of a dotted word.  `raw` is its lower-case source spelling after the operator that led to it (`lines..count` after the
    /// `.` of `order.lines..count`), `tok` the span of the whole token and `off` where `raw` starts inside it.  A name between single
    /// dots is data (`Dot`); a name after `..` is a function of the value so far (`Member`); a `(` after the last name gives it its
    /// arguments.  `func` says the first link follows a `..`.
    fn dotted_chain(&mut self, mut e: Expr, mut func: bool, raw: &str, tok: Span, off: usize) -> Expr {
        let segs: Vec<&str> = raw.split('.').collect();
        let n = segs.len();
        let mut at = off;
        for (i, seg) in segs.iter().enumerate() {
            let end = at + seg.len();
            if seg.is_empty() {
                if func || i + 1 == n {
                    let sp = Span { start: tok.start + at, end: tok.start + at + 1, line: tok.line, col: tok.col + at as u32 };
                    if self.is_p('{') {
                        // `order..{x}`: a function of a value is written, never computed (names stage 5)
                        self.err("B0013", sp, "a member name was expected after the dot: a `..` member is written out, only the names of data are computed (`order{x}` names a field)");
                    } else {
                        self.err("B0013", sp, "a member name was expected after the dot");
                    }
                    return Expr::Error(sp);
                }
                func = true;
                at = end + 1;
                continue;
            }
            let upto = Span { start: tok.start, end: tok.start + end, line: tok.line, col: tok.col };
            let mut sp = e.span().join(upto);
            let args = if i + 1 == n && self.is_p('(') && !self.tok().is_some_and(|t| t.space_before) {
                self.bump();
                let a = self.parse_args(')', false);
                sp = sp.join(self.last_end);
                Some(a)
            } else {
                None
            };
            // a function's name is lower case like every name; a data name keeps its case (a key of a collection matches exactly)
            e = if func {
                // a built-in spelled with `_` is the machine's canonical name (`starts_with` is `starts.with`), as in a call
                let lower = seg.to_ascii_lowercase();
                let lower = crate::tables::canonical(&lower).map(String::from).unwrap_or(lower);
                Expr::Member(Box::new(e), lower, args, sp)
            } else { Expr::Dot(Box::new(e), seg.to_string(), args, sp) };
            func = false;
            at = end + 1;
        }
        e
    }

    pub(crate) fn parse_postfix_primary(&mut self) -> Expr {
        let mut e = self.parse_primary();
        if matches!(e, Expr::Error(_)) {
            return e;
        }
        // each postfix (`[..]`, `{..}`, `->name`, `<..>`) wraps the tree one level deeper: counted like a link of a chain
        let mut links = 0usize;
        loop {
            let sp0 = e.span();
            if self.is_p('[') && Self::postfixable(&e) {
                if !self.descend(sp0) {
                    break;
                }
                links += 1;
                self.bump();
                let args = self.parse_args(']', true);
                let sp = sp0.join(self.last_end);
                e = Expr::Substr(Box::new(e), args, sp);
            } else if self.is_p('{') && Self::postfixable(&e) {
                if !self.descend(sp0) {
                    break;
                }
                links += 1;
                self.bump();
                let args = self.parse_args('}', false);
                let sp = sp0.join(self.last_end);
                e = Expr::Coll(Box::new(e), args, sp);
            } else if self.is_op("->") {
                // still read (an old program is parsed, formatted, converted); the checker refuses it naming `..` and `.`
                if !self.descend(sp0) {
                    break;
                }
                links += 1;
                self.bump();
                let name = match self.tok() {
                    Some(Token { tok: Tok::Name(n), .. }) => {
                        let n = n.clone();
                        self.bump();
                        n
                    }
                    _ => {
                        let sp = self.cur_span();
                        self.err("B0013", sp, "a member name was expected after ->");
                        self.ascend(links);
                        return Expr::Error(sp);
                    }
                };
                let args = if self.is_p('(') && !self.tok().unwrap().space_before {
                    self.bump();
                    Some(self.parse_args(')', false))
                } else {
                    None
                };
                let sp = sp0.join(self.last_end);
                e = Expr::Arrow(Box::new(e), name, args, sp);
            } else if (self.is_op("..") || self.is_p('.')) && !self.tok().unwrap().space_before {
                // `f(x)..g`, `order.lines[1].qty`: a member after something that is not a name
                if !self.descend(sp0) {
                    break;
                }
                links += 1;
                let func = self.is_op("..");
                let dot = self.bump();
                match self.tok().cloned() {
                    Some(nt @ Token { tok: Tok::Name(_), space_before: false, .. }) => {
                        self.bump();
                        let _ = dot;
                        e = self.dotted_chain(e, func, &nt.raw, nt.span, 0);
                    }
                    _ => {
                        let sp = self.cur_span();
                        let computed = func && self.is_p('{');
                        self.err(
                            "B0013",
                            sp,
                            if computed {
                                "a member name was expected after `..`: a `..` member is written out, only the names of data are computed (`order{x}` names a field)"
                            } else if func {
                                "a member name was expected after `..`"
                            } else {
                                "a member name was expected after `.`"
                            },
                        );
                        self.ascend(links);
                        return Expr::Error(sp);
                    }
                }
            } else if self.is_p('<') && !self.tok().unwrap().space_before && Self::postfixable(&e) {
                match self.find_field_close() {
                    Some(close) => {
                        if !self.descend(sp0) {
                            break;
                        }
                        links += 1;
                        let ambiguous_after =self.lines[self.li].toks.get(close + 1).is_some_and(|t| {
                            !t.space_before && matches!(t.tok, Tok::Name(_) | Tok::Num(_) | Tok::Str(..))
                        });
                        let open_sp = self.cur_span();
                        self.bump();
                        self.closers.push((self.li, close));
                        // REC<FILE::FIELD>
                        let toks = &self.lines[self.li].toks;
                        let is_cat = matches!(
                            (toks.get(self.ti), toks.get(self.ti + 1), toks.get(self.ti + 2)),
                            (Some(Token { tok: Tok::Name(_), .. }), Some(Token { tok: Tok::Op("::"), .. }), Some(Token { tok: Tok::Name(_), .. }))
                        ) && self.ti + 3 == close;
                        if is_cat {
                            let file = match &toks[self.ti].tok {
                                Tok::Name(n) => n.clone(),
                                _ => unreachable!(),
                            };
                            let field = match &toks[self.ti + 2].tok {
                                Tok::Name(n) => n.clone(),
                                _ => unreachable!(),
                            };
                            self.ti = close + 1;
                            self.last_end = self.lines[self.li].toks[close].span;
                            self.closers.pop();
                            let sp = sp0.join(self.last_end);
                            e = Expr::Catalog { rec: Box::new(e), file, field, span: sp };
                            continue;
                        }
                        let mut args = Vec::new();
                        loop {
                            let before = self.pos();
                            let a = self.parse_expr();
                            let failed = matches!(a, Expr::Error(_));
                            args.push(a);
                            if self.is_p(',') {
                                self.bump();
                                continue;
                            }
                            if failed || self.pos() == before {
                                break;
                            }
                            break;
                        }
                        // move to the closer found by the scan, whatever was left unparsed
                        if self.ti != close {
                            if self.ti < close {
                                let sp = self.cur_span();
                                self.err("B0003", sp, "unexpected text inside the field reference");
                            }
                            self.ti = close;
                        }
                        self.bump();
                        self.closers.pop();
                        let has_cmp = args.iter().any(|a| matches!(a, Expr::Binary(op, ..) if op.level() >= 6));
                        if has_cmp || ambiguous_after {
                            self.err(
                                "B0015",
                                open_sp,
                                "ambiguous '<': this can be a field reference or a comparison; put spaces around '<' for a comparison, or parenthesise the contents of the field reference",
                            );
                        }
                        let sp = sp0.join(self.last_end);
                        e = Expr::Field(Box::new(e), args, sp);
                    }
                    None => break,
                }
            } else {
                break;
            }
        }
        self.ascend(links);
        e
    }

    fn parse_args(&mut self, close: char, allow_star: bool) -> Vec<Expr> {
        let mut args = Vec::new();
        if self.is_p(close) {
            self.bump();
            return args;
        }
        let saved_nofmt = self.no_fmt;
        let saved_in = self.no_in;
        self.no_fmt = false;
        self.no_in = false;
        self.nest += 1;
        loop {
            if allow_star && self.is_p('*') && (self.peek_p(1, ',') || self.peek_p(1, close)) {
                let sp = self.cur_span();
                self.bump();
                args.push(Expr::Star(sp));
            } else {
                let before = self.pos();
                let a = self.parse_expr();
                let failed = matches!(a, Expr::Error(_));
                args.push(a);
                if failed || self.pos() == before {
                    break;
                }
            }
            if self.is_p(',') {
                self.bump();
                continue;
            }
            break;
        }
        self.nest -= 1;
        self.no_fmt = saved_nofmt;
        self.no_in = saved_in;
        if self.is_p(close) {
            self.bump();
        } else {
            let sp = self.cur_span();
            self.err("B0004", sp, format!("mismatched brackets: {:?} expected", close));
        }
        args
    }

    /// The arguments of `sum(...)`, `any(...)`, `every(...)`, `no(...)`, `count(...)`, `select(...)`; the cursor is after the `(`.  The first
    /// argument may be one of the two shapes over rows: the value shape `EXPR for NAME in COLL [where FILTER]` or the filter shape
    /// `NAME in COLL [where FILTER]`; anything else is read as the ordinary arguments of a call.
    fn parse_over_args(&mut self) -> Vec<Expr> {
        if self.is_p(')') {
            self.bump();
            return Vec::new();
        }
        let saved_nofmt = self.no_fmt;
        let saved_in = self.no_in;
        self.no_fmt = false;
        self.no_in = false;
        self.nest += 1;
        let mark = self.kwctx.len();
        self.kwctx.push("for".into());
        self.kwctx.push("where".into());
        let start = self.cur_span();
        let first = self.parse_expr();
        let mut args: Vec<Expr> = Vec::new();
        let mut ok = !matches!(first, Expr::Error(_));
        if self.name_is("for") && ok {
            self.bump();
            if self.name_is("each") {
                let sp = self.cur_span();
                self.err("B0231", sp, "inside the brackets it is `for`, never `for each`: write `sum(line.qty for line in order.lines)`");
                self.bump();
            }
            let vspan = self.cur_span();
            let var = match self.tok() {
                Some(Token { tok: Tok::Name(n), .. }) if !self.is_kw(n) => {
                    let n = n.clone();
                    self.bump();
                    n
                }
                _ => {
                    self.err("B0003", vspan, "a name was expected after `for`: `EXPR for NAME in COLLECTION`");
                    ok = false;
                    String::new()
                }
            };
            if ok && self.name_is("in") {
                self.bump();
                let coll = self.parse_cat();
                let filter = if self.name_is("where") {
                    self.bump();
                    Some(Box::new(self.parse_expr()))
                } else {
                    None
                };
                let sp = start.join(self.last_end);
                args.push(Expr::Over { value: Some(Box::new(first)), var, var_span: vspan, coll: Box::new(coll), filter, span: sp });
            } else if ok {
                let sp = self.cur_span();
                self.err("B0003", sp, "IN was expected: `EXPR for NAME in COLLECTION`");
                ok = false;
            }
        } else if ok {
            // `NAME in COLL [where FILTER]` reads as a membership test `NAME in COLL`: the filter shape
            match first {
                Expr::In { value, mut items, negated: false, .. } if matches!(*value, Expr::Name(..)) && items.len() == 1 && (self.name_is("where") || self.is_p(')')) => {
                    let Expr::Name(var, vspan) = *value else { unreachable!() };
                    let coll = items.remove(0);
                    let filter = if self.name_is("where") {
                        self.bump();
                        Some(Box::new(self.parse_expr()))
                    } else {
                        None
                    };
                    let sp = start.join(self.last_end);
                    args.push(Expr::Over { value: None, var, var_span: vspan, coll: Box::new(coll), filter, span: sp });
                }
                other => args.push(other),
            }
        } else {
            args.push(first);
        }
        self.kwctx.truncate(mark);
        if ok {
            while self.is_p(',') {
                self.bump();
                let before = self.pos();
                let a = self.parse_expr();
                let failed = matches!(a, Expr::Error(_));
                args.push(a);
                if failed || self.pos() == before {
                    break;
                }
            }
        }
        self.nest -= 1;
        self.no_fmt = saved_nofmt;
        self.no_in = saved_in;
        if self.is_p(')') {
            self.bump();
        } else {
            let sp = self.cur_span();
            self.err("B0004", sp, "mismatched brackets: ')' expected");
        }
        args
    }

    /// `COLLECTION { key: value, ... }`; the cursor is on `collection`.
    fn parse_coll_lit(&mut self, start: Span, opening: usize) -> Expr {
        for _ in 0..opening {
            self.bump();
        }
        let saved = self.no_fmt;
        self.no_fmt = false;
        self.nest += 1;
        let mut entries: Vec<(String, Expr)> = Vec::new();
        loop {
            if self.is_p('}') {
                break;
            }
            let key = match self.tok() {
                // a bare key keeps the case it is written in: data keys are exact (`userName` is not `username`)
                Some(Token { tok: Tok::Name(_), raw, .. }) => raw.clone(),
                Some(Token { tok: Tok::Str(s, _), .. }) => s.clone(),
                _ => {
                    let sp = self.cur_span();
                    self.err("B0013", sp, "a key (a name or a string) was expected in the collection literal");
                    break;
                }
            };
            self.bump();
            if self.is_p(':') {
                self.bump();
            } else {
                let sp = self.cur_span();
                self.err("B0003", sp, "a colon was expected after the key in the collection literal");
                break;
            }
            let before = self.pos();
            let v = self.parse_expr();
            let failed = matches!(v, Expr::Error(_));
            entries.push((key, v));
            if failed || self.pos() == before {
                break;
            }
            if self.is_p(',') {
                self.bump();
                continue;
            }
            break;
        }
        self.nest -= 1;
        self.no_fmt = saved;
        if self.is_p('}') {
            self.bump();
        } else {
            let sp = self.cur_span();
            self.err("B0004", sp, "mismatched brackets: } expected");
        }
        Expr::CollLit(entries, start.join(self.last_end))
    }

    /// `$'text {expr} text'`: split into text and expressions (`{{` and `}}` are literal braces).
    fn parse_interp(&mut self, text: &str, d: char, sp: Span) -> Expr {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let n = chars.len();
        let mut parts: Vec<InterpPart> = Vec::new();
        let mut cur = String::new();
        let mut i = 0usize;
        while i < n {
            let c = chars[i].1;
            if c == '{' {
                if i + 1 < n && chars[i + 1].1 == '{' {
                    cur.push('{');
                    i += 2;
                    continue;
                }
                // the matching `}`, skipping brackets and quoted text inside the expression
                let mut depth = 1;
                let mut j = i + 1;
                let mut q: Option<char> = None;
                while j < n {
                    let ch = chars[j].1;
                    match q {
                        Some(qq) => {
                            if ch == qq {
                                q = None;
                            }
                        }
                        None => match ch {
                            '\'' | '"' => q = Some(ch),
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        },
                    }
                    j += 1;
                }
                if j >= n {
                    self.err("B0020", sp, "unmatched { in an interpolated string: close it with } (write {{ for a literal brace)");
                    return Expr::Error(sp);
                }
                let from = chars[i + 1].0;
                let to = chars[j].0;
                let inner = &text[from..to];
                if inner.trim().is_empty() {
                    self.err("B0021", sp, "an interpolated string has an empty {}: put an expression between the braces (write {{}} for literal braces)");
                    return Expr::Error(sp);
                }
                if !cur.is_empty() {
                    parts.push(InterpPart::Text(std::mem::take(&mut cur)));
                }
                // the expression is read as its own fragment, with positions that point into the source
                let mut errs: Vec<ParseError> = Vec::new();
                let col0 = sp.col - 1 + 2 + (i as u32 + 1);
                let line = crate::lexer::lex_fragment(inner, sp.start + 2 + from, sp.line, col0, &mut errs);
                let mut sub = Parser {
                    old_else: self.old_else,
                    if_then_at: Vec::new(),
                    clauses_of_if: false,
                    line_elses: Vec::new(),
                    legacy_dots: self.legacy_dots,
                    src: self.src,
                    lines: vec![line],
                    li: 0,
                    ti: 0,
                    errors: errs,
                    kwctx: self.kwctx.clone(),
                    no_fmt: false,
                    last_end: Span::default(),
                    closers: Vec::new(),
                    depth: self.depth,
                    exec_seen: false,
                    header_seen: false,
                    test_header: false,
                    test_params: false,
                    in_cond: false,
                    eof_reported: false,
                    nest: 1,
                    only_err: false,
                    removed: Vec::new(),
                    no_in: false,
                    for_hdr: false,
                    level: self.level,
                    in_expr: true,
                    aborted: false,
                    new_forms: false,
                    bare_ends: Vec::new(),
                    strict_clauses: false,
                    strict_ends: Vec::new(),
                };
                let e = sub.parse_expr();
                if sub.aborted {
                    self.aborted = true;
                }
                if !sub.at_eol() && !sub.eof() {
                    let s2 = sub.cur_span();
                    sub.errors.push(ParseError { code: "B0022", span: s2, message: "unexpected text inside {} of an interpolated string: it holds one expression".into() });
                }
                self.errors.append(&mut sub.errors);
                self.removed.append(&mut sub.removed);
                parts.push(InterpPart::Expr(e));
                i = j + 1;
            } else if c == '}' {
                if i + 1 < n && chars[i + 1].1 == '}' {
                    cur.push('}');
                    i += 2;
                    continue;
                }
                self.err("B0020", sp, "unmatched } in an interpolated string: open it with { (write }} for a literal brace)");
                return Expr::Error(sp);
            } else {
                cur.push(c);
                i += 1;
            }
        }
        if !cur.is_empty() || parts.is_empty() {
            parts.push(InterpPart::Text(cur));
        }
        Expr::Interp(parts, Layout(d), sp)
    }

    fn parse_primary(&mut self) -> Expr {
        let sp = self.cur_span();
        let Some(t) = self.tok().cloned() else {
            self.err("B0003", sp, "data item or constant not found where expected");
            return Expr::Error(sp);
        };
        match t.tok {
            Tok::Num(n) => {
                self.bump();
                Expr::Num(n, t.span)
            }
            Tok::Str(s, d) => {
                self.bump();
                Expr::Str(s, Layout(d), t.span)
            }
            Tok::UStr(_) => {
                self.bump();
                Expr::Error(t.span)
            }
            Tok::IStr(s, d) => {
                self.bump();
                self.parse_interp(&s, d, t.span)
            }
            Tok::P('[') => {
                self.bump();
                let args = self.parse_args(']', false);
                let s = t.span.join(self.last_end);
                Expr::ListLit(args, s)
            }
            Tok::At(n) => {
                self.bump();
                if self.is_p('(') && !self.tok().unwrap().space_before {
                    self.bump();
                    let args = self.parse_args(')', false);
                    let s = t.span.join(self.last_end);
                    Expr::Call(format!("@{}", n), args, s)
                } else {
                    Expr::At(n, t.span)
                }
            }
            Tok::P('@') => {
                self.bump();
                if self.is_p('(') {
                    self.bump();
                    let args = self.parse_args(')', false);
                    let s = t.span.join(self.last_end);
                    Expr::AtCall(args, s)
                } else {
                    self.err("B0003", t.span, "'@' must be followed by a name or a bracket");
                    Expr::Error(t.span)
                }
            }
            // `{ key: value, ... }`: a collection (a row for `add order.lines, { product: 'pen', qty: 2 }`); `{field}` is a dictionary field
            Tok::P('{')
                if self.peek_p(1, '}') || (matches!(self.peek(1), Some(Token { tok: Tok::Name(_) | Tok::Str(..), .. })) && self.peek_p(2, ':')) =>
            {
                self.parse_coll_lit(t.span, 1)
            }
            Tok::P('{') => {
                self.bump();
                let name = match self.tok() {
                    Some(Token { tok: Tok::Name(n), .. }) => {
                        let n = n.clone();
                        self.bump();
                        n
                    }
                    _ => {
                        self.err("B0013", t.span, "a dictionary field name was expected after {");
                        return Expr::Error(t.span);
                    }
                };
                if self.is_p('}') {
                    self.bump();
                } else {
                    let s2 = self.cur_span();
                    self.err("B0004", s2, "mismatched brackets: } expected");
                }
                Expr::DictField(name, t.span.join(self.last_end))
            }
            Tok::P('(') => {
                self.bump();
                let saved = self.no_fmt;
                let saved_in = self.no_in;
                self.no_fmt = false;
                self.no_in = false;
                self.nest += 1;
                let e = self.parse_expr();
                self.nest -= 1;
                self.no_fmt = saved;
                self.no_in = saved_in;
                if self.is_p(')') {
                    self.bump();
                } else {
                    let s2 = self.cur_span();
                    self.err("B0004", s2, "mismatched brackets: ) expected");
                }
                let s = t.span.join(self.last_end);
                Expr::Paren(Box::new(e), s)
            }
            Tok::Name(w) => {
                if matches!(w.as_str(), "and" | "or" | "andalso" | "orelse") {
                    self.err("B0003", sp, format!("data item or constant not found where expected (found operator {})", w.to_uppercase()));
                    return Expr::Error(sp);
                }
                if w == "if" {
                    self.bump();
                    let c = self.parse_expr();
                    if !self.name_is("then") {
                        let s2 = self.cur_span();
                        self.err("B0014", s2, "THEN not found where expected in conditional expression");
                        return Expr::Error(sp);
                    }
                    self.bump();
                    let a = self.parse_expr();
                    if !self.name_is("else") {
                        let s2 = self.cur_span();
                        self.err("B0014", s2, "ELSE not found where expected in conditional expression");
                        return Expr::Error(sp);
                    }
                    self.bump();
                    let b = self.parse_expr();
                    let s = sp.join(self.last_end);
                    return Expr::IfExpr(Box::new(c), Box::new(a), Box::new(b), s);
                }
                if w == "mat" {
                    if let Some(Token { tok: Tok::Name(m), .. }) = self.peek(1).cloned() {
                        if !self.is_kw(&m) {
                            self.bump();
                            let nm = self.bump();
                            return Expr::Mat(m, sp.join(nm.span));
                        }
                    }
                }
                // `COLLECTION { key: value, ... }`: a literal only when the brace holds `key:` pairs (or nothing)
                if w == "collection"
                    && self.peek_p(1, '{')
                    && (self.peek_p(2, '}') || (matches!(self.peek(2), Some(Token { tok: Tok::Name(_) | Tok::Str(..), .. })) && self.peek_p(3, ':')))
                {
                    return self.parse_coll_lit(t.span, 2);
                }
                if self.nest == 0 && w != "on" && self.is_kw(&w) && RESERVED.contains(&w.as_str()) {
                    self.err("B0003", sp, format!("data item or constant not found where expected (found {})", w.to_uppercase()));
                    return Expr::Error(sp);
                }
                self.bump();
                // a word written with dots is a chain: `order.amount` the data, `d..year` the function (the dot is a MEMBER now)
                let rawl = t.raw.to_ascii_lowercase();
                // a built-in spelled with its old dot (`date.add(...)`, `insert.sorted(...)`) is still the one name it was: B0207 says `_`
                let old_builtin = tables::DOTTED_BUILTINS.contains(&rawl.as_str()) && self.is_p('(') && !self.tok().is_some_and(|x| x.space_before);
                if rawl.contains('.') && !old_builtin && !self.legacy_dots {
                    let named = tables::NAMED_VALUES.iter().map(|(n, _)| *n).find(|n| rawl == *n || rawl.starts_with(&format!("{}.", n)));
                    let first_len = named.map(|n| n.len()).or_else(|| rawl.find('.')).unwrap_or(0);
                    let base = Expr::Name(rawl[..first_len].to_string(), Span { end: t.span.start + first_len, ..t.span });
                    if first_len >= rawl.len() {
                        return base;
                    }
                    // the names after the first keep the case they are written in (a collection's keys match exactly)
                    return self.dotted_chain(base, false, &t.raw[first_len + 1..], t.span, first_len + 1);
                }
                if self.is_p('(') && !self.tok().unwrap().space_before {
                    self.bump();
                    let args = if matches!(w.as_str(), "sum" | "any" | "every" | "no" | "count" | "select") { self.parse_over_args() } else { self.parse_args(')', false) };
                    let s = t.span.join(self.last_end);
                    Expr::Call(w, args, s)
                } else {
                    Expr::Name(w, t.span)
                }
            }
            _ => {
                self.err("B0003", sp, "data item or constant not found where expected");
                Expr::Error(sp)
            }
        }
    }
}

/// The control variable of a FOR header's items.
pub fn for_var(items: &[Item]) -> Option<String> {
    match items.first() {
        Some(Item::Kw(k)) if k == "each" => match items.get(1) {
            Some(Item::Expr(Expr::Name(n, _))) => Some(n.clone()),
            _ => None,
        },
        Some(Item::Expr(Expr::Binary(BinOp::Eq, l, _, _))) => match &**l {
            Expr::Name(n, _) => Some(n.clone()),
            _ => None,
        },
        _ => None,
    }
}
