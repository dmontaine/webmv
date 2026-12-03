#!/usr/bin/env python3
# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
# Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.
#
# make-lc-kat.py (3 Dec 2026) - KNOWN ANSWERS for the LC round (locales and world currencies,
# cleanroom/shared/lc-locales-currencies-names.md): what `format` / `parse` must answer for a fixed set of (locale, currency, value,
# options) and date / time cases.  Every answer is DERIVED here from the pinned Unicode CLDR 49.0.0 JSON (thirdparty/downloads/
# cldr-*-49.0.0.tgz, read with tarfile, never extracted) by applying the names table's own rules - never typed from memory:
#   L10 date.short = CLDR's short date pattern with the year made 4 digits and the day and month 2;  L11 date.long as it is;
#   L12 time.short = CLDR's short time pattern with the space before the AM / PM marker made U+0020;  L13 datetime.short = date.short,
#   one U+0020, time.short;  L15 a locale's own currency = the currency of its region (likely subtags when it has none);
#   L16 number / percent places as today (the value's places; percent two fewer), marks and affixes from the locale;
#   M2 the symbol (CLDR's, else the code, CLDR's currency spacing);  M3 places = decimals, else ISO digits, half away from zero;
#   M4 symbol / narrow / code;  M5 the locale's minus in the locale's place, 'parentheses' wrapping the POSITIVE form;
#   M8 fill '0' between the symbol / sign and the digits;  L7a mmm / ddd = abbreviated FORMAT names, mmmm without a day = stand-alone;
#   T1 `am` = the locale's abbreviated AM / PM marker, and hh / h 12-hour when the pattern has it;  T5 "quoted" literal text.
# The parse answers are the value each text was made from; every text that is a format answer is checked to BE that answer.
#
#   python3 -I cleanroom/shared/kat/make-lc-kat.py cleanroom/shared/kat/lc-kat.json [--deno thirdparty/extracted/deno/deno]
#   (with no output path it prints the JSON).  With --deno, a sample is formatted again by the pinned Deno's Intl (ICU) and every
#   difference is recorded in "deno_crosscheck" with its reason (a run with no difference left unexplained, or it refuses to write).
#
# READABLE BY IMPLEMENTERS (cleanroom/shared/, not verifier/): its values are public facts of CLDR and of the names table, and
# implementers' tests should use them.  The verifier's check e2e-lc.py reads lc-kat.json too.  The CLDR tarballs' SHA-256 must match
# thirdparty/downloads/cldr.sha256sum (checked first; the file is recorded in the output).  Nothing is downloaded; the output is
# the same on every run.
import hashlib, json, os, subprocess, sys, tarfile, tempfile, unicodedata
from decimal import Decimal, ROUND_HALF_UP

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
DL = os.path.join(ROOT, "thirdparty", "downloads")
PKGS = ("core", "numbers-full", "dates-full", "localenames-full")
NBSP, NNBSP, MINUS, CURSIGN = chr(0xA0), chr(0x202F), chr(0x2212), chr(0xA4)     # written as chr(): no invisible character in this file


def die(m):
    print("make-lc-kat: " + m, file=sys.stderr)
    sys.exit(1)


# ---------------------------------------------------------------- the pinned data
SUMS = {}
for line in open(os.path.join(DL, "cldr.sha256sum"), encoding="utf-8"):
    if line.strip():
        h, n = line.split()
        SUMS[n.lstrip("*")] = h
TAR = {}
for p in PKGS:
    name = f"cldr-{p}-49.0.0.tgz"
    data = open(os.path.join(DL, name), "rb").read()
    if hashlib.sha256(data).hexdigest() != SUMS.get(name):
        die(f"{name} does not match cldr.sha256sum")
    TAR[p] = tarfile.open(os.path.join(DL, name))
NAMES = {p: set(TAR[p].getnames()) for p in PKGS}
_cache = {}


def rd(pkg, path):
    k = (pkg, path)
    if k not in _cache:
        full = "package/" + path
        _cache[k] = json.load(TAR[pkg].extractfile(full)) if full in NAMES[pkg] else None
    return _cache[k]


SUP = lambda f: rd("core", "supplemental/" + f)["supplemental"]
LIKELY = SUP("likelySubtags.json")["likelySubtags"]
PARENT = SUP("parentLocales.json")["parentLocales"]["parentLocale"]
CURDATA = SUP("currencyData.json")["currencyData"]
DEFAULT_CONTENT = set(rd("core", "defaultContent.json")["defaultContent"])
if rd("core", "package.json")["version"] != "49.0.0":
    die("cldr-core is not 49.0.0")


def canon(tag):
    """L1: case-insensitive on input, written canonically (language lower, Script title, REGION upper)."""
    parts = tag.split("-")
    out = [parts[0].lower()]
    for p in parts[1:]:
        out.append(p.title() if len(p) == 4 and p.isalpha() else p.upper() if len(p) in (2, 3) else p.lower())
    return "-".join(out)


def has_locale(loc):
    return f"package/main/{loc}/numbers.json" in NAMES["numbers-full"]


def chain(tag):
    """The CLDR locales to read for a tag, nearest first (parentLocales, else truncation; L3)."""
    out, x = [], tag
    while x and x != "root":
        if has_locale(x):
            out.append(x)
        if x in PARENT:
            x = PARENT[x]
        elif "-" in x:
            x = x.rsplit("-", 1)[0]
        else:
            x = None
    if not out:
        die(f"no CLDR data for {tag}")
    return out


def get(tag, pkg, file, *path):
    for loc in chain(tag):
        j = rd(pkg, f"main/{loc}/{file}")
        o = j["main"][loc] if j else None
        for k in path:
            o = o.get(k) if isinstance(o, dict) else None
        if o is not None:
            return o
    return None


def region_of(tag):
    parts = tag.split("-")
    for p in parts[1:]:
        if (len(p) == 2 and p.isalpha()) or (len(p) == 3 and p.isdigit()):
            return p.upper()
    full = LIKELY.get(parts[0])
    return full.split("-")[-1] if full else None


def own_currency(tag):
    """L15: the current, tender currency of the tag's region (likely subtags when it names none); None for 001, 150, 419, AQ."""
    for entry in CURDATA["region"].get(region_of(tag)) or []:
        (code, info), = entry.items()
        if "_to" not in info and info.get("_tender") != "false":
            return code
    return None


def iso_digits(code):
    return int(CURDATA["fractions"].get(code, CURDATA["fractions"]["DEFAULT"])["_digits"])


# ---------------------------------------------------------------- numbers (L7, L8, L16, M2-M5, M8)
def syms(tag):
    return get(tag, "numbers-full", "numbers.json", "numbers", "symbols-numberSystem-latn")


def num_pattern(tag, kind):
    key = {"decimal": "decimalFormats-numberSystem-latn", "percent": "percentFormats-numberSystem-latn",
           "currency": "currencyFormats-numberSystem-latn"}[kind]
    return get(tag, "numbers-full", "numbers.json", "numbers", key, "standard")


