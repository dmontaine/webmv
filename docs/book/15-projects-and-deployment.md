Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 15. Projects and deployment

**Goal.** By the end of this chapter you keep the shop's programs, forms and saved queries as files in a folder under version control
(**git**), you check them before they reach the database, you put a new version in the database without disturbing anyone, you make it live,
and you go back to an older one when it is wrong.

**What you need.** A built `wmv`, `curl`, `jq`, `git`, and chapter 20's basics (a token, a request). For section 15.7 you also need the
idea of a role from [chapter 16](16-security-in-practice.md). The files of the chapter are in the folder `examples_bp`: the project
`ch15_shop`, the program `ch15_shop_totals/programs/shop_totals.bas`, and two changed files in `ch15_variants`.

**How the examples run.** As in chapter 20, every command block is run by a test, in order, in one scratch folder that holds a copy of
`examples_bp`; the folder of this chapter is `ch15`. A block that needs the server starts it with `start` and stops it with `stop`
(`examples_bp/ch15_lib.sh`; `a` sends one request with the token in the file `token`). The commands `check`, `deploy` and `promote`
that open the database files themselves run with the server stopped.

## 15.1 The source is files

In the old systems a program lived **in the database**: you edited it there and ran it there. There was one copy, and the only history
was the memory of the people who had worked on it.

In WebMV the **source of truth is a folder of files**, called a **project**. The database holds a *deployed copy*. This gives the
shop what every software team has: a history of every change, who made it and why, a way to go back, and a copy that is not in the
database.

A project is a folder with these parts:

```text
programs/*.bas          BASIC programs
forms/*.form.json       forms
apps/*.app.json         applications (a menu of forms and saved queries)
queries/*.query.json    saved queries
reports/*.report.json   reports (chapter 11)
files/*.file.json       the description of the database's files (the catalog), applied when a version is promoted
```

**The name of the file is the name of the thing.** `programs/order_price.bas` is the program `order_price`, and the subroutine inside
it must be called the same (WebMV checks). A `form` is named in an app by its file name without `.form.json`. A name is lower case
letters, digits and `_`; a file with another name (`Open-Orders.query.json`) is refused, never changed. The kind of a file is given by
its folder and its ending, and every JSON file starts with `"webmv": 1`, which says which version of the format it is written in.

**Try it.** Look at the files of `examples_bp/ch15_shop` (the next section lists them). Which program is named by which file?

## 15.2 The shop project

Four files: one program, one saved query, one form and one app. First the program. It is a subroutine that anyone may call through
the API (`api` at the end of its first line). Given an order's id and a tax rate it returns the order's amount with tax. It reads the
field by name, `rec.AMOUNT`: a program is checked against the database's catalog when it is deployed, so a misspelt field stops
the deploy.

```text
// Chapter 15, section 15.2: the amount of an order with tax added
subroutine order_price(order_id as text, rate as number, total as number out) api
if not has(ORDERS, order_id) then
   total = 0
   return
end if
rec = read(ORDERS, order_id)
total = round(rec.AMOUNT * (1 + rate), 2)
return
end
```

The **saved query** (chapter 5) lists the open orders above an amount that a person gives. The `:min` is a parameter, a value that is
given when the query is run:

```text
{
  "webmv": 1,
  "title": "Open orders over a minimum",
  "sentence": "LIST ORDERS CUSTOMER.NAME ORDER_DATE AMOUNT WHERE STATUS = \"OPEN\" AND AMOUNT >= :min BY AMOUNT DESC",
  "params": [ { "name": "min", "type": "number", "required": true, "label": "Smallest amount" } ]
}
```

The **form** (chapter 8) lets a person read, add and change orders (and not delete them), shows the customer's name beside the customer
code, and starts every new order as `OPEN`:

```text
{
  "webmv": 1,
  "title": "Orders",
  "file": "ORDERS",
  "allow": ["read", "create", "update"],
  "list": { "columns": ["CUSTOMER", "ORDER_DATE", "AMOUNT", "STATUS"], "sort": [{ "field": "ORDER_DATE", "desc": true }], "filters": ["STATUS"] },
  "sections": [ { "title": "Order", "fields": [
    { "field": "CUSTOMER", "widget": "lookup", "label": "Customer" },
    { "ref": "CUSTOMER.NAME", "label": "Customer name" },
    "ORDER_DATE", "AMOUNT", { "field": "STATUS", "help": "OPEN or PAID" } ] } ],
  "defaults": { "STATUS": "OPEN" }
}
```

The **app** (chapter 8) is a menu with two entries, the form and the query:

```text
{
  "webmv": 1,
  "title": "Sales",
  "menu": [ { "label": "Orders", "form": "orders" }, { "label": "Open orders", "query": "open_orders" } ]
}
```

To work along, you need a database for the project to be checked against. It has a file of customers and a file of orders, a
developer `alice` and a token with the scopes `read`, `create`, `update` and `run`. The commands are those of chapters 14 and 20, with made-up
data. The server is started for a moment to put in three records, and stopped.

```wmv-run
mkdir ch15 && cd ch15
mkdir -m 700 data
printf '%s\n' 'ShopPass-4711-xx' > pw.txt
wmv db create shop --data-dir data
wmv user add alice --display "Alice Example" --password-file pw.txt --data-dir data
wmv user role alice developer --db shop --data-dir data
wmv user api alice on --data-dir data
wmv db api shop on --data-dir data
wmv catalog define CUSTOMERS --data-dir data --db shop
wmv catalog field CUSTOMERS NAME --pos 1 --type text --data-dir data --db shop
wmv catalog define ORDERS --data-dir data --db shop
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS --pos 1 --data-dir data --db shop
wmv catalog field ORDERS ORDER_DATE --pos 2 --type date --data-dir data --db shop
wmv catalog field ORDERS AMOUNT --pos 3 --type 'number(2)' --data-dir data --db shop
wmv catalog field ORDERS STATUS --pos 4 --type text --data-dir data --db shop
wmv token create --user alice --db shop --role developer --scopes read,create,update,run --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token
. ../examples_bp/ch15_lib.sh
start
a -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zürich Bikes"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -r .id
a -X PUT -H 'If-None-Match: *' -d '{"fields":{"CUSTOMER":"C1001","ORDER_DATE":"2026-04-01","AMOUNT":"100.00","STATUS":"OPEN"}}' http://localhost/api/v1/dbs/shop/files/ORDERS/records/O1 | jq -r .id
a -X PUT -H 'If-None-Match: *' -d '{"fields":{"CUSTOMER":"C1001","ORDER_DATE":"2026-04-09","AMOUNT":"250.50","STATUS":"PAID"}}' http://localhost/api/v1/dbs/shop/files/ORDERS/records/O2 | jq -r .id
stop
```

```output
made master key file data/system.master (a development convenience: keep it apart from the data)
created database shop
created user alice
alice is developer of shop
api access of alice is on
API tokens in shop are on
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"ORDERS","keyspace":41,"catalog_version":3,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":4,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":2,"pos":2,"catalog_version":5,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":3,"pos":3,"catalog_version":6,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":4,"pos":4,"catalog_version":7,"affected_programs":[]}
C1001
O1
O2
```

Why is the server stopped again? A database has one owner at a time. The commands `check`, `deploy` and `promote` of this chapter
open the database files themselves, so run them with the server stopped. (On an installed system, while the service runs, a person
does the same acts in the studio or through the API; this chapter says where.)

Copy the project folder, so that you can change it:

```wmv-run
cd ch15
cp -r ../examples_bp/ch15_shop shop-project
cd shop-project
find . -type f | sort
```

```output
./apps/sales.app.json
./forms/orders.form.json
./programs/order_price.bas
./queries/open_orders.query.json
```

**Try it.** Which of the four files names another file of the project? (Look for a word that is the file name of another.)

## 15.3 git in ten minutes

**git** is a program that keeps the history of a folder. You tell it when a set of changes is complete, with a short message, and it
remembers the whole folder at that moment. That moment is a **commit**. The folder that git watches, with its history, is a
**repository**. You can ask it what changed since the last commit, go back to any commit, and see who made each change. It never
needs a server: the history is in a hidden folder named `.git` inside the project.

