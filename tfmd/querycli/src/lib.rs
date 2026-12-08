// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv query DB "sentence"` and `wmv catalog ...` (define, field, ref, index, check,
//! show ...): the administrator's command line to the same engine the API serves. The command
//! line sees every file; encrypted fields it has no key for are shown masked.

use catalog::jx;
use catalog::Catalog;
use db::master;
use db::{Database, Paths};
use query::{Engine, Host, Input, Params, RunCtx};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use text::json::{self, Json};

/// Who audit entries name; "local administration, uid N" when the running server carries the command out.
fn actor() -> String {
    oslayer::capture::actor("wmv (command line)")
}
const DEFAULT_DATA_DIR: &str = "/var/lib/wmv";

/// A catalog change from the command line, through the SAME guard as the API's (`POST /dbs/{db}/catalog/changes`): what would break the
/// LIVE deployment (a form, a query, a report, a dashboard that uses a field or a formula) is refused whole - `catalog.breaks_live`,
/// naming everything it would break - and nothing is changed.
fn apply_guarded(database: &Database, change: &Json) -> std::result::Result<Json, String> {
    let cat = database.catalog();
    let reg = programs::deploy::Registry::new(cat.scope);
    let guard = |before: &catalog::State, after: &catalog::State| -> std::result::Result<(), String> {
        let live = reg.current_at(database, before).map_err(|e| format!("[{{\"by\":\"deployment\",\"what\":{:?}}}]", e))?;
        if live.version == 0 || (live.files.is_empty() && live.frozen.is_none()) {
            return Ok(());
        }
        let broken = studio::check::breaks_live(&live.files, live.frozen.as_deref(), before, after);
        if broken.is_empty() {
            Ok(())
        } else {
            Err(Json::Arr(broken.iter().map(|x| x.to_json()).collect()).to_text())
        }
    };
    // DF-55 (H8): the live programs before, and after (the registry compiles against the state it is given); each one newly warned or
    // held is logged - name, code and line, never the catalog's names - and listed in the JSON answer as the API lists it
    let before = reg.current_at(database, &cat.state()).ok();
    match cat.apply_guarded(&actor(), "local", change, Some(&guard)) {
        Ok(mut r) => {
            let hit = match (&before, reg.current_at(database, &cat.state())) {
                (Some(b), Ok(a)) => programs::deploy::newly_affected(b, &a),
                _ => Vec::new(),
            };
            for p in &hit {
                oslayer::errln!("wmv catalog: the program {} {} ({} at line {})", p.name, if p.held { "is now held and does not run" } else { "runs with a warning" }, p.code, p.line);
            }
            if let Json::Obj(m) = &mut r {
                m.push(("catalog_version".to_string(), Json::Num(cat.state().version.to_string())));
                let items: Vec<Json> = hit
                    .iter()
                    .map(|p| Json::Obj(vec![("name".to_string(), Json::Str(p.name.clone())), ("code".to_string(), Json::Str(p.code.clone())), ("line".to_string(), Json::Num(p.line.to_string())), ("held".to_string(), Json::Bool(p.held))]))
                    .collect();
                m.push(("affected_programs".to_string(), Json::Arr(items)));
            }
            Ok(r)
        }
        Err(catalog::Error::Refused(m)) => Err(format!("catalog.breaks_live: the change would break the live deployment and nothing was changed: {}", m)),
        Err(e) => Err(e.to_string()),
    }
}

const QUERY_USAGE: &str = "Usage:
  wmv query run SENTENCE --db DB [--format text|json] [--as csv|text|json] [--width N] [--view iso|raw] [--param NAME=TEXT]... [--param-json NAME=JSON]...
                                  [--tree FILE] [--explain] [--no-index] [--data-dir DIR] [--key-file FILE]
  wmv query convert SENTENCE [--db DB]
  wmv query convert FILE... [--db DB] [--write] [--format text|json]
