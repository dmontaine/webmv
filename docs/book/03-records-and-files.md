Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 3. Records and files

**Goal.** By the end of this chapter you can make a file, write records into it before you describe them, choose ids, put lists of
values into a record, and look at what you stored in four ways: a listing, JSON, a program and the studio. You also know why WebMV
keeps text in one standard form and how it puts text in order.

**What you need.** A built `wmv` on your path ([chapter 2](02-installing.md) outlines the install). Chapter 1 explains the model of
file, record, field, value and subvalue; [chapter 6](06-basic-from-the-beginning.md) teaches the language of the programs here, so
read its first sections if `print`, `for` or `:` is new to you. The programs are in `docs/book/examples_bp/programs/`, one file for
each listing; the commands below expect to be run in a folder that holds a `programs` folder with them. Every command makes its
own scratch database in a folder `shop_data`, so nothing of yours is touched.

## 3.1 A file and its first record

A **file** is a named place for records of one kind. The bicycle shop will have a file of customers, a file of products, a file of
orders and a file of repairs. A **record** is one thing in a file: one customer, one order.

Make a database called `shop`, and a file in it called `CUSTOMERS`. File names are written in capital letters in this book, as the
catalog will give them.

```wmv-run
mkdir -m 700 shop_data
wmv db create shop --data-dir shop_data
wmv catalog define CUSTOMERS --data-dir shop_data --db shop
```

```output
made master key file shop_data/system.master (a development convenience: keep it apart from the data)
created database shop
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
```

Every catalog change answers with two members at the end. `catalog_version` is the catalog's version after the change, and `affected_programs` lists the deployed programs the change newly warns about or holds (empty here, because no program is deployed yet). The [catalog reference](../catalog.md) says what a held program is.

Three things to notice.

- `wmv db create` made the database and a **master key** that opens it. The key sits beside the data here, which is only a
  convenience for learning. [Chapter 16](../security.md) says where a real key lives.
- `wmv catalog define` made the file. It gave the file a name and nothing else: **it did not say what is in a record.** That comes
  in chapter 4.
- Every `wmv` command that opens a database takes `--data-dir`, the folder that holds it. The default is `/var/lib/wmv`, which an
  ordinary user cannot write, so the examples always name a folder.

Now write a record. A program does it; the program below builds the record in a variable and writes it under an
id. The new words are `write`, `fm` and `dcount`:

```wmv-basic file=ch03_first_customer.bas
// Chapter 3, section 3.1: Write a record before you describe it
rec = ''
rec<1> = 'Zürich Bikes'
rec<2> = 'CA'
rec<3> = '20260115'
rec<4, 1> = '555-0100'
rec<4, 2> = '555-0123'
rec<4, 3> = '555-0177'
rec<5, 1> = 'shop'
rec<5, 2> = 'mobile'
rec<5, 3> = 'workshop'
write rec to customers, 'C1001'
print 'written C1001 with ':dcount(rec, fm):' fields'
end
```

- There is no `open`: a file is named where it is used, here `customers` after `write rec to`. The name is the file's own, and
  upper or lower case does not matter. A file that does not exist is an error the program stops at.
- `rec<1>` is the first **field** of the record. `rec<4, 2>` is the second **value** of the fourth field.
- `write rec to customers, 'C1001'` stores the record under the id `C1001`. If a record with that id exists, it is replaced.
- `dcount(rec, fm)` counts the fields; `fm` is the field mark, a constant of the language.

The program needs the database, so it is run with `--db`, which names the database, `--data-dir`, the folder that holds it, and
`--key-file`, the master key that `wmv db create` made:

```wmv-run
wmv basic run programs/ch03_first_customer.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
written C1001 with 5 fields
```

**Try it.** Change the program so that the customer has a different name and a different id, and run it again. Read
section 3.4 to see how to look at the result.

## 3.2 Ids

The **id** is the name by which you ask for a record. You choose it when you write the record, and it is the one thing that is
never part of the fields. The shop uses `C1001` for a customer and `O1` for an order. Four things to know about ids.

- **An id is text.** `C1001` is not a number, and `O10` sorts before `O2` as text does.
- **An id is never empty.** The next program tries to write one:

