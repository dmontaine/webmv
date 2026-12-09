// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The problem registry (interface step V1, section 3): THE table of every problem code the API answers - its HTTP
//! status, the English message that says what is wrong and what to do, the parameters the message names, and (for the one
//! 403) the `reason` values.  The OpenAPI's `x-webmv-codes`, the docs' error table, `GET /api/v1/problems` and MCP's error
//! mapping are generated from it, and tests hold them: a code answered anywhere in the tree that is not here, or answered
//! with another status than the one here, fails `tests/registry.rs`.
//!
//! One wording style for every message: a plain sentence - what is wrong, then what to do - with a capital first letter and a
//! full stop.  The place of a problem (file, line, column, field, position, operation) is its own member of the problem
//! document, never part of the sentence.

use auth::jx;
use text::json::Json;

/// One problem code.
#[derive(Debug, Clone, Copy)]
pub struct Problem {
    pub code: &'static str,
    pub status: u16,
    /// The English message; `{name}` is replaced by the parameter of that name.  The console's catalog has the same text under
    /// the key `problem.<code>` (a test holds them equal).
    pub message: &'static str,
    /// The parameters the message names (and the problem's members that carry them).
    pub params: &'static [&'static str],
    /// The values of `reason` (only `permission.denied` has any).
    pub reasons: &'static [&'static str],
}

/// The values of `reason` on the one 403.
pub const REASONS: &[&str] = &["role", "grant", "scope", "admin_mode", "row_scope", "field", "gate", "sensitive", "machine", "privilege", "step_up", "second_person", "ref"];

const fn p(code: &'static str, status: u16, message: &'static str, params: &'static [&'static str]) -> Problem {
    Problem { code, status, message, params, reasons: &[] }
}

