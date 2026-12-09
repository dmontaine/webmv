// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Users, their roles and grants (for the console's administration pages). Administration is for
//! a person holding the admin role while their session is in admin mode; the routes' access rule
//! has already checked that when a handler here runs. Every change is an audit entry in the
//! system database's journal, naming the person and "elevated".

use crate::err::{ApiError, ApiResult};
use crate::{req_str, Ctx, Ident};
use auth::jx::{self, Get};
use auth::{AdminNeed, AdminPrivilege, AdminSet, Grant, ModelError};
use http::Response;
use text::json::Json;

/// Who the audit trail names for what this request does.
pub(crate) fn actor_of(id: &Ident) -> String {
    match &id.token {
        Some(t) => format!("token {} ({})", t.id, id.user.name),
        None if id.elevated() => format!("{} (elevated)", id.user.name),
        None => id.user.name.clone(),
    }
}

/// A user as the API shows it: the user's own record (`User::public_json`) with each grant's encrypted fields by NAME (the
/// stored grant holds positions; the catalog of the grant's database names them).
fn user_json(ctx: &Ctx, u: &auth::User) -> Json {
    let mut j = u.public_json();
    if let Json::Obj(members) = &mut j {
        for (k, v) in members.iter_mut() {
            if k == "grants" {
                *v = Json::Obj(u.grants.iter().map(|(d, g)| (d.clone(), grant_json(ctx.api.dbs.get(d).ok().flatten().as_deref(), g))).collect());
            }
        }
    }
    j
}

/// A grant as the API shows it: `{role, files: {FILE: [rights]}, decrypt: {FILE: [field names]}, os}`.
pub(crate) fn grant_json(dbh: Option<&crate::DbHandle>, g: &Grant) -> Json {
    let mut j = grant_json_plain(dbh, g);
    // the defaults and the roles, when the grant carries them (a grant stored before authz-a carries none, and is shown as it was)
    if let Json::Obj(m) = &mut j {
        m.extend(g.extra_members());
        // a grant a door wrote (it carries both defaults) always shows its roles, `[]` when it holds none (X1, X2)
        if g.stored_defaults().0.is_some() && !m.iter().any(|(k, _)| k == "roles") {
            m.push(("roles".into(), Json::Arr(vec![])));
        }
    }
    j
}

/// A grant in today's shape, with no member added by authz-a: what an old-shape PUT answers (C45 7).
pub(crate) fn grant_json_plain(dbh: Option<&crate::DbHandle>, g: &Grant) -> Json {
    let files = Json::Obj(g.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect());
    let decrypt = Json::Obj(
        g.decrypt
            .iter()
            .map(|(f, v)| (f.clone(), Json::Arr(v.iter().map(|n| jx::s(&dbh.and_then(|h| field_name(h, f, *n)).unwrap_or_else(|| format!("F{}", n)))).collect())))
            .collect(),
    );
    jx::obj(vec![("role", jx::s(g.own_level().name())), ("files", files), ("decrypt", decrypt), ("os", jx::b(g.os))])
}

pub fn list_users(ctx: &mut Ctx) -> ApiResult<Response> {
    let out: Vec<Json> = ctx.api.sys.users()?.iter().map(|u| user_json(ctx, u)).collect();
    crate::paging::respond_list(ctx, out)
}

/// The admin role asked for in a body: `"role": "admin" | "none"`, or the older `"admin": true | false` (not both).
fn wants_admin(b: &Json) -> ApiResult<bool> {
    match (b.get("role"), b.get("admin")) {
        (Some(_), Some(_)) => Err(ApiError::new(422, "user.invalid", "Send either role or admin, not both. Use role: admin or none.")),
        (Some(Json::Str(r)), None) if r == "admin" => Ok(true),
        (Some(Json::Str(r)), None) if r == "none" => Ok(false),
        (Some(_), None) => Err(ApiError::new(422, "user.invalid", "The role is \"admin\" or \"none\". The roles in a database (developer, user) are set with a grant.").with("field", jx::s("role"))),
        (None, Some(Json::Bool(a))) => Ok(*a),
        (None, Some(_)) => Err(ApiError::new(422, "user.invalid", "The admin member is true or false. Send one of those.").with("field", jx::s("admin"))),
        (None, None) => Ok(false),
    }
}

