// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The one place a privilege is decided (authz-0a, `cleanroom/shared/authz0-names.md`, draft 3 with the clarifications A1-A8).
//!
//! Every door of the API (the route table's access rules, the handlers' own checks, MCP, the OAuth gates, the apps) asks
//! [`decide`] with WHO is asking ([`Subject`]), WHAT for ([`Privilege`]), OF WHAT ([`Object`]) and where to read a fact the decision
//! may need ([`FactSource`]).  The answer is Ok, or a [`Denied`] that carries everything a refusal says: the status, the problem
//! `code`, the `reason`, the detail sentence, the headers and the note an audit entry may carry.  NOTHING a caller can see differs
//! from the inline tests this replaced: the rules, the words and the ORDER are today's.
//!
//! ## What stays OUTSIDE `decide`
//! Authentication (an invalid token's 401, a session that ended); CSRF; the rate limit (it sits between `token.gate` and
//! `token.scope` in the API door, so those two stay two calls, in that order); the ETag and live-deployment guards; the token's
//! own validity at an approval (`token_ok`); and the local administration socket (`local.rs`, `server/src/admin.rs`): a machine
//! door, decided by the operating system's own user ids.  On the program side the VM's own gates that are not about a person stay in
//! `basic-vm`: `cfg.read_only` (a computed field or a trigger writes nothing) and the df50 `guard_safe` (a safe function is safe by an
//! allow list); `cfg.no_os` is the VM's ENFORCEMENT of the door step of `program.os`, which the runner asks of `decide` once, at the
//! start of a run.  `basic-vm` has no dependency on this crate: the `programs` crate's implementations of its `Access` and `Trust`
//! traits ask `decide` and hand the VM today's words back.
//!
//! ## Known differences kept (never fixed here: a change of an answer is its own round)
//! * MCP has THREE orders.  A plain MCP token ([`Privilege::McpUse`]): `api` gate, developer role, the person's `ai` flag, the
//!   database's `ai_enabled`, the `read` scope.  An OAuth MCP token ([`Privilege::OauthGate`]): the `ai` flag and `ai_enabled`
//!   BEFORE the role.  The consent screens ([`Privilege::OauthConsent`]): the role before the `ai` flag.  Aligning them is
//!   DF-61, its own round.
//! * `Rights::of_level` ignored its level (everything, for both roles): it is [`crate::Rights::ALL`] now, said at its callers.
//! * The agent door reaches the `os` test of `program.os` (it is told `sys.os.no_grant`, as its principal lost the grant); only a form
//!   handler is refused by its door (F1).
//! * A job runs above a token's role when the job was made through a token ([`Privilege::JobRunAs`]): DF-62, not changed here.
//! * The two defaults that RUN: the offered scopes of the consent screens when every gate is closed (`open` is empty) count the
//!   person as a user ([`Privilege::OauthOffer`] with a Subject of no level, X11).
//!
//! ## Facts are asked lazily
//! A fact is read only when the decision reaches it, in today's order: the file's existence after the role test, `developers_promote`
//! after the admin, developer and token tests, break glass only on a decrypt miss.  A fact that errors gives today's answer (a 500
//! with the store's own words), and no read error can appear where a refusal appeared before.

use crate::adminpriv::{AdminNeed, AdminPrivilege, AdminSet};
use crate::model::{Level, Principal, Right, Token, User};
use crate::oauth::Client;
use crate::system::TokenRefusal;

/// Which door the request knocked at (X12).  It decides what only some doors may do: a form handler never reaches the operating
/// system, the agent door never writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// The JSON API.
    Api,
    /// The agent door (MCP, and the requests it makes for a person's approved act).
    Mcp,
    /// A published app's own routes.
    App,
    /// A job or a schedule: no request at all.
    Job,
    /// A form's event handler.
    FormHandler,
    /// The command line of an operator on this machine (`wmv basic ...` under `--user`): it asks what a person's grants allow, and a
    /// person's own file reads there are decided like the API's (authz-0b, F8).
    Local,
}

/// Every decision there is today, each its own member (never folded, never widened).  A `match` on it has no `_` arm anywhere it
/// is answered: a new member is a compile error at every place that must say what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Privilege {
    /// `db.use`: a role (user or developer) in the database; refused with 404 `db.not_found`, never 403.
    DbUse,
    /// `db.develop`: the developer role in the database.
    DbDevelop,
    /// `db.raw_read`: a developer, or a user while the database's `users_read_raw` is on.
    DbRawRead,
    /// `file.read` ... `file.run`: the file's rights of the caller (`Principal::rights_for`), after the file exists.
    FileRead,
    FileCreate,
    FileUpdate,
    FileDelete,
    FileRun,
    /// `program.run`: the run right on one deployed program (`Principal::rights_for_program`).
    ProgramRun,
    /// `db.promote`: a developer in a session, with `developers_promote` on (an admin in admin mode is `db.admin`).
    DbPromote,
    /// `system.admin`: the admin role, in admin mode, with no token.
    SystemAdmin,
    /// `db.admin`: `system.admin` and the database exists.
    DbAdmin,
    /// `session.person`: a cookie session of a person, never a token.
    SessionPerson,
    /// `app.preview`: a developer may open a kept version of an app (anyone else is told the app is not there).
    AppPreview,
    /// `app.open`: the database's `apps_enabled` switch, then its `apps_paused` withdrawal.
    AppOpen,
    /// `app.use`: the app's audience: the person listed, or their role named.
    AppUse,
    /// `mcp.use`: the agent door's gates of a plain MCP token, in order.
    McpUse,
    /// `ai.person`: the person's `ai` flag.
    AiPerson,
    /// `ai.data`: the helper may read data: a developer, or a user while `users_read_raw` is on.
    AiData,
    /// `ai.dev`: the helper may write BASIC: a developer.
    AiDev,
    /// `oauth.offer`: a scope an app may be offered; `run` and `deploy` only for a developer.  A Subject of no level counts as a user.
    OauthOffer,
    /// `oauth.gate`: what an app's access token needs at every request (the gates, the client, the person's standing).
    OauthGate,
    /// `oauth.consent`: the closed gates and the missing standing that would stop a token at the consent screens.
    OauthConsent,
    /// `ops.all`: every lock of the database (or any lock released) is an admin's, in admin mode.
    OpsAll,
    /// `bulk.cancel`: undo a bulk update: the person who ran it, or an admin in admin mode.
    BulkCancel,
    /// `bulk.plan`: a bulk plan is used only by the person who made it, for the database it was made for.
    BulkPlan,
    /// `approval.see`: see and reject an approval: its person, or an admin in admin mode.
    ApprovalSee,
    /// `approval.decide`: approve it: only the person it is for.
    ApprovalApprove,
    /// `approval.agent_gates`: the person's `api` and `ai` flags and the database's switches still stand when it is approved.
    ApprovalAgentGates,
    /// `catalog.admin_op`: an operation that needs admin mode (sealing a field, a retype with apply, a read audit turned off).
    CatalogAdminOp,
    /// `field.break_glass`: open a field for a reason, for a few minutes: an admin in admin mode.
    BreakGlass,
    /// `field.decrypt`: an encrypted field in clear: granted, or an elevated admin's live break glass.
    FieldDecrypt,
    /// `field.write_encrypted`: an encrypted field is changed only by one who may decrypt it.
    FieldWriteEncrypted,
    /// `token.scope`: a token does only what its scopes allow.
    TokenScope,
    /// `token.gate`: the person's `api` flag, the database's `api_enabled`, a service user's owner.
    TokenGate,
    /// `agent.write`: the agent door never writes.
    AgentWrite,
    /// `agent.definer`: an agent never asks for a subroutine that runs with definer rights.
    AgentDefiner,
    /// `cors.cookie`: a request from another origin that carries the session cookie is refused.
    CorsCookie,
    /// `program.write`: a program's WRITE creates or replaces: either right allows it.
    ProgramWrite,
    /// `program.file_encrypted`: a program is refused a file with encrypted fields before any grant.
    ProgramFileEncrypted,
    /// `program.definer`: definer rights by approval and `runs_as`, the caller's grants ignored.
    ProgramDefiner,
    /// `program.os`: the operating system: the door (a form handler never), the `os` grant, the approval, in that order.
    ProgramOs,
    /// `job.run_as`: the owner's principal: no token, never elevated.
    JobRunAs,
}

