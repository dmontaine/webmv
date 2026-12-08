// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-27: the shapes of the statements.  A statement that lacks a part it needs (or has one too many) used to compile to NOTHING
//! (`oswrite x on 'p'` ran with status 0 and wrote nothing); now it is a compile error, **B0147**, naming the part.  One table
//! (`ROWS`, keyed by the verb) holds every shape - the groups (the items before any keyword, then one group per keyword) with
//! their exact counts and kinds, and whether THEN / ELSE / ON ERROR bodies run - and one set of words.  The checker walks every
//! statement against it (`check`), the code generator asks the same table once per statement (`misfit_items`), and `describe`
//! prints it (`shapes_json`): nothing is written down twice.
//!
//! The words and the rows are in `cleanroom/shared/df27-names.md`.  FOR and FOR EACH (blocks) are written beside the table
//! (`for_misfit`); the clauses rule (R12) and the loop rules are in `check`.

use crate::analysis::Analysis;
use crate::checks::mk;
use crate::diag::{Diagnostic, Edit, Fix};
use crate::json::J;
use crate::SourceInfo;
use basic_syntax::codes::Severity;
use basic_syntax::tables;
use basic_syntax::{BinOp, Clause, ClauseKind, Expr, Item, Program, Span, Stmt, StmtKind};

/// No upper bound on a group's item count.
pub const N: u8 = 255;

/// What an item of a group must be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Any expression.
    Any,
    /// Something assigned (a name, `x<..>`, `x.m`, `x[..]` ...); what is not assignable is already B0153 in the generator.
    Target,
    /// A plain name.
    Name,
    /// `x<..>`.
    Field,
    /// A condition (any expression).
    Cond,
    /// `X[n]`: one index.
    Indexed,
    /// A name, or a call `name(...)`.
    Callee,
    /// A loop's variable and its start: `name = start`.
    ForStart,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Any => "expression",
            Kind::Target => "target",
            Kind::Name => "name",
            Kind::Field => "field",
            Kind::Cond => "cond",
            Kind::Indexed => "indexed",
            Kind::Callee => "callee",
            Kind::ForStart => "name = start",
        }
    }
    fn ok(self, e: &Expr) -> bool {
        match self {
            Kind::Any | Kind::Target | Kind::Cond => true,
            Kind::Name => matches!(e, Expr::Name(..)),
            Kind::Field => matches!(e, Expr::Field(..)),
            Kind::Indexed => matches!(e, Expr::Substr(_, a, _) if a.len() == 1),
            Kind::Callee => matches!(e, Expr::Name(..) | Expr::Call(..)),
            Kind::ForStart => matches!(e, Expr::Binary(BinOp::Eq, l, _, _) if matches!(**l, Expr::Name(..))),
        }
    }
}

/// One group of a shape: the items before any keyword (`kw` empty) or the items after a keyword.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    pub kw: &'static str,
    pub min: u8,
    pub max: u8,
    pub kind: Kind,
    /// The keyword must be written (the first group is always there).
    pub required: bool,
}

/// What a statement's THEN / ELSE / ON ERROR bodies do (R12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clauses {
    /// The bodies are emitted and run.
    Yes,
    /// Any clause is refused.
    No,
    /// THEN and ELSE run; ON ERROR is refused.
    ThenElse,
}

impl Clauses {
    pub fn name(self) -> &'static str {
        match self {
            Clauses::Yes => "yes",
            Clauses::No => "no",
            Clauses::ThenElse => "then_else",
        }
    }
}

/// One alternative form of a statement.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub groups: &'static [Group],
    pub clauses: Clauses,
    /// Two keywords that may not both be written.
    pub exclusive: &'static [(&'static str, &'static str)],
}

/// The shapes of one or more verbs, and the words when none fits.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub verbs: &'static [&'static str],
    pub shapes: &'static [Shape],
    /// `{V}` is the verb in capitals, `{v}` as written.
    pub words: &'static str,
    /// The checker already refuses the verb (B0258 / B0260): the row binds the generator only.
    pub guard_only: bool,
    /// FOR and FOR EACH: written in code (`for_misfit`), the row is for `describe`.
    pub custom: bool,
}

