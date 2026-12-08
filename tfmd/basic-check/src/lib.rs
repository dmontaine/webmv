// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `basic-check`: name binding, the diagnostics model, the compile errors of the BASIC design
//! (sections 3 and 4), `wmv lint` with its fixer, the counts report and `describe --json`.
//! Standard library only.
//!
//! * [`check_source`] returns compile errors and warnings (syntax errors included).
//! * [`lint_source`] returns lint findings (`B2xxx`), some with a mechanical fix.
//! * [`fix_source`] applies those fixes; [`lint_counts`] counts findings per code over a directory.
//! * [`describe::describe_json`] is the machine-readable language reference.

pub mod analysis;
pub mod batch2b;
pub mod calls;
pub mod checks;
pub mod cli;
pub mod codes;
pub mod computed;
pub mod current;
pub mod consts;
pub mod convert;
pub mod convert7;
pub mod describe;
pub mod diag;
pub mod dots;
pub mod enhance;
pub mod exprcheck;
pub mod formula;
pub mod json;
pub mod jumps;
pub mod lint;
pub mod loops;
pub mod oldforms;
pub mod project;
pub mod reference;
pub mod removed;
pub mod routines;
pub mod safedrop;
pub mod safefn;
pub mod shapes;
pub mod structure;
pub mod terminal;

use basic_syntax::codes::Severity;
use basic_syntax::{format_program, parse};
use json::J;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub use diag::{apply_fixes, apply_fixes_mapped, diagnostics_json, Diagnostic, Edit, Fix};
pub use project::Project;

/// The codes that exist only because a catalog was supplied: what a catalog change (a field dropped, renamed, retyped, a file made
/// or removed) can turn into a diagnostic of a program that compiled before (DF-55, H4).  B0224 and B0111 are NOT here: after I1
/// they never depend on the catalog for whether they are raised, only for how their message reads, so adding a field never
/// produces a diagnostic.  B0153 (the generator's) and B0271-B0273 (formulas files, never compiled by a deployment) are not here.
pub const CATALOG_CODES: &[&str] = &["B0140", "B0163", "B0222", "B0223", "B0225", "B0226", "B0227", "B0228", "B0264"];

/// The catalog codes a purely ADDITIVE change can raise (a file made with the name of a variable or a routine): they stay warnings
/// of a catalog-driven rebuild and never hold a program (E2) - the variable is still the variable at run time.
pub const ADDITION_CODES: &[&str] = &["B0228"];

/// Whether a diagnostic of this code is one a catalog change can cause.
pub fn catalog_dependent(code: &str) -> bool {
    CATALOG_CODES.contains(&code)
}

/// Whether a catalog change that raises this code BREAKS the program (a name it uses is gone or changed), so that under the
/// setting `hold` it is held; a code of `ADDITION_CODES` is a warning only.
pub fn catalog_breaking(code: &str) -> bool {
    catalog_dependent(code) && !ADDITION_CODES.contains(&code)
}

/// An exported catalog: file names to their field names (lower case), and what the catalog says of each field.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub files: BTreeMap<String, BTreeSet<String>>,
    /// Per file (lower-case name): the described fields with their types, shapes, groups and refs (names stage 1).
    pub detail: BTreeMap<String, FileDetail>,
    /// The computed fields (`file.field`, lower case) whose formula follows a ref: a `safe function` may not read one (DF-50 S4).
    pub follows_ref: BTreeSet<String>,
}

