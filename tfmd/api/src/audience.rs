// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Publishing (studio API section 4): an elevated admin chooses who sees an app - by role in the
//! database and / or by person.  What is chosen is shown first and with the answer: the exact
//! forms, fields, capabilities and handlers (with `RUNS AS` and the transitive CALL closure).
//! The grants of every member of the audience are checked against what the app reaches: a form
//! file or saved query that a member could not read is refused when the audience is set, with the
//! list.

use crate::apps::{audience_of, ff_of_json, frozen_forms_of};
use crate::dbs::DbHandle;
use crate::err::{ApiError, ApiResult};
use crate::facts::ask;
use crate::Ctx;
use auth::authz::{Door, Object, Privilege};
use auth::jx::{self, Get};
use auth::{Level, Principal};
use catalog::State;
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use programs::deploy::Loaded;
use query::resolve::Resolver;
use query::Params;
use std::collections::{BTreeMap, BTreeSet};
use text::json::{self, Json};

/// What the query layer asks of a person whose reach is being checked: only their grants.
struct GrantHost<'a> {
    p: &'a Principal,
    door: Door,
}

impl query::Host for GrantHost<'_> {
    fn may_read(&self, file: &str) -> bool {
        // (`file.read`)
        ask(self.door, self.p, Privilege::FileRead, &Object::db("").file(file)).is_ok()
    }
    fn may_decrypt(&self, file: &str, pos: u32) -> bool {
        // (`field.decrypt`: a member's principal is not in admin mode, so there is no break glass to ask)
        ask(self.door, self.p, Privilege::FieldDecrypt, &Object::db("").file(file).field(pos)).is_ok()
    }
    fn present(&self, _file: &str, _ks: u32, _id: &[u8], stored: &[u8], _encrypted: &[u32]) -> Vec<u8> {
        stored.to_vec()
    }
    fn audit_read(&self, _file: &str, _id: &[u8], _fields: &[u32]) -> bool {
        true
    }
}

/// The people an audience names: (label, principal) for each person listed and each person who
/// holds a listed role in the database.
fn members(ctx: &Ctx, db: &str, aud: &Json) -> ApiResult<Vec<(String, Principal)>> {
    let sys = &ctx.api.sys;
    let roles: Vec<Level> = aud.arr("roles").map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Level::parse_role(s) } else { None }).collect()).unwrap_or_default();
    let people: Vec<String> = aud.arr("people").map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default();
    let listed = auth::authz::Audience { people, roles };
    let mut out: BTreeMap<String, Principal> = BTreeMap::new();
    for u in sys.users().map_err(ApiError::internal)? {
        let Some(p) = sys.principal(&u, db, None, false) else { continue };
        // (`app.use`: the person listed, or their role named)
        if ask(ctx.door(), &p, Privilege::AppUse, &Object::db(db).audience(Some(&listed))).is_ok() {
            out.insert(u.name.clone(), p);
        }
    }
    Ok(out.into_iter().collect())
}

fn placeholder(ty: &str) -> Json {
    match ty {
        "number" | "integer" => Json::Num("0".into()),
        "boolean" => Json::Bool(false),
        "date" => Json::Str("2026-01-01".into()),
        "time" => Json::Str("12:00:00".into()),
        "datetime" => Json::Str("2026-01-01T12:00:00Z".into()),
        _ => Json::Str("x".into()),
    }
}

