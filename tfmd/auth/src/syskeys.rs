// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The system keys of an after-theft rotation (`cleanroom/shared/key-rotation-names.md` section 15 item 7 and D6): the token key, the TOTP
//! seal key and the provider seal key each have a generation, and after the rotation the older ones are KEPT for reading until nothing needs
//! them.
//!
//! * **Tokens** (and every OAuth value hashed under the token key: a refresh token, a code, a device code, a client secret): a row names the
//!   generation of the key its hash was made under (`key_gen`, absent = 1); a lookup uses the key the row names (or, for a record keyed by
//!   its hash, tries the key in use and then each kept key); a hit under a kept key is hashed again under the key in use.  A kept token key
//!   goes when no token, refresh token, code, device code or client secret names it.
//! * **TOTP secrets and provider keys**: the stored text names its generation (`sysseal.rs`); the system database's phase 2 seals every row
//!   again under the key in use, and a scan proves none is left below it before the older key is removed from the key file.
//!
//! None of this is a cursor: which key opens a row is in the row.

use crate::system::{Note, System, TOKENS_KS};
use db::keyfile;
use journal::audit::{Action, Outcome};
use std::collections::BTreeSet;

impl System {
    /// The generation of the token key in use.
    pub fn token_key_generation(&self) -> u32 {
        self.token_gen
    }

    /// The generations of the three system keys in use: `(token, totp, ai)`.
    pub fn system_key_generations(&self) -> (u32, u32, u32) {
        (self.token_gen, self.totp_gen, self.ai_gen)
    }

    /// The kept (older) token key generations this system holds.
    pub fn kept_token_generations(&self) -> Vec<u32> {
        self.token_kept.read().unwrap_or_else(|e| e.into_inner()).iter().map(|(g, _)| *g).collect()
    }

    /// The token key generations a token that is live (not revoked, not past its end), a code, a refresh token, a device code or a client's
    /// secret names.
    pub fn named_token_generations(&self) -> Result<BTreeSet<u32>, String> {
        let now = journal::audit::now_ms();
        let mut gens: BTreeSet<u32> = self.tokens()?.iter().filter(|t| !t.revoked && t.expires > now).map(|t| t.key_gen).collect();
        gens.extend(self.oauth_named_token_gens()?);
        Ok(gens)
    }

    /// Removes the kept token keys nothing names any more from the key file and from memory.  Returns how many went.
    pub fn drop_unused_kept_token_keys(&self) -> Result<usize, String> {
        let kept = self.kept_token_generations();
        if kept.is_empty() {
            return Ok(0);
        }
        let named = self.named_token_generations()?;
        let unused: Vec<u32> = kept.into_iter().filter(|g| !named.contains(g)).collect();
        if unused.is_empty() {
            return Ok(0);
        }
        let paths = db::Paths::of(&self.dir.join(crate::SYSTEM_NAME));
        let mut kf = keyfile::read_v2(&paths, &self.master).map_err(|e| format!("the system key file: {}", e))?;
        if let Some(s) = kf.system.as_mut() {
            s.token.kept.retain(|k| !unused.contains(&k.gen));
        }
        keyfile::rewrite(&paths, &self.master, &kf).map_err(|e| format!("the system key file: {}", e))?;
        keyfile::drop_prev(&paths);
        self.token_kept.write().unwrap_or_else(|e| e.into_inner()).retain(|(g, _)| !unused.contains(g));
        let note = Note::new("key.system_key_dropped", format!("{} older token key{} no token, code or client secret names any more {} removed", unused.len(), if unused.len() == 1 { "" } else { "s" }, if unused.len() == 1 { "was" } else { "were" })).n("keys", unused.len() as u64);
        let _ = self.audit_note("wmv key rotate", "local", Action::KeyEvent, Outcome::Success, crate::SYSTEM_NAME, &note);
        Ok(unused.len())
    }

    /// How many TOTP secrets and providers' keys are sealed under an older key than the one in use: `(totp, providers)`.
    pub fn system_rows_below_current(&self) -> (usize, usize) {
        let totp = self.users().map(|v| v.iter().filter(|u| u.totp.as_deref().is_some_and(|t| crate::sysseal::generation_of(t) != self.totp_gen)).count()).unwrap_or(0);
        (totp, self.ai_rows_below_current())
    }

    /// Phase 2 of the system database (s15 D6): every TOTP secret and every provider's key is opened with the key its text names and sealed
    /// again under the key in use.  Idempotent (a row already under the key in use is left).  Returns `(totp secrets, provider keys)` sealed again.
    pub fn reseal_system_secrets(&self, actor: &str) -> Result<(usize, usize), String> {
        let mut totp = 0;
        for u in self.users()? {
            let Some(old) = u.totp.as_deref().filter(|t| crate::sysseal::generation_of(t) != self.totp_gen) else { continue };
            let plain = crate::sysseal::open(old, &u.name, |g| self.totp_key_of(g)).ok_or_else(|| format!("the second factor of {} cannot be opened with any key this installation holds", u.name))?;
            let sealed = crate::sysseal::seal(&self.totp_key, self.totp_gen, &u.name, &plain);
            let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            // read again under the lock: a person who enrolled again meanwhile keeps the new secret
            if let Some(mut cur) = self.user(&u.name)? {
                if cur.totp.as_deref() == Some(old) {
                    cur.totp = Some(sealed);
                    self.put_user(&cur, actor)?;
                    totp += 1;
                }
            }
        }
        Ok((totp, self.ai_reseal_all()?))
    }

