// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Settings an admin in admin mode may read and change: the system's and a database's.  Which
//! settings there are, their types, ranges and what they mean is the registry's (`settings`): this
//! module is made from that table and names none.  Every change is an audit entry with the old and the
//! new value; a name that is not a setting, a value that does not read and a value out of range are
//! refused (422 `settings.invalid`) before anything is changed.

use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::users::actor_of;
use crate::Ctx;
use auth::jx;
use http::Response;
use settings::{Def, Scope, Ty, Value};
use text::json::Json;

/// A setting's value as the API shows it: a number, a boolean or text.
fn value_json(v: &Value) -> Json {
    v.to_json()
}

fn system_body(ctx: &Ctx, warnings: Vec<Json>) -> ApiResult<String> {
    // names table R5: a by-profile setting reads its EFFECTIVE value; a damaged record gives the column's / delivered values
    let o = ctx.api.sys.system_overrides().map_err(ApiError::internal)?;
    let mut items: Vec<(String, Json)> = settings::defs(Scope::System)
        .map(|d| (d.name.to_string(), value_json(&if d.is_by_profile() { ctx.api.sys.effective(d).value } else { o.value(d) })))
        .collect();
    items.push(("version".to_string(), jx::s(env!("CARGO_PKG_VERSION"))));
    // an accepted change that deserves a word (L4, clarification 10): the answer carries `warnings`
    if !warnings.is_empty() {
        items.push(("warnings".to_string(), Json::Arr(warnings)));
    }
    Ok(Json::Obj(items).to_text())
}

fn db_body(ctx: &Ctx) -> ApiResult<String> {
    let o = ctx.api.sys.db_overrides(ctx.param("db")).map_err(ApiError::internal)?;
    Ok(Json::Obj(settings::defs(Scope::Database).map(|d| (d.name.to_string(), value_json(&o.value(d)))).collect()).to_text())
}

/// The registry as the studio's Settings page reads it: every setting with its scope, type, range,
/// delivered value, tighter direction and the catalog code of its words.
pub fn get_registry(ctx: &mut Ctx) -> ApiResult<Response> {
    // The registry is small and fixed: one page holds all of it (`next` is null).
    let Json::Arr(items) = registry_items(ctx.api.sys.profile_state().column()) else { unreachable!("an array") };
    Ok(paging::respond(ctx, items, None))
}

/// The limits of the system (the `limits` registry): what each bounds, its value and unit, where the number
/// comes from, whether an administrator can change it, and what happens at it.  Values only: nothing in the
/// table is secret, so any signed-in person or token reads it.  The table is longer than a default page, so
/// it is answered whole (`next` is null) unless the request asks for pages with `page_size` or `cursor`.
pub fn get_limits(ctx: &mut Ctx) -> ApiResult<Response> {
    // the rows worked out from the machine (`auto`) carry the value they have now
    let items: Vec<Json> = limits::ALL
        .iter()
        .map(|l| {
            let effective = l.setting().filter(|_| matches!(l.source, limits::Source::Auto { .. })).and_then(|s| ctx.api.derived_value(s));
            text::json::parse(&limits::limit_json_with(l, effective)).map_err(ApiError::internal)
        })
        .collect::<ApiResult<Vec<Json>>>()?;
    if ctx.req.query_param("page_size").is_some() || ctx.req.query_param("cursor").is_some() {
        return paging::respond_list(ctx, items);
    }
    Ok(paging::respond(ctx, items, None))
}

