// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The `report/1` model: what a `reports/NAME.report.json` file says, read from its JSON.  The SHAPE of the
//! file (keys, types, ranges) is described once in the studio's formats (which also makes the JSON Schema);
//! this module only reads a file that shape has passed, and still never panics on one that did not.

use catalog::jx::Get;
use text::json::Json;

pub const FUNCS: &[&str] = &["count", "sum", "mean", "min", "max", "running"];
pub const SIZES: &[&str] = &["A3", "A4", "A5", "Letter", "Legal"];
pub const ORIENTATIONS: &[&str] = &["portrait", "landscape"];
pub const ALIGNS: &[&str] = &["left", "right", "center"];
pub const NEGATIVES: &[&str] = &["minus", "parentheses"];
pub const PARAM_TYPES: &[&str] = &["text", "number", "integer", "date", "time", "datetime", "boolean"];

/// Where in the file something is: object keys and array indexes, as `detail`, `0`, `field`.
pub type At = Vec<String>;

/// `detail[0].field` for a message.
pub fn at_text(at: &[String]) -> String {
    let mut s = String::new();
    for p in at {
        if p.bytes().all(|b| b.is_ascii_digit()) {
            s.push_str(&format!("[{}]", p));
        } else {
            if !s.is_empty() {
                s.push('.');
            }
            s.push_str(p);
        }
    }
    s
}

