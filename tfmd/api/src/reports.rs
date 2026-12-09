// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Reports over HTTP (report design, stage 1).  The report writer is the `report` crate; this file maps
//! requests onto it.  Two doors:
//!
//! * the developer role: `GET /dbs/{db}/reports`, `GET /dbs/{db}/reports/{name}`, `POST .../{name}/run`, the check
//!   (`POST /dbs/{db}/check` with kind `report`, which calls `check_report`) and the generated default report
//!   `GET /dbs/{db}/files/{file}/report`;
//! * the user's only door, a published app: the app's menu entry `{"label", "report": NAME, "scope_form": FORM?}`,
//!   `GET /dbs/{db}/apps/{app}/reports/{name}` and `POST .../run`.
//!
//! A run is always under the CALLER's grants, through the same host as any query (`ApiHost`): a file the
//! caller may not read is `403 permission.denied` (reason `grant`), a field they may not read in clear shows `***`, and a
//! read of a sensitive file is audited.  A page of HTML carries its own policy (`REPORT_CSP`): a style, never
//! a script, and it may load nothing and be framed by nobody.

use crate::apps::{self, scope_cond, session_params, AppCtx};
use crate::dbs::DbHandle;
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::queries::{query_error, ApiHost};
use crate::Ctx;
use auth::jx::{self, Get};
use auth::Principal;
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use query::Params;
use report::model::{Data, ParamDecl, Report, SavedQuery};
use std::sync::Arc;
use text::json::{self, Json};

/// What a report page may do: apply its own inline style and show data-URI images; nothing else, and no script.
pub const REPORT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn live(dbh: &DbHandle) -> ApiResult<(Arc<programs::deploy::Loaded>, Arc<catalog::State>)> {
    let st = dbh.catalog_state()?;
    let l = dbh.programs.current(&dbh.db, st.version).map_err(|e| ApiError::internal(format!("programs: {}", e)))?;
    Ok((l, st))
}

fn no_report(name: &str) -> ApiError {
    ApiError::new(404, "report.not_found", "There is no such report in the live deployment. List the reports first.").with("report", jx::s(name))
}

/// The report of a deployment and the saved query it reads.
fn load(l: &programs::deploy::Loaded, name: &str) -> ApiResult<(Report, Option<SavedQuery>, Json)> {
    let f = l.file("report", name).ok_or_else(|| no_report(name))?;
    let raw = json::parse(&f.text).map_err(|e| ApiError::internal(format!("the report {} is damaged: {}", name, e)))?;
    let rep = Report::from_json(&raw).map_err(|m| ApiError::internal(format!("the report {} cannot be read: {}", name, m)))?;
    let saved = match &rep.data {
        Data::Query(q) => {
            let qf = l.file("query", q).ok_or_else(|| ApiError::new(409, "report.unknown_query", "The report reads a saved query that the live deployment does not have. Deploy the query first.").with("query", jx::s(q)))?;
            let qj = json::parse(&qf.text).map_err(|e| ApiError::internal(format!("The saved query {} is damaged: {}", q, e)))?;
            Some(SavedQuery::from_json(&qj))
        }
        Data::Tree(_) => None,
    };
    Ok((rep, saved, raw))
}

fn decl_json(d: &ParamDecl) -> Json {
    jx::obj(vec![
        ("name", jx::s(&d.name)),
        ("type", jx::s(&d.ty)),
        ("label", d.label.as_deref().map_or(Json::Null, jx::s)),
        ("required", Json::Bool(d.required)),
        ("default", d.default.clone().unwrap_or(Json::Null)),
    ])
}

fn params_json(rep: &Report, saved: Option<&SavedQuery>) -> Json {
    Json::Arr(report::params::declared(rep, saved).iter().map(decl_json).collect())
}

fn title_of(raw: &Json) -> Json {
    raw.get("title").cloned().unwrap_or(Json::Null)
}

// ---------------------------------------------------------------------------- the developer door

pub fn list_reports(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let req = paging::page_req(ctx)?;
    let (l, _) = live(&dbh)?;
    let mut out = Vec::new();
    for f in l.files.iter().filter(|f| f.kind == "report") {
        let Ok((rep, saved, raw)) = load(&l, &f.name) else { continue };
        out.push(jx::obj(vec![("name", jx::s(&f.name)), ("title", title_of(&raw)), ("params", params_json(&rep, saved.as_ref()))]));
    }
    let (items, next) = paging::slice(&req, out)?;
    Ok(paging::respond_with(ctx, items, next, vec![("version", jx::n(l.version))]))
}

