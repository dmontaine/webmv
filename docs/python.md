Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# The Python client

A small client for the [HTTP API](api.md), for scripts and for AI tools that write Python. It is **one folder, standard library only**
(Python 3.12 or later; nothing to install from the internet), so it runs on the system `python3` of Debian 13 and of Ubuntu 26.04 as it is. It lives in
`clients/python/` of the WebMV source. It is for programs: a person signs in through the studio ([studio.md](studio.md)) and makes
a token there. It speaks `/api/v1` only; what changed from the first release is in [changelog.md](changelog.md).

## Install

Either copy the folder `clients/python/webmv/` next to your script (that is all: `import webmv` works from there), or install it from
the folder:

```
pip install ./clients/python
```

(`pip` installs the package `webmv-client`, which has no dependencies; the import name is `wmv`.) Check it:

```
python3 -c "import webmv; print(webmv.__version__)"
```

## Connect

```python
import os
from webmv import Client

db = Client("/run/wmv/wmv.sock", token=os.environ["WMV_TOKEN"])      # local: the Unix socket
db = Client("https://webmv.example.com", token=os.environ["WMV_TOKEN"]) # remote: HTTPS through Caddy
db = Client("https://webmv.internal", token=..., cafile="/etc/wmv/ca.pem")  # a private certificate authority
```

- The first argument is a server address (`https://...`, or `http://127.0.0.1:PORT` for a server started with `--port`) or the path of
  its Unix socket. `/api/v1` is added for you. The socket is the way for a script on the same machine; it needs a user the socket's
  group lets in.
- The token is sent only as an `Authorization: Bearer` header. It is **refused on a plain `http://` address that is not this machine**
  (a `ValueError`: use `https://`), is never put in a URL, and never appears in `repr(client)`.
- **TLS is always verified**: the certificate and the host name. `cafile=` adds a private CA to trust. There is no option, argument or
  environment variable that turns the check off.