macro_rules! f {
    ($min:expr, $max:expr, $kind:ident) => {
        Group { kw: "", min: $min, max: $max, kind: Kind::$kind, required: false }
    };
}
macro_rules! k {
    ($kw:expr, $min:expr, $max:expr, $kind:ident) => {
        Group { kw: $kw, min: $min, max: $max, kind: Kind::$kind, required: false }
    };
}
macro_rules! r {
    ($kw:expr, $min:expr, $max:expr, $kind:ident) => {
        Group { kw: $kw, min: $min, max: $max, kind: Kind::$kind, required: true }
    };
}
macro_rules! sh {
    ([$($g:expr),* $(,)?], $c:ident) => {
        Shape { groups: &[$($g),*], clauses: Clauses::$c, exclusive: &[] }
    };
    ([$($g:expr),* $(,)?], $c:ident, $x:expr) => {
        Shape { groups: &[$($g),*], clauses: Clauses::$c, exclusive: $x }
    };
}
macro_rules! row {
    ([$($v:expr),* $(,)?], [$($s:expr),* $(,)?], $w:expr) => {
        Row { verbs: &[$($v),*], shapes: &[$($s),*], words: $w, guard_only: false, custom: false }
    };
}
macro_rules! guard {
    ([$($v:expr),* $(,)?], [$($s:expr),* $(,)?], $w:expr) => {
        Row { verbs: &[$($v),*], shapes: &[$($s),*], words: $w, guard_only: true, custom: false }
    };
}

/// The modes `openseq` knows (no effect on the web, as today).
const OPENSEQ: &[Shape] = &[sh!(
    [f!(1, 2, Any), r!("to", 1, 1, Target), k!("append", 0, 0, Any), k!("overwrite", 0, 0, Any), k!("readonly", 0, 0, Any), k!("creating", 0, 0, Any), k!("shared", 0, 0, Any)],
    Yes
)];

