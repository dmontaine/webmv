Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 14. Working with AI

**Goal.** By the end of this chapter you know the two ways AI reaches a WebMV database, what is sent to an AI service and what never is,
which switches must be on before anything happens (all of them are off as delivered), and how you approve or refuse what an AI agent
asks to change.

**What you need.** A built `wmv`, `curl`, `jq` (on Ubuntu `sudo apt install jq`), and the web-and-JSON basics of
[chapter 20](20-the-web-json-and-the-api.md) (a request, a token, a status). Chapter 16 says more about roles and the switches. The
chapter does **not** need an AI account, and it never calls an AI service: no provider answers anything in these pages.

**How the examples run.** As in chapter 20, every command block is run by a test, in order, in one scratch folder that holds a copy of
`examples_bp`; the folder of this chapter is `ch14`. A server cannot stay running between two blocks, so a block that needs it starts
it with `start` and stops it with `stop`. Those, and a few more small functions, are in `examples_bp/ch14_lib.sh`, and each is
explained where it is first used. A **signed-in session** is lost when the server stops, so a block that needs one signs the person in
again (`signin`).

## 14.1 Two ways in

There are two ways for an AI to work with your data, and they differ in who is in charge.

- **The built-in helper.** The WebMV server itself calls an AI service, a **provider**, that an administrator chose. You type a
  question in the studio, in plain words. The helper can turn it into a query, explain a code or a message, or draft a BASIC program.
  Nothing is installed on your machine.
- **An outside agent.** A program that you run, such as Claude Code, connects to WebMV and works as you. It can read what you may
  read, and it can **ask** to change things. A change happens only when you approve it in the studio. The agent connects through the
  **Model Context Protocol** (MCP), a standard way for AI programs to use tools.

Both are **off as delivered**. The first needs a provider, a switch for the database and a flag for the person. The second needs a
flag for the person and a switch for the database. Neither can change data on its own. This is the stance of the whole book: WebMV is
delivered closed, and the administrator opens what the business needs.

**Try it.** Write down one task from the shop that you would give to the helper (for example "how many open orders are over 500?") and
one that you would give to an agent (for example "add a form for repairs"). What is the difference?

## 14.2 What the helper does, and what it never does

The helper has three jobs.

- **Ask the data.** "How many customers are in CA?" becomes a **query tree** (the JSON form of a query, chapter 5), shown as its
  sentence. It is **not run**. You press **Run**, and it runs as you, under your own rights.
- **Explain.** An error code, a refusal, a query plan or a field, using the descriptions in the catalog. The answer is text.
- **Draft BASIC.** The model writes a program, WebMV checks it with its own checker and sends the findings back to the model for a few
  rounds. You get the program, the findings and the differences from the program you gave. **It is never saved.** You copy it, and
  deploy it yourself (chapter 15).

Four things it never does:

- It never changes data.
- It never runs anything the model wrote without you seeing it first.
- It never saves anything.
- It never sends a record value, a key, a token, the audit trail, another database or the server's log to the provider.

The provider sees the catalog (file and field names and their descriptions), what you typed, and, for a BASIC draft, the program you
gave it. That is all. Section 14.5 lets you see it before it is sent.

**Try it.** Open the studio's **AI helper** page in a database where it is off. What reason does it give?

## 14.3 Three switches

The helper works only when **all** of these are true. Each is an administrator's act and is written to the audit trail:

1. a **provider** exists (the administrator added one, with its address and its key);
2. the **database** has the helper switched on and names a provider;
3. the **person** has the `ai` flag.

Make a scratch system to see this, in a folder `ch14`. It has a database `shop` with a file of customers and a file of orders, an
administrator `alice`, and a developer `dan`. Everything is made up. The last two lines of the first group are not about AI: an agent
works through a token, and a token needs the person's `api` flag and the database's `api_enabled` switch (chapter 20). The two
`token create` lines keep a token for dan in each of two files, one for the records of this section and one for the agent of section
14.9.