You need to know six commands. First tell git who you are (once for this project). `git init` makes the repository, and `-b main`
names its main line of history `main`. Then **add** what you want in the next commit, and **commit** it with a message that says
*why*. `git log` lists the commits (here only the message of each: `--format='%s'`). `git status --short` lists what has changed since
the last commit, and prints nothing now: nothing has.

```wmv-run
cd ch15/shop-project
git init -q -b main
git config user.name "Alice Example"
git config user.email "alice@example.com"
git add .
git commit -q -m "The shop project: one program, a saved query, a form and an app"
git log --format='%s'
git status --short
```

```output
The shop project: one program, a saved query, a form and an app
```

The two other commands you will use in this chapter are `git diff` (show what changed, line by line) and `git restore FILE` (throw
away the changes of one file and go back to the last commit).

**Try it.** Change one word in `programs/order_price.bas`'s first line (a comment), and run `git status --short` and `git diff`. Then
`git restore programs/order_price.bas`, and `git status --short` again.

## 15.4 Check before you deploy

`wmv project check` does what a deploy would do, and stores nothing. It compiles every program. It reads every JSON file and checks it against
its schema. And when you give it the database with `--db`, it checks the files against the **catalog**: that each field, file and
reference they name exists, and that a query's words mean something.

```wmv-run
cd ch15
wmv project check shop-project --db shop --data-dir data; echo "exit $?"
```

```output
1 program(s), 3 file(s) checked: 0 error(s), 0 warning(s)
exit 0
```

Now break something. Change `STATUS` to `STATUZ` in the sentence of `queries/open_orders.query.json`. In an editor you would change the
word; the book's folder `ch15_variants` holds the changed file, so that the example can be run by anybody: copy it over the query. Git
shows the change as a difference, and the check refuses it, with the exit status 1:

```wmv-run
cd ch15
cp ../examples_bp/ch15_variants/open_orders_misspelt.query.json.txt shop-project/queries/open_orders.query.json
(cd shop-project && git diff)
wmv project check shop-project --db shop --data-dir data; echo "exit $?"
```

```output
diff --git a/queries/open_orders.query.json b/queries/open_orders.query.json
index 82043b3..1921831 100644
--- a/queries/open_orders.query.json
+++ b/queries/open_orders.query.json
@@ -1,6 +1,6 @@
 {
   "webmv": 1,
   "title": "Open orders over a minimum",
-  "sentence": "LIST ORDERS CUSTOMER.NAME ORDER_DATE AMOUNT WHERE STATUS = \"OPEN\" AND AMOUNT >= :min BY AMOUNT DESC",
+  "sentence": "LIST ORDERS CUSTOMER.NAME ORDER_DATE AMOUNT WHERE STATUZ = \"OPEN\" AND AMOUNT >= :min BY AMOUNT DESC",
   "params": [ { "name": "min", "type": "number", "required": true, "label": "Smallest amount" } ]
 }
error[query.invalid]: query.unknown_word: STATUZ is not a field or relationship of ORDERS
 --> queries/open_orders.query.json:4:66
help: did you mean STATUS?
1 program(s), 3 file(s) checked: 1 error(s), 0 warning(s)
exit 1
```

The message names the file, the line and the column, the mistake, and a suggestion. `--format json` gives the same findings as data, one
object for each, for an editor or a program. Then undo the mistake with git, and check again:

```wmv-run
cd ch15
wmv project check shop-project --db shop --format json --data-dir data | jq -c '.diagnostics[]'
(cd shop-project && git restore queries/open_orders.query.json && git status --short; echo "clean")
wmv project check shop-project --db shop --data-dir data; echo "exit $?"
```

```output
{"file":"queries/open_orders.query.json","line":4,"column":66,"code":"query.invalid","severity":"error","message":"query.unknown_word: STATUZ is not a field or relationship of ORDERS","fix":"did you mean STATUS?"}
clean
1 program(s), 3 file(s) checked: 0 error(s), 0 warning(s)
exit 0
```

Without `--db` the check cannot look at the catalog, and **says so** with a warning, so that a clean answer is never mistaken for more
than it is:

```wmv-run
cd ch15
wmv project check shop-project; echo "exit $?"
```

```output
warning[check.no_catalog]: no database was named, so nothing was checked against its catalog (files, fields, types, paths, queries)
 --> project:1:1
1 program(s), 3 file(s) checked: 0 error(s), 1 warning(s)
exit 0
```

The same check is behind the API (`POST /api/v1/dbs/shop/check` with `"kind":"project"`) and behind the deploy of the next section, so a project that
passes `wmv project check --db` is a project that can be deployed.

**Try it.** Break a program instead: rename the subroutine in `programs/order_price.bas` to `order_prise`. Read the message. Which rule
of section 15.1 did you break?

## 15.5 Deploy: a candidate, then live

`wmv project deploy` checks the **whole** project and, only if everything is right, stores it in the database as a new numbered
**version**, called a **candidate**. If anything is wrong, nothing is stored.

A candidate **runs for nobody**. Only one version of a database is **live** at a time, and every run uses it: calls to API
subroutines, jobs, computed fields, and every application. **Promote** makes a version live, **atomically**: a run that began
earlier finishes on the version it began with; every run that begins afterwards uses the new one; programs, jobs and apps switch together.

```wmv-run
cd ch15
wmv project deploy shop-project --db shop --data-dir data
wmv deployment promote 1 --db shop --data-dir data
```

```output
deployed version 1 as a CANDIDATE: 1 programs, 3 files. It is not live: nothing changed for anyone else.
To make it live: wmv deployment promote 1 --db shop
version 1 is live now (was 0): 5 added, 0 removed, 0 changed, 1 app(s) affected
```

The last line says what changed compared with what was live before (here nothing was): how many things were added, removed and
changed, and how many apps' reach changed. Promoting is **a person's decision, not a developer's reflex**. An administrator in admin
mode does it (chapter 16), or `wmv deployment promote` as root or the service's user on the server (it needs no admin mode, and is audited), or
a developer in the studio, only where the administrator has turned on the database setting `developers_promote` (off as delivered).
**A token never promotes, and neither does an AI agent**. That is why deploy and promote are two steps.

**Try it.** Run `wmv project deploy` again with no change. What version number does it make? ([api.md](../api.md) says how many versions are kept.)

## 15.6 Try a candidate; change and deploy again

A developer may run a candidate before it is live. Add `?version=N` to a call; it runs as that developer, and is never shown to users.
Add a second program to the project first. `shop_totals` adds up every open order. Copy it in, commit it, check and deploy:

```wmv-run
cd ch15
cp ../examples_bp/ch15_shop_totals/programs/shop_totals.bas shop-project/programs/shop_totals.bas
(cd shop-project && git add . && git commit -q -m "Add shop_totals, which runs with its author's rights" && git log --format='%s')
wmv project check shop-project --db shop --data-dir data
wmv project deploy shop-project --db shop --data-dir data
```

```output
Add shop_totals, which runs with its author's rights
The shop project: one program, a saved query, a form and an app
2 program(s), 3 file(s) checked: 0 error(s), 0 warning(s)
deployed version 2 as a CANDIDATE: 2 programs, 3 files. It is not live: nothing changed for anyone else.
To make it live: wmv deployment promote 2 --db shop
```

The program (section 15.7 explains its second line):

```text
// Chapter 15, section 15.7: the sum of every open order, whoever asks
subroutine shop_totals(open_total as number out) api runs as developer
open_total = 0
select ORDERS
loop
   readnext id else exit loop
   if not has(ORDERS, id) then
      continue loop
   end if
   rec = read(ORDERS, id)
   if rec.STATUS = 'OPEN' then open_total += rec.AMOUNT
repeat
return
end
```

Start the server and look at the versions (`jq` shortens the answer). The states are `live` (what every run uses), `candidate` (stored,
newer than the live one, never live), `previous` (was live once) and `superseded` (older than the live one, never promoted). Then call
`order_price` for order `O1` (amount 100.00) with a tax rate of 0.2, first as the candidate, then as the live version (a plain call
needs the `run` scope; the body names the arguments in `args`; `out` holds the program's `out` parameters, named in capitals, and
`output` what it printed). Last, promote version 2. The server may run for this one, as `promote` goes to it on its administration
socket (as the owner of the data folder here, as root or the service user on a real machine):

