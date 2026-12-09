// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The command-line side of programs (E5c): `wmv deploy`, `wmv pull`, `wmv trust`,
//! `wmv job` and the helper `wmv os-helper`.  These open the database themselves, so they take
//! its one-owner lock: while `wmv serve` has the database they are refused and the API
//! (`POST /dbs/{db}/deployments`, ...) is the way in.

use crate::admin::{open_system, Args};
use programs::approve;
use programs::deploy::{project_from_dir, read_meta, read_version, DeployError, PromoteError, Registry};
use programs::jobs::{self, Job, Schedule};
use programs::runner::Env;
use programs::schedule;
use std::path::PathBuf;
use std::sync::Arc;

/// The command as the person typed it: the commands of this file are `project check / deploy / pull` and `deployment promote`.
fn full_name(tool: &str) -> &str {
    match tool {
        "pull" => "project pull",
        "deploy" => "project deploy",
        "check" => "project check",
        "promote" => "deployment promote",
        other => other,
    }
}

/// The version's file declarations (files/NAME.file.json), applied to the catalog as the version is promoted.  Err is the refusal
/// (a retype that would make stored values invalid names the field and the count of records; nothing was changed).
fn declare(d: &db::Database, reg: &Registry, version: u64) -> Result<(), String> {
    let cat_version = d.catalog().state().version;
    if let Ok(l) = reg.load_version(d, version, cat_version) {
        let decls = studio::declare::declarations(&l.files);
        if !decls.is_empty() {
            reg.with_candidate(d, &l, cat_version, || studio::declare::apply(d.catalog(), &decls, &crate::admin::actor(), "local")).map_err(|r| r.message)?;
        }
    }
    Ok(())
}

fn fail(tool: &str, msg: &str) -> i32 {
    crate::admin::fail(full_name(tool), msg)
}

fn usage(tool: &str, msg: &str) -> i32 {
    crate::admin::usage(full_name(tool), msg)
}

const DEPLOY_USAGE: &str = "Usage:
  wmv project deploy DIR --db DB [--promote] [--format json|text] [--data-dir DIR] [--key-file FILE]
