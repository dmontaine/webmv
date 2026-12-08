// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The VM as the evaluator of computed fields (query design section 1, names stage 6): the catalog builds
//! each formula into a BASIC function; this runs it. A run is read-only (it reads nothing but the values it is
//! given - the record's fields, the rows of a group, the values a path of refs ends at - and never writes, deletes,
//! locks for update or EXECUTEs), has the time that is left of the caller's query as its limit (the VM checks the
//! deadline at every call and back-edge, so the query's time limit cancels it), a step budget (`formula_steps`), a small
//! memory and output allowance, and the one clock of the database's time zone. A `safe` function the formula calls is
//! looked up in the deployment installed here: its module is `use`d by the function the formula is.

use crate::*;
use basic_compile::{compile, CompileOptions, Deployment, Program};
use catalog::computed::{Arg, Built, Evaluator, ScopeInfo, Tag};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub struct VmEvaluator {
    /// The programs computed fields may call when their database (catalog scope) has no deployment of its own.
    deployment: RwLock<Arc<Deployment>>,
    /// One deployment per catalog scope (one per database a server serves).
    scoped: RwLock<HashMap<u64, Arc<Deployment>>>,
    /// What each scope's programs give formulas (the safe functions, the modules' sources).
    infos: RwLock<HashMap<u64, ScopeInfo>>,
    cache: Mutex<HashMap<u64, Arc<Program>>>,
}

fn info_of(d: &Deployment) -> ScopeInfo {
    let sources = d.sources();
    let mut safe = Vec::new();
    for (module, src) in sources.iter() {
        for (f, _) in basic_check::formula::safe_functions_of(src) {
            safe.push((f, module.clone()));
        }
    }
    ScopeInfo { safe, sources }
}

impl VmEvaluator {
    pub fn new(deployment: Deployment) -> VmEvaluator {
        let info = info_of(&deployment);
        let ev = VmEvaluator { deployment: RwLock::new(Arc::new(deployment)), scoped: RwLock::new(HashMap::new()), infos: RwLock::new(HashMap::new()), cache: Mutex::new(HashMap::new()) };
        ev.infos.write().unwrap_or_else(|e| e.into_inner()).insert(0, info);
        ev
    }

    /// Replaces the programs computed fields may call.
    pub fn set_deployment(&self, d: Deployment) {
        self.infos.write().unwrap_or_else(|e| e.into_inner()).insert(0, info_of(&d));
        *self.deployment.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(d);
    }

    /// Replaces the programs the computed fields of one database (catalog `scope`) may call: the
    /// database's current deployment, set at every deploy and at open.
    pub fn set_scope_deployment(&self, scope: u64, d: Arc<Deployment>) {
        self.infos.write().unwrap_or_else(|e| e.into_inner()).insert(scope, info_of(&d));
        self.scoped.write().unwrap_or_else(|e| e.into_inner()).insert(scope, d);
    }

    fn info(&self, scope: u64) -> ScopeInfo {
        let m = self.infos.read().unwrap_or_else(|e| e.into_inner());
        m.get(&scope).or_else(|| m.get(&0)).cloned().unwrap_or_default()
    }