def split_sub(p):
    """A CLDR sub-pattern -> (prefix, number part, suffix)."""
    i = 0
    while i < len(p) and p[i] not in "#0,.":
        i += 1
    j = i
    while j < len(p) and p[j] in "#0,.":
        j += 1
    return p[:i], p[i:j], p[j:]


def grouping(numpart):
    ip = numpart.split(".")[0]
    g = ip.split(",")
    primary = len(g[-1]) if len(g) > 1 else 0
    secondary = len(g[-2]) if len(g) > 2 else primary
    return primary, secondary


def group_digits(d, primary, secondary, mingroup, sep):
    if primary == 0 or len(d) < primary + mingroup:
        return d
    out = [d[-primary:]]
    d = d[:-primary]
    while d:
        out.insert(0, d[-secondary:])
        d = d[:-secondary]
    return sep.join(out)


def cur_string(tag, code, display):
    c = get(tag, "numbers-full", "currencies.json", "numbers", "currencies", code) or {}
    if display == "code":
        return code
    if display == "narrow":
        return c.get("symbol-alt-narrow") or c.get("symbol") or code
    return c.get("symbol") or code


def affix(text, s, cur, side):
    """Substitute a prefix / suffix of a pattern; CLDR's currency spacing (an NBSP between a letter of the symbol and a digit)."""
    out = ""
    for ch in text:
        out += {"%": s["percentSign"], "-": s["minusSign"], "¤": cur or ""}.get(ch, ch)
    if cur and "¤" in text:
        if side == "prefix" and text.endswith("¤"):
            ch = cur[-1]
            if not unicodedata.category(ch)[0] in "SZ":
                out += NBSP
        if side == "suffix" and text.startswith("¤"):
            ch = cur[0]
            if not unicodedata.category(ch)[0] in "SZ":
                out = NBSP + out
    return out


def places_of(v):
    t = format(Decimal(v), "f")
    return len(t.split(".")[1]) if "." in t else 0


def fmt_number(tag, value, kind, currency=None, display="symbol", decimals=None, negative="minus", fill=None, width=None):
    """kind: number | percent | money (L16, M1-M5, M8)."""
    s = syms(tag)
    v = Decimal(value)
    cur = None
    if kind == "money":
        code = currency.upper() if isinstance(currency, str) else own_currency(tag)     # M1: any case, written upper
        if currency is False:
            code = None
        if code is None and currency is not False:
            return {"error": "format.currency"}
        places = decimals if decimals is not None else (iso_digits(code) if code else 2)
        cur = cur_string(tag, code, display) if code else None
        pat = num_pattern(tag, "currency")
        if cur is None:
            pat = get(tag, "numbers-full", "numbers.json", "numbers", "currencyFormats-numberSystem-latn", "standard-noCurrency") or pat
    elif kind == "percent":
        places = decimals if decimals is not None else max(0, places_of(value) - 2)
        v = v * 100
        pat = num_pattern(tag, "percent")
    else:
        places = decimals if decimals is not None else places_of(value)
        pat = num_pattern(tag, "decimal")
    q = v.quantize(Decimal(1).scaleb(-places), rounding=ROUND_HALF_UP)
    neg = q < 0
    t = format(abs(q), "f")
    ip, _, fp = t.partition(".")
    pos_p, _, neg_p = pat.partition(";")
    pre, numpart, suf = split_sub(pos_p)
    pri, sec = grouping(numpart)
    mg = int(get(tag, "numbers-full", "numbers.json", "numbers", "minimumGroupingDigits") or 1)
    digits = group_digits(ip, pri, sec, mg, s["group"]) + (s["decimal"] + fp if places > 0 else "")

    def render(prefix, suffix):
        return affix(prefix, s, cur, "prefix") + digits + affix(suffix, s, cur, "suffix")
    if not neg:
        out = render(pre, suf)
    elif negative == "parentheses":
        out = "(" + render(pre, suf) + ")"
    elif neg_p:
        npre, _, nsuf = split_sub(neg_p)
        out = render(npre, nsuf)
    else:
        out = s["minusSign"] + render(pre, suf)
    if fill == "0" and width and len(out) < width:
        i = next(k for k, ch in enumerate(out) if ch.isdigit())
        out = out[:i] + "0" * (width - len(out)) + out[i:]
    return {"expect": out}


# ---------------------------------------------------------------- dates and times (L7a, L10-L13, T1, T5)
def greg(tag, *path):
    return get(tag, "dates-full", "ca-gregorian.json", "dates", "calendars", "gregorian", *path)


DAYKEY = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]


def ymd(d):
    import datetime
    return datetime.date(int(d[0:4]), int(d[5:7]), int(d[8:10]))


def period(tag, hour):
    return greg(tag, "dayPeriods", "format", "abbreviated", "am" if hour < 12 else "pm")


def cldr_tokens(p):
    out, i = [], 0
    while i < len(p):
        c = p[i]
        if c == "'":
            j = p.find("'", i + 1)
            lit = p[i + 1:j]
            out.append(("lit", lit if lit else "'"))
            i = j + 1
        elif c.isascii() and c.isalpha():
            j = i
            while j < len(p) and p[j] == c:
                j += 1
            out.append(("f", p[i:j]))
            i = j
        else:
            out.append(("lit", c))
            i += 1
    return out


def render_cldr(tag, toks, date=None, hms=None):
    out = ""
    for kind, t in toks:
        if kind == "lit":
            out += t
            continue
        c, n = t[0], len(t)
        if c == "y":
            out += str(date.year) if n != 2 else f"{date.year % 100:02d}"
        elif c in "ML":
            ctx = "format" if c == "M" else "stand-alone"
            out += (f"{date.month:0{n}d}" if n <= 2 else
                    greg(tag, "months", ctx, "abbreviated" if n == 3 else "wide", str(date.month)))
        elif c == "d":
            out += f"{date.day:0{n}d}"
        elif c in "Ec":
            ctx = "format" if c == "E" else "stand-alone"
            out += greg(tag, "days", ctx, "wide" if n == 4 else "abbreviated", DAYKEY[date.weekday()])
        elif c == "a":
            out += period(tag, hms[0])
        elif c == "h":
            out += f"{(hms[0] % 12) or 12:0{n}d}"
        elif c == "H":
            out += f"{hms[0]:0{n}d}"
        elif c == "m":
            out += f"{hms[1]:0{n}d}"
        elif c == "s":
            out += f"{hms[2]:0{n}d}"
        else:
            die(f"pattern letter {t} not handled ({tag})")
    return out


def date_short_tokens(tag):
    toks = []
    for kind, t in cldr_tokens(greg(tag, "dateFormats", "short")):
        if kind == "f" and t[0] == "y":
            t = "yyyy"
        elif kind == "f" and t[0] == "d":
            t = "dd"
        elif kind == "f" and t[0] == "M" and len(t) <= 2:
            t = "MM"
        toks.append((kind, t))
    return toks


