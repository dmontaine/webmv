// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Graded rights over HTTP (authz-a): the grant routes (replace, read, remove, with the preview of what changes), the named roles of the
//! system and of each database, the effective rights of a person, and the word form that says a change in a sentence.  Every route here is
//! the administrator's (admin mode, no token): not an MCP tool, not an agent route.  What a change DOES is `auth::rights`: the one
//! function that merges a grant and its roles, and the one that says what is gained and what is lost; this file maps requests onto it.

use crate::err::{ApiError, ApiResult};
use crate::users::{actor_of, decrypt_by_position, existing, grant_json, role_error};
use crate::{Api, Ctx};
use auth::jx::{self, Get};
use auth::rights::{self, Diff, Refusal, Role, Scope};
use auth::{Grant, Level, Rights};
use http::Response;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use text::json::Json;

fn refuse(r: Refusal) -> ApiError {
    let mut e = ApiError::new(r.status, r.code, r.detail);
    e.extra.extend(r.extra);
    e
}

/// The names of a database: its files and its deployed programs.  A named entry of a grant or a role is a program when it is not a file.
pub(crate) struct Names {
    pub(crate) files: BTreeSet<String>,
    programs: BTreeSet<String>,
    /// The database could be read at all (a database that is gone has no names; nothing is then "missing").
    pub(crate) known: bool,
}

impl Names {
    pub(crate) fn of(api: &Api, db: &str) -> Names {
        match api.dbs.get(db) {
            Ok(Some(h)) => Names { files: h.files().unwrap_or_default().into_iter().map(|f| f.name).collect(), programs: crate::progs::program_names(&h).into_iter().collect(), known: true },
            _ => Names { files: BTreeSet::new(), programs: BTreeSet::new(), known: false },
        }
    }
    pub(crate) fn is_program(&self, n: &str) -> bool {
        self.programs.contains(n) && !self.files.contains(n)
    }
    pub(crate) fn has_file(&self, n: &str) -> bool {
        !self.known || self.files.contains(n)
    }
    fn has(&self, n: &str) -> bool {
        self.files.contains(n) || self.programs.contains(n)
    }
}

fn preview_wanted(ctx: &Ctx) -> ApiResult<bool> {
    match ctx.req.query_param("preview").as_deref() {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(ApiError::bad("The preview is true or false. Send ?preview=true to see what a change does without making it.")),
    }
}

/// The tags of an `If-Match` header (None: not sent).
fn if_match(ctx: &Ctx) -> Option<Vec<String>> {
    ctx.req.header("if-match").map(|v| v.split(',').map(|t| t.trim().trim_start_matches("W/").to_string()).filter(|t| !t.is_empty()).collect())
}

fn stale() -> ApiError {
    ApiError::new(412, "precondition.failed", "The record changed since you read it. Read it again and repeat the change.")
}

fn check_if_match(ctx: &Ctx, current: &str) -> ApiResult<()> {
    match if_match(ctx) {
        Some(tags) if !tags.iter().any(|t| t == "*" || t == current) => Err(stale()),
        _ => Ok(()),
    }
}

// ---- a grant: what changes ------------------------------------------------------------------------------------------------------------

/// The preview of replacing `before` with `after` (None: no grant): the effective rights both ways and the difference.
fn grant_preview(api: &Api, user: &str, db: &str, before: Option<&Grant>, after: Option<&Grant>, names: &Names) -> (Json, Diff) {
    let (eb, ea) = (before.map(|g| api.sys.grant_effective(g, db)), after.map(|g| api.sys.grant_effective(g, db)));
    let is_program = |n: &str| names.is_program(n);
    let dbh = api.dbs.get(db).ok().flatten();
    let d = rights::diff_named(eb.as_ref(), ea.as_ref(), &is_program, &|f, n| dbh.as_deref().and_then(|h| crate::users::field_name(h, f, n)));
    let shown = |e: &Option<rights::Effective>| e.as_ref().map_or((Json::Null, Json::Null, Json::Arr(vec![])), |e| e.json(&is_program, Some(&|n: &str| names.has_file(n))));
    let (before_j, _, _) = shown(&eb);
    let (after_j, sources, missing) = shown(&ea);
    let mut members = vec![("user".to_string(), jx::s(user)), ("db".to_string(), jx::s(db)), ("before".to_string(), before_j), ("after".to_string(), after_j), ("sources".to_string(), sources), ("missing".to_string(), missing)];
    if let Json::Obj(m) = d.json(user, db) {
        members.extend(m);
    }
    members.push(("etag".to_string(), jx::s(&rights::grant_etag(before))));
    (Json::Obj(members), d)
}

fn would_lose(d: &Diff) -> ApiError {
    ApiError::new(409, "rights.would_lose", format!("This change takes rights away: {}. Send allow_lost: true to make it anyway, or choose a change that loses nothing.", d.lost_words())).with("lost", d.lost_json())
}

fn grant_narrows(d: &Diff) -> ApiError {
    ApiError::new(409, "rights.grant_narrows", format!("A grant never takes rights away as a side effect, and this one would: {}. Say keeping decrypt or keeping os to keep a wide right, or revoke what is to go.", d.lost_words())).with("lost", d.lost_json())
}

