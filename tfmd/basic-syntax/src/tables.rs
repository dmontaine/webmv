// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The tables the parser and the checker share: statements (verbs), their keywords and clauses,
//! operators, directives and `@`-variables.  `describe --json` is generated from these.

/// A statement the parser reads as `verb items clauses`.
pub struct Verb {
    pub name: &'static str,
    /// Words that are keywords inside this statement (besides the globally reserved ones).
    pub keywords: &'static str,
    /// `c` takes THEN / ELSE / LOCKED / ON ERROR clauses; `n` needs a THEN or an ELSE; `r` removed in WebMV.
    pub flags: &'static str,
    /// Which items are assigned: `first`, `after:kw`, `until:kw`, `all`.
    pub targets: &'static str,
    pub category: &'static str,
}

impl Verb {
    pub fn takes_clauses(&self) -> bool {
        self.flags.contains('c')
    }
    pub fn needs_clause(&self) -> bool {
        self.flags.contains('n')
    }
    pub fn removed(&self) -> bool {
        self.flags.contains('r')
    }
    pub fn has_keyword(&self, w: &str) -> bool {
        self.keywords.split(' ').any(|k| k == w)
    }
}

/// Words reserved in every statement.
pub const RESERVED: &[&str] = &["as", "do", "else", "from", "in", "locked", "next", "on", "repeat", "setting", "then", "to", "until", "while"];

/// Words that are operators wherever they appear.
pub const OPERATOR_WORDS: &[&str] = &["cat", "lt", "gt", "eq", "ne", "le", "ge", "and", "or", "match", "matches", "andalso", "orelse", "between"];

macro_rules! v {
    ($n:expr, $k:expr, $f:expr, $t:expr, $c:expr) => {
        Verb { name: $n, keywords: $k, flags: $f, targets: $t, category: $c }
    };
}