def time_short_tokens(tag):
    toks = cldr_tokens(greg(tag, "timeFormats", "short"))
    out = []
    for i, (kind, t) in enumerate(toks):
        if kind == "lit" and t.isspace() and i + 1 < len(toks) and toks[i + 1] == ("f", "a"):
            t = " "
        out.append((kind, t))
    return out


def named_date(tag, name, d=None, hms=None):
    if name == "date.short":
        return render_cldr(tag, date_short_tokens(tag), d)
    if name == "date.long":
        return render_cldr(tag, cldr_tokens(greg(tag, "dateFormats", "long")), d)
    if name == "time.short":
        return render_cldr(tag, time_short_tokens(tag), None, hms)
    if name == "datetime.short":
        return named_date(tag, "date.short", d) + " " + named_date(tag, "time.short", None, hms)
    if name == "date.iso":
        return d.isoformat()
    if name == "time.iso":
        return "%02d:%02d:%02d" % hms
    if name == "datetime.iso":
        return d.isoformat() + "T%02d:%02d:%02d" % hms
    die(name)


USER_TOKENS = ["yyyy", "yy", "mi", "mmmm", "mmm", "mm", "m", "dddd", "ddd", "dd", "d", "hh", "h", "ss", "am"]


def user_tokens(p):
    out, i = [], 0
    while i < len(p):
        if p[i] == '"':
            j = i + 1
            lit = ""
            while j < len(p):
                if p[j] == '"' and j + 1 < len(p) and p[j + 1] == '"':
                    lit += '"'
                    j += 2
                elif p[j] == '"':
                    break
                else:
                    lit += p[j]
                    j += 1
            out.append(("lit", lit))          # clarification 17: `""` outside quotes is an empty quoted text (writes nothing)
            i = j + 1
            continue
        for t in USER_TOKENS:
            if p[i:i + len(t)].lower() == t:
                out.append(("f", t))
                i += len(t)
                break
        else:
            out.append(("lit", p[i]))
            i += 1
    return out


def user_pattern(tag, pat, d=None, hms=None):
    toks = user_tokens(pat)
    twelve = ("f", "am") in toks
    has_day = any(k == "f" and t in ("d", "dd") for k, t in toks)
    out = ""
    for kind, t in toks:
        if kind == "lit":
            out += t
        elif t == "yyyy":
            out += str(d.year)
        elif t == "yy":
            out += f"{d.year % 100:02d}"
        elif t == "mmmm":
            out += greg(tag, "months", "format" if has_day else "stand-alone", "wide", str(d.month))
        elif t == "mmm":
            out += greg(tag, "months", "format", "abbreviated", str(d.month))
        elif t == "mm":
            out += f"{d.month:02d}"
        elif t == "m":
            out += str(d.month)
        elif t == "dddd":
            out += greg(tag, "days", "format", "wide", DAYKEY[d.weekday()])
        elif t == "ddd":
            out += greg(tag, "days", "format", "abbreviated", DAYKEY[d.weekday()])
        elif t == "dd":
            out += f"{d.day:02d}"
        elif t == "d":
            out += str(d.day)
        elif t in ("hh", "h"):
            h = ((hms[0] % 12) or 12) if twelve else hms[0]
            out += f"{h:02d}" if t == "hh" else str(h)
        elif t == "mi":
            out += f"{hms[1]:02d}"
        elif t == "ss":
            out += f"{hms[2]:02d}"
        elif t == "am":
            out += period(tag, hms[0])
    return out


# ---------------------------------------------------------------- the cases
FORMAT = []
ERRORS = []
PARSE = []


def hms_of(t):
    return tuple(int(x) for x in t.split(":"))


def add_format(cid, rows, locale, typ, value, fmt, opts=None, baseline=False, note=None):
    """locale None = no `locale =` (formats.locale, delivered en-US).  The answer is computed for the tag in force."""
    opts = dict(opts or {})
    tag = canon(locale or "en-US")
    if typ == "number":
        kind = {"money": "money", "percent": "percent", "number": "number"}[fmt]
        r = fmt_number(tag, value, kind, currency=opts.get("currency"), display=opts.get("currency_display", "symbol"),
                       decimals=opts.get("decimals"), negative=opts.get("negative", "minus"), fill=opts.get("fill"),
                       width=opts.get("width"))
    else:
        d = ymd(value[:10]) if typ in ("date", "datetime") else None
        hms = hms_of(value[11:] if typ == "datetime" else value) if typ in ("time", "datetime") else None
        r = {"expect": named_date(tag, fmt, d, hms) if "." in fmt else user_pattern(tag, fmt, d, hms)}
    case = {"id": cid, "rows": rows, "locale": locale, "type": typ, "value": value, "format": fmt, "options": opts}
    if baseline:
        case["baseline"] = True
    if note:
        case["note"] = note
    if "error" in r:
        case["error"] = r["error"]
        ERRORS.append(case)
    else:
        case["expect"] = r["expect"]
        FORMAT.append(case)
    return case


def fexpect(cid):
    return next(c["expect"] for c in FORMAT if c["id"] == cid)


D, T = "2026-11-23", "15:05:00"
DT = D + "T" + T
# --- L30 / L31: en-US with no locale anywhere is TODAY's EN, byte for byte (these pass on the build before the round)
for name in ("date.short", "date.long", "date.iso"):
    add_format(f"base-{name}", ["L30", "L31"], None, "date", D, name, baseline=True)
for t in ("15:05:00", "00:30:00", "12:05:00", "09:07:00"):
    add_format(f"base-time.short-{t[:5]}", ["L30", "L31", "L12"], None, "time", t, "time.short", baseline=True)
add_format("base-time.iso", ["L30", "L14"], None, "time", T, "time.iso", baseline=True)
add_format("base-datetime.short", ["L30", "L31", "L13"], None, "datetime", DT, "datetime.short", baseline=True)
add_format("base-datetime.iso", ["L30", "L14"], None, "datetime", DT, "datetime.iso", baseline=True)
for m in range(1, 13):
    dd = f"2026-{m:02d}-15"
    add_format(f"base-mmmm-{m}", ["L30", "L31"], None, "date", dd, "mmmm", baseline=True)
    add_format(f"base-mmm-{m}", ["L30", "L31", "L7a"], None, "date", dd, "mmm", baseline=True)
for k in range(7):
    dd = f"2026-11-{22 + k}"
    add_format(f"base-dddd-{dd[-2:]}", ["L30", "L31"], None, "date", dd, "dddd", baseline=True)
    add_format(f"base-ddd-{dd[-2:]}", ["L30", "L31", "L7a"], None, "date", dd, "ddd", baseline=True)
