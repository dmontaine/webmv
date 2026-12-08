// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The MCP write tools (agents design section 3, E6b): `put_record`, `delete_record`,
//! `deploy_candidate`, `call_subroutine`, and `get_approval` to poll what became of them.
//!
//! None of them acts. Each reads what it needs through the router AS THE AGENT'S PERSON (so the
//! person's grants, masking and the agent's limits apply to what the description shows), builds a
//! description of exactly what would happen from the actual parameters and the state it just read,
//! and makes a pending approval (`approvals`). The tool definitions are static text like the
//! read tools': nothing of any database is in a name, description or schema.
//!
//! A tool is listed, and callable, only when the token carries its scope: `create` or `update` for
//! `put_record`, `delete` for `delete_record`, `deploy` for `deploy_candidate`, `run` for
//! `call_subroutine`; `get_approval` for a token with any of them. Without the scope a call is
//! answered as for a tool that does not exist.  The requests an approval makes are made against the
//! `/api/v1/dbs/{db}/...` routes, with the record in its one shape (fields by name) and the ETag
//! in an `If-Match` / `If-None-Match` header.

use crate::approvals::{self, Approval};
use crate::mcp_tools::{dbp, ok_json, outcome_of, percent, refused, Args, Caller, Outcome, Tool};
use auth::jx::{self, Get};
use auth::{Token, User};
use text::json::{self, Json};

/// A route's problem as the tool result, with its own members (reason, gate, field ...) kept.
fn pass_on(e: &crate::err::ApiError) -> Outcome {
    let status = crate::registry::find(&e.code).map_or(e.status, |p| p.status);
    Outcome { is_error: true, text: crate::mcp_tools::problem_json(status, &e.code, &e.detail, "", e.extra.clone()).to_text(), structured: None }
}

/// Who is asking: the token, its person, the address and the client's own words (unverified).
pub(crate) struct Agent<'a> {
    pub token: &'a Token,
    pub user: &'a User,
    pub addr: String,
    pub info: String,
}

pub(crate) const WRITE_TOOLS: &[Tool] = &[
    Tool {
        name: "put_record",
        title: "Ask to create or change a record",
        description: "Asks to create a record, or to change fields of an existing one. NOTHING IS CHANGED by this call: it makes a pending approval that the person decides in the studio, where they read every field that would change, old value to new. Send the fields by their names, as get_record returns them: a text for a single value, a list of texts for a list field, a list of objects for a group. On an existing record only the fields you send change and every other field stays as it is; a new record has the fields you send and the rest empty. An encrypted field is never changed by an agent (leave it out, or send it back as ***). Returns an approval_id: poll it with get_approval.",
        schema: r#"{"type":"object","properties":{"db":{"type":"string","description":"The database name."},"file":{"type":"string","description":"The file name."},"id":{"type":"string","description":"The record id."},"fields":{"type":"object","description":"The whole record by field name, as get_record returns it: a text, a list of texts for a list field, or a list of row objects for a group.","additionalProperties":{"anyOf":[{"type":"string"},{"type":"array","items":{"anyOf":[{"type":"string"},{"type":"object","additionalProperties":{"type":"string"}}]}}]}}},"required":["db","file","id","fields"],"additionalProperties":false}"#,
    },
    Tool {
        name: "delete_record",
        title: "Ask to delete a record",
        description: "Asks to delete one record. NOTHING IS DELETED by this call: it makes a pending approval that the person decides in the studio, where they see which record goes and what it holds. Returns an approval_id: poll it with get_approval.",
        schema: r#"{"type":"object","properties":{"db":{"type":"string","description":"The database name."},"file":{"type":"string","description":"The file name."},"id":{"type":"string","description":"The record id."}},"required":["db","file","id"],"additionalProperties":false}"#,
    },
    Tool {
        name: "deploy_candidate",
        title: "Ask to deploy a candidate version",
        description: "Asks to store the given programs and project files as a new CANDIDATE deployment (never made live by an agent). The bundle is checked first; nothing is stored by this call: it makes a pending approval that the person decides in the studio, where they see the version it would be and what changes per file. Returns an approval_id: poll it with get_approval.",
        schema: r#"{"type":"object","properties":{"db":{"type":"string","description":"The database name."},"programs":{"type":"object","description":"Program sources: an object of program name to source text.","additionalProperties":{"type":"string"}},"files":{"type":"object","description":"Project files: an object of path (for example forms/orders.form.json) to text.","additionalProperties":{"type":"string"}}},"required":["db"],"additionalProperties":false}"#,
    },
    Tool {
        name: "call_subroutine",
        title: "Ask to call an API subroutine",
        description: "Asks to call one API subroutine of the live version, with arguments. Only a subroutine that runs with its caller's rights can be asked for; one with definer rights is refused. NOTHING RUNS by this call: it makes a pending approval that the person decides in the studio, where they see the subroutine and the arguments. Returns an approval_id: poll it with get_approval.",
        schema: r#"{"type":"object","properties":{"db":{"type":"string","description":"The database name."},"name":{"type":"string","description":"The subroutine's name, from list_programs."},"args":{"type":"object","description":"Values for the subroutine's in and inout parameters, by parameter name."}},"required":["db","name"],"additionalProperties":false}"#,
    },
    Tool {
        name: "get_approval",
        title: "Get the state of an approval",
        description: "Reads the state of an approval this credential asked for: pending, approved, done, failed, rejected or expired, the description the person saw and, once it was made, its result.",
        schema: r#"{"type":"object","properties":{"id":{"type":"string","description":"The approval_id a write tool returned."}},"required":["id"],"additionalProperties":false}"#,
    },
];