    /// Removes the kept TOTP and provider keys from the key file once the scan proves every row is under the key in use.  Err when a row is
    /// still under an older key (it is named: the finish waits).
    pub fn drop_kept_sealing_keys(&self) -> Result<(), String> {
        let (t, a) = self.system_rows_below_current();
        if t + a > 0 {
            return Err(format!("{} second factor(s) and {} provider key(s) are still sealed under an older system key", t, a));
        }
        if self.totp_kept.is_empty() && self.ai_kept.is_empty() {
            return Ok(());
        }
        let paths = db::Paths::of(&self.dir.join(crate::SYSTEM_NAME));
        keyfile::drop_kept_system(&paths, &self.master, false, true, true).map_err(|e| format!("the system key file: {}", e))?;
        Ok(())
    }

    /// `--revoke-tokens`: every token (and so every session an app was given) is revoked, every refresh token, code and device code is
    /// removed and every OAuth client's secret ends (s15 item 7).  Returns `(tokens, refresh tokens, codes, client secrets)` ended.
    pub fn revoke_every_token(&self, actor: &str) -> Result<(usize, usize, usize, usize), String> {
        let mut tokens = 0;
        {
            let _g = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut b = store::Batch::new();
            for mut t in self.tokens()? {
                if !t.revoked {
                    t.revoked = true;
                    b.put(TOKENS_KS, t.id.as_bytes(), t.to_json().to_text().as_bytes());
                    tokens += 1;
                }
            }
            if !b.is_empty() {
                self.db.commit(b, &[]).map_err(|e| e.to_string())?;
            }
        }
        let (refresh, codes, secrets) = self.oauth_end_secret_values()?;
        let note = Note::new("key.tokens_revoked", format!("every token ended: {} token(s) revoked, {} refresh token(s), {} code(s) and {} client secret(s) removed", tokens, refresh, codes, secrets)).n("tokens", tokens as u64).n("refresh_tokens", refresh as u64).n("codes", codes as u64).n("client_secrets", secrets as u64);
        let _ = self.audit_note(actor, "local", Action::KeyEvent, Outcome::Success, crate::SYSTEM_NAME, &note);
        Ok((tokens, refresh, codes, secrets))
    }

    /// The system audit entry for a database whose data file was renamed from `NAME.tfmd` to `NAME.wmv` by the directory pass
    /// (`db::adopt_dir`: the product's new name); the subject is the database's name.  Fail closed: an error is the caller's to treat.
    pub fn audit_data_file_renamed(&self, name: &str, actor: &str) -> Result<(), String> {
        self.audit_data_file_renamed_id(name, actor, "")
    }

    fn audit_data_file_renamed_id(&self, name: &str, actor: &str, id: &str) -> Result<(), String> {
        let text = format!("data file renamed from {}{} to {}.wmv (the product's new name)", name, db::OLD_DATA_EXT, name);
        let mut note = Note::new("db.data_file_renamed", text).s("database", name);
        if !id.is_empty() {
            note = note.s("rename_id", id);
        }
        self.audit_note(actor, "local", Action::KeyEvent, Outcome::Success, name, &note)
    }

    /// Whether the system trail already holds the entry of the rename `id`.
    fn trail_holds_rename(&self, id: &str) -> Result<bool, String> {
        let audit = &self.db.journals().audit;
        let mut after = 0;
        loop {
            let page = audit.entries(after, 500).map_err(|e| format!("audit journal: {}", e))?;
            let Some((last, _)) = page.last() else { return Ok(false) };
            after = *last;
            for (_, e) in &page {
                if e.action == Action::KeyEvent && e.after.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains(id)) {
                    return Ok(true);
                }
            }
        }
    }

    /// Writes ONE system audit entry for each rename of a data file in this system's directory that has not been audited yet: those
    /// noted in this process (`db::renamed`: noted by the one place a rename is made) and those a command that could not open the
    /// system database left recorded in the folder (`NAME.rename-pending`).  Nothing renamed, nothing written; a rename is never
    /// written twice (the record is removed after its entry; a record whose entry the trail already holds is only removed).
    /// Returns the names audited.
    pub fn audit_renamed(&self) -> Result<Vec<String>, String> {
        let mut todo: Vec<(String, String)> = db::renamed::take_in(&self.dir).into_iter().map(|r| (r.name, r.id)).collect();
        for r in db::renamed::recorded_in(&self.dir) {
            if !todo.contains(&r) {
                todo.push(r);
            }
        }
        let mut done = Vec::new();
        for (name, id) in todo {
            if !self.trail_holds_rename(&id)? {
                self.audit_data_file_renamed_id(&name, "wmv (start)", &id)?;
                done.push(name.clone());
            }
            db::renamed::clear_record(&self.dir, &name, &id);
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto::SecretKey;

    #[test]
    fn a_kept_token_key_is_named_by_a_token_and_drops_when_none_names_it() {
        let dir = std::env::temp_dir().join(format!("wmv-syskeys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = SecretKey::generate();
        let sys = System::create(&dir, &m, crate::Config { moderate_hash: false, ..crate::Config::default() }).unwrap();
        assert_eq!(sys.system_key_generations(), (1, 1, 1));
        assert!(sys.kept_token_generations().is_empty());
        assert_eq!(sys.drop_unused_kept_token_keys().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
