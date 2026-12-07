// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The profile (names table `shared/profiles-p1-names.md`, C1-C3): reading the record, planning a move from one profile to
//! another (the values that move, the direction, the explicit values left looser than the new column) and writing it with
//! its one audit entry `profile.changed`.  Who may ask, the typed confirmation and the ending of sessions are the callers'
//! (the server): this module changes nothing until `apply_profile`.

use crate::jx;
use crate::system::{Note, System};
use journal::audit::{Action, Outcome};
use settings::{Direction, ProfileRecord, ProfileState, Scope, SecurityProfile, Value};
use store::ks;
use text::json::Json;

/// One effective value that moves when the profile does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueMove {
    pub name: &'static str,
    pub old: Value,
    pub new: Value,
    pub direction: Direction,
}

/// An explicit value left looser than the new column's value (a stricter move lists these).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LooserKept {
    pub name: &'static str,
    /// The explicit value as stored.
    pub value: Value,
    /// The new column's value.
    pub column_value: Value,
    /// True when the explicit value is beyond the new column's bound and reads as the bound.
    pub held: bool,
}

/// What a move to `new` would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePlan {
    /// The name of the profile now: `learning`, `standard`, `regulated` or `damaged`.
    pub old: &'static str,
    pub new: SecurityProfile,
    /// A valid record that already names `new` (nothing changes).
    pub same: bool,
    /// C-19: looser when any by-profile setting's COLUMN value is looser in the new column (a damaged record's column is regulated).
    pub looser: bool,
    /// Tighter when any by-profile setting's column value is tighter in the new column: only then do the signed-in sessions end (a move
    /// that changes no value ends none).
    pub tighter: bool,
    /// Every effective value that moves.
    pub moved: Vec<ValueMove>,
    /// The by-profile settings that have no explicit value and follow the profile.
    pub follows: Vec<&'static str>,
    /// Explicit values looser than the new column's value.
    pub explicit_looser: Vec<LooserKept>,
}