/// The write tools a token's scopes open, in the order of `WRITE_TOOLS`.
pub(crate) fn listed(t: &Token) -> Vec<&'static Tool> {
    WRITE_TOOLS.iter().filter(|x| allowed(t, x.name)).collect()
}

/// True when the token may ask for this tool: one of its scopes, or (`get_approval`) any scope that makes an act.
pub(crate) fn allowed(t: &Token, name: &str) -> bool {
    match name {
        "get_approval" => ["create", "update", "delete", "run", "deploy"].iter().any(|s| t.has_scope(s)),
        other => approvals::scopes_of_tool(other).iter().any(|s| t.has_scope(s)),
    }
}

/// The names of the act tools (every one is in `mcp::FIXED_TOOLS`).
pub fn write_tool_names() -> Vec<&'static str> {
    WRITE_TOOLS.iter().map(|t| t.name).collect()
}

pub(crate) fn is_write_tool(name: &str) -> bool {
    WRITE_TOOLS.iter().any(|t| t.name == name)
}

/// The `annotations` of a write tool (the read tools' are all read-only and idempotent).
pub(crate) fn annotations(name: &str) -> (bool, bool, bool) {
    // (readOnlyHint, destructiveHint, idempotentHint)
    match name {
        "get_approval" => (true, false, true),
        "deploy_candidate" => (false, false, false),
        _ => (false, true, false),
    }
}

const MSG_PENDING: &str = "This act has NOT happened. It waits for the person to approve it in the studio, where they read the description above. Poll get_approval with the approval_id. The approval expires if nobody decides in time. Do not repeat the request while it waits.";

/// Text of a catalog or record made safe to show in a description: no control characters, cut short.
fn safe(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// A value as the person is shown it: whole up to a limit, then cut with its length and digest so
/// a cut can never hide a change.
fn clip(s: &str) -> String {
    const MAX: usize = 400;
    let n = s.chars().count();
    if n <= MAX {
        return s.to_string();
    }
    let head: String = s.chars().take(MAX).collect();
    format!("{}... ({} characters in all, digest {})", head, n, &crypto::to_hex(&crypto::hash(s.as_bytes()))[..12])
}

fn q(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, &safe(s, 200));
    o
}

fn pending(a: &Approval) -> Outcome {
    ok_json(jx::obj(vec![
        ("status", jx::s("pending_approval")),
        ("approval_id", jx::s(&a.id)),
        ("tool", jx::s(&a.tool)),
        ("expires_at", jx::s(&http::timefmt::iso8601(a.expires))),
        ("description", jx::s(&a.description)),
        ("description_code", jx::s(&a.description_code)),
        ("description_params", a.description_params.clone()),
        ("message", jx::s(MSG_PENDING)),
    ]))
}

fn make(c: &Caller, ag: &Agent, db: &str, tool: &str, method: &str, path: String, headers: Vec<(String, String)>, body: String, description: String, coded: (&str, Json), guard: Json) -> Result<Outcome, String> {
    let n = approvals::New {
        user: ag.user.name.clone(),
        token: ag.token.id.clone(),
        db: db.to_string(),
        tool: tool.to_string(),
        client: ag.info.clone(),
        method: method.to_string(),
        path,
        headers,
        body,
        description,
        description_code: coded.0.to_string(),
        description_params: coded.1,
        guard,
        addr: ag.addr.clone(),
    };
    Ok(match approvals::create(c.api, n) {
        Ok(a) => pending(&a),
        Err(e) => pass_on(&e),
    })
}