pub fn get_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let name = ctx.param("name").to_ascii_lowercase();
    let (l, _) = live(&dbh)?;
    let (rep, saved, raw) = load(&l, &name)?;
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s(&name)), ("version", jx::n(l.version)), ("title", title_of(&raw)), ("params", params_json(&rep, saved.as_ref())), ("file", raw)]).to_text()))
}

pub fn run_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let job = dev_job(ctx)?;
    run_job(ctx, &job)
}

/// The report of the path, as the developer who asks: typed parameters, nothing yet run.
fn dev_job(ctx: &mut Ctx) -> ApiResult<Job> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let name = ctx.param("name").to_ascii_lowercase();
    let (l, st) = live(&dbh)?;
    let (rep, saved, _) = load(&l, &name)?;
    let b = ctx.json_body_or_empty()?;
    prepare_with(&dbh, &p, &st, rep, saved.as_ref(), b, Params::new(), &name)
}

pub fn default_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let file = ctx.param("file").to_string();
    let st = dbh.catalog_state()?;
    if !st.files.contains_key(&file) {
        return Err(ApiError::new(404, "file.not_found", "There is no such file in this database. List the files first.").with("file", jx::s(&file)));
    }
    // the query string carries what the run body does: format, width, lines
    let mut items = Vec::new();
    for k in ["format", "width", "lines"] {
        if let Some(v) = ctx.req.query_param(k) {
            items.push((k.to_string(), if k == "format" { Json::Str(v) } else { Json::Num(v) }));
        }
    }
    let host = ApiHost { dbh: &dbh, p: &p, client: ctx.client.clone(), door: ctx.door() };
    let rep = report::default::default_report(&st, &host, &file).map_err(report_error)?;
    let job = prepare_with(&dbh, &p, &st, rep, None, Json::Obj(items), Params::new(), &file.to_ascii_lowercase())?;
    run_job(ctx, &job)
}

/// The report arm of `POST /dbs/{db}/check` (`{"kind": "report", "report": {...} | "<json text>", "queries": {name: {...}}?}`;
/// the dispatcher, `progs::check`, calls this).  The report is checked as a deploy would check it, against the catalog and
/// the saved queries of the live deployment (those the body gives replace them by name).  Stores nothing.
pub fn check_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let b = ctx.json_body()?;
    let raw = match b.get("report") {
        Some(j @ Json::Obj(_)) => j.clone(),
        Some(Json::Str(t)) => json::parse(t).map_err(|e| ApiError::bad(format!("The report text is not valid JSON ({}). Correct it and send it again.", e)))?,
        _ => return Err(ApiError::bad("The report member is missing. Send the report object, or its JSON text.")),
    };
    let (l, st) = live(&dbh)?;
    let mut given: Vec<(String, SavedQuery)> = Vec::new();
    match b.get("queries") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(m)) => {
            for (k, v) in m {
                given.push((k.clone(), SavedQuery::from_json(v)));
            }
        }
        Some(_) => return Err(ApiError::bad("The queries member is not an object. Send the saved queries as an object by name.")),
    }
    let mut names: Vec<String> = l.files.iter().filter(|f| f.kind == "query").map(|f| f.name.clone()).collect();
    for (k, _) in &given {
        if !names.contains(k) {
            names.push(k.clone());
        }
    }
    let lookup = |n: &str| -> Option<SavedQuery> {
        if let Some((_, q)) = given.iter().find(|(k, _)| k == n) {
            return Some(q.clone());
        }
        l.file("query", n).and_then(|f| json::parse(&f.text).ok()).map(|j| SavedQuery::from_json(&j))
    };
    let problems: Vec<report::Problem> = match Report::from_json(&raw) {
        Err(m) => {
            return Ok(Response::new(200).json(jx::obj(vec![("kind", jx::s("report")), ("ok", Json::Bool(false)), ("problems", Json::Arr(vec![jx::obj(vec![("code", jx::s("report.invalid")), ("at", Json::Arr(vec![])), ("where", jx::s("the report")), ("message", jx::s(&m)), ("fix", Json::Null), ("warning", Json::Bool(false))])]))]).to_text()));
        }
        Ok(rep) => {
            // an unknown member anywhere in the definition (a misspelt `currency_dispaly`) is refused, as the deploy check refuses it
            let text = raw.to_text();
            let (_, shape) = studio::formats::validate("report", "report", &text);
            let mut v: Vec<report::Problem> = shape
                .into_iter()
                .filter(|d| d.code == "format.unknown_key")
                .map(|d| report::Problem { code: d.code, at: Vec::new(), message: format!("line {}, column {}: {}", d.line, d.column, d.message), fix: d.fix, warning: false })
                .collect();
            v.extend(report::check(&rep, &report::CheckEnv { st: &st, saved: &lookup, saved_names: &names }));
            v
        }
    };
    let ok = !problems.iter().any(|p| !p.warning);
    let list: Vec<Json> = problems
        .iter()
        .map(|p| {
            jx::obj(vec![
                ("code", jx::s(p.code)),
                ("at", jx::arr_s(p.at.iter().map(String::as_str))),
                ("where", jx::s(&report::model::at_text(&p.at))),
                ("message", jx::s(&p.message)),
                ("fix", p.fix.as_deref().map_or(Json::Null, jx::s)),
                ("warning", Json::Bool(p.warning)),
            ])
        })
        .collect();
    Ok(Response::new(200).json(jx::obj(vec![("kind", jx::s("report")), ("ok", Json::Bool(ok)), ("problems", Json::Arr(list))]).to_text()))
}