/// authz-b1 W3: a grant change that GAINS `decrypt` or `os` for anyone, or widens the EDITOR's own rights, needs `admin_grants_admin` too
/// (403, reason `privilege`).  True when the change widens the editor's own rights (allowed for a holder of the privilege; audited and
/// told to every other usable holder by `note_self_widened`).
fn grant_privilege_gate(ctx: &Ctx, target: &auth::User, db: &str, before: Option<&Grant>, g: &Grant, d: &Diff) -> ApiResult<(bool, bool)> {
    let id = ctx.ident()?;
    let user = target.name.as_str();
    let widens_editor = user == id.user.name && !d.gained.is_empty();
    let wide = wide_gain(before, g, d);
    // the administrator of this database only (authz-b2 B2-5, R5): not themself when it WIDENS them, not a peer
    if !id.holds(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin)) {
        if widens_editor {
            return Err(ApiError::new(403, "rights.self", "You hold this grant, and this edit gives it more. Someone else widens your rights.").with("role", jx::s("grant")));
        }
        if user != id.user.name && (target.admin || target.db_admin.contains(db)) {
            return Err(ApiError::from(auth::authz::Denied::privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin))));
        }
    }
    if wide || widens_editor {
        id.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    // B2-13: while rights.second_person is `required`, nobody widens their own rights (a holder of admin_grants_admin included)
    if widens_editor && ctx.api.sys.second_person_required() {
        return Err(ApiError::new(403, "rights.self", "The setting rights.second_person is required: another person widens your rights.").with("role", jx::s("grant")));
    }
    // F3: the puppet rule - a person widening the one who made them or gave them access, within 24 hours
    if !d.gained.is_empty() || wide {
        crate::stepup::puppet(ctx, user)?;
    }
    Ok((widens_editor, wide))
}

/// R6, C18: the change gives a WIDE right by the person's effective reach - decrypt, `os`, `promote`, files made later beside named files,
/// or read on a file whose fields their `decrypt` names (reach by grants and roles; a full administrator's admin arm is not reach).
pub(crate) fn wide_gain(before: Option<&Grant>, g: &Grant, d: &Diff) -> bool {
    if d.gained.iter().any(|i| i.kind == "decrypt" || i.kind == "os" || i.kind == "promote") {
        return true;
    }
    let before_df = before.map(|b| b.defaults().0).unwrap_or(Rights::NONE);
    if !g.files.is_empty() && g.defaults().0 .0 & !before_df.0 != 0 {
        return true;
    }
    d.gained.iter().any(|i| i.kind == "file" && i.rights.contains(&"read") && if i.name == "*" { !g.decrypt.is_empty() } else { g.decrypt.contains_key(&i.name) })
}

/// R6, C18 for a role edit, judged per holder: some holder's EFFECTIVE decrypt reach grows when the edit gives read on a file whose fields
/// that holder's own grant names (by their grants and roles; an administrator's admin arm is not reach).
fn role_edit_is_wide(ctx: &Ctx, reached: &[rights::Reached]) -> bool {
    reached.iter().any(|r| {
        let Ok(Some(u)) = ctx.api.sys.user(&r.person) else { return false };
        let Some(g) = u.grants.get(&r.db) else { return false };
        r.diff.gained.iter().any(|i| i.kind == "file" && i.rights.contains(&"read") && if i.name == "*" { !g.decrypt.is_empty() } else { g.decrypt.contains_key(&i.name) })
    })
}

/// W3 amended: a self-widening by a holder of `admin_grants_admin` is audited with `params.self: true`, and every OTHER usable holder
/// is told (W17).  Best effort: the change is made.
fn note_self_widened(ctx: &Ctx, what: &str) {
    let Ok(id) = ctx.ident() else { return };
    let me = id.user.name.clone();
    let _ = ctx.api.sys.audit_note(&actor_of(id), &ctx.client, journal::audit::Action::PermissionChange, journal::audit::Outcome::Success, &me, &auth::Note::new("adminpriv.self_widened", format!("{} widened their own rights through {}", me, what)).b("self", true).s("what", what));
    for h in ctx.api.sys.usable_holders().unwrap_or_default() {
        if h != me {
            let _ = ctx.api.sys.credential_notice(&h, &format!("{} widened their own rights", me), &me);
        }
    }
}

