// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! One run of a deployed program (BASIC design sections 8, 9 and 10): a fresh VM over the
//! deployment that was current when the run began, a fresh transaction session as the caller, the
//! caller's grants on every file access, definer rights for an approved `RUNS AS` subroutine, the
//! `os` double approval, the limits, and the output captured.

use crate::approve::{self, Approval};
use crate::deploy::Loaded;
use auth::authz::{decide, Door, NoFacts, Object, Privilege, ProgramRefusal, Subject};
use auth::{Level, Principal};
use basic_compile::{Kind, Program};
use basic_vm::{Access, CancelToken, Config, DbContext, Limits, Need, Outcome, OsDenied, OsPermit, OsSession, RunError, SharedBuffer, TagKind, Trust, Value, Vm};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Where the runner says a thing worth a line in the server's log: `(level, message)`.  A failure to write an audit entry is told this
/// way, once per run (DF-8, A5).
pub type LogHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// The most `read.refused` entries one run writes; past it the run counts, and writes one entry with the count when it ends (A4).
pub const MAX_READ_REFUSED: usize = 100;

/// What the process around the run knows: where the helper program is and where the data lives.
#[derive(Clone, Default)]
pub struct Env {
    /// The executable that answers `os-helper` (the `wmv` binary); None: no helper, no `os`.
    pub helper_exe: Option<PathBuf>,
    pub data_dir: PathBuf,
}

/// The caller's grants as the VM asks for them: per file, role AND narrowing; a file with
/// encrypted fields is out of reach (programs read the stored form, so they could not honour
/// masking, and they never decrypt).  Each answer is `authz::decide`'s (`program.file_encrypted`, then `file.read` /
/// `program.write` / `file.delete`), told back in the words a program has always been given.
struct PrincipalAccess {
    p: Principal,
    door: Door,
    encrypted: Arc<EncryptedFiles>,
    refusals: Arc<Refusals>,
}

/// The files a program may not touch because they have encrypted fields (clarification 21): the files that had one when the run began
/// and every file that has gained one since (DF-8, V3).  Shared by the run's principal access and the definer copies; it follows the
/// catalog's generation itself, so no signal from the VM is needed: when the generation has moved it is made again from the loaded
/// state UNION the live catalog rows (a change installs its state before it commits, and a state is only ever loaded from rows).
/// What `decide` is handed as `Object.encrypted`: the set is the programs crate's, the decision is `auth`'s (F9).
struct EncryptedFiles {
    set: RwLock<HashSet<String>>,
    seen: AtomicU64,
    catalog: Arc<catalog::Catalog>,
    store: Arc<store::ReadOnly>,
}

impl EncryptedFiles {
    fn new(initial: HashSet<String>, catalog: Arc<catalog::Catalog>, store: Arc<store::ReadOnly>) -> Arc<EncryptedFiles> {
        let d = Arc::new(EncryptedFiles { set: RwLock::new(initial), seen: AtomicU64::new(0), catalog, store });
        d.refresh();
        d
    }

    /// Looks again when the catalog has been installed again since the last look.  The generation is read BEFORE the rows, so a change
    /// that lands in between is seen at the next use.
    fn refresh(&self) {
        let g = self.catalog.generation();
        if g == self.seen.load(Ordering::SeqCst) {
            return;
        }
        let mut now: Vec<String> = self.catalog.state().files.values().filter(|m| !m.row.encrypted.is_empty()).map(|m| m.row.name.clone()).collect();
        if let Ok(rows) = catalog::filerec::list(self.store.as_ref()) {
            now.extend(rows.into_iter().filter(|(r, _)| !r.encrypted.is_empty()).map(|(r, _)| r.name));
        }
        self.set.write().unwrap_or_else(|e| e.into_inner()).extend(now);
        self.seen.store(g, Ordering::SeqCst);
    }

    fn contains(&self, file: &str) -> bool {
        self.refresh();
        self.set.read().unwrap_or_else(|e| e.into_inner()).contains(file)
    }
}

/// What one run's refusals share: which `read.refused` entries were written (one per program, file and refusal), how many past the cap
/// were only counted, the log hook and whether it has spoken (once per run).
struct RunAudit {
    seen: Mutex<AuditState>,
    warned: AtomicBool,
    log: Option<LogHook>,
}

