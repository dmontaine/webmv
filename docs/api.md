Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# The HTTP API

The API is the way into WebMV for programs, for the web console and for AI assistants. It is plain HTTP and JSON (UTF-8). Base path:
`/api/v1`. The program publishes its own description as an **OpenAPI 3.1** document, generated from the table that routes the
requests, so it cannot drift from the server:

```
curl -s http://127.0.0.1:8080/api/v1/openapi.json
```

That document (no sign-in needed, like `GET /health`) lists every route, its inputs, its answers, which role it needs and the problem
codes it can answer (`x-webmv-codes`). Generate a client from it in any language. The examples below use `$T` for a token and
`B=http://127.0.0.1:8080/api/v1`; they were run against a scratch server (`wmv serve --no-socket --port ...`). **While the server
runs, the API is the only way in:** the server owns every database it serves, and the `wmv` command-line tools that open one are
refused ([getting-started.md](getting-started.md)). Behind Caddy the same paths are served over HTTPS; the server itself speaks only
plain HTTP on `127.0.0.1` or a Unix socket. The routes outside `/api/v1` are `GET /health` (liveness) and `GET /health/ready`. A request
to a path of the first release (the version segment `v0`) answers `404 route.retired`, naming the new path; what changed is in
[changelog.md](changelog.md).

## The doorway

`GET /api/v1/` needs no sign-in and answers one JSON document that links every entry point, so a client (or an AI agent) starts
from one address:

```
{"name":"WebMV","version":"0.1.0","api":"v1","links":{"self":"/api/v1/","whoami":"/api/v1/whoami","version":"/api/v1/version","problems":"/api/v1/problems","openapi":"/api/v1/openapi.json","dbs":"/api/v1/dbs","files":"/api/v1/dbs/{db}/files","mcp":"/mcp","llms":"/llms.txt","health":"/health","ready":"/health/ready"}}
```

A link with `{...}` in it is a template; every other link is an address that answers. `GET /api/v1/version` (`{"name","version","api"}`)
and `GET /health/ready` (`200 {"status":"ready"}`, `503` while the server starts or is held for maintenance) need no sign-in either;
`/llms.txt` is the same map in plain words for an AI agent. `info.version` of the OpenAPI document is the build's version.

`GET /api/v1/whoami` says who the credential is, for a token and a session alike:

```
{"user":"dev1","kind":"token","db":"main","role":"developer","scopes":["read","create"],"rights":["read","create"],"expires_at":"2026-11-26T09:12:00.000Z","gates":{"api":true,"api_enabled":true,"ai":false,"ai_enabled":false},"quotas":{"requests_per_minute":6000,"page_size_max":1000,"batch_items_max":1000,"record_bytes_max":67108864}}
```

`kind` is `token` or `session`; a session may name the database with `?db=` for its role, rights and gates. A session has no token
scopes (`scopes` is empty; `rights` says what it may do). A closed gate answers
`403 permission.denied` with `reason: "gate"` on `whoami` too.

**Rate limits.** Every answer to a signed-in caller (a problem too) carries `RateLimit-Policy: "default";q=6000;w=60` (the allowance
per window of `w` seconds) and `RateLimit: "default";r=5999;t=41` (what is left of the window, and the seconds until a new one).

## The shape of every answer

A few rules hold on every route, so that a client is written once.

- **Fields by name.** A record is `{"fields": {"NAME": "value"}}`, never a list of positions. Positions appear only with `?view=raw`.
- **Lists are `items`.** Every list answer is `{"items": [...], "next": null}`, whatever it lists (databases, files, records, users,
  tokens, jobs, runs, settings, locks, sessions, audit entries, approvals ...).
- **Times are `*_at`, durations are `*_seconds`.** A point in time is an RFC 3339 UTC string with milliseconds
  (`"2026-11-23T18:12:23.081Z"`) in a member whose name ends in `_at`. A duration is a number of seconds (fractions allowed) in a
  member whose name ends in `_seconds`, in a request, an answer and a setting alike. No millisecond count is left anywhere.