```wmv-run
mkdir ch14 && cd ch14
mkdir -m 700 data
printf '%s\n' 'ShopPass-4711-xx' > pw.txt
wmv db create shop --data-dir data
wmv user add alice --admin --display "Alice Example" --password-file pw.txt --data-dir data
wmv user role alice developer --db shop --data-dir data
wmv user add dan --display "Dan Example" --password-file pw.txt --data-dir data
wmv user role dan developer --db shop --data-dir data
wmv user api dan on --data-dir data
wmv db api shop on --data-dir data
wmv catalog define CUSTOMERS --description "People and companies we sell to" --data-dir data --db shop
wmv catalog field CUSTOMERS NAME --pos 1 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS STATE --pos 2 --type text --data-dir data --db shop
wmv catalog field CUSTOMERS SINCE --pos 3 --type date --data-dir data --db shop
wmv catalog define ORDERS --description "Orders" --data-dir data --db shop
wmv catalog ref ORDERS CUSTOMER CUSTOMERS --reverse ORDERS --pos 1 --data-dir data --db shop
wmv catalog field ORDERS ORDER_DATE --pos 2 --type date --data-dir data --db shop
wmv catalog field ORDERS AMOUNT --pos 3 --type 'number(2)' --data-dir data --db shop
wmv catalog field ORDERS STATUS --pos 4 --type text --data-dir data --db shop
wmv token create --user dan --db shop --role developer --scopes read,create,update --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > token
wmv token create --user dan --db shop --role developer --scopes read,create,update,delete --days 30 --data-dir data 2>/dev/null | grep '^wmv_' > agent-token
```

```output
made master key file data/system.master (a development convenience: keep it apart from the data)
created database shop
created user alice with the admin role (the admin password and the second factor are set at the first sign-in)
alice is developer of shop
created user dan
dan is developer of shop
api access of dan is on
API tokens in shop are on
{"file":"CUSTOMERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"CUSTOMERS","field":"NAME","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"CUSTOMERS","field":"STATE","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"CUSTOMERS","field":"SINCE","id":3,"pos":3,"catalog_version":4,"affected_programs":[]}
{"file":"ORDERS","keyspace":41,"catalog_version":5,"affected_programs":[]}
{"file":"ORDERS","field":"CUSTOMER","id":1,"pos":1,"catalog_version":6,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":2,"pos":2,"catalog_version":7,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":3,"pos":3,"catalog_version":8,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":4,"pos":4,"catalog_version":9,"affected_programs":[]}
```

Start the server, put in two records so that there is something to ask about (as in chapter 20), and stop it. `api` sends the token
in the file `token`:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
api -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Zürich Bikes","STATE":"CA","SINCE":"2026-01-15"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1001 | jq -r .id
api -X PUT -H 'If-None-Match: *' -d '{"fields":{"NAME":"Acme Tools","STATE":"NY","SINCE":"2026-02-20"}}' http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1002 | jq -r .id
stop
```

```output
C1001
C1002
```

The helper is for a person at the studio, so dan **signs in** instead of using a token. A signed-in session holds a **cookie**, which
`curl` keeps in a file (`-c`) and sends back (`-b`). The answer holds a secret value for the session, and we print only its state.
Then dan asks the helper whether it is available:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
curl -s --unix-socket wmv.sock -c dan.jar -H 'Content-Type: application/json' -d '{"name":"dan","password":"ShopPass-4711-xx"}' http://localhost/api/v1/system/session | jq -c '{state,user,role}'
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai | jq -c '{available,reasons:[.reasons[].code]}'
stop
```

```output
{"state":"active","user":"dan","role":"none"}
{"available":false,"reasons":["ai.db_off","ai.person_off"]}
```

