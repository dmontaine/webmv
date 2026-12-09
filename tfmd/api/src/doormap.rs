// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The door map (authz-b1 B5, W1): the ONE table that says which admin privilege each admin door asks.  Every route whose access is
//! `Admin`, `AdminDb`, `Promote` or `DevOrAdmin` is named here by its id, and so is every handler that asks `require_admin` for itself
//! (the backups, the token routes of another person).  A door the map does not name asks ALL twelve privileges (closed: an unmapped
//! door is Full administrator's).  `decide` is asked the privilege; the OpenAPI mark `x-webmv-admin-privilege` is generated from this
//! same table, so the map is the one source.
//!
//! What a door's handler asks beyond the door (W3 an editor's widening, W4 loosening and data leaving, W6 acts on a privileged
//! person) is asked inside the handler with `Ident::require_privilege`, and the OpenAPI mark lists it in the same mark.

use auth::{AdminNeed, AdminPrivilege};

const USERS: AdminNeed = AdminNeed::One(AdminPrivilege::UsersAdmin);
const GRANTS: AdminNeed = AdminNeed::One(AdminPrivilege::GrantsAdmin);
const ADMIN_GRANTS: AdminNeed = AdminNeed::One(AdminPrivilege::AdminGrantsAdmin);
const SETTINGS: AdminNeed = AdminNeed::One(AdminPrivilege::SettingsAdmin);
const AUDIT: AdminNeed = AdminNeed::One(AdminPrivilege::AuditRead);
const BACKUP_MAKE: AdminNeed = AdminNeed::One(AdminPrivilege::BackupMake);
const BACKUP_RESTORE: AdminNeed = AdminNeed::One(AdminPrivilege::BackupRestore);
const TRUST: AdminNeed = AdminNeed::One(AdminPrivilege::TrustAdmin);
const BREAKGLASS: AdminNeed = AdminNeed::One(AdminPrivilege::Breakglass);

/// Every named admin door and what it asks.  The routes of `Promote` and `DevOrAdmin` are named `All`: their admin arm is taken only
/// by Full administrator (W2), a partial administrator falls through to the developer branch.
pub const DOORS: &[(&str, AdminNeed)] = &[
    // people, sign-in, sessions, the OAuth authorizations of others
    ("listUsers", USERS),
    ("createUser", USERS),
    // (a body whose only member is `role` asks admin_grants_admin alone, any other member users_admin: asked in the handler, C22)
    ("updateUser", AdminNeed::Any),
    ("removeUser", USERS),
    ("listSessions", USERS),
    ("endSession", USERS),
    ("listOauthAuthorizations", USERS),
    ("revokeOauthAuthorizations", USERS),
    ("revokeOauthAuthorization", USERS),
    // database grants, roles, audiences
    ("putGrant", GRANTS),
    ("getGrant", GRANTS),
    ("deleteGrant", GRANTS),
    ("getUserRights", GRANTS),
    ("listRoles", GRANTS),
    ("createRole", GRANTS),
    ("updateRole", GRANTS),
    ("deleteRole", GRANTS),
    ("listDbRoles", GRANTS),
    ("createDbRole", GRANTS),
    ("updateDbRole", GRANTS),
    ("deleteDbRole", GRANTS),
    // (a rights sentence asks grants_admin, an admin sentence admin_grants_admin alone: asked in the handler, C22)
    ("sayRights", AdminNeed::Any),
    ("grantTargets", GRANTS),
    ("getAudience", GRANTS),
    ("putAudience", GRANTS),
    // the admin privileges themselves
    ("getAdminPrivileges", ADMIN_GRANTS),
    ("putAdminPrivileges", ADMIN_GRANTS),
    // settings, AI, OAuth clients, printers, a file's marking
    ("getSystemSettings", SETTINGS),
    ("patchSystemSettings", SETTINGS),
    ("getSettingsRegistry", SETTINGS),
    ("getDbSettings", SETTINGS),
    ("patchDbSettings", SETTINGS),
    ("listAiProviders", SETTINGS),
    ("putAiProvider", SETTINGS),
    ("deleteAiProvider", SETTINGS),
    ("getAiLimits", SETTINGS),
    ("patchAiLimits", SETTINGS),
    ("getAiStanding", SETTINGS),
    ("putAiStanding", SETTINGS),
    ("deleteAiStanding", SETTINGS),
    ("getAiDbSettings", SETTINGS),
    ("patchAiDbSettings", SETTINGS),
    ("getAiDbStanding", SETTINGS),
    ("putAiDbStanding", SETTINGS),
    ("deleteAiDbStanding", SETTINGS),
    ("createOauthClient", SETTINGS),
    ("listOauthClients", SETTINGS),
    ("getOauthClient", SETTINGS),
    ("updateOauthClient", SETTINGS),
    ("deleteOauthClient", SETTINGS),
    ("rotateOauthClientSecret", SETTINGS),
    ("getAdminPrinters", SETTINGS),
    ("putAdminPrinters", SETTINGS),
    ("configureFile", SETTINGS),
    // the audit trails
    ("systemAudit", AUDIT),
    ("verifySystemAudit", AUDIT),
    ("audit", AUDIT),
    ("verifyAudit", AUDIT),
    // backups and restores
    ("createBackups", BACKUP_MAKE),
    ("listBackups", BACKUP_MAKE),
    ("backupStatus", BACKUP_MAKE),
    ("createRestore", BACKUP_RESTORE),
    ("swapRestore", BACKUP_RESTORE),
    // program trust
    ("listTrust", TRUST),
    ("putTrust", TRUST),
    ("deleteTrust", TRUST),
    // break glass
    ("breakGlass", BREAKGLASS),
    // read-only state with no data: any privilege
    ("getSystemProfile", AdminNeed::Any),
    ("systemHealth", AdminNeed::Any),
    ("systemUsage", AdminNeed::Any),
    ("systemCapacity", AdminNeed::Any),
    // the admin arm of these is Full administrator's only (W2); a partial administrator is decided as a developer
    ("promoteDeployment", AdminNeed::All),
    ("bulkPlan", AdminNeed::All),
    ("bulkRun", AdminNeed::All),
    ("bulkUndo", AdminNeed::All),
    ("listLocks", AdminNeed::All),
    ("releaseLock", AdminNeed::All),
    ("listOperations", AdminNeed::All),
    ("getOperation", AdminNeed::All),
    ("cancelOperation", AdminNeed::All),
    // the databases a person administers (authz-b2 B2-2)
    ("getDbAdmin", ADMIN_GRANTS),
    ("putDbAdmin", ADMIN_GRANTS),
    ("deleteDbAdmin", ADMIN_GRANTS),
];