```wmv-run
cd ch15
. ../examples_bp/ch15_lib.sh
start
a http://localhost/api/v1/dbs/shop/deployments | jq -c '.items[] | {version,state}'
a -X POST -d '{"args":{"order_id":"O1","rate":0.2}}' "http://localhost/api/v1/dbs/shop/call/order_price?version=2"
a -i -X POST -d '{"args":{"order_id":"O1","rate":0.2}}' "http://localhost/api/v1/dbs/shop/call/order_price" | grep -E '^(HTTP|\{)'
wmv deployment promote 2 --db shop --data-dir data
stop
```

```output
{"version":2,"state":"candidate"}
{"version":1,"state":"live"}
{"out":{"TOTAL":120},"output":""}
HTTP/1.1 200 OK
{"out":{"TOTAL":120},"output":""}
version 2 is live now (was 1): 1 added, 0 removed, 0 changed, 0 app(s) affected
```

**Try it.** Call `shop_totals` in the same way (`"args":{}`). Order `O1` is open, `O2` is paid. What is `OPEN_TOTAL`?

## 15.7 Trust: programs that borrow rights

The second line of `shop_totals` ends with `runs as developer`. Normally a program runs **with the rights of the person who calls it**,
so it can read only what that person can read. A program with `runs as` runs with the rights of the **role** it names, whoever calls
it. That is **definer rights**. It lets a person who may only *run* the program, for example a clerk who uses an application, reach a
total without being given access to every order. It is also the strongest thing a program can have, so WebMV does not let it work until
an administrator has read the program and **trusted** it. (The word *approval* is kept for something else: a person approving what an
AI agent asked to do, chapter 14.)

The trust is of **the source**, not of a version: it names the program and the digest (a fingerprint) of its text. The first command
lists the programs and their state. The columns are the program, its kind, the role it runs as (`-` for none), the digest, and the
trust. `order_price` has no role to trust. Read `shop_totals`; when you are sure it does what it says, trust **that digest**
(the `awk` takes it from the list). Then list again and call the program:

```wmv-run
cd ch15
. ../examples_bp/ch15_lib.sh
start
wmv trust --list --db shop --data-dir data
H=$(wmv trust --list --db shop --data-dir data | awk '$1=="shop_totals"{print $4}')
wmv trust shop_totals --db shop --digest $H --definer --data-dir data
wmv trust --list --db shop --data-dir data
a -X POST -d '{"args":{}}' "http://localhost/api/v1/dbs/shop/call/shop_totals"
stop
```

```output
order_price	subroutine	-	f78a04d5f023c2f64d7c5e00cdbe6ed77bb8c30b1e783e8f854d59ff55c5e889	not trusted
shop_totals	subroutine	developer	709684aa737a2df26d08bdb0a554aef48c8f5c327c5d81b82bfea958a4b29659	not trusted
trusted shop_totals (709684aa737a2df26d08bdb0a554aef48c8f5c327c5d81b82bfea958a4b29659)
order_price	subroutine	-	f78a04d5f023c2f64d7c5e00cdbe6ed77bb8c30b1e783e8f854d59ff55c5e889	not trusted
shop_totals	subroutine	developer	709684aa737a2df26d08bdb0a554aef48c8f5c327c5d81b82bfea958a4b29659	trusted
{"out":{"OPEN_TOTAL":100},"output":""}
```

(Alice is a developer, so this call works with or without the trust; what the trust gates is the extra rights, for a caller who
has fewer. This chapter does not run such a caller.) Now the point of "the source". Change the **first line** of `shop_totals.bas`, only
a comment. In an editor you would type it; the book's folder `ch15_variants` holds the changed file. Commit, deploy and promote it as
version 3, and list the trust:

```wmv-run
cd ch15
cp ../examples_bp/ch15_variants/shop_totals_v3.bas.txt shop-project/programs/shop_totals.bas
(cd shop-project && git diff && git add . && git commit -q -m "Say in shop_totals whose rights it uses" && git log --format='%s')
wmv project deploy shop-project --db shop --data-dir data
wmv deployment promote 3 --db shop --data-dir data
wmv trust --list --db shop --data-dir data
```

```output
diff --git a/programs/shop_totals.bas b/programs/shop_totals.bas
index 4799320..f81ed8f 100644
--- a/programs/shop_totals.bas
+++ b/programs/shop_totals.bas
@@ -1,4 +1,4 @@
-// Chapter 15, section 15.7: the sum of every open order, whoever asks
+// Chapter 15, section 15.7: the sum of every open order, whoever asks, with the developer's rights
 subroutine shop_totals(open_total as number out) api runs as developer
 open_total = 0
 select ORDERS
Say in shop_totals whose rights it uses
Add shop_totals, which runs with its author's rights
The shop project: one program, a saved query, a form and an app
deployed version 3 as a CANDIDATE: 2 programs, 3 files. It is not live: nothing changed for anyone else.
To make it live: wmv deployment promote 3 --db shop
version 3 is live now (was 2): 0 added, 0 removed, 1 changed, 0 app(s) affected
order_price	subroutine	-	f78a04d5f023c2f64d7c5e00cdbe6ed77bb8c30b1e783e8f854d59ff55c5e889	not trusted
shop_totals	subroutine	developer	55ca12b7bd29c38901f9f992cf6f995490e4599f127edee9738798be8a0af93d	trust is of an older source
```

The new text has a new digest, so the old trust **does not carry over**: "trust is of an older source". A program with definer
rights cannot be changed quietly after it was read. The trust was given to a digest and is kept: if the old text comes back
(next section), the trust is valid again. **Withdrawing** a trust takes effect at the next call, whatever version is live:

```wmv-run
cd ch15
wmv deployment promote 2 --db shop --data-dir data
wmv trust --list --db shop --data-dir data
wmv trust --withdraw shop_totals --db shop --data-dir data
wmv trust --list --db shop --data-dir data
```

```output
version 2 is live now (was 3): 0 added, 0 removed, 1 changed, 0 app(s) affected
order_price	subroutine	-	f78a04d5f023c2f64d7c5e00cdbe6ed77bb8c30b1e783e8f854d59ff55c5e889	not trusted
shop_totals	subroutine	developer	709684aa737a2df26d08bdb0a554aef48c8f5c327c5d81b82bfea958a4b29659	trusted
withdrew the trust of shop_totals
order_price	subroutine	-	f78a04d5f023c2f64d7c5e00cdbe6ed77bb8c30b1e783e8f854d59ff55c5e889	not trusted
shop_totals	subroutine	developer	709684aa737a2df26d08bdb0a554aef48c8f5c327c5d81b82bfea958a4b29659	not trusted
```

Two more rules. **Access to the operating system** (`os`: reading and writing files outside the database; a program can never run a
command) is trusted the same way, by the digest, with the paths it may reach (`--os PATH[:rw]`); the work is done by a separate,
confined helper process that can reach only those paths and no network or socket (security.md, "OS access"). And an AI agent can never call a program that has
definer rights (chapter 14). Chapter 16 says who may trust.

**Try it.** Trust the digest of version 2 again (`wmv trust --list`, then `wmv trust shop_totals ... --definer`). Then change
version 3's first line back, deploy it as version 4, and look at the list. Is the program trusted? Why?

## 15.8 Roll back, and pull

**Rolling back is promoting an older version.** Version 3 was live, and the last step of the previous section promoted version 2: that
was a rollback, and the line said so: `version 2 is live now (was 3)`. The live version and the last 10 others are kept; older ones are
deleted (the setting `deployments_keep`). Naming a version that is not kept is refused.

The opposite way is **pull**. It writes the **live** version of a database back to a folder, as files. This is for a system that was
changed in the studio, for a new machine, and for finding out what is really live. The pulled files are version 2, and the project
folder has version 3's change in its first line: `diff` finds the only difference. A pull also writes the catalog back, one file for each
file of the database, as `files/NAME.file.json`; the project of this chapter has none, so `-x files` leaves that folder out of the
comparison, and `-x reports` leaves out the empty folder for reports that the pull makes. If your project and the live version differ, you now see where.

