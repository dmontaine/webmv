Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Security: what is on by default, and how it works

WebMV is delivered **tight**: nothing is switched on that exposes data, and the protections below need no setup. Where this page says
"observed", the behaviour was seen in a run on 23 November 2026; "by design" means it is specified and built but was not exercised in
those runs; "not yet" means not built. This page describes the program; it is not legal advice, and a security review of your own
installation is still needed.

## 1. Encryption at rest, whole file (on, always)

Every database file is an encrypted SQLite file (SQLCipher, AES-256 with a check on every page). Ids, indexes and the catalog are
inside the encryption, not only the record values. There is no unencrypted mode.

- **Observed:** the first bytes of `main.wmv` are random (not the SQLite header), and the text of the records, the ids and the
  audit entries appear in none of the files (`main.wmv`, its write-ahead file, `main.audit`, `main.wal-archive`).
- **Observed:** damage is detected and the database is refused, never read as best it can. A byte changed inside `main.wmv`
  gives `corrupt: database disk image is malformed`, and inside `main.audit` gives `main.audit: the database key does not open this file`; a missing `main.key` gives `... main.key is missing`; the wrong
  master key gives `key file: the master key does not open the key file`. Every refusal exits with status 2.

### Keys

- A **master key** (256 bits) opens a small file per database (`main.key`), which holds that database's own random data key, wrapped by
  the master key. Rotating the master key therefore means re-wrapping a few small files (`wmv key rotate`, [backups.md](backups.md)).
- In a development run the master key is the file `system.master` in the data folder, created with mode 0600 by `wmv db create`
  ("a development convenience: keep it apart from the data"). A key file that other users can read is refused. Anyone who can read
  both the data folder and that file can read the database, so on a real machine keep them apart.
- **By design, `wmv install`:** generates the key, seals it with `systemd-creds` (bound to the machine's TPM where there is one; on such a machine the installer first adds the system's `libtss2` TPM libraries, and removing those packages later makes a TPM-bound key unopenable at the next start - keep them installed),
  and hands it to the service through `ImportCredential=` (two names: `wmv.master`, and `wmv.master.next` only while a master key rotation runs); it is never in a configuration file or the log. The installer was
  rehearsed into a scratch folder only and is **not yet tested on a real machine**; this sealing is therefore **not yet verified**.
- **Backups are built** ([backups.md](backups.md)): nightly, verified, sealed as delivered (a backup restores only with the machine's
  master key); `backup_security open` is the plain, warned loosening for learning and hobbies, set only at the machine's terminal.
- **Restoring is built** ([backups.md](backups.md)): a restore is prepared into a checked copy and swapped in only on an administrator's
  word (the word `swap` typed at a terminal, or `--yes` in a script), never by a token or an agent; the old data is kept; a restored
  database **starts quiet** (jobs paused, AI, API and helper off); the system database - people, tokens, grants - is restored from the
  machine only, and the swap keeps what is tighter in the live system (a revoked token, a locked person, a setting the restore would loosen).
- **Restore drills are built** ([backups.md](backups.md)): every week the newest backup and the changes since it are replayed into a
  scratch folder and compared with the live database, and the sums of every backup kept are checked again; a drill only reads, it has
  no API route and no agent tool, and while a failed drill stands prune removes none of that database's backups.
- **The recovery key is built** ([backups.md](backups.md)): a short random secret - 115 bits, 25 characters in 5 groups of 5 with two
  check characters, `WMV-K2-` on paper - that **opens** the master key through a 134-byte lock every backup carries (Argon2id at 64 MiB
  and 3 passes, then XChaCha20-Poly1305: a stolen backup offers no cheaper way in than guessing 115 bits); it is shown, written to a new
  owner-only file or proven by typing it back, group by group and visible as it is typed on the terminal's own second screen (cleared when
  you finish or press Ctrl-C), with `wmv backup kit`; the secret is kept sealed in the system database, never in clear, and the command
  line opens it in its own process: it never crosses the administration socket, an argument, an environment variable, a log or the audit
  (only the kit's id); the commands that hold it are
  hardened (no core dump, no ptrace of the process, a fixed panic message). The kit is the stricter choice you make by printing it - and
  holding it is the one way to lose everything to a thief who also gets a backup; the tighter alternative is no kit, and then losing the
  server loses the data. `wmv install --restore` and `wmv key restore` bring a machine or its key back, all or nothing.
- **The recovery kit has four levels of proof** (`backup_kit_proof`): `open` (open backups, no kit needed), `stick` (delivered, for
  convenience: the kit may be kept on any storage off this machine, whoever can read it can read every backup; no reminder, and a lost
  machine with no kit leaves sealed backups unreadable), `passphrase` and `paper` (the tightest) - see [backups.md](backups.md).
- **The routine master key rotation is built** (`wmv key rotate`, `wmv key status`; [backups.md](backups.md)): a new master key, every key
  file sealed again under it, the recovery kit kept, or replaced with `--new-kit`. A routine rotation does not help after a theft: the
  database keys and field roots stay the same. For a theft use `wmv key rotate --after-theft` (next section).
- **One database can be given new keys** (`wmv key rekey DB`, type `REKEY`): a new database key and a new field root, its data file, audit
  journal and transaction archive rebuilt under them and every encrypted value sealed again (stored `e3:2:`, the number being the field root's
  generation, bound into the value; a value of generation 1 stays `e2:`). The master key and the recovery kit do not change. While the files
  are rebuilt (seconds; longer for a big database) writes to that database are refused with `backup.busy` and a `Retry-After`; reads go on.
  Every record's ETag changes with the new root, and bulk undo records and pending bulk plans of that database lapse. The old archive is kept
  as `NAME.wal-archive.G` (it is under the old key) and the backups made before stay `verified` - a current kit opens them - until
  `wmv backup prune --retired` removes them with it. The data file then declares storage format 4: an older build refuses it rather than
  read an `e3:` value as plain text.

### After a theft: `wmv key rotate --after-theft`

Use this when the machine, its disk, a backup or the recovery kit has been stolen or copied by someone you do not trust. A routine
rotation is not enough: the thief's copy also holds the database keys. The after-theft rotation changes **everything**: a new master
key, a new recovery kit, a new database key and field root for every database, new keys for the system's tokens, second factors and AI
providers, and every encrypted value sealed again. It does not hide what the thief already took. It makes sure that **nothing written
after the finish can be read with what was stolen**: a copy of the disk, the old master key, the old paper and an old backup open no
value, audit entry or archive frame made afterwards.

Steps:

1. Run it at the machine's terminal, as root when WebMV is installed. It tells you in plain words what will happen, then asks for the
   word `ROTATE` (or take it as the first line of standard input; `--format json` answers a script):

   ```
   wmv key rotate --after-theft --revoke-tokens --kit-out FILE
   ```

   The new recovery key is made first. It is shown on the terminal, or written to `--kit-out FILE` (add `--passphrase` to seal the file
   under a passphrase), and at the kit levels `passphrase` and `paper` you type it back before anything changes. **Keep the new paper
   and destroy the old one**: the old paper is void from the finish.
2. The server stops and starts **once**, in seconds. In that one restart every key file is sealed under the new master key and the
   system database gets its new keys; nothing listens before that is done. The old master key leaves the machine at once after it
   (installed: `wmv.master` is replaced by the new key). Every **session ends** at that restart - people sign in again - but
   **API tokens live on**, unless you gave `--revoke-tokens`.
3. Then each database is given its new database key and field root, **one at a time**: its data file, audit journal and transaction
   archive are rebuilt, and every encrypted value is sealed again. While one database's files are rebuilt (seconds; longer for a big
   one) writes to it, and reads that would write an audit entry, are refused with `backup.busy` and a `Retry-After`; reads go on, and
   the other databases are untouched. Its bulk undo records, pending bulk plans, approvals and record ETags lapse (the answer is `410
   bulk.undo_expired` for an old undo; ask again). A backup, a restore or a swap of any database is refused while this runs. The
   rotation needs free space for the largest database's data and audit and the archive's growth, and says how many bytes if it has too
   little.
4. A verified backup of every database is made under the new keys, the old kit is made void, and the rotation is finished. A second
   after-theft (or `key rekey`) is refused until this one is finished: `wmv key rotate --resume` first.

Other switches:

- `--pause` starts the rotation and waits at the first database boundary after the system database (the answer says `started`), so
  you can choose a quiet hour for the long rebuilds. `wmv key rotate --pause` alone asks a running after-theft to wait at its next database boundary
  (never inside a database); `wmv key rotate --resume` goes on. A rotation that stopped part way (a kill, a power cut) is finished by
  the next start or by `--resume`. `--pause` is refused (exit 2) on a routine rotation, `--new-kit` and `key rekey`; with nothing
  running, `--pause` exits 1.