```wmv-basic file=ch03_empty_id.bas
// Chapter 3, section 3.2: An id must not be empty
rec = 'No Name':fm:'XX'
write rec to trial, ''
print 'this line is never reached'
end
```

`TRIAL` is a second file, for experiments. It is made first, and the program is run:

```wmv-run
wmv catalog define TRIAL --data-dir shop_data --db shop
wmv basic run programs/ch03_empty_id.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output exit=1
{"file":"TRIAL","keyspace":41,"catalog_version":2,"affected_programs":[]}
sys.file.illegal_id: Illegal record id: it is empty at line 3 of ch03_empty_id
  called from ch03_empty_id line 3
```

The error has a code, `sys.file.illegal_id`, and names the line. A program stops at an error unless it asks to catch it
(chapter 7). An id should also not hold a control character such as a tab, or start or end with a space.

- **An id is kept in the standard form called NFC.** This needs a few words. The letter `é` can be one character, or the letter `e`
  followed by a separate accent. On a screen the two look the same. They are different characters to a computer, so an older system
  would keep `café` typed one way and `café` typed the other way as two records. WebMV turns every id into the **NFC** form, where
  such a pair is the single character, so both spellings name **one** record:

```wmv-basic file=ch03_ids.bas
// Chapter 3, section 3.2: Ids, and what wmv does to them
plain = 'caf':char(233)
combined = 'cafe':char(769)
print 'plain id has ':len(plain):' characters'
print 'combined id has ':len(combined):' characters'
rec = 'Café Cycles'
write rec to trial, plain
if has(trial, combined) then
   back = read(trial, combined)
   print 'the combined spelling finds: ':back
else
   print 'the combined spelling finds nothing'
end if
end
```

```wmv-run
wmv basic run programs/ch03_ids.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
plain id has 4 characters
combined id has 5 characters
the combined spelling finds: Café Cycles
```

The record was written under the four-character id and found under the five-character one. `char(233)` is `é`, and `char(769)` is
the separate accent. This is the same in the API, in queries and in imports.

- **You can ask WebMV to look for bad ids.** `wmv db check-ids` lists ids that are not in NFC form or break the rules above, and
  changes nothing:

```wmv-run
wmv db check-ids shop --data-dir shop_data
```

```output
shop: every record id is in NFC form and follows the id rules
```

**Try it.** In `ch03_ids.bas`, write a record under the id `Müller` typed with a single `ü`, and read it back with the id typed as
`u` plus the character `char(776)` (a combining accent). Does it find the record?

## 3.3 Fields, values and groups

A record is a list of **fields**. Each field is a list of **values**. Each value is a list of **subvalues**. You met the three
levels in chapter 1. This section works with them.

Until you describe a file, a field has no name. It has a **position**: the first field is `F1`, the second `F2`, and so on. The
shop's customer record, as the programs in this chapter write it, has these positions:

| Position | Holds | Values |
|---|---|---|
| 1 | the customer's name | one |
| 2 | the state | one |
| 3 | the date the customer started, as `YYYYMMDD` | one |
| 4 | phone numbers | one for each number |
| 5 | the kind of each phone number | one for each number |

Fields 4 and 5 belong together: the first value of field 5 says what kind the first value of field 4 is. Fields that belong
together like this are called a **group**. A group is made of ordinary fields whose values stay parallel. Chapter 4 gives the group
a name.

The next program reads the record back and looks at its parts:

```wmv-basic file=ch03_show_customer.bas
// Chapter 3, section 3.3: Read a record back and look at its parts
if not has(customers, 'C1001') then
   stop 'no C1001'
end if
rec = read(customers, 'C1001')
print 'name:   ':rec<1>
print 'state:  ':rec<2>
print 'since:  ':rec<3>
print 'phones: ':dcount(rec<4>, vm)
for i = 1 to dcount(rec<4>, vm)
   print '  phone ':i:' is ':rec<4, i>
next i
end
```

```wmv-run
wmv basic run programs/ch03_show_customer.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
name:   Zürich Bikes
state:  CA
since:  20260115
phones: 3
  phone 1 is 555-0100
  phone 2 is 555-0123
  phone 3 is 555-0177
```

