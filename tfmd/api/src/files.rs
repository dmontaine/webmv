// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Databases and files, locks, the event stream, the audit views, break glass and health.  Every list is
//! `{"items": [...], "next": ...}` (paging.rs); every time is an RFC 3339 `*_at`; fields are named, never numbered.

use crate::dbs::FileInfo;
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::queries::catalog_error;
use crate::recshape;
use crate::records::with_txn;
use crate::{req_str, Ctx};
use auth::authz::{decide, NoFacts, Object, Privilege, Subject};
use auth::jx::{self, Get};
use auth::Right;
use http::{timefmt, Response};
use journal::audit::{self, Action, AuditJournal, Entry, Outcome};
use locks::{Mode, Target};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use text::json::Json;

/// The number a lock is given when a session asks for it: unique in the server, so the number the list shows is the one
/// `DELETE .../locks/{lock}` takes, whoever asks.
static LOCK_NUMBERS: AtomicU64 = AtomicU64::new(1);

pub fn health(_ctx: &mut Ctx) -> ApiResult<Response> {
    Ok(Response::new(200).json(jx::obj(vec![("status", jx::s("ok"))]).to_text()))
}

pub fn list_databases(ctx: &mut Ctx) -> ApiResult<Response> {
    let id = ctx.ident()?;
    let mut out = Vec::new();
    for name in ctx.api.dbs.names() {
        let raw = ctx.api.sys.users_read_raw(&name);
        if let Some(p) = ctx.api.sys.principal(&id.user, &name, id.token.as_ref(), id.elevated()) {
            out.push(jx::obj(vec![("name", jx::s(&name)), ("role", jx::s(p.role_name())), ("users_read_raw", jx::b(raw))]));
        } else if id.elevated() && id.token.is_none() && (!id.user.admin_privileges.is_empty() || id.user.db_admin.contains(&name)) {
            // Admin mode: the administration of every database, with no role of the person's own in it - for a person holding a system
            // privilege.  A person with db_admin and no system privilege sees their set (and what their grants reach, above), not every
            // database (authz-b2 R8).
            out.push(jx::obj(vec![("name", jx::s(&name)), ("role", Json::Null), ("users_read_raw", jx::b(raw))]));
        }
    }
    paging::respond_list(ctx, out)
}

fn file_json(dbh: &crate::dbs::DbHandle, f: &FileInfo, rights: Vec<&'static str>) -> Json {
    jx::obj(vec![
        ("name", jx::s(&f.name)),
        ("sensitive", jx::b(f.sensitive)),
        ("encrypted", jx::arr_s(recshape::encrypted_names(dbh, f).iter().map(|s| s.as_str()))),
        ("rights", jx::arr_s(rights)),
    ])
}

/// `GET /dbs/{db}/files/{file}`: one file's description - its name, its described fields (name and type), whether it is sensitive
/// and which fields are encrypted.
pub fn get_file(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, file) = (ctx.dbh()?, ctx.file()?);
    let lens = recshape::Lens::of(ctx)?;
    let fields: Vec<Json> = lens.field_types().into_iter().map(|(n, t)| jx::obj(vec![("name", jx::s(&n)), ("type", jx::s(&t))])).collect();
    let body = jx::obj(vec![("name", jx::s(&file.name)), ("fields", Json::Arr(fields)), ("sensitive", jx::b(file.sensitive)), ("encrypted", jx::arr_s(recshape::encrypted_names(dbh, file).iter().map(|s| s.as_str())))]);
    Ok(Response::new(200).json(body.to_text()))
}

pub fn list_files(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?, ctx.principal()?);
    let subject = Subject::of_principal(ctx.door(), p);
    // (which files are listed is `file.read`; the `rights` each lists is shown as they are: display only)
    let list: Vec<Json> = dbh.files()?.iter().filter(|f| decide(&subject, Privilege::FileRead, &Object::db(&dbh.name).file(&f.name), &NoFacts).is_ok()).map(|f| file_json(dbh, f, p.shown_rights_for(&f.name))).collect();
    paging::respond_list(ctx, list)
}

