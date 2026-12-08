// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Streamed exports (interface step V3, section 13): `Accept: text/csv` or `Accept: application/x-ndjson` on the records list gives the
//! whole answer (no paging) as a chunked stream read from ONE snapshot, with `Vary: Accept`.  NDJSON is one record object a line and
//! ends with `{"end": "complete", "count": N}`; CSV is a header row, a row per record and ends with `#end,complete,N`.  A stream that
//! stops without its closing line did not complete (the snapshot ran out, the server stopped) - the client must treat it as cut short.
//! An `Accept` that names nothing the route can answer is 406.

use crate::err::{ApiError, ApiResult};
use crate::paging::csv_cell;
use crate::recshape::Lens;
use crate::records::{fields_param, project, valid_id};
use crate::Ctx;
use auth::jx;
use http::{Response, Sink};
use journal::audit::{Action, Entry, Outcome};
use store::Direction;
use text::json::Json;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Format {
    Csv,
    Ndjson,
}

/// The format the request's `Accept` asks of the records list: None for JSON (the default, `application/json`, `*/*`, no `Accept`), the
/// first of the listed types the route can answer wins; a list of only types it cannot answer is 406.
pub(crate) fn negotiate(ctx: &Ctx) -> ApiResult<Option<Format>> {
    let Some(accept) = ctx.req.header("accept") else { return Ok(None) };
    if accept.trim().is_empty() {
        return Ok(None);
    }
    for part in accept.split(',') {
        let mut it = part.split(';');
        let ty = it.next().unwrap_or("").trim().to_ascii_lowercase();
        // a type given q=0 is one the client refuses
        if it.any(|p| p.trim().replace(' ', "").eq_ignore_ascii_case("q=0") || p.trim().eq_ignore_ascii_case("q=0.0")) {
            continue;
        }
        match ty.as_str() {
            "text/csv" => return Ok(Some(Format::Csv)),
            "application/x-ndjson" => return Ok(Some(Format::Ndjson)),
            "application/json" | "application/*" | "*/*" => return Ok(None),
            _ => {}
        }
    }
    Err(ApiError::new(406, "request.not_acceptable", "This route cannot answer in the format the Accept header asks for. It offers application/json, text/csv, application/x-ndjson; send an Accept header that names one of them.")
        .with("offers", jx::arr_s(["application/json", "text/csv", "application/x-ndjson"]))
        .header("Vary", "Accept"))
}

/// One HTTP chunk.
fn chunk(sink: &mut Sink, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let mut out = format!("{:x}\r\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\r\n");
    sink.send(&out)
}