/// The table.  Grouped by the part of the API that answers the code; the order is the order the docs show.
pub static PROBLEMS: &[Problem] = &[
    // ---- the request itself
    p("request.invalid", 400, "The request is not acceptable. Read the detail, correct the request and send it again.", &[]),
    p("request.unsupported_media_type", 415, "The body must be application/json. Send it with that Content-Type.", &[]),
    // The server's own refusals before a route is found (the http crate): a request that is not HTTP the server speaks.
    p("http.bad_request", 400, "The request is not well-formed HTTP. Check the request line, the headers and the body, and send it again.", &[]),
    p("http.timeout", 408, "The request did not arrive in time. Send it again.", &[]),
    p("http.body_too_large", 413, "The request body is larger than the server accepts. Send less in one request.", &[]),
    p("http.uri_too_long", 414, "The request path and query are too long. Send a shorter one.", &[]),
    p("http.headers_too_large", 431, "The request headers are larger than the server accepts. Send fewer or shorter headers.", &[]),
    p("http.not_implemented", 501, "The server does not do what the request asks of HTTP. Use a plain request with a Content-Length body.", &[]),
    p("http.version", 505, "The server speaks HTTP/1.1 only. Send the request as HTTP/1.1.", &[]),
    p("route.not_found", 404, "There is no such path. The API is under /api/v1; GET /api/v1/openapi.json lists every route.", &[]),
    p("route.method_not_allowed", 405, "This path does not answer that method. The Allow header lists the methods it does answer.", &[]),
    p("route.retired", 404, "This route does not exist any more. Use {route} under /api/v1 instead.", &["route"]),
    p("rate.limited", 429, "There were too many requests. Wait for the time in Retry-After and try again.", &[]),
    // ---- signing in
    p("auth.required", 401, "Sign in first: POST /api/v1/system/session, or send a bearer token.", &[]),
    p("auth.token_invalid", 401, "The token is not valid, was revoked or has expired. Make a new token.", &[]),
    p("auth.invalid_credentials", 401, "The name or the password is wrong. Check both and try again.", &[]),
    p("auth.locked", 429, "Too many failed sign-ins. Wait for the time in Retry-After and sign in again.", &[]),
    p("auth.password_change_required", 401, "The password must be changed first. Send the new one to POST /api/v1/system/session/password.", &[]),
    p("auth.mfa_required", 401, "The second factor is needed first. Send the code to POST /api/v1/system/session/totp.", &[]),
    p("auth.mfa_enrol_required", 401, "Enrol the second factor first with POST /api/v1/system/session/totp.", &[]),
    p("auth.mfa_enrol_not_started", 409, "Ask for a secret first: POST /api/v1/system/session/totp with no code.", &[]),
    p("auth.mfa_not_pending", 409, "The session owes no second factor.", &[]),
    p("auth.mfa_not_enrolled", 409, "The admin role needs a second factor and none is enrolled. Enrol one first.", &[]),
    p("auth.admin_password_required", 401, "The admin password must be set first: POST /api/v1/system/session/admin-password.", &[]),
    p("auth.admin_password_not_set", 409, "No admin password is set yet. Set one with POST /api/v1/system/session/admin-password.", &[]),
    p("auth.elevation_invalid", 401, "The admin password or the code is wrong, or the code was used already. Try again with a new code.", &[]),
    p("auth.elevation_locked", 429, "Too many failed attempts: admin mode is locked for a while. Wait for the time in Retry-After.", &[]),
    p("auth.csrf", 403, "A state-changing request in a session needs the X-CSRF-Token header of the session. Send the session's token.", &[]),
    p("password.unchanged", 422, "The new password must differ from the current one. Choose another.", &[]),
    p("password.not_acceptable", 422, "The password is not acceptable. Use a longer one, and for the admin password one that differs from the sign-in password.", &[]),
    p("session.not_found", 404, "There is no such session.", &[]),
    p("session.too_many", 429, "{user} already has {count} sessions open. Sign out of one, or wait for one to run out.", &["user", "count"]),
    // ---- permission: the one 403
    Problem {
        code: "permission.denied",
        status: 403,
        message: "You may not do this. The reason member says why: the role, the grant, the token's scope, admin mode, the row scope, an encrypted field, a closed gate or a sensitive database.",
        params: &[],
        reasons: REASONS,
    },
    p("role.retired", 422, "That role does not exist any more. A database is granted developer or user; admin is the person's own role.", &["role"]),
    p("right.retired", 422, "That right does not exist. The rights are read, create, update, delete and run; write is create and update, call is run.", &["right"]),
    p("scope.retired", 422, "That scope does not exist. The scopes are read, create, update, delete, run and deploy; write is create, update and delete, call is run.", &["scope"]),
    // ---- people, tokens, grants, settings
    p("user.invalid", 422, "The user is not acceptable. Read the detail and correct the request.", &[]),
    p("user.not_found", 404, "There is no such user.", &["user"]),
    p("grant.invalid", 422, "The grant is not acceptable. A grant is a role (developer or user), the files with their rights, and the encrypted fields to read in clear.", &[]),
    p("grant.not_found", 404, "The person holds no grant in that database.", &["user", "db"]),
    p("role.unknown", 422, "There is no such role. Define it first, or name one that exists (a role named in a grant is a 422; a role in a role route's path is a 404).", &["role"]),
    p("role.exists", 409, "A role of that name exists already (a role name is unique across the system and every database). Choose another name.", &[]),
    p("role.preset", 409, "A preset (read_only, read_write, developer) is delivered with WebMV: it is never edited or removed, and never held beside a grant (a grant body that names one is a 422).", &["role"]),
    p("role.in_use", 409, "People still hold this role. Take it from them first; nothing is removed for you.", &[]),
    p("role.invalid", 422, "The role is not acceptable: a name of lower-case letters, digits and _ that is no word WebMV keeps, a level of user or developer, rights on files the database has; never decrypt, os or roles.", &[]),
    p("rights.say_unknown", 422, "The sentence was not understood. The problem names the word: say grant or revoke, rights or a role, on, a file or database, in, to or from, and a person.", &["word"]),
    p("rights.say_invalid", 422, "The sentence has a control character or is longer than 512 bytes. Say it in plain words on one line.", &[]),
    p("rights.say_not_held", 422, "There is nothing to revoke: the person does not hold that role, preset or right there.", &["word"]),
    p("rights.grant_narrows", 409, "A grant never takes rights away as a side effect, and this one would; the problem lists what. Say keeping decrypt or keeping os, or revoke what is to go.", &[]),
    p("rights.revoke_too_wide", 409, "Taking that right away would lose more than it names, because the person holds rights on every file. Name every file first (make the grant Custom).", &[]),
    p("rights.would_lose", 409, "This change takes rights away; the problem lists what. Send allow_lost: true to make it anyway.", &[]),
    p("rights.wide", 422, "The rights on every other file are none, read only or every right, and on every other program none or every right.", &[]),
    p("rights.invalid", 422, "The grant is not acceptable: the promote right belongs to a developer's grant.", &[]),
    p("db_admin.not_held", 404, "The person does not administer that database.", &["user", "db"]),
    p("admin.privilege_unknown", 422, "That is not an admin privilege. The problem names it; the privileges are users_admin, grants_admin, admin_grants_admin, settings_admin, keys_admin, audit_read, backup_make, backup_restore, db_create_drop, trust_admin, breakglass and agents_admin.", &["privilege"]),
    p("admin.service_user", 422, "A service user never holds an admin privilege. Choose a person.", &[]),
    p("admin.last_holder", 409, "This would leave nobody who can give and take admin privileges (a person, not locked, with an admin password and a second factor). Give another person admin_grants_admin first; nothing was changed.", &[]),
    p("rights.self", 403,"You hold this role, and this edit gives it more. Someone else widens a role you hold.", &["role"]),
    p("rights.confirm", 422, "This edit gives people more rights. Send confirm_name with the role's name to make it.", &["role"]),
    p("rights.preview_stale", 409, "The preview no longer matches what is stored, or no digest was sent. Preview the sentence again and send the digest it gives.", &[]),
    p("precondition.failed", 412, "The record changed since you read it. Read it again and repeat the change.", &[]),
    p("audience.invalid", 422, "The audience names something that is not a role of the database or a person. Name user or developer, or a person.", &[]),
    p("audience.denied", 422, "The audience was not set: some member could not use the app. The problem lists what each could not use.", &["count"]),
    p("token.not_found", 404, "There is no such token.", &[]),
    p("oauth.client_not_found", 404, "There is no such OAuth client. List the clients to see their names.", &[]),
    p("oauth.client_exists", 409, "A client of that name exists already. Choose another name.", &[]),
    p("oauth.client_invalid", 422, "The client is not acceptable. Read the detail, correct it and send it again.", &[]),
    p("oauth.authorization_not_found", 404, "There is no such authorization. List the authorizations to see their ids.", &[]),
    p("token.not_acceptable", 422, "The token is not acceptable. Read the detail and correct the request.", &[]),
    p("token.too_many", 422, "{user} already holds {count} tokens. Revoke one first.", &["user", "count"]),
    p("settings.invalid", 422, "The settings are not acceptable. Nothing was changed; read the detail and send them again.", &[]),
    p("preferences.invalid", 422, "The language or locale is not a language tag such as en or fr-CA.", &["field"]),
    p("breakglass.invalid", 422, "Break glass is not acceptable. Name an encrypted field of the file and give a reason.", &[]),
    // ---- databases, files, records
    p("db.not_found", 404, "There is no database {db} that you may use.", &["db"]),
    p("file.not_found", 404, "There is no file {file} in this database.", &["file"]),
    p("file.exists", 409, "The file {file} exists already. Choose another name.", &["file"]),
    p("file.invalid", 422, "The file is not acceptable. A name has 1 to 255 bytes, no control characters and no slash; field numbers are 1 to 9999.", &[]),
    p("file.encryption_permanent", 422, "An encrypted field stays encrypted. Leave it in the list.", &["field"]),
    p("file.undescribed", 409, "This file has no described fields. Describe them first, or ask for the raw view with ?view=raw.", &["file"]),
    p("record.not_found", 404, "There is no such record.", &[]),
    p("record.duplicate", 409, "That record exists already. Use another id, or replace it with If-Match.", &["id"]),
    p("record.conflict", 412, "The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record.", &[]),
    p("record.bad_id", 422, "A record id has 1 to 4096 bytes and no control characters. Use another id.", &["id"]),
    p("record.id_mismatch", 422, "The id in the body differs from the id in the path. Send the same id in both, or leave it out of the body.", &[]),
    p("record.id_exhausted", 409, "No free sequential id was found. Create the record with an id of your own.", &[]),
    p("record.too_large", 413, "The record is larger than the limit. Store less in one record.", &[]),
    p("record.not_canonical", 422, "The record is not in the canonical form. Send its fields as an object of field names.", &[]),
    p("precondition.required", 428, "This needs a precondition. Send If-Match with the record's ETag (If-None-Match: * to create only).", &[]),
    p("field.unknown", 422, "There is no such field in this file. The suggestions member names the closest fields.", &["field"]),
    p("field.invalid", 422, "The value does not fit the type of the field. Send a value of that type.", &["field"]),
    p("field.computed", 422, "A computed field is never written. Leave it out.", &["field"]),
    p("field.masked_value", 422, "The field was sent as the mask but holds no value. Send its value, or leave it out.", &["field"]),
    p("integrity.violation", 409, "A rule of the catalog refused the change and nothing was written. Read the detail.", &[]),
    p("transaction.duplicate_record", 422, "The same record is named twice in the transaction. Name each record once.", &["index"]),
    // ---- locks
    p("lock.held", 423, "Another session holds a lock on the record. Try again later, or ask for the lock with a wait.", &[]),
    p("lock.timeout", 423, "The wait for the lock ran out. Try again later.", &[]),
    p("lock.deadlock", 409, "Waiting for the lock would deadlock. Release a lock you hold and try again.", &[]),
    p("lock.busy", 409, "The session already waits for a lock. Wait for it to be granted first.", &[]),
    p("lock.not_found", 404, "There is no such lock.", &[]),
    p("lock.too_many", 429, "A session may hold at most {count} locks. Release one first.", &["count"]),
    // ---- queries
    p("query.syntax", 400, "The query is not a sentence of the query language. The position member says where; the suggestions member says what was meant.", &[]),
    p("query.unknown_word", 400, "The query uses a word that is not a field, relationship or keyword here. The suggestions member names the closest.", &[]),
    p("query.unknown_file", 400, "The query names a file that does not exist. The suggestions member names the closest.", &[]),
    p("query.type", 400, "A value in the query does not fit the type of its field. Write a value of that type.", &[]),
    p("query.number", 400, "A number in the query is not a number. Write it with digits and a point.", &[]),
    p("query.bad_literal", 400, "A value in the query cannot be read. Check how it is written.", &[]),
    p("query.ambiguous_date", 400, "A date in the query could be read two ways. Write it as YYYY-MM-DD.", &[]),
    p("query.bare_field", 400, "A field name stands alone in the condition. Compare it with something.", &[]),
    p("query.computed", 400, "A computed field cannot be used here. Use a stored field.", &[]),
    p("query.encrypted", 400, "An encrypted field cannot be used here. Its values are never compared.", &[]),
    p("query.fan_out", 400, "The query follows a relationship that multiplies the rows. Name how, or filter first.", &[]),
    p("query.fan_out_sort", 400, "The query sorts by a field that multiplies the rows. Sort by a field of the first file.", &[]),
    p("query.list_mismatch", 400, "The saved list belongs to another file than the query reads. Use a list of the same file.", &[]),
    p("query.list_missing", 404, "Run the SELECT ... TO name again; lists last 24 hours.", &[]),
    p("query.list_replaced", 409, "The list was replaced or let go since this answer. Run the SELECT again.", &[]),
    p("query.list_name", 400, "A list name has 1 to 128 bytes, no control character and no space. Send another name.", &[]),
    p("query.select_to", 400, "A list can be made only by a query you run yourself. Run the SELECT without TO.", &[]),
    p("query.mixed_and_or", 400, "AND and OR are mixed without brackets. Bracket the parts to say which binds first.", &[]),
    p("query.not_expressible", 400, "The tree cannot be written as a sentence. Use the tree itself.", &[]),
    p("query.param_missing", 400, "A parameter the query names was not given. Send it in params.", &["param"]),
    p("query.invalid_param", 400, "A parameter does not fit the place it is used. Send a value of the right type.", &["param"]),
    p("query.missing_param", 400, "The query needs a parameter that was not given. Send it in params.", &["param"]),
    p("query.unknown_param", 400, "The query has no such parameter. Send only the parameters it names.", &["param"]),
    p("query.path", 400, "The path through the relationships is not valid. Name fields that lead from file to file.", &[]),
    p("query.pattern_too_long", 400, "A LIKE pattern has more than 1,000 elements. Use a shorter pattern.", &[]),
    p("query.removed_keyword", 400, "That word was removed from the query language. The detail names its replacement.", &[]),
    p("query.too_deep", 400, "The query is nested too deep: more than 128 levels of brackets, NOT and any. The position says where; flatten the condition.", &[]),
    p("query.tree", 400, "The query tree is not valid. Check its shape against the schema.", &[]),
    p("query.when_target", 400, "The condition names a target that cannot be used here. Name a field of the file.", &[]),
    p("query.wildcard_in_equals", 400, "A wildcard stands in a comparison for equality. Use LIKE, or write the value without it.", &[]),
    p("query.natural_not_text", 422, "NATURAL was asked for a field that is not text. Natural order (digit runs by value) is for text; a number field already sorts by value.", &[]),
    p("query.limit", 422,"A limit stopped the query and it never returns a shortened answer. Narrow the query.", &[]),
    p("query.snapshot_expired", 409, "The read snapshot ran out. Run the query again.", &[]),
    p("query.store", 500, "The store failed while the query ran. Try again; if it repeats, tell an administrator.", &[]),
    p("query.audit", 500, "The audit trail could not be written, so the read was refused. Tell an administrator.", &[]),
    p("query.result_not_found", 404, "There is no such held result. It expired, was let go to make room, or is not this session's; run the query again.", &[]),
    p("query.not_found", 404, "There is no such query in this app.", &[]),
    p("list.not_found", 404, "There is no such saved list.", &["list"]),
    p("list.save_failed", 500, "The list could not be saved. Try again.", &["list"]),
    // ---- catalog
    p("catalog.invalid", 422, "The catalog change is not acceptable. Read the detail and correct the change.", &[]),
    p("catalog.not_found", 404, "There is no such file or field. Check the names.", &[]),
    p("catalog.exists", 409, "That name exists already. Choose another.", &[]),
    p("catalog.natural_not_text", 422, "Natural order was asked for a field that is not text. It is for text that holds numbers (digit runs by value); a number field already sorts by value.", &[]),
    p("catalog.currency_field", 422, "A money field's currency field must be a single-valued text field of the same record (or of the same group row), never a ref, a computed field, a same-key member's field or itself. The detail names which reason applies.", &[]),
    p("catalog.same_key_not_unique", 422, "A same-key set joins files by their ids or by a unique field, and the field named is not unique. If one record of the other file can match many of this one it is an ordinary ref; if each is used once, declare the field unique first.", &[]),
    p("catalog.name_clash", 422, "The name a same-key member is given is already a field, a relationship or another member's name in one of the files. Give the member another name with as.", &[]),
    p("catalog.breaks_live", 409, "The change would break the live deployment and nothing was changed. Deploy and promote a version that does not use them first.", &["count"]),
    // ---- programs, deployments, jobs
    p("deploy.compile_errors", 422, "The programs did not compile and nothing was deployed. The problem lists every diagnostic.", &["count"]),
    p("deploy.project_errors", 422, "The project files did not check and nothing was deployed. The problem lists every diagnostic.", &["count"]),
    p("deploy.invalid", 422, "The deployment is not acceptable. Read the detail and correct the bundle.", &[]),
    p("deployment.not_found", 404, "There is no such kept version. A version is a whole number the list shows.", &[]),
    p("deployment.already_live", 409, "That version is live already.", &["version"]),
    p("deployment.stale", 422, "That version no longer fits the catalog. Deploy it again from the current files.", &["version"]),
    p("program.not_found", 404, "There is no such program in that deployment.", &["name"]),
    p("trust.invalid", 422, "The trust is not acceptable. Name the digest of the deployed source and paths outside the data directory.", &[]),
    p("trust.not_found", 404, "That program is not trusted.", &["name"]),
    p("basic.too_large", 413, "The source is too large to check. Check a smaller program.", &["bytes", "limit"]),
    p("call.not_found", 404, "There is no such API subroutine in the live deployment.", &["name"]),
    p("call.invalid_argument", 422, "An argument does not fit its parameter. Send the declared type; OUT parameters are returned, not sent.", &["param"]),
    p("call.missing_argument", 422, "The subroutine needs a parameter that was not given. Send it in args.", &["name", "param"]),
    p("call.unknown_argument", 422, "The subroutine has no such parameter. Send only the parameters it declares.", &["name", "param"]),
    p("call.invalid_output", 500, "The subroutine returned a value that does not fit its declared type.", &["param"]),
    p("job.invalid", 422, "The job is not acceptable. Read the detail and correct it.", &[]),
    p("job.not_found", 404, "There is no such job.", &["job"]),
    p("job.exists", 409, "A job with that id exists already. Choose another id, or change it with PATCH on its own route.", &["job"]),
    p("job.running", 409, "The job is running now. Wait for it to finish.", &[]),
    p("job.cannot_run", 409, "The job could not be started. The detail says why.", &["job"]),
    p("call.cannot_run", 422, "The subroutine could not be started. The detail says why.", &["name"]),
    p("sys.program.broken", 409, "The program is held and does not run: a catalog change broke it. The deployment's catalog_problems say why; correct the program or the catalog and it is released.", &["name", "diagnostic"]),
    p("handler.refused", 422, "The form's handler refused the save and nothing was written. The detail says why.", &[]),
    p("handler.fault", 500, "The form's handler failed and nothing was saved. Quote the request id to an administrator.", &[]),
    // ---- reports and printing
    p("report.not_found", 404, "There is no such report in the live deployment.", &["report"]),
    p("report.unknown_query", 409, "The report reads a saved query that the live deployment does not have. Deploy it first.", &["query"]),
    p("report.form_file", 422, "The report and the form read different files, so the form's row scope cannot apply. Name a form of the report's file.", &[]),
    p("report.no_printer", 404, "There is no such printer for this database. The detail lists its printers.", &["printer"]),
    p("report.printing_off", 409, "Printing is off for this database. An administrator names a printer for it first.", &["db"]),
    p("report.printer_invalid", 422, "A printer is not acceptable. Give each a queue and a name.", &[]),
    p("report.invalid", 422, "The report or its parameters are not acceptable. The problem lists what is wrong.", &[]),
    p("locale.unknown", 422, "WebMV has no table for that locale. The detail names the tag and the nearest tags WebMV has.", &["locale"]),
    p("format.currency", 422, "A BASIC program's `format` named a currency WebMV does not know (not an ISO 4217 code), asked for one on a percent, or used a locale with no currency of its own. The detail names the code and the nearest codes.", &[]),
    p("report.print_failed", 502, "CUPS or the printer refused the job. Try again, or tell an administrator.", &[]),
    // ---- apps, forms, tables
    p("app.not_found", 404, "There is no such app that you may use.", &[]),
    p("app.paused", 503, "The apps of this database are withdrawn for maintenance. Try again later.", &[]),
    p("form.not_found", 404, "There is no such form in this app.", &[]),
    p("form.field_not_on_form", 400, "That field is not a visible, unmasked field of this form. Use a field the form shows.", &["field"]),
    p("form.group_partial", 422, "A group is written whole: every column, with the same number of rows.", &["group"]),
    p("form.out_of_scope", 422, "The record would be outside the form's row scope and nothing was written. Change the value that puts it outside.", &[]),
    p("form.readonly", 422, "That field cannot be changed here. Leave it out.", &["field"]),
    p("form.required", 422, "Some fields are required. The fields member lists them.", &["fields"]),
    p("batch.duplicate_record", 422, "The same record is named twice in the batch. Name each record once.", &["index"]),
    p("batch.failed", 422, "Nothing was written: an item of the batch failed. The item member says which.", &["index"]),
    p("table.break_needs_sort", 422, "Break rows need the same field as the first sort key. Sort by the field you break on.", &[]),
    p("table.cursor_invalid", 400, "The page marker is not valid for this list: it was changed, or it belongs to another person, sort or filter. Open the list again.", &[]),
    p("table.field_encrypted", 422, "An encrypted column cannot be sorted, filtered or listed by its values. Use another column.", &["field"]),
    p("table.held_gone", 404, "This list was kept for you for a while and has expired. Ask for it again.", &[]),
    p("table.layout_invalid", 422, "The layout names a column the form does not show, or a width that is not allowed. Correct it.", &[]),
    p("table.not_sortable", 422, "That column cannot be sorted: only a single-valued field with an order can. Use another column.", &["field"]),
    p("table.offset_unavailable", 422, "This list is too long to count. Go on by the next page or jump to a value.", &[]),
    p("table.op_not_allowed", 422, "That condition does not apply to this kind of column. Use another operator.", &["field"]),
    p("table.too_many_breaks", 422, "There are too many groups. Filter to narrow, or break on another field.", &[]),
    p("table.view_invalid", 422, "The view cannot be saved. Read the detail and correct it.", &[]),
    p("table.view_not_found", 404, "There is no such saved view.", &[]),
    // ---- bulk update
    p("bulk.bad_plan", 422, "The plan token is not valid: it was changed, or it is not from this server. Plan again.", &[]),
    p("bulk.plan_form", 422, "A plan is either where and set, or rows, not both. Send one of them.", &[]),
    p("bulk.where_required", 422, "A where is required: a condition over the file, such as STATUS = 'open'.", &[]),
    p("bulk.too_many", 422, "More records were selected than one bulk update may change. Narrow the selection.", &["count", "limit"]),
    p("bulk.duplicate_row", 422, "A record is named twice in the rows. Name each record once.", &["index"]),
    p("bulk.field_not_settable", 422, "That field cannot be set by a bulk update. Name a stored field of the file.", &["field"]),
    p("bulk.invalid_value", 422, "A value does not fit the type of its field. Send a value of that type.", &["field"]),
    p("bulk.value_not_constant", 422, "The value of a field is a constant: a text, a number or true or false, never an expression.", &["field"]),
    p("bulk.no_catalog", 422, "The file has no field definitions. Define its fields first.", &["file"]),
    p("bulk.not_found", 404, "There is no such bulk update.", &[]),
    p("bulk.plan_expired", 410, "The plan expired. Plan again.", &[]),
    p("bulk.plan_gone", 409, "The rows of this plan are no longer kept. Plan again.", &[]),
    p("bulk.plan_used", 409, "This plan was run already. Plan again.", &[]),
    p("bulk.selection_changed", 409, "The records selected are not the ones that were planned: one was added, removed or changed. Plan again.", &[]),
    p("bulk.already_undone", 409, "This update was undone already.", &[]),
    p("bulk.undo_expired", 410, "The undo record has expired. It is kept for the number of days the bulk_undo_days setting says.", &[]),
    // ---- agents' approvals
    p("approval.not_found", 404, "There is no such approval for you.", &[]),
    p("approval.not_pending", 409, "Only a pending approval is decided, and this one is not pending.", &["state"]),
    p("approval.expired", 410, "This approval expired. The agent asks again.", &[]),
    p("approval.tampered", 422, "The stored request does not match its signature: it was changed after it was made, and nothing was run.", &[]),
    p("approval.token_gone", 409, "The agent's token was revoked, has expired or lost the scope. Nothing was run.", &[]),
    p("approval.ai_off", 409, "Agents are switched off for this person or this database. Nothing was run, and the approval waits until it expires.", &[]),
    p("approval.api_off", 409, "API tokens are switched off for this person or this database. Nothing was run.", &[]),
    p("approval.stale", 409, "The live version changed after this deploy was described. Nothing was run; the agent asks again.", &[]),
    p("approval.too_many", 429, "Too many approvals wait for the person already. They decide some first.", &["count"]),
    // ---- administration
    p("audit.broken", 409, "The audit chain does not verify. The problem names the first broken entry.", &[]),
    p("schema.not_found", 404, "There is no such schema. The detail lists the schemas.", &["schema"]),
    p("ai.provider_error", 502, "The AI provider answered with an error. Try again, or tell an administrator.", &["provider"]),
    p("ai.provider_busy", 502, "The AI provider is limiting requests. Try again later.", &["provider"]),
    p("ai.provider_refused_key", 502, "The AI provider did not accept its key. An administrator checks the key.", &["provider"]),
    p("ai.provider_unreachable", 502, "The server could not reach the AI provider. Try again, or tell an administrator.", &["provider"]),
    p("ai.not_available", 409, "The AI helper is not available here. The status route says why.", &[]),
    p("ai.limit", 429, "The AI helper's limit was reached. Wait for the time in Retry-After.", &[]),
    p("ai.invalid", 422, "The AI request is not acceptable. Read the detail and correct it.", &[]),
    p("ai.provider_not_found", 404, "There is no such AI provider. List the providers first.", &["provider"]),
    p("ai.standing_secret", 422, "The standing text holds something shaped like a key, token or password. Take it out; the text was not saved.", &[]),
    // ---- the change feed, operations and idempotency keys (interface step V3)
    p("changes.gap", 410, "The changes after that sequence number are no longer kept. Read the records again and start the feed from the newest sequence number.", &[]),
    p("operation.not_found", 404, "There is no such operation for you. Check the id, or start the work again.", &[]),
    p("operation.finished", 409, "The operation finished already, so it cannot be cancelled. Read its result.", &[]),
    p("request.not_acceptable", 406, "This route cannot answer in the format the Accept header asks for. It offers {offers}; send an Accept header that names one of them.", &["offers"]),
    p("server.busy", 503, "The server is busy with other work, and nothing was done. Wait for the time in Retry-After and send the request again.", &[]),
    p("server.not_ready", 503, "The server is not ready yet: it is starting or held for maintenance. Try again in a few seconds.", &[]),
    p("operation.interrupted", 500, "The server stopped while the operation was running. Start the work again if it is still wanted.", &[]),
    p("idempotency.mismatch", 422, "This Idempotency-Key was used for another request. Send a new key for a different request.", &[]),
    // ---- backups (backups stages 1 and 2)
    p("backup.not_found", 404, "There is no such database, or no such backup of it. List the backups first (GET /api/v1/system/backups).", &["database"]),
    p("backup.busy", 409, "A backup, verification or prune of that database is running now. Try again when it has ended.", &["database"]),
    p("key.generation_retired", 500, "The value was sealed under a key generation the server no longer holds. The detail names the generation and the date it was retired; restore the value from a backup made since.", &[]),
    p("backup.space", 507, "There is not enough free space for the backup: nothing was written. Free space where the backups are kept, or prune older backups.", &["database"]),
    p("backup.failed", 500, "The backup could not be made or did not verify, and nothing of it was kept. The detail says why; the last attempt's reason is also in the backup status.", &["database"]),
    // ---- restores (backups stage 3)
    p("restore.not_found", 404, "There is no prepared copy with that id for that database. Prepare one first (POST /api/v1/system/restores); an id is the 32 hexadecimal digits the prepare answered.", &["database"]),
    p("restore.expired", 410, "The prepared copy is more than 24 hours old: it was removed. Prepare a new one.", &["database"]),
    p("restore.replaced", 410, "A later prepare replaced that prepared copy (there is one per database). Use the newer restore id from the backup status.", &["database"]),
    p("restore.time_ambiguous", 422, "A local time that happens twice, or not at all, when the clocks change cannot be restored to. Say the time with an offset.", &["database"]),
    p("restore.time_range", 422, "There is no usable backup at or before that time, or the time is in the future. The detail names the oldest usable backup; GET /api/v1/system/backups lists them.", &["database"]),
    p("restore.gap", 409, "The frames of the archive from {from} to {to} are not in any backup or in the live archive, or do not chain, so the restore cannot reach past them.", &["database", "from", "to"]),
    p("restore.master_key", 409, "The backup was made under a master key this machine does not have (master_key_id names it). Bring that master key or its recovery kit back first.", &["database", "master_key_id"]),
    p("restore.ledger", 409, "The erasure ledger cannot be read, so the restored copy is not opened.", &["database"]),
    p("db.exists", 409, "A database of that name exists already. Restore under another name, or swap a prepared restore into the existing database (POST /api/v1/system/restores, then its swap route).", &["database"]),
    // ---- the agent door (MCP): a tool result's own problems
    p("mcp.invalid_arguments", 400, "The tool's arguments do not fit its input schema. Check them against the schema and the example in the tool's description.", &[]),
    p("mcp.result_too_large", 413, "The result is larger than 512 KiB. Ask for less, or page it.", &[]),
    p("mcp.encrypted_field", 422, "An agent never writes an encrypted field. Send it back as *** (unchanged), or leave it out.", &[]),
    p("mcp.no_change", 422, "The record already holds exactly these fields. There is nothing to ask the person.", &[]),
    p("mcp.definer_rights", 422, "That subroutine runs with definer rights, not as its caller. An agent can never ask for it.", &[]),
    // ---- the administration socket (not part of the JSON API: it answers POST /admin/run to root and the wmv user only)
    p("admin.denied", 403, "The connecting user may not administer this server. Connect as root or the wmv user.", &[]),
    p("admin.malformed", 400, "The administration request is malformed. Send the command and its arguments as the wire format says.", &[]),
    p("admin.unknown_command", 404, "That command cannot be sent to a running server. Run it with the server stopped, or use the API.", &["command"]),
    p("admin.other_data_dir", 400, "That data directory is not the one this server is running on. Leave out --data-dir, or name the server's own.", &[]),
    p("server.internal", 500, "The server failed. Tell an administrator and quote the request id.", &[]),
];

