Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 20. The web, JSON and the API

**Goal.** By the end of this chapter you can talk to a WebMV server without the studio: you can read and change a record with a program
or a single command, you know what the answer means when it is a number such as `412`, and you can use the Python client.

**What you need.** A built `wmv` on your path, `curl`, `jq` (a small program that picks parts out of JSON; on Ubuntu `sudo apt
install jq`) and, for section 20.10, Python 3.12 or later. If you know nothing about the web, read this chapter slowly: it starts from
nothing. If you know the web well, read section 20.6 (ETags) and the "Coming from MV" box.

The reference page is [api.md](../api.md); it lists every route. This chapter teaches the ideas those routes are made of.

**How the examples run.** Every block marked as a command is run by a test, in order, in one scratch folder that also holds a copy
of the book's `examples_bp` folder. A server cannot stay running between two blocks, so **each block that needs the server starts it
and stops it**, using three small shell functions in `examples_bp/ch20_lib.sh`: `start` (starts the server on a Unix socket and waits
until it answers), `stop`, and `api` (sends one request with the token and says that bodies are JSON). They are listed in section 20.2. A fourth, `brief`, keeps
the lines of an answer that are the same on every run: every answer has a request id and every record an ETag that change each time,
so `brief` writes each of them as `...`.
The data of the server is on disk, so a record made in one block is there in the next.

## 20.1 A request and an answer

Everything on the web is a conversation of two messages. One program, the **client**, sends a **request**. Another, the **server**,
sends back one **answer**. Then the conversation is over. The server does not remember the client between two requests.

A request has four parts:

- a **method**, a word that says what the client wants: `GET` (give me this), `PUT` (store this at this place), `POST` (do this), `DELETE`
  (remove this);
- a **path**, which says what it is about: `/api/v1/dbs/shop/files/CUSTOMERS/records/C1001`;
- some **headers**, short lines of extra information, such as who is asking;
- sometimes a **body**, the data that goes with it.

An answer has three: a **status**, a number that says how it went; headers; and a body. The status is the part to learn first:

| Status | Means |
|---|---|
| `200`, `201` | It worked (`201`: something was created). |
| `400`, `401`, `403`, `404` | The request was wrong: it could not be understood, it did not say who asked, you may not do it, it is not there. |
| `409` | What you asked for clashes with what is there (a record you wanted to create exists). Section 20.5. |
| `412`, `428` | A condition you set (or should have set) did not hold. Section 20.6. |
| `500` | The server failed. This is a fault in WebMV, not in your request. |

WebMV's API is called an **HTTP API**: HTTP is the set of rules for these messages. You can type a request by hand with `curl`, a program
that sends one request and prints the answer. `-i` makes it print the status line and the headers too. The server in this chapter
listens on a **Unix socket**, a file that two programs on one machine use as a private door, instead of a network port. `curl` reaches
it with `--unix-socket`. The `http://localhost` that follows is only a name `curl` needs to write the request; no network is used.

**Try it.** Read on to section 20.2, run its `/health` request, and name the three parts of the answer: the status, a header and the body.

## 20.2 A server to talk to

This chapter needs a running server with a small database. Make a private folder `ch20`, a database called `shop` with a file of
customers, and a person who may use the API. Everything here is made up, including the password.

**Programs reach WebMV through tokens, and tokens are off until an administrator turns them on**, for the person and for the database
(the two `on` commands below). Chapter 16 says why. The catalog commands describe the file of customers; chapter 4 explained this step,
and here it is only the setting for the examples.

A **token** (section 20.4 explains it) is made by `wmv token create`. The command prints the token once, on a line that starts with
`wmv_`; the other line it prints goes to the error output, which we throw away. We keep each token in a file: `token` can read and
create and change records, `token-read` can only read.