// ---------------------------------------------------------------------------- the app door

/// The menu entry of the app that lists this report: `(label, form)`.  A report the app does not list is
/// `404 report.not_found`, whatever the deployment holds.
fn menu_entry(a: &AppCtx, name: &str) -> ApiResult<(String, Option<String>)> {
    // a report listed twice (the deploy check refuses it): the entry with a row scope wins, never the looser one
    let entries: Vec<&Json> = a.app_json.arr("menu").map(|m| m.iter().filter(|e| e.str("report") == Some(name)).collect()).unwrap_or_default();
    entries
        .iter()
        .find(|e| e.str("scope_form").is_some())
        .or(entries.first())
        .map(|e| (e.str("label").unwrap_or("").to_string(), e.str("scope_form").map(str::to_string)))
        .ok_or_else(|| no_report(name))
}

pub fn app_get_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = apps::open_app(ctx, ctx.param("app"))?;
    let name = ctx.param("name").to_ascii_lowercase();
    let (label, form) = menu_entry(&a, &name)?;
    let (rep, saved, raw) = load(&a.loaded, &name)?;
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s(&name)), ("label", jx::s(&label)), ("scope_form", form.as_deref().map_or(Json::Null, jx::s)), ("title", title_of(&raw)), ("params", params_json(&rep, saved.as_ref()))]).to_text()))
}

/// Runs a report the app lists, as the caller.  The rule: the app must be the caller's (audience, apps on, not
/// paused); the report must be a menu entry of it; the caller must be able to read what the report reads (the
/// query's own check - a file they may not read is 403).  When the entry names a `scope_form` of the app, that form
/// must be on the file the report reads, and its row scope (`where`) is added to the report's query with
/// `and`, so the report shows only the records the form would; without a `form` there is no row scope.
pub fn app_run_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let job = app_job(ctx)?;
    run_job(ctx, &job)
}

/// The report of the path as the person who asks through the app's menu: the same rule for a run and for a print.
fn app_job(ctx: &mut Ctx) -> ApiResult<Job> {
    let a = apps::open_app(ctx, ctx.param("app"))?;
    let name = ctx.param("name").to_ascii_lowercase();
    let (_, form) = menu_entry(&a, &name)?;
    let (mut rep, saved, _) = load(&a.loaded, &name)?;
    let b = ctx.json_body_or_empty()?;
    let extra = session_params(&a);
    if let Some(fname) = form {
        let (ff, _) = apps::open_form(&a, &fname)?;
        let mut tree = match &rep.data {
            Data::Tree(t) => t.clone(),
            Data::Query(_) => saved.as_ref().ok_or_else(|| ApiError::internal("a report without its saved query"))?.to_tree().map_err(query_error)?,
        };
        if tree.str("file") != Some(ff.file.as_str()) {
            return Err(ApiError::new(422, "report.form_file", format!("The report reads file {} but the form is on file {}, so the form's row scope cannot apply. Name a form of the report's file.", tree.str("file").unwrap_or("?"), ff.file)).with("form", jx::s(&fname)));
        }
        if let Some(cond) = scope_cond(&ff)? {
            let cur = tree.get("where").cloned().unwrap_or(Json::Null);
            let both = if cur == Json::Null { cond } else { jx::obj(vec![("and", Json::Arr(vec![cur, cond]))]) };
            if let Json::Obj(m) = &mut tree {
                m.retain(|(k, _)| k != "where");
                m.push(("where".into(), both));
            }
        }
        // the typed parameters come from the declarations as deployed; the data is then the scoped tree
        let decls = report::params::declared(&rep, saved.as_ref());
        let params = typed_params(&b, &decls)?;
        let mut all = params;
        for (k, v) in extra.iter() {
            all.insert(k.clone(), v.clone());
        }
        rep.data = Data::Tree(tree);
        return Ok(Job { dbh: a.dbh.clone(), p: a.p.clone(), st: a.st.clone(), rep, params: all, b, name });
    }
    prepare_with(&a.dbh, &a.p, &a.st, rep, saved.as_ref(), b, extra, &name)
}