/// Can `p` run this saved query?  The error of the query layer, when not.
fn query_ok(door: Door, st: &State, p: &Principal, qj: &Json) -> Result<(), String> {
    let mut params = Params::new();
    params.insert("me".into(), Json::Str(p.user().to_string()));
    params.insert("today".into(), Json::Str("2026-01-01".into()));
    for d in qj.arr("params").map(|v| v.as_slice()).unwrap_or(&[]) {
        if let Some(n) = d.str("name") {
            params.insert(n.to_string(), placeholder(d.str("type").unwrap_or("text")));
        }
    }
    let q = match (qj.str("sentence"), qj.get("tree")) {
        (Some(s), _) => query::parse::parse(s).map_err(|e| e.message)?,
        (_, Some(t)) => query::Query::from_json(t).map_err(|e| e.message)?,
        _ => return Err("the query has neither a sentence nor a tree".into()),
    };
    let host = GrantHost { p, door };
    let r = Resolver::new(st, &host, &params, catalog::value::now_secs());
    r.resolve(&q).map_err(|e| format!("{}: {}", e.code, e.message))?;
    if let Some(w) = qj.get("where_fixed") {
        let wq = match w {
            Json::Str(t) => query::parse::parse_condition(&q.file, &t).map_err(|e| e.message)?,
            other => query::Query { file: q.file.clone(), select: Some(query::ast::cond_from(other).map_err(|e| e.message)?), explicit_lists: true, ..Default::default() },
        };
        r.resolve(&wq).map_err(|e| format!("where_fixed: {}: {}", e.code, e.message))?;
    }
    Ok(())
}

/// The programs a handler reaches through CALL statements, transitively, in this version.
fn call_closure(sources: &BTreeMap<String, String>, start: &str) -> Vec<String> {
    let re = text::regex::Regex::new(r"(?i)\bcall\s+!?[A-Za-z0-9._$%-]+").expect("a fixed pattern");
    let mut seen: Vec<String> = Vec::new();
    let mut todo = vec![start.to_string()];
    while let Some(n) = todo.pop() {
        let Some(src) = sources.get(&n) else { continue };
        for (a, b) in re.find_all(src) {
            let word = src[a..b].split_whitespace().last().unwrap_or("").trim_start_matches('!').to_ascii_lowercase();
            if word != start && !seen.contains(&word) && sources.contains_key(&word) {
                seen.push(word.clone());
                todo.push(word);
            }
        }
    }
    seen
}

fn describe(loaded: &Loaded, sources: &BTreeMap<String, String>, app: &str, app_json: &Json) -> Json {
    let forms = frozen_forms_of(loaded);
    let prog = |name: &str| -> Json {
        match loaded.infos.get(name) {
            Some(i) => jx::obj(vec![("name", jx::s(name)), ("kind", jx::s(i.kind)), ("runs_as", i.runs_as.as_deref().map_or(Json::Null, jx::s)), ("api", jx::b(i.api))]),
            None => jx::obj(vec![("name", jx::s(name)), ("missing", jx::b(true))]),
        }
    };
    let mut out_forms = Vec::new();
    let mut out_queries = Vec::new();
    let mut out_reports = Vec::new();
    let mut out_dashboards: Vec<Json> = Vec::new();
    for e in app_json.arr("menu").map(|v| v.as_slice()).unwrap_or(&[]) {
        if let Some(fname) = e.str("form") {
            let Some(fj) = forms.iter().find(|f| f.str("name") == Some(fname)) else { continue };
            let Some(ff) = ff_of_json(fj) else { continue };
            let fields: Vec<Json> = ff
                .fields
                .iter()
                .map(|f| jx::obj(vec![("key", jx::s(&f.key)), ("name", jx::s(&f.name)), ("type", jx::s(&f.ty)), ("writable", jx::b(f.writable && f.path.is_empty())), ("masked", jx::b(f.masked)), ("through", jx::arr_s(f.path.iter().map(|h| h.2.as_str())))]))
                .collect();
            let mut handlers = Vec::new();
            for (role, h) in [("load", &ff.load), ("save", &ff.save)] {
                if let Some(h) = h {
                    let h = h.to_ascii_lowercase();
                    let mut j = prog(&h);
                    if let Json::Obj(m) = &mut j {
                        m.push(("role".into(), jx::s(role)));
                        m.push(("calls".into(), Json::Arr(call_closure(sources, &h).iter().map(|c| prog(c)).collect())));
                    }
                    handlers.push(j);
                }
            }
            out_forms.push(jx::obj(vec![
                ("name", jx::s(fname)),
                ("file", jx::s(&ff.file)),
                ("capabilities", jx::arr_s(ff.allow.iter().map(String::as_str))),
                ("row_scope", ff.where_.clone().unwrap_or(Json::Null)),
                ("fields", Json::Arr(fields)),
                ("handlers", Json::Arr(handlers)),
            ]));
        } else if let Some(q) = e.str("query") {
            out_queries.push(jx::s(q));
        } else if let Some(d) = e.str("dashboard") {
            let tiles: Vec<Json> = loaded.file("dashboard", d).and_then(|f| json::parse(&f.text).ok()).and_then(|dj| dj.arr("tiles").cloned()).unwrap_or_default().iter().filter_map(|t| t.str("query")).map(jx::s).collect();
            out_dashboards.push(jx::obj(vec![("name", jx::s(d)), ("queries", Json::Arr(tiles))]));
        } else if let Some(r) = e.str("report") {
            out_reports.push(jx::obj(vec![("name", jx::s(r)), ("scope_form", e.str("scope_form").map_or(Json::Null, jx::s))]));
        }
    }
    let mut out = vec![("app", jx::s(app)), ("version", jx::n(loaded.version)), ("forms", Json::Arr(out_forms)), ("queries", Json::Arr(out_queries)), ("reports", Json::Arr(out_reports))];
    if !out_dashboards.is_empty() {
        out.push(("dashboards", Json::Arr(out_dashboards)));
    }
    jx::obj(out)
}

