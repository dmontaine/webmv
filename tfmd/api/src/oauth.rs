// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Signing in for apps (interface step V4, `oauth-design.md`): the endpoints outside `/api/v1` (`/oauth/authorize`, `/oauth/token`,
//! `/oauth/device_authorization`, `/oauth/revoke`, `/device`, the `/.well-known` metadata), and what the rest of the API asks of an
//! OAuth access token (`gate_of`: its audience, its database, the gates, the person's current standing).
//!
//! Off as delivered: while `oauth_enabled` is false every path here is a plain 404 and an app's token is refused with
//! `403 permission.denied`, `reason: "gate"`, `gate: "oauth_enabled"`.  Every URL WebMV puts in a document, a redirect or a page is built
//! from `public_url`, never from `Host` or `X-Forwarded-*`.

use crate::err::ApiError;
use crate::Api;
use crate::facts::Facts;
use auth::authz::{decide, Object, Privilege, Subject};
use auth::jx;
use auth::{State, Token, User};
use http::{Request, Response};
use text::json::Json;

/// Whether `path` is one this module answers.
pub(crate) fn owns(path: &str) -> bool {
    path.starts_with("/oauth/") || path == "/device" || path == "/device/signin" || path.starts_with("/.well-known/")
}

/// A database name as a resource names it: letters, digits, `_` and `-` (the plainer form - a dot is never part of a resource address).
pub(crate) fn legal_db(n: &str) -> bool {
    auth::valid_name(n) && !n.contains('.')
}

/// The answer to a method a path does not take.
pub(crate) fn method_not_allowed(allow: &str) -> Response {
    ApiError::new(405, "route.method_not_allowed", "This path does not answer that method. The Allow header lists the methods it does answer.").header("Allow", allow).into_response()
}

/// True while signing in for apps is on.
pub(crate) fn enabled(api: &Api) -> bool {
    api.sys.system_value("oauth_enabled").as_bool().unwrap_or(false)
}

/// The issuer: the configured `public_url` (empty when none is set).
pub(crate) fn public_url(api: &Api) -> String {
    api.sys.system_value("public_url").to_text()
}

fn no_such_path() -> Response {
    ApiError::new(404, "route.not_found", "There is no such path. The API is under /api/v1; GET /api/v1/openapi.json lists every route.").into_response()
}

/// Answers a request for one of this module's paths.
pub(crate) fn serve(api: &Api, req: &Request, req_id: &str) -> Response {
    if !enabled(api) {
        return no_such_path();
    }
    let issuer = public_url(api);
    if issuer.is_empty() {
        // cannot happen (turning it on needs the address), but nothing is ever built from the Host header
        return no_such_path();
    }
    let addr = crate::client_addr(req);
    match req.path.as_str() {
        "/oauth/authorize" => crate::oauth_flow::authorize(api, req, req_id),
        "/oauth/signin" => crate::oauth_flow::signin(api, req, req_id, &addr),
        "/oauth/consent" => crate::oauth_flow::consent(api, req, req_id, &addr),
        "/oauth/token" => crate::oauth_token::token(api, req, req_id, &addr),
        "/oauth/revoke" => crate::oauth_token::revoke(api, req, req_id, &addr),
        "/oauth/device_authorization" => crate::oauth_device::authorization(api, req, req_id, &addr),
        "/device" => crate::oauth_device::device_page(api, req, req_id, &addr),
        "/device/signin" => crate::oauth_device::device_signin(api, req, req_id, &addr),
        "/.well-known/oauth-authorization-server" => metadata(req, &issuer),
        p if p.starts_with("/.well-known/oauth-protected-resource/") => resource_metadata(req, &issuer, &p["/.well-known/oauth-protected-resource".len()..]),
        _ => no_such_path(),
    }
}

fn only_get(req: &Request) -> Option<Response> {
    if req.method != "GET" && req.method != "HEAD" {
        return Some(ApiError::new(405, "route.method_not_allowed", "This path answers GET only. Use GET.").header("Allow", "GET, HEAD").into_response());
    }
    None
}

/// RFC 8414: the authorization server's own document.
fn metadata(req: &Request, issuer: &str) -> Response {
    if let Some(r) = only_get(req) {
        return r;
    }
    let u = |p: &str| jx::s(&format!("{}{}", issuer, p));
    let doc = jx::obj(vec![
        ("issuer", jx::s(issuer)),
        ("authorization_endpoint", u("/oauth/authorize")),
        ("token_endpoint", u("/oauth/token")),
        ("revocation_endpoint", u("/oauth/revoke")),
        ("device_authorization_endpoint", u("/oauth/device_authorization")),
        ("response_types_supported", jx::arr_s(["code"])),
        ("grant_types_supported", jx::arr_s(["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"])),
        ("code_challenge_methods_supported", jx::arr_s(["S256"])),
        ("token_endpoint_auth_methods_supported", jx::arr_s(["none", "client_secret_basic", "client_secret_post"])),
        ("revocation_endpoint_auth_methods_supported", jx::arr_s(["none", "client_secret_basic", "client_secret_post"])),
        ("authorization_response_iss_parameter_supported", jx::b(true)),
        ("scopes_supported", jx::arr_s(auth::SCOPES)),
    ]);
    Response::new(200).json(doc.to_text())
}

