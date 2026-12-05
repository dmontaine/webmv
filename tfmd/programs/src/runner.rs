// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! One run of a deployed program (BASIC design sections 8, 9 and 10): a fresh VM over the
//! deployment that was current when the run began, a fresh transaction session as the caller, the
//! caller's grants on every file access, definer rights for an approved `RUNS AS` subroutine, the
//! `os` double approval, the limits, and the output captured.

use crate::approve::{self, Approval};
use crate::deploy::Loaded;
use auth::{Level, Principal, Right, Rights};
use basic_compile::{Kind, Program};
use basic_vm::{Access, CancelToken, Config, DbContext, Limits, Need, Outcome, OsDenied, OsPermit, OsSession, RunError, SharedBuffer, TagKind, Trust, Value, Vm};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// What the process around the run knows: where the helper program is and where the data lives.
#[derive(Clone, Default)]
pub struct Env {
    /// The executable that answers `os-helper` (the `wmv` binary); None: no helper, no `os`.
    pub helper_exe: Option<PathBuf>,
    pub data_dir: PathBuf,
}

/// The caller's grants as the VM asks for them: per file, role AND narrowing; a file with
/// encrypted fields is out of reach (programs read the stored form, so they could not honour
/// masking, and they never decrypt).
struct PrincipalAccess {
    p: Principal,
    denied: HashSet<String>,
    refusals: Arc<Refusals>,
}

/// Where a refused WRITE or DELETE of a run is noted: one entry in the database's audit trail for each attempt (who, which door - a
/// call, a job -, which program and file, the refusal's code; never a value).
struct Refusals {
    journals: Arc<journal::Journals>,
    catalog: Arc<catalog::Catalog>,
    database: String,
    actor: String,
    client: String,
    program: String,
    /// The door: the first word of the run's `why` ("call", "job").
    door: String,
}

impl Refusals {
    fn note(&self, file: &str, need: Need, id: &str) {
        if need == Need::Read {
            return;
        }
        let ks = self.catalog.state().file(file).ok().flatten().map_or(0, |m| m.row.ks);
        let (action, word) = if need == Need::Delete { (journal::audit::Action::Delete, "delete") } else { (journal::audit::Action::Write, "write") };
        let note = auth::Note::new("write.refused", format!("a {} of {} by program {} was refused: permission.denied", word, file, self.program))
            .s("door", &self.door)
            .s("file", file)
            .s("program", &self.program)
            .s("refusal", "permission.denied")
            .n("status", 403);
        let entry = journal::audit::Entry {
            time_ms: journal::audit::now_ms(),
            session: 0,
            actor: self.actor.clone(),
            client: self.client.clone(),
            database: self.database.clone(),
            file: ks,
            record_id: id.as_bytes().to_vec(),
            fields: Vec::new(),
            action,
            outcome: journal::audit::Outcome::Denied,
            before: None,
            after: Some(note.to_json().to_text().into_bytes()),
        };
        let _ = self.journals.record(entry);
    }
}

fn refuse_encrypted(file: &str) -> String {
    format!("{} has encrypted fields, which a program cannot read or change: use the API", file)
}

impl Access for PrincipalAccess {
    fn allow(&self, file: &str, need: Need) -> Result<(), String> {
        self.allow_id(file, need, "")
    }

    fn allow_id(&self, file: &str, need: Need, id: &str) -> Result<(), String> {
        if self.denied.contains(file) {
            self.refusals.note(file, need, id);
            return Err(refuse_encrypted(file));
        }
        let (right, word) = match need {
            Need::Read => (Right::Read, "read"),
            Need::Write => (Right::Update, "write"),
            Need::Delete => (Right::Delete, "delete"),
        };
        // a program's WRITE creates or replaces: either right allows it (the program does not say which before it writes)
        let rights = self.p.rights_for(file);
        if rights.has(right) || (need == Need::Write && rights.has(Right::Create)) {
            Ok(())
        } else {
            self.refusals.note(file, need, id);
            Err(format!("{} may not {} it", self.p.actor(), word))
        }
    }
}

/// Definer rights: the rights of the role the subroutine declared.
struct RoleAccess {
    level: Level,
    denied: HashSet<String>,
    refusals: Arc<Refusals>,
}