/// What would hold the audience back: forms whose file (or a file reached by a path) a member
/// may not read, and saved queries a member could not run.
fn problems(ctx: &Ctx, dbh: &DbHandle, st: &State, loaded: &Loaded, app_json: &Json, aud: &Json) -> ApiResult<Vec<Json>> {
    let forms = frozen_forms_of(loaded);
    let mut out = Vec::new();
    for (who, p) in members(ctx, &dbh.name, aud)? {
        for e in app_json.arr("menu").map(|v| v.as_slice()).unwrap_or(&[]) {
            if let Some(fname) = e.str("form") {
                let Some(ff) = forms.iter().find(|f| f.str("name") == Some(fname)).and_then(ff_of_json) else { continue };
                let mut files: BTreeSet<String> = BTreeSet::new();
                files.insert(ff.file.clone());
                for f in &ff.fields {
                    files.extend(f.path.iter().map(|h| h.0.clone()));
                    // the file a path ends in is the target of its last ref
                    if let Some(h) = f.path.last() {
                        if let Some(rs) = st.files.get(&h.0).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(h.1)).and_then(|x| x.refspec.as_ref()) {
                            files.insert(rs.file.clone());
                        }
                    }
                }
                for file in files {
                    if ask(ctx.door(), &p, Privilege::FileRead, &Object::db(&dbh.name).file(&file)).is_err() {
                        out.push(jx::obj(vec![("who", jx::s(&who)), ("form", jx::s(fname)), ("error", jx::s(&format!("may not read file {}", file)))]));
                    }
                }
            } else if let Some(q) = e.str("query") {
                let Some(f) = loaded.file("query", q) else { continue };
                let Ok(qj) = json::parse(&f.text) else { continue };
                if let Err(m) = query_ok(ctx.door(), st, &p, &qj) {
                    out.push(jx::obj(vec![("who", jx::s(&who)), ("query", jx::s(q)), ("error", jx::s(&m))]));
                }
            } else if let Some(d) = e.str("dashboard") {
                // every saved query a tile of the dashboard runs
                let Some(dj) = loaded.file("dashboard", d).and_then(|f| json::parse(&f.text).ok()) else { continue };
                for q in dj.arr("tiles").map(|v| v.as_slice()).unwrap_or(&[]).iter().filter_map(|t| t.str("query")) {
                    let Some(f) = loaded.file("query", q) else { continue };
                    let Ok(qj) = json::parse(&f.text) else { continue };
                    if let Err(m) = query_ok(ctx.door(), st, &p, &qj) {
                        out.push(jx::obj(vec![("who", jx::s(&who)), ("dashboard", jx::s(d)), ("query", jx::s(q)), ("error", jx::s(&m))]));
                    }
                }
            }
        }
    }
    Ok(out)
}