/// `PUT /system/users/{name}/grants/{db}`: `{role, files, decrypt, os, default_files?, default_programs?, roles?, allow_lost?}` - the grant REPLACES the
/// stored one.  A body without the defaults means today's rule applied to the body (X1); what is stored always carries both (Y2).
/// `?preview=true` writes nothing and answers what would be gained and lost; `If-Match` is checked when sent; a change that takes rights
/// away needs `allow_lost: true` (409 `rights.would_lose` otherwise).
pub fn put_grant(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let (name, db) = (ctx.param("name").to_string(), ctx.param("db").to_string());
    let u = existing(ctx, &name)?;
    let b = ctx.json_body()?;
    // C45 3: the shape is judged by KEY PRESENCE; a body with only today's members replaces as today
    let old_shape = ["default_files", "default_programs", "roles", "allow_lost"].iter().all(|k| b.get(k).is_none());
    let (b, step) = crate::stepup::take(b);
    let allow_lost = match b.get("allow_lost") {
        None => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The allow_lost member is true or false.").with("field", jx::s("allow_lost"))),
    };
    let b = match b {
        Json::Obj(m) => Json::Obj(m.into_iter().filter(|(k, _)| k != "allow_lost").collect()),
        other => other,
    };
    let b = decrypt_by_position(ctx, &db, &b)?;
    let g = Grant::from_input(&b).map_err(role_error)?.made_explicit();
    ctx.api.sys.check_grant_roles(&g, &db).map_err(refuse)?;
    rights::check_defaults(&g).map_err(refuse)?;
    let before = u.grants.get(&db);
    check_if_match(ctx, &rights::grant_etag(before))?;
    let names = Names::of(ctx.api, &db);
    let (preview, d) = grant_preview(ctx.api, &name, &db, before, Some(&g), &names);
    let (self_widened, wide) = grant_privilege_gate(ctx, &u, &db, before, &g, &d)?;
    if preview_wanted(ctx)? {
        return Ok(Response::new(200).json(preview.to_text()));
    }
    // an old-shape body keeps today's contract (a PUT replaces) unless the stored grant is one an old client could not have written (C45 1, 2)
    let old_contract = old_shape && !before.is_some_and(|s| s.beyond_old_shape());
    if !d.nothing_lost() && !allow_lost && !old_contract {
        return Err(would_lose(&d));
    }
    // a wide give needs a fresh code, checked last: a refused change spends none (F8); a step-up supplied where none is needed is ignored (C17)
    if wide {
        crate::stepup::require(ctx, &step)?;
    }
    ctx.api.sys.set_grant_marked(&name, &db, Some(g.clone()), &actor, &|n| names.is_program(n), None, self_widened).map_err(|m| ApiError::new(422, "grant.invalid", m))?;
    if wide {
        crate::stepup::notify_wide(ctx, &name, &format!("a wide right in {}", db));
    }
    if self_widened {
        note_self_widened(ctx, "a grant");
    }
    let dbh = ctx.api.dbs.get(&db).ok().flatten();
    if old_shape {
        // C45 5, 7: the body is exactly today's; a loss is said in a header
        let mut r = Response::new(200).header("ETag", &rights::grant_etag(Some(&g)));
        if !d.nothing_lost() {
            r = r.header("WebMV-Rights-Lost", "true");
        }
        return Ok(r.json(crate::users::grant_json_plain(dbh.as_deref(), &g).to_text()));
    }
    Ok(Response::new(200).header("ETag", &rights::grant_etag(Some(&g))).json(grant_json(dbh.as_deref(), &g).to_text()))
}

/// `GET /system/users/{name}/grants/{db}`: the stored grant with its defaults made explicit, and its ETag.
pub fn get_grant(ctx: &mut Ctx) -> ApiResult<Response> {
    let (name, db) = (ctx.param("name").to_string(), ctx.param("db").to_string());
    let u = existing(ctx, &name)?;
    let Some(g) = u.grants.get(&db) else {
        return Err(ApiError::new(404, "grant.not_found", format!("{} holds no grant in {}.", name, db)).with("user", jx::s(&name)).with("db", jx::s(&db)));
    };
    let dbh = ctx.api.dbs.get(&db).ok().flatten();
    Ok(Response::new(200).header("ETag", &rights::grant_etag(Some(g))).json(grant_json(dbh.as_deref(), &g.made_explicit()).to_text()))
}

/// `DELETE /system/users/{name}/grants/{db}`: No access.  `?preview=true` lists what goes (decrypt and os included) and writes nothing.
pub fn delete_grant(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let (name, db) = (ctx.param("name").to_string(), ctx.param("db").to_string());
    let u = existing(ctx, &name)?;
    // R2 a: If-Match stays optional (a stale one is 412)
    check_if_match(ctx, &rights::grant_etag(u.grants.get(&db)))?;
    {
        let id = ctx.ident()?;
        if !id.holds(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin)) && u.name != id.user.name && (!u.admin_privileges.is_empty() || u.db_admin.contains(&db)) {
            return Err(ApiError::from(auth::authz::Denied::privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin))));
        }
    }
    let names = Names::of(ctx.api, &db);
    if preview_wanted(ctx)? {
        let (preview, _) = grant_preview(ctx.api, &name, &db, u.grants.get(&db), None, &names);
        return Ok(Response::new(200).json(preview.to_text()));
    }
    ctx.api.sys.set_grant_said(&name, &db, None, &actor, &|n| names.is_program(n), None).map_err(|m| ApiError::new(422, "grant.invalid", m))?;
    Ok(Response::new(204))
}

/// `GET /system/users/{name}/rights?db=DB`: what the person holds in the database and where each right came from (the grant, or a role).
pub fn user_rights(ctx: &mut Ctx) -> ApiResult<Response> {
    let name = ctx.param("name").to_string();
    let u = existing(ctx, &name)?;
    let Some(db) = ctx.req.query_param("db").filter(|d| !d.is_empty()) else { return Err(ApiError::bad("Name the database: ?db=NAME.").with("field", jx::s("db"))) };
    if ctx.api.dbs.get(&db)?.is_none() {
        return Err(ApiError::new(404, "db.not_found", format!("There is no database {}.", db)).with("db", jx::s(&db)));
    }
    let names = Names::of(ctx.api, &db);
    let body = match u.grants.get(&db) {
        None => jx::obj(vec![("user", jx::s(&name)), ("db", jx::s(&db)), ("grant", jx::b(false)), ("effective", Json::Null), ("sources", Json::Obj(vec![])), ("missing", Json::Arr(vec![]))]),
        Some(g) => {
            let eff = ctx.api.sys.grant_effective(g, &db);
            let (effective, sources, missing) = eff.json(&|n| names.is_program(n), Some(&|n: &str| names.has_file(n)));
            jx::obj(vec![("user", jx::s(&name)), ("db", jx::s(&db)), ("grant", jx::b(true)), ("preset", jx::s(g.preset())), ("effective", effective), ("sources", sources), ("missing", missing)])
        }
    };
    Ok(Response::new(200).json(body.to_text()))
}

