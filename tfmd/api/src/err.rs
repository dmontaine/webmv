// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Errors of the API: RFC 9457 problem documents with a stable `code` (the registry, `registry.rs`, holds every code, its
//! status and its message), the request id as `instance`, and for the one 403 a `reason`.

use auth::jx;
use http::Response;
use text::json::Json;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: std::borrow::Cow<'static, str>,
    pub detail: String,
    pub headers: Vec<(String, String)>,
    /// Further members of the problem document.
    pub extra: Vec<(String, Json)>,
    /// The admin privilege a refusal by privilege names (a privilege, or `all`): never a member of the problem (C21), only the audit
    /// entry's `params.privilege`.
    pub privilege: Option<&'static str>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: u16, code: &'static str, detail: impl Into<String>) -> ApiError {
        ApiError { status, code: std::borrow::Cow::Borrowed(code), detail: detail.into(), headers: Vec::new(), extra: Vec::new(), privilege: None }
    }

    /// An error whose code is computed (a BASIC run-time error's own code).
    pub fn dynamic(status: u16, code: String, detail: impl Into<String>) -> ApiError {
        ApiError { status, code: std::borrow::Cow::Owned(code), detail: detail.into(), headers: Vec::new(), extra: Vec::new(), privilege: None }
    }

    pub fn header(mut self, k: &str, v: &str) -> ApiError {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    pub fn with(mut self, k: &str, v: Json) -> ApiError {
        self.extra.push((k.to_string(), v));
        self
    }

    pub fn bad(detail: impl Into<String>) -> ApiError {
        ApiError::new(400, "request.invalid", detail)
    }

    pub fn internal(detail: impl std::fmt::Display) -> ApiError {
        ApiError::new(500, "server.internal", detail.to_string())
    }

    /// The one 403: `permission.denied` with its `reason` (one of `registry::REASONS`).
    pub fn denied(reason: &'static str, detail: impl Into<String>) -> ApiError {
        debug_assert!(crate::registry::REASONS.contains(&reason), "unknown reason {}", reason);
        ApiError::new(403, "permission.denied", detail).with("reason", jx::s(reason))
    }

    /// A closed gate (a switch an administrator opens): `permission.denied`, `reason: "gate"`, `gate: "<switch>"`.
    pub fn gate(switch: &str, detail: impl Into<String>) -> ApiError {
        ApiError::new(403, "permission.denied", detail).with("reason", jx::s("gate")).with("gate", jx::s(switch))
    }

    /// A refusal for the person's role (the commonest reason).
    pub fn forbidden(detail: impl Into<String>) -> ApiError {
        ApiError::denied("role", detail)
    }

    /// The problem document as a response, with the request's id as `instance`.
    pub fn into_response_for(self, request_id: &str) -> Response {
        self.respond(Some(request_id))
    }

    /// The problem document as a response, without a request id (for code that has none to hand).
    pub fn into_response(self) -> Response {
        self.respond(None)
    }

    /// The problem document as JSON (no `instance` unless a request id is given): what a batch's result carries for an item that failed.
    pub fn problem_json(&self, request_id: Option<&str>) -> Json {
        let mut items = vec![
            ("type", jx::s(&format!("urn:webmv:problem:{}", self.code))),
            ("title", jx::s(http::reason(self.status))),
            ("status", jx::n(self.status as u64)),
            ("code", jx::s(&self.code)),
            ("detail", jx::s(&self.detail)),
        ];
        if let Some(id) = request_id {
            items.push(("instance", jx::s(id)));
        }
        for (k, v) in &self.extra {
            items.push((k.as_str(), v.clone()));
        }
        jx::obj(items)
    }

    fn respond(self, request_id: Option<&str>) -> Response {
        let mut items = vec![
            ("type", jx::s(&format!("urn:webmv:problem:{}", self.code))),
            ("title", jx::s(http::reason(self.status))),
            ("status", jx::n(self.status as u64)),
            ("code", jx::s(&self.code)),
            ("detail", jx::s(&self.detail)),
        ];
        if let Some(id) = request_id {
            items.push(("instance", jx::s(id)));
        }
        for (k, v) in &self.extra {
            items.push((k.as_str(), v.clone()));
        }
        let mut r = Response::new(self.status).bytes("application/problem+json", jx::obj(items).to_text().into_bytes());
        for (k, v) in self.headers {
            r = r.header(&k, &v);
        }
        r
    }

    /// The `reason` of a 403, when it has one.
    pub fn reason(&self) -> Option<&str> {
        self.extra.iter().find(|(k, _)| k == "reason").and_then(|(_, v)| if let Json::Str(s) = v { Some(s.as_str()) } else { None })
    }
}