/// Whether a formula's text follows a ref of `det`'s file (`customer.name` with `customer` a ref field), or reads a computed field of
/// the file already known to (`known`: lower-case field names).
pub fn formula_follows_ref(det: &FileDetail, text: &str, known: &BTreeSet<String>) -> bool {
    let b: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_alphabetic() || b[i] == '_' {
            let s = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            let w: String = b[s..i].iter().collect::<String>().to_ascii_lowercase();
            let after_dot = s > 0 && b[s - 1] == '.';
            if !after_dot {
                if known.contains(&w) {
                    return true;
                }
                if b.get(i) == Some(&'.') && det.fields.get(&w).is_some_and(|f| f.refto.is_some() || f.ty == "ref") {
                    return true;
                }
            }
        } else if b[i] == '\'' || b[i] == '"' {
            let q = b[i];
            i += 1;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    false
}

/// Marks in `cat.follows_ref` each computed field of `file` whose formula (`formulas`: name to text) follows a ref, directly or through
/// another computed field of the file.
pub fn mark_follows_ref(cat: &mut Catalog, file: &str, formulas: &[(String, String)]) {
    let Some(det) = cat.detail.get(&file.to_ascii_lowercase()) else { return };
    let mut known: BTreeSet<String> = BTreeSet::new();
    loop {
        let before = known.len();
        for (n, t) in formulas {
            let k = n.to_ascii_lowercase();
            if !known.contains(&k) && formula_follows_ref(det, t, &known) {
                known.insert(k);
            }
        }
        if known.len() == before {
            break;
        }
    }
    for k in known {
        cat.follows_ref.insert(format!("{}.{}", file.to_ascii_lowercase(), k));
    }
}

/// One field as `catalog show --format json` says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldDetail {
    /// The catalog's spelling.
    pub name: String,
    /// `text`, `number(2)`, `integer`, `date`, `time`, `datetime`, `boolean`, `ref` ...
    pub ty: String,
    /// A list field (`shape` is not `single`).
    pub list: bool,
    pub group: Option<String>,
    /// The file a ref field points at (catalog spelling).
    pub refto: Option<String>,
    pub computed: bool,
    /// The field is `required`: a record always holds a value for it.
    pub required: bool,
    /// 1-based position in the stored record; 0 for a computed field.
    pub pos: u32,
    /// `sensitive` or `encrypted` when a formula may not read the field (names decision 10).
    pub protected: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FileDetail {
    /// The catalog's spelling of the file name.
    pub name: String,
    /// By lower-case field name.
    pub fields: BTreeMap<String, FieldDetail>,
    /// Group names (catalog spelling) with their members (catalog spelling).
    pub groups: BTreeMap<String, (String, Vec<String>)>,
    /// The whole file is marked sensitive: a formula of another file may not follow a ref into it.
    pub sensitive: bool,
}

impl Catalog {
    pub fn with_file(mut self, file: &str, fields: &[&str]) -> Catalog {
        self.files.insert(file.to_ascii_lowercase(), fields.iter().map(|f| f.to_ascii_lowercase()).collect());
        self
    }
}

impl Catalog {
    /// Reads an offline catalog: the file `wmv catalog show --db DB --format json` saved.  The error is a sentence naming the file.
    pub fn load(path: &Path) -> Result<Catalog, String> {
        let shown = path.display();
        let body = std::fs::read_to_string(path).map_err(|e| format!("cannot read the catalog file {shown}: {e}"))?;
        Catalog::from_text(&body, &shown.to_string())
    }

    /// The same from the text of the document (`shown` names where it came from, for the messages).
    pub fn from_text(body: &str, shown: &str) -> Result<Catalog, String> {
        let doc = text::json::parse(body).map_err(|_| format!("the catalog file {shown} is not JSON"))?;
        fn member<'a>(o: &'a text::json::Json, k: &str) -> Option<&'a text::json::Json> {
            match o {
                text::json::Json::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, x)| x),
                _ => None,
            }
        }
        fn names(o: &text::json::Json, k: &str, into: &mut BTreeSet<String>) {
            if let Some(text::json::Json::Arr(a)) = member(o, k) {
                for e in a {
                    if let Some(text::json::Json::Str(s)) = member(e, "name") {
                        into.insert(s.to_ascii_lowercase());
                    }
                }
            }
        }
        let Some(text::json::Json::Arr(files)) = member(&doc, "files") else {
            return Err(format!("the catalog file {shown} has no `files` list: save `wmv catalog show --db DB --format json`"));
        };
        let mut cat = Catalog::default();
        for f in files {
            let Some(text::json::Json::Str(name)) = member(f, "name") else { continue };
            let mut set = BTreeSet::new();
            for k in ["fields", "relationships", "groups", "computed", "reverse_relationships"] {
                names(f, k, &mut set);
            }
            cat.files.insert(name.to_ascii_lowercase(), set);
            // the types, shapes, groups and refs of the fields
            let str_of = |o: &text::json::Json, k: &str| -> Option<String> {
                match member(o, k) {
                    Some(text::json::Json::Str(s)) => Some(s.clone()),
                    _ => None,
                }
            };
            let mut det = FileDetail { name: name.clone(), sensitive: matches!(member(f, "sensitive"), Some(text::json::Json::Bool(true))), ..FileDetail::default() };
            let mut formulas: Vec<(String, String)> = Vec::new();
            if let Some(text::json::Json::Arr(fs)) = member(f, "fields") {
                for fl in fs {
                    let Some(fname) = str_of(fl, "name") else { continue };
                    if let Some(x) = member(fl, "computed").and_then(|c| str_of(c, "expr")) {
                        formulas.push((fname.clone(), x));
                    }
                    let pos = match member(fl, "position") {
                        Some(text::json::Json::Num(n)) => n.parse::<u32>().unwrap_or(0),
                        _ => 0,
                    };
                    det.fields.insert(
                        fname.to_ascii_lowercase(),
                        FieldDetail {
                            name: fname.clone(),
                            ty: str_of(fl, "type").unwrap_or_else(|| "text".into()),
                            list: str_of(fl, "shape").is_some_and(|s| s != "single"),
                            group: str_of(fl, "group"),
                            refto: member(fl, "ref").and_then(|r| str_of(r, "file")),
                            computed: member(fl, "computed").is_some(),
                            required: matches!(member(fl, "required"), Some(text::json::Json::Bool(true))),
                            pos,
                            protected: if matches!(member(fl, "encrypted"), Some(text::json::Json::Bool(true))) {
                                Some("encrypted".to_string())
                            } else if matches!(member(fl, "sensitive"), Some(text::json::Json::Bool(true))) {
                                Some("sensitive".to_string())
                            } else {
                                None
                            },
                        },
                    );
                }
            }
            if let Some(text::json::Json::Arr(cs)) = member(f, "computed") {
                for c in cs {
                    let Some(cname) = str_of(c, "name") else { continue };
                    if let Some(x) = str_of(c, "formula").or_else(|| str_of(c, "expr")) {
                        formulas.push((cname.clone(), x));
                    }
                    det.fields.entry(cname.to_ascii_lowercase()).or_insert(FieldDetail {
                        name: cname.clone(),
                        ty: str_of(c, "type").unwrap_or_else(|| "text".into()),
                        computed: true,
                        group: str_of(c, "group"),
                        ..FieldDetail::default()
                    });
                }
            }
            if let Some(text::json::Json::Arr(gs)) = member(f, "groups") {
                for g in gs {
                    let Some(gname) = str_of(g, "name") else { continue };
                    let ms: Vec<String> = match member(g, "members") {
                        Some(text::json::Json::Arr(a)) => a.iter().filter_map(|m| if let text::json::Json::Str(s) = m { Some(s.clone()) } else { None }).collect(),
                        _ => Vec::new(),
                    };
                    det.groups.insert(gname.to_ascii_lowercase(), (gname, ms));
                }
            }
            cat.detail.insert(name.to_ascii_lowercase(), det);
            mark_follows_ref(&mut cat, &name, &formulas);
        }
        Ok(cat)
    }
}