add_format("base-pattern-long", ["L30"], None, "date", D, "dddd d mmmm yyyy", baseline=True)
add_format("base-money", ["L30", "L15"], None, "number", "1234.5", "money", baseline=True)
add_format("base-money-E1", ["L30", "M3", "E1"], None, "number", "123.4567", "money", {"decimals": 4}, baseline=True)
add_format("base-money-E1b", ["L30", "M3", "E1"], None, "number", "123.4567", "money", baseline=True)
add_format("base-money-neg", ["L30", "M5"], None, "number", "-1234.5", "money", baseline=True)
add_format("base-money-paren", ["L30", "M5", "E8"], None, "number", "-1234.5", "money", {"negative": "parentheses"}, baseline=True)
add_format("base-number", ["L30", "L16"], None, "number", "1234.5", "number", baseline=True)
add_format("base-percent", ["L30", "L16"], None, "number", "0.255", "percent", baseline=True)
add_format("base-percent-half", ["L30", "L16"], None, "number", "0.5", "percent", baseline=True)
add_format("base-money-round", ["L30", "M3"], None, "number", "0.125", "money", baseline=True)
add_format("base-money-round-neg", ["L30", "M3"], None, "number", "-0.125", "money", baseline=True)
add_format("base-hh-mi", ["L30", "T1"], None, "time", T, "hh:mi", baseline=True)
# --- L6: the same, the locale named
add_format("enUS-date.short", ["L6", "L10"], "en-US", "date", D, "date.short")
add_format("enUS-time.short", ["L6", "L12"], "en-US", "time", T, "time.short")
add_format("enUS-money", ["L6", "L15"], "en-US", "number", "1234.5", "money")
add_format("enUS-case", ["L1"], "EN-us", "number", "1234.5", "money")
# --- en-GB
add_format("enGB-date.short", ["L10", "E9"], "en-GB", "date", D, "date.short")
add_format("enGB-date.long", ["L11"], "en-GB", "date", D, "date.long")
add_format("enGB-time.short", ["L12"], "en-GB", "time", T, "time.short")
add_format("enGB-datetime.short", ["L13"], "en-GB", "datetime", DT, "datetime.short")
add_format("enGB-money", ["L15"], "en-GB", "number", "1234.5", "money")
add_format("enGB-money-neg", ["M5"], "en-GB", "number", "-1234.5", "money")
add_format("enGB-mmm-sep", ["L7a"], "en-GB", "date", "2026-09-15", "mmm")
add_format("enGB-usd", ["M2"], "en-GB", "number", "1234.5", "money", {"currency": "USD"})
# --- en-IN: grouping 3 then 2
add_format("enIN-money-E5", ["L7", "E5"], "en-IN", "number", "1234567", "money")
add_format("enIN-number", ["L7", "L16"], "en-IN", "number", "1234567.5", "number")
add_format("enIN-time.short", ["L12", "6a-2"], "en-IN", "time", T, "time.short",
           note="CLDR 49's abbreviated en-IN marker is `PM` (`pm` is only its alt-variant; Deno's older ICU writes `pm`) - "
                "clarification 2: the pinned CLDR is the reference")
# --- de-DE, de-CH
add_format("deDE-eur-E2", ["M2", "L8", "E2"], "de-DE", "number", "1234.5", "money", {"currency": "EUR"})
add_format("deDE-money-own", ["L15"], "de-DE", "number", "1234.5", "money")
add_format("deDE-date.short-E9", ["L10", "E9"], "de-DE", "date", D, "date.short")
add_format("deDE-date.long", ["L11"], "de-DE", "date", D, "date.long")
add_format("deDE-time.short", ["L12"], "de-DE", "time", T, "time.short")
add_format("deDE-percent", ["L16"], "de-DE", "number", "0.255", "percent")
add_format("deDE-number", ["L7", "L16"], "de-DE", "number", "1234.5", "number")
add_format("deDE-mmm", ["L7a"], "de-DE", "date", D, "mmm")
add_format("deDE-ddd", ["L7a"], "de-DE", "date", D, "ddd")
add_format("deDE-money-neg", ["M5"], "de-DE", "number", "-1234.5", "money")
add_format("deDE-money-paren", ["M5"], "de-DE", "number", "-1234.5", "money", {"negative": "parentheses"})
add_format("deDE-fill", ["M8"], "de-DE", "number", "12.5", "money", {"fill": "0", "width": 9})
add_format("deDE-dem", ["M2", "M1"], "de-DE", "number", "1234.5", "money", {"currency": "DEM"})
add_format("deDE-T5", ["T5"], "de-DE", "date", D, 'dd "am" mmmm')
add_format("deCH-own-E4", ["L15", "E4"], "de-CH", "number", "1234.5", "money",
           note="CLDR 49's de-CH group mark is ASCII `'` (U+0027; Deno's older ICU U+2019) - E4 as corrected by clarification 9")
