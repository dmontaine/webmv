// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Deployments (BASIC design section 1; studio API sections 1 and 4).  A deployment is a numbered
//! VERSION: program sources, the project's JSON files (forms, apps, queries) and the forms as
//! they were resolved at deploy time ("frozen").  Deploying stores a CANDIDATE; nothing changes
//! for anyone else.  ONE version per database is LIVE, and every run - API calls, jobs, computed
//! fields - uses it; promoting a version moves the live pointer in one atomic batch.  A run that
//! began on a version holds its `Arc<Loaded>` and never sees another.  Rollback is promoting an
//! older kept version.  Nothing compiled is stored: programs are compiled in memory and cached
//! by (source digest, catalog version).
//!
//! Storage, one kind of record in each keyspace: `DEPLOYMENT` holds the one record `meta`,
//! `{"live": N, "latest": M}`; version N is `v/<N>/meta` in `DEPLOY_VERSIONS`,
//! `v/<N>/src/<program>` in `PROGRAMS`, `v/<N>/file/<kind>/<name>` in `PROJECT_FILES` and
//! `v/<N>/frozen` in `DEPLOY_FROZEN`.  The layout before candidates (`src/<name>` in `PROGRAMS`
//! and `{"version": N}` in `DEPLOYMENT`) is migrated the first time a registry opens it: that
//! deployment becomes version 1, live.

use crate::{audit_entry, now_ms, valid_name, KEY_META, MAX_PROGRAMS, MAX_SOURCE};
use store::ks::{DEPLOYMENT, DEPLOY_FROZEN, DEPLOY_VERSIONS, PROGRAMS, PROJECT_FILES};
use auth::jx::{self, Get};
use basic_check::Diagnostic;
use basic_compile::{compile, CompileOptions, Deployment, Kind, Program};
use basic_syntax::codes::Severity;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use store::{Batch, Direction};
use text::json::{self, Json};

/// How many versions are kept besides the live one unless the system setting says otherwise.
pub const DEFAULT_KEEP: usize = limits::DEPLOYMENTS_KEEP as usize;

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub name: String,
    pub ty: Option<String>,
    /// `in`, `out` or `inout`.
    pub dir: &'static str,
}

/// What is known of one deployed program without running it.
#[derive(Debug, Clone)]
pub struct ProgInfo {
    pub name: String,
    pub kind: &'static str,
    pub api: bool,
    pub runs_as: Option<String>,
    /// The BLAKE2b digest of the source, lower-case hex: what a trust names.
    pub digest: String,
    pub params: Vec<ParamInfo>,
    pub bytes: usize,
}

impl ProgInfo {
    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("name", jx::s(&self.name)),
            ("kind", jx::s(self.kind)),
            ("api", Json::Bool(self.api)),
            ("runs_as", self.runs_as.as_deref().map_or(Json::Null, jx::s)),
            ("digest", jx::s(&self.digest)),
            ("bytes", jx::n(self.bytes as u64)),
            (
                "params",
                Json::Arr(
                    self.params
                        .iter()
                        .map(|p| jx::obj(vec![("name", jx::s(&p.name)), ("type", p.ty.as_deref().map_or(Json::Null, jx::s)), ("direction", jx::s(p.dir))]))
                        .collect(),
                ),
            ),
        ])
    }
}

/// One JSON file of a project: a form, an app, a saved query or a report, named by its file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    /// `form`, `app`, `query` or `report`.
    pub kind: String,
    pub name: String,
    pub text: String,
}

/// One deployment, compiled: what a run resolves its CALLs against.
pub struct Loaded {
    /// 0 when the database has no live deployment at all.
    pub version: u64,
    pub catalog_version: u64,
    pub deployment: Arc<Deployment>,
    pub infos: BTreeMap<String, ProgInfo>,
    /// Programs that no longer compile (after a catalog change, say): named with the reason; they are not callable.
    pub problems: Vec<String>,
    /// The project's forms, apps and queries as deployed.
    pub files: Vec<ProjectFile>,
    /// The forms as resolved at deploy time (JSON text, an array), with the version.
    pub frozen: Option<String>,
    /// The digest of the whole version (sources, files, frozen forms).
    pub digest: String,
}

impl Loaded {
    /// What is in the version, each thing with a digest: `program/name`, `form/name`, ... and
    /// `frozen/name` for each frozen form.  Two versions are compared through it.
    pub fn manifest(&self) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        for (n, i) in &self.infos {
            m.insert(format!("program/{}", n), i.digest.clone());
        }
        for f in &self.files {
            m.insert(format!("{}/{}", f.kind, f.name), crate::hex(&crypto::hash(f.text.as_bytes())));
        }
        if let Some(Json::Arr(forms)) = self.frozen.as_deref().and_then(|t| json::parse(t).ok()) {
            for f in forms {
                if let Some(n) = f.str("name") {
                    m.insert(format!("frozen/{}", n), crate::hex(&crypto::hash(f.to_text().as_bytes())));
                }
            }
        }
        m
    }

    pub fn file(&self, kind: &str, name: &str) -> Option<&ProjectFile> {
        self.files.iter().find(|f| f.kind == kind && f.name == name)
    }
}

#[derive(Debug)]
pub enum DeployError {
    /// Every diagnostic of every program that did not compile.
    Compile(Vec<Diagnostic>),
    Invalid(String),
    Store(String),
}

impl std::fmt::Display for DeployError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeployError::Compile(ds) => {
                for d in ds {
                    writeln!(f, "{}", d.terminal())?;
                }
                Ok(())
            }
            DeployError::Invalid(m) | DeployError::Store(m) => write!(f, "{}", m),
        }
    }
}

#[derive(Debug)]
pub enum PromoteError {
    NotFound(String),
    AlreadyLive(u64),
    /// The version cannot go live as things stand (its forms no longer fit the catalog).
    Refused(String),
    Store(String),
}

