// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Programs over HTTP (E5c): deploy and list, trust, API subroutines called with JSON, the
//! per-database OpenAPI document that lists them, the one check route, and jobs.  The logic is in the `programs`
//! crate; this file maps requests onto it, applies the grants, and turns a BASIC run-time error
//! into a problem document with its code, line and stack (never an operating-system path).
//!
//! Vocabulary: a program's definer rights and operating-system access are its TRUST (by the digest of the
//! source); "approval" is only a person approving an agent's act.  Times are `*_at` RFC 3339 strings, durations
//! `*_seconds`, booleans `true` / `false` only, lists `{"items": [...], "next": ...}`.

use crate::dbs::DbHandle;
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::{Api, Ctx};
use auth::authz::{decide, Door, NoFacts, Object, Privilege, Subject};
use auth::jx::{self, Get};
use auth::Principal;
use http::Response;
use programs::apitypes;
use programs::approve;
use programs::deploy::{DeployError, Loaded};
use programs::jobs::{self, Job, JobRun, Missed, Policy, Schedule};
use programs::runner::{self, ArgVal, Env, RunFailure, RunRequest};
use programs::schedule;
use std::sync::Arc;
use std::time::Duration;
use text::json::{self, Json};

fn env_of(api: &Api) -> Env {
    Env { helper_exe: api.cfg.os_helper.clone(), data_dir: api.dir.clone() }
}

/// Where a run says it could not write the audit entry of a refused access: the server's log, as a `warn` (DF-8, A5).
fn log_hook(api: &Api, database: &str) -> Option<runner::LogHook> {
    let f = api.cfg.log.clone()?;
    let database = database.to_string();
    Some(Arc::new(move |level: &str, msg: &str| {
        let items = vec![("ts", jx::s(&http::timefmt::iso8601(Api::now()))), ("level", jx::s(level)), ("msg", jx::s(msg)), ("database", jx::s(&database))];
        f(&jx::obj(items).to_text());
    }))
}

fn denied_files(dbh: &DbHandle) -> ApiResult<Vec<String>> {
    Ok(dbh.files()?.into_iter().filter(|f| !f.encrypted.is_empty()).map(|f| f.name).collect())
}

/// A moment as the API shows it: an RFC 3339 UTC string.
fn at(ms: u64) -> Json {
    jx::s(&http::timefmt::iso8601(ms))
}

/// A text as a problem's sentence: capital first letter, full stop last.
fn sentence(m: &str) -> String {
    let mut c = m.chars();
    let mut s = match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => return String::new(),
    };
    if !s.ends_with(['.', '?', '!']) {
        s.push('.');
    }
    s
}

/// A text member of a body, required.
fn str_member<'a>(b: &'a Json, key: &str) -> ApiResult<&'a str> {
    match b.get(key) {
        Some(Json::Str(s)) => Ok(s.as_str()),
        None | Some(Json::Null) => Err(ApiError::bad(format!("The member {} is missing. Send it as text.", key)).with("field", jx::s(key))),
        Some(_) => Err(ApiError::bad(format!("The member {} must be text. Send it as text.", key)).with("field", jx::s(key))),
    }
}

/// A boolean query parameter: `true` or `false` only (`1` and `0` are refused); false when absent.
fn bool_param(ctx: &Ctx, name: &str) -> ApiResult<bool> {
    match ctx.req.query_param(name).as_deref() {
        None => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(ApiError::bad(format!("The parameter {} is true or false. Send one of them.", name)).with("field", jx::s(name))),
    }
}

/// The LIVE deployment (what every run uses) and the catalog it runs against.
fn current(dbh: &DbHandle) -> ApiResult<(Arc<Loaded>, Arc<catalog::State>)> {
    let st = dbh.catalog_state()?;
    let l = dbh.programs.current(&dbh.db, st.version).map_err(|e| ApiError::internal(format!("programs: {}", e)))?;
    Ok((l, st))
}

/// Whether `who` may be shown the MESSAGE of a program problem (DF-55 I8): it quotes source text and names fields of the files it
/// names, so it goes only to a person with Read on every catalog file it names - and only when it names one.  Everyone else sees the
/// code and the line.
pub(crate) fn may_see_message(door: Door, who: &Principal, st: &catalog::State, message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let mut named = 0;
    for tok in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|t| !t.is_empty()) {
        if let Ok(Some(m)) = st.file(tok) {
            named += 1;
            if decide(&Subject::of_principal(door, who), Privilege::FileRead, &Object::db("").file(&m.row.name), &NoFacts).is_err() {
                return false;
            }
        }
    }
    named > 0
}

/// One program problem as the API says it (E1, E5): `{name, code, line, held}` and `message` for a person who may see it.
pub(crate) fn problem_json(door: Door, p: &programs::deploy::ProgramProblem, st: &catalog::State, who: &Principal) -> Json {
    let mut v = vec![("name", jx::s(&p.name)), ("code", jx::s(&p.code)), ("line", jx::n(p.line as u64)), ("held", Json::Bool(p.held))];
    if may_see_message(door, who, st, &p.message) {
        v.push(("message", jx::s(&p.message)));
    }
    jx::obj(v)
}

/// The problems of a deployment as the API says them: always a list, `[]` when there are none.
pub(crate) fn problems_json(door: Door, l: &Loaded, st: &catalog::State, who: &Principal) -> Json {
    Json::Arr(l.problems.iter().map(|p| problem_json(door, p, st, who)).collect())
}

/// The programs a catalog change newly warned or held (E5, E17): the problems of `after` that `before` did not have (same program, code
/// and held), for the LIVE version only.  `None` for the deployment's absence (no live version: nothing is affected).
pub(crate) fn affected_programs(before: &Loaded, after: &Loaded) -> Vec<programs::deploy::ProgramProblem> {
    programs::deploy::newly_affected(before, after)
}

/// The `affected_programs` member and the audit entries of a catalog change that was made: the programs of the live deployment it newly
/// warned or held, compared before and after (I3).  One DATABASE audit entry for each, carrying the program, the code, `held` and the
/// `catalog_version` the change produced (E16; written at the change path only - a lazy rebuild logs and writes nothing, I9: a crash
/// between the catalog commit and these entries loses them, and the next lazy rebuild only logs).  Also logged, code and line only (E15).
pub(crate) fn report_affected(ctx: &Ctx, dbh: &DbHandle, who: &Principal, before: Option<&Arc<Loaded>>, after_state: &catalog::State) -> ApiResult<Json> {
    let Some(before) = before else { return Ok(Json::Arr(Vec::new())) };
    let after = dbh.programs.current_at(&dbh.db, after_state).map_err(|e| ApiError::internal(format!("programs: {}", e)))?;
    let hit = affected_programs(before, &after);
    for p in &hit {
        ctx.api.log("warn", "a catalog change affected a deployed program", vec![("database", jx::s(&dbh.name)), ("program", jx::s(&p.name)), ("code", jx::s(&p.code)), ("line", jx::n(p.line as u64)), ("held", Json::Bool(p.held))]);
    }
    if !hit.is_empty() {
        let entries: Vec<journal::audit::Entry> = hit
            .iter()
            .map(|p| journal::audit::Entry {
                time_ms: journal::audit::now_ms(),
                session: 0,
                actor: who.actor(),
                client: ctx.client.clone(),
                database: dbh.name.clone(),
                file: store::ks::AUDIT_PROJECT,
                record_id: format!("catalog change {}: program {}", after_state.version, p.name).into_bytes(),
                fields: Vec::new(),
                action: journal::audit::Action::Write,
                outcome: journal::audit::Outcome::Success,
                before: None,
                // a coded note (the audit view words it from `audit.catalog.program_affected`): the program, the code, `held` and the
                // `catalog_version` the change produced, in its params; never the message (it quotes source text)
                after: Some(
                    auth::Note::new("catalog.program_affected", format!("catalog change {} {} program {} ({})", after_state.version, if p.held { "held" } else { "warned" }, p.name, p.code))
                        .n("catalog_version", after_state.version)
                        .s("program", &p.name)
                        .s("code", &p.code)
                        .b("held", p.held)
                        .to_json()
                        .to_text()
                        .into_bytes(),
                ),
            })
            .collect();
        dbh.audit_append(&entries).map_err(|m| ApiError::internal(format!("audit: {}", m)))?;
    }
    Ok(Json::Arr(hit.iter().map(|p| problem_json(ctx.door(), p, after_state, who)).collect()))
}

/// `?version=v`: a developer's preview of a kept version.
fn version_param(ctx: &Ctx) -> ApiResult<Option<u64>> {
    match ctx.req.query_param("version") {
        None => Ok(None),
        Some(v) => v.parse::<u64>().ok().filter(|n| *n > 0).map(Some).ok_or_else(|| ApiError::bad("The version is a whole number of the deployments list. Send one of those.").with("field", jx::s("version"))),
    }
}

/// The deployment a request is about: the live one, or with `?version=v` a kept version (the
/// route is the developer role, so only a developer previews, with the developer's own rights).
fn loaded_for(ctx: &Ctx, dbh: &DbHandle) -> ApiResult<(Arc<Loaded>, Arc<catalog::State>)> {
    let Some(v) = version_param(ctx)? else { return current(dbh) };
    let st = dbh.catalog_state()?;
    let l = dbh.programs.load_version(&dbh.db, v, st.version).map_err(|e| {
        if e.starts_with("version ") {
            ApiError::new(404, "deployment.not_found", "There is no such kept version. A version is a whole number the deployments list shows.").with("version", jx::n(v))
        } else {
            ApiError::internal(format!("programs: {}", e))
        }
    })?;
    Ok((l, st))
}

/// The registry, told how many versions the system keeps.
fn registry<'a>(ctx: &Ctx, dbh: &'a DbHandle) -> &'a programs::deploy::Registry {
    dbh.programs.set_keep(ctx.api.sys.deployments_keep() as usize);
    &dbh.programs
}

/// The state of a version, in words: live, candidate (stored, newer than live), previous (was
/// live once) or superseded (older than live, never promoted).
fn state_word(v: &programs::deploy::VersionInfo, live: u64) -> &'static str {
    if v.version == live {
        "live"
    } else if v.promoted_at.is_some() {
        "previous"
    } else if v.version > live {
        "candidate"
    } else {
        "superseded"
    }
}

fn version_json(v: &programs::deploy::VersionInfo, live: u64) -> Json {
    jx::obj(vec![
        ("version", jx::n(v.version)),
        ("state", jx::s(state_word(v, live))),
        ("live", Json::Bool(v.version == live)),
        ("created_at", at(v.at)),
        ("by", jx::s(&v.by)),
        ("programs", jx::n(v.programs)),
        ("files", jx::n(v.files)),
        ("digest", jx::s(&v.digest)),
        ("promoted_at", v.promoted_at.map_or(Json::Null, at)),
        ("promoted_by", v.promoted_by.as_deref().map_or(Json::Null, jx::s)),
    ])
}

fn live_json(live: u64) -> Json {
    if live == 0 {
        Json::Null
    } else {
        jx::n(live)
    }
}

fn offset(st: &catalog::State) -> i32 {
    st.tz.offset_at(catalog::value::now_secs())
}

fn actor(ctx: &Ctx) -> String {
    ctx.principal().map(|p| p.actor()).unwrap_or_default()
}

// ---------------------------------------------------------------------------- deploy and list

fn diagnostics_json(ds: &[basic_check::Diagnostic]) -> Json {
    json::parse(&basic_check::diagnostics_json(ds)).unwrap_or(Json::Arr(vec![]))
}

