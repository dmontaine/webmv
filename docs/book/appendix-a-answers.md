Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Appendix A. Answers to the exercises

Answers are given for the chapters written so far. Each program is also a file in [examples_bp](examples_bp/README.md). There is more
than one right answer to most exercises; these are the plainest.

## Chapter 1

Chapter 1 has questions to think about, not programs. These are notes, not the only answers.

**1.** The order number is the record's id. The customer code, the date and the status are fields with one value each. The order
lines are fields with **several values**: one field holds the three products, one the three quantities, and the first value of each
belongs with the first value of the other. Fields that belong together like this are called a *group* (chapter 4).

**2.** Two fields, one for each address, is the plainest. (A field with two values, billing then shipping, also works, but the two
named fields are easier to read in a query.) Nothing needs a second file.

**3.** Any of: the AI helper; a person's `ai` flag; users reading raw records; published applications; the audit of reads of a file
marked sensitive. Everything that opens the system up is off as delivered ([security](../security.md)).

## Chapter 3

The commands expect the folder of chapter 3, with the database `shop` in `shop_data`.

**1. A list of colours.** Field 1 holds the name, and field 2 holds a value for each colour. `dcount(back<2>, vm)` counts the
values of field 2 and `back<2, 2>` is the second one.

```wmv-basic file=ch03_ex1.bas
// Chapter 3, exercise 1: a record with a list of values
rec = ''
rec<1> = 'Helmet'
rec<2, 1> = 'black'
rec<2, 2> = 'white'
rec<2, 3> = 'red'
write rec to trial, 'T1'
if not has(trial, 'T1') then
   stop 'no T1'
end if
back = read(trial, 'T1')
print dcount(back<2>, vm):' colours, the second is ':back<2, 2>
end
```

```wmv-run
wmv basic run programs/ch03_ex1.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
3 colours, the second is white
```

**2. Two spellings of one id.** One record. WebMV keeps every id in NFC form, where the letter with its accent is a single
character, so the second write replaces the first (section 3.2).

**3. The two states.** Fields can be named by position in a sentence, and `OR` joins two conditions of one kind, so no brackets
are needed:

```wmv-run
wmv query run 'LIST CUSTOMERS F1 F2 WHERE F2 = "WA" OR F2 = "OR" BY F1' --data-dir shop_data --db shop
```

```output
ID     Name         STATE
-----  -----------  -----
C1004  Édith Vélos  WA
C1005  zed cycles   OR
2 record(s) listed
```

(The headings are `Name` and `STATE` because chapter 4 has described the fields by now: `F1` and `F2` still mean the first and
second positions. Before chapter 4 the headings would be `F1` and `F2`.)

**4. Reading the JSON.** The record has seven fields. The fourth is `[["P101"],["P202"]]`: two values, so two lines, for products
`P101` and `P202`. The seventh is `[["823.00"]]`: the total is `823.00`.

## Chapter 4

The commands expect the shop at the end of chapter 4 (or later); the file `TRIAL` is only for experiments.

**1. A date written as ISO text.** The stored form is the digits. WebMV converted the text when the value was written to a `date`
field. A name such as `WHEN` is refused, because it is a query keyword:

```wmv-basic file=ch04_ex1.bas
// Chapter 4, exercise 1: a date written as ISO text into a described field
rec = new(trial)
rec.LABEL = 'Christmas'
rec.ON_DATE = '2026-12-25'
write rec to 'T2'
if not has(trial, 'T2') then
   stop 'no T2'
end if
back = read(trial, 'T2')
print 'stored as ':back.ON_DATE
end
```

```wmv-run
wmv catalog field TRIAL LABEL --pos 1 --type text --data-dir shop_data --db shop
wmv catalog field TRIAL ON_DATE --pos 2 --type date --data-dir shop_data --db shop
wmv basic run programs/ch04_ex1.bas --db shop --data-dir shop_data --key-file shop_data/system.master
wmv query run 'LIST TRIAL LABEL ON_DATE WHERE LABEL = "Christmas"' --view raw --data-dir shop_data --db shop
wmv query run 'LIST TRIAL LABEL ON_DATE WHERE LABEL = "Christmas"' --data-dir shop_data --db shop
```