// ---------------------------------------------------------------------------- the run

fn typed_params(b: &Json, decls: &[ParamDecl]) -> ApiResult<Params> {
    let mut given: Vec<(String, String)> = Vec::new();
    match b.get("params") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(m)) => {
            for (k, v) in m {
                match v {
                    Json::Str(s) | Json::Num(s) => given.push((k.clone(), s.clone())),
                    Json::Bool(x) => given.push((k.clone(), x.to_string())),
                    Json::Null => {}
                    _ => return Err(ApiError::bad(format!("The parameter {} is not a text, a number or a boolean. Send one of those.", k)).with("param", jx::s(k))),
                }
            }
        }
        Some(_) => return Err(ApiError::bad("The params member is not an object. Send the parameters as an object by name.")),
    }
    report::params::typed(decls, &given).map_err(|m| ApiError::new(422, "report.invalid", sentence(&m)))
}

/// A plain sentence from a message of a lower layer: a capital first letter and a full stop.
fn sentence(m: &str) -> String {
    let m = m.trim();
    let mut c = m.chars();
    let mut out = match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    };
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_of_a_lower_layer_becomes_a_sentence() {
        assert_eq!(sentence("the report has no data"), "The report has no data.");
        assert_eq!(sentence("Already done."), "Already done.");
    }

    #[test]
    fn a_permission_refusal_of_the_query_layer_is_the_one_403() {
        let e = report_error(report::ReportError { code: "report.query", message: "query.permission: you may not read file X".into() });
        assert_eq!((e.status, e.code.as_ref(), e.reason()), (403, "permission.denied", Some("grant")));
        let e = report_error(report::ReportError { code: "report.formula", message: "bad formula".into() });
        assert_eq!((e.status, e.code.as_ref()), (422, "report.invalid"));
    }
}

/// A report error as the API shows it: a permission refusal of the query layer stays a 403 (reason `grant`); a store or
/// audit failure is a 500; everything else is `report.invalid` (the report crate's own code in `cause`).
fn report_error(e: report::ReportError) -> ApiError {
    let m = e.message.clone();
    if let Some(rest) = m.strip_prefix("query.permission") {
        return ApiError::denied("grant", sentence(rest.trim_start_matches(':')));
    }
    if m.starts_with("query.store") || m.starts_with("query.audit") {
        let code = if m.starts_with("query.store") { "query.store" } else { "query.audit" };
        return ApiError::new(500, code, sentence(&m));
    }
    ApiError::new(422, "report.invalid", sentence(&m)).with("cause", jx::s(e.code))
}

/// Types the parameters by the declarations (the report's and its saved query's), adds `extra` (the session's `me`
/// and `today`, which a person's own value never replaces), and runs.
/// A report ready to run: who runs it, the report with its data settled (a saved query resolved, a row scope added),
/// the typed parameters, the request body and the report's name.  Run and print share it, so the grants, the row
/// scope, the masking and the audit are one rule.
struct Job {
    dbh: Arc<DbHandle>,
    p: Principal,
    st: Arc<catalog::State>,
    rep: Report,
    params: Params,
    b: Json,
    name: String,
}

