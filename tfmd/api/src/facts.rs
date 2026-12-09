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

    fn level_in(&self, u: &User, db: &str) -> Option<auth::Level> {
        self.api.sys.level_in(u, db)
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
        ("facts.rs", "self.api.sys.level_in(u, db)", "the fact source reads the effective level (the grant's own and every role's); the consent gate asks it (X11)"),
        ("refused.rs", "let door = if ctx.mcp {", "the door a refusal is recorded for"),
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
        ("rights.rs", "let old_shape = [", "the shape of a grant PUT body is judged by which members it names (C45 3): documentation of the body, not a reading of a grant"),
        ("openapi.rs", "allow_lost?:boolean}", "the Grant schema's text names the members default_files and default_programs: documentation, not a reading"),
        ("openapi.rs", "(\"Role\", \"{name:string", "the Role schema's text names default_files: documentation, not a reading"),
        ("openapi.rs", "(\"RoleRequest\", \"{name?:string", "the RoleRequest schema's text names default_files: documentation, not a reading"),
        ("users.rs", "jx::s(g.own_level().name())", "a grant's JSON shows the level the grant itself holds (the effective one is the `effective` member)"),
        ("lib.rs", "if ctx.mcp { None }", "an agent's act never carries admin mode: the identity is built without it"),
    ];

    /// The identity's readings that were a decision before `decide` and must not come back outside `ADAPTERS`.
    const PATTERNS: &[&str] = &[".user.admin", "u.admin", "user.admin", ".user.ai", ".user.api", ".token.is_some()", ".token.is_none()", ".elevated()", "ctx.mcp", "sys.level_in(", "sys.token_gate(", "own_level(", ".roles", "default_files", "default_programs"];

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

    /// The places that name a `Door` themselves (authz-0b, B2, F6): (file, a fragment of the line, why).  A fragment that starts with `=`
    /// is the whole trimmed line.  A request's door is `ctx.door()` (which wraps `request_door`), an app's is `AppCtx::door`; everything
    /// else here is a door that IS its own (the agent door's tool, the form handler's run, a job's owner) or a place with no request.
    ///
    /// Each row is (crate-relative path, a fragment, the NUMBER of lines it must match in that file, why): more or fewer fails, so a
    /// second `Door::Local` in `progcli.rs` or another `Door::FormHandler` in `progs.rs` is caught.
    const DOOR_ROWS: &[(&str, &str, usize, &str)] = &[
        ("api/src/lib.rs", "=auth::authz::Door::Mcp", 1, "`request_door`: the one derivation of a request's door (`ctx.door()` wraps it)"),
        ("api/src/lib.rs", "=auth::authz::Door::Api", 1, "`request_door`: the one derivation of a request's door (`ctx.door()` wraps it)"),
        ("api/src/lib.rs", "Subject::request(auth::authz::Door::Api, &self.user", 1, "`Ident::require_admin`: `system.admin` never reads the door, and an identity has no request context"),
        ("api/src/mcp.rs", "Subject::request(auth::authz::Door::Mcp, &user", 1, "the agent door's own gates (`mcp.use`)"),
        ("api/src/agent_writes.rs", "Subject::at_door(auth::authz::Door::Mcp)", 1, "the agent door's own tool: `agent.definer` asserts the door"),
        ("api/src/oauth.rs", "if door == Door::Mcp { auth::authz::Door::Mcp } else { auth::authz::Door::Api }", 1, "maps the OAuth module's own door onto the decision's"),
        ("api/src/oauth.rs", "Door::Mcp => {", 1, "the OAuth module's own `Door` (its audience), not the decision's"),
        ("api/src/oauth.rs", "Door::Api => {", 1, "the OAuth module's own `Door` (its audience), not the decision's"),
        ("api/src/oauth_flow.rs", "=auth::authz::Door::Api", 1, "`consent_door`: an app's sign-in pages are the API's own, with no request context here"),
        ("api/src/cors.rs", "Subject::at_door(auth::authz::Door::Api)", 1, "the HTTP layer's own check, before any request context exists (`cors.cookie` never reads the door)"),
        ("api/src/dbs.rs", "of_principal(auth::authz::Door::Api, p)", 1, "`store_subject`: the handle's decisions about a stored record, with no request in hand (`field.decrypt` and `field.write_encrypted` never read the door)"),
        ("api/src/apps.rs", "=Door::App", 1, "`AppCtx::door`: an app's own acts are the app door"),
        ("api/src/progs.rs", "Subject::of_principal(Door::FormHandler, p)", 1, "a form handler's run right: the handler's own door (X12)"),
        ("api/src/progs.rs", "door: Door::FormHandler,", 1, "a form handler's run never reaches the operating system: its door says so (X12)"),
        ("api/src/progs.rs", "Subject::of_principal(Door::Job, &p)", 2, "a job runs as its owner: the job door (`job.run_as`, and the owner's run right of the job's program, X13)"),
        ("programs/src/jobs.rs", "Subject::of_principal(auth::authz::Door::Job, x.principal)", 1, "a job's run asks its owner's run right of the program at the job door (Y10 b)"),
        ("server/src/progcli.rs", "Subject::of_principal(auth::authz::Door::Job, &p)", 1, "a job's definition and the list's mark ask the owner's run right at the job door (Y10 a, X13)"),
        ("api/src/reports.rs", "door == auth::authz::Door::Api &&", 1, "a person's own session: the agent door never takes it"),
        ("programs/src/jobs.rs", "door: auth::authz::Door::Job,", 1, "a job's run is the job door (X12)"),
        ("server/src/progcli.rs", "auth::authz::Door::Local", 1, "the command line's own door (`--user`): F8"),
    ];

    /// The display accessors: (file, a fragment of the line, why).  A value that is branched on is a decision and asks `decide`; these are
    /// serialised as they are.
    const SHOWN_ROWS: &[(&str, &str, usize, &str)] = &[
        ("api/src/files.rs", "p.shown_rights_for(&f.name)", 1, "the file list's `rights` member: the names, serialised as they are"),
        ("api/src/files.rs", "p.shown_rights_for(name)", 1, "the made file's `rights` member: the names, serialised as they are"),
        ("api/src/files.rs", "p.shown_rights_for(&file)", 1, "the changed file's `rights` member: the names, serialised as they are"),
    ];

    /// A pattern is found only as a whole word at its start (`rights_for(` is not `shown_rights_for(`).
    fn word_at_start(code: &str, pat: &str) -> bool {
        code.match_indices(pat).any(|(i, _)| !code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    fn row_matches(row: &(&str, &str, usize, &str), name: &str, code: &str) -> bool {
        row.0 == name && match row.1.strip_prefix('=') {
            Some(whole) => code.trim() == whole,
            None => code.contains(row.1),
        }
    }

    #[test]
    fn no_decision_reads_rights_or_names_a_door_outside_the_listed_places() {
        // The compiler keeps `rights_for`, `rights_for_program` and `can_decrypt` private to `auth`; this scan keeps the three names out of
        // the three crates that used them (a copy of the rule written by hand would not compile there, but a same-named helper would), keeps
        // the display accessors to their listed lines, and keeps a `Door::` literal out of every place not listed above.
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for root in ["src", "../programs/src", "../server/src"] {
            rust_files(&manifest.join(root), &mut files);
        }
        assert!(files.len() > 40, "the scan found only {} files", files.len());
        let (mut bad, mut door_used, mut shown_used) = (Vec::new(), vec![0usize; DOOR_ROWS.len()], vec![0usize; SHOWN_ROWS.len()]);
        for path in &files {
            // the crate-relative path ("api/src/lib.rs"): three crates are scanned, and a bare file name is not one place
            let crate_dir = manifest.parent().unwrap().canonicalize().unwrap();
            let name = path.canonicalize().unwrap().strip_prefix(&crate_dir).unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let mut in_tests = false;
            for (n, line) in lines.iter().enumerate() {
                // a file's test module (from `#[cfg(test)]` to the closing brace in column 0) is test code
                if line.trim() == "#[cfg(test)]" && lines.get(n + 1).is_some_and(|l| l.starts_with("mod ")) {
                    in_tests = true;
                }
                if in_tests {
                    // (`mod tests;` in its own file ends at once)
                    in_tests = *line != "}" && !(line.starts_with("mod ") && line.trim_end().ends_with(';'));
                    continue;
                }
                let code = line.split("//").next().unwrap_or("");
                for pat in ["rights_for(", "rights_for_program(", "can_decrypt("] {
                    if word_at_start(code, pat) {
                        bad.push(format!("{}:{}: {} is private to `auth`: ask `decide`", name, n + 1, pat));
                    }
                }
                for pat in ["shown_rights_for(", "shown_rights_for_program("] {
                    if code.contains(pat) {
                        match SHOWN_ROWS.iter().position(|r| row_matches(r, &name, code)) {
                            Some(i) => shown_used[i] += 1,
                            None => bad.push(format!("{}:{}: a display accessor outside SHOWN_ROWS: {}", name, n + 1, line.trim())),
                        }
                    }
                }
                // the OAuth module's own `Door` (a different type) is told apart by its path
                if code.contains("Door::") && !code.contains("oauth::Door::") {
                    match DOOR_ROWS.iter().position(|r| row_matches(r, &name, code)) {
                        Some(i) => door_used[i] += 1,
                        None => bad.push(format!("{}:{}: a `Door::` named outside DOOR_ROWS (use ctx.door() / a.door()): {}", name, n + 1, line.trim())),
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        let off: Vec<_> = DOOR_ROWS.iter().zip(&door_used).chain(SHOWN_ROWS.iter().zip(&shown_used)).filter(|((_, _, want, _), got)| want != *got).map(|((f, frag, want, _), got)| format!("{}: {} matches {} lines, expected {}", f, frag, got, want)).collect();
        assert!(off.is_empty(), "a row's count of matching lines is not the expected one:\n{}", off.join("\n"));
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

/// `file.<right>` of one file, as the yes or no a flag in a body, a row in or out, or a closure the catalog is handed needs: the caller's
/// right is decided by `decide` (B1), never read.
pub(crate) fn may(door: auth::authz::Door, p: &auth::Principal, right: auth::Right, db: &str, file: &str) -> bool {
    ask(door, p, crate::file_privilege(right), &auth::authz::Object::db(db).file(file)).is_ok()
}

/// A decision of a handler that needs no fact read: `privilege` of `object` for the principal the door built, through `door`.
pub(crate) fn ask(door: auth::authz::Door, p: &auth::Principal, privilege: auth::authz::Privilege, object: &auth::authz::Object) -> Result<(), auth::authz::Denied> {
    auth::authz::decide(&auth::authz::Subject::of_principal(door, p), privilege, object, &auth::authz::NoFacts)
}
