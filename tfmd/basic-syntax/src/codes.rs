// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The syntax-error codes, each with an example that triggers it and one that does not.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    /// A lint finding: legal code worth a second look.
    Lint,
    /// Something the tool says that needs no action (names stage 5: how many places are checked only when the program runs).
    Info,
    /// A mark in the editor on a construct that is fine but worth knowing (a computed name); the language server's severity 4.
    Hint,
}

impl Severity {
    pub fn text(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Lint => "lint",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }
}

/// Where a code is first reported: by the checker (`wmv basic check` shows it) or only when the program is
/// compiled (`wmv basic run`, deploy, test - the generator, after the checker found no error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Checker,
    Compile,
}

impl Stage {
    pub fn text(self) -> &'static str {
        match self {
            Stage::Checker => "checker",
            Stage::Compile => "compile",
        }
    }
}

/// One documented diagnostic code.
#[derive(Clone, Copy, Debug)]
pub struct CodeInfo {
    pub code: &'static str,
    pub severity: Severity,
    /// Where the code is first reported.
    pub stage: Stage,
    pub title: &'static str,
    pub explanation: &'static str,
    /// Source that produces the code.
    pub bad: &'static str,
    /// Source that does not.
    pub good: &'static str,
    /// The code carries a mechanical fix.
    pub fixable: bool,
}

macro_rules! c {
    ($code:expr, $title:expr, $expl:expr, $bad:expr, $good:expr) => {
        CodeInfo { code: $code, severity: Severity::Error, stage: Stage::Checker, title: $title, explanation: $expl, bad: $bad, good: $good, fixable: false }
    };
}

// 256 opening and 256 closing brackets, for the example of the nesting limit (a string literal made at compile time)
macro_rules! open4 {
    () => {
        "(((("
    };
}
macro_rules! open16 {
    () => {
        concat!(open4!(), open4!(), open4!(), open4!())
    };
}
macro_rules! open64 {
    () => {
        concat!(open16!(), open16!(), open16!(), open16!())
    };
}
macro_rules! open256 {
    () => {
        concat!(open64!(), open64!(), open64!(), open64!())
    };
}
macro_rules! close4 {
    () => {
        "))))"
    };
}
macro_rules! close16 {
    () => {
        concat!(close4!(), close4!(), close4!(), close4!())
    };
}
macro_rules! close64 {
    () => {
        concat!(close16!(), close16!(), close16!(), close16!())
    };
}
macro_rules! close256 {
    () => {
        concat!(close64!(), close64!(), close64!(), close64!())
    };
}