pub const VERBS: &[Verb] = &[
    // output
    v!("print", "on", "", "", "output"),
    v!("crt", "", "", "", "output"),
    v!("display", "", "", "", "output"),
    v!("heading", "no.eject on", "", "", "output"),
    v!("footing", "on", "", "", "output"),
    v!("page", "on", "", "", "output"),
    v!("printer", "on off close reset file name display", "", "", "output"),
    v!("hush", "on off", "", "", "output"),
    v!("echo", "on off", "", "", "terminal"),
    v!("break", "on off clear", "", "", "terminal"),
    v!("como", "on off", "", "", "output"),
    v!("setpu", "", "", "", "output"),
    v!("getpu", "", "", "", "output"),
    v!("printer.setting", "", "", "", "output"),
    v!("screen", "returning at size width height title attr value default buttons focus visible color place history timeout prompt mask style enabled row draw accel menus fill fg bg cancel maxlen wrap readonly across expanded syntax lnum stretch noborder offword onword click multi", "c", "after:returning", "terminal"),
    // input
    v!("input", "hidden no.echo raw overlay upcase waiting", "c", "first", "input"),
    v!("inputif", "", "cn", "first", "input"),
    v!("inputfield", "", "", "first", "input"),
    v!("inputnull", "", "", "", "input"),
    v!("inputtrap", "goto gosub", "", "", "input"),
    v!("inputerr", "", "", "", "input"),
    v!("clearinput", "", "", "", "input"),
    v!("data", "", "", "", "input"),
    v!("cleardata", "", "", "", "input"),
    v!("prompt", "", "", "", "input"),
    v!("keyedit", "", "", "", "input"),
    v!("keyexit", "", "", "", "input"),
    v!("keytrap", "", "", "", "input"),
    v!("bindkey", "", "", "", "input"),
    v!("set.break.handler", "", "", "", "terminal"),
    v!("remove.break.handler", "", "", "", "terminal"),
    v!("save.screen", "", "", "", "terminal"),
    v!("restore.screen", "", "", "", "terminal"),
    // files
    v!("open", "readonly non.transactional sync", "cn", "after:to", "files"),
    v!("openpath", "readonly non.transactional", "cn", "after:to", "files"),
    v!("opentemp", "non.transactional", "cn", "after:to", "files"),
    v!("close", "", "", "", "files"),
    v!("read", "", "cn", "first", "files"),
    v!("readl", "", "cn", "first", "files"),
    v!("readu", "", "cn", "first", "files"),
    v!("readv", "", "cn", "first", "files"),
    v!("readvl", "", "cn", "first", "files"),
    v!("readvu", "", "cn", "first", "files"),
    v!("matread", "", "cn", "first", "files"),
    v!("matreadl", "", "cn", "first", "files"),
    v!("matreadu", "", "cn", "first", "files"),
    v!("recordlockl", "", "c", "", "files"),
    v!("recordlocku", "", "c", "", "files"),
    v!("filelock", "", "c", "", "files"),
    v!("fileunlock", "", "", "", "files"),
    v!("release", "", "", "", "files"),
    v!("lock", "", "c", "", "files"),
    v!("unlock", "", "", "", "files"),
    v!("write", "creating.seqkey", "c", "after:creating.seqkey", "files"),
    v!("writeu", "creating.seqkey", "c", "after:creating.seqkey", "files"),
    v!("writev", "", "c", "", "files"),
    v!("writevu", "", "c", "", "files"),
    v!("matwrite", "", "c", "", "files"),
    v!("matwriteu", "", "c", "", "files"),
    v!("delete", "", "c", "", "files"),
    v!("deleteu", "", "c", "", "files"),
    v!("clearfile", "", "c", "", "files"),
    v!("select", "right.aligned descending", "c", "", "select"),
    v!("sselect", "right.aligned descending", "c", "", "select"),
    v!("selectv", "", "c", "after:to", "select"),
    v!("readnext", "", "cn", "until:from", "select"),
    v!("readlist", "", "cn", "first", "select"),
    v!("formlist", "", "c", "", "select"),
    v!("formlistv", "", "c", "", "select"),
    v!("clearselect", "all", "", "", "select"),
    v!("savelist", "", "cn", "", "select"),
    v!("getlist", "", "cn", "", "select"),
    v!("getlistv", "", "cn", "", "select"),
    v!("deletelist", "", "c", "", "select"),
    v!("writelist", "", "c", "", "select"),
    v!("movelist", "keep", "", "", "select"),
    v!("selectindex", "", "c", "", "select"),
    // transactions
    v!("commit", "", "", "", "transactions"),
    v!("rollback", "", "", "", "transactions"),
    v!("transaction", "start commit abort", "", "", "transactions"),
    // sequential, OS, CSV, JSON
    v!("openseq", "append overwrite readonly creating shared", "cn", "after:to", "os"),
    v!("closeseq", "", "", "", "os"),
    v!("readseq", "", "cn", "first", "os"),
    v!("readblk", "", "cn", "first", "os"),
    v!("get", "until returning waiting", "cn", "first after:setting after:returning", "os"),
    v!("writeseq", "", "c", "", "os"),
    v!("writeseqf", "", "c", "", "os"),
    v!("writeblk", "", "c", "", "os"),
    v!("send", "", "c", "", "os"),
    v!("weofseq", "", "", "", "os"),
    v!("seek", "", "c", "", "os"),
    v!("nobuf", "", "", "", "os"),
    v!("flush", "", "c", "", "os"),
    v!("timeout", "", "", "", "os"),
    v!("status", "", "c", "first", "os"),
    v!("void", "", "", "", "control"),
    v!("set.status", "", "", "", "control"),
    v!("mark.mapping", "on off", "", "", "os"),
    v!("create", "", "c", "", "files"),
    v!("create.file", "dynamic directory flags", "c", "", "files"),
    v!("selectleft", "setting", "c", "after:setting", "select"),
    v!("selectright", "setting", "c", "after:setting", "select"),
    v!("set.trigger", "", "", "", "files"),
    v!("csv.mode", "", "", "", "os"),
    v!("deleteseq", "", "cn", "", "os"),
    v!("osread", "", "cn", "first", "os"),
    v!("oswrite", "", "c", "", "os"),
    v!("osdelete", "", "c", "", "os"),
    v!("readcsv", "", "cn", "first", "os"),
    v!("writecsv", "", "c", "", "os"),
    v!("readjson", "", "cn", "first", "os"),
    v!("writejson", "", "c", "", "os"),
    v!("os.execute", "capturing silent", "c", "after:capturing", "os"),
    v!("sendmail", "", "c", "", "os"),
    v!("open.socket", "", "cn", "after:to", "sockets"),
    v!("create.server.socket", "", "cn", "", "sockets"),
    v!("accept.socket.connection", "", "cn", "", "sockets"),
    v!("read.socket", "", "cn", "first", "sockets"),
    v!("write.socket", "", "cn", "", "sockets"),
    v!("close.socket", "", "c", "", "sockets"),
    v!("select.socket", "", "c", "", "sockets"),
    // control
    v!("stop", "", "", "", "control"),
    v!("abort", "", "", "", "control"),
    v!("end", "", "", "", "control"),
    v!("chain", "", "", "", "control"),
    v!("execute", "query command using with capturing silent returning passlist rtnlist stacklist trapping aborts", "c", "after:capturing after:returning after:rtnlist", "control"),
    v!("phantom", "", "c", "", "control"),
    v!("set.exit.status", "", "", "", "control"),
    v!("quit", "", "", "", "control"),
    v!("goto", "", "", "", "control"),
    v!("gosub", "", "", "", "control"),
    v!("return", "to", "", "", "control"),
    v!("on", "goto gosub", "c", "", "control"),
    v!("call", "", "", "", "control"),
    v!("null", "", "", "", "control"),
    v!("continue", "for loop", "", "", "control"),
    v!("exit", "for loop", "", "", "control"),
    v!("add", "", "", "first", "arrays"),
    v!("sleep", "", "", "", "control"),
    v!("throw", "", "", "", "control"),
    v!("assert", "", "", "", "test"),
    v!("debug", "", "", "", "control"),
    v!("pdump", "", "", "", "control"),
    v!("if", "", "cn", "", "control"),
    v!("while", "do", "", "", "control"),
    v!("until", "do", "", "", "control"),
    // data and declarations
    v!("equate", "to", "", "", "declarations"),
    v!("use", "", "", "", "declarations"),
    v!("dim", "", "", "", "declarations"),
    v!("redim", "", "", "", "declarations"),
    v!("mat", "", "", "all", "declarations"),
    v!("matparse", "from", "", "first", "arrays"),
    v!("matbuild", "from", "", "first", "arrays"),
    v!("file", "", "", "", "declarations"),
    v!("deffun", "local calling key var.args", "", "", "declarations"),
    v!("shared", "", "", "", "declarations"),
    v!("private", "readonly", "", "all", "declarations"),
    v!("public", "readonly", "", "", "declarations"),
    v!("restricted", "readonly", "", "", "declarations"),
    v!("precision", "inherit", "", "", "declarations"),
    v!("casing", "on off", "", "", "declarations"),
    v!("setnls", "", "", "", "declarations"),
    v!("set.timezone", "", "", "", "declarations"),
    v!("ins", "before", "", "after:before", "arrays"),
    v!("del", "", "", "first", "arrays"),
    v!("remove", "from setting", "", "first after:setting", "arrays"),
    v!("convert", "to in", "", "after:in", "arrays"),
    v!("swap", "with in", "", "after:in", "arrays"),
    v!("locate", "in by before setting", "cn", "after:setting", "arrays"),
    v!("find", "in setting", "cn", "after:setting", "arrays"),
    v!("findstr", "in setting", "cn", "after:setting", "arrays"),
    v!("clearcommon", "", "", "", "declarations"),
    v!("inherit", "", "", "", "objects"),
    v!("disinherit", "", "", "", "objects"),
    // removed in WebMV (a compile error naming the replacement)
    v!("ttyset", "", "r", "", "removed"),
    v!("printer.pass", "", "r", "", "removed"),
    v!("enter", "", "r", "", "removed"),
];