/// Every shape of every statement that can be left without a part.
pub const ROWS: &[Row] = &[
    row!(["oswrite"], [sh!([f!(1, 1, Any), r!("to", 1, 1, Any)], Yes)], "{V} needs a value and TO with the path: {v} value to path"),
    row!(["osread"], [sh!([f!(1, 1, Target), r!("from", 1, 1, Any)], Yes)], "{V} needs a variable and FROM with the path: osread var from path else stop"),
    row!(["osdelete"], [sh!([f!(1, 1, Any)], Yes)], "{V} needs one path"),
    row!(["deleteseq"], [sh!([f!(1, 1, Any)], Yes)], "{V} needs one path: deleteseq path else stop"),
    Row { verbs: &["openseq"], shapes: OPENSEQ, words: "{V} needs the path and TO with a variable", guard_only: false, custom: false },
    row!(["readseq"], [sh!([f!(1, 1, Target), r!("from", 1, 1, Any)], Yes)], "{V} needs a variable and FROM with the file variable"),
    row!(["writeseq", "writeseqf", "writeblk"], [sh!([f!(1, 1, Any), r!("to", 1, 1, Any)], Yes)], "{V} needs a value and TO with the file variable"),
    row!(["closeseq", "weofseq"], [sh!([f!(1, 1, Any)], No)], "{V} needs one file variable"),
    guard!(
        ["open"],
        [sh!([f!(1, 2, Any), r!("to", 1, 1, Target), k!("readonly", 0, 0, Any), k!("non.transactional", 0, 0, Any), k!("sync", 0, 0, Any)], Yes)],
        "{V} needs the file's name and TO with a variable"
    ),
    row!(["close"], [sh!([f!(1, N, Any)], No)], "{V} needs the file variable"),
    guard!(["read", "readl", "readu"], [sh!([f!(1, 1, Target), r!("from", 2, 2, Any)], Yes)], "{V} needs a variable and FROM with the file and the id"),
    guard!(["readv", "readvl", "readvu"], [sh!([f!(1, 1, Target), r!("from", 3, 3, Any)], Yes)], "{V} needs a variable and FROM with the file, the id and the field"),
    row!(
        ["write"],
        [
            sh!([f!(1, 1, Any), k!("to", 1, 1, Any), k!("creating.seqkey", 0, 0, Any)], No),
            sh!([f!(1, 1, Any), r!("to", 2, 2, Any), k!("creating.seqkey", 0, 0, Any)], Yes),
            sh!([f!(1, 1, Any), r!("on", 2, 2, Any), k!("creating.seqkey", 0, 0, Any)], Yes)
        ],
        "{V} needs the record, ON the file and the id: write rec on f, id"
    ),
    guard!(
        ["writeu"],
        [sh!([f!(1, 1, Any), r!("to", 2, 2, Any), k!("creating.seqkey", 0, 0, Any)], Yes), sh!([f!(1, 1, Any), r!("on", 2, 2, Any), k!("creating.seqkey", 0, 0, Any)], Yes)],
        "{V} needs the record, ON the file and the id"
    ),
    row!(["writev"], [sh!([f!(1, 1, Any), r!("to", 3, 3, Any)], Yes), sh!([f!(1, 1, Any), r!("on", 3, 3, Any)], Yes)], "{V} needs the value, ON the file, the id and the field"),
    guard!(["writevu"], [sh!([f!(1, 1, Any), r!("to", 3, 3, Any)], Yes), sh!([f!(1, 1, Any), r!("on", 3, 3, Any)], Yes)], "{V} needs the value, ON the file, the id and the field"),
    row!(["delete"], [sh!([f!(2, 2, Any)], Yes)], "{V} needs the file and the id: delete file, id"),
    guard!(["deleteu"], [sh!([f!(2, 2, Any)], Yes)], "{V} needs the file and the id"),
    row!(["clearfile"], [sh!([f!(1, 1, Any)], Yes)], "{V} needs the file"),
    guard!(["filelock", "fileunlock"], [sh!([f!(1, 1, Any)], Yes)], "{V} needs the file"),
    guard!(["recordlockl", "recordlocku"], [sh!([f!(2, 2, Any)], Yes)], "{V} needs the file and the id"),
    guard!(["release"], [sh!([f!(0, 2, Any)], No)], "{V} takes at most the file and the id"),
    row!(
        ["transaction"],
        [sh!([f!(0, 0, Any), r!("start", 0, 0, Any)], No), sh!([f!(0, 0, Any), r!("commit", 0, 0, Any)], No), sh!([f!(0, 0, Any), r!("abort", 0, 0, Any)], No)],
        "{V} needs START, COMMIT or ABORT"
    ),
    row!(["select", "sselect"], [sh!([f!(1, 1, Any), k!("to", 0, 1, Any), k!("right.aligned", 0, 0, Any), k!("descending", 0, 0, Any)], No)], "{V} needs the file: {v} f"),
    row!(["selectv"], [sh!([f!(1, 1, Any), r!("to", 1, 1, Target)], No)], "{V} needs the file and TO with a variable"),
    row!(["readnext"], [sh!([f!(1, 2, Target), k!("from", 0, 1, Any)], Yes)], "{V} needs a variable for the id"),
    row!(["readlist"], [sh!([f!(1, 1, Target), k!("from", 0, 1, Any)], Yes)], "{V} needs a variable"),
    row!(["formlist"], [sh!([f!(1, 1, Any), k!("to", 0, 1, Any)], No)], "{V} needs the list"),
    row!(["formlistv"], [sh!([f!(1, 1, Any), r!("to", 1, 1, Target)], No)], "{V} needs the list and TO with a variable"),
    row!(["savelist", "deletelist"], [sh!([f!(1, 1, Any)], Yes)], "{V} needs the list's name"),
    row!(["getlist"], [sh!([f!(1, 1, Any), k!("to", 0, 1, Any)], Yes)], "{V} needs the list's name"),
    row!(
        ["heading", "footing"],
        [
            sh!([f!(1, 2, Any), k!("no.eject", 0, 0, Any)], No),
            sh!([f!(1, 1, Any), r!("on", 1, 1, Any), k!("no.eject", 0, 0, Any)], No),
            sh!([f!(0, 0, Any), r!("on", 2, 2, Any), k!("no.eject", 0, 0, Any)], No)
        ],
        "{V} needs the text"
    ),
    row!(
        ["remove"],
        [sh!([f!(1, 1, Indexed)], No), sh!([f!(1, 1, Target), r!("from", 1, 1, Name), k!("setting", 0, 1, Target)], No)],
        "{V} needs X[n], or a variable FROM a list variable"
    ),
    row!(
        ["execute"],
        [sh!(
            [
                f!(1, 1, Any),
                k!("using", 0, N, Any),
                k!("with", 0, N, Any),
                k!("capturing", 1, 1, Target),
                k!("returning", 1, 1, Target),
                k!("silent", 0, 0, Any),
                k!("passlist", 0, N, Any),
                k!("rtnlist", 0, N, Any),
                k!("stacklist", 0, N, Any),
                k!("trapping", 0, N, Any),
                k!("aborts", 0, N, Any)
            ],
            Yes,
            &[("using", "with")]
        )],
        "{V} needs the sentence: execute 'LIST ORDERS'"
    ),
    row!(["hush"], [sh!([f!(0, 0, Any), r!("on", 0, 0, Any)], No), sh!([f!(0, 0, Any), r!("off", 0, 0, Any)], No), sh!([f!(1, 1, Any)], No)], "{V} needs ON, OFF or a value"),
    row!(["set.status"], [sh!([f!(1, 1, Any)], No)], "{V} needs a value"),
    row!(["void"], [sh!([f!(1, 1, Any)], No)], "{V} needs a value"),
    row!(["precision"], [sh!([f!(1, 1, Any)], No), sh!([f!(0, 0, Any), r!("inherit", 0, 0, Any)], No)], "{V} needs a number"),
    row!(["if"], [sh!([f!(1, 1, Cond)], ThenElse)], "{V} needs a condition before THEN"),
    row!(["while", "until"], [sh!([f!(1, 1, Cond), k!("do", 0, 0, Any)], No)], "{V} needs a condition"),
    row!(["call"], [sh!([f!(1, 1, Callee)], No)], "{V} needs the name of the routine: call name(args)"),
    row!(["throw"], [sh!([f!(1, 2, Any)], No)], "{V} needs the code: throw 'code', 'message'"),
    row!(["assert"], [sh!([f!(1, 2, Cond)], No)], "{V} needs a condition: assert cond, 'message'"),
    row!(["ins"], [sh!([f!(1, 1, Any), r!("before", 1, 1, Field)], No)], "{V} needs a value and BEFORE with a field: ins 'x' before rec<2>"),
    row!(["del"], [sh!([f!(1, 1, Field)], No)], "{V} needs a field: del rec<2>"),
    row!(["convert"], [sh!([f!(1, 1, Any), r!("to", 1, 1, Any), r!("in", 1, 1, Target)], No)], "{V} needs the characters, TO and IN"),
    row!(["swap"], [sh!([f!(1, 1, Any), r!("with", 1, 1, Any), r!("in", 1, 1, Target)], No)], "{V} needs the text, WITH and IN"),
    Row {
        verbs: &["for"],
        shapes: &[sh!([f!(1, 1, ForStart), r!("to", 1, 1, Any), k!("step", 0, 1, Any)], No)],
        words: "FOR needs a plain variable = start and TO with the last value",
        guard_only: false,
        custom: true,
    },
    Row {
        verbs: &["for each"],
        shapes: &[
            sh!([f!(1, 1, Name), r!("in", 1, 1, Any), k!("delimiter", 0, 1, Any), k!("where", 0, 1, Cond), k!("by", 0, N, Any), k!("desc", 0, 0, Any), k!("asc", 0, 0, Any), k!("natural", 0, 0, Any)], No),
            sh!([f!(2, 2, Name), r!("in", 1, 1, Any)], No)
        ],
        words: "FOR EACH needs IN and the collection",
        guard_only: false,
        custom: true,
    },
];

