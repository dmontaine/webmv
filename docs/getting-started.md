Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Getting started

From nothing to a running server on one machine, using only the parts that work today. Every command below was run; where a secret
is printed it is shown here as `<...>`.

**Not covered here: `wmv install`.** It sets up a system user, a sealed master key, a hardened systemd service and Caddy with
certificates. It is built, and a rehearsal into a scratch directory (`wmv install --local --root DIR`, which changes nothing on the
machine) produced the expected files. It has **not yet been tested on a real machine**; do not rely on it for production yet. The steps
on this page run as an ordinary user and listen only on `127.0.0.1`. (When you do run it - with `sudo`, as yourself - you become the
first admin: the installer reads `$SUDO_USER`, or take `--user NAME`; it refuses `root`. You get a one-time sign-in password; at your
first sign-in you change it, set up an authenticator and choose a separate admin password, as in section 6.)

*Caddy and its repository.* The installer does not use the `caddy` package that Debian and Ubuntu ship: theirs is an older version without
security updates from the Caddy project. Instead it adds Caddy's own apt repository (`https://dl.cloudsmith.io/public/caddy/stable/`)
and installs Caddy from it, so Caddy stays current with its project's security fixes. It needs `curl` (or `wget`), `gpg` and `apt` (a fresh Debian may lack `curl` and `gpg`: `apt install curl gpg`),
and Debian 13 or later, Ubuntu 26.04 or later, or a system based on either. On a machine with a TPM it also installs the system's TPM
libraries. Without `sudo`, become root with `su -` and name the first admin with `--user NAME`. The repository's signing key is downloaded once and checked against a fingerprint built into WebMV,
`65760C51 EDEA2017 CEA2CA15 155B6D79 CA56EA34`; any other key, or a file with more than one key, stops the install before anything is
created. The key goes to `/usr/share/keyrings/caddy-stable-archive-keyring.gpg` and the source to
`/etc/apt/sources.list.d/caddy-stable.sources`. If either file exists already with other contents, the installer stops and names it;
it never overwrites a file it did not write. If the system's own `caddy` is installed, it is upgraded to the repository's. `wmv uninstall`
keeps Caddy and the repository (other sites may use them). `wmv uninstall --purge` removes the source file and the key, but only if
the installer wrote them, and leaves the `caddy` package installed; remove it yourself with `apt remove caddy` if nothing else needs it.

## 0. The program

WebMV is one program, `wmv`, written in Rust. Everything, including the BASIC checker (`wmv basic check`, see
[basic.md](basic.md)), is a subcommand of it. Build with `cargo build --release` in the `tfmd/` folder (the source folder keeps its working name); the program appears in
`tfmd/target/release/`. Put that folder on your `PATH` for the examples. Running `wmv` with no arguments lists the subcommands.

## One owner per database

**A database has exactly one owner at a time.** While `wmv serve` is running, it owns every database in its data folder (and the
system database that holds the users). Any other `wmv` command that would open one of them - `query`, `catalog`, `user`, `token`,
`dump`, `conv --into`, `basic run --db` - is refused at once (`audit`, `check`, `deploy` and most of the others go to the server through its
administration socket instead, as root or the `wmv` user - see the usage `wmv` prints), with a message that names the server:

```
wmv query: main is in use by another wmv process (pid 390861, wmv serve): use the API, or stop that process
```

Nothing is changed by a refused command (the exit status is 1 or 2). The reason: two programs writing to one database would damage
its commit archive, and in earlier test runs they did. So the rule on every page that follows is:

- **Server stopped:** use the `wmv` command-line tools (`catalog`, `user`, `token`, `query`, ...).
- **Server running:** use the HTTP API ([api.md](api.md)) - the same things can be done there - or stop the server first
  (Ctrl-C, or `kill -TERM`; it releases its locks cleanly).

`wmv basic test`, `wmv basic check` and the other commands that touch no database are not affected.

## 1. Make a database

Choose a folder for the data. It should be private to you:

```
mkdir -m 700 /srv/mydata
wmv db create main --data-dir /srv/mydata
```

```
made master key file /srv/mydata/system.master (a development convenience: keep it apart from the data)
created database main
```

