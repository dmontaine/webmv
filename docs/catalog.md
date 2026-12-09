Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# The catalog: describing your data

The catalog is the one description of a database: its files, the fields in them, what type each field holds, which fields point at
other files, and which fields are indexed. There is **one catalog per database**, not a dictionary per file, so any field in any
file can be queried by name ([queries.md](queries.md)).

**The catalog describes; it enforces only when you ask.** A file needs no description to hold records or to be queried. A field with
no definition is called by its position (`F1`, `F2`, `F3.2` for the second value of field 3). A definition says what a position
means, and queries read the values through it. Enforcement is switched on field by field (`checked`, below) and is off for data you
import.

All changes can be made with `wmv catalog ...` (server **stopped**) or, while the server runs, with
`POST /dbs/{db}/catalog/changes` ([api.md](api.md)). **A database has one owner:** while `wmv serve` has it, every `wmv catalog`
command is refused with `main is in use by another wmv process (pid N, wmv serve): use the API, or stop that process`
([getting-started.md](getting-started.md)). Every change is one audited transaction. Each subcommand takes `--data-dir DIR` and
`--key-file FILE`.

## Files

```
wmv catalog define CUSTOMERS --description "People and companies we sell to" --db main
```

```
{"file":"CUSTOMERS","keyspace":40}
```

A file's records and indexes start at keyspace **32**; the keyspaces below hold the database's own records ([upgrading.md](upgrading.md)).

`define` creates the file. If records already exist under that name - imported from SD (`wmv conv ... --into`) or written through
the API before anyone described the file - `define` **adopts** the file instead: the records stay as they are, the file gets its
description, and the answer says so:

```
wmv catalog define plain --description "An imported file" --db main
```

```
{"file":"plain","keyspace":41,"adopted":true}
```

So the schema can come later, as the page above promised: `wmv catalog field plain WORD --pos 1 --type text --db main` then describes
the existing records, and `wmv catalog check plain --db main` reported `13 record(s), 0 violation(s)`. Through the API, the `create_file`
change adopts in the same way. A file that is **already described** is refused (`the file CUSTOMERS is described already`, exit 1;
`409 catalog.exists` over the API); a file made through the API can be given a description with the `describe_file` change. A file's **id** is text, named `ID`. `wmv catalog show [FILE] --db DB`
prints the whole catalog, or one file, as JSON: its fields, a JSON Schema for a record, its relationships in both directions, groups
and the database time zone.

A file can be marked **sensitive**: every read of it is then written to the audit journal ([security.md](security.md)). That is set
through the API (`PATCH /dbs/{db}/files/{file}` with `{"sensitive":true}`, administrators only), not by `wmv catalog`.

Two catalog change operations belong to administrators in admin mode alone and are the same changes that `PATCH` makes:
`{"op":"set_sensitive","file":"ORDERS","sensitive":true}` turns the audit of every read on (or off with `false`), and
`{"op":"encrypt_fields","file":"ORDERS","positions":[2,5]}` encrypts the fields at those positions (at least one; once encrypted a
field stays encrypted). Three more forms need admin mode too, because each seals what is stored as `encrypt_fields` does:
`define_field` and `alter_field` with `"encrypted": true`, and `create_file` with a non-empty `encrypted` list; and `create_file` with
`sensitive` (true or false) on a file that exists with no description yet (an adopted one: it sets the read audit as `set_sensitive`
does) needs it as well. A brand-new file takes `sensitive` as before. Outside admin mode the answer is `403 permission.denied` with
`reason: "admin_mode"`; `"encrypted": false` and a field changed without `encrypted` need nothing more than before. Promoting a deployment applies the
project's file declarations under the promote right (an administrator in admin mode as delivered; a developer when `developers_promote`
is on) AND under this rule: a promoter who is not in admin mode is refused (`403 permission.denied`, `reason: "admin_mode"`, listing each
operation as `op`, `file` and `field`) when the declarations would, by promotion, seal a field, retype one with apply, or turn a read
audit off - anything that needs admin mode on this route - and nothing is applied. A project whose declarations match the catalog is never
refused. Creating a file or
configuring it through the API commits **at once** as its own audited catalog change;
it used to wait for the caller's API transaction, and it no longer takes part in one.

## Fields