impl Privilege {
    /// The name a later graded-rights page uses.
    pub fn name(self) -> &'static str {
        match self {
            Privilege::DbUse => "db.use",
            Privilege::DbDevelop => "db.develop",
            Privilege::DbRawRead => "db.raw_read",
            Privilege::FileRead => "file.read",
            Privilege::FileCreate => "file.create",
            Privilege::FileUpdate => "file.update",
            Privilege::FileDelete => "file.delete",
            Privilege::FileRun => "file.run",
            Privilege::ProgramRun => "program.run",
            Privilege::DbPromote => "db.promote",
            Privilege::SystemAdmin => "system.admin",
            Privilege::DbAdmin => "db.admin",
            Privilege::SessionPerson => "session.person",
            Privilege::AppPreview => "app.preview",
            Privilege::AppOpen => "app.open",
            Privilege::AppUse => "app.use",
            Privilege::McpUse => "mcp.use",
            Privilege::AiPerson => "ai.person",
            Privilege::AiData => "ai.data",
            Privilege::AiDev => "ai.dev",
            Privilege::OauthOffer => "oauth.offer",
            Privilege::OauthGate => "oauth.gate",
            Privilege::OauthConsent => "oauth.consent",
            Privilege::OpsAll => "ops.all",
            Privilege::BulkCancel => "bulk.cancel",
            Privilege::BulkPlan => "bulk.plan",
            Privilege::ApprovalSee => "approval.see",
            Privilege::ApprovalApprove => "approval.decide",
            Privilege::ApprovalAgentGates => "approval.agent_gates",
            Privilege::CatalogAdminOp => "catalog.admin_op",
            Privilege::BreakGlass => "field.break_glass",
            Privilege::FieldDecrypt => "field.decrypt",
            Privilege::FieldWriteEncrypted => "field.write_encrypted",
            Privilege::TokenScope => "token.scope",
            Privilege::TokenGate => "token.gate",
            Privilege::AgentWrite => "agent.write",
            Privilege::AgentDefiner => "agent.definer",
            Privilege::CorsCookie => "cors.cookie",
            Privilege::ProgramWrite => "program.write",
            Privilege::ProgramFileEncrypted => "program.file_encrypted",
            Privilege::ProgramDefiner => "program.definer",
            Privilege::ProgramOs => "program.os",
            Privilege::JobRunAs => "job.run_as",
        }
    }

    /// Every member, for the tests and the later page.
    pub const ALL: [Privilege; 43] = [
        Privilege::BreakGlass,
        Privilege::DbUse,
        Privilege::DbDevelop,
        Privilege::DbRawRead,
        Privilege::FileRead,
        Privilege::FileCreate,
        Privilege::FileUpdate,
        Privilege::FileDelete,
        Privilege::FileRun,
        Privilege::ProgramRun,
        Privilege::DbPromote,
        Privilege::SystemAdmin,
        Privilege::DbAdmin,
        Privilege::SessionPerson,
        Privilege::AppPreview,
        Privilege::AppOpen,
        Privilege::AppUse,
        Privilege::McpUse,
        Privilege::AiPerson,
        Privilege::AiData,
        Privilege::AiDev,
        Privilege::OauthOffer,
        Privilege::OauthGate,
        Privilege::OauthConsent,
        Privilege::OpsAll,
        Privilege::BulkCancel,
        Privilege::BulkPlan,
        Privilege::ApprovalSee,
        Privilege::ApprovalApprove,
        Privilege::ApprovalAgentGates,
        Privilege::CatalogAdminOp,
        Privilege::FieldDecrypt,
        Privilege::FieldWriteEncrypted,
        Privilege::TokenScope,
        Privilege::TokenGate,
        Privilege::AgentWrite,
        Privilege::AgentDefiner,
        Privilege::CorsCookie,
        Privilege::ProgramWrite,
        Privilege::ProgramFileEncrypted,
        Privilege::ProgramDefiner,
        Privilege::ProgramOs,
        Privilege::JobRunAs,
    ];
}

/// Who is asking.  Built by the door from what it knows; `decide` never reads the store for it.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'a> {
    door: Door,
    user: Option<&'a User>,
    token: Option<&'a Token>,
    principal: Option<&'a Principal>,
    /// The request's admin mode (a cookie session of an admin inside the window), as the door found it.
    elevated: bool,
    /// For `oauth.offer`: the role the offer is for, None when no gate was open.
    offered: Option<Level>,
}