/// What a refusal of `auth::authz::decide` says, as the problem document: its status, `code`, `reason`, the switch of a closed gate
/// and the headers - the members in the order `ApiError::denied` and `ApiError::gate` always gave them.
impl From<auth::authz::Denied> for ApiError {
    fn from(d: auth::authz::Denied) -> ApiError {
        // (the code is `decide`'s own: the registry test reads the codes of `auth/src/authz.rs` as it does these sources)
        let mut e = ApiError { status: d.status, code: std::borrow::Cow::Borrowed(d.code), detail: d.detail, headers: Vec::new(), extra: Vec::new(), privilege: d.privilege };
        if let Some(r) = d.reason {
            e = e.with("reason", jx::s(r));
        }
        if let Some(g) = d.gate.filter(|_| d.reason == Some("gate")) {
            e = e.with("gate", jx::s(g));
        }
        for (k, v) in &d.headers {
            e = e.header(k, v);
        }
        e
    }
}

/// Refuses a body that carries a member renamed in V1 (`old`), naming the new name: an old member is never silently ignored.
pub(crate) fn refuse_old_members(body: &Json, table: &[(&str, &str)]) -> Result<(), ApiError> {
    for (old, new) in table {
        if let Json::Obj(items) = body {
            if items.iter().any(|(k, _)| k == old) {
                return Err(ApiError::bad(format!("The member {} is called {} now. Send {} instead.", old, new, new)).with("field", jx::s(old)).with("use", jx::s(new)));
            }
        }
    }
    Ok(())
}

/// True for the internal error of a request that was in flight when the files under it were swapped (a rekey's phase 1, a restore's swap):
/// the handle it held was closed, so nothing it did was committed.  Such a request is answered `409 backup.busy`, never a 500.
pub fn met_replaced_files(e: &ApiError) -> bool {
    e.status == 500 && e.code == "server.internal" && (e.detail.contains(journal::RETIRED_MESSAGE) || e.detail.contains("the handle is closed"))
}

/// `busy()` (the database's `replaced_busy`) when `e` is the error of a request that met swapped files, else `e` unchanged.
pub(crate) fn busy_if_replaced(e: ApiError, busy: impl FnOnce() -> ApiError) -> ApiError {
    if met_replaced_files(&e) {
        busy()
    } else {
        e
    }
}

/// The `detail` of a problem-document response of status 500 or more, for the server's log (the product's own message; a detail is
/// cut at 500 characters so a message that quotes a long value never fills the log).
pub(crate) fn server_error_detail(resp: &Response) -> Option<String> {
    if resp.status < 500 {
        return None;
    }
    let http::Body::Bytes(b) = &resp.body else { return None };
    let j = text::json::parse(std::str::from_utf8(b).ok()?).ok()?;
    match j {
        Json::Obj(items) => items.into_iter().find(|(k, _)| k == "detail").and_then(|(_, v)| if let Json::Str(s) = v { Some(s.chars().take(500).collect()) } else { None }),
        _ => None,
    }
}

#[cfg(test)]
mod replaced_tests {
    use super::*;