/// The positions of the encrypted fields a body names: the names of described fields (or `F<n>` for a position nothing describes).
fn field_positions(ctx: &Ctx, file: &str, j: &Json) -> ApiResult<Vec<u32>> {
    let dbh = ctx.dbh()?;
    let Json::Arr(a) = j else { return Err(ApiError::new(422, "file.invalid", "The encrypted member is a list of field names. Send the names of described fields.")) };
    let mut v = Vec::new();
    for x in a {
        let Json::Str(name) = x else { return Err(ApiError::new(422, "file.invalid", "The encrypted member is a list of field names. Send the names of described fields.")) };
        match recshape::pos_of(dbh, file, name) {
            Some(pos) if (1..=9999).contains(&pos) => v.push(pos),
            _ => {
                let st = dbh.catalog_state()?;
                let names: Vec<String> = st.files.get(file).and_then(|m| m.def.as_ref()).map(|d| d.fields.iter().filter(|f| f.pos > 0).map(|f| f.name.clone()).collect()).unwrap_or_default();
                let suggestions = query::error::nearest(name, &names);
                return Err(ApiError::new(422, "field.unknown", "There is no such field in this file. The suggestions member names the closest fields.")
                    .with("field", jx::s(name))
                    .with("suggestions", Json::Arr(suggestions.iter().map(|s| jx::s(s)).collect())));
            }
        }
    }
    v.sort_unstable();
    v.dedup();
    Ok(v)
}

pub fn create_file(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let b = ctx.json_body()?;
    let name = req_str(&b, "name")?;
    if name.is_empty() || name.len() > limits::NAME_BYTES || name.bytes().any(|c| c < 0x20 || c == 0x7F || c == b'/') {
        return Err(ApiError::new(422, "file.invalid", "The file is not acceptable. A name has 1 to 255 bytes, no control characters and no slash; field numbers are 1 to 9999.").with("file", jx::s(name)));
    }
    let sensitive = b.boolean("sensitive").unwrap_or(false);
    if b.get("encrypted").is_some() {
        // a field can be named only once it exists
        return Err(ApiError::new(422, "file.invalid", "Encrypted fields are named once the fields exist. Create the file, describe its fields, then send encrypted to PATCH of the file."));
    }
    let _g = dbh.catalog_lock.lock().unwrap_or_else(|e| e.into_inner());
    if dbh.file(name)?.is_some() {
        return Err(ApiError::new(409, "file.exists", "The file exists already. Choose another name.").with("file", jx::s(name)));
    }
    // The catalog's own change path makes the file (its row and its description) and moves
    // `catalog.version`, so every process and the program cache see it.
    let op = jx::obj(vec![("op", jx::s("create_file")), ("file", jx::s(name)), ("sensitive", jx::b(sensitive)), ("encrypted", Json::Arr(Vec::new()))]);
    // DF-55 (H8): the live programs before and after the change, as a catalog change through the catalog route reports them
    let before_live = dbh.catalog_state().ok().and_then(|st| dbh.programs.current_at(&dbh.db, &st).ok());
    dbh.catalog.apply_as(&p.actor(), &ctx.client, crate::records::person_readable(ctx)?, &op).map_err(catalog_error)?;
    let info = dbh.file(name)?.ok_or_else(|| ApiError::internal("The file was made but is not in the catalog."))?;
    let mut doc = file_json(&dbh, &info, p.shown_rights_for(name));
    let after = dbh.catalog_state()?;
    let affected = crate::progs::report_affected(ctx, &dbh, &p, before_live.as_ref(), &after)?;
    if let Json::Obj(m) = &mut doc {
        m.push(("affected_programs".into(), affected));
    }
    Ok(Response::new(201).json(doc.to_text()))
}