#[allow(clippy::too_many_arguments)]
fn prepare_with(dbh: &Arc<DbHandle>, p: &Principal, st: &Arc<catalog::State>, rep: Report, saved: Option<&SavedQuery>, b: Json, extra: Params, name: &str) -> ApiResult<Job> {
    let decls = report::params::declared(&rep, saved);
    let mut params = typed_params(&b, &decls)?;
    for (k, v) in extra {
        params.insert(k, v);
    }
    // a saved query is resolved here, so the run needs no second lookup
    let mut rep = rep;
    if let (Data::Query(_), Some(s)) = (&rep.data.clone(), saved) {
        rep.data = Data::Tree(s.to_tree().map_err(query_error)?);
    }
    Ok(Job { dbh: dbh.clone(), p: p.clone(), st: st.clone(), rep, params, b, name: name.to_string() })
}

/// Works the report out against one snapshot, under the caller's grants.
/// The locale a run asks for beyond the definition's own (names table R1, R3, L5, clarification 1): the run body's `locale`, validated
/// before anything is looked up (at most 35 characters of letters, digits and `-`, and a tag WebMV has a table for); else, for a
/// signed-in person's own cookie session (the studio, an app), the person's locale when it has a table; None otherwise - a token, a
/// program or a schedule writes in the system's `formats.locale`, never in a person's preference.
fn asked_locale(ctx: &Ctx, job: &Job) -> ApiResult<Option<String>> {
    match job.b.get("locale") {
        None | Some(Json::Null) => {}
        Some(Json::Str(t)) => {
            let shown: String = t.chars().take(40).collect();
            if t.is_empty() || t.chars().count() > 35 || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(ApiError::new(422, "report.invalid", "The locale is a BCP 47 tag of letters, digits and hyphens, at most 35 characters, such as en-US or de-CH. Send one of that form.").with("locale", jx::s(&shown)));
            }
            if locales::resolve(t).is_err() {
                return Err(ApiError::new(422, "locale.unknown", format!("WebMV has no table for the locale {}. The nearest are {}.", shown, locales::nearest(t).join(", "))).with("locale", jx::s(&shown)));
            }
            return Ok(Some(t.clone()));
        }
        Some(_) => return Err(ApiError::bad("The locale must be a text such as en-US or de-CH. Send one, or leave it out.")),
    }
    // a person's own session: a cookie, never a token, never the agent door (`session.person` through the API door)
    let interactive = ctx.ident.as_ref().is_some_and(|i| {
        let door = ctx.door();
        let subject = auth::authz::Subject::request(door, &i.user, i.token.as_ref(), i.elevated());
        door == auth::authz::Door::Api && i.cookie_id.is_some() && auth::authz::decide(&subject, auth::authz::Privilege::SessionPerson, &auth::authz::Object::db(""), &auth::authz::NoFacts).is_ok()
    });
    Ok(if interactive { ctx.ident.as_ref().and_then(|i| i.user.locale.clone()).filter(|l| locales::resolve(l).is_ok()) } else { None })
}

fn work_out(ctx: &Ctx, job: &Job) -> ApiResult<report::Doc> {
    let locale = asked_locale(ctx, job)?;
    let host = ApiHost { dbh: &job.dbh, p: &job.p, client: ctx.client.clone(), door: ctx.door() };
    let snap = job.dbh.db.store().snapshot()?;
    let now = catalog::value::now_secs();
    let opts = report::RunOpts { today: Some(catalog::value::iso_date((now + job.st.tz.offset_at(now) as i64).div_euclid(86_400))), locale, ..Default::default() };
    let env = report::RunEnv { rd: &snap.as_ref(), st: &job.st, host: &host, engine: &job.dbh.engine, owner: job.p.user() };
    report::run(&env, &job.rep, None, &job.params, &opts).map_err(report_error)
}

/// The notes of a run on one line of plain ASCII (a header must be).
fn notes_header(notes: &[String]) -> String {
    notes.join("; ").chars().map(|c| if c.is_ascii() && !c.is_control() { c } else { '?' }).collect()
}

/// The report as a PDF: the file, its page count and what the person should know (a font that stood in).
fn make_pdf(doc: &report::Doc) -> ApiResult<report::pdf::PdfOut> {
    report::pdf::render(doc, &report::pdf::PdfOpts::default()).map_err(|m| ApiError::internal(format!("The PDF could not be made: {}", m)))
}

