Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# WebMV for Multi-value Programmers

This is the page for a developer who knows a traditional multivalue system - Pick, UniVerse, UniData, D3, jBASE, OpenQM / ScarletDME
or SD - and is moving an application to WebMV. It is general multivalue, not one product: where the products differ it says "in most
systems", or names them. It has two uses.

- **A reference to look a feature up in.** Parts 1 to 5 hold one entry for each traditional feature, grouped by area. Each entry has
  three short parts: **In multivalue** (what the feature is), **In WebMV** (what WebMV does instead, or "the same") and **How to do it in
  WebMV** (the way to the same result, with an example that was run). Where WebMV has no equivalent yet, the entry says "Not yet built",
  and nothing more. Where WebMV refuses something on purpose, the entry says why in one sentence and names what to use.
- **A guide to moving.** Part 6 says what was unsafe in older systems and what WebMV does about it. Part 7 lists the steps of a
  conversion in order. Part 8 is a worked conversion with every command run, and its exercises.

**What stays the same.** The data model is the one you know: a **file** of **records**, each with an **id**; a record is a list of
**fields**, a field a list of **values**, a value a list of **subvalues**. Dynamic arrays and the three marks are still there (`fm`,
`vm`, `sm`, and `tm` for the text mark), `<f, v, s>` still reads and writes them, and BASIC still looks like BASIC. You can still
write a record before you describe it. The query language still reads like English.

**What is different in one line.** WebMV is built to be closed when you receive it, and a change from old behaviour is never silent:
where an older system would have done something surprising, WebMV stops with a message that says what to write instead. You open things
up on purpose, and part 6 lists each one.

**How the examples were made.** Every example was run on the built `wmv`, and what it printed is shown. The data is a small sample:
a database `shop` in a folder `d`, with the files `CUSTOMERS` (`NAME`, `STATE`, and a group `CONTACT` of `PHONE` and `PHONE_KIND`) and
`ORDERS` (`ORDER_DATE`, `STATUS`, `CUSTOMER` - a reference to `CUSTOMERS`, with the way back named `ORDERS_PLACED` - `AMOUNT` with two
decimals, and a group `LINES` of `ITEM` and `QTY`). Every command that opens a database also takes `--data-dir d --key-file
d/system.master`; the examples leave them out. A program is run with `WebMV basic run programs/NAME.bas --db shop`; one that touches no
file needs no `--db`. Where a number or a message may change from one version to the next, the reference page named in the entry is the
one to trust.

The other pages are the reference for each part: [basic.md](basic.md), [queries.md](queries.md), [catalog.md](catalog.md),
[reports.md](reports.md), [scheduler.md](scheduler.md), [security.md](security.md), [importing-from-sd.md](importing-from-sd.md) and
[api.md](api.md). [Appendix B](book/appendix-b-new-to-mv.md) of the book lists the technologies that WebMV uses and an older
multivalue system did not have (HTTP, JSON, tokens, TLS, Unicode, and so on).

## Contents

