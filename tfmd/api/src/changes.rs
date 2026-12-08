// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The change feed (interface step V3, section 13): `GET /dbs/{db}/changes?since=SEQ` answers `{items: [{seq, file, id, action, etag, at}],
//! next}`, the record changes the caller may read after `SEQ` (exclusive), oldest first; `next` is the sequence number to send as `since`
//! to read on.  The sequence is the database's audit journal's (the same numbers the event stream's ids are), so a change is told once
//! and in order.  The newest `changes_keep` entries of the journal are the ones the feed vouches for: a `since` older than that is
//! `410 changes.gap` (read the records again).  The live tail is the same route with `Accept: text/event-stream`: one `record` event
//! per change, its `id` the sequence number, resumed by `Last-Event-ID` (or `since`); a gap is answered as a problem before the stream
//! starts.

use crate::dbs::{DbHandle, FileInfo};
use crate::err::{ApiError, ApiResult};
use crate::{paging, recshape, Ctx};
use auth::jx::{self, Get};
use auth::authz::{Door, Object, Privilege};
use auth::Principal;
use http::{timefmt, Response};
use journal::audit::{Action, Entry, Outcome};
use std::sync::Arc;
use std::time::{Duration, Instant};
use text::json::Json;

/// What the caller sees of one journal entry: the change, or None when it is not a record change the caller may read.
struct Teller<'a> {
    dbh: &'a Arc<DbHandle>,
    p: &'a Principal,
    /// The door the request came through (the change feed shows only what `file.read` allows).
    door: Door,
    files: Vec<FileInfo>,
    /// Only this file's changes (`?file=NAME`).
    only: Option<String>,
}

impl Teller<'_> {
    fn tell(&mut self, seq: u64, e: &Entry) -> Option<Json> {
        if !matches!(e.action, Action::Write | Action::Delete) || e.file == 0 || e.outcome != Outcome::Success {
            return None;
        }
        // the studio's own entries (deployments, jobs, approvals) are not record changes
        if e.file == store::ks::AUDIT_PROJECT {
            return None;
        }
        if !self.files.iter().any(|f| f.ks == e.file) {
            self.files = self.dbh.files().unwrap_or_default();
        }
        let file = self.files.iter().find(|f| f.ks == e.file)?;
        if self.only.as_deref().is_some_and(|o| o != file.name) {
            return None;
        }
        if crate::facts::ask(self.door, self.p, Privilege::FileRead, &Object::db(&self.dbh.name).file(&file.name)).is_err() {
            return None;
        }
        // the keyed ETag of the record as THIS person sees it (null for a delete)
        let etag = match (e.action, e.after.as_deref()) {
            (Action::Write, Some(after)) => self
                .dbh
                .catalog_state()
                .ok()
                .and_then(|st| recshape::Lens::with_state(self.dbh, self.p, file, st, self.door).etag_of(&e.record_id, after).ok())
                .map_or(Json::Null, |t| jx::s(&t)),
            _ => Json::Null,
        };
        Some(jx::obj(vec![
            ("seq", jx::n(seq)),
            ("file", jx::s(&file.name)),
            ("id", Json::Str(String::from_utf8_lossy(&e.record_id).into_owned())),
            ("action", jx::s(e.action.name())),
            ("etag", etag),
            ("at", jx::s(&timefmt::iso8601(e.time_ms))),
        ]))
    }
}

fn gap() -> ApiError {
    ApiError::new(410, "changes.gap", "The changes after that sequence number are no longer kept. Read the records again and start the feed from the newest sequence number.")
}

/// How many record changes the feed keeps (the database setting `changes_keep`).
fn keep_of(ctx: &Ctx, dbh: &DbHandle) -> u64 {
    ctx.api.sys.db_value(&dbh.name, "changes_keep").as_u64().unwrap_or(limits::CHANGES_KEEP)
}

/// True for a journal entry that is a record change (whoever may read it): a write or delete of a file's record.
fn is_change(e: &Entry, ver: u8) -> bool {
    ver >= 2 && matches!(e.action, Action::Write | Action::Delete) && e.outcome == Outcome::Success && e.file >= store::ks::FIRST_USER
}

/// The sequence numbers of the record changes after `from` (up to `count`), at most `limit` of them counted from the front when
/// `first` is false, or all of them when `limit` is `u64::MAX`; the second answer is how many there were.
fn changes_after(journal: &journal::audit::AuditJournal, from: u64, count: u64, mut visit: impl FnMut(u64) -> bool) {
    let mut at = from;
    while at < count {
        let Ok(rows) = journal.entries_versioned(at, 500) else { return };
        if rows.is_empty() {
            return;
        }
        for (seq, ver, e) in rows {
            at = seq;
            if is_change(&e, ver) && !visit(seq) {
                return;
            }
        }
    }
}

/// True when a record change after `since` has been dropped: more than `keep` record changes lie after it.  (Fewer than `keep` entries
/// after it can hold no more than `keep` changes, so the journal is read only when it matters.)
fn dropped_after(journal: &journal::audit::AuditJournal, since: u64, count: u64, keep: u64) -> bool {
    if count.saturating_sub(since) <= keep {
        return false;
    }
    let mut n = 0u64;
    changes_after(journal, since, count, |_| {
        n += 1;
        n <= keep
    });
    n > keep
}