```wmv-run
mkdir ch20 && cd ch20
mkdir -m 700 data
printf '%s\n' 'ShopPass-4711-xx' > pw.txt
wmv db create shop --data-dir data
wmv user add alice --display "Alice Example" --password-file pw.txt --data-dir data
wmv user role alice developer --db shop --data-dir data
wmv user api alice on --data-dir data
wmv db api shop on --data-dir data
wmv catalog define CUSTOMERS --description "People and companies we sell to" --data-dir data --db shop
wmv catalog field CUSTOMERS NAME --pos 1 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS STATE --pos 2 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS SINCE --pos 3 --type date --data-dir data --db shop
wmv catalog field CUSTOMERS PHONE --pos 4 --type text --shape multi --data-dir data --db shop
wmv token create --user alice --db shop --role developer --scopes read,create,update --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token
wmv token create --user alice --db shop --role developer --name looker --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token-read
```

```output
made master key file data/system.master (a development convenience: keep it apart from the data)
created database shop
created user alice
alice is developer of shop
api access of alice is on
API tokens in shop are on
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"CUSTOMERS","field":"STATE","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"CUSTOMERS","field":"SINCE","id":3,"pos":3,"catalog_version":4,"affected_programs":[]}
{"file":"CUSTOMERS","field":"PHONE","id":4,"pos":4,"catalog_version":5,"affected_programs":[]}
```

The three functions are these. The server writes its log, one JSON line for each event, to the error output; `start` sends that to
a file. It runs in the background (`&`) so that the shell stays free, and `stop` ends it: the server finishes the requests it has and
exits.

```text
start() {
  wmv serve --data-dir data --socket wmv.sock 2>serve.out &
  SERVER=$!
  until curl -s --unix-socket wmv.sock http://localhost/health >/dev/null; do sleep 0.2; done
}
stop() { kill -TERM $SERVER; wait $SERVER; }
api() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' "$@"; echo; }
```

Now the first request. `/health` needs no token. The `grep` keeps the lines that are the same on every run, and leaves out the
date header.

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
curl -s -i --unix-socket wmv.sock http://localhost/health | grep -E '^(HTTP|Content-Type|\{)'
stop
```

```output
HTTP/1.1 200 OK
Content-Type: application/json
{"status":"ok"}
```

That is a whole conversation: the status line `HTTP/1.1 200 OK`, one header that says the body is JSON, and the body.

**Try it.** Run the `health` request without `-i` and without the `grep`, and then with `-i` and without the `grep`. List the headers
you did not expect.

## 20.3 A record as JSON

The body of an answer is **JSON** (JavaScript Object Notation), a way to write data as text that every programming language can read.
It has only a few pieces:

- **text** in double quotes: `"Zürich Bikes"`;
- **numbers** and the words `true`, `false` and `null`;
- a **list** in square brackets, items separated by commas: `["a","b"]`;
- an **object** in curly braces: names with values, `{"id":"C1001"}`.

A list and an object can hold lists and objects, as deep as you like. That is all of JSON. Notice how well a multivalue record fits it.
A record is an object with an `id` and an object of `fields`. Each field is named, as the catalog (chapter 4) names it. A field that
holds one value is a text, `"CA"`; a field that holds many values is a list of texts, `["555-0101","555-0102"]`. Create the customer
from chapter 1, and read it back. The fourth field, `PHONE`, holds three values, the three telephone numbers; the other fields hold
one. The answer to the create is the record as it is now stored, with the ETag of this version of it, a list of `masked` fields (none
here) and the `invalid` values (none):

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -i -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0103"]}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
api http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c 'del(.etag)'
stop
```

```output
HTTP/1.1 201 Created
ETag: "..."
Content-Type: application/json
{"id":"C1001","etag":"\"...\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0103"]},"masked":[],"invalid":{}}
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0103"]},"masked":[],"invalid":{}}
```

Two things to notice. The data is **UTF-8**: the `ü` is sent as it is. And a **date is written as an ISO date**, `2026-01-15`, though
the database stores it as digits; the API shows and takes the form that every program reads. (`?view=raw` gives the stored digits, by
position, for a developer; chapter 4 told why a file is described.) Every field of the description is in the answer, even an empty
one (`""`, or `[]` for a list), so a program never has to ask whether a name is there.