impl std::fmt::Display for PromoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PromoteError::AlreadyLive(v) => write!(f, "version {} is already live", v),
            PromoteError::NotFound(m) | PromoteError::Refused(m) | PromoteError::Store(m) => write!(f, "{}", m),
        }
    }
}

pub struct Deployed {
    pub loaded: Arc<Loaded>,
    pub warnings: Vec<Diagnostic>,
}

/// A promotion that happened: what was live and what is live now.
pub struct Promoted {
    pub from: u64,
    pub to: u64,
    pub old: Arc<Loaded>,
    pub new: Arc<Loaded>,
}

fn diag(file: &str, code: &'static str, message: String) -> Diagnostic {
    Diagnostic { file: file.to_string(), line: 1, col: 1, start: 0, end: 0, code, severity: Severity::Error, message, fix: None, fix_declined: None, snippet: None }
}

fn kind_name(k: &Kind) -> &'static str {
    match k {
        Kind::Program => "program",
        Kind::Subroutine => "subroutine",
        Kind::Function => "function",
        Kind::Test => "test",
    }
}

fn info_of(name: &str, p: &Program, bytes: usize) -> ProgInfo {
    ProgInfo {
        name: name.to_string(),
        kind: kind_name(&p.kind),
        api: p.api,
        runs_as: p.runs_as.clone(),
        digest: crate::hex(&p.digest),
        params: p
            .params
            .iter()
            .map(|q| ParamInfo {
                name: q.name.to_ascii_uppercase(),
                ty: q.ty.clone(),
                dir: match q.dir.as_deref() {
                    Some("out") => "out",
                    Some("inout") => "inout",
                    _ => "in",
                },
            })
            .collect(),
        bytes,
    }
}

/// Compiles one program of a deployment and checks what a deployment requires beyond compiling.  `siblings` are the
/// sources of the deployment's programs: the compiler reads the signatures it needs from them (named arguments,
/// defaults, BYREF) exactly as it reads a project directory.
/// The database's live catalog as the compiler reads it (the one reader, `basic_vm::harness::compile_catalog`).
pub fn live_catalog(db: &db::Database) -> Option<basic_check::Catalog> {
    basic_vm::harness::compile_catalog(&db.catalog().state())
}

fn compile_one(name: &str, src: &str, siblings: &Arc<BTreeMap<String, String>>, deployed: bool, catalog: Option<&basic_check::Catalog>) -> Result<(Program, Vec<Diagnostic>), Vec<Diagnostic>> {
    // the catalog the program will run with (names decision 18): `o.status` is a field, `o<2>` on a described file is refused
    match compile_as(name, src, siblings, false, catalog) {
        // a program already deployed under a dotted name keeps working until `wmv basic convert`: it is read the old way, as before
        Err(ds) if deployed && ds.iter().any(|d| d.code == "B0207") => compile_as(name, src, siblings, true, None),
        r => r,
    }
}

fn compile_as(name: &str, src: &str, siblings: &Arc<BTreeMap<String, String>>, allow_dotted: bool, catalog: Option<&basic_check::Catalog>) -> Result<(Program, Vec<Diagnostic>), Vec<Diagnostic>> {
    let file = format!("{}.bas", name);
    let mut opts = CompileOptions::default();
    opts.check.catalog = catalog.cloned();
    opts.check.allow_dotted_names = allow_dotted;
    opts.check.project = basic_check::Project::from_sources(siblings.clone());
    let c = compile(&file, src, &opts)?;
    let mut p = c.program;
    p.digest = crypto::hash(src.as_bytes());
    let mut bad = Vec::new();
    if p.kind == Kind::Test {
        bad.push(diag(&file, "D0001", "a TEST program is run with `wmv basic test`; it is not deployed".into()));
    }
    // `!name` is the system catalogue's spelling of a deployed name (the `!` is not part of it)
    // the file-name rule belongs to the whole-file header form; a file whose routine is closed (`end function`) is a module (or a
    // CALLable routine by its own name), so its routine is named freely
    let header_form = basic_syntax::parse_with(src, opts.check.allow_dotted_names)
        .program
        .body
        .iter()
        .any(|s| matches!(s.kind, basic_syntax::ast::StmtKind::Header { .. }));
    if header_form && !p.name.is_empty() && !p.name.trim_start_matches('!').eq_ignore_ascii_case(name) && p.kind != Kind::Program {
        bad.push(diag(&file, "D0002", format!("the {} is named {} in its header but its file is {}: they must match, because a program is called by its file name", kind_name(&p.kind), p.name.to_uppercase(), name)));
    }
    if p.api && p.kind != Kind::Subroutine {
        bad.push(diag(&file, "D0003", "only a SUBROUTINE can be declared API".into()));
    }
    if let Some(r) = &p.runs_as {
        if p.kind == Kind::Program {
            bad.push(diag(&file, "D0004", "RUNS AS belongs on a SUBROUTINE or FUNCTION, not a PROGRAM".into()));
        }
        if let Err(m) = auth::Level::check_role(r) {
            bad.push(diag(&file, "D0005", format!("RUNS AS names the role {}: it is developer or user ({})", r, m)));
        }
    }
    if !bad.is_empty() {
        return Err(bad);
    }
    Ok((p, c.warnings))
}

// ---------------------------------------------------------------------------- stored form

/// The pointers: which version is live and the highest number given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Meta {
    pub live: u64,
    pub latest: u64,
    /// The layout before candidates: `src/<name>` and `{"version": N}`.
    legacy: bool,
}

fn vkey(v: u64, rest: &str) -> Vec<u8> {
    format!("v/{:08}/{}", v, rest).into_bytes()
}

fn vrange(v: u64) -> (Vec<u8>, Vec<u8>) {
    (format!("v/{:08}/", v).into_bytes(), format!("v/{:08}0", v).into_bytes())
}