/// The row of a verb.
pub fn row_of(verb: &str) -> Option<&'static Row> {
    ROWS.iter().find(|r| r.verbs.contains(&verb))
}

/// The words of a row for a verb.
pub fn words(row: &Row, verb: &str) -> String {
    row.words.replace("{V}", &verb.to_ascii_uppercase()).replace("{v}", verb)
}

/// The words of the verb's row (what a generator guard says), or a general sentence for a verb with none.
pub fn words_of(verb: &str) -> String {
    match row_of(verb) {
        Some(r) => words(r, verb),
        None => format!("{} is missing a part it needs", verb.to_ascii_uppercase()),
    }
}

/// A statement that fits none of its shapes, or a clause it does not take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    pub message: String,
}

fn found(message: String) -> Finding {
    found_as("B0147", message)
}

/// A finding with a code of its own (WHILE / UNTIL outside every loop is B0146, not a missing part).
fn found_as(code: &'static str, message: String) -> Finding {
    Finding { code, message }
}

struct Grouped<'a> {
    kw: &'a str,
    args: Vec<&'a Expr>,
}

fn group_items<'a>(items: &'a [Item], drop_kw: &[&str]) -> Vec<Grouped<'a>> {
    let mut out = vec![Grouped { kw: "", args: Vec::new() }];
    for it in items {
        match it {
            Item::Expr(e) => {
                if let Some(g) = out.last_mut() {
                    g.args.push(e);
                }
            }
            Item::Kw(k) if drop_kw.contains(&k.as_str()) => {}
            Item::Kw(k) => out.push(Grouped { kw: k.as_str(), args: Vec::new() }),
            _ => {}
        }
    }
    out
}