add_format("deCH-neg", ["M5"], "de-CH", "number", "-1234.5", "money")
add_format("deCH-number", ["L7"], "de-CH", "number", "1234.5", "number")
add_format("deCH-percent", ["L16"], "de-CH", "number", "0.255", "percent")
add_format("deDE-case", ["L1"], "DE-de", "number", "1234.5", "money")
# --- fr-FR (U+202F group, U+00A0 before the symbol)
add_format("frFR-eur-E3", ["M2", "L8", "E3"], "fr-FR", "number", "1234.5", "money", {"currency": "EUR"})
add_format("frFR-number", ["L8", "L16"], "fr-FR", "number", "1234.5", "number")
add_format("frFR-percent", ["L16"], "fr-FR", "number", "0.255", "percent")
add_format("frFR-date.short", ["L10"], "fr-FR", "date", D, "date.short")
add_format("frFR-time.short", ["L12"], "fr-FR", "time", T, "time.short")
add_format("frFR-mmm", ["L7a"], "fr-FR", "date", D, "mmm")
add_format("frFR-usd", ["M2"], "fr-FR", "number", "1234.5", "money", {"currency": "USD"})
add_format("frJP-money", ["L3", "L15"], "fr-JP", "number", "1234.5", "money")
add_format("frJP-date.short", ["L3", "L10"], "fr-JP", "date", D, "date.short")
# --- nl-NL (the minus after the symbol)
add_format("nlNL-neg-E8", ["M5", "E8"], "nl-NL", "number", "-1234.5", "money", {"currency": "EUR"})
add_format("nlNL-pos", ["M2"], "nl-NL", "number", "1234.5", "money")
add_format("nlNL-paren", ["M5"], "nl-NL", "number", "-1234.5", "money", {"negative": "parentheses"})
add_format("nlNL-date.short", ["L10"], "nl-NL", "date", D, "date.short")
# --- ja-JP
add_format("jaJP-date.short-E9", ["L10", "E9"], "ja-JP", "date", D, "date.short")
add_format("jaJP-date.long", ["L11"], "ja-JP", "date", D, "date.long")
add_format("jaJP-money-E6", ["L15", "M3", "E6"], "ja-JP", "number", "1234.5", "money")
add_format("jaJP-time.short", ["L12"], "ja-JP", "time", T, "time.short")
add_format("jaJP-am", ["T1"], "ja-JP", "time", T, "amh:mi")
# --- sv-SE, fi-FI (U+2212)
add_format("svSE-neg", ["L7", "M5"], "sv-SE", "number", "-1234.5", "money")
add_format("svSE-number-neg", ["L7"], "sv-SE", "number", "-1234.5", "number")
add_format("svSE-date.short", ["L10"], "sv-SE", "date", D, "date.short")
add_format("fiFI-date.short", ["L10"], "fi-FI", "date", "2026-02-01", "date.short")
add_format("fiFI-time.short", ["L12"], "fi-FI", "time", T, "time.short")
add_format("fiFI-number-neg", ["L7"], "fi-FI", "number", "-1234.5", "number")
# --- pt (no region: likely subtags -> BR -> BRL), es-419, en-001, ru
add_format("pt-money", ["L15"], "pt", "number", "1234.5", "money")
add_format("pt-date.long", ["L11", "L31a"], "pt", "date", D, "date.long")
add_format("es419-usd", ["M2"], "es-419", "number", "1234.5", "money", {"currency": "USD"})
add_format("es419-date.short", ["L10"], "es-419", "date", D, "date.short")
add_format("es419-time.short", ["L12"], "es-419", "time", T, "time.short")
add_format("en001-eur", ["L15", "M1"], "en-001", "number", "1234.5", "money", {"currency": "EUR"})
add_format("ruRU-mmmm-sa", ["L7a"], "ru-RU", "date", D, "mmmm")
add_format("ruRU-mmmm-fmt", ["L7a"], "ru-RU", "date", D, "d mmmm")
# --- currencies in en-US (M1-M4, E6, E7)
add_format("enUS-jpy-E6", ["M2", "M3", "E6"], None, "number", "1234.5", "money", {"currency": "JPY"})
add_format("enUS-jpy-round", ["M3"], None, "number", "2.5", "money", {"currency": "JPY"})
add_format("enUS-bhd-E7", ["M2", "M3", "E7"], None, "number", "1234.5", "money", {"currency": "BHD"})
add_format("enUS-dem", ["M2", "M1"], None, "number", "1234.5", "money", {"currency": "DEM"})
add_format("enUS-eur", ["M2"], None, "number", "1234.5", "money", {"currency": "EUR"})
add_format("enUS-eur-lower", ["M1"], None, "number", "1234.5", "money", {"currency": "eur"})
add_format("enUS-code", ["M4"], None, "number", "1234.5", "money", {"currency": "USD", "currency_display": "code"})
add_format("enUS-false", ["M1"], None, "number", "1234.5", "money", {"currency": False})
add_format("enUS-true", ["M1"], None, "number", "1234.5", "money", {"currency": True})
add_format("enCA-usd", ["M2"], "en-CA", "number", "1234.5", "money", {"currency": "USD"})
add_format("enCA-usd-narrow", ["M4"], "en-CA", "number", "1234.5", "money", {"currency": "USD", "currency_display": "narrow"})
add_format("enUS-fill", ["M8"], None, "number", "12.5", "money", {"fill": "0", "width": 8})
add_format("enUS-fill-neg", ["M8"], None, "number", "-12.5", "money", {"fill": "0", "width": 9})
# --- the catalog's currency (M10, M14: places = the larger of the field's and the currency's) and mixed totals (M15)
add_format("cat-amt0", ["M10", "M14"], None, "number", "1235", "money", {"currency": "USD", "decimals": 2},
           note="a number(0) field with currency USD: places max(0, 2) = 2")
add_format("cat-amt4", ["M10", "M14"], None, "number", "123.4567", "money", {"currency": "USD", "decimals": 4},
           note="a number(4) field with currency USD: places max(4, 2) = 4")
add_format("cat-bhd", ["M10", "M14"], None, "number", "1234.50", "money", {"currency": "BHD", "decimals": 3},
           note="a number(2) field with currency BHD: places max(2, 3) = 3")
add_format("cat-line-eur", ["M11"], None, "number", "10.00", "money", {"currency": "EUR", "decimals": 2})
add_format("cat-line-usd", ["M11"], None, "number", "20.00", "money", {"currency": "USD", "decimals": 2})
add_format("m15-eur", ["M15"], None, "number", "1200.00", "money", {"currency": "EUR", "currency_display": "code"})
add_format("m15-usd", ["M15"], None, "number", "300.00", "money", {"currency": "USD", "currency_display": "code"})
add_format("m15-one", ["M15"], None, "number", "1200.00", "money", {"currency": "EUR"})
add_format("deCH-date.short", ["L10", "R2"], "de-CH", "date", D, "date.short")
# --- T1 / T5 (en-US)
for t in ("15:05:00", "00:30:00", "12:05:00"):
    add_format(f"T1-h-am-{t[:5]}", ["T1", "E10"], None, "time", t, "h:mi am")
add_format("T1-hh-am-09", ["T1"], None, "time", "09:05:00", "hh:mi am")
add_format("T1-upper-AM", ["T1"], None, "time", T, "h:mi AM")
add_format("T1-ss-am", ["T1", "T6"], None, "time", T, "hh:mi:ssam")
add_format("T5-quote", ["T5", "6a-17"], None, "date", D, 'd "x""y" mmmm')
add_format("T5-empty", ["T5", "6a-17"], None, "date", D, 'd ""mmmm')
# --- clarification 6: the plain number = the locale's number format with the field's places; 11: a field's currency wins
add_format("plain-2", ["9", "M11", "6a-6"], None, "number", "1234.50", "number", {"decimals": 2})
add_format("q11-usd-de", ["M10", "6a-11"], "de-DE", "number", "1234.50", "money", {"currency": "USD"},
           note="a field with catalog currency USD formatted 'money' in de-DE with no currency =: the field's USD")
# --- errors (L15 / M9): money with no currency for the locale
add_format("es419-money-none", ["L15"], "es-419", "number", "1234.5", "money")
add_format("en001-money-none", ["L15"], "en-001", "number", "1234.5", "money")
ERRORS += [
    {"id": "err-percent-currency", "rows": ["M9"], "computed": {"currency": "EUR"}, "type": "number", "value": "0.5", "format": "percent",
     "error": "format.currency"},
    {"id": "err-unknown-code", "rows": ["M1"], "computed": {"currency": "QQQ"}, "type": "number", "value": "1234.5", "format": "money",
     "error": "format.currency"},
    {"id": "err-locale-region", "rows": ["L3"], "computed": {"locale": "en-QQ"}, "type": "number", "value": "1", "format": "number",
     "error": "locale.unknown"},
    {"id": "err-locale-language", "rows": ["L3"], "computed": {"locale": "qx"}, "type": "number", "value": "1", "format": "number",
     "error": "locale.unknown"},
    {"id": "err-locale-underscore", "rows": ["L1"], "computed": {"locale": "en_US"}, "type": "number", "value": "1", "format": "number",
     "error": "locale.unknown", "names": "en-US"},
    {"id": "err-locale-extension", "rows": ["L1"], "computed": {"locale": "en-US-u-nu-thai"}, "type": "number", "value": "1",
     "format": "number", "error": "locale.unknown"},
    {"id": "err-money-no-currency", "rows": ["L15", "6a-18"], "computed": {"locale": "es-419"}, "type": "number", "value": "1234.5",
     "format": "money", "error": "format.currency"},
    {"id": "err-locale-long", "rows": ["L1", "9"], "computed": {"locale": "en-" + "a" * 33}, "type": "number", "value": "1",
     "format": "number", "error": "locale.unknown"},
]