    #[test]
    fn authorisation_that_met_a_closed_handle_answers_busy_and_another_500_stays() {
        let busy = || ApiError::new(409, "backup.busy", "again").header("Retry-After", "5");
        let e = busy_if_replaced(ApiError::internal(store::Error::Io("the handle is closed".into())), busy);
        assert_eq!((e.status, &*e.code), (409, "backup.busy"));
        assert!(e.headers.iter().any(|(k, _)| k == "Retry-After"));
        let e = busy_if_replaced(ApiError::internal("disk full"), busy);
        assert_eq!((e.status, &*e.code), (500, "server.internal"));
        let e = busy_if_replaced(ApiError::new(401, "auth.required", "sign in"), busy);
        assert_eq!(e.status, 401);
    }

    #[test]
    fn a_500_response_gives_its_detail_for_the_log_and_a_400_gives_none() {
        let r = ApiError::internal("journal failure: x").into_response_for("r1");
        assert_eq!(server_error_detail(&r).as_deref(), Some("journal failure: x"));
        assert_eq!(server_error_detail(&ApiError::bad("no").into_response_for("r2")), None);
        let long = ApiError::internal("y".repeat(900)).into_response_for("r3");
        assert_eq!(server_error_detail(&long).unwrap().chars().count(), 500);
    }

    #[test]
    fn a_request_that_met_a_closed_handle_is_not_a_500_and_another_internal_error_is_left_alone() {
        // the two sentences of the store and of the journal that a rekey's swap leaves behind a request in flight
        assert!(met_replaced_files(&ApiError::internal("journal failure: transaction archive: i/o error: this database was replaced by a restore a moment ago: this handle is closed; try the request again")));
        assert!(met_replaced_files(&ApiError::internal(store::Error::Io("this database's files were replaced by a restore: the handle is closed, open the database again".into()))));
        assert!(!met_replaced_files(&ApiError::internal("disk full")));
        assert!(!met_replaced_files(&ApiError::new(404, "record.not_found", "the handle is closed")));
    }
}

impl From<store::Error> for ApiError {
    fn from(e: store::Error) -> ApiError {
        ApiError::internal(e)
    }
}

impl From<txn::TxnError> for ApiError {
    fn from(e: txn::TxnError) -> ApiError {
        use locks::LockError;
        match e {
            txn::TxnError::Lock(LockError::Locked { .. }) => ApiError::new(423, "lock.held", "Another session holds a lock on the record. Try again later, or ask for the lock with a wait."),
            txn::TxnError::Lock(LockError::Timeout) => ApiError::new(423, "lock.timeout", "The wait for the lock ran out. Try again later."),
            txn::TxnError::Lock(LockError::Deadlock) => ApiError::new(409, "lock.deadlock", "Waiting for the lock would deadlock. Release a lock you hold and try again."),
            txn::TxnError::Lock(LockError::SessionEnded) => ApiError::new(401, "auth.required", "The session ended. Sign in again."),
            txn::TxnError::Lock(LockError::Busy) => ApiError::new(409, "lock.busy", "The session already waits for a lock. Wait for it to be granted first."),
            // A rule of the catalog (a checked field) refused the commit: nothing was written.
            txn::TxnError::Trigger(m) => ApiError::new(409, "integrity.violation", m),
            // storage refused plain text at an encrypted position (DF-8 B1), or a record changed under the transaction (B2)
            e @ txn::TxnError::Encrypted { .. } => ApiError::new(422, "record.encrypted", e.to_string()),
            e @ txn::TxnError::Conflict { .. } => ApiError::new(409, "record.conflict", e.to_string()),
            // DF-74 (R3): a checked ref to records of a file the writer may not read - whether or not the id exists
            txn::TxnError::Refused { reason, file, field, .. } => {
                let params = jx::obj(vec![("file", jx::s(&file)), ("field", jx::s(&field))]);
                ApiError::denied(reason, format!("{} refers to records you may not read; an administrator may give you that right.", field)).with("params", params)
            }
            other => ApiError::internal(other),
        }
    }
}

impl From<locks::LockError> for ApiError {
    fn from(e: locks::LockError) -> ApiError {
        txn::TxnError::Lock(e).into()
    }
}

impl From<String> for ApiError {
    fn from(e: String) -> ApiError {
        ApiError::internal(e)
    }
}