- `--revoke-tokens` ends every API token, refresh token, authorization code, device code **and OAuth client secret** at the start; an
  app then needs a new secret. Without it, tokens live on: they are stored only as keyed hashes under a token key, the old token key is
  kept only for them, and it goes when no token names it any more. The tighter choice after a theft is `--revoke-tokens`.
- `wmv key status` shows the rotation as it goes (phase and counts per database) and `wmv backup status` lists the checklist.

**The checklist.** Some things only a person can do, because the secrets themselves were exposed with the old keys. Until WebMV sees
each one done, `wmv backup status` shows an entry in its health (the studio reminds; nothing is cleared by pressing a button, and none
can be dismissed):

| Entry | What to do | It clears when |
|---|---|---|
| `after_theft_second_factors` | Every person with a second factor made one before the theft: they make a new one | each such person has enrolled again |
| `after_theft_provider_keys` | Every AI provider key that was stored: replace it at the provider and set the new key here | each is replaced |
| `after_theft_passwords` | Every person signs in and changes the password | each has signed in and changed it since the start |
| `after_theft_old_backups` | The backups and closed archives of before the theft are under the stolen keys: `wmv backup prune --retired` once the new verified backups exist | none is left, local or in the off-site folder |

(A fifth entry, `after_theft_peer_identity`, stays absent until peers exist.) If you restore a folder of old backups onto a new machine
with `wmv install --restore`, the health entry `after_theft_owed` stands until you run `wmv key rotate --after-theft` there.

**What an old paper or an old backup can still read.** The thief's copy still reads everything that existed before the finish: it was
under the old keys. It reads **nothing** written after the finish. An old backup (kept in `backups`, in the off-site folder or in a
`main.before-restore-*` folder) is **readable only with the old paper** - the old kit is void, and the backup is `needs kit N` (see
[backups.md](backups.md)); a backup of a database that was rekeyed stays `verified` but is retired. So keep the old paper only as
long as you need an old backup, and remove those backups with `wmv backup prune --retired` - that is the way the last checklist entry
is done, and with it the old paper is no longer needed for anything.
- **Not yet built:** key rotation from the console and key escrow. The passphrase-sealed kit file and off-site copies are built
  ([backups.md](backups.md)): the passphrase is never an option, argument, variable or log; the sealed file's cost is bounded before any
  key is derived; off-site copies are off as delivered, need the recovery key proven kept, and trust only the ledger the system keeps.

## 2. Encryption per field (a field marked encrypted)

A field marked `encrypted` ([catalog.md](catalog.md): `wmv catalog field ... --encrypted`) is encrypted **again**, with its own key
(XChaCha20-Poly1305), stored `e2:` and bound to the file's id, the field's id and the record id, so a stored value cannot be moved to
another record, field or file. The key is derived (nothing is stored) from the master key, the database's id, the file's id and the
field's id - 128-bit random ids made with the database and the file - so renaming a file, a field or the database changes no key
([upgrading.md](upgrading.md), "Keys and encrypted values"). A field made encrypted has the values already stored in it sealed in the
same change. Only users
granted `decrypt` on that field see it. Everyone else - administrators included, unless granted - gets a masked value. **Observed**
with `PATIENTS` field 2 (`SSN`):

- the developer granted `decrypt`: `{"id":"P1","etag":"...","fields":{"NAME":"Pat Example","SSN":"000-00-0000","BORN":"1980-05-17"},"masked":[],"invalid":{}}`
- someone without it: `{"id":"P1","etag":"...","fields":{"NAME":"Pat Example","SSN":"***","BORN":"1980-05-17"},"masked":["SSN"],"invalid":{}}`,
  and the same `***` in a query answer
- **writing** an encrypted field also needs the right: `403 permission.denied` with `reason: "field"` and the member `field`
  (sending the mask `***` back keeps the value and is no change)
- a query condition on it by someone without the right: `query.encrypted` (SSN is encrypted and you may not decrypt it: it cannot
  select records)
- **a program run by the server never opens a file that has an encrypted field** - a call, a job or a scheduled run, for every caller, a
  decrypt holder included: `403 permission.denied` ("use the API"), and nothing of the value (or, for a currency field, of the currency) is in the
  answer or in the job's output or error. This holds for a file whose only encrypted field is a money field's currency field, and for
  every way of reaching the file - its name, `catalog{...}`, a ref followed (`o.customer.name`: following a ref also needs the right to
  read the target file, as `partner()` and a formula do), a group's file value. The program's `try` / `catch` does not see this refusal:
  a call answers `403`, a job or a scheduled run ends in error carrying `sys.permission.denied` (the code the program was given) - never `ok`.
- **a running program meets a newly encrypted file at its next use** (6 Dec 2026). A call, a form handler or a job that began before an
  administrator encrypted a field of a file it uses is refused at its next use of that file, fatally, exactly as if the file had been
  encrypted before it began: it cannot read the new seal in clear, and a record it read before the change cannot be written back as
  plain text. (The program's view of its files is looked up again whenever the catalog changed; a file dropped and made again
  under the same name answers `file.unknown`, never the new file's records.)
- **storage refuses plain text at an encrypted position**, whoever the writer is and whatever it believes: a write (API, program,
  command line) that would store, at an encrypted position of a record, anything but what is stored there now (byte for byte), nothing,
  or a seal that opens for that file, field and record, is refused whole - `422 record.encrypted` (`field N of FILE is encrypted and the
  value written is not sealed: nothing was written`) - and a transaction that read the record before an encryption or a re-seal
  and writes it after is refused `409 record.conflict` (`the record ID of FILE changed while this transaction was open: read it again and
  retry`). A process that holds no field keys (the in-memory test harness) passes only a value that is byte for byte what is stored.
  A position held by a stored computed field or a ref cannot be encrypted (the change is refused, nothing sealed). Data an earlier
  build stored in plain text at an encrypted position stays until it is sealed again (`wmv catalog check` counts it as `unsealed`).
- **while a file is being encrypted its writers wait or are refused**: `encrypt_fields`, the adoption of a file that holds data
  with `encrypted` positions, and `define_field` / `alter_field` with `encrypted: true` all take the file's lock first, before they
  read anything, and seal every record under it (a database whose values are being sealed again after a rekey refuses them before
  they wait). An API write of
  the file in that time waits for the lock as the API does and then answers `423 lock.timeout`; a program's write in a transaction
  waits for the lock (the lock wait, 5 seconds): if the change lets go first (it commits, or gives up at its own timeout) the write
  goes on, otherwise it ends `sys.lock.timeout`; outside a block a program's write is refused at once with `sys.lock.refused`,
  including while the file is being encrypted; the change itself waits for every record lock in the file and then answers
  `423 lock.timeout` with nothing sealed and the catalog unchanged. A record lock another session holds in the file (the API's
  lock route) makes the change wait and then answer `423 lock.timeout` with nothing sealed: release the holder's lock (or end its
  session) first.
- **a refused access of a program is audited.** Every refusal the VM gives a program for a file - `open`, `catalog{...}`, `new()`,
  `read`, `each`, `select`, `has()`, a ref followed, `partner()`, a formula's lookup, a write, a delete - leaves an entry in the
  database's audit trail: `read.refused` for a read (`a read of FILE by program PROG was refused: CODE`), `write.refused` for a write
  or delete, with the door (`call`, `form` or `job`), the file, the program (a definer-rights subroutine under its own name), what was
  wanted (`access`), and the code the program was given - `sys.permission.denied` (fatal: encrypted files, grant gaps at `read`,
  a write or delete the grant does not allow, a delete of a file not granted) or `permission.denied` (a grant gap at `catalog{...}` or at the file of a `write ... to FILE, id`, which a `try` can
  catch). Never a value, never a record's text. A
  run writes one `read.refused` entry for each program, file and refusal, at most 100, and when it ends one more (file `*`) saying
  how many further refused reads were not each audited; `write.refused` is one for each record refused. A failure to write an entry
  never changes the refusal; the server logs it once per run.