# --- parse (M6, T2, E5, E11, E12): the value each text stands for; None = does not convert
fd = {c["id"]: c["expect"] for c in FORMAT}


def add_parse(cid, rows, locale, text, kind, fmt, expect, opts=None, made_from=None):
    case = {"id": cid, "rows": rows, "locale": locale, "text": text, "kind": kind, "format": fmt, "options": opts or {},
            "expect": expect}
    if made_from:
        if fd[made_from] != text:
            die(f"parse case {cid}: its text is not the format answer {made_from} ({fd[made_from]!r})")
        case["made_from"] = made_from
    PARSE.append(case)


# a text that must NOT convert is paired with one that must, in the same locale and format (a refusal alone proves nothing)
PAIRS = {"p-base-noround": "p-base-money", "p-deDE-dollar-E11": "p-deDE-E11", "p-other-symbol": "p-eur-in-force",
         "p-T2-13pm": "p-T2-PM"}
add_parse("p-base-money", ["L30", "M6"], None, "$1,234.50", "number(2)", "money", "1234.50", made_from="base-money")
add_parse("p-base-noround", ["L30", "M6"], None, "$1,234.567", "number(2)", "money", None)
add_parse("p-base-date-E12", ["L30", "L5", "E12"], None, "03/04/2026", "date", None, "2026-03-04")
add_parse("p-enGB-date", ["L6", "L5"], "en-GB", "03/04/2026", "date", None, "2026-04-03")
add_parse("p-enIN-E5", ["M6", "E5"], "en-IN", fd["enIN-money-E5"], "number(2)", "money", "1234567.00", made_from="enIN-money-E5")
add_parse("p-enIN-threes", ["M6"], "en-IN", "₹1,234,567.00", "number(2)", "money", "1234567.00")
add_parse("p-deDE-E11", ["M6", "E11"], "de-DE", fd["deDE-eur-E2"], "number(2)", "money", "1234.50", made_from="deDE-eur-E2")
add_parse("p-deDE-dollar-E11", ["M6", "E11"], "de-DE", "$1,234.50", "number(2)", "money", None)
add_parse("p-deDE-number", ["M6"], "de-DE", "1.234,5", "number(1)", None, "1234.5")
add_parse("p-deDE-nomarks", ["M6"], "de-DE", "1234,50" + NBSP + "€", "number(2)", "money", "1234.50")
add_parse("p-frFR-202f", ["M6", "L8"], "fr-FR", fd["frFR-eur-E3"], "number(2)", "money", "1234.50", made_from="frFR-eur-E3")
add_parse("p-frFR-00a0", ["M6"], "fr-FR", fd["frFR-eur-E3"].replace(NNBSP, NBSP), "number(2)", "money", "1234.50")
add_parse("p-frFR-space", ["M6"], "fr-FR", fd["frFR-eur-E3"].replace(NNBSP, " ").replace(NBSP, " "), "number(2)", "money", "1234.50")
add_parse("p-deCH-apos", ["M6"], "de-CH", fd["deCH-own-E4"], "number(2)", "money", "1234.50", made_from="deCH-own-E4")
add_parse("p-deCH-2019", ["M6", "6a-9"], "de-CH", fd["deCH-own-E4"].replace("'", chr(0x2019)), "number(2)", "money", "1234.50")
add_parse("p-svSE-2212", ["M6"], "sv-SE", fd["svSE-neg"], "number(2)", "money", "-1234.50", made_from="svSE-neg")
add_parse("p-svSE-hyphen", ["M6"], "sv-SE", fd["svSE-neg"].replace(MINUS, "-"), "number(2)", "money", "-1234.50")
add_parse("p-paren", ["M6"], None, "($1,234.50)", "number(2)", "money", "-1234.50", made_from="base-money-paren")
add_parse("p-code", ["M6", "M4"], None, "USD" + NBSP + "1,234.50", "number(2)", "money", "1234.50", made_from="enUS-code")
add_parse("p-enCA-narrow", ["M6"], "en-CA", "$1,234.50", "number(2)", "money", "1234.50", {"currency": "USD"},
          made_from="enCA-usd-narrow")
add_parse("p-enCA-symbol", ["M6"], "en-CA", "US$1,234.50", "number(2)", "money", "1234.50", {"currency": "USD"}, made_from="enCA-usd")
add_parse("p-eur-in-force", ["M6"], None, "€1,234.50", "number(2)", "money", "1234.50", {"currency": "EUR"}, made_from="enUS-eur")
add_parse("p-other-symbol", ["M6", "M7"], None, "€1,234.50", "number(2)", "money", None)
add_parse("p-deDE-date", ["L6"], "de-DE", "23.11.2026", "date", None, "2026-11-23", made_from="deDE-date.short-E9")
add_parse("p-jaJP-date", ["L6"], "ja-JP", "2026/11/23", "date", None, "2026-11-23", made_from="jaJP-date.short-E9")
add_parse("p-T2-pm", ["T2"], None, "3:05 pm", "time", "h:mi am", "15:05:00")
add_parse("p-T2-PM", ["T2"], None, "3:05 PM", "time", "h:mi am", "15:05:00", made_from="T1-h-am-15:05")
add_parse("p-T2-p.m.", ["T2"], None, "3:05 p.m.", "time", "h:mi am", "15:05:00")
add_parse("p-T2-12am", ["T2"], None, "12:30 AM", "time", "h:mi am", "00:30:00", made_from="T1-h-am-00:30")
add_parse("p-T2-13pm", ["T2"], None, "13:05 pm", "time", "h:mi am", None)
add_parse("p-T2-ja", ["T2"], "ja-JP", fd["jaJP-am"], "time", "amh:mi", "15:05:00", made_from="jaJP-am")
for w in ("true", "false", "1", "0", "on", "off", "yes", "no"):
    add_parse(f"p-bool-{w}", ["L7", "L30"], None, w, "boolean", None, "1" if w in ("true", "1", "on", "yes") else "0")
for w in ("true", "false", "1", "0", "on", "off", "yes", "no"):      # clarification 12: today's words in every locale
    add_parse(f"p-bool-deDE-{w}", ["L7", "6a-12"], "de-DE", w, "boolean", None, "1" if w in ("true", "1", "on", "yes") else "0")