pub fn read_meta(r: &dyn store::Rd) -> Result<Meta, String> {
    match r.get(DEPLOYMENT, KEY_META).map_err(|e| e.to_string())? {
        None => Ok(Meta::default()),
        Some(v) => {
            let t = String::from_utf8_lossy(&v).into_owned();
            let j = json::parse(&t).map_err(|e| format!("the deployment record is damaged: {}", e))?;
            if j.get("latest").is_some() {
                Ok(Meta { live: j.num("live").unwrap_or(0), latest: j.num("latest").unwrap_or(0), legacy: false })
            } else {
                let v = j.num("version").unwrap_or(0);
                Ok(Meta { live: v, latest: v, legacy: v > 0 })
            }
        }
    }
}

fn meta_bytes(m: &Meta) -> Vec<u8> {
    jx::obj(vec![("live", jx::n(m.live)), ("latest", jx::n(m.latest))]).to_text().into_bytes()
}

/// The LIVE version number (0: nothing is live).
pub fn stored_version(r: &dyn store::Rd) -> Result<u64, String> {
    Ok(read_meta(r)?.live)
}

/// What the store says of one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    pub version: u64,
    pub at: u64,
    pub by: String,
    pub programs: u64,
    pub files: u64,
    pub digest: String,
    pub promoted_at: Option<u64>,
    pub promoted_by: Option<String>,
}

impl VersionInfo {
    fn to_meta_json(&self) -> Json {
        let mut v = vec![
            ("version", jx::n(self.version)),
            ("at", jx::n(self.at)),
            ("by", jx::s(&self.by)),
            ("programs", jx::n(self.programs)),
            ("files", jx::n(self.files)),
            ("digest", jx::s(&self.digest)),
        ];
        if let Some(t) = self.promoted_at {
            v.push(("promoted_at", jx::n(t)));
        }
        if let Some(b) = &self.promoted_by {
            v.push(("promoted_by", jx::s(b)));
        }
        jx::obj(v)
    }

    fn from_meta_json(j: &Json) -> VersionInfo {
        VersionInfo {
            version: j.num("version").unwrap_or(0),
            at: j.num("at").unwrap_or(0),
            by: j.str("by").unwrap_or("").to_string(),
            programs: j.num("programs").or_else(|| j.num("count")).unwrap_or(0),
            files: j.num("files").unwrap_or(0),
            digest: j.str("digest").unwrap_or("").to_string(),
            promoted_at: j.num("promoted_at"),
            promoted_by: j.str("promoted_by").map(str::to_string),
        }
    }
}

/// Everything stored of one version.
pub struct VersionData {
    pub info: VersionInfo,
    pub sources: BTreeMap<String, String>,
    pub files: Vec<ProjectFile>,
    pub frozen: Option<String>,
}

/// The digest of a whole version: sources, project files, frozen forms.
pub fn version_digest(sources: &BTreeMap<String, String>, files: &[ProjectFile], frozen: Option<&str>) -> String {
    let mut text = String::new();
    for (n, s) in sources {
        text.push_str(&format!("p\0{}\0{}\n", n, crate::hex(&crypto::hash(s.as_bytes()))));
    }
    let mut fs: Vec<&ProjectFile> = files.iter().collect();
    fs.sort_by(|a, b| (&a.kind, &a.name).cmp(&(&b.kind, &b.name)));
    for f in fs {
        text.push_str(&format!("f\0{}\0{}\0{}\n", f.kind, f.name, crate::hex(&crypto::hash(f.text.as_bytes()))));
    }
    if let Some(z) = frozen {
        text.push_str(&format!("z\0{}\n", crate::hex(&crypto::hash(z.as_bytes()))));
    }
    crate::hex(&crypto::hash(text.as_bytes()))
}

/// The versions the store holds, newest first.
pub fn list_versions(r: &dyn store::Rd) -> Result<Vec<VersionInfo>, String> {
    let rows = r.range(DEPLOY_VERSIONS, Some(b"v/"), Some(b"v0"), Direction::Forward, None).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (k, v) in rows {
        let key = String::from_utf8_lossy(&k).into_owned();
        if !key.ends_with("/meta") || key.matches('/').count() != 2 {
            continue;
        }
        let j = json::parse(&String::from_utf8_lossy(&v)).map_err(|e| format!("a version record is damaged: {}", e))?;
        out.push(VersionInfo::from_meta_json(&j));
    }
    out.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(out)
}

fn utf8(name: &str, v: Vec<u8>) -> Result<String, String> {
    String::from_utf8(v).map_err(|_| format!("{} is not valid UTF-8", name))
}

/// One version's data; None when it is not kept (never existed, or pruned).
pub fn read_version(r: &dyn store::Rd, meta: &Meta, v: u64) -> Result<Option<VersionData>, String> {
    if meta.legacy {
        if v != meta.live {
            return Ok(None);
        }
        let rows = r.range(PROGRAMS, Some(b"src/"), Some(b"src0"), Direction::Forward, None).map_err(|e| e.to_string())?;
        let mut sources = BTreeMap::new();
        for (k, val) in rows {
            let name = String::from_utf8_lossy(&k[4..]).into_owned();
            let src = utf8(&format!("the source of {}", name), val)?;
            sources.insert(name, src);
        }
        let digest = version_digest(&sources, &[], None);
        let info = VersionInfo { version: v, at: 0, by: String::new(), programs: sources.len() as u64, files: 0, digest, promoted_at: None, promoted_by: None };
        return Ok(Some(VersionData { info, sources, files: Vec::new(), frozen: None }));
    }
    let Some(m) = r.get(DEPLOY_VERSIONS, &vkey(v, "meta")).map_err(|e| e.to_string())? else { return Ok(None) };
    let info = VersionInfo::from_meta_json(&json::parse(&String::from_utf8_lossy(&m)).map_err(|e| format!("version {} is damaged: {}", v, e))?);
    let mut sources = BTreeMap::new();
    let prefix = format!("v/{:08}/src/", v);
    let end = format!("v/{:08}/src0", v);
    for (k, val) in r.range(PROGRAMS, Some(prefix.as_bytes()), Some(end.as_bytes()), Direction::Forward, None).map_err(|e| e.to_string())? {
        let name = String::from_utf8_lossy(&k[prefix.len()..]).into_owned();
        sources.insert(name.clone(), utf8(&format!("the source of {}", name), val)?);
    }
    let mut files = Vec::new();
    let fprefix = format!("v/{:08}/file/", v);
    let fend = format!("v/{:08}/file0", v);
    for (k, val) in r.range(PROJECT_FILES, Some(fprefix.as_bytes()), Some(fend.as_bytes()), Direction::Forward, None).map_err(|e| e.to_string())? {
        let rest = String::from_utf8_lossy(&k[fprefix.len()..]).into_owned();
        if let Some((kind, name)) = rest.split_once('/') {
            files.push(ProjectFile { kind: kind.to_string(), name: name.to_string(), text: utf8(&rest, val)? });
        }
    }
    let frozen = match r.get(DEPLOY_FROZEN, &vkey(v, "frozen")).map_err(|e| e.to_string())? {
        Some(z) => Some(utf8("the frozen forms", z)?),
        None => None,
    };
    Ok(Some(VersionData { info, sources, files, frozen }))
}

