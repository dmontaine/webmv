// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `Idempotency-Key` (interface step V3, section 13): an optional header of the client's own on every POST that is not read-only.  The
//! first answer to a request with a key is kept for 24 hours, bound to the credential that sent it; a repeat with the same key answers
//! that first answer with `Idempotent-Replayed: true`, and the same key with another body or route is `422 idempotency.mismatch`.
//! The kept answers are records of the system database (the `IDEMPOTENCY` keyspace, under the key `idem/...`), so they survive a restart.
//!
//! Not kept: an answer that is a stream; a 5xx; a 423 or 429 (a retry is what those want); the answer of `createToken` (it shows a
//! secret once, and a second copy of it at rest is not what the person asked for - that route takes no key).  Two requests with the
//! same key at once take turns: the second waits for the first and then replays it.

use crate::err::{ApiError, ApiResult};
use crate::routes::{Access, Route};
use crate::{Api, Ctx};
use auth::jx::{self, Get};
use http::{Body, Response};
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use store::{Direction, Reader};
use text::json::{self, Json};

/// The keyspace the kept answers live in (the system database's `IDEMPOTENCY` since storage format 3: one kind of record, under `idem/`).
const KS: u32 = store::ks::IDEMPOTENCY;
const PREFIX: &str = "idem/";
/// How long an answer is kept: 24 hours.
pub(crate) const KEEP_MS: u64 = 24 * 60 * 60 * 1000;
/// The longest key.
const MAX_KEY: usize = 255;

/// The keys being worked on now, so a repeat that arrives meanwhile waits for the first.
#[derive(Default)]
pub(crate) struct InFlight {
    m: Mutex<HashSet<String>>,
    cv: Condvar,
}

/// What `begin` found.
pub(crate) enum Step {
    /// The first answer, to be sent again.
    Replay(Response),
    /// Run the request; when it is a keyed one, `finish` keeps its answer.
    Go(Option<Pending>),
}

/// A keyed request that is running.
pub(crate) struct Pending {
    record_key: String,
    fingerprint: String,
    flight: Arc<InFlight>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let mut g = self.flight.m.lock().unwrap_or_else(|e| e.into_inner());
        g.remove(&self.record_key);
        self.flight.cv.notify_all();
    }
}

/// True for a route that takes a key: a POST of a signed-in caller that changes something.
pub(crate) fn takes_key(route: &Route) -> bool {
    if route.method != "POST" || matches!(route.access, Access::Public | Access::Anonymous | Access::Pending | Access::Agent) {
        return false;
    }
    !matches!(
        route.id,
        "runQuery" | "runSavedQuery" | "explainQuery" | "querySentence" | "check" | "diffProject" | "appRunQuery" | "runReport" | "appRunReport" | "aiAsk" | "aiExplain" | "aiBasic" | "recordsGet" | "appTableQuery" | "appTableDistinct" | "appTableRelease" | "createToken" | "signOut" | "leaveElevation" | "elevate" | "setAdminPassword" | "createOauthClient" | "rotateOauthClientSecret"
    )
}

fn credential(ctx: &Ctx) -> Option<String> {
    let id = ctx.ident.as_ref()?;
    Some(match &id.token {
        Some(t) => format!("tok:{}", t.id),
        None => format!("user:{}", id.user.name),
    })
}

fn fingerprint(ctx: &Ctx, route: &Route) -> String {
    let mut data = Vec::new();
    for part in [route.id.as_bytes(), ctx.req.method.as_bytes(), ctx.req.path.as_bytes(), ctx.req.query.as_bytes(), &ctx.req.body] {
        data.extend_from_slice(&(part.len() as u64).to_be_bytes());
        data.extend_from_slice(part);
    }
    crypto::to_hex(&crypto::hash(&data))
}

fn text_to_json(v: &[u8]) -> Option<Json> {
    json::parse(std::str::from_utf8(v).ok()?).ok()
}

