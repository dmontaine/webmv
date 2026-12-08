Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 5. Asking questions

**Goal.** By the end of this chapter you can ask the shop's database the questions a shop asks: which orders are open, what did we
sell in a month, which customers have not bought anything, who bought a bike. You can read the error when a question is wrong, and
you know the other doors to the same questions: a saved query, the studio's query builder, and the query tree that programs and AI
helpers send.

**What you need.** The database `shop` as [chapter 4](04-describing-your-data.md) left it, in the folder `shop_data`: described
files, and the orders `O1` to `O5`. To start here, run the blocks of chapters 3 and 4 in order.

## 5.1 A first question

A **query** is a sentence in plain, English-like words. It is the same sentence from the command line, from a program, from the
API and in the studio. It starts with a **verb**, then the file, then what you want to see:

```
VERB file columns WHERE conditions BY keys modifiers
```

`LIST` shows records, one row for each record, with the columns you name. The id is always the first column.

```wmv-run
wmv query run 'LIST CUSTOMERS NAME STATE SINCE' --data-dir shop_data --db shop
```

```output
ID     Name               STATE  SINCE
-----  -----------------  -----  ----------
C1001  Zürich Bikes       CA     2026-01-15
C1002  Acme Tools         NY     2026-02-20
C1003  Blue Fox           CA     2026-03-02
C1004  Édith Vélos        WA     2026-03-18
C1005  zed cycles         OR     2026-04-02
C1099  Dot Matrix Cycles  CA     2026-05-12
6 record(s) listed
```

Words of the language are not case-sensitive, but **names of files and fields are written as the catalog gives them**. With no
columns, `LIST` shows the id and every field the catalog has. A name that is not in the catalog is an error that names the closest
ones (section 5.9). `COUNT` gives the number of records:

```wmv-run
wmv query run 'COUNT ORDERS' --data-dir shop_data --db shop
```

```output
COUNT
-----
    5
1 record(s) listed
```

The quotes round the sentence belong to the shell, which would otherwise read the `>` and `"` in it. Inside the sentence, text is
written in `"double"` or `'single'` quotes.

`wmv query run` opens the database, so it is refused while `wmv serve` has it: use the API then, which takes the same sentence.

**Try it.** Run `LIST PRODUCTS` with no columns, and then `LIST PRODUCTS NAME PRICE`. What is the difference?

## 5.2 Choosing records: WHERE

`WHERE` keeps the records for which a condition is true. The simplest is a comparison:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE AMOUNT WHERE STATUS = "OPEN"' --data-dir shop_data --db shop
```

```output
ID    ORDER_DATE  AMOUNT
----  ----------  ------
O1    2026-04-01  489.89
O3    2026-04-10  823.00
O5    2026-05-02   49.00
3 record(s) listed
```

The comparisons are `=`, `<>`, `<`, `<=`, `>` and `>=`, and the test is made on the **type** of the field: numbers by value, dates by
date, text by the collation of chapter 3. Join conditions with `AND`, `OR` and `NOT`:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE AMOUNT WHERE STATUS = "OPEN" AND AMOUNT > 100' --data-dir shop_data --db shop
```

```output
ID    ORDER_DATE  AMOUNT
----  ----------  ------
O1    2026-04-01  489.89
O3    2026-04-10  823.00
2 record(s) listed
```

Other tests: `BETWEEN low AND high` is inclusive, `IN ["a", "b"]` is a list, `LIKE` matches a pattern with `%` for any run of
characters and `_` for one, `MATCHES REGEX` takes a regular expression. A date is written in quotes as ISO text:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE WHERE ORDER_DATE BETWEEN "2026-04-01" AND "2026-04-10"' --data-dir shop_data --db shop
wmv query run 'LIST CUSTOMERS NAME STATE WHERE STATE IN ["NY", "WA"]' --data-dir shop_data --db shop
wmv query run 'LIST CUSTOMERS NAME WHERE NAME LIKE "Z%"' --data-dir shop_data --db shop
```

```output
ID    ORDER_DATE
----  ----------
O1    2026-04-01
O2    2026-04-09
O3    2026-04-10
3 record(s) listed
ID     Name         STATE
-----  -----------  -----
C1002  Acme Tools   NY
C1004  Édith Vélos  WA
2 record(s) listed
ID     Name
-----  ------------
C1001  Zürich Bikes
1 record(s) listed
```

**Case.** Chapter 4 described `STATE` as case-blind with `--ci`, so `"ca"` finds `CA`. A field that is not case-blind compares
exactly.

```wmv-run
wmv query run 'LIST CUSTOMERS NAME WHERE STATE = "ca"' --data-dir shop_data --db shop
```

```output
ID     Name
-----  -----------------
C1001  Zürich Bikes
C1003  Blue Fox
C1099  Dot Matrix Cycles
3 record(s) listed
```

**A star in an equals test is not a wildcard.** An `=` test compares exactly, so `"Z*"` looks for a name that is really `Z*`. The
query runs, finds nothing, and tells you what you probably meant:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME WHERE NAME = "Z*"' --data-dir shop_data --db shop
```