It is not available, and it says why, with codes of the kind chapter 20 described. Turn on dan's `ai` flag on the server (this is
"local administration", which needs no admin mode, chapter 16), and ask again. Then dan asks a question anyway. A request that changes
something on behalf of a signed-in person must carry the session's **CSRF token**. This protects a person who has the studio open in a
browser from another web page that tries to make their browser send a request; a bearer token does not need it. The function `person`
of the library adds it (it fetches the token from the session each time):

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
signin dan dan.jar
wmv user ai dan on --data-dir data
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai | jq -c '{available,reasons:[.reasons[].code]}'
person dan.jar -i -X POST -d '{"question":"how many customers are in CA?"}' http://localhost/api/v1/dbs/shop/ai/ask | brief
stop
```

```output
ai access of dan is on
{"available":false,"reasons":["ai.db_off"]}
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"The helper is off in shop. An administrator turns it on and names its provider.","instance":"req_...","reason":"gate","gate":"ai_enabled"}
```

One reason left. A question to the helper is refused too: it is `403 permission.denied`, the one code of every refusal, with `reason`
`gate` (a closed switch) and `gate` `ai_enabled`, the name of the switch that is off.

**Try it.** Turn dan's flag off (`wmv user ai dan off --data-dir data`; the server must be stopped, or run the command inside a block
that has started it), and read what `GET /api/v1/dbs/shop/ai` says. How many reasons are there now, and in which order? Then turn the
flag on again; the next sections need it.

## 14.4 The administrator's part: a provider

Only an administrator in **admin mode** sets up a provider (chapter 16 explains admin mode). In the studio it is the page **AI helper
administration**. A provider has a name, a **kind** (`openai` for any service that speaks the OpenAI style, `anthropic`, or `ollama`
for a model that runs on your own machine or network), an address, a model and a key. Two statements are always shown wherever the
provider is chosen: **where data is processed** and **its training terms**. WebMV fills them in for the well-known services, and
refuses a provider for which nobody wrote them.

The function `admin_enter` does what an administrator does to enter admin mode: it signs alice in, and the first time it also sets up
her authenticator and her admin password, then it gives a code and, after a wait, the admin password. Section 16.7 shows each step. A
test has no phone, so the file `ch14_totp.py` plays the authenticator app. `adm` then sends one administration request. The provider
here is a model on this machine (kind `ollama`), so no key is needed, and **nothing is sent anywhere**: the model `qwen3:8b` is an example
name and is never called. The first answer is shortened with `jq`. The block takes about half a minute, because a code works once and
the two codes must come from two different 30-second steps:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
admin_enter
adm PUT /system/ai/providers/local '{"kind":"ollama","model":"qwen3:8b"}' | jq -c '{name,kind,address,scope,processed,training,key}'
adm PATCH /dbs/shop/ai/settings '{"enabled":true,"provider":"local"}'
signin dan dan.jar
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai | jq -c '{available,reasons:[.reasons[].code],provider:.provider.name,features}'
stop
```

```output
{"name":"local","kind":"ollama","address":"http://127.0.0.1:11434","scope":"machine","processed":"Processed on this machine; nothing is sent out of it.","training":"No training: the model runs here and nothing is shared.","key":{"set":false,"last4":null}}
{"enabled":true,"provider":"local","sensitive":false,"provider_outside_machine":false,"allow_outside":false,"refused_for_sensitive":false}
{"available":true,"reasons":[],"provider":"local","features":{"ask":true,"explain":true,"basic":true}}
```

The `scope` is worked out from the address: `machine`, `network` (a private address) or `internet`. Plain `http://` is allowed only to
the first two. For an `https://` provider, WebMV does not speak TLS itself: it hands the request to the local Caddy, which makes the
secure connection and checks the certificate ([ai-helper.md](../ai-helper.md) shows the route). **A provider's key is typed once, is
sealed, and is never shown again**; the pages say only "a key is set, ending 1234". It is not in the audit trail or the log.

**Try it.** In the studio's AI helper administration, find the "where data is processed" text of the provider `anthropic`, which WebMV
fills in for you. Would you give it a database with your customers' health data? (Section 14.7 says what WebMV does about that.)

