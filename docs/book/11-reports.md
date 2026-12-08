Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 11. Reports

**Goal.** By the end of this chapter you can lay out a list of the shop's orders with a heading, groups, subtotals and a grand total;
print one order as an invoice with its lines under it; ask the report a question when it runs; write the same report as a web page,
plain text, a CSV file or a PDF; and know how a report reaches a printer, and why it does not until an administrator says so.

**What you need.** A built `wmv` on your path, and the folder `docs/book/examples_bp/` ([its README](examples_bp/README.md)). The
chapter makes its own small `shop` database in the first section, so nothing from earlier chapters is needed, but it helps to have read
[chapter 5](05-asking-questions.md) (queries) first: a report is made from a query. Every command below is typed in the folder
`examples_bp`. The reference page for this chapter is [reports.md](../reports.md).

## 11.1 The shop and a report you did not design

A **report** is a printed answer. A query ([chapter 5](05-asking-questions.md)) finds the records; a report lays them out on a page,
with a heading, page numbers, groups and totals. You get a first report for nothing: every file that has a description has a
**default report**, one column for each field.

First the shop. Chapters 3 and 4 explain each of these commands; here they are together, so that this chapter stands alone. They make
a database `shop` with two files, `CUSTOMERS` and `ORDERS`. An order holds a reference to its customer and a **group** `LINES` of three
fields, `ITEM`, `QTY` and `PRICE`: the lines of the order are kept inside the order. (The password is made up. A real one is
chosen by the person, never put in a book.)

```wmv-run
wmv db create shop --data-dir data
wmv catalog define CUSTOMERS --data-dir data --db shop
wmv catalog field CUSTOMERS NAME --type text --data-dir data --db shop
wmv catalog field CUSTOMERS REGION --type text --data-dir data --db shop
wmv catalog define ORDERS --data-dir data --db shop
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS_PLACED --data-dir data --db shop
wmv catalog field ORDERS ORDER_DATE --type date --data-dir data --db shop
wmv catalog field ORDERS STATUS --type text --data-dir data --db shop
wmv catalog field ORDERS AMOUNT --type 'number(2)' --data-dir data --db shop
wmv catalog field ORDERS ITEM --type text --shape multi --group LINES --data-dir data --db shop
wmv catalog field ORDERS QTY --type integer --shape multi --group LINES --data-dir data --db shop
wmv catalog field ORDERS PRICE --type 'number(2)' --shape multi --group LINES --data-dir data --db shop
echo 'made-up-password-17' | wmv user add alice --admin --password-stdin --data-dir data
wmv user role alice developer --db shop --data-dir data
```

```output
made master key file data/system.master (a development convenience: keep it apart from the data)
created database shop
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"CUSTOMERS","field":"REGION","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"ORDERS","keyspace":41,"catalog_version":4,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":5,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":2,"pos":2,"catalog_version":6,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":3,"pos":3,"catalog_version":7,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":4,"pos":4,"catalog_version":8,"affected_programs":[]}
{"file":"ORDERS","field":"ITEM","id":5,"pos":5,"catalog_version":9,"affected_programs":[]}
{"file":"ORDERS","field":"QTY","id":6,"pos":6,"catalog_version":10,"affected_programs":[]}
{"file":"ORDERS","field":"PRICE","id":7,"pos":7,"catalog_version":11,"affected_programs":[]}
created user alice with the admin role (the admin password and the second factor are set at the first sign-in)
alice is developer of shop
```

Now the records. This program writes three customers and five orders. A record is written as a list of fields, so an order is its
customer, its date, its status, its amount and then the lines: the items of the order joined by `vm` (the mark between values), then
the quantities, then the prices.

```wmv-basic file=ch11_load_orders.bas
// Chapter 11, section 11.1: Load the shop's customers and orders

write 'Acme Tools':fm:'West' to customers, 'c1'
write 'Blue Fox':fm:'East' to customers, 'c2'
write 'Cyan Co':fm:'West' to customers, 'c3'

// an order: customer, date, status, amount, then the lines (item, quantity, price)
write 'c1':fm:'20260401':fm:'OPEN':fm:'100.00':fm:'Widget':vm:'Gadget':fm:'2':vm:'1':fm:'25.00':vm:'50.00' to orders, 'o1'
write 'c1':fm:'20260409':fm:'PAID':fm:'250.50':fm:'Bolt':vm:'Panel':fm:'10':vm:'3':fm:'1.50':vm:'78.50' to orders, 'o2'
write 'c2':fm:'20260410':fm:'OPEN':fm:'75.25':fm:'Hinge':fm:'1':fm:'75.25' to orders, 'o3'
write 'c2':fm:'20260412':fm:'PAID':fm:'20.00' to orders, 'o4'
write 'c1':fm:'20260502':fm:'OPEN':fm:'10.00':fm:'Glue':fm:'4':fm:'2.50' to orders, 'o5'
print 'loaded 3 customers and 5 orders'
end
```