fn run_job(ctx: &Ctx, job: &Job) -> ApiResult<Response> {
    let b = &job.b;
    let format = match b.get("format") {
        None | Some(Json::Null) => "html",
        Some(Json::Str(s)) => s.as_str(),
        Some(_) => return Err(ApiError::bad("The format must be html, text, csv or pdf. Send one of them.")),
    };
    if !matches!(format, "html" | "text" | "csv" | "pdf") {
        return Err(ApiError::bad("The format must be html, text, csv or pdf. Send one of them."));
    }
    let num = |key: &str, default: Option<usize>, max: usize| -> ApiResult<Option<usize>> {
        match b.get(key) {
            None | Some(Json::Null) => Ok(default),
            Some(Json::Num(n)) | Some(Json::Str(n)) => n.parse::<usize>().ok().filter(|v| (1..=max).contains(v)).map(Some).ok_or_else(|| ApiError::bad(format!("The {} must be a whole number from 1 to {}. Send one in that range.", key, max))),
            Some(_) => Err(ApiError::bad(format!("The {} must be a whole number from 1 to {}. Send one in that range.", key, max))),
        }
    };
    let width = num("width", Some(100), 1000)?.unwrap_or(100);
    let lines = num("lines", None, 10_000)?;
    let doc = work_out(ctx, job)?;
    let mut notes = doc.notes.clone();
    let mut resp = if format == "pdf" {
        // the same document the other formats read, laid out on pages; the bytes are the same every time
        let pdf = make_pdf(&doc)?;
        notes.extend(pdf.notes.iter().cloned());
        let file: String = job.name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
        Response::new(200).bytes("application/pdf", pdf.bytes).header("Content-Disposition", &format!("inline; filename=\"{}.pdf\"", if file.is_empty() { "report" } else { &file })).header("X-Report-Pages", &pdf.pages.to_string())
    } else {
        let (ctype, body) = match format {
            "html" => ("text/html; charset=utf-8", report::html::render(&doc)),
            "csv" => ("text/csv; charset=utf-8", report::csv::render(&doc)),
            _ => ("text/plain; charset=utf-8", report::textout::render(&doc, &report::textout::TextOpts { width, lines_per_page: lines })),
        };
        Response::new(200).bytes(ctype, body.into_bytes()).header("Content-Security-Policy", REPORT_CSP)
    };
    resp = resp.header("X-Report-Records", &doc.records.to_string());
    if !notes.is_empty() {
        // what the person should know (a masked column ...), on one line of plain ASCII
        resp = resp.header("X-Report-Notes", &notes_header(&notes));
    }
    Ok(resp)
}

// ---------------------------------------------------------------------------- printing on a server printer

/// The printers a database may print reports on (the setting `report_printers`; an empty list: printing is off).
fn printers_of(ctx: &Ctx, db: &str) -> Vec<report::printers::Printer> {
    let v = ctx.api.sys.db_value(db, "report_printers");
    report::printers::parse(v.as_text())
}

/// Where CUPS is: the loopback only, `localhost:631` unless `WMV_CUPS` names another loopback address and port
/// (how a test reaches its fake CUPS; the address is checked the same way, so nothing but the loopback is ever used).
fn cups() -> ApiResult<report::ipp::Endpoint> {
    let spec = text::wmvenv::var("WMV_CUPS").ok_or(()).unwrap_or_else(|_| "localhost".to_string());
    report::ipp::Endpoint::parse(&spec).map_err(|m| ApiError::internal(format!("The CUPS address is not usable: {}", m)))
}

fn printing_off(db: &str) -> ApiError {
    ApiError::new(409, "report.printing_off", format!("Printing is off for this database because no printer is named for it. An administrator names one with PUT /api/v1/dbs/{}/admin/printers.", db)).with("db", jx::s(db))
}

fn chosen_printer(list: &[report::printers::Printer], db: &str, wanted: &str) -> ApiResult<report::printers::Printer> {
    if list.is_empty() {
        return Err(printing_off(db));
    }
    report::printers::find(list, wanted).cloned().ok_or_else(|| {
        ApiError::new(404, "report.no_printer", format!("This database has no printer with that name. Use one of: {}.", list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))).with("printer", jx::s(wanted))
    })
}