/// The LIVE sources of a view, with the live version (0 and nothing when none is live).
pub fn read_sources(r: &dyn store::Rd) -> Result<(u64, BTreeMap<String, String>), String> {
    let meta = read_meta(r)?;
    if meta.live == 0 {
        return Ok((0, BTreeMap::new()));
    }
    let d = read_version(r, &meta, meta.live)?.ok_or_else(|| format!("the live version {} is missing", meta.live))?;
    Ok((meta.live, d.sources))
}

/// The compiled programs of a database, kept current.  One per open database.
pub struct Registry {
    scope: u64,
    cache: Mutex<HashMap<([u8; 32], u64), Arc<Program>>>,
    cur: Mutex<Option<Arc<Loaded>>>,
    /// Versions other than the live one that were loaded (previews, the diff of a promotion).
    others: Mutex<HashMap<(u64, u64), Arc<Loaded>>>,
    /// Loads, deploys and promotions take turns.
    gate: Mutex<()>,
    keep: AtomicUsize,
}

/// A bundle's programs, compiled, with every diagnostic: what is checked before anything is stored.
pub struct Prepared {
    pub compiled: Vec<(String, String, Program)>,
    pub warnings: Vec<Diagnostic>,
    pub diags: Vec<Diagnostic>,
    /// Every program name in the bundle, compiled or not.
    pub names: Vec<String>,
}

impl Prepared {
    /// What is known of each program that compiled.
    pub fn infos(&self) -> BTreeMap<String, ProgInfo> {
        self.compiled.iter().map(|(n, s, p)| (n.clone(), info_of(n, p, s.len()))).collect()
    }
}

impl Registry {
    /// `scope` is the database's catalog scope: the computed fields of that database call the
    /// programs of this registry.
    pub fn new(scope: u64) -> Registry {
        Registry { scope, cache: Mutex::new(HashMap::new()), cur: Mutex::new(None), others: Mutex::new(HashMap::new()), gate: Mutex::new(()), keep: AtomicUsize::new(DEFAULT_KEEP) }
    }

    /// The command line runs what the server runs (names decision 11): a process that opens a database itself (the server is stopped)
    /// loads the database's LIVE deployment, so a formula that calls a `safe` function gives the same value as through the API.  With
    /// no deployment live there is nothing to load: a formula that calls a `safe` function is then refused naming it.
    pub fn load_live(db: &db::Database) {
        let cat = db.catalog();
        let _ = Registry::new(cat.scope).current(db, cat.state().version);
    }

    /// How many versions are kept besides the live one (the system setting).
    pub fn set_keep(&self, n: usize) {
        self.keep.store(n.max(1), Ordering::SeqCst);
    }

    fn publish(&self, l: &Arc<Loaded>) {
        *self.cur.lock().unwrap_or_else(|e| e.into_inner()) = Some(l.clone());
        basic_vm::computed::set_scope_deployment(self.scope, l.deployment.clone());
    }

    /// Runs `f` with the programs of the version `l` as the ones the computed fields of this database may call (what applying the
    /// version's file declarations needs: its formulas call its `safe` functions), then puts the live programs back.
    pub fn with_candidate<R>(&self, db: &db::Database, l: &Arc<Loaded>, catalog_version: u64, f: impl FnOnce() -> R) -> R {
        let live = self.current(db, catalog_version).ok();
        basic_vm::computed::set_scope_deployment(self.scope, l.deployment.clone());
        let r = f();
        if let Some(live) = live {
            basic_vm::computed::set_scope_deployment(self.scope, live.deployment.clone());
        }
        r
    }

    /// Compiles and checks the programs of a bundle; nothing is stored.  `Err` is for a bundle
    /// that is not even well formed (a bad name, a duplicate, too large); compile problems are
    /// in `diags`.
    pub fn prepare(bundle: &[(String, String)]) -> Result<Prepared, DeployError> {
        Registry::prepare_with(bundle, None)
    }