impl Access for RoleAccess {
    fn allow(&self, file: &str, need: Need) -> Result<(), String> {
        self.allow_id(file, need, "")
    }

    fn allow_id(&self, file: &str, need: Need, id: &str) -> Result<(), String> {
        if self.denied.contains(file) {
            self.refusals.note(file, need, id);
            return Err(refuse_encrypted(file));
        }
        let right = match need {
            Need::Read => Right::Read,
            Need::Write => Right::Update,
            Need::Delete => Right::Delete,
        };
        if Rights::of_level(self.level).has(right) {
            Ok(())
        } else {
            self.refusals.note(file, need, id);
            Err(format!("the definer's role {} may not {}", self.level.name(), match need {
                Need::Read => "read it",
                Need::Write => "write it",
                Need::Delete => "delete from it",
            }))
        }
    }
}

struct DbTrust {
    approvals: Vec<Approval>,
    os_grant: bool,
    allow_os: bool,
    env: Env,
    denied: HashSet<String>,
    refusals: Arc<Refusals>,
}

impl DbTrust {
    fn approval_for(&self, prog: &Program) -> Option<&Approval> {
        let d = crate::hex(&prog.digest);
        self.approvals.iter().find(|a| a.digest == d)
    }
}

impl Trust for DbTrust {
    fn definer(&self, prog: &Program) -> Option<Arc<dyn Access>> {
        let a = self.approval_for(prog)?;
        if !a.definer {
            return None;
        }
        let level = Level::parse_role(prog.runs_as.as_deref()?)?;
        Some(Arc::new(RoleAccess { level, denied: self.denied.clone(), refusals: self.refusals.clone() }))
    }

    fn os_permit(&self, prog: &Program) -> Result<OsPermit, OsDenied> {
        if !self.allow_os {
            return Err(OsDenied::Never("this kind of run never reaches the operating system".into()));
        }
        if !self.os_grant {
            return Err(OsDenied::NoGrant);
        }
        match self.approval_for(prog) {
            Some(a) if a.os => Ok(OsPermit { program: a.name.clone(), hash: prog.source_hash, paths: a.paths.clone() }),
            _ => Err(OsDenied::NotApproved),
        }
    }

    fn os_spawn(&self, permit: &OsPermit) -> Result<Box<dyn OsSession>, String> {
        let exe = self.env.helper_exe.as_ref().ok_or("this server has no helper program configured")?;
        crate::oshelper::spawn(exe, permit)
    }
}

/// A value for a parameter of the main program.
#[derive(Debug, Clone)]
pub enum ArgVal {
    Text(String),
    /// A date, time or datetime in its ISO form: the program sees a tagged value.
    Tag(TagKind, String),
}

pub struct RunRequest<'a> {
    pub db: &'a db::Database,
    pub loaded: Arc<Loaded>,
    pub program: String,
    /// One per parameter of the main program; None leaves it unassigned (an OUT parameter).
    pub args: Vec<Option<ArgVal>>,
    pub principal: &'a Principal,
    pub client: &'a str,
    pub limits: Limits,
    pub utc_offset: i32,
    pub env: &'a Env,
    /// Files with encrypted fields (programs may not touch them).
    pub denied_files: Vec<String>,
    /// False for runs that never get `os` (triggers, computed fields).
    pub allow_os: bool,
    pub cancel: Option<CancelToken>,
    /// Who the audit trail names beside the program: "job nightly", "call", ...
    pub why: &'a str,
    /// The run-as person's own locale, for `session.locale` only (informative: a program formats in `formats.locale` unless it passes
    /// this on purpose - L5, L6).
    pub user_locale: Option<String>,
}

pub struct RunResult {
    pub output: String,
    /// The final value of every parameter of the main program, as text (None: never assigned).
    pub params: Vec<Option<String>>,
    pub warnings: Vec<String>,
}

pub enum RunFailure {
    /// A run-time error of the program (or a limit, a refusal): code, line and stack.
    Vm(RunError),
    /// The run could not start: no such program, wrong kind, no database.
    Start(String),
}