DB is a database name in the data directory or the path of a database file.
--format is the form of the answer (text as delivered, json as the API's); --as names the document a run produces (csv).
convert rewrites sentences written before the interface step (WITH, ->, SORT, BY.DSND, SAMPLE, IN (...), rel->(...)) into the new
words (WHERE, the dot, LIST, BY k DESC, LIMIT, IN [...], any(... for x in rel)), and nothing else; a sentence already in the new
words comes back byte for byte. With --db it also finds lists and group columns. FILE is a saved query (queries/NAME.query.json): its
sentence and its tree's members are rewritten; without --write the files are not touched.
Parameters (:name in the sentence) are values, never part of the text. --tree runs a JSON query tree
from FILE instead of a sentence; --explain shows the plan; --no-index runs it without indexes.\nWhile wmv serve is running this goes to it (as root or the wmv user, through its administration socket); with it stopped it works on the files.";

const CATALOG_USAGE: &str = "Usage:
  wmv catalog show [FILE] --db DB [--format json|text]
  wmv catalog define FILE --db DB [--description TEXT]
  wmv catalog field FILE NAME --db DB [--type TYPE] [--pos N] [--shape single|multi|multi2] [--list] [--group NAME]
                     [--heading TEXT] [--description TEXT] [--unique] [--required] [--indexed] [--ci] [--natural]
                     [--allowed a,b,c] [--regex PATTERN] [--encrypted] [--no-build]
                                                              (a field is defined by its name: it is given the next position that was
                                                               never used; --pos names one when the data already has a layout; --list
                                                               makes it a list field)
  wmv catalog ref FILE NAME TARGET-FILE --db DB --reverse NAME [--pos N] [--shape multi] [--group NAME] [--key FIELD[,FIELD]] [--via FIELD]
  wmv catalog index FILE FIELD [on|off] --db DB [--no-build]  |  build-index FILE FIELD --db DB
  wmv catalog verify-indexes [FILE] --db DB                  (compares every index with a scan; exit 1 on any difference)
  wmv catalog check FILE --db DB [--format json|text]        (exit 1 when any value does not fit)
  wmv catalog check --health [FILE] --db DB [--format json|text]  (the data health, counts and no values: per group the rows and bytes a record
                                                               holds, its growth, stale writes and level; per field the values that do not fit)
  wmv catalog checked FILE FIELD on|off --db DB              (turns enforcement at commit on or off)
  wmv catalog natural FILE FIELD on|off --db DB              (a text field's every order, and its index, compare digit runs by value: file2 before
                                                               file10; the field's index is rebuilt at once and the line says so; never the default)
  wmv catalog currency FILE FIELD CODE --db DB               (a number field shows as money in that ISO 4217 currency wherever a person sees it; display only -
                                                               the stored values and every JSON answer stay canonical)
  wmv catalog currency FILE FIELD --field CUR --db DB        (or in the currency each record's text field CUR holds)
  wmv catalog currency FILE FIELD --none --db DB             (clears both)
  wmv catalog computed FILE NAME --db DB --formula TEXT [--type TYPE] [--group G] [--stored] [--heavy] [--pos N] [--indexed] [--approve]
                                                              (defines a computed field, or changes the formula of one; the formula is one
                                                               expression or a body ending in `return`, read first: a mistake, and
                                                               anything that is not safe, is refused naming it; --group makes a row
                                                               formula (one answer per row of the group), --heavy marks one that needs
                                                               more than 32 MiB of values (it then takes a heavy slot), --approve clears `needs review` of an imported one)
  wmv catalog suggest [FILE] --db DB [--format json|text]    (relationships and same-key sets the data suggests, with match rates; applies nothing)
  wmv catalog same-key SET FILE[.FIELD] [--as NAME] FILE[.FIELD] [--as NAME] ... --db DB   (files whose records correspond one to one; each
                                                               joins by its id or by a unique FIELD; reached from each other with the dot)
  wmv catalog same-key SET --drop [MEMBER] --db DB            (drops the set, or one member of it)
  wmv catalog retype FILE FIELD TYPE --db DB [--apply]       (reports the values that would become invalid first)
  wmv catalog drop FILE FIELD --db DB                        (drops a field from the description; the stored values stay in the record, its position is never
                                                               given again, a computed field, column list or ref that reads it must go first; audited)
  wmv catalog rename-id FILE OLD NEW --db DB                 (updates every checked ref in one transaction)
  wmv catalog timezone ZONE --db DB                          (UTC, +HH:MM or -HH:MM)
Types: text number number(N) integer date time datetime boolean binary ref.
Every subcommand takes --db DB [--data-dir DIR] [--key-file FILE]. A usage error exits 2, a refusal 1.\nWhile wmv serve is running this goes to it (as root or the wmv user, through its administration socket); with it stopped it works on the files.";

struct Args {
    pos: Vec<String>,
    opts: HashMap<String, Vec<String>>,
    flags: HashSet<String>,
}

impl Args {
    fn parse(raw: &[Vec<u8>], values: &[&str], flags: &[&str]) -> Result<Args, String> {
        let mut a = Args { pos: Vec::new(), opts: HashMap::new(), flags: HashSet::new() };
        let mut it = raw.iter().map(|b| String::from_utf8_lossy(b).into_owned());
        while let Some(x) = it.next() {
            if let Some(name) = x.strip_prefix("--") {
                if flags.contains(&name) {
                    a.flags.insert(name.to_string());
                } else if values.contains(&name) {
                    let v = it.next().ok_or_else(|| format!("--{} needs a value", name))?;
                    a.opts.entry(name.to_string()).or_default().push(v);
                } else if name == "json" {
                    return Err("--json is retired: use --format json".to_string());
                } else if name == "key" && values.contains(&"via") {
                    return Err(format!("unknown option --{}", name));
                } else {
                    return Err(format!("unknown option --{}", name));
                }
            } else {
                a.pos.push(x);
            }
        }
        Ok(a)
    }
    fn opt(&self, n: &str) -> Option<&str> {
        self.opts.get(n).and_then(|v| v.last()).map(String::as_str)
    }
    fn all(&self, n: &str) -> Vec<&str> {
        self.opts.get(n).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default()
    }
    fn flag(&self, n: &str) -> bool {
        self.flags.contains(n)
    }
}

/// A well-formed command the system refuses: exit 1.
fn fail(tool: &str, msg: &str) -> i32 {
    oslayer::errln!("wmv {}: {}", tool, msg);
    1
}

/// A command that is not one (an unknown word or flag, a missing argument, an old form): exit 2.
fn usage_fail(tool: &str, msg: &str) -> i32 {
    oslayer::errln!("wmv {}: {}", tool, msg);
    2
}

/// The answer's form: `--format text|json`, text as delivered.
fn answer_format(a: &Args, tool: &str) -> Result<bool, i32> {
    match a.opt("format") {
        None | Some("text") => Ok(false),
        Some("json") => Ok(true),
        Some(other) => Err(usage_fail(tool, &format!("--format is text or json, not {} (a document a command makes is --as KIND)", other))),
    }
}

/// `--db DB`, required: the old positional form is refused naming it.
fn db_arg<'a>(a: &'a Args, tool: &str, usage: &str) -> Result<&'a str, i32> {
    match a.opt("db") {
        Some(d) => Ok(d),
        None => Err(usage_fail(tool, &format!("name the database with --db DB (the database is no longer a positional word)\n{}", usage))),
    }
}

fn open(arg: &str, a: &Args) -> Result<Database, String> {
    let dir = PathBuf::from(a.opt("data-dir").unwrap_or(DEFAULT_DATA_DIR));
    let paths = if arg.contains('/') || arg.ends_with(".wmv") || arg.ends_with(".tfmd") { Paths::from_arg(Path::new(arg)) } else { Paths::of(&dir.join(arg)) };
    // a database made before the rename is still `NAME.tfmd` until the open below renames it once: look for it too
    let paths = Paths::of_existing(&paths.base);
    // Inside the running server the database is the one it has open already: no key is needed.
    if let Some(d) = db::share::lookup(&paths.base) {
        return Ok(d);
    }
    if !paths.data.exists() {
        return Err(format!("there is no database {} ({} is missing)", arg, paths.data.display()));
    }
    let opt = a.opt("key-file").map(PathBuf::from);
    let key = match master::resolve(opt.as_deref(), &paths.base, false) {
        Ok((k, _)) => k,
        Err(first) => match master::resolve(opt.as_deref(), &dir.join("system"), false) {
            Ok((k, _)) => k,
            Err(_) => return Err(format!("master key file {}: {}", first.path.display(), first.reason)),
        },
    };
    // Every message names the file it is about: the journals' errors do already.
    let d = Database::open(&paths.base, &key).map_err(|e| match e {
        db::Error::Store(_) => format!("{}: {}", paths.data.display(), e),
        e => e.to_string(),
    })?;
    // the command line runs what the server runs: the live deployment's `safe` functions are what formulas may call (names decision 11)
    programs::deploy::Registry::load_live(&d);
    Ok(d)
}

/// The command line sees every file; it holds no field keys, so encrypted fields are masked.
/// A value of a generation no key of the database reads (retired) is noted: the run ends with `key.generation_retired`.
/// (A value counts as retired only while the database still holds it: a run that began in phase 2 of a rekey and ran past its end reads
/// values the re-seal has replaced since - see `db::rekey::live_value_is_of`.)
struct CliHost<'a>(&'a Database);