/// Statements that are removed (batch 2a), with what replaces them: `describe` marks them `removed` and
/// `wmv basic explain` says what to write.  (The parser still reads them, so the checker can name the fix.)
pub const REMOVED_STATEMENTS: &[(&str, &str)] = &[
    ("goto", "LOCAL SUBROUTINE and CALL, or LOOP"),
    ("gosub", "CALL of a LOCAL SUBROUTINE"),
    ("on", "BEGIN CASE with a CALL in each CASE (ON ... GOTO / GOSUB)"),
    ("crt", "print"),
    ("display", "print"),
    ("abort", "stop (with its message) or throw"),
    ("chain", "call"),
    ("enter", "call"),
    ("equate", "CONST"),
    ("locate", "find / insert.sorted"),
    ("ttyset", "nothing: WebMV has no terminal, so there are no terminal modes to set"),
    ("printer.pass", "a document (PDF or text)"),
    // W0, no terminal applications: a value the program needs is a parameter, a person's answer is a form (B0276)
    ("input", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("inputif", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("inputfield", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("inputnull", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("inputtrap", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("inputerr", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("clearinput", "a parameter for a value the program needs, a form for a person's answer (B0276)"),
    ("data", "a parameter for a value the program needs (B0276)"),
    ("cleardata", "a parameter for a value the program needs (B0276)"),
    ("prompt", "a form for a person's answer (B0276)"),
    ("keyedit", "a form for a person's answer (B0276)"),
    ("keyexit", "a form for a person's answer (B0276)"),
    ("keytrap", "a form for a person's answer (B0276)"),
    ("bindkey", "a form for a person's answer (B0276)"),
    ("screen", "a form (B0276)"),
    ("save.screen", "a form (B0276)"),
    ("restore.screen", "a form (B0276)"),
    ("echo", "nothing: WebMV has no terminal (B0276)"),
    ("break", "nothing: WebMV has no terminal (B0276)"),
    ("set.break.handler", "nothing: WebMV has no terminal (B0276)"),
    ("remove.break.handler", "nothing: WebMV has no terminal (B0276)"),
    ("debug", "`wmv basic test` and the structured run-time errors"),
    ("pdump", "`wmv basic test` and the structured run-time errors"),
    // batch 2b: matrices and common are gone
    ("dim", "a list, a collection or a record value"),
    ("redim", "a list, a collection or a record value"),
    ("mat", "a list, a collection or a record value"),
    ("matread", "READ into a record value"),
    ("matreadl", "READ into a record value"),
    ("matreadu", "READ into a record value"),
    ("matwrite", "WRITE of a record value"),
    ("matwriteu", "WRITE of a record value"),
    ("matparse", "SPLIT into a list"),
    ("matbuild", "JOIN of a list"),
    ("common", "module-level variables of a module (USE) and session values"),
    ("clearcommon", "module-level variables of a module (USE) and session values"),
];

/// The names the language now offers where `@` variables, COMMON and the like stood (batch 2b): `(name, what it is)`.
/// The marks are constants; the rest are named values (zero-argument functions or dotted names).
pub const NAMED_CONSTANTS: &[(&str, &str)] = &[
    ("fm", "the field mark"),
    ("vm", "the value mark"),
    ("sm", "the subvalue mark"),
    ("tm", "the text mark"),
    ("true", "the boolean true (a collection shows it as JSON true)"),
    ("false", "the boolean false (a collection shows it as JSON false)"),
];

/// The built-in names (functions, statements, their clause words and the `$` directives) that the machine keeps in a
/// dotted canonical form inside the tables.  **The dot has one meaning (a member of), so no name is written with
/// one**: the program spells each of these with `_` (`date_add`), the lexer maps that spelling to the canonical name,
/// and a dotted spelling is a compile error (B0207) that names the `_` form.  `describe`, the editor, the formatter and
/// every message show the `_` spelling ([`spelled`]).
pub const DOTTED_BUILTINS: &[&str] = &[
    "add.months", "arg.count", "arg.present", "date.add", "date.diff", "date.format", "day.number", "element.exists", "ends.with", "starts.with",
    "file.status", "fold.dcount", "insert.at", "insert.sorted", "is.empty", "is.invalid", "is.null", "iso.date", "mvdate.time", "replace.at", "set.status",
    "accept.socket.connection", "close.socket", "open.socket", "read.socket", "write.socket", "select.socket", "create.file", "create.server.socket",
    "csv.mode", "mark.mapping", "os.execute", "printer.pass", "printer.setting", "remove.break.handler", "restore.screen", "save.screen",
    "set.break.handler", "set.exit.status", "set.timezone", "set.trigger", "create.object", "destroy.object", "creating.seqkey", "no.echo",
    "no.eject", "non.transactional", "right.aligned", "var.args", "legacy.forms", "nocase.strings", "no.symbols", "no.xref",
];

/// The canonical (dotted) name a word spelled with `_` stands for, if it is one of [`DOTTED_BUILTINS`].
pub fn canonical(word: &str) -> Option<&'static str> {
    if !word.contains('_') {
        return None;
    }
    DOTTED_BUILTINS.iter().find(|d| d.len() == word.len() && d.replace('.', "_") == word).copied()
}

/// How a built-in name is written in a program, a message or the reference: `date.add` is `date_add`.
pub fn spelled(name: &str) -> String {
    if DOTTED_BUILTINS.contains(&name) {
        name.replace('.', "_")
    } else {
        name.to_string()
    }
}

/// A sentence with every canonical built-in name in it written the way a program writes it.
pub fn respell_text(s: &str) -> String {
    let mut out = s.to_string();
    for d in DOTTED_BUILTINS {
        if out.contains(d) {
            out = out.replace(d, &d.replace('.', "_"));
        }
    }
    out
}

/// The names that keep a dot because the dot says "a member of" (`session.user`).
pub fn dot_allowed(name: &str) -> bool {
    NAMED_VALUES.iter().any(|(n, _)| *n == name)
}

/// The keyword options of `format` (after the value and the optional named format or pattern).
pub const FORMAT_OPTIONS: &[&str] = &["decimals", "width", "align", "fill", "thousands", "negative", "currency", "currency_display", "locale"];

/// The keyword options of `parse` (after the text, the kind and the optional format): the locale it reads in and the currency
/// in force for reading money (LC-A, L6, M6).
pub const PARSE_OPTIONS: &[&str] = &["locale", "currency"];

/// Is `p` a readable date or time pattern (`yyyy-mm-dd`, `dd/mm/yyyy hh:mm`) rather than a name or plain text?
pub fn is_format_pattern(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    ["yy", "mm", "dd", "hh", "mi", "ss"].iter().any(|t| l.contains(t))
}

/// The named values that are read without brackets: `session.user` and the rest.
pub const NAMED_VALUES: &[(&str, &str)] = &[
    ("session.user", "the name of the signed-in user"),
    ("session.database", "the name of the database the run is on"),
    ("session.language", "the language of the session (en)"),
    ("session.locale", "the locale of the person the run is for when it has a table, else the system's formats.locale (pass it to format or parse as locale = to use it)"),
];

/// `@` variables that have a named form now, with the text that replaces them (`wmv basic convert` writes it).
pub const AT_REPLACEMENTS: &[(&str, &str)] = &[
    ("fm", "fm"),
    ("vm", "vm"),
    ("sm", "sm"),
    ("tm", "tm"),
    ("date", "today()"),
    ("time", "time()"),
    ("day", "day(today())"),
    ("month", "month(today())"),
    ("year4", "year(today())"),
    ("year", "mod(year(today()), 100)"),
    ("logname", "session.user"),
    ("who", "session.user"),
    // names stage 4: the caught error is a value the `catch` names
    ("exception", "err.code"),
    ("exception.data", "err.message"),
    // batch 2c: the booleans are constants of the language
    ("true", "true"),
    ("false", "false"),
];

/// The `@` variables a program may still read (set by the machine, no named form yet); every other `@` name is an error.
/// The writable ones are gone: a program keeps its own variable instead.
pub const AT_WRITABLE_GONE: &[&str] = &["ans", "date", "time", "id", "record", "file.name", "selected", "user.return.code", "trigger.return.code", "user0", "user1", "user2", "user3", "user4", "pstat"];

/// Type names the old spellings are replaced by (batch 2b: one vocabulary, the catalog's).
pub const OLD_TYPE_NAMES: &[(&str, &str)] = &[("string", "text"), ("decimal", "number"), ("list", "json")];

/// What a named format applies to (`format` / `parse`): the formats of the English locale are data in the machine; the
/// names are checked here at compile time.  `(name, kind, meaning)`.
pub const NAMED_FORMATS: &[(&str, &str, &str)] = &[
    ("date.short", "date", "11/23/2026"),
    ("date.long", "date", "November 23, 2026"),
    ("date.iso", "date", "2026-11-23"),
    ("time.short", "time", "3:05 PM"),
    ("time.iso", "time", "15:05:00"),
    ("datetime.short", "datetime", "11/23/2026 3:05 PM"),
    ("datetime.iso", "datetime", "2026-11-23T15:05:00"),
    ("money", "number", "$1,234.50"),
    ("number", "number", "1,234.5"),
    ("percent", "number", "25%"),
];

/// The kinds `parse(text, kind)` converts to (`number(n)` carries its places).
pub const PARSE_KINDS: &[&str] = &["text", "number", "integer", "date", "time", "datetime", "boolean", "json"];

/// Statements that parse but stop the run with `sys.feature.not_yet_available` when reached: everything
/// a printer, a real terminal, an operating-system helper, a socket or the mail relay would do.
pub const NOT_YET_STATEMENTS: &[&str] = &[
    "printer", "break", "como", "setpu", "getpu", "printer.setting", "set.break.handler", "remove.break.handler", "inputtrap", "inputnull", "inputerr",
    "keyedit", "keyexit", "keytrap", "save.screen", "restore.screen", "casing", "setnls", "set.timezone", "mark.mapping", "csv.mode", "set.trigger", "phantom",
    "accept.socket.connection", "bindkey", "close.socket", "create", "create.file", "create.server.socket", "disinherit", "find", "findstr", "flush", "get",
    "getlistv", "inherit", "inputfield", "movelist", "nobuf", "openpath", "open.socket", "opentemp", "os.execute", "readblk", "readcsv", "readjson",
    "read.socket", "screen", "seek", "selectindex", "selectleft", "selectright", "select.socket", "send", "sendmail", "set.exit.status", "status", "timeout",
    "writecsv", "writejson", "writelist", "write.socket", "execute",
];

/// Why a statement that parses does not run yet, and what to do meanwhile (`describe` carries it as `reason`).
pub fn not_yet_reason(name: &str) -> &'static str {
    match name {
        "execute" => "no program run by the server or `wmv basic run` has a command processor yet: EXECUTE answers sys.feature.not_yet_available there (only `wmv basic test` runs it, against stubs). Use a saved query through the API, or read the file with a loop meanwhile",
        _ => "the statement is recognised but does not run yet: it answers sys.feature.not_yet_available",
    }
}

/// The kind of a statement for `describe`: `removed`, `not_yet_available` or `runs`.
pub fn statement_status(name: &str) -> &'static str {
    if REMOVED_STATEMENTS.iter().any(|(n, _)| *n == name) || verb(name).is_some_and(|v| v.removed()) {
        "removed"
    } else if NOT_YET_STATEMENTS.contains(&name) {
        "not_yet_available"
    } else {
        "runs"
    }
}

/// Function names removed in batch 2a with what replaces each (the checker names it; the converter rewrites where it can).
pub const REMOVED_FUNCTIONS_2A: &[(&str, &str)] = &[
    ("minimum", "min"),
    ("maximum", "max"),
    ("length", "len"),
    ("jsonparse", "jparse"),
    ("getenv", "env"),
    ("div", "a / b for an exact quotient, idiv(a, b) for the whole part"),
    ("pwr", "the ** operator (a ** b)"),
    ("change", "replace(s, old, new)"),
    ("swap", "replace(s, old, new)"),
    ("sortl", "sort(list, order) with a named order ('code' ...)"),
    ("sorts", "sort(list, order) with a named order ('text' ...)"),
    ("dsort", "sort(list, order) with a named descending order ('text.desc' ...)"),
    ("extract", "the <f, v, s> form: s<f, v, s>"),
    ("locate", "find(list, value) or insert.sorted(list, value)"),
    ("fmt", "format(x, decimals = 2, width = 10, align = 'right') (the options replace the mask string)"),
    ("oconv", "format(value, 'date.short') and the named formats (a MCU / MCL code is upcase / downcase)"),
    ("iconv", "parse(text, 'date') and the named kinds"),
    // batch 2c: one remainder function
    ("rem", "mod(a, b) (the one remainder function: the result takes the sign of the divisor, mod(-7, 3) is 2)"),
    // names stage 2 part B: the old date and test functions are words and member names now
    ("date.add", "add_days(date, n) or add_months(date, n)"),
    ("date.diff", "days_between(a, b)"),
    ("date.format", "format(date, 'yyyy-mm-dd') (a named format or a pattern)"),
    ("is.invalid", "`x is invalid`"),
    ("is.empty", "`x is empty`"),
    ("exists", "has(file, id)"),
];

/// The built-in functions that run (the compiler's table of built-ins without the removed names); a name in
/// [`FUNCTIONS`] and not here raises `sys.feature.not_yet_available` or is unknown to the machine.
pub const FUNCTIONS_RUN: &[&str] = &[
    "abs", "abss", "adds", "alpha", "ands", "assigned", "bitand", "bitor", "bitxor", "bytelen", "caught", "ceil", "char", "compare", "convert", "cos", "count",
    "date", "date.add", "date.diff", "day.number", "dcount", "del", "downcase", "dquote", "exp", "field", "fieldstore", "fix", "floor", "format", "parse", "fold", "frac",
    "is.invalid", "original", "occurrences", "is.empty", "is.null",
    "glen", "ges", "gts", "ifs", "index", "inmat", "ins", "int", "iso.date", "len", "lens", "ln", "lower", "les", "lts", "mod", "mods", "negs", "eqs",
    "nes", "not", "nots", "now", "num", "ors", "quote", "raise", "recordlocked", "replace", "replace.at", "right", "left", "mid", "rnd", "round",
    "selectinfo", "seq", "sin", "soundex", "space", "spaces", "sqrt", "squote", "status", "str", "strs", "subs", "sum", "swapcase", "nfc", "tan", "atan", "time",
    "eq", "ne", "lt", "gt", "le", "ge",
    "timedate", "today", "trim", "trimb", "trimf", "trims", "unassigned", "upcase", "vartype", "divs", "matches", "catalogued", "fmts", "system", "idiv",
    "max", "min", "arg.present", "split", "join", "starts.with", "ends.with", "clamp", "coalesce", "add.months", "year", "month", "day",
    "weekday", "date.format", "keys", "has", "collection", "jparse", "list", "find", "insert.sorted", "insert.at", "sort", "env",
    "read", "read_or_new", "new", "add_days", "days_between", "fields", "partner",
];

/// The kind of a function for `describe`: `removed`, `not_yet_available` or `runs`.
pub fn function_status(name: &str) -> &'static str {
    if REMOVED_FUNCTIONS_2A.iter().any(|(n, _)| *n == name) || REMOVED_FUNCTIONS.iter().any(|(n, _)| *n == name) {
        "removed"
    } else if FUNCTIONS_RUN.contains(&name) {
        "runs"
    } else {
        "not_yet_available"
    }
}

pub fn verb(name: &str) -> Option<&'static Verb> {
    VERBS.iter().find(|v| v.name == name)
}

/// Statements the structured parser handles itself.
pub const STRUCTURED: &[(&str, &str)] = &[
    ("begin case", "BEGIN CASE ... CASE expr ... END CASE"),
    ("begin case value", "BEGIN CASE expr ... CASE 1 TO 4, 7 ... CASE IS > 100 ... CASE 'A', 'B' ... CASE ELSE ... END CASE (value cases; the bare form above has boolean cases)"),
    ("loop", "LOOP ... WHILE/UNTIL cond ... REPEAT"),
    ("for", "FOR v = a TO b STEP s ... NEXT v; FOR EACH v IN s ... NEXT v"),
    ("for each pairs", "FOR EACH key, value IN collection ... NEXT value (a collection gives its names and values, a list its positions and items)"),
    ("for each data", "for each order in orders [where CONDITION] [by KEY [desc], ...] ... next order (the rows of a file in id order; `where` is the condition language with the program's variables and the loop's record, `by` orders the rows); for each line in order.lines, for each tag in order.tags (the row, the item)"),
    ("rows filter", "count(line in order.lines where C), ids = select(order in orders where C): NAME in COLLECTION where FILTER (the filter shape; count of none is 0)"),
    ("rows value", "sum(line.qty * line.price for line in order.lines [where C]), any(...), every(...), no(...): EXPR for NAME in COLLECTION [where FILTER] (the value shape; every over no rows is false, any false, no true, sum 0)"),
    ("quantifier", "any order.tags = 'red', every order.lines.qty > 0, no order.lines.shipped = false: a prefix word on ONE comparison of a list or a column"),
    ("like", "x like 'A%' (% any run, _ one character), x matches regex 'a+', each with not before the word; starts_with(x, 'A') is not a pattern"),
    ("exit for", "EXIT FOR [v] / EXIT LOOP / CONTINUE FOR [v] / CONTINUE LOOP: leave or continue the nearest loop of that kind (FOR v: the loop whose control variable is v)"),
    ("try", "try ... catch 'record.missing' as err ... end try (err.code, err.message, err.field, err.line; throw 'shop.oops', 'message')"),
    ("try finally", "try ... catch ['code'] [as err] ... finally ... end try (a bare catch takes the registry's codes and value.*, never sys.*; catch 'sys.*' as err names the program's own mistakes; finally runs on every way out of the block)"),
    ("routine", "function NAME(a, byref b, c = 1) as TYPE ... return v ... end function / subroutine NAME(...) ... end subroutine / safe function: locals by default, shared NAME reaches the program's variables"),
    ("shared", "shared a, b: at the top of a routine, the program's or module's variables the routine reads and writes (every other name a routine assigns is its own)"),
    ("local", "LOCAL a, b = 0, c AS INTEGER, d AS DECIMAL(2) (names private to the routine; AS: INTEGER STRING DECIMAL(n) DATE TIME BOOLEAN JSON)"),
    ("enum", "ENUM name ... END ENUM: members (A, B = 10, C), used as name.MEMBER; compile-time constants"),
    ("const", "CONST name = constant-expression (assigning it is a compile error)"),
    ("add", "ADD list, value: append to a LIST (a variable holding a list)"),
    ("interpolation", "$'text {expr} text' or $\"...\": text with expressions inside braces, {{ and }} for literal braces; compiled to concatenation"),
    ("collection literal", "{ key: value, ... } and [a, b, c]: JSON-backed collections and lists; read cfg.key, c{'key'}, KEYS(c), HAS(c, 'key'), COUNT(c) (collection { ... } and LIST(a, b) are gone: B0252)"),
    ("parameter marks", "subroutine s(a, BYREF b, c = default, d AS INTEGER): an argument goes by value (the callee owns a copy); BYREF an alias (the caller passes a variable); defaults are constants; CALL s(1, d = 5) names an argument (name = expr in an argument list is always a name; a comparison goes in brackets)"),
    ("begin transaction", "BEGIN TRANSACTION ... COMMIT / ROLLBACK ... END TRANSACTION"),
    ("common", "COMMON /name/ vars SESSION|RUN"),
    ("program", "PROGRAM name"),
    ("subroutine", "SUBROUTINE name(params) [VAR.ARGS] [API]"),
    ("function", "FUNCTION name(params) [VAR.ARGS]"),
    ("test", "TEST name"),
    ("class", "CLASS name [INHERITS ...] ... END"),
    ("local subroutine", "LOCAL SUBROUTINE name(args) ... END"),
    ("local function", "LOCAL FUNCTION name(args) ... END"),
    ("public subroutine", "PUBLIC SUBROUTINE ... END (class member)"),
    ("public function", "PUBLIC FUNCTION ... END (class member)"),
    ("get", "GET name ... END (class property)"),
    ("set", "SET name(value) ... END (class property)"),
    ("create.object", "CREATE.OBJECT ... END"),
    ("destroy.object", "DESTROY.OBJECT ... END"),
];

/// The clause words (statement tails) the parser reads.
pub const CLAUSES: &[(&str, &str)] = &[
    ("then", "taken when the statement succeeds; a block is closed by END"),
    ("else", "taken for the expected failure (not found, end of file); also the out-of-range branch of ON ... GOTO"),
    ("locked", "taken when another session holds a conflicting lock"),
    ("on error", "taken for a hard failure instead of stopping the program"),
];

/// (spelling, meaning, precedence level).
pub const OPERATORS: &[(&str, &str, u8)] = &[
    ("-", "unary minus (binds to the item: -2**2 is 4)", 0),
    ("+", "unary plus", 0),
    ("**", "power, left to right (2**3**2 is 64)", 1),
    ("*", "multiply", 2),
    ("/", "real division (idiv(a, b) is the whole part)", 2),
    ("+", "add", 3),
    ("-", "subtract", 3),
    (":", "concatenate", 5),
    ("= <> < > <= >=", "comparison", 6),
    ("matches", "pattern match", 6),
    ("between ... and ...", "a between low and high, both ends included; not between", 6),
    ("in (a, b, c)", "equal to any one of a list, a list value or a dynamic array; not in", 6),
    ("and or", "logical, equal precedence, left to right; the right side is only worked out when it can change the answer", 7),
];

/// The operators and spellings removed in batch 2a, with the one spelling that replaces each.
pub const REMOVED_OPERATORS: &[(&str, &str)] = &[
    ("EQ", "="),
    ("NE # ><", "<>"),
    ("LT", "<"),
    ("GT", ">"),
    ("#> #<", "<= >= (not greater, not less)"),
    ("LE =<", "<="),
    ("GE =>", ">="),
    ("& (as AND)", "and"),
    ("! (as OR)", "or"),
    ("ANDALSO", "and"),
    ("ORELSE", "or"),
    ("MATCH", "matches"),
    ("CAT", ":"),
    ("~=", "upcase(a) = upcase(b)"),
    ("^", "**"),
    ("x 'R2' (a format after a value)", "format(x, decimals = 2)"),
    ("// (integer division)", "idiv(a, b); // starts a comment now"),
];

pub const DIRECTIVES: &[(&str, &str)] = &[
    ("include", "insert another source record"),
    ("catalog", "catalogue the program after a clean compile"),
    ("define", "compile-time name with a value"),
    ("ifdef", "conditional compilation"),
    ("ifndef", "conditional compilation"),
    ("else", "conditional compilation"),
    ("endif", "conditional compilation"),
    ("mode", "compile modes"),
    ("dict", "allow {field} references through a dictionary"),
    ("sdcall", "mark callable by a client"),
    ("page", "listing control"),
    ("list", "listing control"),
    ("no.symbols", "object table control"),
    ("no.xref", "object table control"),
    ("legacy.forms", "REMOVED: converted stored forms to day numbers and scaled integers"),
    // removed in WebMV, kept in the table so the parser and checker can name them
    ("execute", "REMOVED: ran a command at compile time"),
    ("nocase.strings", "REMOVED: case-blind comparisons"),
    ("debug", "REMOVED: debugging objects"),
    ("internal", "REMOVED: system programs only"),
    ("flags", "REMOVED: system programs only"),
    ("recursive", "REMOVED: system programs only"),
    ("explist", "REMOVED: system programs only"),
];

/// `@name` variables.  The second field is true when a program may assign to it.
pub const AT_VARS: &[(&str, bool)] = &[
    ("fm", false), ("vm", false), ("sm", false), ("tm", false), ("im", false), ("true", false), ("false", false),
    ("sdsys", false), ("userno", false), ("day", false), ("month", false), ("year", false), ("year4", false),
    ("lptrwide", false), ("lptrhigh", false), ("level", false),
    ("transaction.id", false), ("transaction.level", false), ("ip.addr", false),
    ("hostname", false), ("uid", false), ("gid", false), ("line", false), ("build.time", false),
    ("exception", false), ("exception.data", false), ("exception.origin", false), ("exception.stack", false),
    ("seqno", false), ("abort.code", false), ("abort.message", false), ("ans", true), ("command", false),
    ("command.stack", false), ("sentence", false), ("parasentence", false), ("date", true), ("time", true),
    ("id", true), ("record", true), ("file.name", true), ("nd", false), ("ni", false), ("ns", false),
    ("nv", false), ("bpv", false), ("lpv", false), ("ds", false), ("conv", false), ("option", false),
    ("itype.mode", false), ("logname", false), ("who", false), ("path", false),
    ("selected", true), ("system.return.code", false), ("user.return.code", true), ("trigger.return.code", true),
    ("user0", true), ("user1", true), ("user2", true), ("user3", true), ("user4", true), ("pstat", true),
    ("sys0", false), ("voc", false),
];

/// The `@` names of the terminal (W0, no terminal applications): each is the compile error B0276.
pub const TERMINAL_AT: &[&str] = &["crtwide", "crthigh", "term.type", "tty", "data.pending", "sys.bell"];

/// The functions of the terminal (W0): each call is the compile error B0276.
pub const TERMINAL_FUNCTIONS: &[&str] = &["keyin", "keyinc", "keyinr", "keyready", "keycode", "terminfo", "bindkey"];

/// The statements of the terminal (W0): each is the compile error B0276.
pub const TERMINAL_STATEMENTS: &[&str] = &[
    "input", "inputif", "inputfield", "inputnull", "inputtrap", "inputerr", "clearinput", "data", "cleardata", "prompt", "keyedit", "keyexit", "keytrap",
    "bindkey", "screen", "save.screen", "restore.screen", "echo", "break", "set.break.handler", "remove.break.handler",
];

/// `@` names removed from SD (a compile error).
pub const AT_REMOVED: &[&str] = &["am", "svm", "user", "user.no", "filename", "pib", "sib", "pob", "sob"];

/// Built-in function names (a fixed table; any other name followed by `(` is a matrix reference).
pub const FUNCTIONS: &[&str] = &[
    "abs", "abss", "addrs", "adds", "alpha", "ands", "arg.count", "arg.present", "ascii", "assigned", "bitand", "bitnot",
    "bitor", "bitreset", "bitset", "bittest", "bitxor", "bytelen", "caught", "catalogued", "ccall", "change", "char", "chars",
    "checksum", "col1", "col2", "collection", "compare", "convert", "cos", "count", "counts", "csvbuild", "csvparse", "date",
    "date.add", "date.diff", "day.number", "dcount", "del", "digest", "disabled", "div", "divs", "downcase", "dquote", "ebcdic",
    "element.exists", "enumerate", "env", "epoch", "eq", "eqs", "exchange", "exp", "extract", "field", "fieldstore", "file.status", "fileinfo",
    "find", "findstr", "fmt", "fmts", "fold", "fold.dcount", "formcsv", "ge", "ges", "getenv", "glen", "groupstore", "gt", "gts",
    "iconv", "iconvs", "idiv", "ifs", "index", "ins", "int", "inmat", "iso.date", "jboolean", "jbuild", "jmerge", "jnull", "jparse", "jpatch", "jpath", "jtype",
    "jvalidate", "le", "len", "lens", "ln", "locate", "lower", "lt", "lts", "mat",
    "matches", "maximum", "minimum", "mod", "mods", "mvdate", "mvdate.time", "mvepoch", "mvtime", "ne", "nes", "negs", "nfc", "nfd",
    "not", "nots", "now", "num", "nums", "objinfo", "object", "ocons", "oconv", "oconvs", "ors", "ospath", "pwr", "quote", "raise", "rdiv", "regex",
    "recordlocked", "remove", "rem", "reuse", "right", "rnd", "round", "seq", "seqs", "selectinfo", "setrem", "sentence", "sin", "sleep",
    "soundex", "space", "spaces", "splice", "sqrt", "squote", "ssub", "status", "str", "strs", "subs", "substrings", "sum", "sumall", "swap",
    "swapcase", "system", "tan", "time", "timedate", "timeout", "today", "trim", "trimb", "trimf", "trimm", "trims", "unassigned",
    "upcase", "vartype", "vocpath", "xlate", "xml", "xparse", "xbuild", "xpath", "mapmul", "frac", "fix", "ischar", "length", "ldiv", "bshift",
    "bxor", "ceil", "floor", "atan", "asin", "acos", "base64", "urlencode", "htmlescape", "fcontrol", "getrem", "gettime", "pyrun", "sortl", "sort", "sorts",
    "getx", "timing", "dir", "mvdatefmt", "crop", "dcounts", "dsort", "fieldinfo", "jsonparse", "objinfo", "py_initialize", "py_runstring", "py_runfile",
    "accept.socket.connection", "read.socket", "write.socket", "close.socket", "sdpyobj", "execute", "formlist", "getlist", "readnext", "sendmail", "spoolerinfo",
    // the first batch of enhancements (text, dates, collections)
    "split", "join", "starts.with", "ends.with", "replace", "min", "max", "clamp", "coalesce", "add.months", "year", "month", "day", "weekday",
    "date.format", "list", "keys", "has",
    // batch 2a: one name for each thing
    "left", "mid", "insert.sorted", "insert.at", "replace.at",
    // batch 2b: named formats and Invalid values
    "format", "parse", "is.invalid", "original",
    // batch 2c: counting elements and occurrences, the empty and null tests
    "occurrences", "is.empty", "is.null",
    // names stage 2: records by name, dates by name; stage 5: the fields of a file computed by name; round C-SK: the partner of a same-key set
    "read", "read_or_new", "new", "add_days", "days_between", "fields", "partner",
];

/// Functions SD refuses outside system programs (the compiler's disguised "matrix" error); WebMV names them.
pub const RESTRICTED_FUNCTIONS: &[&str] = &["kernel", "option", "pterm", "testlock", "getlocks"];

/// Functions removed in WebMV, with the replacement the diagnostic names.
pub const REMOVED_FUNCTIONS: &[(&str, &str)] = &[
    ("ttyget", "WebMV has no terminal, so there are no terminal modes; there is no replacement"),
    ("keyin", "a form for a person's answer (B0276)"),
    ("keyinc", "a form for a person's answer (B0276)"),
    ("keyinr", "a form for a person's answer (B0276)"),
    ("keyready", "a form for a person's answer (B0276)"),
    ("keycode", "a form for a person's answer (B0276)"),
    ("terminfo", "nothing: WebMV has no terminal (B0276)"),
    ("bindkey", "a form for a person's answer (B0276)"),
    ("debugging","the debugging objects are removed; use `wmv basic test` and the structured run-time errors"),
];

/// Types allowed on an API subroutine signature.
pub const API_TYPES: &[&str] = &["text", "number", "integer", "boolean", "date", "time", "datetime", "json"];

/// Types of a `LOCAL` variable or a parameter: the catalog's own (`AS NUMBER(n)` carries its scale).  One vocabulary
/// for typed locals, parameters and API subroutines (batch 2b).
pub const LOCAL_TYPES: &[&str] = &["text", "number", "integer", "date", "time", "datetime", "boolean", "json"];

/// The type name and scale of a local type as written (`decimal(2)` is `("decimal", Some(2))`); None when malformed.
pub fn split_local_type(t: &str) -> Option<(&str, Option<u8>)> {
    match t.split_once('(') {
        None => Some((t, None)),
        Some((n, rest)) => {
            let s = rest.strip_suffix(')')?;
            Some((n, Some(s.parse::<u8>().ok()?)))
        }
    }
}

/// Functions that return a dynamic array element by element (the `*S` family and relatives): used by
/// the array-times-scalar lint.
pub const ARRAY_FUNCTIONS: &[&str] = &[
    "abss", "adds", "ands", "counts", "divs", "eqs", "fmts", "ges", "gts", "ifs", "iconvs", "lens", "les", "lts", "mods", "negs", "nes", "nots",
    "nums", "oconvs", "ors", "seqs", "spaces", "strs", "subs", "trims", "catsx", "extract", "raise", "lower", "reuse", "fold", "sorts",
];

/// The words of the BASIC language that cannot be a FIELD name (names table rows 72-73; `id` is refused apart).
pub const RESERVED_FIELD_LANGUAGE: &[&str] = &["if", "end", "where", "any", "every", "no", "by", "to", "in", "is", "for"];

/// The first words of WebMV's own error codes (the registry's families and `sys`): a program's `throw` may not begin with one, so it cannot
/// forge `permission.denied` or `record.missing` (names table rows 161-162).
pub const RESERVED_ERROR_FAMILIES: &[&str] = &[
    "sys", "record", "field", "file", "permission", "value", "collection", "name", "query", "format", "formula", "auth", "bulk", "approval", "ai", "table", "report", "lock",
    "form", "app", "restore", "deploy", "call", "user", "deployment", "job", "backup", "route", "oauth", "catalog", "token", "server", "request", "mcp", "precondition",
    "settings", "throw",
];

/// The words that cannot be a FILE name besides the field words: the type words and the built-in objects (row 74).
pub const RESERVED_FILE_LANGUAGE: &[&str] =
    &["date", "text", "number", "integer", "time", "datetime", "boolean", "json", "file", "session", "term", "form", "catalog"];

/// The names a program, a module or a formula file cannot have (row 76): the built-in objects and the statement words.
pub const RESERVED_PROGRAM_NAMES: &[&str] = &[
    "session", "term", "form", "catalog", "if", "for", "each", "next", "loop", "repeat", "return", "function", "subroutine", "safe", "formula", "end",
    "transaction", "rollback", "try", "catch", "throw", "write", "delete", "add", "remove", "use", "shared", "local", "byref", "const", "enum", "print",
    "execute", "any", "every", "no", "by", "to", "in", "is", "where",
];
