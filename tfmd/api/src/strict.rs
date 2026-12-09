// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The one rule for every JSON body: a member the route does not take is REFUSED, naming it, before anything is done.
//!
//! The route declares its members once, in its request schema (the routing table's `request`, which also makes the OpenAPI
//! document); this module reads that declaration and `Api::handle_request` applies it to every request that comes in, so a
//! route added tomorrow is covered the day it is added - and a route with no request schema takes no body members at all.
//! Two kinds of route say their members another way:
//!  - the catalog change's members depend on its `op` (`catalog_members`);
//!  - the settings routes take setting names, which the settings registry checks one by one (`settings.invalid`), and the AI helper's
//!    limits are checked the same way in `ai.invalid`.
//!
//! The MCP route is the JSON-RPC door; `mcp.rs` applies the same rule to its message and its params in its own error form.

use crate::err::{self, ApiError, ApiResult};
use crate::routes::Route;
use auth::jx::{self, Get};
use http::Request;
use text::json::{self, Json};

/// The members of a catalog change, by its `op` (None for an op that is not one: the handler refuses it).
fn catalog_members(op: &str) -> Option<&'static [&'static str]> {
    const FIELD: &[&str] = &[
        "op", "file", "name", "type", "shape", "list", "group", "group_parent", "width", "allowed", "description", "pos", "ref", "computed", "encrypted", "build", "rename", "heading", "pattern", "regex", "required", "unique", "ci", "natural", "sensitive",
        "indexed",
    ];
    Some(match op {
        "create_file" => &["op", "file", "description", "sensitive", "encrypted"],
        "describe_file" => &["op", "file", "description", "id_name", "id_type"],
        "define_column_list" => &["op", "file", "name", "columns", "source"],
        "drop_column_list" => &["op", "file", "name"],
        "define_field" | "alter_field" => FIELD,
        "retype_field" => &["op", "file", "name", "type", "apply"],
        "drop_field" => &["op", "file", "name"],
        "set_checked" => &["op", "file", "field", "checked"],
        "set_natural" => &["op", "file", "field", "natural"],
        "set_currency" => &["op", "file", "field", "currency", "currency_field"],
        "index" => &["op", "file", "field", "on", "build"],
        "build_index" => &["op", "file", "field"],
        "timezone" => &["op", "value"],
        "set_sensitive" => &["op", "file", "sensitive"],
        "encrypt_fields" => &["op", "file", "positions"],
        "rename_id" => &["op", "file", "old", "new"],
        "define_same_key" => &["op", "set", "members"],
        "drop_same_key" => &["op", "set"],
        "drop_same_key_member" => &["op", "set", "member"],
        "reindex_text" => &["op", "file"],
        _ => return None,
    })
}

/// Members a route's handler refuses itself, in its own words and with its own code - because they were renamed (the answer names the new
/// member) or are never allowed there: the rule leaves these to the handler, which refuses them before it does anything.
fn renamed_in_handler(route_id: &str, member: &str) -> bool {
    match route_id {
        "createLock" => member == "wait_ms",
        "putTrust" => matches!(member, "hash" | "paths"),
        "createJob" | "updateJob" => matches!(member, "time_ms" | "retry_wait_secs" | "retry_wait_ms" | "next" | "created"),
        "batch" => member == "ops",
        // a named role holds neither decrypt nor os nor other roles: the handler says so in `role.invalid`
        "createRole" | "createDbRole" | "updateRole" | "updateDbRole" => matches!(member, "decrypt" | "os" | "roles" | "promote"),
        // a file is never made with encrypted fields: the handler says so in `file.invalid` (an administrator names them once the file exists)
        "createFile" => member == "encrypted",
        _ => false,
    }
}

