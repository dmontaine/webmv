// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv test` and `wmv basic run`.
//!
//! A TEST program (`test 'name'` as its header, with `ASSERT`) runs deterministically: a frozen clock,
//! a seeded `RND`, the program's parameters filled from `args`, captured output, fixtures loaded into an in-memory store, and
//! stubs for CALL and EXECUTE, all from an optional sidecar JSON file next to the program
//! (`name.bas` -> `name.json`):
//!
//! ```text
//! {"clock":"2026-11-23T10:30:00", "offset":0, "seed":7, "args":["a","b"],
//!  "files":{"orders":{"fields":[{"name":"ORDER.DATE","type":"date"},{"name":"AMOUNT","type":"number(2)"}]}},
//!  "fixtures":[{"file":"orders","id":"1001","fields":["2026-11-23","12.00"]}],
//!  "fixtures_file":"orders.jsonl",
//!  "stubs":{"call":{"price.order":{"outs":["x",null]}},"execute":{"LIST ORDERS":{"output":"..","status":0}}},
//!  "expect_output":"..."}
//! ```

use crate::value::*;
use crate::*;
use basic_check::{collect_files, read_source};
use basic_compile::{compile, CompileOptions, Deployment, Kind, Program};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use text::json::{parse, write_string, Json};

fn jget<'a>(j: &'a Json, k: &str) -> Option<&'a Json> {
    match j {
        Json::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, v)| v),
        _ => None,
    }
}
fn jstr(j: &Json) -> Option<String> {
    match j {
        Json::Str(s) => Some(s.clone()),
        Json::Num(n) => Some(n.clone()),
        _ => None,
    }
}

/// The catalog a compiler is given for a database: its `describe` JSON read by `basic_check::Catalog::from_text` (what `wmv basic
/// run --db`, `project check --db` and a deploy all compile against).
pub fn compile_catalog(st: &catalog::State) -> Option<basic_check::Catalog> {
    let doc = catalog::schema::describe(st, &|_| true).to_text();
    basic_check::Catalog::from_text(&doc, "the database's catalog").ok()
}