for bad, good in PAIRS.items():
    cb, cg = (next(c for c in PARSE if c["id"] == i) for i in (bad, good))
    if cb["expect"] is not None or cg["expect"] is None or (cb["locale"], cb["format"], cb["kind"]) != (cg["locale"], cg["format"], cg["kind"]):
        die(f"pair {bad} / {good}: a refusal must be paired with an accepted text of the same locale, kind and format")
    cb["pair"] = good

# --- self-tests of the rules against the names table's worked examples that CLDR 49 agrees with
WANT = {"base-money": "$1,234.50", "base-money-E1": "$123.4567", "base-money-E1b": "$123.46", "base-date.short": "11/23/2026",
        "base-date.long": "November 23, 2026", "base-time.short-15:05": "3:05 PM", "base-datetime.short": "11/23/2026 3:05 PM",
        "base-percent": "25.5%", "base-number": "1,234.5", "base-money-paren": "($1,234.50)",
        "deDE-eur-E2": "1.234,50" + NBSP + "€", "frFR-eur-E3": "1" + NNBSP + "234,50" + NBSP + "€",
        "enIN-money-E5": "₹12,34,567.00", "enUS-jpy-E6": "¥1,235", "jaJP-money-E6": "￥1,235",
        "enUS-bhd-E7": "BHD" + NBSP + "1,234.500", "nlNL-neg-E8": "€" + NBSP + "-1.234,50", "enGB-date.short": "23/11/2026", "deDE-date.short-E9": "23.11.2026",
        "jaJP-date.short-E9": "2026/11/23", "T1-h-am-15:05": "3:05 PM", "T1-h-am-00:30": "12:30 AM", "T1-h-am-12:05": "12:05 PM",
        "base-hh-mi": "15:05", "deDE-T5": "23 am November", "enGB-money-neg": "-£1,234.50", "enUS-fill": "$0012.50",
        "enUS-fill-neg": "-$0012.50", "deDE-fill": "0012,50" + NBSP + "€", "deDE-money-paren": "(1.234,50" + NBSP + "€)",
        "enGB-date.long": "23 November 2026", "deDE-date.long": "23. November 2026", "enGB-time.short": "15:05",
        "deDE-percent": "25,5" + NBSP + "%", "fiFI-date.short": "01.02.2026", "enGB-mmm-sep": "Sept", "frFR-mmm": "nov.",
        "ruRU-mmmm-sa": "ноябрь", "ruRU-mmmm-fmt": "23 ноября",
        "deDE-dem": "1.234,50" + NBSP + "DM", "pt-money": "R$" + NBSP + "1.234,50", "enCA-usd": "US$1,234.50",
        "deCH-own-E4": "CHF" + NBSP + "1'234.50", "enIN-time.short": "3:05 PM", "T5-empty": "23 November", "plain-2": "1,234.50",
        "q11-usd-de": "1.234,50" + NBSP + "$", "enUS-dem": "DEM" + NBSP + "1,234.50"}
for k, v in WANT.items():
    got = next((c.get("expect") for c in FORMAT if c["id"] == k), None)
    if got != v:
        die(f"self-test {k}: derived {got!r}, the names table says {v!r}")
for c in ERRORS[-2:]:
    pass
if [c["id"] for c in ERRORS if c["id"] in ("es419-money-none", "en001-money-none")] != ["es419-money-none", "en001-money-none"]:
    die("self-test: es-419 and en-001 must have no currency of their own (L15)")
ids = [c["id"] for c in FORMAT + ERRORS + PARSE]
if len(ids) != len(set(ids)):
    die("duplicate case ids")


# ---------------------------------------------------------------- L2: the superset of the shipped locales
def l2_superset():
    cov = rd("core", "coverageLevels.json")["effectiveCoverageLevels"]
    meta = rd("core", "scriptMetadata.json")["scriptMetadata"]
    out = set()
    for loc, lvl in cov.items():
        if lvl != "modern" or not has_locale(loc):
            continue
        j = rd("numbers-full", f"main/{loc}/numbers.json")["main"][loc]["numbers"]
        if j.get("defaultNumberingSystem") != "latn":
            continue
        parts = loc.split("-")
        script = next((p for p in parts[1:] if len(p) == 4), None)
        if not script:
            full = LIKELY.get(loc) or LIKELY.get(parts[0]) or ""
            script = next((p for p in full.split("-")[1:] if len(p) == 4), None)
        if script and (meta.get(script) or {}).get("rtl") == "YES":
            continue
        out.add(loc)
    for dc in DEFAULT_CONTENT:
        if dc.rsplit("-", 1)[0] in out:
            out.add(dc)
    return sorted(out)


SUPERSET = l2_superset()
for need in ("en", "en-US", "en-GB", "de", "de-CH", "fr", "ja", "sv", "fi", "pt", "es-419", "en-IN", "ru"):
    if need not in SUPERSET:
        die(f"self-test: {need} should be a modern, latn, left-to-right locale")
for nope in ("he", "ar", "fa", "ur"):
    if nope in SUPERSET:
        die(f"self-test: {nope} is right-to-left and must be outside L2")


# ---------------------------------------------------------------- the Deno cross-check (a sample, through Intl)
REASONS = {
    "deCH-own-E4": "CLDR 49 changed de-CH's group mark to ASCII `'` (U+0027); Deno's ICU data is an older CLDR with U+2019",
    "deCH-number": "the same de-CH group mark change (CLDR 49 `'`, Deno's ICU U+2019)",
    "deCH-neg": "the same de-CH group mark change (CLDR 49 `'`, Deno's ICU U+2019)",
    "enIN-time.short": "en-IN's abbreviated AM / PM: CLDR 49 `PM`, Deno's older ICU `pm` (clarification 2: CLDR 49 is the reference)",
    "base-time.short-15:05": "L12 (deliberate): WebMV writes U+0020 before AM / PM; CLDR and Intl write U+202F",
    "base-time.short-00:30": "L12 (deliberate): U+0020 before AM / PM where Intl writes U+202F",
    "base-time.short-12:05": "L12 (deliberate): U+0020 before AM / PM where Intl writes U+202F",
    "base-time.short-09:07": "L12 (deliberate): U+0020 before AM / PM where Intl writes U+202F",
    "es419-time.short": "L12 (deliberate): U+0020 before `p.m.` where Intl writes U+202F",
    "base-datetime.short": "L13 (deliberate): date.short, one U+0020, time.short - Intl writes CLDR's `{1}, {0}` and U+202F",
    "enGB-datetime.short": "L13 (deliberate): date.short, one U+0020, time.short - Intl writes CLDR's `{1}, {0}`",
    "deDE-dem": "CLDR 49's de symbol for DEM is `DM` (M2's own example); Deno's ICU data has no DEM symbol for de and writes the code",
    "base-percent": "L16 (deliberate): percent keeps the value's places less two; Intl rounds to CLDR's 0 decimals",
    "deDE-percent": "L16 (deliberate): places as today; Intl rounds to 0 decimals",
    "frFR-percent": "L16 (deliberate): places as today; Intl rounds to 0 decimals",
    "deCH-percent": "L16 (deliberate): places as today; Intl rounds to 0 decimals",
}