/// A print, in the audit trail of the database: who, which report, which printer, how many pages - never the content.
#[allow(clippy::too_many_arguments)]
fn audit_print(ctx: &Ctx, job: &Job, p: &report::printers::Printer, pages: usize, copies: u32, id: Option<i32>, outcome: Outcome, detail: &str) {
    let mut items = vec![("report", jx::s(&job.name)), ("printer", jx::s(&p.name)), ("queue", jx::s(&p.queue)), ("pages", jx::n(pages as u64)), ("copies", jx::n(copies as u64))];
    if let Some(j) = id {
        items.push(("job", jx::n(j.max(0) as u64)));
    }
    if !detail.is_empty() {
        items.push(("detail", jx::s(detail)));
    }
    let e = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: job.p.actor(),
        client: ctx.client.clone(),
        database: job.dbh.name.clone(),
        file: 0,
        record_id: format!("print {} on {}", job.name, p.name).into_bytes(),
        fields: Vec::new(),
        action: Action::Read,
        outcome,
        before: None,
        after: Some(jx::obj(items).to_text().into_bytes()),
    };
    // a print that cannot be recorded is still a print that happened: the trouble goes to the log, not to the person
    if let Err(e) = job.dbh.audit_append(&[e]) {
        ctx.api.log("error", "print audit failed", vec![("error", jx::s(&e))]);
    }
}

/// `POST .../reports/{name}/print` and `POST .../apps/{app}/reports/{name}/print`: the report run exactly as `run`
/// would run it for this caller (grants, row scope, masking), laid out as the PDF, and sent to a printer the
/// database names.  `{"printer": NAME, "copies": N, "duplex": bool, "params": {...}}`.
fn print_job(ctx: &Ctx, job: &Job) -> ApiResult<Response> {
    let b = &job.b;
    let wanted = crate::req_str(b, "printer")?.to_string();
    let copies = match b.get("copies") {
        None | Some(Json::Null) => 1u32,
        Some(Json::Num(n)) | Some(Json::Str(n)) => n.parse::<u32>().ok().filter(|v| (1..=9999).contains(v)).ok_or_else(|| ApiError::bad("The copies must be a whole number from 1 to 9999. Send one in that range."))?,
        Some(_) => return Err(ApiError::bad("The copies must be a whole number from 1 to 9999. Send one in that range.")),
    };
    let duplex = match b.get("duplex") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The duplex member must be true or false. Send one of them.")),
    };
    let list = printers_of(ctx, &job.dbh.name);
    let printer = chosen_printer(&list, &job.dbh.name, &wanted)?;
    let ep = cups()?;
    let doc = work_out(ctx, job)?;
    let pdf = make_pdf(&doc)?;
    let client = report::ipp::Client::new(ep, job.p.user());
    let refuse = |status: u16, code: &'static str, why: String| -> ApiError {
        audit_print(ctx, job, &printer, pdf.pages, copies, None, Outcome::Failed, &why);
        ApiError::new(status, code, sentence(&why)).with("printer", jx::s(&printer.name))
    };
    let info = client.printer_info(&printer.queue).map_err(|m| refuse(502, "report.print_failed", m))?;
    let (jo, mut notes) = report::ipp::plan(&info, copies, duplex, doc.page.landscape, report::printers::media_name(&doc.page.size)).map_err(|m| refuse(422, "report.invalid", format!("The printer cannot do what was asked: {}", m)))?;
    notes.extend(pdf.notes.iter().cloned());
    notes.extend(doc.notes.iter().cloned());
    let title = if doc.title.is_empty() { job.name.clone() } else { doc.title.clone() };
    let id = client.print_pdf(&printer.queue, &title, &pdf.bytes, &jo).map_err(|m| refuse(502, "report.print_failed", m))?;
    audit_print(ctx, job, &printer, pdf.pages, copies, Some(id), Outcome::Success, "");
    // the job's state at once (queued, printing, done or failed, with the printer's own reason); a later GET asks again
    let (state, detail) = match client.job_status(&printer.queue, id) {
        Ok(s) => (s.word().to_string(), s.describe()),
        Err(m) => ("unknown".to_string(), format!("The state could not be read: {}", m)),
    };
    let body = jx::obj(vec![
        ("printer", jx::s(&printer.name)),
        ("job", jx::n(id.max(0) as u64)),
        ("pages", jx::n(pdf.pages as u64)),
        ("copies", jx::n(copies as u64)),
        ("two_sided", Json::Bool(jo.sides.is_some())),
        ("state", jx::s(&state)),
        ("detail", jx::s(&detail)),
        ("notes", jx::arr_s(notes.iter().map(String::as_str))),
    ]);
    Ok(Response::new(200).json(body.to_text()))
}