    /// The same, compiling each program against `catalog` (the one the deployment will leave live).
    pub fn prepare_with(bundle: &[(String, String)], catalog: Option<&basic_check::Catalog>) -> Result<Prepared, DeployError> {
        if bundle.len() > MAX_PROGRAMS {
            return Err(DeployError::Invalid(format!("a deployment holds at most {} programs", MAX_PROGRAMS)));
        }
        let mut seen: HashMap<String, ()> = HashMap::new();
        let mut p = Prepared { compiled: Vec::new(), warnings: Vec::new(), diags: Vec::new(), names: Vec::new() };
        let siblings: Arc<BTreeMap<String, String>> = Arc::new(bundle.iter().map(|(n, s)| (n.to_ascii_lowercase(), s.clone())).collect());
        for (raw, src) in bundle {
            let name = raw.to_ascii_lowercase();
            if !valid_name(&name) {
                return Err(DeployError::Invalid(format!("{:?} is not a program name: letters, digits and . _ $ % - up to 64", raw)));
            }
            if seen.insert(name.clone(), ()).is_some() {
                return Err(DeployError::Invalid(format!("the program {} is in the bundle twice (names are not case sensitive)", name)));
            }
            if src.len() > MAX_SOURCE {
                return Err(DeployError::Invalid(format!("{} is larger than {} bytes", name, MAX_SOURCE)));
            }
            p.names.push(name.clone());
            match compile_one(&name, src, &siblings, false, catalog) {
                Ok((prog, w)) => {
                    p.warnings.extend(w);
                    p.compiled.push((name, src.clone(), prog));
                }
                Err(ds) => p.diags.extend(ds),
            }
        }
        Ok(p)
    }