def deno_check(deno):
    sample = [c for c in FORMAT if c["type"] == "number" or c["format"] in ("date.short", "date.long", "time.short", "datetime.short")]
    # not sampled: fill / width (Intl has none) and currency = false (Intl has no money without a symbol)
    sample = [c for c in sample if not c["options"].get("fill") and c["options"].get("currency") is not False]
    js_cases = []
    for c in sample:
        o = c["options"]
        js_cases.append({"id": c["id"], "tag": (c["locale"] or "en-US"), "type": c["type"], "value": c["value"], "format": c["format"],
                         "currency": (o.get("currency") if isinstance(o.get("currency"), str) else None),
                         "display": o.get("currency_display", "symbol"), "decimals": o.get("decimals"),
                         "negative": o.get("negative", "minus")})
    for c in js_cases:
        if c["format"] == "money":
            code = c["currency"].upper() if c["currency"] else own_currency(canon(c["tag"]))
            c["currency"] = code
            c["places"] = c["decimals"] if c["decimals"] is not None else iso_digits(code)
        elif c["format"] == "percent":
            c["places"] = max(0, places_of(c["value"]) - 2)
        elif c["format"] == "number":
            c["places"] = places_of(c["value"])
    script = "const C = " + json.dumps(js_cases) + """;
const out = {};
for (const c of C) {
  try {
    let s;
    if (c.type === 'number') {
      const o = {minimumFractionDigits: c.places, maximumFractionDigits: c.places, roundingMode: 'halfExpand'};
      if (c.format === 'money') { o.style = 'currency'; o.currency = c.currency; o.currencyDisplay = c.display === 'code' ? 'code' : (c.display === 'narrow' ? 'narrowSymbol' : 'symbol'); }
      if (c.format === 'percent') o.style = 'percent';
      let v = c.value;
      if (c.negative === 'parentheses' && v.startsWith('-')) { s = '(' + new Intl.NumberFormat(c.tag, o).format(v.slice(1)) + ')'; }
      else s = new Intl.NumberFormat(c.tag, o).format(v);
    } else {
      const iso = c.type === 'time' ? '2026-11-23T' + c.value + 'Z' : (c.type === 'date' ? c.value + 'T12:00:00Z' : c.value + 'Z');
      const d = new Date(iso);
      const z = {timeZone: 'UTC'};
      if (c.format === 'date.short') s = new Intl.DateTimeFormat(c.tag, {...z, year: 'numeric', month: '2-digit', day: '2-digit'}).format(d);
      else if (c.format === 'date.long') s = new Intl.DateTimeFormat(c.tag, {...z, dateStyle: 'long'}).format(d);
      else if (c.format === 'time.short') s = new Intl.DateTimeFormat(c.tag, {...z, timeStyle: 'short'}).format(d);
      else if (c.format === 'datetime.short') s = new Intl.DateTimeFormat(c.tag, {...z, year: 'numeric', month: '2-digit', day: '2-digit', hour: 'numeric', minute: '2-digit'}).format(d);
    }
    out[c.id] = s;
  } catch (e) { out[c.id] = 'ERROR ' + e.message; }
}
console.log(JSON.stringify(out));
"""
    with tempfile.TemporaryDirectory(prefix="lc-kat-deno-") as tmp:
        env = {"PATH": "/usr/bin:/bin", "HOME": tmp, "DENO_DIR": os.path.join(tmp, "cache"), "NO_COLOR": "1"}
        r = subprocess.run([deno, "run", "--no-remote", "--no-npm", "--no-config", "--no-lock", "-"], input=script, capture_output=True,
                           text=True, env=env, cwd=tmp, timeout=120)
    if r.returncode != 0:
        die("deno failed: " + r.stderr[-500:])
    got = json.loads(r.stdout)
    ver = subprocess.run([deno, "--version"], capture_output=True, text=True, env={"PATH": "/usr/bin:/bin", "HOME": "/tmp", "NO_COLOR": "1"}).stdout
    diffs, unexplained = [], []
    for c in sample:
        g = got.get(c["id"])
        if g != c["expect"]:
            d = {"id": c["id"], "kat": c["expect"], "deno": g, "reason": REASONS.get(c["id"])}
            diffs.append(d)
            if not d["reason"]:
                unexplained.append(d)
    return {"deno": ver.strip().splitlines()[:3], "sample": len(sample), "agree": len(sample) - len(diffs), "differences": diffs,
            "unexplained": unexplained}


# ---------------------------------------------------------------- write
out_path, deno = None, None
args = sys.argv[1:]
while args:
    a = args.pop(0)
    if a == "--deno":
        deno = os.path.abspath(args.pop(0))
    else:
        out_path = a
doc = {
    "_about": "Known answers of the LC round (locales and world currencies), derived by make-lc-kat.py from the pinned Unicode CLDR "
              "49.0.0 JSON and the names table cleanroom/shared/lc-locales-currencies-names.md (rows named in each case). READABLE BY "
              "IMPLEMENTERS. `locale` null = no `locale =` (formats.locale, delivered en-US); `baseline` = today's EN answer (L30). "
              "Text escapes: U+00A0 no-break space, U+202F narrow no-break space, U+2212 minus. Parse `expect` null = does not convert.",
    "_cldr": {"version": "49.0.0", "sha256": {f"cldr-{p}-49.0.0.tgz": SUMS[f"cldr-{p}-49.0.0.tgz"] for p in PKGS}},
    "format": FORMAT, "errors": ERRORS, "parse": PARSE,
    "own_currency": {t: own_currency(t) for t in ("en-US", "en", "en-GB", "en-IN", "de-DE", "de", "de-CH", "fr-FR", "nl-NL", "ja-JP",
                                                   "sv-SE", "fi-FI", "pt", "zh", "es-419", "en-001", "en-150", "en-CA", "fr-JP")},
    "iso_digits": {c: iso_digits(c) for c in ("USD", "EUR", "JPY", "BHD", "DEM", "CHF", "INR", "GBP")},
    "l2_superset": SUPERSET,
}
if deno:
    doc["deno_crosscheck"] = deno_check(deno)
    if doc["deno_crosscheck"]["unexplained"]:
        die("unexplained Deno differences: " + json.dumps(doc["deno_crosscheck"]["unexplained"], ensure_ascii=False)[:1500])
text = json.dumps(doc, ensure_ascii=True, indent=1) + "\n"
if out_path:
    open(out_path, "w", encoding="utf-8").write(text)
    print(f"make-lc-kat: {len(FORMAT)} format, {len(ERRORS)} error and {len(PARSE)} parse cases -> {out_path}")
else:
    sys.stdout.write(text)