/// Streams the records of the file of this request in the format asked, all of them (or those of `?where=`, `?prefix=`), cut to `?fields=`.
pub(crate) fn stream(ctx: &mut Ctx, format: Format) -> ApiResult<Response> {
    // refused before anything is done when the streams open are at the bound (2b names row 130)
    crate::system::streams_gate(ctx.api)?;
    let (dbh, p, file) = (ctx.dbh()?.clone(), ctx.principal()?.clone(), ctx.file()?.clone());
    if ctx.raw_view()? {
        return Err(ApiError::bad("An export shows the fields by name. Leave out ?view=raw."));
    }
    // a sensitive file's export writes an audit entry per record: refused while the files of a rekey are rebuilt (the stream cannot say so later)
    if file.sensitive && db::rekey::is_held(&dbh.db) {
        return Err(dbh.rekey_busy());
    }
    let lens = Lens::of(ctx)?;
    lens.check_view(false)?;
    let wanted = fields_param(ctx, &lens, false)?;
    let columns: Vec<String> = match &wanted {
        Some(w) => w.clone(),
        None => lens.field_types().into_iter().map(|(n, _)| n).collect(),
    };
    // the records: every id in order, or the ids a condition names
    let ids: Option<Vec<Vec<u8>>> = match ctx.req.query_param("where").filter(|w| !w.trim().is_empty()) {
        Some(w) => Some(crate::bulk::matching_ids(ctx, &file.name, &w)?),
        None => None,
    };
    let prefix: Option<Vec<u8>> = ctx.req.query_param("prefix").filter(|p| !p.is_empty()).map(|p| valid_id(&p)).transpose()?;
    let client = ctx.client.clone();
    let door = ctx.door();
    // ONE snapshot, taken now: what the stream shows is the file as it is at this moment
    let snap = dbh.db.store().snapshot()?;
    let ct = match format {
        Format::Csv => "text/csv; charset=utf-8",
        Format::Ndjson => "application/x-ndjson",
    };
    Ok(Response::new(200).header("Transfer-Encoding", "chunked").header("Vary", "Accept").header("X-Accel-Buffering", "no").stream(
        ct,
        Box::new(move |sink| {
            let lens = match Lens::new(&dbh, &p, &file, door) {
                Ok(l) => l,
                Err(_) => return,
            };
            let mut count: u64 = 0;
            let mut buf: Vec<u8> = Vec::new();
            if format == Format::Csv {
                buf.extend_from_slice(b"id");
                for c in &columns {
                    buf.push(b',');
                    buf.extend_from_slice(csv_cell(c).as_bytes());
                }
                buf.extend_from_slice(b"\r\n");
            }
            let emit = |rec: Json, buf: &mut Vec<u8>| {
                match format {
                    Format::Ndjson => {
                        buf.extend_from_slice(rec.to_text().as_bytes());
                        buf.push(b'\n');
                    }
                    Format::Csv => {
                        let id = match rec.get_str("id") {
                            Some(s) => s,
                            None => String::new(),
                        };
                        buf.extend_from_slice(csv_cell(&id).as_bytes());
                        for c in &columns {
                            buf.push(b',');
                            let cell = match rec.get_member("fields").and_then(|f| f.get_member(c)) {
                                Some(Json::Str(s)) => s.clone(),
                                Some(Json::Null) | None => String::new(),
                                Some(other) => other.to_text(),
                            };
                            buf.extend_from_slice(csv_cell(&cell).as_bytes());
                        }
                        buf.extend_from_slice(b"\r\n");
                    }
                }
            };
            // the records come in batches of 500 from the one snapshot; an error ends the stream with no closing line
            let mut entries: Vec<Entry> = Vec::new();
            let flush_audit = |entries: &mut Vec<Entry>| -> bool {
                if entries.is_empty() {
                    return true;
                }
                let ok = dbh.db.journals().audit.append(entries).is_ok();
                entries.clear();
                ok
            };
            let take = |id: &[u8], stored: &[u8], buf: &mut Vec<u8>, entries: &mut Vec<Entry>, count: &mut u64| -> bool {
                let Ok(shown) = lens.show(id, stored, false) else { return false };
                if file.sensitive {
                    entries.push(Entry {
                        time_ms: journal::audit::now_ms(),
                        session: 0,
                        actor: p.actor(),
                        client: client.clone(),
                        database: dbh.name.clone(),
                        file: file.ks,
                        record_id: id.to_vec(),
                        fields: shown.clear.clone(),
                        action: Action::Read,
                        outcome: Outcome::Success,
                        before: None,
                        after: None,
                    });
                }
                let rec = match &wanted {
                    Some(w) => project(shown.json, w),
                    None => shown.json,
                };
                emit(rec, buf);
                *count += 1;
                true
            };
            match ids {
                Some(ids) => {
                    for id in ids {
                        if prefix.as_ref().is_some_and(|pf| !id.starts_with(pf)) {
                            continue;
                        }
                        let Ok(got) = snap.get(file.ks, &id) else { return };
                        let Some(stored) = got else { continue };
                        if !take(&id, &stored, &mut buf, &mut entries, &mut count) {
                            return;
                        }
                        if buf.len() >= 32 * 1024 {
                            if !flush_audit(&mut entries) || chunk(sink, &buf).is_err() || sink.stopping() {
                                return;
                            }
                            buf.clear();
                        }
                    }
                }
                None => {
                    let mut from: Option<Vec<u8>> = prefix.clone();
                    let to = prefix.as_ref().and_then(|pf| store::prefix_end(pf));
                    loop {
                        let Ok(rows) = snap.range(file.ks, from.as_deref(), to.as_deref(), Direction::Forward, Some(500)) else { return };
                        let n = rows.len();
                        for (id, stored) in &rows {
                            if !take(id, stored, &mut buf, &mut entries, &mut count) {
                                return;
                            }
                        }
                        if !flush_audit(&mut entries) || chunk(sink, &buf).is_err() || sink.stopping() {
                            return;
                        }
                        buf.clear();
                        match rows.last() {
                            Some((last, _)) if n == 500 => {
                                let mut k = last.clone();
                                k.push(0);
                                from = Some(k);
                            }
                            _ => break,
                        }
                    }
                }
            }
            if !flush_audit(&mut entries) {
                return;
            }
            // the closing line: a stream without it is incomplete
            match format {
                Format::Ndjson => buf.extend_from_slice(format!("{}\n", jx::obj(vec![("end", jx::s("complete")), ("count", jx::n(count))]).to_text()).as_bytes()),
                Format::Csv => buf.extend_from_slice(format!("#end,complete,{}\r\n", count).as_bytes()),
            }
            if chunk(sink, &buf).is_err() {
                return;
            }
            let _ = sink.send(b"0\r\n\r\n");
        }),
    ))
}

/// Small readers of a record's JSON for the CSV rows.
trait Peek {
    fn get_member(&self, k: &str) -> Option<&Json>;
    fn get_str(&self, k: &str) -> Option<String>;
}

impl Peek for Json {
    fn get_member(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }

    fn get_str(&self, k: &str) -> Option<String> {
        match self.get_member(k) {
            Some(Json::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }
}