    fn build(&self, version: u64, catalog_version: u64, data: &VersionData, catalog: Option<&basic_check::Catalog>) -> Loaded {
        let mut dep = Deployment::new();
        let mut infos = BTreeMap::new();
        let mut problems = Vec::new();
        let siblings: Arc<BTreeMap<String, String>> = Arc::new(data.sources.clone());
        for (name, src) in &data.sources {
            // what a program compiles to depends on the signatures of the programs it calls: the key holds the whole version
            let mut keyed = crypto::hash(src.as_bytes()).to_vec();
            keyed.extend_from_slice(data.info.digest.as_bytes());
            let digest = crypto::hash(&keyed);
            let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&(digest, catalog_version)).cloned();
            let prog = match cached {
                Some(p) => p,
                None => match compile_one(name, src, &siblings, true, catalog) {
                    Ok((p, _)) => {
                        let p = Arc::new(p);
                        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                        if c.len() > 20_000 {
                            c.clear();
                        }
                        c.insert((digest, catalog_version), p.clone());
                        p
                    }
                    Err(ds) => {
                        problems.push(format!("{}: {}", name, ds.first().map(|d| format!("{} {}", d.code, d.message)).unwrap_or_default()));
                        continue;
                    }
                },
            };
            infos.insert(name.clone(), info_of(name, &prog, src.len()));
            dep.insert(name, (*prog).clone());
        }
        dep.set_sources(siblings.clone());
        Loaded {
            version,
            catalog_version,
            deployment: Arc::new(dep),
            infos,
            problems,
            files: data.files.clone(),
            frozen: data.frozen.clone(),
            digest: version_digest(&data.sources, &data.files, data.frozen.as_deref()),
        }
    }

    /// Loads version `v` from a view (no turn taken: the caller holds the gate or does not need it).
    fn load_in(&self, r: &dyn store::Rd, meta: &Meta, v: u64, catalog_version: u64, catalog: Option<&basic_check::Catalog>) -> Result<Arc<Loaded>, String> {
        if v == 0 {
            let empty = VersionData { info: VersionInfo { version: 0, at: 0, by: String::new(), programs: 0, files: 0, digest: String::new(), promoted_at: None, promoted_by: None }, sources: BTreeMap::new(), files: Vec::new(), frozen: None };
            return Ok(Arc::new(self.build(0, catalog_version, &empty, catalog)));
        }
        let data = read_version(r, meta, v)?.ok_or_else(|| format!("version {} is not kept (the live version and the last {} are)", v, self.keep.load(Ordering::SeqCst)))?;
        Ok(Arc::new(self.build(v, catalog_version, &data, catalog)))
    }

    /// Brings the layout before candidates up to date: that deployment becomes version 1, live.
    fn ensure_layout(&self, db: &db::Database) -> Result<(), String> {
        let store = db.store();
        if !read_meta(store.as_ref())?.legacy {
            return Ok(());
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let snap = store.snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        if !meta.legacy {
            return Ok(());
        }
        let data = read_version(&snap.as_ref(), &meta, meta.live)?.ok_or_else(|| "the deployment to migrate is missing".to_string())?;
        let old = snap.range(DEPLOYMENT, Some(b"meta"), Some(b"meta\0"), Direction::Forward, None).map_err(|e| e.to_string())?;
        let (at, by) = old.first().and_then(|(_, v)| json::parse(&String::from_utf8_lossy(v)).ok()).map(|j| (j.num("at").unwrap_or(0), j.str("by").unwrap_or("").to_string())).unwrap_or((0, String::new()));
        let mut batch = Batch::new();
        for name in data.sources.keys() {
            batch.delete(PROGRAMS, format!("src/{}", name).as_bytes());
        }
        for (name, src) in &data.sources {
            batch.put(PROGRAMS, &vkey(1, &format!("src/{}", name)), src.as_bytes());
        }
        let info = VersionInfo { version: 1, at, by: by.clone(), programs: data.sources.len() as u64, files: 0, digest: data.info.digest.clone(), promoted_at: Some(now_ms()), promoted_by: Some("migration".to_string()) };
        batch.put(DEPLOY_VERSIONS, &vkey(1, "meta"), info.to_meta_json().to_text().as_bytes());
        batch.put(DEPLOYMENT, KEY_META, &meta_bytes(&Meta { live: 1, latest: 1, legacy: false }));
        let entry = audit_entry(db.name(), "migration", "local", &format!("deployments migrated: the deployment (version {}) became version 1, live", meta.live), journal::audit::Action::Write, None);
        db.commit(batch, &[entry]).map_err(|e| format!("the deployments could not be migrated: {}", e))?;
        *self.cur.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    /// The LIVE deployment as it stands now.  A run takes this once, when it starts, and keeps
    /// it.  It is read again when the live version moved (another process promoted) or the
    /// catalog changed (every program is compiled again, and those that no longer compile are
    /// reported).
    pub fn current(&self, db: &db::Database, catalog_version: u64) -> Result<Arc<Loaded>, String> {
        self.ensure_layout(db)?;
        let store = db.store();
        let live = read_meta(store.as_ref())?.live;
        if let Some(c) = self.cur.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if c.version == live && c.catalog_version == catalog_version {
                return Ok(c);
            }
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let snap = store.snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        if let Some(c) = self.cur.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if c.version == meta.live && c.catalog_version == catalog_version {
                return Ok(c);
            }
        }
        let l = self.load_in(&snap.as_ref(), &meta, meta.live, catalog_version, live_catalog(db).as_ref())?;
        // DF-27 (FD27-14): one line for each program that does not compile under this version - its name and its code, never its text
        for p in &l.problems {
            let (name, rest) = p.split_once(": ").unwrap_or((p.as_str(), ""));
            let code = rest.split_whitespace().next().unwrap_or("");
            // (DF-32, E2: B0159 is in the batch, so `convert`; B0160 is not, so it says "check": a person writes the call)
            let fix = if basic_check::removed::BATCH_CODES.contains(&code) { "wmv basic convert" } else { "wmv basic check" };
            eprintln!("wmv: the deployed program {} does not compile under this version ({}): see `{} {}`", name, code, fix, name);
        }
        self.publish(&l);
        Ok(l)
    }

    /// Any kept version, live or candidate, loaded without making it live (a preview, a diff).
    pub fn load_version(&self, db: &db::Database, v: u64, catalog_version: u64) -> Result<Arc<Loaded>, String> {
        self.ensure_layout(db)?;
        let meta = read_meta(db.store().as_ref())?;
        if v == meta.live {
            return self.current(db, catalog_version);
        }
        if let Some(l) = self.others.lock().unwrap_or_else(|e| e.into_inner()).get(&(v, catalog_version)) {
            return Ok(l.clone());
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let snap = db.store().snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        let l = self.load_in(&snap.as_ref(), &meta, v, catalog_version, live_catalog(db).as_ref())?;
        let mut o = self.others.lock().unwrap_or_else(|e| e.into_inner());
        if o.len() > 32 {
            o.clear();
        }
        o.insert((v, catalog_version), l.clone());
        Ok(l)
    }

    /// The versions the database holds, newest first, with which is live.
    pub fn versions(&self, db: &db::Database) -> Result<(Meta, Vec<VersionInfo>), String> {
        self.ensure_layout(db)?;
        let snap = db.store().snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        Ok((meta, list_versions(&snap.as_ref())?))
    }

    /// Adds the deletes that keep the live version and the last `keep` ones.
    fn prune(&self, r: &dyn store::Rd, meta: &Meta, adding: u64, batch: &mut Batch) -> Result<(), String> {
        let mut have: Vec<u64> = list_versions(r)?.into_iter().map(|v| v.version).collect();
        if !have.contains(&adding) {
            have.push(adding);
        }
        have.sort_unstable_by(|a, b| b.cmp(a));
        let keep = self.keep.load(Ordering::SeqCst);
        let mut kept: Vec<u64> = have.iter().copied().take(keep).collect();
        if meta.live > 0 && !kept.contains(&meta.live) {
            kept.push(meta.live);
        }
        for v in have.into_iter().filter(|v| !kept.contains(v)) {
            let (lo, hi) = vrange(v);
            for space in [PROGRAMS, PROJECT_FILES, DEPLOY_VERSIONS, DEPLOY_FROZEN] {
                for (k, _) in r.range(space, Some(&lo), Some(&hi), Direction::Forward, None).map_err(|e| e.to_string())? {
                    batch.delete(space, &k);
                }
            }
        }
        Ok(())
    }

    /// Stores the prepared programs, the project files and the frozen forms as the next version,
    /// a CANDIDATE: nothing changes for anyone else.  One atomic batch with its audit entry.
    pub fn store_candidate(&self, db: &db::Database, prep: Prepared, files: Vec<ProjectFile>, frozen: Option<String>, actor: &str, client: &str, catalog_version: u64) -> Result<Deployed, DeployError> {
        if !prep.diags.is_empty() {
            return Err(DeployError::Compile(prep.diags));
        }
        self.ensure_layout(db).map_err(DeployError::Store)?;
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let store = db.store();
        let mut meta = read_meta(store.as_ref()).map_err(DeployError::Store)?;
        let version = meta.latest + 1;
        let sources: BTreeMap<String, String> = prep.compiled.iter().map(|(n, s, _)| (n.clone(), s.clone())).collect();
        let digest = version_digest(&sources, &files, frozen.as_deref());
        let mut batch = Batch::new();
        let mut listing = Vec::new();
        for (name, src, p) in &prep.compiled {
            batch.put(PROGRAMS, &vkey(version, &format!("src/{}", name)), src.as_bytes());
            listing.push(jx::obj(vec![("name", jx::s(name)), ("digest", jx::s(&crate::hex(&p.digest)))]));
        }
        for f in &files {
            batch.put(PROJECT_FILES, &vkey(version, &format!("file/{}/{}", f.kind, f.name)), f.text.as_bytes());
        }
        if let Some(z) = &frozen {
            batch.put(DEPLOY_FROZEN, &vkey(version, "frozen"), z.as_bytes());
        }
        let info = VersionInfo { version, at: now_ms(), by: actor.to_string(), programs: prep.compiled.len() as u64, files: files.len() as u64, digest: digest.clone(), promoted_at: None, promoted_by: None };
        batch.put(DEPLOY_VERSIONS, &vkey(version, "meta"), info.to_meta_json().to_text().as_bytes());
        meta.latest = version;
        batch.put(DEPLOYMENT, KEY_META, &meta_bytes(&meta));
        self.prune(store.as_ref(), &meta, version, &mut batch).map_err(DeployError::Store)?;
        let after = jx::obj(vec![
            ("version", jx::n(version)),
            ("state", jx::s("candidate")),
            ("digest", jx::s(&digest)),
            ("programs", Json::Arr(listing)),
            ("files", jx::n(files.len() as u64)),
        ])
        .to_text()
        .into_bytes();
        let entry = audit_entry(db.name(), actor, client, &format!("deploy v{} (candidate)", version), journal::audit::Action::Write, Some(after));
        db.commit(batch, &[entry]).map_err(|e| DeployError::Store(format!("the deployment could not be written: {}", e)))?;
        // The same programs, compiled once; not published: a candidate is not what runs.
        let mut dep = Deployment::new();
        let mut infos = BTreeMap::new();
        dep.set_sources(Arc::new(prep.compiled.iter().map(|(n, s, _)| (n.to_ascii_lowercase(), s.clone())).collect()));
        for (name, src, p) in prep.compiled {
            let arc = Arc::new(p);
            self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert((arc.digest, catalog_version), arc.clone());
            infos.insert(name.clone(), info_of(&name, &arc, src.len()));
            dep.insert(&name, (*arc).clone());
        }
        let loaded = Arc::new(Loaded { version, catalog_version, deployment: Arc::new(dep), infos, problems: Vec::new(), files, frozen, digest });
        {
            // a version this deploy pruned must not stay loadable from the cache
            let mut o = self.others.lock().unwrap_or_else(|e| e.into_inner());
            o.clear();
            o.insert((version, catalog_version), loaded.clone());
        }
        Ok(Deployed { loaded, warnings: prep.warnings })
    }

    /// Makes `version` the live one, atomically: one batch moves the pointer (and prunes), so a
    /// run that began before it finishes on the old version and every run that begins after it
    /// - API calls, jobs, computed fields - uses the new one.  `verify` is the caller's last
    /// check of the version against the catalog as it stands; its message refuses the promotion.
    pub fn promote(&self, db: &db::Database, version: u64, actor: &str, client: &str, catalog_version: u64, verify: &dyn Fn(&Loaded) -> Result<(), String>) -> Result<Promoted, PromoteError> {
        self.ensure_layout(db).map_err(PromoteError::Store)?;
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let store = db.store();
        let snap = store.snapshot().map_err(|e| PromoteError::Store(e.to_string()))?;
        let mut meta = read_meta(&snap.as_ref()).map_err(PromoteError::Store)?;
        if version == meta.live && version != 0 {
            return Err(PromoteError::AlreadyLive(version));
        }
        let Some(data) = read_version(&snap.as_ref(), &meta, version).map_err(PromoteError::Store)? else {
            return Err(PromoteError::NotFound(format!("there is no version {} (versions kept: the live one and the last {})", version, self.keep.load(Ordering::SeqCst))));
        };
        let cat = live_catalog(db);
        let old = self.load_in(&snap.as_ref(), &meta, meta.live, catalog_version, cat.as_ref()).map_err(PromoteError::Store)?;
        let new = Arc::new(self.build(version, catalog_version, &data, cat.as_ref()));
        if !new.problems.is_empty() {
            return Err(PromoteError::Refused(format!("version {} has programs that do not compile now: {}", version, new.problems.join("; "))));
        }
        verify(&new).map_err(PromoteError::Refused)?;
        let from = meta.live;
        meta.live = version;
        let mut info = data.info.clone();
        info.promoted_at = Some(now_ms());
        info.promoted_by = Some(actor.to_string());
        let mut batch = Batch::new();
        batch.put(DEPLOY_VERSIONS, &vkey(version, "meta"), info.to_meta_json().to_text().as_bytes());
        batch.put(DEPLOYMENT, KEY_META, &meta_bytes(&meta));
        self.prune(&snap.as_ref(), &meta, version, &mut batch).map_err(PromoteError::Store)?;
        let after = jx::obj(vec![("from", jx::n(from)), ("to", jx::n(version)), ("digest", jx::s(&new.digest))]).to_text().into_bytes();
        let entry = audit_entry(db.name(), actor, client, &format!("promote v{} (was v{})", version, from), journal::audit::Action::Write, Some(after));
        db.commit(batch, &[entry]).map_err(|e| PromoteError::Store(format!("the promotion could not be written: {}", e)))?;
        self.publish(&new);
        self.others.lock().unwrap_or_else(|e| e.into_inner()).clear();
        Ok(Promoted { from, to: version, old, new })
    }

    /// Checks and compiles every program of `bundle` (name, source); if all compile, stores them
    /// as the next version AND makes it live (local administration, tests).  Anything wrong
    /// changes nothing and reports every diagnostic.  The API deploys candidates with
    /// `prepare` and `store_candidate`.
    pub fn deploy(&self, db: &db::Database, bundle: &[(String, String)], actor: &str, client: &str, catalog_version: u64) -> Result<Deployed, DeployError> {
        let prep = Registry::prepare(bundle)?;
        let warnings = prep.warnings.clone();
        let d = self.store_candidate(db, prep, Vec::new(), None, actor, client, catalog_version)?;
        match self.promote(db, d.loaded.version, actor, client, catalog_version, &|_| Ok(())) {
            Ok(p) => Ok(Deployed { loaded: p.new, warnings }),
            Err(e) => Err(DeployError::Store(e.to_string())),
        }
    }
}

/// What a project directory holds: programs, JSON files by kind, and what was not taken.
pub struct Project {
    pub programs: Vec<(String, String)>,
    /// The path of each program in the project (parallel to `programs`), for messages.
    pub program_paths: Vec<String>,
    pub files: Vec<ProjectFile>,
    pub skipped: Vec<String>,
    /// Files that are in the wrong place or wrongly named: reported as diagnostics by the caller.
    pub misplaced: Vec<(String, &'static str, String)>,
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {}", dir.display(), db::master::reason(&e)))?;
    let mut es: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    es.sort_by_key(|e| e.file_name());
    for e in es {
        let p = e.path();
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, out)?;
        } else if p.is_file() {
            out.push(p);
        }
    }
    Ok(())
}