impl Host for CliHost<'_> {
    fn may_read(&self, _file: &str) -> bool {
        true
    }
    fn may_decrypt(&self, _file: &str, _pos: u32) -> bool {
        false
    }
    fn present(&self, _file: &str, ks: u32, id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8> {
        db::rekey::note_retired_values(self.0, ks, id, stored, encrypted);
        let mut fields: Vec<Vec<u8>> = stored.split(|&b| b == 0x1d).map(|f| f.to_vec()).collect();
        for p in encrypted {
            if let Some(f) = fields.get_mut(*p as usize - 1) {
                if !f.is_empty() {
                    *f = b"***".to_vec();
                }
            }
        }
        fields.join(&0x1du8)
    }
    fn audit_read(&self, _file: &str, _id: &[u8], _fields: &[u32]) -> bool {
        true
    }
}

const AUDIT_USAGE: &str = "Usage:
  wmv audit verify --db DB [--data-dir DIR] [--key-file FILE]
Recomputes the audit chain of DB (`--db system` for the system's own), authenticates every frame of the transaction archive and checks
the anchors between them; prints the head (entry count and hash) to note down elsewhere. Exit 1 on any break,
naming the first broken entry. Refused while wmv serve owns the database: use GET /api/v1/dbs/DB/audit/verify.";

/// `wmv audit verify --db DB`.
pub fn run_audit(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "format"], &[]) {
        Ok(a) => a,
        Err(m) => return usage_fail("audit", &format!("{}\n{}", m, AUDIT_USAGE)),
    };
    if a.pos.len() != 1 || a.pos[0] != "verify" {
        oslayer::errln!("{}", AUDIT_USAGE);
        return 2;
    }
    let name = match db_arg(&a, "audit", AUDIT_USAGE) {
        Ok(d) => d.to_string(),
        Err(c) => return c,
    };
    let json = match answer_format(&a, "audit") {
        Ok(j) => j,
        Err(c) => return c,
    };
    let database = match open(&name, &a) {
        Ok(d) => d,
        // The journals themselves are broken: that is the answer.
        Err(m) if m.contains(".audit") || m.contains(".wal-archive") || m.contains("anchored") || m.contains("ends at") || m.contains("archive") => {
            oslayer::errln!("wmv audit verify: BROKEN: {}", m);
            return 1;
        }
        Err(m) => return fail("audit", &m),
    };
    match database.verify_audit() {
        Ok(v) => {
            if json {
                oslayer::outln!("{}", jx::obj(vec![("db", jx::s(&name)), ("intact", Json::Bool(true)), ("entries", jx::n(v.entries as u64)), ("head", jx::s(&crypto::to_hex(&v.head))), ("archive_frames", jx::n(database.journals().archive.last_seq() as u64))]).to_text());
            } else {
                oslayer::outln!("{}: audit chain of {} entries verifies; head {}", name, v.entries, crypto::to_hex(&v.head));
                oslayer::outln!("{}: {} transaction archive frame(s) authenticate, and the anchors between the journals match", name, database.journals().archive.last_seq());
            }
            0
        }
        Err(e) => {
            oslayer::errln!("wmv audit verify: BROKEN: {}.audit: {}", name, e);
            1
        }
    }
}