- [1. Data](#1-data): [files](#files-data-and-dictionary-portions) - [records and ids](#records-and-ids) - [dynamic arrays and the marks](#dynamic-arrays-and-the-marks) - [multivalues, subvalues and associations](#multivalues-subvalues-and-associations) - [dictionaries](#dictionaries-and-their-item-types) - [conversions and correlatives](#conversions-correlatives-and-f-correlatives) - [names](#names-dots-case-and-aliases) - [types](#type-less-data-and-the-catalogs-types) - [dates and money](#dates-times-and-money) - [text](#text-bytes-case-and-order) - [Q-pointers](#q-pointers-and-remote-files) - [part files](#distributed-files-and-part-files) - [sizing](#file-sizing-and-resizing) - [indexes](#secondary-indexes) - [triggers](#triggers) - [select lists](#select-lists-and-saved-lists) - [the VOC](#the-voc-the-md-and-the-account)
- [2. BASIC](#2-basic): [files in a program](#open-read-write-and-delete) - [fields](#readv-and-writev) - [locks](#readu-writeu-release-and-lock-waits) - [transactions](#transactions) - [matrices](#matread-and-dimensioned-arrays) - [extraction](#extraction-and-assignment-f-v-s) - [LOCATE](#locate) - [INS, DEL, REPLACE, EXTRACT](#ins-del-replace-and-extract) - [FIELD, INDEX, COUNT, DCOUNT](#field-index-count-dcount-and-substrings) - [ICONV and OCONV](#iconv-and-oconv) - [FMT](#fmt-and-masks) - [PRECISION](#precision-and-numbers) - [operators](#operators-and-precedence) - [CALL](#call-subroutines-and-functions) - [COMMON](#common-and-named-common) - [GOSUB](#gosub-return-and-goto) - [INCLUDE](#include-and-insert) - [EQUATE](#equate) - [EXECUTE](#execute-perform-and-capturing) - [CHAIN](#chain) - [errors](#on-error-else-clauses-and-errors) - [@variables](#variables) - [printing](#printer-on-heading-and-footing) - [screens](#input-prompt-and-print-xy) - [SYSTEM](#system-and-status) - [select lists](#select-and-readnext-in-a-program) - [cataloguing](#cataloguing-programs) - [debugging and tests](#debugging-and-tests)
- [3. Queries and reports](#3-queries-and-reports): [verbs](#list-sort-sselect-count-and-sum) - [conditions](#with-and-where) - [sorting](#by-by-dsnd-and-by-exp) - [WHEN](#when) - [BREAK-ON and TOTAL](#break-on-and-total) - [display words](#det-supp-id-supp-heading-and-footing) - [saved lists](#select-save-list-and-get-list) - [Q-files](#q-files-and-translate-in-queries) - [I-descriptors](#i-descriptors-in-queries) - [parameters](#sentences-built-from-text) - [printer](#output-to-a-printer-or-the-spooler) - [reports](#reports) - [old sentences](#converting-old-sentences)
- [4. Running things](#4-running-things): [PROCs](#procs-paragraphs-and-menus) - [phantoms](#phantoms) - [scheduled jobs](#scheduled-jobs) - [spooler](#the-spooler-and-forms-queues) - [TCL commands](#tcl-commands-an-administrator-uses) - [editors](#editors) - [the terminal](#the-terminal-and-term-settings)
- [5. Users, security, operations](#5-users-security-and-operations): [accounts](#accounts-and-logins) - [permissions](#file-permissions) - [passwords](#passwords-and-the-second-factor) - [encrypted fields](#encrypted-fields) - [audit](#audit) - [backups](#backups-and-restore) - [logging](#transaction-logging-and-recovery) - [replication](#replication) - [other languages](#connecting-from-other-languages) - [web](#web-access) - [mail](#mail) - [importing](#bringing-old-files-in)
- [6. What was unsafe, and WebMV's answer](#6-what-was-unsafe-and-webmvs-answer)
- [7. How to convert](#7-how-to-convert)
- [8. A worked conversion](#8-a-worked-conversion), with its [exercises](#exercises)

---

## 1. Data

### Files (data and dictionary portions)

**In multivalue.** A file is made with `CREATE.FILE` (UniVerse, UniData, QM) or `CREATE-FILE` (Pick, D3) with a **modulo** and a type,
and has a data portion and a dictionary portion (`DICT FILE`).

**In WebMV.** A file is made by name and has no sizes. There is no dictionary portion: one **catalog** describes every file of a
database. A file needs no description to hold records; a field with no definition is called by its position (`F1`, `F2`, `F3.2` for the
second value of field 3).

**How to do it in WebMV.** Make the file, then describe its fields when you want names, types and reports. If the records are there
already (imported, or written before anyone described the file), `define` adopts the file and keeps them.

```text
$ wmv catalog define CUSTOMERS --db shop
{"file":"CUSTOMERS","keyspace":40}
```

Read more: [catalog.md](catalog.md), [book chapter 3](book/03-records-and-files.md). Not yet built: a command that deletes a file, and
one that clears a file. Delete the records one by one (`delete orders, id` in a program, or the API).

### Records and ids

**In multivalue.** A record is a string of fields cut by marks, kept under an id (the key). The id is "field 0" in a dictionary and in
`@ID`. Ids are strings, and in most systems case matters unless the file was made without case.

**In WebMV.** The same: a record under an id. The id is text, never empty, at most 4096 bytes, with no control character and no space at
either end. It is not field 0: it is called `ID`, and the first field after it is field 1. An id is kept in **NFC** form, so an accented
letter written as one character or as a letter and a separate accent is one id. Stored and dumped, a record is three nested lists
(fields, values, subvalues), not a string with marks in it.

**How to do it in WebMV.** Write a record under an id, then look at it with `wmv dump` (it prints one record a line, in the order of
the ids):

```text
$ wmv dump --key-file d/system.master d/shop --file CUSTOMERS
{"id":"C1001","fields":[[["Zürich Bikes"]],[["CA"]],[["555-0100"],["555-0123"]],[["shop"],["mobile"]]]}
{"id":"C1002","fields":[[["Acme Tools"]],[["NY"]]]}
{"id":"C1003","fields":[[["Blue Fox"]],[["CA"]]]}
```

Read the lists as field, value, subvalue: field 3 of `C1001` holds two values. A record can be given the next sequential id by the API
(`POST /dbs/{db}/files/{file}/records`). `wmv db check-ids NAME` lists ids that break the rules. Read more: [catalog.md](catalog.md),
[queries.md](queries.md) (record ids are NFC).

### Dynamic arrays and the marks

**In multivalue.** A dynamic array is a string with three marks: the field mark (`@FM` / `@AM`), the value mark (`@VM`) and the
subvalue mark (`@SVM` / `@SM`). Some systems add a text mark (`@TM`).

**In WebMV.** The same, with other names: the constants `fm`, `vm`, `sm` and `tm` (the `@` forms are gone). The mark bytes differ from
those of an older system (`0x1C` to `0x1F` and `0x1A`), so a file is **imported**, not opened as it is. A record that already holds one
of those bytes in its text is skipped by the import and named.

**How to do it in WebMV.** Use the marks as you did:

```text
$ wmv basic run programs/marks.bas
Zürich Bikes
555-0123
3 2
3
Retail CA
CA
NV
```

The program is:

```text
// A dynamic array: fields cut by fm, values by vm
rec = 'Zürich Bikes':fm:'CA':fm:'555-0100':vm:'555-0123'
print rec<1>
print rec<3, 2>
print dcount(rec, fm):' ':dcount(rec<3>, vm)
rec<3, 3> = '555-0177'
print dcount(rec<3>, vm)
ins 'Retail' before rec<2>
print rec<2>:' ':rec<3>
del rec<2>
print rec<2>
rec = replace_at(rec, 2, 0, 0, 'NV')
print rec<2>
end
```

For a file whose fields have names, a program reads `order.status` and `order.lines[2].item` instead of `rec<3>` and
`rec<5, 2>`; see [open, read, write and delete](#open-read-write-and-delete). Read more: [importing-from-sd.md](importing-from-sd.md),
[basic.md](basic.md).

### Multivalues, subvalues and associations

**In multivalue.** A field can hold several values, and a value several subvalues. Multivalued fields that line up (a part number, its
quantity and its price) form an **association** with a controlling field and dependent fields.

**In WebMV.** A field is `single`, `multi` (a list of values) or `multi2` (values that hold subvalues). Fields that belong together form
a **group**: they keep their values in step, and a program or a query reads the group as rows. A group whose lists are of unequal
length is padded with empty values when read, never refused. A multivalued field with subvalues that is in no group is imported as the
only member of a group of its own.

**How to do it in WebMV.** Declare the group when you describe the fields: the fields share a `--group` name.

```text
$ wmv query run 'LIST CUSTOMERS NAME CONTACT.PHONE CONTACT.PHONE_KIND' --db shop
ID     Name          PHONE               PHONE_KIND
-----  ------------  ------------------  ------------
C1001  Zürich Bikes  555-0100, 555-0123  shop, mobile
C1002  Acme Tools
C1003  Blue Fox
3 record(s) listed
```

A column of a group is written with the group's name in front (`CONTACT.PHONE`); the query says so when you forget. In a program the
group is a list of rows: `for each row in rec.contact` and `row.phone`. Read more: [catalog.md](catalog.md) (Shape, groups),
[book chapter 4](book/04-describing-your-data.md).

### Dictionaries and their item types

**In multivalue.** A dictionary has one item for each field, with a type: `D` (data, with a position, a conversion, a heading, a
format and a single or multivalued flag), `I` or `V` (a calculated value), `A` and `S` (the older forms of `D` and of a calculated
value), `C` (a calculated item in one system), `X`, `PH` (a phrase), `L` (a link or a list of fields). Each file has its own dictionary.

**In WebMV.** One catalog for the database, with four kinds of item: a **stored field** (a name, a type, rules and one position), a
**reference** (a field that holds the id of a record in another file, with a name each way), a **group** and a **computed field** (a
formula). The types `A`, `S` and `C` are gone. Headings and widths belong to the field or to a report. A field has one name, and a
second view of the same data is a computed field. Nothing is enforced until you ask.

**How to do it in WebMV.** Describe fields with `wmv catalog field`, and import an old dictionary with `wmv conv --dict`:

| SD dictionary item | In WebMV |
|---|---|
| `D` at position n | one stored field at position n, named after the item (dots become `_`) |
| `I` (calculated) | a computed field marked `needs review`, with the expression kept as written (one that does not compile is kept with its error) |
| `PH`, `X`, `A`, `S`, `C` | listed in the report, never created |
| `TRANS(...)` in an `I`, and an `L` item | a reference suggestion in the report |

Part 7 has the whole table of what the import makes. Read more: [catalog.md](catalog.md), [importing-from-sd.md](importing-from-sd.md).

### Conversions, correlatives and F-correlatives

**In multivalue.** A conversion code in a dictionary item (`D4/`, `MD2`, `MCU`, `MT`) turns the stored form into the shown form. A
correlative (`A`, `F`, `TRANS`, a `G` group extract) works a value out from the record or from another file. An F-correlative is a
small stack program over the fields (`F;2;3;*`).

**In WebMV.** A **type** does the work of the code: `number(2)`, `date`, `time`, `integer`, `text`, `boolean`. A **reference** replaces
`TRANS`: a query follows it with the dot, in either direction, with no join. A **computed field** replaces an I-type and an
F-correlative: a formula in BASIC with the record's fields written by name. A formula is safe: it reads the record, its groups and the
records its references lead to, and it cannot write, call or print.

**How to do it in WebMV.** Declare the formula once; a query reads it like any field.

```text
$ wmv catalog computed ORDERS AMOUNT_X2 --formula 'amount * 2' --type 'number(2)' --db shop
{"file":"ORDERS","field":"AMOUNT_X2","id":7,"pos":0}
$ wmv query run 'LIST ORDERS AMOUNT AMOUNT_X2' --db shop
ID    AMOUNT  AMOUNT_X2
----  ------  ---------
O1    100.00     200.00
O2    250.50     501.00
O3     75.25     150.50
3 record(s) listed
$ wmv catalog computed ORDERS UP_CUSTOMER --formula 'upcase(customer.name)' --type text --db shop
{"file":"ORDERS","field":"UP_CUSTOMER","id":8,"pos":0}
$ wmv query run 'LIST ORDERS UP_CUSTOMER' --db shop
ID    UP_CUSTOMER
----  ------------
O1    ZÜRICH BIKES
O2    ZÜRICH BIKES
O3    BLUE FOX
3 record(s) listed
```

A virtual formula is worked out when it is read; `--stored` keeps the answer in the record (it is refused for a formula that reads the
clock or follows a reference). In a query, `EVAL "formula"` after the file name is an ad-hoc column. A formula over the values of a
group, and one through a reference to a list, do not all evaluate yet: [catalog.md](catalog.md) lists what is not built. Read more:
[catalog.md](catalog.md) (Formulas), [basic.md](basic.md).

### Names: dots, case and aliases

**In multivalue.** Names are written with dots (`ORDER.DATE`, `CUST.NO`), in upper case; most systems fold case in a name. One position
can have several names (aliases), each its own dictionary item.

**In WebMV.** A name holds letters, digits and `_` (`ORDER_DATE`). The dot means only "a member of" (`session.user`, `order.status`). A
BASIC name has one spelling in lower case (two spellings of one name are an error). Catalog names, record ids and collection keys are
exact. A field has **one name**; a second view of the same data is a computed field. A name that is a word of the query language
(`TOTAL`, `BY`, `WHERE`, `NO`, `LIMIT` ...) cannot be a field name, and the message says so. The import renames each dotted name and
lists every rename.

**How to do it in WebMV.** Write `ORDER_DATE` where you wrote `ORDER.DATE`. A sentence that still writes the dot is told the new name,
and `wmv basic convert` rewrites the dotted names of a program. Words and file names in a query sentence are not case-sensitive; a
value inside quotes is exact, unless the field was declared case-blind (`--ci`). Read more: [catalog.md](catalog.md),
[queries.md](queries.md).

### Type-less data and the catalog's types

**In multivalue.** Any field holds any text. A conversion code is a hint for output only, and nothing checks what is stored. A date
that is `soon` is stored and found later by a report that is wrong.

**In WebMV.** Typeless data is still allowed: describe nothing, and a field is a position. A described field has a **type**, and a value
that does not fit it is **invalid**: stored as it was written, found with `IS INVALID`, counted by `wmv catalog check`. An invalid
value is never guessed at: arithmetic with it gives Invalid, and every comparison is false. A field you mark `checked` refuses a bad
write. Checking is **off for what you import**, and you turn it on field by field once the data is clean.

**How to do it in WebMV.** Add a rule, check, then enforce. The rules are `--required`, `--unique`, `--allowed a,b,c` and `--regex`.

```text
$ wmv catalog field ORDERS PRIORITY --type text --allowed low,high --db shop
{"file":"ORDERS","field":"PRIORITY","id":9,"pos":7}
$ wmv catalog checked ORDERS PRIORITY on --db shop
{"file":"ORDERS","field":"PRIORITY","checked":true}
$ wmv catalog check ORDERS --db shop
catalog check ORDERS: 3 record(s), 0 violation(s)
```

`catalog check` exits with status 1 when anything is wrong, so a script can test it. A field cannot be checked while it has a
violation. Read more: [catalog.md](catalog.md), [book chapter 4](book/04-describing-your-data.md).

### Dates, times and money

**In multivalue.** A date is stored as a day number (day 0 is 31 December 1967 in most systems), a time as seconds since midnight, and
money as a scaled integer (`449.99` stored as `44999` with conversion `MD2`). A program adds a number to a date.

**In WebMV.** A date is stored as digits `YYYYMMDD`, a time as `HHMMSSCC`, a datetime as `YYYYMMDDHHMMSSCC` **in UTC**; they are shown
as ISO 8601 (`2026-11-23`). Money is an exact decimal with a fixed number of places: `number(2)` holds `449.99`, and a value with
more places than the field is an error (`sys.data.scale`), never rounded. Adding a number to a date is refused, with the functions to
use. `$LEGACY_FORMS` (a mode that kept the old forms) is a compile error (B0263).

**How to do it in WebMV.** Use `add_days`, `add_months`, `days_between`, `day_number` and `iso_date`; compare a date with a date or
with text that names one. A date in a query is written in quotes as ISO text, or with `TODAY`:
`WHERE ORDER_DATE >= TODAY - 30`, `WHERE ORDER_DATE IN LAST MONTH`. The database has a time zone (`wmv catalog timezone`) that
decides what "today" is. Read more: [catalog.md](catalog.md), [basic.md](basic.md), [queries.md](queries.md).

### Text: bytes, case and order

**In multivalue.** Text is single-byte (`NLS` adds a map in some systems). Sorting is by byte value, left-justified or right-justified
by the dictionary. A search for `Z*` finds names that start with Z.

**In WebMV.** Text is UTF-8; `len` counts characters (`Zürich` has six). Text sorts by the Unicode collation (`a` before `A`, accented
letters beside their base letters). A **number** field sorts by value; a **text** field that holds numbers (`file2`, `Room 10`, `v1.9`)
sorts by value too when you say `BY field NATURAL`, or mark the field `--natural`. `=` is exact: `*` and `?` are ordinary
characters, and `LIKE "Z%"` is the pattern form. An import reads UTF-8 by default and `--from latin1` converts single-byte text.

**How to do it in WebMV.** Look at the text of an old file first (`wmv dump --sd FILE`); a file in another code page comes out wrong
without a warning. In BASIC, `sort(list, 'code')` gives the order of character codes, and `'natural'` the natural order. Read more:
[queries.md](queries.md) (how text is ordered), [importing-from-sd.md](importing-from-sd.md).

### Q-pointers and remote files

**In multivalue.** A Q-pointer (or an `F` / `Q` item in the VOC) makes a file of another account, or another place, appear as a file
of this one.

**In WebMV.** Nothing like it. A reference stays inside one database, and each database has its own key, its own people and its own
grants. A program reaches another database only through the HTTP API, with a token that belongs to one person, one database and one
role, expires, and is never admin.

**How to do it in WebMV.** Put the files that must be joined in one database. To read another database from a program, use the API
(see [connecting from other languages](#connecting-from-other-languages)). Read more: [security.md](security.md), [api.md](api.md).

### Distributed files and part files

**In multivalue.** A distributed file (UniVerse, D3's partitioning) presents several part files as one, split by a rule on the id.

**In WebMV.** Not yet built. A file lives in one database, and the database file holds up to 16 TiB; `wmv limits` says what each
limit is and what happens at it.

**How to do it in WebMV.** Use one file. [limits.md](limits.md) has the numbers.

### File sizing and resizing

**In multivalue.** A hashed file has a modulo, a separation, a hash type, groups and overflow. A file that is badly sized is slow, and
`RESIZE`, `ANALYZE.FILE` and `FILE.STAT` find and fix it.

**In WebMV.** There are no sizes, caches or loads to choose: files size themselves. There is no `RESIZE`, no group and no overflow to
watch. The only thing to look after is an index, and an index never changes an answer, only how fast it is found.

**How to do it in WebMV.** Nothing to do. To prove that every index equals what a scan gives (with the server stopped), run
`wmv catalog verify-indexes`. Read more: [catalog.md](catalog.md), [book chapter 3](book/03-records-and-files.md), [limits.md](limits.md).

### Secondary indexes

**In multivalue.** An index is made with `CREATE.INDEX` / `BUILD.INDEX` (UniVerse), `CREATE-INDEX` (D3, jBASE) or `MAKE.INDEX` (QM),
on a field, and `SELECT ... WITH` uses it. Some systems need the index rebuilt after a bulk change.

**In WebMV.** A reference field and a `unique` field are indexed automatically. Any other field is indexed with one command, and the
index is kept in step in the same commit as the data, by whichever program writes. A query uses an index when it narrows the search; it
does not choose by statistics. An index never changes an answer.

**How to do it in WebMV.** Index the field, and ask the query how it ran:

```text
$ wmv catalog index ORDERS STATUS --db shop
{"file":"ORDERS","field":"STATUS","index":"ready"}
$ wmv query run 'LIST ORDERS STATUS WHERE STATUS = "OPEN"' --explain --db shop
{"file":"ORDERS","strategy":"index","candidates":[{"kind":"equality","field":"STATUS","probe":2,"probe_capped":false,"chosen":true,"note":""}],"base_file_probe":3,"base_file_probe_capped":false,"every_candidate_rechecked":true,"materialised_sort":false,"notes":["equality on STATUS gave 2 candidate(s)"]}
```

`--off` removes an index; `--no-index` on a query runs it without indexes, which is how to check one. The blind index for fast
equality on an encrypted field is not built yet (equality works, but scans). Read more: [catalog.md](catalog.md),
[queries.md](queries.md).

### Triggers

**In multivalue.** A trigger is a subroutine that the file calls before a write (UniVerse, UniData, jBASE, QM, SD), to check or change
a record.

**In WebMV.** A rule of the catalog does the common work: a `checked` field refuses a value that does not fit its type, is not one of
`--allowed`, breaks `--required`, `--unique` or `--regex`, or refers to a record that is not there. A checked reference also refuses
the delete of a record that others point at (there is no cascade). A form's `save` handler runs before the write, inside its
transaction, and may refuse or change the values. Code that you attach to a file for every writer (the `SET_TRIGGER` statement, code
on events) is **not yet built**.

**How to do it in WebMV.** Declare the rule in the catalog, as above. A program that breaks it stops with a code you can catch:

```text
$ wmv basic run programs/refused.bas --db shop
record.invalid: A trigger refused the change: ORDERS O1: PRIORITY holds 'urgent', which is not one of low, high at line 4 of refused
  called from refused line 4
```

A delete of a record that others point at is `sys.trigger.refused`. Read more: [catalog.md](catalog.md),
[book chapter 7](book/07-basic-with-data.md), [api.md](api.md) (forms and handlers).

### Select lists and saved lists

**In multivalue.** `SELECT` makes an active list of ids (numbered 0 to 9), `READNEXT` takes them one at a time, and `SAVE-LIST`,
`GET-LIST`, `FORM.LIST` and `DELETE.LIST` keep a list in a file (`&SAVEDLISTS&`, `POINTER-FILE`).

**In WebMV.** In a program, `select f` and `readnext` still run, and there are two shorter forms: `select(order in orders where ...)`
gives a list of ids, and `for each order in orders where ...` walks the records. In a query, `SELECT file WHERE ... TO name` makes a
named list that the **server** holds for 24 hours for the person who made it (at most 20 in a database; a 21st lets go of the
person's own least recently used, and a person's lists together hold a fixed share of the server's memory), and `USING name` reads
it. A list can also be **kept** in the database: `POST /dbs/{db}/results/{id}/save` keeps the answer of a `SELECT ... TO name`, and
`USING name` reads it after a restart, saying `"from_kept": true`. In a program the list `select` leaves active, and every list `savelist` keeps, is
charged to the run's memory (`run.memory`) until `clearselect`, `readlist`, `deletelist` or a new list takes it out. Numbered lists
and `getlist 'x' to 2` are refused.

**How to do it in WebMV.** In a program:

```text
$ wmv basic run programs/selectlist.bas --db shop
C1001
C1002
C1003
["O1"]
O2 250.50
O1 100.00
```

The program is:

```text
// SELECT and READNEXT, and the shorter way
select customers
loop
   readnext id else exit
   print id
repeat
ids = select(order in orders where order.status = 'OPEN')
print ids
for each order in orders where order.amount > 80 by order.amount desc
   print order.id:' ':order.amount
next order
end
```

On the command line each `wmv query` is its own process, so a query list is gone by the next command; use the API for lists:

```text
$ wmv query run 'SELECT ORDERS WHERE STATUS = "OPEN" TO open.orders' --db shop
2 record(s) selected to open.orders
$ wmv query run 'LIST ORDERS AMOUNT USING open.orders' --db shop
query.list_missing: there is no select list open.orders (a held list may have expired; keep a held result with POST /dbs/{db}/results/{id}/save)
```

Read more: [queries.md](queries.md), [basic.md](basic.md).

### The VOC, the MD and the account

**In multivalue.** The VOC (UniVerse, UniData, QM, SD) or the master dictionary (Pick, D3) is one file of mixed records: verbs, files,
pointers, sentences, paragraphs, phrases, menus and settings. An **account** is a place with its own VOC, files and users.

**In WebMV.** There is no VOC. Each job has its own home, one kind of thing each:

| In the VOC | In WebMV |
|---|---|
| verbs and keywords | part of the language and of the query grammar |
| file entries and pointers | the **catalog** |
| catalogued programs | the **deployment**: the project's `.bas` files |
| sentences and paragraphs | saved queries, and jobs |
| phrases | named column lists |
| menus | apps |
| an account | a **database**, with three roles of person: admin, developer and user, and grants for each file |

**How to do it in WebMV.** One database holds the files of one application and the people who use it. `wmv db create NAME` makes it.
The old rule "one kind of record in each file" holds for the system's own storage too: the file's description is one record. Read more:
[catalog.md](catalog.md), [api.md](api.md) (projects), [security.md](security.md) (section 4), [studio.md](studio.md).

---

## 2. BASIC

### OPEN, READ, WRITE and DELETE

**In multivalue.** `OPEN 'ORDERS' TO F ELSE ...` gives a file variable; `READ R FROM F, ID THEN ... ELSE ...` reads a record,
`WRITE R ON F, ID` and `DELETE F, ID` change one. `RELEASE` frees a lock.

**In WebMV.** There is nothing to open: a file is named where it is used, by the catalog's name. `open`, `read x from f, id`, `exists`,
`delete f, id else ...` and `write ... on error` are compile errors that name the new form (B0258, B0259), and `wmv basic convert`
writes it. `read(orders, id)` is a **record value** that knows its catalog: `order.amount`, `order.customer.name` (follows a
reference), `order.lines` (a group's rows). A record that is not there is the error `record.missing`, not an empty string.

**How to do it in WebMV.**

```text
$ wmv basic run programs/readwrite.bas --db shop
OPEN 100.00
Zürich Bikes
2 HELMET-L
0
SHIPPED
0
record.missing
```

```text
// Read, change, write, delete: no OPEN
order = read(orders, 'O1')
print order.status:' ':order.amount
print order.customer.name
print order.lines..count:' ':order.lines[2].item
print has(orders, 'O9')
order.status = 'SHIPPED'
write order to 'O9'
print read(orders, 'O9').status
delete orders, 'O9'
print has(orders, 'O9')
try
   x = read(orders, 'O9')
catch 'record.missing' as err
   print err.code
end try
end
```

`has(f, id)` is 1 or 0. `write order` writes the record to its own file and id, and is `record.conflict` when the stored record
changed after it was read; `write order to 'O9'` creates it (`record.duplicate` when it exists). `read_or_new(orders, id)` is the
record, or an empty one that does not exist until it is written. A file that has no described fields stays positional: `r<1>`. A
record read by position from a described file is refused and the message names the field to write. Read more: [basic.md](basic.md)
(Records by name), [book chapter 7](book/07-basic-with-data.md).

### READV and WRITEV

**In multivalue.** `READV V FROM F, ID, 3` reads one field; `WRITEV V ON F, ID, 3` writes one.

**In WebMV.** Read the record and take the field by name: `read(orders, id).status`. To change one field, change it on the record and
`write` it; the write is checked as a whole, and the record's ETag keeps another writer's change from being lost. `REC<FILE::FIELD>`
(a field read by its catalog name, without reading the record) is not built.

**How to do it in WebMV.** See the program above (`order.status = 'SHIPPED'`, then `write order`). Over the API, `PATCH` changes only
the fields sent. Read more: [basic.md](basic.md), [api.md](api.md).

### READU, WRITEU, RELEASE and lock waits

**In multivalue.** `READU` reads and locks a record; `READL` is a shared lock; `LOCKED` runs when another process holds it; `WRITEU`
keeps the lock, `WRITE` and `RELEASE` free it. `LOCK n` is a task lock. `LIST-LOCKS` / `LISTU` shows them and `UNLOCK` frees one.

**In WebMV.** `readu`, `readl`, `writeu`, `release`, `locked`, `begin transaction` and `commit` are compile errors (B0260). The default
is **optimistic**: no lock is held between reading and saving, and a write says what it expects. Work that must not be interrupted goes
in a `transaction` block. A write inside the block that meets a record another session holds **waits** (up to 5 seconds) and then
raises `sys.lock.timeout`, which a program can catch; two sessions that wait for each other get `sys.lock.refused` at once. Where a
program must lock across requests, the API has locks: a lock belongs to the session or token, waits a stated time (`423 lock.timeout`)
and is gone when the session ends. A restart leaves no locks. A lock that a program held across other work has no equal:
`wmv basic convert` lists it for a person.

**How to do it in WebMV.** See [transactions](#transactions) for the block, and `POST /dbs/{db}/locks` with
`{"file","id","mode":"shared|update|file","wait_seconds"}` for a lock across requests. `GET /dbs/{db}/locks` lists the locks (and so
replaces `LISTU` for locks). Read more: [basic.md](basic.md), [api.md](api.md) (Locks, ETags).

### Transactions

**In multivalue.** `BEGIN TRANSACTION` ... `COMMIT` / `ROLLBACK` (UniVerse, UniData, jBASE, QM) group writes. In most systems a
failure half-way left half an update.

**In WebMV.** `transaction` ... `end transaction`: reaching `end transaction` commits every write inside; `rollback` undoes them and
leaves the block; an error leaves it undone; `return`, `exit` and `continue` commit on the way out. A block inside another joins it.
The database commits through a log that is checked when it opens. Over the API, `POST /dbs/{db}/batch` applies many writes, all or
none, each with its own precondition.

**How to do it in WebMV.**

```text
$ wmv basic run programs/tx.bas --db shop
saved
```

```text
// A transaction: both writes happen, or neither
try
   transaction
      order = read(orders, 'O3')
      order.status = 'PAID'
      write order
      customer = read(customers, 'C1003')
      customer.state = 'NV'
      write customer
   end transaction
   print 'saved'
catch 'record' as err
   print 'refused: ':err.code
end try
end
```

A write that is refused by a checked rule inside the block undoes every write of the block. Read more: [basic.md](basic.md),
[api.md](api.md) (Batches).

### MATREAD and dimensioned arrays

**In multivalue.** `DIM A(10)`, `MATREAD A FROM F, ID` and `MATWRITE` put a record in a numbered array, and `MAT A = ''` clears it.

**In WebMV.** `dim`, `mat`, `matread`, `matwrite`, `matparse` and `matbuild` are removed (B0201). A record is one value in a program,
and its fields have names. Where the old program used the array as a list, use a **list** (`['a', 'b']`) or `split`; where it used
fields by number, use the **record value**; where it kept named items, use a **collection** (`{ size: 3, tags: ['a', 'b'] }`).
`wmv basic convert` lists each one, because the shape of the data decides which.

**How to do it in WebMV.**

```text
rec = read(customers, 'C1001')
print rec.name
for each row in rec.contact
   print row.phone:' ':row.phone_kind
next row
```

Read more: [basic.md](basic.md) (Collections and lists), [book chapter 7](book/07-basic-with-data.md).

### Extraction and assignment `<f, v, s>`

**In multivalue.** `R<2, 3>` reads value 3 of field 2, `R<2, 3> = X` replaces it, `R<-1> = X` appends a field, and `R<2, 0, 1> = X`
inserts a value.

**In WebMV.** The same on a value that holds a dynamic array: `s<f, v, sv>` reads and assigns. `extract(s, f, v, sv)` is removed (write
the `<f, v, s>` form). For an described file, write the field by name (`order.status`).

**How to do it in WebMV.** See the `marks.bas` program under [dynamic arrays](#dynamic-arrays-and-the-marks). Read more:
[basic.md](basic.md).

### LOCATE

**In multivalue.** `LOCATE X IN LIST<1> BY 'AL' SETTING P THEN ... ELSE ...` finds a value, or the place to insert it in a sorted
list. The syntax differs between systems.

**In WebMV.** `locate` is removed (B0190). `find(list, value [, mark])` gives the position, and **0 when the value is absent** (an
unsorted `LOCATE` gave the end of the list). `insert_sorted(list, value [, order])` inserts in place, and `insert_at(list, value,
order)` gives the place. The orders are `'text'` (the collation), `'code'` (character code, SD's way), `'number'` and `'natural'`, each
with a `.desc` form. `wmv basic convert` rewrites the forms it can, and lists a `LOCATE` whose position is used on a miss.

**How to do it in WebMV.**

```text
$ wmv basic run programs/strings.bas
y
4
3
2
0
3
amber
abc bcd ef
ABC 6
a-b-c
["Apple","fig","pear"]
```

```text
// Text and list functions
print field('x/y/z', '/', 2)
print index('banana', 'an', 2)
print occurrences('banana', 'a')
colours = 'red':fm:'green':fm:'blue'
print find(colours, 'green')
print find(colours, 'pink')
print count(colours, fm)
colours = insert_sorted(colours, 'amber')
print left(colours, 5)
print left('abcdef', 3):' ':mid('abcdef', 2, 3):' ':right('abcdef', 2)
print upcase('abc'):' ':len('Zürich')
print join(split('a,b,c', ','), '-')
print sort(['pear', 'Apple', 'fig'], 'text')
end
```

Read more: [basic.md](basic.md) (One way to write each thing).

### INS, DEL, REPLACE and EXTRACT

**In multivalue.** `INS X BEFORE R<2>`, `DEL R<2>`, `R = REPLACE(R, 2, 0, 0; X)` and `EXTRACT(R, 2, 1, 1)` change and read a dynamic
array. `CHANGE` and `SWAP` replace text.

**In WebMV.** `ins` and `del` still run (see `marks.bas`). The five-argument `replace` is `replace_at(s, f, v, sv, new)`; the
three-argument `replace(s, old, new)` replaces every occurrence of text (it is `change`). `extract(...)` is the `<f, v, s>` form;
`change`, the `swap()` function (write `replace(s, old, new)`) and `pwr` are gone. Lists have `add`, `remove`, `split`, `join`, `find` and `sort`.

**How to do it in WebMV.** See the `marks.bas` and `strings.bas` programs above. Read more: [basic.md](basic.md).

### FIELD, INDEX, COUNT, DCOUNT and substrings

**In multivalue.** `FIELD(S, '/', 2)`, `INDEX(S, 'an', 2)`, `COUNT(S, 'a')` (occurrences), `DCOUNT(S, '/')` (pieces), and the
substring forms `S[1, 3]`, `S[2]`, `S[3, 'x', 1]`.

**In WebMV.** `field`, `index` and `dcount` are as before. The two-argument `count(s, part)` is renamed `occurrences(s, part)`
(B0208); `count(x [, mark])` now counts the **elements** of a list, a collection or a dynamic array cut at a mark. The substring
forms are removed (B0191): `left(s, n)`, `mid(s, start [, n])`, `right(s, n)` and `field`. `len` counts characters.

**How to do it in WebMV.** See `strings.bas`. `wmv basic convert` rewrites every old call exactly.

### ICONV and OCONV

**In multivalue.** `OCONV(X, 'D4/')` turns a stored form into text, `ICONV(T, 'D4/')` the other way. The codes: `D` (dates), `MT`
(times), `MD` and `MR` (decimals, with scaling), `MC` (character changes, `MCU` upper, `MCL` lower, `MCT` title, `MCN` numeric), `ML`,
`MR` and `MASK` (left, right, mask), `G` (group extract), and a dozen more.

**In WebMV.** Code strings are removed (B0198). **`parse(text, kind)`** is the way in (what a person typed into the stored form) and
**`format(value, name, options)`** the way out. A **type** in the catalog already decides how a value is stored, compared, sorted and
shown, so most codes of a dictionary disappear. A value that `parse` cannot read is an **Invalid value**, not a stop and not a zero.
`wmv basic convert` rewrites the common codes with a literal code and lists the rest.

| Code | In WebMV |
|---|---|
| `D`, `D4/`, `D2-` ... | `format(d, 'date.short')`, `'date.long'`, `'date.iso'`, or a pattern such as `'dd/mm/yyyy'` |
| `MT`, `MTS`, `MTH`, `MTHS` | `format(now(), 'hh:mi')`, `'hh:mi:ss'` (24-hour), `'hh:miam'`, `'hh:mi:ssam'` (12-hour with AM / PM) |
| `MD2`, `MD2,` | `format(x, decimals = 2)` for a stored decimal; `format(x / 100, decimals = 2)` for a scaled integer a program made; `thousands = true` for the comma |
| `MCU`, `MCL`, `MCT` | `upcase(s)`, `downcase(s)`; a display pattern `title` on the field |
| `ML`, `MR`, `L#n`, `R#n`, `C#n` | `format(x, width = n, align = 'left' / 'right' / 'center')` |
| `ICONV(T, 'D4/')` | `parse(t, 'date')` (ISO, and the session's short and long forms), or `parse(t, 'date', 'dd/mm/yyyy')` |
| `ICONV(T, 'MD2')` | `parse(t, 'number(2)')` |
| `G1*1` and the rest | `field(s, delimiter, n)`, or a computed field |

**How to do it in WebMV.**

```text
$ wmv basic run programs/convert.bas
20261224
12/24/2026
December 24, 2026
2026-12-24
24/12/2026
15053000
3:05 PM 15:05:30
1234.50
$1,234.50
[7     ]
[   abc]
000042
25.5%
<invalid: 02/30/2026>
3.142857
3.14
3.1429
invalid values: 0 read, 1 made, 0 written
```

```text
// Conversions in and out
d = parse('2026-12-24', 'date')
print d
print format(d, 'date.short')
print format(d, 'date.long')
print format(d, 'date.iso')
print format(d, 'dd/mm/yyyy')
t = parse('15:05:30', 'time')
print t
print format(t, 'time.short'):' ':format(t, 'time.iso')
print format(1234.5, decimals = 2)
print format(1234.5, 'money')
print '[':format(7, width = 6, align = 'left'):']'
print '[':format('abc', width = 6, align = 'right'):']'
print format(42, width = 6, fill = '0')
print format(0.255, 'percent')
print parse('02/30/2026', 'date')
print 22 / 7
precision 2
print 22 / 7
print round(22 / 7, 4)
end
```

Note what the first lines show: `parse` gives the **stored** form (`20261224`, `15053000`), and `format` shows it. The date `02/30/2026` is
not a date, so it is Invalid and prints as `<invalid: ...>`, and the run ends with a count of the invalid values it met. Names of months
and days come from the session's language, which is English today. Read more: [basic.md](basic.md) (Formats, parsing and Invalid
values).

### FMT and masks

**In multivalue.** `FMT(X, 'R2#10')` and the mask after a value (`X 'L#12'`) set width, justification, decimals and fill.

**In WebMV.** `fmt` and a mask after a value are removed (B0199, B0182). `format` takes keyword options: `decimals = n`, `width = n`,
`align = 'left' | 'right' | 'center'`, `fill = '0'`, `thousands = true`, `negative = 'minus' | 'parentheses'` and `currency = true`. A
name or option written as a literal is checked when the program compiles (`format(x, 'mony')` is an error with the nearest right
word). A value cut to fit its `width` loses its end, so a fixed-width column never grows, and `width` counts display columns (an East
Asian character takes two).

**How to do it in WebMV.** `fmt(x, 'R2#10')` is `format(x, decimals = 2, width = 10)`. See `convert.bas`. A string with values inside
it can be written `$'Order {id} total {format(total, decimals = 2, width = 8)}'`. Read more: [basic.md](basic.md).

### PRECISION and numbers

**In multivalue.** `PRECISION n` sets the number of decimals kept after each step; arithmetic is floating point or fixed point by
system, and money is usually kept as a scaled integer.

**In WebMV.** Arithmetic is **exact decimal**: `0.1 + 0.2` is `0.3`. A division that does not come out even keeps its full decimal (28
places). A number is rounded only when it is **shown**, to 6 places; `precision n` changes only how many places a run shows. `round(x,
2)` is the way to a given number of places in the value itself, and `idiv(a, b)` is the whole part of a quotient. A value with more
places than a typed field is the error `sys.data.scale`. `wmv basic convert` lists every `PRECISION`, because it used to round
after each step.

**How to do it in WebMV.** Write `round(x, n)` where the rounding was wanted (see `convert.bas`: `22 / 7` shows `3.142857`, with
`precision 2` it shows `3.14`, and `round(22 / 7, 4)` is `3.1429`). Read more: [basic.md](basic.md).

### Operators and precedence

**In multivalue.** `AND` and `OR` group from left to right at equal precedence in most systems; `**` chains left to right; `#` is
not-equal; `//` is integer division in some systems; `!` and `&` join strings or compare in others; `~=` compares without case.

**In WebMV.** There is one spelling for each operator: `=` `<>` `<` `>` `<=` `>=` `matches` `:` `and` `or` `**`. Mixed `and` / `or`
without parentheses is an error (B0120), and so is a `**` chain (B0121); `and` and `or` stop at the first answer. `//` starts a
comment (whole-number division is `idiv`). `upcase(a) = upcase(b)` replaces `a ~= b`. A comparison is by the kind of the values:
numbers by value (`'10' < '9'` is false), dates as dates, text by the Unicode collation.

**How to do it in WebMV.** `wmv basic lint --fix FILE` adds the parentheses that keep the old meaning, and
`wmv basic explain B0120` explains the code. Read more: [basic.md](basic.md) (One comparison).

### CALL, subroutines and functions

**In multivalue.** `CALL NAME(A, B)` calls a catalogued subroutine; `SUBROUTINE NAME(A, B)` starts one; arguments go by reference;
`DEFFUN` declares a user function.

**In WebMV.** A routine is written the one way, anywhere in a program or a module: `subroutine name(a, b = 5)` ... `end subroutine`, and
`function name(x) as number` ... `return x` ... `end function`. **Arguments go by value**; `byref` on a parameter (of a
subroutine or a function, never a `safe function`) hands its value back to the caller's variable when the routine returns, and
`byval` may be written to say the opposite for the reader. A routine's assigned names are its **own**; `shared name` at the top reaches the program's variables. A
parameter can have a default (`speed = 'STANDARD'`) and a call can name its arguments. `as TYPE` types a parameter or a result. A
program in the project is called by its file name.

**How to do it in WebMV.** The `usemod.bas` program under [COMMON](#common-and-named-common). Read more: [basic.md](basic.md) (Routines).

### COMMON and named common

**In multivalue.** `COMMON /NAME/ A, B` shares variables between programs that are called one from another, for the life of the
process.

**In WebMV.** `common` and `clearcommon` are removed (B0202). Share state through the **module-level variables of a module** (`use
name`; its routines reach them with `shared`) or through session values. `WebMV basic convert` lists each one, because which
program owns each variable, and for how long it lives, decides the module.

**How to do it in WebMV.** Write the module once, and `use` it:

```text
$ wmv basic run programs/usemod.bas --project programs --db shop
20
12
Hello, Ann
```

```text
// A module: what INCLUDE, COMMON and a catalogued subroutine did
const rate = 20
total = 0

function vat_of(x) as number
   return x * rate / 100
end function

subroutine add_to_total(n)
   shared total
   total = total + n
end subroutine

subroutine greet(who)
   print 'Hello, ':who
end subroutine
```

```text
// Use the module
use helpers
print vat_of(100)
call add_to_total(5)
call add_to_total(7)
print total
call greet('Ann')
end
```

(The module is `programs/helpers.bas`; `--project programs` is where `use` and `call` look.) Read more: [basic.md](basic.md).

### GOSUB, RETURN and GOTO

**In multivalue.** `GOSUB LABEL` runs an internal subroutine in the same program and `RETURN` comes back; `GOTO`, `ON n GOSUB` and
labels move about.

**In WebMV.** `gosub`, `goto`, `on ... gosub` and labels are removed. A block that you entered with `GOSUB` and left with `RETURN` is a
`subroutine` that you `call`; a `GOTO` is a `loop` with `exit` and `continue`, or a routine. The converter turns the first kind into a
call and lists the second for a person.

**How to do it in WebMV.** Run the converter on a copy. This old program has an `OPEN`, a lock, a `LOCATE`, a conversion, a mask and a
`GOSUB`:

```text
OPEN 'ORDERS' TO F ELSE STOP
READU R FROM F, 'O1' LOCKED STOP ELSE STOP
LOCATE 'x' IN R<5> SETTING P ELSE P = 0
PRINT OCONV(@DATE, 'D4/')
CRT FMT(R<4>, 'R2#10')
GOSUB SHOWIT
STOP
SHOWIT:
CRT 'hello'
RETURN
```

```text
$ wmv basic convert old
old/old.bas:1:1: drop the OPEN; the file is named where it is used: OPEN 'ORDERS' TO F ELSE STOP\n -> 
old/old.bas:4:7: write format / parse: OCONV(@DATE, 'D4/') -> format(today(), 'date.short')
old/old.bas:4:13: write today(): @DATE -> today()
old/old.bas:5:1: write print: CRT -> print
old/old.bas:5:5: write the options of format: FMT(R<4>, 'R2#10') -> format(R<4>, decimals = 2, width = 10)
old/old.bas:6:1: make showit a LOCAL SUBROUTINE and CALL it (the block is only ever GOSUBed and ends in RETURN): SHOWIT: -> local subroutine showit
old/old.bas:9:1: write print: CRT -> print
old/old.bas:8:1: write the subroutine without `local`: it keeps the program's names it uses in a `shared` line and closes with `end subroutine`: local  -> 
old/old.bas:2:1: not rewritten [B0260] lock / transaction: the LOCKED clause names a lock held by someone else, which `transaction` does not wait on: it needs a person
old/old.bas:3:1: not rewritten [B0190] LOCATE: P is used outside the THEN part: find gives 0 for a miss where an unsorted LOCATE gave the end of the list
1 file(s), 8 rewrite(s) (nothing written: add --write), 2 item(s) left for a person
  @ variable               rewritten     1   left     0
  CRT / DISPLAY            rewritten     2   left     0
  FMT                      rewritten     1   left     0
  GOSUB                    rewritten     1   left     0
  LOCATE                   rewritten     0   left     1
  OCONV / ICONV            rewritten     1   left     0
  file statement           rewritten     1   left     0
  local routine            rewritten     1   left     0
  lock / transaction       rewritten     0   left     1
```

Without `--write` nothing is changed. The two lines it leaves are the ones that need a person (a lock held over other work, and a
`LOCATE` whose position is used on a miss). Read more: [basic.md](basic.md), [book chapter 6](book/06-basic-from-the-beginning.md).

### INCLUDE and $INSERT

**In multivalue.** `INCLUDE BP KEYS` or `$INSERT BP KEYS` pastes a record of a file into the program at compile time.

**In WebMV.** `$include` and `$insert` are removed (B0204). A **module** is a file of `const`, `enum`, `function` and `subroutine`
(and statements outside any routine that run once where the module is `use`d). `use name` makes them callable, and the compiler checks
the call. `wmv basic convert` writes `use`.

**How to do it in WebMV.** See `helpers.bas` and `usemod.bas`. Read more: [basic.md](basic.md).

### EQUATE

**In multivalue.** `EQUATE NAME TO VALUE` names a constant.

**In WebMV.** `const name = value` (`equate` is removed, and the converter rewrites it); `enum` gives a set of named integers, used as `status.paid`. Both are
resolved when the program is compiled, and assigning one is an error.

**How to do it in WebMV.** `const rate = 20` (see `helpers.bas`).

### EXECUTE, PERFORM and CAPTURING

**In multivalue.** `EXECUTE 'LIST ORDERS' CAPTURING OUT` runs a TCL sentence and captures its output; `PERFORM` is the same; `RETURNING`
and `SETTING` read the status.

**In WebMV.** A sentence must not be built from text that came from a person. The forms are:
`execute 'LIST orders WHERE amount > :limit' using limit = lim` (a value goes in as a parameter; `execute query` is removed, B0159, and `convert` deletes the word; `execute command name with args` is removed, B0160: write `call name(args)`), and a sentence in which only
**names** are computed: `execute $'LIST {fname} BY {sort_field}'`, where each `{...}` is looked up as a file or a field. `EXECUTE` of
text built from data is an error in any code the API can reach (B0141); a `{...}` where a value goes is refused (B0256). `PERFORM` is
not a statement. **`EXECUTE` of a sentence does not run yet** in a program run by `wmv basic run` or by the server: it stops with
`sys.feature.not_yet_available` (only `wmv basic test` runs it, against answers from the test's `stubs`). Not yet built: `CAPTURING`.

**How to do it in WebMV.** Until it is built, a program selects with `select(...)` or `for each ... where` (see
[select lists](#select-lists-and-saved-lists)), or asks the server for a saved query over the API. Read more: [basic.md](basic.md)
(Names computed while the program runs), [book chapter 18](book/18-coming-from-multivalue.md) (now a pointer to part 8, section 8.8).

### CHAIN

**In multivalue.** `CHAIN 'PROG'` ends this program and starts another in its place.

**In WebMV.** `chain` and `enter` are removed (B0186). Write `call`, and `return`, `stop` or `throw` to leave.

**How to do it in WebMV.** `call other_program(args)`. `wmv basic convert` lists a `CHAIN` for a person.

### ON ERROR, ELSE clauses and errors

**In multivalue.** `READ ... ON ERROR`, `ELSE`, `THEN`, `LOCKED` clauses, `ON ERROR GOTO`, and the `STATUS()` function tell what
happened. `ABORT` ends the program.

**In WebMV.** Errors are **named** and caught by name: `try` ... `catch 'record.missing' as err` ... `finally` ... `end try`, with
`err.code`, `err.message`, `err.field` and `err.line`. A bare `catch` takes the registry's codes (`record.*`, `field.*`,
`permission.*`, `value.*` ...) and never the program's own mistakes (`sys.*`), which still stop the run unless a `catch` names them.
`throw 'shop.credit_limit', 'message'` raises your own code (it may not begin with a code WebMV raises). `abort` is removed: write `stop`
or `throw`. `on error goto` is gone with `goto`. `@EXCEPTION` and an unquoted `catch record.missing` are removed (B0246). Bad data
gives Invalid; bad code stops. `OSWRITE`, `WRITESEQ`, `WRITESEQF` and `WRITEBLK` take `TO`, not `ON` (`oswrite value to path`: `ON` is
refused, B0148, and `wmv basic convert` writes `TO`); a statement that lacks a part it needs, or takes a clause that could never run, is a
compile error (B0147), never dropped.

**How to do it in WebMV.** See `readwrite.bas` and `tx.bas`. A run that stops prints the code, the message and the line, and
`wmv basic explain CODE` explains any code. Read more: [basic.md](basic.md), [book chapter 7](book/07-basic-with-data.md).

### @variables

**In multivalue.** `@DATE`, `@TIME`, `@LOGNAME` / `@USER`, `@USERNO`, `@ID`, `@RECORD`, `@FILENAME`, `@TRUE`, `@FM` and many more.

**In WebMV.** Named values replace them:

| Old | WebMV |
|---|---|
| `@DATE`, `@TIME` | `today()`, `now()` (a date value, a datetime value) |
| `@YEAR4`, `@MONTH`, `@DAY` | `year(today())`, `month(today())`, `day(today())` |
| `@LOGNAME`, `@WHO`, `@USER` | `session.user`; also `session.database`, `session.language` |
| `@FM`, `@VM`, `@SM`, `@TM` | the constants `fm`, `vm`, `sm`, `tm` |
| `@TRUE`, `@FALSE` | `true`, `false` |
| `@ID`, `@RECORD` | the record variable (`order.id`, `order`); in a formula, the fields by name |
| `@SENTENCE`, `@SYSTEM.RETURN.CODE` | the read-only ones with no named form yet still read as before; `@AM`, `@USER.NO` and the writable ones are gone (B0109) |

`wmv basic convert` rewrites each one it can. Read more: [basic.md](basic.md) (Named values).

### PRINTER ON, HEADING and FOOTING

**In multivalue.** `PRINTER ON` sends `PRINT` to the spooler; `HEADING` and `FOOTING` set the page headings; `PRINTER CLOSE` ends the job.

**In WebMV.** `heading`, `footing` and `page` run on the standard output. `printer on` and the print units are **not yet built**: the
statement stops with `sys.feature.not_yet_available` when it is reached, so nothing looks as if it worked. Printer pass-through is a
compile error. A printed answer is made by a **report** (see [reports](#reports)) that goes to a PDF and to a printer an
administrator has named.

**How to do it in WebMV.** Run a deployed report with `wmv report run`, or print it with `wmv report print`. Read more:
[basic.md](basic.md), [reports.md](reports.md).

### INPUT, PROMPT and PRINT @(x, y)

**In multivalue.** `INPUT X` reads a line; `INPUT @(10, 5), X` and `PRINT @(10, 5): 'text'` place text on a screen; `PRINT @(-1)` clears it.
`PROMPT` sets the prompt character; `ECHO OFF` hides the typing.

**In WebMV.** There is no terminal, and no terminal application layer: WebMV is at home on the web, and the terminal world already has
good multivalue systems. `INPUT`, `PROMPT`, `ECHO`, `DATA`, `SCREEN`, `KEYIN`, `@(x, y)`, `@(-n)` and the other terminal statements are
the compile error **B0276**, which names the statement and the way out. A value the program needs is a **parameter**: it is filled by
`wmv basic run FILE --arg VALUE`, by a job's `args` and by an API call. A person's answer is a **form**, in the studio, whose values the
program is given. `print` stays (it is the run's output) and so does `hush`. `wmv basic convert` never drops a terminal line: it lists
each one for a person, and says "this program is a screen: rebuild it as a form" once for a program that is a screen as a whole.

**How to do it in WebMV.**

```text
$ wmv basic run programs/ask.bas --arg Ann
Hello Ann
```

```text
// the name comes in as a parameter, not from a keyboard
subroutine ask(name)
   print 'Hello ':name
end subroutine
```

Read more: [basic.md](basic.md), [studio.md](studio.md).

### SYSTEM() and STATUS()

**In multivalue.** `SYSTEM(n)` answers about the process (printer state, terminal width, the user number); `STATUS()` is the result of
the last statement.

**In WebMV.** The numbered keys are removed (B0106): `system(9)` is an error that asks for a named function. Statements that name
errors replace `status()`; a program that tests `status()` after an `iconv` is listed by the converter. `kernel`, `option`, `pterm`,
`testlock` and `getlocks` are restricted to system programs (B0108). `env(name)` reads `TZ`, `LANG` and `LC_ALL` and answers empty
for any other name.

**How to do it in WebMV.** Use the named values of the table under [@variables](#variables), and `try` ... `catch`.

### SELECT and READNEXT in a program

**In multivalue.** `SELECT F TO 2` and `READNEXT ID FROM 2` walk a list.

**In WebMV.** `select f` and `readnext` run; `select f to 2` and `readnext id from 2` are refused and name `for each`. `getlist` and
`savelist` are refused and name a saved query. See [select lists](#select-lists-and-saved-lists) for the example.

### Cataloguing programs

**In multivalue.** `BASIC BP PROG` compiles, `CATALOG BP PROG` makes it callable by name (locally, directly or globally), and a
failed compile leaves the old version running.

**In WebMV.** The program is a **file**, not a record in `BP`. A project is a directory (`programs/*.bas`, and `forms/`, `queries/`,
`reports/`, `apps/`). `wmv project deploy DIR --db DB` checks the **whole project** and stores it as one **candidate** version;
nothing is stored if any file is wrong. `wmv deployment promote VERSION --db DB` makes it live (`--promote` on the deploy does both).
Rolling back is promoting an older version. One version is live: API calls, jobs and computed fields all use it, and a run that
began before a promotion finishes on the version it began with. A program that borrows rights (`RUNS AS`) or reaches the operating
system (`os`) is **trusted by an administrator, by the digest of its source** (`wmv trust`).

**How to do it in WebMV.**

```text
$ wmv project check proj --db shop
1 program(s), 0 file(s) checked: 0 error(s), 0 warning(s)
$ wmv project deploy proj --promote --db shop
deployed version 1 and made it live (it replaces version 0): 1 programs, 0 files
```

Read more: [basic.md](basic.md) (Programs in a project), [api.md](api.md), [book chapter 15](book/15-projects-and-deployment.md).

### Debugging and tests

**In multivalue.** `DEBUG`, `PDUMP` and the debugger step through a program; there is no standard test tool.

**In WebMV.** `debug` and `pdump` are removed. `wmv basic check` compiles without running (with a code, a line, a column and the fix
for each finding), `wmv basic lint` gives advice, and `wmv basic test` runs a **test program** (its first line is `test 'name'`)
with a frozen clock, a seeded random generator, the program's parameters filled from the sidecar's `args` and an **in-memory** database filled from a file next to it, so it
never touches real data. A language server checks a program as you type in VS Code, Neovim and Emacs.

**How to do it in WebMV.** `wmv basic test tests/NAME_test.bas`; part 8, section 8.10 shows one. Read more: [basic.md](basic.md),
[editors.md](editors.md), [book chapter 21](book/21-testing-your-programs.md).

---

## 3. Queries and reports

### LIST, SORT, SSELECT, COUNT and SUM

**In multivalue.** `LIST` shows records, `SORT` sorts them, `SSELECT` makes a sorted list, `COUNT` counts, `SUM` and `STAT` add.

**In WebMV.** The same words, in one language: `LIST` is the one listing verb (`SORT` and `SSELECT` are refused with the sentence
rewritten), `COUNT` counts records (`COUNT DISTINCT file column` counts different values), and `SUM`, `AVERAGE`, `MIN` and `MAX` give
one number, or one per group with `PER`. `SELECT` makes a named list. The sentence is a view of a JSON tree, so a program never has to
build a sentence out of text.

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS CUSTOMER.NAME ORDER_DATE AMOUNT BY AMOUNT DESC' --db shop
ID    Name          ORDER_DATE  AMOUNT
----  ------------  ----------  ------
O2    Zürich Bikes  2026-04-09  250.50
O1    Zürich Bikes  2026-04-01  100.00
O3    Blue Fox      2026-04-10   75.25
3 record(s) listed
$ wmv query run 'COUNT ORDERS WHERE STATUS = "OPEN"' --db shop
COUNT
-----
    2
1 record(s) listed
$ wmv query run 'SUM ORDERS AMOUNT PER CUSTOMER.STATE' --db shop
CUSTOMER.STATE  SUM(AMOUNT)
--------------  -----------
CA                   425.75
1 record(s) listed
$ wmv query run 'SSELECT ORDERS BY AMOUNT' --db shop
query.removed_keyword: SSELECT was removed: LIST file BY field
  SSELECT ORDERS BY AMOUNT
  ^^^^^^^
  suggestion: LIST file BY field
```

`LIST` with no columns shows the id and every described field in position order. `--format csv` is `--as csv`; a date is ISO and a
boolean `true` or `false`. Read more: [queries.md](queries.md), [book chapter 5](book/05-asking-questions.md).

### WITH and WHERE

**In multivalue.** `WITH FIELD = "X"`, `WITH EVERY`, `WITH NO`, `LIKE "A..."`, `UNLIKE`, `[` and `]` patterns, and `AND` / `OR` taken
left to right.

**In WebMV.** The condition word is `WHERE` (`WITH` is refused, with the sentence rewritten). The tests are `=` `<>` `<` `<=` `>` `>=`,
`BETWEEN low AND high`, `IN ("a", "b")`, `LIKE "Z%"` (`%` any run, `_` one character), `MATCHES REGEX`, `IS EMPTY`, `IS MISSING`,
`IS INVALID`, and a period of dates (`IN THIS MONTH`, `IN LAST 30 DAYS`, `IN MONTH "2026-04"`). `UNLIKE` is `NOT field LIKE`. A
reference is followed with the dot (`CUSTOMER.STATE = "CA"`), and a field is compared with another field of the same record.
Mixing `AND` and `OR` without brackets is refused, and you choose the grouping. Three meanings were made exact, and each says so when
it runs: a field on its own (`WHERE PAID`) is a test only for a boolean field; `f <> x` means no value equals x; `EVERY f = x` needs at
least one value. A value from outside goes in as a parameter, `:name`.

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS AMOUNT WITH STATUS = "OPEN"' --db shop
query.removed_keyword: WITH was retired: write WHERE The same sentence in the new words: LIST ORDERS AMOUNT WHERE STATUS = "OPEN"
  LIST ORDERS AMOUNT WITH STATUS = "OPEN"
                     ^^^^
  suggestion: WHERE
  suggestion: LIST ORDERS AMOUNT WHERE STATUS = "OPEN"
$ wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = :s' --param s=OPEN --db shop
ID    AMOUNT
----  ------
O1    100.00
O3     75.25
2 record(s) listed
```

Read more: [queries.md](queries.md) (Conditions), [book chapter 5](book/05-asking-questions.md).

### BY, BY-DSND and BY-EXP

**In multivalue.** `BY FIELD` sorts ascending, `BY-DSND` descending, `BY-EXP` sorts on each value of a multivalued field (and so lists
a record once for each value).

**In WebMV.** `BY field` ascending, `BY field DESC` descending, `BY field EXPLODE` for each value (`BY-DSND` and `BY-EXP` are refused
with the sentence rewritten). Numbers sort by value, dates by date, text by the Unicode collation; `NATURAL` gives `file2` before
`file10`. `BY` only sorts; it never groups. `LIMIT n` keeps the first n and says so (`SAMPLE` is `LIMIT`).

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS BY LINES.ITEM EXPLODE LINES.ITEM' --db shop
ID    ITEM
----  --------
O3    BELL
O1    BIKE-R56
O1    HELMET-L
O2    LOCK-U
4 record(s) listed
```

Read more: [queries.md](queries.md) (Sorting, limits).

### WHEN

**In multivalue.** `WHEN` limits which values of a multivalued field are shown (UniVerse, UniData, Pick), as `WITH` limits records.

**In WebMV.** `WHEN` filters the values of a **group of the base file**; `WHEN` on a path through a reference is not yet built. To
require that one related record satisfy all of several tests, put them in one `any(... for x in rel)`.

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS LINES.ITEM LINES.QTY WHEN LINES.QTY > 1' --db shop
ID    ITEM       QTY
----  --------  ----
O1    HELMET-L     2
O2    LOCK-U       3
O3
3 record(s) listed
```

The record `O3` is listed with no lines, because `WHEN` limits values, not records; add `WHERE` to limit records. Read more:
[queries.md](queries.md).

### BREAK-ON and TOTAL

**In multivalue.** `BREAK-ON FIELD` prints a break line when the value changes, `TOTAL FIELD` adds a column, and `BREAK-ON` with
`TOTAL` makes subtotals.

**In WebMV.** `BREAK ON` and `TOTAL` are there (`BREAK-ON` is refused with the sentence rewritten). Sort the groups together first with
`BY`. The id column widens to fit the labels. The grammar also has `AVERAGE`, `MIN`, `MAX`, `PERCENT`, `NO DETAIL` and `NO ID`. A total
is an exact decimal.

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS BREAK ON STATUS TOTAL AMOUNT BY STATUS' --db shop
ID          AMOUNT
----------  ------
O1          100.00
O3           75.25
total OPEN  175.25
O2          250.50
total PAID  250.50
TOTAL       425.75
3 record(s) listed
```

`--format json` gives the same numbers as data (`totals`, and `subtotals` for each `BREAK ON` group). For a printed layout with page
headings, breaks on several levels and nested lines, use a [report](#reports). Read more: [queries.md](queries.md).

### DET-SUPP, ID-SUPP, HEADING and FOOTING

**In multivalue.** `DET-SUPP` hides the detail lines, `ID-SUPP` hides the id, `HDR-SUPP` and `COL-HDR-SUPP` hide headings, `HEADING`
and `FOOTING` set page headings, `DBL-SPC` double-spaces, `NOPAGE` stops the page prompt, `COUNT.SUP` hides the count.

**In WebMV.** `NO DETAIL` and `NO ID` replace `DET-SUPP` and `ID-SUPP`; `HEADING "text"` and `FOOTING "text"` work. Words that only
made sense on a terminal or a printer (`NOPAGE`, `NO.PAGE`, `LPTR`, `BOXED`, `COUNT.SUP`, margins, labels) are errors that name what
replaced them: layout belongs to the output (text, HTML, CSV, PDF), not to the sentence. A heading of a column is the field's
heading; a field name with a hyphen cannot be written in a sentence.

**How to do it in WebMV.**

```text
$ wmv query run 'LIST ORDERS AMOUNT HEADING "Open orders" FOOTING "end" WHERE STATUS = "OPEN"' --db shop
Open orders
ID    AMOUNT
----  ------
O1    100.00
O3     75.25
end
2 record(s) listed
$ wmv query run 'LIST ORDERS AMOUNT NO ID TOTAL AMOUNT' --db shop
AMOUNT  AMOUNT
------  ------
100.00  100.00
250.50  250.50
 75.25   75.25
 TOTAL  425.75
3 record(s) listed
```

Read more: [queries.md](queries.md).

### SELECT, SAVE-LIST and GET-LIST

**In multivalue.** `SELECT`, `SSELECT`, `SAVE-LIST NAME`, `GET-LIST NAME`, then `LIST ... ` on the active list; `SAVING` in a
sentence.

**In WebMV.** See [select lists](#select-lists-and-saved-lists). `SAVE-LIST` and `GET-LIST` are not words (`SAVE is not a verb`);
`SAVING` is removed and names `SELECT file ... TO name`. A saved list is kept permanently with `POST /dbs/{db}/results/{id}/save`; `USING name` reads it after a restart (`"from_kept": true`).

**How to do it in WebMV.** `SELECT file WHERE ... TO name`, then `LIST file columns USING name`, over the API. A permanent question is
a saved query (`queries/NAME.query.json`) in a project. Read more: [queries.md](queries.md), [query-tree.md](query-tree.md).

### Q-files and TRANSLATE in queries

**In multivalue.** A Q-pointer puts a file of another account in a sentence; `TRANS` / `TRANSLATE` (and `->` in some systems) takes a
field of another record.

**In WebMV.** A **reference** is declared once, with a name in each direction, and a sentence follows it with the dot, in either
direction, with no join. A path through a reference with several values (a customer has several orders) gives a list in the cell,
never extra rows; an aggregate over it is computed per record. A to-many path cannot be a `PER` key, because totals would be wrong:
the query says so and shows the two correct forms (`query.fan_out`).

**How to do it in WebMV.**

```text
$ wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS_PLACED --db shop
$ wmv query run 'LIST CUSTOMERS NAME ORDERS_PLACED.AMOUNT' --db shop
ID     Name                  AMOUNT
-----  ------------  --------------
C1001  Zürich Bikes  100.00, 250.50
C1002  Acme Tools
C1003  Blue Fox               75.25
3 record(s) listed
```

(The first command printed `{"file":"ORDERS","field":"CUSTOMER","id":3,"pos":3}` when the field was made.)

`wmv catalog suggest` proposes references from the data, and applies none. Read more: [catalog.md](catalog.md) (Relationships),
[queries.md](queries.md) (Following relationships).

### I-descriptors in queries

**In multivalue.** An I-descriptor is a calculated column that a sentence can show, sort and test.

**In WebMV.** A **computed field** (see [conversions](#conversions-correlatives-and-f-correlatives)) is read by its name in a column, a
`WHERE`, a `BY`, a `TOTAL`. For a column you want only once, `EVAL "formula"` after the file name:

```text
$ wmv query run 'LIST ORDERS EVAL "amount * 2" AMOUNT' --db shop
ID     eval  AMOUNT
----  -----  ------
O1      200  100.00
O2      501  250.50
O3    150.5   75.25
3 record(s) listed
```

Read more: [catalog.md](catalog.md), [queries.md](queries.md).

### Sentences built from text

**In multivalue.** A program builds `'LIST CUSTOMER WITH NAME = "':NAME:'"'` and executes it. A name with a quote in it breaks the
sentence, and a person who types the name chooses the sentence.

**In WebMV.** A value goes in as a **parameter**: `:name` in the sentence, the value given apart. A value is only ever a value, so a
quote or a keyword inside it cannot change the query. Without the value the query says `query.param_missing`; a parameter is typed by
the field it meets, so a bad value is `query.bad_literal`. Programs and AI assistants should always do this.

**How to do it in WebMV.** See the `--param` example above. Over HTTP: `{"sentence":"... WHERE STATUS = :s","params":{"s":"OPEN"}}`.
Read more: [queries.md](queries.md) (Parameters).

### Output to a printer or the spooler

**In multivalue.** `LPTR` after a sentence (or `SETPTR`) sends the output to the spooler.

**In WebMV.** `LPTR` is an error:

```text
$ wmv query run 'LIST ORDERS AMOUNT LPTR' --db shop
query.removed_keyword: LPTR was removed: printing is done from the result (text or PDF output), not by a keyword
  LIST ORDERS AMOUNT LPTR
                     ^^^^
  suggestion: printing is done from the result (text or PDF output), not by a keyword
```

**How to do it in WebMV.** Print a **report** (see below). PDF and spreadsheet output of a plain query is not yet built.

### Reports

**In multivalue.** A report is one long sentence (`LIST ... BREAK-ON ... TOTAL ... HEADING ...`) or a BASIC program that prints.

**In WebMV.** A report is a file, `reports/NAME.report.json`, that names a saved query for its data: the question and the layout are two
files, so a question can have several layouts, and the layout is checked when it is deployed. It has page and report headers and
footers, breaks with their own headers and subtotals, a detail band, nested bands for the lines of an order, running totals and
parameters. It runs as the person who runs it, so it can never show more than the same query would, and a field the person may not
read shows `***`, in a total as well. Outputs: a web page that prints well (HTML), plain text, CSV and a **PDF made on the server**.
Not yet built: invoices and letters (one record for each page), labels, images and barcodes, a chart, the band designer, mailing a
report at night.

**How to do it in WebMV.** For a file with no report, a default is generated:

```text
$ wmv report run --default ORDERS --as csv --db shop
ID,AMOUNT_X2,UP_CUSTOMER,ORDER_DATE,STATUS,CUSTOMER,AMOUNT,ITEM,QTY,PRIORITY
O1,200.00,ZÜRICH BIKES,2026-04-01,OPEN,C1001,100.00,BIKE-R56; HELMET-L,1; 2,
O2,501.00,ZÜRICH BIKES,2026-04-09,PAID,C1001,250.50,LOCK-U,3,
O3,150.50,BLUE FOX,2026-04-10,PAID,C1003,75.25,BELL,1,
```

A deployed report is run with `wmv report run --db shop NAME --as text|html|csv|pdf`. Read more: [reports.md](reports.md),
[book chapter 11](book/11-reports.md).

### Converting old sentences

**In multivalue.** Old sentences are saved in the VOC, in paragraphs and in programs.

**In WebMV.** `wmv query convert 'SENTENCE'` writes the sentence that gives the **same records as before**, with a note for each
change, and opens no database. It does not rename dotted names or group a mixed `AND` / `OR`; the query refuses both and says what to
write.

**How to do it in WebMV.**

```text
$ wmv query convert 'SORT ORDERS BY.DSND AMOUNT WITH STATUS = "OPEN"'
LIST ORDERS BY AMOUNT DESC WHERE STATUS = "OPEN"
note: at character 1: `SORT` is now `LIST`
note: at character 13: `BY.DSND` is now `BY`
note: at character 27: added `DESC`
note: at character 28: `WITH` is now `WHERE`
```

Convert a sentence once: one already written in the new forms is not old, and converting it changes it. Read more:
[queries.md](queries.md) (`wmv query convert`).

---

## 4. Running things

### PROCs, paragraphs and menus

**In multivalue.** A PROC (Pick, D3), a paragraph (UniVerse, UniData) or a sentence stored in the VOC runs several commands in turn;
a menu is a VOC entry or a BASIC program that prints a list and reads a choice.

**In WebMV.** A sentence is a **saved query** (`queries/NAME.query.json`) or a program; a paragraph is a program or a **job**; a menu is
an **app**, published by an administrator for an audience of roles or people, with forms, reports and handlers. An app narrows what a
person may do and never widens it.

**How to do it in WebMV.** Write the steps as a BASIC program in the project and deploy it, or schedule it as a job. A form is a file
(`forms/NAME.form.json`) that names its fields, rules and handlers. Read more: [studio.md](studio.md), [api.md](api.md) (Publishing
and the app routes), [book chapter 15](book/15-projects-and-deployment.md).

### Phantoms

**In multivalue.** A phantom (`PHANTOM`, `PH` in Pick, D3, UniVerse and QM) is a background process with no terminal.

**In WebMV.** A **job** is a deployed program that runs inside the server, as the person who defined it, with that person's grants as
they stand when it runs. The `phantom` statement is not built; every run is kept with its output and audited, and has a time limit
(5 minutes unless you say).

**How to do it in WebMV.** `wmv job schedule ID PROGRAM --db DB --user USER --schedule "..."` (next entry). To run one now:
`wmv job run`. Read more: [scheduler.md](scheduler.md), [book chapter 17](book/17-jobs-and-the-scheduler.md).

### Scheduled jobs

**In multivalue.** `cron` or `at` logs in and starts a phantom, with the password or the account of whoever wrote it. A missed or
overlapping run is whatever the script does.

**In WebMV.** A job has a schedule, one line of text, checked when it is saved: `every N minutes`, `hourly at :MM`, `daily HH:MM`,
`weekdays HH:MM`, `weekly mon,fri HH:MM`, `monthly D HH:MM` (1 to 28, or `last`), `once YYYY-MM-DD HH:MM`, each with an optional
`between HH:MM and HH:MM` window. Times are the database's time zone, and summer time has stated rules. An overlapping run is skipped
and recorded. A missed run (the server was down) is skipped, or run once with `--missed run-once` - never a burst of catch-up runs.
Retries are a rule of the job (`--retries N --retry-wait SECONDS`, doubling). Chains, notices and system jobs are not built.

**How to do it in WebMV.** Preview a schedule before you define it:

```text
$ wmv job next --schedule "weekdays 06:30" --from "2026-12-04 12:00" --count 3 --db shop
2026-12-07 06:30 +00:00
2026-12-08 06:30 +00:00
2026-12-09 06:30 +00:00
```

Then `wmv job schedule nightly report --db shop --user alice --schedule "weekdays 06:30" --retries 2 --missed run-once`. Read more:
[scheduler.md](scheduler.md).

### The spooler and forms queues

**In multivalue.** `SP-ASSIGN`, `SP.EDIT`, `LISTPEQS` and the hold file send output to a queue; a forms queue holds paper types.

**In WebMV.** No spooler, no hold file, no `SP-ASSIGN`. Printing is a **PDF** handed to the machine's own CUPS over IPP, on the loopback
only, to a printer that an administrator has named. The default is no printer at all, so a report cannot print to a place nobody
chose. WebMV never runs a shell command to print.

**How to do it in WebMV.**

```text
$ wmv report printers --db shop
shop has no printer: printing is off (name one with --add QUEUE --name TEXT)
```

An administrator names a queue (`wmv report printers --db shop --add QUEUE --name TEXT`); `wmv report print --db shop NAME
--printer QUEUE` prints a report, and `WebMV report status` follows the job. Read more: [reports.md](reports.md) (Printing).

### TCL commands an administrator uses

**In multivalue.** An administrator works at the TCL prompt: `CREATE.FILE`, `CLEAR.FILE`, `DELETE.FILE`, `COPY`, `ED`, `T-DUMP`,
`T-LOAD`, `ACCOUNT.SAVE`, `LISTU`, `LOGTO`, `CATALOG`, `HELP`.

**In WebMV.** Subcommands of one program, `wmv`, and the same through the HTTP API and the studio:

| Old command | WebMV |
|---|---|
| `CREATE.FILE`, `CREATE-FILE` | `wmv catalog define FILE --db DB` |
| `CLEAR.FILE` | Not yet built (delete the records one by one) |
| `DELETE.FILE` | Not yet built |
| `DICT FILE`, `LISTDICT`, `LIST DICT` | `wmv catalog show [FILE] --db DB` |
| `COPY FROM A TO B` | read and write in a program; `wmv query run ... --as csv`; `GET .../records` with `Accept: application/x-ndjson` |
| `LIST.ITEM`, `COPY ... TO` a printer | `wmv dump --file FILE DB` (one record a line) |
| `ED`, `AE`, `ED BP PROG` | any editor on a `.bas` file; the language server |
| `BASIC`, `COMPILE`, `RUN` | `wmv basic check`, `wmv basic run` |
| `CATALOG` | `wmv project deploy`, `wmv deployment promote` |
| `T-DUMP`, `T-LOAD`, `ACCOUNT.SAVE` | `wmv backup now` and `wmv backup restore`; `wmv dump`; the streamed export; `wmv conv` for an old file |
| `LISTU`, `WHO`, `LIST.LOCKS` | `wmv user list`; `GET /dbs/{db}/locks` |
| `LOGTO` | a database name (`--db shop`) |
| `HELP`, `ERRMSG` | `wmv basic explain CODE`, `wmv --help`, `wmv limits` |
| `SET.FILE`, `Q-pointers` | none (see [Q-pointers](#q-pointers-and-remote-files)) |
| `ANALYZE.FILE`, `RESIZE`, `FILE.STAT` | not needed; `wmv catalog verify-indexes` |
| `SP-ASSIGN`, `SETPTR` | `wmv report printers`, `wmv report print` |
| `UPDATE.RECORD`, `DELETE` on a list | `POST /dbs/{db}/bulk/plan` (a plan, a run, an undo for seven days) |

`wmv` is installed as a service behind Caddy by `wmv install`. While `wmv serve` runs, the command-line tools that open a database
are refused and go through the server's administration socket (as root or the `wmv` user); the others use the API. **One owner for a
database** is the rule, so that two programs cannot damage the data. Read more: [getting-started.md](getting-started.md),
[api.md](api.md).

### Editors

**In multivalue.** `ED`, `AE`, `VI`, or a vendor's editor (Visual Studio plug-in, UniDev, MVSP, WinDev), keeping programs as records
of a file.

**In WebMV.** A program is a plain file. Edit it with any editor and keep it in git. `wmv-basic-lsp` is a language server (VS Code
with a generic client, Neovim, Emacs): problems as you type, quick fixes, hover, completion, outline and format.

**How to do it in WebMV.** Point the editor at `wmv-basic-lsp`. `wmv basic fmt --write FILE` fixes the layout and the lower case.
Read more: [editors.md](editors.md).

### The terminal and TERM settings

**In multivalue.** The terminal session is the way in; `TERM`, `TERMINFO`, `SET-TERM-TYPE` and `TTYSET` set the terminal.

**In WebMV.** The way in is a **server** with an HTTP / JSON API; the studio in a browser is one client, and a program with a token is
another. There is no terminal interface and no browser terminal (WebMV is at home on the web, and the terminal world has good
multivalue systems already); `ttyget`, `ttyset`, `terminfo` and the other terminal statements are compile errors.

**How to do it in WebMV.** Use the studio and the commands of `wmv`. Read more: [studio.md](studio.md), [api.md](api.md).

---

## 5. Users, security and operations

### Accounts and logins

**In multivalue.** A user logs in to an operating-system account or an MV account; many sites share a `SYSPROG` or `dba` login.

**In WebMV.** A person has a named user, central to the system, and a **role** in each database: `developer` or `user`. The `admin`
role belongs to the person, works only in **admin mode** (a second password and a current authenticator code, for 15 minutes),
and has no per-database form. There is no shared admin account. A **service user** has no password and only tokens, and has an owner.

**How to do it in WebMV.**

```text
$ wmv user add ann --display Ann --password-file pw.key
created user ann
$ wmv user role ann user --db shop
ann is user of shop
```

Read more: [security.md](security.md) (sections 4 and 5), [book chapter 16](book/16-security-in-practice.md).

### File permissions

**In multivalue.** File access is by the operating system, and in a few systems by a file's `READ.ONLY` or a VOC setting.

**In WebMV.** A **grant** narrows a developer or a user to files and rights (`read`, `create`, `update`, `delete`, `run`), and gives
`decrypt` on encrypted fields. Grants never widen a role. Once a grant names a file, the person reaches only the files it names.
A **user** reaches the data only through published applications and programs written for them, with no raw record access.

**How to do it in WebMV.**

```text
$ wmv user grant ann --db shop --file CUSTOMERS=read
wmv user: this takes rights away: file every other (read, create, update, delete, run); file CUSTOMERS (create, update, delete, run).
ann is user of shop
$ wmv user list
ann	active	-	no-totp	shop=user (only CUSTOMERS (read))	person	-	no-api
```

Loosening: the database setting `users_read_raw` lets every user **read** raw records under their grants (off as delivered; it
bypasses every application's narrowing). Read more: [security.md](security.md).

### Passwords and the second factor

**In multivalue.** A password is the operating system's, or one in a file or a VOC record in plain text.

**In WebMV.** Passwords are hashed with Argon2id, at least 12 characters (the setting `password_min_length`, 12 to 64 under the standard profile; the learning profile changes only the idle sign-out time, so its bound is the same until a system can say it is used on this computer only). Sign-in has a second factor (an authenticator app); passkeys
are not built. An API token is shown once and only a keyed hash is kept; it expires, belongs to one person and one database, and is
never admin. A token needs two switches, both off as delivered: the person's `api` flag and the database's `api_enabled`
(`wmv user api NAME on`, `wmv db api DB on`). Five wrong tries lock admin mode for 15 minutes as delivered (the settings `lockout_failures`, `lockout_seconds`).

**How to do it in WebMV.** `wmv user passwd NAME --generate-password`; `wmv token ...` makes tokens. Read more:
[security.md](security.md).

### Encrypted fields

**In multivalue.** A tax number or a medical field is readable by anyone who can read the file; some sites encrypt in a program.

**In WebMV.** Every database file is encrypted as a whole (AES-256), and the ids, indexes and catalog are inside it. A field marked
**encrypted** is sealed again with its own key. Only people granted `decrypt` on it see it; everyone else, administrators included,
sees `***`. An encrypted field stays encrypted. A formula that reads the whole record is refused in a file that has an encrypted field.

**How to do it in WebMV.** `wmv catalog field FILE NAME --type text --encrypted`, then
`wmv user grant NAME --db DB --decrypt FILE=FIELD`. An administrator can open a field for a short time ("break glass", only in admin
mode, always audited). Read more: [security.md](security.md) (sections 1 and 2).

### Audit

**In multivalue.** Some systems keep a log file or use a trigger to write one.

**In WebMV.** Every database has an encrypted **audit journal** of every write, delete, sign-in, failed sign-in, token and grant change,
with who, when, from where and which field numbers, never a password or a token. Each entry holds the hash of the one before it, so an
edit or a removal is found. A file marked `sensitive` makes every **read** an entry too. If the audit write fails, the operation
fails. Nothing turns the audit off. Not yet built: an export to a monitoring system, and retention settings.

**How to do it in WebMV.** `wmv audit verify --db DB`. Read more: [security.md](security.md) (section 3).

### Backups and restore

**In multivalue.** `ACCOUNT.SAVE`, `T-DUMP` or operating-system copies, taken by hand or by a script; a restore is `ACCOUNT.RESTORE` or
a file copy.

**In WebMV.** Backups are **on as delivered**: every database is backed up every night at 03:30, each backup is checked before it counts,
and only what is needed is kept (14 days and at least 3 verified backups). A backup is sealed (restores only with the machine's master
key or the recovery kit) unless an administrator, at the machine's terminal, turns open backups on. A restore is prepared as a checked
copy beside the live database, looked at, and then swapped in. Every week WebMV proves the backups can be put back. Not yet built:
copies to object storage.

**How to do it in WebMV.** `wmv backup now DB`, `wmv backup list`, `wmv backup verify DB`, `wmv backup restore DB --latest` then
`wmv backup swap DB RESTORE_ID`, `wmv backup kit` (the recovery key), `wmv backup status`. Back up the data folder and the master key
separately, and keep both. Read more: [backups.md](backups.md), [cloud.md](cloud.md).

### Transaction logging and recovery

**In multivalue.** Transaction logging (`TLOG`, `LOGON`, `RECOVER`) records changes between backups, so that a restore can roll forward.

**In WebMV.** The database commits through a log (a **commit archive**) that is checked when the database opens; a database whose
archive does not match is refused, not read as well as possible. A restore can go to a moment or a transaction number. The archive and
audit files are meant to be kept with the data.

**How to do it in WebMV.** `wmv backup restore DB --to TIME` or `--before N`. Read more: [backups.md](backups.md) (Restoring to a
backup or to a moment).

### Replication

**In multivalue.** Replication (UniVerse's, jBASE's, D3's) keeps a second copy by shipping the changes.

**In WebMV.** Not yet built (peers and replication). The change feed (`GET /dbs/{db}/changes?since=SEQ`, and a live tail as
Server-Sent Events) lets a program follow every change it may read.

**How to do it in WebMV.** Follow the feed from a program of yours, or use backups. Read more: [api.md](api.md) (The change feed).

### Connecting from other languages

**In multivalue.** UniObjects, UniData's UO, jBASE's JDBC, ODBC drivers, sockets (`OPENSOCKET`), telnet and SSH.

**In WebMV.** One door: the **HTTP / JSON API** (`/api/v1`), with OpenAPI, ETags and problem documents. There is a Python client, an MCP
server for AI agents (off as delivered, read-only by default, writes only through a person's approval) and a Claude Code plugin.
`ODBC` and sockets in BASIC are not built. The server listens on `127.0.0.1` and a Unix socket, and nothing else.

**How to do it in WebMV.** Make a token (both switches on), then call the API with any HTTP client, for example
`GET /dbs/shop/files/ORDERS/records/O1`. A write says what it expects (`If-Match`), a conflict is `409 record.conflict`, and a query
takes parameters. Read more: [api.md](api.md), [python.md](python.md), [agents.md](agents.md), [book chapter 20](book/20-the-web-json-and-the-api.md).

### Web access

**In multivalue.** A web front end is a separate product (a gateway, a CGI script, a web server calling BASIC).

**In WebMV.** Web first: the **studio** in a browser is built on the API and nothing else. Published apps give a person forms and
reports. The way in from outside is TLS at **Caddy**, a web server that the installer puts in front of WebMV; sessions use a `__Host-`
cookie that is `Secure`, `HttpOnly` and `SameSite=Strict`. The installer is not yet tested on a real machine.

**How to do it in WebMV.** `wmv serve`, and the studio at its address. Read more: [studio.md](studio.md), [getting-started.md](getting-started.md).

### Mail

**In multivalue.** `SENDMAIL` (UniVerse, UniData), or a call to the operating system's `mail`.

**In WebMV.** WebMV can send mail through the mail system already running on the same machine (Postfix or msmtp), switched on by an
administrator. The BASIC `sendmail` statement is **not yet built**.

**How to do it in WebMV.** Read [mail.md](mail.md).

### Bringing old files in

**In multivalue.** A file is moved with `T-DUMP` and `T-LOAD`, or by copying the operating-system files.

**In WebMV.** An SD file is **imported**, because marks and text differ. `wmv dump --sd FILE` shows what an import would store and writes
nothing; `wmv conv --dict DICTIONARY --dry-run SOURCE` reports what it would make; `wmv conv ... --into DATABASE` imports. The old
file is opened read-only and never changed. Not yet built: SD index files and the `.out` / `BP` directory files (programs are brought
in as source text).

**How to do it in WebMV.** Part 7 gives the steps in order, and part 8 runs them. Read more: [importing-from-sd.md](importing-from-sd.md).

---

## 6. What was unsafe, and WebMV's answer

WebMV is delivered **closed**. Where a capability could go either way, it is off, and an administrator opens it on purpose, for one
person or one database, with a command that is written to the audit trail. Each item below says what the risk was, what WebMV does, and
what can still be loosened. Where nothing can, it says so: some protections have no switch.

### Data and passwords in plain text on disk

- **The risk.** In most systems a data file can be read with any editor, and passwords and keys sit in plain files.
- **WebMV.** Every database file is encrypted as a whole (AES-256, a check on every page), with the ids, indexes and catalog inside the
  encryption, and so are the audit and archive files. Passwords are hashed with Argon2id. An API token is shown once and only a keyed hash
  is kept. The system never writes a password or token into the audit trail.
- **Loosen.** Nothing: there is no unencrypted mode. The master key is a file beside the data on a development machine, which WebMV
  says out loud when it makes it; `wmv install` is designed to seal the key with `systemd-creds` instead (the installer has not yet
  been tested on a real machine). Back up the data folder and the key separately.

### A field everyone can read

- **The risk.** A tax number or a medical field is readable by anyone who can read the file.
- **WebMV.** A field marked **encrypted** is sealed again with its own key. Only people granted `decrypt` on it see it; everyone else,
  administrators included, sees `***`. A formula that reads the whole record (`@RECORD`) is refused in a file that has an encrypted
  field.
- **Loosen.** Grant the right to a person for a field: `wmv user role NAME developer --db DB && wmv user grant NAME --db DB --decrypt FILE=FIELD`. An administrator can open
  a field for a short time ("break glass", only in admin mode, always audited).

### Telnet and plain-text connections

- **The risk.** A session crossed the network without protection.
- **WebMV.** The server listens on `127.0.0.1` and a Unix socket, and nothing else. The way in from outside is TLS at **Caddy**, a web
  server that the installer puts in front of WebMV. Sessions use a `__Host-` cookie that is `Secure`, `HttpOnly` and `SameSite=Strict`,
  with a token against cross-site requests.
- **Loosen.** WebMV has no switch to listen on another address. You decide what Caddy shows to the network.

### No field types: garbage accepted without a word

- **The risk.** `soon` in a date field, `twelve` in an amount, and the report that adds them is wrong without an error.
- **WebMV.** A field has a type, and a value that does not fit it is **invalid**: stored as it was written, found with `WHERE f IS INVALID`,
  counted by `wmv catalog check`. A field you mark `checked` refuses a bad write with `integrity.violation`, naming the record and
  field. An invalid value is never guessed at: any arithmetic with it gives Invalid, and every comparison is false. A **checked**
  reference also protects the other end: a record that is referred to cannot be deleted. There is no cascade.
- **Loosen.** Checking is **off as delivered for what you import**, and you turn it on field by field once the data is clean. A field
  cannot be checked while it has a violation. `wmv catalog checked FILE FIELD --off --db DB` turns it off again.

```text
wmv catalog check ORDERS --data-dir work/data --key-file work/data/system.master --db shop
```

```text
catalog check ORDERS: 5 record(s), 2 violation(s)
  CUSTOMER: 1 missing_ref
  ORDER_DATE: 1 invalid
  e.g. ORDERS O5: CUSTOMER refers to 'C9999', which is not in CUSTOMER
  e.g. ORDERS O5: ORDER_DATE holds 'soon', which is not a valid date
```

### Shell escapes: `SH`, `!`, and `EXECUTE` of built text

- **The risk.** A program, or a person who could make a program do it, ran any operating-system command.
- **WebMV.** `$EXECUTE`, `TTYGET` and `TTYSET` and printer pass-through are compile errors that name a replacement. A form handler never
  reaches the operating system. `EXECUTE` of text built from data is an error in any code the API can reach (B0141). A program reaches
  the operating system only through the `os` statements, and its `os` access, like its definer rights (`RUNS AS`), is **trusted by an
  administrator by the digest of its source**: a changed source needs trusting again, and withdrawing a trust takes effect at
  the next call.
- **Loosen.** An administrator trusts a program's `os` access, or its definer rights, by the digest of its source (`wmv trust`, or
  the API in admin mode). Nothing else opens the operating system to a program.

### Sentences built from strings

- **The risk.** `EXECUTE 'LIST CUSTOMER WHERE NAME = "':NAME:'"'` is wrong for a name with a quote in it, and a person who types the name
  chooses the sentence.
- **WebMV.** A value goes in as a **parameter**, so it is a value and never part of the sentence (in BASIC: `execute 'LIST orders WHERE
  amount > :limit' using limit = lim`). Only **names** may be computed into a sentence - `execute $'LIST {fname} BY {sort_field}'`,
  where each `{...}` is looked up as a file or a field and a wrong one stops the run with `file.unknown`, `field.unknown` or
  `name.invalid`; a `{...}` where a value goes is refused (B0256). A query tree can also be sent as data.

```text
wmv query run 'LIST CUSTOMER NAME WHERE NAME = :n' --param 'n=x" OR NAME <> "' --data-dir work/data --key-file work/data/system.master --db shop
```

```text
ID    Name
----  ----
0 record(s) listed
```

- **Loosen.** Nothing. A sentence typed by a person is a sentence, and a sentence with `AND` and `OR` mixed without parentheses is
  refused until the person says which they meant.

### Locks that were unbounded or left behind

- **The risk.** A `READU` lock held while a person thinks stops everyone else, and an error can leave it held.
- **WebMV.** The default is **optimistic**: no lock is held between reading and saving, and a write says what it expects (an ETag). A
  stale write is refused as `record.conflict` and the answer carries the current record. Where a program must lock across requests,
  a lock belongs to the session or token, waits a stated time (`423 lock.timeout`), and is gone when the session ends. A restart of
  the server leaves no locks.
- **Loosen.** Nothing to open: the locks API is there and is bounded.

### No transactions

- **The risk.** A failure half-way left half of an update.
- **WebMV.** `transaction` ... `end transaction` in BASIC, and `POST /dbs/{db}/batch` over the API, apply all of a set of writes or
  none, each with its own precondition. The database commits through a log that is checked when it opens; a database whose commit
  archive does not match is refused, not read as well as possible.
- **Loosen.** Nothing.

### No record of who did what

- **The risk.** After a change, nobody could say who made it, or whether the log had been edited.
- **WebMV.** Every database has an encrypted **audit journal** of every write, delete, sign-in, failed sign-in, token and grant change,
  with who, when, from where and which field numbers, and never a password or a token. Each entry holds the hash of the one before it,
  so `wmv audit verify` shows an edit or a removal. A file can be marked `sensitive`, and then every **read** of it is an entry as well.
  If the audit write fails, the operation fails.
- **Loosen.** Nothing turns the audit off. (Retention settings and an export are not built yet.)

```text
wmv audit verify --db shop --data-dir work/data --key-file work/data/system.master | cut -d';' -f1
```

```text
shop: audit chain of 81 entries verifies
shop: 24 transaction archive frame(s) authenticate, and the anchors between the journals match
```

### A change that every account could see

- **The risk.** One file or program change showed up everywhere, and a person with access to an account had all of it.
- **WebMV.** A person has a role in a database (developer or user) and may be narrowed to some files and rights (`read`, `create`,
  `update`, `delete`, `run`). A **user** reaches the data only through the published applications and programs written for them, and has no raw
  record access. A developer's new version is a **candidate**, and nobody runs it until an administrator promotes it (unless the database's
  setting `developers_promote` allows developers to).
- **Loosen.** `users_read_raw`, a setting of a database, lets every user of it **read** raw records under their grants. It is off. It
  bypasses every application's narrowing, so turn it on only when every user may see what their grants allow. Only an administrator in
  admin mode changes it, and the change is an audit entry.

### Pointers into other accounts

- **The risk.** A Q-pointer made another account's file part of yours, with its rights.
- **WebMV.** There is no such thing. A reference joins two files of one database. A program reaches another database only through the HTTP
  API, with a token that belongs to one person, one database and one role, expires, and is never admin.
- **Loosen.** A token needs two switches, both off as delivered: the person's `api` flag and the database's `api_enabled`
  (`wmv user api NAME on`, `wmv db api DB on`).

### Mixed kinds of record in one file

- **The risk.** A file held data records, and settings and pointers, in one place, and the first field of a record decided what the
  rest of it meant.
- **WebMV.** One kind of record in each file, and the same for the system's own storage. The file's description is one record. A
  stored field has exactly one name and one position.
- **Loosen.** Nothing.

### Numbers rounded to `PRECISION`, and money in integers

- **The risk.** A result was rounded after each step, and a scaled integer was shown with a wrong decimal point.
- **WebMV.** Numbers are exact decimals: `0.1 + 0.2` is `0.3`. Money has a fixed number of places and is never rounded for you; a value
  with too many is the error `sys.data.scale`. A number is rounded only when it is shown.
- **Loosen.** `round(x, n)` in the program, where you want it.

### Dates that are numbers that are text

- **The risk.** A day number, a text that looks like a number, and a date were the same thing until a report added 30 to a date.
- **WebMV.** A value read from a `date` field is a date: arithmetic on it stops with `value.wrong_kind` and names `add_days`,
  `days_between`, `day_number` and `iso_date`. Dates compare as dates, and text that is not a date has no order with a date.
- **Loosen.** Nothing. (`$LEGACY_FORMS`, which made dates and scaled numbers read and write in the old forms, was removed: it is a
  compile error, B0263. `wmv basic convert` drops it and lists the arithmetic to check.)

### One admin login that everybody shared

- **The risk.** A shared `SYSPROG` or `dba` password, no way to say who did what, and a person who left still had it.
- **WebMV.** There is no shared admin account. Each administrator signs in as themself, with a second factor (an authenticator app). To
  administer they **enter admin mode**: a separate second password and a current code, for a window of 15 minutes. Five wrong tries lock admin
  mode for 15 minutes as delivered (the settings `lockout_failures`, `lockout_seconds`). Admin mode is an audit entry from start to end. A token is never admin.
- **Loosen.** The length of the window is a setting of the system (`elevate_window_seconds`), changed in admin mode.

### Closed until opened

These are also off as delivered. An administrator turns each on, and each change is audited:

| Capability | Off as delivered | Turn on |
|---|---|---|
| API tokens | the person's `api` flag, the database's `api_enabled` | `wmv user api NAME on`; `wmv db api DB on` |
| AI agents (MCP) | the person's `ai` flag, the database's `ai_enabled`; read-only by default; writes need a person's approval | `wmv user ai NAME on`; `wmv db ai DB on` |
| The built-in AI helper | no provider; the database's switch; a person's `ai` flag | [ai-helper.md](ai-helper.md) |
| Users reading raw records | `users_read_raw` | [security.md](security.md) (section 4) |
| Published applications | `apps_enabled`, and an audience for each app | [studio.md](studio.md) |
| Printing | an empty list of printers | `wmv report printers --db DB --add QUEUE --name TEXT` |
| Open backups (for learning and hobbies) | backups are sealed | `wmv backup security open`, at the machine's terminal only |

The other end, for a student or a hobby: each of these is one plain, warned command. Nothing here makes the approachable path harder
than it must be.

---

## 7. How to convert

These steps are in the order to do them. Each says what it changes and what it never does. The sample is the one of part 8; the
steps are the same for yours. **The old files are never changed**: an import opens them read-only, and the program converter works on
the files you name and only writes when you say `--write`.

1. **Take stock.** List the files, their dictionaries, the programs, the saved sentences and paragraphs, who uses them, and what
   runs at night. Back up everything. *Changes: nothing. Never: anything for you.*

2. **Make a database.** `wmv db create shop --data-dir DIR`. It makes the database, its key and its audit file. Keep the master key
   away from the data. *One database holds the files of one application and the people who use it.*

3. **Look at the data.** `wmv dump --sd FILE` prints what an import would store, and writes nothing.

   ```text
   wmv dump --sd work/sd/ORDERS
   ```

   ```text
   {"id":"O1","fields":[[["C1001"]],[["21276"]],[["OPEN"]],[["BIKE-R56"],["HELMET-L"]],[["1"],["2"]],[["44999"],["3500"]]]}
   {"id":"O2","fields":[[["C1001"]],[["21284"]],[["PAID"]],[["LOCK-U"]],[["3"]],[["1995"]]]}
   ...
   ```

   Check the **text**. If the old system stored single-byte text (Latin-1), say `--from latin1`; a file in another code page comes out
   wrong without a warning, so look first. A record that already holds one of WebMV's mark bytes is skipped and named. Two ids that
   are one id in NFC form are refused until you decide (`--merge-nfc-equal`, which keeps the last and loses the data of the others).
   [importing-from-sd.md](importing-from-sd.md) has each message. *Changes: nothing.*

4. **Decide what the import cannot make.** The import describes each dictionary `D` item as a stored field of text, number or date.
   It cannot make a **reference** or an **encrypted** field. `wmv catalog drop FILE FIELD --db DB` removes a described field, but the position is
   never given to a second field, so the described position cannot become either. For each
   position that should be one of those, leave its item out of a copy of the dictionary, and describe the position yourself after
   the import (part 8, section 8.4). *Never: guess that a field is a reference. `wmv catalog suggest` proposes references from
   the data, and applies none.*

5. **Import with the dictionary, after a dry run.** `--dry-run` prints the report and writes nothing; the same command without it
   imports.

   ```text
   wmv conv --dry-run --dict DICTIONARY SOURCE
   wmv conv --key-file KEY --data-dir DIR --dict DICTIONARY SOURCE --into DATABASE
   ```

   What the import converts, and what it keeps:

   | In the SD dictionary | In WebMV |
   |---|---|
   | `D` at position n | one stored field at position n, named after the item (dots become `_`) |
   | `MDn` | `number(n)`; the stored integer `1250` becomes `12.50`. `MD0` is `integer` |
   | `D`, `D2`, `D4/`... | `date`; a day number becomes `YYYYMMDD` (day 0 is 31 December 1967) |
   | `MT` | `time` (seconds become `HHMMSSCC`) |
   | `MCU`, `MCL`, `MCT` | `text` with a display pattern `upper`, `lower` or `title` |
   | any other conversion | `text`, with the conversion kept as a `legacy conversion` pattern, and a review line |
   | `S` / `M`, association | `single` / `multi`; a **group** for two or more multivalued items of one association |
   | `I` (calculated) | a **computed field** marked `needs review`, with the expression kept as written. One that does not compile is kept with its error and reported |
   | `PH`, `X`, `A`, `S`, `C`, and `L` | listed in the report, never created |
   | `TRANS(...)` in an `I`, and an `L` item | a **reference suggestion** in the report |
   | a value that does not convert | **kept exactly as it was**, counted, and invalid until you fix it |

   *Never: reject a record, round a value, enforce a rule, or drop a calculated item.* Every imported field is **unchecked**. The exit
   status is 0 when every record was written, 1 when any was skipped or merged, and 2 for a refusal.

6. **Read the review.** The report ends with the items that need a person: renames, a conversion with no direct equivalent, a field
   that the dictionary calls single valued and the data does not, values that did not convert, merged ids. Nothing in it has been
   applied.

7. **Describe the rest, and turn checking on.** `wmv catalog ref` makes a reference with its name each way; `wmv catalog computed`
   rewrites a formula so that it names its fields; `wmv catalog field ... --encrypted` seals a field and the values already in it.
   `wmv catalog check` lists every value that does not fit. Fix the data, and then `wmv catalog checked FILE FIELD --db DB` for each clean
   field. In this build a formula over the values of a group, and a formula through a reference, do not all evaluate; use the reference in a
   query (`CUSTOMER.NAME`) or compute in a program.

   ```text
   wmv catalog ref ORDERS CUSTOMER CUSTOMER --reverse ORDERS_PLACED --pos 1 --data-dir work/data --key-file work/data/system.master --db shop
   ```

   ```text
   {"file":"ORDERS","field":"CUSTOMER","id":6,"pos":1}
   ```

   *Never: change a value for you.*

8. **Convert the sentences.** `wmv query convert 'SENTENCE'` writes the sentence that gives the **same records as before**, with a
   note for each change, and opens no database. It does not rename dotted names or group a mixed `AND` / `OR`; the query refuses
   both and says what to write.

   ```text
   wmv query convert 'LIST ORDERS WHERE EVERY LINE_QTY > 1'
   ```

   ```text
   LIST ORDERS WHERE (EVERY LINE_QTY > 1 OR LINE_QTY IS EMPTY)
   note: at character 18: EVERY LINE_QTY > 1 is now (EVERY LINE_QTY > 1 OR LINE_QTY IS EMPTY), which keeps the old meaning (true when there is no value). The plain `EVERY LINE_QTY > 1` is now false for a record with no value of LINE_QTY: use it when that is what you meant
   ```

   Convert a sentence once. A sentence already written in the new forms is not old, and converting it changes it.

9. **Convert the programs.** Work on a copy. `wmv basic convert PATH...` shows each edit and writes nothing; `--write` writes, and
   a rewrite that would add an error is not written. Then `wmv basic fmt --write` sets the layout and the lower case.

   ```text
   wmv basic convert work/bp | tail -11
   ```

   ```text
   3 file(s), 41 rewrite(s) (nothing written: add --write), 6 item(s) left for a person
     @ variable               rewritten     4   left     0
     COMMON                   rewritten     0   left     1
     CRT / DISPLAY            rewritten    11   left     0
     EQUATE                   rewritten     1   left     0
     GOSUB                    rewritten     1   left     0
     OCONV / ICONV            rewritten     6   left     2
     PRECISION                rewritten     0   left     1
     dotted name              rewritten    12   left     0
     format after a value     rewritten     6   left     0
     matrix (DIM / MAT)       rewritten     0   left     2
   ```

   What it **rewrites** (exactly, from the program text alone): `CRT` and `DISPLAY` to `print`; `EQUATE` to `const`; dotted names
   to `_`; `@VM`, `@DATE`, `@LOGNAME` and the rest to the named values; `OCONV` and `ICONV` with a literal code and a mask after a
   value to `format` and `parse` (a money code such as `MD2` is **listed**, not rewritten: a stored decimal is `format(x, decimals = n)` and
   a scaled integer is `x / 100`, and only you know which; `OCONV(@DATE, 'D4/')` becomes `format(today(), 'date.short')`); substrings to `left` and `mid`; `LOCATE` to `find`; the function `rem` to `mod`; `$INCLUDE` to `use`; a block entered only by
   `GOSUB` to a `subroutine` with `call` (and its `shared` line); old type names. What it **lists** for a person, with the file and line: `COMMON`,
   `DIM` and `MAT` statements, every `PRECISION`, every `GOTO` and a `GOSUB` it cannot turn into a call, `RETURN TO`, a `mod` with a
   negative operand, text compared with `<` or `>` (the order is the collation now), a collection key written with capitals, a
   `CRT` that used headings, pages or print units, and a mask in a variable. It **keeps the old meaning of each line**, not the old
   meaning of your data: see the next step. The same lines are what `wmv basic check` refuses, with a code you can look up
   (`wmv basic explain B0201`):

   ```text
   wmv basic explain B0201
   ```

   ```text
   B0201 (error): matrices are removed

   Reported by: wmv basic check

   DIM, MAT, MATREAD, MATWRITE and the other matrix statements are gone: use a list, a collection or a record value.  `wmv basic convert` lists each one for a person.

   Example that produces it:
       dim a(10)
       print 1

   Corrected:
       a = list(1, 2)
       print a

   `wmv basic convert PATH... --write` rewrites this where it can and lists the rest.
   ```

   A lock needs a person's reading too: the converter rewrites a `READU` ... `WRITE` pair with no input between them as a `transaction`, and
   reports every other `READU`, `LOCKED` or `RELEASE` (all refused, B0260), because only you know what the lock protected.

10. **Decide the forms your programs see.** The import changed what the data **is**: a date is `20260401` and an amount is `449.99`.
    An old program that adds to a day number, divides an amount by 100 or calls `iso_date` on a field is wrong for it, and the
    converter's rewrite kept it as it was. WebMV refuses day-number arithmetic on a date with an error that names the functions to use,
    so this is loud. You can write for the stored forms (the answer that lasts), and check the results by hand (`$LEGACY_FORMS` is refused,
    B0263: the converter drops it and lists the arithmetic to check).

11. **Test.** `wmv basic test` runs a program that begins `test 'name'`, with a frozen clock and a database in memory filled from a file next
    to it, so it never touches real data.

12. **Deploy and promote.** `wmv project deploy DIR --db DB` checks the whole project (every program compiled, every form and query checked
    against the catalog) and stores it as a candidate; `wmv deployment promote VERSION --db DB` makes it live. Keep the old system running, compare the
    answers of a few important sentences, and move people over when they agree.

13. **Open up what people need, and nothing more.** Add people with `wmv user add`, give each a role and grants for each database, and
    turn on tokens, applications or the AI helper only for those who need them (part 6, the table of closed capabilities).

### What the conversion never does

- It never changes the old file or program.
- It never guesses: a value that does not convert is kept and counted; a formula it is not sure of is kept with its error.
- It never enforces a rule on imported data, and it never rounds money.
- It never makes a reference, encrypts a field, takes a lock away or opens a capability. Those are decisions.
- It never turns on the AI helper, API tokens, raw access for users or printing.

### Not built yet, and said so

`EXECUTE` of a sentence in BASIC, a formula over a group or through a reference to a list, permanent saved lists, `printer on`, SD index files and the `.out` / `BP` directory files (programs are brought in as source text, not by the importer),
passkeys, replication, and copies of backups to object storage. A program that uses one of these stops with `sys.feature.not_yet_available` and the line, or a compile
error that names it. It never does nothing quietly.

---

## 8. A worked conversion

**Goal.** By the end of this part you have taken one small old multivalue application - two files, their dictionaries and three
BASIC programs - and moved it to WebMV, step by step. You know what each tool did for you, what it left for a person to decide, and
what it never does.

**What you need.** The `wmv` program on your path, and a terminal in the folder `docs/book` of the book. The old application is in
[examples_mv](book/examples_mv/make_sd_files.py) (the data, made by a script) and `examples_mv/BP` (the programs). Chapters 3 to 6 of
the book help (records, the catalog, queries, BASIC), and part 7 holds the same steps as a list for any multivalue system. Every
command below runs from the folder `docs/book`. The commands write to a folder `work`; remove it when you have finished.

### 8.1 The application to convert

The bicycle shop kept its data in an SD system, in the style of Pick, UniVerse or QM. It has two files and, for each, a **dictionary**
(the old description of the fields):

| File | Fields (position) |
|---|---|
| `CUSTOMER` | `NAME` (1), `STATE` (2), `SINCE` (3, a date), `PHONE` (4, many values), `CREDIT.LIMIT` (5, money), `TAX.ID` (6) |
| `ORDERS` | `CUSTOMER` (1), `ORDER.DATE` (2, a date), `STATUS` (3), and the order lines: `LINE.SKU`, `LINE.QTY`, `LINE.PRICE` (4, 5 and 6, many values each, kept together by the association `LINES`) |

Two of the dictionary items are calculated: `NAME.UP` and `SHORT.NAME` in `CUSTOMER`. The old forms are in the data too:

- a date is a **day number**, the count of days since 31 December 1967 (`21276` is 1 April 2026);
- money is a **scaled integer**: `449.99` is stored as `44999`, and the dictionary says so with the conversion `MD2`;
- the order lines are three lists of values that line up by position.

There are three programs in `examples_mv/BP`. `order.total.bas` prints one order and its total, `open.orders.bas` lists the open
orders and `credit.check.bas` is a subroutine that takes an amount from a customer's credit. Each section below shows the one it
converts.

An SD file is a directory of binary files, so it cannot be printed in a book. If you have an SD system, use your own files. For the
book, a script writes small ones.

```wmv-run
python3 examples_mv/make_sd_files.py work/sd
```

```output
wrote CUSTOMER, ORDERS and their dictionaries (and the two .IMPORT.DIC copies) in work/sd
```

The script made `CUSTOMER`, `ORDERS` and their dictionaries `CUSTOMER.DIC` and `ORDERS.DIC`. It also made two copies of a dictionary
with one item left out; section 8.4 says why. The data holds two mistakes of the kind every old file collects: order `O5` has the
text `soon` where a date should be, and it names a customer, `C9999`, who does not exist.

**Try it.** Look at the two dictionaries' idea of a field: in a dictionary, the item `ORDER.DATE` says "position 2, conversion `D4/`,
heading `Date`". Find the words that tell WebMV the same in section 8.3.

### 8.2 Look before you import

`wmv dump --sd` reads an SD file and prints it as WebMV would store it, without writing anything. It is the safe first look.

```wmv-run
wmv dump --sd work/sd/CUSTOMER
wmv dump --sd work/sd/ORDERS
```

```output
{"id":"C1001","fields":[[["Zürich Bikes"]],[["CA"]],[["21200"]],[["555-0101"],["555-0102"]],[["500000"]],[["12-3456789"]]]}
{"id":"C1002","fields":[[["Acme Tools"]],[["NY"]],[["21236"]],[["555-0201"]],[["150000"]],[["98-7654321"]]]}
{"id":"C1003","fields":[[["Blue Fox"]],[["CA"]],[["21246"]],[["555-0301"],["555-0302"],["555-0303"]],[["250050"]],[["45-1234567"]]]}
{"id":"C1004","fields":[[["Rapid Wheels"]],[["WA"]],[["21262"]],[[""]],[["0"]],[[""]]]}
{"id":"O1","fields":[[["C1001"]],[["21276"]],[["OPEN"]],[["BIKE-R56"],["HELMET-L"]],[["1"],["2"]],[["44999"],["3500"]]]}
{"id":"O2","fields":[[["C1001"]],[["21284"]],[["PAID"]],[["LOCK-U"]],[["3"]],[["1995"]]]}
{"id":"O3","fields":[[["C1003"]],[["21285"]],[["OPEN"]],[["TYRE-700"],["TUBE-700"]],[["2"],["4"]],[["2850"],["625"]]]}
{"id":"O4","fields":[[["C1002"]],[["21287"]],[["PAID"]],[["PUMP-F"]],[["1"]],[["2400"]]]}
{"id":"O5","fields":[[["C9999"]],[["soon"]],[["open"]],[["BELL-1"]],[["12"]],[["450"]]]}
```

The separators of the old file (the bytes 254, 253 and 252) are now the three nested lists of a WebMV record: fields, values,
subvalues. The text is UTF-8: `Zürich` came through whole. The date `21200` and the money `500000` are still the old forms. Importing
the data alone would keep them as they are.

**Try it.** Find the three phone numbers of `C1003` in the output, and say which list they are in.

### 8.3 Look at what the dictionary would become

Give `conv` the dictionary with `--dict` and add `--dry-run`, and it reports what it would make, writing nothing.

```wmv-run
wmv conv --dict work/sd/CUSTOMER.DIC --dry-run work/sd/CUSTOMER
```

```output
dictionary import of CUSTOMER from work/sd/CUSTOMER.DIC (dry run: nothing was written)
data: read 4, written 4, skipped 0
summary: 6 field(s), 0 group(s), 2 computed field(s) needing review (0 of them views of a field), 0 item(s) not created, 0 ref suggestion(s)
fields that would be created (described, none enforced):
  NAME pos 1 text single from NAME: no conversion and not right-justified: text
  STATE pos 2 text single from STATE: no conversion and not right-justified: text
  SINCE pos 3 date single from SINCE: D4/: day numbers become dates (stored as YYYYMMDD); display pattern legacy conversion: D4/; 4 converted, 0 kept as is
  PHONE pos 4 text multi from PHONE: no conversion and not right-justified: text
  CREDIT_LIMIT pos 5 number(2) single from CREDIT.LIMIT: MD2: stored integers become decimals with 2 place(s); 4 converted, 0 kept as is
  TAX_ID pos 6 text single from TAX.ID: no conversion and not right-justified: text
computed fields (all marked needs review):
  NAME_UP text from NAME.UP: I-type: no conversion = UPCASE(@RECORD<1>); compiles
  SHORT_NAME text from SHORT.NAME: I-type: no conversion = @RECORD<1>[1,10]; does not compile (B0191: the substring s[...] is removed: write left(s, n) or mid(s, start, n); `wmv basic convert` rewrites it (in: @RECORD<1>[1,10])); kept with its error
notes:
  @ID (position 0) is the id column's heading ("Cust#"): the id is headed ID
review (5 item(s) need a person):
  CREDIT.LIMIT was renamed CREDIT_LIMIT: the dot means only "a member of", so names hold none (letters, digits and '_')
  TAX.ID was renamed TAX_ID: the dot means only "a member of", so names hold none (letters, digits and '_')
  SINCE: the conversion "D4/" has no direct equivalent: kept as a `legacy conversion` display pattern
  NAME.UP was renamed NAME_UP: the dot means only "a member of", so names hold none (letters, digits and '_')
  SHORT.NAME was renamed SHORT_NAME: the dot means only "a member of", so names hold none (letters, digits and '_')
catalog check would report 0 value(s) that do not fit their field's type (counted from the converted values)
next steps:
  wmv catalog check CUSTOMER --db DB   (every value that does not fit its field, by field)
  wmv catalog checked CUSTOMER NAME on --db DB   (turn enforcement on for a field that reports no violation; imported fields arrive unchecked)
  read the review items, the computed fields marked needs review, and the ref suggestions above; none of them was applied for you
```

Read it as a list of decisions that were made for you, each with its reason.

- **Each `D` item became one field**, with a **type** in place of a conversion code. `MD2` became `number(2)`, a number with exactly two
  decimals, and the stored `500000` will be `5000.00`. `D4/` became `date`, and a day number will be stored as `YYYYMMDD` (`20260115`).
  A value with no conversion is `text`.
- **A name holds no dot**, so `CREDIT.LIMIT` is `CREDIT_LIMIT`. Each rename is listed, so that you can find the places that use the old
  name.
- **A calculated item (`I` type) became a computed field**, marked `needs review`. `SHORT_NAME` uses `[1,10]`, which WebMV's language
  does not have; the import kept it with its error and did not drop it.
- **Nothing is enforced.** Every field arrives unchecked, because an import never refuses data.

The same for the orders:

```wmv-run
wmv conv --dict work/sd/ORDERS.DIC --dry-run work/sd/ORDERS
```

```output
dictionary import of ORDERS from work/sd/ORDERS.DIC (dry run: nothing was written)
data: read 5, written 5, skipped 0
summary: 6 field(s), 1 group(s), 0 computed field(s) needing review (0 of them views of a field), 0 item(s) not created, 0 ref suggestion(s)
fields that would be created (described, none enforced):
  CUSTOMER pos 1 text single from CUSTOMER: no conversion and not right-justified: text
  ORDER_DATE pos 2 date single from ORDER.DATE: D4/: day numbers become dates (stored as YYYYMMDD); display pattern legacy conversion: D4/; 4 converted, 1 kept as is, 1 not valid for date
  STATUS pos 3 text single from STATUS: no conversion and not right-justified: text
  LINE_SKU pos 4 text multi group LINES from LINE.SKU: no conversion and not right-justified: text
  LINE_QTY pos 5 integer multi group LINES from LINE.QTY: MD0: whole numbers; 7 converted, 0 kept as is
  LINE_PRICE pos 6 number(2) multi group LINES from LINE.PRICE: MD2: stored integers become decimals with 2 place(s); 7 converted, 0 kept as is
groups (associations, and one for each field with subvalues in none):
  LINES: LINE_SKU, LINE_QTY, LINE_PRICE
notes:
  @ID (position 0) is the id column's heading ("Order#"): the id is headed ID
review (6 item(s) need a person):
  ORDER.DATE was renamed ORDER_DATE: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.SKU was renamed LINE_SKU: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.QTY was renamed LINE_QTY: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.PRICE was renamed LINE_PRICE: the dot means only "a member of", so names hold none (letters, digits and '_')
  ORDER_DATE: the conversion "D4/" has no direct equivalent: kept as a `legacy conversion` display pattern
  ORDER_DATE: 1 value(s) did not convert and were left as they were (e.g. O5: "soon"): they are invalid until fixed
catalog check would report 1 value(s) that do not fit their field's type (counted from the converted values)
next steps:
  wmv catalog check ORDERS --db DB   (every value that does not fit its field, by field)
  wmv catalog checked ORDERS CUSTOMER on --db DB   (turn enforcement on for a field that reports no violation; imported fields arrive unchecked)
  read the review items, the computed fields marked needs review, and the ref suggestions above; none of them was applied for you
```

- **The association `LINES` became a group**: the three fields that were kept together by an association name are kept together
  here, so that the first quantity still belongs to the first price.
- **The date `soon` was not converted.** It stays as it was, and the report counts it. It is data, and WebMV never throws data away or
  guesses what it meant. Section 8.5 finds it again.
- **`CUSTOMER` is plain text.** The import describes position 1 as a text field, although its values are the ids of customers. The
  import does not make references. It is your decision, and section 8.4 takes it.

**Try it.** Run the same two commands for the other files, and find the line that counts converted and kept values for `LINE_PRICE`.

### 8.4 Import the data and the dictionaries

Two things in these dictionaries are better described by you than by the import:

- `CUSTOMER` in `ORDERS` should be a **reference** to the customer file, so that a query can follow it. The import can only make a
  text field there. `wmv catalog drop FILE FIELD --db DB` removes a described field, but a position is never given to a second field, so
  the position cannot become a reference afterwards.
- `TAX.ID` in `CUSTOMER` should be an **encrypted** field. The import does not encrypt, and a field that is already described stays as
  it is.

So the import is given a copy of each dictionary with that one item left out, and you describe those two positions yourself. (In an
SD system you would copy the dictionary file and delete the item.) The copies are the files `CUSTOMER.IMPORT.DIC` and
`ORDERS.IMPORT.DIC` that the script made.

First make an empty database. The folder holds secrets, so it is private to you.

```wmv-run
mkdir -m 700 work/data
wmv db create shop --data-dir work/data
```

```output
made master key file work/data/system.master (a development convenience: keep it apart from the data)
created database shop
```

Then import. `--into shop` puts the file in that database, and the file keeps the name of the source:

```wmv-run
wmv conv --key-file work/data/system.master --data-dir work/data --dict work/sd/CUSTOMER.IMPORT.DIC work/sd/CUSTOMER --into shop
```

```output
dictionary import of CUSTOMER from work/sd/CUSTOMER.IMPORT.DIC
data: read 4, written 4, skipped 0
summary: 5 field(s), 0 group(s), 2 computed field(s) needing review (0 of them views of a field), 0 item(s) not created, 0 ref suggestion(s)
fields created (described, none enforced):
  NAME pos 1 text single from NAME: no conversion and not right-justified: text
  STATE pos 2 text single from STATE: no conversion and not right-justified: text
  SINCE pos 3 date single from SINCE: D4/: day numbers become dates (stored as YYYYMMDD); display pattern legacy conversion: D4/; 4 converted, 0 kept as is
  PHONE pos 4 text multi from PHONE: no conversion and not right-justified: text
  CREDIT_LIMIT pos 5 number(2) single from CREDIT.LIMIT: MD2: stored integers become decimals with 2 place(s); 4 converted, 0 kept as is
computed fields (all marked needs review):
  NAME_UP text from NAME.UP: I-type: no conversion = UPCASE(@RECORD<1>); compiles
  SHORT_NAME text from SHORT.NAME: I-type: no conversion = @RECORD<1>[1,10]; does not compile (B0191: the substring s[...] is removed: write left(s, n) or mid(s, start, n); `wmv basic convert` rewrites it (in: @RECORD<1>[1,10])); kept with its error
notes:
  @ID (position 0) is the id column's heading ("Cust#"): the id is headed ID
review (4 item(s) need a person):
  CREDIT.LIMIT was renamed CREDIT_LIMIT: the dot means only "a member of", so names hold none (letters, digits and '_')
  SINCE: the conversion "D4/" has no direct equivalent: kept as a `legacy conversion` display pattern
  NAME.UP was renamed NAME_UP: the dot means only "a member of", so names hold none (letters, digits and '_')
  SHORT.NAME was renamed SHORT_NAME: the dot means only "a member of", so names hold none (letters, digits and '_')
catalog check: 4 record(s), 0 value(s) that do not fit their field's type
next steps:
  wmv catalog check CUSTOMER --db shop   (every value that does not fit its field, by field)
  wmv catalog checked CUSTOMER NAME on --db shop   (turn enforcement on for a field that reports no violation; imported fields arrive unchecked)
  read the review items, the computed fields marked needs review, and the ref suggestions above; none of them was applied for you
```

```wmv-run
wmv conv --key-file work/data/system.master --data-dir work/data --dict work/sd/ORDERS.IMPORT.DIC work/sd/ORDERS --into shop
```

```output
dictionary import of ORDERS from work/sd/ORDERS.IMPORT.DIC
data: read 5, written 5, skipped 0
summary: 5 field(s), 1 group(s), 0 computed field(s) needing review (0 of them views of a field), 0 item(s) not created, 0 ref suggestion(s)
fields created (described, none enforced):
  ORDER_DATE pos 2 date single from ORDER.DATE: D4/: day numbers become dates (stored as YYYYMMDD); display pattern legacy conversion: D4/; 4 converted, 1 kept as is, 1 not valid for date
  STATUS pos 3 text single from STATUS: no conversion and not right-justified: text
  LINE_SKU pos 4 text multi group LINES from LINE.SKU: no conversion and not right-justified: text
  LINE_QTY pos 5 integer multi group LINES from LINE.QTY: MD0: whole numbers; 7 converted, 0 kept as is
  LINE_PRICE pos 6 number(2) multi group LINES from LINE.PRICE: MD2: stored integers become decimals with 2 place(s); 7 converted, 0 kept as is
groups (associations, and one for each field with subvalues in none):
  LINES: LINE_SKU, LINE_QTY, LINE_PRICE
notes:
  @ID (position 0) is the id column's heading ("Order#"): the id is headed ID
review (6 item(s) need a person):
  ORDER.DATE was renamed ORDER_DATE: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.SKU was renamed LINE_SKU: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.QTY was renamed LINE_QTY: the dot means only "a member of", so names hold none (letters, digits and '_')
  LINE.PRICE was renamed LINE_PRICE: the dot means only "a member of", so names hold none (letters, digits and '_')
  ORDER_DATE: the conversion "D4/" has no direct equivalent: kept as a `legacy conversion` display pattern
  ORDER_DATE: 1 value(s) did not convert and were left as they were (e.g. O5: "soon"): they are invalid until fixed
catalog check: 5 record(s), 1 value(s) that do not fit their field's type
  e.g. ORDERS O5: ORDER_DATE holds 'soon', which is not a valid date
next steps:
  wmv catalog check ORDERS --db shop   (every value that does not fit its field, by field)
  wmv catalog checked ORDERS STATUS on --db shop   (turn enforcement on for a field that reports no violation; imported fields arrive unchecked)
  read the review items, the computed fields marked needs review, and the ref suggestions above; none of them was applied for you
```

The old file was **not changed**: the import opens it read-only. The data is now in `shop`, with the dates and money converted.

```wmv-run
wmv query run 'LIST ORDERS' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
ID    Date        Status  Item                 Qty          Price
----  ----------  ------  ------------------  ----  -------------
O1    2026-04-01  OPEN    BIKE-R56, HELMET-L  1, 2  449.99, 35.00
O2    2026-04-09  PAID    LOCK-U                 3          19.95
O3    2026-04-10  OPEN    TYRE-700, TUBE-700  2, 4    28.50, 6.25
O4    2026-04-12  PAID    PUMP-F                 1          24.00
O5    soon        open    BELL-1                12           4.50
5 record(s) listed
```

The dates are dates, `449.99` is money, and `O5` still says `soon`. Nothing in the column `CUSTOMER` shows yet, because that position is not
described: you do it in the next section.

**Try it.** Run `wmv dump --catalog --key-file work/data/system.master work/data/shop` and find the record of the file `ORDERS`.

### 8.5 Settle what the import left for you

The import's review said what needs a person. Work through it in the order that follows.

**A reference.** The orders' `CUSTOMER` holds a customer id. Describe position 1 of `ORDERS` as a reference to `CUSTOMER`, with a
name for the way back (`ORDERS_PLACED`, seen from a customer). Then a query follows it with the dot, which replaces `TRANS` and a join:

```wmv-run
wmv catalog ref ORDERS CUSTOMER CUSTOMER --reverse ORDERS_PLACED --pos 1 --data-dir work/data --key-file work/data/system.master --db shop
wmv query run 'LIST ORDERS CUSTOMER.NAME ORDER_DATE STATUS' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
{"file":"ORDERS","field":"CUSTOMER","id":6,"pos":1}
ID    Name          Date        Status
----  ------------  ----------  ------
O1    Zürich Bikes  2026-04-01  OPEN
O2    Zürich Bikes  2026-04-09  PAID
O3    Blue Fox      2026-04-10  OPEN
O4    Acme Tools    2026-04-12  PAID
O5                  soon        open
5 record(s) listed
```

`O5` has no name, because there is no customer `C9999`. In the old system that was an empty cell, and nobody knew. Ask the catalog
for every value that does not fit, and look at the other direction of the reference:

```wmv-run
wmv query run 'LIST CUSTOMER NAME ORDERS_PLACED.ORDER_DATE' --data-dir work/data --key-file work/data/system.master --db shop
wmv catalog check ORDERS --data-dir work/data --key-file work/data/system.master --db shop
```

```output exit=1
ID     Name          Date
-----  ------------  ----------------------
C1001  Zürich Bikes  2026-04-01, 2026-04-09
C1002  Acme Tools    2026-04-12
C1003  Blue Fox      2026-04-10
C1004  Rapid Wheels
4 record(s) listed
catalog check ORDERS: 5 record(s), 2 violation(s)
  CUSTOMER: 1 missing_ref
  ORDER_DATE: 1 invalid
  e.g. ORDERS O5: CUSTOMER refers to 'C9999', which is not in CUSTOMER
  e.g. ORDERS O5: ORDER_DATE holds 'soon', which is not a valid date
```

`catalog check` ends with exit status 1 when anything is wrong, so a script can test it. You can find the bad date by itself with
`IS INVALID`. Then turn **enforcement** on for a field that reports no violation. A field that does report one is refused, and the
message names the record:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE WHERE ORDER_DATE IS INVALID' --data-dir work/data --key-file work/data/system.master --db shop
wmv catalog checked ORDERS ORDER_DATE on --data-dir work/data --key-file work/data/system.master --db shop
wmv catalog checked ORDERS STATUS on --data-dir work/data --key-file work/data/system.master --db shop
```

```output
ID    Date
----  ----
O5    soon
1 record(s) listed
wmv catalog: ORDERS ORDER_DATE cannot be checked yet: 1 violation(s), e.g. ORDERS O5: ORDER_DATE holds 'soon', which is not a valid date
{"file":"ORDERS","field":"STATUS","checked":true}
```

`STATUS` is checked now: from here on a commit that breaks a rule of a checked field is refused. `ORDER_DATE` waits until `O5` is
corrected. WebMV did not correct it for you, and it never will.

**The calculated items.** `SHORT_NAME` has an old substring in it, and a query that names it says so:

```wmv-run
wmv query run 'LIST CUSTOMER NAME SHORT_NAME' --data-dir work/data --key-file work/data/system.master --db shop
```

```output exit=1
query.computed: computed field SHORT_NAME does not compile yet (B0191: the substring s[...] is removed: write left(s, n) or mid(s, start, n); `wmv basic convert` rewrites it (in: @RECORD<1>[1,10])): fix it with the catalog's computed change
```

A formula that cannot work does not stop you changing anything else in the catalog; it only fails when it is used. Rewrite both
formulas so that they name the fields they read (`name`, not `@RECORD<1>`), which does not depend on where a field sits, and then
describe `TAX_ID` as **encrypted**:

```wmv-run
wmv catalog computed CUSTOMER NAME_UP --formula 'upcase(name)' --approve --data-dir work/data --key-file work/data/system.master --db shop
wmv catalog computed CUSTOMER SHORT_NAME --formula 'left(name, 10)' --approve --data-dir work/data --key-file work/data/system.master --db shop
wmv catalog field CUSTOMER TAX_ID --pos 6 --type text --encrypted --data-dir work/data --key-file work/data/system.master --db shop
wmv query run 'LIST CUSTOMER NAME TAX_ID NAME_UP SHORT_NAME' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
{"file":"CUSTOMER","field":"NAME_UP"}
{"file":"CUSTOMER","field":"SHORT_NAME"}
{"file":"CUSTOMER","field":"TAX_ID","id":8,"pos":6}
ID     Name          TAX_ID  Name in capitals  Short name
-----  ------------  ------  ----------------  ----------
C1001  Zürich Bikes  ***     ZÜRICH BIKES      Zürich Bik
C1002  Acme Tools    ***     ACME TOOLS        Acme Tools
C1003  Blue Fox      ***     BLUE FOX          Blue Fox
C1004  Rapid Wheels          RAPID WHEELS      Rapid Whee
4 record(s) listed
```

`--approve` says that a person has read the formula. The tax ids that were already in the file are sealed in the same change, and
everyone who has not been given the right to decrypt them sees `***`, an administrator included. In the stored record (the sealed text
is cut off, because it is different every time):

```wmv-run
wmv dump --key-file work/data/system.master work/data/shop --file CUSTOMER | sed 's/\\u0001e2:[^"]*/(sealed)/'
```

```output
{"id":"C1001","fields":[[["Zürich Bikes"]],[["CA"]],[["20260115"]],[["555-0101"],["555-0102"]],[["5000.00"]],[["(sealed)"]]]}
{"id":"C1002","fields":[[["Acme Tools"]],[["NY"]],[["20260220"]],[["555-0201"]],[["1500.00"]],[["(sealed)"]]]}
{"id":"C1003","fields":[[["Blue Fox"]],[["CA"]],[["20260302"]],[["555-0301"],["555-0302"],["555-0303"]],[["2500.50"]],[["(sealed)"]]]}
{"id":"C1004","fields":[[["Rapid Wheels"]],[["WA"]],[["20260318"]],[[""]],[["0.00"]],[[""]]]}
```

The date is stored as `20260115` and the money as `5000.00`: the **stored forms**. A program that reads them sees these forms, not day
numbers. Section 8.7 returns to that, because it decides what your old programs need.

**Try it.** Run `LIST CUSTOMER NAME PHONE`. Customer `C1004` has no phone number: what does the column show, and is that a mistake?

### 8.6 Convert the sentences

The old system ran sentences from the terminal: `LIST ORDERS ...`. Some of their words changed in WebMV (the condition word is `WHERE`,
and `BY.DSND key` is `BY key DESC`), three of their meanings changed, and the dot in a name is gone. Run an old sentence as it was
written. It lists the orders that are not paid, the newest first:

```wmv-run
wmv query run 'LIST ORDERS ORDER.DATE WITH STATUS <> "PAID" BY.DSND ORDER.DATE' --data-dir work/data --key-file work/data/system.master --db shop
```

```output exit=1
query.removed_keyword: WITH was retired: write WHERE The same sentence in the new words: LIST ORDERS ORDER.DATE WHERE STATUS <> "PAID" BY ORDER.DATE DESC
  LIST ORDERS ORDER.DATE WITH STATUS <> "PAID" BY.DSND ORDER.DATE
                         ^^^^
  suggestion: WHERE
  suggestion: LIST ORDERS ORDER.DATE WHERE STATUS <> "PAID" BY ORDER.DATE DESC
```

It stops at the first old word, and the message holds the whole sentence in the new words, ready to run. The dotted name is still
in it. Run that sentence:

```wmv-run
wmv query run 'LIST ORDERS ORDER.DATE WHERE STATUS <> "PAID" BY ORDER.DATE DESC' --data-dir work/data --key-file work/data/system.master --db shop
```

```output exit=1
query.unknown_word: ORDER is not a field or relationship of ORDERS
  LIST ORDERS ORDER.DATE WHERE STATUS <> "PAID" BY ORDER.DATE DESC
              ^^^^^
  suggestion: ORDER_DATE
```

It stops again, and it says what to write: a name holds no dot, so write the name with `_`. A column that belongs to a group is written
with the name of the group in front, as chapter 4 showed: the quantity of a line is `LINES.LINE_QTY`. The converter does both the
words and the group names. It needs the database to know which names are columns of a group, so give it `--db`. Take a sentence with
`EVERY`, because in an old system `EVERY LINE.QTY > 1` was also true for an order that had no quantity at all:

```wmv-run
wmv query convert 'LIST ORDERS ORDER_DATE WITH STATUS <> "PAID" AND EVERY LINE_QTY > 1 BY.DSND ORDER_DATE' --data-dir work/data --key-file work/data/system.master --db shop
wmv query run 'LIST ORDERS ORDER_DATE WHERE STATUS <> "PAID" AND EVERY LINES.LINE_QTY > 1 BY ORDER_DATE DESC' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
LIST ORDERS ORDER_DATE WHERE STATUS <> "PAID" AND EVERY LINES.LINE_QTY > 1 BY ORDER_DATE DESC
note: at character 24: `WITH` is now `WHERE`
note: at character 69: `BY.DSND` is now `BY`
note: at character 87: added `DESC`
note: at character 56: added `LINES.`
ID    Date
----  ----------
O5    soon
O3    2026-04-10
2 record(s) listed
```

`wmv query convert` writes the sentence in the new words, which gives the same records, and prints a note for each change. It does
not rename a dotted name: that, you do yourself (the query told you the new name). It does not change what a plain `<>` or `EVERY`
means either, and the meaning is the new one: `EVERY LINES.LINE_QTY > 1` needs at least one value, so an order with no lines is not in
the answer; add `OR LINES.LINE_QTY IS EMPTY` to include it. `STATUS <> "PAID"` means that no value of `STATUS` is `PAID`; write
`ANY STATUS <> "PAID"` for "some value is not `PAID`". Mixing `AND` and `OR` without parentheses, which an old system grouped from left
to right, is refused outright, and you choose the grouping:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE WHERE STATUS = "OPEN" OR LINES.LINE_QTY > 2 AND CUSTOMER = "C1001"' --data-dir work/data --key-file work/data/system.master --db shop
```

```output exit=1
query.mixed_and_or: AND and OR are mixed without parentheses: wmv will not choose an order for you
  LIST ORDERS ORDER_DATE WHERE STATUS = "OPEN" OR LINES.LINE_QTY > 2 AND CUSTOMER = "C1001"
                                                                     ^^^
  suggestion: (a AND b) OR c
  suggestion: a AND (b OR c)
```

**Try it.** Write the three-condition sentence with the parentheses you would have wanted, and run it.

### 8.7 Convert a program: `ORDER.TOTAL`

This is the first old program. It reads an order and its customer, prints the date, and adds up the lines. It took its order id
with `INPUT` at a terminal; WebMV has no terminal, so here the id is a **parameter** of a subroutine (and a program that did ask a
person a question is rebuilt around a form: the converter lists every `INPUT` and screen position it meets and never drops one).

```text
SUBROUTINE ORDER.TOTAL(ORDER.ID)
* ORDER.TOTAL - print one order and its total
* Chapter 18: an old program, as it was written for an SD / QM / Pick system.
* (It took its order id with INPUT at a terminal; WebMV has no terminal, so the id is a parameter.)
EQUATE LINE.WIDTH TO 12
OPEN 'ORDERS' TO ORDERS.F ELSE STOP 'NO ORDERS FILE'
OPEN 'CUSTOMER' TO CUST.F ELSE STOP 'NO CUSTOMER FILE'
READ ORDER FROM ORDERS.F, ORDER.ID ELSE
   CRT 'NO SUCH ORDER ':ORDER.ID
   STOP
END
READ CUST FROM CUST.F, ORDER<1> ELSE CUST = 'UNKNOWN CUSTOMER'
CRT 'ORDER ':ORDER.ID:' OF ':CUST<1>
CRT 'DATE   ':OCONV(ORDER<2>, 'D4/')
TOTAL = 0
FOR I = 1 TO DCOUNT(ORDER<4>, @VM)
   GOSUB LINE.AMOUNT
   TOTAL = TOTAL + AMOUNT
NEXT I
CRT 'TOTAL  ':OCONV(TOTAL, 'MD2')
RETURN
LINE.AMOUNT:
   AMOUNT = ORDER<5,I> * ORDER<6,I>
   CRT '  ':ORDER<4,I> 'L#12':ORDER<5,I> 'R#4':OCONV(AMOUNT, 'MD2') 'R#10'
   RETURN
END
```

`wmv basic convert` rewrites the old forms to the current language. Work on a copy. Without `--write` it shows the edits and writes nothing; the
last lines are its count by kind, and the lines it leaves for a person (`not rewritten`) are kept apart here with `grep`:

```wmv-run
cp -r examples_mv/BP work/bp
wmv basic convert work/bp | tail -15
wmv basic convert work/bp | grep 'not rewritten'
```

```output
  CRT / DISPLAY            rewritten    11   left     0
  EQUATE                   rewritten     1   left     0
  GOSUB                    rewritten     1   left     0
  OCONV / ICONV            rewritten     6   left     2
  PRECISION                rewritten     0   left     1
  bare end                 rewritten     2   left     1
  collection / list form   rewritten     2   left     0
  comment form             rewritten     7   left     0
  dotted name              rewritten    13   left     0
  file statement           rewritten     6   left     0
  format after a value     rewritten     6   left     0
  local routine            rewritten     1   left     0
  lock / transaction       rewritten     0   left     2
  matrix (DIM / MAT)       rewritten     0   left     2
  name spelling            rewritten     3   left     0
work/bp/credit.check.bas:6:4: not rewritten [B0260] lock / transaction: the LOCKED clause names a lock held by someone else, which `transaction` does not wait on: it needs a person
work/bp/credit.check.bas:12:4: not rewritten [B0240] bare end: the statement it closes is left for a person: its closer stays with it
work/bp/credit.check.bas:18:4: not rewritten [B0260] lock / transaction: a lock held over other work needs a person: put the work that must not be interrupted inside `transaction` ... `end transaction`
work/bp/open.orders.bas:3:1: not rewritten [precision] PRECISION: PRECISION sets only how many places a computed number SHOWS; arithmetic keeps the full decimal and no longer rounds each step: write round(x, n) where the program relied on the rounding
work/bp/open.orders.bas:4:1: not rewritten [B0202] COMMON: COMMON needs a person: which program owns each variable, and for how long it lives, decides the module
work/bp/open.orders.bas:6:1: not rewritten [B0201] matrix (DIM / MAT): DIM needs a person: the shape of the data decides the list, collection or record value that replaces it
work/bp/open.orders.bas:12:4: not rewritten [B0201] matrix (DIM / MAT): MATREAD needs a person: the shape of the data decides the list, collection or record value that replaces it
work/bp/order.total.bas:20:17: not rewritten [B0198] OCONV / ICONV: the money code MD2 needs to know the form of the value: a stored number (a decimal) is written format(x, decimals = 2) with no division, a scaled integer the program made (cents) is written format(x / 100, decimals = 2); the converter cannot tell which this value is, so write it by hand
work/bp/order.total.bas:24:116: not rewritten [B0198] OCONV / ICONV: the money code MD2 needs to know the form of the value: a stored number (a decimal) is written format(x, decimals = 2) with no division, a scaled integer the program made (cents) is written format(x / 100, decimals = 2); the converter cannot tell which this value is, so write it by hand
```

The first line of the full output counts 63 edits and 9 items left for a person (the tail above starts below it). `order.total.bas` took the dotted names, `CRT`, `EQUATE`, the two `OPEN`s (dropped: a file is named where it is used), the `READ ... ELSE` lines (now `has` and `read`), `DCOUNT` (now `count`), the `GOSUB` block (now a `subroutine` that is called, with a `shared` line for the variables it uses), the
`@VM` and the masks. The comments changed too: a line that starts with `*` is the older form, which WebMV still reads, and the converter writes `//`. It left two `OCONV(..., 'MD2')` for a person, and the note says why: the converter cannot know whether the value
is a stored decimal (`format(x, decimals = 2)`, no division) or a scaled integer that the program made (`x / 100`). That depends on your
data, so it asks. Write the edits, and let `wmv basic fmt` set the layout and the lower case:

```wmv-run
wmv basic convert --write work/bp | tail -1
wmv basic fmt --write work/bp/order.total.bas work/bp/open.orders.bas work/bp/credit.check.bas
cat work/bp/order.total.bas
```

```output
  name spelling            rewritten     3   left     0
subroutine order_total(order_id)
// ORDER.TOTAL - print one order and its total
// Chapter 18: an old program, as it was written for an SD / QM / Pick system.
// (It took its order id with INPUT at a terminal; WebMV has no terminal, so the id is a parameter.)
const line_width = 12
if not has(orders, order_id) then
   print 'NO SUCH ORDER ' : order_id
   stop
end if
order = read(orders, order_id)
if has(customer, order<1>) then cust = read(customer, order<1>) else cust = 'UNKNOWN CUSTOMER'
print 'ORDER ' : order_id : ' OF ' : cust<1>
print 'DATE   ' : format(iso_date(order<2>), 'date.short')
total = 0
for i = 1 to count(order<4>, vm)
   call line_amount
   total = total + amount
next i
print 'TOTAL  ' : oconv(total, 'MD2')
return
subroutine line_amount
   shared amount, i, order
   amount = order<5, i> * order<6, i>
   print '  ' : format(order<4, i>, width = 12, align = 'left') : format(order<5, i>, width = 4, align = 'right') : format(oconv(amount, 'MD2'), width = 10, align = 'right')
   return
end subroutine
end
```

Two lines are still waiting for you. Run the program against the imported data, for order `O1`. `--arg` gives the program's parameter its value.
A program with an error is not run. There are two kinds of error: the two lines the converter listed, and every place that reads a
field of an order by its position. `wmv basic run --db` knows the shop's catalog, and in a described file a field is read by its
name (chapter 4, section 4.6), so `order<2>` is refused and the message names the field to write, `order.ORDER_DATE`. The converter
does not turn a position into a name. The command below shows only the lines that start an error:

```wmv-run
wmv basic run work/bp/order.total.bas --db shop --data-dir work/data --key-file work/data/system.master --arg O1 2>&1 | grep '^error'
```

```output
error[B0222]: order<1> reads CUSTOMER by position, and ORDERS is described: write order.CUSTOMER
error[B0222]: order<1> reads CUSTOMER by position, and ORDERS is described: write order.CUSTOMER
error[B0222]: order<2> reads ORDER_DATE by position, and ORDERS is described: write order.ORDER_DATE
error[B0222]: order<4> reads LINE_SKU by position, and ORDERS is described: write order.LINE_SKU
error[B0198]: OCONV() is removed: write format(value, 'date.short') and the other named formats, or upcase / downcase / field; `wmv basic convert` rewrites the common codes
error[B0222]: order<5> reads LINE_QTY by position, and ORDERS is described: write order.LINE_QTY
error[B0222]: order<6> reads LINE_PRICE by position, and ORDERS is described: write order.LINE_PRICE
error[B0222]: order<4> reads LINE_SKU by position, and ORDERS is described: write order.LINE_SKU
error[B0222]: order<5> reads LINE_QTY by position, and ORDERS is described: write order.LINE_QTY
error[B0198]: OCONV() is removed: write format(value, 'date.short') and the other named formats, or upcase / downcase / field; `wmv basic convert` rewrites the common codes
```

The `B0222` lines are the positions: each one says which field the position holds and what to write. The `B0198` lines are the two
money codes the converter left. Each message also shows the line of the program and a `help:` line, which the command leaves out.

This is the most important thing in this part. **The data's meaning changed at the import, and only you know which form each line
sees.** The converter does not guess for money, and it says so. For a date it did rewrite `OCONV(ORDER<2>, 'D4/')` to
`format(iso_date(order<2>), 'date.short')`, which is right for a day number, and `order<2>` is no longer a day number: it is a date,
stored as `20260401`. WebMV refuses day-number arithmetic on a date at once, with a message that names the functions to use. So you
have to write for the stored forms, and there is no switch that keeps the old ones: a date is a date, money is a decimal. Only where
the program itself makes a scaled integer is `x / 100` right. This is shorter, and it is the answer that lasts.

Here is the program written for the stored forms. Compared with the converter's result, it has no `iso_date` and no `oconv`, it
reads every field by its name (`order.order_date` goes straight to `format`), and the lines of the order are the rows of the group
`LINES`:

```wmv-basic file=ch18_order_total.bas
// Chapter 18, section 18.7: ORDER.TOTAL, converted
subroutine order_total(order_id)
if not has(ORDERS, order_id) then
   print 'no such order ':order_id
   stop
end if
order = read(ORDERS, order_id)
if has(CUSTOMER, order.customer) then
   cust = read(CUSTOMER, order.customer)
   cust_name = cust.name
else
   cust_name = 'unknown customer'
end if
print 'order ':order_id:' of ':cust_name
print 'date   ':format(order.order_date, 'date.short')
total = 0
for i = 1 to order.lines..count
   call line_amount
   total = total + amount
next i
print 'total  ':format(total, decimals = 2)
return

subroutine line_amount
   shared amount, i, order
   amount = order.lines[i].line_qty * order.lines[i].line_price
   print '  ':format(order.lines[i].line_sku, width = 12, align = 'left'):format(order.lines[i].line_qty, width = 4, align = 'right'):format(amount, decimals = 2, width = 10)
end subroutine

end
```

```wmv-run
wmv basic run programs/ch18_order_total.bas --db shop --data-dir work/data --key-file work/data/system.master --arg O1
wmv basic run programs/ch18_order_total.bas --db shop --data-dir work/data --key-file work/data/system.master --arg O5
wmv basic run programs/ch18_order_total.bas --db shop --data-dir work/data --key-file work/data/system.master --arg O9
```

```output
order O1 of Zürich Bikes
date   04/01/2026
  BIKE-R56       1    449.99
  HELMET-L       2     70.00
total  519.99
order O5 of unknown customer
date   <invalid: soon>
  BELL-1        12     54.00
total  54.00
invalid values: 1 read, 0 made, 0 written
no such order O9
```

The total is exact (`449.99 + 70.00`). Order `O5` shows the other change: the bad date is not hidden and does not stop the program. It is an **Invalid
value**, it prints as `<invalid: soon>`, and the run ends with a count of the invalid values it met. Bad data gives Invalid; bad code stops.

**Try it.** Change `'date.short'` to `'date.iso'` and run order `O2`.

### 8.8 Convert a program: `OPEN.ORDERS`

The second program lists the open orders. It uses four things that WebMV does not have: `PRECISION`, `COMMON`, a dimensioned array
(`DIM` and `MATREAD`) and a built `EXECUTE` of a `SELECT` sentence.

```text
* OPEN.ORDERS - list the open orders, oldest first, and say how many are old
* Chapter 18: an old program, as it was written for an SD / QM / Pick system.
PRECISION 2
COMMON /SHOP/ OLD.COUNT
OLD.COUNT = 0
DIM ROW(6)
OPEN 'ORDERS' TO ORDERS.F ELSE STOP 'NO ORDERS FILE'
EXECUTE 'SELECT ORDERS WHERE STATUS = "OPEN" BY ORDER.DATE'
CUTOFF = ICONV('04/05/2026', 'D4/')
LOOP
   READNEXT ID ELSE EXIT
   MATREAD ROW FROM ORDERS.F, ID ELSE CONTINUE
   IF ROW(2) < CUTOFF THEN OLD.COUNT = OLD.COUNT + 1
   LINES = DCOUNT(ROW(4), @VM)
   CRT ID 'L#6':OCONV(ROW(2), 'D2/') 'R#10':LINES 'R#4':' line(s)'
REPEAT
CRT OLD.COUNT:' open order(s) before ':OCONV(CUTOFF, 'D4/')
CRT 'Report run ':OCONV(@DATE, 'D4/'):' by ':@LOGNAME
END
```

The converter left four lines for a person, shown in the section before. After the rewrite, `wmv basic check` still refuses the file, and
says why for each one:

```wmv-run
wmv basic check work/bp/open.orders.bas | grep '^error'
```

```output
error[B0130]: COMMON has no lifetime: end it with SESSION (the console or API session) or RUN (one run)
error[B0202]: COMMON /SHOP/ is removed: share state through module-level variables of a module (USE) or session values
error[B0201]: DIM is removed: a matrix is a list, a collection or a record value
error[B0201]: MATREAD is removed: READ the record into a variable (a record value once fields have names)
```

Decide each one as a person. In this program:

- `COMMON /SHOP/ OLD.COUNT` shares a count that nothing else reads. It becomes an ordinary variable, `old_count`.
- `DIM ROW(6)` and `MATREAD` read a record into a numbered array. A plain `read` puts the record in one variable, and `row.order_date`
  is the field.
- `PRECISION 2` set how many places a result showed. Arithmetic is exact now, so there is nothing to keep: where you want two places,
  you write `format(x, decimals = 2)` or `round(x, 2)`. Nothing here needed it.
- `OCONV(@DATE, 'D4/')` was rewritten by the converter to `format(today(), 'date.short')`, which is right: `today()` is already a
  date. It prints the day the program runs, so the program below leaves the line out and its output stays the same from one day to
  the next.

The built `EXECUTE 'SELECT ...'` is the last change, and the only one where WebMV's answer is not there yet:

```wmv-basic file=ch18_execute.bas
// Chapter 18, section 18.8: EXECUTE of a sentence does not run in BASIC yet
execute 'SELECT ORDERS WHERE STATUS = "OPEN" BY ORDER_DATE'
end
```

```wmv-run
wmv basic run programs/ch18_execute.bas --db shop --data-dir work/data --key-file work/data/system.master
```

```output exit=1
sys.feature.not_yet_available: EXECUTE (the query engine and command processor) is not yet available at line 2 of ch18_execute
  called from ch18_execute line 2
```

It stops with a message that names the statement and the line, and it does not pretend to work. Until it is built, a program selects a whole file with `select` and tests
each record with `if`, as the program below does. (The old program also sorted by date; this one lists in id order.) Note that
`execute` of a sentence **built from text** was never safe: a customer name with a quote in it would change the sentence. WebMV
refuses it in code that the API can reach (B0141), and a query takes a value as a **parameter** (`:name`; chapter 5).

```wmv-basic file=ch18_open_orders.bas
// Chapter 18, section 18.8: OPEN.ORDERS, converted
select ORDERS
cutoff = parse('04/05/2026', 'date')
old_count = 0
loop
   readnext id else exit
   if not has(ORDERS, id) then
      continue
   end if
   row = read(ORDERS, id)
   if row.status = 'OPEN' then
      if row.order_date < cutoff then old_count = old_count + 1
      lines = row.lines..count
      print format(id, width = 6, align = 'left'):format(row.order_date, 'date.short'):format(lines, width = 4, align = 'right'):' line(s)'
   end if
repeat
print old_count:' open order(s) before ':format(cutoff, 'date.short')
end
```

```wmv-run
wmv basic run programs/ch18_open_orders.bas --db shop --data-dir work/data --key-file work/data/system.master
```

```output
O1    04/01/2026   2 line(s)
O3    04/10/2026   2 line(s)
1 open order(s) before 04/05/2026
```

Two more changes are in it. The cutoff is made with `parse('04/05/2026', 'date')`, a date, and not with `ICONV` into a day number, so
`row.order_date < cutoff` compares a date with a date. And `parse` reads `04/05/2026` as the language of the session writes it (month first):
write the cutoff as `2026-04-05` when the program is used by people who write the day first.

**Try it.** Change the cutoff to `2026-04-11` and run again. Which orders are old now?

### 8.9 Convert a program: `CREDIT.CHECK`

The third program is a subroutine. It takes an amount from a customer's credit if the customer has enough, and it **locks** the record
while it works, so that two people cannot take the same credit at once.

```text
SUBROUTINE CREDIT.CHECK(CUST.ID, AMOUNT, OK)
* CREDIT.CHECK - OK is 1 when AMOUNT (in cents) is within the customer's credit limit
* Chapter 18: an old subroutine, as it was written for an SD / QM / Pick system.
   OK = 0
   OPEN 'CUSTOMER' TO CUST.F ELSE RETURN
   READU CUST FROM CUST.F, CUST.ID LOCKED
      CRT 'CUSTOMER ':CUST.ID:' IS BEING CHANGED'
      RETURN
   END ELSE
      CRT 'NO SUCH CUSTOMER ':CUST.ID
      RETURN
   END
   LIMIT = CUST<5>
   IF AMOUNT <= LIMIT THEN OK = 1
   IF AMOUNT > LIMIT AND LIMIT > 0 OR CUST<2> = 'WA' THEN
      CRT 'CHECK WHERE THE OFFICE: ':CUST<1>
   END
   RELEASE CUST.F, CUST.ID
   RETURN
END
```

The converter's edits to this file are the names, the `OPEN` (dropped), `CRT`, the comments and `byref`. It lists the lock for a person, together with the bare `END` that closes the `READU ... LOCKED` statement (it leaves that closer with the statement for you to settle), and it says nothing about a
second thing that a person must read, which the checker does say. That thing is the line with `AND` and `OR` without parentheses. An old system grouped it from left to right, as
`(AMOUNT > LIMIT AND LIMIT > 0) OR CUST<2> = 'WA'`. That is probably what was meant here, and WebMV makes you say it:

```wmv-run
wmv basic check work/bp/credit.check.bas | grep '^error'
wmv basic lint work/bp/credit.check.bas | grep '^lint'
```

```output
error[B0260]: READU is removed: a lock is a `transaction` ... `end transaction` block now (the work inside it is one unit and a change by someone else raises `record.conflict`); `wmv basic convert` rewrites the READU ... WRITE pair
error[B0240]: a bare `end` does not say what it closes: write `end if`
error[B0120]: AND and OR mixed without parentheses: SD gives them equal precedence and groups left to right, so this means (amount > limit and limit > 0) or cust<2> = 'WA'
error[B0260]: RELEASE is removed: a lock is a `transaction` ... `end transaction` block now (the work inside it is one unit and a change by someone else raises `record.conflict`); `wmv basic convert` rewrites the READU ... WRITE pair
lint[B2001]: AND and OR mixed without parentheses: SD gives them equal precedence and groups left to right, so this means (amount > limit and limit > 0) or cust<2> = 'WA'
```

The other is the lock, which the converter lists for a person (the two `B0260` lines of section 8.7; the `B0240` line is the bare `end` of its `LOCKED` branch) and the checker refuses, because
only a person can tell what the lock protected. The old program takes a lock with `READU` and gives it back with `RELEASE`, and it
has a branch for a record that is `LOCKED` by someone else. A lock that a program holds can be left behind by an error, and nothing
in the file shows the lock was needed. Here it guards a read followed by a write, and WebMV's form for that is a **transaction**:
the reads and writes between `transaction` and `end transaction` are written together or not at all, and the end commits. There is
no `LOCKED` branch: a write in a transaction that meets a record someone else holds waits a few seconds for it, and then raises
an error that the program can catch. The money is a decimal now, so the amounts are no longer cents:

```wmv-basic file=ch18_credit_check.bas
// Chapter 18, section 18.9: CREDIT.CHECK, converted
subroutine ch18_credit_check(cust_id, amount, byref ok)
   ok = 0
   transaction
      if has(CUSTOMER, cust_id) then
         cust = read(CUSTOMER, cust_id)
         limit = cust.credit_limit
         if amount <= limit then
            cust.credit_limit = limit - amount
            write cust
            ok = 1
         end if
         if (amount > limit and limit > 0) or cust.state = 'WA' then
            print 'check with the office: ':cust.name
         end if
      else
         print 'no such customer ':cust_id
      end if
   end transaction
   return
end
```

(The old program only checked. This one also takes the amount, so that the lock mattered. A program is called by its file name, so the
subroutine is named like its file, `ch18_credit_check`.) A caller follows. `--project .` is where `call` looks for the subroutine, in
the folder `programs`:

```wmv-basic file=ch18_credit_demo.bas
// Chapter 18, section 18.9: a caller of CREDIT.CHECK
call ch18_credit_check('C1001', 1200.50, ok)
print 'C1001, 1200.50: ':ok
call ch18_credit_check('C1001', 4000, ok)
print 'C1001, 4000: ':ok
call ch18_credit_check('C1004', 10, ok)
print 'C1004, 10: ':ok
call ch18_credit_check('C9000', 5, ok)
print 'C9000, 5: ':ok
if not has(CUSTOMER, 'C1001') then
   stop 'no C1001'
end if
cust = read(CUSTOMER, 'C1001')
print 'credit left for C1001: ':format(cust.credit_limit, decimals = 2)
end
```

The checks come after the tests of section 8.10, because this run changes the data. Nothing is run yet.

**Try it.** Say which of the four calls takes credit, and which prints a message. Check your answer in section 8.11.

### 8.10 Test the converted program

A test is a program whose first line is `test 'name'`. It runs against a database in memory that is filled from a file next to it
(`NAME.json`), with a frozen clock, so it never touches the shop's data and always gives the same answer. This test calls the
subroutine twice and checks the credit that is left. The files are in `examples_bp_tests/tests`:

```text
test 'credit check reserves credit'
// Chapter 18, section 18.10: a test of CREDIT.CHECK
call ch18_credit_check('C1', 100, ok)
assert ok = 1, 'an amount within the limit is accepted'
call ch18_credit_check('C1', 950, ok)
assert ok = 0, 'an amount over what is left is refused'
if not has(customer, 'C1') then
   stop 'no C1'
end if
cust = read(customer, 'C1')
assert cust<5> = 900, 'only the accepted amount was taken'
end
```

```json
{"clock":"2026-11-24T10:00:00","seed":1,
 "files":{"customer":{"fields":[{"name":"name","type":"text"},{"name":"state","type":"text"},{"name":"since","type":"date"},{"name":"phone","type":"text"},{"name":"credit_limit","type":"number(2)"}]}},
 "fixtures":[{"file":"customer","id":"C1","fields":["Test Shop","CA","2026-01-01","555-0000","1000.00"]}]}
```

```wmv-run
wmv basic test --project examples_bp examples_bp_tests/tests/ch18_credit_test.bas
```

```output
PASSED  credit check reserves credit  (examples_bp_tests/tests/ch18_credit_test.bas)
1 passed, 0 failed, 0 errors
```

Chapter 21 of the book teaches tests.

**Try it.** Change `900` in the last `assert` to `901` and run the test again. What does the report say?

### 8.11 Run it on the real data, and check what you have

Now run the caller. It changes the credit of `C1001` in the database.

```wmv-run
wmv basic run programs/ch18_credit_demo.bas --project . --db shop --data-dir work/data --key-file work/data/system.master
wmv query run 'LIST CUSTOMER NAME CREDIT_LIMIT' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
C1001, 1200.50: 1
check with the office: Zürich Bikes
C1001, 4000: 0
check with the office: Rapid Wheels
C1004, 10: 0
no such customer C9000
C9000, 5: 0
credit left for C1001: 3799.50
ID     Name          Credit limit
-----  ------------  ------------
C1001  Zürich Bikes       3799.50
C1002  Acme Tools         1500.00
C1003  Blue Fox           2500.50
C1004  Rapid Wheels          0.00
4 record(s) listed
```

The first call took `1200.50` from `5000.00`. The second asked for `4000`, which is more than the `3799.50` that was left: refused, with
the message for an amount over the limit. The third, for `C1004`, is refused too, and the message names the customer, because that
customer is in state `WA`. The fourth names a customer who is not there.

Last, a check that the old system did not have. The audit trail of the database is a chain, each entry holding the hash
of the one before it, and `wmv audit verify` checks that nothing was changed or removed. The hash is cut from the line here:

```wmv-run
wmv audit verify --db shop --data-dir work/data --key-file work/data/system.master | cut -d';' -f1
```

```output
shop: audit chain of 81 entries verifies
shop: 24 transaction archive frame(s) authenticate, and the anchors between the journals match
```

**Try it.** Run `wmv audit verify` again after one more import or change, and watch the number of entries grow.

### What the conversion never does, in this example

> **Coming from MV: what the tools will not do for you, and why.**
>
> - **They never change the old file.** The import opens an SD file read-only, and the converter works on a copy unless you say
>   `--write`.
> - **They never guess.** A value that does not convert (`soon`) is kept as it was and counted. A formula they cannot be sure of is kept
>   with its error. A line whose meaning depends on your data (`COMMON`, `DIM`) is listed for a person.
> - **They never enforce.** Every imported field is unchecked until you turn checking on, field by field, for the fields that are
>   clean.
> - **They never make a reference or encrypt a field.** The import suggests, and you describe (section 8.4).
> - **They keep the old meaning of a line, not the old meaning of your data.** The data changed form at the import, so read each
>   converted line that touches a date or an amount (section 8.7).
> - **They do not remove a lock, they replace it.** A `READU` that guarded a write becomes a `transaction`. Read it (section 8.9).

### Summary

- You can look before you import: `wmv dump --sd` shows the records, and `wmv conv --dict ... --dry-run` shows the whole report and
  writes nothing.
- `wmv conv --dict` describes the file in the catalog from the old dictionary and converts day numbers and scaled money to dates and
  decimals. It never rejects data, never enforces, and never changes the SD file.
- Describe what the import cannot make: a reference (`wmv catalog ref`) and an encrypted field (`--encrypted`) are best made by you,
  before the import describes the position as plain text.
- `wmv query convert` writes an old sentence in the new words (`WITH`, `BY.DSND`, the names of group columns) and gives the same
  records; a dotted name and mixed `AND` / `OR` are for you.
- `wmv basic convert` rewrites the old forms and lists what only a person can decide. Then read the program once more for dates and
  money, locks and `EXECUTE`.
- A test with a frozen clock and an in-memory database (`wmv basic test`) shows that the converted program behaves.

### Exercises

1. A dictionary item `BALANCE` is a `D` item at position 7 with the conversion `MD2`, and a record holds `150050` there. What type does
   the import give the field, and what is stored?
2. Order `O5` has the date `soon`. Name two ways to deal with it, and say which one leaves the data as it is.
3. Convert the sentence `LIST ORDERS WITH EVERY LINE_QTY > 1 BY.DSND ORDER_DATE` with `--db shop`. What does it become, and is an
   order with no quantity in the answer?
4. The converter left `OCONV(TOTAL, 'MD2')` for a person. Why does it not choose, and what do you write when `total` is a stored
   amount such as `519.99`?

#### Answers

**1. A balance.** The conversion `MD2` gives the type `number(2)`, a number with exactly two decimals, and the stored integer `150050` becomes
`1500.50`. (The same table in [importing from SD](importing-from-sd.md): `1250` becomes `12.50`.)

**2. The date `soon`.** Two ways: correct the record (write a real date in place of `soon`, and then `wmv catalog checked ORDERS ORDER_DATE on --db shop`
is accepted), or leave the field unchecked and find the record whenever you need it with `WHERE ORDER_DATE IS INVALID`. The
second leaves the data as it is. WebMV never changes a value for you.

**3. A converted sentence.**

```wmv-run
wmv query convert 'LIST ORDERS WITH EVERY LINE_QTY > 1 BY.DSND ORDER_DATE' --data-dir work/data --key-file work/data/system.master --db shop
```

```output
LIST ORDERS WHERE EVERY LINES.LINE_QTY > 1 BY ORDER_DATE DESC
note: at character 13: `WITH` is now `WHERE`
note: at character 37: `BY.DSND` is now `BY`
note: at character 55: added `DESC`
note: at character 24: added `LINES.`
```

The converter changes the words and writes the group's name in front of the column. It does not change what `EVERY` means. In the old
system `EVERY` was true for an order that has no quantity; the converted sentence is false for such an order, because `EVERY` needs at
least one value. Add `OR LINES.LINE_QTY IS EMPTY` to include those orders.

**4. The money line.** `MD2` formats a number in cents when the value is a scaled integer, and a decimal when it is a stored amount,
and the converter cannot see which from the program text alone, so it lists the line (section 8.7). For a stored amount write
`print 'total  ':format(total, decimals = 2)`, with no division. For a scaled integer that the program made, `total / 100`.

*See also [appendix B](book/appendix-b-new-to-mv.md) of the book, which names the technologies that WebMV uses and an older multivalue
system did not have.*