/// The kinds of JSON file and where each lives: (kind, file suffix, directory).
pub const JSON_KINDS: &[(&str, &str, &str)] = &[("form", ".form.json", "forms"), ("app", ".app.json", "apps"), ("query", ".query.json", "queries"), ("report", ".report.json", "reports"), ("dashboard", ".dashboard.json", "dashboards"), ("file", ".file.json", "files"), ("diagram", ".diagram.json", "files"), ("fragment", ".fragment.json", "fragments")];

/// A file name of a project file: lower-case `[a-z0-9_]`, 1 to 64.
pub fn valid_file_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// What a project path such as `forms/orders.form.json` names: (kind, name), or the code and
/// message of why it is not a project file.
pub fn classify_project_path(path: &str) -> Result<(&'static str, String), (&'static str, String)> {
    let (dir, file) = path.split_once('/').unwrap_or(("", path));
    let Some((kind, suffix, home)) = JSON_KINDS.iter().find(|(_, suf, _)| file.ends_with(suf)) else {
        return Err(("project.misplaced", format!("{} is not a project file: forms/NAME.form.json, apps/NAME.app.json, queries/NAME.query.json, reports/NAME.report.json, dashboards/NAME.dashboard.json or fragments/NAME.fragment.json", path)));
    };
    if dir != *home || file.contains('/') {
        return Err(("project.misplaced", format!("a {} file belongs in the {}/ directory of the project", kind, home)));
    }
    let name = &file[..file.len() - suffix.len()];
    if !valid_file_name(name) {
        return Err(("project.bad_name", format!("the name of a {} is its file name: lower-case letters, digits and _, up to 64 (never folded: rename the file) (got {:?})", kind, name)));
    }
    Ok((kind, name.to_string()))
}