```wmv-run
wmv basic run programs/ch11_load_orders.bas --db shop --data-dir data --key-file data/system.master
```

```output
loaded 3 customers and 5 orders
```

Order `o4` has no lines, on purpose: a report must cope with it. The dates are written as digits (`20260401`), which is how a date is
stored; a report shows them as people write them.

Now the report you did not design:

```wmv-run
wmv report run --db shop --default CUSTOMERS --as text --width 60 --data-dir data
```

```output
ID                  NAME                REGION
------------------------------------------------------------
c1                  Acme Tools          West
c2                  Blue Fox            East
c3                  Cyan Co             West
3 record(s)
                                                 Page 1 of 1
```

Four things to notice.

- `wmv report run` works on a database, so it needs `--db shop` and, as in chapter 2, `--data-dir data` to say where the data is.
- `--default CUSTOMERS` asks for the generated report of that file. A report you wrote yourself is named without `--default`.
- `--as text --width 60` writes plain text 60 characters wide for a terminal. Other formats come in section 11.7.
- The report has a heading row, a rule, the records, a count and `Page 1 of 1`. Everything else in this chapter is that, made to
  measure.

Like the other commands that open a database, `wmv report` is refused while `wmv serve` has the database open. Stop the server first,
or use the API ([api.md](../api.md#reports)).

**Try it.** Run the default report for `ORDERS` in place of `CUSTOMERS`. It has more columns, so a value that does not fit is wrapped
inside its cell. Make `--width` larger and see what changes.

## 11.2 A report is a file

A report you design is a plain text file: one **JSON** file in the `reports/` folder of a project, named `NAME.report.json`. (JSON is a
way to write lists and named values; you have met it in chapter 1.) Because it is a file you can keep it in git with the programs
(chapter 15), and an AI helper can read and write it.

A report does not hold the question. It names a **saved query**, a file in the project's `queries/` folder, and the report only says how
to lay the answer out. Nobody writes the same question twice, and the report can never show more than that query would show to the same
person.

Here is the saved query of this chapter, `queries/ch11_orders.query.json`. It lists the orders with the name of the customer, in date
order, and it takes one **parameter**, `min`, the smallest amount to include. Chapter 5 explains the query language; this is its tree
form, which a program writes more easily than a sentence.

```json
{
"webmv": 1,
"title": "Orders of at least an amount",
"params": [{"name": "min", "type": "number", "label": "Smallest order"}],
"tree": {
  "verb": "list", "file": "ORDERS",
  "columns": [
    {"expr": {"path": ["CUSTOMER", "NAME"]}, "as": "CUSTOMER"},
    {"expr": {"path": ["ORDER_DATE"]}, "as": "DATE"},
    {"expr": {"path": ["STATUS"]}},
    {"expr": {"path": ["AMOUNT"]}},
    {"expr": {"path": ["LINES", "ITEM"]}, "as": "ITEM"},
    {"expr": {"path": ["LINES", "QTY"]}, "as": "QTY"},
    {"expr": {"path": ["LINES", "PRICE"]}, "as": "PRICE"}
  ],
  "where": {"test": {"quant": "any", "expr": {"path": ["AMOUNT"]}, "op": ">=", "value": {"param": "min"}}},
  "sort": [{"expr": {"path": ["ORDER_DATE"]}, "desc": false, "explode": false}]
}
}
```

What the report can use is the **columns** the query gives, by the name the query gives them: `ID` (the record id, always first),
`CUSTOMER`, `DATE`, `STATUS`, `AMOUNT`, and so on. `CUSTOMER.NAME` followed the reference from the order to the customer, and the
query called the result `CUSTOMER`.

A file in a project is checked and stored with `wmv project deploy` (chapter 15). To keep this chapter's project small, make a folder `shop`
and copy into it the files of this chapter:

```wmv-run
mkdir -p shop/queries shop/reports
cp queries/ch11_*.json shop/queries/
cp reports/ch11_*.json shop/reports/
wmv project check shop --db shop --data-dir data
wmv project deploy shop --db shop --promote --data-dir data
```

```output
0 program(s), 5 file(s) checked: 0 error(s), 0 warning(s)
deployed version 1 and made it live (it replaces version 0): 0 programs, 5 files
```

`wmv project check` reads the files of a project, the reports among them, and tells you what is wrong with them, without storing anything (section 11.9).
`wmv project deploy ... --promote` stores the files and makes them the live version; `wmv report run` always runs the live version. The
folder holds two queries and three reports; this section uses one of each.

**Try it.** Open `queries/ch11_orders.query.json` in an editor and find the `"where"` line. Which part of it is the parameter?

## 11.3 A list with groups and totals

Here is the report `reports/ch11_orders_by_customer.report.json`. Read it from the top: it is a list of **bands**, and a band is a row
of things printed at one place on the page.

```json
{
"webmv": 1,
"title": "Orders by customer",
"data": {"query": "ch11_orders"},
"params": [{"name": "min", "type": "number", "default": 0, "label": "Smallest order"}],
"page": {"size": "A4", "orientation": "portrait", "margin": 15},
"report_header": [{"text": "Orders of at least {:min}", "bold": true}],
"page_header": [
  {"text": "{title}", "width": 70, "bold": true}, {"page": true, "align": "right", "width": 30},
  {"text": "Order", "width": 20, "row": 2, "bold": true}, {"text": "Date", "width": 30, "row": 2, "bold": true},
  {"text": "Status", "width": 25, "row": 2, "bold": true}, {"text": "Amount", "width": 25, "row": 2, "bold": true, "align": "right"},
  {"line": true, "row": 3}
],
"breaks": [
  {"field": "CUSTOMER",
   "header": [{"text": "Customer: {CUSTOMER}", "bold": true}],
   "footer": [{"text": "Subtotal {CUSTOMER}", "width": 75}, {"aggregate": {"fn": "sum", "field": "AMOUNT"}, "decimals": 2, "thousands": true, "width": 25, "bold": true}]}
],
"detail": [
  {"field": "ID", "width": 20, "label": "Order"},
  {"field": "DATE", "width": 30, "format": "dd mmm yyyy"},
  {"field": "STATUS", "width": 25},
  {"field": "AMOUNT", "width": 25, "decimals": 2, "thousands": true}
],
"report_footer": [
  {"text": "Grand total", "width": 75, "bold": true},
  {"aggregate": {"fn": "sum", "field": "AMOUNT"}, "decimals": 2, "thousands": true, "width": 25, "bold": true},
  {"text": "{count} orders, the largest {max(AMOUNT)}", "row": 2}
]
}
```

Run it:

```wmv-run
wmv report run --db shop ch11_orders_by_customer --as text --width 78 --data-dir data
```

```output
Orders by customer                                                 Page 1 of 1
Order           Date                   Status                           Amount
------------------------------------------------------------------------------
Orders of at least 0
Customer: Acme Tools
o1              01 Apr 2026            OPEN                             100.00
o2              09 Apr 2026            PAID                             250.50
o5              02 May 2026            OPEN                              10.00
Subtotal Acme Tools                                                     360.50
Customer: Blue Fox
o3              10 Apr 2026            OPEN                              75.25
o4              12 Apr 2026            PAID                              20.00
Subtotal Blue Fox                                                        95.25
Grand total                                                             455.75
5 orders, the largest 250.50
```

The bands, in the order a page shows them:

| Band | Printed | In the example |
|---|---|---|
| `page_header` | at the top of every page | the title, `Page 1 of 1`, the column headings and a rule |
| `report_header` | once, first | `Orders of at least 0` |
| `breaks[n].header` | before each group | `Customer: Acme Tools` |
| `detail` | once for each record | one line for each order |
| `breaks[n].footer` | after each group | the subtotal |
| `report_footer` | once, last | the grand total |

Notice what the report does for you.

- **A break** is a group of records with the same value in one column. `"field": "CUSTOMER"` makes a group for each customer. The records
  are put in the order of the break column first, and the query's own order (here, by date) keeps them in order inside a group.
- **An aggregate** such as `sum` is worked out over everything the band covers: the whole answer in the report footer, the group in a
  break footer. It is never the total of what fits on one page, and it is exact: money is added as decimals.
- **Text with braces** puts a value in the text. `{CUSTOMER}` is the column, `{:min}` is the parameter, `{title}` the report's title,
  `{count}` the number of records the band covers.
- **`width`** is a percent of the line. A row's widths may not add up to more than 100.
- **How a value is shown** is said in words, never in a picture of the result. `"decimals": 2, "thousands": true` is a number with two
  decimals and thousands marks; `"format": "dd mmm yyyy"` is a date such as `09 Apr 2026`. These are the same options and the same
  named formats as the BASIC function `format` ([chapter 6](06-basic-from-the-beginning.md)): `decimals`, `thousands`, `negative`,
  `currency`, `fill` (with `chars`, the width in characters) and the names `money`, `number`, `percent`, `date.short`, `date.long`,
  `date.iso`, `time.short` and the rest. The formats are English only for now, and they apply to what is shown, never to what is
  stored. A picture such as `#,##0.00` is refused when the report is checked, and the message says what to write instead (section 11.9).
- **`row`** puts an element on a second or third row of the same band.

A band with no `detail` is a **summary** report: only the headers and footers print. That is the first exercise.

**Try it.** In `shop/reports/ch11_orders_by_customer.report.json`, change `"Subtotal {CUSTOMER}"` to `"Total for {CUSTOMER}"`. Deploy
again with the same `wmv project deploy` command and run the report again. (The deploy makes version 2; the report you run is always the live
version.)

## 11.4 Asking the report a question

The report has a **parameter**, `min`, declared in its `params` list with a type (`number`), a label and a default (`0`). The person who
runs the report gives a value with `--param`:

```wmv-run
wmv report run --db shop ch11_orders_by_customer --param min=100 --as text --width 78 --data-dir data
```

```output
Orders by customer                                                 Page 1 of 1
Order           Date                   Status                           Amount
------------------------------------------------------------------------------
Orders of at least 100
Customer: Acme Tools
o1              01 Apr 2026            OPEN                             100.00
o2              09 Apr 2026            PAID                             250.50
Subtotal Acme Tools                                                     350.50
Grand total                                                             350.50
2 orders, the largest 250.50
```

The query gave only the orders of 100 or more, so every total followed. Blue Fox has no order that large, so its group is gone.

A parameter is **typed**. A value of the wrong kind is refused in words before the query runs, and so is a name the report does not
have:

```wmv-run
wmv report run --db shop ch11_orders_by_customer --param min=lots --data-dir data
```

```output exit=1
wmv report: parameter min: "lots" is not a number
```

```wmv-run
wmv report run --db shop ch11_orders_by_customer --param nope=1 --data-dir data
```

```output exit=1
wmv report: the report has no parameter nope (its parameters: min)
```

This matters for safety. A parameter's value is never put into the text of the query, so nothing a person types can change what the
query does. A report that lists a customer's orders for a customer name typed by someone is as safe as one with a fixed condition.

**Try it.** Run the report with `--param min=75.25`. Which orders are left, and what is the grand total?

## 11.5 An invoice: the lines of an order

An invoice shows one order: who it is for, then each line, then what is owed. The lines are a **group** inside the order, so the report
uses a **nested** band: it names the group (`LINES`) and prints that band once for each line, under the record. There is no join to write,
because the lines are already stored in the order.

The query that feeds it, `queries/ch11_one_order.query.json`, takes the order number as a text parameter and tests the record id
(`"id": true`):

```json
{
"webmv": 1,
"title": "One order with its customer and lines",
"params": [{"name": "order", "type": "text", "label": "Order number"}],
"tree": {
  "verb": "list", "file": "ORDERS",
  "columns": [
    {"expr": {"path": ["CUSTOMER", "NAME"]}, "as": "CUSTOMER"},
    {"expr": {"path": ["CUSTOMER", "REGION"]}, "as": "REGION"},
    {"expr": {"path": ["ORDER_DATE"]}, "as": "DATE"},
    {"expr": {"path": ["STATUS"]}},
    {"expr": {"path": ["LINES", "ITEM"]}, "as": "ITEM"},
    {"expr": {"path": ["LINES", "QTY"]}, "as": "QTY"},
    {"expr": {"path": ["LINES", "PRICE"]}, "as": "PRICE"}
  ],
  "where": {"test": {"quant": "any", "expr": {"id": true}, "op": "=", "value": {"param": "order"}}}
}
}
```

And the report, `reports/ch11_invoice.report.json`:

```json
{
"webmv": 1,
"title": "Invoice",
"data": {"query": "ch11_one_order"},
"params": [{"name": "order", "type": "text", "required": true, "label": "Order number"}],
"page": {"size": "A4", "orientation": "portrait", "margin": 20},
"computed": [{"name": "LINE_TOTAL", "expr": "QTY * PRICE", "decimals": 2}],
"page_header": [
  {"text": "Zurich Bikes - invoice {:order}", "width": 70, "bold": true}, {"page": true, "align": "right", "width": 30}
],
"detail": [
  {"text": "Customer", "width": 20, "bold": true}, {"field": "CUSTOMER", "width": 50}, {"field": "DATE", "width": 30, "format": "dd mmm yyyy"},
  {"text": "Item", "width": 40, "row": 2, "bold": true}, {"text": "Qty", "width": 15, "row": 2, "bold": true, "align": "right"},
  {"text": "Price", "width": 20, "row": 2, "bold": true, "align": "right"}, {"text": "Total", "width": 25, "row": 2, "bold": true, "align": "right"},
  {"line": true, "row": 3}
],
"nested": [
  {"group": "LINES",
   "detail": [
     {"field": "ITEM", "width": 40}, {"field": "QTY", "width": 15},
     {"field": "PRICE", "width": 20, "decimals": 2, "thousands": true}, {"field": "LINE_TOTAL", "width": 25, "decimals": 2, "thousands": true}
   ],
   "footer": [{"text": "Amount due", "width": 75, "bold": true}, {"aggregate": {"fn": "sum", "field": "LINE_TOTAL"}, "decimals": 2, "thousands": true, "width": 25, "bold": true}]}
],
"page_footer": [{"text": "Thank you for your order.", "italic": true}]
}
```

Three new things.

- **`computed`** adds a column that the query does not have: `LINE_TOTAL` is `QTY * PRICE`. When the columns hold the lines of a group,
  the arithmetic goes line by line, so the result is the list of line totals. The expression is a small arithmetic language
  (numbers, columns, `+ - * /`, brackets, `round`, `abs`); it cannot call a program or reach outside the row.
- **`nested`** names the group. Its `detail` prints once for each line, and its `footer` prints once after the last line, where
  `sum` covers only that order's lines.
- A parameter marked `"required": true`, such as `order` here, has to be given: the report does not guess. Without it the run stops
  and says which one is missing.

```wmv-run
wmv report run --db shop ch11_invoice --param order=o2 --as text --width 60 --data-dir data
```

```output
Zurich Bikes - invoice o2                        Page 1 of 1
Customer    Acme Tools                    09 Apr 2026
Item                        Qty       Price            Total
------------------------------------------------------------
Bolt                         10        1.50            15.00
Panel                         3       78.50           235.50
Amount due                                            250.50
Thank you for your order.
```

The lines are `10 x 1.50` and `3 x 78.50`, so the amount due is `15.00 + 235.50`. It agrees with the `AMOUNT` stored in the order, which is
`250.50`, but the invoice works its figure out from the lines, not from the stored amount.

An order with no lines is not an error. The group is empty, nothing prints under the header, and the total is `0.00`:

```wmv-run
wmv report run --db shop ch11_invoice --param order=o4 --as text --width 60 --data-dir data
```

```output
Zurich Bikes - invoice o4                        Page 1 of 1
Customer    Blue Fox                      12 Apr 2026
Item                        Qty       Price            Total
------------------------------------------------------------
Amount due                                              0.00
Thank you for your order.
```

**Try it.** Print the invoice of order `o1`, which has two lines. Check the amount due against the `AMOUNT` of `o1`.

## 11.6 A missing parameter, and what the query decides

A parameter that is marked `required` and is not given stops the run, and the message says which one:

```wmv-run
wmv report run --db shop ch11_invoice --as text --data-dir data
```

```output exit=1
wmv report: parameter order is required: Order number (--param order=VALUE)
```

Notice where each decision lives. The **query** decides which records and which columns the report can have: it follows the reference
to the customer, it takes the order number from the parameter, and it returns the columns of the lines. The **report** decides only how
those columns are laid out. A report cannot use a column the query does not return, and `wmv project check` says so before the report
goes live (section 11.9). If you want the customer's region on the invoice, you add it to the query first; the query of this chapter
already returns it as `REGION`.

**Try it.** In a copy of the invoice, change the `CUSTOMER` element of the `detail` band to `"width": 30` and add
`{"field": "REGION", "width": 20}` after it, so that the first row adds up to 100. Run `wmv project check` on it. Then make the row add
up to more than 100 and read what it says.

## 11.7 One report, four outputs

`--as` chooses how the laid-out report is written. There are four.

**Text** is what you have seen: fixed-width lines for a terminal, with `--width N` columns.

**CSV** is the **data** of the report for a program to read. The detail columns are the columns of the file, one row for each record or,
with a nested band, one row for each line. Headings, groups and totals are layout, so they are not in it, and display formats are not
applied. A date is written as ISO 8601 (`2026-04-09`), as the API shows it, so a spreadsheet reads it as a date:

```wmv-run
wmv report run --db shop ch11_invoice --param order=o2 --as csv --data-dir data
```

```output
CUSTOMER,DATE,ITEM,QTY,PRICE,LINE_TOTAL
Acme Tools,2026-04-09,Bolt,10,1.50,15.00
Acme Tools,2026-04-09,Panel,3,78.50,235.50
```

An order with two lines gives two rows, with the order's own columns repeated. An order with no lines gives one row with the line
columns empty, so it does not vanish from the file:

```wmv-run
wmv report run --db shop ch11_invoice --param order=o4 --as csv --data-dir data
```

```output
CUSTOMER,DATE,ITEM,QTY,PRICE,LINE_TOTAL
Blue Fox,2026-04-12,,,,
```

**HTML** is one web page with no script and no other file, for the screen and for the browser's print box. It needs `--out`, or it
goes to the screen. The page keeps the report's paper size and puts a value in as text, so a value that looks like markup is shown as
the characters it is made of and never runs:

```wmv-run
wmv report run --db shop ch11_invoice --param order=o2 --as html --out invoice.html --data-dir data
grep -o 'Acme Tools' invoice.html
grep -c '<script' invoice.html || true
```

```output
wrote invoice.html (1 record(s), 2524 bytes)
Acme Tools
0
```

**PDF** is made by the server itself and looks the same everywhere. A PDF is not text for a terminal, so `--out` is required:

```wmv-run
wmv report run --db shop ch11_invoice --param order=o2 --as pdf --data-dir data
```

```output exit=1
wmv report: --as pdf needs --out FILE (a PDF is not text for a terminal)
```

```wmv-run
wmv report run --db shop ch11_invoice --param order=o2 --as pdf --out invoice.pdf --data-dir data
pdfinfo invoice.pdf | grep -E 'Title|Pages|Page size'
pdftotext -layout invoice.pdf - | tr -d '\f'
```

```output
wrote invoice.pdf (1 record(s), 1 page(s), 22668 bytes)
Title:           Invoice
Pages:           1
Page size:       595.28 x 841.89 pts (A4)
Zurich Bikes - invoice o2                               Page 1 of 1
Customer              Acme Tools          09 Apr 2026
Item                               Qty   Price               Total

Bolt                                10    1.50               15.00
Panel                                3   78.50              235.50
Amount due                                                  250.50




Thank you for your order.
```

(`pdfinfo` and `pdftotext` are in the package `poppler-utils`. If you do not have them, open `invoice.pdf` in any PDF viewer.)

The page numbers in a PDF are real: the total is known because the whole report is laid out before the file is written. The paper is the
`page` of the report (`A3`, `A4`, `A5`, `Letter` or `Legal`; portrait or landscape). The fonts are the ones installed on the machine,
Noto Sans if you have it; nothing is downloaded. The same report with the same fonts gives the same file, byte for byte. The file is
compressed (the page contents and the embedded fonts are **deflated**), so a one-page invoice is about 22 kilobytes.

The same PDF is what the web gives. A program or a browser asks for it with `"format": "pdf"` on the report's run route
(`POST /api/v1/dbs/shop/reports/ch11_invoice/run`, or through an app's menu), and gets `application/pdf` shown inline, under the same rights, row
scope and masking as every other format ([api.md](../api.md#reports)). In the web console a report that an app lists opens a page
that runs it as PDF and shows the pages, with **Print** (the browser's print box, for your own printer), **Print on a server printer**
(section 11.8) and **Download**: what you see is the file that prints.

**Try it.** Write the grand-total report as CSV with `--param min=50`. Which orders does the file hold, and does it hold a total?

## 11.8 Printing

To print on paper, the report goes to the print system of the machine. On a Linux machine that is nearly always **CUPS**. CUPS is a
program that is already running on the machine: you give it a document, it knows the printers that are connected, and it sends the
document to the one you name. WebMV has no printer drivers. It makes the PDF, hands it to CUPS and asks CUPS how the job is going.

Two rules keep this safe.

1. **Only the CUPS on the same machine.** WebMV talks to CUPS on the loopback address (`127.0.0.1`, `::1` or `localhost`). Any other
   address is refused before a connection is made:

   ```wmv-run
   wmv report print --db shop ch11_invoice --param order=o2 --printer office --cups 192.168.1.20 --data-dir data
   ```

   ```output exit=1
   wmv report: printing reaches CUPS on the loopback only (127.0.0.1, ::1 or localhost), not "192.168.1.20"
   ```

2. **Printing is off until an administrator names a printer.** A database has a list of the printers it may use, and the list is empty
   as delivered. With no printer named, nothing prints, and the refusal says what to do:

   ```wmv-run
   wmv report printers --db shop --data-dir data
   ```

   ```output
   shop has no printer: printing is off (name one with --add QUEUE --name TEXT)
   ```

   ```wmv-run
   wmv report print --db shop ch11_invoice --param order=o2 --printer office --data-dir data
   ```

   ```output exit=1
   wmv report: printing is off for shop: no printer is named for it (an administrator names one with `wmv report printers --db shop --add QUEUE --name TEXT`)
   ```

**Naming a printer** is an administrator's decision, and only the administrator of the machine can make it (it is changed on the
machine, not through a report or an app). A printer has two names: the **queue** name CUPS knows (`Office_Laser`) and a **display name**
people use (`office`). The command writes the setting and prints the list; it does not connect to any printer:

```wmv-run
wmv report printers --db shop --add Office_Laser --name office --data-dir data
```

```output
shop may now print reports on office (queue Office_Laser)
printers of shop:
  office	queue Office_Laser
```

A name that is not on the list is refused, whatever CUPS has:

```wmv-run
wmv report print --db shop ch11_invoice --param order=o2 --printer front --data-dir data
```

```output exit=1
wmv report: shop has no printer front (its printers: office)
```

This book does not print to a real printer, so what follows is the command and what it does, not a run. With a printer on the list:

```
wmv report print --db shop ch11_invoice --param order=o2 --printer office --copies 2 --duplex --wait 5 --data-dir data
wmv report status --db shop --printer office 41 --data-dir data
```

`wmv report print` works the report out as `run` does (it takes the same `--param`), makes the PDF, asks the queue what it can do, and
**refuses before it sends anything** when the request does not fit: the queue is not accepting jobs, it does not take PDF, it cannot
make that many `--copies`, or `--duplex` (both sides of the paper) is asked and the printer has no such mode. Then it sends the job and
shows its **state**: `queued`, `printing`, `done` or `failed`, with the printer's own reason after a colon. `--wait SECONDS` follows the
job for up to that long. `wmv report status` asks again later, with the job number `print` gave. The command ends with status 1 when
the job failed or anything was refused, so a script can tell.

Every print is written to the audit trail: who printed, which report, the printer, the pages, the copies and the job number. Never the
content.

The command line is not the only way in. Over the API, `POST /api/v1/dbs/shop/reports/ch11_invoice/print` (and the same route under an app, for
a person who may only use the app) takes `{"printer": "office", "copies": 2, "duplex": true, "params": {"order": "o2"}}`, runs the
report as the person who asks and sends its PDF to the same printer list; an administrator in admin mode keeps that list with
`PUT /api/v1/dbs/shop/admin/printers`. The console's report page has the same **Print on a server printer** box once a printer is named, and
shows the job's state. What is **not built yet**: printing from a scheduled job or from BASIC, and cancelling a job. A real CUPS and a
real printer have not been tried with WebMV; the printing code was tried against a pretend CUPS only.

**Try it.** Run `wmv report printers --db shop --remove Office_Laser --data-dir data`, then the list command again. Printing is off
again.

## 11.9 A mistake is caught before it runs

A report is checked when it is deployed, against the catalog and the project, and every mistake says where it is and what to write
instead. Nothing is stored while there is a mistake. This report, `examples_bp_errors/reports/ch11_typo.report.json`, spells a column
wrongly, gives a date the options of a number, and writes a number's format as a picture (`#,##0.00`), which a report never takes:

```json
{
"webmv": 1,
"title": "Orders with a mistake",
"data": {"query": "ch11_orders"},
"breaks": [{"field": "CUSTOMER", "footer": [{"aggregate": {"fn": "sum", "field": "AMOUNT"}}]}],
"detail": [{"field": "AMOUNTT", "decimals": 2}, {"field": "DATE", "decimals": 2}, {"field": "AMOUNT", "format": "#,##0.00"}]
}
```

```wmv-run
mkdir -p bad/queries bad/reports
cp queries/ch11_orders.query.json bad/queries/
cp examples_bp_errors/reports/ch11_typo.report.json bad/reports/
wmv project check bad --db shop --data-dir data
```

```output exit=1
error[report.unknown_column]: the data has no column AMOUNTT
 --> reports/ch11_typo.report.json:6:22
help: did you mean AMOUNT?
error[report.format]: decimals, thousands, currency and negative are for numbers, and date.short writes a date (the type is date)
 --> reports/ch11_typo.report.json:6:79
error[report.mask_string]: "#,##0.00" is a mask string, and a report takes no mask: write named options (decimals, thousands, negative, currency, fill, chars, align) or a named format (date.short, date.long, date.iso, time.short, time.iso, datetime.short, datetime.iso, money, number, percent, upper, lower), or a date pattern such as "dd mmm yyyy"
 --> reports/ch11_typo.report.json:6:113
help: write "decimals": 2, "thousands": true instead
0 program(s), 2 file(s) checked: 3 error(s), 0 warning(s)
```

The third message is the one to remember: a report never takes a picture of the result. It names the options that say the same thing,
and the `help:` line is the rewrite of your mask, ready to paste in its place.

The same checks run at deploy time, so a wrong report never goes live. Common mistakes: a column the query does not return, a group that
the file does not have, `sum` over a text column, a format that does not fit the column's type, a mask string, and a brace in a text that
is not closed (write `{{` for a brace you want to see).

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.**
>
> - **A report is a file that names a saved query, not a sentence with options.** The old way is one long `LIST ... BREAK ON ... TOTAL
>   ... HEADING ...` sentence, or a program that prints. Here the question (a saved query) and the layout (a `NAME.report.json` file) are two
>   files, so a question can have several layouts, and the layout can be checked when it is deployed, not when somebody runs it.
> - **A group of values is printed as lines with `nested`, not by breaking the values apart.** The lines of an order stay inside the
>   order. A nested band names the group and prints once for each line; its total covers that order's lines. Nobody has to explode
>   multivalues or write a second file of lines.
> - **Totals are exact decimals over everything the band covers.** A subtotal is the sum of its group, a grand total the sum of all,
>   never of what fits on one page, and money is not rounded on the way.
> - **A report runs as the person who runs it.** It can never show more than the same query would. A field the person may not read in
>   clear shows `***`, in a total as well, and a read of a sensitive file is audited. A report does not run with the rights of whoever
>   wrote it.
> - **No spooler, no hold file, no `SP-ASSIGN`.** Printing is a PDF handed to the machine's own CUPS over IPP on the loopback, to a
>   printer an administrator has named; the default is no printer at all, so a report cannot print to a place nobody chose. WebMV never
>   runs a shell command to print.
> - **A value is never put in the query's text.** A parameter is typed and checked before the query runs, so what a person types into a
>   report's question cannot change the question.

## Summary

- A report lays out the answer of a **saved query**: headings, breaks, details, totals and page numbers.
- Every described file has a **default report** (`wmv report run --default FILE`).
- A report is a JSON file `NAME.report.json` in `reports/`. Its parts are **bands**: page header, report header, break header and footer, detail,
  nested detail, report footer, page footer.
- A **break** makes a group of records with the same value; an **aggregate** (`sum`, `count`, `mean`, `min`, `max`, `running`) works over
  the whole group or report, exactly.
- **Parameters** are typed and are never part of the query's text.
- A group of a record, such as the lines of an order, is printed under it with a **nested** band; `computed` makes a column such as a
  line total.
- One report gives text, CSV, HTML and PDF. The PDF is deflated, always the same bytes for the same data, and is also served over HTTP and
  shown in the console with Print, Print on a server printer and Download. Printing goes to the local CUPS, only for a printer an
  administrator named, and is audited.
- A value is shown with **named options and named formats** (`decimals`, `thousands`, `money`, `dd mmm yyyy`), never a mask string.
- A report is **checked** at deploy time, and a mistake is said in words.

## Exercises

Answers are in [appendix A](appendix-a-answers.md#chapter-11).

1. Run the report `ch11_orders_by_customer` for orders of at least 75, as text 78 columns wide. What is the grand total, and how many
   orders does the last line count?
2. The file `reports/ch11_ex_by_status.report.json` is a **summary** report: it has no detail band. Run it and say which part of the
   file makes it print one line for each status.
3. Write the invoice of order `o1` as CSV. How many data rows are there, and why?
4. Does the invoice show an order that has no lines? Run it for `o4` as text and as CSV, and say what each shows.
