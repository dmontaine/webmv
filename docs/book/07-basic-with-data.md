Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 7. BASIC with data

**Part 2 of 2.** [Chapter 6](06-basic-from-the-beginning.md) taught the language on its own. This half uses it on records: reading
and writing them by the names of their fields, loops over a file, errors with names, and transactions.

**Goal.** By the end of this chapter you can read a record and its fields by name, write, change and delete records, walk every
record of a file or a selection of it, work with the lines of an order, catch an error by its name and carry on, and make several
writes succeed or fail together.

**What you need.** A built `wmv` on your path, the folder `docs/book/examples_bp/` ([its README](examples_bp/README.md)), and
chapter 6. Chapters [3](03-records-and-files.md) and [4](04-describing-your-data.md) explain the shop's files and fields; this chapter
makes its own copy of the shop in section 7.1, so you can start here. Every command is typed in the folder `examples_bp`, and the
programs are in its `programs` folder, one file for each listing. The data changes as you go: each section uses what the sections
before it left. To start again, remove the folder `data7` and repeat section 7.1.

## 7.1 The shop, ready for programs

The shop has three files: `CUSTOMERS`, `PRODUCTS` and `ORDERS`. An order holds a reference to its customer and a group `LINES` of
three fields, the product, the quantity and the unit price of each line. The commands below describe the files as chapter 4 did, and
then **check** the fields that matter to a program: a value that does not fit them is refused when a record is written (chapter 4,
section 4.6). They make the database `shop` in a folder `data7`, so nothing from the earlier chapters is touched.

```wmv-run
mkdir -m 700 data7
wmv db create shop --data-dir data7
wmv catalog define CUSTOMERS --data-dir data7 --db shop
wmv catalog field CUSTOMERS NAME --pos 1 --type text --required --data-dir data7 --db shop
wmv catalog field CUSTOMERS STATE --pos 2 --type text --ci --data-dir data7 --db shop
wmv catalog field CUSTOMERS SINCE --pos 3 --type date --data-dir data7 --db shop
wmv catalog field CUSTOMERS PHONE --pos 4 --type text --shape multi --group CONTACT --data-dir data7 --db shop
wmv catalog field CUSTOMERS PHONE_KIND --pos 5 --type text --shape multi --group CONTACT --allowed shop,mobile,workshop --data-dir data7 --db shop
wmv catalog define PRODUCTS --data-dir data7 --db shop
wmv catalog field PRODUCTS NAME --pos 1 --type text --required --data-dir data7 --db shop
wmv catalog field PRODUCTS KIND --pos 2 --type text --allowed bike,part --data-dir data7 --db shop
wmv catalog field PRODUCTS PRICE --pos 3 --type 'number(2)' --data-dir data7 --db shop
wmv catalog field PRODUCTS COLOURS --pos 4 --type text --shape multi --data-dir data7 --db shop
wmv catalog define ORDERS --data-dir data7 --db shop
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS_PLACED --pos 1 --data-dir data7 --db shop
wmv catalog field ORDERS ORDER_DATE --pos 2 --type date --data-dir data7 --db shop
wmv catalog field ORDERS STATUS --pos 3 --type text --allowed OPEN,PAID,VOID --data-dir data7 --db shop
wmv catalog ref ORDERS PRODUCT PRODUCTS --reverse SOLD_IN --pos 4 --shape multi --group LINES --data-dir data7 --db shop
wmv catalog field ORDERS QTY --pos 5 --type integer --shape multi --group LINES --data-dir data7 --db shop
wmv catalog field ORDERS UNIT_PRICE --pos 6 --type 'number(2)' --shape multi --group LINES --data-dir data7 --db shop
wmv catalog field ORDERS AMOUNT --pos 7 --type 'number(2)' --data-dir data7 --db shop
wmv catalog checked CUSTOMERS SINCE on --data-dir data7 --db shop
wmv catalog checked PRODUCTS PRICE on --data-dir data7 --db shop
wmv catalog checked ORDERS CUSTOMER on --data-dir data7 --db shop
wmv catalog checked ORDERS ORDER_DATE on --data-dir data7 --db shop
wmv catalog checked ORDERS STATUS on --data-dir data7 --db shop
wmv catalog checked ORDERS QTY on --data-dir data7 --db shop
wmv catalog checked ORDERS UNIT_PRICE on --data-dir data7 --db shop
wmv catalog checked ORDERS AMOUNT on --data-dir data7 --db shop
```