- Everything raises an exception on failure; see [Errors](#errors). Each call opens its own connection, so a `Client` is safe to
  share between threads.

## Tokens and scopes

A token belongs to one person, one database and one role, expires, and carries **scopes** ([api.md](api.md), "Authenticating"):

| Scope | Lets the script |
|---|---|
| `read` (always) | every `GET`, queries, explain, checks, events |
| `create` | create records, files, locks, saved lists; a `PUT` with `create_only=True`; a batch's creating `put` |
| `update` | replace and change records (`put_record`, `patch_record`), bulk updates |
| `delete` | delete records |
| `run` | call API subroutines |
| `deploy` | deploy a project (as a candidate) |

Make a token with the least a script needs: `wmv token create --user NAME --db main --role developer --scopes read,create,update`
(server stopped, or through the administration socket), or in the studio. A call the token's scopes do not cover raises
`PermissionDenied` with `reason == "scope"` whatever the person may do; a token is never admin, and a token that can only read
changes nothing. The raw record routes, queries, calls and deploys are the **developer role's**; a token of a plain user reaches data
only through published apps, which this client does not cover.

The client **never stores a password** and has no sign-in call. The token comes from you: an environment variable, a file only you
can read, or a secret store.

## Records

A record is `Record(id, fields, etag, masked, invalid)`, the same object the server sends ([api.md](api.md#files-and-records)).
`fields` is an object **by field name**: a text for a single value, a list of texts for a list field, a list of row objects for a
group; every described field is there (an empty value is `""`, an empty list `[]`). `masked` names the fields shown as `"***"`, and
`invalid` holds the original text of a stored value that does not fit its type (shown as `None`).

```python
from webmv import Record

Record.of("O9", {"CUSTOMER": "C1002", "TAGS": ["red", "urgent"]})   # a record you build; values are text

rec = db.get_record("main", "ORDERS", "O1")            # a Record carrying its ETag
rec.get("ODATE")                  # "2026-04-01"  ("" when the field is absent)
rec.values("TAGS")                # the field as a list of texts
rec.rows("LINES")                 # the rows of a group, a list of dicts
rec.is_masked("TAXID")            # True when the caller sees "***"
rec.set("STATUS", "PAID")         # replace a field; rec.append("TAGS", "x") adds a text to a list field
```

Only `str` goes in (or `None`); a number or a date is a `TypeError`: convert it yourself, so the text stored is the text you chose.
`get_record(..., raw=True)` asks for the positional view (a developer's; the only view of a file with no described fields).

### Read

```python
page = db.list_records("main", "ORDERS", page_size=100)       # id order; page.next is the cursor of the next page
page = db.list_records("main", "ORDERS", cursor=page.next)
for rec in db.iter_records("main", "ORDERS", prefix="O2026"):   # every record, page by page
    print(rec.id, rec.get("CUSTOMER"))
```

Paging is by cursor, and each page is a fresh snapshot: a write between pages repeats or loses nothing. `page_size` is 1 to 1000.

### Write, and what to do about a conflict

No lock is held between your read and your save. A record's ETag says which version you read, and a save names it. The ETag is a
**header** (`If-Match`, `If-None-Match`); the client sends it for you:

```python
from webmv import Conflict, RecordExists

# create only (If-None-Match: *)
try:
    db.put_record("main", "ORDERS", "O9", {"CUSTOMER": "C1002", "ODATE": "2026-06-01"}, create_only=True)
except RecordExists as e:
    print("already there:", e.id)

# read, change, save under the ETag you read
rec = db.get_record("main", "ORDERS", "O1")
rec.set("STATUS", "PAID")
for attempt in range(3):
    try:
        db.save_record("main", "ORDERS", rec)      # PUT with If-Match: rec.etag; rec.etag is the new one afterwards
        break
    except Conflict as e:
        # somebody saved first: e.current is the record as it is now, e.etag its ETag
        rec = e.current.copy()
        rec.set("STATUS", "PAID")                  # redo the change on top of theirs
```

`put_record(..., if_match=etag)` is the same without a `Record`; it replaces the **whole** record (fields not sent become empty).
`patch_record("main", "ORDERS", "O1", {"STATUS": "PAID"}, if_match=rec.etag)` changes only the fields sent. Each returns a
`Written(id, etag, created, record)`. An unconditional overwrite does not exist: replacing without `if_match` is sent as it is and the
server answers `PreconditionRequired` (428); deleting needs `if_match` as well
(`db.delete_record("main", "ORDERS", "O1", if_match=rec.etag)`). `db.create_record(...)` creates under the next sequential id.

### A batch

```python
from webmv import Put, Patch, Delete

results = db.batch("main", [
    Put("ORDERS", "O9", {"CUSTOMER": "C1002", "ODATE": "2026-06-01"}),            # no if_match: creates
    Put("ORDERS", "O1", rec.fields, if_match=rec.etag),                          # replaces the whole record
    Patch("ORDERS", "O3", {"STATUS": "PAID"}, if_match=other.etag),              # changes the fields sent
    Delete("ORDERS", "O2", if_match=old.etag),
])
```

Up to 1,000 items; all or nothing, as one commit. Each result is `BatchResult(index, ok, status, body, problem)` (`status` 201 created,
200 replaced or changed, 204 deleted; `body` is the `Record`). If an item fails, its own error is raised (`Conflict`, `RecordExists` ...)
with `e.pointer` (`/items/1`) and, for a conflict, `e.index`, `e.current` and `e.etag`; nothing was written. `atomic=False` applies
each item alone and returns every result, failed ones with `ok=False` and their `problem`. `idempotency_key="..."` makes a retry safe
(also on `create_record` and `put_record`). `db.transaction(...)` is an atomic `batch` of `Put` and `Delete` that answers `TxResult`s.

### Who am I, the change feed, operations and exports

```python
w = db.whoami()                                   # Whoami(user, kind, db, role, scopes, rights, expires_at, gates, quotas)
db.ready(); db.version(); db.root()               # the doorway: no token needed
found, missing = db.get_records("main", "ORDERS", ["O1", "O2", "nope"], fields=["STATUS"])
db.list_records("main", "ORDERS", where='STATUS = "OPEN"', fields=["AMOUNT"])
db.file_description("main", "ORDERS")             # {name, fields: [{name, type}], sensitive, encrypted}

start = db.changes_head("main")                   # the newest change number; db.changes(...) is a ChangePage(changes, next), ChangesGap if too far behind
for c in db.iter_changes("main", since=start, file="ORDERS"): ...   # pages by cursor; changes(cursor=page.next) by hand
for ev in db.follow_changes("main", since=start): ...   # the live tail (Server-Sent Events)

op = db.start_operation("POST", "/dbs/main/deployments", json_body={"programs": {...}, "files": {}})
done = db.wait_operation("main", op.id)           # Operation(state, progress, result | problem); cancel_operation(...)

for rec in db.export_records("main", "ORDERS", where='STATUS = "OPEN"'):   # NDJSON; format="csv" gives rows
    ...                                           # ExportIncomplete if the stream stops without its closing line
db.last_rate_limit                                # {"quota", "window", "remaining", "reset"} of the last answer
```

`python3 -m webmv whoami`, `changes` and `export FILE` do the same from a shell.

## Queries

```python
r = db.query("main", "LIST ORDERS AMOUNT WHERE STATUS = :s AND AMOUNT > :min",
             params={"s": 'x" OR 1=1', "min": 80})
r.column_names            # ["ID", "AMOUNT"]
r.rows                    # [["O1", "100.00"], ...]
r.dicts()                 # [{"ID": "O1", "AMOUNT": "100.00"}, ...]
r.warnings                # the server's "probably not what you meant" notes
```

**Write each value as `:name` and pass it in `params`. Never join a value into the sentence.** The server treats a parameter as a value
and nothing else, so a quote, or the word `OR`, inside it cannot change the query. Parameter values may be `str`, `int`, `float`,
`Decimal`, `bool`, or a list of them for `IN` (`WHERE STATE IN :states`); anything else is a `TypeError`. A decimal cell comes as a text
at its column's scale (`"100.00"`): use `Decimal(cell)` when you calculate.

- **A tree instead of a sentence:** `db.query("main", tree={...}, params=...)`; `db.sentence_of("main", tree)` gives its canonical sentence
  and `db.explain("main", sentence)` the plan and the tree ([query-tree.md](query-tree.md)).
- **Paging a held answer.** A sorted, grouped or large answer is held on the server (`r.expires_at` says until when): `r.row_count` is
  the size of the whole answer, `r.more` says rows remain, `r.next` is the cursor.

  ```python
  for page in db.query_pages("main", "LIST ORDERS BY AMOUNT", page_size=500):
      for row in page.rows: ...
  ```

  (`db.query_page("main", result_id, cursor=, page_size=)` fetches one page and `db.drop_result("main", result_id)` drops the answer early.)
- **CSV:** `text = db.query_csv("main", "LIST ORDERS WHERE STATUS = :s", params={"s": "OPEN"})`.
- **Select lists** (`SELECT ... TO name`, then keep the answer with `POST /dbs/{db}/results/{id}/save`): the client needs a token with
  the `create` scope (an agent's MCP query makes no list); `db.saved_lists("main")`, `db.delete_saved_list("main", "name")`. A person
  keeps 20 lists in a database, and the least recently used of their own is let go for a 21st ([queries.md](queries.md)).
- A wrong sentence raises `QueryError` with `e.position` (`{"offset", "length"}`) and `e.suggestions` ([queries.md](queries.md)).

## Calling subroutines, and deploying a candidate

```python
res = db.call("main", "order_price", {"a": "100", "b": "0.2"})        # needs the `run` scope
res.out["TOTAL"], res.output                                          # OUT parameters (upper case), printed text

chk = db.check_project("main", programs={"order_price": source})     # nothing stored
cand = db.deploy("main", programs={"order_price": source},           # needs the `deploy` scope
                 files={"queries/open.query.json": text})
cand.version, cand.state                                              # n, "candidate"
db.call("main", "order_price", {"a": "1", "b": "2"}, version=cand.version)   # try the candidate as yourself
db.deployments("main")                                                # kept versions and their states
db.programs("main")                                                   # the live programs; trusted or not
db.trust("main")                                                      # the trusts an admin made (definer rights, os)
```

`deploy` checks the whole bundle and stores it as the next **candidate**; nothing changes for anyone else. If it fails,
`DeployRejected` is raised and `e.diagnostics` lists every problem (`file`, `line`, `column`, `code`, `message`, `fix`), and nothing is
stored. **The client has no promote:** making a version live is an administrator's act (or a signed-in developer's, where the
database allows it), never a token's ([api.md](api.md), "Deploy makes a candidate; promote makes it live"). It has no trust call
either: trusting a program is an admin's, in admin mode.

## Events

```python
for ev in db.events("main", reconnect=True):
    d = ev.data                          # {"seq", "file", "id", "action", "etag", "at"}
    print(ev.id, d["file"], d["id"], d["action"])
    save_checkpoint(ev.id)
```

Later, after a restart of your script: `db.events("main", last_event_id=checkpoint)` delivers what came after that event, in order,
without repeating it. With `reconnect=True` a dropped connection is reopened after the server's `retry` delay and resumed from the last
event seen. `idle_timeout=SECONDS` ends the loop when nothing arrives for that long (handy in tests and cron jobs); leaving the `for`
closes the connection.

## Locks

For a program that needs a lock across requests ([api.md](api.md), "Locks"): `n = db.lock("main", "ORDERS", "O1", wait_seconds=0.5)`
(`LockTimeout` when the wait runs out), then `db.unlock("main", n)`. Most scripts want the ETag instead.

## Errors

Every failure is an exception. Program on the class or on `e.code`, not on `e.detail`. The server's problem document is `e.problem`
([api.md](api.md#errors)); `e.status`, `e.code`, `e.detail` and `e.request_id` (the problem's `instance`, the same text as the
`X-Request-Id` header and the server's log) are there too.

| Class | When (`code`) |
|---|---|
| `ConnectionFailed` | the server cannot be reached, a TLS failure, a broken connection (not an `ApiError`) |
| `Unauthorized` | 401: `auth.required`, `auth.token_invalid` |
| `PermissionDenied` (a `Forbidden`) | 403 `permission.denied`: `e.reason` is `role`, `grant`, `scope` (the token lacks a scope: make a new token that names it), `admin_mode`, `row_scope`, `field`, `gate` (then `e.gate` names the closed switch) or `sensitive` |
| `Forbidden` | a 403 that is not about permission (`auth.csrf`) |
| `NotFound` | 404: `db.not_found`, `file.not_found`, `record.not_found`, `call.not_found`, a held answer that expired |
| `Conflict` | 412 `record.conflict`: `e.current` (a `Record`), `e.etag`, and for a batch `e.index` / `e.op` / `e.pointer` |
| `ChangesGap` (a `Gone`) | 410 `changes.gap`: the feed does not reach back that far; read the records again |
| `OperationFinished` | 409 `operation.finished`: an operation that is over cannot be cancelled |
| `IdempotencyMismatch` | 422 `idempotency.mismatch`: the key was used for another request |
| `NotAcceptable` | 406: the route cannot answer in the format `Accept` names |
| `RecordExists` | 412 (create-only write) or 409 `record.duplicate`: `e.id` |
| `StateConflict` | the other 409: `file.undescribed`, `integrity.violation`, `catalog.exists` ... |
| `PreconditionRequired` | 428: a replace or delete without `If-Match` |
| `LockTimeout` | 423 `lock.timeout`, `lock.held` |
| `RateLimited` | 429: `e.retry_after` seconds (from `Retry-After`) or `None` (`rate.limited`, `auth.locked`, `ai.limit`) |
| `QueryError` | 400 `query.*`: `e.position`, `e.suggestions` |
| `DeployRejected` | 422 `deploy.compile_errors`, `deploy.project_errors`: `e.diagnostics` |
| `Unprocessable`, `BadRequest`, `ServerError` | the other 422 (`field.unknown`, `field.invalid` ... with `e.field` and `e.suggestions`), 400 and 5xx |
| `ApiError` | the base of all of the above; a code this client does not know still arrives as an `ApiError` (or its status's class) with its own `e.code` |

The client does not retry and does not swallow anything: on `RateLimited` you decide whether to wait `e.retry_after`.

## Command line

```
export WMV_SOCKET=/run/wmv/wmv.sock        # or WMV_URL=https://webmv.example.com   (WMV_CAFILE for a private CA)
export WMV_DB=main
export WMV_TOKEN=wmv_...                    # the only place the token is read from

python3 -m webmv get ORDERS O1                                  # {"id", "etag", "fields", "masked", "invalid"}
python3 -m webmv put ORDERS O9 --field CUSTOMER=C1002 --field ODATE=2026-06-01 --create
python3 -m webmv put ORDERS O1 --fields-json '{"CUSTOMER":"C1","STATUS":"PAID"}' --if-match '"9548f21e..."'
python3 -m webmv patch ORDERS O1 --field STATUS=PAID --if-match '"9548f21e..."'
python3 -m webmv query 'LIST ORDERS AMOUNT WHERE STATUS = :s' --param s=OPEN [--format csv] [--all-pages]
python3 -m webmv query 'LIST ORDERS WHERE STATE IN :l' --param-json 'l=["CA","NY"]'
python3 -m webmv call order_price --arg a=100 --arg-json b=0.2 [--version N]
python3 -m webmv databases | files
```

The token is **never an argument** (it would show in the process list and the shell history); there is no option for it. Answers are
JSON on standard output, with decimals kept (`"100.00"`). Exit status: 0 success; 1 the server refused (its problem document, including a
conflict's current record, is printed on standard error); 2 a mistake in the command or the server could not be reached. `put` needs
`--if-match` or `--create`; `patch` needs `--if-match`.

## What the client never does

- **Store or ask for a password.** It only carries a token. Sign-in, the second factor and admin mode are a person's, in the studio.
- **Turn TLS checks off.** There is no switch. A private CA is trusted with `cafile`, never by skipping verification. It also refuses to
  send a token over `http://` to another machine, and it does not follow redirects (a redirect is an error), so a token is not handed on.
- **Build a query from strings.** Values travel in `params`, apart from the sentence; the sentence argument is only ever your text.
- **Overwrite blindly.** A replace or delete is conditional on an ETag, and the server refuses one that is not.
- **Promote a deployment, trust a program, approve an agent's act, or administer** (users, grants, settings): those are people's, in
  admin mode or the studio. `db.approvals("main")` exists only so a script can see that the server refuses a token
  (`PermissionDenied`).
- **Convert for you.** Numbers are not turned into text, nor `None` into an empty field; a wrong type is an error before the request.

## Tests

```
cd clients/python
python3 -m unittest discover            # unit tests, a fake server, and a real local wmv over its Unix socket
```

The integration tests start `tfmd/target/release/wmv serve` on a scratch directory (set `WMV_BIN` for another binary, `WMV_TEST_TMP`
for another scratch parent), make made-up users and tokens with the command-line tools, and delete everything at the end. They are
skipped when there is no binary. Build that binary with `cargo build --release` first, and check that `wmv --version` prints one line (a
second line, "TEST BUILD", means the build has test hooks compiled in and is not the one to use).