## 14.5 Preview: what would be sent

Before you press Send you can press **Preview**. The helper then shows exactly what it would send, and sends nothing. In the API it is
`"preview": true`. The whole message is in the member `instruction`. It starts with WebMV's own instructions to the model (how to write
a query tree) and ends with the part that depends on your database; the last command prints that part:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
signin dan dan.jar
person dan.jar -X POST -d '{"question":"how many customers are in CA?","preview":true}' http://localhost/api/v1/dbs/shop/ai/ask > preview.json
jq '{preview,feature,provider:.provider.name,question,bytes,estimated_tokens,standing_text}' preview.json
jq -r .instruction preview.json | sed -n '/^FILES/,$p'
stop
```

```output
{
  "preview": true,
  "feature": "ask",
  "provider": "local",
  "question": "how many customers are in CA?",
  "bytes": 2771,
  "estimated_tokens": 693,
  "standing_text": "included in the size, sent first, never shown"
}
FILES (what this person may read):
FILE CUSTOMERS - People and companies we sell to
  NAME (text)
  STATE (text)
  SINCE (date)
FILE ORDERS - Orders
  CUSTOMER (ref) -> CUSTOMERS (reverse name ORDERS)
  ORDER_DATE (date)
  AMOUNT (number(2))
  STATUS (text)
```

Read it. These are **names and descriptions**, the shape of the data, and only the files and fields this person may read: a field
that an encrypted-field grant hides is named and nothing more. There is no customer name, no amount, no id. The two customers made in
section 14.3 are not in it. The question follows exactly as typed, so do not type a secret into a question.

It also says what you cannot see: `standing_text` is sent first with every request, and is counted in the size, but it is never shown
to you.

**Try it.** Run the preview for an Explain request instead of an Ask (the route is `/api/v1/dbs/shop/ai/explain`, and it takes a
`question`). Which part of the message is different?

## 14.6 The standing text

An administrator can write a **standing text**: a few sentences sent **first with every request**, before WebMV's own instruction.
It is for what the model should know about *your* shop ("Our shop sells bicycles. Answer in short sentences."). There is one for the
whole system and, if wanted, one per database. The people who ask never see it, not in the preview and not in an answer, and it is
not in the audit trail either; they can see its size.

WebMV has a default (what WebMV is, its query language, that changes need approval). The administrator's text **replaces** it, and "back
to the default" restores it. At most 4,000 characters. The block reads the system's text (the default is in use and has 994
characters), sets one for the database, and shows that dan's preview grows by its 51 characters (2771 became 2822) and still does not
show them:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
admin_enter
adm GET /system/ai/standing | jq -c '{custom,length,max_chars}'
adm PUT /dbs/shop/ai/standing '{"text":"Our shop sells bicycles. Answer in short sentences."}'
signin dan dan.jar
person dan.jar -X POST -d '{"question":"how many customers are in CA?","preview":true}' http://localhost/api/v1/dbs/shop/ai/ask | jq -c '{bytes,standing_text}'
stop
```

```output
{"custom":false,"length":994,"max_chars":4000}
{"text":"Our shop sells bicycles. Answer in short sentences.","custom":true,"max_chars":4000,"length":51}
{"bytes":2822,"standing_text":"included in the size, sent first, never shown"}
```

