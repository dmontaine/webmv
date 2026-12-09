// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The API twin of `wmv oauth` (interface step V4): `/api/v1/system/oauth/clients` and `/authorizations` for an administrator in
//! admin mode, and a person's own `/api/v1/system/session/authorizations` (the session only - never a token, so a leaked app token
//! cannot list or end the person's other sign-ins).

use crate::err::{ApiError, ApiResult};
use crate::users::actor_of;
use crate::Ctx;
use auth::jx::{self, Get};
use auth::oauth::{Authorization, Client, ClientPatch, ClientSpec};
use http::Response;
use text::json::Json;

fn client_error(e: String) -> ApiError {
    if e.starts_with("There is no client") {
        ApiError::new(404, "oauth.client_not_found", e)
    } else if e.starts_with("There is a client called") {
        ApiError::new(409, "oauth.client_exists", e)
    } else {
        ApiError::new(422, "oauth.client_invalid", e)
    }
}

/// An optional member that is a list of texts.
fn list_member(b: &Json, k: &str) -> ApiResult<Option<Vec<String>>> {
    match b.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Arr(a)) => {
            let mut out = Vec::new();
            for x in a {
                match x {
                    Json::Str(s) => out.push(s.clone()),
                    _ => return Err(ApiError::bad(format!("{} must be a list of texts. Send it that way.", k)).with("field", jx::s(k))),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(ApiError::bad(format!("{} must be a list of texts. Send it that way.", k)).with("field", jx::s(k))),
    }
}

fn bool_member(b: &Json, k: &str) -> ApiResult<Option<bool>> {
    match b.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(ApiError::bad(format!("{} must be true or false.", k)).with("field", jx::s(k))),
    }
}

/// Refuses a member the route does not know: a typed word is never silently ignored.
fn only_members(b: &Json, known: &[&str]) -> ApiResult<()> {
    if let Json::Obj(m) = b {
        if let Some((k, _)) = m.iter().find(|(k, _)| !known.contains(&k.as_str())) {
            return Err(ApiError::bad(format!("The member {} is not one of: {}. Send only those.", k, known.join(", "))).with("field", jx::s(k)));
        }
    }
    Ok(())
}

fn authentication_of(b: &Json) -> ApiResult<bool> {
    match b.str("authentication") {
        Some("none") => Ok(false),
        Some("secret") => Ok(true),
        _ => Err(ApiError::bad("The authentication is none (a public app) or secret (a server-side application). Send one of those.").with("field", jx::s("authentication"))),
    }
}

const MEMBERS: [&str; 10] = ["name", "authentication", "flows", "redirect_uris", "allow_localhost", "databases", "audiences", "scopes", "device_scopes", "people"];

/// The words a registration of a public client with the device flow answers with.
pub(crate) const DEVICE_WARNING: &str = "Anyone can start a device sign-in with this client's id; people must only enter codes they started themselves.";

fn client_body(c: &Client, secret: Option<&str>, warnings: Vec<&str>) -> Json {
    let mut j = c.public_json();
    if let Json::Obj(m) = &mut j {
        if let Some(s) = secret {
            m.push(("client_secret".to_string(), jx::s(s)));
        }
        m.push(("warnings".to_string(), jx::arr_s(warnings)));
    }
    j
}

/// `POST /system/oauth/clients`: registers a client.  A secret client's secret is in the answer, once.
pub fn create_client(ctx: &mut Ctx) -> ApiResult<Response> {
    // authz-b1 W4: an OAuth client is a door through which data leaves: admin_grants_admin as well
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let b = ctx.json_body()?;
    only_members(&b, &MEMBERS)?;
    let name = crate::req_str(&b, "name")?.to_string();
    let spec = ClientSpec {
        name,
        secret: authentication_of(&b)?,
        flows: list_member(&b, "flows")?.unwrap_or_default(),
        redirects: list_member(&b, "redirect_uris")?.unwrap_or_default(),
        allow_localhost: bool_member(&b, "allow_localhost")?.unwrap_or(false),
        dbs: list_member(&b, "databases")?.unwrap_or_default(),
        audiences: list_member(&b, "audiences")?.unwrap_or_else(|| vec!["api".to_string()]),
        scopes: list_member(&b, "scopes")?.unwrap_or_default(),
        device_scopes: list_member(&b, "device_scopes")?.unwrap_or_default(),
        people: list_member(&b, "people")?.unwrap_or_default(),
    };
    let me = actor_of(ctx.ident()?);
    let (c, secret) = ctx.api.sys.oauth_client_add(&spec, &me, &ctx.client).map_err(client_error)?;
    let mut warnings = Vec::new();
    if !c.has_secret && c.allows_flow("device") {
        warnings.push(DEVICE_WARNING);
    }
    if c.allow_localhost {
        warnings.push("allow_localhost accepts http://localhost, a name that can be re-pointed; 127.0.0.1 is the tighter choice.");
    }
    Ok(Response::new(201).header("Location", &format!("/api/v1/system/oauth/clients/{}", c.id)).json(client_body(&c, secret.as_deref(), warnings).to_text()))
}