/// `{"programs": {name: source}, "files": {path: text}}` of a deploy or a check.
fn bundle_of(b: &Json) -> ApiResult<(Vec<(String, String)>, Vec<programs::deploy::ProjectFile>, Vec<(String, &'static str, String)>)> {
    let mut bundle = Vec::new();
    let mut bad_programs: Vec<(String, &'static str, String)> = Vec::new();
    match b.get("programs") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(list)) => {
            for (name, v) in list {
                match v {
                    Json::Str(src) => {
                        // a program's name is its file name, programs/NAME.bas: lower-case letters, digits and _, never folded
                        if programs::deploy::valid_file_name(name) {
                            bundle.push((name.clone(), src.clone()))
                        } else {
                            bad_programs.push((format!("programs/{}.bas", name), "project.bad_name", format!("the name of a program is its file name: lower-case letters, digits and _, up to 64 (never folded: rename the program) (got {:?})", name)));
                        }
                    }
                    _ => return Err(ApiError::bad("The source of a program must be text. Send each program as a string.").with("field", jx::s(name))),
                }
            }
        }
        Some(_) => return Err(ApiError::bad("The programs member must be an object of names and sources. Send {\"name\": \"source\"}.").with("field", jx::s("programs"))),
    }
    let mut files = Vec::new();
    let mut misplaced = bad_programs;
    match b.get("files") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(list)) => {
            for (path, v) in list {
                let Json::Str(text) = v else { return Err(ApiError::bad("The text of a project file must be a string. Send each file as text.").with("file", jx::s(path))) };
                match programs::deploy::classify_project_path(path) {
                    Ok((kind, name)) => files.push(programs::deploy::ProjectFile { kind: kind.to_string(), name, text: text.clone() }),
                    Err((code, msg)) => misplaced.push((path.clone(), code, msg)),
                }
            }
        }
        Some(_) => return Err(ApiError::bad("The files member must be an object of paths and texts. Send {\"forms/orders.form.json\": \"text\"}.").with("field", jx::s("files"))),
    }
    if files.len() > limits::PROJECT_FILES_PER_DEPLOYMENT {
        return Err(ApiError::new(422, "deploy.invalid", format!("A deployment holds at most {} project files. Deploy fewer files.", limits::PROJECT_FILES_PER_DEPLOYMENT)));
    }
    Ok((bundle, files, misplaced))
}

fn diag_error(ds: &[studio::diag::Diag], program_errors: bool) -> ApiError {
    let errors = ds.iter().filter(|d| d.is_error()).count();
    let code = if program_errors { "deploy.compile_errors" } else { "deploy.project_errors" };
    let detail = if program_errors { "The programs did not compile and nothing was deployed. The problem lists every diagnostic." } else { "The project files did not check and nothing was deployed. The problem lists every diagnostic." };
    ApiError::new(422, code, detail).with("count", jx::n(errors as u64)).with("diagnostics", studio::diag::diags_json(ds))
}

fn deploy_error(e: DeployError) -> ApiError {
    match e {
        DeployError::Invalid(m) => ApiError::new(422, "deploy.invalid", sentence(&m)),
        other => ApiError::internal(other),
    }
}

/// Deploy: a CANDIDATE.  Everything is checked first; nothing is stored unless it all checks.
pub fn deploy(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let b = ctx.json_body()?;
    let (bundle, files, misplaced) = bundle_of(&b)?;
    let st = dbh.catalog_state()?;
    let report = studio::check_project(&bundle, &files, &misplaced, Some(&st)).map_err(deploy_error)?;
    if !report.ok() {
        return Err(diag_error(&report.diags, !report.prepared.diags.is_empty()));
    }
    // a declaration that would make stored values invalid is refused now: no candidate is made
    let decls = studio::declare::declarations(&files);
    if !decls.is_empty() {
        studio::declare::check(&dbh.catalog, &decls, &actor(ctx), &ctx.client).map_err(|r| {
            let mut e = ApiError::new(422, "deploy.invalid", r.message).with("file", jx::s(&r.file));
            if let Some(f) = &r.field {
                e = e.with("field", jx::s(f));
            }
            if r.count > 0 {
                e = e.with("count", jx::n(r.count));
            }
            e
        })?;
    }
    let frozen = report.checked.frozen_text();
    let warnings: Vec<Json> = report.diags.iter().map(|w| jx::s(&w.text())).collect();
    let warning_diags = studio::diag::diags_json(&report.diags);
    let forms: Vec<String> = report.checked.frozen.iter().filter_map(|f| f.str("name").map(str::to_string)).collect();
    let paths: Vec<String> = files.iter().map(studio::check::project_path).collect();
    match registry(ctx, &dbh).store_candidate(&dbh.db, report.prepared, files, frozen, &actor(ctx), &ctx.client, st.version) {
        Ok(d) => {
            ctx.api.log("info", "deployed", vec![("database", jx::s(&dbh.name)), ("version", jx::n(d.loaded.version)), ("state", jx::s("candidate"))]);
            let live = programs::deploy::stored_version(dbh.db.store().as_ref()).map_err(ApiError::internal)?;
            let v = d.loaded.version;
            let promote_path = format!("/api/v1/dbs/{}/deployments/{}/promote", dbh.name, v);
            Ok(Response::new(201)
                .header("Location", &format!("/api/v1/dbs/{}/deployments/{}", dbh.name, v))
                .json(
                    jx::obj(vec![
                        ("version", jx::n(v)),
                        ("state", jx::s("candidate")),
                        ("live", live_json(live)),
                        ("digest", jx::s(&d.loaded.digest)),
                        ("programs", Json::Arr(d.loaded.infos.values().map(|i| i.to_json()).collect())),
                        ("files", jx::arr_s(paths.iter().map(String::as_str))),
                        ("forms", jx::arr_s(forms.iter().map(String::as_str))),
                        ("warnings", Json::Arr(warnings)),
                        ("diagnostics", warning_diags),
                        (
                            "promote",
                            jx::obj(vec![
                                ("method", jx::s("POST")),
                                ("path", jx::s(&promote_path)),
                                ("note", jx::s("This version is a candidate: nothing changed for anyone else. An admin in admin mode makes it live (or a developer, where developers_promote is on); ?version=N tries it as a developer first.")),
                                ("note_code", jx::s("note.deploy_candidate")),
                                ("note_params", jx::obj(vec![("version", jx::n(v))])),
                            ]),
                        ),
                    ])
                    .to_text(),
                ))
        }
        Err(DeployError::Compile(ds)) => Err(ApiError::new(422, "deploy.compile_errors", "The programs did not compile and nothing was deployed. The problem lists every diagnostic.").with("count", jx::n(ds.len() as u64)).with("diagnostics", diagnostics_json(&ds))),
        Err(DeployError::Invalid(m)) => Err(ApiError::new(422, "deploy.invalid", sentence(&m))),
        Err(DeployError::Store(m)) => Err(ApiError::internal(m)),
    }
}

fn version_from_path(ctx: &Ctx) -> ApiResult<u64> {
    ctx.param("version").parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::new(404, "deployment.not_found", "There is no such kept version. A version is a whole number the deployments list shows."))
}

pub fn list_deployments(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let (meta, versions) = registry(ctx, &dbh).versions(&dbh.db).map_err(ApiError::internal)?;
    let req = paging::page_req(ctx)?;
    let all: Vec<Json> = versions.iter().map(|v| version_json(v, meta.live)).collect();
    let (items, next) = paging::slice(&req, all)?;
    Ok(paging::respond_with(ctx, items, next, vec![("live", live_json(meta.live)), ("latest", jx::n(meta.latest)), ("keep", jx::n(ctx.api.sys.deployments_keep()))]))
}

pub fn get_deployment(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let v = version_from_path(ctx)?;
    let with_source = bool_param(ctx, "source")?;
    let st = dbh.catalog_state()?;
    let (meta, versions) = registry(ctx, &dbh).versions(&dbh.db).map_err(ApiError::internal)?;
    let Some(info) = versions.iter().find(|i| i.version == v) else {
        return Err(ApiError::new(404, "deployment.not_found", "There is no such kept version. A version is a whole number the deployments list shows.").with("version", jx::n(v)));
    };
    let l = dbh.programs.load_version(&dbh.db, v, st.version).map_err(|_| ApiError::new(404, "deployment.not_found", "There is no such kept version. A version is a whole number the deployments list shows.").with("version", jx::n(v)))?;
    let sources = if with_source {
        let snap = dbh.db.store().snapshot()?;
        programs::deploy::read_version(&snap.as_ref(), &meta, v).map_err(ApiError::internal)?.map(|d| d.sources).unwrap_or_default()
    } else {
        Default::default()
    };
    let mut progs = Vec::new();
    for i in l.infos.values() {
        let mut j = i.to_json();
        if let (Json::Obj(m), true) = (&mut j, with_source) {
            m.push(("source".into(), jx::s(sources.get(&i.name).map_or("", |s| s.as_str()))));
        }
        progs.push(j);
    }
    let files: Vec<Json> = l
        .files
        .iter()
        .map(|f| {
            let mut m = vec![
                ("kind", jx::s(&f.kind)),
                ("name", jx::s(&f.name)),
                ("path", jx::s(&studio::check::project_path(f))),
                ("digest", jx::s(&studio::digest_of(&f.text))),
            ];
            if with_source {
                m.push(("text", jx::s(&f.text)));
            }
            jx::obj(m)
        })
        .collect();
    let forms = match l.frozen.as_deref().and_then(|t| json::parse(t).ok()) {
        Some(Json::Arr(a)) => a,
        _ => Vec::new(),
    };
    // (DF-55 E1) what the catalog does to this version's programs now: always present, `[]` when nothing; the held ones are not in `programs`
    let who = ctx.principal()?.clone();
    let problems = problems_json(ctx.door(), &l, &st, &who);
    Ok(Response::new(200).json(jx::obj(vec![("deployment", version_json(info, meta.live)), ("programs", Json::Arr(progs)), ("files", Json::Arr(files)), ("forms", Json::Arr(forms)), ("catalog_problems", problems)]).to_text()))
}