fn fits(shape: &Shape, groups: &[Grouped]) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    for g in groups {
        if seen.contains(&g.kw) {
            return false;
        }
        seen.push(g.kw);
        let Some(sg) = shape.groups.iter().find(|x| x.kw == g.kw) else { return false };
        if g.args.len() < sg.min as usize || (sg.max != N && g.args.len() > sg.max as usize) {
            return false;
        }
        if !g.args.iter().all(|e| sg.kind.ok(e)) {
            return false;
        }
    }
    if shape.groups.iter().any(|sg| !sg.kw.is_empty() && sg.required && !seen.contains(&sg.kw)) {
        return false;
    }
    if shape.exclusive.iter().any(|(a, b)| seen.contains(a) && seen.contains(b)) {
        return false;
    }
    // the first group is always there: a shape that takes at least one item there needs it
    shape.groups.iter().find(|x| x.kw.is_empty()).is_some_and(|sg| groups.first().is_some_and(|g| g.args.len() >= sg.min as usize))
}

fn grouped_for<'a>(verb: &str, items: &'a [Item], allow_do: bool) -> Vec<Grouped<'a>> {
    let drop: &[&str] = if matches!(verb, "heading" | "footing") { &["no.eject"] } else { &[] };
    let mut g = group_items(items, drop);
    if allow_do {
        g.retain(|x| !(x.kw == "do" && x.args.is_empty()));
    }
    g
}

/// B0159's message (DF-32, M1): the checker (removed.rs) and the compiler's guard say it the same way.
pub const EXECUTE_QUERY_REMOVED: &str = "EXECUTE QUERY is removed: write execute 'sentence' (the same clauses); `wmv basic convert` rewrites it";
/// B0160's message (DF-32, M2).
pub const EXECUTE_COMMAND_REMOVED: &str = "EXECUTE COMMAND is removed: run a program with call name(args); `wmv basic convert` lists it for a person to change";

/// Does the statement `verb items` fit one of its shapes?  `None` when it does (or the verb has no row).  `allow_do`: the statement
/// is the condition of a loop, which may end in `do`.  ON in place of TO in an OS or sequential write is B0148, not B0147.
pub fn misfit_items(verb: &str, items: &[Item], allow_do: bool) -> Option<Finding> {
    let row = row_of(verb)?;
    if row.custom {
        return None;
    }
    if matches!(verb, "while" | "until") && matches!(items.first(), Some(Item::Stmt(_))) {
        return None;
    }
    let groups = grouped_for(verb, items, allow_do);
    // DF-32 (E1): the parser reads `query` / `command` as a word only as the first item with a value after it; those are removed forms
    if verb == "execute" {
        match items.first() {
            Some(Item::Kw(k)) if k == "query" => return Some(Finding { code: "B0159", message: EXECUTE_QUERY_REMOVED.to_string() }),
            Some(Item::Kw(k)) if k == "command" => return Some(Finding { code: "B0160", message: EXECUTE_COMMAND_REMOVED.to_string() }),
            _ => {}
        }
    }
    if row.shapes.iter().any(|s| fits(s, &groups)) {
        return None;
    }
    if on_for_to(verb, &groups) {
        let path = if verb == "oswrite" { "path" } else { "f" };
        return Some(Finding { code: "B0148", message: format!("{} takes TO, not ON: {} value to {}", verb.to_ascii_uppercase(), verb, path) });
    }
    Some(found(words(row, verb)))
}

fn on_for_to(verb: &str, groups: &[Grouped]) -> bool {
    matches!(verb, "oswrite" | "writeseq" | "writeseqf" | "writeblk")
        && groups.first().is_some_and(|g| g.args.len() == 1)
        && groups.iter().filter(|g| g.kw == "on").count() == 1
        && groups.iter().all(|g| matches!(g.kw, "" | "on"))
        && groups.iter().any(|g| g.kw == "on" && g.args.len() == 1)
}

/// The THEN / ELSE / ON ERROR rule of the shape the statement fits (`None`: it fits none, or the verb has no row).  `is_catalog_ref`
/// says whether an item names a catalog file (`delete orders, id` with a never-assigned name: the form that has no clauses).
pub fn clauses_of(verb: &str, items: &[Item], allow_do: bool, is_catalog_ref: &dyn Fn(&Expr) -> bool) -> Option<Clauses> {
    let row = row_of(verb)?;
    if row.custom {
        return None;
    }
    let groups = grouped_for(verb, items, allow_do);
    let shape = row.shapes.iter().find(|s| fits(s, &groups))?;
    if matches!(verb, "delete" | "deleteu") && groups.first().and_then(|g| g.args.first()).is_some_and(|e| is_catalog_ref(e)) {
        return Some(Clauses::No);
    }
    Some(shape.clauses)
}

fn clause_words(verb: &str, kind: ClauseKind) -> String {
    let v = verb.to_ascii_uppercase();
    match kind {
        ClauseKind::OnError => format!("{} takes no ON ERROR: use try ... catch", v),
        _ => format!("{} takes no THEN or ELSE", v),
    }
}