/// Reading members of a JSON object.
trait Get {
    fn member(&self, k: &str) -> Option<&text::json::Json>;
    fn str(&self, k: &str) -> Option<&str> {
        match self.member(k) {
            Some(text::json::Json::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }
    fn boolean(&self, k: &str) -> Option<bool> {
        match self.member(k) {
            Some(text::json::Json::Bool(b)) => Some(*b),
            _ => None,
        }
    }
    fn arr(&self, k: &str) -> Option<&Vec<text::json::Json>> {
        match self.member(k) {
            Some(text::json::Json::Arr(a)) => Some(a),
            _ => None,
        }
    }
}

impl Get for text::json::Json {
    fn member(&self, k: &str) -> Option<&text::json::Json> {
        match self {
            text::json::Json::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, x)| x),
            _ => None,
        }
    }
}

impl Catalog {
    /// Adds the files a project declares (`ROOT/files/NAME.file.json`: fields, groups and computed fields) to what the catalog
    /// knows, so that a program checked in a project sees the computed fields the project declares (names row 225) without a database.
    /// A declared file replaces the catalog's entry of the same name.  Returns whether any file was declared.
    pub fn declare_project(&mut self, root: &Path) -> bool {
        let Ok(rd) = std::fs::read_dir(root.join("files")) else { return false };
        let mut declared: Vec<(String, text::json::Json)> = Vec::new();
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            let Some(stem) = fname.strip_suffix(".file.json") else { continue };
            if let Some(j) = std::fs::read_to_string(e.path()).ok().and_then(|t| text::json::parse(&t).ok()) {
                declared.push((stem.to_string(), j));
            }
        }
        declared.sort_by(|a, b| a.0.cmp(&b.0));
        let known: Vec<String> = declared.iter().map(|d| d.0.to_ascii_lowercase()).chain(self.detail.keys().cloned()).collect();
        let base_type = |t: &str| {
            let t = t.trim().to_ascii_lowercase();
            matches!(t.as_str(), "text" | "number" | "integer" | "date" | "time" | "datetime" | "boolean" | "binary" | "ref" | "auto") || (t.starts_with("number(") && t.ends_with(')'))
        };
        for (name, doc) in &declared {
            let key = name.to_ascii_lowercase();
            let mut det = FileDetail { name: name.clone(), ..FileDetail::default() };
            let add = |fj: &text::json::Json, group: Option<&str>, computed: bool, det: &mut FileDetail| {
                let Some(fname) = fj.str("name") else { return };
                let ty = fj.str("type").unwrap_or("text").trim().to_ascii_lowercase();
                let is_ref = !base_type(&ty) && known.iter().any(|k| *k == ty);
                det.fields.insert(
                    fname.to_ascii_lowercase(),
                    FieldDetail {
                        name: fname.to_string(),
                        ty: if is_ref { "ref".to_string() } else { ty.clone() },
                        list: fj.boolean("list").unwrap_or(false) || group.is_some(),
                        group: group.map(str::to_string),
                        refto: if is_ref { Some(ty.clone()) } else { None },
                        computed,
                        required: fj.boolean("required").unwrap_or(false),
                        pos: 1,
                        protected: None,
                    },
                );
            };
            for fj in doc.arr("fields").into_iter().flatten() {
                add(fj, None, false, &mut det);
            }
            for g in doc.arr("groups").into_iter().flatten() {
                let Some(gname) = g.str("name") else { continue };
                let mut members = Vec::new();
                for fj in g.arr("fields").into_iter().flatten() {
                    add(fj, Some(gname), false, &mut det);
                    if let Some(n) = fj.str("name") {
                        members.push(n.to_string());
                    }
                }
                det.groups.insert(gname.to_ascii_lowercase(), (gname.to_string(), members));
            }
            for cj in doc.arr("computed").into_iter().flatten() {
                let group = cj.str("group");
                add(cj, group, true, &mut det);
                if let (Some(g), Some(n)) = (group, cj.str("name")) {
                    if let Some(e) = det.groups.get_mut(&g.to_ascii_lowercase()) {
                        e.1.push(n.to_string());
                    }
                }
            }
            let blocks: Vec<&text::json::Json> = doc.arr("formula_blocks").into_iter().flatten().collect();
            let mut formulas: Vec<(String, String)> = Vec::new();
            for cj in doc.arr("computed").into_iter().flatten() {
                let Some(n) = cj.str("name") else { continue };
                let block = blocks.iter().find(|b| b.str("name").is_some_and(|x| x.eq_ignore_ascii_case(n)));
                if let Some(t) = cj.str("formula").or_else(|| block.and_then(|b| b.str("body"))) {
                    formulas.push((n.to_string(), t.to_string()));
                }
            }
            self.files.insert(key.clone(), det.fields.keys().cloned().collect());
            self.detail.insert(key.clone(), det);
            mark_follows_ref(self, &key, &formulas);
        }
        !declared.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Where `$include` records and called programs are found.
    pub project: Project,
    /// An exported catalog for `REC<FILE::FIELD>` checks.
    pub catalog: Option<Catalog>,
    /// Treat the whole file as API-reachable (a trigger, a computed field or a job).
    pub api_reachable: bool,
    /// The file's path, for resolving relative includes.
    pub path: Option<PathBuf>,
    /// Do not report B0207 (a dot in a name).  Set only when a program ALREADY DEPLOYED under a
    /// dotted name is loaded, so it and its approval keep working until `wmv basic convert` is run;
    /// a deploy never sets it.
    pub allow_dotted_names: bool,
    /// Read the program as an OLD one: every dotted word is a name and B0207 says so (what `wmv basic convert` does to a program
    /// that shows no sign of the new language, so `a.b` becomes `a_b` and not a member).
    pub old_dotted_names: bool,
    /// Read a line-leading `else` the MultiValue way everywhere (it continues the one-line statement above it, even inside an open
    /// block `if`'s THEN part): what `wmv basic convert` does with every program it is given (convert-safety 3b).
    pub old_else: bool,
    /// df50 (S10): read the program as one a deployment made BEFORE the allow list of a `safe function` accepted.  A `safe function` that
    /// only the new rules refuse is then the warning B0282 and not the error B0274 (the old deny list's hits stay errors).  Set only for
    /// a REBUILD of a version that was promoted; a new deployment, `wmv basic check` and a first promotion are strict.
    pub legacy_safe: bool,
}