/// `wmv lists`: gone.  A kept list is a held result saved with POST /dbs/{db}/results/{id}/save.
pub fn run_lists(_raw: &[Vec<u8>]) -> i32 {
    usage_fail("lists", "retired: saved lists are held results now. Keep one with POST /api/v1/dbs/{db}/results/{id}/save, list them with GET /api/v1/dbs/{db}/results, drop one with DELETE /api/v1/dbs/{db}/results/{id}; a permanent definition is a saved query (wmv project deploy)")
}

/// `wmv query convert SENTENCE | FILE...`: the sentence (or the saved query file) in the new words.  No change is made without `--write`.
fn run_convert(a: &Args) -> i32 {
    let json = match answer_format(a, "query") {
        Ok(j) => j,
        Err(c) => return c,
    };
    let args = &a.pos[1..];
    if args.is_empty() {
        oslayer::errln!("{}", QUERY_USAGE);
        return 2;
    }
    // with a database, the catalog is known: lists and group columns are found
    let database = match a.opt("db") {
        Some(d) => match open(d, a) {
            Ok(d) => Some(d),
            Err(m) => return fail("query", &m),
        },
        None => None,
    };
    let st = database.as_ref().map(|d| d.catalog().state());
    let files: Vec<&String> = args.iter().filter(|x| std::path::Path::new(x.as_str()).is_file()).collect();
    if files.is_empty() {
        if args.len() != 1 {
            return usage_fail("query", "convert takes one sentence, or files");
        }
        if a.flag("write") {
            return usage_fail("query", "--write is for files: a sentence is converted on standard output");
        }
        let sentence = &args[0];
        return match query::convert::convert_with(sentence, st.as_deref()) {
            Ok(c) => {
                if json {
                    oslayer::outln!("{}", jx::obj(vec![("sentence", jx::s(&c.sentence)), ("changed", Json::Bool(c.sentence != *sentence)), ("notes", jx::arr_s(c.notes.iter().map(|n| n.as_str())))]).to_text());
                } else {
                    oslayer::outln!("{}", c.sentence);
                    if c.notes.is_empty() {
                        oslayer::errln!("no change needed: this sentence is in the new words already");
                    }
                    for n in &c.notes {
                        oslayer::errln!("note: {}", n);
                    }
                }
                0
            }
            Err(e) => {
                oslayer::err!("{}", e.render(sentence));
                1
            }
        };
    }
    if files.len() != args.len() {
        return usage_fail("query", "convert takes one sentence, or files: some of these are not files");
    }
    let mut code = 0;
    let mut report: Vec<Json> = Vec::new();
    for f in files {
        let text = match std::fs::read_to_string(f) {
            Ok(t) => t,
            Err(e) => {
                oslayer::errln!("wmv query: {}: {}", f, e);
                code = 1;
                continue;
            }
        };
        match query::queryfile::convert_query_file(&text, st.as_deref()) {
            Ok((new, notes)) => {
                let changed = new != text;
                if changed && a.flag("write") {
                    if let Err(e) = std::fs::write(f, &new) {
                        oslayer::errln!("wmv query: {}: {}", f, e);
                        code = 1;
                        continue;
                    }
                }
                if json {
                    report.push(jx::obj(vec![("file", jx::s(f)), ("changed", Json::Bool(changed)), ("written", Json::Bool(changed && a.flag("write"))), ("notes", jx::arr_s(notes.iter().map(|n| n.as_str())))]));
                } else if changed {
                    oslayer::outln!("{}: {}", f, if a.flag("write") { "converted" } else { "would be converted (use --write)" });
                    for n in &notes {
                        oslayer::outln!("  {}", n);
                    }
                } else {
                    oslayer::outln!("{}: no change needed", f);
                }
            }
            Err(m) => {
                oslayer::errln!("wmv query: {}: {}", f, m);
                if json {
                    report.push(jx::obj(vec![("file", jx::s(f)), ("changed", Json::Bool(false)), ("error", jx::s(&m))]));
                }
                code = 1;
            }
        }
    }
    if json {
        oslayer::outln!("{}", jx::obj(vec![("items", Json::Arr(report)), ("next", Json::Null)]).to_text());
    }
    code
}