A collection of records is an object with a list in it; section 20.8 shows one. Add two more customers for it:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Acme Tools","STATE":"NY","SINCE":"2026-02-20"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1002 | jq -c '.fields'
api -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Blue Fox","STATE":"CA","SINCE":"2026-03-02"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1003 | jq -c '.fields'
stop
```

```output
{"NAME":"Acme Tools","STATE":"NY","SINCE":"2026-02-20","PHONE":[]}
{"NAME":"Blue Fox","STATE":"CA","SINCE":"2026-03-02","PHONE":[]}
```

**Try it.** Write the record of a customer with two phone numbers and no state, as JSON, on paper. Which value does the state have in
the answer above, when you leave it out?

## 20.4 A token: who is asking

The server does not remember you between two requests, so every request says who it is from. A program says it with a **token**: a long
random text that stands for one person, in one database, with one role. The client sends it in the `Authorization` header, after the
word `Bearer` ("whoever bears this"). The server keeps only a hash of the token, so it cannot show it to you again: copy it when it is
made. Treat a token like a password.

Without one, you get the first of the error answers of section 20.7. With one (`api` sends it), the server says which databases this
token may use, and in which role:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
curl -s -i --unix-socket wmv.sock http://localhost/api/v1/dbs | brief
api http://localhost/api/v1/dbs
stop
```

```output
HTTP/1.1 401 Unauthorized
Content-Type: application/problem+json
WWW-Authenticate: Bearer
{"type":"urn:webmv:problem:auth.required","title":"Unauthorized","status":401,"code":"auth.required","detail":"Sign in with POST /api/v1/system/session, or send a bearer token.","instance":"req_..."}
{"items":[{"name":"shop","role":"developer","users_read_raw":false}],"next":null}
```

(Every list the API sends has this shape: an object with the list in `items`, and `next`, which is `null` on the last page. Section
20.8.)

A token also carries **scopes**, the kinds of act it may do: `read` always, and `create`, `update`, `delete`, `run` and `deploy` only if
its maker named them. The second token, in the file `token-read`, has only `read`. It cannot create, whatever its person may do. The
refusal is `permission.denied`, the one code of every refusal; its member `reason` says which kind it was:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-read)" -H 'Content-Type: application/json' -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zed"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1009 | jq -c 'del(.instance)'
stop
```

```output
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This token's scopes (read) do not include create, which this route needs. Make a token with that scope.","reason":"scope"}
```

Give a program the least it needs. A report that only reads should hold a `read` token; if it is stolen, it can read and nothing more.
A token is never an administrator, and it expires (here after 30 days). Chapter 16 has the rest.

**Try it.** Run `wmv token list --data-dir data`. Find the two tokens, each with its person, database, role, end date and scopes.
Which thing is not in the list, and why can it not be?

## 20.5 Writing a record: create only

A `PUT` to a record's path stores a record at that id. In section 20.3 the request carried the header `If-None-Match: *`, which says:
**"only if there is nothing here yet."** The record was new, so it was created (`201`). Send the same request again:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -i -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zürich Bikes"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
stop
```

```output
HTTP/1.1 412 Precondition Failed
Content-Type: application/problem+json
{"type":"urn:webmv:problem:record.duplicate","title":"Precondition Failed","status":412,"code":"record.duplicate","detail":"That record exists already. Use another id, or replace it with If-Match.","instance":"req_...","id":"C1001"}
```

`412 Precondition Failed` means: *the condition you put on the request did not hold*, so nothing was done. The record with that id
exists, and you said "only if there is nothing here". This is how a program can say "create this order" twice, because of a retry,
and never create it twice. (The code is `record.duplicate`; the same status `412` answers a condition on a version, as the next
section shows.)

**Try it.** Create a record with an id that is new to the file, and then again. Which status did the second request get?

## 20.6 ETags: why a replace needs one

Two people open the same customer. Both change the phone number. The second to save would silently wipe out the first one's work.
Old multivalue systems solve this with **locks**: the first person holds the record, and the second waits. A web client cannot hold
a lock for the minutes a person takes to type; it may vanish. The web's answer is the **ETag**.