/// Looks at the request's `Idempotency-Key`: a kept answer is replayed, a mismatch refused, and a new key claims its turn.
pub(crate) fn begin(ctx: &Ctx, route: &Route) -> ApiResult<Step> {
    let Some(key) = ctx.req.header("idempotency-key") else { return Ok(Step::Go(None)) };
    if !takes_key(route) {
        return Ok(Step::Go(None));
    }
    let key = key.trim();
    if key.is_empty() || key.len() > MAX_KEY || !key.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return Err(ApiError::bad(format!("The Idempotency-Key is 1 to {} visible characters. Send a shorter, plainer key.", MAX_KEY)));
    }
    let Some(cred) = credential(ctx) else { return Ok(Step::Go(None)) };
    let record_key = format!("{}{}", PREFIX, crypto::to_hex(&crypto::hash(format!("{}\0{}", cred, key).as_bytes())));
    let fp = fingerprint(ctx, route);
    let flight = ctx.api.idem.clone();
    // take turns with another request that holds the same key
    {
        let mut g = flight.m.lock().unwrap_or_else(|e| e.into_inner());
        let t0 = Instant::now();
        while g.contains(&record_key) && t0.elapsed() < Duration::from_secs(60) {
            g = flight.cv.wait_timeout(g, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner()).0;
        }
        g.insert(record_key.clone());
    }
    let pending = Pending { record_key: record_key.clone(), fingerprint: fp.clone(), flight };
    if let Some(v) = ctx.api.sys.database().store().get(KS, record_key.as_bytes())? {
        if let Some(j) = text_to_json(&v) {
            if j.num("exp").unwrap_or(0) > Api::now() {
                if j.str("fp") != Some(fp.as_str()) {
                    return Err(ApiError::new(422, "idempotency.mismatch", "This Idempotency-Key was used for another request. Send a new key for a different request."));
                }
                return Ok(Step::Replay(replay(&j)));
            }
        }
    }
    Ok(Step::Go(Some(pending)))
}

fn replay(j: &Json) -> Response {
    let status = j.num("status").unwrap_or(200) as u16;
    let body = text::encode::base64url_decode(j.str("body").unwrap_or("")).unwrap_or_default();
    let mut r = Response::new(status);
    if let Some(Json::Arr(hs)) = j.get("headers") {
        for h in hs {
            if let (Some(k), Some(v)) = (h.str("name"), h.str("value")) {
                if k.eq_ignore_ascii_case("content-type") {
                    r = r.bytes(v, body.clone());
                } else {
                    r = r.header(k, v);
                }
            }
        }
    }
    if !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        r = r.bytes("application/json", body);
    }
    r.header("Idempotent-Replayed", "true")
}

/// Keeps the answer of a keyed request (when it is one that is kept) and gives it back.
pub(crate) fn finish(ctx: &Ctx, p: Pending, resp: Response) -> Response {
    let keep = !matches!(resp.status, 423 | 429) && resp.status < 500;
    let Body::Bytes(body) = &resp.body else { return resp };
    if !keep {
        return resp;
    }
    let headers: Vec<Json> = resp
        .headers
        .iter()
        .filter(|(k, _)| ["content-type", "etag", "location"].contains(&k.to_ascii_lowercase().as_str()))
        .map(|(k, v)| jx::obj(vec![("name", jx::s(k)), ("value", jx::s(v))]))
        .collect();
    let now = Api::now();
    let rec = jx::obj(vec![
        ("kind", jx::s("idempotency/1")),
        ("fp", jx::s(&p.fingerprint)),
        ("status", jx::n(resp.status as u64)),
        ("headers", Json::Arr(headers)),
        ("body", jx::s(&text::encode::base64url_encode(body))),
        ("at", jx::n(now)),
        ("exp", jx::n(now + KEEP_MS)),
    ]);
    let mut b = store::Batch::new();
    b.put(KS, p.record_key.as_bytes(), rec.to_text().as_bytes());
    if let Err(e) = ctx.api.sys.database().commit(b, &[]) {
        ctx.api.log("error", "idempotency record not kept", vec![("error", jx::s(&e.to_string()))]);
    }
    resp
}

/// Drops the kept answers whose day is over.
pub(crate) fn sweep(api: &Api) {
    let from = PREFIX.as_bytes().to_vec();
    let to = store::prefix_end(&from);
    let Ok(rows) = api.sys.database().store().range(KS, Some(&from), to.as_deref(), Direction::Forward, None) else { return };
    let now = Api::now();
    let mut b = store::Batch::new();
    for (k, v) in rows {
        if text_to_json(&v).map_or(true, |j| j.num("exp").unwrap_or(0) <= now) {
            b.delete(KS, &k);
        }
    }
    if !b.is_empty() {
        let _ = api.sys.database().commit(b, &[]);
    }
}
