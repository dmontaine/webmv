// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Operations views (studio API section 8): the sessions of the server (an elevated admin may end
//! one) and the locks of a database (a developer sees their own; an elevated admin all of them
//! and may release any of them).  Every ending and every release of another's lock is audited.

use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::Ctx;
use auth::jx;
use http::{timefmt, Response};
use journal::audit::{Action, Outcome};
use locks::Target;
use std::time::Duration;
use text::json::Json;

pub fn list_sessions(ctx: &mut Ctx) -> ApiResult<Response> {
    let mut out = Vec::new();
    for (id, s) in ctx.api.sessions.list() {
        let locks: usize = s.locks.lock().unwrap_or_else(|e| e.into_inner()).held.len();
        let admin_until = s.elev.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|e| e.until);
        out.push(jx::obj(vec![
            ("id", jx::s(&id)),
            ("user", jx::s(&s.user)),
            ("kind", jx::s(if s.token.is_some() { "token" } else { "cookie" })),
            ("client", jx::s(&s.client)),
            ("created_at", jx::s(&timefmt::iso8601(s.created_ms))),
            ("last_seen_at", jx::s(&timefmt::iso8601(s.last_ms.load(std::sync::atomic::Ordering::SeqCst)))),
            ("admin_mode", jx::b(admin_until.is_some())),
            ("expires_at", admin_until.map_or(Json::Null, |t| jx::s(&timefmt::iso8601(t)))),
            ("locks", jx::n(locks as u64)),
        ]));
    }
    paging::respond_list(ctx, out)
}

pub fn end_session(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.param("id").to_string();
    // authz-b1 W6: ending a privileged person's session is a credential act on them
    if let Some(s) = ctx.api.sessions.find_public(&id) {
        if ctx.api.sys.user(&s.user)?.is_some_and(|u| !u.admin_privileges.is_empty()) {
            ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
        }
    }
    let Some(s) = ctx.api.sessions.end_public(&id) else {
        return Err(ApiError::new(404, "session.not_found", "There is no such session."));
    };
    let ident = ctx.ident()?;
    // authz-b1 W17, C25 h: a privileged person whose session another person ended is told
    if s.user != ident.user.name && ctx.api.sys.user(&s.user)?.is_some_and(|u| !u.admin_privileges.is_empty()) {
        let _ = ctx.api.sys.credential_notice(&s.user, "a session of yours was ended", &ident.user.name);
    }
    let _ = ctx.api.sys.audit_note(
        &ident.user.name,
        &ctx.client,
        Action::PermissionChange,
        Outcome::Success,
        &id,
        &auth::Note::new("session.ended", format!("ended the session {} of {} ({}): its locks were released", id, s.user, s.client)).s("id", &id).s("user", &s.user).s("client", &s.client),
    );
    Ok(Response::new(204))
}

fn describe(dbh: &crate::dbs::DbHandle, t: &Target) -> (String, String) {
    let files = dbh.files().unwrap_or_default();
    match t {
        Target::Record(ks, id) => (files.iter().find(|f| f.ks == *ks).map_or(format!("#{}", ks), |f| f.name.clone()), String::from_utf8_lossy(id).into_owned()),
        Target::File(ks) => (files.iter().find(|f| f.ks == *ks).map_or(format!("#{}", ks), |f| f.name.clone()), String::new()),
        #[allow(unreachable_patterns)]
        other => (format!("{:?}", other), String::new()),
    }
}

/// The sessions that hold locks in a database: (transaction session id, public session id, person, [(lock number, target)]).
type Owner = (u64, String, String, Vec<(u64, Target)>);

fn owners(ctx: &Ctx, db: &str) -> Vec<Owner> {
    let mut owners: Vec<Owner> = Vec::new();
    for (pid, s) in ctx.api.sessions.list() {
        if let Ok(m) = s.txns.try_lock() {
            if let Some(t) = m.get(db) {
                let held: Vec<(u64, Target)> = s.locks.lock().unwrap_or_else(|e| e.into_inner()).held.iter().filter(|(_, (d, _))| d == db).map(|(n, (_, t))| (*n, t.clone())).collect();
                owners.push((t.id() as u64, pid, s.user.clone(), held));
            }
        }
    }
    owners
}