#[derive(Default)]
struct AuditState {
    keys: HashSet<(String, String, String)>,
    written: usize,
    over: u64,
}

/// Where a refused access of a run is noted: one entry in the database's audit trail (who, which door - a call, a form, a job -, which
/// program and file, what was wanted, the refusal's code; never a value).  A WRITE or DELETE: one entry for each attempt
/// (`write.refused`).  A READ: one for each program, file and refusal, at most `MAX_READ_REFUSED` in a run, then the count in one entry
/// when the run ends (`read.refused`).  A failure to write an entry never changes the program's refusal; it is logged once per run.
struct Refusals {
    journals: Arc<journal::Journals>,
    catalog: Arc<catalog::Catalog>,
    database: String,
    /// The person (or token) the run is for, and the run's `why`: the actor of an entry names a program beside them (A3).
    who: String,
    why: String,
    client: String,
    program: String,
    /// The door: the first word of the run's `why` ("call", "form", "job").
    door: String,
    audit: Arc<RunAudit>,
}

impl Refusals {
    /// The same run's refusals as a program of its own: a definer-rights subroutine's refusal is recorded under ITS name (A3).
    fn for_program(&self, program: &str) -> Refusals {
        Refusals {
            journals: self.journals.clone(),
            catalog: self.catalog.clone(),
            database: self.database.clone(),
            who: self.who.clone(),
            why: self.why.clone(),
            client: self.client.clone(),
            program: program.to_string(),
            door: self.door.clone(),
            audit: self.audit.clone(),
        }
    }

    fn actor(&self) -> String {
        format!("{} (program {}, {})", self.who, self.program, self.why)
    }

    fn append(&self, ks: u32, id: &str, action: journal::audit::Action, note: auth::Note) {
        self.append_full(ks, id, action, journal::audit::Outcome::Denied, note);
    }

    fn append_full(&self, ks: u32, id: &str, action: journal::audit::Action, outcome: journal::audit::Outcome, note: auth::Note) {
        let entry = journal::audit::Entry {
            time_ms: journal::audit::now_ms(),
            session: 0,
            actor: self.actor(),
            client: self.client.clone(),
            database: self.database.clone(),
            file: ks,
            record_id: id.as_bytes().to_vec(),
            fields: Vec::new(),
            action,
            outcome,
            before: None,
            after: Some(note.to_json().to_text().into_bytes()),
        };
        if let Err(e) = self.journals.record(entry) {
            // best effort: the refusal stands whether or not it could be written down; the log hears of it once per run (A5)
            if !self.audit.warned.swap(true, Ordering::SeqCst) {
                if let Some(l) = &self.audit.log {
                    l("warn", &format!("an audit entry for a refused access could not be written (database {}, program {}): {}", self.database, self.program, e));
                }
            }
        }
    }

    /// `code` is what the VM gave the program: `sys.permission.denied` or `permission.denied`.
    fn note(&self, file: &str, need: Need, id: &str, code: &str) {
        let ks = self.catalog.state().file(file).ok().flatten().map_or(0, |m| m.row.ks);
        match need {
            Need::Read => {
                {
                    let mut st = self.audit.seen.lock().unwrap_or_else(|e| e.into_inner());
                    if st.keys.contains(&(self.program.clone(), file.to_string(), code.to_string())) {
                        return;
                    }
                    if st.written >= MAX_READ_REFUSED {
                        st.over += 1;
                        return;
                    }
                    st.keys.insert((self.program.clone(), file.to_string(), code.to_string()));
                    st.written += 1;
                }
                let note = auth::Note::new("read.refused", format!("a read of {} by program {} was refused: {}", file, self.program, code))
                    .s("door", &self.door)
                    .s("file", file)
                    .s("program", &self.program)
                    .s("refusal", code)
                    .n("status", 403)
                    .s("access", "read");
                self.append(ks, id, journal::audit::Action::Read, note);
            }
            Need::Write | Need::Delete => {
                let (action, word) = if need == Need::Delete { (journal::audit::Action::Delete, "delete") } else { (journal::audit::Action::Write, "write") };
                let note = auth::Note::new("write.refused", format!("a {} of {} by program {} was refused: {}", word, file, self.program, code))
                    .s("door", &self.door)
                    .s("file", file)
                    .s("program", &self.program)
                    .s("refusal", code)
                    .n("status", 403)
                    .s("access", word);
                self.append(ks, id, action, note);
            }
        }
    }