```output
{"file":"TRIAL","field":"LABEL","id":1,"pos":1,"catalog_version":34,"affected_programs":[]}
{"file":"TRIAL","field":"ON_DATE","id":2,"pos":2,"catalog_version":35,"affected_programs":[]}
stored as 20261225
ID    LABEL      ON_DATE
----  ---------  --------
T2    Christmas  20261225
1 record(s) listed
ID    LABEL      ON_DATE
----  ---------  ----------
T2    Christmas  2026-12-25
1 record(s) listed
```

```wmv-run
wmv catalog field TRIAL WHEN --pos 3 --type date --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: WHEN is reserved (a word of the query language) and cannot be a name
```

**2. The names.** `order_total` and `Status2` are names (letters, digits and `_`). `order.total` is refused because of the dot,
which means "a member of" (write `order_total`). `TOTAL` and `WHEN` are refused because they are query keywords.

**3. The datetime.** `2026112315050000` is the date 2026-11-23 and the time 15:05:00 (`HHMMSSCC`, with `00` hundredths), in UTC. A
datetime is always UTC in the database. It is shown as `2026-11-23T15:05:00Z`.

**4. Checking a field.** A field can be `checked` only when it has no violations now. `ORDERS` is clean, so the command works:

```wmv-run
wmv catalog checked ORDERS STATUS on --data-dir shop_data --db shop
```

```output
{"file":"ORDERS","field":"STATUS","checked":true,"catalog_version":36,"affected_programs":[]}
```

From now on a write of `MAYBE` is refused when it is committed, and the message names the record and the field, as for
`PHONE_KIND` in section 4.6: `STATUS holds 'MAYBE', which is not one of OPEN, PAID, VOID`.

## Chapter 5

The commands expect the shop at the end of chapter 5.

**1. The big orders.** Name the customer through the reference, keep the orders over 100, and sort largest first:

```wmv-run
wmv query run 'LIST ORDERS CUSTOMER.NAME AMOUNT WHERE AMOUNT > 100 BY AMOUNT DESC' --data-dir shop_data --db shop
```

```output
ID    Name          AMOUNT
----  ------------  ------
O3    Blue Fox      823.00
O1    Zürich Bikes  489.89
2 record(s) listed
```

**2. What each customer bought.** `PER` groups by the customer's name, a single value for each order. A customer with no orders has
no row:

```wmv-run
wmv query run 'SUM ORDERS AMOUNT PER CUSTOMER.NAME' --data-dir shop_data --db shop
```

```output
CUSTOMER.NAME  SUM(AMOUNT)
-------------  -----------
Blue Fox            872.00
zed cycles           79.80
Zürich Bikes        527.39
3 record(s) listed
```

**3. Paid orders in April.** Two conditions joined by `AND`, one a named month:

```wmv-run
wmv query run 'COUNT ORDERS WHERE STATUS = "PAID" AND ORDER_DATE IN MONTH "2026-04"' --data-dir shop_data --db shop
```

```output
COUNT
-----
    2
1 record(s) listed
```

**4. Who bought a bike.** The path goes from the customer to its orders, to the products on their lines, to the kind. Each
customer is one row, however many bikes they bought:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME WHERE ORDERS_PLACED.LINES.PRODUCT.KIND = "bike"' --data-dir shop_data --db shop
```

```output
ID     Name
-----  ------------
C1001  Zürich Bikes
C1003  Blue Fox
2 record(s) listed
```

## Chapter 6

**1. The receipt.** The net is the quantity times the unit price, the VAT is the net times the rate, and `format(..., decimals = 2, width = 8)` shows each
with two decimals in a column of eight:

```wmv-basic file=ch06_ex1.bas
// Chapter 6, exercise 1: a receipt for three chains
const vat = 0.2
qty = 3
unit = 12.5
net = qty * unit
tax = net * vat
print $'{qty} x chain at {format(unit, decimals = 2, width = 8)}'
print $'net   {format(net, decimals = 2, width = 8)}'
print $'VAT   {format(tax, decimals = 2, width = 8)}'
print $'total {format(net + tax, decimals = 2, width = 8)}'
end
```

```output
3 x chain at    12.50
net      37.50
VAT       7.50
total    45.00
```

**2. Every fifth number.** `mod(n, 5)` is 0 for a multiple of 5:

```wmv-basic file=ch06_ex2.bas
// Chapter 6, exercise 2: every fifth number
for n = 1 to 20
   if mod(n, 5) = 0 then print n