/// The routes the administrator of a database (`db_admin`) passes for that database (authz-b2 B2-5, B2-6, R7), the database from the
/// path's `{db}`.  Every other route is never reached by `db_admin` alone: an unmapped door asks all twelve.  Never trust, break glass,
/// drop, backups, the catalog's admin-only operations.
pub const DB_ADMIN: &[&str] = &[
    "putGrant",
    "getGrant",
    "deleteGrant",
    "grantTargets",
    "listDbRoles",
    "createDbRole",
    "updateDbRole",
    "deleteDbRole",
    "getAudience",
    "putAudience",
    "getDbSettings",
    "patchDbSettings",
    "getAiDbSettings",
    "patchAiDbSettings",
    "getAiDbStanding",
    "putAiDbStanding",
    "deleteAiDbStanding",
    "getAdminPrinters",
    "putAdminPrinters",
    "configureFile",
    "audit",
    "verifyAudit",
    "promoteDeployment",
    // (C21: bulkPlan and bulkRun are NOT here - a db_admin plans and runs a bulk update by their own grant; only the undo of another
    // person's run, and its cancel, is the administrator's)
    "bulkUndo",
    "listLocks",
    "releaseLock",
    "listOperations",
    "getOperation",
    "cancelOperation",
    // a statement is judged by its parsed database (R7)
    "sayRights",
];

/// True when the administrator of the route's database passes it.
pub fn db_admin_ok(route_id: &str) -> bool {
    DB_ADMIN.contains(&route_id)
}

/// The routes that can give a wide right (decrypt, os, an admin privilege, `db_admin`, `promote`, files made later) and so take the
/// body member `step_up` (authz-b2 F7).  A unit test holds every such route to this list.
pub const WIDE: &[&str] = &["putGrant", "sayRights", "putAdminPrivileges", "updateUser", "createUser", "putDbAdmin", "createRole", "updateRole", "createDbRole", "updateDbRole"];

/// True when the route takes `step_up`.
pub fn wide(route_id: &str) -> bool {
    WIDE.contains(&route_id)
}

/// What the door of this route asks; a route the table does not name asks every privilege.
pub fn need(route_id: &str) -> AdminNeed {
    DOORS.iter().find(|(id, _)| *id == route_id).map_or(AdminNeed::All, |(_, n)| *n)
}

/// True when the route is named in the table (a test holds every admin route to it).
pub fn named(route_id: &str) -> bool {
    DOORS.iter().any(|(id, _)| *id == route_id)
}

