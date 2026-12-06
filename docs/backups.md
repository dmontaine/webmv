Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Backups

WebMV backs up every database every night, checks each backup before it counts it, and keeps what it needs and no more. Nothing is
set up: backups are **on as delivered**, a backup protects and opens nothing. This page covers making one, the nightly run, how long
they are kept, how to tell a good one from a bad one, and the one switch that makes backups easier to restore and less private.

Putting a backup back is [Restoring](#restoring-to-a-backup-or-to-a-moment) below: prepare a copy, look at what it holds and what
it would lose, then swap it in.

Every week WebMV also proves the backups can be put back: [Restore drills](#restore-drills-and-health) below.

What saves an installation when the machine is gone is [the recovery key](#the-recovery-key-and-the-recovery-kit) below: print it
once, keep the paper away from the server, prove it is right, and a new machine can be brought back from the backups.

Two more protections are described below: [the passphrase-sealed kit file](#the-passphrase-sealed-kit-file) (the stricter end of the
kit, for regulated installations) and [off-site copies](#off-site-copies) (off as delivered), and [changing the master
key](#changing-the-master-key) (`wmv key status`, `wmv key rotate`). **Not yet built:** copies to object storage and the
after-theft rotation (`wmv key rotate --after-theft`, `wmv key rekey`).

## What a backup is

A folder `backups/NAME/STAMP/` in the data directory. `STAMP` is the time it was made, in UTC, as `YYYYMMDD-HHMMSS`. It holds the
database as it stood at **one moment**, whatever was being written while it was copied:

| File | What it is |
|---|---|
| `NAME.wmv` | the data file (SQLite's online backup of that moment; still encrypted) |
| `NAME.audit` | the audit trail at the same moment (still encrypted) |
| `NAME.wal-archive` | the **segment** of the transaction archive since the previous backup (the first backup holds the whole archive) |
| `NAME.key` | the database's key, wrapped by the installation's master key, exactly as it is beside the database |
| `MANIFEST` | what the backup is: the database and its id, the stamp, the archive position and the chain hash at it, the audit count and head, the record count, the generations of the keys, every file's size and SHA-256, and a MAC over all of it |
| `SHA256SUMS` | the sums of the files, for `sha256sum -c SHA256SUMS` without any key |
| `KEY` | only in an **open** backup (below): the database key and the field root, in the clear |

The folder is made in `STAMP.partial/` and given its name only when it is whole **and verified**. A backup that fails leaves nothing
behind, only its reason (`wmv backup status`). Once verified the files are read-only (0400, in a 0500 folder). The system database is
backed up last in every run, so its backup knows the others' audit entries. A backup is **verified** only when its manifest is there,
its MAC holds, and the folder's name is the manifest's stamp - renaming a folder to a newer stamp makes it unverified.

A file inside a backup is never opened as a database: every command refuses it, naming `wmv backup restore`.

## Commands

```
wmv backup now DB... | --all [--format json|text]     make backups (--all: every database, the system one last)
wmv backup list [--db DB] [--format json|text]        newest first: state, time, archive position, records, sealed or open
wmv backup verify DB [STAMP]                          check them the way a restore will open them
wmv backup prune [DB...] [--keep-days N --keep-min M] [--dry-run [--as-of TIME]] [--open | --retired]
wmv backup schedule [--format json|text]              when the nightly run is, and its rules
wmv backup status [--format json|text]                what needs attention, each with its remedy
wmv backup security [sealed|open]                     see, or set, how backups are protected
wmv backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME] [--from DIR]
                                                       prepare a restore: a checked copy beside the live database
wmv backup swap DB RESTORE_ID [--yes] [--exactly]     put the prepared copy in place of the live database
wmv backup drill DB... | --all [--format json|text]   prove the backups can be put back (weekly as well; it only reads)
wmv backup kit [--out FILE | --verify [--mark-kept]]  the recovery key: show it, write it, prove it is kept
wmv key restore --recovery-key-stdin                  the same machine, its master key lost
wmv install --restore DIR --recovery-key-stdin        a new machine, from the backups in DIR
```

The same work through the API, for an administrator in admin mode: `POST /api/v1/system/backups` (`{"databases": ["main"]}` or
`{"all": true}`), `GET /api/v1/system/backups?db=NAME` and `GET /api/v1/system/backups/status`. A new database made with
`wmv db create` gets its first backup at once.

`backup verify` answers with its exit status: **0** every backup checked is good; **1** one was checked and is wrong - its folder is
renamed `FAILED-STAMP`, never counted and never used (it ages out with the days; it gets its name back if it verifies later); **2** one
could not be checked (a file cannot be read, the master key is not there) - nothing is renamed.

How it is checked: the backup's **own** `NAME.key` is opened with the master key, the copy is opened read-only without making any file
beside it, SQLCipher's page check and SQLite's integrity check run, `audit verify` runs on the copy, the record count and the archive
position are compared with the manifest, every file is hashed as read back from disk, and the folder must hold exactly the files the
manifest lists.

## The nightly run

At **03:30** in the server's time zone (02:30 falls in the gap or the repeat on the days clocks change in the United States and Europe;
03:30 does not) every database is backed up, and **only after a database's backup has verified** is it pruned. A server that was off at
night backs up when it starts - **once**, never a burst (the missed-run rule `run once`). `wmv backup schedule` shows the next run
with its offset. The settings (`wmv settings show`):

| Setting | Delivered | |
|---|---|---|
| `backup_enabled` | `true` | the nightly run |
| `backup_drill_enabled` | `true` | the weekly restore drill (below) |
| `backup_time` | `03:30` | `HH:MM`, the server's time zone |
| `backup_keep_days` | `14` | |
| `backup_keep_min` | `3` | at least this many **verified** backups of each database are kept; 1 or more (0 is refused) |
| `backup_scope` | `all` | or database names separated by commas (the system database is always included) |
| `backup_security` | `sealed` | see below |

**Retention**: a backup is removed when it is older than `backup_keep_days` and more than `backup_keep_min` verified ones are newer.
Prune runs only after a backup of that database was made and verified in the same run, so a run of failed nights removes nothing;
it never removes a backup that a restore, a drill or an off-site copy is using; `FAILED-` copies and copies that need an earlier
recovery kit are never counted and age out with the days. `wmv backup prune --keep-days N --keep-min M` is a one-run override;
`--dry-run --as-of 2027-01-01T00:00:00Z` shows what a run at that time would remove, and changes nothing.

The **live transaction archive** is cut, by prune and nowhere else, only up to the position of the *oldest backup that is kept*, so
every backup that is kept can still be taken forward with the segments and the live archive.

Free space is checked first: a backup needs its files and a **fixed margin of 32 MiB** (the reserve a later release will make
configurable); a refusal writes nothing, says the bytes needed and free, and leaves the live database as it was.

## Restoring to a backup or to a moment

A restore is two steps, so that nothing is replaced until you have seen what it holds.

**1. Prepare** - `wmv backup restore DB MODE`, with exactly one mode (none or two is exit 2):

| Mode | Restores to |
|---|---|
| `--latest` | everything the backups and the live archive hold (the newest backup's own position when the live archive is gone) |
| `--to TIME` | the moment: RFC 3339 with an offset (`2026-11-26T03:30:00Z`, `...+01:00`), or a **local time** in the database's `time_zone` (`2026-11-26 03:30`, `2026-11-26T03:30:15`). A local time that happens twice or not at all when the clocks change is refused (`restore.time_ambiguous`) and asks for an offset. A time before the oldest usable backup, or in the future, is refused (`restore.time_range`) |
| `--before N` | just before transaction N: N is the archive position `last_transaction` and `backup list` show |
| `--backup STAMP` | that backup alone, no frames after it; a `FAILED-` or `needs kit` backup is refused |

The base backup and the frames after it on the database's line are replayed into a **new copy beside the live files**
(`DATA/NAME.prepared/`, one per database; a second prepare replaces the first and says so), the erasure ledger step runs (a no-op
until privacy exists), the copy is opened and checked, and the answer says what it holds: the backup used, the instant restored to
in UTC and in the database's zone, the records, the `last_transaction` replayed, `lost_after` (how many transactions the live
database has after that point), the `restore_id` and its `expires_at` - **24 hours**, after which the copy is removed. Free space is
checked first. The frames come from the base backup's own segment, the later backups' segments and the live archive; each must start
at the chain hash the last ended on, or the restore is refused naming the missing range (`restore.gap`). A backup made under another
master key is refused naming its id (`restore.master_key`). Nothing of the live database is touched.

**2. Swap** - `wmv backup swap DB RESTORE_ID`. At a terminal it shows what the swap loses and waits for the word `swap` to be typed;
in a script give `--yes`. The database is paused, `lost_after` is counted again against the live position, and:

- the old **data file and archive are kept** in `DATA/NAME.before-restore-STAMP/` (with a copy of the key file; folder 0500, files
  0400) - WebMV never removes it, and it is never taken for a database;
- the live **audit trail stays** and gains one entry - who, the restore id, the backup, the position and time restored to, the
  position and chain hash of the abandoned tail and where it is kept - which `audit verify` reads as a fork, not a break;
- every **sequence** is raised to the live value, so a number is never given twice (`--exactly` leaves them as restored);
- the database is on a **new line** (the highest it ever had, plus one), and a verified backup of the new line is taken at once;
  backups of the abandoned line are listed `abandoned`, kept by their days and never counted or used;
- it **starts quiet**: its jobs are paused (a run that comes due is skipped, never run later) and its AI, API and helper switches are
  off, with a `restored_quiet` health entry. Turn each back on when you have looked at it (`wmv db api NAME on`, `wmv db ai NAME on`,
  `wmv settings set jobs_paused false --db NAME`).

The swap is journaled (`NAME.swap.intent`): a crash leaves the old database or the new one, never a mix, and the next start finishes
or undoes it and says so in the audit. It works while the server runs - requests that arrive meanwhile wait, and the next request
opens the restored database.

**A copy of its own**: `--as NAME` makes an ordinary database NAME from the same work (never expires, same `db_id`, a new key file for
the same database key, a **new audit journal** whose first entry names the source, its first backup, a quiet start). `--from DIR`
(command line only) takes the backups from another folder (`DIR/NAME/STAMP/`) and needs `--as`: an **open** backup restores on any
machine; a sealed one is refused, naming its master key's id. A restore into a name that another restore, backup, verification or
prune is working on answers busy (`backup.busy`, `409`) and makes nothing; and the server removes a half-made or expired copy only
when no restore holds that name.

**The API** (an administrator in admin mode; never a token, never an agent): `POST /api/v1/system/restores` with `{"db": "main"}` and
one of `"to"`, `"before"`, `"latest": true`, `"backup"` (and `"as"`) answers `201`; `POST /api/v1/system/restores/{id}/swap` with
`{"db": "main", "exactly": false}` answers `200`. An unknown member (a path above all) is `400`. An expired id is `410
restore.expired`, a replaced one `410 restore.replaced`, an unknown one `404 restore.not_found`. `GET /api/v1/system/backups/status`
shows each database's `line`, its `prepared` copy and its `before_restore` folders.

**The system database** holds the people, the tokens and the grants, so it is prepared and swapped **from the machine only**: the API
refuses it (`403 permission.denied`, reason `machine`), `--as`, `--from`, `--yes` and `--exactly` are refused for it, and the swap is
confirmed only by typing the word at a terminal, with the server stopped (it is the server's own database). Its prepare answers a
`security_difference`: the people, grants and tokens that would return, the settings that would loosen, and how many of the live
system's tighter values are kept. The swap keeps what is tighter in the live system - a token revoked or a person locked there stays
so, the live passwords, second factors, lock-outs and replay steps stay, a setting the restore would loosen keeps its live value -
and only what is not in the live system comes back.

Exit status: **0** done; **1** refused (unknown database, stamp or restore id, a time that is ambiguous or out of range, a gap, another
master key, `--as` an existing name, no word typed or no `--yes`, busy, no space); **2** not a command (no mode or two, a malformed
time, name or stamp, a retired form: `wmv restore ...` and `backup restore DB --swap` are exit 2 naming the new forms).

## Restore drills and health

A backup you have never put back is a hope. Every **Sunday at 04:30** (the server's time zone, after the nightly backup; a server
that was off then drills when it starts, once) WebMV runs a **drill** of every database in `backup_scope`, the system database
always; `wmv backup drill DB... | --all` runs one now (`--all` is every database, the system one last). A drill:

1. takes the **newest verified backup** of the database and the frames of the archive since it, and replays them into a scratch
   folder `backups/.drill-ID/` (owner only, inside the data directory, never in `/tmp`) - the real path of a restore, with the
   backup's **own** key file opened by the master key;
2. compares the **number of records** of that copy with the live database **at the same position** (the position is pinned
   once, at the start: a database that is being written to is compared at that moment, not at the end);
3. **re-checks every backup kept** on the database's line: the manifest's MAC and the SHA-256 of every file, nothing opened. A
   backup whose sums no longer hold - decay in an older one, say - fails the drill and is named in `damaged`.

A drill **only reads**. It never renames or changes a backup (`wmv backup verify DB` is what makes a damaged copy `FAILED-`),
never opens the drilled database as a database (no jobs, no events), writes nothing in its audit trail, and removes its scratch
folder whether it succeeded or not (and a start removes one a killed process left). It is one entry in the **system** audit trail
(`backup.drill_ok`, `backup.drill_failed` or `backup.drill_skipped`). There is no API route and no MCP tool for a drill: only the
command line, or the schedule.

The answer is `{"items": [...], "next": null}`, one item per database in the order asked:

| Member | |
|---|---|
| `db`, `stamp` | the database, and the backup the replay started from (`null` when there is none) |
| `state` | `ok`, `failed` or `skipped` |
| `at` | when the drill ended |
| `position`, `frames` | the live position it was pinned to, and the frames replayed after the backup's own |
| `records`, `live_records` | records in the replayed copy, and in the live database at that position - equal for `ok` |
| `rechecked`, `damaged` | backups whose sums and MAC were checked again, and the stamps of those that did not hold |
| `detail` | what was wrong, naming the file or the counts (`main.wmv: sha256 differs from SHA256SUMS`, `records 12 against 13`); `null` for `ok` |

In text each database is one line: `main`, `ok`, `backup STAMP, N records at position P` - or the detail. Exit status: **0** every
drill is `ok`; **1** a drill `failed` (damage, a different count, no verified backup), the database is unknown, or its lock is held
by a backup, a verification or a prune (try again when it has ended); **2** not a command (no name and no `--all`, a malformed
name, any other option: a drill always takes the newest verified backup) - or, when nothing failed, a drill was **skipped**: it
was short of space for the scratch copy, so nothing was checked (it is no verdict). The test hook `WMV_BACKUP_FREE_BYTES`
lowers the free space a backup or a drill sees.

**Health.** `wmv backup status` (and `GET /api/v1/system/backups/status`) shows each database's `last_drill` - `at`, `ok`,
`stamp`, `position`, `records`, `detail`, `null` until one has run - and the newest of them at the top; the schedule (`wmv backup
schedule`) gains a `drill` part: `enabled`, `day` (`sunday`), `time` (`04:30`), `time_zone`, `next_at` and `missed` (`run once`).
The health entries each carry their remedy:

| Entry | When | Ends |
|---|---|---|
| `drill_failed` | the last drill of the database failed (the detail names the backup and the cause) | the next drill of it that is `ok` |
| `drill_skipped` | the last drill was skipped for space (the bytes needed and free) | the next drill that runs |
| `drill_disabled` | `backup_drill_enabled` is false | the setting is true again |
| `kit` | no recovery key made for this installation, or made and not proven kept ([the recovery key](#the-recovery-key-and-the-recovery-kit)) | `wmv backup kit --verify --mark-kept` is accepted |
| `kit_yearly` | the key was last proven kept a year ago or more | the next `--verify --mark-kept` |

**A failed drill holds prune.** A damaged backup still counts toward `backup_keep_min`, so a prune could go on to remove the older
good ones. While a failed drill stands for a database, **prune removes none of its backups** - the scheduled prune and
`wmv backup prune` alike; `--dry-run` lists what the rule would remove as kept, with the reason `drill_failed`. The hold ends only with
the next `ok` drill of the database: run `wmv backup verify DB` (it makes the damaged copy `FAILED-`; `FAILED-` copies
are never counted), then `wmv backup drill DB`.

The weekly day and time, and what is checked, are fixed: nothing to tune. Switch the weekly drill off with `wmv settings set
backup_drill_enabled false` (a standing health entry says so); `WebMV backup drill` still works.

## The recovery key and the recovery kit

Every backup is sealed with the machine's **master key**, and the master key lives only on the machine (sealed to it by
`systemd-creds` when WebMV is installed). If the machine is lost, the backups are lost with it - unless the master key was written
down - or if a way to open it was. The **recovery key** is that way, and it is short: 25 characters in 5 groups of 5 (like a Windows
product key), written on paper as `WMV-K2-` and the 25 characters, 36 in all. It is a random secret, not the master key itself; it
**opens** the master key through a small **lock** that every backup carries (its manifest holds it, 134 bytes, and so does
`DATA/recovery.lock`). The last two of the 25 characters check the rest, so a mistake in copying is found and the group it is in is
named. The **recovery kit** is that line with a few words about what it is for, to print or to write to a file. WebMV makes the secret
by itself at the first sealed backup (or the first `wmv backup kit`) and keeps it sealed in the system database, so the kit can be
printed again at any time; the same paper opens every backup, the old ones and the new ones.

**The tighter alternative is no kit**, and then losing the server loses the data. That is a real choice for a server with nothing
precious on it; a note stands in `wmv backup status` as health `kit` until you have made the paper and proved it, and it blocks nothing.

### What to do

```
sudo wmv backup kit                                  show it on the terminal (it needs a terminal: a key is not data)
wmv backup kit --out /media/stick/wmv-kit.txt       or write it to a NEW file (mode 0600), away from the data
wmv backup kit --verify --mark-kept                  type it back from the paper: yes, and the note is gone
```

1. **Make it.** On the terminal the key is shown on its own screen and waits for Enter; copy it to paper (or print the file). It is
   never printed to a pipe or as JSON. `--out FILE` makes the file exclusively - never over a file or a link, never inside the data
   directory or the backups, mode 0600 from the start - and says `written` with the kit's id (`--format json`: `state`, `out`,
   `kit_id`, `kit_no`, `master_id`, `generation`, `made_at`; the key is never in an answer). The kit says `Kit id: XXXXXXXX  kit N` - the
   id is a short check value that names the kit (not the key), and the number counts the secrets this installation has had. A
   terminal, a `sudo` I/O log, `script`, tmux or screen can keep a copy of what was shown: clear the scrollback.
2. **Keep it.** Away from the server and from its backups: anyone holding the paper and a backup reads **everything, encrypted fields
   included**. Each holder alone can do little: the key alone opens nothing (it needs a backup's lock); a backup alone shows only names,
   sizes and times (it needs the key); both together open everything. The key is 115 bits of randomness and the lock makes every guess
   cost a second of work and 64 MiB of memory, so a stolen backup does not give the key up. If the paper is stolen, the data can be read
   by whoever also has a backup.
3. **Prove it.** `wmv backup kit --verify --mark-kept` asks for the key - one line on standard input, or at a terminal **one group at
   a time, shown as you type it** on the terminal's own second screen (so you can check the paper as you go; the screen is cleared
   when you finish, and when you press Ctrl-C). Each group is checked for its shape as you enter it; the arithmetic check runs when the
   fifth is in, and a wrong group is named (`group 3 of 5 does not check`) and only that group is asked again; two characters swapped,
   or two mistakes, ask for all five. It then says whether the key opens this installation's master key. Only with the key typed in
   that very run does `--mark-kept` record it as kept (`--mark-kept` alone is refused). Typing from the paper proves the paper; pasting
   from the file proves less. A yearly entry, `kit_yearly`, asks you to prove it again 365 days after. (The passphrase of a sealed kit
   file stays hidden as you type it, and is asked twice.)
4. **Say nothing of it anywhere else.** The key is never an option, an argument or an environment variable (`--recovery-key X` is an
   unknown option, and the value is not echoed: if you typed it, it is in your shell's history - treat it as exposed). There is no API
   route, no studio page and no agent tool for it.

`--verify`'s answer (`--format json`) is `ok`, `kit_id` (the typed paper's, when it is this installation's, else `null`),
`installation_kit_id`, `master_id`, `reason` (`null`, `form` for what is not a key's shape, `group` with its number, `checksum` for two
characters swapped or two mistakes, or `other_key` for a good key of another installation - only this installation's kit id is named,
because another one's cannot be worked out without its salt), `group`, `marked` and `kept_at`. Exit 0 yes, 1 no. What is accepted when
typed: any case; spaces or `-` between groups or none; the `WMV-K2-` optional (a kit printed before the rename, with `TFMD-K2-`, is still accepted); `I` and `L` read as `1`, `O` as `0`; `U` is refused; a
line longer than 256 bytes is refused (copy the one line, not the whole kit). `wmv backup verify` also opens each backup's own lock
with the secret WebMV keeps and says in the audit how many opened ("your kit opens this backup"), with no paper needed.

### A new machine

Install the same WebMV or a newer one, carry the backups folder (`backups/` from the old machine, or a copy: it holds `NAME/STAMP/`
folders), and give the key:

```
sudo wmv install db.example.com --restore /media/stick/backups --recovery-key-stdin     (the real install; type the key)
wmv install --restore DIR --recovery-key-stdin --data-dir D --key-file F                (the development form: no root)
```

The key opens the lock of each chosen backup and gives the master key, which becomes the machine's master key (sealed by
`systemd-creds`; in the development form, the key file `F`) and every database in DIR comes back: **the newest verified backup on the
highest line of each**, with the frames of the later backups, the system database first (the people, the grants, the tokens). Nothing is
written until every chosen backup's lock has been opened and every backup checked under the master key it gave (its own key file
opened, its manifest, sums and files re-verified): a mistyped or wrong key, a lock that was changed, a backup that carries no lock, or
a database whose backups are of another installation, refuses **the whole restore** naming the backup, and leaves nothing. The work is staged in
`D/.install-restore.partial/` and renamed into place with the key file **last**; a run that is stopped leaves a folder the next run
removes. `D` must hold no database and `F` must not exist. A folder with no backup of the system database gets a new, empty one (the
answer says so). Each restored database keeps the **audit trail of its backup**, with the restore's own entry added at the end, so `wmv audit verify --db NAME` on the new machine checks the whole history. The restored databases **start quiet** - jobs paused, the AI, API and helper switches off - and `wmv backup status`
lists what to turn on (`restored_quiet`). The new machine also gets `DATA/recovery.lock`, so `wmv key restore` works there. The answer
(`--format json`): `state` `restored`, `kit_id`, `kit_no`, `master_id`, `key_file`, `databases` (`db`, `stamp`, `line`,
`archive_position`, `records`), `quiet`. The audit entry `backup.install_restored` is in the system audit. When the folder holds no
backup of the system database, the new system database is given the secret from what you typed and the lock's header, so the same
paper goes on working.

### The same machine, its key lost

```
sudo wmv key restore --recovery-key-stdin
```

The typed key opens `DATA/recovery.lock` (or, when that file is gone, the lock of the newest backup under `DATA/backups`), and the master
key it gives must open this installation's own `system` key file before anything is written (a key of another installation is
refused, naming this installation's kit id). Installed, the sealed credential `/etc/credstore.encrypted/wmv.master` is replaced when it is missing, cannot be opened
(a TPM reset) or does not open the system database - never when it does - and the service is told to restart; the development form writes
the key file `F` the same way. A file that was replaced is **kept** as `F.replaced-STAMP` (0600) and the answer names it; the answer also
lists every database whose key file this key does not open.

### An old backup

Any backup made under the key restores with it on any machine: `wmv install --restore` takes the newest of each database; the stages
before ([restoring](#restoring-to-a-backup-or-to-a-moment)) take any moment from the backups a machine holds.

### What it records

The system audit holds `backup.recovery_made` (the kit id and number, when the secret was made), `backup.kit_made` (the kit id, its
number, and `terminal` or `file`), `backup.kit_verified` (the typed paper's kit id and whether it was right: a wrong key leaves a trace,
a mistyped line does not), `backup.kit_kept`, `backup.key_restored` and `backup.install_restored` - never a key, a group or a hash of
one. The system database holds the secret itself only **sealed** (under a key made from the system database's own keys), the kit's
numbers, and the state ("made", "kept") per kit id; so the same paper stays kept when the master key changes, and a later making never
undoes `kept`. While backups are open and no sealed backup is held there is no `kit` entry (the kit protects nothing those backups do
not already give); it returns with the first sealed one. A backup made before this installation had a recovery secret carries no lock,
and `wmv install --restore` refuses it by name.

## Open backups, for learning and hobbies

Sealed backups (as delivered) can be restored only with the installation's master key. Open backups hold the database's key in the
clear in a `KEY` file beside the manifest, so a copy restores on any machine that has WebMV, with nothing else. The data files on the
server stay encrypted. This is a loosening, so it can be set **only at the machine's terminal**:

```
$ wmv backup security open
With open backups, anyone who gets a copy of a backup can read everything in it, encrypted fields included. Keep backups where only
you can reach them. The tighter alternative, sealed backups, needs the recovery kit to restore on another machine.
Type open to turn on open backups, anything else to leave them sealed: open
```

It is refused through the API, the studio, an agent, `wmv settings set` and `wmv settings apply`. While it is on, every open backup is
listed as `open`, `wmv backup status` carries a health entry, and the change is in the audit trail. `wmv backup security sealed` makes
the next backups sealed again; the open ones already made stay readable by anyone who has a copy until they age out, and
`wmv backup prune --open` removes them early (once a sealed verified backup stands in for them).

## The passphrase-sealed kit file

`wmv backup kit --out FILE --passphrase` writes the same kit as a **sealed file**: its key line and text are encrypted under a
passphrase (Argon2id, then XChaCha20-Poly1305; the file starts with the eight bytes `TFMD-KF1`, a historical identifier kept so that existing key files stay readable). Nothing of the key, the passphrase or
the machine's name is readable in it. The passphrase is never an option, an argument or an environment variable: at a terminal you are
asked twice (nothing is shown); from a pipe it is the first line of standard input. It needs at least 15 characters (no other rule) and at most
256 bytes; it is read as UTF-8 and normalised (NFC), so the same words typed on another keyboard open the same file. The sealed file is
written exactly as the plain kit file is (a new file, mode 0600, never inside the data directory or the backups) and read back before
it counts as written.

Three commands read it, with `--kit-file FILE` instead of `--recovery-key-stdin`: `wmv backup kit --verify --kit-file FILE`,
`wmv install --restore DIR --kit-file FILE` (a new machine) and `wmv key restore --kit-file FILE`. The passphrase is asked once (no retry
loop: a wrong one ends the run); a wrong passphrase and a damaged file give the one same sentence, and a wrong passphrase leaves a trace in
the audit. Opening a file costs 256 MiB of memory for about a second: on a small machine stop the service first.

**A passphrase lost is a kit lost.** There is no way to open the file without it and no way back to plain text.

### How the kit must be proven kept: four levels

The system setting `backup_kit_proof` says how much you are asked to prove, loosest to tightest: `open`, `stick`, `passphrase`, `paper`.
It is delivered at `stick`, for convenience; the greater levels are for you to choose after installation.

- **`open`.** The backups are open (`backup_security open`): each carries its own key, so no kit is needed and there is no `kit` entry.
  Whoever has a backup reads its database. Setting it asks exactly what `wmv backup security open` asks (the warning and the typed word
  `open`, at the machine's terminal) and sets `backup_security open`; going up sets it back to `sealed`. The two settings never disagree:
  `wmv backup security open` sets this level, `sealed` sets it to `stick`.
- **`stick` (delivered).** Backups are sealed, and the kit may be kept on **any storage off this machine**: a USB stick or other removable
  drive, a network share, a cloud drive mounted as a folder. `wmv backup kit --out FILE` is allowed on a file system that cannot keep a
  file's mode or owner (vfat, exFAT, a network or cloud mount) and inside the off-site folder, never inside the data or the backups. The
  answer says in one line that whoever can read that storage and also holds the backups can read every backup. There is no standing `kit`
  entry, and `wmv backup status` shows only a quiet line (`recovery kit: level stick, ...`). **Backups are sealed, so if this machine
  is lost and no kit was made, those backups can never be read: WebMV cannot get them back.** The tighter alternative is the next level up.
- **`passphrase`.** The health entry `kit` stands until the kit is proven kept: by the key typed back from the paper, or by
  `wmv backup kit --verify --mark-kept --kit-file FILE` with the passphrase typed at a terminal (never piped) and FILE on another disk
  than the data and the backups (not a RAM disk or an overlay). The proof is recorded as `paper` or `sealed_file`; `kit_yearly` asks again.
  `--out` keeps the strict rules (mode 0600, never in the off-site folder).
- **`paper` (the tightest).** Only the key typed from the paper proves it; `--mark-kept --kit-file` is refused (exit 2) naming the level and
  the setting.

A change takes effect at once. Raising it re-reads what was proven: a kit kept only by a sealed file does not count at `paper`, and the
entry stands again. Lowering it asks you to read one plain sentence naming the tighter level, and is audited like every setting.

## Off-site copies

Off as delivered. A backup that sits on the same disk as the data is lost with it, so `wmv backup status` carries the entry
`same_disk` until copies go to a folder on another disk (a mounted share is another disk; a RAM disk is not).

1. `sudo wmv backup offsite init FOLDER` makes an **empty** folder ready: it writes the marker `TFMD-OFFSITE` (a historical identifier kept so that existing off-site folders stay readable; so a disk that is not
   mounted is told from one that is), records its id here and, installed, lets the service write there and restarts it. With a
   `--data-dir` that is not the installed one (a trial) it needs no root and touches nothing of the machine. Backups that are `open` ask for
   the word `open` first: anyone who reaches the folder reads everything in them.
2. `wmv settings set backup_offsite_folder FOLDER` turns it on. At the kit levels `passphrase` and `paper` it is refused until the
   recovery key is proven kept (a copy that leaves the machine is of no use on a new machine without it):
   `wmv backup kit --verify --mark-kept`. At the levels `open` and `stick` (the delivered one) nothing is asked.
3. From then on every verified backup is copied into `FOLDER/NAME/STAMP/` **in the same run** (`wmv backup now`, the nightly run):
   made in `STAMP.partial`, every file created exclusively with no link followed, fsynced, read back and compared, then renamed. A
   copy that fails keeps the local backup, is a health entry (`offsite_copy_failed`, with its reason) and makes the command exit 1.
   `wmv backup offsite now [DB...]` is the catch-up; `wmv backup offsite verify [DB...]` re-checks every copy (it only reads).

The system keeps a **ledger** of the copies it made. Retention (the local `backup_keep_days` and `backup_keep_min` rule, applied only
after tonight's copy is there and never while a drill failure stands) and "present" look only at the ledger; anything else in the folder is
`foreign` and is never counted, removed or restored from. A folder whose marker is gone is "not mounted": nothing is written, the entry
`offsite_missing` stands and the commands say so. A mounted folder is not safe from whoever takes over the server, and a read-back proves
the folder, not the far side of a cloud sync. The folder's names, sizes and times are readable by whoever reaches it, and with open
backups everything is.

## The line, the generations, `needs kit`

The manifest names the **line** of the database (0 until its first restore swap, then raised by every swap; kept in `NAME.line`
beside the database), its parent line and the position it left it at, the generations of the master key, the database key
and the field root, and short check values of the master key and the database key (never the keys). A backup made under an earlier
recovery kit that this installation no longer holds is `needs kit N` (N is the kit's number): only its `SHA256SUMS` can be checked,
it is never `FAILED-`, never counted, and ages out with the days. A routine rotation of the master key keeps the kit, so after one
nothing is in that state; `wmv key rotate --new-kit` makes a new kit and the backups made before it then need the old paper.
`wmv key rotate --after-theft` always makes a new kit, so every backup made before it is `needs kit N` and needs the OLD paper to
restore. For example, after an after-theft `wmv backup list` shows:

```
main	20261201-141047	verified	2026-12-01T14:10:47Z	position 2	0 records	sealed
main	20261201-141043	needs kit 1	2026-12-01T14:10:43Z	position 0	0 records	sealed
```

Backups of an old **database key** are a different case. After `wmv key rekey DB` (and after an after-theft, for the backups of a
database made before its new key) a backup that the kit you hold still opens stays `verified`, but it is **retired**: its
database key is not the live one. A retired backup is never lost silently - it keeps its state word, `backup restore` of it still
works (the prepared copy is brought to the live keys before it can be swapped in) - but whoever holds the old keys can read it.

### Removing retired backups: `backup prune --retired`

`wmv backup prune --retired [DB...] [--dry-run]` removes what is retired: backups with `needs kit` or under an old database key,
the transaction archives a rekey closed (`NAME.wal-archive.G`, kept in the data directory, under the old key), the
`NAME.before-restore-*` folders of the old keys, and - with off-site copies on - the far copies. It removes them **only while a verified
backup of the current keys stands in** for each database (and, with the off-site setting on, its off-site copy); with the off-site folder
not mounted nothing goes, and the answer says why. Run it with `--dry-run` first:

```
wmv backup prune --retired --dry-run
main	20261201-141043	would remove: a backup of a retired key generation
main	main.wal-archive.1	would remove: the archive a rekey closed (under the old database key)
```

After an after-theft this is the last item of the checklist (`after_theft_old_backups`, shown by `wmv backup status`; see
[security.md](security.md)). Until you run it, old backups need the old paper; after it the old paper is not needed. After a rekey
alone there is no health entry, but `--retired` removes the rekeyed database's retired backups and closed archive just the same.

## Changing the master key

`wmv key status [--format json|text]` shows the master key's generation and id, the recovery kit, a rotation running, every
database's generations and the kits no longer in use (void since a date, still needed for backups up to a date). It reads only, with
or without the server running.

`wmv key rotate` makes a NEW master key for everything WebMV keeps. Ask for it at the machine's terminal (or pipe the word `ROTATE` as
the first line of standard input; `--format json` answers a script). What happens, in this order:

1. the new key is made in the command's own memory and written as `F.next` (a development key file) or `wmv.master.next` (installed,
   as root, sealed with `systemd-creds`; the unit imports both `wmv.master` and `wmv.master.next`, and a unit made before this
   needs the two `ImportCredential=` lines and `systemctl daemon-reload` - `key rotate` says so and makes nothing) and read back; it is never an option, an argument, a variable or a log line, and it never crosses
   the administration socket - the server is told only the generation, the key id and the kind;
2. the system journals the start and writes no key file from then on (a backup answers `backup.busy`); the server stops and starts
   once, in seconds, and loads the new key itself, found by the fingerprint a key file's header names;
3. every key file of the data directory (prepared restore copies and `before-restore-*` folders included, the backups never) is
   sealed again under the new key, the system database's last; database keys, field roots, encrypted values, record ETags, tokens and
   second factors do not change. A key file always opens with one of the two masters, so a rotation killed at any point is finished
   (or, before any key file names the new key, abandoned) by the next start - never half and half;
4. the recovery kit you hold is KEPT: the lock every backup carries is sealed again to the new master under the stored recovery
   secret, so the same paper opens every backup, old and new; nothing is `needs kit`;
5. a verified backup of every database is made under the new key, the old key is removed (installed: `wmv.master.next` is sealed again as `wmv.master`, read back, and
   then removed - the generation is in the key files, never in a file name; or `F.next` renamed over the key file), and the rotation is journaled finished. A generation number is never used twice, even by an abandoned rotation.

`wmv key rotate --new-kit [--kit-out FILE [--passphrase]]` is the stricter choice: a NEW recovery key is made first, written to FILE
(or shown once on the terminal) and, at the kit levels `passphrase` and `paper`, typed back before anything is rotated. At the end the
old paper is void (`backup kit --verify` is told so), and every backup made before is `needs kit N` until it ages out: restore one
with `wmv backup restore DB --backup STAMP --recovery-key-stdin` and the old paper (the key is read in that command's own process).
`wmv key rotate --resume` finishes a rotation that stopped part way. No web route, MCP tool or studio page starts a rotation.