impl<'a> Subject<'a> {
    /// A request's identity: the person, the token (if any), whether the session is in admin mode.
    pub fn request(door: Door, user: &'a User, token: Option<&'a Token>, elevated: bool) -> Subject<'a> {
        Subject { door, user: Some(user), token, principal: None, elevated, offered: None }
    }

    /// The same, with the caller's standing in one database (None: the person has none there).
    pub fn with_principal(mut self, principal: Option<&'a Principal>) -> Subject<'a> {
        self.principal = principal;
        self
    }

    /// A handler's subject: the principal the door built.  Admin mode and the token are what the principal says.
    pub fn of_principal(door: Door, principal: &'a Principal) -> Subject<'a> {
        Subject { door, user: None, token: None, principal: Some(principal), elevated: principal.elevated, offered: None }
    }

    /// A person with no request (a consent screen, a job's owner): only the person is known.
    pub fn person(door: Door, user: &'a User) -> Subject<'a> {
        Subject { door, user: Some(user), token: None, principal: None, elevated: false, offered: None }
    }

    /// The role an offer is made for (`oauth.offer`) through `door`; None when no database was open to the person.
    pub fn offered_to(door: Door, level: Option<Level>) -> Subject<'static> {
        Subject { door, user: None, token: None, principal: None, elevated: false, offered: level }
    }

    /// A decision that is about nobody in particular, only the door it is asked at (`cors.cookie`, `agent.definer`).
    pub fn at_door(door: Door) -> Subject<'static> {
        Subject { door, user: None, token: None, principal: None, elevated: false, offered: None }
    }

    pub fn door(&self) -> Door {
        self.door
    }

    fn has_token(&self) -> bool {
        self.token.is_some() || self.principal.is_some_and(|p| p.token.is_some())
    }

    fn is_admin(&self) -> bool {
        match self.user {
            // a person who administers a database is "in the administration" too: the door then asks which privilege (authz-b2)
            Some(u) => u.admin || !u.db_admin.is_empty(),
            None => self.principal.is_some_and(|p| p.elevated || p.db_admin),
        }
    }

    /// authz-b2 B2-4: the person administers database `db` (their LIVE set), in admin mode, at the API door, with no token.
    pub fn db_admin_of(&self, db: &str) -> bool {
        if self.door != Door::Api || self.has_token() || !self.elevated {
            return false;
        }
        match self.user {
            Some(u) => u.db_admin.contains(db),
            None => self.principal.is_some_and(|p| p.db_admin),
        }
    }

    /// The principal holds the `promote` right of a deployer in the database (the grant's own member).
    fn deployer(&self) -> bool {
        self.principal.is_some_and(|p| p.promote)
    }

    /// Admin role, admin mode, no token: the one rule of an administrator's routes (`system.admin`).
    pub fn in_admin_mode(&self) -> bool {
        !self.has_token() && self.is_admin() && self.elevated
    }

    /// The admin privileges the person holds now (the user record the door read for this request, or the principal's live set).
    fn privs(&self) -> AdminSet {
        match self.user {
            Some(u) => u.admin_privileges,
            None => self.principal.map_or(AdminSet::NONE, |p| p.privs),
        }
    }

    /// Admin mode, no token, and a privilege set that meets `need` (authz-b1 W1: the inner checks name what they ask).
    pub fn holds(&self, need: AdminNeed) -> bool {
        self.in_admin_mode() && need.met_by(self.privs())
    }

    /// The role the person stands on in the database (the principal's); None when the door found no standing.
    fn standing_level(&self) -> Option<Level> {
        self.principal.map(|p| p.level)
    }
}

/// `program.beyond_caller`, as a plain question and not a privilege: could this run do more than its caller may?  True when the
/// subroutine runs with definer rights (`runs_as`) or the caller holds the `os` grant: such a run is always put on the audit trail.
/// An `Ok` here is never a permission.  It takes the principal itself, never a Subject that may have none, so a miswired caller
/// cannot get a quiet "no audit".
pub fn runs_beyond_caller(principal: &Principal, runs_as: bool) -> bool {
    runs_as || principal.os
}

/// The door step of `program.os`: does this door never reach the operating system?  An exhaustive match with no `_` arm, so a new
/// door must be placed here.  Api, Mcp and Job go on to the grant test; a form handler, an app and the local door never reach it.
/// Decide's arm and the program runner both ask this, so the two cannot disagree.
pub fn os_door_refused(door: Door) -> bool {
    match door {
        Door::Api | Door::Mcp | Door::Job => false,
        Door::FormHandler | Door::App | Door::Local => true,
    }
}

/// `DevOrAdmin` and `Promote` routes: an admin in admin mode who holds ALL twelve privileges is decided as `db.admin`, anyone else as
/// `otherwise` (authz-b1 W2: a partial administrator keeps exactly the developer rights their grants give).
pub fn admin_or(subject: &Subject, otherwise: Privilege) -> Privilege {
    if subject.holds(AdminNeed::All) {
        Privilege::DbAdmin
    } else {
        otherwise
    }
}

/// An app's audience, as stored: the people named and the roles named (a name that is no role is dropped).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Audience {
    pub people: Vec<String>,
    pub roles: Vec<Level>,
}

/// Of what.  Only the members a privilege reads need be set.
#[derive(Debug, Clone, Default)]
pub struct Object<'a> {
    pub db: &'a str,
    pub file: &'a str,
    /// The door asks that the file exists (after the role test, before the grant): `file.*` on a route.
    pub check_file_exists: bool,
    pub program: &'a str,
    pub route: &'a str,
    /// The scope a token needs, or the scope offered.
    pub scope: &'a str,
    /// The person something belongs to: a bulk run's runner, an approval's person, a plan's maker.
    pub owner: Option<&'a str>,
    /// The database a plan was made for.
    pub plan_db: Option<&'a str>,
    pub field: u32,
    pub client_id: &'a str,
    pub audience: Option<&'a Audience>,
    /// A client's people list (`oauth.consent`): empty means everyone.
    pub people: &'a [String],
    /// The audience an app's token was made for (`oauth.consent`): `api` or `mcp`.
    pub audience_name: &'a str,
    /// `system.admin` / `db.admin`: what the door asks of the person's admin privileges (the door map); the closed default is all twelve.
    pub admin_need: AdminNeed,
    /// `system.admin` / `db.admin`: the route is marked `db_admin` in the door map (authz-b2 B2-6): the administrator of `db` passes.
    pub db_admin_ok: bool,
    /// A subroutine declares `runs_as` (definer rights).  None is a fault where a decision needs it, never a quiet "no".
    pub runs_as: Option<bool>,
    /// Whether an operation needs admin mode (`catalog.admin_op`): Some when the door already knows, None to ask the facts, lazily.
    pub admin_only: Option<bool>,
    /// `field.write_encrypted`: the field is masked for this caller.
    /// None is a fault where a decision needs it.
    pub masked: Option<bool>,
    /// `cors.cookie`: the request is from another origin and carries the session cookie.  None is a fault where a decision needs it.
    pub cross_cookie: Option<bool>,
    /// `program.definer`: an administrator approved the program's definer rights (the approval's `definer`).  None is a fault where a
    /// decision needs it, never a quiet "no".
    pub approved_definer: Option<bool>,
    /// `program.os`: an administrator approved the program for the operating system (the approval's `os`).  None is a fault where a
    /// decision needs it.
    pub approved_os: Option<bool>,
    /// `program.file_encrypted`: the file has encrypted fields.
    /// None is a fault where a decision needs it.
    pub encrypted: Option<bool>,
}