// ---- named roles --------------------------------------------------------------------------------------------------------------------

fn scope_of(ctx: &Ctx) -> Scope {
    match ctx.param("db") {
        "" => Scope::System,
        d => Scope::Db(d.to_string()),
    }
}

fn role_item(r: &Role) -> Json {
    let mut j = r.public_json();
    if let Json::Obj(m) = &mut j {
        m.push(("etag".into(), jx::s(&r.etag())));
    }
    j
}

/// `GET /system/roles`, `GET /dbs/{db}/roles`: the roles of one scope (for the system, the three presets first), each with its `etag`.
pub fn list_roles(ctx: &mut Ctx) -> ApiResult<Response> {
    let scope = scope_of(ctx);
    // C42: not paged - every role in one answer, `next` null
    let items: Vec<Json> = ctx.api.sys.roles_in(&scope).iter().map(role_item).collect();
    Ok(Response::new(200).json(jx::obj(vec![("items", Json::Arr(items)), ("next", Json::Null)]).to_text()))
}

/// A database role names files (and programs) the database has.
fn check_names(api: &Api, role: &Role) -> ApiResult<()> {
    if let Scope::Db(d) = &role.scope {
        let names = Names::of(api, d);
        if let Some(f) = role.files.keys().find(|f| !names.has(f)) {
            return Err(refuse(Refusal::new(422, "role.invalid", format!("The database {} has no file or program {}. A database role names its own files.", d, f)).with("file", jx::s(f))));
        }
    }
    Ok(())
}

/// `POST /system/roles`, `POST /dbs/{db}/roles`: defines a role.  201 with its ETag.
pub fn create_role(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let scope = scope_of(ctx);
    // a new role is held by nobody, so nobody's reach grows: a `step_up` is accepted and ignored (authz-b2 F7, C17)
    let (b, _step) = crate::stepup::take(ctx.json_body()?);
    let role = Role::from_body(scope.clone(), &b, None).map_err(refuse)?;
    check_names(ctx.api, &role)?;
    ctx.api.sys.role_define(&role, &actor, &ctx.client).map_err(refuse)?;
    let path = match &scope {
        Scope::System => format!("/api/v1/system/roles/{}", role.name),
        Scope::Db(d) => format!("/api/v1/dbs/{}/roles/{}", d, role.name),
    };
    Ok(Response::new(201).header("ETag", &role.etag()).header("Location", &path).json(role_item(&role).to_text()))
}

/// The role of the path, with the order of C9: 404 `role.unknown`, then 409 `role.preset`, then 428, then 412.
fn role_of_path(ctx: &Ctx, scope: &Scope) -> ApiResult<Role> {
    let name = ctx.param("name").to_string();
    let Some(old) = ctx.api.sys.role(scope, &name) else {
        return Err(ApiError::new(404, "role.unknown", format!("There is no role {} here.", name)).with("role", jx::s(&name)));
    };
    if old.preset {
        return Err(ApiError::new(409, "role.preset", format!("{} is a preset: it is delivered with WebMV and is never edited or removed.", name)).with("role", jx::s(&name)));
    }
    match if_match(ctx) {
        None => return Err(ApiError::new(428, "precondition.required", "Changing or removing a role needs If-Match with its ETag. List the roles and send the etag the role has.")),
        Some(tags) if !tags.iter().any(|t| t == "*" || *t == old.etag()) => return Err(stale()),
        Some(_) => {}
    }
    Ok(old)
}

fn reached_json(ctx: &Ctx, scope: &Scope, name: &str, new: Option<&Role>) -> (Vec<rights::Reached>, Json) {
    let cache: RefCell<HashMap<String, Names>> = RefCell::new(HashMap::new());
    let is_program = |db: &str, n: &str| {
        let mut c = cache.borrow_mut();
        c.entry(db.to_string()).or_insert_with(|| Names::of(ctx.api, db)).is_program(n)
    };
    let reached = ctx.api.sys.role_reach(scope, name, new, &is_program);
    let json = Json::Arr(reached.iter().map(|r| r.to_json()).collect());
    (reached, json)
}

