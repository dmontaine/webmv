// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What `describe --json` says about each statement and function that runs: a signature, a one-line meaning and an
//! example.  The language server and the plugin's reference read it from `describe` (the table that stood in
//! `basic-lsp/src/reference.rs` is this one).  A statement or function with no entry here still has a signature
//! derived from the tables (`describe` marks it `derived`); a test checks that every example here checks clean and
//! that every entry names something that runs.

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub name: &'static str,
    pub signature: &'static str,
    pub line: &'static str,
    pub example: &'static str,
}

macro_rules! e {
    ($n:expr, $s:expr, $l:expr, $x:expr) => {
        Entry { name: $n, signature: $s, line: $l, example: $x }
    };
}

pub const STATEMENTS: &[Entry] = &[
    e!("print", "print item [: item ...]", "Writes the items, then a line end; a trailing `:` keeps the cursor on the line.  An Invalid value prints as <invalid: text>.", "total = 3\nprint 'total ':total\n"),
    e!("read", "rec = read(file, id)", "Reads a record into the variable (a function now: `read x from f, id` is gone); `has(file, id)` asks first, and a record that is not there is `record.missing`.", "if has(customer, 'c1') then\n   rec = read(customer, 'c1')\n   print rec\nend if\n"),
    e!("write", "write value to file, id", "Writes a record; a value that does not fit a checked typed field raises record.invalid, naming the field.", "write 'x' to customer, 'c1'\n"),
    e!("delete", "delete file, id", "Deletes a record.", "delete customer, 'c1'\n"),
    e!("call", "call name(args)", "Calls a subroutine: one of the file or a program of the project.  An argument written `name = value` is a named argument.", "subroutine hello(who)\n   print 'hi ':who\nend subroutine\ncall hello('you')\n"),
    e!("return", "return [value]", "Returns from a subroutine or function (a function gives the value back, on every path).", "function twice(n) as number\n   return n * 2\nend function\nx = twice(4)\nprint x\n"),
    e!("throw", "throw 'code', 'message'", "Raises the error with the code (the project's own word: `shop.oops`, never `sys.` or a code WebMV uses); a try ... catch 'code' as err takes it.", "try\n   throw 'shop.oops', 'no stock'\ncatch 'shop.oops' as err\n   print err.message\nend try\n"),
    e!("stop", "stop ['message']", "Ends the run, with a message when there is one.", "stop 'done'\n"),
    e!("null", "null", "Does nothing (the empty branch).", "x = 1\nif x = 1 then null else print 'other'\n"),
    e!("sleep", "sleep seconds", "Waits.", "sleep 1\n"),
    e!("add", "add list, value", "Appends a value to a LIST held in a variable.", "items = []\nadd items, 'a'\nprint items\n"),
    e!("rollback", "rollback", "Rolls the transaction back (`transaction` ... `end transaction`: the end commits).", "transaction\n   rollback\nend transaction\n"),
    e!("assert", "assert condition [, 'message']", "In a TEST program: fails the test when the condition is false.", "test 'one is one'\nx = 1\nassert x = 1, 'one is one'\n"),
    e!("use", "use module", "Makes the procedures and constants of a module callable (what $INCLUDE did for constants, and more).", "use pricing\nprint 1\n"),
    e!("shared", "shared name, name", "At the top of a routine: the program's or module's variables the routine reaches; every other name a routine assigns is its own.", "total = 0\nsubroutine bump()\n   shared total\n   total = total + 1\nend subroutine\ncall bump()\nprint total\n"),
    e!("local", "local name [as type] [= value], ...", "Declares variables of the routine, optionally typed with the catalog's types (text, number, number(n), integer, date, time, datetime, boolean, json).", "local qty as integer = 1\nlocal price as number(2) = 9.5\nprint qty * price\n"),
    e!("const", "const name = value", "A named constant, worked out when the program is compiled.", "const rate = 0.2\nprint rate\n"),
];

