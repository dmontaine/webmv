Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 4. Describing your data

**Goal.** By the end of this chapter you can describe the shop's files in the catalog: name the fields, say what type each holds,
declare which fields point at other files, group the fields that belong together, turn on checking for the fields whose data is
clean, and read dates, times and datetimes the way WebMV stores and shows them.

**What you need.** The database `shop` as [chapter 3](03-records-and-files.md) left it, in the folder `shop_data`: the files
`CUSTOMERS`, `PRODUCTS`, `ORDERS` and `TRIAL`, with records and no description of their fields. To start here, run the blocks of
chapter 3 in order. The programs are in `docs/book/examples_bp/programs/`.

## 4.1 Describing a field

The **catalog** is the description of a database: its files, the fields in them, the type of each field, which fields point at
other files, and which fields are indexed. There is **one catalog for the whole database**, not one for each file, so a query can
use a field of any file by name.

The catalog holds four kinds of item:

- a **field**: a name for a position of a record, with a type;
- a **reference**: a field whose values are ids of records in another file (section 4.5);
- a **group**: fields whose values belong together (section 4.2);
- a **formula**: a field that is worked out from others (section 4.9; formulas are still being finished).

The catalog **describes, and enforces only when you ask.** A field needs no description to hold data, and the data you have
written already stays as it is. A description gives a position a name and a type, and queries read the values through it.

Describe the first three fields of `CUSTOMERS`. The command takes a file, a name, and the position it names:

```wmv-run
wmv catalog field CUSTOMERS NAME --pos 1 --type text --heading Name --required --data-dir shop_data --db shop
wmv catalog field CUSTOMERS STATE --pos 2 --type text --ci --data-dir shop_data --db shop
wmv catalog field CUSTOMERS SINCE --pos 3 --type date --data-dir shop_data --db shop
```

```output
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":5,"affected_programs":[]}
{"file":"CUSTOMERS","field":"STATE","id":2,"pos":2,"catalog_version":6,"affected_programs":[]}
{"file":"CUSTOMERS","field":"SINCE","id":3,"pos":3,"catalog_version":7,"affected_programs":[]}
```

Each answer gives the field's stable `id` and its position. The options say:

- `--pos 1` names the position the data already has. (For a file with no data you leave it out, and the field gets the next free
  position.)
- `--type` is one of `text`, `number`, `number(N)`, `integer`, `date`, `time`, `datetime`, `boolean`, `binary` and `ref`.
- `--heading Name` is the title of the column in a printed listing. The default heading is the name.
- `--required` is a rule for when the field is checked (section 4.6). `--ci` makes comparison **case-blind**, so that `ca` finds
  `CA`.

