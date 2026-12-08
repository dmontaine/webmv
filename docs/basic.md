Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# BASIC on WebMV

BASIC stays the language for your own programs: readable, explicit, easy to look at months later. WebMV has its own compiler and virtual
machine for it. This page covers what was built and run on 23 November 2026. A program that uses something not yet built stops
with a clear error naming it; it never silently does nothing.

Everything is a subcommand of the one program, `wmv`:

| Command | Does |
|---|---|
| `wmv basic run FILE` | compile and run a program |
| `wmv basic test PATH...` | run TEST programs |
| `wmv basic check` / `lint` / `fmt` / `explain` / `describe` | check, advise, format, explain a diagnostic code, print the language reference |
| `wmv basic convert PATH... [--write] [--format json]` | rewrite programs written with older forms to the current language ([below](#one-way-to-write-each-thing)) |

(`wmv-basic` is still installed as another name for `wmv basic`: `wmv-basic check x.bas` and `wmv basic check x.bas` do the
same. The messages the program prints name the `wmv basic ...` form.)

**One owner per database.** `wmv basic run --db ...` opens the database, so while `wmv serve` has it the command is refused
(`main is in use by another wmv process (pid N, wmv serve): use the API, or stop that process`). `wmv basic check`, `lint`, `fmt`,
`explain`, `describe` and `wmv basic test` touch no database and work any time. `wmv basic run` also refuses anything that is not a
regular file (`/dev/null is not a regular file: a program is a file of source text`, exit 2).

## Run a program

Programs are plain files ending `.bas`: edit them with any editor, keep them in git. Text is UTF-8, money is exact:

```
* hello.bas
name = 'Zürich Bikes'
print 'Hello, ':name
print 'Characters: ':len(name)
price = 0.1 + 0.2
print 'Exact decimal: ':price
list = 'apple':fm:'pear':fm:'plum'
for i = 1 to dcount(list, fm)
  print i:' ':list<i>
next i
```

```
wmv basic run hello.bas
```

```
Hello, Zürich Bikes
Characters: 12
Exact decimal: 0.3
1 apple
2 pear
3 plum
```

`len` counts characters (12, not 13 bytes), `0.1 + 0.2` is `0.3`, and `fm` (the field mark, a constant of the language) and the
dynamic-array syntax `list<i>` work as in older BASIC.

**Numbers.** Arithmetic is exact decimal: `0.1 + 0.2` is `0.3`, never `0.30000000000000004`. A division that does not come out
even keeps its **full decimal** (28 places) through arithmetic and comparison, so `(1 / 3) * 3` is `1` and `22 / 7 * 7` is `22`.
A number is rounded only when it is **shown**: printed, joined with `:`, formatted, or stored in a record or a collection. The
**display precision is 6 places** (`22 / 7` shows as `3.142857`), the same as the average a query gives; `precision n` changes it for
a run, and `round(x, 2)` is the way to a given number of places in the value itself (`round(22 / 7, 2)` is `3.14`).
`idiv(a, b)` is the whole part of a quotient. (The rule behind `(1 / 3) * 3`: a number with more than 20 decimals can only be a
computed one, so a sum, difference or product that has one in it is settled to 20 places, which cancels the guard digits of the
division. A typed number or money amount is never touched.) `wmv basic run FILE [--project DIR] [--db BASE] [--key FILE] [--arg VALUE]... [--format json]`:

- `--arg VALUE` (repeat it for each) fills the program's parameters in order, as a job's `args` do: the program is a top-level
  `subroutine NAME(a, b)`, and `--arg X --arg Y` gives `a` the value `X` and `b` the value `Y`. There is no terminal, so a program is
  never asked a question while it runs; more values than parameters is an error (exit 2). The old `--input` is refused (exit 2) and
  names `--arg`;
- `--json` gives errors as JSON;
- `--project DIR` is where `CALL` and `USE` look for other programs and modules;
- when the run met any [Invalid values](#formats-parsing-and-invalid-values) it ends with a line on standard error,
  `invalid values: 2 read, 1 made, 0 written` (nothing is printed when there were none).

### Reading and writing data

`--db` names a database file and `--key` its master key file. Give the full path of the `.wmv` file:

```
* orders.bas
if not has(orders, 'O1') then stop 'no O1'
rec = read(orders, 'O1')
print 'date   : ':rec<2>
print 'amount : ':rec<3>
print 'status : ':rec<4>
newrec = rec
newrec<4> = 'PAID'
write newrec to orders, 'O1'
print 'status now ':newrec<4>
```

```
wmv basic run orders.bas --db /srv/mydata/main.wmv --key /srv/mydata/system.master
```

```
date   : 20260401
amount : 100.00
status : OPEN
status now PAID
```

New programs see **stored forms**: the date is `20260401` (a time `07050000`, a datetime `2026040105050000`: digits, fixed width) and
the amount `100.00`, as the catalog types them ([catalog.md](catalog.md)). `format` shows them to a person (`format(rec<2>,
'date.iso')` is `2026-04-01`), `parse` reads what a person typed (`parse('2026-04-09', 'date')` is `20260409`), and a comparison with
text that names a date, in digits or ISO, compares the dates:

```
d = rec<2>
print format(rec<2>, 'date.iso'):' ':format(rec<3>, 'time.iso'):' ':format(rec<4>, 'datetime.iso')
print 'is it 1 Apr?  ':(d = '2026-04-01'):' ':(d = '20260401'):' ':(d > '2026-03-31')
print 'parsed : ':parse('2026-04-09', 'date')
print 'long   : ':format(parse('2026-04-09', 'date'), 'date.long')
print 'between: ':(d between '2026-01-01' and '2026-12-31')
```

```
2026-04-01 07:05:00 2026-04-01T05:05:00
is it 1 Apr?  1 1 1
parsed : 20260409
long   : April 9, 2026
between: 1
```

A record written back takes the digits, or the ISO form of the value, which is stored as digits (a value that is neither is the
run-time error of a `checked` field and stored as written in one that is not). With `--db main` and no `--key`, `wmv basic run`
looks for `main.master` and says so if it is not there.

> **Run `wmv basic run --db` with the server stopped** ([getting-started.md](getting-started.md)): with the server running it is
> refused, so nothing can be damaged. Use it on a stopped installation or a copy. It keeps the catalog's indexes in step like any
> other writer ([catalog.md](catalog.md)). A program that runs inside the server (called by API) is **not yet available**.

### Records by name: `read`, the dot and `..`

A file is named, not opened. `read(orders, id)` is a **record value** that knows its catalog: `order.amount` is the field `amount`
(typed as the catalog types it), `order.customer.name` follows a ref, `order.lines` is a group's rows and `order.tags` a list field;
`order.id` is the id. Names are matched ignoring case, and a name that is not there is `field.unknown` with the nearest field.

```
order = read(orders, 'O1')
print order.status:' ':order.amount
print order.customer.name
print order.lines..count:' ':order.lines[1].qty:' ':sum(order.lines.qty)
order.status = 'PAID'
add order.lines, { product: 'cap', qty: 3 }
write order
```

- **`.` is for the data a value holds** (a field, a ref followed, a group's column `order.lines.qty`, the key of a collection
  `cfg.size`, `order.id`, `session.user`). **`..` is for a property or an operation of the value**: `d..year` is the function
  `year(d)`, `order.lines..count` the number of rows. Every function can be written both ways: `add_days(d, 30)` is `d..add_days(30)`,
  and `d..add_days(30)..format('date.iso')` reads left to right. A member that takes no other argument has no brackets: `s..len`
  (`s..len()` is refused). A function after one dot (`d.year`, `order.lines.count`, `d.add_days(30)`) is refused naming the `..` form,
  and `order..amount` is refused naming `order.amount`: `..` never reaches data, and a member never changes its value (`parts..add(x)`:
  the `add` statement does that). A number takes the function form (`add_days(d, 1)`, not `100..x`).
- **Names hold no dot**: variables, constants, functions, routines and modules are letters, digits and `_` (`total_cost`). A dotted word
  that is not a member of something the program gave a value is B0207, and `wmv basic convert` writes the `_` form. Named formats
  (`'date.short'`) and error codes (`'record.invalid'`) keep their dots: they are values.
- **`read_or_new(orders, id)`** is the record, or an empty one with that id that does not exist until it is written; **`has(orders,
  id)`** is `1` or `0`; **`new(orders)`** is an empty record with no id. **`write order`** writes it to its own file and id (it is
  `record.conflict` when the stored record changed after it was read, and `record.no_id` for a `new(...)` record); **`new(orders)`
  needs the right to read `orders`**, as `catalog{'orders'}` and `read` do (a run refused that file is refused at `new` too); **`write order to
  'O9'`** creates it (`record.duplicate` when it exists) and afterwards `order` is that new record. **`delete orders, id`** removes
  one. **`add order.lines, { product: 'pen', qty: 2 }`** appends a row (the keys are the group's field names), **`remove
  order.lines[2]`** takes one out, `order.lines[2].qty = 9` changes a cell; `row = order.lines[2]` is a copy.
- **`partner(order, 'CREDIT')`** is the record of the member `CREDIT` of a same-key set the record's file belongs to
  ([catalog.md](catalog.md)): the record of the other file that shares this record's key, read like any record (`p.ceiling`, by name or
  position). It is checked like another read: a program that may not read that file gets `permission.denied`. The same holds for a
  **computed field** of a record you read: if its formula follows a ref (or a same-key member) to a file the person the program runs as
  may not read, reading that field raises `sys.permission.denied`, naming the field and the file - never the value (over HTTP, a call
  answers `403 permission.denied` with `basic_code`). When there is **no
  partner** it is an empty record, equal to `''` (`if p = '' then ...`), whose fields read empty; fill it and `write p` and it is made
  under the shared key (a member that joins by its id has the id ready). A name that is not a member of one of the record's sets is
  `field.unknown`, naming the members; the name is matched ignoring case. A member needs no function in a formula: `credit.ceiling`
  follows it like a ref ([catalog.md](catalog.md)).
- **A file with no described fields stays positional**: `r = read(scratch, id)` then `r<1>`.
- `order.odate + 30` is refused where the compiler sees a date (`add_days(order.odate, 30)`; `days_between(a, b)` is the distance),
  a date is compared with a date, not with `20000`, a column (`order.lines.qty > 5`) or a list field (`order.tags = 'red'`) is many
  values, so the test says which (`any`, `every` and `no`: see "Loops over data and the quantifiers"), `order.id = 'X'` is refused (`write
  order to 'X'`), and `order<3>` on a file that has field names is refused (write `order.status`). `wmv basic check FILE --catalog
  CATALOG.json` (the saved `WebMV catalog show --db DB --format json`) does all of this offline; `WebMV basic run` stops with the same
  words when the kind was not known.
- `x is invalid`, `x is not invalid`, `x is empty`, `x is not empty` test the value itself (they are `1` or `0`); `x..original` is the
  text an Invalid value kept.
- **`transaction ... end transaction`**: reaching `end transaction` commits every write inside; `rollback` undoes them and leaves the
  block; an error leaves it undone; `return`, `exit` and `continue` commit on the way out; a block inside another joins it (nothing
  commits until the outer `end transaction`, and a `rollback` in the inner one undoes and leaves both). A `write` or `delete` inside
  the block that meets a record another session holds **waits** for it, up to the lock wait (5 seconds, as a lock request of the
  API); if the other session lets go in time the write goes on and the block commits as usual. If it does not, the write raises
  `sys.lock.timeout` (catch it with `catch 'sys.lock.timeout'`; a bare `catch` does not take it, because `sys.*` codes are caught
  only by name - see Two families of error codes) and every write of the block is undone. Inside a block, `sys.lock.refused` is
  raised at once only for a lock that can never be granted: two sessions each waiting for a record the other holds (a deadlock).
  Outside a `transaction` block, a write that meets a record another session holds is refused at once with `sys.lock.refused`.
- Reserved: the words of the language (`session`, `term`, `form`, `catalog`, `if`, `write`, `delete`, `add`, `remove`, `transaction`,
  `any`, `every`, `no`, `by`, `to`, `in`, `is`, `where` and the other statement words) cannot be the name of a variable, constant,
  routine or module, and neither can the name of a catalog file (`orders = 5` is refused; `catalog.orders` reaches the file).
  `wmv basic describe --format json` lists them (`reserved_field_names`, `reserved_file_names`, `reserved_program_names`).

### Loops over data and the quantifiers

`for each` walks the rows of a file (in id order), the ids a `select(...)` gave, a list field, or a group's rows. The row is the
loop's variable: `order` is the record, `line` is the row of a group, and `order.status` and `line.qty` read them as above.

```
limit = 80
for each order in orders where order.amount > limit by order.odate desc
   print order.id : ' ' : order.customer.name
next order
```

- **`where`** is the one condition language of the query sentences, with BASIC's names: a bare name is the **program's variable**
  (`limit`; its value is taken once, before the loop starts), a field is reached through the loop's record (`order.status`), so adding
  a field to a file never captures a variable. A bare name that is a field (`status = 'OPEN'`) is refused naming `order.status`. A
  `where` holds fields of the record and of the refs it follows, literals, the program's values, and **`safe` functions** (the
  library's pure ones, and a program's own `safe function`): `today()`, `read(...)` and the like are refused naming `safe`, so the
  condition can always be run by the query engine and use an index. **`by KEY [desc]`** orders the rows (several keys with commas;
  numbers as numbers, dates as dates, text by the collation; equal keys keep id order). The rows are chosen before the body runs, so
  the body can write the very rows it walks.
- **Two shapes, by what the call gives back.** A *filter* of rows is written `NAME in COLLECTION where FILTER`: the loop above,
  `ids = select(order in orders where order.status = 'OPEN')` (a list of ids), `count(line in order.lines where line.qty > 3)`
  (`0` of none). A *value over rows* is written `EXPR for NAME in COLLECTION [where FILTER]`: `sum(line.qty * line.price for line
  in order.lines)`, `any(line.qty > 10 for line in order.lines)`, `every(line.qty > 0 for line in order.lines where line.shipped)`,
  `no(line.price = 0 for line in order.lines)`. The name lives only inside the brackets and may not be one the program already uses
  (`line` shadowing a variable is refused naming `shadow`). `any(line in ... where ...)` and `every(line in ... where ...)` are
  refused naming the value form; inside the brackets it is `for`, never `for each`.
- **Over no rows**: `count` and `sum` are `0`, `any` is false, `no` is true, and **`every` is false** (as the query's `EVERY`; a
  reader used to `all([])` being true should note it).
- **A list or a column in a comparison says its quantifier**: `any order.tags = 'red'`, `every order.lines.qty > 0`, `no
  order.lines.shipped = false` - a prefix word on ONE comparison, lower than `=`, so `if any order.tags = 'red' and order.amount >
  50 then` reads as written. The bare form (`order.tags = 'red'`) is refused naming them where the kind is known, and is
  `value.wrong_kind` naming them when it only runs. `sum(order.lines.qty)`, `join(order.lines.product, ',')`, `count(order.tags)`
  and `order.lines..count` work on a column or a list as they do on any list.
- **The words of a condition**: `x like 'A%'` (`%` any run, `_` one character, `\` for a literal one), `x matches regex 'a+'` (a regular
  expression, found anywhere in the text unless it is anchored with `^` and `$`), `starts_with(x, 'A')` (no pattern), `x is empty`,
  `x is invalid`, each also with `not`. A bare `matches` is refused naming `matches regex`.
- **What the body may not do**: assign the `for each` variable, or `remove` from the collection being walked, is a compile error
  ("select first, then remove": take the ids with `select(...)`, then walk them). `select f to 2` and `readnext id from 2` are
  refused naming `for each`; `getlist 'x' to 2` and `savelist 'x' from 2` naming a saved query.

### Names computed while the program runs

Sometimes the field, the file or the form control is only known when the program runs: a report that takes the field to sort by
from a screen, a loop over every file of a list. Only **names** are computed, never code, and each in a form the language already
has - `{}` after a value means "the member whose name this value holds", as `cfg{'size'}` already does for a collection:

| To reach | Written (checked when compiling) | Computed (checked when running) |
|---|---|---|
| a field | `order.amount` | `order{f}` |
| a path | `order.lines[2].qty`, `order.customer.name` | `order{'lines'}[2]{'qty'}`, `order{'customer'}{'name'}` |
| a file | `read(orders, id)`, `for each r in orders` | `read(catalog{fname}, id)`, `for each r in catalog{fname}` |
| a file's field names | the catalog | `catalog{fname}..fields` (a list in catalog order: `name,country,vat_rate`), `catalog{fname}..fields..count`, `catalog{fname}{'lines'}..fields` (a group's members) |
| a form control | `form.qty_1.value` | `form{'qty_' : i}.value` |
| names in a query | `execute 'LIST orders BY odate'` | `execute $'LIST {fname} BY {sort_field}'` |

```
order = read(orders, 'O1')
f = 'status'
order{f} = 'PAID'
for each field_name in catalog{'customers'}..fields
   print field_name
next field_name
lim = 80
execute 'LIST orders WHERE amount > :limit' using limit = lim
```

`order{f} = 'PAID'` is `order.status = 'PAID'`, with the same type check when the record is written.

- **A computed name is only a name.** Its value must be letters, digits and `_` and must exist; it matches as a written name does
  (ignoring case, the catalog's spelling in messages). Otherwise the run stops with **`name.invalid`**, **`file.unknown`** or
  **`field.unknown`** (the message names the nearest: `amout` - did you mean `amount`). All three are registry codes, so a bare `catch
  as err` takes them. A path is read and assigned the same way (`order{'lines'}[2]{'qty'} = 9`); the keys of a plain collection are
  not matched ignoring case.
- **The person's rights apply unchanged.** `order{f}` of a field the person may not read is masked or refused exactly as `order.taxid`
  is, and `catalog{fname}` of a file outside a narrowing grant is `permission.denied` (data `reason: "grant"`).
- **Queries.** An interpolated sentence written directly in `execute` is not built-up text when **every `{...}` stands where the query
  language expects a name** (a file, a field, a saved list): the compiler reads the sentence with its holes and checks that. A `{...}`
  where a value goes (`WHERE amount > {lim}`, a quoted text, `LIMIT {n}`) is refused (B0256) naming `using`: values reach a sentence as
  parameters, `:limit` in the sentence and `using limit = lim`. A sentence built in a variable first (`s = $'LIST {fname}'`, then
  `execute s`) is built-up text, and stays B0141 in code the API can reach. The first word of a sentence is never computed.
- **Not computed**: the program's own variables, functions and modules, and `..` members (`order..{x}` is a compile error). In a
  formula no computed name is allowed at all, so a stored formula is recomputed when its inputs change.
- **The cost of being compiled, said where it is paid.** A written name is checked when the program compiles, a computed one only when
  it runs. The language server marks each `{...}` with a hint ("checked when the program runs"), and `wmv basic check` counts them:
  `3 places checked when the program runs` in the text form, one finding of severity `info` (code `B0257`) in JSON. `form{...}`
  compiles in any program and is checked when the program runs in a form; elsewhere it stops with `form.unavailable`.

### Dates and money have types

Values read from a typed field remember what they are. `ADD_DAYS(date, days)`, `DAYS_BETWEEN(a, b)`, `ISO_DATE(n)` and `DAY_NUMBER(iso)`
do date arithmetic; the old habit of adding a number to a day number is refused instead of giving a wrong answer:

```
print 'plus 30 days: ':add_days(d, 30)
print 'days between: ':days_between(add_days(d, 30), d)
```

```
plus 30 days: 20260501
days between: 30
```

**The tags are enforced.** A value read from a `date` field is a date, not a number. Arithmetic on it, or a comparison with a plain
number, stops the program with a message that says what to use:

```
x = d + 30
```

```
value.wrong_kind: a date value is not a number: use add_days to add days, days_between for the days between, day_number and iso_date to convert at line 4 of tags2
```

```
if d > 20000 then print 'compared'
```

```
value.wrong_kind: comparing a date value with the plain number 20000: convert it with DAY_NUMBER or ISO_DATE at line 7 of tags
```

Compare dates with dates, or convert first: `if day_number(d) > 20000` works.

Money is never rounded for you. Writing more decimals than the field's scale is a run-time error that says so:

```
r<3> = 19.999
write r to orders, 'O1'
```

```
sys.data.scale: field 3 (AMOUNT) of ORDERS holds 2 decimal places; "19.999" has more, and wmv never rounds money silently: ROUND it first at line 4 of tags3
```

A number with fewer decimals, such as `5`, is stored with the field's scale (`5.00`) when the field is `checked`.

## Additions to the language (all optional)

These are new words and forms for your own programs. **None of them changes a program written without them**: old code compiles to
the same thing and means the same thing. Each is on `wmv basic describe --format json` (and so in the editor and the AI reference), and each
refusal below is a compile error with a code (`wmv basic explain B0165`). The examples are programs that were run; the output
shown is what they printed.

### Routines: `function`, `subroutine`, `shared`, `byref`

A routine is written the one way, anywhere in a program or a module, and closed by its own word:

```
total = 0
call bump(5)
call bump(7)
print total                                   // 12
print with_vat(100)                           // 120

subroutine bump(n)
   shared total                               // the program's variable; every other name assigned here is the routine's own
   total = total + n
end subroutine

safe function with_vat(x) as number           // a safe function has no effect: it uses its arguments and the pure functions only
   return x * 120 / 100
end function
```

- **Locals by default.** A routine's assigned names are its own: a routine that sets `x` leaves the caller's `x` alone. `shared NAME[,
  NAME]` at the top of a routine reaches the program's (or the module's) variables. A program's variable that a routine only READS,
  without `shared`, is a compile error naming `shared` (B0244).
- **A function returns on every path** (`return value`); a path that reaches `end function` without one is B0195. `as TYPE` after the
  parameters says what it returns. A subroutine closes with `end subroutine`, never with `return` or a bare `end` (B0240); `local
  subroutine`, `local function` (B0241) and a trailing `pure` (B0242: write `safe function`) are gone.
- **Arguments go by value.** With `byref` on a parameter, the value the routine leaves in it is handed back to the caller's variable
  when the routine returns (copy in, copy out: the routine works on its own copy, and the variable is given it as the routine ends; a
  routine that throws or is stopped hands nothing back). The caller must pass a variable: an expression, a literal, `(x)`, a field
  of a record (`rec<2>`, `order.qty`) or a list element is B0165. It has no default (B0169). A `function` may take `byref` just
  as a subroutine does - `v = getnext(p)` leaves the function's answer in `v` and what it set `pos` to in `p`, stored as the call
  returns: `y = x + f(x)` uses the old `x`, `y = f(x) + x` the new, and `x = f(x)` leaves the answer in `x`; `call f(p)` runs the
  function, hands back its `byref` parameters and drops its answer. A `safe function` may not take `byref` (B0277): it changes
  nothing but the value it returns. `byval` is a word you may write before any parameter of a routine (not of an `api` one, B0169)
  to make the passing plain to the reader: it means what an unmarked parameter means, and a written mark always decides that
  parameter; `byval byref` on one parameter is B0279. `in`, `out` and `inout` stay gone outside an `api` routine (B0243). The same
  variable passed twice in one call, with at least one of the positions `byref`, is the warning B0278: the first `byref`
  parameter's value is the one kept, and a position that goes by value never changes the variable.
  A routine of a `use`d module that is written as a whole-file `subroutine name(...)` or `function name(...)` follows the same rule
  (by value, `byref` per parameter, locals by default): it is closed to its caller both ways - a name it assigns is its own, a name
  it only reads that is not a parameter is not the caller's, and what the module's other routines reach with `shared` is one
  variable of the module, not the caller's. A parameter handed on to a `byref` parameter in the same file (of a subroutine or a
  function), used as a `for` control variable or set through a field (`k<2> = ...`) counts as assigned for B0254, which asks for
  `byref` - for a whole-file function as for a subroutine, never for a parameter written `byval`.
- **A routine may not take the name of a built-in function** (B0247) or the name of an enum, a constant or a variable (B0248).
- **A `safe function`** that is given a record must type it (`safe function vat(o as orders) as number`: B0249).
- **What a `safe function` may do is a list of what is allowed** (DF-50; anything not on the list is refused, one code, **B0274**, with
  three messages). It may hold: an assignment to a name it owns (its parameters, the names it assigns, its `local`s and loop
  variables), `local`, `const`, `if` (every form), `begin case`, `for` over a counter, `for each` over a list it owns or was given,
  `exit` and `continue` in those, `return`, `throw`, `try` ... `catch` ... `finally`, `add`, `remove` and comments. It may call the
  built-in functions that touch nothing (text, numbers, dates, lists: the one list a formula and a `where` use too) and other
  `safe` functions. With the catalog it may read the fields of a record handed to it (`o.total`); it may not call a clock function
  (`today()`: take the value once and pass it in), follow a ref out of the record (`o.customer.name`), read a file, read `session.*`
  or an `@` variable, call `has`, or call anything of yours that is not `safe`. The three messages say which kind: **"statement"**
  (a `shared`, `print`, `call`, `execute`, a file, lock, transaction or operating-system statement), **"call"** (a function that is not
  allowed, `read(...)`, `rnd()`, `env()`, `today()` ..., or a routine of yours that is not `safe`) and **"read"** (a name it does not
  own: a program's `shared` variable, a record of a file, a ref's far side, `session.*`). The fix is the same each time: pass the value
  in as an argument, or make the called function `safe`.
- **Only `where` and a formula are safe-only.** The keys of `for each ... by KEY` and the value forms of `sum`, `any`, `every` and `no`
  (`sum(line.qty * line.price for line in order.lines)`) are ordinary expressions: they may call any function, once for each row in row order before the body runs. A
  `safe` function is demanded where the expression is evaluated for a filter (`where`) or as a computed field, and nowhere else. At run time a `safe` function that nevertheless reaches a file, a record, the operating system or
  a routine that is not `safe` stops with **`sys.safe.violation`**, which no `try` and no bare `catch` takes - the compile check and
  the run guard together mean a `where` never has an effect.
- **A program deployed before the allow list** keeps running. A deployment promoted before DF-50 is rebuilt with the checker of its own
  day: a `safe function` the new rules refuse but the old ones let by is the warning **B0282** (listed with the program's problems, never
  held, one DATABASE audit entry for each program and each module), and it runs exactly as it did, without the run guard, until it is
  made safe and deployed again. A new deployment, `wmv basic check` and the first promotion of a version are strict.

### Default values and named arguments

```
subroutine ship(order_id, speed = 'STANDARD', insured = false)
   print order_id:' ':speed:' ':insured
end subroutine
```

```
call ship('A1')
call ship('A2', insured = true)
call ship('A3', speed = 'AIR', insured = true)
```

```
A1 STANDARD 0
A2 STANDARD 1
A3 AIR 1
```

A default is a **constant expression**: a literal, `true` / `false`, the marks, another constant or an enum member, `-` `+` `*`, and
`:` inside parentheses (anything else is B0166). **`name = expr` at the top level of an argument list is always a named argument**
(`pair(a = 5, b = 6)` gives `5-6`; a comparison passed as an argument is written in brackets, `f((a = b), 0)`); the names can come in
any order. When the called routine is known to the compiler (a routine of the same file or of a module, a program of the
project or of the deployment) it checks the call: an unknown name is an error with the closest parameter (`INSURE is not a parameter
of SHIP (did you mean INSURED?)`), a positional argument may not follow a named one, a parameter may not be given twice, and a
parameter without a default must be given (B0167). A routine with no defaults called without names keeps the old rule: the count is
checked when the call runs. `ARG_PRESENT(parameter)` is false for a parameter the caller left out, even though it has a default.

If the called program cannot be found when the caller is compiled, `name = value` in a call is what it always was, a comparison;
a name that is not a variable is then the usual "read but never assigned" error.

### `BEGIN CASE` on a value

```
begin case n
   case 1 to 4, 7        // a range (both ends included) and a list
      print 'low'
   case is > 100         // IS with = <> < > <= >=
      print 'big'
   case 'A', 'B'
      print 'a letter'
   case else
      print 'other'
end case
```

The value after `BEGIN CASE` is worked out once; the first `CASE` that matches runs. The bare `BEGIN CASE` with a condition on each
`CASE` is unchanged, and now also accepts `CASE ELSE` (the same as `CASE 1`).

### Strings with expressions inside: `$'...'`

```
print $'Order {id} total {format(total, decimals = 2, width = 8)}'
print $"{{braces}} are {n + 1}"
```

Text with an expression in each pair of braces, joined as `:` would join it; `{{` and `}}` are literal braces. Use either quote
(`$'...'` or `$"..."`); the other quote may be used inside the braces. An unmatched brace is an error (B0020), empty braces too
(B0021), and the braces hold exactly one expression (B0022). A string without the `$` is never read this way.

### `TRY ... CATCH ... FINALLY`

```
try
   print 'working'
   throw 'shop.oops', 'out of stock'
catch 'shop.oops' as err
   print 'caught ':err.code:' ':err.message:' (line ':err.line:')'
finally
   print 'always'
end try
```

`catch 'code' as err` takes the error whose code is `code` (or begins with `code` and a dot: `catch 'record' as err` takes every
`record.*`) and puts it in `err`, a value with **`err.code`, `err.message`** (never empty), **`err.field`** (the field a
`record.invalid` or a `field.unknown` is about, in the catalog's spelling; empty otherwise) and **`err.line`** (the line of the
program that raised it). `@exception` and an unquoted `catch record.missing` are gone (B0246: `wmv basic convert` writes the new form).

**Two families of error codes.** `sys.*` is the program's own mistakes (a wrong call, an endless recursion: `sys.limit.call_depth`); the
registry's codes (`record.missing`, `record.invalid`, `field.unknown`, `permission.denied`, `collection.no_element`, `value.not_number`,
`value.not_date`, `value.wrong_kind`) are what the data and the system answer. **A bare `catch` (or `catch as err`) takes the registry's
family and `value.*`, never `sys.*`**: a program's mistake still stops the run, unless a `catch` names it, `catch 'sys.*' as err` (a job
runner's last resort) or `catch 'sys.limit.call_depth' as err`. `x + 1` on text is `value.not_number`; `add_days` of text that is not a
date and `s..year` are `value.not_date`; a bare comparison of a list with one value and arithmetic on a date met while running are
`value.wrong_kind`, naming `any` or `add_days`.

**`throw 'code', 'message'`** raises a developer's own code. It may not begin with `sys` or with the first word of a code WebMV raises
(`record`, `field`, `file`, `permission`, `value`, `collection`, `query`, `auth` ...), so a program cannot forge `permission.denied`: a
literal that does is B0245, one built while running is `throw.forged_code`. The project's own word is the convention (`shop.credit_limit`).

`FINALLY` runs on every way out of the block: normal end, a `CATCH`, an error nothing catches (it runs, then the error goes on), and
`RETURN`, `EXIT` or `CONTINUE` out of the block (the blocks it passes out of run innermost first). A jump to a label (`GOTO`, `RETURN TO`)
out of a `TRY` that has `FINALLY` is an error (B0171). Errors that end the run (a limit, a cancel, `STOP`) do not run it. A
`try` closes with `end try`.

### `LOCAL` variables and types

```
local total = 0, line_count as integer, price as number(2) = 9.5
```

`LOCAL` names belong to the routine (in a program it just declares, and gives the name its type); every routine's assigned names are
its own anyway, so `local` is for typing a name. `AS` goes after the name it types. There is **one type vocabulary, the
catalog's**, for typed locals, for the parameters of every routine and for API subroutines: `TEXT`, `NUMBER`, `NUMBER(n)`,
`INTEGER`, `DATE`, `TIME`, `DATETIME`, `BOOLEAN` and `JSON` (`subroutine s(qty as integer)`). The older spellings `STRING`,
`DECIMAL(n)` and `LIST` are compile errors (B0205) that name `TEXT`, `NUMBER(n)` and `JSON`; `wmv basic convert` rewrites them.
A typed variable refuses a value of the wrong kind **when it is assigned**, with a run-time error that names the variable and
the type, and never converts silently (an [Invalid value](#formats-parsing-and-invalid-values) is data, not a wrong kind, and is
kept):

```
local qty as integer
qty = 'abc'
```

```
sys.program.datatype.mismatch: QTY is declared AS INTEGER but was given the text "abc" at line 2 of typed
  called from typed line 2
```

A `DATE` accepts a date or `YYYYMMDD` (or ISO `YYYY-MM-DD`) text and then behaves as a value read from a `date` field (`d + 1` is
refused, as always); a `DATETIME` takes a datetime or `YYYYMMDDHHMMSSCC` (or ISO `YYYY-MM-DDTHH:MM:SS`) text; `NUMBER(2)` takes a number with at most two places (never rounds)
and keeps them (`3` becomes `3.00`), `NUMBER` alone takes any number as it is; `BOOLEAN` takes `true`, `false`, `1` or `0` and keeps a boolean (a collection shows it as JSON `true` / `false`);
`JSON` takes a collection, a list or JSON text. A variable with no `AS` stays as dynamic as ever.

### `ENUM` and `CONST`

```
enum status
   open, paid, shipped = 10, closed     // 0 1 10 11
end enum
const rate = 0.2
if s = status.paid then print 'paid'
```

Members count up from 0 unless given a value (an integer constant) and are used as `name.MEMBER`. Both are resolved when the
program is compiled; assigning one is an error (B0170). They can be used in defaults, `CASE` and anywhere a value goes.

### More library functions

| Function | Result |
|---|---|
| `SPLIT(s, sep)` | a list of the pieces (the separator is not empty); `JOIN(list, sep)` is its inverse (a dynamic array joins too) |
| `STARTS_WITH(s, prefix)`, `ENDS_WITH(s, suffix)` | 1 or 0, case-sensitive, by characters |
| `REPLACE(s, old, new)` | every occurrence replaced (the same as `CHANGE`); the five-argument `REPLACE` of a dynamic array is as it was |
| `MIN(a, b ...)`, `MAX(a, b ...)` | the least / greatest of two or more numbers, exact decimals (`MIN` and `MAX` of two numbers existed) |
| `CLAMP(x, lo, hi)` | `x` held between the limits (an error when `lo` is above `hi`) |
| `COALESCE(a, b, c ...)` | the first argument that is not empty |
| `ADD_MONTHS(d, n)` | a date `n` months on (the day moves back to the end of a shorter month: 31 Jan + 1 is 28 Feb) |
| `YEAR(d)`, `MONTH(d)`, `DAY(d)`, `WEEKDAY(d)` | parts of a date; `WEEKDAY` is 1 for Monday to 7 for Sunday |
| `FORMAT(d, 'yyyy-mm-dd')` | a pattern: `YYYY` `YY` `MMMM` `MMM` `MM` `DDDD` `DDD` `DD` replaced (any case, English names), other characters kept (`DATE_FORMAT` is refused, B0261, and `wmv basic convert` writes `format`) |
| `NFC(s)` | `s` in Unicode normalisation form NFC (a letter and its combining accent become one character): the form record ids are kept in |

Dates are `YYYYMMDD` text (or ISO `YYYY-MM-DD`, which means the same) or date values; a day number is refused (`DAY_NUMBER` and
`ISO_DATE` convert, and `ISO_DATE` gives the stored `YYYYMMDD`). Text counts characters,
numbers are exact decimals, as everywhere.

### Collections and lists

```
cfg = collection { name: 'wmv', tags: ['a', 'b'], size: 3 }
cfg{'size'} = cfg{'size'} + 1
for each k, v in cfg
   print k:'=':v
next k
```

```
name=wmv
tags=["a","b"]
size=4
```

A collection or list is JSON text carrying a `json` tag (so `jparse(text)` turns text into one, and a collection written as text
is the JSON the storage uses): `COLLECTION { key: value, ... }` (keys are names, lower case, or quoted strings), `[a, b]` or
`LIST(a, b)`. A quoted value is text, a bare number a number, `true` / `false` booleans (JSON `true` and `false`, kept when the value is read
into a variable and written back), and another collection or list nests. A bare key keeps the case it is written in (`userName:`
is the key `userName`; `c{'username'}` is another key), as every data key does. A JSON `null` read from a collection or list is a
**null**: it shows as empty text, `is_null(x)` is 1 for it, and writing it back writes `null` again, so a round trip does not turn
it into `''`; `x is empty` is true for both. A null is data, so anything computed from it is an [Invalid value](#invalid-values) (`x + 1` is Invalid with the original text `''`, counted in the run's Invalid tally) and the run goes on.
`c{'key'}` reads an element (`c{'tags', 2}` goes down a path; a position counts from 1), `c{'key'} = value` sets one (a new
name is added; a list takes the next position), `ADD list, value` appends, `COUNT(c)`, `HAS(c, key)` and `KEYS(c)` (the names as a
dynamic array) inspect it. Reading a missing element, or using text where a collection is needed, is a run-time error
(`collection.no_element`, `sys.collection.not_a_collection`) - never an empty answer. A line of a literal may break only after a
comma.

### `FOR EACH key, value` and naming the loop to leave

`FOR EACH key, value IN collection` walks a collection's names and values (a list's positions and items); `FOR EACH v IN s` still
walks a dynamic array. In nested loops `EXIT FOR` and `CONTINUE FOR` act on the nearest `FOR` (or `FOR EACH`), `EXIT LOOP` and
`CONTINUE LOOP` on the nearest `LOOP`, and `EXIT FOR i` / `CONTINUE FOR i` on the `FOR` whose control variable is `i`; naming a loop
that is not open is an error (B0172). Plain `EXIT` and `CONTINUE` take the innermost loop of either kind, as before.

## One way to write each thing

The language has one spelling for each operation. The older spellings are **compile errors that name the one to write**, and
`wmv basic convert PATH... [--write] [--format json]` rewrites a program to the current language (without `--write` it only shows
the edits; what it cannot rewrite with certainty it lists with the file, the line and the reason, and leaves alone; the result is
checked, and a rewrite that makes the program gain an error of its own is not written). With `--catalog FILE` (the saved `wmv catalog
show --format json`) the converter also renames the positions of described files (`order<2>` becomes `order.order_date`).

| Write | Instead of |
|---|---|
| `print` | `CRT`, `DISPLAY` |
| `* text` or `rem text` at the start of a line, `// text` after code | `!` as a comment, `;*` |
| `=` `<>` `<` `>` `<=` `>=` `matches` `:` `and` `or` `**` | `EQ NE LT GT LE GE # >< #> #< =< =>`, `MATCH`, `CAT`, `&` `!` `ANDALSO` `ORELSE`, `^` |
| `upcase(a) = upcase(b)` | `a ~= b` |
| `fmt(x, 'R2')` | `x 'R2'` (a format after a value) |
| `stop`, `throw`, `return` | `ABORT` (`CHAIN` and `ENTER`: write `call`) |
| `case else` | `CASE 1` as the default |
| `execute 'sentence'` | `execute query 'sentence'` (B0159) |
| `call name(args)` | `execute command name with args` (B0160) |
| `const name = value` | `EQUATE name TO value` |
| `min max len jparse env idiv replace sort` | `minimum maximum length jsonparse getenv div pwr change swap sortl sorts dsort` |
| `format(x, decimals = 2, width = 10)` and the named formats; `parse(text, 'date')` | `fmt(x, 'R2#10')`, `x 'R2'`, `oconv(x, 'D4/')`, `iconv(x, 'D')` |
| `fm` `vm` `sm` `tm` `true` `false`, `today()`, `now()`, `session.user` `session.database` `session.language` | `@fm` `@vm` `@sm` `@tm` `@true` `@false`, `@date` `@time` `@day` `@month` `@year`, `@logname` `@who` |
| `occurrences(s, part)`, `count(x [, mark])` (elements) | the two-argument `count(s, part)` |
| `mod(a, b)` (the sign of the divisor) | `rem(a, b)` |
| `'O''Brien'` or `"O'Brien"` | a string in backslashes, `\O'Brien\` |
| one spelling for a name, in lower case | `Total` and `total` in one program |
| `use module` | `$include` and `$insert` |
| `text` `number` `number(n)` `json` | the types `string` `decimal(n)` `list` |
| `replace_at(s, f, v, sv, new)` | the 5-argument `replace` |
| `s<f, v, sv>` | `extract(s, f, v, sv)` |
| `left(s, n)`, `mid(s, start [, n])`, `right(s, n)`, `field(s, d, i, n)` | `s[1, n]`, `s[start, n]`, `s[n]`, `s[d, i, n]` |
| `find(list, value [, mark])`, `insert_sorted(list, value [, order])` | `LOCATE` |
| `subroutine ... end subroutine` with `call` (the program's names it uses in a `shared` line) | `GOSUB`, `ON ... GOSUB`, labels, `local subroutine`; `GOTO` is gone (use `loop`, `exit`, `continue`, or a routine) |

- **`and` and `or` stop at the first answer**: the right side is worked out only when it can change the result. `0 and f()` does not
  call `f`. (`ANDALSO` and `ORELSE` did this already; the converter turns them into `and` and `or`, and lists each old `AND` / `OR`
  whose right side calls a function of its own.) Mixed `and` / `or` without parentheses stays an error (B0120).
- **`//` starts a comment** after code; it was integer division, which is `idiv(a, b)`. A `//` that is followed by a single number
  or a bracket is flagged (B0192): it reads like a division. A word or sentence (`x = 1 // total`) is an ordinary comment.
  `wmv basic convert` never rewrites a `//` (it is the comment now, and a rewrite would turn real comments into division); it
  lists the flagged line for a person to decide.
- **Old code whose meaning changed in batch 2c** still compiles, so `wmv basic convert` cannot rewrite it; it **lists** each one
  (kind: `mod / rem sign`, `PRECISION`, `text order`, `collection key case`): a `mod` or `rem` with a negative operand it can see;
  every `PRECISION n` (it sets only how many places a computed number shows, and arithmetic no longer rounds each step: write
  `round(x, n)` where the rounding was wanted); an ordering comparison (`<` `>` `<=` `>=`) with a text literal (text now orders by the
  collation, not by character code); and a bare collection key written with capitals (it was folded to lower case).
- **`env(name)`** (the kept name of `getenv`) reads a variable of the WebMV process, but only `TZ`, `LANG` and `LC_ALL`, which hold
  no secret; any other name answers an empty text, as an unset variable does, so a program cannot look around the environment.
- **`call` runs a subroutine** of the same file: `call show`, `call bump(n, 5)`. A labelled block that was only entered by
  `GOSUB` and left by `RETURN` becomes `subroutine name ... end subroutine` with a `shared` line naming the program's variables it
  uses (it saw them all, as the block did; a routine's other names are its own now); an
  `ON x GOSUB a, b, c` becomes a `begin case x` that calls each (an out-of-range value goes to the first or last, or to `case else`
  when the statement had `ELSE`). A `GOTO` to an **exit block** - a label reached only by plain `goto`s (and by running into it)
  whose block ends in `stop`, `end` or `chain` with nothing jumping into its middle - becomes a subroutine that ends in `stop`
  (a final `end` is written `stop`), each `goto` and the fall-through a `call`. Listed for a person: code that runs on into a
  label, a label that is also a `GOTO` target, `RETURN TO`, every other `GOTO`.
- **An `else` on its own line** continues the one-line statement just before it (`if c then stmt`, `write`, `delete`, `execute`,
  `select...`, `read...`, `readnext`, `locate`, `open`, `lock`) - the MultiValue meaning - when no block `if`'s THEN part is open
  around it; it is the warning **B0275** (easy to misread). Inside the THEN part of a block `if` a bare `else` after an ordinary
  statement is the block's own, and right after a one-line `if` it could be either one's, so there it is the error **B0275**:
  write the inner `if` as a block. `wmv basic convert` reads the old program the MultiValue way and writes the block form.
  The converter never changes what a program does: dropping the `end` before an `else` also writes a last one-line `if` as a block;
  a last statement that could take the `else` (`write`, `delete`, ...) makes it leave `end else` and say which statement; and a
  rewrite that would leave a statement it did not touch inside another block is not applied ("the rewrite would change the program's
  structure"). `wmv basic fmt` keeps such a THEN block a block, so formatting twice gives the same text.
- **`CRT` and `PRINT`** went to different places only with headings, pages and print units; a program that uses those is listed.
- **`LOCATE`**: `locate x in list setting p then ... else ...` becomes `p = find(list, x)` and `if p <> 0 then ... else ...`; a
  sorted `LOCATE` whose position is used on a miss becomes `p = insert_at(list, x, order)` (the place `insert_sorted` would put it)
  and `if find(list, x) <> 0`. `find` gives 0 when the value is absent; with the field of a record as the list
  (`rec<2>`) the mark is `vm`.

```
l = ['b', 'd']
l = insert_sorted(l, 'c')                  // ["b","c","d"]
print find(l, 'c')                          // 2
print today() between '2026-01-01' and '2026-12-31'
if state in ('WA', 'OR') then print 'west'
```

### `between` and `in`

`a between low and high` is true when `a` is at either end or between (`not between` for the other way). `a in (x, y, z)`,
`a in list` and `a not in ...` are true when `a` equals one of them; `list` is a list value or a dynamic array (each field or value).
They compare by kind, **exactly as `=` and `<` do** ([next section](#one-comparison)); they bind like the comparisons. Inside a query
sentence `between` and `in` keep the query meaning.

### One comparison

`=` `<>` `<` `>` `<=` `>=`, `between`, `in`, `find`, `begin case` and `sort(list, 'text')` use **one** comparison, by the kind of
the values:

- **numbers as numbers**: `'10' < '9'` is false, `10 = '10.0'` is true (both sides are written as numbers);
- **dates as dates**: a date against text reads the text as a date (`'20200101'`, or ISO `'2020-01-01'`, converted to the stored
  digits first, so a literal written in the ISO form means the same); text that is not a date is **data**, so it has no order with a
  date: every test (`=` `<>` `<` `>` `<=` `>=`, `between`, `in`, `find`) is false, as with an Invalid value, and the run goes on. A plain
  number is no date (`value.wrong_kind`, naming `add_days`), never a text comparison by accident;
- **text by the Unicode collation, in NFC**: `'apple' < 'Zebra'` is true and so is `'apple' between 'A' and 'Z'`; `a` comes before
  `A`; `é` written as one character and as `e` with an accent is **one** text (`=` is true, `in` and `find` find it). Two texts
  that differ only in characters the collation ignores (the marks `fm`, `vm`) are still different texts.

An empty value comes before every other and equals only another empty value, so `'' = 0` is false. The order of **code points** is
`sort(list, 'code')`, and `compare(a, b)` (a function of its own) compares by code points. An Invalid value matches no test.

```
print 'apple' < 'Zebra'
print 'apple' between 'M' and 'Z'
print 'caf' : char(233) = 'cafe' : char(769)
l = 'x' : fm : 'B' : vm : 'c'
print find(l, 'c') : ' ' : ('c' in l)
print '10' < '9'
```

```
1
0
1
3 1
0
```

### Empty, null and zero

`'' = 0` is false and stays false: an empty field is not a number. Ask `x is empty` (true for the empty text and for a null; `is_empty(x)` is refused, B0262). `num(x)` is
1 when `x` is written as a number, and **`num('')` is 0**; arithmetic still reads the empty text as 0 (`'' + 1` is 1), as it
always did, so a program that must tell "no value" from "0" tests `x is empty` first.

### Counting

- `count(x [, mark])` counts the **elements** of `x`: those of a collection or a list, or the pieces of a dynamic array cut at the
  mark (`fm`, `vm`, `sm` or `tm`, written as the constant). With no mark a dynamic array is cut at `fm` and `vm`, as `in` and `find`
  cut it. Empty text has none: `count('', vm)` is 0, and `count('a' : vm : 'b', vm)` is 2 (the mark occurs once: one fewer).
- `occurrences(s, part)` counts how often `part` occurs in `s`, not overlapping (`occurrences('banana', 'a')` is 3).
- The old `count(s, part)` is a compile error (B0208) naming `occurrences`; `wmv basic convert` rewrites every old call, exactly.
- `find(list, value [, mark])` cuts a dynamic array as `in` does when no mark is given, and compares as `=` does.

### `mod`

`mod(a, b)` is the one remainder function and its result takes the **sign of the divisor**: `mod(-7, 3)` is 2, `mod(7, -3)` is -2,
`mod(-7, -3)` is -1 and `mod(7, 3)` is 1. (`rem` is removed, B0189, and the old function took the sign of the dividend: `mod(-7, 3)`
was -1.) `wmv basic convert` rewrites `rem` to `mod` and lists every `mod` / `rem` with a negative operand it can see.

### Names and quotes

- A name has **one spelling, written in lower case**: `Total` and `total` in one program are refused (B0209) because two spellings
  read as two things; one name in a single case, whichever it is, is fine, and the formatter writes lower case. The converter writes
  each name in lower case. Data keys, record ids and the catalog's names are exact (a collection key `userName` is not `username`).
- A string is written in `'` or `"`; a quote of the same kind inside it is **doubled**, as in the query language: `'O''Brien'` is
  `O'Brien`. A backslash is not a delimiter: a string in backslashes is B0210 and the converter writes it in quotes.

### More checks at compile time

A duplicate `case` value (B0193); code after `return`, `stop` or `throw` in the same block (warning B0194); a function that can reach
its `end` without `return` (B0195); a condition that is a literal (warning B0196); the `for` variable assigned inside its loop (warning
B0197); a call of a routine of the file or the project with more arguments than it has (B0167). Each code is explained by
`wmv basic explain CODE`, with an example and the corrected one; `explain crt` says what replaces a removed word.
`wmv basic describe --format json` marks every statement and function `runs`, `not_yet_available` or `removed`, and the reference lists
what runs.

## Formats, parsing and Invalid values

Dates, times and numbers are **stored in one form** (a date `YYYYMMDD`, a time `HHMMSSCC`, a datetime `YYYYMMDDHHMMSSCC` in UTC)
and converted on the way in and on the way out. There are no code strings:
`parse` is the conversion in (what a person typed into the stored form), `format` the conversion out.

```
d = parse('11/23/2026', 'date')
print format(d, 'date.long')
print format(d, 'dddd d mmmm yyyy')
print format(1234.5, 'money')
print format(7, width = 4, fill = '0')
```

```
November 23, 2026
Monday 23 November 2026
$1,234.50
0007
```

**`format(value [, name or pattern] [, options])`**

| Named format | Writes |
|---|---|
| `date.short`, `date.long`, `date.iso` | `11/23/2026`, `November 23, 2026`, `2026-11-23` |
| `time.short`, `time.iso` | `3:05 PM`, `15:05:00` |
| `datetime.short`, `datetime.iso` | `11/23/2026 3:05 PM`, `2026-11-23T15:05:00` |
| `money` | the currency symbol, thousands separators, two decimals: `$1,234.50` |
| `number` | thousands separators, the decimals the value has: `1,234.5` |
| `percent` | a fraction as hundredths: `0.255` is `25.5%` |

A **pattern** is a date or time written readably: `yyyy yy mmmm mmm mm m dddd ddd dd d hh h mi ss am` (`mm` is the month, except
straight after an hour as in `hh:mm`, where it is the minutes; `mi` is always the minutes). `am` writes the locale's AM or PM
marker (`3:05 PM`; `午後` in Japanese), and **a pattern that has `am` is a 12-hour clock**: its `hh` and `h` run 1 to 12
(`format(t, 'h:mi am')` is `3:05 PM`, `12:30 AM` at 00:30, `12:05 PM` at 12:05); without `am` they stay 24-hour. Text that is
not a word of the pattern goes in double quotes: `'dd "am" mmmm'` writes `23 am November` in German, and `""` inside is one `"`.
Patterns are not case-sensitive (`AM`, `am` and `Am` are one token). `am` was not a word of a pattern before:
a literal pattern that holds the letters `am` outside quotes gets the warning `B0211` (`pattern.am`) from `wmv basic check` until 1 June 2027. The
`mmm` and `ddd` names are the locale's abbreviations (`nov.` in French, `Sept` in en-GB), and `mmmm` with no day in the pattern is
the stand-alone month name (Russian `ноябрь`, but `23 ноября` with a day). The **options** are `decimals = n`, `width = n`,
`align = 'left' | 'right' | 'center'` (numbers are right-aligned by default, text left), `fill = '0'` (one character; a space by
default; on money the zeros go between the symbol or sign and the digits: `$0012.50`), `thousands = true`,
`negative = 'minus' | 'parentheses'` (parentheses wrap the positive form in every locale: `($1,234.50)`), `currency`,
`currency_display` and `locale`. A value cut to fit its `width` loses its end (a fixed-width report column never grows). A
typed value formats by its type when no format is named (a `date` as `date.short`, a number as its places, without separators).

**Locales.** The conventions of a language and a country are data, generated from Unicode CLDR 49 (`wmv locales` lists the 450 or
so locales, `GET /api/v1/locales` too): the decimal mark and the grouping (`1.234,50 €`, `12,34,567.00` in en-IN), the minus,
the currency patterns and symbols, the names of months and days, the AM / PM markers and the date and time patterns of
`date.short`, `date.long`, `time.short` and `datetime.short`. A program formats and parses in the **system's locale**, the
setting `formats.locale` (`en-US` as delivered; changing it changes every program, and the answer to the change says so), unless
a call names one: `format(1234.5, 'money', currency = 'EUR', locale = 'de-DE')` is `1.234,50 €`, `parse('03/04/2026', 'date',
locale = 'en-GB')` is 3 April. A person's own locale (the studio's Language and formats) **never** changes what a program reads
or writes; `session.locale` gives it (when it has a table, else `formats.locale`) for a program that wants it, passed on purpose:
`format(x, 'money', locale = session.locale)`. A tag is `language[-Script][-REGION]` (`en-GB`, `de-CH`, `es-419`; any case on
input, written canonically; `en_US` is refused with the hint `en-US`); one with no table of its own uses CLDR's parent chain
(`fr-JP` writes French with the yen); one that does not exist is `locale.unknown` with the nearest tags. `*.iso` formats never
change with the locale.

**Money.** `currency = true` is the locale's own currency (`'money'` has it by default; a locale with no currency of its own
- `es-419`, `en-001` - needs `currency = 'EUR'`), `currency = false` writes no symbol, and `currency = 'EUR'` (an ISO 4217 code,
any case) names one; `format(1234.5, 'money', currency = 'JPY')` is `¥1,235` (JPY has no decimals). The places are `decimals =`
when given, else the currency's own (two for dollars and euros, 0 for the yen, 3 for the dinar), so `format(123.4567, 'money',
decimals = 4)` is `$123.4567` (money is stored exactly to as many places as the field has). A value with more places than shown is
rounded half away from zero, for display only. `currency_display = 'symbol'` (default), `'narrow'` (`$` for any dollar) or
`'code'` (`USD 1,234.50`). Where CLDR has no symbol the code is written, spaced as the locale spaces its symbols (`BHD 1,234.500`).
WebMV never converts between currencies. `money` with a percent is refused: `percent` takes no currency (B0200 for a literal,
`format.currency` at run time).

**`parse(text, kind [, format] [, locale = tag] [, currency = code])`** reads `text` as a `kind`: `text`, `number`, `number(n)` (never rounds: more places than `n`
do not convert), `integer`, `date`, `time`, `datetime`, `boolean` or `json`. With no format it takes the ISO form and the
locale's short and long forms (`'2026-11-23'`, `'11/23/2026'`, `'November 23, 2026'`); a named format or a pattern says which
one to read (`parse('23/11/2026', 'date', 'dd/mm/yyyy')`, `parse('$1,234.50', 'number(2)', 'money')`). Empty text stays empty. Money
reads the locale's forms: its grouping (and plain groups of three), the group mark or any space of the locale's spaces or an
apostrophe, the minus as `-` or `−` or the whole in brackets, and the symbol, the narrow symbol or the code of the currency in force
(`currency =`, else the locale's own) - another currency's symbol does not convert. With `am` in the pattern `parse` reads the
locale's markers in any case (in English also `a.m.` and `p.m.`); an hour outside 1-12 does not convert. `true` `false` `1` `0` `on`
`off` `yes` `no` read as booleans in every locale.

**Money in a group's rows.** A money field of a group (a catalog currency, [catalog.md](catalog.md#money-a-fields-currency)) formats in the
currency of its own ROW when its currency field is a column of the same group, and in the record's currency when it is a single-valued
field of the record: `format(o.lines[1].amt)` is `€10.00` and `format(o.lines[2].amt)` is `$20.00`. An empty currency is the plain number,
a text that is not a code follows it. Where the currency field is encrypted, the amount is the plain number with grouped digits and the
field's places (`1,234.50`), with no symbol, code or text; the stored value and arithmetic are unchanged.

The currency belongs to the row AS READ from its record: two records with identical rows keep their own, a file read later never changes
a row already held, and there is no limit on the number of rows. It is never part of the row: a printed row, its JSON, a comparison
(`=`), a member walk and a write show and store the columns only. **A copied row:** `s = r` (and `r = o.lines[1]`, a `for each` over
`o.lines`) keeps the currency of its read; a row you change (`r.amt = '7.00'`), build from another, pass to a subroutine or function,
join into text, or put back with `o.lines = ...` is a new plain row - its money members format as plain numbers. A loop with `where`
or `by` over a group's rows keeps each row's currency (filtering and ordering change which rows, never where a row was read from). A
group's column read as a list (`o.lines.amt`) gives each element its own row's currency when you take an element (`o.lines.amt[2]`) or loop
over it - also when the list is held in a variable (`c = o.lines.amt`) and walked later (`for each a in c`, with `where` too); the list as a whole (printed, joined, `sum`, ...) is the plain numbers. Every currency, a code or a text, is held in the value
itself, so there is no limit on how many different ones a run reads.

**Encrypted fields.** A program run by the server never reads a file that has an encrypted field (`403 permission.denied`, "use the API"),
whoever runs it - however the file is reached: by its name, by `catalog{...}`, by following a ref (`o.customer.name`, which also needs
the right to read the target file, as `partner()` and a formula do), or by a group's file value. This refusal is never caught: a `try` /
`catch` (or `on error`) does not see it, the call answers `403` (its code `permission.denied`, the program's own code in `basic_code`:
`sys.permission.denied`), and a job or a scheduled run ends in error carrying `sys.permission.denied` (the code the program was given)
with nothing of the value in its output. The list of such files follows the catalog while a run goes on: a file an administrator
encrypts DURING a call or a job is refused at that run's next use of it, exactly as a file encrypted before the run began (a
file value, a record read before the change and written after it, a loop over the file, a definer subroutine - each meets the file as
it is now, and a write of a record read before is refused). Every refusal a program is given for a file - a read, a write, a
delete, `catalog{...}`, a ref followed, `partner()` - is audited (`read.refused` or `write.refused`: the file, the program, the door
`call`, `form` or `job`, what was wanted and the code the program was given; never a value): see
[security.md](security.md#2-encryption-per-field-a-field-marked-encrypted). (A plain file the grant leaves out, named by `catalog{...}`, is the ordinary catchable
`permission.denied`.) `wmv basic run` holds no field key: an encrypted field reads as `***`, and a write that sets or changes one is the error
`record.encrypted` naming the field, with nothing written; a record written back as it was read keeps the sealed value. A group with an encrypted member is closed whole to `wmv basic run`: a write of the record is
`record.encrypted` (naming the encrypted member, nothing written) unless every member of that group - plain ones too, every row - is
exactly as stored (so a new record with any content in such a group is refused too); change such a group through the API or the web. A write that changes only fields outside the group succeeds and
keeps every seal. A group's file value (`catalog{'FILE'}{'group'}`) is for `..fields` only
([security.md](security.md#2-encryption-per-field-a-field-marked-encrypted)).

A name or an option written as a literal is checked when the program is compiled: `format(x, 'mony')`, `decimls = 2`,
`align = 'middle'`, `locale = 'en_US'`, `currency = 'QQQ'` are errors (B0200) with the nearest right word (the nearest locale tags
and currency codes). `fmt`, mask strings and `oconv` / `iconv` with code strings
are removed (B0199, B0198, B0182): `wmv basic convert` rewrites the common ones (`fmt(x, 'R2#10')` becomes `format(x, decimals =
2, width = 10)`, `oconv(d, 'D4/')` on a day number becomes `format(iso_date(d), 'date.short')`, `oconv(s, 'MCU')` becomes
`upcase(s)`, `iconv(t, 'MD2')` in a program that had `$LEGACY_FORMS` (the converter reads the line before it drops it) becomes `(parse(t, 'number(2)') * 100)`) and lists the rest (a mask in a
variable, `MCT`, a code that is not a literal, an `iconv` in a program that tests `status()`). Two cases are decided by what the value
IS, not by the code. `OCONV(@DATE, 'D4/')` (and `date()`) becomes `format(today(), 'date.short')`: `today()` is already a date value,
so it is formatted as it is (`iso_date(...)` wants a day number and would stop the program). And a scaled number - `MD2`, `MR2` and the
like - is an integer only in a program that worked on the old forms (the converter reads its `$LEGACY_FORMS` line before it drops it): there `oconv(n, 'MD2')` becomes
`format(n / 100, decimals = 2)`. In any other program a stored number is already a decimal (12.50, not 1250), so dividing by 100 would
be wrong, and the converter does **not** rewrite it: it reports the case with the reason, and you write `format(x, decimals = 2)` for a
stored number or `x / 100` for a scaled integer the program made itself. (`MD0` has no scale and is always rewritten.)

### Invalid values

**Bad data gives Invalid; bad code stops.** Text that `parse` cannot convert, and a stored value that does not fit the type of
the catalog field it was read from, are an **Invalid value**. It keeps its original text; nothing stops the program:

| | |
|---|---|
| `original(x)`, `x is invalid` | the text it was made from; true when `x` is Invalid (`is_invalid(x)` is refused, B0262) |
| any operator or function given one | gives Invalid (a total that includes one is Invalid, never a wrong number); `x + 1`, `add_days(x, 3)`, `len(x)`. The exception is `:`, which builds text: a record built with it carries the original text, and the field it lands in stores it or refuses it |
| `=` `<>` `<` `>` `<=` `>=` `between` `in` `matches` | **all false**: `not (x = y)` is true, so a program tests `x is invalid` first where it matters; as a condition, Invalid is false |
| `print x`, `format(x)` | `<invalid: 11/12/26>` (the words come from the message table of the language) |

Writing: an Invalid value (or any value that does not fit) written to a **checked** typed field raises `record.invalid`, naming
the field; to an **unchecked** typed field it is stored as its original text, as the catalog allows (it used to be refused:
`catalog check` counts them). `wmv basic run` ends with `invalid values: N read, N made, N written` when there were any (a
`wmv basic test` result carries the same counts as `invalid`). A mistake of the program still stops it: a wrong kind into a typed
variable or parameter, arithmetic on a date value (`d + 1` is `value.wrong_kind`: write `add_days`), a wrong call.

## Named values, modules and what is gone

- **The dot has one meaning: "a member of".** It joins a record to a field, a ref to what it follows, a built-in object to its
  member (`session.user`, `session.database`, `session.language`) and an enum to its member (`status.paid`). **Names hold no
  dot**: variables, constants, functions, subroutines, modules, labels and the catalog's files and fields are letters, digits
  and `_` (`with_vat`, `order_total`). The language's own words follow: `add_days`, `days_between`, `day_number`,
  `iso_date`, `add_months`, `starts_with`, `ends_with`, `insert_sorted`, `insert_at`, `replace_at`,
  `arg_present` and the statements `os_execute`, `set_status`... A dotted name is a compile error (B0207) that names the `_`
  form; `wmv basic convert` rewrites every dotted name of an old program, exactly, and reports a rename that would collide
  with a name already used. Still dotted, because they are values or codes and not names: named formats (`'date.short'`),
  error codes in `catch` / `throw` (`record.invalid`) and message codes.
- **The marks** `fm`, `vm`, `sm`, `tm` are constants of the language (they replace `@fm`, `@vm`, `@sm`, `@tm`); so are the
  **boolean constants** `true` and `false`, which replace `@true` and `@false` (B0203; `wmv basic convert` rewrites them).
  `true` and `false` show as `1` and `0` and test as such, and a collection or list holds them as JSON `true` and `false`
  (`collection { ok: true }` is `{"ok":true}`; it used to hold the number 1), and both are legal parameter defaults. A boolean
  typed local (`local b as boolean = 1`) holds one too. They cannot be assigned (B0206), so a program with a variable of its own
  called `fm` keeps `@fm` until it is renamed.
- **Named values** replace the `@` system variables: `today()` (`@date`, as a date value), `now()`, `session.user` (`@logname`,
  `@who`), `session.database`, `session.language`; `year(today())`, `month(today())`, `day(today())` stand for `@year4`,
  `@month`, `@day`. The writable `@` variables are gone (a program keeps a variable of its own; the converter writes
  `at_selected` for `@selected = n`); the read-only ones with no named form yet (`@sentence`, `@system.return.code` ...) still
  read as before.
- **`use name`** makes the procedures and constants of a module callable: a module is a file of `const`, `enum`, `function` and
  `subroutine` that the project holds, and of statements outside any routine (`total = 0`), which run once where the module is `use`d;
  its routines reach those variables with `shared total`. `$INCLUDE` and `$INSERT` are removed (B0204) and `wmv basic
  convert` writes `use` (an include that is not in the project still gives the warning that its names are unknown).
  A module's routines close with `end subroutine` / `end function`, as any routine. `wmv basic run --project`, `wmv project check` and `wmv project deploy` find a
  module the same way: as a file of the project, and - in a deployment, whose programs are held together - as the program of that
  name, so a project that runs also checks and deploys.
- **Matrices and COMMON are removed.** `DIM`, `MAT`, `MATREAD`, `MATWRITE`, `MATPARSE`, `MATBUILD` (B0201) give way to lists,
  collections and record values; `COMMON` and `CLEARCOMMON` (B0202) to the module-level variables of a module and session
  values. The converter lists each one with the file and line: where the shape of the data decides the replacement, only a
  person can.
- **`FOR EACH v IN list`** walks a list value element by element (as it walks a dynamic array); `FOR EACH i, v IN list` gives
  the position too.

## The LOUD rule: what differs from SD, and why

A change from the old behaviour is **never silent**. Where old BASIC would quietly do something surprising, WebMV stops the program
at compile time with a message that says what SD did, what the line means, and how to fix it. Real output for a program with three
mistakes:

```
a = 1
b = 0
if a = 1 or b = 0 and a = 2 then print 'mixed'
x = 2 ** 3 ** 2
print total
```

```
wmv basic check loud.bas
```

```
error[B0120]: AND and OR mixed without parentheses: SD gives them equal precedence and groups left to right, so this means (a = 1 or b = 0) and a = 2
 --> loud.bas:3:4
  |
3 | if a = 1 or b = 0 and a = 2 then print 'mixed'
  |    ^^^^^^^^^^^^^^^^^^^^^^^^
help: parenthesise the left part to keep SD's meaning

error[B0121]: a ** b ** c groups left to right in SD (2**3**2 is 64), unlike most languages; this means (2 ** 3) ** 2
 --> loud.bas:4:5
  |
4 | x = 2 ** 3 ** 2
  |     ^^^^^^^^^^^
help: parenthesise the left part to keep SD's meaning

error[B0111]: TOTAL is read but never assigned
 --> loud.bas:5:7
  |
5 | print total
  |       ^^^^^
help: The name is read and never assigned in the program or its includes: usually a typo (`wmv basic explain B0111` says more)
```

(The warning that goes with it, B0150 for `x`, comes out in the same form.) Each finding is
`error[CODE]: message`, then `--> file:line:column`, the source line with a caret under the text, and `help:` with the fix; where a name
is close to a known one the message says `did you mean`. `--json` has the same findings with a `help` member. `wmv basic run` refuses to run a program that has errors (it prints the
errors, not the warnings, and exits 1). The loud changes:

- **`AND` / `OR` mixed without parentheses** is an error (B0120); so is a **`**` chain** (B0121) and unary minus with `**` (B0122).
- **A variable read but never assigned** is an error with a did-you-mean (B0111): typos are caught without declarations. There are no
  declarations; assignment declares. Assigned but never read is a warning (B0150).
- **Removed features** are errors that name the replacement: `$EXECUTE`, `$NOCASE_STRINGS`, `$MODE UV.LOCATE`, `TTYGET` / `TTYSET`,
  printer pass-through, `SYSTEM(n)` magic keys (`system(9)` gives `B0106: ... use a named function`), the debugging objects, and
  removed `@` variables (`@AM` gives `B0109`). `KERNEL`, `OPTION`, `PTERM`, `TESTLOCK` and `GETLOCKS` are restricted (B0108).
- **`EXECUTE` of built-up text** is an error in code the API can reach (B0141); a sentence written in place with a name in each `{...}`
  is not built-up text ([names computed while the program runs](#names-computed-while-the-program-runs)). Identifiers are ASCII (B0110); strings are full
  Unicode. (`COMMON` is gone: [below](#named-values-modules-and-what-is-gone).)
- **There is no terminal.** WebMV is used through the web and programs through the API, so a program never reads a line from a keyboard
  and never draws on a screen. `INPUT` (every form), `INPUTIF`, `INPUTFIELD`, `INPUTNULL`, `INPUTTRAP`, `INPUTERR`, `CLEARINPUT`, `DATA`,
  `CLEARDATA`, `PROMPT`, `KEYEDIT`, `KEYEXIT`, `KEYTRAP`, `BINDKEY`, `SCREEN`, `SAVE.SCREEN`, `RESTORE.SCREEN`, `ECHO`, `BREAK`,
  `SET.BREAK.HANDLER` and `REMOVE.BREAK.HANDLER`; the functions `KEYIN`, `KEYINC`, `KEYINR`, `KEYREADY`, `KEYCODE` and `TERMINFO`; the
  screen position `@(x, y)` and `@(-n)`; and the variables `@CRTWIDE`, `@CRTHIGH`, `@TERM.TYPE`, `@TTY`, `@DATA.PENDING` and `@SYS.BELL`
  are each the compile error **B0276**, which names the statement in its own words. The way out is a **parameter** for a value the
  program needs (`subroutine order_total(order_id)`, filled by `--arg`, a job's `args` or an API call) and a **form** for a person's
  answer. `print` stays: it is the run's output. `wmv basic convert` never drops such a line: it lists each one (kind `terminal`) with
  that reason, and says once for a program that is a screen as a whole, "this program is a screen: rebuild it as a form". The lint
  codes B2010 and B2019 are retired (their cases are B0276 now), and the routine names `show`, `run`, `clear`, `key` and `at` are free.
- Statements that only made sense on a printer raise a run-time error when reached, so nothing looks like it
  worked:

  ```
  print 'before'
  printer on
  print 'after'
  ```

  ```
  before
  sys.feature.not_yet_available: the PRINTER statement is not yet available at line 2 of printer
    called from printer line 2
  ```

**Statements that used to be ignored now work or say so.** Some old statements were accepted by SD on a machine where they could
do nothing (a printer that is not there). WebMV does not let a program look as if they worked. `HUSH`,
`HEADING`, `FOOTING`, `PAGE`, `CLEARCOMMON` and task `LOCK` / `UNLOCK` are implemented; the others (`PRINTER`,
`COMO`, print units, NLS and time-zone statements, and a number of clauses) raise
`sys.feature.not_yet_available` naming the construct and the line, as above. `$MODE` (B0145; `$mode uv.locate` is B0103) and `$DICT` (B0145) and a `CONTINUE` or `EXIT` outside a
loop (B0146) are compile errors, and `wmv basic check` reports them too.

`wmv basic explain CODE` explains any code, with an example that produces it and the corrected version:

```
wmv basic explain B0120
```

```
B0120 (error): AND and OR mixed without parentheses

Reported by: wmv basic check

SD gives AND and OR equal precedence and groups left to right, unlike most languages.  A mixed expression is an error; `wmv basic lint --fix` adds the parentheses that keep SD's meaning.

Example that produces it:
    x = a and b or c

Corrected:
    x = (a and b) or c

`wmv basic lint --fix` repairs this mechanically.
```

## Check, lint, format

`wmv basic check [--format json] [--project DIR] PATH...` compiles without running. `--json` gives one object per finding with `file`,
`line`, `column`, `code`, `severity`, `message` and, where the fix is mechanical, `fix` as a list of edits (`start`, `end`,
`replacement`) - the loop an AI assistant uses to correct its own code.

`wmv basic lint [--format json] [--fix] PATH...` reports the advice codes (B2001-B2032: mixed AND/OR, day-number arithmetic, MD / D
conversions, a bare `READNEXT`, `LOCK` without `ELSE`, `STOP` in a subroutine, and so on). **`--fix` applies the mechanical ones**:

```
wmv basic lint --fix lint1.bas
```

```
lint1.bas: 2 fix(es) applied
```

```
if (a = 1 or b = 0) and a = 2 then print 'mixed'
x = (2 ** 3) ** 2
```

`--fix` preserves SD's meaning; it does not rewrite to what you might have meant. `wmv basic lint --counts DIR` prints how many of each
code occur under a directory.

`wmv basic fmt [--check | --write] FILE...` fixes layout only. With no flag it prints the result; `--check` exits 1 for a file that
would change. It makes hidden meaning visible: in SD, `if x then print 1 ; print 2` keeps both statements in the THEN part, and the
formatter writes it that way:

```
if x then
   print 1
   print 2
end
```

**How deeply a program may nest.** Source nests at most **256 levels** (`docs/limits.md`, "Program nesting"): every bracket, every unary
`-`, `+` or `NOT`, every operator of a chain (`a + b + c ...`, `a : b : c ...`, one level for each), every `[ ]`, `{ }`, `<>` or `->` after a value, and every block
(`IF`, `FOR`, `LOOP`, `BEGIN CASE`, `TRY`, ...) counts one level; statements side by side and the arguments of a call do not nest. Deeper
than that the program is not read past the line that passes the limit, and the one error is reported, with the line and the limit
(`basic.too_deep`); `wmv basic check`, `lint` and `fmt` exit 1 and carry on with the next file, and the server goes on serving.
`wmv basic explain basic.too_deep` says more. A program that needs more levels is split with a routine or a step in a variable.

`wmv basic describe --format json` prints the whole language as data, generated from the compiler's own tables: every statement
(176), function (267), `@` variable, clause, directive, API type and diagnostic code (125) with its explanation. Point an AI assistant
at it.

## Programs in a project, deployed and live

A project is a directory (`programs/*.bas`, and `forms/`, `apps/`, `queries/` for the files described in [api.md](api.md)); the files
are the source of truth. `wmv project deploy DIR --db DB` checks the whole project - every program compiled, and the JSON files validated and
cross-checked against the catalog and these programs - and stores it as a **candidate** version, printing how to promote it. A
candidate runs for nobody until it is promoted (`wmv deployment promote V --db DB`, or over the API an admin in admin mode, or a developer where the
database allows it). **One version is live; API calls, jobs and computed fields all use it**, and a run that began before a promotion
finishes on the version it began with. Rolling back is promoting an older kept version. To try a candidate first, a developer calls it
with `?version=N`.

A program a form uses as a **handler** (`load`, `save`) is an API subroutine with exactly the parameters
`(record AS JSON, result AS JSON OUT)`; the deploy refuses a handler that is missing or has another signature
(`form.handler_missing`, `form.handler_signature`).

`record` arrives as a **collection** (the `json`-tagged value of the language), so its members read with `record{'name'}` and
`record{'lines', 1}` and `for each k, v in record` walks it; it is not JSON text to parse. The answer is `result = collection { ... }`
(or `result = jparse(text)`, or plain JSON text: all three are the same answer). A `load` handler gets its `record` the same way.

**What a handler may do and say.** A handler never reaches the operating system (`os` statements are refused: a fault). Its
`result` is an object of field values (see `save` below) - or a **refusal**: `result` carrying `"refuse"`, either a text
(`{"refuse":"credit limit exceeded"}`) or `{"refuse":{"code":"credit.limit","params":{"max":"500"},"text":"credit limit exceeded"}}`.
The person gets `422 handler.refused` with that text (`refuse_code` and `refuse_params` when given). That is the ONLY text of a
handler that a person ever sees. Anything else that ends a handler badly - `STOP`, `THROW`, any run-time error, a time or
memory limit, an `os` call, a result of the wrong type - is a **fault**: the person gets `500 handler.fault` with a generic message
and the request id (the problem's `instance`, also `X-Request-Id`); the program, line, code, message and stack go to the server log under that `request_id`, and nothing is saved.

`load`: gets the stored record, returns values shown as `loaded` (filtered to the form's visible fields). `save`: runs BEFORE the
write, inside the write's transaction, with the stored record and the validated writable fields; it may return `{field key: value}`
for writable fields, and those values are re-validated exactly like the person's own input (shown, readonly from the stored
record, types, groups whole, `require`, the row scope, the catalog's checked rules) before anything is written. A refusal or a
fault rolls the transaction back, including what the handler itself wrote.

**Trust follows the source.** Definer rights (`RUNS AS`) and `os` access are trusted by an administrator, by the digest of a program's
source, not by a version (`wmv trust`, or `PUT /api/v1/dbs/{db}/programs/{name}/trust`); the same source in a newer version stays trusted, a
changed one needs trusting again, and **withdrawing a trust takes effect at the next call** whatever version is live.

`wmv trust --list --db DB` (`--format json` for the API's shape) lists **every** trust that is stored, not only the programs that
compile now: a trusted program whose source the language no longer accepts (an old form, after an upgrade) is listed with
`needs conversion: wmv basic convert NAME` where `convert` can write the fix (B0148, the old file statements ...), or
`needs editing: wmv basic check NAME` where only a person can (B0147: a statement missing a part) (in JSON `"compiles": false` and
`"problem"`, the first problem's code), and its trust is
kept as it was. It cannot run until it is converted and deployed; the trust then needs giving again, because the converted source has another
digest.

## Checking as you type

`POST /dbs/{db}/check` with `{"kind":"basic","source":"...","seq":1}` returns the diagnostics of one program's text (the same findings as
`wmv basic check --format json`) and nothing else; the `seq` is echoed so an editor can tell which answer is the newest, answers are cached
by the hash of the source, the text may be 1 MB, and the route has its own rate limit. `GET /api/v1/basic/reference.json` (no sign-in)
is `wmv basic describe --format json` served over HTTP, for a tokenizer and completion. The same route with `"kind":"project"` checks a whole project or one
file without storing anything, and `wmv project check DIR --format json` does the same on the command line.

## Tests: `wmv basic test`

A **TEST program** is any file whose first line is `test 'name'`. It uses `ASSERT` (which is an error outside a test: B0164). Next to it,
an optional `NAME.json` sets up the world. The test is deterministic: a frozen clock, a seeded random number generator, the program's
parameters filled from the sidecar's `args`, captured output, and an **in-memory** database loaded from fixtures, so nothing touches real data.

```
test 'order total with tax'
* a program is a TEST program when its first line is: test 'name'
if not has(orders, '1001') then stop 'no 1001'
r = read(orders, '1001')
rate = 0.2
total = r<2> * (1 + rate)
assert total = 14.4, 'twelve plus twenty percent'
print 'total ':format(total, decimals = 2, width = 8)
assert today() = '2026-11-23', 'the clock is frozen'
```

```
{"clock":"2026-11-23T10:30:00","seed":3,
 "files":{"orders":{"fields":[{"name":"order_date","type":"date"},{"name":"amount","type":"number(2)"},{"name":"state","type":"text"}]}},
 "fixtures":[{"file":"orders","id":"1001","fields":["2026-11-20","12.00","TX"]}],
 "expect_output":"total    14.40\n"}
```

```
wmv basic test tests/vat_test.bas
```

```
PASSED  order total with tax  (tests/vat_test.bas)
1 passed, 0 failed, 0 errors
```

A failed assertion stops that test and says where (the test is two lines: `test 'a deliberate failure'` and
`assert 1 + 1 = 3, 'arithmetic still works'`):

```
FAILED  a deliberate failure  (tests/bad_test.bas)
        ASSERT failed: 1 + 1 = 3 - arithmetic still works
        at line 2 of a deliberate failure
0 passed, 1 failed, 0 errors
```

Exit status 1. A path that does not exist is refused (exit 2, naming it) - it never ends as "0 passed" - and a key in the sidecar file
that the setup does not know (`expect_ouput`, `fixture`) is an error naming the nearest key, because an ignored key would run the
test against a world you did not set up. The keys are `offset`, `clock`, `seed`, `args`, `files`, `fixtures`, `fixtures_file`, `stubs`
and `expect_output`. `--json` gives the result as data, including the structured error (`code`, `line`, `stack`), the captured output
and line coverage (for the passing test above, `"coverage":{"executed":7,"total":7,"percent":100.0,"missed":[]}`). Other sidecar keys: `args` (a list of strings that fill the
program's parameters in order; the test declares them with a top-level `subroutine NAME(a, b)` after its `test 'name'` line; the old
key `input` is refused naming `args`), `stubs` (fixed answers for `CALL` and `EXECUTE`). `wmv basic test` takes a directory and runs every test under it.

## Old programs: `$LEGACY_FORMS` is refused

`$LEGACY_FORMS` (dates as MV day numbers, money as scaled integers) is a compile error on its line (B0263): a program sees the stored
forms - a date is a date (`add_days(d, 30)`, `days_between(a, b)`, `format(d, 'date.short')`), a number is a number. `wmv basic
convert` drops the line, rewrites the conversions it can (`oconv` / `iconv`, `date_add`, `read x from f, id`) and lists what it leaves:
the arithmetic on day numbers and scaled integers, which only a person can check. **Importing** day numbers and scaled money from an
SD file, so that the stored data itself is in the new forms, is **planned** ([importing-from-sd.md](importing-from-sd.md)).

## Every program is in the current language

A program that `wmv basic check`, `basic run` or a deployment compiles is read in the current language **whatever forms it shows** -
a three-line program gets the same rules as a big one. So: no final `end` is asked (B0151 is gone); a bare `end` is refused naming its closer (`end if`, `end case`, `end try`, `end subroutine`; B0240); `rollback`
outside a `transaction` block is B0265; `write order` of a record made by `new(orders)` is B0266 (it needs `write order to id`); a
list position in braces, `l{2}`, is B0264 (positions are `l[2]`; `l[2]` of a name that holds only lists is the element), and a
`for each` variable over `order.lines` IS the row (assigning `line.qty` changes the order) while `row = order.lines[2]` copies. A field
and a function may share a name (`order.status` is data, `order..status` the function). An old program reaches the current language
only through `wmv basic convert`.

## The old file statements are refused

Names stage 2 part B: a file is named where it is used, so `open` is gone (B0258); `read x from f, id` is `x = read(f, id)`, behind
`if has(f, id) then` (or in a `try` that catches `record.missing`) where the record may be missing; `exists(f, id)` is `has(f, id)`
(B0259); `delete f, id else ...` and `write ... on error ...` are written in a `try` with a `catch` (B0258). Locks go with them:
`begin transaction` ... `commit`, `readu`, `readl`, `writeu`, `release` and a `locked` clause are refused naming `transaction` ...
`end transaction` (B0260), whose end commits, `rollback` undoes it, and whose conflicts raise `record.conflict`. `date_add`,
`date_diff` and `date_format` are `add_days` / `add_months`, `days_between` and `format` (B0261); `is_empty(x)` and `is_invalid(x)`
are `x is empty` and `x is invalid` (B0262). `wmv basic convert` writes each of these where the rewrite is mechanical (a READU ...
WRITE pair becomes a `transaction`; an `open` whose file variable is used only as a file is dropped and the variable renamed to the
file's name) and reports the rest with its reason: a lock held while the program does other work, a `locked` clause, a `write ...
on error`, an id worked out by a call.

## Every statement has its parts (B0147)

A statement that lacks a part it needs, or has one item too many, is a compile error (B0147) that names the part: `oswrite x` has no
`to` and no path, `for i = 1` has no `to`, `delete orders` has no id, `closeseq f, g` closes two files where it takes one. (Before
WebMV had this rule such a statement compiled to nothing - or to something other than it said - and ran with status 0.) The
operating-system and sequential-file statements take **TO** for where the value goes and **FROM** for where it comes from; they take
no ON (B0148, which `wmv basic convert` rewrites to TO):

```
text = 'one line'
oswrite text to 'out.txt' else stop         // value TO path
osread back from 'out.txt' else stop        // variable FROM path
openseq 'log.txt' append to f else stop     // path TO a file variable
writeseq 'a line' to f                      // value TO the file variable
readseq line from f else stop               // variable FROM the file variable
closeseq f                                  // one file variable
osdelete 'out.txt'                          // one path
```

`writeseqf` and `writeblk` take the same form as `writeseq`; `weofseq` and `closeseq` take one file variable, `deleteseq` one path.
`wmv basic describe --format json` lists the shapes of every statement under `shapes` (the keyword groups, how many items each takes and
of what kind, and whether the statement's THEN / ELSE / ON ERROR bodies run).

**Clauses.** A statement whose THEN, ELSE or ON ERROR body would never run is refused at the clause (B0147), not left to do nothing:
`select`, `sselect`, `selectv`, `formlist`, `closeseq`, `weofseq`, `close`, `call`, `throw` and the rest of the statements that cannot
branch take no THEN or ELSE, and no ON ERROR - write a `try` ... `catch` for an error (`CLOSESEQ takes no ON ERROR: use try ... catch`).
`if` takes THEN and ELSE (at least one), not ON ERROR; the statements that do branch (the `os...` and `...seq` ones, `read` of a
list, `readnext`, `savelist`, `execute` ...) run their bodies. `while` and `until` are written inside a `loop`, `for` or `for each`
(`WHILE is only allowed inside a loop`, B0146 - the code of a plain `exit` or `continue` outside every loop too, which `wmv basic check` shows; a named `exit for` whose loop is not open is B0172); a statement used as a loop's condition (`loop while readseq line from f do`) must be one that
branches. `execute query` and `execute command` are removed forms: `execute query 'sentence'` is refused as B0159 (write
`execute 'sentence'`, the same clauses; `wmv basic convert` deletes the word) and `execute command name with args` as B0160 (write
`call name(args)`; `convert` lists it for a person, since a `call` argument goes by value unless the parameter says `byref`, and `call` has no CAPTURING or RETURNING). `execute`
itself is not yet available at run, so a converted program compiles and stops with `sys.feature.not_yet_available`.

**Select lists count against the run's memory.** The list a `select` (or `sselect`) leaves active, a `formlist`, a `getlist` copy, the list
an `execute` returns, and every list `savelist` keeps by name are charged to the run's memory (`run.memory`) for as long as the run holds
them: a run that keeps one more list each time round a loop ends with `sys.limit.memory`. A list leaves the account when
`clearselect` empties it, `readlist` takes it, `deletelist` deletes it or another list replaces it; `readnext` only moves the position
and frees nothing. `savelist` keeps a copy, so the copy is charged and the active list is let go.

## Formulas and `safe` functions

A computed field is written in BASIC as a **formula**: a block `formula NAME as TYPE` ... `end formula` in `formulas/FILE.bas`
(`formula GROUP.NAME as TYPE` for a row formula), or just an expression where a tool takes formula text. Its fields are bare
(`amount`, `customer.vat_rate`, `lines.cost`); it ends in `return`; it may assign names of its own, use `if`, `begin case`,
`for each` and the functions that touch nothing (`sum`, `count`, `max`, `any`/`every`/`no`, `first`, `join`, `round`, `add_days`,
`format`, `today` ...). It has no side effects: `read`, `write`, `delete`, `transaction`, `call`, `execute`, `print`, `stop`,
`rnd`, `env`, an open-ended `loop`, `@ans` and an assignment to a field are each refused where written. The one function of yours
it may call is a `safe function` of a module it names with `use` (`use formulas` at the top of the file, the function in
`programs/formulas.bas`); a `safe function` that does anything the allow list of a `safe function` does not give it (reads a file or a
ref, calls the clock or a function of yours that is not `safe`, writes or prints) is an error (B0274). `wmv basic check
formulas/FILE.bas --project DIR --catalog FILE` reads the blocks. The catalog side - stored and virtual, `EVAL`, the limits
`formula_steps` and `formula_ref_hops` - is in [catalog.md](catalog.md#formulas-computed-fields-in-the-basic-formula-language).
A record's computed members are read in a program like fields (`order.order_total`, `order.lines[2].cost`) and never assigned.

## Text: collation, NFC ids, display width

- **Ordering with `insert_sorted` and `sort`.** The order `'text'` is the Unicode collation, the same order as the query language's
  `BY` and `WHERE` and the text indexes ([queries.md](queries.md)), so a list a report sorted can be searched and added to in that
  order. `'code'` orders by character code (SD's way) and `'number'` numbers by value; each has a `.desc` form. `'natural'` is the
  text order with the runs of digits compared by value (`file2` before `file10`, `v1.9` before `v1.10`; the rules are in
  [queries.md](queries.md#how-text-is-ordered-and-compared)); `'natural.desc'` reverses it. It is never the default.

  ```
  parts = ['Room 11', 'Room 10b', 'Room 9', 'Room 10a', 'Room 10']
  print sort(parts, 'text')             // ["Room 10","Room 10a","Room 10b","Room 11","Room 9"]
  print sort(parts, 'natural')          // ["Room 9","Room 10","Room 10a","Room 10b","Room 11"]
  l = insert_sorted(['v1.2', 'v1.9', 'v2.0'], 'v1.10', 'natural')    // ["v1.2","v1.9","v1.10","v2.0"]
  for each f in ['file10', 'file2', 'file1'] by f natural desc
     print f                            // file10, then file2, then file1
  next f
  ```

  The loop's `by KEY natural [desc]` (or `desc natural`) sorts that key naturally; a key without it keeps the collation.
- **Record ids are NFC.** `read(f, id)`, `has`, `WRITE` and `DELETE` turn the id into its NFC form, so `é` typed as `e` plus an accent
  names the same record as the single character `é`. A record stored earlier under the other spelling is still found by either.
- **Display width.** `format` with `width = n` pads, aligns (`align = 'left'`, `'right'`, `'center'`) and cuts by display columns:
  `format('日本語', width = 10)` is six columns of text and four of spaces, and an accent that combines with a letter takes no
  column. A cut never splits a character with its accents; the result is padded back to the width. `FOLD(string, width [,
  delimiter])` breaks a string into pieces of at most `width` columns, at spaces where it can, and `GLEN(string)` counts what a
  reader sees as characters (a letter with its accents is one); `LEN` still counts code points.

## Not yet available

- Calling API subroutines by a **user**: `POST /dbs/{db}/call/NAME` is the developer role's; a user reaches code through a published
  app (the app routes are not built yet).
- The language server for editors (the diagnostics and the reference above are its parts).
- Printing (`PRINTER`), `COMO`, sockets, embedded Python, mail: each raises `sys.feature.not_yet_available` naming it, or is
  a compile error.
- `EXECUTE` of a sentence: the statement compiles, but a program run by the server or by `wmv basic run` has no command processor
  yet, so it raises `sys.feature.not_yet_available`. `wmv basic describe` says the same (`"status": "not_yet_available"`, with a
  `reason`). Only `wmv basic test` runs it, against the answers its sidecar `stubs` give. Use a saved query through the API, or read the
  file in a loop, meanwhile.
- `REC<FILE::FIELD>` (a field read by its catalog name) is not built: read the record with `read(file, id)` and take the field with
  the dot, `order.status` ([Records by name](#records-by-name-read-the-dot-and-)).
- Most of SD's own system programs (dictionary editor, account tools) are not BASIC here: they are rebuilt natively, so BASIC that
  calls the SD kernel (`KERNEL()`, `$INTERNAL`) is refused. In the project's 284 sample programs, 267 were such system tools and 13
  compile unchanged.
- Classes and objects (`CLASS`), `TYPE` records and a `WHERE` block: not built; the additions above are the first batch.
