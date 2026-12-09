Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 16. Security in practice

**Goal.** By the end of this chapter you can say who may do what in a WebMV system and make it so: you give people the right role and
the right grants, you know why a program's token is closed until you open it, you protect a field with encryption, you enter **admin
mode** for administration and leave it, and you read the audit trail and check that nobody has altered it.

**What you need.** A built `wmv`, `curl`, `jq` (on Ubuntu `sudo apt install jq`), and chapter 20's basics (a token, a status).
Chapters 14 and 15 mention several of the switches this chapter explains. The reference is [security.md](../security.md).

**How the examples run.** As in chapters 14 and 20, every command block is run by a test, in order, in one scratch folder that holds a
copy of `examples_bp`; the folder of this chapter is `ch16`. A block that needs the server starts it with `start` and stops it with
`stop`; the functions are in `examples_bp/ch16_lib.sh`, which also loads those of `ch14_lib.sh`. `d` and `r` send a request with the
token of dan or of rita (kept in files). A signed-in session is lost when the server stops, so a block signs in again.

The stance of WebMV is one sentence, and the whole chapter is its detail: **WebMV is delivered closed, and the administrator opens what
the business needs.** The data is encrypted, tokens are off, AI is off, applications are off, and a person can do only what was
granted to them. Nothing in this chapter tells you how to make WebMV more secure than it is delivered. It tells you how to open it
carefully.

## 16.1 Three roles

A person has a **name**, a **password**, and, where needed, a second factor. What a person may do depends on their **role**:

| Role | Where it holds | May |
|---|---|---|
| **admin** | the whole system, and only in a timed **admin mode** | manage people and their roles, grants, databases, settings, keys, the audit trail |
| **developer** | one database | design and write: files, catalog, programs, saved queries, test data, the raw records, deploy |
| **user** | one database | use what was written for them, through applications. No raw records, no catalog, no deployment |

Two things are different from other systems. **Admin belongs to the person, not to a database**, and there is no shared administrator
account: everybody signs in as themself. And an admin works with their developer and user rights until they deliberately enter admin
mode (section 16.7). That is what keeps the person who edits a customer from also being the person who edits the people.

Make a scratch system in a folder `ch16`, with three people: `alice` (an administrator, and a developer of the shop), `dan` (a
developer) and `rita` (a user). Everything is made up, passwords included.

```wmv-run
mkdir ch16 && cd ch16
mkdir -m 700 data
printf '%s\n' 'ShopPass-4711-xx' > pw.txt
wmv db create shop --data-dir data
wmv user add alice --admin --display "Alice Example" --password-file pw.txt --data-dir data
wmv user role alice developer --db shop --data-dir data
wmv user add dan --display "Dan Example" --password-file pw.txt --data-dir data
wmv user role dan developer --db shop --data-dir data
wmv user add rita --display "Rita Example" --password-file pw.txt --data-dir data
wmv user role rita user --db shop --data-dir data
wmv user list --data-dir data
```

```output
made master key file data/system.master (a development convenience: keep it apart from the data)
created database shop
created user alice with the admin role (the admin password and the second factor are set at the first sign-in)
alice is developer of shop
created user dan
dan is developer of shop
created user rita
rita is user of shop
alice	active	admin(no-admin-password)	no-totp	shop=developer	person	-	no-api
dan	active	-	no-totp	shop=developer	person	-	no-api
rita	active	-	no-totp	shop=user	person	-	no-api
```

The columns of the list are the name, the state, the role (`admin(no-admin-password)` means alice holds the role but has not yet chosen her
admin password), whether a second factor is set up, the grants, the kind (`person` or `service`), the owner (of a service user), and
whether the person may hold API tokens. Note the last one: **no one may.**

These commands are **local administration**: they run on the server, as the person who owns the data folder (on an installed system,
`sudo wmv ...`), and need no admin mode. That is how the first administrator is made, and how a lost admin password is recovered.
Everything else about people is done in the studio or the API, in admin mode.

The admin role is not all or nothing. It is made of twelve **admin privileges** (`users_admin`, `grants_admin`, `admin_grants_admin`,
`settings_admin`, `keys_admin`, `audit_read`, `backup_make`, `backup_restore`, `db_create_drop`, `trust_admin`, `breakglass`,
`agents_admin`), and alice, made with `--admin`, holds all twelve: a full administrator. Give rita only the right to read the audit
trail, look at the list, and take it back:

```wmv-run
cd ch16
wmv user admin rita --privileges audit_read --data-dir data
wmv user list --data-dir data
wmv user admin rita --none --data-dir data
```

```output
rita now holds: audit_read (auditor)
alice	active	admin(no-admin-password)	no-totp	shop=developer	person	-	no-api
dan	active	-	no-totp	shop=developer	person	-	no-api
rita	active	admin(no-admin-password)	no-totp	shop=user	person	-	no-api
rita now holds: no admin privilege (none)
```

A set that is exactly `audit_read` is shown as the **auditor**, `backup_make` as the **operator**, all twelve as the **full
administrator**; anything else is **custom**. A partial administrator enters admin mode as alice does, but each admin page and route asks
for its own privilege and refuses with the name of the one that is missing. Whoever holds `admin_grants_admin` gives the privileges
and acts on other administrators' sign-in, and a change that would leave nobody able to do that is refused (409 `admin.last_holder`).

**Try it.** Run `wmv user list --data-dir data` yourself after `wmv user add erin --generate-password --data-dir data`. What does the
state say for erin? (The password is shown once; copy it.)

## 16.2 A token needs two switches

A program uses a token (chapter 20). A token is **closed as delivered**, twice: the person's `api` flag and the database's
`api_enabled` setting must both be on. Dan's flag first; the command that makes a token says which switch is missing. Then open the
database's switch, and rita's flag:

```wmv-run
cd ch16
wmv user api dan on --data-dir data
wmv token create --user dan --db shop --role developer --data-dir data
wmv db api shop on --data-dir data
wmv user api rita on --data-dir data
```

```output
api access of dan is on
wmv token: API tokens are off in this database. An administrator turns on its api_enabled setting first.
API tokens in shop are on
api access of rita is on
```

Only an administrator (in admin mode, or through local administration) sets either switch, and each change is an entry in the audit trail.
Open it only for the people and the databases whose programs need it. A token carries what its person may do in that database, and **never
admin**.

**Try it.** Make a token for rita with `--role developer`. The command refuses; read why. (Section 16.3 shows the same
refusal.)

## 16.3 Grants: narrowing a role

`wmv user role NAME ROLE --db DB` gives a person a role in a database. A **grant** **narrows** it: for chosen files, only some rights
(`read`, `create`, `update`, `delete`, `run`). A grant never widens a role, and it is refused for a person who has no role in that database. **Once a grant names any file, the person reaches only the files it names, each with
exactly the rights listed**; a file it does not name gives no rights at all (the same `403` as a file named with no rights,
`--file ORDERS=`). A grant that names no file leaves the role's rights on every file. Give dan the right to read the orders but not change them, to read, create and change the
customers, and to see the encrypted field TAX_ID of the customers (section 16.6; `--decrypt` names the field). Each token is kept in a file:

```wmv-run
cd ch16
wmv catalog define CUSTOMERS --data-dir data --db shop
wmv catalog field CUSTOMERS NAME --pos 1 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS STATE --pos 2 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS TAX_ID --pos 3 --type text --encrypted --data-dir data --db shop
wmv catalog define ORDERS --data-dir data --db shop
wmv catalog field ORDERS CUSTOMER --pos 1 --type text --data-dir data --db shop
wmv catalog field ORDERS STATUS --pos 2 --type text --data-dir data --db shop
wmv user grant dan --db shop --file ORDERS=read --file CUSTOMERS=read,create,update --decrypt CUSTOMERS=TAX_ID --data-dir data
wmv token create --user dan --db shop --role developer --scopes read,create,update --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token-dan
wmv token create --user rita --db shop --role user --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token-rita
```

```output
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"CUSTOMERS","field":"STATE","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"CUSTOMERS","field":"TAX_ID","id":3,"pos":3,"catalog_version":4,"affected_programs":[]}
{"file":"ORDERS","keyspace":41,"catalog_version":5,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":6,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":2,"pos":2,"catalog_version":7,"affected_programs":[]}
wmv user: this takes rights away: file every other (read, create, update, delete, run); file CUSTOMERS (delete, run); file ORDERS (create, update, delete, run).
dan is developer of shop
```