Now the listing shows names instead of positions, and the date in the form people write it:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME STATE SINCE' --data-dir shop_data --db shop
```

```output
ID     Name          STATE  SINCE
-----  ------------  -----  ----------
C1001  Zürich Bikes  CA     2026-01-15
C1002  Acme Tools    NY     2026-02-20
C1003  Blue Fox      CA     2026-03-02
C1004  Édith Vélos   WA     2026-03-18
C1005  zed cycles    OR     2026-04-02
5 record(s) listed
```

The stored value of `SINCE` is still `20260115`; section 4.8 explains the two forms. The type decides how a value is compared,
sorted and shown. The stored form of each type is:

| Type | Stored form | Example |
|---|---|---|
| `text` | the text | `Smith` |
| `number` | a decimal | `1234.5` |
| `number(N)` | a decimal with exactly N decimals; money is `number(2)` | `12.00`, not `12` |
| `integer` | digits, no point | `-17` |
| `date` | digits `YYYYMMDD` | `20261123` |
| `time` | digits `HHMMSSCC` (CC is hundredths of a second) | `07050050` is 07:05:00.50 |
| `datetime` | digits `YYYYMMDDHHMMSSCC`, in UTC | `2026112315050000` |
| `boolean` | `1` or `0` | |
| `ref` | the id of a record in another file | `C1001` |

**Try it.** Run `wmv catalog show CUSTOMERS --data-dir shop_data --db shop` and find your three fields in the JSON. It also holds a
JSON Schema for the record, which you can give to a program or to an AI helper.

## 4.2 Lists and groups

A field that holds a list of values is described with `--shape multi`. The shape `multi2` is for values that hold subvalues. A
single field is `single`, the default.

Fields that belong together form a **group**. A phone number and its kind are a group: the first kind goes with the first number.
Give the two fields the same `--group` name:

```wmv-run
wmv catalog field CUSTOMERS PHONE --pos 4 --type text --shape multi --group CONTACT --data-dir shop_data --db shop
wmv catalog field CUSTOMERS PHONE_KIND --pos 5 --type text --shape multi --group CONTACT --allowed shop,mobile,workshop --data-dir shop_data --db shop
```

```output
{"file":"CUSTOMERS","field":"PHONE","id":4,"pos":4,"catalog_version":8,"affected_programs":[]}
{"file":"CUSTOMERS","field":"PHONE_KIND","id":5,"pos":5,"catalog_version":9,"affected_programs":[]}
```

`--allowed` is a list of the only values the field may hold, enforced when the field is checked. The catalog now holds the group,
as a named list of its members:

```wmv-run
wmv catalog show CUSTOMERS --data-dir shop_data --db shop --format json | jq -c '.files[0].groups'
```

```output
[{"name":"CONTACT","members":["PHONE","PHONE_KIND"]}]
```

A group is a small table inside the record: one row for each phone. Forms show a group as a table with **+ line** and **x**
buttons, and reports can print it as lines under the record (chapter 11). A group whose fields have different numbers of values is
padded with empty values when it is read, and never refused. The order lines will be a group too, in section 4.5.

**Try it.** Add a group of your own to the plan on paper: a customer with two addresses, each with a street and a town. Which
fields would you make, and what would the group be called?

## 4.3 One item for each stored field

A position of a record belongs to **one stored field with one name**. A second name for the same position is refused:

```wmv-run
wmv catalog field CUSTOMERS COMPANY --pos 1 --type text --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: position 1 of CUSTOMERS is already field NAME: a stored field has one position and one name (a second view of the same data is a computed field)
```

If you want another view of the same data, with another heading or another form, that is a formula over the stored field
(section 4.9), not a second name. A position that has been given is never given again, even if its field is dropped later, and a
field's `id` is never reused, so a query that was saved against a field cannot silently change meaning.

## 4.4 Names

A name is **letters, digits and `_`** (`order_date`, `orders_placed`). The dot is not a part of a name. In WebMV the dot means "a
member of" (a field of a record), so a name with a dot is refused, and the message says what to write:

```wmv-run
wmv catalog field CUSTOMERS order.price --type text --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: order.price holds a dot: the dot means only "a member of", so names are letters, digits and '_' (write order_price)
```

A name also cannot be one of the **query keywords**, which are reserved, because a query could not tell the field from the word.
`TOTAL`, `BY`, `WHERE`, `DESC`, `EXPLODE`, `BREAK`, `NO`, `LIMIT` and `WHEN` are some of them:

```wmv-run
wmv catalog field CUSTOMERS TOTAL --type text --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: TOTAL is reserved (a word of the query language) and cannot be a name
```

Names are unique within a file, and may repeat between files. A field name is written as the catalog gives it; this book writes
names in capital letters.

Describe the products in the same way:

```wmv-run
wmv catalog field PRODUCTS NAME --pos 1 --type text --required --data-dir shop_data --db shop
wmv catalog field PRODUCTS KIND --pos 2 --type text --allowed bike,part --data-dir shop_data --db shop
wmv catalog field PRODUCTS PRICE --pos 3 --type 'number(2)' --data-dir shop_data --db shop
wmv catalog field PRODUCTS COLOURS --pos 4 --type text --shape multi --data-dir shop_data --db shop
```

```output
{"file":"PRODUCTS","field":"NAME","id":1,"pos":1,"catalog_version":10,"affected_programs":[]}
{"file":"PRODUCTS","field":"KIND","id":2,"pos":2,"catalog_version":11,"affected_programs":[]}
{"file":"PRODUCTS","field":"PRICE","id":3,"pos":3,"catalog_version":12,"affected_programs":[]}
{"file":"PRODUCTS","field":"COLOURS","id":4,"pos":4,"catalog_version":13,"affected_programs":[]}
```

The quotes round `number(2)` stop the shell from reading the brackets. `number(2)` means money: exactly two decimals.

**Try it.** Try to define a field called `ORDER.DATE` in `ORDERS` and read the message. Then say in one sentence why the shop's
field is called `ORDER_DATE`.

## 4.5 References: fields that point at other files

An order has a customer. The order stores the customer's id in a field, and that field is a **reference**. You declare it once,
and from then on a query can follow it. A reference has **two names**, and both are required: the forward name (the field in the
order, `CUSTOMER`) and the reverse name (what a customer calls its orders, `ORDERS_PLACED`).

The order also has lines. Each line has a product, a quantity and a unit price, so the three fields form a group, `LINES`, and
the product is a reference to `PRODUCTS` with many values (`--shape multi`):

```wmv-run
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS_PLACED --pos 1 --data-dir shop_data --db shop
wmv catalog field ORDERS ORDER_DATE --pos 2 --type date --data-dir shop_data --db shop
wmv catalog field ORDERS STATUS --pos 3 --type text --allowed OPEN,PAID,VOID --data-dir shop_data --db shop
wmv catalog ref ORDERS PRODUCT PRODUCTS --reverse SOLD_IN --pos 4 --shape multi --group LINES --data-dir shop_data --db shop
wmv catalog field ORDERS QTY --pos 5 --type integer --shape multi --group LINES --data-dir shop_data --db shop
wmv catalog field ORDERS UNIT_PRICE --pos 6 --type 'number(2)' --shape multi --group LINES --data-dir shop_data --db shop
wmv catalog field ORDERS AMOUNT --pos 7 --type 'number(2)' --data-dir shop_data --db shop
```

```output
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":14,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":2,"pos":2,"catalog_version":15,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":3,"pos":3,"catalog_version":16,"affected_programs":[]}
{"file":"ORDERS","field":"PRODUCT","id":4,"pos":4,"catalog_version":17,"affected_programs":[]}
{"file":"ORDERS","field":"QTY","id":5,"pos":5,"catalog_version":18,"affected_programs":[]}
{"file":"ORDERS","field":"UNIT_PRICE","id":6,"pos":6,"catalog_version":19,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":7,"pos":7,"catalog_version":20,"affected_programs":[]}
```

(`AMOUNT` is the total, stored in the order. Chapter 12 shows how a formula can work it out from the lines instead.)

A query follows a reference with the dot, and there is no join to write. `CUSTOMER.NAME` is the name of the customer of the order.
A column of a group is written with the group's name in front: `LINES.PRODUCT` is the product of each line, and
`LINES.PRODUCT.NAME` is the names of those products:

```wmv-run
wmv query run 'LIST ORDERS CUSTOMER.NAME LINES.PRODUCT.NAME LINES.QTY' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS CUSTOMER.NAME AMOUNT' --data-dir shop_data --db shop
```

```output
ID    Name          NAME               QTY
----  ------------  ----------------  ----
O1    Zürich Bikes  Roadster, Helmet  1, 1
O2    Zürich Bikes  Chain                3
O3    Blue Fox      Gravel Pro, Lock  1, 1
O4    zed cycles    Helmet               2
O5    Blue Fox      Chain, Lock       2, 1
5 record(s) listed
ID    Name          AMOUNT
----  ------------  ------
O1    Zürich Bikes  489.89
O2    Zürich Bikes   37.50
O3    Blue Fox      823.00
O4    zed cycles     79.80
O5    Blue Fox       49.00
5 record(s) listed
```

(The two name columns have different headings because the heading of the customers' name was set to `Name` in section 4.1, and the
products' name has the default.) The reverse name works the other way, from a customer to its orders:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME ORDERS_PLACED' --data-dir shop_data --db shop
```

```output
ID     Name          ORDERS_PLACED
-----  ------------  -------------
C1001  Zürich Bikes  O1, O2
C1002  Acme Tools
C1003  Blue Fox      O3, O5
C1004  Édith Vélos
C1005  zed cycles    O4
5 record(s) listed
```

Chapter 5 uses both directions. A reference to a file does not make the target record exist: until you ask for checking
(section 4.6), a reference may point at an id that is not there.

**Try it.** Run `wmv catalog show CUSTOMERS --data-dir shop_data --db shop` and find the `reverse_relationships`: the catalog lists the
reverse name of `ORDERS_PLACED` there, with the file and field it comes from.

## 4.6 Checked fields and Invalid values

A value that does not fit its field's type is **invalid**. Invalid is a third state beside "a value" and "empty". WebMV stores an
invalid value anyway, because it does not reject data until you ask, and a query can find it. This is how a shop with untidy old
data can start on the first day.

First, a check of the clean data finds nothing wrong:

```wmv-run
wmv catalog check ORDERS --data-dir shop_data --db shop
wmv catalog check CUSTOMERS --data-dir shop_data --db shop
```

```output
catalog check ORDERS: 5 record(s), 0 violation(s)
catalog check CUSTOMERS: 5 record(s), 0 violation(s)
```

Now a program writes a customer with a date written the way an American writes it, and a phone kind that is not on the allowed
list:

```wmv-basic file=ch04_bad_values.bas
// Chapter 4, section 4.6: A record with values that do not fit
rec = 'Dot Matrix Cycles':fm:'CA':fm:'11/12/26':fm:'555-0199':fm:'office'
write rec to customers, 'C1099'
print 'written C1099'
end
```

```wmv-run
wmv basic run programs/ch04_bad_values.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
written C1099
invalid values: 0 read, 0 made, 1 written
```

The write was accepted, and the program said that it wrote one invalid value. `wmv catalog check` counts them, and the exit
status is 1 when anything is wrong, so a script can test it:

```wmv-run
wmv catalog check CUSTOMERS --data-dir shop_data --db shop
```

```output exit=1
catalog check CUSTOMERS: 6 record(s), 2 violation(s)
  PHONE_KIND: 1 allowed
  SINCE: 1 invalid
  e.g. CUSTOMERS C1099: SINCE holds '11/12/26', which is not a valid date
  e.g. CUSTOMERS C1099: PHONE_KIND holds 'office', which is not one of shop, mobile, workshop
```

A query finds them with `IS INVALID`, and shows the value as it was written:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME SINCE WHERE SINCE IS INVALID' --data-dir shop_data --db shop
```

```output
ID     Name               SINCE
-----  -----------------  --------
C1099  Dot Matrix Cycles  11/12/26
1 record(s) listed
```

To make WebMV refuse bad values, mark the field **checked**. A field can be checked only when it has no violations now:

```wmv-run
wmv catalog checked CUSTOMERS SINCE on --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: CUSTOMERS SINCE cannot be checked yet: 1 violation(s), e.g. CUSTOMERS C1099: SINCE holds '11/12/26', which is not a valid date
```

Mend the record, check again, and turn checking on for the two fields. A program does the mending: it writes the date as digits
and the kind from the allowed list.

Once a file is described, a program reads and writes its fields **by name**: `rec.SINCE`, not `rec<3>`. The names are the catalog's,
and a program that uses a position on a described file is refused before it runs, with an error that names the field to write
(for example, "`rec<3>` reads SINCE by position ... write `rec.SINCE`"). The error is a help, not a trap: the name says more than
the number. A file with no description, such as `TRIAL`, stays positional. (A program that builds a whole record from a list of
values, as the one above did, is still allowed.) `PHONE_KIND` is a field with many values, so it is assigned a **list** in square
brackets, `['shop']`, and `join` makes one text of it.

```wmv-basic file=ch04_fix_values.bas
// Chapter 4, section 4.6: Mend the record, then check it
if not has(customers, 'C1099') then
   stop 'no C1099'
end if
rec = read(customers, 'C1099')
rec.SINCE = '20260512'
rec.PHONE_KIND = ['shop']
write rec
print 'mended C1099: since ':format(rec.SINCE, 'date.iso'):', phone kind ':join(rec.PHONE_KIND, ', ')
end
```

```wmv-run
wmv basic run programs/ch04_fix_values.bas --db shop --data-dir shop_data --key-file shop_data/system.master
wmv catalog check CUSTOMERS --data-dir shop_data --db shop
wmv catalog checked CUSTOMERS SINCE on --data-dir shop_data --db shop
wmv catalog checked CUSTOMERS PHONE_KIND on --data-dir shop_data --db shop
wmv catalog checked ORDERS CUSTOMER on --data-dir shop_data --db shop
```

```output
mended C1099: since 2026-05-12, phone kind shop
catalog check CUSTOMERS: 6 record(s), 0 violation(s)
{"file":"CUSTOMERS","field":"SINCE","checked":true,"catalog_version":21,"affected_programs":[]}
{"file":"CUSTOMERS","field":"PHONE_KIND","checked":true,"catalog_version":22,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","checked":true,"catalog_version":23,"affected_programs":[]}
```

From now on a write that would put a bad value in a checked field is **refused** when it is committed, and the message says which
record and which field:

```wmv-basic file=ch04_refused.bas
// Chapter 4, section 4.6: A checked field refuses a bad value
if not has(customers, 'C1099') then
   stop 'no C1099'
end if
rec = read(customers, 'C1099')
rec.PHONE_KIND = ['office']
write rec
print 'this line is not reached'
end
```

```wmv-run
wmv basic run programs/ch04_refused.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output exit=1
record.invalid: A trigger refused the change: CUSTOMERS C1099: PHONE_KIND holds 'office', which is not one of shop, mobile, workshop at line 7 of ch04_refused
  called from ch04_refused line 7
```

The error code is `record.invalid`: the value does not fit a checked field, and `err.field` names the field (chapter 7 shows
how a program catches it).

A **checked reference** is checked too: an order must name a customer who exists.

```wmv-basic file=ch04_bad_order.bas
// Chapter 4, section 4.6: A checked reference refuses a customer that does not exist
rec = 'C9999':fm:'20261101':fm:'OPEN':fm:'P201':fm:'1':fm:'12.50':fm:'12.50'
write rec to orders, 'O9'
print 'this line is not reached'
end
```

```wmv-run
wmv basic run programs/ch04_bad_order.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output exit=1
record.invalid: A trigger refused the change: ORDERS O9: CUSTOMER refers to 'C9999', which is not in CUSTOMERS at line 3 of ch04_bad_order
  called from ch04_bad_order line 3
```

(A checked reference also protects the other end: a customer that has orders cannot be deleted, and there is no cascade.) The
checks are type, `required`, `unique`, `allowed`, a pattern with `--regex`, and that a reference points at a record that exists.

**Try it.** Run `wmv catalog check PRODUCTS --data-dir shop_data --db shop`, and decide which other field of the shop you would turn
checking on for next, and why.

## 4.7 Encrypted fields

Some data should not be readable by everyone who can read the file it is in: a tax number, a medical note. A field can be
**encrypted**, with `--encrypted`, and then its values are kept sealed. This section is short; chapter 16 says who may see them and
how the keys are kept.

```wmv-run
wmv catalog field CUSTOMERS TAX_ID --pos 6 --type text --encrypted --data-dir shop_data --db shop
```

```output
{"file":"CUSTOMERS","field":"TAX_ID","id":6,"pos":6,"catalog_version":24,"affected_programs":[]}
```

A value is put into an encrypted field **through the API, by a person who is allowed to decrypt that field**. The command line holds
no key for a field, so it cannot write one. The block below gives the person `dev` of chapter 3 the right to decrypt `TAX_ID`, makes
a token that may read and update, starts the server, reads the record to get its ETag, changes the field, reads it back, and stops
the server (section 3.4 explains the server and the token; chapter 16 explains the right):

```wmv-run
wmv user grant dev --db shop --decrypt CUSTOMERS=TAX_ID --data-dir shop_data
TOKEN=$(wmv token create --user dev --db shop --role developer --scopes read,update --days 1 --data-dir shop_data 2>/dev/null)
wmv serve --data-dir shop_data --socket s.sock > serve.log 2>&1 &
SERVER=$!
sleep 2
ETAG=$(curl -s --unix-socket s.sock -H "Authorization: Bearer $TOKEN" http://x/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -r .etag)
curl -s --unix-socket s.sock -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -H "If-Match: $ETAG" -X PATCH -d '{"fields":{"TAX_ID":"DE-123456789"}}' http://x/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -r .fields.TAX_ID
kill -TERM $SERVER
wait $SERVER
```

```output
dev is developer of shop
DE-123456789
```

Now the command line. A BASIC program run with `wmv basic run` reads an encrypted field as `***`, and it is **refused** when it
tries to set or change one. Nothing is written:

```wmv-basic file=ch04_tax_ids.bas
// Chapter 4, section 4.7: An encrypted field from the command line
rec = read(customers, 'C1001')
print 'read: ':rec.TAX_ID
rec.TAX_ID = 'DE-123456789'
write rec
print 'not reached'
end
```

```wmv-run
wmv basic run programs/ch04_tax_ids.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output exit=1
read: ***
record.encrypted: TAX_ID of CUSTOMERS is an encrypted field and this run holds no key for it: command-line BASIC reads it as *** and cannot set or change it, so nothing was written (change it through the API as a person who may decrypt it) at line 5 of ch04_tax_ids
  called from ch04_tax_ids line 5
```

A person without the right to decrypt sees the same `***` in a listing, and the field **cannot be used to choose records**, because a
search would give the value away:

```wmv-run
wmv query run 'LIST CUSTOMERS NAME TAX_ID WHERE NAME = "Zürich Bikes"' --data-dir shop_data --db shop
```

```output
ID     Name          TAX_ID
-----  ------------  ------
C1001  Zürich Bikes  ***
1 record(s) listed
```

```wmv-run
wmv query run 'LIST CUSTOMERS NAME TAX_ID WHERE TAX_ID IS NOT EMPTY' --data-dir shop_data --db shop
```

```output exit=1
query.encrypted: TAX_ID is encrypted and you may not decrypt it: it cannot select records
  LIST CUSTOMERS NAME TAX_ID WHERE TAX_ID IS NOT EMPTY
                                   ^^^^^^
```

Once a field is encrypted it stays encrypted. Choose the fields before you load real data.

## 4.8 Dates, times and datetimes

People write dates in many ways: `11/12/26` is the 11th of December in one country and the 12th of November in another. WebMV has
three types that remove the doubt.

- A `date` is stored as eight digits, `YYYYMMDD`: `20261123`.
- A `time` is stored as eight digits, `HHMMSSCC`, where `CC` is hundredths of a second: `07050050` is 07:05:00.50.
- A `datetime` is stored as sixteen digits, `YYYYMMDDHHMMSSCC`, and **always in UTC**: `2026112315050000` is 15:05:00 on
  2026-11-23, UTC.

The digits are fixed in width, so they sort the same as text and as numbers; the first eight digits of a datetime are its date; and
comparing two dates is plain comparison. What a person **sees** is the ISO 8601 form: `2026-11-23`, `07:05:00.5` (the fraction only
when it is not zero) and `2026-11-23T15:05:00Z`. The conversion goes both ways: a value can be written in either form.

The shop takes repairs. A repair is booked at a moment (a datetime), the workshop opens at a time of day (a time), and the bike is
due on a day (a date):

```wmv-run
wmv catalog define REPAIRS --description "Bikes in for repair" --data-dir shop_data --db shop
wmv catalog ref REPAIRS CUSTOMER CUSTOMERS --reverse REPAIRS_OF --pos 1 --data-dir shop_data --db shop
wmv catalog field REPAIRS JOB --pos 2 --type text --data-dir shop_data --db shop
wmv catalog field REPAIRS BOOKED --pos 3 --type datetime --data-dir shop_data --db shop
wmv catalog field REPAIRS OPENS --pos 4 --type time --data-dir shop_data --db shop
wmv catalog field REPAIRS DUE --pos 5 --type date --data-dir shop_data --db shop
```

```output
{"file":"REPAIRS","keyspace":44,"catalog_version":25,"affected_programs":[]}
{"file":"REPAIRS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":26,"affected_programs":[]}
{"file":"REPAIRS","field":"JOB","id":2,"pos":2,"catalog_version":27,"affected_programs":[]}
{"file":"REPAIRS","field":"BOOKED","id":3,"pos":3,"catalog_version":28,"affected_programs":[]}
{"file":"REPAIRS","field":"OPENS","id":4,"pos":4,"catalog_version":29,"affected_programs":[]}
{"file":"REPAIRS","field":"DUE","id":5,"pos":5,"catalog_version":30,"affected_programs":[]}
```

The program writes the three values in their ISO forms, and prints what it reads back, which is the stored form:

```wmv-basic file=ch04_repair.bas
// Chapter 4, section 4.8: A repair, with a date, a time and a datetime
rec = new(repairs)
rec.CUSTOMER = 'C1002'
rec.JOB = 'Replace the rear wheel'
rec.BOOKED = '2026-11-23T15:05:00Z'
rec.OPENS = '07:05:00.5'
rec.DUE = '2026-11-27'
write rec to 'R1'
if not has(repairs, 'R1') then
   stop 'no R1'
end if
back = read(repairs, 'R1')
print 'booked:  ':back.BOOKED
print 'opens:   ':back.OPENS
print 'due:     ':back.DUE
end
```

```wmv-run
wmv basic run programs/ch04_repair.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
booked:  2026112315050000
opens:   07050050
due:     20261127
```

A listing shows the ISO form, and `--view raw` shows the stored digits:

```wmv-run
wmv query run 'LIST REPAIRS BOOKED OPENS DUE' --data-dir shop_data --db shop
wmv query run 'LIST REPAIRS BOOKED OPENS DUE' --view raw --data-dir shop_data --db shop
```

```output
ID    BOOKED                OPENS       DUE
----  --------------------  ----------  ----------
R1    2026-11-23T15:05:00Z  07:05:00.5  2026-11-27
1 record(s) listed
ID    BOOKED            OPENS     DUE
----  ----------------  --------  --------
R1    2026112315050000  07050050  20261127
1 record(s) listed
```

A program sees the stored digits, and uses `format` to show them and `add_days` to do arithmetic. A comparison with text that
names a date works in either form:

```wmv-basic file=ch04_dates.bas
// Chapter 4, section 4.8: Dates as the program sees them
if not has(customers, 'C1001') then
   stop 'no C1001'
end if
rec = read(customers, 'C1001')
since = rec.SINCE
print 'stored:      ':since
print 'shown:       ':format(since, 'date.iso')
print 'long:        ':format(since, 'date.long')
print 'in 30 days:  ':format(add_days(since, 30), 'date.iso')
print 'is it 15 Jan? ':(since = '2026-01-15')
end
```

```wmv-run
wmv basic run programs/ch04_dates.bas --db shop --data-dir shop_data --key-file shop_data/system.master
```

```output
stored:      20260115
shown:       2026-01-15
long:        January 15, 2026
in 30 days:  2026-02-14
is it 15 Jan? 1
```

A date in a query is written in quotes, as ISO text. A date written the old way is refused, and the message suggests what to write:

```wmv-run
wmv query run 'LIST REPAIRS WHERE DUE > 11/12/26' --data-dir shop_data --db shop
```

```output exit=1
query.ambiguous_date: 11/12/26 is not a quoted value: dates and times are written in quotes, as ISO text
  LIST REPAIRS WHERE DUE > 11/12/26
                           ^^^^^^^^
  suggestion: "2026-11-23"
  suggestion: TODAY - 30
```

**The time zone of the database.** A datetime is always UTC, in the database. But "today" means a different day in different
places, so the database has a **time zone** for what a person means by `TODAY` and `NOW` and by periods such as "this month" in a
query. Set it to a name from the system's zone database, to `UTC`, or to an offset such as `+02:00`. The names follow summer time.
It changes how the question is read, never the stored values:

```wmv-run
wmv catalog timezone America/Los_Angeles --data-dir shop_data --db shop
wmv catalog show REPAIRS --data-dir shop_data --db shop --format json | jq -r '.time_zone'
```

```output
{"time_zone":"America/Los_Angeles","catalog_version":31,"affected_programs":[]}
America/Los_Angeles
```

An unknown name is refused, and the message lists the three ways to write one. Setting the zone is a job for an administrator.

**Try it.** Write a second repair, `R2`, with the datetime `2026-11-23T23:30:00Z`. Read back the stored form. What would the same
moment be on the wall clock in Los Angeles?

## 4.9 Formulas (a first look)

A **formula**, or computed field, is a field that a program works out when you ask, from other fields. It takes no position in the
record and stores nothing. This is the second view of the same data that section 4.3 promised. Formulas are being finished, so this
section shows only the first step; chapter 12 teaches them properly.

The shop charges VAT of 20 per cent. A formula named `VAT` gives it for each order from the stored total:

```wmv-run
wmv catalog computed ORDERS VAT --formula 'round(amount * 0.2, 2)' --type 'number(2)' --data-dir shop_data --db shop
wmv query run 'LIST ORDERS AMOUNT VAT' --data-dir shop_data --db shop
```

```output
{"file":"ORDERS","field":"VAT","id":8,"pos":0,"catalog_version":32,"affected_programs":[]}
ID    AMOUNT     VAT
----  ------  ------
O1    489.89   97.98
O2     37.50    7.50
O3    823.00  164.60
O4     79.80   15.96
O5     49.00    9.80
5 record(s) listed
```

The expression is written in BASIC, and it is **compiled when you define it**. A mistake is refused, and a misspelt field is named
with the one you probably meant:

```wmv-run
wmv catalog computed ORDERS BROKEN --formula 'amout * 2' --data-dir shop_data --db shop
```

```output exit=1
wmv catalog: computed field BROKEN of ORDERS does not compile: unknown field: `amout` is not a field of ORDERS (did you mean `AMOUNT`?)
```

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.** Each statement here was checked against the program or its
> reference page.
>
> - **One catalog for the database, not a dictionary for each file.** A field of any file can be queried by name, and a reference
>   is declared once. The `D` item's position is `--pos`; its heading is `--heading`.
> - **There are no `A`, `S` or `C` items and no I-types.** A field has a position and a type; a second view of the same data is
>   a formula. An SD I-type becomes a formula that is marked "needs review" when imported
>   ([importing-from-sd](../importing-from-sd.md)). A second name for one position (an alias) is gone.
> - **No conversion codes.** The type does the work of `D4/` and `MD2`. A date is stored `20260115`, not as a day number, and money
>   is `number(2)`, `12.50`, not `1250`. A program written for the old forms is rewritten by `wmv basic convert`
>   ([basic](../basic.md)); there is no switch that keeps them.
> - **No dots in names.** `ORDER.DATE` is `ORDER_DATE`. The import of an SD dictionary renames each one and lists the renames.
> - **A multivalue association is a group.** The fields share a `--group` name and keep their values in step.
> - **`TRANSLATE` is a reference.** You declare the link once, with a name in each direction, and queries follow it with the dot.
> - **Data can be checked, and bad data is findable.** Old systems accepted any text in any field, silently. WebMV keeps what you
>   write unless the field is `checked`, and `wmv catalog check` and `IS INVALID` find what does not fit.
> - **A field can be encrypted.** The stored value is sealed, and a person without the right sees `***`.
> - **Datetimes are UTC, and the database has a time zone.** What a person means by "today" is the database's zone, never the
>   server's.

## Summary

- The **catalog** is one description for the whole database. It holds fields, references, groups and formulas. It describes, and
  enforces only for the fields you mark `checked`.
- A field has a **position**, one **name** and a **type**. A position has one field. Names are letters, digits and `_`; the dot
  means "a member of", and query keywords cannot be names.
- A reference is a field of type `ref`, declared with a name in each direction. A group is fields that share a `--group`.
- A value that does not fit is **invalid**: stored anyway, counted by `wmv catalog check`, found by `IS INVALID`. A `checked` field
  refuses a bad write.
- An `--encrypted` field is sealed, shows `***` to a person without the right, and cannot select records.
- A `date` is `YYYYMMDD`, a `time` is `HHMMSSCC` and a `datetime` is `YYYYMMDDHHMMSSCC` in UTC. People see ISO. The database has a time
  zone for `TODAY`.
- A formula is a computed field with no position, compiled when you define it.
- The shop's files `CUSTOMERS`, `PRODUCTS`, `ORDERS` and `REPAIRS` are described.

## Exercises

1. In the file `TRIAL`, describe position 1 as the text field `LABEL` and position 2 as the date field `ON_DATE`. Then write a
   record `T2` with `Christmas` and the ISO text `2026-12-25`. What is stored?
2. Which of these names is refused, and what is the reason: `order_total`, `order.total`, `TOTAL`, `WHEN`, `Status2`?
3. A datetime is stored as `2026112315050000`. What date and what time of day does it mean, and in which time zone?
4. Turn on checking for the field `STATUS` of `ORDERS`. What must be true before that is allowed, and what happens afterwards to a
   write of the status `MAYBE`?

Answers: [appendix A](appendix-a-answers.md).

*Next: [chapter 5, asking questions](05-asking-questions.md).*