/// One error code of the OAuth endpoints (`/oauth/token`, `/oauth/authorize`, ...): RFC 6749's own words, answered as the RFC's JSON
/// (`error`, `error_description`, `error_uri`), not as problem+json.  Listed by `GET /api/v1/problems` with `kind: "oauth"`.
#[derive(Debug, Clone, Copy)]
pub struct OauthProblem {
    pub code: &'static str,
    pub status: u16,
    pub message: &'static str,
}

/// The OAuth endpoints' codes (docs/oauth.md has the same table).
pub static OAUTH_PROBLEMS: &[OauthProblem] = &[
    OauthProblem { code: "invalid_request", status: 400, message: "The request is missing a parameter, repeats one, or is malformed. Read the description, correct the request and send it again." },
    OauthProblem { code: "invalid_client", status: 401, message: "The client is unknown, disabled or did not authenticate. Check its id and secret." },
    OauthProblem { code: "invalid_grant", status: 400, message: "The code, refresh token or device code is not valid: it was used, has expired, was revoked, or belongs to another client or redirect. Start the sign-in again." },
    OauthProblem { code: "unauthorized_client", status: 400, message: "The client may not use this flow. An administrator registers the flow for it." },
    OauthProblem { code: "unsupported_grant_type", status: 400, message: "That grant type is not offered. Use authorization_code, refresh_token or the device code grant." },
    OauthProblem { code: "unsupported_response_type", status: 400, message: "Only response_type=code is offered." },
    OauthProblem { code: "invalid_scope", status: 400, message: "A scope word is unknown, or a refresh asked for more than was agreed. The scopes are read, create, update, delete, run and deploy." },
    OauthProblem { code: "invalid_target", status: 400, message: "The resource is not one this client may ask for, or it differs from the one agreed." },
    OauthProblem { code: "access_denied", status: 400, message: "The person said no, or a gate is closed. Nothing was given." },
    OauthProblem { code: "authorization_pending", status: 400, message: "The person has not answered the device code yet. Ask again after the interval." },
    OauthProblem { code: "slow_down", status: 400, message: "The device asks too often (or too many codes wait). Wait longer between requests." },
    OauthProblem { code: "expired_token", status: 400, message: "The device code expired. Ask for a new one." },
    OauthProblem { code: "server_error", status: 500, message: "The server failed. Try again, and tell an administrator if it goes on." },
    OauthProblem { code: "temporarily_unavailable", status: 503, message: "The server cannot do this now. Try again later." },
];