fn def_json(d: &Def, col: settings::Column) -> Json {
    let mut items = vec![
        ("name", jx::s(d.name)),
        ("scope", jx::s(d.scope.word())),
        ("type", jx::s(d.ty.word())),
        ("default", value_json(&d.default_value())),
        ("tighter", jx::s(d.tighter.word())),
        ("shown_in_audit", jx::b(d.shown)),
        ("code", jx::s(&d.code())),
        ("meaning", jx::s(d.meaning)),
        ("opens", jx::s(d.opens)),
        ("unit", jx::s(d.unit)),
        ("allowed", jx::s(&d.allowed())),
    ];
    if let Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::CountAuto { min, max } | Ty::Bytes { min, max } = d.ty {
        // C4: a by-profile setting's min / max are the CURRENT column's (the bound on one side, the type's other end on the other)
        let (min, max) = d.column_range(col).unwrap_or((min, max));
        items.push(("min", jx::n(min)));
        items.push(("max", jx::n(max)));
    }
    if d.is_by_profile() {
        // C3 / C-3: allowed is the current column's plain range
        let (lo, hi) = d.column_range(col).unwrap_or((0, 0));
        items.retain(|(k, _)| *k != "allowed");
        items.push(("allowed", jx::s(&format!("{} to {}", lo, hi))));
        let cols: Vec<(&str, Json)> = settings::Column::ALL
            .iter()
            .filter_map(|c| d.column(*c).map(|cv| (c.key(), jx::obj(vec![("value", jx::n(cv.value)), ("bound", jx::n(cv.bound))]))))
            .collect();
        items.push(("by_profile", jx::obj(cols)));
    } else {
        items.push(("by_profile", Json::Null));
    }
    jx::obj(items)
}

fn registry_items(col: settings::Column) -> Json {
    Json::Arr(settings::ALL.iter().map(|d| def_json(d, col)).collect())
}

/// The new name of a setting that was renamed to end in `_seconds` (`_secs` and `_ms` are retired), when there is one.
fn renamed(name: &str) -> Option<String> {
    let stem = name.strip_suffix("_secs").or_else(|| name.strip_suffix("_ms"))?;
    let new = format!("{}_seconds", stem);
    settings::find(&new).map(|d| d.name.to_string())
}

/// Reads the members of a PATCH body against the registry: Err is the first refusal, and nothing has
/// been changed.
fn parse_patch(ctx: &Ctx, scope: Scope) -> ApiResult<Vec<(&'static Def, Option<Value>)>> {
    let b = ctx.json_body()?;
    let Json::Obj(items) = &b else {
        return Err(ApiError::new(422, "settings.invalid", "The body is not an object of settings. Send an object of setting names and values."));
    };
    let mut out: Vec<(&'static Def, Option<Value>)> = Vec::new();
    for (name, v) in items {
        if let Some(new) = renamed(name) {
            return Err(ApiError::new(422, "settings.invalid", format!("The setting {} is called {} now. Send it under that name.", name, new)).with("setting", jx::s(name)).with("use", jx::s(&new)));
        }
        let def = settings::lookup(scope, name).map_err(|m| ApiError::new(422, "settings.invalid", sentence(m)).with("setting", jx::s(name)))?;
        if out.iter().any(|(d, _)| d.name == def.name) {
            return Err(ApiError::new(422, "settings.invalid", format!("The setting {} is sent twice. Send it once.", def.name)).with("setting", jx::s(def.name)));
        }
        // names table R6 (P1D-5): `null` removes the explicit value of a by-profile setting; for any other setting it is refused as before
        if matches!(v, Json::Null) && scope == Scope::System && def.is_by_profile() {
            out.push((def, None));
            continue;
        }
        let val = def.from_json(v).map_err(|m| ApiError::new(422, "settings.invalid", sentence(m)).with("setting", jx::s(def.name)))?;
        out.push((def, Some(val)));
    }
    Ok(out)
}

/// A message of the settings crate as a problem's sentence: capital first letter, full stop last.
fn sentence(m: String) -> String {
    // A setting's name is never capitalised: the message that starts with one gets "The setting" before it.
    let first = m.split([' ', ':']).next().unwrap_or("");
    // (a name of a setting, or one that was retired or is none, is never re-cased: a word with an underscore is a name)
    let a_name = first.contains('_') && first.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    let mut s = if settings::find(first).is_some() || settings::retired(first).is_some() || a_name {
        format!("The setting {}", m)
    } else {
        let mut c = m.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => return m,
        }
    };
    if !s.ends_with(['.', '?', '!']) {
        s.push('.');
    }
    s
}