pub const FUNCTIONS: &[Entry] = &[
    e!("len", "len(s)", "The number of characters of s.", "x = len('abc')\nprint x\n"),
    e!("left", "left(s, n)", "The first n characters of s.", "x = left('abcdef', 2)\nprint x\n"),
    e!("right", "right(s, n)", "The last n characters of s.", "x = right('abcdef', 2)\nprint x\n"),
    e!("mid", "mid(s, start, n)", "n characters of s from position start.", "x = mid('abcdef', 2, 3)\nprint x\n"),
    e!("upcase", "upcase(s)", "s in upper case.", "x = upcase('abc')\nprint x\n"),
    e!("downcase", "downcase(s)", "s in lower case.", "x = downcase('ABC')\nprint x\n"),
    e!("nfc", "nfc(s)", "s in Unicode normalisation form NFC (a letter and its combining accent become the one character), the form record ids are kept in.", "x = nfc('abc')\nprint x\n"),
    e!("trim", "trim(s)", "s without the spaces at both ends and with inner runs of spaces made one.", "x = trim('  a   b ')\nprint x\n"),
    e!("abs", "abs(x)", "The absolute value of a number.", "x = abs(-3)\nprint x\n"),
    e!("int", "int(x)", "The whole part of a number.", "x = int(3.7)\nprint x\n"),
    e!("round", "round(x, places)", "x rounded to a number of decimal places (division that does not come out even is given to four places; round is the way to a given scale).", "x = round(22 / 7, 2)\nprint x\n"),
    e!("mod", "mod(a, b)", "The one remainder function: the result takes the sign of the divisor, so mod(-7, 3) is 2 and mod(7, -3) is -2.", "x = mod(-7, 3)\nprint x\n"),
    e!("idiv", "idiv(a, b)", "The whole part of a divided by b.", "x = idiv(7, 2)\nprint x\n"),
    e!("sqrt", "sqrt(x)", "The square root of a number (an error for a negative one).", "x = sqrt(16)\nprint x\n"),
    e!("dcount", "dcount(s, delimiter)", "How many pieces s has when cut at the delimiter.", "x = dcount('a,b,c', ',')\nprint x\n"),
    e!("field", "field(s, delimiter, n [, count])", "The n-th piece of s when cut at the delimiter.", "x = field('a,b,c', ',', 2)\nprint x\n"),
    e!(
        "format",
        "format(value [, name or pattern] [, decimals = n] [, width = n] [, align = 'left'] [, fill = '0'] [, thousands = true] [, negative = 'parentheses'] [, currency = true or 'EUR'] [, currency_display = 'narrow'] [, locale = 'de-CH'])",
        "A value written for a person: a named format (date.short, date.long, date.iso, time.short, time.iso, datetime.short, datetime.iso, money, number, percent), a date pattern (yyyy-mm-dd, dd/mm/yyyy hh:mm, h:mi am, dddd d mmmm), and keyword options for numbers and fixed-width columns.  It writes in the system's locale (the setting formats.locale) unless locale = names another.  A typed value formats by its type when none is named; an Invalid value shows as <invalid: text>.",
        "x = format(1234.5, 'money')\nprint x\nprint format(today(), 'yyyy-mm-dd')\nprint format(7, width = 5, fill = '0')\nprint format(2, decimals = 2)\n"
    ),
    e!("parse", "parse(text, kind [, format] [, locale = 'de-CH'] [, currency = 'EUR'])", "What a person typed as a value of a kind (text, number, number(n), integer, date, time, datetime, boolean, json); text that does not convert gives an Invalid value that keeps the text.", "d = parse('11/23/2026', 'date')\nprint d\nprint parse('1,234.50', 'number(2)')\n"),
    e!("original", "original(x)", "The text an Invalid value was made from (the text of any other value).", "x = parse('not a date', 'date')\nprint original(x)\n"),
    e!("split", "split(s, separator)", "A list of the pieces of s (the separator is not empty); `join` is its inverse.", "parts = split('a,b,c', ',')\nprint parts\n"),
    e!("join", "join(list, separator)", "The items of a list written one after another with the separator between.", "x = join(split('a,b', ','), '-')\nprint x\n"),
    e!("starts.with", "starts_with(s, prefix)", "1 or 0, case-sensitive, by characters.", "x = starts_with('abc', 'ab')\nprint x\n"),
    e!("ends.with", "ends_with(s, suffix)", "1 or 0, case-sensitive, by characters.", "x = ends_with('abc', 'bc')\nprint x\n"),
    e!("replace", "replace(s, old, new)", "Every occurrence of old in s replaced by new.", "x = replace('a-b-c', '-', '+')\nprint x\n"),
    e!("min", "min(a, b ...)", "The least of two or more numbers, as an exact decimal.", "x = min(3, 1, 2)\nprint x\n"),
    e!("max", "max(a, b ...)", "The greatest of two or more numbers, as an exact decimal.", "x = max(3, 1, 2)\nprint x\n"),
    e!("clamp", "clamp(x, lo, hi)", "x held between the limits (an error when lo is above hi).", "x = clamp(15, 0, 10)\nprint x\n"),
    e!("coalesce", "coalesce(a, b, c ...)", "The first argument that is not empty.", "x = coalesce('', 'b')\nprint x\n"),
    e!("today", "today()", "Today's date, as a date value.", "print today()\n"),
    e!("now", "now()", "The date and time now, as a datetime value.", "print now()\n"),
    e!("add_days", "add_days(date, n)", "A date n days on (before, for a negative n).", "x = add_days('2026-04-01', 30)\nprint x\n"),
    e!("days_between", "days_between(a, b)", "The days from b to a (a minus b).", "x = days_between('2026-04-30', '2026-04-01')\nprint x\n"),
    e!("add.months", "add_months(date, n)", "A date n months on; the day moves back to the end of a shorter month.", "x = add_months('2026-01-31', 1)\nprint x\n"),
    e!("year", "year(date)", "The year of a date.", "x = year('2026-04-01')\nprint x\n"),
    e!("month", "month(date)", "The month of a date.", "x = month('2026-04-01')\nprint x\n"),
    e!("day", "day(date)", "The day of the month of a date.", "x = day('2026-04-01')\nprint x\n"),
    e!("weekday", "weekday(date)", "1 for Monday to 7 for Sunday.", "x = weekday('2026-04-01')\nprint x\n"),
    e!("find", "find(list, value [, mark])", "The position of value in the list, 0 when it is absent.  Compares as = does (numbers as numbers, dates as dates, text by the collation); with no mark a dynamic array is split at fm and vm, as `in` splits it.", "l = split('a,b,c', ',')\nx = find(l, 'b')\nprint x\n"),
    e!("insert.sorted", "insert_sorted(list, value [, order])", "The list with value put in its place in the order.", "l = split('b,d', ',')\nl = insert_sorted(l, 'c')\nprint l\n"),
    e!("sort", "sort(list, order)", "The list sorted by a named order (`'text'`, `'code'` ...).", "l = sort(split('b,a', ','), 'text')\nprint l\n"),
    e!("keys", "keys(collection)", "The names of a collection as a dynamic array.", "c = { a: 1 }\nk = keys(c)\nprint k\n"),
    e!("has", "has(collection, key)", "1 when the collection has the key.", "c = { a: 1 }\nx = has(c, 'a')\nprint x\n"),
    e!("count", "count(x [, mark])", "How many ELEMENTS a collection, a list or a dynamic array holds (0 for empty text).  A text is split at the mark fm, vm, sm or tm; with no mark at fm and vm.  The old count(s, part) is occurrences(s, part).", "x = count('a' : vm : 'b' : vm : 'c', vm)\nprint x\n"),
    e!("occurrences", "occurrences(s, part)", "How many times part occurs in s (not overlapping); it was the two-argument count.", "x = occurrences('banana', 'a')\nprint x\n"),
    e!("is.null", "is_null(x)", "1 when x is a JSON null read from a collection or list (null is kept distinct from the empty text), otherwise 0.", "c = parse('{\"a\": null}', 'json')\nprint is_null(c{'a'})\n"),
    e!("env", "env(name)", "A variable of the WebMV process (only TZ, LANG and LC_ALL).", "x = env('TZ')\nprint x\n"),
    e!("space", "space(n)", "n spaces.", "x = space(3)\nprint x\n"),
    e!("char", "char(n)", "The character with the code n.", "x = char(65)\nprint x\n"),
    e!("seq", "seq(c)", "The code of the character c.", "x = seq('A')\nprint x\n"),
    e!("num", "num(x)", "1 when x is written as a number, otherwise 0; the empty text is not a number (num('') is 0): ask `x is empty`.", "x = num('12')\nprint x\n"),
    e!("quote", "quote(s)", "s between double quotes.", "x = quote('a')\nprint x\n"),
    e!("index", "index(s, part [, n])", "The position of the n-th occurrence of part in s (the first when n is left out), 0 when there is none.", "x = index('banana', 'an', 2)\nprint x\n"),
];

/// The hand-written entry of a statement name, if there is one.
pub fn statement_entry(name: &str) -> Option<&'static Entry> {
    STATEMENTS.iter().find(|e| e.name == name)
}

/// The hand-written entry of a function name, if there is one.
pub fn function_entry(name: &str) -> Option<&'static Entry> {
    FUNCTIONS.iter().find(|e| e.name == name)
}