/// RFC 9728, path-inserted: `/.well-known/oauth-protected-resource/mcp` and `/.well-known/oauth-protected-resource/api/v1/dbs/{db}`.
/// Built from the path alone, so the same document answers for a database that does not exist (a name cannot be probed); a `{db}`
/// that could never be a database name is 404.
fn resource_metadata(req: &Request, issuer: &str, resource_path: &str) -> Response {
    if let Some(r) = only_get(req) {
        return r;
    }
    let ok = resource_path == "/mcp" || resource_path.strip_prefix("/api/v1/dbs/").is_some_and(legal_db);
    if !ok {
        return no_such_path();
    }
    let doc = jx::obj(vec![
        ("resource", jx::s(&format!("{}{}", issuer, resource_path))),
        ("authorization_servers", jx::arr_s([issuer])),
        ("scopes_supported", jx::arr_s(auth::SCOPES)),
        ("bearer_methods_supported", jx::arr_s(["header"])),
    ]);
    Response::new(200).json(doc.to_text())
}

/// The `WWW-Authenticate` challenge of a `401` on an app-facing resource (`/mcp`, `/api/v1/dbs/{db}/...`): it names the resource's
/// metadata document and asks for `read`.  None for other paths, and while OAuth is off (there is no document to point at).
pub(crate) fn challenge(api: &Api, path: &str) -> Option<String> {
    if !enabled(api) {
        return None;
    }
    let issuer = public_url(api);
    if issuer.is_empty() {
        return None;
    }
    let res = if path == "/mcp" {
        "/mcp".to_string()
    } else {
        let rest = path.strip_prefix("/api/v1/dbs/")?;
        let db = rest.split('/').next().filter(|d| legal_db(d))?;
        format!("/api/v1/dbs/{}", db)
    };
    Some(format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource{}\", scope=\"read\"", issuer, res))
}

/// Which door a request knocked at: the API (`/api/v1/...`) or the agent door (`/mcp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    Api,
    Mcp,
}

/// What an OAuth access token needs of a request, checked at every request (design 5 and 10): the answer is the problem to give, or
/// Ok.  `route_db` is the `{db}` the route names (None for a route that names none), `route_id` its id.  `internal_mcp` is true for
/// the request the MCP server makes for an `mcp` token's own tool call.
///
/// The order is credential, gates, audience, then the rest (the route's own checks follow): a gate is a 403 and never a 401, so a
/// client does not loop through sign-in again.
pub(crate) fn gate_of(api: &Api, t: &Token, u: &User, door: Door, route_db: Option<&str>, route_id: &str, path: &str, internal_mcp: bool) -> Result<Vec<String>, ApiError> {
    let Some(o) = &t.oauth else { return Ok(t.scopes.clone()) };
    let invalid = |why: String| {
        let mut e = ApiError::new(401, "auth.token_invalid", why);
        e = e.header("WWW-Authenticate", &challenge(api, path).unwrap_or_else(|| "Bearer".to_string()));
        e
    };
    // the authorization: it must exist, not be revoked or past its absolute end
    let now = Api::now();
    let a = match api.sys.oauth_authorization(&o.authorization) {
        Ok(Some(a)) if !a.revoked() && a.expires_at > now => a,
        Ok(_) => return Err(invalid("This sign-in was ended or has run out. Sign the app in again.".to_string())),
        Err(e) => return Err(ApiError::internal(e)),
    };
    // a person removed: nothing to stand on
    if u.state == State::Removed {
        return Err(invalid("The person is removed. Sign the app in as someone else.".to_string()));
    }
    // the gates, each a 403 naming the switch (`oauth.gate`: oauth_enabled, the client, the person's administrator lock - the automatic
    // lock-out after wrong passwords touches NOTHING - api, api_enabled, for the agent door ai and ai_enabled, and the person's role)
    let facts = Facts::new(api);
    let subject = Subject::request(if door == Door::Mcp { auth::authz::Door::Mcp } else { auth::authz::Door::Api }, u, Some(t), false);
    decide(&subject, Privilege::OauthGate, &Object::db(&t.db).client(&a.client), &facts)?;
    // and a lowered ceiling: the token's scopes are those it was given, no more than the client may have now (the client the gate read)
    let scopes: Vec<String> = match facts.take_client() {
        Some(client) => t.scopes.iter().filter(|s| client.scopes.iter().any(|c| c == *s)).cloned().collect(),
        None => Vec::new(),
    };
    // the audience: an `mcp` token never works on the API and an `api` token never on the agent door; the database is the token's own;
    // under /system only whoami
    let wrong = |what: &str| invalid(format!("This token's audience is {} for database {}: it does not work {}.", o.audience, t.db, what));
    match door {
        Door::Mcp => {
            if o.audience != "mcp" {
                return Err(wrong("on the agent door (/mcp)"));
            }
        }
        Door::Api => {
            // whoami is how an app learns its audience and the database that was picked: open to a token of either audience
            if o.audience != "api" && !internal_mcp && route_id != "whoami" {
                return Err(wrong("on the API (/api/v1)"));
            }
            match route_db {
                Some(d) if d != t.db => return Err(wrong(&format!("in database {}", d))),
                Some(_) => {}
                None => {
                    if !matches!(route_id, "whoami" | "listDatabases") {
                        return Err(wrong("on this route: outside its database only whoami is open"));
                    }
                }
            }
        }
    }
    Ok(scopes)
}

/// The members of `whoami` an OAuth token adds: `audience`, `client_id` and `authorization`.
pub(crate) fn whoami_members(t: &Token) -> Vec<(&'static str, Json)> {
    match &t.oauth {
        Some(o) => vec![("audience", jx::s(&o.audience)), ("client_id", jx::s(&o.client)), ("authorization", jx::s(&o.authorization))],
        None => Vec::new(),
    }
}