/// Codes that are also answered with another status than the table's: a create-only write (`If-None-Match: *`) on a record
/// that exists is a failed precondition (412), a create without that header is 409.
pub const ALSO: &[(&str, u16)] = &[("record.duplicate", 412), ("role.unknown", 404), ("role.preset", 422)];

/// The problem of a code (the exact code, or the family `prefix.*` it belongs to).
pub fn find(code: &str) -> Option<&'static Problem> {
    PROBLEMS.iter().find(|p| p.code == code)
}

/// `GET /api/v1/problems`: the codes, their statuses and message texts (nothing secret).
pub fn problems_json() -> Json {
    let items: Vec<Json> = PROBLEMS
        .iter()
        .map(|p| {
            let mut m = vec![
                ("kind", jx::s("problem")),
                ("code", jx::s(p.code)),
                ("status", jx::n(p.status as u64)),
                ("statuses", Json::Arr(statuses_of(p).into_iter().map(|s| jx::n(s as u64)).collect())),
                ("message", jx::s(p.message)),
            ];
            if !p.reasons.is_empty() {
                m.push(("reasons", jx::arr_s(p.reasons.iter().copied())));
            }
            jx::obj(m)
        })
        .chain(OAUTH_PROBLEMS.iter().map(|p| jx::obj(vec![("kind", jx::s("oauth")), ("code", jx::s(p.code)), ("status", jx::n(p.status as u64)), ("statuses", Json::Arr(vec![jx::n(p.status as u64)])), ("message", jx::s(p.message))])))
        .collect();
    jx::obj(vec![("items", Json::Arr(items)), ("next", Json::Null)])
}

