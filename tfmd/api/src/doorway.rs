// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The doorway of the API (interface step V3, section 13): the root document that links every entry point, the public version and
//! readiness, and `whoami` for any credential.

use crate::err::{ApiError, ApiResult};
use crate::Ctx;
use auth::jx;
use http::{timefmt, Response};
use text::json::Json;

/// The build's version (the one `GET /version` and the OpenAPI's `info.version` say).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `GET /api/v1/`: a link to each entry point; a link with a `{name}` in it is a template, every other link resolves as it stands.
pub fn root(_ctx: &mut Ctx) -> ApiResult<Response> {
    let links = jx::obj(vec![
        ("self", jx::s("/api/v1/")),
        ("whoami", jx::s("/api/v1/whoami")),
        ("version", jx::s("/api/v1/version")),
        ("problems", jx::s("/api/v1/problems")),
        ("openapi", jx::s("/api/v1/openapi.json")),
        ("dbs", jx::s("/api/v1/dbs")),
        ("files", jx::s("/api/v1/dbs/{db}/files")),
        ("mcp", jx::s("/mcp")),
        ("llms", jx::s("/llms.txt")),
        ("health", jx::s("/health")),
        ("ready", jx::s("/health/ready")),
    ]);
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s("WebMV")), ("version", jx::s(VERSION)), ("api", jx::s("v1")), ("links", links)]).to_text()))
}

/// `GET /api/v1/version`: public.
pub fn version(_ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s("WebMV")), ("version", jx::s(VERSION)), ("api", jx::s("v1"))]).to_text()))
}

/// `GET /health/ready`: 200 when the server answers requests, 503 while it starts, is held for maintenance or shuts down.
pub fn ready(ctx: &mut Ctx) -> ApiResult<Response> {
    if ctx.api.is_ready() {
        Ok(Response::new(200).json(jx::obj(vec![("status", jx::s("ready"))]).to_text()))
    } else {
        Ok(Response::new(503).header("Retry-After", "5").json(jx::obj(vec![("status", jx::s("not_ready"))]).to_text()))
    }
}

/// `GET /api/v1/whoami`: flat - `user`, `kind` (`token` | `session`), `db`, `role`, `scopes`, `rights`, `expires_at`, `gates`, `quotas`.
pub fn whoami(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let api = ctx.api;
    let kind = if id.token.is_some() { "token" } else { "session" };
    // The database the answer is about: a token's own, or the one a session names.
    let db: Option<String> = match &id.token {
        Some(t) => Some(t.db.clone()),
        None => ctx.req.query_param("db").filter(|d| !d.is_empty()),
    };
    let principal = db.as_deref().and_then(|d| api.sys.principal(&id.user, d, id.token.as_ref(), id.elevated()));
    if let (None, Some(d), None) = (&principal, &db, &id.token) {
        if !id.user.admin {
            return Err(ApiError::new(404, "db.not_found", format!("There is no database {} that you may use.", d)));
        }
    }
    let role = match (&principal, &id.token) {
        (_, Some(t)) => jx::s(t.role.name()),
        (Some(p), None) => jx::s(p.role_name()),
        (None, None) if id.user.admin => jx::s("admin"),
        _ => Json::Null,
    };
    let scopes: Vec<String> = match &id.token {
        Some(t) => t.scopes.clone(),
        // a session has no token scopes: `rights` says what it may do
        None => Vec::new(),
    };
    // rights: what the role may do in the database, narrowed to the token's scopes
    let rights: Vec<&str> = match &principal {
        Some(_) => {
            // (both roles have every right before the grant narrows it: said as `Rights::ALL`)
            let all = auth::Rights::ALL.names();
            all.into_iter().filter(|r| id.token.is_none() || scopes.iter().any(|s| s == r)).collect()
        }
        None => Vec::new(),
    };
    let expires_at = match &id.token {
        Some(t) if t.expires > 0 => jx::s(&timefmt::iso8601(t.expires)),
        Some(_) => Json::Null,
        None => jx::s(&timefmt::iso8601(id.session.created_ms + api.sessions.absolute_ms())),
    };
    let (api_enabled, ai_enabled) = match &db {
        Some(d) => (api.sys.api_enabled(d), api.sys.ai_enabled(d)),
        None => {
            let names = api.dbs.names();
            (names.iter().any(|d| api.sys.api_enabled(d)), names.iter().any(|d| api.sys.ai_enabled(d)))
        }
    };
    let gates = jx::obj(vec![("api", jx::b(id.user.api)), ("api_enabled", jx::b(api_enabled)), ("ai", jx::b(id.user.ai)), ("ai_enabled", jx::b(ai_enabled))]);
    let quotas = jx::obj(vec![
        ("requests_per_minute", jx::n(api.cfg.api_per_min as u64)),
        ("page_size_max", jx::n(crate::paging::MAX_PAGE_SIZE as u64)),
        ("batch_items_max", jx::n(limits::TRANSACTION_OPS as u64)),
        ("record_bytes_max", jx::n(api.cfg.max_record as u64)),
    ]);
    let mut body = jx::obj(vec![
        ("user", jx::s(&id.user.name)),
        ("kind", jx::s(kind)),
        ("db", db.as_deref().map_or(Json::Null, jx::s)),
        ("role", role),
        ("scopes", jx::arr_s(scopes.iter().map(|s| s.as_str()))),
        ("rights", jx::arr_s(rights)),
        ("expires_at", expires_at),
        ("gates", gates),
        ("quotas", quotas),
    ]);
    // authz-b1 W12: a session says which admin privileges the person holds (a token answers exactly as before)
    if let (Json::Obj(m), None) = (&mut body, &id.token) {
        m.push(("admin_privileges".to_string(), jx::arr_s(id.user.admin_privileges.names())));
    }
    // authz-b2 C20: the databases the person administers, always shown (an empty list when none), a token's caller too
    if let Json::Obj(m) = &mut body {
        m.push(("db_admin".to_string(), jx::arr_s(id.user.db_admin.iter().map(|s| s.as_str()))));
    }
    // an app's token also says what it is for: its audience, its client and its authorization
    if let (Json::Obj(m), Some(t)) = (&mut body, &id.token) {
        m.extend(crate::oauth::whoami_members(t).into_iter().map(|(k, v)| (k.to_string(), v)));
    }
    Ok(Response::new(200).json(body.to_text()))
}