pub fn configure_file(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p, file) = (ctx.dbh()?.clone(), ctx.principal()?.clone(), ctx.param("file").to_string());
    let b = ctx.json_body()?;
    // authz-b1 W4 amended: un-marking a file sensitive is a loosening: admin_grants_admin as well
    if b.boolean("sensitive") == Some(false) {
        ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::SettingsAdmin), "")?;
        ctx.ident()?.require_privilege(auth::AdminNeed::One(auth::AdminPrivilege::AdminGrantsAdmin), "")?;
    }
    let _g = dbh.catalog_lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(info) = dbh.file(&file)? else {
        return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(&file)));
    };
    let mut ops: Vec<Json> = Vec::new();
    if let Some(s) = b.boolean("sensitive") {
        ops.push(jx::obj(vec![("op", jx::s("set_sensitive")), ("file", jx::s(&file)), ("sensitive", jx::b(s))]));
    }
    if let Some(j) = b.get("encrypted") {
        let new = field_positions(ctx, &file, j)?;
        if let Some(lost) = info.encrypted.iter().find(|f| !new.contains(f)) {
            return Err(ApiError::new(422, "file.encryption_permanent", "An encrypted field stays encrypted. Leave it in the list.").with("field", jx::s(&recshape::name_at(&dbh, &file, *lost))));
        }
        if new.iter().any(|f| !info.encrypted.contains(f)) {
            ops.push(jx::obj(vec![("op", jx::s("encrypt_fields")), ("file", jx::s(&file)), ("positions", Json::Arr(new.iter().map(|n| jx::n(*n as u64)).collect()))]));
        }
    }
    // The catalog's own change path: each change is one transaction that moves `catalog.version`.
    let before_live = dbh.catalog_state().ok().and_then(|st| dbh.programs.current_at(&dbh.db, &st).ok());
    for op in &ops {
        dbh.catalog.apply_as(&p.actor(), &ctx.client, crate::records::person_readable(ctx)?, op).map_err(catalog_error)?;
    }
    let info = dbh.file(&file)?.ok_or_else(|| ApiError::internal("The file is no longer in the catalog."))?;
    let mut doc = file_json(&dbh, &info, p.shown_rights_for(&file));
    let after = dbh.catalog_state()?;
    let affected = crate::progs::report_affected(ctx, &dbh, &p, before_live.as_ref(), &after)?;
    if let Json::Obj(m) = &mut doc {
        m.push(("affected_programs".into(), affected));
    }
    Ok(Response::new(200).json(doc.to_text()))
}

/// The time a lock request may wait: `wait_seconds` (fractions allowed), at most the server's longest.
fn lock_wait(ctx: &Ctx, b: &Json) -> ApiResult<Duration> {
    if b.get("wait_ms").is_some() {
        return Err(ApiError::bad("The wait_ms member is retired. Send wait_seconds, a number of seconds (fractions allowed)."));
    }
    let secs = match b.get("wait_seconds") {
        None | Some(Json::Null) => 0.0,
        Some(Json::Num(n)) => n.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0).ok_or_else(|| ApiError::bad("The wait_seconds is a number of seconds, zero or more."))?,
        Some(_) => return Err(ApiError::bad("The wait_seconds is a number of seconds, zero or more.")),
    };
    Ok(Duration::from_millis(((secs * 1000.0).round() as u64).min(ctx.api.cfg.lock_wait_max_ms)))
}

pub fn create_lock(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let b = ctx.json_body()?;
    let fname = req_str(&b, "file")?;
    let mode = b.str("mode").unwrap_or("update");
    let wait = lock_wait(ctx, &b)?;
    let file = dbh.file(fname)?.ok_or_else(|| ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(fname)))?;
    let mut record_id: Option<String> = None;
    let (target, m) = match mode {
        "shared" | "update" => {
            let id_text = req_str(&b, "id")?;
            let id = crate::records::valid_id(id_text)?;
            let (need, scope) = if mode == "shared" { (Right::Read, "read") } else { (Right::Update, "update") };
            ctx.require_scope(scope)?;
            decide(&ctx.subject()?, if need == Right::Read { Privilege::FileRead } else { Privilege::FileUpdate }, &Object::db(&dbh.name).file(fname), &NoFacts)?;
            record_id = Some(String::from_utf8_lossy(&id).into_owned());
            (Target::Record(file.ks, id), if mode == "shared" { Mode::Shared } else { Mode::Update })
        }
        "file" => {
            decide(&ctx.subject()?, Privilege::DbDevelop, &Object::db(&dbh.name), &NoFacts).map_err(|d| ApiError::from(d.says("A file lock needs the developer role.")))?;
            ctx.require_scope("update")?;
            decide(&ctx.subject()?, Privilege::FileUpdate, &Object::db(&dbh.name).file(fname), &NoFacts).map_err(|d| ApiError::from(d.says(format!("A file lock needs the update right on the file {}. An administrator may give you that right.", fname))))?;
            (Target::File(file.ks), Mode::Exclusive)
        }
        _ => return Err(ApiError::bad("The mode is shared, update or file.")),
    };
    let ident = ctx.ident()?;
    let n = with_txn(ctx, |s, lm| {
        let mut t = ident.session.locks.lock().unwrap_or_else(|e| e.into_inner());
        if t.held.len() >= limits::LOCKS_PER_SESSION {
            return Err(ApiError::new(429, "lock.too_many", "A session may hold at most the number of locks it already holds. Release one first.").with("count", jx::n(limits::LOCKS_PER_SESSION as u64)));
        }
        lm.acquire(s.id(), target.clone(), m, wait)?;
        let n = LOCK_NUMBERS.fetch_add(1, Ordering::SeqCst);
        t.next = n;
        t.held.insert(n, (dbh.name.clone(), target.clone()));
        Ok(n)
    })?;
    let mut members = vec![("lock", jx::n(n)), ("file", jx::s(fname)), ("mode", jx::s(mode))];
    if let Some(id) = &record_id {
        members.push(("id", jx::s(id)));
    }
    Ok(Response::new(201).json(jx::obj(members).to_text()))
}