Start the server and try (the tokens go in the header as in chapter 20; the answers are shown by `brief` and `jq`, which leave out the
request id and the ETag, because they are different every time):

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
d -i -X PUT -H 'If-None-Match: *' -d '{"fields":{"CUSTOMER":"C1001","STATUS":"OPEN"}}' http://localhost/api/v1/dbs/shop/files/ORDERS/records/O1 | brief
d -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"12-3456789"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c '{id,fields}'
stop
```

```output
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"You may not create the file ORDERS. An administrator may give you that right.","instance":"req_...","reason":"grant"}
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"12-3456789"}}
```

A grant **replaces** what the person held: dan held every right on every file, and this grant takes most of them away. That is why the command
printed the line that begins `wmv user: this takes rights away` before it said dan is a developer: it names what was taken away (on the error
output: `file every other (read, create, update, delete, run)` and so on). With a web call, `?preview=true` shows the
same list before you change anything, and the answer says `WebMV-Rights-Lost: true` when rights went. The newer flags (`--default-files`,
`--default-programs`, `--role`) and a body that names `default_files`, `default_programs` or `roles` are stricter: a change that takes rights away
is refused until you say `--allow-lost` (`allow_lost: true`).

**Presets and roles.** You rarely need to list files. Three presets are delivered: `read_only` (read every file, run no program), `read_write`
(every right on every file and program) and `developer`. A grant can also hold a **named role**, a set of rights an administrator defines once
(`wmv role add clerk --level user --file ORDERS=read,update`) and gives to many (`wmv user grant NAME --db DB --role clerk`). Rights only add
up: a person holds what their own grant gives plus what each role gives, and reading encrypted fields and the operating system never come
from a role. `wmv user list --format json` shows the preset a grant is (`read_write`, `read_only`, `developer` or `custom`), and My access in the studio says where each right
comes from. A job needs the run right on its program, as a person calling the program does (chapter 17).

Dan may change customers and not orders. Rita is a **user**. A user gets to the data **only through applications** (chapters 8 and 15). The
raw record routes are refused:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
r -i http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | brief
r http://localhost/api/v1/dbs
stop
```

```output
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"Users do not read raw records in shop. Use the published applications, or an admin may turn on users_read_raw for this database.","instance":"req_...","reason":"gate","gate":"users_read_raw"}
{"items":[{"name":"shop","role":"user","users_read_raw":false}],"next":null}
```

There is a switch for this, `users_read_raw`, **off as delivered**. An administrator in admin mode can turn it on for a database: then every user
of it may **read** (never write) raw records within their grants. Turn it on only when every user of that database may see the records
their grants allow, because it **bypasses every application's narrowing**: an application shows a user only the fields on its forms and
the rows its form allows, but a user who may read raw records reads every field of every record their grants allow. The studio's
`[?]` beside the setting says so before you change it.

Back to the table in section 16.1: a token's role may not be higher than its person's. A command to give rita a developer token is
refused:

```wmv-run
cd ch16
wmv token create --user rita --db shop --role developer --data-dir data
```

```output exit=1
wmv token: A token's role may not be higher than the holder's own in shop (user), and a token is never admin. Ask for a lower role.
```

**Try it.** Grant a developer only `--file CUSTOMERS=read`, make a token, and read a record of `ORDERS`. (Run on a scratch copy: `403
permission.denied` with `reason` `grant`.) Then make a token for dan with only `--scopes read`, and try the failed write of orders again. Which `reason` does the
`permission.denied` carry now: `grant` or `scope`? (Chapter 20.4: scopes are checked first.)

## 16.4 Switching a token off, and what a token cannot do

Turning a switch off stops the tokens **at once**, and **deletes nothing**. They work again when you turn it back on. The code says
which switch: the answer is `403 permission.denied` with `reason` `gate`, and its `gate` member names the switch: `api` is the person's flag, `api_enabled` the database's setting. This is what to do at once when you
doubt a program: switch the database off, find out, switch it on. The commands for the switches go to the running server through its
administration socket. The last request shows that a token still works afterwards:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
wmv user api dan off --data-dir data
d -i http://localhost/api/v1/dbs | brief
wmv user api dan on --data-dir data
wmv db api shop off --data-dir data
d -i http://localhost/api/v1/dbs | brief
wmv db api shop on --data-dir data
d http://localhost/api/v1/dbs
stop
```

```output
api access of dan is off (its existing tokens stop working; they are kept)
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This user's api flag is off. An administrator turns it on first; the database's api_enabled switch is also needed.","instance":"req_...","reason":"gate","gate":"api"}
api access of dan is on
API tokens in shop are off (existing tokens stop working; they are kept)
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"API tokens are off in this database. An administrator turns on its api_enabled setting first.","instance":"req_...","reason":"gate","gate":"api_enabled"}
API tokens in shop are on
{"items":[{"name":"shop","role":"developer","users_read_raw":false}],"next":null}
```

Two more rules, each a stone in the wall:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
d -i -X POST -d '{"db":"shop","role":"developer","name":"more","days":30}' http://localhost/api/v1/system/tokens | brief
d -i http://localhost/api/v1/system/audit | brief
stop
```