What this made: `main.wmv` (the encrypted database), `main.key` (its data key, itself wrapped by the master key), `main.audit` (the
audit journal), `main.wal-archive` (the commit archive used for recovery), and `system.master`. (A database made before the rename is `main.tfmd`; the first command that opens the folder renames it once to `main.wmv`.)

The **master key** opens everything. Here it is a file beside the data, which is a convenience for trying WebMV out: anyone who can
read that folder can read the database. Move `system.master` elsewhere and pass `--key-file` to every command, or set it in the
environment of the service. (`wmv install` is designed to seal it with `systemd-creds` instead; see [security.md](security.md).)

## 2. Make users

```
wmv user add alice --admin --display "Alice Example" --generate-password --data-dir /srv/mydata
wmv user role alice developer --db main --data-dir /srv/mydata
```

```
created user alice with the admin role (the admin password and the second factor are set at the first sign-in)
one-time password: <XXXXX-XXXXX-XXXXX-XXXXX>
it is shown only now; it must be changed at the first sign-in
alice is developer of main
```

The password is shown once. `--password-stdin` and `--password-file FILE` let you supply your own instead. There are **three roles**:

- **admin** - the whole system: users and their roles, grants, databases, settings, the audit trail. It belongs to the person, not to
  a database, and it works only in **admin mode** (section 6): every admin signs in as themself and has, besides the sign-in password,
  a separate admin password. There is no owner and no shared admin account.
- **developer** - per database: designs and writes (files, catalog, programs, saved queries, test data).
- **user** - per database: uses what was written for them. No raw record access unless an admin turns it on for the database.

Other people get a role in a database:

```
wmv user add rita --generate-password --data-dir /srv/mydata
wmv user role rita user --db main --data-dir /srv/mydata
wmv user list --data-dir /srv/mydata
```

```
alice	must-change-password	admin(no-admin-password)	no-totp	main=developer	person	-	no-api
rita	must-change-password	-	no-totp	main=user	person	-	no-api
```

`wmv user role NAME admin|none` gives or takes the admin role, and `wmv user admin-password-reset NAME` forgets a lost admin
password (the person chooses a new one at their next sign-in); both are local administration and need no admin mode. The old roles
`reader`, `owner` and the per-database `admin` are gone and are refused with a message naming the three roles. A grant can narrow a
developer or user to certain files and rights (`--file ORDERS=read,create,update`; the rights are `read`, `create`, `update`, `delete`
and `run`) and give the right to see encrypted fields
(`--decrypt PATIENTS=SSN`); a read-only person is a user whose grants allow reading only. Details: [security.md](security.md).

## 3. Describe a first file (optional, can wait)

You can store records with no description at all (a file with no described fields is read and written in the positional view,
`?view=raw`; its fields are named `F1`, `F2` in a query). A little description gives the fields names, so records are shown and written
by name, and makes queries readable. `wmv catalog define` makes a file; `wmv catalog field` names a position and gives it a type:

```
wmv catalog define CUSTOMERS --description "People and companies we sell to" --data-dir /srv/mydata --db main
wmv catalog field CUSTOMERS NAME  --pos 1 --type text --heading Name --data-dir /srv/mydata --db main
wmv catalog field CUSTOMERS STATE --pos 2 --type text --ci            --data-dir /srv/mydata --db main
wmv catalog field CUSTOMERS SINCE --pos 3 --type date                 --data-dir /srv/mydata --db main
```

Each command answers with one line of JSON: `{"file":"CUSTOMERS","keyspace":40}` for `define`, and for a field
`{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1}`. See
[catalog.md](catalog.md).

> **Rule: do these `wmv catalog`, `wmv user` and `wmv token` steps while the server is stopped** (see "One owner per database"
> above). Run while `wmv serve` is up, they are refused. While the server runs, change the catalog, users and tokens through the
> API ([api.md](api.md)) instead.

If you have an SD file to bring in, [importing-from-sd.md](importing-from-sd.md) shows how, including `wmv conv SOURCE --into DB`
and `wmv catalog define`, which adopts the imported file so you can describe it afterwards.

## 4. Make a token for programs