/// Promote: version `v` becomes the live one, atomically.  Refused when its forms no longer fit
/// the catalog as it stands (a field they use was removed or retyped since the deploy).
pub fn promote_deployment(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let v = version_from_path(ctx)?;
    // the version's file declarations (files/NAME.file.json) are applied to the catalog now; one that would make stored values
    // invalid is refused before anything changes
    let reg = registry(ctx, &dbh);
    let cat_version = dbh.catalog_state()?.version;
    // DF-55 (I3): the declarations are a catalog change; the live programs before it are kept, so that a promotion the verify then
    // refuses can say what the change did to them (a promotion that succeeds is answered with the new version's own list)
    let mut declared_before: Option<Arc<Loaded>> = None;
    if let Ok(l) = reg.load_version(&dbh.db, v, cat_version) {
        let decls = studio::declare::declarations(&l.files);
        if !decls.is_empty() {
            declared_before = dbh.catalog_state().ok().and_then(|st| dbh.programs.current_at(&dbh.db, &st).ok());
            // names table E5: a promoter who is not in admin mode may not do by promotion what needs admin mode on the direct route
            // (sealing a field, a retype with apply, a read audit turned off): the SAME predicate over each op the promotion would
            // apply, refused before anything is applied, listing each op
            // ONE worked-out list: the gate below judges the very operations the apply loop makes
            // (`catalog.admin_op`: with admin mode, nothing is held back; without it, the list of what needs it is judged below)
            let admin_mode = decide(&ctx.subject()?, Privilege::CatalogAdminOp, &Object::db(&dbh.name).admin_only(Some(true)), &NoFacts).is_ok();
            let before = dbh.catalog_state()?;
            let who = actor(ctx);
            let mut gate = |ops: &[Json]| -> Result<(), Json> {
                if admin_mode {
                    return Ok(());
                }
                let offenders = crate::queries::admin_only_list(ops, &*before);
                if offenders.is_empty() {
                    Ok(())
                } else {
                    Err(Json::Arr(offenders))
                }
            };
            reg.with_candidate(&dbh.db, &l, cat_version, || studio::declare::apply_checked(&dbh.catalog, &decls, &who, &ctx.client, &mut gate)).map_err(|c| match c {
                studio::declare::Checked::Gate(offenders) => ApiError::denied("admin_mode", "This promotion needs admin mode: it would make changes only an administrator in admin mode may make. An administrator enters admin mode first.").with("version", jx::n(v)).with("ops", offenders),
                studio::declare::Checked::Refused(r) => {
                    let mut e = ApiError::new(422, "deploy.invalid", r.message).with("version", jx::n(v)).with("file", jx::s(&r.file));
                    if let Some(f) = &r.field {
                        e = e.with("field", jx::s(f));
                    }
                    if r.count > 0 {
                        e = e.with("count", jx::n(r.count));
                    }
                    e
                }
            })?;
        }
    }
    let st = dbh.catalog_state()?;
    let verify = |l: &Loaded| -> Result<(), String> {
        let (deps, forms, mut broken) = studio::check::version_deps(&l.files, l.frozen.as_deref(), &st);
        broken.extend(studio::check::broken_by(&deps, &forms, &st));
        if broken.is_empty() {
            Ok(())
        } else {
            Err(Json::Arr(broken.iter().map(|b| b.to_json()).collect()).to_text())
        }
    };
    match registry(ctx, &dbh).promote(&dbh.db, v, &actor(ctx), &ctx.client, st.version, &verify) {
        Ok(p) => {
            ctx.api.log("info", "promoted", vec![("database", jx::s(&dbh.name)), ("from", jx::n(p.from)), ("to", jx::n(p.to))]);
            dbh.hub.notify();
            Ok(Response::new(200).json(
                jx::obj(vec![
                    ("from", live_json(p.from)),
                    ("to", jx::n(p.to)),
                    ("state", jx::s("live")),
                    ("digest", jx::s(&p.new.digest)),
                    ("changes", studio::diff::diff(&p.old, &p.new)),
                    // (DF-55 E13) what the catalog does to the version now live: a rollback to a version that was live before is promoted
                    // as the catalog leaves it, and says so here
                    ("catalog_problems", problems_json(ctx.door(), &p.new, &st, ctx.principal()?)),
                ])
                .to_text(),
            ))
        }
        Err(programs::deploy::PromoteError::NotFound(_)) => Err(ApiError::new(404, "deployment.not_found", "There is no such kept version. A version is a whole number the deployments list shows.").with("version", jx::n(v))),
        Err(programs::deploy::PromoteError::AlreadyLive(n)) => Err(ApiError::new(409, "deployment.already_live", "That version is live already.").with("version", jx::n(n))),
        Err(programs::deploy::PromoteError::Refused(m)) => {
            let breaks = json::parse(&m).unwrap_or(Json::Str(m.clone()));
            let mut e = ApiError::new(422, "deployment.stale", "That version no longer fits the catalog. Deploy it again from the current files.").with("version", jx::n(v)).with("breaks", breaks);
            if declared_before.is_some() {
                let who = ctx.principal()?.clone();
                if let Ok(after) = dbh.catalog_state() {
                    e = e.with("affected_programs", report_affected(ctx, &dbh, &who, declared_before.as_ref(), &after)?);
                }
            }
            Err(e)
        }
        Err(programs::deploy::PromoteError::Store(m)) => Err(ApiError::internal(m)),
    }
}

// ---------------------------------------------------------------------------- checks

/// `POST /dbs/{db}/check`: every check in one route, by `kind`: `project` (a bundle or one file, as a deploy would
/// check it), `basic` (one program's text, for an editor), `catalog` (the data of a file against its catalog) and
/// `report` (a report as a deploy would check it).  The other members are the bodies of the four old routes.
pub fn check(ctx: &mut Ctx) -> ApiResult<Response> {
    let b = ctx.json_body()?;
    let kind = match b.get("kind") {
        Some(Json::Str(k)) => k.as_str(),
        _ => return Err(ApiError::bad("A check needs a kind. Send kind as project, basic, catalog or report.").with("field", jx::s("kind"))),
    };
    match kind {
        "project" => check_project(ctx, &b),
        "basic" => basic_check(ctx, &b),
        "catalog" => crate::queries::catalog_check(ctx),
        "report" => crate::reports::check_report(ctx),
        other => Err(ApiError::bad(format!("The kind {} is not a check. Send kind as project, basic, catalog or report.", other)).with("field", jx::s("kind"))),
    }
}

/// Check a project as a deploy would, storing nothing (`kind: project`).
fn check_project(ctx: &mut Ctx, b: &Json) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let st = dbh.catalog_state()?;
    // `resolve: true` (the form designer's preview): the forms of the bundle as an app would describe them (`resolved`), with the diagnostics
    let mut resolved: Option<Vec<Json>> = None;
    let want_resolved = b.boolean("resolve") == Some(true);
    let diags = if let Some(Json::Str(path)) = b.get("file") {
        let text = str_member(b, "text")?;
        match path.strip_suffix(".bas") {
            Some(stem) => studio::check_one("program", stem.rsplit('/').next().unwrap_or(stem), text, Some(&st)),
            None => match programs::deploy::classify_project_path(path) {
                // a dashboard's queries and their columns are the live deployment's saved queries
                Ok(("dashboard", name)) => {
                    let live = dbh.programs.current(&dbh.db, st.version).map(|l| l.files.clone()).unwrap_or_default();
                    studio::check_one_against("dashboard", &name, text, Some(&st), &live)
                }
                Ok((kind, name)) => studio::check_one(kind, &name, text, Some(&st)),
                Err((code, msg)) => vec![studio::diag::Diag::file(path, code, msg)],
            },
        }
    } else {
        let (bundle, files, misplaced) = bundle_of(b)?;
        let r = studio::check_project(&bundle, &files, &misplaced, Some(&st)).map_err(deploy_error)?;
        if want_resolved {
            // each form as an app would describe it to this caller (what the form designer's preview draws)
            let p = ctx.principal()?;
            resolved = Some(r.checked.frozen.iter().filter_map(|f| crate::apps::describe_frozen(&dbh, p, &st, f)).collect());
        }
        r.diags
    };
    let errors = diags.iter().filter(|d| d.is_error()).count();
    let mut m = vec![
        ("kind", jx::s("project")),
        ("ok", Json::Bool(errors == 0)),
        ("errors", jx::n(errors as u64)),
        ("warnings", jx::n((diags.len() - errors) as u64)),
        ("diagnostics", studio::diag::diags_json(&diags)),
    ];
    if let Some(forms) = resolved {
        m.push(("forms", Json::Arr(forms)));
    }
    Ok(Response::new(200).json(jx::obj(m).to_text()))
}

/// The largest program text `kind: basic` takes.
pub const BASIC_CHECK_MAX: usize = limits::BASIC_CHECK_BYTES;

/// The diagnostics of one program's text, for an editor (`kind: basic`).
fn basic_check(ctx: &mut Ctx, b: &Json) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let source = str_member(b, "source")?;
    if source.len() > BASIC_CHECK_MAX {
        return Err(ApiError::new(413, "basic.too_large", "The source is too large to check. Check a smaller program.").with("bytes", jx::n(source.len() as u64)).with("limit", jx::n(BASIC_CHECK_MAX as u64)));
    }
    if !ctx.api.rate.allow(&format!("bcheck:{}", p.user()), ctx.api.cfg.basic_check_per_min, Api::now()) {
        return Err(ApiError::new(429, "rate.limited", "There were too many program checks. Wait a moment and try again.").header("Retry-After", "10"));
    }
    let seq = b.get("seq").cloned().unwrap_or(Json::Null);
    let name = match opt_name(b)? {
        Some(n) => n,
        None => "program.bas".to_string(),
    };
    let key = crypto::hash(format!("{}\0{}", name, source).as_bytes());
    let cached = dbh.basic_cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
    let (text, hit) = match cached {
        Some(t) => (t, true),
        None => {
            let ds = basic_check::check_source(&name, source, &basic_check::Options::default());
            let t = basic_check::diagnostics_json(&ds);
            let mut c = dbh.basic_cache.lock().unwrap_or_else(|e| e.into_inner());
            if c.len() >= 512 {
                c.clear();
            }
            c.insert(key, t.clone());
            (t, false)
        }
    };
    let diags = json::parse(&text).unwrap_or(Json::Arr(vec![]));
    Ok(Response::new(200).json(jx::obj(vec![("kind", jx::s("basic")), ("seq", seq), ("cached", Json::Bool(hit)), ("diagnostics", diags)]).to_text()))
}

fn opt_name(b: &Json) -> ApiResult<Option<String>> {
    match b.get("name") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(n)) if n.len() <= 128 && !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$' | '%' | '-' | '/')) => Ok(Some(n.to_string())),
        Some(_) => Err(ApiError::bad("The name is a file name of letters, digits and . _ $ % - /, up to 128 characters. Send one.").with("field", jx::s("name"))),
    }
}

/// The JSON Schema of a project file kind (no sign-in: they are public documents).
pub fn get_schema(ctx: &mut Ctx) -> ApiResult<Response> {
    let name = ctx.param("schema");
    let Some(kind) = studio::formats::kind_of_schema_file(name) else {
        let known = studio::formats::KINDS.iter().map(|k| studio::formats::schema_file_name(k)).collect::<Vec<_>>().join(", ");
        return Err(ApiError::new(404, "schema.not_found", format!("There is no such schema. The schemas are {}.", known)).with("schema", jx::s(name)));
    };
    let doc = studio::formats::schema(kind).ok_or_else(|| ApiError::internal("no schema"))?;
    Ok(Response::new(200).bytes("application/schema+json", doc.to_text().into_bytes()))
}

pub fn basic_reference(_ctx: &mut Ctx) -> ApiResult<Response> {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let t = TEXT.get_or_init(|| studio::basic_reference().to_text());
    Ok(Response::new(200).json(t.clone()))
}

// ---------------------------------------------------------------------------- programs

/// The trust of a program as the list shows it, or null: the trust and whether it names the deployed source.
fn trust_json(a: &approve::Approval, deployed_digest: Option<&str>) -> Json {
    let mut j = a.to_json();
    if let Json::Obj(m) = &mut j {
        m.push(("current".into(), Json::Bool(deployed_digest == Some(a.digest.as_str()))));
    }
    j
}

/// A trust as the trust list shows it: `trust_json`, and whether the program compiled in this deployment (`compiles`) and, when it
/// did not, its first problem's code (`problem`, null when the program is not in the deployment at all).  A trust whose program
/// can no longer compile stays in the list: it needs `wmv basic convert NAME`.
fn trust_in(a: &approve::Approval, l: &programs::deploy::Loaded) -> Json {
    let mut j = trust_json(a, l.infos.get(&a.name).map(|i| i.digest.as_str()));
    if let Json::Obj(m) = &mut j {
        m.push(("compiles".into(), Json::Bool(l.infos.contains_key(&a.name))));
        m.push(("problem".into(), approve::compile_problem(l, &a.name).map_or(Json::Null, |c| jx::s(&c))));
    }
    j
}

/// The sources of the version `v` (name -> text).
pub(crate) fn sources_of(dbh: &DbHandle, v: u64) -> ApiResult<std::collections::BTreeMap<String, String>> {
    let snap = dbh.db.store().snapshot()?;
    let meta = programs::deploy::read_meta(&snap.as_ref()).map_err(ApiError::internal)?;
    Ok(programs::deploy::read_version(&snap.as_ref(), &meta, v).map_err(ApiError::internal)?.map(|d| d.sources).unwrap_or_default())
}

/// The signature of a program in words: `subroutine add(in a as number, out total as number)`.
fn signature_of(i: &programs::deploy::ProgInfo) -> String {
    let params: Vec<String> = i
        .params
        .iter()
        .map(|p| match &p.ty {
            Some(t) => format!("{} {} as {}", p.dir, p.name, t),
            None => format!("{} {}", p.dir, p.name),
        })
        .collect();
    format!("{} {}({})", i.kind, i.name, params.join(", "))
}

