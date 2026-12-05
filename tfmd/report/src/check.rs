// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What deploying a report checks beyond the shape of its file: that its data is a query that resolves (a
//! saved query of the project, or a tree), that every column, break, aggregate, formula, parameter and
//! format it names exists and fits, and that nested bands name a group the query returns.  Each problem names
//! where it is (`detail[2].field`), says what is wrong and, where there is one, what to write instead.
//! The checks resolve the query exactly as a run does (`bind`), with no data and no rights narrower than the
//! author's - what a particular reader may see is decided when the report runs.

use crate::bind::{bind, Bound, Col};
use crate::chart;
use crate::expr;
use crate::fmt::{self, Family, Spec};
use crate::interp::{self, Part, Ref};
use crate::model::{at_text, At, ChartDef, Data, Element, Func, Kind, Report, SavedQuery};
use crate::params;
use catalog::State;
use query::error::nearest;
use query::{OpenHost, Params, Verb};

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub code: &'static str,
    pub at: At,
    pub message: String,
    pub fix: Option<String>,
    pub warning: bool,
}

impl Problem {
    fn err(code: &'static str, at: &[String], message: String) -> Problem {
        Problem { code, at: at.to_vec(), message, fix: None, warning: false }
    }
    fn fix(mut self, f: String) -> Problem {
        self.fix = Some(f);
        self
    }
    fn warn(mut self) -> Problem {
        self.warning = true;
        self
    }
    /// `code at where: message` for a terminal.
    pub fn text(&self) -> String {
        format!("{} at {}: {}", self.code, if self.at.is_empty() { "the report".to_string() } else { at_text(&self.at) }, self.message)
    }
}

pub struct CheckEnv<'a> {
    pub st: &'a State,
    /// A saved query of the project, by name.
    pub saved: &'a dyn Fn(&str) -> Option<SavedQuery>,
    /// The names of the project's saved queries, to suggest one.
    pub saved_names: &'a [String],
}

fn p(base: &[String], more: &[&str]) -> At {
    let mut v = base.to_vec();
    v.extend(more.iter().map(|s| s.to_string()));
    v
}

/// The key of an element a format problem points at: `format`, or the first option when only options are given.
fn format_key(e: &Element) -> &'static str {
    let o = &e.opts;
    if e.format.is_some() {
        "format"
    } else if o.decimals.is_some() {
        "decimals"
    } else if o.thousands.is_some() {
        "thousands"
    } else if o.negative.is_some() {
        "negative"
    } else if o.currency.is_some() {
        "currency"
    } else if o.fill.is_some() {
        "fill"
    } else {
        "chars"
    }
}

fn suggest(word: &str, names: &[String]) -> Option<String> {
    nearest(word, names).into_iter().next()
}