/// `PUT /system/roles/{name}`, `PUT /dbs/{db}/roles/{name}`: replaces a role (If-Match required).  `?preview=true` answers the people reached
/// with what each gains and loses, and writes nothing.  A widening edit is refused when the editor holds the role (403 `rights.self`), and
/// needs `confirm_name` = the role's name when anyone holds it (422 `rights.confirm`).
pub fn update_role(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let me = ctx.ident()?.user.name.clone();
    let scope = scope_of(ctx);
    let old = role_of_path(ctx, &scope)?;
    let (b, step) = crate::stepup::take(ctx.json_body()?);
    let confirm = match b.get("confirm_name") {
        None => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(_) => return Err(ApiError::bad("The confirm_name member is the role's name, as text.").with("field", jx::s("confirm_name"))),
    };
    let b = match b {
        Json::Obj(m) => Json::Obj(m.into_iter().filter(|(k, _)| k != "confirm_name").collect()),
        other => other,
    };
    let new = Role::from_body(scope.clone(), &b, Some(&old.name)).map_err(refuse)?;
    check_names(ctx.api, &new)?;
    let (reached, reached_j) = reached_json(ctx, &scope, &old.name, Some(&new));
    let widens = rights::role_widens(&old, &new);
    let holders = ctx.api.sys.role_holders(&scope, &old.name);
    if preview_wanted(ctx)? {
        let body = jx::obj(vec![("role", role_item(&new)), ("reached", reached_j), ("widens", jx::b(widens)), ("in_use", jx::b(!holders.is_empty())), ("needs_confirm_name", jx::b(widens && !holders.is_empty()))]);
        return Ok(Response::new(200).json(body.to_text()));
    }
    // authz-b2 B2-5, R5: the administrator of a database only (no system grants_admin) widens no role they hold (rights.self) and no role a
    // peer - an administrator, or another administrator of that database - holds (privilege admin_grants_admin), as on the grant path
    if widens && !ctx.ident()?.holds(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin)) {
        if holders.iter().any(|(p, _)| *p == me) {
            return Err(ApiError::new(403, "rights.self", "You hold this role, and this edit gives it more. Someone else widens a role you hold.").with("role", jx::s(&old.name)));
        }
        let peer = holders.iter().any(|(p, d)| ctx.api.sys.user(p).ok().flatten().is_some_and(|u| !u.admin_privileges.is_empty() || u.db_admin.contains(d)));
        if peer {
            return Err(ApiError::from(auth::authz::Denied::privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin))));
        }
    }
    if widens && holders.iter().any(|(p, _)| *p == me) {
        // authz-b1 W3, C4: widening a role the editor holds needs admin_grants_admin first (the privilege refusal comes before X8's)
        ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
        return Err(ApiError::new(403, "rights.self", "You hold this role, and this edit gives it more. Someone else widens a role you hold.").with("role", jx::s(&old.name)));
    }
    if widens && !holders.is_empty() && confirm.as_deref() != Some(old.name.as_str()) {
        return Err(ApiError::new(422, "rights.confirm", format!("This edit gives {} person(s) more. Send confirm_name with the role's name ({}) to make it.", holders.len(), old.name)).with("role", jx::s(&old.name)));
    }
    // R6, F7: an edit that grows a holder's decrypt reach is a wide give - the step-up code is the last check before the write
    if role_edit_is_wide(ctx, &reached) {
        ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
        crate::stepup::require(ctx, &step)?;
        crate::stepup::notify_wide(ctx, &old.name, "a wider role");
    }
    ctx.api.sys.role_change(&new, Some(&old.etag()), &reached, &actor, &ctx.client).map_err(refuse)?;
    Ok(Response::new(200).header("ETag", &new.etag()).json(role_item(&new).to_text()))
}

/// `DELETE /system/roles/{name}`, `DELETE /dbs/{db}/roles/{name}`: removes a role nobody holds (If-Match required; 409 `role.in_use` names
/// the holders - nothing is ever cascaded).
pub fn delete_role(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let scope = scope_of(ctx);
    let old = role_of_path(ctx, &scope)?;
    ctx.api.sys.role_remove(&scope, &old.name, Some(&old.etag()), &actor, &ctx.client).map_err(refuse)?;
    // 200 with the diff (C34): a role is removed only when nobody holds it, so nobody is reached
    Ok(Response::new(200).json(jx::obj(vec![("removed", jx::b(true)), ("role", role_item(&old)), ("reached", Json::Arr(vec![]))]).to_text()))
}

// ---- the word form -------------------------------------------------------------------------------------------------------------------------

fn say_unknown(what: &str) -> ApiError {
    ApiError::new(422, "rights.say_unknown", format!("The word \"{}\" is not understood here. Say one of: grant PRESET|ROLE on DB to NAME; revoke PRESET|ROLE on DB from NAME; grant RIGHTS on FILE in DB to NAME; revoke RIGHTS on FILE in DB from NAME; grant RIGHTS on every file in DB to NAME.", what)).with("word", jx::s(what))
}

fn not_held(what: &str) -> ApiError {
    ApiError::new(422, "rights.say_not_held", format!("{} is not held there, so there is nothing to revoke.", what)).with("word", jx::s(what))
}

fn too_wide(lost: &[String]) -> ApiError {
    ApiError::new(
        409,
        "rights.revoke_too_wide",
        format!("The person holds rights on every file, and taking one right on one file away would lose more than that: {}. To change it, make it Custom: name every file, or give files made later with admin_grants_admin.", lost.join("; ")),
    )
    .with("lost", Json::Arr(lost.iter().map(|s| jx::s(s)).collect()))
}

/// The request a sentence became, and the grant it makes (None: no access).
struct Planned {
    method: &'static str,
    after: Option<Grant>,
}

/// A grant made only to hold roles or one right: the user level and nothing else (X2).
fn bare() -> Grant {
    let mut g = Grant::new(Level::User);
    g.set_defaults(Rights::NONE, Rights::NONE);
    g
}