pub fn list_programs(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let (l, st) = loaded_for(ctx, &dbh)?;
    let who = ctx.principal()?.clone();
    let with_source = bool_param(ctx, "source")?;
    let sources = if with_source { sources_of(&dbh, l.version)? } else { Default::default() };
    let trusts = approve::list(dbh.db.store().as_ref()).map_err(ApiError::internal)?;
    let mut out = Vec::new();
    for i in l.infos.values() {
        let mut j = i.to_json();
        if let Json::Obj(m) = &mut j {
            let a = trusts.iter().find(|a| a.name == i.name);
            m.push(("trusted".into(), Json::Bool(a.is_some_and(|a| a.digest == i.digest))));
            m.push(("trust".into(), a.map_or(Json::Null, |a| trust_json(a, Some(&i.digest)))));
            m.push(("signature".into(), jx::s(&signature_of(i))));
            if with_source {
                m.push(("source".into(), jx::s(sources.get(&i.name).map_or("", |s| s.as_str()))));
            }
        }
        out.push(j);
    }
    // (DF-55 E14) a held program is listed, as held and with its code - never as callable: it has no signature, no digest to trust, no source here
    let mut held: Vec<&programs::deploy::ProgramProblem> = l.problems.iter().filter(|p| p.held).collect();
    held.sort_by(|a, b| a.name.cmp(&b.name));
    for p in held {
        let mut j = problem_json(ctx.door(), p, &st, &who);
        if let Json::Obj(m) = &mut j {
            m.retain(|(k, _)| k != "message");
            m.push(("callable".into(), Json::Bool(false)));
            // a developer must be able to pull the source of a held program to correct it (`wmv project pull` reads this list)
            if with_source {
                m.push(("source".into(), jx::s(sources.get(&p.name).map_or("", |s| s.as_str()))));
            }
        }
        out.push(j);
    }
    let req = paging::page_req(ctx)?;
    let (items, next) = paging::slice(&req, out)?;
    let said: Vec<Json> = l.problems.iter().map(|p| jx::s(&if may_see_message(ctx.door(), &who, &st, &p.message) { format!("{}: {} {}", p.name, p.code, p.message) } else { format!("{}: {}", p.name, p.code) })).collect();
    Ok(paging::respond_with(ctx, items, next, vec![("version", jx::n(l.version)), ("problems", Json::Arr(said))]))
}

/// `GET /dbs/{db}/programs/{name}?version=`: one program with its source.  `Accept: text/plain` answers the bare source.
pub fn get_program(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let name = ctx.param("name").to_ascii_lowercase();
    let (l, _) = loaded_for(ctx, &dbh)?;
    // a held program is still a program of the deployment: its source is the developer's to read and correct (DF-55)
    if let Some(h) = l.held(&name) {
        let source = sources_of(&dbh, l.version)?.get(&h.name).cloned().unwrap_or_default();
        if ctx.req.header("accept").and_then(|a| a.split(',').next()).is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("text/plain")) {
            return Ok(Response::new(200).bytes("text/plain; charset=utf-8", source.into_bytes()));
        }
        return Ok(Response::new(200).json(jx::obj(vec![("name", jx::s(&h.name)), ("held", Json::Bool(true)), ("callable", Json::Bool(false)), ("code", jx::s(&h.code)), ("line", jx::n(h.line as u64)), ("source", jx::s(&source)), ("version", jx::n(l.version))]).to_text()));
    }
    let Some(i) = l.infos.get(&name) else {
        return Err(ApiError::new(404, "program.not_found", "There is no such program in that deployment.").with("name", jx::s(&name)));
    };
    let source = sources_of(&dbh, l.version)?.get(&i.name).cloned().unwrap_or_default();
    let wants_text = ctx.req.header("accept").and_then(|a| a.split(',').next()).is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("text/plain"));
    if wants_text {
        return Ok(Response::new(200).bytes("text/plain; charset=utf-8", source.into_bytes()));
    }
    let trusts = approve::list(dbh.db.store().as_ref()).map_err(ApiError::internal)?;
    let trusted = trusts.iter().any(|a| a.name == i.name && a.digest == i.digest);
    Ok(Response::new(200).json(
        jx::obj(vec![
            ("name", jx::s(&i.name)),
            ("kind", jx::s(i.kind)),
            ("signature", jx::s(&signature_of(i))),
            ("digest", jx::s(&i.digest)),
            ("trusted", Json::Bool(trusted)),
            ("runs_as", i.runs_as.as_deref().map_or(Json::Null, jx::s)),
            ("source", jx::s(&source)),
            ("version", jx::n(l.version)),
        ])
        .to_text(),
    ))
}

// ---------------------------------------------------------------------------- trust

/// `GET /dbs/{db}/trust`: every trust given, with whether it names the deployed source.
pub fn list_trust(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let (l, _) = current(&dbh)?;
    let list = approve::list(dbh.db.store().as_ref()).map_err(ApiError::internal)?;
    let out: Vec<Json> = list.iter().map(|a| trust_in(a, &l)).collect();
    paging::respond_list(ctx, out)
}

/// `PUT /dbs/{db}/programs/{name}/trust` with `{digest, definer?, os?: [paths]}`: trust the deployed program.
pub fn put_trust(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let name = ctx.param("name").to_ascii_lowercase();
    let b = ctx.json_body()?;
    for (old, new) in [("hash", "digest"), ("paths", "os")] {
        if b.get(old).is_some() {
            return Err(ApiError::bad(format!("The member {} is called {} now. Send it under that name.", old, new)).with("field", jx::s(old)));
        }
    }
    let digest = str_member(&b, "digest")?.to_string();
    let definer = match b.get("definer") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The member definer is true or false. Send one of them.").with("field", jx::s("definer"))),
    };
    let mut paths = Vec::new();
    match b.get("os") {
        None | Some(Json::Null) => {}
        Some(Json::Arr(list)) => {
            for p in list {
                match p {
                    Json::Str(s) => paths.push((s.clone(), false)),
                    Json::Obj(_) => {
                        let path = p.str("path").ok_or_else(|| ApiError::bad("An entry of os needs a path. Send {\"path\": \"/srv/x\"} or the path as text.").with("field", jx::s("os")))?;
                        paths.push((path.to_string(), p.boolean("change").unwrap_or(false)));
                    }
                    _ => return Err(ApiError::bad("The member os is a list of paths. Send each path as text.").with("field", jx::s("os"))),
                }
            }
        }
        Some(_) => return Err(ApiError::bad("The member os is a list of paths. Send the paths the program may reach.").with("field", jx::s("os"))),
    }
    let (l, _) = current(&dbh)?;
    let req = approve::Request { name: name.clone(), digest, definer, os: !paths.is_empty(), paths };
    let a = approve::approve(&dbh.db, &l, &req, &ctx.api.dir, &actor(ctx), &ctx.client).map_err(|m| ApiError::new(422, "trust.invalid", sentence(&m)))?;
    Ok(Response::new(200).json(trust_in(&a, &l).to_text()))
}

/// `DELETE /dbs/{db}/programs/{name}/trust`: withdraw the trust.
pub fn delete_trust(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let name = ctx.param("name").to_ascii_lowercase();
    if approve::withdraw(&dbh.db, &name, &actor(ctx), &ctx.client).map_err(ApiError::internal)? {
        Ok(Response::new(204))
    } else {
        Err(ApiError::new(404, "trust.not_found", "That program is not trusted.").with("name", jx::s(&name)))
    }
}

// ---------------------------------------------------------------------------- calling

/// `409 sys.program.broken`: the program is held (DF-55 E3, I7).  `code` stays the problem's own code; the held program's name is `name`
/// and the BASIC diagnostic that holds it is `diagnostic`.  Never the diagnostic's message: it quotes source text and the catalog's names.
pub(crate) fn program_broken(name: &str, diagnostic: &str) -> ApiError {
    ApiError::new(409, "sys.program.broken", "The program is held and does not run: a catalog change broke it. The deployment's catalog_problems say why; correct the program or the catalog and it is released.")
        .with("name", jx::s(name))
        .with("diagnostic", jx::s(diagnostic))
}

/// A BASIC run-time error as the API shows it.  A refusal by the caller's rights or by the operating-system trust is
/// the one 403 (`reason: grant`); the BASIC code stays in `basic_code`.
fn run_problem(e: &basic_vm::RunError) -> ApiError {
    let stack: Vec<Json> = e.stack.iter().map(|s| jx::obj(vec![("program", jx::s(&s.program)), ("line", jx::n(s.line as u64))])).collect();
    let mut p = if e.code == "sys.program.broken" {
        // a caller of a held program (E3): the same answer as the held program called directly - the held program's name and its
        // diagnostic (the VM carries both in `data` as `NAME CODE`), beside the caller's own program, line and stack
        let (name, diagnostic) = e.data.split_once(' ').unwrap_or(("", ""));
        program_broken(name, diagnostic)
    } else if e.code.starts_with("sys.permission") || e.code.starts_with("sys.os.") {
        ApiError::denied("grant", sentence(&e.message)).with("basic_code", jx::s(&e.code))
    } else {
        let status = if e.code.starts_with("sys.lock") || e.code.starts_with("sys.locks") {
            423
        } else if e.code == "sys.cancelled" {
            408
        } else {
            422
        };
        ApiError::dynamic(status, e.code.clone(), sentence(&e.message))
    };
    p = p.with("program", jx::s(&e.program)).with("line", jx::n(e.line as u64)).with("stack", Json::Arr(stack));
    if !e.data.is_empty() && e.code != "sys.program.broken" {
        p = p.with("data", jx::s(&e.data));
    }
    p
}

fn limits_for(api: &Api, b: &Json) -> ApiResult<basic_vm::Limits> {
    let mut l = basic_vm::Limits { time: Some(Duration::from_millis(api.cfg.run_time_ms)), output: api.cfg.run_output_bytes, ..Default::default() };
    if let Some(o) = b.object("limits") {
        for (k, v) in o {
            let Json::Num(n) = v else { return Err(ApiError::bad("A limit must be a number. Send a number of the unit the limit's name says.").with("field", jx::s(k))) };
            match k.as_str() {
                "time_seconds" => {
                    let ms = jobs::seconds_to_ms(n).filter(|ms| *ms > 0).ok_or_else(|| ApiError::bad("The limit time_seconds is a positive number of seconds, such as 5 or 1.5.").with("field", jx::s(k)))?;
                    l.time = Some(Duration::from_millis(ms.min(api.cfg.run_time_ms)));
                }
                "time_ms" => return Err(ApiError::bad("The limit time_ms is called time_seconds now. Send the time in seconds.").with("field", jx::s(k))),
                other => {
                    let n: u64 = n.parse().map_err(|_| ApiError::bad("A limit must be a whole number. Send one.").with("field", jx::s(k)))?;
                    match other {
                        "output_bytes" => l.output = (n as usize).min(api.cfg.run_output_bytes),
                        "memory_bytes" => l.memory = (n as usize).min(l.memory),
                        "call_depth" => l.call_depth = (n as usize).min(l.call_depth),
                        _ => return Err(ApiError::bad("That limit is not known. The limits are time_seconds, output_bytes, memory_bytes and call_depth, and a request may only lower the server's.").with("field", jx::s(k))),
                    }
                }
            }
        }
    }
    Ok(l)
}