/// Where the feed starts when no `since` is given: the sequence number before the oldest record change kept (0 when nothing was dropped).
fn window_start(journal: &journal::audit::AuditJournal, count: u64, keep: u64) -> u64 {
    if count <= keep {
        return 0;
    }
    let mut seqs: Vec<u64> = Vec::new();
    changes_after(journal, 0, count, |s| {
        seqs.push(s);
        true
    });
    if (seqs.len() as u64) <= keep {
        0
    } else {
        // the change just before the first one kept is the number to ask from
        seqs[seqs.len() - keep as usize - 1]
    }
}

fn since_of(ctx: &Ctx) -> ApiResult<Option<u64>> {
    let sent = ctx.req.header("last-event-id").map(str::to_string).or_else(|| ctx.req.query_param("since"));
    match sent {
        None => Ok(None),
        Some(v) => v.trim().parse::<u64>().map(Some).map_err(|_| ApiError::bad("The since parameter is the sequence number of the last change you saw, a whole number. Send one, or leave it out.")),
    }
}

fn wants_stream(ctx: &Ctx) -> bool {
    ctx.req.header("accept").is_some_and(|a| a.to_ascii_lowercase().contains("text/event-stream"))
}

pub fn changes(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let journal = &dbh.db.journals().audit;
    let count = journal.count();
    let keep = keep_of(ctx, &dbh);
    // the order: the credential and the gates (before the handler), then the input, then the state (the gap)
    let given = since_of(ctx)?;
    let stream_wanted = wants_stream(ctx);
    // the live tail is a stream: refused before anything else is done when the streams open are at the bound (2b names row 130)
    if stream_wanted {
        crate::system::streams_gate(ctx.api)?;
    }
    let page = if stream_wanted { None } else { Some(paging::page_req(ctx)?) };
    let cursor_seq = match page.as_ref().and_then(|p| p.cursor.as_ref()) {
        None => None,
        Some(c) => Some(c.strip_prefix("s:").and_then(|n| n.parse::<u64>().ok()).ok_or_else(|| ApiError::bad("The cursor is not valid for this list. Use the next value of the previous answer exactly as it was given."))?),
    };
    let only = match ctx.req.query_param("file").filter(|f| !f.is_empty()) {
        Some(f) => {
            if dbh.file(&f)?.is_none() {
                return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(&f)));
            }
            Some(f)
        }
        None => None,
    };
    let from = cursor_seq.or(given);
    if from.is_some_and(|s| dropped_after(journal, s, count, keep)) {
        return Err(gap());
    }
    if stream_wanted {
        return stream(ctx, dbh, p, from.map_or(count, |s| s.min(count)), only);
    }
    let page = page.expect("a JSON page");
    let lo = if from.is_none() { window_start(journal, count, keep) } else { 0 };
    let mut at = from.unwrap_or(lo).min(count);
    let mut teller = Teller { dbh: &dbh, p: &p, door: ctx.door(), files: dbh.files()?, only };
    let mut items: Vec<Json> = Vec::new();
    // one more than a page is looked for: that is how the end is known
    'scan: while at < count {
        let rows = journal.entries_versioned(at, 200).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))?;
        if rows.is_empty() {
            break;
        }
        for (seq, ver, e) in rows {
            at = seq;
            // an entry made before the move to format 2 names its file by the number it had in format 1: not told
            if ver >= 2 {
                if let Some(item) = teller.tell(seq, &e) {
                    items.push(item);
                    if items.len() > page.size {
                        break 'scan;
                    }
                }
            }
        }
    }
    let more = items.len() > page.size;
    items.truncate(page.size);
    // `next` is the opaque cursor of the page after (null at the end); a caller who is up to date polls again with the last `seq` it read
    let next = if more { items.last().and_then(|i| i.num("seq")).map(|s| format!("s:{}", s)) } else { None };
    Ok(paging::respond(ctx, items, next))
}

/// The live tail: `record` events from `start` on, until the client goes or the session ends.
fn stream(ctx: &Ctx, dbh: Arc<DbHandle>, p: Principal, start: u64, only: Option<String>) -> ApiResult<Response> {
    let sess = ctx.ident()?.session.clone();
    let ping = ctx.api.cfg.sse_ping;
    let door = ctx.door();
    Ok(Response::new(200).header("X-Accel-Buffering", "no").stream(
        "text/event-stream",
        Box::new(move |sink| {
            let journal = &dbh.db.journals().audit;
            let mut next = start;
            let mut seen = dbh.hub.current();
            let mut last_ping = Instant::now();
            let mut teller = Teller { dbh: &dbh, p: &p, door, files: dbh.files().unwrap_or_default(), only };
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
                        if ver < 2 {
                            continue;
                        }
                        if let Some(item) = teller.tell(seq, &e) {
                            let msg = format!("id: {}\nevent: record\ndata: {}\n\n", seq, item.to_text());
                            if sink.send(msg.as_bytes()).is_err() {
                                return;
                            }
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
