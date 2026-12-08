Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Chapter 17. Jobs and the scheduler

**Goal.** By the end of this chapter you can make a program run by itself, every weekday morning or once on a day you choose; you
know what WebMV does when a run fails, takes too long or is missed because the server was stopped; you can read what every run did; and
you know whose rights a job has.

**What you need.** A built `wmv` on your path, and the folder `docs/book/examples_bp/` ([its README](examples_bp/README.md)); every
command is typed in that folder. The chapter makes its own small `shop` database in the first section. It helps to have read
[chapter 6](06-basic-from-the-beginning.md), which teaches the language of the programs. The reference page for this chapter is
[scheduler.md](../scheduler.md).

## 17.1 A program that can run on its own

Some work should happen without anybody pressing a key: counting the open orders every morning, sending a reminder, closing the day.
You write that work as an ordinary BASIC program, deploy it, and tell WebMV when to run it. The pair of "this program" and "at these
times" is a **job**.

First a small database. It has one file, `ORDERS`, with a date, a status and an amount. (Chapters 3 and 4 explain these commands; the
password is made up.) The time zone matters for a schedule, because "06:30" is a time on somebody's clock; the last command says the
shop's clock is in Paris.

```wmv-run
wmv db create shop --data-dir data17
echo 'made-up-password-17' | wmv user add alice --admin --password-stdin --data-dir data17
wmv user role alice developer --db shop --data-dir data17
wmv catalog define ORDERS --data-dir data17 --db shop
wmv catalog field ORDERS ORDER_DATE --type date --data-dir data17 --db shop
wmv catalog field ORDERS STATUS --type text --data-dir data17 --db shop
wmv catalog field ORDERS AMOUNT --type 'number(2)' --data-dir data17 --db shop
wmv catalog timezone Europe/Paris --data-dir data17 --db shop
```

```output
made master key file data17/system.master (a development convenience: keep it apart from the data)
created database shop
created user alice with the admin role (the admin password and the second factor are set at the first sign-in)
alice is developer of shop
{"file":"ORDERS","keyspace":40,"catalog_version":1,"affected_programs":[]}
{"file":"ORDERS","field":"ORDER_DATE","id":1,"pos":1,"catalog_version":2,"affected_programs":[]}
{"file":"ORDERS","field":"STATUS","id":2,"pos":2,"catalog_version":3,"affected_programs":[]}
{"file":"ORDERS","field":"AMOUNT","id":3,"pos":3,"catalog_version":4,"affected_programs":[]}
{"time_zone":"Europe/Paris","catalog_version":5,"affected_programs":[]}
```

A program to put five orders in the file:

```wmv-basic file=ch17_load_orders.bas
// Chapter 17, section 17.1: Load a few orders for the jobs to work on
write '20260401':fm:'OPEN':fm:'100.00' to orders, 'o1'
write '20260409':fm:'PAID':fm:'250.50' to orders, 'o2'
write '20260410':fm:'OPEN':fm:'75.25' to orders, 'o3'
write '20260412':fm:'PAID':fm:'20.00' to orders, 'o4'
write '20260502':fm:'OPEN':fm:'10.00' to orders, 'o5'
print 'loaded 5 orders'
end
```

And the program the jobs will run. It reads every order, counts the open ones and adds up what they come to:

```wmv-basic file=ch17_open_orders.bas
// Chapter 17, section 17.1: A program a job can run - how many orders are open and what they come to
select orders
count = 0
total = 0
loop
   readnext id else exit
   if not has(orders, id) then
      continue
   end if
   order = read(orders, id)
   if order.status = 'OPEN' then
      count = count + 1
      total = total + order.amount
   end if
repeat
print count:' open orders, worth ':total
end
```

```wmv-run
wmv basic run programs/ch17_load_orders.bas --db shop --data-dir data17 --key-file data17/system.master
wmv basic run programs/ch17_open_orders.bas --db shop --data-dir data17 --key-file data17/system.master
```

```output
loaded 5 orders
3 open orders, worth 185.25
```

That ran the program once, by hand, with `wmv basic run`. A job runs a **deployed** program, one that has been stored in the database
by `wmv project deploy` (chapter 15), and runs it inside the server. Make a small project folder `jobs` with this chapter's programs and
deploy it:

```wmv-run
mkdir -p jobs/programs
cp programs/ch17_open_orders.bas programs/ch17_always_fails.bas programs/ch17_never_ends.bas jobs/programs/
wmv project deploy jobs --db shop --promote --data-dir data17
```

```output
deployed version 1 and made it live (it replaces version 0): 3 programs, 0 files
```

Now run the deployed program once as a job, as `alice`:

```wmv-run
wmv job run ch17_open_orders --db shop --user alice --data-dir data17
```

```output
3 open orders, worth 185.25
job run.ch17_open_orders run 1: ok
```

Three things to notice.

- `wmv job run PROGRAM --user alice` runs a deployed program once, now, **as alice**. What the program prints is kept with the run.
- The run has a name, `run.ch17_open_orders`, and a number, `run 1`, and a result, `ok`.
- A database has one owner at a time ([chapter 2](02-installing.md)). Here no server runs, so the command line opens the database
  itself. When `wmv serve` runs, `wmv job` is sent to it through its administration socket (as `root` or the `wmv` user), and the
  same things can be done over the API ([api.md](../api.md#jobs)).

**Try it.** Run the same command again. What is the number of the run now?

## 17.2 Making a job

A job has an **id** (its name), a **program**, a **schedule** and the **person** it runs as. `wmv job schedule` makes one:

```wmv-run
wmv job schedule nightly ch17_open_orders --db shop --user alice --schedule "weekdays 06:30" --retries 2 --retry-wait 30 --missed run-once --time-seconds 60 --data-dir data17 | grep -v '^  20'
```

```output
schedule: weekdays 06:30  (time zone Europe/Paris)
the next run times:
job nightly defined: ch17_open_orders as alice
```

The command also prints the next five times the job will run, before it saves, so you can see that the schedule means what you meant.
The five dates change every day, so the command above hides them with `grep -v '^  20'`; run it without that and you will see them.

What the options say:

| Option | Meaning |
|---|---|
| `--schedule "weekdays 06:30"` | when: Monday to Friday at 06:30, by the database's clock |
| `--retries 2 --retry-wait 30` | if a scheduled run fails, try again up to twice, the first time after 30 seconds (section 17.5) |
| `--missed run-once` | if the server was stopped when a run was due, run once when it starts (section 17.5) |
| `--time-seconds 60` | stop a run that lasts more than 60 seconds (section 17.4) |

Without `--schedule` (or `--every`, `--daily`) a job has no times: it only runs when somebody runs it. `wmv job list` shows every job:

```wmv-run
wmv job list --db shop --data-dir data17 | cut -f1-4,6
```

```output
nightly	ch17_open_orders	alice	weekdays 06:30	missed run once, retries 2
```

(The full line also shows the time of the next run, which changes every day; `cut` leaves it out. The columns are separated by tabs.)

You can run a job now by its id, as it is defined, and read its history with `wmv job runs`. Each run is a line: its number, when it
began, its result, what started it and how much it printed. The time of a run changes every time, so `cut -f1,3-` leaves it out:

```wmv-run
wmv job run nightly --db shop --data-dir data17
wmv job runs nightly --db shop --data-dir data17 | cut -f1,3-
```

```output
3 open orders, worth 185.25
job nightly run 1: ok
run 1	ok	manual (command line)	28 bytes of output
```

Every run, skip, retry and stop is kept, with its output, and is also written to the audit trail ([chapter 16](16-security-in-practice.md)).
A run you start by hand says so (`manual (command line)`); a run the scheduler starts says `schedule`.

**Try it.** Define a second job, `weekly_check`, for the same program with `--schedule "weekly mon 09:00"`. Run `wmv job list` and
see both.

## 17.3 Saying when: schedules

A schedule is one line of plain words, checked when you save it. The forms:

| Form | Meaning |
|---|---|
| `every N minutes` / `every N hours` | N minutes (1 to 1440) or hours (1 to 168) of elapsed time between runs |
| `hourly at :MM` | every hour at minute MM |
| `daily HH:MM` | every day |
| `weekdays HH:MM` | Monday to Friday |
| `weekly mon[,wed,...] HH:MM` | on the named days |
| `monthly D HH:MM` | on day D of each month (1 to 28), or `last` for the last day |
| `once YYYY-MM-DD HH:MM` | one time only; a time in the past is refused |
| ... `between HH:MM and HH:MM` | a **window**: a repeating schedule that runs only inside it, both ends included |

Case and extra spaces do not matter. Times are the **database's time zone**: `wmv catalog timezone Europe/Paris --db shop` was the command
that set it. Days 29 to 31 are not offered for `monthly`, because they would skip some months; `last` is the way.

You do not have to define a job to try a schedule. `wmv job next` prints the times a schedule gives, one on a line, as the date, the
time and the offset from UTC at that moment. `--from` is a moment of the database's zone to start after, which makes the answer the same
every day, and `--count` says how many. The job you made, from a Friday evening:

```wmv-run
wmv job next nightly --db shop --count 3 --from "2026-11-27 07:00" --data-dir data17
```

```output
2026-11-30 06:30 +01:00
2026-12-01 06:30 +01:00
2026-12-02 06:30 +01:00
```

The weekend was skipped. A **window** makes a repeating schedule run only inside certain hours. Here the runs are laid out from the
start of the window and the last of the day is at 09:00, so the next run after 08:50 on one day is the 09:00 of that day, and the one
after it is 08:00 of the next:

```wmv-run
wmv job next --db shop --schedule "every 15 minutes between 08:00 and 09:00" --from "2026-11-24 08:50" --count 4 --data-dir data17
```

```output
2026-11-24 09:00 +01:00
2026-11-25 08:00 +01:00
2026-11-25 08:15 +01:00
2026-11-25 08:30 +01:00
```

A window may cross midnight:

```wmv-run
wmv job next --db shop --schedule "hourly at :15 between 22:00 and 02:00" --from "2026-11-24 21:00" --count 5 --data-dir data17
```

```output
2026-11-24 22:15 +01:00
2026-11-24 23:15 +01:00
2026-11-25 00:15 +01:00
2026-11-25 01:15 +01:00
2026-11-25 22:15 +01:00
```

Some more forms: two days of the week, the last day of a month (note that the offset changes in March, when summer time begins), and
a single time:

```wmv-run
wmv job next --db shop --schedule "weekly mon,fri 09:30" --from "2026-11-27 10:00" --count 3 --data-dir data17
wmv job next --db shop --schedule "monthly last 23:30" --from "2028-02-01 00:00" --count 3 --data-dir data17
wmv job next --db shop --schedule "once 2027-01-05 09:00" --from "2026-11-24 12:00" --data-dir data17
```

```output
2026-11-30 09:30 +01:00
2026-12-04 09:30 +01:00
2026-12-07 09:30 +01:00
2028-02-29 23:30 +01:00
2028-03-31 23:30 +02:00
2028-04-30 23:30 +02:00
2027-01-05 09:00 +01:00
```

**Summer time.** Clocks that change twice a year need rules, and WebMV states them. A time that does not exist on the day the clock jumps
forward runs at the first minute after the jump. A time that happens twice, when the clock goes back, runs **once**, at its first
occurrence. `every N minutes` and `every N hours` count elapsed time, so a change of the clock does not move them.

```wmv-run
wmv job next --db shop --schedule "daily 02:30" --from "2027-03-27 12:00" --count 3 --data-dir data17
wmv job next --db shop --schedule "daily 02:30" --from "2027-10-30 12:00" --count 3 --data-dir data17
```

```output
2027-03-28 03:00 +02:00
2027-03-29 02:30 +02:00
2027-03-30 02:30 +02:00
2027-10-31 02:30 +02:00
2027-11-01 02:30 +01:00
2027-11-02 02:30 +01:00
```

On 28 March 2027 the clocks in Paris go from 02:00 to 03:00, so `02:30` does not exist and the job runs at 03:00. On 31 October they go
back, 02:30 happens twice, and the job runs at the first one (`+02:00`).

**A bad schedule is refused, with the reason, and nothing is saved.** The exit status is 1:

```wmv-run
wmv job schedule bad ch17_open_orders --db shop --user alice --schedule "daily 25:00" --data-dir data17
```

```output exit=1
wmv job: the schedule is refused: "25:00" is not a time: write HH:MM, 00:00 to 23:59
```

```wmv-run
wmv job schedule old ch17_open_orders --db shop --user alice --schedule "once 2020-01-01 00:00" --data-dir data17
```

```output exit=1
wmv job: the schedule is refused: that time has already passed, so it would never run
```

```wmv-run
wmv job next --db shop --schedule "monthly 31 09:00" --data-dir data17
```

```output exit=1
wmv job: the schedule is refused: "31" is not a day of the month: monthly takes 1 to 28, or `last` (29 to 31 would skip months)
```

```wmv-run
wmv job next --db shop --schedule "daily 09:00 between 10:00 and 18:00" --data-dir data17
```

```output exit=1
wmv job: the schedule is refused: 09:00 is outside the window 10:00 to 18:00: it would never run
```

```wmv-run
wmv job next --db shop --schedule "every 5 days" --data-dir data17
```

```output exit=1
wmv job: the schedule is refused: every 5 days: the unit is minutes or hours, not "days"
```

A schedule that could never run is refused when you write it, not discovered a year later.

**Try it.** Preview `weekly sat,sun 10:00` for five times starting from `2026-11-24 12:00`. Then preview `daily 24:00` and read the answer.

## 17.4 When a run fails, or does not stop

A run can end three ways other than `ok`: it can **fail**, it can run for **too long**, or it can be **skipped** (section 17.5). Each
leaves a record, so nothing is lost silently.

A program that fails. This one looks for an order that is not there and throws an error:

```wmv-basic file=ch17_always_fails.bas
// Chapter 17, section 17.4: A program that always fails, to see what a job records
if has(orders, 'o99') then
   order = read(orders, 'o99')
   print order.status
else
   throw 'order o99 is missing'
end if
end
```

```wmv-run
wmv job run ch17_always_fails --db shop --user alice --data-dir data17
```

```output exit=1
job run.ch17_always_fails run 1: failed: {"type":"https://webmv.invalid/errors/order o99 is missing","code":"order o99 is missing","title":"Unhandled exception order o99 is missing","program":"ch17_always_fails","line":6,"data":"","stack":[{"program":"ch17_always_fails","line":6}]}
```

The command ended with exit status 1, and the message names the program and the line. The run is in the history:

```wmv-run
wmv job runs run.ch17_always_fails --db shop --data-dir data17 | cut -f1,3-
```

```output
run 1	error	manual (command line)	0 bytes of output
```

A program that never ends is stopped by the **time limit**. Every run has one: the default is 300000 milliseconds, five minutes, and
`--time-seconds` sets it for a job. This program counts for ever:

```wmv-basic file=ch17_never_ends.bas
// Chapter 17, section 17.4: A program that never ends, to see the time limit
n = 0
loop
   n = n + 1
repeat
end
```

A job with a limit of one second (`--every 3600` means one run each hour; a plain number of seconds still works as an older form of the
schedule):

```wmv-run
wmv job schedule slow ch17_never_ends --db shop --user alice --every 3600 --time-seconds 1 --data-dir data17
```

```output
job slow defined: ch17_never_ends as alice
```

```wmv-run
wmv job run slow --db shop --data-dir data17
```

```output exit=1
job slow run 1: failed: {"type":"https://webmv.invalid/errors/sys.limit.time","code":"sys.limit.time","title":"The run exceeded its time limit","program":"ch17_never_ends","line":4,"data":"","stack":[{"program":"ch17_never_ends","line":4}]}
```

```wmv-run
wmv job runs slow --db shop --data-dir data17 | cut -f1,3-
```

```output
run 1	timeout	manual (command line)	0 bytes of output
```

The run stopped after one second, its status is `timeout` and its error code is `sys.limit.time`. A timeout counts as a failure when
retries are counted (next section). The limit holds in every kind of run: the scheduler's, `wmv job run` and the API's run route.

A run's status is one of `ok`, `error`, `timeout` and `skipped`.

**Try it.** Change `--time-seconds 1` to `--time-seconds 0.2` for a new job id, `slower`, and run it. Does the answer change?

## 17.5 When the server was stopped, and when a run is retried

Scheduled runs are made by the running server: **the scheduler is a part of `wmv serve`**, which looks at every database once a second.
`wmv job run` does not need it, but nothing happens at 06:30 if the server is stopped at 06:30. So WebMV has rules for what to do when it
starts and finds that a time has gone by. You choose the rule for each job:

- `--missed skip` (the default): a missed run is **skipped and recorded**. It is not made up.
- `--missed run-once`: **one** run when the server starts. Never a burst of catch-up runs, however many times were missed. A time that is
  less than two minutes late is not "missed": it is a late tick and simply runs.

And for a run that fails or times out:

- **Retries.** None by default. `--retries N` (0 to 10) tries a failed scheduled run again after `--retry-wait` seconds, and doubles the
  wait each time, up to a day: 60 s, 120 s, 240 s, and so on. A run you started by hand is never retried. A success clears the count. If
  the next scheduled time comes before the retry, that time takes over and the count starts again.
- **Overlap.** A run still going when the next time comes is **not** started again. A `skipped` record (`job.skipped.overlap`) is made.

These rules were watched on a real server. Three jobs were defined, each to run `every 1 minutes`: `watch_ok` with `--missed run-once`,
`watch_skip` with the default, and `flaky` (the program that always fails) with `--retries 2 --retry-wait 5`. Then the server stayed
**stopped for three minutes**, was started for two and a half minutes (`wmv serve --data-dir data17 --no-socket --port 18733`, ended
with a termination signal), and the runs were listed. This takes minutes, so it is shown here and is not run again by the book's test. The listings
leave out the time with `cut -f1,3-`:

```
wmv job runs watch_ok --db shop --data-dir data17 | cut -f1,3-
```

```
run 3	ok	schedule	28 bytes of output
run 2	ok	schedule	28 bytes of output
run 1	ok	schedule (missed)	28 bytes of output
```

`watch_ok` ran once when the server started, marked `schedule (missed)`, though several minutes had been missed. Then it ran every minute.

```
wmv job runs watch_skip --db shop --data-dir data17 | cut -f1,3-
```

```
run 3	ok	schedule	28 bytes of output
run 2	ok	schedule	28 bytes of output
run 1	skipped	schedule	0 bytes of output	job.skipped.missed
```

`watch_skip` has a `skipped` record with the reason `job.skipped.missed` where the first run would have been, and then it carried on.

```
wmv job runs flaky --db shop --data-dir data17 | cut -f1,3-
```

```
run 6	error	schedule	0 bytes of output	retry 1
run 5	error	schedule	0 bytes of output
run 4	error	schedule	0 bytes of output	retry 2
run 3	error	schedule	0 bytes of output	retry 1
run 2	error	schedule	0 bytes of output
run 1	skipped	schedule	0 bytes of output	job.skipped.missed
```

Read it from the bottom. Run 1 is the skipped, missed time. Run 2 is the first scheduled run, and it failed. Run 3 is `retry 1`, five
seconds later, and run 4 is `retry 2`, ten seconds after that: the wait doubled. After the second retry the job gave up on that failure.
Run 5 is the next scheduled run, a minute after the last retry (`every 1 minutes` counts the time between runs), and run 6 is its
`retry 1`. Each retry is its own record with its try number, and each failure is in the audit trail.

**Try it.** Define a job for `ch17_always_fails` with `--retries 3` and no `--schedule`. What does `wmv job schedule` say?

## 17.6 Whose job is it?

A job runs **as the person who defined it**, with that person's rights **as they are when it runs**. It does not run with the rights of
whoever started it, and not with a master key. If the person's right to the database is taken away, the job stops working at the next run.

```wmv-run
echo 'made-up-password-18' | wmv user add rita --password-stdin --data-dir data17
wmv user role rita user --db shop --data-dir data17
wmv job schedule rita_nightly ch17_open_orders --db shop --user rita --schedule "daily 07:00" --data-dir data17 | grep -v '^  20'
wmv job run rita_nightly --db shop --data-dir data17
```

```output
created user rita
rita is user of shop
schedule: daily 07:00  (time zone Europe/Paris)
the next run times:
job rita_nightly defined: ch17_open_orders as rita
3 open orders, worth 185.25
job rita_nightly run 1: ok
```

Now take away Rita's grant on the shop and run the job again:

```wmv-run
wmv user revoke rita --db shop --data-dir data17
wmv job run rita_nightly --db shop --data-dir data17
```

```output exit=1
rita has no grant in shop any more
wmv job: rita has no standing in shop
```

The job did not run. The second line is the job's answer: Rita no longer has a place in `shop`. Locking Rita's account does the same. This
is the rule that stops a job from keeping a right that a person has lost, and it is why a job over the API that is changed by someone else
**runs as that person from then on**: a job never runs with more rights than the last person to touch its definition.

To remove a job, cancel it. The history of its runs stays:

```wmv-run
wmv job cancel rita_nightly --db shop --data-dir data17
wmv job list --db shop --data-dir data17 | cut -f1-4,6
wmv job runs rita_nightly --db shop --data-dir data17 | cut -f1,3-
```

```output
cancelled job rita_nightly
nightly	ch17_open_orders	alice	weekdays 06:30	missed run once, retries 2
slow	ch17_never_ends	alice	every 3600 s	missed skip, retries 0
run 1	ok	manual (command line)	28 bytes of output
```

**Try it.** Cancel the `slow` job so that it does not stay in the list.

## 17.7 Notices by mail

When a job fails at night, someone should hear about it. WebMV can send mail through the mail system already running on the same
machine ([mail.md](../mail.md)): it builds the message, refuses a bad address or a line break in a header, and speaks SMTP to the
loopback address only, never out to the internet and never with a password. That is the **mail library**, and it is built.

What is **not built yet** is the part that sends a notice when a job fails or reports when it finishes: the features that use the library
(notices, job reports, sign-in codes) are for a later stage. Today a job tells you what it did in three places, and none of them is
mail: the history of its runs (`wmv job runs`, or `GET /api/v1/dbs/{db}/jobs/{id}/runs` on the API), the run's own output, and the audit trail.
A person who wants a morning message today has to look at the history. This book will come back to it when it is built.

## Coming from MV

> **Coming from MV: what changed in this chapter, and why.**
>
> - **A job is a record of the database, not a `cron` line.** In older systems nightly work is a `cron` entry that logs in and runs a
>   command, with the password or the account of whoever wrote it. Here the schedule lives with the data, is checked when it is saved,
>   and shows its next five times before it is kept.
> - **A job has a person, not an account that is always logged in.** It runs as the person who defined it, with their rights as they are
>   at that moment, so removing a person's right stops their jobs.
> - **A time limit on every run, five minutes unless you say.** A program that loops for ever is stopped and recorded as `timeout`
>   instead of holding a process, a lock or a licence for ever.
> - **A missed run is skipped, or run once. It is never repeated in a burst.** Starting a server after a long stop does not run fifty
>   catch-up jobs at once.
> - **Retries are a rule of the job, not a loop in your program.** A scheduled run that fails is tried again after a wait that doubles;
>   a run you start by hand is never retried.
> - **Times are the database's clock, and summer time has stated rules.** A time that does not exist runs after the jump; a time that
>   happens twice runs once. Nothing is run twice or lost by a change of clock.
> - **Every run leaves a record and an audit entry.** There is no log file to rotate or lose: the history is in the database.

## Summary

- A **job** is a deployed program, a schedule and the person it runs as. `wmv job schedule` makes one, `wmv job run` runs one now,
  `wmv job runs` shows its history, `wmv job cancel` removes it.
- A schedule is one line (`weekdays 06:30`, `every 15 minutes between 08:00 and 09:00`, `once 2027-01-05 09:00`) in the database's time
  zone; a bad one is refused with the reason. `wmv job next` previews times.
- A run is `ok`, `error`, `timeout` or `skipped`, and every run is kept and audited. The time limit defaults to five minutes.
- A missed run is skipped (default) or run once; a failed scheduled run is retried with a wait that doubles; a run still going is not
  started again.
- Scheduled runs happen in the running server.
- A job runs as the person who defined it, with their rights as they are when it runs.
- The mail library is built; notices that use it are not built yet.

## Exercises

Answers are in [appendix A](appendix-a-answers.md#chapter-17).

1. Write a schedule for a job that runs on the first of each month at 08:00, and check it with `wmv job next`. Which three dates does it
   give, starting from `2026-11-24 12:00`?
2. Write a schedule for a job that runs every two hours but only between 08:00 and 18:00. Preview the five times from
   `2026-11-24 17:00`.
3. You want the job `nightly` to be tried again if a run fails. Which two options of `wmv job schedule` do you add for three retries
   with a first wait of 20 seconds, and how long is the wait before the second retry?
4. A job has run as `alice` for months. Today `alice` leaves the company and an administrator removes her grant on `shop`. What happens at
   the job's next run, and what should be done about the job?
