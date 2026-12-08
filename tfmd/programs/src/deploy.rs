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

/// What a deployment found wrong with one program when it was compiled (DF-55, I6).  `held` says the program is a STUB: it is in
/// the deployment but not callable (`sys.program.broken`) and in no list of callable programs.  A problem with `held` false is a
/// warning: the program runs (a catalog change that only ADDED something, or the setting `programs.on_catalog_break = run`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramProblem {
    pub name: String,
    /// The diagnostic's code (`B0222`, ...).
    pub code: String,
    pub line: u32,
    /// The diagnostic's message.  It quotes source text and the catalog's names: it goes only to a person who may read the file
    /// (I8) - a caller without that right is shown the code and the line.
    pub message: String,
    pub held: bool,
}

/// The programs a catalog change newly warned or held (DF-55 E5, E17): the problems of `after` that `before` did not have (the same
/// program, code and `held`).  `before` and `after` are the LIVE deployment on either side of the change.
pub fn newly_affected(before: &Loaded, after: &Loaded) -> Vec<ProgramProblem> {
    after.problems.iter().filter(|p| !before.problems.iter().any(|b| b.name == p.name && b.code == p.code && b.held == p.held)).cloned().collect()
}

/// How the programs of a version are compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A diagnostic that depends on the catalog is an error and the version is refused: a deploy, and the promotion of a version
    /// that was never live (a typo is caught while writing).
    Strict,
    /// A catalog-driven rebuild (the live version or a kept one reloaded because the catalog changed, a rollback to a version that
    /// was live before): a program the catalog breaks is held, or - with the setting `run` - compiled leniently; a program that does
    /// not compile at all is held in both.  Nothing is ever left out of the deployment.
    Rebuild,
}

/// One deployment, compiled: what a run resolves its CALLs against.
pub struct Loaded {
    /// 0 when the database has no live deployment at all.
    pub version: u64,
    pub catalog_version: u64,
    pub deployment: Arc<Deployment>,
    pub infos: BTreeMap<String, ProgInfo>,
    /// What the compile found wrong with programs (after a catalog change, say), one entry for each program: a held one is a stub
    /// (not in `infos`, not callable), the others run.
    pub problems: Vec<ProgramProblem>,
    /// The setting `programs.on_catalog_break` was `hold` when this was built (a change of the setting builds it again).
    pub hold: bool,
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

    /// The problem of a program that is HELD (a stub): None for a program that is callable or not in the deployment.
    pub fn held(&self, name: &str) -> Option<&ProgramProblem> {
        self.problems.iter().find(|p| p.held && p.name.eq_ignore_ascii_case(name))
    }