```output
warning: NAME = "Z*" compares exactly: * and ? are ordinary characters in a value, as in SD; did you mean LIKE "Z%"?
ID    Name
----  ----
0 record(s) listed
```

**AND and OR must not be mixed without brackets.** Many people read `a OR b AND c` as `a OR (b AND c)`, and many read it from left to
right. WebMV will not choose for you:

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = "OPEN" OR AMOUNT > 100 AND CUSTOMER = "C1001"' --data-dir shop_data --db shop
```

```output exit=1
query.mixed_and_or: AND and OR are mixed without parentheses: WebMV will not choose an order for you
  LIST ORDERS AMOUNT WHERE STATUS = "OPEN" OR AMOUNT > 100 AND CUSTOMER = "C1001"
                                                           ^^^
  suggestion: (a AND b) OR c
  suggestion: a AND (b OR c)
```

Say what you mean:

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE (STATUS = "OPEN" OR AMOUNT > 100) AND CUSTOMER = "C1001"' --data-dir shop_data --db shop
```

```output
ID    AMOUNT
----  ------
O1    489.89
1 record(s) listed
```

**Try it.** List the orders that are `PAID`, then the orders that are not `OPEN` with `STATUS <> "OPEN"`. Both give the same
records today. Section 5.6 says when they would not.

## 5.3 Putting them in order

`BY key` sorts ascending and `BY key DESC` sorts descending, in the order of the field's type: numbers by value, dates by date, text by the
collation. `LIMIT n` keeps the first n rows and says so:

```wmv-run
wmv query run 'LIST ORDERS ORDER_DATE AMOUNT BY AMOUNT' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS ORDER_DATE AMOUNT BY AMOUNT DESC LIMIT 3' --data-dir shop_data --db shop
```

```output
ID    ORDER_DATE  AMOUNT
----  ----------  ------
O2    2026-04-09   37.50
O5    2026-05-02   49.00
O4    2026-04-12   79.80
O1    2026-04-01  489.89
O3    2026-04-10  823.00
5 record(s) listed
ID    ORDER_DATE  AMOUNT
----  ----------  ------
O3    2026-04-10  823.00
O1    2026-04-01  489.89
O4    2026-04-12   79.80
3 record(s) listed (limited)
```

A limit never cuts an answer without saying so: the last line ends with `(limited)`. Text sorts as chapter 3 showed:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME BY NAME' --data-dir shop_data --db shop
```

```output
ID     Name
-----  -----------------
C1002  Acme Tools
C1003  Blue Fox
C1099  Dot Matrix Cycles
C1004  Édith Vélos
C1005  zed cycles
C1001  Zürich Bikes
6 record(s) listed
```

`LIST ORDERS AMOUNT` is like `LIST`, and gives the rows in the order of their ids. Ids are text, so `O10` comes before `O2`.

**Try it.** Sort the products by price, most expensive first, and keep only the three most expensive.

## 5.4 Totals and groups

`SUM`, `AVERAGE`, `MIN` and `MAX` of a column, and `COUNT DISTINCT` of the different values, each give one number:

```wmv-run
wmv query run 'SUM ORDERS AMOUNT' --data-dir shop_data --db shop
wmv query run 'AVERAGE ORDERS AMOUNT' --data-dir shop_data --db shop
wmv query run 'COUNT DISTINCT ORDERS CUSTOMER' --data-dir shop_data --db shop
```

```output
SUM(AMOUNT)
-----------
    1479.19
1 record(s) listed
AVERAGE(AMOUNT)
---------------
        295.838
1 record(s) listed
COUNT DISTINCT(CUSTOMER)
------------------------
                       3