/// The top-level members the route takes in its body; None when its handler checks the members itself (an op it does not know,
/// the settings registry).
pub(crate) fn allowed_members(route: &Route, body: &Json) -> Option<Vec<String>> {
    match route.request {
        None => Some(Vec::new()),
        // (the helper's limits name the member in `ai.invalid`, and the old name `timeout_secs` with its new one)
        Some("SystemSettings") | Some("DbSettings") | Some("AiLimitsPatch") => None,
        // a query tree may be sent bare (the body IS the tree): its own reader refuses what is not a tree (`query.tree`)
        Some("QuerySentenceRequest") if body.get("tree").is_none() => None,
        Some("CatalogChange") => catalog_members(body.get("op").and_then(|o| if let Json::Str(s) = o { Some(s.as_str()) } else { None }).unwrap_or("")).map(|m| m.iter().map(|s| s.to_string()).collect()),
        Some("Check") => {
            // each kind of check has its own members
            let kind = match body.get("kind") {
                Some(Json::Str(k)) => k.as_str(),
                _ => "",
            };
            let name = match kind {
                "project" => "CheckProject",
                "basic" => "CheckBasic",
                "catalog" => "CheckCatalog",
                "report" => "CheckReport",
                _ => return crate::openapi::request_members("Check"),
            };
            crate::openapi::request_members(name)
        }
        Some(name) => Some(crate::openapi::request_members(name).unwrap_or_else(|| panic!("the request schema {} of route {} is not a text schema", name, route.id))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every route that names a request schema names one the rule can read: no route is left open by a name that does not resolve.
    #[test]
    fn every_request_schema_of_the_routing_table_declares_its_members() {
        for r in crate::routes::ROUTES.iter() {
            if let Some(name) = r.request {
                let members = allowed_members(r, &Json::Obj(Vec::new()));
                match name {
                    "SystemSettings" | "DbSettings" | "AiLimitsPatch" | "CatalogChange" | "QuerySentenceRequest" => {}
                    _ => assert!(members.is_some_and(|m| !m.is_empty()), "route {} names the request schema {}, which declares no members", r.id, name),
                }
            }
        }
    }

    /// A route with no request schema takes no member at all, and a catalog change takes the members of its own op.
    #[test]
    fn a_route_without_a_request_takes_none_and_a_catalog_change_takes_its_ops_members() {
        let none = crate::routes::ROUTES.iter().find(|r| r.request.is_none() && r.method == "POST").expect("a POST route without a body");
        assert_eq!(allowed_members(none, &Json::Obj(Vec::new())), Some(Vec::new()));
        let change = crate::routes::ROUTES.iter().find(|r| r.id == "changeCatalog").unwrap();
        let body = json::parse(r#"{"op":"drop_field"}"#).unwrap();
        let members = allowed_members(change, &body).unwrap();
        assert!(members.contains(&"name".to_string()) && !members.contains(&"type".to_string()), "{:?}", members);
        assert_eq!(allowed_members(change, &json::parse(r#"{"op":"nonsense"}"#).unwrap()), None);
    }
}

/// Refuses a JSON body of an object that has a member the route does not take.  A body that is empty, not JSON or not an object
/// is left to the handler (it has the right words for each).
pub(crate) fn check_body(route: &Route, req: &Request) -> ApiResult<()> {
    // (the JSON-RPC door answers in its own form: mcp.rs)
    if route.id == "mcp" || req.body.is_empty() || !req.header("content-type").unwrap_or("").to_ascii_lowercase().starts_with("application/json") {
        return Ok(());
    }
    let Ok(text) = std::str::from_utf8(&req.body) else { return Ok(()) };
    let Ok(body) = json::parse(text) else { return Ok(()) };
    let Json::Obj(members) = &body else { return Ok(()) };
    // a member that was renamed in V1 is refused naming its new name, whichever route it is sent to
    err::refuse_old_members(&body, &[("tier", "role"), ("tiers", "roles")])?;
    let Some(allowed) = allowed_members(route, &body) else { return Ok(()) };
    // a preview takes no code (authz-b2 C4): `step_up` there is a member the route does not take, as anywhere it is not taken
    let allowed: Vec<String> = if req.query_param("preview").as_deref() == Some("true") { allowed.into_iter().filter(|a| a != "step_up").collect() } else { allowed };
    if let Some((k, _)) = members.iter().find(|(k, _)| !allowed.iter().any(|a| a == k) && !renamed_in_handler(route.id, k)) {
        let takes = if allowed.is_empty() {
            "This route takes no members in its body".to_string()
        } else {
            let mut a: Vec<&str> = allowed.iter().map(|s| s.as_str()).collect();
            a.sort_unstable();
            a.dedup();
            format!("It takes {}", a.join(", "))
        };
        let shown: String = k.chars().take(64).collect();
        return Err(ApiError::bad(format!("The member {} is not one this route takes. {}; nothing was done.", shown, takes)).with("member", jx::s(&shown)).with("pointer", jx::s(&format!("/{}", shown.replace('~', "~0").replace('/', "~1")))));
    }
    Ok(())
}