An ETag ("entity tag") is a short text that names one **version** of a record: here, a keyed hash of the record as the caller sees it
(the key is the database's own, so the text tells a stranger nothing). The server sends it with every record, in the `ETag` header and
in the record's `etag` member. Changing the record changes the ETag. To replace a record, the client sends back the ETag
of the version it **read**, in the header `If-Match`. The server replaces the record only if that is still the version on disk.

First, what the server says to a replace that names no version, and to one that names a wrong version:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -i -X PUT -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101"]}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
api -i -X PUT -H 'If-Match: "0000"' -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101"]}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
stop
```

```output
HTTP/1.1 428 Precondition Required
Content-Type: application/problem+json
{"type":"urn:webmv:problem:precondition.required","title":"Precondition Required","status":428,"code":"precondition.required","detail":"This needs a precondition. Send If-Match with the record's ETag (If-None-Match: * to create only).","instance":"req_..."}
HTTP/1.1 412 Precondition Failed
Content-Type: application/problem+json
{"type":"urn:webmv:problem:record.conflict","title":"Precondition Failed","status":412,"code":"record.conflict","detail":"The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record.","instance":"req_...","current":{"id":"C1001","etag":"\"...\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0103"]},"masked":[],"invalid":{}},"etag":"\"...\""}
```

**`428` means "you must state a condition."** There is no way to overwrite a record blindly, not even for an administrator. A wrong
version (`412`) is refused too, and the answer holds the record as it is.

A `PUT` **replaces** the whole record: a field you leave out becomes empty. To change only some fields, send a `PATCH` with those
fields; it needs `If-Match` just the same. Now do it properly: read, keep the ETag, change the third telephone number, and save it
under the ETag. Then a second program, which still holds the old ETag, tries to save:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
E=$(api -i http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | grep -i '^etag:' | cut -d' ' -f2 | tr -d '\r')
api -i -X PATCH -H "If-Match: $E" -d '{"fields":{"PHONE":["555-0101","555-0102","555-0199"]}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
api -i -X PATCH -H "If-Match: $E" -d '{"fields":{"STATE":"OR"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
stop
```

```output
HTTP/1.1 200 OK
ETag: "..."
Content-Type: application/json
{"id":"C1001","etag":"\"...\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0199"]},"masked":[],"invalid":{}}
HTTP/1.1 412 Precondition Failed
Content-Type: application/problem+json
{"type":"urn:webmv:problem:record.conflict","title":"Precondition Failed","status":412,"code":"record.conflict","detail":"The record changed since you read it. Read it again, merge your change and retry; the problem holds the current record.","instance":"req_...","current":{"id":"C1001","etag":"\"...\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15","PHONE":["555-0101","555-0102","555-0199"]},"masked":[],"invalid":{}},"etag":"\"...\""}
```

The record has a new ETag. The second program is refused, and the answer carries the record as it now is, so that the program can read
the other person's change and decide what to do. This is called **optimistic concurrency**: you assume nobody else is changing the
record, and the ETag tells you when you were wrong. A delete needs `If-Match` too. If you must change several records together,
`POST /api/v1/dbs/{db}/batch` takes a list of writes (`put`, `patch`, `delete`), each with its own condition, and applies all of them or none ([api.md](../api.md)).

**Try it.** Read a record, change it with a second `PATCH` (so its ETag moves on), and then try to save the first version again. Read
the `current` in the answer.

## 20.7 When it goes wrong: problem answers

Every error from the API has the same shape, defined by a standard called *problem details*. The `Content-Type` is
`application/problem+json`, and the body has these members:

| Member | Is |
|---|---|
| `status` | the number (the same as on the status line) |
| `code` | a stable name such as `record.conflict`: **program on this** |
| `detail` | a sentence for a person: it may change between versions |
| `title`, `type` | the standard's words; `type` is `urn:webmv:problem:` followed by the code |
| `instance` | the id of this request (`req_` and 16 digits): the same text is in the `X-Request-Id` header and in the server's log line, so you can find what the server did |