    /// The os-helper of this run was ended by the kernel's system-call filter (SIGSYS, DF-24 F4): one entry naming the run and the program.
    fn helper_killed(&self) {
        // a filter kill is a probable attack: one error line in the server's log EVERY time, whatever the journal write does
        if let Some(l) = &self.audit.log {
            l("error", &format!("the os-helper of program {} (database {}) was ended by the system-call filter (SIGSYS)", self.program, self.database));
        }
        let note = auth::Note::new("os.helper.killed", format!("the helper process of program {} was ended by the system-call filter (SIGSYS)", self.program))
            .s("door", &self.door)
            .s("program", &self.program)
            .s("why", &self.why)
            .n("status", 500);
        self.append_full(0, "", journal::audit::Action::Read, journal::audit::Outcome::Failed, note);
    }

    /// When the run ends: the one entry that says how many reads refused past the cap were not each audited (A4).
    fn finish(&self) {
        let n = self.audit.seen.lock().unwrap_or_else(|e| e.into_inner()).over;
        if n == 0 {
            return;
        }
        let note = auth::Note::new("read.refused", format!("{} further reads refused to program {} or the programs it called in this run were not each audited", n, self.program))
            .s("door", &self.door)
            .s("file", "*")
            .s("program", &self.program)
            .n("count", n)
            .n("status", 403)
            .s("access", "read");
        self.append(0, "", journal::audit::Action::Read, note);
    }
}

/// Ends the run's audit on every way out of `run_inner`.
struct EndAudit(Arc<Refusals>);

impl Drop for EndAudit {
    fn drop(&mut self) {
        self.0.finish();
    }
}

fn refuse_encrypted(file: &str) -> String {
    format!("{} has encrypted fields, which a program cannot read or change: use the API", file)
}

/// `program.file_encrypted` for one file of a run: refused with the program's own sentence (from the refusal's TYPE, never from the
/// words `Denied` carries); a fault of the decision (not reachable: the door says whether the file is encrypted) keeps its words.
fn encrypted_test(door: Door, db: &str, file: &str, encrypted: &EncryptedFiles) -> Result<(), String> {
    decide(&Subject::at_door(door), Privilege::ProgramFileEncrypted, &Object::db(db).file(file).encrypted(encrypted.contains(file)), &NoFacts).map_err(|d| match d.refusal {
        Some(ProgramRefusal::FileEncrypted) => refuse_encrypted(file),
        _ => d.detail,
    })
}

impl Access for PrincipalAccess {
    fn allow(&self, file: &str, need: Need) -> Result<(), String> {
        self.allow_id(file, need, "")
    }

    fn refused(&self, file: &str, need: Need, id: &str, code: &str) {
        self.refusals.note(file, need, id, code);
    }

    fn allow_id(&self, file: &str, need: Need, _id: &str) -> Result<(), String> {
        // two decisions per operation, in today's order: the encrypted-file test, then the caller's grant (F9)
        let db = self.refusals.database.as_str();
        encrypted_test(self.door, db, file, &self.encrypted)?;
        // a program's WRITE creates or replaces: either right allows it (the program does not say which before it writes)
        let (privilege, word) = match need {
            Need::Read => (Privilege::FileRead, "read"),
            Need::Write => (Privilege::ProgramWrite, "write"),
            Need::Delete => (Privilege::FileDelete, "delete"),
        };
        decide(&Subject::of_principal(self.door, &self.p), privilege, &Object::db(db).file(file), &NoFacts).map_err(|d| {
            if d.refusal == Some(ProgramRefusal::Grant) || d.reason == Some("grant") {
                format!("{} may not {} it", self.p.actor(), word)
            } else {
                d.detail
            }
        })
    }
}

/// Definer rights: the rights of the role the subroutine declared, which are every right on every file whose fields are not
/// encrypted (both roles hold every right before a grant narrows it, and a definer run has no grant).
struct RoleAccess {
    door: Door,
    encrypted: Arc<EncryptedFiles>,
    refusals: Arc<Refusals>,
}

impl Access for RoleAccess {
    fn allow(&self, file: &str, need: Need) -> Result<(), String> {
        self.allow_id(file, need, "")
    }