pub fn print_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let job = dev_job(ctx)?;
    print_job(ctx, &job)
}

pub fn app_print_report(ctx: &mut Ctx) -> ApiResult<Response> {
    let job = app_job(ctx)?;
    print_job(ctx, &job)
}

/// `GET /dbs/{db}/printers`: the printers a person may name when printing, by the name people use (never the queue).
/// `{"enabled", "items": [{"name"}], "next"}`.
pub fn get_printers(ctx: &mut Ctx) -> ApiResult<Response> {
    let list = printers_of(ctx, &ctx.dbh()?.name.clone());
    let req = paging::page_req(ctx)?;
    let all: Vec<Json> = list.iter().map(|p| jx::obj(vec![("name", jx::s(&p.name))])).collect();
    let (items, next) = paging::slice(&req, all)?;
    Ok(paging::respond_with(ctx, items, next, vec![("enabled", Json::Bool(!list.is_empty()))]))
}

/// `GET /dbs/{db}/printers/{printer}/jobs/{job}`: what a print job is doing now.
pub fn get_print_job(ctx: &mut Ctx) -> ApiResult<Response> {
    let db = ctx.dbh()?.name.clone();
    let list = printers_of(ctx, &db);
    let printer = chosen_printer(&list, &db, ctx.param("printer"))?;
    let id = ctx.param("job").parse::<i32>().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::bad("The job must be the number a print returned. Use that number."))?;
    let client = report::ipp::Client::new(cups()?, ctx.principal()?.user());
    let s = client.job_status(&printer.queue, id).map_err(|m| ApiError::new(502, "report.print_failed", sentence(&m)).with("printer", jx::s(&printer.name)))?;
    Ok(Response::new(200).json(jx::obj(vec![("printer", jx::s(&printer.name)), ("job", jx::n(id as u64)), ("state", jx::s(s.word())), ("detail", jx::s(&s.describe())), ("finished", Json::Bool(s.finished()))]).to_text()))
}

/// The admin printers' answer: `{"enabled", "items": [{"queue", "name"}], "next"}`.
fn admin_printers_response(ctx: &Ctx, list: &[report::printers::Printer]) -> ApiResult<Response> {
    let req = paging::page_req(ctx)?;
    let all: Vec<Json> = list.iter().map(|p| jx::obj(vec![("queue", jx::s(&p.queue)), ("name", jx::s(&p.name))])).collect();
    let (items, next) = paging::slice(&req, all)?;
    Ok(paging::respond_with(ctx, items, next, vec![("enabled", Json::Bool(!list.is_empty()))]))
}

/// `GET /dbs/{db}/admin/printers`: the list an elevated admin keeps, with the CUPS queue of each (empty as delivered).
pub fn get_admin_printers(ctx: &mut Ctx) -> ApiResult<Response> {
    let db = ctx.dbh()?.name.clone();
    admin_printers_response(ctx, &printers_of(ctx, &db))
}

/// `PUT /dbs/{db}/admin/printers`: `{"printers": [{"queue": "Office_Laser", "name": "office"}]}` replaces the list (an
/// empty list turns printing off).  The change is the database setting `report_printers`, audited with the old and
/// the new value like any setting.
pub fn put_admin_printers(ctx: &mut Ctx) -> ApiResult<Response> {
    // authz-b1 W4: a printer address is a door through which data leaves: admin_grants_admin as well
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let db = ctx.dbh()?.name.clone();
    let b = ctx.json_body()?;
    let Some(Json::Arr(items)) = b.get("printers") else { return Err(ApiError::bad("The printers member is missing. Send a list of objects with a queue and a name.")) };
    let mut list: Vec<report::printers::Printer> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let (Some(q), Some(n)) = (it.str("queue"), it.str("name")) else { return Err(ApiError::bad("A printer needs a queue and a name. Give both.").with("index", jx::n(i as u64))) };
        report::printers::add(&mut list, q, n).map_err(|m| ApiError::new(422, "report.printer_invalid", sentence(&m)).with("index", jx::n(i as u64)))?;
    }
    let actor = crate::users::actor_of(ctx.ident()?);
    ctx.api.sys.set_db_setting_value(&db, "report_printers", settings::Value::Text(report::printers::to_setting(&list)), &actor, &ctx.client).map_err(|m| ApiError::new(422, "settings.invalid", sentence(&m)))?;
    admin_printers_response(ctx, &printers_of(ctx, &db))
}
