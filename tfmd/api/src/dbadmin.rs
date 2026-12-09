// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The administrator of one database (authz-b2 B2-2, B2-3, R1, R11): `GET /system/users/{name}/db-admin`,
//! `PUT` / `DELETE /system/users/{name}/db-admin/{db}`.  A person who administers a database manages its people and its settings
//! (tightening only) and its operations, never the server's; the idea is SQL Server's `db_owner` and PostgreSQL's database owner,
//! without the owner's power to grant itself anything.  Giving it needs `admin_grants_admin`, an `If-Match`, the person's name typed
//! and a step-up code.

use crate::err::{ApiError, ApiResult};
use crate::users::{actor_of, existing};
use crate::{stepup, Ctx};
use auth::jx;
use http::Response;
use text::json::Json;

/// The person's db-admin state: the sorted databases, `ready` (an admin password set AND a second factor enrolled, C16) and the ETag.
fn state_of(u: &auth::User) -> (Json, String) {
    let names: Vec<&str> = u.db_admin.iter().map(|s| s.as_str()).collect();
    let etag = auth::rights::etag_of(format!("dbadmin:{}", names.join(",")).as_bytes());
    (jx::obj(vec![("user", jx::s(&u.name)), ("databases", jx::arr_s(names)), ("ready", jx::b(u.admin_hash.is_some() && u.totp.is_some()))]), etag)
}

fn tags(ctx: &Ctx) -> Option<Vec<String>> {
    ctx.req.header("if-match").map(|v| v.split(',').map(|t| t.trim().trim_start_matches("W/").to_string()).filter(|t| !t.is_empty()).collect())
}

/// `GET /system/users/{name}/db-admin`: `{user, databases, ready}` with its ETag.
pub fn get_db_admin(ctx: &mut Ctx) -> ApiResult<Response> {
    let u = existing(ctx, ctx.param("name"))?;
    let (body, etag) = state_of(&u);
    Ok(Response::new(200).header("ETag", &etag).json(body.to_text()))
}

fn db_must_exist(ctx: &Ctx, db: &str) -> ApiResult<()> {
    if ctx.api.dbs.get(db)?.is_none() {
        return Err(ApiError::new(404, "db.not_found", format!("There is no database {}.", db)).with("db", jx::s(db)));
    }
    Ok(())
}

/// The If-Match of these routes is REQUIRED: 428 without, 412 when stale.
fn precondition(ctx: &Ctx, current: &str) -> ApiResult<()> {
    match tags(ctx) {
        None => Err(ApiError::new(428, "precondition.required", "Giving or taking db_admin needs If-Match with the ETag of the person's db-admin state. GET /system/users/NAME/db-admin gives it.")),
        Some(t) if !t.iter().any(|x| x == "*" || x == current) => Err(ApiError::new(412, "precondition.failed", "The record changed since you read it. Read it again and repeat the change.")),
        Some(_) => Ok(()),
    }
}

/// `PUT /system/users/{name}/db-admin/{db}`: give.  Idempotent (a person who holds it already: 200, unchanged, no entry) - and still needs
/// the step-up, being a give request (C6).
pub fn put_db_admin(ctx: &mut Ctx) -> ApiResult<Response> {
    let (name, db) = (ctx.param("name").to_string(), ctx.param("db").to_string());
    let id = ctx.ident()?;
    let (me, actor) = (id.user.name.clone(), actor_of(id));
    let u = existing(ctx, &name)?;
    db_must_exist(ctx, &db)?;
    precondition(ctx, &state_of(&u).1)?;
    let b = ctx.json_body_or_empty()?;
    let (b, step) = stepup::take(b);
    let confirm = match auth::jx::Get::get(&b, "confirm_name") {
        None => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(_) => return Err(ApiError::bad("The confirm_name member is the person's name, as text.").with("field", jx::s("confirm_name"))),
    };
    if u.service {
        return Err(ApiError::new(422, "admin.service_user", "A service user never administers a database. Choose a person."));
    }
    // 403 reason privilege is the door's (admin_grants_admin); then the person themself, always (B11)
    if name == me {
        return Err(ApiError::new(403, "rights.self", "You may not give yourself db_admin. Someone else gives it.").with("role", jx::s("db_admin")));
    }
    crate::stepup::puppet(ctx, &name)?;
    if confirm.as_deref() != Some(name.as_str()) {
        return Err(ApiError::new(422, "rights.confirm", format!("This gives {} the administration of {}. Send confirm_name with the person's name ({}) to make it.", name, db, name)).with("role", jx::s("db_admin")));
    }
    stepup::require(ctx, &step)?;
    let changed = ctx.api.sys.set_db_admin(&name, &db, true, &actor, &ctx.client).map_err(ApiError::internal)?;
    if changed {
        stepup::notify_wide(ctx, &name, &format!("db_admin on {}", db));
    }
    let u = existing(ctx, &name)?;
    let (body, etag) = state_of(&u);
    Ok(Response::new(200).header("ETag", &etag).json(body.to_text()))
}

/// `DELETE /system/users/{name}/db-admin/{db}`: take.  A person who does not hold it: 404 `db_admin.not_held`.  Needs neither the typed name
/// nor the step-up (taking away is never wide).
pub fn delete_db_admin(ctx: &mut Ctx) -> ApiResult<Response> {
    let (name, db) = (ctx.param("name").to_string(), ctx.param("db").to_string());
    let actor = actor_of(ctx.ident()?);
    let u = existing(ctx, &name)?;
    precondition(ctx, &state_of(&u).1)?;
    if !u.db_admin.contains(&db) {
        return Err(ApiError::new(404, "db_admin.not_held", format!("{} does not administer {}.", name, db)).with("user", jx::s(&name)).with("db", jx::s(&db)));
    }
    ctx.api.sys.set_db_admin(&name, &db, false, &actor, &ctx.client).map_err(ApiError::internal)?;
    let u = existing(ctx, &name)?;
    let (body, etag) = state_of(&u);
    Ok(Response::new(200).header("ETag", &etag).json(body.to_text()))
}