/// The source being analysed.
pub struct SourceInfo<'a> {
    pub file: &'a str,
    pub src: &'a str,
    pub dir: Option<&'a Path>,
}

fn with_info<R>(file: &str, src: &str, opts: &Options, f: impl FnOnce(&SourceInfo, &basic_syntax::Parsed, &analysis::Analysis) -> R) -> R {
    let parsed = basic_syntax::parse_with_opts(src, opts.allow_dotted_names || opts.old_dotted_names, opts.old_else);
    let path = opts.path.clone().or_else(|| {
        let p = PathBuf::from(file);
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    });
    let dir = path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
    let a = analysis::analyze(&parsed.program, path.as_deref(), &opts.project);
    let info = SourceInfo { file, src, dir: dir.as_deref() };
    f(&info, &parsed, &a)
}

fn finish(mut v: Vec<Diagnostic>) -> Vec<Diagnostic> {
    v.sort_by(|a, b| a.start.cmp(&b.start).then(a.code.cmp(b.code)));
    v.dedup_by(|a, b| a.code == b.code && a.start == b.start && a.end == b.end);
    v
}

/// Compile errors and warnings (syntax errors included), sorted by position.
pub fn check_source(file: &str, src: &str, opts: &Options) -> Vec<Diagnostic> {
    // a text of formula blocks (`formula NAME as TYPE ... end formula`) is read as the formulas it is, whatever it is called
    if formula::looks_like_formulas(src) {
        let stem = std::path::Path::new(file).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let mut v = formula::check_file(file, &stem, src, opts);
        diag::attach_source(&mut v, src);
        return v;
    }
    let mut v = finish(with_info(file, src, opts, |info, parsed, a| checks::check_all(info, parsed, a, opts)));
    if opts.allow_dotted_names {
        v.retain(|d| d.code != "B0207");
    }
    diag::attach_source(&mut v, src);
    v
}