```output
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"A token cannot create tokens. Sign in as the person to make one.","instance":"req_...","reason":"role"}
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"An API token never carries admin rights. Administer from a signed-in session in admin mode.","instance":"req_...","reason":"role"}
```

**A token cannot make another token** (a stolen token cannot breed), and **a token never administers**, even when its person is an
administrator. A token also expires: 90 days if you give no `--days`, at most 365.

**Try it.** Revoke dan's token with `wmv token revoke ID` (the id is in `wmv token list --data-dir data`) and use it again. Which
status do you get, and how does it differ from this section's?

## 16.5 Service users: a program that outlives a person

A token in a person's name stops when the person leaves. A **service user** is an identity for a program: a shop that posts orders, a
nightly export. It has **no password and never signs in**; it holds tokens only, with their own grants, which can last up to 730 days.
An ordinary person, its **owner**, answers for it. If the owner is locked or removed, the service user is disabled with them, unless
an administrator handed it to someone else first.

```wmv-run
cd ch16
wmv user add webshop --service --owner alice --data-dir data
wmv user role webshop developer --db shop --data-dir data
wmv user grant webshop --db shop --file ORDERS=read,create,update --data-dir data
wmv user api webshop on --data-dir data
wmv user list --data-dir data
wmv token create --user webshop --db shop --role developer --scopes read,create,update --days 730 --data-dir data 2>/dev/null | grep '^wmv_' > token-webshop
```

```output
created service user webshop owned by alice; it has no password and never signs in
next: give it a grant (`wmv user grant`), turn on its api flag (`wmv user api webshop on`), then make its token (`wmv token create --user webshop ...`)
webshop is developer of shop
wmv user: this takes rights away: file every other (read, create, update, delete, run); file ORDERS (delete, run).
webshop is developer of shop
api access of webshop is on
alice	active	admin(no-admin-password)	no-totp	shop=developer	person	-	no-api
dan	active	-	no-totp	shop=developer (only CUSTOMERS (read, create, update), ORDERS (read))	person	-	api
rita	active	-	no-totp	shop=user	person	-	api
webshop	active	-	no-totp	shop=developer (only ORDERS (read, create, update))	service	alice	api
```