Checks the project - every programs/NAME.bas compiled, and the forms/*.form.json, apps/*.app.json,
queries/*.query.json, reports/*.report.json and files/*.file.json files validated and cross-checked against the catalog and the programs. If
everything checks, it is stored as the next version, a CANDIDATE: nothing changes for anyone else,
and the answer says how to make it live (`wmv deployment promote VERSION --db DB`). If anything does not check,
every diagnostic is shown and nothing changes. `--promote` also makes it live at once (its files/NAME.file.json declarations are applied then): local
administration only (root or the wmv user), audited. `wmv project pull` brings the live files back.";

const PROMOTE_USAGE: &str = "Usage:
  wmv deployment promote VERSION --db DB [--data-dir DIR] [--key-file FILE]
Makes a kept version the live one, atomically; promoting an older kept version is the rollback.
Local administration (root or the wmv user): no admin mode is needed, and it is audited.
`wmv project deploy DIR --db DB` makes the candidates; the versions are listed by GET /api/v1/dbs/DB/deployments.";

const CHECK_USAGE: &str = "Usage:
  wmv project check DIR [--db DB] [--format json|text] [--data-dir DIR] [--key-file FILE]
Checks a project exactly as `wmv project deploy` would, and stores nothing. With --db the files are
checked against that database's catalog; without it only the shape of each file and the programs
are checked (and a warning says so). --format json prints the diagnostics (file, line, column, code,
severity, message, fix) as JSON. Exit status 1 when there is an error.";

const SCHEMA_USAGE: &str = "Usage:
  wmv schema DIR
Writes the JSON Schemas (draft 2020-12) of the project files - query-1.json, form-1.json and
app-1.json - into DIR, for an editor or an AI agent. They are the ones the server serves at
/api/v1/schemas/{kind}-1.json.";

const PULL_USAGE: &str = "Usage:
  wmv project pull DIR --db DB [--data-dir DIR] [--key-file FILE]
Writes the LIVE version of the database to DIR: programs/<name>.bas and the forms, apps, queries and
reports under forms/, apps/, queries/ and reports/, and the catalog as files/<name>.file.json, replacing files of those names.";

const TRUST_USAGE: &str = "Usage:
  wmv trust NAME --db DB --digest DIGEST [--definer] [--os PATH[:rw]...] [--data-dir DIR] [--key-file FILE]
  wmv trust --list [--format json] --db DB | --withdraw NAME --db DB
Trusts a deployed program by the digest of its source (see `wmv trust --list`): definer
rights for a RUNS AS subroutine, and / or access to the operating system in the given paths
(read only unless :rw). A program whose source changes needs trusting again.
(`wmv approve` is now `wmv trust`; approval is only a person approving what an agent proposes.)";

const JOB_USAGE: &str = "Usage:
  wmv job schedule ID PROGRAM --db DB --user USER [--schedule \"TEXT\" | --every SECONDS | --daily HH:MM] [--arg TEXT]...
        [--time-seconds N] [--output-bytes N] [--missed skip|run-once] [--retries N] [--retry-wait SECONDS]
  wmv job next [ID] --db DB [--schedule \"TEXT\"] [--count N] [--from \"YYYY-MM-DD HH:MM\"]
  wmv job run ID --db DB [--user USER]            run a defined job now; or a deployed PROGRAM once, as USER
  wmv job list --db DB | runs ID --db DB          the jobs; the recorded runs of one
  wmv job cancel ID --db DB
A schedule is: every N minutes|hours, hourly at :MM, daily HH:MM, weekdays HH:MM, weekly mon[,wed,...] HH:MM,
monthly D|last HH:MM, once YYYY-MM-DD HH:MM; a repeating one may end `between HH:MM and HH:MM`. Times are the
database's time zone. `job schedule` shows the next five run times before it saves; `job next` shows more, for a
job or for a --schedule not yet defined. --missed says what a run the server missed does (default skip; run-once
runs one); --retries (default 0, at most 10) tries a failed run again after --retry-wait seconds (default 60),
doubling each time; --time-seconds is the time limit of a run (default 300), after which it is stopped.
A job runs as the user who defined it. Every run, skip, retry and stop is recorded and audited.";

/// L5, L4a: a command that runs a program, a job, a call or a report in its own process formats in the system setting `formats.locale`
/// as the server does (the delivered `en-US` when it is unset; a tag that no longer resolves falls back to it).  Every command that
/// runs one calls this when the system is open, before the run starts.
pub fn apply_system_locale(sys: &auth::System) {
    if locales::set_default(&sys.system_value("formats.locale").to_text()).is_err() {
        let _ = locales::set_default(locales::DELIVERED);
    }
}

/// As [`apply_system_locale`], for a command whose own code opens no system (`wmv basic run`): the system of the command's `--data-dir`
/// (and `--key-file`) is read when there is one.  Best effort: no system there, or one a running server holds, leaves `en-US`.
pub fn apply_system_locale_for(raw: &[Vec<u8>]) {
    let dir = crate::admin::data_dir_of_args(raw);
    if !auth::System::exists(&dir) {
        return;
    }
    let mut pass: Vec<Vec<u8>> = vec![b"--data-dir".to_vec(), dir.to_string_lossy().as_bytes().to_vec()];
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        if x.as_slice() == b"--key-file" {
            if let Some(v) = it.next() {
                pass.push(x.clone());
                pass.push(v.clone());
            }
        }
    }
    let Ok(a) = Args::parse(&pass, &["data-dir", "key-file"], &[]) else { return };
    if let Ok((sys, _)) = open_system(&a, false) {
        apply_system_locale(&sys);
    }
}

fn open(a: &Args, tool: &str) -> Result<(Arc<db::Database>, Arc<auth::System>), String> {
    let name = a.opt("db").ok_or_else(|| format!("{}: --db DB is required", tool))?;
    if !auth::valid_name(name) || name == auth::SYSTEM_NAME {
        return Err(format!("{:?} is not a database name", name));
    }
    let (sys, key) = open_system(a, false)?;
    apply_system_locale(&sys);
    let base = a.data_dir().join(name);
    if !db::Paths::of(&base).data.exists() {
        return Err(format!("there is no database {} in {}", name, a.data_dir().display()));
    }
    let d = db::Database::open(&base, &key).map_err(|e| format!("cannot open the database {}: {}", name, e))?;
    Ok((Arc::new(d), sys))
}

/// As `open`, but the database is the one the system itself holds open (`System::open_database`), so a setting the system
/// reads of it (the printers a report may use) is read from the very database the command works on: a second open of the
/// same database in one process is refused, and the setting would read as its delivered value (printing off).
fn open_shared(a: &Args, tool: &str) -> Result<(Arc<db::Database>, Arc<auth::System>), String> {
    let name = a.opt("db").ok_or_else(|| format!("{}: --db DB is required", tool))?;
    if !auth::valid_name(name) || name == auth::SYSTEM_NAME {
        return Err(format!("{:?} is not a database name", name));
    }
    let (sys, _) = open_system(a, false)?;
    apply_system_locale(&sys);
    match sys.open_database(name)? {
        Some(d) => Ok((Arc::new(d), sys)),
        None => Err(format!("there is no database {} in {}", name, a.data_dir().display())),
    }
}

fn catalog_version(d: &db::Database) -> u64 {
    d.catalog().state().version
}

/// The diagnostics of a project check with their files shown as paths of the project.
fn shown(ds: Vec<studio::diag::Diag>, project: &programs::deploy::Project) -> Vec<studio::diag::Diag> {
    ds.into_iter()
        .map(|mut d| {
            if let Some(name) = d.file.strip_suffix(".bas") {
                if let Some(i) = project.programs.iter().position(|(n, _)| n == name) {
                    d.file = project.program_paths[i].clone();
                }
            }
            d
        })
        .collect()
}

const PROJECT_USAGE: &str = "Usage:
  wmv project check DIR [--db DB] [--format json|text]
  wmv project deploy DIR --db DB [--promote] [--format json|text]
  wmv project pull DIR --db DB";

/// `wmv project check | deploy | pull`.
pub fn run_project(raw: &[Vec<u8>]) -> i32 {
    match raw.first().map(|w| w.as_slice()) {
        Some(b"check") => run_check(&raw[1..]),
        Some(b"deploy") => run_deploy(&raw[1..]),
        Some(b"pull") => run_pull(&raw[1..]),
        _ => usage("project", PROJECT_USAGE),
    }
}

/// `wmv deployment promote VERSION --db DB`.
pub fn run_deployment(raw: &[Vec<u8>]) -> i32 {
    match raw.first().map(|w| w.as_slice()) {
        Some(b"promote") => run_promote(&raw[1..]),
        _ => usage("deployment", PROMOTE_USAGE),
    }
}

/// The retired top-level commands, each refused (exit 2) naming the new form.
pub fn run_retired(old: &'static str, new: &'static str, _raw: &[Vec<u8>]) -> i32 {
    usage(old, &format!("`wmv {}` is retired: it is `wmv {}`", old, new))
}

pub fn run_deploy(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "format"], &["promote"]) {
        Ok(a) => a,
        Err(m) => return usage("project", &format!("{}\n{}", m, DEPLOY_USAGE)),
    };
    let json = match a.opt("format") {
        None | Some("text") => false,
        Some("json") => true,
        Some(o) => return usage("project", &format!("--format is text or json, not {}", o)),
    };
    let Some(dir) = a.pos.first().map(PathBuf::from) else { return usage("deploy", DEPLOY_USAGE) };
    let project = match project_from_dir(&dir) {
        Ok(x) => x,
        Err(m) => return fail("deploy", &m),
    };
    if project.programs.is_empty() && project.files.is_empty() && project.misplaced.is_empty() {
        return fail("deploy", &format!("{} holds no .bas program and no form, app or query file", dir.display()));
    }
    let (d, _) = match open(&a, "deploy") {
        Ok(x) => x,
        Err(m) => return fail("deploy", &m),
    };
    let st = d.catalog().state();
    let report = match studio::check_project(&project.programs, &project.files, &project.misplaced, Some(&st)) {
        Ok(r) => r,
        Err(e) => return fail("deploy", &e.to_string()),
    };
    let ds = shown(report.diags.clone(), &project);
    for x in &ds {
        oslayer::errln!("{}", x.terminal().trim_end());
    }
    if !report.ok() {
        oslayer::errln!("deploy: {} problem(s); nothing was deployed", ds.iter().filter(|x| x.is_error()).count());
        return 1;
    }
    let reg = Registry::new(d.catalog().scope);
    let decls = studio::declare::declarations(&project.files);
    if !decls.is_empty() {
        if let Err(r) = studio::declare::check(d.catalog(), &decls, &crate::admin::actor(), "local") {
            oslayer::errln!("deploy: {}; nothing was deployed", r.message);
            return 1;
        }
    }
    let frozen = report.checked.frozen_text();
    let (actor, version) = (crate::admin::actor(), st.version);
    let files_n = project.files.len();
    match reg.store_candidate(&d, report.prepared, project.files.clone(), frozen, &actor, "local", version) {
        Ok(dep) => {
            for s in &project.skipped {
                oslayer::errln!("not deployed (not a program or a project file): {}", s);
            }
            let v = dep.loaded.version;
            let db_name = a.opt("db").unwrap_or("");
            if a.flag("promote") {
                // Local administration (root or the wmv user): no admin mode, and audited.
                if let Err(m) = declare(&d, &reg, v) {
                    oslayer::errln!("deploy: version {} was stored as a candidate but not promoted: {}", v, m);
                    return 1;
                }
                let st = d.catalog().state();
                let version = st.version;
                return match reg.promote(&d, v, &actor, "local", version, &|l| {
                    let (deps, forms, mut broken) = studio::check::version_deps(&l.files, l.frozen.as_deref(), &st);
                    broken.extend(studio::check::broken_by(&deps, &forms, &st));
                    if broken.is_empty() {
                        Ok(())
                    } else {
                        Err(broken.iter().map(|b| format!("{}: {}", b.by, b.what)).collect::<Vec<_>>().join("; "))
                    }
                }) {
                    Ok(p) => {
                        if json {
                            oslayer::outln!("{}", auth::jx::obj(vec![("version", auth::jx::n(v)), ("state", auth::jx::s("live"))]).to_text());
                        } else {
                            oslayer::outln!("deployed version {} and made it live (it replaces version {}): {} programs, {} files", v, p.from, dep.loaded.infos.len(), files_n);
                        }
                        0
                    }
                    Err(e) => {
                        oslayer::errln!("deploy: version {} was stored as a candidate but not promoted: {}", v, e);
                        1
                    }
                };
            }
            if json {
                oslayer::outln!("{}", auth::jx::obj(vec![("version", auth::jx::n(v)), ("state", auth::jx::s("candidate"))]).to_text());
                return 0;
            }
            oslayer::outln!(
                "deployed version {} as a CANDIDATE: {} programs, {} files. It is not live: nothing changed for anyone else.\nTo make it live: wmv deployment promote {} --db {}",
                v,
                dep.loaded.infos.len(),
                files_n,
                v,
                db_name
            );
            0
        }
        Err(DeployError::Compile(ds)) => {
            for x in &ds {
                oslayer::errln!("{}", x.terminal().trim_end());
            }
            oslayer::errln!("deploy: {} problem(s); nothing was deployed", ds.len());
            1
        }
        Err(e) => fail("deploy", &e.to_string()),
    }
}

pub fn run_promote(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("deployment", &format!("{}\n{}", m, PROMOTE_USAGE)),
    };
    let Some(v) = a.pos.first().and_then(|v| v.parse::<u64>().ok()) else { return usage("deployment", PROMOTE_USAGE) };
    if a.opt("db").is_none() {
        return usage("deployment", &format!("name the database with --db DB\n{}", PROMOTE_USAGE));
    }
    let (d, _) = match open(&a, "promote") {
        Ok(x) => x,
        Err(m) => return fail("promote", &m),
    };
    let reg = Registry::new(d.catalog().scope);
    if let Err(m) = declare(&d, &reg, v) {
        return fail("promote", &m);
    }
    let st = d.catalog().state();
    let res = reg.promote(&d, v, &crate::admin::actor(), "local", st.version, &|l| {
        let (deps, forms, mut broken) = studio::check::version_deps(&l.files, l.frozen.as_deref(), &st);
        broken.extend(studio::check::broken_by(&deps, &forms, &st));
        if broken.is_empty() {
            Ok(())
        } else {
            Err(broken.iter().map(|b| format!("{}: {}", b.by, b.what)).collect::<Vec<_>>().join("; "))
        }
    });
    match res {
        Ok(p) => {
            let c = studio::diff::diff(&p.old, &p.new);
            let count = |k: &str| match auth::jx::Get::get(&c, k) {
                Some(text::json::Json::Arr(x)) => x.len(),
                _ => 0,
            };
            oslayer::outln!("version {} is live now (was {}): {} added, {} removed, {} changed, {} app(s) affected", p.to, p.from, count("added"), count("removed"), count("changed"), count("apps"));
            0
        }
        Err(PromoteError::AlreadyLive(n)) => fail("promote", &format!("version {} is live already", n)),
        Err(e) => fail("promote", &e.to_string()),
    }
}

const SAME_KEY_USAGE: &str = "Usage:
  wmv catalog same-key SET FILE[.FIELD] [--as NAME] FILE[.FIELD] [--as NAME] ... --db DB [--format json|text] [--data-dir DIR] [--key-file FILE]
  wmv catalog same-key SET --drop [MEMBER] --db DB
A same-key set joins two or more files whose records correspond one to one: each member joins by its id, or by FIELD, a unique field of
its own that holds the key of the other members (a non-unique field is a one-to-many: an ordinary ref).  From any member every other is
reached by its name with the dot (CREDIT.CEILING from CUSTOMERS): the name is the file's, or `--as NAME` (which follows the member it
names), and may not be a field or a relationship of any member.  At most `same_key_members` members (a system setting).
`--drop` drops the whole set, or one member of it (a set keeps at least two); refused while a formula, form, query or report uses it.";

/// `wmv catalog same-key SET FILE[.FIELD] [--as NAME] ... --db DB`, and `wmv catalog same-key SET --drop [MEMBER] --db DB`.
pub fn run_catalog_same_key(raw: &[Vec<u8>]) -> i32 {
    use text::json::Json;
    let mut pos: Vec<String> = Vec::new();
    let mut names: Vec<Option<String>> = Vec::new();
    let mut pass: Vec<Vec<u8>> = Vec::new();
    let mut drop = false;
    let mut it = raw.iter().skip(1).map(|b| String::from_utf8_lossy(b).into_owned());
    while let Some(w) = it.next() {
        match w.as_str() {
            "--as" => {
                let Some(v) = it.next() else { return usage("catalog", &format!("--as needs a name\n{}", SAME_KEY_USAGE)) };
                if pos.len() < 2 {
                    return usage("catalog", &format!("--as follows the member it names: FILE --as NAME\n{}", SAME_KEY_USAGE));
                }
                names[pos.len() - 2] = Some(v);
            }
            "--drop" => drop = true,
            "--db" | "--data-dir" | "--key-file" | "--format" => {
                let Some(v) = it.next() else { return usage("catalog", &format!("{} needs a value\n{}", w, SAME_KEY_USAGE)) };
                pass.push(w.into_bytes());
                pass.push(v.into_bytes());
            }
            o if o.starts_with("--") => return usage("catalog", &format!("unknown option {}\n{}", o, SAME_KEY_USAGE)),
            _ => {
                if pos.len() >= 1 {
                    names.push(None);
                }
                pos.push(w);
            }
        }
    }
    let a = match Args::parse(&pass, &["data-dir", "key-file", "db", "format"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("catalog", &format!("{}\n{}", m, SAME_KEY_USAGE)),
    };
    let json = match a.opt("format") {
        None | Some("text") => false,
        Some("json") => true,
        Some(o) => return usage("catalog", &format!("--format is text or json, not {}", o)),
    };
    let Some(set) = pos.first().cloned() else { return usage("catalog", SAME_KEY_USAGE) };
    if a.opt("db").is_none() {
        return usage("catalog", &format!("name the database with --db DB\n{}", SAME_KEY_USAGE));
    }
    let s = |x: &str| Json::Str(x.to_string());
    let op = if drop {
        if names.iter().any(|n| n.is_some()) {
            return usage("catalog", &format!("--as names a member of a set that is made, not one that is dropped\n{}", SAME_KEY_USAGE));
        }
        match pos.len() {
            1 => Json::Obj(vec![("op".into(), s("drop_same_key")), ("set".into(), s(&set))]),
            2 => Json::Obj(vec![("op".into(), s("drop_same_key_member")), ("set".into(), s(&set)), ("member".into(), s(&pos[1]))]),
            _ => return usage("catalog", &format!("--drop takes the set, and at most one member\n{}", SAME_KEY_USAGE)),
        }
    } else {
        if pos.len() < 3 {
            return usage("catalog", &format!("a same-key set joins two or more files\n{}", SAME_KEY_USAGE));
        }
        let members: Vec<Json> = pos[1..]
            .iter()
            .zip(names.iter())
            .map(|(m, name)| {
                let (file, field) = match m.split_once('.') {
                    Some((f, x)) => (f, Some(x)),
                    None => (m.as_str(), None),
                };
                let mut v = vec![("file".to_string(), s(file))];
                if let Some(x) = field {
                    v.push(("field".to_string(), s(x)));
                }
                if let Some(n) = name {
                    v.push(("as".to_string(), s(n)));
                }
                Json::Obj(v)
            })
            .collect();
        Json::Obj(vec![("op".into(), s("define_same_key")), ("set".into(), s(&set)), ("members".into(), Json::Arr(members))])
    };
    let (d, sys) = match open_shared(&a, "catalog") {
        Ok(x) => x,
        Err(m) => return fail("catalog", &m),
    };
    d.catalog().set_same_key_max(sys.same_key_members());
    // as the API's catalog change does: what would break the LIVE deployment (a saved query, a form) is refused, with the list
    let reg = Registry::new(d.catalog().scope);
    let guard = |before: &catalog::State, after: &catalog::State| -> Result<(), String> {
        let live = reg.current_at(&d, before).map_err(|e| format!("[{{\"by\":\"deployment\",\"what\":{:?}}}]", e))?;
        if live.version == 0 || (live.files.is_empty() && live.frozen.is_none()) {
            return Ok(());
        }
        let broken = studio::check::breaks_live(&live.files, live.frozen.as_deref(), before, after);
        if broken.is_empty() {
            Ok(())
        } else {
            Err(text::json::Json::Arr(broken.iter().map(|x| x.to_json()).collect()).to_text())
        }
    };
    // DF-55 (H8): the same-key change is a catalog change too: what it did to the live programs is logged, name, code and line only
    let before_live = reg.current_at(&d, &d.catalog().state()).ok();
    let report = match d.catalog().apply_guarded(&crate::admin::actor(), "local", &op, Some(&guard)) {
        Ok(r) => r,
        Err(catalog::Error::Refused(m)) => return fail("catalog", &format!("catalog.breaks_live: the change would break the live deployment and nothing was changed: {}", m)),
        Err(e) => return fail("catalog", &e.to_string()),
    };
    if let (Some(b), Ok(a)) = (&before_live, reg.current_at(&d, &d.catalog().state())) {
        for p in programs::deploy::newly_affected(b, &a) {
            oslayer::errln!("wmv catalog: the program {} {} ({} at line {})", p.name, if p.held { "is now held and does not run" } else { "runs with a warning" }, p.code, p.line);
        }
    }
    if json {
        oslayer::outln!("{}", report.to_text());
        return 0;
    }
    use auth::jx::Get;
    if let Some(Json::Arr(ms)) = report.get("members") {
        let shown: Vec<String> = ms
            .iter()
            .map(|m| {
                let (file, name, by) = (m.str("file").unwrap_or(""), m.str("as").unwrap_or(""), m.str("by").unwrap_or("id"));
                format!("{}{} (by {})", file, if name != file { format!(" as {}", name) } else { String::new() }, by)
            })
            .collect();
        oslayer::outln!("same-key set {}: {}", set, shown.join(", "));
    } else if let Some(m) = report.str("dropped_member") {
        oslayer::outln!("same-key set {}: member {} dropped", set, m);
    } else {
        oslayer::outln!("same-key set {} dropped", set);
    }
    0
}

const HEALTH_USAGE: &str = "Usage:
  wmv catalog check --health [FILE] --db DB [--format json|text] [--data-dir DIR] [--key-file FILE]
The data health: counts, never values.  Per group (a table inside a record) the rows and bytes a record holds, the growth in the audit
journal's window, the writes refused as stale and the level these make (ok, notice, warning, serious) with the plain reason and the fix;
per field the values that do not fit.  Without FILE, every file.  The same answer as GET /api/v1/dbs/DB/catalog/health.";

/// `wmv catalog check --health [FILE] --db DB [--format json|text]`: the data health, the answer of `GET /dbs/{db}/catalog/health`.
pub fn run_catalog_health(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "format"], &["health"]) {
        Ok(a) => a,
        Err(m) => return usage("catalog", &format!("{}\n{}", m, HEALTH_USAGE)),
    };
    let json = match a.opt("format") {
        None | Some("text") => false,
        Some("json") => true,
        Some(o) => return usage("catalog", &format!("--format is text or json, not {}", o)),
    };
    if a.pos.first().map(String::as_str) != Some("check") || a.pos.len() > 2 || !a.flag("health") {
        return usage("catalog", HEALTH_USAGE);
    }
    if a.opt("db").is_none() {
        return usage("catalog", &format!("name the database with --db DB\n{}", HEALTH_USAGE));
    }
    let (d, sys) = match open_shared(&a, "catalog") {
        Ok(x) => x,
        Err(m) => return fail("catalog", &m),
    };
    let only = a.pos.get(1).map(String::as_str);
    let doc = match db::health::health(&d, &sys.health_levels(), &|_| true, only) {
        Ok(x) => x,
        Err(e) => return fail("catalog", &e.to_string()),
    };
    if json {
        oslayer::outln!("{}", doc.to_text());
        return 0;
    }
    use auth::jx::Get;
    let num = |j: &text::json::Json, k: &str| j.num(k).unwrap_or(0);
    let list = |j: &text::json::Json, k: &str| match j.get(k) {
        Some(text::json::Json::Arr(x)) => x.clone(),
        _ => Vec::new(),
    };
    for f in list(&doc, "files") {
        let mut head = format!("{}: {} record(s)", f.str("name").unwrap_or(""), num(&f, "records"));
        if let Some(s) = f.num("sampled") {
            head.push_str(&format!(", {} read (a sample)", s));
        }
        oslayer::outln!("{}", head);
        for g in list(&f, "groups") {
            let (rows, bytes, growth) = (g.get("rows").cloned().unwrap_or(text::json::Json::Null), g.get("bytes").cloned().unwrap_or(text::json::Json::Null), g.get("growth").cloned().unwrap_or(text::json::Json::Null));
            oslayer::outln!(
                "  group {}: {} - rows median {}, p95 {}, max {}; bytes median {}, p95 {}, max {}; rows added {}, removed {} in {} days{}; {} stale write(s)",
                g.str("name").unwrap_or(""),
                g.str("level").unwrap_or(""),
                num(&rows, "median"),
                num(&rows, "p95"),
                num(&rows, "max"),
                num(&bytes, "median"),
                num(&bytes, "p95"),
                num(&bytes, "max"),
                num(&growth, "rows_added"),
                num(&growth, "rows_removed"),
                num(&growth, "window_days"),
                if growth.boolean("always_growing") == Some(true) { " (only ever grows)" } else { "" },
                num(&g, "stale_writes")
            );
            if let Some(r) = g.str("reason") {
                oslayer::outln!("    {}", r);
                oslayer::outln!("    fix: {}", g.str("fix").unwrap_or("").replace('_', " "));
            }
        }
        for x in list(&f, "fields") {
            if num(&x, "invalid") > 0 {
                oslayer::outln!("  field {}: {} value(s) do not fit", x.str("name").unwrap_or(""), num(&x, "invalid"));
            }
        }
    }
    0
}

pub fn run_check(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "format"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("project", &format!("{}\n{}", m, CHECK_USAGE)),
    };
    let json = match a.opt("format") {
        None | Some("text") => false,
        Some("json") => true,
        Some(o) => return usage("project", &format!("--format is text or json, not {}", o)),
    };
    let Some(dir) = a.pos.first().map(PathBuf::from) else { return usage("check", CHECK_USAGE) };
    let project = match project_from_dir(&dir) {
        Ok(x) => x,
        Err(m) => return fail("check", &m),
    };
    let opened = if a.opt("db").is_some() {
        match open(&a, "check") {
            Ok(x) => Some(x.0),
            Err(m) => return fail("check", &m),
        }
    } else {
        None
    };
    let st = opened.as_ref().map(|d| d.catalog().state());
    let report = match studio::check_project(&project.programs, &project.files, &project.misplaced, st.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail("check", &e.to_string()),
    };
    let ds = shown(report.diags.clone(), &project);
    let errors = ds.iter().filter(|d| d.is_error()).count();
    if json {
        let doc = auth::jx::obj(vec![
            ("ok", text::json::Json::Bool(errors == 0)),
            ("errors", auth::jx::n(errors as u64)),
            ("warnings", auth::jx::n((ds.len() - errors) as u64)),
            ("diagnostics", studio::diag::diags_json(&ds)),
        ]);
        oslayer::outln!("{}", doc.to_text());
    } else {
        for x in &ds {
            oslayer::errln!("{}", x.terminal().trim_end());
        }
        oslayer::outln!("{} program(s), {} file(s) checked: {} error(s), {} warning(s)", project.programs.len(), project.files.len(), errors, ds.len() - errors);
    }
    i32::from(errors > 0)
}

pub fn run_schema(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &[], &[]) {
        Ok(a) => a,
        Err(m) => return usage("schema", &format!("{}\n{}", m, SCHEMA_USAGE)),
    };
    let Some(dir) = a.pos.first().map(PathBuf::from) else { return usage("schema", SCHEMA_USAGE) };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail("schema", &format!("{}: {}", dir.display(), db::master::reason(&e)));
    }
    for kind in studio::formats::KINDS {
        let name = studio::formats::schema_file_name(kind);
        let doc = studio::formats::schema(kind).expect("a kind has a schema");
        if let Err(e) = std::fs::write(dir.join(&name), format!("{}\n", doc.to_text())) {
            return fail("schema", &format!("{}: {}", name, db::master::reason(&e)));
        }
        oslayer::outln!("wrote {}", dir.join(&name).display());
    }
    0
}

pub fn run_pull(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("pull", &format!("{}\n{}", m, PULL_USAGE)),
    };
    let Some(dir) = a.pos.first().map(PathBuf::from) else { return usage("pull", PULL_USAGE) };
    let (d, _) = match open(&a, "pull") {
        Ok(x) => x,
        Err(m) => return fail("pull", &m),
    };
    let snap = match d.store().snapshot() {
        Ok(s) => s,
        Err(e) => return fail("pull", &e.to_string()),
    };
    let meta = match read_meta(&snap.as_ref()) {
        Ok(m) => m,
        Err(m) => return fail("pull", &m),
    };
    let data = match read_version(&snap.as_ref(), &meta, meta.live) {
        Ok(Some(x)) => x,
        Ok(None) => return fail("pull", "no version is live: promote one first"),
        Err(m) => return fail("pull", &m),
    };
    let (version, sources) = (meta.live, &data.sources);
    // a folder is made when a file is written into it: no empty folders, and a kind added later is pulled too
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail("pull", &format!("{}: {}", dir.display(), db::master::reason(&e)));
    }
    for (name, src) in sources {
        let at = dir.join("programs").join(format!("{}.bas", name));
        if let Err(e) = at.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&at, src)) {
            return fail("pull", &format!("{}.bas: {}", name, db::master::reason(&e)));
        }
    }
    for f in &data.files {
        let rel = studio::check::project_path(f);
        let at = dir.join(&rel);
        if let Err(e) = at.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&at, &f.text)) {
            return fail("pull", &format!("{}: {}", rel, db::master::reason(&e)));
        }
    }
    // the catalog, as files/NAME.file.json (the declarations a deploy applies on promote)
    let st = d.catalog().state();
    let mut declared = 0;
    for (name, meta) in st.files.iter() {
        let Some(def) = &meta.def else { continue };
        if !programs::deploy::valid_file_name(&name.to_ascii_lowercase()) {
            continue;
        }
        let field_json = |f: &catalog::FieldDef| -> text::json::Json {
            use auth::jx;
            let mut v = vec![("name", jx::s(&f.name)), ("type", jx::s(&f.ty.name()))];
            if f.required {
                v.push(("required", text::json::Json::Bool(true)));
            }
            if f.unique {
                v.push(("unique", text::json::Json::Bool(true)));
            }
            if f.indexed {
                v.push(("indexed", text::json::Json::Bool(true)));
            }
            if f.ci {
                v.push(("ci", text::json::Json::Bool(true)));
            }
            if !f.allowed.is_empty() {
                v.push(("allowed", jx::arr_s(f.allowed.iter().map(|x| x.as_str()))));
            }
            if let Some(r) = &f.regex {
                v.push(("pattern", jx::s(r)));
            }
            if f.pos != 0 && meta.is_encrypted(f.pos) {
                v.push(("encrypted", text::json::Json::Bool(true)));
            }
            if let Some(h) = &f.heading {
                v.push(("heading", jx::s(h)));
            }
            if f.shape != catalog::model::Shape::Single && f.group.is_none() {
                v.push(("list", text::json::Json::Bool(true)));
            }
            jx::obj(v)
        };
        let plain: Vec<text::json::Json> = def.fields.iter().filter(|f| f.group.is_none() && !f.is_ref() && f.computed.is_none()).map(field_json).collect();
        let groups: Vec<text::json::Json> = def
            .groups
            .iter()
            .map(|g| auth::jx::obj(vec![("name", auth::jx::s(&g.name)), ("fields", text::json::Json::Arr(def.group_members(&g.name).into_iter().filter(|f| !f.is_ref() && f.computed.is_none()).map(field_json).collect()))]))
            .collect();
        let mut doc = vec![("webmv", auth::jx::n(1))];
        if !def.description.is_empty() {
            doc.push(("description", auth::jx::s(&def.description)));
        }
        doc.push(("fields", text::json::Json::Arr(plain)));
        if !groups.is_empty() {
            doc.push(("groups", text::json::Json::Arr(groups)));
        }
        let rel = format!("files/{}.file.json", name.to_ascii_lowercase());
        if let Err(e) = std::fs::create_dir_all(dir.join("files")).and_then(|_| std::fs::write(dir.join(&rel), format!("{}\n", auth::jx::obj(doc).to_text()))) {
            return fail("pull", &format!("{}: {}", rel, db::master::reason(&e)));
        }
        declared += 1;
    }
    oslayer::outln!("pulled version {}: {} programs, {} files, {} file declarations into {}", version, sources.len(), data.files.len(), declared, dir.display());
    0
}

/// `wmv approve` is retired: it answers a refusal that names `wmv trust` (a program's definer rights and os access are
/// TRUSTED by the digest of its source; approval is a person approving an agent's act).
pub fn run_approve(_raw: &[Vec<u8>]) -> i32 {
    usage("approve", "This command is now `wmv trust`. Use `wmv trust NAME --db DB --digest DIGEST [--definer] [--os PATH...]`; `wmv trust --list --db DB` lists, `--withdraw NAME` takes the trust away.")
}

/// `wmv trust NAME --db DB --digest D [--definer] [--os PATH[:rw]...]`: a program's definer rights and os access, by the
/// digest of its source.
pub fn run_trust(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "digest", "os", "withdraw", "hash", "path", "format"], &["definer", "list"]) {
        Ok(a) => a,
        Err(m) => return usage("trust", &format!("{}\n{}", m, TRUST_USAGE)),
    };
    if !a.flag("list") && a.opt("withdraw").is_none() && (a.pos.is_empty() || a.opt("digest").is_none()) {
        return usage("trust", &format!("name the program and its digest: trust NAME --db DB --digest DIGEST (or --list)\n{}", TRUST_USAGE));
    }
    if a.opt("hash").is_some() || a.opt("path").is_some() {
        return fail("trust", &format!("The options --hash and --path are retired. Use --digest DIGEST, and --os PATH[:rw] for each path.\n{}", TRUST_USAGE));
    }
    let (d, _) = match open(&a, "trust") {
        Ok(x) => x,
        Err(m) => return fail("trust", &m),
    };
    let reg = Registry::new(d.catalog().scope);
    let loaded = match reg.current(&d, catalog_version(&d)) {
        Ok(l) => l,
        Err(m) => return fail("trust", &m),
    };
    if a.flag("list") {
        let trusts = match approve::list(d.store().as_ref()) {
            Ok(t) => t,
            Err(m) => return fail("trust", &m),
        };
        let json = match crate::admin::json_format(&a) {
            Ok(j) => j,
            Err(m) => return crate::admin::fail_or_usage("trust", &m),
        };
        let text = approve::listing(&loaded, &trusts, json);
        if json {
            oslayer::outln!("{}", text);
        } else {
            for line in text.lines() {
                oslayer::outln!("{}", line);
            }
        }
        return 0;
    }
    if let Some(n) = a.opt("withdraw") {
        return match approve::withdraw(&d, n, &crate::admin::actor(), "local") {
            Ok(true) => {
                oslayer::outln!("withdrew the trust of {}", n);
                0
            }
            Ok(false) => fail("trust", &format!("There was no trust of {} to withdraw.", n)),
            Err(m) => fail("trust", &m),
        };
    }
    let Some(name) = a.pos.first() else { return usage("trust", TRUST_USAGE) };
    // The os paths: each `--os PATH[:rw]`, and any further words after the name (`--os /a /b:rw`).
    let mut paths = Vec::new();
    for p in a.opts.get("os").into_iter().flatten().chain(a.pos.iter().skip(1)) {
        match p.strip_suffix(":rw") {
            Some(x) => paths.push((x.to_string(), true)),
            None => paths.push((p.clone(), false)),
        }
    }
    let os = a.opts.contains_key("os");
    let req = approve::Request { name: name.to_ascii_lowercase(), digest: a.opt("digest").unwrap_or("").to_string(), definer: a.flag("definer"), os, paths };
    match approve::approve(&d, &loaded, &req, &a.data_dir(), &crate::admin::actor(), "local") {
        Ok(x) => {
            oslayer::outln!("trusted {} ({}){}", x.name, x.digest, if x.os { format!(" with os access to {} path(s)", x.paths.len()) } else { String::new() });
            0
        }
        Err(m) => fail("trust", &m),
    }
}

/// The person lacks the run right of the program in the database (or has no standing there): the question of a job's definition (Y10 a)
/// and of the mark in `wmv job list` (X13).  Asked of `decide`, as the job door asks it at every run.
fn lacks_run_right(sys: &auth::System, db_name: &str, user: &str, program: &str) -> bool {
    let Ok(Some(u)) = sys.user(user) else { return true };
    let Some(p) = sys.principal(&u, db_name, None, false) else { return true };
    auth::authz::decide(&auth::authz::Subject::of_principal(auth::authz::Door::Job, &p), auth::authz::Privilege::ProgramRun, &auth::authz::Object::db(db_name).program(program), &auth::authz::NoFacts).is_err()
}

pub fn run_job(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "user", "every", "daily", "arg", "time-seconds", "output-bytes", "schedule", "missed", "retries", "retry-wait", "count", "from", "format"], &[]) {
        Ok(a) => a,
        Err(m) => return usage("job", &format!("{}\n{}", m, JOB_USAGE)),
    };
    let cmd = a.pos.first().map(String::as_str).unwrap_or("");
    if let Err(m) = crate::admin::json_format(&a) {
        return crate::admin::fail_or_usage("job", &m);
    }
    let (d, sys) = match open(&a, "job") {
        Ok(x) => x,
        Err(m) => return fail("job", &m),
    };
    let db_name = a.opt("db").unwrap_or("").to_string();
    let actor = &crate::admin::actor();
    let st = d.catalog().state();
    let now = journal_now();
    match cmd {
        "schedule" => {
            let (Some(id), Some(program), Some(user)) = (a.pos.get(1), a.pos.get(2), a.opt("user")) else { return usage("job", JOB_USAGE) };
            let schedule = match (a.opt("every"), a.opt("daily"), a.opt("schedule")) {
                (Some(n), None, None) => n.parse().map_err(|_| "--every is a number of seconds".to_string()).and_then(Schedule::every),
                (None, Some(t), None) => Schedule::daily(t),
                (None, None, Some(t)) => Schedule::parse(t),
                (None, None, None) => Ok(Schedule::Manual),
                _ => Err("give one of --schedule, --every or --daily".to_string()),
            };
            let schedule = match schedule {
                Ok(s) => s,
                Err(m) => return fail("job", &format!("the schedule is refused: {}", m)),
            };
            let mut pol = jobs::Policy::default();
            match a.opt("missed") {
                None | Some("skip") => {}
                Some("run-once") | Some("run once") => pol.missed = jobs::Missed::RunOnce,
                Some(o) => return fail("job", &format!("--missed is skip or run-once, not {:?}", o)),
            }
            if let Some(r) = a.opt("retries") {
                match r.parse() {
                    Ok(n) => pol.retries = n,
                    Err(_) => return fail("job", "--retries is a number, 0 to 10"),
                }
            }
            if let Some(w) = a.opt("retry-wait") {
                match w.parse() {
                    Ok(n) => pol.retry_wait_secs = n,
                    Err(_) => return fail("job", "--retry-wait is a number of seconds, 1 to 86400"),
                }
            }
            if let Err(m) = pol.validate() {
                return fail("job", &m);
            }
            if matches!(schedule, Schedule::Manual) && (a.opt("missed").is_some() || a.opt("retries").is_some()) {
                return fail("job", "--missed and --retries need a schedule: a job run by hand has no missed or retried runs");
            }
            let next = schedule.next_after(now, &|t| st.tz.offset_at(t));
            if !matches!(schedule, Schedule::Manual) && next.is_none() {
                return fail("job", "the schedule is refused: that time has already passed, so it would never run");
            }
            if let Schedule::Spec(s) = &schedule {
                oslayer::outln!("schedule: {}  (time zone {})", s.text(), st.tz.name());
                oslayer::outln!("the next run times:");
                for t in s.next_times(now, 5, &|t| st.tz.offset_at(t)) {
                    oslayer::outln!("  {}", schedule::format_local((t / 1000) as i64, &|t| st.tz.offset_at(t)));
                }
            }
            let reg = Registry::new(d.catalog().scope);
            let loaded = match reg.current(&d, st.version) {
                Ok(l) => l,
                Err(m) => return fail("job", &m),
            };
            match loaded.infos.get(&program.to_ascii_lowercase()) {
                Some(i) if i.kind != "function" => {}
                _ => return fail("job", &format!("{} is not a deployed program or subroutine", program)),
            }
            match sys.user(user) {
                Ok(Some(u)) if sys.principal(&u, &db_name, None, false).is_some() => {}
                _ => return fail("job", &format!("{} has no standing in {}", user, db_name)),
            }
            // authz-a Y10 (a): the owner must hold the program's run right, as a direct call asks it
            if lacks_run_right(&sys, &db_name, user, &program.to_ascii_lowercase()) {
                return fail("job", &format!("{} may not run the program {}: the run right on it is not theirs. An administrator gives it, or name someone who holds it.", user, program));
            }
            let id = id.to_ascii_lowercase();
            if !jobs::valid_id(&id) {
                return fail("job", "a job id is letters, digits and . _ $ % - up to 64");
            }
            let job = Job {
                id,
                program: program.to_ascii_lowercase(),
                args: a.opts.get("arg").cloned().unwrap_or_default(),
                owner: user.to_string(),
                next,
                schedule,
                time_ms: match a.opt("time-seconds").map(str::parse::<f64>) {
                    None => None,
                    Some(Ok(s)) if s.is_finite() && s > 0.0 => Some((s * 1000.0).round() as u64),
                    Some(_) => return fail("job", "--time-seconds is a number of seconds above 0 (fractions are allowed)"),
                },
                output_bytes: a.opt("output-bytes").and_then(|v| v.parse().ok()),
                created: now,
                last_run: None,
                made_by: None,
                suspended: false,
            };
            match jobs::save_with_policy(&d, &job, Some(&pol), actor, "local") {
                Ok(()) => {
                    oslayer::outln!("job {} defined: {} as {}", job.id, job.program, job.owner);
                    0
                }
                Err(m) => fail("job", &m),
            }
        }
        "run" => {
            let Some(id) = a.pos.get(1).map(|s| s.to_ascii_lowercase()) else { return usage("job", JOB_USAGE) };
            let existing = jobs::get(d.store().as_ref(), &id).unwrap_or(None);
            let job = match existing {
                Some(j) => j,
                None => {
                    let Some(user) = a.opt("user") else { return fail("job", &format!("there is no job {}: to run a deployed program once, give --user", id)) };
                    Job { id: format!("run.{}", id), program: id.clone(), args: a.opts.get("arg").cloned().unwrap_or_default(), owner: user.to_string(), schedule: Schedule::Manual, time_ms: None, output_bytes: None, created: now, next: None, last_run: None, made_by: None, suspended: false }
                }
            };
            let mut user_locale = None;
            let principal = match sys.user(&job.owner) {
                Ok(Some(u)) => {
                    user_locale = u.locale.clone();
                    sys.principal(&u, &db_name, None, false)
                }
                _ => None,
            };
            let Some(p) = principal else { return fail("job", &format!("{} has no standing in {}", job.owner, db_name)) };
            let reg = Registry::new(d.catalog().scope);
            let env = Env { helper_exe: std::env::current_exe().ok(), data_dir: a.data_dir() };
            let denied = encrypted_files(&d);
            let r = jobs::execute(
                &job,
                jobs::Exec { db: &d, registry: &reg, catalog_version: st.version, principal: &p, env: &env, denied_files: denied, utc_offset: st.tz.offset_at((now / 1000) as i64), client: "local", cancel: None, trigger: "manual (command line)", user_locale, log: Some(std::sync::Arc::new(|level: &str, msg: &str| oslayer::errln!("wmv: {}: {}", level, msg))) },
                job.next,
            );
            match r {
                Ok(run) => {
                    oslayer::out!("{}", run.output);
                    if run.status == "ok" {
                        oslayer::errln!("job {} run {}: ok", job.id, run.n);
                        0
                    } else {
                        oslayer::errln!("job {} run {}: failed: {}", job.id, run.n, run.error.as_deref().unwrap_or(""));
                        1
                    }
                }
                Err(m) => fail("job", &m),
            }
        }
        "next" => {
            let count = match a.opt("count").map(str::parse::<usize>) {
                None => 5,
                Some(Ok(n)) if (1..=100).contains(&n) => n,
                Some(_) => return fail("job", "--count is a number, 1 to 100"),
            };
            let offset = |t: i64| st.tz.offset_at(t);
            let from_ms = match a.opt("from") {
                None => now,
                Some(f) => match schedule::parse_local_moment(f) {
                    Ok(l) => (schedule::local_to_utc(l, &offset).max(0) as u64) * 1000,
                    Err(m) => return fail("job", &m),
                },
            };
            let sched = match (a.pos.get(1), a.opt("schedule")) {
                (Some(_), Some(_)) => return fail("job", "give a job id or --schedule, not both"),
                (None, None) => return usage("job", JOB_USAGE),
                (None, Some(t)) => match Schedule::parse(t) {
                    Ok(s) => s,
                    Err(m) => return fail("job", &format!("the schedule is refused: {}", m)),
                },
                (Some(id), None) => match jobs::get(d.store().as_ref(), &id.to_ascii_lowercase()) {
                    Ok(Some(j)) => j.schedule,
                    Ok(None) => return fail("job", &format!("there is no job {}", id)),
                    Err(m) => return fail("job", &m),
                },
            };
            let times: Vec<u64> = match &sched {
                Schedule::Spec(s) => s.next_times(from_ms, count, &offset),
                other => {
                    let mut v = Vec::new();
                    let mut t = from_ms;
                    while v.len() < count {
                        match other.next_after(t, &offset) {
                            Some(n) => {
                                v.push(n);
                                t = n;
                            }
                            None => break,
                        }
                    }
                    v
                }
            };
            if times.is_empty() {
                oslayer::errln!("job: {} has no next run time", sched.describe());
                return 1;
            }
            for t in times {
                oslayer::outln!("{}", schedule::format_local((t / 1000) as i64, &offset));
            }
            0
        }
        "list" if a.opt("format") == Some("json") => {
            let items: Vec<text::json::Json> = jobs::list(d.store().as_ref())
                .unwrap_or_default()
                .iter()
                .map(|j| {
                    auth::jx::obj(vec![
                        ("id", auth::jx::s(&j.id)),
                        ("program", auth::jx::s(&j.program)),
                        ("user", auth::jx::s(&j.owner)),
                        ("schedule", auth::jx::s(&j.schedule.describe())),
                        ("next_at", j.next.map_or(text::json::Json::Null, |n| auth::jx::s(&http::timefmt::iso8601(n)))),
                        ("run_right_missing", text::json::Json::Bool(lacks_run_right(&sys, &db_name, &j.owner, &j.program))),
                    ])
                })
                .collect();
            oslayer::outln!("{}", crate::admin::items_json(items));
            0
        }
        "list" => {
            for j in jobs::list(d.store().as_ref()).unwrap_or_default() {
                let pol = jobs::policy(d.store().as_ref(), &j.id).unwrap_or_default();
                let rules = format!("missed {}, retries {}", if pol.missed == jobs::Missed::RunOnce { "run once" } else { "skip" }, pol.retries);
                // X13: a job whose owner lacks the run right of its program fails at its next run: marked here
                let mark = if lacks_run_right(&sys, &db_name, &j.owner, &j.program) { "\t(run right missing: the owner may not run this program)" } else { "" };
                oslayer::outln!("{}\t{}\t{}\t{}\tnext {}\t{}{}", j.id, j.program, j.owner, j.schedule.describe(), j.next.map_or("-".to_string(), |n| schedule::format_local((n / 1000) as i64, &|t| st.tz.offset_at(t))), rules, mark);
            }
            0
        }
        "runs" => {
            let Some(id) = a.pos.get(1) else { return usage("job", JOB_USAGE) };
            for r in jobs::runs(d.store().as_ref(), &id.to_ascii_lowercase(), 20).unwrap_or_default() {
                let note = match (r.status, r.error.as_deref().and_then(|e| text::json::parse(e).ok())) {
                    ("skipped", Some(e)) => format!("\t{}", auth::jx::Get::str(&e, "code").unwrap_or("")),
                    _ if r.attempt > 1 => format!("\tretry {}", r.attempt - 1),
                    _ => String::new(),
                };
                oslayer::outln!("run {}\t{}\t{}\t{}\t{} bytes of output{}", r.n, http::timefmt::iso8601(r.started), r.status, r.trigger, r.output.len(), note);
            }
            0
        }
        "cancel" => {
            let Some(id) = a.pos.get(1) else { return usage("job", JOB_USAGE) };
            match jobs::remove(&d, &id.to_ascii_lowercase(), actor, "local") {
                Ok(true) => {
                    oslayer::outln!("cancelled job {}", id);
                    0
                }
                Ok(false) => fail("job", &format!("there is no job {}", id)),
                Err(m) => fail("job", &m),
            }
        }
        _ => fail("job", JOB_USAGE),
    }
}

fn journal_now() -> u64 {
    http::timefmt::now_ms()
}

/// The files with encrypted fields (a program cannot reach them): from the catalog.
fn encrypted_files(d: &db::Database) -> Vec<String> {
    let Ok(files) = catalog::filerec::list(d.store().as_ref()) else { return Vec::new() };
    files.into_iter().filter(|(row, _)| !row.encrypted.is_empty()).map(|(row, _)| row.name).collect()
}

/// `wmv os-helper`: the confined helper process of a program run (not for people to run).
pub fn run_os_helper(raw: &[Vec<u8>]) -> i32 {
    programs::oshelper::run_helper(raw)
}

// ---------------------------------------------------------------------------------------- reports

const REPORT_USAGE: &str = "Usage:
  wmv report run --db DB NAME [--param NAME=VALUE]... [--user USER] [--as html|text|csv|pdf] [--out FILE] [--width N] [--lines N] [--font FAMILY] [--font-dir DIR]...
  wmv report run --db DB --default FILE [...the same]
  wmv report print --db DB NAME --printer PRINTER [--copies N] [--duplex] [--param NAME=VALUE]... [--user USER] [--wait SECONDS] [--font FAMILY] [--font-dir DIR]... [--cups ADDR]
  wmv report print --db DB --default FILE --printer PRINTER [...the same]
  wmv report status --db DB --printer PRINTER JOB [--cups ADDR]
  wmv report printers --db DB [--add QUEUE --name TEXT | --remove QUEUE | --options PRINTER] [--cups ADDR]
`run` works a report out and prints it (or writes it to --out): NAME is a report of the LIVE deployment;
--default FILE runs the generated list report of a file instead. It runs as USER, with that user's rights on
the files (without --user it is local administration and sees every file); an encrypted field is always
shown as *** here. --as is html (a self-contained page for the screen and the browser's print box), text
(fixed width: --width columns, default 100; --lines N breaks it into pages of N lines), csv (the data of a
list report) or pdf (made here, fonts embedded; needs --out; --font names the family, default Noto Sans, found
in the fonts directories of the machine plus any --font-dir). A report's parameters are given with
--param NAME=VALUE and are typed by their declaration.
`print` makes the PDF and sends it to a printer of the database through the machine's CUPS (IPP on the
loopback only; --cups ADDR may name 127.0.0.1, ::1 or localhost with a port, nothing else). The printers a
database may use are named by an administrator with `printers` (none as delivered: nothing prints);
PRINTER is a display name or a queue name. --duplex asks for two-sided printing (long edge on a portrait page,
short edge on a landscape one) and is refused when the queue does not offer it. It shows the job's state at
once, or follows it for up to --wait seconds; `status` shows a job's state later. Every print is audited
(who, report, printer, pages - never the content).
`printers` lists the printers of DB; --add QUEUE --name TEXT names one (a CUPS queue and what people call it),
--remove QUEUE takes one away, --options PRINTER asks CUPS what the queue offers. Changing the list is local
administration (root or the wmv user) and audited.
`check` checks the reports/*.report.json files of a project exactly as `wmv project deploy` would, against the
database's catalog with --db, and shows only their diagnostics. Exit status 1 when there is an error.";

/// What the query layer asks of the person a report runs as: their file rights only.  The command line holds
/// no field keys, so an encrypted field is masked for everyone; a read of a sensitive file is audited.
struct ReportHost<'a> {
    principal: Option<&'a auth::Principal>,
    db: &'a db::Database,
    client: String,
}

impl query::Host for ReportHost<'_> {
    fn may_read(&self, file: &str) -> bool {
        // (`file.read` at the command line's own door; with no `--user` there is no person to ask)
        self.principal.is_none_or(|p| auth::authz::decide(&auth::authz::Subject::of_principal(auth::authz::Door::Local, p), auth::authz::Privilege::FileRead, &auth::authz::Object::db(self.db.name()).file(file), &auth::authz::NoFacts).is_ok())
    }
    fn may_decrypt(&self, _file: &str, _pos: u32) -> bool {
        false
    }
    fn present(&self, _file: &str, _ks: u32, _id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8> {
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
    fn audit_read(&self, file: &str, id: &[u8], fields: &[u32]) -> bool {
        use journal::audit::{self, Action, Entry, Outcome};
        let ks = self.db.catalog().state().files.get(file).map_or(0, |m| m.row.ks);
        let e = Entry {
            time_ms: audit::now_ms(),
            session: 0,
            actor: self.principal.map_or_else(crate::admin::actor, |p| p.actor()),
            client: self.client.clone(),
            database: self.db.name().to_string(),
            file: ks,
            record_id: id.to_vec(),
            fields: fields.to_vec(),
            action: Action::Read,
            outcome: Outcome::Success,
            before: None,
            after: None,
        };
        self.db.journals().audit.append(&[e]).is_ok()
    }
}

/// `wmv report run | check`.
pub fn run_report(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["data-dir", "key-file", "db", "default", "param", "user", "format", "as", "out", "width", "lines", "font", "font-dir", "printer", "copies", "wait", "cups", "add", "name", "remove", "options"], &["json", "duplex"]) {
        Ok(a) => a,
        Err(m) => return usage("report", &format!("{}\n{}", m, REPORT_USAGE)),
    };
    match a.pos.first().map(String::as_str) {
        Some("run") => report_run(&a),
        Some("check") => usage("report", "`report check` is retired: reports are checked with the rest of the project, `wmv project check DIR [--db DB]`"),
        Some("print") => report_print(&a),
        Some("status") => report_status(&a),
        Some("printers") => report_printers(&a),
        _ => fail("report", REPORT_USAGE),
    }
}

/// A report worked out, ready for a renderer or a printer.
struct Built<'a> {
    doc: report::Doc,
    d: &'a Arc<db::Database>,
    /// Who the report ran as (the audit's actor).
    actor: &'a str,
    /// The name the person gave (the report's name, or `default FILE`).
    label: String,
}

fn pdf_opts(a: &Args) -> report::pdf::PdfOpts {
    let mut o = report::pdf::PdfOpts::default();
    if let Some(f) = a.opt("font") {
        o.family = f.to_string();
    }
    o.font_dirs = a.opts.get("font-dir").map(|v| v.iter().map(PathBuf::from).collect()).unwrap_or_default();
    o
}

fn report_run(a: &Args) -> i32 {
    if let Some(f) = a.opt("format") {
        if !matches!(f, "json" | "text") {
            return usage("report", &format!("--format is the form of the answer (text or json); the document a report makes is `--as html|text|csv|pdf`, not --format {}", f));
        }
    }
    let format = a.opt("as").unwrap_or("html");
    if !matches!(format, "html" | "text" | "csv" | "pdf") {
        return usage("report", &format!("--as is html, text, csv or pdf, not {:?}", format));
    }
    if format == "pdf" && a.opt("out").is_none() {
        return fail("report", "--as pdf needs --out FILE (a PDF is not text for a terminal)");
    }
    let num = |o: &str| -> Result<Option<usize>, String> {
        match a.opt(o) {
            None => Ok(None),
            Some(v) => v.parse::<usize>().ok().filter(|n| *n > 0).map(Some).ok_or_else(|| format!("--{} is a number of at least 1", o)),
        }
    };
    let (width, lines) = match (num("width"), num("lines")) {
        (Ok(w), Ok(l)) => (w.unwrap_or(100), l),
        (Err(m), _) | (_, Err(m)) => return fail("report", &m),
    };
    report_work(a, &|_, _| Ok(()), &mut |b| {
        let (out, pages): (Vec<u8>, Option<usize>) = match format {
            "html" => (report::html::render(&b.doc).into_bytes(), None),
            "csv" => (report::csv::render(&b.doc).into_bytes(), None),
            "pdf" => match report::pdf::render(&b.doc, &pdf_opts(a)) {
                Ok(p) => {
                    for n in &p.notes {
                        oslayer::errln!("note: {}", n);
                    }
                    (p.bytes, Some(p.pages))
                }
                Err(m) => return fail("report", &m),
            },
            _ => (report::textout::render(&b.doc, &report::textout::TextOpts { width, lines_per_page: lines }).into_bytes(), None),
        };
        match a.opt("out") {
            Some(f) => match std::fs::write(f, &out) {
                Ok(()) => {
                    match pages {
                        Some(p) => oslayer::outln!("wrote {} ({} record(s), {} page(s), {} bytes)", f, b.doc.records, p, out.len()),
                        None => oslayer::outln!("wrote {} ({} record(s), {} bytes)", f, b.doc.records, out.len()),
                    }
                    0
                }
                Err(e) => fail("report", &format!("{}: {}", f, db::master::reason(&e))),
            },
            None => {
                oslayer::out!("{}", String::from_utf8_lossy(&out));
                0
            }
        }
    })
}

/// Opens the database, works the report out as the user asked, and hands it to `then`.  `pre` is asked as soon as the
/// system database is open, before anything is read: a refusal ends the command with that message.
fn report_work(a: &Args, pre: &dyn Fn(&auth::System, &str) -> Result<(), String>, then: &mut dyn FnMut(Built) -> i32) -> i32 {
    let name = a.pos.get(1).map(String::as_str);
    let default_file = a.opt("default");
    if name.is_some() == default_file.is_some() || a.pos.len() > 2 {
        return usage("report", REPORT_USAGE);
    }
    let (d, sys) = match open_shared(a, "report") {
        Ok(x) => x,
        Err(m) => return fail("report", &m),
    };
    let db_name = a.opt("db").unwrap_or("").to_string();
    if let Err(m) = pre(&sys, &db_name) {
        return fail("report", &m);
    }
    let st = d.catalog().state();
    let principal = match a.opt("user") {
        None => None,
        Some(u) => match sys.user(u) {
            Ok(Some(user)) => match sys.principal(&user, &db_name, None, false) {
                Some(p) => Some(p),
                None => return fail("report", &format!("{} has no standing in {}", u, db_name)),
            },
            _ => return fail("report", &format!("there is no user {}", u)),
        },
    };
    let host = ReportHost { principal: principal.as_ref(), db: &d, client: "wmv report".to_string() };
    // the report, and the saved query it reads
    let (rep, saved) = match (name, default_file) {
        (_, Some(file)) => match report::default::default_report(&st, &host, file) {
            Ok(r) => (r, None),
            Err(e) => return fail("report", &e.to_string()),
        },
        (Some(n), None) => {
            let reg = Registry::new(d.catalog().scope);
            let loaded = match reg.current(&d, st.version) {
                Ok(l) => l,
                Err(m) => return fail("report", &m),
            };
            let Some(f) = loaded.file("report", &n.to_ascii_lowercase()) else {
                let have: Vec<&str> = loaded.files.iter().filter(|f| f.kind == "report").map(|f| f.name.as_str()).collect();
                return fail("report", &format!("the live deployment of {} has no report {} (its reports: {})", db_name, n, if have.is_empty() { "none".to_string() } else { have.join(", ") }));
            };
            let rep = match text::json::parse(&f.text).map_err(|e| e.to_string()).and_then(|j| report::model::Report::from_json(&j)) {
                Ok(r) => r,
                Err(m) => return fail("report", &format!("the report {} cannot be read: {}", n, m)),
            };
            let saved = match &rep.data {
                report::model::Data::Query(q) => match loaded.file("query", q).map(|qf| text::json::parse(&qf.text).map(|j| report::model::SavedQuery::from_json(&j))) {
                    Some(Ok(s)) => Some(s),
                    _ => return fail("report", &format!("the report reads the saved query {}, which the live deployment does not have", q)),
                },
                report::model::Data::Tree(_) => None,
            };
            (rep, saved)
        }
        (None, None) => return usage("report", REPORT_USAGE),
    };
    let mut given: Vec<(String, String)> = Vec::new();
    for p in a.opts.get("param").map(|v| v.as_slice()).unwrap_or(&[]) {
        match p.split_once('=') {
            Some((k, v)) => given.push((k.to_string(), v.to_string())),
            None => return fail("report", "--param is NAME=VALUE"),
        }
    }
    let params = match report::params::typed(&report::params::declared(&rep, saved.as_ref()), &given) {
        Ok(p) => p,
        Err(m) => return fail("report", &m),
    };
    let snap = match d.store().snapshot() {
        Ok(s) => s,
        Err(e) => return fail("report", &e.to_string()),
    };
    let engine = query::Engine::new();
    let owner = principal.as_ref().map_or_else(crate::admin::actor, |p| p.user().to_string());
    let env = report::RunEnv { rd: &snap.as_ref(), st: &st, host: &host, engine: &engine, owner: &owner };
    let doc = match report::run(&env, &rep, saved.as_ref(), &params, &report::RunOpts::default()) {
        Ok(x) => x,
        Err(e) => return fail("report", &e.to_string()),
    };
    drop(snap);
    for n in &doc.notes {
        oslayer::errln!("note: {}", n);
    }
    let label = match (name, default_file) {
        (Some(n), _) => n.to_string(),
        (_, Some(f)) => format!("default {}", f),
        _ => String::new(),
    };
    then(Built { doc, d: &d, actor: &owner, label })
}

// ---------------------------------------------------------------------------------------- printing

/// The printers a database may use (an empty list: printing is off).
fn printers_of(sys: &auth::System, db: &str) -> Vec<report::printers::Printer> {
    // the database's setting `report_printers` (a JSON list; delivered empty)
    report::printers::parse(sys.db_value(db, "report_printers").as_text())
}

fn cups_endpoint(a: &Args) -> Result<report::ipp::Endpoint, String> {
    report::ipp::Endpoint::parse(a.opt("cups").unwrap_or("localhost"))
}

/// The audit entry of a print: who, which report, which printer, how many pages - never the content.
#[allow(clippy::too_many_arguments)]
fn audit_print(d: &db::Database, actor: &str, label: &str, p: &report::printers::Printer, pages: usize, copies: u32, job: Option<i32>, outcome: journal::audit::Outcome, detail: &str) {
    use journal::audit::{self, Action, Entry};
    let mut items = vec![
        ("report", auth::jx::s(label)),
        ("printer", auth::jx::s(&p.name)),
        ("queue", auth::jx::s(&p.queue)),
        ("pages", auth::jx::n(pages as u64)),
        ("copies", auth::jx::n(copies as u64)),
    ];
    if let Some(j) = job {
        items.push(("job", auth::jx::n(j.max(0) as u64)));
    }
    if !detail.is_empty() {
        items.push(("detail", auth::jx::s(detail)));
    }
    let e = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: actor.to_string(),
        client: "wmv report print".to_string(),
        database: d.name().to_string(),
        file: 0,
        record_id: format!("print {} on {}", label, p.name).into_bytes(),
        fields: Vec::new(),
        action: Action::Read,
        outcome,
        before: None,
        after: Some(auth::jx::obj(items).to_text().into_bytes()),
    };
    if let Err(e) = d.journals().audit.append(&[e]) {
        oslayer::errln!("note: the print could not be written to the audit trail: {}", e);
    }
}

fn report_print(a: &Args) -> i32 {
    let Some(wanted) = a.opt("printer").map(str::to_string) else {
        return fail("report", "print needs --printer PRINTER (the database's printers are listed by `wmv report printers --db DB`)");
    };
    let ep = match cups_endpoint(a) {
        Ok(e) => e,
        Err(m) => return fail("report", &m),
    };
    let copies = match a.opt("copies") {
        None => 1u32,
        Some(v) => match v.parse::<u32>().ok().filter(|n| (1..=9999).contains(n)) {
            Some(n) => n,
            None => return fail("report", "--copies is a number from 1 to 9999"),
        },
    };
    let wait = match a.opt("wait") {
        None => 0u64,
        Some(v) => match v.parse::<u64>().ok().filter(|n| *n <= 600) {
            Some(n) => n,
            None => return fail("report", "--wait is a number of seconds, at most 600"),
        },
    };
    let duplex = a.flag("duplex");
    let chosen: std::cell::RefCell<Option<report::printers::Printer>> = std::cell::RefCell::new(None);
    let pre = |sys: &auth::System, db: &str| -> Result<(), String> {
        let list = printers_of(sys, db);
        if list.is_empty() {
            return Err(format!("printing is off for {}: no printer is named for it (an administrator names one with `wmv report printers --db {} --add QUEUE --name TEXT`)", db, db));
        }
        match report::printers::find(&list, &wanted) {
            Some(p) => {
                *chosen.borrow_mut() = Some(p.clone());
                Ok(())
            }
            None => Err(format!("{} has no printer {} (its printers: {})", db, wanted, list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))),
        }
    };
    report_work(a, &pre, &mut |b| {
        let Some(printer) = chosen.borrow().clone() else { return fail("report", "no printer chosen") };
        let pdf = match report::pdf::render(&b.doc, &pdf_opts(a)) {
            Ok(p) => p,
            Err(m) => return fail("report", &m),
        };
        for n in &pdf.notes {
            oslayer::errln!("note: {}", n);
        }
        let client = report::ipp::Client::new(ep.clone(), b.actor);
        let refuse = |why: String| -> i32 {
            audit_print(b.d, b.actor, &b.label, &printer, pdf.pages, copies, None, journal::audit::Outcome::Failed, &why);
            fail("report", &why)
        };
        let info = match client.printer_info(&printer.queue) {
            Ok(i) => i,
            Err(m) => return refuse(m),
        };
        let (jo, notes) = match report::ipp::plan(&info, copies, duplex, b.doc.page.landscape, report::printers::media_name(&b.doc.page.size)) {
            Ok(x) => x,
            Err(m) => return refuse(format!("{}: {}", printer.name, m)),
        };
        for n in &notes {
            oslayer::errln!("note: {}", n);
        }
        let title = if b.doc.title.is_empty() { b.label.clone() } else { b.doc.title.clone() };
        let id = match client.print_pdf(&printer.queue, &title, &pdf.bytes, &jo) {
            Ok(i) => i,
            Err(m) => return refuse(m),
        };
        audit_print(b.d, b.actor, &b.label, &printer, pdf.pages, copies, Some(id), journal::audit::Outcome::Success, "");
        oslayer::outln!("sent {:?} to {} (queue {}): {} page(s), {} copy(ies){}", title, printer.name, printer.queue, pdf.pages, copies, if jo.sides.is_some() { ", two-sided" } else { "" });
        follow_job(&client, &printer, id, wait)
    })
}

/// Shows the state of a job at once, and follows it for up to `wait` seconds.  Exit 1 when it failed.
fn follow_job(client: &report::ipp::Client, printer: &report::printers::Printer, id: i32, wait: u64) -> i32 {
    let start = std::time::Instant::now();
    let mut last = String::new();
    loop {
        match client.job_status(&printer.queue, id) {
            Ok(s) => {
                let d = s.describe();
                if d != last {
                    oslayer::outln!("job {} on {}: {}", id, printer.name, d);
                    last = d;
                }
                if s.finished() {
                    return i32::from(s.word() == "failed");
                }
            }
            Err(m) => {
                oslayer::errln!("note: the state of job {} could not be read: {}", id, m);
                return 0;
            }
        }
        if start.elapsed().as_secs() >= wait {
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn open_printers(a: &Args) -> Result<(Arc<auth::System>, String, Vec<report::printers::Printer>), String> {
    let name = a.opt("db").ok_or("report: --db DB is required")?;
    if !auth::valid_name(name) || name == auth::SYSTEM_NAME {
        return Err(format!("{:?} is not a database name", name));
    }
    let (sys, _) = open_system(a, false)?;
    let list = printers_of(&sys, name);
    Ok((sys, name.to_string(), list))
}

fn report_status(a: &Args) -> i32 {
    let (Some(wanted), Some(job)) = (a.opt("printer"), a.pos.get(1)) else { return usage("report", REPORT_USAGE) };
    let Some(id) = job.parse::<i32>().ok().filter(|n| *n > 0) else { return fail("report", "JOB is the job number `print` showed") };
    let ep = match cups_endpoint(a) {
        Ok(e) => e,
        Err(m) => return fail("report", &m),
    };
    let (_sys, db, list) = match open_printers(a) {
        Ok(x) => x,
        Err(m) => return fail("report", &m),
    };
    let Some(p) = report::printers::find(&list, wanted) else {
        return fail("report", &format!("{} has no printer {} (its printers: {})", db, wanted, if list.is_empty() { "none".to_string() } else { list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ") }));
    };
    let client = report::ipp::Client::new(ep, &crate::admin::actor());
    match client.job_status(&p.queue, id) {
        Ok(s) => {
            oslayer::outln!("job {} on {}: {}", id, p.name, s.describe());
            0
        }
        Err(m) => fail("report", &m),
    }
}

fn report_printers(a: &Args) -> i32 {
    let (sys, db, mut list) = match open_printers(a) {
        Ok(x) => x,
        Err(m) => return fail("report", &m),
    };
    let who = crate::admin::actor();
    // the change is the setting `report_printers` of the database: ONE audit entry, old and new
    let save = |list: &[report::printers::Printer], _what: String| -> Result<(), String> { sys.set_db_setting_value(&db, "report_printers", settings::Value::Text(report::printers::to_setting(list)), &who, "local").map(|_| ()) };
    if let Some(q) = a.opt("add") {
        let Some(n) = a.opt("name") else { return fail("report", "--add QUEUE needs --name TEXT (what people call the printer)") };
        if !db::Paths::of(&a.data_dir().join(&db)).data.exists() {
            return fail("report", &format!("there is no database {} in {}", db, a.data_dir().display()));
        }
        if let Err(m) = report::printers::add(&mut list, q, n) {
            return fail("report", &m);
        }
        if let Err(m) = save(&list, format!("printer {} (queue {}) may be used for reports in {}", n, q, db)) {
            return fail("report", &m);
        }
        oslayer::outln!("{} may now print reports on {} (queue {})", db, n, q);
    } else if let Some(q) = a.opt("remove") {
        if !report::printers::remove(&mut list, q) {
            return fail("report", &format!("{} has no printer with the queue {}", db, q));
        }
        if let Err(m) = save(&list, format!("queue {} may no longer be used for reports in {}", q, db)) {
            return fail("report", &m);
        }
        oslayer::outln!("{} no longer prints reports on queue {}", db, q);
    } else if let Some(wanted) = a.opt("options") {
        let ep = match cups_endpoint(a) {
            Ok(e) => e,
            Err(m) => return fail("report", &m),
        };
        let Some(p) = report::printers::find(&list, wanted) else { return fail("report", &format!("{} has no printer {}", db, wanted)) };
        let client = report::ipp::Client::new(ep, &who);
        return match client.printer_info(&p.queue) {
            Ok(i) => {
                oslayer::outln!("{} (queue {}): {}", p.name, p.queue, if i.make_model.is_empty() { "-" } else { i.make_model.as_str() });
                oslayer::outln!("  state:    {}{}{}", i.state_word(), if i.accepting { "" } else { ", not accepting jobs" }, if i.state_reasons.iter().all(|r| r == "none") { String::new() } else { format!(" ({})", i.state_reasons.join(", ")) });
                oslayer::outln!("  copies:   {}", i.copies.map_or("not stated".to_string(), |(a, b)| format!("{} to {}", a, b)));
                oslayer::outln!("  sides:    {}", if i.sides.is_empty() { "not stated".to_string() } else { i.sides.join(", ") });
                oslayer::outln!("  paper:    {}{}", if i.media.is_empty() { "not stated".to_string() } else { i.media.join(", ") }, if i.media_default.is_empty() { String::new() } else { format!(" (default {})", i.media_default) });
                0
            }
            Err(m) => fail("report", &m),
        };
    }
    if list.is_empty() {
        oslayer::outln!("{} has no printer: printing is off (name one with --add QUEUE --name TEXT)", db);
    } else {
        oslayer::outln!("printers of {}:", db);
        for p in &list {
            oslayer::outln!("  {}\tqueue {}", p.name, p.queue);
        }
    }
    0
}