/// Releases the lock number `n` when THIS session holds it in this database: true when it did, false when it holds no such lock.
pub(crate) fn release_own_lock(ctx: &Ctx, n: u64) -> ApiResult<bool> {
    let dbh = ctx.dbh()?.clone();
    let ident = ctx.ident()?;
    with_txn(ctx, |s, lm| {
        let mut t = ident.session.locks.lock().unwrap_or_else(|e| e.into_inner());
        match t.held.get(&n) {
            Some((d, target)) if *d == dbh.name => {
                lm.release(s.id(), target);
                t.held.remove(&n);
                Ok(true)
            }
            _ => Ok(false),
        }
    })
}

pub fn events(ctx: &mut Ctx) -> ApiResult<Response> {
    // refused before anything is done when the streams open are at the bound (2b names row 130)
    crate::system::streams_gate(ctx.api)?;
    let (dbh, p, sess) = (ctx.dbh()?.clone(), ctx.principal()?.clone(), ctx.ident()?.session.clone());
    let last = match ctx.req.header("last-event-id").map(str::to_string).or_else(|| ctx.req.query_param("since")) {
        None => None,
        Some(v) => Some(v.trim().parse::<u64>().map_err(|_| ApiError::bad("The Last-Event-ID is the number of the last event you saw."))?),
    };
    let journal_count = dbh.db.journals().audit.count();
    let start = last.map_or(journal_count, |n| n.min(journal_count));
    let ping = ctx.api.cfg.sse_ping;
    let door = ctx.door();
    Ok(Response::new(200).header("X-Accel-Buffering", "no").stream(
        "text/event-stream",
        Box::new(move |sink| {
            let journal = &dbh.db.journals().audit;
            let mut next = start;
            let mut seen = dbh.hub.current();
            let mut last_ping = Instant::now();
            let mut files = dbh.files().unwrap_or_default();
            if sink.send(b"retry: 3000\n: connected\n\n").is_err() {
                return;
            }
            loop {
                if sink.stopping() || !sess.alive() {
                    return;
                }
                while journal.count() > next {
                    let Ok(rows) = journal.entries_versioned(next, 200) else { break };
                    if rows.is_empty() {
                        break;
                    }
                    for (seq, ver, e) in rows {
                        next = seq;
                        // an entry made before the move to format 2 (body version 1) names its file by the
                        // number it had in format 1: it is not told as an event
                        if ver < 2 {
                            continue;
                        }
                        // an agent's approval was made or changed state: told to its person only, and
                        // only that it happened (id and state): what it says is read in the studio
                        if e.file == store::ks::AUDIT_PROJECT && e.action == Action::Write {
                            let what = String::from_utf8_lossy(&e.record_id).into_owned();
                            if let Some(rest) = what.strip_prefix("approval ") {
                                let parts: Vec<&str> = rest.split(' ').collect();
                                if let [id, state, person] = parts.as_slice() {
                                    if *person == p.user() {
                                        let data = jx::obj(vec![("seq", jx::n(seq)), ("id", jx::s(id)), ("state", jx::s(state)), ("at", jx::s(&timefmt::iso8601(e.time_ms)))]);
                                        let msg = format!("id: {}\nevent: approval\ndata: {}\n\n", seq, data.to_text());
                                        if sink.send(msg.as_bytes()).is_err() {
                                            return;
                                        }
                                    }
                                }
                                continue;
                            }
                        }
                        // the studio's events: deployments, promotions, job runs and bulk updates,
                        // told to developers only (they are written to the programs' keyspace)
                        if e.file == store::ks::AUDIT_PROJECT && e.action == Action::Write && e.outcome == Outcome::Success {
                            let what = String::from_utf8_lossy(&e.record_id).into_owned();
                            let kind = ["deploy", "promote", "job", "bulk"].into_iter().find(|k| what.starts_with(k));
                            if let (Some(kind), true) = (kind, decide(&Subject::of_principal(door, &p), Privilege::DbDevelop, &Object::db(&dbh.name), &NoFacts).is_ok()) {
                                let data = jx::obj(vec![("seq", jx::n(seq)), ("what", jx::s(&what)), ("actor", jx::s(&e.actor)), ("at", jx::s(&timefmt::iso8601(e.time_ms)))]);
                                let msg = format!("id: {}\nevent: {}\ndata: {}\n\n", seq, kind, data.to_text());
                                if sink.send(msg.as_bytes()).is_err() {
                                    return;
                                }
                            }
                            continue;
                        }
                        if !matches!(e.action, Action::Write | Action::Delete) || e.file == 0 || e.outcome != Outcome::Success {
                            continue;
                        }
                        if !files.iter().any(|f| f.ks == e.file) {
                            files = dbh.files().unwrap_or_default();
                        }
                        let Some(file) = files.iter().find(|f| f.ks == e.file) else { continue };
                        if decide(&Subject::of_principal(door, &p), Privilege::FileRead, &Object::db(&dbh.name).file(&file.name), &NoFacts).is_err() {
                            continue;
                        }
                        // the keyed ETag of the record as THIS person sees it (null for a delete)
                        let etag = match (e.action, e.after.as_deref()) {
                            (Action::Write, Some(after)) => dbh
                                .catalog_state()
                                .ok()
                                .and_then(|st| recshape::Lens::with_state(&dbh, &p, file, st, door).etag_of(&e.record_id, after).ok())
                                .map_or(Json::Null, |t| jx::s(&t)),
                            _ => Json::Null,
                        };
                        let data = jx::obj(vec![
                            ("seq", jx::n(seq)),
                            ("file", jx::s(&file.name)),
                            ("id", Json::Str(String::from_utf8_lossy(&e.record_id).into_owned())),
                            ("action", jx::s(e.action.name())),
                            ("etag", etag),
                            ("at", jx::s(&timefmt::iso8601(e.time_ms))),
                        ]);
                        let msg = format!("id: {}\nevent: record\ndata: {}\n\n", seq, data.to_text());
                        if sink.send(msg.as_bytes()).is_err() {
                            return;
                        }
                    }
                }
                if last_ping.elapsed() >= ping {
                    if sink.send(b": ping\n\n").is_err() || !sink.client_open() {
                        return;
                    }
                    last_ping = Instant::now();
                }
                seen = dbh.hub.wait(seen, Duration::from_millis(200));
            }
        }),
    ))
}

