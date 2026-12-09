// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Export, plan and apply of the settings (`settings/1`, `settings::export`): what `wmv settings
//! export` writes and `wmv settings apply FILE` reads.  The plan names every change and calls it
//! tighter or looser; applying writes it, each change one audit entry, and a refusal changes nothing.

use crate::jx;
use crate::system::{change_note, read_db_overrides, System};
use journal::audit::{Action, Outcome};
use settings::export::Export;
use settings::{Change, Scope};
use std::collections::BTreeMap;

impl System {
    /// The overrides of the system and of every database that has any, by name.  A database that
    /// cannot be opened is an error naming it: an export that left one out would look whole.
    pub fn export_settings(&self) -> Result<Export, String> {
        let mut e = Export { system: Some(self.system_overrides()?), databases: BTreeMap::new() };
        for name in self.database_names() {
            let d = self.open_database(&name)?.ok_or_else(|| format!("there is no database {}", name))?;
            let o = read_db_overrides(&d).map_err(|m| format!("database {}: {}", name, m))?;
            if !o.is_empty() {
                e.databases.insert(name, o);
            }
        }
        Ok(e)
    }

    /// What applying `doc` would change: for each scope the document names, every setting whose value
    /// differs from the document's (what the document leaves out is the delivered value).  Err lists
    /// every reason it cannot be applied (a database that is not there, a helper setting that does not
    /// hold together); nothing is changed.
    pub fn plan_settings(&self, doc: &Export) -> Result<Vec<Change>, Vec<String>> {
        let mut problems: Vec<String> = Vec::new();
        let mut changes: Vec<Change> = Vec::new();
        if let Some(target) = &doc.system {
            let current = self.system_overrides().map_err(|e| vec![e])?;
            let state = self.profile_state();
            for def in settings::defs(Scope::System) {
                if def.is_by_profile() {
                    // R5 / P1D-1: "did it change" compares the STORED state (explicit value or none); the line shows effective values
                    let (cur, tgt) = (current.stored(def), target.stored(def));
                    if let Some(v) = &tgt {
                        // R6: every offender is listed, with its bound
                        if let Some(m) = self.bound_refusal(def, v) {
                            problems.push(m);
                        }
                    }
                    if cur != tgt {
                        let (old, new) = (settings::effective(def, cur, state.column()), settings::effective(def, tgt, state.column()));
                        changes.push(Change::by_profile(def, old.value, old.set, new.value, new.set));
                    }
                    continue;
                }
                let (old, new) = (current.value(def), target.value(def));
                if old != new {
                    // authz-b2 F9: an import never loosens `rights.second_person` from required: the live, tighter value is kept
                    if def.name == "rights.second_person" && old.as_text() == Some("required") && new.as_text() != Some("required") {
                        continue;
                    }
                    if def.name == "backup_scope" {
                        if let Err(m) = self.check_backup_scope(new.as_text().unwrap_or("all")) {
                            problems.push(m);
                        }
                    }
                    if def.name == "backup_offsite_folder" {
                        if let Err(m) = self.offsite_check_setting(new.as_text().unwrap_or("")) {
                            problems.push(m);
                        }
                    }
                    if (def.name == "backup_security" || def.name == "backup_kit_proof") && new.as_text() == Some("open") {
                        problems.push(crate::backups::OPEN_REFUSED.to_string());
                    }
                    changes.push(Change::new(Scope::System, None, def, old, new));
                }
            }
        }
        for (name, target) in &doc.databases {
            match self.open_database(name) {
                Ok(Some(d)) => {
                    let current = match read_db_overrides(&d) {
                        Ok(o) => o,
                        Err(m) => {
                            problems.push(format!("database {}: {}", name, m));
                            continue;
                        }
                    };
                    let before = changes.len();
                    for def in settings::defs(Scope::Database) {
                        let (old, new) = (current.value(def), target.value(def));
                        if old != new {
                            changes.push(Change::new(Scope::Database, Some(name), def, old, new));
                        }
                    }
                    if changes[before..].iter().any(|c| c.def.name.starts_with("helper_")) {
                        if let Err(m) = self.check_helper_settings(target) {
                            problems.push(format!("database {}: {}", name, m));
                        }
                    }
                }
                Ok(None) => problems.push(format!("there is no database {} (the file names it under \"databases\")", name)),
                Err(m) => problems.push(m),
            }
        }
        if problems.is_empty() {
            Ok(changes)
        } else {
            Err(problems)
        }
    }

    /// Applies `doc`: the plan, then every change written, each one audit entry (the system's all in
    /// the one commit that writes its record; a database's after the record is written).  Returns the
    /// changes made.  A refusal in the plan changes nothing.
    pub fn apply_settings(&self, doc: &Export, actor: &str, client: &str) -> Result<Vec<Change>, Vec<String>> {
        let one = |m: String| vec![m];
        // the plan is made UNDER the settings lock (names table R6): the bounds judged are the bounds in force at the write
        let changes = {
            let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
            let changes = self.plan_settings(doc)?;
            let sys: Vec<&Change> = changes.iter().filter(|c| c.scope == Scope::System).collect();
            if !sys.is_empty() {
                let target = doc.system.clone().unwrap_or_default();
                let entries: Vec<journal::audit::Entry> = sys.iter().map(|c| System::event_entry(actor, client, Action::PermissionChange, Outcome::Success, c.def.name, &change_note(c).to_json().to_text())).collect();
                self.commit_sys_overrides(&target, &entries).map_err(one)?;
            }
            changes
        };
        for (name, target) in &doc.databases {
            let mine: Vec<&Change> = changes.iter().filter(|c| c.database.as_deref() == Some(name.as_str())).collect();
            if mine.is_empty() {
                continue;
            }
            let d = self.open_database(name).map_err(one)?.ok_or_else(|| vec![format!("there is no database {}", name)])?;
            let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
            // the time zone is a catalog change (other processes reload the catalog); the record is then written whole
            if let Some(tz) = mine.iter().find(|c| c.def.name == "time_zone") {
                let op = jx::obj(vec![("op", jx::s("timezone")), ("value", jx::s(tz.new.as_text().unwrap_or("UTC")))]);
                d.catalog().apply(actor, client, &op).map_err(|e| vec![format!("database {}: {}", name, e)])?;
            }
            self.write_db_overrides(&d, target).map_err(one)?;
            for c in mine {
                self.audit_note(actor, client, Action::PermissionChange, Outcome::Success, name, &change_note(c)).map_err(one)?;
            }
        }
        Ok(changes)
    }
}