next n
end
```

```output
5
10
15
20
```

**3. A size class.** A `begin case` with no value after it takes a condition on each `case`; the first that is true returns.

```wmv-basic file=ch06_ex3.bas
// Chapter 6, exercise 3: a frame size class
function size_class(cm) as text
   begin case
      case cm < 52
         return 'small'
      case cm <= 56
         return 'medium'
      case else
         return 'large'
   end case
end function

for each i, cm in [48, 54, 58]
   print 'bike ':i:': ':cm:' cm is ':size_class(cm)
next i
end
```

```output
bike 1: 48 cm is small
bike 2: 54 cm is medium
bike 3: 58 cm is large
```

## Chapter 7

The programs read and write the shop of section 7.1, in the state the end of the chapter leaves it. Each is run like the programs of
the chapter: `wmv basic run programs/NAME.bas --db shop --data-dir data7 --key-file data7/system.master`.

**1. Customers with a phone.** `count(customer.phone)` is 0 for a customer with none, such as `C1004`:

```wmv-basic file=ch07_ex1.bas
// Chapter 7, exercise 1: every customer who has a phone
for each customer in customers
   if count(customer.phone) > 0 then
      print customer.name:': ':join(customer.phone, ', ')
   end if
next customer
end
```

```wmv-run
wmv basic run programs/ch07_ex1.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
Zürich Bikes: 555-0100, 555-0123, 555-0177
Acme Tools: 555-0142
Blue Fox: 555-0188, 555-0189
zed cycles: 555-0166
```

**2. Paid orders.** `count(o in orders where ...)` counts the records of a selection, and `sum(... for o in orders where ...)` adds a
field over the same selection:

```wmv-basic file=ch07_ex2.bas
// Chapter 7, exercise 2: how many orders are paid, and what they come to
paid = count(o in orders where o.status = 'PAID')
total = sum(o.amount for o in orders where o.status = 'PAID')
print paid:' paid orders, together ':format(total, 'money')
end
```

```wmv-run
wmv basic run programs/ch07_ex2.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
5 paid orders, together $1,478.19
```

**3. Catching instead of asking.** The `try` block reads; `record.missing` is what a missing record raises:

```wmv-basic file=ch07_ex3.bas
// Chapter 7, exercise 3: ask by catching instead of by has
for each id in ['P100', 'P555', 'P202']
   try
      product = read(products, id)
      print id:' ':product.name
   catch 'record.missing' as err
      print id:' is not a product'
   end try
next id
end
```

```wmv-run
wmv basic run programs/ch07_ex3.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
P100 Roadster
P555 is not a product
P202 Lock
```

**4. Both or neither.** The two writes are one transaction. The first call meets `P999` after it has written `P100`, and the roadster
is still 449.99 afterwards; the second call commits both:

```wmv-basic file=ch07_ex4.bas
// Chapter 7, exercise 4: raise two prices together or not at all
subroutine raise_both(first_id, second_id, amount)
   try
      transaction
         for each id in [first_id, second_id]
            product = read(products, id)
            product.price = product.price + amount
            write product
         next id
      end transaction
      print 'both prices raised'
   catch 'record.missing' as err
      print 'no price changed: ':err.message
   end try
end subroutine