    fn refused(&self, file: &str, need: Need, id: &str, code: &str) {
        self.refusals.note(file, need, id, code);
    }

    fn allow_id(&self, file: &str, _need: Need, _id: &str) -> Result<(), String> {
        encrypted_test(self.door, &self.refusals.database, file, &self.encrypted)
    }
}

struct DbTrust {
    approvals: Vec<Approval>,
    /// The caller and the door the run came through: what `program.definer` and `program.os` are decided for.
    principal: Principal,
    door: Door,
    env: Env,
    encrypted: Arc<EncryptedFiles>,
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
        // approval by digest (the approval's `definer`) and a `runs_as` that names a role; a `runs_as` naming no role falls back to the
        // caller's grants, as it always has.  The caller's grants play no part in the decision.
        let approved = self.approval_for(prog).is_some_and(|a| a.definer);
        let names_a_role = prog.runs_as.as_deref().and_then(Level::parse_role).is_some();
        let object = Object::db(&self.refusals.database).program(&prog.name).approved_definer(approved).runs_as(names_a_role);
        decide(&Subject::of_principal(self.door, &self.principal), Privilege::ProgramDefiner, &object, &NoFacts).ok()?;
        // a refusal in a definer's subroutine is recorded under the subroutine's own name (A3)
        let name = if prog.name.is_empty() { self.refusals.program.clone() } else { prog.name.clone() };
        Some(Arc::new(RoleAccess { door: self.door, encrypted: self.encrypted.clone(), refusals: Arc::new(self.refusals.for_program(&name)) }))
    }

    fn os_permit(&self, prog: &Program) -> Result<OsPermit, OsDenied> {
        // the door, the `os` grant, the approval: `decide(program.os)`'s order, told back as the three refusals a program knows
        let approval = self.approval_for(prog).filter(|a| a.os);
        let object = Object::db(&self.refusals.database).program(&prog.name).approved_os(approval.is_some());
        decide(&Subject::of_principal(self.door, &self.principal), Privilege::ProgramOs, &object, &NoFacts).map_err(|d| match d.refusal {
            Some(ProgramRefusal::NoGrant) => OsDenied::NoGrant,
            Some(ProgramRefusal::NotApproved) => OsDenied::NotApproved,
            // the form handler's door: the VM's own gate (`no_os`) stops such a run first, so this is not reached today
            Some(ProgramRefusal::Never) => OsDenied::Never("this kind of run never reaches the operating system".into()),
            _ => OsDenied::Never(d.detail),
        })?;
        match approval {
            Some(a) => Ok(OsPermit { program: a.name.clone(), hash: prog.source_hash, paths: a.paths.clone() }),
            None => Err(OsDenied::NotApproved),
        }
    }

    fn os_spawn(&self, permit: &OsPermit) -> Result<Box<dyn OsSession>, String> {
        let exe = self.env.helper_exe.as_ref().ok_or("this server has no helper program configured")?;
        let refusals = self.refusals.for_program(&permit.program);
        crate::oshelper::spawn(exe, permit, Some(Box::new(move || refusals.helper_killed())))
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
    /// The door the run came through (X12): callProgram is the API, or the agent door when MCP asked; a job is `Job`; a form's handler
    /// is `FormHandler` and never reaches the operating system.  `program.os` is decided for it, and the VM's `no_os` follows it.
    pub door: Door,
    pub cancel: Option<CancelToken>,
    /// Who the audit trail names beside the program: "job nightly", "call", ...
    pub why: &'a str,
    /// The run-as person's own locale, for `session.locale` only (informative: a program formats in `formats.locale` unless it passes
    /// this on purpose - L5, L6).
    pub user_locale: Option<String>,
    /// Where the runner logs a failure to write an audit entry of a refused access (once per run); None logs nowhere.
    pub log: Option<LogHook>,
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
    // (DF-27, FD27-14: a program that no longer compiles under this version says so, with the code - never source text - and not that
    // there is no such program)
    // (DF-55: a program a catalog change holds says `sys.program.broken` - the run never starts - with its code only)
    if let Some(code) = req.loaded.deployment.broken(&req.program).filter(|c| basic_check::catalog_dependent(c)) {
        return Err(RunFailure::Start(format!("sys.program.broken: the program {} is held and does not run ({}): a catalog change broke it", req.program, code)));
    }
    let Some(prog) = req.loaded.deployment.get(&req.program) else {
        return Err(RunFailure::Start(match approve::compile_problem(&req.loaded, &req.program) {
            Some(code) if !code.is_empty() => format!("the deployed program {} did not compile under this version of wmv ({}): check its source with `wmv basic check`", req.program, code),
            _ => format!("there is no deployed program {}", req.program),
        }));
    };
    if !matches!(prog.kind, Kind::Program | Kind::Subroutine) {
        return Err(RunFailure::Start(format!("{} is a function: call it from a program", req.program)));
    }
    // (V3) the files with encrypted fields: those the caller named, and every file that gains one while the run goes on
    let encrypted = EncryptedFiles::new(req.denied_files.iter().cloned().collect(), req.db.catalog().clone(), req.db.store().clone());
    let approvals = approve::list(req.db.store().as_ref()).map_err(RunFailure::Start)?;
    let refusals = Arc::new(Refusals {
        journals: req.db.journals().clone(),
        catalog: req.db.catalog().clone(),
        database: req.db.name().to_string(),
        who: req.principal.actor(),
        why: req.why.to_string(),
        client: req.client.to_string(),
        program: req.program.clone(),
        door: req.why.split_whitespace().next().unwrap_or("program").to_string(),
        audit: Arc::new(RunAudit { seen: Mutex::new(AuditState::default()), warned: AtomicBool::new(false), log: req.log.clone() }),
    });
    // the count of reads refused past the cap is written when the run ends, whichever way it ends (A4)
    let _end = EndAudit(refusals.clone());
    // the door step of `program.os`, asked once at the start of the run: a form handler's run never reaches the operating system.  The VM
    // enforces it (`no_os`, with its own message) before it asks the trust; the grant and the approval are asked at an `os` call.
    let door_never = auth::authz::os_door_refused(req.door);
    let trust = Arc::new(DbTrust { approvals, principal: req.principal.clone(), door: req.door, env: req.env.clone(), encrypted: encrypted.clone(), refusals: refusals.clone() });
    let cfg = Config {
        limits: req.limits.clone(),
        clock: basic_vm::Clock { unix_seconds: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0), utc_offset_seconds: req.utc_offset },
        api_run: true,
        no_os: door_never,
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
    // DF-74: the files the run's principal may read (what a refusal's text may name) - the invoker's, whatever frame writes
    let principal_access = Arc::new(PrincipalAccess { p: req.principal.clone(), door: req.door, encrypted, refusals });
    let seen: txn::Readable = {
        let a = principal_access.clone();
        Arc::new(move |file: &str| a.allow(file, Need::Read).is_ok())
    };
    let was_within = within.is_some();
    // (S2) a form handler's run goes through the form's own session: its predicate is saved here and put back when the run ends
    let mut saved: Option<(Option<txn::Readable>, Option<txn::Readable>)> = None;
    match within.take() {
        Some(mut session) => {
            saved = Some((session.readable(), session.write_access()));
            session.set_readable(Some(seen));
            vm.set_db_within(DbContext { db: req.db.txn().clone(), session, catalog: req.db.catalog().clone() })
        }
        None => {
            let mut session = req.db.session();
            session.set_identity(&format!("{} (program {}, {})", req.principal.actor(), req.program, req.why), req.client);
            session.set_readable(Some(seen));
            vm.set_db(DbContext { db: req.db.txn().clone(), session, catalog: req.db.catalog().clone() });
        }
    }
    // The entry program may itself be a definer-rights subroutine (an approved RUNS AS).
    let entry_access: Arc<dyn Access> = match trust.definer(&prog) {
        Some(a) if prog.runs_as.is_some() => a,
        _ => principal_access,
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
        if let (Some(s), Some((readable, write))) = (within.as_mut(), saved) {
            s.set_readable(readable);
            s.set_write_access(write);
        }
    }
    match ran {
        Ok(Outcome::Finished) => {}
        Err(e) => return Err(RunFailure::Vm(e)),
    }
    let params = (0..prog.params.len()).map(|i| if vm.arg_unassigned(i) { None } else { vm.out_arg(i) }).collect();
    Ok(RunResult { output: out.text(), params, warnings: vm.warnings().to_vec() })
}