- `rec = read(customers, 'C1001')` fetches the record. `has(customers, 'C1001')` asks first whether there is one, so that the
  program can say `stop` with its own message when there is none.
- `dcount(rec<4>, vm)` counts the values of field 4; `vm` is the value mark.
- A **subvalue** is one level deeper still: a value that is itself a list. The shop does not need one yet.

The date is `20260115`, eight digits. That is how WebMV stores a date; chapter 4 says why and how a person sees it as `2026-01-15`.

The rest of the shop's records follow. The marks are written out in these programs, so that you can see how a record is built in
one line: a colon joins pieces, `fm` ends a field and `vm` ends a value.

```wmv-basic file=ch03_more_customers.bas
// Chapter 3, section 3.3: More customers, with the marks written out
rec = 'Acme Tools':fm:'NY':fm:'20260220':fm:'555-0142':fm:'shop'
write rec to customers, 'C1002'
rec = 'Blue Fox':fm:'CA':fm:'20260302':fm:'555-0188':vm:'555-0189':fm:'shop':vm:'mobile'
write rec to customers, 'C1003'
rec = 'Édith Vélos':fm:'WA':fm:'20260318'
write rec to customers, 'C1004'
rec = 'zed cycles':fm:'OR':fm:'20260402':fm:'555-0166':fm:'mobile'
write rec to customers, 'C1005'
print 'written four more customers'
end
```

Customer `C1004` has no phone, so her record has three fields only. A field that is not there is empty.

```wmv-basic file=ch03_products.bas
// Chapter 3, section 3.3: The products, bikes and parts
rec = 'Roadster':fm:'bike':fm:'449.99':fm:'red':vm:'black'
write rec to products, 'P100'
rec = 'Gravel Pro':fm:'bike':fm:'799.00':fm:'green'
write rec to products, 'P101'
rec = 'City Commuter':fm:'bike':fm:'389.50':fm:'blue':vm:'white':vm:'black'
write rec to products, 'P102'
rec = 'Helmet':fm:'part':fm:'39.90':fm:'black':vm:'white'
write rec to products, 'P200'
rec = 'Chain':fm:'part':fm:'12.50'
write rec to products, 'P201'
rec = 'Lock':fm:'part':fm:'24.00'
write rec to products, 'P202'
print 'written six products'
end
```

The products record has these positions: the name, the kind (`bike` or `part`), the price and the colours it comes in, one value
for each colour.

An order is the interesting record. Its first three fields are single. Then come three fields that belong together, the **lines**
of the order: the product, the quantity and the unit price, one value of each for each line. The last field is the total.

| Position | Holds | Values |
|---|---|---|
| 1 | the customer's id | one |
| 2 | the date, as `YYYYMMDD` | one |
| 3 | the status: `OPEN`, `PAID` or `VOID` | one |
| 4 | the product of each line | one for each line |
| 5 | the quantity of each line | one for each line |
| 6 | the unit price of each line | one for each line |
| 7 | the total of the order | one |

```wmv-basic file=ch03_orders.bas
// Chapter 3, section 3.3: The orders, each with its lines
// fields: customer, date, status, then the lines (product, quantity, unit price), then the total
rec = 'C1001':fm:'20260401':fm:'OPEN':fm:'P100':vm:'P200':fm:'1':vm:'1':fm:'449.99':vm:'39.90':fm:'489.89'
write rec to orders, 'O1'
rec = 'C1001':fm:'20260409':fm:'PAID':fm:'P201':fm:'3':fm:'12.50':fm:'37.50'
write rec to orders, 'O2'
rec = 'C1003':fm:'20260410':fm:'OPEN':fm:'P101':vm:'P202':fm:'1':vm:'1':fm:'799.00':vm:'24.00':fm:'823.00'
write rec to orders, 'O3'
rec = 'C1005':fm:'20260412':fm:'PAID':fm:'P200':fm:'2':fm:'39.90':fm:'79.80'
write rec to orders, 'O4'
rec = 'C1003':fm:'20260502':fm:'OPEN':fm:'P201':vm:'P202':fm:'2':vm:'1':fm:'12.50':vm:'24.00':fm:'49.00'
write rec to orders, 'O5'
print 'written five orders'
end
```