```output
made master key file data7/system.master (a development convenience: keep it apart from the data)
created database shop
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"CUSTOMERS","field":"STATE","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"CUSTOMERS","field":"SINCE","id":3,"pos":3,"catalog_version":4,"affected_programs":[]}
{"file":"CUSTOMERS","field":"PHONE","id":4,"pos":4,"catalog_version":5,"affected_programs":[]}
{"file":"CUSTOMERS","field":"PHONE_KIND","id":5,"pos":5,"catalog_version":6,"affected_programs":[]}
{"file":"PRODUCTS","keyspace":41,"catalog_version":7,"affected_programs":[]}
{"file":"PRODUCTS","field":"NAME","id":1,"pos":1,"catalog_version":8,"affected_programs":[]}
{"file":"PRODUCTS","field":"KIND","id":2,"pos":2,"catalog_version":9,"affected_programs":[]}
{"file":"PRODUCTS","field":"PRICE","id":3,"pos":3,"catalog_version":10,"affected_programs":[]}
{"file":"PRODUCTS","field":"COLOURS","id":4,"pos":4,"catalog_version":11,"affected_programs":[]}
{"file":"ORDERS","keyspace":42,"catalog_version":12,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":13,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":2,"pos":2,"catalog_version":14,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":3,"pos":3,"catalog_version":15,"affected_programs":[]}
{"file":"ORDERS","field":"PRODUCT","id":4,"pos":4,"catalog_version":16,"affected_programs":[]}
{"file":"ORDERS","field":"QTY","id":5,"pos":5,"catalog_version":17,"affected_programs":[]}
{"file":"ORDERS","field":"UNIT_PRICE","id":6,"pos":6,"catalog_version":18,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":7,"pos":7,"catalog_version":19,"affected_programs":[]}
{"file":"CUSTOMERS","field":"SINCE","checked":true,"catalog_version":20,"affected_programs":[]}
{"file":"PRODUCTS","field":"PRICE","checked":true,"catalog_version":21,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","checked":true,"catalog_version":22,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","checked":true,"catalog_version":23,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","checked":true,"catalog_version":24,"affected_programs":[]}
{"file":"ORDERS","field":"QTY","checked":true,"catalog_version":25,"affected_programs":[]}
{"file":"ORDERS","field":"UNIT_PRICE","checked":true,"catalog_version":26,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","checked":true,"catalog_version":27,"affected_programs":[]}
```

The records are the ones chapter 3 wrote. Its four programs write them by position, which still works, and the files now have names
for what is in each position:

```wmv-run
wmv basic run programs/ch03_first_customer.bas --db shop --data-dir data7 --key-file data7/system.master
wmv basic run programs/ch03_more_customers.bas --db shop --data-dir data7 --key-file data7/system.master
wmv basic run programs/ch03_products.bas --db shop --data-dir data7 --key-file data7/system.master
wmv basic run programs/ch03_orders.bas --db shop --data-dir data7 --key-file data7/system.master
wmv query run 'LIST ORDERS CUSTOMER.NAME ORDER_DATE STATUS AMOUNT' --data-dir data7 --db shop
```

```output
written C1001 with 5 fields
written four more customers
written six products
written five orders
ID    NAME          ORDER_DATE  STATUS  AMOUNT
----  ------------  ----------  ------  ------
O1    Zürich Bikes  2026-04-01  OPEN    489.89
O2    Zürich Bikes  2026-04-09  PAID     37.50
O3    Blue Fox      2026-04-10  OPEN    823.00
O4    zed cycles    2026-04-12  PAID     79.80
O5    Blue Fox      2026-05-02  OPEN     49.00
5 record(s) listed
```

Every program in this chapter is run the same way. The command names the program, the database and the key:

```
wmv basic run programs/NAME.bas --db shop --data-dir data7 --key-file data7/system.master
```

A database has one owner at a time (chapter 3): run these commands while `wmv serve` is not running on `data7`.

**Try it.** Run `wmv query run 'LIST CUSTOMERS NAME SINCE' --data-dir data7 --db shop` and compare it with the customers of chapter 3.

## 7.2 Reading a record

`read(file, id)` gives a **record value**: the whole record, which knows what its fields are called. A file is named where it is
used, so there is nothing to open. A dot and a name reach a field: `customer.name` is the field `NAME`. The id is `customer.id`. The
name may be written in any case. A field that follows a reference goes on: `order.customer.name` is the name of the customer the
order points at.

```wmv-basic file=ch07_read_customer.bas
// Chapter 7, section 7.2: Read a record and its fields by name
customer = read(customers, 'C1001')
print customer.id:' ':customer.name
print 'state: ':customer.state
print 'since: ':customer.since:' = ':format(customer.since, 'date.long')
print 'phones: ':join(customer.phone, ', ')

order = read(orders, 'O1')
print 'order ':order.id:' of ':order.customer.name:', ':order.status:', ':order.amount
end
```

```wmv-run
wmv basic run programs/ch07_read_customer.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
C1001 Zürich Bikes
state: CA
since: 20260115 = January 15, 2026
phones: 555-0100, 555-0123, 555-0177
order O1 of Zürich Bikes, OPEN, 489.89
```

Three things to notice.

- The date prints as `20260115`: that is the stored form of a date. `format` makes the form a person reads. Chapter 4, section 4.8
  explains why.
- `customer.phone` is a **list**, because the field has many values. `join` makes one text of it, and `count(customer.phone)` is how
  many there are.
- The record is a copy. Changing `customer.state` in the program changes nothing in the file until you write it (section 7.4).

### A record that is not there

Asking for a record that does not exist is an error, not an empty record. The program below prints what `has` says, and then reads
anyway:

```wmv-basic file=ch07_missing.bas
// Chapter 7, section 7.2: A record that is not there
print has(customers, 'C9999')
customer = read(customers, 'C9999')
print 'this line is not reached'
end
```

```wmv-run
wmv basic run programs/ch07_missing.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output exit=1
0
record.missing: CUSTOMERS has no record C9999 (has(CUSTOMERS, id) asks first; read_or_new(...) makes an empty one) at line 3 of ch07_missing
  called from ch07_missing line 3
```

`has(file, id)` is `1` when the record exists and `0` when it does not. The error is named `record.missing`, and the message says
what to do. A program that does not know whether a record exists asks first:

```wmv-basic file=ch07_has.bas
// Chapter 7, section 7.2: Ask first with has
for each id in ['C1001', 'C9999', 'C1004']
   if has(customers, id) then
      customer = read(customers, id)
      print id:' is ':customer.name:' (':count(customer.phone):' phones)'
   else
      print id:' is not a customer'
   end if
next id
end
```

