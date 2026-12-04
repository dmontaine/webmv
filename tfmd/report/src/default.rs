// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The generated default report: every described file has a plain list report with no design work, as a
//! form is generated.  Its data is `LIST FILE` (the id first, then every defined field in position order),
//! a column for each, the headings in the page header, a count at the end and the page number.  It is a
//! `Report` like any other - what a designer would start from.

use crate::bind::bind;
use crate::fmt::Family;
use crate::model::*;
use crate::run::ReportError;
use catalog::State;
use query::{Host, Params};
use text::json::Json;

fn el(kind: Kind) -> Element {
    Element { kind, width: None, align: None, format: None, opts: FormatOpts::default(), label: None, bold: false, italic: false, border: false, size: None, row: 1, at: Vec::new() }
}

/// The default list report of a file, for what `host` lets the caller read.
pub fn default_report(st: &State, host: &dyn Host, file: &str) -> Result<Report, ReportError> {
    let tree = Json::Obj(vec![("verb".into(), Json::Str("list".into())), ("file".into(), Json::Str(file.to_string()))]);
    let bound = bind(st, host, &Params::new(), &tree).map_err(|e| ReportError { code: "report.query", message: format!("{}: {}", e.code, e.message) })?;
    let n = bound.cols.len().max(1) as u32;
    let share = (100 / n).max(1);
    let widths: Vec<u32> = (0..n).map(|i| if i + 1 == n { 100u32.saturating_sub(share * (n - 1)).max(1) } else { share }).collect();
    let mut heads = Vec::new();
    let mut cells = Vec::new();
    for (c, w) in bound.cols.iter().zip(&widths) {
        let right = c.family == Family::Number;
        let mut h = el(Kind::Text(c.heading.replace('{', "{{").replace('}', "}}")));
        h.width = Some(*w);
        h.bold = true;
        h.align = Some(if right { Align::Right } else { Align::Left });
        heads.push(h);
        let mut f = el(Kind::Field(c.name.clone()));
        f.width = Some(*w);
        cells.push(f);
    }
    let mut rule = el(Kind::Line);
    rule.row = 2;
    rule.width = Some(100);
    heads.push(rule);
    let mut count = el(Kind::Text("{count} record(s)".into()));
    count.bold = true;
    let mut page = el(Kind::Page(None));
    page.align = Some(Align::Right);
    Ok(Report {
        title: bound.file.clone(),
        locale: None,
        data: Data::Tree(tree),
        params: Vec::new(),
        page: PageSetup { size: "A4".into(), landscape: bound.cols.len() > 6, margin: 15 },
        computed: Vec::new(),
        report_header: Vec::new(),
        page_header: heads,
        breaks: Vec::new(),
        detail: cells,
        nested: Vec::new(),
        page_footer: vec![page],
        report_footer: vec![count],
    })
}