/// The docs' error table: a markdown table of status, code and message, between the markers in `docs/api.md`.
#[cfg(test)]
pub fn markdown_table() -> String {
    let mut out = String::from("| Status | `code` | Message |\n|---|---|---|\n");
    // a code sent with more than one status has a row for each
    let mut rows: Vec<(u16, &Problem)> = PROBLEMS.iter().flat_map(|p| statuses_of(p).into_iter().map(move |s| (s, p))).collect();
    rows.sort_by(|a, b| (a.0, a.1.code).cmp(&(b.0, b.1.code)));
    for (s, p) in rows {
        out.push_str(&format!("| {} | `{}` | {} |\n", s, p.code, p.message.replace('|', "\\|")));
    }
    out
}

/// Every status a code is sent with, ascending: its table status and the extra ones of `ALSO`.
pub fn statuses_of(p: &Problem) -> Vec<u16> {
    let mut v = vec![p.status];
    v.extend(ALSO.iter().filter(|(c, _)| *c == p.code).map(|(_, s)| *s));
    v.sort_unstable();
    v.dedup();
    v
}

/// MCP's error mapping: the same registry, as the text of a tool's problem result (code, status, message).
pub fn message_of(code: &str) -> Option<&'static str> {
    find(code).map(|p| p.message)
}