```wmv-run
cd ch15
wmv deployment promote 9 --db shop --data-dir data; echo "exit $?"
wmv project pull pulled --db shop --data-dir data
find pulled -type f | sort
diff -r pulled shop-project -x .git -x files -x reports; true
```

```output
wmv deployment promote: there is no version 9 (versions kept: the live one and the last 10)
exit 1
pulled version 2: 2 programs, 3 files, 2 file declarations into pulled
pulled/apps/sales.app.json
pulled/files/customers.file.json
pulled/files/orders.file.json
pulled/forms/orders.form.json
pulled/programs/order_price.bas
pulled/programs/shop_totals.bas
pulled/queries/open_orders.query.json
diff -r -x .git -x files -x reports pulled/programs/shop_totals.bas shop-project/programs/shop_totals.bas
1c1
< // Chapter 15, section 15.7: the sum of every open order, whoever asks
---
> // Chapter 15, section 15.7: the sum of every open order, whoever asks, with the developer's rights
```

**Try it.** Pull into a new folder, `git init` it, commit, and compare with `shop-project` using `git diff --no-index`.

## 15.9 What an agent adds to this

An AI agent (chapter 14) with the `deploy` scope may call `check` and `deploy_candidate`. `check` is a read, and
stores nothing. `deploy_candidate` asks for a **candidate** version, and **never promotes**: a person approves it in the studio, in
a box that shows the version number and what is added, changed or unchanged for each file; and the approval is refused if the
live version has moved since the agent asked. Then a person, not the agent, promotes. The loop is the one you have just done by hand:
check, deploy a candidate, try it, promote, and roll back if it is wrong.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.**
>
> - **The program is a file, not a record in `BP`.** In the old systems the editor wrote into the database, and `BASIC` and `CATALOG`
>   made it runnable. Here the file is the truth and the database holds a copy that was checked as a whole. A history of changes,
>   comparison and review, which the old systems could not do, come from git.
> - **Nothing is `CATALOG`ed by hand and nothing is a global name.** A project is deployed as one version, and all its programs, forms
>   and queries switch together. There is no half-updated system.
> - **There is no `COMPILE` that fails on one program while the others run the old code.** A deploy checks the whole project first;
>   nothing is stored if any file is wrong.
> - **"I'll fix it on the live system" has a safe form.** Pull the live version, change it, check, deploy as a candidate, try it, promote.
>   And rolling back is one command.
> - **A program that borrows rights has a name, a role and a trust.** An old program that gave the user an account's rights, or that
>   ran with someone's login, had no visible record of it.

## Summary

- The source of truth is a folder of files: `programs/`, `forms/`, `apps/`, `queries/`, `reports/` and `files/`. The file name is the name.
- git keeps the history: `git init`, `git add`, `git commit`, `git log`, `git diff`, `git restore`.
- `wmv project check DIR --db DB` checks everything a deploy would, and stores nothing. Without `--db` it says what it did not check.
- `wmv project deploy` stores a candidate version; it changes nothing for anyone. `wmv deployment promote N --db DB` makes version N live, atomically, and
  promoting an older version is the rollback. A token and an AI agent never promote.
- A program with `runs as` or `os` access is trusted by the digest of its source. A changed source needs trusting again.
- `wmv project pull` writes the live version back to files.

## Exercises

1. A project has `programs/total.bas` that begins `subroutine order_total(...)`. What does `wmv project check` say, and what are two ways to fix it?
2. You deployed version 4 and promoted it, and then found a bug. What is the fastest safe step, and what do you do afterwards to fix
   the bug without losing the history?
3. You made version 5 and nobody has promoted it. A colleague asks: "Is it in use?" Which command or request shows the state of each
   version, and what state does version 5 have?
4. An administrator trusted `shop_totals`. A developer then adds a comment to its first line and deploys. Is the new text trusted?
   What does `wmv trust --list` say?

Answers: [appendix A](appendix-a-answers.md).

*Next: [chapter 16, security in practice](16-security-in-practice.md).*