/// What the entries of a database's audit journal call its files.  An entry made before the move to
/// storage format 2 names its file by the keyspace number the file had in format 1 (the entries'
/// bodies are copied by the move, never rewritten); the move record maps those numbers to the files'
/// ids, and so to the files as they are named now.  An entry made after the move names the file's
/// keyspace now.
struct AuditFiles<'a> {
    files: &'a [FileInfo],
    moved: Option<db::MoveRecord>,
    /// The database, when the entries are its own: what names the fields of a record an entry held.
    dbh: Option<&'a crate::dbs::DbHandle>,
}

impl<'a> AuditFiles<'a> {
    fn new(files: &'a [FileInfo], moved: Option<db::MoveRecord>) -> AuditFiles<'a> {
        AuditFiles { files, moved, dbh: None }
    }

    fn with_db(mut self, dbh: &'a crate::dbs::DbHandle) -> AuditFiles<'a> {
        self.dbh = Some(dbh);
        self
    }

    /// The file entry number `seq` is about, when it is about a file.
    fn resolve(&self, body_version: u8, entry_file: u32) -> Option<&'a FileInfo> {
        // (an entry's body says which numbering its file number is in: version 1 is the old one)
        if body_version < 2 {
            let id = &self.moved.as_ref()?.file_by_v1_ks(entry_file)?.id;
            return self.files.iter().find(|f| f.id == *id);
        }
        self.files.iter().find(|f| f.ks == entry_file)
    }

    /// The names of the fields at `positions` of `file` (`F<n>` for a position nothing describes).
    fn field_names(&self, file: &FileInfo, positions: &[u32]) -> Vec<String> {
        positions.iter().map(|&n| self.dbh.map_or_else(|| format!("F{}", n), |d| recshape::name_at(d, &file.name, n))).collect()
    }
}

struct AuditQuery {
    /// The name of the file asked for.
    file: Option<String>,
    id: Option<String>,
    user: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    /// The entries after this number (the cursor).
    after: u64,
    size: usize,
}

fn audit_query(ctx: &Ctx, files: &[FileInfo]) -> ApiResult<(AuditQuery, bool)> {
    let q = |k: &str| ctx.req.query_param(k);
    let time = |k: &str| -> ApiResult<Option<u64>> {
        match q(k) {
            None => Ok(None),
            Some(t) => timefmt::parse_iso8601(&t).map(Some).ok_or_else(|| ApiError::bad(format!("The {} is a time in RFC 3339, such as 2026-11-23T10:15:30Z. Send it that way.", k))),
        }
    };
    if q("after").is_some() {
        return Err(ApiError::bad("The after parameter is retired. Ask for the next page with cursor, the next value of the previous answer."));
    }
    let file = match q("file") {
        None => None,
        Some(n) => Some(files.iter().find(|f| f.name == n).map(|f| f.name.clone()).ok_or_else(|| ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(&n)))?),
    };
    let page = paging::page_req(ctx)?;
    let after = match &page.cursor {
        None => 0,
        Some(c) => c.strip_prefix("seq:").and_then(|n| n.parse::<u64>().ok()).ok_or_else(|| ApiError::bad("The cursor is not valid for this list. Use the next value of the previous answer exactly as it was given."))?,
    };
    let anchors = match q("anchors").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(ApiError::bad("The anchors parameter is true or false.")),
    };
    Ok((AuditQuery { file, id: q("id"), user: q("user"), from: time("from")?, to: time("to")?, after, size: page.size }, anchors))
}