fn plan(ctx: &Ctx, stmt: &crate::say::Stmt, before: Option<&Grant>, db: &str, names: &Names) -> ApiResult<Planned> {
    use crate::say::Stmt;
    let sys = &ctx.api.sys;
    let held = || before.map(Grant::made_explicit);
    let put = |g: Grant| Planned { method: "PUT", after: Some(g.made_explicit()) };
    Ok(match stmt {
        Stmt::Grant { what, keeping, .. } => {
            if let Some(p) = rights::preset(what) {
                let mut g = rights::grant_of_preset(&p);
                if let Some(b) = before {
                    if keeping.iter().any(|k| k == "decrypt") {
                        g.decrypt = b.decrypt.clone();
                    }
                    if keeping.iter().any(|k| k == "os") {
                        g.os = b.os;
                    }
                }
                put(g)
            } else if sys.role_in_db(db, what).is_some() {
                let mut g = held().unwrap_or_else(bare);
                let mut roles = g.held_roles().to_vec();
                if !roles.contains(what) {
                    roles.push(what.clone());
                }
                g.set_roles(roles);
                put(g)
            } else {
                return Err(say_unknown(what));
            }
        }
        Stmt::Revoke { what, .. } => {
            let Some(b) = before else { return Err(not_held(what)) };
            if rights::preset(what).is_some() {
                if b.preset() != what.as_str() {
                    return Err(not_held(what));
                }
                Planned { method: "DELETE", after: None }
            } else {
                if !b.held_roles().iter().any(|r| r == what) {
                    return Err(not_held(what));
                }
                let mut g = b.made_explicit();
                g.set_roles(b.held_roles().iter().filter(|r| *r != what).cloned().collect());
                put(g)
            }
        }
        Stmt::GrantRights { rights: r, file, .. } => {
            if !names.has(file) {
                return Err(say_unknown(file));
            }
            let mut g = held().unwrap_or_else(bare);
            let e = g.files.entry(file.clone()).or_insert(Rights::NONE);
            *e = Rights(e.0 | r.0);
            put(g)
        }
        Stmt::RevokeRights { rights: r, file, .. } => {
            if !names.has(file) {
                return Err(say_unknown(file));
            }
            let Some(mut g) = held() else { return Err(not_held(file)) };
            if g.defaults().0 != Rights::NONE {
                // a preset reaches every file: taking one right on one file away would have to name every other file (X3)
                let lost: Vec<String> = names.files.iter().filter(|f| *f != file).map(|f| format!("every right on {}", f)).collect();
                return Err(too_wide(&lost));
            }
            let Some(cur) = g.files.get(file).copied() else { return Err(not_held(file)) };
            if cur.0 & r.0 == 0 {
                return Err(not_held(file));
            }
            g.files.insert(file.clone(), Rights(cur.0 & !r.0));
            put(g)
        }
        Stmt::GrantEvery { rights: r, .. } => {
            let mut g = held().unwrap_or_else(bare);
            let (df, dp) = g.defaults();
            g.set_defaults(Rights(df.0 | r.0), dp);
            put(g)
        }
    })
}

fn sentence_parts(stmt: &crate::say::Stmt) -> (&str, &str) {
    use crate::say::Stmt;
    match stmt {
        Stmt::Grant { db, user, .. } | Stmt::Revoke { db, user, .. } | Stmt::GrantRights { db, user, .. } | Stmt::RevokeRights { db, user, .. } | Stmt::GrantEvery { db, user, .. } => (user, db),
    }
}

