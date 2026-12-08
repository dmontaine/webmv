Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Limits of the system

Every database has limits: how many records, how long a record, how many fields, how long a name. This page lists the ones WebMV has,
with the number, where the number comes from, whether an administrator can change it, and **what happens when you reach it**. Nothing
is cut short quietly: a request over a limit is refused with an error whose `code` is named below, and nothing of it is written.

**This page is made from the code.** The limits are one table in the program (the `limits` crate); the code that enforces a limit takes
its number from that table, and this page, `wmv limits` and `GET /api/v1/system/limits` are made from it. A test fails when this
page and the table differ, and a test holds each number to the code: a value at the limit is accepted and one past it is refused with
the code named below; where that would take too long or too much memory (a gigabyte record, a wait of fifteen minutes), the test
holds the check function to the constant instead. `wmv limits --format json` says for each limit which kind of test it has
(`proof`: `boundary`, `check`, `engine`, `untested` or `none` for a number that is not a refusal); the few that are `untested` say so.

- **See them on a running system:** `wmv limits` (a list), `wmv limits --format json` (everything in the tables, as data), or, signed
  in as anyone, `GET /api/v1/system/limits` (values only; nothing secret is in it). `wmv limits table` prints the tables below.
- **A number that can be changed is a setting.** Where "Changed by" says an administrator, the limit is a setting of the system
  (`wmv settings`, [api.md](api.md) "Settings"): it is changed in admin mode and every change is audited. All the others are fixed in the
  build; they are numbers that other parts of the system are laid out around (a file number is 15 bits of an index's key), and changing
  one is a new storage format, not a setting.
- **"No fixed limit"** means WebMV has no number of its own, and says what ends it in the end: the size of a record, the memory of a run,
  the disk. It is said plainly where that is the case.
- **Where the storage engine sets a limit** (the largest value, the number of pages), the number is what the engine WebMV is built
  with reports; a test reads it from the library and holds it to this page, so a different build of the engine would show here.
- **Two limits are new with this page**: a person may hold at most 100 tokens and 200 signed-in sessions at once. Before, there was no
  limit, and one person could fill the server's memory with sessions. Both are far above any real use, and both name their refusal.

## What to do when you meet one

| You see | What it means | What to do |
|---|---|---|
| `record.too_large`, `http.body_too_large` (413) | the record or the request is over the size limit | split the document into several records, one per page or section; an administrator may raise `http_max_body` for a legitimate large record |
| `catalog.invalid` "used every file number" | a database has made 32,728 files over its life (a dropped file's number is never reused) | this is far more than any business needs; if it is reached, the files were made by a program in a loop: find it |
| `query.limit` | a query would examine, hold or run for more than the query limits | narrow the query (`WHERE`), or use an indexed field; the message says which limit |
| `bulk.too_many` | a bulk change selects more records than `bulk_max_records` | change in several passes, or an administrator raises the setting |
| `rate.limited` (429) | too many requests from one address or one person in a minute | wait the seconds in `Retry-After` |
| `token.too_many`, `session.too_many` | a person holds the most tokens or sessions allowed | revoke a token, or sign out of a session |

<!-- limits-table:begin -->
### The database file

One database is one encrypted file; at the sizes below the engine, not WebMV, is the limit, and a database of that size is a matter of disk space and backup time long before it is a matter of these numbers.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Largest stored value | One stored value (a record, a setting, a program's source): the engine's SQLITE_MAX_LENGTH | 1,000,000,000 bytes (953.7 MiB) | the storage engine (SQLITE_MAX_LENGTH as built into libsqlcipher) | no: fixed in the build | the write fails with an engine error (`server.internal`, "string or blob too big"); the record limit below is lower, so a record meets that one first |
| Page size | The engine's page size | 4,096 bytes (4 KiB) | the storage engine (the page size SQLCipher gives a new database) | no: fixed in the build | not a refusal: it sets the unit of the database size. Note: The page size is fixed when the database is made. |
| Pages in a database | The engine's SQLITE_MAX_PAGE_COUNT | 4,294,967,294 pages | the storage engine (SQLITE_MAX_PAGE_COUNT as built into libsqlcipher) | no: fixed in the build | a write fails with `storage is full` (`server.internal`); nothing of that write is kept |
| Database size | One database file: page size times page count (about 16 TiB) | 17,592,186,036,224 bytes (16.0 TiB) | the page size times the page count | no: fixed in the build | a write fails with `storage is full` (`server.internal`); reads go on |
| Databases per system | How many databases one WebMV installation holds | no fixed limit: bounded by disk space, and the operating system's limit on open files (each database in use is open) | no limit of WebMV's own | no: fixed in the build | creating one fails when the disk or the open-file limit is reached |
| Read snapshot | How long one consistent read snapshot may be used | 300 seconds | a constant of WebMV (`store::DEFAULT_SNAPSHOT_LIMIT`) | no: fixed in the build | the read stops with `snapshot expired`; take a new one |
| Wait for the file lock | How long a connection waits for another writer of the same file | 30 seconds | a constant of WebMV (`store::sql BUSY_MS`) | no: fixed in the build | the operation fails with an I/O error (`server.internal`, "database is locked"); one server owns a database, so this is a safety net |
| One commit's size in the transaction archive | The sealed bytes of everything one commit writes | 1,073,741,824 bytes (1 GiB) | a constant of WebMV (`journal::archive MAX_FRAME_BYTES`) | no: fixed in the build | the commit is refused ("the batch is too large for one archive frame") and nothing is written |

### Files, fields and the catalog

A database holds some thirty-two thousand files over its whole life (a dropped file's number is not used again), and a file may have 9,999 numbered field positions: far more than any business file needs; a file that wants more has outgrown being one file.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Fixed keyspaces | Keyspaces 1 to 39 hold the system's own records (one kind each); no file or index uses one | 39 keyspaces | a constant of WebMV (`store::ks`) | no: fixed in the build | a record of another kind put in one is refused where it is written (`keyspace rule`) |
| Files per database | Files from number 40 to the 15-bit file number 32,767; a number is never given twice, so a dropped file still counts | 32,728 files | a constant of WebMV (`catalog::state::MAX_FILE_KS`) | no: fixed in the build | creating a file is refused (422 `catalog.invalid`: "this database has used every file number") |
| Field definitions per file | Field ids are 16 bits and are never given twice, so a dropped field still counts | 65,535 fields | a constant of WebMV (`catalog::state::MAX_FIELD_ID`) | no: fixed in the build | defining another field is refused (422 `catalog.invalid`: "a file has at most 65535 field definitions") |
| Field positions per file | A defined field sits at a position 1 to 9999; a position is never given twice | 9,999 positions | a constant of WebMV (`catalog::change (define_field)`) | no: fixed in the build | refused (422 `catalog.invalid`: "pos is 1 to 9999", or "has used every position") |
| Indexes per file | One index per field, so no more than the fields | no fixed limit: bounded by one per field: the field limits above | one index keyspace per file number and field id | no: fixed in the build | an index of a binary field is refused (422 `catalog.invalid`) |
| Groups per file | A group is a name for fields that repeat together | no fixed limit: bounded by the number of fields | no limit of WebMV's own | no: fixed in the build | no refusal of its own |
| Computed field expression | The text of one computed field's expression | 4,096 bytes (4 KiB) | a constant of WebMV (`catalog::computed`) | no: fixed in the build | the definition is refused (422 `catalog.invalid`: "an expression is at most 4096 bytes") |
| Steps of one formula | The steps one run of a formula takes for one record (every instruction its program executes: a statement is a few, a turn of a `for each` a few more) | 1,000,000 steps | a constant of WebMV (`basic_vm::computed (Limits::steps)`) | no: fixed in the build | the formula stops, and the query (or the read of the record) that needed its answer is refused, naming `formula_steps` |
| Refs one formula path follows | The refs one path of a formula follows (`customer.region.manager.name` follows three) | 4 refs | a constant of WebMV (`basic_check::formula::REF_HOPS`) | no: fixed in the build | the formula is refused when it is written (a message naming `formula_ref_hops`) |
| Group rows noticed | Rows of one group inside one record above which the data health says "large; fine if it stays this size" | 500 rows | the setting `group_notice_rows`, from 1 to 10,000,000 rows | an administrator, in admin mode: `wmv settings set group_notice_rows VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: the group's badge in the Data model page and `wmv catalog check --health` show a notice |
| Group bytes noticed | Bytes of one group's values inside one record above which the data health says "large; fine if it stays this size" | 262,144 bytes (256 KiB) | the setting `group_notice_bytes`, from 1,024 bytes (1 KiB) to 4,294,967,296 bytes (4 GiB) | an administrator, in admin mode: `wmv settings set group_notice_bytes VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: a notice, as for the rows |
| Group rows warned | Rows of one group inside one record above which the data health warns that it will be slow to change and will collide | 5,000 rows | the setting `group_warning_rows`, from 1 to 10,000,000 rows | an administrator, in admin mode: `wmv settings set group_warning_rows VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: a warning, with the fix "move this group to its own file" |
| Group bytes warned | Bytes of one group's values inside one record above which the data health warns | 1,048,576 bytes (1 MiB) | the setting `group_warning_bytes`, from 1,024 bytes (1 KiB) to 4,294,967,296 bytes (4 GiB) | an administrator, in admin mode: `wmv settings set group_warning_bytes VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: a warning, as for the rows |
| Group share of the record limit | The share of the record size limit (in percent) that one group's values may take before the data health calls it serious | 25 percent | the setting `group_serious_share`, from 1 to 100 percent | an administrator, in admin mode: `wmv settings set group_serious_share VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: a serious mark; the refusal stays the record size limit |
| Records the data health reads | A file of up to this many records is read whole for its data health; a larger one by an even sample of this many | 10,000 records | the setting `health_sample`, from 100 to 10,000,000 records | an administrator, in admin mode: `wmv settings set health_sample VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the answer says it was sampled and of how many records |
| Days of the growth look | How many days of the audit journal are read to find a group that only ever grows, and to count stale writes | 30 days | the setting `health_window_days`, from 1 to 365 days | an administrator, in admin mode: `wmv settings set health_window_days VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | not a refusal: older writes are not counted |
| Members of a same-key set | The files one same-key set joins (their records correspond one to one, reached from each other with the dot) | 16 files | the setting `same_key_members`, from 2 to 64 files | an administrator, in admin mode: `wmv settings set same_key_members VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the set is refused when it is declared (`catalog.invalid`, naming the setting) |

### Records, ids and transactions

A record of 900 MB is refused (the delivered limit is 64 MiB): split a large document into several records, one per page or section, and keep the big ones out of the database.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Record id length | One record id, 1 to 4096 bytes: no control character, invisible mark or leading or trailing space | 4,096 bytes (4 KiB) | a constant of WebMV (`catalog::idrule::MAX_ID_BYTES`) | no: fixed in the build | the write is refused (422 `record.bad_id`: "a record id has at most 4096 bytes") |
| Record size | One record as stored: all its fields, values and subvalues; the request body is held to the same number | 67,108,864 bytes (64 MiB) | the setting `http_max_body`, from 1,024 bytes (1 KiB) to 4,294,967,296 bytes (4 GiB) | an administrator, in admin mode: `wmv settings set http_max_body VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 413 `record.too_large` ("the record is larger than the limit"); a request body over it is 413 `http.body_too_large` Note: A request whose whole body is larger is refused by the body limit first. The server holds the record limit to the engine's largest value (1,000,000,000 bytes) even when the setting is higher. |
| Fields per record | Fields, values per field and subvalues per value are counted by no limit of their own | no fixed limit: bounded by the record size | the record size | no: fixed in the build | the record is refused when it is over the record size |
| Records per list page | `page_size` of the record list | 1,000 records | a constant of WebMV (`api::records::list_records`) | no: fixed in the build | 400 `request.invalid` ("The page_size must be a whole number from 1 to 1000."); 100 when `page_size` is left out |
| Changes the feed keeps | The newest changes the change feed (and its live tail) can tell a client about | 1,000,000 changes | the setting `changes_keep`, from 10 to 1,000,000,000 changes | an administrator, in admin mode: `wmv settings set changes_keep VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 410 `changes.gap`: the client reads the records again and starts from the newest sequence number |
| Operations per transaction | Writes and deletes in one multi-record transaction | 1,000 operations | a constant of WebMV (`api::records, api::apps`) | no: fixed in the build | 400 `request.invalid` ("a transaction has 1 to 1000 operations") |
| Locks per session | Record and file locks one session holds | 1,000 locks | a constant of WebMV (`api::files`) | no: fixed in the build | 429 `lock.too_many` |
| Wait for a lock | The longest a lock request may ask to wait (it waits 5 seconds when it does not say) | 10 seconds | a constant of WebMV (`api::Config`) | no: fixed in the build | 423 `lock.timeout` |

### Names

Names are short on purpose: a person reads them in a heading, a menu or a command.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| File, field, reverse and group names | 1 to 128 bytes; letters, digits and `_` only, starting with a letter or `_`; not a query keyword or a position such as F3 | 128 bytes | a constant of WebMV (`catalog::model::name_problem`) | no: fixed in the build | 422 `catalog.invalid` ("a name has 1 to 128 characters"); a file name 422 `file.invalid` |
| User, database and provider names | 1 to 64 characters: lower-case letters, digits, `_`, `-` and `.`, the first a letter or digit | 64 characters | a constant of WebMV (`settings::valid_name`) | no: fixed in the build | refused (422 `user.invalid`, or the database is not found) |
| Saved list name | 1 to 128 characters, no control character and no dot | 128 characters | a constant of WebMV (`query::saved::valid_name`) | no: fixed in the build | the list is not saved ("a list name has 1 to 128 characters") |
| Shortest password | Characters, and not the user's name; a system setting (`password_min_length`, 8 to 64 over every profile; the profile's bound applies: 12 to 64 under standard, 8 only under learning on this computer or a local network; it applies when a password is set, a shorter stored one still signs in) | 12 characters | the setting `password_min_length`, from 8 to 64 characters | an administrator, in admin mode: `wmv settings set password_min_length VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 422 `password.not_acceptable` ("at least 12 characters"); creating a user answers 422 `user.invalid` with the same sentence |
| Longest password | Bytes | 256 bytes | a constant of WebMV (`auth::System::check_password`) | no: fixed in the build | 422 `password.not_acceptable` ("at most 256 bytes") |
| Printer display name | 1 to 64 characters, no control character, no space at either end | 64 characters | a constant of WebMV (`settings::valid_printer_name`) | no: fixed in the build | 422 `settings.invalid` |
| Print queue name | A CUPS queue: letters, digits, `_`, `-` and `.` (not first) | 127 characters | a constant of WebMV (`settings::valid_queue`) | no: fixed in the build | 422 `settings.invalid` |
| Saved table view name | 1 to 40 characters: lower-case letters, digits, `-` and `_` | 40 characters | a constant of WebMV (`api::table`) | no: fixed in the build | 422 `table.view_invalid` |

### Numbers, dates and strings

Numbers are exact decimals of 38 digits, so money and quantities never round; dates are the years 0000 to 9999, and a time is exact to the hundredth of a second.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Significant digits | One number (a field of type number or integer, a BASIC value): exact, no rounding | 38 digits | a constant of WebMV (`text::decimal, catalog::value::Num`) | no: fixed in the build | BASIC stops with "Numeric overflow (more than 38 digits)"; a stored value that is not a number of that size is invalid for its field |
| Decimal places | The scale of a number | 28 places | a constant of WebMV (`text::decimal::MAX_SCALE`) | no: fixed in the build | a product is cut to 28 places; a typed value with more is refused ("more than 28 decimal places") |
| Places that mark a computed number | A quotient or root has more places than a typed number or money ever does; a sum with such a number in it is settled to this many places, so (1/3)*3 is 1 | 20 places | a constant of WebMV (`text::decimal::SETTLE_PLACES`) | no: fixed in the build | not a refusal: the result is settled |
| Places shown for a computed number | How a quotient, root or average is printed (arithmetic keeps the full value; BASIC's PRECISION changes it for a run) | 6 places | a constant of WebMV (`text::decimal::DISPLAY_PRECISION`) | no: fixed in the build | not a refusal: the shown value is rounded, the stored one is not |
| Integer range | An integer is a number with no decimal places: up to 38 digits, either sign | -(10^38 - 1) to 10^38 - 1 | a constant of WebMV (`text::decimal::LIMIT`) | no: fixed in the build | an integer field refuses a value with a point; a result over 38 digits is an overflow |
| Dates | The stored form `YYYYMMDD` has four digits of year, and only real calendar days are accepted | 0000-01-01 to 9999-12-31 | a constant of WebMV (`catalog::value::parse_date`) | no: fixed in the build | a date outside the form or not a real day is invalid for its field |
| Time precision | The stored form `HHMMSSCC` holds hundredths of a second; ISO input of a field, BASIC or a program argument may have at most two fraction digits | 2 digits | a constant of WebMV (`catalog::value::time_from_iso`) | no: fixed in the build | a time or datetime with more fraction digits is not accepted as one (invalid for its field; a program argument is refused 400) |
| Longest string | A BASIC string, a repeated or joined text, a record read by a program | 67,108,864 bytes (64 MiB) | a constant of WebMV (`text::MAX_STRING_BYTES`) | no: fixed in the build | the run stops with `sys.limit.memory` ("Operation exceeds the maximum string size") |
| JSON nesting | How deeply a JSON document may nest (a request body, a query tree, a settings file) | 128 levels | a constant of WebMV (`text::json::MAX_DEPTH`) | no: fixed in the build | the document is refused as not valid JSON |
| MATCHES pattern | The elements of a pattern of the BASIC MATCHES operator and MATCHFIELD (each alternative), and of a LIKE pattern of a query (`%` runs counted once) | 1,000 elements | a constant of WebMV (`text::matches::MAX_ELEMENTS`) | no: fixed in the build | BASIC stops with `value.pattern_too_long`; a query is refused with `400 query.pattern_too_long` |
| Regular expression size | The compiled size of a pattern, and how deeply it nests (200) | 200,000 instructions | a constant of WebMV (`text::regex::MAX_PROGRAM`) | no: fixed in the build | the pattern is refused ("pattern too large") |

### Queries and saved lists

A query that would examine two hundred million records, run two minutes or build twenty million cells is stopped with an error that says which, rather than answered with a shortened result.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Query time | How long one query may run | 120 seconds | a constant of WebMV (`query::eval::Limits`) | no: fixed in the build | the query stops with `query.limit` ("the time limit of 120 seconds passed") rather than return a shortened answer |
| Records a query examines | Records read to answer one query (an index keeps this low) | 200,000,000 records | a constant of WebMV (`query::eval::Limits`) | no: fixed in the build | the query stops with `query.limit` ("more than 200000000 records were examined") |
| Cells in an answer | Rows times columns that one answer may hold | 20,000,000 cells | a constant of WebMV (`query::eval::Limits`) | no: fixed in the build | the query stops with `query.limit` ("the answer would hold more than 20000000 cells") |
| Index probe | How many ids an index probe reads before the planner takes another way | 5,000 ids | a constant of WebMV (`query::eval::Limits`) | no: fixed in the build | not a refusal: the plan says `probe_capped` and the query is answered another way |
| BY keys, WHERE conditions, columns | The number of sort keys, conditions and columns of a query | no fixed limit: bounded by the size of the request body (and of the query text) | the request body limit | no: fixed in the build | a query longer than the body limit is 413 `http.body_too_large` |
| Query nesting | How deeply a query sentence or tree may nest: every bracket, NOT and any / every / no counts one level | 128 levels | a constant of WebMV (`query::MAX_DEPTH`) | no: fixed in the build | the query is refused (400 `query.too_deep`, the position where the depth passed the limit; the command line exits 1 saying "too deep") |
| Held results | Cells held by every open query result and every held table, and saved select lists, together, all databases and all people (server-wide) | no fixed limit: bounded by the memory of the machine | worked out from the machine: (residents_share_bytes - residents_share_bytes / 2) / cell_bytes, from 1,000,000 to 20,000,000, where cell_bytes = 64 and residents_share_bytes is as for http_body_allowance (`auto`; the setting `query_held_cells` pins it, from 1,000 to 100,000,000) | an administrator, in admin mode, pins it: `wmv settings set query_held_cells N` (`auto` again with `wmv settings reset query_held_cells`); each change is audited | a query whose answer would pass it is refused with `503 server.busy` ("the held results are full") and nothing is shortened; fetch or let the earlier ones expire, or narrow the query; a table that does not fit pages by keyset |
| Large query | A query answered by scanning a file of more than this many records (because of a condition or a sort no index serves) takes a heavy slot and may wait for it | 100,000 records | a constant of WebMV (`query::plan`) | no: fixed in the build | the query waits for a heavy slot (`run.wait_seconds`), then `503 server.busy` |
| Held result lifetime | How long an open query result waits to be fetched | 900 seconds | a constant of WebMV (`query::run::Engine`) | no: fixed in the build | the result is gone; run the query again |
| Held query results per owner | Held query results (answers kept for paging) one owner keeps in one database: per token, or per signed-in person without a token, or per app session - in each database; when a 7th is held, one already read to its end, else the least recently used, is let go to make room; fetching it then answers 404 `query.result_not_found` | 6 results | a constant of WebMV (`query::lists::Results::put`) | no: fixed in the build | not a refusal: the owner's read-to-end answer, else the least recently used, is let go |
| Select lists per person | Select lists (`SELECT ... TO name`) one person keeps in memory in one database; a 21st name lets go of the person's own least recently used, and `USING` it then answers 404 `query.list_missing` | 20 lists | a constant of WebMV (`query::lists::Lists::put`) | no: fixed in the build | not a refusal: the least recently used of the person's own lists is let go |
| One person's select lists | Cells all of one person's select lists hold together, over every database: an eighth of `query.held_cells`; past it the person's own least recently used lists in that database are let go | an eighth of the held cells | worked out from the machine: an eighth of the held cells (`query_held_cells`), per person (`auto`; the setting `query_held_cells` pins it, from 125 to 12,500,000) | an administrator, in admin mode, pins it: `wmv settings set query_held_cells N` (`auto` again with `wmv settings reset query_held_cells`); each change is audited | a list larger than the share alone is refused with `422 query.limit` (naming `query_held_cells`); a share held up by the person's lists in other databases is refused the same way; the server's budget or the lists' class bound being full is `503 server.busy` with a Retry-After |
| All select lists | Cells all select lists together hold, all people: half of `query.held_cells`, so held results and tables always keep the other half | half of the held cells | worked out from the machine: half of the held cells (`query_held_cells`) (`auto`; the setting `query_held_cells` pins it, from 500 to 50,000,000) | an administrator, in admin mode, pins it: `wmv settings set query_held_cells N` (`auto` again with `wmv settings reset query_held_cells`); each change is audited | a list that would pass it is refused with `503 server.busy` and a Retry-After; nothing is let go |
| Select list lifetime | How long an in-memory select list lives from the SELECT that made it | 86,400 seconds | a constant of WebMV (`query::run::Engine`) | no: fixed in the build | the list is gone; `USING` it answers 404 `query.list_missing`; run the SELECT again |
| Rows per page of an answer | `page_size` of a query's answer and of every other list | 1,000 rows | a constant of WebMV (`api::queries`) | no: fixed in the build | 400 `request.invalid` ("The page_size must be a whole number from 1 to 1000."); 100 when left out |
| Column width of the text form | `width` | 1,000 characters | a constant of WebMV (`api::queries`) | no: fixed in the build | 400 `request.invalid` ("width must be 1 to 1000") |

### Application tables

A table on screen shows a page at a time; the limits are what keeps one person's table from taking the server's memory.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Rows per table page | `page_size` of a table page | 1,000 rows | a constant of WebMV (`api::table::MAX_LIMIT`) | no: fixed in the build | 400 `request.invalid` ("The page_size must be a whole number from 1 to 1000."); 50 when left out |
| Sort keys | Columns one table is sorted by | 4 keys | a constant of WebMV (`api::table::MAX_SORT`) | no: fixed in the build | 400 `request.invalid` ("at most 4 sort keys") |
| Filters | Filters on one table | 24 filters | a constant of WebMV (`api::table::MAX_FILTERS`) | no: fixed in the build | 400 `request.invalid` ("at most 24 filters") |
| Values of an in-filter | Values one `in` filter lists | 200 values | a constant of WebMV (`api::table::MAX_IN`) | no: fixed in the build | 400 `request.invalid` ("an in filter has 1 to 200 values") |
| Ids per fetch | Record ids named in one fetch of rows | 1,000 ids | a constant of WebMV (`api::table`) | no: fixed in the build | 400 `request.invalid` ("ids is 1 to 1000 record ids") |
| Totals | Totals on one table | 8 totals | a constant of WebMV (`api::table`) | no: fixed in the build | 400 `request.invalid` ("at most 8 totals") |
| Groups (breaks) | Groups one grouped table makes | 1,000 groups | a constant of WebMV (`api::table::MAX_GROUPS`) | no: fixed in the build | 422 `table.too_many_breaks` (filter, or break on another field) |
| Distinct values | Values one distinct-values request returns (`page_size`; 100 when left out) | 1,000 values | a constant of WebMV (`api::table`) | no: fixed in the build | 400 `request.invalid` ("The page_size must be a whole number from 1 to 1000.") |
| Saved views | Saved views of one table for one person | 50 views | a constant of WebMV (`api::table::MAX_SAVED`) | no: fixed in the build | 422 `table.view_invalid` ("at most 50 saved views") |
| Size of a saved view | One saved view or layout | 16,384 bytes (16 KiB) | a constant of WebMV (`api::table::MAX_STORED`) | no: fixed in the build | 422 `table.view_invalid` ("the view is too large") |
| Held table results per session | Open table results (for paging and counting) one person keeps | 6 results | a constant of WebMV (`api::table::HELD_PER_SESSION`) | no: fixed in the build | the oldest is dropped to make room; fetching a dropped one runs the table again |
| Held table result lifetime | How long an open table result waits | 900 seconds | a constant of WebMV (`api::table::HELD_TTL`) | no: fixed in the build | the result is gone; the table runs again |
| Exact count | How many records a table counts exactly before it says "more than" | 100,000 records | the setting `table_count_cap`, from 100 to 1,000,000 records | an administrator, in admin mode: `wmv settings set table_count_cap VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the count shows as "more than N" |
| Smallest total shown | The fewest rows a total may cover before a user is shown it | 5 rows | the setting `table_min_count`, from 1 to 1,000 rows | an administrator, in admin mode: `wmv settings set table_min_count VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the total is hidden from a user |

### Bulk changes

One bulk change selects at most 100,000 records as delivered; a larger change is made in several passes, or the administrator raises the setting.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Records of one bulk change | Records one bulk change may select | 100,000 records | the setting `bulk_max_records`, from 1 to 10,000,000 records | an administrator, in admin mode: `wmv settings set bulk_max_records VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 422 `bulk.too_many` ("N records selected: at most M") |
| Rows of a bulk change given as rows | Rows in one `rows` plan | 1,000 rows | a constant of WebMV (`api::bulk::ROWS_MAX`) | no: fixed in the build | 422 `bulk.too_many` ("rows holds 1 to 1000 rows") |
| Undo of a bulk change | How long a bulk change can be undone | 7 days | the setting `bulk_undo_days`, from 1 to 365 days | an administrator, in admin mode: `wmv settings set bulk_undo_days VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the undo record is deleted; the change stays |
| Life of a bulk plan | How long a plan waits to be run (a plan runs once) | 900 seconds | a constant of WebMV (`api::BULK_PLAN_MS`) | no: fixed in the build | the plan is gone; plan again |

### BASIC programs, deployments and jobs

A program is a source file of at most 1 MiB, and a run is held to 30 seconds, 256 MiB and 16 MiB of output unless the caller asks for less; a runaway program stops with an error and nothing half-done is kept.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Program source | One program's source text | 1,048,576 bytes (1 MiB) | a constant of WebMV (`programs::MAX_SOURCE`) | no: fixed in the build | the deployment is refused (422 `deploy.invalid`) |
| Programs per deployment | Programs in one deployed version | 5,000 programs | a constant of WebMV (`programs::MAX_PROGRAMS`) | no: fixed in the build | the deployment is refused ("a deployment holds at most 5000 programs") |
| Project files per deployment | Forms, apps, queries and programs together in one deployed version | 5,000 files | a constant of WebMV (`api::progs`) | no: fixed in the build | 422 `deploy.invalid` ("a deployment holds at most 5000 project files") |
| Deployment versions kept | Versions kept besides the live one | 10 versions | the setting `deployments_keep`, from 1 to 1,000 versions | an administrator, in admin mode: `wmv settings set deployments_keep VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the oldest are deleted |
| Program text checked as you type | The source sent to the checker | 1,048,576 bytes (1 MiB) | a constant of WebMV (`api::progs::BASIC_CHECK_MAX`) | no: fixed in the build | 413 `basic.too_large` |
| Run time | One BASIC run (a request may only lower it) | 30 seconds | a constant of WebMV (`basic_vm::Limits, api::Config run_time_ms`) | no: fixed in the build | the run stops with `sys.limit.time` |
| Light run memory | Bytes of values a BASIC run inside an ordinary request may hold: a form handler or a computed field not marked heavy, and a CALL from either (the same on every machine) | 33,554,432 bytes (32 MiB) | a constant of WebMV (`basic_vm::Limits, catalog::computed`) | no: fixed in the build | the run stops with `sys.limit.memory`, naming this limit and saying to mark the handler or computed field heavy; the person who made the request is told `handler.fault` (a handler) or the read or write is refused (a computed field) |
| Run memory | Bytes of values held by variables and matrices in a heavy run: a program run (call, job) or a handler or computed field marked heavy | 268,435,456 bytes (256 MiB) | a constant of WebMV (`basic_vm::Limits`) | no: fixed in the build | the run stops with `sys.limit.memory` |
| Wait for a heavy slot | The longest a heavy request waits for a slot before it is refused (a job waits as long as it takes); the wait is never counted in the run's own time | 60 seconds | a constant of WebMV (`api::Config heavy_wait`) | no: fixed in the build | 503 `server.busy` with a Retry-After, given before anything ran |
| Heavy requests at once | Heavy requests (program runs, and handlers and computed fields marked heavy) that run at once; the rest wait | no fixed limit: bounded by the machine's CPUs and memory | worked out from the machine: max(min(fits, cpus), min(2, fits), 1), where fits = floor(heavy_share_bytes / run_cost_bytes) and heavy_share_bytes = half of (memory_bytes - baseline_bytes) (`auto`; the setting `heavy_slots` pins it, from 1 to 256) | an administrator, in admin mode, pins it: `wmv settings set heavy_slots N` (`auto` again with `wmv settings reset heavy_slots`); each change is audited | the next heavy request waits for a slot (then `503 server.busy`) |
| Run output | Bytes one run may print (a request may only lower it) | 16,777,216 bytes (16 MiB) | a constant of WebMV (`basic_vm::Limits, api::Config run_output_bytes`) | no: fixed in the build | the run stops with `sys.limit.output` |
| Program nesting | How deeply BASIC source may nest: every bracket, unary operator, operator of a chain (`a + b + c`) and block (IF, FOR, CASE, TRY, ...) counts one level; the parser stops at the limit, so the checker and the formatter never go deeper | 256 levels | a constant of WebMV (`basic_syntax::MAX_DEPTH`) | no: fixed in the build | the program is refused with a compile diagnostic `basic.too_deep` naming the line (`basic check` and `basic fmt --check` exit 1) |
| Nested CALLs | Frames open at once, the main program counting as one, so 999 nested calls; local subroutines count too (a computed field: 100) | 1,000 calls | a constant of WebMV (`basic_vm::Limits`) | no: fixed in the build | the run stops with `sys.limit.call_depth` ("CALLs nested too deeply") |
| Nested GOSUBs | Internal subroutines open at once in one program (a computed field: 64) | 256 gosubs | a constant of WebMV (`basic_vm::Limits`) | no: fixed in the build | the run stops with `sys.program.limit.gosub_depth` ("GOSUBs nested too deeply") |
| Arrays, collections and lists | Elements of a matrix, a collection or a select list | no fixed limit: bounded by the run's memory limit (256 MiB as delivered) | the run's memory limit | no: fixed in the build | the run stops with `sys.limit.memory` ("The matrix is larger than the memory limit") |
| Job run time | One run of a scheduled job (`--time-ms` lowers or raises it) | 300 seconds | a constant of WebMV (`programs::jobs::execute`) | no: fixed in the build | the run is stopped and recorded as failed |
| Job retries | Retries of a failed run (`--retries`) | 10 retries | a constant of WebMV (`programs::jobs::MAX_RETRIES`) | no: fixed in the build | the job is refused ("at most 10") |
| Job runs kept | Runs kept per job | 100 runs | a constant of WebMV (`programs::jobs::KEEP_RUNS`) | no: fixed in the build | the oldest are dropped as new ones are recorded |
| Jobs per database | Jobs a database may hold | no fixed limit: bounded by storage (only a developer makes a job) | no limit of WebMV's own | no: fixed in the build | no refusal of its own |
| File a program reads or writes | One file opened by a program trusted for `os` access | 67,108,864 bytes (64 MiB) | a constant of WebMV (`programs::oshelper`) | no: fixed in the build | the operation fails |
| Line of a file | One line read by such a program | 16,777,216 bytes (16 MiB) | a constant of WebMV (`programs::oshelper`) | no: fixed in the build | "the line is longer than the limit" |
| Open files | Files such a program has open at once | 256 files | a constant of WebMV (`programs::oshelper`) | no: fixed in the build | "too many files are open" |

### Reports and printing

A report covers at most 200,000 records; narrow the query, or break the work into several reports.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Formula nesting | How deeply a report's formula may nest: every bracket, minus sign, function argument and operator of a chain counts one level | 128 levels | a constant of WebMV (`report::expr::MAX_DEPTH`) | no: fixed in the build | the formula is refused ("the formula is nested too deep") |
| Records in a report | Records one report run covers | 200,000 records | a constant of WebMV (`report::run::RunOpts`) | no: fixed in the build | 422 `report.too_large` ("narrow the query") |
| Points in a chart | Points one chart draws: the rows it is drawn from times its value columns | 5,000 points | a constant of WebMV (`report::chart::MAX_POINTS`) | no: fixed in the build | the chart is refused (`chart.points`: "group the query (PER ...)"), never thinned |
| Pages, elements and breaks of a report | Pages of a PDF, elements of a layout, levels of breaks | no fixed limit: bounded by the records of the report (200,000) and memory | the records of the report | no: fixed in the build | no refusal of its own |
| Printers per database | Printers a database names (`report_printers`) | 32 printers | a constant of WebMV (`settings::PRINTERS_MAX`) | no: fixed in the build | 422 `settings.invalid` ("at most 32 printers") |
| Printer list text | The JSON text of `report_printers` | 8,192 characters | the database setting `report_printers` (a text of up to 8,192 characters) | an administrator, in admin mode: `wmv settings set report_printers VALUE --db DATABASE` or `PATCH /api/v1/dbs/{db}/settings`; each change is audited | 422 `settings.invalid` ("at most 8192 characters") |
| Print job | One report sent to a printer | 67,108,864 bytes (64 MiB) | a constant of WebMV (`report::ipp::MAX_JOB`) | no: fixed in the build | the print is refused before it is sent |

### Mail

Mail is for notices, not bulk: at most 100 recipients a message.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Recipients | To, Cc and Bcc together | 100 recipients | a constant of WebMV (`mail::message::MAX_RECIPIENTS`) | no: fixed in the build | the message is refused (`TooManyRecipients`) |
| Subject | Characters, no line break | 500 characters | a constant of WebMV (`mail::message`) | no: fixed in the build | the message is refused ("the subject: is too long") |
| Display name | A recipient's name | 200 characters | a constant of WebMV (`mail::address`) | no: fixed in the build | the message is refused |
| Address | Local part 64 bytes, domain 253 bytes, each label 63 bytes | 253 bytes | a constant of WebMV (`mail::address`) | no: fixed in the build | the address is refused ("local part longer than 64 bytes") |
| Message size | The finished message in bytes: the caller passes it in (no setting yet) | no fixed limit: bounded by what the caller passes in, and the mail system's own limit | the caller | no: fixed in the build | the message is refused (`TooLarge`) |

### The AI helper and agents

The helper is bounded in tokens, request size and time, so one person cannot run up the provider's bill or tie up the server.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Tokens per person per day | Tokens one person may use of the helper | 100,000 tokens | the setting `ai_tokens_per_day`, from 1 to 1,000,000,000 tokens | an administrator, in admin mode: `wmv settings set ai_tokens_per_day VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | refused until the next day (429) |
| Request to a provider | The most the helper sends in one request | 65,536 bytes (64 KiB) | the setting `ai_request_bytes`, from 1,024 bytes (1 KiB) to 4,194,304 bytes (4 MiB) | an administrator, in admin mode: `wmv settings set ai_request_bytes VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the question is refused before anything is sent |
| Reply from a provider | The most the helper reads back | 65,536 bytes (64 KiB) | the setting `ai_reply_bytes`, from 1,024 bytes (1 KiB) to 4,194,304 bytes (4 MiB) | an administrator, in admin mode: `wmv settings set ai_reply_bytes VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the reply is cut and said to be |
| Wait for a provider | How long the helper waits | 30 seconds | the setting `ai_timeout_seconds`, from 1 to 300 seconds | an administrator, in admin mode: `wmv settings set ai_timeout_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the question fails with a timeout |
| Longest answer | Tokens the helper asks a provider for | 1,024 tokens | the setting `ai_max_answer_tokens`, from 16 to 32,768 tokens | an administrator, in admin mode: `wmv settings set ai_max_answer_tokens VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the answer is cut and said to be |
| Check rounds | Model calls one BASIC draft or query makes while it is being checked | 3 calls | the setting `ai_check_rounds`, from 1 to 6 calls | an administrator, in admin mode: `wmv settings set ai_check_rounds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the draft is returned with what is still wrong |
| Question, material and source | A question or request 8,000 bytes; material 16,000; source 32,000 | 8,000 bytes (7.8 KiB) | a constant of WebMV (`api::ai`) | no: fixed in the build | 400 `request.invalid` ("question is at most 8000 bytes") |
| Standing text | The administrator's standing text | 4,000 characters | a constant of WebMV (`auth::ai::STANDING_MAX_CHARS`) | no: fixed in the build | refused (`too_long`: "a standing text is at most 4000 characters") |
| A provider's words | Name of a model, a key's hint, a base address: plain text | 600 characters | a constant of WebMV (`auth::ai`) | no: fixed in the build | refused ("is at most 600 characters of plain text") |
| Pending approvals per person | Approvals waiting for one person to decide | 100 approvals | a constant of WebMV (`api::approvals::MAX_PENDING`) | no: fixed in the build | 429 `approval.too_many` |
| Approvals in a batch | Ids in one batch decision | 100 approvals | a constant of WebMV (`api::approvals::BATCH_MAX`) | no: fixed in the build | 400 `request.invalid` |
| Life of an approval | How long an agent's write waits for a person | 900 seconds | a constant of WebMV (`api::approvals::APPROVAL_MS`) | no: fixed in the build | the approval lapses; the agent asks again (decided ones are kept 7 days) |
| MCP request body | One request to `/mcp` | 1,048,576 bytes (1 MiB) | a constant of WebMV (`api::mcp::MAX_BODY`) | no: fixed in the build | 413 `http.body_too_large` |
| MCP tool result | What one tool call returns to an agent | 524,288 bytes (512 KiB) | a constant of WebMV (`api::mcp_tools::MAX_RESULT`) | no: fixed in the build | the result is cut and said to be |

### People, sign-in, sessions and tokens

A person has a limited number of live sessions and tokens, and wrong passwords lock the person out after five tries as delivered (the setting `lockout_failures`, 3 to 5) for 15 minutes as delivered (the setting `lockout_seconds`, 15 minutes to 24 hours under standard; the profile's bound applies).

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Token life | A person's token | 365 days | a constant of WebMV (`auth::TOKEN_MAX_DAYS`) | no: fixed in the build | 422 `token.invalid` ("a token of NAME lasts at most 365 days"); a service user's: 730 days |
| Tokens per person | Tokens one person holds at once (revoked and expired ones do not count) | 100 tokens | a constant of WebMV (`auth::System::create_token`) | no: fixed in the build | 422 `token.too_many` (revoke one first). Note: Added when the limits were written down: before it there was no limit. |
| Sessions per person | Signed-in sessions one person has at once (a token's own use is not a session) | 200 sessions | a constant of WebMV (`api::signin`) | no: fixed in the build | 429 `session.too_many` at sign-in (sign out of one, or wait for one to run out). Note: Added when the limits were written down: before it there was no limit. |
| An app's access token | How long the access token of an app signed in with OAuth lasts | 3,600 seconds | the setting `oauth_access_seconds`, from 300 to 86,400 seconds | an administrator, in admin mode: `wmv settings set oauth_access_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the app asks for a new one with its refresh token |
| An app idle | How long an app signed in with OAuth may go without refreshing | 604,800 seconds | the setting `oauth_refresh_idle_seconds`, from 1 to 604,800 seconds | an administrator, in admin mode: `wmv settings set oauth_refresh_idle_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the person agrees again |
| An app's sign-in | The longest an app's sign-in lasts from the person's consent (a device's: 7 days at most) | 2,592,000 seconds | the setting `oauth_authorization_max_seconds`, from 1 to 7,776,000 seconds | an administrator, in admin mode: `wmv settings set oauth_authorization_max_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the person agrees again |
| A recent sign-in | How recent a person's sign-in must be to agree to more than read access for an app | 3,600 seconds | the setting `oauth_recent_signin_seconds`, from 1 to 3,600 seconds | an administrator, in admin mode: `wmv settings set oauth_recent_signin_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | the password and second factor are asked again |
| A device's code | How long a device's sign-in code may be entered | 600 seconds | the setting `oauth_device_code_seconds`, from 1 to 600 seconds | an administrator, in admin mode: `wmv settings set oauth_device_code_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | `expired_token`: the device asks again |
| Device codes waiting | Device sign-in codes one client may have waiting | 1,000 codes | the setting `oauth_device_pending_max`, from 1 to 1,000 codes | an administrator, in admin mode: `wmv settings set oauth_device_pending_max VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 429 `slow_down` |
| Admin mode | How long admin mode lasts once entered | 900 seconds | the setting `elevate_window_seconds`, from 1 to 86,400 seconds | an administrator, in admin mode: `wmv settings set elevate_window_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | admin mode ends; enter it again |
| Idle session | How long a signed-in session may sit unused | 900 seconds | the setting `session_idle_seconds`, from 1 to 604,800 seconds | an administrator, in admin mode: `wmv settings set session_idle_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 401 `auth.required`: sign in again |
| Session life | The longest a session lasts, however busy | 43,200 seconds | the setting `session_absolute_seconds`, from 1 to 2,592,000 seconds | an administrator, in admin mode: `wmv settings set session_absolute_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 401 `auth.required`: sign in again |
| Lock-out | Failed sign-ins in a row (5 as delivered; the system setting `lockout_failures`, 3 to 5) lock the person out for 15 minutes as delivered (the system setting `lockout_seconds`, 900 to 86400 under standard); the same for entering admin mode | 5 failures | the setting `lockout_failures`, from 3 to 5 failures | an administrator, in admin mode: `wmv settings set lockout_failures VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 429 `auth.locked` (or `auth.elevation_locked`) with Retry-After |
| Lock-out time | How long a lock-out lasts, after sign-in failures or admin-mode failures (one setting for both; a running lock keeps the end it was given; 60 to 86400 over every profile, the profile's bound applies: 900 to 86400 under standard, 60 only under learning on this computer) | 900 seconds | the setting `lockout_seconds`, from 60 to 86,400 seconds | an administrator, in admin mode: `wmv settings set lockout_seconds VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 429 `auth.locked` (or `auth.elevation_locked`) with Retry-After: the seconds left |
| Users per system | People and service users of one installation | no fixed limit: bounded by storage; each is one small record | no limit of WebMV's own | no: fixed in the build | no refusal of its own |

### The HTTP server

The server refuses an oversized request before it reads it, and a flood from one address or one person is answered with 429 and a Retry-After.

| Limit | What it bounds | Value | Comes from | Changed by | At the limit |
|---|---|---|---|---|---|
| Days of backups kept | How many days of backups are kept, with at least the minimum of verified ones | 14 days | the setting `backup_keep_days`, from 1 to 3,650 days | an administrator, in admin mode: `wmv settings set backup_keep_days VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | older backups are removed after the next verified backup of the database |
| Verified backups kept | The fewest verified backups kept of each database, however old | 3 backups | the setting `backup_keep_min`, from 1 to 1,000 backups | an administrator, in admin mode: `wmv settings set backup_keep_min VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 0 is refused (`settings.invalid`) |
| Audit entries read for backup health | How far back the system audit is read to find a database's newest backup failure, the end of a restore (expired or replaced) and its newest restore drill | 5,000 entries | a constant of WebMV (`auth::backups`) | no: fixed in the build | an older entry is not seen: `backup status` shows no last drill, and a restore id that ended longer ago is reported as unknown rather than expired |
| Recovery key line | The longest line read as a recovery key (from standard input or the terminal); a key is 25 characters, 37 on paper | 256 bytes | a constant of WebMV (`oslayer::secret`) | no: fixed in the build | exit 1, the message names the recovery key and never what was typed; the rest of the line is not read |
| Kit passphrase | The longest passphrase read for a sealed recovery kit file (making it or opening it) | 256 bytes | a constant of WebMV (`oslayer::secret, db::sealedkit`) | no: fixed in the build | exit 1, the message names the passphrase and never what was typed; the rest of the line is not read |
| Sealed kit file | The largest sealed recovery kit file read (a kit is about 1 KB) | 8,192 bytes (8 KiB) | a constant of WebMV (`db::sealedkit`) | no: fixed in the build | exit 1 before a byte of the file is read |
| Kit passphrase, shortest | The fewest characters a passphrase may have when a sealed recovery kit file is made (NFC characters, not bytes) | 15 characters | a constant of WebMV (`db::sealedkit`) | no: fixed in the build | exit 1, the message names the passphrase and 15; the file is not made |
| Kept slots in a key file | The most slots one slot list of a key file keeps for reading (older database keys and field roots) | 1,024 slots | a constant of WebMV (`db::keyfile`) | no: fixed in the build | a key file with more is refused as damaged; a rotation that would pass it is refused naming this limit |
| Memory arenas of every wmv process | glibc's malloc keeps up to 8 x the cores arenas by default; WebMV keeps at most 8, so the server's memory does not grow with the machine's core count; a valid MALLOC_ARENA_MAX or GLIBC_TUNABLES set by the operator wins | 8 arenas | a constant of WebMV (`wmv main`) | no: fixed in the build | not a refusal: threads share the arenas |
| Request line and headers | Together | 32,768 bytes (32 KiB) | a constant of WebMV (`http::Limits`) | no: fixed in the build | 431 `http.headers_too_large` |
| Request line | The method, path and query | 8,192 bytes (8 KiB) | a constant of WebMV (`http::wire`) | no: fixed in the build | 414 `http.uri_too_long` |
| Headers | Header lines in one request | 100 headers | a constant of WebMV (`http::wire`) | no: fixed in the build | 431 `http.headers_too_large` |
| Request body | One request body (the same number as the record size) | 67,108,864 bytes (64 MiB) | the setting `http_max_body`, from 1,024 bytes (1 KiB) to 4,294,967,296 bytes (4 GiB) | an administrator, in admin mode: `wmv settings set http_max_body VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one | 413 `http.body_too_large`, before the body is read |
| Counted request body | A request body larger than this is counted against the body allowance below while it is in memory; a body of this size or less is never counted and never waits | 1,048,576 bytes (1 MiB) | a constant of WebMV (`http::wire`) | no: fixed in the build | not a refusal: the request draws its length from the allowance |
| Wait for body allowance | How long a counted request body waits for room in the allowance before it is read | 10 seconds | a constant of WebMV (`http::wire`) | no: fixed in the build | 503 `server.busy` ("nothing was done"), before the body is read, and the connection closes |
| Body allowance | The bytes of request bodies over 1 MiB that may be in memory at once (one is always admitted when none is held) | no fixed limit: bounded by the memory of the machine | worked out from the machine: max(residents_share_bytes / 2, 64 MiB), where residents_share_bytes = a quarter of (memory_bytes - baseline_bytes), less 128 MiB when the machine's memory (not a limit) is what binds (`auto`; the setting `http_body_allowance` pins it, from 1,048,576 to 68,719,476,736) | an administrator, in admin mode, pins it: `wmv settings set http_body_allowance N` (`auto` again with `wmv settings reset http_body_allowance`); each change is audited | the request waits 10 seconds, then 503 `server.busy`, before its body is read |
| Client time | To send the headers 10 s, the body 60 s; idle between requests 10 s; one write 10 s | 10 seconds | a constant of WebMV (`http::Limits`) | no: fixed in the build | 408 `http.timeout`, or the connection closes |
| Worker threads | Threads that serve requests (a connection holds one for as long as it is open) | no fixed limit: bounded by the machine's CPUs | worked out from the machine: max(4 x cpus, 16), at most 1024 and under the open files limit (`auto`; the setting `http_workers` pins it, from 4 to 1,024) | an administrator, in admin mode, pins it: `wmv settings set http_workers N` (`auto` again with `wmv settings reset http_workers`); each change is audited | a new connection waits in the queue below |
| Waiting connections | Connections waiting for a worker (four for each worker) | no fixed limit: bounded by the worker threads | worked out from the machine: 4 x http_workers, under the open files limit (`auto`; the setting `http_wait_queue` pins it, from 16 to 65,536) | an administrator, in admin mode, pins it: `wmv settings set http_wait_queue N` (`auto` again with `wmv settings reset http_wait_queue`); each change is audited | 503 `server.busy` with a Retry-After |
| Event streams | Streamed responses open at once | 256 streams | a constant of WebMV (`http::Limits`) | no: fixed in the build | 503 `server.busy` ("too many open streams"), given before the route's work is done |
| Sign-in attempts | Per client address per minute | 30 per minute | a constant of WebMV (`api::Config`) | no: fixed in the build | 429 `rate.limited` with Retry-After |
| Requests | Per signed-in person or token per minute (and 12,000 per address) | 6,000 per minute | a constant of WebMV (`api::Config`) | no: fixed in the build | 429 `rate.limited` with Retry-After |
| MCP requests | Per token per minute | 600 per minute | a constant of WebMV (`api::Config`) | no: fixed in the build | 429 `rate.limited` |
| Program checks | Per person per minute (an editor checks as you type) | 240 per minute | a constant of WebMV (`api::Config`) | no: fixed in the build | 429 `rate.limited` |

<!-- limits-table:end -->
