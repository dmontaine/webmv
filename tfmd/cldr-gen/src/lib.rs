// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `cldr-gen`: writes the locale tables of the `locales` crate from the pinned Unicode CLDR 49.0.0 (names table
//! `cleanroom/shared/lc-locales-currencies-names.md`, rows L1-L16, L31a).
//!
//! Run by hand (`cargo run -p cldr-gen --release`), never by a build script: the generated `locales/src/tables.rs` is checked in,
//! so a build needs no CLDR data.  The input is the four tarballs `thirdparty/downloads/cldr-*-49.0.0.tgz`, checked against
//! `cldr.sha256sum` first and read in place (gzip through the vendored `miniz_oxide`, a tar reader of our own, JSON through the
//! project's own reader).  The output is deterministic: a re-run gives byte-identical files.

mod tarball;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tarball::Archive;
use text::json::Json;

pub const CLDR_VERSION: &str = "49.0.0";
const PKGS: [&str; 4] = ["core", "numbers-full", "dates-full", "localenames-full"];

/// The folder of the pinned tarballs: `thirdparty/downloads`.
pub fn pinned_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../thirdparty/downloads")
}

/// The default output folder: `locales/src` next to this crate.
pub fn default_out_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../locales/src")
}

/// What a run makes: the files (name, text) and the report of what was left out and why (L31a).
pub struct Generated {
    pub files: Vec<(String, String)>,
    pub report: String,
}

/// Write the generated files into `dir`.
pub fn write_all(g: &Generated, dir: &Path) -> Result<(), String> {
    for (name, text) in &g.files {
        let p = dir.join(name);
        std::fs::write(&p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ reading the data

struct Cldr {
    core: Archive,
    numbers: Archive,
    dates: Archive,
    names: Archive,
    sums: Vec<(String, String)>,
}

fn load(dir: &Path) -> Result<Cldr, String> {
    let sumfile = std::fs::read_to_string(dir.join("cldr.sha256sum")).map_err(|e| format!("cannot read cldr.sha256sum: {e}"))?;
    let mut want: HashMap<String, String> = HashMap::new();
    for l in sumfile.lines() {
        let mut it = l.split_whitespace();
        if let (Some(h), Some(n)) = (it.next(), it.next()) {
            want.insert(n.trim_start_matches('*').to_string(), h.to_string());
        }
    }
    let mut arcs = Vec::new();
    let mut sums = Vec::new();
    for p in PKGS {
        let name = format!("cldr-{p}-{CLDR_VERSION}.tgz");
        let bytes = std::fs::read(dir.join(&name)).map_err(|e| format!("cannot read {name}: {e}"))?;
        let got = unicode_gen::sha256::sha256_hex(&bytes);
        if want.get(&name) != Some(&got) {
            return Err(format!("{name} does not match cldr.sha256sum"));
        }
        arcs.push(Archive::from_tgz(&bytes).map_err(|e| format!("{name}: {e}"))?);
        sums.push((got, name));
    }
    let mut it = arcs.into_iter();
    let c = Cldr { core: it.next().unwrap(), numbers: it.next().unwrap(), dates: it.next().unwrap(), names: it.next().unwrap(), sums };
    let v = json_of(&c.core, "package/package.json")?;
    if jstr(jget(&v, "version")) != Some(CLDR_VERSION) {
        return Err("cldr-core is not 49.0.0".to_string());
    }
    Ok(c)
}

fn json_of(a: &Archive, name: &str) -> Result<Json, String> {
    let b = a.get(name).ok_or_else(|| format!("{name} is not in the archive"))?;
    let s = std::str::from_utf8(b).map_err(|_| format!("{name} is not UTF-8"))?;
    text::json::parse(s).map_err(|e| format!("{name}: {e}"))
}

fn jget<'a>(j: &'a Json, k: &str) -> Option<&'a Json> {
    match j {
        Json::Obj(v) => v.iter().find(|(a, _)| a == k).map(|(_, b)| b),
        _ => None,
    }
}

fn jpath<'a>(j: &'a Json, p: &[&str]) -> Option<&'a Json> {
    let mut o = j;
    for k in p {
        o = jget(o, k)?;
    }
    Some(o)
}

fn jstr(j: Option<&Json>) -> Option<&str> {
    match j {
        Some(Json::Str(s)) => Some(s),
        _ => None,
    }
}

fn jobj(j: Option<&Json>) -> &[(String, Json)] {
    match j {
        Some(Json::Obj(v)) => v,
        _ => &[],
    }
}

fn jarr(j: Option<&Json>) -> &[Json] {
    match j {
        Some(Json::Arr(v)) => v,
        _ => &[],
    }
}

