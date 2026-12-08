// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Code generation: the checked tree to [`Instr`]s.

use crate::*;
use basic_check::calls::{self, Sig};
use basic_check::checks::mk;
use basic_check::consts::{self, ConstMap};
use basic_syntax as ast;
use basic_syntax::codes::Severity;
use basic_syntax::{CaseTest, Clause, ClauseKind, Expr, InterpPart, Item, Layout, Stmt, StmtKind};
use std::collections::{HashMap, HashSet};

mod loops;

pub const BUILTINS: &[(&str, u8, u8)] = &[
    ("abs", 1, 1), ("abss", 1, 1), ("adds", 2, 2), ("alpha", 1, 1), ("ands", 2, 2), ("assigned", 1, 1), ("bitand", 2, 2),
    ("bitor", 2, 2), ("bitxor", 2, 2), ("bytelen", 1, 1), ("caught", 1, 2), ("ceil", 1, 1), ("change", 3, 5), ("char", 1, 1),
    ("compare", 2, 3), ("convert", 3, 3), ("cos", 1, 1), ("count", 1, 2), ("date", 0, 0), ("date.add", 2, 3), ("date.diff", 2, 3),
    ("day.number", 1, 1), ("dcount", 2, 2), ("del", 4, 4), ("downcase", 1, 1), ("dquote", 1, 1), ("exp", 1, 1),
    ("extract", 4, 4), ("field", 3, 4), ("fieldstore", 5, 5), ("fix", 1, 2), ("floor", 1, 1), ("fmt", 2, 2), ("fold", 2, 3), ("frac", 1, 1), ("glen", 1, 1),
    ("ges", 2, 2), ("gts", 2, 2), ("iconv", 2, 2), ("ifs", 3, 3), ("index", 2, 3), ("inmat", 0, 1), ("ins", 5, 5), ("int", 1, 1),
    ("iso.date", 1, 1), ("le", 2, 2), ("len", 1, 1), ("lens", 1, 1), ("ln", 1, 1), ("lower", 1, 1), ("les", 2, 2), ("lts", 2, 2),
    ("maximum", 1, 1), ("minimum", 1, 1), ("mod", 2, 2), ("mods", 2, 2), ("negs", 1, 1), ("eqs", 2, 2), ("nes", 2, 2), ("not", 1, 1),
    ("nots", 1, 1), ("now", 0, 0), ("num", 1, 1), ("oconv", 2, 2), ("ors", 2, 2), ("pwr", 2, 2), ("quote", 1, 1), ("raise", 1, 1),
    ("recordlocked", 2, 2), ("replace", 3, 5), ("right", 2, 2), ("rnd", 1, 1), ("round", 2, 2), ("selectinfo", 2, 2),
    ("seq", 1, 1), ("sin", 1, 1), ("soundex", 1, 1), ("space", 1, 1), ("spaces", 1, 1), ("sqrt", 1, 1), ("squote", 1, 1),
    ("status", 0, 0), ("str", 2, 2), ("strs", 2, 2), ("subs", 2, 2), ("sum", 1, 1), ("swap", 3, 3), ("swapcase", 1, 1),
    ("tan", 1, 1), ("atan", 1, 1), ("time", 0, 0), ("timedate", 0, 0), ("today", 0, 0), ("trim", 1, 3), ("trimb", 1, 1), ("trimf", 1, 1),
    ("trims", 1, 1), ("unassigned", 1, 1), ("upcase", 1, 1), ("nfc", 1, 1), ("vartype", 1, 1), ("divs", 2, 2), ("matches", 2, 2),
    ("catalogued", 1, 1), ("fmts", 2, 2), ("system", 1, 1), ("div", 2, 2), ("idiv", 2, 2), ("lt", 2, 2), ("gt", 2, 2), ("ge", 2, 2),
    ("eq", 2, 2), ("ne", 2, 2), ("sumall", 1, 1), ("max", 1, 16), ("min", 1, 16), ("arg.present", 1, 1), ("ischar", 1, 1), ("length", 1, 1),
    // the first batch of enhancements: text, dates, collections (`$`-names are what the compiler lowers literals and element access to)
    ("split", 2, 2), ("join", 2, 2), ("starts.with", 2, 2), ("ends.with", 2, 2), ("clamp", 3, 3), ("coalesce", 1, 16), ("add.months", 2, 2),
    ("year", 1, 1), ("month", 1, 1), ("day", 1, 1), ("weekday", 1, 1), ("date.format", 2, 2), ("keys", 1, 1), ("has", 2, 2),
    ("collection", 0, 1), ("jparse", 1, 1), ("list", 0, 255), ("$obj", 1, 255), ("$list", 1, 255), ("$coll.get", 2, 255), ("$coll.set", 4, 255),
    ("$coll.add", 2, 3),
    // batch 2b: named formats and Invalid values (format and parse are laid out by `call_expr`)
    ("format", 1, 4), ("parse", 2, 3), ("is.invalid", 1, 1), ("original", 1, 1),
    // batch 2c: elements and occurrences, the empty and null tests
    ("occurrences", 2, 2), ("is.empty", 1, 1), ("is.null", 1, 1), ("$true", 0, 0), ("$false", 0, 0),
    // batch 2a: one name for each thing, and the tests behind BETWEEN and IN
    ("add_days", 2, 2), ("days_between", 2, 2), ("read_or_new", 2, 2), ("new", 1, 1), ("read", 2, 2), ("partner", 2, 2),
    // names stage 5: the fields of a file, and what `catalog{name}` and `form{name}` lower to
    ("fields", 1, 1), ("$catalog.file", 1, 1), ("$catalog.name", 1, 1), ("$catalog.name.w", 1, 1), ("$form.control", 1, 1), ("$sentence.name", 2, 2),
    ("left", 2, 2), ("mid", 2, 3), ("find", 2, 3), ("insert.sorted", 2, 3), ("insert.at", 3, 4), ("sort", 1, 2), ("replace.at", 5, 5), ("env", 1, 1), ("$between", 3, 3), ("$in", 2, 255),
];

/// The statements a used module brings in.  A module that is written as a `function name(...)` or `subroutine name(...)`
/// file brings that routine in as a local routine of the program (its header becomes the routine's own, the closing END
/// goes); a module of constants and local routines brings those.
fn module_statements(stmts: Vec<Stmt>) -> Vec<Stmt> {
    let Some(h) = stmts.iter().position(|x| matches!(&x.kind, StmtKind::Header { kind, name, .. } if matches!(kind.as_str(), "function" | "subroutine") && !name.is_empty())) else {
        return stmts.into_iter().filter(|x| !matches!(x.kind, StmtKind::Header { .. })).collect();
    };
    let mut out: Vec<Stmt> = Vec::new();
    let mut body: Vec<Stmt> = Vec::new();
    let mut header: Option<Stmt> = None;
    for (i, s) in stmts.into_iter().enumerate() {
        if i == h {
            header = Some(s);
        } else if i < h {
            if !matches!(s.kind, StmtKind::Header { .. }) {
                out.push(s);
            }
        } else if let StmtKind::Routine { .. } = s.kind {
            let mut s = s;
            if let (StmtKind::Routine { prefix, .. }, Some(Stmt { kind: StmtKind::Header { name: hn, .. }, .. })) = (&mut s.kind, &header) {
                prefix.push(format!("$mod:{}", hn));
            }
            out.push(s);
        } else {
            body.push(s);
        }
    }
    // the closing END of the routine
    if matches!(body.last(), Some(Stmt { kind: StmtKind::Generic { verb, .. }, .. }) if verb == "end") {
        body.pop();
    }
    if let Some(Stmt { kind: StmtKind::Header { kind, name, params, flags }, span, blank_before }) = header {
        // (the routine is marked as the module's head: it is closed to its caller, and shares module variables with the module's other routines)
        let marks = vec![format!("$mod:{}", name), "$modhead".to_string()];
        out.push(Stmt { kind: StmtKind::Routine { prefix: marks, kind, name, params, flags, body }, span, blank_before });
    }
    out
}

/// A file holding one routine (`subroutine X(...)` ... `end subroutine`, or a `function`) and nothing else is that routine as a program,
/// CALLable by its name, as the whole-file header form is: the routine's header becomes the program's and its body the program's.
fn single_routine_as_program(body: &[Stmt]) -> Vec<Stmt> {
    let significant: Vec<usize> = body
        .iter()
        .enumerate()
        .filter(|(_, s)| !matches!(s.kind, StmtKind::Comment { .. } | StmtKind::Directive { .. } | StmtKind::Const { .. } | StmtKind::Enum { .. }))
        .map(|(i, _)| i)
        .collect();
    if let [i] = significant.as_slice() {
        if let StmtKind::Routine { prefix, kind, name, params, flags, body: rb } = &body[*i].kind {
            if matches!(kind.as_str(), "subroutine" | "function") && !name.is_empty() && prefix.iter().all(|p| p == "safe") {
                let mut out: Vec<Stmt> = body[..*i].to_vec();
                let mut fl: Vec<String> = flags.iter().filter(|f| !f.starts_with("as ")).cloned().collect();
                // (df50: the program is a `safe function`: the header keeps the mark, for the run-time guard)
                if prefix.iter().any(|p| p == "safe") {
                    fl.push("$safe".to_string());
                }
                out.push(Stmt { kind: StmtKind::Header { kind: kind.clone(), name: name.clone(), params: params.clone(), flags: fl }, span: body[*i].span, blank_before: body[*i].blank_before });
                out.extend(rb.iter().cloned());
                out.extend(body[*i + 1..].iter().cloned());
                return out;
            }
        }
    }
    body.to_vec()
}

fn is_builtin(n: &str) -> Option<(u8, u8)> {
    BUILTINS.iter().find(|b| b.0 == n).map(|b| (b.1, b.2))
}

/// The name a member chain starts from, when the chain has at least one member (`line.qty`, `line.tags[2]`, `line{'qty'}`): not the
/// bare name itself.
fn member_root(e: &Expr) -> Option<&str> {
    let mut cur = e;
    let mut members = 0;
    loop {
        match cur {
            Expr::Dot(b, ..) | Expr::Substr(b, ..) | Expr::Coll(b, ..) | Expr::Member(b, ..) => {
                members += 1;
                cur = b;
            }
            Expr::Name(n, _) if members > 0 => return Some(n),
            _ => return None,
        }
    }
}

/// Does the body assign a member of `var` (`line.qty = 7`)?  Then the `for each` variable must write the row back.
fn body_assigns_member(body: &[Stmt], var: &str) -> bool {
    let mut found = false;
    ast::walk::walk_stmts(body, &mut |s| {
        if let StmtKind::Assign { target, .. } = &s.kind {
            if member_root(target) == Some(var) {
                found = true;
            }
        }
    });
    found
}

/// How a value written in the source reads as JSON inside a collection or list: `s` text (a quoted literal),
/// `n` number, `b` boolean (@true, @false), `j` a collection or list, `a` decided by the value at run time.
fn lit_mode(e: &Expr) -> char {
    match e {
        Expr::Str(..) | Expr::Interp(..) => 's',
        Expr::Num(..) => 'n',
        Expr::Unary(ast::UnOp::Neg, x, _) if matches!(&**x, Expr::Num(..)) => 'n',
        // `true` and `false` are boolean constants: a collection holds JSON true and false (an `@true` of an old program is rewritten to them)
        Expr::At(n, _) | Expr::Name(n, _) if n == "true" || n == "false" => 'b',
        Expr::CollLit(..) | Expr::ListLit(..) => 'j',
        Expr::Call(n, _, _) if n == "list" || n == "collection" || n == "jparse" => 'j',
        Expr::Paren(x, _) => lit_mode(x),
        _ => 'a',
    }
}

struct LoopCtx {
    cont: Vec<usize>,
    exit: Vec<usize>,
    /// Known continue target (LOOP): the top of the body.
    cont_to: Option<u32>,
    /// `for` (FOR / FOR EACH) or `loop`: what EXIT FOR / EXIT LOOP name.
    kind: &'static str,
    /// The control variable of a FOR (for `EXIT FOR i`).
    var: Option<String>,
    /// How many TRY blocks were open when the loop began (leaving it unwinds the ones above).
    try_depth: usize,
}

/// An open TRY block while its body (or a CATCH body) is generated.
#[derive(Clone)]
struct TryCtx {
    finally: Option<Vec<Stmt>>,
    /// Entries of the VM's handler stack this block holds at this point (a TRY ... FINALLY holds two in its body, one in a CATCH).
    active: usize,
}

struct Grp<'e> {
    kw: String,
    args: Vec<&'e Expr>,
}

/// A catalog file named in the program.
enum FileRef<'e> {
    Name(String),
    Dynamic(&'e Expr),
}

#[cfg(test)]
thread_local! {
    /// A test switch: the shapes table is not asked, so a test reaches the generator's own second guards (DF-27 T4).
    pub(crate) static SKIP_SHAPES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn shapes_off() -> bool {
    #[cfg(test)]
    {
        SKIP_SHAPES.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        false
    }
}

fn groups(items: &[Item]) -> (Vec<Grp<'_>>, bool) {
    let mut out = Vec::new();
    let mut cur = Grp { kw: String::new(), args: Vec::new() };
    let mut colon = false;
    for it in items {
        match it {
            Item::Expr(e) => cur.args.push(e),
            Item::Comma | Item::Stmt(_) => {}
            Item::Colon => colon = true,
            Item::Kw(k) => {
                out.push(cur);
                cur = Grp { kw: k.clone(), args: Vec::new() };
            }
        }
    }
    out.push(cur);
    (out, colon)
}

fn grp<'a, 'e>(g: &'a [Grp<'e>], kw: &str) -> Option<&'a Grp<'e>> {
    g.iter().find(|x| x.kw == kw)
}

pub(crate) struct Gen {
    file: String,
    errs: Vec<basic_check::Diagnostic>,
    code: Vec<Instr>,
    lines: Vec<u32>,
    line: u32,
    consts: Vec<String>,
    const_map: HashMap<String, u32>,
    vars: HashMap<String, u32>,
    var_names: Vec<String>,
    mats: HashMap<String, u32>,
    mat_names: Vec<String>,
    commons: Vec<CommonDecl>,
    common_vars: HashMap<String, (u32, u32)>,
    tries: Vec<TryInfo>,
    routines: Vec<Routine>,
    routine_ix: HashMap<String, u32>,
    routine_decl: Vec<(String, Vec<ast::Param>, bool, Vec<Stmt>)>,
    /// The module (the header routine's name) each routine of a whole-file module belongs to (DF-45).
    routine_mod: HashMap<String, String>,
    /// The routines that are a whole-file module's own header routine: closed to the caller both ways (DF-45 U2).
    routine_head: HashSet<String>,
    /// The routines marked `safe function` (df50): the run-time guard stops one that calls what is not safe.
    routine_safe: HashSet<String>,
    /// The `safe` functions only the new rules of df50 refuse, in a REBUILD of an older deployment: they run unmarked, exactly as before.
    legacy_safe: std::collections::BTreeSet<String>,
    /// The module variables of the routine being laid out: a name that the module's routines reach with `shared` is one variable per
    /// module, not the caller's (DF-45 U2c).
    cur_modvars: HashMap<String, String>,
    /// The routine being laid out is a module's head: a name it neither owns nor shares is not the caller's (DF-45 U2b).
    cur_closed: bool,
    /// The kind each function says it returns (`function f() as number`).
    routine_ret: HashMap<String, String>,
    locals: Option<HashMap<String, u32>>,
    nlocals: usize,
    scope: String,
    labels: HashMap<String, u32>,
    fixups: Vec<(usize, Option<usize>, String, u32)>,
    loops: Vec<LoopCtx>,
    /// The `for each` variables that ARE the row they stand on (names row 1): variable, the path walked, the hidden position counter.
    /// A member assigned inside the loop is written back at once to `path[counter]`.
    each_alias: Vec<(String, Expr, String)>,
    /// Plain names that hold only lists: `l[2]` is a position in them (`basic_check::analysis::list_names`).
    list_vars: std::collections::BTreeSet<String>,
    equates: HashMap<String, Expr>,
    ext_fns: HashMap<String, String>,
    exec_lines: std::collections::BTreeSet<u32>,
    tmp: usize,
    project: basic_check::Project,
    dir: Option<std::path::PathBuf>,
    inc_depth: usize,
    defined: HashSet<String>,
    is_function: bool,
    /// EQUATE, CONST and enum-member values, for constant defaults.
    cmap: ConstMap,
    /// Typed variables: `name` (the program's) or `routine:name` (a LOCAL routine's) -> `integer`, `decimal(2)` ...
    types: HashMap<String, String>,
    try_ctx: Vec<TryCtx>,
    sig_cache: HashMap<String, Option<Sig>>,
    /// The parameter names of the program or local routine being generated (for ARG.PRESENT).
    cur_params: Vec<(String, bool)>,
    /// The kind a function says it returns (`as number`): a returned value is made one of that kind.
    cur_ret: Option<String>,
    /// How the value being stored reads as JSON (`s` text, `n` number, `b` boolean, `j` collection or list, `a` by its look).
    store_mode: char,
    /// Every name the program assigns, declares or takes as a parameter: a bare name that is none of these, as the first argument of
    /// `read` / `has` / `new` / `delete`, is a catalog file (names stage 2).
    assigned: std::collections::BTreeSet<String>,
    /// The `transaction` blocks being generated, each with the jumps of its `rollback` statements (patched to the block's end).
    txn_blocks: Vec<Vec<usize>>,
    /// Greater than 0 while a `where` condition is generated: a field read there keeps the field's collation (`$dot.w`), so a
    /// comparison is made as the query language makes it (a case-blind field matches ignoring case).
    in_where: u32,
    /// True while the statement that is the condition of a WHILE / UNTIL is generated (its items may end in `do`).
    in_cond_stmt: bool,
}