/// One text as the person reads it: in double quotes, control characters left out.
fn text_of(s: &str) -> String {
    let mut o = String::new();
    json::write_string(&mut o, &safe(s, usize::MAX));
    o
}

/// The fields of a record as `get_record` answers them: an object by field name.
type Fields = Vec<(String, Json)>;

/// A value that holds nothing: the empty text, the empty list, or a value that did not fit its type.
fn is_empty(j: &Json) -> bool {
    matches!(j, Json::Null) || matches!(j, Json::Str(s) if s.is_empty()) || matches!(j, Json::Arr(a) if a.is_empty())
}

/// One value as plain words: a single value as its quoted text, `(empty)` for nothing, a list as `3 values: "a", "b", "c"`
/// and a group as `2 rows: (A = "x", B = "y"), ...`.  Masked text (`***`) is shown as it is.
fn plain_field(j: Option<&Json>) -> String {
    let Some(j) = j.filter(|j| !is_empty(j)) else { return "(empty)".to_string() };
    match j {
        Json::Str(t) => text_of(t),
        Json::Arr(vs) => {
            let one = |v: &Json| match v {
                Json::Str(t) => text_of(t),
                Json::Obj(m) => format!("({})", m.iter().map(|(k, x)| format!("{} = {}", safe(k, 64), if let Json::Str(t) = x { text_of(t) } else { text_of(&x.to_text()) })).collect::<Vec<_>>().join(", ")),
                other => text_of(&other.to_text()),
            };
            let grouped = vs.iter().any(|v| matches!(v, Json::Obj(_)));
            // Never cut here: `clip` cuts the whole text and records its length and digest, so a cut cannot hide a change.
            format!("{} {}: {}", vs.len(), if grouped { "rows" } else { "values" }, vs.iter().map(one).collect::<Vec<_>>().join(", "))
        }
        other => text_of(&other.to_text()),
    }
}

/// A file as the person may use it: the rights they hold on it and its encrypted fields, by name.
struct FileView {
    rights: Vec<String>,
    encrypted: Vec<String>,
}

/// The file as the person sees it in `GET /dbs/{db}/files`; the refusal to give when the file is not there.
fn file_view(c: &Caller, db: &str, file: &str) -> Result<FileView, Outcome> {
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![("page_size", "1000".to_string())];
        if let Some(n) = &cursor {
            query.push(("cursor", n.clone()));
        }
        let (st, text) = c.go("GET", &dbp(db, "/files"), &query, None);
        if st != 200 {
            return Err(outcome_of(st, text));
        }
        let Some(list) = json::parse(&text).ok() else { return Err(refused("server.internal", "The files answer could not be read.")) };
        if let Some(f) = list.arr("items").and_then(|fs| fs.iter().find(|f| f.str("name") == Some(file))) {
            let strs = |k: &str| -> Vec<String> { f.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
            return Ok(FileView { rights: strs("rights"), encrypted: strs("encrypted") });
        }
        match list.str("next") {
            Some(n) => cursor = Some(n.to_string()),
            None => return Err(refused("file.not_found", "There is no such file for this person.")),
        }
    }
}

/// Ok when the person holds the right on the file; the refusal to give otherwise (an approval would be pointless).
fn need_right(fv: &FileView, right: &str) -> Result<(), Outcome> {
    if fv.rights.iter().any(|r| r == right) {
        Ok(())
    } else {
        Err(refused("permission.denied", &format!("The person may not {} in this file, so an approval would be pointless.", right)))
    }
}

/// The record as the person (and so the agent) sees it: (fields by name, ETag); None when there is none.
fn current(c: &Caller, path: &str) -> Result<Option<(Fields, String)>, Outcome> {
    let (st, headers, text) = c.go_h("GET", path, &[], None);
    match st {
        200 => {
            let j = json::parse(&text).map_err(|_| refused("server.internal", "The record answer could not be read."))?;
            let etag = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.clone()).or_else(|| j.str("etag").map(str::to_string)).unwrap_or_default();
            let fields = match j.get("fields") {
                Some(Json::Obj(m)) => m.clone(),
                _ => Vec::new(),
            };
            Ok(Some((fields, etag)))
        }
        404 if json::parse(&text).ok().and_then(|j| j.str("code").map(str::to_string)).as_deref() == Some("record.not_found") => Ok(None),
        _ => Err(outcome_of(st, text)),
    }
}