// ------------------------------------------------------------------ the raw data of one CLDR locale file

#[derive(Default, Clone)]
struct NumOwn {
    decimal: Option<String>,
    group: Option<String>,
    minus: Option<String>,
    percent: Option<String>,
    min_group: Option<String>,
    decimal_pat: Option<String>,
    percent_pat: Option<String>,
    currency_pat: Option<String>,
    currency_nocur_pat: Option<String>,
    accounting_pat: Option<String>,
}

#[derive(Default, Clone)]
struct CalOwn {
    months_wide: Option<Vec<String>>,
    months_abbr: Option<Vec<String>>,
    months_alone: Option<Vec<String>>,
    days_wide: Option<Vec<String>>,
    days_abbr: Option<Vec<String>>,
    am: Option<String>,
    pm: Option<String>,
    date_short: Option<String>,
    date_long: Option<String>,
    time_short: Option<String>,
}

const DAYKEYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn s(j: Option<&Json>) -> Option<String> {
    jstr(j).map(|x| x.to_string())
}

fn names_of(j: Option<&Json>, keys: &[String]) -> Option<Vec<String>> {
    keys.iter().map(|k| jstr(jget(j?, k)).map(|x| x.to_string())).collect()
}

fn read_num(c: &Cldr, loc: &str) -> Result<NumOwn, String> {
    let name = format!("package/main/{loc}/numbers.json");
    if !c.numbers.has(&name) {
        return Ok(NumOwn::default());
    }
    let j = json_of(&c.numbers, &name)?;
    let n = jpath(&j, &["main", loc, "numbers"]);
    let sy = n.and_then(|n| jget(n, "symbols-numberSystem-latn"));
    let cf = n.and_then(|n| jget(n, "currencyFormats-numberSystem-latn"));
    Ok(NumOwn {
        decimal: s(sy.and_then(|x| jget(x, "decimal"))),
        group: s(sy.and_then(|x| jget(x, "group"))),
        minus: s(sy.and_then(|x| jget(x, "minusSign"))),
        percent: s(sy.and_then(|x| jget(x, "percentSign"))),
        min_group: s(n.and_then(|n| jget(n, "minimumGroupingDigits"))),
        decimal_pat: s(n.and_then(|n| jpath(n, &["decimalFormats-numberSystem-latn", "standard"]))),
        percent_pat: s(n.and_then(|n| jpath(n, &["percentFormats-numberSystem-latn", "standard"]))),
        currency_pat: s(cf.and_then(|x| jget(x, "standard"))),
        currency_nocur_pat: s(cf.and_then(|x| jget(x, "standard-noCurrency"))),
        accounting_pat: s(cf.and_then(|x| jget(x, "accounting"))),
    })
}

fn read_cal(c: &Cldr, loc: &str) -> Result<CalOwn, String> {
    let name = format!("package/main/{loc}/ca-gregorian.json");
    if !c.dates.has(&name) {
        return Ok(CalOwn::default());
    }
    let j = json_of(&c.dates, &name)?;
    let g = jpath(&j, &["main", loc, "dates", "calendars", "gregorian"]);
    let mk: Vec<String> = (1..=12).map(|m| m.to_string()).collect();
    let dk: Vec<String> = DAYKEYS.iter().map(|d| d.to_string()).collect();
    let months = |ctx: &str, w: &str| names_of(g.and_then(|g| jpath(g, &["months", ctx, w])), &mk);
    let days = |w: &str| names_of(g.and_then(|g| jpath(g, &["days", "format", w])), &dk);
    let per = |k: &str| s(g.and_then(|g| jpath(g, &["dayPeriods", "format", "abbreviated", k])));
    Ok(CalOwn {
        months_wide: months("format", "wide"),
        months_abbr: months("format", "abbreviated"),
        months_alone: months("stand-alone", "wide"),
        days_wide: days("wide"),
        days_abbr: days("abbreviated"),
        am: per("am"),
        pm: per("pm"),
        date_short: s(g.and_then(|g| jpath(g, &["dateFormats", "short"]))),
        date_long: s(g.and_then(|g| jpath(g, &["dateFormats", "long"]))),
        time_short: s(g.and_then(|g| jpath(g, &["timeFormats", "short"]))),
    })
}

/// A locale file's own currency symbols: code -> (symbol, narrow symbol).
type SymMap = BTreeMap<String, (Option<String>, Option<String>)>;

