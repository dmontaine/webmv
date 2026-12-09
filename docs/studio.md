Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# The studio: using applications, building reports, working in a sheet

The studio is the web console grown up. It is one web application served by WebMV, and it does nothing a person could not do through
the API ([api.md](api.md)): a page adds no access, and the server is the wall. This page is for the people who use it. It covers
the first pages of the studio: **your applications and their forms**, the **report builder** and the **sheet view of a file** (the
last two are for developers), the **approvals** of AI agents' requests, and the **administration pages** (People, My access,
Activity, System). What administration does to security is in [security.md](security.md).

Open the console in a browser and sign in. The tabs along the top are the same on every page: **Databases**, **Applications**,
**Tokens**, **My access**, and **People**, **Activity** and **System**, which are for administrators: shown to everyone, greyed with
the reason (hold the pointer over one) until you are an admin in admin mode.

**Times** are shown in your own time zone with the zone named (`2026-11-23 11:15:30 GMT+1`); hold the pointer over one for the exact
ISO time in UTC.

## Keys, menus and the finder (the same on every page)

Every page has a **menu bar** under the title (File, Edit, View, Go, Help). Everything a page can do is in its menus, and the menus,
the keys, the right-click menu, the help panel and the finder are all made from one list of actions that the page declares. So they
cannot disagree.