Some errors add more: the record that was in the way (`current`), a position in a query (`position`), a better word
(`suggestions`), the field a value did not fit (`field`). A record that is not there:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -i http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C9999 | brief
stop
```

```output
HTTP/1.1 404 Not Found
Content-Type: application/problem+json
{"type":"urn:webmv:problem:record.not_found","title":"Not Found","status":404,"code":"record.not_found","detail":"There is no such record.","instance":"req_..."}
```

A program should read the status first (to know the class of the problem), then `code` (to know which one). Never read the `detail`
to decide what to do: it is written for people. The codes are listed in [api.md](../api.md), and the server describes every route in
the OpenAPI document (section 20.11).

**Try it.** Ask for a file that does not exist, `/api/v1/dbs/shop/files/NOPE/records/X`. Which code do you get, and which status?

## 20.8 Reading many records: paging

A file may hold millions of records. The server will not send them in one answer. A request for the records of a file gives a **page**:
`page_size` says how many (1 to 1000; the default is 100), and the answer's `next` is a **cursor**: a text that stands for the place
where the page ended. You ask for the next page by passing it as `cursor`. The last page has `"next":null`. Every list in the API
works this way, and an answer that has a next page also carries a `Link` header with the address of that page.

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api "http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records?page_size=2" | jq -c '{ids:[.items[].id],next}'
C=$(api "http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records?page_size=2" | jq -r .next)
api "http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records?page_size=2&cursor=$C" | jq -c '{ids:[.items[].id],next}'
api -i "http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records?page_size=2" | grep -i '^link'
stop
```

```output
{"ids":["C1001","C1002"],"next":"azpDMTAwMg"}
{"ids":["C1003"],"next":null}
Link: </api/v1/dbs/shop/files/CUSTOMERS/records?page_size=2&cursor=azpDMTAwMg>; rel="next"
```

Each record comes with its ETag, so a program can change any of them without reading it again. Do not look inside a cursor and do
not make one: it is only given back.

Paging is by **key**, not by number ("the third page"). If someone adds a record between your two requests, you neither see a record
twice nor miss one. That is the difference from asking for "page 3", where a new record on page 1 shifts everything.

**Try it.** Page through the file with `page_size=1`. How many requests does it take for three records?

## 20.9 Asking questions: queries and parameters

To find records by what they hold, send a query sentence (chapter 5) in a `POST`. A request that asks the server to *do* something,
rather than read one place or store one record, is a `POST`. The sentence is written once. **A value goes in `params`, never in the
sentence.**

The real answer also holds the query as a tree, the plan and more; `jq` picks out the parts we need. `"format":"csv"` gives a table that
a spreadsheet opens:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -X POST -d '{"sentence":"LIST CUSTOMERS NAME STATE WHERE STATE = :s","params":{"s":"CA"}}' http://localhost/api/v1/dbs/shop/query | jq -c '{columns:[.columns[].name],rows,row_count}'
api -X POST -d '{"sentence":"LIST CUSTOMERS NAME STATE WHERE STATE = :s","params":{"s":"CA"},"format":"csv"}' http://localhost/api/v1/dbs/shop/query
stop
```

```output
{"columns":["ID","NAME","STATE"],"rows":[["C1001","Zürich Bikes","CA"],["C1003","Blue Fox","CA"]],"row_count":2}
ID,NAME,STATE
C1001,Zürich Bikes,CA
C1003,Blue Fox,CA
```

Why the separate `params`? A program that builds a sentence by joining in what a person typed can be tricked into running something
else. This is called an **injection**, and it is how many systems have been broken into. Here the value is only ever a value. Even a
text that looks like a part of a query is only text, and finds nothing. And a mistake in the sentence is a `400` with the position of
the mistake and a suggestion:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
api -X POST -d '{"sentence":"LIST CUSTOMERS NAME WHERE STATE = :s","params":{"s":"x\" OR STATE = \"CA"}}' http://localhost/api/v1/dbs/shop/query | jq -c '{rows,row_count}'
api -i -X POST -d '{"sentence":"LIST CUSTOMERS NAMEZ"}' http://localhost/api/v1/dbs/shop/query | brief
stop
```

```output
{"rows":[],"row_count":0}
HTTP/1.1 400 Bad Request
Content-Type: application/problem+json
{"type":"urn:webmv:problem:query.unknown_word","title":"Bad Request","status":400,"code":"query.unknown_word","detail":"NAMEZ is not a field or relationship of CUSTOMERS.","instance":"req_...","position":{"offset":15,"length":5},"suggestions":["NAME"]}
```