/// df50 (S10): under `legacy_safe`, the `safe` functions of this file (and of the modules it uses) that only the new rules refuse - the
/// compiler leaves them unmarked, so the run-time backstop never stops them.  Empty without the option.
pub fn legacy_safe_names(file: &str, src: &str, opts: &Options) -> BTreeSet<String> {
    if !opts.legacy_safe {
        return BTreeSet::new();
    }
    with_info(file, src, opts, |info, parsed, a| safefn::legacy_names(parsed, a, opts, info.dir))
}

/// Lint findings, with the syntax errors the parser recovered from.
pub fn lint_source(file: &str, src: &str, opts: &Options) -> Vec<Diagnostic> {
    let mut v = finish(with_info(file, src, opts, |info, parsed, a| {
        let mut v: Vec<Diagnostic> = parsed.errors.iter().map(|e| checks::mk(file, e.span, e.code, Severity::Error, e.message.clone())).collect();
        v.extend(lint::lint_all(info, parsed, a));
        v.extend(routines::unguarded_arithmetic(info, &parsed.program, opts));
        v
    }));
    diag::attach_source(&mut v, src);
    v
}

/// The result of `lint --fix`.
pub struct FixResult {
    pub text: String,
    pub applied: usize,
    /// Findings the fixer left alone (no mechanical fix, or declined with a reason).
    pub remaining: Vec<Diagnostic>,
}