/// `GET /system/oauth/clients`: every client (never a secret or its hash).
pub fn list_clients(ctx: &mut Ctx) -> ApiResult<Response> {
    let all: Vec<Json> = ctx.api.sys.oauth_clients()?.iter().map(|c| c.public_json()).collect();
    crate::paging::respond_list(ctx, all)
}

fn find_client(ctx: &Ctx) -> ApiResult<Client> {
    let n = ctx.param("name").to_string();
    ctx.api.sys.oauth_client(&n)?.ok_or_else(|| ApiError::new(404, "oauth.client_not_found", format!("There is no client {}. GET /api/v1/system/oauth/clients lists them.", n)))
}

/// `GET /system/oauth/clients/{name}`.
pub fn get_client(ctx: &mut Ctx) -> ApiResult<Response> {
    let c = find_client(ctx)?;
    Ok(Response::new(200).json(c.public_json().to_text()))
}

/// `PATCH /system/oauth/clients/{name}`: changes the properties sent; `disabled` disables or enables it.
pub fn update_client(ctx: &mut Ctx) -> ApiResult<Response> {
    // authz-b1 W4: as creating one
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let b = ctx.json_body()?;
    only_members(&b, &["flows", "redirect_uris", "allow_localhost", "databases", "audiences", "scopes", "device_scopes", "people", "disabled"])?;
    let c = find_client(ctx)?;
    let me = actor_of(ctx.ident()?);
    let patch = ClientPatch {
        flows: list_member(&b, "flows")?,
        redirects: list_member(&b, "redirect_uris")?,
        allow_localhost: bool_member(&b, "allow_localhost")?,
        dbs: list_member(&b, "databases")?,
        audiences: list_member(&b, "audiences")?,
        scopes: list_member(&b, "scopes")?,
        device_scopes: list_member(&b, "device_scopes")?,
        people: list_member(&b, "people")?,
    };
    let any = patch.flows.is_some() || patch.redirects.is_some() || patch.allow_localhost.is_some() || patch.dbs.is_some() || patch.audiences.is_some() || patch.scopes.is_some() || patch.device_scopes.is_some() || patch.people.is_some();
    let disabled = bool_member(&b, "disabled")?;
    let mut now = c;
    if any {
        now = ctx.api.sys.oauth_client_update(&now.id, &patch, &me, &ctx.client).map_err(client_error)?;
    }
    if let Some(d) = disabled {
        now = ctx.api.sys.oauth_client_set_disabled(&now.id, d, &me, &ctx.client).map_err(client_error)?;
    }
    Ok(Response::new(200).json(now.public_json().to_text()))
}

/// `DELETE /system/oauth/clients/{name}`: removes the client and every authorization of it.
pub fn delete_client(ctx: &mut Ctx) -> ApiResult<Response> {
    let c = find_client(ctx)?;
    let me = actor_of(ctx.ident()?);
    ctx.api.sys.oauth_client_remove(&c.id, &me, &ctx.client).map_err(client_error)?;
    Ok(Response::new(204))
}