pub fn run_query(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["format", "as", "width", "param", "param-json", "tree", "view", "db", "data-dir", "key-file"], &["explain", "no-index", "write"]) {
        Ok(a) => a,
        Err(m) => return usage_fail("query", &format!("{}\n{}", m, QUERY_USAGE)),
    };
    match a.pos.first().map(String::as_str) {
        Some("convert") => return run_convert(&a),
        Some("run") => {}
        Some(_) if a.opt("db").is_none() => {
            return usage_fail("query", &format!("the form `wmv query DB \"sentence\"` is retired: write `wmv query run \"sentence\" --db DB`\n{}", QUERY_USAGE));
        }
        _ => {
            oslayer::errln!("{}", QUERY_USAGE);
            return 2;
        }
    }
    if a.opt("format") == Some("csv") {
        return usage_fail("query", "--format is the form of the answer (text or json); the csv document is `--as csv`");
    }
    let json = match answer_format(&a, "query") {
        Ok(j) => j,
        Err(c) => return c,
    };
    let as_kind = match a.opt("as") {
        None => None,
        Some(k @ ("csv" | "text" | "json")) => Some(k),
        Some(other) => return usage_fail("query", &format!("--as is csv, text or json, not {}", other)),
    };
    let tree_text = match a.opt("tree") {
        Some(f) => match std::fs::read_to_string(f) {
            Ok(t) => Some(t),
            Err(e) => return fail("query", &format!("{}: {}", f, e)),
        },
        None => None,
    };
    let expect = if tree_text.is_some() { 1 } else { 2 };
    if a.pos.len() != expect {
        oslayer::errln!("{}", QUERY_USAGE);
        return 2;
    }
    let db_name = match db_arg(&a, "query", QUERY_USAGE) {
        Ok(d) => d.to_string(),
        Err(c) => return c,
    };
    let tree = match tree_text.as_deref().map(json::parse) {
        Some(Ok(t)) => Some(t),
        Some(Err(e)) => return fail("query", &format!("the tree is not valid JSON: {}", e)),
        None => None,
    };
    let mut params = Params::new();
    for p in a.all("param") {
        match p.split_once('=') {
            Some((k, v)) => {
                params.insert(k.to_string(), Json::Str(v.to_string()));
            }
            None => return usage_fail("query", "--param is NAME=TEXT"),
        }
    }
    for p in a.all("param-json") {
        match p.split_once('=').map(|(k, v)| (k, json::parse(v))) {
            Some((k, Ok(v))) => {
                params.insert(k.to_string(), v);
            }
            _ => return usage_fail("query", "--param-json is NAME=JSON"),
        }
    }
    let raw_view = match a.opt("view").unwrap_or("iso") {
        "iso" => false,
        "raw" => true,
        other => return usage_fail("query", &format!("--view is iso or raw, not {}", other)),
    };
    let database = match open(&db_name, &a) {
        Ok(d) => d,
        Err(m) => return fail("query", &m),
    };
    let cat = database.catalog().clone();
    let st = cat.state();
    let snap = match database.store().snapshot() {
        Ok(s) => s,
        Err(e) => return fail("query", &e.to_string()),
    };
    let sentence = a.pos.get(1).cloned().unwrap_or_default();
    let input = match &tree {
        Some(t) => Input::Tree(t),
        None => Input::Sentence(&sentence),
    };
    let eng = Engine::new();
    if a.flag("explain") {
        return match eng.explain(&snap.as_ref(), &st, &CliHost(&database), "command line", input, &params, &RunCtx::default()) {
            Ok(p) => {
                if json {
                    oslayer::outln!("{}", p.to_text());
                } else {
                    oslayer::outln!("{}", p.to_text());
                }
                0
            }
            Err(e) => {
                oslayer::err!("{}", e.render(&sentence));
                1
            }
        };
    }
    let mut ctx = RunCtx { no_indexes: a.flag("no-index"), may_make_list: true, ..RunCtx::default() };
    let _ = db::rekey::take_retired_message(&database);
    match eng.run(&snap.as_ref(), &st, &CliHost(&database), "command line", input, &params, &mut ctx) {
        Ok(out) => {
            drop(snap);
            // a value of a retired generation is an error (row 30), never a masked cell
            if let Some(m) = db::rekey::take_retired_message(&database) {
                return fail("query", &m);
            }
            for w in &out.result.warnings {
                oslayer::errln!("warning: {}", w);
            }
            let width: usize = a.opt("width").and_then(|w| w.parse().ok()).unwrap_or(100);
            let shown = out.result.shown(raw_view);
            let kind = as_kind.unwrap_or(if json { "json" } else { "text" });
            match kind {
                "json" => oslayer::outln!("{}", shown.to_json(0, usize::MAX / 2).to_text()),
                "csv" => oslayer::out!("{}", shown.to_csv()),
                _ => {
                    if let Some(s) = &out.result.selected {
                        oslayer::outln!("{} record(s) selected to {}", s.count, s.name.as_deref().unwrap_or("list 0 (kept only while a console session runs)"));
                    } else {
                        oslayer::out!("{}", shown.to_text(width));
                    }
                }
            }
            0
        }
        Err(e) => {
            oslayer::err!("{}", e.render(&sentence));
            1
        }
    }
}