    /// The names of the programs held (stubs).
    pub fn held_names(&self) -> Vec<String> {
        self.problems.iter().filter(|p| p.held).map(|p| p.name.clone()).collect()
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

fn compile_one(name: &str, src: &str, siblings: &Arc<BTreeMap<String, String>>, deployed: bool, catalog: Option<&basic_check::Catalog>, legacy: bool) -> Result<(Program, Vec<Diagnostic>), Vec<Diagnostic>> {
    // the catalog the program will run with (names decision 18): `o.status` is a field, `o<2>` on a described file is refused
    match compile_as(name, src, siblings, false, catalog, legacy) {
        // a program already deployed under a dotted name keeps working until `wmv basic convert`: it is read the old way, as before
        Err(ds) if deployed && ds.iter().any(|d| d.code == "B0207") => compile_as(name, src, siblings, true, None, legacy),
        r => r,
    }
}

/// `legacy` (df50 S10): the rebuild of a version that was promoted - a `safe function` only the new rules refuse is B0282, not B0274.
fn compile_as(name: &str, src: &str, siblings: &Arc<BTreeMap<String, String>>, allow_dotted: bool, catalog: Option<&basic_check::Catalog>, legacy: bool) -> Result<(Program, Vec<Diagnostic>), Vec<Diagnostic>> {
    let file = format!("{}.bas", name);
    let mut opts = CompileOptions::default();
    opts.check.legacy_safe = legacy;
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

/// What compiling one program of a version came to: the program (None: a stub) and what was found wrong with it.
pub struct Built {
    pub prog: Option<Arc<Program>>,
    pub found: Option<Found>,
}

/// The first problem of one program, without its name (the same source may be deployed under two names).
#[derive(Clone)]
pub struct Found {
    pub code: String,
    pub line: u32,
    pub message: String,
    pub held: bool,
}

fn found_of(d: &Diagnostic, held: bool) -> Found {
    Found { code: d.code.to_string(), line: d.line, message: d.message.clone(), held }
}

/// The key of the compile cache's mode: strict, rebuild holding, rebuild running.
fn mode_key(mode: Mode, hold: bool) -> u8 {
    match (mode, hold) {
        (Mode::Strict, _) => 0,
        (Mode::Rebuild, true) => 1,
        (Mode::Rebuild, false) => 2,
    }
}

/// The compile cache's key, with the df50 rebuild of a promoted version (`legacy`) apart: its answer differs.
fn cache_key(mode: Mode, hold: bool, legacy: bool) -> u8 {
    mode_key(mode, hold) + if legacy { 3 } else { 0 }
}

/// Compiles one program of a version in `mode` (DF-55 H5, I5).  STRICT: any failure is a stub (the caller refuses the version).
/// REBUILD: a failure whose every error is a diagnostic only the catalog causes (`basic_check::CATALOG_CODES`) is the catalog's doing -
/// an ADDITION (`ADDITION_CODES`) never holds the program (E2), a BREAK holds it when `hold` and otherwise compiles it leniently,
/// without the catalog (the code generator never sees the catalog, so the program is the one the catalog would have given; the
/// run raises `field.unknown` or `file.unknown` at the line that names what is gone) - and a program that does not compile even so,
/// or fails for another reason (a form removed after an upgrade), is held in both.  Never left out of the deployment.
fn compile_built(name: &str, src: &str, siblings: &Arc<BTreeMap<String, String>>, catalog: Option<&basic_check::Catalog>, mode: Mode, hold: bool, legacy: bool) -> Built {
    let ds = match compile_one(name, src, siblings, true, catalog, legacy) {
        Ok((p, ws)) => {
            // df50 S10: a function the checker of its deployment accepted runs as before and is listed (never held)
            let found = ws.iter().find(|d| d.code == "B0282").map(|d| Found { code: d.code.to_string(), line: d.line, message: d.message.clone(), held: false });
            return Built { prog: Some(Arc::new(p)), found };
        }
        Err(ds) => ds,
    };
    let errs: Vec<&Diagnostic> = ds.iter().filter(|d| d.severity == Severity::Error).collect();
    let Some(first_any) = errs.first().copied().or_else(|| ds.first()) else {
        return Built { prog: None, found: Some(Found { code: String::new(), line: 1, message: String::new(), held: true }) };
    };
    let catalog_only = !errs.is_empty() && errs.iter().all(|d| basic_check::catalog_dependent(d.code));
    if mode == Mode::Rebuild && catalog_only && catalog.is_some() {
        let breaking = errs.iter().copied().find(|d| basic_check::catalog_breaking(d.code));
        let first = breaking.unwrap_or(first_any);
        if breaking.is_none() || !hold {
            if let Ok((p, _)) = compile_one(name, src, siblings, true, None, legacy) {
                return Built { prog: Some(Arc::new(p)), found: Some(found_of(first, false)) };
            }
        }
        return Built { prog: None, found: Some(found_of(first, true)) };
    }
    Built { prog: None, found: Some(found_of(first_any, true)) }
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
    /// Compiled programs by (source and version digest, catalog version, mode): the MODE is part of the key so that a lenient
    /// compile never answers for a strict one (DF-55 H1), and the entry keeps what the compile found (what a hit still reports).
    cache: Mutex<HashMap<([u8; 32], u64, u8), Arc<Built>>>,
    /// Where the setting `programs.on_catalog_break` is read: true = `hold` (as delivered).  None: hold.
    hold_source: Mutex<Option<Arc<dyn Fn() -> bool + Send + Sync>>>,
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
        Registry { scope, cache: Mutex::new(HashMap::new()), hold_source: Mutex::new(None), cur: Mutex::new(None), others: Mutex::new(HashMap::new()), gate: Mutex::new(()), keep: AtomicUsize::new(DEFAULT_KEEP) }
    }

    /// Tells the registry where to read the database's setting `programs.on_catalog_break` (true: `hold`).  Read at every load, so a
    /// change of the setting is picked up by the next one with no deploy step.
    pub fn set_hold_source(&self, f: Arc<dyn Fn() -> bool + Send + Sync>) {
        *self.hold_source.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// Whether a program a catalog change breaks is held now (the setting; `hold` when no source is set).
    pub fn hold_now(&self) -> bool {
        let f = self.hold_source.lock().unwrap_or_else(|e| e.into_inner()).clone();
        f.map_or(true, |f| f())
    }

    /// The command line runs what the server runs (names decision 11): a process that opens a database itself (the server is stopped)
    /// loads the database's LIVE deployment, so a formula that calls a `safe` function gives the same value as through the API.  With
    /// no deployment live there is nothing to load: a formula that calls a `safe` function is then refused naming it.
    pub fn load_live(db: &db::Database) {
        let cat = db.catalog();
        let _ = Registry::new(cat.scope).current_at(db, &cat.state());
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
            match compile_one(&name, src, &siblings, false, catalog, false) {
                Ok((prog, w)) => {
                    p.warnings.extend(w);
                    p.compiled.push((name, src.clone(), prog));
                }
                Err(ds) => p.diags.extend(ds),
            }
        }
        Ok(p)
    }

    /// Compiles every program of a version in `mode`, against `catalog` (the state labelled `catalog_version`).  A program that does not
    /// compile is a held stub in the deployment, never left out (DF-55); `Loaded::problems` says what was found.
    fn build(&self, version: u64, catalog_version: u64, data: &VersionData, catalog: Option<&basic_check::Catalog>, mode: Mode, hold: bool) -> Loaded {
        let mut dep = Deployment::new();
        let mut infos = BTreeMap::new();
        let mut problems = Vec::new();
        let siblings: Arc<BTreeMap<String, String>> = Arc::new(data.sources.clone());
        // df50 S10: a version that was promoted is rebuilt with the checker of its own day for the `safe` functions; a candidate never
        // promoted, a new deployment and `wmv basic check` are strict
        let legacy = mode == Mode::Rebuild && data.info.promoted_at.is_some();
        let mk = cache_key(mode, hold, legacy);
        for (name, src) in &data.sources {
            // what a program compiles to depends on the signatures of the programs it calls: the key holds the whole version
            let mut keyed = crypto::hash(src.as_bytes()).to_vec();
            keyed.extend_from_slice(data.info.digest.as_bytes());
            let digest = crypto::hash(&keyed);
            let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&(digest, catalog_version, mk)).cloned();
            let built = match cached {
                Some(b) => b,
                None => {
                    let b = Arc::new(compile_built(name, src, &siblings, catalog, mode, hold, legacy));
                    let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                    if c.len() > 20_000 {
                        c.clear();
                    }
                    c.insert((digest, catalog_version, mk), b.clone());
                    b
                }
            };
            if let Some(f) = &built.found {
                problems.push(ProgramProblem { name: name.clone(), code: f.code.clone(), line: f.line, message: f.message.clone(), held: f.held });
            }
            match &built.prog {
                Some(prog) => {
                    infos.insert(name.clone(), info_of(name, prog, src.len()));
                    dep.insert(name, (**prog).clone());
                }
                None => dep.set_broken(name, built.found.as_ref().map_or("", |f| f.code.as_str())),
            }
        }
        dep.set_sources(siblings.clone());
        Loaded {
            version,
            catalog_version,
            deployment: Arc::new(dep),
            infos,
            problems,
            hold,
            files: data.files.clone(),
            frozen: data.frozen.clone(),
            digest: version_digest(&data.sources, &data.files, data.frozen.as_deref()),
        }
    }

    /// Loads version `v` from a view (no turn taken: the caller holds the gate or does not need it).
    fn load_in(&self, r: &dyn store::Rd, meta: &Meta, v: u64, catalog_version: u64, catalog: Option<&basic_check::Catalog>, mode: Mode) -> Result<Arc<Loaded>, String> {
        let hold = self.hold_now();
        if v == 0 {
            let empty = VersionData { info: VersionInfo { version: 0, at: 0, by: String::new(), programs: 0, files: 0, digest: String::new(), promoted_at: None, promoted_by: None }, sources: BTreeMap::new(), files: Vec::new(), frozen: None };
            return Ok(Arc::new(self.build(0, catalog_version, &empty, catalog, mode, hold)));
        }
        let data = read_version(r, meta, v)?.ok_or_else(|| format!("version {} is not kept (the live version and the last {} are)", v, self.keep.load(Ordering::SeqCst)))?;
        Ok(Arc::new(self.build(v, catalog_version, &data, catalog, mode, hold)))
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
    ///
    /// The version argument is the label the caller has; what the programs are compiled against is the catalog state read here (I10), so a
    /// label and a catalog can never differ.  A caller that holds a state - above all a catalog change, which must compile against the
    /// state it names, not whichever is current - calls [`Registry::current_at`].
    pub fn current(&self, db: &db::Database, _catalog_version: u64) -> Result<Arc<Loaded>, String> {
        self.current_at(db, &db.catalog().state())
    }

    /// [`Registry::current`] for the catalog state `st` (DF-55 I10): the programs are compiled against `st` and the result is labelled
    /// with its version.  A program the catalog breaks stays in the deployment as a held stub (the setting `hold`) or is compiled
    /// leniently (`run`); nothing is ever left out.  Lock rule: a caller that holds the catalog lock may call this (catalog lock, then the
    /// gate here); nothing under the gate - promote's `verify` above all - may take the catalog lock or call `current`.
    pub fn current_at(&self, db: &db::Database, st: &catalog::State) -> Result<Arc<Loaded>, String> {
        self.ensure_layout(db)?;
        let store = db.store();
        let live = read_meta(store.as_ref())?.live;
        let hold = self.hold_now();
        if let Some(c) = self.cur.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if c.version == live && c.catalog_version == st.version && c.hold == hold {
                return Ok(c);
            }
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let snap = store.snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        if let Some(c) = self.cur.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if c.version == meta.live && c.catalog_version == st.version && c.hold == hold {
                return Ok(c);
            }
        }
        let cat = basic_vm::harness::compile_catalog(st);
        let l = self.load_in(&snap.as_ref(), &meta, meta.live, st.version, cat.as_ref(), Mode::Rebuild)?;
        // DF-27 (FD27-14): one line for each program that does not compile under this version - its name and its code, never its text
        // (DF-55 E15: nor the catalog's names; the line number says where)
        self.note_legacy_safe(db, &l);
        for p in &l.problems {
            // (df50 S10: B0282 is listed, never held; it is told once, in the audit, by `note_legacy_safe`)
            if p.code == "B0282" {
                continue;
            }
            if basic_check::catalog_dependent(&p.code) {
                eprintln!("wmv: the deployed program {} {} after a catalog change ({} at line {}): see `wmv basic check {}`", p.name, if p.held { "is held and does not run" } else { "runs with a warning" }, p.code, p.line, p.name);
                continue;
            }
            // (DF-32, E2: B0159 is in the batch, so `convert`; B0160 is not, so it says "check": a person writes the call)
            let fix = if basic_check::removed::BATCH_CODES.contains(&p.code.as_str()) { "wmv basic convert" } else { "wmv basic check" };
            eprintln!("wmv: the deployed program {} does not compile under this version ({}): see `{} {}`", p.name, p.code, fix, p.name);
        }
        self.publish(&l);
        Ok(l)
    }

    /// df50 S10: one DATABASE audit entry for each program (a `use`d module is a program of the deployment too, C13) that holds a `safe
    /// function` only the new rules refuse (B0282), the first time its version is rebuilt after the upgrade.  A marker in the store says
    /// it was told, so a restart does not tell it again.  A failure to write it is not a failure to load.
    fn note_legacy_safe(&self, db: &db::Database, l: &Loaded) {
        let store = db.store();
        let Ok(snap) = store.snapshot() else { return };
        let mut batch = Batch::new();
        let mut entries = Vec::new();
        let meta_key = vkey(l.version, "meta");
        let Ok(Some(raw)) = snap.get(DEPLOY_VERSIONS, &meta_key) else { return };
        let Ok(Json::Obj(mut fields)) = json::parse(&String::from_utf8_lossy(&raw)) else { return };
        let mut told: Vec<String> = match fields.iter().find(|(k, _)| k == "legacy_told") {
            Some((_, Json::Arr(a))) => a.iter().filter_map(|j| if let Json::Str(s) = j { Some(s.clone()) } else { None }).collect(),
            _ => Vec::new(),
        };
        for p in l.problems.iter().filter(|p| p.code == "B0282") {
            if told.iter().any(|t| t == &p.name) {
                continue;
            }
            told.push(p.name.clone());
            entries.push(audit_entry(
                db.name(),
                "system",
                "local",
                &format!("the program {} (version {}) holds a safe function that today's checker refuses (B0282): it runs as before until it is fixed and deployed again", p.name, l.version),
                journal::audit::Action::Write,
                // a coded note, as df55's `catalog.program_affected` is (the audit view words it from `audit.programs.legacy_safe`)
                Some(
                    auth::Note::new("programs.legacy_safe", format!("the program {} holds a safe function today's checker refuses ({})", p.name, p.code))
                        .s("program", &p.name)
                        .s("code", &p.code)
                        .n("version", l.version)
                        .to_json()
                        .to_text()
                        .into_bytes(),
                ),
            ));
        }
        if !entries.is_empty() {
            fields.retain(|(k, _)| k != "legacy_told");
            fields.push(("legacy_told".to_string(), Json::Arr(told.iter().map(|s| jx::s(s)).collect())));
            batch.put(DEPLOY_VERSIONS, &meta_key, Json::Obj(fields).to_text().as_bytes());
            if let Err(e) = db.commit(batch, &entries) {
                eprintln!("wmv: the audit entry of a safe function the checker of its deployment accepted could not be written: {}", e);
            }
        }
    }

    /// Any kept version, live or candidate, loaded without making it live (a preview, a diff).  Rebuilt as a catalog change does (a
    /// program the catalog breaks is a held stub, `problems` says so): a preview is never refused for what the catalog says now.
    pub fn load_version(&self, db: &db::Database, v: u64, _catalog_version: u64) -> Result<Arc<Loaded>, String> {
        self.ensure_layout(db)?;
        let meta = read_meta(db.store().as_ref())?;
        let st = db.catalog().state();
        if v == meta.live {
            return self.current_at(db, &st);
        }
        let hold = self.hold_now();
        if let Some(l) = self.others.lock().unwrap_or_else(|e| e.into_inner()).get(&(v, st.version)).filter(|l| l.hold == hold) {
            return Ok(l.clone());
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let snap = db.store().snapshot().map_err(|e| e.to_string())?;
        let meta = read_meta(&snap.as_ref())?;
        let cat = basic_vm::harness::compile_catalog(&st);
        let l = self.load_in(&snap.as_ref(), &meta, v, st.version, cat.as_ref(), Mode::Rebuild)?;
        let mut o = self.others.lock().unwrap_or_else(|e| e.into_inner());
        if o.len() > 32 {
            o.clear();
        }
        o.insert((v, st.version), l.clone());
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
            self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert((arc.digest, catalog_version, mode_key(Mode::Strict, true)), Arc::new(Built { prog: Some(arc.clone()), found: None }));
            infos.insert(name.clone(), info_of(&name, &arc, src.len()));
            dep.insert(&name, (*arc).clone());
        }
        let loaded = Arc::new(Loaded { version, catalog_version, deployment: Arc::new(dep), infos, problems: Vec::new(), hold: self.hold_now(), files, frozen, digest });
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
        let old = self.load_in(&snap.as_ref(), &meta, meta.live, catalog_version, cat.as_ref(), Mode::Rebuild).map_err(PromoteError::Store)?;
        // (DF-55 I5) a version that was never live is checked STRICTLY - a typo is caught - but a version that was live before (a
        // rollback) is promoted as the catalog now leaves it: its programs the catalog breaks are held stubs, shown in `problems`, and
        // it is never refused for what the live version carries too
        let mode = if data.info.promoted_at.is_some() { Mode::Rebuild } else { Mode::Strict };
        let new = Arc::new(self.build(version, catalog_version, &data, cat.as_ref(), mode, self.hold_now()));
        // (a rollback is lenient about what the CATALOG says, never about a program that does not compile for another reason - a form
        // an upgrade removed, DF-27: there is no way back to such a version until its source is fixed and deployed again)
        let refusing: Vec<&ProgramProblem> = new.problems.iter().filter(|p| mode == Mode::Strict || (p.held && !basic_check::catalog_dependent(&p.code))).collect();
        if !refusing.is_empty() {
            let said: Vec<String> = refusing.iter().map(|p| format!("{}: {} {}", p.name, p.code, p.message)).collect();
            return Err(PromoteError::Refused(format!("version {} has programs that do not compile now: {}", version, said.join("; "))));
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