/// Apply the mechanical lint fixes (AND / OR and `**` parentheses, COMMON `SESSION`).
pub fn fix_source(file: &str, src: &str, opts: &Options) -> FixResult {
    let ds = lint_source(file, src, opts);
    let (text, applied) = apply_fixes(src, &ds);
    let remaining = if applied > 0 { lint_source(file, &text, opts) } else { ds };
    FixResult { text, applied, remaining }
}

/// Format source text; the syntax errors when it does not parse.
pub fn format_source(file: &str, src: &str) -> Result<String, Vec<Diagnostic>> {
    let parsed = parse(src);
    if !parsed.errors.is_empty() {
        let mut v: Vec<Diagnostic> = parsed.errors.iter().map(|e| checks::mk(file, e.span, e.code, Severity::Error, e.message.clone())).collect();
        diag::attach_source(&mut v, src);
        return Err(v);
    }
    Ok(format_program(&parsed.program))
}

const DEFAULT_EXTS: &[&str] = &["bas", "b", "bp", "basic", "inc", "h"];

/// BASIC source files under `root`: the known extensions and files with no extension (SD stored
/// programs as records, named without one); every UTF-8 text file with `all`.
pub fn collect_files(root: &Path, all: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, all: bool, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if name.starts_with('.') || name == "target" {
                    continue;
                }
                walk(&p, all, out);
            } else if p.is_file() {
                let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase());
                let ok = all || ext.is_none() || ext.as_deref().is_some_and(|x| DEFAULT_EXTS.contains(&x));
                if ok {
                    out.push(p);
                }
            }
        }
    }
    if root.is_file() {
        out.push(root.to_path_buf());
    } else {
        walk(root, all, &mut out);
    }
    out
}

/// Read a source file as text; `None` for binary or unreadable files.
pub fn read_source(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 4 * 1024 * 1024 || bytes.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

/// Per-code counts over a directory.
#[derive(Debug, Default)]
pub struct Counts {
    pub files_scanned: usize,
    pub files_with_findings: usize,
    pub files_with_syntax_errors: usize,
    /// code -> (findings, files)
    pub by_code: BTreeMap<&'static str, (usize, usize)>,
}

pub fn lint_counts(dir: &Path, opts: &Options, all: bool) -> Counts {
    let mut c = Counts::default();
    for info in codes::lint_codes() {
        c.by_code.insert(info.code, (0, 0));
    }
    for path in collect_files(dir, all) {
        let Some(src) = read_source(&path) else { continue };
        c.files_scanned += 1;
        let mut o = opts.clone();
        o.path = Some(path.clone());
        let name = path.to_string_lossy().to_string();
        let ds = lint_source(&name, &src, &o);
        if ds.iter().any(|d| d.severity == Severity::Error) {
            c.files_with_syntax_errors += 1;
        }
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for d in ds.iter().filter(|d| d.severity == Severity::Lint) {
            if let Some(e) = c.by_code.get_mut(d.code) {
                e.0 += 1;
                if seen.insert(d.code) {
                    e.1 += 1;
                }
            }
        }
        if !seen.is_empty() {
            c.files_with_findings += 1;
        }
    }
    c
}

impl Counts {
    pub fn json(&self) -> J {
        let titles: BTreeMap<&str, &str> = codes::lint_codes().iter().map(|c| (c.code, c.title)).collect();
        let codes: Vec<(String, J)> = self
            .by_code
            .iter()
            .map(|(code, (n, f))| {
                (
                    code.to_string(),
                    J::obj(vec![("title", J::s(titles.get(code).copied().unwrap_or(""))), ("findings", J::Num(*n as i64)), ("files", J::Num(*f as i64))]),
                )
            })
            .collect();
        J::obj(vec![
            ("files_scanned", J::Num(self.files_scanned as i64)),
            ("files_with_findings", J::Num(self.files_with_findings as i64)),
            ("files_with_syntax_errors", J::Num(self.files_with_syntax_errors as i64)),
            ("codes", J::Obj(codes)),
        ])
    }
}