```wmv-run
wmv basic run programs/ch07_has.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
C1001 is Zürich Bikes (3 phones)
C9999 is not a customer
C1004 is Édith Vélos (0 phones)
```

Customer `C1004` has no phone, so her list is empty and its count is 0. Section 7.8 shows the other way to deal with a missing
record: to catch the error.

**Try it.** Read customer `C1003` and print the name and the second phone number (`customer.phone[2]`). Then ask for `C1006`
and read the message.

## 7.3 Fields by name, and what kind they are

A field read by name has the kind the catalog gave it. A date is a date, an amount is a number with two decimals, and the many values
of a field are a list. The next program shows each:

```wmv-basic file=ch07_kinds.bas
// Chapter 7, section 7.3: A field has the kind the catalog gave it
order = read(orders, 'O2')
print 'date:     ':order.order_date:' shown as ':format(order.order_date, 'date.iso')
print 'is it 9 April 2026? ':(order.order_date = '2026-04-09')
print 'a week later: ':format(add_days(order.order_date, 7), 'date.iso')
print 'amount:   ':order.amount:', plus 10 is ':format(order.amount + 10, decimals = 2)
print 'products: ':order.lines.product
print 'customer: ':order.customer:' is ':order.customer.name
field = 'status'
print field:':   ':order{field}
end
```

```wmv-run
wmv basic run programs/ch07_kinds.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
date:     20260409 shown as 2026-04-09
is it 9 April 2026? 1
a week later: 2026-04-16
amount:   37.50, plus 10 is 47.50
products: ["P201"]
customer: C1001 is Zürich Bikes
status:   PAID
```

- A date compares with a date, and with text that names one: `order.order_date = '2026-04-09'` is true. `add_days` moves it.
- `order.lines.product` is the column of the group: the product of every line, as a list.
- `order.customer` is the id the field holds, and `order.customer.name` follows it to the customer.
- `order{field}` reads the field whose **name is in a variable**. Only a name can be worked out this way, never code. A name that is
  not a field of the file stops the program, and the message gives the nearest one.

Two mistakes are refused **before the program runs**, because `wmv basic run --db` compiles the program against the database's
catalog first. The error is a compile error: the program prints nothing, and the message says what to write. A misspelt field name:

```wmv-basic file=ch07_misspelt_field.bas
// Chapter 7, section 7.3: A field name that is not in the file
customer = read(customers, 'C1001')
print customer.nmae
end
```

```wmv-run
wmv basic run programs/ch07_misspelt_field.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output exit=1
error[B0222]: CUSTOMERS has no field nmae (did you mean NAME?)
 --> programs/ch07_misspelt_field.bas:3:7
  |
3 | print customer.nmae
  |                ^^^^
help: write NAME
```

And a date used as a number, which older systems allowed and which gave wrong answers across a month end:

```wmv-basic file=ch07_date_sum.bas
// Chapter 7, section 7.3: A date is not a number
order = read(orders, 'O2')
later = order.order_date + 7
print later
end
```

```wmv-run
wmv basic run programs/ch07_date_sum.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output exit=1
error[B0225]: arithmetic on order.order_date (a date) is refused: a date is not a number of days; write add_days(order.order_date, n) to move a date, days_between(a, b) for the distance
 --> programs/ch07_date_sum.bas:3:9
  |
3 | later = order.order_date + 7
  |         ^^^^^^^^^^^^^^^^^^^^
help: Arithmetic on a date is refused (add_days, days_between), a date is compared with a date, a number with a number, text with text; a column or a list field is many values and is compared with any, every or no; an index [n] needs a group or a list; positions start at 1 (`wmv basic explain B0225` says more)
```

**Try it.** In `ch07_kinds.bas`, print how many days there are between the order and `2026-05-01` with `days_between`.

## 7.4 Writing and updating

To change a record, read it, change its fields, and write it back. `write product` writes a record to the file and the id it was
read from:

```wmv-basic file=ch07_update.bas
// Chapter 7, section 7.4: Read, change, write
product = read(products, 'P201')
print product.name:' costs ':product.price
product.price = product.price + 0.5
write product
again = read(products, 'P201')
print again.name:' now costs ':again.price
end
```

```wmv-run
wmv basic run programs/ch07_update.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
Chain costs 12.50
Chain now costs 13.00
```

To make a **new** record, start with `new(file)`, an empty record with no id, fill its fields, and write it **to an id** you choose.
The group is filled with `add`, which adds one line; its keys are the names of the group's fields:

```wmv-basic file=ch07_new_order.bas
// Chapter 7, section 7.4: A new record under an id of your choice
order = new(orders)
order.customer = 'C1002'
order.order_date = '2026-06-01'
order.status = 'OPEN'
add order.lines, { product: 'P202', qty: 2, unit_price: 24.00 }
order.amount = 48
write order to 'O6'
print 'written ':order.id
back = read(orders, 'O6')
print back.id:' ':format(back.order_date, 'date.long'):' ':back.customer.name:' ':back.amount
end
```

```wmv-run
wmv basic run programs/ch07_new_order.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
written O6
O6 June 1, 2026 Acme Tools 48.00
```

The date was assigned as ISO text and stored as digits, and `48` was stored as `48.00`, because the fields are checked. The three forms of
`write` do three different jobs:

| Written | Does | Refuses with |
|---|---|---|
| `write order` | saves a record you read, to its own id | `record.conflict`: the record changed after you read it (section 7.9). `record.no_id`: the record came from `new` and has no id yet |
| `write order to 'O6'` | makes a record under that id | `record.duplicate`: the id is already used. A write never replaces a record by accident |
| `write rec to orders, 'O6'` | the older form of chapter 3, by position; it replaces a record without asking | |