/// A value as compared: nothing is the empty text, whatever its form.
fn norm(j: Option<&Json>) -> String {
    j.filter(|x| !is_empty(x)).map_or_else(String::new, |x| x.to_text())
}

fn put_record(c: &Caller, ag: &Agent, a: &Args) -> Result<Outcome, String> {
    a.only(&["db", "file", "id", "fields"])?;
    let (db, file, id) = (a.db()?, a.text("file", 64)?, a.text("id", 512)?);
    let given: Fields = match a.j.get("fields") {
        Some(Json::Obj(m)) if m.iter().all(|(_, v)| matches!(v, Json::Str(_) | Json::Arr(_))) => m.clone(),
        Some(Json::Arr(_)) => return Err("The argument fields is a list. Send it as an object of field names, such as {\"STATUS\": \"closed\"}; positional lists are not accepted.".to_string()),
        _ => return Err(Args::bad("fields")),
    };
    let fv = match file_view(c, &db, &file) {
        Ok(f) => f,
        Err(o) => return Ok(o),
    };
    let path = dbp(&db, &format!("/files/{}/records/{}", percent(&file), percent(&id)));
    let now = match current(c, &path) {
        Ok(n) => n,
        Err(o) => return Ok(o),
    };
    if let Err(o) = need_right(&fv, if now.is_some() { "update" } else { "create" }) {
        return Ok(o);
    }
    let before: Fields = now.as_ref().map(|n| n.0.clone()).unwrap_or_default();
    // A record that exists shows every described field: a name it does not show is not in the catalog.
    if now.is_some() {
        if let Some((k, _)) = given.iter().find(|(k, _)| !before.iter().any(|(b, _)| b == k)) {
            return Ok(refused("field.unknown", &format!("There is no field {} in this file. Send only the fields the record shows.", safe(k, 64))));
        }
    }
    // An encrypted field is kept as it is: a different value is never sent by an agent (the mask `***` or nothing is).
    // An existing record is changed PARTIALLY (a PATCH): only the fields the agent sent are in the request, and the others stay.
    let mut body_fields = given.clone();
    for name in &fv.encrypted {
        let b = before.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        let g = given.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        let kept = match (b, g) {
            (_, None) => true,
            (Some(b), Some(g)) => b == g || (is_empty(b) && is_empty(g)),
            (None, Some(g)) => is_empty(g),
        };
        if !kept {
            return Ok(refused("mcp.encrypted_field", "An agent never writes an encrypted field. Send it back as *** (unchanged), or leave it out."));
        }
        if now.is_some() {
            // unchanged: it is not part of a partial update at all
            body_fields.retain(|(k, _)| k != name);
        }
    }
    let names: Vec<String> = given.iter().map(|(k, _)| k.clone()).collect();
    let mut lines = Vec::new();
    let mut changes: Vec<Json> = Vec::new();
    let (mut same, mut shown) = (0usize, 0usize);
    for name in &names {
        let b = before.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        let n = given.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        if norm(b) == norm(n) {
            same += 1;
            continue;
        }
        if shown < 200 {
            let field = safe(name, 64);
            let (b, n) = (if now.is_some() { Some(clip(&plain_field(b))) } else { None }, clip(&plain_field(n)));
            lines.push(format!("  {}: {} -> {}", field, b.as_deref().unwrap_or("(nothing)"), n));
            changes.push(jx::obj(vec![("field", jx::s(&field)), ("before", b.as_deref().map_or(Json::Null, jx::s)), ("after", jx::s(&n))]));
        }
        shown += 1;
    }
    if shown == 0 {
        return Ok(refused("mcp.no_change", "The record already holds exactly these fields. There is nothing to ask the person."));
    }
    let mut d = format!("{} record {} of file {} in database {}.\n", if now.is_some() { "Change" } else { "Create" }, q(&id), q(&file), q(&db));
    d.push_str(&match &now {
        Some(_) => "The record is read as it is now. If it changes before you approve, nothing is written.\n".to_string(),
        None => "The record does not exist yet. It is created only if it still does not exist when you approve.\n".to_string(),
    });
    d.push_str("What changes, before -> after, as you may see it (encrypted values stay masked as ***):\n");
    d.push_str(&lines.join("\n"));
    if shown > lines.len() {
        d.push_str(&format!("\n  ... and {} more changed fields", shown - lines.len()));
    }
    let unsent = before.iter().filter(|(k, _)| !given.iter().any(|(g, _)| g == k)).count();
    d.push_str(&format!("\n{} field(s) you named already hold these values, and {} other field(s) are not sent and stay exactly as they are. Only the fields listed above change.", same, unsent));
    let (hname, hval) = match &now {
        Some((_, etag)) => ("if-match", etag.clone()),
        None => ("if-none-match", "*".to_string()),
    };
    let method = if now.is_some() { "PATCH" } else { "PUT" };
    let guard = jx::obj(vec![("etag", now.as_ref().map_or(Json::Null, |n| jx::s(&n.1)))]);
    let params = jx::obj(vec![
        ("db", jx::s(&safe(&db, 200))),
        ("file", jx::s(&safe(&file, 200))),
        ("id", jx::s(&safe(&id, 200))),
        ("exists", jx::b(now.is_some())),
        ("changes", Json::Arr(changes)),
        ("more", jx::n((shown - lines.len()) as u64)),
        ("same", jx::n(same as u64)),
    ]);
    make(c, ag, &db, "put_record", method, path, vec![(hname.to_string(), hval)], jx::obj(vec![("fields", Json::Obj(body_fields))]).to_text(), d, ("approval.put_record", params), guard)
}