/// Runs one program.  The caller's transaction session is new for this run and gone at its end,
/// so every lock it took is released.
pub fn run(req: RunRequest) -> Result<RunResult, RunFailure> {
    run_inner(req, &mut None)
}

/// Runs one program INSIDE the caller's transaction: `session` is the caller's session, already
/// in its transaction.  What the program writes is part of that transaction (the caller commits
/// or rolls it back), its own transactions are savepoints above it, and an error of the program
/// leaves the caller's transaction as the caller must find it - open - to roll back.  The session
/// is always handed back.
pub fn run_within(req: RunRequest, session: txn::Session) -> (Result<RunResult, RunFailure>, txn::Session) {
    let mut slot = Some(session);
    let r = run_inner(req, &mut slot);
    (r, slot.expect("the session is handed back"))
}

fn run_inner(req: RunRequest, within: &mut Option<txn::Session>) -> Result<RunResult, RunFailure> {
    let prog = req.loaded.deployment.get(&req.program).ok_or_else(|| RunFailure::Start(format!("there is no deployed program {}", req.program)))?;
    if !matches!(prog.kind, Kind::Program | Kind::Subroutine) {
        return Err(RunFailure::Start(format!("{} is a function: call it from a program", req.program)));
    }
    let denied: HashSet<String> = req.denied_files.iter().cloned().collect();
    let approvals = approve::list(req.db.store().as_ref()).map_err(RunFailure::Start)?;
    let refusals = Arc::new(Refusals {
        journals: req.db.journals().clone(),
        catalog: req.db.catalog().clone(),
        database: req.db.name().to_string(),
        actor: format!("{} (program {}, {})", req.principal.actor(), req.program, req.why),
        client: req.client.to_string(),
        program: req.program.clone(),
        door: req.why.split_whitespace().next().unwrap_or("program").to_string(),
    });
    let trust = Arc::new(DbTrust { approvals, os_grant: req.principal.os, allow_os: req.allow_os, env: req.env.clone(), denied: denied.clone(), refusals: refusals.clone() });
    let cfg = Config {
        limits: req.limits.clone(),
        clock: basic_vm::Clock { unix_seconds: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0), utc_offset_seconds: req.utc_offset },
        api_run: true,
        no_os: !req.allow_os,
        user_locale: req.user_locale.clone(),
        ..Default::default()
    };
    let mut vm = Vm::new(cfg, req.loaded.deployment.clone(), prog.clone(), Vec::new());
    for (i, a) in req.args.iter().enumerate() {
        if let Some(a) = a {
            vm.set_arg(
                i,
                match a {
                    ArgVal::Text(t) => Value::Str(t.clone()),
                    ArgVal::Tag(k, t) => Value::Tag(k.clone(), t.clone()),
                },
            );
        }
    }
    let was_within = within.is_some();
    match within.take() {
        Some(session) => vm.set_db_within(DbContext { db: req.db.txn().clone(), session, catalog: req.db.catalog().clone() }),
        None => {
            let mut session = req.db.session();
            session.set_identity(&format!("{} (program {}, {})", req.principal.actor(), req.program, req.why), req.client);
            vm.set_db(DbContext { db: req.db.txn().clone(), session, catalog: req.db.catalog().clone() });
        }
    }
    // The entry program may itself be a definer-rights subroutine (an approved RUNS AS).
    let entry_access: Arc<dyn Access> = match trust.definer(&prog) {
        Some(a) if prog.runs_as.is_some() => a,
        _ => Arc::new(PrincipalAccess { p: req.principal.clone(), denied, refusals }),
    };
    vm.set_access(entry_access);
    vm.set_trust(trust);
    let out = SharedBuffer::new();
    vm.set_output(Box::new(out.clone()));
    if let Some(c) = req.cancel {
        vm.set_cancel(c);
    }
    let ran = vm.run();
    if was_within {
        *within = vm.take_db().map(|d| d.session);
    }
    match ran {
        Ok(Outcome::Finished) => {}
        Err(e) => return Err(RunFailure::Vm(e)),
    }
    let params = (0..prog.params.len()).map(|i| if vm.arg_unassigned(i) { None } else { vm.out_arg(i) }).collect();
    Ok(RunResult { output: out.text(), params, warnings: vm.warnings().to_vec() })
}