When a program should make a record if it is not there, and change it if it is, `read_or_new(file, id)` is the record, or an empty
one with that id that does not exist until it is written:

```wmv-basic file=ch07_read_or_new.bas
// Chapter 7, section 7.4: read_or_new - the record, or an empty one
bell = read_or_new(products, 'P300')
print 'P300 exists before: ':has(products, 'P300')
bell.name = 'Bell'
bell.kind = 'part'
bell.price = 6.5
write bell
print 'P300 exists after:  ':has(products, 'P300')
print bell.id:' ':bell.name:' ':bell.price
end
```

```wmv-run
wmv basic run programs/ch07_read_or_new.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
P300 exists before: 0
P300 exists after:  1
P300 Bell 6.50
```

Run it a second time and `P300` exists before; the same program then changes the bell instead of making it.

**Try it.** Change customer `C1004`'s state to `OR` with a program of your own (read, assign `customer.state`, write), and check it with
`wmv query run 'LIST CUSTOMERS NAME STATE' --data-dir data7 --db shop`.

## 7.5 Deleting

`delete file, id` removes a record. Here the bell of the last section is removed, and `has` shows the difference:

```wmv-basic file=ch07_delete.bas
// Chapter 7, section 7.5: Delete a record
print 'before: ':has(products, 'P300')
delete products, 'P300'
print 'after:  ':has(products, 'P300')
end
```

```wmv-run
wmv basic run programs/ch07_delete.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
before: 1
after:  0
```

A record that other records point at is protected. The order's `CUSTOMER` is a checked reference, so a customer who has orders cannot
be deleted, and there is no cascade that would take the orders with it:

```wmv-basic file=ch07_delete_refused.bas
// Chapter 7, section 7.5: A customer with orders cannot be deleted
delete customers, 'C1001'
print 'this line is not reached'
end
```

```wmv-run
wmv basic run programs/ch07_delete_refused.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output exit=1
sys.trigger.refused: A trigger refused the change: cannot delete CUSTOMERS C1001: referred to by ORDERS O1 (field CUSTOMER), ORDERS O2 (field CUSTOMER) at line 2 of ch07_delete_refused
  called from ch07_delete_refused line 2
```

The message names the orders that stand in the way. Section 7.8 shows how a program catches this refusal and says it in its own words.

**Try it.** Write a program that makes a record `P301` in `PRODUCTS`, then deletes it, and prints `has` before and after.

## 7.6 Loops over a file

`for each` walks the records of a file, one at a time, in id order. The variable is the record: `customer` below is a record value,
as in section 7.2.

```wmv-basic file=ch07_every_customer.bas
// Chapter 7, section 7.6: A loop over every record of a file
n = 0
for each customer in customers
   n = n + 1
   who = customer.id
   print who:'  ':format(customer.name, width = 14):' orders: ':count(o in orders where o.customer = who)
next customer
print n:' customers'
end
```

```wmv-run
wmv basic run programs/ch07_every_customer.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
C1001  Zürich Bikes   orders: 2
C1002  Acme Tools     orders: 1
C1003  Blue Fox       orders: 2
C1004  Édith Vélos    orders: 0
C1005  zed cycles     orders: 1
5 customers
```

`count(o in orders where o.customer = who)` counts the records of another file that meet a condition. The name `o` lives only
inside the brackets.

### A selection

Add `where` to walk only the records that meet a condition, and `by` to put them in an order. The words are those of the query
language of chapter 5, with BASIC's names: a field is reached through the loop's variable (`order.status`), and a bare name
(`limit`, below) is the program's own variable.

```wmv-basic file=ch07_open_orders.bas
// Chapter 7, section 7.6: A loop over a selection of a file
total = 0
for each order in orders where order.status = 'OPEN' by order.order_date desc
   print order.id:' ':format(order.order_date, 'date.iso'):' ':format(order.customer.name, width = 13):format(order.amount, decimals = 2, width = 8)
   total = total + order.amount
next order
print 'open orders come to ':format(total, 'money')
end
```

```wmv-run
wmv basic run programs/ch07_open_orders.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
O6 2026-06-01 Acme Tools      48.00
O5 2026-05-02 Blue Fox        49.00
O3 2026-04-10 Blue Fox       823.00
O1 2026-04-01 Zürich Bikes   489.89
open orders come to $1,409.89
```

The records are chosen before the loop starts. A `where` is worked out by the query engine, which can use an index, so on a large
file it is the better way to choose records than a loop with an `if` inside it.

`select` gives the **ids** of a selection as a list, which a program can count, keep, print or walk:

```wmv-basic file=ch07_select.bas
// Chapter 7, section 7.6: select gives a list of ids
limit = 100
big = select(o in orders where o.amount > limit)
print count(big):' orders over ':limit:': ':join(big, ', ')
for each id in big
   order = read(orders, id)
   print id:' ':order.customer.name:' ':order.amount
next id
end
```

```wmv-run
wmv basic run programs/ch07_select.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
2 orders over 100: O1, O3
O1 Zürich Bikes 489.89
O3 Blue Fox 823.00
```

### Writing what you walk

The body of a loop may write the very records it walks. Because the records were chosen first, the loop does not meet a record twice.
This program puts the price of every part up by 10 per cent:

```wmv-basic file=ch07_price_rise.bas
// Chapter 7, section 7.6: Write the records a loop walks
for each product in products where product.kind = 'part'
   product.price = round(product.price * 1.1, 2)
   write product
   print product.name:' now ':product.price
next product
end
```