pub fn get_system(ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(system_body(ctx, Vec::new())?))
}

/// `GET /system/profile` (names table C3): read-only, the admin role; no PATCH, no MCP tool.
pub fn get_profile(ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(ctx.api.sys.profile_json().to_text()))
}

/// Settings that are not a matter of security either way (authz-b1 W4 amended): a change of one of these needs `settings_admin` alone
/// even though its registry direction is `Neither`.  Every other setting the registry marks `Neither` is decided as a loosening.
const NEUTRAL: &[&str] = &[
    "table_count_cap", "health_sample", "health_window_days", "backup_drill_enabled", "backup_time", "formats.locale", "heavy_slots",
    "http_workers", "http_wait_queue", "http_body_allowance", "query_held_cells", "time_zone",
];

/// The settings whose registry direction is `Neither` but whose one direction puts data at risk (C25 k): turning backups off,
/// keeping fewer days, fewer backups or fewer changes, covering fewer databases.  The other direction is `settings_admin` alone.
fn puts_data_at_risk(name: &str, old: &Value, new: &Value) -> Option<bool> {
    let scope = |v: &Value| -> Option<std::collections::BTreeSet<String>> {
        let t = v.to_text();
        let t = t.trim();
        if t == "all" {
            None
        } else {
            Some(t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        }
    };
    match (name, old, new) {
        ("backup_enabled", Value::Bool(_), Value::Bool(n)) => Some(!*n),
        ("backup_keep_days" | "backup_keep_min" | "changes_keep", Value::Num(o), Value::Num(n)) => Some(n < o),
        ("backup_scope", _, _) => Some(match (scope(old), scope(new)) {
            (None, None) => false,
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (Some(o), Some(n)) => o.iter().any(|x| !n.contains(x)),
        }),
        _ => None,
    }
}

/// Settings that point WebMV's outward doors (authz-b1 W4): a change needs `admin_grants_admin` too, whichever way it goes.
const LEAVING: &[&str] = &["cors_origins", "backup_offsite_folder", "helper_enabled", "helper_provider", "helper_allow_outside", "report_printers", "ai_egress_base", "public_url", "oauth_enabled"];

/// W4: does changing `def` from `old` to `new` need `admin_grants_admin` as well as `settings_admin`?  A loosening, a data-leaving door,
/// or a `Neither` setting the neutral list does not name.  No change needs nothing.
fn needs_security_officer(def: &Def, old: &Value, new: &Value) -> bool {
    if old == new {
        return false;
    }
    if LEAVING.contains(&def.name) {
        return true;
    }
    if let Some(risky) = puts_data_at_risk(def.name, old, new) {
        return risky;
    }
    match def.direction(old, new) {
        settings::Direction::Looser => true,
        settings::Direction::Neither => !NEUTRAL.contains(&def.name),
        settings::Direction::Tighter => false,
    }
}

/// Audits each loosening (`admin.loosen`: setting, old, new) once the change is made.
fn note_loosened(ctx: &Ctx, scope: &str, def: &Def, old: &Value, new: &Value, actor: &str) {
    if needs_security_officer(def, old, new) {
        let _ = ctx.api.sys.audit_note(actor, &ctx.client, journal::audit::Action::PermissionChange, journal::audit::Outcome::Success, scope, &auth::Note::new("admin.loosen", format!("{} changed to a looser or outward-facing value ({})", def.name, scope)).s("setting", def.name).s("scope", scope).s("old", &old.to_text()).s("new", &new.to_text()));
    }
}

pub fn patch_system(ctx: &mut Ctx) -> ApiResult<Response> {
    let changes = parse_patch(ctx, Scope::System)?;
    let actor = actor_of(ctx.ident()?);
    let mut warnings: Vec<Json> = Vec::new();
    // W4, W7: every privilege the body needs is decided before anything is written
    let o = ctx.api.sys.system_overrides().map_err(ApiError::internal)?;
    let mut loosened: Vec<(&'static Def, Value, Value)> = Vec::new();
    for (def, v) in &changes {
        let old = if def.is_by_profile() { ctx.api.sys.effective(def).value } else { o.value(def) };
        let new = v.clone().unwrap_or_else(|| def.default_value());
        // R14: while `required` stands, the web never changes it to `self` (the local command line does, and tells every holder)
        if def.name == "rights.second_person" && old.as_text() == Some("required") && new.as_text() != Some("required") {
            return Err(ApiError::denied("second_person", "The setting rights.second_person is required: it is changed back to self only at the machine's command line (wmv settings set rights.second_person self)."));
        }
        if needs_security_officer(def, &old, &new) {
            ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
            loosened.push((def, old, new));
        }
    }
    for (def, v) in changes {
        let bad =|m: String| ApiError::new(422, "settings.invalid", sentence(m)).with("setting", jx::s(def.name));
        let changed = match v {
            Some(v) => ctx.api.sys.set_system_setting_value(def.name, v, &actor, &ctx.client).map_err(bad)?,
            None => ctx.api.sys.reset_system_setting(def.name, &actor, &ctx.client).map_err(bad)?,
        };
        // formats.locale changes how EVERY program formats and parses (L4, L5)
        if def.name == "formats.locale" && changed.is_some() {
            warnings.push(jx::obj(vec![
                ("code", jx::s("formats.locale_changes_programs")),
                ("detail", jx::s("formats.locale changes how every program, job, call, MCP tool and the API formats and parses dates, numbers and amounts; a program that reads text people typed may now read it differently.  Check the programs that parse before relying on it.")),
            ]));
        }
    }
    // a pin of heavy_slots is followed at once (the machine is read again every few seconds besides)
    for (def, old, new) in &loosened {
        note_loosened(ctx, "system", def, old, new, &actor);
    }
    ctx.api.refresh_capacity();
    Ok(Response::new(200).json(system_body(ctx, warnings)?))
}

pub fn get_db(ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(db_body(ctx)?))
}

pub fn patch_db(ctx: &mut Ctx) -> ApiResult<Response> {
    let changes = parse_patch(ctx, Scope::Database)?;
    let actor = actor_of(ctx.ident()?);
    let db = ctx.param("db").to_string();
    let o = ctx.api.sys.db_overrides(&db).map_err(ApiError::internal)?;
    let mut loosened: Vec<(&'static Def, Value, Value)> = Vec::new();
    for (def, v) in &changes {
        let old = o.value(def);
        let new = v.clone().expect("null is taken for a system setting only");
        if needs_security_officer(def, &old, &new) {
            // authz-b2 B2-5: a loosening asks the system's settings_admin first (a db_admin's own arm is tightening only), then admin_grants_admin
            ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::SettingsAdmin), "")?;
            ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
            loosened.push((def, old, new));
        }
    }
    for (def, v) in changes {
        let v = v.expect("null is taken for a system setting only");
        ctx.api.sys.set_db_setting_value(&db, def.name, v, &actor, &ctx.client).map_err(|m| ApiError::new(422, "settings.invalid", sentence(m)).with("setting", jx::s(def.name)))?;
    }
    for (def, old, new) in &loosened {
        note_loosened(ctx, &db, def, old, new, &actor);
    }
    Ok(Response::new(200).json(db_body(ctx)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_duration_name_is_matched_to_its_new_one() {
        assert_eq!(renamed("elevate_window_secs").as_deref(), Some("elevate_window_seconds"));
        assert_eq!(renamed("ai_timeout_secs").as_deref(), Some("ai_timeout_seconds"));
        assert_eq!(renamed("session_idle_secs").as_deref(), Some("session_idle_seconds"));
        assert_eq!(renamed("session_idle_seconds"), None);
        assert_eq!(renamed("nothing_secs"), None);
    }

    #[test]
    fn a_message_becomes_a_sentence() {
        assert_eq!(sentence("the value is odd".to_string()), "The value is odd.");
        assert_eq!(sentence("elevate_window_seconds is a number".to_string()), "The setting elevate_window_seconds is a number.");
        assert_eq!(sentence("Done.".to_string()), "Done.");
    }
}