/// R12: the first clause the statement does not take, with its index in `clauses`.  LOCKED is B0260 always (never reported here).
pub fn clause_misfit(verb: &str, items: &[Item], clauses: &[Clause], allow_do: bool, is_catalog_ref: &dyn Fn(&Expr) -> bool) -> Option<(usize, Finding)> {
    if clauses.is_empty() {
        return None;
    }
    let rule = if row_of(verb).is_some_and(|r| !r.custom) { clauses_of(verb, items, allow_do, is_catalog_ref)? } else { Clauses::Yes };
    let lacks_c = tables::verb(verb).is_some_and(|v| !v.takes_clauses());
    for (i, c) in clauses.iter().enumerate() {
        let refused = match (rule, c.kind) {
            (_, ClauseKind::Locked) => false,
            (Clauses::No, _) => true,
            (Clauses::ThenElse, ClauseKind::OnError) => true,
            (Clauses::ThenElse, _) => false,
            (Clauses::Yes, ClauseKind::OnError) => lacks_c && verb != "unlock",
            (Clauses::Yes, _) => false,
        };
        if refused {
            return Some((i, found(clause_words(verb, c.kind))));
        }
    }
    None
}

/// What may stand as the condition of WHILE / UNTIL when it is a statement: that statement's own shape, then a statement whose
/// clauses do not run (`select`, `formlist`, a `write rec`) cannot exit the loop, and its own THEN / ELSE are not read.
pub fn cond_stmt_misfit(inner_verb: &str, inner_items: &[Item], inner_clauses: &[Clause], is_catalog_ref: &dyn Fn(&Expr) -> bool) -> Option<Finding> {
    if let Some(f) = misfit_items(inner_verb, inner_items, true) {
        return Some(f);
    }
    if clauses_of(inner_verb, inner_items, true, is_catalog_ref) == Some(Clauses::No) {
        return Some(found(format!("{} cannot be a loop's condition", inner_verb.to_ascii_uppercase())));
    }
    if inner_clauses.iter().any(|c| matches!(c.kind, ClauseKind::Then | ClauseKind::Else)) {
        return Some(found(format!("{} inside WHILE or UNTIL takes no THEN or ELSE", inner_verb.to_ascii_uppercase())));
    }
    None
}

/// The header of a FOR or FOR EACH: the rules written beside B0173 (FOR EACH's wrong variables stay B0173).
pub fn for_misfit(items: &[Item]) -> Option<Finding> {
    if matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
        let g = group_items(&items[1..], &[]);
        let ins: Vec<&Grouped> = g.iter().filter(|x| x.kw == "in").collect();
        if ins.len() != 1 || ins[0].args.len() != 1 {
            return Some(found("FOR EACH needs IN and the collection".to_string()));
        }
        if g.first().is_some_and(|x| x.args.len() == 2) && g.iter().any(|x| x.kw == "delimiter") {
            return Some(found("FOR EACH key, value takes no DELIMITER".to_string()));
        }
        return None;
    }
    let words = "FOR needs a plain variable = start and TO with the last value".to_string();
    let g = group_items(items, &[]);
    let first_ok = g.first().is_some_and(|x| x.args.len() == 1 && Kind::ForStart.ok(x.args[0]));
    let to = g.iter().filter(|x| x.kw == "to").count();
    let to_ok = to == 1 && g.iter().any(|x| x.kw == "to" && x.args.len() == 1);
    let step_ok = g.iter().filter(|x| x.kw == "step").count() <= 1 && g.iter().filter(|x| x.kw == "step").all(|x| x.args.len() <= 1);
    let others = g.iter().any(|x| !matches!(x.kw, "" | "to" | "step" | "while" | "until"));
    if !first_ok || !to_ok || !step_ok || others {
        return Some(found(words));
    }
    if g.iter().any(|x| x.kw == "while" || x.kw == "until") {
        return Some(found("FOR takes no WHILE or UNTIL".to_string()));
    }
    None
}

// ------------------------------------------------------------------------------------------------------------------ the checker

fn span_of(src: &str, start: usize, end: usize) -> Span {
    let start = start.min(src.len());
    let end = end.clamp(start, src.len());
    let head = src.get(..start).unwrap_or("");
    let line = 1 + head.bytes().filter(|b| *b == b'\n').count() as u32;
    let line_start = head.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = 1 + head.get(line_start..).map(|t| t.chars().count()).unwrap_or(0) as u32;
    Span { start, end, line, col }
}