/// Runs a form's handler: an API subroutine `(record AS JSON, result AS JSON OUT)` of the version
/// `loaded`, as the caller (the caller's grants, the run right needed; definer rights as trusted).
/// The record is built by the server.  A handler never reaches the operating system (`allow_os`
/// is false: an `os` call is a fault).
///
/// Refusal against fault (events-design 2): the ONE way a handler tells the person "no" is
/// the `refuse` member of its result (a text, or {code, params, text}) - the answer is `422
/// handler.refused` with that text.  Every other end of a run (ABORT, STOP, THROW, any run-time
/// error, a limit, an `os` call, a result of the wrong type, a handler that is
/// not what the form says) is a FAULT: `500 handler.fault` with a generic text and a log id, and
/// the detail (program, line, code, message, stack) goes to the server log under that id.  No VM
/// message text reaches the person.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_form_handler(ctx: &Ctx, dbh: &DbHandle, p: &Principal, loaded: &Arc<Loaded>, st: &catalog::State, name: &str, heavy: bool, record: &Json, within: Option<&mut txn::Session>) -> ApiResult<Json> {
    // (`program.run`, as the form handler's door: the same refusal callProgram gives, in the handler's own words)
    decide(&Subject::of_principal(Door::FormHandler, p), Privilege::ProgramRun, &Object::db(&dbh.name).program(name), &NoFacts)
        .map_err(|d| ApiError::from(d.says("You do not have the run right on the form's handler. Ask an administrator for it.")).with("program", jx::s(name)))?;
    let fault = |what: &str, detail: Vec<(&str, Json)>| handler_fault(ctx, dbh, name, what, detail);
    let Some(info) = loaded.infos.get(name).filter(|i| i.api && i.params.len() == 2).cloned() else {
        return Err(fault("the handler is not an API subroutine of this version", vec![]));
    };
    let arg = apitypes::to_record_arg(&info.params[0], record).map_err(|e| fault("the input of the handler could not be built", vec![("param", jx::s(&e.param)), ("why", jx::s(&e.message))]))?;
    // A handler runs in the request with the light memory limit and takes no slot; one marked heavy takes a slot (taken here unless the
    // request already holds one) and gets the full memory of a run (names rows 93, 95).
    let mut limits = limits_for(ctx.api, &Json::Obj(Vec::new()))?;
    let _slot = if heavy {
        Some(ctx.api.heavy_slot(&crate::system::principal_key(ctx.ident()?), crate::heavy::Class::Person)?)
    } else {
        limits.memory = limits::LIGHT_RUN_BYTES;
        None
    };
    let env = env_of(ctx.api);
    let req = RunRequest {
        db: &dbh.db,
        loaded: loaded.clone(),
        program: name.to_string(),
        args: vec![Some(arg), None],
        principal: p,
        client: &ctx.client,
        limits,
        utc_offset: offset(st),
        env: &env,
        denied_files: denied_files(dbh)?,
        // (a form handler never reaches the operating system: its door says so, and `program.os` is decided for it)
        door: Door::FormHandler,
        cancel: None,
        why: "form handler",
        user_locale: ctx.ident()?.user.locale.clone(),
        log: log_hook(ctx.api, &dbh.name),
    };
    let res = match within {
        // inside the form write's transaction: what the handler writes is rolled back with it
        Some(s) => {
            let mine = std::mem::replace(s, dbh.db.session());
            let (r, back) = runner::run_within(req, mine);
            *s = back;
            r
        }
        None => runner::run(req),
    };
    match res {
        Ok(r) => {
            let out = apitypes::from_out(&info.params[1], r.params.get(1).and_then(|x| x.as_deref())).map_err(|e| fault("the result of the handler has the wrong type", vec![("param", jx::s(&e.param)), ("why", jx::s(&e.message))]))?;
            // the deliberate refusal: the result's `refuse` member, the only text of a handler the person sees
            match out.get("refuse") {
                None | Some(Json::Null) => Ok(out),
                Some(Json::Str(t)) => Err(refusal(t, None, None)),
                Some(o @ Json::Obj(_)) => Err(refusal(o.str("text").unwrap_or(""), o.str("code"), o.get("params"))),
                Some(_) => Err(fault("refuse is a text or an object {code, params, text}", vec![])),
            }
        }
        Err(RunFailure::Vm(e)) => {
            let stack: Vec<Json> = e.stack.iter().map(|s| jx::obj(vec![("program", jx::s(&s.program)), ("line", jx::n(s.line as u64))])).collect();
            let mut detail = vec![("code", jx::s(&e.code)), ("program", jx::s(&e.program)), ("line", jx::n(e.line as u64)), ("why", jx::s(&e.message)), ("stack", Json::Arr(stack))];
            // the developer's surface (the person only gets the generic fault): which limit it was, and what to do about it
            if e.code == "sys.limit.memory" && !heavy {
                detail.push(("limit", jx::s("run.light_memory")));
                detail.push(("limit_bytes", jx::n(limits::LIGHT_RUN_BYTES as u64)));
                detail.push(("hint", jx::s("the handler passed the light memory limit of a run inside an ordinary request (32 MiB): mark the handler heavy")));
            }
            Err(fault("run-time error", detail))
        }
        Err(RunFailure::Start(m)) => Err(fault("the handler could not start", vec![("why", jx::s(&m))])),
    }
}

/// The save handler, run BEFORE the write inside the write's transaction `s`: it gets `record`
/// (the stored record with the validated writable fields, as the server built it) and may return
/// an object `{field key: value}` of values for the form's writable fields, or nothing (null or
/// an empty text).  The values are NOT trusted here: the caller puts them through the same checks
/// as the person's own input.  A refusal (the `refuse` member) is `422 handler.refused`, anything else a
/// fault (`500 handler.fault`); either way the caller rolls the transaction back.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_save_handler(ctx: &Ctx, dbh: &DbHandle, p: &Principal, loaded: &Arc<Loaded>, st: &catalog::State, name: &str, heavy: bool, record: &Json, s: &mut txn::Session) -> ApiResult<Vec<(String, Json)>> {
    match run_form_handler(ctx, dbh, p, loaded, st, name, heavy, record, Some(s))? {
        Json::Obj(items) => Ok(items),
        Json::Null => Ok(Vec::new()),
        Json::Str(t) if t.trim().is_empty() => Ok(Vec::new()),
        other => Err(handler_fault(ctx, dbh, name, "the result of a save handler is an object of field values", vec![("got", jx::s(&other.to_text().chars().take(80).collect::<String>()))])),
    }
}

/// `422 handler.refused` with the handler's own text (and the i18n code and params it gave).
fn refusal(text: &str, code: Option<&str>, params: Option<&Json>) -> ApiError {
    let said: String = text.chars().take(500).collect();
    let mut e = ApiError::new(422, "handler.refused", if said.trim().is_empty() { "The change was refused.".to_string() } else { said });
    if let Some(c) = code {
        e = e.with("refuse_code", jx::s(c));
    }
    if let Some(p) = params {
        e = e.with("refuse_params", p.clone());
    }
    e
}

/// A fault of a form handler: the person gets a generic problem with a log id; the detail goes to
/// the server log under the same id.  Nothing the program or the VM said is in the answer.
fn handler_fault(ctx: &Ctx, dbh: &DbHandle, handler: &str, what: &str, detail: Vec<(&str, Json)>) -> ApiError {
    // the fault is logged under the REQUEST's id: the problem's `instance` and the answer's X-Request-Id are the same id
    let id = ctx.req_id.clone();
    let mut fields = vec![("request_id", jx::s(&id)), ("database", jx::s(&dbh.name)), ("handler", jx::s(handler)), ("what", jx::s(what))];
    fields.extend(detail);
    ctx.api.log("error", "form handler fault", fields);
    ApiError::new(500, "handler.fault", format!("The form's handler failed and nothing was saved. Quote the request id {} to an administrator.", id))
}

/// `POST /dbs/{db}/call/{name}`: an API subroutine, called with JSON (the `run` scope for a token).
pub fn call(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let name = ctx.param("name").to_ascii_lowercase();
    ctx.require_scope("run")?;
    // The run right is checked first, so a caller without it learns nothing about which programs exist.
    decide(&ctx.subject()?, Privilege::ProgramRun, &Object::db(&dbh.name).program(&name), &NoFacts).map_err(|d| ApiError::from(d).with("program", jx::s(&name)))?;
    let (loaded, st) = loaded_for(ctx, &dbh)?;
    let not_found = || ApiError::new(404, "call.not_found", "There is no such API subroutine in the live deployment.").with("name", jx::s(&name));
    // DF-55 (I7): a held program is in the deployment but does not run: 409, never 404, 200 or 500 - checked before the kind
    if let Some(h) = loaded.held(&name) {
        return Err(program_broken(&h.name, &h.code));
    }
    let info = loaded.infos.get(&name).filter(|i| i.api).ok_or_else(not_found)?.clone();
    let b = ctx.json_body_or_empty()?;
    let given: &[(String, Json)] = match b.get("args") {
        None | Some(Json::Null) => &[],
        Some(Json::Obj(m)) => m,
        Some(_) => return Err(ApiError::bad("The args member must be an object of parameter values. Send {\"name\": value}.").with("field", jx::s("args"))),
    };
    for (k, _) in given {
        if !info.params.iter().any(|q| q.name.eq_ignore_ascii_case(k)) {
            return Err(ApiError::new(422, "call.unknown_argument", "The subroutine has no such parameter. Send only the parameters it declares.").with("name", jx::s(&info.name)).with("param", jx::s(k)));
        }
    }
    let mut args: Vec<Option<ArgVal>> = Vec::new();
    for q in &info.params {
        let v = given.iter().find(|(k, _)| k.eq_ignore_ascii_case(&q.name)).map(|(_, v)| v);
        args.push(match (q.dir, v) {
            ("out", Some(_)) => return Err(ApiError::new(422, "call.invalid_argument", "An argument does not fit its parameter. OUT parameters are returned, not sent.").with("param", jx::s(&q.name))),
            ("out", None) | ("inout", None) => None,
            (_, None) => return Err(ApiError::new(422, "call.missing_argument", "The subroutine needs a parameter that was not given. Send it in args.").with("name", jx::s(&info.name)).with("param", jx::s(&q.name))),
            (_, Some(v)) => Some(apitypes::to_arg(q, v).map_err(|e| ApiError::new(422, "call.invalid_argument", format!("The argument {}. Send the declared type.", sentence(&e.message).trim_end_matches('.'))).with("param", jx::s(&e.param)))?),
        });
    }
    let limits = limits_for(ctx.api, &b)?;
    let env = env_of(ctx.api);
    // a program run is heavy work: one slot, taken before it starts (the wait is never part of the run's time); the run gets the full memory
    let _slot = ctx.api.heavy_slot(&crate::system::principal_key(ctx.ident()?), crate::heavy::Class::Person)?;
    let res = runner::run(RunRequest {
        db: &dbh.db,
        loaded: loaded.clone(),
        program: name.clone(),
        args,
        principal: &p,
        client: &ctx.client,
        limits,
        utc_offset: offset(&st),
        env: &env,
        denied_files: denied_files(&dbh)?,
        door: ctx.door(),
        cancel: None,
        why: "call",
        user_locale: ctx.ident()?.user.locale.clone(),
        log: log_hook(ctx.api, &dbh.name),
    });
    // The programs that could do more than their caller may (definer rights, `os`) are always on the audit trail.  (Not a permission: a
    // plain question of `auth`, true meaning "audit it".)
    if auth::authz::runs_beyond_caller(ctx.principal()?, info.runs_as.is_some()) {
        let e = programs_audit(&dbh, &p, ctx, &format!("call {}", info.name), res.is_ok());
        if let Err(m) = e {
            return Err(ApiError::internal(format!("audit: {}", m)));
        }
    }
    match res {
        Ok(r) => {
            let mut out = Vec::new();
            for (i, q) in info.params.iter().enumerate() {
                if q.dir == "in" {
                    continue;
                }
                let v = apitypes::from_out(q, r.params.get(i).and_then(|x| x.as_deref())).map_err(|_| ApiError::new(500, "call.invalid_output", "The subroutine returned a value that does not fit its declared type.").with("param", jx::s(&q.name)))?;
                out.push((q.name.clone(), v));
            }
            Ok(Response::new(200).json(jx::obj(vec![("out", Json::Obj(out)), ("output", jx::s(&r.output))]).to_text()))
        }
        Err(RunFailure::Vm(e)) => Err(run_problem(&e)),
        Err(RunFailure::Start(m)) => Err(ApiError::new(422, "call.cannot_run", sentence(&m)).with("name", jx::s(&name))),
    }
}

fn programs_audit(dbh: &DbHandle, p: &Principal, ctx: &Ctx, what: &str, ok: bool) -> Result<(), String> {
    let e = journal::audit::Entry {
        time_ms: journal::audit::now_ms(),
        session: 0,
        actor: p.actor(),
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: store::ks::AUDIT_PROJECT,
        record_id: what.as_bytes().to_vec(),
        fields: Vec::new(),
        action: journal::audit::Action::Write,
        outcome: if ok { journal::audit::Outcome::Success } else { journal::audit::Outcome::Failed },
        before: None,
        after: None,
    };
    dbh.audit_append(&[e])
}