1 record(s) listed
```

`PER` makes one number for each group. The key is a field, a path (section 5.5), or a date bucket: `MONTH(field)`, and also `DAY`,
`WEEK`, `QUARTER` and `YEAR`:

```wmv-run
wmv query run 'SUM ORDERS AMOUNT PER STATUS' --data-dir shop_data --db shop
wmv query run 'SUM ORDERS AMOUNT PER MONTH(ORDER_DATE)' --data-dir shop_data --db shop
```

```output
STATUS  SUM(AMOUNT)
------  -----------
OPEN        1361.89
PAID         117.30
2 record(s) listed
MONTH(ORDER_DATE)  SUM(AMOUNT)
-----------------  -----------
2026-04                1430.19
2026-05                  49.00
2 record(s) listed
```

`BY` only sorts and never groups. For a **listing with totals**, put `TOTAL` before a column. `BREAK ON` adds a subtotal after each
group of equal values; sort by the same field first, so that the groups are together. The two sentences below list only the small
orders:

```wmv-run
wmv query run 'LIST ORDERS TOTAL AMOUNT WHERE AMOUNT < 100' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS BY STATUS BREAK ON STATUS TOTAL AMOUNT WHERE AMOUNT < 100' --data-dir shop_data --db shop
```

```output
ID     AMOUNT
-----  ------
O2      37.50
O4      79.80
O5      49.00
TOTAL  166.30
3 record(s) listed
ID          AMOUNT
----------  ------
O5           49.00
total OPEN   49.00
O2           37.50
O4           79.80
total PAID  117.30
TOTAL       166.30
3 record(s) listed
```

The id column grows to hold the labels such as `total OPEN`. JSON output carries the same numbers as data, in `totals` and
`subtotals`.

**Try it.** How much did each state buy? Use `PER CUSTOMER.STATE`. (Section 5.5 says what the dot does.)

## 5.5 Following references

A reference is declared once in the catalog (chapter 4). A query follows it with the dot, in either direction, and there is no join to
write. `CUSTOMER` is the forward name, a field of `ORDERS`, so `CUSTOMER.NAME` is the name of the order's customer:

```wmv-run
wmv query run 'LIST ORDERS CUSTOMER.NAME AMOUNT WHERE AMOUNT > 80 BY AMOUNT DESC' --data-dir shop_data --db shop
```

```output
ID    Name          AMOUNT
----  ------------  ------
O3    Blue Fox      823.00
O1    Zürich Bikes  489.89
2 record(s) listed
```

A path can be used in a condition, a sort or a group as well as a column:

```wmv-run
wmv query run 'LIST ORDERS CUSTOMER.NAME WHERE CUSTOMER.STATE = "CA" AND AMOUNT > 80' --data-dir shop_data --db shop
```

```output
ID    Name
----  ------------
O1    Zürich Bikes
O3    Blue Fox
2 record(s) listed
```

Paths **resolve in the file of the verb only**: in a sentence about `CUSTOMERS`, the word `CUSTOMER` is not a field, and
`ORDERS_PLACED` is.

**A row is always one record.** A path that can give several values, such as the products on the lines of an order, gives a **list
in the cell**, never extra rows. Here, the orders that contain a bike, with the names of all their products:

```wmv-run
wmv query run 'LIST ORDERS LINES.PRODUCT.NAME LINES.QTY WHERE LINES.PRODUCT.KIND = "bike"' --data-dir shop_data --db shop
```

```output
ID    NAME               QTY
----  ----------------  ----
O1    Roadster, Helmet  1, 1
O3    Gravel Pro, Lock  1, 1
2 record(s) listed
```

The **reverse name** goes from a customer to its orders:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME ORDERS_PLACED.AMOUNT' --data-dir shop_data --db shop
```

```output
ID     Name                      AMOUNT
-----  -----------------  -------------
C1001  Zürich Bikes       489.89, 37.50
C1002  Acme Tools
C1003  Blue Fox           823.00, 49.00
C1004  Édith Vélos
C1005  zed cycles                 79.80
C1099  Dot Matrix Cycles
6 record(s) listed
```

An aggregate over such a path is worked out **for each record**: the sum of the orders of each customer.

```wmv-run
wmv query run 'LIST CUSTOMERS NAME SUM(ORDERS_PLACED.AMOUNT) WHERE SUM(ORDERS_PLACED.AMOUNT) > 400' --data-dir shop_data --db shop
```

```output
ID     Name          SUM(ORDERS_PLACED.AMOUNT)
-----  ------------  -------------------------
C1001  Zürich Bikes                     527.39
C1003  Blue Fox                         872.00
2 record(s) listed
```

**The fan-out rule.** Grouping orders by a path that has several values would count each order once for each value, and the totals
would be wrong. So it is an error, and the message shows the two correct forms:

```wmv-run
wmv query run 'SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT' --data-dir shop_data --db shop
```

```output exit=1
query.fan_out: CUSTOMER.ORDERS_PLACED.AMOUNT is one-to-many: grouping ORDERS records by it would count each record once for every related value, so totals would be wrong
  SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT
                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  suggestion: aggregate per record, then group: SUM ORDERS AMOUNT PER <a single-valued field>
  suggestion: or, if counting a record once per value is what you want: SUM ORDERS AMOUNT PER CUSTOMER.ORDERS_PLACED.AMOUNT EXPLODE
```

**Try it.** List the products with the orders they were sold in: `LIST PRODUCTS NAME SOLD_IN`. Which product was never sold?

## 5.6 Several values, and none

