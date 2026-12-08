Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# examples_bp: the programs of "Introduction to WebMV"

Every BASIC program printed in the book is also a file here, so you can load it, run it and change it. A WebMV project is a folder with
a `programs/` folder of `.bas` files; this folder is one. The name `examples_bp` is "examples, BASIC programs".

- `programs/chNN_short_name.bas`: one file per example, named for its chapter. The first line of each is a comment that names the
  chapter and section. The file is **exactly** the program in the book; a test compares them.
- `../examples_bp_errors/programs/`: the examples that are **meant to fail** (a misspelt name, text used as a number, the old
  forms). They are kept in a separate folder so that `wmv project check` of this one stays clean.

## Run one example

From this folder:

```
wmv basic run programs/ch06_hello.bas
```

A program that reads or writes records also needs a database (`--db main --data-dir DIR --key-file FILE`, as the chapter says); the
examples of chapter 6 need none. To run one that is meant to fail, go to `docs/book/examples_bp_errors` and run it the same way.

## Check them all

Make a project of the programs, a folder `myproject` that holds a copy of `programs`, and check it:

```
mkdir myproject
cp -r programs myproject/
wmv project check myproject
```

It compiles every program and prints `74 program(s), 0 file(s) checked: 0 error(s), 1 warning(s)`. Without `--db` it checks the
programs and the shape of the files, and says so; it does not check them against a catalog. The one warning is `B0117` (an unknown function, which the checker can only warn about) on the
`select(...)` of `ch07_select.bas`: the checker knows that function only when it can read the catalog.

This folder, `examples_bp`, holds more than one project: `ch15_shop` and `ch15_shop_totals` are small projects of their own, for
chapter 15. A program of a project is always `programs/NAME.bas`, so `wmv project check` of the whole of `examples_bp` reports the
programs inside those two folders as misplaced. Check each of them as a project (chapter 15 does).

## Deploy them into a database

Checking stores nothing. To store the programs as a candidate version in a database (made as in chapter 2, with at least one user
added so that the system database exists), with the server stopped:

```
wmv project deploy myproject --db main --data-dir /srv/mydata
```

It answers `deployed version 1 as a CANDIDATE: 74 programs, 0 files`. The candidate runs for nobody until it is made live with
`wmv deployment promote 1 --db main`; the deploy prints that command
([basic.md](../../basic.md#programs-in-a-project-deployed-and-live)). The chapters that use a database say which examples need one.
