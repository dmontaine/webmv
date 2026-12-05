// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Running a report: the data's query runs once on one snapshot under the CALLER's rights (the same engine and
//! the same masking as any query), the report's computed columns are added, the rows are put in break order,
//! and the bands are worked out into a [`Doc`].  Aggregates are computed here over ALL the rows of the band's
//! scope - the whole data, a break group or one record's lines - with exact decimals, never over a page.
//!
//! Layout rules: a row of a band is its elements left to right; an element's `width` is a percent of the line
//! and the elements without one share what is left; numbers are right aligned unless the element says
//! otherwise.  A break fires when the value of its column changes; the rows are put in the order of the break
//! columns first (stable, so the query's own `BY` still orders the rows inside a group).

use crate::bind::{bind, Bound, Col};
use crate::chart::{self, Chart};
use crate::check::add_computed;
use crate::doc::*;
use crate::expr::{self, Env, Expr, V};
use crate::fmt::{self, Family, Spec};
use crate::interp::{self, Part, Ref};
use crate::model::*;
use crate::params;
use basic_vm::format::{self as bf, MoneyCur};
use query::{Cell, Engine, Host, Input, Params, RunCtx};
use std::cell::RefCell;
use std::collections::HashMap;
use text::json::Json;
use text::Decimal;

#[derive(Debug, Clone, PartialEq)]
pub struct ReportError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

fn err<T>(code: &'static str, message: impl Into<String>) -> Result<T, ReportError> {
    Err(ReportError { code, message: message.into() })
}

/// What a run reads: one snapshot, the catalog as of it, the caller's rights and the engine.
pub struct RunEnv<'a> {
    pub rd: &'a dyn store::Rd,
    pub st: &'a catalog::State,
    pub host: &'a dyn Host,
    pub engine: &'a Engine,
    /// Who runs it: select lists and audit entries name this.
    pub owner: &'a str,
}

pub struct RunOpts {
    /// `YYYY-MM-DD` for `{today}`; None: today in UTC.
    pub today: Option<String>,
    /// More records than this is an error, not a report cut short.
    pub max_rows: usize,
    /// The locale this run asks for when the definition names none (R1, R3, L5): the run body's, else the signed-in person's own;
    /// None - a scheduled report, a job, a program or a token - writes in the system's (`formats.locale`).  A tag with no table is
    /// skipped (L5 (d)).
    pub locale: Option<String>,
}

impl Default for RunOpts {
    fn default() -> RunOpts {
        RunOpts { today: None, max_rows: limits::REPORT_RECORDS, locale: None }
    }
}

/// The locale a run writes in (R1, R2, R3, L5): the definition's own, else the run's request, else the system's.
pub fn run_locale(r: &Report, opts: &RunOpts) -> bf::Locale {
    r.locale.as_deref().and_then(bf::locale).or_else(|| opts.locale.as_deref().and_then(bf::locale)).unwrap_or_else(bf::default_locale)
}