The standing text goes to an outside service with every request, so WebMV **refuses to save one that looks like a secret**: an API key,
a token, a private key, or a password assignment. The refusal is audited, and the audit entry holds the kind of secret and never the
text. And a person who is not an administrator cannot read the standing text, even though they pay for it in the size:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
admin_enter
person a.jar -i -X PUT -d '{"text":"Use password = hunter2 to sign in"}' http://localhost/api/v1/dbs/shop/ai/standing | brief
signin dan dan.jar
curl -s -i --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai/standing | brief
stop
```

```output
HTTP/1.1 422 Unprocessable Content
Content-Type: application/problem+json
{"type":"urn:webmv:problem:ai.standing_secret","title":"Unprocessable Content","status":422,"code":"ai.standing_secret","detail":"The text holds something shaped like a password or key assignment: the standing text goes to an outside service with every request, so it may hold no key, token or password.","instance":"req_..."}
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This needs the admin role.","instance":"req_...","reason":"role"}
```

There is an honest limit. The provider sees the standing text, and a model can be talked into repeating its instructions. Do not put in
it anything you would not give to that provider.

**Try it.** Write a standing text for your own shop in three sentences. Which of your sentences would you not want a provider's
employee to read?

## 14.7 Limits, and sensitive data

The helper has limits, each with a delivered value, and each refused **by name** when it is passed: the answer is `429 ai.limit`, with the member `limit` that says which one, and a `Retry-After` header
(an answer is never cut off and passed on as whole):

| Limit | Delivered | Refusal |
|---|---|---|
| tokens for one person in one day | 100,000 | `429 ai.limit`, `limit` `tokens_per_day` |
| size of a request (the standing text counts) | 65,536 bytes | `429 ai.limit`, `limit` `request_bytes` |
| size of an answer | 65,536 bytes | `429 ai.limit`, `limit` `reply_bytes` |
| time to wait for the provider | 30 seconds | `429 ai.limit`, `limit` `timeout_seconds` |
| longest answer, in tokens | 1,024 | `429 ai.limit`, `limit` `max_answer_tokens` |

(A **token** here is the provider's unit of text, about four characters. It is not the API token of chapter 20: the word means two
things.) The number of rounds in which a query or a draft is checked and corrected is also a limit (three).

The more important rule is about **sensitive data**. A file or a field can be marked *sensitive* (chapter 16). A database that holds
any such data **refuses a provider that processes data outside this machine**. The block marks the customers sensitive, adds a provider
on the internet, and names it for the database. The provider has no key, and none is used; the answers are shortened with `jq`. Then
it names the local provider again:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
admin_enter
adm PATCH /dbs/shop/files/CUSTOMERS '{"sensitive":true}' | jq -c '{name,sensitive}'
adm PUT /system/ai/providers/cloud '{"kind":"anthropic","model":"example-model"}' | jq -c '{name,scope,outside_machine,processed}'
adm PATCH /dbs/shop/ai/settings '{"provider":"cloud"}'
signin dan dan.jar
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai | jq -c '{available,reasons:[.reasons[].code]}'
adm PATCH /dbs/shop/ai/settings '{"provider":"local"}' | jq -c '{provider,sensitive,refused_for_sensitive}'
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/ai | jq -c '{available,reasons:[.reasons[].code]}'
stop
```

```output
{"name":"CUSTOMERS","sensitive":true}
{"name":"cloud","scope":"internet","outside_machine":true,"processed":"Processed by Anthropic on its own servers, outside this machine."}
{"enabled":true,"provider":"cloud","sensitive":true,"provider_outside_machine":true,"allow_outside":false,"refused_for_sensitive":true}
{"available":false,"reasons":["ai.sensitive_refused","ai.no_key"]}
{"provider":"local","sensitive":true,"refused_for_sensitive":false}
{"available":true,"reasons":[]}
```

There are two ways out. Name a provider that runs on this machine for the database (the last two commands did, and dan could ask
again). Or the administrator **allows that provider for this database**, with `allow_outside`. That is a **loosening**: the studio
says plainly what it means before it asks, it is an audit entry, and it ends the moment another provider is named. WebMV lets you do it.
It does not do it for you.

**Try it.** Which of the three rules of this chapter (provider, database, person) is the one a developer cannot change for
themselves, whatever their role?

## 14.8 Outside agents: Claude Code and MCP

The second way in is an **agent**: a program, run by you, that reads your database through tools and asks you to approve changes.
**Claude Code**, Anthropic's coding agent for the terminal, is the agent WebMV is built to work with first, and any other program that
speaks MCP can connect in the same way. [claude-code.md](../claude-code.md) and [agents.md](../agents.md) have the full lists. This
section shows what the server does, without Claude Code; the connection lines for Claude Code are in the plain block below, and they
cannot be run here: they need Claude Code installed and a real server address.

