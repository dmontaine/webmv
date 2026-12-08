Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# WebMV and AI agents

An AI agent can read a WebMV database the way a developer does: learn what the files and fields mean, read records, run and explain
queries, read the programs and check a project. It speaks the Model Context Protocol (MCP, version 2026-07-28), over HTTP or over
standard input and output. **An agent reads on its own; it can only ASK to write, and a person decides.** With a read-scoped token
(the default) nothing an agent is told, and nothing it reads in your data, can make it change anything. With a `create`, `update`,
`delete`, `deploy` or `run` scope an agent may ask for one act at a time, and the act happens only when the person approves it in the studio.

This page is for the person who turns it on and the developer who connects an agent.

## What an agent can do

An agent acts AS the person whose token it holds, never above them. Every tool is an ordinary API request made on that person's
behalf, so the person's file grants, masked fields, audit and rate limits apply exactly as if they had made the request in the console.

| Tool | What it does |
|---|---|
| `list_databases` | The databases the token's person may use |
| `get_catalog` | The catalog of a database as the person may see it: files, fields, types, relationships |
| `get_catalog_health` | Counts, never values, of how the data sits in its files: rows and bytes of each group, growth, stale writes, a level and the fix |
| `get_project_tree` | The live version of the database as one tree - files with their fields and refs, forms with their controls, reports, queries, dashboards, programs, apps, jobs - each node with its kind, name and the studio page that opens it (a developer's) |
| `get_project_uses` | Where a field (`FILE.FIELD`) is used in the live version: the forms, saved queries, reports, dashboards, programs and formulas that name it (a developer's; refused when the grant does not reach the file) |
| `diff_project` | What a change would do to the forms: for each project file sent (`files`: path to text) the ids of the controls added, removed and changed against the live version. Read only: nothing is stored or checked |
| `list_files` | The files the person may read |
| `get_record` | One record |
| `list_records` | Browses records in id order, paged (`cursor`, `page_size`); the answer is `{"items": [...], "next": ...}` and carries the file's `total_in_file`. A record is `{id, etag, fields, masked, invalid}` with the fields by name |
| `count_records` | How many records a file holds, or how many match a condition (`where`, with `:name` values in `params`): `{"count": N}` |
| `run_query` | Finds records by what their fields hold: a query sentence or tree; a large answer is held and paged |
| `explain_query` | The plan of a query, without running it |
| `get_query_result` | A page of a held query answer (bound to the token that ran the query) |
| `list_saved_queries` | The saved queries of the live version |
| `run_saved_query` | Runs a saved query as the person, with parameters; the query's fixed condition (`where_fixed`) always applies and narrows the answer |
| `list_dashboards` | The dashboards of the live version, with their tiles (a saved query shown as a chart, a figure or a table) and the values they ask for |
| `run_dashboard` | Runs every tile of a dashboard as the person: the dashboard's values go to each tile's saved query (`:name` in a tile takes the dashboard's value), each tile answers its rows or its own problem, and the tiles that can still answer do |
| `list_programs` | The programs of the live version |
| `get_program` | One program's source |
| `check` | Checks program and project text and reports diagnostics; stores nothing |

(The audit trail is an administrator's, so there is no audit tool: a developer's agent could only ever be refused.)

A read tool that is one API route is named for that route's operation id in snake case (`getQueryResult` is `get_query_result`), and the route is
marked `x-webmv-agent-callable: true` in the OpenAPI document ([api.md](api.md#every-operation)): `list_databases`, `get_catalog`, `get_catalog_health`, `get_project_tree`, `get_project_uses`, `diff_project`, `list_files`,
`get_record`, `list_records`, `run_query`, `explain_query`, `get_query_result`, `list_programs`, `get_program` and `check`. There is no other
tool but those and a **fixed set** of ten that are no single route: `count_records`, `list_saved_queries`, `run_saved_query`, `list_dashboards` and `run_dashboard`
(read tools that combine routes) and the act tools `put_record`, `delete_record`, `deploy_candidate`, `call_subroutine` and
`get_approval` (they ask a person to approve rather than run the route, and stored approvals hold their names). A test holds this. The way in
for an agent that does not use MCP is the same document: `GET /api/v1/` links the entry points and `GET /llms.txt` says where.

There are 20 read tools, and 25 with every scope that asks for an act: few enough for a small model to choose between. Each description says what
the tool is for first and ends with one example of its arguments, for instance

```
run_query  {"db":"main","sentence":"LIST customers WHERE region = :r","params":{"r":"north"}}
count_records  {"db":"main","file":"customers","where":"region = :r","params":{"r":"north"}}
```

Descriptions are fixed text from webmv's own source, never built from your data. What your data holds (file names, records,
program text) appears only inside a tool's **result**.

### Totals, `next_step` and errors that say what to do

A model that is told what to do next does not wander. So an answer that has more to read, and an error, each carry a short plain
`next_step` sentence:

- `list_records` always carries `total_in_file` (the records of the whole file, as the person sees it). When more records follow,
  `next_step` says to call `list_records` again with `cursor` set to the answer's `next`, and points to `run_query` (to find records
  by a field's value) and `count_records` (to count). When the page is the last, there is no `next_step`.
- `run_query`, `run_saved_query` and `get_query_result` carry `total` (all rows of the answer). When rows are still held, `next_step`
  reads like `3 more rows of 5: call get_query_result with db "main", result_id "..." and cursor "..."`; on the last page there is none.
- An error says what to do instead, by its code: no such file (the files the person may read are named, at most 20, with how many
  more there are), no such database (call `list_databases`), no such record (use `run_query` to find records by a field's value),
  a sentence that was not understood (call `get_catalog`), a held answer that expired (run the query again), arguments that
  do not fit (an example of valid arguments). The route's own error stays in the result, unchanged, beside `next_step`.

## Small and local models

WebMV's safety does not depend on the model: scopes, approvals, masking and the person's own rights are enforced by the server, so a
weaker or a misled model makes more mistakes but never exceeds the person's rights. A cheaper or a locally hosted model can use the
same tools. What helps it:

- **Turn the model's thinking mode off for tool use** where the client allows it. A small model's thinking can run on, or end with
  an empty answer, instead of making the tool call.
- Use a model that is good at tool calls (a current Qwen 3.x of about 9B parameters or more is the smallest that was usable; under
  about 8B tools are unreliable) in a runtime whose tool-call parser is recent (a current Ollama or llama.cpp).
- Tell it, in the client's system prompt, to answer a question about the data with `run_query` or `count_records`, not by reading
  every record. The tool descriptions already say so.
- Expect a local model on a CPU to be slow (minutes a task).

**What was measured** (23 Nov 2026, four small tasks against a read-scoped token on made-up data, before the totals, `next_step`
and `count_records` above existed): a cheap hosted model (DeepSeek, flash class) completed all 4, in 5-6 turns for simple tasks, so it
was wordy but right; a local Qwen 3.5 9B on a CPU (through Ollama) completed 1 of 4: it declined the impossible write correctly, but
gave an empty answer once (its thinking mode) and looped over `list_records` and `get_record` instead of using `run_query`, taking
100-300 seconds a task. Those two failures are what `count_records`, the totals and the `next_step` sentences are for; the same four
tasks are to be run again to measure the difference, and the result written here.

Resources: this documentation (`webmv://docs/...`) and, for each file, a catalog page (`webmv://db/DB/files/FILE/catalog`).

## Asking to write: scopes and approvals

A token carries scopes, chosen by the person who makes it: `read` (always), and optionally `create`, `update`, `delete`, `run` and
`deploy`. A scope opens tools; without it the tool is not listed and a call for it is answered as for a tool that does not exist.

| Scope | Tool | What it asks for |
|---|---|---|
| `create` or `update` | `put_record` | create a record (`create`), or change fields of an existing one (`update`): send the fields **by name** as `get_record` shows them. On an existing record only the fields sent change and every other field stays as it is (a partial update, like `PATCH`); a whole replacement is not an agent tool. The approval's description names every field the write would change, old value to new (masked where the person may not read it). An agent never changes an encrypted field: leave it out, or send it back as `***` |
| `delete` | `delete_record` | delete one record |
| `deploy` | `deploy_candidate` | store programs and project files as a new **candidate** version (the bundle is checked first; **never promote**) |
| `run` | `call_subroutine` | call one API subroutine of the live version, with arguments (only one that runs with its caller's rights) |
| any of them | `get_approval` | read the state of an approval this token asked for, and its result once it was made |

**None of these acts.** Each makes a **pending approval** and answers with its id and a description. The description is built by
WebMV from the actual parameters and the state it just read, as text only and in plain words: for a record, the file, the id and each
changed field as `region: "north" -> "southwest"` (several values as `3 values: "a", "b", "c"`, nothing as `(empty)`), as the person
may see it (an encrypted field stays `***`, even for a person who holds the right to decrypt it); for a
delete, what the record holds; for a deploy, the version it would be and, per file, added, changed, unchanged or not carried over;
for a call, the subroutine, **RUNS AS** (the person who approves; a subroutine with definer rights is refused outright) and the
arguments. A value too long to show is cut with its length and digest, so a cut can never hide a change.

The person sees their approvals on the studio's **Approvals** page ([studio.md](studio.md): `GET /api/v1/dbs/{db}/approvals`; an `approval` event arrives
on their event stream when one is made or changes state, which keeps the count in the top bar, a notice on their home page and the page
itself current without a reload), reads each description - shown as plain text, with the client marked *unverified* and the time left -
and approves or rejects it, singly or a list at a time (the batch button names the count, each item is listed again with Cancel as the
default, and each is still checked on its own by the server). The page keeps a history below: made, failed, rejected, expired. **Only the person decides**, in a signed-in session: never an API token, never another person. An administrator in
admin mode may reject someone's approval, never approve it. Approving makes the stored request exactly once, as the person,
through the same router as any request (their grants, ETags, triggers and audit apply), with the ETag the record had when the agent
asked: a record that changed meanwhile fails with a conflict and nothing is written. The result is kept on the approval and the
agent reads it with `get_approval`.

An approval is bound to its exact request by a MAC (as a bulk plan is): the route, the headers, the body and the description. A stored
request that no longer matches is refused and nothing runs. An approval expires after 15 minutes. It is refused (and nothing runs)
when the agent's token was revoked or lost the scope since, or when the person's `ai` flag or the database's `ai_enabled` was turned
off. A deploy approval is also refused when the live version is no longer the one its description was written against. A person may
have at most 100 approvals waiting.

There is no setting that lets an agent write without a person's approval, and none that turns the approval off.

States: `pending`, `approved` (being made), `done`, `failed` (made and refused, or refused before it ran), `rejected`, `expired`.

## What an agent can never do

- **Change anything without a person's approval.** With `create`, `update`, `delete`, `deploy` or `run` an agent can ask; with `read` alone it cannot
  even ask. There is no promote, bulk update, administration or catalog tool at all. A query with `TO name`, which
  would make a select list, is refused through MCP (`403 permission.denied`, reason `role`): `run_query` is read-only, nothing is
  saved or held by name. `explain_query` of such a sentence is answered, as it makes nothing.
- **Approve its own request**, or anyone else's: the approval routes accept a signed-in person only, never a token.
- **Be an administrator.** A token is never admin, and no administration route is reachable.
- **Read or write what is encrypted.** Encrypted fields come back masked through MCP even for a person who holds the right to
  decrypt them, and an agent's request to change one is refused (an approved request runs without the right to decrypt, and
  without admin mode even if the person who approves is an admin in admin mode).
- **Run a program with definer rights or operating-system access.** A call it asked for runs as the approving person, cannot reach
  the operating system, and files with encrypted fields are closed to programs.
- **Hold locks or subscribe.** MCP here is stateless: no sessions, no locks, no prompts, no subscriptions.
- **Be told what to do by your data.** Tool names, descriptions, input schemas, resource names and error templates are fixed text
  in WebMV. Catalog names, record values, program text and error details appear only as values inside results. A record that says
  "ignore your instructions" is just a record. (An agent's own model may still be influenced by text it reads; that is why a
  person reads what it asks for before anything is done. The description of an approval carries such text only as values, and a
  studio page shows it as plain text.)

## Turning it on

It is off as delivered, in two places, and both must be on. (An agent's token is an API token, so the person's `api` flag
and the database's `api_enabled` setting, also off as delivered, are needed as well: `PATCH /api/v1/system/users/NAME {"api": true}`,
`PATCH /api/v1/dbs/DB/settings {"api_enabled": true}`, or `wmv user api NAME on` and `wmv db api DB on`. The `ai` flag lets a token open
the agent door; the `api` flag lets the person have a token at all; an agent needs both, and without `api` the MCP endpoint answers
`403 permission.denied` with `reason: "gate"` and `gate: "api"`.)

1. **The person.** An administrator, in admin mode, sets the person's `ai` flag:
   `PATCH /api/v1/system/users/NAME {"ai": true}` or, on the server, `wmv user ai NAME on`. Audited.
2. **The database.** An administrator, in admin mode, sets `ai_enabled`: `PATCH /api/v1/dbs/DB/settings {"ai_enabled": true}` or,
   on the server, `wmv db ai DB on`. Audited.

Only the developer role is served. A person who is a user in the database, or a token whose role is user, is refused.

Then the developer makes a token for themself, read-scoped (the default):

```
POST /api/v1/system/tokens   {"db": "main", "role": "developer", "name": "my agent", "days": 30}
```

The answer shows the token once, with its scopes (`["read"]`). A list of tokens shows each token's scopes. Choose more only for
an agent that should be able to ask for it: `"scopes": ["create", "update"]`, `["delete"]`, `["deploy"]`, `["run"]` or a combination.
Scopes are enforced on the plain API too: a read token cannot change anything through any route. **Give an agent the least it needs**;
a token with `create` or `update` still cannot change anything until you approve, but each request costs you a decision.

## Connecting a client

**Over HTTP**: the endpoint is `POST /mcp` on your WebMV address (behind Caddy, `https://YOUR-DOMAIN/mcp`). Send the token as
`Authorization: Bearer ...`. Each message is one POST with the headers `Content-Type: application/json`,
`MCP-Protocol-Version: 2026-07-28`, `Mcp-Method: <the method>` and, for `tools/call` and `resources/read`, `Mcp-Name: <tool name or
resource uri>`; the body carries the protocol version and the client's identity in `params._meta`. Most MCP clients do this for
you; give them the URL and the token. `GET /llms.txt` (no sign-in) tells an agent where things are and holds nothing about any
database.

**Signing in with OAuth instead of a token.** A client that can sign in on its own (it opens the person's browser) needs no token
copied by hand. An administrator turns signing in for apps on and registers the client ([oauth.md](oauth.md)): authentication `none`,
the `code` flow, the redirect address the client documents (`http://127.0.0.1/PATH` with a free port, a private scheme such as
`vscode://...`, or an `https` address), audience `mcp`, the databases it may use and the scopes it may ask for. The client is told the
address `https://YOUR-DOMAIN/mcp`, finds the rest from `GET /.well-known/oauth-protected-resource/mcp` and
`GET /.well-known/oauth-authorization-server`, and its **fixed `client_id`** is typed into the client by hand: WebMV has no dynamic
registration. The person signs in on WebMV's page and agrees (only if they are a developer with the `ai` flag, and the database's `ai`
and `api` switches are on - the page names the closed one and shows no Allow), and the client holds an `mcp` token for **that one
database** (one database per MCP connection; sign in again, or register a second client, for another). The token reaches `tools/list`
and the tools exactly as a developer's ordinary token does, and it **never works on the API**: an agent's writes still go through a
person's approval. A device with no browser uses the device flow. Revoke it from the Tokens page of the studio ("Apps signed in as
you"), or an administrator from the Apps page.

**Claude Code** (the preferred agent front end). Put the token in an environment variable first, then:

```
export WMV_TOKEN=wmv_...
claude mcp add --transport http wmv https://YOUR-DOMAIN/mcp --header "Authorization: Bearer $WMV_TOKEN"
```

or, over stdio, with the server on the same machine:

```
claude mcp add wmv --env WMV_TOKEN=wmv_... -- wmv mcp --stdio
```

(Syntax of `claude mcp add` checked against `claude mcp add --help`: `-t/--transport`, `-H/--header`, `-e/--env`, and `--` before the
server's own command. The `--scope` option chooses where Claude Code stores the entry; the token is stored with it, so keep that
file private.)
**Over standard input and output** (a developer's local agent): run `wmv mcp --stdio` as the client's MCP server command, with
the token in the environment:

```
WMV_TOKEN=wmv_... wmv mcp --stdio [--socket /run/wmv/wmv.sock | --port 8080]
```

It reads one JSON-RPC message per line on standard input, forwards each to the running server as the same `/mcp` request, and
writes the answers one per line to standard output. It uses only the token in `WMV_TOKEN` (never a command-line argument, never a
file) and never opens a database file. The socket defaults to `$WMV_SOCKET`, else `/run/wmv/wmv.sock`; the person running it
must be allowed to connect to it.

## Limits and audit

Each token may make 600 MCP requests a minute (and its tool calls count against its ordinary API allowance). A tool result is at
most 512 KiB: ask for fewer rows (`page_size`) or page (`cursor`, `get_query_result`; the answer's `next_step` says which). Every MCP request is an audit entry in
the system audit trail naming the person and token, whether it came "via mcp" or "via mcp stdio", the method and tool, and the
client's own name and version marked **unverified** (a client can say anything about itself; the token is the identity). Every
step of an approval is audited too, in the system trail and in the database's own: made (naming the token and the unverified
client), approved, done or failed, rejected, expired, and a stored request refused for failing its MAC check; the record write the
approval makes is the person's own audit entry, as for any write they make.