call raise_both('P100', 'P999', 10)
print 'the roadster costs ':read(products, 'P100').price
call raise_both('P100', 'P101', 10)
print 'the roadster costs ':read(products, 'P100').price
end
```

```wmv-run
wmv basic run programs/ch07_ex4.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
no price changed: PRODUCTS has no record P999 (has(PRODUCTS, id) asks first; read_or_new(...) makes an empty one)
the roadster costs 449.99
both prices raised
the roadster costs 459.99
```

**The "Try it" questions of chapter 7.**

- 7.1: the query lists the five customers with their `SINCE` dates as `2026-01-15` and so on; the programs of chapter 3 wrote the same
  customers.
- 7.2: `print customer.name:' ':customer.phone[2]` gives `Blue Fox 555-0189`. Reading `C1006` stops the program with
  `record.missing`.
- 7.3: `print days_between('2026-05-01', order.order_date)` gives `22`: `days_between(a, b)` is `a` minus `b`, so the later date goes
  first.
- 7.4: `customer = read(customers, 'C1004')`, `customer.state = 'OR'`, `write customer`; the listing then shows `OR` for `C1004`.
- 7.5: `p = read_or_new(products, 'P301')`, give it `name`, `kind` and `price`, `write p`, then `delete products, 'P301'`; `has` is `1`
  after the write and `0` after the delete.
- 7.6: `for each customer in customers where customer.state = 'CA'` prints `Zürich Bikes` and `Blue Fox`. `by order.amount desc` puts
  `O3` (823.00) first.
- 7.7: loop `for each line in order.lines` and print `line.product.name`, `line.qty` and `line.qty * line.unit_price`. For `O1`:
  Roadster 1 449.99, and Helmet 1 39.90.
- 7.8: the delete of `C1001` is refused because orders point at it, which raises `sys.trigger.refused`; a bare `catch` does not
  take a `sys.` code, so the program stops with that code until the `catch` names it.
- 7.9: with `O99` first, nothing is written before the error, so the output has no `paid` line: `nothing paid: ...` and then
  `O1 is PAID`. In both calls nothing is kept: here nothing was written before the error, and in the call of section 7.9 the
  transaction took back what was written.
- 7.10: call `take_order('O9', 'C1004', [{ product: 'P100', qty: 1 }, { product: 'P200', qty: 1 }])`. The amount is 493.88 (449.99 plus
  43.89), and `O9` is in the list of open orders.

## Chapter 11

These answers use the `shop` database and the deployed reports of chapter 11.

**1. Orders of at least 75.** Pass `--param min=75`. Three orders qualify, so the grand total is `425.75` and the last line counts
`3 orders`:

```wmv-run
wmv report run --db shop ch11_orders_by_customer --param min=75 --as text --width 78 --data-dir data
```

```output
Orders by customer                                                 Page 1 of 1
Order           Date                   Status                           Amount
------------------------------------------------------------------------------
Orders of at least 75
Customer: Acme Tools
o1              01 Apr 2026            OPEN                             100.00
o2              09 Apr 2026            PAID                             250.50
Subtotal Acme Tools                                                     350.50
Customer: Blue Fox
o3              10 Apr 2026            OPEN                              75.25
Subtotal Blue Fox                                                        75.25
Grand total                                                             425.75
3 orders, the largest 250.50
```

**2. The summary report.** The `breaks` list has one level, `STATUS`, and its `footer` prints a line for each group: the status, the
count (`{count}`) and the sum of `AMOUNT`. The file has no `detail` band, so the records themselves are not printed, only the footers.
The `report_footer` is the line `All`.

```wmv-run
wmv report run --db shop ch11_ex_by_status --as text --width 60 --data-dir data
```

```output
Orders by status                                 Page 1 of 1
Status                             Orders             Amount
------------------------------------------------------------
OPEN                                    3             185.25
PAID                                    2             270.50
All                                     5             455.75
```

**3. The CSV of `o1`.** The order has two lines, so there are two data rows; the order's own columns are repeated, because a CSV
file has one value in each cell. (The header is a third row.)

```wmv-run
wmv report run --db shop ch11_invoice --param order=o1 --as csv --data-dir data
```

```output
CUSTOMER,DATE,ITEM,QTY,PRICE,LINE_TOTAL
Acme Tools,2026-04-01,Widget,2,25.00,50.00
Acme Tools,2026-04-01,Gadget,1,50.00,50.00
```

**4. An order with no lines.** Yes, the invoice shows `o4`: the header, an empty list of lines and an amount due of `0.00`. The CSV of it
has one row, with the line columns empty (section 11.5 and section 11.7):

```wmv-run
wmv report run --db shop ch11_invoice --param order=o4 --as text --width 60 --data-dir data
wmv report run --db shop ch11_invoice --param order=o4 --as csv --data-dir data
```

```output
Zurich Bikes - invoice o4                        Page 1 of 1
Customer    Blue Fox                      12 Apr 2026
Item                        Qty       Price            Total
------------------------------------------------------------
Amount due                                              0.00
Thank you for your order.
CUSTOMER,DATE,ITEM,QTY,PRICE,LINE_TOTAL
Blue Fox,2026-04-12,,,,
```

## Chapter 14

**1.** "The ai flag is off for you" is the person's flag. An administrator sets it: in the studio's People page in admin mode, or on the
server with `wmv user ai NAME on` (local administration). "The helper is off" is the database's side: an administrator in admin mode
adds a provider and switches the helper on for the database in the studio's **AI helper administration**
(`PATCH /api/v1/dbs/DB/ai/settings` with `{"enabled":true,"provider":"NAME"}`). A developer can change neither.

**2.** The standing text goes to an outside service with every request, so a key, a token or a password in it would be sent every time.
WebMV refuses to save it (`422 ai.standing_secret`). The audit entry says which kind of secret it looked like, and never holds the text.

**3.** (1) The agent calls `delete_record`; its token needs the `delete` scope, the person needs `ai` and `api`, and the database
`ai_enabled` and `api_enabled`. (2) WebMV builds a description from the real record (what it holds) and stores a pending approval; **nothing
is deleted**. (3) The agent receives only an approval id and polls `get_approval`. (4) The person sees the card on the Approvals page and
presses **Approve**; a delete asks again in a box whose default is Cancel. (5) WebMV makes the stored request once, as the person, with the
ETag the record had when the agent asked; if the record changed, it fails with a conflict and nothing is deleted. The agent does only
steps 1 and 3.

**4.** Either an administrator names a provider that runs on this machine for the database, or an administrator allows the internet
provider for this database (`allow_outside`). The second is a loosening: sensitive data would then go to a service outside the machine. It
is audited, and the studio says what it means before it asks.

## Chapter 15

**1.** `wmv project check` reports error `D0002`: the subroutine is named `ORDER_TOTAL` in its header but its file is `total`, and they must
match because a program is called by its file name. Rename the file to `programs/order_total.bas`, or rename the subroutine to `total`.

**2.** Promote the previous version at once (`wmv deployment promote 3 --db DB`, if 3 was live before): that is the rollback. Then fix the bug in the files,
commit the fix with git, `wmv project check` it, deploy it as a new candidate (version 5), try it with `?version=5`, and promote it. The history
of what went wrong and what fixed it is in git, and version 4 is still kept in the database for a while.

**3.** `GET /api/v1/dbs/DB/deployments` lists the versions with their states, and the studio shows the same. Version 5 is a `candidate`: it
was stored and has never been live, so nothing uses it.

**4.** No. The trust is of the digest of the source, and a comment changes the source. `wmv trust --list` shows the program with the
new digest and `trust is of an older source`. The old trust stays, and applies again if the old text comes back.

## Chapter 16

**1.** The person's `api` flag is off (`permission.denied` with `reason` `gate` and `gate` `api`). An administrator turns it on: `wmv user api rita on` on the server, or in the studio
in admin mode. (If `gate` were `api_enabled`, the database's switch would be the one to open: `wmv db api DB on`.)
Signing in to the studio is not affected by either switch.

**2.** `permission.denied` with `reason` `grant`. The token has the scopes `create` and `update`, so the scope check passes (a failed one would be `permission.denied` with `reason` `scope`); the grant then says Dan may only read `ORDERS`. The
scope says what kind of act the token may do, the grant says what the person may do to which file, and both must allow.

**3.** Make the tax id an **encrypted field** (`wmv catalog field ... --encrypted`, or `encrypt_fields` in admin mode), and give the clerk a
grant without `--decrypt` for it (`wmv user role NAME user --db DB`, then `wmv user grant NAME --db DB --file FILE=read`, with no
`--decrypt`). An administrator does both. The clerk sees `***` where the
tax id is, and the answer lists the masked field.

**4.** Admin mode lasts 15 minutes and then ends (leaving it or signing out ends it too), and the administration pages are greyed until it
is entered again. The administrator presses **Enter admin mode** and gives the admin password and a new code from the authenticator.

**5.** "Every entry of the audit trail holds the hash of the one before it, so a change anywhere breaks the chain. I run `wmv audit verify`
for each database and for `system` (or the same check through the API in admin mode); it recomputes the chain, checks the commit archive
against it, and prints the head. The server writes the head to its log when it starts and stops, I keep those lines on another machine, and
a verify that exits 0 with a head that matches the one I kept shows that nothing was changed or cut off up to then."

## Chapter 17

These answers use the `shop` database of chapter 17 (time zone `Europe/Paris`).

**1. The first of each month.** `monthly 1 08:00`:

```wmv-run
wmv job next --db shop --schedule "monthly 1 08:00" --from "2026-11-24 12:00" --count 3 --data-dir data17
```

```output
2026-12-01 08:00 +01:00
2027-01-01 08:00 +01:00
2027-02-01 08:00 +01:00
```

**2. Every two hours, inside a window.** `every 2 hours between 08:00 and 18:00`. The runs are laid out from the start of the window, so
from 17:00 the next one is 18:00, and then the window opens again at 08:00 the next day:

```wmv-run
wmv job next --db shop --schedule "every 2 hours between 08:00 and 18:00" --from "2026-11-24 17:00" --count 5 --data-dir data17
```

```output
2026-11-24 18:00 +01:00
2026-11-25 08:00 +01:00
2026-11-25 10:00 +01:00
2026-11-25 12:00 +01:00
2026-11-25 14:00 +01:00
```

**3. Retries.** Add `--retries 3 --retry-wait 20` to `wmv job schedule`. The wait before the first retry is 20 seconds and the wait
**doubles** each time, so the second retry comes 40 seconds after the first retry failed (and a third, 80). Retries need a schedule, and
a run you start by hand is never retried. (Section 17.5 showed 5 seconds and then 10.)

**4. A person who has lost the grant.** The job's next run is **refused**: the answer is that the person "has no standing" in the
database, as the run of Rita's job showed in section 17.6, and nothing runs. The job is still in the list, and it will fail at every
time until it is dealt with. Cancel it with `wmv job cancel`, and define it again with `--user` set to a person who has a right to the
database (or give that person's rights back, if she is to keep the job).

## Chapter 18

The exercises and their answers are now in the last part of [WebMV for Multi-value Programmers](../webmv-for-multivalue-programmers.md#exercises).


## Chapter 20

**1.** The first request is `201 Created`; the second and third are `412 Precondition Failed` (`record.duplicate`). The record is created once.
That is the point of `If-None-Match: *`: a program may repeat a "create" when it does not know whether the first arrived, and the
answer to the repeat carries the record that is there. (Run on a scratch server: `201`, `409`, `409`.)

**2.** The request is not wrong. The person's `api` flag is off, so every token of that person is refused at once (nothing is
deleted). An administrator turns it on, with `wmv user api NAME on` on the server or in the studio in admin mode (chapter 16.2 and 16.4).

**3.**

```text
{"id":"C3001","fields":{"NAME":"Gear Shop","STATE":"OR","SINCE":"2026-05-01","PHONE":["555-0150","555-0151"]}}
```

(The id is in the path when you `PUT`; the body is `{"fields":{...}}`. The phone numbers are made up. `PHONE` holds two values, so it is a list of two texts.)

**4.**

```python
rec = db.get_record("shop", "CUSTOMERS", "C1002")
rec.append("PHONE", "555-0140")
db.save_record("shop", "CUSTOMERS", rec)
```

Run against the chapter's server, `db.get_record("shop", "CUSTOMERS", "C1002").values("PHONE")` then gives `['555-0140']`. The last line can
raise `Conflict` when somebody saved the record after it was read. The program should read the record again (`e.current` already
holds it), apply its change to that, and save again, a few times at most.

## Chapter 21

Each answer is a test in `examples_bp_tests/programs/` (`ch21_ex1_test.bas` to `ch21_ex4_test.bas`, with a `.json` sidecar where it has
one). Copy them beside the others: `cp examples_bp_tests/programs/ch21_ex* tests21/`.

**1. Fifteen percent on 200.** The total must be 230:

```
// examples_bp_tests/programs/ch21_ex1_test.bas
test 'vat at fifteen percent'
// Chapter 21, exercise 1: tax at 15 percent on 200
call ch21_vat_total(200, 0.15, total)
assert total = 230, 'two hundred plus fifteen percent'
print 'total ':total
end
```

```wmv-run
cp examples_bp_tests/programs/ch21_ex* tests21/
wmv basic test --project shop21 tests21/ch21_ex1_test.bas
```

```output
PASSED  vat at fifteen percent  (tests21/ch21_ex1_test.bas)
1 passed, 0 failed, 0 errors
```

**2. The last second of the year.** The sidecar holds one key, `{"clock": "2026-12-31T23:59:59"}`. The test checks the border: due
yesterday is late, due today is not.

```
// examples_bp_tests/programs/ch21_ex2_test.bas
test 'late fee on the last day of the year'
// Chapter 21, exercise 2: the clock is frozen on the last day of 2026
call ch21_late_fee('2026-12-30', fee)
assert fee = 5, 'due yesterday is late'
call ch21_late_fee('2026-12-31', fee)
assert fee = 0, 'due today is not late'
print 'fees checked'
end
```

```wmv-run
wmv basic test --project shop21 tests21/ch21_ex2_test.bas
```

```output
PASSED  late fee on the last day of the year  (tests21/ch21_ex2_test.bas)
1 passed, 0 failed, 0 errors
```

**3. The misspelt key.** The sidecar has `fixtures`, not `fixture`, with one open order of `100.00`; the test expects a count of 1 and a
total of 100:

```json
{
 "files": {"orders": {"fields": [
   {"name": "order_date", "type": "date"},
   {"name": "amount", "type": "number(2)"},
   {"name": "status", "type": "text"}]}},
 "fixtures": [
   {"file": "orders", "id": "o1", "fields": ["2026-04-01", "100.00", "OPEN"]}
 ]
}
```

```wmv-run
wmv basic test --project shop21 tests21/ch21_ex3_test.bas
```

```output
PASSED  open orders total, with the key spelt right  (tests21/ch21_ex3_test.bas)
1 passed, 0 failed, 0 errors
```

**4. A stub for five kilograms.** The sidecar `ch21_ex4_test.json` holds the 10.00, as the answer of the call; the test, in
`ch21_ex4_test.bas`, holds the 12.50, as the expectation:

```json
{"stubs": {"call": {"ch21_courier_quote": {"outs": [null, "10.00"]}}}}
```

```wmv-run
wmv basic test --project shop21 tests21/ch21_ex4_test.bas
```

```output
PASSED  delivery of five kilograms with a stubbed courier  (tests21/ch21_ex4_test.bas)
1 passed, 0 failed, 0 errors
```

The "Try it" questions inside the chapters have no printed answers: run them, and compare with what the section said.