Make the two files and run the three programs:

```wmv-run
wmv catalog define PRODUCTS --data-dir shop_data --db shop
wmv catalog define ORDERS --data-dir shop_data --db shop
wmv basic run programs/ch03_more_customers.bas --db shop --data-dir shop_data --key-file shop_data/system.master
wmv basic run programs/ch03_products.bas --db shop --data-dir shop_data --key-file shop_data/system.master
wmv basic run programs/ch03_orders.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
{"file":"PRODUCTS","keyspace":42,"catalog_version":3,"affected_programs":[]}
{"file":"ORDERS","keyspace":43,"catalog_version":4,"affected_programs":[]}
written four more customers
written six products
written five orders
```

Amounts such as `37.50` are written as text with two decimals here, because the file has no description yet and WebMV keeps what you
give it. Chapter 4 describes the amount fields as money, and `12.50` stays `12.50`.

**Try it.** Add an order `O6` for `C1002` with one line: two locks (`P202`) at `24.00`. Work out the total yourself, and write
all seven fields.

## 3.4 Looking at records

You can look at the same record in four ways. All four show the same stored data.

**A listing.** `wmv query run` runs a sentence of the query language; chapter 5 teaches it. For now, `LIST` shows the columns you name,
and a field with no description is named by its position:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 F2 F3' --data-dir shop_data --db shop
```

```output
ID     F1            F2    F3
-----  ------------  ----  --------
C1001  Zürich Bikes  CA    20260115
C1002  Acme Tools    NY    20260220
C1003  Blue Fox      CA    20260302
C1004  Édith Vélos   WA    20260318
C1005  zed cycles    OR    20260402
5 record(s) listed
```

A field with several values shows them separated by commas, and a missing field shows nothing:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 F4 F5' --data-dir shop_data --db shop
```

```output
ID     F1            F4                            F5
-----  ------------  ----------------------------  ----------------------
C1001  Zürich Bikes  555-0100, 555-0123, 555-0177  shop, mobile, workshop
C1002  Acme Tools    555-0142                      shop
C1003  Blue Fox      555-0188, 555-0189            shop, mobile
C1004  Édith Vélos
C1005  zed cycles    555-0166                      mobile
5 record(s) listed
```

