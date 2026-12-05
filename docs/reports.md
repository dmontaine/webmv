Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Reports

A report is a printed answer: a list of records with headings, groups that break on a value, subtotals and a grand total, the lines of
an order under the order, page numbers. This page is for the people who write reports and those who run them. It covers **stages 1 and 2**
of the report writer: the `report/1` file, the list report with breaks and totals, the generated default report, four outputs -
a web page that prints well (HTML), plain text for a terminal, CSV, and a **PDF made on the server** - and **printing** a report on a
printer of the machine through CUPS, over HTTP and from the console (preview, print, print on a server printer, download). Invoices and letters, labels, the visual designer and mailing a report at night are later stages
([what is not built](#not-built-yet)).

A **query** ([queries.md](queries.md), [query-tree.md](query-tree.md)) asks the database a question; a report **lays the answer out**.
A report's data is a saved query of the project or a query tree, so nobody writes a query twice, and it runs with the rights of whoever
runs it: it can never show more than the same query would. Every example on this page was run on the built `wmv`.

## Contents

- [A report in a minute](#a-report-in-a-minute)
- [The file: `reports/NAME.report.json`](#the-file-reportsnamereportjson)
- [Bands](#bands) - [Elements](#elements) - [Text with values in it](#text-with-values-in-it)
- [Aggregates](#aggregates) - [Formulas and computed columns](#formulas-and-computed-columns) - [Display formats](#display-formats)
- [Charts](#charts) - [Parameters](#parameters) - [The default report](#the-default-report) - [Locales and currencies](#locales-and-currencies)
- [Outputs](#outputs) - [PDF](#pdf) - [Printing](#printing) - [Preview, print and download](#preview-print-and-download) - [Rights and masking](#rights-and-masking)
- [Deploying, and what is checked](#deploying-and-what-is-checked) - [The command line](#the-command-line) - [Not built yet](#not-built-yet)

## A report in a minute

The sample is the one of [queries.md](queries.md) with the lines of an order kept in the order, as a group `LINES` of three fields
([catalog.md](catalog.md)):

```
CUSTOMERS  NAME, REGION                        ORDERS  CUSTOMER (a ref), ORDER_DATE, STATUS, AMOUNT (number(2)),
c1  Acme Tools   West                                  and the group LINES: ITEM, QTY (integer), PRICE (number(2))
c2  Blue Fox     East                          o1  c1  2026-04-01  OPEN  100.00   Widget 2 x 25.00, Gadget 1 x 50.00
c3  Cyan Co      West                          o2  c1  2026-04-09  PAID  250.50   Bolt 10 x 1.50, Panel 3 x 78.50
                                               o3  c2  2026-04-10  OPEN   75.25   Hinge 1 x 75.25
                                               o4  c2  2026-04-12  PAID   20.00   (no lines)
                                               o5  c1  2026-05-02  OPEN   10.00   Glue 4 x 2.50
```

The data is a saved query, `queries/orders.query.json` - the orders with the customer's name, in date order, from an amount up:

```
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
    {"expr": {"path": ["ITEM"]}},
    {"expr": {"path": ["QTY"]}},
    {"expr": {"path": ["PRICE"]}}
  ],
  "where": {"test": {"quant": "any", "expr": {"path": ["AMOUNT"]}, "op": ">=", "value": {"param": "min"}}},
  "sort": [{"expr": {"path": ["ORDER_DATE"]}, "desc": false, "explode": false}]
}
}
```

and the report, `reports/invoice.report.json`: a break per customer with a subtotal, each order's lines under it, a running total, a grand total.

```
{
"webmv": 1,
"title": "Orders by customer",
"data": {"query": "orders"},
"params": [{"name": "min", "type": "number", "default": 0, "label": "Smallest order"}],
"page": {"size": "A4", "orientation": "portrait", "margin": 15},
"computed": [{"name": "LINE_TOTAL", "expr": "QTY * PRICE", "decimals": 2}],
"report_header": [{"text": "Orders of at least {:min}", "bold": true}],
"page_header": [
  {"text": "{title}", "width": 70, "bold": true}, {"page": true, "align": "right", "width": 30},
  {"text": "Order", "width": 15, "row": 2, "bold": true}, {"text": "Date", "width": 25, "row": 2, "bold": true},
  {"text": "Status", "width": 20, "row": 2, "bold": true}, {"text": "Amount", "width": 20, "row": 2, "bold": true, "align": "right"},
  {"text": "Running", "width": 20, "row": 2, "bold": true, "align": "right"},
  {"line": true, "row": 3}
],
"breaks": [
  {"field": "CUSTOMER",
   "header": [{"text": "Customer: {CUSTOMER}", "bold": true}],
   "footer": [{"text": "Subtotal {CUSTOMER}", "width": 60}, {"aggregate": {"fn": "sum", "field": "AMOUNT"}, "decimals": 2, "thousands": true, "width": 40, "bold": true}]}
],
"detail": [
  {"field": "ID", "width": 15, "label": "Order"},
  {"field": "DATE", "width": 25, "format": "dd mmm yyyy"},
  {"field": "STATUS", "width": 20},
  {"field": "AMOUNT", "width": 20, "decimals": 2, "thousands": true},
  {"aggregate": {"fn": "running", "field": "AMOUNT"}, "width": 20, "decimals": 2, "thousands": true, "label": "Running"}
],
"nested": [
  {"group": "LINES",
   "detail": [{"field": "ITEM", "width": 40}, {"field": "QTY", "width": 15}, {"field": "PRICE", "width": 20}, {"field": "LINE_TOTAL", "width": 25}],
   "footer": [{"text": "Lines", "width": 75}, {"aggregate": {"fn": "sum", "field": "LINE_TOTAL"}, "width": 25}]}
],
"report_footer": [
  {"text": "Grand total", "bold": true},
  {"aggregate": {"fn": "sum", "field": "AMOUNT"}, "decimals": 2, "thousands": true, "bold": true},
  {"aggregate": {"fn": "count"}},
  {"text": "Mean {mean(AMOUNT)|decimals=2}, smallest {min(AMOUNT)}, largest {max(AMOUNT)}", "row": 2}
]
}
```

Check it, deploy it with the rest of the project, and run it (`--data-dir DIR --key-file FILE` as for every command; the examples leave them out):

```
wmv report check shop --db shop
wmv project deploy shop --db shop --promote
wmv report run --db shop invoice --as text --width 78
```

```
2 report(s) checked: 0 error(s), 0 warning(s)
deployed version 2 and made it live (it replaces version 1): 0 programs, 3 files
```

```
Orders by customer                                                 Page 1 of 1
Order       Date               Status                 Amount           Running
------------------------------------------------------------------------------
Orders of at least 0
Customer: Acme Tools
o1          01 Apr 2026        OPEN                   100.00            100.00
Widget                                   2           25.00               50.00
Gadget                                   1           50.00               50.00
Lines                                                                   100.00
o2          09 Apr 2026        PAID                   250.50            350.50
Bolt                                    10            1.50               15.00
Panel                                    3           78.50              235.50
Lines                                                                   250.50
o5          02 May 2026        OPEN                    10.00            360.50
Glue                                     4            2.50               10.00
Lines                                                                    10.00
Subtotal Acme Tools                                                     360.50
Customer: Blue Fox
o3          10 Apr 2026        OPEN                    75.25            435.75
Hinge                                    1           75.25               75.25
Lines                                                                    75.25
o4          12 Apr 2026        PAID                    20.00            455.75
Lines                                                                     0.00
Subtotal Blue Fox                                                        95.25
Grand total                                  455.75                          5
Mean 91.15, smallest 10.00, largest 250.50
```

Order `o4` has no lines: its detail prints and its `Lines` total is `0.00`. The orders of the customer come in date order (the query's `sort`), the
customers in the order of the break column. A parameter narrows the data and every total follows:

```
wmv report run --db shop invoice --param min=100 --as text --width 78
```

```
Orders by customer                                                 Page 1 of 1
Order       Date               Status                 Amount           Running
------------------------------------------------------------------------------
Orders of at least 100
Customer: Acme Tools
o1          01 Apr 2026        OPEN                   100.00            100.00
Widget                                   2           25.00               50.00
Gadget                                   1           50.00               50.00
Lines                                                                   100.00
o2          09 Apr 2026        PAID                   250.50            350.50
Bolt                                    10            1.50               15.00
Panel                                    3           78.50              235.50
Lines                                                                   250.50
Subtotal Acme Tools                                                     350.50
Grand total                                  350.50                          2
Mean 175.25, smallest 100.00, largest 250.50
```

A value that is not of the parameter's type is refused in words before the query runs, and so is a name the report does not have:

```
wmv report run --db shop invoice --param min=lots
wmv report run --db shop invoice --param nope=1
```

```
wmv report: parameter min: "lots" is not a number
wmv report: the report has no parameter nope (its parameters: min)
```

The same report as a page: `--format html --out invoice.html` writes one file of about 6 kB, opens in any browser, and prints through
its print box ([Outputs](#outputs)). As data, `--format csv` (one row for each line of each order):

```
wmv report run --db shop invoice --as csv
```

```
Order,DATE,STATUS,AMOUNT,Running,ITEM,QTY,PRICE,LINE_TOTAL
o1,2026-04-01,OPEN,100.00,100.00,Widget,2,25.00,50.00
o1,2026-04-01,OPEN,100.00,100.00,Gadget,1,50.00,50.00
o2,2026-04-09,PAID,250.50,350.50,Bolt,10,1.50,15.00
o2,2026-04-09,PAID,250.50,350.50,Panel,3,78.50,235.50
o5,2026-05-02,OPEN,10.00,360.50,Glue,4,2.50,10.00
o3,2026-04-10,OPEN,75.25,435.75,Hinge,1,75.25,75.25
o4,2026-04-12,PAID,20.00,455.75,,,,
```

## The file: `reports/NAME.report.json`

A report is one JSON file in the `reports/` directory of a project, named by its file name (lower-case letters, digits, `_` and `-`).
`wmv project deploy` checks it and stores it with the programs, forms and queries; `wmv project pull` writes it back. Its JSON Schema is
`report-1.json` (`wmv schema DIR`, and `/api/v1/schemas/report-1.json`), so an editor or an AI assistant can check it as it is written.

```
{
"webmv": 1,
"title": "Orders by customer",
"data": {"query": "orders"},                 a saved query of the project - or {"tree": {...}}
"params": [ {name, type, label, required, default} ],
"page": {"size": "A4", "orientation": "portrait", "margin": 15},
"computed": [ {"name": "LINE_TOTAL", "expr": "QTY * PRICE", "decimals": 2} ],
"report_header": [ elements ],  "page_header": [ elements ],
"breaks": [ {"field": "CUSTOMER", "header": [ elements ], "footer": [ elements ], "new_page": false, "natural": false} ],
"detail": [ elements ],
"nested": [ {"group": "LINES", "header": [ elements ], "detail": [ elements ], "footer": [ elements ]} ],
"page_footer": [ elements ],  "report_footer": [ elements ]
}
```

Only `wmv`, `title` and `data` are required. **The data** is a LIST or LIST query - one row for each record of the query's file. A saved
query is named as the project names it (`queries/orders.query.json`); its fixed condition and its parameters come with it. A tree is written
as in [query-tree.md](query-tree.md). The name of a **column** is the name the query gives it: `ID` (the record id, first unless the query
suppresses it), a field name, a path such as `CUSTOMER.NAME`, or what the query's `as` says. Names fold case. `page` is for printing:
size `A4` (the default), `A3`, `A5`, `Letter` or `Legal`, `portrait` or `landscape`, margin in millimetres.

## Bands

A band is a list of elements. Each kind of band is printed at a place:

| Band | Printed | What it covers (for aggregates and `{COLUMN}`) |
|---|---|---|
| `report_header` | once, first | all the data; `{COLUMN}` is the first record |
| `page_header` / `page_footer` | at the top / bottom of every page | all the data; no record (no `{COLUMN}`) |
| `breaks[n].header` / `.footer` | before / after each group of equal values of the break column | the group; `{COLUMN}` is the first / last record of it |
| `detail` | once for each record | the record |
| `nested[n].header` / `.detail` / `.footer` | the lines of a **group** of the record, under the record | the record's lines; `detail` is printed once for each line |
| `report_footer` | once, last | all the data; `{COLUMN}` is the last record |

**Breaks.** `breaks` is a list of levels, outermost first. A group ends when the value of its column changes, so the rows are put in the
order of the break columns first (a stable sort: the query's own `BY` still orders the records inside a group). A break column must hold one
value for each record. `new_page: true` starts each group on a new page. `natural: true` (default `false`) puts a **text** break column in
natural order - the runs of digits compared by value, so `Room 2` and `Room 9` come before `Room 10` - where the default is the
Unicode collation order (`Room 10` first); each group's totals are the same either way. A break on a `--natural` field of the catalog is in
natural order with no flag (`natural: false` on it changes nothing). `natural: true` on a column that is not text (a number, date, boolean...)
is refused by the check as `report.natural_not_text`: a number column already breaks by value, so remove `natural`. A report with no `detail` is a **summary**: only the headers and
footers print.

**Nested detail.** A group (sub-table) of a file - the lines of an order - is stored inside its record. The report prints its lines under the
record with no join: name the group, and the query must return at least one column of it. In a nested `detail` an element that names a column
of the group shows that line's value; a column of the record shows the record's value again.

**Rows of a band.** The elements of a band are laid left to right in one row; `"row": 2` puts an element on a second row, and so on. An
element's `width` is a percent of the line; the elements of a row that give none share what is left equally, and the widths of a row may not add
up to more than 100.

## Elements

An element has **one** of these keys, and optional looks:

| Key | Shows |
|---|---|
| `"text": "..."` | text, with values in it ([below](#text-with-values-in-it)) |
| `"field": "COLUMN"` | the column's value in the current record (or line) |
| `"formula": "QTY * PRICE"` | the result of an expression ([formulas](#formulas-and-computed-columns)) |
| `"aggregate": {"fn": "sum", "field": "AMOUNT"}` | `count`, `sum`, `mean`, `min`, `max` or `running` over what the band covers |
| `"line": true` | a horizontal rule across the element's width |
| `"page": true` | `Page N of M`; or `"page": "{page}/{pages}"` for other words. Page header and footer only |
| `"chart": "bar"` | a chart WebMV draws itself ([below](#charts)): `bar`, `line`, `area`, `pie` or `scatter`. Report footer and break footers only |

Looks: `width` (percent), `align` (`left`, `right`, `center`; numbers are right aligned unless you say), `format` and the format options `decimals`, `thousands`,
`negative`, `currency`, `fill` and `chars` ([below](#display-formats)), `bold`, `italic`, `size` (points), `border` (a box around the element), `row`, and `label`, the heading of the element's column in a CSV file.

## Text with values in it

In a `text` (and in a `page` text) braces fill in a value; `{{` and `}}` are a `{` and a `}`.

| Write | You get |
|---|---|
| `{COLUMN}`, `{CUSTOMER.NAME}` | the column's value in the current record (in a break header: the first record of the group; in a footer: the last) |
| `{COLUMN\|money}`, `{COLUMN\|dd mmm yyyy}`, `{COLUMN\|number decimals=2}` | the same with a [display format](#display-formats): a named format and/or `option=value` words after the `\|` |
| `{:min}` | the parameter's value |
| `{sum(AMOUNT)}`, `{mean(..)}`, `{min(..)}`, `{max(..)}`, `{count(..)}`, `{count}` | an aggregate (with a format after `\|`), or the number of records the band covers |
| `{title}`, `{today}` | the report's title; today's date |
| `{page}`, `{pages}` | the page number and the number of pages (page header and footer only) |

## Aggregates

An aggregate is computed over **all the records the band covers** - the whole data in a report band, the group in a break band, the record's
own lines in a nested band - never over the part that fits on a page, with exact decimals:

- `count` - the records, or (with a field) the values that are not empty; `sum`, `mean` - over a number column (a value that is not a number
  is left out); `min`, `max` - over any column (numbers by value, dates in date order, text in the collation order); the answer keeps the value
  as stored.
- `running` - a running total: the sum of the column over every record (or line) printed so far, this one included. Detail and nested bands only.
- The result of `sum` has the column's decimals (`number(2)`: two); `mean` has two more. `{sum(AMOUNT)|decimals=2 thousands=true}` changes that.
- `sum`, `mean` and `running` over a text column are refused when the report is deployed (`report.aggregate_text`).
- A column that holds several values for each record (a field of a group) is aggregated over all its values: the sum of `LINE_TOTAL` in a break
  footer is the total of every line of every order of the group.

## Formulas and computed columns

A formula is a small arithmetic language, **read-only and total**: numbers, the data's column names, `:param`, `+ - * /`, parentheses, unary
minus, `round(x, n)` and `abs(x)`. It is not BASIC and not the query language: stage 1 evaluates it itself, with exact decimals, and it cannot
loop, call a program or reach outside the row. A missing or non-number value, and a division by zero, give an empty result, never a wrong number.
A result is shown without trailing zeros (`2501.5`); give the element `"decimals": 2` or, in a computed column, `decimals`, for fixed places.

A column that holds the lines of a group gives a **list**, and the arithmetic goes element by element: `QTY * PRICE` is the list of line totals.
Two ways to use one:

- a `formula` element - worked out where it is printed (in a nested detail: for the line);
- a `computed` entry, `{"name": "LINE_TOTAL", "expr": "QTY * PRICE", "decimals": 2}`, adds a **column** to every row, which fields, aggregates,
  breaks and other formulas can use like a column of the query. A computed column over the lines of one group is itself a column of that group.

A computed field of the **catalog** ([catalog.md](catalog.md)) is simply a column of the query and is used as any column: use one when the value is
wanted everywhere, a report formula when it is the report's own.

## Display formats

A value is shown the way BASIC's `format` shows it: **named options and named formats, never a mask string**. A report does not hold a picture of
the result (`#,##0.00`, `DD MMM YYYY`); it says what it wants in words, and it is the very formatter of BASIC that does it (`docs/basic.md`,
"Formats, parsing and Invalid values"), so a number or a date reads the same in a program and on a page. English only for now: `,` groups thousands
and `.` is the decimal point unless the report is written in another locale ([below](#locales-and-currencies)). A value the format cannot be applied to is shown as it is.

An element that shows a value (`field`, `formula`, `aggregate`) takes **`format`**, a named format, and the **options**:

| Key | Meaning |
|---|---|
| `"format": "money"` | a number as the currency symbol, thousands marks and two decimals: `$1,234.50` |
| `"format": "number"` | thousands marks and the decimals the value has: `1,234.5` |
| `"format": "percent"` | a fraction as hundredths: `0.255` is `25.5%` |
| `"format": "date.short"`, `date.long`, `date.iso` | `04/09/2026`, `April 9, 2026`, `2026-04-09` |
| `"format": "time.short"`, `time.iso` | `1:05 PM`, `13:05:59` |
| `"format": "datetime.short"`, `datetime.iso` | `04/09/2026 1:05 PM`, `2026-04-09T13:05:59` |
| `"format": "dd mmm yyyy"` | a **date pattern**, written readably: `yyyy yy mmmm mmm mm m dddd ddd dd d hh h mi ss` (`mm` is the month, except straight after an hour as in `hh:mm`, where it is the minutes; `mi` is always the minutes): `09 Apr 2026`; `dddd d mmmm yyyy` gives `Thursday 9 April 2026` |
| `"format": "upper"` or `"lower"` | text in capitals or small letters |
| `"format": "Yes/No"` | a boolean as two words |
| `"decimals": 2` | the places of a number (rounded, and padded with zeros) |
| `"thousands": true` | groups the thousands |
| `"negative": "parentheses"` | a negative number as `(12.50)` (`minus`, the default, is `-12.50`) |
| `"currency": true` | writes the currency symbol before a number |
| `"chars": 7, "fill": "0"` | a fixed width in characters (BASIC's `width`: an element's own `width` is a percent of the line), padded with `fill` (a space by default; a number is padded at the left, so `7` is `0000007`) and placed by the element's `align`; a longer value loses its end |

`"decimals": 2, "thousands": true` gives `1,234,567.89`; `"format": "money", "decimals": 0` gives `$1,500`; `"format": "dd mmm yyyy"` gives
`09 Apr 2026`. In a `text`, the same words follow a `|` inside the braces: `{AMOUNT|money}`, `{DATE|dd mmm yyyy}`, `{mean(AMOUNT)|decimals=2 thousands=true}`
(the name of a format first, then `option=value` words; `align` is `left`, `right` or `center`). A text element itself has no `format` or option key.

Without a format a boolean shows `true` / `false`, a date `2026-04-09` and everything else as stored. A format that does not fit the column's
type (`money` on a date, `decimals` on text, a time word in a date pattern for a date column) is refused when the report is deployed
(`report.format`). A CSV file ignores formats: it is for a program to read, so a date is `2026-04-09`, a time `23:00:00` and a datetime
`2026-04-09T00:00:00Z` (ISO 8601, as the API shows them) whatever format the element has. A value that is not valid for its type is
written as it is stored.

**A mask string is refused.** A `format` that is a picture of the output - it has a `#`, a digit, or the old date words in capitals - is not read:
the report check and `wmv project deploy` answer `report.mask_string`, name the options and the named formats, and offer the rewrite as the `help:` line:

```
error[report.mask_string]: "#,##0.00" is a mask string, and a report takes no mask: write named options (decimals, thousands, negative, currency, fill, chars, align) or a named format (date.short, date.long, date.iso, time.short, time.iso, datetime.short, datetime.iso, money, number, percent, upper, lower), or a date pattern such as "dd mmm yyyy"
 --> reports/mistakes.report.json:6:113
help: write "decimals": 2, "thousands": true instead
```

The rewrites: `#,##0.00` is `"decimals": 2, "thousands": true`; `$#,##0` is `"decimals": 0, "thousands": true, "currency": true`; `000` is `"chars": 3, "fill": "0"`;
`DD MMM YYYY` is `"format": "dd mmm yyyy"`; `YYYY-MM-DD` is `"format": "date.iso"`; `YYYY-MM-DD HH:mm` is `"format": "yyyy-mm-dd hh:mm"`. (A text before or after the number
in a mask, such as `0.0 kg`, goes in a `text` element beside it.)

**One formatter.** The formatting code is BASIC's (`basic_vm::format`, the crate `basic-vm`): the report crate calls it, with the same locale table, the same
named formats and the same options, rather than keeping a second set of rules.

## Charts

A report can carry a chart. WebMV draws it **itself** on the server, so a report page still runs no script: in the HTML page the chart is an inline
`<svg>` (allowed by the page's content security policy), in the PDF it is vector paths with its labels as real text (a PDF reader can search and
copy the axis labels), and in the text output it is the chart's **data table** instead of a picture. CSV has nothing of a chart: charts are layout.
The picture is worked out once, so the page and the PDF show the same chart, and the same rows always give the same bytes.

```json
"report_footer": [
  {"chart": "bar", "title": "Sales by status", "x": "STATUS", "y": ["AMOUNT"], "x_label": "Status", "y_label": "Amount", "show_values": true}
]
```

| Key | Meaning |
|---|---|
| `"chart"` | the type: `bar`, `line`, `area`, `pie` or `scatter`. Any other word is refused as `report.chart_type`, naming the five |
| `"x"` | the column along the bottom: the categories of a bar, line or area chart, the slices of a pie, a number or a date for a scatter chart |
| `"y"` | a list of number columns to draw (1 to 10); a pie draws the first |
| `"series_by"` | a column whose values split the rows into one series each (named by the value) |
| `"stacked"` | `true` stacks the series of a `bar` or `area` chart |
| `"horizontal"` | `true` draws the bars of a `bar` chart from left to right |
| `"title"`, `"x_label"`, `"y_label"` | words on the picture |
| `"show_values"` | `true` writes each value on the picture |

Besides these, a chart takes `width` and `row` like any element. A chart is drawn from **the rows its band covers**: in the report footer all the
rows of the data, in a break footer that group's rows - never from anything else, and never more than the caller's own rights allow. In any
other band the check says `report.chart_band`.

How it is drawn:

- A bar or area chart always includes zero; a line or scatter chart fits the axis to the data. Axis numbers are round steps (1, 2, 5, 10 ...).
- Rows with the same `x` in one series are added together (the data table shows what was drawn). A missing value breaks a line and counts as zero in an area.
- A date `x` of a line, area or scatter chart is an axis of time (the days between dates are to scale); in a bar chart the bars are in date order.
- A decimal is drawn as its value. A pie refuses a negative value (`chart.negative`: use a bar chart).
- A chart that cannot be drawn says why rather than draw something else: `y` that is not a number is `chart.not_number` (a scatter chart's `x` too, unless it is a date),
  a column that holds several values per record is `chart.many`, a column masked for the person running the report is `chart.masked` (never drawn as stars), and a chart of
  more than **5,000 points** (rows times `y` columns - `wmv limits`, `chart.points`) is `chart.points`: it is refused, never silently thinned - group the query (`PER ...`).
- Every chart has its data one step away: in the HTML page a "Data table" disclosure under the picture (text, keyboard operable, hidden when printed), an `aria-label` that says
  in one line what the chart shows, and a `<title>`. The text output prints the table.

The check (`wmv project check`) finds a chart in the wrong band, an unknown type or column, and a column that is not a number or holds several values, before a run.

## Parameters

`params` declares the values a report asks for when it runs, typed (`text`, `number`, `integer`, `date`, `time`, `datetime`, `boolean`), with a
`label`, `required` and a `default`. The parameters of the saved query are asked too. A value is typed by its declaration - a word given for a
number is refused in words before the query runs - and is never part of the query's text, so nothing typed can change the query. A parameter is
used as `:name` in the query, in a `text` (`{:name}`) and in a formula. A report over a tree can use its own parameters in the tree's conditions
(`{"param": "status"}`), as `paid.report.json` of the sample does.

## The default report

Every described file has a generated list report, with no design work, as a form is generated: `LIST FILE` with the id first and a column for each
field, the headings and a rule in the page header, `N record(s)` at the end and the page number in the page footer, in landscape when it has more
than six columns. It is a report like any other - what a designer starts from.

```
wmv report run --db shop --default CUSTOMERS --as text --width 60
```

```
ID             NAME           REGION
------------------------------------------------------------
c1             Acme Tools     West
c2             Blue Fox       East
c3             Cyan Co        West
3 record(s)
                                                 Page 1 of 1
```

A group's values share a cell (`Widget, Gadget`); give the report a `nested` band to print them as lines.

## Outputs

One run produces one laid-out document; four renderers read it today (HTML, text, CSV and [PDF](#pdf)), and the `.ods` and `.odt` writers of the
later stages read the same document, so a report is never worked out twice.

**HTML** (`--format html`, the default). One self-contained page for the screen and the browser's print box: no script, no external file, no event
attribute. Every value is put in as a text node, escaped, so a value that looks like markup (`<script>`) is shown as the characters it is made of
and never runs. Print: `@page` carries the report's size, orientation and margin (the head of the page the sample writes: `@page { size: A4
portrait; margin: 15mm; @top-right { content: "Page " counter(page) " of " counter(pages); } }`); the page header and footer repeat on every
printed page; `Page N of M` is placed in a margin box of the printed page, which Chrome and Edge (from version 131) draw and the screen does not
show. For a PDF that looks the same everywhere, with the page numbers always drawn, use the server's own ([PDF](#pdf)).

**Text** (`--format text`). Fixed-width lines for a terminal, `--width N` columns (default 100). Columns are measured in display width (a wide
character takes two, a combining accent none), a long value wraps inside its cell, and a control character in a value is shown as a space, so a
report cannot drive the terminal it is printed on. With `--lines N` the report is cut into pages of N lines, each with the page header and footer
and a real `Page N of M`:

```
wmv report run --db shop --default CUSTOMERS --as text --width 40 --lines 6
```

```
ID           NAME         REGION
----------------------------------------
c1           Acme Tools   West
c2           Blue Fox     East
c3           Cyan Co      West
                             Page 1 of 2

ID           NAME         REGION
----------------------------------------
3 record(s)


                             Page 2 of 2
```

Bold, italic, size and border are not shown in text.

**CSV** (`--format csv`). The **data** of a list report: the `field`, `formula` and `aggregate` (running) elements of the detail band are the
columns, one row for each record - or, with a nested band, one row for each line of the group with the record's columns repeated (a record with
no lines is one row with blanks). Headings, breaks, subtotals, totals and display formats are layout and are not in the file. A date, time or
datetime is in its ISO 8601 form (`2026-04-09`, `23:00:00`, `2026-04-09T00:00:00Z`), never the stored digits and never a display format; a value
that is not valid for its type is written as stored; numbers, text, booleans (`true` / `false`) and masked values (`***`) are as in the other
outputs. Several values of a cell are joined with `; `. The header of a column is the element's `label`, else the column's heading.

## PDF

`--format pdf` lays the same document out on pages and writes a PDF file. A PDF is not text for a terminal, so `--out FILE` is required:

```
wmv report run --db shop invoice --as pdf --out invoice.pdf
```

```
wrote invoice.pdf (5 record(s), 1 page(s), 20124 bytes)
```

The page of the sample report, as a PDF reader shows it, is the `Orders by customer` report of [the start of this page](#a-report-in-a-minute): the
page header (title, `Page 1 of 1`, the column headings and a rule), the breaks and nested lines, the bold subtotals, the grand total.
A PDF reader's own view of the file (`pdffonts invoice.pdf` and `pdftotext -layout invoice.pdf -`, from poppler-utils):

```
name                                 type              encoding         emb sub uni object ID
------------------------------------ ----------------- ---------------- --- --- --- ---------
AAAAAB+NotoSans-Regular              CID TrueType      Identity-H       yes yes yes      4  0
AAAAAC+NotoSans-Bold                 CID TrueType      Identity-H       yes yes yes      9  0
```

```
Orders by customer                                                                  Page 1 of 1
Order          Date                          Status                   Amount          Running

Orders of at least 0
Customer: Acme Tools
o1              01 Apr 2026                  OPEN                       100.00          100.00
Widget                                                2             25.00                50.00
```

**The page.** The report's `page` gives the size (`A3`, `A4`, `A5`, `Letter`, `Legal`), the orientation and the margin in millimetres. The page
header and footer rows repeat on every page and `Page N of M` is the real number (the total is known because the whole report is laid out
before the file is written). The body flows between them. A block whose break level has `new_page` starts a new page; the last row of a header band
(a break's header) is kept with the first row after it, so a header never stands alone at the foot of a page; a row is never cut between two pages
(one taller than a whole page is put on a page whole and runs off its foot). Cells take their percentage of the line, 6 points apart; text is
wrapped by its **measured** width in the font, not by counting characters, and a word wider than its cell is broken between letters (a base
letter and its accents stay together). `\n` in a value ends a line. Alignment, `bold`, `italic`, `size` (points; 10 by default), `border` (a box of
a half point) and the `line` rule are drawn as the report says. Everything is black on white.

**Fonts.** The font family is **Noto Sans** unless `--font FAMILY` names another. Fonts are the ones **installed on the machine** - nothing is
bundled or downloaded: WebMV reads the directories fontconfig names (`/etc/fonts/fonts.conf` and `conf.d/*.conf` are read as text) and the usual
ones (`/usr/share/fonts`, `~/.local/share/fonts`), plus any `--font-dir DIR` (searched first). A `.ttf` or `.otf` file is taken when its name and
its own `name` table agree on the family and style (regular, bold, italic, bold italic - a report that never uses bold never loads the bold face).
On Ubuntu and Debian the package is `fonts-noto-core`. A family that is not there is replaced (Noto Sans, then DejaVu Sans) and a note says so on
standard error; a style the family lacks uses its regular face:

```
wmv report run --db shop invoice --as pdf --out x.pdf --font "Gill Sans"
```

```
note: the font family Gill Sans was not found: another family stands in
wrote x.pdf (5 record(s), 1 page(s), 20124 bytes)
```

A character the family lacks is taken from the next face that has it (Noto Sans, DejaVu Sans, Noto Sans Arabic, Noto Sans Hebrew, symbol and
math faces, as far as they are installed), a run at a time. Only the glyphs a report uses are embedded - **subset** fonts, as `sub yes` shows - so
the file above is 20 KB with two faces, and the text can be searched and copied (`uni yes`: every glyph maps back to its text, a ligature to its
letters). The file holds no date and no random value: the same report with the same fonts gives the same bytes.

**Compression.** The content stream of each page, each embedded font file and each ToUnicode map is **deflated** (`/Filter /FlateDecode`, by `miniz_oxide`
at a fixed level, so the bytes are still the same every time); a viewer, `pdfinfo` and `pdftotext` read it as before. The same invoice was 38 KB
before the streams were deflated and is 20 KB now; the `Length1` of a font stream is still its size once inflated.

**Scripts.** Text is shaped by `rustybuzz` (a Rust port of HarfBuzz's shaping): kerning, accents built from combining marks, ligatures (`fi`,
`ffi`), Arabic joining (letters take their initial, medial and final forms) and the shaping rules of the Indic and Southeast Asian scripts are its
work. Tried here: Latin with accents, Arabic and Hebrew; the Indic and Thai shapers were **not** tried. **Right-to-left** text is laid out by a
simplified form of the Unicode bidirectional rules: the paragraph runs right to left when its first strong letter is Hebrew, Arabic, Syriac,
Thaana, N'Ko or another right-to-left letter; such letters run right to left and others left to right; digits after a right-to-left letter keep
their reading order; spaces and punctuation between letters of one direction take it, otherwise the paragraph's; the runs are then put in visual
order, and a bracket in a right-to-left run is mirrored. A cell holding `2026 مرحبا بالعالم` shows the number at the left and the Arabic read from
the right; one holding `abc שלום עולם` shows `abc` at the left of the Hebrew. **Not supported:** explicit embeddings and isolates (U+202A to
U+2069 are dropped), pairing of brackets across directions, justified text, hyphenation, vertical text.

**Not in the PDF yet:** images, barcodes, colours, links, a table of contents, tagged or archival (PDF/A) output, passwords. A PDF is served over
HTTP too (`"format": "pdf"` on the run routes of [api.md](api.md#reports), [below](#through-the-api-and-the-apps)) and shown, printed and
downloaded from the console ([Preview, print and download](#preview-print-and-download)).

## Printing

A report is printed on paper by sending its PDF to the machine's own print system, **CUPS**, over **IPP on the loopback only**. WebMV has no
printer driver and never runs `lp`: it speaks IPP/1.1 over HTTP to CUPS and CUPS talks to the printers. The address is `127.0.0.1`, `::1` or
`localhost` (port 631 unless `--cups HOST:PORT` says another); **anything else is refused before a connection is made**, a name is never looked up,
and nothing is encrypted because nothing leaves the machine:

```
wmv report print --db shop invoice --printer office --cups 192.168.1.20
```

```
wmv report: printing reaches CUPS on the loopback only (127.0.0.1, ::1 or localhost), not "192.168.1.20"
```

**Which printers a database may use is an administrator's list, and it is empty as delivered.** Nothing prints until one is named; a printer is a
CUPS queue name and the name people use for it:

```
wmv report print --db shop invoice --printer office
```

```
wmv report: printing is off for shop: no printer is named for it (an administrator names one with `wmv report printers --db shop --add QUEUE --name TEXT`)
```

```
wmv report printers --db shop --add Office_Laser --name office
wmv report printers --db shop
```

```
shop may now print reports on office (queue Office_Laser)
printers of shop:
  office	queue Office_Laser
```

The list is kept as one setting of the system database, `db.shop.report.printers`, beside the other per-database switches (`api_enabled`,
`ai_enabled`); changing it is local administration (root or the `wmv` user, like `wmv db api`) and is an audit entry of the system trail
(a permission change). `--remove QUEUE` takes a printer away. A person types the display name or the queue name after `--printer`.

`--options PRINTER` asks CUPS what the queue offers (here the answers of a fake CUPS, see below):

```
wmv report printers --db shop --options office --cups 127.0.0.1:37125
```

```
office (queue Office_Laser): Fake Laser 9000
  state:    idle
  copies:   1 to 99
  sides:    one-sided, two-sided-long-edge, two-sided-short-edge
  paper:    iso_a4_210x297mm, na_letter_8.5x11in (default iso_a4_210x297mm)
```

**Printing.** `wmv report print` works the report out as `run` does (the same `--param`, `--user`, `--default`, `--font`), makes the PDF, asks the
queue what it offers, and refuses before sending anything when the request does not fit: the queue is not accepting jobs, does not take PDF, does not
take that many `--copies` (1 to 9999), or `--duplex` is asked and it offers no two-sided printing. `--duplex` means the long edge on a portrait
page and the short edge on a landscape one (the binding is at the left of the page as the report shows it). The paper is the report's page size
when the queue lists it; if not, a note says so and the queue chooses. It shows the job's state at once, or follows it for `--wait SECONDS` (at most
600), and `wmv report status` asks again later. The states are `queued`, `printing`, `done` and `failed`, with the printer's own reason (`media-empty-error`,
`job-completed-successfully`) after a colon. Exit status 1 when the job failed or anything was refused:

```
wmv report print --db shop invoice --printer office --copies 2 --duplex --wait 5 --cups 127.0.0.1:37125
```

```
sent "Orders by customer" to office (queue Office_Laser): 1 page(s), 2 copy(ies), two-sided
job 41 on office: printing: job-completed-successfully
job 41 on office: done: job-completed-successfully
```

```
wmv report status --db shop --printer office 41 --cups 127.0.0.1:37125
```

```
job 41 on office: done: job-completed-successfully
```

(The reason after `printing` is the fake's: it gives one reason for every state. A real queue says `none` while a job runs, which is not shown.)

**Every print is audited**: who ran it, the report, the printer and its queue, the pages, the copies and the job number - never the content. It is an entry of the
database's audit trail whose action is `read`, with the record id `print REPORT on PRINTER` and the facts as its detail; a print that CUPS refused is
recorded too, with outcome `failed` and the reason. (The report's own reads are audited as for any run.)

**Trying it without a printer.** `cargo run -p report --example fake_cups` starts a fake CUPS on the loopback (it prints its port), keeps what it is
sent in memory, shows each request, and reports a job as printing and then done. Every printing example above was run against it; nothing was
printed on paper, and a real CUPS and a real printer have **not** been tried.

**Over the API and from the console.** The same printing is a route: `POST /dbs/{db}/reports/{name}/print` for a developer and
`POST /dbs/{db}/apps/{app}/reports/{name}/print` for a person through an app, with `{"printer": "office", "copies": 2, "duplex": true, "params": {...}}`. The report is
run as the caller (their grants, the `scope_form` row scope, masking), its PDF is sent to CUPS on the loopback, and the answer is the job (`printer`, `job`, `pages`, `copies`,
`two_sided`, `state`, `detail`, `notes`); `GET /dbs/{db}/printers/{printer}/jobs/{job}` shows its state later. **The printer list is the same list** (the setting
`report_printers`, empty as delivered: `409 report.printing_off` until one is named). An elevated admin reads and replaces it with `GET` and `PUT /dbs/{db}/admin/printers`
(`{"printers": [{"queue": "Office_Laser", "name": "office"}]}`, an audited change of the setting, as `wmv report printers --add` is); a person lists the names to choose from
with `GET /dbs/{db}/printers`, which never shows a queue. Every print is audited as above (`print REPORT on PRINTER`, never the content). The console's report page has the print box
([Preview, print and download](#preview-print-and-download)). To try it without a printer, `WMV_CUPS=127.0.0.1:PORT` in the server's environment points the routes at the
fake CUPS (any address that is not a loopback is refused).

**Not built yet:** printing from a scheduled job and from BASIC (`print.report`); cancelling a job; CUPS's Unix socket (`/run/cups/cups.sock`), authentication
and TLS - the local CUPS must let the user `wmv` runs as print on the queue.

## Preview, print and download

In the web console a report is a page: **a developer** opens `#/db/DB/reports` (the list of the live deployment's reports, linked from the database's page) and a
report in it; **a person** opens a report their app lists, from the app's menu (the entry `{"label": ..., "report": NAME}` shows with the tag `report`).
The page asks for the values the report declares (a date box for a date, a box for a number, a checkbox for a boolean; an empty box leaves the default to the
server), then **Show the report** runs it **as a PDF** (`POST .../run` with `"format": "pdf"`, under the person's own grants, row scope and masking) and draws
its pages in **PDF.js** - the vendored library the console serves from `/vendor/pdf.js` with its worker `/vendor/pdf.worker.js`, `useWasm: false`, nothing
loaded from outside and **no change to the console's content security policy** (`script-src 'self'`; the PDF is fetched and drawn on canvases, not
framed). What is previewed is the file that prints: no second rendering. The page counts the records and the pages and offers:

- **Zoom in** and **Zoom out** (50% to 300%, Alt+I and Alt+O), the pages stacked in a scrolling column;
- **Print** (Alt+P): the browser's own print box with those pages (they are drawn sharp enough for paper and the rest of the page is hidden in print),
  so the person prints on any printer their computer knows - nothing to install, whatever the computer;
- **Print on a server printer** (Alt+S): when the database names printers (`GET /dbs/DB/printers` is not empty) the page shows a box with the printers, the
  copies and both-sides, and **Send to the printer** calls `POST .../print` (above); the job's number and state are shown, and the print is audited as every
  print is. With no printer named the page says so and the button is not offered;
- **Download the PDF** (Alt+W): the same bytes, saved as `NAME.pdf`.

The same page serves both doors: a developer's is `#/db/DB/reports/NAME` and calls the developer routes, a person's is `#/db/DB/apps/APP/rep/NAME` and calls the
app's routes, so a person has exactly the rights the app gives them. The studio-design libraries UI5 and ECharts are adopted but **not** used by this page.

## Locales and currencies

**Which locale a report is written in** (numbers, dates, names of months, currency symbols), in this order: the definition's own
`"locale": "de-CH"` (a BCP 47 tag; `wmv project check` refuses a tag WebMV has no table for, `report.locale`); else the run's -
`POST .../reports/{name}/run` takes `"locale"` (at most 35 letters, digits and hyphens, checked before anything is looked up; `422
report.invalid` when it is wrong or has no table), and a report a signed-in person runs from their own browser session (the studio, an
app) otherwise follows that person's own locale (My access -> Language and formats says which one the server uses for them); else the
system's `formats.locale` (`en-US` as delivered). A token, an MCP agent, a job, a scheduled report and `wmv report run` never follow a
person's preference: their output does not change because someone edits one. CSV is always canonical (`1234.50`, `2026-11-23`).

**Currency.** An element's `"currency"` is an ISO 4217 code (`"EUR"`), or `true` (the locale's own currency) or `false` (no symbol);
`"currency_display"` is `symbol` (the default), `narrow` or `code`; `"currency_field": "CUR"` names a column of the data, or a field of the
file the query leaves out, that holds each row's code. A field the catalog shows as money ([catalog.md](catalog.md#money-a-fields-currency))
is written as money wherever the element names no format, in its currency; with `"format": "money"` it is still the field's currency
rather than the locale's own. `wmv project check` trial-formats every format in the report's locale (`en-US` when it has none): money in
a locale with no currency of its own needs a code, a percent takes no currency, a code CLDR does not know is refused.

**Totals over mixed currencies.** A total of a column whose currency field holds more than one code in the rows summed is written as one
line per code, in code order, each in the code form (`EUR 1,200.00` / `USD 300.00`, a no-break space after the code), and never one symbol
over mixed amounts. After the coded lines come the rows whose currency is EMPTY, summed as one plain line (`50.50`), and then each text that
is not a code, summed per text and written `7.25 XYZ`, the texts in byte order. Over one currency (or all empty) it is one ordinary total.
Any other aggregate over mixed currencies is the plain number. A break footer follows the same rule over the rows of its break.

**A group's money column.** A money field of a group whose currency field is a column of the SAME group follows each row's own
currency (`€10.00`, `$20.00`); one whose currency field is a single-valued field of the record follows the record's. The query
need not return the currency column - `LIST ENCO ELINES.ELAMT` is enough: the run reads `ELINES.ELCUR` beside it (the same rights apply to
it), and a total over the rows is the mixed-currency rule above.

**Who sees a currency.** A person who MAY read the currency field (a currency field that is encrypted is read by someone with the
decrypt right on it) sees each amount in its own currency - `BHD 1,234.500` with BHD's three places, in the code form where the
locale has no symbol. A reader who may not (the field is encrypted and they may not decrypt it, a field right or an app narrows it away) sees every amount as
a plain number with the field's own places, no symbol, no code, no text, and a mixed total as ONE plain total with no codes. A scheduled report is written as its
run-as identity, so the people who read it see what that identity sees - the rule of [Rights and masking](#rights-and-masking), unchanged.

**What `report check` and `wmv project check` say.** A misspelt member anywhere in a report definition (`currency_dispaly`) is refused,
naming it (`format.unknown_key`), by `POST .../check` with `"kind": "report"`, by `wmv project check` and by a deploy. A date or time pattern
that holds the letters `am` (`'h:mi am'`) gets the WARNING `pattern.am` - `am` now writes the AM or PM marker and makes `hh` and `h` a 12-hour
clock; put the letters in double quotes (`'dd "am" mmmm'`) to keep them as text. A warning leaves `ok` true and the exit status 0; it goes away
on 1 June 2027. A run body's `locale` that is well formed but has no table is `422 locale.unknown`.

## Rights and masking

A report runs **as the person who runs it**: the same engine, the same rights, the same audit as the query it contains. A file the person may not
read is an error that names it. A field that is encrypted and that the person may not read in clear is **masked**: it shows `***`, and so does a
formula, a computed column or an aggregate over it (`count` excepted); it never selects, orders or breaks anything. The run says, on standard error,
which columns were masked. A read of a sensitive file is audited. With a `CREDIT` field marked `--encrypted` ([catalog.md](catalog.md)), the
report `credit.report.json` - names and credits, a count and a total - gives, for anyone at the command line (which holds no field keys):

```
wmv report run --db shop credit --as text --width 50
```

```
note: masked for you, shown as ***: CREDIT
Acme Tools                                     ***
Blue Fox                                       ***
Cyan Co
3 customers                                    ***
```

(the note goes to standard error; `Cyan Co` has no credit, so nothing is masked there).

### Through the API and the apps

A developer runs a report over HTTP as themselves (`POST /dbs/{db}/reports/{name}/run`, with `{"params": {...}, "format": "html"|"text"|"csv"|"pdf",
"width": N, "lines": N}`), reads one (`GET /dbs/{db}/reports/{name}`: the file and its parameters), lists them (`GET /dbs/{db}/reports`), checks a draft
(`POST /dbs/{db}/check` with `"kind": "report"`) and runs a file's generated report (`GET /dbs/{db}/files/{file}/report?format=`, `pdf` too). The answer is the document:
`text/html`, `text/csv`, `text/plain` or `application/pdf`; the masked-column notes come in the `X-Report-Notes` header. The HTML page is served with its own
content security policy - its style and nothing else, so no script can run in it. **A PDF** comes with `Content-Disposition: inline; filename="NAME.pdf"`
(the report's name), `X-Report-Records` and `X-Report-Pages`, and is the same file `wmv report run --as pdf` writes: the same grants, row scope, masking
(`***` in the file; the secret is not in it) and audit as the other formats, and the same bytes every time. The routes are in [api.md](api.md#reports).

**A user reaches a report only through an app.** The app lists it in its menu:

```
{"label": "My orders", "report": "orders", "scope_form": "mine"}
{"label": "All orders", "report": "orders_all"}
```

(an entry has exactly one of `form`, `query` and `report`; list a report once). The user then runs it at
`POST /dbs/{db}/apps/{app}/reports/{name}/run`, as themselves - their grants, masked fields masked, a sensitive read audited. The rule:

- the app must be one the person may use (published to them, apps on, not paused), and must list the report: otherwise it is `404`;
- with a **`scope_form`** - a form of the same app, also in its menu, on the file the report reads - the form's row scope (`where`, with `:me` and
  `:today`) is added to the report's query, so the report shows only the records the form shows;
- **without one** the report has no row scope: it shows what its query returns to this person, and they must be able to read every file the query
  reads. Give a report that lists other people's records only to an audience that may see them.

`wmv project deploy` refuses an app entry that names a report or a `scope_form` the project does not have, a `scope_form` that is not a form of the app's
own menu, and a report listed twice.

## Deploying, and what is checked

`reports/NAME.report.json` is deployed with `wmv project deploy PROJECT --db DB` like a form: the shape of the file is checked against its JSON Schema
(`format.*` codes, with line and column), then the report is checked against the catalog and the project. Each mistake is an error that names
where it is and what to write; nothing is deployed while there is one. `wmv report check PROJECT --db DB` runs the same checks and shows only the
reports' diagnostics; this report has eight mistakes:

```
{
"webmv": 1,
"title": "Orders with mistakes",
"data": {"query": "orders"},
"breaks": [{"field": "CUSTOMERS", "footer": [{"aggregate": {"fn": "sum", "field": "STATUS"}}]}],
"detail": [{"field": "AMOUNTT", "decimals": 2}, {"field": "DATE", "decimals": 2}, {"field": "AMOUNT", "format": "#,##0.00"}],
"nested": [{"group": "LINEZ", "detail": [{"field": "ITEM"}]}],
"report_footer": [{"text": "total {sum(AMOUNT"}]
}
```

```
wmv report check broken --db shop
```

```
error[report.unknown_column]: the data has no column AMOUNTT
 --> reports/mistakes.report.json:6:22
help: did you mean AMOUNT?
error[report.format]: decimals, thousands, currency and negative are for numbers, and date.short writes a date (the type is date)
 --> reports/mistakes.report.json:6:79
error[report.mask_string]: "#,##0.00" is a mask string, and a report takes no mask: write named options (decimals, thousands, negative, currency, fill, chars, align) or a named format (date.short, date.long, date.iso, time.short, time.iso, datetime.short, datetime.iso, money, number, percent, upper, lower), or a date pattern such as "dd mmm yyyy"
 --> reports/mistakes.report.json:6:113
help: write "decimals": 2, "thousands": true instead
error[report.interpolation]: a { is not closed (write {{ for a brace)
 --> reports/mistakes.report.json:8:28
error[report.unknown_column]: the data has no column CUSTOMERS
 --> reports/mistakes.report.json:5:22
help: did you mean CUSTOMER?
error[report.aggregate_text]: sum over STATUS (text): it needs a number column
 --> reports/mistakes.report.json:5:60
help: use count, min or max, or a number column
error[report.nested_group]: ORDERS has no group LINEZ (its groups: LINES)
 --> reports/mistakes.report.json:7:22
help: did you mean LINES?
error[report.nested_column]: ITEM holds several values per record (group LINES), so it does not belong in the lines of group LINEZ
 --> reports/mistakes.report.json:7:52
1 report(s) checked: 8 error(s), 0 warning(s)
```

Exit status 1; `--json` gives the same as data. `wmv project deploy` on it shows the same errors and stores nothing.

| Code | The mistake |
|---|---|
| `report.unknown_query` | `data.query` names a query the project does not have (and offers the nearest) |
| `report.query_invalid` | the tree or saved query does not resolve against the catalog (the query's own code and message) |
| `report.query_verb` | the query is not a LIST |
| `report.unknown_column` | a field, break, aggregate, formula or `{COLUMN}` names a column the query does not return (and offers the nearest) |
| `report.break_many` / `report.break_duplicate` | a break on a column with several values for each record / the same column twice |
| `report.natural_not_text` | `natural: true` on a break column that is not text (a `ref` column is its target's id, text, and is allowed) |
| `report.aggregate_text` | `sum`, `mean` or `running` over a text column |
| `report.aggregate_field` | an aggregate other than `count` with no field |
| `report.running_scope` | `running` outside the detail and nested bands |
| `report.nested_group` / `report.nested_duplicate` | a group the file does not have or that the query returns no column of / two nested bands of one group |
| `report.nested_column` | a nested band uses a column that holds the lines of another group |
| `report.formula` / `report.formula_groups` | a formula that does not read or works on text / mixes columns of two groups |
| `report.duplicate_name` | a computed column named like a column |
| `report.unknown_param` | `:name` or `{:name}` names a parameter that is not declared |
| `report.duplicate_param` / `report.param_default` | a parameter declared twice / a default that does not fit its type |
| `report.param_unused` | (warning) a declared parameter that nothing uses |
| `report.interpolation` | a brace that is not closed in a text |
| `report.page_outside` / `report.page_band_column` | `{page}` or a page element outside the page header and footer / a column in the page header or footer, which have no record |
| `report.format` | a format or a format option that does not fit the column's type, or does not read |
| `report.mask_string` | a `format` that is a mask string (`#,##0.00`, `DD MMM YYYY`): the message names the options and the named formats, and `help:` offers the rewrite |
| `report.width` | the widths of a row add up to more than 100 |
| `report.chart_band` / `report.chart_type` | a chart outside the report footer and the break footers / a type other than `bar`, `line`, `area`, `pie`, `scatter` |
| `chart.not_number` / `chart.many` | a chart's `y` (or a scatter `x`) that is not a number or a date / a column with several values per record |
| `report.chart_y` | a chart with no `y` (a pie with two `y` columns is a warning: it draws the first) |
| `chart.points`, `chart.masked`, `chart.negative` | at a run: more than 5,000 points / a masked column / a negative value in a pie |

## The command line

```
wmv report run --db DB NAME [--param NAME=VALUE]... [--user USER] [--as html|text|csv|pdf] [--out FILE] [--width N] [--lines N]
                [--font FAMILY] [--font-dir DIR]...
wmv report run --db DB --default FILE [...]
wmv report check PROJECT [--db DB] [--format json]
wmv report print --db DB NAME --printer PRINTER [--copies N] [--duplex] [--param NAME=VALUE]... [--user USER] [--wait SECONDS]
                  [--font FAMILY] [--font-dir DIR]... [--cups ADDR]
wmv report print --db DB --default FILE --printer PRINTER [...]
wmv report status --db DB --printer PRINTER JOB [--cups ADDR]
wmv report printers --db DB [--add QUEUE --name TEXT | --remove QUEUE | --options PRINTER] [--cups ADDR]
```

`run` works a report of the **live** deployment out and prints it, or writes it to `--out` (`pdf` needs it). `--default FILE` runs a file's generated report
instead. `print`, `status` and `printers` are described under [Printing](#printing); `--cups ADDR` is `127.0.0.1`, `::1` or `localhost`, with a port if it is not 631. `--user USER` runs it with that user's rights on the files; without it the run is local administration and sees every file (an
encrypted field is masked either way). Notes about the run (masked columns, a query `LIMIT` that cut the data) go to standard error. Like
`wmv query` and `wmv job`, it opens the database, so it is refused while `wmv serve` has it: the API is the way in then.

## Not built yet

Stages 1 and 2 are the list report, its PDF and its printing. Not here yet, in the order of the report design: **.ods** / **.odt** output; the **invoice and
statement** kind (one record for each page), **labels** and **letters** (mail merge); images, barcodes and QR codes and a sub-report (charts are built: bar, line, area, pie and scatter; heatmap, gauge, funnel and treemap are for the console's dashboards only); the
visual **band designer**; **scheduling and mailing** a report from a job; the reader's locale for dates and numbers; annotating a preview before
printing; the UI libraries of the studio design (UI5, ECharts), which are adopted but not used by the report page. A catalog change that would break a
deployed report is not yet refused at promotion as it is for forms.