// ---------------------------------------------------------------------------- the OpenAPI document of one database

fn schema_of(ty: &str) -> Json {
    match ty {
        "number" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("decimal"))]),
        "integer" => jx::obj(vec![("type", jx::s("integer"))]),
        "boolean" => jx::obj(vec![("type", jx::s("boolean"))]),
        "date" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("date"))]),
        "time" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("time"))]),
        "datetime" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("date-time"))]),
        "json" => jx::obj(vec![("description", jx::s("any JSON value"))]),
        "list" => jx::obj(vec![("type", jx::s("array")), ("description", jx::s("fields, each an array of values, each an array of subvalue strings"))]),
        _ => jx::obj(vec![("type", jx::s("string"))]),
    }
}

pub fn db_openapi(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let (l, _) = loaded_for(ctx, &dbh)?;
    let mut doc = crate::openapi_document();
    let mut calls: Vec<(String, Json)> = Vec::new();
    for i in l.infos.values().filter(|i| i.api) {
        let upper = i.name.to_ascii_uppercase();
        let mut req_props = Vec::new();
        let mut required = Vec::new();
        let mut out_props = Vec::new();
        for q in &i.params {
            let s = schema_of(q.ty.as_deref().unwrap_or("text"));
            if q.dir != "out" {
                req_props.push((q.name.clone(), s.clone()));
                if q.dir == "in" {
                    required.push(q.name.as_str());
                }
            }
            if q.dir != "in" {
                let mut nullable = s;
                if let Json::Obj(m) = &mut nullable {
                    if let Some(pos) = m.iter().position(|(k, _)| k == "type") {
                        let t = std::mem::replace(&mut m[pos].1, Json::Null);
                        m[pos].1 = Json::Arr(vec![t, jx::s("null")]);
                    }
                }
                out_props.push((q.name.clone(), nullable));
            }
        }
        let body = jx::obj(vec![
            ("type", jx::s("object")),
            ("properties", jx::obj(vec![("args", Json::Obj(vec![("type".into(), jx::s("object")), ("properties".into(), Json::Obj(req_props)), ("required".into(), jx::arr_s(required.iter().copied()))])), ("limits", jx::obj(vec![("type", jx::s("object")), ("description", jx::s("time_seconds, output_bytes, memory_bytes, call_depth: a request may only lower the server's limits"))]))])),
        ]);
        let ok = jx::obj(vec![("type", jx::s("object")), ("properties", jx::obj(vec![("out", Json::Obj(vec![("type".into(), jx::s("object")), ("properties".into(), Json::Obj(out_props))])), ("output", jx::obj(vec![("type", jx::s("string"))]))])), ("required", jx::arr_s(["out", "output"]))]);
        let problem = jx::obj(vec![("description", jx::s("A problem document; a run-time error has its BASIC code, program, line and stack.")), ("content", jx::obj(vec![("application/problem+json", jx::obj(vec![("schema", jx::obj(vec![("$ref", jx::s("#/components/schemas/Problem"))]))]))]))]);
        let op = jx::obj(vec![
            ("operationId", jx::s(&format!("call.{}", i.name))),
            ("summary", jx::s(&format!("Call the API subroutine {} (deployment version {}).", upper, l.version))),
            ("tags", jx::arr_s(["call"])),
            ("x-webmv-access", jx::s("the run right on the subroutine")),
            ("x-webmv-runs-as", i.runs_as.as_deref().map_or(Json::Null, jx::s)),
            ("requestBody", jx::obj(vec![("required", jx::b(false)), ("content", jx::obj(vec![("application/json", jx::obj(vec![("schema", body)]))]))])),
            (
                "responses",
                jx::obj(vec![
                    ("200", jx::obj(vec![("description", jx::s("The OUT and INOUT parameters, and what the program printed.")), ("content", jx::obj(vec![("application/json", jx::obj(vec![("schema", ok)]))]))])),
                    ("403", problem.clone()),
                    ("422", problem.clone()),
                    ("default", problem),
                ]),
            ),
            ("security", Json::Arr(vec![jx::obj(vec![("bearerAuth", Json::Arr(vec![]))]), jx::obj(vec![("cookieAuth", Json::Arr(vec![]))])])),
        ]);
        calls.push((format!("/dbs/{}/call/{}", dbh.name, upper), jx::obj(vec![("post", op)])));
    }
    if let Json::Obj(top) = &mut doc {
        if let Some((_, Json::Obj(paths))) = top.iter_mut().find(|(k, _)| k == "paths") {
            paths.extend(calls);
        }
        top.push(("x-webmv-deployment".into(), jx::obj(vec![("database", jx::s(&dbh.name)), ("version", jx::n(l.version))])));
    }
    Ok(Response::new(200).json(doc.to_text()))
}

// ---------------------------------------------------------------------------- jobs

/// The principal a job runs as, as that user stands now.
fn owner_principal(api: &Api, dbh: &DbHandle, owner: &str) -> Option<Principal> {
    let u = api.sys.user(owner).ok().flatten()?;
    // A job never runs in admin mode: it has the developer / user rights of its owner.
    let p = api.sys.principal(&u, &dbh.name, None, false)?;
    // (`job.run_as`: no token, never admin mode - the principal above is made so, and the decision says it)
    decide(&Subject::of_principal(Door::Job, &p), Privilege::JobRunAs, &Object::db(&dbh.name), &NoFacts).ok()?;
    Some(p)
}

/// The names of the programs of the live deployment (none when nothing is deployed): what a role or a grant may name besides files.
pub(crate) fn program_names(dbh: &DbHandle) -> Vec<String> {
    current(dbh).map(|(l, _)| l.infos.keys().cloned().collect()).unwrap_or_default()
}

/// X13: the job's owner does not hold the run right of the job's program (or has no standing in the database any more): the job fails at
/// its next run (`jobs::execute` records it), and is marked in the jobs list and the health.
pub(crate) fn owner_lacks_run_right(api: &Api, dbh: &DbHandle, job: &Job) -> bool {
    match owner_principal(api, dbh, &job.owner) {
        None => true,
        Some(p) => decide(&Subject::of_principal(Door::Job, &p), Privilege::ProgramRun, &Object::db(&dbh.name).program(&job.program), &NoFacts).is_err(),
    }
}

/// What `Prefer: respond-async` on runJob asks BEFORE the 202 (C35): the caller's run right (403) and the owner's (409 `job.cannot_run`, one
/// recorded `error` run).  A refusal found only later is the recorded run alone.
pub(crate) fn check_job_runnable(ctx: &mut Ctx) -> ApiResult<()> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let Some(job) = jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)? else { return Ok(()) };
    decide(&ctx.subject()?, Privilege::ProgramRun, &Object::db(&dbh.name).program(&job.program), &NoFacts).map_err(|d| ApiError::from(d).with("program", jx::s(&job.program)))?;
    door_refusal(ctx, &dbh, &job)?;
    if owner_lacks_run_right(ctx.api, &dbh, &job) && owner_principal(ctx.api, &dbh, &job.owner).is_some() {
        let st = dbh.catalog_state()?;
        let next = next_of(&st, &job.schedule, journal::audit::now_ms());
        let by = format!("manual by {}", ctx.principal()?.user());
        let _ = jobs::record_refused(&dbh.db, &job, &by, "job", &format!("job (owner {})", job.owner), next, jobs::REFUSED_CODE, "The job's owner may not run the program.");
        return Err(ApiError::new(409, "job.cannot_run", format!("The job's owner {} may not run the program {}: the run right was taken away, and the refused run is recorded. An administrator gives it back, or the job is given to someone who holds it.", job.owner, job.program)).with("job", jx::s(&id)));
    }
    Ok(())
}

/// One health entry (`job.run_right_missing`) for each job, in every database, whose owner lacks the run right of its program.
pub(crate) fn run_right_health(api: &Api) -> Vec<Json> {
    let mut out = Vec::new();
    for name in api.dbs.names() {
        let Ok(Some(dbh)) = api.dbs.get(&name) else { continue };
        for j in jobs::list(dbh.db.store().as_ref()).unwrap_or_default() {
            if owner_lacks_run_right(api, &dbh, &j) {
                let mut it = crate::capacity::item(
                    "job.run_right_missing",
                    None,
                    "warning",
                    &format!("the job {} in {} runs the program {} as {}, who does not hold its run right: the job fails at its next run", j.id, name, j.program, j.owner),
                    "Give the owner the run right on the program, or make the job again as someone who holds it.",
                );
                if let Json::Obj(m) = &mut it {
                    m.push(("db".into(), jx::s(&name)));
                    m.push(("job".into(), jx::s(&j.id)));
                }
                out.push(it);
            }
        }
    }
    out
}