/// `ops.all`: every lock of the database (to see, or to release) is an admin's, in admin mode.
fn ops_all(ctx: &Ctx) -> ApiResult<()> {
    let i = ctx.ident()?;
    let subject = auth::authz::Subject::request(ctx.door(), &i.user, i.token.as_ref(), i.elevated());
    auth::authz::decide(&subject, auth::authz::Privilege::OpsAll, &auth::authz::Object::db(ctx.param("db")), &auth::authz::NoFacts)?;
    Ok(())
}

pub fn list_locks(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let all = match ctx.req.query_param("all").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(ApiError::bad("The all parameter is true or false.")),
    };
    if all {
        ops_all(ctx)?;
    }
    let owners = owners(ctx, &dbh.name);
    let mine = ctx.ident()?.session.txns.try_lock().ok().and_then(|m| m.get(&dbh.name).map(|t| t.id() as u64));
    let mut out = Vec::new();
    for l in dbh.db.locks().list() {
        let sid = l.session as u64;
        if !all && Some(sid) != mine {
            continue;
        }
        let (file, id) = describe(&dbh, &l.target);
        let owner = owners.iter().find(|o| o.0 == sid);
        // the number is the one a session was given when it asked for the lock; a lock taken by a write has none
        let number = owner.and_then(|o| o.3.iter().find(|(_, t)| *t == l.target).map(|(n, _)| *n));
        let mut m = vec![("lock", number.map_or(Json::Null, jx::n)), ("file", jx::s(&file))];
        if !id.is_empty() {
            m.push(("id", jx::s(&id)));
        }
        m.push(("mode", jx::s(&format!("{:?}", l.mode).to_ascii_lowercase())));
        m.push(("waiting", jx::b(l.waiting)));
        m.push(("holder", owner.map_or(Json::Null, |o| jx::s(&o.2))));
        m.push(("session", owner.map_or(Json::Null, |o| jx::s(&o.1))));
        out.push(jx::obj(m));
    }
    paging::respond_list(ctx, out)
}

/// `DELETE /dbs/{db}/locks/{lock}`: the holder's own lock; an admin in admin mode (the route's access is a developer or that admin)
/// may release any lock of the database, whoever holds it - audited.  The lock is the number the list shows.
pub fn release_lock(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let not_found = || ApiError::new(404, "lock.not_found", "There is no such lock.");
    let n: u64 = ctx.param("lock").parse().map_err(|_| not_found())?;
    if crate::files::release_own_lock(ctx, n)? {
        return Ok(Response::new(204));
    }
    ops_all(ctx).map_err(|_| not_found())?;
    // another person's lock: found by its number in the sessions that hold locks in this database
    let mut found: Option<(Target, std::sync::Arc<crate::ApiSession>, String)> = None;
    for (pid, s) in ctx.api.sessions.list() {
        let target = s.locks.lock().unwrap_or_else(|e| e.into_inner()).held.get(&n).filter(|(d, _)| *d == dbh.name).map(|(_, t)| t.clone());
        if let Some(t) = target {
            found = Some((t, s, pid));
            break;
        }
    }
    let Some((target, owner, pid)) = found else { return Err(not_found()) };
    // the owner's transaction session (it may be busy in a request: wait for it a little)
    let mut txn_id: Option<u64> = None;
    for _ in 0..20 {
        if let Ok(m) = owner.txns.try_lock() {
            txn_id = m.get(&dbh.name).map(|t| t.id() as u64);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut released = 0u64;
    match txn_id {
        Some(sid) => {
            if dbh.db.locks().release(sid as _, &target) {
                released += 1;
            }
        }
        None => {
            for l in dbh.db.locks().list().into_iter().filter(|l| l.target == target && !l.waiting) {
                if dbh.db.locks().release(l.session, &target) {
                    released += 1;
                }
            }
        }
    }
    owner.locks.lock().unwrap_or_else(|e| e.into_inner()).held.remove(&n);
    let (file, id) = describe(&dbh, &target);
    let note = auth::Note::new("lock.released", format!("released the lock {} on {} {} held by {}", n, file, if id.is_empty() { "(file)" } else { &id }, owner.user))
        .n("lock", n)
        .s("file", &file)
        .s("holder", &owner.user)
        .s("session", &pid);
    let _ = ctx.api.sys.audit_note(&ctx.ident()?.user.name, &ctx.client, Action::PermissionChange, Outcome::Success, &dbh.name, &note);
    if released == 0 {
        // the holder had let go meanwhile: the number is gone now all the same
        return Err(not_found());
    }
    Ok(Response::new(204))
}