pub fn parse_field_type(s: &str) -> FieldType {
    let l = s.to_ascii_lowercase();
    match l.as_str() {
        "date" => FieldType::Date,
        "time" => FieldType::Time,
        "datetime" => FieldType::DateTime,
        _ => {
            if let Some(r) = l.strip_prefix("number(") {
                if let Ok(n) = r.trim_end_matches(')').parse::<u8>() {
                    return FieldType::Number { scale: n };
                }
            }
            FieldType::Text
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Fixture {
    pub file: String,
    pub id: String,
    pub record: String,
}

/// A fixture's record with each value of a date, time or datetime field in the stored form (the ISO
/// text a person writes in a fixture is converted; what is neither stays as written).
fn fixture_record(info: &FileInfo, rec: &str) -> String {
    rec.split('\u{1d}')
        .enumerate()
        .map(|(i, field)| match info.fields.get(i).map(|f| f.ty) {
            Some(ty @ (FieldType::Date | FieldType::Time | FieldType::DateTime)) => field
                .split('\u{1e}')
                .map(|v| v.split('\u{1f}').map(|s| crate::files::stored_form(ty, s).unwrap_or_else(|| s.to_string())).collect::<Vec<_>>().join("\u{1f}"))
                .collect::<Vec<_>>()
                .join("\u{1e}"),
            _ => field.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\u{1d}")
}

/// An in-memory database: the store, the lock manager, the catalog and the transaction layer.
pub struct MemDb {
    pub db: Arc<txn::Database>,
    pub catalog: Arc<dyn CatalogView>,
}

impl MemDb {
    pub fn new(cat: SimpleCatalog) -> MemDb {
        let store: Arc<dyn store::Store> = Arc::new(store::MemStore::new());
        let db = txn::Database::new(store, Arc::new(locks::LockManager::new()));
        MemDb { db, catalog: Arc::new(cat) }
    }
    /// An in-memory database whose files and typed fields are defined in the real `catalog` (the same code
    /// a server database uses), from the stub description.
    pub fn new_real(cat: &SimpleCatalog) -> Result<MemDb, String> {
        use text::json::Json;
        let store: Arc<dyn store::Store> = Arc::new(store::MemStore::new());
        let db = txn::Database::new(store, Arc::new(locks::LockManager::new()));
        let c = catalog::Catalog::attach(&db).map_err(|e| e.to_string())?;
        let obj = |v: Vec<(&str, Json)>| Json::Obj(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect());
        let st = |x: &str| Json::Str(x.to_string());
        for f in &cat.files {
            c.apply("test", "local", &obj(vec![("op", st("create_file")), ("file", st(&f.name))])).map_err(|e| format!("file {}: {}", f.name, e))?;
            for (i, fi) in f.fields.iter().enumerate() {
                let ty = match fi.ty {
                    FieldType::Text => "text".to_string(),
                    FieldType::Date => "date".to_string(),
                    FieldType::Time => "time".to_string(),
                    FieldType::DateTime => "datetime".to_string(),
                    FieldType::Number { scale } => format!("number({})", scale),
                };
                let op = obj(vec![("op", st("define_field")), ("file", st(&f.name)), ("name", st(&fi.name)), ("pos", Json::Num((i + 1).to_string())), ("type", st(&ty))]);
                c.apply("test", "local", &op).map_err(|e| format!("field {}.{}: {}", f.name, fi.name, e))?;
            }
        }
        Ok(MemDb { db, catalog: c })
    }
    /// A session of the operator (DF-74, S4: `wmv basic test`'s own database): every file is readable to it.
    pub fn session(&self) -> txn::Session {
        let mut s = self.db.session();
        s.set_readable(Some(txn::all_readable()));
        s
    }
    pub fn load(&self, fx: &[Fixture]) -> Result<(), String> {
        let mut s = self.session();
        for f in fx {
            let info = self.catalog.file(&f.file).ok_or_else(|| format!("fixture names the file {:?}, which is not declared", f.file))?;
            // a date, time or datetime written in ISO is stored as the digits, as every writer does
            let record = fixture_record(&info, &f.record);
            s.write(info.keyspace, f.id.as_bytes(), record.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub fn context(&self) -> DbContext {
        DbContext { db: self.db.clone(), session: self.session(), catalog: self.catalog.clone() }
    }
}

/// Stubs for CALL and EXECUTE.
#[derive(Default)]
pub struct StubExecutor {
    pub calls: HashMap<String, Result<Vec<Option<String>>, String>>,
    pub execs: Vec<(String, ExecResult)>,
    pub log: Vec<String>,
}

impl Executor for StubExecutor {
    fn execute(&mut self, req: &ExecRequest) -> Result<ExecResult, String> {
        self.log.push(format!("execute {}", req.text));
        for (cmd, r) in &self.execs {
            if cmd.eq_ignore_ascii_case(&req.text) {
                return Ok(r.clone());
            }
        }
        Err(format!("no EXECUTE stub for {:?}", req.text))
    }
    fn call_stub(&mut self, name: &str, args: &[String]) -> Option<Result<Vec<Option<String>>, String>> {
        let r = self.calls.get(&name.to_ascii_lowercase())?.clone();
        self.log.push(format!("call {}({})", name, args.join(",")));
        Some(r)
    }
}

/// A test's setup, from the sidecar file.
#[derive(Default)]
pub struct TestSpec {
    pub clock: Option<Clock>,
    pub seed: u64,
    /// The arguments the test gives the program's parameters, in order (`"args"`).
    pub args: Vec<String>,
    pub catalog: SimpleCatalog,
    pub fixtures: Vec<Fixture>,
    pub stubs: StubExecutor,
    pub expect_output: Option<String>,
}

fn fixture_of(j: &Json) -> Result<Fixture, String> {
    let file = jget(j, "file").and_then(jstr).ok_or("a fixture needs \"file\"")?;
    let id = jget(j, "id").and_then(jstr).ok_or("a fixture needs \"id\"")?;
    let record = if let Some(r) = jget(j, "record").and_then(jstr) {
        r
    } else if let Some(Json::Arr(fs)) = jget(j, "fields") {
        fs.iter().map(|f| jstr(f).unwrap_or_default()).collect::<Vec<_>>().join("\u{1d}")
    } else {
        String::new()
    };
    Ok(Fixture { file, id, record })
}

/// The keys a test's sidecar file may hold (`load_spec` reads each of them).
const SPEC_KEYS: &[&str] = &["offset", "clock", "seed", "args", "files", "fixtures", "fixtures_file", "stubs", "expect_output"];

/// The number of single-character changes between two words (for "did you mean").
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

pub fn load_spec(path: &Path) -> Result<TestSpec, String> {
    let mut spec = TestSpec { seed: 1, ..Default::default() };
    let Ok(src) = std::fs::read_to_string(path) else { return Ok(spec) };
    let j = parse(&src).map_err(|e| format!("{}: {}", path.display(), e))?;
    // a key that is not one of these would be ignored, and the test would run against a world the writer did not set up
    if let Json::Obj(members) = &j {
        for (k, _) in members {
            // a program has no terminal (W0): what it is given goes in its parameters
            if k == "input" {
                return Err(format!("{}: \"input\" is not a key of a test setup: a test gives a program its arguments with `args` (a list, in the order of its parameters)", path.display()));
            }
            if !SPEC_KEYS.contains(&k.as_str()) {
                let near = SPEC_KEYS.iter().map(|c| (edit_distance(k, c), *c)).filter(|(d, _)| *d <= 3).min_by_key(|(d, _)| *d).map(|(_, c)| c);
                return Err(format!(
                    "{}: {:?} is not a key of a test setup{} (the keys are {})",
                    path.display(),
                    k,
                    near.map(|n| format!(": did you mean {:?}?", n)).unwrap_or_default(),
                    SPEC_KEYS.join(", ")
                ));
            }
        }
    }
    let offset =jget(&j, "offset").and_then(jstr).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
    if let Some(c) = jget(&j, "clock").and_then(jstr) {
        spec.clock = Some(Clock::parse(&c, offset).ok_or_else(|| format!("bad clock {:?}: use YYYY-MM-DDTHH:MM:SS", c))?);
    }
    if let Some(s) = jget(&j, "seed").and_then(jstr) {
        spec.seed = s.parse().unwrap_or(1);
    }
    match jget(&j, "args") {
        Some(Json::Arr(a)) => spec.args = a.iter().filter_map(jstr).collect(),
        Some(_) => return Err(format!("{}: \"args\" is a list of the values for the program's parameters, in order: [\"X\", \"Y\"]", path.display())),
        None => {}
    }
    if let Some(Json::Obj(files)) = jget(&j, "files") {
        for (name, def) in files {
            let mut fields = Vec::new();
            if let Some(Json::Arr(fs)) = jget(def, "fields") {
                for f in fs {
                    let n = jget(f, "name").and_then(jstr).unwrap_or_default();
                    let t = jget(f, "type").and_then(jstr).unwrap_or_else(|| "text".into());
                    let checked = matches!(jget(f, "checked"), Some(Json::Bool(true)));
                    fields.push(FieldInfo { name: n, ty: parse_field_type(&t), checked });
                }
            }
            spec.catalog.add(name, fields);
        }
    }
    let mut fx = Vec::new();
    if let Some(Json::Arr(a)) = jget(&j, "fixtures") {
        for f in a {
            fx.push(fixture_of(f)?);
        }
    }
    if let Some(p) = jget(&j, "fixtures_file").and_then(jstr) {
        let fp = path.parent().unwrap_or(Path::new(".")).join(p);
        let t = std::fs::read_to_string(&fp).map_err(|e| format!("{}: {}", fp.display(), e))?;
        for (i, line) in t.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let lj = parse(line).map_err(|e| format!("{} line {}: {}", fp.display(), i + 1, e))?;
            fx.push(fixture_of(&lj).map_err(|e| format!("{} line {}: {}", fp.display(), i + 1, e))?);
        }
    }
    for f in &fx {
        if spec.catalog.file(&f.file).is_none() {
            spec.catalog.add(&f.file, Vec::new());
        }
    }
    spec.fixtures = fx;
    if let Some(Json::Obj(st)) = jget(&j, "stubs") {
        for (kind, v) in st {
            if let Json::Obj(items) = v {
                for (name, def) in items {
                    if kind == "call" {
                        if let Some(e) = jget(def, "error").and_then(jstr) {
                            spec.stubs.calls.insert(name.to_ascii_lowercase(), Err(e));
                        } else {
                            let outs = match jget(def, "outs") {
                                Some(Json::Arr(a)) => a.iter().map(jstr).collect(),
                                _ => Vec::new(),
                            };
                            spec.stubs.calls.insert(name.to_ascii_lowercase(), Ok(outs));
                        }
                    } else if kind == "execute" {
                        let r = ExecResult {
                            output: jget(def, "output").and_then(jstr).unwrap_or_default(),
                            status: jget(def, "status").and_then(jstr).and_then(|s| s.parse().ok()).unwrap_or(0),
                            returning: jget(def, "returning").and_then(jstr).unwrap_or_default(),
                            list: match jget(def, "list") {
                                Some(Json::Arr(a)) => Some(a.iter().filter_map(jstr).collect()),
                                _ => None,
                            },
                        };
                        spec.stubs.execs.push((name.clone(), r));
                    }
                }
            }
        }
    }
    spec.expect_output = jget(&j, "expect_output").and_then(jstr);
    Ok(spec)
}

#[derive(Debug)]
pub struct TestResult {
    pub name: String,
    pub file: String,
    /// `passed`, `failed` (an ASSERT) or `error`.
    pub status: String,
    pub error: Option<RunError>,
    pub output: String,
    pub executed: usize,
    pub total: usize,
    pub missed: Vec<u32>,
    pub warnings: Vec<String>,
    /// The Invalid values the test read, made and wrote.
    pub invalid: InvalidCounts,
    pub message: String,
}

impl TestResult {
    pub fn passed(&self) -> bool {
        self.status == "passed"
    }
    pub fn to_json(&self) -> String {
        let mut o = String::from("{\"name\":");
        write_string(&mut o, &self.name);
        o.push_str(",\"file\":");
        write_string(&mut o, &self.file);
        o.push_str(",\"status\":");
        write_string(&mut o, &self.status);
        o.push_str(",\"message\":");
        write_string(&mut o, &self.message);
        if let Some(e) = &self.error {
            o.push_str(",\"error\":");
            o.push_str(&e.to_json());
        }
        o.push_str(",\"output\":");
        write_string(&mut o, &self.output);
        let pct = if self.total == 0 { 100.0 } else { self.executed as f64 * 100.0 / self.total as f64 };
        o.push_str(&format!(",\"coverage\":{{\"executed\":{},\"total\":{},\"percent\":{:.1},\"missed\":[{}]}}", self.executed, self.total, pct, self.missed.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")));
        o.push_str(",\"warnings\":[");
        for (i, w) in self.warnings.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            write_string(&mut o, w);
        }
        o.push(']');
        if self.invalid.total() > 0 {
            o.push_str(&format!(",\"invalid\":{{\"read\":{},\"made\":{},\"written\":{}}}", self.invalid.read, self.invalid.made, self.invalid.written));
        }
        o.push('}');
        o
    }
}

/// Run one compiled TEST program with its setup.
pub fn run_test_program(prog: Arc<Program>, deployment: Arc<Deployment>, mut spec: TestSpec, file: &str) -> TestResult {
    let mem = match MemDb::new_real(&spec.catalog) {
        Ok(m) => m,
        Err(e) => {
            return TestResult { name: prog.name.clone(), file: file.to_string(), status: "error".into(), error: None, output: String::new(), executed: 0, total: 0, missed: vec![], warnings: vec![], invalid: Default::default(), message: format!("catalog: {}", e) };
        }
    };
    let mut res = TestResult { name: prog.name.clone(), file: file.to_string(), status: "error".into(), error: None, output: String::new(), executed: 0, total: prog.exec_lines.len(), missed: Vec::new(), warnings: Vec::new(), invalid: Default::default(), message: String::new() };
    if let Err(e) = mem.load(&spec.fixtures) {
        res.message = format!("fixtures: {}", e);
        return res;
    }
    let cfg = Config { clock: spec.clock.unwrap_or(Clock { unix_seconds: 1_700_000_000, utc_offset_seconds: 0 }), seed: spec.seed.max(1), coverage: true, ..Default::default() };
    let mut vm = Vm::new(cfg, deployment, prog.clone(), std::mem::take(&mut spec.args));
    let buf = SharedBuffer::new();
    vm.set_output(Box::new(buf.clone()));
    vm.set_executor(Box::new(std::mem::take(&mut spec.stubs)));
    vm.set_db(mem.context());
    let r = vm.run();
    res.output = buf.text();
    res.warnings = vm.warnings().to_vec();
    res.invalid = vm.invalid_counts();
    let cov = vm.coverage().get(&prog.name).cloned().unwrap_or_default();
    res.executed = prog.exec_lines.iter().filter(|l| cov.contains(l)).count();
    res.missed = prog.exec_lines.iter().filter(|l| !cov.contains(l)).copied().collect();
    match r {
        Ok(Outcome::Finished) => {
            if let Some(exp) = &spec.expect_output {
                if *exp != res.output {
                    res.status = "failed".into();
                    res.message = format!("output differs: expected {:?}, got {:?}", exp, res.output);
                    return res;
                }
            }
            res.status = "passed".into();
        }
        Err(e) => {
            res.status = if e.code == "test.assert" { "failed" } else { "error" }.into();
            res.message = e.message.clone();
            res.error = Some(e);
        }
    }
    res
}

fn parse_common(args: &[Vec<u8>]) -> Result<(Vec<PathBuf>, Option<PathBuf>, bool, Vec<String>, Option<PathBuf>, Option<PathBuf>), String> {
    let (mut paths, mut project, mut json) = (Vec::new(), None, false);
    // the `--arg` values: the program's parameters, in order
    let mut input = Vec::new();
    let (mut db, mut key) = (None::<PathBuf>, None);
    let mut data_dir = PathBuf::from("/var/lib/wmv");
    let s: Vec<String> = args.iter().map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let mut i = 0;
    while i < s.len() {
        match s[i].as_str() {
            "--json" => return Err("--json is retired: use --format json".into()),
            "--format" => {
                i += 1;
                match s.get(i).map(String::as_str) {
                    Some("json") => json = true,
                    Some("text") => json = false,
                    Some(o) => return Err(format!("--format is text or json, not {}", o)),
                    None => return Err("--format needs text or json".into()),
                }
            }
            "--data-dir" => {
                i += 1;
                data_dir = PathBuf::from(s.get(i).ok_or("--data-dir needs a directory")?);
            }
            "--project" => {
                i += 1;
                project = Some(PathBuf::from(s.get(i).ok_or("--project needs a directory")?));
            }
            "--db" => {
                i += 1;
                let n = s.get(i).ok_or("--db needs a database name")?;
                db = Some(PathBuf::from(n));
            }
            "--key" => return Err("--key is retired: use --key-file".into()),
            "--key-file" => {
                i += 1;
                key = Some(PathBuf::from(s.get(i).ok_or("--key-file needs a file")?));
            }
            "--arg" => {
                i += 1;
                input.push(s.get(i).ok_or("--arg needs a value")?.clone());
            }
            "--input" => return Err("--input is removed: WebMV has no terminal, so a program is given its input as parameters: use --arg VALUE (repeat it for each parameter, in order)".into()),
            o if o.starts_with("--") => return Err(format!("unknown option {}", o)),
            o => paths.push(PathBuf::from(o)),
        }
        i += 1;
    }
    // a database is a name in the data directory (a path to a database file is still taken as it is)
    let db = db.map(|d| {
        let t = d.to_string_lossy().to_string();
        if t.contains('/') || t.ends_with(".wmv") || t.ends_with(".tfmd") { d } else { data_dir.join(d) }
    });
    Ok((paths, project, json, input, db, key))
}

/// The terminal form of each diagnostic (`error[CODE]: message`, ` --> file:line:column`, the source line, `help:`), one after another.
pub fn terminal_form(ds: &[basic_check::Diagnostic]) -> String {
    ds.iter().map(|d| d.terminal()).collect::<Vec<_>>().join("\n")
}

/// When a run stopped because a CALLed program is not in the deployment, and that program is in the project but did not
/// compile: the callee's own diagnostics in the terminal form, led by a line saying it was the callee.
pub fn callee_failure(err_message: &str, project_errors: &[basic_check::Diagnostic]) -> Option<String> {
    let name = err_message.strip_prefix("Unable to load '")?.split('\'').next()?.trim_start_matches('!').to_ascii_lowercase();
    let stem = |f: &str| Path::new(f).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let own: Vec<basic_check::Diagnostic> = project_errors.iter().filter(|d| stem(&d.file) == name).cloned().collect();
    if own.is_empty() {
        return None;
    }
    Some(format!("the CALLed program {} does not compile (the error is in {}, not in the program that was run):\n{}", name.to_uppercase(), own[0].file, terminal_form(&own)))
}

/// `wmv basic test [--project DIR] [--format json] PATH...`
pub fn run_test_cmd(args: &[Vec<u8>]) -> i32 {
    let (paths, project, json, _, _, _) = match parse_common(args) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("wmv basic test: {}", e);
            return 2;
        }
    };
    if paths.is_empty() {
        eprintln!("usage: wmv basic test [--project DIR] [--format json|text] PATH...\n  Runs every TEST program under the paths; each may have a sidecar NAME.json (clock, seed, args, files, fixtures, stubs).");
        return 2;
    }
    // a path that is not there would run no test and still end "0 passed" with success: refuse it, naming the path
    for p in &paths {
        if !p.exists() {
            eprintln!("wmv basic test: {} does not exist: nothing was run", p.display());
            return 2;
        }
    }
    let mut results: Vec<TestResult> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for p in &paths {
        files.extend(collect_files(p, false));
    }
    let root = project.clone().or_else(|| paths.first().map(|p| if p.is_dir() { p.clone() } else { p.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| PathBuf::from(".")) }));
    let mut opts = CompileOptions::default();
    opts.check.project = basic_check::Project::new(root.clone());
    let (dep, derrs) = match &root {
        Some(r) => Deployment::from_dir(r, &opts),
        None => (Deployment::new(), Vec::new()),
    };
    let dep = Arc::new(dep);
    // programs of the project that do not compile are named, but only a test that calls one fails
    let bad = 0;
    if !derrs.is_empty() && !json {
        let files: std::collections::BTreeSet<&str> = derrs.iter().map(|d| d.file.as_str()).collect();
        eprintln!("note: {} project program(s) do not compile and cannot be CALLed (the first):\n{}", files.len(), derrs[0].terminal());
    }
    for f in files {
        let Some(src) = read_source(&f) else { continue };
        let mut o = opts.clone();
        o.check.path = Some(f.clone());
        let name = f.to_string_lossy().to_string();
        match compile(&name, &src, &o) {
            Err(ds) => {
                if src.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with("test ")) {
                    results.push(TestResult { name: name.clone(), file: name.clone(), status: "error".into(), error: None, output: String::new(), executed: 0, total: 0, missed: vec![], warnings: vec![], invalid: Default::default(), message: if json { ds.iter().map(|d| d.text()).collect::<Vec<_>>().join("; ") } else { terminal_form(&ds) } });
                }
            }
            Ok(c) => {
                if c.program.kind != Kind::Test {
                    continue;
                }
                let spec_path = f.with_extension("json");
                match load_spec(&spec_path) {
                    Ok(spec) => results.push(run_test_program(Arc::new(c.program), dep.clone(), spec, &name)),
                    Err(e) => results.push(TestResult { name: c.program.name.clone(), file: name, status: "error".into(), error: None, output: String::new(), executed: 0, total: 0, missed: vec![], warnings: vec![], invalid: Default::default(), message: e }),
                }
            }
        }
    }
    let passed = results.iter().filter(|r| r.passed()).count();
    let failed = results.iter().filter(|r| r.status == "failed").count();
    let errors = results.iter().filter(|r| r.status == "error").count();
    if json {
        let mut o = String::from("{\"tests\":[");
        for (i, r) in results.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str(&r.to_json());
        }
        o.push_str(&format!("],\"passed\":{},\"failed\":{},\"errors\":{}}}\n", passed, failed, errors));
        use std::io::Write;
        let so = std::io::stdout();
        let mut l = so.lock();
        let _ = l.write_all(o.as_bytes());
        let _ = l.flush();
    } else {
        for r in &results {
            println!("{:<7} {}  ({})", r.status.to_uppercase(), r.name, r.file);
            if !r.passed() {
                println!("        {}", r.message);
                if let Some(e) = &r.error {
                    println!("        at line {} of {}", e.line, e.program);
                }
            }
        }
        println!("{} passed, {} failed, {} errors", passed, failed, errors);
    }
    i32::from(failed + errors + bad > 0)
}

/// `wmv basic convert PATH... [--write] [--json]`: the converter of batch 2a, with the compiler's own opinion of each
/// rewrite (a rewrite after which the compiler finds an error the program did not have is not written).
pub fn run_convert_cmd(args: &[String]) -> i32 {
    let compiler = |file: &str, src: &str, o: &basic_check::Options| -> Vec<basic_check::Diagnostic> {
        let co = CompileOptions { check: o.clone() };
        match compile(file, src, &co) {
            Ok(_) => Vec::new(),
            Err(ds) => ds,
        }
    };
    basic_check::cli::run_with("wmv basic", args, Some(&compiler))
}

/// `wmv basic run FILE [--project DIR] [--db NAME] [--data-dir DIR] [--key-file FILE] [--arg VALUE]... [--format json|text]`
pub fn run_basic_cmd(args: &[Vec<u8>]) -> i32 {
    let Some((first, rest)) = args.split_first() else {
        eprintln!("usage: wmv basic run FILE [--project DIR] [--db NAME] [--data-dir DIR] [--key-file FILE] [--arg VALUE]... [--format json|text]");
        return 2;
    };
    if first.as_slice() == b"test" {
        return run_test_cmd(rest);
    }
    if first.as_slice() != b"run" {
        eprintln!("wmv basic: unknown command {:?}; the commands are run, check, lint, fmt, convert, test, describe and explain", String::from_utf8_lossy(first));
        return 2;
    }
    let (paths, project, json, input, db_path, key) = match parse_common(rest) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("wmv basic run: {}", e);
            return 2;
        }
    };
    let Some(file) = paths.first() else {
        eprintln!("wmv basic run: a program file is needed");
        return 2;
    };
    if let Ok(m) = std::fs::metadata(file) {
        if !m.is_file() {
            eprintln!("wmv basic run: {} is not a regular file: a program is a file of source text", file.display());
            return 2;
        }
    }
    let Some(src) = read_source(file) else {
        eprintln!("wmv basic run: cannot read {}", file.display());
        return 2;
    };
    let root = project.or_else(|| file.parent().map(|p| p.to_path_buf()));
    let mut opts = CompileOptions::default();
    opts.check.project = basic_check::Project::new(root.clone());
    opts.check.path = Some(file.clone());
    let fname = file.to_string_lossy().to_string();
    // the database is opened first: the compiler is given its catalog, so what the check refuses with a catalog (`order<3>` on a
    // file that has field names) is refused here too, before the program runs
    let mut opened: Option<Arc<db::Database>> = None;
    let mut main_opts = opts.clone();
    if let Some(base) = &db_path {
        let paths = db::Paths::from_arg(base);
        let mk = match db::master::resolve(key.as_deref(), &paths.base, false) {
            Ok((k, _)) => k,
            Err(u) => {
                eprintln!("wmv basic run: cannot read the master key file {}: {}", u.path.display(), u.reason);
                return 2;
            }
        };
        let d = match db::Database::open(&paths.base, &mk) {
            Ok(d) => Arc::new(d),
            Err(e) => {
                eprintln!("wmv basic run: cannot open the database: {}", e);
                return 2;
            }
        };
        let st = d.catalog().state();
        main_opts.check.catalog = compile_catalog(&st);
        opened = Some(d);
    }
    let compiled = match compile(&fname, &src, &main_opts) {
        Ok(c) => c,
        Err(ds) => {
            // the terminal form, as `wmv basic check` shows; `--format json` keeps the data form
            if json {
                for d in &ds {
                    eprintln!("{}", d.text());
                }
            } else {
                eprint!("{}", terminal_form(&ds));
            }
            return 1;
        }
    };
    let (mut dep, project_errors) = match &root {
        Some(r) => Deployment::from_dir(r, &opts),
        None => (Deployment::new(), Vec::new()),
    };
    let prog = Arc::new(compiled.program);
    dep.insert(&prog.name.clone(), (*prog).clone());
    // `--arg` fills the program's parameters in order, as a job's args do
    if input.len() > prog.params.len() {
        eprintln!(
            "wmv basic run: {} --arg value(s) were given but the program takes {} parameter(s): declare them with `subroutine {}(a, b)`",
            input.len(),
            prog.params.len(),
            prog.name
        );
        return 2;
    }
    let mut vm = Vm::new(Config::default(), Arc::new(dep), prog, input);
    vm.set_output(Box::new(StdoutOutput));
    let _keep;
    if let Some(d) = opened {
        // (DF-74, S4) `wmv basic run` on an opened database is the local operator, as the command line without `--user`
        let mut session = d.session();
        session.set_readable(Some(txn::all_readable()));
        vm.set_db(DbContext { db: d.txn().clone(), session, catalog: d.catalog().clone() });
        _keep = d;
    }
    let outcome = vm.run();
    // the run's count of Invalid values (shown only when there were some)
    let c = vm.invalid_counts();
    if c.total() > 0 {
        eprintln!("invalid values: {} read, {} made, {} written", c.read, c.made, c.written);
    }
    match outcome {
        Ok(Outcome::Finished) => {
            for w in vm.warnings() {
                eprintln!("{}", w);
            }
            0
        }
        Err(e) => {
            if let Some(why) = callee_failure(&e.message, &project_errors) {
                eprintln!("{}", why);
            }
            if json {
                println!("{}", e.to_json());
            } else {
                eprintln!("{}", e);
                for s in &e.stack {
                    eprintln!("  called from {} line {}", s.program, s.line);
                }
            }
            1
        }
    }
}