A field or a path can hold several values or none. The tests need a clear rule for both, and WebMV has one rule for every
comparison. By default a test is true when **any** value satisfies it. `EVERY` and `NO` say the other two:

| You write | True when |
|---|---|
| `LINES.QTY > 1` (the same as `ANY LINES.QTY > 1`) | any value of `LINES.QTY` is more than 1 |
| `EVERY LINES.QTY > 1` | there is at least one value, and **all** are more than 1 |
| `NO LINES.QTY > 1` | **no** value is more than 1 (also when there is none) |

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE LINES.QTY > 1' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS AMOUNT WHERE EVERY LINES.QTY > 1' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS AMOUNT WHERE NO LINES.QTY > 1' --data-dir shop_data --db shop
```

```output
ID    AMOUNT
----  ------
O2     37.50
O4     79.80
O5     49.00
3 record(s) listed
ID    AMOUNT
----  ------
O2     37.50
O4     79.80
2 record(s) listed
ID    AMOUNT
----  ------
O1    489.89
O3    823.00
2 record(s) listed
```

Order `O5` has a line of two chains and a line of one lock. Some quantity is more than 1, so it is in the first list; not every
quantity is, so it is not in the second. `LINES.QTY` is the quantity column of the group `LINES`, as section 4.5 showed. An order with
no lines at all is in neither of the first two lists, because `EVERY` needs at least one value (see the box at the end of the
chapter).

`NO` works with a path too: customers with no orders. `IS EMPTY` finds a field with no value:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME WHERE NO ORDERS_PLACED' --data-dir shop_data --db shop
wmv query run 'LIST CUSTOMERS NAME WHERE CONTACT.PHONE IS EMPTY' --data-dir shop_data --db shop
```

```output
ID     Name
-----  -----------------
C1002  Acme Tools
C1004  Édith Vélos
C1099  Dot Matrix Cycles
3 record(s) listed
ID     Name
-----  -----------
C1004  Édith Vélos
1 record(s) listed
```

The other forms are `IS NOT EMPTY` and `IS INVALID` (chapter 4). A reference that points at a record that is not there is empty
too, so `IS EMPTY` finds it.

**Two conditions on one related record.** Conditions on a path may be satisfied by **different** related records. Customer `C1001`
has one order over 100 (`O1`, open) and one paid order (`O2`, small), and the sentence below finds the customer. To demand that
**one** order meets both, put the conditions in an `any(... for x in rel)`:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME WHERE ORDERS_PLACED.AMOUNT > 100 AND ORDERS_PLACED.STATUS = "PAID"' --data-dir shop_data --db shop
wmv query run 'LIST CUSTOMERS NAME WHERE any(X.AMOUNT > 100 AND X.STATUS = "PAID" for X in ORDERS_PLACED)' --data-dir shop_data --db shop
wmv query run 'LIST CUSTOMERS NAME WHERE any(X.AMOUNT > 100 AND X.STATUS = "OPEN" for X in ORDERS_PLACED)' --data-dir shop_data --db shop
```

```output
ID     Name
-----  ------------
C1001  Zürich Bikes
1 record(s) listed
ID    Name
----  ----
0 record(s) listed
ID     Name
-----  ------------
C1001  Zürich Bikes
C1003  Blue Fox
2 record(s) listed
```

**Try it.** `STATUS <> "OPEN"` means "no value of STATUS is OPEN". That includes a record with no status at all. Which sentence would
leave such a record out? (`ANY STATUS <> "OPEN"`.)

## 5.7 Dates and periods

A date test can use **today**, worked out in the database's time zone (chapter 4): `TODAY - 7` is a week ago. A **period** is a named
range of days, written `IN period`. Periods that depend on today need orders that depend on today, and a program makes two:

```wmv-basic file=ch05_recent_orders.bas
// Chapter 5, section 5.7: Two orders whose dates depend on today, for the period tests
today_date = today()
// an order placed today
rec = 'C1002':fm:today_date:fm:'OPEN':fm:'P201':fm:'1':fm:'12.50':fm:'12.50'
write rec to orders, 'O6'
// an order from last month: ten days before its end (today less its day of the month is the last day of last month)
rec = 'C1004':fm:add_days(today_date, -day(today_date) - 10):fm:'PAID':fm:'P102':fm:'1':fm:'389.50':fm:'389.50'
write rec to orders, 'O7'
print 'written O6 and O7'
end
```

```wmv-run
wmv basic run programs/ch05_recent_orders.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
written O6 and O7
```

The periods are these. A month keeps its day of the month, or the last day of a shorter one (`TODAY - 1 MONTH` on 31 March is 28
February).

| Period | The days it holds |
|---|---|
| `IN THIS WEEK`, `THIS MONTH`, `THIS QUARTER`, `THIS YEAR` | the one that holds today (a week starts on Monday) |
| `IN LAST WEEK`, `LAST MONTH`, `LAST QUARTER`, `LAST YEAR` | the complete one before it |
| `IN LAST 7 DAYS`, `LAST 3 MONTHS`, ... | that many units that end today, today included |
| `IN MONTH "2026-04"` | that calendar month; the year is required |
| `IN YEAR 2026` | that calendar year |

The program above wrote its orders with `today()`, which is the day in UTC, and a query's `TODAY` is the day in the database's time
zone. Chapter 4 set that zone to Los Angeles, where for some hours of every day it is still the day before. So that the answers below
are the same at any hour, put the database's zone at UTC for these questions (the day then is the same day on both sides):

```wmv-run
wmv catalog timezone UTC --data-dir shop_data --db shop
```

```output
{"time_zone":"UTC","catalog_version":33,"affected_programs":[]}
```

```wmv-run
wmv query run 'LIST ORDERS STATUS WHERE ORDER_DATE IN LAST 7 DAYS' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS STATUS WHERE ORDER_DATE IN LAST MONTH' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS STATUS WHERE ORDER_DATE IN THIS MONTH' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS STATUS WHERE ORDER_DATE >= TODAY - 7' --data-dir shop_data --db shop
wmv query run 'COUNT ORDERS WHERE ORDER_DATE IN MONTH "2026-04"' --data-dir shop_data --db shop
```

```output
ID    STATUS
----  ------
O6    OPEN
1 record(s) listed
ID    STATUS
----  ------
O7    PAID
1 record(s) listed
ID    STATUS
----  ------
O6    OPEN
1 record(s) listed
ID    STATUS
----  ------
O6    OPEN
1 record(s) listed
COUNT
-----
    4