#[cfg(test)]
pub(crate) fn generate(file: &str, program: &ast::Program, copts: &basic_check::Options) -> Result<crate::Program, Vec<Diagnostic>> {
    generate_with(file, program, copts, std::collections::BTreeSet::new())
}

/// `generate`, with the names of the `safe` functions that run unmarked (df50 S10: a rebuild of an older deployment).
pub(crate) fn generate_with(file: &str, program: &ast::Program, copts: &basic_check::Options, legacy_safe: std::collections::BTreeSet<String>) -> Result<crate::Program, Vec<Diagnostic>> {
    let dir = copts.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
    let mut g = Gen {
        file: file.to_string(),
        errs: Vec::new(),
        code: Vec::new(),
        lines: Vec::new(),
        line: 0,
        consts: Vec::new(),
        const_map: HashMap::new(),
        vars: HashMap::new(),
        var_names: Vec::new(),
        mats: HashMap::new(),
        mat_names: Vec::new(),
        commons: Vec::new(),
        common_vars: HashMap::new(),
        tries: Vec::new(),
        routines: Vec::new(),
        routine_ix: HashMap::new(),
        routine_decl: Vec::new(),
        routine_mod: HashMap::new(),
        routine_head: HashSet::new(),
        routine_safe: HashSet::new(),
        legacy_safe,
        cur_modvars: HashMap::new(),
        cur_closed: false,
        routine_ret: HashMap::new(),
        each_alias: Vec::new(),
        list_vars: std::collections::BTreeSet::new(),
        locals: None,
        nlocals: 0,
        scope: String::new(),
        labels: HashMap::new(),
        fixups: Vec::new(),
        loops: Vec::new(),
        equates: HashMap::new(),
        ext_fns: HashMap::new(),
        exec_lines: Default::default(),
        tmp: 0,
        project: copts.project.clone(),
        dir,
        inc_depth: 0,
        defined: HashSet::new(),
        is_function: false,
        cmap: ConstMap::new(),
        types: HashMap::new(),
        try_ctx: Vec::new(),
        sig_cache: HashMap::new(),
        cur_params: Vec::new(),
        cur_ret: None,
        store_mode: 'a',
        assigned: std::collections::BTreeSet::new(),
        txn_blocks: Vec::new(),
        in_where: 0,
        in_cond_stmt: false,
    };
    let body = g.expand(&single_routine_as_program(&program.body));
    g.assigned = basic_check::analysis::assigned_names(&body);
    g.list_vars = basic_check::analysis::list_names(&body);
    basic_syntax::walk::walk_stmts(&body, &mut |st| match &st.kind {
        StmtKind::Header { params, .. } | StmtKind::Routine { params, .. } => {
            for p in params {
                g.assigned.insert(p.name.clone());
            }
        }
        StmtKind::Local { decls } => {
            for d in decls {
                g.assigned.insert(d.name.clone());
            }
        }
        _ => {}
    });
    g.collect_consts(&body);
    let mut kind = Kind::Program;
    let mut name = String::new();
    let mut params = Vec::new();
    let mut var_args = false;
    let mut api = false;
    let mut safe = false;
    let mut runs_as = None;
    let mut typed_params: Vec<(u32, String, String, u32)> = Vec::new();
    // header
    let mut main: Vec<Stmt> = Vec::new();
    let mut test_routine = false;
    for s in &body {
        match &s.kind {
            StmtKind::Header { kind: k, name: n, params: ps, flags } => {
                // a test declares its parameters with a top-level `subroutine NAME(a, b)` after its `test 'name'` line: it stays a test
                // under the test's own name, and the sidecar's `args` fill the parameters (W0)
                let test_params = kind == Kind::Test && k == "subroutine";
                if !test_params {
                    kind = match k.as_str() {
                        "subroutine" => Kind::Subroutine,
                        "function" => Kind::Function,
                        "test" => Kind::Test,
                        _ => Kind::Program,
                    };
                    name = n.clone();
                }
                var_args = flags.iter().any(|f| f == "var.args");
                api = flags.iter().any(|f| f == "api");
                safe = flags.iter().any(|f| f == "$safe") && !g.legacy_safe.contains(&n.to_ascii_lowercase());
                runs_as = flags.iter().find_map(|f| f.strip_prefix("runs as ")).map(str::to_string);
                for p in ps {
                    let slot = g.var_slot(&p.name);
                    if p.is_mat {
                        g.mat_slot(&p.name);
                    }
                    let default = p.default.as_ref().and_then(|d| g.default_text(d));
                    params.push(crate::Param { name: p.name.clone(), slot, is_mat: p.is_mat, default, ty: p.ty.clone(), dir: p.dir.clone(), by: p.by.clone() });
                    // an ordinary routine's typed parameter is checked when the program starts
                    if let (Some(t), false) = (&p.ty, api) {
                        g.types.insert(p.name.clone(), t.clone());
                        typed_params.push((slot, p.name.clone(), t.clone(), s.span.line));
                    }
                }
                g.cur_params = ps.iter().map(|p| (p.name.clone(), p.default.is_some())).collect();
                g.is_function = kind == Kind::Function;
            }
            // a test whose parameters are declared `subroutine NAME(a, b)` ... `end subroutine` right after its `test 'name'` line: the
            // block is the test's own body, run with the sidecar's `args` as its parameters (W0)
            StmtKind::Routine { prefix, kind: rk, params: rp, body: rb, .. } if kind == Kind::Test && rk == "subroutine" && prefix.is_empty() && !test_routine && main.iter().all(|m| matches!(m.kind, StmtKind::Comment { .. })) => {
                test_routine = true;
                for p in rp {
                    let slot = g.var_slot(&p.name);
                    let default = p.default.as_ref().and_then(|d| g.default_text(d));
                    params.push(crate::Param { name: p.name.clone(), slot, is_mat: p.is_mat, default, ty: p.ty.clone(), dir: p.dir.clone(), by: p.by.clone() });
                    if let Some(t) = &p.ty {
                        g.types.insert(p.name.clone(), t.clone());
                        typed_params.push((slot, p.name.clone(), t.clone(), s.span.line));
                    }
                }
                g.cur_params = rp.iter().map(|p| (p.name.clone(), p.default.is_some())).collect();
                main.extend(rb.iter().cloned());
            }
            StmtKind::Routine { prefix, kind: rk, name: rn, params: rp, body: rb, flags } => {
                if let Some(t) = flags.iter().find_map(|f| f.strip_prefix("as ")) {
                    g.routine_ret.insert(rn.clone(), t.to_string());
                }
                if prefix.iter().any(|p| p == "public" || p == "private") || !matches!(rk.as_str(), "subroutine" | "function") {
                    g.not_avail(s.span, "class members and objects");
                    continue;
                }
                let idx = g.routine_decl.len() as u32;
                g.routine_ix.insert(rn.clone(), idx);
                if let Some(m) = prefix.iter().find_map(|p| p.strip_prefix("$mod:")) {
                    g.routine_mod.insert(rn.clone(), m.to_string());
                }
                if prefix.iter().any(|p| p == "$modhead") {
                    g.routine_head.insert(rn.clone());
                }
                if prefix.iter().any(|p| p == "safe") {
                    g.routine_safe.insert(rn.clone());
                }
                g.routine_decl.push((rn.clone(), rp.clone(), rk == "function", rb.clone()));
            }
            _ => main.push(s.clone()),
        }
    }
    g.prescan(&main);
    for (_, _, _, rb) in g.routine_decl.clone() {
        g.prescan(&rb);
    }
    // typed LOCAL variables of the program (those of a LOCAL routine are `routine:name`)
    basic_syntax::walk::walk_stmts(&main, &mut |st| {
        if let StmtKind::Local { decls } = &st.kind {
            for d in decls {
                if let Some(t) = &d.ty {
                    g.types.insert(d.name.clone(), t.clone());
                }
            }
        }
    });
    for (rn, rp, _, rb) in g.routine_decl.clone() {
        for p in &rp {
            if let Some(t) = &p.ty {
                g.types.insert(format!("{}:{}", rn, p.name), t.clone());
            }
        }
        basic_syntax::walk::walk_stmts(&rb, &mut |st| {
            if let StmtKind::Local { decls } = &st.kind {
                for d in decls {
                    if let Some(t) = &d.ty {
                        g.types.insert(format!("{}:{}", rn, d.name), t.clone());
                    }
                }
            }
        });
    }
    // the program's typed parameters are checked as it starts
    for (slot, pname, ty, line) in &typed_params {
        g.line = *line;
        g.emit(Instr::LoadRaw(Loc::Global(*slot)));
        g.type_check(pname, ty);
        g.emit(Instr::Store(Loc::Global(*slot)));
    }
    g.gen_block_noexpand(&main);
    g.emit(Instr::End);
    // routines
    let decls = g.routine_decl.clone();
    for (rn, rp, is_fn, rb) in decls {
        let entry = g.code.len() as u32;
        let mut loc = HashMap::new();
        for p in &rp {
            let n = loc.len() as u32;
            loc.insert(p.name.clone(), n);
        }
        for s in &rb {
            if let StmtKind::Generic { verb, items, .. } = &s.kind {
                if verb == "private" {
                    for it in items {
                        if let Item::Expr(e) = it {
                            let nm = match e {
                                Expr::Name(n, _) | Expr::Call(n, _, _) => n.clone(),
                                _ => continue,
                            };
                            let n = loc.len() as u32;
                            loc.entry(nm).or_insert(n);
                        }
                    }
                }
            }
        }
        // LOCAL names belong to the routine, wherever in its body they are declared
        basic_syntax::walk::walk_stmts(&rb, &mut |st| {
            if let StmtKind::Local { decls } = &st.kind {
                for d in decls {
                    let n = loc.len() as u32;
                    loc.entry(d.name.clone()).or_insert(n);
                }
            }
        });
        // locals by default (names stage 4): every name the routine assigns is its own, except the ones it says it `shared`
        {
            let mut shared: HashSet<String> = HashSet::new();
            basic_syntax::walk::walk_stmts(&rb, &mut |st| {
                if let StmtKind::Generic { verb, items, .. } = &st.kind {
                    if verb == "shared" {
                        for it in items {
                            if let Item::Expr(Expr::Name(n, _)) = it {
                                shared.insert(n.clone());
                            }
                        }
                    }
                }
            });
            // a whole-file module's variables (what its routines reach with `shared`) are the module's one each, not the caller's (DF-45 U2c)
            g.cur_modvars.clear();
            g.cur_closed = g.routine_head.contains(&rn);
            if let Some(m) = g.routine_mod.get(&rn).cloned() {
                let mut names: HashSet<String> = HashSet::new();
                let mut head_params: HashSet<String> = HashSet::new();
                for (o, op, _, ob) in g.routine_decl.iter() {
                    if g.routine_mod.get(o) != Some(&m) {
                        continue;
                    }
                    if g.routine_head.contains(o) {
                        head_params.extend(op.iter().map(|p| p.name.clone()));
                    }
                    basic_syntax::walk::walk_stmts(ob, &mut |st| {
                        if let StmtKind::Generic { verb, items, .. } = &st.kind {
                            if verb == "shared" {
                                for it in items {
                                    if let Item::Expr(Expr::Name(n, _)) = it {
                                        names.insert(n.clone());
                                    }
                                }
                            }
                        }
                    });
                }
                for n in names {
                    if !head_params.contains(&n) {
                        g.cur_modvars.insert(n.clone(), format!("{}${}", m, n));
                    }
                }
            }
            for n in basic_check::analysis::assigned_names(&rb) {
                if !shared.contains(&n) && !g.cur_modvars.contains_key(&n) && !n.starts_with('@') && !g.common_vars.contains_key(&n) {
                    let k = loc.len() as u32;
                    loc.entry(n).or_insert(k);
                }
            }
        }
        g.locals = Some(loc);
        g.cur_ret = g.routine_ret.get(&rn).cloned();
        g.scope = format!("{}:", rn);
        g.nlocals = g.locals.as_ref().map(|l| l.len()).unwrap_or(0);
        g.cur_params = rp.iter().map(|p| (p.name.clone(), p.default.is_some())).collect();
        g.try_ctx.clear();
        // typed parameters are checked as the routine starts
        for (i, p) in rp.iter().enumerate() {
            if let Some(t) = &p.ty {
                g.line = rb.first().map(|s| s.span.line).unwrap_or(0);
                g.emit(Instr::LoadRaw(Loc::Local(i as u32)));
                g.type_check(&p.name, t);
                g.emit(Instr::Store(Loc::Local(i as u32)));
            }
        }
        g.gen_block(&rb);
        // the routine's closing END gives control back to the caller (it used to end the whole run)
        g.emit(Instr::Return);
        let nl = g.locals.as_ref().map(|l| l.len()).unwrap_or(0).max(g.nlocals);
        g.routines.push(Routine {
            name: rn.clone(),
            entry,
            nparams: rp.len(),
            nlocals: nl,
            is_function: is_fn,
            pnames: rp.iter().map(|p| p.name.clone()).collect(),
            // arguments go by value unless the parameter says `byref`, in every routine (DF-45 U4)
            by: rp.iter().map(|p| p.by.clone().or_else(|| Some("byval".to_string()))).collect(),
            // safe only when marked `safe` and the checker found nothing (the compile stops on B0274; B0282 is a rebuild's old function)
            safe: g.routine_safe.contains(&rn) && !g.legacy_safe.contains(&rn),
        });
        g.cur_modvars.clear();
        g.cur_closed = false;
        g.locals = None;
        g.cur_ret = None;
        g.scope = String::new();
    }
    // labels
    let fixups = std::mem::take(&mut g.fixups);
    for (at, ti, label, line) in fixups {
        match g.labels.get(&label).copied() {
            Some(t) => g.patch(at, ti, t),
            None => {
                let span = ast::Span { line, col: 1, ..Default::default() };
                let shown = label.rsplit(':').next().unwrap_or(&label).to_uppercase();
                g.errs.push(mk(&g.file, span, "B0113", Severity::Error, format!("label {} not found", shown)));
            }
        }
    }
    if !g.errs.is_empty() {
        return Err(g.errs);
    }
    Ok(crate::Program {
        name,
        file: file.to_string(),
        kind,
        params,
        var_args,
        api,
        safe,
        runs_as,
        nvars: g.var_names.len(),
        var_names: g.var_names,
        mat_names: g.mat_names,
        code: g.code,
        lines: g.lines,
        consts: g.consts,
        commons: g.commons,
        tries: g.tries,
        routines: g.routines,
        exec_lines: g.exec_lines,
        source_hash: 0,
        digest: [0; 32],
    })
}

impl Gen {
    // ---------------------------------------------------------------- plumbing

