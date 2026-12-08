// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What `auth::authz::decide` may read from the server, asked only when a decision reaches it (authz-0a).  A door builds one
//! `Facts` for its request; what a read found (the opened database, the file, the OAuth client) is kept here, so the door that
//! needs it afterwards does not read it twice.

use crate::dbs::{DbHandle, FileInfo};
use crate::Api;
use auth::authz::FactSource;
use auth::oauth::Client;
use auth::{TokenRefusal, User};
use std::cell::RefCell;
use std::sync::Arc;

/// The facts of one request to the API (or the agent door, or an OAuth screen).
pub(crate) struct Facts<'a> {
    api: &'a Api,
    dbh: RefCell<Option<Arc<DbHandle>>>,
    file: RefCell<Option<FileInfo>>,
    client: RefCell<Option<Client>>,
}

impl<'a> Facts<'a> {
    pub(crate) fn new(api: &'a Api) -> Facts<'a> {
        Facts { api, dbh: RefCell::new(None), file: RefCell::new(None), client: RefCell::new(None) }
    }

    /// The database is already open (the door resolved it first).
    pub(crate) fn with_db(api: &'a Api, dbh: Arc<DbHandle>) -> Facts<'a> {
        Facts { api, dbh: RefCell::new(Some(dbh)), file: RefCell::new(None), client: RefCell::new(None) }
    }

    /// The database the decision found (or the door gave).
    pub(crate) fn db(&self) -> Option<Arc<DbHandle>> {
        self.dbh.borrow().clone()
    }

    /// The file the existence check found.
    pub(crate) fn take_file(&self) -> Option<FileInfo> {
        self.file.borrow_mut().take()
    }

    /// The OAuth client the gate read (its scopes narrow the token's).
    pub(crate) fn take_client(&self) -> Option<Client> {
        self.client.borrow_mut().take()
    }
}

impl FactSource for Facts<'_> {
    fn db_exists(&self, db: &str) -> Result<bool, String> {
        if self.dbh.borrow().is_some() {
            return Ok(true);
        }
        match self.api.dbs.get(db) {
            Err(e) => Err(e.detail),
            Ok(None) => Ok(false),
            Ok(Some(h)) => {
                *self.dbh.borrow_mut() = Some(h);
                Ok(true)
            }
        }
    }

    fn file_exists(&self, _db: &str, file: &str) -> Result<bool, String> {
        let Some(h) = self.dbh.borrow().clone() else { return Err("the database is not open".to_string()) };
        match h.file(file) {
            Err(e) => Err(e.detail),
            Ok(None) => Ok(false),
            Ok(Some(f)) => {
                *self.file.borrow_mut() = Some(f);
                Ok(true)
            }
        }
    }

    fn developers_promote(&self, db: &str) -> bool {
        self.api.sys.developers_promote(db)
    }

    fn apps_enabled(&self, db: &str) -> bool {
        self.api.sys.apps_enabled(db)
    }

    fn apps_paused(&self, db: &str) -> bool {
        self.api.sys.apps_paused(db)
    }

    fn ai_enabled(&self, db: &str) -> bool {
        self.api.sys.ai_enabled(db)
    }

    fn api_enabled(&self, db: &str) -> bool {
        self.api.sys.api_enabled(db)
    }

    fn token_gate(&self, user: &User, db: &str) -> Result<(), TokenRefusal> {
        self.api.sys.token_gate(user, db)
    }

    fn oauth_enabled(&self) -> bool {
        crate::oauth::enabled(self.api)
    }

    fn oauth_client(&self, id: &str) -> Result<Option<Client>, String> {
        let found = self.api.sys.oauth_client_by_id(id)?;
        *self.client.borrow_mut() = found.clone();
        Ok(found)
    }

}

/// The one fact a catalog change asks: whether its operation needs admin mode (read only when the caller is not in it).
pub(crate) struct AdminOpFacts<'a>(pub(crate) &'a dyn Fn() -> Result<bool, String>);

impl FactSource for AdminOpFacts<'_> {
    fn admin_only_op(&self) -> Result<bool, String> {
        (self.0)()
    }
}

/// The break-glass entries of one database: the only fact a decrypt decision may ask.
pub(crate) struct GlassFacts<'a>(pub(crate) &'a DbHandle);