1 record(s) listed
```

`LAST MONTH` is the previous calendar month, and `LAST 1 MONTH` is the month that ends today: not the same thing. A period needs its
year: `IN APRIL` is refused, with `IN MONTH "2026-04"` and `IN THIS MONTH` as the ways to say it. A period works on a date or a
datetime field only.

The two orders were made for this section, so a second program takes them away. The shop is then as it was:

```wmv-basic file=ch05_remove_recent_orders.bas
// Chapter 5, section 5.7: Take the two dated-by-today orders away again
delete orders, 'O6'
delete orders, 'O7'
print 'removed O6 and O7'
end
```

```wmv-run
wmv basic run programs/ch05_remove_recent_orders.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
removed O6 and O7
```

**Try it.** Run the period queries again on another day of the month, and say which ones changed their answer and which did not,
before you run them.

## 5.8 Parameters: never build a sentence from text

Write `:name` where a value goes, and give the value separately. A value is only ever a value, so a quote or a word in it cannot
change the meaning of the query. This matters when a program, or a person at a form, supplies the value:

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = :s AND AMOUNT > :min' --param s=OPEN --param-json min=100 --data-dir shop_data --db shop
```

```output
ID    AMOUNT
----  ------
O1    489.89
O3    823.00
2 record(s) listed
```

`--param NAME=TEXT` passes text, and `--param-json NAME=JSON` passes a number, a boolean or a list. A value is typed by the field it
meets, so a bad value is an error. Without the value you get an error:

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = :s' --data-dir shop_data --db shop
```

```output exit=1
query.param_missing: parameter :s was not given
  LIST ORDERS AMOUNT WHERE STATUS = :s
                                    ^^
```

A program or an AI helper should always send a parameter, never a sentence built by joining strings.

## 5.9 When a question is wrong

Every error has a stable code, the place in the sentence, and suggestions. The ones you will meet first:

```wmv-run
wmv query run 'LIST ORDERS STATUZ' --data-dir shop_data --db shop
```

```output exit=1
query.unknown_word: STATUZ is not a field or relationship of ORDERS
  LIST ORDERS STATUZ
              ^^^^^^
  suggestion: STATUS
```

```wmv-run
wmv query run 'LIST ORDER' --data-dir shop_data --db shop
```

```output exit=1
query.unknown_file: there is no file ORDER
  LIST ORDER
       ^^^^^
  suggestion: ORDERS
```

A field on its own is true or false, so only a field of type `boolean` can stand alone in `WHERE`. Chapter 1 promised loud errors,
and this is one:

```wmv-run
wmv query run 'LIST ORDERS WHERE AMOUNT' --data-dir shop_data --db shop
```

```output exit=1
query.bare_field: AMOUNT is number(2), not a boolean: a field written on its own is true or false, so only a boolean field can be; it used to mean 'has a value', which also matched 0 and false
  LIST ORDERS WHERE AMOUNT
                    ^^^^^^
  suggestion: AMOUNT IS NOT EMPTY
  suggestion: AMOUNT IS EMPTY