/// Adds the report's computed columns to the columns the query returns.  The problems are (where, code, message).
pub fn add_computed(b: &mut Bound, r: &Report, params: &[String]) -> Vec<(At, &'static str, String)> {
    let mut bad: Vec<(At, &'static str, String)> = Vec::new();
    for (i, c) in r.computed.iter().enumerate() {
        let at = p(&c.at, &[]);
        if b.col(&c.name).is_some() {
            bad.push((p(&at, &["name"]), "report.duplicate_name", format!("{} is the name of a column already (of the query or of an earlier computed column)", c.name)));
        }
        let mut many = false;
        let mut groups: Vec<Option<String>> = Vec::new();
        let mut masked = false;
        match expr::parse(&c.expr) {
            Err(m) => bad.push((p(&at, &["expr"]), "report.formula", format!("computed[{}] {}: {}", i, c.name, m))),
            Ok(e) => {
                let (mut names, mut ps) = (Vec::new(), Vec::new());
                e.uses(&mut names, &mut ps);
                for n in names {
                    match b.col(&n) {
                        None => {
                            let mut m = format!("{} is not a column of the data", n);
                            if let Some(s) = suggest(&n, &b.names()) {
                                m.push_str(&format!(" (did you mean {}?)", s));
                            }
                            bad.push((p(&at, &["expr"]), "report.unknown_column", m));
                        }
                        Some(ci) => {
                            let col = &b.cols[ci];
                            if col.family != Family::Number {
                                bad.push((p(&at, &["expr"]), "report.formula", format!("{} is {} and a formula works on numbers", col.name, col.ty)));
                            }
                            masked |= col.masked;
                            if col.many {
                                many = true;
                                if !groups.contains(&col.group) {
                                    groups.push(col.group.clone());
                                }
                            }
                        }
                    }
                }
                for q in ps {
                    if !params.contains(&q) {
                        bad.push((p(&at, &["expr"]), "report.unknown_param", format!(":{} is not a parameter of the report or its query", q)));
                    }
                }
            }
        }
        if groups.len() > 1 {
            bad.push((p(&at, &["expr"]), "report.formula_groups", format!("{} mixes columns of different groups ({}): a computed column works on one group's lines", c.name, groups.iter().map(|g| g.clone().unwrap_or_else(|| "no group".into())).collect::<Vec<_>>().join(", "))));
        }
        let ty = match c.decimals {
            Some(d) => format!("number({})", d),
            None => "number".into(),
        };
        b.cols.push(Col { name: c.name.clone(), heading: c.name.clone(), family: Family::Number, scale: c.decimals, ty, many, group: if groups.len() == 1 { groups[0].clone() } else { None }, masked, computed: true, natural: false, field: None, currency: None, currency_field: None, cur_col: None });
    }
    bad
}

/// Where an element is evaluated.
#[derive(Clone, PartialEq)]
enum Scope {
    Page,
    Report,
    Group,
    Detail,
    Nested(String),
}

struct Ck<'a> {
    b: &'a Bound,
    params: &'a [String],
    out: Vec<Problem>,
    /// The band being checked (`report_footer`, `break_footer` ...).
    band: String,
    /// The locale formats are trial-formatted in: the definition's own, else `en-US` (R6).
    loc: basic_vm::format::Locale,
}