Post an order with its token. Then try to sign it in, with any password:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-webshop)" -X PUT -H 'Content-Type: application/json' -H 'If-None-Match: *' -d '{"fields":{"CUSTOMER":"C1001","STATUS":"OPEN"}}' http://localhost/api/v1/dbs/shop/files/ORDERS/records/O2 | jq -c '{id,fields}'
curl -s -i --unix-socket wmv.sock -X POST -H 'Content-Type: application/json' -d '{"name":"webshop","password":"ShopPass-4711-xx"}' http://localhost/api/v1/system/session | brief
stop
```

```output
{"id":"O2","fields":{"CUSTOMER":"C1001","STATUS":"OPEN"}}
HTTP/1.1 401 Unauthorized
Content-Type: application/problem+json
{"type":"urn:webmv:problem:auth.invalid_credentials","title":"Unauthorized","status":401,"code":"auth.invalid_credentials","detail":"The name or the password is wrong. Check both and try again.","instance":"req_..."}
```

Every use of its token is on the audit trail as `token ID (webshop)`, so the integration is accountable by itself.

**Try it.** Lock alice (`wmv user lock alice`) and list the people. What state does `webshop` show? Unlock alice again.

## 16.6 Encrypting a field

The whole database file is encrypted (AES-256), always; you cannot turn that off. A field can be encrypted **again**, with a key of its
own, so that even someone who may read the record **cannot read that field** unless they were given the right to **decrypt** it. In
section 16.3 we made `TAX_ID` an encrypted field (`--encrypted`) and gave dan the right to decrypt it. Dan wrote a tax id; he reads
it back in clear. A second developer, `sam`, has no right to decrypt. He sees a mask, and the answer says which field is masked. He
cannot **ask** "which customer has this tax id" either, because the answer would reveal the value:

```wmv-run
cd ch16
wmv user add sam --display "Sam Example" --password-file pw.txt --data-dir data
wmv user role sam developer --db shop --data-dir data
wmv user api sam on --data-dir data
wmv token create --user sam --db shop --role developer --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token-sam
. ../examples_bp/ch16_lib.sh
start
d http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c 'del(.etag)'
curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-sam)" http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c 'del(.etag)'
curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-sam)" -X POST -H 'Content-Type: application/json' -d '{"sentence":"LIST CUSTOMERS NAME TAX_ID"}' http://localhost/api/v1/dbs/shop/query | jq -c '.rows'
curl -s -i --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-sam)" -X POST -H 'Content-Type: application/json' -d '{"sentence":"LIST CUSTOMERS NAME WHERE TAX_ID = \"12-3456789\""}' http://localhost/api/v1/dbs/shop/query | brief
stop
```

```output
created user sam
sam is developer of shop
api access of sam is on
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"12-3456789"},"masked":[],"invalid":{}}
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"***"},"masked":["TAX_ID"],"invalid":{}}
[["C1001","Zürich Bikes","***"]]
HTTP/1.1 400 Bad Request
Content-Type: application/problem+json
{"type":"urn:webmv:problem:query.encrypted","title":"Bad Request","status":400,"code":"query.encrypted","detail":"TAX_ID is encrypted and you may not decrypt it: it cannot select records.","instance":"req_...","position":{"offset":26,"length":6},"suggestions":[]}
```

An encrypted field cannot be sorted or searched by range; equality needs the right to decrypt, and an index on the field keeps it fast
without ever holding the value in clear. Writing an encrypted field needs the right too (`403 permission.denied` with `reason` `field`).

Two cautions. **An administrator is not granted the right to decrypt just because they are an administrator**; they get a mask like
everyone else. A real need, such as a doctor who must see a record for an emergency, has a deliberate way: **break glass**, an
administrator in admin mode takes `decrypt` on **one field** for a **stated reason** and a few minutes. It is always audited, and shown
to every administrator. And **an AI agent always sees `***`**, even for a person who may decrypt (chapter 14).

**Try it.** Make a field encrypted in your own scratch database with `wmv catalog field ... --encrypted`. Look at the data file
(`strings data/shop.wmv | grep -c Zürich`). Can you find any customer name in it? Why not?

## 16.7 The second factor and admin mode

An administrator can change what everyone else is allowed to do, so signing in as one is harder. After the password comes a **second
factor**: a six-digit code from an **authenticator app** on the administrator's phone. The code changes every 30 seconds. It is made from a
secret that was shown **once**, when the person set the app up, and that only the app and the server hold. Someone who learns the
password still has no code. A code works once.

At the first sign-in, the studio walks the person through three steps, each needed before anything else works: **change the one-time
password** (alice's password was set by an administrator from a file, so here it needs no change), **set up the authenticator**, and
**choose an admin password**, a second password that must differ from the first. The block below does them, with `curl`. The `person`
function sends a request with the session's CSRF token (chapter 14). A test has no phone, so `code` runs `ch14_totp.py`, which gives
the six digits the app would give; **you** read them from your app instead. The secret goes into a file here only because the test
needs it again.

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
curl -s --unix-socket wmv.sock -c a.jar -X POST -H 'Content-Type: application/json' -d '{"name":"alice","password":"ShopPass-4711-xx"}' http://localhost/api/v1/system/session | jq -c '{state,user,role,elevated}'
person a.jar -X POST -d '{}' http://localhost/api/v1/system/session/totp | jq -r .secret > secret
person a.jar -X POST -d "{\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/totp | jq -c '{state}'
person a.jar -X POST -d '{"password":"ShopPass-4711-xx","admin_password":"AdminPass-9922-yy"}' http://localhost/api/v1/system/session/admin-password | jq -c '{state,user,role,elevated}'
stop
```

```output
{"state":"mfa_enrol","user":"alice","role":"admin","elevated":false}
{"state":"admin_password"}
{"state":"active","user":"alice","role":"admin","elevated":false}
```