/// The end of a statement's header: the last of its items (an expression, or a statement used as the condition); the verb word when
/// it has none.
fn header_end(s: &Stmt, verb: &str, items: &[Item]) -> usize {
    let mut end = s.span.start + verb.len();
    for it in items {
        match it {
            Item::Expr(e) => end = end.max(e.span().end),
            Item::Stmt(st) => end = end.max(st.span.end),
            _ => {}
        }
    }
    end.min(s.span.end.max(s.span.start + verb.len()))
}

struct Walk<'a> {
    info: &'a SourceInfo<'a>,
    a: &'a Analysis,
    found: &'a [Diagnostic],
    out: Vec<Diagnostic>,
}

fn is_catalog_name(a: &Analysis, e: &Expr) -> bool {
    match e {
        Expr::Name(n, _) => crate::oldforms::is_bare(a, n),
        Expr::Dot(b, _, None, _) => matches!(&**b, Expr::Name(c, _) if c == "catalog"),
        Expr::Coll(b, args, _) => matches!(&**b, Expr::Name(c, _) if c == "catalog") && args.len() == 1,
        _ => false,
    }
}

/// The compile errors of DF-27 for a parsed file: `found` holds what the other passes already said (a statement with an error of its
/// own is left alone: one error per statement).
pub fn check(info: &SourceInfo, program: &Program, a: &Analysis, earlier: &[Diagnostic]) -> Vec<Diagnostic> {
    let mut w = Walk { info, a, found: earlier, out: Vec::new() };
    w.block(&program.body, false);
    w.out
}