fn scan_audit(ctx: &Ctx, journal: &AuditJournal, files: &AuditFiles, q: &AuditQuery, anchors: bool) -> ApiResult<Response> {
    let mut out: Vec<Json> = Vec::new();
    let mut cursor = q.after;
    let mut next: Option<String> = None;
    let mut last_in_page = q.after;
    'scan: loop {
        let rows = journal.entries_versioned(cursor, 500).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
        let n = rows.len();
        for (seq, ver, e) in rows {
            cursor = seq;
            if !anchors && e.action == Action::Anchor {
                continue;
            }
            // Entries of the system database written before credentials were kept out of the
            // trail still hold them in the stored bytes (the hash chain is over those, so they are
            // not rewritten): they are redacted here, in what is returned.
            let e = if e.database == auth::SYSTEM_NAME { auth::redact::redact_entry(e) } else { e };
            if q.file.as_ref().is_some_and(|f| files.resolve(ver, e.file).is_none_or(|x| x.name != *f))
                // the id as asked and the id as an entry holds it are compared in NFC: an entry made before the
                // move to format 2 may hold an id in NFD
                || q.id.as_ref().is_some_and(|i| e.record_id != i.as_bytes() && !std::str::from_utf8(&e.record_id).is_ok_and(|r| text::normalize::nfc(r) == text::normalize::nfc(i)))
                // The person, as themself, through a token ("token x (name)") or in admin mode ("name (elevated)").
                || q.user.as_ref().is_some_and(|u| e.actor != *u && !e.actor.ends_with(&format!("({})", u)) && e.actor != format!("{} (elevated)", u))
                || q.from.is_some_and(|t| e.time_ms < t)
                || q.to.is_some_and(|t| e.time_ms >= t)
            {
                continue;
            }
            // one more than the page holds tells that there is a next page
            if out.len() >= q.size {
                next = Some(format!("seq:{}", last_in_page));
                break 'scan;
            }
            out.push(entry_json(seq, ver, &e, files));
            last_in_page = seq;
        }
        if n < 500 {
            break;
        }
    }
    Ok(paging::respond(ctx, out, next))
}