/// What a handler asks beyond its door, by route id: the OpenAPI mark shows these after the door's privilege (W7).
pub fn also(route_id: &str) -> &'static [&'static str] {
    match route_id {
        "updateUser" => &["admin_grants_admin alone (a body whose only member is role)", "users_admin (any other member)", "admin_grants_admin (a privileged person)"],
        "sayRights" => &["grants_admin (a rights sentence)", "admin_grants_admin alone (an admin sentence)", "admin_grants_admin (decrypt, os, or widening the editor)"],
        "createUser" => &["admin_grants_admin (role admin)"],
        "removeUser" | "endSession" => &["admin_grants_admin (a privileged person)"],
        // the handlers that call `require_admin` for themselves (signin.rs): users_admin, and for a privileged person admin_grants_admin
        "createToken" | "listTokens" | "revokeToken" => &["users_admin (another person's tokens)", "admin_grants_admin (a privileged person)"],
        "putGrant" | "updateRole" | "updateDbRole" | "putAudience" => &["admin_grants_admin (decrypt, os, or widening the editor)"],
        "patchSystemSettings" | "patchDbSettings" | "patchAiDbSettings" | "putAiProvider" | "patchAiLimits" | "createOauthClient" | "updateOauthClient" | "rotateOauthClientSecret" | "putAdminPrinters" | "configureFile" => &["admin_grants_admin (loosening or data leaving)"],
        "swapRestore" => &["admin_grants_admin (the system store or a live database)"],
        "createRestore" => &["db_create_drop (a copy)"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::{Access, ROUTES};

    #[test]
    fn every_admin_door_is_named_in_the_map_and_every_name_is_a_route() {
        let admin = |a: Access| matches!(a, Access::Admin | Access::AdminDb | Access::Promote | Access::DevOrAdmin);
        let missing: Vec<&str> = ROUTES.iter().filter(|r| admin(r.access) && !named(r.id)).map(|r| r.id).collect();
        assert!(missing.is_empty(), "admin doors the map does not name (they would ask all twelve): {:?}", missing);
        let stray: Vec<&str> = DOORS.iter().map(|(id, _)| *id).filter(|id| !ROUTES.iter().any(|r| r.id == *id && admin(r.access))).collect();
        assert!(stray.is_empty(), "names in the map that are no admin door: {:?}", stray);
    }

    /// authz-b2 F7, B2-6: the `wide` mark is on exactly the routes whose request takes `step_up`, every `db_admin` route is a real admin
    /// route, and a route that can give a wide right (an admin privilege, the admin role, decrypt, os, promote, db_admin) is marked.
    #[test]
    fn the_wide_and_db_admin_marks_name_real_routes_and_every_route_that_can_give_a_wide_right_carries_the_wide_mark() {
        for id in WIDE.iter().chain(DB_ADMIN.iter()) {
            assert!(ROUTES.iter().any(|r| r.id == *id), "{} is no route", id);
        }
        for id in DB_ADMIN {
            assert!(named(id), "{} is a db_admin route and must be a named admin door", id);
        }
        for r in ROUTES.iter() {
            let takes_step_up = r.request.and_then(crate::openapi::request_members).is_some_and(|m| m.iter().any(|x| x == "step_up"));
            assert_eq!(wide(r.id), takes_step_up, "{}: the wide mark and the request's step_up member go together", r.id);
        }
        // the routes that can give a wide right
        for id in ["putGrant", "sayRights", "putAdminPrivileges", "updateUser", "createUser", "putDbAdmin", "createRole", "updateRole", "createDbRole", "updateDbRole"] {
            assert!(wide(id), "{} can give a wide right and must carry the wide mark", id);
        }
        // never reached by db_admin alone: trust, break glass, backups, the system's own routes
        for id in ["listTrust", "putTrust", "breakGlass", "createBackups", "createRestore", "swapRestore", "putAdminPrivileges", "putDbAdmin", "listUsers", "patchSystemSettings", "createUser"] {
            assert!(!db_admin_ok(id), "{} is never a db_admin route", id);
        }
    }

    #[test]
    fn the_map_asks_the_privilege_the_table_gives_and_closes_what_it_does_not_name() {
        assert_eq!(need("systemAudit"), AdminNeed::One(AdminPrivilege::AuditRead));
        assert_eq!(need("listUsers"), AdminNeed::One(AdminPrivilege::UsersAdmin));
        assert_eq!(need("updateUser"), AdminNeed::Any, "the member decides (C22)");
        assert_eq!(need("sayRights"), AdminNeed::Any, "the sentence decides (C22)");
        assert_eq!(need("createBackups"), AdminNeed::One(AdminPrivilege::BackupMake));
        assert_eq!(need("swapRestore"), AdminNeed::One(AdminPrivilege::BackupRestore));
        assert_eq!(need("putAdminPrivileges"), AdminNeed::One(AdminPrivilege::AdminGrantsAdmin));
        assert_eq!(need("systemHealth"), AdminNeed::Any);
        assert_eq!(need("bulkRun"), AdminNeed::All);
        assert_eq!(need("a route nobody named"), AdminNeed::All);
    }
}

/// The value of the `x-webmv-admin-privilege` mark: the door's privilege (or `any`, `all`), a list with notes where the handler asks more.
pub fn mark(route_id: &str) -> text::json::Json {
    use text::json::Json;
    let more = also(route_id);
    if !named(route_id) {
        // a handler's own check: the list of what it asks; an unnamed admin door asks all twelve
        return if more.is_empty() { Json::Str("all".to_string()) } else { Json::Arr(more.iter().map(|m| Json::Str(m.to_string())).collect()) };
    }
    let n = need(route_id).name();
    if more.is_empty() {
        Json::Str(n.to_string())
    } else {
        let mut v = vec![Json::Str(n.to_string())];
        v.extend(more.iter().map(|m| Json::Str(m.to_string())));
        Json::Arr(v)
    }
}
