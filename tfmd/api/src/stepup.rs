// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The step-up (authz-b2 B2-8, R2, R6, R11, F1, F7, F8): an act that gives a WIDE right needs a fresh second-factor code of the actor,
//! sent in the body as `step_up: {"code": "NNNNNN"}`.  The idea is RFC 9470's (a resource asks for fresher authentication for one act);
//! its wire form does not fit, because a token never reaches these acts.  A code proves presence, not intent: every wide give also
//! tells every OTHER usable holder of `admin_grants_admin`.
//!
//! The code is checked as elevation checks one and spends the same record (one code, one act); a code whose step was spent already is
//! 403 reason `step_up` with `reused: true` and is not counted; a wrong code is elevation's wrong code; a lock ends admin mode.

use crate::err::{ApiError, ApiResult};
use crate::users::actor_of;
use crate::Ctx;
use auth::jx;
use auth::StepUpError;
use text::json::Json;

/// The members of a body without `step_up`, and the member itself as sent (None: not sent).
pub(crate) fn take(b: Json) -> (Json, Option<Json>) {
    match b {
        Json::Obj(m) => {
            let step = m.iter().find(|(k, _)| k == "step_up").map(|(_, v)| v.clone());
            (Json::Obj(m.into_iter().filter(|(k, _)| k != "step_up").collect()), step)
        }
        other => (other, None),
    }
}

/// The act gives a wide right: the code must be there, and good.  Call it AFTER every refusal that spends no code (the 409s, F8), and
/// immediately before the write.
pub(crate) fn require(ctx: &Ctx, step: &Option<Json>) -> ApiResult<()> {
    let Some(step) = step else {
        return Err(ApiError::denied("step_up", "This change needs a fresh second-factor code."));
    };
    let code = match step {
        Json::Obj(m) => match m.iter().find(|(k, _)| k == "code") {
            Some((_, Json::Str(c))) if m.len() == 1 => c.clone(),
            _ => return Err(shape()),
        },
        _ => return Err(shape()),
    };
    let id = ctx.ident()?;
    match ctx.api.sys.check_step_up(&id.user.name, &code, &ctx.client) {
        Ok(()) => Ok(()),
        Err(StepUpError::Wrong) => Err(ApiError::new(401, "auth.elevation_invalid", "The code is wrong, or it was used already. Try again with a new code.")),
        Err(StepUpError::Reused) => Err(ApiError::denied("step_up", "That code was used already. Wait for the next code and send it.").with("params", jx::obj(vec![("reused", Json::Bool(true))]))),
        Err(StepUpError::Locked { until }) => {
            // F1: a lock ends admin mode in every session of the person
            ctx.api.sessions.end_elevation_of(&id.user.name);
            let secs = until.saturating_sub(crate::Api::now()).div_ceil(1000).max(1);
            Err(ApiError::new(429, "auth.elevation_locked", "Too many failed attempts: admin mode is locked for a while. Wait for the time in Retry-After.").header("Retry-After", &secs.to_string()))
        }
        Err(StepUpError::Internal(m)) => Err(ApiError::internal(m)),
    }
}

fn shape() -> ApiError {
    ApiError::bad("The step_up member is {\"code\": \"NNNNNN\"}: a fresh second-factor code, as text.").with("field", Json::Str("step_up".into()))
}

/// F3, the puppet rule: under `rights.second_person = required`, the actor widening `target`'s rights is refused (403 reason `second_person`)
/// when `target` made, gave an admin privilege or db_admin to, or reset or enrolled a credential of the actor within 24 hours.  The server
/// detects and delays; it cannot prove two humans.  Not asked of a person's act on themself (that is `rights.self`).
pub(crate) fn puppet(ctx: &Ctx, target: &str) -> ApiResult<()> {
    let id = ctx.ident()?;
    if target == id.user.name || !ctx.api.sys.second_person_required() {
        return Ok(());
    }
    if ctx.api.sys.was_acted_on_by(&id.user.name, target) {
        return Err(ApiError::denied("second_person", format!("The setting rights.second_person is required, and {} gave you access or reset a credential of yours within 24 hours. Another person widens {}'s rights, or wait.", target, target)));
    }
    Ok(())
}

/// F7: a wide give is told to every OTHER usable holder of `admin_grants_admin`, naming the person given to.  Best effort: the act is made.
pub(crate) fn notify_wide(ctx: &Ctx, person: &str, what: &str) {
    let Ok(id) = ctx.ident() else { return };
    let me = id.user.name.clone();
    let _ = ctx.api.sys.audit_note(&actor_of(id), &ctx.client, journal::audit::Action::PermissionChange, journal::audit::Outcome::Success, person, &auth::Note::new("adminpriv.wide_given", format!("{} gave {} {}", me, person, what)).s("what", what).s("to", person));
    for h in ctx.api.sys.usable_holders().unwrap_or_default() {
        if h != me {
            let _ = ctx.api.sys.credential_notice(&h, &format!("{} was given {} by {}", person, what, me), &me);
        }
    }
}