impl FactSource for GlassFacts<'_> {
    fn break_glass(&self, user: &str, file: &str, field: u32) -> bool {
        self.0.live_glass(user, file, field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth::authz::{Door, Object, Privilege};
    use auth::{Level, Principal, Right, Rights};
    use std::collections::BTreeMap;

    /// The lines that read the request's identity and are NOT a decision: (file, a fragment of the line, why).  A line that builds the
    /// `Subject` handed to `decide` (`Subject::request(`, `Subject::of_principal(`) is an adapter by what it is.  Each entry is exact
    /// to its fragment, so a new reading in the same file is still caught, and an entry that matches no line is stale and fails.
    /// Known differences the names table keeps: the offer's `level_in` (X11), the agent door's three orders (DF-61).
    const ADAPTERS: &[(&str, &str, &str)] = &[
        ("facts.rs", "self.api.sys.token_gate(user, db)", "the fact source reads the store's gate; `decide` asks it"),
        ("refused.rs", "let door = if ctx.mcp {", "the door a refusal is recorded for"),
        ("queries.rs", "let door = if ctx.mcp {", "the door handed to the Subject on the next line"),
        ("reports.rs", "let door = if ctx.mcp {", "the door handed to the Subject on the next line"),
        ("operations.rs", "|| ctx.mcp {", "an agent's call is never made a background job: a choice of mode, not a right"),
        ("doorway.rs", "let kind = if id.token.is_some()", "whoami shows what the caller is"),
        ("doorway.rs", "api.sys.principal(&id.user", "whoami shows the person's own standing"),
        ("doorway.rs", "if !id.user.admin {", "whoami shows the person's own role"),
        ("doorway.rs", "(None, None) if id.user.admin", "whoami shows the person's own role"),
        ("doorway.rs", "id.token.is_none() || scopes", "whoami lists the token's own scopes"),
        ("doorway.rs", "jx::b(id.user.api)", "whoami shows the person's own gates"),
        ("files.rs", "ctx.api.sys.principal(&id.user", "the file list shows what the person may open: a display of their own standing"),
        ("files.rs", "} else if id.elevated() {", "the file list of an elevated administrator: a display of their own standing"),
        ("oauth_flow.rs", "api.sys.level_in(u, d).is_some() && api.sys.database_names()", "the consent page lists the databases the person may offer (X11)"),
        ("oauth_flow.rs", "filter_map(|d| api.sys.level_in(u, d)).max()", "the offer's best level, for the token's role (X11)"),
        ("oauth_flow.rs", "user.admin && user.admin_hash.is_none()", "what the sign-in still owes the person: authentication state"),
        ("oauth_device.rs", "api.sys.level_in(&user, d).is_some()", "the device flow lists the databases the person may offer (X11)"),
        ("oauth_device.rs", "filter_map(|d| api.sys.level_in(&user, d)).max()", "the offer's best level, for the token's role (X11)"),
        ("signin.rs", "jx::s(if user.admin {", "the sign-in answer shows the person's role"),
        ("signin.rs", "user.admin && user.admin_hash.is_none()", "what the sign-in still owes the person: authentication state"),
        ("signin.rs", "if !user.admin {", "authentication: the admin password is for the admin role only; the route's own gate already decided"),
        ("signin.rs", "id.token.is_some() && t.user != me.name", "a token lists or ends its own person's tokens (a per-person rule of the route, not a privilege)"),
        ("users.rs", "None if id.elevated()", "the audit's actor name shows admin mode"),
        ("users.rs", "jx::s(if u.admin {", "the person's own record shows the role"),
        ("users.rs", "jx::b(id.elevated())", "the person's own record shows admin mode"),
        ("sessions.rs", "if self.token.is_some() {", "the session store: a token's session has no admin mode"),
        ("sessions.rs", "user.admin && user.admin_hash", "the session store: admin mode lapses when the admin role or password changes"),
        ("sessions.rs", "s.token.is_none()", "the session store counts cookie sessions"),
        ("ops.rs", "jx::s(if s.token.is_some()", "the session list shows each session's kind"),
        ("lib.rs", "Some(i) if i.token.is_some() => {", "`require_scope` hands the token to `decide`"),
        ("lib.rs", "&req.path, ctx.mcp)", "the door handed to the gate of an app's token"),
        ("lib.rs", "if ctx.mcp { p.for_agent() }", "an agent's principal loses decrypt, os and admin mode (X7): it is built that way"),
        ("lib.rs", "debug_assert!(ident.token.is_some()", "the identity's own invariant"),
        ("lib.rs", "if ctx.mcp { None }", "an agent's act never carries admin mode: the identity is built without it"),
    ];

    /// The identity's readings that were a decision before `decide` and must not come back outside `ADAPTERS`.
    const PATTERNS: &[&str] = &[".user.admin", "u.admin", "user.admin", ".user.ai", ".user.api", ".token.is_some()", ".token.is_none()", ".elevated()", "ctx.mcp", "sys.level_in(", "sys.token_gate("];

    /// A pattern ending in a word character does not match a longer word (`user.admin_hash` is not `user.admin`).
    fn hits(code: &str, pat: &str) -> bool {
        let word = pat.chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_');
        code.match_indices(pat).any(|(i, _)| !word || !code[i + pat.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    }

    #[test]
    fn no_line_reads_the_requests_identity_to_decide_unless_it_is_a_listed_adapter() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        let mut used = vec![false; ADAPTERS.len()];
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                // this file's own tests hold the patterns as text
                if name == "facts.rs" && line.starts_with("mod tests {") {
                    break;
                }
                let code = line.split("//").next().unwrap_or("");
                if !PATTERNS.iter().any(|p| hits(code, p)) || code.contains("Subject::request(") || code.contains("Subject::of_principal(") {
                    continue;
                }
                match ADAPTERS.iter().position(|(f, frag, _)| *f == name && code.contains(frag)) {
                    Some(i) => used[i] = true,
                    None => bad.push(format!("{}:{}: {}", name, n + 1, line.trim())),
                }
            }
        }
        assert!(bad.is_empty(), "a decision outside `decide` (or an adapter missing from ADAPTERS):\n{}", bad.join("\n"));
        let stale: Vec<_> = ADAPTERS.iter().zip(&used).filter(|(_, u)| !**u).map(|((f, frag, _), _)| format!("{}: {}", f, frag)).collect();
        assert!(stale.is_empty(), "an ADAPTERS entry matches no line:\n{}", stale.join("\n"));
    }

    #[test]
    fn a_handler_without_the_run_right_is_refused_as_call_program_refuses() {
        // a grant that names the handler program with no Run right: 403 permission.denied, reason grant, a `program` member
        let mut files = BTreeMap::new();
        files.insert("onsave".to_string(), Rights::of(&[Right::Read]));
        let p = Principal::for_test("ann", Level::User, files, BTreeMap::new());
        for (door, says) in [(Door::FormHandler, "You do not have the run right on the form's handler. Ask an administrator for it."), (Door::Api, "You do not have the run right on this program. Ask an administrator for it.")] {
            let d = ask(door, &p, Privilege::ProgramRun, &Object::db("main").program("onsave")).unwrap_err();
            let e = if door == Door::FormHandler { crate::ApiError::from(d.says(says)) } else { crate::ApiError::from(d) }.with("program", auth::jx::s("onsave"));
            assert_eq!((e.status, &*e.code, e.reason(), e.detail.as_str()), (403, "permission.denied", Some("grant"), says));
            assert!(e.extra.iter().any(|(k, _)| k == "program"));
        }
        // a program the grant does not name keeps the role's rights
        assert!(ask(Door::FormHandler, &p, Privilege::ProgramRun, &Object::db("main").program("other")).is_ok());
    }

    #[test]
    fn a_denied_renders_the_members_in_the_order_the_inline_code_gave() {
        let gate = crate::ApiError::from(auth::authz::Denied::closed("ai", "off"));
        assert_eq!(gate.extra.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["reason", "gate"]);
        let role = crate::ApiError::from(auth::authz::Denied::denied("role", "no"));
        assert_eq!(role.extra.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["reason"]);
        let scope = crate::ApiError::from(auth::authz::Denied::denied("scope", "no").header("WWW-Authenticate", "Bearer"));
        assert_eq!(scope.headers, vec![("WWW-Authenticate".to_string(), "Bearer".to_string())]);
        let nf = crate::ApiError::from(auth::authz::Denied::not_found("db.not_found", "x"));
        assert!(nf.extra.is_empty() && nf.status == 404);
    }
}

/// A decision of a handler that needs no fact read: `privilege` of `object` for the principal the door built, through `door`.
pub(crate) fn ask(door: auth::authz::Door, p: &auth::Principal, privilege: auth::authz::Privilege, object: &auth::authz::Object) -> Result<(), auth::authz::Denied> {
    auth::authz::decide(&auth::authz::Subject::of_principal(door, p), privilege, object, &auth::authz::NoFacts)
}