fn delete_record(c: &Caller, ag: &Agent, a: &Args) -> Result<Outcome, String> {
    a.only(&["db", "file", "id"])?;
    let (db, file, id) = (a.db()?, a.text("file", 64)?, a.text("id", 512)?);
    let fv = match file_view(c, &db, &file) {
        Ok(f) => f,
        Err(o) => return Ok(o),
    };
    if let Err(o) = need_right(&fv, "delete") {
        return Ok(o);
    }
    let path = dbp(&db, &format!("/files/{}/records/{}", percent(&file), percent(&id)));
    let (fields, etag) = match current(c, &path) {
        Ok(Some(n)) => n,
        Ok(None) => return Ok(refused("record.not_found", "There is no such record.")),
        Err(o) => return Ok(o),
    };
    let mut d = format!("Delete record {} of file {} in database {}.\n", q(&id), q(&file), q(&db));
    d.push_str("The record is read as it is now. If it changes before you approve, nothing is deleted.\nWhat the record holds now, as you may see it (encrypted values stay masked as ***):\n");
    let mut shown = 0usize;
    let mut held: Vec<Json> = Vec::new();
    for (name, f) in fields.iter() {
        if is_empty(f) {
            continue;
        }
        if shown < 100 {
            let (field, value) = (safe(name, 64), clip(&plain_field(Some(f))));
            d.push_str(&format!("  {}: {}\n", field, value));
            held.push(jx::obj(vec![("field", jx::s(&field)), ("value", jx::s(&value))]));
        }
        shown += 1;
    }
    if shown == 0 {
        d.push_str("  (every field is empty)\n");
    } else if shown > 100 {
        d.push_str(&format!("  ... and {} more fields\n", shown - 100));
    }
    d.push_str("A deleted record is gone; it is not kept anywhere you can restore it from.");
    let guard = jx::obj(vec![("etag", jx::s(&etag))]);
    let params = jx::obj(vec![
        ("db", jx::s(&safe(&db, 200))),
        ("file", jx::s(&safe(&file, 200))),
        ("id", jx::s(&safe(&id, 200))),
        ("fields", Json::Arr(held)),
        ("more", jx::n(shown.saturating_sub(100) as u64)),
    ]);
    make(c, ag, &db, "delete_record", "DELETE", path, vec![("if-match".into(), etag)], String::new(), d, ("approval.delete_record", params), guard)
}