/// The fields a run needs beside the query's columns: the currency field of each money column the data returns, and the currency
/// field an element names (R4), when the query does not return them.  Names the file has; the run adds them as columns.
fn missing_currency_fields(r: &Report, b: &Bound) -> Vec<Vec<String>> {
    let mut want: Vec<String> = b.cols.iter().filter_map(|c| c.currency_field.clone()).collect();
    want.extend(r.elements().into_iter().filter_map(|(_, e)| e.opts.currency_field.clone()));
    let mut out: Vec<Vec<String>> = Vec::new();
    for n in want {
        let there = b.col(&n).is_some() || b.cols.iter().any(|c| c.field.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(&n)));
        if there {
            continue;
        }
        // a column of a group is written GROUP.FIELD (a money column of the group names a column of the same group row)
        if let Some((f, _, g)) = b.file_fields.iter().find(|(f, _, _)| f.eq_ignore_ascii_case(&n)) {
            let path: Vec<String> = match g {
                Some(g) => vec![g.clone(), f.clone()],
                None => vec![f.clone()],
            };
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// The column of the table that holds the currency of column `i`: the catalog's currency field, found by the field's name.
fn link_currency_columns(cols: &mut [Col]) {
    for i in 0..cols.len() {
        let Some(n) = cols[i].currency_field.clone() else { continue };
        let j = cols.iter().position(|c| c.field.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(&n))).or_else(|| cols.iter().position(|c| c.name.eq_ignore_ascii_case(&n)));
        cols[i].cur_col = j;
    }
}

struct Table {
    cols: Vec<Col>,
    rows: Vec<Vec<Cell>>,
}

impl Table {
    fn col(&self, name: &str) -> Option<usize> {
        self.cols.iter().position(|c| c.name.eq_ignore_ascii_case(name)).or_else(|| self.cols.iter().position(|c| c.heading.eq_ignore_ascii_case(name)))
    }
}

fn flat(c: &Cell) -> Vec<String> {
    let mut v = Vec::new();
    c.flat(&mut v);
    v.retain(|s| !s.is_empty());
    v
}

fn joined(c: &Cell, sep: &str) -> String {
    flat(c).join(sep)
}

/// The i-th value of a cell that holds a list (the i-th line of a group).
fn item(c: &Cell, i: usize) -> String {
    match c {
        Cell::List(v) => v.get(i).map(|x| joined(x, ", ")).unwrap_or_default(),
        Cell::Text(s) if i == 0 => s.clone(),
        _ => String::new(),
    }
}

fn lines_of(c: &Cell) -> usize {
    match c {
        Cell::List(v) => v.len(),
        Cell::Text(s) if !s.is_empty() => 1,
        _ => 0,
    }
}

fn dec(s: &str) -> Option<Decimal> {
    Decimal::parse(s.trim()).ok()
}

fn dtext(d: &Decimal) -> String {
    d.to_string_precision(28)
}

/// What an element is worked out against.
struct Ev<'a> {
    t: &'a Table,
    params: &'a Params,
    title: &'a str,
    today: &'a str,
    /// The rows (indexes into the table) the band covers: aggregates are over these.
    rows: &'a [usize],
    /// The row whose values `{COLUMN}` and field elements show.
    cur: Option<usize>,
    /// A line of a group of the current row: (line, group).
    line: Option<(usize, &'a str)>,
    formulas: &'a HashMap<String, Expr>,
    running: &'a RefCell<HashMap<(String, usize), Decimal>>,
    /// Between the values of one cell.
    sep: &'a str,
    /// For a CSV file: display formats are ignored (they are for people reading a page); dates stay ISO.
    raw: bool,
    /// The locale the page is written in (R1).
    loc: &'a bf::Locale,
}

/// The decimals a number's text has.
fn places_of(s: &str) -> usize {
    s.split_once('.').map_or(0, |(_, f)| f.len())
}

impl Ev<'_> {
    fn in_line(&self, c: &Col) -> bool {
        matches!(self.line, Some((_, g)) if c.many && c.group.as_deref() == Some(g))
    }

    /// The values of column `ci` in the current row (the current line's value inside a line).
    fn values(&self, ci: usize) -> Vec<String> {
        let Some(r) = self.cur else { return Vec::new() };
        let cell = &self.t.rows[r][ci];
        if self.in_line(&self.t.cols[ci]) {
            let v = item(cell, self.line.map_or(0, |l| l.0));
            return if v.is_empty() { Vec::new() } else { vec![v] };
        }
        flat(cell)
    }

    /// Does column `ci` show as money under `format` (names table M10, clarification 11)?  When no format is named and the catalog
    /// gives the field a currency; with `format: "money"` and no currency of its own, the field's; and an element's own
    /// `currency_field` always.  Never in a CSV file (R5) and never for a column the reader sees masked.
    fn money_applies(&self, ci: usize, format: Option<&Spec>) -> bool {
        let c = &self.t.cols[ci];
        if self.raw || c.masked || c.family != Family::Number {
            return false;
        }
        let catalog_money = c.currency.is_some() || c.cur_col.is_some();
        match format {
            None => catalog_money,
            Some(f) => f.opts.currency_field.is_some() || (f.name.as_deref() == Some("money") && catalog_money && f.opts.currency.is_none() && f.opts.currency_code.is_none()),
        }
    }

    /// The currency of the `k`-th value of column `ci` in row `r` (M10, M11, section 9): an element's own code or currency field, else
    /// the catalog's.  A reader who may not read the currency column gets the plain number - no symbol, no code, no text.
    fn cur_of(&self, ci: usize, r: usize, k: usize, format: Option<&Spec>) -> MoneyCur {
        let c = &self.t.cols[ci];
        if let Some(o) = format.map(|f| &f.opts) {
            if let Some(code) = &o.currency_code {
                return MoneyCur::Code(code.to_ascii_uppercase());
            }
            if let Some(n) = &o.currency_field {
                return match self.t.col(n) {
                    Some(cj) => self.cur_in(cj, r, k),
                    None => MoneyCur::Plain,
                };
            }
        }
        if let Some(code) = &c.currency {
            return MoneyCur::Code(code.clone());
        }
        match c.cur_col {
            Some(cj) => self.cur_in(cj, r, k),
            None => MoneyCur::Plain,
        }
    }

    /// What column `cj` holds as a currency for the `k`-th value of row `r`.
    fn cur_in(&self, cj: usize, r: usize, k: usize) -> MoneyCur {
        let cc = &self.t.cols[cj];
        if cc.masked {
            return MoneyCur::Plain;
        }
        let cell = &self.t.rows[r][cj];
        let text = if cc.many { item(cell, k) } else { joined(cell, " ") };
        MoneyCur::of_text(text.trim())
    }

    /// The values of column `ci` in the current row with their place in the cell (the line's own inside a line).
    fn indexed_values(&self, ci: usize) -> Vec<(usize, String)> {
        let Some(r) = self.cur else { return Vec::new() };
        let cell = &self.t.rows[r][ci];
        if self.in_line(&self.t.cols[ci]) {
            let k = self.line.map_or(0, |l| l.0);
            let v = item(cell, k);
            return if v.is_empty() { Vec::new() } else { vec![(k, v)] };
        }
        match cell {
            Cell::List(v) => v.iter().enumerate().map(|(k, x)| (k, joined(x, ", "))).filter(|(_, s)| !s.is_empty()).collect(),
            Cell::Text(s) if !s.is_empty() => vec![(0, s.clone())],
            _ => Vec::new(),
        }
    }

    /// A money column's values for a person, each in the currency its own record gives it.
    fn show_money(&self, ci: usize, format: Option<&Spec>) -> String {
        let (c, Some(r)) = (&self.t.cols[ci], self.cur) else { return String::new() };
        self.indexed_values(ci)
            .iter()
            .map(|(k, v)| {
                let v = v.trim();
                let cur = self.cur_of(ci, r, *k, format);
                let scale = c.scale.map_or_else(|| places_of(v), |s| s as usize);
                match format {
                    None => bf::money_text(self.loc, v, scale, &cur, None),
                    Some(f) => fmt::apply_money_in(f, v, scale, &cur, self.loc),
                }
            })
            .collect::<Vec<_>>()
            .join(self.sep)
    }

    fn show(&self, ci: usize, format: Option<&Spec>) -> String {
        let fam = self.t.cols[ci].family;
        if self.money_applies(ci, format) {
            return self.show_money(ci, format);
        }
        self.values(ci)
            .iter()
            .map(|v| match format {
                Some(f) => fmt::apply_spec_in(f, v, fam, self.loc),
                None => fmt::plain(v, fam, false),
            })
            .collect::<Vec<_>>()
            .join(self.sep)
    }

    /// An aggregate of a money column (M15): a sum over several currencies is one line per currency, in code order, each in the code
    /// form; over one currency, one total in the ordinary form; a reader who may not read the currency column gets one plain total
    /// with no codes (section 9, clarification 19); any other aggregate over mixed currencies is the plain number.
    fn agg_money(&self, func: Func, ci: usize, total: &str, format: Option<&Spec>) -> String {
        let c = &self.t.cols[ci];
        let display = format.and_then(|f| f.opts.currency_display.as_deref());
        let scale = places_of(total);
        let unreadable = c.currency.is_none() && c.cur_col.is_some_and(|cj| self.t.cols[cj].masked);
        if unreadable {
            return bf::money_text(self.loc, total, scale, &MoneyCur::Plain, None);
        }
        // the currency of every value the band covers
        let mut seen: std::collections::BTreeMap<String, (MoneyCur, Decimal)> = std::collections::BTreeMap::new();
        for &r in self.rows {
            let cell = &self.t.rows[r][ci];
            let n = lines_of(cell).max(1);
            for k in 0..n {
                let v = if matches!(cell, Cell::List(_)) { item(cell, k) } else { joined(cell, " ") };
                let Some(d) = dec(&v) else { continue };
                let cur = self.cur_of(ci, r, k, format);
                let key = match &cur {
                    MoneyCur::Code(c) => format!("C{}", c),
                    MoneyCur::Plain => "P".to_string(),
                    MoneyCur::Text(t) => format!("T{}", t),
                };
                let e = seen.entry(key).or_insert((cur, Decimal::from_i64(0)));
                e.1 = e.1.add(&d).unwrap_or(e.1);
            }
        }
        if seen.len() <= 1 {
            let cur = seen.into_values().next().map(|(c, _)| c).or_else(|| c.currency.clone().map(MoneyCur::Code)).unwrap_or(MoneyCur::Plain);
            return bf::money_text(self.loc, total, scale, &cur, display);
        }
        if func == Func::Sum {
            return seen.values().map(|(cur, sum)| bf::money_text(self.loc, &fmt::fixed(sum, c.scale.map_or(scale, |s| s as usize)), c.scale.map_or(scale, |s| s as usize), cur, Some("code"))).collect::<Vec<_>>().join("\n");
        }
        bf::money_text(self.loc, total, scale, &MoneyCur::Plain, None)
    }

    fn num_value(&self, ci: usize) -> V {
        let Some(r) = self.cur else { return V::S(None) };
        let cell = &self.t.rows[r][ci];
        let c = &self.t.cols[ci];
        if self.in_line(c) {
            return V::S(dec(&item(cell, self.line.map_or(0, |l| l.0))));
        }
        if c.many {
            return match cell {
                Cell::List(v) => V::L(v.iter().map(|x| dec(&joined(x, " "))).collect()),
                Cell::Text(s) => V::L(vec![dec(s)]),
                Cell::Null => V::L(Vec::new()),
            };
        }
        V::S(dec(&joined(cell, " ")))
    }

    fn param_text(&self, n: &str) -> String {
        self.params.get(n).map(params::text_of).unwrap_or_default()
    }

    /// An aggregate over the band's rows: the text, and the family of the result.
    fn aggregate(&self, func: Func, field: Option<&str>, key: &str) -> Result<(String, Family), String> {
        let Some(name) = field else {
            return Ok((self.rows.len().to_string(), Family::Number));
        };
        let ci = self.t.col(name).ok_or_else(|| format!("there is no column {}", name))?;
        let c = &self.t.cols[ci];
        if c.masked && func != Func::Count {
            return Ok(("***".into(), Family::Text));
        }
        if func == Func::Running {
            let add: Decimal = if self.in_line(c) {
                self.values(ci).first().and_then(|v| dec(v)).unwrap_or(Decimal::from_i64(0))
            } else {
                let mut s = Decimal::from_i64(0);
                for v in self.values(ci) {
                    if let Some(d) = dec(&v) {
                        s = s.add(&d).unwrap_or(s);
                    }
                }
                s
            };
            let mut m = self.running.borrow_mut();
            let acc = m.entry((key.to_string(), ci)).or_insert(Decimal::from_i64(0));
            *acc = acc.add(&add).unwrap_or(*acc);
            let t = match c.scale {
                Some(s) => fmt::fixed(acc, s as usize),
                None => dtext(acc),
            };
            return Ok((t, Family::Number));
        }
        let mut vals: Vec<String> = Vec::new();
        for r in self.rows {
            vals.extend(flat(&self.t.rows[*r][ci]));
        }
        Ok(match func {
            Func::Count => (vals.len().to_string(), Family::Number),
            Func::Sum | Func::Mean => {
                let mut s = Decimal::from_i64(0);
                let mut n = 0i64;
                for v in &vals {
                    if let Some(d) = dec(v) {
                        s = s.add(&d).map_err(|e| e.to_string())?;
                        n += 1;
                    }
                }
                if func == Func::Sum {
                    (
                        match c.scale {
                            Some(sc) => fmt::fixed(&s, sc as usize),
                            None => dtext(&s),
                        },
                        Family::Number,
                    )
                } else if n == 0 {
                    (String::new(), Family::Number)
                } else {
                    let m = s.div(&Decimal::from_i64(n)).map_err(|e| e.to_string())?;
                    (fmt::fixed(&m, c.scale.map_or(2, |x| x as usize + 2).min(8)), Family::Number)
                }
            }
            _ => {
                let mut best: Option<(String, Key)> = None;
                for v in vals {
                    let k = key_of(&v, c.family, false);
                    let better = match &best {
                        None => true,
                        Some((_, bk)) => {
                            if func == Func::Min {
                                k < *bk
                            } else {
                                k > *bk
                            }
                        }
                    };
                    if better {
                        best = Some((v, k));
                    }
                }
                (best.map(|b| b.0).unwrap_or_default(), c.family)
            }
        })
    }

    fn agg_text(&self, func: Func, field: Option<&str>, format: Option<&Spec>, key: &str) -> Result<String, String> {
        let (t, fam) = self.aggregate(func, field, key)?;
        // a total of a money column (M10, M15): the one currency, or one line for each of several
        if let (Some(name), Family::Number, false) = (field, fam, t.is_empty() || func == Func::Count) {
            if let Some(ci) = self.t.col(name) {
                if self.money_applies(ci, format) && (func != Func::Running || self.t.cols[ci].currency.is_some()) {
                    return Ok(self.agg_money(func, ci, &t, format));
                }
            }
        }
        Ok(match format {
            Some(f) if !t.is_empty() => fmt::apply_spec_in(f, &t, fam, self.loc),
            _ => t,
        })
    }

    fn formula_text(&self, src: &str, format: Option<&Spec>) -> Result<String, String> {
        let e = self.formulas.get(src).ok_or_else(|| format!("the formula {:?} was not read", src))?;
        let (mut names, mut ps) = (Vec::new(), Vec::new());
        e.uses(&mut names, &mut ps);
        if names.iter().filter_map(|n| self.t.col(n)).any(|ci| self.t.cols[ci].masked) {
            return Ok("***".into());
        }
        let one = |d: &Option<Decimal>| match d {
            None => String::new(),
            Some(d) => match format {
                Some(f) => fmt::apply_spec_in(f, &dtext(d), Family::Number, self.loc),
                None => dtext(d),
            },
        };
        Ok(match expr::eval(e, self)? {
            V::S(d) => one(&d),
            V::L(l) => l.iter().map(one).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(self.sep),
        })
    }

    /// An interpolated text as pieces (page numbers stay open).
    fn pieces(&self, src: &str, key: &str) -> Result<Vec<Piece>, String> {
        fn push(out: &mut Vec<Piece>, s: String) {
            match out.last_mut() {
                Some(Piece::Lit(l)) => l.push_str(&s),
                _ => out.push(Piece::Lit(s)),
            }
        }
        let mut out: Vec<Piece> = Vec::new();
        for p in interp::parse(src)? {
            match p {
                Part::Lit(s) => push(&mut out, s),
                Part::Ref { r, format } => {
                    // a format the deploy check refused never reaches a run; one that did not read shows the value as it is
                    let spec = format.as_deref().and_then(|s| Spec::from_pipe(s).ok());
                    let f = spec.as_ref();
                    match r {
                        Ref::Page => out.push(Piece::Page),
                        Ref::Pages => out.push(Piece::Pages),
                        Ref::Title => push(&mut out, self.title.to_string()),
                        Ref::Today => push(&mut out, self.today.to_string()),
                        Ref::Count => push(&mut out, self.rows.len().to_string()),
                        Ref::Param(n) => push(&mut out, self.param_text(&n)),
                        Ref::Agg(func, c) => push(&mut out, self.agg_text(func, Some(&c), f, &format!("{}:{}", key, c))?),
                        Ref::Col(c) => {
                            let ci = self.t.col(&c).ok_or_else(|| format!("there is no column {}", c))?;
                            push(&mut out, self.show(ci, f));
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn align_of(&self, e: &Element) -> Align {
        if let Some(a) = e.align {
            return a;
        }
        let num = match &e.kind {
            Kind::Field(n) => self.t.col(n).is_some_and(|ci| self.t.cols[ci].family == Family::Number),
            Kind::Formula(_) => true,
            Kind::Aggregate { func, field } => match (func, field) {
                (Func::Min | Func::Max, Some(f)) => self.t.col(f).is_some_and(|ci| self.t.cols[ci].family == Family::Number),
                _ => true,
            },
            _ => false,
        };
        if num {
            Align::Right
        } else {
            Align::Left
        }
    }

    /// The text of a data element (field, formula, aggregate), for a cell or a CSV column.
    fn data_text(&self, e: &Element) -> Result<Option<String>, String> {
        let key = e.at.join("/");
        let spec = if self.raw { None } else { Spec::of_element(e) };
        let format = spec.as_ref();
        Ok(match &e.kind {
            Kind::Field(n) => {
                let ci = self.t.col(n).ok_or_else(|| format!("there is no column {}", n))?;
                Some(self.show(ci, format))
            }
            Kind::Formula(f) => Some(self.formula_text(f, format)?),
            Kind::Aggregate { func, field } => Some(self.agg_text(*func, field.as_deref(), format, &key)?),
            _ => None,
        })
    }

    /// A chart over the rows the band covers.  A refusal is `code: message`, read back by [`coded`].
    fn chart(&self, d: &ChartDef) -> Result<Chart, String> {
        let coded_fail = |f: chart::Fail| format!("{}: {}", f.code, f.message);
        chart::check_points(self.rows.len(), d.y.len()).map_err(coded_fail)?;
        if !chart::TYPES.contains(&d.chart.as_str()) {
            return Err(format!("report.chart_type: {:?} is not a chart type in a report: the types are {}", d.chart, chart::TYPES.join(", ")));
        }
        let col = |n: &str| self.t.col(n).ok_or_else(|| format!("report.unknown_column: the data has no column {}", n));
        let xi = col(&d.x)?;
        let yis: Vec<usize> = d.y.iter().map(|n| col(n)).collect::<Result<_, _>>()?;
        let si = match &d.series_by {
            Some(n) => Some(col(n)?),
            None => None,
        };
        for ci in std::iter::once(xi).chain(yis.iter().copied()).chain(si) {
            let c = &self.t.cols[ci];
            if c.many {
                return Err(format!("chart.many: {} holds several values per record: a chart draws one value for each row", c.name));
            }
            if c.masked {
                return Err(format!("chart.masked: {} is masked for you, so a chart cannot draw it", c.name));
            }
        }
        for ci in &yis {
            let c = &self.t.cols[*ci];
            if c.family != Family::Number {
                return Err(format!("chart.not_number: {} is {}: a chart draws numbers", c.name, c.ty));
            }
        }
        let xc = &self.t.cols[xi];
        let x_kind = match xc.family {
            Family::Number => chart::XKind::Number,
            Family::Date | Family::DateTime => chart::XKind::Date,
            _ => chart::XKind::Text,
        };
        if d.chart == "scatter" && x_kind == chart::XKind::Text {
            return Err(format!("chart.not_number: {} is {}: the x of a scatter chart is a number or a date", xc.name, xc.ty));
        }
        let first = |ci: usize, r: usize| flat(&self.t.rows[r][ci]).into_iter().next().unwrap_or_default();
        let clean = |s: String| -> String { s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect() };
        let mut rows = Vec::with_capacity(self.rows.len());
        for &r in self.rows {
            let xv = first(xi, r);
            let x_num = match x_kind {
                chart::XKind::Number => dec(&xv).and_then(|d| dtext(&d).parse::<f64>().ok()),
                chart::XKind::Date => day_of(&xv),
                chart::XKind::Text => None,
            };
            let mut ys = Vec::with_capacity(yis.len());
            for &ci in &yis {
                let v = first(ci, r);
                if v.trim().is_empty() {
                    ys.push(None);
                    continue;
                }
                let n = dec(&v).and_then(|d| dtext(&d).parse::<f64>().ok()).ok_or_else(|| format!("chart.not_number: {} has the value {:?}, which is not a number", self.t.cols[ci].name, v))?;
                ys.push(Some((n, fmt::plain(v.trim(), Family::Number, false))));
            }
            rows.push(chart::Pt { x_text: clean(fmt::plain(&xv, xc.family, false)), x_num, series: si.map(|ci| clean(fmt::plain(&first(ci, r), self.t.cols[ci].family, false))).unwrap_or_default(), ys });
        }
        let inp = chart::Input { def: d, x_name: xc.heading.clone(), x_kind, y_names: yis.iter().map(|ci| self.t.cols[*ci].heading.clone()).collect(), rows };
        chart::build(&inp).map_err(coded_fail)
    }

    fn cell(&self, e: &Element) -> Result<DCell, String> {
        let key = e.at.join("/");
        let content = match &e.kind {
            Kind::Chart(d) => Content::Chart(Box::new(self.chart(d)?)),
            Kind::Line => Content::Rule,
            Kind::Text(t) => Content::Text(self.pieces(t, &key)?),
            Kind::Page(None) => Content::Text(vec![Piece::Lit("Page ".into()), Piece::Page, Piece::Lit(" of ".into()), Piece::Pages]),
            Kind::Page(Some(t)) => Content::Text(self.pieces(t, &key)?),
            _ => Content::Text(vec![Piece::Lit(self.data_text(e)?.unwrap_or_default())]),
        };
        Ok(DCell { content, width: 0, align: self.align_of(e), bold: e.bold, italic: e.italic, border: e.border, size: e.size })
    }

    /// The rows of a band: its elements by row, left to right, with their widths.
    fn band(&self, elems: &[Element]) -> Result<Vec<Row>, String> {
        let mut nums: Vec<u32> = elems.iter().map(|e| e.row).collect();
        nums.sort_unstable();
        nums.dedup();
        let mut rows = Vec::new();
        for n in nums {
            let mut row: Row = Vec::new();
            let mut given = Vec::new();
            for e in elems.iter().filter(|e| e.row == n) {
                row.push(self.cell(e)?);
                given.push(e.width);
            }
            let used: u32 = given.iter().flatten().sum();
            let free: Vec<usize> = (0..row.len()).filter(|i| given[*i].is_none()).collect();
            let share = if free.is_empty() { 0 } else { (100u32.saturating_sub(used) / free.len() as u32).max(1) };
            let rest = 100u32.saturating_sub(used).saturating_sub(share * free.len() as u32);
            for (i, c) in row.iter_mut().enumerate() {
                c.width = given[i].unwrap_or(share);
                if free.last() == Some(&i) {
                    c.width += rest;
                }
            }
            rows.push(row);
        }
        Ok(rows)
    }
}

impl Env for Ev<'_> {
    fn name(&self, n: &str) -> Option<V> {
        self.t.col(n).map(|ci| self.num_value(ci))
    }
    fn param(&self, n: &str) -> Option<V> {
        self.params.get(n).map(|j| V::S(dec(&params::text_of(j))))
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Num(Decimal),
    Txt(Vec<u8>),
    Empty,
}

fn key_of(v: &str, fam: Family, natural: bool) -> Key {
    if v.is_empty() {
        return Key::Empty;
    }
    if fam == Family::Number {
        if let Some(d) = dec(v) {
            return Key::Num(d);
        }
    }
    if natural && fam == Family::Text {
        return Key::Txt(text::natural_key(v, false));
    }
    Key::Txt(text::collate::sortkey(v))
}

/// Days since 1970-01-01 of a date cell (the stored `YYYYMMDD`, or ISO; a datetime's date part).
fn day_of(s: &str) -> Option<f64> {
    let (y, m, d) = s.get(..10).and_then(catalog::value::parse_date_iso).or_else(|| s.get(..8).and_then(catalog::value::parse_date))?;
    Some(catalog::value::days_from_civil(y, m, d) as f64)
}

/// A chart's refusal (`code: message`) as the error of the run; any other message is `report.run`.
fn coded(e: String) -> ReportError {
    for c in ["chart.points", "chart.not_number", "chart.many", "chart.masked", "chart.negative", "report.chart_type", "report.unknown_column"] {
        if let Some(m) = e.strip_prefix(c).and_then(|r| r.strip_prefix(": ")) {
            return ReportError { code: c, message: m.to_string() };
        }
    }
    ReportError { code: "report.run", message: e }
}

fn qerr(e: query::QueryError) -> ReportError {
    ReportError { code: "report.query", message: format!("{}: {}", e.code, e.message) }
}

/// The data of a report: its tree and the saved query it came from.
fn tree_of(r: &Report, saved: Option<&SavedQuery>) -> Result<Json, ReportError> {
    match (&r.data, saved) {
        (Data::Tree(t), _) => Ok(t.clone()),
        (Data::Query(_), Some(s)) => s.to_tree().map_err(qerr),
        (Data::Query(n), None) => err("report.unknown_query", format!("the report reads the saved query {:?} and it was not given", n)),
    }
}

/// Runs a report.  `saved` is the saved query a `data.query` names; `params` are typed (see `params::typed`).
pub fn run(env: &RunEnv, r: &Report, saved: Option<&SavedQuery>, params: &Params, opts: &RunOpts) -> Result<Doc, ReportError> {
    let mut tree = tree_of(r, saved)?;
    let mut bound: Bound = bind(env.st, env.host, params, &tree).map_err(qerr)?;
    if !matches!(bound.verb, query::Verb::List) {
        return err("report.query_verb", "a report is over a LIST or SORT query");
    }
    // the currency fields of the money columns, when the query does not return them: read beside the query's columns, as the caller
    // (a column the caller may not read is masked and gives the plain number)
    let extra = missing_currency_fields(r, &bound);
    if !extra.is_empty() {
        if let Json::Obj(members) = &mut tree {
            if let Some((_, Json::Arr(cols))) = members.iter_mut().find(|(k, _)| k == "columns") {
                for path in &extra {
                    cols.push(Json::Obj(vec![("expr".into(), Json::Obj(vec![("path".into(), Json::Arr(path.iter().map(|s| Json::Str(s.clone())).collect()))]))]));
                }
                bound = bind(env.st, env.host, params, &tree).map_err(qerr)?;
            }
        }
    }
    link_currency_columns(&mut bound.cols);
    let loc = run_locale(r, opts);
    let loc = &loc;
    let pnames: Vec<String> = params.keys().cloned().collect();
    if let Some((at, code, m)) = add_computed(&mut bound, r, &pnames).into_iter().next() {
        return err(code, format!("{}: {}", at_text(&at), m));
    }
    let out = env.engine.run(env.rd, env.st, env.host, env.owner, Input::Tree(&tree), params, &mut RunCtx::default()).map_err(qerr)?;
    let rs = out.result;
    let nq = bound.cols.iter().filter(|c| !c.computed).count();
    if rs.columns.len() != nq {
        return err("report.query", format!("the query returned {} columns and the report expected {}", rs.columns.len(), nq));
    }
    if rs.rows.len() > opts.max_rows {
        return err("report.too_large", format!("the data has {} records and a report is limited to {}: narrow the query", rs.rows.len(), opts.max_rows));
    }
    let mut notes: Vec<String> = Vec::new();
    for w in &rs.warnings {
        notes.push(w.clone());
    }
    if rs.limited {
        notes.push("the query's LIMIT cut the data: totals cover only the records shown".into());
    }
    let today = opts.today.clone().unwrap_or_else(|| catalog::value::iso_date(catalog::value::now_secs().div_euclid(86400)));
    // formulas, read once
    let mut formulas: HashMap<String, Expr> = HashMap::new();
    for (_, e) in r.elements() {
        if let Kind::Formula(f) = &e.kind {
            if !formulas.contains_key(f) {
                formulas.insert(f.clone(), expr::parse(f).map_err(|m| ReportError { code: "report.formula", message: format!("{}: {}", at_text(&e.at), m) })?);
            }
        }
    }
    let running = RefCell::new(HashMap::new());
    let mut table = Table { cols: bound.cols, rows: rs.rows };
    // computed columns: worked out row by row
    let base_cols = nq;
    for (k, c) in r.computed.iter().enumerate() {
        let e = expr::parse(&c.expr).map_err(|m| ReportError { code: "report.formula", message: m })?;
        let mut one: HashMap<String, Expr> = HashMap::new();
        one.insert(c.expr.clone(), e.clone());
        let ci = base_cols + k;
        let mut vals: Vec<Cell> = Vec::with_capacity(table.rows.len());
        for ri in 0..table.rows.len() {
            let ev = Ev { t: &table, params, title: &r.title, today: &today, rows: &[], cur: Some(ri), line: None, formulas: &one, running: &running, sep: ", ", raw: false, loc };
            let masked = {
                let (mut ns, mut ps) = (Vec::new(), Vec::new());
                e.uses(&mut ns, &mut ps);
                ns.iter().filter_map(|n| table.col(n)).any(|i| table.cols[i].masked)
            };
            if masked {
                vals.push(Cell::Text("***".into()));
                continue;
            }
            let v = expr::eval(&e, &ev).map_err(|m| ReportError { code: "report.formula", message: m })?;
            let show = |d: &Option<Decimal>| match d {
                None => Cell::Null,
                Some(d) => Cell::Text(match c.decimals {
                    Some(p) => fmt::fixed(d, p as usize),
                    None => dtext(d),
                }),
            };
            vals.push(match v {
                V::S(d) => show(&d),
                V::L(l) => Cell::List(l.iter().map(show).collect()),
            });
        }
        let _ = ci;
        for (row, v) in table.rows.iter_mut().zip(vals) {
            row.push(v);
        }
    }
    let masked: Vec<String> = table.cols.iter().filter(|c| c.masked).map(|c| c.name.clone()).collect();
    if !masked.is_empty() {
        notes.push(format!("masked for you, shown as ***: {}", masked.join(", ")));
    }
    // break order
    let mut levels: Vec<usize> = Vec::new();
    for b in &r.breaks {
        levels.push(table.col(&b.field).ok_or_else(|| ReportError { code: "report.unknown_column", message: format!("the data has no column {}", b.field) })?);
    }
    let n = table.rows.len();
    let keys_of: Vec<Vec<Key>> = (0..n)
        .map(|ri| levels.iter().zip(&r.breaks).map(|(ci, b)| key_of(&flat(&table.rows[ri][*ci]).first().cloned().unwrap_or_default(), table.cols[*ci].family, b.natural || table.cols[*ci].natural)).collect())
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    if !levels.is_empty() {
        order.sort_by(|a, b| keys_of[*a].cmp(&keys_of[*b]));
    }
    let texts: Vec<Vec<String>> = order.iter().map(|ri| levels.iter().map(|ci| flat(&table.rows[*ri][*ci]).first().cloned().unwrap_or_default()).collect()).collect();
    let bl = r.breaks.len();
    let mut body: Vec<Block> = Vec::new();
    let all: &[usize] = &order;
    macro_rules! ev {
        ($rows:expr, $cur:expr) => {
            Ev { t: &table, params, title: &r.title, today: &today, rows: $rows, cur: $cur, line: None, formulas: &formulas, running: &running, sep: ", ", raw: false, loc }
        };
    }
    let fail = |code: &'static str, at: &At, m: String| ReportError { code, message: format!("{}: {}", at_text(at), m) };
    let band_err = coded;
    // report header
    {
        let rows = ev!(all, all.first().copied()).band(&r.report_header).map_err(band_err)?;
        if !rows.is_empty() {
            body.push(Block { kind: BlockKind::ReportHeader, depth: 0, new_page: false, rows });
        }
    }
    let mut start: Vec<usize> = vec![0; bl];
    let group_end = |pos: usize, k: usize| -> usize {
        let mut e = pos + 1;
        while e < n && texts[e][..=k] == texts[pos][..=k] {
            e += 1;
        }
        e
    };
    let nested_block = |body: &mut Vec<Block>, ri: usize| -> Result<(), ReportError> {
        for nb in &r.nested {
            let one = [ri];
            let e = ev!(&one, Some(ri));
            let h = e.band(&nb.header).map_err(band_err)?;
            if !h.is_empty() {
                body.push(Block { kind: BlockKind::NestedHeader, depth: bl + 1, new_page: false, rows: h });
            }
            let lines = table.cols.iter().enumerate().filter(|(_, c)| c.many && c.group.as_deref() == Some(nb.group.as_str())).map(|(ci, _)| lines_of(&table.rows[ri][ci])).max().unwrap_or(0);
            let mut drows: Vec<Row> = Vec::new();
            for li in 0..lines {
                let e = Ev { line: Some((li, nb.group.as_str())), ..ev!(&one, Some(ri)) };
                drows.extend(e.band(&nb.detail).map_err(band_err)?);
            }
            if !drows.is_empty() {
                body.push(Block { kind: BlockKind::NestedDetail, depth: bl + 1, new_page: false, rows: drows });
            }
            let f = e.band(&nb.footer).map_err(band_err)?;
            if !f.is_empty() {
                body.push(Block { kind: BlockKind::NestedFooter, depth: bl + 1, new_page: false, rows: f });
            }
        }
        Ok(())
    };
    for pos in 0..n {
        let lv = if pos == 0 { 0 } else { (0..bl).find(|k| texts[pos][*k] != texts[pos - 1][*k]).unwrap_or(bl) };
        if pos > 0 {
            for k in (lv..bl).rev() {
                let rows = &order[start[k]..pos];
                let b = ev!(rows, rows.last().copied()).band(&r.breaks[k].footer).map_err(band_err)?;
                if !b.is_empty() {
                    body.push(Block { kind: BlockKind::GroupFooter, depth: k, new_page: false, rows: b });
                }
            }
        }
        for k in lv..bl {
            start[k] = pos;
            let rows = &order[pos..group_end(pos, k)];
            let b = ev!(rows, rows.first().copied()).band(&r.breaks[k].header).map_err(band_err)?;
            if !b.is_empty() || r.breaks[k].new_page {
                body.push(Block { kind: BlockKind::GroupHeader, depth: k, new_page: r.breaks[k].new_page, rows: b });
            }
        }
        let ri = order[pos];
        let one = [ri];
        let d = ev!(&one, Some(ri)).band(&r.detail).map_err(band_err)?;
        if !d.is_empty() {
            body.push(Block { kind: BlockKind::Detail, depth: bl, new_page: false, rows: d });
        }
        nested_block(&mut body, ri)?;
    }
    if n > 0 {
        for k in (0..bl).rev() {
            let rows = &order[start[k]..n];
            let b = ev!(rows, rows.last().copied()).band(&r.breaks[k].footer).map_err(band_err)?;
            if !b.is_empty() {
                body.push(Block { kind: BlockKind::GroupFooter, depth: k, new_page: false, rows: b });
            }
        }
    }
    {
        let rows = ev!(all, all.last().copied()).band(&r.report_footer).map_err(band_err)?;
        if !rows.is_empty() {
            body.push(Block { kind: BlockKind::ReportFooter, depth: 0, new_page: false, rows });
        }
    }
    let page_header = ev!(all, None).band(&r.page_header).map_err(band_err)?;
    let page_footer = ev!(all, None).band(&r.page_footer).map_err(band_err)?;
    // the plain table, for CSV
    let table_out = csv_table(&table, r, &order, params, &today, &formulas, loc).map_err(|m| fail("report.run", &Vec::new(), m))?;
    Ok(Doc { title: r.title.clone(), page: r.page.clone(), page_header, page_footer, body, table: table_out, notes, records: n })
}

fn data_elements(band: &[Element]) -> Vec<&Element> {
    let mut v: Vec<&Element> = band.iter().filter(|e| matches!(e.kind, Kind::Field(_) | Kind::Formula(_) | Kind::Aggregate { .. })).collect();
    v.sort_by_key(|e| e.row);
    v
}

fn label_of(e: &Element, t: &Table) -> String {
    if let Some(l) = &e.label {
        return l.clone();
    }
    match &e.kind {
        Kind::Field(n) => t.col(n).map(|ci| t.cols[ci].heading.clone()).unwrap_or_else(|| n.clone()),
        Kind::Formula(f) => f.clone(),
        Kind::Aggregate { func, field } => format!("{}({})", func.name(), field.clone().unwrap_or_default()),
        _ => String::new(),
    }
}

/// The detail (and the first nested detail) as a plain table: one row per record, or per line of a group
/// when the report has a nested band.  No breaks, totals or headings: a table is data.
fn csv_table(t: &Table, r: &Report, order: &[usize], params: &Params, today: &str, formulas: &HashMap<String, Expr>, loc: &bf::Locale) -> Result<Grid, String> {
    let det = data_elements(&r.detail);
    let nested = r.nested.first();
    let nel = nested.map(|n| data_elements(&n.detail)).unwrap_or_default();
    let mut header: Vec<String> = det.iter().map(|e| label_of(e, t)).collect();
    header.extend(nel.iter().map(|e| label_of(e, t)));
    let running = RefCell::new(HashMap::new());
    let mut rows = Vec::new();
    for &ri in order {
        let one = [ri];
        let base = Ev { t, params, title: &r.title, today, rows: &one, cur: Some(ri), line: None, formulas, running: &running, sep: "; ", raw: true, loc };
        let mut left: Vec<String> = Vec::new();
        for e in &det {
            left.push(base.data_text(e)?.unwrap_or_default());
        }
        match nested {
            None => rows.push(left),
            Some(nb) => {
                let lines = t.cols.iter().enumerate().filter(|(_, c)| c.many && c.group.as_deref() == Some(nb.group.as_str())).map(|(ci, _)| lines_of(&t.rows[ri][ci])).max().unwrap_or(0);
                if lines == 0 {
                    let mut row = left.clone();
                    row.extend(nel.iter().map(|_| String::new()));
                    rows.push(row);
                }
                for li in 0..lines {
                    let ev = Ev { line: Some((li, nb.group.as_str())), ..Ev { t, params, title: &r.title, today, rows: &one, cur: Some(ri), line: None, formulas, running: &running, sep: "; ", raw: true, loc } };
                    let mut row = left.clone();
                    for e in &nel {
                        row.push(ev.data_text(e)?.unwrap_or_default());
                    }
                    rows.push(row);
                }
            }
        }
    }
    Ok(Grid { header, rows })
}