/// A code's message where the problem's own members are not at hand: each `{name}` is shown as `<name>` (a name a person
/// or a database chose is never put into a text that came from here).
pub fn render(code: &str) -> Option<String> {
    find(code).map(|p| {
        let mut m = p.message.to_string();
        for n in p.params {
            m = m.replace(&format!("{{{}}}", n), &format!("<{}>", n));
        }
        m
    })
}

/// `GET /api/v1/problems`: public, no sign-in; codes, statuses and message texts only.
pub fn problems_route(_ctx: &mut crate::Ctx) -> crate::err::ApiResult<http::Response> {
    Ok(http::Response::new(200).json(problems_json().to_text()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth::jx::Get;

    /// The error table of `docs/api.md` is the one the registry makes: the text between the markers is `markdown_table()`.
    #[test]
    fn the_documentation_table_is_the_registrys() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/api.md");
        let doc = std::fs::read_to_string(path).expect("docs/api.md");
        let (b, e) = ("<!-- problems:begin -->", "<!-- problems:end -->");
        let (Some(from), Some(to)) = (doc.find(b), doc.find(e)) else { panic!("docs/api.md has no {} ... {} markers around the error table", b, e) };
        let between = doc[from + b.len()..to].trim_matches('\n');
        assert_eq!(between, markdown_table().trim_matches('\n'), "the table in docs/api.md is not the registry's: regenerate it (registry::markdown_table)");
    }

    /// Writes the registry's table between the markers of `docs/api.md`:
    /// `cargo test -p api --lib registry::tests::regenerate_the_documentation_table -- --ignored`.
    #[test]
    #[ignore]
    fn regenerate_the_documentation_table() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/api.md");
        let doc = std::fs::read_to_string(path).expect("docs/api.md");
        let (b, e) = ("<!-- problems:begin -->", "<!-- problems:end -->");
        let (from, to) = (doc.find(b).expect("begin marker"), doc.find(e).expect("end marker"));
        let out = format!("{}{}\n{}{}", &doc[..from], b, markdown_table(), &doc[to..]);
        std::fs::write(path, out).expect("write docs/api.md");
    }

    #[test]
    fn the_problems_answer_is_a_list_of_codes() {
        let j = problems_json();
        let items = match j.get("items") {
            Some(Json::Arr(a)) => a,
            _ => panic!("no items"),
        };
        assert_eq!(items.len(), PROBLEMS.len() + OAUTH_PROBLEMS.len());
        assert_eq!(items.iter().filter(|i| matches!(i.get("kind"), Some(Json::Str(k)) if k == "oauth")).count(), OAUTH_PROBLEMS.len());
        assert_eq!(j.get("next"), Some(&Json::Null));
        for i in items {
            assert!(i.get("code").is_some() && i.get("status").is_some() && i.get("message").is_some());
        }
        let denied = items.iter().find(|i| matches!(i.get("code"), Some(Json::Str(c)) if c == "permission.denied")).unwrap();
        assert!(matches!(denied.get("reasons"), Some(Json::Arr(r)) if r.len() == REASONS.len()));
    }

    #[test]
    fn a_rendered_message_holds_no_placeholder_of_data() {
        assert_eq!(render("db.not_found").unwrap(), "There is no database <db> that you may use.");
        assert!(render("no.such.code").is_none());
    }
}