Alice is signed in. She is an administrator, and **still works with her developer rights**. An administration route refuses her. Notice
the two ways to be refused: both are `permission.denied`, and the member `reason` tells them apart: `role` says *you are not an administrator*;
`admin_mode` says *you are, but you have not entered admin mode*. To enter it she sends the **admin password** and a **new code** (the code of the first step is spent: the block
waits for the next 30 seconds, as you would wait for the app to show the next). A server that stops loses its sessions, so this block
signs in again, with the password and a code, before it does the same. Then it reads a setting, and a person who is not an administrator
tries the same:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
sleep 31
signin alice a.jar
person a.jar -X POST -d "{\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/totp | jq -c '{state,user,role,elevated}'
person a.jar -i http://localhost/api/v1/system/audit | brief
sleep 31
person a.jar -X POST -d "{\"admin_password\":\"AdminPass-9922-yy\",\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/elevate | jq -c '{state,elevated,in_admin_mode:(.expires_at != null)}'
adm GET /system/settings | jq -c '{elevate_window_seconds,deployments_keep}'
signin dan dan.jar
person dan.jar -i http://localhost/api/v1/dbs/shop/audit | brief
stop
```

```output
{"state":"active","user":"alice","role":"admin","elevated":false}
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This is administration. Enter admin mode first with POST /api/v1/system/session/elevate, the admin password and a second-factor code.","instance":"req_...","reason":"admin_mode"}
{"state":"active","elevated":true,"in_admin_mode":true}
{"elevate_window_seconds":900,"deployments_keep":10}
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This needs the admin role.","instance":"req_...","reason":"role"}
```

**Admin mode lasts 15 minutes** (a setting), belongs to this one session, and ends when time runs out, when she presses **Leave admin
mode**, when she signs out, or at once if she loses the admin role or changes her admin password. Five wrong tries in a row lock admin mode
for 15 minutes. And **every request made in admin mode is an audit entry that says "elevated"** and names the person.

The studio shows it as a bar with the time left, and its administration pages (People, Activity, System) are greyed, with the reason, until
it is entered. From here on, the function `admin_enter` does the sign-in, the code, the wait and the admin mode in one line.

**Try it.** In the studio, sign in as an administrator, press **Enter admin mode**, and watch the clock. Press **Leave admin mode**.
Open the People page. What does it say?

## 16.8 The audit trail

Every database has its own **audit trail**, a separate encrypted file. Each entry says **when**, **who** (a person, or `token ID (name)`),
**from where**, **which file and record**, which **fields** (by name, never by value), **what** (read, write, delete, sign-in,
permission change) and whether it **worked**. There is a trail for the system too: sign-ins, failures, lock-outs, grants, tokens and admin mode.

**Credentials are never in the trail.** It says that a password was set, or a token made; never which. And a write to an encrypted field
is shown masked.

A **write** is always an entry. A **read** is an entry only when the file is marked **sensitive**. That is a deliberate choice for the
files where it matters (health, pay, ID numbers), because auditing every read of every file costs. The block marks `CUSTOMERS`
sensitive (an administrator's act, in admin mode: the same kind of change that made a field encrypted). Then dan reads the record in a
session, and sam through a token; and alice reads the trail for that record. The token's id differs on every machine, so `jq` replaces it
with `ID`:

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
admin_enter
adm PATCH /dbs/shop/files/CUSTOMERS '{"sensitive":true}' | jq -c '{name,sensitive,encrypted}'
signin dan dan.jar
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c 'del(.etag)'
curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-sam)" http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -c 'del(.etag)'
adm GET "/dbs/shop/audit?file=CUSTOMERS&id=C1001" | jq -c '.items[] | {actor:(.actor|sub(" [0-9a-f]{12} ";" ID ")),action,id,fields,outcome}'
stop
```

```output
{"name":"CUSTOMERS","sensitive":true,"encrypted":["TAX_ID"]}
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"12-3456789"},"masked":[],"invalid":{}}
{"id":"C1001","fields":{"NAME":"Zürich Bikes","STATE":"CA","TAX_ID":"***"},"masked":["TAX_ID"],"invalid":{}}
{"actor":"token ID (dan)","action":"write","id":"C1001","fields":["NAME","STATE","TAX_ID"],"outcome":"success"}
{"actor":"dan","action":"read","id":"C1001","fields":["TAX_ID"],"outcome":"success"}
{"actor":"token ID (sam)","action":"read","id":"C1001","fields":[],"outcome":"success"}
```

Read it:

- the first entry is dan's **write**, made before the file was sensitive, through a token: the fields `NAME`, `STATE` and `TAX_ID` (**names, not values**);
- dan's **read** shows `fields:["TAX_ID"]`: he saw `TAX_ID`, the encrypted field, because he may decrypt it;
- sam's **read** shows `fields:[]`: he read the record, and **no field was decrypted**.

The trail answers "who looked at this person's tax id?" It does not say what the value was. You can filter by a person (`?user=dan`)
however they acted: as themself, with a token, or in admin mode. The studio shows it in the **Activity** page, in the viewer's own time
zone and with a write as *before -> after* in plain words.

**Has anybody changed the trail?** Each entry holds the hash of the one before it, so changing, deleting or inserting an entry breaks the
chain from there on. The file is also encrypted with authentication. And the **commit archive**, a second record of every change, must
agree with the trail. `wmv audit verify` checks all of it. The block asks the running server first (admin mode, through the API; a
token is refused), then leaves admin mode (the next administration call is refused again), stops the server, and verifies from the
command line, for the shop and for `system`, which holds people and sign-ins. Each answer ends with the **head**, a 64-digit
fingerprint of the last entry. It is different on every machine, because the trail holds times and ids, so these commands leave it out
(`jq 'del(.head)'`, and `sed` to cut the end of the line); on your machine, keep it (see below):

```wmv-run
cd ch16
. ../examples_bp/ch16_lib.sh
start
admin_enter
adm GET /dbs/shop/audit/verify | jq -c 'del(.head,.verified_at)'
adm DELETE /system/session/elevate | jq -c '{elevated}'
adm GET /system/settings | jq -c '{code,status}'
stop
wmv audit verify --db shop --data-dir data | sed -E 's/; head [0-9a-f]+//'
wmv audit verify --db system --data-dir data > /dev/null && echo "system: verifies, exit status 0"
```

```output
{"ok":true,"entries":33,"archive_frames":13}
{"elevated":false}
{"code":"permission.denied","status":403}
shop: audit chain of 33 entries verifies
shop: 13 transaction archive frame(s) authenticate, and the anchors between the journals match
system: verifies, exit status 0
```