```wmv-run
wmv basic run programs/ch07_price_rise.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
Helmet now 43.89
Chain now 14.30
Lock now 26.40
```

`round(x, 2)` is there on purpose: a checked money field refuses more than two decimals, because WebMV never rounds money for you.

Two things the body of a `for each` may not do: assign the loop's variable, or `remove` from the collection it walks. Both are
errors when the program is compiled. To remove records while you look at them, `select` first, then walk the ids.

**Try it.** Print the customers of state `CA` with `where customer.state = 'CA'`. Then print every order, the largest first, with
`by order.amount desc`.

## 7.7 The lines of an order, and other lists

The lines of an order are a **group**: the product, the quantity and the unit price of each line, kept in step. In a program the
group is a list of **rows**. `order.lines..count` is the number of rows (the two dots are explained below), and a column is a list
of one field of every row: `order.lines.product`, `sum(order.lines.qty)`. A `for each` over the group gives the rows one at a time:

```wmv-basic file=ch07_lines.bas
// Chapter 7, section 7.7: The lines of an order, read by name
order = read(orders, 'O3')
print 'lines: ':order.lines..count
print 'products: ':join(order.lines.product, ', ')
print 'items: ':sum(order.lines.qty)
for each line in order.lines
   print '  ':line.product.name:' x ':line.qty:' at ':line.unit_price
next line
end
```

```wmv-run
wmv basic run programs/ch07_lines.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
lines: 2
products: P101, P202
items: 2
  Gravel Pro x 1 at 799.00
  Lock x 1 at 24.00
```

- **One dot, or two.** A single dot reaches the **data** a value holds: a field, a column, the id. Two dots ask for a property or an
  operation of the value: `order.lines..count` is the function `count(order.lines)` written left to right. Every function can be
  written either way, so `d..add_days(30)..format('date.iso')` reads in the order it happens.
- **A row's members.** A member of a row is named like a field, in any case: `line.qty` is the catalog's `QTY`. A member that is a
  reference is followed with another dot, as a field is: `line.product.name` is the name of the line's product. A row has its
  group's members and no others, so `line.qtx = 2` is an error naming `qtx`, never a new member.

To change the lines, change the rows and write the order. `add` appends a row, `remove order.lines[2]` takes one out, and
`order.lines[1].qty = 3` changes one cell:

```wmv-basic file=ch07_edit_lines.bas
// Chapter 7, section 7.7: Add, change and remove lines, then write
order = read(orders, 'O5')
print 'before: ':order.lines..count:' lines, amount ':order.amount
add order.lines, { product: 'P200', qty: 1, unit_price: 43.89 }
order.lines[1].qty = 3
remove order.lines[2]
amount = 0
for each line in order.lines
   amount = amount + line.qty * line.unit_price
next line
order.amount = amount
write order
again = read(orders, 'O5')
print 'after:  ':again.lines..count:' lines, amount ':again.amount
print 'products ':join(again.lines.product, ', '):', quantities ':join(again.lines.qty, ', ')
end
```

```wmv-run
wmv basic run programs/ch07_edit_lines.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
before: 2 lines, amount 49.00
after:  2 lines, amount 81.39
products P201, P200, quantities 3, 1
```

The order had two lines (two chains and a lock); the program made it three chains and a helmet, and worked the amount out again. Position
numbers count from 1. A row copied with `row = order.lines[2]` is a **copy**: changing `row` leaves the order alone, while the variable
of a `for each` over `order.lines` is the row itself.

A field that is only a list, such as the colours of a product, is read and changed the same way:

```wmv-basic file=ch07_colours.bas
// Chapter 7, section 7.7: A field with a list of values
bike = read(products, 'P100')
print bike.name:' comes in ':count(bike.colours):' colours: ':join(bike.colours, ', ')
print 'the first is ':bike.colours[1]
add bike.colours, 'blue'
remove bike.colours[1]
write bike
print 'now: ':join(read(products, 'P100').colours, ', ')
end
```

```wmv-run
wmv basic run programs/ch07_colours.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
Roadster comes in 2 colours: red, black
the first is red
now: black, blue
```

**Try it.** Print the order `O1` with its lines: for each line the product's name, the quantity and the line's cost
(`line.qty * line.unit_price`).

## 7.8 Errors have names

Section 7.2 met `record.missing`. Every error of the data has a **code**: a word, a dot and a word. A program can **catch** an
error by its code, deal with it, and go on. The block is `try`, then `catch 'code' as err` for each error it handles:

```wmv-basic file=ch07_catch.bas
// Chapter 7, section 7.8: Catch an error by its name
try
   customer = read(customers, 'C9999')
   print 'this line is not reached'
catch 'record.missing' as err
   print 'caught ':err.code
   print err.message
end try

try
   bell = new(products)
   bell.name = 'Bell'
   write bell to 'P100'
catch 'record.duplicate' as err
   print 'caught ':err.code
   print err.message
end try

order = read(orders, 'O2')
try
   order.order_date = 'next week'
   write order
catch 'record.invalid' as err
   print 'caught ':err.code:' about the field ':err.field
   print err.message
end try

try
   order = read(orders, 'O99')
catch 'record' as err
   print 'the family record takes ':err.code
end try

try
   order = read(orders, 'O99')
catch as err
   print 'a bare catch takes ':err.code
end try
print 'the program went on'
end
```