/// `POST /system/oauth/clients/{name}/rotate-secret`: a new secret, shown once; the old one ends at once or after `overlap_hours` (72 at most).
pub fn rotate_secret(ctx: &mut Ctx) -> ApiResult<Response> {
    // authz-b1 C25 b: a new secret is a way into the data, as creating a client is: settings_admin (the door) and admin_grants_admin
    ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    let b = ctx.json_body_or_empty()?;
    only_members(&b, &["overlap_hours"])?;
    let overlap = match b.get("overlap_hours") {
        None | Some(Json::Null) => 0,
        Some(Json::Num(n)) => n.parse::<u64>().map_err(|_| ApiError::bad("The overlap is a whole number of hours from 0 to 72. Send one.").with("field", jx::s("overlap_hours")))?,
        Some(_) => return Err(ApiError::bad("The overlap is a whole number of hours from 0 to 72. Send one.").with("field", jx::s("overlap_hours"))),
    };
    let c = find_client(ctx)?;
    let me = actor_of(ctx.ident()?);
    let (c, secret) = ctx.api.sys.oauth_client_rotate_secret(&c.id, overlap, &me, &ctx.client).map_err(client_error)?;
    Ok(Response::new(200).json(client_body(&c, Some(&secret), Vec::new()).to_text()))
}

fn authorization_row(ctx: &Ctx, a: &Authorization) -> Json {
    let name = ctx.api.sys.oauth_client_by_id(&a.client).ok().flatten().map(|c| c.name).unwrap_or_default();
    a.public_json(&name)
}

/// `GET /system/oauth/authorizations?client_id=&user=`: what people have given apps (an administrator's view).
pub fn list_authorizations(ctx: &mut Ctx) -> ApiResult<Response> {
    let client = ctx.req.query_param("client_id");
    let user = ctx.req.query_param("user");
    let all: Vec<Json> = ctx.api.sys.oauth_authorizations()?.iter().filter(|a| client.as_deref().is_none_or(|c| a.client == c) && user.as_deref().is_none_or(|u| a.user == u)).map(|a| authorization_row(ctx, a)).collect();
    crate::paging::respond_list(ctx, all)
}

/// `DELETE /system/oauth/authorizations/{id}`: ends one authorization (`revoked_why: admin`).
pub fn revoke_authorization(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.param("id").to_string();
    let Some(a) = ctx.api.sys.oauth_authorization(&id)? else {
        return Err(ApiError::new(404, "oauth.authorization_not_found", "There is no such authorization. GET /api/v1/system/oauth/authorizations lists them."));
    };
    let me = actor_of(ctx.ident()?);
    ctx.api.sys.oauth_revoke(&a.id, "admin", &me, &ctx.client, false)?;
    Ok(Response::new(204))
}

/// `DELETE /system/oauth/authorizations?client_id=` or `?user=`: ends every live authorization of a client or of a person.
pub fn revoke_authorizations(ctx: &mut Ctx) -> ApiResult<Response> {
    let client = ctx.req.query_param("client_id");
    let user = ctx.req.query_param("user");
    if client.is_none() && user.is_none() {
        return Err(ApiError::bad("Name whose authorizations to end: client_id=... or user=.... To end one, DELETE it by its id."));
    }
    let me = actor_of(ctx.ident()?);
    let mut n = 0u64;
    for a in ctx.api.sys.oauth_authorizations()? {
        if !a.revoked() && client.as_deref().is_none_or(|c| a.client == c) && user.as_deref().is_none_or(|u| a.user == u) && ctx.api.sys.oauth_revoke(&a.id, "admin", &me, &ctx.client, false)? {
            n += 1;
        }
    }
    Ok(Response::new(200).json(jx::obj(vec![("revoked", jx::n(n))]).to_text()))
}

/// `GET /system/session/authorizations`: the signed-in person's own authorizations.
pub fn my_authorizations(ctx: &mut Ctx) -> ApiResult<Response> {
    let me = ctx.ident()?.user.name.clone();
    let all: Vec<Json> = ctx.api.sys.oauth_authorizations()?.iter().filter(|a| a.user == me && !a.revoked()).map(|a| authorization_row(ctx, a)).collect();
    crate::paging::respond_list(ctx, all)
}

/// `DELETE /system/session/authorizations/{id}`: the person ends an app's sign-in (`revoked_why: person`).
pub fn revoke_my_authorization(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.param("id").to_string();
    let me = ctx.ident()?.user.name.clone();
    match ctx.api.sys.oauth_authorization(&id)? {
        Some(a) if a.user == me && !a.revoked() => {
            ctx.api.sys.oauth_revoke(&a.id, "person", &me, &ctx.client, false)?;
            Ok(Response::new(204))
        }
        _ => Err(ApiError::new(404, "oauth.authorization_not_found", "There is no such authorization of yours. GET /api/v1/system/session/authorizations lists them.")),
    }
}