fn read_syms(c: &Cldr, loc: &str) -> Result<SymMap, String> {
    let name = format!("package/main/{loc}/currencies.json");
    let mut out = SymMap::new();
    if !c.numbers.has(&name) {
        return Ok(out);
    }
    let j = json_of(&c.numbers, &name)?;
    for (code, v) in jobj(jpath(&j, &["main", loc, "numbers", "currencies"])) {
        let a = s(jget(v, "symbol"));
        let b = s(jget(v, "symbol-alt-narrow"));
        if a.is_some() || b.is_some() {
            out.insert(code.clone(), (a, b));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ CLDR pattern -> the internal pattern (L10-L13, L31a)

#[derive(Clone, Copy, PartialEq)]
enum PKind {
    Short,
    Long,
    Time,
}

enum Part {
    Field(char, usize),
    Lit(char),
}

fn cldr_parts(p: &str) -> Result<Vec<Part>, String> {
    let c: Vec<char> = p.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\'' {
            if c.get(i + 1) == Some(&'\'') {
                out.push(Part::Lit('\''));
                i += 2;
                continue;
            }
            i += 1;
            loop {
                match c.get(i) {
                    None => return Err("a quote is not closed".to_string()),
                    Some('\'') if c.get(i + 1) == Some(&'\'') => {
                        out.push(Part::Lit('\''));
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        break;
                    }
                    Some(&ch) => {
                        out.push(Part::Lit(ch));
                        i += 1;
                    }
                }
            }
        } else if c[i].is_ascii_alphabetic() {
            let mut j = i;
            while j < c.len() && c[j] == c[i] {
                j += 1;
            }
            out.push(Part::Field(c[i], j - i));
            i = j;
        } else {
            out.push(Part::Lit(c[i]));
            i += 1;
        }
    }
    Ok(out)
}

/// The internal pattern of a CLDR pattern, or the reason it cannot be expressed.
fn convert(p: &str, kind: PKind) -> Result<String, String> {
    let parts = cldr_parts(p)?;
    enum It {
        Tok(&'static str),
        Lit(char),
    }
    let mut items: Vec<It> = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        match *part {
            Part::Lit(ch) => {
                // L12: a space before the AM / PM marker is U+0020
                let before_a = matches!(parts.get(k + 1), Some(Part::Field('a', _)));
                if kind == PKind::Time && before_a && ch.is_whitespace() {
                    items.push(It::Lit(' '));
                } else {
                    items.push(It::Lit(ch));
                }
            }
            Part::Field(c, n) => {
                let tok: &'static str = match (c, n, kind) {
                    ('y', 2, PKind::Long) => "YY",
                    // L10: the short date's year is 4 digits
                    ('y', _, PKind::Short) => "YYYY",
                    ('y', _, PKind::Long) => "YYYY",
                    ('M', 1 | 2, PKind::Short) => "MM",
                    ('M', 1, PKind::Long) => "M",
                    ('M', 2, PKind::Long) => "MM",
                    ('M', 3, PKind::Long | PKind::Short) => "MMM",
                    ('M', 4, PKind::Long | PKind::Short) => "MMMM",
                    ('d', 1 | 2, PKind::Short) => "DD",
                    ('d', 1, PKind::Long) => "D",
                    ('d', 2, PKind::Long) => "DD",
                    ('E', 1..=3, PKind::Long) => "EEE",
                    ('E', 4, PKind::Long) => "EEEE",
                    ('a', 1, PKind::Time) => "AM",
                    ('h', 1, PKind::Time) => "h",
                    ('h', 2, PKind::Time) => "hh",
                    ('H', 1, PKind::Time) => "H",
                    ('H', 2, PKind::Time) => "HH",
                    ('m', 2, PKind::Time) => "mm",
                    ('s', 2, PKind::Time) => "ss",
                    _ => return Err(format!("the pattern letter {} x{} of {:?} has no internal form", c, n, p)),
                };
                items.push(It::Tok(tok));
            }
        }
    }
    // write it: a run of literal characters is quoted when it holds an ASCII letter or a double quote
    let mut o = String::new();
    let mut i = 0;
    while i < items.len() {
        match &items[i] {
            It::Tok(t) => {
                o.push_str(t);
                i += 1;
            }
            It::Lit(_) => {
                let mut run = String::new();
                while let Some(It::Lit(ch)) = items.get(i) {
                    run.push(*ch);
                    i += 1;
                }
                if run.chars().any(|ch| ch.is_ascii_alphabetic() || ch == '"') {
                    o.push('"');
                    o.push_str(&run.replace('"', "\"\""));
                    o.push('"');
                } else {
                    o.push_str(&run);
                }
            }
        }
    }
    Ok(o)
}

// ------------------------------------------------------------------ the run

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NumRow {
    decimal: String,
    group: String,
    minus: String,
    percent: String,
    min_group: u8,
    decimal_pat: String,
    percent_pat: String,
    currency_pat: String,
    currency_nocur_pat: String,
    accounting_pat: String,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CalRow {
    months_wide: usize,
    months_abbr: usize,
    months_alone: usize,
    days_wide: usize,
    days_abbr: usize,
    am: String,
    pm: String,
    date_short: String,
    date_long: String,
    time_short: String,
}

type SymSet = Vec<(String, String, String)>;

struct Pool<T: Ord + Clone> {
    items: Vec<T>,
    map: BTreeMap<T, usize>,
}

impl<T: Ord + Clone> Pool<T> {
    fn new() -> Self {
        Pool { items: Vec::new(), map: BTreeMap::new() }
    }
    fn id(&mut self, t: T) -> usize {
        if let Some(&i) = self.map.get(&t) {
            return i;
        }
        self.items.push(t.clone());
        self.map.insert(t, self.items.len() - 1);
        self.items.len() - 1
    }
}

fn q(x: &str) -> String {
    format!("{x:?}")
}

/// The generator's view of one CLDR locale name's inheritance.
struct Tree<'a> {
    files: &'a BTreeSet<String>,
    parent: &'a HashMap<String, String>,
}

impl Tree<'_> {
    /// The CLDR locale files to read for a tag, nearest first: parentLocales, else truncation (L3).
    fn chain(&self, tag: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut x = tag.to_string();
        loop {
            if x == "root" || x.is_empty() {
                break;
            }
            if self.files.contains(&x) {
                out.push(x.clone());
            }
            if let Some(p) = self.parent.get(&x) {
                x = p.clone();
            } else if let Some((h, _)) = x.rsplit_once('-') {
                x = h.to_string();
            } else {
                break;
            }
        }
        out
    }
}