/// A project directory: every `.bas` file (in the directory and below, not in a hidden
/// directory) is a program named by its file name; `forms/*.form.json`, `apps/*.app.json`,
/// `queries/*.query.json` and `reports/*.report.json` are the project's forms, apps, saved queries
/// and reports, named by their file names.  A JSON file of one of these kinds outside its directory, or with a name that is not
/// lower-case `[a-z0-9_-]`, is reported in `misplaced`, not taken.
pub fn project_from_dir(dir: &std::path::Path) -> Result<Project, String> {
    let mut found = Vec::new();
    walk(dir, &mut found)?;
    let mut p = Project { programs: Vec::new(), program_paths: Vec::new(), files: Vec::new(), skipped: Vec::new(), misplaced: Vec::new() };
    for f in found {
        let shown = f.strip_prefix(dir).unwrap_or(&f).display().to_string();
        let fname = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let read = |what: &str| -> Result<String, String> {
            let bytes = std::fs::read(&f).map_err(|e| format!("cannot read {}: {}", shown, db::master::reason(&e)))?;
            String::from_utf8(bytes).map_err(|_| format!("{} {} is not valid UTF-8", what, shown))
        };
        if f.extension().is_some_and(|x| x.eq_ignore_ascii_case("bas")) {
            // a program is programs/NAME.bas, its name the file name: lower-case letters, digits and _, never folded
            let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // `formulas/FILE.bas`: the formulas of the file FILE (names stage 6), a project file of its own kind
            if f.parent() == Some(dir.join("formulas").as_path()) {
                if !valid_file_name(&name) {
                    p.misplaced.push((shown, "project.bad_name", format!("the name of a formulas file is the file it belongs to: lower-case letters, digits and _, up to 64 (got {:?})", name)));
                    continue;
                }
                p.files.push(ProjectFile { kind: "formulas".to_string(), name, text: read("formulas")? });
                continue;
            }
            if f.parent() != Some(dir.join("programs").as_path()) {
                p.misplaced.push((shown, "project.misplaced", "a program belongs in programs/NAME.bas of the project".to_string()));
                continue;
            }
            if !valid_file_name(&name) {
                p.misplaced.push((shown, "project.bad_name", format!("the name of a program is its file name: lower-case letters, digits and _, up to 64 (never folded: rename the file) (got {:?})", name)));
                continue;
            }
            p.programs.push((name, read("program")?));
            p.program_paths.push(shown);
            continue;
        }
        let lower = fname.to_ascii_lowercase();
        let Some((kind, suffix, home)) = JSON_KINDS.iter().find(|(_, suf, _)| lower.ends_with(suf)) else {
            p.skipped.push(shown);
            continue;
        };
        let name = fname[..fname.len() - suffix.len()].to_string();
        let parent = f.parent().and_then(|x| x.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if parent != *home {
            p.misplaced.push((shown, "project.misplaced", format!("a {} file belongs in the {}/ directory of the project", kind, home)));
            continue;
        }
        if !valid_file_name(&name) || fname != lower {
            p.misplaced.push((shown, "project.bad_name", format!("the name of a {} is its file name: lower-case letters, digits and _, up to 64 (never folded: rename the file) (got {:?})", kind, name)));
            continue;
        }
        p.files.push(ProjectFile { kind: kind.to_string(), name, text: read(kind)? });
    }
    Ok(p)
}

/// The files of a project directory as a bundle: every `.bas` file (in the directory and below,
/// not in a hidden directory) is a program named by its file name.  Other files are returned in
/// the second list, so the caller can say they were not deployed.
pub fn bundle_from_dir(dir: &std::path::Path) -> Result<(Vec<(String, String)>, Vec<String>), String> {
    let p = project_from_dir(dir)?;
    let mut skipped = p.skipped;
    skipped.extend(p.files.iter().map(|f| if f.kind == "formulas" { format!("formulas/{}.bas", f.name) } else { format!("{}.{}.json", f.name, f.kind) }));
    skipped.extend(p.misplaced.into_iter().map(|(f, _, _)| f));
    Ok((p.programs, skipped))
}
