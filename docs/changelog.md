Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Changelog

What changed between releases, for the people and programs that use WebMV (called tfmd before 2 December 2026). This page is the one place in the documentation where the
**old** words are written down: every other page speaks only the current API. Each entry lists the changes as *old -> new*, so that a
program or a note written for an earlier release can be brought up to date by reading down the list.

## A refused change names only what you may read (df74, 9 Dec 2026)

**Fixed (DF-74, security):** a refused delete or change of a referred-to record named the referring files and up to five of their ids even when you may not read
those files, and a write of a checked ref told you whether an id exists in a file you may not read. Now the refusal names only the referrers in files you may read
and says `and records in files you may not read` for the rest (no file, id, field or number); a checked ref you add or change to a file you may not read is
`403 permission.denied` with the new reason `ref` (`params.file`, `params.field`), whether or not the id exists - clearing a ref, or leaving one as stored, is never
refused. **Changed:** the unique rule says `already held by another record` when you may not read the file; a stored computed field that cannot be computed
says `FILE ID: FIELD could not be computed - wmv catalog check shows why` (the reason is in the server's log). In a program the refusal is `sys.permission.denied`.

## Bulk plans: the digest as you see it, and a run that leaves an encrypted field alone (df72, 9 Dec 2026)

**Fixed (DF-73, data integrity):** a bulk run over a file with an encrypted field sealed the field a second time for a caller who may decrypt it (read back, it
showed the first ciphertext as its text), and wrote nothing for a caller who may not (every record `rejected`, `permission.denied`). A run and an undo now leave
every encrypted field as it is stored, whoever acts. A field sealed twice by an earlier build is repaired by that run's own undo, as before.
**Fixed (DF-72, security):** `selection_digest` (both forms of a plan, and the digest inside the plan token) was a hash of each record's stored bytes - it moved when a
field you may not read changed, and could be worked out offline. It is now a keyed value over each record as you see it. **Changed:** a change to a field you may not read between the plan and
the run is no longer a conflict (it is kept); an undo puts back only the fields the run set, onto the record as it is now, and lists a record as a conflict when a set
field changed since the run (a change to another field alone no longer blocks it). **Old plan tokens are refused** (`409 bulk.selection_changed`; a rows plan `409 bulk.plan_gone`):
plan again. An undo record made by an earlier build is undone as before until it expires.

## The administrator of one database, the deployer, and a second-factor code for a wide give (authz-b2, 9 Dec 2026)

**Added:** `db_admin` on a person in `GET /system/session`, whoami and `GET /system/users/{name}/db-admin` (always present, an empty list when none);
`GET /system/users/{name}/db-admin`, `PUT` and `DELETE /system/users/{name}/db-admin/{db}` (If-Match; the `PUT` takes `confirm_name` and `step_up`);
the sentence `grant db_admin of main to pat`; `promote: true` on a developer's grant (the **deployer**) and the `deployer` preset; the member
`step_up: {"code": "NNNNNN"}` on the routes that can give a wide right; the system setting `rights.second_person` (`self` or `required`, delivered `self`);
the marks `x-webmv-db-admin` and `x-webmv-wide` in the OpenAPI document; the problems `rights.invalid` (422) and `db_admin.not_held` (404), the
reasons `step_up` and `second_person` of 403; `wmv user db-admin NAME --db DB --give|--take`, `wmv user grant ... --promote`; jobs made through a token or an
app remember it (`made_by`, `suspended`) and the run reason `job.token_gone`; `step_up` on the role routes (system and per database);
who acted on a person in the last 24 hours (the puppet rule) is kept apart from the person's record, so no user record, answer or ETag carries it.
`GET /system/session/access` does not carry `db_admin` (the session, `whoami` and the user objects do). A skipped job run is recorded every time
with the code `job.skipped.door_off` and `params.cause` (`person_api`, `db_api`, `oauth_client`); the audit has one entry for each change of cause.
**Also changed:** `GET /dbs` for a person with `db_admin` and no system privilege lists their databases and those their grants reach, not every
database; a `db_admin` who does not hold `grants_admin` may only narrow an app's audience; a `db_admin` has no data arm (bulk plans and runs
follow their own grant) and sees another person's operation as state and counts only.
**A deliberate change:** a grant that names files no longer refuses rights on files made later (`default_files` beside named files was 422 `rights.wide`;
it is allowed). Giving `decrypt`, `os`, `promote`, the admin role, an admin privilege or db_admin through the API now also takes a fresh
second-factor code in `step_up` (one code, one act: a second wide give within the same 30 seconds needs the next code), and a wide give needs
`admin_grants_admin`. Nothing is stored for a person who has none of the new members.

## The admin role split into twelve admin privileges (authz-b1, 8 Dec 2026)

**Added:** `admin_privileges` (a list of the twelve names) on a person in `GET /system/users`, `GET /system/session`, whoami (sessions only) and
`wmv user list --format json`; `GET` and `PUT /system/users/{name}/admin-privileges` (If-Match, `?preview=true`); the sentences `grant admin NAMES to
pat` and `revoke PRESET from pat`; `wmv user admin NAME --privileges a,b | --all | --none`; `x-webmv-admin-privilege` on each admin door in the OpenAPI
document; the refusal reason `privilege` (403 `permission.denied`; the detail names the privilege); 409 `admin.last_holder`; 422 `admin.privilege_unknown`
and `admin.service_user`; audit entries `admin.privileges_changed`, `admin.loosen`, `admin.self_widened`.
**Unchanged:** a person holding all twelve, a person holding none and every token answer every route as before; `role: admin` and `role: none` mean
all twelve and none. A stored administrator reads as holding all twelve; opening the store writes nothing, and the set is written with the person's next change.
**New and stricter (for a partial administrator only):** see security.md section 4. **Stricter for everyone:** a change that would leave no usable
holder of `admin_grants_admin` is refused (409 `admin.last_holder`); a restore of the system keeps live people as they are and brings a person
who is absent back with no admin privileges and no admin password.

## Graded rights: roles, presets, previews and what a change takes away (authz-a, 8 Dec 2026)

**Added:** a grant may hold named roles (`roles`) and may say the rights on every other file and program (`default_files`,
`default_programs`); the rights a person holds are the union of the grant's own and each role's, shown as `effective` and `sources` in
My access and in `GET /system/users/{name}/rights`. Three presets (`read_only`, `read_write`, `developer`) are delivered and never edited.
Roles are made with `/system/roles` and `/dbs/{db}/roles` (and `wmv role`). `?preview=true` on a grant or role change says what is gained
and lost and writes nothing. `POST /system/rights/say` takes a sentence (`grant read_only on main to pat`). `wmv user list` shows the preset
word; `grant.changed` audit entries carry `gained` and `lost`.
**Unchanged for today's forms:** a grant PUT whose body has only `role`, `files`, `decrypt` and `os` replaces as it always did, and its answer is
today's; a new header `WebMV-Rights-Lost: true` says when rights went (`wmv user grant` with only `--file`, `--decrypt`, `--os` prints the losses
on the error output). `wmv user list`'s text is as before; the preset is in `--format json`.
**New and stricter (only for the new forms):** a grant PUT with `default_files`, `default_programs`, `roles` or `allow_lost`, and `wmv user grant`
with `--default-files`, `--default-programs` or `--role`, are refused with 409 `rights.would_lose`, listing what, unless they say `allow_lost: true`
(`--allow-lost`); so is an old-shape body when the stored grant holds a role or a default such a body could not have made. Every stored grant decides
exactly as before; a door that writes a grant now stores both defaults explicitly.
**Changed (tightening, jobs):** a job needs the run right on its program: asked when the job is made or changed (`wmv job schedule` too), at
every run for its owner (a refused run is recorded `error`, `sys.permission.denied`, and is not retried), and for the person who runs it by
hand (403 `grant`); an owner without the right is 409 `job.cannot_run`; the job list marks such a job `run_right_missing`.
**Changed:** deleting a role answers 200 with the role removed; a restore of the system keeps live roles and brings back only a role no
live role has the name of.

## The programs' side asks the same function: no visible change (authz-0b, 8 Dec 2026)

**Changed (internal):** what a program may read, write, delete or reach of the operating system, whose definer rights it runs with, the
person a job runs as and the file reads of the command line now ask the one function the API's doors ask. Nothing a caller or a program can
see differs: every status, problem `code` and `reason`, every `sys.*` error code and sentence a program is given, every audit entry, and the
order in which they are decided, are what they were.

## Every door asks one function: no visible change (authz-0a, 8 Dec 2026)

**Changed (internal):** the roles and rights checks of the API, the agent door, the sign-in for apps and the apps now all ask one function. Nothing
a caller can see differs: every status, problem `code` and `reason`, header, body and audit entry, and the order in which they are decided,
are what they were.

## What a `safe function` may do is a list of what is allowed (DF-50, 8 Dec 2026)