- **the command line holds no field key.** `wmv basic run` reads an encrypted field as the mask `***` - never the sealed `e2:` token and never
  plain text - and refuses a write that sets or changes one (`record.encrypted`, naming the field; nothing is written; a program that
  clears one is refused too). A record written back as it was read, with the mask unchanged, keeps its sealed value, as the API does.
  A group with an encrypted member is closed whole to the command line: a write of a record whose file has such a group is refused
  (`record.encrypted`, naming the encrypted member, nothing written) unless **every** member of that group - the plain ones too, every
  row, the number of rows - is exactly as stored, the masks sent back unchanged (so a NEW record with any content in such a group is
  refused too). This is judged once, at the write, against the stored
  record, for every way of writing (`write`, `write ... to`, the text form `write text to FILE, id`, `writev`), never by how
  the value was built: a sealed value belongs to its row, and no spelling of an edit can prove a row is still itself. A plain member
  of such a group is changed through the API or the web, as the encrypted one is; a field outside the group is unaffected (a write
  that changes only those succeeds and keeps every seal). A group's own file value (`catalog{'FILE'}{'group'}`) is for `..fields` only
  and is refused in every record statement.
  Change an encrypted field through the API as a person who may decrypt it. (Before 5 Dec 2026 command-line BASIC wrote such a value without
  its seal and the API then masked it for everyone: `wmv catalog check FILE --db DB` counts a value that is not sealed as `unsealed` - never
  showing it - and the catalog change `encrypt_fields` with the field's position seals it.) The imports, `wmv db migrate` and `wmv backup restore` move
  or create whole files and databases and keep sealed values as they are: they cannot set an encrypted field.

Grant the right with `wmv user role NAME developer --db DB && wmv user grant NAME --db DB --decrypt FILE=FIELD` (the command line names the field, as the API does) or
`PUT /system/users/NAME/grants/DB` with `{"role":"developer","decrypt":{"PATIENTS":["SSN"]}}` (the API names the field). An encrypted field cannot be sorted or searched by range. Searching it by equality
needs the decrypt right, and an index on the field (`wmv catalog index`) makes it fast: a **blind index** holds a keyed hash of each value
(the key derives from the field's key), so equality is found without the index holding anything readable. (The storage move seals the
values it carries with a nonce derived from the value and its slot, so a restore from the move's backup gives the same bytes; every
ordinary write uses a random nonce.)

**Break glass** (`POST /dbs/{db}/breakglass`, an admin **in admin mode** only, see section 5): temporary `decrypt` on one field with a
stated reason; always audited and visible to every admin. It works only while the session stays in admin mode: leaving admin mode,
or its time running out, closes the glass again (checked by the project's tests).

## 3. The audit journal

Each database has a separate encrypted audit file (`main.audit`), so restoring data never rewrites the trail. The system database has
its own (users, sign-ins, grants, tokens). An entry records: when (UTC), who (a user, or `token <id> (<user>)`), from which client
address, which session, which file, record id and **field names**, what (`read`, `write`, `delete`, `sign-in`, `permission change`)
and whether it succeeded.

- **Observed:** every write is an entry; every sign-in failure is an entry (`sign-in`, `denied`, `wrong password`, then `locked out
  after repeated failures`); creating a token and changing a grant are entries; none of the entries read held a password or token.
- **Reads of sensitive data:** a file marked `sensitive` has every read audited. **Observed:** a developer's read of an encrypted
  field is `read ... fields ["SSN"]`, a read of the file by someone without `decrypt` is `read ... fields []` (nothing decrypted) and a
  query is `read ... fields ["NAME", "SSN"]` (a field the catalog does not name is `F<n>`).
- **Admin mode is on the trail** (checked by the project's tests): entering it, every refusal, leaving it, its time running out, and
  every request an admin makes while in it are entries that name the person and say "elevated" (for example `elevated: admin mode on
  for 900 seconds`, `elevated: GET /api/v1/system/users`, and the entry of a change itself under `alice (elevated)`).
- Who sees it: an admin in admin mode, through `GET /dbs/{db}/audit?file=&id=&user=&from=&to=` and the studio's Activity page (times in the viewer's own zone, a write shown as before -> after in plain words), and the
  system trail at `GET /system/audit`. Anyone else is refused with `403 permission.denied`: a person without the admin role, or a token, with
  `reason: "role"`; an admin who has not entered admin mode with `reason: "admin_mode"`. The `user` filter finds a person's entries however they were
  made: as themself, through a token, or in admin mode.
- Failing closed: by design, an audit write that fails fails the operation.
- **A data file renamed from its first name is audited once, in the system trail only.** Any command or server start that opens a database
  made as `NAME.tfmd` renames it to `NAME.wmv` and writes one `db.data_file_renamed` entry. A command that runs before a key can open the
  system database (`wmv db migrate`) still succeeds: the rename is kept in the data folder as `NAME.rename-pending` (owner-only), and the
  next command or server start that opens the system database writes the entry, once, and removes it.
- **Credentials are never in the trail.** The system trail records that a sign-in password, an admin password, an authenticator
  (second factor) or a token was set, changed, reset or revoked ("password changed", "admin password set", "second factor
  enrolled", "second factor reset", "token created", "token revoked") - never the value. A change to a person's or token's record
  is shown with `hash`, `admin_hash` and `totp` as `(secret)` (not changed by that write) or `(secret changed)`. What may appear
  is an allow-list (name, display, state, times, role, ai, api, kind, owner, unlocks_at, grants; for a token its id, name, person, database,
  role, times, revoked and scopes); any other field is shown as `(withheld)`, so a field added later is hidden until it is listed.
  The redaction is made when the entry is written. Entries written by an older version, which held whole records, are redacted
  **when read**: the routes and the studio's Activity page redact before and after of every system user and token record. The
  stored entries are not rewritten (the hash chain is over them), so `wmv audit verify` still passes; the older stored bytes stay
  in `system.audit`, which is encrypted under the installation's key - protect that file and its backups like the key itself.
- A write to an encrypted field of a database file is audited with the field masked (`***`), as every viewer sees it.

### Tamper-evidence, and how to verify it

Each entry carries the hash of the one before it (a BLAKE2b chain), the file is itself encrypted with authentication, and the server
writes the chain's **head** (entry count and hash) to its log at every start and stop, and hourly by design. **Observed**, at startup:

```
{"ts":"2026-11-23T18:08:29.301Z","level":"info","msg":"audit head","why":"start","database":"main","entries":1,"hash":"73229191ef69b4d1d5b05b0e7004f109ea424582c6591a801f01bebd45926fff"}
```

Send that log (systemd's journal, when installed) somewhere the database administrator cannot rewrite; cutting entries off the end of the
audit file is then visible against a head already published.

**Verify it on demand: `wmv audit verify`.** It recomputes the whole chain, authenticates every frame of the transaction archive,
and checks that the audit journal and the archive agree with each other. It prints the head, which you can note down elsewhere.
It works with the server stopped and with it running (with it running, the command goes to the server through its administration
socket, as root or the `wmv` user, and answers the same lines), and for the system database too, which holds users and sign-ins:

```
wmv audit verify --db main --data-dir /srv/mydata
wmv audit verify --db system --data-dir /srv/mydata
```

```
main: audit chain of 54 entries verifies; head d03dd5c99aa8aba2f7644c137387802ac3fd5fa7ad27d79d62800aeed2afac93
main: 19 transaction archive frame(s) authenticate, and the anchors between the journals match
system: audit chain of 16 entries verifies; head 50ff32caf48904a7e81bae096fe758ebffa3d128cd2c0a8637b0d112ce3830a5
system: 5 transaction archive frame(s) authenticate, and the anchors between the journals match
```

Exit status 0 when intact, 1 on any break (naming the first broken entry), 2 when it cannot run. On a scratch copy, one changed byte
in `main.audit` gave `wmv audit verify: BROKEN: d3/main.audit: the database key does not open this file`, and a commit archive
cut short gave `BROKEN: the transaction archive ends at frame 47 but the audit journal anchored frame 48`; both exit 1.

The same check is an API route, for a person who is not at the machine: ask the server from a console session that is in admin
mode (a token never carries admin rights, so a token is refused):

```
curl -s -b "__Host-wmv=$SESSION" http://127.0.0.1:8080/api/v1/dbs/main/audit/verify
```

```
{"ok":true,"entries":60,"head":"6b7ed38b17e9d438e45e657d19dbb46f21f2f18f012096ca87ca8ec9c7f465d4","archive_frames":21,"verified_at":"2026-11-23T18:20:00.000Z"}
```

Without admin mode the answer is `403 permission.denied` with `reason: "admin_mode"` (`reason: "role"` for someone who does not hold the admin role).
`GET /system/audit/verify` verifies the system database's chain the same way. A chain that does not verify is `409 audit.broken`.

## 4. Who may do what

Users are central (they are not tied to one database), and there are **three roles**:

| Role | Where | May |
|---|---|---|
| `admin` | the whole system, **only in admin mode** | manage users and their roles, grants, databases, keys, settings, the audit trail, trust, backups |
| `developer` | per database | design and write: the files, the catalog, programs and their deployment (a candidate version; an admin makes it live unless `developers_promote` is on; promoting applies the project's file declarations under the promote right and, for anything that needs admin mode on the direct route (sealing a field, a retype with apply, a read audit turned off), only from admin mode - a developer outside it is refused with the operations listed; the promote right is an administrator in admin mode as delivered, a developer when `developers_promote` is on), saved queries and lists, test data, the raw record endpoints, calling API subroutines, the per-database OpenAPI document, jobs |
| `user` | per database | use what was written for them: sign in, see their own access, and the published apps. **No** raw record endpoints, no record browser, no catalog, no deployment, no direct call of a subroutine, no saved lists or per-database OpenAPI document: a user reaches code and data only through an app |

The admin role belongs to the person, not to a database: there is no per-database admin. The old roles `reader`, `owner` and the
per-database `admin` no longer exist; naming one in a command, in the API or in a stored database is an error that names the three
roles (it is never quietly mapped to another). A read-only person is a `user` whose grants allow reading only.

### The admin role is twelve privileges (8 Dec 2026)

A person who holds the admin role holds a **set of admin privileges**: `users_admin`, `grants_admin`, `admin_grants_admin`,
`settings_admin`, `keys_admin`, `audit_read`, `backup_make`, `backup_restore`, `db_create_drop`, `trust_admin`, `breakglass`,
`agents_admin`. A person who holds all twelve (a **full administrator**) can do everything the admin role could do before; every
administrator already stored reads as holding all twelve; nothing is written when the store is opened, and the set is written the
next time that person's record changes (the audit entry of a change of their set then says the old set was all twelve). Three names stand for sets and are never stored: `full_admin` (all twelve), `operator` (`backup_make`)
and `auditor` (`audit_read`); a set that is none of them is shown as `custom`, and an empty set as `none` (no admin role).

- **Every admin door names its privilege** (`x-webmv-admin-privilege` in `/api/v1/openapi.json`; a few doors name `any`, one that has
  no named privilege names `all`, which only a full administrator holds). The refusals come in this order: a token (403 `role`), a
  person with no privilege (403 `role`), admin mode not entered (403 `admin_mode`), then the privilege (403 `permission.denied`,
  reason `privilege`; the detail names the privilege, or says every privilege is needed, and the audit entry's `params.privilege` holds it, a name or `all`). Every list of privileges is in alphabetical order. A **token is never an administrator**, whatever its owner holds.
- **A partial administrator never takes the developer arm** of a door that lets "a developer or an administrator" in: that arm is
  the full administrator's alone.
- **`admin_grants_admin`** is the privilege that gives privileges. It is also asked to give `decrypt` or `os` in a grant, to widen
  one's own rights, to loosen a security setting or turn on one that sends data out, and to act on the sign-in of another administrator
  (lock, password, second factor, admin password, API and AI flags, sessions, tokens, removal, the role itself) - what
  `users_admin` alone may do is limited to people with no admin privilege. Nobody gives themself a privilege (403 `rights.self`), and
  a self-widening of grants is audited and told to the other holders.
- **Somebody is always able to give privileges**: a change that would leave no usable holder of `admin_grants_admin` (a person, active,
  with an admin password and a second factor) is refused with 409 `admin.last_holder` by every route and the command line,
  and nothing is stored. A preview says so first. The check and the change are one step: the system store has one owner (the
  exclusive lock on its file, so two processes cannot both hold it) and a write lock inside it, so two requests cannot both pass.
- **Told, not secret**: an act on an administrator's password, second factor or admin password leaves a notice that they see at their
  next sign-in, naming who and what.
- The routes: `GET` and `PUT /system/users/{name}/admin-privileges` (ETag and `If-Match`; `?preview=true`); the old `role: admin|none`
  of `PATCH /system/users/{name}` still means all twelve or none. The sentences `grant admin audit_read to pat` and
  `revoke operator from pat`, and the command `wmv user admin NAME --privileges a,b | --all | --none`, do the same. The console's
  People page has an Administration card with the twelve boxes and the three presets.

### The administrator of one database, the deployer and the step-up (authz-b2, 9 Dec 2026)

- **`db_admin`** makes a person the administrator of one database. In admin mode, in a cookie session, they manage grants, roles, the
  audience, the database's settings, its audit, its locks and operations, and promote there - for that database and no other. They never
  reach the system's trust, break glass, backups, the keys, another database, or the privilege that gives privileges: a `db_admin` gives no
  wide right, never widens themself or a peer (403 `rights.self`, or 403 reason `privilege` for a peer). A token, an MCP agent and a job never
  carry it. It is given with `PUT /system/users/{name}/db-admin/{db}` (typed name, step-up code, If-Match), by the sentence
  `grant db_admin of main to pat`, or at the machine with `wmv user db-admin NAME --db DB --give`. A database made again under the name of an earlier
  one inherits nothing: the name is cleared from every list when a database is made, by the API, the command line or a copy restore.
- **The deployer** is a developer whose grant carries `promote: true`. In a cookie session they put a program candidate live in that database
  whatever `developers_promote` says; never through a token, MCP or a job. Giving it is a wide give.
- **The step-up.** A wide give (`decrypt`, `os`, `promote`, the admin role, an admin privilege, db_admin) through the API asks for
  `step_up: {"code": "NNNNNN"}` - a fresh code of the giver's authenticator, spent by the act. Order of refusals: 404, 412 or 428, 422 for the body, 403 reason
  `privilege`, 403 `rights.self` or reason `second_person`, 422 `rights.confirm`, the 409s (`admin.last_holder`, `rights.would_lose`,
  `rights.revoke_too_wide`), 403 reason `step_up` (missing or reused), 401 for a wrong code (it counts toward the elevation lock, 429 when reached). The
  refusal for a missing code says only "This change needs a fresh second-factor code."; send the next code of your authenticator as
  `step_up: {"code": "NNNNNN"}`. A code used already answers the same reason with `params.reused: true` (it does not count as a wrong attempt). A `step_up` sent
  where the act needs none is ignored. The command line asks for none: it is the machine's own authority and is audited.
- **A role edit** (`PUT /system/roles/{name}`, `PUT /dbs/{db}/roles/{name}`) is a wide give when a holder's decrypt reach grows - the role now
  reads a file whose fields that holder's own grant names - and then takes `step_up` and `admin_grants_admin` (judged per holder; an
  administrator's admin arm is not reach). Creating a role gives nobody anything; a `step_up` sent with it is ignored.
- **A database's audience.** A `db_admin` who does not hold the system's `grants_admin` may only narrow an app's audience (the people and the
  roles it names are each among those it had); widening it is 403 reason `privilege`. A holder of `grants_admin` adds people and roles as
  before (themself: `admin_grants_admin`). A `db_admin` runs programs, definer-rights and os-approved ones included, only as their own grant gives. `GET /dbs` lists a
  `db_admin` without a system privilege their own databases and those their grants reach, not every database.
- **What a `db_admin` does not have.** No data arm: records, programs, the catalog and a bulk plan or run are decided by their own grant in the
  database, exactly as for any person; only the undo (and cancel) of another person's bulk run is theirs, and another person's operation shows
  them its state and counts, never its result. A loosening of the database's settings (or un-marking a file sensitive) is refused naming
  `settings_admin`, then `admin_grants_admin`; a role edit that widens a role they hold is 403 `rights.self`, and one a peer administrator
  holds is 403 reason `privilege` (`admin_grants_admin`). A person who administers a database is "privileged" for the acts on people (lock, remove,
  password, flags, tokens, sessions, notices). A promotion refused because it holds a change only a full administrator makes says so.
- **A notice** names who acted by user name (`ann`), never the audit text (`ann (elevated)`).
- **`rights.second_person`** (`self` delivered, `required`): under `required` nobody widens their own rights, and a person is refused (403
  reason `second_person`) widening the rights of the one who, within 24 hours, made them, gave them an admin privilege or db_admin, or reset or
  enrolled a credential of theirs (the server detects and delays; it cannot prove two humans). A system restore, a settings import and a profile
  change keep `required` when it is the live value; set to `required` in the studio, it can be set back to `self` only at the machine
  (`wmv settings set rights.second_person self`), which tells every usable holder.
- **Jobs outlive no token.** A job made through a personal token or an app remembers it. When the token is revoked, expires or the app's
  authorization or client is removed, a scheduled run suspends the job (one `error` run, `job.token_gone`) and a manual run is 409 `job.cannot_run`;
  when a switch that can return is off (the person's `api` flag, `api_enabled`, a disabled client) a scheduled run is skipped (`job.skipped.door_off`),
  recorded once per change. A person updating the job in a session takes it over and clears both.

Every door asks one function: the API's routes, a handler's own checks, the agent door, the sign-in for apps and the apps themselves all put the same question - who is asking, what for (a privilege), of what - to one place, and the privileges it knows (`db.use`, `db.develop`, `db.raw_read`, `file.read`, `file.create`, `file.update`, `file.delete`, `file.run`, `program.run`, `db.promote`, `system.admin`, `db.admin` and the rest) are the names a later page of graded rights will use.

A grant narrows a developer or a user to particular files and rights (`read`, `create`, `update`, `delete`, `run`) with
`--file FILE=read,create,update`, and gives `decrypt` on encrypted fields. Grants never widen a role. (The rights of earlier
releases that these replace are refused with a message naming the new ones, and a grant stored with them reads as the new rights;
[changelog.md](changelog.md) lists them.)

**Once a grant names any file, the person reaches only the files it names.** `--file CUSTOMERS=read` gives that person CUSTOMERS, read
only, and nothing else: ORDERS, and every file made later, answers `403` exactly as if it were named with no rights (`--file ORDERS=`).
A grant that names no file keeps the role's rights on every file. Decrypt grants are separate and unchanged. This is one rule
everywhere a grant is read - the API (records, queries, bulk, tables, reports, apps), a program run by hand, a **job** (it runs as the
person who last defined it, with that person's grants as they stand when it runs), MCP and the AI helper's queries - because they all
ask the same function. `GET /system/session/access` shows the narrowing in words (`"narrowing":"only CUSTOMERS (read)"`) and `wmv user list`
prints it beside the role, with the preset word (`main=user (only CUSTOMERS (read))`). Every refusal for a grant is `403 permission.denied` with `reason: "grant"`.

**Graded rights: presets, roles, and what a change takes away.** A grant also says the rights on every file and program it does not name
(`default_files`, `default_programs`; when a grant leaves them out, the rule above applies - every file when it names none, none when it names
some, every program) and may hold **named roles**. A role is a level and rights on named files (`wmv role`, `/system/roles`, `/dbs/{db}/roles`);
it only **adds**: what a person may do is the union of the grant's own rights and each role's, the level is the highest, and reading encrypted
fields (`decrypt`) and the operating system (`os`) come only from the grant itself, never from a role. A role that does not exist gives nothing
and is shown as missing. Three presets are delivered and never edited or removed: `read_only` (read every file, run no program), `read_write`
(every right on every file and program) and `developer`. A grant that is exactly one reads as that word in `wmv user list --format json`; anything else is
custom. **Previewed, and refused unless said, for the new forms**: `?preview=true` lists what is gained and lost and writes nothing. A grant PUT
whose body has only today's members (`role`, `files`, `decrypt`, `os`) replaces as it always did - the answer is today's and says `WebMV-Rights-Lost:
true` in a header when rights went (`wmv user grant` with only `--file`, `--decrypt`, `--os` tells the losses on the error output) - unless the stored
grant holds a role or a default such a body could not have made. A body with `default_files`, `default_programs`, `roles` or `allow_lost` (and
`wmv user grant` with `--default-files`, `--default-programs` or `--role`) is `409 rights.would_lose` until it says `allow_lost: true` (`--allow-lost`); a role edit
that gives people more needs the role's name typed (`confirm_name`), and a person never widens a role they hold themselves. A **job** needs the
run right on its program: asked when the job is made, at every run for its owner, and of the person who starts it by hand.

**Administering from the studio.** The studio's administration pages (People, Activity, System; [studio.md](studio.md)) are the API's
administration routes with a face: a page adds no access, the server is the wall, and every one of them works only in admin mode
(an admin who has not entered it, or a person who is not an admin, sees the page greyed with the reason and nothing is read). Every
change is shown first as exactly what will be sent, in plain words, with Cancel the default button; what cannot be undone or is wide
(removing a person, forgetting an authenticator or an admin password, giving the admin role) needs the person's name typed. A change is
an audit entry naming the admin and "elevated", like every request in admin mode. Every person, admin or not, has the My access page:
what they may do and why - their role, the databases and how each is narrowed, the encrypted fields they read in clear, the `ai`
flag, whether admin mode is on - read only, with no control that could change anything.

**Settings: delivered tight, loosened on purpose.** What can be set is one registry (the table in [api.md](api.md#settings)): each setting has
its type, its allowed range, the value it is **delivered** with and the direction that is **tighter**. Everything that opens something is
delivered closed. A name that is not in the registry (it is refused with the nearest) and a value that does not read or lies out of range
(it is refused, never made a default) change nothing; every change is **one audit entry with the old and the new value**; setting the
delivered value removes the override. `wmv settings apply FILE` shows each change of a configuration file called **tighter** or **looser**
before it is applied (`--apply`). A database's settings are kept in that database, so a backup of the database holds its switches and a
copy of it does not borrow another's.

**Users reading raw records (off as delivered).** Each database has the setting `users_read_raw`. Off, a user reaches the data only
through the applications and API subroutines written for them (the answer to a raw request is `403 permission.denied` with `reason: "gate"` and `gate: "users_read_raw"`). On, every
user of that database may **read** (never write) raw records through the record `GET` endpoints, the query endpoints and the
event stream, under their grants; the catalog and everything that changes data stay a developer's. Only an admin in admin mode may
change it (`PATCH /dbs/{db}/settings`, or the studio's System page, where its [?] says what turning it on means), and the change is an audit entry. Turn it on only when every
user of that database may see the records their grants allow. **It bypasses every app's narrowing**: an app shows a user only the
fields of its forms inside the form's row scope, but a user who may read raw records reads every field of every record their
grants allow, hidden fields and rows outside any app's scope included.

**Apps (off as delivered).** A user reaches code and data through published apps. Publishing is an admin's act, in admin mode and
audited: the setting `apps_enabled` of the database, then the audience of each app (roles and / or people), shown first with exactly
the forms, fields, capabilities and handlers (with `RUNS AS` and what they CALL) it reaches; an audience member whose grants could not
use something is refused, with the list. An app the caller may not see answers `404 app.not_found`, never "not for you". The app
narrows and never widens the caller's grants; every app read and write is audited naming the app and the form; the ETags of the
app routes are keyed (an HMAC with a key of the database's own) so they reveal nothing of a field the form does not show.
So is the bulk update's digest (`selection_digest`, both forms of a plan): a keyed value over each record as the caller sees it, never a hash of the stored
bytes - it does not move when a field the caller may not read changes, and a guess at such a field can not be tested against it.
`apps_paused` withdraws every app (503) for a maintenance window; `apps_enabled` off closes them (`403 permission.denied`, `reason: "gate"`).

**A catalog change never widens what a program may touch, and by default it stops what it breaks.** After a field is dropped or renamed,
a deployed program that names it is *held* (`programs.on_catalog_break` is `hold` in every profile as delivered): it stays in the
deployment, listed with its code and line, and stops with `sys.program.broken` before it runs, so it can write nothing. The looser
choice, `run`, is an administrator's, in admin mode and audited: *programs that name a dropped or renamed field will run until the line
that uses it, and may leave a partial update*. The code and line of a held program are shown to every developer, the message (which quotes
source text and names fields) only to a person with Read on the file it names.

**A computed field is read with the rights of whoever reads it.** A formula that follows a ref, or a same-key member, to a file the caller may not read is refused whole - in a query, a record read, a report and through MCP - with `403 permission.denied` (reason `grant`), as a direct ref to that file is; the answer is judged by the files the formula reads, never by who wrote it. (A stored formula reads only its own record, so what it holds is of its own file.) In an app, a form that shows such a field leaves it out of that person's answer - a record and a list - and says so in `left_out`; the rest of the record is theirs, and the deploy check warns when a form shows a computed field that reaches a file its own file does not refer to, so the audience can be chosen knowingly.

`wmv user ai NAME on|off` sets a per-user flag for AI assistants; it is **off by default** (see section 7). A token is for one person,
one database and a role no higher than the person's there, so **never admin**; it expires (90 days unless chosen; at most 365, a
service user's at most 730), is shown once and stored only as a keyed hash, and **cannot create tokens**, be elevated, or administer.
Its **scopes** (`read` always; `create`, `update`, `delete`, `run`, `deploy` when its maker names them) narrow it further, whatever the
person may do. An admin can make a token for someone else only in admin mode, and never above that person's own role. `wmv user remove NAME`
deactivates a user and deletes the password, second factor, grants and tokens; the record stays so that old audit entries still show
a name.

### Token access is closed as delivered: the `api` flag and `api_enabled`

A token is made and used only when **both** switches are on, and **both are off as delivered**:

- the person's **`api` flag** (`wmv user api NAME on|off`, or `PATCH /system/users/{name}` with `{"api":true}`), and
- the database's **`api_enabled` setting** (`wmv db api DB on|off`, or `PATCH /dbs/{db}/settings` with `{"api_enabled":true}`).

Only an admin in admin mode, or local administration, sets either; each change is an audit entry (`api access on` / `api access off`,
`api_enabled on` / `api_enabled off`). They are checked **when a token is made and at every request that carries one**, so turning
either off makes the existing tokens stop working at once; **nothing is deleted or revoked**, and the same tokens work again when the
switch is turned back on. The refusal is `403 permission.denied` with `reason: "gate"`, and the member `gate` says which switch it is: `api`
(the person's flag, and a service user disabled with its owner, below) or `api_enabled` (the database's setting). A person's own signed-in
session is not a token and is not affected by either switch. Opening this is a decision for the administrator: a token carries what its
person may do in that database (never admin), so turn `api_enabled` on only in databases whose programs should reach it, and the
`api` flag only for people who need it.

**The `ai` and `api` flags are separate and both are needed by an agent.** An AI agent's credential is an ordinary token, so the
person needs the `api` flag and the database `api_enabled` to hold it, and then the `ai` flag and `ai_enabled` for the agent door
(MCP) to serve it. `api` without `ai` is a program's token; `ai` without `api` is nothing (the agent's token cannot be made).

### Service users

A **service user** is an identity for an integration (a web shop posting orders, a nightly export) that must not depend on a person
staying: no password, **never signs in** (a sign-in with any password is refused and is an audit entry under its own name), tokens
only. It has its own grants and its tokens are audited as `token <id> (<service user>)`, the same scopes, expiry and refusals as a
person's token, except that a token may last up to **730 days** (a person's: 365). It needs the `api` flag like anyone and never holds the admin role or a
second factor. It is made by an admin in admin mode (`POST /system/users` with `{"name","service":true,"owner":"PERSON"}`) or by local
administration (`wmv user add NAME --service --owner PERSON`) and is listed with its kind (`service`) and owner on the people page,
in `GET /system/users` and in `wmv user list`.

Each service user has an **owning person** (an ordinary user, not another service user) who answers for it. **When the owner is
locked or removed, the service user is disabled with them** (its tokens are kept and answer `403 permission.denied`, `reason: "gate"`, `gate: "api"`) **unless an
admin handed it to another person first** (`wmv user owner NAME PERSON`, or `PATCH /system/users/NAME` with `{"owner":"PERSON"}`). After
the owner comes back, the service user stays disabled until an admin unlocks it; unlocking it is refused while its owner is locked or
removed, so the order is: reassign, then unlock (one request may do both).

Checked by the project's tests: every role, in admin mode and out of it, was run against every endpoint of the API (generated from the
routing table, so none is missed) and each answer was the one this table gives; every route without a token or session gave `401`.

### Four rules every door follows (3 Dec 2026)

Each is made in one place, so a new door - a route, a tool, an app event - follows it without being told.

1. **A formula is read with the rights of whoever reads its answer.** A computed field whose formula follows a ref (or a same-key
   member) to a file the person may not read is refused, never shown: in a query and a record read (`403 permission.denied`, reason
   `grant`), through MCP, and in BASIC, where reading that field of a record raises `sys.permission.denied`, naming the field and
   the file. Reading the other file directly, or through `partner()`, was already refused.
2. **A JSON body with a member the route does not take is refused, naming it** (`400 request.invalid`, `member`, `pointer`), before
   anything is done. A route takes the members its request schema in the OpenAPI document lists - the same list the document shows -
   and a route that has no schema takes none, so a new route is covered the day it is added. A misspelt member never writes nothing
   and says nothing.
3. **The command line's catalog commands go through the API's guard.** `wmv catalog drop`, `retype --apply`, `computed` and the rest
   refuse `catalog.breaks_live` when the live deployment uses what they change, naming everything it would break (the live uses and the
   formulas that read the field, in one refusal); nothing is changed.
4. **A refused write is audited.** Every refused attempt to write a record, whatever the reason and whichever door, leaves exactly one
   entry in the database's audit trail - who, the door, the file and record, the refusal's code - and never the values that were
   refused. An accepted write leaves what it always did. Refused reads are not audited.

### A refusal names only what you may read (DF-74, 9 Dec 2026)

A refused change or delete never names a file, a record id or a value you may not read, whatever the door (the API, a batch, a bulk
run, an app form, MCP, a program).

- **Referrers.** A delete (or a change of the value others refer to) is refused while a checked ref points at it. The refusal names the
  referring records in files you may read - up to five - and says only that others exist in files you may not read
  (`and records in files you may not read`): never their file, id, field or how many. A session that has no idea who is asking reads
  nothing, so it names nothing.
- **One bit is left, and is accepted.** "Some record in a file I may not read refers to this" - the delete is refused either way, so
  the refusal has to say so. It needs the right to delete or change the target, and a bulk run or an undo can ask it per record when
  the refs go by a key field.
- **A ref to a file you may not read.** Adding or changing a checked ref whose target file you may not read is
  `403 permission.denied`, reason `ref`, before the target is looked up: the answer is the same whether or not the id exists, so a
  write can never be used to ask whether a record is there. A ref already stored is not held against you, and clearing one is never
  refused. A stored computed ref whose value changes because another field changed is a changed ref (the same rule applies).
  A program with a definer's rights is judged by the definer's access at the write.
- **Rights before rules.** For one record the 403 is answered instead of the record's rule violations; across a batch the first failing
  record's answer stands - neither says anything about data you may not read.
- **The unique rule** says `already held by another record` (no id) when you may not read the file you write.
- **A computed field that fails** at a write says only `could not be computed - wmv catalog check shows why`; the reason, which may name
  data of another file, goes to the server's log.
- **The audit** records the refusal like any other refused write (code and status, never the values).

## 5. Signing in

- **Passwords** are hashed with Argon2id (by design, libsodium's moderate setting). A password set by an administrator (or generated
  by `--generate-password`) is one-time: it must be changed at the first sign-in (observed).
- **A second factor** (TOTP, an authenticator app) is required for everyone who holds the admin role (observed: after the password
  change the console's state was `mfa_enrol`). The secret is stored encrypted. A code works once.
- **Sign-in lock-out survives a restart.** The count of wrong passwords and the 15-minute lock are stored per person in the system
  database - in the keyspace `SIGNIN_STATE` (the failures in a row and when the lock ends), **not on the user's record**, so that a
  failed sign-in does not churn the user's audit history - so restarting the server does not give an attacker fresh guesses;
  `wmv user unlock NAME` clears them. The same holds for admin mode (`ELEVATE_STATE`) and for the last second-factor step accepted
  for each person and purpose (`TOTP_STEPS`). The rate limits per address and per token are kept in memory only, and a restart
  resets them.
- **Admin by elevation, not by account.** There is no shared admin account: everyone signs in as themself, and what they hold shows in
  the console as their role. A person who holds the admin role has **two passwords**: the sign-in password and a separate **admin
  password** (both Argon2id; the system refuses to set either equal to the other, by verifying one against the other's hash), plus
  the second factor. Signed in, they work with their developer and user rights only. To administer they **enter admin mode**
  (`POST /system/session/elevate` with the admin password and a current code; the console's "Enter admin mode"). Admin mode belongs to that
  one session: it lasts a window (15 minutes as delivered; the setting `elevate_window_seconds`, changed in the studio's System page
  or with `PATCH /system/settings`), and ends when the window runs out, on "Leave admin mode" (`DELETE /system/session/elevate`), on
  sign-out, or when the session's own idle (15 minutes) or absolute (12 hours) time ends. It also ends at once if the person loses
  the admin role or their admin password is changed or forgotten. The console shows the time left; the administration pages are
  greyed, with the reason, until it is entered. **Five wrong elevations in a row lock admin mode for that person for 15 minutes** (as delivered: the settings `lockout_failures`, 3 to 5, and `lockout_seconds`, 900 to 86400 under standard (the profile's bound: 60 only under learning on this computer), which are the same for the sign-in lock-out; a change counts from the next failure, and a lock that is running keeps the end it was given; a failure during a running lock changes nothing),
  apart from the sign-in lock-out (the person can still sign in and work with their own rights). The answer to a wrong admin
  password or a wrong code is the same, and a code works once. The failure count, the lock and the last accepted code step (for
  sign-in, for admin mode and for confirming enrolment) are kept in the system database (`SIGNIN_STATE`, `ELEVATE_STATE`, `TOTP_STEPS`), so **a restart of the server forgets
  none of them**: a lock set before a restart still refuses after it, and a code accepted before it is refused after it.
  `wmv user unlock NAME` (local administration) clears an admin-mode lock as well as a sign-in lock-out.
- **The first admin.** `wmv install` makes the first admin from the person who ran it (`$SUDO_USER`, or `--user NAME`; never `root`):
  the admin role and developer of `main`, with a one-time sign-in password shown once. At the first sign-in the console walks them
  through three steps, in this order and each required before anything else works: change the password, set up the authenticator,
  choose the admin password (each unfinished step answers `401` with its own code: `auth.password_change_required`,
  `auth.mfa_enrol_required`, `auth.admin_password_required`).
- **Local administration** on the server (root, or the `wmv` user, over the administration socket) is the machine-level way in and
  needs no admin mode: it creates the first admin and recovers a lost admin password. `wmv user admin-password-reset NAME` forgets
  the admin password (the person sets a new one at their next sign-in, after the password and the second factor);
  `wmv user role NAME admin|none` gives or takes the admin role (taking it also forgets the admin password);
  `wmv user role NAME developer --db DB|user` sets a role in a database.
- **Tokens never carry admin rights** and cannot be elevated: the admin routes answer a token `403 permission.denied` with `reason: "role"`
  even when the person behind it holds the admin role. Programs get admin powers only through definer-rights subroutines an admin **trusted**
  (`wmv trust`, by the digest of the source).
- **The two refusals of an admin route** differ in their `reason`: `role` for someone who does not hold the admin role (or a token),
  `admin_mode` for an admin who has not entered admin mode (both are `403 permission.denied`).
- **Passwords:** a new password has at least 12 characters as delivered (the system setting `password_min_length`, 12 to 64 under standard - the profile's bound, 8 only under learning on this computer or a local network - tighter when higher; at most 256 bytes; not the person's name). It is checked when a password is set - a new user, a changed password, the admin password - and a one-time password WebMV generates is at least as long as the setting. A password stored before a rise of the setting still signs in: stored passwords are hashes and are never re-checked.
- **Lock-out:** five wrong passwords lock the user for 15 minutes (as delivered: the system settings `lockout_failures`, 3 to 5, and `lockout_seconds`, 900 to 86400 under standard). Observed: five `auth.invalid_credentials`, then `auth.locked`
  (`429`, with `Retry-After`), and the entries in the audit trail. The same answer is given for an unknown name, a wrong password and
  a user an administrator locked, so names cannot be probed. `wmv user lock` and `unlock` do it by hand.
- **Sessions:** a random 256-bit id in a cookie `__Host-wmv` with `HttpOnly; Secure; SameSite=Strict; Path=/` (observed), stored
  hashed; idle timeout 15 minutes and an absolute 12 hours by design (the cookie's `Max-Age` was 43200); every state-changing request
  needs the session's CSRF token (`X-CSRF-Token`; observed: `403 auth.csrf` without it). Restarting the server ends every session.
- **Web hardening:** the console is served by WebMV with a strict `Content-Security-Policy` (`script-src 'self'`, no inline script,
  `frame-ancestors 'none'`), `X-Frame-Options: DENY`, `nosniff` and no-store caching (observed). The console's script uses no
  `innerHTML` or `eval` (the project's check).
- **Apps that sign people in (OAuth), off as delivered:** an app never sees a password. The person signs in on WebMV's own page and
  agrees, every time, to what the app gets; the token is opaque, hashed at rest, scoped to one database and one audience (`api` or
  `mcp`: an agent's token never works on the raw API, so it cannot skip the approval of its writes), and never more than the person
  has right now. PKCE `S256` only, redirect addresses matched byte for byte (only a loopback port is free), a code lives 60 seconds
  and once, refresh tokens rotate and a copied one revokes the sign-in and tells the person, a device sign-in is read-only by default,
  confirmed by the person who sees who asked, and lasts 7 days at most. Wrong passwords locking a person out never sign them out of
  their apps. CORS is absent until an administrator lists exact origins (a documented loosening). [oauth.md](oauth.md) has all of it.
- **Network:** the server listens on `127.0.0.1` and a Unix socket only ("delivered closed"). TLS and certificates are Caddy's job
  in front of it; that arrangement is part of the untested installer.

### Profiles: the starting values and the bounds (6 Dec 2026)

The security profile sets, for five settings, the value each STARTS with and its **bound** - the loosest value the administrator may
choose (`session_idle_seconds`, `session_absolute_seconds`, `elevate_window_seconds`, `lockout_seconds`, `password_min_length`; the table
"Values by profile" in [api.md](api.md#settings) has every column).  The administrator moves each value inside its bound; a value
beyond it is refused (`password_min_length may not be below 12 under standard on the internet.`), and an explicit value that a stricter
profile's bound passes is held to the bound when read.

- **standard** is what every system is delivered as (a system with no profile record is standard).  **learning** is for a student or a
  hobby: in this version it moves ONE value, the idle sign-out, from 15 minutes to 60; the larger loosenings (8-character passwords, a
  one-minute lock-out, 8 hours idle) wait until a system can be declared "this computer only", so the way of use is "not yet declared:
  treated as the internet".  **regulated** is the tightest column and the one a damaged or unknown profile record reads as, but it cannot be
  set yet (it comes with its file marking and audit retention).
- **Who sets it, and how.** `wmv profile show` (and `GET /system/profile`, read-only, for an administrator) tells the profile, who set it
  and when; `wmv profile set learning|standard` is root at the machine in the installed form, and the one who owns the data in the
  development form, decided by the kernel and never by anything the caller sends; no API, studio or agent tool changes it.  A LOOSER
  profile lists what loosens, names the tighter alternative ("stay standard") and asks for its name typed (`--confirm NAME` in a script).
  A STRICTER one applies at once, ends every signed-in session and admin mode (tokens keep working; open transactions of those sessions
  are lost) and prints the count, then lists each value the administrator set that is looser than the new profile's.  Each change is one
  audit entry, `profile.changed`, with the kernel's uid; `$SUDO_USER` is recorded only as a claim.
- **A value you set stays set.** Setting a by-profile setting stores an explicit value, even one equal to the profile's; `wmv settings
  reset NAME` (or `null` in `PATCH /system/settings`) removes it, and the value follows the profile again.  A settings export carries
  explicit values; `wmv settings apply` refuses a file with any value beyond the bound, listing every one.  A system restore never brings
  the backup's profile back: the live profile wins, and a value the restore would loosen keeps the live state (it is never pinned).

## 6. What a HIPAA-minded administrator should know

The design targets the technical safeguards of 45 CFR 164.312. Where each stands today:

| Safeguard | In WebMV | State |
|---|---|---|
| Access control: unique user ids | each person has a named user; no shared sign-in is needed | built |
| Access control: automatic logoff | idle and absolute session timeouts | built (by design values; not timed here) |
| Access control: encryption and decryption | whole-file encryption, per-field encryption with `decrypt` grants | built |
| Audit controls | audit journal of who, what, when, from where; sensitive reads logged; `wmv audit verify` | built; no export to a monitoring system or configurable retention yet |
| Integrity | authenticated encryption on every page, hash-chained audit, commit archive checked at open | built |
| Person or entity authentication | passwords + TOTP | built; passkeys not yet |
| Transmission security | TLS at Caddy | designed; installer **not yet tested on a real machine** |
| Emergency access | break glass, only in admin mode, always audited | built; tested |
| Least privilege for administrators | the admin role works only in a timed admin mode behind a second password and a code | built; tested |

Also: back up the **whole** data folder and the master key separately and keep both (a backup without the key is unreadable by
design); the commit archive and audit files are meant to be kept with the data. Retain audit files for the period your policy
requires (HIPAA documentation is often six years) - configurable retention is **not yet built**.

**One owner per database.** A database file has exactly one program holding it at a time: `wmv serve` takes an exclusive lock on
every database (and the system database) it serves. Every other `wmv` command that would open one - `catalog`, `user`, `token`,
`query`, `dump`, `audit`, `conv --into`, `basic run --db` - is refused with a message naming the server and its process number, and
changes nothing. This matters for security as much as for tidiness: in earlier test runs a command-line write beside a running
server left the commit archive inconsistent and the database was then (correctly) refused as damaged; a lock the program insists on
removes that whole class of mistake, and the audit trail has a single writer. It is not an access control (anyone who can run
`wmv` on the machine and read the key can still use it with the server stopped); use the operating system's permissions on the
data folder and the master key for that ([getting-started.md](getting-started.md)).

## 7. AI agents (MCP): closed as delivered, read by default, writes only through a person, never above the person

An AI agent reaches WebMV only through an API token and the MCP endpoint ([agents.md](agents.md)). By design and by test:

| Rule | How it is held |
|---|---|
| Off as delivered, twice | the person's `ai` flag and the database's `ai_enabled` are both off; only an admin in admin mode (or local administration) sets either, and each change is audited |
| The token itself is closed too | an agent's credential is an API token, so the person's `api` flag and the database's `api_enabled` are also needed, and both are off as delivered (section 4); the MCP endpoint checks them first (the gates `api` and `api_enabled`) and an approval waits (`approval.api_off`) while either is off |
| Developer role only | a person who is a user in the database, or a token whose role is user, is refused (`mcp.developer_only`) |
| Never above the person | every tool is an ordinary API request made as the token's person, through the same router: grants, masked fields, row limits, audit and rate limits apply unchanged; the tool list and the route table are held together by a test |
| Never admin, never promote, bulk or definer rights | there is no tool for them (a call it asks for is refused when the subroutine has definer rights), and the routes refuse a token anyway |
| Never decrypt | an agent reads encrypted fields masked even when its person may decrypt them, may not ask to change one, and an approved request runs without the right to decrypt and without admin mode |
| Read by default | a token's scopes are `read` unless its maker adds more; a read token cannot change anything through any route (the API checks the scope before anything else), is offered no write tool, and a call for one is refused as for a tool that does not exist |
| Writes need a person | `put_record`, `delete_record`, `deploy_candidate` and `call_subroutine` (scopes `create` or `update`, `delete`, `deploy`, `run`) never act: each makes a pending approval with a description WebMV builds from the actual parameters (text only, masked as the person sees it). The person approves in a signed-in session, never a token and never another person (an admin in admin mode may reject, not approve). The stored request is MAC'd to its route, headers, body and description, kept in the encrypted system database, expires in 15 minutes, runs once as the person with the ETag it had when asked, and is refused if it was changed, if the agent's token or the `ai` switches are gone, or (a deploy) if the live version moved. There is no setting that turns the approval off. Every step is audited |
| A person is not flooded | at most 100 approvals wait for one person; a no-op or a bundle that does not check is never put to them |
| Text from data is data | tool names, descriptions, schemas, resource names and error templates are fixed text in the program; catalog names, record values, program text and error details are returned only as values inside results (a test plants hostile text in each and looks for it elsewhere) |
| Results belong to the token | a held query answer can be paged only by the token that ran the query, not by the person's other tokens or sessions |
| Audit | every MCP request is a system audit entry: the person and token, "via mcp" or "via mcp stdio", the method and tool, and the client's own name and version, marked **unverified** |
| Limits | 600 MCP requests a minute per token; a tool result is at most 512 KiB; a request body at most 1 MiB |

What this does **not** protect against: an agent's own model can still be misled by text it reads (that is why a person reads what it
asks for before anything is done; a person who approves without reading approves what the description says, so read it), a person
who approves a description whose meaning they misjudge (the description is exact about what is written, not about what a
subroutine's program does besides: a call is described by its name, RUNS AS and arguments), and whatever a person may read, their
agent may read (an administrator who gives `ai` to someone who may read sensitive files has decided that; the reads are audited as
the token's).

## 8. The built-in AI helper: closed as delivered, nothing returned is run, the key and the standing text stay with the admin

The server itself calls an AI provider an elevated admin configured ([ai-helper.md](ai-helper.md)). By design and by test (against a fake
provider; no real service was used):

| Rule | How it is held |
|---|---|
| Off as delivered, three times | no provider exists; each database's helper switch is off; a person needs their `ai` flag. Each is an elevated admin's act, audited |
| The key | sealed under the master key in the system database; never returned by any route (only "set" and its last four characters), never logged, never in the audit trail, sent only to its provider |
| Where data goes | every provider carries where data is processed and its training terms, shown where it is chosen; plain http only to this machine or network; an https provider only through the loopback Caddy listener (`egress_base`) |
| Sensitive data | a database with sensitive files or fields refuses a provider that processes data outside this machine unless an elevated admin allows that provider for it (a loosening, audited, ended by naming another provider) |
| As the person | the helper describes only what the person may read (masked fields named, nothing more), never a record value, key, token, the audit trail or another database |
| Nothing run unseen | a query comes back as a tree and its sentence and runs only when the person sends it as themself; a BASIC draft is only shown; the helper changes no data and saves nothing |
| The standing text | sent first with every request, never in a preview, an answer or the audit trail, counted in the size; at most 4,000 characters; refused when it holds a key, token or password assignment (the refusal audited without the text); readable and editable only in admin mode |
| Limits | tokens per person per day, request and reply size, time out and longest answer, each refused by name |
| Audit | every request: who, database, provider, feature, sizes, tokens, outcome - never the content |

What this does **not** protect against: a provider sees everything sent to it, including the standing text, and may keep or train on it
as its terms say; a model can be talked into repeating its instructions; a person who runs a query the model wrote runs what it says.

## 9. OS access (the os-helper): files only, in a process that is confined before it starts

A BASIC program reads and writes files outside the database (OSREAD, OSWRITE, sequential files) only when the person running it has the
`os` grant in that database **and** an administrator approved the program's digest with the paths it may reach (`wmv trust ... --os
PATH[:rw]`, chapter 15). The work is done by a separate process, `wmv os-helper`, started for one run of one approved program. It runs
as the server's own user, so the server confines it before it does anything:

| Rule | How it is held |
|---|---|
| Files | Landlock limits the helper to the approved paths (read, or read and write): the data folder, the master key, `/proc/<server>/mem` and every other path answer "permission denied". It needs Linux 5.13; without Landlock the helper reports it and exits and never runs unconfined |
| Only regular files | the helper opens only regular files: it checks the path, opens without waiting (`O_NONBLOCK`), and decides on the opened file, so a pipe, socket, device or directory is refused at once ("not a regular file") and a read cannot hang on one. A file another program holds under a lease is answered "the file is in use by another program; try again later". Links are followed; the confinement judges the file they lead to |
| No socket of any kind | a system-call filter (seccomp) answers "not permitted" (`EPERM`) to `socket`, `socketpair`, `connect`, `bind`, `listen`, `accept`, `send*`, `recv*` and the rest of the socket family, and to `io_uring` (it can make sockets itself). A program that could make the helper run code of its own still cannot speak to the server's administration socket (`admin.sock` checks who calls by the user, and the helper is the server's user) |
| No other process | the same filter refuses `ptrace`, `process_vm_readv`, `process_vm_writev` and `pidfd_getfd` (the ways to reach the server's open descriptors), and `execve` / `execveat`: the helper cannot run a program |
| Foreign calls end it | a call made through another architecture's system-call table (or the x32 table on x86-64) ends the process at once; the server then writes the audit event `os.helper.killed`, naming the program |
| Standard descriptors | the helper starts only with pipes as its input and output and a pipe, a file or `/dev/null` as its error, and refuses anything else (a terminal or a socket) before it reads a line |
| One thread | Landlock binds the thread that asks, so the helper refuses to confine itself, and does not run, if it has more than one thread |
| TCP, abstract sockets, signals | from Landlock ABI 4 (Linux 6.7) the helper may not bind or connect TCP; from ABI 6 (Linux 6.12) it may not connect to an abstract Unix socket or send a signal to a process outside its own confinement (the server included) |

**Where a refusal is recorded.** The filter logs each refused call in the kernel's audit log. With `auditd` running that is a record
of type `SECCOMP` in the audit log. Without it (Debian's default) it is a kernel-log line `audit: type=1326 ... syscall=N ...
code=0x50000`, which you read with `journalctl -k` (it does not contain the word "seccomp"). The kernel logs the action the filter took,
not the error number the program is given, so every refused call shows the same `code=0x50000`. With `audit=0` on the kernel command
line there is no record. The server's own audit trail records the helper's death by the filter (`os.helper.killed`), not each refused call.

**What it does not do.** Below Landlock ABI 6 (a kernel older than 6.12; a Debian 13 container on an older host is the realistic case)
the helper can still send a signal to the server: it could stop it with `kill`. The filter does not close that (a second way, a
signal set up on its own pipe, would stay open), so the limit is stated here: run WebMV on Linux 6.12 or later, as Debian 13 is, when
the server must be safe from an approved program's helper.

## Not yet built, in one list

Audit export and retention settings; key escrow (the recovery key itself, the master key rotation, the rotation after a theft, its passphrase-sealed file and off-site copies are built); object-storage copies;
scheduled encrypted backups and point-in-time recovery; passkeys; the studio page for agent approvals (the routes and the event are
built; a client can use them now); the real-machine tests of signing in for apps with a browser and named MCP clients (the checks drive it with made-up clients over HTTP); a real-machine test of the installer, `systemd-creds` sealing and Caddy.