    fn emit(&mut self, i: Instr) -> usize {
        self.code.push(i);
        self.lines.push(self.line);
        self.code.len() - 1
    }
    fn pc(&self) -> u32 {
        self.code.len() as u32
    }
    fn err(&mut self, span: ast::Span, code: &'static str, msg: impl Into<String>) {
        let e = mk(&self.file, span, code, Severity::Error, msg);
        self.errs.push(e);
    }
    /// DF-27 (R7): a statement that lacks a part it needs is an error in the checker's own words, never a silent return.  The checker
    /// refuses it first (B0147), so this is the second guard, seen by `compile` only when the checker was skipped.  Always `true`: what
    /// a `gen_file_stmt` arm answers (the statement is handled - refused).
    fn dropped(&mut self, s: &Stmt, verb: &str) -> bool {
        self.err(s.span, "B0147", basic_check::shapes::words_of(verb));
        true
    }
    fn not_avail(&mut self, span: ast::Span, what: &str) {
        let c = self.konst(&format!("{} is not yet available", what));
        self.line = span.line;
        self.emit(Instr::NotAvail(c));
    }
    fn konst(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.const_map.get(s) {
            return i;
        }
        let i = self.consts.len() as u32;
        self.consts.push(s.to_string());
        self.const_map.insert(s.to_string(), i);
        i
    }
    fn push_str(&mut self, s: &str) {
        let c = self.konst(s);
        self.emit(Instr::Const(c));
    }
    fn var_slot(&mut self, n: &str) -> u32 {
        if let Some(&i) = self.vars.get(n) {
            return i;
        }
        let i = self.var_names.len() as u32;
        self.var_names.push(n.to_string());
        self.vars.insert(n.to_string(), i);
        i
    }
    fn mat_slot(&mut self, n: &str) -> u32 {
        if let Some(&i) = self.mats.get(n) {
            return i;
        }
        let i = self.mat_names.len() as u32;
        self.mat_names.push(n.to_string());
        self.mats.insert(n.to_string(), i);
        i
    }
    fn loc(&mut self, n: &str) -> Loc {
        if let Some(l) = &self.locals {
            if let Some(&i) = l.get(n) {
                return Loc::Local(i);
            }
        }
        if let Some(&(b, p)) = self.common_vars.get(n) {
            return Loc::Common(b, p);
        }
        if self.locals.is_some() {
            if let Some(h) = self.cur_modvars.get(n).cloned() {
                return Loc::Global(self.var_slot(&h));
            }
            // a module's head routine is closed: a name it only reads is not the caller's (DF-45 U2b); it reads as unassigned
            if self.cur_closed && n.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
                if let Some(l) = self.locals.as_mut() {
                    let k = l.len() as u32;
                    l.insert(n.to_string(), k);
                    return Loc::Local(k);
                }
            }
        }
        Loc::Global(self.var_slot(n))
    }
    /// The path of an assignment target with every index that is more than a name or a literal evaluated ONCE, in its place in the order
    /// (the base before the index), into a hidden variable: the path is walked in and walked back (`a.g[f()].m = v` reads the row, then
    /// writes it back), and an index with a call in it must not run twice (S6).  None: nothing to hoist.
    fn hoist_indexes(&mut self, e: &Expr) -> Option<Expr> {
        match e {
            Expr::Dot(b, n, x, sp) => self.hoist_indexes(b).map(|b2| Expr::Dot(Box::new(b2), n.clone(), x.clone(), *sp)),
            Expr::Substr(b, args, sp) if args.len() == 1 => {
                let inner = self.hoist_indexes(b);
                let simple = matches!(&args[0], Expr::Num(..) | Expr::Str(..) | Expr::Name(..));
                if inner.is_none() && simple {
                    return None;
                }
                let base = inner.unwrap_or_else(|| (**b).clone());
                if simple {
                    return Some(Expr::Substr(Box::new(base), args.clone(), *sp));
                }
                self.expr(&args[0]);
                self.tmp += 1;
                let n = format!("#t{}", self.tmp);
                let l = Loc::Global(self.var_slot(&n));
                self.emit(Instr::Store(l));
                Some(Expr::Substr(Box::new(base), vec![Expr::Name(n, *sp)], *sp))
            }
            _ => None,
        }
    }
    fn tmp_loc(&mut self) -> Loc {
        self.tmp += 1;
        let n = format!("#t{}", self.tmp);
        Loc::Global(self.var_slot(&n))
    }
    fn patch(&mut self, at: usize, ti: Option<usize>, t: u32) {
        match &mut self.code[at] {
            Instr::Jump(x) | Instr::JumpIf(x) | Instr::JumpIfNot(x) | Instr::Gosub(x) | Instr::ReturnTo(x) | Instr::JumpIfAborted(x) | Instr::JumpIfKeep(x) => *x = t,
            Instr::ForEachNext { end, .. } | Instr::ForEachPairNext { end, .. } | Instr::EachRec { end, .. } => *end = t,
            Instr::OnJump { targets, .. } => {
                if let Some(i) = ti {
                    targets[i] = t;
                }
            }
            _ => {}
        }
    }
    fn patch_here(&mut self, at: usize) {
        let t = self.pc();
        self.patch(at, None, t);
    }
    fn label_fix(&mut self, at: usize, ti: Option<usize>, name: &str) {
        let key = format!("{}{}", self.scope, name);
        self.fixups.push((at, ti, key, self.line));
    }

    // ---------------------------------------------------------------- constants, types, signatures

    /// Gather the program's EQUATEs, CONSTs and enum members: they stand for their values wherever they are written.
    fn collect_consts(&mut self, stmts: &[Stmt]) {
        // the marks are constants of the language: fm, vm, sm, tm (batch 2b; they replace @fm, @vm, @sm, @tm)
        // (`true` and `false` are boolean constants, made by `$true` / `$false`: see `expr`)
        for (n, mark) in [("fm", "\u{1d}"), ("vm", "\u{1e}"), ("sm", "\u{1f}"), ("tm", "\u{1a}")] {
            self.equates.entry(n.to_string()).or_insert_with(|| Expr::Str(mark.to_string(), Layout('\''), Default::default()));
        }
        let mut base = ConstMap::new();
        for (n, e) in &self.equates {
            base.insert(n.clone(), e.clone());
        }
        // EQUATE statements: `equate name to value, ...`
        ast::walk::walk_stmts(stmts, &mut |s| {
            if let StmtKind::Generic { verb, items, .. } = &s.kind {
                if verb == "equate" {
                    let mut i = 0;
                    while i < items.len() {
                        if let (Some(Item::Expr(Expr::Name(n, _))), Some(Item::Kw(k)), Some(Item::Expr(v))) = (items.get(i), items.get(i + 1), items.get(i + 2)) {
                            if k == "to" {
                                base.insert(n.clone(), v.clone());
                            }
                            i += 3;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        });
        let (map, _errs) = consts::collect(stmts, &base);
        for (n, e) in &map {
            if !base.contains_key(n) {
                self.equates.insert(n.clone(), e.clone());
            }
        }
        self.cmap = map;
        // `true` and `false` are boolean constants made by `$true` / `$false` (a value that shows as 1 / 0 and is JSON true / false in a
        // collection); they stand for the call wherever they are written and are constants to the checks, but not to `cmap`, where
        // `consts::eval` knows them by name and a parameter default stays the text 1 / 0
        for (n, f) in [("true", "$true"), ("false", "$false")] {
            self.equates.entry(n.to_string()).or_insert_with(|| Expr::Call(f.to_string(), Vec::new(), Default::default()));
        }
    }

    /// A parameter default as text, when it is a constant.
    fn default_text(&self, d: &Expr) -> Option<String> {
        match d {
            Expr::Num(n, _) => Some(n.clone()),
            Expr::Str(t, _, _) => Some(t.clone()),
            other => consts::eval(other, &self.cmap).ok(),
        }
    }

    /// `[value]` -> value checked against the local type `ty` of variable `name`.
    fn type_check(&mut self, name: &str, ty: &str) {
        let t = self.konst(ty);
        let n = self.konst(name);
        self.emit(Instr::TypeCheck { ty: t, name: n });
    }

    /// The type a variable was declared with (`LOCAL x AS INTEGER`, `p AS DATE`), as this routine or the program sees it.
    fn type_of(&self, n: &str) -> Option<String> {
        if let Some(l) = &self.locals {
            if l.contains_key(n) {
                return self.types.get(&format!("{}{}", self.scope, n)).cloned();
            }
        }
        self.types.get(n).cloned()
    }

    fn ext_sig(&mut self, name: &str) -> Option<Sig> {
        if !self.sig_cache.contains_key(name) {
            let s = calls::program_sig(&self.project, self.dir.as_deref(), name);
            self.sig_cache.insert(name.to_string(), s);
        }
        self.sig_cache.get(name).cloned().flatten()
    }

    /// The signature of the LOCAL routine `n`, when there is one.
    fn local_sig(&self, n: &str) -> Option<Sig> {
        let &r = self.routine_ix.get(n)?;
        let (_, ps, is_fn, _) = &self.routine_decl[r as usize];
        Some(Sig { params: ps.clone(), var_args: false, local: true, is_function: *is_fn })
    }

    /// The arguments of a call laid against the callee's parameters when the call names arguments or the
    /// callee has defaults: the full argument list in parameter order (a left-out parameter is its constant
    /// default) and the bit mask of the parameters left out.  None: the call keeps the old, positional rules.
    fn plan_args(&mut self, name: &str, sig: &Sig, args: &[Expr]) -> Option<(Vec<Expr>, u64)> {
        let b = calls::bind_args(sig, args, name, &|_| true);
        if !b.strict || !b.errors.is_empty() {
            return None;
        }
        let last = b.slots.iter().rposition(|s| s.is_some());
        // an external callee fills its trailing defaults itself; a local routine takes every parameter
        let upto = if sig.local { sig.params.len() } else { last.map(|l| l + 1).unwrap_or(0) };
        let mut out: Vec<Expr> = Vec::new();
        let mut omit = 0u64;
        for i in 0..upto {
            match b.slots[i] {
                Some(e) => out.push(e.clone()),
                None => {
                    let d = sig.params[i].default.as_ref().and_then(|d| self.default_text(d)).unwrap_or_default();
                    out.push(consts::literal_expr(&d, ast::Span::default()));
                    if i < 64 {
                        omit |= 1 << i;
                    }
                }
            }
        }
        out.extend(b.extra.iter().map(|e| (*e).clone()));
        // trailing parameters left out of an external call are omitted too
        if !sig.local {
            for i in upto..sig.params.len() {
                if i < 64 {
                    omit |= 1 << i;
                }
            }
        }
        Some((out, omit))
    }

    // ---------------------------------------------------------------- pre-scan and includes

    fn expand(&mut self, stmts: &[Stmt]) -> Vec<Stmt> {
        let mut out = Vec::new();
        let mut active: Vec<bool> = Vec::new();
        for s in stmts {
            if let StmtKind::Directive { name, args } = &s.kind {
                match name.as_str() {
                    "ifdef" | "ifndef" => {
                        let d = self.defined.contains(&args.trim().to_ascii_lowercase());
                        active.push(if name == "ifdef" { d } else { !d });
                        continue;
                    }
                    "else" => {
                        if let Some(l) = active.last_mut() {
                            *l = !*l;
                        }
                        continue;
                    }
                    "endif" => {
                        active.pop();
                        continue;
                    }
                    _ => {}
                }
            }
            if active.iter().any(|a| !a) {
                continue;
            }
            // `use name` brings in a module the way an include did: its procedures and constants become callable
            let inc_args: Option<String> = match &s.kind {
                StmtKind::Directive { name, args } if name == "include" => Some(args.clone()),
                StmtKind::Generic { verb, items, .. } if verb == "use" => match items.first() {
                    Some(Item::Expr(Expr::Name(m, _))) => Some(m.clone()),
                    _ => None,
                },
                _ => None,
            };
            // `use pricing (with_vat as list_with_vat)`: the module's names under the names this program gives them
            let mut inc_aliases: Vec<(String, String)> = Vec::new();
            if let StmtKind::Generic { verb, items, .. } = &s.kind {
                if verb == "use" {
                    let rest: Vec<&Item> = items.iter().skip(1).filter(|i| !matches!(i, Item::Comma)).collect();
                    for w in rest.chunks(3) {
                        if let [Item::Expr(Expr::Name(a, _)), Item::Kw(k), Item::Expr(Expr::Name(b, _))] = w {
                            if k == "as" {
                                inc_aliases.push((a.clone(), b.clone()));
                            }
                        }
                    }
                }
            }
            match &s.kind {
                _ if inc_args.is_some() => {
                    let args = inc_args.as_deref().unwrap_or("");
                    if self.inc_depth > 8 {
                        continue;
                    }
                    if let Some((_, src)) = self.project.module_source(self.dir.as_deref(), args) {
                        let src = basic_syntax::lexer::rename_names(&src, &inc_aliases);
                        let parsed = ast::parse(&src);
                        self.inc_depth += 1;
                        let inner = self.expand(&parsed.program.body);
                        self.inc_depth -= 1;
                        out.extend(module_statements(inner));
                    }
                }
                StmtKind::Directive { name, args } if name == "define" => {
                    let mut it = args.trim().splitn(2, char::is_whitespace);
                    let n = it.next().unwrap_or("").to_ascii_lowercase();
                    let v = it.next().unwrap_or("1").trim();
                    self.defined.insert(n.clone());
                    let parsed = ast::parse(&format!("x = {}\n", v));
                    if let Some(Stmt { kind: StmtKind::Assign { value, .. }, .. }) = parsed.program.body.first() {
                        self.equates.insert(n, value.clone());
                    }
                }
                // (`$legacy_forms` is refused by the checker, B0263, so no program that compiles holds it)
                StmtKind::Directive { name, .. } if name == "legacy.forms" => {}
                _ => out.push(s.clone()),
            }
        }
        out
    }

    fn prescan(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match &s.kind {
                StmtKind::Generic { verb, items, clauses } => {
                    let names = matches!(verb.as_str(), "dim" | "redim" | "matread" | "matreadl" | "matreadu" | "matwrite" | "matwriteu" | "matparse" | "matbuild" | "mat");
                    if names {
                        for it in items {
                            if let Item::Expr(e) = it {
                                match e {
                                    Expr::Call(n, _, _) | Expr::Name(n, _) => {
                                        self.mat_slot(n);
                                    }
                                    Expr::Binary(ast::BinOp::Eq, l, r, _) => {
                                        if let Expr::Name(n, _) = &**l {
                                            self.mat_slot(n);
                                        }
                                        if let Expr::Mat(n, _) = &**r {
                                            self.mat_slot(n);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    if verb == "deffun" {
                        // `deffun name(args) calling 'x'`: the catalogued program is `x` (the system catalogue's `!` dropped)
                        let target = items.iter().position(|i| matches!(i, Item::Kw(k) if k == "calling")).and_then(|p| match items.get(p + 1) {
                            Some(Item::Expr(Expr::Str(t, _, _))) => Some(t.trim_start_matches(['!', '_', '$']).to_string()),
                            _ => None,
                        });
                        for it in items {
                            if let Item::Expr(Expr::Call(n, _, _)) = it {
                                if !items.iter().any(|i| matches!(i, Item::Kw(k) if k == "local")) {
                                    self.ext_fns.insert(n.clone(), target.clone().unwrap_or_else(|| n.clone()));
                                }
                            }
                        }
                    }
                    for c in clauses {
                        self.prescan(&c.body);
                    }
                    for it in items {
                        if let Item::Stmt(st) = it {
                            self.prescan(std::slice::from_ref(&**st));
                        }
                    }
                }
                StmtKind::Block { body, .. } => self.prescan(body),
                StmtKind::Case { leading, arms, .. } => {
                    self.prescan(leading);
                    for a in arms {
                        self.prescan(&a.body);
                    }
                }
                StmtKind::Try { body, catches, finally } => {
                    self.prescan(body);
                    for c in catches {
                        self.prescan(&c.body);
                    }
                    if let Some(f) = finally {
                        self.prescan(f);
                    }
                }
                StmtKind::Common { name: _, vars, .. } => {
                    for v in vars {
                        if let Expr::Call(n, _, _) = v {
                            self.mat_slot(n);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // ---------------------------------------------------------------- statements

    fn gen_block(&mut self, stmts: &[Stmt]) {
        let ex = self.expand(stmts);
        self.gen_block_noexpand(&ex);
    }

    fn gen_block_noexpand(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.gen_stmt(s);
        }
    }

    fn gen_stmt(&mut self, s: &Stmt) {
        self.line = s.span.line;
        match &s.kind {
            StmtKind::Comment { .. } | StmtKind::Header { .. } => {}
            StmtKind::Directive { name, .. } => {
                // listing and cataloguing directives change nothing a program does; the others must not be silently ignored
                if matches!(name.as_str(), "mode" | "dict") {
                    self.err(s.span, "B0145", format!("${} is not supported in WebMV BASIC", name));
                }
            }
            StmtKind::Error { .. } => {}
            StmtKind::Routine { .. } => {}
            StmtKind::Label(n) => {
                let key = format!("{}{}", self.scope, n);
                let pc = self.pc();
                self.labels.insert(key, pc);
            }
            StmtKind::Assign { target, op, value } => {
                self.exec_lines.insert(s.span.line);
                let v = match op.as_str() {
                    "=" => value.clone(),
                    o => {
                        let bop = match o {
                            "+=" => ast::BinOp::Add,
                            "-=" => ast::BinOp::Sub,
                            "*=" => ast::BinOp::Mul,
                            "/=" => ast::BinOp::Div,
                            _ => ast::BinOp::Cat,
                        };
                        Expr::Binary(bop, Box::new(target.clone()), Box::new(value.clone()), s.span)
                    }
                };
                self.expr(&v);
                self.store_mode = if op == "=" { lit_mode(value) } else { 'a' };
                self.store_top(target);
                self.store_mode = 'a';
                // a member of a `for each` variable that is the row it stands on: the row goes back to its place in the path walked
                if let Some(root) = member_root(target) {
                    if let Some((var, path, counter)) = self.each_alias.iter().rev().find(|(v, _, _)| v == root).cloned() {
                        let sp = s.span;
                        self.expr(&Expr::Name(var, sp));
                        self.store_top(&Expr::Substr(Box::new(path), vec![Expr::Name(counter, sp)], sp));
                    }
                }
            }
            StmtKind::ExprStmt(_) => self.not_avail(s.span, "objects"),
            StmtKind::Generic { verb, items, clauses } => self.gen_generic(s, verb, items, clauses),
            StmtKind::Common { name, vars, lifetime } => {
                let idx = self.commons.len() as u32;
                self.commons.push(CommonDecl { name: name.clone(), session: lifetime.as_deref() == Some("session"), size: vars.len() });
                for (i, v) in vars.iter().enumerate() {
                    if let Expr::Name(n, _) = v {
                        self.common_vars.insert(n.clone(), (idx, i as u32));
                    }
                }
            }
            StmtKind::Block { verb, items, body, closer } => self.gen_block_stmt(s, verb, items, body, closer),
            StmtKind::Case { subject: None, leading, arms } => {
                self.exec_lines.insert(s.span.line);
                self.gen_block(leading);
                let mut ends = Vec::new();
                for a in arms {
                    let test = a.tests.first();
                    if let Some(CaseTest::Bool(e)) = test {
                        self.line = e.span().line;
                    }
                    self.exec_lines.insert(self.line);
                    let j = match test {
                        Some(CaseTest::Bool(e)) => {
                            self.expr(e);
                            Some(self.emit(Instr::JumpIfNot(0)))
                        }
                        // CASE ELSE in the bare form is CASE 1: always taken
                        _ => None,
                    };
                    self.gen_block(&a.body);
                    ends.push(self.emit(Instr::Jump(0)));
                    if let Some(j) = j {
                        self.patch_here(j);
                    }
                }
                for e in ends {
                    self.patch_here(e);
                }
            }
            StmtKind::Case { subject: Some(subject), leading, arms } => {
                self.exec_lines.insert(s.span.line);
                self.gen_block(leading);
                // the subject is evaluated once
                let tmp = self.tmp_loc();
                self.expr(subject);
                self.emit(Instr::Store(tmp));
                let mut ends = Vec::new();
                for a in arms {
                    let mut to_body: Vec<usize> = Vec::new();
                    for t in &a.tests {
                        match t {
                            CaseTest::Value(v) | CaseTest::Bool(v) => {
                                self.line = v.span().line;
                                self.emit(Instr::Load(tmp));
                                self.expr(v);
                                self.emit(Instr::Bin(ast::BinOp::Eq));
                                to_body.push(self.emit(Instr::JumpIf(0)));
                            }
                            CaseTest::Range(lo, hi) => {
                                self.line = lo.span().line;
                                self.emit(Instr::Load(tmp));
                                self.expr(lo);
                                self.emit(Instr::Bin(ast::BinOp::Ge));
                                let skip = self.emit(Instr::JumpIfNot(0));
                                self.emit(Instr::Load(tmp));
                                self.expr(hi);
                                self.emit(Instr::Bin(ast::BinOp::Le));
                                to_body.push(self.emit(Instr::JumpIf(0)));
                                self.patch_here(skip);
                            }
                            CaseTest::Is(op, v) => {
                                self.line = v.span().line;
                                self.emit(Instr::Load(tmp));
                                self.expr(v);
                                self.emit(Instr::Bin(*op));
                                to_body.push(self.emit(Instr::JumpIf(0)));
                            }
                            CaseTest::Else => to_body.push(self.emit(Instr::Jump(0))),
                        }
                    }
                    let next = self.emit(Instr::Jump(0));
                    for j in to_body {
                        self.patch_here(j);
                    }
                    self.gen_block(&a.body);
                    ends.push(self.emit(Instr::Jump(0)));
                    self.patch_here(next);
                }
                for e in ends {
                    self.patch_here(e);
                }
            }
            StmtKind::Try { body, catches, finally } => {
                self.exec_lines.insert(s.span.line);
                let names_of = |c: &ast::Catch| -> Vec<String> {
                    let names: Vec<String> = c.codes().into_iter().map(|(n, quoted)| if quoted { n.to_ascii_lowercase() } else { n }).collect();
                    // a CATCH with no name takes what the data and the system answer, never a `sys.*` error of the program's own
                    if names.is_empty() && !c.items.iter().any(|i| matches!(i, Item::Kw(k) if k != "as")) {
                        vec!["sys$reg".to_string()]
                    } else {
                        names
                    }
                };
                match finally {
                    None => {
                        let ti = self.tries.len() as u32;
                        self.tries.push(TryInfo { catches: Vec::new() });
                        self.emit(Instr::TryBegin(ti));
                        self.try_ctx.push(TryCtx { finally: None, active: 1 });
                        self.gen_block(body);
                        self.try_ctx.pop();
                        self.emit(Instr::TryEnd);
                        let mut ends = vec![self.emit(Instr::Jump(0))];
                        let mut infos = Vec::new();
                        for c in catches {
                            infos.push((names_of(c), self.pc()));
                            if let Some(v) = c.var() {
                                let l = self.loc(v);
                                self.emit(Instr::CatchVal(l));
                            }
                            self.gen_block(&c.body);
                            ends.push(self.emit(Instr::Jump(0)));
                        }
                        self.tries[ti as usize].catches = infos;
                        for e in ends {
                            self.patch_here(e);
                        }
                    }
                    Some(fin) => {
                        // an outer handler catches whatever the CATCH clauses do not take (or throw themselves): it runs
                        // FINALLY and raises the error again; the inner one holds the user's CATCH clauses
                        let tf = self.tries.len() as u32;
                        self.tries.push(TryInfo { catches: Vec::new() });
                        let tc = self.tries.len() as u32;
                        self.tries.push(TryInfo { catches: Vec::new() });
                        self.emit(Instr::TryBegin(tf));
                        self.emit(Instr::TryBegin(tc));
                        self.try_ctx.push(TryCtx { finally: Some(fin.clone()), active: 2 });
                        self.gen_block(body);
                        self.try_ctx.pop();
                        self.emit(Instr::TryEnd);
                        let mut after: Vec<usize> = vec![self.emit(Instr::Jump(0))];
                        let mut infos = Vec::new();
                        for c in catches {
                            infos.push((names_of(c), self.pc()));
                            if let Some(v) = c.var() {
                                let l = self.loc(v);
                                self.emit(Instr::CatchVal(l));
                            }
                            // inside a CATCH body only the outer handler is open
                            self.try_ctx.push(TryCtx { finally: Some(fin.clone()), active: 1 });
                            self.gen_block(&c.body);
                            self.try_ctx.pop();
                            after.push(self.emit(Instr::Jump(0)));
                        }
                        self.tries[tc as usize].catches = infos;
                        for j in after {
                            self.patch_here(j);
                        }
                        self.emit(Instr::TryEnd);
                        // the normal way out
                        self.gen_block(fin);
                        let done = self.emit(Instr::Jump(0));
                        // the error way out
                        let handler = self.pc();
                        self.tries[tf as usize].catches = vec![(vec!["sys$finally".to_string()], handler)];
                        let saved = self.tmp_loc();
                        self.emit(Instr::ExcSave(saved));
                        self.gen_block(fin);
                        self.emit(Instr::Rethrow(saved));
                        self.patch_here(done);
                    }
                }
            }
            StmtKind::Local { decls } => {
                self.exec_lines.insert(s.span.line);
                for d in decls {
                    if let Some(init) = &d.init {
                        self.expr(init);
                        self.store_top(&Expr::Name(d.name.clone(), s.span));
                    }
                }
            }
            // CONST and ENUM are compile-time only: their names stand for their values (see `collect_consts`)
            StmtKind::Const { .. } | StmtKind::Enum { .. } => {}
        }
    }

    /// Leave the TRY blocks above `to` (an EXIT, CONTINUE or RETURN passing out of them): drop each one's handlers and
    /// run its FINALLY, innermost first.  Nothing is emitted when none of them has a FINALLY, so a TRY without one
    /// compiles exactly as before.
    fn unwind_tries(&mut self, to: usize) {
        if !self.try_ctx[to.min(self.try_ctx.len())..].iter().any(|c| c.finally.is_some()) {
            return;
        }
        let mut i = self.try_ctx.len();
        while i > to {
            i -= 1;
            let ctx = self.try_ctx[i].clone();
            for _ in 0..ctx.active {
                self.emit(Instr::TryEnd);
            }
            if let Some(f) = &ctx.finally {
                // its FINALLY runs outside every block that was open when it began
                let hold = self.try_ctx.split_off(i);
                self.gen_block(f);
                self.try_ctx.extend(hold);
            }
        }
    }

    /// Would leaving to try depth `to` run a FINALLY?
    fn unwinds(&self, to: usize) -> bool {
        self.try_ctx.get(to..).is_some_and(|c| c.iter().any(|x| x.finally.is_some()))
    }

    fn gen_block_stmt(&mut self, s: &Stmt, verb: &str, items: &[Item], body: &[Stmt], closer: &[Item]) {
        self.exec_lines.insert(s.span.line);
        match verb {
            "loop" => {
                let start = self.pc();
                self.loops.push(LoopCtx { cont: Vec::new(), exit: Vec::new(), cont_to: Some(start), kind: "loop", var: None, try_depth: self.try_ctx.len() });
                self.gen_block(body);
                self.emit(Instr::Jump(start));
                let ctx = self.loops.pop().unwrap();
                for e in ctx.exit {
                    self.patch_here(e);
                }
            }
            "for" => self.gen_for(s, items, body, closer),
            "begin transaction" => {
                self.emit(Instr::TxnBegin);
                self.gen_block(body);
                self.line = s.span.line;
                self.emit(Instr::TxnEnd);
            }
            // `transaction ... end transaction`: reaching the end commits; `return` / `exit` / `continue` commit on the way out (the block
            // is a FINALLY of the jump); an error undoes (the VM rolls back to where a handler began); a nested one joins the outer
            "transaction" => {
                self.line = s.span.line;
                self.emit(Instr::TxnJoin);
                let leave = Stmt {
                    kind: StmtKind::Generic { verb: "$txnleave".into(), items: Vec::new(), clauses: Vec::new() },
                    span: s.span,
                    blank_before: ast::Layout(false),
                };
                self.try_ctx.push(TryCtx { finally: Some(vec![leave]), active: 0 });
                self.txn_blocks.push(Vec::new());
                self.gen_block(body);
                let undone = self.txn_blocks.pop().unwrap_or_default();
                for j in undone {
                    self.patch_here(j);
                }
                self.try_ctx.pop();
                self.line = s.span.line;
                self.emit(Instr::TxnLeave);
                if !self.txn_blocks.is_empty() {
                    let j = self.emit(Instr::JumpIfAborted(0));
                    if let Some(outer) = self.txn_blocks.last_mut() {
                        outer.push(j);
                    }
                }
            }
            _ => self.not_avail(s.span, "classes and objects"),
        }
    }

    fn gen_for(&mut self, s: &Stmt, items: &[Item], body: &[Stmt], _closer: &[Item]) {
        let verb = "for";
        // the same table the checker reads: a header that lacks a part is refused here too, before any code is emitted
        if let Some(m) = basic_check::shapes::for_misfit(items).filter(|_| !shapes_off()) {
            self.err(s.span, m.code, m.message);
            return;
        }
        if matches!(items.first(), Some(Item::Kw(k)) if k == "each") {
            // a file, or a `where` / `by`: the loops over data (names stage 3)
            if let Some(parts) = ast::each_parts(items) {
                if parts.filter.is_some() || !parts.keys.is_empty() || self.file_ref(parts.src).is_some() {
                    self.gen_each_data(s, &parts, body);
                    return;
                }
            }
            let (g, _) = groups(&items[1..]);
            let var = g.first().and_then(|x| x.args.first().copied());
            let src = grp(&g, "in").and_then(|x| x.args.first().copied());
            let (Some(var), Some(src)) = (var, src) else { self.dropped(s, verb); return };
            // FOR EACH key, value IN collection
            if let Some(val) = g.first().and_then(|x| x.args.get(1).copied()) {
                let (Expr::Name(kn, _), Expr::Name(vn, _)) = (var, val) else { self.dropped(s, verb); return };
                let tmp = self.tmp_loc();
                self.expr(src);
                self.emit(Instr::ForEachPairInit(tmp));
                let top = self.pc();
                let kloc = self.loc(kn);
                let vloc = self.loc(vn);
                let nx = self.emit(Instr::ForEachPairNext { key: kloc, val: vloc, tmp, end: 0 });
                self.loops.push(LoopCtx { cont: Vec::new(), exit: Vec::new(), cont_to: Some(top), kind: "for", var: Some(kn.clone()), try_depth: self.try_ctx.len() });
                self.gen_block(body);
                self.emit(Instr::Jump(top));
                self.patch_here(nx);
                let ctx = self.loops.pop().unwrap();
                for e in ctx.exit {
                    self.patch_here(e);
                }
                return;
            }
            // (refused before anything is pushed: a loop variable that is not a plain name drops the loop)
            if !matches!(var, Expr::Name(..)) {
                self.dropped(s, verb);
                return;
            }
            let tmp = self.tmp_loc();
            self.expr(src);
            if let Some(d) = grp(&g, "delimiter").and_then(|x| x.args.first().copied()) {
                self.expr(d);
            } else {
                self.push_str("");
            }
            self.emit(Instr::ForEachInit(tmp));
            let fvar = if let Expr::Name(n, _) = var { Some(n.clone()) } else { None };
            // the variable IS the row (names row 1): over a written path (`order.lines`) a member the body assigns is written back to
            // `path[position]` at once, so the position is counted
            let counter = match (&fvar, src) {
                (Some(v), Expr::Dot(..)) if body_assigns_member(body, v) => {
                    let counter = format!("#each.{}", self.each_alias.len());
                    let cl = self.loc(&counter);
                    self.push_str("0");
                    self.emit(Instr::Store(cl));
                    Some((cl, counter))
                }
                _ => None,
            };
            let top = self.pc();
            let vloc = match var {
                Expr::Name(n, _) => self.loc(n),
                _ => {
                    self.dropped(s, verb);
                    return;
                }
            };
            let nx = self.emit(Instr::ForEachNext { var: vloc, tmp, end: 0 });
            let alias = counter.is_some();
            if let (Some((cl, counter)), Some(v)) = (counter, &fvar) {
                self.emit(Instr::Load(cl));
                self.push_str("1");
                self.emit(Instr::Bin(ast::BinOp::Add));
                self.emit(Instr::Store(cl));
                self.each_alias.push((v.clone(), src.clone(), counter));
            }
            self.loops.push(LoopCtx { cont: Vec::new(), exit: Vec::new(), cont_to: Some(top), kind: "for", var: fvar, try_depth: self.try_ctx.len() });
            self.gen_block(body);
            self.emit(Instr::Jump(top));
            self.patch_here(nx);
            if alias {
                self.each_alias.pop();
            }
            let ctx = self.loops.pop().unwrap();
            for e in ctx.exit {
                self.patch_here(e);
            }
            return;
        }
        let (g, _) = groups(items);
        let init = g.first().and_then(|x| x.args.first().copied());
        let Some(Expr::Binary(ast::BinOp::Eq, l, start, _)) = init else { self.dropped(s, verb); return };
        let Expr::Name(vn, _) = &**l else { self.dropped(s, verb); return };
        let vloc = self.loc(vn);
        let limit = grp(&g, "to").and_then(|x| x.args.first().copied());
        let step = grp(&g, "step").and_then(|x| x.args.first().copied());
        let Some(limit) = limit else { self.dropped(s, verb); return };
        let one = Expr::Num("1".into(), Default::default());
        let step = step.unwrap_or(&one);
        self.expr(start);
        self.emit(Instr::Store(vloc));
        let test = self.pc();
        self.emit(Instr::Load(vloc));
        self.expr(limit);
        self.expr(step);
        self.emit(Instr::ForTest);
        let jend = self.emit(Instr::JumpIfNot(0));
        let body_top = self.pc();
        self.loops.push(LoopCtx { cont: Vec::new(), exit: Vec::new(), cont_to: None, kind: "for", var: Some(vn.clone()), try_depth: self.try_ctx.len() });
        self.gen_block(body);
        let next = self.pc();
        // NEXT: v + step; continue only when still within the limit, else leave v as the body saw it
        self.emit(Instr::Load(vloc));
        self.expr(step);
        self.emit(Instr::Bin(ast::BinOp::Add));
        self.emit(Instr::Dup);
        self.expr(limit);
        self.expr(step);
        self.emit(Instr::ForTest);
        let jout = self.emit(Instr::JumpIfNot(0));
        self.emit(Instr::Store(vloc));
        self.emit(Instr::Jump(body_top));
        self.patch_here(jout);
        self.emit(Instr::Pop);
        self.patch_here(jend);
        let ctx = self.loops.pop().unwrap();
        for c in ctx.cont {
            self.patch(c, None, next);
        }
        for e in ctx.exit {
            self.patch_here(e);
        }
        let _ = test;
    }

    fn synth_exit(&self, line: u32) -> Stmt {
        Stmt {
            kind: StmtKind::Generic { verb: "exit".into(), items: vec![], clauses: vec![] },
            span: ast::Span { line, ..Default::default() },
            blank_before: Layout(false),
        }
    }

    // ---------------------------------------------------------------- clauses

    /// After a statement that left its outcome in the flag: run the clause bodies.
    fn gen_branch(&mut self, clauses: &[Clause]) {
        if clauses.is_empty() {
            self.emit(Instr::Branch { then: 0, else_: 0, locked: 0, error: 0 });
            let at = self.code.len() - 1;
            let t = self.pc();
            self.code[at] = Instr::Branch { then: t, else_: t, locked: t, error: t };
            return;
        }
        let at = self.emit(Instr::Branch { then: 0, else_: 0, locked: 0, error: 0 });
        let mut pcs = [u32::MAX; 4];
        let mut ends = Vec::new();
        for (i, kind) in [ClauseKind::Then, ClauseKind::Else, ClauseKind::Locked, ClauseKind::OnError].iter().enumerate() {
            if let Some(c) = clauses.iter().find(|c| c.kind == *kind) {
                pcs[i] = self.pc();
                self.gen_block(&c.body);
                ends.push(self.emit(Instr::Jump(0)));
            }
        }
        let end = self.pc();
        for p in pcs.iter_mut() {
            if *p == u32::MAX {
                *p = end;
            }
        }
        self.code[at] = Instr::Branch { then: pcs[0], else_: pcs[1], locked: pcs[2], error: pcs[3] };
        for e in ends {
            self.patch(e, None, end);
        }
    }

    fn clause_flags(clauses: &[Clause]) -> Clauses {
        Clauses { locked: clauses.iter().any(|c| c.kind == ClauseKind::Locked), error: clauses.iter().any(|c| c.kind == ClauseKind::OnError) }
    }

    // ---------------------------------------------------------------- generic statements

    /// A plain name the program holds only lists in: a one-argument `[n]` after it is a position.
    fn is_list_var(&self, e: &Expr) -> bool {
        matches!(e, Expr::Name(n, _) if self.list_vars.contains(n))
    }

    fn is_lvalue(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n, _) => !self.equates.contains_key(n),
            Expr::Call(n, _, _) => self.mats.contains_key(n),
            _ => false,
        }
    }

    fn arg_values(&mut self, args: &[&Expr]) -> u64 {
        let mut mask = 0u64;
        for (i, a) in args.iter().enumerate() {
            if self.is_lvalue(a) && i < 64 {
                match a {
                    Expr::Name(n, _) => {
                        let l = self.loc(n);
                        self.emit(Instr::LoadRaw(l));
                    }
                    other => self.expr(other),
                }
                mask |= 1 << i;
            } else {
                self.expr(a);
            }
        }
        mask
    }

    /// The arguments of a call of a routine of this file, laid against its parameters (DF-49): the out mask holds only the `byref`
    /// positions, so a by-value position hands nothing back.  `raw_all`: every variable is loaded raw (a `call` statement keeps its old
    /// way); otherwise only a `byref` position is, and a by-value one is read like any expression.
    fn arg_values_by(&mut self, args: &[&Expr], params: &[ast::Param], raw_all: bool) -> u64 {
        let mut mask = 0u64;
        for (i, a) in args.iter().enumerate() {
            let byref = params.get(i).is_some_and(|p| p.by.as_deref() == Some("byref"));
            if self.is_lvalue(a) && i < 64 && (byref || raw_all) {
                match a {
                    Expr::Name(n, _) => {
                        let l = self.loc(n);
                        self.emit(Instr::LoadRaw(l));
                    }
                    other => self.expr(other),
                }
                if byref {
                    mask |= 1 << i;
                }
            } else {
                self.expr(a);
            }
        }
        mask
    }

    fn store_outs(&mut self, args: &[&Expr], mask: u64) {
        for i in (0..args.len()).rev() {
            if mask & (1 << i) != 0 {
                self.store_top(args[i]);
            }
        }
    }

    /// After a function call that handed values back: park the result, store each hand-back, bring the result back.
    fn park_and_store(&mut self, refs: &[&Expr], mask: u64) {
        if mask != 0 {
            let t = self.tmp_loc();
            self.emit(Instr::Store(t));
            self.store_outs(refs, mask);
            self.emit(Instr::Load(t));
        }
    }

    /// `store_outs` for a callee that is not known when this is compiled (a program, a module's routine, `call @name`): the mask names
    /// every variable passed, and a by-value position hands back a KEEP marker that is dropped instead of stored (DF-53).
    fn store_outs_keep(&mut self, args: &[&Expr], mask: u64) {
        for i in (0..args.len()).rev() {
            if mask & (1 << i) != 0 {
                let at = self.emit(Instr::JumpIfKeep(0));
                self.store_top(args[i]);
                self.patch_here(at);
            }
        }
    }

    fn gen_generic(&mut self, s: &Stmt, verb: &str, items: &[Item], clauses: &[Clause]) {
        let v = ast::tables::verb(verb);
        let cat = v.map(|v| v.category).unwrap_or("");
        if !matches!(verb, "equate" | "dim" | "file" | "deffun" | "precision" | "casing" | "private" | "public" | "restricted" | "end" | "heading" | "footing" | "page" | "printer" | "hush" | "como" | "setpu" | "getpu") {
            self.exec_lines.insert(s.span.line);
        }
        // DF-27 (R7, FD27-10): the same shapes the checker reads, asked once per statement, before anything is emitted
        let in_cond = std::mem::take(&mut self.in_cond_stmt);
        if let Some(m) = basic_check::shapes::misfit_items(verb, items, in_cond).filter(|_| !shapes_off()) {
            self.err(s.span, m.code, m.message);
            return;
        }
        let (g, colon) = groups(items);
        let cl = Self::clause_flags(clauses);
        let unsupported: &[&str] = match verb {
            "open" | "openpath" | "opentemp" => &["readonly", "non.transactional", "sync"],
            "select" | "sselect" => &["right.aligned", "descending"],
            "write" | "writeu" => &["creating.seqkey"],
            "execute" => &["passlist", "rtnlist", "stacklist", "trapping", "aborts"],
            _ => &[],
        };
        if let Some(k) = g.iter().find(|x| unsupported.contains(&x.kw.as_str())) {
            let what = format!("{} {}", verb.to_uppercase(), k.kw.to_uppercase());
            self.not_avail(s.span, &what);
            return;
        }
        if verb == "readnext" && g.first().map(|x| x.args.len() > 1).unwrap_or(false) {
            self.not_avail(s.span, "READNEXT with the value and subvalue positions");
            return;
        }
        if verb == "matbuild" && grp(&g, "from").map(|x| x.args.len() > 1).unwrap_or(false) {
            self.not_avail(s.span, "MATBUILD with start and end");
            return;
        }
        fn first<'e>(g: &[Grp<'e>]) -> Option<&'e Expr> {
            g.first().and_then(|x| x.args.first().copied())
        }
        match verb {
            "print" | "crt" | "display" => {
                let chan = if verb == "print" { Chan::Print } else { Chan::Crt };
                let mut k = 0;
                let mut i = 0;
                while i < items.len() {
                    match &items[i] {
                        Item::Kw(w) if w == "on" => {
                            if let Some(Item::Expr(u)) = items.get(i + 1) {
                                self.expr(u);
                                self.emit(Instr::Unit);
                                i += 1;
                            }
                        }
                        Item::Expr(e) => {
                            self.expr(e);
                            self.emit(Instr::Emit(chan));
                            k += 1;
                        }
                        Item::Comma => {
                            self.emit(Instr::EmitTab(chan));
                        }
                        _ => {}
                    }
                    i += 1;
                }
                let _ = k;
                if !colon {
                    self.emit(Instr::EmitNl(chan));
                }
            }
            "hush" => {
                let v = if grp(&g, "on").is_some() {
                    self.push_str("1");
                    true
                } else if grp(&g, "off").is_some() {
                    self.push_str("0");
                    true
                } else if let Some(e) = first(&g) {
                    self.expr(e);
                    true
                } else {
                    false
                };
                if v {
                    self.emit(Instr::Hush);
                } else {
                    self.dropped(s, verb);
                }
            }
            "heading" | "footing" => {
                let (mut unit, mut text, mut after_on) = (None, None, false);
                for it in items {
                    match it {
                        Item::Kw(k) if k == "on" => after_on = true,
                        Item::Expr(e) if after_on && unit.is_none() => unit = Some(e),
                        Item::Expr(e) if text.is_none() => text = Some(e),
                        Item::Expr(e) if unit.is_none() => unit = Some(e),
                        _ => {}
                    }
                }
                if let Some(t) = text {
                    self.expr(t);
                    if let Some(u) = unit {
                        self.expr(u);
                    }
                    self.emit(Instr::Heading { footing: verb == "footing", has_unit: unit.is_some() });
                } else {
                    self.dropped(s, verb);
                }
            }
            "page" => {
                let (mut unit, mut n, mut after_on) = (None, None, false);
                for it in items {
                    match it {
                        Item::Kw(k) if k == "on" => after_on = true,
                        Item::Expr(e) if after_on && unit.is_none() => unit = Some(e),
                        Item::Expr(e) if n.is_none() => n = Some(e),
                        _ => {}
                    }
                }
                if let Some(u) = unit {
                    self.expr(u);
                }
                if let Some(x) = n {
                    self.expr(x);
                }
                self.emit(Instr::Page { has_unit: unit.is_some(), has_n: n.is_some() });
            }
            "printer" | "como" | "setpu" | "getpu" | "printer.setting" | "casing" | "setnls" | "set.timezone" | "mark.mapping" | "csv.mode" | "set.trigger" => {
                self.not_avail(s.span, &format!("the {} statement", verb.to_uppercase()));
            }
            "file" | "public" | "restricted" | "private" | "null" | "shared" => {}
            "equate" => {
                let mut i = 0;
                while i < items.len() {
                    if let (Some(Item::Expr(Expr::Name(n, _))), Some(Item::Kw(k)), Some(Item::Expr(v))) = (items.get(i), items.get(i + 1), items.get(i + 2)) {
                        if k == "to" {
                            self.equates.insert(n.clone(), v.clone());
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                }
            }
            "deffun" => {}
            "precision" => {
                if grp(&g, "inherit").is_some() {
                    self.not_avail(s.span, "PRECISION INHERIT");
                } else if let Some(e) = first(&g) {
                    self.expr(e);
                    self.emit(Instr::Precision);
                } else {
                    self.dropped(s, verb);
                }
            }
            "stop" | "abort" => {
                match first(&g) {
                    Some(e) => {
                        self.expr(e);
                        self.emit(if verb == "stop" { Instr::Stop(true) } else { Instr::Abort(true) });
                    }
                    None => {
                        self.emit(if verb == "stop" { Instr::Stop(false) } else { Instr::Abort(false) });
                    }
                };
            }
            "end" => {
                self.emit(Instr::End);
            }
            "quit" => {
                self.emit(Instr::Stop(false));
            }
            "sleep" => {
                if let Some(e) = first(&g) {
                    self.expr(e);
                } else {
                    self.push_str("0");
                }
                self.emit(Instr::Sleep);
            }
            "void" => {
                if let Some(e) = first(&g) {
                    self.expr(e);
                    self.emit(Instr::Pop);
                } else {
                    self.dropped(s, verb);
                }
            }
            "set.status" => {
                if let Some(e) = first(&g) {
                    self.expr(e);
                    self.emit(Instr::SetStatus);
                } else {
                    self.dropped(s, verb);
                }
            }
            "if" => {
                let cond = first(&g);
                let Some(cond) = cond else { self.dropped(s, verb); return };
                self.expr(cond);
                let then = clauses.iter().find(|c| c.kind == ClauseKind::Then);
                let els = clauses.iter().find(|c| c.kind == ClauseKind::Else);
                let j1 = self.emit(Instr::JumpIfNot(0));
                if let Some(t) = then {
                    self.gen_block(&t.body);
                }
                if let Some(e) = els {
                    let j2 = self.emit(Instr::Jump(0));
                    self.patch_here(j1);
                    self.gen_block(&e.body);
                    self.patch_here(j2);
                } else {
                    self.patch_here(j1);
                }
            }
            "while" | "until" => {
                let until = verb == "until";
                // DF-27 (FD27-17): outside every loop the exit jump would never be patched (the program restarted): an error
                if self.loops.is_empty() {
                    self.err(s.span, "B0146", format!("{} is only allowed inside a loop", verb.to_ascii_uppercase()));
                    return;
                }
                if let Some(Item::Stmt(st)) = items.first() {
                    if let StmtKind::Generic { verb: iv, items: ii, clauses: ic } = &st.kind {
                        // the statement is the condition: its THEN continues, its ELSE leaves the loop
                        let mut cs: Vec<Clause> = ic.iter().filter(|c| c.kind != ClauseKind::Then && c.kind != ClauseKind::Else).cloned().collect();
                        let exit = Clause { kind: if until { ClauseKind::Then } else { ClauseKind::Else }, body: vec![self.synth_exit(s.span.line)], inline: Layout(true), closer: Layout(0) };
                        cs.push(exit);
                        self.in_cond_stmt = true;
                        self.gen_generic(st, iv, ii, &cs);
                        self.in_cond_stmt = false;
                    } else {
                        self.dropped(s, verb);
                    }
                    return;
                }
                if first(&g).is_none() {
                    self.dropped(s, verb);
                    return;
                }
                if let Some(c) = first(&g) {
                    self.expr(c);
                    let depth = self.loops.last().map(|l| l.try_depth);
                    if let Some(d) = depth.filter(|d| self.unwinds(*d)) {
                        // leaving the loop passes out of TRY ... FINALLY blocks: run them first
                        let skip = self.emit(if until { Instr::JumpIfNot(0) } else { Instr::JumpIf(0) });
                        self.unwind_tries(d);
                        let j = self.emit(Instr::Jump(0));
                        if let Some(l) = self.loops.last_mut() {
                            l.exit.push(j);
                        }
                        self.patch_here(skip);
                        return;
                    }
                    let j = self.emit(if until { Instr::JumpIf(0) } else { Instr::JumpIfNot(0) });
                    if let Some(l) = self.loops.last_mut() {
                        l.exit.push(j);
                    }
                }
            }
            "continue" | "exit" => {
                // EXIT FOR / EXIT LOOP / CONTINUE FOR / CONTINUE LOOP [variable] name the loop; plain EXIT / CONTINUE take the innermost
                let named: Option<&'static str> = if grp(&g, "for").is_some() {
                    Some("for")
                } else if grp(&g, "loop").is_some() {
                    Some("loop")
                } else {
                    None
                };
                let var: Option<String> = named.and_then(|k| grp(&g, k)).and_then(|x| x.args.first().copied()).and_then(|e| if let Expr::Name(n, _) = e { Some(n.clone()) } else { None });
                let idx = match named {
                    None => self.loops.len().checked_sub(1),
                    Some(k) => self.loops.iter().rposition(|l| l.kind == k && (var.is_none() || l.var == var)),
                };
                if let Some(d) = idx.map(|i| self.loops[i].try_depth) {
                    if self.unwinds(d) {
                        self.unwind_tries(d);
                    }
                }
                let j = self.emit(Instr::Jump(0));
                if idx.is_none() {
                    // a named form whose loop is not open is the checker's B0172; the plain form is B0146
                    self.err(s.span, if named.is_some() { "B0172" } else { "B0146" }, format!("{} is outside a LOOP or FOR", verb.to_uppercase()));
                }
                if let Some(i) = idx {
                    let l = &mut self.loops[i];
                    if verb == "exit" {
                        l.exit.push(j);
                    } else if let Some(t) = l.cont_to {
                        self.code[j] = Instr::Jump(t);
                    } else {
                        l.cont.push(j);
                    }
                }
            }
            "add" => {
                let g0 = g.first().map(|x| x.args.clone()).unwrap_or_default();
                let (Some(t), Some(v)) = (g0.first().copied(), g0.get(1).copied()) else { self.dropped(s, verb); return };
                if !matches!(t, Expr::Name(..) | Expr::Dot(..) | Expr::Substr(..)) {
                    self.err(s.span, "B0173", "ADD takes a variable holding a list and a value: ADD list, value");
                    return;
                }
                self.expr(t);
                self.expr(v);
                self.push_str(&lit_mode(v).to_string());
                let name = self.konst("$coll.add");
                self.emit(Instr::Func(name, 3));
                self.store_top(t);
            }
            "goto" | "gosub" => {
                let Some(e) = first(&g) else { self.dropped(s, verb); return };
                match e {
                    Expr::Name(n, _) | Expr::Num(n, _) => {
                        let at = self.emit(if verb == "goto" { Instr::Jump(0) } else { Instr::Gosub(0) });
                        self.label_fix(at, None, n);
                    }
                    Expr::Call(n, args, _) if verb == "gosub" => {
                        if !self.call_local_sub(n, args) {
                            self.err(s.span, "B0113", format!("local subroutine {} not found", n.to_uppercase()));
                        }
                    }
                    _ => self.err(s.span, "B0149", "a label was expected"),
                }
            }
            "return" => {
                if let Some(t) = grp(&g, "to") {
                    if let Some(Expr::Name(n, _) | Expr::Num(n, _)) = t.args.first().copied() {
                        let at = self.emit(Instr::ReturnTo(0));
                        self.label_fix(at, None, n);
                    }
                } else if let Some(e) = first(&g) {
                    self.expr(e);
                    // `function f(...) as number`: the value returned is a number (0.20 is 0.2; text that is not one stops the run)
                    if self.cur_ret.as_deref().is_some_and(|t| t == "number" || t == "integer") {
                        self.push_str("0");
                        self.emit(Instr::Bin(ast::BinOp::Add));
                    }
                    if self.unwinds(0) {
                        // the value is kept while the FINALLY blocks it passes out of run
                        let t = self.tmp_loc();
                        self.emit(Instr::Store(t));
                        self.unwind_tries(0);
                        self.emit(Instr::Load(t));
                    }
                    self.emit(Instr::ReturnVal);
                } else {
                    if self.unwinds(0) {
                        self.unwind_tries(0);
                    }
                    self.emit(Instr::Return);
                }
            }
            "on" => {
                let Some(sel) = first(&g) else { self.dropped(s, verb); return };
                self.expr(sel);
                let gosub = grp(&g, "gosub").is_some();
                let lab = grp(&g, if gosub { "gosub" } else { "goto" });
                let mut names: Vec<String> = Vec::new();
                if let Some(l) = lab {
                    for a in &l.args {
                        if let Expr::Name(n, _) | Expr::Num(n, _) = a {
                            names.push(n.clone());
                        }
                    }
                }
                let els = clauses.iter().find(|c| c.kind == ClauseKind::Else);
                let at = self.emit(Instr::OnJump { targets: vec![0; names.len()], gosub, else_: None });
                for (i, n) in names.iter().enumerate() {
                    self.label_fix(at, Some(i), n);
                }
                if let Some(e) = els {
                    let after = self.pc() + 1;
                    let skip = self.emit(Instr::Jump(0));
                    let epc = self.pc();
                    if let Instr::OnJump { else_, .. } = &mut self.code[at] {
                        *else_ = Some(epc);
                    }
                    let _ = after;
                    self.gen_block(&e.body);
                    self.patch_here(skip);
                }
            }
            "call" => {
                // CALL of a LOCAL SUBROUTINE of this file is the one way to call it
                match first(&g) {
                    Some(Expr::Name(n, _)) if self.routine_ix.get(n).is_some_and(|&r| !self.routine_decl[r as usize].2) => {
                        self.call_local_sub(n, &[]);
                        return;
                    }
                    Some(Expr::Call(n, args, _)) if !n.starts_with('@') && self.routine_ix.get(n).is_some_and(|&r| !self.routine_decl[r as usize].2) => {
                        self.call_local_sub(n, args);
                        return;
                    }
                    // `call f(p)` of a function (DF-49 C3): it runs, hands back its `byref` parameters, and the result is dropped
                    Some(Expr::Call(n, args, sp)) if !n.starts_with('@') && self.routine_ix.contains_key(n) => {
                        self.call_expr(n, args, *sp);
                        self.emit(Instr::Pop);
                        return;
                    }
                    _ => {}
                }
                if let Some(Expr::Name(n, _)) = first(&g) {
                    let name = self.konst(n);
                    self.emit(Instr::CallSub { name, argc: 0, dynamic: false, out_mask: 0 });
                    return;
                }
                let Some(Expr::Call(n, args, _)) = first(&g) else { self.dropped(s, verb); return };
                let refs: Vec<&Expr> = args.iter().collect();
                if let Some(var) = n.strip_prefix('@') {
                    let l = self.loc(var);
                    self.emit(Instr::Load(l));
                    let mask = self.arg_values(&refs);
                    self.emit(Instr::CallSub { name: 0, argc: args.len() as u8, dynamic: true, out_mask: mask });
                    self.store_outs_keep(&refs, mask);
                } else {
                    // named arguments and defaults, when the called program is known
                    let plan = match self.ext_sig(n) {
                        Some(sig) => self.plan_args(n, &sig, args),
                        None => None,
                    };
                    if let Some((flat, omit)) = plan {
                        let refs2: Vec<&Expr> = flat.iter().collect();
                        let mask = self.arg_values(&refs2);
                        let name = self.konst(n);
                        if omit != 0 {
                            self.emit(Instr::OmitMask(omit));
                        }
                        self.emit(Instr::CallSub { name, argc: flat.len() as u8, dynamic: false, out_mask: mask });
                        self.store_outs_keep(&refs2, mask);
                        return;
                    }
                    let mask = self.arg_values(&refs);
                    let name = self.konst(n);
                    self.emit(Instr::CallSub { name, argc: args.len() as u8, dynamic: false, out_mask: mask });
                    self.store_outs_keep(&refs, mask);
                }
            }
            "throw" => {
                let Some(e) = first(&g) else { self.dropped(s, verb); return };
                self.expr(e);
                let mut n = 1;
                if let Some(d) = g.first().and_then(|x| x.args.get(1).copied()) {
                    self.expr(d);
                    n = 2;
                }
                self.emit(Instr::Throw(n));
            }
            "assert" => {
                let Some(e) = first(&g) else { self.dropped(s, verb); return };
                self.expr(e);
                let has_msg = g.first().map(|x| x.args.len() > 1).unwrap_or(false);
                if has_msg {
                    self.expr(g[0].args[1]);
                }
                let text = self.konst(&ast::format_expr(e));
                self.emit(Instr::Assert { text, has_msg });
            }
            "dim" | "redim" => {
                for it in items {
                    if let Item::Expr(Expr::Call(n, dims, _)) = it {
                        let m = self.mat_slot(n);
                        for d in dims {
                            self.expr(d);
                        }
                        self.emit(Instr::MatDim(m, dims.len() as u8));
                    }
                }
            }
            "mat" => {
                for it in items {
                    if let Item::Expr(Expr::Binary(ast::BinOp::Eq, l, r, _)) = it {
                        if let Expr::Name(n, _) = &**l {
                            let m = self.mat_slot(n);
                            if let Expr::Mat(src, _) = &**r {
                                let sm = self.mat_slot(src);
                                self.emit(Instr::MatCopy(m, sm));
                            } else {
                                self.expr(r);
                                self.emit(Instr::MatFill(m));
                            }
                        }
                    }
                }
            }
            "matparse" => {
                let (Some(Expr::Name(m, _)), Some(src)) = (first(&g), grp(&g, "from").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                let ms = self.mat_slot(m);
                self.expr(src);
                if let Some(d) = grp(&g, "from").and_then(|x| x.args.get(1).copied()) {
                    // convert(delim, FM, s): the delimiter becomes the field mark the matrix is split on
                    let conv = self.konst("convert");
                    let tmp = self.tmp_loc();
                    self.emit(Instr::Store(tmp));
                    self.expr(d);
                    self.push_str("\u{1d}");
                    self.emit(Instr::Load(tmp));
                    self.emit(Instr::Func(conv, 3));
                }
                self.emit(Instr::MatParse(ms));
            }
            "matbuild" => {
                let (Some(t), Some(Expr::Name(m, _))) = (first(&g), grp(&g, "from").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                let ms = self.mat_slot(m);
                self.emit(Instr::MatBuild(ms));
                self.store_top(t);
            }
            "ins" => {
                let (Some(x), Some(Expr::Field(base, args, _))) = (first(&g), grp(&g, "before").and_then(|b| b.args.first().copied())) else { self.dropped(s, verb); return };
                self.expr(x);
                self.raw_expr(base);
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::InsField(args.len() as u8));
                self.store_top(base);
            }
            "del" => {
                let Some(Expr::Field(base, args, _)) = first(&g) else { self.dropped(s, verb); return };
                self.raw_expr(base);
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::DelField(args.len() as u8));
                self.store_top(base);
            }
            "convert" => {
                let (Some(from), Some(to), Some(s)) = (first(&g), grp(&g, "to").and_then(|x| x.args.first().copied()), grp(&g, "in").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                self.expr(from);
                self.expr(to);
                self.expr(s);
                self.emit(Instr::Convert);
                self.store_top(s);
            }
            "swap" => {
                let (Some(from), Some(to), Some(s)) = (first(&g), grp(&g, "with").and_then(|x| x.args.first().copied()), grp(&g, "in").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                self.expr(from);
                self.expr(to);
                self.expr(s);
                self.emit(Instr::Swap);
                self.store_top(s);
            }
            "remove" => {
                // `remove order.lines[2]`: the row (or list element) taken out
                if let (Some(Expr::Substr(base, args, _)), None) = (first(&g), grp(&g, "from")) {
                    if args.len() == 1 {
                        self.expr(base);
                        self.expr(&args[0]);
                        let f = self.konst("$idx.remove");
                        self.emit(Instr::Func(f, 2));
                        self.store_top(base);
                        return;
                    }
                }
                let (Some(x), Some(list)) = (first(&g), grp(&g, "from").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                let Expr::Name(sn, _) = list else { self.dropped(s, verb); return };
                let ptr = self.var_slot(&format!("#rm_{}", sn));
                self.expr(list);
                self.emit(Instr::LoadRaw(Loc::Global(ptr)));
                self.emit(Instr::RemoveNext);
                self.emit(Instr::Store(Loc::Global(ptr)));
                if let Some(f) = grp(&g, "setting").and_then(|x| x.args.first().copied()) {
                    self.store_top(f);
                } else {
                    self.emit(Instr::Pop);
                }
                self.store_top(x);
            }
            "locate" => {
                let (Some(item), Some(arr)) = (first(&g), grp(&g, "in").and_then(|x| x.args.first().copied())) else { self.dropped(s, verb); return };
                self.expr(item);
                let (base, args): (&Expr, Vec<&Expr>) = match arr {
                    Expr::Field(b, a, _) => (b, a.iter().take(2).collect()),
                    other => (other, vec![]),
                };
                self.expr(base);
                for a in &args {
                    self.expr(a);
                }
                match grp(&g, "by").and_then(|x| x.args.first().copied()) {
                    Some(o) => self.expr(o),
                    None => self.push_str(""),
                }
                self.emit(Instr::Locate { nargs: args.len() as u8 });
                match grp(&g, "setting").and_then(|x| x.args.first().copied()) {
                    Some(t) => self.store_top(t),
                    None => {
                        self.emit(Instr::Pop);
                    }
                }
                self.gen_branch(clauses);
            }
            "commit" => {
                self.emit(Instr::Commit);
            }
            "rollback" => {
                if self.txn_blocks.is_empty() {
                    self.emit(Instr::Rollback);
                } else {
                    // inside `transaction`: undo the whole transaction and leave the block (and every block it is joined to)
                    self.emit(Instr::TxnUndo);
                    let j = self.emit(Instr::Jump(0));
                    if let Some(b) = self.txn_blocks.last_mut() {
                        b.push(j);
                    }
                }
            }
            "$txnleave" => {
                self.emit(Instr::TxnLeave);
            }
            "transaction" => {
                let k = g.iter().map(|x| x.kw.as_str()).find(|k| matches!(*k, "start" | "commit" | "abort")).unwrap_or("");
                self.emit(match k {
                    "start" => Instr::TxnBegin,
                    "commit" => Instr::Commit,
                    _ => Instr::Rollback,
                });
            }
            "execute" => {
                // (`execute query ...` / `execute command ...` are refused above, by the shapes guard: B0159 / B0160)
                let cmd = g.iter().find(|x| x.kw.is_empty()).and_then(|x| x.args.first().copied());
                let Some(cmd) = cmd else { self.dropped(s, verb); return };
                // an interpolated sentence: each `{...}` is a name, looked up and checked when this runs (names stage 5)
                match cmd {
                    Expr::Interp(parts, _, _) => {
                        let roles = basic_syntax::sentence::holes(parts);
                        let mut hole = 0;
                        let mut first = true;
                        for p in parts {
                            match p {
                                InterpPart::Text(t) => self.push_str(t),
                                InterpPart::Expr(e) => {
                                    self.expr(e);
                                    let role = match roles.get(hole) {
                                        Some(basic_syntax::sentence::Hole::File) => "file",
                                        Some(basic_syntax::sentence::Hole::Name) => "name",
                                        _ => "value",
                                    };
                                    hole += 1;
                                    self.push_str(role);
                                    let f = self.konst("$sentence.name");
                                    self.emit(Instr::Func(f, 2));
                                }
                            }
                            if !first {
                                self.emit(Instr::Bin(ast::BinOp::Cat));
                            }
                            first = false;
                        }
                        if first {
                            self.push_str("");
                        }
                    }
                    other => self.expr(other),
                }
                let usings: Vec<&Expr> = grp(&g, "using").or_else(|| grp(&g, "with")).map(|x| x.args.clone()).unwrap_or_default();
                // `using limit = lim` hands the value to the sentence's `:limit`; a bare value is positional
                let mut named = 0u32;
                for (i, u) in usings.iter().enumerate() {
                    if let Expr::Binary(ast::BinOp::Eq, l, r, _) = u {
                        if let Expr::Name(n, _) = &**l {
                            if i < 32 {
                                self.push_str(n);
                                self.expr(r);
                                named |= 1 << i;
                                continue;
                            }
                        }
                    }
                    self.expr(u);
                }
                let cap = grp(&g, "capturing").and_then(|x| x.args.first().copied());
                let ret = grp(&g, "returning").and_then(|x| x.args.first().copied());
                self.emit(Instr::Execute { nusing: usings.len() as u8, named, capturing: cap.is_some(), returning: ret.is_some(), silent: grp(&g, "silent").is_some() });
                if let Some(r) = ret {
                    self.store_top(r);
                }
                if let Some(c) = cap {
                    self.store_top(c);
                }
                if !clauses.is_empty() {
                    self.gen_branch(clauses);
                }
            }
            "chain" | "phantom" => self.not_avail(s.span, &verb.to_uppercase()),
            "clearcommon" => {
                self.emit(Instr::ClearCommon);
            }
            _ => {
                if self.gen_file_stmt(s, verb, &g, clauses, cl) {
                    return;
                }
                if cat == "os" || cat == "sockets" || verb == "os.execute" || verb == "sendmail" {
                    self.not_avail(s.span, "operating-system, socket and mail features (they run in a helper process)");
                } else {
                    self.not_avail(s.span, &format!("the {} statement", verb.to_uppercase()));
                }
            }
        }
    }

    fn gen_file_stmt(&mut self, s: &Stmt, verb: &str, g: &[Grp], clauses: &[Clause], cl: Clauses) -> bool {
        let first = g.first().and_then(|x| x.args.first().copied());
        match verb {
            "openseq" => {
                let args = g.first().map(|x| x.args.clone()).unwrap_or_default();
                let f = grp(g, "to").and_then(|x| x.args.first().copied());
                let (Some(f), true) = (f, !args.is_empty()) else { return self.dropped(s, verb) };
                if args.len() > 1 {
                    let c = self.konst("OPENSEQ of a record of a directory file (name the path in one string)");
                    self.emit(Instr::NotAvail(c));
                    return true;
                }
                let mut mode = 0u8;
                for x in g {
                    mode |= match x.kw.as_str() {
                        "append" => 1,
                        "overwrite" => 2,
                        "readonly" => 4,
                        "creating" => 8,
                        _ => 0,
                    };
                }
                self.expr(args[0]);
                self.emit(Instr::Os(OsOp::OpenSeq { mode }, cl));
                self.store_top(f);
                self.gen_branch(clauses);
            }
            "readseq" => {
                let Some(target) = first else { return self.dropped(s, verb) };
                let Some(from) = grp(g, "from").and_then(|x| x.args.first().copied()) else { return self.dropped(s, verb) };
                self.expr(from);
                self.emit(Instr::Os(OsOp::ReadSeq, cl));
                self.store_top(target);
                self.gen_branch(clauses);
            }
            "writeseq" | "writeseqf" => {
                let Some(v) = first else { return self.dropped(s, verb) };
                let Some(to) = grp(g, "to").and_then(|x| x.args.first().copied()) else { return self.dropped(s, verb) };
                self.expr(v);
                self.expr(to);
                self.emit(Instr::Os(OsOp::WriteSeq { flush: verb == "writeseqf" }, cl));
                self.gen_branch(clauses);
            }
            "writeblk" => {
                let Some(v) = first else { return self.dropped(s, verb) };
                let Some(to) = grp(g, "to").and_then(|x| x.args.first().copied()) else { return self.dropped(s, verb) };
                self.expr(v);
                self.expr(to);
                self.emit(Instr::Os(OsOp::WriteBlk, cl));
                self.gen_branch(clauses);
            }
            "weofseq" | "closeseq" => {
                let Some(f) = first else { return self.dropped(s, verb) };
                self.expr(f);
                self.emit(Instr::Os(if verb == "weofseq" { OsOp::WeofSeq } else { OsOp::CloseSeq }, cl));
            }
            "osread" => {
                let Some(target) = first else { return self.dropped(s, verb) };
                let Some(from) = grp(g, "from").and_then(|x| x.args.first().copied()) else { return self.dropped(s, verb) };
                self.expr(from);
                self.emit(Instr::Os(OsOp::OsRead, cl));
                self.store_top(target);
                self.gen_branch(clauses);
            }
            "oswrite" => {
                let Some(v) = first else { return self.dropped(s, verb) };
                let Some(to) = grp(g, "to").and_then(|x| x.args.first().copied()) else { return self.dropped(s, verb) };
                self.expr(v);
                self.expr(to);
                self.emit(Instr::Os(OsOp::OsWrite, cl));
                self.gen_branch(clauses);
            }
            "osdelete" | "deleteseq" => {
                let Some(p) = first else { return self.dropped(s, verb) };
                self.expr(p);
                self.emit(Instr::Os(OsOp::OsDelete, cl));
                self.gen_branch(clauses);
            }
            "open" => {
                let name = g.first().map(|x| x.args.clone()).unwrap_or_default();
                let f = grp(g, "to").and_then(|x| x.args.first().copied());
                let (Some(f), true) = (f, !name.is_empty()) else { return self.dropped(s, verb) };
                if name.len() > 1 {
                    let c = self.konst("opening a dictionary");
                    self.emit(Instr::NotAvail(c));
                    return true;
                }
                self.expr(name[0]);
                self.emit(Instr::File(FileOp::Open, cl));
                self.store_top(f);
                self.gen_branch(clauses);
            }
            "close" => {
                for a in g.first().map(|x| x.args.clone()).unwrap_or_default() {
                    self.file_operand(a);
                    self.emit(Instr::File(FileOp::Close, cl));
                }
            }
            "read" | "readl" | "readu" | "readv" | "readvl" | "readvu" | "matread" | "matreadl" | "matreadu" => {
                let field = verb.starts_with("readv");
                let lock = if verb.ends_with('l') { 1 } else if verb.ends_with('u') { 2 } else { 0 };
                let Some(target) = first else { return self.dropped(s, verb) };
                let Some(from) = grp(g, "from") else { return self.dropped(s, verb) };
                // refused BEFORE any operand is pushed (DF-27: this guard used to give up with the file's operand already on the stack)
                if from.args.len() < 2 {
                    return self.dropped(s, verb);
                }
                for (k, a) in from.args.iter().enumerate() {
                    if k == 0 {
                        self.file_operand(a);
                    } else {
                        self.expr(a);
                    }
                }
                self.emit(Instr::File(FileOp::Read { lock, field }, cl));
                if verb.starts_with("mat") {
                    if let Expr::Name(m, _) = target {
                        let ms = self.mat_slot(m);
                        self.emit(Instr::MatParse(ms));
                    }
                } else {
                    self.store_top(target);
                }
                self.gen_branch(clauses);
            }
            "write" | "writeu" | "writev" | "writevu" | "matwrite" | "matwriteu" => {
                let field = verb.starts_with("writev");
                let keep = verb.ends_with('u');
                let Some(v) = first else { return self.dropped(s, verb) };
                // `write order` and `write order to 'ID'`: a record value (names stage 2); `write x to f, id` is the old form
                if verb == "write" && grp(g, "on").is_none() && grp(g, "to").map(|t| t.args.len()).unwrap_or(0) <= 1 {
                    let to = grp(g, "to").and_then(|t| t.args.first().copied());
                    self.expr(v);
                    if let Some(id) = to {
                        self.expr(id);
                    }
                    self.emit(Instr::File(FileOp::PutRec { to: to.is_some() }, cl));
                    if self.is_lvalue(v) {
                        self.store_top(v);
                    } else {
                        self.emit(Instr::Pop);
                    }
                    return true;
                }
                let Some(to) = grp(g, "to").or_else(|| grp(g, "on")) else { return self.dropped(s, verb) };
                if verb.starts_with("mat") {
                    if let Expr::Name(m, _) = v {
                        let ms = self.mat_slot(m);
                        self.emit(Instr::MatBuild(ms));
                    }
                } else {
                    self.expr(v);
                }
                // the record id (and the field number) come BEFORE the file operand: the file's lookup is the last step before the
                // statement, with the id on the stack (DF-8, clarification 12).  The stack: value, [field], id, file.
                if to.args.len() >= 2 {
                    if field {
                        if let Some(fld) = to.args.get(2) {
                            self.expr(fld);
                        }
                    }
                    self.expr(to.args[1]);
                    self.file_operand_as(to.args[0], "$catalog.name.w");
                } else {
                    for a in to.args.iter() {
                        self.file_operand(a);
                    }
                }
                self.emit(Instr::File(FileOp::Write { keep, field }, cl));
                self.gen_branch(clauses);
            }
            "delete" | "deleteu" => {
                // (`groups` always gives the first group: the old guard here could never fire)
                let a = &g[0];
                // `delete orders, id`: the file is named, not opened
                if let (Some(fr), 2) = (a.args.first().and_then(|e| self.file_ref(e)), a.args.len()) {
                    self.push_file_ref(&fr);
                    self.expr(a.args[1]);
                    self.emit(Instr::File(FileOp::DelRec, cl));
                    return true;
                }
                for (k, x) in a.args.iter().enumerate() {
                    if k == 0 {
                        self.file_operand(x);
                    } else {
                        self.expr(x);
                    }
                }
                self.emit(Instr::File(FileOp::Delete { keep: verb == "deleteu" }, cl));
                self.gen_branch(clauses);
            }
            "clearfile" => {
                let Some(f) = first else { return self.dropped(s, verb) };
                self.file_operand(f);
                self.emit(Instr::File(FileOp::ClearFile, cl));
                self.gen_branch(clauses);
            }
            "recordlockl" | "recordlocku" => {
                for (k, a) in g.first().map(|x| x.args.clone()).unwrap_or_default().into_iter().enumerate() {
                    if k == 0 {
                        self.file_operand(a);
                    } else {
                        self.expr(a);
                    }
                }
                self.emit(Instr::File(FileOp::RecordLock { update: verb == "recordlocku" }, cl));
                self.gen_branch(clauses);
            }
            "filelock" | "fileunlock" => {
                let Some(f) = first else { return self.dropped(s, verb) };
                self.file_operand(f);
                self.emit(Instr::File(if verb == "filelock" { FileOp::FileLock } else { FileOp::FileUnlock }, cl));
                self.gen_branch(clauses);
            }
            "release" => {
                let args = g.first().map(|x| x.args.clone()).unwrap_or_default();
                for (k, a) in args.iter().enumerate() {
                    if k == 0 {
                        self.file_operand(a);
                    } else {
                        self.expr(a);
                    }
                }
                self.emit(Instr::File(FileOp::Release(args.len() as u8), cl));
            }
            "lock" | "unlock" => {
                if let Some(n) = first {
                    self.expr(n);
                }
                let at = if verb == "lock" { FileOp::TaskLock } else { FileOp::TaskUnlock(first.is_some()) };
                self.emit(Instr::File(at, cl));
                self.gen_branch(clauses);
            }
            "select" | "sselect" | "selectv" => {
                let Some(f) = first else { return self.dropped(s, verb) };
                let to = grp(g, "to").and_then(|x| x.args.first().copied());
                let to_var = verb == "selectv";
                // (SELECTV with no TO left the list on the stack unstored: refused before anything is pushed)
                if to_var && to.is_none() {
                    return self.dropped(s, verb);
                }
                self.file_operand(f);
                let has_n = !to_var && to.is_some();
                if has_n {
                    self.expr(to.unwrap());
                }
                self.emit(Instr::File(FileOp::Select { sorted: verb == "sselect", to_var, has_n }, cl));
                if to_var {
                    if let Some(t) = to {
                        self.store_top(t);
                    }
                }
            }
            "readnext" => {
                let ids = g.first().map(|x| x.args.clone()).unwrap_or_default();
                let Some(idt) = ids.first().copied() else { return self.dropped(s, verb) };
                let from = grp(g, "from").and_then(|x| x.args.first().copied());
                let mode = match from {
                    None => 0,
                    Some(Expr::Name(n, _)) if !self.equates.contains_key(n) => 2,
                    Some(_) => 1,
                };
                match from {
                    Some(Expr::Name(n, _)) if mode == 2 => {
                        let l = self.loc(n);
                        self.emit(Instr::LoadRaw(l));
                    }
                    Some(e) => self.expr(e),
                    None => {}
                }
                self.emit(Instr::File(FileOp::ReadNext { from: mode }, cl));
                self.store_top(idt);
                if mode == 2 {
                    if let Some(Expr::Name(n, _)) = from {
                        let l = self.loc(n);
                        self.emit(Instr::Store(l));
                    }
                }
                self.gen_branch(clauses);
            }
            "readlist" => {
                let Some(t) = first else { return self.dropped(s, verb) };
                let from = grp(g, "from").and_then(|x| x.args.first().copied());
                if let Some(f) = from {
                    self.expr(f);
                }
                self.emit(Instr::File(FileOp::ReadList { from: from.is_some() }, cl));
                self.store_top(t);
                self.gen_branch(clauses);
            }
            "formlist" | "formlistv" => {
                let Some(a) = first else { return self.dropped(s, verb) };
                let to = grp(g, "to").and_then(|x| x.args.first().copied());
                let to_var = verb == "formlistv";
                if to_var && to.is_none() {
                    return self.dropped(s, verb);
                }
                self.expr(a);
                if let (Some(t), false) = (to, to_var) {
                    self.expr(t);
                }
                self.emit(Instr::File(FileOp::FormList { has_n: to.is_some() && !to_var, to_var }, cl));
                if let (Some(t), true) = (to, to_var) {
                    self.store_top(t);
                }
            }
            "clearselect" => {
                let all = grp(g, "all").is_some();
                if let Some(n) = first {
                    self.expr(n);
                }
                self.emit(Instr::File(FileOp::ClearSelect { all, has_n: first.is_some() }, cl));
            }
            "savelist" | "getlist" | "deletelist" => {
                let Some(n) = first else { return self.dropped(s, verb) };
                self.expr(n);
                let to = grp(g, "to").and_then(|x| x.args.first().copied());
                if let (Some(t), "getlist") = (to, verb) {
                    self.expr(t);
                }
                self.emit(Instr::File(
                    match verb {
                        "savelist" => FileOp::SaveList,
                        "getlist" => FileOp::GetList { has_n: to.is_some() },
                        _ => FileOp::DeleteList,
                    },
                    cl,
                ));
                self.gen_branch(clauses);
            }
            _ => return false,
        }
        true
    }

    // ---------------------------------------------------------------- stores and expressions

    /// Pop the stack top into `target`.
    fn store_top(&mut self, target: &Expr) {
        // a path with an index that is more than a name or a literal: the index is evaluated once (S6)
        match target {
            Expr::Dot(..) => {
                if let Some(t2) = self.hoist_indexes(target) {
                    return self.store_top(&t2);
                }
            }
            Expr::Substr(b, args, sp) if args.len() == 1 && matches!(&**b, Expr::Dot(..) | Expr::Substr(..)) => {
                if let Some(b2) = self.hoist_indexes(b) {
                    return self.store_top(&Expr::Substr(Box::new(b2), args.clone(), *sp));
                }
            }
            _ => {}
        }
        match target {
            Expr::Name(n, sp) => {
                if self.equates.contains_key(n) {
                    // the language's own constants are the checker's B0206; one the program declares (CONST, enum member, $define) is B0170
                    let code = if matches!(n.as_str(), "fm" | "vm" | "sm" | "tm" | "true" | "false") { "B0206" } else { "B0170" };
                    self.err(*sp, code, format!("{} is an EQUATE and cannot be assigned", n.to_uppercase()));
                    self.emit(Instr::Pop);
                    return;
                }
                let l = self.loc(n);
                // a variable declared AS INTEGER (and the like) refuses a value of the wrong kind
                if let Some(t) = self.type_of(n) {
                    self.type_check(n, &t);
                }
                self.emit(Instr::Store(l));
            }
            Expr::At(n, _) => {
                let c = self.konst(n);
                self.emit(Instr::StoreAt(c));
            }
            Expr::Paren(e, _) => self.store_top(e),
            // `form{'qty_' : i} = v` names a control of a form: the name is checked and the run stops where there is no form
            Expr::Coll(base, args, _) if matches!(&**base, Expr::Name(c, _) if c == "form") && !args.is_empty() => {
                self.emit(Instr::Pop);
                self.expr(&args[0]);
                let f = self.konst("$form.control");
                self.emit(Instr::Func(f, 1));
                self.emit(Instr::Pop);
            }
            Expr::Coll(base, args, _) if matches!(&**base, Expr::Name(..) | Expr::Dot(..) | Expr::Substr(..) | Expr::Member(..) | Expr::Coll(..)) && !args.is_empty() => {
                // c{'key'} = value: the collection with that element set, kept in the variable; `order{f} = v` sets the field `f` names,
                // and a path written out (`order{'lines'}[2]{'qty'} = 9`) is a chain of these from the innermost back to the variable
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                if matches!(&**base, Expr::Name(..)) {
                    self.expr(base);
                } else {
                    self.raw_expr(base);
                }
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::Load(t));
                let mode = std::mem::replace(&mut self.store_mode, 'a');
                self.push_str(&mode.to_string());
                let name = self.konst("$coll.set");
                self.emit(Instr::Func(name, (args.len() + 3) as u8));
                self.store_top(base);
            }
            Expr::Call(n, args, sp) => {
                let Some(&m) = self.mats.get(n) else {
                    self.err(*sp, "B0153", format!("{} is not a matrix", n.to_uppercase()));
                    self.emit(Instr::Pop);
                    return;
                };
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::Load(t));
                self.emit(Instr::MatSet(m, args.len() as u8));
            }
            Expr::Field(base, args, _) => {
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                self.raw_expr(base);
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::Load(t));
                self.emit(Instr::ReplaceField(args.len() as u8));
                self.store_top(base);
            }
            // `order.status = x`: the record (or collection) with that member set, kept where it came from; a path written out
            // (`order.lines[2].qty = 9`) is a chain of these from the innermost back to the variable
            Expr::Dot(base, name, None, _) => {
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                self.raw_expr(base);
                self.push_str(name);
                self.emit(Instr::Load(t));
                let f = self.konst("$dot.set");
                self.emit(Instr::Func(f, 3));
                self.store_top(base);
            }
            Expr::Substr(base, args, _) if args.len() == 1 && (matches!(&**base, Expr::Dot(..) | Expr::Member(..) | Expr::Substr(..) | Expr::Coll(..)) || self.is_list_var(base)) => {
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                self.raw_expr(base);
                self.expr(&args[0]);
                self.emit(Instr::Load(t));
                let f = self.konst("$idx.set");
                self.emit(Instr::Func(f, 3));
                // (the list goes back as a list whatever the element written was: the mode of the assignment is the element's)
                let mode = std::mem::replace(&mut self.store_mode, 'a');
                self.store_top(base);
                self.store_mode = mode;
            }
            Expr::Substr(base, args, _) => {
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                self.raw_expr(base);
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::Load(t));
                self.emit(Instr::SubstrSet(args.len() as u8));
                self.store_top(base);
            }
            other => {
                self.err(other.span(), "B0153", "this cannot be assigned to (collections, objects and catalog fields are not yet available as targets)");
                self.emit(Instr::Pop);
            }
        }
    }

    /// An expression whose unassigned value reads as empty (the base of a field assignment).
    fn raw_expr(&mut self, e: &Expr) {
        match e {
            Expr::Name(n, _) if !self.equates.contains_key(n) => {
                let l = self.loc(n);
                self.emit(Instr::LoadRaw(l));
            }
            Expr::At(n, _) => {
                let c = self.konst(n);
                self.emit(Instr::LoadAt(c));
            }
            other => self.expr(other),
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Num(n, _) => self.push_str(n),
            Expr::Str(t, _, _) => self.push_str(t),
            Expr::Name(n, sp) => {
                if let Some(q) = self.equates.get(n).cloned() {
                    self.expr(&q);
                    return;
                }
                if self.mats.contains_key(n) && !self.vars.contains_key(n) {
                    self.err(*sp, "B0149", format!("{} is a matrix and needs a subscript", n.to_uppercase()));
                    self.emit(Instr::Unassigned);
                    return;
                }
                // a named value (session.user ...) that the program does not assign itself
                if !self.vars.contains_key(n) && ast::tables::NAMED_VALUES.iter().any(|(v, _)| v == n) {
                    let c = self.konst(n);
                    self.emit(Instr::Func(c, 0));
                    return;
                }
                let l = self.loc(n);
                self.emit(Instr::Load(l));
            }
            Expr::At(n, _) => match n.as_str() {
                "fm" => self.push_str("\u{1d}"),
                "vm" => self.push_str("\u{1e}"),
                "sm" => self.push_str("\u{1f}"),
                "tm" => self.push_str("\u{1a}"),
                "im" => self.push_str("\u{1c}"),
                "true" => self.push_str("1"),
                "false" => self.push_str("0"),
                _ => {
                    let c = self.konst(n);
                    self.emit(Instr::LoadAt(c));
                }
            },
            // a screen position is the checker's error B0276 and never reaches here; the value stays well formed all the same
            Expr::AtCall(_, sp) => {
                self.not_avail(*sp, "a screen position");
                self.push_str("");
            }
            Expr::Paren(x, _) => self.expr(x),
            Expr::Unary(op, x, _) => {
                self.expr(x);
                match op {
                    ast::UnOp::Neg => {
                        self.emit(Instr::Neg);
                    }
                    ast::UnOp::Not => {
                        self.emit(Instr::Not);
                    }
                    ast::UnOp::Plus => {}
                }
            }
            Expr::Binary(op, a, b, _) => {
                if matches!(op, ast::BinOp::AndAlso | ast::BinOp::OrElse) {
                    self.expr(a);
                    self.emit(Instr::Dup);
                    let j = self.emit(if *op == ast::BinOp::AndAlso { Instr::JumpIfNot(0) } else { Instr::JumpIf(0) });
                    self.emit(Instr::Pop);
                    self.expr(b);
                    self.patch_here(j);
                    return;
                }
                if matches!(op, ast::BinOp::And | ast::BinOp::Or) {
                    // AND and OR stop at the first answer: the right side is only worked out when it can change it
                    let is_and = *op == ast::BinOp::And;
                    self.expr(a);
                    let j1 = self.emit(if is_and { Instr::JumpIfNot(0) } else { Instr::JumpIf(0) });
                    self.expr(b);
                    let j2 = self.emit(if is_and { Instr::JumpIfNot(0) } else { Instr::JumpIf(0) });
                    self.push_str(if is_and { "1" } else { "0" });
                    let jend = self.emit(Instr::Jump(0));
                    self.patch_here(j1);
                    self.patch_here(j2);
                    self.push_str(if is_and { "0" } else { "1" });
                    self.patch_here(jend);
                    return;
                }
                self.expr(a);
                self.expr(b);
                self.emit(Instr::Bin(*op));
            }
            Expr::Over { span, .. } => {
                self.err(*span, "B0149", "`NAME in COLLECTION where ...` and `EXPR for NAME in COLLECTION` are the argument of count, select, sum, any, every and no");
                self.emit(Instr::Unassigned);
            }
            Expr::Quant { word, cmp, span } => self.quant_expr(word, cmp, *span),
            Expr::Like { value, pattern, regex, negated, .. } => {
                self.expr(value);
                self.expr(pattern);
                self.emit(Instr::Like { regex: *regex, negated: *negated });
            }
            Expr::Is { value, what, negated, .. } => {
                self.expr(value);
                let f = self.konst(if what == "invalid" { "is.invalid" } else { "is.empty" });
                self.emit(Instr::Func(f, 1));
                if *negated {
                    self.emit(Instr::Not);
                }
            }
            Expr::Between { value, low, high, negated, .. } => {
                self.expr(value);
                self.expr(low);
                self.expr(high);
                let name = self.konst("$between");
                self.emit(Instr::Func(name, 3));
                if *negated {
                    self.emit(Instr::Not);
                }
            }
            Expr::In { value, items, negated, .. } => {
                self.expr(value);
                for i in items {
                    self.expr(i);
                }
                let name = self.konst("$in");
                self.emit(Instr::Func(name, (items.len() + 1) as u8));
                if *negated {
                    self.emit(Instr::Not);
                }
            }
            Expr::Format(a, b, _) => {
                self.expr(a);
                self.expr(b);
                self.emit(Instr::Fmt);
            }
            Expr::IfExpr(c, a, b, _) => {
                self.expr(c);
                let j1 = self.emit(Instr::JumpIfNot(0));
                self.expr(a);
                let j2 = self.emit(Instr::Jump(0));
                self.patch_here(j1);
                self.expr(b);
                self.patch_here(j2);
            }
            Expr::Field(b, args, _) => {
                self.expr(b);
                for a in args {
                    self.expr(a);
                }
                self.emit(Instr::Extract(args.len() as u8));
            }
            // `order.lines[2]`, `parts..x[1]`: the element at a position of a list or of a group's rows
            // `order.lines[i]`: one row of a group, read without building the others (the run falls back to the plain two steps when the
            // value is not a record's group)
            Expr::Substr(b, args, _)
                if args.len() == 1
                    && self.in_where == 0
                    && matches!(&**b, Expr::Dot(_, _, None, _))
                    && b.dotted_name().is_none_or(|dn| !self.equates.contains_key(&dn)) =>
            {
                let Expr::Dot(base, name, _, _) = &**b else { return };
                self.expr(base);
                self.push_str(name);
                self.expr(&args[0]);
                let f = self.konst("$dot.idx");
                self.emit(Instr::Func(f, 3));
            }
            Expr::Substr(b, args, _) if args.len() == 1 && (matches!(&**b, Expr::Dot(..) | Expr::Member(..) | Expr::Substr(..) | Expr::Coll(..)) || self.is_list_var(b)) => {
                self.expr(b);
                self.expr(&args[0]);
                let f = self.konst("$idx");
                self.emit(Instr::Func(f, 2));
            }
            Expr::Substr(b, args, _) => {
                self.expr(b);
                for a in args {
                    match a {
                        Expr::Star(_) => self.push_str("*"),
                        o => self.expr(o),
                    }
                }
                self.emit(Instr::SubstrGet(args.len() as u8));
            }
            Expr::Call(n, args, sp) => self.call_expr(n, args, *sp),
            Expr::Catalog { span, .. } => {
                // the whole sentence is the message: what it is, when it comes, and what to write until then
                let c = self.konst("REC<FILE::FIELD> is not yet available: a field is read by its name with the fields-by-name part of BASIC batch 2b (part 2), which is not built yet. Until then read the record (READ r FROM f, id) and take the field by its position (r<3>; `wmv catalog show DB FILE` shows which position holds it)");
                self.line = span.line;
                self.emit(Instr::NotAvail(c));
            }
            Expr::Star(sp) | Expr::Mat(_, sp) | Expr::Error(sp) => {
                self.err(*sp, "B0149", "this cannot be used as a value here");
                self.emit(Instr::Unassigned);
            }
            // names stage 5: `catalog{fname}` is the file `fname` names (a value), `form{name}` a control of the form
            Expr::Coll(b, args, _) if args.len() == 1 && matches!(&**b, Expr::Name(c, _) if c == "catalog") => {
                self.expr(&args[0]);
                let f = self.konst("$catalog.file");
                self.emit(Instr::Func(f, 1));
            }
            Expr::Coll(b, args, _) if !args.is_empty() && matches!(&**b, Expr::Name(c, _) if c == "form") => {
                self.expr(&args[0]);
                let f = self.konst("$form.control");
                self.emit(Instr::Func(f, 1));
            }
            Expr::Coll(b, args, _) if !args.is_empty() => {
                // c{'key'} reads an element of a collection (or c{'list', 2} of a list)
                self.expr(b);
                for a in args {
                    self.expr(a);
                }
                let name = self.konst("$coll.get");
                self.emit(Instr::Func(name, (args.len() + 1) as u8));
            }
            Expr::DictField(_, sp) | Expr::Coll(_, _, sp) | Expr::Arrow(_, _, _, sp) => {
                self.not_avail(*sp, "dictionary fields and objects");
            }
            // `x..name(args)` is the function `name(x, args)`: both notations give the same call
            Expr::Member(b, name, args, sp) => {
                let mut all: Vec<Expr> = vec![(**b).clone()];
                if let Some(a) = args {
                    all.extend(a.iter().cloned());
                }
                self.call_expr(name, &all, *sp);
            }
            // `x.name`: the data the value holds (a record's field, a ref followed, a group's column, a collection's key)
            Expr::Dot(b, name, args, sp) => {
                if args.is_some() {
                    self.err(*sp, "B0223", format!("`.{}(...)` is not a call: a function of a value is written `..{}`", name, name));
                    self.emit(Instr::Unassigned);
                    return;
                }
                if let Some(dn) = e.dotted_name() {
                    if let Some(q) = self.equates.get(&dn).cloned() {
                        self.expr(&q);
                        return;
                    }
                }
                self.expr(b);
                self.push_str(name);
                let f = self.konst(if self.in_where > 0 { "$dot.w" } else { "$dot" });
                self.emit(Instr::Func(f, 2));
            }
            Expr::Interp(parts, _, _) => {
                // $'a {x} b' is a : b
                let mut first = true;
                for p in parts {
                    match p {
                        InterpPart::Text(t) => self.push_str(t),
                        InterpPart::Expr(e) => self.expr(e),
                    }
                    if !first {
                        self.emit(Instr::Bin(ast::BinOp::Cat));
                    }
                    first = false;
                }
                if first {
                    self.push_str("");
                }
            }
            Expr::ListLit(items, _) => {
                let modes: String = items.iter().map(lit_mode).collect();
                self.push_str(&modes);
                for a in items {
                    self.expr(a);
                }
                let name = self.konst("$list");
                self.emit(Instr::Func(name, (items.len() + 1) as u8));
            }
            Expr::CollLit(entries, _) => {
                let modes: String = entries.iter().map(|(_, v)| lit_mode(v)).collect();
                self.push_str(&modes);
                for (k, v) in entries {
                    self.push_str(k);
                    self.expr(v);
                }
                let name = self.konst("$obj");
                self.emit(Instr::Func(name, (entries.len() * 2 + 1) as u8));
            }
        }
    }

    /// The call of a routine of the file with its arguments (by value unless the parameter says `byref`); false when there is none of that name.
    fn call_local_sub(&mut self, n: &str, args: &[Expr]) -> bool {
        let Some(&r) = self.routine_ix.get(n) else { return false };
        let plan = match self.local_sig(n) {
            Some(sig) => self.plan_args(n, &sig, args),
            None => None,
        };
        // a routine of this file hands back only the parameters that say `byref` (DF-49, DF-53)
        let params: Vec<ast::Param> = self.routine_decl[r as usize].1.clone();
        if let Some((flat, omit)) = plan {
            let refs: Vec<&Expr> = flat.iter().collect();
            let mask = self.arg_values_by(&refs, &params, true);
            if omit != 0 {
                self.emit(Instr::OmitMask(omit));
            }
            self.emit(Instr::CallLocal { routine: r, argc: flat.len() as u8, func: false, out_mask: mask });
            self.store_outs(&refs, mask);
            return true;
        }
        let refs: Vec<&Expr> = args.iter().collect();
        let mask = self.arg_values_by(&refs, &params, true);
        self.emit(Instr::CallLocal { routine: r, argc: args.len() as u8, func: false, out_mask: mask });
        self.store_outs(&refs, mask);
        true
    }

    /// A catalog file written as an argument: a bare name the program never assigns (`orders`), `catalog.orders`, or
    /// `catalog{name}` for a name a variable holds.
    fn file_ref<'e>(&self, e: &'e Expr) -> Option<FileRef<'e>> {
        match e {
            Expr::Name(n, _) if !self.assigned.contains(n) && !self.equates.contains_key(n) && !self.vars.contains_key(n) && !self.mats.contains_key(n) => {
                Some(FileRef::Name(n.clone()))
            }
            Expr::Dot(b, n, None, _) if matches!(&**b, Expr::Name(c, _) if c == "catalog") => Some(FileRef::Name(n.clone())),
            Expr::Coll(b, args, _) if matches!(&**b, Expr::Name(c, _) if c == "catalog") && args.len() == 1 => Some(FileRef::Dynamic(&args[0])),
            _ => None,
        }
    }

    /// The file of an old file statement (`read x from f, id`, `write x to f, id`, `delete f, id`, `select f`): a variable that holds the
    /// file, or - the form `open` left behind - a bare name the program never gives a value, the catalog file of that name (an unknown
    /// one is `file.unknown` naming the nearest).
    fn file_operand(&mut self, e: &Expr) {
        self.file_operand_as(e, "$catalog.name");
    }

    /// As `file_operand`; `func` is the lookup's word.  `$catalog.name.w` is the lookup of an old-form WRITE, whose record id (and field
    /// number) were compiled BEFORE the file operand: the id is on the stack when the lookup runs, so a refusal there is raised at once
    /// and audited with that id and the statement's access (DF-8, clarification 12).
    fn file_operand_as(&mut self, e: &Expr, func: &str) {
        match self.file_ref(e) {
            Some(fr) => {
                self.push_file_ref_as(&fr, func);
                if matches!(fr, FileRef::Name(_)) {
                    let f = self.konst(func);
                    self.emit(Instr::Func(f, 1));
                }
                self.emit(Instr::File(FileOp::Open, Clauses::default()));
            }
            None => self.expr(e),
        }
    }

    fn push_file_ref(&mut self, r: &FileRef) {
        self.push_file_ref_as(r, "$catalog.name");
    }

    fn push_file_ref_as(&mut self, r: &FileRef, func: &str) {
        match r {
            FileRef::Name(n) => self.push_str(n),
            // the name is a computed one: it is checked, and the file looked up and allowed, when this runs (names stage 5)
            FileRef::Dynamic(e) => {
                self.expr(e);
                let f = self.konst(func);
                self.emit(Instr::Func(f, 1));
            }
        }
    }

    /// `read(orders, id)`, `read_or_new(orders, id)`, `has(orders, id)`, `new(orders)`: the record-value functions.
    fn record_call(&mut self, n: &str, args: &[Expr]) -> bool {
        let op = match (n, args.len()) {
            ("read", 2) => FileOp::GetRec { or_new: false },
            ("read_or_new", 2) => FileOp::GetRec { or_new: true },
            ("has", 2) => FileOp::HasRec,
            ("new", 1) => FileOp::NewRec,
            _ => return false,
        };
        let Some(fr) = self.file_ref(&args[0]) else { return false };
        self.push_file_ref(&fr);
        if args.len() == 2 {
            self.expr(&args[1]);
        }
        self.emit(Instr::File(op, Clauses::default()));
        true
    }

    fn call_expr(&mut self, n: &str, args: &[Expr], sp: ast::Span) {
        if let Some(var) = n.strip_prefix('@') {
            let _ = var;
            self.err(sp, "B0149", "an @-variable cannot be called");
            self.emit(Instr::Unassigned);
            return;
        }
        if self.record_call(n, args) {
            return;
        }
        // `partner(order, 'CREDIT')`: the record of the same-key member that shares this record's key (round C-SK)
        if n == "partner" && args.len() == 2 {
            self.expr(&args[0]);
            self.expr(&args[1]);
            self.emit(Instr::File(FileOp::Partner, Clauses::default()));
            return;
        }
        if matches!(n, "sum" | "any" | "every" | "no" | "count" | "select") && matches!(args.first(), Some(Expr::Over { .. })) && args.len() == 1 {
            self.over_call(n, &args[0]);
            return;
        }
        if let Some(&m) = self.mats.get(n) {
            for a in args {
                self.expr(a);
            }
            self.emit(Instr::MatGet(m, args.len() as u8));
            return;
        }
        if let Some(&r) = self.routine_ix.get(n) {
            if self.routine_decl[r as usize].2 {
                let plan = match self.local_sig(n) {
                    Some(sig) => self.plan_args(n, &sig, args),
                    None => None,
                };
                // DF-49: a `byref` argument is loaded raw and handed back as the call returns - the result is parked while the
                // variables are stored, then brought back (as an external function's is, below)
                let params: Vec<ast::Param> = self.routine_decl[r as usize].1.clone();
                if let Some((flat, omit)) = plan {
                    let refs: Vec<&Expr> = flat.iter().collect();
                    let mask = self.arg_values_by(&refs, &params, false);
                    if omit != 0 {
                        self.emit(Instr::OmitMask(omit));
                    }
                    self.emit(Instr::CallLocal { routine: r, argc: flat.len() as u8, func: true, out_mask: mask });
                    self.park_and_store(&refs, mask);
                    return;
                }
                let refs: Vec<&Expr> = args.iter().collect();
                let mask = self.arg_values_by(&refs, &params, false);
                self.emit(Instr::CallLocal { routine: r, argc: args.len() as u8, func: true, out_mask: mask });
                self.park_and_store(&refs, mask);
                return;
            }
        }
        if let Some(target) = self.ext_fns.get(n).cloned() {
            let plan = match self.ext_sig(&target) {
                Some(sig) => self.plan_args(n, &sig, args),
                None => None,
            };
            let flat_args: Vec<Expr>;
            let mut omit = 0u64;
            let used: &[Expr] = match plan {
                Some((f, o)) => {
                    flat_args = f;
                    omit = o;
                    &flat_args
                }
                None => args,
            };
            let refs: Vec<&Expr> = used.iter().collect();
            let mask = self.arg_values(&refs);
            let name = self.konst(&target);
            if omit != 0 {
                self.emit(Instr::OmitMask(omit));
            }
            self.emit(Instr::CallExtFn { name, argc: used.len() as u8, out_mask: mask });
            if mask != 0 {
                // the callee's by-reference arguments are below the result: park the result, store them, bring it back
                let t = self.tmp_loc();
                self.emit(Instr::Store(t));
                self.store_outs_keep(&refs, mask);
                self.emit(Instr::Load(t));
            }
            return;
        }
        // ARG.PRESENT(parameter): false for a parameter the caller left out, even when it has a default
        if n == "arg.present" && args.len() == 1 {
            if let Expr::Name(v, _) = &args[0] {
                // only a parameter with a default can be filled in for the caller; the others keep the plain test
                if let Some(idx) = self.cur_params.iter().position(|(p, has_default)| p == v && *has_default) {
                    self.emit(Instr::ArgPresent { local: self.locals.is_some(), idx: idx.min(255) as u8 });
                    return;
                }
            }
        }
        // LIST(a, b, c): a list; each element carries how it reads as JSON
        if n == "list" {
            let modes: String = args.iter().map(lit_mode).collect();
            self.push_str(&modes);
            for a in args {
                self.expr(a);
            }
            let name = self.konst("$list");
            self.emit(Instr::Func(name, (args.len() + 1) as u8));
            return;
        }
        // format(value [, name] [, decimals = n] [, mask = m]) and parse(text, kind [, name]): the named arguments are
        // laid out in a fixed order for the machine, an unassigned value standing for "not given"
        if n == "format" || n == "parse" {
            let opts = if n == "format" { ast::tables::FORMAT_OPTIONS } else { ast::tables::PARSE_OPTIONS };
            let is_named = |e: &Expr| matches!(e, Expr::Binary(ast::BinOp::Eq, l, _, _) if matches!(&**l, Expr::Name(k, _) if opts.contains(&k.as_str())));
            let positional: Vec<&Expr> = args.iter().enumerate().filter(|(i, a)| *i == 0 || !is_named(a)).map(|(_, a)| a).collect();
            let named = |key: &str| -> Option<&Expr> {
                args.iter().find_map(|a| match a {
                    Expr::Binary(ast::BinOp::Eq, l, r, _) if matches!(&**l, Expr::Name(k, _) if k == key) => Some(&**r),
                    _ => None,
                })
            };
            let (lo, hi) = if n == "format" { (1, 2) } else { (2, 3) };
            if positional.len() < lo || positional.len() > hi {
                self.err(sp, "B0144", format!("{} takes {} to {} arguments before any named one, {} given", n.to_uppercase(), lo, hi, positional.len()));
            }
            if n == "parse" && ast::tables::FORMAT_OPTIONS.iter().any(|o| !opts.contains(o) && named(o).is_some()) {
                self.err(sp, "B0144", "PARSE takes only locale = and currency = as named arguments: write the places in the kind, number(2)");
            }
            let put = |g: &mut Self, e: Option<&Expr>| match e {
                Some(e) => g.expr(e),
                None => {
                    g.emit(Instr::Unassigned);
                }
            };
            put(self, positional.first().copied());
            put(self, positional.get(1).copied());
            if n == "format" {
                for o in opts {
                    put(self, named(o));
                }
            } else {
                put(self, positional.get(2).copied());
                for o in opts {
                    put(self, named(o));
                }
            }
            let name = self.konst(n);
            self.emit(Instr::Func(name, if n == "format" { 2 + opts.len() as u8 } else { 3 + opts.len() as u8 }));
            return;
        }
        if let Some((lo, hi)) = is_builtin(n) {
            if (args.len() as u8) < lo || (args.len() as u8) > hi {
                self.err(sp, "B0144", format!("{} takes {} to {} arguments, {} given", n.to_uppercase(), lo, hi, args.len()));
            }
            let raw = matches!(n, "assigned" | "unassigned" | "vartype" | "arg.present");
            for a in args {
                match a {
                    Expr::Name(v, _) if raw && !self.equates.contains_key(v) => {
                        let l = self.loc(v);
                        self.emit(Instr::LoadRaw(l));
                    }
                    _ => self.expr(a),
                }
            }
            let name = self.konst(n);
            self.emit(Instr::Func(name, args.len() as u8));
            return;
        }
        self.err(sp, "B0158", format!("{} is not a function, a DEFFUN or a DIMensioned matrix", n.to_uppercase()));
        self.emit(Instr::Unassigned);
    }
}