(The system's own answer has the same two lines, with counts that depend on how many people signed in; it is thrown away here.)

The exit status is 0 when the trail is intact, 1 when it is not (and the message names the first broken entry), 2 when the command
could not run.

The server writes the **head** to its log at every start and stop. **Keep the head somewhere an administrator of this machine cannot
rewrite** (a log service on another machine, for example): then cutting entries off the end of the trail is visible against a head
you published. A WebMV installed as a service writes the log to the system journal. Back up the whole data folder and, **separately**, the
master key; a backup without the key is unreadable, by design.

**Try it.** Stop the server, copy the `data` folder, change one byte of the copy's `shop.audit` with a hex editor, and run
`wmv audit verify --db shop --data-dir COPY`. What does it say, and which exit status?

## 16.9 The administrator of one database, and a code for a wide give

Not every administrator needs the whole server. A **database admin** manages one database - its people, roles, settings, audit and
operations - and nothing else: not the system's trust, the backups, the keys or any other database. At the machine you give it with
`wmv user db-admin NAME --db DB --give` and take it back with `--take`; both are local administration, and each is an audit entry.
Rita, a plain user of the shop, becomes the administrator of the shop, is told she is one already when asked again, and is relieved of it:

```wmv-run
cd ch16
wmv user db-admin rita --db shop --give --data-dir data
wmv user db-admin rita --db shop --give --data-dir data
wmv user db-admin rita --db shop --take --data-dir data
```

```output
rita administers shop now
rita administered shop already
rita does not administer shop any more
```

Through the API the same give is `PUT /system/users/rita/db-admin/shop` with `If-Match`, the person's name in `confirm_name` and a fresh
authenticator code in `step_up`. That code is the rule for every **wide give** - reading an encrypted field in clear, the operating-system
grant, the deployer's right to put a program live (`promote`), an admin privilege, the admin role, the administration of a database:
`step_up: {"code": "123456"}`. Each code serves one act, so a second wide give in the same half minute waits for the next code. A code proves
that someone with the phone is present, not that two people agree. For that there is a system setting, `rights.second_person`, delivered as `self`;
set to `required`, nobody widens their own rights, and a person an administrator made cannot widen that administrator's rights for a day. The
studio may tighten it; only the machine loosens it again:

```wmv-run
cd ch16
wmv settings set rights.second_person required --data-dir data
wmv settings show rights.second_person --data-dir data
wmv settings set rights.second_person self --data-dir data
```

```output
rights.second_person: self (delivered) -> required (tighter)
required (delivered self)
rights.second_person: required -> self (delivered) (looser)
```

## 16.10 Delivered closed: the list

Every opening in WebMV is a switch, **off as delivered**, set by an administrator and written to the audit trail. The list is short
enough to learn:

| What | The switch | Turn on with |
|---|---|---|
| a program may use the API with a token | person `api` **and** database `api_enabled` | `wmv user api NAME on`, `wmv db api DB on` |
| the built-in AI helper | a provider, the database's helper switch **and** person `ai` | the studio's AI helper administration; `wmv user ai NAME on` |
| outside AI agents (MCP) | person `ai` **and** database `ai_enabled` | `wmv user ai NAME on`, `wmv db ai DB on` |
| a sensitive database using an AI provider outside the machine | `allow_outside`, per provider | the studio, admin mode |
| users read raw records (never write) | database `users_read_raw` | `PATCH /dbs/DB/settings`, admin mode |
| applications for users | database `apps_enabled`, then each app's audience | `PATCH /dbs/DB/settings`; `PUT /dbs/DB/apps/APP/audience` |
| developers may make a version live | database `developers_promote` | `PATCH /dbs/DB/settings`, admin mode |

Read the list the other way, too. Each row is a question the administrator answers: *who needs this, and what could they do with
it?* WebMV ships the thing built and tested, closed, and says plainly what opening it means. That is the stance of the whole system. The
answer is yours.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.**
>
> - **No master account.** In an old system the administrator was a shared login, with one password that many people knew, and
>   nothing said which of them had done what. Here every administrator is a person with a second factor, **and** works with ordinary
>   rights until they enter admin mode. The trail says who, "elevated".
> - **The data on disk is not readable.** An old file could be read with any text tool, a backup tape read by anyone. Here the file is
>   encrypted, and so, if you choose, is each sensitive field. A backup without the key is nothing.
> - **A field can be hidden from a person who may read the record.** A dictionary item could not do that: whoever could `LIST` the file
>   saw every column. A grant of `decrypt` decides.
> - **There are no accounts to log in to.** Where a person once had a login to an account that held the data, here a person has a role
>   in a database, narrowed by grants. A program does not borrow a person's login; it has a token that has a scope, or a service user.
> - **There is an audit trail, and it can be proved.** The old systems kept at best a log that the administrator could edit. Here the
>   chain, the archive and the head say if anybody did.
> - **Every opening is off.** `SH`, `EXECUTE` of text, a telnet session and an open API were once the normal state of a system.
>   Here each is a decision.

## Summary

- Three roles: **admin** (the whole system, only in admin mode), **developer** and **user** (per database). A **grant** narrows, and
  never widens.
- A token needs the person's `api` flag **and** the database's `api_enabled`, both off as delivered; switching either off stops
  tokens at once and deletes none. A token cannot make tokens, and is never admin.
- A **service user** holds tokens for a program, never signs in, and has an owner.
- A field marked **encrypted** is masked for everyone without `decrypt`, in records and queries; an agent always sees `***`.
- An administrator signs in with a password and a code, and **enters admin mode** with a second password and a new code, for 15 minutes.
- The **audit trail** records writes, and reads of sensitive files, by field name, never a credential. `wmv audit verify` proves
  the chain; keep its head elsewhere.

## Exercises

1. Rita can sign in to the studio and sees her application, but a program that uses her token gets `403 permission.denied` with `reason` `gate`. What is
   wrong, who fixes it, and with which command?
2. Dan has a grant `--file ORDERS=read`. His token has the scopes `read,create,update`. He tries to change an order. Which `reason` does the
   `permission.denied` carry, `scope` or `grant`, and why?
3. A clerk may see a customer's name and phone number but not the tax id. Which two things do you set, and who sets them? What does
   the clerk see in place of the tax id?
4. After a long meeting an administrator comes back to the studio and an administration page is greyed. Why, and what do they do?
5. A bank asks: "How do you know nobody changed the audit trail last month?" Describe in three sentences what you do with
   `wmv audit verify` and the head.

Answers: [appendix A](appendix-a-answers.md).

*Next: [chapter 17, jobs and the scheduler](17-jobs-and-the-scheduler.md).*