pub fn create_user(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let actor = actor_of(id);
    let (b, step) = crate::stepup::take(ctx.json_body()?);
    let name = req_str(&b, "name")?;
    let admin = wants_admin(&b)?;
    // authz-b1 W6, W7: giving the admin role at creation is giving admin privileges; decided before anything is written
    if admin {
        id.require_privilege(AdminNeed::One(AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    if b.boolean("service") == Some(true) {
        // A service user: no password, no sign-in; an owning person; tokens only.
        if b.str("password").is_some() || admin || b.boolean("must_change") == Some(true) {
            return Err(ApiError::new(422, "user.invalid", "A service user has no password, never holds the admin role and never signs in. Leave those out."));
        }
        let owner = b.str("owner").ok_or_else(|| ApiError::new(422, "user.invalid", "A service user needs an owner, the person who answers for it. Send the owner's name as \"owner\".").with("field", jx::s("owner")))?;
        let u = ctx.api.sys.add_service_user(name, b.str("display").unwrap_or(""), owner, &actor).map_err(|m| ApiError::new(422, "user.invalid", m))?;
        return Ok(Response::new(201).json(jx::obj(vec![("user", user_json(ctx, &u))]).to_text()));
    }
    if b.str("owner").is_some() {
        return Err(ApiError::new(422, "user.invalid", "The owner is for a service user. Send \"service\": true with it, or leave it out.").with("field", jx::s("owner")));
    }
    let (pw, generated) = match b.str("password") {
        Some(p) => (p.to_string(), false),
        None => (ctx.api.sys.generate_password(), true),
    };
    // authz-b2 R2 b: the admin role through the web also takes a fresh second-factor code (after the body is judged, before the write)
    if admin {
        crate::stepup::require(ctx, &step)?;
    }
    let u = ctx.api.sys.add_user_door(name, b.str("display").unwrap_or(""), &pw, admin, generated || b.boolean("must_change").unwrap_or(false), &actor, "api").map_err(|m| ApiError::new(422, "user.invalid", m))?;
    if admin {
        crate::stepup::notify_wide(ctx, name, "the admin role");
    }
    let mut items = vec![("user", user_json(ctx, &u))];
    if generated {
        items.push(("one_time_password", jx::s(&pw)));
        items.push(("note", jx::s("Shown only now. The user must change it at the first sign-in.")));
        items.push(("note_code", jx::s("note.one_time_password")));
        items.push(("note_params", jx::obj(vec![])));
    }
    Ok(Response::new(201).json(jx::obj(items).to_text()))
}

/// `PATCH /system/session/preferences`: the signed-in person's own language and locale (`null` or an empty
/// text clears one: the studio then follows the browser).  Any role; a cookie session only.
pub fn set_preferences(ctx: &mut Ctx) -> ApiResult<Response> {
    let name = ctx.ident()?.user.name.clone();
    let b = ctx.json_body()?;
    let pick = |k: &str| -> ApiResult<Option<Option<String>>> {
        match b.get(k) {
            None => Ok(None),
            Some(Json::Null) => Ok(Some(None)),
            Some(Json::Str(s)) if s.is_empty() => Ok(Some(None)),
            Some(Json::Str(s)) if auth::valid_tag(s) => Ok(Some(Some(s.clone()))),
            Some(Json::Str(_)) => Err(ApiError::new(422, "preferences.invalid", format!("The {} must be a language tag such as en or fr-CA. Send a tag, or null to follow the browser.", k)).with("field", jx::s(k))),
            Some(_) => Err(ApiError::bad(format!("The {} must be a string or null. Send a tag, or null to follow the browser.", k)).with("field", jx::s(k))),
        }
    };
    let (language, locale) = (pick("language")?, pick("locale")?);
    if language.is_none() && locale.is_none() {
        return Err(ApiError::bad("Nothing to change. Send language, locale or both."));
    }
    let u = ctx.api.sys.set_preferences(&name, language, locale, &name, &ctx.client).map_err(|m| ApiError::new(422, "preferences.invalid", m))?;
    let body = jx::obj(vec![("language", u.language.as_deref().map_or(Json::Null, jx::s)), ("locale", u.locale.as_deref().map_or(Json::Null, jx::s))]);
    Ok(Response::new(200).json(body.to_text()))
}

pub(crate) fn existing(ctx: &Ctx, name: &str) -> ApiResult<auth::User> {
    ctx.api.sys.user(name)?.filter(|u| u.state != auth::State::Removed).ok_or_else(|| ApiError::new(404, "user.not_found", format!("There is no user {}. Name an existing user.", name)).with("user", jx::s(name)))
}

/// Locks or unlocks, resets the password, switches AI access, gives or takes the admin role,
/// forgets the admin password: any of them in one request.
pub fn update_user(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let me = ctx.ident()?.user.name.clone();
    let name = ctx.param("name").to_string();
    let (b, step) = crate::stepup::take(ctx.json_body()?);
    // authz-b1 C22: the door asks any privilege; a body whose only member is `role` needs admin_grants_admin ALONE, any other member
    // needs users_admin (and the member's own privilege below)
    // (a `role` that is null counts as no role member, C25 f)
    let only_role = matches!(&b, Json::Obj(m) if !m.is_empty() && m.iter().all(|(k, v)| k == "role" && !matches!(v, Json::Null)));
    if !only_role {
        ctx.ident()?.require_privilege(AdminNeed::One(AdminPrivilege::UsersAdmin), "")?;
    }
    let target = existing(ctx, &name)?;
    // authz-b1 W6, W7, B10, B11: every privilege the body needs is decided, and the last-holder guard asked, BEFORE anything is written
    let want_role = match b.get("role") {
        None | Some(Json::Null) => None,
        Some(Json::Str(t)) if t == "admin" || t == "none" => Some(t == "admin"),
        Some(_) => return Err(ApiError::new(422, "user.invalid", "The role is \"admin\" or \"none\". The roles in a database (developer, user) are set with a grant.").with("field", jx::s("role"))),
    };
    let privileged = target.is_privileged();
    let credential_act = b.boolean("locked").is_some() || b.boolean("ai").is_some() || b.boolean("api").is_some() || b.boolean("reset_admin_password") == Some(true) || b.boolean("reset_totp") == Some(true) || b.boolean("reset_password") == Some(true) || b.str("password").is_some();
    if want_role.is_some() || (privileged && credential_act) {
        ctx.ident()?.require_privilege(AdminNeed::One(AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    // B11: nobody gives themself a privilege they lack
    if want_role == Some(true) && name == me && !target.admin_privileges.is_full() {
        return Err(self_widening());
    }
    if want_role == Some(true) && !target.admin_privileges.is_full() {
        crate::stepup::puppet(ctx, &name)?;
    }
    {
        let mut after = target.clone();
        if b.boolean("locked") == Some(true) {
            after.state = auth::State::Locked;
        }
        match want_role {
            Some(false) => {
                after.admin_privileges = AdminSet::NONE;
                after.admin = false;
                after.admin_hash = None;
            }
            Some(true) => {
                after.admin_privileges = AdminSet::FULL;
                after.admin = true;
            }
            None => {}
        }
        if b.boolean("reset_admin_password") == Some(true) {
            after.admin_hash = None;
        }
        if b.boolean("reset_totp") == Some(true) {
            after.totp = None;
        }
        ctx.api.sys.guard_last_holder(&target, &after).map_err(user_fail)?;
    }
    let sys = &ctx.api.sys;
    let mut shown = None;
    let fail = user_fail;
    // authz-b1 W7, C25 i: EVERY member is validated before any is applied, so a refused body stores nothing
    {
        if let Some(v) = b.get("owner") {
            let Json::Str(o) = v else { return Err(ApiError::new(422, "user.invalid", "The owner is the name of a person. Send a name.").with("field", jx::s("owner"))) };
            if sys.user(o).map_err(ApiError::internal)?.is_none_or(|u| u.state == auth::State::Removed) {
                return Err(ApiError::new(422, "user.invalid", format!("There is no user {}. Name an existing person as the owner.", o)).with("field", jx::s("owner")));
            }
        }
        if want_role == Some(true) && target.service {
            return Err(ApiError::new(422, "user.invalid", format!("{} is a service user, and a service user never holds the admin role. Choose a person.", name)));
        }
        let will_admin = want_role.unwrap_or(target.admin);
        if b.boolean("reset_admin_password") == Some(true) && !will_admin {
            return Err(ApiError::new(422, "user.invalid", format!("{} does not hold the admin role. Give it the admin role first.", name)));
        }
        if b.boolean("reset_totp") == Some(true) && target.totp.is_none() {
            return Err(ApiError::new(422, "user.invalid", format!("{} has no second factor to reset.", name)));
        }
        if let Some(p) = b.str("password") {
            sys.check_password(&name, p).map_err(fail)?;
        }
    }
    // authz-b2 R2 b: giving the admin role through the web needs a fresh second-factor code, checked last (a refused body spends none)
    let gives_admin = want_role == Some(true) && !target.admin_privileges.is_full();
    if gives_admin {
        crate::stepup::require(ctx, &step)?;
    }
    // Handing a service user to another owner comes first, so one request may hand it over and unlock it.
    if let Some(v) = b.get("owner") {
        let Json::Str(o) = v else { return Err(ApiError::new(422, "user.invalid", "The owner is the name of a person. Send a name.").with("field", jx::s("owner"))) };
        sys.set_owner(&name, o, &actor, &ctx.client).map_err(fail)?;
    }
    if let Some(l) = b.boolean("locked") {
        sys.set_locked(&name, l, &actor).map_err(fail)?;
        if l {
            ctx.api.sessions.end_all(Some(&name));
            // The service users this person owns are disabled with them: their tokens stop at once.
            for s in sys.service_users_of(&name).map_err(ApiError::internal)? {
                ctx.api.sessions.end_all(Some(&s));
            }
        }
    }
    if let Some(a) = b.boolean("ai") {
        sys.set_ai(&name, a, &actor).map_err(fail)?;
    }
    if let Some(a) = b.boolean("api") {
        sys.set_api(&name, a, &actor).map_err(fail)?;
    }
    if let Some(admin) = want_role {
        sys.set_admin_role_door(&name, admin, &actor, &ctx.client, "api").map_err(fail)?;
        if gives_admin {
            crate::stepup::notify_wide(ctx, &name, "the admin role");
        }
    }
    if b.boolean("reset_admin_password") == Some(true) {
        sys.reset_admin_password(&name, &actor).map_err(fail)?;
    }
    if b.boolean("reset_totp") == Some(true) {
        sys.reset_totp(&name, &actor).map_err(fail)?;
        // Whoever is signed in under the old second factor signs in again.
        ctx.api.sessions.end_all(Some(&name));
    }
    if b.boolean("reset_password") == Some(true) || b.str("password").is_some() {
        let (pw, generated) = match b.str("password") {
            Some(p) => (p.to_string(), false),
            None => (sys.generate_password(), true),
        };
        sys.set_password(&name, &pw, true, &actor).map_err(fail)?;
        ctx.api.sessions.end_all(Some(&name));
        if generated {
            shown = Some(pw);
        }
    }
    // W17: a credential act by ANOTHER person on a privileged person is told to them at their next sign-in
    if privileged && credential_act && me != name {
        let mut what = Vec::new();
        if b.boolean("locked").is_some() {
            what.push(if b.boolean("locked") == Some(true) { "account locked" } else { "account unlocked" });
        }
        if b.boolean("reset_admin_password") == Some(true) {
            what.push("admin password reset");
        }
        if b.boolean("reset_totp") == Some(true) {
            what.push("second factor reset");
        }
        if b.boolean("reset_password") == Some(true) || b.str("password").is_some() {
            what.push("password reset");
        }
        if b.boolean("ai").is_some() || b.boolean("api").is_some() {
            what.push("ai or api flag changed");
        }
        for w in what {
            let _ = ctx.api.sys.credential_notice(&name, w, &me);
        }
    }
    let u = existing(ctx, &name)?;
    let mut items = vec![("user", user_json(ctx, &u))];
    if let Some(p) = shown {
        items.push(("one_time_password", jx::s(&p)));
    }
    Ok(Response::new(200).json(jx::obj(items).to_text()))
}

/// A refusal of the system store's own words: the last-holder guard is 409 `admin.last_holder`, anything else 422 `user.invalid`.
pub(crate) fn user_fail(m: String) -> ApiError {
    if m.starts_with(auth::LAST_HOLDER) {
        ApiError::new(409, "admin.last_holder", m.trim_start_matches(auth::LAST_HOLDER).trim_start_matches(": ").to_string())
    } else {
        ApiError::new(422, "user.invalid", m)
    }
}

/// B11: nobody gives themself an admin privilege they lack, by any door.
pub(crate) fn self_widening() -> ApiError {
    ApiError::new(403, "rights.self", "You may not give yourself an admin privilege you do not hold. Someone else who holds admin_grants_admin gives it.")
}

pub fn remove_user(ctx: &mut Ctx) -> ApiResult<Response> {
    let actor = actor_of(ctx.ident()?);
    let name = ctx.param("name").to_string();
    let target = existing(ctx, &name)?;
    // authz-b1 W6: removing a privileged person is a credential act on them
    if target.is_privileged() {
        ctx.ident()?.require_privilege(AdminNeed::One(AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    let had = target.admin_privileges;
    ctx.api.sys.remove_user(&name, &actor, &ctx.client).map_err(user_fail)?;
    if !had.is_empty() {
        let _ = ctx.api.sys.audit_privileges_changed(&name, had, AdminSet::NONE, &actor, &ctx.client, "api", None);
    }
    ctx.api.sessions.end_all(Some(&name));
    Ok(Response::new(204))
}

/// A grant or token role refused: the retired names get their own code (`role.retired`, `right.retired`) and a message naming
/// what replaces them.
pub(crate) fn role_error(e: ModelError) -> ApiError {
    match e {
        ModelError::Retired(m) => ApiError::new(422, "role.retired", m),
        ModelError::RetiredRight(m) => ApiError::new(422, "right.retired", m),
        ModelError::Invalid => ApiError::new(422, "grant.invalid", "A grant is a role (developer or user), the files with their rights, the encrypted fields to read in clear, and os. Send it in that form."),
    }
}

/// The position of the field a catalog names for a file, when it has one.
fn field_pos(dbh: &crate::DbHandle, file: &str, name: &str) -> Option<u32> {
    let st = dbh.catalog_state().ok()?;
    st.files.get(file)?.def.as_ref()?.field(name).map(|f| f.pos)
}

/// A grant body with its `decrypt` field NAMES turned into the positions a grant stores.  A name the file has no field for is
/// `field.unknown`; a number is refused (fields are named everywhere).
pub(crate) fn decrypt_by_position(ctx: &Ctx, db: &str, body: &Json) -> ApiResult<Json> {
    let Json::Obj(members) = body else { return Ok(body.clone()) };
    let mut out = Vec::new();
    for (k, v) in members {
        if k != "decrypt" {
            out.push((k.clone(), v.clone()));
            continue;
        }
        let Json::Obj(files) = v else { return Err(role_error(ModelError::Invalid)) };
        let dbh = if files.iter().any(|(_, names)| matches!(names, Json::Arr(a) if !a.is_empty())) { ctx.api.dbs.get(db)? } else { None };
        let mut conv = Vec::new();
        for (file, names) in files {
            let Json::Arr(list) = names else { return Err(role_error(ModelError::Invalid)) };
            let mut nums = Vec::new();
            for n in list {
                let Json::Str(field) = n else {
                    return Err(ApiError::new(422, "grant.invalid", "The encrypted fields to read in clear are named by field name. Send the names as text.").with("file", jx::s(file)));
                };
                let pos = dbh.as_deref().and_then(|h| field_pos(h, file, field)).ok_or_else(|| {
                    ApiError::new(422, "field.unknown", format!("The file {} has no field {}. Name a field of the file.", file, field)).with("file", jx::s(file)).with("field", jx::s(field))
                })?;
                nums.push(jx::n(pos as u64));
            }
            conv.push((file.clone(), Json::Arr(nums)));
        }
        out.push((k.clone(), Json::Obj(conv)));
    }
    Ok(Json::Obj(out))
}

/// The name the catalog gives a field of a file, when it has one (a file nobody defined has none).
pub(crate) fn field_name(dbh: &crate::DbHandle, file: &str, pos: u32) -> Option<String> {
    let st = dbh.catalog_state().ok()?;
    st.files.get(file)?.def.as_ref()?.field_at(pos).map(|f| f.name.clone())
}

/// An encrypted field by name (a field the catalog does not describe is shown as its position, `F3`).
fn field_ref(dbh: Option<&crate::DbHandle>, file: &str, pos: u32) -> Json {
    jx::s(&dbh.and_then(|h| field_name(h, file, pos)).unwrap_or_else(|| format!("F{}", pos)))
}

/// `GET /system/session/access`: what the signed-in person may do and why, from their own record and the
/// databases' settings. It shows the person their own standing; it grants nothing and changes nothing.
pub fn my_access(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let u = &id.user;
    let mut dbs = Vec::new();
    for name in ctx.api.dbs.names() {
        let Some(g) = u.grants.get(&name) else { continue };
        let dbh = ctx.api.dbs.get(&name)?;
        let sys = &ctx.api.sys;
        let files = Json::Obj(g.files.iter().map(|(f, r)| (f.clone(), jx::arr_s(r.names()))).collect());
        let decrypt = Json::Obj(
            g.decrypt
                .iter()
                .map(|(f, v)| (f.clone(), Json::Arr(v.iter().map(|n| field_ref(dbh.as_deref(), f, *n)).collect())))
                .collect(),
        );
        // authz-a: what the person holds (the grant's own part and every named role, merged) and where each right came from
        let names = crate::rights::Names::of(ctx.api, &name);
        let eff = sys.grant_effective(g, &name);
        let (effective, sources, missing) = eff.json(&|n| names.is_program(n), Some(&|n: &str| names.has_file(n)));
        dbs.push(jx::obj(vec![
            ("name", jx::s(&name)),
            ("role", jx::s(eff.level.name())),
            ("files", files),
            ("narrowing", auth::model::narrowing_words(&g.files).map_or(Json::Null, |t| jx::s(&t))),
            ("decrypt", decrypt),
            ("os", jx::b(g.os)),
            ("effective", effective),
            ("sources", sources),
            ("missing", missing),
            ("users_read_raw", jx::b(sys.users_read_raw(&name))),
            ("apps_enabled", jx::b(sys.apps_enabled(&name))),
            ("ai_enabled", jx::b(sys.ai_enabled(&name))),
            ("api_enabled", jx::b(sys.api_enabled(&name))),
        ]));
    }
    let body = jx::obj(vec![
        ("user", jx::s(&u.name)),
        ("display", jx::s(&u.display)),
        ("role", jx::s(if u.admin { "admin" } else { "none" })),
        ("admin_privileges", jx::arr_s(u.admin_privileges.names())),
        ("admin_password_set", jx::b(u.admin_hash.is_some())),
        ("totp_enrolled", jx::b(u.totp.is_some())),
        ("elevated", jx::b(id.elevated())),
        ("expires_at", id.elevated_until.map_or(Json::Null, |t| jx::s(&http::timefmt::iso8601(t)))),
        ("ai", jx::b(u.ai)),
        ("api", jx::b(u.api)),
        ("kind", jx::s(u.kind())),
        ("language", u.language.as_deref().map_or(Json::Null, jx::s)),
        ("locale", u.locale.as_deref().map_or(Json::Null, jx::s)),
        // the locale the SERVER writes this person's reports in (names table S2, L5 (d)): their own when it has a table, else the system's
        ("report_locale", jx::s(&u.locale.as_deref().and_then(|l| locales::resolve(l).ok()).map_or_else(locales::default_tag, |l| l.tag.to_string()))),
        ("last_signin_at", if u.last_signin == 0 { Json::Null } else { jx::s(&http::timefmt::iso8601(u.last_signin)) }),
        ("databases", Json::Arr(dbs)),
    ]);
    Ok(Response::new(200).json(body.to_text()))
}

/// `GET /dbs/{db}/grant-targets`: the files of a database and, for each, its encrypted fields by name - what a
/// grant may narrow or decrypt. An admin has no developer's view of a database they hold no grant in, and the
/// grant form needs these names.  The files are the `items` of the answer, the database its own member.
pub fn grant_targets(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let files: Vec<Json> = dbh
        .files()?
        .iter()
        .map(|f| jx::obj(vec![("name", jx::s(&f.name)), ("encrypted", Json::Arr(f.encrypted.iter().map(|n| field_ref(Some(&dbh), &f.name, *n)).collect()))]))
        .collect();
    let req = crate::paging::page_req(ctx)?;
    let (items, next) = crate::paging::slice(&req, files)?;
    Ok(crate::paging::respond_with(ctx, items, next, vec![("db", jx::s(&dbh.name))]))
}
