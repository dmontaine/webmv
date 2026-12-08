// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! CORS (oauth-design.md 7): none as delivered.  A browser app on another origin cannot call WebMV until an elevated administrator
//! lists its exact origin in `cors_origins` (no wildcard, no `null`).  Then, for those origins only, the API (`/api/v1/dbs/...`), the
//! agent door (`/mcp`), `/oauth/token`, `/oauth/revoke` and the metadata documents answer with the CORS headers and `Vary: Origin`
//! (not `/oauth/device_authorization`: a browser app has no use for the device flow).  Never `Access-Control-Allow-Credentials`,
//! and a cross-origin request that carries a cookie is refused.  A documented loosening, off as delivered.

use crate::err::ApiError;
use crate::{Api, COOKIE};
use http::{Request, Response};
use text::json::{self, Json};

const ALLOW_HEADERS: &str = "Authorization, Content-Type, If-Match, If-None-Match, Idempotency-Key, MCP-Protocol-Version, Mcp-Session-Id, MCP-Method, Mcp-Name";
const EXPOSE_HEADERS: &str = "ETag, Link, Location, Retry-After, RateLimit, RateLimit-Policy, X-Request-Id, WWW-Authenticate";
const ALLOW_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";

/// The origins an administrator listed (empty as delivered).
pub(crate) fn origins(api: &Api) -> Vec<String> {
    match json::parse(&api.sys.system_value("cors_origins").to_text()) {
        Ok(Json::Arr(a)) => a.into_iter().filter_map(|x| if let Json::Str(s) = x { Some(s) } else { None }).collect(),
        _ => Vec::new(),
    }
}

/// Whether the request's own origin is the one it is sent to: the public URL, or the authority of its `Host`.
fn same_origin(api: &Api, origin: &str, req: &Request) -> bool {
    if origin == crate::oauth::public_url(api) {
        return true;
    }
    let authority = origin.split_once("://").map_or(origin, |x| x.1);
    req.header("host") == Some(authority)
}

/// The paths of the routes that answer CORS.
pub(crate) fn eligible(path: &str) -> bool {
    path == "/api/v1/dbs" || path.starts_with("/api/v1/dbs/") || path == "/mcp" || path == "/oauth/token" || path == "/oauth/revoke" || path == "/.well-known/oauth-authorization-server" || path.starts_with("/.well-known/oauth-protected-resource/")
}

/// Whether the browser's `Origin` of this request is one an administrator listed.
pub(crate) fn allows(api: &Api, req: &Request) -> bool {
    req.header("origin").is_some_and(|o| origins(api).iter().any(|x| x == o))
}

/// The answer to a request before it is routed: a preflight from a listed origin, or the refusal of a cross-origin request that
/// carries the session cookie.  None for everything else.
pub(crate) fn early(api: &Api, req: &Request) -> Option<Response> {
    let origin = req.header("origin")?;
    let list = origins(api);
    if eligible(&req.path) && req.method == "OPTIONS" && req.header("access-control-request-method").is_some() && list.iter().any(|x| x == origin) && !req.path.starts_with("/oauth/device") {
        return Some(Response::new(204).header("Access-Control-Allow-Origin", origin).header("Access-Control-Allow-Methods", ALLOW_METHODS).header("Access-Control-Allow-Headers", ALLOW_HEADERS).header("Access-Control-Max-Age", "600").header("Vary", "Origin"));
    }
    // a cross-origin request that carries the session cookie is refused on every route, CORS or not
    if let Err(d) = auth::authz::decide(&auth::authz::Subject::at_door(auth::authz::Door::Api), auth::authz::Privilege::CorsCookie, &auth::authz::Object::db("").cross_cookie(cross_cookie(api, req)), &auth::authz::NoFacts) {
        return Some(ApiError::from(d).into_response().header("Vary", "Origin"));
    }
    None
}

/// A request from another origin that carries the session cookie.
fn cross_cookie(api: &Api, req: &Request) -> bool {
    let Some(origin) = req.header("origin") else { return false };
    let cookie = req.header("cookie").is_some_and(|c| c.split(';').any(|p| p.trim().starts_with(&format!("{}=", COOKIE))));
    cookie && !same_origin(api, origin, req)
}

/// Adds the CORS headers to an answer: `Vary: Origin` on every answer of an eligible route while origins are listed, and the allow
/// and expose headers when the request's origin is listed.  Never credentials.
pub(crate) fn decorate(api: &Api, req: &Request, mut resp: Response) -> Response {
    if !eligible(&req.path) || origins(api).is_empty() || cross_cookie(api, req) {
        return resp;
    }
    if !resp.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("vary") && v.contains("Origin")) {
        resp = resp.header("Vary", "Origin");
    }
    if let Some(o) = req.header("origin") {
        if origins(api).iter().any(|x| x == o) && !resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("access-control-allow-origin")) {
            resp = resp.header("Access-Control-Allow-Origin", o).header("Access-Control-Expose-Headers", EXPOSE_HEADERS);
        }
    }
    resp
}