```wmv-run
wmv basic run programs/ch07_catch.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
caught record.missing
CUSTOMERS has no record C9999 (has(CUSTOMERS, id) asks first; read_or_new(...) makes an empty one)
caught record.duplicate
PRODUCTS already has a record P100: `write record` changes it, `write record to` only creates
caught record.invalid about the field ORDER_DATE
field 2 (ORDER_DATE) of ORDERS is checked and "next week" is not a valid date
the family record takes record.missing
a bare catch takes record.missing
the program went on
```

`err` is a value with four members:

| Member | Holds |
|---|---|
| `err.code` | the code, such as `record.missing` |
| `err.message` | what happened, in a sentence (never empty) |
| `err.field` | the field a `record.invalid` or a `field.unknown` is about, in the catalog's spelling; empty otherwise |
| `err.line` | the line of the program that raised it |

Notice what the blocks show.

- **A value is checked when the record is written, not when it is assigned.** `order.order_date = 'next week'` is accepted, and
  `write order` refuses it with `record.invalid`, naming the field.
- **`catch 'record'` takes every code that begins with `record.`** (`record.missing`, `record.duplicate`, `record.conflict`).
- **A bare `catch as err` takes the codes of the data and the system** (`record.*`, `field.unknown`, `permission.denied`, `value.*`,
  `collection.no_element`). It never takes a `sys.` code. The `sys` codes are the program's own mistakes and rules of the
  catalog; they stop the program unless a `catch` names them.

The codes this chapter meets:

| Code | Raised when |
|---|---|
| `record.missing` | `read` of an id that does not exist |
| `record.duplicate` | `write ... to id` of an id that exists |
| `record.conflict` | `write` of a record that changed after it was read |
| `record.invalid` | a checked field is written a value that does not fit: the wrong kind, one outside `--allowed`, a reference to a record that is not there |
| `field.unknown` | a field name worked out while the program runs (`order{field}`) that is not a field of the file. A name written in the program is refused earlier, when the program is compiled (section 7.3) |
| `value.wrong_kind` | a value of the wrong kind that shows only when the program runs, such as one value given to a field that holds a list (`rec.PHONE_KIND = 'shop'`) |
| `sys.trigger.refused` | a rule of the catalog refuses a change that is not about one value, such as deleting a record that others point at |
| `sys.lock.timeout` | a record another session holds did not come free in time (section 7.9) |

A rule of the catalog refuses in one of two ways. A value that does not fit a checked field - a status outside its `--allowed`
list, a customer that does not exist - is `record.invalid`, the same as a value of the wrong kind, and `err.field` names the field.
A change refused for another reason, such as deleting a customer that orders point at, is `sys.trigger.refused`. The next program
catches three refusals and says nothing more than the message:

```wmv-basic file=ch07_refused.bas
// Chapter 7, section 7.8: A rule of the catalog refuses a change
order = read(orders, 'O2')
try
   order.status = 'LOST'
   write order
catch 'record.invalid' as err
   print err.message
end try

try
   delete customers, 'C1001'
catch 'sys.trigger.refused' as err
   print err.message
end try

try
   write order to 'O1'
catch 'record.duplicate' as err
   print err.message
end try
print 'O2 is still ':read(orders, 'O2').status
end
```

```wmv-run
wmv basic run programs/ch07_refused.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
A trigger refused the change: ORDERS O2: STATUS holds 'LOST', which is not one of OPEN, PAID, VOID
A trigger refused the change: cannot delete CUSTOMERS C1001: referred to by ORDERS O1 (field CUSTOMER), ORDERS O2 (field CUSTOMER)
ORDERS already has a record O1: `write record` changes it, `write record to` only creates
O2 is still PAID
```

### Your own errors, and finally

A program can raise an error of its own with `throw 'code', 'message'`. The code starts with a word of yours (the book uses `shop`),
never with `sys` or with the first word of a code WebMV raises (`record`, `field`, `permission`, `value` ...): a program cannot
pretend to be the system. `finally` runs whichever way the block ends, so it is the place for a line that must always be printed
(or, later, a cleanup).

```wmv-basic file=ch07_throw.bas
// Chapter 7, section 7.8: Your own error, and finally
subroutine reserve(product_id, wanted)
   product = read(products, product_id)
   if wanted > 5 then
      throw 'shop.too_many', $'only 5 of {product.name} can be reserved at once'
   end if
   print 'reserved ':wanted:' x ':product.name
end subroutine

for each wanted in [2, 9]
   try
      call reserve('P200', wanted)
   catch 'shop.too_many' as err
      print err.code:': ':err.message
   finally
      print 'request for ':wanted:' dealt with'
   end try
next wanted
end
```

```wmv-run
wmv basic run programs/ch07_throw.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
reserved 2 x Helmet
request for 2 dealt with
shop.too_many: only 5 of Helmet can be reserved at once
request for 9 dealt with
```

**Try it.** In `ch07_refused.bas` change the second `catch` to a bare `catch as err`. It does not catch the refused delete: the
refusal is a `sys.trigger.refused`, and the program stops with that code. Change the `catch` back to name it.

## 7.9 Transactions: all or nothing

Some work is several writes that only make sense together. Paying two orders at once is one piece of work: if the second cannot be
paid, the first must not stay paid. A **transaction** makes the writes of a block one unit. Reaching `end transaction` **commits**
them all. An error that leaves the block **undoes** them all.

```wmv-basic file=ch07_all_or_nothing.bas
// Chapter 7, section 7.9: All or nothing
subroutine pay_both(first_id, second_id)
   try
      transaction
         for each id in [first_id, second_id]
            order = read(orders, id)
            order.status = 'PAID'
            write order
            print 'paid ':id
         next id
      end transaction
      print 'both paid'
   catch 'record.missing' as err
      print 'nothing paid: ':err.message
   end try
end subroutine

call pay_both('O1', 'O99')
print 'O1 is ':read(orders, 'O1').status
call pay_both('O1', 'O3')
print 'O1 is ':read(orders, 'O1').status
end
```

