---
name: webmv-basic
description: Write, fix, review or explain WebMV BASIC programs (.bas files, API subroutines, TEST programs, form handlers). Use when the user asks for a WebMV or multivalue BASIC program, pastes SD / UniVerse-style BASIC to port, gets a B0xxx diagnostic or a sys.* run-time error, or asks what a BASIC statement, function or lint code means in WebMV.
when_to_use: Also for "write a subroutine for WebMV", "why does wmv basic check refuse this", "make this callable from the API", "add a test for this program", "what replaces EXECUTE / SYSTEM(n) / @AM". Not for query sentences (webmv-query) or the project layout and deploy cycle (webmv-project).
---
<!--
WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
Licensed under CC BY-SA 4.0 (the plugin's text, like WebMV's documentation).
Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
-->

# WebMV BASIC

WebMV has its own BASIC compiler and virtual machine. The language is the multivalue BASIC people know, with the surprises of the old
dialects made **loud**: where old BASIC silently did something odd, WebMV stops at compile time with a message that says what the old
behaviour was and how to fix it. Programs are plain UTF-8 text files ending `.bas`, kept in a project directory (see the
`webmv-project` skill) and in git.

**Always check what you write.** Never hand over BASIC you have not compiled. Never invent a statement or function: the complete
lists (generated from the compiler) are in [reference.md](reference.md). If a word is not there, the compiler does not know it. When
the reference may be out of date for the WebMV the person runs, say so; `tools/refresh-reference.sh` in the plugin regenerates it.

## The cycle for a program