/// Why a job made through a token or an OAuth door may not run now (authz-b2 B2-18, R15, F5, F11).
pub(crate) enum DoorGone {
    /// The token (or authorization, or client) is revoked, expired, reuse-detected or removed: for good.
    Dead(&'static str),
    /// A reversible cause stands (the person's `api` flag, the database's `api_enabled`, a disabled client).
    /// (the cause: `person_api`, `db_api` or `oauth_client`; then the sentence).
    Off(&'static str, &'static str),
}

/// What the door a job was made through says now: None when it may run (or the job was made in a session, or before authz-b2).
pub(crate) fn door_gone(api: &Api, dbh: &DbHandle, job: &Job) -> Option<DoorGone> {
    let made = job.made_by.as_ref()?;
    let now = journal::audit::now_ms();
    match made {
        jobs::MadeBy::Token { id } => match api.sys.token(id) {
            Ok(Some(t)) if !t.revoked && (t.expires == 0 || t.expires > now) => {}
            Ok(_) => return Some(DoorGone::Dead("the token is revoked, expired or removed")),
            Err(_) => return None,
        },
        jobs::MadeBy::Oauth { client, grant } => {
            match api.sys.oauth_authorization(grant) {
                Ok(Some(a)) if a.revoked_at == 0 && (a.expires_at == 0 || a.expires_at > now) => {}
                Ok(_) => return Some(DoorGone::Dead("the app's authorization is revoked, expired or removed")),
                Err(_) => return None,
            }
            match api.sys.oauth_client(client) {
                Ok(Some(c)) if c.disabled => return Some(DoorGone::Off("oauth_client", "the app's client is disabled")),
                Ok(Some(_)) => {}
                Ok(None) => return Some(DoorGone::Dead("the app's client was removed")),
                Err(_) => return None,
            }
        }
    }
    match api.sys.user(&job.owner) {
        Ok(Some(u)) if !u.api => return Some(DoorGone::Off("person_api", "the owner's api flag is off")),
        Ok(Some(_)) => {}
        _ => return Some(DoorGone::Dead("the owner is gone")),
    }
    if !api.sys.api_enabled(&dbh.name) {
        return Some(DoorGone::Off("db_api", "api_enabled is off for the database"));
    }
    None
}

/// `run_job_now` (and its async pre-check) of a job whose door is gone: 409 `job.cannot_run`, `reason` `job.token_gone` (a cause that cannot
/// return) or `job.door_off` (a reversible one), the refused run recorded `error` (C15).
fn door_refusal(ctx: &Ctx, dbh: &Arc<DbHandle>, job: &Job) -> ApiResult<()> {
    let Some(g) = door_gone(ctx.api, dbh, job) else { return Ok(()) };
    let (reason, why) = match g {
        DoorGone::Dead(w) => ("job.token_gone", w),
        DoorGone::Off(_, w) => ("job.door_off", w),
    };
    let st = dbh.catalog_state()?;
    let next = next_of(&st, &job.schedule, journal::audit::now_ms());
    let by = format!("manual by {}", ctx.principal()?.user());
    let _ = jobs::record_refused(&dbh.db, job, &by, "job", &format!("job (owner {})", job.owner), next, reason, why);
    Err(ApiError::new(409, "job.cannot_run", format!("The job was not run: {}. Make the job again, or switch the door back on.", why)).with("job", jx::s(&job.id)).with("reason", jx::s(reason)))
}

/// The door the request came through, for the job it writes (F5): a personal token, or an OAuth authorization; None for a session.
fn made_by_of(ctx: &Ctx) -> ApiResult<Option<jobs::MadeBy>> {
    Ok(match &ctx.ident()?.token {
        None => None,
        Some(t) => Some(match &t.oauth {
            Some(o) => jobs::MadeBy::Oauth { client: o.client.clone(), grant: o.authorization.clone() },
            None => jobs::MadeBy::Token { id: t.id.clone() },
        }),
    })
}

/// A scheduled run's check of the door (R15, F11): dead -> the job is SUSPENDED with one recorded `error` run; reversible -> a skipped run,
/// recorded once per change of cause.  True when the run must not go on.
fn door_blocks_scheduled(api: &Api, dbh: &Arc<DbHandle>, job: &Job, now: u64, st: &catalog::State) -> bool {
    let Some(gone) = door_gone(api, dbh, job) else { return false };
    match gone {
        DoorGone::Dead(why) => {
            // one commit, one audit entry naming job.token_gone (C8): the run and the suspension together
            let _ = jobs::record_suspension(&dbh.db, job, "job", &format!("job (owner {})", job.owner), why);
        }
        DoorGone::Off(cause, _) => {
            let next = next_of(st, &job.schedule, now);
            // C23: every skipped run is a run; the audit has one entry per change of cause
            let same = jobs::runs(dbh.db.store().as_ref(), &job.id, 1).ok().and_then(|r| r.into_iter().next()).is_some_and(|r| {
                r.status == "skipped" && r.error.as_deref().and_then(|e| text::json::parse(e).ok()).and_then(|e| e.get("params").and_then(|p| p.str("cause").map(|c| c == cause))).unwrap_or(false)
            });
            let _ = jobs::record_door_skip(&dbh.db, job, cause, now, next, "job", !same);
        }
    }
    true
}

fn next_of(st: &catalog::State, s: &Schedule, now: u64) -> Option<u64> {
    s.next_after(now, &|t| st.tz.offset_at(t))
}

/// Runs the job once now, as its owner, and records the run.
pub fn run_job_now(api: &Api, dbh: &Arc<DbHandle>, job: &Job, trigger: &str) -> Result<JobRun, String> {
    let st = dbh.catalog_state().map_err(|e| e.detail)?;
    // authz-b2 R15, F11: a job outlives no token - a scheduled run asks the door the job was made through
    if trigger.starts_with("schedule") && door_blocks_scheduled(api, dbh, job, journal::audit::now_ms(), &st) {
        return Err(format!("the job {} was not run: the token or app it was made through is gone or switched off", job.id));
    }
    let Some(p) = owner_principal(api, dbh, &job.owner) else {
        // X12: a run refused before `execute` because the owner has no standing is recorded too (it recorded nothing before)
        let why = format!("the job's owner {} has no standing in {} any more", job.owner, dbh.name);
        let next = next_of(&st, &job.schedule, journal::audit::now_ms());
        let _ = jobs::record_refused(&dbh.db, job, trigger, "job", &format!("job (owner {})", job.owner), next, jobs::REFUSED_CODE, &why);
        return Err(why);
    };
    let cancel = dbh.running.begin(&job.id);
    // a job is heavy work of the jobs class: it waits for a slot as long as it takes, and holds one slot fewer than there are while a person waits
    let _slot = match api.heavy_slot(&job.owner, crate::heavy::Class::Job) {
        Ok(s) => s,
        Err(e) => {
            dbh.running.end(&job.id);
            return Err(e.detail);
        }
    };
    let env = env_of(api);
    let denied = dbh.files().map_err(|e| e.detail)?.into_iter().filter(|f| !f.encrypted.is_empty()).map(|f| f.name).collect();
    let next = next_of(&st, &job.schedule, journal::audit::now_ms());
    // L6, clarification 16: `session.locale` in a job is the run-as person's own locale (the VM falls back to formats.locale when it has no table)
    let user_locale = api.sys.user(&job.owner).ok().flatten().and_then(|u| u.locale.clone());
    let r = jobs::execute(
        job,
        jobs::Exec { db: &dbh.db, registry: &dbh.programs, catalog_version: st.version, principal: &p, env: &env, denied_files: denied, utc_offset: offset(&st), client: "job", cancel: Some(cancel), trigger, user_locale, log: log_hook(api, &dbh.name) },
        next,
    );
    dbh.running.end(&job.id);
    r
}

/// Starts every job that is due (each on its own thread); called about once a second.
pub fn tick_jobs(api: &Arc<Api>) {
    tick_jobs_at(api, journal::audit::now_ms());
}

/// One pass of the scheduler as of `now` (ms since the epoch): the decisions are `jobs::tick`'s (overlap and
/// missed runs are recorded as `skipped` runs; a job to start runs on its own thread).  The server calls this with
/// the real clock; a test calls it with a chosen one.  A trigger starting `schedule` is what makes retries apply.
pub fn tick_jobs_at(api: &Arc<Api>, now: u64) {
    for name in api.dbs.names() {
        let Ok(Some(dbh)) = api.dbs.get(&name) else { continue };
        let Ok(st) = dbh.catalog_state() else { continue };
        // A restored database starts with its jobs paused: what comes due is skipped, never run later.
        if api.sys.jobs_paused(&name) {
            if let Err(m) = jobs::tick_paused(&dbh.db, now, &|t| st.tz.offset_at(t), "job") {
                api.log("warn", "scheduler pass failed", vec![("database", jx::s(&dbh.name)), ("why", jx::s(&m))]);
            }
            continue;
        }
        let mut start = |job: &Job, missed: bool| {
            let (api, dbh, job) = (api.clone(), dbh.clone(), job.clone());
            let trigger = if missed { "schedule (missed)" } else { "schedule" };
            std::thread::spawn(move || match run_job_now(&api, &dbh, &job, trigger) {
                Ok(r) => api.log("info", "job ran", vec![("database", jx::s(&dbh.name)), ("job", jx::s(&job.id)), ("status", jx::s(r.status)), ("attempt", jx::n(r.attempt as u64))]),
                Err(m) => {
                    api.log("warn", "job could not run", vec![("database", jx::s(&dbh.name)), ("job", jx::s(&job.id)), ("why", jx::s(&m))]);
                    // a job suspended because its door is gone (authz-b2 R15) stays as it was saved: it has no next time to move on to
                    let suspended = jobs::get(dbh.db.store().as_ref(), &job.id).ok().flatten().is_some_and(|j| j.suspended);
                    // do not try again at once: move it on
                    if let (false, Ok(st)) = (suspended, dbh.catalog_state()) {
                        let mut j = job.clone();
                        j.next = next_of(&st, &j.schedule, journal::audit::now_ms());
                        let _ = jobs::save(&dbh.db, &j, "scheduler", "job");
                    }
                }
            });
        };
        if let Err(m) = jobs::tick(&dbh.db, &dbh.running, now, &|t| st.tz.offset_at(t), "job", &mut start) {
            api.log("warn", "scheduler pass failed", vec![("database", jx::s(&dbh.name)), ("why", jx::s(&m))]);
        }
    }
}

fn job_invalid(detail: impl Into<String>) -> ApiError {
    ApiError::new(422, "job.invalid", detail)
}

fn job_not_found(id: &str) -> ApiError {
    ApiError::new(404, "job.not_found", "There is no such job.").with("job", jx::s(id))
}

/// A whole number member (absent or null: none); anything else is a 422.
fn opt_u64(b: &Json, key: &str) -> ApiResult<Option<u64>> {
    match b.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Num(n)) => n.parse::<u64>().map(Some).map_err(|_| job_invalid(format!("The member {} is a whole number. Send one.", key)).with("field", jx::s(key))),
        Some(_) => Err(job_invalid(format!("The member {} is a whole number. Send one.", key)).with("field", jx::s(key))),
    }
}

/// A number of seconds (fractions allowed) as milliseconds; absent or null: none.
fn opt_seconds_ms(b: &Json, key: &str) -> ApiResult<Option<u64>> {
    match b.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Num(n)) => jobs::seconds_to_ms(n).filter(|ms| *ms > 0).map(Some).ok_or_else(|| job_invalid(format!("The member {} is a positive number of seconds, such as 30 or 1.5. Send one.", key)).with("field", jx::s(key))),
        Some(_) => Err(job_invalid(format!("The member {} is a positive number of seconds, such as 30 or 1.5. Send one.", key)).with("field", jx::s(key))),
    }
}

/// A job's members that were renamed are refused, naming the new name.
fn refuse_retired(b: &Json) -> ApiResult<()> {
    for (old, new) in [("time_ms", "time_seconds"), ("retry_wait_secs", "retry_wait_seconds"), ("retry_wait_ms", "retry_wait_seconds"), ("next", "next_at"), ("created", "created_at")] {
        if b.get(old).is_some() {
            return Err(job_invalid(format!("The member {} is called {} now. Send it under that name.", old, new)).with("field", jx::s(old)));
        }
    }
    Ok(())
}

/// The failure rules named in a request (`missed`, `retries`, `retry_wait_seconds`), over `base`.
fn policy_of(b: &Json, mut pol: Policy) -> ApiResult<Policy> {
    match b.get("missed") {
        None | Some(Json::Null) => {}
        Some(Json::Str(s)) => {
            pol.missed = match s.trim().to_ascii_lowercase().replace(['-', '_'], " ").as_str() {
                "skip" => Missed::Skip,
                "run once" => Missed::RunOnce,
                _ => return Err(job_invalid("The member missed is \"skip\" or \"run once\". Send one of them.").with("field", jx::s("missed"))),
            }
        }
        Some(_) => return Err(job_invalid("The member missed is \"skip\" or \"run once\". Send one of them.").with("field", jx::s("missed"))),
    }
    if let Some(n) = opt_u64(b, "retries")? {
        pol.retries = n.min(u32::MAX as u64) as u32;
    }
    if let Some(n) = opt_u64(b, "retry_wait_seconds")? {
        pol.retry_wait_secs = n;
    }
    pol.attempt = 0;
    pol.validate().map_err(|m| job_invalid(sentence(&m)))?;
    Ok(pol)
}

/// The next `count` run times of a schedule after `from` (ms).
fn times_of(st: &catalog::State, s: &Schedule, from: u64, count: usize) -> Vec<u64> {
    let off = |t: i64| st.tz.offset_at(t);
    match s {
        Schedule::Spec(sp) => sp.next_times(from, count, &off),
        other => {
            let (mut v, mut t) = (Vec::new(), from);
            while v.len() < count {
                match other.next_after(t, &off) {
                    Some(n) => {
                        v.push(n);
                        t = n;
                    }
                    None => break,
                }
            }
            v
        }
    }
}

/// `[{"at": RFC 3339 UTC, "local": "YYYY-MM-DD HH:MM" on the database's clock}]`.
fn times_json(st: &catalog::State, times: &[u64]) -> Json {
    let off = |t: i64| st.tz.offset_at(t);
    Json::Arr(times.iter().map(|t| jx::obj(vec![("at", at(*t)), ("local", jx::s(&schedule::format_local_minute((*t / 1000) as i64, &off)))])).collect())
}

/// A job as the API shows it: the stored fields, its schedule in words, its failure rules (`policy`, with the
/// retry count `attempt` of the current failure) and the next five times its schedule gives (`next_runs`, in
/// RFC 3339 and on the database's clock).  `next_at` is when it will start: a retry's time while a retry is waiting.
fn job_json(dbh: &DbHandle, st: &catalog::State, j: &Job) -> ApiResult<Json> {
    let pol = jobs::policy(dbh.db.store().as_ref(), &j.id).map_err(ApiError::internal)?;
    let mut v = j.to_json();
    if let Json::Obj(m) = &mut v {
        m.push(("schedule_text".into(), jx::s(&j.schedule.describe())));
        m.push(("policy".into(), pol.to_json()));
        m.push(("timezone".into(), jx::s(&st.tz.name())));
        m.push(("next_runs".into(), times_json(st, &times_of(st, &j.schedule, journal::audit::now_ms(), 5))));
        m.push(("running".into(), Json::Bool(dbh.running.is_running(&j.id))));
    }
    Ok(v)
}