impl<'a> Object<'a> {
    pub fn db(db: &'a str) -> Object<'a> {
        Object { db, ..Default::default() }
    }
    pub fn file(mut self, file: &'a str) -> Object<'a> {
        self.file = file;
        self
    }
    pub fn exists(mut self) -> Object<'a> {
        self.check_file_exists = true;
        self
    }
    pub fn program(mut self, name: &'a str) -> Object<'a> {
        self.program = name;
        self
    }
    pub fn route(mut self, route: &'a str) -> Object<'a> {
        self.route = route;
        self
    }
    pub fn scope(mut self, scope: &'a str) -> Object<'a> {
        self.scope = scope;
        self
    }
    pub fn owner(mut self, owner: Option<&'a str>) -> Object<'a> {
        self.owner = owner;
        self
    }
    pub fn plan_db(mut self, db: Option<&'a str>) -> Object<'a> {
        self.plan_db = db;
        self
    }
    pub fn field(mut self, pos: u32) -> Object<'a> {
        self.field = pos;
        self
    }
    pub fn client(mut self, id: &'a str) -> Object<'a> {
        self.client_id = id;
        self
    }
    pub fn audience(mut self, a: Option<&'a Audience>) -> Object<'a> {
        self.audience = a;
        self
    }
    pub fn runs_as(mut self, on: bool) -> Object<'a> {
        self.runs_as = Some(on);
        self
    }
    pub fn admin_only(mut self, on: Option<bool>) -> Object<'a> {
        self.admin_only = on;
        self
    }
    pub fn masked(mut self, on: bool) -> Object<'a> {
        self.masked = Some(on);
        self
    }
    pub fn cross_cookie(mut self, on: bool) -> Object<'a> {
        self.cross_cookie = Some(on);
        self
    }
    pub fn approved_definer(mut self, on: bool) -> Object<'a> {
        self.approved_definer = Some(on);
        self
    }
    pub fn approved_os(mut self, on: bool) -> Object<'a> {
        self.approved_os = Some(on);
        self
    }
    pub fn encrypted(mut self, on: bool) -> Object<'a> {
        self.encrypted = Some(on);
        self
    }
    pub fn people(mut self, people: &'a [String]) -> Object<'a> {
        self.people = people;
        self
    }
    pub fn audience_name(mut self, name: &'a str) -> Object<'a> {
        self.audience_name = name;
        self
    }
    pub fn admin(mut self, need: AdminNeed) -> Object<'a> {
        self.admin_need = need;
        self
    }
    /// The door map marks the route `db_admin`: the administrator of the database passes it (authz-b2 B2-6).
    pub fn db_admin_ok(mut self, on: bool) -> Object<'a> {
        self.db_admin_ok = on;
        self
    }
}

/// What a decision may read from the world, asked only when the decision reaches it.  A read that fails answers its words (the
/// store's own), which `decide` turns into the 500 the inline code gave.
///
/// A door carries the facts its decisions need and leaves the rest at the defaults below, which FAIL CLOSED (a read is an error, a
/// switch is off): asking a fact the door does not carry is a bug the tests find, never a quiet allow.
pub trait FactSource {
    /// The database exists and opens (`Err`: the open failed).
    fn db_exists(&self, _db: &str) -> Result<bool, String> {
        Err(NOT_CARRIED.to_string())
    }
    /// The file exists in the database (`Err`: the catalog read failed).
    fn file_exists(&self, _db: &str, _file: &str) -> Result<bool, String> {
        Err(NOT_CARRIED.to_string())
    }
    fn developers_promote(&self, _db: &str) -> bool {
        false
    }
    /// The person's EFFECTIVE level in the database (`System::level_in`: the grant's own level and every named role's).  A source that
    /// carries no roles answers the grant's own level.
    fn level_in(&self, u: &User, db: &str) -> Option<Level> {
        u.grants.get(db).map(|g| g.own_level())
    }
    fn apps_enabled(&self, _db: &str) -> bool {
        false
    }
    fn apps_paused(&self, _db: &str) -> bool {
        true
    }
    fn ai_enabled(&self, _db: &str) -> bool {
        false
    }
    fn api_enabled(&self, _db: &str) -> bool {
        false
    }
    /// `System::token_gate`: the person's `api` flag, the database's `api_enabled`, a service user's owner.
    fn token_gate(&self, _user: &User, _db: &str) -> Result<(), TokenRefusal> {
        Err(TokenRefusal { code: "token.api_off", detail: NOT_CARRIED })
    }
    /// A live break-glass entry of this person for the field.
    fn break_glass(&self, _user: &str, _file: &str, _field: u32) -> bool {
        false
    }
    fn oauth_enabled(&self) -> bool {
        false
    }
    /// The OAuth client of an authorization (`Err`: the read failed).
    fn oauth_client(&self, _id: &str) -> Result<Option<Client>, String> {
        Err(NOT_CARRIED.to_string())
    }
    /// Whether the operation in question needs admin mode (`Err`: the catalog read failed).
    fn admin_only_op(&self) -> Result<bool, String> {
        Err(NOT_CARRIED.to_string())
    }
}

/// The facts of a door that carries none.
pub struct NoFacts;

impl FactSource for NoFacts {}

const NOT_CARRIED: &str = "this door does not carry the fact the decision asked for";

/// A refusal, with everything it says.  The door renders it as its own kind of answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub status: u16,
    /// The problem's `code`: `permission.denied`, `db.not_found`, `file.not_found`, `app.not_found`, ...
    pub code: &'static str,
    /// A 403's `reason` (one of the registry's), when it has one.
    pub reason: Option<&'static str>,
    /// The switch a closed gate names (`gate` member of the problem), and what the consent screens call the gate.
    pub gate: Option<&'static str>,
    pub detail: String,
    /// `WWW-Authenticate`, `Retry-After`, `Set-Cookie` (a clear) ...
    pub headers: Vec<(&'static str, String)>,
    /// What the audit entry of a refusal says (the agent door audits each refusal).
    pub note: Option<&'static str>,
    /// Which of the program side's refusals this is; set only by the arms of the `program.*` privileges (`file.read`, `file.delete` and
    /// `file.run` of a program's own access are refused by their grant and say so by their `reason`).  The program side maps it back to
    /// the words a program has always seen, from its own data, never from `detail`.
    pub refusal: Option<ProgramRefusal>,
    /// A refusal by reason `privilege`: the admin privilege it names (`all` for Full administrator), for the problem and the audit entry.
    pub privilege: Option<&'static str>,
}

/// Why the program side refused (F3): the typed discriminator the trait boundary of the `programs` crate matches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramRefusal {
    /// `program.os`: this door never reaches the operating system (a form handler).
    Never,
    /// `program.os`: the person has no `os` grant.
    NoGrant,
    /// `program.os`: the program is not approved for the operating system.
    NotApproved,
    /// `program.file_encrypted`: the file has encrypted fields.
    FileEncrypted,
    /// `program.write`: the person's grants do not allow the write.
    Grant,
    /// `program.definer`: no approved definer rights.
    Definer,
}