1. Write `programs/NAME.bas` (the file name is the program's name: lower-case letters, digits, `_`, `-` and `.` as the project allows).
2. Check it: `wmv basic check --format json programs/NAME.bas` (add `--project DIR` when it CALLs or USEs others). Empty list `[]` means clean.
   With the MCP tools: `check` with `programs: {"NAME": "<source text>"}` (and `db`, so catalog references are checked too).
3. Fix every `error`. Each finding has `file`, `line`, `column`, `code`, `severity`, `message` and, where mechanical, `fix` (a list of edits).
   `wmv basic explain CODE` gives the meaning, an example that produces it and the corrected version.
4. Run the advice pass: `wmv basic lint --format json PATH` (codes B2001-B2032); `wmv basic lint --fix PATH` applies the mechanical fixes and
   **preserves the old dialect's meaning**, it does not guess what you meant.
5. `wmv basic fmt --check FILE` (layout only; it makes hidden meaning visible, for example everything after `;` in `IF x THEN a ; b` belongs to THEN).
6. Test it: write a TEST program (below) and run `wmv basic test PATH`.
7. Hand the file to the project cycle: `check`, then `deploy_candidate` (see `webmv-project`).

Warnings (`warning`) do not stop a deploy but read them: B0150 "assigned but never read" is usually a typo.

## Language in one page

```
* hello.bas   (a comment line starts with * or rem; after code a comment is // text)
name = 'Zürich Bikes'
print 'Hello, ':name                  // ':' is concatenation; strings use ' or "
print 'Characters: ':len(name)         // len counts characters, not bytes; strings are full Unicode
list = 'apple':fm:'pear':fm:'plum'     // fm field mark, vm value mark, sm subvalue mark (constants)
for i = 1 to dcount(list, fm)
  print i:' ':list<i>                  // list<i> extracts, list<i> = x assigns, list<-1> = x appends
next i
```

- **No declarations.** Assignment declares a variable. A name has **one spelling, written in lower case**: `Total` and `total` in one program are refused (B0209; `wmv basic convert` rewrites them). Data keys, record ids and catalog names are exact (a bare collection key `userName` keeps its case). Identifiers are ASCII (B0110); strings may be any Unicode.
- **Strings** use `'` or `"`; a quote inside a string is doubled, as in a query: `'O''Brien'`. A backslash is not a delimiter (B0210).
- **Dynamic arrays**: a string with marks, `<field, value, subvalue>` to extract and assign; `fm` (field), `vm` (value), `sm` (subvalue) (the `@` spellings are removed). Use `dcount`, `field`, `ins`, `del`, `replace_at`, `convert`, `find(list, value)` (the position, 0 when absent) and `insert_sorted(list, value, order)` from [reference.md](reference.md). Cut text with `left(s, n)`, `mid(s, start, n)`, `right(s, n)`.
- **Money is exact** and never rounded for you: `0.1 + 0.2` is `0.3`. Writing more decimals than a `number(2)` field holds is a run-time error `sys.data.scale`: `ROUND` first.
  Arithmetic and comparison keep the **full decimal** (`(1 / 3) * 3` is `1`); only when a computed number is **shown** (printed, joined with `:`, formatted, stored in a record or a collection) is it rounded to the display precision, **6 places** (the same as a query's AVERAGE; `precision n` changes it for a run). `round(x, 2)` is the way to a scale.
- **One comparison** serves `=` `<>` `<` `>` `<=` `>=`, `between`, `in`, `find`, `case` and `sort(list, 'text')`: numbers as numbers, dates as dates (text that names a date is read as one; any other text against a date is an error), text by the Unicode collation in NFC (`'apple' < 'Zebra'`, and `é` as one character or two is the same). `'' = 0` is false: ask `is_empty(x)`. `num('')` is 0. Code-point order is `sort(list, 'code')`.
- `count(x [, mark])` counts **elements** (of a collection, a list, or a dynamic array cut at `fm`, `vm`, `sm`, `tm`; no mark: at `fm` and `vm`, as `in` and `find` do); `occurrences(s, part)` counts how often a part occurs (the old two-argument `count`, B0208). `mod(a, b)` takes the sign of the divisor (`mod(-7, 3)` is 2); `rem` is removed. `true` and `false` are boolean constants (a collection holds JSON `true` / `false`; `@true` and `@false` are removed, B0203); a JSON null read from a collection stays distinct from `''` (`is_null(x)`).
- **Dates and times have types.** A value read from a `date` field is a date, not a number. `d + 30` stops with `sys.tag.conversion`; use
  `DATE_ADD(d, 30)`, `DATE_DIFF(a, b)`, `ISO_DATE(n)`, `DAY_NUMBER(iso)`. Compare dates with dates.
- **Operators**: `**` chains and mixed `AND` / `OR` group left to right in the old dialects, unlike most languages, so WebMV refuses to guess:
  mixed `AND`/`OR` without parentheses is B0120, a `**` chain is B0121 and unary minus with `**` is B0122. Always parenthesise.
  `and` / `or` stop at the first answer (the right side is not worked out when the left decides). One spelling for each operator: `= <> < > <= >=`,
  `matches`, `:`, `and`, `or`, `**`; `a between low and high` and `a in (x, y)` / `a in list` (and `not between`, `not in`) test ranges and membership,
  comparing by kind (a date against text reads the text as an ISO date).
- **Control**: `IF c THEN ... ELSE ... END`, `FOR/NEXT`, `FOR EACH v IN s`, `LOOP ... WHILE|UNTIL ... REPEAT`, `BEGIN CASE ... CASE ... END CASE`,
  `TRY ... CATCH name ... END`, `THROW`, `STOP`, `RETURN`, `subroutine name(...) ... end subroutine` called with `CALL name(args)` (there is no GOTO, GOSUB or label; an argument goes by value unless the parameter says `byref`), `BEGIN TRANSACTION ... COMMIT / ROLLBACK ... END TRANSACTION`.
  The additions below (all optional, none changes old code) make newer-style programs shorter and clearer.
- **Additions you may use in new code** (the compiler's own list is in [reference.md](reference.md); each refusal has a code, `wmv basic explain CODE`):
  - Parameters: `subroutine s(a, byref b, c = 'dflt', d as integer)`. An argument goes by value: the routine works on a copy, unless the parameter says `byref`, which hands its value back to the caller's variable when the routine returns (a plain `function` may take it too,
    a `safe function` never: B0277), so the caller must pass a variable (an expression is B0165); a default is a constant expression (B0166); a call may name arguments after the positional ones,
    `call ship('A1', insured = true)`, when the callee is a routine of the file or a program of the project (B0167 for an unknown name, with a did-you-mean).
    Use `byref` (not `IN` / `OUT`) outside API subroutines (B0243); `byval` is a word again, optional and by value, and `byval byref` on one parameter is B0279.
  - `begin case n` with `case 1 to 4, 7`, `case is > 100`, `case 'A', 'B'`, `case else` (the bare `begin case` with conditions is unchanged).
  - `$'Order {id} total {format(total, decimals = 2, width = 8)}'` interpolates (`{{` `}}` are literal braces); never build text with `:` chains when this reads better.
  - `try ... catch [name] ... finally ... end try`: FINALLY runs on every way out, including `return`, `exit` and `continue`; `catch` with no name takes every error.
    Use it to release locks and close files.  - `local a, b = 0, c as integer, d as number(2)` (routine-scope names; types TEXT NUMBER NUMBER(n) INTEGER DATE TIME DATETIME BOOLEAN JSON refuse a wrong kind with
    `sys.program.datatype.mismatch`, never converting). `enum status` ... `end enum` (members `status.open`, counted from 0) and `const rate = 0.2` are constants.
  - Collections: `cfg = collection { name: 'webmv', tags: ['a', 'b'], size: 3 }`, `cfg{'size'}`, `cfg{'size'} = 4`, `list(1, 2)`, `add lst, 3`, `count(c)`, `has(c, k)`, `is_null(c{'k'})`,
    `keys(c)`, `jparse(text)`; `for each k, v in cfg`. A collection is JSON text with a `json` tag; reading a missing element is an error, not an empty value.
  - `exit for` / `exit loop` / `continue for` (optionally `exit for i`) leave the loop you name.
  - Functions: `split(s, sep)` (a list) and `join(list, sep)`, `starts_with`, `ends_with`, `replace(s, old, new)`, `min` / `max` / `clamp` / `coalesce`,
    `add_months`, `year`, `month`, `day`, `weekday` (1 Monday to 7 Sunday), `date_format(d, 'yyyy-mm-dd')`.
- **Files**: `OPEN 'ORDERS' TO f ELSE ...`, `READ rec FROM f, id THEN|ELSE ...`, `WRITE rec TO f, id`, `DELETE f, id`, `READU` + `RELEASE` for locks,
  `SELECT f` / `READNEXT id` (always with `ELSE`), `OPEN ... ELSE` and `READ ... ELSE` are the normal not-found paths.
  `READNEXT` bare, `LOCK` without ELSE, a lock-taking read without LOCKED, `STOP` inside a subroutine and a transaction without COMMIT or ROLLBACK are lint warnings (B2008, B2027-B2029, B2026).
- **Stored forms**: a program sees the stored forms the catalog types: dates as `2026-04-01`, money as `100.00`. `$LEGACY_FORMS` at the top of an
  imported program restores day numbers and scaled integers so old arithmetic keeps working. Do not add it to new code.

## Catalog-aware access

`REC<ORDERS::ORDER_DATE>` names the file and the field and compiles to the field's position. An unknown file or field is a compile error
(B0140, checked only when the check is given a catalog: pass `db` to `check` or `--db` to `wmv project check`). Plain `REC<QTY>` keeps the
old meaning: QTY is a **variable**. `rec<order_date>` looks like a catalog field but reads a variable; lint B2011 flags it. Prefer the `FILE::FIELD` form.

## API subroutines (callable from outside, from jobs and as form handlers)

```
subroutine order_price(order_id as text, rate as number, total as number out) api
* Returns the order's amount plus tax at the given rate (0.2 = 20 percent).
open 'ORDERS' to f else stop 'no ORDERS file'
read rec from f, order_id else
  total = 0
  return
end
amount = rec<orders::amount>
total = round(amount * (1 + rate), 2)
return
end
```

- Every parameter of an `API` subroutine is typed (`AS TEXT|NUMBER|INTEGER|BOOLEAN|DATE|TIME|DATETIME|JSON|LIST`, add `OUT` for results, `INOUT`
  for both). A missing type is B0161; one vocabulary serves every signature (`TEXT`, `NUMBER`, `NUMBER(n)`, `INTEGER`, `DATE`, `TIME`,
  `DATETIME`, `BOOLEAN`, `JSON`), an unknown type is B0163, and `STRING` / `DECIMAL(n)` / `LIST` are removed (B0205). `byref` is not used on API signatures (B0169).
- A program becomes a **form handler** (`load` / `save` in a `form/1` file) only with exactly `(record AS JSON, result AS JSON OUT)`; deploy refuses
  anything else (`form.handler_missing`, `form.handler_signature`).
- An API run starts clean: no select lists, no DATA queue. `COMMON` and the matrix statements (`DIM`, `MAT`, `MATREAD`, `MATWRITE`) are removed (B0202, B0201): share state through module-level variables of a module (`use name`) or session values, and use lists, collections and record values.
- **Formats and Invalid values.** There are no code strings and no mask strings. `format(value [, name or pattern] [, decimals = n, width = n, align = 'left'|'right'|'center', fill = '0', thousands = true, negative = 'parentheses', currency = true])` writes a value for a person (named formats `date.short` `date.long` `date.iso` `time.short` `time.iso` `datetime.short` `datetime.iso` `money` `number` `percent`; patterns such as `'yyyy-mm-dd'`, `'dd/mm/yyyy hh:mm'`, `'dddd d mmmm'`); `parse(text, kind [, format])` reads what a person typed (`'date'`, `'time'`, `'datetime'`, `'number(2)'`, `'integer'`, `'boolean'`, `'json'`). `fmt`, `oconv`, `iconv` and `x 'R2'` are compile errors (B0199, B0198, B0182) that `wmv basic convert` rewrites. Bad data never stops a program: text that does not parse, or a stored value that does not fit its field's type, is an **Invalid value** (`is_invalid(x)`, `original(x)`; it propagates through every operator and function, matches no comparison, prints as `<invalid: text>`; `record.invalid` when written to a checked field). Bad code still stops: a wrong kind into a typed variable, `date + 1` (write `date_add`).
- **The dot has one meaning, "a member of"** (`session.user`, `status.paid`, a field of a record): **names hold no dot**. Variables, constants, functions, subroutines, modules, labels and the catalog's file and field names are letters, digits and `_` (`with_vat`, `order_total`), and so are the language's own words (`date_add`, `is_invalid`, `starts_with`, `insert_sorted`, `replace_at`, `os_execute`). A dotted name is B0207, naming the `_` form; `wmv basic convert` rewrites them. Named formats (`'date.short'`) and error codes in catch / throw (`record.invalid`) keep their dots: they are values.
- **Named values** replace `@` variables: `fm vm sm tm`, `true false`, `today()`, `now()`, `session.user`, `session.database`, `session.language` (B0203). `use name` replaces `$include` / `$insert` (B0204). A routine closes with `end subroutine` / `end function` (`local subroutine` is gone: B0241).
- **`EXECUTE` of text built from data is an error in API-reachable code** (B0141). Write the sentence in place, `EXECUTE 'literal' USING params` (`EXECUTE QUERY` and `EXECUTE COMMAND` are removed: B0159, B0160); to run another program write `CALL name(args)`.
  Never splice values into query text; pass them as parameters.
- Arguments go by value everywhere (a `use`d whole-file routine too): a routine's assignment to a parameter changes only its copy. Write `byref` before a
  parameter where the caller's variable should change (the caller must then pass a variable: an expression is B0165; a function may take `byref` too, a `safe function` may not). B0254 says so on an old whole-file subroutine or function.
- **What an agent cannot do with a program**: a program with definer rights (`RUNS AS`) or operating-system (`os`) access needs an administrator's trust by source
  digest (`wmv trust`); an agent never asks for those. `call_subroutine` runs only subroutines that run with the caller's rights, as the approving person.

## What the old dialects had that WebMV refuses, and what to write instead

| Old construct | WebMV | Instead |
|---|---|---|
| `$EXECUTE`, `$NOCASE_STRINGS`, `$MODE UV.LOCATE`, `$DEBUG`, `$INTERNAL` | compile error (B0101-B0103) | remove; for a case-blind comparison write `upcase(a) = upcase(b)` |
| `CRT`, `DISPLAY`, `ABORT`, `EQUATE`, `CASE 1`, `LOCATE`, `GOTO`, `GOSUB`, labels, `x[1,2]`, `EQ` `NE` `#` `CAT` `&` `ANDALSO` `~=`, `;*` comments, `x 'R2'` | B0174-B0191 | the one current spelling each message names; `wmv basic convert PATH --write` rewrites a program and lists what needs a person |
| `SYSTEM(n)` magic keys | B0106 | the named function in [reference.md](reference.md) (`wmv basic explain B0106`) |
| `TTYGET` / `TTYSET`, printer pass-through | B0104, B0105 | none: WebMV has no terminal, so there are no terminal modes; produce a document instead of printer bytes |
| `INPUT` (every form), `DATA`, `PROMPT`, `ECHO`, `BREAK`, `SCREEN`, `KEYIN`, `@(x,y)`, `@CRTWIDE` and the rest of the terminal | B0276 | a **parameter** for a value the program needs (`subroutine name(a, b)`), a **form** for a person's answer. WebMV has no terminal: never write one |
| debugging objects | B0107 | `wmv basic test` and the structured run-time errors |
| `@AM`, `@SVM`, `@USER`, `@FILENAME` and other removed `@` variables | B0109 | the `@` variables listed in [reference.md](reference.md) |
| `KERNEL`, `OPTION`, `PTERM`, `TESTLOCK`, `GETLOCKS` | restricted (B0108) | not available to ordinary programs |
| `EXECUTE 'LIST ':x` in API code | B0141 | `EXECUTE 'LIST ORDERS WHERE x = :x' USING x = x`, or a parameterised query |
| a variable read but never assigned | B0111 (with did-you-mean) | fix the typo; there are no declarations |
| `a OR b AND c`, `2**3**2` | B0120, B0121 | parentheses |
| `date + 30`, `date > 20000` | `sys.tag.conversion` | `DATE_ADD`, `DAY_NUMBER` |
| 19.999 into a 2-decimal field | `sys.data.scale` | `ROUND(x, 2)` first |

Statements that only make sense on a printer (`PRINTER`, `COMO`, print units, NLS and time-zone statements) and
sockets, embedded Python, mail raise `sys.feature.not_yet_available` naming the construct when reached, or are compile errors. `HUSH`, `HEADING`, `FOOTING`,
`PAGE`, `CLEARCOMMON` and task `LOCK` / `UNLOCK` work. There is no terminal (WebMV is at home on the web): `INPUT`, `DATA`, `SCREEN`, `@(col,row)` and the other terminal statements are the compile error B0276, so a program's input is its parameters and a person's answer is a form. Do not write a terminal program.
Most of SD's own system programs (dictionary editor, account tools, anything calling `KERNEL()` or `$INTERNAL`) are not BASIC here: do not port them.

## Tests: `wmv basic test`

A TEST program starts with `test 'name'` (so `ASSERT` is allowed only there: B0164). It runs with a frozen clock, a seeded random generator, the program's parameters
filled from the sidecar's `args` and an **in-memory** database loaded from the sidecar `NAME.json`, so it never touches real data.

```
test 'order total with tax'
open 'orders' to f then null else stop 'orders missing'
read r from f, '1001' then null else stop 'no 1001'
rate = 0.2
total = r<2> * (1 + rate)
assert total = 14.4, 'twelve plus twenty percent'
assert today() = '2026-11-23', 'the clock is frozen'
```

with `NAME.json` next to it:

```
{"clock":"2026-11-23T10:30:00","seed":3,
 "files":{"orders":{"fields":[{"name":"order_date","type":"date"},{"name":"amount","type":"number(2)"},{"name":"state","type":"text"}]}},
 "fixtures":[{"file":"orders","id":"1001","fields":["2026-11-20","12.00","TX"]}],
 "expect_output":"total    14.40\n"}
```

Other sidecar keys: `args` (a list of values for the program's parameters, in order; the test declares them with a top-level `subroutine NAME(a, b)` after its `test 'name'` line; `input` is refused), `stubs` (fixed answers for `CALL` and `EXECUTE`). `wmv basic test DIR` runs every test under a directory; `--json` gives
structured results with line coverage.

## Running a program for real

`wmv basic run FILE` runs it; `--arg VALUE` (repeatable) fills its parameters in order (`--input` is refused), `--project DIR` is where `CALL` and `USE` look. `--db FILE` opens a database,
and **while `wmv serve` has the database the command is refused** (one owner per database). So with a running server you test with `wmv basic test`
and `check`, and you try a deployed candidate through the API (`POST /api/v1/dbs/{db}/call/NAME?version=N`, a developer's own call), not with `basic run --db`.
Never point `basic run --db` at a production data folder.

## Rules for you

- Write lower-case names for files and programs; keep each program small and named for what it does.
- Fix the cause of a diagnostic; never silence it with a construct the table above says is refused.
- Do not claim a program works until `check` is clean and a TEST has passed. Say which you ran.
- A program that reads or writes a file with encrypted fields cannot see the values: files with encrypted fields are closed to programs. Do not work around it.