```wmv-run
wmv basic run programs/ch07_all_or_nothing.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
paid O1
nothing paid: ORDERS has no record O99 (has(ORDERS, id) asks first; read_or_new(...) makes an empty one)
O1 is OPEN
paid O1
paid O3
both paid
O1 is PAID
```

The first call wrote `O1`, then met `O99`, which does not exist. The program printed `paid O1`, yet afterwards `O1` is still `OPEN`: the
error took the write back. The second call, with two orders that exist, commits both.

### Undo on purpose

`rollback` undoes the writes of the block and leaves it. Inside the block a program sees its own writes, as the second line of the
output shows; after the block they are gone:

```wmv-basic file=ch07_rollback.bas
// Chapter 7, section 7.9: Undo on purpose with rollback
limit = 100
voided = 0
transaction
   for each id in ['O5', 'O6']
      order = read(orders, id)
      order.status = 'VOID'
      write order
      voided = voided + order.amount
   next id
   print 'inside the block, O5 is ':read(orders, 'O5').status
   if voided > limit then
      print voided:' is more than ':limit:': undo'
      rollback
   end if
   print 'not reached when undone'
end transaction
print 'after the block, O5 is ':read(orders, 'O5').status
end
```

```wmv-run
wmv basic run programs/ch07_rollback.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
inside the block, O5 is VOID
129.39 is more than 100: undo
after the block, O5 is OPEN
```

The other ways out of a block: `return`, `exit` and `continue` commit what was written so far. A `transaction` inside another one
joins it: nothing commits until the outer `end transaction`, and a `rollback` in the inner block undoes both.

### When someone else changes a record

You read a record, think, and write it back. Meanwhile someone else may have saved the same record. WebMV does not let your older
copy overwrite the newer one: the write raises `record.conflict`, and inside a transaction **every** write of the block is undone.
The program below plays both parts. `theirs` is the copy the other person saved first:

```wmv-basic file=ch07_conflict.bas
// Chapter 7, section 7.9: Someone saved the record while you held a copy
mine = read(orders, 'O6')
theirs = read(orders, 'O6')
theirs.status = 'PAID'
write theirs
print 'the other session saved O6 as ':read(orders, 'O6').status

chain = read(products, 'P201')
try
   transaction
      chain.price = 15
      write chain
      mine.status = 'VOID'
      write mine
   end transaction
catch 'record.conflict' as err
   print err.code:': ':err.message
end try
print 'O6 is ':read(orders, 'O6').status:', the chain costs ':read(products, 'P201').price
end
```

```wmv-run
wmv basic run programs/ch07_conflict.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
the other session saved O6 as PAID
record.conflict: ORDERS O6 changed after it was read (read it again, or write from the record you last wrote)
O6 is PAID, the chain costs 14.30
```

The write of the chain went in first, and it was taken back with the rest of the block. The cure for a conflict is the one the
message gives: read the record again, make the change again, write again.

### A record that someone else holds

A write inside a transaction can meet a record that another session is working on and holds. The write does not fail at once: it
**waits** for the other session, for up to 5 seconds. If the other session lets go in time, the write goes on and the block commits as
usual. If it does not, the write raises `sys.lock.timeout`, and every write of the block is undone. You catch it by name, as you
caught `record.missing`: `catch 'sys.lock.timeout' as err`. A second code, `sys.lock.refused`, is raised at once in the one case
that can never be granted: two sessions that each wait for a record the other holds.

The examples of this book run one program at a time, so they cannot show a lock held by someone else, and this paragraph was not run.
The program of the next section already has the `catch` for it.

**Try it.** In `ch07_all_or_nothing.bas`, call `pay_both('O99', 'O1')` with the missing id first. What does the output look like, and
why is the result the same?

## 7.10 A whole program: take an order

This program takes an order. It reads the customer and each product, builds the order with its lines, works out the amount, and writes
it, all in one transaction. A product that does not exist stops the order, and nothing of it is kept. The subroutine `take_order`
handles one order; it is called twice, the second time with a product that is not in the shop. At the end a loop prints the orders of
the customer, with their lines.

```wmv-basic file=ch07_take_order.bas
// Chapter 7, section 7.10: Take an order - all the parts together
// One call makes one order: the order record and its lines, all or nothing.
subroutine take_order(order_id, customer_id, wanted)
   try
      transaction
         customer = read(customers, customer_id)
         order = new(orders)
         order.customer = customer.id
         order.order_date = '2026-06-02'
         order.status = 'OPEN'
         amount = 0
         for each want in wanted
            product = read(products, want{'product'})
            add order.lines, { product: product.id, qty: want{'qty'}, unit_price: product.price }
            amount = amount + want{'qty'} * product.price
         next want
         order.amount = amount
         write order to order_id
      end transaction
      print order_id:' taken for ':customer.name:': ':format(amount, 'money')
   catch 'record.missing' as err
      print order_id:' not taken: ':err.message
   catch 'sys.lock.timeout' as err
      print order_id:' not taken: another session holds a record, try again'
   end try
end subroutine

call take_order('O7', 'C1002', [{ product: 'P201', qty: 2 }, { product: 'P202', qty: 1 }])
call take_order('O8', 'C1002', [{ product: 'P201', qty: 1 }, { product: 'P999', qty: 1 }])

for each order in orders where order.customer = 'C1002' by order.id
   print order.id:' ':order.status:' ':format(order.amount, decimals = 2, width = 7)
   for each line in order.lines
      print '   ':format(line.product.name, width = 8):format(line.qty, width = 3):format(line.unit_price, decimals = 2, width = 8)
   next line
next order
print 'O8 exists: ':has(orders, 'O8')
end
```