impl Walk<'_> {
    fn block(&mut self, stmts: &[Stmt], in_loop: bool) {
        for s in stmts {
            self.stmt(s, in_loop);
        }
    }

    fn stmt(&mut self, s: &Stmt, in_loop: bool) {
        match &s.kind {
            StmtKind::Generic { verb, items, clauses } => {
                self.generic(s, verb, items, clauses, in_loop);
                for c in clauses {
                    self.block(&c.body, in_loop);
                }
                for it in items {
                    if let Item::Stmt(inner) = it {
                        if let StmtKind::Generic { clauses: ic, .. } = &inner.kind {
                            for c in ic {
                                self.block(&c.body, in_loop);
                            }
                        }
                    }
                }
            }
            StmtKind::Block { verb, items, body, .. } => {
                if verb == "for" {
                    self.for_header(s, items);
                }
                self.block(body, in_loop || verb == "for" || verb == "loop");
            }
            StmtKind::Case { leading, arms, .. } => {
                self.block(leading, in_loop);
                for arm in arms {
                    self.block(&arm.body, in_loop);
                }
            }
            StmtKind::Try { body, catches, finally } => {
                self.block(body, in_loop);
                for c in catches {
                    self.block(&c.body, in_loop);
                }
                if let Some(f) = finally {
                    self.block(f, in_loop);
                }
            }
            StmtKind::Routine { body, .. } => self.block(body, false),
            _ => {}
        }
    }

    /// An error of the statement already stands (its header span holds the start of one).
    fn has_error(&self, lo: usize, hi: usize) -> bool {
        self.found.iter().any(|d| d.severity == Severity::Error && d.start >= lo && d.start <= hi)
    }

    fn push(&mut self, span: Span, f: Finding) {
        self.out.push(mk(self.info.file, span, f.code, Severity::Error, f.message));
    }

    fn for_header(&mut self, s: &Stmt, items: &[Item]) {
        let end = header_end(s, "for", items);
        if self.has_error(s.span.start, end) {
            return;
        }
        if let Some(f) = for_misfit(items) {
            self.push(Span { start: s.span.start, end, line: s.span.line, col: s.span.col }, f);
        }
    }

    fn generic(&mut self, s: &Stmt, verb: &str, items: &[Item], clauses: &[Clause], in_loop: bool) {
        let end = header_end(s, verb, items);
        if self.has_error(s.span.start, end) {
            return;
        }
        let src = self.info.src;
        let hdr = Span { start: s.span.start, end, line: s.span.line, col: s.span.col };
        let a = self.a;
        let is_cat = |e: &Expr| is_catalog_name(a, e);
        if matches!(verb, "while" | "until") {
            if !in_loop {
                self.push(hdr, found_as("B0146", format!("{} is only allowed inside a loop", verb.to_ascii_uppercase())));
                return;
            }
            let f = match items.first() {
                Some(Item::Stmt(inner)) => match &inner.kind {
                    StmtKind::Generic { verb: iv, items: ii, clauses: ic } if !row_of(iv).is_some_and(|r| r.guard_only) => cond_stmt_misfit(iv, ii, ic, &is_cat),
                    _ => None,
                },
                _ => misfit_items(verb, items, false),
            };
            if let Some(f) = f {
                self.push(hdr, f);
            } else if !matches!(items.first(), Some(Item::Stmt(_))) {
                // the row takes no clauses: the first one that stands (LOCKED is B0260's) is refused at its keyword
                if let Some(c) = clauses.iter().find(|c| c.kind != ClauseKind::Locked) {
                    let sp = self.clause_span(end, c.kind).unwrap_or(hdr);
                    self.push(sp, found(clause_words(verb, c.kind)));
                }
            }
            return;
        }
        if row_of(verb).is_some_and(|r| r.guard_only) {
            return;
        }
        if let Some(f) = misfit_items(verb, items, false) {
            let sp = if f.code == "B0148" { self.on_span(items).unwrap_or(hdr) } else { hdr };
            let mut d = mk(self.info.file, sp, f.code, Severity::Error, f.message.clone());
            if f.code == "B0148" && sp.end - sp.start == 2 && src.get(sp.start..sp.end).is_some_and(|t| t.eq_ignore_ascii_case("on")) {
                d.fix = Some(Fix { description: "write TO where ON stands".to_string(), edits: vec![Edit { start: sp.start, end: sp.end, replacement: "to".to_string() }].into() });
            }
            self.out.push(d);
            return;
        }
        if let Some((i, f)) = clause_misfit(verb, items, clauses, false, &is_cat) {
            let sp = self.clause_span(end, clauses[i].kind).unwrap_or(hdr);
            self.push(sp, f);
        }
    }

    /// The `on` keyword of an ON-for-TO write: just before the expression that follows it.
    fn on_span(&self, items: &[Item]) -> Option<Span> {
        let at = items.iter().position(|i| matches!(i, Item::Kw(k) if k == "on"))?;
        let Item::Expr(e) = items.get(at + 1)? else { return None };
        let before = self.info.src.get(..e.span().start)?.trim_end();
        let tail = before.get(before.len().checked_sub(2)?..)?;
        if tail.eq_ignore_ascii_case("on") {
            Some(span_of(self.info.src, before.len() - 2, before.len()))
        } else {
            None
        }
    }

    /// The keyword of the clause that follows the header at `from`.
    fn clause_span(&self, from: usize, kind: ClauseKind) -> Option<Span> {
        let word = match kind {
            ClauseKind::Then => "then",
            ClauseKind::Else => "else",
            ClauseKind::Locked => "locked",
            ClauseKind::OnError => "on",
        };
        let rest = self.info.src.get(from..)?;
        let low = rest.to_ascii_lowercase();
        let bytes = low.as_bytes();
        let mut at = 0;
        while let Some(p) = low[at..].find(word) {
            let s = at + p;
            let e = s + word.len();
            let before_ok = s == 0 || !(bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_' || bytes[s - 1] == b'.');
            let after_ok = e >= bytes.len() || !(bytes[e].is_ascii_alphanumeric() || bytes[e] == b'_' || bytes[e] == b'.');
            // ON ERROR: the `on` that is followed by `error`, not an `on` that belongs to the statement itself
            let is_clause = kind != ClauseKind::OnError || low[e..].trim_start().starts_with("error");
            if before_ok && after_ok && is_clause {
                return Some(span_of(self.info.src, from + s, from + e));
            }
            at = e;
        }
        None
    }
}

// ------------------------------------------------------------------------------------------------------------------ describe

/// The shapes of a verb for `describe --format json`: one object per alternative.
pub fn shapes_json(verb: &str) -> J {
    let Some(row) = row_of(verb) else { return J::Arr(Vec::new()) };
    let shapes: Vec<J> = row
        .shapes
        .iter()
        .map(|s| {
            let groups: Vec<J> = s
                .groups
                .iter()
                .map(|g| {
                    J::obj(vec![
                        ("keyword", J::s(g.kw)),
                        ("min", J::Num(g.min as i64)),
                        ("max", if g.max == N { J::Null } else { J::Num(g.max as i64) }),
                        ("kind", J::s(g.kind.name())),
                        ("required", J::Bool(g.required || g.kw.is_empty() && g.min > 0)),
                    ])
                })
                .collect();
            let excl: Vec<J> = s.exclusive.iter().map(|(a, b)| J::strs(&[*a, *b])).collect();
            J::obj(vec![("groups", J::Arr(groups)), ("clauses", J::s(s.clauses.name())), ("exclusive", J::Arr(excl))])
        })
        .collect();
    J::Arr(shapes)
}