/// authz-b1 B12: `grant admin PRIV[, PRIV] to NAME`, `revoke admin PRIV from NAME`, `grant full_admin to NAME`: two steps with the digest, as
/// the rights sentences; a sentence that changes admin privileges needs `admin_grants_admin` (the door of `say` is `grants_admin`).
fn say_admin(ctx: &mut Ctx, st: &crate::say::AdminStmt, text: &str, apply: bool, b: &Json, step: &Option<Json>) -> ApiResult<Response> {
    use auth::AdminSet;
    let id = ctx.ident()?;
    let (actor, me) = (actor_of(id), id.user.name.clone());
    let Some(target) = ctx.api.sys.user(&st.user)?.filter(|u| u.state != auth::State::Removed) else { return Err(say_unknown(&st.user)) };
    let named = match &st.preset {
        Some(p) => AdminSet::preset(p).unwrap_or(AdminSet::NONE),
        None => AdminSet::from_names(st.names.iter().map(String::as_str)).map_err(|bad| ApiError::new(422, "admin.privilege_unknown", format!("{} is not an admin privilege.", bad)))?,
    };
    let old = target.admin_privileges;
    if !st.grant && named.iter().all(|p| !old.has(p)) {
        return Err(not_held(&st.user));
    }
    let new = named.iter().fold(old, |a, p| if st.grant { a.with(p) } else { a.without(p) });
    if !new.is_empty() && target.service {
        return Err(ApiError::new(422, "admin.service_user", format!("{} is a service user, and a service user never holds an admin privilege. Choose a person.", st.user)));
    }
    if st.user == me && !old.gained_by(new).is_empty() {
        return Err(crate::users::self_widening());
    }
    if !old.gained_by(new).is_empty() {
        crate::stepup::puppet(ctx, &st.user)?;
    }
    let mut after = target.clone();
    after.admin_privileges = new;
    after.admin = !new.is_empty();
    if new.is_empty() {
        after.admin_hash = None;
    }
    let refused = ctx.api.sys.guard_last_holder(&target, &after);
    let path = format!("/api/v1/system/users/{}/admin-privileges", st.user);
    let request = jx::obj(vec![("method", jx::s("PUT")), ("path", jx::s(&path)), ("body", jx::obj(vec![("privileges", jx::arr_s(new.names()))]))]);
    let digest = crypto::to_hex(&crypto::hash(format!("{}\n{}", crate::adminprivs::etag(&target), request.to_text()).as_bytes())[..16]);
    let mut members = vec![
        ("say".to_string(), jx::s(text)),
        ("request".to_string(), request),
        ("digest".to_string(), jx::s(&digest)),
        ("gained".to_string(), jx::arr_s(old.gained_by(new).names())),
        ("lost".to_string(), jx::arr_s(new.gained_by(old).names())),
        ("preset_after".to_string(), jx::s(new.preset_name())),
    ];
    if refused.is_err() {
        members.push(("would_refuse".to_string(), jx::s(auth::LAST_HOLDER)));
    }
    if !apply {
        return Ok(Response::new(200).json(Json::Obj(members).to_text()));
    }
    if b.str("digest") != Some(digest.as_str()) {
        return Err(ApiError::new(409, "rights.preview_stale", "The preview no longer matches what is stored, or no digest was sent. Preview the sentence again and send the digest it gives.").with("digest", jx::s(&digest)));
    }
    refused.map_err(crate::users::user_fail)?;
    let gives = !old.gained_by(new).is_empty();
    if gives {
        crate::stepup::require(ctx, step)?;
    }
    ctx.api.sys.set_admin_privileges(&st.user, new, &actor, &ctx.client, "say", None).map_err(crate::users::user_fail)?;
    if gives {
        crate::stepup::notify_wide(ctx, &st.user, "an admin privilege");
    }
    if me != st.user {
        let _ = ctx.api.sys.credential_notice(&st.user, "admin privileges changed", &me);
    }
    members.push(("applied".to_string(), Json::Bool(true)));
    Ok(Response::new(200).json(Json::Obj(members).to_text()))
}

/// authz-b2 B2-2: `grant db_admin on DB to NAME` / `revoke db_admin on DB from NAME`: the same request as the db-admin route, in the
/// two steps of the other sentences.  A give needs the step-up (a body member), the privilege `admin_grants_admin`, and is never to oneself.
#[allow(clippy::too_many_arguments)]
fn say_db_admin(ctx: &mut Ctx, give: bool, db: &str, user: &str, text: &str, apply: bool, b: &Json, step: &Option<Json>) -> ApiResult<Response> {
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let id = ctx.ident()?;
    let (actor, me) = (actor_of(id), id.user.name.clone());
    let Some(target) = ctx.api.sys.user(user)?.filter(|u| u.state != auth::State::Removed) else { return Err(say_unknown(user)) };
    if ctx.api.dbs.get(db)?.is_none() {
        return Err(say_unknown(db));
    }
    if give && target.service {
        return Err(ApiError::new(422, "admin.service_user", "A service user never administers a database. Choose a person."));
    }
    if !give && !target.db_admin.contains(db) {
        return Err(not_held(user));
    }
    if give && user == me {
        return Err(ApiError::new(403, "rights.self", "You may not give yourself db_admin. Someone else gives it.").with("role", jx::s("db_admin")));
    }
    if give {
        crate::stepup::puppet(ctx, user)?;
    }
    let path = format!("/api/v1/system/users/{}/db-admin/{}", user, db);
    let request = jx::obj(vec![("method", jx::s(if give { "PUT" } else { "DELETE" })), ("path", jx::s(&path))]);
    let held: Vec<&str> = target.db_admin.iter().map(|s| s.as_str()).collect();
    let digest = crypto::to_hex(&crypto::hash(format!("dbadmin\n{}\n{}\n{}", held.join(","), request.to_text(), text).as_bytes())[..16]);
    let mut members = vec![("say".to_string(), jx::s(text)), ("request".to_string(), request), ("digest".to_string(), jx::s(&digest))];
    if !apply {
        return Ok(Response::new(200).json(Json::Obj(members).to_text()));
    }
    if b.str("digest") != Some(digest.as_str()) {
        return Err(ApiError::new(409, "rights.preview_stale", "The preview no longer matches what is stored, or no digest was sent. Preview the sentence again and send the digest it gives.").with("digest", jx::s(&digest)));
    }
    if give {
        crate::stepup::require(ctx, step)?;
    }
    let changed = ctx.api.sys.set_db_admin(user, db, give, &actor, &ctx.client).map_err(ApiError::internal)?;
    if give && changed {
        crate::stepup::notify_wide(ctx, user, &format!("db_admin on {}", db));
    }
    members.push(("applied".to_string(), Json::Bool(true)));
    Ok(Response::new(200).json(Json::Obj(members).to_text()))
}