fn op(pairs: Vec<(&str, Json)>) -> Json {
    jx::obj(pairs)
}

fn csv(s: &str) -> Json {
    Json::Arr(s.split(',').filter(|x| !x.is_empty()).map(|x| Json::Str(x.trim().to_string())).collect())
}

pub fn run_catalog(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(
        raw,
        &["pos", "type", "shape", "group", "heading", "description", "allowed", "regex", "reverse", "key", "via", "data-dir", "key-file", "expr", "formula", "db", "format", "field"],
        &["unique", "required", "indexed", "ci", "natural", "encrypted", "no-build", "off", "apply", "stored", "approve", "list", "heavy", "none"],
    ) {
        Ok(a) => a,
        Err(m) => return usage_fail("catalog", &format!("{}\n{}", m, CATALOG_USAGE)),
    };
    if a.flag("off") {
        return usage_fail("catalog", "--off is retired: on and off are words, `catalog index FILE FIELD off` / `catalog checked FILE FIELD off`");
    }
    let json = match answer_format(&a, "catalog") {
        Ok(j) => j,
        Err(c) => return c,
    };
    let Some(cmd) = a.pos.first().map(String::as_str) else {
        oslayer::errln!("{}", CATALOG_USAGE);
        return 2;
    };
    const KNOWN: &[&str] = &[
        "show", "define", "field", "ref", "index", "build-index", "verify-indexes", "check", "checked", "natural", "currency", "computed", "suggest", "retype", "drop", "rename-id", "timezone",
    ];
    if !KNOWN.contains(&cmd) {
        oslayer::errln!("wmv catalog: {} is not a catalog command\n{}", cmd, CATALOG_USAGE);
        return 2;
    }
    let Some(db_name) = a.opt("db") else {
        return usage_fail("catalog", &format!("name the database with --db DB (the database is no longer a positional word)\n{}", CATALOG_USAGE));
    };
    // the arguments after the command, with the database in the old place (index 1), so the command bodies read as they always did
    let mut p: Vec<String> = Vec::with_capacity(a.pos.len() + 1);
    p.push(cmd.to_string());
    p.push(db_name.to_string());
    p.extend(a.pos[1..].iter().cloned());
    let need = |n: usize| -> bool { p.len() == n + 1 };
    // a wrong number of words is a usage error
    let arity_ok = match cmd {
        "show" | "suggest" | "verify-indexes" => p.len() == 2 || p.len() == 3,
        "define" | "check" | "timezone" => p.len() == 3,
        "field" | "computed" | "drop" | "build-index" => p.len() == 4,
        // on / off is a verb word: `catalog index FILE FIELD on|off`
        "index" => p.len() == 4 || (p.len() == 5 && matches!(p[4].as_str(), "on" | "off")),
        "checked" | "natural" => p.len() == 5 && matches!(p[4].as_str(), "on" | "off"),
        "ref" => p.len() == 5,
        // FILE FIELD CODE, or FILE FIELD with --none / --field CUR
        "currency" => p.len() == if a.flag("none") || a.opt("field").is_some() { 4 } else { 5 },
        "retype" | "rename-id" => p.len() == 5,
        _ => true,
    };
    if !arity_ok {
        oslayer::errln!("{}", CATALOG_USAGE);
        return 2;
    }
    let database = match open(db_name, &a) {
        Ok(d) => d,
        Err(m) => return fail("catalog", &m),
    };
    let cat: Arc<Catalog> = database.catalog().clone();
    let s = |i: usize| Json::Str(p[i].clone());
    let mut change: Vec<(&str, Json)> = Vec::new();
    let mut o = |name: &'static str, extra: Vec<(&'static str, Json)>| {
        change.push(("op", Json::Str(name.to_string())));
        change.extend(extra);
    };
    match cmd {
        "show" => {
            let st = cat.state();
            let wanted = p.get(2).cloned();
            let mut doc = catalog::schema::describe(&st, &|f| wanted.as_deref().is_none_or(|w| w == f));
            // the one-file answer tells the sets the file belongs to (all their members are named, though the other files are not described)
            let sets = catalog::schema::same_key_sets(&st, &|_| true, wanted.as_deref());
            if wanted.is_some() {
                if let Json::Obj(items) = &mut doc {
                    items.retain(|(k, _)| k != "same_key_sets");
                    items.push(("same_key_sets".to_string(), Json::Arr(sets.clone())));
                }
            }
            oslayer::outln!("{}", doc.to_text());
            if !json && wanted.is_some() {
                use catalog::jx::Get;
                for s in &sets {
                    let members: Vec<String> = match s.get("members") {
                        Some(Json::Arr(a)) => a
                            .iter()
                            .map(|m| {
                                let (file, name, by) = (m.str("file").unwrap_or(""), m.str("as").unwrap_or(""), m.str("by").unwrap_or("id"));
                                format!("{}{} (by {})", file, if name != file { format!(" as {}", name) } else { String::new() }, by)
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    oslayer::outln!("same-key set {}: {}", s.str("name").unwrap_or(""), members.join(", "));
                }
            }
            return 0;
        }
        "suggest" if p.len() == 3 || p.len() == 2 => {
            return match cat.suggest(p.get(2).map(String::as_str)) {
                Ok(r) => {
                    if json {
                        oslayer::outln!("{}", r.to_json().to_text());
                    } else {
                        oslayer::out!("{}", r.text());
                    }
                    0
                }
                Err(e) => fail("catalog", &e.to_string()),
            };
        }
        "computed" if need(3) => {
            if a.opt("expr").is_some() {
                return fail("catalog", "--expr is gone: a computed field takes --formula TEXT (the formula language: one line, or a body)");
            }
            let Some(expr) = a.opt("formula").or(if a.flag("approve") { Some("") } else { None }) else {
                return fail("catalog", "a computed field needs --formula TEXT");
            };
            let st = cat.state();
            let existing = st.files.get(&p[2]).and_then(|m| m.def.as_ref()).and_then(|d| d.field(&p[3])).cloned();
            let mut comp: Vec<(&str, Json)> = Vec::new();
            if !expr.is_empty() {
                comp.push(("expr", Json::Str(expr.to_string())));
            }
            if a.flag("approve") {
                comp.push(("needs_review", Json::Bool(false)));
            }
            if a.flag("heavy") {
                comp.push(("heavy", Json::Bool(true)));
            }
            if existing.is_some() {
                // a --type of a formula that exists is its new type (guarded like the API's: out of its family while the live version uses it is refused)
                let mut extra: Vec<(&str, Json)> = vec![("file", s(2)), ("name", s(3)), ("computed", op(comp))];
                if let Some(t) = a.opt("type") {
                    extra.push(("type", Json::Str(t.to_string())));
                }
                o("alter_field", extra);
            } else {
                comp.push(("mode", Json::Str(if a.flag("stored") { "stored" } else { "virtual" }.to_string())));
                let mut extra: Vec<(&str, Json)> = vec![("file", s(2)), ("name", s(3)), ("type", Json::Str(a.opt("type").unwrap_or("text").to_string())), ("computed", op(comp))];
                if let Some(v) = a.opt("pos") {
                    match v.parse::<u64>() {
                        Ok(n) => extra.push(("pos", Json::Num(n.to_string()))),
                        Err(_) => return fail("catalog", "--pos is a field position"),
                    }
                }
                if a.flag("indexed") {
                    extra.push(("indexed", Json::Bool(true)));
                }
                // a row formula (`--group lines`): one answer for each row of the group, a list beside the group's other members
                if let Some(g) = a.opt("group") {
                    extra.push(("group", Json::Str(g.to_string())));
                    extra.push(("shape", Json::Str("multi".to_string())));
                }
                for (k, name) in [("heading", "heading"), ("description", "description")] {
                    if let Some(v) = a.opt(k) {
                        extra.push((name, Json::Str(v.to_string())));
                    }
                }
                o("define_field", extra);
            }
        }
        "verify-indexes" => {
            let st = cat.state();
            let files: Vec<String> = match p.get(2) {
                Some(f) => vec![f.clone()],
                None => st.files.iter().filter(|(_, m)| m.def.is_some()).map(|(n, _)| n.clone()).collect(),
            };
            let mut bad = 0;
            for f in &files {
                match cat.verify_indexes(f) {
                    Ok(d) if d.is_empty() => oslayer::outln!("{}: every index equals what a scan gives", f),
                    Ok(d) => {
                        bad += d.len();
                        for x in d {
                            oslayer::outln!("{}: {} (rebuild: wmv catalog build-index {} FIELD --db DB)", f, x, f);
                        }
                    }
                    Err(e) => return fail("catalog", &e.to_string()),
                }
            }
            return i32::from(bad > 0);
        }
        "check" => {
            return match cat.check_file(&p[2]) {
                Ok(r) => {
                    if json {
                        oslayer::outln!("{}", r.to_json().to_text());
                    } else {
                        oslayer::out!("{}", r.text());
                    }
                    i32::from(r.total > 0)
                }
                Err(e) => fail("catalog", &e.to_string()),
            };
        }
        "define" if need(2) => {
            if p[2].is_empty() || !p[2].chars().all(|c| c.is_alphanumeric() || c == '_') {
                return fail("catalog", &format!("{:?} is not a file name: a name holds letters, digits and _ only (the dot means \"a member of\")", p[2]));
            }
            let mut extra = vec![("file", s(2))];
            if let Some(d) = a.opt("description") {
                extra.push(("description", Json::Str(d.to_string())));
            }
            o("create_file", extra);
        }
        "field" | "ref" if p.len() == if cmd == "ref" { 5 } else { 4 } => {
            let mut extra: Vec<(&str, Json)> = vec![("file", s(2)), ("name", s(3))];
            let ty = if cmd == "ref" { "ref".to_string() } else { a.opt("type").unwrap_or("text").to_string() };
            extra.push(("type", Json::Str(ty)));
            if let Some(v) = a.opt("pos") {
                match v.parse::<u64>() {
                    Ok(n) => extra.push(("pos", Json::Num(n.to_string()))),
                    Err(_) => return fail("catalog", "--pos is a field position"),
                }
            }
            for (k, name) in [("shape", "shape"), ("group", "group"), ("heading", "heading"), ("description", "description"), ("regex", "regex")] {
                if let Some(v) = a.opt(k) {
                    extra.push((name, Json::Str(v.to_string())));
                }
            }
            if a.flag("list") {
                if a.opt("shape").is_some() {
                    return usage_fail("catalog", "--list and --shape say the same thing: use --list");
                }
                extra.push(("shape", Json::Str("multi".to_string())));
            }
            if let Some(v) = a.opt("allowed") {
                extra.push(("allowed", csv(v)));
            }
            for f in ["unique", "required", "indexed", "ci", "natural", "encrypted"] {
                if a.flag(f) {
                    extra.push((f, Json::Bool(true)));
                }
            }
            if a.flag("no-build") {
                extra.push(("build", Json::Bool(false)));
            }
            if cmd == "ref" {
                let Some(rev) = a.opt("reverse") else {
                    let st = cat.state();
                    let _ = st;
                    return usage_fail("catalog", &format!("a relationship needs a reverse name, seen from {} (suggestion: --reverse {})", p[4], Catalog::propose_reverse(&p[2], &p[3])));
                };
                extra.push((
                    "ref",
                    op(vec![("file", s(4)), ("key", csv(a.opt("key").unwrap_or(""))), ("via", csv(a.opt("via").unwrap_or(""))), ("reverse", Json::Str(rev.to_string()))]),
                ));
            }
            o("define_field", extra);
        }
        "index" if need(3) || need(4) => o("index", vec![("file", s(2)), ("field", s(3)), ("on", Json::Bool(p.get(4).map(|w| w == "on").unwrap_or(true))), ("build", Json::Bool(!a.flag("no-build")))]),
        "build-index" if need(3) => o("build_index", vec![("file", s(2)), ("field", s(3))]),
        "natural" if need(4) => {
            let on = p[4] == "on";
            let report = match apply_guarded(&database, &op(vec![("op", Json::Str("set_natural".to_string())), ("file", s(2)), ("field", s(3)), ("natural", Json::Bool(on))])) {
                Ok(r) => r,
                Err(e) => {
                    oslayer::errln!("wmv catalog: {}", e);
                    return 1;
                }
            };
            oslayer::outln!("{}", report.to_text());
            use catalog::jx::Get;
            let word = if on { "natural" } else { "collation" };
            if report.boolean("already") == Some(true) {
                oslayer::errln!("wmv: {}.{} already compares in {} order", p[2], p[3], word);
            } else if report.boolean("rebuilt") == Some(true) {
                oslayer::errln!("wmv: {}.{} now compares in {} order; its index was rebuilt in that order", p[2], p[3], word);
            } else {
                oslayer::errln!("wmv: {}.{} now compares in {} order (it has no index to rebuild)", p[2], p[3], word);
            }
            return 0;
        }
        "currency" => {
            // one of a code, --field CUR, --none: through the same change as the API's, and the same live-deployment guard
            let given = usize::from(a.flag("none")) + usize::from(a.opt("field").is_some()) + usize::from(p.len() == 5);
            if given != 1 {
                return usage_fail("catalog", "currency takes one of a CODE, --field CUR or --none");
            }
            if a.flag("none") {
                o("set_currency", vec![("file", s(2)), ("field", s(3)), ("currency", Json::Null), ("currency_field", Json::Null)]);
            } else if let Some(f) = a.opt("field") {
                o("set_currency", vec![("file", s(2)), ("field", s(3)), ("currency_field", Json::Str(f.to_string()))]);
            } else {
                o("set_currency", vec![("file", s(2)), ("field", s(3)), ("currency", s(4))]);
            }
        }
        "checked" if need(4) => o("set_checked", vec![("file", s(2)), ("field", s(3)), ("checked", Json::Bool(p[4] == "on"))]),
        "retype" if need(4) => o("retype_field", vec![("file", s(2)), ("name", s(3)), ("type", s(4)), ("apply", Json::Bool(a.flag("apply")))]),
        "drop" if need(3) => o("drop_field", vec![("file", s(2)), ("name", s(3))]),
        "rename-id" if need(4) => o("rename_id",vec![("file", s(2)), ("old", s(3)), ("new", s(4))]),
        "timezone" if need(2) => o("timezone", vec![("value", s(2))]),
        _ => {
            oslayer::errln!("{}", CATALOG_USAGE);
            return 2;
        }
    }
    match apply_guarded(&database, &op(change)) {
        Ok(report) => {
            oslayer::outln!("{}", report.to_text());
            0
        }
        Err(e) => {
            oslayer::errln!("wmv catalog: {}", e);
            1
        }
    }
}