**Changed (DF-50):** old: a `safe function` was checked against a list of what it must not do (`print`, a file read ...), so a
`shared` variable, a call of a plain function or a clock function got by - new: the checker keeps a list of what is **allowed**
and refuses everything else, with one code, **B0274**, whose message says "statement", "call" or "read" (new wording; the code is the
old one). `wmv basic explain B0274` lists the allowed statements. The same list of pure functions serves a formula, a `where` and a
`safe function`.
**What a `safe function` can no longer do, and the route for each:** call a clock function (`today()`, `now()` ...: take the value once
and pass it in as an argument); call `has` (pass a list, or test before the call); follow a ref (`o.customer.name`: pass the value); call
a plain function (make it `safe`, or pass its answer in); read `session.*` or an `@` variable (pass the value); use a `shared` variable (pass the value in, and keep any total in the program).
A file read or write, a lock, a transaction and an operating-system statement were refused before and still are. `for each ... by KEY` and the value forms
of `sum`, `any`, `every` and `no` are ordinary expressions and may call any function; only a `where` and a formula are safe-only.
**New:** the run-time backstop **`sys.safe.violation`** (a `sys.*` code that no `try` or bare `catch` takes): a `safe` function that
reaches a file, a record, the operating system, an `execute` or a routine that is not `safe` (for example a module redeployed without
`safe`) stops there.
**New - compatibility:** a deployment promoted before DF-50 that holds a `safe function` only the new rules refuse is rebuilt with the
checker of its own day: the warning **B0282** "a safe function the checker of its deployment accepted", listed with the program's
problems (`GET /dbs/{db}/programs`, the deployment's answer), never held by `programs.on_catalog_break`, one DATABASE audit entry for each
program and each module. It **runs exactly as before** (a `shared` variable changed in a `where` still changes once for each record) and
a computed field over it keeps its answer, until a person makes the function safe and deploys again. A new deployment, the first promotion
of a version and `wmv basic check` are strict (B0274, HTTP 422 for the promotion). Stored computed-field values are not recomputed and
indexes are not dropped; an administrator decides. `wmv basic convert` never removes `safe` or rewrites a body; it lists each hit.

## A catalog change never takes a program out of the deployment (DF-55, 8 Dec 2026)

**Changed (DF-55) - a behaviour change:** old: after a catalog change the live deployment was compiled again against the new catalog and
a program that no longer compiled (a field it names dropped or renamed) was silently left out of the deployment - a call of it said
"unknown program" (`sys.program.not_found`) - new: the program **stays in the deployment as a held program**. It is listed in the
deployment's status and in `GET /dbs/{db}/programs` with `held: true` and its code, and a call of it - by the API, a job or another
program - stops with **`sys.program.broken`** (HTTP **409**, a new problem code) before anything runs, so nothing it would have written
before the failing line is written. A bare `catch` does not take it. It is released with no deploy step when the cause goes.
**Changed (DF-55):** the database setting **`programs.on_catalog_break`** (new): `hold` (as delivered, in every profile) as above, or
`run` - the program runs until the line that uses what is gone and stops there with `field.unknown` or `file.unknown`; *programs that
name a dropped or renamed field will run until the line that uses it, and may leave a partial update.* Changed by an administrator in
admin mode, audited.
**Changed (DF-55):** **adding never breaks**: a field named like a member (`o..len` with a field `len` added) no longer makes `o..len` a
**B0224** error, and a bare name in a `where` that matches a field added later no longer makes **B0111** - before, adding a field could
take a deployed program out of the deployment. A file made with the name of a variable or routine the program uses (**B0228**) is a
warning that never holds a program.
**Changed (DF-55):** every catalog change's answer (`POST /dbs/{db}/catalog/changes`, `POST /dbs/{db}/files`, `PATCH
/dbs/{db}/files/{file}`) carries **`affected_programs`** (new; `[]` when none): the programs of the live deployment it newly warned
or held, each `{name, code, line, held}`, plus `message` for a person who may read the file; and **`catalog_version`** (new, also on
`GET /dbs/{db}/catalog`). `GET /dbs/{db}/deployments/{version}` and the answer of a promotion carry **`catalog_problems`** (new). One
audit entry in the database's own audit is written for each program a change newly warned or held (code `catalog.program_affected`,
with `catalog_version`, the program, its code and `held` in `params`). A deploy, and the promotion of a version that was never live, are
still strict; promoting a version that was live before (a rollback) is promoted as the catalog leaves it, its held programs listed.

## A function may take `byref`, `byval` is a word again, only `byref` positions hand back (DF-49, DF-53, 8 Dec 2026)

**Changed (DF-49):** old: a `function` could not take `byref` (B0165 on an in-file function; B0254 on a whole-file function said to
return the value or make a subroutine, and `convert` only listed it), and a function called as a statement stopped the run
(`sys.program.not_found`) - new: a plain `function` takes `byref` exactly as a subroutine does, in the file, as a whole-file function
a program `use`s, and as a program of the project reached by `call`. A call `v = getnext(p)` leaves the answer in `v` and what the
function set the parameter to in `p`, stored as the call returns, before the answer is used (`y = x + f(x)` uses the old `x`,
`y = f(x) + x` the new one); a function that throws or is stopped hands nothing back; a variable that has no value yet may be given
to a `byref` parameter of a function (`ok = parse_line(line, out)`) with no "read but never assigned" finding. `call f(p)` runs the
function, hands back its `byref` parameters and drops the answer. B0254 on a whole-file function now carries the same fix as on a
subroutine - `wmv basic convert --write` writes `byref` before the parameters it assigns, which brings back what the old by-reference
rule handed to the caller. A `safe function` may not take `byref`: **B0277** (new). Words: a `byref` parameter is "handed back when the
routine returns" (copy in, copy out), no longer called an alias.
**Changed (DF-49):** `byval` is a word again: written before a parameter of any subroutine or function (not an `api` routine, B0169)
it means what an unmarked parameter means, for the reader, and a written mark always decides that parameter. **B0243** no longer
fires on `byval` (it still does for `in`, `out` and `inout` outside `api`); `convert` never removes a written `byval`, and `byval byref`
on one parameter is **B0279** (new). **B0278** (new, a warning): the same variable in two argument positions of one call with at least
one `byref` - the first `byref` parameter's value is kept.
**Corrected (DF-53):** a call that hands every variable back (a program of the project, a module's routine, `call @name`) gave a
by-value position's ORIGINAL value back, so `call t(a, a)` with `t(p, byref q)` left `a` unchanged; now only a `byref` position hands
a value back, on every kind of call. The corpus programs `getlistv`, `matwritecsv`, `osread`, `readcsvrow`, `readjsonrow` and
`valid_os_path` get their outputs back once converted.

## Arguments go by value everywhere, a `use`d whole-file routine too (DF-45, DF-42, DF-44, 8 Dec 2026)

**Changed (DF-45) - a behaviour change:** old: a whole-file `subroutine name(...)` or `function name(...)` file that a program `use`d
passed its arguments by reference, took the caller's variables for the names it assigned or read, and its `shared` names were the caller's
- while the same file called as a program of the project passed by value - new: it follows the rule of every routine. An argument goes
by value unless the parameter says `byref`; a name it assigns is its own; a name it only reads that is not a parameter is not the
caller's (the file checked alone says B0111, as it always did); a name the module's other routines reach with `shared` is one variable of
the module, not the caller's. A program that relied on a `use`d whole-file subroutine changing its argument now needs `byref` on that
parameter; **B0254** (`wmv basic check` on the module file) says so, now also for a parameter handed on to a `byref` parameter of a
routine in the same file, used as a `for` control variable or set through a field (`k<2> = ...`), and `wmv basic convert --write` writes the
`byref`. For a whole-file **function** B0254 says that a function returns one value (return it, or make it a subroutine with a `byref`
parameter) and carries no edit: `convert` lists it and never rewrites it. Programs compiled before this change that still carry the old
rule are read as by value too.
**Retired (DF-42):** **B0152** (an expression passed to a parameter the subroutine assigns) no longer fires: arguments go by value, so
the callee's assignment changes only its copy; **B0165** covers an expression passed to a `byref` parameter, **B0254** the callee. `wmv
basic explain B0152` says it is retired; it is in `retired_codes` of `describe`.
**Corrected (DF-42):** DF-32's entry below said "`call` passes arguments by reference"; it is "a `call` argument goes by value unless
the parameter says `byref`", and B0160's explanation, `docs/basic.md` and the WebMV BASIC skill say so too. B0169's title names only `byref`.
**Corrected (DF-44):** `ABORT` is no longer named as a way a run or a handler ends in `docs/basic.md` (it is removed: `stop` or `throw`),
and the multivalue-programmers guide no longer says kept saved lists are not built (`POST /dbs/{db}/results/{id}/save`).

## `execute query` and `execute command` are removed forms (DF-32, 8 Dec 2026)

**Changed (DF-32):** old: `execute query 'sentence'` and `execute command name with args` were refused as B0147 "EXECUTE QUERY / COMMAND
is not built yet" - new: they are not built at all, they are removed forms with codes of their own. `execute query 'sentence' [clauses]`
is **B0159** (error, `wmv basic check`): write `execute 'sentence'` with the same USING / CAPTURING / RETURNING / SILENT / list clauses;
`wmv basic convert` deletes the word QUERY and the white space after it, nothing else (an old sentence in the string is rewritten in the same
pass; a statement with a second defect of its own is left for a person). `execute command name with args` is **B0160**: write
`call name(args)` (a `call` argument goes by value unless the parameter says `byref`, and `call` has no CAPTURING or RETURNING); `convert` lists it, it is never rewritten, and
`wmv trust` / a deployment say "needs editing". A B0160 statement carries no other error. `query` and `command` are words only as the first
item of an `execute` with a value after it; anywhere else (`execute s capturing query`, `command = 'x'`) they are ordinary variable names.
**Shift:** a program that had `execute query 'x'` was refused at compile; converted to `execute 'x'` it compiles and stops at run with
`sys.feature.not_yet_available`, as every `execute` does today (`execute` itself is not yet available) - it still does not run. B0147 now
means only "a statement is missing a part".
**Tightened (B0141, B2012):** a bare name was trusted in an API-reachable `execute` when the statement had the word `command`; no name is
trusted for that word now (the form is B0160). `wmv basic describe --format json` gains `retired_codes` (code, successor, reason); the
generated `reference.md` of the plugin lists them. (DF-27's "building them is DF-32" is history: they are retired, not built.)

## One diagnostic code, one meaning, every code explained (DF-31, 8 Dec 2026)

**Fixed:** old: the compiler gave codes meanings the registry did not have - B0140 ("unknown file or field in REC<FILE::FIELD>") for
eight different faults, B0142 ("an old query sentence") for an assignment that is not allowed, B0147 ("a statement is missing a part")
for `while` outside a loop - and four codes, B0143 to B0146, were named by no table, so `wmv basic explain B0143` said "unknown code";
`wmv basic check` was silent about `exit` outside a loop, `$mode explicit`, `$dict` and an assignment to a `$define` name, and the
same program was refused only by `wmv basic run`; new: a code has one meaning, `explain` answers every code and every retired code,
and `check` reports what `run` refuses where the checker can know it. What changed, code by code:

- **B0146** is "EXIT, CONTINUE, WHILE or UNTIL outside every loop" (it was the compiler's code for a plain `exit`, unexplained). `while`
  and `until` outside a loop were B0147 and are B0146 now; B0147 keeps only "a statement is missing a part". `wmv basic check` reports
  all four. A named `exit for` / `continue loop` whose loop is not open is B0172, as before at `check`, and now at the compiler too.
- **B0145** is "$MODE (other than UV.LOCATE) and $DICT are not supported" (unexplained before; `$mode uv.locate` stays B0103);
  `wmv basic check` reports it, and `$dict`, which `check` used to accept and the compiler refused, is refused at both.
- **B0144** is "a built-in function given the wrong number of arguments, or a named argument it does not take" (`x = len()`); it is
  registered and explained, and reported by the compiler (`wmv basic run`, a deployment, a test), not by `check`.
- **B0149** is new: "the compiler met a form the checker should have refused". It stands where the compiler's own guards were
  filed under B0140 or B0143 (a label expected, a matrix without a subscript, a value that cannot be used as one, a collection form
  outside the functions that take it, an @-variable called). No program reaches it: one that shows it is a defect in WebMV - report it.
- **B0153** is new: "this cannot be assigned to" (`x(1) = 5`; it was B0142). **B0158** is new: "no function, DEFFUN or routine of this
  name to call" (`y = nosuch(1)`; it was B0140); the checker still only warns B0117 for the same name, because it cannot always know.
- **B0170** is "a constant the program declares is assigned (CONST, enum member, EQUATE, $define name)": an assignment to a
  `$define` name was B0142 at `run` and silent at `check`; the language's own constants (`fm`, `true`, ...) stay B0206.
- **B0143** (a local subroutine or a label that does not exist) is retired to **B0113**, the registered "label referenced but not
  defined"; **B0151** ("final END statement is missing") is retired with no successor, since a program no longer needs a final `end`;
  `wmv basic explain` says so for each. The compiler's guard sites that called a call of a dotted function, a count / select shape or a
  quantifier B0140 now give B0223, B0230 and B0237, their own registered codes.
- B0280 and B0281 (the browser's refusals) are marked as reported by the compiler, not by `wmv basic check`.
- `wmv basic explain CODE` prints a `Reported by` line after its title (`wmv basic check`, or the compiler); `wmv basic describe
  --format json` gives each code a `stage` (`checker` or `compile`). B0275's explanation says its severity depends on where it stands.

**Changed (a tightening):** a program that was refused before is refused after, with another code (`while` outside a loop: B0147 -> B0146; `x = len()`, `y = nosuch(1)`: the same refusals with B0144 and B0158 explained). Upgrade:

- A plain `exit` inside an inactive `$ifdef` region is now refused with B0146 (the checker reads every region, as it always did for its other rules, and so also refuses a `$mode` / `$dict` or an assignment to a `$define` name that stands only there): `x = 1` / `$ifdef OLD` / `exit` / `$endif` / `print x` ran before - move the statement inside a loop or remove it.
- An include fragment that holds a plain `exit` meant for the loop of the program that includes it is refused when the fragment is checked as its own file.

## Saved select lists are bounded (DF-29, 8 Dec 2026)

**Fixed:** old: `SELECT ... TO name` made a list of any size, any number of names, kept for 24 hours and counted against nothing; a
read-only token or an agent's `run_query` could make them; a BASIC run could keep one more list each time round a loop without end;
new: a person keeps **20** lists in a database (a 21st lets go of the person's own least recently used), all of one person's lists hold
at most an eighth of `query_held_cells` over the whole server and all lists together half of it (`query.lists_per_owner`,
`query.list_share`, `query.list_class`, `query.list_seconds` in [limits.md](limits.md); `GET /system/usage` `held.lists`). At the
smallest automatic setting a person's share is 125,000 cells, so a `SELECT ... TO` of more ids than that is refused (`422 query.limit`)
where it used to work; raise `query_held_cells`. A list that does not fit the server's cells is `503 server.busy` with a `Retry-After`.

**Changed (a tightening):** `TO` needs the `create` scope (a token) or a signed-in session; a read-only token is `403 permission.denied`
(reason `scope`); a query through MCP (`run_query`) is `403 permission.denied` (reason `role`), `explain_query` of it is still answered;
an app, a saved query, a bulk update, a table and a report refuse it with the new `400 query.select_to`. List names are 1 to 128 bytes
with no control character and no space, else `400 query.list_name`. `POST /results/{id}/save` answers `409 query.list_replaced` when the
list was made again or let go since the answer. `DELETE /results/{name}` drops the in-memory list as well as the kept one, and asks
for the `delete` scope (and refuses MCP) before it drops anything - old: a token without `delete` lost its held result and then got the
403. An answer from a kept list says `"from_kept": true`. `query.list_missing`'s hint now says "Run the SELECT ... TO name again; lists
last 24 hours." In BASIC the lists a run holds (an active list, `formlist`, `getlist`, an `execute`d list, `savelist`) count against
`run.memory` until they leave ([basic.md](basic.md)).

## A statement missing a part it needs is refused, never dropped (DF-27, DF-32, 8 Dec 2026)

**Fixed (DF-27):** old: a statement that lacked a part it needs compiled to nothing and ran with status 0 - `oswrite x on 'p'` wrote
nothing, `for i = 1` lost the loop and its body, `selectv f` left its list unstored, `select f then ...` never ran its THEN, `while x`
outside a loop sent the program back to its first line - and a statement with an item too many used only part of it (`closeseq f, g`
closed `f`, `osdelete p, q` deleted `p`, `delete f, g, id` deleted `id` from `g`); `delete orders` and `write rec on f` stopped the run
at the statement with an internal error; new: each is a compile error, **B0147**, at the statement's first line, naming the part
(`OSWRITE needs a value and TO with the path: oswrite value to path`). The refused forms:

- a missing part: `oswrite x`, `osread x else stop`, `osdelete`, `openseq p else stop`, `readseq x else stop`, `writeseq x`,
  `writeseqf x`, `writeblk x`, `closeseq`, `weofseq`, `close`, `write rec on f`, `writev x on f, id`, `delete orders`, `clearfile`,
  `transaction 1`, `select`, `selectv f`, `readnext else stop`, `formlistv l`, `heading`, `remove x<2>`, `execute`, `hush`, `void`,
  `precision`, `if then x = 1`, `call 'x'`, `throw`, `ins 'x'`, `del x`, `convert 'a' to 'b'`, `swap 'a' with 'b'`, `for i = 1`,
  `for a<1> = 1 to 3`, `for each x` with no IN;
- an item too many: `closeseq f, g`, `osdelete p, q`, `deleteseq dir, name`, `delete f, g, id`, a third
  item of `throw`, `for each key, value in c delimiter ','`, `for i = 1 to 3 while c`;
- a clause that never ran: THEN or ELSE on `select`, `sselect`, `selectv`, `formlist`, `closeseq`, `weofseq`, `close`, `call`,
  `write rec` (the catalog form); ON ERROR on `closeseq`, `weofseq`, `print` and every
  statement that cannot branch (`CLOSESEQ takes no ON ERROR: use try ... catch`); a statement that cannot leave the loop (`select`,
  `formlist`, `write rec`) as the condition of `while` or `until`;
- `while` and `until` outside a loop (`WHILE is only allowed inside a loop`);
- `execute query '...'` and `execute command '...'`, which never ran (`EXECUTE QUERY is not built yet: execute 'sentence'`; building
  them is DF-32);
- `open` and `read` / `readv` in every form, with or without TO or FROM, are B0258 (they were only refused when complete).

**Changed:** old: `if x = 1` with no THEN and no ELSE compiled; new: it is a syntax error (B0005), as for every statement that needs
a clause. The words of B0141, B0238 and the lint B2012 recommend `execute 'sentence'`, no longer `execute query`.

**Changed (B0148):** old: `oswrite x on 'p'` (and `writeseq`, `writeseqf`, `writeblk` with ON) compiled and wrote nothing; new: it is
**B0148** (`OSWRITE takes TO, not ON: oswrite value to path`), and `wmv basic convert` writes TO. ON is not read as TO: a program that
had run for months writing nothing would start writing files the day WebMV was upgraded. The rewrite changes the source, so its digest
changes, and an administrator trusts the converted program again.

**Upgrading:** a refusal is of the whole program, so a deployed program with one stray `closeseq f, g` no longer compiles after the
upgrade. Before upgrading run `wmv basic check` over the deployment's programs and fix what it names (B0147) or run `wmv basic convert`
(B0148). After the upgrade, a deployed program that does not compile is left out of its version and logged once at start (its name
and code, never its text); running it answers that it did not compile under this version, with the code; `wmv trust --list` shows
`needs editing: wmv basic check NAME` for B0147 and `needs conversion: wmv basic convert NAME` for B0148; and a kept version that holds
one cannot be promoted until its source is fixed and deployed again. `wmv basic describe --format json` gives each statement's shapes.

## A server on your own data may set its own profile, even where the service is installed (DF-33, DF-34, 8 Dec 2026)

**Fixed (DF-33):** old: on a machine that also had the installed WebMV service, a server you started yourself on your own data
(`wmv serve --data-dir ... --key-file ...`) was taken for the installed one, and `wmv profile set` by you was refused "the profile is set
by root at the machine"; new: each server decides for itself, once when it starts. It is the installed form when systemd started it with
its credential, or when the service is present and the data it serves is the installation's (`/var/lib/wmv`); only root may set the
profile there, as before. A server on its own data is the development form, and the person who owns the data sets its profile.

**Fixed (DF-34):** old: the security page said the kernel logs a refused call of the os-helper's filter as `code=0x50001`; new: it logs
`code=0x50000` (the action the filter took, not the error number the program is given).

## The server's memory stops climbing under load (DF-28, 7 Dec 2026)

**Fixed (DF-28), held query results:** old: every answer longer than a page, or a SELECT's, stayed held for 15 minutes whether or not it
was read to its end, and one token (or person, or app session) could hold any number of them, so many clients paging large answers made
the server's memory climb; new: one owner keeps at most 6 held query results per database (an owner is a token, or a signed-in person
without a token, or an app session) - when a 7th is held, one already read to its end, else the least recently used, is let go, and
fetching it answers `404 query.result_not_found` (the app route's words now say "let go to make room"); another owner's answers are never
touched. The studio's dashboard draws three tiles at a time instead of all at once, and a tile whose answer was let go asks once more.

**Fixed (DF-28), malloc arenas:** old: glibc kept up to 8 memory arenas for each core of the machine, so a server on a 32-core computer
held many times the memory of the same server on a small one; new: every `wmv` process keeps at most 8 (a constant, not a setting), and
`wmv serve` writes one log line, `memory arenas: 8 (WebMV)`, to say so. A plain number the operator set in `MALLOC_ARENA_MAX` or
`GLIBC_TUNABLES` wins (the line then says which, for example `memory arenas: 16 (MALLOC_ARENA_MAX)`); a value that is not a plain number
is not taken. The two new limits are `query.held_per_owner` and `server.malloc_arenas` in [limits.md](limits.md).

## The os-helper decides "a regular file" on the file it opened (DF-26, 7 Dec 2026)

**Fixed (DF-26):** old: OSREAD of a named pipe held the program's run for 30 seconds until the helper was stopped, and a pipe put in place
between the helper's check and its open could do the same to OSWRITE and sequential files; new: a pipe, socket, device or directory is
refused at once with "not a regular file", the decision is taken on the opened file, a file is truncated only after it, and a file another
program holds under a lease is answered "the file is in use by another program; try again later".

## The os-helper makes and uses no socket (DF-24, 7 Dec 2026)

**Fixed (DF-24):** old: the confined helper process of an approved program's OS access (OSREAD, OSWRITE, sequential files) could still
connect to a Unix socket outside its folders, the administration socket included; new: a system-call filter refuses it every socket call,
`io_uring`, `ptrace`, `pidfd_getfd` and `execve`, it must start with pipes as its input and output, it is confined only when it has one
thread, and from Landlock ABI 6 it cannot signal the server; a helper ended by the filter is audited as `os.helper.killed`.

## A stop that cannot hang when its socket is gone (DF-20, 7 Dec 2026)

**Fixed (DF-20):** old: `wmv serve` whose socket file or folder had been removed while it ran did not stop on SIGTERM (it woke its
listeners by connecting to the socket's path), and a stop removed the socket and discovery files by path, even ones another server had
made there since; new: a stop wakes its listeners through the listener itself, never connects to anything, publishes the audit heads of
the databases it has open, and removes only the files it made, if they are still its own.

## Debian 13 as the platform (deb13, 7 Dec 2026)

**Changed:** old: `wmv install` accepted Ubuntu 26.04 and later only; new: WebMV installs on Debian 13 and later, Ubuntu 26.04 and
later, and systems based on either (`ID_LIKE` names `debian` or `ubuntu`); it also refuses a machine where systemd is not running. On a
machine with a TPM whose libraries are missing, the install adds the system's TPM libraries before it seals the master key.

## The security profile, and values and bounds by profile (profiles P1, 6 Dec 2026)

**Added:** `wmv profile show` and `wmv profile set learning|standard` (root at the machine in the installed form, the data's owner in the
development form; a looser profile lists what loosens and needs its name typed or `--confirm NAME`; a stricter one ends every signed-in
session), and `GET /system/profile` (admin role, read-only). Five settings (`session_idle_seconds`, `session_absolute_seconds`,
`elevate_window_seconds`, `lockout_seconds`, `password_min_length`) now have a value and a bound by profile (the table "Values by profile" in
the settings documentation); under `learning` the idle sign-out is 60 minutes instead of 15.
**Changed:** old: `password_min_length` was 12 to 64 and `lockout_seconds` 900 to 86400 for every system, the delivered value removed an
override, and `wmv settings reset` set the delivered value; new: their ranges are the widest over every profile (8 to 64, 60 to 86400) and
the profile's bound applies at every write (`password_min_length may not be below 12 under standard on the internet.`, 422
`settings.invalid`); for these five an explicit value is always kept, even one equal to the profile's, `wmv settings reset NAME` and
`PATCH /system/settings` with the member `null` remove it (the value follows the profile), and `wmv settings show` says each value's source
(`set` or the profile's). `GET /system/settings/registry` gives these settings' `min`, `max` and `allowed` of the current column and a
`by_profile` member. A system restore never brings back the backup's profile. `wmv settings table` prints a second table.
**Changed (admin mode):** old: a developer with `developers_promote` could seal a field, retype one with apply or turn a read audit off by
promoting a deployment; new: a promotion that would do any of these needs admin mode (`403 permission.denied`, reason `admin_mode`, with the
operations listed).

## Three security numbers become settings, only tighter (profiles P0, 6 Dec 2026)

**Changed:** old: the shortest password was 10 characters, five wrong sign-ins (or five wrong admin-mode entries) locked for 15
minutes, all fixed in the build; new: the system settings `password_min_length` (12 to 64, delivered 12), `lockout_failures` (3 to 5,
delivered 5) and `lockout_seconds` (900 to 86400, delivered 900) hold them, read at each use, so a new password needs 12 characters
(a shorter stored one still signs in), a generated one-time password is at least as long as the setting, and a lock that is running keeps
the end it was given. `wmv settings apply` of an older export marks a move to a looser value as looser, as it does for every setting.
**Changed (admin mode):** old: a developer could make a field encrypted with `define_field` / `alter_field` (`"encrypted": true`) or
`create_file` with an `encrypted` list, and could set `sensitive` on a file that exists with no description; new: these need admin mode, as
`encrypt_fields` and `set_sensitive` do (`403 permission.denied`, reason `admin_mode`).
**Fixed (documentation):** old: the limits page said a lock-out answers 403; new: it is `429 auth.locked` (or `auth.elevation_locked`).

## One server per directory, no thread left by a failed start (DF-19, 6 Dec 2026)

**Fixed:** old: a program that started a second server in one process on a directory a live server served overwrote its `wmv.admin`
and, on stopping, cleared the first server's context, and an HTTP start that failed to make a thread left the earlier ones running;
new: the second start is refused ("A server in this process already serves DIR. Stop it first.") and touches nothing, a failed start
ends every thread it made, and the short sign-in lock lengths that only tests set are no longer in the released `wmv` at all.

## A server that cannot start leaves nothing behind (DF-18, 6 Dec 2026)

**Fixed:** old: `wmv serve` on a port another process held, or with an unknown `--socket-group`, left its Unix socket file behind, and a
client found a socket that refused instead of none; new: the port binds first, the group is checked before the socket is made, and any
start that fails removes the files it made and everything it registered; the messages are unchanged.

## A `wmv` built with test hooks says so (DF-17, 6 Dec 2026)

**Changed (internal):** old: a `wmv` built in a workspace test run could carry the test seams and print only `wmv X.Y.Z`; new: such a
build prints a second line, `TEST BUILD: test hooks compiled in - not for use`; the shipped build still prints one line.

## A program's write waits as documented; a program's view follows a catalog change while a record is read (DF-14 and DF-15, 6 Dec 2026)

**Fixed (DF-14):** old: a program's `write record`, or a write to a file with encrypted fields, waited up to 30 seconds for a record another
session held, inside a `transaction` block or not; new: it waits the lock wait (5 seconds) inside a block and then raises `sys.lock.timeout`
(caught by name, not by a bare `catch`), and outside a block it is refused at once with `sys.lock.refused`.
**Fixed (DF-15):** a read that a catalog change overtook is read again on the new view (`record.conflict` after three moves), a walk over a
file that was dropped and defined again ends with `file.unknown`, an encrypted write seals only for the record's stored or its NFC id, an
expired snapshot in that judgement answers `409 record.conflict`, and the closing audit entry's words say the reads were "not each audited".

## A raw database commit refuses a user file's records (DF-16, 6 Dec 2026)

**Hardened (internal):** old: the database's raw `commit` could write any keyspace, a user file's records included; new: it refuses a
put or a delete at a user file's keyspace or an index's (the whole batch, nothing written); user records are written through a session.

## A running program follows an encryption, storage refuses plain text, refused program reads are audited (DF-8 and J2, 6 Dec 2026)

**Fixed (security):** a call, a form handler or a job that had looked a file up before an administrator's `encrypt_fields` kept its old
view - old: it read the new seal in clear and a record it had read before could be written back as plain text into the encrypted
position; new: the program's view of its files follows the catalog, the file is refused at the program's next use as one encrypted before
the run (`sys.permission.denied`, fatal), and a write judged by the old view is refused `record.encrypted`.
**Fixed (security):** nothing in storage checked what an encrypted position held - old: any writer could store plain text there; new: a
write is refused whole (`422 record.encrypted`, `field N of FILE is encrypted and the value written is not sealed: nothing was written`)
unless the position is byte for byte as stored, empty, or a seal that opens for that file, field and record; a transaction that read the
record before an encryption or re-seal is refused `409 record.conflict`. A VM `commit` gives those two codes, not
`sys.txn.commit_failed`. `encrypt_fields` refuses a stored computed field's position and a ref's.
**Fixed:** `encrypt_fields` took no lock, so a write committed while it ran could be overwritten and a record inserted meanwhile stayed
plain - old: no lock; new: it takes the file's lock first (a write of the file meanwhile waits for the lock, then `423 lock.timeout`;
a program's write ends `sys.lock.timeout`; `encrypt_fields` waits for record locks, then `423 lock.timeout`, nothing sealed).
**Changed (audit):** a refused program read is audited - old: only a refused write or delete left an entry, always saying
`refusal: permission.denied`; new: `read.refused` entries (door `call`, `form` or `job`; one per program, file and refusal, at most 100
per run and one closing entry with the count), and `write.refused` gains `access` and the code the program was given
(`sys.permission.denied` for most refusals). `new(F)` needs the right to read F (documented).

## A running server no longer removes a restore being made (DF-10, 5 Dec 2026)

**Fixed:** the server's ten-second tidy removed the half-made copy of a restore in progress (`i/o error: disk I/O error`) - old: any
`backup restore ... --as NAME` or API restore could lose its copy to a tick; new: the maker holds NAME's backup lock until the copy is
in place, the tidy (and a swap's discard of an expired copy) removes a copy only when it can take that lock, and a copy left by a
process that ended is still removed at the next tick. A second restore into a name being made answers `backup.busy` (`409`; the
command line, exit 1): `a restore, backup, verification or prune of NAME is running now: try again when it has ended`.

## Locales and world currencies, part 3 (5 Dec 2026)

**Fixed (security):** command-line BASIC (`wmv basic run`) wrote an encrypted field without its seal and read a sealed one as its raw `e2:`
token - old: `e.ECUR = 'ZZZ'; write e` stored `ZZZ`; new: the field reads as `***` and a write that sets or changes it is refused
(`record.encrypted`, naming the field, nothing written); a record written back as it was read keeps its seal. `wmv catalog check` counts a
value stored unsealed by an earlier build as `unsealed` (never showing it); the catalog change `encrypt_fields` seals it.
**Fixed (security):** command-line BASIC could swap or move the rows of a group with an encrypted member (`e.elines[1] = r2` ..., also with
an edit to a row), leaving each sealed value beside another row's amount - and, after a security review, by a column, `<>` or the text
form of `write` as well. Now a write of a record whose file has a group with an encrypted member is refused whole (`record.encrypted`,
naming the member) unless every member of that group, plain ones too, is exactly as stored; a write that changes only fields outside
the group succeeds and keeps every seal; the group's plain members change through the API. A group's file value
(`catalog{'FILE'}{'group'}`) is for `..fields` only and refused in every record statement. An unchanged write of a record whose
per-value seals are fewer than its rows now succeeds and stores exactly what was stored.
**Fixed (security):** a file created or adopted with `"encrypted":[p]` before any field describes position p was not seen as encrypted
by BASIC - the command line read the `e2:` token there and could write plain text into it, and a program run by the server got the
catchable refusal instead of the fatal 403. Now the file's own encrypted positions decide: `***` on the command line, a change refused,
the seal kept on an unchanged write, the fatal 403 on the server. A caught storage refusal of `write` / `write record` no longer leaves
the record locked (and a lock the program held before the statement stays held); `new(FILE)` needs the read right as `catalog{}` does.
**Fixed:** a report over a query that names a group's money column but not its currency column (`LIST ENCO ELINES.ELAMT`) failed with
`report.invalid` - it now reads `ELINES.ELCUR` beside it, each row in its own currency. **Fixed:** a mixed-currency total is one line per
code in code order, then the plain line, then each non-code text - on a line of its own in the text, HTML and PDF forms too (old: the text
form ran them together, `EUR 1,200.00 USD 300.00`). **Added:** `format.currency` is in `GET /api/v1/problems`. **Fixed:** a group's
encrypted member sealed by the API as one token reads as `***` for every row on the command line (old: one `***` and empty rows), and a
group money member with an encrypted currency is the grouped plain number there. **Faster:** `order.lines[i]` reads one row, not the
whole group (4200 reads of a 4200-row group: about 22 s before, well under a second now). **Fixed:** BASIC's `format` of a group's money values gave plain numbers - old:
`10.00`; new: `€10.00` in the row's currency; the studio's group rows and the record table follow. **Fixed:** the command line's money field
whose currency field is encrypted formatted as `1234.50` - new: `1,234.50`. **Fixed:** `session.locale` in a job or a scheduled run is the
run-as person's locale (it was always the system's). **Changed:** a report run's well-formed `locale` with no table - old: `422
report.invalid`; new: `422 locale.unknown`. **Fixed:** `GET /api/v1/problems` lists `locale.unknown`. **Fixed:** `report check` refused
nothing for a misspelt member (`currency_dispaly`); it now answers `format.unknown_key` naming it. **New:** the warning `pattern.am` in
`report check` and `wmv project check` for a pattern that holds `am` (the warning of `wmv basic check`, for reports).
**Fixed (security):** following a ref in BASIC (`o.customer.name`) read the target file without checking the caller's right to it - old: a
call, job or scheduled run whose grant left the target file out (or whose target had encrypted fields) read its plain fields; new:
`403 permission.denied`, as reading the file directly is. **Changed:** in a program run by the server, the refusal met because a file has
encrypted fields (by name, `catalog{...}`, a ref or a group) cannot be caught by `try` / `catch`: the call answers `403`, a job ends in
error (old: a statement naming the file was a catchable `422`, so a job could end `ok`). **Fixed:** the old-style write (`write text to
FILE, id`) left the record locked after a refused field; a group written back unchanged is no longer refused when its stored number was not
in normal form (`2.5` for `2.50`); `a.g[f()].m = v` calls `f` once (it called it twice).

## Locales and world currencies, part 2 (4 Dec 2026)

**New:** a number field can carry a currency (`wmv catalog currency FILE FIELD USD`, or `--field CUR` for the code each record holds; the
catalog change `set_currency`): the studio, apps, reports and `format(rec.PRICE)` then write it as money in the person's locale, while
values in JSON, exports and CSV stay canonical. A reader who may not read the currency field sees the plain number and one plain total.
**New:** a report's `locale`, its elements' `currency` (a code), `currency_display` and `currency_field`, the run's `locale`, one line per
currency in a mixed total; a report a signed-in person runs from their own session follows their locale (My access says which one the
server uses, `report_locale`). **New:** the studio's money fields accept what `parse` accepts in the person's locale. **New:** `422
catalog.currency_field`. **Fixed:** a program run from the command line (`wmv basic run`, `wmv job run`, `wmv report run`) formatted in
`en-US` whatever the system setting `formats.locale` said; it now reads the setting when the run starts. **Fixed:** the token test
that took the secret by the last `_`.

## Locales and world currencies, part 1 (4 Dec 2026)

**New:** `format` and `parse` know 450 locales from Unicode CLDR 49 (`wmv locales`, `GET /api/v1/locales`): `locale = 'de-CH'`, the
system setting `formats.locale` (`en-US` as delivered), `session.locale`, `currency = 'EUR'` (any ISO 4217 code) with
`currency_display`, grouping in threes or 3-2, the symbol before or after the digits, the locale's minus, month and day names.
**New:** the pattern word `am` (the AM / PM marker; a pattern that has it is a 12-hour clock) and quoted text in a pattern
(`'dd "am" mmmm'`). **Changed:** `fill = '0'` on money - old: `00$12.50`; new: `$0012.50` (the zeros go between the symbol and the
digits). **Changed:** `percent` with a currency - old: `$25.5%`; new: refused (`format.currency`). **Changed:** the converter's
`MT` and `MTS` - old: `left(format(now(), 'time.iso'), 5)` and `format(now(), 'time.iso')`; new: `format(now(), 'hh:mi')` and
`format(now(), 'hh:mi:ss')`; `MTH` and `MTHS` are `'hh:miam'` and `'hh:mi:ssam'`. **Changed:** `parse` of a number of a named format
`money` takes the locale's forms (a currency symbol, narrow symbol or code, brackets for a negative). **New warning:** `B0211`
(`pattern.am`): a literal pattern that holds the letters `am` outside quotes, until 1 June 2027. With nothing set, every answer in
English (`en-US`) is what it was.

## Fixes (4 Dec 2026)

**Fixed:** a form's list page still loading when the person went elsewhere (New record, a breadcrumb, Back) wrote its own address over
the page now showing - old: the address became the list's (the new page vanished, or showed under the list's address, so a reload or a
bookmark gave the list); new: a list page writes the address only while the address still names it.

## Fixes (3 Dec 2026)

**Fixed:** every command that opens the data folder (`wmv dump`, `wmv query`, `wmv db migrate`, `wmv user list` ...) used to rename a
database made under the first name (`NAME.tfmd` -> `NAME.wmv`) without a word in the audit trail unless it opened the system database -
old: renamed silently; new: exactly one `db.data_file_renamed` entry per renamed database in the SYSTEM audit trail, none in the
database's own, none when nothing was renamed, never two for one rename. A command that succeeded never fails because its rename
could not be audited yet (`wmv db migrate`, which runs before any key is available): old: it printed an error and exited 1 after the
move; new: the rename is recorded in the data folder (`NAME.rename-pending`, owner-only) and the next command or server start that
opens the system database writes its one entry and removes the record (a record whose entry is already in the trail is only
removed). **Fixed:** `POST /dbs/{db}/queries/{name}/run` only reads, but
the OpenAPI document declared `Idempotency-Key` on it - old: declared; new: not (a POST that only looks takes no key). **Fixed:** the
summary of that route named `POST /query`, which is not a route - old: `POST /query`; new: `POST /dbs/{db}/query`. **Fixed:** `wmv basic
explain --help` (and `-h`) answered "unknown code" - old: unknown code; new: `usage: wmv basic explain CODE`, exit 0, as every `wmv
basic` subcommand answers `--help`. **Fixed:** a request that met the files of its database being swapped (a rekey's or an
after-theft's first phase, a restore) while it was being authorised answered 500 `server.internal` - old: 500; new: 409
`backup.busy` with `Retry-After`, as a request that meets the swap later already did, and no refused-write entry in the audit trail.
**Fixed:** the server's log line of a request that answered 500 or more now carries its `detail` (the product's own message, cut at
500 characters), so a 500 leaves its cause on the server.

## Security fixes: the unknown member, the formula in BASIC, the command line's guard, the refused write (3 Dec 2026)

Four rules, each made in one place so every door follows it. **Security fix:** a program run as a person (a call, a job) that read a
record and then a computed field whose formula follows a ref (or a same-key member) to a file that person may not read used to get the
value - old: shown; new: reading that field raises `sys.permission.denied` (the BASIC form of `403`, naming the field and the file;
over HTTP a call answers `403 permission.denied`, reason `grant`, with `basic_code`), never the value. **Security fix:** a JSON body
whose top-level member the route does not take used to be accepted with that member ignored - and the write still happened - on about
fifty routes (change password, users, tokens, grants, catalog changes, files, deployments, jobs, a batch's top level, app records and
tables, call, sign-in, elevate, second factor, `/mcp`'s message and params ...) - old: ignored; new: `400 request.invalid` naming the
member (`member`, `pointer`), nothing done; the settings routes keep `422 settings.invalid`, `/mcp` answers its own JSON-RPC error. A
route takes the members its request schema in the OpenAPI document lists, so a route added later is covered the day it is added; a route
with no request schema takes none. **Changed:** `POST /dbs/{db}/files/{file}/records` with an `id` in the body used to ignore it and
make record `1` - old: ignored; new: the record is made under that id (as `PUT` does), `409 record.duplicate` when it exists, `422
record.bad_id` when it breaks the id rule. **Security fix:** the command line's `wmv catalog drop`, `retype --apply` and `computed` with
the server stopped used to change fields and formulas the live deployment uses - old: changed; new: refused `catalog.breaks_live`
exactly as the API's catalog change is, naming everything (a drop that a live query uses **and** a formula reads is ONE refusal; before,
the formula's `catalog.invalid` came first and hid the live uses), nothing changed. **Security fix:** a refused write left no entry in
the audit trail - old: none; new: every refused write of a record - a `403` on a `PUT`, an unknown member, a field not on the form, a
batch refused whole (or each refused item of one that goes on), an app write, an agent's `put_record` or `delete_record`, a call or job
writing a file the person may not - leaves exactly one entry in the database's audit trail: who, the door (`api`, `app`, `mcp`,
`call`, `job`), the file and record, the refusal's `code` (`write.refused`; its `params.refusal` is the problem code), outcome `denied`
for a `403` and `failed` for another refusal; never the refused values. A stale write (`412 record.conflict`) keeps the entry it always
had. Refused reads are not audited.

## Files that share a key: same-key sets (2 Dec 2026)

New, and one old behaviour made strict. **New:** the catalog's **same-key set** - two or more files whose records correspond one to one,
each joining by its id or by a unique field - made with `wmv catalog same-key SET FILE[.FIELD] [--as NAME] ... --db DB` (`--drop
[MEMBER]` drops the set or a member) or the catalog changes **`define_same_key`**, **`drop_same_key`** and **`drop_same_key_member`**;
`GET /dbs/{db}/catalog` (and `wmv catalog show`) lists them in **`same_key_sets`**; `catalog suggest` and `GET
/dbs/{db}/catalog/suggest` offer a set as `{"kind": "same_key", ...}`; the query language reaches a member with the dot (`LIST CUSTOMERS
NAME CREDIT.CEILING WHERE CREDIT IS EMPTY`), and `--explain` gives a `steps` list with a `same_key` step for each member reached;
a formula follows a member as it follows a ref; BASIC has **`partner(record, 'MEMBER')`**; `PATCH /dbs/{db}/files/{file}/records/{id}`
takes **`same_key`**, the parts of the record's members, written in one transaction with each member's ETag and file rights (a part for
a member with no partner creates one); the system setting **`same_key_members`** (delivered 16, 2 to 64); the codes
**`catalog.same_key_not_unique`** and **`catalog.name_clash`**. A person who may not read a member may not use it at all (`403
permission.denied`, nothing partial). **Changed:** a `PUT`, `PATCH`, `POST` or batch item whose body has a top-level member the write
does not know used to be accepted with that member ignored (a misspelt `feilds` wrote nothing and said nothing) - old: ignored; new:
`400 request.invalid` naming the member, nothing written. **Security fix:** a computed field whose formula follows a ref (or a same-key
member) to a file the caller may not read used to show its value anyway - old: shown; new: a query naming it, and a record read (a
`GET`, a list, MCP) of a file that has it, are `403 permission.denied` (reason `grant`); a default `LIST` leaves such a column out and says so; an app form's record or list leaves the field out of that person's answer and adds `left_out` (a list of field keys; absent when empty), and an app form now shows the value of a virtual computed field (before: null). New check warning `form.computed_reads_file`. The form bind `{"same_key": ...}` is still refused at deploy (round W2d).

## The form designer (2 Dec 2026)

New, nothing renamed: the studio's **form designer** (`#/db/DB/project?node=form/NAME`: palette, canvas, properties, undo and redo, the
changes since the live version, the preview at phone / tablet / desktop in light and dark, *Make a fragment*, Save as the next candidate;
every drag has its keyboard form); the route **`POST /dbs/{db}/project/diff`** (operation `diffProject`, read scope, a developer's): the ids
of the controls added, removed and changed in each file sent, against the live version; the MCP tool **`diff_project`** (20 read tools
now, 25 with every write scope); the member **`resolve`** of a project check of a bundle, which adds `forms` to the answer; and the member
**`control`** of a diagnostic about a control of a form. Changed: a fragment may now be placed **more than once** in a form (old: the
second placement repeated the fragment's ids and was refused as `form.duplicate_id`) - every placement after the first has its control ids
prefixed with the placement's id and `__` (`ship__street`); a fragment of bound fields placed twice is still refused, as
`form.duplicate_field`, because a field is shown once.

## Forms of controls, fragments and the Project page (2 Dec 2026)

New, nothing renamed, and every form written before still deploys and answers byte for byte as it did: `form/1` grows a member
**`controls`** (instead of `sections`) - an ordered list of `field`, `section`, `tabs` / `tab`, `columns`, `table`, `lookup`,
`list_lookup`, `button`, `text`, `computed` and `fragment` controls, each with an `id`, a `bind` (`field`, `ref` or `group`), a `label`,
`help`, `props`, an `anchor` (`phone`, `tablet`, `desktop`, `grow`) and, for a button, a built-in `action`; the project kind **`fragment`**
(`fragments/NAME.fragment.json`, `fragment-1.json`); the `controls` member of a form's `resolved` answer; the routes **`GET
/dbs/{db}/project/tree`** (`getProjectTree`) and **`GET /dbs/{db}/project/uses?field=FILE.FIELD`** (`getProjectUses`); the MCP tools
**`get_project_tree`** and **`get_project_uses`** (19 read tools now, 24 with every write scope); and the studio's **Project** page
(`#/db/DB/project`). Written now and refused at deploy, naming the round that builds them: `events` (`form.event_not_built`, round W2c),
`rights` (`form.rights_not_built`, round W7), the binds `same_key` (catalog round C-SK), `children` and `param` (round W2d)
(`form.bind_not_built`). New codes: `form.sections_and_controls`, `form.duplicate_id`, `form.tab_outside`, `form.tabs_children`,
`form.controls_not_here`, `form.bind_missing`, `form.bind_not_allowed`, `form.unknown_group`, `form.table_needs_group`,
`form.text_needs_label`, `form.kind_not_built` (the `lookup` and `list_lookup` kinds, round W2d), `form.button_no_action`, `form.button_not_allowed`, `form.fragment_use`, `form.fragment_extra`,
`form.unknown_fragment`, `form.too_many_controls`, `fragment.nested`, `fragment.duplicate_id`.

## The Data model page and the data health of the catalog (2 Dec 2026)

New, nothing renamed: the studio's **Data model** page (`#/db/DB/model`), the route **`GET /dbs/{db}/catalog/health`** (operation
`getCatalogHealth`, `?file=` for one file), the MCP tool **`get_catalog_health`** (17 read tools now), `wmv catalog check --health [FILE]
--db DB [--format json|text]`, seven system settings (`group_notice_rows`, `group_notice_bytes`, `group_warning_rows`,
`group_warning_bytes`, `group_serious_share`, `health_sample`, `health_window_days`) and the project kind **`diagram`**
(`files/NAME.diagram.json`, `diagram-1.json`: the places of the cards, saved by "Save layout"). A write refused as stale (412
`record.conflict`) is now noted in the audit journal as a failed write of that record (no values); the health counts these.
`/vendor/diagram.js` is d3-zoom, d3-drag, d3-selection and dagre.

## Charts and dashboards in the web interface (2 Dec 2026)

New, nothing renamed: the **`dashboard`** project kind (`dashboards/NAME.dashboard.json`, `dashboard-1.json`, an app menu entry
`{"label", "dashboard": NAME}`), the route **`POST /dbs/{db}/queries/{name}/run`** (a saved query by name, as the developer), "Chart this
result" in the report builder and on an app's saved query, "Save as a dashboard tile" (a candidate deployment), the MCP tools
**`list_dashboards`** and **`run_dashboard`** (16 read tools now, 21 with every write scope), and ECharts (bar, line, area, pie, scatter,
heat map, gauge, funnel, treemap) in `/vendor/echarts.js`. New codes: `dashboard.unknown_query`, `dashboard.unknown_column`,
`dashboard.unknown_param`, `dashboard.missing_param`, `app.unknown_dashboard`, and `chart.not_number`, `chart.many`, `chart.points` (the
`wmv limits` row `chart.points`, 5,000). An app's saved-query route also runs a query that a dashboard of the app's menu names.

## No terminal applications: a program's input is its parameters (2 Dec 2026)

WebMV is at home on the web: people use it through the web (the studio, forms, reports, apps) and programs through the API. There is no
terminal application layer, no full-screen BASIC, no browser terminal, and the `wmv` command line stays for operators. Old -> new:

- **Terminal statements** `INPUT` (every form), `INPUTIF`, `INPUTFIELD`, `INPUTNULL`, `INPUTTRAP`, `INPUTERR`, `CLEARINPUT`, `DATA`,
  `CLEARDATA`, `PROMPT`, `KEYEDIT`, `KEYEXIT`, `KEYTRAP`, `BINDKEY`, `SCREEN`, `SAVE.SCREEN`, `RESTORE.SCREEN`, `ECHO`, `BREAK`,
  `SET.BREAK.HANDLER`, `REMOVE.BREAK.HANDLER`, the functions `KEYIN`, `KEYINC`, `KEYINR`, `KEYREADY`, `KEYCODE`, `TERMINFO`, the screen
  position `@(x, y)` / `@(-n)` and the variables `@CRTWIDE`, `@CRTHIGH`, `@TERM.TYPE`, `@TTY`, `@DATA.PENDING`, `@SYS.BELL` -> the
  compile error **B0276**, which names the statement in its own words and the way out: a **parameter** for a value the program needs, a
  **form** for a person's answer. `print` is unchanged. `@(-23)` / `@(-24)` stay B0105.
- **`wmv basic run FILE --input LINE`** -> **`--arg VALUE`** (repeat it): the values fill the program's parameters in order, as a job's
  `args` do (a program is a top-level `subroutine NAME(a, b)`). `--input` is refused (exit 2) and names `--arg`; more values than
  parameters is an error (exit 2).
- **The test sidecar key `input`** -> **`args`**: a list of strings that fill the test program's parameters in order. A test declares
  them with a top-level `subroutine NAME(a, b)` after its `test 'name'` line. `input` is refused as a key of a test setup, naming `args`.
- **`GET /system/usage`**: `heavy.parked` and `heavy.parked_bytes` are gone (a run never waits for a line). A run that used to stop
  with "waits for input" no longer exists.
- **The lint codes B2010 (DATA) and B2019 (terminal codes)** are retired: their cases are B0276, and `wmv basic explain B2010` says so.
  B0104 and B0105 no longer mention a browser terminal. `wmv basic explain input` (and the other terminal words) names B0276.
- **The routine names `show`, `run`, `clear`, `key` and `at`**, which were reserved for a planned terminal object, are free again.
- **`wmv basic convert`** never drops a terminal line: each use is reported (kind `terminal`, code B0276) with the reason, and a program
  that is a screen as a whole is told once, "this program is a screen: rebuild it as a form".
- **Removed from the product**: the unused `term` crate (screen buffer, renderer, key decoder) and the xterm.js entry of the vendored
  libraries.

## A report can carry a chart (2 Dec 2026)

A report element `{"chart": "bar" | "line" | "area" | "pie" | "scatter", "x": COLUMN, "y": [COLUMN...], ...}` in the report footer or a break footer: WebMV draws it itself (an inline SVG with no script in the HTML, vector paths and real text in the PDF, the data table in text, nothing in CSV). New codes: `report.chart_type`, `report.chart_band`, `report.chart_y`, `chart.not_number`, `chart.many`, `chart.masked`, `chart.negative` and `chart.points` (the limit `chart.points`, 5,000 points, in `wmv limits`). See [reports.md](reports.md#charts).

## An `else` on its own line belongs to a block `if`; the converter never changes a program's meaning (2 Dec 2026)

`wmv basic convert` could change what a program does and say nothing: it dropped the `end` before an `else` when the branch ended in a
statement that could take an `else` of its own, and the rest of the program fell inside the `if`. Old -> new:

- **An `else` that starts a line** continues the one-line statement just before it (`if c then stmt`, `write`, `read ... then stmt`,
  ...), the MultiValue meaning, when no block `if`'s THEN part is open around it; this is the warning **B0275** (easy to misread:
  write the statement as a block). Inside the THEN part of a block `if`, after an ordinary statement, a bare `else` is the block's
  own, as before. `if c then a else b` on one line is unchanged.
- **B0275 as an error**: inside the THEN part of a block `if`, right after a one-line `if`, the `else` on its own line could be the
  inner `if`'s (MultiValue) or the block's (WebMV); it was bound to the inner `if` without a word and is now an error that names
  both readings. Write the inner `if` as a block (`if ... then`, the statements, `end if`). `wmv basic convert` reads an old
  program the MultiValue way and writes the one-line `if` out as a block.
- **`wmv basic fmt`** never writes a THEN block that an `else` follows on one line when that would hand the `else` to the statement
  before it, and formatting twice gives the same text.
- **`wmv basic convert`**: the rewrite "drop the `end` before `else`" writes a last one-line `if` as a block in the same edit; for any
  other statement that can take an `else` it is declined and reported (B0240, naming the statement) and `end else` stays for a person.
  Every pass is also refused when a statement it did not touch would end up inside another block ("the rewrite would change the
  program's structure"). An object's `->read(` no longer makes a program count as the current language. A plain `goto` to an exit block
  (a label whose block ends in `stop`, `end` or `chain`, with nothing jumping into its middle) is written as a subroutine that stops
  and a `call` of it.
- **`wmv basic explain`** with no code prints `usage: wmv basic explain CODE` (exit 2).

## The product is renamed WebMV - Web Multi-value Database, and its command is `wmv`

The product that was called tfmd is now **WebMV**, and the command you type is `wmv`. Older entries below keep the names they had at the
time they were written. Old -> new:

- **The programs:** `tfmd` -> `wmv`, `wmv-basic` -> `wmv-basic`, `wmv-basic-lsp` -> `wmv-basic-lsp`. `wmv --version` prints `wmv 0.1.0`; the
  messages a command prints start `wmv ...`.
- **Environment variables:** every `TFMD_*` -> `WMV_*` (`TFMD_TOKEN` -> `WMV_TOKEN`, `TFMD_SOCKET` -> `WMV_SOCKET`, `TFMD_URL` -> `WMV_URL`,
  `TFMD_DB` -> `WMV_DB`, `TFMD_MASTER_KEY_FILE` -> `WMV_MASTER_KEY_FILE`, and the rest). **An old name set while the new one is not is an error at
  start, naming the new one** - it is never silently ignored. Rename the variable in the service file, the shell profile or the job.
- **Database files:** a new database is `NAME.wmv` (and `system.wmv`); the files beside it (`.key`, `.audit`, `.wal-archive`, `.lock`) keep their
  names. An existing `NAME.tfmd` in the data folder is **opened and renamed once to `NAME.wmv`** by any command that opens the data folder (the
  move is logged and audited), so a copy kept from before the rename still works. A backup taken before the rename, holding `NAME.tfmd`, still
  verifies and restores - as `NAME.wmv`.
- **Project files** (`forms/`, `queries/`, `reports/`, `apps/`, `files/`, ...): the format key is `"webmv": 1`. **A file with the old
  `"tfmd": 1` is refused**, with a message naming the one-line fix: change `"tfmd": 1` to `"webmv": 1`. The book's example projects are already changed.
- **The settings export:** a file written by `wmv settings export` starts `{"webmv": "settings/1", ...}`; an export with the old `"tfmd"` key is still
  imported.
- **Tokens and ids** are issued with the new prefixes: `tfmd_` -> `wmv_`, `tfmda_` -> `wmva_`, `tfmdr_` -> `wmvr_`, `tfmdc_` -> `wmvc_`, `tfmds_` ->
  `wmvs_`, `tfmdv_` -> `wmvv_`, `tfmdo_` -> `wmvo_`. **A token or client id with an old prefix is still accepted** - nothing already issued stops working.
- **The paper recovery key** is printed `WMV-K2-` and the 25 characters (typed `WMVK2` is accepted); a kit printed `TFMD-K2-` is still accepted
  when typed.
- **The API:** problem types `urn:tfmd:problem:CODE` -> `urn:webmv:problem:CODE`; OpenAPI extensions `x-tfmd-*` -> `x-webmv-*`; the headers
  `X-TFMD-*` -> `X-WebMV-*`; the session cookie `__Host-tfmd` -> `__Host-wmv` (people signed in at the time of the change sign in once more); the
  doorway answers `{"name":"WebMV", ...}`; MCP resources `tfmd://docs/...` -> `webmv://docs/...`, the MCP server is named `webmv`.
- **The installer and the system:** the user and group, the folders and the unit are `wmv` - `/var/lib/wmv`, `/run/wmv`, `/run/wmv/wmv.sock`,
  `/etc/wmv`, `/usr/local/bin/wmv`, `wmv.service`, the credentials `wmv.master` and `wmv.master.next`. **`wmv install` refuses an older install**: when it
  finds `/var/lib/tfmd` or `tfmd.service` it says so by name and stops (no install outside test machines had these).
- **The Python client:** the package and import are `webmv` (`pip` distribution `webmv-client`), the error class `WebMVError`, the script `wmv-py`.
- **The Claude Code plugin:** named `webmv`; its skills are `webmv-basic`, `webmv-data`, `webmv-project`, `webmv-query`.
- **Kept on purpose:** the identifiers inside stored data - the magic bytes (`TFMDWAL1` to `TFMDWAL3`, `TFMDKEY`, `TFMD-KF1`), the off-site marker
  `TFMD-OFFSITE`, the check value `tfmd-store`, the key-derivation labels and the backup manifest's `tfmd` and `tfmd_version` keys. They are
  historical identifiers, kept so that every existing database, key, backup and archive stays readable. The source folder is still `tfmd/`.

## The other residents of memory: request bodies, held results and tables, streams, large queries (self-configuration stage 2b)

Old -> new:

- Every worker could buffer a request body of up to 64 MiB (so workers times 64 MiB). A request body **larger than 1 MiB** now draws its
  declared length from `http_body_allowance` before it is read (a chunked body draws in steps from the moment it grows past 1 MiB), and gives
  it back when its answer is sent. When the allowance has not enough, the request waits 10 seconds, reading nothing, then is answered `503
  server.busy` with a `Retry-After`, **before its body is read**, and the connection closes. With no large body in memory one is always
  admitted, whatever its size (up to `http_max_body`). A body of 1 MiB or less is never counted. `http_body_allowance` is a new setting:
  `auto` (as delivered: half of what memory leaves for the server's other residents, at least 64 MiB) or 1,048,576 to 68,719,476,736 bytes.
- **A held query result past the cap is `503 server.busy`**, not `422 query.limit`; the answer is still never shortened (fetch or let the
  earlier results expire, or narrow the query), and the answer is not held. The cap is now the **server's**, one count of cells for every
  held query result and every held table, all databases and all people together (it was 20,000,000 cells for each database, and the page
  said "a session's"). It is the new setting `query_held_cells`: `auto` (1,000,000 to 20,000,000, from the machine's memory) or 1,000 to
  100,000,000. `tfmd limits` row `query.held_cells` is worked out (`source.kind` `auto`).
- **Held tables no longer drop other people's snapshots.** The limit `table.held_total` (2,000 held tables for the server) is removed:
  each id a held table keeps is one cell of the server's held cells. A table that does not fit is **not held** (`held` is `null`, nothing is
  refused): it pages by cursor like a table over `table_count_cap`, with its exact count, and `offset` is refused (`422
  table.offset_unavailable`). A session still keeps 6 held tables; a seventh lets go of its own oldest.
- **A stream route is refused before it does its work.** The events route, the live change feed (`GET .../changes` as a stream) and the
  CSV / NDJSON exports answer `503 server.busy` when `http.streams` (256) are open, before the route runs (it was after).
- **A large scan takes a heavy slot.** A query the planner answers by scanning a file of **more than 100,000 records** (`query.large_records`),
  because of a condition or a sort no index serves, waits for a heavy slot like a program run does (`run.wait_seconds`, then `503
  server.busy`) and holds it while it runs. An indexed or id query of any size, a scan of up to 100,000 records, and a list with no
  condition (or sorted by the id) take none. Its memory is still its cell limit, `query.cells`.
- New: `GET /api/v1/system/usage` gains `bodies`, `held` and `streams` (and `heavy.large_queries`); the capacity document gains
  `residents` (every resident of memory with its bound) and the two new entries of `derived`; `tfmd capacity --explain` prints both and a
  line for each resident. New limits rows: `http.body_counted_from`, `http.body_wait_seconds`, `http.body_allowance`, `query.large_records`.

## Report CSV in ISO dates, natural breaks, `query --as csv` booleans (the owed report round, 2 Dec 2026)

Old -> new:

- A report's CSV (`tfmd report run --as csv`, `--default FILE --as csv`, the HTTP report run with `"format":"csv"` and
  `GET /dbs/{db}/files/{file}/report?format=csv`) wrote a date, time and datetime as the stored digits (`20260409`, `23000000`,
  `2026040900000000`). It now writes ISO 8601, as the API and `tfmd query --as csv` do: `2026-04-09`, `23:00:00`,
  `2026-04-09T00:00:00Z`. **A spreadsheet or program that read the digits from a report's CSV now gets ISO text** - change its import. Display
  formats are still ignored by CSV, and a value not valid for its type is still written as stored.
- A break on a `--natural` field was in collation order unless the break said `natural: true`. It is now natural with no flag.
- `natural: true` on a break column that is not text was accepted and did nothing. A report check now refuses it as
  `report.natural_not_text` (`tfmd report check` and `tfmd project check` exit 1, a deploy is refused, the API answers `422`). A report
  already deployed with it keeps running; remove `natural` to deploy it again.
- `tfmd query run ... --as csv` (and the API's CSV) wrote a boolean as the stored `1` / `0`. It now writes `true` / `false`.

## tfmd sizes itself: heavy work by slots, `server.busy`, `tfmd capacity` (self-configuration stages 1 and 2a)

Old -> new:

- A burst of heavy BASIC runs on a small machine could get the server killed by the kernel. Now heavy work (a program run - `call`, a
  job - and a handler or computed field **marked heavy**) takes one of `heavy_slots` slots; the rest wait, at most 60 seconds
  (`run.wait_seconds`, never counted in a run's time), then get `503 server.busy` with a `Retry-After` of 2 to 5 seconds, before anything ran.
- A BASIC run inside an ordinary request (a form handler, a computed field, a CALL from either) has **32 MiB** of values
  (`run.light_memory`), the same on every machine; a heavy run still has 256 MiB. A handler that passes it is a `500 handler.fault` for
  the person, and the server log names `sys.limit.memory` and says to mark the handler heavy: in the form file, `"save": {"program":
  "name", "heavy": true}` (the plain name is the light one).
- A virtual computed field whose formula passed 32 MiB read as an empty value with status 200. Now the read (or the answer of the write)
  is refused, naming `sys.limit.memory` and `heavy`; mark the computed field heavy (`--heavy`) if it needs the memory.
- `catalog show`: `heavy` of a computed field is only what a person declared; what the formula's text suggests is `heavy_suggested`.
- The HTTP wait queue was a constant 256 connections; it is now **four times the workers** (64 on a 16-worker machine), so a small machine
  turns work away earlier. A full queue is answered `503 server.busy` with the spread `Retry-After`; `GET /health` is still answered.
- New settings `heavy_slots`, `http_workers` and `http_wait_queue`: a whole number, or `auto` (as delivered: tfmd works the number
  out from the CPUs and memory it finds). A pin of `heavy_slots` above what memory allows is held to it, and the health page says so.
  `max_parallel_runs` and `wait_queue` never were settings: the refusal names the new names.
- New: `tfmd capacity [--explain] [--format json]` and `tfmd capacity measure`; `GET /api/v1/system/capacity`, `/system/usage` and
  `/system/health` (admin mode). The limits `tfmd limits` lists gain `run.light_memory`, `run.wait_seconds`, `run.heavy_slots` and
  `http.workers`; `http.queue` is worked out (`source.kind` `auto`).

## Formulas: computed fields in the BASIC formula language (names stage 6)

Old -> new:

- A computed field's text was one line of the old expression syntax (`QTY * PRICE`, `@ID`, a function of yours). It is a **formula**:
  one expression or a body ending in `return`, fields bare, safe (no side effects), refs followed with the dot (`customer.vat_rate`),
  a group's column `lines.cost`, row formulas (`--group lines`), `safe` functions of a module. See [catalog.md](catalog.md).
- A computed field could not follow a ref or total over a group; now it can (`sum(lines.cost)`, `customer.name`).
- A function of yours called from a computed field is now a `safe function` of a module (any other is refused, naming `safe`).
- `EVAL` (removed from the query language) is back, as the ad-hoc computed column `EVAL "formula"`.
- `catalog show` entries of computed fields carry `stored`, `volatile` and `heavy`; `--heavy` is the mark a person gives.
- `formulas/FILE.bas` blocks and a `"computed"` array in `files/NAME.file.json`; `tfmd basic check` reads a formulas file.
- A record's computed members are read-only in BASIC (`order.order_total`); the API shows a computed answer that is Invalid as `null`
  with its reason in `invalid`.
- `tfmd limits` lists `formula_steps` and `formula_ref_hops`; `tfmd limits` takes the global `--data-dir` / `--key-file` flags.
- Dropping a stored formula that has an index is refused until the index is off.

## Every program is read in the current language (names stage 2 part C)

Old -> new: the checker used to read a program that showed none of the new forms (no `end if`, no `..`) as an **old** one and let
the current rules go by. Now every program that `basic check`, `basic run` or a deployment compiles is in the current language;
an old program reaches it only through `tfmd basic convert` (and the import path that runs the converter first).

- A program asks no final `end`: `B0151` ("final END statement is missing") is gone.
- A bare `end` that closes a block is refused wherever it stands, naming the closer (`end if`, `end case`, `end try`, `end subroutine`) (B0240).
- `rollback` written outside a `transaction` block is refused (B0265); `write order` of a record made by `new(file)` and never given
  an id is refused, naming `write order to id` (B0266).
- A list position written with braces, `l{2}`, is refused naming `l[2]` (B0264); `l[2]` of a name that holds only lists is the
  second element (no longer the removed substring). Where the compiler does not know the value is a list, the run stops with
  `value.wrong_kind` saying the same. `order{f}` on a record (a computed field name) stays.
- A `for each` variable over a written path (`for each line in order.lines`) is the row: assigning its member (`line.qty = 7`)
  changes the order; `row = order.lines[2]` is a copy.
- A routine may be named `status` (a field `status` and a function `status`: `order.status` is the data, `order..status` the function).
- The `$legacy_forms` mode is gone from the run time as well: the converter's reports no longer advise it - a stored decimal is
  `format(x, decimals = 2)`, a scaled integer the program made is `x / 100`.

## The old file, lock, date and test forms are refused (names stage 2 part B)

Old -> new, each a compile error on its line that names the new form (`tfmd basic convert` rewrites the mechanical ones):

- `open 'orders' to f` -> nothing: the file is named where it is used (`orders`) (B0258).
- `read x from f, id [then ...] [else ...]` -> `x = read(orders, id)`, behind `if has(orders, id) then` where it may be missing (B0258).
- `exists(f, id)` -> `has(orders, id)` (B0259).
- `delete f, id else ...`, `write ... on error ...` -> a `try` with a `catch` (`catch 'record.missing'`) (B0258).
- `begin transaction` ... `commit` ... `end transaction`, `readu`, `readl`, `writeu`, `release`, a `locked` clause -> `transaction` ... `end transaction`
  (the end commits; a conflict is `record.conflict`) (B0260).
- `date_add(d, n)` -> `add_days(d, n)` (`add_months` for a month or year unit), `date_diff(a, b)` -> `days_between(a, b)`,
  `date_format(d, f)` -> `format(d, f)` (B0261).
- `is_empty(x)` -> `x is empty`, `is_invalid(x)` -> `x is invalid` (B0262).
- `$legacy_forms` -> nothing: a program sees the stored forms (B0263).

## A transaction waits for a record another session holds

Old -> new: a `write` or `delete` inside `transaction ... end transaction` that met a record another session held failed at once
with `sys.lock.refused`. It now waits for the lock up to 5 seconds (the wait of the API's lock requests) and only then raises
`sys.lock.timeout`, catchable, with every write of the block undone. `sys.lock.refused` is left for a deadlock (the error that was
`sys.locks.deadlock` inside a program is `sys.lock.refused` now).

## Natural numeric sort (an option)

Old -> new: text sorted only by the Unicode collation, so `file10` came before `file2`. It still does - **nothing changes order unless
asked** - and there is now natural order, which compares the runs of digits in text by value (`file1, file2, file10, file20, file100`;
`v1.9` before `v1.10`; a digit run of any length compares exactly). Ask for it in a sentence with `BY field NATURAL [DESC]` (a text
field; any other type is `422 query.natural_not_text`), in BASIC with the order words `'natural'` / `'natural.desc'` of `sort` and
`insert_sorted` and with `for each ... by KEY natural [desc]`, in a table's `sort` key with `natural` (the studio's heading button
**#**, *Sort naturally (2 before 10)*), or for good on a text field: `tfmd catalog field FILE NAME --natural`, `tfmd catalog natural FILE
FIELD on|off`, the catalog change `set_natural` (also `natural` in `define_field` / `alter_field`), and `natural` on each field of
`catalog show` and `GET /dbs/{db}/catalog`. For such a field `BY`, the `<` `>` `<=` `>=` `BETWEEN` tests and its index are natural;
`=` is unchanged; switching rebuilds the field's index at once and says so in one line. `--natural` on a field that is not text is
`422 catalog.natural_not_text` (exit 1). The query tree's sort key and test take `"natural": true`. `NATURAL` is now a query keyword,
so it can no longer be a field name. The MCP query tool's description names `BY field NATURAL`. BASIC's `compare` takes no order
word, so it has no natural form. A report's `breaks[n]` takes `"natural": true` (a text break column breaks in natural order, default
false), and a project form's `list.sort` key takes `natural` too (a text field only: `form.list_natural` otherwise); a form's
`list.sort` now also opens the studio's list in that order when the address has no sort of its own.

## A trusted program that no longer compiles stays in the trust list

Old -> new: `tfmd trust --list` (and `GET /dbs/{db}/trust`) walked only the programs the live deployment compiled, so a trusted program
whose source an old form no longer fits vanished from the listing while its trust stayed stored. It now lists every stored trust: such a
program shows `needs conversion: tfmd basic convert NAME` (a trust of a program not deployed at all shows `not deployed`), and
the API's trust gains `compiles` and `problem` (the first problem's code, or null). `tfmd trust --list` takes `--format json`
(`{"items": [...], "next": null}`, each item with `name`, `compiles`, `problem`, `trust`, `kind`, `runs_as`, `digest`). The trust is not changed.

## Master key rotation, step R1 (the routine rotation)

Old -> new: `tfmd key` knew only `restore`; it now has `tfmd key status [--format json|text]` and `tfmd key rotate [--new-kit]
[--kit-out FILE [--passphrase]] [--resume]`, which make a new master key, seal every key file again under it (key file version 2,
the header's generation and fingerprint change, every key in the body stays) and keep the recovery kit - the same paper opens every
backup, old and new - or, with `--new-kit`, make a new kit and void the old one. `needs kit N` (N the kit's number, by the kit that
made the backup) can now be produced: it is the state of a backup made under a kit this installation no longer holds, and only
`--new-kit` makes one. `backup status` `kit` gains `old`; `backup restore DB --backup STAMP --recovery-key-stdin` reads the old
paper in its own process. A limit is added: `key.kept_slots` (1,024). No route, MCP tool or studio page starts a rotation.

## BASIC part 2, stage 5 (names computed while the program runs)

Old -> new: nothing that ran stops running; names that were only known at run time are now written in the language instead of by
building text. `order{f}` is the field whose name `f` holds (read and assigned, matched ignoring case, typed as `order.amount` is),
`order{'lines'}[2]{'qty'}` a path, `read(catalog{fname}, id)` and `for each r in catalog{fname}` a file by computed name,
`catalog{fname}..fields` (and `..fields..count`, `catalog{fname}{'lines'}..fields`) the names of a file's fields and of a group's
members, and `form{'qty_' : i}.value` a form control. A computed name must be letters, digits and `_` and must exist; otherwise the run
stops with `name.invalid`, `file.unknown` or `field.unknown` (the message names the nearest: `amout` -> `amount`), all caught by a bare
`catch as err`; a file outside a narrowing grant is `permission.denied` with data `reason: "grant"`; `form{...}` outside a form is
`form.unavailable`. `fields` is a new library function (`x..fields`). In `execute`, an interpolated sentence written in place whose every
`{...}` is a name (`execute $'LIST {fname} BY {sort_field}'`) is not built-up text (no B0141 in code the API can reach, no B2012); a
`{...}` where a value goes is B0256 naming `using`, and values go as parameters: `execute 'LIST orders WHERE amount > :limit' using
limit = lim` (the executor receives them as `named`; the old positional `using a` is unchanged). A sentence built in a variable and
then `execute s` stays B0141, and its message now says to put the sentence directly in `execute`. `order..{x}` is a compile error.
`tfmd basic check` ends with `N places checked when the program runs` (text) or one finding of severity `info`, code `B0257`
(JSON); the language server marks each computed name with a hint (severity 4, `checked when the program runs`).

## BASIC part 2, stage 4 (routines and errors)

Old -> new: `local subroutine NAME` ... `end` / `local function NAME` ... `end` are written `subroutine NAME(...)` ... `end subroutine`
and `function NAME(...) as TYPE` ... `end function` (B0241; `tfmd basic convert` does it and adds the `shared` line the old routine
needed, because every routine's assigned names are now its own: a routine that sets `x` leaves the caller's `x` alone, and `shared NAME`
reaches the program's or the module's; a program variable READ in a routine without `shared` is B0244); a trailing `pure` is `safe
function` (B0242); `byval`, `in`, `out` and `inout` are gone, an argument goes by value unless the parameter says `byref` (B0243); a
bare `end` in a program that uses the new closers (`end if`, `end function`, `end subroutine`, `end try`) is B0240 naming the block's
own closer, and a routine is never closed by `return` or a bare `end`; `if c then` ... `else` ... `end if` is the block form;
`catch record.missing` and `@exception` are `catch 'record.missing' as err` and `err.code` / `err.message` / `err.field` / `err.line`
(B0246; `@exception.data` is `err.message`); a bare `catch` takes the registry's family and `value.*` and never a `sys.*` code (a
division by zero or a call that is wrong stops the run unless `catch 'sys.program.div_zero' as err` or `catch 'sys.*' as err` names it);
`sys.limit.call_depth` can be caught by that name; `throw 'code', 'message'` may not begin with `sys` or a first word tfmd raises
(B0245 for a literal, `throw.forged_code` at run time); a routine named like a built-in function (B0247) or like an enum, a constant or
a variable (B0248) is refused, and a `safe function` that is given a record must type it (B0249). Run-time error codes: `sys.program.
datatype.not_numeric` is `value.not_number`; `sys.program.invalid_date` is `value.not_date`; `sys.tag.conversion` is `value.wrong_kind`
(naming `add_days` for arithmetic on a date); `sys.collection.no_element` is `collection.no_element`; a value of the wrong kind written
to a typed field is `record.invalid` with `err.field` naming the field.

## BASIC part 2, stage 3 (loops over data and the quantifiers)

Old -> new: `for each order in orders where C by KEY [desc]` walks a file's rows (`select f to 2` / `readnext id from 2` are refused,
B0236, naming `for each`; `getlist 'x' to 2` / `savelist 'x' from 2`, B0238, naming a saved query); `ids = select(order in orders
where C)` is a list of ids; `count(line in order.lines where C)` filters and `sum(line.qty * line.price for line in order.lines
[where C])`, `any(...)`, `every(...)`, `no(...)` take a value over rows (`any(line in ... where ...)` is refused naming the value
form, B0230; `for each` inside the brackets is B0231; a name bound in brackets that shadows a variable is B0232); `every` over no
rows is false; `any order.tags = 'red'`, `every order.lines.qty > 0` and `no ...` say which values of a list or a column must match
(the bare comparison is B0225 where the kind is known and `value.wrong_kind` when it runs); `x like 'A%'` and `x matches regex 'a+'`
are the pattern tests, and the bare `matches` (the old pattern test) is refused, B0233, naming `matches regex` (the function form
`matches(x, pattern)` stays); a `where` may call only `safe` functions (B0234); assigning the `for each` variable or removing from
the collection being walked is B0235 ("select first, then remove"); a quantifier without a comparison is B0237. `safe function` is
read as a routine's prefix. `x is empty` is true of an empty list or collection.

## BASIC part 2, stages 1 and 2 (names, the dot, records by name; first part)

The language reads a record by its catalog names. Old -> new: a dotted name of a program (`total.cost`, `insert.sorted(l, x)`) is
B0207 as before (a name is letters, digits and `_`), but a dot after a value the program gave is now a **member**: `order.amount` the
data, `d..year` the function `year(d)` (both notations for every function, `x..f(a)` is `f(x, a)`); `o->member` is refused (B0221)
naming `..` and `.`; `read(orders, id)`, `read_or_new(orders, id)`, `has(orders, id)`, `new(orders)`, `write order`, `write order to
'ID'`, `delete orders, id`, `add order.lines, { ... }`, `remove order.lines[2]` replace `open`, `read x from f, id`, `exists`,
`write x to f, id` for a program in the new language; `x is invalid`, `x is not empty` and `x..original` test a value;
`add_days(d, n)` and `days_between(a, b)` are the two names of date arithmetic (`date_add` and `date_diff` stay until the old forms
are refused); `transaction ... end transaction` (a nested one joins; `rollback` undoes and leaves) is the one form of a transaction
(`begin transaction ... commit` stays until the old forms are refused). New codes B0221-B0229 (the arrow, a field the record does
not have, a function after one dot, a member written wrongly, values of different kinds, a read-only member assigned, a file the
catalog does not have, a name taken by a catalog file, a reserved name); `tfmd basic check --catalog FILE` finds the catalog's types.
The old forms `open`, `exists`, `begin transaction`, `commit`, `readu` and the like are not refused yet (the next part of stage 2).

## Backups (stage 6: the sealed kit file and off-site copies)

Additive. `tfmd backup kit --out FILE --passphrase` writes the kit sealed under a passphrase (file format `TFMD-KF1`, frozen: Argon2id
with ops 3 and 256 MiB, XChaCha20-Poly1305); `--kit-file FILE` on `tfmd backup kit --verify`, `tfmd install --restore` and
`tfmd key restore` reads it. Answers gain `sealed` (`backup kit --out`) and `source` (`typed` or `sealed_file`: `--verify`,
`install --restore`, `key restore`); `--verify`'s `reason` gains `passphrase`. New limits `backup.kit_passphrase_input` (256),
`backup.kit_file_input` (8192), `backup.kit_passphrase_min` (15). `tfmd backup offsite init | now | verify`, the system setting
`backup_offsite_folder` (empty = off), `schedule.offsite`, the status members `offsite` (top level and per database), the health
entries `same_disk`, `offsite_missing`, `offsite_copy_failed` and `offsite_damaged`, the `backup now` item's `offsite` and
`offsite_detail`, and the audit codes `backup.offsite_init`, `_copied`, `_failed`, `_missing`, `_verified`, `_pruned`. There is no
off-site route and no MCP tool. The system setting `backup_kit_proof` (`open`, `stick` delivered, `passphrase`, `paper`) says how the kit must be
proven kept (`open` is open backups and is set only at the terminal, with `backup security open`; at `stick` the kit may be written on
any storage off this machine): **at the delivered `stick` the standing `kit` and `kit_yearly` health entries are gone** (they stand at `passphrase` and `paper`,
as stage 5 built them); `backup status` gains the member `kit {level, made, kept_at}`; `--mark-kept --kit-file` is accepted at `passphrase`
only; the kit record gains `kept_via`. The drill's answer, audit entry and `last_drill` gain `source` (`local` or `offsite`); `offsite verify`
reports a copy under another master generation as `needs kit G`.

## Backups (the recovery key K2: short, visible, and a lock in every backup)

Changes the recovery key that stage 5 built, before any kit was printed (nothing is migrated: the K1 key is gone). The recovery key is
now a 115-bit random **secret**, typed as 25 characters in 5 groups of 5 (two of them check the rest; on paper `TFMD-K2-` and the 29
characters, 37 in all), instead of the master key itself (102 characters). It **opens** the master key through a 134-byte **lock**:
Argon2id (64 MiB, 3 passes) of the secret, then XChaCha20-Poly1305 over the master key. Every backup's MANIFEST carries a top-level member
`recovery` (`kit_id`, `kit_no`, `lock`, base64url; the manifest's MAC covers it) and `DATA/recovery.lock` (0600) holds the live lock. The
system database keeps the secret sealed (a record `recovery/KITID`, under the purpose key `kit-wrap`) and the kit's state per kit id
(`kit/KITID`); the first sealed backup, or the first `tfmd backup kit`, makes the secret. Typed at a terminal the key is **visible**, one
prompt per group (`Group 2 of 5:`), on the terminal's alternate screen that is cleared when the entry is accepted or aborted (Ctrl-C
too); a wrong group is named when the fifth is in and only it is asked again. The passphrase of a sealed kit file stays hidden and is
typed twice; its reader takes the one line that begins `TFMD-K2-`. Answers: `backup kit --out` and `--verify`, `install --restore` and
`key restore` carry `kit_id`, `kit_no` and `master_id` (`--verify`: `kit_id` and `installation_kit_id`; `key_id` and `installation_key_id`
are gone); the reasons are `form`, `group`, `checksum`, `other_key` (`id` is gone). `install --restore` opens every chosen backup's lock
with the typed secret before it writes anything and refuses a backup with no `recovery` member by name; it writes `DATA/recovery.lock`.
`key restore` opens `DATA/recovery.lock` (or the newest backup's lock). The audit gains `backup.recovery_made` and carries `kit_id`
where it carried `key_id`; `backup verify` records how many backups' own locks the stored secret opens (`kit_opens`,
`kit_not_opening`). The one-time proof of `--mark-kept` is keyed by the secret's derived key (`tfmd kit proof v2`). `needs kit N` names
the kit's number when the backup carries a lock. Old -> new: a K1 line (`TFMD-K1-`) is read by nothing.

## Backups (stage 5: the recovery key and the recovery kit)

Additive. `tfmd backup kit` shows the recovery key (the master key written for paper: `TFMD-K1-`, the key's id, 11 groups of six
characters each with a check character, and an 8-character checksum, 102 characters on one line) on the terminal;
`tfmd backup kit --out FILE` writes the kit to a new owner-only file; `tfmd backup kit --verify [--mark-kept]` types the key back and
says whether it is this installation's master key (`ok`, `key_id`, `installation_key_id`, `reason`, `group`, `marked`, `kept_at`);
`tfmd key restore --recovery-key-stdin` puts the master key back on the same machine; `tfmd install --restore DIR --recovery-key-stdin`
brings a whole installation back on a new machine from the backups in DIR, all or nothing ([backups.md](backups.md)). The key is read from
standard input only and is never an option, an argument or a variable; the commands that hold it are hardened and run in their own
process, never inside the server. There is no API route, no studio page and no MCP tool for it. The system audit entries
`backup.kit_made`, `backup.kit_verified`, `backup.kit_kept`, `backup.key_restored` and `backup.install_restored`; the health entries `kit`
(no recovery key made, or made and not proven kept) and `kit_yearly` in `GET /api/v1/system/backups/status` and `tfmd backup status`; the
limit `backup.recovery_key_input` (256 bytes) in `tfmd limits`. `tfmd` has a new top-level word, `key` (one verb, `restore`), and the
install's closing text names `sudo tfmd backup kit`. Old -> new: `tfmd backup kit`, `tfmd key restore` and `tfmd install --restore` (unknown
words, exit 2 or 1) -> the commands; `--passphrase` stays an unknown option (a sealed kit file is a later step).

## Backups (stage 4: restore drills and health)

Additive. `tfmd backup drill DB... | --all` replays the newest verified backup and the frames since it into a scratch folder,
compares the records with the live database at the same position, and re-checks the sums of every backup kept; every Sunday at
04:30 (server time zone) the server does the same for each database in `backup_scope` ([backups.md](backups.md)). The setting
`backup_drill_enabled` (`true` as delivered); the system audit entries `backup.drill_ok`, `backup.drill_failed` and
`backup.drill_skipped`. `GET /api/v1/system/backups/status` and `tfmd backup status` carry `last_drill` per database and at the top
(it was always `null` before), the health entries `drill_failed`, `drill_skipped` and `drill_disabled`, and `tfmd backup schedule`
and the status's `schedule` a `drill` part after the nightly members. While a failed drill stands for a database, prune removes none of
its backups (`backup prune --dry-run` says `drill_failed`). There is no API route and no MCP tool for a drill. Old -> new:
`tfmd backup drill` (an unknown word, exit 2) -> the command; the message of `tfmd settings show` for an unknown system setting
names `tfmd settings show` (it named the retired `tfmd settings list`).

## Backups (stage 3: restore and swap)

Additive, and one retired command. `tfmd backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME] [--from DIR]`
prepares a checked copy beside the live database (24 hours; one per database); `tfmd backup swap DB RESTORE_ID [--yes] [--exactly]` puts
it in place, keeping the old data in `NAME.before-restore-STAMP/` ([backups.md](backups.md)). The routes `POST /api/v1/system/restores`
and `POST /api/v1/system/restores/{id}/swap` (an admin in admin mode; the system database is the machine's only: `403 permission.denied`,
reason `machine`); the codes `restore.not_found`, `restore.expired`, `restore.replaced`, `restore.time_ambiguous`, `restore.time_range`,
`restore.gap`, `restore.master_key`, `restore.ledger` and `db.exists`. `GET /api/v1/system/backups/status` gains `line`, `prepared` and
`before_restore` per database and the health entries `restored_quiet`, `line_base_missing` and `prepared_copy`; a backup in the list
carries `abandoned`. A restored database starts **quiet**: the new database setting `jobs_paused` (off as delivered) is on, and its AI,
API and helper switches are off, until an administrator turns them back on. A database can no longer be named `x.prepared` or hold
`.before-restore-` (`tfmd db create`, `--as`). An open backup's `KEY` file also holds the field root, so an open backup restores on
another machine with its encrypted fields readable (earlier open backups restore there only with their master key). `/api/v1/system/backups`
refuses an unknown member naming it (as before). Old -> new: `tfmd restore ...` (retired earlier, answered a usage text) -> exit 2 naming
`tfmd backup restore`; `tfmd backup restore DB --swap` -> exit 2 naming `tfmd backup swap`.

## Backups (stages 1 and 2)

Additive. `tfmd backup now | list | verify | prune | schedule | status | security` ([backups.md](backups.md)); the routes
`POST` and `GET /api/v1/system/backups` and `GET /api/v1/system/backups/status` (an admin in admin mode); the settings `backup_enabled`,
`backup_time`, `backup_keep_days`, `backup_keep_min`, `backup_scope` and `backup_security` (`sealed`; `open` only at the terminal); the
codes `backup.not_found`, `backup.busy`, `backup.space` and `backup.failed`. The nightly backup is **on as delivered**, at 03:30 in the
server's time zone; `tfmd db create` makes a first backup. Every keyed value the server hands out (record and app ETags, bulk plan
approvals, table cursors) is now bound to the database's name too: one made before the upgrade is refused once and asked for again.
A file inside a backup is refused by every command that opens a database.

## v4 (the interface step, stage V4: signing in for apps)

Nothing changes for an install that does not turn it on: signing in for apps (OAuth 2.1 with PKCE, and the device grant - [oauth.md](oauth.md))
is **off as delivered**, and every path of it answers `404`.

New, additive: the settings `public_url`, `oauth_enabled`, `oauth_access_seconds`, `oauth_refresh_idle_seconds`,
`oauth_authorization_max_seconds`, `oauth_recent_signin_seconds`, `oauth_device_code_seconds`, `oauth_device_pending_max` and
`cors_origins`; `tfmd oauth on | off | status` and `tfmd oauth client add | list | show | update | disable | enable | rotate-secret | remove`;
the routes `/api/v1/system/oauth/clients`, `/api/v1/system/oauth/authorizations` and the person's own
`/api/v1/system/session/authorizations`; outside `/api/v1`: `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`,
`/oauth/device_authorization`, `/device` and the metadata `/.well-known/oauth-authorization-server`,
`/.well-known/oauth-protected-resource/mcp` and `.../api/v1/dbs/{db}`; access tokens `tfmda_...` with an audience (`api` or `mcp`), refresh
tokens `tfmdr_...`; `whoami` of an app's token adds `audience`, `client_id` and `authorization`; `GET /system/session` adds `notices`;
the studio's *Apps* page and the *Apps signed in as you* card of the Tokens page.

| Old | New |
|---|---|
| `GET /api/v1/problems` items have `code`, `status`, `statuses`, `message` | each item also has `kind`: `problem`, or `oauth` for the RFC 6749 codes of the OAuth endpoints (`invalid_grant`, `slow_down`, ...) |
| a `403` for a token that lacks a scope has no challenge | it carries `WWW-Authenticate: Bearer error="insufficient_scope", scope="..."` |
| the MCP endpoint refuses a request whose `Origin` is not its own host | it also accepts an `Origin` an administrator listed in `cors_origins` (empty as delivered) |
| a `401` on `/mcp` or `/api/v1/dbs/{db}/...` says `WWW-Authenticate: Bearer` | with signing in for apps on it says `Bearer resource_metadata="...", scope="read"` |

## v3 (the interface step, stage V3: the API review's additions)

The API grows by what the review of 24 Nov 2026 found missing; it removes one route and renames four MCP tools. Nothing else old changes.

| Old | New |
|---|---|
| `POST /dbs/{db}/transaction {"ops": [...]}` (answers `404 route.retired` naming the new route) | `POST /dbs/{db}/batch {"atomic": true, "items": [{"op": "put" \| "patch" \| "delete", "file", "id", "fields"?, "if_match"?}]}` -> `{"results": [{"index", "ok", "status", "body" \| "problem"}]}` |
| a failed operation's problem names `index` and `op` | it names `pointer` (`/items/N`) and `index` |
| a transaction's `put` with no precondition is `428 precondition.required` | a batch's `put` with no `if_match` creates (`412 record.duplicate` when the record exists); a `patch` and a `delete` need no `if_match` |
| `Accept: text/csv` on a records list answers one page of CSV | it answers the WHOLE list as a chunked stream from one snapshot, ending `#end,complete,N`; `application/x-ndjson` ends `{"end":"complete","count":N}`; another `Accept` is 406 |
| MCP tools `describe_catalog`, `get_query_page`, `get_program_source`, `check_project` | `get_catalog`, `get_query_result`, `get_program`, `check` (the snake case of the operation ids; the routes are marked `x-tfmd-agent-callable`) |
| OpenAPI `info.version` `v1`, `info.license` BSD-2-Clause | the build's version, `CC-BY-SA-4.0` (the description is documentation; client libraries generated from it are BSD-2-Clause by their own licence) |

New, additive: `GET /api/v1/` (the doorway), `GET /api/v1/version`, `GET /health/ready`, `GET /api/v1/whoami`, the `RateLimit-Policy` and
`RateLimit` headers on every signed-in answer, `POST .../records/get`, `?fields=`, `GET /dbs/{db}/files/{file}` (a file's description),
`?where=` on a records list, the change feed `GET /dbs/{db}/changes?since=` and its live tail (database setting `changes_keep`, `410 changes.gap`),
`Idempotency-Key` on every POST that is not read-only (`422 idempotency.mismatch`), operations (`Prefer: respond-async` -> `202`,
`GET /dbs/{db}/operations/{id}`, `POST .../cancel`, `404 operation.not_found`, `409 operation.finished`), streamed exports, the generated
table of every operation in [api.md](api.md#every-operation), `x-tfmd-scope`, `x-tfmd-long-running` and `x-tfmd-agent-callable` in the OpenAPI
document, `Problem` as a union told apart by `code`, shared paging parameters and per-route security. The Python client gained `batch`,
`whoami`, `get_records`, `file_description`, `changes`, `follow_changes`, `start_operation`, `export_records` and `idempotency_key=`.

## After v2: a field compared with another field

The one condition language compares a field with another field of the same record: `WHERE shipped_qty < ordered_qty`,
`WHERE amount > customer.credit_limit`, in a sentence, in a tree (`"field_right"`), in a form's `where` and rules, `where_fixed`, a saved
query, a bulk plan and the MCP tools. Nothing old changes; a word on the right of a comparison that is no field is refused naming the field
it is not and showing the quoted text value. See [queries.md](queries.md#a-field-compared-with-another-field-of-the-same-record).

## v2 (the interface step, stage V2: the words and the files)

A second clean break, of the command line, the query words and the project files. The old forms are refused, each with a message that
names the new one (a usage error exits 2); `tfmd query convert` and `tfmd basic convert` rewrite stored text.

### The command line: `tfmd NOUN VERB [ARGS] [--db NAME]`

| Old | New |
|---|---|
| `tfmd query DB "S"` | `tfmd query run "S" --db DB` |
| `tfmd query ... --format csv` | `tfmd query run ... --as csv` (`--format` is the form of the answer: `text` or `json`; `--as` is a document a command makes) |
| `tfmd report run ... --format html\|text\|csv\|pdf` | `tfmd report run ... --as html\|text\|csv\|pdf` |
| `--json` | `--format json` (everywhere) |
| `--key FILE` | `--key-file FILE` |
| `tfmd catalog CMD DB ...` | `tfmd catalog CMD ... --db DB` (`catalog timezone ZONE --db DB`) |
| `tfmd audit verify DB` | `tfmd audit verify --db DB` (`--db system` for the system's own) |
| `tfmd user role NAME DB ROLE` | `tfmd user role NAME ROLE --db DB` |
| `tfmd user grant NAME DB ROLE ...` | `tfmd user role NAME ROLE --db DB`, then `tfmd user grant NAME --db DB ...` (a grant narrows the role: refused when the person has none) |
| `tfmd user tier` | `tfmd user role` |
| `tfmd user revoke NAME DB` | `tfmd user revoke NAME --db DB` |
| `tfmd deploy DIR --db DB` | `tfmd project deploy DIR --db DB [--promote]` |
| `tfmd check DIR` | `tfmd project check DIR [--db DB]` (`tfmd report check` goes into it) |
| `tfmd pull --db DB DIR` | `tfmd project pull DIR --db DB` (the catalog comes back as `files/NAME.file.json`) |
| `tfmd promote DB VERSION` | `tfmd deployment promote VERSION --db DB` |
| `tfmd approve` | `tfmd trust NAME --db DB --digest D [--definer] [--os PATH]`; `tfmd trust --list --db DB` |
| `tfmd test` | `tfmd basic test` |
| `tfmd basic run FILE --db PATH --key FILE` | `tfmd basic run FILE --db NAME [--data-dir DIR] [--key-file FILE]` |
| `tfmd settings list`, `tfmd settings get NAME` | `tfmd settings show [NAME]` |
| `tfmd db restore NAME --from DIR` | `tfmd db undo-migrate NAME --from DIR` |
| `tfmd lists DB list\|delete` | held results: `POST /api/v1/dbs/{db}/results/{id}/save` (`GET /dbs/{db}/lists` goes) |
| `*_secs` and `*_ms` settings; `job schedule --time-ms` | `*_seconds` (fractions allowed); `--time-seconds` (a stored override under the old name is read under the new) |

A usage error (an unknown noun, verb or flag, a missing argument, a bad `--format`, an old form) exits 2; a well-formed command the system
refuses exits 1. A stored token scope `write` is `create, update, delete`; `call` is `run`.

### The query words

| Old | New |
|---|---|
| `WITH` | `WHERE` |
| `a->b` | `a.b` (a group's column: `lines.qty`) |
| `SORT` | `LIST` (with `BY` for the order) |
| `BY.DSND k`, `BY.EXP k`, `BY.EXP.DSND k` | `BY k DESC`, `BY k EXPLODE`, `BY k EXPLODE DESC` |
| `PER.EXP k` | `PER k EXPLODE` |
| `BREAK-ON`, `DET-SUPP`, `ID-SUPP` | `BREAK ON`, `NO DETAIL`, `NO ID` |
| `SAMPLE n` | `LIMIT n` |
| `IN ("a", "b")` | `IN ["a", "b"]` |
| `rel->(a AND b)` | `any(line.a AND line.b for line in rel)` |
| `IS MISSING` | `IS EMPTY` |
| `SELECT ... TO name SAVE` | `SELECT ... TO name`, then `POST /dbs/{db}/results/{id}/save {"name"}` |
| the tree's `when`, `det_supp`, `id_supp`, `sample`, `save`; the verb `sort` | `values_where`, `no_detail`, `no_id`, `limit` (the smaller of the two); gone; `list` |

`DESC`, `EXPLODE`, `BREAK`, `WHERE`, `FOR` and the rest of the query words are reserved: a field cannot have one for its name. A stored condition
(a form's `where` or a rule's `when`, `where_fixed`, a bulk plan, an MCP condition) writes `ANY`, `EVERY` or `NO` in front of a comparison with a list
or a group's column; only a sentence typed at a prompt reads the bare comparison as `ANY`.

### The project files

`"tfmd": "form/1"` (and `app/1`, `query/1`, `report/1`) is `"tfmd": 1`. The kinds are `programs/NAME.bas`, `forms/NAME.form.json`,
`apps/NAME.app.json`, `queries/NAME.query.json`, `reports/NAME.report.json` and `files/NAME.file.json`; a name is lower-case letters, digits and `_`
(`project.bad_name` otherwise; a name is never folded). A list field is `"list": true`.

### V2, finished

- `any / every / no (... for x in GROUP)` over a catalog group; `every` over no rows is false.
- A form rule's `when` is the query condition (no rule language of its own); it reads only fields the form carries, a ref path such as `holder.region` only when that path is itself a field of the form.
- `:me` and `:today` in every query, a saved query's `where_fixed`, a bulk plan's `where` and MCP's `where`; a tree is taken in all of them; a bare list comparison is refused naming `ANY`.
- `files/NAME.file.json` is applied when its version is promoted; a retype that would make stored values invalid is refused (422 `deploy.invalid`, exit 1), naming the field and the record count.
- A program is `programs/NAME.bas` with a canonical name (`project.bad_name`, `project.misplaced`).
- `GET /dbs/{db}/results` lists held and kept results; `DELETE /dbs/{db}/results/{id-or-name}` drops a kept one, after a restart too.
- `tfmd query convert` without `--db` says which names need `--db NAME`; a saved query's tree has bare group columns qualified; `tfmd basic convert` reports a sentence built from parts with its line.

- A form rule that follows a ref (`customer.name`, a field of the form) now holds; a declared file keeps its name as declared; a declaration that would make stored values invalid is refused at deploy, not only at promote; `tfmd query convert` leaves a sentence already in the new words alone, with a catalog too; `basic check` names every retired word of a sentence in an `execute` literal.

## v1 (the interface step, stage V1)

One clean break of the HTTP API, applied to the whole product at once: the server, the command line, the console, the MCP tools, the
client libraries and these pages. The API is now under **`/api/v1`**. There is no compatibility layer: nothing of the old API is
answered with its old meaning. A request to `/api/v0/...` answers `404` with the problem `route.retired`, which names the new path
(`{"code": "route.retired", "route": "/api/v1/dbs/..."}`), and so does a route that was retired inside v1. Databases made by an earlier
build open as before (stored grants and tokens that still say `write` or `call` are read as the new rights, see "Vocabulary"); nothing
stored is rewritten.

### Routes

Every route moved from `/api/v0` to `/api/v1`. The ones whose path changed beyond the prefix:

| Old (`/api/v0`) | New (`/api/v1`) |
|---|---|
| `GET /databases` | `GET /dbs` |
| `/db/{db}/...` (every route of one database) | `/dbs/{db}/...` |
| `/session`, `/session/totp`, `/session/password`, `/session/elevate`, `/session/admin-password`, `/session/preferences`, `/session/access` | `/system/session`, `/system/session/totp`, `/system/session/password`, `/system/session/elevate`, `/system/session/admin-password`, `/system/session/preferences`, `/system/session/access` |
| `/tokens`, `/tokens/{token}` | `/system/tokens`, `/system/tokens/{token}` |
| `/users`, `/users/{name}`, `/users/{name}/grants/{db}` | `/system/users`, `/system/users/{name}`, `/system/users/{name}/grants/{db}` |
| `/system/audit`, `/system/settings`, `/system/limits`, `/system/sessions`, `/system/sessions/{id}` | the same paths under `/api/v1` |
| `GET /db/system/audit/verify` | `GET /system/audit/verify` |
| `GET /settings/registry` | `GET /system/settings/registry` |
| `/ai/providers`, `/ai/providers/{provider}`, `/ai/limits`, `/ai/standing` | `/system/ai/providers`, `/system/ai/providers/{provider}`, `/system/ai/limits`, `/system/ai/standing` |
| `/db/{db}/ai`, `/ai/ask`, `/ai/explain`, `/ai/basic`, `/ai/settings`, `/ai/standing` | `/dbs/{db}/ai...` (the same tails) |
| `GET /approvals`, `POST /approvals/batch`, `GET /approvals/{id}`, `POST /approvals/{id}/approve`, `POST /approvals/{id}/reject` (an agent's act, decided by a person) | `GET /dbs/{db}/approvals`, `POST /dbs/{db}/approvals/batch`, `GET /dbs/{db}/approvals/{id}`, `POST /dbs/{db}/approvals/{id}/approve`, `POST /dbs/{db}/approvals/{id}/reject` (an approval belongs to a database; the list is the caller's approvals in it) |
| `GET /db/{db}/approvals`, `PUT /db/{db}/approvals/{name}`, `DELETE /db/{db}/approvals/{name}` (a program's definer / `os` rights, by digest) | `GET /dbs/{db}/trust`, `PUT /dbs/{db}/programs/{name}/trust`, `DELETE /dbs/{db}/programs/{name}/trust` |
| `POST /db/{db}/deploy` | `POST /dbs/{db}/deployments` (answers `201` with a `Location`) |
| `GET /db/{db}/deployments/{v}`, `POST /db/{db}/deployments/{v}/promote` | `GET /dbs/{db}/deployments/{version}`, `POST /dbs/{db}/deployments/{version}/promote` |
| `POST /db/{db}/check`, `POST /db/{db}/basic/check`, `POST /db/{db}/reports/check`, `POST /db/{db}/catalog/check` | one route: `POST /dbs/{db}/check` with `{"kind": "project" \| "basic" \| "catalog" \| "report", ...}`; the other members are the old bodies; a missing `kind` is `request.invalid` |
| `POST /db/{db}/locks/release` (an administrator forces) and `DELETE /db/{db}/locks/{lock}` | one route: `DELETE /dbs/{db}/locks/{lock}` (your own lock; an admin in admin mode may release any lock of the database; the number is the one the list shows) |
| `GET /db/{db}/query/results/{id}`, `DELETE /db/{db}/query/results/{id}` | `GET /dbs/{db}/results/{id}`, `DELETE /dbs/{db}/results/{id}` |
| `GET /db/{db}/programs?source=1` | the list carries no source by default; `?source=true` adds it; `GET /dbs/{db}/programs/{name}?version=` answers one program with its `source` (`Accept: text/plain` gives the bare source) |
| `GET /schemas/{schema}`, `GET /basic/reference.json`, `GET /openapi.json` | the same tails under `/api/v1` |
| (none) | `GET /api/v1/problems`: the registry of problem codes (public) |

Unchanged tails (only the prefix moved): `files`, `records`, `transaction`, `locks` (POST, GET), `events`, `audit`, `breakglass`, `settings`,
`query`, `query/explain`, `query/sentence`, `catalog`, `catalog/changes`, `catalog/suggest`, `lists`, `programs`, `call/{name}`,
`openapi.json`, `jobs`, `reports`, `apps`, `bulk`, `printers`, `admin/printers`, `grant-targets`, `files/{file}/report`.
`/health` stays at the root.

### Vocabulary

| Old | New |
|---|---|
| `tier` (the JSON member, the word, the CLI) | `role`: `admin` (the person's own role, used only in admin mode), `developer`, `user` (per database). A user's `role` is `"admin"` or `"none"`; a grant's and a token's `role` is `developer` or `user`. `PATCH /system/users/{name}` takes `{"role": "admin" \| "none"}`; `POST /system/users` takes `role` as well as `admin: true \| false` (not both) |
| the right `write` | `create` and `update` (a `write` in a new grant answers `422 right.retired`; a stored grant that says `write` is read as `create` + `update`) |
| the right `call` | `run` (`422 right.retired`; a stored `call` is read as `run`) |
| rights `read`, `write`, `delete`, `call` (as the grants spell them) | `read`, `create`, `update`, `delete`, `run` |
| token scopes `read`, `write`, `deploy`, `call` | `read`, `create`, `update`, `delete`, `run`, `deploy` (`write` -> `create`, `update` and `delete`; `call` -> `run`; naming a retired scope answers `422 scope.retired`; a stored token that says `write` or `call` is read as the new scopes) |
| the scope a route needs: `write` for every change | by method: a `GET` and the POSTs that only look need `read`; a `POST` needs `create`, a `PUT` / `PATCH` `update` (a `PUT` with `If-None-Match: *` needs `create`), a `DELETE` `delete`; deploy and promote need `deploy`; calls and jobs need `run` |
| an `approval` of a program (definer rights, `os` access, by source digest) | a **trust**: `tfmd trust`, `/dbs/{db}/trust`, `PUT /dbs/{db}/programs/{name}/trust`; "approval" now means only a person approving an AI agent's act |
| a "closed switch" as a mixed set of codes | a **gate**: `403 permission.denied` with `reason: "gate"` and `gate: "<switch>"` (`ai`, `ai_enabled`, `api`, `api_enabled`, `apps_enabled`, `users_read_raw`) |
| the console's and MCP's `write` scope wording | `create`, `update`, `delete` (MCP: `put_record` needs `create` or `update`, `delete_record` needs `delete`, `call_subroutine` needs `run`, `deploy_candidate` needs `deploy`) |

### Problems (the error codes)

Every error is one problem document: `type`, `title`, `status`, `code`, `detail`, `instance`, and members that carry the place of the
problem. The codes are one registry (`GET /api/v1/problems`; the table in [api.md](api.md#errors)). The one `403` is
`permission.denied` with a `reason`.

| Old code | New |
|---|---|
| `auth.forbidden` (not the admin role, or a token on an admin route; a route needing a developer) | `403 permission.denied`, `reason: "role"` |
| `auth.elevation_required` | `403 permission.denied`, `reason: "admin_mode"` |
| `auth.scope_missing` | `403 permission.denied`, `reason: "scope"` |
| `auth.raw_access_off` | `403 permission.denied`, `reason: "gate"`, `gate: "users_read_raw"` |
| `field.decrypt_required` | `403 permission.denied`, `reason: "field"` (member `field`) |
| `token.api_off` | `403 permission.denied`, `reason: "gate"`, `gate: "api"` |
| `token.api_disabled` | `403 permission.denied`, `reason: "gate"`, `gate: "api_enabled"` |
| `token.service_disabled` | `403 permission.denied`, `reason: "gate"`, `gate: "api"` |
| `token.not_allowed` (a token on a person-only act) | `403 permission.denied`, `reason: "scope"` (an admin route: `reason: "role"`) |
| the closed AI switches (`ai.db_off`, `ai.person_off`) | `403 permission.denied`, `reason: "gate"`, `gate: "ai_enabled"` / `"ai"` |
| the closed apps switch | `403 permission.denied`, `reason: "gate"`, `gate: "apps_enabled"` (while `apps_paused` is on: `503 app.paused`, as before) |
| `ai.sensitive_refused` | `403 permission.denied`, `reason: "sensitive"` |
| `table.view_app_forbidden` | `403 permission.denied`, `reason: "role"` |
| `query.permission`, `sys.permission.*` | `403 permission.denied`, `reason: "grant"` (members `file`, `position`, `suggestions` kept) |
| a catalog change that needs admin mode | `403 permission.denied`, `reason: "admin_mode"` (member `op`) |
| `bulk.not_your_plan`, `bulk.not_yours`, `approval.not_yours` | `403 permission.denied`, `reason: "role"` |
| `token.invalid` | `auth.token_invalid` (`401`) |
| `record.exists`, `record.duplicate_id` and every duplicate-row code | `record.duplicate`: `412` when a create-only write (`If-None-Match: *`) finds the record, `409` for a create without that header; `412 record.conflict` stays for a failed `If-Match` |
| `ai.no_provider`, `ai.no_key` | `409 ai.not_available` with the member `why` |
| `ai.limit_tokens_per_day`, `ai.limit_request_bytes`, `ai.limit_reply_bytes`, `ai.limit_timeout_secs`, `ai.limit_max_answer_tokens` (`429` / `422` / `504`) | `429 ai.limit` with `Retry-After` and the member `limit` naming which; a provider time-out is `429 ai.limit`, no longer `504` |
| `report.invalid_param`, `report.print_refused` | `422 report.invalid` (the problem lists what is wrong) |
| `report.printer` | `502 report.print_failed` |
| `list.delete_failed` | `500 server.internal` |
| (new) | `route.retired`, `right.retired`, `scope.retired`, `precondition.required` for every replace, `file.undescribed`, `field.unknown`, `field.invalid`, `field.computed`, `record.id_mismatch`, `job.cannot_run`, `call.cannot_run`, `ai.provider_not_found`, `ai.standing_secret` |

Status changes:

| Case | Old | New |
|---|---|---|
| a sign-in locked for a while (five wrong passwords) | `403 auth.locked` | `429 auth.locked` with `Retry-After` |
| admin mode locked for a while | `403 auth.elevation_locked` | `429 auth.elevation_locked` with `Retry-After` |
| a user an administrator locked, signing in | `403 auth.locked` | `401 auth.invalid_credentials` (the same answer as a wrong password) |
| a gate that is off (a closed switch) | `403` with its own code | `403 permission.denied`, `reason: "gate"` (`503` only for maintenance: `app.paused`) |
| creating a record that exists | `412 record.exists` | `412 record.duplicate` (`If-None-Match: *`); `409 record.duplicate` without that header |
| replacing a record with neither `If-Match` nor `If-None-Match` | accepted for a record that did not exist | `428 precondition.required` always |
| both `If-Match` and `If-None-Match` | (undefined) | `400 request.invalid` |
| a value that does not fit its field's type, in a record write | stored as sent | `422 field.invalid` with the member `field` |
| a field name the catalog does not have | (fields were positions) | `422 field.unknown` with `field` and `suggestions` |
| a value a `save` handler returns that fails validation | `422 form.invalid_value` | `422 field.invalid` naming `field` |
| a form that does not allow the act (`form.not_allowed`) | `403 form.not_allowed` | `403 permission.denied`, `reason: "grant"` |
| a page size over the maximum | clamped | `400 request.invalid` |
| a helper limit | `422`, `429`, `504` | `429 ai.limit` with `Retry-After` |
| a PDF that could not be made (`report.pdf`) | `500 report.pdf` | `500 server.internal` |

The problem's `detail` is now always one plain sentence that says what is wrong and what to do ("The record changed since you read it.
Read it again and retry."). The place of a problem is its own member: `file`, `line`, `column`, `field`, `position`, `op`, `index`,
`gate`, never part of the sentence. `instance` is the request id, the same as the `X-Request-Id` header of every answer and the
`request_id` member of the server's log line for the request.

### The record

| Old | New |
|---|---|
| `{"id": "O1", "fields": [[["C1"]], [["2026-04-01"]], ...]}`, a field is a list of values, each a list of subvalues, by position | `{"id": "O1", "etag": "\"...\"", "fields": {"CUSTOMER": "C1", "ODATE": "2026-04-01", ...}, "masked": [...], "invalid": {...}}`, fields **by name** (a list field is a list of texts; a group is a list of row objects). The positional form is `?view=raw`, on an undescribed file or for a developer who asks |
| `GET` of an undescribed file shows positions | `409 file.undescribed` ("Describe the fields first, or ask for the raw view with ?view=raw.") |
| the `ETag` is a hash of the stored bytes | the **keyed ETag** of what the caller can see (an HMAC with the database's key); in the `ETag` header of every single-record answer and in each record's `etag` |
| `PUT` writes (creates or replaces), `{"fields": [...]}` | `PUT` creates with `If-None-Match: *` or replaces the whole record with `If-Match`; **`PATCH`** changes only the fields sent; `POST .../records` creates with the next sequential id; the body is `{"fields": {...}}` |
| `{"id","etag","created": true}` as the answer of a write | the record itself in the one shape (`201` for a create), with the `ETag` header; the `created` member is gone |
| an `etag`, `if_match` or `if_none_match` member in a body | refused (`400 request.invalid`): a precondition is a header; inside a `transaction` each operation carries `if_match` (and `if_none_match`: `"*"`) |
| `{"results": [...]}` of a transaction | `{"items": [{"op","file","id","etag"}]}`; a problem inside names `op` (the zero-based position) |
| numbers and decimals in query cells as JSON numbers | decimals as canonical strings at the field's scale (`"250.50"`); `integer` stays a number; `boolean` stays `true` / `false` |
| a stored value that does not fit its type, shown as stored | shown as `null`, and `invalid` holds its original text |
| encrypted fields, `encrypted: [2]` (positions), `PATCH /files/{file}` `{"encrypted": [2]}` | field **names**: `"encrypted": ["TAXID"]`; an undescribed position is `F2`; a grant's `decrypt` is `{"FILE": ["NAME"]}`; the `breakglass` body's `field` is the name |
| `define_field` needs `pos` | `pos` is optional (the next free position) |
| the app routes' `PATCH .../records` batch | `POST .../forms/{form}/records/batch`; `PATCH` and `PUT` now act on one record, as on the file routes |
| the app record, `{"id","fields","etag","saved_at"}` | the same shape as the file record (`id`, `etag`, `fields`, `masked`, `invalid`) and `saved_at` as an RFC 3339 string |

### Lists and paging

| Old | New |
|---|---|
| `{"databases": [...]}`, `{"files": [...]}`, `{"records": [...], "next": "ID"}`, `{"users": [...]}`, `{"tokens": [...]}`, `{"jobs": [...]}`, `{"settings": [...]}`, `{"limits": [...]}`, `{"approvals": [...]}`, `{"printers": [...]}`, `{"times": [...]}`, `{"suggestions": [...]}` | `{"items": [...], "next": null \| "CURSOR"}` for every list |
| `?after=ID` | `?cursor=NEXT` (the `next` of the answer before; opaque; a bad one is `400 request.invalid`; `after` is refused naming `cursor`) |
| `?limit=N` and `?offset=N` as the page | `?page_size=N` (1 to 1000, default 100; more is `400`, not clamped); `limit` only caps an answer (a query's `LIMIT`, a held result's total) |
| (none) | a `Link: <URL>; rel="next"` header when `next` is not `null` |
| the table source's `limit` (1 to 500, default 50) | `page_size` (1 to 500, default 50); a held page takes `cursor` and `page_size` |
| `?all=1`, `?source=1`, `?anchors=1` | `?all=true`, `?source=true`, `?anchors=true`; a `1` is `400 request.invalid` |
| the audit list `after` (a sequence number) | `cursor` |

### Times and durations

A point in time is an RFC 3339 UTC string (millisecond precision, `Z`) in a member named `*_at`; a duration is a number of seconds
(fractions allowed) in a member named `*_seconds`. No millisecond count remains anywhere in a request, an answer or a setting.

| Old | New |
|---|---|
| a user's `locked_until` | `unlocks_at` |
| `last_signin` | `last_signin_at` |
| a user's `created`; a token's `created`, `expires` | `created_at`, `expires_at` |
| a user's `tier` | `role` |
| the session's `elevated_seconds_left` | `expires_at` (the end of admin mode, `null` when not in it) |
| a deployment's `created`, `promoted` | `created_at`, `promoted_at` |
| an audit entry's or an event's `time` | `at` |
| an approval's `created`, `expires`, `decided_at` (milliseconds), and the list's `now` | `created_at`, `expires_at`, `decided_at` (RFC 3339), `now_at`; an approval's `person` and `request` are as before |
| a held result's `expires_in` | `expires_at` |
| a lock request's `wait_ms` | `wait_seconds` (`wait_ms` is refused) |
| a job's `time_ms` | `time_seconds` |
| a job's `retry_wait_secs`; `{"seconds": N}` of an every-schedule | `retry_wait_seconds`; `{"kind": "every", "every_seconds": N}` |
| a job's `created`, `next`, `last_run`; a run's `started`, `finished` | `created_at`, `next_at`, `last_run_at`; `started_at`, `finished_at` |
| a job's `GET .../next?from=YYYY-MM-DD HH:MM` and `{"times": [{"at": ms, "local": ...}]}` | `from` is an RFC 3339 instant; the answer is `{"items": [{"at": "RFC 3339", "local": "YYYY-MM-DD HH:MM"}]}` |
| `POST /call/{name}` `time_ms` | `time_seconds` (`time_ms` is `400`, naming `time_seconds`) |
| an AI provider's `updated_ms` | `updated_at` |
| the AI limits `timeout_secs` | `timeout_seconds` |
| the sessions list's `created`, `last_seen` | `created_at`, `last_seen_at` |
| a bulk plan's expiry (milliseconds) | `expires_at`; the undo's `undo_expires_at` |
| a break-glass answer's expiry | `expires_at` |
| an audit-verify answer without a time | `verified_at` |

Settings (the old name is **refused**, `422 settings.invalid`, naming the new one; `tfmd settings export` writes the new names):

| Old | New |
|---|---|
| `elevate_window_secs` | `elevate_window_seconds` |
| `session_idle_secs` | `session_idle_seconds` |
| `session_absolute_secs` | `session_absolute_seconds` |
| `ai_timeout_secs` | `ai_timeout_seconds` |

The limits registry follows the same rule: every id ending in `_secs` or `_ms` now ends in `_seconds` and its value is in seconds
(`storage.snapshot_seconds`, `storage.busy_seconds`, `query.held_seconds`, `table.held_seconds`, `bulk.plan_seconds`,
`ai.timeout_seconds`, `agent.approval_seconds`, `person.elevate_seconds`, `lock.wait_seconds`; [limits.md](limits.md)).

### Other members

| Old | New |
|---|---|
| a held query's answer: `expires_in`, `next` (a URL) | `expires_at`, `next` (an opaque cursor) and a `Link` header |
| a job's `GET .../runs?limit=` (a page) | `page_size` and `cursor` (`limit` caps how many runs are read) |
| a program's `approved` | `trusted` (and `trust`, the trust or `null`) |
| an approval of a program: `{name, hash, paths, at}` | a trust: `{name, digest, definer, os, os_change, trusted_by, trusted_at, current}` (`hash` -> `digest`, `paths` -> `os`) |
| a deployment's `promote.path` of `/api/v0/db/...` | `/api/v1/dbs/{db}/deployments/{version}/promote` |
| lock answers `{"lock": 1, ...}` and a list of `{"lock", ...}` | the same member `lock`; the list is `items` and holds `{lock, file, id, mode, waiting, holder, session}`; a lock taken implicitly by a write has `lock: null` and cannot be released by number |
| the single-lock force-release by file and id | gone: release by the number the list shows |
| an app's audience `{"tiers": [...], "people": [...]}` | `{"roles": [...], "people": [...]}` |
| a user's `grants` with `decrypt` positions | `decrypt` by field names |
| `GET /grant-targets` `{"files": [...]}` | `{"db", "items": [{"name", "encrypted": [names]}], "next"}` |
| `GET /system/settings/registry` `{"settings": [...]}` | `{"items": [...], "next": null}` |
| `GET /system/limits` `{"limits": [...]}` | `{"items": [...], "next": ...}` (the whole table unless `page_size` or `cursor` is sent) |
| `GET .../lists` `{"lists": [...]}` | `{"items": [...], "next": null}`, each with `created_at` |
| `GET .../catalog/suggest` | `{"items": [...], "next", "notes", "applied"}` |
| the AI providers answer | `{"items": [...], "next", "limits"}` |
| a printers list `{"enabled", "printers": [...]}` | unchanged in meaning; in `items` |
| `POST .../bulk/{plan}/run` and `undo`: right and scope `write` | `update` |
| a catalog change that creates a file: scope `write` | `create` |
| a mistyped setting: the nearest name suggested | unchanged; an old `*_secs` / `*_ms` name now gets its `*_seconds` replacement |

### Command line

| Old | New |
|---|---|
| `tfmd user tier NAME admin\|none` | `tfmd user role NAME admin\|none` |
| `tfmd user grant NAME DB developer\|user` for a role change | `tfmd user role NAME DB developer\|user` (keeps an existing grant's files, encrypted fields and `os`); `tfmd user grant` keeps its flags |
| `--file FILE=read,write,delete,call` | `--file FILE=read,create,update,delete,run` (`write` and `call` are refused naming the replacements) |
| `tfmd token create --scopes read,write,deploy,call` | `--scopes read,create,update,delete,run,deploy` (`write` and `call` are refused) |
| `tfmd approve NAME --db DB --hash H --path P` | `tfmd trust NAME --db DB --digest D [--definer] [--os PATH[:rw]...]`; `tfmd trust --list --db DB`; `tfmd trust --withdraw NAME`. `tfmd approve` now only says so and exits 1; `--hash` and `--path` are refused |
| `tfmd job schedule ... --time-ms N` | `--time-seconds N` (fractions allowed); `--retry-wait` is in seconds as before |
| `tfmd settings set elevate_window_secs 600` (and the other `_secs`) | `tfmd settings set elevate_window_seconds 600` |
| `tfmd user grant ... --decrypt FILE=3,4` (field positions) | `--decrypt FILE=FIELD,FIELD` (field names, as the API names them; a number is refused) |
| the console's, the client libraries' and MCP's paths | `/api/v1` |

The audit trail names a trust as `trust NAME` and `withdraw trust NAME`.

### Points settled after the first V1 build

| Case | Answer |
|---|---|
| MCP `put_record` on a record that exists | a **partial** update (a `PATCH`): only the fields sent change, the others stay; the approval's description lists every field the write would change, old -> new (masked where the person may not read it) |
| a create-only write (`If-None-Match: *`) on a record that exists, on the file routes and the app routes | `412 record.duplicate` (`409 record.duplicate` for a create without that header) |
| an answer of the administration socket | carries `X-Request-Id` (a problem: also `instance`); its codes `admin.denied`, `admin.malformed`, `admin.unknown_command`, `admin.other_data_dir` are in the registry |
| a form handler's fault | the log line carries the request's `request_id` (the problem's `instance`); the separate `fault_id` / `log_id` are gone |
| an old member in a body (`tier`, `tiers`, a job's `retry_wait_ms`, a schedule's `seconds`, the AI limit `timeout_secs`, ...) | refused, naming the new member; never ignored |
| defining a job that exists | `409 job.exists`; a job is changed with `PATCH /dbs/{db}/jobs/{id}` (`PUT` is gone) |
| a records list asked with `Accept: text/csv` | CSV (a header row, a row per record); the next page only in `Link` |
| the console's element ids and message keys named `tier` | `role` (`#role`, `ppl.fact.role`, ...) |
| saving a query list through MCP | `403 permission.denied`, `reason: "role"` (the agent door never writes), no longer `scope` |

### Client libraries and tools

The Python client (`tfmd_client`), the MCP server (`tfmd mcp --stdio`) and the web console speak `/api/v1` only; see
[python.md](python.md), [agents.md](agents.md) and [studio.md](studio.md). `put_record`'s `fields` is an object by field name, and the
`check_project` tool sends `{"kind": "project", ...}`.