`F4.2` is the second value of field 4:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 F4.2' --data-dir shop_data --db shop
```

```output
ID     F1            F4.2
-----  ------------  --------
C1001  Zürich Bikes  555-0123
C1002  Acme Tools
C1003  Blue Fox      555-0189
C1004  Édith Vélos
C1005  zed cycles
5 record(s) listed
```

A listing can show the lines of an order too. Order `O3` has two lines, so each of its line fields has two values:

```wmv-run
wmv query run 'LIST ORDERS F2 F4 F5 F6 F7 WHERE F1 = "C1003"' --data-dir shop_data --db shop
```

```output
ID    F2        F4          F5    F6             F7
----  --------  ----------  ----  -------------  ------
O3    20260410  P101, P202  1, 1  799.00, 24.00  823.00
O5    20260502  P201, P202  2, 1  12.50, 24.00   49.00
2 record(s) listed
```

**JSON.** `wmv dump` prints the records of one file as JSON, one line each, and `--format json` gives a query as JSON. This is the
form that programs and the API use. The three levels are three nested lists: the record's `fields` is a list of fields, each field
is a list of values, and each value is a list of subvalues. Read the first line below from the outside in: `O1` has seven fields,
and its fourth field has two values, `P100` and `P200`.

```wmv-run
wmv dump --file ORDERS --key-file shop_data/system.master shop_data/shop
wmv query run 'LIST ORDERS F2 F3 WHERE F1 = "C1001"' --format json --data-dir shop_data --db shop
```

```output
{"id":"O1","fields":[[["C1001"]],[["20260401"]],[["OPEN"]],[["P100"],["P200"]],[["1"],["1"]],[["449.99"],["39.90"]],[["489.89"]]]}
{"id":"O2","fields":[[["C1001"]],[["20260409"]],[["PAID"]],[["P201"]],[["3"]],[["12.50"]],[["37.50"]]]}
{"id":"O3","fields":[[["C1003"]],[["20260410"]],[["OPEN"]],[["P101"],["P202"]],[["1"],["1"]],[["799.00"],["24.00"]],[["823.00"]]]}
{"id":"O4","fields":[[["C1005"]],[["20260412"]],[["PAID"]],[["P200"]],[["2"]],[["39.90"]],[["79.80"]]]}
{"id":"O5","fields":[[["C1003"]],[["20260502"]],[["OPEN"]],[["P201"],["P202"]],[["2"],["1"]],[["12.50"],["24.00"]],[["49.00"]]]}
{"columns":[{"name":"ID","heading":"ID","type":"text","many":false},{"name":"F2","heading":"F2","type":"auto","many":false},{"name":"F3","heading":"F3","type":"auto","many":false}],"rows":[["O1","20260401","OPEN"],["O2","20260409","PAID"]],"row_count":2,"rows_held":2,"offset":0}
```

**The API.** The same record is one HTTP request away. Everything in the studio is built on these requests. The block below makes a
person `dev`, turns on API access for that person and for the database (both are off as delivered), makes a **token** that can only
read, starts the server, asks for one record, and stops the server. The file is not described yet, so the API will show a record of it
only by position, which a developer asks for with `?view=raw` (chapter 4 describes the fields; then the API shows them by name).
A token is a secret that lets a program act for a person; chapter 16 says more, and the token is kept in a variable here so that it
is never printed. The answer carries an ETag that is different on every run, so `jq` leaves it out.

```wmv-run
wmv user add dev --generate-password --data-dir shop_data > /dev/null
wmv user role dev developer --db shop --data-dir shop_data
wmv user api dev on --data-dir shop_data
wmv db api shop on --data-dir shop_data
TOKEN=$(wmv token create --user dev --db shop --role developer --scopes read --days 1 --data-dir shop_data 2>/dev/null)
wmv serve --data-dir shop_data --socket s.sock > serve.log 2>&1 &
SERVER=$!
sleep 2
curl -s --unix-socket s.sock -H "Authorization: Bearer $TOKEN" "http://x/api/v1/dbs/shop/files/CUSTOMERS/records/C1002?view=raw" | jq -c 'del(.etag)'
kill -TERM $SERVER
wait $SERVER
```

```output
dev is developer of shop
api access of dev is on
API tokens in shop are on
{"id":"C1002","fields":[[["Acme Tools"]],[["NY"]],[["20260220"]],[["555-0142"]],[["shop"]]],"masked":[]}
```

A database has **one owner at a time**. While `wmv serve` runs, it owns the database, and a command such as `wmv query run` is refused
with a message that names the server. That is why the block stops the server before it ends. With the server running, use the API
or the studio; with it stopped, use the command line.

**The studio.** Open the studio in a browser and sign in. Under *Databases*, choose `shop`. The page lists its files; choose
`CUSTOMERS`, and the page lists its records. Choose a record, and the **record editor** shows its fields, values and subvalues as
nested lists, as in the JSON above. If someone else saved the record while you were looking at it, the editor shows both versions
and lets you choose; nothing is lost silently. A developer also gets a **sheet** view of a file: rows are records and columns are
the fields the catalog names, so the sheet becomes useful after chapter 4. The studio uses only the API, so it shows exactly what
the API shows.

**Try it.** List the orders of customer `C1001` with the fields 2 and 3, then list the same two fields as CSV by adding
`--as csv` to the command.

## 3.5 Text, Unicode and the order of text

All text in WebMV is **UTF-8**. A name may hold any letter of any script, an accent, or a symbol, and WebMV stores it as it was typed.
The customer `Édith Vélos` is stored and listed like any other. Chapter 6 showed that `len` counts characters, not bytes.

When WebMV puts text in **order**, it does not sort by character code, which would put every accented letter after `z`. It sorts by
the **Unicode collation**, the order that people expect: an accented letter sits beside its plain letter, lower case sorts before
upper case of the same word, punctuation and spaces come before digits, and digits come before letters. The same order is used by
`BY`, by the `<` and `>` tests and by the indexes, so a listing and a search never disagree. Add `BY F1` to sort the customers by
name:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 BY F1' --data-dir shop_data --db shop
```