A token lets a program (or an AI assistant) use the API without a password. It belongs to one person, one database and one role
(`developer` or `user`), and it expires (90 days unless `--days`; at most 365, or 730 for a service user). It also carries **scopes**:
`read` always, and `create`, `update`, `delete`, `run` and `deploy` only when you name them with `--scopes`. A token without a scope
cannot do what the scope covers, whatever its person may do ([api.md](api.md#authenticating)).

**Tokens are closed as delivered.** Before the first token, turn on the person's `api` flag and the database's switch (both are off, and
`wmv token create` says which one is off when it refuses). Turning either off later stops the tokens at once without deleting them;
turning it back on restores them. Only enable it for the people and databases whose programs need it.

```
wmv user api alice on --data-dir /srv/mydata
wmv db api main on --data-dir /srv/mydata
```

For an integration that must outlive any one person (a web shop posting orders, a nightly export), make a **service user** instead of
a token in a person's name: it has no password and never signs in, and an owning person answers for it.

```
wmv user add shop --service --owner alice --data-dir /srv/mydata
wmv user role shop developer --db main --data-dir /srv/mydata
wmv user api shop on --data-dir /srv/mydata
wmv token create --user shop --db main --role developer --scopes read,create,update --days 730 --data-dir /srv/mydata
```

If its owner is locked or removed the service user is disabled with them, unless you hand it over first
(`wmv user owner shop bob`; after that, `wmv user unlock shop`).

Then make the token:

```
wmv token create --user alice --db main --role developer --name docs --days 30 --scopes read,create,update --data-dir /srv/mydata
```

```
wmv_<the token text>
token <12-hex-id> created for alice on main as developer with scopes read,create,update; it is shown only now and expires 2026-12-23T18:08:29.263Z
```

The `wmv_...` line is the token. Copy it now; only a keyed hash is kept. List and revoke with `wmv token list` and `wmv token revoke ID`.
A token cannot have a higher role than its person has in that database, and it is **never admin**: administration needs a signed-in
person in admin mode.

## 5. Run the server

```
wmv serve --data-dir /srv/mydata --no-socket --port 8080
```

```
{"ts":"2026-11-23T18:08:29.300Z","level":"info","msg":"audit head","why":"start","database":"system","entries":22,"hash":"e9ac..."}
{"ts":"2026-11-23T18:08:29.303Z","level":"info","msg":"listening","socket":null,"port":8080}
```

The log is one JSON object per line on standard error. The server listens on `127.0.0.1` only. (Without `--no-socket` it also
makes the Unix socket `/run/wmv/wmv.sock`, the way the installed service does, which an ordinary user usually cannot create.)
Stop it with Ctrl-C or `kill -TERM`; it finishes the requests in flight, releases every lock, and logs the audit head again.

Check it:

```
curl -s http://127.0.0.1:8080/health
```

```
{"status":"ok"}
```

## 6. The web console

Open `http://127.0.0.1:8080/` in a browser.

1. Sign in as `alice` with the one-time password. You must choose a new password.
2. An admin must then set up a **second factor**: the console shows a secret (and a QR code) for an authenticator app, and asks for
   the six-digit code. After that, sign-in is password then code.
3. Then choose your **admin password** - a second password, different from the one you sign in with. The console shows these three
   steps in order; nothing else works until they are done.
4. The pages: **Databases** (with your role in each), the files of a database (with a search by id and a "New file" form), a file's
   records, and a **record editor** that shows fields by name, with their values and subvalues, with a conflict dialog when someone else
   saved first. These are a developer's pages; a user sees their own access and, later, the applications written for them.
5. **Admin mode.** Signed in, you work with your own rights. The bar shows your role (`admin`), "your own rights" and **Enter admin
   mode**. Press it and give the admin password and a current code from your authenticator app: the bar then shows "Admin mode" with
   the time left (15 minutes as delivered) and **Leave admin mode**. The administrator's pages - **Users**, **Settings**, the **audit
   trail**, **Tokens** for everyone - are greyed, with the reason, until you are in admin mode, and admin mode ends when the time
   runs out, when you leave it or when you sign out. Five wrong tries lock admin mode for 15 minutes as delivered (you can still sign in).
   **Settings** changes how long admin mode lasts, the limits of the server and, for each database, its switches - whether the users of
   a database may read its raw records, whether applications are served, whether API tokens may be made (each off as delivered). The page is
   made from the registry of settings, so it lists what [api.md](api.md#settings) lists. On the server the same is
   `wmv settings show`, `wmv settings set NAME VALUE [--db DATABASE]` (a misspelt name or a value out of range is refused, nothing
   changes), and `wmv settings export` / `wmv settings apply FILE` keep a configuration in a file you can read and keep in git.

The console is plain HTML and JavaScript served by WebMV itself; it uses only the public API and works at phone width. It does **not**
yet have a query box or a report builder. Sign-in sessions last 15 minutes idle (12 hours at most), and restarting the server ends
every session.

## 7. Write and read records

Records go in through the API, by field name: the fields you described in section 3 are the keys of `fields`, and a value is text (a
field with several values is a list of texts). Put the token in a variable:

```
T=wmv_<the token text>
curl -s -i -X PUT -H "Authorization: Bearer $T" -H 'Content-Type: application/json' -H 'If-None-Match: *' \
     -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"}}' \
     http://127.0.0.1:8080/api/v1/dbs/main/files/CUSTOMERS/records/C1001
```

```
HTTP/1.1 201 Created
ETag: "97002d5ab85f1f6c20dfb57691249653"
{"id":"C1001","etag":"\"97002d5ab85f1f6c20dfb57691249653\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"},"masked":[],"invalid":{}}
```

`If-None-Match: *` means "create only": repeating the command is refused with `409` and `record.duplicate`. Replacing a record needs
`If-Match` with its ETag (and `PATCH` with `If-Match` changes just the fields you send); see [api.md](api.md). Read it back:

```
curl -s -H "Authorization: Bearer $T" http://127.0.0.1:8080/api/v1/dbs/main/files/CUSTOMERS/records/C1001
```

```
{"id":"C1001","etag":"\"97002d5ab85f1f6c20dfb57691249653\"","fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"},"masked":[],"invalid":{}}
```

An error is one problem document with a `code`, a `detail` that says what to do and an `instance` (the request id): a misspelt field
name answers `422` and `field.unknown` with `suggestions`.

## 8. A first query

With the server running, ask it:

```
curl -s -X POST -H "Authorization: Bearer $T" -H 'Content-Type: application/json' \
     -d '{"sentence":"LIST CUSTOMERS NAME STATE WHERE STATE = \"CA\"","format":"csv"}' \
     http://127.0.0.1:8080/api/v1/dbs/main/query
```

```
ID,NAME,STATE
C1001,Zürich Bikes,CA
C1003,Blue Fox,CA
```

(CSV and JSON name their columns by field name, `NAME`; only the printed table uses the heading, `Name`.) With the server **stopped** you can use the command line instead (it is refused while the server runs), which prints a table:

```
wmv query run 'LIST CUSTOMERS NAME STATE' --data-dir /srv/mydata --db main
```

```
ID     Name          STATE
-----  ------------  -----
C1001  Zürich Bikes  CA
C1002  Acme Tools    NY
C1003  Blue Fox      CA
3 record(s) listed
```

(`C1002` was written the same way as `C1001` in step 7, with `NY` and `2026-02-20`; `C1003` is `Blue Fox`, `CA`, `2026-03-02`.)

Next: [queries.md](queries.md).

## Things to know before you rely on this

- `wmv query DB` looks in `/var/lib/wmv` unless you give `--data-dir`; `DB` may also be the path of a `.wmv` file.
- One backup rule: copy the whole data folder (every `main.*` and `system.*` file) while the server is stopped. Files that no longer
  agree with each other (for example a commit archive cut short) are detected as damage and the database is refused. Scheduled backups and point-in-time recovery are designed but **not yet built**.
- A database made by an earlier build is **moved** to the current storage format the first time anything opens it (the old files are
  kept in `NAME.format1/`). `wmv db migrate --dry-run NAME` shows what that would do and what would stop it, changing nothing; see
  [upgrading.md](upgrading.md) for the backup, how to go back, and what to do about each refusal.
- To check that nothing has been altered: `wmv audit verify --db main --data-dir /srv/mydata`. It works with the server stopped, and with
  it running (the command goes to the server through its administration socket, as root or the `wmv` user); the API's
  `GET /api/v1/dbs/main/audit/verify` does the same from a console session that is in admin mode ([security.md](security.md)).