```wmv-run
wmv basic run programs/ch07_take_order.bas --db shop --data-dir data7 --key-file data7/system.master
```

```output
O7 taken for Acme Tools: $55.00
O8 not taken: PRODUCTS has no record P999 (has(PRODUCTS, id) asks first; read_or_new(...) makes an empty one)
O6 PAID   48.00
   Lock      2   24.00
O7 OPEN   55.00
   Chain     2   14.30
   Lock      1   26.40
O8 exists: 0
```

Read it once from the top. `want{'product'}` reads an element of a collection (chapter 6, section 6.10). The prices come from the
products, so the order keeps the price of the day, even when the product's price changes later. `add order.lines, { ... }` builds the
lines, and the `amount` is the sum of quantity times price. The order is written to its id only at the end, so a customer or a product
that is missing stops the block before anything is stored. The second order shows it: `O8` was begun, a line was added, and then
`P999` was not found; `O8` does not exist.

The program has the layers of the chapter in it: fields by name (7.2 to 7.4), a loop over a selection (7.6), and errors and a
transaction around the work (7.8 and 7.9). The shop now holds seven orders, `O1` to `O7`.

**Try it.** Take a third order, `O9`, for customer `C1004`: one `P100` and one `P200`. Run `ch07_open_orders.bas` again to see it in the
list of open orders.

## Coming from MV

> **Coming from MV: what changed in this half, and why.** Every statement here was checked against the program or `docs/basic.md`.
>
> - **No `OPEN`.** A file is named where it is used: `read(orders, id)`, `write x to orders, id`, `delete orders, id`. `open` is a
>   compile error that says so, and `wmv basic convert` drops it.
> - **`READ x FROM f, id ELSE ...` is `x = read(f, id)`.** A record that is not there is the error `record.missing`, not an empty
>   string and a branch you may forget. Ask with `has(f, id)` first, or catch the error.
> - **Fields have names.** `order.status` and `order.lines[2].qty` take the place of `rec<3>` and `rec<5, 2>` in a program that
>   reads a described file, and `rec<3>` on such a file is refused. A name says what the field is, and a typo in it is an error with a
>   "did you mean" that stops the program before it runs.
> - **A group is a list of rows**, and a loop over it gives each row. The parallel `vm` fields of chapter 3 stay in the stored record;
>   the program never has to count marks.
> - **`READU`, `WRITEU`, `RELEASE`, `LOCKED` and `BEGIN TRANSACTION` ... `COMMIT` are a `transaction` block.** Its end commits, an
>   error or `rollback` undoes, and a change by someone else raises `record.conflict`. A write that meets a record another session
>   holds waits for it (up to 5 seconds) and then raises `sys.lock.timeout`. The `LOCKED` clause has no equal, so `wmv basic
>   convert` lists a program that uses it for a person to change.
> - **`SELECT` and `READNEXT` become `for each` and `select(...)`.** `select f to 2` and `readnext id from 2` are refused and name the
>   new forms.
> - **Errors are named, and caught by name.** `write ... on error`, `delete ... else` and `@EXCEPTION` are replaced by `try` ...
>   `catch 'record.missing' as err`. The old unquoted `catch record.missing` is refused (B0246) and the converter writes the new
>   form.
> - **A write is refused, not accepted and found later.** A checked field refuses a value that does not fit (the wrong kind, outside
>   `--allowed`, a reference to nothing) with `record.invalid`; a delete that others point at is refused with `sys.trigger.refused`.
> - **Dates and money are what they are.** A date read from a field is a date (`add_days`, `days_between`), never a number of days,
>   and money is never rounded for you.

## Summary

- `read(file, id)` gives a record value; `has(file, id)` asks whether it exists; a missing record is `record.missing`. A field is read
  by name: `customer.name`, `order.customer.name`, `order.lines.product`.
- A field has the kind the catalog gave it: a date, a number, a list. `format` shows it; a date is never added to as a number.
- `write record` saves, `write record to id` makes, `new(file)` and `read_or_new(file, id)` start one, `delete file, id` removes one.
- `for each record in file where ... by ...` walks a file or a selection; `select(...)` gives ids; `count`, `sum` and `join` work on
  rows and columns.
- A group is a list of rows: `add`, `remove` and `order.lines[1].qty = 3` change it, and `write` stores it.
- Errors have codes. `try` ... `catch 'code' as err` ... `finally` ... `end try`; `err.code`, `err.message`, `err.field`, `err.line`;
  a bare `catch` never takes a `sys.` code; `throw 'shop.code', 'message'` raises your own.
- `transaction` ... `end transaction` makes writes one unit: an error or `rollback` undoes them; `record.conflict` when a record
  changed; a record held by someone else is waited for, then `sys.lock.timeout`.

## Exercises

1. Print the name of every customer who has a phone, with the phone numbers.
2. Print how many orders are paid, and what they come to together.
3. Print the name of the products `P100`, `P555` and `P202`, and say `is not a product` for one that does not exist, without using `has`.
4. Write a subroutine that raises the price of two products by the same amount, both or neither, and call it once with a product that
   does not exist.

Answers: [appendix A](appendix-a-answers.md).

*Next: chapter 8, forms and apps (coming).*