impl Denied {
    fn new(status: u16, code: &'static str, reason: Option<&'static str>, detail: impl Into<String>) -> Denied {
        Denied { status, code, reason, gate: None, detail: detail.into(), headers: Vec::new(), note: None, refusal: None, privilege: None }
    }

    /// The refusal of a person who holds some admin privileges, in admin mode, but not what the door needs (authz-b1 B6, C1, C3):
    /// 403, reason `privilege`, the privilege named in the detail and in `privilege`.
    pub fn privilege(need: AdminNeed) -> Denied {
        let detail = match need {
            AdminNeed::All => "This needs every admin privilege (Full administrator).".to_string(),
            AdminNeed::One(p) => format!("This needs the admin privilege {}.", p.name()),
            AdminNeed::Any => "This needs an admin privilege.".to_string(),
        };
        let mut d = Denied::new(403, "permission.denied", Some("privilege"), detail);
        d.privilege = Some(need.name());
        d
    }

    /// The program side's own kind of refusal (F3).
    fn program(mut self, refusal: ProgramRefusal) -> Denied {
        self.refusal = Some(refusal);
        self
    }

    /// The one 403 with its reason.
    pub fn denied(reason: &'static str, detail: impl Into<String>) -> Denied {
        Denied::new(403, "permission.denied", Some(reason), detail)
    }

    /// A closed gate: the 403 with `reason: gate` and the switch.
    pub fn closed(switch: &'static str, detail: impl Into<String>) -> Denied {
        let mut d = Denied::new(403, "permission.denied", Some("gate"), detail);
        d.gate = Some(switch);
        d
    }

    /// A 404 of its own code.
    pub fn not_found(code: &'static str, detail: impl Into<String>) -> Denied {
        Denied::new(404, code, None, detail)
    }

    /// A fact that could not be read: the 500 the inline code gave with the store's words.
    pub fn fault(detail: impl Into<String>) -> Denied {
        Denied::new(500, "server.internal", None, detail)
    }

    /// The site's own sentence for a refusal whose reason is the same.
    pub fn says(mut self, detail: impl Into<String>) -> Denied {
        self.detail = detail.into();
        self
    }

    /// The reason a site states for the same refusal (a token at a session-only handler is `scope` there).
    pub fn because(mut self, reason: &'static str) -> Denied {
        self.reason = Some(reason);
        self
    }

    pub fn header(mut self, k: &'static str, v: impl Into<String>) -> Denied {
        self.headers.push((k, v.into()));
        self
    }

    pub fn noted(mut self, note: &'static str) -> Denied {
        self.note = Some(note);
        self
    }
}

/// The refusal of a closed token gate: `gate: api_enabled` for the database's switch, `api` for the rest.
fn token_gate_denied(r: TokenRefusal) -> Denied {
    Denied::closed(if r.code == "token.api_disabled" { "api_enabled" } else { "api" }, r.detail)
}

fn no_db(db: &str) -> Denied {
    Denied::not_found("db.not_found", format!("There is no database {} that you may use.", db))
}

fn must_be(min: Level, db: &str) -> String {
    format!("This needs the {} role in {}.", min.name(), db)
}

fn raw_off(db: &str) -> Denied {
    Denied::closed("users_read_raw", format!("Users do not read raw records in {}. Use the published applications, or an admin may turn on users_read_raw for this database.", db))
}

fn right_of(p: Privilege) -> Right {
    match p {
        Privilege::FileRead => Right::Read,
        Privilege::FileCreate => Right::Create,
        Privilege::FileUpdate => Right::Update,
        Privilege::FileDelete => Right::Delete,
        Privilege::FileRun => Right::Run,
        Privilege::DbUse
        | Privilege::DbDevelop
        | Privilege::DbRawRead
        | Privilege::ProgramRun
        | Privilege::DbPromote
        | Privilege::SystemAdmin
        | Privilege::DbAdmin
        | Privilege::SessionPerson
        | Privilege::AppPreview
        | Privilege::AppOpen
        | Privilege::AppUse
        | Privilege::McpUse
        | Privilege::AiPerson
        | Privilege::AiData
        | Privilege::AiDev
        | Privilege::OauthOffer
        | Privilege::OauthGate
        | Privilege::OauthConsent
        | Privilege::OpsAll
        | Privilege::BulkCancel
        | Privilege::BulkPlan
        | Privilege::ApprovalSee
        | Privilege::ApprovalApprove
        | Privilege::ApprovalAgentGates
        | Privilege::CatalogAdminOp
        | Privilege::BreakGlass
        | Privilege::FieldDecrypt
        | Privilege::FieldWriteEncrypted
        | Privilege::TokenScope
        | Privilege::TokenGate
        | Privilege::AgentWrite
        | Privilege::AgentDefiner
        | Privilege::CorsCookie
        | Privilege::ProgramWrite
        | Privilege::ProgramFileEncrypted
        | Privilege::ProgramDefiner
        | Privilege::ProgramOs
        | Privilege::JobRunAs => Right::Read,
    }
}