An agent has no new powers. Every tool is an ordinary API request made as the person whose token it holds, so **the person's rights,
masked fields, rate limit and audit apply unchanged**. There are 20 read tools (list the databases, describe the catalog and its health, see the project, where a field is used and what a change would do to its forms, read a
record, run or explain a query, list and run dashboards, read a program and check a project) and, only with the right scope on the token, tools that **ask**
to write a record, delete one, store a program version, or call a program.

The connection, with a token in the environment (never in a file):

```text
export WMV_URL=https://YOUR-DOMAIN
export WMV_TOKEN=wmv_...
claude --plugin-dir /path/to/webmv/claude-plugin
```

or, with no plugin, over HTTP, or over standard input on the server's own machine:

```text
claude mcp add --transport http wmv "$WMV_URL/mcp" --header "Authorization: Bearer $WMV_TOKEN"
claude mcp add wmv --env WMV_TOKEN=wmv_... -- wmv mcp --stdio
```

The plugin adds four **skills**, short guides that Claude Code loads when your request matches: for BASIC, for projects, for queries
and for data. It adds no power.

**Try it.** Read [claude-code.md](../claude-code.md), "Scopes: give it the least it needs". Which scope would you give an agent that
only has to look at your data and write a report?

## 14.9 Two switches for agents

An agent needs an API token, so everything of chapter 20 applies. On top of that two more switches must be on, both off as delivered:
the **person's `ai` flag** and the **database's `ai_enabled`** setting. (This is not the helper's switch of section 14.3: it is the
agents' door, `wmv db ai`.) Only the developer role is served.

The token in the file `agent-token` was made in section 14.3 (dan, scopes `read`, `create`, `update` and `delete`). `mcp` sends one MCP request with it. A
real client does this for you; it is shown so that nothing is hidden. Dan's flag is on (section 14.3), and the database's switch is
off, so the first request is refused. An administrator turns the switch on, and the agent sees its tools:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
mcp tools/list "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{$META}}"
wmv db ai shop on --data-dir data
mcp tools/list "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{$META}}" | jq -r '.result.tools[].name' | tr '\n' ' '; echo
mcp tools/call "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"count_records\",\"arguments\":{\"db\":\"shop\",\"file\":\"CUSTOMERS\"},$META}}" count_records | jq -r '.result.content[0].text'
stop
```

```output
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"AI agents are off in this database. An administrator turns on its ai_enabled setting first.","instance":"req_...","reason":"gate","gate":"ai_enabled"}
AI agents (MCP) in shop are on
list_databases get_catalog get_catalog_health get_project_tree get_project_uses diff_project list_files get_record list_records count_records run_query explain_query get_query_result list_saved_queries run_saved_query list_dashboards run_dashboard list_programs get_program check put_record delete_record get_approval 
{"count":2}
```

The first twenty names are the read tools. `put_record`, `delete_record` and `get_approval` appear because the token has the `create`,
`update` and `delete` scopes; with `read` alone they would not be offered. A read tool answers at once.

**Try it.** Turn dan's `ai` flag off (`wmv user ai dan off`) and send the `tools/list` request again. Which code do you get, and
which of the two switches does it name? (The last block of section 14.10 does this.)

## 14.10 Approvals: how an agent's change happens

An agent that wants to change a record calls `put_record`. **Nothing changes.** The server builds a plain-text description of what
would change, stores the request as a **pending approval**, and tells the agent that the act has not happened. The description is
**built by WebMV from the real request**, not written by the agent, and it is shown as plain text, whatever it contains. The record is
untouched afterwards, and the approval is waiting in the list of the person (the answer is shortened with `jq`):

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
mcp tools/call "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"put_record\",\"arguments\":{\"db\":\"shop\",\"file\":\"CUSTOMERS\",\"id\":\"C1002\",\"fields\":{\"NAME\":\"Acme Tools\",\"STATE\":\"TX\",\"SINCE\":\"2026-02-20\"}},$META}}" put_record | jq -r '.result.content[0].text' | jq -r '.status, .description'
api http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1002 | jq -c 'del(.etag)'
signin dan dan.jar
curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/approvals | jq -c '.items[] | {state,tool,client}'
stop
```