```

A date that is not quoted is ambiguous, so it is refused too:

```wmv-run
wmv query run 'LIST ORDERS WHERE ORDER_DATE > 11/12/26' --data-dir shop_data --db shop
```

```output exit=1
query.ambiguous_date: 11/12/26 is not a quoted value: dates and times are written in quotes, as ISO text
  LIST ORDERS WHERE ORDER_DATE > 11/12/26
                                 ^^^^^^^^
  suggestion: "2026-11-23"
  suggestion: TODAY - 30
```

A name written with a dot, as in an older system, is read as a path, and the message suggests the name that exists:

```wmv-run
wmv query run 'LIST ORDERS ORDER.DATE' --data-dir shop_data --db shop
```

```output exit=1
query.unknown_word: ORDER is not a field or relationship of ORDERS
  LIST ORDERS ORDER.DATE
              ^^^^^
  suggestion: ORDER_DATE
```

Over HTTP the same members come back in a standard problem document with the keys `code`, `detail`, `position` and `suggestions`, so
a program can use a suggestion.

## 5.10 Output formats, and how a query ran

`--format` chooses the form of the answer: `text` (the default) or `json`. `--as csv` asks for a document in another kind. CSV and
JSON name the columns by field name, never by heading. In JSON a decimal number is written as a string (`"489.89"`, `"823.00"`), so
that it keeps its decimals, and a field with several values is a list:

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = "OPEN"' --as csv --data-dir shop_data --db shop
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = "OPEN"' --format json --data-dir shop_data --db shop
```

```output
ID,AMOUNT
O1,489.89
O3,823.00
O5,49.00
{"columns":[{"name":"ID","heading":"ID","type":"text","many":false},{"name":"AMOUNT","heading":"AMOUNT","type":"number(2)","many":false}],"rows":[["O1","489.89"],["O3","823.00"],["O5","49.00"]],"row_count":3,"rows_held":3,"offset":0}
```

`--explain` shows how a query **would run** without running it. There is no optimiser to tune: WebMV uses an index when one narrows
the search, and a scan of the file otherwise. An index never changes an answer, only how it is found.

```wmv-run
wmv query run 'LIST ORDERS AMOUNT WHERE STATUS = "OPEN"' --explain --data-dir shop_data --db shop
```

```output
{"file":"ORDERS","strategy":"scan","candidates":[],"base_file_probe":5,"base_file_probe_capped":false,"every_candidate_rechecked":true,"materialised_sort":false,"notes":["no indexed condition: scan of the file"]}
```

## 5.11 The query builder and the query tree

**In the studio.** A developer opens a file and chooses **Report**. The page is the **query builder**, and it needs no sentence. You
pick the columns: any field of the file, or a field of a file it points at, such as `CUSTOMER.NAME`, each with an optional total,
average, smallest or largest. You add conditions: a field, a comparison that fits its type (text: is, contains, starts with, is one
of, is empty; numbers and dates: the usual comparisons and *is between*), and a value. A value that does not fit the type is
refused in words, and the report will not run until it is fixed. You choose the order, and at most how many records.

Beside the form, **the sentence** shows the same report in the words of this chapter, and it updates as you type. It is the best
way to learn the language, and you may paste it into `wmv query run`. The sentence is the server's own reading of your report: the page
sends the query to the server as data and shows what comes back. *Run* shows 25 records at a time, *Export CSV* saves the whole
answer, and *Print or save as PDF* opens the browser's print box. The studio's **AI helper** can also turn a question in plain words
into a sentence; it shows you the sentence, and *Run* runs it as you (chapter 14).

**The query tree.** Every sentence is turned into one JSON **query tree** before it runs, and the sentence is only a view of the
tree. A program or an AI helper can send the tree directly, which avoids building a sentence out of text. Here is a tree for the open orders with their customers' names, largest
first. It is also the file `examples_bp/trees/ch05_open_orders.json`. A path is a list of names, a test has a `quant` (`any`,
`every` or `no`), an `op` and a `value`, and the members you leave out take their empty value. The command line runs a tree with
`--tree`:

```wmv-run
cat > open_orders.json <<'EOF'
{"verb":"list","file":"ORDERS","columns":[{"expr":{"path":["CUSTOMER","NAME"]}},{"expr":{"path":["AMOUNT"]}}],"where":{"test":{"quant":"any","expr":{"path":["STATUS"]},"op":"=","value":{"string":"OPEN"}}},"sort":[{"expr":{"path":["AMOUNT"]},"desc":true,"explode":false}]}
EOF
wmv query run --tree open_orders.json --db shop --data-dir shop_data
```