fn live_app(ctx: &Ctx) -> ApiResult<(std::sync::Arc<DbHandle>, std::sync::Arc<catalog::State>, std::sync::Arc<Loaded>, Json, BTreeMap<String, String>)> {
    let dbh = ctx.dbh()?.clone();
    let app = ctx.param("app");
    let st = dbh.catalog_state()?;
    let loaded = dbh.programs.current(&dbh.db, st.version).map_err(ApiError::internal)?;
    let f = loaded.file("app", app).ok_or_else(|| ApiError::new(404, "app.not_found", "There is no such app in the live version. Check the name.").with("app", jx::s(app)))?;
    let app_json = json::parse(&f.text).map_err(ApiError::internal)?;
    let snap = dbh.db.store().snapshot()?;
    let meta = programs::deploy::read_meta(&snap.as_ref()).map_err(ApiError::internal)?;
    let sources = programs::deploy::read_version(&snap.as_ref(), &meta, loaded.version).map_err(ApiError::internal)?.map(|d| d.sources).unwrap_or_default();
    Ok((dbh, st, loaded, app_json, sources))
}

/// The audience as answered: `roles`, `people`, and when it was chosen (`set_by`, `set_at` as an RFC 3339 string; the stored
/// `at` is milliseconds).
fn audience_out(stored: &Json) -> Json {
    let mut out = vec![("roles", stored.get("roles").cloned().unwrap_or(Json::Arr(vec![]))), ("people", stored.get("people").cloned().unwrap_or(Json::Arr(vec![])))];
    if let Some(by) = stored.str("by") {
        out.push(("set_by", jx::s(by)));
    }
    if let Some(Json::Num(n)) = stored.get("at") {
        if let Ok(ms) = n.parse::<u64>() {
            out.push(("set_at", jx::s(&http::timefmt::iso8601(ms))));
        }
    }
    jx::obj(out)
}