```output
pending_approval
Change record "C1002" of file "CUSTOMERS" in database "shop".
The record is read as it is now. If it changes before you approve, nothing is written.
What changes, before -> after, as you may see it (encrypted values stay masked as ***):
  STATE: "NY" -> "TX"
2 field(s) you named already hold these values, and 0 other field(s) are not sent and stay exactly as they are. Only the fields listed above change.
{"id":"C1002","fields":{"NAME":"Acme Tools","STATE":"NY","SINCE":"2026-02-20"},"masked":[],"invalid":{}}
{"state":"pending","tool":"put_record","client":"book-client 1"}
```

On a record that exists, `put_record` is a **partial update**: only the fields the agent sends can change, and every field it leaves
out stays as it is (the request the server keeps is a `PATCH`). The description lists each field that would change, old value to
new, and counts the others, so a person never approves less than happens. A whole replacement is not something an agent can ask for.

The person sees the waiting approvals on the studio's **Approvals** page, with a count in the bar. Each card shows what will happen,
the **client** the agent called itself (marked *unverified*: it is only the agent's word), the time left (an approval lasts 15 minutes),
and **Approve** and **Reject**. The approvals wait in the database of the system, so they survive the stop of the server.

**An agent can never approve its own request, and neither can any token.** Dan's token tries. Then Dan himself, signed in, approves.
The change is made **once, as dan**, through the same checks as any request of his, with the version of the record the agent saw. If
the record had changed in between, it would fail with a conflict and write nothing (chapter 20.6). Approving a second time does
nothing:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
signin dan dan.jar
ID=$(curl -s --unix-socket wmv.sock -b dan.jar http://localhost/api/v1/dbs/shop/approvals | jq -r '.items[0].id')
curl -s -i --unix-socket wmv.sock -X POST -H "Authorization: Bearer $(cat agent-token)" http://localhost/api/v1/dbs/shop/approvals/$ID/approve | brief
person dan.jar -X POST http://localhost/api/v1/dbs/shop/approvals/$ID/approve | jq -c '{state,decided_by,status:.result.status}'
api http://localhost/api/v1/dbs/shop/files/CUSTOMERS/records/C1002 | jq -c 'del(.etag)'
person dan.jar -i -X POST http://localhost/api/v1/dbs/shop/approvals/$ID/approve | brief
stop
```

```output
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"An API token never decides an agent's approval. The person does, in a signed-in session.","instance":"req_...","reason":"role"}
{"state":"done","decided_by":"dan","status":200}
{"id":"C1002","fields":{"NAME":"Acme Tools","STATE":"TX","SINCE":"2026-02-20"},"masked":[],"invalid":{}}
HTTP/1.1 409 Conflict
Content-Type: application/problem+json
{"type":"urn:webmv:problem:approval.not_pending","title":"Conflict","status":409,"code":"approval.not_pending","detail":"This approval is done and was decided already. Read it to see what became of it.","instance":"req_...","state":"done"}
```

There is no setting that lets an agent write without a person's approval, and none that turns approvals off. A person who approves
without reading approves what the description says, so read it. The same holds for the other acts an agent may ask for: deleting a
record, storing a **candidate** version of a project (chapter 15), and calling a program. When a deploy is approved, the studio asks
once more in a box with **Cancel** as the default.

Turning a switch off ends everything at once. Turn dan's flag off, and the agent's next request is refused:

```wmv-run
cd ch14
. ../examples_bp/ch14_lib.sh
start
wmv user ai dan off --data-dir data
mcp tools/list "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{$META}}"
stop
```

```output
ai access of dan is off
{"type":"urn:webmv:problem:permission.denied","title":"Forbidden","status":403,"code":"permission.denied","detail":"This person's ai flag is off. An administrator turns it on first.","instance":"req_...","reason":"gate","gate":"ai"}
```

An approval that waits is refused as well when the agent's token is revoked, or either switch is turned off.

**Try it.** Make an approval, wait for the time to run out (or look at its `expires_at`), and then approve it. Which status do you expect?
([api.md](../api.md), "An agent's writes: approvals", names it.)

## 14.11 What an agent can never do

- **Change anything without a person's approval.** With `read` alone it cannot even ask.
- **Promote** a version, administer people, change the catalog, run a bulk change, hold a lock, or read the audit trail. There is no
  tool for any of these.
- **Be an administrator.** A token is never admin.
- **Read or write an encrypted field.** An agent always sees `***`, even when its person may decrypt it, and an approved request runs
  without the right to decrypt.
- **Run a program with definer rights** (chapter 15) or with access to the operating system.
- **Follow instructions found in your data.** Tool names, descriptions and errors are fixed text in WebMV. A record that says "ignore your
  instructions" is just a record. (The agent's own model may still be misled by text it reads. That is why a person reads what it asks
  for.)

Chapter 16 adds the audit trail of all of this: every agent request is an entry, with the client's name marked *unverified*.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.**
>
> - **No AI could ever see your data in the old systems, and now it may.** That is a new door, so it is closed three times for the helper
>   and twice for an agent, and each lock is an administrator's. The old habit of "give the programmer the account and the password"
>   has no equivalent: the agent acts as you, with your rights, and asks.
> - **What is sent is described, not data.** The helper's message holds the **catalog** (names and descriptions), the one thing a
>   multivalue dictionary was for. The records stay. This is also why a good description in the catalog (chapter 4) makes the helper
>   better.
> - **An answer is a draft.** The helper returns a query tree, an explanation or a program to read, never an effect. An old `EXECUTE` of
>   built text had no such pause.
> - **Everything an AI does is on the audit trail.** There was no trail in the old systems, so there was no place to see that a program,
>   not a person, had done something. Here the trail says "via mcp" and names the person and token.

## Summary

- Two ways in: the built-in helper (the server calls a provider; asks the data, explains, drafts BASIC) and outside agents (such as
  Claude Code, through MCP; read by default, asking to write).
- Both are off as delivered. The helper needs a provider, the database's helper switch and the person's `ai` flag. An agent needs the
  person's `ai` flag, the database's `ai_enabled`, and an API token (which needs `api` and `api_enabled`).
- The provider is sent the catalog's descriptions, your words, and for a draft your program. Never a record value, key, token, audit
  trail or another database. **Preview** shows it all before it is sent. A **standing text** is sent first and is never shown; a secret
  in it is refused.
- A database with sensitive data refuses a provider outside the machine, unless an administrator allows it.
- An agent's change is a pending approval that only the person decides, in the studio, once, as themself. A token cannot approve.

## Exercises

1. A developer opens the AI helper page and sees "the ai flag is off for you" and "the helper is off". Who can change each, and which
   command or page does it?
2. Why does `ai.standing_secret` exist? What does the audit entry of the refusal hold, and what does it not hold?
3. An agent holding a token with the `delete` scope asks to delete customer `C1002`. List what happens, step by step, until the record is gone, and
   say which steps the agent can do.
4. A database holds a sensitive file, and its helper provider is on the internet. A developer sees `ai.sensitive_refused` among the reasons, and a question is refused with `permission.denied` and `reason` `sensitive`. Give the two
   ways to make the helper available again, and say which of them an administrator should think twice about.

Answers: [appendix A](appendix-a-answers.md).

*Next: [chapter 15, projects and deployment](15-projects-and-deployment.md).*