```output
ID    Name          AMOUNT
----  ------------  ------
O3    Blue Fox      823.00
O1    Zürich Bikes  489.89
O5    Blue Fox       49.00
3 record(s) listed
```

The API takes a tree in place of a sentence, and **every answer to a sentence carries the tree the server built from it**: the
shortest way to get a tree is to ask the question once. The block below makes a token as in chapter 3, with the server running.
The first request sends a sentence with parameters, and `jq` picks the `tree` out of the answer. The second sends the tree from the
file above and asks for its sentence:

```wmv-run
TOKEN=$(wmv token create --user dev --db shop --role developer --scopes read --days 1 --data-dir shop_data 2>/dev/null)
wmv serve --data-dir shop_data --socket s.sock > serve.log 2>&1 &
SERVER=$!
sleep 2
curl -s --unix-socket s.sock -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     -d '{"sentence":"LIST ORDERS AMOUNT WHERE STATUS = :s AND AMOUNT > :min BY AMOUNT DESC","params":{"s":"OPEN","min":80}}' \
     http://x/api/v1/dbs/shop/query | jq -c '.tree'
curl -s --unix-socket s.sock -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     -d @open_orders.json http://x/api/v1/dbs/shop/query/sentence
echo
kill -TERM $SERVER
wait $SERVER
```

```output
{"verb":"list","file":"ORDERS","ids":null,"using":null,"to":null,"columns":[{"expr":{"path":["AMOUNT"]}}],"where":{"and":[{"test":{"quant":"any","expr":{"path":["STATUS"]},"op":"=","value":{"param":"s"}}},{"test":{"quant":"any","expr":{"path":["AMOUNT"]},"op":">","value":{"param":"min"}}}]},"values_where":[],"sort":[{"expr":{"path":["AMOUNT"]},"desc":true,"explode":false}],"per":[],"break_on":[],"no_detail":false,"no_id":false,"limit":null,"heading":null,"footing":null}
{"sentence":"LIST ORDERS CUSTOMER.NAME AMOUNT WHERE STATUS = \"OPEN\" BY AMOUNT DESC"}
```

The tree has the parameters as `{"param":"s"}`, not as text. A sentence is only returned for a tree when it parses back to the same
tree. The full description of the tree is in [query-tree](../query-tree.md).

**Try it.** Change `"desc":true` to `false` in `open_orders.json` and run it again. The three orders come out the other way round.

## 5.12 Saved queries

A question you ask often is a **saved query**: a file in a project, in a folder `queries`, named for what it asks (lower case
letters, digits and `_`). It holds a sentence or a tree, and **parameters** that the person who runs it is asked for. The file name
is the name of the query. The one below lists the orders of at least an amount, with the customer's name; the amount is asked for
(`min`). The file is also `examples_bp/queries/ch05_big_orders.query.json`. `wmv project check` checks a project against a database: it compiles the
query and checks every name in it against the catalog. A query that names a field that is not there is refused before anyone runs
it.

```wmv-run
mkdir -p project/queries
cat > project/queries/ch05_big_orders.query.json <<'EOF'
{
  "webmv": 1,
  "title": "Orders of at least an amount",
  "params": [{"name": "min", "type": "number", "label": "Smallest order", "required": true}],
  "tree": {
    "verb": "list",
    "file": "ORDERS",
    "columns": [
      {"expr": {"path": ["CUSTOMER", "NAME"]}, "as": "CUSTOMER"},
      {"expr": {"path": ["ORDER_DATE"]}},
      {"expr": {"path": ["AMOUNT"]}}
    ],
    "where": {"test": {"quant": "any", "expr": {"path": ["AMOUNT"]}, "op": ">=", "value": {"param": "min"}}},
    "sort": [{"expr": {"path": ["AMOUNT"]}, "desc": true, "explode": false}]
  }
}
EOF
wmv project check project --db shop --data-dir shop_data
```

```output
0 program(s), 1 file(s) checked: 0 error(s), 0 warning(s)
```