**Try it.** Ask for the customers of state `NY`, then of a state that nobody has. What is `row_count` for the second, and is it an error?

## 20.10 The Python client

Typing `curl` is good for learning. A program uses a library. WebMV ships a small **Python client**: one folder, nothing to install,
Python's standard library only (Python 3.12 or later). It lives in `clients/python` in the WebMV source folder; it is for programs, not
for people, so it has no sign-in: the token comes from the environment.

The program below reads a customer, changes it and saves it under its ETag. Then it shows what happens to a second program that
saved from an old copy, and ends with a query that takes its value as a parameter. The program is the file
`examples_bp/ch20_client.py`.

```python
# Chapter 20, section 20.10: the Python client reads, changes and queries a record
# Run:  WMV_SOCKET=./wmv.sock WMV_TOKEN=wmv_... PYTHONPATH=/path/to/webmv/clients/python python3 ch20_client.py
import os

from webmv import Client, Conflict

db = Client(os.environ["WMV_SOCKET"], token=os.environ["WMV_TOKEN"])

rec = db.get_record("shop", "CUSTOMERS", "C1002")
print("read:", rec.id, rec.get("NAME"), rec.get("STATE"))

rec.set("STATE", "CA")
db.save_record("shop", "CUSTOMERS", rec)
print("saved: the state is now", rec.get("STATE"))

# a second program still holds the record as it was read first
old = db.get_record("shop", "CUSTOMERS", "C1003")
rec3 = db.get_record("shop", "CUSTOMERS", "C1003")
rec3.set("STATE", "WA")
db.save_record("shop", "CUSTOMERS", rec3)
old.set("STATE", "OR")
try:
    db.save_record("shop", "CUSTOMERS", old)
except Conflict as e:
    print("refused:", e.code, "- the state in the database is", e.current.get("STATE"))

result = db.query("shop", "LIST CUSTOMERS NAME WHERE STATE = :s", params={"s": "CA"})
for row in result.dicts():
    print(row["ID"], row["NAME"])
```

Run it from the folder of the server, with the token in the environment. The client wants a socket **path**, so write `./wmv.sock`.
`WMV_SRC` is the folder of the WebMV source (`ch20_lib.sh` finds it from the place of the `wmv` program, and you may set it
yourself). The client also has a small command line, which the second command uses:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
export PYTHONDONTWRITEBYTECODE=1
WMV_SOCKET=./wmv.sock WMV_TOKEN=$(cat token) PYTHONPATH="$WMV_SRC/clients/python" python3 ../examples_bp/ch20_client.py
WMV_SOCKET=./wmv.sock WMV_TOKEN=$(cat token) WMV_DB=shop PYTHONPATH="$WMV_SRC/clients/python" python3 -m webmv get CUSTOMERS C1002 | jq -c '{id,fields}'
stop
```

```output
read: C1002 Acme Tools NY
saved: the state is now CA
refused: record.conflict - the state in the database is WA
C1001 Zürich Bikes
C1002 Acme Tools
{"id":"C1002","fields":{"NAME":"Acme Tools","STATE":"CA","SINCE":"2026-02-20","PHONE":[]}}
```

Everything in sections 20.5 to 20.9 is in those lines. `save_record` sends the ETag the record carried. A refused save raises an
**exception**, `Conflict`, whose `current` is the other person's record. Every failure of the API is an exception with the
problem's `code`. The client has no way to overwrite blindly and no switch that turns off the checking of a server's certificate. It
refuses to send a token over plain `http://` to another machine. The client's own page, [python.md](../python.md), lists everything it
can do. The token is given in the environment and never as an argument: an argument would show in the list of running programs and in
the shell's history.

**Try it.** Run the program twice. What does the first line say the second time, and why does the "refused" line still appear?

## 20.11 From another machine, and the map of the API

Your own server speaks only on the Unix socket (and, if you start it with `--port`, on `127.0.0.1`). It never speaks to the network
itself. On a real installation (chapter 2) a web server in front of it, **Caddy**, owns the certificates and offers the same paths
over **HTTPS**: the same conversation, in an envelope that nobody on the road can read or change. A remote client uses an `https://`
address and sends the same token. A token is never sent over plain `http://` to another machine, because anyone on the way could read
it.