    fn program(&self, b: &Built, scope: u64, info: &ScopeInfo) -> Result<Arc<Program>, String> {
        let mods = catalog::computed::formula_modules(b, info);
        let source = basic_check::formula::with_uses(&b.source, &mods);
        // the same formula over other modules is another program
        let key = basic_compile::hash(&format!("{}\u{0}{}\u{0}{}", source, scope, mods.iter().map(|m| info.sources.get(m).map(|s| basic_compile::hash(s)).unwrap_or(0).to_string()).collect::<Vec<_>>().join(",")));
        if let Some(p) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(p.clone());
        }
        let mut o = CompileOptions::default();
        o.check.project = basic_check::Project::from_sources(info.sources.clone());
        // df50 S10: the modules are the live deployment's.  A new deployment was checked strictly (it has no new-rule hits, so this changes
        // nothing for it); a function only the new rules refuse is an older deployment's, and the field over it keeps its answer
        // (B0282: it runs unmarked).  The run stays `read_only` / `no_os` whatever the checker says.
        o.check.legacy_safe = true;
        let c = compile(&b.label, &source, &o).map_err(|ds| ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>().join("; "))?;
        let p = Arc::new(c.program);
        let mut m = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 10_000 {
            m.clear();
        }
        m.insert(key, p.clone());
        Ok(p)
    }

    fn answer(&self, b: &Built, args: Vec<Arg>, limit: Duration, utc_offset: i32, scope: u64) -> Result<(String, bool), String> {
        let info = self.info(scope);
        // a formula calls `safe` functions only: the deployment it runs in must still say each one is
        for (name, _) in &b.externals {
            if !info.safe.iter().any(|(n, _)| n == name) {
                return Err(format!("{} is not a safe function of this database's programs: a formula may call only a `safe function` of a module", name));
            }
        }
        let prog = self.program(b, scope, &info)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let cfg = Config {
            limits: Limits {
                time: Some(limit),
                // a field marked heavy (and so holding a heavy slot) gets the full memory of a run; every other formula the light allowance
                memory: if catalog::computed::heavy_now() { limits::RUN_MEMORY_BYTES } else { limits::LIGHT_RUN_BYTES },
                output: limits::COMPUTED_OUTPUT_BYTES,
                call_depth: limits::COMPUTED_CALL_DEPTH,
                gosub_depth: limits::COMPUTED_GOSUB_DEPTH,
                steps: Some(limits::FORMULA_STEPS),
            },
            clock: Clock { unix_seconds: now, utc_offset_seconds: utc_offset },
            read_only: true,
            no_os: true,
            api_run: true,
            ..Default::default()
        };
        let dep = match self.scoped.read().unwrap_or_else(|e| e.into_inner()).get(&scope) {
            Some(d) => d.clone(),
            None => self.deployment.read().unwrap_or_else(|e| e.into_inner()).clone(),
        };
        let mut vm = Vm::new(cfg, dep, prog, Vec::new());
        for (i, a) in args.into_iter().enumerate() {
            let v = match a.tag {
                Tag::None => Value::Str(a.text),
                Tag::Json => Value::Tag(TagKind::Json, a.text),
                Tag::Invalid => Value::Invalid(a.text),
                Tag::Date => vm.typed_read(FieldType::Date, a.text),
                Tag::Time => vm.typed_read(FieldType::Time, a.text),
                Tag::DateTime => vm.typed_read(FieldType::DateTime, a.text),
                Tag::Dec(s) => vm.typed_read(FieldType::Number { scale: s }, a.text),
            };
            vm.set_arg(i, v);
        }
        match vm.run() {
            Ok(Outcome::Finished) => match vm.take_result_value() {
                Some(Value::Invalid(s)) => Ok((s, true)),
                Some(Value::Str(s)) | Some(Value::Tag(_, s)) | Some(Value::Rec(s, _)) => Ok((s, false)),
                _ => Ok((String::new(), false)),
            },
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Evaluator for VmEvaluator {
    fn run(&self, b: &Built, args: Vec<Arg>, limit: Duration, utc_offset: i32, scope: u64) -> Result<String, String> {
        self.answer(b, args, limit, utc_offset, scope).map(|a| a.0)
    }

    fn run_answer(&self, b: &Built, args: Vec<Arg>, limit: Duration, utc_offset: i32, scope: u64) -> Result<(String, bool), String> {
        self.answer(b, args, limit, utc_offset, scope)
    }

    fn scope_info(&self, scope: u64) -> ScopeInfo {
        self.info(scope)
    }
}

/// `install` with no programs to call (what every `wmv` process starts with).
pub fn install_default() -> Arc<VmEvaluator> {
    install(Deployment::new())
}

/// Installs the VM as this process's evaluator of computed fields. Call it once at start.
pub fn install(deployment: Deployment) -> Arc<VmEvaluator> {
    let ev = Arc::new(VmEvaluator::new(deployment));
    catalog::computed::set_evaluator(Some(ev.clone()));
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = Some(ev.clone());
    ev
}

static CURRENT: RwLock<Option<Arc<VmEvaluator>>> = RwLock::new(None);

/// Gives the computed fields of one database (catalog scope) the programs they may call; false
/// when this process has installed no VM evaluator.
pub fn set_scope_deployment(scope: u64, d: Arc<Deployment>) -> bool {
    match CURRENT.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(ev) => {
            ev.set_scope_deployment(scope, d);
            true
        }
        None => false,
    }
}