Storing the query in the database (`wmv project deploy`) and making it live is chapter 15. After that it runs under the rights of the
person who runs it. An application's menu (chapter 8) can list it, and the studio asks for its parameters in a box and shows a
table. The query has one more safety: it may carry a fixed condition, `where_fixed`, that always applies and can only narrow the
answer. A person who runs the query cannot remove it.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.** Each statement here was checked against the program or its
> reference page.
>
> - **A few words changed, once, to read the same everywhere.** The condition word is `WHERE` (not `WITH`), a reference is followed
>   with the dot (`customer.name`, not `customer->name`), and `LIST` is the one listing verb (not `SORT`). `BY.DSND k` is `BY k DESC`,
>   `BY.EXP k` is `BY k EXPLODE`, `BREAK-ON` is `BREAK ON`, `DET-SUPP` and `ID-SUPP` are `NO DETAIL` and `NO ID`, `SAMPLE n` is
>   `LIMIT n`, `IN ("a", "b")` is `IN ["a", "b"]` and `IS MISSING` is `IS EMPTY`. An old word is refused, and the message holds the
>   sentence rewritten. The words `DESC`, `EXPLODE`, `BREAK` and `WHERE` are reserved, so no field can have one for its name.
> - **`LIST`, `COUNT`, `SELECT`, `BY`, `TOTAL` and `BREAK ON` are still here.** The sentence is the same
>   shape. The printer words (`LPTR`, `BOXED`, page prompts, margins) are errors that name what replaced them: layout belongs to the
>   output, not to the sentence.
> - **An `=` test is exact.** In SD, `WHERE NAME = "Z*"` meant "starts with Z". Here `*` is an ordinary character, the query warns, and
>   `LIKE "Z%"` is the form that matches a pattern.
> - **`AND` and `OR` are never mixed without brackets**, because older systems read them strictly left to right and most
>   people expect `AND` to bind tighter. The query is refused until you add brackets.
> - **`<>` over several values and `EVERY` over none changed.** `f <> x` now means no value equals `x`, and records with no value
>   match. `EVERY f = x` now needs at least one value. `ANY f <> x` is the old meaning of `<>`; write it when that is what you mean.
>   `wmv query convert` rewrites the old words of a saved sentence (below); it does not choose between the old and the new
>   meaning of `<>` for you.
> - **A bare field is an error unless it is a boolean.** `WHERE PAID` used to mean "has a value". Write `IS NOT EMPTY`.
> - **`TRANSLATE` and I-types in a sentence are the dot.** The relationship is declared once in the catalog, with a name in each
>   direction, and a query walks it either way.
> - **Dates are written in quotes, as ISO text, or with `TODAY`.** Named periods such as `IN LAST MONTH` replace date arithmetic by
>   hand.
> - **Text sorts by the Unicode collation**, and ids sort as text.
> - **Values are parameters.** `:name` with the value given apart replaces a sentence built from strings, and so removes the
>   danger of one built from a person's input.
> - **Select lists exist, but live on the server.** `SELECT ... TO name` makes a list that the server holds for the person who made
>   it; from the command line each `wmv query run` is a separate process, so use the API for lists. Keeping a list under a name is
>   a call of the API; the old `SAVE` word is gone, and a permanent question is a saved query.
> - **The sentence is a view of a JSON tree**, so a program never has to build a sentence out of text.

To see `wmv query convert` at work, give it a sentence written in the old words. It prints the sentence in the new words, which
gives the same records, and a note for each word it changed. With `--db` it can also see which names are columns of a group and
write them out in full:

```wmv-run
wmv query convert 'LIST ORDERS WITH STATUS = "OPEN" BY.DSND AMOUNT SAMPLE 3' --db shop --data-dir shop_data
```

```output
LIST ORDERS WHERE STATUS = "OPEN" BY AMOUNT DESC LIMIT 3
note: at character 13: `WITH` is now `WHERE`
note: at character 34: `BY.DSND` is now `BY`
note: at character 48: added `DESC`
note: at character 49: `SAMPLE` is now `LIMIT`
```

## Summary

- A **query** is a sentence: a verb (`LIST`, `COUNT`, `SUM`, `AVERAGE`, `MIN`, `MAX`, `SELECT`), a file, columns, `WHERE`
  conditions, `BY` keys and modifiers.
- `WHERE` tests the type of the field. `=` is exact, `LIKE` matches a pattern, and `AND` and `OR` need brackets when mixed.
- `BY key` and `BY key DESC` sort; `LIMIT` cuts and says so. `PER` groups; `TOTAL` and `BREAK ON` add totals to a listing.
- The dot follows a reference in either direction. A row is one record; several values are a list in the cell.
- `ANY`, `EVERY` and `NO` say what a test means over several values; `IS EMPTY` finds none; `any(... for x in rel)` asks for one
  related record to meet all the conditions.
- `IN THIS MONTH`, `IN LAST 7 DAYS`, `IN MONTH "2026-04"` and `TODAY - 7` test dates in the database's time zone.
- A value goes in a `:parameter`. A wrong question is a loud error with a code and a suggestion.
- The studio's query builder shows the sentence for what you click. A **query tree** is the same question as JSON data, and a
  **saved query** is a file with parameters.

## Exercises

1. List the customer's name and the amount of every order over 100, largest first.
2. How much has each customer bought? Give one row for each customer name that has orders.
3. Count the orders that are `PAID` and were placed in April 2026.
4. Which customers have bought a bike? Each customer once.

Answers: [appendix A](appendix-a-answers.md).

*Next: chapter 6 teaches BASIC, and chapter 7 reads and writes these records by field name.*