fn entry_json(seq: u64, ver: u8, e: &Entry, files: &AuditFiles) -> Json {
    let resolved = files.resolve(ver, e.file);
    let file = resolved.map(|f| f.name.as_str());
    let field_names: Vec<String> = match resolved {
        Some(f) => files.field_names(f, &e.fields),
        None => Vec::new(),
    };
    let mut items = vec![
        ("seq", jx::n(seq)),
        ("at", jx::s(&timefmt::iso8601(e.time_ms))),
        ("actor", jx::s(&e.actor)),
        ("client", jx::s(&e.client)),
        ("session", jx::n(e.session)),
        ("file", file.map_or(Json::Null, jx::s)),
        ("id", Json::Str(String::from_utf8_lossy(&e.record_id).into_owned())),
        ("fields", jx::arr_s(field_names.iter().map(|s| s.as_str()))),
        ("action", jx::s(e.action.name())),
        ("outcome", jx::s(match e.outcome {
            Outcome::Success => "success",
            Outcome::Denied => "denied",
            Outcome::Failed => "failed",
        })),
    ];
    // An entry stored as data (a code, its params and the English text): `detail` is the English text
    // (as for older entries) and `code` and `params` let a viewer word it in its own language.  An older
    // entry (free text) has neither.
    // (a REFUSED write names its file and record too, and holds its coded note where an accepted one holds the record: never the values)
    if e.action != Action::Anchor && (file.is_none() || e.outcome != Outcome::Success) {
        if let Some(n) = e.after.as_deref().and_then(auth::Note::parse) {
            items.push(("detail", jx::s(&n.text)));
            items.push(("code", jx::s(&n.code)));
            items.push(("params", Json::Obj(n.params)));
            return jx::obj(items);
        }
    }
    if !matches!(e.action, Action::Write | Action::Delete | Action::Anchor) {
        if let Some(a) = &e.after {
            items.push(("detail", Json::Str(String::from_utf8_lossy(a).into_owned())));
        }
    } else if e.action != Action::Anchor {
        // What the journal holds of a write or delete: a record of a file is shown by its field names
        // with the encrypted ones masked (as every viewer sees them); a studio entry (a deployment, a
        // bulk run, ...) is shown as the text it holds.
        let render = |data: &[u8]| -> Option<Json> {
            match resolved {
                Some(f) => {
                    let mut d = data.to_vec();
                    for &n in &f.encrypted {
                        if let Ok(m) = record::enc::mask_field(n as usize, &d, crate::MASK) {
                            d = m;
                        }
                    }
                    if let Some(named) = files.dbh.and_then(|dbh| recshape::named_view(dbh, &f.name, &e.record_id, &d, &f.encrypted)) {
                        return Some(named);
                    }
                    let t = text::json::to_json_fields(&String::from_utf8_lossy(&d));
                    text::json::parse(&t).ok()
                }
                None => std::str::from_utf8(data).ok().filter(|t| t.len() <= 16 * 1024 && !t.contains('\u{0}')).map(|t| Json::Str(t.to_string())),
            }
        };
        if let Some(j) = e.after.as_deref().and_then(render) {
            items.push(("after", j));
        }
        if let Some(j) = e.before.as_deref().and_then(render) {
            items.push(("before", j));
        }
    }
    jx::obj(items)
}

pub fn audit(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?;
    let files = dbh.files()?;
    let (q, anchors) = audit_query(ctx, &files)?;
    scan_audit(ctx, &dbh.db.journals().audit, &AuditFiles::new(&files, dbh.db.move_record()).with_db(dbh), &q, anchors)
}

pub fn system_audit(ctx: &mut Ctx) -> ApiResult<Response> {
    let (q, anchors) = audit_query(ctx, &[])?;
    scan_audit(ctx, &ctx.api.sys.journals().audit, &AuditFiles::new(&[], None), &q, anchors)
}