#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// A saved query of the project, by name.
    Query(String),
    /// A query tree ([query-tree.md]).
    Tree(Json),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamDecl {
    pub name: String,
    pub ty: String,
    pub label: Option<String>,
    pub required: bool,
    pub default: Option<Json>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageSetup {
    pub size: String,
    pub landscape: bool,
    /// Millimetres.
    pub margin: u32,
}

impl Default for PageSetup {
    fn default() -> PageSetup {
        PageSetup { size: "A4".into(), landscape: false, margin: 15 }
    }
}

/// A column the report adds to every row of the data: an expression over the other columns (and parameters).
#[derive(Debug, Clone, PartialEq)]
pub struct Computed {
    pub name: String,
    pub expr: String,
    pub decimals: Option<u8>,
    pub at: At,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

impl Align {
    pub fn name(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Right => "right",
            Align::Center => "center",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    Count,
    Sum,
    Mean,
    Min,
    Max,
    Running,
}

impl Func {
    pub fn parse(s: &str) -> Option<Func> {
        Some(match s {
            "count" => Func::Count,
            "sum" => Func::Sum,
            "mean" => Func::Mean,
            "min" => Func::Min,
            "max" => Func::Max,
            "running" => Func::Running,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Func::Count => "count",
            Func::Sum => "sum",
            Func::Mean => "mean",
            Func::Min => "min",
            Func::Max => "max",
            Func::Running => "running",
        }
    }
    /// Needs numbers.
    pub fn numeric(self) -> bool {
        matches!(self, Func::Sum | Func::Mean | Func::Running)
    }
}

/// A chart element: the one chart definition of WebMV (type, `x`, `y`, `series_by` ...), drawn from the rows of the band it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartDef {
    /// The type as written: bar, line, area, pie or scatter (anything else is refused by the check and a run).
    pub chart: String,
    pub title: Option<String>,
    pub x: String,
    pub y: Vec<String>,
    pub series_by: Option<String>,
    pub stacked: bool,
    pub horizontal: bool,
    pub x_label: Option<String>,
    pub y_label: Option<String>,
    pub show_values: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Text with `{...}` interpolation.
    Text(String),
    /// A column of the data, by name.
    Field(String),
    /// An expression over the columns of the row (and parameters), see `expr`.
    Formula(String),
    Aggregate { func: Func, field: Option<String> },
    /// A horizontal rule across the element's width.
    Line,
    /// "Page N of M" (or the text given, with `{page}` and `{pages}`).
    Page(Option<String>),
    /// A chart drawn from the rows the band covers (report footer and break footers only).
    Chart(ChartDef),
}

/// The named options of an element's display format: the names and meanings of BASIC's `format` (decimals,
/// thousands, negative, currency, fill; `chars` is BASIC's `width`, since an element's own `width` is a percent of
/// the line).  No mask strings anywhere: the file says what it wants, not a picture of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormatOpts {
    pub decimals: Option<u8>,
    pub thousands: Option<bool>,
    /// `minus` or `parentheses`.
    pub negative: Option<String>,
    pub currency: Option<bool>,
    /// `"currency": "EUR"`: an ISO 4217 code (R4); it wins over `currency` and over the catalog's.
    pub currency_code: Option<String>,
    /// `symbol` (the default), `narrow` or `code` (M4).
    pub currency_display: Option<String>,
    /// A column of the row that holds each value's currency code (R4): the same rule as the catalog's `currency_field`.
    pub currency_field: Option<String>,
    /// One character, to pad up to `chars` with.
    pub fill: Option<String>,
    /// The fixed width in characters (a value cut to fit loses its end).
    pub chars: Option<u32>,
}

impl FormatOpts {
    pub fn any(&self) -> bool {
        self.decimals.is_some() || self.thousands.is_some() || self.negative.is_some() || self.currency.is_some() || self.fill.is_some() || self.chars.is_some() || self.currency_code.is_some() || self.currency_display.is_some() || self.currency_field.is_some()
    }
    /// The options that are for numbers only.
    pub fn numeric(&self) -> bool {
        self.decimals.is_some() || self.thousands.is_some() || self.negative.is_some() || self.currency.is_some() || self.currency_code.is_some() || self.currency_display.is_some() || self.currency_field.is_some()
    }
    /// Does the element ask for a currency itself (a code, `true`, a currency field)?
    pub fn asks_currency(&self) -> bool {
        self.currency.is_some() || self.currency_code.is_some() || self.currency_field.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub kind: Kind,
    /// Percent of the line; elements with none share what is left equally.
    pub width: Option<u32>,
    pub align: Option<Align>,
    /// A named format (`money`, `date.long`, a date pattern like `dd mmm yyyy`, `upper`, `Yes/No`), never a mask string.
    pub format: Option<String>,
    pub opts: FormatOpts,
    /// The column heading of a CSV file and a default for headings.
    pub label: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub border: bool,
    pub size: Option<u32>,
    /// The row of the band the element is on (1 is the first).
    pub row: u32,
    pub at: At,
}

pub type Band = Vec<Element>;

#[derive(Debug, Clone, PartialEq)]
pub struct Break {
    pub field: String,
    pub header: Band,
    pub footer: Band,
    pub new_page: bool,
    /// Break in natural order (`2` before `10`) for a text column; default false.
    pub natural: bool,
    pub at: At,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nested {
    /// A group of the catalog (a sub-table) of the data's file.
    pub group: String,
    pub header: Band,
    pub detail: Band,
    pub footer: Band,
    pub at: At,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub title: String,
    /// A fixed locale for this report (R2): a BCP 47 tag; the deploy check and `report check` refuse one that has no table.
    pub locale: Option<String>,
    pub data: Data,
    pub params: Vec<ParamDecl>,
    pub page: PageSetup,
    pub computed: Vec<Computed>,
    pub report_header: Band,
    pub page_header: Band,
    pub breaks: Vec<Break>,
    pub detail: Band,
    pub nested: Vec<Nested>,
    pub page_footer: Band,
    pub report_footer: Band,
}

fn arr<'a>(j: &'a Json, k: &str) -> &'a [Json] {
    match j.get(k) {
        Some(Json::Arr(a)) => a,
        _ => &[],
    }
}

fn path(base: &[&str], i: Option<usize>, key: Option<&str>) -> At {
    let mut v: At = base.iter().map(|s| s.to_string()).collect();
    if let Some(i) = i {
        v.push(i.to_string());
    }
    if let Some(k) = key {
        v.push(k.to_string());
    }
    v
}

fn element(j: &Json, at: At) -> Result<Element, String> {
    let kind = if let Some(t) = j.str("text") {
        Kind::Text(t.to_string())
    } else if let Some(f) = j.str("field") {
        Kind::Field(f.to_string())
    } else if let Some(f) = j.str("formula") {
        Kind::Formula(f.to_string())
    } else if let Some(a) = j.get("aggregate") {
        let name = a.str("fn").unwrap_or("");
        let func = Func::parse(name).ok_or_else(|| format!("{}: {:?} is not an aggregate function", at_text(&at), name))?;
        Kind::Aggregate { func, field: a.str("field").map(str::to_string) }
    } else if j.boolean("line") == Some(true) {
        Kind::Line
    } else if let Some(p) = j.get("page") {
        match p {
            Json::Str(s) => Kind::Page(Some(s.clone())),
            Json::Bool(true) => Kind::Page(None),
            _ => return Err(format!("{}: page is true or a text", at_text(&at))),
        }
    } else if let Some(t) = j.str("chart") {
        let strs = |k: &str| -> Vec<String> { arr(j, k).iter().filter_map(|v| if let Json::Str(s) = v { Some(s.clone()) } else { None }).collect() };
        Kind::Chart(ChartDef {
            chart: t.to_string(),
            title: j.str("title").map(str::to_string),
            x: j.str("x").ok_or_else(|| format!("{}: a chart has an x column", at_text(&at)))?.to_string(),
            y: strs("y"),
            series_by: j.str("series_by").map(str::to_string),
            stacked: j.boolean("stacked").unwrap_or(false),
            horizontal: j.boolean("horizontal").unwrap_or(false),
            x_label: j.str("x_label").map(str::to_string),
            y_label: j.str("y_label").map(str::to_string),
            show_values: j.boolean("show_values").unwrap_or(false),
        })
    } else {
        return Err(format!("{}: an element is a text, field, formula, aggregate, line, page or chart", at_text(&at)));
    };
    let align = match j.str("align") {
        None => None,
        Some("left") => Some(Align::Left),
        Some("right") => Some(Align::Right),
        Some("center") => Some(Align::Center),
        Some(o) => return Err(format!("{}: {:?} is not an alignment", at_text(&at), o)),
    };
    Ok(Element {
        kind,
        width: j.num("width").map(|n| n as u32),
        align,
        format: j.str("format").map(str::to_string),
        opts: FormatOpts {
            decimals: j.num("decimals").map(|n| n.min(28) as u8),
            thousands: j.boolean("thousands"),
            negative: j.str("negative").map(str::to_string),
            currency: j.boolean("currency"),
            currency_code: j.str("currency").map(str::to_string),
            currency_display: j.str("currency_display").map(str::to_string),
            currency_field: j.str("currency_field").map(str::to_string),
            fill: j.str("fill").map(str::to_string),
            chars: j.num("chars").map(|n| n as u32),
        },
        label: j.str("label").map(str::to_string),
        bold: j.boolean("bold").unwrap_or(false),
        italic: j.boolean("italic").unwrap_or(false),
        border: j.boolean("border").unwrap_or(false),
        size: j.num("size").map(|n| n as u32),
        row: j.num("row").unwrap_or(1).max(1) as u32,
        at,
    })
}

fn band(j: &Json, base: &[&str], key: &str) -> Result<Band, String> {
    let mut b = base.to_vec();
    b.push(key);
    arr(j, key).iter().enumerate().map(|(i, e)| element(e, path(&b, Some(i), None))).collect()
}

impl Report {
    /// Reads a `report/1` file that passed the shape check.
    pub fn from_json(j: &Json) -> Result<Report, String> {
        if !matches!(j, Json::Obj(_)) {
            return Err("a report file is a JSON object".into());
        }
        let d = j.get("data").ok_or("the report has no data")?;
        let data = match (d.str("query"), d.get("tree")) {
            (Some(q), None) => Data::Query(q.to_string()),
            (None, Some(t @ Json::Obj(_))) => Data::Tree(t.clone()),
            _ => return Err("data: give a saved query by name or a query tree".into()),
        };
        let mut params = Vec::new();
        for (i, p) in arr(j, "params").iter().enumerate() {
            params.push(ParamDecl {
                name: p.str("name").ok_or_else(|| format!("params[{}] has no name", i))?.to_string(),
                ty: p.str("type").unwrap_or("text").to_string(),
                label: p.str("label").map(str::to_string),
                required: p.boolean("required").unwrap_or(false),
                default: p.get("default").cloned(),
            });
        }
        let mut page = PageSetup::default();
        if let Some(p) = j.get("page") {
            if let Some(s) = p.str("size") {
                page.size = s.to_string();
            }
            page.landscape = p.str("orientation") == Some("landscape");
            if let Some(m) = p.num("margin") {
                page.margin = m as u32;
            }
        }
        let mut computed = Vec::new();
        for (i, c) in arr(j, "computed").iter().enumerate() {
            computed.push(Computed {
                name: c.str("name").ok_or_else(|| format!("computed[{}] has no name", i))?.to_string(),
                expr: c.str("expr").ok_or_else(|| format!("computed[{}] has no expr", i))?.to_string(),
                decimals: c.num("decimals").map(|n| n as u8),
                at: path(&["computed"], Some(i), None),
            });
        }
        let mut breaks = Vec::new();
        for (i, b) in arr(j, "breaks").iter().enumerate() {
            let at = path(&["breaks"], Some(i), None);
            let bi = i.to_string();
            let base: Vec<&str> = vec!["breaks", bi.as_str()];
            breaks.push(Break {
                field: b.str("field").ok_or_else(|| format!("breaks[{}] has no field", i))?.to_string(),
                header: band(b, &base, "header")?,
                footer: band(b, &base, "footer")?,
                new_page: b.boolean("new_page").unwrap_or(false),
                natural: b.boolean("natural").unwrap_or(false),
                at,
            });
        }
        let mut nested = Vec::new();
        for (i, n) in arr(j, "nested").iter().enumerate() {
            let at = path(&["nested"], Some(i), None);
            let bi = i.to_string();
            let base: Vec<&str> = vec!["nested", bi.as_str()];
            nested.push(Nested {
                group: n.str("group").ok_or_else(|| format!("nested[{}] has no group", i))?.to_string(),
                header: band(n, &base, "header")?,
                detail: band(n, &base, "detail")?,
                footer: band(n, &base, "footer")?,
                at,
            });
        }
        Ok(Report {
            title: j.str("title").unwrap_or("").to_string(),
            locale: j.str("locale").map(str::to_string),
            data,
            params,
            page,
            computed,
            report_header: band(j, &[], "report_header")?,
            page_header: band(j, &[], "page_header")?,
            breaks,
            detail: band(j, &[], "detail")?,
            nested,
            page_footer: band(j, &[], "page_footer")?,
            report_footer: band(j, &[], "report_footer")?,
        })
    }

    /// Every element with the band it is in (`report_header`, `breaks[0].header`, ...).
    pub fn elements(&self) -> Vec<(&'static str, &Element)> {
        let mut v: Vec<(&'static str, &Element)> = Vec::new();
        v.extend(self.report_header.iter().map(|e| ("report_header", e)));
        v.extend(self.page_header.iter().map(|e| ("page_header", e)));
        for b in &self.breaks {
            v.extend(b.header.iter().map(|e| ("break_header", e)));
            v.extend(b.footer.iter().map(|e| ("break_footer", e)));
        }
        v.extend(self.detail.iter().map(|e| ("detail", e)));
        for n in &self.nested {
            v.extend(n.header.iter().map(|e| ("nested_header", e)));
            v.extend(n.detail.iter().map(|e| ("nested_detail", e)));
            v.extend(n.footer.iter().map(|e| ("nested_footer", e)));
        }
        v.extend(self.page_footer.iter().map(|e| ("page_footer", e)));
        v.extend(self.report_footer.iter().map(|e| ("report_footer", e)));
        v
    }
}

/// A saved query of the project (`query/1`), as a report needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedQuery {
    pub sentence: Option<String>,
    pub tree: Option<Json>,
    pub params: Vec<ParamDecl>,
    pub where_fixed: Option<Json>,
}

impl SavedQuery {
    pub fn from_json(j: &Json) -> SavedQuery {
        let mut params = Vec::new();
        for p in arr(j, "params") {
            if let Some(n) = p.str("name") {
                params.push(ParamDecl { name: n.to_string(), ty: p.str("type").unwrap_or("text").to_string(), label: p.str("label").map(str::to_string), required: p.boolean("required").unwrap_or(false), default: p.get("default").cloned() });
            }
        }
        SavedQuery { sentence: j.str("sentence").map(str::to_string), tree: j.get("tree").cloned(), params, where_fixed: j.get("where_fixed").cloned() }
    }

    /// The query as a tree with the fixed condition added, as the API runs a saved query.
    pub fn to_tree(&self) -> Result<Json, query::QueryError> {
        let mut tree = match (&self.sentence, &self.tree) {
            (Some(s), _) => query::parse::parse(s)?.to_json(),
            (_, Some(t)) => t.clone(),
            _ => return Err(query::QueryError::new("query.tree", "a saved query without a sentence or a tree".into())),
        };
        if let Some(w) = &self.where_fixed {
            let file = tree.str("file").unwrap_or("").to_string();
            let fixed = match w {
                Json::Str(t) => query::parse::parse_condition(&file, &t)?.to_json().get("where").cloned().unwrap_or(Json::Null),
                other => other.clone(),
            };
            let cur = tree.get("where").cloned().unwrap_or(Json::Null);
            let both = if cur == Json::Null { fixed } else { Json::Obj(vec![("and".into(), Json::Arr(vec![cur, fixed]))]) };
            if let Json::Obj(members) = &mut tree {
                match members.iter_mut().find(|(k, _)| k == "where") {
                    Some(m) => m.1 = both,
                    None => members.push(("where".into(), both)),
                }
            }
        }
        Ok(tree)
    }
}