```output
ID     F1
-----  ------------
C1002  Acme Tools
C1003  Blue Fox
C1004  Édith Vélos
C1005  zed cycles
C1001  Zürich Bikes
5 record(s) listed
```

`Édith Vélos` is between `Blue Fox` and `zed cycles`, as in a dictionary, and `zed cycles` comes before `Zürich Bikes` because
`e` comes before `u`, whatever the case. The order is the same for every language; it is not tailored to one. (Swedish, for example,
puts `å` after `z`. That would be a later setting for the whole database.)

**An equals test is exact.** Two spellings of one text, `é` as one character or as `e` plus an accent, are equal. Upper case and
lower case are **not** equal until you ask for it. State `CA` is not `ca`:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 WHERE F2 = "ca"' --data-dir shop_data --db shop
```

```output
ID    F1
----  ----
0 record(s) listed
```

```wmv-run
wmv query run 'LIST CUSTOMERS F1 WHERE F2 = "CA"' --data-dir shop_data --db shop
```

```output
ID     F1
-----  ------------
C1001  Zürich Bikes
C1003  Blue Fox
2 record(s) listed
```

Chapter 4 shows how to make a field case-blind, so that `ca` finds `CA`, when you describe it.

**Try it.** Sort the customers by state (`BY F2`), and read the order of the five states.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.** Each statement here was checked against the program.
>
> - **A file is defined by name, and it has no sizes.** There is no `CREATE.FILE` with a modulo or a type. `wmv catalog define`
>   makes a file, and files size themselves. Records can only be written to a file that exists.
> - **A record is still a dynamic array in a program, and a list of lists in the data.** `rec<4, 2>` reads and writes as you expect,
>   and `fm` and `vm` are constants. Stored and dumped, the record is the three nested lists of section 3.4, not a string with
>   marks in it.
> - **Field 1 is the first field after the id.** The id is not field 0 and not a field: it is called `ID`. Positions are written
>   `F1`, `F2`, `F4.2` in a sentence.
> - **Ids are NFC, and an empty id is refused.** Two spellings of one id are one record. A file imported from SD whose ids would
>   merge this way is refused unless you ask for the merge ([importing-from-sd](../importing-from-sd.md)).
> - **Text is UTF-8 and sorted by the Unicode collation.** There are no one-byte habits, `len` counts characters, and an
>   accented name sorts beside its plain letter.
> - **An `=` test is exact and case-sensitive** unless the field is described as case-blind. There is no folding of case by
>   default.
> - **Dates are digits, not day numbers.** The shop stores `20260115`; chapter 4 explains the stored forms.

## Summary

- A **file** is a named place for records, made with `wmv catalog define`. A record is written under an **id**.
- You can write a record before you describe anything. An undescribed field is called by its position: `F1`, `F2`, `F4.2`.
- A record is fields, values and subvalues. Fields that belong together, such as the lines of an order, keep their values in step.
- An id is text, never empty, and kept in NFC form, so two spellings of one id are one record. `wmv db check-ids` finds bad ones.
- You can look at a record as a listing, as JSON (`wmv dump`, the API), from a program, or in the studio.
- Text is UTF-8 and sorts by the Unicode collation. `=` is exact.
- The shop now has customers, products and orders, and a scratch file `TRIAL`.

## Exercises

1. Write a record with the id `T1` in the file `TRIAL`: the name `Helmet` in field 1 and three colours in field 2. Read it back and
   print how many colours it has and the second one.
2. A customer's name is `Müller`. One person types the `ü` as a single character, and another types `u` followed by a combining
   accent, as the id of a new record. How many records are there when both are written?
3. List the name and state of the customers in state `WA` or `OR`, sorted by name.
4. Here is the stored record of order `O3`: `{"id":"O3","fields":[[["C1003"]],[["20260410"]],[["OPEN"]],[["P101"],["P202"]],[["1"],["1"]],[["799.00"],["24.00"]],[["823.00"]]]}`.
   How many lines does it have, which products are on them, and what is the total?

Answers: [appendix A](appendix-a-answers.md).

*Next: [chapter 4, describing your data](04-describing-your-data.md).*