- **Booleans are `true` and `false`**, in a body and in a query string (`?all=true`); a `1` is refused.
- **Decimals are strings** at the field's scale: `"250.50"` for `number(2)`, no grouping, a point, a leading `-`.
- **One problem document** for every error ([Errors](#errors)), with an `X-Request-Id` header on every answer.

### Paging

A list answer holds `items` and `next`. When `next` is not `null` there is a further page, a `Link: <URL>; rel="next"` header holds
its URL (the same path and query with `cursor` set), and the page after is asked for with `cursor=NEXT`. The format of a records list is
chosen by `Accept`: `application/json` (the default) pages; `text/csv` and `application/x-ndjson` stream the whole list
([Streamed exports](#streamed-exports)):

```
curl -s -H "Authorization: Bearer $T" "$B/dbs/main/files/ORDERS/records?page_size=1"
```

```
{"items":[{"id":"O1","etag":"\"c200f66b7a008bbffb8daa6179af160f\"","fields":{"CUSTOMER":"C1001","ODATE":"2026-04-01","AMOUNT":"100.00","STATUS":"OPEN"},"masked":[],"invalid":{}}],"next":"azox"}
```

```
curl -s -H "Authorization: Bearer $T" "$B/dbs/main/files/ORDERS/records?page_size=1&cursor=azox"
```

A `cursor` is opaque: pass it back as it came (a changed one is `400 request.invalid`). `page_size` is 1 to 1000 and 100 when left out;
more than 1000 is `400 request.invalid`, never quietly cut. Each page is a fresh look at the data: a record added between two pages
shows on the page where its id falls. `limit` is not a way to page: where it appears it only caps an answer (a query's `LIMIT`,
the total of a held result). The old `after` and `offset` are refused with a message naming `cursor`.

## Authenticating

There are three roles ([security.md](security.md)): **admin** (the whole system, only in admin mode, below), **developer** and
**user** (per database; the `role` of a grant and of a token is `developer` or `user`). The old roles `reader`, `owner` and `admin`
as a database role are gone: sending one answers `422 role.retired`, and the message names the three roles.

**Programs and AI assistants use a bearer token** (create one: [getting-started.md](getting-started.md)). A token is for one person,
one database and one role, expires, and is sent in a header. **A token never carries admin rights** and cannot be elevated:

```
curl -s -H "Authorization: Bearer $T" $B/dbs
```

```
{"items":[{"name":"main","role":"developer","users_read_raw":false}],"next":null}
```

No token (or a wrong one) gives `401`:

```
{"type":"urn:webmv:problem:auth.required","title":"Unauthorized","status":401,"code":"auth.required","detail":"Sign in with POST /api/v1/system/session, or send a bearer token.","instance":"req_9b1b1a1e0e4d6007"}
```

Token administration over the API: `POST /system/tokens` (`{"db","role","name","days","scopes"}`, with `"role"` `developer` or `user` and
no higher than the person's own role in that database; `"user"` for an admin in admin mode creating one for someone else; the token
text is in the answer once), `GET /system/tokens` (`?all=true` in admin mode), `DELETE /system/tokens/{id}`. **A token never makes
a token** (`403 permission.denied`, `reason: "role"`, whatever its scopes); that needs a signed-in person's session, so a leaked token cannot
mint itself a longer life or a second credential. `days` is 1 to 365 (90 if left out); for a
service user (below) it is 1 to 730. A token is shown as `{"id","name","user","db","role","created_at","expires_at","revoked","scopes"}`.

**Token access is closed as delivered.** Making a token, and every request that carries one, needs the person's **`api` flag** and the
database's **`api_enabled` setting**, both **off as delivered** (an admin in admin mode sets them: `PATCH /system/users/{name}` with
`{"api":true}`, `PATCH /dbs/{db}/settings` with `{"api_enabled":true}`; on the server `wmv user api NAME on`, `wmv db api DB on`).
Without them `POST /system/tokens` answers `403`, and so does a token already made, **at once**. It is the one 403 of the API, and its
`reason` is `gate` and the member `gate` names the switch:

```
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This user's api flag is off. An administrator turns it on first; the database's api_enabled switch is also needed.","instance":"req_...","reason":"gate","gate":"api"}
```

`gate: "api"` is the person's flag (and a service user that was disabled with its owner), `gate: "api_enabled"` the database's setting.
Nothing is deleted: the tokens work again when the switch is turned back on. A signed-in session is not affected. **An AI agent's token
is an API token too**, so it needs `api` and `api_enabled` as well as the `ai` flag and `ai_enabled` ([agents.md](agents.md)); the MCP
endpoint refuses with the same problem.

**Scopes.** A token carries scopes: `read` always, and `create`, `update`, `delete`, `run` and `deploy` only if its maker names them
(`{"scopes":["create","update"]}` at creation; the answer and `GET /system/tokens` show them). `read` is the default. The scope a
route needs follows from what it does:

| A request | Needs the scope |
|---|---|
| every `GET`, and the `POST`s that only look (queries, explain, checks, running a report, a held result's drop) | `read` |
| a `POST` that makes something (a record, a file, a lock, a catalog change, a bulk plan, a saved list) | `create` |
| a `PUT` or `PATCH` that changes something (a `PUT` with `If-None-Match: *` creates and needs `create`) | `update` |
| a `DELETE` | `delete` |
| `POST /dbs/{db}/call/{name}` and every route of the jobs | `run` |
| `POST /dbs/{db}/deployments` and the promote | `deploy` |

A token without the scope gets `403 permission.denied` with `reason: "scope"`, whatever its role and whatever the person may do; a route
that is not named is closed to a read token until someone says otherwise. A batch needs the scope of each of its items. A
token record made before scopes existed is read-only; one stored with the scope names of the first release is read as the new scopes
([changelog.md](changelog.md)), and a new token that names a retired scope is refused (`422 scope.retired`, the message names the
replacements).
`wmv token create --scopes read,create,update`.

**AI agents** reach the API through the [MCP endpoint](agents.md) (`POST /mcp`, not part of this table or the OpenAPI document), and
`GET /llms.txt` (no sign-in) says where it is. The settings `ai` (a person; `PATCH /system/users/{name}`) and `ai_enabled` (a database;
`PATCH /dbs/{db}/settings`) are both off as delivered and are an admin's, in admin mode; so are `api` and `api_enabled`, which an agent's
token needs as well (above). The OpenAPI document gives every operation a curated `operationId`, summary (at most 300 characters)
and a description of every parameter; a test fails on one that has none.

**Apps sign people in** ([oauth.md](oauth.md); off as delivered). An app that a person signed in with OAuth holds an **access token**
(`wmva_...`): a token like the others, with an **audience** added. `api` works on `/api/v1/dbs/{db}/...` of its one database and on
`GET /whoami` and `GET /dbs` (which lists its one database) - and nowhere else under `/api/v1`; `mcp` works on `/mcp` and on `GET /whoami` (with `audience: "mcp"` and its `db`). Used outside its
audience or database it is `401 auth.token_invalid` with `WWW-Authenticate: Bearer resource_metadata="..."`. A closed switch is the one
403, `reason: "gate"`, with `gate` naming `oauth_enabled`, `client`, `person_locked`, `api`, `api_enabled`, `ai` or `ai_enabled`.
`whoami` of such a token adds `audience`, `client_id` and `authorization`. The routes that register apps and list or end what people
gave them are `/system/oauth/clients` and `/system/oauth/authorizations` (admin mode) and `/system/session/authorizations` (the person,
a session only). `GET /system/session` carries `notices`: what the person is owed to be told (an app's sign-in revoked after an old
refresh token was used). The OAuth endpoints themselves (`/oauth/...`, `/device`, `/.well-known/...`) are outside `/api/v1` and
answer RFC 6749's JSON errors, listed in `GET /problems` with `kind: "oauth"`.

**People use a session** (the console does). `POST /system/session` with `{"name","password"}` sets a cookie `__Host-wmv` (HttpOnly,
Secure, SameSite=Strict, 12 hours at most) and answers with a `state`:

| `state` | Means | Next |
|---|---|---|
| `password_change` | an administrator set the password | `POST /system/session/password` `{"current","new"}` |
| `mfa_enrol` | a second factor is required (the admin role) and not set up | `POST /system/session/totp` with `{}` returns a `secret` and `uri` for an authenticator app, then `POST /system/session/totp` `{"code":"123456"}` |
| `mfa_required` | enrolled | `POST /system/session/totp` `{"code"}` |
| `admin_password` | the admin role is held and the admin password is not set yet | `POST /system/session/admin-password` `{"password":"<the sign-in password>","admin_password":"..."}`; it must differ from the sign-in password |
| `active` | signed in | |

Until each step is done every other call answers `401` with the step's own code: `auth.password_change_required`,
`auth.mfa_required` / `auth.mfa_enrol_required`, `auth.admin_password_required`.

The answer is `{"state","user","role","admin_password_set","elevated","expires_at","csrf","language","locale"}`: `role` is `admin` when
the person holds the admin role, else `none`; `expires_at` is the end of admin mode (`null` when not in it); `csrf` is a string.
**Every state-changing request on a session must send the `csrf` string** as the `X-CSRF-Token` header; without it: `403 auth.csrf`.
`GET /system/session` returns the current state (and the string again); `DELETE /system/session` signs out and releases the session's
locks. A server restart ends all sessions. Five wrong passwords lock the user for 15 minutes as delivered (the settings `lockout_failures` and `lockout_seconds`): `429 auth.locked` with a `Retry-After`
header. An unknown name, a wrong password and a user an administrator locked all give the same `401 auth.invalid_credentials`.

### Admin mode (elevation)

A person who holds the admin role works with their developer / user rights until they enter **admin mode**; the administration routes
(users, grants, settings, the audit trail, approvals of another person, file settings, break glass, every token) answer only a session
that is in it.

| Route | Does |
|---|---|
| `POST /system/session/elevate` | `{"admin_password","code"}` (the admin password and a current authenticator code): admin mode for this session, 15 minutes as delivered (`GET`/`PATCH /system/settings`, `elevate_window_seconds`). The answer is the session with `elevated: true` and `expires_at` |
| `DELETE /system/session/elevate` | leave admin mode; signing out leaves it too |
| `GET /system/session` | says whether the session is elevated, and until when (`expires_at`) |

Failures: `401 auth.elevation_invalid` (a wrong admin password or code, not told apart; a code works once), `429 auth.elevation_locked`
with `Retry-After` (five wrong tries in a row lock admin mode for 15 minutes as delivered, the same settings as the sign-in lock-out, apart from its own count),
`409 auth.admin_password_not_set`. An administration route called by someone who does not hold the admin role, or with a token, answers
`403 permission.denied` with **`reason: "role"`**; by an admin who has not entered admin mode, with **`reason: "admin_mode"`**. Every
entering, refusal, leaving, ending and every request in admin mode is an audit entry that names the person and says "elevated".

## Errors

Every error is `application/problem+json` ([RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)): one problem document, the same on
every route.

| Member | Means |
|---|---|
| `type` | `urn:webmv:problem:<code>` |
| `title` | the HTTP status's own words (`Not Found`) |
| `status` | the HTTP status, again |
| `code` | the stable code: program on this, never on the text |
| `detail` | one plain sentence, or two short ones: what is wrong, then what to do. Meant for a person; it never holds a file name, a line or a code name |
| `instance` | the request id (`req_` and 16 hex digits): the same text is in the `X-Request-Id` header of the answer and in the `request_id` member of the server's JSON log line for the request, so a report quoting it finds the log |

Where the problem is goes in its own members, never in `detail`: `file`, `line`, `column`, `field`, `position` (`{"offset","length"}`),
`op` and `index` (the zero-based place of the operation or the item that failed), `suggestions` (a did-you-mean), `current` (the
record as it is now, with a `412`), `gate`, `limit`, `why`. A query's own problem carries `position` and `suggestions`:

```
{"type":"urn:webmv:problem:query.unknown_word","title":"Bad Request","status":400,"code":"query.unknown_word","detail":"STATUZ is not a field or relationship of ORDERS","instance":"req_19adafb1a1383e0c","position":{"offset":17,"length":6},"suggestions":["STATUS"]}
```

**The one 403.** Every refusal for permission is `403 permission.denied`, and a `reason` member says why:

| `reason` | Means | Other members |
|---|---|---|
| `role` | the caller's role is too low: not the admin role, a token on an admin route, a user on a developer's route | |
| `grant` | the person's grant does not give the right on this file or program, or a query reads what they may not | `file`, `program`, `position`, `suggestions` |
| `scope` | the token lacks the scope the route needs, or a token tries what only a person may | |
| `admin_mode` | an admin who has not entered admin mode | `op` for a catalog change |
| `privilege` | an administrator in admin mode lacks the admin privilege the route needs (security.md section 4); the OpenAPI mark `x-webmv-admin-privilege` names it; the detail says which, or that every privilege is needed | |
| `step_up` | the act gives a wide right (decrypt, os, the admin role, an admin privilege, `db_admin`, `promote`) and the body carries no fresh second-factor code in `step_up: {"code": "NNNNNN"}`; a code already used for an earlier step answers the same reason with `reused: true` and is not counted as a wrong attempt | `reused` |
| `second_person` | `required` is being loosened to `self` through the web (only the machine's command line may do that) | |
| `row_scope` | the record is outside the form's row scope | |
| `field` | an encrypted field the caller may not decrypt (read or change) | `field` |
| `ref` | a write adds or changes a checked ref whose target file the caller may not read (whether or not the id exists); clearing a ref, or leaving one as stored, is never refused (catalog.md "A refusal names only what you may read") | `params` (`file` the target, `field`) |
| `gate` | a closed switch: `ai`, `ai_enabled`, `api`, `api_enabled`, `apps_enabled`, `users_read_raw` | `gate` |
| `sensitive` | the AI helper refuses a question on a sensitive database | |

`auth.csrf` is also a 403 but is not about permission, so it has its own code. A gate that is off is a 403 and never a 503; the only
503 is `app.paused` (maintenance). A sign-in lock-out and an admin-mode lock-out are `429` with `Retry-After`. An expired plan or
undo is `410`. A thing that exists already is `409` (`412` only for a failed `If-Match` / `If-None-Match`). A body too large is `413`.
A lock is `423`.

**The codes.** Program on `code`, not on the text. The table is made from the registry in the program (`GET /api/v1/problems`
answers it, with no sign-in), so it cannot drift from the server; each route's own codes are in the OpenAPI document as
`x-webmv-codes`. The `Message` is the English text; the console shows the same text in the person's language.

<!-- problems:begin -->
| Status | `code` | Message |
|---|---|---|
| 400 | `admin.malformed` | The administration request is malformed. Send the command and its arguments as the wire format says. |
| 400 | `admin.other_data_dir` | That data directory is not the one this server is running on. Leave out --data-dir, or name the server's own. |
| 400 | `form.field_not_on_form` | That field is not a visible, unmasked field of this form. Use a field the form shows. |
| 400 | `http.bad_request` | The request is not well-formed HTTP. Check the request line, the headers and the body, and send it again. |
| 400 | `mcp.invalid_arguments` | The tool's arguments do not fit its input schema. Check them against the schema and the example in the tool's description. |
| 400 | `query.ambiguous_date` | A date in the query could be read two ways. Write it as YYYY-MM-DD. |
| 400 | `query.bad_literal` | A value in the query cannot be read. Check how it is written. |
| 400 | `query.bare_field` | A field name stands alone in the condition. Compare it with something. |
| 400 | `query.computed` | A computed field cannot be used here. Use a stored field. |
| 400 | `query.encrypted` | An encrypted field cannot be used here. Its values are never compared. |
| 400 | `query.fan_out` | The query follows a relationship that multiplies the rows. Name how, or filter first. |
| 400 | `query.fan_out_sort` | The query sorts by a field that multiplies the rows. Sort by a field of the first file. |
| 400 | `query.invalid_param` | A parameter does not fit the place it is used. Send a value of the right type. |
| 400 | `query.list_mismatch` | The saved list belongs to another file than the query reads. Use a list of the same file. |
| 400 | `query.list_name` | A list name has 1 to 128 bytes, no control character and no space. Send another name. |
| 400 | `query.missing_param` | The query needs a parameter that was not given. Send it in params. |
| 400 | `query.mixed_and_or` | AND and OR are mixed without brackets. Bracket the parts to say which binds first. |
| 400 | `query.not_expressible` | The tree cannot be written as a sentence. Use the tree itself. |
| 400 | `query.number` | A number in the query is not a number. Write it with digits and a point. |
| 400 | `query.param_missing` | A parameter the query names was not given. Send it in params. |
| 400 | `query.path` | The path through the relationships is not valid. Name fields that lead from file to file. |
| 400 | `query.pattern_too_long` | A LIKE pattern has more than 1,000 elements. Use a shorter pattern. |
| 400 | `query.removed_keyword` | That word was removed from the query language. The detail names its replacement. |
| 400 | `query.select_to` | A list can be made only by a query you run yourself. Run the SELECT without TO. |
| 400 | `query.syntax` | The query is not a sentence of the query language. The position member says where; the suggestions member says what was meant. |
| 400 | `query.too_deep` | The query is nested too deep: more than 128 levels of brackets, NOT and any. The position says where; flatten the condition. |
| 400 | `query.tree` | The query tree is not valid. Check its shape against the schema. |
| 400 | `query.type` | A value in the query does not fit the type of its field. Write a value of that type. |
| 400 | `query.unknown_file` | The query names a file that does not exist. The suggestions member names the closest. |
| 400 | `query.unknown_param` | The query has no such parameter. Send only the parameters it names. |
| 400 | `query.unknown_word` | The query uses a word that is not a field, relationship or keyword here. The suggestions member names the closest. |
| 400 | `query.when_target` | The condition names a target that cannot be used here. Name a field of the file. |
| 400 | `query.wildcard_in_equals` | A wildcard stands in a comparison for equality. Use LIKE, or write the value without it. |
| 400 | `request.invalid` | The request is not acceptable. Read the detail, correct the request and send it again. |
| 400 | `table.cursor_invalid` | The page marker is not valid for this list: it was changed, or it belongs to another person, sort or filter. Open the list again. |
| 401 | `auth.admin_password_required` | The admin password must be set first: POST /api/v1/system/session/admin-password. |
| 401 | `auth.elevation_invalid` | The admin password or the code is wrong, or the code was used already. Try again with a new code. |
| 401 | `auth.invalid_credentials` | The name or the password is wrong. Check both and try again. |
| 401 | `auth.mfa_enrol_required` | Enrol the second factor first with POST /api/v1/system/session/totp. |
| 401 | `auth.mfa_required` | The second factor is needed first. Send the code to POST /api/v1/system/session/totp. |
| 401 | `auth.password_change_required` | The password must be changed first. Send the new one to POST /api/v1/system/session/password. |
| 401 | `auth.required` | Sign in first: POST /api/v1/system/session, or send a bearer token. |
| 401 | `auth.token_invalid` | The token is not valid, was revoked or has expired. Make a new token. |
| 403 | `admin.denied` | The connecting user may not administer this server. Connect as root or the wmv user. |
| 403 | `auth.csrf` | A state-changing request in a session needs the X-CSRF-Token header of the session. Send the session's token. |
| 403 | `permission.denied` | You may not do this. The reason member says why: the role, the grant, the token's scope, admin mode, the row scope, an encrypted field, a closed gate or a sensitive database. |
| 403 | `rights.self` | You hold this role, and this edit gives it more. Someone else widens a role you hold. |
| 404 | `admin.unknown_command` | That command cannot be sent to a running server. Run it with the server stopped, or use the API. |
| 404 | `ai.provider_not_found` | There is no such AI provider. List the providers first. |
| 404 | `app.not_found` | There is no such app that you may use. |
| 404 | `approval.not_found` | There is no such approval for you. |
| 404 | `backup.not_found` | There is no such database, or no such backup of it. List the backups first (GET /api/v1/system/backups). |
| 404 | `bulk.not_found` | There is no such bulk update. |
| 404 | `call.not_found` | There is no such API subroutine in the live deployment. |
| 404 | `catalog.not_found` | There is no such file or field. Check the names. |
| 404 | `db.not_found` | There is no database {db} that you may use. |
| 404 | `db_admin.not_held` | The person does not administer that database. |
| 404 | `deployment.not_found` | There is no such kept version. A version is a whole number the list shows. |
| 404 | `file.not_found` | There is no file {file} in this database. |
| 404 | `form.not_found` | There is no such form in this app. |
| 404 | `grant.not_found` | The person holds no grant in that database. |
| 404 | `job.not_found` | There is no such job. |
| 404 | `list.not_found` | There is no such saved list. |
| 404 | `lock.not_found` | There is no such lock. |
| 404 | `oauth.authorization_not_found` | There is no such authorization. List the authorizations to see their ids. |
| 404 | `oauth.client_not_found` | There is no such OAuth client. List the clients to see their names. |
| 404 | `operation.not_found` | There is no such operation for you. Check the id, or start the work again. |
| 404 | `program.not_found` | There is no such program in that deployment. |
| 404 | `query.list_missing` | Run the SELECT ... TO name again; lists last 24 hours. |
| 404 | `query.not_found` | There is no such query in this app. |
| 404 | `query.result_not_found` | There is no such held result. It expired, was let go to make room, or is not this session's; run the query again. |
| 404 | `record.not_found` | There is no such record. |
| 404 | `report.no_printer` | There is no such printer for this database. The detail lists its printers. |
| 404 | `report.not_found` | There is no such report in the live deployment. |
| 404 | `restore.not_found` | There is no prepared copy with that id for that database. Prepare one first (POST /api/v1/system/restores); an id is the 32 hexadecimal digits the prepare answered. |
| 404 | `role.unknown` | There is no such role. Define it first, or name one that exists (a role named in a grant is a 422; a role in a role route's path is a 404). |
| 404 | `route.not_found` | There is no such path. The API is under /api/v1; GET /api/v1/openapi.json lists every route. |
| 404 | `route.retired` | This route does not exist any more. Use {route} under /api/v1 instead. |
| 404 | `schema.not_found` | There is no such schema. The detail lists the schemas. |
| 404 | `session.not_found` | There is no such session. |
| 404 | `table.held_gone` | This list was kept for you for a while and has expired. Ask for it again. |
| 404 | `table.view_not_found` | There is no such saved view. |
| 404 | `token.not_found` | There is no such token. |
| 404 | `trust.not_found` | That program is not trusted. |
| 404 | `user.not_found` | There is no such user. |
| 405 | `route.method_not_allowed` | This path does not answer that method. The Allow header lists the methods it does answer. |
| 406 | `request.not_acceptable` | This route cannot answer in the format the Accept header asks for. It offers {offers}; send an Accept header that names one of them. |
| 408 | `http.timeout` | The request did not arrive in time. Send it again. |
| 409 | `admin.last_holder` | This would leave nobody who can give and take admin privileges (a person, not locked, with an admin password and a second factor). Give another person admin_grants_admin first; nothing was changed. |
| 409 | `ai.not_available` | The AI helper is not available here. The status route says why. |
| 409 | `approval.ai_off` | Agents are switched off for this person or this database. Nothing was run, and the approval waits until it expires. |
| 409 | `approval.api_off` | API tokens are switched off for this person or this database. Nothing was run. |
| 409 | `approval.not_pending` | Only a pending approval is decided, and this one is not pending. |
| 409 | `approval.stale` | The live version changed after this deploy was described. Nothing was run; the agent asks again. |
| 409 | `approval.token_gone` | The agent's token was revoked, has expired or lost the scope. Nothing was run. |
| 409 | `audit.broken` | The audit chain does not verify. The problem names the first broken entry. |
| 409 | `auth.admin_password_not_set` | No admin password is set yet. Set one with POST /api/v1/system/session/admin-password. |
| 409 | `auth.mfa_enrol_not_started` | Ask for a secret first: POST /api/v1/system/session/totp with no code. |
| 409 | `auth.mfa_not_enrolled` | The admin role needs a second factor and none is enrolled. Enrol one first. |
| 409 | `auth.mfa_not_pending` | The session owes no second factor. |
| 409 | `backup.busy` | A backup, verification or prune of that database is running now. Try again when it has ended. |
| 409 | `bulk.already_undone` | This update was undone already. |
| 409 | `bulk.plan_gone` | The rows of this plan are no longer kept. Plan again. |
| 409 | `bulk.plan_used` | This plan was run already. Plan again. |
| 409 | `bulk.selection_changed` | The records selected are not the ones that were planned: one was added, removed or changed. Plan again. |
| 409 | `catalog.breaks_live` | The change would break the live deployment and nothing was changed. Deploy and promote a version that does not use them first. |
| 409 | `catalog.exists` | That name exists already. Choose another. |
| 409 | `db.exists` | A database of that name exists already. Restore under another name, or swap a prepared restore into the existing database (POST /api/v1/system/restores, then its swap route). |
| 409 | `deployment.already_live` | That version is live already. |
| 409 | `file.exists` | The file {file} exists already. Choose another name. |
| 409 | `file.undescribed` | This file has no described fields. Describe them first, or ask for the raw view with ?view=raw. |
| 409 | `integrity.violation` | A rule of the catalog refused the change and nothing was written. Read the detail. |
| 409 | `job.cannot_run` | The job could not be started. The detail says why. |
| 409 | `job.exists` | A job with that id exists already. Choose another id, or change it with PATCH on its own route. |
| 409 | `job.running` | The job is running now. Wait for it to finish. |
| 409 | `lock.busy` | The session already waits for a lock. Wait for it to be granted first. |
| 409 | `lock.deadlock` | Waiting for the lock would deadlock. Release a lock you hold and try again. |
| 409 | `oauth.client_exists` | A client of that name exists already. Choose another name. |
| 409 | `operation.finished` | The operation finished already, so it cannot be cancelled. Read its result. |
| 409 | `query.list_replaced` | The list was replaced or let go since this answer. Run the SELECT again. |
| 409 | `query.snapshot_expired` | The read snapshot ran out. Run the query again. |
| 409 | `record.duplicate` | That record exists already. Use another id, or replace it with If-Match. |
| 409 | `record.id_exhausted` | No free sequential id was found. Create the record with an id of your own. |
| 409 | `report.printing_off` | Printing is off for this database. An administrator names a printer for it first. |
| 409 | `report.unknown_query` | The report reads a saved query that the live deployment does not have. Deploy it first. |
| 409 | `restore.gap` | The frames of the archive from {from} to {to} are not in any backup or in the live archive, or do not chain, so the restore cannot reach past them. |
| 409 | `restore.ledger` | The erasure ledger cannot be read, so the restored copy is not opened. |
| 409 | `restore.master_key` | The backup was made under a master key this machine does not have (master_key_id names it). Bring that master key or its recovery kit back first. |
| 409 | `rights.grant_narrows` | A grant never takes rights away as a side effect, and this one would; the problem lists what. Say keeping decrypt or keeping os, or revoke what is to go. |
| 409 | `rights.preview_stale` | The preview no longer matches what is stored, or no digest was sent. Preview the sentence again and send the digest it gives. |
| 409 | `rights.revoke_too_wide` | Taking that right away would lose more than it names, because the person holds rights on every file. Name every file first (make the grant Custom). |
| 409 | `rights.would_lose` | This change takes rights away; the problem lists what. Send allow_lost: true to make it anyway. |
| 409 | `role.exists` | A role of that name exists already (a role name is unique across the system and every database). Choose another name. |
| 409 | `role.in_use` | People still hold this role. Take it from them first; nothing is removed for you. |
| 409 | `role.preset` | A preset (read_only, read_write, developer) is delivered with WebMV: it is never edited or removed, and never held beside a grant (a grant body that names one is a 422). |
| 409 | `sys.program.broken` | The program is held and does not run: a catalog change broke it. The deployment's catalog_problems say why; correct the program or the catalog and it is released. |
| 410 | `approval.expired` | This approval expired. The agent asks again. |
| 410 | `bulk.plan_expired` | The plan expired. Plan again. |
| 410 | `bulk.undo_expired` | The undo record has expired. It is kept for the number of days the bulk_undo_days setting says. |
| 410 | `changes.gap` | The changes after that sequence number are no longer kept. Read the records again and start the feed from the newest sequence number. |
| 410 | `restore.expired` | The prepared copy is more than 24 hours old: it was removed. Prepare a new one. |
| 410 | `restore.replaced` | A later prepare replaced that prepared copy (there is one per database). Use the newer restore id from the backup status. |
| 412 | `precondition.failed` | The record changed since you read it. Read it again and repeat the change. |
| 412 | `record.conflict` | The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record. |
| 412 | `record.duplicate` | That record exists already. Use another id, or replace it with If-Match. |
| 413 | `basic.too_large` | The source is too large to check. Check a smaller program. |
| 413 | `http.body_too_large` | The request body is larger than the server accepts. Send less in one request. |
| 413 | `mcp.result_too_large` | The result is larger than 512 KiB. Ask for less, or page it. |
| 413 | `record.too_large` | The record is larger than the limit. Store less in one record. |
| 414 | `http.uri_too_long` | The request path and query are too long. Send a shorter one. |
| 415 | `request.unsupported_media_type` | The body must be application/json. Send it with that Content-Type. |
| 422 | `admin.privilege_unknown` | That is not an admin privilege. The problem names it; the privileges are users_admin, grants_admin, admin_grants_admin, settings_admin, keys_admin, audit_read, backup_make, backup_restore, db_create_drop, trust_admin, breakglass and agents_admin. |
| 422 | `admin.service_user` | A service user never holds an admin privilege. Choose a person. |
| 422 | `ai.invalid` | The AI request is not acceptable. Read the detail and correct it. |
| 422 | `ai.standing_secret` | The standing text holds something shaped like a key, token or password. Take it out; the text was not saved. |
| 422 | `approval.tampered` | The stored request does not match its signature: it was changed after it was made, and nothing was run. |
| 422 | `audience.denied` | The audience was not set: some member could not use the app. The problem lists what each could not use. |
| 422 | `audience.invalid` | The audience names something that is not a role of the database or a person. Name user or developer, or a person. |
| 422 | `batch.duplicate_record` | The same record is named twice in the batch. Name each record once. |
| 422 | `batch.failed` | Nothing was written: an item of the batch failed. The item member says which. |
| 422 | `breakglass.invalid` | Break glass is not acceptable. Name an encrypted field of the file and give a reason. |
| 422 | `bulk.bad_plan` | The plan token is not valid: it was changed, or it is not from this server. Plan again. |
| 422 | `bulk.duplicate_row` | A record is named twice in the rows. Name each record once. |
| 422 | `bulk.field_not_settable` | That field cannot be set by a bulk update. Name a stored field of the file. |
| 422 | `bulk.invalid_value` | A value does not fit the type of its field. Send a value of that type. |
| 422 | `bulk.no_catalog` | The file has no field definitions. Define its fields first. |
| 422 | `bulk.plan_form` | A plan is either where and set, or rows, not both. Send one of them. |
| 422 | `bulk.too_many` | More records were selected than one bulk update may change. Narrow the selection. |
| 422 | `bulk.value_not_constant` | The value of a field is a constant: a text, a number or true or false, never an expression. |
| 422 | `bulk.where_required` | A where is required: a condition over the file, such as STATUS = 'open'. |
| 422 | `call.cannot_run` | The subroutine could not be started. The detail says why. |
| 422 | `call.invalid_argument` | An argument does not fit its parameter. Send the declared type; OUT parameters are returned, not sent. |
| 422 | `call.missing_argument` | The subroutine needs a parameter that was not given. Send it in args. |
| 422 | `call.unknown_argument` | The subroutine has no such parameter. Send only the parameters it declares. |
| 422 | `catalog.currency_field` | A money field's currency field must be a single-valued text field of the same record (or of the same group row), never a ref, a computed field, a same-key member's field or itself. The detail names which reason applies. |
| 422 | `catalog.invalid` | The catalog change is not acceptable. Read the detail and correct the change. |
| 422 | `catalog.name_clash` | The name a same-key member is given is already a field, a relationship or another member's name in one of the files. Give the member another name with as. |
| 422 | `catalog.natural_not_text` | Natural order was asked for a field that is not text. It is for text that holds numbers (digit runs by value); a number field already sorts by value. |
| 422 | `catalog.same_key_not_unique` | A same-key set joins files by their ids or by a unique field, and the field named is not unique. If one record of the other file can match many of this one it is an ordinary ref; if each is used once, declare the field unique first. |
| 422 | `deploy.compile_errors` | The programs did not compile and nothing was deployed. The problem lists every diagnostic. |
| 422 | `deploy.invalid` | The deployment is not acceptable. Read the detail and correct the bundle. |
| 422 | `deploy.project_errors` | The project files did not check and nothing was deployed. The problem lists every diagnostic. |
| 422 | `deployment.stale` | That version no longer fits the catalog. Deploy it again from the current files. |
| 422 | `field.computed` | A computed field is never written. Leave it out. |
| 422 | `field.invalid` | The value does not fit the type of the field. Send a value of that type. |
| 422 | `field.masked_value` | The field was sent as the mask but holds no value. Send its value, or leave it out. |
| 422 | `field.unknown` | There is no such field in this file. The suggestions member names the closest fields. |
| 422 | `file.encryption_permanent` | An encrypted field stays encrypted. Leave it in the list. |
| 422 | `file.invalid` | The file is not acceptable. A name has 1 to 255 bytes, no control characters and no slash; field numbers are 1 to 9999. |
| 422 | `form.group_partial` | A group is written whole: every column, with the same number of rows. |
| 422 | `form.out_of_scope` | The record would be outside the form's row scope and nothing was written. Change the value that puts it outside. |
| 422 | `form.readonly` | That field cannot be changed here. Leave it out. |
| 422 | `form.required` | Some fields are required. The fields member lists them. |
| 422 | `format.currency` | A BASIC program's `format` named a currency WebMV does not know (not an ISO 4217 code), asked for one on a percent, or used a locale with no currency of its own. The detail names the code and the nearest codes. |
| 422 | `grant.invalid` | The grant is not acceptable. A grant is a role (developer or user), the files with their rights, and the encrypted fields to read in clear. |
| 422 | `handler.refused` | The form's handler refused the save and nothing was written. The detail says why. |
| 422 | `idempotency.mismatch` | This Idempotency-Key was used for another request. Send a new key for a different request. |
| 422 | `job.invalid` | The job is not acceptable. Read the detail and correct it. |
| 422 | `locale.unknown` | WebMV has no table for that locale. The detail names the tag and the nearest tags WebMV has. |
| 422 | `mcp.definer_rights` | That subroutine runs with definer rights, not as its caller. An agent can never ask for it. |
| 422 | `mcp.encrypted_field` | An agent never writes an encrypted field. Send it back as *** (unchanged), or leave it out. |
| 422 | `mcp.no_change` | The record already holds exactly these fields. There is nothing to ask the person. |
| 422 | `oauth.client_invalid` | The client is not acceptable. Read the detail, correct it and send it again. |
| 422 | `password.not_acceptable` | The password is not acceptable. Use a longer one, and for the admin password one that differs from the sign-in password. |
| 422 | `password.unchanged` | The new password must differ from the current one. Choose another. |
| 422 | `preferences.invalid` | The language or locale is not a language tag such as en or fr-CA. |
| 422 | `query.limit` | A limit stopped the query and it never returns a shortened answer. Narrow the query. |
| 422 | `query.natural_not_text` | NATURAL was asked for a field that is not text. Natural order (digit runs by value) is for text; a number field already sorts by value. |
| 422 | `record.bad_id` | A record id has 1 to 4096 bytes and no control characters. Use another id. |
| 422 | `record.id_mismatch` | The id in the body differs from the id in the path. Send the same id in both, or leave it out of the body. |
| 422 | `record.not_canonical` | The record is not in the canonical form. Send its fields as an object of field names. |
| 422 | `report.form_file` | The report and the form read different files, so the form's row scope cannot apply. Name a form of the report's file. |
| 422 | `report.invalid` | The report or its parameters are not acceptable. The problem lists what is wrong. |
| 422 | `report.printer_invalid` | A printer is not acceptable. Give each a queue and a name. |
| 422 | `restore.time_ambiguous` | A local time that happens twice, or not at all, when the clocks change cannot be restored to. Say the time with an offset. |
| 422 | `restore.time_range` | There is no usable backup at or before that time, or the time is in the future. The detail names the oldest usable backup; GET /api/v1/system/backups lists them. |
| 422 | `right.retired` | That right does not exist. The rights are read, create, update, delete and run; write is create and update, call is run. |
| 422 | `rights.confirm` | This edit gives people more rights. Send confirm_name with the role's name to make it. |
| 422 | `rights.invalid` | The grant is not acceptable: the promote right belongs to a developer's grant. |
| 422 | `rights.say_invalid` | The sentence has a control character or is longer than 512 bytes. Say it in plain words on one line. |
| 422 | `rights.say_not_held` | There is nothing to revoke: the person does not hold that role, preset or right there. |
| 422 | `rights.say_unknown` | The sentence was not understood. The problem names the word: say grant or revoke, rights or a role, on, a file or database, in, to or from, and a person. |
| 422 | `rights.wide` | The rights on every other file are none, read only or every right, and on every other program none or every right. |
| 422 | `role.invalid` | The role is not acceptable: a name of lower-case letters, digits and _ that is no word WebMV keeps, a level of user or developer, rights on files the database has; never decrypt, os or roles. |
| 422 | `role.preset` | A preset (read_only, read_write, developer) is delivered with WebMV: it is never edited or removed, and never held beside a grant (a grant body that names one is a 422). |
| 422 | `role.retired` | That role does not exist any more. A database is granted developer or user; admin is the person's own role. |
| 422 | `role.unknown` | There is no such role. Define it first, or name one that exists (a role named in a grant is a 422; a role in a role route's path is a 404). |
| 422 | `scope.retired` | That scope does not exist. The scopes are read, create, update, delete, run and deploy; write is create, update and delete, call is run. |
| 422 | `settings.invalid` | The settings are not acceptable. Nothing was changed; read the detail and send them again. |
| 422 | `table.break_needs_sort` | Break rows need the same field as the first sort key. Sort by the field you break on. |
| 422 | `table.field_encrypted` | An encrypted column cannot be sorted, filtered or listed by its values. Use another column. |
| 422 | `table.layout_invalid` | The layout names a column the form does not show, or a width that is not allowed. Correct it. |
| 422 | `table.not_sortable` | That column cannot be sorted: only a single-valued field with an order can. Use another column. |
| 422 | `table.offset_unavailable` | This list is too long to count. Go on by the next page or jump to a value. |
| 422 | `table.op_not_allowed` | That condition does not apply to this kind of column. Use another operator. |
| 422 | `table.too_many_breaks` | There are too many groups. Filter to narrow, or break on another field. |
| 422 | `table.view_invalid` | The view cannot be saved. Read the detail and correct it. |
| 422 | `token.not_acceptable` | The token is not acceptable. Read the detail and correct the request. |
| 422 | `token.too_many` | {user} already holds {count} tokens. Revoke one first. |
| 422 | `transaction.duplicate_record` | The same record is named twice in the transaction. Name each record once. |
| 422 | `trust.invalid` | The trust is not acceptable. Name the digest of the deployed source and paths outside the data directory. |
| 422 | `user.invalid` | The user is not acceptable. Read the detail and correct the request. |
| 423 | `lock.held` | Another session holds a lock on the record. Try again later, or ask for the lock with a wait. |
| 423 | `lock.timeout` | The wait for the lock ran out. Try again later. |
| 428 | `precondition.required` | This needs a precondition. Send If-Match with the record's ETag (If-None-Match: * to create only). |
| 429 | `ai.limit` | The AI helper's limit was reached. Wait for the time in Retry-After. |
| 429 | `approval.too_many` | Too many approvals wait for the person already. They decide some first. |
| 429 | `auth.elevation_locked` | Too many failed attempts: admin mode is locked for a while. Wait for the time in Retry-After. |
| 429 | `auth.locked` | Too many failed sign-ins. Wait for the time in Retry-After and sign in again. |
| 429 | `lock.too_many` | A session may hold at most {count} locks. Release one first. |
| 429 | `rate.limited` | There were too many requests. Wait for the time in Retry-After and try again. |
| 429 | `session.too_many` | {user} already has {count} sessions open. Sign out of one, or wait for one to run out. |
| 431 | `http.headers_too_large` | The request headers are larger than the server accepts. Send fewer or shorter headers. |
| 500 | `backup.failed` | The backup could not be made or did not verify, and nothing of it was kept. The detail says why; the last attempt's reason is also in the backup status. |
| 500 | `call.invalid_output` | The subroutine returned a value that does not fit its declared type. |
| 500 | `handler.fault` | The form's handler failed and nothing was saved. Quote the request id to an administrator. |
| 500 | `key.generation_retired` | The value was sealed under a key generation the server no longer holds. The detail names the generation and the date it was retired; restore the value from a backup made since. |
| 500 | `list.save_failed` | The list could not be saved. Try again. |
| 500 | `operation.interrupted` | The server stopped while the operation was running. Start the work again if it is still wanted. |
| 500 | `query.audit` | The audit trail could not be written, so the read was refused. Tell an administrator. |
| 500 | `query.store` | The store failed while the query ran. Try again; if it repeats, tell an administrator. |
| 500 | `server.internal` | The server failed. Tell an administrator and quote the request id. |
| 501 | `http.not_implemented` | The server does not do what the request asks of HTTP. Use a plain request with a Content-Length body. |
| 502 | `ai.provider_busy` | The AI provider is limiting requests. Try again later. |
| 502 | `ai.provider_error` | The AI provider answered with an error. Try again, or tell an administrator. |
| 502 | `ai.provider_refused_key` | The AI provider did not accept its key. An administrator checks the key. |
| 502 | `ai.provider_unreachable` | The server could not reach the AI provider. Try again, or tell an administrator. |
| 502 | `report.print_failed` | CUPS or the printer refused the job. Try again, or tell an administrator. |
| 503 | `app.paused` | The apps of this database are withdrawn for maintenance. Try again later. |
| 503 | `server.busy` | The server is busy with other work, and nothing was done. Wait for the time in Retry-After and send the request again. |
| 503 | `server.not_ready` | The server is not ready yet: it is starting or held for maintenance. Try again in a few seconds. |
| 505 | `http.version` | The server speaks HTTP/1.1 only. Send the request as HTTP/1.1. |
| 507 | `backup.space` | There is not enough free space for the backup: nothing was written. Free space where the backups are kept, or prune older backups. |
<!-- problems:end -->

**The residents of memory.** `GET /system/capacity` has, besides `machine`, `derived` and `estimate`, a `residents` member: every resident
of memory with its bound, `[{name, bound, unit, source}]`, for `request_bodies` (`http_body_allowance`, bytes), `held_cells`
(`query_held_cells`, cells), `event_streams` (`http.streams`), `sessions` (no server-wide bound: `bound` is null, `source` says "no
server-wide bound; 200 a person") and `heavy_runs` (`heavy_slots` times the cost of a run, bytes); and its `derived` gains
`http_body_allowance` and `query_held_cells`, each with the `value`, `formula`, `inputs` (`memory_bytes`, `baseline_bytes`,
`residents_share_bytes`, and `cell_bytes` for the cells) and `source` the others have (`wmv capacity --explain` prints both, and a line
for each resident). `GET /system/usage` has, besides `heavy` (which gains `large_queries`) and `sessions`: `bodies` (`in_use_bytes`,
`allowance_bytes`, `counted`, `waiting`, `refused`, `peak_in_use_bytes`), `held` (`cells`, `cap`, `results`, `tables`, `refused`,
`table_fallbacks`, and `lists`: the cells the in-memory select lists hold, a part of `cells`) and `streams` (`open`, `max`, `refused`, `peak_open`).

**When `server.busy` is given** (always with a `Retry-After`, and always before anything was done): the queue of connections is full; a heavy
request found no slot within `run.wait_seconds`; a request body over 1 MiB found no room in the body allowance (`http_body_allowance`)
within 10 seconds - it is answered before its body is read, and the connection closes; a query's answer would pass the server's held cells
(`query_held_cells`, held query results and held tables together; the answer is never shortened - fetch or let the earlier results
expire, or narrow the query; a table that does not fit is not refused: it pages by cursor, its `held` member is `null`); a large query
(a scan, by a condition or a sort no index serves, of a file of more than 100,000 records) found no heavy slot; and a stream route (the
events route, the live change feed, an export) is asked for while the streams open (`http.streams`) are at the bound.

## Files and records

A record is **the same object everywhere** a record of a file is shown or taken:

```
{"id": "O1", "etag": "\"3aeca7...\"",
 "fields": {"CUSTOMER": "C1", "ODATE": "2026-04-01", "AMOUNT": "100.00", "STATUS": "OPEN",
            "LINES": [{"PRODUCT": "pen", "QTY": "2"}, {"PRODUCT": "ink", "QTY": "1"}], "TAGS": ["red", "urgent"]},
 "masked": ["TAXID"], "invalid": {"ODATE": "11/12/26"}}
```

- **Names** are the catalog's field names. Every described field is present: an empty single value is `""`, an empty list `[]`.
- **Values are text:** dates, times and datetimes are ISO 8601, decimals the canonical string at the field's scale, booleans and numbers
  as text. A **list field** (a field with several values) is a list of texts. A **group** (a set of fields kept in step) is a list of
  row objects, every member present in every row, and its members are not also shown at the top level. A **ref** field is the target's id.
- **`masked`** is always present: the names of the fields shown as `"***"` (a value the caller may not read in clear: an encrypted
  field, a group member or a list element likewise).
- **`invalid`** is always present, an object (empty when none): a stored value that does not fit its type is shown as `null` and
  `invalid[NAME]` holds its original text (for a list field, the list of the originals that failed; the elements themselves are `null`).
- A **computed** field is shown in `fields` beside the stored ones (a formula's answer; a row formula inside each row of its group) and
  never written (`422 field.computed`). An answer that is an Invalid value is `null` and `invalid` says why; a stored one is recomputed
  in the commit of the write, a virtual one is worked out when the record is read.
- **`etag`** is the keyed ETag of what the caller can see (below); the same value is in the `ETag` header of every single-record answer.

| Route | Does |
|---|---|
| `GET /dbs/{db}/files` | the files you may read, with `sensitive`, `encrypted` (field **names**) and your `rights` (developer) |
| `POST /dbs/{db}/files` | create a file: `{"name":"ORDERS"}` (developer). It is committed **at once**, as one audited catalog change; it does not wait for, or join, an API transaction the caller has open |
| `PATCH /dbs/{db}/files/{file}` | `{"sensitive":true}` and/or `{"encrypted":["TAXID"]}` (an admin in admin mode); an encrypted field stays encrypted (`422 file.encryption_permanent`). Each is the catalog change `set_sensitive` / `encrypt_fields` below and, like creating a file, is committed at once, not with the caller's API transaction |
| `GET /dbs/{db}/files/{file}/records?cursor=&page_size=&prefix=` | records in id order (developer; a user only where `users_read_raw` is on) |
| `POST /dbs/{db}/files/{file}/records` | create with the next sequential id; `201`, a `Location` header and the record (developer) |
| `GET /dbs/{db}/files/{file}/records/{id}` | read one (developer; a user only where `users_read_raw` is on) |
| `PUT /dbs/{db}/files/{file}/records/{id}` | create (`If-None-Match: *`) or replace the whole record (`If-Match`); fields not sent become empty |
| `PATCH /dbs/{db}/files/{file}/records/{id}` | change only the fields sent, and leave the others (`If-Match` required) |
| `DELETE /dbs/{db}/files/{file}/records/{id}` | delete one (`If-Match` required) |

The raw record endpoints are a developer's, and so are the side doors that used to be a user's: `POST /dbs/{db}/call/NAME`,
`GET /dbs/{db}/openapi.json` and `GET`/`DELETE /dbs/{db}/lists` all need the **developer role**. A **user** reaches code and data
only through a published app (the app routes come with the apps). Until an admin turns on `users_read_raw` for the database
(`PATCH /dbs/{db}/settings` `{"users_read_raw":true}`, admin mode) the record `GET`, query and event routes answer a user
`403 permission.denied` with `reason: "gate"` and `gate: "users_read_raw"`. With it on a user may read, never write, under their
grants - and it bypasses the narrowing of every app, so turn it on knowing that.

**What a write takes.** `{"fields": {...}}`; an `id` member, when present, must equal the path's (`422 record.id_mismatch`). A name
the catalog does not have is `422 field.unknown` with the member `field` and a `suggestions` list; a value that does not fit its
type is `422 field.invalid` with `field`. An encrypted field is named by its name (`"TAXID": "..."`; sending the mask `"***"` keeps
it); writing one the caller may not decrypt is `403 permission.denied`, `reason: "field"`. A shown `null` sent back clears a field,
so a client may send a whole record back as it read it (the `etag`, `masked` and `invalid` members are ignored). A list field takes a
list of texts, a group a list of row objects. A write that changes the file answers the record itself, as it is stored once the commit
is done (`201` for a create), with its new `ETag`.

### Dates and times: ISO 8601 shown, digits stored

A `date`, `time` or `datetime` field is stored as digits (`YYYYMMDD`, `HHMMSSCC`, `YYYYMMDDHHMMSSCC` in UTC: [catalog.md](catalog.md)),
and the API shows and takes it as ISO 8601, because every client and AI reads that: a record read from a file, the `current` of a
`412`, the rows of a query and its held pages, an API subroutine's `date`, `time` and `datetime` arguments and results, a form's
values. A write takes either form, and stores the digits. **`?view=raw`** shows the record in its **positional** form (every field a
list of values, each a list of subvalues) with the dates as stored digits; any other `view` than `iso` or `raw` is a `400`:

```
curl -s -H "Authorization: Bearer $T" "$B/dbs/main/files/ORDERS/records/O1"
curl -s -H "Authorization: Bearer $T" "$B/dbs/main/files/ORDERS/records/O1?view=raw"
```

```
{"id":"O1","etag":"\"c200f66b7a008bbffb8daa6179af160f\"","fields":{"CUSTOMER":"C1001","ODATE":"2026-04-01","AMOUNT":"100.00","STATUS":"OPEN"},"masked":[],"invalid":{}}
{"id":"O1","etag":"\"c200f66b7a008bbffb8daa6179af160f\"","fields":[[["C1001"]],[["20260401"]],[["100.00"]],[["OPEN"]]],"masked":[]}
```

The raw view is for a file that has no described fields (the default view of such a file is refused: `409 file.undescribed`, "Describe the
fields first, or ask for the raw view with ?view=raw.") and for a developer who wants the stored form. Writing in the raw view is a
developer's, and only on a file with no described fields; `masked` then lists positions. A value that is not a valid date, time or
datetime is shown exactly as it is stored in the raw view and as `null` with its text in `invalid` in the named one. A query literal
is read the same way, in either form (`WHERE ODATE >= "2026-04-09"` and `WHERE ODATE >= "20260409"` give the same rows), and a sort key,
an index and a comparison are on the digits.

### Unknown members, the id of a `POST`, and refused writes in the audit trail

**Every route that takes a JSON body refuses a top-level member it does not take**: `400 request.invalid` with `member` (its name) and
`pointer` (`/NAME`), and nothing is done. The members a route takes are the ones its request schema lists in `openapi.json`; a route
with no request schema takes no member at all (`{}` is fine). The settings routes name the setting (`422 settings.invalid`), and
`POST /mcp` answers in JSON-RPC form (an unknown member of the message, or of its `params`, is `-32600` / `-32602` with `data.member`).

`POST /dbs/{db}/files/{file}/records` with an **`id`** in the body makes the record under that id, as `PUT` does: `409
record.duplicate` when the record exists (it is never replaced), `422 record.bad_id` when the id breaks the id rule. Without an `id` the
next sequential one is used.

**A refused write leaves an entry.** Every refused attempt to write a record - a `403` on a `PUT`, an unknown member, a field the file or
the form does not have, a stale precondition, a batch refused whole (an item of a batch that goes on has its own), an app write, an
agent's `put_record`, a call or a job writing a file the person may not - is one entry in the database's audit trail
(`GET /dbs/{db}/audit`): `outcome` `denied` (a `403`) or `failed`, `file` and `id` of the record, `code` `write.refused`, and `params`
with `door` (`api`, `app`, `mcp`, `call`, `job`), `file`, `refusal` (the problem's code) and `status` (and `program` for a call or a job). The refused values are never in it.
Refused reads are not audited.

### ETags and optimistic concurrency

No lock is held between reading and saving. There is **one kind of ETag**: the keyed ETag of the record as the caller can see it (an
HMAC over what is shown, with a key of the database's own), so a change to what the caller cannot see does not change it. It comes in
the `ETag` header of every single-record answer and in each record's `etag` member, and a precondition is **always a header**:
`If-Match` or `If-None-Match`. (A body may not carry `etag`, `if_match` or `if_none_match`: `400 request.invalid`. Only a
`batch` item carries `if_match`, below.) A write says what it expects:

- **Create only:** `PUT` with `If-None-Match: *`. If the record exists the precondition has failed: `412 record.duplicate` (a create without that header, such as a batch row with `create: true`, answers `409 record.duplicate`).
- **Replace:** `PUT` with `If-Match: "<etag>"`. Without either header: `428 precondition.required`. With a stale one:
  `412 record.conflict`, and the answer holds `current` (the record as it is now, in the same shape) and its `etag`, so a client can
  merge. Both headers at once: `400 request.invalid`.
- **Change some fields:** `PATCH` with `If-Match`; a record that does not exist is `404 record.not_found`. A `PATCH` may also carry the
  parts of the record's same-key members ([below](#files-that-share-a-key-writing-a-set-in-one-transaction)).
- **Delete:** `If-Match` is required.
- **A body member the write does not know is refused**, never ignored: a `PUT`, `PATCH`, `POST` or batch item takes `id` and `fields`
  (a batch item also `op`, `file`, `if_match`, `if_none_match`; a `PATCH` also `same_key`), and any other top-level member - a misspelt
  `feilds`, say - is `400 request.invalid` naming it in the member `member`, with nothing written.

```
curl -s -i -X PUT -H "Authorization: Bearer $T" -H 'Content-Type: application/json' -H 'If-None-Match: *' \
     -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"}}' $B/dbs/main/files/CUSTOMERS/records/C1001
```

```
HTTP/1.1 201 Created
ETag: "97002d5ab85f1f6c20dfb57691249653"
{"id":"C1001","etag":"\"97002d5ab85f1f6c20dfb57691249653\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"},"masked":[],"invalid":{}}
```

```
curl -s -X PATCH -H "Authorization: Bearer $T" -H 'Content-Type: application/json' -H 'If-Match: "97002d5ab85f1f6c20dfb57691249653"' \
     -d '{"fields":{"STATE":"NY"}}' $B/dbs/main/files/CUSTOMERS/records/C1001
```

```
{"id":"C1001","etag":"\"193d30114e861d678815948b0ad8e737\"","fields":{"NAME":"Zürich Bikes","STATE":"NY","SINCE":"2026-01-15"},"masked":[],"invalid":{}}
```

The same `PATCH` with the old ETag answers:

```
{"type":"urn:webmv:problem:record.conflict","title":"Precondition Failed","status":412,"code":"record.conflict","detail":"The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record.","instance":"req_...","current":{"id":"C1001","etag":"\"193d30114e861d678815948b0ad8e737\"","fields":{"NAME":"Zürich Bikes","STATE":"NY","SINCE":"2026-01-15"},"masked":[],"invalid":{}},"etag":"\"193d30114e861d678815948b0ad8e737\""}
```

Repeating the create answers `412 record.duplicate` with the member `id`; a field name the catalog does not have answers
`422 field.unknown`:

```
{"type":"urn:webmv:problem:field.invalid","title":"Unprocessable Content","status":422,"code":"field.invalid","detail":"The value does not fit the type of the field. Send a value of that type.","instance":"req_...","field":"SINCE","expected":"date"}
```

### Files that share a key: writing a set in one transaction

Files that are a **same-key set** ([catalog.md](catalog.md)) hold one record each for the same key. `PATCH
/dbs/{db}/files/{file}/records/{id}` may carry a `same_key` member with a part for each member to change, named as the set names it
(`GET /dbs/{db}/catalog` lists them in `same_key_sets`):

```
curl -s -X PATCH -H "Authorization: Bearer $T" -H 'Content-Type: application/json' -H 'If-Match: "<etag of the customer>"' \
     -d '{"fields":{"NAME":"Ann B"},"same_key":{"CREDIT":{"fields":{"CEILING":"1200.00"},"etag":"<etag of the credit record>"},
                                                  "PREFS":{"fields":{"LANGUAGE":"fr"},"etag":"<etag of the preferences record>"}}}' \
     $B/dbs/main/files/CUSTOMERS/records/c1
```

- **One transaction.** The record and every part are written together, or none is. The answer is the record as a `PATCH` answers it, with
  a `same_key` member holding each part's record in the same shape (its `id`, `etag`, `fields`) and the main `ETag` header.
- **Each member has its own ETag**, checked as the main record's is: a part for a partner that exists, with no `etag`, is `428
  precondition.required`; a stale one is `412 record.conflict` (the member `member` names the part, and nothing was written anywhere).
- **Each member has its file's rights.** A part for a partner that exists needs the update right on its file, and the write is refused
  whole, `403 permission.denied` (reason `grant`, the member `member` naming the part), if the caller lacks it.
- **A part for a member that has no partner creates one** - only when the caller may create in that file - under the shared key as its
  id; a member that joins by a field holds the key in that field too (a different value is `422 field.invalid`). Send no `etag` for it
  (one that comes with a partner that is not there is `412 record.conflict`).
- A name that is not a member of one of the file's sets is `400 request.invalid`, naming it; a part takes `fields` and `etag` only.

### Batches: many writes in one request

`POST /dbs/{db}/batch` applies up to 1,000 writes and deletes. An item is `{"op": "put" | "patch" | "delete", "file", "id", "fields"?,
"if_match"?}`: a `put` with no `if_match` creates (a record that exists is `412 record.duplicate`), a `put` with `if_match` replaces the whole
record, a `patch` changes only the fields sent, a `delete` removes it; `if_match` is the record's ETag (the one place a precondition is a
member of a body, because there is no header per item). `/transaction`, which this replaces, answers `404 route.retired` naming `batch`.

```
{"items":[
  {"op":"put","file":"ORDERS","id":"O9","fields":{"CUSTOMER":"C1002","ODATE":"2026-06-01","AMOUNT":"10.00","STATUS":"OPEN"}},
  {"op":"patch","file":"ORDERS","id":"O2","fields":{"STATUS":"PAID"},"if_match":"\"deadbeef\""}
]}
```

**Atomic is the default** (`"atomic": true`): all or nothing, in one commit. The second item's precondition is stale, so the whole batch
is refused, **nothing** is applied (O9 does not exist afterwards), and the answer is that item's own status and problem, with a JSON
Pointer to it:

```
HTTP/1.1 412 Precondition Failed
{"type":"urn:webmv:problem:record.conflict", ... "current":{"id":"O2",...},"etag":"\"73fb...\"","pointer":"/items/1","index":1}
```

With good preconditions the answer is `200` with a result for each item - the status it would have answered alone (`201` created, `200`
replaced or changed, `204` deleted) and the record as the caller sees it (`null` for a delete):

```
{"results":[{"index":0,"ok":true,"status":201,"body":{"id":"O9","etag":"\"678727b4e623c3eb5b21f12f795481fe\",...}},{"index":1,"ok":true,"status":200,"body":{...}}]}
```

With `"atomic": false` every item is applied on its own and the answer is always `200`: an item that failed has `"ok": false`, its `status`
and its `problem` (with the same `pointer`), and the others stand. A token needs the scope of each item: `create` for a `put` that creates,
`update` for a `put` that replaces and a `patch`, `delete`; the rights are checked the same way. A batch takes an `Idempotency-Key`.

### Reading several, or part of, a record

- `POST /dbs/{db}/files/{file}/records/get` with `{"ids": [...], "fields"?: [...]}` (at most 1,000 ids) answers `{"items": [...], "missing": [...]}`:
  the records found, in the order asked, and the ids that are no record. The `read` scope is enough (it is a POST that only looks).
- `?fields=NAME,STATUS` on a record or a records list gives only those fields; the record's `etag` stays the whole record's, so it is still
  the `If-Match` to write with. A field that does not exist is `422 field.unknown`.
- `GET /dbs/{db}/files/{file}` is a file's description: `{"name", "fields": [{"name","type"}], "sensitive", "encrypted"}`.
- `?where=STATUS = "OPEN" AND AMOUNT > 100` on a records list (and on an export) keeps the records that satisfy a condition in the query
  language's words; a condition that does not read is a `query.*` problem.

### Idempotency-Key

A client that cannot tell whether a request arrived (a lost answer) can send it again safely: add an `Idempotency-Key: <a key of your own>`
header to any `POST` that is not read-only (a record, a batch, a deployment ...). The first answer is kept for 24 hours, for that
credential, and a repeat with the same key answers it again with `Idempotent-Replayed: true` without doing the work twice. The same key
with another body or route is `422 idempotency.mismatch`. The kept answers survive a restart. (A request that only reads takes no key, and neither does a POST that hands out or sets a credential - signing in, the second
factor, entering admin mode, setting the admin password, making a token: a replay would hand the same secret out again.)

### Locks

For programs that need a lock across requests: `POST /dbs/{db}/locks` with `{"file","id","mode":"shared|update|file","wait_seconds"}`
answers `{"lock":1,"file":"ORDERS","id":"O2","mode":"update"}`; `DELETE /dbs/{db}/locks/{lock}` releases it. The number is the
same for every session, and `GET /dbs/{db}/locks` (`?all=true` for an admin in admin mode; a developer sees their own without it) shows
each lock as `{"lock","file","id","mode","waiting","holder","session"}` in `items`. A lock belongs to the session or token and is
released when it ends. A second session asking for the same record waits `wait_seconds` (fractions allowed), then gets
`423 lock.timeout`. An administrator in admin mode may release any numbered lock of the database with the same `DELETE` (audited);
anyone else asking for a lock that is not theirs gets `404 lock.not_found`. A lock a write takes for itself has no number
(`lock: null` in the list) and ends with its commit. Locks live in memory; there are none after a restart. A `shared` lock needs the
read right and scope, an `update` lock the update right and scope, a `file` lock the developer role and the update right.

### Events

`GET /dbs/{db}/events` is a Server-Sent Events stream of changes you may read. A write made while it was open produced:

```
retry: 3000
: connected

id: 67
event: record
data: {"seq":67,"file":"ORDERS","id":"O4","action":"write","etag":"\"66dc9b1c642257d9034fadc5562e5c6f\"","at":"2026-11-23T18:12:23.081Z"}
```

`etag` is the keyed ETag of the record as the person on the stream sees it (`null` for a delete). Resume after a dropped connection
with the `Last-Event-ID` header (resume was not exercised in these runs).

### The change feed

`GET /dbs/{db}/changes?since=SEQ` lists the record changes you may read after the sequence number `SEQ` (exclusive), oldest first:

```
{"items":[{"seq":68,"file":"ORDERS","id":"O4","action":"write","etag":"\"66dc9b1c642257d9034fadc5562e5c6f\"","at":"2026-11-23T18:12:23.081Z"}],"next":null}
```

The feed is a list like every other: a page is `page_size` changes (100 as delivered, at most 1,000), `next` is the opaque cursor of the page
after it - send it back as **`cursor=`** - with a `Link: <...>; rel="next"` header, and `next` is `null` (and there is no `Link`) when there is no
further page. A caller that is up to date gets `{"items": [], "next": null}` and polls again with the last `seq` it read as `since`; with no
`since` the feed starts at the oldest change kept. `?file=NAME` keeps one file's changes (`404 file.not_found` for a file that does not exist),
on the live tail too. Bad input (`page_size`, `since`, `cursor`, `file`) is refused with `400` or `404` before the gap is looked at. The numbers
are those of the event stream's ids, so they rise but skip the entries that are not record changes. How far back the
feed reaches is the database setting `changes_keep` (a count, 1,000,000 as delivered, at least 10): a `since` older than that is
`410 changes.gap` - read the records again and start from the newest number. The same route with `Accept: text/event-stream` is the live
tail: one `record` event for each change, its `id` the sequence number, resumed with `Last-Event-ID` (or `since`); a gap is answered as a
problem before the stream starts.

## Long operations

A route that takes long (a job run, an index build - the catalog change `build_index` -, a bulk run, an audit verification, a deployment
and a promotion) answers as usual, waiting for the work. Ask for `Prefer: respond-async` and it answers at once, `202` with the operation
(and a `Location`):

```
HTTP/1.1 202 Accepted
Location: /api/v1/dbs/main/operations/6f2a...
{"id":"6f2a...","kind":"deploy","state":"queued","progress":{"done":0,"total":null},"created_at":"...","started_at":null,"finished_at":null}
```

`kind` is `job_run`, `index_build`, `bulk_run`, `audit_verify` or `deploy`. `GET /dbs/{db}/operations/{id}` shows it: `state` is `queued`,
`running`, `succeeded`, `failed` or `cancelled`; `progress.done` counts the work's own units (a bulk run's records, a deploy's programs) and
`total` is `null` while it is not known; once it finished it holds `result` (the answer the route would have given) or `problem`.
`GET /dbs/{db}/operations` lists the caller's operations, newest first, a page at a time like every list (a person with the user role is
refused). `POST /dbs/{db}/operations/{id}/cancel` cancels a queued or running one **and stops the work at its next safe point** (between the
records of a bulk run, the run of a job at once); what was already done stays, and the operation's `result` says how far it got. The scope it
needs is the one of the operation's own route, checked before anything about the operation's state; a finished one answers
`409 operation.finished`. An operation belongs to whoever started it - another person's is `404 operation.not_found`. A request that is
wrong in itself (a used bulk plan, a malformed body, a wrong role or scope) is refused at once with its own problem and is never accepted
as an operation. Finished operations are kept 7 days, across a restart; one that was running when the server stopped is `failed` with the
problem `operation.interrupted` (500) afterwards.

## Streamed exports

`GET /dbs/{db}/files/{file}/records` with `Accept: text/csv` or `Accept: application/x-ndjson` answers every record (or those of `?where=`,
`?prefix=`, cut to `?fields=`) as a chunked stream read from ONE snapshot, with no paging and `Vary: Accept`. NDJSON is one record a
line and ends with `{"end":"complete","count":N}`; CSV is a header row (`id` and the field names), a row a record and ends with the line
`#end,complete,N`. **A stream that stops without its closing line did not complete** - treat what was read as cut short. Any other `Accept`
the route cannot answer is `406`.

## Queries

`POST /dbs/{db}/query` with `sentence` (or `tree`), `params`, `format` (`json`, `csv`, `text`), `page_size`:

```
curl -s -X POST -H "Authorization: Bearer $T" -H 'Content-Type: application/json' \
     -d '{"sentence":"LIST ORDERS AMOUNT WHERE STATUS = :s AND AMOUNT > :min","params":{"s":"PAID","min":80}}' $B/dbs/main/query
```

```
{"columns":[{"name":"ID","heading":"ID","type":"text","many":false},{"name":"AMOUNT","heading":"AMOUNT","type":"number(2)","many":false}],"rows":[["O2","250.50"]],"row_count":1,"rows_held":1,"offset":0,"tree":{...},"plan":{"strategy":"scan"},"next":null}
```

A decimal is a string at its column's scale (`"250.50"`), an `integer` a number, a `boolean` `true` / `false`. The answer includes the
`tree`, the canonical JSON form of what you asked (described in [query-tree.md](query-tree.md); you may send a tree instead of a
sentence), and a `warnings` list when the query ran but probably is not what you meant. A large or sorted answer is **held** and
carries `result_id`, `expires_at` (when the hold ends) and `next`, a cursor, with a `Link` header to the next page:
`GET /dbs/{db}/results/{id}?cursor=NEXT&page_size=2` (`DELETE` drops it). `limit` there only caps how many rows the result serves in
all. One owner (a token, or a signed-in person without one, or an app session) keeps at most 6 held results per database: a 7th lets go
of one already read to its end, else the least recently used, and fetching that one answers `404 query.result_not_found`; run the query
again. `POST /dbs/{db}/query/explain` returns `{"plan":{...},"tree":{...}}` without running. Select lists
(`SELECT ... TO name`, then `USING name`) persist on the server between calls and are bounded: a person keeps 20 in a database (a 21st
lets go of the person's own least recently used), all of one person's together hold an eighth of `query_held_cells` and all lists
together half of it (past the person's share the person's own least recently used are let go; a list larger than the share alone is
`422 query.limit`; the server's cells or the lists' half being full is `503 server.busy` with a `Retry-After`), and `GET /system/usage`
`held.lists` counts the cells they hold. **`TO` needs the right to create**: a session, or a token with the `create` scope; a token
without it is `403 permission.denied` (reason `scope`), a request made through MCP is `403 permission.denied` (reason `role`), and an app,
a saved query, a bulk update, a table or a report refuses it with `400 query.select_to`; `POST /query/explain` of a sentence with `TO`
still answers. A name is 1 to 128 bytes, no control character, no space (`400 query.list_name`). `USING name` falls back to a list kept
in the database, and the answer then says `"from_kept": true`. `POST /dbs/{db}/results/{id}/save` keeps the list: it needs the `create`
scope, and answers `409 query.list_replaced` when the list was made again or let go since that answer (`404 query.list_missing` when it
is gone). `DELETE /dbs/{db}/results/{name}` drops the caller's in-memory list of that name (compared in lower case) and the kept one;
when it names a list in either store it asks for the `delete` scope, and refuses MCP, before anything is dropped - a refusal leaves the
held result and both lists in place. Parameters are
values, never text spliced into the sentence, so an injection attempt is only a value. Full language: [queries.md](queries.md).

**The sentence of a tree.** `POST /dbs/{db}/query/sentence` with `{"tree": {...}}` (or the tree itself) answers
`{"sentence": "LIST ORDERS AMOUNT WHERE STATUS = \"OPEN\" BY ... DESC AMOUNT"}`: the canonical sentence, from the engine's own renderer, in a
fixed order (verb, file, ids, `USING`, columns with their `TOTAL` / `PERCENT` prefixes and `AS` names, `WHERE`, `WHEN`, `BY`, `PER`,
`BREAK ON`, `NO DETAIL`, `NO ID`, `LIMIT`, `LIMIT`, `HEADING`, `FOOTING`, `TO [SAVE]`). Nothing is run and no name is looked up, so
the access is the query route's own (a user without raw reads is refused). A sentence is only ever returned when it **parses back to the
same tree**: a tree that is not a query is `400 query.tree`, and one with no faithful sentence (a field named like a keyword, an empty `=`
value, a number the lexer does not read) is `400 query.not_expressible` with the reason. The studio's report builder shows this sentence,
and builds none of its own.

### A saved query by name

`POST /dbs/{db}/queries/{name}/run` (developer; scope `read`) runs a saved query of the **live** deployment by its name, with typed
`params` (`{"params":{"status":"open"},"page_size":1000}`), its fixed condition (`where_fixed`) and the **caller's** rights - exactly the
rights of `POST /dbs/{db}/query`, so a field they may not read in clear shows `***`. The answer is that route's answer (typed columns, rows,
`row_count`, a held answer paged by `next` and `GET /dbs/{db}/results/{id}`; `format` is `json`, `csv` or `text`). A name the live deployment
does not have is `404 query.not_found`; a parameter the query does not declare is `400 query.unknown_param`, a required one left out is
`400 query.missing_param`. A person who only uses applications has no such door: their route is the app's
(`POST .../apps/{app}/queries/{query}/run`, below). The console's dashboards and its "Chart this result" panel use these two routes.

## The catalog

- `GET /dbs/{db}/catalog` - the catalog as JSON: a JSON Schema per file, fields, relationships and their reverse names, groups,
  indexes and the time zone, and `catalog_version`, the number of catalog changes made (the same number each change's answer reports).
  This is what to give an AI assistant to explain the data.
- `POST /dbs/{db}/catalog/changes` - one change, one audited transaction: `{"op":"define_field","file":"CUSTOMERS","name":"EMAIL","type":"text"}`
  answers `{"file":"CUSTOMERS","field":"EMAIL","id":4,"pos":4,"catalog_version":12,"affected_programs":[]}` (`pos` is optional: the next free
  position is taken; give one to choose). **`affected_programs`** is on every change's answer (`POST /dbs/{db}/files` and
  `PATCH /dbs/{db}/files/{file}` too), `[]` when nothing is affected: the programs of the LIVE deployment the change newly warned or held,
  each `{"name","code","line","held"}` (`held: true` - the program now stops with `sys.program.broken` - or `false`: a warning, the program
  runs) and a `message` only for a person who may read the file (everyone else sees the code and the line); a kept or candidate version's
  programs are not listed. See "What a catalog change does to the deployed programs" in the catalog chapter; the database setting
  `programs.on_catalog_break` (`hold` as delivered, or `run`) decides what a change that breaks a program does.
  Operations: `create_file`, `describe_file`, `define_field`,
  `alter_field`, `retype_field`, `index`, `build_index`, `set_natural` (`{"op":"set_natural","file":"PARTS","field":"CODE","natural":true}`:
  the text field's every order, and its index, compare digit runs by value - `file2` before `file10`; the index is rebuilt at once and the
  answer says `"rebuilt"`, or `"already":true` when nothing changes; `natural` is also a member of `define_field` and `alter_field`, and
  of each field in `GET /dbs/{db}/catalog`; a field that is not text is `422 catalog.natural_not_text`), `set_currency` (`{"op":"set_currency","file":"ORDERS","field":"TOTAL","currency":"USD"}`,
  or `"currency_field":"CUR"` to take each value's code from a text field of the same record - or of the same group row - and `null` to
  clear; setting one clears the other; display only, so it is never `catalog.breaks_live`; a currency field that does not qualify is
  `422 catalog.currency_field` naming the reason; `GET /dbs/{db}/catalog` carries `currency` / `currency_field` on the field's object,
  and the values in every answer stay canonical, `1234.50`), and for a developer who holds the admin role and is in
  admin mode `set_checked`, `drop_field`, `rename_id`, `timezone` (`{"op":"timezone","value":"Europe/Paris"}`: `UTC`, an offset, or a named zone),
  `set_sensitive` (`{"op":"set_sensitive","file":"ORDERS","sensitive":true}`: every read of the file is then audited) and
  `encrypt_fields` (`{"op":"encrypt_fields","file":"ORDERS","positions":[2,5]}`: the fields at those positions are encrypted; an
  encrypted field stays encrypted). Both are for an administrator in admin mode only (`403 permission.denied`, `reason: "admin_mode"`
  otherwise, with the member `op`), as is `PATCH /dbs/{db}/files/{file}`, which makes the same changes. Creating or configuring a file
  through the API is committed **at once**, as its own audited change; it is not part of an API transaction. `create_file` on a file
  that already holds records (written through the API, or imported) **adopts** it and answers `"adopted":true`; on a file that is
  already described it answers `409 catalog.exists`. **Use this, not `wmv catalog`, while the server runs:** the server owns the
  database, and the command-line tool is refused ([getting-started.md](getting-started.md)). There is no API route for
  `catalog verify-indexes`; run it with the server stopped. A developer's changes also make same-key sets
  ([catalog.md](catalog.md)): `{"op":"define_same_key","set":"CUST","members":[{"file":"CUSTOMERS"},{"file":"CUSTOMER_CREDIT","as":"CREDIT"},{"file":"CUSTOMER_PREFS","field":"CUST","as":"PREFS"}]}`
  (the update right on every member's file; a `field` that is not unique is `422 catalog.same_key_not_unique`, a member name that
  clashes `422 catalog.name_clash`, more members than the setting `same_key_members` allows `422 catalog.invalid`), `{"op":"drop_same_key","set"}`
  and `{"op":"drop_same_key_member","set","member"}` (`409 catalog.breaks_live` while something uses them). `GET /dbs/{db}/catalog` lists the
  sets as `same_key_sets: [{"name","members":[{"file","as","by"}]}]` (`by` is `"id"` or the joining field), and `GET /dbs/{db}/catalog/suggest`
  also offers `{"kind":"same_key","files":[A,B],"by":[...],"match_rate","samples","command"}`.
- `GET /dbs/{db}/catalog/suggest` - suggestions for describing a file from its data: `{"items":[...],"next","notes","applied"}`.
- `POST /dbs/{db}/check` with `{"kind":"catalog","file":"ORDERS"}` - `{"kind":"catalog","file":"ORDERS","records":4,"violations":0,"fields":[],"examples":[],"notes":[]}`.

## Projects, deployments and going live

A **project** is a directory of files; the files are the source of truth (put them in git):

```
programs/*.bas          BASIC programs (a .bas file anywhere in the directory is taken, named by its file name)
forms/*.form.json       forms:   "webmv": 1
apps/*.app.json         apps:    "webmv": 1
queries/*.query.json    saved queries: "webmv": 1
```

The **file name is the name** (lower-case letters, digits, `_` and `-`); a `"name"` inside a file is an error
(`format.name_in_file`). Every JSON file starts with `"webmv": "<kind>/1"`; a file with the key of before the rename, `"tfmd": 1`, is refused naming the fix (`"tfmd": 1` becomes `"webmv": 1`); an unknown version is refused naming the versions this
WebMV reads (`query/1`, `form/1`, `app/1`).

### Deploy makes a candidate; promote makes it live

`POST /dbs/{db}/deployments` (developer; scope `deploy`) with `{"programs":{"name":"source"},"files":{"forms/orders.form.json":"{...}", ...}}`
checks the **whole bundle** - the programs compiled, the JSON validated against its schema and cross-checked against the catalog and
the programs - and, only if everything checks, stores it as the next version, a **candidate**; the answer is `201` with a `Location`
header. Nothing changes for anyone else:

```
{"version":3,"state":"candidate","live":2,"digest":"...","programs":[...],"files":["forms/orders.form.json"],"forms":["orders"],
 "promote":{"method":"POST","path":"/api/v1/dbs/main/deployments/3/promote","note":"..."}}
```

If anything fails, **nothing is stored** and the answer (`422`, `deploy.compile_errors` for a program, `deploy.project_errors` for
a file) lists every diagnostic in `diagnostics`: `file`, `line`, `column`, `code`, `severity`, `message` and, where there is one, a `fix`; a diagnostic about a control of a form also has `control`, the control's id.

There is **one live version per database**, and every run uses it: API calls, jobs, computed fields (and, with the apps, every
app). `GET /dbs/{db}/deployments` lists the kept versions, newest first, in `items`, with `live`, `latest` and `keep` beside them; each
version has `version`, `state`, `live`, `created_at`, `by`, `programs`, `files`, `digest`, `promoted_at`, `promoted_by`:

| state | meaning |
|---|---|
| `live` | what every run uses |
| `candidate` | stored, newer than live, never live |
| `previous` | was live once |
| `superseded` | older than live, never promoted |

`GET /dbs/{db}/deployments/{version}` shows one version (its programs, files, the forms as frozen) and, with `?source=true`, every
source and file text - what `wmv project pull` writes. `POST /dbs/{db}/deployments/{version}/promote` makes that version live **atomically**:
a run that began earlier finishes on the version it began with, every run that begins afterwards uses the new one, and programs, jobs,
computed fields and apps switch together. It is an **admin's act** (admin mode, audited); a database setting `developers_promote`,
**off as delivered** and changeable only by an admin in admin mode, lets developers promote from a signed-in session. **An API token
never promotes.** The answer names what changes:

```
{"from":2,"to":3,"state":"live","changes":{"added":["form/orders"],"removed":[],"changed":["program/order_save","frozen/orders"],
 "apps":[{"app":"sales","change":"changed"}]}}
```

`apps` lists every app whose reach changes: a new or removed app, or one whose forms (as frozen), saved queries or handlers changed.
A version whose forms no longer fit the catalog (a field they use was removed since the deploy) is refused: `422 deployment.stale`,
with a `breaks` list. The answer, like `GET /dbs/{db}/deployments/{version}`, carries **`catalog_problems`** (always present, `[]` when
none): what the catalog says of that version's programs now, each `{"name","code","line","held"}` (and `message` for a person who may
read the file). A held program (a catalog change broke it; see the setting `programs.on_catalog_break`) is in this list and not in the
version's `programs`. A version that was never live is checked strictly - the catalog must fit its programs - but promoting one that
**was** live (a rollback) is never refused for what the catalog says now.

**Rollback is promoting an older kept version.** The live version and the last 10 others are kept (the system setting
`deployments_keep`, `PATCH /system/settings`, admin mode); older ones are deleted.

### Programs, calls and trust

- `GET /dbs/{db}/programs` lists the programs of the live version in `items`, each with `name`, `kind`, `api`, `runs_as`, `digest`,
  `bytes`, `params`, `signature` (for example `subroutine add(in A as number, in B as number, out TOTAL as number)`), `trusted` and
  `trust`. The source is not in the list unless `?source=true` (what `wmv project pull` asks for). A program a catalog change broke is
  listed too, as `{"name","code","line","held":true,"callable":false}` - never as callable, with no signature - and is not in the OpenAPI
  document.
- **`409 sys.program.broken`**: a held program does not run. `POST /dbs/{db}/call/{name}` of it answers 409 whose `code` is `sys.program.broken`, with
  `name` (the held program) and `diagnostic` (the BASIC code that holds it, such as `B0222`; never a message that quotes the source),
  and so does a call of an API subroutine that calls it - the same members, `name` and `diagnostic` of the held program, with the
  caller's own `program`, `line` and `stack`. Correct the program or the catalog and it is released with no deploy step.
- `GET /dbs/{db}/programs/{name}` is one program: `{"name","kind","signature","digest","trusted","runs_as","source","version"}`, and with
  `Accept: text/plain` the bare source.
- `POST /dbs/{db}/call/{name}` runs an API subroutine: `{"args":{"a":"2","b":"3.5"}}`, scope `run` and the run right. The answer is
  `{"out":{"TOTAL":5.5},"output":""}`. A request may carry its own limits: `time_seconds` (fractions allowed), `output_bytes`,
  `memory_bytes`, `call_depth`; a duration is always in seconds, and a millisecond member is a `400` naming `time_seconds`.
- **Trust.** A program that runs with **definer rights** (`RUNS AS`) or with **operating-system access** (`os`) runs only when an admin
  in admin mode has **trusted** that exact source, by its digest: `GET /dbs/{db}/trust` lists the trusts, `PUT /dbs/{db}/programs/{name}/trust`
  with `{"digest","definer":true,"os":["/srv/exports"]}` makes one (an `os` entry is a path, read only, or `{"path","change":true}` to
  allow changing it), `DELETE` withdraws it (`204`). A trust is shown as `{"name","digest","definer","os","os_change","trusted_by","trusted_at","current","compiles","problem"}`: the list holds every stored trust, and one whose program the live deployment could not compile (an old form the language now refuses) has `"compiles": false` and `problem` the first problem's code (`B0240`, ...; null when the program is not deployed at all), with its trust kept - it cannot run until `wmv basic convert` and a new deploy.
  **A withdrawn trust** takes effect at the next call whatever version is live: trusts are of a source digest, not of a version.
  (Trust is about programs. The word **approval** means only a person approving an AI agent's act, below.)

To try a candidate before it is live, a developer adds `?version=N` to `POST /dbs/{db}/call/NAME`, `GET /dbs/{db}/programs` or
`GET /dbs/{db}/openapi.json`: it runs as that developer, with the developer's own rights, and is never shown to users.

A database from before candidates existed keeps its deployment as **version 1, live**.

### The forms are frozen at deploy time

A form with neither `sections` nor `controls` is the **generated** form: every field the catalog has when it is deployed. At deploy each form is
resolved - the field list by stable catalog field id, each field's type and masking, the capabilities (`allow`), the row scope and the
rules - and **frozen** into the version, and into its digest. A field added to the catalog later is in no live form until a new version
is deployed and promoted.

**What a person is told of a form** (`GET /dbs/{db}/apps/{app}`, the `resolved` member of a menu entry) gives each field:

| Member | Means |
|---|---|
| `id` | the stable id, a string unique in the form: the catalog's field id for a field of the form's own file (`"2"`), and for a field reached through refs the ids of the refs followed and then the target's own (`"1.1"`; the target's id alone could equal an own field's). It survives renames; sections and groups name fields by it |
| `key`, `name`, `label`, `type`, `shape`, `widget`, `help`, `group` | as before |
| `path` | the names of the refs followed (`["CUSTOMER"]` for `customer.name`); empty for the form's own fields |
| `writable` | whether the server takes a write of this field from this caller, **whatever the record holds**: false for a hidden, masked, read only or computed field, one reached through a ref, any field of a form that creates and updates nothing, and any field of a file the caller may not change. (A rule that makes a field read only for some values is not static, so it is not in this: `rules` says so.) It is tested against the server's own refusal (`form.readonly`, `form.field_not_on_form`, and `permission.denied` with `reason: "grant"`), for every field of a generated and of an overridden form |
| `required` | the catalog's `required` for the field (as it was when the form was deployed) |
| `allowed` | the catalog's allowed values (empty: any); a page makes a select box of them |
| `readonly`, `hidden`, `masked` | as before |

`sections` is `[{title, fields: [id, ...]}]` and `groups` is `[{name, members: [id, ...]}]`: by id, never by position. A field the
caller may not read - one reached through a ref to a file they may not read - is **left out** of `fields` and of the sections and
groups, and nothing else moves.

**A catalog change that would break the live version is refused**: dropping or retyping (out of its family: text, number,
date, time, datetime, boolean, ref) a field that a live form or saved query uses, or changing a group a live form shows. The
answer is `409 catalog.breaks_live` with a `breaks` list naming what breaks, and nothing changes. The way out: deploy and promote a
version that no longer uses the field, then make the change.

### The file formats

Their JSON Schemas (draft 2020-12) need no sign-in: `GET /api/v1/schemas/query-1.json`, `form-1.json`, `app-1.json`, `report-1.json`, `dashboard-1.json`, `file-1.json` and `fragment-1.json`, and
`wmv schema DIR` writes the same files for your editor. They are generated from the same description the validator uses, so
they cannot differ from it.

- **`query/1`**: `title`, a `sentence` or a `tree` (not both), `params` (`name`, `type`, `required`, `label`), `where_fixed`.
  `SELECT ... TO` is refused in a saved query.
- **`form/1`**: `file`; `allow` (`["read"]` by default; `create`, `update`, `delete` are opt-in and need `read`); `where` (a fixed
  row scope with `:me` and `:today`); `list` (`columns`, `sort`, `filters`, each a form field); `sections` (fields by name, or
  `{"ref":"customer.name"}` through ref fields, read only; `label`, `widget`, `help`, `hidden`, `readonly`); `defaults`; `rules`;
  `handlers` (`load`, `save`: API subroutines with the parameters `(record AS JSON, result AS JSON OUT)`, each by name, or as
  `{"program": NAME, "heavy": true}` when it needs more than the light memory limit of 32 MiB: it then takes one heavy slot and has the
  full memory of a run). **A group is shown whole or read only**: a writable group lists all its columns.
  **`controls`** (instead of `sections`; a form has one or the other, `form.sections_and_controls`) is an ordered list of controls, each
  `{"id", "kind", "bind"?, "label"?, "help"?, "props"?, "anchor"?, "action"?, "count"?, "use"?, "controls"?}`. Every form written with
  `sections`, and the generated form, deploys and answers exactly as before: the members below are added only to a form of controls.
  - `id`: stable, unique in the form, `[a-z][a-z0-9_]*`, at most 60 bytes (`form.duplicate_id`).
  - `kind`: `field` (bound), `section`, `tabs` (holds `tab` controls only: `form.tabs_children`, `form.tab_outside`), `tab`, `columns`
    (`"count"`: 2 to 4, 2 when left out; its children fill the columns in order), `table` (bound to a group), `lookup` and `list_lookup`
    (valid to write, refused at deploy with `form.kind_not_built`: round W2d), `button`, `text` (static words: its `label`; `form.text_needs_label`), `computed` (an unbound
    display, empty until events are built), and `fragment` (see below). A `section`, `tabs`, `tab` or `columns` holds its children in a
    nested `controls`; any other kind holding `controls` is `form.controls_not_here`.
  - `bind`: `{"field": NAME}` (a field of the form's file), `{"ref": "customer.name"}` (read only, through refs), `{"group": NAME}` (the
    group, whole; each column is a field of the form). A `field`, `lookup`, `list_lookup` or `table` control needs a bind
    (`form.bind_missing`); no other kind has one (`form.bind_not_allowed`); `widget`, `readonly` and `hidden` go in `props`. Valid to write,
    refused at deploy with `form.bind_not_built` and the round that builds them: `{"same_key": ...}` (catalog round C-SK), `{"children":
    REVERSE_NAME}` and `{"param": NAME}` (round W2d).
  - `anchor`: `{"phone": "full" | "hide", "tablet": 1-4, "desktop": 1-4, "grow": true}`, on a grid of four columns. Without an anchor a
    control is full width at every width (the stacking of any other form); a phone stacks every control (`hide` takes it off a phone
    altogether, out of the keyboard order too); `tablet` and `desktop` say how many of the four columns it takes (`desktop` is the tablet's
    when left out); `grow` takes the rest of its row. The page's keyboard order is the list's order.
  - `button`: needs a built-in `"action"`: `save` (the form must allow `create` or `update`), `new` (`create`), `delete` (`delete`),
    `cancel`, `next`, `previous`; one the form's `allow` does not permit is `form.button_not_allowed`, a button with none
    `form.button_no_action`. A button that runs an event comes with the events.
  - `events` (of a control or of the form) and `rights` are accepted by the schema and refused at deploy: `form.event_not_built` (round
    W2c) and `form.rights_not_built` (round W7).
  - **Fragments** (`fragments/NAME.fragment.json`, schema `fragment-1.json`: `{"webmv": 1, "title"?, "controls": [...]}`): a reusable list
    of controls. A form places one with `{"id", "kind": "fragment", "use": NAME}`; the deploy replaces the placement by the fragment's
    controls, in place, so the controls of the fragment are the form's own (ids and fields must stay unique:
    `form.duplicate_id`, `form.duplicate_field`). **A fragment may be placed more than once** in a form: the first placement keeps the
    fragment's ids, and every later placement's control ids are prefixed with the placement's own id and `__` (`ship__street` for a
    control `street` of a fragment placed as `ship`), so the ids stay unique; if the prefixed id is taken by another control the check
    refuses it as `form.duplicate_id`, naming it. A field still belongs to one control, so a fragment of bound fields placed twice
    is refused as `form.duplicate_field` - repeat fragments of words, buttons and tables the form's file does not show twice. A
    diagnostic about a control carries its id as a `control` member (the resolved id, prefixed or not). A fragment holds no fragment (`fragment.nested`); `form.unknown_fragment` names the
    fragments there are. A fragment names fields of the file of the form that places it, so its fields are checked there.

  The `resolved` form (above) of a form of controls has, besides every member it always had (`fields` and `sections` hold the fields the
  controls show, in the controls' order, in one untitled section), **`controls`**: the controls in depth-first order, each
  `{"id", "kind", "depth", "parent": id or null, "label"?, "help"?, "props"?, "anchor"?, "action"?, "count"?, "bind"?, "fragment"?}`; a bind
  is by the stable field ids of the answer's `fields`: `{"field": "2"}`, `{"ref": "1.1"}`, `{"group": "LINES", "fields": ["6", "7"]}`;
  a placed fragment's controls carry `"fragment": NAME`. A control whose fields the caller may not read is left out.
- **`fragment/1`**: see `controls` above.
- **`app/1`**: `title`, `menu` (`label` and a `form`, a `query`, a `report` or a `dashboard` of the project). The audience is not in the file: an admin chooses it.
- **`dashboard/1`** (`dashboards/NAME.dashboard.json`, schema `dashboard-1.json`): `title`; `params` (as a query's: `name`, `type`,
  `required`, `label`, and a `default`); `tiles` (1 to 24), each `{"title", "query": NAME, "params"?, one of "chart" | "figure" | "table",
  "width"?: 1-4, "height"?: 1-4}`; `refresh_seconds` (60 to 86,400; the page draws the tiles again that often, never when left out). A
  tile **always shows the answer of a saved query** of the project (it never fetches anything else); its `params` give the query's
  parameters a value, or the text `:name` to take the dashboard's own value of that name. The tile is
  - a **chart** - the one chart definition used everywhere: `{"chart": bar | line | area | pie | scatter | heatmap | gauge | funnel |
    treemap, "title"?, "x": COLUMN, "y": [COLUMN...], "series_by"?: COLUMN, "stacked"?, "horizontal"?, "x_label"?, "y_label"?,
    "show_values"?}`; the columns are **names of the query answer's columns**. A pie, gauge, funnel and treemap draw the first `y`
    (a gauge's second `y`, when given, is its top; a heat map's `series_by` is its other axis);
  - a **figure** - `{"column", "aggregate": count | sum | mean | min | max, "format"?: money | number | percent}`: one number;
  - a **table** - `{"columns"?: [...], "rows"?: N}` (the first 10 rows when left out).

  The check (`wmv project check`, the deploy) refuses with a code naming what is wrong: `dashboard.unknown_query`,
  `dashboard.unknown_column`, `dashboard.unknown_param`, `dashboard.missing_param`, `app.unknown_dashboard`, and - the same codes a report's
  chart element gives - `chart.not_number` (a `y` or a figure that is no number; the `x` of a scatter chart that is no number or date) and
  `chart.many` (a column that holds several values per record). A chart draws **at most 5,000 points** (the rows of the answer times its
  `y` columns; the `wmv limits` row `chart.points`): past it the console refuses the chart, naming the limit and "group the query (PER
  ...)", never drawing part of the answer. A date `x` is an axis of time. In an app, `{"label": ..., "dashboard": NAME}` shows it; every
  tile runs through **the app's route** with the person's rights, so they see only what the app lets them (the audience check covers the
  tiles' queries).

A **rule** is `{"when": "...", "then": "show|hide|require|readonly", "fields": [...]}`. The `when` is a small language over the form's own
single-valued fields and constants: `=` `<>` `<` `>` `<=` `>=`, `IN ('a','b')`, `IS EMPTY` / `IS NOT EMPTY`, `AND` `OR` `NOT`,
parentheses; text in quotes, numbers, `TRUE`, `FALSE`. Numbers compare as numbers (exactly), dates and datetimes as their ISO text, an empty
value equals only an empty value. When rules conflict, **`require` beats `hide`** (a required field is shown) and **`readonly` beats
`update`**. The server evaluates rules in Rust and the browser with the same table of operators; one corpus of cases is run through both.

### The project explorer: the tree, and where a field is used

Two read-only routes, for a developer of the database, answer about the **live version** (what the people of the database use now):

- **`GET /dbs/{db}/project/tree`** (`getProjectTree`; the MCP tool `get_project_tree`): `{"db", "version", "nodes": [...]}`. The nodes are
  ten groups, always in this order and always there - `files`, `forms`, `reports`, `queries`, `dashboards`, `programs`, `apps`, `jobs`,
  `diagrams`, `fragments` - each with its members in `children`: a **file** (only the files the caller may read) has its `field`, `ref`
  (with `target`) and `index` nodes; a **form** its `control` nodes (nested as the controls are; the fields of a form written with
  sections, as controls of type `field`); a **report** its `band` nodes (`report_header`, `page_header`, `break N FIELD header`, `detail`,
  `nested GROUP`, `page_footer`, `report_footer`) each with its `element` nodes; a **dashboard** its `tile` nodes; an **app** its `menu`
  nodes; a **program** says its `routine` kind (subroutine or function) and has a `routine` child for each routine its source declares,
whose `open` is the program at that routine (`...&routine=NAME`); a **job** its `program`. Every node is
  `{"kind", "name", "open", ...}`, and `open` is the studio page that opens it (`#/db/main/f/ORDERS`, `#/db/main/reports/NAME`,
  `#/db/main/apps/APP/f/FORM`), or, for what has no page of its own yet, the Project page with the node named
  (`#/db/main/project?node=program/NAME`).
- **`GET /dbs/{db}/project/uses?field=FILE.FIELD`** (`getProjectUses`; the MCP tool `get_project_uses`): the usual `{"items", "next"}`
  (with `field` and `version`), each item `{"kind", "name", "open", "via"?}` with `kind` one of `form` (a control or section that shows the
  field, also through a ref; the form's row scope and rules), `query`, `report`, `dashboard` (the columns its tiles name), `program` (a
  program whose source names both the file and the field) and `formula` (a `formulas/FILE.bas` block, or a computed field of the
  catalog, that reads it). `404 file.not_found`, `422 field.unknown`, `400` for a `field` not written `FILE.FIELD`; **a developer whose
  grant does not reach the file** asks and is refused: `403 permission.denied`, `reason: "grant"`.

- **`POST /dbs/{db}/project/diff`** (`diffProject`; the MCP tool `diff_project`, read only): what a change would do to the forms,
  before it is deployed. The body is `{"files": {PATH: TEXT}}` - the same paths and texts as a deployment's `files` - and the answer is
  exactly `{"files": {PATH: {"added": [id], "removed": [id], "changed": [id]}}}`, the ids of the **controls** (strings) compared with the
  **live** version's file of that path: a file the live version does not have is all `added`; a file that says what the live one says (the
  members in another order too) has three empty lists; a fragment is compared by the ids of its controls; a control that has another
  parent, or another place among the controls both versions keep under one parent, is `changed` (never a remove plus an add), and a
  container whose own members changed is `changed` too; a form still written with `sections` is compared by its field names. Files
  that hold no controls (a query, an app) answer three empty lists. `files` that is not an object of paths and texts, a path that is
  no project file, or a text that is not JSON: `400 request.invalid`. Nothing is stored and nothing is checked.

The studio's **form designer** (`#/db/DB/project?node=form/NAME`, from the Project page) is made of these routes: it reads the live
version (`GET /deployments/{live}?source=true`), checks the working copy with `POST /check` (a bundle with `"resolve": true` answers
also `forms`: the forms of the bundle as an app's answer would describe them to you - the `resolved` of a menu entry - which the preview draws), shows `POST /project/diff` and saves with
`POST /deployments`. See [the studio](studio.md#the-form-designer).

The studio's **Project** page (`#/db/DB/project`, the first button of a database's page) draws the tree: Up and Down move through it,
Right opens a branch and goes into it, Left closes it and goes up, Enter opens the editor of the node, U asks where a field is used.

### Checking

**One route checks everything: `POST /dbs/{db}/check`**, and the member `kind` says what is checked (a missing or unknown `kind` is
`400 request.invalid` with the member `field: "kind"`):

| `kind` | Body (besides `kind`) | Answers |
|---|---|---|
| `project` | a bundle (`programs`, `files`) or one file (`{"file":"forms/orders.form.json","text":"..."}`) - the deploy's checks and nothing stored; a bundle with `"resolve": true` also answers `forms` (the bundle's forms as an app's answer would describe them to the caller: the `resolved` of a menu entry) | `{"kind":"project","ok":false,"errors":2,"warnings":0,"diagnostics":[...]}` |
| `basic` | `{"source":"...","seq":N}` - the diagnostics of one program's text, for an editor as the person types. `seq` comes back unchanged; an answer is cached by the hash of the source (`"cached":true`); the text is at most 1 MB (`413 basic.too_large`); the route has its own rate limit (`429 rate.limited`) | `{"kind":"basic","seq":3,"cached":false,"diagnostics":[...]}` |
| `catalog` | `{"file":"ORDERS"}` | the catalog check above |
| `report` | `{"report": {...} or "<json text>", "queries": {...}?}` - see [Reports](#reports) | `{"kind":"report","ok":..., "problems":[...]}` |

`wmv project check DIR [--db DB] --format json` does the project check from the command line (exit status 1 on an error; without `--db` the catalog
checks are skipped, and a warning says so).

`GET /api/v1/basic/reference.json` (no sign-in) is the compiler's machine-readable reference: statements, functions, operators,
reserved words and every diagnostic code, for a tokenizer and completion.

On the command line: `wmv project deploy DIR --db DB` stores a candidate and prints how to promote it; `wmv deployment promote V --db DB` makes a version
live (local administration, root or the `wmv` user, no admin mode); `wmv project deploy DIR --db DB --promote` does both at once
(local administration only); `wmv project pull DIR` --db DB writes the **live** version back as `programs/`, `forms/`, `apps/`, `queries/`.

## Publishing and the app routes

An **app** is a user's only door to code and data. It is off as delivered: an admin in admin mode sets `apps_enabled` for the database
(`PATCH /dbs/{db}/settings`), then chooses who sees each app: `PUT /dbs/{db}/apps/{app}/audience` with `{"roles":["user"],"people":["ann"]}`.
`GET .../audience` shows first exactly what the app reaches - each form, its file, fields (writable, masked, through which refs), capabilities,
handlers with `RUNS AS` and the programs they CALL (followed through the version's sources) - and the answer to the `PUT` repeats it.
The grants of every member of the audience are checked: a form file or a saved query that a member could not read or run refuses the
audience (`422 audience.denied` with a `problems` list). Changes take effect at once on the live version and are audited. An app the caller may
not see is `404 app.not_found`; while `apps_paused` is on every app route is `503 app.paused`; while `apps_enabled` is off, opening an
app is `403 permission.denied` with `reason: "gate"` and `gate: "apps_enabled"` (the list of apps is empty).

The routes (any role in the database; what they show is the app's business, and the caller's grants narrow what a form allows). A form's
record is **the same shape as a file's** (`id`, `etag`, `fields` by name, `masked`, `invalid`), over the form's fields only:

| Route | Does |
|---|---|
| `GET /dbs/{db}/apps`, `GET .../apps/{app}` | the apps the caller may use; the resolved menu with each form as frozen (fields, capabilities, sections, rules) |
| `GET .../forms/{form}/records?q=&sort=&filter.FIELD=&page_size=&cursor=` | the form's records inside its row scope; only the form's fields, masked as the caller sees them, each with its keyed `etag`. `q`, `sort`, filters touch only **visible, unmasked form fields**: anything else is `400 form.field_not_on_form` |
| `GET .../records/{id}` | one record (out of scope: 404); a `load` handler's output, filtered to the form's visible fields, comes as `loaded`. It carries `saved_at` (RFC 3339 UTC) and `saved_by` (the person, never a token's name): the newest successful write of the record in the database's audit trail, looking back over the last 50,000 entries; `null` for both when the trail no longer shows one. They are not part of the ETag. The answer to a write carries them too |
| `PUT .../records/{id}` | create (`If-None-Match: *`, if the form allows `create`; `412 record.duplicate` when it exists) or **replace** (`If-Match` with the keyed ETag, if it allows `update`): a form field not sent becomes empty; fields the form does not show or may not change are kept |
| `PATCH .../records/{id}` | change only the fields sent (`If-Match` required, `428` without; `404 record.not_found` when the record does not exist) |
| `DELETE .../records/{id}` | if the form allows `delete`; `If-Match` required |
| `POST .../forms/{form}/records/batch` | `{"atomic":true,"records":[{"id","fields","if_match"} or {"id","fields","create":true}]}`, up to 1000, one transaction (nothing written if one fails) or `"atomic":false` one by one with a result each; the answer is `{"atomic","results":[...]}`; a row changes only the fields it names, like a `PATCH` |
| `GET .../forms/{form}/lookup/{field}?q=` | a `ref` field's lookup: at most 20 ids with the target's title field only, under the caller's read grant on the target |
| `POST .../queries/{query}/run` | a saved query with typed `params` (and its `where_fixed`) under the caller's grants; `?format=csv`; a large answer is held under a result id bound to the session, paged by `GET .../results/{id}?cursor=&page_size=` |
| `GET .../apps/{app}` menu entry `{"label", "dashboard": NAME}` | a dashboard of the project: the entry carries its `title`, `params`, `tiles` and `refresh_seconds`; each tile's saved query is run at `POST .../queries/{query}/run` above, which accepts a query that a dashboard of the app's menu names as well as one the menu lists |
| `GET .../reports/{name}`, `POST .../reports/{name}/run` | a report **the app lists** (a menu entry `{"label", "report": NAME, "scope_form": FORM?}`): its parameters, and a run under the caller's grants - see [Reports](#reports) |
| `POST .../forms/{form}/table` and the routes under `.../table/` | the **table source contract** (below): sorted, filtered pages with an exact or honestly capped count, held results, cursors, seek, distinct values, totals and break rows, the person's layout and saved views |

On a write, a field the form does not show - not on it, hidden, or hidden by a rule - sent at all is **refused** (`400 form.field_not_on_form`),
never quietly ignored (the same in a batch); a readonly one changed is `422 form.readonly` (the rule reads the STORED record); a group
is written whole (`422 form.group_partial`); `require` rules are checked after the write (`422 form.required`); a record that would be
outside the row scope is refused before anything is written (`422 form.out_of_scope`); a masked or encrypted field the person may not
change is `403 permission.denied` with `reason: "field"`; a form that does not allow the act is `403` with `reason: "grant"`. The `save`
handler runs INSIDE the write's transaction, so a refusal (`422 handler.refused`, its `refuse` text) or a fault (`500 handler.fault`, a
generic message naming the request id, the problem's `instance`; detail in the server log under that `request_id`) leaves nothing written - by the form or by the handler. It runs BEFORE the
write and may return `{field key: value}` for the form's writable fields; those values are re-validated exactly like the person's own
(`400 form.field_not_on_form`, `422 form.readonly`, `field.invalid` naming `field`, `form.group_partial`, `form.required`,
`form.out_of_scope`, a checked rule `409 integrity.violation`), the error naming `"source":"save handler"` where it applies. See
basic.md "What a handler may do and say". A token on these routes needs the scope of the act (`create`, `update`, `delete`).

The **row scope** (`where`, with `:me` and `:today`) is enforced on every read, write and delete by id. **ETags on these routes are keyed**
too, over what the form shows: a change to a field the form does not show does not change it, and the file route's ETag of the same
record is not the form's. Handlers get **server-built input** (the stored record as the caller sees it with the validated writable
fields - never the client's object).

### The table source contract (a form's list)

The studio's table control reads a form's list through these routes, all under `/dbs/{db}/apps/{app}/forms/{form}/table` (any role in the
database; the app's audience, the form's row scope and its visible fields apply exactly as on the records route). The server does all
the sorting, filtering and counting; a client that sorts or totals locally is wrong.

**`POST .../table`** - one page. The body (every member optional):

| Member | Means |
|---|---|
| `sort` | up to 4 keys `[{"field","desc","natural"}]`; `natural` (boolean, default false) compares the digit runs of a text column by value (`file2` before `file10`; a column of a `natural` field does so with no flag; another type is `422 query.natural_not_text`); the record id breaks ties, so a page boundary never splits or repeats a tie |
| `filters` | up to 24, one per column: `{"field","op":"equals","value"}`, `"range"` with `from` and / or `to` (inclusive), `"contains"` / `"starts_with"` with `value` (a `%` or `_` is a character), `"empty"`, `"not_empty"`, `"in"` with `values` (up to 200). `contains` and `starts_with` apply to `text` and `ref` fields, `range` to every type but `boolean` (`422 table.op_not_allowed` otherwise) |
| `q` | the search text, over the form's visible text fields |
| `page_size` | rows in the page, 1 to 500 (default 50); the old `limit` is refused |
| `offset`, `held` | a page of a **held result** by offset (below) |
| `cursor`, `direction` | the page after (`next`, the default) or before (`prev`) the row a cursor stands on |
| `seek` | `{"value"}`: go to the first row at or after that value of the **first sort key** (a seek needs a sort); in a held result the answer's `offset` is where that row is |
| `ids` | fetch these rows by id (1 to 1000) to reload changed rows: `items` and `missing` (gone, or outside the row scope) |
| `anchor` | with a `held` id that expired: read the list again and land on this record (below) |
| `cap` | a lower count cap for this request (never above the `table_count_cap` setting) |
| `hold` | `false`: do not keep a held result |
| `totals` | `[{"field","fn"}]` with `fn` one of `count`, `sum`, `mean`, `min`, `max` (`sum` and `mean` need a number field) |
| `break` | a field, which must be the first sort key: break rows |

**Only visible, unmasked, unencrypted fields of the form** can be sorted by, filtered by, totalled or listed by value. A field not on the
form, hidden, or masked is `400 form.field_not_on_form`; an encrypted one is `422 table.field_encrypted`; a multivalued one cannot be sorted
or listed by value (`422 table.not_sortable`; it can be filtered). The same checks run when a view is saved.

The answer: `items` (the records, as on the records route, each with its keyed `etag`), `mode`, `count`, `offset`, `next` and `prev`
(cursors, or `null`), `held`, `reanchored`, `changed`, `totals` and `breaks` (`null` when not asked).

- **`count`** is `{"kind":"exact","value":n,"cap"}` up to the cap (the `table_count_cap` setting, 100,000 as delivered), within the row
  scope and the visible fields; `{"kind":"capped","value":null,"cap"}` above it ("more than `cap`"); or `{"kind":"unknown"}` when the engine
  would not count. It is never a guess. A request that follows a cursor does not count again and carries no `count`.
- **`mode`** is `snapshot` when the count is exact: the sorted list is **held** for the session (`held.id`, `held.expires_at`) and any page
  is reached by `offset` - a true scroll bar. Above the cap it is `keyset`: nothing is held, pages follow by `cursor`, `offset` is refused
  (`422 table.offset_unavailable`) and a client jumps with `seek`. The same happens, with an exact count, when the server's held cells
  (`query_held_cells`, shared by every held table and held query result) have no room for the list: it is not held (`held` is `null`),
  nobody else's held list is dropped for it, and it pages by `cursor`. A session keeps at most 6 held lists; a seventh lets go of its
  own oldest.
- **A cursor** is opaque: the sort values and the id of a row, with a MAC, bound to the person, the form's version and the exact sort,
  filters and search. A cursor that was changed, belongs to another person, or is used with another sort or filter is
  `400 table.cursor_invalid`. Paging by cursor is the same order the held result has, ties included (a test walks both).
- **Held results** live 15 minutes after their last use, at most 6 per session (the oldest goes first); another person's or an expired id is
  `404 table.held_gone`. With the focused row's id as `anchor` and the old `held` id, an expired result is read again and the answer lands on
  that row (`reanchored: {id, offset}`), so a table never loses the person's place. `GET .../table/held/{held}?cursor=&page_size=` reads a
  page of one (`{"items","next","offset","count","changed"}`), and `DELETE` on the same address releases it.
- **`changed`** is true when a row of the page was removed or left the row scope since the list was held: the client says "the list changed -
  refresh" and never renumbers silently.
- **`totals`** are `{"count","withheld","min_count","values":[{"field","fn","value","withheld"}]}` over the whole filtered list, computed by the
  engine. **A total over fewer rows than the `table_min_count` setting (5 as delivered) is withheld from users** (`withheld: true`, values
  `null`, the count too), so a total is no small-count oracle; a developer or an admin sees them. **`breaks`** are the groups of the first sort
  key in its order: `{"key","empty","count","ordinal","withheld","totals"}`, `ordinal` being the group's first row number; a withheld group hides its
  count and the ordinals of every group after it. At most 1000 groups (`422 table.too_many_breaks`).

**`POST .../table/distinct`** `{"field","filters","q","page_size"}` - the distinct values of one column with their counts ("pick from values"), inside
the row scope and the given filters, as `items`; `page_size` (a cap on how many values are looked at, not a page) default 100, largest 1000; `capped` says
there are more, `too_many` that the engine stopped.

**The person's layout** - `GET`, `PUT` and `DELETE .../table/layout`: `{"columns":[field keys],"widths":{key: 48 to 1200},"frozen":0 to 5}` for
this person and this form (`422 table.layout_invalid` for a field the form does not show). **Saved views** - `GET .../table/views` (the app's and
the person's own, and `can_save_for_app`), `PUT .../table/views/{name}` `{"title","scope":"person"|"app","sort","filters","q","columns"}`, `DELETE`
(with `?scope=app` for the app's). A name is `a-z`, `0-9`, `-`, `_`; at most 50 of each kind. Saving a view **for the app** is a developer's
(`403 permission.denied`, `reason: "role"`) and is audited; a person's own are theirs alone.

## Jobs

A job runs a deployed program in the server, by hand or on a schedule, as the person who last defined it, with that person's grants as they
stand when it runs ([scheduler.md](scheduler.md) has the schedule forms and the rules). Developer role; the token scope is `run`.

| Route | Does |
|---|---|
| `POST /dbs/{db}/jobs` | defines a job: `{"id","program","args"?,"schedule"?,"time_seconds"?,"output_bytes"?,"missed"?,"retries"?,"retry_wait_seconds"?}`. `schedule` is a line of text (`"weekdays 06:30"`, `"every 15 minutes between 08:00 and 09:00"`, `"once 2027-01-05 09:00"`) or `{"every_seconds":N}` / `{"daily":"HH:MM"}`; absent, the job runs only on demand. `time_seconds` is the time limit of a run (fractions allowed, above 0; 300 if left out). `missed` is `"skip"` (default) or `"run once"`; `retries` 0 to 10 (default 0); `retry_wait_seconds` 1 to 86400 (default 60, doubling). A bad schedule, a `once` already past, or `missed` / `retries` on a job with no schedule is `422 job.invalid` and nothing is saved. A job whose owner cannot start it is `409 job.cannot_run`. Answers `201` with the job |
| `GET .../jobs`, `GET .../jobs/{id}` | the jobs (`items`), or one |
| `PATCH .../jobs/{id}` | changes a job (`POST .../jobs` of an id that exists is `409 job.exists`): the members sent replace the stored ones, the others stay (the schedule and the failure rules are read again together); the job then runs as the person who changed it, and a retry in progress is dropped. `404 job.not_found` for an id that does not exist |
| `GET .../jobs/{id}/next?count=&from=` | the next run times of the job's schedule: `count` 1 to 100 (default 5), `from` an RFC 3339 instant (default now); strictly after it. `{"items":[{"at":"2026-11-30T05:30:00.000Z","local":"2026-11-30 06:30"}],"next":null,"job","schedule_text","timezone"}`: `at` is UTC, `local` the database zone's `YYYY-MM-DD HH:MM` |
| `POST .../jobs/{id}/run` | runs it now as its owner, waits, answers the run with its output. A run by hand is never retried |
| `GET .../jobs/{id}/runs?page_size=&cursor=` | the recorded runs, newest first, each with its output |
| `DELETE .../jobs/{id}` | cancels the schedule and any run in progress; the recorded runs stay |

A job reads back with its stored members and: `schedule_text` (the schedule in words), `policy` (`{"missed","retries","retry_wait_seconds","attempt"}`;
`attempt` is how many retries of the failure now being retried have been made, 0 when none is), `timezone`, `next_runs` (the next five times of the
schedule, `[{"at","local"}]`), `running`, `created_at`, `last_run_at` and `next_at` - when it will start, which is a retry's time while a retry is waiting.

A run record has `status` `ok`, `error`, `timeout` (stopped at its time limit, error code `sys.limit.time`) or `skipped`; `started_at` and `finished_at`;
`attempt` (1 the scheduled run, 2 the first retry, ...; 0 for a skip); and `trigger`: `schedule`, `schedule (missed)` (a run once after the server was down) or
`manual by NAME`. A skipped time is a run record with `status` `skipped`, actor `scheduler`, and the reason in `error.code`: `job.skipped.overlap`
(the previous run was still going) or `job.skipped.missed` (the server was down and the job says skip); its `was_due_at` says which time it was. Every run, skip and retry is audited.

A job made through an API token or an app's authorization carries `made_by`: `{"kind": "token", "id": "ID"}` or `{"kind": "oauth", "client": "ID", "grant": "ID"}` (absent for a job made in a session). The job runs only while that door is open.
When the door is gone for good (the token is revoked, expired or removed, the app's authorization ended or its client was removed, the owner is gone) the next scheduled time records one run with
`status` `error` and `error.code` `job.token_gone`, and the job is **suspended**: `suspended: true`, no next time, and no further run is tried; that is ONE audit entry, naming `job.token_gone`. A run by hand of such a
job is `409 job.cannot_run` with `reason` `job.token_gone`; changing the job (`PATCH`) as a person with a session makes it a job of that session and clears the mark.
When the cause can come back (the owner's `api` flag is off, the database's `api_enabled` is off, the app's client is disabled) every scheduled time is recorded as a run with `status` `skipped` and `error.code`
`job.skipped.door_off`; `error.params.cause` says which: `person_api`, `db_api` or `oauth_client`. The audit gets one entry for each change of cause, not one for each skipped time. A run by hand is `409 job.cannot_run`
with `reason` `job.door_off`. The run history keeps the newest runs as it always did, skipped ones included.

## Reports

A report lays a query's answer out ([reports.md](reports.md)). It always runs **as the caller**, through the same checks as a query: a file the
caller may not read is `403 permission.denied` with `reason: "grant"`, a field they may not read in clear shows `***`, and a read of a sensitive file is audited.

| Route | Role | Does |
|---|---|---|
| `GET /dbs/{db}/reports` | developer | the reports of the live deployment: `name`, `title`, and the `params` each asks for |
| `GET .../reports/{name}` | developer | one report: its `file` (the `report/1` object as deployed) and its `params` (its own and its saved query's: `name`, `type`, `label`, `required`, `default`) |
| `POST .../reports/{name}/run` | developer | runs it: `{"params":{name: value},"format":"html"\|"text"\|"csv"\|"pdf","width":N,"lines":N,"locale":"de-CH"}`. `locale` (a BCP 47 tag of at most 35 letters, digits and hyphens that WebMV has a table for: a tag of another form is `422 report.invalid`, a well-formed one with no table `422 locale.unknown` naming the nearest tags) writes the report in it unless the definition has its own; without it a signed-in person's own browser session follows their locale (`GET /system/session/access` says which as `report_locale`) and every other caller the system's `formats.locale`. A parameter is typed by its declaration (`422 report.invalid` names it); `width` and `lines` are for `text` (columns, default 100; lines per page). `pdf` answers the report as a PDF file ([below](#the-answer-and-the-pdf)). Scope `read` |
| `POST .../reports/{name}/print` | developer | runs it as above and prints its PDF on a server printer: `{"printer": NAME, "copies": N, "duplex": bool, "params": {...}}` ([printing](#printing-a-report-on-a-server-printer)). Scope `create` |
| `POST /dbs/{db}/check` with `{"kind":"report", "report": {...} or "<json text>", "queries": {name: {...}}?}` | developer | checks the report as a deploy would, against the catalog and the live deployment's saved queries (the body's replace them by name), stores nothing: `{"kind":"report","ok", "problems":[{"code","at","where","message","fix","warning"}]}`. Scope `read` |
| `GET .../files/{file}/report?format=&width=&lines=` | developer | the generated list report of a file (`404 file.not_found` for an unknown one); `format=pdf` too |
| `GET .../apps/{app}/reports/{name}` | any role | a report the app lists: its `label`, `scope_form` and `params` |
| `POST .../apps/{app}/reports/{name}/run` | any role | runs it as the caller; the body is the same as above (`format: "pdf"` too) |
| `POST .../apps/{app}/reports/{name}/print` | any role | runs it as the caller (the same grants, row scope and masking) and prints its PDF on a server printer; the body is as for the developer's print. Scope `create` |
| `GET /dbs/{db}/printers` | any role | the printers reports may be printed on in this database, by the name people use: `{"enabled": bool, "items": [{"name"}]}` (`enabled: false`, no printer: printing is off, as delivered) |
| `GET .../printers/{printer}/jobs/{job}` | any role | what a print job is doing: `{"printer","job","state","detail","finished"}`; `state` is `queued`, `printing`, `done` or `failed`, `detail` adds the printer's own reason |
| `GET /dbs/{db}/admin/printers` | admin, in admin mode | the list an elevated admin keeps, with the CUPS queue of each: `{"enabled", "items": [{"queue","name"}]}` |
| `PUT /dbs/{db}/admin/printers` | admin, in admin mode | replaces the list: `{"printers": [{"queue": "Office_Laser", "name": "office"}]}`; an empty list turns printing off. It is the database setting `report_printers` (the same as `wmv report printers` and `PATCH .../settings`) and an audited change with the old and the new value |

**A user reaches a report only through an app.** The app's menu lists it: `{"label": "My orders", "report": "orders", "scope_form": "mine"}` (an entry
has exactly one of `form`, `query` or `report`; `scope_form` goes with `report`). The app routes' rules apply first: the app is published to the caller
(`apps_enabled`, the audience), not paused, at the live version - anything else is `404 app.not_found`; a report the app does not list is
`404 report.not_found`, whatever the deployment holds. Then:

- **With a `scope_form`** (a form of the same app, also in its menu, on the file the report reads - `422 report.form_file` otherwise), the form's
  row scope (`where`, with `:me` and `:today`) is added to the report's query with `and`: the report shows only the records the form would, and
  a parameter cannot widen it. The caller needs the read right on the form's file.
- **Without one** there is no row scope: the report shows what its query returns to the caller, so the caller must be able to read every file the
  query reads (`403 permission.denied`, `reason: "grant"` otherwise), and masked fields are masked. The deploy check does not know who will run it; an administrator
  decides who is in the audience.

### The answer and the PDF

**The answer** is the document itself: `text/html; charset=utf-8` (one self-contained page, no script, every value escaped), `text/csv; charset=utf-8`,
`text/plain; charset=utf-8` or `application/pdf`. It carries `X-Report-Records` (the number of records) and, when there is something the person should
know (a masked column, a query `LIMIT` that cut the data), `X-Report-Notes`. A report answer in html, csv or text sets its own `Content-Security-Policy`:
`default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'` - the page's style, and
nothing else; no script can run in it, and it cannot be framed.

**`format: "pdf"`** (on the developer's run, the app's run and `GET .../files/{file}/report?format=pdf`) answers the same laid-out document on pages:
`Content-Type: application/pdf`, `Content-Disposition: inline; filename="NAME.pdf"` (the report's name, or the file's lower-cased name for a generated
report), `X-Report-Records` and `X-Report-Pages`. It is the same run as the other formats - the same grants, the same row scope of a `scope_form`, the same
masking (a masked value is `***` in the file; the secret is not in it in any form) and the same audit - and the bytes are the same every time for the same
data and fonts: the file holds no date and no random value, and its content, font and ToUnicode streams are deflated (`/Filter /FlateDecode`). The fonts
are those installed on the machine (`fonts-noto-core`); a font that stood in for another is a note in `X-Report-Notes`; with no usable font at all the
answer is `500 server.internal`, whose detail says the PDF could not be made.

### Printing a report on a server printer

`POST .../reports/{name}/print` (a developer) and `POST .../apps/{app}/reports/{name}/print` (a person through an app that lists the report, under the same
rule as its run) run the report and send its PDF to **CUPS on the server's own loopback** (`localhost:631`; no driver, no `lp`, never another machine). The
body is `{"printer": "office", "copies": 1, "duplex": false, "params": {...}}`; `printer` is a display name (or a queue name) from the list an elevated admin
keeps (`PUT /dbs/{db}/admin/printers`). The list is empty as delivered: until a printer is named the answer is `409 report.printing_off`; a name that is not on
it is `404 report.no_printer`. The request is checked against what the queue offers before anything is sent (`422 report.invalid`: not accepting jobs,
no PDF, too many copies, no two-sided mode); CUPS or the printer failing is `502 report.print_failed`. The answer is the job:
`{"printer","job","pages","copies","two_sided","state","detail","notes"}`, and `GET /dbs/{db}/printers/{printer}/jobs/{job}` asks again later. **Every print is
audited**, whatever its outcome: an entry of the database's audit trail (action `read`, record id `print REPORT on PRINTER`) with the report, the printer, its
queue, the pages, the copies and the job number - never the content - and, for a refused one, outcome `failed` with the reason. (`WMV_CUPS=127.0.0.1:PORT`
in the server's environment points it at another loopback port, as a test with a pretend CUPS does; any other address is refused.)

## Bulk update

For developers and for admins in admin mode, never users; the right and the scope are `update`. `POST /dbs/{db}/bulk/plan` with `{"file","where","set":[{"field","value"}]}`
(constant values only, in stored, single-valued, unencrypted fields) answers the counts, a masked before / after sample, a **plan token**
- MAC'd, and bound to the caller, the database, the file, `where`, `set`, the digest of the selection (every id with the ETag as you see it) and 15
minutes - and `expires_at`. The digest (`selection_digest`) is bound to the selection **as you see it**: it is a keyed value over each record as your
rights show it, so it does not move when a field you may not read changes (an encrypted field you may not decrypt), it moves when something you can see changes, and
it can not be worked out from a record's stored bytes. Two people whose views of a record differ get different digests, and a plan run by another person
who holds the right may meet `409 bulk.selection_changed` when their views differ. `POST /dbs/{db}/bulk/{plan}/run` refuses a changed selection (`409 bulk.selection_changed`) and a token that was changed
(`422 bulk.bad_plan`), expired (`410 bulk.plan_expired`) or is another caller's (`403 permission.denied`, `reason: "role"`), and a plan that was run
already (`409 bulk.plan_used`: a plan is single-use, even after its undo); each record is written under its lock with the ETag as you saw it when planned (a record that changed meanwhile, as you see it, is
a *conflict*, listed; a change to a field you may not read is no conflict and is kept: the run writes onto the record as it is now). A run never seals an encrypted field
again and never refuses a record for an encrypted field it does not set, whether or not you may decrypt it. Triggers and `checked` rules fire (a record they refuse is listed in `rejected`, each `{id, code, detail}`). The before-images are kept
**encrypted in the database** as the undo record `{undo}` for `bulk_undo_days` (system setting, 7; the answer says `undo_expires_at`). `POST /dbs/{db}/bulk/{id}/undo`, by the
person who ran it or an admin in admin mode only, puts back the fields the run set in each record whose set fields still hold what the run left (every other field
is left as it is now) and lists the rest as `conflicts`; an undoer who may not read a set field is told only that a record changed since the run. At most
`bulk_max_records` (100,000) records; every plan, run and undo is audited with its counts.

**A plan of rows (a paste).** Instead of `where` and `set`, `POST /dbs/{db}/bulk/plan` takes
`{"file", "rows": [{"id", "fields": {"NAME": value, ...}, "if_match"}]}`: one entry per record, each with its own constant values (up to
1000 rows and `bulk_max_records`; a row names a record once: `422 bulk.duplicate_row`; each row is checked as `set` is, a value goes through the same type check as a
record write, and a refusal names the row with the member `index`). `if_match` is optional: the keyed ETag the person saw. The plan reads each record when it is made and answers,
besides the counts and the sample, `"mode": "rows"` and `conflicts: [{id, reason}]` for each row it will leave out: `changed` (its
version is not the `if_match`) or `missing`. It is planned, MAC'd, single-use, run and undone exactly like any plan: the same token
rules (the caller, the database, 15 minutes, `409 bulk.plan_used`, `422 bulk.bad_plan`, `410 bulk.plan_expired`),
each record written with the ETag as you saw it when planned (one that changed, as you see it, between the plan and the run is a *conflict* of the run, listed,
and the others are written), triggers and `checked` rules fire, the before-images are kept encrypted, and undo is the same route. The rows
are kept **sealed in the database** under a random id until the plan expires, so a thousand rows are not carried in the token; the token
binds that id and the digest of the rows (a keyed value that includes the random id, so two plans of the same rows have different digests). The studio's sheet makes ONE such plan for a paste, however many different values it holds.

## An agent's writes: approvals

An AI agent's `put_record`, `delete_record`, `deploy_candidate` and `call_subroutine` ([agents.md](agents.md)) make **approvals**,
which a person decides here. (An approval is only this: a person approving an agent's act. What lets a program use definer rights or
`os` is a **trust**, above.) These routes belong to one database and take a signed-in person's cookie session only (a token, whatever its scopes,
is refused with `403 permission.denied`, `reason: "role"`; state-changing requests need the session's `X-CSRF-Token`).

- `GET /dbs/{db}/approvals[?state=pending|approved|done|failed|rejected|expired&page_size=&cursor=]` - the caller's own in that database,
  newest first, as `{"items": [...], "next": null, "now_at": "..."}` (`now_at` is the server's clock, for working out the time left). Each is
  `{id, state, tool, db, person, token, client, client_verified: false, request: {method, path, body_digest}, description,
  description_code, description_params, created_at, expires_at, decided_by, decided_at, result}`. `description` is plain text built by the server from the actual parameters
  (render it as text, never as markup); `client` is the client's own words and unverified.
- `GET /dbs/{db}/approvals/{id}` - one. Its person; an admin in admin mode may read any in that database. Anyone else: `404 approval.not_found`.
- `POST /dbs/{db}/approvals/{id}/approve` - makes the stored request once, as the person, through the router, with the ETag captured when the
  agent asked. The answer is `200` with the approval: `state: "done"` and its `result` (`{status, body}` of the request), or `"failed"`
  with the request's own problem (for example `status: 412`, `code: record.conflict`: nothing was written). Refused: `404` not
  found or not the caller's, `403 permission.denied` (`reason: "role"`) for an admin who is not its person, `409 approval.not_pending` (decided already: a second approve
  never runs it twice), `410 approval.expired`, `422 approval.tampered` (the stored request does not match its MAC; nothing ran, the
  approval is `failed`), `409 approval.token_gone` (the agent's token was revoked, expired or lost the scope), `409 approval.ai_off`.
- `POST /dbs/{db}/approvals/{id}/reject` - nothing is done. The person, or an admin in admin mode.
- `POST /dbs/{db}/approvals/batch` with `{"action": "approve" | "reject", "ids": [...]}` (1 to 100) - each item checked and decided on its own;
  the answer lists `{id, ok, approval}` or `{id, ok: false, status, code, detail}` per id.

An approval expires 15 minutes after it was made. The person's event stream (`GET /dbs/{db}/events`) carries an `approval` event when one
is made or changes state: `{"seq","id","state","at"}` (told to that person only, with nothing of what it says). An approved request
is made without the right to decrypt, without `os` and without admin mode, even for a person who holds them.

## Operations

An admin in admin mode: `GET /system/sessions` (`items`, each `{id, user, kind, client, created_at, last_seen_at, admin_mode, expires_at, locks}`;
`expires_at` is the end of the session's admin mode), `DELETE /system/sessions/{id}` (ends a session, releasing its locks; audited);
`GET /dbs/{db}/locks?all=true` (a developer sees their own locks without `all`) and `DELETE /dbs/{db}/locks/{lock}` for any lock (audited; see
[Locks](#locks)). The event stream (`GET /dbs/{db}/events`) also carries `deploy`, `promote`, `job` and `bulk` events to developers.

## Users, grants, audit

Admins, in admin mode: `GET`/`POST /system/users` (`"role":"admin"` gives the admin role; `"admin": true` still works, but not both),
`PATCH /system/users/{name}` (lock, unlock, new one-time password, AI on/off, `"api":true|false`, `"owner":"PERSON"` (a service user's),
`"role":"admin"|"none"`, `"reset_admin_password":true`, `"reset_totp":true` which forgets the person's second factor so that they
enrol a new one at the next sign-in, and ends their sessions), `DELETE /system/users/{name}` (deactivates; the record stays so audit entries
still resolve), `PUT /system/users/{name}/grants/{db}` with `{"role","files","decrypt","os"}`, for example
`{"role":"developer","files":{"PATIENTS":["read","update"]},"decrypt":{"PATIENTS":["DX"]}}` (`role` is `developer` or `user`; `files` names a file
and the rights `read`, `create`, `update`, `delete`, `run` the person keeps on it; `decrypt` names encrypted **fields by name**; a right of the first release's
spelling is refused with `422 right.retired`, naming the new ones), and `DELETE` for a grant. The answer to the `PUT` is the grant in the same shape.
A person's record (`GET /system/users`) carries what the studio's People page shows: `state` (`active`, `locked`, `must-change-password`,
`removed`), `role` (`admin` or `none`), `unlocks_at` (when a lock that failed sign-ins put on them ends, `null` if none), `created_at`,
`last_signin_at` (`null` for never), `totp_enrolled`, `admin_password_set`, `ai`, `api`, `kind` (`person` or `service`), `owner` (the owning
person of a service user, else `null`), `language`, `locale` and `grants`.

**Service users.** `POST /system/users` with `{"name","service":true,"owner":"PERSON","display"}` makes a user for an integration: no
password (one in the request is `422`), no admin role, no second factor, and **no sign-in, ever** (`POST /system/session` answers it
`401 auth.invalid_credentials` whatever the password, and the refusal is an audit entry under its own name). It holds tokens only
(`POST /system/tokens` by an admin in admin mode with `"user":"NAME"`; the same scopes, up to 730 days), with its own grants
(`PUT /system/users/{name}/grants/{db}`); it needs `"api":true` like anyone, and its requests are audited as `token <id> (NAME)`. The owner
is an ordinary, active person (`422` otherwise). **When the owner is locked or removed, the service user is disabled with them**
(`state` `locked`; its tokens stay and answer `403 permission.denied` with `reason: "gate"`, `gate: "api"`) unless it was handed over first:
`PATCH /system/users/{name}` with `{"owner":"OTHER"}`, which may come with `"locked":false` in the same request to enable one that was
disabled (unlocking is refused, `422`, while its owner is locked or removed). `GET /system/users` lists service users with their kind.
`GET /dbs/{db}/grant-targets` (an admin in admin mode, even for a database they hold no grant in)
answers `{"db","items":[{"name","encrypted":["DX"]}],"next":null}`: the files and the encrypted fields (by name; `F<n>` for a field the catalog
does not name) a grant may narrow or decrypt. `GET /system/session/access` (any signed-in person, in a browser session,
never a token) is the person's own standing, read only: `{"user","display","role","admin_password_set","totp_enrolled","elevated",
"expires_at","ai","api","kind","language","locale","last_signin_at","databases":[{"name","role","files","narrowing","decrypt","os","users_read_raw","apps_enabled","ai_enabled","api_enabled"}]}`,
one entry for each database they hold a grant in; it is what the My access page says in words.
`GET /dbs/{db}/audit?file=&id=&user=&from=&to=&page_size=&cursor=` returns who read or changed a record, in `items` (newest after the cursor, each
`{seq, at, actor, client, session, file, id, fields, action, outcome, ...}`; a write shows its `after` and `before` as the journal holds them, by field
name, encrypted fields masked); `GET /system/audit` holds sign-ins, failures, lock-outs, grant changes and admin mode, the same way.
`GET /dbs/{db}/audit/verify` and `GET /system/audit/verify`
check the audit chain and commit archive now and answer
`{"ok":true,"entries":60,"head":"6b7e...","archive_frames":21,"verified_at":"2026-11-23T18:20:00.000Z"}` (note the head and keep it elsewhere). A broken chain
answers `409 audit.broken` with the members `database` and `why`. A database whose chain is
already broken is refused when the server starts (`wmv serve: database main: ... the transaction archive ends at frame 47 but the
audit journal anchored frame 48`) ([security.md](security.md)).
`GET`/`PATCH /system/settings` and `GET`/`PATCH /dbs/{db}/settings` are the settings an admin may change - see **Settings** below.
`GET /locales` (any signed-in person or token; public data) answers `{"locales":[{"tag","name","currency"}]}`: every locale WebMV
formats in, from Unicode CLDR - CLDR's available locales and its default-content tags (`en` and `en-US` both) - with the English name and the currency of its region
(`null` when the region has none, as `es-419`); `wmv locales` prints the same. The system's own is the setting `formats.locale`
(`en-US` as delivered): a refused tag is `settings.invalid` naming it, and an accepted change answers with `"warnings":
[{"code":"formats.locale_changes_programs","detail":...}]` because it changes how every program formats and parses; a tag that no longer resolves
after an update starts the server in `en-US` and the health list (`GET /system/health`) carries `formats.locale_unknown`.
`GET /system/limits` (any signed-in person or token; values only) answers `{"items":[{"id","area","name","bounds","value","unit","bounded_by","source",
"changeable","at_limit","note","proof"}],"next":null}`: every limit of the system, from the registry that the code enforces (the whole table unless
`page_size` or `cursor` is sent); `wmv limits --format json` prints the same
and [limits.md](limits.md) is the page made from it.
`POST /dbs/{db}/breakglass` (`{"file","field","reason","minutes"}`, `field` the encrypted field's name) takes temporary `decrypt` on one field, always
audited, and only while the session stays in admin mode; the answer is `{"expires_at"}`. See [security.md](security.md). Anyone else, and every token, is refused
(`403 permission.denied`, `reason: "role"`; `reason: "admin_mode"` for an admin out of admin mode).

**The AI helper** ([ai-helper.md](ai-helper.md)): an admin in admin mode configures it with `GET /system/ai/providers`, `PUT`/`DELETE
/system/ai/providers/{provider}`, `GET`/`PATCH /system/ai/limits`, `GET`/`PUT`/`DELETE /system/ai/standing` and, per database, `GET`/`PATCH
/dbs/{db}/ai/settings` and `GET`/`PUT`/`DELETE /dbs/{db}/ai/standing`. A provider's key is never returned (`key: {"set":true,"last4":"1234"}`),
the providers list is `{"items","next","limits"}`, and a standing text is readable only here. A person uses `GET /dbs/{db}/ai` (availability and reasons), `POST /dbs/{db}/ai/ask`
(`{question}` -> a query tree and its sentence, never run), `POST /dbs/{db}/ai/explain` and `POST /dbs/{db}/ai/basic` (a draft checked
by `basic check`, never saved); each takes `"preview": true`. Refusals: `403 permission.denied` with `reason: "gate"` (`gate: "ai_enabled"`, the
database's switch, or `"ai"`, the person's) or `reason: "sensitive"` (a sensitive database with a provider outside this machine),
`409 ai.not_available` (the member `why` says `ai.no_provider` or `ai.no_key`), `429 ai.limit` with `Retry-After` and the member `limit` naming
`tokens_per_day`, `request_bytes`, `reply_bytes`, `timeout_seconds` or `max_answer_tokens`, `502 ai.provider_*`.

Local administration on the server (root, or the `wmv` user, over the administration socket) stays outside all this and needs no admin
mode: `wmv user role NAME admin|none`, `wmv user admin-password-reset NAME`, `wmv user role NAME developer --db DB|user`, `wmv user role NAME developer --db DB|user`.

## Language, codes and params

A person's interface language and locale are preferences stored with them: `PATCH /system/session/preferences` `{"language","locale"}`
(BCP 47-style tags such as `fr` or `fr-CA`; `null` or `""` clears one, and the studio then follows the browser). Any role, a signed-in
browser session only. `GET /system/session` and `GET /system/session/access` return `language` and `locale` (null: follow the browser). Setting them
is an audit entry (`preferences.changed`).

Texts the server writes for people also come as data, so the studio can word them in the person's language. The English text stays
(for logs and for clients that are not the studio):

- an approval has `description` (English) and `description_code` + `description_params` (`approval.put_record`, `approval.delete_record`,
  `approval.deploy_candidate`, `approval.call_subroutine`; null on an approval made before codes existed);
- an audit entry has `detail` (English) and, when it was written as data, `code` + `params`; an older entry has only `detail`;
- a note in an answer has `note` and `note_code` + `note_params`;
- a problem's `detail` is the English text of its code (`GET /api/v1/problems`), and the console's catalog holds the same text under
  `problem.<code>`.

The interface catalogs are served at `/console/i18n/en.json` (built in), `/console/i18n/index.json` (the languages on offer) and
`/console/i18n/<lang>.json`; an operator adds a language by naming a directory of `<lang>.json` files with `wmv serve --i18n-dir DIR`
(a file that is not a catalog - valid JSON with `meta.lang` and `messages` - is ignored).

## Limits and headers

Every answer carries `X-Request-Id` and `Cache-Control: no-store` - except the studio's vendored bundles at `/vendor/*` (checksummed files that never change
under a name), which carry `Cache-Control: public, max-age=31536000, immutable` - and `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
`X-Frame-Options: DENY`, and a `Content-Security-Policy` (seen on `/health`). A list that has a further page also carries `Link: <URL>; rel="next"`. By design, request headers are limited to 32 KB and bodies
to 64 MB and slow clients time out (the project's own server tests cover this; these runs did not). Every request is logged as one JSON line with the route, status, milliseconds, client, user and the same `request_id` the problem's `instance` carries.

## Settings

Every setting of WebMV is one row of **one table in code, the registry** (the `settings` crate): its name, its scope, its type, the value it
is delivered with, the values it may take, which direction is **tighter**, whether an audit entry may show its value, and what it means.
The studio's Settings page (`GET /system/settings/registry`), the API below (and its OpenAPI schemas), `wmv settings` and this table are all made
from it, so they cannot disagree. A setting is of the **system** (kept in the system database) or of a **database** (kept IN that
database, so the switches travel with it in a backup and vanish with it); both keep only the values that differ from the delivered
ones, and **setting the delivered value removes the override**. A duration is always in **seconds** and its name ends in `_seconds`.

<!-- settings-table:begin -->
| Setting | Scope | Type | Delivered | Allowed | Tighter | What it is |
|---|---|---|---|---|---|---|
| `elevate_window_seconds` | system | seconds | `900` | 1 to 86400 | lower | How long admin mode lasts once it is entered. |
| `password_min_length` | system | count (characters) | `12` | 12 to 64 (8 under learning on this computer or a local network) | higher | The fewest characters a new password may have (it may not be the person's name either). |
| `lockout_failures` | system | count (failures) | `5` | 3 to 5 | lower | Failed sign-ins in a row that lock the person out (the same count for entering admin mode). |
| `lockout_seconds` | system | seconds | `900` | 900 to 86400 (60 under learning on this computer) | higher | How long a lock-out lasts, after sign-in failures or admin-mode failures. |
| `session_idle_seconds` | system | seconds | `900` | 1 to 604800 | lower | How long a signed-in session may be idle before it ends. |
| `session_absolute_seconds` | system | seconds | `43200` | 1 to 2592000 | lower | The longest a session lasts, however busy it is. |
| `http_max_body` | system | bytes | `67108864` | 1024 to 4294967296 | lower | The largest request body the server accepts. |
| `deployments_keep` | system | count (versions) | `10` | 1 to 1000 | lower | How many deployment versions are kept besides the live one. |
| `bulk_undo_days` | system | count (days) | `7` | 1 to 365 | lower | How many days the undo record of a bulk change is kept. |
| `bulk_max_records` | system | count (records) | `100000` | 1 to 10000000 | lower | The most records one bulk change may select. |
| `table_count_cap` | system | count (records) | `100000` | 100 to 1000000 | neither | How many records a table counts exactly before it says "more than". |
| `table_min_count` | system | count (rows) | `5` | 1 to 1000 | higher | The fewest rows a total may cover before a user is shown it. |
| `group_notice_rows` | system | count (rows) | `500` | 1 to 10000000 | lower | Rows of a group inside one record above which the data health says it is large (a notice). |
| `group_notice_bytes` | system | bytes | `262144` | 1024 to 4294967296 | lower | Bytes of a group inside one record above which the data health says it is large (a notice). |
| `group_warning_rows` | system | count (rows) | `5000` | 1 to 10000000 | lower | Rows of a group inside one record above which the data health warns that it will be slow to change and will collide. |
| `group_warning_bytes` | system | bytes | `1048576` | 1024 to 4294967296 | lower | Bytes of a group inside one record above which the data health warns that it will be slow to change and will collide. |
| `group_serious_share` | system | count (percent) | `25` | 1 to 100 | lower | The share of the record size limit one group may take before the data health calls it serious. |
| `health_sample` | system | count (records) | `10000` | 100 to 10000000 | neither | How many records the data health reads of one file: a larger file is read by an even sample of this many. |
| `health_window_days` | system | count (days) | `30` | 1 to 365 | neither | How many days of the audit journal the data health reads to find a group that only grows and to count stale writes. |
| `same_key_members` | system | count (files) | `16` | 2 to 64 | lower | The most files one same-key set may join (their records correspond one to one). |
| `ai_tokens_per_day` | system | count (tokens) | `100000` | 1 to 1000000000 | lower | The tokens one person may use of the AI helper in a day. |
| `ai_request_bytes` | system | bytes | `65536` | 1024 to 4194304 | lower | The most the AI helper sends to a provider in one request. |
| `ai_reply_bytes` | system | bytes | `65536` | 1024 to 4194304 | lower | The most the AI helper reads back from a provider in one reply. |
| `ai_timeout_seconds` | system | seconds | `30` | 1 to 300 | lower | How long the AI helper waits for a provider. |
| `ai_max_answer_tokens` | system | count (tokens) | `1024` | 16 to 32768 | lower | The longest answer the AI helper asks a provider for. |
| `ai_check_rounds` | system | count (calls) | `3` | 1 to 6 | lower | The most model calls one BASIC draft or query makes while it is being checked. |
| `ai_egress_base` | system | text | `http://127.0.0.1:8180` | a plain http address on this machine, such as http://127.0.0.1:8180 | neither | The loopback listener an https AI provider is reached through. |
| `public_url` | system | text | (none) | https://HOST or https://HOST:PORT with no path (plain http only to 127.0.0.1, [::1] or localhost), or empty for none | neither | The address people reach WebMV at (https://HOST[:PORT], no path): the issuer of signing in for apps, and the base of every address WebMV puts in its metadata, redirects and pages. |
| `oauth_enabled` | system | boolean | `false` | true or false | off | Signing in for apps (OAuth) is on. Opening it: Apps, add-ins and AI agents registered by an administrator may send a person to WebMV's own sign-in page and receive a token for the database and the rights the person agrees to. |
| `oauth_access_seconds` | system | seconds | `3600` | 300 to 86400 | lower | How long an app's access token lasts (its refresh token gets a new one). |
| `oauth_refresh_idle_seconds` | system | seconds | `604800` | 1 to 604800 | lower | How long an app may go without refreshing before it must ask the person again (it may only be lowered). |
| `oauth_authorization_max_seconds` | system | seconds | `2592000` | 1 to 7776000 | lower | The longest an app's sign-in lasts from the person's consent (90 days at most; a device sign-in lasts 7 days at most). |
| `oauth_recent_signin_seconds` | system | seconds | `3600` | 1 to 3600 | lower | How recent a person's sign-in must be before they may agree to more than read access for an app (it may only be lowered). |
| `oauth_device_code_seconds` | system | seconds | `600` | 1 to 600 | lower | How long a device's sign-in code may be entered (it may only be lowered). |
| `oauth_device_pending_max` | system | count (codes) | `1000` | 1 to 1000 | lower | The most device sign-in codes one client may have waiting (it may only be lowered). |
| `backup_enabled` | system | boolean | `true` | true or false | neither | The nightly backup runs (on as delivered: a backup protects and opens nothing). |
| `backup_drill_enabled` | system | boolean | `true` | true or false | neither | The weekly restore drill runs (on as delivered: a drill only reads, and proves the backups can be restored). |
| `backup_time` | system | text | `03:30` | a time of day as HH:MM, 00:00 to 23:59, in the server's time zone | neither | The time of day of the nightly backup, in the server's time zone (03:30 as delivered: 02:30 falls in the gap or the repeat on the days clocks change). |
| `backup_keep_days` | system | count (days) | `14` | 1 to 3650 | neither | How many days of backups are kept (with at least backup_keep_min verified ones). |
| `backup_keep_min` | system | count (backups) | `3` | 1 to 1000 | neither | The fewest verified backups kept of each database, however old (1 or more: 0 is refused). |
| `backup_scope` | system | text | `all` | all, or database names separated by commas (the system database is always included) | neither | Which databases the nightly backup covers: all, or a list of names (the system database is always covered, last). |
| `backup_security` | system | choice | `sealed` | sealed, open | neither | How backups are protected: sealed (they restore only with the machine's key or its recovery kit) or open (for learning and hobbies: they restore anywhere). Opening it: Each backup also holds its database's key in the clear, so anyone who gets a copy of a backup can read everything in it, encrypted fields included. It can be set only at the machine's terminal. |
| `backup_kit_proof` | system | choice | `stick` | open, stick, passphrase, paper | later | How the recovery kit must be proven kept, loosest to tightest: open (the backups are open: no kit is needed), stick (delivered: the kit may be kept with the backups), passphrase (a key typed from paper, or a sealed kit file opened with its passphrase at a terminal) or paper (only the key typed from the paper). Opening it: A lower level asks less to prove the recovery kit kept. stick: the kit may be kept on the same stick as the backups, so whoever holds the stick reads every backup, and nothing reminds you to make a kit (backups are sealed, so a lost machine with no kit leaves backups that can never be read). open: the backups carry their own keys, so whoever has a backup reads its database. The tighter alternative is the next level up; paper is the tightest: only the key typed back from the paper counts. Open can be set only at the machine's terminal. |
| `backup_offsite_folder` | system | text | (none) | the full path of a folder made ready by `wmv backup offsite init`, or empty for off | empty | The folder off-site copies of the backups are made in (empty = off as delivered): the full path of a folder made ready by `wmv backup offsite init`. Opening it: Every verified backup is copied into the folder as it is made; sealed copies cannot be read without the master key, open ones can be read by anyone who reaches the folder. Database names, sizes and times are readable by whoever reaches the folder, and with open backups everything is (the key travels with them, to a cloud provider too). |
| `cors_origins` | system | text | `[]` | a JSON list of exact origins such as ["https://shop.example.com"] (no wildcard, no null), or [] for none | empty | The exact origins whose browser pages may call WebMV (a JSON list); none as delivered. Opening it: Web pages of the origins listed may call the API, the MCP door and the sign-in endpoints from a browser (never with cookies). |
| `rights.second_person` | system | choice | `self` | self, required | later | Who may widen a person's rights: self (a holder of admin_grants_admin may widen their own, and the other holders are told) or required (another person must make every widening of one's own rights). Opening it: self: a holder of admin_grants_admin may widen their own grants (told to every other holder). required: nobody widens their own rights; another person must, and a person widened by someone they gave rights to within 24 hours is refused. |
| `formats.locale` | system | text | `en-US` | a locale tag with a table, such as en-US, en-GB, de-CH or ja-JP (`wmv locales` lists them) | neither | The locale every program, job, call, MCP tool and the API's JSON formats and parses in (en-US as delivered): changing it changes how every program formats and parses a date, a number or an amount. A program may name another with locale =; a person's own locale never changes what a program reads or writes. |
| `heavy_slots` | system | count or auto (requests) | `auto` | auto, or 1 to 256 | neither | How many heavy requests (program runs, and handlers and computed fields marked heavy) run at once; the rest wait their turn. auto works it out from the machine's CPUs and memory. |
| `http_workers` | system | count or auto (threads) | `auto` | auto, or 4 to 1024 | neither | How many worker threads serve requests; takes effect at the next start. auto works it out from the machine's CPUs. |
| `http_wait_queue` | system | count or auto (connections) | `auto` | auto, or 16 to 65536 | neither | How many connections may wait for a worker before the server answers busy; takes effect at the next start. auto is four times the workers. |
| `http_body_allowance` | system | count or auto (bytes) | `auto` | auto, or 1048576 to 68719476736 | neither | How many bytes of request bodies larger than 1 MiB may be in memory at once; the next one waits up to 10 seconds, then the server answers busy before it reads the body. auto is half of what memory leaves for the server's other residents, at least 64 MiB. |
| `query_held_cells` | system | count or auto (cells) | `auto` | auto, or 1000 to 100000000 | neither | How many cells of held query results and held tables the whole server keeps for paging, all databases and all people together; a result that would pass it is answered busy and never shortened. auto works it out from the machine's memory (1,000,000 to 20,000,000). |
| `users_read_raw` | database | boolean | `false` | true or false | off | Users (not only developers) may read raw records. Opening it: Every user of the database may read, directly and by query, the records of the files their grants allow; the narrowing of an application does not apply to that reading. |
| `developers_promote` | database | boolean | `false` | true or false | off | Developers may make a deployment live. Opening it: Any developer of the database, signed in, may make a deployed version live, which changes what every user of the applications runs. |
| `apps_enabled` | database | boolean | `false` | true or false | off | Published applications are served. Opening it: Published applications are served to the people they were published to. |
| `apps_paused` | database | boolean | `false` | true or false | on | Every application is withdrawn for maintenance. |
| `jobs_paused` | database | boolean | `false` | true or false | on | The database's scheduled jobs do not run: a run that comes due is skipped, never run later (a restored database starts so, until an administrator turns it back to false). |
| `ai_enabled` | database | boolean | `false` | true or false | off | AI agents may use the database (through MCP). Opening it: An AI agent holding the token of a developer who has the ai flag may read the database and ask the developer to approve a change. |
| `api_enabled` | database | boolean | `false` | true or false | off | API tokens may be made and used in the database. Opening it: A person holding the api flag may make API tokens here and use them, with the scopes and role they choose (never admin). |
| `helper_enabled` | database | boolean | `false` | true or false | off | The built-in AI helper is on. Opening it: The built-in AI helper may be used in the database, with the provider it names. |
| `helper_provider` | database | text | (none) | the name of a provider, or empty for none (at most 64 characters) | neither | The AI provider the database's helper uses. |
| `helper_allow_outside` | database | text | (none) | the name of a provider, or empty for none (at most 64 characters) | empty | The provider allowed to process this database's sensitive data outside this machine. Opening it: The named provider may process the sensitive data of the database although it is processed outside this machine. |
| `report_printers` | database | text | `[]` | a JSON list of {"queue":..,"name":..}, at most 32 printers | empty | The printers reports may be printed on. Opening it: Reports of the database may be printed on the printers it lists. |
| `changes_keep` | database | count (changes) | `1000000` | 10 to 1000000000 | neither | How many of the newest changes the change feed (GET /api/v1/dbs/{db}/changes) keeps. A client that asks from an older place is told it fell behind (410 changes.gap) and reads the records again. |
| `programs.on_catalog_break` | database | choice | `hold` | run, hold | later | What a deployed program does after a catalog change breaks it (a field or file it names dropped or renamed): hold keeps it in the deployment as a held program that stops with sys.program.broken before it runs, so nothing is written, until the cause is fixed; run lets it run until the line that uses the name, and it may leave a partial update. Opening it: With run, programs that name a dropped or renamed field will run until the line that uses it, and may leave a partial update. |
| `time_zone` | database | time zone | `UTC` | UTC, an offset such as +02:00, or a zone name such as Europe/Paris | neither | The database's time zone: how its dates, times and schedules are read. |
<!-- settings-table:end -->

**Values by profile.** Five settings differ by the security profile (`GET /system/profile`, `wmv profile show`): each profile gives a value
the setting STARTS with and a **bound**, the loosest value the administrator may choose; an explicit value is never looser than the bound.
Today the way of use is "not yet declared" and reads as the internet, so `learning` means the "Learning, internet" column.

<!-- settings-profile-table:begin -->
| Setting | Learning, this computer | Learning, local network | Learning, internet | Standard | Regulated |
|---|---|---|---|---|---|
| `elevate_window_seconds` | 3600 (bound 86400) | 900 (bound 86400) | 900 (bound 86400) | 900 (bound 86400) | 600 (bound 600) |
| `password_min_length` | 8 (bound 8) | 8 (bound 8) | 12 (bound 12) | 12 (bound 12) | 12 (bound 12) |
| `lockout_seconds` | 60 (bound 60) | 900 (bound 900) | 900 (bound 900) | 900 (bound 900) | 1800 (bound 1800) |
| `session_idle_seconds` | 28800 (bound 604800) | 28800 (bound 604800) | 3600 (bound 604800) | 900 (bound 604800) | 900 (bound 900) |
| `session_absolute_seconds` | 86400 (bound 2592000) | 86400 (bound 2592000) | 43200 (bound 2592000) | 43200 (bound 2592000) | 43200 (bound 43200) |
<!-- settings-profile-table:end -->

(`wmv settings table` prints exactly these two tables, a blank line between.) A value beyond the bound is refused (422 `settings.invalid`,
`password_min_length may not be below 12 under standard on the internet.`); `PATCH /system/settings` with the member `null` removes the
explicit value of one of these five so it follows the profile again (for any other setting `null` is refused); `wmv settings reset NAME` does
the same. `GET /system/settings/registry` gives a by-profile setting's `min`, `max` and `allowed` of the CURRENT column, and
`by_profile: {learning_this_computer, learning_local_network, learning_internet, standard, regulated}`, each `{value, bound}`. **Tighter** says which way narrows what WebMV allows: `lower` (a smaller number), `higher`, `off`
(a switch turned off), `on`, `empty` (naming nothing: a provider or printer named opens something), `neither` (a matter of taste, not of security). A change
the other way is a **loosening**: every switch that opens something is delivered closed, and turning it on is a deliberate, audited act of an admin in
admin mode. The text a studio page or an audit entry shows for a value comes from the registry; nothing guesses from a key's name.

**The API.** `GET /system/settings` answers an object of every system setting by name with its value now (a number, a boolean or text) and the
read-only `version`; `GET /dbs/{db}/settings` the same for a database's. `PATCH` takes an object of the settings to change:

```
PATCH /system/settings   {"elevate_window_secnds":600}
422  {"type":"urn:webmv:problem:settings.invalid","title":"Unprocessable Content","status":422,"code":"settings.invalid","detail":"Elevate_window_secnds is not a system setting: did you mean elevate_window_seconds?","setting":"elevate_window_secnds"}
PATCH /system/settings   {"elevate_window_seconds":0}
422  ... "detail":"Elevate_window_seconds is a whole number of seconds, 1 to 86400.","setting":"elevate_window_seconds"
PATCH /dbs/main/settings {"users_read_raw":"yes"}
422  ... "detail":"Users_read_raw is true or false.","setting":"users_read_raw"
PATCH /system/settings   {"elevate_window_seconds":600}
200  {"elevate_window_seconds":600,"session_idle_seconds":900, ... ,"version":"0.1.0"}
```

A name that is not a setting of that scope (the answer names the nearest, or says it is a setting of the other scope; a setting's name
of the first release is refused with its `*_seconds` replacement named), a value of the wrong type (`"600"` for a number), a value that does not read
and a value out of range are refused with `422 settings.invalid` and **nothing is changed** (every member is checked before any is
written). Each change is **one audit entry** with the old and the new value (`elevate_window_seconds 600 (was 900)`;
`(secret changed)` where the registry keeps a value out of the audit). The time zone is a catalog change as well (`{"op":"timezone"}` does the same).
`GET /system/settings/registry` answers the table itself (`{"items":[{"name","scope","type","default","tighter","min","max","unit","allowed","meaning","opens","code",...}],"next":null}`).

**On the command line** (through the running server when there is one; otherwise on the files):

```
wmv settings show                              every setting, its value, and the value it is delivered with
wmv settings show NAME [--db DATABASE]
wmv settings set NAME VALUE [--db DATABASE]    refused, changing nothing, for a misspelt name or a value out of range
wmv settings reset NAME [--db DATABASE]        back to the delivered value (for a setting that differs by profile: removes the explicit value, so it follows the profile)
wmv profile show [--format json]                the security profile, who set it, and each by-profile setting's value, source and bound
wmv profile set learning|standard [--confirm NAME]   root at the machine; a looser profile is confirmed by its name typed
wmv settings table                             the table above
wmv settings export [--out FILE]               the overrides of the system and of each database, as a settings/1 file
wmv settings apply FILE [--apply]              the plan, each change called tighter or looser; with --apply it is applied
```

**Export and apply** keep a configuration in git and reproduce it on another server. The file is `settings/1` JSON of the values that differ from the
delivered ones, the system's and each database's by name; it holds no default (an export made before the rename, whose first key is `"tfmd"`, is still imported):

```
{
  "webmv": "settings/1",
  "system": {
    "elevate_window_seconds": 600
  },
  "databases": {
    "main": {
      "apps_enabled": true,
      "time_zone": "+02:00",
      "users_read_raw": true
    }
  }
}
```

`wmv settings apply FILE` reads it, checks every name and value (every problem is listed, nothing is changed), prints the plan and stops;
`--apply` makes the changes, each one an audit entry. **A scope the file names is made exactly as it lists** (what it leaves out becomes the delivered
value); a scope it does not name is left alone, so applying a fresh export of the same server plans no change. A database the file names that is
not there refuses the whole file. An existing file is never overwritten by `export --out`.

## Every operation

The table below is generated from the routing table that also serves the API and the OpenAPI document (`GET /api/v1/openapi.json`), so it cannot drift from them; a test holds it. The operation ids (`operationId`) are stable names: a generated client or an MCP tool name is made from them (`getQueryResult` is the tool `get_query_result`). **Scope** is the token scope the operation needs (a session needs none); **Who** says who may call it.

<!-- routes:begin -->
| Operation | Method and path | Scope | Who | Summary |
|---|---|---|---|---|
| `health` | `GET /health` | read | no sign-in | Liveness: answers 200 while the server runs. |
| `ready` | `GET /health/ready` | read | no sign-in | Readiness: 200 when the server answers requests; 503 while it is starting or held for maintenance. No sign-in. |
| `apiRoot` | `GET /api/v1/` | read | no sign-in | The doorway: a document that links every entry point of the API (who am I, the version, the problem catalogue, the OpenAPI document, the databases, the agent door, health). No sign-in. |
| `version` | `GET /api/v1/version` | read | no sign-in | The build's version and the API's. No sign-in. |
| `whoami` | `GET /api/v1/whoami` | read | any signed-in user or token | Who the credential is: the user, whether it is a token or a session, its database, role, scopes and rights, when it expires, which gates are open and its quotas. Works for any credential. |
| `openapi` | `GET /api/v1/openapi.json` | read | no sign-in | This document. |
| `problems` | `GET /api/v1/problems` | read | no sign-in | Every problem code the API answers, with its HTTP status and message text (and the reasons of the one 403). Nothing secret; no sign-in. |
| `signIn` | `POST /api/v1/system/session` | create | no sign-in (rate limited per address) | Sign in with a name and password; sets the session cookie. The answer says whether a password change or a second factor is still owed. |
| `signOut` | `DELETE /api/v1/system/session` | read | a session, even before its second factor | Sign out: the session ends and every lock it held is released. |
| `secondFactor` | `POST /api/v1/system/session/totp` | create | a session, even before its second factor | Give the TOTP code, or enrol a second factor: with no code the answer holds a new secret to put in an authenticator app, then send a code from it. |
| `changePassword` | `POST /api/v1/system/session/password` | create | a session, even before its second factor | Change the password (required first when an administrator set it). |
| `listDatabases` | `GET /api/v1/dbs` | read | any signed-in user or token | The databases the caller may see, with the caller's role (developer or user) in each and whether users may read raw records there. In admin mode every database is listed (role null where the admin has no grant). |
| `listFiles` | `GET /api/v1/dbs/{db}/files` | read | role developer or higher in the database | The files of a database that the caller may read. |
| `createFile` | `POST /api/v1/dbs/{db}/files` | create | role developer or higher in the database | Create a file. |
| `configureFile` | `PATCH /api/v1/dbs/{db}/files/{file}` | update | the admin role, in admin mode (elevated); the database must exist | Mark a file sensitive (its reads are audited) and add encrypted fields. An encrypted field stays encrypted. |
| `listRecords` | `GET /api/v1/dbs/{db}/files/{file}/records` | read | the read right on the file: a developer, or a user when the database's users_read_raw is on | Records in id order, a page at a time: send `next` as `cursor` for the page after. With Accept text/csv or application/x-ndjson the whole list is streamed from one snapshot and ends with a closing line (#end,complete,N or {end,count}); another Accept is 406. |
| `createRecord` | `POST /api/v1/dbs/{db}/files/{file}/records` | create | the create right on the file (a developer) | Create a record with the next sequential id. |
| `getRecord` | `GET /api/v1/dbs/{db}/files/{file}/records/{id}` | read | the read right on the file: a developer, or a user when the database's users_read_raw is on | One record: {id, etag, fields by name, masked, invalid}. The ETag header (and `etag`) is the keyed hash of what the caller sees; send it back as If-Match. Fields the caller may not decrypt come back masked. |
| `putRecord` | `PUT /api/v1/dbs/{db}/files/{file}/records/{id}` | update | the update right on the file (a developer) | Create (If-None-Match: *, the create right) or replace the whole record (If-Match with its ETag, the update right); fields not sent become empty. PATCH changes only the fields sent. |
| `patchRecord` | `PATCH /api/v1/dbs/{db}/files/{file}/records/{id}` | update | the update right on the file (a developer) | Change the fields sent and leave the others as they are (If-Match with the record's ETag is required). `same_key` carries parts for same-key members, all written in one transaction (each with its own ETag and file rights). An unknown body member is `request.invalid`. |
| `deleteRecord` | `DELETE /api/v1/dbs/{db}/files/{file}/records/{id}` | delete | the delete right on the file (a developer) | Delete a record; If-Match is required. |
| `batch` | `POST /api/v1/dbs/{db}/batch` | update | role developer or higher in the database | Up to 1,000 writes (put, patch, delete) in one request, each with its own if_match. Atomic by default: all or nothing, and a failure answers the failing item's problem with a JSON Pointer to it. With atomic false each item is applied alone and the answer is 200 with a result per item. |
| `getFile` | `GET /api/v1/dbs/{db}/files/{file}` | read | the read right on the file: a developer, or a user when the database's users_read_raw is on | One file's description: its described fields (name and type), whether it is sensitive and which fields are encrypted. |
| `recordsGet` | `POST /api/v1/dbs/{db}/files/{file}/records/get` | read | the read right on the file: a developer, or a user when the database's users_read_raw is on | Several records by id (at most 1,000) in one request, optionally cut to some fields: the records found, and the ids that are no record. The read scope is enough. |
| `listOperations` | `GET /api/v1/dbs/{db}/operations` | read | a developer in the database, or the admin role in admin mode (elevated); never a user | The operations the caller started with Prefer: respond-async in this database, newest first, a page at a time. Kept 7 days after they finished. |
| `getOperation` | `GET /api/v1/dbs/{db}/operations/{id}` | read | a developer in the database, or the admin role in admin mode (elevated); never a user | One operation the caller started with Prefer: respond-async: its state, progress and, when it finished, its result or problem. Kept 7 days after it finished; someone else's is not found. |
| `cancelOperation` | `POST /api/v1/dbs/{db}/operations/{id}/cancel` | read | a developer in the database, or the admin role in admin mode (elevated); never a user | Cancel a queued or running operation of the caller's. The work already under way may finish; its result is dropped. A finished operation cannot be cancelled. |
| `createLock` | `POST /api/v1/dbs/{db}/locks` | create | role developer or higher in the database | Take a record or file lock held by the caller's session until it is released or the session ends. |
| `releaseLock` | `DELETE /api/v1/dbs/{db}/locks/{lock}` | delete | a developer in the database, or the admin role in admin mode (elevated); never a user | Release a lock: the holder's own, or (an admin in admin mode, audited) any lock of the database. The lock is the number the lock list shows. |
| `events` | `GET /api/v1/dbs/{db}/events` | read | a developer, or a user when the database's users_read_raw is on | Server-Sent Events: record changes the caller may read (file, id, action, new ETag). Resume with the Last-Event-ID header. |
| `changes` | `GET /api/v1/dbs/{db}/changes` | read | a developer, or a user when the database's users_read_raw is on | The change feed: the record changes the caller may read after a sequence number, oldest first, with the next number to ask from. With Accept: text/event-stream it is the live tail (event record, resumed by Last-Event-ID). An older number than changes_keep keeps is 410 changes.gap. |
| `audit` | `GET /api/v1/dbs/{db}/audit` | read | the admin role, in admin mode (elevated); the database must exist | Audit entries of the database: who saw or changed a record. |
| `breakGlass` | `POST /api/v1/dbs/{db}/breakglass` | create | the admin role, in admin mode (elevated); the database must exist | An admin in admin mode takes temporary decrypt on one field, with a stated reason; always audited, and it works only while the session is in admin mode. |
| `createToken` | `POST /api/v1/system/tokens` | create | a signed-in person (a cookie session); never an API token | Create an API token for oneself, or (an admin in admin mode) for another user. The role is developer or user, never above the holder's own in that database; a token is never admin. Needs the api flag and the database's api_enabled (else 403). Shown once. |
| `listTokens` | `GET /api/v1/system/tokens` | read | any signed-in user or token | The caller's tokens (an admin in admin mode may ask for all with all=true). |
| `revokeToken` | `DELETE /api/v1/system/tokens/{token}` | delete | any signed-in user or token | Revoke a token (the person it belongs to, or an admin in admin mode). |
| `createOauthClient` | `POST /api/v1/system/oauth/clients` | create | the admin role, in admin mode (elevated) | Register an app that may sign people in (OAuth): public (authentication none) or with a secret (shown once), the flows code and device, its redirect URIs by rule, the databases, audiences and scope ceilings it may ask for. An administrator in admin mode only. |
| `listOauthClients` | `GET /api/v1/system/oauth/clients` | read | the admin role, in admin mode (elevated) | The registered OAuth clients (never a secret or its hash). |
| `getOauthClient` | `GET /api/v1/system/oauth/clients/{name}` | read | the admin role, in admin mode (elevated) | One OAuth client, by its name or its client_id. |
| `updateOauthClient` | `PATCH /api/v1/system/oauth/clients/{name}` | update | the admin role, in admin mode (elevated) | Change an OAuth client's properties, or disable or enable it (disabled: true stops its tokens at once). Lowering a ceiling, or dropping a database, an audience or a redirect, narrows live authorizations; raising one never widens an existing authorization. |
| `deleteOauthClient` | `DELETE /api/v1/system/oauth/clients/{name}` | delete | the admin role, in admin mode (elevated) | Remove an OAuth client: every authorization, token, code and refresh token of it is deleted. |
| `rotateOauthClientSecret` | `POST /api/v1/system/oauth/clients/{name}/rotate-secret` | create | the admin role, in admin mode (elevated) | Give a client with a secret a new secret, shown once. The old secret ends at once, or after overlap_hours (72 at most). |
| `listOauthAuthorizations` | `GET /api/v1/system/oauth/authorizations` | read | the admin role, in admin mode (elevated) | What people have agreed to give apps: every authorization, newest first, optionally of one client (client_id) or one person (user). |
| `revokeOauthAuthorizations` | `DELETE /api/v1/system/oauth/authorizations` | delete | the admin role, in admin mode (elevated) | End every live authorization of one client (client_id) or one person (user); each is revoked with the reason admin. |
| `revokeOauthAuthorization` | `DELETE /api/v1/system/oauth/authorizations/{id}` | delete | the admin role, in admin mode (elevated) | End one authorization (revoked_why: admin): its tokens stop and its refresh tokens are deleted. |
| `listMyAuthorizations` | `GET /api/v1/system/session/authorizations` | read | a signed-in person (a cookie session); never an API token | The apps the signed-in person has signed in (OAuth authorizations that are not revoked). A signed-in session only: an app's own token cannot list them. |
| `revokeMyAuthorization` | `DELETE /api/v1/system/session/authorizations/{id}` | delete | a signed-in person (a cookie session); never an API token | The signed-in person ends one app's sign-in (revoked_why: person). A signed-in session only, never a token. |
| `systemAudit` | `GET /api/v1/system/audit` | read | the admin role, in admin mode (elevated) | Audit entries of the system database: sign-ins, failures, lock-outs, token and grant changes. |
| `getSession` | `GET /api/v1/system/session` | read | a session, even before its second factor | The state of the current session (so a page reload finds its CSRF token again). |
| `elevate` | `POST /api/v1/system/session/elevate` | create | any signed-in user or token | Enter admin mode: give the admin password and a current second-factor code. The session then has the person's admin rights for a window (elevate_window_seconds, 15 minutes as delivered). Five failures in a row lock elevation for 15 minutes. A token cannot be elevated. |
| `leaveElevation` | `DELETE /api/v1/system/session/elevate` | read | any signed-in user or token | Leave admin mode; the session goes on with the person's developer / user rights only. |
| `setAdminPassword` | `POST /api/v1/system/session/admin-password` | create | a session, even before its second factor | Set the admin password of a person who holds the admin role (it must differ from the sign-in password). Required at the first sign-in, after the password change and the second-factor enrolment; the sign-in password is asked again. Changing an existing admin password needs admin mode. |
| `systemCapacity` | `GET /api/v1/system/capacity` | read | the admin role, in admin mode (elevated) | What the machine is as the server sees it, the values WebMV works out from it (each with its formula and inputs, and whether it is pinned) and how many people can work at once. The residents of memory are listed with their bounds. Admin mode. |
| `systemUsage` | `GET /api/v1/system/usage` | read | the admin role, in admin mode (elevated) | What is in use now: the heavy slots, the live sessions, the request bodies in memory, the held results and tables, and the open streams. Live figures, never stored; polling it does not renew the session's idle time. Admin mode. |
| `systemHealth` | `GET /api/v1/system/health` | read | the admin role, in admin mode (elevated) | What needs an administrator's attention about the machine and its sizing: each item has a code, the setting it concerns, a severity, plain words and a remedy. Admin mode. |
| `getSystemSettings` | `GET /api/v1/system/settings` | read | the admin role, in admin mode (elevated) | The system settings an admin may change, each with its value now (the registry says which there are: GET /system/settings/registry; the docs table is made from it). |
| `getSystemProfile` | `GET /api/v1/system/profile` | read | the admin role, in admin mode (elevated) | The security profile, who set it and when, and each setting that differs by profile: effective value, source (set or profile), the profile's value and bound, held or not. Read-only: root sets the profile at the machine (`wmv profile set`). |
| `patchSystemSettings` | `PATCH /api/v1/system/settings` | update | the admin role, in admin mode (elevated) | Change system settings: a bad name, a value that does not read, is out of range or beyond the profile's bound is refused (422), nothing changes; the delivered value removes the override (a by-profile setting keeps an explicit value, null removes it); each change is one audit entry. |
| `getDbSettings` | `GET /api/v1/dbs/{db}/settings` | read | the admin role, in admin mode (elevated); the database must exist | The settings of a database, each with its value now: switches (off as delivered), the time zone, the helper's settings, the report printers. Kept in the database itself; GET /system/settings/registry says what each is. |
| `patchDbSettings` | `PATCH /api/v1/dbs/{db}/settings` | update | the admin role, in admin mode (elevated); the database must exist | Change a database's settings; only an admin in admin mode may.  A name that is not a setting, a value that does not read and a value out of range are refused (422) and nothing changes; each change is one audit entry with the old and the new value. |
| `getSettingsRegistry` | `GET /api/v1/system/settings/registry` | read | the admin role, in admin mode (elevated) | The registry of settings: every setting with its scope (system or database), type, allowed range, delivered value, the tighter direction, whether an audit entry shows its value, and what it means.  The studio's Settings page and the documentation table are made from it. |
| `getSystemLimits` | `GET /api/v1/system/limits` | read | any signed-in user or token | The limits of the system: for each, what it bounds, its value and unit, where the number comes from (a constant, a setting, the storage engine), whether an administrator can change it and what happens at it. Values only; any signed-in person or token. |
| `listLocales` | `GET /api/v1/locales` | read | any signed-in user or token | The locales WebMV formats in, from Unicode CLDR: for each its tag, its English name and the currency of its region (null when it has none). Public data; any signed-in person or token. |
| `listUsers` | `GET /api/v1/system/users` | read | the admin role, in admin mode (elevated) | Every user, with the role and grants (an admin in admin mode). |
| `createUser` | `POST /api/v1/system/users` | create | the admin role, in admin mode (elevated) | Create a user (role: admin gives the admin role). Without a password one is generated and shown once; it must be changed at the first sign-in. |
| `updateUser` | `PATCH /api/v1/system/users/{name}` | update | the admin role, in admin mode (elevated) | Lock or unlock a user, reset the password (a new one-time password), switch AI access, give or take the admin role (role: admin or none), forget the admin password (reset_admin_password) or the second factor (reset_totp; the person's sessions end). |
| `removeUser` | `DELETE /api/v1/system/users/{name}` | delete | the admin role, in admin mode (elevated) | Remove a user: the account is deactivated and its password, second factor, grants and tokens are deleted; the record stays so audit entries still resolve. |
| `getDbAdmin` | `GET /api/v1/system/users/{name}/db-admin` | read | the admin role, in admin mode (elevated) | The databases a person administers (db_admin), and whether they are ready to use it (an admin password set and a second factor enrolled), with the ETag the give and take need. |
| `putDbAdmin` | `PUT /api/v1/system/users/{name}/db-admin/{db}` | update | the admin role, in admin mode (elevated) | Give a person the administration of one database (db_admin): its people, its settings (tightening only) and its operations, never the server's. Needs admin_grants_admin, If-Match, confirm_name (the person's name) and step_up. Giving it again is a 200 that changes nothing. |
| `deleteDbAdmin` | `DELETE /api/v1/system/users/{name}/db-admin/{db}` | delete | the admin role, in admin mode (elevated) | Take the administration of one database from a person. Needs admin_grants_admin and If-Match; a person who does not hold it is a 404. |
| `putGrant` | `PUT /api/v1/system/users/{name}/grants/{db}` | update | the admin role, in admin mode (elevated); the database must exist | Replace a user's grant in a database: level, rights per file, the rights on every other file and program, named roles, decrypt and os. ?preview=true writes nothing and shows gains and losses. A body of only role, files, decrypt, os replaces as always (a loss shows in the WebMV-Rights-Lost header). |
| `getGrant` | `GET /api/v1/system/users/{name}/grants/{db}` | read | the admin role, in admin mode (elevated); the database must exist | A user's stored grant in a database, with its defaults made explicit, and its ETag. |
| `deleteGrant` | `DELETE /api/v1/system/users/{name}/grants/{db}` | delete | the admin role, in admin mode (elevated); the database must exist | Remove a user's grant in a database (No access). ?preview=true lists what goes, decrypt and os included, and writes nothing. |
| `getUserRights` | `GET /api/v1/system/users/{name}/rights` | read | the admin role, in admin mode (elevated) | What a person holds in one database - the grant's own part and every named role, merged - and where each right came from. |
| `getAdminPrivileges` | `GET /api/v1/system/users/{name}/admin-privileges` | read | the admin role, in admin mode (elevated) | The admin privileges a person holds (users_admin, grants_admin, admin_grants_admin, settings_admin, keys_admin, audit_read, backup_make, backup_restore, db_create_drop, trust_admin, breakglass, agents_admin), the preset the set equals (full_admin, operator, auditor, custom, none) and its ETag. |
| `putAdminPrivileges` | `PUT /api/v1/system/users/{name}/admin-privileges` | update | the admin role, in admin mode (elevated) | Replace the whole set of admin privileges of a person ({"privileges": [...]}); If-Match is required. ?preview=true answers what would be gained and lost and stores nothing. Nobody gives themself a privilege they lack; the last usable holder of admin_grants_admin stays. |
| `listRoles` | `GET /api/v1/system/roles` | read | the admin role, in admin mode (elevated) | The named roles every database may give: the three presets (read_only, read_write, developer) and the roles an administrator defined, each with its ETag. |
| `createRole` | `POST /api/v1/system/roles` | create | the admin role, in admin mode (elevated) | Define a named role for every database: a level and the rights on named files. A role only adds rights; it never carries decrypt or os. |
| `updateRole` | `PUT /api/v1/system/roles/{name}` | update | the admin role, in admin mode (elevated) | Replace a system role (If-Match required). ?preview=true lists the people reached and what each gains and loses, and writes nothing. A widening edit of a role in use needs confirm_name. |
| `deleteRole` | `DELETE /api/v1/system/roles/{name}` | delete | the admin role, in admin mode (elevated) | Remove a system role nobody holds (If-Match required). A role in use is refused, naming the people who hold it. |
| `listDbRoles` | `GET /api/v1/dbs/{db}/roles` | read | the admin role, in admin mode (elevated); the database must exist | The named roles defined in one database, each with its ETag. |
| `createDbRole` | `POST /api/v1/dbs/{db}/roles` | create | the admin role, in admin mode (elevated); the database must exist | Define a named role in one database: a level and the rights on that database's own files and programs. |
| `updateDbRole` | `PUT /api/v1/dbs/{db}/roles/{name}` | update | the admin role, in admin mode (elevated); the database must exist | Replace a database role (If-Match required). ?preview=true lists the people reached and what each gains and loses, and writes nothing. |
| `deleteDbRole` | `DELETE /api/v1/dbs/{db}/roles/{name}` | delete | the admin role, in admin mode (elevated); the database must exist | Remove a database role nobody holds (If-Match required). |
| `sayRights` | `POST /api/v1/system/rights/say` | create | the admin role, in admin mode (elevated) | Say a rights change in a sentence (grant read_only on main to pat): the answer is the preview of the request it becomes, with a digest; the same body with apply and that digest makes the change. |
| `runQuery` | `POST /api/v1/dbs/{db}/query` | read | a developer, or a user when the database's users_read_raw is on | Run a query: a sentence (LIST ORDERS ... WHERE ...) or the JSON query tree, with parameters (:name) passed apart from the text. One snapshot; a sorted, grouped or large answer is held and paged. A file or field the caller may not read is an error naming it. |
| `explainQuery` | `POST /api/v1/dbs/{db}/query/explain` | read | a developer, or a user when the database's users_read_raw is on | The plan of a query - which index, the capped count probes, the side of a relationship chosen - and the query as its canonical JSON tree, without running it. |
| `querySentence` | `POST /api/v1/dbs/{db}/query/sentence` | read | a developer, or a user when the database's users_read_raw is on | The canonical sentence of a query tree (send {"tree": ...}), from the engine's own renderer: it parses back to the same tree. Nothing is run. A tree that is not a query, or has no sentence that reads back as itself, is refused with the reason. |
| `listQueryResults` | `GET /api/v1/dbs/{db}/results` | read | a developer, or a user when the database's users_read_raw is on | The caller's held and kept results: {items, next}, each with id, name (null while only held), file, count and expires_at (null when kept). A kept result keeps its id and gains its name; it survives a restart. |
| `getQueryResult` | `GET /api/v1/dbs/{db}/results/{id}` | read | a developer, or a user when the database's users_read_raw is on | A page of a held answer (it outlives the snapshot that made it, until its expires_at): pass the `next` of a page as `cursor` for the page after it. |
| `dropQueryResult` | `DELETE /api/v1/dbs/{db}/results/{id}` | read | a developer, or a user when the database's users_read_raw is on | Drop a held answer, a kept result, or the caller's in-memory select list: {id} is its id or its name (compared in lower case; a kept result is found after a restart too).  Dropping a list or a kept result needs the delete scope and is never done through MCP; a refusal drops nothing. |
| `getCatalog` | `GET /api/v1/dbs/{db}/catalog` | read | role developer or higher in the database | The catalog as JSON Schema per file, with the relationships and their reverse names, groups, indexes and the database time zone. Only files the caller may read. |
| `getCatalogHealth` | `GET /api/v1/dbs/{db}/catalog/health` | read | role developer or higher in the database | The data health of the files the caller may read, counts only: per group the rows and bytes a record holds, its growth, stale writes and level with reason and fix; per field the values that do not fit. A large file is sampled and says so. |
| `getProjectTree` | `GET /api/v1/dbs/{db}/project/tree` | read | role developer or higher in the database | The live version of the database as one tree: files (fields, refs, indexes; only files the caller may read), forms (controls), reports (bands, elements), queries, dashboards, programs, apps, jobs, diagrams, fragments. Each node has a kind, a name and `open`, the studio page that opens it. |
| `getProjectUses` | `GET /api/v1/dbs/{db}/project/uses` | read | role developer or higher in the database | Where a field is used in the live version: the forms (controls, row scope, rules), reports, saved queries, dashboards, programs and formulas that name it. Each entry has its kind, name and `open`. A developer whose grant does not reach the file is refused (reason grant). |
| `diffProject` | `POST /api/v1/dbs/{db}/project/diff` | read | role developer or higher in the database | What a candidate would change in the forms and fragments: the project files sent (`files`: path to text) against the live version, for each the ids of the controls added, removed and changed (a control moved to another parent or order is changed). Read only: nothing is stored or checked. |
| `changeCatalog` | `POST /api/v1/dbs/{db}/catalog/changes` | create | role developer or higher in the database | One catalog change as one audited transaction: create_file, describe_file, define_field, alter_field, retype_field (reports first, `apply` to change), set_natural, set_currency, index, build_index; and for a developer who is also in admin mode set_checked, drop_field, rename_id, timezone. |
| `suggestRelationships` | `GET /api/v1/dbs/{db}/catalog/suggest` | read | role developer or higher in the database | Relationships the data suggests: fields whose values are (almost) all ids or unique-field values of another file, with the match rate, samples of what matches and what does not, and the change that would accept each. Nothing is applied. |
| `saveQueryResult` | `POST /api/v1/dbs/{db}/results/{id}/save` | create | role developer or higher in the database | Keep the list of ids a SELECT made, under {"name"}: no expiry, survives a restart, dropped by DELETE of the saved list. A write: a token needs the create scope. |
| `listSavedLists` | `GET /api/v1/dbs/{db}/lists` | read | role developer or higher in the database | The caller's saved select lists (retired: held results are kept with POST /dbs/{db}/results/{id}/save), with their file and size. Developer role: a user reaches data only through a published app. An admin in admin mode may name another owner (`owner`, or `all`). |
| `deleteSavedList` | `DELETE /api/v1/dbs/{db}/lists/{name}` | delete | role developer or higher in the database | Delete one of the caller's saved select lists (an admin in admin mode may name another owner). |
| `createBackups` | `POST /api/v1/system/backups` | create | the admin role, in admin mode (elevated) | Back up the databases named, or all of them (the system database last): one moment of each, verified the way a restore will open it before it is given its name. 201 with the backups made; a failure is a problem naming the database. An admin in admin mode only. |
| `listBackups` | `GET /api/v1/system/backups` | read | the admin role, in admin mode (elevated) | The backups, newest first within each database: state (verified, FAILED, needs kit N, unverified), when, archive position, records, sealed or open. An admin in admin mode only. |
| `backupStatus` | `GET /api/v1/system/backups/status` | read | the admin role, in admin mode (elevated) | The backup status: the schedule, and per database the newest verified backup and what needs attention (each with its remedy), and what concerns every backup (open backups, free space). An admin in admin mode only. |
| `createRestore` | `POST /api/v1/system/restores` | create | the admin role, in admin mode (elevated) | Prepare a restore of a database to a moment, a transaction, the latest state or one backup: a checked copy beside the live database, with a restore id (24 hours; one per database). With as, a new database is made instead. Never the system database (403, reason machine). Admin mode only. |
| `swapRestore` | `POST /api/v1/system/restores/{id}/swap` | create | the admin role, in admin mode (elevated) | Put the prepared copy in place of the live database; the old data is kept in NAME.before-restore-STAMP, the audit gains the fork and a verified backup of the new line is made. The body names the database. Never the system database (403, reason machine). Admin mode only. |
| `verifySystemAudit` | `GET /api/v1/system/audit/verify` | read | the admin role, in admin mode (elevated) | Recompute the audit chain of the system database and report its head (entry count and hash) and the transaction archive's last frame; 409 naming the first broken entry when the chain does not verify. An admin in admin mode only. |
| `verifyAudit` | `GET /api/v1/dbs/{db}/audit/verify` | read | the admin role, in admin mode (elevated); the database must exist | Recompute the audit chain of the database and report its head (entry count and hash), the transaction archive's last frame; 409 naming the first broken entry when the chain does not verify. |
| `createDeployment` | `POST /api/v1/dbs/{db}/deployments` | deploy | role developer or higher in the database | Deploy a project: BASIC programs, and forms, apps and saved queries as JSON files. The whole bundle is checked; if anything fails nothing is stored and every diagnostic is returned. Otherwise it is stored as the next version, a CANDIDATE: nothing changes until it is promoted. |
| `listDeployments` | `GET /api/v1/dbs/{db}/deployments` | read | role developer or higher in the database | The kept versions of the database's deployments, newest first: who, when, the digest, and the state of each - live (what every run uses), candidate (stored, not live), previous (was live) or superseded. |
| `getDeployment` | `GET /api/v1/dbs/{db}/deployments/{version}` | read | role developer or higher in the database | One kept version: its programs and files with digests; with source=true also every source and file text (what `wmv project pull` writes). The forms as frozen at deploy time are included. |
| `promoteDeployment` | `POST /api/v1/dbs/{db}/deployments/{version}/promote` | deploy | the admin role in admin mode (elevated); or a developer in a signed-in session when the database's developers_promote is on (off as delivered; a token never promotes) | Make version v the LIVE one, atomically: programs, jobs, computed fields and every app switch together. An admin in admin mode, audited (a developer when developers_promote is on; a token never). Promoting an older version is the rollback. A version whose forms no longer fit the catalog is refused. |
| `check` | `POST /api/v1/dbs/{db}/check` | read | role developer or higher in the database | Check without storing anything; the body's `kind` says what. project: a bundle or one project file, as a deploy would; basic: one program's text (seq comes back as sent); catalog: the values of a file that do not fit its definition; report: a report file. |
| `getSchema` | `GET /api/v1/schemas/{schema}` | read | no sign-in | The JSON Schema (draft 2020-12) of a project file: query-1.json, form-1.json or app-1.json. Generated from the description the validator uses, so they cannot differ. `wmv schema DIR` writes the same files. |
| `basicReference` | `GET /api/v1/basic/reference.json` | read | no sign-in | The compiler's machine-readable language reference (statements, functions, operators, reserved words, diagnostic codes), for an editor's tokenizer and completion. |
| `listPrograms` | `GET /api/v1/dbs/{db}/programs` | read | role developer or higher in the database | The programs of the live deployment: kind, API signature, RUNS AS, source digest and trust state; with source=true also the source (what `wmv project pull` writes). ?version=v lists a kept version instead. |
| `getProgram` | `GET /api/v1/dbs/{db}/programs/{name}` | read | role developer or higher in the database | One program of the live deployment (or of the kept version in ?version=): its kind, signature, digest, trust state and its source. Accept text/plain answers the bare source. |
| `listTrust` | `GET /api/v1/dbs/{db}/trust` | read | the admin role, in admin mode (elevated); the database must exist | The trust given to programs (definer rights and operating-system access), each naming the source digest trusted and whether the deployed program still has it. |
| `putTrust` | `PUT /api/v1/dbs/{db}/programs/{name}/trust` | update | the admin role, in admin mode (elevated); the database must exist | Trust a deployed program by the digest of its source: definer rights (RUNS AS) and / or operating-system access in the listed paths. A changed program has another digest and needs trusting again. |
| `deleteTrust` | `DELETE /api/v1/dbs/{db}/programs/{name}/trust` | delete | the admin role, in admin mode (elevated); the database must exist | Withdraw the trust given to a program. |
| `callProgram` | `POST /api/v1/dbs/{db}/call/{name}` | run | role developer or higher in the database | Call an API subroutine of the LIVE deployment with JSON arguments of its declared types; the OUT and INOUT parameters come back. Developer role; needs the run right. A run-time error is a problem document with the BASIC error code, program and line. ?version=v runs a kept candidate. |
| `dbOpenapi` | `GET /api/v1/dbs/{db}/openapi.json` | read | role developer or higher in the database | The OpenAPI document of this database (developer role): the generic API and one operation per API subroutine of the live deployment, with its typed arguments and results. |
| `createJob` | `POST /api/v1/dbs/{db}/jobs` | run | role developer or higher in the database | Define a job: a deployed program run in the server on demand or on a schedule (every_seconds, or daily at HH:MM database time), as the user who defines it, with its own limits. |
| `listJobs` | `GET /api/v1/dbs/{db}/jobs` | run | role developer or higher in the database | The jobs of the database. |
| `cancelJob` | `DELETE /api/v1/dbs/{db}/jobs/{id}` | run | role developer or higher in the database | Cancel a job: its schedule ends and a run in progress is cancelled. Its recorded runs stay. |
| `runJob` | `POST /api/v1/dbs/{db}/jobs/{id}/run` | run | role developer or higher in the database | Run a job now (as its owner), wait for it, and return the run with its output. |
| `listJobRuns` | `GET /api/v1/dbs/{db}/jobs/{id}/runs` | run | role developer or higher in the database | The recorded runs of a job, newest first, each with its output as a document. |
| `getJob` | `GET /api/v1/dbs/{db}/jobs/{id}` | run | role developer or higher in the database | One job: its schedule (as stored and in words), its failure rules (policy: missed, retries, retry_wait_seconds and the attempt of the failure now being retried), when it runs next and its next five schedule times in the database's time zone. |
| `updateJob` | `PATCH /api/v1/dbs/{db}/jobs/{id}` | run | role developer or higher in the database | Change a job: the members sent (program, args, schedule, time_seconds, output_bytes, missed, retries, retry_wait_seconds) replace the stored ones, the others stay (POST defines a new job; one that exists is 409 job.exists). The job then runs as the person who changed it. |
| `jobNext` | `GET /api/v1/dbs/{db}/jobs/{id}/next` | run | role developer or higher in the database | The next run times of the job's schedule: each is an RFC 3339 instant (`at`) and its reading in the database's time zone (`local`). |
| `listReports` | `GET /api/v1/dbs/{db}/reports` | read | role developer or higher in the database | The reports of the live deployment, each with its title and the parameters it asks for. |
| `getReport` | `GET /api/v1/dbs/{db}/reports/{name}` | read | role developer or higher in the database | A report of the live deployment: its file and the parameters it asks for (its own and its saved query's). |
| `runReport` | `POST /api/v1/dbs/{db}/reports/{name}/run` | read | role developer or higher in the database | Run a report as the caller, with the caller's grants (a field they may not read in clear shows ***), and answer the laid-out document: text/html (a page with a style and no script), text/csv, text/plain or application/pdf (format pdf: deflated, deterministic, inline). |
| `defaultReport` | `GET /api/v1/dbs/{db}/files/{file}/report` | read | role developer or higher in the database | The generated list report of a file (the id first, a column for each field), run as the caller. |
| `runSavedQuery` | `POST /api/v1/dbs/{db}/queries/{name}/run` | read | role developer or higher in the database | Run a saved query of the live deployment by name, with typed params and its fixed condition, as the caller (rights of POST /dbs/{db}/query; a field they may not read in clear shows ***). Answered as POST /dbs/{db}/query is; a held answer is paged by next. 404 query.not_found for an unknown name. |
| `appGetReport` | `GET /api/v1/dbs/{db}/apps/{app}/reports/{name}` | read | role user or higher in the database | A report of the app's menu: its label, the form whose row scope limits it (scope_form) and the parameters it asks for. A report the app does not list is 404 report.not_found. |
| `appRunReport` | `POST /api/v1/dbs/{db}/apps/{app}/reports/{name}/run` | read | role user or higher in the database | Run a report of the app's menu as the caller (their grants; masked fields masked; the scope_form's row scope added when the entry names one) and answer text/html, text/csv, text/plain or application/pdf. |
| `printReport` | `POST /api/v1/dbs/{db}/reports/{name}/print` | create | role developer or higher in the database | Run a report as the caller (the same run as .../run: grants, masking, audit) and print its PDF on a printer the database names: {printer, copies, duplex, params}. Audited: who, report, printer, pages, never the content. 409 report.printing_off when no printer is named. |
| `appPrintReport` | `POST /api/v1/dbs/{db}/apps/{app}/reports/{name}/print` | create | role user or higher in the database | Print a report of the app's menu as the caller (their grants; masked fields masked; the scope_form's row scope added when the entry names one) on a printer the database names: {printer, copies, duplex, params}. Audited as a run and a print. |
| `getPrinters` | `GET /api/v1/dbs/{db}/printers` | read | role user or higher in the database | The printers reports may be printed on in this database, by the name people use (empty, enabled false, as delivered: printing is off). |
| `getPrintJob` | `GET /api/v1/dbs/{db}/printers/{printer}/jobs/{job}` | read | role user or higher in the database | What a print job is doing: queued, printing, done or failed, with the printer's own reason. |
| `getAdminPrinters` | `GET /api/v1/dbs/{db}/admin/printers` | read | the admin role, in admin mode (elevated); the database must exist | The printers of the database with the CUPS queue of each: the list an elevated admin keeps (the setting report_printers). Empty as delivered. |
| `putAdminPrinters` | `PUT /api/v1/dbs/{db}/admin/printers` | update | the admin role, in admin mode (elevated); the database must exist | Replace the printers the database may print reports on: {printers: [{queue, name}]}; an empty list turns printing off. An audited change of the setting report_printers. |
| `listApps` | `GET /api/v1/dbs/{db}/apps` | read | role user or higher in the database | The apps the caller may use (published to them by an admin, in a database whose apps_enabled is on). Answers 503 app.paused during maintenance. |
| `setPreferences` | `PATCH /api/v1/system/session/preferences` | update | a signed-in person (a cookie session); never an API token | Set the signed-in person's own interface language and locale (BCP 47 tags such as en, fr or fr-CA; null or an empty text clears one, and the studio then follows the browser). Any role; a cookie session only. Both are returned by GET /system/session and GET /system/session/access. |
| `myAccess` | `GET /api/v1/system/session/access` | read | a signed-in person (a cookie session); never an API token | What the signed-in person may do and why, read only: role, admin mode, the AI flag, and per database the role, narrowed files, encrypted fields readable in clear and the settings that matter. Grants and changes nothing. |
| `grantTargets` | `GET /api/v1/dbs/{db}/grant-targets` | read | the admin role, in admin mode (elevated); the database must exist | The files of a database with each file's encrypted fields and their names: what a grant may narrow or decrypt (an admin in admin mode, who may hold no grant there and so has no developer's view). |
| `getApp` | `GET /api/v1/dbs/{db}/apps/{app}` | read | role user or higher in the database | The resolved app: its menu and each form as frozen at deploy time - fields, capabilities (what the caller's grants leave of what the form allows), sections, rules. An app the caller may not see is 404 app.not_found. |
| `getAudience` | `GET /api/v1/dbs/{db}/apps/{app}/audience` | read | the admin role, in admin mode (elevated); the database must exist | The audience of an app and, shown first, exactly what it reaches: the forms, fields, capabilities and handlers with their RUNS AS and CALL closure; and what an audience member could not use. |
| `putAudience` | `PUT /api/v1/dbs/{db}/apps/{app}/audience` | update | the admin role, in admin mode (elevated); the database must exist | Choose who sees an app, by role in this database and / or by person (audited; effective at once on the live version). Refused, with the list, when a member's grants could not read a form's file or run a saved query of the app. Empty lists withdraw the app. |
| `appListRecords` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/records` | read | role user or higher in the database | The form's records inside its row scope: only the form's fields, masked as the caller sees them, each with its keyed ETag. q, sort and filter.FIELD touch only visible, unmasked form fields (anything else: 400 form.field_not_on_form). |
| `appGetRecord` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/records/{id}` | read | role user or higher in the database | One record of the form (404 outside the row scope), with its keyed ETag; the form's load handler's output, filtered to the form's visible fields, comes as `loaded`. |
| `appPutRecord` | `PUT /api/v1/dbs/{db}/apps/{app}/forms/{form}/records/{id}` | update | role user or higher in the database | Create (If-None-Match: *, if the form allows create) or update (If-Match with the keyed ETag, if it allows update). Only the form's writable fields are taken; readonly and require rules are enforced; the save handler runs in the same transaction (a refusal rolls it back: 422 handler.refused). |
| `appPatchRecord` | `PATCH /api/v1/dbs/{db}/apps/{app}/forms/{form}/records/{id}` | update | role user or higher in the database | Change the fields sent and leave the others (If-Match with the keyed ETag, if the form allows update). Only the form's writable fields are taken; readonly and require rules are enforced; the save handler runs in the same transaction. |
| `appDeleteRecord` | `DELETE /api/v1/dbs/{db}/apps/{app}/forms/{form}/records/{id}` | delete | role user or higher in the database | Delete (if the form allows delete and the caller holds the delete right); If-Match with the keyed ETag is required. |
| `appBatch` | `POST /api/v1/dbs/{db}/apps/{app}/forms/{form}/records/batch` | create | role user or higher in the database | Up to 1000 writes (paste), each with its ETag (or create: true), as ONE transaction (atomic: true, the default: nothing is written if one fails) or one by one with a result each. |
| `appLookup` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/lookup/{field}` | read | role user or higher in the database | The lookup of a ref field: at most 20 ids of the target file with its title field only, under the caller's read grant on the target. |
| `appRunQuery` | `POST /api/v1/dbs/{db}/apps/{app}/queries/{query}/run` | read | role user or higher in the database | Run a saved query of the app with typed params, its fixed condition and the caller's grants; a large answer is held under a result id bound to this session. ?format=csv exports. |
| `appResults` | `GET /api/v1/dbs/{db}/apps/{app}/results/{id}` | read | role user or higher in the database | A page of a held app query answer; another session's result id is 404. |
| `appTableQuery` | `POST /api/v1/dbs/{db}/apps/{app}/forms/{form}/table` | read | role user or higher in the database | A page of the form's rows for the table control: sort, filters, q on visible, unmasked, unencrypted fields only. The count is exact up to the table_count_cap setting (the list is held: offset), capped above it (MAC'd cursor, seek) or unknown. Also ids, totals, break; see the API guide. |
| `appTableDistinct` | `POST /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/distinct` | read | role user or higher in the database | The distinct values of a column with their counts, inside the row scope and the given filters, at most `page_size` (default 100, largest 1000): `capped` says more exist, `too_many` that the engine stopped. A hidden, masked, encrypted or multivalued column is refused. |
| `appTableHeld` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/held/{held}` | read | role user or higher in the database | A page of a held result (cursor and page_size, 1 to 500, 50 when left out); a held result belongs to the session that made it (404 table.held_gone otherwise, or when it expired after 15 minutes). |
| `appTableRelease` | `DELETE /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/held/{held}` | read | role user or higher in the database | Release a held result (its quota is per session). |
| `appTableLayoutGet` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/layout` | read | role user or higher in the database | The person's own layout of this table (columns, widths, frozen leading columns), or null. |
| `appTableLayoutPut` | `PUT /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/layout` | update | role user or higher in the database | Remember the person's layout of this table: columns (visible form fields, in order), widths in pixels (48 to 1200), frozen (0 to 5). |
| `appTableLayoutDelete` | `DELETE /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/layout` | delete | role user or higher in the database | Forget the person's layout of this table. |
| `appTableViews` | `GET /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/views` | read | role user or higher in the database | The saved views of this table: the app's (saved by a developer for everyone) and the person's own; can_save_for_app says whether the caller may save one for the app. |
| `appTableViewPut` | `PUT /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/views/{view}` | update | role user or higher in the database | Save a view (title, sort, filters, q, columns) under a name of a-z, 0-9, - and _; scope person (default) or app (a developer only: 403 table.view_app_forbidden). The sort and filters are checked as a query is: a hidden, masked or encrypted field is refused. |
| `appTableViewDelete` | `DELETE /api/v1/dbs/{db}/apps/{app}/forms/{form}/table/views/{view}` | delete | role user or higher in the database | Remove a saved view of the person's (or, with scope=app, of the app: a developer only). |
| `bulkPlan` | `POST /api/v1/dbs/{db}/bulk/plan` | create | a developer in the database, or the admin role in admin mode (elevated); never a user | Plan a bulk update of one file: where and set (constants only), or rows (up to 1000 of {id, fields, if_match}, for a paste). Counts, a masked before / after sample, rows already changed listed as conflicts, and a MAC'd single-use plan token bound to the caller for 15 minutes. |
| `bulkRun` | `POST /api/v1/dbs/{db}/bulk/{plan}/run` | create | a developer in the database, or the admin role in admin mode (elevated); never a user | Run a plan: refused when the selection changed (409 bulk.selection_changed) or the token was changed, expired or another caller's; each record is written with its ETag as the caller sees it; triggers and checked rules fire; conflicts and refusals listed; undo record {undo} keeps the before-images. |
| `bulkUndo` | `POST /api/v1/dbs/{db}/bulk/{id}/undo` | create | a developer in the database, or the admin role in admin mode (elevated); never a user | Undo a run: only the person who ran it or an admin in admin mode; restores the records whose version is still the run's and lists the rest. |
| `listAgentApprovals` | `GET /api/v1/dbs/{db}/approvals` | read | a signed-in person (a cookie session); never an API token | The caller's own pending and decided approvals of AI agents' acts, newest first. Each carries a server-built text description of exactly what will happen, the agent's token and its client's own words (unverified). |
| `batchAgentApprovals` | `POST /api/v1/dbs/{db}/approvals/batch` | create | a signed-in person (a cookie session); never an API token | Approve or reject a list of the caller's own approvals ({action, ids}, at most 100); each item is checked and decided on its own and the answer says item by item what came of it. |
| `getAgentApproval` | `GET /api/v1/dbs/{db}/approvals/{id}` | read | a signed-in person (a cookie session); never an API token | One approval of an agent's act: its description, state and, once decided, the result. Its person sees it; an admin in admin mode may too. |
| `approveAgentApproval` | `POST /api/v1/dbs/{db}/approvals/{id}/approve` | create | a signed-in person (a cookie session); never an API token | Approve a pending approval: the stored request is made once, as the person, through the router with the ETag captured when the agent asked; the result is kept on the approval. Only its person; a changed, expired or decided approval is refused. |
| `rejectAgentApproval` | `POST /api/v1/dbs/{db}/approvals/{id}/reject` | create | a signed-in person (a cookie session); never an API token | Reject a pending approval; nothing is done. Its person, or an admin in admin mode. |
| `listSessions` | `GET /api/v1/system/sessions` | read | the admin role, in admin mode (elevated) | Every session of the server (an admin in admin mode): who, from where, since when, in admin mode or not, how many locks. |
| `endSession` | `DELETE /api/v1/system/sessions/{id}` | delete | the admin role, in admin mode (elevated) | End a session (its locks are released); audited. |
| `listLocks` | `GET /api/v1/dbs/{db}/locks` | read | a developer in the database, or the admin role in admin mode (elevated); never a user | The caller's own locks in the database; with all=true (an admin in admin mode) every lock, with its holder. |
| `listAiProviders` | `GET /api/v1/system/ai/providers` | read | the admin role, in admin mode (elevated) | The AI providers an admin configured and the helper's limits. A key is never returned: only whether one is set and its last four characters. An https provider carries the Caddy route that reaches it. |
| `putAiProvider` | `PUT /api/v1/system/ai/providers/{provider}` | update | the admin role, in admin mode (elevated) | Add or replace an AI provider: kind (anthropic, openai, ollama), address, model, key (sealed under the master key; omit it to keep the old one, null to remove it) and the two statements shown wherever it is chosen: where data is processed and its training terms. |
| `deleteAiProvider` | `DELETE /api/v1/system/ai/providers/{provider}` | delete | the admin role, in admin mode (elevated) | Remove an AI provider and its sealed key. Refused while a database names it. |
| `getAiLimits` | `GET /api/v1/system/ai/limits` | read | the admin role, in admin mode (elevated) | The helper's limits: tokens per person per day, request and reply size, time out, longest answer, check rounds, and the loopback egress base through which https providers are reached. |
| `patchAiLimits` | `PATCH /api/v1/system/ai/limits` | update | the admin role, in admin mode (elevated) | Change the helper's limits; every value is checked first and the change is one audit entry with old and new values. |
| `getAiStanding` | `GET /api/v1/system/ai/standing` | read | the admin role, in admin mode (elevated) | The system's standing text, sent first with every helper request and never shown to anyone but an elevated admin here; says whether it is WebMV's default or the admin's own. |
| `putAiStanding` | `PUT /api/v1/system/ai/standing` | update | the admin role, in admin mode (elevated) | Replace the system's standing text (at most 4000 characters, any language). Refused when it holds anything shaped like a key, token or password assignment; the refusal is audited without the text. |
| `deleteAiStanding` | `DELETE /api/v1/system/ai/standing` | delete | the admin role, in admin mode (elevated) | Back to WebMV's shipped standing text. |
| `getAiDbSettings` | `GET /api/v1/dbs/{db}/ai/settings` | read | the admin role, in admin mode (elevated); the database must exist | A database's helper settings: on or off (off as delivered), the provider it names, whether it holds sensitive data, and whether an admin allowed an outside provider for it. |
| `patchAiDbSettings` | `PATCH /api/v1/dbs/{db}/ai/settings` | update | the admin role, in admin mode (elevated); the database must exist | Turn the helper on for a database and name its provider (enabled, provider), and allow a provider that processes data outside this machine for a sensitive database (allow_outside: a documented loosening, audited). |
| `getAiDbStanding` | `GET /api/v1/dbs/{db}/ai/standing` | read | the admin role, in admin mode (elevated); the database must exist | The database's own standing text, sent after the system's with every helper request in this database; never shown to the people who ask. |
| `putAiDbStanding` | `PUT /api/v1/dbs/{db}/ai/standing` | update | the admin role, in admin mode (elevated); the database must exist | Set the database's standing text (at most 4000 characters; refused when it holds anything shaped like a key, token or password assignment). |
| `deleteAiDbStanding` | `DELETE /api/v1/dbs/{db}/ai/standing` | delete | the admin role, in admin mode (elevated); the database must exist | Remove the database's own standing text. |
| `aiStatus` | `GET /api/v1/dbs/{db}/ai` | read | role user or higher in the database | Whether the AI helper is available to the caller in this database and why not when it is not (the database's switch, the person's ai flag, the provider, sensitive data, today's tokens), with the provider's terms and the limits. Sends nothing to a provider. |
| `aiAsk` | `POST /api/v1/dbs/{db}/ai/ask` | read | a developer, or a user when the database's users_read_raw is on | Ask the data in plain words: the answer is a query tree and its sentence, shown and never run; run it with POST /dbs/{db}/query as yourself. With preview: true nothing is sent and the request is shown (the standing text only counted). |
| `aiExplain` | `POST /api/v1/dbs/{db}/ai/explain` | read | a developer, or a user when the database's users_read_raw is on | Explain an error, a refusal, a query plan or a field in plain words, from the catalog's descriptions of what the caller may read. The answer is text only. |
| `aiBasic` | `POST /api/v1/dbs/{db}/ai/basic` | read | role developer or higher in the database | Draft or fix BASIC: the model's program is checked by the compiler's checker and sent back for correction a bounded number of rounds. The answer holds the code, the findings and the diff; the helper saves nothing. |
| `llmsTxt` | `GET /llms.txt` | read | no sign-in | What WebMV is and where the agent door is, as plain text for AI agents. It names no database and holds no data. |
| `mcp` | `POST /mcp` | read | an API token of a developer whose ai and api flags are on, in a database whose ai_enabled and api_enabled settings are on; never a cookie session | The Model Context Protocol endpoint (version 2026-07-28, stateless Streamable HTTP): one JSON-RPC request per POST, read tools for a developer's AI agent and, for a token with a create, update, delete, run or deploy scope, tools that ask a person to approve a change. Not part of the JSON API. |
<!-- routes:end -->

## Not yet built

OAuth for MCP, PDF and spreadsheet query output, and rate limits tuned by setting (the design has fixed rate limits on sign-in and the API; their behaviour was not
tested). **Planned**, not in the program yet: saved (permanent) lists, computed fields in the catalog and in queries, importing an
SD dictionary and `catalog suggest` through the catalog changes, and the blind index for encrypted equality.