/// `POST /system/rights/say`: `{"say": "grant read_only on main to pat"}` answers the preview of the request the sentence becomes, with a
/// `digest`; the same body with `"apply": true` and that `digest` makes the change (409 `rights.preview_stale` when anything has moved).
pub fn say(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let (b, step) = crate::stepup::take(ctx.json_body()?);
    let text = match b.get("say") {
        Some(Json::Str(s)) => s.clone(),
        _ => return Err(ApiError::bad("Send the sentence as {\"say\": \"...\"}.").with("field", jx::s("say"))),
    };
    let apply = match b.get("apply") {
        None => false,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The apply member is true or false.").with("field", jx::s("apply"))),
    };
    // authz-b1 B12, C22: the admin-privilege sentences ask admin_grants_admin ALONE, a rights sentence grants_admin (decided before the
    // sentence is read further, so a person without it learns nothing of the sentence's words)
    let admin_sentence = crate::say::parse_admin(&text);
    let asks = if matches!(admin_sentence, Ok(Some(_))) { auth::AdminPrivilege::AdminGrantsAdmin } else { auth::AdminPrivilege::GrantsAdmin };
    // (the administrator of a database passes a rights sentence at the door; the statement's own database is judged below, R7)
    let by_db_admin = asks == auth::AdminPrivilege::GrantsAdmin && ctx.ident()?.db_admin_any() && !ctx.ident()?.holds(auth::AdminNeed::One(asks));
    if !by_db_admin {
        ctx.ident()?.require_privilege(auth::AdminNeed::One(asks), "")?;
    }
    if let Some((give, db, user)) = crate::say::parse_db_admin(&text) {
        return say_db_admin(ctx, give, &db, &user, &text, apply, &b, &step);
    }
    if let Some(st) = admin_sentence.map_err(|e| match e {
        crate::say::SayError::Invalid(m) => ApiError::new(422, "rights.say_invalid", m),
        crate::say::SayError::Unknown(w) => say_unknown(&w),
    })? {
        return say_admin(ctx, &st, &text, apply, &b, &step);
    }
    let stmt = crate::say::parse(&text).map_err(|e| match e {
        crate::say::SayError::Invalid(m) => ApiError::new(422, "rights.say_invalid", m),
        crate::say::SayError::Unknown(w) => say_unknown(&w),
    })?;
    let (user, db) = sentence_parts(&stmt);
    let (user, db) = (user.to_string(), db.to_string());
    let Some(u) = ctx.api.sys.user(&user)?.filter(|u| u.state != auth::State::Removed) else { return Err(say_unknown(&user)) };
    if ctx.api.dbs.get(&db)?.is_none() {
        return Err(say_unknown(&db));
    }
    let names = Names::of(ctx.api, &db);
    let before = u.grants.get(&db);
    let planned = plan(ctx, &stmt, before, &db, &names)?;
    if let Some(g) = &planned.after {
        ctx.api.sys.check_grant_roles(g, &db).map_err(refuse)?;
        rights::check_defaults(g).map_err(refuse)?;
    }
    let (preview, d) = grant_preview(ctx.api, &user, &db, before, planned.after.as_ref(), &names);
    // R7: the administrator of a database may say only statements whose database (parsed) is theirs; the door let them in for any
    if !ctx.ident()?.holds(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin)) && !ctx.ident()?.db_admin_of(&db) {
        return Err(ApiError::from(auth::authz::Denied::privilege(auth::AdminNeed::One(auth::AdminPrivilege::GrantsAdmin))));
    }
    let (self_widened, wide) = grant_privilege_gate(ctx, &u, &db, before, planned.after.as_ref().unwrap_or(&Grant::new(Level::User)), &d)?;
    let revoking = matches!(stmt, crate::say::Stmt::Revoke { .. } | crate::say::Stmt::RevokeRights { .. });
    if !revoking && !d.nothing_lost() {
        return Err(grant_narrows(&d));
    }
    let dbh = ctx.api.dbs.get(&db).ok().flatten();
    let path = format!("/api/v1/system/users/{}/grants/{}", user, db);
    let request = jx::obj(vec![("method", jx::s(planned.method)), ("path", jx::s(&path)), ("body", planned.after.as_ref().map_or(Json::Null, |g| grant_json(dbh.as_deref(), g)))]);
    let digest = {
        let basis = format!("{}\n{}\n{}\n{}", rights::grant_etag(before), request.to_text(), d.gained_json().to_text(), d.lost_json().to_text());
        crypto::to_hex(&crypto::hash(basis.as_bytes())[..16])
    };
    let mut members = vec![("say".to_string(), jx::s(&text)), ("request".to_string(), request), ("digest".to_string(), jx::s(&digest))];
    if let Json::Obj(m) = preview {
        members.extend(m);
    }
    if !apply {
        return Ok(Response::new(200).json(Json::Obj(members).to_text()));
    }
    if b.str("digest") != Some(digest.as_str()) {
        return Err(ApiError::new(409, "rights.preview_stale", "The preview no longer matches what is stored, or no digest was sent. Preview the sentence again and send the digest it gives.").with("digest", jx::s(&digest)));
    }
    if wide {
        crate::stepup::require(ctx, &step)?;
    }
    ctx.api.sys.set_grant_marked(&user, &db, planned.after.clone(), &actor, &|n| names.is_program(n), Some(&text), self_widened).map_err(|m| ApiError::new(422, "grant.invalid", m))?;
    if wide {
        crate::stepup::notify_wide(ctx, &user, &format!("a wide right in {}", db));
    }
    if self_widened {
        note_self_widened(ctx, "a sentence");
    }
    members.push(("applied".to_string(), Json::Bool(true)));
    Ok(Response::new(200).json(Json::Obj(members).to_text()))
}
