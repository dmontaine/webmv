Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# The query language

A query is an English-like sentence. It is the same sentence from the command line, from the API and (later) from the console. Every
sentence is turned into one JSON **query tree**, which programs and AI assistants may send directly instead
(`POST /dbs/{db}/query` with `"tree"`; the tree is described in [query-tree.md](query-tree.md), and every API answer to a sentence
carries the tree the program built from it).

**One owner.** `wmv query` opens the database, so it is refused while `wmv serve` has that database
(`main is in use by another wmv process (pid N, wmv serve): use the API, or stop that process`). With the server running, send the
same sentence to `POST /dbs/{db}/query`; with the server stopped, use the command line. The examples below show the command-line form with the
server stopped; the API gives the same rows.

Names in a sentence are letters, digits and `_`: the dot means only "a member of" and is no part of a file or field name, so a
sentence that writes `ORDER.DATE` is told to write `ORDER_DATE`. (The sentence's own words such as `BY ... DESC` are not names and keep
their spelling.)

All examples use this small sample, described in [catalog.md](catalog.md): `CUSTOMERS` (NAME, STATE, SINCE) and `ORDERS`
(CUSTOMER, ORDER_DATE, AMOUNT with two decimals, STATUS). `ORDERS_CUSTOMER` holds a `CUSTOMERS` id; the catalog gave the reverse
direction the name `ORDERS_PLACED`.

```
ID     NAME          STATE  SINCE            ID  CUSTOMER  ORDER_DATE  AMOUNT  STATUS
C1001  Zürich Bikes  CA     2026-01-15       O1  C1001     2026-04-01  100.00  OPEN
C1002  Acme Tools    NY     2026-02-20       O2  C1001     2026-04-09  250.50  PAID
C1003  Blue Fox      CA     2026-03-02       O3  C1003     2026-04-10   75.25  OPEN
```

Run a query:

```
wmv query run "sentence" [--format text|json|csv] [--width N] [--param NAME=TEXT]... [--param-json NAME=JSON]... --db DB
                         [--tree FILE] [--explain] [--no-index] [--data-dir DIR] [--key-file FILE]
wmv query convert "sentence"          (rewrites an old sentence; opens no database - see below)
```

`DB` is a database name in the data folder, or the path of a `.wmv` file. Over HTTP: `POST /dbs/{db}/query` with
`{"sentence": "...", "params": {...}, "format": "json|csv|text", "page_size": N}` ([api.md](api.md)). Exit status 0 for success,
1 for a query error.

## The shape of a sentence

```
VERB file [columns] [WHERE conditions] [BY keys] [PER groups] [modifiers]
```

Words, file names and field names are not case-sensitive: `list orders amount`, `LIST ORDERS AMOUNT` and `List Orders Amount` are one
sentence (the samples write them in upper case only to stand out).  What is inside a string is exact - a record id, or a value (unless the field is case-blind, `--ci`). Strings use
`"` or `'`; a quote inside is doubled (`"O""Brien"`). A record id is quoted, or follows `ID`.

### Verbs

| Verb | Gives |
|---|---|
| `LIST file columns` | rows, one per record |
| `LIST file columns` | like LIST, in id order (`LIST ORDERS AMOUNT` lists O1, O2, O3 - ids sort as text) |
| `COUNT file` | the number of records |
| `COUNT DISTINCT file column` | the number of different values |
| `SUM`, `AVERAGE`, `MIN`, `MAX file column` | one number (or one per group with `PER`) |
| `SELECT file WHERE ... TO name` | makes a named list of ids (below) |

```
wmv query run 'LIST CUSTOMERS NAME STATE' --db main
```

```
ID     Name          STATE
-----  ------------  -----
C1001  Zürich Bikes  CA
C1002  Acme Tools    NY
C1003  Blue Fox      CA
3 record(s) listed
```

With no columns, `LIST` shows the id and every defined field in position order. The printed heading is the field's heading
(`Name`); JSON and CSV use the field name (`NAME`).

Names resolve in the **base file only** (the file named after the verb), as a field name, a relationship, `ID`, or a position (`F3`, `F3.2` for the second value). A name that does not exist is an error that names
the nearest ones (below).

```
wmv query run 'LIST CUSTOMERS COMPANY WHERE STATE = "ca"' --db main
```

```
ID     Company
-----  ------------
C1001  Zürich Bikes
C1003  Blue Fox
2 record(s) listed
```

(`STATE` was defined case-insensitive, so `"ca"` finds `CA`.)

## Following relationships: the dot

A relationship is declared once in the catalog. A query walks it with the dot (`customer.name`), in either direction, with no join:

```
wmv query run 'LIST ORDERS CUSTOMER.NAME AMOUNT WHERE AMOUNT > 80 BY AMOUNT DESC' --db main
```

```
ID    Name          AMOUNT
----  ------------  ------
O2    Zürich Bikes  250.50
O1    Zürich Bikes  100.00
2 record(s) listed
```

`CUSTOMER` is the forward name (the field in `ORDERS`); `ORDERS_PLACED` is the reverse name, used from `CUSTOMERS`. Paths chain
(`LINES.PRODUCT.SUPPLIER.COUNTRY`) and may be used in conditions, sorting and grouping:

```
wmv query run 'LIST ORDERS CUSTOMER.NAME WHERE CUSTOMER.STATE = "CA" AND AMOUNT > 80' --db main
```

```
ID    Name
----  ------------
O1    Zürich Bikes
O2    Zürich Bikes
2 record(s) listed
```

### A path with several values: one row, a list in the cell

A row is always **one record of the base file**. A path that can give several values (a customer has several orders) gives a list in
the cell, never extra rows:

```
wmv query run 'LIST CUSTOMERS NAME ORDERS_PLACED.AMOUNT' --db main
```

```
ID     Name                  AMOUNT
-----  ------------  --------------
C1001  Zürich Bikes  100.00, 250.50
C1002  Acme Tools
C1003  Blue Fox               75.25
3 record(s) listed
```

An aggregate over such a path is computed **per record**:

```
wmv query run 'LIST CUSTOMERS NAME SUM(ORDERS_PLACED.AMOUNT) WHERE SUM(ORDERS_PLACED.AMOUNT) > 100' --db main
```

```
ID     Name          SUM(ORDERS_PLACED.AMOUNT)
-----  ------------  --------------------------
C1001  Zürich Bikes                      350.50
1 record(s) listed
```

Aggregates: `COUNT`, `SUM`, `AVERAGE`, `MIN`, `MAX`.

**The fan-out rule.** Grouping orders by a to-many path would count each order once per related value and give wrong totals, so
it is an error that shows the two correct forms:

```
wmv query run 'SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT' --db main
```

```
query.fan_out: CUSTOMER.ORDERS_PLACED.AMOUNT is one-to-many: grouping ORDERS records by it would count each record once for every related value, so totals would be wrong
  SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT
                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  suggestion: aggregate per record, then group: SUM ORDERS AMOUNT PER <a single-valued field>
  suggestion: or, if counting a record once per value is what you want: SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT EXPLODE
```

### Files that share a key: the dot through a same-key member

Files whose records correspond one to one are a **same-key set** ([catalog.md](catalog.md)); each member is reached from the others by
its name with the dot, in columns, conditions, `BY`, `PER` and totals, and it chains with refs:

```
wmv query run 'LIST CUSTOMERS NAME CREDIT.CEILING PREFS.LANGUAGE WHERE CREDIT.RATING = "A" BY CREDIT.CEILING DESC' --db main
wmv query run 'LIST ORDERS CUSTOMER.CREDIT.CEILING' --db main
wmv query run 'COUNT CUSTOMERS PER PREFS.LANGUAGE' --db main
```

- **One answer per record, never a fan-out**: a same-key member has at most one partner, so a path through it is single-valued and may
  group and sort.