impl Ck<'_> {
    fn col(&mut self, at: &[String], name: &str, scope: &Scope) -> Option<usize> {
        match self.b.col(name) {
            Some(i) => {
                let c = &self.b.cols[i];
                if let Scope::Nested(g) = scope {
                    if c.many && c.group.as_deref() != Some(g.as_str()) {
                        self.out.push(Problem::err(
                            "report.nested_column",
                            at,
                            format!("{} holds several values per record{}, so it does not belong in the lines of group {}", c.name, c.group.as_ref().map(|x| format!(" (group {})", x)).unwrap_or_default(), g),
                        ));
                    }
                }
                Some(i)
            }
            None => {
                let mut pr = Problem::err("report.unknown_column", at, format!("the data has no column {}", name));
                if let Some(s) = suggest(name, &self.b.names()) {
                    pr = pr.fix(format!("did you mean {}?", s));
                } else {
                    pr = pr.fix(format!("the columns are: {}", self.b.names().join(", ")));
                }
                self.out.push(pr);
                None
            }
        }
    }

    /// An element's `currency_field` (R4) names a text column of the data.
    fn currency_field(&mut self, e: &Element) {
        let Some(n) = &e.opts.currency_field else { return };
        let at = p(&e.at, &["currency_field"]);
        // a column of the data, or a field of the file (the run reads it beside the query's own columns)
        if self.b.col(n).is_none() {
            if let Some((fname, ty, _)) = self.b.file_fields.iter().find(|(f, _, _)| f.eq_ignore_ascii_case(n)) {
                if ty != "text" {
                    self.out.push(Problem::err("report.format", &at, format!("{} is {}: a currency field is a text field holding an ISO 4217 code", fname, ty)));
                }
                return;
            }
        }
        match self.b.col(n) {
            None => {
                let mut pr = Problem::err("report.unknown_column", &at, format!("the data has no column {} to hold the currency", n));
                if let Some(s) = suggest(n, &self.b.names()) {
                    pr = pr.fix(format!("did you mean {}?", s));
                }
                self.out.push(pr);
            }
            Some(i) => {
                let c = &self.b.cols[i];
                if c.family != Family::Text || c.ty == "binary" {
                    self.out.push(Problem::err("report.format", &at, format!("{} is {}: a currency field is a text column holding an ISO 4217 code", c.name, c.ty)));
                }
            }
        }
    }

    fn format(&mut self, at: &[String], spec: &Spec, fam: Family) {
        if let Err(r) = fmt::check_spec_in(spec, fam, &self.loc) {
            let mut pr = Problem::err(r.code, at, r.message);
            if let Some(f) = r.fix {
                pr = pr.fix(f);
            }
            self.out.push(pr);
        } else if let Some(n) = spec.name.as_deref() {
            // T3: a pattern that holds `am` outside double quotes meant text and a month before `am` was a token
            if !matches!(fam, Family::Text | Family::Boolean) && !basic_vm::format::is_known_format(n) && basic_vm::format::user_tokens(n).iter().any(|t| matches!(t, basic_vm::format::Tk::AmPm)) {
                self.out.push(
                    Problem::err("pattern.am", at, format!("{:?} holds am, which writes the AM or PM marker now (and makes hh and h a 12-hour clock); to write the letters as text put them in double quotes, \"am\"", n))
                        .fix("write \"am\" in double quotes to keep the letters as text".to_string())
                        .warn(),
                );
            }
        }
    }

    /// A format written after the `|` of a `{...}` in a text.
    fn pipe(&mut self, at: &[String], text: &str, fam: Family) {
        match Spec::from_pipe(text) {
            Ok(spec) => self.format(at, &spec, fam),
            Err(m) => self.out.push(Problem::err("report.format", at, m)),
        }
    }

    fn aggregate(&mut self, at: &[String], func: Func, field: Option<&str>, scope: &Scope, format: Option<&Spec>, fmt_at: &[String]) {
        if func == Func::Running && !matches!(scope, Scope::Detail | Scope::Nested(_)) {
            self.out.push(Problem::err("report.running_scope", at, "a running total runs down the rows: use it in the detail or a nested band".into()));
        }
        let Some(f) = field else {
            if func != Func::Count {
                self.out.push(Problem::err("report.aggregate_field", at, format!("{} needs a field (only count may be left without one)", func.name())));
            }
            if let Some(fm) = format {
                self.format(fmt_at, fm, Family::Number);
            }
            return;
        };        let Some(i) = self.col(at, f, scope) else { return };
        let c = self.b.cols[i].clone();
        if func.numeric() && c.family != Family::Number {
            self.out.push(Problem::err("report.aggregate_text", at, format!("{} over {} ({}): it needs a number column", func.name(), c.name, c.ty)).fix("use count, min or max, or a number column".into()));
        }
        if let Some(fm) = format {
            let fam = if matches!(func, Func::Min | Func::Max) { c.family } else { Family::Number };
            self.format(fmt_at, fm, fam);
        }
    }

    fn element(&mut self, e: &Element, scope: &Scope) {
        if matches!(e.kind, Kind::Field(_) | Kind::Formula(_) | Kind::Aggregate { .. }) {
            self.currency_field(e);
        }
        let page_col = |s: &mut Ck, at: &[String]| s.out.push(Problem::err("report.page_band_column", at, "the page header and footer have no row of data: use text with {page}, {pages}, {title}, {today}, {:param}, or an aggregate".into()));
        match &e.kind {
            Kind::Text(t) => {
                if let Some(f) = &e.format {
                    self.out.push(Problem::err("report.format", &p(&e.at, &["format"]), format!("a text element has no format ({:?}): write the format inside the braces, {{COLUMN|{}}}", f, f)));
                } else if e.opts.any() {
                    self.out.push(Problem::err("report.format", &p(&e.at, &["decimals"]), "a text element has no format options: write them inside the braces, {COLUMN|number decimals=2}".to_string()));
                }
                self.parts(&p(&e.at, &["text"]), t, scope, false);
            }
            Kind::Page(t) => {
                if *scope != Scope::Page {
                    self.out.push(Problem::err("report.page_outside", &p(&e.at, &["page"]), "page numbers belong to the page header and the page footer".into()));
                }
                if let Some(t) = t {
                    self.parts(&p(&e.at, &["page"]), t, scope, true);
                }
            }
            Kind::Field(n) => {
                if *scope == Scope::Page {
                    page_col(self, &p(&e.at, &["field"]));
                    return;
                }
                if let Some(i) = self.col(&p(&e.at, &["field"]), n, scope) {
                    if let Some(spec) = Spec::of_element(e) {
                        let fam = self.b.cols[i].family;
                        self.format(&p(&e.at, &[format_key(e)]), &spec, fam);
                    }
                }
            }
            Kind::Formula(src) => {
                if *scope == Scope::Page {
                    page_col(self, &p(&e.at, &["formula"]));
                    return;
                }
                let at = p(&e.at, &["formula"]);
                match expr::parse(src) {
                    Err(m) => self.out.push(Problem::err("report.formula", &at, m)),
                    Ok(x) => {
                        let (mut names, mut ps) = (Vec::new(), Vec::new());
                        x.uses(&mut names, &mut ps);
                        for n in names {
                            if let Some(i) = self.col(&at, &n, scope) {
                                let c = &self.b.cols[i];
                                if c.family != Family::Number {
                                    let m = format!("{} is {} and a formula works on numbers", c.name, c.ty);
                                    self.out.push(Problem::err("report.formula", &at, m));
                                }
                            }
                        }
                        for q in ps {
                            if !self.params.contains(&q) {
                                self.out.push(Problem::err("report.unknown_param", &at, format!(":{} is not a parameter of the report or its query", q)));
                            }
                        }
                    }
                }
                if let Some(spec) = Spec::of_element(e) {
                    self.format(&p(&e.at, &[format_key(e)]), &spec, Family::Number);
                }
            }
            Kind::Aggregate { func, field } => {
                let at = p(&e.at, &["aggregate"]);
                let spec = Spec::of_element(e);
                self.aggregate(&at, *func, field.as_deref(), scope, spec.as_ref(), &p(&e.at, &[format_key(e)]));
            }
            Kind::Line => {}
            Kind::Chart(d) => self.chart(e, d, scope),
        }
    }

    /// A chart element: its band, its type and its columns.  The same codes as a dashboard's chart (`chart.not_number`, `chart.many`).
    fn chart(&mut self, e: &Element, d: &ChartDef, _scope: &Scope) {
        if !matches!(self.band.as_str(), "report_footer" | "break_footer") {
            self.out.push(Problem::err("report.chart_band", &p(&e.at, &["chart"]), format!("a chart is drawn from the rows of a band (the whole report, or a break group): put it in the report footer or a break footer, not in the {}", self.band.replace('_', " "))));
        }
        if !chart::TYPES.contains(&d.chart.as_str()) {
            self.out.push(Problem::err("report.chart_type", &p(&e.at, &["chart"]), format!("{:?} is not a chart type in a report: the types are {}", d.chart, chart::TYPES.join(", "))));
        }
        if d.y.is_empty() {
            self.out.push(Problem::err("report.chart_y", &p(&e.at, &["y"]), "a chart needs at least one y column".into()));
        }
        if d.chart == "pie" && d.y.len() > 1 {
            self.out.push(Problem::err("report.chart_y", &p(&e.at, &["y"]), "a pie chart draws the first y column only".into()).warn());
        }
        let many = |s: &mut Ck, i: usize, at: At| {
            let c = &s.b.cols[i];
            if c.many {
                s.out.push(Problem::err("chart.many", &at, format!("{} holds several values per record: a chart draws one value for each row", c.name)));
            }
        };
        let xat = p(&e.at, &["x"]);
        if let Some(i) = self.col(&xat, &d.x, &Scope::Group) {
            many(self, i, xat.clone());
            let c = &self.b.cols[i];
            if d.chart == "scatter" && !c.many && !matches!(c.family, Family::Number | Family::Date | Family::DateTime) {
                self.out.push(Problem::err("chart.not_number", &xat, format!("{} is {}: the x of a scatter chart is a number or a date", c.name, c.ty)));
            }
        }
        for (k, n) in d.y.iter().enumerate() {
            let at = p(&e.at, &["y", &k.to_string()]);
            if let Some(i) = self.col(&at, n, &Scope::Group) {
                many(self, i, at.clone());
                let c = &self.b.cols[i];
                if !c.many && c.family != Family::Number {
                    self.out.push(Problem::err("chart.not_number", &at, format!("{} is {}: a chart draws numbers", c.name, c.ty)));
                }
            }
        }
        if let Some(n) = &d.series_by {
            let at = p(&e.at, &["series_by"]);
            if let Some(i) = self.col(&at, n, &Scope::Group) {
                many(self, i, at);
            }
        }
    }

    /// An interpolated text; `page_only` is a page element's text (no columns).
    fn parts(&mut self, at: &[String], t: &str, scope: &Scope, page_only: bool) {
        let parts = match interp::parse(t) {
            Ok(x) => x,
            Err(m) => {
                self.out.push(Problem::err("report.interpolation", at, m));
                return;
            }
        };
        for part in parts {
            let Part::Ref { r, format } = part else { continue };
            match &r {
                Ref::Page | Ref::Pages => {
                    if *scope != Scope::Page {
                        self.out.push(Problem::err("report.page_outside", at, "{page} and {pages} belong to the page header and the page footer".into()));
                    }
                }
                Ref::Title | Ref::Today | Ref::Count => {}
                Ref::Param(n) => {
                    if !self.params.contains(n) {
                        let mut pr = Problem::err("report.unknown_param", at, format!("{{:{}}} is not a parameter of the report or its query", n));
                        if let Some(s) = suggest(n, &self.params.to_vec()) {
                            pr = pr.fix(format!("did you mean :{}?", s));
                        }
                        self.out.push(pr);
                    }
                }
                Ref::Agg(f, c) => match format.as_deref().map(Spec::from_pipe) {
                    None => self.aggregate(at, *f, Some(c), scope, None, at),
                    Some(Ok(spec)) => self.aggregate(at, *f, Some(c), scope, Some(&spec), at),
                    Some(Err(m)) => {
                        self.out.push(Problem::err("report.format", at, m));
                        self.aggregate(at, *f, Some(c), scope, None, at);
                    }
                },
                Ref::Col(c) => {
                    if page_only || *scope == Scope::Page {
                        self.out.push(Problem::err("report.page_band_column", at, format!("{{{}}}: the page header and footer have no row of data", c)));
                        continue;
                    }
                    if let Some(i) = self.col(at, c, scope) {
                        if let Some(f) = &format {
                            let fam = self.b.cols[i].family;
                            self.pipe(at, f, fam);
                        }
                    }
                }
            }
            if let (Some(f), Ref::Param(_) | Ref::Title | Ref::Today | Ref::Page | Ref::Pages | Ref::Count) = (&format, &r) {
                if !matches!(r, Ref::Count) {
                    self.out.push(Problem::err("report.format", at, format!("{:?}: a format applies to a column or an aggregate", f)));
                }
            }
        }
    }

    fn band(&mut self, name: &str, elems: &[Element], scope: Scope) {
        self.band = name.to_string();
        for e in elems {
            self.element(e, &scope);
        }
        let mut rows: Vec<u32> = elems.iter().map(|e| e.row).collect();
        rows.sort_unstable();
        rows.dedup();
        for r in rows {
            let total: u32 = elems.iter().filter(|e| e.row == r).filter_map(|e| e.width).sum();
            if total > 100 {
                let at = elems.iter().find(|e| e.row == r).map(|e| p(&e.at, &["width"])).unwrap_or_default();
                self.out.push(Problem::err("report.width", &at, format!("the widths of row {} add up to {} percent, more than a whole line", r, total)));
            }
        }
    }
}