**Names hold no dot.** A file, field, ref, reverse or computed field name (and a saved list's name) is letters, digits and `_` (`order_date`, `orders_placed`).
The dot means only "a member of" (a field of a record, `order.customer.name`), so it is never part of a name: a name with a dot is
refused with a message that names the `_` form (`order.price` is refused; write `order_price`). The import of an SD dictionary
(`wmv conv --dict ...`) renames each dotted name the same way (`ORDER.PRICE` becomes `ORDER_PRICE`), lists every rename in its
report, and refuses an item whose new name is already another item's name (it is listed under "not created"). The same holds for
the names a sentence uses ([queries.md](queries.md)); a sentence that still writes `ORDER.PRICE` is told to write `ORDER_PRICE`.

```
wmv catalog field FILE NAME [--type TYPE] [--pos N] [--shape single|multi|multi2] [--group NAME] --db DB
                   [--heading TEXT] [--description TEXT] [--unique] [--required] [--indexed] [--ci] [--natural]
                   [--allowed a,b,c] [--regex PATTERN] [--encrypted] [--no-build]
```

A field is defined **by its name**: it is given the next free position, one the file has never used, and the answer shows it
(`--pos N` names a position when the data already has a layout - an imported file - and is optional otherwise). A position belongs to
**one stored field with one name**: a second field on a position is refused, and a position that was given is never given again, not
even after its field is dropped (the data left there would reappear in the next field). Field ids are never reused either. A second
view of the same data - another name, another heading, another format - is a **computed field** over the stored one, never a second
name for it. Names are unique within a file (and need not be unique across files). The query keywords (`TOTAL`, `BY`, `WHERE`,
`NO`, `LIMIT`, ...) cannot be field names:

```
wmv catalog field CUSTOMERS TOTAL --type text --db main
```

```
wmv catalog: TOTAL is a query keyword and cannot be a name
```

### Types and what is stored

The type decides comparison, sorting, indexing and display, and has one stored form, which is what a program that writes by position
should write:

| Type | Stored form | Example |
|---|---|---|
| `text` | the text | `Smith` |
| `number` | canonical decimal | `1234.5` |
| `number(N)` | a decimal with exactly N decimals (money: `number(2)`) | `12.00` - not `12` |
| `integer` | digits, no point | `-17` |
| `date` | digits `YYYYMMDD` | `20261123` |
| `time` | digits `HHMMSSCC` (CC hundredths of a second) | `07050050` is 07:05:00.50 |
| `datetime` | digits `YYYYMMDDHHMMSSCC`, in UTC | `2026112315050000` |
| `boolean` | `1` or `0` | |
| `binary` | a binary value | |
| `ref` | the id of a record in another file (next section) | `C1001` |

There are no SD day numbers and no scaled integers: `20260401` and `100.00`. (To read old data in those forms, see
[importing-from-sd.md](importing-from-sd.md).) Comparison in queries is by type: `AMOUNT > 80` compares numbers and
`ORDER_DATE > "2026-04-05"` compares dates.

**Dates and times are digits when stored, and ISO 8601 when shown.** The three stored forms are digits only and of fixed width, so
they sort the same as text and as numbers, a datetime's first eight characters are its date, and comparing two dates is plain
comparison. A datetime is always UTC (a database's time zone is for what a person means by "today", not for what is kept); a time
keeps hundredths of a second, so a value with more than two fraction digits is not a valid `time` (WebMV never rounds it). What is
shown to a person is a conversion: the JSON API, the command line and the reports show `2026-11-23`, `07:05:00.5` (the fraction
only when it is not zero) and `2026-11-23T15:05:00Z`, and **accept** the same forms when a value is written, a query is asked or a
job is called, so a client never has to know the digits:

```
curl -H "Authorization: Bearer $TOKEN" .../dbs/shop/files/VISITS/records/V1
```

```
{"id":"V1","etag":"\"...\"","fields":{"VISITED":"2026-11-23","AT":"07:05:00.5","LOGGED":"2026-11-23T15:05:00Z"},"masked":[],"invalid":{}}
```

```
curl -H "Authorization: Bearer $TOKEN" ".../dbs/shop/files/VISITS/records/V1?view=raw"
```

```
{"id":"V1","etag":"\"...\"","fields":[[["20261123"]],[["07050050"]],[["2026112315050000"]]],"masked":[]}
```

`?view=raw` (on a record, a list of records, a query and the pages of a held answer; `--view raw` of `wmv query`) shows the stored
digits, a record in its positional form; `?view=iso` is the default. Writing takes either form of a value: the record above was written as `2026-11-23`, `07:05:00.5` and
`2026-11-23T15:05:00Z`, and `{"fields":{"VISITED":"20261124","AT":"07050025","LOGGED":"2026112415050000"}}` writes the digits as they are.
A value that is not valid is shown as `null` with its text in the record's `invalid` member (in the raw view, as it was stored), and a field that is not `checked` stores it that way (`catalog check` counts
it); a `checked` field refuses it:

```
integrity.violation: VISITS V3: AT holds '07:05:00.123', which is not a valid time
integrity.violation: VISITS V4: VISITED holds '11/12/26', which is not a valid date
```

A literal in a query, an `allowed` list, a form's rule or a job's argument may be written either way; the same sentence gives the
same rows before and after a database was moved to this storage format ([upgrading.md](upgrading.md)):

```
wmv query run 'LIST ORDERS ODATE OTIME OWHEN WHERE ODATE >= "2026-04-09"' --db main
```

```
ID    ODATE       OTIME     OWHEN
----  ----------  --------  --------------------
O2    2026-04-09  07:05:00  2026-04-09T22:30:15Z
O3    2026-05-01  12:00:00  2026-05-01T10:00:00Z
2 record(s) listed
```

```
wmv query run 'LIST ORDERS ODATE OTIME OWHEN WHERE ODATE >= "20260409"' --view raw --db main
```

```
ID    ODATE     OTIME     OWHEN
----  --------  --------  ----------------
O2    20260409  07050000  2026040922301500
O3    20260501  12000000  2026050110000000
2 record(s) listed
```

A program that writes a record by position should write the digits (ISO text is accepted and converted); BASIC reads and writes
the stored digits ([basic.md](basic.md)).

**Fixed-scale numbers.** On a `checked` `number(2)` field, a value written as `"5"` is stored as `5.00` (observed through the API;
`5.005` is refused, because WebMV never rounds money silently). BASIC programs do the same: a number written to a `number(2)` field
is stored with two decimals, and more than two is the run-time error `sys.data.scale`. A field that is not `checked` stores what it
is sent.

### Shape, groups

`--shape single` (default), `multi` (a list of values) or `multi2` (values holding subvalues). Multivalued fields that belong
together - a phone number and its kind - form a **group**, so the values stay parallel:

```
wmv catalog field CUSTOMERS PHONE      --type text --shape multi --group CONTACT --db main
wmv catalog field CUSTOMERS PHONE_KIND --type text --shape multi --group CONTACT --allowed home,work,mobile --db main
```

Groups of unequal length are padded with empty values when read, never refused. In the file's record (below) a group is a named list
of the **field ids** that belong to it.

### Heading, description, flags

`--heading` is the column title in printed reports (the default is the name); JSON and CSV use the name. `--description` is plain
language for people and AI assistants. `--ci` makes comparison and the index case-blind (`WHERE STATE = "ca"` finds `CA`). `--unique`
and `--indexed` give the field an index; `--required`, `--allowed` and `--regex` are rules that apply when the field is `checked`.

`--natural` (text fields only) makes **every order** on the field natural: the runs of digits in its text compare by value, so `file2`
comes before `file10` in `BY`, in the `<` `>` `<=` `>=` `BETWEEN` tests of `WHERE`, and in its index (`=` is unchanged). It is never
the default. A field that is not text is refused (`catalog.natural_not_text`, exit 1, naming the field and its type): a number field
already sorts by value. Change an existing field with

```
wmv catalog natural FILE FIELD on|off --db DB
```

which rebuilds the field's index at once and says so in one line (`wmv: rooms.NAME now compares in natural order; its index was
rebuilt in that order`), says `already` when nothing changes, and exits 2 for a usage mistake. In the API it is the catalog change
`{"op":"set_natural","file":F,"field":N,"natural":true}` (or `natural` in `define_field` / `alter_field`), and `catalog show` and the
catalog's JSON carry `"natural"` on each field. [queries.md](queries.md#how-text-is-ordered-and-compared) says what natural order
is; `wmv catalog verify-indexes` passes after each switch.

### Money: a field's currency

A `number` or `number(N)` field can say it holds money, so that every place a PERSON reads it - the studio's tables and forms, apps,
reports, BASIC's `format(rec.PRICE)` with no format named - writes it as money in the person's locale, while the stored value, the
JSON of the API and MCP, exports and CSV stay canonical (`1234.50`). Two ways, one at a time (setting one clears the other):

```
wmv catalog currency ORDERS PRICE USD --db DB          a fixed ISO 4217 code (any case; CLDR's list, current and historic)
wmv catalog currency ORDERS PRICE --field CUR --db DB  the code each record holds in its text field CUR
wmv catalog currency ORDERS PRICE --none --db DB       clears both
```

In the API it is the catalog change `{"op":"set_currency","file":"ORDERS","field":"PRICE","currency":"USD"}` or
`{"op":"set_currency","file":"ORDERS","field":"PRICE","currency_field":"CUR"}` (`null` clears what it names; both null clears both). It
goes through the same route, the same developer's right and the same live-deployment guard as the other changes, is audited, and is
never `catalog.breaks_live` - it changes how a value is shown, not what is stored. An unknown member of the change is refused naming
it. `GET /dbs/{db}/catalog` and `wmv catalog show` carry `currency` / `currency_field` on the field's own object.

The currency field is a single-valued text field of the same record - or, for a column of a group, a field of the same group row or a
single-valued field of the record (an order's currency for its lines). `422 catalog.currency_field` names the reason when it is a field
that does not exist, is not text, is a ref, a computed field, a same-key member's field, the field itself, a field of another group, or
a multivalued field outside the group. Renaming the currency field is followed; dropping it, or changing its type, is refused while a
field uses it; changing the money field to a type that is not a number clears its currency.

What shows: places are the larger of the field's and the currency's (`number(0)` in USD is `$1,235.00`; `number(4)` is `$123.4567`). A
currency field that is empty gives the plain number in the locale's form (`1,234.50`); one that is not a code gives the number, a space
and the text (`1,234.50 XYZ`), and `wmv catalog check FILE` counts those (`currency_not_code`), never inside an encrypted currency field.
`format(rec.PRICE, 'money')` takes the field's currency rather than the locale's own.

**Who sees the currency.** A person who may not read the currency field - the field right, an app that leaves it out, an encrypted field
they may not decrypt - sees the amount as a plain number: no symbol, no code, no text, and the field's own places (never the
currency's: a currency with no places, or three, would tell what it is). That holds in the studio, forms, apps, reports, and a mixed
total, which is then ONE plain total. Charts and dashboard tiles show plain numbers for such a field to everyone.

### No aliases

A field has **one name**. A database made by an earlier build could give one position several names (`wmv catalog alias`); that is
gone, and so are the `alias` and `drop_alias` changes of the API:

`wmv catalog alias CUSTOMERS NAME COMPANY --db main` prints the usage of `wmv catalog` (which no longer lists `alias`) and exits 2; the
API answers `422`: `aliases were removed in storage format 2: a field has one name (a heading belongs to a report or a form; a second
view of the same data is a computed field)`.

A heading belongs to the field (`--heading`) and to a report or a form that relabels a column. Another view of the same data - a
total, a formatted value - is a **computed field** over the stored one. When a database from an earlier build is moved to the
current storage format, each alias it holds is dropped **and listed**, with every place that names it (a computed field, a column
list, a deployed program or query, a job, a saved view), and kept whole in the move's `QUARANTINE` keyspace: see
[upgrading.md](upgrading.md).

## One record per file

A file is described by **one record**, a `file/1`, in the `FILES` keyspace (the key is the file's name). `wmv dump --catalog DB`
prints it:

```
wmv dump --catalog --key-file master.hex /srv/wmv/main
```

```
{"id":"CUSTOMERS","fields":[[["{\"wmv\":\"file/1\",\"name\":\"CUSTOMERS\",\"id\":\"3f9c1d0a5b7e4c28a6d1e09b7f42c5d3\",\"keyspace\":32,\"defined\":true,\"sensitive\":false,\"description\":\"People and companies we sell to\",\"id_type\":\"text\",\"next_field_id\":6,\"next_pos\":6,\"fields\":[{\"fid\":1,\"name\":\"NAME\",\"pos\":1,\"type\":\"text\",\"shape\":\"single\"},{\"fid\":2,\"name\":\"STATE\",\"pos\":2,\"type\":\"text\",\"shape\":\"single\",\"indexed\":true,\"index\":\"ready\"},{\"fid\":3,\"name\":\"PHONE\",\"pos\":3,\"type\":\"text\",\"shape\":\"multi\"},{\"fid\":4,\"name\":\"PHONE_KIND\",\"pos\":4,\"type\":\"text\",\"shape\":\"multi\"},{\"fid\":5,\"name\":\"EXTRA\",\"pos\":5,\"type\":\"text\",\"shape\":\"single\"}],\"computed\":[],\"groups\":[{\"name\":\"CONTACT\",\"fields\":[3,4]}]}"]]]}
```

(The same file, after five `wmv catalog field` commands - `NAME` to `EXTRA`, each given the next position with no `--pos`; the
`dump` shows the record as one text value of the generic dump line.) `keyspace` is where the file's records and indexes live (files start at keyspace 40; the keyspaces below it are the fixed ones,
[upgrading.md](upgrading.md)) and `id` is the file's own identity: 128 random bits (32 hex digits), made when the file is, never
reused, and kept by a rename. The keys of the file's encrypted fields are derived from it (and from the database's id and the field's
`fid`), and every sealed value is bound to it, so no key depends on a name, a keyspace number or a position that could change or be
given again ([security.md](security.md)). An encrypted field's record has `"key_fid"` when the position was encrypted before the field was
defined there (the key stays with the position).

| In the record | Holds |
|---|---|
| `name`, `id`, `keyspace`, `defined`, `sensitive`, `description`, `id_name`, `id_type` | the file itself; `defined` is false for a file that has data and no description of its fields |
| `next_field_id`, `next_pos` | high-water marks: a field id and a position are never given twice |
| `fields` | the stored fields: `fid` (the stable id), `name`, `pos`, `type`, `shape`, and the rules and flags (`required`, `unique`, `indexed`, `ci`, `checked`, `sensitive`, `encrypted`, `allowed`, `regex`, `heading`, `description`, `index` state) |
| `computed` | the computed fields, any number over the same data |
| `groups` | `{"name", "fields": [fids]}`: a sub-table of list fields kept parallel |
| `column_lists` | named lists of columns |

A record that is not a `file/1` is refused where it is written: each fixed keyspace holds one kind of record.

## Relationships

A **relationship** is a field of type `ref`: its values are the ids of records in another file. Declare it once:

```
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS_PLACED --pos 1 --db main
```

```
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1}
```

Every relationship has **two names, both mandatory**: the forward name (the field, `CUSTOMER`, seen from `ORDERS`) and the reverse
name (`ORDERS_PLACED`, seen from `CUSTOMERS`). A reverse name already in use is refused: `ORDERS_PLACED is already a reverse name in
CUSTOMERS`. Two references to one file (billing and shipping) simply have different names. A multivalued ref (`--shape multi`) is
one-to-many with no extra table. Queries use the dot: `CUSTOMER.NAME`, `ORDERS_PLACED.AMOUNT` ([queries.md](queries.md)).

`wmv catalog show CUSTOMERS --db main` lists the relationships that point at the file:

```
"reverse_relationships": [{"name":"ORDERS_PLACED","from":"ORDERS","field":"CUSTOMER","cardinality":"one-to-many"}, ...]
```

A ref may match another file's unique field instead of its id (`--key FIELD[,FIELD]`, `--via FIELD`); those options are in the usage
text and were not exercised in these runs.

`wmv catalog suggest [FILE] [--format json] --db DB` proposes refs by looking at the data and changes nothing. A field is suggested when it holds
text or integers with **at least 3 distinct values**, **90% or more** of which are the ids (or the values of a unique field) of another
file; each suggestion shows its match rate, samples of what matches and does not, and the `wmv catalog ref` command that would accept
it (its reverse name is in the `_` form: `ORDERS_CUSTOMER`, never a dotted name). A field with fewer than 3 distinct values is not
suggested, because two customers in a dozen orders would match any list of two ids; when such a field does match, a `note:` line says so
and names the field, the file it matches and the `catalog ref` that makes it a ref if it is one. A field that is already a ref, a
computed field, an encrypted field, and a field of another type (date, number ...) is not looked at.

## Files that share a key: same-key sets

Some files hold **one record for one record** of another: a customer, its credit terms and its preferences, each in a file of its own
(different people maintain them, different people may read them) and each record found by the same key. That is not a ref (a ref is
many records pointing at one); it is a **same-key set**, and the catalog says so once:

```
wmv catalog same-key CUST CUSTOMERS CUSTOMER_CREDIT --as CREDIT CUSTOMER_PREFS.CUST --as PREFS --db main
```

```
same-key set CUST: CUSTOMERS (by id), CUSTOMER_CREDIT as CREDIT (by id), CUSTOMER_PREFS as PREFS (by CUST)
```

- **A set joins two or more files** (at most `same_key_members` of them, a system setting, delivered 16: [limits.md](limits.md)). It is
  not limited to two, and any member may be one of several sets.
- **Each member joins by its id, or by a field of its own**: `FILE.FIELD` is a `unique` field (indexed, enforced on every write) that
  holds the key the other members' records have - foreign to primary. A field that is not unique is refused,
  `422 catalog.same_key_not_unique` (the command exits 1): one record of the other file could match many of this one, which is a
  one-to-many, an ordinary ref (`wmv catalog ref`); declare the field `unique` first if each value really is used once. Renaming a
  joining field changes nothing (the set follows the field's stable id); dropping it, or turning its `unique` off, is refused while the
  set uses it.
- **Names.** From any member every other member is reached by its **name** with the dot: `CREDIT.CEILING` from `CUSTOMERS`,
  `CUSTOMERS.NAME` from `CUSTOMER_CREDIT`. The name is the file's own, or what `--as NAME` gives it (`--as` follows the member it names).
  A name that is already a field, a group, the id's name, a relationship (reverse name) or another member's name in one of the files is
  refused, `422 catalog.name_clash`, and so is a field or relationship defined later that would hide a member. A name is also not a word
  of the query language (`LIMIT`, `BY` ...).
- **No partner is not an error.** A record with no partner in a member reads that member's fields as empty; `CREDIT IS EMPTY` /
  `CREDIT IS NOT EMPTY` in a query tells whether a partner exists ([queries.md](queries.md)).
- **`wmv catalog show`** and `GET /api/v1/dbs/DB/catalog` list the sets, `same_key_sets: [{"name", "members": [{"file", "as", "by"}]}]`,
  `by` being `"id"` or the joining field's name; `wmv catalog show FILE` names the sets that file belongs to (all their members) and prints a
  line for each in words; a person who may not read every member is told of no set. The command line refuses a drop that would break
  the live deployment as the API does. The catalog designer draws a
  set as cards joined at the key.
- **Changing and dropping.** `wmv catalog same-key SET --drop` drops the set, `--drop MEMBER` one member (a set keeps two at least). Either
  is refused while a formula follows the member, and, in a database with a live deployment, while one of its saved queries still uses
  the set: `409 catalog.breaks_live` lists what would break and nothing is changed (a form control bound to a set is checked when forms
  learn to bind it, round W2d). The API's catalog changes are `{"op": "define_same_key", "set": "CUST",
  "members": [{"file": "CUSTOMERS"}, {"file": "CUSTOMER_CREDIT", "as": "CREDIT"}, {"file": "CUSTOMER_PREFS", "field": "CUST", "as": "PREFS"}]}`,
  `{"op": "drop_same_key", "set"}` and `{"op": "drop_same_key_member", "set", "member"}` (a developer's, as other catalog changes; each
  member's file needs the update right).
- **Suggestions.** `wmv catalog suggest` also proposes a set when **90% or more** of two files' ids (or a unique field's values) are
  in the other's - both ways - and there are at least 3 distinct values: `{"kind": "same_key", "files": [A, B], "by": ["id",
  "CUST"], "match_rate", "samples", "command"}`, with the `wmv catalog same-key` command that would accept it. Nothing is applied.
- **Writing a set.** A record and its partners are changed together in one transaction: [api.md](api.md) (`PATCH ... same_key`).
- **In formulas and BASIC.** `credit.ceiling * 2` in a formula follows the member as it would a ref (it counts as one of the
  `formula_ref_hops`), and `partner(order, 'CREDIT')` in a program gives the partner record ([basic.md](basic.md)).

The sets are kept in the database (one record each, in the catalog's own keyspace), so they travel with a backup and a restore.

## Indexes

A ref field and a `unique` field are indexed automatically (`"index":"ready"` in the catalog). Any other field is indexed with one
command, and the index is kept in step in the same commit as the data:

```
wmv catalog index ORDERS STATUS --db main
```

```
{"file":"ORDERS","field":"STATUS","index":"ready"}
```

`--off` removes it (administrator). An index never changes an answer, only how it is found: `wmv query ... --explain` shows whether one
was used.

```
wmv query run 'LIST ORDERS STATUS WHERE STATUS = "OPEN"' --explain --db main
```

```
{"file":"ORDERS","strategy":"index","candidates":[{"kind":"equality","field":"STATUS","probe":2,"probe_capped":false,"chosen":true,"note":""}],"base_file_probe":5,"base_file_probe_capped":false,"every_candidate_rechecked":true,"materialised_sort":false,"notes":["equality on STATUS gave 2 candidate(s)"]}
```

(Output from a run with five records, two of them with STATUS OPEN; the sample of [queries.md](queries.md) gives the same shape.)
There are no sizes, caches or loads to choose: files size themselves.

**Every process keeps the indexes.** Whichever program writes - the server, a BASIC program run with `wmv basic run --db`, an
import - the catalog's indexes are updated in the same commit, so an index never lags the data. To prove it, compare every index with a
full scan (it changes nothing):

```
wmv catalog verify-indexes --db main
```

```
CUSTOMERS: every index equals what a scan gives
ORDERS: every index equals what a scan gives
```

`wmv catalog verify-indexes [FILE] --db DB` exits 1 on any difference. It is a command-line check (server stopped); there is no API
route for it.

## Invalid values and `catalog check`

A value that does not fit its field's type is **invalid**, a third state beside "a value" and "empty". It is stored anyway
(nothing is rejected unless the field is `checked`), and queries can find it: `WHERE ORDER_DATE IS INVALID`. `wmv catalog check`
counts them. This sample file holds one bad record and one record pointing at a customer that does not exist:

```
wmv catalog check ORDERS --db main
```

```
catalog check ORDERS: 5 record(s), 4 violation(s)
  AMOUNT: 1 invalid
  CUSTOMER: 1 missing_ref
  ORDER_DATE: 1 invalid
  STATUS: 1 allowed
  e.g. ORDERS O5: ORDER_DATE holds '11/12/26', which is not a valid date
  e.g. ORDERS O5: AMOUNT holds 'twelve', which is not a valid number(2)
  e.g. ORDERS O5: STATUS holds 'MAYBE', which is not one of OPEN, PAID, VOID
  e.g. ORDERS O6: CUSTOMER refers to 'C9999', which is not in CUSTOMERS
```

The exit status is 1 when anything is wrong, so a script can test it. The checks are: type (`invalid`), `required`, `unique`,
`allowed` or pattern, and `missing_ref`.

## The data health: `catalog check --health`

`wmv catalog check --health [FILE] --db DB [--format json|text]` (and `GET /api/v1/dbs/DB/catalog/health`, and the MCP tool
`get_catalog_health`) says how the data sits inside its files, in counts and never in values. For each group (a table inside a
record) it gives the rows a record holds (`median`, `p95`, `max` and the id of the record that has the most; the id is left out for a
file marked sensitive), the bytes of the group's values, the growth in the audit journal's window (`rows_added`, `rows_removed`,
`always_growing`, and `judged`: growth is judged only on records written at least twice in the window, and it needs at least 10 of
them and more than 90 percent of them to have only gained rows on every later write; a record created counts as adding its rows
to `rows_added` but says nothing about growth), `stale_writes` (writes refused with 412 on that file in the window) and a `level` with its plain `reason` and the `fix`
(`move_group_to_file`). For each field it gives `invalid`, the values that do not fit, as `catalog check` counts them. A file with
more records than `health_sample` is read by an even sample, and the answer says `sampled` and `of`.

The levels: **notice** above `group_notice_rows` (500) rows or `group_notice_bytes` (256 KiB) in one record; **warning** above
`group_warning_rows` (5,000) or `group_warning_bytes` (1 MiB), or a group that only ever grows; **serious** above
`group_serious_share` (25) percent of the record size limit. Each is a system setting ([limits.md](limits.md)); `health_window_days`
(30) is the window. The route needs the developer role, shows only the files the caller may read, and a read-only token may read it.

## `checked`: turn enforcement on

```
wmv catalog checked ORDERS AMOUNT on|off --db main
```

A field can be `checked` only when it reports **zero** violations:

```
wmv catalog: ORDERS AMOUNT cannot be checked yet: 1 violation(s), e.g. ORDERS O5: AMOUNT holds 'twelve', which is not a valid number(2)
```

Once fixed, `checked` makes the commit refuse a bad write (HTTP 409, `integrity.violation`), saying which record and field. Seen
through the API on the clean sample with the four fields checked:

```
integrity.violation: ORDERS O9: STATUS holds 'MAYBE', which is not one of OPEN, PAID, VOID
integrity.violation: ORDERS O11: AMOUNT holds '5.005', which is not a valid number(2)
integrity.violation: ORDERS O12: ORDER_DATE holds '06/01/26', which is not a valid date
integrity.violation: ORDERS O10: CUSTOMER refers to 'C9999', which is not in CUSTOMERS
```

A checked ref also protects the other end. There is **no cascade**: a referred-to record cannot be deleted, and the refusal lists the
referrers:

```
integrity.violation: cannot delete CUSTOMERS C1001: referred to by ORDERS O1 (field CUSTOMER), ORDERS O2 (field CUSTOMER)
```

**A refusal names only what you may read.** The list above names the referring files you may read, with up to five ids; a referrer in a
file you may not read is never named - the refusal only says that one exists, with no file, id, field or number:

```
integrity.violation: cannot delete CUSTOMERS C1001: referred to by ORDERS O1 (field CUSTOMER) and records in files you may not read
integrity.violation: cannot delete CUSTOMERS C1001: referred to by records in files you may not read
integrity.violation: cannot delete CUSTOMERS C1001: referred to by ORDERS O1 (field CUSTOMER), ... and more, some in files you may not read
```

(More than five readable referrers end `and more`; the five are named, never a sixth.) The restrict holds whoever asks - the record is
not deleted. The unique rule says `'Ann' is already held by another record` (no id) when you may not read the file you write; a stored
computed field that cannot be computed says `ORDERS O1: TOTAL could not be computed - wmv catalog check shows why` (the reason is
in the server's log, for the operator, not in the answer).

**A checked ref to a file you may not read is refused when you add or change it.** Writing a value into a checked ref whose target file
you may not read is `403 permission.denied`, reason `ref` (`params.file` the target, `params.field` the field), whether or not that
record exists - so the answer tells you nothing about the target. A ref already stored is never held against you (changing the amount
of an order whose customer was set by someone else is fine), and clearing a ref is never refused. A program that runs with a definer's
rights is judged by the definer's access at the write; its refusal is `sys.permission.denied`.

## Changing a definition

**The command line is guarded as the API is.** With the server stopped, `wmv catalog drop`, `retype --apply`, `computed` (redefining a
formula), `natural` and the rest change the catalog through the same guard as `POST /dbs/{db}/catalog/changes`: a change the **live
deployment** uses (a form, a saved query, a report, a dashboard that names the field) is refused, `catalog.breaks_live`, naming every
use, and nothing is changed. A drop that would also leave a formula unable to compile names that formula in the same refusal, with the
live uses - you learn everything at once, not one thing at a time. Redefining a computed field may change its type too
(`wmv catalog computed FILE NAME --formula ... --type T`, or `type` on the API's change): a new type in the same family (one number
type for another) goes through, and a type out of its family is refused with `catalog.breaks_live` when anything live uses the field.

- `wmv catalog retype FILE FIELD TYPE --db DB` **reports first** and changes nothing until you add `--apply`:

  ```
  wmv catalog retype CUSTOMERS STATE integer --db main
  ```

  ```
  {"file":"CUSTOMERS","field":"STATE","from":"text","to":"integer","values":3,"would_be_invalid":3,"examples":["C1001: 'CA'","C1002: 'NY'","C1003: 'CA'"],"applied":false}
  ```

- `wmv catalog rename-id FILE OLD NEW --db DB` renames a record's id and updates every checked ref to it in one transaction
  (`{"file":"CUSTOMERS","old":"C1002","new":"C2000","refs_updated":1}`).
- `wmv catalog timezone ZONE --db DB` sets the database time zone, used for `TODAY` and `NOW` in queries and BASIC. `ZONE` is `UTC`, an
  offset such as `+02:00`, or a **named zone** from the system's zone database, which follows summer time:

  ```
  wmv catalog timezone Europe/Paris --db main
  ```

  ```
  {"time_zone":"Europe/Paris"}
  ```

  An unknown name is refused: `Mars/Base is not a time zone: use UTC, an offset such as +02:00 or -05:30, or a name from the system's
  zone database such as Europe/Paris`. Datetimes are stored in UTC. Administrators only; the API change is
  `{"op":"timezone","value":"Europe/Paris"}`.
- `wmv catalog index FILE FIELD [--off] --db DB` and `build-index` as above; `--no-build` on a command defers building a new index, and
  queries scan until it is `ready`, so answers never depend on build state.
- A field name, once defined, has a stable internal id (the `id` in the answers), so renaming one breaks no saved query.
  (`alter_field` with `rename` is available through the API; there is no `wmv catalog` subcommand for it.)
- `wmv catalog drop FILE FIELD --db DB` drops a field from the description (local administration, as root or the `wmv` user; an audited
  catalog change like the others, and the API's `{"op":"drop_field"}` is the same change). The values stay in the records where they
  were; **the field's position is never given again**, so a field defined later does not pick the old values up. A field that a
  computed field, a column list or another file's ref key reads cannot be dropped until those are changed; the answer names them.
  A computed field that already failed to compile before the change does not stop it (so it can itself be dropped).
- **A name is not a word of the query language.** Besides the keywords (`WHEN`, `TOTAL`, `BY` ...), a field, ref, reverse, group, column-list
  or new file name is refused when it is a word the query parser refuses wherever it meets it (the words SD's query language had and WebMV
  removed: `STYLE`, `MODE`, `RANGE`, `FROM`, `SHOW`, `CSV`, `JSON` and the like). A field of that name could never be queried; the
  refusal says so and asks for another name. A file that already holds data keeps the name it has.
- **One id rule on every path** (length 1 to 4096 bytes, no control character, invisible mark or direction control, no leading or trailing
  space): a BASIC `WRITE`, the API's `PUT` and batch writes, `catalog rename-id` and the import of an SD file all check it the same way
  (an imported record whose id breaks it is skipped and named, like any record that cannot be taken), and `wmv db check-ids` reports
  every stored id that breaks it, whichever the breach. Reading, locking and deleting by id stay lenient so that an old id can still be
  reached and renamed.

### What a catalog change does to the deployed programs

A catalog change never takes a program out of the deployment. Dropping or renaming a field, removing a file or retyping a field can
make a deployed program that names it wrong; **adding** a field or a file never does (`o..len` stays the member `len` when a field
`len` is added, and a bare name in a `where` is always the program's - adding a field never produces a new finding).

When a change does break a program, the program **stays in the deployment** and what happens to it is the database's setting
`programs.on_catalog_break`:

- `hold` (**as delivered, in every profile**): the program is *held*. It is listed in the deployment's status (`catalog_problems`
  on `GET /dbs/{db}/deployments/{version}`, and on a rollback's answer) and in `GET /dbs/{db}/programs` with `held: true` and its code,
  but it is not callable: a call of it - by the API, by a job, or from another program - stops with `sys.program.broken` (HTTP 409)
  before anything runs, so no write that would come before the failing line ever happens. A bare `catch` does not take it (it is a
  `sys.*` code); it is out of the OpenAPI document, and an agent's `call_subroutine` does not find it.
- `run`: the program runs until the line that uses what is gone and stops there with `field.unknown` (or `file.unknown`). **Programs that
  name a dropped or renamed field will run until the line that uses it, and may leave a partial update.** An administrator changes the
  setting in admin mode; it is audited, and the next load of the deployment picks it up.

A held program is **released with no deploy step** when the cause goes: define the field again (or deploy the program with the name
corrected) and the next load finds it clean. A file made with the name of a variable the program uses (code `B0228`) is only a
warning - the variable is still the variable - and never holds a program in either setting.

Every catalog change answers `affected_programs` (a list, `[]` when none): the programs of the **live** deployment the change newly
warned or held, each `{name, code, line, held}`; the message (which quotes source text and names fields) is added only for a person
who may read the file - everyone else sees the code and the line. The answer also says `catalog_version`, the number of catalog changes
made, which is the same number `GET /dbs/{db}/catalog` reports and the audit entry of each affected program carries (one entry for each, in the
database's audit, written by the change itself - a rebuild that another process makes later only logs, and a crash between the catalog
commit and the entry loses that entry; the program is still held and still listed). A *deploy* is
still strict: `wmv project deploy` and the deploy route refuse a program that does not fit the catalog as it stands (a typo is caught
while you write), and so does promoting a version that was never live; promoting a version that **was** live (a rollback) is never
refused for what the catalog says now - its held programs are listed in the answer.

## Formulas: computed fields in the BASIC formula language

A **computed field** is a **formula**: BASIC with the fields of the record written bare. One expression is a formula
(`amount * 2`); a body that ends in `return` is one (names of its own, `if`, `begin case`, `for each`, `return`):

```
wmv catalog computed orders amount_x2 --db shop --formula "amount * 2" --type "number(2)"
wmv catalog computed orders order_total --db shop --type "number(2)" --formula "subtotal = sum(lines.cost)
tax = round(subtotal * customer.vat_rate, 2)
return subtotal + tax"
wmv catalog computed orders cost --db shop --type "number(2)" --group lines --formula "qty * price"
```

- **In a formula** a field is its name (`amount`, `id`); a ref followed is `customer.vat_rate` (at most `formula_ref_hops` refs,
  see [limits.md](limits.md)); a group's column is `lines.cost`; `lines..count`, `first(lines).product`, `max(lines.price)`,
  `join(tags, ', ')`, `any(line.product = 'pen' for line in lines)`, `count(line in lines where line.qty > 3)`, `odate..add_days(30)`
  and `today()` work as they do in a program. A name of its own may not repeat a field's.
- **A row formula** (`--group lines`, or `formula lines.cost as number(2)` in a block) is worked out for each row of the group and
  reads the row's members bare; it is read as a list (a query shows `7.00;12.00` in a cell).
- **A formula is safe.** It reads the record, the rows of its groups and the records its refs lead to, and nothing else: it may not
  assign to a field, `read`, `write`, `delete`, open a `transaction`, `call`, `execute`, `print`, ask a question, `stop`, call `rnd` or
  `env`, run an open-ended `loop`, or reach a computed name (`catalog{...}`). Each is refused where it is written, naming why. The
  one function of yours it may call is a `safe function` of a module the formulas file `use`s (`safe function fee_for(n) as number`
  in `programs/formulas.bas`); a `safe` function that does more than its allow list gives it (reads a file or a ref, calls a function
  of yours that is not `safe`, writes or prints) is itself an error (B0274; a deployment older than DF-50 that holds one keeps it
  as the warning B0282, and a field over it keeps its answer).
- **Typed.** The answer must fit the declared type (a number plus a date is not a number; a text is not an integer); an unknown field
  is refused with the nearest one; a group's values where one is needed (`lines.qty * lines.price`) are refused, naming `sum`, `first`
  and a row formula; a bare comparison of a list (`tags = 'red'`) names `any`, `every` and `no`.
- **Invalid.** Arithmetic over an Invalid value is Invalid (`WHERE amount_x2 IS INVALID` finds it; the API shows `null` and says why
  in `invalid`); a `begin case` over an Invalid goes to `case else`.
- **Stored or virtual.** A virtual formula (the default) is worked out when it is read. `--stored` keeps the answer in the record,
  recomputed in the commit of every write, and lets `catalog index` index it; it is refused for a formula that reads the clock
  (`today()`: `volatile`), follows a ref, calls a function of yours or reads another computed field. `catalog show` says for each
  computed field `stored`, `volatile`, `heavy` and `heavy_suggested` (all booleans). `--heavy` is the mark a person gives a formula that
  needs more than the light memory limit (32 MiB of values, `run.light_memory`): a field marked heavy takes one heavy slot while it is
  worked out and has the full memory of a run; one that is not marked has the light limit, and a formula that passes it refuses the read
  or the write, naming `sys.limit.memory` and the word `heavy` - the answer is never shortened to nothing. `heavy` is only what a person
  declared; `heavy_suggested` is what the formula's text suggests (it follows a ref or walks a group), shown and never acted on.
- **Limits.** One run of a formula takes at most `formula_steps` steps and a path follows at most `formula_ref_hops` refs
  (`wmv limits`).
- **Dropping.** A field a formula reads, in its own file or through a ref, cannot be dropped: the answer names the formula. A stored
  formula with an index is not dropped before its index is turned off.
- **In a project.** `files/NAME.file.json` may hold `"computed": [{"name","type","stored","group","heavy","formula"}]`; the formulas
  are blocks `formula NAME as TYPE` ... `end formula` in `formulas/NAME.bas` (a row formula is `formula GROUP.NAME as TYPE`), with
  `use MODULE` lines for the safe functions. `wmv basic check formulas/NAME.bas --project DIR --catalog FILE` reads them,
  `wmv project check` and `project deploy` check them against the declared files, and promoting the version applies them.
- **Read from BASIC** a computed member is read-only: `order.order_total`, `order.lines[2].cost`; assigning one is a compile error
  naming `computed`. In a query, `EVAL "formula"` after the file name is an ad-hoc column in the same language (`LIST orders status
  EVAL "amount * 2"`); its column is called `eval`.
- **An answer's code.** A write of a computed field through the API is `422 field.computed`.

A formula read from another system (an import, `needs review`) keeps the reading it had.

## Not yet built

Not built: the console pages for the catalog; a computed field that reads another file's list or group (a path ends at one value); a
formula that calls a `safe` function from the command line when the database has no deployment loaded in that process (the server
holds the live deployment; the command line sees the functions only through a deployed project).