| Key | Does |
|---|---|
| **Ctrl+Shift+P** or **/** | the **action finder**: type a few letters of what you want to do, press Enter |
| **F1** or **?** | **help**: every action of this page with its keys and what it does |
| **Ctrl+S** | save (on a form) |
| **Esc** | cancel: close a box, or leave a form without saving |

A key typed into a text box is typing: `/` and `?` only work when the cursor is not in a box. An action that is not available now is
**shown, not hidden**, with the reason beside it ("You may not change this record"), in the menus and in the finder.

The studio never binds a key the browser owns (Ctrl+W, Ctrl+N, Ctrl+T, F5, F12 and the like), so the browser keeps working as you
expect. Ctrl+S and Ctrl+Shift+P are taken on purpose; the page stops the browser from saving the page itself.

**What is confirmed.** Only what cannot be undone, what is wide, or what changes privilege: deleting a record, running a bulk
change. The box shows the exact action in plain words (and, for experts, the request itself) and **Cancel is the default button**:
pressing Enter does not run it. An ordinary save is not confirmed: the record keeps its version, and a clash shows both versions.

## Your applications

An administrator publishes an **application** to you ([security.md](security.md)). Your **home** (the *Applications* tab, and a
database's own page) lists the applications published to you. An application is a menu of **forms** and **reports**.

### A form

Open a form from the application's menu. You first see its **list**, a **table**:

- **Search** looks in the form's text fields.
- **Sort**: click a column heading: ascending, descending, then none; **Shift+click** adds a further key (up to four; ties are broken by
  the record's id, so a page never repeats or skips a row). **Filter**: the small arrow in a heading opens that column's filter, with the
  conditions its type has (is, contains, starts with, is between, is one of, is empty, is not empty); **Pick from values** lists the
  column's own values with how many records each has. Every filter shows as a **chip** you remove with its x, and one button removes all.
  Only the fields the form shows can be sorted or filtered by (the server refuses any other, so no hidden field can be probed): a hidden,
  masked or encrypted column has no sort and no filter, a column with several values per record filters but does not sort.
  A **text** column has a second small button, **#**, in its heading: *Sort naturally (2 before 10)*. It sorts that column with the runs
  of digits compared by value (`file2` before `file10`, `v1.9` before `v1.10`), and the button stays pressed while it is on; a saved view
  keeps it. A column whose field is marked `natural` in the catalog sorts that way with no button needed. A form's project file may
  open its list sorted: `"list": {"sort": [{"field": "part", "natural": true}, {"field": "due", "desc": true}]}` - `natural` (default
  `false`) is for a text field only (`wmv project check` says `form.list_natural` for any other), and a list opened with no sort of
  its own of the address starts in that order.
- **How many.** The heading says "1,234 records" when the server counted exactly (up to 100,000, a setting) and shows a real scroll bar
  for all of them. Above that it says "More than 100,000 records - filter to narrow": the scroll bar is gone (it would lie), the list is
  shown **a page at a time** with *Previous page* and *Next page*, and a **seek** - go to the first row at or after a value of the sort
  column - is the way to jump. The count is never a guess.
- **Scroll or pages.** *Show pages* (Alt+M) switches an exactly counted list to one page at a time with page numbers ("Page 2 of 25"),
  the easier way for a screen reader; the choice holds while the studio stays open (it keeps nothing in the browser's storage). On a phone the list is always **cards**, a page at a time;
  press and hold a card to select it.
- **Columns** (Alt+K): show or hide a column, move it earlier or later, set its width, and keep the first columns in view while the table
  scrolls sideways. Drag the edge of a heading to resize it (on the keyboard: Alt+Shift with the left or right arrow on a heading). Your
  layout is kept for you, per list.
- **Saved views**: a named filter, sort, search and set of columns. *Save this view* keeps it for you; a developer may tick *For everyone
  who uses this application*, and such a view appears for everyone, marked "shared".
- **The keyboard.** The table is one tab stop. Arrow keys move between cells; Home and End go to the first and last cell of the row,
  Ctrl+Home and Ctrl+End to the first and last row; Page Up and Page Down move a screenful; **Enter** opens the record (on a heading it
  sorts); **Space** selects a row (Shift with an arrow extends the selection, Ctrl+A selects the loaded rows, Esc clears it); Alt+Down on
  a heading opens its filter. In a right-to-left language the left and right arrows swap.
- If someone else changes the list while you look, the table says **"The list changed. Refresh ..."**; it never renumbers rows under you,
  and the row you are on is never replaced. A list kept for you that has expired is read again and you stay on the same record.
- **New record** opens an empty form (if the form lets you add records). Right-click a row (or use *Open record* in the File menu) to open it.

(Editing in the table, selections acted on, totals and break rows in the page, live updates and printing come later; the server already
sends totals and break rows, see [api.md](api.md).)

A **record form** is made from the application's frozen form: its fields with their labels and help text, the right kind of box for
each type (text, number, yes/no, date, a choice, a lookup), and a table for each **group** of fields that belong together (lines of
an order). A field you may not change is greyed; a **masked** field shows `***` and is never sent back. **Rules** of the form
(show, hide, require, read only when another field has a value) act as you type; the server checks them again when you save.

- A field that points at another file (a **ref**) offers matching records as you type.
- A group is a table: **+ line** adds a line, **x** removes one. A group is saved **whole** (every column, the same number of lines).
- **Save** (Ctrl+S) sends only the fields you changed.
- Under the title the form says **when and by whom the record was last saved**, in plain words: "Last saved 2026-11-23 11:15:30 GMT+1 by
  dev1", in your own time zone (the person, never a token; blank for a new record, and when the audit trail no longer shows the write).
- A field the catalog gives a short list of **allowed values** is a select box of them, and one the catalog marks **required** is
  starred. A field the server will not take a write of (read only, masked, reached through a ref) is greyed because the server says
  so, not because the page guessed.

**If someone else saved first**, the form shows an **edit conflict**: both versions, field by field. *Use their version* loads
theirs and drops your changes; *Keep mine and overwrite* saves your changed fields over theirs (their other fields stay);
*Cancel* leaves it open. Nothing is lost silently.

**Delete** asks first; Cancel is the default.

Everything a form shows is **text**: a value or a label that looks like markup (`<b>`, `<script>`) is shown as the characters it is
made of and never runs.

#### A form laid out in controls

A developer may write a form with **`controls`** ([api.md](api.md#the-file-formats)) instead of `sections`: sections with headings, **tabs**,
**columns** (2 to 4), fields, groups, words, buttons and (empty, for now) computed values, each placed on a grid of four columns. What
changes is the layout; the fields, rules, saving and conflicts are the ones above.

- **Anchors.** A control says how much room it takes on a tablet and on a desktop (one to four of the four columns; two controls of two
  columns sit side by side), whether it takes the rest of its row, and whether it is hidden on a phone. A phone always stacks the controls,
  one under the other, full width. A control with no anchor is full width, as in any other form.
- **The keyboard** goes through the controls in the order the form lists them, whatever the screen's width; a control hidden on a phone is
  not in the phone's tab order. **Tabs** are one tab stop: the arrow keys (and Home and End) move between the tabs, and the panel of the
  chosen tab shows.
- **Buttons** do what they say - Save, Cancel, New record, Delete, Previous record, Next record - and only where the form lets you (a
  Save button of a read-only form is greyed). Previous and Next go to the record before or after this one in the list's order.
- A control whose field you may not read is not on the page; a hidden field shows nothing. A **fragment** (a shared list of controls kept
  in `fragments/NAME.fragment.json`) is part of the form like the controls written in it.

## The Project page (developers)

*Databases > a database > Project* shows everything the live version of the database holds as **one tree**: *Files* (each with its fields,
refs and indexes), *Forms* (each with its controls), *Reports* (bands and their elements), *Queries*, *Dashboards* (tiles), *Programs*,
*Apps*, *Jobs*, *Diagrams* and *Fragments*. It is the way in to the project; the list of files and their records is one step away on the
same page. The keyboard does what the pointer does: **Up** and **Down** move through the tree, **Right** opens a branch (and goes into it),
**Left** closes it (and goes up), **Enter** opens the editor of the node (the page of a file, a report, a dashboard or an app; for what has
no page of its own yet, the details beside the tree), **U** asks where a field is used.

**Where is it used?** On a field or a ref, the button (or U) lists the forms (the control or section that shows it, its row scope and rules),
saved queries, reports, dashboards, programs and formulas of the live version that name it, each a link - the question to ask before a field
is renamed or dropped. It is the answer of `GET /dbs/{db}/project/uses` ([api.md](api.md#the-project-explorer-the-tree-and-where-a-field-is-used));
a developer whose grant does not reach the file is told so and shown nothing. An AI agent asks the same with the tools `get_project_tree` and
`get_project_uses`.

### A report of an application

A saved query of the application asks for its parameters (typed in the box), runs under your own rights, and shows a table. *Export
CSV* saves the whole answer.

## The form designer

For developers. *Project > Forms > a form > Design the form* (or the address `#/db/DB/project?node=form/NAME`) opens the form on a canvas;
*Project > Forms > New form* starts one over a file, with one control for each field of the file (a group once, as a table). The form
is closed until you say otherwise: it only reads until you tick *Create*, *Change* or *Delete* under the form's properties. A form that
is still written with `sections` opens written with controls, and the page says so.

The page has the **palette** (the fields of the form's file first, each as the control that suits it: a field, or one *table* for a
group, a ref and the fields of its target as read-only paths; then the containers - section, tabs, tab, columns - and the other kinds:
table, button, words, computed value, and the fragments of the project; *lookup* and *list lookup* are greyed and say they come in round
W2d, a control's events say W2c), the **canvas** (the form as an outline of nested controls), the **properties** of the selected control
and, below them, **the changes** since the live version, **the problems** and **the preview**. Nothing is stored until you press *Save*.

**Dragging.** Drag a field from the palette onto the canvas, or a control to another place: a line or a frame shows where it will land
(before, after, or inside a container), and Escape gives it up. A drop the kinds do not allow (a field inside *tabs*, which holds tabs
only) is not made. A click on a palette entry adds the control after (or, in a container, inside) the selected one. A new control's id is
made from what it shows (`amount`, then `amount_2`) and can be changed in its properties; it is checked as you type (lower-case letters,
digits and `_`, starting with a letter, at most 60 characters, not used by another control).

**Every drag has its keyboard form.** Select a control with the arrow keys, then:

| Key | What it does |
|---|---|
| Up, Down, Left, Right | Walk the outline: previous and next control, the container above, the first control inside |
| Home, End | The first and the last control |
| Shift + Up, Down | Select a run of controls next to each other |
| Alt + Up, Alt + Down | Move the control up or down among its neighbours |
| Alt + Right | Move it in: it becomes the last control of the container above it |
| Alt + Left | Move it out: it comes after the container it is in |
| Enter | Open its properties |
| Delete | Remove it (with its contents) |
| Ctrl + D | Copy it, with new ids |
| Ctrl + Z | Undo |
| Ctrl + Y (or Ctrl + Shift + Z) | Redo |

Undo and redo take back and bring forward every change - a move, an added or removed control, a property, the form's own properties - and
keep the last 100. The outline is also what a screen reader reads: each control is a tree item with its kind, id and words.

**Properties** of a control: its id, label and help; what it shows (a choice of the file's fields, or of its groups for a table); how much
room it takes at each width (phone: full width or hidden; tablet and desktop: 1 to 4 of the 4 columns; *takes the rest of the row*); for a
button the action (only those the form allows: *Save* needs *Create* or *Change*, *New* needs *Create*, *Delete* needs *Delete*); the
number of columns of a *columns* control. Each change can be undone.

**Problems.** The page checks the form as a deploy would (`POST /check`) a moment after every change, and a problem is shown **at its
control** - the control's frame turns red and says it - and in the list of problems. The preview shows the last version that had none.

**The changes.** For each file you changed, the page shows what the server's diff says (`POST /project/diff`: the ids of the controls
*added*, *removed* and *changed*; a control that was moved is changed, not removed and added) and, under *The file as JSON*, the lines
that changed. Saving a form that says the same as the live one in another order of members changes nothing.

**Make a fragment.** Select a section, or a run of controls next to each other, and press *Make a fragment*: the controls go into
`fragments/NAME.fragment.json` and a placement takes their place. A fragment may be placed more than once; each later placement's
control ids start with the placement's own id and `__`. A field is shown once in a form, so repeat a fragment of words, buttons and tables.

**The preview** draws the form with the same renderer the application uses, on a sample record of the file, at the width of a phone,
a tablet or a desktop, in light or dark. A masked, sensitive or encrypted value is shown as `***`, never as itself, and the preview
never writes.

**Save** sends the whole project with your changes as the **next candidate** (`POST /deployments`): it is not live, nobody else sees it,
and it is promoted like any other candidate. If the checks refuse it, nothing is stored and the problems are shown at their controls.

**On a phone** (narrower than 40 rem) the designer does not edit: the form opens read only, with its preview.

## The report builder (developers)

*Databases > a database > a file > Report* opens the builder. Pick a **file**, then:

1. **Columns**: any field of the file, or a field of a file it points at (`CUSTOMER.NAME`). A column may carry a **total**, an
   **average**, the **smallest** or the **largest**.
2. **Conditions**: a field, a comparison that fits its type (text: is, contains, starts with, is one of, is empty; numbers and
   dates: the usual comparisons and *is between*), and a value. A value that does not fit the type (a word in a number box, a
   date written 30/04/2026) is refused **in words**, and the report will not run until it is fixed. With two or more conditions
   choose **all of** or **any of**. For a field that can hold several values the condition means "any value".
3. **Order**: sort by fields, largest first if you tick it. **At most this many records** limits the answer.

Beside the form, **the sentence** shows the same report in English (`LIST ORDERS CUSTOMER.NAME AMOUNT WHERE STATUS = "OPEN"
BY ... DESC AMOUNT`) and updates as you type; it is how you learn the query language ([queries.md](queries.md)), and you may paste it into
`wmv query`. **The sentence is the server's**: the page sends the report's tree to the server (`POST /dbs/{db}/query/sentence`) and shows
what comes back - a sentence that reads back as the same query - and builds none of its own. The page runs the query as data (the JSON tree
of [query-tree.md](query-tree.md)), never as text, so nothing you type can change the shape of the query.

**Run** (Ctrl+Enter) shows 25 records at a time, with **Next page**. **Export CSV** saves the whole answer (not only the page
shown) as a CSV file. **Print or save as PDF** opens the browser's print box; choose *Save as PDF* there (the page prints only the
answer).

## Charts and dashboards

A chart is a picture of a query's answer, drawn in the page. Every chart has **its data**: *Show the data* (or Alt+T on a dashboard) puts
the table of exactly the rows it was drawn from under it, as plain text, and the chart is named and described for a screen reader (its
name, its type, how many rows, what it plots against what, the smallest and largest value). A chart is never the only way to read the numbers.

### Chart this result

In the report builder (*Run*, then **Chart this result**, Alt+G) and on a saved query of an application (the same button, Alt+G), a panel
opens under the answer: the **type** (bar, line, area, pie, scatter, heat map, gauge, funnel, treemap), the column **along the bottom**, the
**number columns** drawn, an optional column that splits the rows into one series each, stacked or sideways bars, values written on the
chart, a title. It starts with a sensible chart and draws again at every choice. It is made of the whole answer on screen, not only the
page shown: a held answer is read page by page. The rules are the same everywhere:

- A number column is drawn as its value (a decimal arrives as text at its scale); a column that is not a number is refused as a `y`
  (`chart.not_number`, naming it), and a column that holds several values per record is refused (`chart.many`).
- A column of dates along the bottom is an axis of **time**; for a scatter chart the bottom is a number or a date.
- A chart draws **at most 5,000 points** (rows times number columns; `wmv limits`, `chart.points`). Past it the chart is refused, naming the
  limit and "group the query (PER ...)": it is never thinned, because a picture of part of the answer would be a wrong picture.
- The rows of one x and one series add up. A gauge shows its first row (a second number column is its top); a heat map's series column is
  its other axis.

A developer also sees **Save as a dashboard tile**: the dashboard's name and the tile's title (and, in the report builder, a name to save the query under - a tile
always shows a *saved* query). It writes the dashboard file and the query into a new **candidate** deployment made from the live version:
nothing goes live until you promote it, like any change. A person who only uses an application has no such button.

### Dashboards

A **dashboard** (`dashboards/NAME.dashboard.json`, [api.md](api.md#the-file-formats)) is up to 24 tiles on a grid of four columns, each tile the
answer of a saved query shown as a chart, one big figure (a count, sum, mean, smallest or largest of a column) or a table. A developer opens
*Databases > a database > Dashboards*; a person opens the one an application lists in its menu. A dashboard may ask for values (a year, a
region); each tile passes them to its query. Each tile runs separately: one that fails says why inside its own box and the others still
draw. The grid is one column on a phone. **Through an application every tile runs as the person, through the application's route**: a field
they may not read in clear shows `***`, and they see only the rows the application lets them. A dashboard may draw itself again every
so many seconds (`refresh_seconds`); *Draw the tiles again* (Alt+R) does it at once.

The charts are drawn by Apache ECharts (the vendored copy at `/vendor/echarts.js`, with its licence in `/vendor/NOTICES.txt`) as SVG, the
tooltip written inside the picture, in a left-to-right box in every language, in the colours of the studio's own light or dark setting; the
page runs under the same strict content security policy as the rest of the console. A report (PDF or HTML) draws its own charts on the
server instead ([reports.md](reports.md)).

## The sheet view of a file (developers)

*Databases > a database > a file > Sheet* opens a spreadsheet on its own page. **Rows are records, columns are the catalog's fields.**
The file must have field definitions in the catalog. Up to 500 records are loaded; *Load more rows* (Go menu) reads on.

A multivalued field is a **subtable**, whatever it is stored as. The sheet has three views of it (the View menu; one is chosen at a time):

- **Nested** (the default): one row per record. A group is a cell such as "3 lines"; below the sheet, *Lines of a group* shows the
  lines of the chosen record in an editable table (**+ line**, **x**, **Save the lines**). A field with several values that is not in a
  group (a list of tags) is a cell holding the list.
- **Exploded**: one row per line of a group, with the record's single fields **repeated**. The repeats are **read only**, so an
  edit cannot split a record in two; the group's own cells can be edited.
- **Listed**: one row per record, and every multivalued field (groups too) is a cell holding a short list.

A list in a cell is edited in a small box: select the cell and use *Edit the list in this cell* (Alt+L).

**Editing**:

- Change a cell and the **record is written** (with its version, like any record write), and the status line says so. If someone else
  changed the record first, nothing is written: the sheet shows their version and both versions in a conflict box; *Keep theirs* or
  *Overwrite with mine*.
- A cell that may not be changed (the id, a repeat, a table's count, a list) goes back with the reason.
- Cells are **text**: `007` stays `007`.
- **Pasting many cells over many records** is a **bulk change**. It is planned first as a **dry run**: the sheet lists each
  value to set, how many records it touches and the first records (before and after), and **writes nothing**. *Run the planned
  change* asks for a yes (Cancel is the default) and then runs it; every record is checked again as it is written, and the last run
  can be undone (the API's bulk undo). *Drop it* puts the old values back. Only single-valued fields can be pasted this way. However
  many different values the paste holds it is **one plan** (a row for each record, up to 1000 records); a record that is gone or
  changed by the time the plan is made is listed and left out.

## The Data model page (developers)

On a database's files page, **Data model** draws the catalog as record cards. Each file is a card that looks like one record: the id and
the single fields are rows (type, and marks for a list, indexed, checked, locked), each group is a small table inside the card with its
columns side by side (a row formula is a column marked as a formula) and a line under it such as "typically 3 rows, at most 14", and
a line leaves the field (or the group's column) that refers to another file, ending in a "many" mark for a list of ids; the target
card lists what uses it. Pointing at or focusing a formula draws lines to the fields it reads.

Switches: **MV view** shows attribute positions (`<3>`, `<4,1>`), **Sample record** fills the cards with one real record (a sensitive
file or field, an encrypted one or a masked one shows "hidden", never its value), **Health badges** marks each group notice, warning
or serious with the numbers and the plain reason (hover or focus) and shows invalid counts. A big catalog starts with a dozen files:
search to add a file, add what a card refers to or is referred by, find the path of refs between two files; at most 60 cards are
drawn at once and the page says how to narrow. Drag a card, or Shift with an arrow; Tab visits the cards, the arrows walk a card's
rows, Enter opens the row's details, + - 0 zoom and fit. **Save layout** stores the places in `files/layout.diagram.json`, deployed as
the next candidate version with everything the newest version holds; nothing else is written. **Export as SVG** and **as
Markdown** save the current view. The text view beside the picture (first, on a phone) lists the same model in words.

## Approvals (developers)

An AI agent ([agents.md](agents.md)) that holds a token with the `create`, `update`, `delete`, `deploy` or `run` scope can only **ask**: what it asked for
waits on the **Approvals** page, and nothing is done until you decide. The page is in the bar for a developer, with the **number
waiting** beside it when there are any, and **the home page** says "An AI agent is waiting for your approval" with a link. Both change
by themselves the moment an agent asks (the page listens to the server's `approval` event); you do not reload.

*Waiting for you*, newest first, each as a card:

- **What will happen**, in plain words WebMV built from the real request - for a record: each field before -> after, such as
  `region: "north" -> "southwest"` (a field with several values reads `3 values: "a", "b", "c"`, an empty one `(empty)`; a long value
  is cut with its length and a digest, and an encrypted value stays masked as `***`); for a delete: what the record holds; for a
  deploy: what would be stored; for a call: what runs and as whom. It is **text only**: the agent may have planted anything in it
  (`<script>`, an image with a handler) and it is shown as the characters it is made of. Under it, **Details** opens the technical
  side - the exact request, a digest of its body, the approval's id - closed unless you want it.
- The **client** the agent called itself, marked *(unverified)*: it is the agent's own word, nothing checks it.
- The **time left**: an approval is good for 15 minutes and then expires.
- **Approve** and **Reject**. A record write (a save) is decided with one click; a delete, a deploy and a subroutine call ask again in
  a box that shows it once more, and **Cancel is the default** there.

To decide several together, tick them (or *Select all*, or **Alt+A**): the button names the count - *Approve 3 selected*, *Reject 3
selected* - and approving opens a box that lists **every one in full** with Cancel as the default. Each is still checked and made on its
own by the server: one that fails (the record changed meanwhile, the agent's token was revoked) is said, by name, and the rest go ahead.

*History* below lists what was decided: made, failed, rejected, expired - who decided, when (in your own time), and what came of it in
plain words: *Changed.*, *Created.*, *Deleted.*, or *Not changed: the record had changed since the agent asked.*; any other refusal
carries the server's own explanation.
The page's keys (refresh, select all, clear, approve, reject the selected) are in its menus and in the action finder like every page's.
It uses only the approval routes of the database ([api.md](api.md#an-agents-writes-approvals)); it adds no power. (An approval here is a
person deciding an agent's request; what lets a program use definer rights or operating-system access is a *trust*, an administrator's.)

## My access (everyone)

*My access* answers "what may I do here, and why", in plain words, and changes no permission - nothing in those sections is a
control (the one form on the page is your own language, below). It shows: who you are and your role; whether you hold the admin role and, if so, whether admin mode is on and how long is left; for
each database you hold a role in, the role (developer or user), each file narrowed to fewer rights (for example only *read*), the
encrypted fields you read in clear (all others stay masked as `***`), whether you may read raw records or only use the applications,
and whether an AI agent working with your token could use the database (it needs your `ai` flag **and** the database's setting); and
your own tokens with their scopes and when they end. If something you need is missing, the page says who to ask: an administrator.

### Language and formats (your own preference)

The last section of *My access* is **Language and formats**, the only thing on the page you can change, and it changes nothing but
how the studio words and formats things *for you*:

- **Language** - the language of every text of the studio: page names, menus, buttons, help, the explanations, the reasons an action is
  not on offer, the words of an approval, the audit trail's notes. *Follow my browser* (the default) uses the first of your browser's
  languages that the server has a translation for, and English when it has none. The list is what this server offers: English ships
  with WebMV; an administrator adds another language with a catalog file ([translating.md](translating.md)). If a text has no
  translation yet, you see it in English, never a blank or a key name.
- **Locale for dates and numbers** - a language tag such as `de-CH` or `en-GB`. Dates, times and numbers are then written as that locale
  writes them (through the browser's own `Intl`). Left empty, dates stay in the plain, unambiguous form `2026-11-23 11:15:30 GMT+1`
  and numbers are written as your browser writes them. Every time is always shown in *your* time zone, and the tooltip of a time has
  the ISO (UTC) form.

Both are kept with your account, so they follow you to every browser; saving draws the page again in the new language at once. The
page's `lang` and `dir` follow the language's catalog, so a right-to-left language lays the studio out from the right.

**What is a code and what is a sentence.** The server sends *codes with values* for what it explains - an approval's description, the
notes of the audit trail, the sentence under a one-time password - and the studio words them in your language. An audit entry written
before this existed (free English text) is shown as it was stored; entries are never rewritten, and the audit chain does not depend on
wording. Anything the server's own `detail` says about a refused request stays in English unless the studio has words for that
code. The sentence of the report builder (the server's reading of your report) is still the server's English.

## Administration: People, Activity, System

These pages are for the admin role and **work only in admin mode**. Out of it they are greyed in the top bar with the reason, and the
page itself says why (and, for an admin, shows the form for the admin password and the authenticator code). Each page starts with
a line saying whether admin mode is on and how long is left.

**Every change is shown first**, exactly as it will be sent: the plain words (what happens, to whom, what it cannot undo), and, for the
expert, the request itself. **Cancel is the default button**: Enter alone changes nothing. What cannot be undone or is wide - removing a
person, resetting an authenticator, forgetting an admin password, giving the admin role - also asks you to **type the person's name**
before the confirming button works. Each change is an audit entry under your name, marked as made in admin mode. The pages use only
the API's administration routes ([api.md](api.md)); every page's actions are in its menus and in the finder (**Ctrl+Shift+P**),
with F1 for help.

### People

An administrator holds some or all of twelve **admin privileges** (security.md, section 4). The bar greys a page whose privilege
the person does not hold, and its tooltip names it: People needs `users_admin`, Roles `grants_admin`, Activity `audit_read`, System
`settings_admin`. Each person's page has an **Administration** card: twelve boxes, the three sets (Full administrator, Operator,
Auditor) and None as buttons, and **Review the change**, which shows what is gained and lost - and the refusal the server foresees, such
as "somebody must always be able to give privileges" - before anything is sent. Giving a person the privilege that gives privileges, or
taking away all of theirs, asks for the name to be typed.

**Access** (the ladder in a person's access editor) has the steps No access, Read only, Read and write, Developer, **Deployer** (a developer who
may put a program candidate live), Custom, and **Database admin**, which is a person's state in that database and not a grant. Any step that
gives a wide right (a field read in clear, the operating-system grant, Deployer, Database admin) asks, in the confirmation, for a fresh
six-digit code from your authenticator app, and Database admin also asks for the person's name to be typed; the Confirm button waits for both.
The change is sent with the grant's `If-Match`, so a change made by someone else in the meantime is refused, not overwritten.

The list shows everyone with an account: the name (with a line under it saying who they are in words), the role in each database
(narrowed or not, how many encrypted fields they read in clear), whether they can sign in (active, locked by an administrator,
locked after failed sign-ins and until when, must choose a new password), whether an authenticator is set up, and their last
sign-in. **Add a person** gives a one-time password, shown once. Open a person to see and change:

- **Access to each database**: *Give access* / *Change access* opens the editor - the role (developer or user), for each file the five
  rights *read*, *create*, *update*, *delete*, *run* (all five ticked means the file is not narrowed; untick to narrow it, for example only
  read), and, for each encrypted field, whether they read it in clear. *Review and save* shows the plan; *Take access away* removes the
  role in that database altogether.
  *Review and save* asks the server first what the change would do: the plan lists what the person gains and what is **taken away**
  (rights, reading encrypted fields in clear, the operating system, a level), and saving then sends `allow_lost`. Cancel is the default.
  My access shows, for each database, where each right comes from (the grant itself or a named role).
- **The person**: lock or unlock (a locked person is signed out at once), a new one-time password, reset the authenticator (a lost
  phone; they set up a new one at the next sign-in), forget the admin password, give or take the admin role, turn the `ai` flag
  (whether AI agents may use their tokens - off as delivered) on or off, remove (deactivates; the name stays in the audit trail).
- **Their tokens**: the name, database, role, scopes and when each ends, and *Revoke*.

### Roles

A **role** is a named set of rights a person can hold beside their own: a level (user or developer) and rights on named files. It only adds
rights; it never lets anyone read encrypted fields or reach the operating system. The page lists the three presets (`read_only`,
`read_write`, `developer`: delivered, never changed), the roles for every database and the roles of each database. *Define a role* shows
what it gives before it is made; *Remove* needs the role's name typed and works only when nobody holds the role. Editing a role in use,
and giving it to people, are done through the API (`wmv role change`), which previews the people reached.

### Activity

- **Signed in now**: every session (person, browser or API token, client, since when, last active, in admin mode or not, locks held),
  with *End session*.
- **Locks**: the locks of a database, whoever holds them, with *Release* (a lock is released by its number; use it only when the holder is gone).
- **Audit trail**: choose the system's (sign-ins, people, grants, tokens, admin mode) or a database's; filter by file, record id,
  person and a time range (in your own time). Each entry says who, what, when, and what it changed in plain words: a write shows
  `STATUS: "open" -> "closed"` (a field the catalog does not name is `F2`), an encrypted value stays masked as `***`. With a file and a record id, **Who saw or changed this
  record** lists exactly that record's history.
- **Check the audit trail**: recomputes the chain of the database's trail or the system's and shows its **head**, a fingerprint of the
  whole trail. Note it somewhere else; a later check that gives another head for the same entries means the trail was changed.

### System

*Health and version* says whether the server is up and which version it is. Then the settings: how long admin mode lasts, how many
versions of programs are kept, how many days a bulk change can be undone, the most records one bulk change touches; and, for each
database, the on / off settings - users may read raw records, developers may make a deployment live, applications on, applications
paused, AI agents may use the database. **Each has a [?]** that says in plain words what it is and what turning it on means, and every
on / off setting is **off as delivered**. A number out of range is refused in words before anything is sent.

## The AI helper

*AI helper* in the bar (every page; [ai-helper.md](ai-helper.md)). Choose the database. If the helper is not available the page says why
(the database's switch is off, you lack the `ai` flag, no provider, sensitive data and an outside provider). Otherwise it shows the
provider's **where data is processed** and **training terms**, today's use, and three things to do: **Ask the data** (the answer is a query
shown as its sentence; **Run** runs it as you), **Explain**, **Draft BASIC** (the checker's findings and the diff; nothing is saved).
**Preview** shows what would be sent - never the administrator's standing text, which is only counted in the size. What the model
answers is shown as text.

*AI helper administration* (admin mode): the providers (a key is typed once and never shown again; an https provider shows the Caddy
route that reaches it), the limits, the standing texts (system and per database) and each database's switch, provider and the allowance for
sensitive data, with a [?] saying what it means. Every change is shown first, Cancel the default.

## Phone width, dark mode, the keyboard

Every page fits a phone's width (nothing scrolls sideways except a wide table inside its own frame), follows the system's light or dark
setting, and can be used by keyboard alone: Tab through the controls, Enter on a button, and the keys above. The sheet's grid is a
desktop tool; its page still fits the width.

## What the studio will not do

- It will not show you more than the API lets you do: a user sees applications only; the raw record pages, reports and sheets are a
  developer's.
- It never keeps your work in the browser's storage, and it keeps no draft on the server (drafts are off as delivered).
- The third-party code it ships (the sheet's engine) is listed with its licences at `/vendor/NOTICES.txt`; it runs under the same
  strict content security policy as the rest of the console, with no setting loosened.