pub fn break_glass(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    // The route's access rule already needs an admin in admin mode; the glass works only while the
    // session stays in it (`DbHandle::may_decrypt`).
    decide(&ctx.subject()?, Privilege::BreakGlass, &Object::db(&dbh.name), &NoFacts).map_err(|d| ApiError::from(d.says("Break glass needs admin mode. Enter admin mode first.")))?;
    let b = ctx.json_body()?;
    let fname = req_str(&b, "file")?;
    let field_name = match b.get("field") {
        Some(Json::Str(s)) => s.as_str(),
        _ => return Err(ApiError::new(422, "breakglass.invalid", "Break glass is not acceptable. Name an encrypted field of the file and give a reason.")),
    };
    let reason = req_str(&b, "reason")?;
    let minutes = b.num("minutes").unwrap_or(15);
    let file = dbh.file(fname)?.ok_or_else(|| ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(fname)))?;
    let field = recshape::pos_of(&dbh, fname, field_name).filter(|f| file.encrypted.contains(f));
    let Some(field) = field else {
        return Err(ApiError::new(422, "breakglass.invalid", "Break glass is not acceptable. Name an encrypted field of the file and give a reason.").with("field", jx::s(field_name)));
    };
    if reason.trim().chars().count() < 5 {
        return Err(ApiError::new(422, "breakglass.invalid", "Break glass is not acceptable. Name an encrypted field of the file and give a reason.").with("field", jx::s("reason")));
    }
    if !(1..=60).contains(&minutes) {
        return Err(ApiError::new(422, "breakglass.invalid", "Break glass is not acceptable. Name an encrypted field of the file and give a reason.").with("field", jx::s("minutes")));
    }
    let entry = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: p.actor(),
        client: ctx.client.clone(),
        database: dbh.name.clone(),
        file: file.ks,
        record_id: format!("break glass on field {}", recshape::name_at(&dbh, fname, field)).into_bytes(),
        fields: vec![field],
        action: Action::KeyEvent,
        outcome: Outcome::Success,
        before: None,
        after: Some(reason.as_bytes().to_vec()),
    };
    dbh.db.journals().record(entry).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
    dbh.glass.lock().unwrap_or_else(|e| e.into_inner()).push(crate::Glass { user: p.user().to_string(), file: fname.to_string(), field, until: Instant::now() + Duration::from_secs(minutes * 60) });
    let expires_at = timefmt::iso8601(audit::now_ms() + minutes * 60_000);
    Ok(Response::new(200).json(jx::obj(vec![("expires_at", jx::s(&expires_at))]).to_text()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::moverec::{MovedFileRec, MoveRecord};

    fn file(name: &str, ks: u32, id: &str) -> FileInfo {
        let mut f = FileInfo::new(name, ks, false, vec![3]);
        f.id = id.to_string();
        f
    }

    /// An entry made before the move names its file by the keyspace the file had in format 1; one made after
    /// names the keyspace it has now.  Both belong to the file (by its id), whatever it is called.
    #[test]
    fn an_entry_from_before_the_move_is_found_by_the_files_id_not_its_number() {
        let files = vec![file("CUSTOMERS", 32, "c0ffee"), file("ORDERS", 33, "0dd")];
        let moved = MoveRecord { v1_names: vec!["main".into()], audit_last_v1: 10, files: vec![MovedFileRec { id: "c0ffee".into(), v1_name: "CUSTOMERS".into(), v1_ks: 16, ks: 32, fields: Vec::new() }], held: Vec::new() };
        let af = AuditFiles::new(&files, Some(moved));
        // an entry with a version-1 body (made before the move): 16 was CUSTOMERS; 32 was nobody's
        assert_eq!(af.resolve(1, 16).map(|f| f.name.as_str()), Some("CUSTOMERS"));
        assert_eq!(af.resolve(1, 32), None, "a number format 1 never gave a file");
        // a version-2 body (from the move on): the keyspace now
        assert_eq!(af.resolve(2, 32).map(|f| f.name.as_str()), Some("CUSTOMERS"));
        assert_eq!(af.resolve(2, 33).map(|f| f.name.as_str()), Some("ORDERS"));
        assert_eq!(af.resolve(2, 16), None);
        // a database that was never moved: the keyspace
        let plain = AuditFiles::new(&files, None);
        assert_eq!(plain.resolve(2, 33).map(|f| f.name.as_str()), Some("ORDERS"));
    }

    /// Without a catalog to ask, a field is named by its position the way an undescribed field is (`F3`).
    #[test]
    fn an_audit_entrys_fields_are_names() {
        let files = vec![file("ORDERS", 33, "0dd")];
        let af = AuditFiles::new(&files, None);
        assert_eq!(af.field_names(&files[0], &[3, 5]), vec!["F3".to_string(), "F5".to_string()]);
    }
}