/// Checks a report against the catalog and the project.
pub fn check(r: &Report, env: &CheckEnv) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    let mut saved: Option<SavedQuery> = None;
    let tree = match &r.data {
        Data::Query(n) => match (env.saved)(n) {
            None => {
                let mut pr = Problem::err("report.unknown_query", &["data".into(), "query".into()], format!("the project has no saved query {:?}", n));
                if let Some(s) = suggest(n, env.saved_names) {
                    pr = pr.fix(format!("did you mean {:?}?", s));
                }
                return vec![pr];
            }
            Some(sq) => match sq.to_tree() {
                Ok(t) => {
                    saved = Some(sq);
                    t
                }
                Err(e) => return vec![Problem::err("report.query_invalid", &["data".into(), "query".into()], format!("the saved query {:?} does not resolve: {}: {}", n, e.code, e.message))],
            },
        },
        Data::Tree(t) => t.clone(),
    };
    // parameters
    let decls = params::declared(r, saved.as_ref());
    for (i, d) in r.params.iter().enumerate() {
        let at = vec!["params".to_string(), i.to_string()];
        if r.params[..i].iter().any(|q| q.name == d.name) {
            out.push(Problem::err("report.duplicate_param", &p(&at, &["name"]), format!("the parameter {} is declared twice", d.name)));
        }
        if let Some(def) = &d.default {
            if let Err(m) = params::typed_value(&d.name, &d.ty, &params::text_of(def)) {
                out.push(Problem::err("report.param_default", &p(&at, &["default"]), format!("the default does not fit the type {}: {}", d.ty, m)));
            }
        }
    }
    let mut qp = Params::new();
    for d in &decls {
        qp.insert(d.name.clone(), params::placeholder(&d.ty));
    }
    let tp = if matches!(r.data, Data::Tree(_)) { "tree" } else { "query" };
    let mut bound = match bind(env.st, &OpenHost, &qp, &tree) {
        Ok(b) => b,
        Err(e) => {
            let mut pr = Problem::err("report.query_invalid", &["data".into(), tp.into()], format!("the data's query does not resolve: {}: {}", e.code, e.message));
            if let Some(s) = e.suggestions.first() {
                pr = pr.fix(format!("did you mean {}?", s));
            }
            out.push(pr);
            return out;
        }
    };
    if !matches!(bound.verb, Verb::List) {
        out.push(Problem::err("report.query_verb", &["data".into(), tp.into()], "a report is over a LIST or SORT query (one row per record): totals, counts and averages are the report's own aggregates".into()));
        return out;
    }
    let names: Vec<String> = decls.iter().map(|d| d.name.clone()).collect();
    for (at, code, message) in add_computed(&mut bound, r, &names) {
        out.push(Problem::err(code, &at, message));
    }
    // unused own parameters
    let query_text = match (&saved, &r.data) {
        (Some(s), _) => format!("{} {}", s.sentence.clone().unwrap_or_default(), s.tree.as_ref().map(|t| t.to_text()).unwrap_or_default()),
        (_, Data::Tree(t)) => t.to_text(),
        _ => String::new(),
    };
    let mut used_text = String::new();
    for (_, e) in r.elements() {
        match &e.kind {
            Kind::Text(t) | Kind::Formula(t) => used_text.push_str(t),
            Kind::Page(Some(t)) => used_text.push_str(t),
            _ => {}
        }
    }
    for c in &r.computed {
        used_text.push_str(&c.expr);
    }
    for (i, d) in r.params.iter().enumerate() {
        let used = query_text.contains(&format!(":{}", d.name)) || query_text.contains(&format!("\"param\":\"{}\"", d.name)) || used_text.contains(&format!(":{}", d.name));
        if !used {
            out.push(Problem::err("report.param_unused", &["params".into(), i.to_string()], format!("the parameter {} is declared but neither the query nor the report uses it", d.name)).warn());
        }
    }
    // the locale of the definition (R2): a tag that has no table is refused, naming the nearest tags
    let en = basic_vm::format::locale("en-US").unwrap_or_else(basic_vm::format::default_locale);
    let loc = match &r.locale {
        Some(t) => match basic_vm::format::locale(t) {
            Some(l) => l,
            None => {
                let near = locales::nearest(t);
                let shown: String = t.chars().take(40).collect();
                let mut pr = Problem::err("report.locale", &["locale".into()], format!("{:?} is not a locale WebMV has a table for (a BCP 47 tag such as en-US or de-CH)", shown));
                if !near.is_empty() {
                    pr = pr.fix(format!("the nearest are: {}", near.join(", ")));
                }
                out.push(pr);
                en
            }
        },
        None => en,
    };
    let mut ck = Ck { b: &bound, params: &names, out: Vec::new(), band: String::new(), loc };
    ck.band("page_header", &r.page_header, Scope::Page);
    ck.band("report_header", &r.report_header, Scope::Report);
    ck.band("detail", &r.detail, Scope::Detail);
    ck.band("report_footer", &r.report_footer, Scope::Report);
    ck.band("page_footer", &r.page_footer, Scope::Page);
    for (i, br) in r.breaks.iter().enumerate() {
        if let Some(ci) = ck.col(&p(&br.at, &["field"]), &br.field, &Scope::Group) {
            let c = &bound.cols[ci];
            if c.many {
                ck.out.push(Problem::err("report.break_many", &p(&br.at, &["field"]), format!("{} holds several values per record, so a record has no one value to break on", c.name)).fix("break on a single-valued column".into()));
            }
            if br.natural && (c.family != Family::Text || c.ty == "binary") {
                ck.out.push(
                    Problem::err(
                        "report.natural_not_text",
                        &p(&br.at, &["natural"]),
                        format!("{} is {}: natural order (digit runs by value) is for a text column; a number column already breaks by value", c.name, c.ty),
                    )
                    .fix(format!("remove natural from the break on {}", c.name)),
                );
            }
            if r.breaks[..i].iter().any(|o| bound.col(&o.field) == Some(ci)) {
                ck.out.push(Problem::err("report.break_duplicate", &p(&br.at, &["field"]), format!("{} is a break level already", c.name)));
            }
        }
        ck.band("break_header", &br.header, Scope::Group);
        ck.band("break_footer", &br.footer, Scope::Group);
    }
    for (i, n) in r.nested.iter().enumerate() {
        let at = p(&n.at, &["group"]);
        let in_query = bound.cols.iter().any(|c| c.many && c.group.as_deref() == Some(n.group.as_str()));
        if !bound.groups.iter().any(|g| g.eq_ignore_ascii_case(&n.group)) {
            let mut pr = Problem::err("report.nested_group", &at, format!("{} has no group {} (its groups: {})", bound.file, n.group, if bound.groups.is_empty() { "none".to_string() } else { bound.groups.join(", ") }));
            if let Some(s) = suggest(&n.group, &bound.groups) {
                pr = pr.fix(format!("did you mean {}?", s));
            }
            ck.out.push(pr);
        } else if !in_query {
            ck.out.push(Problem::err("report.nested_group", &at, format!("the query returns no column of group {}: add its fields to the query's columns", n.group)));
        }
        if r.nested[..i].iter().any(|o| o.group.eq_ignore_ascii_case(&n.group)) {
            ck.out.push(Problem::err("report.nested_duplicate", &at, format!("group {} has a nested band already", n.group)));
        }
        let sc = Scope::Nested(n.group.clone());
        ck.band("nested_header", &n.header, sc.clone());
        ck.band("nested_detail", &n.detail, sc.clone());
        ck.band("nested_footer", &n.footer, sc);
    }
    out.extend(ck.out);
    out
}