pub fn get_audience(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, st, loaded, app_json, sources) = live_app(ctx)?;
    let app = ctx.param("app").to_string();
    let aud = audience_of(&dbh, &app)?;
    let shown = aud.clone().unwrap_or_else(|| jx::obj(vec![("roles", Json::Arr(vec![])), ("people", Json::Arr(vec![]))]));
    let probs = if aud.is_some() { problems(ctx, &dbh, &st, &loaded, &app_json, &shown)? } else { vec![] };
    Ok(Response::new(200).json(jx::obj(vec![("audience", audience_out(&shown)), ("exact", describe(&loaded, &sources, &app, &app_json)), ("problems", Json::Arr(probs))]).to_text()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audience_is_answered_with_roles_and_an_rfc_3339_time() {
        let stored = jx::obj(vec![("roles", jx::arr_s(["user"])), ("people", jx::arr_s(["ann"])), ("by", jx::s("root")), ("at", jx::n(0))]);
        assert_eq!(audience_out(&stored).to_text(), r#"{"roles":["user"],"people":["ann"],"set_by":"root","set_at":"1970-01-01T00:00:00.000Z"}"#);
        let none = audience_out(&jx::obj(vec![]));
        assert_eq!(none.to_text(), r#"{"roles":[],"people":[]}"#);
    }
}

pub fn put_audience(ctx: &mut Ctx) -> ApiResult<Response> {
    // the body is read first: a member that was renamed (`tiers` -> `roles`) is refused whatever the app
    let b = ctx.json_body()?;
    let (dbh, st, loaded, app_json, sources) = live_app(ctx)?;
    let app = ctx.param("app").to_string();
    let strs = |k: &str| -> ApiResult<Vec<String>> {
        match b.get(k) {
            None | Some(Json::Null) => Ok(vec![]),
            Some(Json::Arr(a)) => a.iter().map(|x| if let Json::Str(s) = x { Ok(s.clone()) } else { Err(ApiError::bad(format!("The {} member holds something that is not text. Send a list of texts.", k))) }).collect(),
            Some(_) => Err(ApiError::bad(format!("The {} member is not a list. Send a list of texts.", k))),
        }
    };
    let (roles, people) = (strs("roles")?, strs("people")?);
    for t in &roles {
        if !matches!(t.as_str(), "user" | "developer") {
            return Err(ApiError::new(422, "audience.invalid", format!("{:?} is not a role of a database. Name user or developer.", t)).with("role", jx::s(t)));
        }
    }
    for p in &people {
        if ctx.api.sys.user(p).map_err(ApiError::internal)?.is_none() {
            return Err(ApiError::new(422, "audience.invalid", format!("There is no user {}. Name a person who has an account.", p)).with("user", jx::s(p)));
        }
    }
    let aud = jx::obj(vec![("roles", jx::arr_s(roles.iter().map(String::as_str))), ("people", jx::arr_s(people.iter().map(String::as_str)))]);
    // authz-b1 W3 amended: an audience edit that ADDS the editor (by name, or by the role they hold in this database) needs admin_grants_admin
    {
        let me = ctx.ident()?.user.clone();
        let level = ctx.api.sys.principal(&me, &dbh.name, None, false).map(|p| p.role_name().to_string());
        let includes = |aud: &Json| {
            let list = |k: &str| -> Vec<String> { aud.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
            list("people").contains(&me.name) || level.as_ref().is_some_and(|l| list("roles").contains(l))
        };
        let before = crate::apps::audience_of(&dbh, &app)?;
        let before_in = before.as_ref().is_some_and(|a| includes(a));
        if includes(&aud) && !before_in {
            ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
        }
        // authz-b2 F4, C25: the administrator of a database who does not hold the system's grants_admin (the door passed them by the
        // db_admin arm) may only NARROW an audience: the people and the roles it names are each among those it had; a holder of
        // grants_admin adds others as b1 W3 says (themself: admin_grants_admin, above)
        if !ctx.ident()?.holds(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin)) {
            let was = |k: &str| -> Vec<String> { before.as_ref().and_then(|a| a.arr(k)).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
            if roles.iter().any(|r| !was("roles").contains(r)) || people.iter().any(|p| !was("people").contains(p)) {
                ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "Widening who sees an app needs the privilege that gives rights; narrowing does not.")?;
            }
        }
    }
    let probs =if roles.is_empty() && people.is_empty() { vec![] } else { problems(ctx, &dbh, &st, &loaded, &app_json, &aud)? };
    if !probs.is_empty() {
        return Err(ApiError::new(422, "audience.denied", "Some members of the audience could not use the app, so the audience was not set. Change their grants or the audience and try again.")
            .with("count", jx::n(probs.len() as u64))
            .with("problems", Json::Arr(probs))
            .with("exact", describe(&loaded, &sources, &app, &app_json)));
    }
    let key = format!("aud/{}", app).into_bytes();
    let mut batch = store::Batch::new();
    let who = ctx.principal()?.actor();
    if roles.is_empty() && people.is_empty() {
        batch.delete(store::ks::APP_AUDIENCES, &key);
    } else {
        let mut stored = aud.clone();
        if let Json::Obj(m) = &mut stored {
            m.push(("by".into(), jx::s(&who)));
            m.push(("at".into(), jx::n(audit::now_ms())));
        }
        batch.put(store::ks::APP_AUDIENCES, &key, stored.to_text().as_bytes());
    }
    let entry = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: who,
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: store::ks::AUDIT_PROJECT,
        record_id: format!("audience {}", app).into_bytes(),
        fields: Vec::new(),
        action: Action::Write,
        outcome: Outcome::Success,
        before: None,
        after: Some(aud.to_text().into_bytes()),
    };
    dbh.db.commit(batch, &[entry]).map_err(|e| ApiError::internal(format!("the audience could not be written: {}", e)))?;
    Ok(Response::new(200).json(jx::obj(vec![("audience", audience_out(&aud)), ("exact", describe(&loaded, &sources, &app, &app_json)), ("problems", Json::Arr(vec![]))]).to_text()))
}