/// THE decision.  Pure over its inputs: the subject, the privilege, the object and the facts it asks for, each only when it
/// reaches it (see the module comment for the order and for what stays outside).
pub fn decide(subject: &Subject, privilege: Privilege, object: &Object, facts: &dyn FactSource) -> Result<(), Denied> {
    match privilege {
        Privilege::DbUse => db_level(subject, Level::User, object),
        Privilege::DbDevelop => db_level(subject, Level::Developer, object),
        Privilege::DbRawRead => {
            let p = standing(subject, object)?;
            if p.level < Level::Developer && !p.raw_read {
                return Err(raw_off(object.db));
            }
            Ok(())
        }
        Privilege::FileRead | Privilege::FileCreate | Privilege::FileUpdate | Privilege::FileDelete | Privilege::FileRun => {
            let p = standing(subject, object)?;
            let r = right_of(privilege);
            if object.check_file_exists {
                match facts.file_exists(object.db, object.file) {
                    Err(e) => return Err(Denied::fault(e)),
                    Ok(false) => return Err(Denied::not_found("file.not_found", format!("There is no file {} in {}.", object.file, object.db))),
                    Ok(true) => {}
                }
            }
            if !p.rights_for(object.file).has(r) {
                return Err(Denied::denied("grant", format!("You may not {} the file {}. An administrator may give you that right.", r.name(), object.file)));
            }
            Ok(())
        }
        Privilege::ProgramRun => {
            let p = standing(subject, object)?;
            if !p.rights_for_program(object.program).has(Right::Run) {
                return Err(Denied::denied("grant", "You do not have the run right on this program. Ask an administrator for it."));
            }
            Ok(())
        }
        Privilege::DbPromote => {
            db_level(subject, Level::Developer, object)?;
            if subject.has_token() {
                return Err(Denied::denied("role", "An API token never promotes a deployment. Promote from a signed-in session."));
            }
            // a deployer (authz-b2 B2-15, F6): a cookie session at the API door, whatever `developers_promote` says
            if subject.deployer() && subject.door == Door::Api {
                return Ok(());
            }
            if !facts.developers_promote(object.db) {
                return Err(if subject.is_admin() {
                    Denied::denied("admin_mode", "Promoting is administration. Enter admin mode first, or an admin may turn on developers_promote for this database.")
                } else {
                    Denied::denied("role", format!("Only an admin promotes a deployment in {}, because its developers_promote setting is off.", object.db))
                });
            }
            Ok(())
        }
        Privilege::SystemAdmin => admin_mode_of(subject, object, facts),
        Privilege::DbAdmin => {
            admin_mode_of(subject, object, facts)?;
            match facts.db_exists(object.db) {
                Err(e) => Err(Denied::fault(e)),
                Ok(false) => Err(no_db(object.db)),
                Ok(true) => Ok(()),
            }
        }
        Privilege::SessionPerson => {
            if subject.has_token() {
                if object.route == "createToken" {
                    return Err(Denied::denied("role", "A token cannot create tokens. Sign in as the person to make one."));
                }
                return Err(Denied::denied("role", "An API token never decides an agent's approval. The person does, in a signed-in session."));
            }
            Ok(())
        }
        Privilege::AppPreview => {
            if subject.standing_level().is_none_or(|l| l < Level::Developer) {
                return Err(app_not_found());
            }
            Ok(())
        }
        Privilege::AppOpen => {
            if !facts.apps_enabled(object.db) {
                return Err(Denied::closed("apps_enabled", "Apps are switched off for this database. An administrator turns the apps_enabled setting on."));
            }
            if facts.apps_paused(object.db) {
                return Err(Denied::new(503, "app.paused", None, "The apps of this database are withdrawn for maintenance. Try again later.").header("Retry-After", "60"));
            }
            Ok(())
        }
        Privilege::AppUse => {
            let p = standing(subject, object)?;
            let Some(a) = object.audience else { return Err(app_not_found()) };
            if a.people.iter().any(|x| *x == p.user) || a.roles.contains(&p.level) {
                Ok(())
            } else {
                Err(app_not_found())
            }
        }
        Privilege::McpUse => mcp_use(subject, object, facts),
        Privilege::AiPerson => {
            let p = standing(subject, object)?;
            if p.ai {
                Ok(())
            } else {
                Err(Denied::closed("ai", "The ai flag is off for you. Ask an administrator to turn it on."))
            }
        }
        Privilege::AiData => {
            let p = standing(subject, object)?;
            if p.level >= Level::Developer || p.raw_read {
                Ok(())
            } else {
                Err(Denied::denied("role", "The helper reads data for a developer, or for a user where users_read_raw is on."))
            }
        }
        Privilege::AiDev => {
            let p = standing(subject, object)?;
            if p.level >= Level::Developer {
                Ok(())
            } else {
                Err(Denied::denied("role", must_be(Level::Developer, object.db)))
            }
        }
        Privilege::OauthOffer => {
            // a Subject of no level (every gate closed) counts as a user: the default that runs today (X11)
            let level = subject.offered.unwrap_or(Level::User);
            if level == Level::Developer || !matches!(object.scope, "run" | "deploy") {
                Ok(())
            } else {
                Err(Denied::denied("role", format!("The scope {} is offered to a developer only.", object.scope)))
            }
        }
        Privilege::OauthGate => oauth_gate(subject, object, facts),
        Privilege::OauthConsent => consent(subject, object, facts).map(|_| ()),
        Privilege::OpsAll => {
            if subject.holds(AdminNeed::All) || subject.db_admin_of(object.db) {
                Ok(())
            } else if subject.in_admin_mode() {
                Err(Denied::privilege(AdminNeed::All))
            } else {
                Err(Denied::denied("admin_mode", "Every lock of the database is an admin's to see, in admin mode. Enter admin mode first."))
            }
        }
        Privilege::BulkCancel => {
            let p = standing(subject, object)?;
            if object.owner == Some(p.user.as_str()) || (p.elevated && AdminNeed::All.met_by(p.privs)) || (p.elevated && p.db_admin && subject.door == Door::Api) {
                Ok(())
            } else if p.elevated && !p.privs.is_empty() {
                // a partial administrator in admin mode: the privilege is what is missing (W1, C3)
                Err(Denied::privilege(AdminNeed::All))
            } else {
                Err(Denied::denied("role", "Only the person who ran this update, or an admin in admin mode, may undo it."))
            }
        }
        Privilege::BulkPlan => {
            let p = standing(subject, object)?;
            if object.owner == Some(p.user.as_str()) && object.plan_db == Some(object.db) {
                Ok(())
            } else {
                Err(Denied::denied("role", "This plan was made by someone else, or for another database. Plan again yourself."))
            }
        }
        Privilege::ApprovalSee => {
            let user = subject.user.map(|u| u.name.as_str());
            if object.owner.is_some() && object.owner == user || subject.holds(AdminNeed::One(AdminPrivilege::TrustAdmin)) {
                Ok(())
            } else {
                Err(Denied::not_found("approval.not_found", "There is no such approval."))
            }
        }
        Privilege::ApprovalApprove => {
            let user = subject.user.map(|u| u.name.as_str());
            if object.owner.is_some() && object.owner == user {
                Ok(())
            } else {
                Err(Denied::denied("role", "Only the person an approval is for approves it. An admin may reject it."))
            }
        }
        Privilege::ApprovalAgentGates => {
            let Some(u) = subject.user else { return Err(Denied::not_found("approval.not_found", "There is no such approval.")) };
            if !u.api || !facts.api_enabled(object.db) {
                return Err(Denied::new(409, "approval.api_off", None, "API tokens are switched off for this person or this database. Nothing was run, and the approval waits until it expires."));
            }
            if !u.ai || !facts.ai_enabled(object.db) {
                return Err(Denied::new(409, "approval.ai_off", None, "Agents are switched off for this person or this database. Nothing was run, and the approval waits until it expires."));
            }
            Ok(())
        }
        Privilege::CatalogAdminOp => {
            let p = standing(subject, object)?;
            if p.elevated && AdminNeed::All.met_by(p.privs) {
                return Ok(());
            }
            // asked only when the caller is not in admin mode (the inline test short-circuited the same way)
            let needs = match object.admin_only {
                Some(b) => b,
                None => facts.admin_only_op().map_err(Denied::fault)?,
            };
            if needs && p.elevated && (!p.privs.is_empty() || p.db_admin) {
                // in admin mode with some privileges, not all twelve (or the administrator of one database): the privilege is what is
                // missing (W1, C3; authz-b2 C21: a db_admin's refused promote names it, it is not told to "enter admin mode")
                Err(Denied::privilege(AdminNeed::All))
            } else if needs {
                Err(Denied::denied("admin_mode", "This change needs admin mode: an administrator enters it first."))
            } else {
                Ok(())
            }
        }
        Privilege::BreakGlass => {
            let p = standing(subject, object)?;
            if !p.elevated {
                Err(Denied::denied("admin_mode", "Break glass needs admin mode. Enter admin mode first."))
            } else if AdminNeed::One(AdminPrivilege::Breakglass).met_by(p.privs) {
                Ok(())
            } else {
                Err(Denied::privilege(AdminNeed::One(AdminPrivilege::Breakglass)))
            }
        }
        Privilege::FieldDecrypt => {
            let p = standing(subject, object)?;
            if p.can_decrypt(object.file, object.field) {
                return Ok(());
            }
            // Break glass is an admin's, and only while the session is in admin mode.
            if p.elevated && AdminNeed::One(AdminPrivilege::Breakglass).met_by(p.privs) && facts.break_glass(&p.user, object.file, object.field) {
                return Ok(());
            }
            Err(Denied::denied("field", "This field is encrypted and you may not read it in clear."))
        }
        Privilege::FieldWriteEncrypted => {
            if needs(object.masked, "masked")? {
                Err(Denied::denied("field", "Changing an encrypted field needs the right to decrypt it. Ask an administrator for that grant."))
            } else {
                Ok(())
            }
        }
        Privilege::TokenScope => match subject.token {
            Some(t) if !t.has_scope(object.scope) => Err(Denied::denied("scope", format!("This token's scopes ({}) do not include {}, which this needs. Make a token with that scope.", t.scopes.join(", "), object.scope))
                .header("WWW-Authenticate", format!("Bearer error=\"insufficient_scope\", scope=\"{}\"", object.scope))),
            Some(_) => Ok(()),
            // a session has no scopes; a token that the door did not hand over is a fault, never a quiet pass
            None if subject.has_token() => Err(Denied::fault("a scope check was asked about a token the door did not hand over")),
            None => Ok(()),
        },
        Privilege::TokenGate => {
            let Some(u) = subject.user else { return Err(Denied::fault("a token gate needs the person")) };
            facts.token_gate(u, object.db).map_err(token_gate_denied)
        }
        Privilege::AgentWrite => {
            if subject.door == Door::Mcp {
                Err(Denied::denied("role", "A request made through the agent door never writes."))
            } else {
                Ok(())
            }
        }
        Privilege::AgentDefiner => {
            // only the agent door asks this; a Subject of another door is a bug of the caller, a fault like an unset fact
            if subject.door != Door::Mcp {
                return Err(Denied::fault("an agent's subroutine call was decided at a door that is not the agent door"));
            }
            if needs(object.runs_as, "runs_as")? {
                Err(Denied::new(403, "mcp.definer_rights", None, "That subroutine runs with definer rights, not as its caller. An agent can never ask for it."))
            } else {
                Ok(())
            }
        }
        Privilege::CorsCookie => {
            if needs(object.cross_cookie, "cross_cookie")? {
                Err(Denied::denied("role", "A request from another origin that carries the session cookie is refused. A browser app of another address signs in with OAuth and sends a bearer token, never the cookie."))
            } else {
                Ok(())
            }
        }
        Privilege::ProgramWrite => {
            let p = standing(subject, object)?;
            let rights = p.rights_for(object.file);
            if rights.has(Right::Update) || rights.has(Right::Create) {
                Ok(())
            } else {
                Err(Denied::denied("grant", format!("{} may not write it", p.actor())).program(ProgramRefusal::Grant))
            }
        }
        Privilege::ProgramFileEncrypted => {
            if needs(object.encrypted, "encrypted")? {
                Err(Denied::denied("field", format!("{} has encrypted fields, which a program cannot read or change: use the API", object.file)).program(ProgramRefusal::FileEncrypted))
            } else {
                Ok(())
            }
        }
        Privilege::ProgramDefiner => {
            // approval by digest (the approval's `definer`) and `runs_as` naming a role: the caller's grants are ignored
            let approved = needs(object.approved_definer, "approved_definer")?;
            let runs_as = needs(object.runs_as, "runs_as")?;
            if approved && runs_as {
                Ok(())
            } else {
                Err(Denied::denied("role", "This program has no approved definer rights.").program(ProgramRefusal::Definer))
            }
        }
        Privilege::ProgramOs => {
            // in this order: the door, the `os` grant, the approval.  The door step is `os_door_refused`, an exhaustive match: the
            // agent door reaches the grant test, where its principal (it lost `os` when it was made) is told it has none (F1).
            if os_door_refused(subject.door) {
                return Err(Denied::denied("role", "this kind of run never reaches the operating system").program(ProgramRefusal::Never));
            }
            let p = standing(subject, object)?;
            if !p.os {
                return Err(Denied::denied("grant", "the person has no os grant").program(ProgramRefusal::NoGrant));
            }
            if !needs(object.approved_os, "approved_os")? {
                return Err(Denied::denied("grant", "the program is not approved for the operating system").program(ProgramRefusal::NotApproved));
            }
            Ok(())
        }
        Privilege::JobRunAs => {
            let p = standing(subject, object)?;
            if p.token.is_none() && !p.elevated {
                Ok(())
            } else {
                Err(Denied::denied("role", "a job runs as its owner, never with a token and never in admin mode"))
            }
        }
    }
}