fn deploy_candidate(c: &Caller, ag: &Agent, a: &Args) -> Result<Outcome, String> {
    a.only(&["db", "programs", "files"])?;
    let db = a.db()?;
    let mut items: Vec<(String, Json)> = Vec::new();
    for key in ["programs", "files"] {
        let k: &'static str = if key == "programs" { "programs" } else { "files" };
        if let Some(o) = a.opt_obj(k)? {
            items.push((key.to_string(), o.clone()));
        }
    }
    if items.is_empty() {
        return Err("Give programs, files or both.".into());
    }
    let body = Json::Obj(items.clone()).to_text();
    // The bundle is checked as a deploy would: a bundle that does not check is never put to the person.
    let mut check_body = vec![("kind".to_string(), jx::s("project"))];
    check_body.extend(items.iter().cloned());
    let (st, text) = c.go("POST", &dbp(&db, "/check"), &[], Some(Json::Obj(check_body).to_text()));
    if st != 200 {
        return Ok(outcome_of(st, text));
    }
    let chk = json::parse(&text).map_err(|_| "The check answer could not be read.".to_string())?;
    if chk.boolean("ok") != Some(true) {
        let o = jx::obj(vec![
            ("code", jx::s("deploy.project_errors")),
            ("detail", jx::s("The bundle does not check. Fix the diagnostics first; nothing was asked of the person.")),
            ("diagnostics", chk.get("diagnostics").cloned().unwrap_or(Json::Null)),
        ]);
        return Ok(Outcome { is_error: true, text: o.to_text(), structured: None });
    }
    let (st, text) = c.go("GET", &dbp(&db, "/deployments"), &[], None);
    if st != 200 {
        return Ok(outcome_of(st, text));
    }
    let dep = json::parse(&text).map_err(|_| "The deployments answer could not be read.".to_string())?;
    let live = dep.get("live").cloned().unwrap_or(Json::Null);
    // The newest version kept: `latest`, else the largest version of the listed items.
    let newest = dep.num("latest").or_else(|| dep.arr("items").and_then(|v| v.iter().filter_map(|x| x.num("version")).max())).unwrap_or(0);
    let version = newest + 1;
    // What the live version holds, to say per file what the candidate changes.
    let mut old: Vec<(String, String)> = Vec::new();
    if let Json::Num(l) = &live {
        let (st, text) = c.go("GET", &dbp(&db, &format!("/deployments/{}", percent(l))), &[("source", "true".to_string())], None);
        if st != 200 {
            return Ok(outcome_of(st, text));
        }
        let j = json::parse(&text).map_err(|_| "The deployment answer could not be read.".to_string())?;
        for p in j.arr("programs").into_iter().flatten() {
            if let (Some(n), Some(s)) = (p.str("name"), p.str("source")) {
                old.push((format!("program {}", n.to_ascii_lowercase()), s.to_string()));
            }
        }
        for f in j.arr("files").into_iter().flatten() {
            if let (Some(n), Some(t)) = (f.str("path"), f.str("text")) {
                old.push((format!("file {}", n), t.to_string()));
            }
        }
    }
    let mut new: Vec<(String, String)> = Vec::new();
    for (key, v) in &items {
        let kind = if key == "programs" { "program" } else { "file" };
        if let Json::Obj(m) = v {
            for (name, t) in m {
                if let Json::Str(t) = t {
                    let n = if kind == "program" { name.to_ascii_lowercase() } else { name.clone() };
                    new.push((format!("{} {}", kind, n), t.clone()));
                }
            }
        }
    }
    let mut lines = Vec::new();
    // The same lines as data: kind ("program" / "file"), name, status, bytes and old_bytes.
    let split = |k: &str| -> (String, String) {
        let (kind, name) = k.split_once(' ').unwrap_or(("file", k));
        (kind.to_string(), safe(name, 200))
    };
    let mut coded: Vec<Json> = Vec::new();
    for (k, t) in &new {
        let (what, status, old_bytes) = match old.iter().find(|(o, _)| o == k) {
            None => (format!("ADDED ({} bytes)", t.len()), "added", None),
            Some((_, ot)) if ot == t => ("unchanged".to_string(), "unchanged", None),
            Some((_, ot)) => (format!("CHANGED ({} -> {} bytes)", ot.len(), t.len()), "changed", Some(ot.len())),
        };
        lines.push(format!("  {}: {}", safe(k, 200), what));
        let (kind, name) = split(k);
        coded.push(jx::obj(vec![("kind", jx::s(&kind)), ("name", jx::s(&name)), ("status", jx::s(status)), ("bytes", jx::n(t.len() as u64)), ("old_bytes", old_bytes.map_or(Json::Null, |n| jx::n(n as u64)))]));
    }
    let gone: Vec<String> = old.iter().filter(|(k, _)| !new.iter().any(|(n, _)| n == k)).map(|(k, _)| format!("  {}: NOT in this candidate (it is in the live version)", safe(k, 200))).collect();
    for (k, _) in old.iter().filter(|(k, _)| !new.iter().any(|(n, _)| n == k)) {
        let (kind, name) = split(k);
        coded.push(jx::obj(vec![("kind", jx::s(&kind)), ("name", jx::s(&name)), ("status", jx::s("gone")), ("bytes", Json::Null), ("old_bytes", Json::Null)]));
    }
    let more = lines.len() + gone.len();
    lines.extend(gone);
    lines.truncate(300);
    coded.truncate(300);
    let mut d = format!("deploy_candidate: store a CANDIDATE deployment in database {}.\n", q(&db));
    d.push_str(&format!("It would be version {}; the live version is {}. A candidate changes nothing for anyone: promoting it (an admin, or a developer where that is allowed) is a separate act that an agent can never make.\n", version, if let Json::Num(l) = &live { l.clone() } else { "none yet".to_string() }));
    d.push_str(&format!("The check passed ({} warning(s)). Per file, against the live version:\n", chk.num("warnings").unwrap_or(0)));
    d.push_str(&lines.join("\n"));
    if more > lines.len() {
        d.push_str(&format!("\n  ... and {} more files", more - lines.len()));
    }
    d.push_str("\nThis approval is only good while the live version stays the one named above.");
    let params = jx::obj(vec![
        ("db", jx::s(&safe(&db, 200))),
        ("version", jx::n(version)),
        ("has_live", jx::b(matches!(live, Json::Num(_)))),
        ("live", live.clone()),
        ("warnings", jx::n(chk.num("warnings").unwrap_or(0))),
        ("files", Json::Arr(coded)),
        ("more", jx::n(more.saturating_sub(lines.len()) as u64)),
    ]);
    make(c, ag, &db, "deploy_candidate", "POST", dbp(&db, "/deployments"), Vec::new(), body, d, ("approval.deploy_candidate", params), jx::obj(vec![("live", live)]))
}