pub const SYNTAX_CODES: &[CodeInfo] = &[
    c!("B0001", "unrecognized statement", "The line does not start with a statement word or an assignment.  Unknown names are not read as matrix references.", "foo bar\n", "x = 1\n"),
    c!("B0002", "unclosed string", "A string must close on its own line with the same delimiter (' \" or \\).  Strings cannot span lines.", "crt 'abc\n", "crt 'abc'\n"),
    c!("B0003", "data item or constant not found where expected", "An expression is missing or malformed.", "x = \n", "x = 1\n"),
    c!("B0004", "mismatched brackets", "A ( [ { or < has no partner.", "x = (1 + 2\n", "x = (1 + 2)\n"),
    c!("B0005", "THEN or ELSE required", "File statements that can fail need a THEN or an ELSE clause.", "read r from f, id\n", "read r from f, id else null\n"),
    c!("B0006", "block is not closed", "A LOOP, FOR, BEGIN CASE, TRY, transaction, routine or THEN block has no closing statement.", "loop\n   crt 1\n", "loop\n   crt 1\nrepeat\n"),
    c!("B0007", "closing word without its opener", "NEXT, REPEAT, CASE, CATCH or ELSE appears where nothing is open for it.", "next\n", "for i = 1 to 2\nnext\n"),
    c!("B0008", "mismatched FOR / NEXT control variables", "The variable after NEXT is not the FOR variable.", "for i = 1 to 2\nnext j\n", "for i = 1 to 2\nnext i\n"),
    c!("B0009", "text after the final END", "Only comments, directives and local routines may follow the program's END.", "end\ncrt 1\n", "crt 1\nend\n"),
    c!("B0010", "numeric literal too long", "A literal of more than 15 integer digits is refused (SD's compiler aborted on it).", "x = 12345678901234567\n", "x = 123\n"),
    c!("B0011", "illegal character", "The character is not part of the language outside a string.", "x = 1 ?\n", "x = 1\n"),
    c!("B0012", "program header misplaced", "PROGRAM, SUBROUTINE, FUNCTION or TEST may appear once, before any executable statement.", "x = 1\nsubroutine s\n", "subroutine s\nx = 1\n"),
    c!("B0013", "name expected", "A name is required here (routine, parameter, member, common block, type).", "subroutine\n", "subroutine s\n"),
    c!("B0240", "a bare `end` that does not say what it closes", "A block closes with `end` and its opening word: `end if`, `end function`, `end subroutine`, `end try`, `end case`, `end transaction`, `end enum`.  A routine never closes with a bare `end` or with `return`.  (`for ... next` and `loop ... repeat` close as they always did.)  `wmv basic convert` writes them.", "x = 1\nif x = 1 then\n   print 1\nend if\nif x = 2 then\n   print 2\nend\n", "x = 1\nif x = 1 then\n   print 1\nend if\nif x = 2 then\n   print 2\nend if\n"),
    CodeInfo {
        code: "B0275",
        severity: Severity::Warning,
        stage: Stage::Checker,
        title: "an `else` on its own line after a one-line statement is easy to misread",
        explanation: "An `else` that starts a line continues the one-line statement just before it (`if c then stmt`, `write`, `read ... then stmt`, ...): it never belongs to a block around that statement, whose ELSE is written `else` after the block's body or `end else`.  That is how MultiValue reads it, but it is easy to misread, so it is a warning: write the statement as a block (`if ... then`, the statements, `end if`) and the `else` is plain.  `wmv basic fmt` writes the block form, and `wmv basic convert` rewrites a one-line `if` written this way as a block.  Inside the THEN part of a block `if`, right after a one-line `if`, the same `else` could be the inner `if`'s or the block's, so there it is an ERROR (B0275): write the inner `if` as a block.  So the severity of B0275 depends on where it stands: a warning after a one-line statement, an error inside a block-IF's THEN.",
        bad: "x = 1\nif x > 0 then crt 'pos'\nelse crt 'neg'\n",
        good: "x = 1\nif x > 0 then\n   crt 'pos'\nelse\n   crt 'neg'\nend if\n",
        fixable: false,
    },
    c!("B0231", "`for each` inside the brackets of sum, any, every, no", "Inside the brackets of `sum(...)`, `any(...)`, `every(...)` and `no(...)` the word is `for`, never `for each`: `sum(line.qty for line in order.lines)`.", "x = sum(a for each a in [1, 2])\n", "x = sum(a for a in [1, 2])\n"),
    c!("B0014", "THEN or ELSE missing in a conditional expression", "IF c THEN a ELSE b needs both words.", "x = if a then 1\n", "x = if a then 1 else 2\n"),
    c!("B0015", "ambiguous '<'", "x<a and b> can be a field reference or two comparisons.  Put spaces around '<' for a comparison, or parenthesise the contents of the field reference.", "x = a<b and c>d\n", "x = a < b and c > d\n"),
    c!(
        "basic.too_deep",
        "nested too deep",
        "Source is nested at most 256 levels deep: every bracket, unary operator, operator of a chain and block (IF, FOR, LOOP, CASE, TRY, ...) counts one level.  The parser stops reading where the depth passes the limit, so no program, however it is nested, can stop the checker or the server.  Split the part into smaller ones (a local subroutine or function, or a step in a variable).",
        concat!("x = ", open256!(), "(1", close256!(), ")\nend\n"),
        concat!("x = ", open256!(), "1", close256!(), "\nend\n")
    ),
    c!("B0020", "unmatched brace in an interpolated string", "In $'... {expr} ...' every { closes with }; write {{ and }} for literal braces.", "x = $'total {n'\n", "x = $'total {{n}}'\n"),
    c!("B0021", "empty braces in an interpolated string", "The braces of $'... {expr} ...' hold one expression; write {{}} for literal braces.", "x = $'total {}'\n", "x = $'total {{}}'\n"),
    c!("B0022", "more than one expression in a brace", "The braces of an interpolated string hold exactly one expression; join pieces with the : operator inside it.", "x = $'a {1 2}'\n", "x = $'a {1 + 2}'\n"),
];
