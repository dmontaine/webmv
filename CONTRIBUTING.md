<!-- Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0. -->

# Contributing to WebMV

Improvements, ideas and vision are welcome.  This page says what a contribution must be, so that WebMV can stay free for anyone
to use, commercially or as a hobby.

## The licence of your contribution

WebMV's source and binaries are under the **BSD 2-Clause License** (see [`LICENSE`](LICENSE)); the documentation is under CC BY-SA
4.0; the client libraries are BSD 2-Clause.  By sending a contribution you agree that it is under the same licence as the part it
joins, and that you have the right to give it so.  Every source file starts with the licence header kept in
`cleanroom/LICENSE-HEADER.txt`; a new file carries it.  A new dependency needs its licence recorded in
[`cleanroom/NOTICES.md`](cleanroom/NOTICES.md), and only permissive licences (MIT, BSD, Apache-like) are accepted.

## The clean-room rule

WebMV contains **no GPL or other copyleft code, ever**.  So:
- **Never** copy, translate or "port" code or text from SD Core, from any other GPL- or LGPL-licensed MultiValue system, or from
  anything you may not give away under BSD-2.  Do not paste it, do not retype it from memory, and do not read it and write "the
  same thing".
- **Ideas may come from anywhere** - other databases, other MultiValue systems, other products.  An idea is written in your own
  words and your own design, and the source is named where it matters.
- **Text and code may come only from MIT, BSD or Apache-like sources**, with their notice kept and recorded in
  `cleanroom/NOTICES.md`.  A source's own text is never copied; ideas are put in our own words.
- If you are not sure where something came from, say so in the pull request instead of guessing.

A contribution that does not meet this rule cannot be accepted, however good it is.

## The checks and the book

A change is accepted when the project's checks pass, so run them before sending it:
- build: `cd tfmd && cargo build` (the crates are vendored; the build is offline);
- the tests of the crates you touched, and the workspace's tests: `bash cleanroom/verifier/run/run.sh workspace LABEL` (a full run
  is long and uses a lot of memory - run one heavy job at a time);
- the end-to-end checks in `cleanroom/verifier/` for the area you changed (each script's header says how to run it);
- the book: `cd docs/book && python3 -I ../../cleanroom/verifier/book-check.py <binary dir> CHAPTER.md ...` - every example in the
  documentation and the book is run, so a change that alters the program's output must update them.

A change that adds a door, a right, a way to write or a way for data to leave needs a short security note in the pull request: who
may use it, what it can read or change, what is audited, and what it does as delivered (closed).

Some of these files and checks are kept in a private working folder and are not in this repository; say in the pull request what
you ran and what you could not.

## Naming

The product is **WebMV**, with a capital W, a capital M and a capital V.  The command is **`wmv`**, in lower case, exactly as typed.
Use `WebMV` in prose, headings and messages the program prints, and `wmv` where a command is typed or quoted.  The tagline is
"WebMV - Web Multi-value Database".

## Reporting a security problem

Do not open a public issue for it; follow [`SECURITY.md`](SECURITY.md).