/// Checks a schedule a person defined: a repeating one needs a next time (a `once` in the past never runs), and a
/// manual job has no missed or retried runs to configure.
fn check_schedule(st: &catalog::State, schedule: &Schedule, b: &Json, now: u64) -> ApiResult<()> {
    if matches!(schedule, Schedule::Manual) {
        if b.get("missed").is_some_and(|v| *v != Json::Null) || opt_u64(b, "retries")?.is_some_and(|n| n > 0) {
            return Err(job_invalid("A job run by hand has no missed or retried runs. Give it a schedule, or leave missed and retries out."));
        }
    } else if next_of(st, schedule, now).is_none() {
        return Err(job_invalid("That time has already passed, so the job would never run. Choose a time to come."));
    }
    Ok(())
}

fn args_of(b: &Json) -> ApiResult<Option<Vec<String>>> {
    match b.get("args") {
        None => Ok(None),
        Some(Json::Null) => Ok(Some(Vec::new())),
        Some(Json::Arr(a)) => a.iter().map(|x| if let Json::Str(s) = x { Ok(s.clone()) } else { Err(ApiError::bad("The args are a list of text. Send each argument as a string.").with("field", jx::s("args"))) }).collect::<ApiResult<Vec<_>>>().map(Some),
        Some(_) => Err(ApiError::bad("The args member must be a list of text. Send [\"a\", \"b\"].").with("field", jx::s("args"))),
    }
}

fn check_program(l: &Loaded, program: &str) -> ApiResult<()> {
    match l.infos.get(program) {
        Some(i) if i.kind == "program" || i.kind == "subroutine" => Ok(()),
        Some(_) => Err(job_invalid("That is a function, and a job runs a program or a subroutine. Name one of those.").with("program", jx::s(program))),
        None => Err(job_invalid("There is no such deployed program. Deploy it first, or name another.").with("program", jx::s(program))),
    }
}

pub fn create_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    refuse_retired(&b)?;
    let id = str_member(&b, "id")?.to_ascii_lowercase();
    if !jobs::valid_id(&id) {
        return Err(job_invalid("A job id is letters, digits and . _ $ % - up to 64 characters. Choose another.").with("field", jx::s("id")));
    }
    // defining a job that exists is a conflict (changing one is a PATCH of its route)
    if jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?.is_some() {
        return Err(ApiError::new(409, "job.exists", "A job with that id exists already. Choose another id, or change it with PATCH on its own route.").with("job", jx::s(&id)));
    }
    let program = str_member(&b, "program")?.to_ascii_lowercase();
    let (l, st) = current(&dbh)?;
    check_program(&l, &program)?;
    // Y10 (a): the definer must hold the program's run right, as a direct call does (403 grant)
    decide(&ctx.subject()?, Privilege::ProgramRun, &Object::db(&dbh.name).program(&program), &NoFacts).map_err(|d| ApiError::from(d).with("program", jx::s(&program)))?;
    let schedule = Schedule::from_json(b.get("schedule")).map_err(|m| job_invalid(sentence(&m)).with("field", jx::s("schedule")))?;
    let pol = policy_of(&b, Policy::default())?;
    let now = journal::audit::now_ms();
    check_schedule(&st, &schedule, &b, now)?;
    let job = Job {
        id,
        program,
        args: args_of(&b)?.unwrap_or_default(),
        owner: p.user().to_string(),
        next: next_of(&st, &schedule, now),
        schedule,
        time_ms: opt_seconds_ms(&b, "time_seconds")?,
        output_bytes: opt_u64(&b, "output_bytes")?,
        created: now,
        last_run: None,
        made_by: made_by_of(ctx)?,
        suspended: false,
    };
    jobs::save_with_policy(&dbh.db, &job, Some(&pol), &p.actor(), &ctx.client).map_err(|m| if m.starts_with("the job could not") { ApiError::internal(m) } else { job_invalid(sentence(&m)) })?;
    Ok(Response::new(201).header("Location", &format!("/api/v1/dbs/{}/jobs/{}", dbh.name, job.id)).json(job_json(&dbh, &st, &job)?.to_text()))
}

/// Redefines a job: the members given replace the stored ones (`schedule` and the failure rules together are
/// re-read); the job then runs as the person who updated it, with their grants, and a retry in progress is dropped.
pub fn update_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let id = ctx.param("id").to_ascii_lowercase();
    let old = jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?.ok_or_else(|| job_not_found(&id))?;
    let b = ctx.json_body()?;
    refuse_retired(&b)?;
    let (l, st) = current(&dbh)?;
    let program = match b.get("program") {
        None | Some(Json::Null) => old.program.clone(),
        Some(Json::Str(s)) => s.to_ascii_lowercase(),
        Some(_) => return Err(ApiError::bad("The program member must be text. Send the name of a deployed program.").with("field", jx::s("program"))),
    };
    check_program(&l, &program)?;
    // Y10 (a): updating re-owns the job, so the updater must hold the program's run right
    decide(&ctx.subject()?, Privilege::ProgramRun, &Object::db(&dbh.name).program(&program), &NoFacts).map_err(|d| ApiError::from(d).with("program", jx::s(&program)))?;
    let schedule = match b.get("schedule") {
        None => old.schedule.clone(),
        other => Schedule::from_json(other).map_err(|m| job_invalid(sentence(&m)).with("field", jx::s("schedule")))?,
    };
    let base = jobs::policy(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?;
    let pol = policy_of(&b, base)?;
    let now = journal::audit::now_ms();
    // what a manual job may not carry is judged on the rules as they will stand
    let shown = jx::obj(vec![("missed", if pol.missed == Missed::RunOnce { jx::s("run once") } else { Json::Null }), ("retries", jx::n(pol.retries as u64))]);
    check_schedule(&st, &schedule, &shown, now)?;
    let job = Job {
        id,
        program,
        args: args_of(&b)?.unwrap_or_else(|| old.args.clone()),
        owner: p.user().to_string(),
        next: next_of(&st, &schedule, now),
        schedule,
        time_ms: if b.get("time_seconds").is_some() { opt_seconds_ms(&b, "time_seconds")? } else { old.time_ms },
        output_bytes: if b.get("output_bytes").is_some() { opt_u64(&b, "output_bytes")? } else { old.output_bytes },
        created: old.created,
        last_run: old.last_run,
        // a session update takes the job over (the mark and a suspension clear); one through a door marks it again (C9, F11)
        made_by: made_by_of(ctx)?,
        suspended: false,
    };
    jobs::save_with_policy(&dbh.db, &job, Some(&pol), &p.actor(), &ctx.client).map_err(|m| job_invalid(sentence(&m)))?;
    Ok(Response::new(200).json(job_json(&dbh, &st, &job)?.to_text()))
}

pub fn get_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let job = jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?.ok_or_else(|| job_not_found(&id))?;
    let st = dbh.catalog_state()?;
    Ok(Response::new(200).json(marked(ctx.api, &dbh, &job, job_json(&dbh, &st, &job)?).to_text()))
}

/// The job as shown, with `run_right_missing: true` when its owner lacks the run right of its program (X13).
fn marked(api: &Api, dbh: &DbHandle, job: &Job, mut shown: Json) -> Json {
    if let Json::Obj(m) = &mut shown {
        if owner_lacks_run_right(api, dbh, job) {
            m.push(("run_right_missing".into(), Json::Bool(true)));
        }
    }
    shown
}

/// `GET /dbs/{db}/jobs/{id}/next?count=&from=`: the next run times of the job's schedule (1 to 100, default 5), after
/// `from` (an RFC 3339 instant; default now), as `{"items": [{"at", "local"}]}`.
pub fn job_next(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let job = jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?.ok_or_else(|| job_not_found(&id))?;
    let st = dbh.catalog_state()?;
    let count = match ctx.req.query_param("count") {
        None => 5,
        Some(c) => c.parse::<usize>().ok().filter(|n| (1..=100).contains(n)).ok_or_else(|| ApiError::bad("The count is a whole number from 1 to 100. Send one in that range.").with("field", jx::s("count")))?,
    };
    let from = match ctx.req.query_param("from") {
        None => journal::audit::now_ms(),
        Some(f) => schedule::parse_instant(&f).map_err(|m| ApiError::bad(sentence(&m)).with("field", jx::s("from")))?,
    };
    let times = times_of(&st, &job.schedule, from, count);
    let Json::Arr(items) = times_json(&st, &times) else { unreachable!("an array") };
    Ok(paging::respond_with(ctx, items, None, vec![("job", jx::s(&job.id)), ("schedule_text", jx::s(&job.schedule.describe())), ("timezone", jx::s(&st.tz.name()))]))
}

pub fn list_jobs(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let st = dbh.catalog_state()?;
    let list = jobs::list(dbh.db.store().as_ref()).map_err(ApiError::internal)?;
    let out = list.iter().map(|j| job_json(&dbh, &st, j).map(|s| marked(ctx.api, &dbh, j, s))).collect::<ApiResult<Vec<Json>>>()?;
    paging::respond_list(ctx, out)
}

pub fn cancel_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let stopped = dbh.running.cancel(&id);
    if jobs::remove(&dbh.db, &id, &actor(ctx), &ctx.client).map_err(ApiError::internal)? {
        ctx.api.log("info", "job cancelled", vec![("database", jx::s(&dbh.name)), ("job", jx::s(&id)), ("runs_stopped", jx::n(stopped as u64))]);
        Ok(Response::new(204))
    } else {
        Err(job_not_found(&id))
    }
}

pub fn run_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let job = jobs::get(dbh.db.store().as_ref(), &id).map_err(ApiError::internal)?.ok_or_else(|| job_not_found(&id))?;
    if dbh.running.is_running(&id) {
        return Err(ApiError::new(409, "job.running", "The job is running now. Wait for it to finish.").with("job", jx::s(&id)));
    }
    door_refusal(ctx, &dbh, &job)?;
    // Y10 (c): the CALLER must hold the program's run right before anything runs (403 grant): a developer narrowed out of P cannot run P
    // through another person's job.  An owner who does not hold it is the 409 below (X12), never a 403 that is untrue of the caller.
    decide(&ctx.subject()?, Privilege::ProgramRun, &Object::db(&dbh.name).program(&job.program), &NoFacts).map_err(|d| ApiError::from(d).with("program", jx::s(&job.program)))?;
    let by = format!("manual by {}", ctx.principal()?.user());
    let r = run_job_now(ctx.api, &dbh, &job, &by).map_err(|m| ApiError::new(409, "job.cannot_run", sentence(&m)).with("job", jx::s(&id)))?;
    // the owner does not hold the run right: the run is recorded `error` (by `jobs::execute`), and the caller is told so
    if r.status == "error" && owner_lacks_run_right(ctx.api, &dbh, &job) && r.error.as_deref().and_then(|e| text::json::parse(e).ok()).and_then(|e| e.str("code").map(str::to_string)).as_deref() == Some(jobs::REFUSED_CODE) {
        return Err(ApiError::new(409, "job.cannot_run", format!("The job's owner {} may not run the program {}: the run right was taken away, and the refused run is recorded. An administrator gives it back, or the job is given to someone who holds it.", job.owner, job.program)).with("job", jx::s(&id)));
    }
    Ok(Response::new(200).json(r.to_json(true).to_text()))
}

/// `GET /dbs/{db}/jobs/{id}/runs`: the recorded runs, newest first, as `{"items", "next"}`; `limit` caps how many are shown.
pub fn job_runs(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let id = ctx.param("id").to_ascii_lowercase();
    let cap = match ctx.req.query_param("limit") {
        None => jobs::KEEP_RUNS,
        Some(v) => v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| ApiError::bad("The limit is a whole number of 1 or more. Send one, or leave it out."))?.min(jobs::KEEP_RUNS),
    };
    let list = jobs::runs(dbh.db.store().as_ref(), &id, cap).map_err(ApiError::internal)?;
    paging::respond_list(ctx, list.iter().map(|r| r.to_json(true)).collect())
}