/// A refusal: the error code (`profile.unavailable`, `profile.unknown`) and its sentence.
pub type Refusal = (&'static str, String);

impl System {
    /// The profile as `wmv profile show --format json` and `GET /system/profile` say it (names table C3, C-6, C-18): the members are
    /// always present, null where there is no record.
    pub fn profile_json(&self) -> Json {
        let state = self.profile_state();
        let col = state.column();
        let (uid, claimed, at) = match &state {
            ProfileState::Valid(r) => (Json::Num(r.set_by_uid.to_string()), r.claimed_user.as_deref().map_or(Json::Null, jx::s), jx::n(r.at)),
            _ => (Json::Null, Json::Null, Json::Null),
        };
        let items: Vec<Json> = settings::defs(Scope::System)
            .filter(|d| d.is_by_profile())
            .map(|d| {
                let e = self.effective(d);
                let cv = d.column(col).expect("by profile");
                jx::obj(vec![
                    ("name", jx::s(d.name)),
                    ("effective", jx::n(e.value.as_u64().unwrap_or(0))),
                    ("source", jx::s(e.source())),
                    ("value", jx::n(cv.value)),
                    ("bound", jx::n(cv.bound)),
                    ("held", Json::Bool(e.held)),
                ])
            })
            .collect();
        jx::obj(vec![
            ("profile", jx::s(state.reads_as().word())),
            ("use", Json::Null),
            ("use_reading", jx::s("internet")),
            ("damaged", Json::Bool(state.is_damaged())),
            ("set_by_uid", uid),
            ("claimed_user", claimed),
            ("at", at),
            ("settings", Json::Arr(items)),
        ])
    }

    /// What moving to the profile `new` would do (nothing is written).
    pub fn plan_profile(&self, new: SecurityProfile) -> Result<ProfilePlan, Refusal> {
        let state = self.profile_state();
        if new == SecurityProfile::Regulated {
            return Err(("profile.unavailable", "regulated comes with its file marking and audit retention; not yet built".to_string()));
        }
        if let ProfileState::Valid(r) = &state {
            if r.profile == SecurityProfile::Regulated {
                return Err(("profile.unavailable", "leaving regulated is not yet built".to_string()));
            }
        }
        // only a valid record naming `new` is "the same": a system with no record gets one, saying who set it
        let same = matches!(&state, ProfileState::Valid(r) if r.profile == new);
        let (old_col, new_col) = (state.column(), new.column());
        let stored = self.system_overrides().unwrap_or_default();
        let mut plan = ProfilePlan { old: state.name(), new, same, looser: false, tighter: false, moved: Vec::new(), follows: Vec::new(), explicit_looser: Vec::new() };
        for def in settings::defs(Scope::System).filter(|d| d.is_by_profile()) {
            let (oc, nc) = (def.column(old_col).expect("by profile"), def.column(new_col).expect("by profile"));
            match def.direction(&Value::Num(oc.value), &Value::Num(nc.value)) {
                Direction::Looser => plan.looser = true,
                Direction::Tighter => plan.tighter = true,
                Direction::Neither => {}
            }
            let st = stored.stored(def);
            let (oe, ne) = (settings::effective(def, st.clone(), old_col), settings::effective(def, st.clone(), new_col));
            if oe.value != ne.value {
                plan.moved.push(ValueMove { name: def.name, direction: def.direction(&oe.value, &ne.value), old: oe.value, new: ne.value.clone() });
            }
            match st {
                None => plan.follows.push(def.name),
                Some(v) => {
                    // the STORED value against the column's value (never the clamped effective one: where the bound equals the
                    // value, the clamped one would hide a stored value beyond the bound)
                    if def.direction(&Value::Num(nc.value), &v) == Direction::Looser {
                        plan.explicit_looser.push(LooserKept { name: def.name, value: v, column_value: Value::Num(nc.value), held: ne.held });
                    }
                }
            }
        }
        Ok(plan)
    }

    /// Writes the move to `new`: ONE commit of the record and ONE audit entry `profile.changed`.  `uid` is the kernel's answer (who asked
    /// at the machine); `claimed_user` is what the client said it was (`$SUDO_USER`), recorded as a claim only.  Returns the plan it
    /// applied; a move to the profile already set writes nothing (`same`).
    pub fn apply_profile(&self, new: SecurityProfile, uid: u32, claimed_user: Option<&str>, client: &str, confirmed: bool) -> Result<ProfilePlan, Refusal> {
        let _g = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        // planned UNDER the lock: what is judged is what is written, and an unconfirmed looser move is refused here too (the command's
        // earlier answer is only the friendly first one)
        let plan = self.plan_profile(new)?;
        if plan.same {
            return Ok(plan);
        }
        if plan.looser && !confirmed {
            return Err(("profile.unconfirmed", format!("a looser profile is confirmed by typing its name: `wmv profile set {} --confirm {}`", new.word(), new.word())));
        }
        let claimed_user = claimed_user.and_then(clean_claimed_user);
        let claimed_user = claimed_user.as_deref();
        let rec = ProfileRecord { profile: new, set_by_uid: uid, claimed_user: claimed_user.map(str::to_string), at: journal::audit::now_ms() };
        let moved: Vec<Json> = plan.moved.iter().map(|m| jx::obj(vec![("name", jx::s(m.name)), ("old", jx::s(&m.old.to_text())), ("new", jx::s(&m.new.to_text()))])).collect();
        let actor = format!("local administration, uid {}", uid);
        let text = format!("the profile changed from {} to {}", plan.old, new.word());
        let mut note = Note::new("profile.changed", text).s("old", plan.old).s("new", new.word()).n("actor_uid", uid as u64);
        note.params.push(("claimed_user".to_string(), claimed_user.map_or(Json::Null, jx::s)));
        note.params.push(("moved".to_string(), Json::Arr(moved)));
        let entry = System::event_entry(&actor, client, Action::PermissionChange, Outcome::Success, "profile", &note.to_json().to_text());
        let mut b = store::Batch::new();
        b.put(ks::SYS_SETTINGS, settings::PROFILE_KEY, &rec.encode());
        // a failure of the database is reported as itself, not as "unavailable" (which says the move is not built)
        self.db.commit(b, &[entry]).map_err(|e| ("profile.failed", format!("system database: {}", e)))?;
        Ok(plan)
    }

    /// Records a refused `profile set` (names table C2; the build review's PB-9): one audit entry, `Outcome::Denied`, the kernel's uid
    /// in its members.  `code` is the refusal's (`profile.denied`, `profile.unavailable`, `profile.unconfirmed`).
    pub fn audit_profile_refused(&self, uid: u32, claimed_user: Option<&str>, client: &str, wanted: &str, code: &str, why: &str) -> Result<(), String> {
        let actor = format!("local administration, uid {}", uid);
        let mut note = Note::new(code, format!("refused: the profile was not set to {} ({})", wanted, why)).s("wanted", wanted).n("actor_uid", uid as u64);
        note.params.push(("claimed_user".to_string(), claimed_user.and_then(clean_claimed_user).map_or(Json::Null, |c| jx::s(&c))));
        self.audit_note(&actor, client, Action::PermissionChange, Outcome::Denied, "profile", &note)
    }
}

/// The claimed user (`$SUDO_USER`) as a record keeps it: printable characters only, at most 64 (a claim, never an identity).
pub fn clean_claimed_user(s: &str) -> Option<String> {
    let t: String = s.chars().filter(|c| !c.is_control()).take(64).collect();
    if t.trim().is_empty() {
        None
    } else {
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crypto::SecretKey;
    use settings::Column;

    fn make(tag: &str) -> System {
        let dir = std::env::temp_dir().join(format!("wmv-p1-auth-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        System::create(&dir, &SecretKey::generate(), Config { moderate_hash: false, ..Config::default() }).unwrap()
    }

    fn idle(sys: &System) -> settings::Effective {
        sys.effective(settings::find("session_idle_seconds").unwrap())
    }

    fn put_profile(sys: &System, bytes: &[u8]) {
        let mut b = store::Batch::new();
        b.put(ks::SYS_SETTINGS, settings::PROFILE_KEY, bytes);
        sys.db.commit(b, &[]).unwrap();
    }

    #[test]
    fn p1_a_system_without_a_record_is_standard_and_learning_moves_only_the_idle_time() {
        let sys = make("learn");
        assert_eq!(sys.profile_state(), ProfileState::Absent);
        assert_eq!(idle(&sys).value, Value::Num(900));
        let plan = sys.plan_profile(SecurityProfile::Learning).unwrap();
        assert!(plan.looser && !plan.same);
        assert_eq!(plan.moved.len(), 1, "P1: learning on the internet moves V1 only");
        assert_eq!(plan.moved[0].name, "session_idle_seconds");
        assert_eq!((plan.moved[0].old.clone(), plan.moved[0].new.clone()), (Value::Num(900), Value::Num(3600)));
        assert_eq!(plan.follows.len(), 5);
        // planning changes nothing
        assert_eq!(idle(&sys).value, Value::Num(900));
        sys.apply_profile(SecurityProfile::Learning, 1000, Some("ann"), "local", true).unwrap();
        assert_eq!(idle(&sys).value, Value::Num(3600), "R8: the session time is the profile's now");
        assert_eq!(sys.system_num("session_idle_seconds"), 3600);
        assert!(matches!(sys.profile_state(), ProfileState::Valid(r) if r.set_by_uid == 1000 && r.claimed_user.as_deref() == Some("ann")));
        // the same profile again: nothing changes
        assert!(sys.apply_profile(SecurityProfile::Learning, 1000, None, "local", true).unwrap().same);
        // a stricter move: 3600 -> 900 (R8)
        let back = sys.apply_profile(SecurityProfile::Standard, 1000, None, "local", true).unwrap();
        assert!(!back.looser);
        assert_eq!(sys.system_num("session_idle_seconds"), 900);
    }

    #[test]
    fn p1_regulated_is_refused_and_so_is_leaving_it() {
        let sys = make("reg");
        let e = sys.plan_profile(SecurityProfile::Regulated).unwrap_err();
        assert_eq!(e.0, "profile.unavailable");
        assert!(e.1.contains("regulated comes with its file marking and audit retention; not yet built"));
        // a valid stored regulated (a later build's record): leaving it is refused
        put_profile(&sys, &ProfileRecord { profile: SecurityProfile::Regulated, set_by_uid: 0, claimed_user: None, at: 1 }.encode());
        let e = sys.plan_profile(SecurityProfile::Standard).unwrap_err();
        assert_eq!(e, ("profile.unavailable", "leaving regulated is not yet built".to_string()));
        assert_eq!(idle(&sys).value, Value::Num(900));
    }

    #[test]
    fn p1_a_damaged_or_unknown_record_reads_regulated_and_set_standard_is_the_repair() {
        let sys = make("damaged");
        put_profile(&sys, br#"{"tfmd":"profile/1","profile":"paranoid","set_by_uid":0,"at":1}"#);
        let st = sys.profile_state();
        assert!(st.is_damaged());
        assert_eq!(st.column(), Column::Regulated);
        // regulated's values and bounds: the idle time is 900, a looser explicit one reads as the bound
        assert_eq!(sys.system_num("elevate_window_seconds"), 600);
        let e = sys.set_system_setting("session_idle_seconds", "1800", "t", "local").unwrap_err();
        assert_eq!(e, "session_idle_seconds may not be above 900 while the profile record is damaged (read as regulated).");
        // the repair is a looser move, audited with old = damaged
        let plan = sys.plan_profile(SecurityProfile::Standard).unwrap();
        assert!(plan.looser && !plan.same && plan.old == "damaged");
        sys.apply_profile(SecurityProfile::Standard, 0, None, "local", true).unwrap();
        assert!(!sys.profile_state().is_damaged());
        assert_eq!(sys.system_num("elevate_window_seconds"), 900);
        sys.set_system_setting("session_idle_seconds", "1800", "t", "local").unwrap();
    }

    #[test]
    fn p1_the_bound_sentences_explicit_values_reset_and_the_clamp() {
        let sys = make("bound");
        let e = sys.set_system_setting("password_min_length", "11", "t", "local").unwrap_err();
        assert_eq!(e, "password_min_length may not be below 12 under standard on the internet.");
        assert_eq!(sys.set_system_setting("lockout_seconds", "600", "t", "local").unwrap_err(), "lockout_seconds may not be below 900 under standard on the internet.");
        // Ty's range first: today's sentence
        assert!(sys.set_system_setting("session_idle_seconds", "700000", "t", "local").unwrap_err().contains("1 to 604800"));
        // an explicit 900 (equal to the delivered value) is stored, a change, source set
        let c = sys.set_system_setting("session_idle_seconds", "900", "t", "local").unwrap().expect("a pin is a change");
        assert_eq!(c.line(), "session_idle_seconds: 900 (the profile's) -> 900 (set)");
        assert!(idle(&sys).set);
        assert!(sys.set_system_setting("session_idle_seconds", "900", "t", "local").unwrap().is_none(), "already pinned: nothing changes");
        // reset removes it and says so; a second reset says nothing
        let c = sys.reset_system_setting("session_idle_seconds", "t", "local").unwrap().expect("a change");
        assert_eq!(c.line(), "session_idle_seconds: 900 (set) -> 900 (the profile's)");
        assert!(!idle(&sys).set);
        assert!(sys.reset_system_setting("session_idle_seconds", "t", "local").unwrap().is_none());
        assert!(sys.reset_system_setting("deployments_keep", "t", "local").is_err(), "not a by-profile setting");
        // learning: explicit 900 kept, reset follows the profile (looser)
        sys.apply_profile(SecurityProfile::Learning, 1, None, "local", true).unwrap();
        assert_eq!(sys.set_system_setting("password_min_length", "8", "t", "local").unwrap_err(), "password_min_length may not be below 12 under learning on the internet.");
        sys.set_system_setting("session_idle_seconds", "900", "t", "local").unwrap();
        assert_eq!(idle(&sys).value, Value::Num(900), "a tightening is kept under learning");
        let c = sys.reset_system_setting("session_idle_seconds", "t", "local").unwrap().unwrap();
        assert_eq!(c.line(), "session_idle_seconds: 900 (set) -> 3600 (the profile's) (looser)");
        // R7: export -> apply keeps an explicit 900 under learning
        sys.set_system_setting("session_idle_seconds", "900", "t", "local").unwrap();
        let doc = sys.export_settings().unwrap();
        assert_eq!(doc.system.as_ref().unwrap().stored(settings::find("session_idle_seconds").unwrap()), Some(Value::Num(900)));
        assert!(sys.plan_settings(&doc).unwrap().is_empty(), "applied again: still 900, no change");
        sys.apply_settings(&doc, "t", "local").unwrap();
        assert_eq!(idle(&sys).value, Value::Num(900));
        // R5's clamp: an explicit 3600 stored under learning reads as the bound once the column's bound is tighter (regulated: 900)
        sys.set_system_setting("session_idle_seconds", "3600", "t", "local").unwrap();
        put_profile(&sys, br#"{"tfmd":"profile/1","profile":"standard","set_by_uid":0,"at":1,"x":0}"#);
        assert_eq!(idle(&sys).value, Value::Num(3600), "standard's bound is 604800");
        put_profile(&sys, br#"{"tfmd":"profile/1","profile":"regulated","set_by_uid":0,"at":1}"#);
        let e = idle(&sys);
        assert_eq!((e.value, e.set, e.held), (Value::Num(900), true, true), "held to the bound, source set");
    }

    #[test]
    fn p1_apply_refuses_a_document_with_values_beyond_the_bound_and_lists_every_offender() {
        let sys = make("apply");
        let doc = settings::export::parse(r#"{"webmv":"settings/1","system":{"password_min_length":8,"lockout_seconds":60}}"#).unwrap();
        let e = sys.apply_settings(&doc, "t", "local").unwrap_err();
        assert_eq!(e.len(), 2, "{:?}", e);
        assert!(e.iter().any(|m| m == "password_min_length may not be below 12 under standard on the internet."));
        assert!(e.iter().any(|m| m == "lockout_seconds may not be below 900 under standard on the internet."));
        assert_eq!(sys.system_num("password_min_length"), 12, "nothing changed");
        // under learning the same document is still beyond the internet column's bound for V5 / V4 (the way of use is the internet)
        sys.apply_profile(SecurityProfile::Learning, 1, None, "local", true).unwrap();
        assert!(sys.apply_settings(&doc, "t", "local").is_err());
    }

    #[test]
    fn p1_update_system_overrides_holds_the_bound_too() {
        let sys = make("helper");
        let d = settings::find("password_min_length").unwrap();
        let e = sys.update_system_overrides(|o| {
            o.set(d, Value::Num(8));
            Ok(())
        });
        assert_eq!(e.unwrap_err(), "password_min_length may not be below 12 under standard on the internet.");
    }

    fn put_stored(sys: &System, name: &str, v: u64) {
        let d = settings::find(name).unwrap();
        let mut o = sys.system_overrides().unwrap();
        o.set(d, Value::Num(v));
        sys.commit_sys_overrides(&o, &[]).unwrap();
    }

    #[test]
    fn p1_pb6_a_damaged_record_with_a_stored_looser_value_does_not_block_an_unrelated_change() {
        let sys = make("pb6");
        sys.set_system_setting("session_idle_seconds", "1800", "t", "local").unwrap();
        put_profile(&sys, br#"{"tfmd":"profile/1","profile":"paranoid","set_by_uid":0,"at":1}"#);
        assert!(sys.profile_state().is_damaged());
        // a change that leaves the by-profile values alone goes through, though 1800 is beyond regulated's bound of 900
        let ai = settings::find("deployments_keep").unwrap();
        sys.update_system_overrides(|o| {
            o.set(ai, Value::Num(5));
            Ok(())
        })
        .unwrap();
        // a change that makes a by-profile value differ is still held to the bound
        let d = settings::find("session_idle_seconds").unwrap();
        let e = sys.update_system_overrides(|o| {
            o.set(d, Value::Num(2000));
            Ok(())
        });
        assert!(e.unwrap_err().contains("may not be above 900"));
    }

    #[test]
    fn p1_pb7_a_stored_value_beyond_a_bound_that_equals_the_column_value_is_listed_as_held() {
        let sys = make("pb7");
        // 8 is inside Ty's widest range but beyond standard's bound (12): it exists after a restore or a migration; it reads as 12
        put_stored(&sys, "password_min_length", 8);
        assert_eq!(sys.system_num("password_min_length"), 12);
        sys.apply_profile(SecurityProfile::Learning, 1, None, "local", true).unwrap();
        let plan = sys.plan_profile(SecurityProfile::Standard).unwrap();
        let k = plan.explicit_looser.iter().find(|k| k.name == "password_min_length").expect("the held value is listed");
        assert_eq!((k.value.clone(), k.column_value.clone(), k.held), (Value::Num(8), Value::Num(12), true));
    }

    #[test]
    fn p1_pb10_an_unconfirmed_looser_move_is_refused_under_the_lock_and_a_sessionless_move_is_not_tighter() {
        let sys = make("pb10");
        let e = sys.apply_profile(SecurityProfile::Learning, 1000, None, "local", false).unwrap_err();
        assert_eq!(e.0, "profile.unconfirmed");
        assert_eq!(sys.profile_state(), ProfileState::Absent, "nothing was written");
        // PB-8: `standard` on a system with no record moves no value: not tighter (no session ends)
        let plan = sys.apply_profile(SecurityProfile::Standard, 1000, None, "local", false).unwrap();
        assert!(!plan.tighter && !plan.looser && plan.moved.is_empty());
        // learning to standard tightens
        sys.apply_profile(SecurityProfile::Learning, 1000, None, "local", true).unwrap();
        assert!(sys.plan_profile(SecurityProfile::Standard).unwrap().tighter);
    }

    #[test]
    fn p1_pb9_pb14_a_refused_set_is_one_denied_audit_entry_and_the_claimed_user_is_capped() {
        let sys = make("pb9");
        let before = sys.journals().audit.entries(0, 5000).unwrap().len();
        sys.audit_profile_refused(998, Some("mallory"), "local", "learning", "profile.denied", "the profile is set by root at the machine").unwrap();
        let all = sys.journals().audit.entries(0, 5000).unwrap();
        assert_eq!(all.len(), before + 1);
        let e = &all.last().unwrap().1;
        assert_eq!(e.outcome, Outcome::Denied);
        assert_eq!(e.actor, "local administration, uid 998");
        let detail = String::from_utf8_lossy(e.after.as_deref().unwrap_or(b"")).to_string();
        assert!(detail.contains("profile.denied") && detail.contains("998") && detail.contains("mallory"), "{}", detail);
        // the claim: printable, at most 64
        let long = format!("a\u{7}b{}", "x".repeat(100));
        let c = clean_claimed_user(&long).unwrap();
        assert_eq!(c.chars().count(), 64);
        assert!(!c.contains('\u{7}'));
        assert_eq!(clean_claimed_user("\u{1}\u{2}"), None);
        sys.apply_profile(SecurityProfile::Learning, 1000, Some(&long), "local", true).unwrap();
        assert!(matches!(sys.profile_state(), ProfileState::Valid(r) if r.claimed_user.as_ref().map(|c| c.chars().count()) == Some(64)));
    }

    #[test]
    fn p1_the_profile_change_is_one_audit_entry_and_a_stricter_move_lists_explicit_looser_values() {
        let sys = make("audit");
        sys.apply_profile(SecurityProfile::Learning, 1000, Some("ann"), "local", true).unwrap();
        sys.set_system_setting("session_idle_seconds", "1800", "t", "local").unwrap();
        let plan = sys.plan_profile(SecurityProfile::Standard).unwrap();
        assert!(!plan.looser);
        assert_eq!(plan.explicit_looser, vec![LooserKept { name: "session_idle_seconds", value: Value::Num(1800), column_value: Value::Num(900), held: false }]);
        assert!(plan.moved.is_empty(), "the pin keeps the effective value at 1800");
        // C-19: a looser move is looser even when explicit values pin every effective value
        for n in ["session_idle_seconds"] {
            assert!(sys.set_system_setting(n, "900", "t", "local").is_ok());
        }
        sys.apply_profile(SecurityProfile::Standard, 1000, None, "local", true).unwrap();
        let back = sys.plan_profile(SecurityProfile::Learning).unwrap();
        assert!(back.looser && back.moved.is_empty(), "no value moves now, yet it is looser");
        assert!(back.follows.len() == 4);
    }
}