/// A fact the door must have set: unset is a fault, never a quiet "no".
fn needs(flag: Option<bool>, name: &str) -> Result<bool, Denied> {
    flag.ok_or_else(|| Denied::fault(format!("the door did not say whether the object is {}", name)))
}

fn app_not_found() -> Denied {
    Denied::not_found("app.not_found", "There is no such app that you may use. List the apps first.")
}

/// The principal a decision about a database stands on; none is the 404 of a database the person may not use.
fn standing<'a>(subject: &Subject<'a>, object: &Object) -> Result<&'a Principal, Denied> {
    subject.principal.ok_or_else(|| no_db(object.db))
}

fn db_level(subject: &Subject, min: Level, object: &Object) -> Result<(), Denied> {
    let p = standing(subject, object)?;
    if p.level < min {
        return Err(Denied::denied("role", must_be(min, object.db)));
    }
    Ok(())
}

/// `admin_mode`, with the db_admin arm (authz-b2 B2-6): a route marked `db_admin` also passes for the administrator of the object's
/// database - one that EXISTS (an entry naming no database is ignored, F2).  Every other answer is `admin_mode`'s.
fn admin_mode_of(subject: &Subject, object: &Object, facts: &dyn FactSource) -> Result<(), Denied> {
    match admin_mode(subject, object.admin_need) {
        Err(d) if object.db_admin_ok && !object.db.is_empty() && subject.db_admin_of(object.db) => match facts.db_exists(object.db) {
            Ok(true) => Ok(()),
            _ => Err(d),
        },
        r => r,
    }
}