fn call_subroutine(c: &Caller, ag: &Agent, a: &Args) -> Result<Outcome, String> {
    a.only(&["db", "name", "args"])?;
    let (db, name) = (a.db()?, a.text("name", 64)?);
    let given: Vec<(String, Json)> = match a.opt_obj("args")? {
        Some(Json::Obj(m)) => m.clone(),
        _ => Vec::new(),
    };
    let (st, text) = c.go("GET", &dbp(&db, "/programs"), &[("page_size", "1000".to_string())], None);
    if st != 200 {
        return Ok(outcome_of(st, text));
    }
    let j = json::parse(&text).map_err(|_| "The programs answer could not be read.".to_string())?;
    let Some(info) = j.arr("items").into_iter().flatten().find(|p| p.str("name").is_some_and(|n| n.eq_ignore_ascii_case(&name)) && p.boolean("api") == Some(true)) else {
        return Ok(refused("call.not_found", "There is no API subroutine of that name in the live deployment."));
    };
    let definer = !matches!(info.get("runs_as"), None | Some(Json::Null));
    if let Err(d) = auth::authz::decide(&auth::authz::Subject::at_door(auth::authz::Door::Mcp), auth::authz::Privilege::AgentDefiner, &auth::authz::Object::db(&db).runs_as(definer), &auth::authz::NoFacts) {
        return Ok(refused(d.code, &d.detail));
    }
    let params: Vec<(String, String)> = info.arr("params").into_iter().flatten().filter_map(|p| Some((p.str("name")?.to_string(), p.str("direction").unwrap_or("in").to_string()))).collect();
    for (k, _) in &given {
        match params.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)) {
            None => return Ok(refused("call.unknown_argument", "An argument is not a parameter of that subroutine. Send only the parameters it declares.")),
            Some((_, d)) if d == "out" => return Ok(refused("call.invalid_argument", "An OUT parameter is returned, not sent. Leave it out.")),
            _ => {}
        }
    }
    for (n, d) in &params {
        if d == "in" && !given.iter().any(|(k, _)| k.eq_ignore_ascii_case(n)) {
            return Ok(refused("call.missing_argument", "A required in parameter has no argument. Send one."));
        }
    }
    let shown = safe(info.str("name").unwrap_or(&name), 64);
    let mut d = format!("call_subroutine: CALL the API subroutine {} in database {}.\n", q(&shown), q(&db));
    d.push_str("RUNS AS: you, the person who approves it, with your own grants. This subroutine has no definer rights (an agent can never ask for one that has). It cannot reach the operating system on an agent's behalf, and files with encrypted fields are closed to programs.\n");
    d.push_str("Arguments:\n");
    if given.is_empty() {
        d.push_str("  (none)\n");
    }
    let mut args_coded: Vec<Json> = Vec::new();
    for (k, v) in &given {
        d.push_str(&format!("  {} = {}\n", safe(k, 64), clip(&v.to_text())));
        args_coded.push(jx::obj(vec![("name", jx::s(&safe(k, 64))), ("value", jx::s(&clip(&v.to_text())))]));
    }
    let outs: Vec<String> = params.iter().filter(|(_, d)| d != "in").map(|(n, _)| safe(n, 64)).collect();
    if !outs.is_empty() {
        d.push_str(&format!("It returns: {}.\n", outs.join(", ")));
    }
    d.push_str("What it does besides is whatever its program does, as you: read or write what you may in this database. It is called once, when you approve.");
    let body = jx::obj(vec![("args", Json::Obj(given))]).to_text();
    let params = jx::obj(vec![
        ("db", jx::s(&safe(&db, 200))),
        ("name", jx::s(&shown)),
        ("args", Json::Arr(args_coded)),
        ("returns", Json::Arr(outs.iter().map(|o| jx::s(o)).collect())),
    ]);
    make(c, ag, &db, "call_subroutine", "POST", dbp(&db, &format!("/call/{}", percent(&name.to_ascii_lowercase()))), Vec::new(), body, d, ("approval.call_subroutine", params), Json::Null)
}