pub fn generate(dir: &Path) -> Result<Generated, String> {
    let c = load(dir)?;
    let sup = json_of(&c.core, "package/supplemental/likelySubtags.json")?;
    let likely: HashMap<String, String> =
        jobj(jpath(&sup, &["supplemental", "likelySubtags"])).iter().filter_map(|(k, v)| jstr(Some(v)).map(|x| (k.clone(), x.to_string()))).collect();
    let pj = json_of(&c.core, "package/supplemental/parentLocales.json")?;
    let parent: HashMap<String, String> = jobj(jpath(&pj, &["supplemental", "parentLocales", "parentLocale"]))
        .iter()
        .filter_map(|(k, v)| jstr(Some(v)).map(|x| (k.clone(), x.to_string())))
        .collect();
    let cd = json_of(&c.core, "package/supplemental/currencyData.json")?;
    let cdata = jpath(&cd, &["supplemental", "currencyData"]);
    let dc = json_of(&c.core, "package/defaultContent.json")?;
    let default_content: Vec<String> = jarr(jget(&dc, "defaultContent")).iter().filter_map(|x| jstr(Some(x)).map(|y| y.to_string())).collect();
    let cov = json_of(&c.core, "package/coverageLevels.json")?;
    let sm = json_of(&c.core, "package/scriptMetadata.json")?;
    let tc = json_of(&c.core, "package/supplemental/territoryContainment.json")?;

    // the CLDR locale folders that have data
    let mut files: BTreeSet<String> = BTreeSet::new();
    for n in c.numbers.names_under("package/main/") {
        if let Some(rest) = n.strip_prefix("package/main/") {
            if let Some((loc, f)) = rest.split_once('/') {
                if f == "numbers.json" {
                    files.insert(loc.to_string());
                }
            }
        }
    }
    let tree = Tree { files: &files, parent: &parent };

    // ---- L2: modern coverage, default numbering latn, left to right; default-content tags of those
    let mut report = String::new();
    let mut excluded = BTreeMap::<&str, usize>::new();
    let mut base: BTreeSet<String> = BTreeSet::new();
    for (loc, lvl) in jobj(jget(&cov, "effectiveCoverageLevels")) {
        if jstr(Some(lvl)) != Some("modern") || !files.contains(loc) {
            *excluded.entry("not modern coverage or no data").or_default() += 1;
            continue;
        }
        let nj = json_of(&c.numbers, &format!("package/main/{loc}/numbers.json"))?;
        if jstr(jpath(&nj, &["main", loc, "numbers", "defaultNumberingSystem"])) != Some("latn") {
            *excluded.entry("default numbering system is not latn (L9)").or_default() += 1;
            continue;
        }
        let parts: Vec<&str> = loc.split('-').collect();
        let mut script = parts[1..].iter().find(|p| p.len() == 4).map(|p| p.to_string());
        if script.is_none() {
            let full = likely.get(loc.as_str()).or_else(|| likely.get(parts[0])).cloned().unwrap_or_default();
            script = full.split('-').skip(1).find(|p| p.len() == 4).map(|p| p.to_string());
        }
        if script.as_deref().is_some_and(|sc| jstr(jpath(&sm, &["scriptMetadata", sc, "rtl"])) == Some("YES")) {
            *excluded.entry("written right to left (L2)").or_default() += 1;
            continue;
        }
        base.insert(loc.clone());
    }
    let mut cand = base.clone();
    loop {
        let mut grew = false;
        for d in &default_content {
            if let Some((h, _)) = d.rsplit_once('-') {
                if cand.contains(h) && !cand.contains(d) {
                    cand.insert(d.clone());
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }

    // ---- the raw data of every locale file
    let mut nums: HashMap<String, NumOwn> = HashMap::new();
    let mut cals: HashMap<String, CalOwn> = HashMap::new();
    let mut syms: HashMap<String, SymMap> = HashMap::new();
    for loc in &files {
        nums.insert(loc.clone(), read_num(&c, loc)?);
        cals.insert(loc.clone(), read_cal(&c, loc)?);
        syms.insert(loc.clone(), read_syms(&c, loc)?);
    }

    // the effective (inherited) symbols of each file, and the difference each makes over its parent
    let mut eff: HashMap<String, SymMap> = HashMap::new();
    let mut order: Vec<&String> = files.iter().collect();
    order.sort_by_key(|l| tree.chain(l).len());
    for loc in order {
        let ch = tree.chain(loc);
        let mut m = ch.get(1).and_then(|p| eff.get(p)).cloned().unwrap_or_default();
        for (code, (a, b)) in &syms[loc] {
            let e = m.entry(code.clone()).or_insert((None, None));
            if a.is_some() {
                e.0 = a.clone();
            }
            if b.is_some() {
                e.1 = b.clone();
            }
        }
        eff.insert(loc.clone(), m);
    }
    let mut diffs: HashMap<String, SymSet> = HashMap::new();
    for loc in &files {
        let ch = tree.chain(loc);
        let pe = ch.get(1).and_then(|p| eff.get(p));
        let mut set = SymSet::new();
        for (code, (a, b)) in &syms[loc] {
            let (pa, pb) = pe.and_then(|m| m.get(code)).cloned().unwrap_or((None, None));
            let sa = match a {
                Some(x) if pa.as_ref().unwrap_or(code) != x => x.clone(),
                _ => String::new(),
            };
            let sb = match b {
                Some(x) if pb.as_ref() != Some(x) => x.clone(),
                _ => String::new(),
            };
            if !sa.is_empty() || !sb.is_empty() {
                set.push((code.clone(), sa, sb));
            }
        }
        diffs.insert(loc.clone(), set);
    }

    // ---- the rows
    let mut num_pool: Pool<NumRow> = Pool::new();
    let mut cal_pool: Pool<CalRow> = Pool::new();
    let mut months_pool: Pool<Vec<String>> = Pool::new();
    let mut days_pool: Pool<Vec<String>> = Pool::new();
    let mut sym_pool: Pool<SymSet> = Pool::new();
    let mut left_out: Vec<(String, String)> = Vec::new();
    // the English names, for the lists
    let en_lang = json_of(&c.names, "package/main/en/languages.json")?;
    let en_terr = json_of(&c.names, "package/main/en/territories.json")?;
    let en_script = json_of(&c.names, "package/main/en/scripts.json")?;
    let lang_names = jpath(&en_lang, &["main", "en", "localeDisplayNames", "languages"]);
    let terr_names = jpath(&en_terr, &["main", "en", "localeDisplayNames", "territories"]);
    let script_names = jpath(&en_script, &["main", "en", "localeDisplayNames", "scripts"]);
    struct Row {
        tag: String,
        name: String,
        num: usize,
        cal: usize,
        syms: Vec<usize>,
    }
    let mut rows: Vec<Row> = Vec::new();
    'tags: for tag in &cand {
        let ch = tree.chain(tag);
        if ch.is_empty() {
            left_out.push((tag.clone(), "no CLDR data in its chain".to_string()));
            continue;
        }
        macro_rules! pick {
            ($map:expr, $f:ident) => {
                ch.iter().find_map(|l| $map[l].$f.clone())
            };
        }
        macro_rules! need {
            ($v:expr, $what:expr) => {
                match $v {
                    Some(x) => x,
                    None => {
                        left_out.push((tag.clone(), format!("{} is missing in its chain", $what)));
                        continue 'tags;
                    }
                }
            };
        }
        let n = NumRow {
            decimal: need!(pick!(nums, decimal), "the decimal mark"),
            group: need!(pick!(nums, group), "the group mark"),
            minus: need!(pick!(nums, minus), "the minus sign"),
            percent: need!(pick!(nums, percent), "the percent sign"),
            min_group: need!(pick!(nums, min_group), "minimumGroupingDigits").parse().map_err(|_| "bad minimumGroupingDigits".to_string())?,
            decimal_pat: need!(pick!(nums, decimal_pat), "the decimal pattern"),
            percent_pat: need!(pick!(nums, percent_pat), "the percent pattern"),
            currency_pat: need!(pick!(nums, currency_pat), "the currency pattern"),
            currency_nocur_pat: need!(pick!(nums, currency_nocur_pat), "the currency pattern without a currency"),
            accounting_pat: need!(pick!(nums, accounting_pat), "the accounting pattern"),
        };
        let mw = need!(pick!(cals, months_wide), "the month names");
        let ma = need!(pick!(cals, months_abbr), "the abbreviated month names");
        let ms = need!(pick!(cals, months_alone), "the stand-alone month names");
        let dw = need!(pick!(cals, days_wide), "the day names");
        let da = need!(pick!(cals, days_abbr), "the abbreviated day names");
        let am = need!(pick!(cals, am), "the AM marker");
        let pm = need!(pick!(cals, pm), "the PM marker");
        let ds = need!(pick!(cals, date_short), "the short date pattern");
        let dl = need!(pick!(cals, date_long), "the long date pattern");
        let ts = need!(pick!(cals, time_short), "the short time pattern");
        let mut conv = |p: &str, k: PKind, what: &str| -> Option<String> {
            match convert(p, k) {
                Ok(x) => Some(x),
                Err(e) => {
                    left_out.push((tag.clone(), format!("{what}: {e}")));
                    None
                }
            }
        };
        let Some(ds) = conv(&ds, PKind::Short, "date.short") else { continue };
        let Some(dl) = conv(&dl, PKind::Long, "date.long") else { continue };
        let Some(ts) = conv(&ts, PKind::Time, "time.short") else { continue };
        let cal = CalRow {
            months_wide: months_pool.id(mw),
            months_abbr: months_pool.id(ma),
            months_alone: months_pool.id(ms),
            days_wide: days_pool.id(dw),
            days_abbr: days_pool.id(da),
            am,
            pm,
            date_short: ds,
            date_long: dl,
            time_short: ts,
        };
        let sy: Vec<usize> = ch.iter().filter(|l| !diffs[*l].is_empty()).map(|l| sym_pool.id(diffs[l].clone())).collect();
        // the name: Language (Script, Region) from the English names
        let parts: Vec<&str> = tag.split('-').collect();
        let lang = jstr(lang_names.and_then(|l| jget(l, parts[0]))).unwrap_or(parts[0]).to_string();
        let mut extra: Vec<String> = Vec::new();
        for p in &parts[1..] {
            if p.len() == 4 && p.chars().all(|x| x.is_ascii_alphabetic()) {
                extra.push(jstr(script_names.and_then(|l| jget(l, p))).unwrap_or(p).to_string());
            } else if p.len() == 2 || (p.len() == 3 && p.chars().all(|x| x.is_ascii_digit())) {
                extra.push(jstr(terr_names.and_then(|l| jget(l, p))).unwrap_or(p).to_string());
            } else {
                extra.push((*p).to_string());
            }
        }
        let name = if extra.is_empty() { lang } else { format!("{lang} ({})", extra.join(", ")) };
        rows.push(Row { tag: tag.clone(), name, num: num_pool.id(n), cal: cal_pool.id(cal), syms: sy });
    }
    rows.sort_by(|a, b| a.tag.cmp(&b.tag));

    // ---- the supplemental tables
    let languages: BTreeSet<&str> = rows.iter().map(|r| r.tag.split('-').next().unwrap_or("")).collect();
    let mut likely_rows: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in &likely {
        let kp: Vec<&str> = k.split('-').collect();
        if kp.len() > 2 || (kp.len() == 2 && kp[1].len() != 4) || !languages.contains(kp[0]) {
            continue;
        }
        if let Some(r) = v.split('-').skip(1).find(|p| (p.len() == 2 && p.chars().all(|x| x.is_ascii_uppercase())) || (p.len() == 3 && p.chars().all(|x| x.is_ascii_digit()))) {
            likely_rows.insert(k.clone(), r.to_string());
        }
    }
    let mut regions: BTreeSet<String> = BTreeSet::new();
    let is_region = |x: &str| (x.len() == 2 && x.chars().all(|c| c.is_ascii_uppercase())) || (x.len() == 3 && x.chars().all(|c| c.is_ascii_digit()));
    for (k, v) in jobj(jpath(&tc, &["supplemental", "territoryContainment"])) {
        if is_region(k) {
            regions.insert(k.clone());
        }
        for m in jarr(jget(v, "_contains")) {
            if let Some(m) = jstr(Some(m)) {
                if is_region(m) {
                    regions.insert(m.to_string());
                }
            }
        }
    }
    let mut region_cur: BTreeMap<String, String> = BTreeMap::new();
    for (r, list) in jobj(cdata.and_then(|d| jget(d, "region"))) {
        regions.insert(r.clone());
        for entry in jarr(Some(list)) {
            if let Json::Obj(e) = entry {
                for (code, info) in e {
                    if jget(info, "_to").is_none() && jstr(jget(info, "_tender")) != Some("false") && !region_cur.contains_key(r) {
                        region_cur.insert(r.clone(), code.clone());
                    }
                }
            }
        }
    }
    let mut fractions: BTreeMap<String, u8> = BTreeMap::new();
    for (code, v) in jobj(cdata.and_then(|d| jget(d, "fractions"))) {
        if code != "DEFAULT" {
            fractions.insert(code.clone(), jstr(jget(v, "_digits")).and_then(|x| x.parse().ok()).ok_or("a bad _digits")?);
        }
    }
    let default_digits: u8 = jstr(cdata.and_then(|d| jpath(d, &["fractions", "DEFAULT", "_digits"]))).and_then(|x| x.parse().ok()).ok_or("no default digits")?;
    let scripts: BTreeSet<String> = jobj(jget(&sm, "scriptMetadata")).iter().map(|(k, _)| k.clone()).collect();
    let en_cur = json_of(&c.numbers, "package/main/en/currencies.json")?;
    let currencies: BTreeSet<String> = jobj(jpath(&en_cur, &["main", "en", "numbers", "currencies"]))
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| k.len() == 3 && k.chars().all(|c| c.is_ascii_uppercase()))
        .collect();
    let parents_out: BTreeMap<&String, &String> = parent.iter().collect();

    // ---- write the tables
    let mut o = String::new();
    o.push_str("// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.\n");
    o.push_str("// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.\n");
    o.push_str("// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.\n//\n");
    let _ = writeln!(o, "// GENERATED by cldr-gen from Unicode CLDR {CLDR_VERSION}. DO NOT EDIT: re-run the generator (cargo run -p cldr-gen --release).");
    o.push_str("// Locale tables of the names table cleanroom/shared/lc-locales-currencies-names.md (rows L1-L16, L31a): numbers, calendars,\n");
    o.push_str("// currency symbols (what each locale adds to its parent's), likely subtags, parent locales, valid regions and scripts,\n");
    o.push_str("// currency digits and the currency of each region.  Nothing is read at run time.\n");
    o.push_str("// Sources (SHA-256):\n");
    for (h, n) in &c.sums {
        let _ = writeln!(o, "//   {h}  {n}");
    }
    o.push_str("//\n// The CLDR data is under the Unicode License v3 (thirdparty/cldr/LICENSE), whose notice follows:\n//\n");
    let lic = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../thirdparty/cldr/LICENSE")).map_err(|e| format!("cannot read thirdparty/cldr/LICENSE: {e}"))?;
    for l in lic.lines() {
        if l.is_empty() {
            o.push_str("//\n");
        } else {
            let _ = writeln!(o, "//   {l}");
        }
    }
    o.push_str("\nuse crate::{Cal, Num, Row};\n\n");
    let _ = writeln!(o, "pub static NUMS: [Num; {}] = [", num_pool.items.len());
    for n in &num_pool.items {
        let _ = writeln!(
            o,
            "    Num {{ decimal: {}, group: {}, minus: {}, percent: {}, min_group: {}, decimal_pat: {}, percent_pat: {}, currency_pat: {}, currency_nocur_pat: {}, accounting_pat: {} }},",
            q(&n.decimal), q(&n.group), q(&n.minus), q(&n.percent), n.min_group, q(&n.decimal_pat), q(&n.percent_pat), q(&n.currency_pat),
            q(&n.currency_nocur_pat), q(&n.accounting_pat)
        );
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "pub static MONTHS: [[&str; 12]; {}] = [", months_pool.items.len());
    for m in &months_pool.items {
        let _ = writeln!(o, "    [{}],", m.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "pub static DAYS: [[&str; 7]; {}] = [", days_pool.items.len());
    for m in &days_pool.items {
        let _ = writeln!(o, "    [{}],", m.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "pub static CALS: [Cal; {}] = [", cal_pool.items.len());
    for k in &cal_pool.items {
        let _ = writeln!(
            o,
            "    Cal {{ months_wide: {}, months_abbr: {}, months_alone: {}, days_wide: {}, days_abbr: {}, am: {}, pm: {}, date_short: {}, date_long: {}, time_short: {} }},",
            k.months_wide, k.months_abbr, k.months_alone, k.days_wide, k.days_abbr, q(&k.am), q(&k.pm), q(&k.date_short), q(&k.date_long), q(&k.time_short)
        );
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "/// What each set of locales adds to its parent's currency symbols: (code, symbol, narrow symbol), \"\" = nothing added.");
    let _ = writeln!(o, "pub static SYMSETS: [&[(&str, &str, &str)]; {}] = [", sym_pool.items.len());
    for set in &sym_pool.items {
        o.push_str("    &[");
        for (i, (code, a, b)) in set.iter().enumerate() {
            if i > 0 {
                o.push_str(", ");
            }
            let _ = write!(o, "({}, {}, {})", q(code), q(a), q(b));
        }
        o.push_str("],\n");
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "/// The shipped locales, sorted by tag (CLDR's available locales and its default-content tags: clarification 8).");
    let _ = writeln!(o, "pub static ROWS: [Row; {}] = [", rows.len());
    for r in &rows {
        let _ = writeln!(
            o,
            "    Row {{ tag: {}, name: {}, num: {}, cal: {}, syms: &[{}] }},",
            q(&r.tag), q(&r.name), r.num, r.cal, r.syms.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")
        );
    }
    o.push_str("];\n\n");
    o.push_str("/// CLDR's parentLocales (child, parent); a tag with no entry truncates.\n");
    let _ = writeln!(o, "pub static PARENTS: [(&str, &str); {}] = [", parents_out.len());
    for (k, v) in &parents_out {
        let _ = writeln!(o, "    ({}, {}),", q(k), q(v));
    }
    o.push_str("];\n\n");
    o.push_str("/// The region of CLDR's likely subtags for a bare language or language-Script.\n");
    let _ = writeln!(o, "pub static LIKELY_REGION: [(&str, &str); {}] = [", likely_rows.len());
    for (k, v) in &likely_rows {
        let _ = writeln!(o, "    ({}, {}),", q(k), q(v));
    }
    o.push_str("];\n\n");
    o.push_str("/// The valid regions (ISO 3166 and UN M.49), sorted.\n");
    let _ = writeln!(o, "pub static REGIONS: [&str; {}] = [{}];\n", regions.len(), regions.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
    o.push_str("/// The valid scripts, sorted.\n");
    let _ = writeln!(o, "pub static SCRIPTS: [&str; {}] = [{}];\n", scripts.len(), scripts.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
    o.push_str("/// The current tender currency of each region that has one, sorted by region.\n");
    let _ = writeln!(o, "pub static REGION_CURRENCY: [(&str, &str); {}] = [", region_cur.len());
    for (k, v) in &region_cur {
        let _ = writeln!(o, "    ({}, {}),", q(k), q(v));
    }
    o.push_str("];\n\n");
    o.push_str("/// ISO 4217 digits of the currencies that differ from the default, sorted by code.\n");
    let _ = writeln!(o, "pub static CURRENCY_DIGITS: [(&str, u8); {}] = [", fractions.len());
    for (k, v) in &fractions {
        let _ = writeln!(o, "    ({}, {}),", q(k), v);
    }
    o.push_str("];\n\n");
    let _ = writeln!(o, "pub const DEFAULT_DIGITS: u8 = {default_digits};\n");
    o.push_str("/// The ISO 4217 codes CLDR knows (current and historic), sorted.\n");
    let _ = writeln!(o, "pub static CURRENCIES: [&str; {}] = [{}];\n", currencies.len(), currencies.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
    o.push_str("/// Locales a CLDR default-content or coverage rule admitted but cldr-gen could not express (L31a): (tag, reason).\n");
    let _ = writeln!(o, "pub static LEFT_OUT: [(&str, &str); {}] = [", left_out.len());
    for (k, v) in &left_out {
        let _ = writeln!(o, "    ({}, {}),", q(k), q(v));
    }
    o.push_str("];\n");

    let _ = writeln!(report, "cldr-gen: {} locales shipped ({} CLDR locale files, {} distinct number tables, {} calendars, {} symbol sets)", rows.len(), files.len(), num_pool.items.len(), cal_pool.items.len(), sym_pool.items.len());
    let _ = writeln!(report, "left out by L2: {}", excluded.iter().map(|(k, v)| format!("{v} ({k})")).collect::<Vec<_>>().join("; "));
    let _ = writeln!(report, "left out by L31a (a pattern or datum cldr-gen cannot express): {}", left_out.len());
    for (t, r) in &left_out {
        let _ = writeln!(report, "  {t}: {r}");
    }
    Ok(Generated { files: vec![("tables.rs".to_string(), o)], report })
}