- **No partner reads empty, never an error.** A customer with no credit record shows an empty `CREDIT.CEILING`; `CREDIT IS EMPTY` (the
  member's name alone) is true when there is no partner, and `CREDIT IS NOT EMPTY` when there is one; `CREDIT.CEILING > 300` is false
  for a record with no partner. Used last, a member's name is the partner's id.
- **Found by key, never by a scan.** A member that joins by its id is read by that key; one that joins by a unique field is found
  through that field's index.
- **Rights, with nothing partial.** A person who may not read a member's file may not use the member in any way - a column, a path, a
  condition, `IS EMPTY`, `BY`, `PER`, a total, a formula that follows it: the query is refused whole, `403 permission.denied` (reason
  `grant`), and no row comes back, so nothing about the unreadable file leaks.

## Conditions: `WHERE`

```
WHERE field = "text"          (also <>  <  <=  >  >=)
WHERE field BETWEEN low AND high
WHERE field IN ("a","b")
WHERE field IN THIS MONTH      (a named period of dates, below)
WHERE field LIKE "Z%"          (% = any run, _ = one character, \ escapes)
WHERE field MATCHES REGEX "^B"
WHERE field IS EMPTY | IS MISSING | IS INVALID      (IS NOT EMPTY, IS NOT MISSING, IS NOT INVALID)
WHERE boolean.field            (true; only a boolean field may stand alone)
WHERE NO field = "x"            WHERE EVERY field = "x"            WHERE ANY field <> "x"
WHERE relationship.(cond AND cond)
AND  OR  NOT  ( )
```

Dates and times are written in quotes as ISO text (`"2026-04-05"`; the stored digits, `"20260405"`, mean the same) or with `TODAY` and
date arithmetic, or as a named period (below); numbers are typed by the field. A query shows its date, time and datetime columns as ISO
text (`wmv query ... --view raw` shows the stored digits: [catalog.md](catalog.md)).

### A field on its own

A field name with no comparison is a test **only for a boolean field**: `WHERE PAID` is true when `PAID` is true. Over any other field it is
an error that names the two forms that say what you mean, because a bare field used to mean "has a value", and a `0` or a `false` has one:

```
wmv query run 'LIST ORDERS WHERE AMOUNT' --db main
```

```
query.bare_field: AMOUNT is number(2), not a boolean: a field written on its own is true or false, so only a boolean field can be; it used to mean 'has a value', which also matched 0 and false
  LIST ORDERS WHERE AMOUNT
                   ^^^^^^
  suggestion: AMOUNT IS NOT EMPTY
  suggestion: AMOUNT IS EMPTY
```

`WHERE NO field` is the same test as `WHERE field IS EMPTY` for any field that is not boolean (for a boolean field `NO PAID` means no value
is true: `PAID` is false or empty). **Empty** means the path gives no value: nothing is stored, or - through a relationship - the
related record is not there (`IS MISSING` tells those two apart: it finds the dangling reference itself). An invalid value is a value.
For this release a bare boolean (`WHERE PAID`) carries a warning that says it now means `PAID = TRUE` (it used to mean "has a value"); write
`PAID = TRUE` and the warning goes.

```
wmv query run 'LIST ORDERS WHERE ORDER_DATE BETWEEN "2026-04-01" AND "2026-04-09"' --db main
```

```
ID    CUSTOMER  ORDER_DATE  AMOUNT  STATUS
----  --------  ----------  ------  ------
O1    C1001     2026-04-01  100.00  OPEN
O2    C1001     2026-04-09  250.50  PAID
2 record(s) listed
```

### `AND` and `OR` must not be mixed without parentheses

Older systems read `a OR b AND c` strictly left to right; most programmers expect `AND` to bind tighter. WebMV will not choose for you:

```
wmv query run 'LIST ORDERS WHERE STATUS = "OPEN" OR AMOUNT > 200 AND CUSTOMER = "C1001"' --db main
```

```
query.mixed_and_or: AND and OR are mixed without parentheses: wmv will not choose an order for you
  LIST ORDERS WHERE STATUS = "OPEN" OR AMOUNT > 200 AND CUSTOMER = "C1001"
                                                   ^^^
  suggestion: (a AND b) OR c
  suggestion: a AND (b OR c)
```

Say what you mean:

```
wmv query run 'LIST ORDERS WHERE (STATUS = "OPEN" OR AMOUNT > 200) AND CUSTOMER = "C1001"' --db main
```

```
ID    CUSTOMER  ORDER_DATE  AMOUNT  STATUS
----  --------  ----------  ------  ------
O1    C1001     2026-04-01  100.00  OPEN
O2    C1001     2026-04-09  250.50  PAID
2 record(s) listed
```

### How deeply a condition may nest

A condition nests at most **128 levels**: every bracket, every `NOT` and every `any(...)`, `every(...)` or `no(...)` counts one level, and the limit is fixed in the build (`docs/limits.md`, "Query nesting"). Deeper than that is refused before anything runs, at the level that passes the limit, and the
server goes on serving:

```
query.too_deep: the query is nested too deep: at most 128 levels of brackets, NOT and any(...) are allowed, and this passes it
```

Over the API it is `400 query.too_deep` with the `position` of the level that passed the limit; the command line exits 1. Conditions side by side (`a AND b AND c ...`) are not nested and have no such limit. A condition that needs more than 128 levels is better written as a saved list (`SELECT ... TO`, then `USING`) or as a few queries.

### Several values: `ANY` (default), `EVERY`, `NO`

A field (or a path through a relationship) can give several values, or none. The rule for **every** comparison - `=`, `<>`, `<`, `<=`,
`>`, `>=`, `BETWEEN`, `IN`, `LIKE`, `MATCHES REGEX` - is the same, and `ANY`, `EVERY` and `NO` say it out:

| You write | True when | With no value at all |
|---|---|---|
| `f = x` (same as `ANY f = x`) | **any** value of f equals x | false |
| `f <> x` | **no** value equals x: exactly `NOT (f = x)` | **true** |
| `ANY f <> x` | some value differs from x | false |
| `f < x`, `f > x`, `f BETWEEN a AND b`, `f IN (...)`, `f LIKE p`, `f MATCHES REGEX p` (and `ANY` before them) | any value satisfies it | false |
| `EVERY f = x` (or any comparison) | there is at least one value, and **all** satisfy it | **false** (add `OR f IS EMPTY` to include those records) |
| `NO f = x` (or any comparison) | **no** value satisfies it | true |

The truth table for one comparison `c` over the values `v1 ... vn` of a record:

| | n = 0 | some satisfy | all satisfy |
|---|---|---|---|
| `ANY c` | false | true | true |
| `EVERY c` | false | false | true |
| `NO c` | true | false | false |
| `NOT (c)` (what `<>` is for `=`) | true | false | false |

A value that is **missing** (the related record is not there) or **invalid** (it does not fit the field's type) never satisfies a
comparison, so it makes `ANY` false, `EVERY` false and `NO` true; find those with `IS MISSING` and `IS INVALID`. The plain `<>` is `NOT (=)`,
so it is true for a record with no value, a missing target or an invalid value; `ANY f <> x` is the form that sees only real values.
`WHERE EVERY f ...` needs a value: "every line shipped" does not pick an order with no lines.

```
wmv query run 'LIST CUSTOMERS WHERE NO ORDERS_PLACED' --db main
```

```
ID     Name        STATE  SINCE
-----  ----------  -----  ----------
C1002  Acme Tools  NY     2026-02-20
1 record(s) listed
```

Separate conditions on a path may be satisfied by **different** related records. To require one related record to satisfy all of
them, put them in one `any(... for x in rel)` (`every(...)` and `no(...)` are the same shape; `every` over no rows is false; `rel` may also be a
group of the file, `any(line.qty > 1 and line.price < 5 for line in lines)`, where both tests hold for the same row):

```
wmv query run 'LIST CUSTOMERS WHERE any(X.AMOUNT > 100 AND X.STATUS = "PAID" for X in ORDERS_PLACED)' --db main
```

```
ID     Name          STATE  SINCE
-----  ------------  -----  ----------
C1001  Zürich Bikes  CA     2026-01-15
1 record(s) listed
```

`IS MISSING` finds a relationship whose target record does not exist, and works both on the ref field itself and at the end of the
path. With an order `O6` whose `CUSTOMER` is `C9999` (there is no such customer), both of these find it:

```
wmv query run 'LIST ORDERS WHERE CUSTOMER IS EMPTY' --db main
wmv query run 'LIST ORDERS WHERE CUSTOMER.NAME IS EMPTY' --db main
```

```
ID    CUSTOMER  ORDER_DATE  AMOUNT  STATUS
----  --------  ----------  ------  ------
O6    C9999     2026-04-12    5.00  VOID
1 record(s) listed
```

(`O6` is not in the three-order sample above; the other examples on this page do not include it.)

### A field compared with another field of the same record

The right side of `=`, `<>`, `<`, `<=`, `>` and `>=` may be another field of the record, or a path through a relationship followed with the
dot, instead of a value:

```
LIST ORDERS WHERE SHIPPED_QTY < ORDERED_QTY
LIST ORDERS WHERE AMOUNT > CUSTOMER.CREDIT_LIMIT
```

The two fields are compared as a field is compared with a value: decimals as numbers (`100.00` equals `100.000`), dates as dates, text by
its collation order. A text field marked `ci` (case does not matter) is folded only when **both** fields are `ci`; compared with a field
that is not, the two are compared exactly. An empty field is never equal to a filled one (`<>` is then true, as for a value, and
`<`, `<=`, `>`, `>=` are false); two empty single-valued fields are equal, as a form's rules have always held. A field that holds
several values and holds none follows its word, whatever the other side holds: `ANY` and `EVERY` are false, `NO` is true. Two fields whose kinds cannot be
compared - a date with a number, text with a date, a date with a datetime - are refused, with a message that names both fields and
their kinds; a field that does not exist, on either side, is refused naming it with the nearest names.

A field that holds several values is said with `ANY`, `EVERY` or `NO`, on the left in front of the field as everywhere, on the right in
front of the field it governs: `WHERE EVERY SHIPPED < ANY LIMITS` (every value of `SHIPPED` is below some value of `LIMITS`). `EVERY` over no
values is false and `NO` over none is true. A bare list on either side means `ANY` in a sentence you type, and is refused, naming `ANY`,
in a stored condition (a form's `where`, a rule's `when`, `where_fixed`, a bulk plan, an MCP condition). A tree says it in
[`field_right`](query-tree.md#a-condition); the same sentence gives the same rows at the prompt, in the API, in a form, a saved query, a
bulk plan and the MCP tools.

### Dates: arithmetic and named periods

Everything about "today" is worked out in the **database's time zone** (`wmv catalog timezone`), for a date field and a datetime field
alike (a datetime is compared from the start of its local day).

```
WHERE ORDER_DATE >= TODAY - 30            (TODAY-30 reads the same; a minus is never part of a word)
WHERE ORDER_DATE >= TODAY - 1 MONTH       TODAY + 2 WEEKS     TODAY - 1 YEAR     TODAY - 3 DAYS
```

`TODAY` plus or minus a whole number of days, `WEEKS` (7 days), `MONTHS`, `QUARTERS` (3 months) or `YEARS` (12 months); the singular is
written the same way. A month keeps the day of the month, or the last day of a shorter month: `TODAY - 1 MONTH` on 31 March is 28 February
(29 in a leap year). A named period is one test on the field, `IN period`:

| Period | The days it holds |
|---|---|
| `IN THIS WEEK`, `IN THIS MONTH`, `IN THIS QUARTER`, `IN THIS YEAR` | the week (Monday first), month, quarter or year that holds today |
| `IN LAST WEEK`, `IN LAST MONTH`, `IN LAST QUARTER`, `IN LAST YEAR` | the one before it: the previous complete calendar month, ... |
| `IN LAST 30 DAYS`, `IN LAST 2 WEEKS`, `IN LAST 3 MONTHS`, `IN LAST 2 QUARTERS`, `IN LAST 1 YEAR` | the n units that end today, today included: after `TODAY - n units`, up to and including today |
| `IN MONTH "2026-04"` | that calendar month (the year is required) |
| `IN YEAR 2026` | that calendar year |

```
wmv query run 'COUNT ORDERS WHERE ORDER_DATE IN LAST MONTH' --db main
wmv query run 'COUNT ORDERS WHERE ORDER_DATE IN MONTH "2026-04"' --db main
wmv query run 'COUNT ORDERS WHERE ORDER_DATE IN LAST 90 DAYS AND STATUS = "OPEN"' --db main
```

`LAST MONTH` is the previous calendar month; `LAST 1 MONTH` is the month that ends today (a different thing, after `TODAY - 1 MONTH`).
A period needs its year: `IN APRIL` and `IN MONTH 4` are refused, with `IN MONTH "2026-04"` and `IN THIS MONTH` as the ways to say it.
The month and the year may be parameters (`IN MONTH :m`). A period works on a date or a datetime field only. It is the same test as
`BETWEEN first-day AND last-day` (an indexed field is used for it) and may follow `NOT`, `AND` and `OR` like any test.

## Sorting, limits and samples

`BY field` sorts ascending, `BY ... DESC field` descending, in the type's order (numbers by value, dates by date, text by the Unicode
collation, below). `LIMIT n` keeps the first n in the requested order and says so; `LIMIT n` takes the first n and says "Sample":

```
wmv query run 'LIST ORDERS AMOUNT BY AMOUNT LIMIT 2' --db main
```

```
ID    AMOUNT
----  ------
O3     75.25
O1    100.00
2 record(s) listed (limited)
```

A limit or time limit never shortens an answer without saying so; an aggregate is either complete or an error.

### How text is ordered and compared

Text is ordered the way people expect, by the Unicode collation (the standard's root order, Unicode 17), not by character code:
`apple`, `Apple`, `apfel`, `Äpfel`, `éclair`, `Zebra` sort in that kind of order, with accented letters beside their base letters,
lower case before upper case of the same word, punctuation and spaces before digits, digits before letters, Latin before Greek
before Han. **One order serves everything**: `BY`, the `<`, `>`, `<=`, `>=`, `BETWEEN` and `=` tests of `WHERE`, and the indexes on
text fields all use it, so `WHERE NAME >= "M"` returns exactly the records that come from `M` onwards in a `BY NAME` listing, with or
without an index. A field marked case-insensitive (`ci`) is folded first (`ß` matches `SS`). Numbers still sort by value, and a
field with no type keeps the rule for mixed numbers and text (numbers first). Two spellings of one text (`é` as one character or as
`e` plus an accent) are equal. `LIKE` matches characters, not the order.

This order is not tailored to a language (Swedish `å` after `z`, for example); that is a later, database-wide setting. Programs that
want plain character-code order in BASIC use `LOCATE ... BY 'AL'`.

**Natural order: `file2` before `file10`.** The collation compares `file10` and `file2` character by character, so `file10` comes
first. Text that holds numbers - part numbers, room numbers, versions, `IMG_0009` - is often wanted the way a file manager shows it:
the runs of digits compare by their **value**. Ask for it with the sentence word `NATURAL` (any case; `BY field NATURAL DESC` and
`BY field DESC NATURAL` reverse it), or mark a text field `natural` so that every order on it is natural. It is an option; nothing
changes order until someone asks.

```
LIST rooms NAME BY NAME                 file1  file10  file100  file2  file20  File3
LIST rooms NAME BY NAME NATURAL         file1  file2   File3    file10 file20  file100
LIST rooms NAME BY NAME NATURAL DESC    file100  file20  file10  File3  file2  file1
```

- Two texts are cut into runs: a **run of digits** (decimal digits of one script - `3` and Arabic-Indic `٣` are both digits, and a
  change of script ends the run) and a **run of anything else**. The runs are compared one by one from the start: text runs by the
  collation (letters, then accents; case is left to the tie-break, so `a2, A2, a10` is in that order), digit runs by value. A digit
  run is as long as it likes: a 40-digit serial number compares exactly against a 39-digit one.
- A sign, a point, a thousands separator and an exponent are **text**: `1.9` comes before `1.10` (that is version order, which is
  what natural order is for), and `-5` is the text `-` and then 5. A field whose values really are numbers is a `number` field and
  already sorts by value; natural order is for text that holds numbers, and `BY number-field NATURAL` is refused
  (`query.natural_not_text`, 422).
- Texts equal under all that are told apart so the order is total: fewer leading zeros first (`x7`, `x07`, `x007`), then the plain
  collation (`a1` before `A1`). With `ci` the text is folded first, as everywhere.
- `BY field NATURAL` orders for this sentence only; it does not use the field's index unless the field is `natural` itself. For a
  field marked `natural` (`wmv catalog field FILE NAME --natural`, or `wmv catalog natural FILE FIELD on`) **every order is
  natural, as one order serves everything**: `BY`, the `<`, `>`, `<=`, `>=` and `BETWEEN` tests of `WHERE` (`WHERE NAME >= "file2"`
  returns `file2`, `File3`, `file10`, ...), and its index. `=` is unchanged: `file02` is not `file2`. Switching a field rebuilds
  its index at once and says so in one line; an index is never read in the other order.

**Upgrading.** Text indexes built by an earlier version were in character-code order. When a database is opened by this version it
rebuilds them, once, and logs a line such as `wmv: this database's text indexes were built in the old key format (byte order);
rebuilt 3 in the Unicode collation order: CUSTOMERS.NAME, ...`. An index is never read in the old order: `wmv catalog
verify-indexes` also names an old-format index. An index on an encrypted field is rebuilt by the server (which holds the field keys);
until then it is switched off and queries scan.

**Record ids are NFC.** An id typed with a separate accent (`e` + U+0301) is stored and found as the single character (`é`): both
spellings name one record, in the API, in BASIC `READ` / `WRITE` / `DELETE`, in a query's id list and in imports. A database that
already holds an id in the other (NFD) spelling is not changed: that record is still found by either spelling.
`wmv db check-ids NAME` lists such ids (and ids that break the id rules); `wmv catalog rename-id` renames one.

**Columns are measured in display width.** The text output pads and wraps by columns on screen: a Chinese, Japanese or Korean
character takes two, an accent that combines with the letter before it takes none, so tables line up.

## Totals, groups and averages

```
wmv query run 'COUNT ORDERS WHERE STATUS = "OPEN"' --db main
wmv query run 'AVERAGE ORDERS AMOUNT' --db main
wmv query run 'COUNT DISTINCT ORDERS CUSTOMER' --db main
```

```
COUNT
-----
    2

AVERAGE(AMOUNT)
---------------
     141.916667

COUNT DISTINCT(CUSTOMER)
------------------------
                       2
```

`PER` groups an aggregate. The key is a single-valued field or path, or a date bucket: `PER MONTH(field)` (also DAY, WEEK, QUARTER,
YEAR; the month prints as `2026-04`):

```
wmv query run 'SUM ORDERS AMOUNT PER CUSTOMER.STATE' --db main
wmv query run 'SUM ORDERS AMOUNT PER MONTH(ORDER_DATE)' --db main
```

```
CUSTOMER.STATE  SUM(AMOUNT)
---------------  -----------
CA                    425.75

MONTH(ORDER_DATE)  SUM(AMOUNT)
-----------------  -----------
2026-04                 425.75
```

(`BY` only sorts; it never groups.) Other report modifiers exist in the grammar (`BREAK ON`, `TOTAL`, `AVERAGE`, `MIN`, `MAX`,
`PERCENT`, `NO DETAIL`, `NO ID`, `HEADING`, `FOOTING`). `TOTAL` before a column adds a total line; `BREAK ON` adds a subtotal
after each group of equal values (sort the groups first with `BY` when you want them together):

```
wmv query run 'LIST ORDERS TOTAL AMOUNT' --db main
wmv query run 'LIST ORDERS BREAK ON STATUS TOTAL AMOUNT' --db main
```

```
ID     AMOUNT
-----  ------
O1     100.00
O2     250.50
O3      75.25
TOTAL  425.75

ID          AMOUNT
----------  ------
O1          100.00
O3           75.25
total OPEN  175.25
O2          250.50
total PAID  250.50
TOTAL       425.75
```

(Each also ends with `3 record(s) listed`.) The id column widens to fit the labels (`total OPEN`), so nothing wraps. `--format json` gives the same numbers as data
(`"totals":[{"column":"AMOUNT","function":"sum","value":"425.75"}]`, and `subtotals` for each `BREAK ON` group, each with the
`key` and the `after_row` it follows).

## Parameters: never splice values into the text

Write `:name` and pass the value separately. A value is only ever a value, so a quote or a keyword inside it cannot change the query:

```
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = :s' --param s=OPEN --db main
```

```
ID    AMOUNT
----  ------
O1    100.00
O3     75.25
2 record(s) listed
```

Without the value: `query.param_missing: parameter :s was not given`. A parameter is typed by the field it meets, so a bad value is an error
(`query.bad_literal`). `--param-json NAME=JSON` passes a number, a boolean or a list (for `IN`). Over HTTP:
`{"sentence":"... WHERE STATUS = :s AND AMOUNT > :min","params":{"s":"OPEN","min":80}}`. Programs and AI assistants should always do
this rather than build sentences by joining strings.

## Lists of ids: `SELECT ... TO`

```
wmv query run 'SELECT ORDERS WHERE STATUS = "OPEN" TO open.orders' --db main
```

```
2 record(s) selected to open.orders
```

then `LIST ORDERS AMOUNT USING open.orders`. A list is bound to its file, kept by the **server** for 24 hours, and belongs to the user
who made it. Through the HTTP API this works (the `USING` query returned O1 and O3). From the command line each `wmv query` is a
separate process, so the list is gone by the next command (`query.list_missing: there is no select list open.orders (it may have
expired)`); use the API for lists.

A list name is 1 to 128 bytes with no control character and no space (a dot is fine: `open.orders`), else `400 query.list_name`.

**Lists are bounded** (see [limits.md](limits.md)):

- A person keeps at most **20** lists in one database. A new name past 20 lets go of the person's own least recently used list (a
  `USING`, an explain or a save is a use); `USING` it afterwards answers `404 query.list_missing`, as it does for a list that has
  expired. Replacing a name you hold lets nothing go.
- A list holds **cells** of the server's held cells (`query_held_cells`): one for each id of up to 40 bytes, and one for the name. One
  person's lists together, in every database, hold at most **an eighth** of the cells; past that the person's own least recently used
  lists in that database are let go to make room. A list that is larger than the share alone is refused with `422 query.limit` (its
  detail names `query_held_cells`; narrow the SELECT, or ask an administrator to raise the setting). When the person's lists in
  **other databases** keep a new list past the share, the answer is also `422 query.limit` without a `Retry-After`, its detail naming
  the other databases and `query_held_cells` (delete a list there, wait for it to expire, or narrow the SELECT). All lists together hold at most
  **half** of the cells, so held results and tables always keep the rest; when that, or the server's cells, are full the answer is
  `503 server.busy` with a `Retry-After`. At the smallest automatic setting (1,000,000 cells) a person's share is 125,000 cells, so a
  `SELECT ... TO` of more than about 125,000 ids is refused there.
- `GET /system/usage` says how many cells the lists hold now (`held.lists`, a part of `held.cells`).
- A refused `SELECT ... TO` lets nothing go: the lists you hold stay.

**Who may make a list.** `TO` needs the right to create: a signed-in person's own session, or a token with the `create` scope. A read-only
token, an agent through MCP, a saved query, an app, a bulk update, a table and a report cannot (`403 permission.denied` for the token
and for MCP; `400 query.select_to` in an app, a saved query or a report). `EXPLAIN` of a sentence with `TO` still answers: it makes
nothing.

**Using a kept list.** `USING name` reads the list held in memory, and if there is none, a list **kept** in the database by `POST
/dbs/{db}/results/{id}/save` (which survives a restart). An answer that came from a kept list says `"from_kept": true`. Saving refuses
with `409 query.list_replaced` when the name was made again, or let go, since the answer being saved (`404 query.list_missing` when it
is gone altogether). `DELETE /dbs/{db}/results/{name}` drops your in-memory list of that name and the kept one; it needs the `delete`
scope and is never done through MCP, and a refusal drops nothing.

## Sentences written before the query round: `wmv query convert`

Three forms changed meaning (the bare field, `<>` over several values, `EVERY` over none). Each says so when it runs: the bare field over
a field that is not boolean is the error `query.bare_field`, and the others, and a bare boolean, add a **warning** that names the new
form. `wmv query convert` rewrites a saved sentence so that it gives **the same records as before**; it changes nothing else, never
guesses what was meant, and prints a note for each change with the plain form that has the new meaning. It opens no database, so it needs
no catalog and holds for every type of field:

```
wmv query convert 'LIST ORDERS WHERE STATUS <> "OPEN" AND PAID AND EVERY QTY > 1'
```

```
LIST ORDERS WHERE ANY STATUS <> "OPEN" AND PAID IS NOT EMPTY AND (EVERY QTY > 1 OR QTY IS EMPTY)
note: at character 18: STATUS <> "OPEN" is now ANY STATUS <> "OPEN", which keeps the old meaning (some value differs, ...
note: at character 39: PAID is now PAID IS NOT EMPTY, which keeps the old meaning (has a value: 0 and false count). ...
note: at character 48: EVERY QTY > 1 is now (EVERY QTY > 1 OR QTY IS EMPTY), which keeps the old meaning (true when there is no value). ...
```

(The sentence goes to standard output, the notes to standard error; exit 1 when the text is not a sentence.) What it rewrites:

| Old sentence | Becomes (same records) | The plain form now means |
|---|---|---|
| `f <> x` | `ANY f <> x` | no value equals x, records with no value included |
| `WHERE f` | `f IS NOT EMPTY` | f is true (boolean fields only) |
| `WHERE NO f` | `f IS EMPTY` | `NO f` for a boolean: no value is true |
| `EVERY f = x` | `(EVERY f = x OR f IS EMPTY)` | every value, and at least one |

Read the notes and keep the new plain form where it is what the sentence meant (`WHERE PAID` for a boolean, `STATUS <> "OPEN"` for
"none of the values is OPEN"). Convert an old sentence once: a converted one is left alone when converted again (and a sentence already
written in the new forms is not "old", so do not convert it: `STATUS <> "OPEN"` would become `ANY STATUS <> "OPEN"`).

## The loud errors

Every error has a stable code, the place in your sentence, and suggestions. On the command line the sentence is repeated with a mark
under the problem. Over HTTP the same members come back in a `problem+json` document (`code`, `detail`, `position`, `suggestions`).

| You typed | You get |
|---|---|
| `WHERE STATUZ = ...` | `query.unknown_word: STATUZ is not a field or relationship of ORDERS` - `suggestion: STATUS` |
| `LIST ORDER ...` | `query.unknown_file: there is no file ORDER` - `suggestion: ORDERS` |
| `WHERE ORDER_DATE > 11/12/26` | `query.ambiguous_date: 11/12/26 is not a quoted value: dates and times are written in quotes, as ISO text` - `suggestion: "2026-11-23"`, `suggestion: TODAY - 30` |
| `WHERE AMOUNT` | `query.bare_field: AMOUNT is number(2), not a boolean ...` - `suggestion: AMOUNT IS NOT EMPTY`, `suggestion: AMOUNT IS EMPTY` |
| `WHERE ORDER_DATE IN APRIL` | `query.syntax: IN takes a list in parentheses, or a period with its year: ...` |
| `WHERE a OR b AND c` | `query.mixed_and_or` (above) |
| `WHERE AMOUNT = "abc"` | `query.bad_literal: 'abc' is not a valid number(2) (the type of AMOUNT)` - `suggestion: a number such as 12 or -3.5` |
| `PER` a to-many path | `query.fan_out` (above) |
| `BOXED` | `query.removed_keyword: BOXED was removed: layout belongs to the output (text, PDF), not to the sentence` |
| `BETWEEN "a" "b"` | `query.syntax: BETWEEN is BETWEEN low AND high` |
| `... AMOUNT STATUS = "x"` | `query.syntax: this does not belong here` - `suggestion: a sentence is: VERB file columns WHERE conditions BY keys` |
| a condition on an encrypted field you may not decrypt | `query.encrypted: SSN is encrypted and you may not decrypt it: it cannot select records` |
| a file you may not read | over the API `403 permission.denied` with `reason: "grant"` and the member `file` (by design; not exercised in these runs) |

The other codes: `query.bare_field`, `query.wildcard_in_equals`, `query.type`, `query.when_target`, `query.list_mismatch`, `query.limit`,
`query.snapshot_expired`, `query.tree`, `query.audit`, `query.number`, `query.store`, `query.too_deep` (nested past 128 levels). SD's old terminal and printer words (page
prompts, `BOXED`, `LPTR`, labels, `NEW.PAGE`, margins) are errors that name what replaced them.

**A wildcard inside `=` is a warning, not an error.** In SD, `WHERE NAME = "Z*"` meant "starts with Z". In WebMV `=` compares exactly,
so `*` and `?` are ordinary characters; the query runs, finds nothing, and tells you why and what to write instead:

```
wmv query run 'LIST CUSTOMERS NAME WHERE NAME = "Z*"' --db main
```

```
warning: NAME = "Z*" compares exactly: * and ? are ordinary characters in a value, as in SD; did you mean LIKE "Z%"?
ID    Name
----  ----
0 record(s) listed
```

(The warning line goes to standard error.) Over the API the same text is in the answer's `warnings` list (JSON format), so a program or AI assistant can act on it. Use
`WHERE NAME LIKE "Z%"` (`%` any run, `_` one character). (The design called this an error, `query.wildcard_in_equals`; the program
chose the warning because the query is valid, only probably not what you meant.)

## Seeing how a query ran: `EXPLAIN`

`--explain` (or `POST /dbs/{db}/query/explain`) prints the plan and does not run the query. There is no optimiser and no statistics:
a fixed order - an equality on an indexed field, then the narrowest indexed range (found by counting candidates, stopping at a cap
of 5000), then a relationship index, else a scan. Every candidate from an index is re-checked.

```
wmv query run 'LIST ORDERS AMOUNT WHERE ORDER_DATE > "2026-04-05"' --explain --db main
```

```
{"file":"ORDERS","strategy":"scan","candidates":[{"kind":"range","field":"ORDER_DATE","probe":2,"probe_capped":false,"chosen":false,"note":""}],"base_file_probe":3,"base_file_probe_capped":false,"every_candidate_rechecked":true,"materialised_sort":false,"notes":["no candidate narrower than the file: scan"]}
```

`ORDER_DATE` is indexed here, but 2 of 3 records is not narrower than a scan of 3, so the index was not chosen. With an index that
does narrow, the strategy is `"index"` (see [catalog.md](catalog.md)). `--no-index` runs a query without indexes: a query gives the
same answer with or without an index, so this is how to check one.

A query that goes through a same-key member ([above](#files-that-share-a-key-the-dot-through-a-same-key-member)) adds a `steps` list, one
step for each member it reaches (and none when it reaches none): `{"kind": "same_key", "member": "CREDIT", "file":
"CUSTOMER_CREDIT", "read": "key"}`. `read` is `"key"` when the member joins by its id and `"index"` when it joins by a unique field -
never a scan.

## Output formats

`--format text` (the default), `csv`, or `json`.

```
wmv query run 'LIST ORDERS ID AMOUNT WHERE STATUS = "OPEN"' --as csv --db main
```

```
ID,AMOUNT
O1,100.00
O3,75.25
```

In CSV a date, time and datetime are in ISO 8601 (`2026-04-09`), and a boolean is `true` or `false`.

```
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = "OPEN"' --format json --db main
```

```
{"columns":[{"name":"ID","heading":"ID","type":"text","many":false},{"name":"AMOUNT","heading":"AMOUNT","type":"number(2)","many":false}],"rows":[["O1",100.00],["O3",75.25]],"row_count":2,"rows_held":2,"offset":0}
```

A number keeps its stored decimals (`100.00`); a cell holding several values is a JSON list. A sorted, grouped or large answer is held
by the server for 15 minutes and paged (over the API `"next"` is the cursor of the next page, `expires_at` says until when the answer is
kept, and `GET /dbs/{db}/results/{id}?cursor=...&page_size=...` reads on); the query reads one consistent snapshot. **Over the API a
decimal cell is a string at its column's scale** (`"100.00"`), so a client never rounds one; the command line above prints the number.

## Not yet built in queries

Not built: `WHEN` on a path (it filters the values of a group of the base file only), `BY ... EXPLODE` of a path whose to-many step is
not first, PDF and spreadsheet output, MCP tools, a console query box and report builder, and language-specific sort order (text sorts by the
root Unicode collation, the same in every language).

**Computed fields** are read by their names (`LIST orders order_total WHERE size = "small" BY order_total DESC`, `TOTAL orders
order_total`, `WHERE amount_x2 IS INVALID`); a row formula gives one value for each row of its group, shown as a list (`7.00;12.00`).
`EVAL "formula"` is an ad-hoc computed column of the sentence, in the formula language of [catalog.md](catalog.md#formulas-computed-fields-in-the-basic-formula-language)
(`LIST orders status EVAL "amount * 2"`; the column is `eval`, then `eval_2`).

**Planned, not in the program yet:** the blind index for fast equality on an encrypted field (today equality works but needs the
decrypt right and scans).  (Kept lists that outlive a restart are built: see "Lists of ids" above.)