fn get_approval(c: &Caller, ag: &Agent, a: &Args) -> Result<Outcome, String> {
    a.only(&["id"])?;
    let id = a.text("id", 64)?;
    let found = match approvals::fresh(c.api, &id) {
        Ok(f) => f,
        Err(e) => return Ok(pass_on(&e)),
    };
    // An approval is the credential's own: another token of the same person does not read it.
    let Some(ap) = found.filter(|x| x.token == ag.token.id && x.user == ag.user.name) else {
        return Ok(refused("approval.not_found", "There is no such approval for this credential. Use the approval_id a write tool returned."));
    };
    let note = match ap.state.as_str() {
        "pending" => "Waiting for the person to decide in the studio. Nothing has happened.",
        "approved" => "The person approved it and it is being made now. Ask again in a moment.",
        "done" => "The person approved it and it was made: see result.",
        "failed" => "The person approved it but it did not succeed (or the stored request was refused): see result. Nothing more will be tried.",
        "rejected" => "The person rejected it. Nothing was done.",
        _ => "It expired without a decision. Nothing was done; ask again if it is still wanted.",
    };
    let mut v = approvals::view(&ap);
    if let Json::Obj(m) = &mut v {
        m.retain(|(k, _)| !matches!(k.as_str(), "token" | "person"));
        m.push(("message".into(), jx::s(note)));
    }
    Ok(ok_json(v))
}

/// One call of a write tool; Err is the invalid-arguments message.
pub(crate) fn run(c: &Caller, ag: &Agent, name: &str, a: &Args) -> Result<Outcome, String> {
    match name {
        "put_record" => put_record(c, ag, a),
        "delete_record" => delete_record(c, ag, a),
        "deploy_candidate" => deploy_candidate(c, ag, a),
        "call_subroutine" => call_subroutine(c, ag, a),
        "get_approval" => get_approval(c, ag, a),
        _ => Err("There is no such tool.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_told_in_plain_words() {
        assert_eq!(plain_field(None), "(empty)");
        assert_eq!(plain_field(Some(&Json::Str(String::new()))), "(empty)");
        assert_eq!(plain_field(Some(&Json::Str("pen".into()))), "\"pen\"");
        assert_eq!(plain_field(Some(&json::parse(r#"["red","urgent"]"#).unwrap())), "2 values: \"red\", \"urgent\"");
        assert_eq!(plain_field(Some(&json::parse(r#"[{"PRODUCT":"pen","QTY":"2"}]"#).unwrap())), "1 rows: (PRODUCT = \"pen\", QTY = \"2\")");
    }

    #[test]
    fn nothing_is_the_same_whatever_its_form() {
        assert!(is_empty(&Json::Null) && is_empty(&Json::Arr(vec![])) && is_empty(&Json::Str(String::new())));
        assert_eq!(norm(Some(&Json::Arr(vec![]))), norm(None));
        assert_ne!(norm(Some(&Json::Str("x".into()))), norm(None));
    }

    #[test]
    fn a_token_needs_the_scope_of_the_tool() {
        let mut t = Token { id: "t".into(), name: "n".into(), user: "u".into(), db: "d".into(), role: auth::Level::Developer, created: 0, expires: 1, revoked: false, hash: String::new(), key_gen: 1, scopes: vec!["read".into()], oauth: None };
        assert!(!allowed(&t, "put_record") && !allowed(&t, "get_approval"));
        t.scopes.push("update".into());
        assert!(allowed(&t, "put_record") && allowed(&t, "get_approval") && !allowed(&t, "delete_record"));
    }
}