Every route is described by a document the server publishes about itself, in a standard format called **OpenAPI**. It needs no token.
Programs can generate a client from it; you can use it to find a route:

```wmv-run
cd ch20
. ../examples_bp/ch20_lib.sh
start
curl -s --unix-socket wmv.sock http://localhost/api/v1/openapi.json | jq -r '.openapi, .info.title, .paths["/dbs"].get.operationId'
stop
```

```output
3.1.0
WebMV API
listDatabases
```

The document is generated from the table the server routes by, so it cannot be out of date. Give it to an AI helper (chapter 14) and
the helper knows every route.

**Try it.** Fetch `openapi.json` without `jq` and find, in the text, the path of the route that lists the files of a database.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.** In a classic system a program ran *inside* the database session and
> opened files directly. A program outside it, in another language, used a separate client library. Here the door is HTTP, for
> everything.
>
> - **No session to hold open.** Each request stands alone and says who it is from (a token). So a program can crash and start again
>   with nothing to clean up, and a hundred programs can use one server.
> - **No `READU` lock that waits.** A lock held across a person's thinking time was always a problem (a locked record, a person at
>   lunch). The ETag replaces it: **read, change, save with the version you read**; a refusal tells you someone else was first.
>   Locks still exist for the rare program that needs one ([api.md](../api.md), "Locks"), but most scripts want the ETag.
> - **A record is JSON, not a string with marks.** There is no field mark, value mark or subvalue mark to find and no `@AM` to
>   count. A record is an object of named fields, a field with many values is a list, and a value cannot contain a mark by accident.
>   (It also cannot be mistaken for structure: a text that holds a lot of marks is only text.) A field is found by its name, not
>   by its number; the numbers show only in `?view=raw`.
> - **A value is not a part of the sentence.** An `EXECUTE` of a built sentence was an open door; here values travel in `params`
>   and a quote or an `OR` inside one changes nothing.
> - **A mistake has a code.** Programs read `code`, not text.
> - **A token replaces the account and its password.** It names one person and one database, it expires, and it carries only the
>   scopes it was given. Chapter 16.

## Summary

- A request has a method, a path, headers and perhaps a body; an answer has a status, headers and a body. `2xx` worked, `4xx` you
  asked wrongly, `5xx` the server failed.
- A record is JSON: an `id` and `fields`, an object of named fields; a text for one value, a list of texts for many.
- Every request carries a token (`Authorization: Bearer ...`). A token has a person, a database, a role, scopes, and an end date.
- `If-None-Match: *` means create only (an id that exists is `409`). A replace (`PUT`), a change (`PATCH`) or a delete must send
  `If-Match` with the ETag it read; a refusal (`412`) carries the record as it is now. No `If-Match` at all is `428`.
- Every error is `application/problem+json` with a stable `code` and the request id in `instance`. Program on the `code`.
- Every list is `{"items": [...], "next": ...}`, paged by `cursor` and `page_size`. Values of a query go in `params`.
- The Python client is one folder, and every failure is an exception.

## Exercises

1. A program sends `PUT /api/v1/dbs/shop/files/CUSTOMERS/records/C2001` with `If-None-Match: *` three times in a row, because it
   cannot tell whether the first request arrived. Which statuses does it see, and is the record created once or three times?
2. A person's script prints `{"type":"urn:webmv:problem:permission.denied", ...}` with status `403` and `"reason":"gate"`. Is the
   script's request wrong? Who can change it, and where (chapter 16)?
3. Write, as JSON, the record of a customer `C3001` called `Gear Shop`, state `OR`, with two phone numbers. Use the field names of
   the file in this chapter, and a date of `2026-05-01` in `SINCE`.
4. Write the Python lines that read `C1002`, and add the phone number `555-0140` as a second value of `PHONE`, and save it. Which
   exception can the last line raise, and what should the program do when it does?

Answers: [appendix A](appendix-a-answers.md).

*Next: chapter 21, testing programs ([21-testing-your-programs.md](21-testing-your-programs.md)).*