/// The admin role's rule: no token, the admin role, admin mode.
/// The order (authz-b1 B6): token, any admin privilege, admin mode, then the door's own privilege.
fn admin_mode(subject: &Subject, need: AdminNeed) -> Result<(), Denied> {
    if subject.has_token() {
        return Err(Denied::denied("role", "An API token never carries admin rights. Administer from a signed-in session in admin mode."));
    }
    if !subject.is_admin() {
        return Err(Denied::denied("role", "This needs the admin role."));
    }
    if !subject.elevated {
        return Err(Denied::denied("admin_mode", "This is administration. Enter admin mode first with POST /api/v1/system/session/elevate, the admin password and a second-factor code."));
    }
    if !need.met_by(subject.privs()) {
        return Err(Denied::privilege(need));
    }
    Ok(())
}

/// The agent door's gates of a plain MCP token, in order: the API gates, the developer role, the person's ai flag, the database's
/// ai_enabled, the read scope.  Each refusal carries the note its audit entry says.
fn mcp_use(subject: &Subject, object: &Object, facts: &dyn FactSource) -> Result<(), Denied> {
    let (Some(u), Some(t)) = (subject.user, subject.token) else { return Err(Denied::fault("the agent door needs a person and a token")) };
    if let Err(r) = facts.token_gate(u, &t.db) {
        return Err(token_gate_denied(r).noted("api gate"));
    }
    if subject.standing_level() != Some(Level::Developer) {
        return Err(Denied::denied("role", "MCP serves the developer role only, and this token's person is not a developer in the token's database. Ask an administrator for the developer role.").noted("developer only"));
    }
    if !u.ai {
        return Err(Denied::closed("ai", "This person's ai flag is off. An administrator turns it on first.").noted("ai flag off"));
    }
    if !facts.ai_enabled(&t.db) {
        return Err(Denied::closed("ai_enabled", "AI agents are off in this database. An administrator turns on its ai_enabled setting first.").noted("ai_enabled off"));
    }
    if !t.has_scope("read") {
        return Err(Denied::denied("scope", "This token lacks the read scope. Make a token that has it.").noted("scope"));
    }
    let _ = object;
    Ok(())
}

/// What an app's access token needs at every request, after its authorization is known to stand and the person is not removed (those
/// are authentication: a 401 that stays at the door): the gates, each a 403 naming the switch, then the person's standing now.
fn oauth_gate(subject: &Subject, object: &Object, facts: &dyn FactSource) -> Result<(), Denied> {
    let (Some(u), Some(t)) = (subject.user, subject.token) else { return Err(Denied::fault("an app's gate needs a person and a token")) };
    let Some(o) = &t.oauth else { return Err(Denied::fault("an app's gate was asked about a token that is not an app's")) };
    // the gates, each a 403 naming the switch: oauth_enabled, the client, the person (an administrator's lock; the automatic lock-out
    // after wrong passwords touches NOTHING), api, api_enabled, and for the agent door ai and ai_enabled
    if !facts.oauth_enabled() {
        return Err(Denied::closed("oauth_enabled", "Signing in for apps is off. An administrator turns it on with `wmv oauth on`; the app's sign-in comes back with it."));
    }
    let client = match facts.oauth_client(object.client_id) {
        Ok(Some(c)) if !c.disabled => c,
        Ok(_) => return Err(Denied::closed("client", "This app's client is disabled or was removed. An administrator enables it with `wmv oauth client enable`.")),
        Err(e) => return Err(Denied::fault(e)),
    };
    // a client narrowed since the person agreed (a database, an audience or a person dropped) narrows what it already holds, at once
    if !client.dbs.iter().any(|d| *d == t.db) || !client.audiences.iter().any(|x| *x == o.audience) || (!client.people.is_empty() && !client.people.iter().any(|p| *p == u.name)) {
        return Err(Denied::closed("client", "An administrator has narrowed this app: it may not use this database, this audience or this person any more."));
    }
    if u.state == crate::model::State::Locked {
        return Err(Denied::closed("person_locked", "The person's account is locked by an administrator. The app's sign-in comes back when it is unlocked."));
    }
    if let Err(r) = facts.token_gate(u, &t.db) {
        return Err(token_gate_denied(r));
    }
    if o.audience == "mcp" {
        if !u.ai {
            return Err(Denied::closed("ai", "This person's ai flag is off. An administrator turns it on first."));
        }
        if !facts.ai_enabled(&t.db) {
            return Err(Denied::closed("ai_enabled", "AI agents are off in this database. An administrator turns on its ai_enabled setting first."));
        }
    }
    // the person's standing now: a role that is gone is 403 role (the authorization is revoked as the role is removed)
    if !u.grants.contains_key(&t.db) {
        return Err(Denied::denied("role", format!("The person has no role in {} any more. The app's sign-in there has ended.", t.db)));
    }
    Ok(())
}

/// The consent screens' gates, and the role they proved: `decide(OauthConsent)` without the level.  A closed gate or a missing
/// standing that would stop the token; `gate` names it and `detail` is the words for the person.  The role comes before the `ai`
/// flag here (MCP's third order, DF-61).
pub fn consent(subject: &Subject, object: &Object, facts: &dyn FactSource) -> Result<Level, Denied> {
    let Some(u) = subject.user else { return Err(Denied::fault("a consent gate needs a person")) };
    let db = object.db;
    if !object.people.is_empty() && !object.people.iter().any(|p| *p == u.name) {
        return Err(Denied::closed("people", "This app is limited to certain people, and you are not one of them."));
    }
    let Some(level) = facts.level_in(u, db) else {
        return Err(Denied::closed("role", format!("You have no role in {}, so there is nothing you could give an app there.", db)));
    };
    if let Err(r) = facts.token_gate(u, db) {
        let name = if r.code == "token.api_disabled" { "api_enabled" } else { "api" };
        return Err(Denied::closed(name, format!("The {} switch is off: {}", name, r.detail)));
    }
    if object.audience_name == "mcp" {
        if level != Level::Developer {
            return Err(Denied::closed("role", "An AI agent through MCP is for developers only, and you are not a developer in this database."));
        }
        if !u.ai {
            return Err(Denied::closed("ai", "Your ai flag is off, so an agent cannot act for you. An administrator turns it on first."));
        }
        if !facts.ai_enabled(db) {
            return Err(Denied::closed("ai_enabled", format!("AI agents are off in {} (its ai_enabled setting). An administrator turns it on first.", db)));
        }
    }
    Ok(level)
}

#[cfg(test)]
mod tests;
