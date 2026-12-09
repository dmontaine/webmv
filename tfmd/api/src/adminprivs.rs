// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The admin privileges of a person (authz-b1 B9): `GET` and `PUT /system/users/{name}/admin-privileges`.  The door map gives both
//! `admin_grants_admin` (in admin mode, no token).  A PUT replaces the whole set, needs `If-Match` (428 without, 412 when stale),
//! answers `?preview=true` with what would be gained and lost and stores nothing, and is refused by B11 (nobody gives themself a
//! privilege they lack) and by the last-holder guard (B13, W8: 409 `admin.last_holder`, nothing stored).

use crate::err::{ApiError, ApiResult};
use crate::users::{actor_of, existing, self_widening, user_fail};
use crate::Ctx;
use auth::jx::{self, Get};
use auth::{AdminSet, User};
use http::Response;
use text::json::Json;

/// The tag of a person's admin set (the target's record only: the guard never relies on it, W13).
pub(crate) fn etag(u: &User) -> String {
    auth::rights::etag_of(format!("admin-privileges|{}|{}", u.name, u.admin_privileges.names().join(",")).as_bytes())
}

fn shown(u: &User) -> Json {
    jx::obj(vec![("user", jx::s(&u.name)), ("privileges", jx::arr_s(u.admin_privileges.names())), ("preset", jx::s(u.admin_privileges.preset_name()))])
}

/// `GET /system/users/{name}/admin-privileges`: the set, the preset it equals (`custom`, or `none`), and its ETag.
pub fn get(ctx: &mut Ctx) -> ApiResult<Response> {
    let u = existing(ctx, ctx.param("name"))?;
    Ok(Response::new(200).header("ETag", &etag(&u)).json(shown(&u).to_text()))
}

fn names_of(b: &Json) -> ApiResult<AdminSet> {
    let Some(list) = b.arr("privileges") else {
        return Err(ApiError::bad("Send {\"privileges\": [...]}: the whole set, a list of admin privilege names.").with("field", jx::s("privileges")));
    };
    let mut names = Vec::new();
    for x in list {
        match x {
            Json::Str(s) => names.push(s.as_str()),
            _ => return Err(ApiError::bad("The privileges are a list of names, as text.").with("field", jx::s("privileges"))),
        }
    }
    AdminSet::from_names(names).map_err(|bad| ApiError::new(422, "admin.privilege_unknown", format!("{} is not an admin privilege. Name one of: {}.", bad, auth::AdminPrivilege::ALL.map(|p| p.name()).join(", "))))
}

/// `PUT /system/users/{name}/admin-privileges`: `{"privileges": [...]}`.
pub fn put(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let (actor, me) = (actor_of(id), id.user.name.clone());
    let name = ctx.param("name").to_string();
    let target = existing(ctx, &name)?;
    let b = ctx.json_body()?;
    let (b, step) = crate::stepup::take(b);
    let new = names_of(&b)?;
    let preview = match ctx.req.query_param("preview").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(ApiError::bad("The preview is true or false. Send ?preview=true to see what a change does without making it.")),
    };
    if !new.is_empty() && target.service {
        return Err(ApiError::new(422, "admin.service_user", format!("{} is a service user, and a service user never holds an admin privilege. Choose a person.", name)));
    }
    // If-Match: required to store (428), checked when sent (412); a preview needs none (C5)
    let sent: Option<Vec<String>> = ctx.req.header("if-match").map(|v| v.split(',').map(|t| t.trim().trim_start_matches("W/").to_string()).filter(|t| !t.is_empty()).collect());
    match sent {
        None if !preview => return Err(ApiError::new(428, "precondition.required", "Changing admin privileges needs If-Match with the ETag of the person's admin privileges. Read them first (GET) and send the etag.")),
        Some(tags) if !tags.iter().any(|t| t == "*" || *t == etag(&target)) => return Err(ApiError::new(412, "precondition.failed", "The record changed since you read it. Read it again and repeat the change.")),
        _ => {}
    }
    let old = target.admin_privileges;
    // B11: nobody gives themself a privilege they lack (by any door but the local command line)
    if name == me && !old.gained_by(new).is_empty() {
        return Err(self_widening());
    }
    if !old.gained_by(new).is_empty() {
        crate::stepup::puppet(ctx, &name)?;
    }
    // the guard (B13, W8): asked now, and again under the store's lock when the change is made
    let mut after = target.clone();
    after.admin_privileges = new;
    after.admin = !new.is_empty();
    if new.is_empty() {
        after.admin_hash = None;
    }
    let refused = ctx.api.sys.guard_last_holder(&target, &after);
    if preview {
        let mut m = vec![
            ("gained", jx::arr_s(old.gained_by(new).names())),
            ("lost", jx::arr_s(new.gained_by(old).names())),
            ("preset_after", jx::s(new.preset_name())),
        ];
        if refused.is_err() {
            m.push(("would_refuse", jx::s(auth::LAST_HOLDER)));
        }
        return Ok(Response::new(200).json(jx::obj(m).to_text()));
    }
    refused.map_err(user_fail)?;
    // D2-15, R2 b: giving an admin privilege through the web needs a fresh second-factor code (a change that only takes away needs none)
    let gives = !old.gained_by(new).is_empty();
    if gives {
        crate::stepup::require(ctx, &step)?;
    }
    ctx.api.sys.set_admin_privileges(&name, new, &actor, &ctx.client, "api", None).map_err(user_fail)?;
    if gives {
        crate::stepup::notify_wide(ctx, &name, "an admin privilege");
    }
    // W17: told to the person, when another person changed it
    if me != name && (!old.is_empty() || !new.is_empty()) {
        let _ = ctx.api.sys.credential_notice(&name, "admin privileges changed", &me);
    }
    let u = existing(ctx, &name)?;
    Ok(Response::new(200).header("ETag", &etag(&u)).json(shown(&u).to_text()))
}
