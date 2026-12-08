// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A result set - named, typed columns; rows of values, nested cells as lists - and its
//! renderings: JSON (the API), CSV, and text that fits a width.

use crate::eval::{json_number, Cell};
use catalog::jx;
use text::json::Json;

#[derive(Debug, Clone)]
pub struct ColMeta {
    pub name: String,
    pub heading: String,
    /// The type name (`text`, `number`, `number(2)`, `integer`, `date`, ...).
    pub ty: String,
    /// Rows may hold several values (a nested cell).
    pub many: bool,
}

#[derive(Debug, Clone)]
pub struct Total {
    pub column: usize,
    pub func: &'static str,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct Subtotal {
    /// The detail row after which the break falls.
    pub after_row: usize,
    pub key: String,
    pub values: Vec<Total>,
}

#[derive(Debug, Clone)]
pub struct Selected {
    pub name: Option<String>,
    pub file: String,
    pub count: u64,
    /// The generation of the in-memory list this SELECT made (0 for list 0): the save route refuses a list that was replaced since.
    pub generation: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ResultSet {
    pub columns: Vec<ColMeta>,
    pub rows: Vec<Vec<Cell>>,
    /// Detail rows before NO DETAIL removed them.
    pub row_count: u64,
    pub totals: Vec<Total>,
    pub subtotals: Vec<Subtotal>,
    pub heading: Option<String>,
    pub footing: Option<String>,
    /// LIMIT n cut the answer.
    pub limited: bool,
    pub selected: Option<Selected>,
    /// `USING name` was answered from the person's kept list (saved in the database), not from one held in memory.
    pub from_kept: bool,
    /// Not errors: things the writer of the query would want to know (shown on standard error by
    /// the command line, in `warnings` in JSON).
    pub warnings: Vec<String>,
}

pub fn is_number_type(ty: &str) -> bool {
    ty.starts_with("number") || ty == "integer"
}

fn cell_json(c: &Cell, ty: &str) -> Json {
    match c {
        Cell::Null => Json::Null,
        Cell::Text(s) => {
            if ty.starts_with("number") && s.contains('.') {
                // a decimal is its text at the field's scale ("60.00"), never a JSON number that lost its zeros
                Json::Str(s.clone())
            } else if is_number_type(ty) && catalog::value::Num::parse(s).is_some() {
                Json::Num(json_number(s))
            } else if ty == "boolean" && (s == "1" || s == "0") {
                Json::Bool(s == "1")
            } else {
                Json::Str(s.clone())
            }
        }
        Cell::List(v) => Json::Arr(v.iter().map(|x| cell_json(x, ty)).collect()),
    }
}

fn join_cell(c: &Cell, outer: &str, inner: &str, depth: usize) -> String {
    match c {
        Cell::Null => String::new(),
        Cell::Text(s) => s.clone(),
        Cell::List(v) => v.iter().map(|x| join_cell(x, outer, inner, depth + 1)).collect::<Vec<_>>().join(if depth == 0 { outer } else { inner }),
    }
}

/// Stored booleans in the API's view: each `1` / `0` of a joined cell becomes `true` / `false`.
fn bool_view(s: &str) -> String {
    s.split("; ")
        .map(|p| p.split(" | ").map(|v| match v {
            "1" => "true",
            "0" => "false",
            o => o,
        }).collect::<Vec<_>>().join(" | "))
        .collect::<Vec<_>>()
        .join("; ")
}

fn iso_text(ty: &catalog::FieldType, s: &str) -> String {
    catalog::value::to_iso(ty, s).unwrap_or_else(|| s.to_string())
}

fn iso_cell(c: &Cell, ty: &catalog::FieldType) -> Cell {
    match c {
        Cell::Null => Cell::Null,
        Cell::Text(s) => Cell::Text(iso_text(ty, s)),
        Cell::List(v) => Cell::List(v.iter().map(|x| iso_cell(x, ty)).collect()),
    }
}

impl ResultSet {
    /// The result as a person or the JSON API sees it: a date, time or datetime column shows its
    /// ISO form (`2026-04-01`), not the stored digits; a value that is not valid shows as it is.
    /// `raw` keeps the stored digits (`?view=raw`).  Borrowed when nothing changes.
    pub fn shown(&self, raw: bool) -> std::borrow::Cow<'_, ResultSet> {
        let types: Vec<Option<catalog::FieldType>> = self.columns.iter().map(|c| catalog::FieldType::parse(&c.ty).filter(|t| t.is_temporal())).collect();
        if raw || types.iter().all(|t| t.is_none()) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut out = self.clone();
        for r in out.rows.iter_mut() {
            for (c, t) in r.iter_mut().zip(&types) {
                if let Some(t) = t {
                    *c = iso_cell(c, t);
                }
            }
        }
        // the smallest and the largest of a date are dates; a count or a sum of one is not
        let totals = |v: &mut Vec<Total>| {
            for t in v.iter_mut().filter(|t| matches!(t.func, "min" | "max")) {
                if let Some(Some(ty)) = types.get(t.column) {
                    t.value = iso_text(ty, &t.value);
                }
            }
        };
        totals(&mut out.totals);
        for s in out.subtotals.iter_mut() {
            totals(&mut s.values);
        }
        std::borrow::Cow::Owned(out)
    }

    pub fn cells(&self) -> usize {
        self.rows.iter().map(|r| r.iter().map(|c| c.cells()).sum::<usize>()).sum()
    }

    /// The result as the API shows it: `rows[offset .. offset + limit]`.
    pub fn to_json(&self, offset: usize, limit: usize) -> Json {
        let end = (offset + limit).min(self.rows.len());
        let start = offset.min(end);
        let cols: Vec<Json> =
            self.columns.iter().map(|c| jx::obj(vec![("name", jx::s(&c.name)), ("heading", jx::s(&c.heading)), ("type", jx::s(&c.ty)), ("many", jx::b(c.many))])).collect();
        let rows: Vec<Json> = self.rows[start..end].iter().map(|r| Json::Arr(r.iter().zip(&self.columns).map(|(c, m)| cell_json(c, &m.ty)).collect())).collect();
        let tot = |t: &Total| jx::obj(vec![("column", jx::s(&self.columns[t.column].name)), ("function", jx::s(t.func)), ("value", jx::s(&t.value))]);
        let mut items: Vec<(&str, Json)> = vec![
            ("columns", Json::Arr(cols)),
            ("rows", Json::Arr(rows)),
            ("row_count", jx::n(self.row_count)),
            ("rows_held", jx::n(self.rows.len() as u64)),
            ("offset", jx::n(start as u64)),
        ];
        if !self.totals.is_empty() {
            items.push(("totals", Json::Arr(self.totals.iter().map(tot).collect())));
        }
        if !self.subtotals.is_empty() {
            items.push((
                "subtotals",
                Json::Arr(self.subtotals.iter().map(|s| jx::obj(vec![("after_row", jx::n(s.after_row as u64)), ("key", jx::s(&s.key)), ("values", Json::Arr(s.values.iter().map(tot).collect()))])).collect()),
            ));
        }
        if !self.warnings.is_empty() {
            items.push(("warnings", jx::arr_s(self.warnings.iter().map(|w| w.as_str()))));
        }
        if let Some(h) = &self.heading {
            items.push(("heading", jx::s(h)));
        }
        if let Some(f) = &self.footing {
            items.push(("footing", jx::s(f)));
        }
        if self.limited {
            items.push(("limited", jx::b(true)));
        }
        if self.from_kept {
            items.push(("from_kept", jx::b(true)));
        }
        if let Some(s) = &self.selected {
            items.push(("selected", jx::obj(vec![("list", s.name.as_deref().map_or(Json::Null, jx::s)), ("file", jx::s(&s.file)), ("count", jx::n(s.count))])));
        }
        jx::obj(items)
    }

    /// CSV (RFC 4180). A cell holding several values joins them with `; `, subvalues with ` | `.
    pub fn to_csv(&self) -> String {
        fn q(s: &str) -> String {
            if s.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        }
        let mut o = String::new();
        o.push_str(&self.columns.iter().map(|c| q(&c.name)).collect::<Vec<_>>().join(","));
        o.push_str("\r\n");
        let bool_col: Vec<bool> = self.columns.iter().map(|c| c.ty == "boolean").collect();
        for r in &self.rows {
            // a boolean is `true` / `false`, the API's view (as the report's CSV writes it), never the stored 1 / 0
            o.push_str(
                &r.iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let s = join_cell(c, "; ", " | ", 0);
                        q(&if bool_col.get(i).copied().unwrap_or(false) { bool_view(&s) } else { s })
                    })
                    .collect::<Vec<_>>()
                    .join(","),
            );
            o.push_str("\r\n");
        }
        if !self.totals.is_empty() {
            let mut cells = vec![String::new(); self.columns.len()];
            cells[0] = "TOTAL".into();
            for t in &self.totals {
                if t.column == 0 {
                    continue;
                }
                cells[t.column] = t.value.clone();
            }
            o.push_str(&cells.iter().map(|c| q(c)).collect::<Vec<_>>().join(","));
            o.push_str("\r\n");
        }
        o
    }

    /// A table that fits `width` characters: columns shrink (the widest first) and long values
    /// wrap onto further lines, never cut.
    pub fn to_text(&self, width: usize) -> String {
        let ncols = self.columns.len();
        let mut o = String::new();
        if let Some(h) = &self.heading {
            o.push_str(h);
            o.push('\n');
        }
        if ncols == 0 {
            if let Some(s) = &self.selected {
                o.push_str(&format!("{} record(s) selected{}\n", s.count, s.name.as_ref().map(|n| format!(" to {}", n)).unwrap_or_else(|| " to the active list".into())));
            }
            return o;
        }
        let cell_text = |c: &Cell| join_cell(c, ", ", "; ", 0);
        // Columns are measured in display columns (a CJK character is two, a combining mark none).
        let dw = text::width::display_width;
        let mut w: Vec<usize> = self.columns.iter().map(|c| dw(&c.heading).max(1)).collect();
        let strings: Vec<Vec<String>> = self.rows.iter().map(|r| r.iter().map(cell_text).collect()).collect();
        for r in &strings {
            for (i, s) in r.iter().enumerate() {
                for line in s.lines() {
                    w[i] = w[i].max(dw(line));
                }
            }
        }
        // The total and break lines are measured too: a total can be wider than any value above it (1881.1 is wider than the
        // 188.11 it sums), and a number is never split across lines, so a column of numbers never shrinks below its widest number.
        let total_cell = |t: &Total| if t.func == "sum" { t.value.clone() } else { format!("{} {}", t.func, t.value) };
        let mut extra: Vec<(usize, String)> = Vec::new();
        for t in &self.totals {
            if !(t.column == 0 && ncols > 1) {
                extra.push((t.column, total_cell(t)));
            }
        }
        for sub in &self.subtotals {
            for t in &sub.values {
                extra.push((t.column, t.value.clone()));
            }
        }
        for (c, s) in &extra {
            if *c < ncols {
                w[*c] = w[*c].max(dw(s));
            }
        }
        let right: Vec<bool> = self.columns.iter().map(|c| is_number_type(&c.ty)).collect();
        // The labels of total and break lines sit in the first column: it never shrinks below them.
        let mut floor: Vec<usize> = vec![4; ncols];
        for (i, f) in floor.iter_mut().enumerate() {
            if right[i] {
                let widest = strings.iter().filter_map(|r| r.get(i)).chain(extra.iter().filter(|(c, _)| *c == i).map(|(_, s)| s)).flat_map(|s| s.lines()).map(dw).max().unwrap_or(0);
                *f = (*f).max(widest);
            }
        }
        if !self.totals.is_empty() {
            floor[0] = floor[0].max("TOTAL".len());
        }
        for sub in &self.subtotals {
            floor[0] = floor[0].max(dw(&format!("total {}", sub.key)));
        }
        for (i, f) in floor.iter().enumerate() {
            w[i] = w[i].max(*f);
        }
        let gaps = 2 * (ncols - 1);
        let mut total: usize = w.iter().sum::<usize>() + gaps;
        while total > width.max(floor.iter().sum::<usize>() + gaps) {
            let Some((i, _)) = w.iter().enumerate().filter(|(i, x)| **x > floor[*i]).max_by_key(|(_, x)| **x) else { break };
            w[i] -= 1;
            total -= 1;
        }
        let line = |cells: &[String], o: &mut String| {
            // Wrap each cell to its width, then print line by line.
            let wrapped: Vec<Vec<String>> = cells
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let mut lines = Vec::new();
                    for l in s.split('\n') {
                        if l.is_empty() {
                            lines.push(String::new());
                        }
                        // cut into pieces of at most w[i] columns, never inside a grapheme
                        let (mut cur, mut cw) = (String::new(), 0usize);
                        for g in text::grapheme::graphemes(l) {
                            let gw = text::width::cluster_width(g);
                            if cw > 0 && cw + gw > w[i] {
                                lines.push(std::mem::take(&mut cur));
                                cw = 0;
                            }
                            cur.push_str(g);
                            cw += gw;
                        }
                        if !cur.is_empty() {
                            lines.push(cur);
                        }
                    }
                    if lines.is_empty() {
                        lines.push(String::new());
                    }
                    lines
                })
                .collect();
            let h = wrapped.iter().map(|x| x.len()).max().unwrap_or(1);
            for k in 0..h {
                let mut row = String::new();
                for (i, cl) in wrapped.iter().enumerate() {
                    let s = cl.get(k).map(|x| x.as_str()).unwrap_or("");
                    let pad = w[i].saturating_sub(dw(s));
                    if i > 0 {
                        row.push_str("  ");
                    }
                    if right[i] {
                        row.push_str(&" ".repeat(pad));
                        row.push_str(s);
                    } else {
                        row.push_str(s);
                        row.push_str(&" ".repeat(pad));
                    }
                }
                o.push_str(row.trim_end());
                o.push('\n');
            }
        };
        let heads: Vec<String> = self.columns.iter().map(|c| c.heading.clone()).collect();
        line(&heads, &mut o);
        o.push_str(&self.columns.iter().enumerate().map(|(i, _)| "-".repeat(w[i])).collect::<Vec<_>>().join("  "));
        o.push('\n');
        let mut sub = self.subtotals.iter().peekable();
        for (n, r) in strings.iter().enumerate() {
            line(r, &mut o);
            while let Some(s) = sub.peek() {
                if s.after_row == n {
                    let mut cells = vec![String::new(); ncols];
                    cells[0] = format!("total {}", s.key);
                    for t in &s.values {
                        cells[t.column] = t.value.clone();
                    }
                    line(&cells, &mut o);
                    sub.next();
                } else {
                    break;
                }
            }
        }
        if self.rows.is_empty() {
            for s in &self.subtotals {
                let mut cells = vec![String::new(); ncols];
                cells[0] = format!("total {}", s.key);
                for t in &s.values {
                    cells[t.column] = t.value.clone();
                }
                line(&cells, &mut o);
            }
        }
        if !self.totals.is_empty() {
            let mut cells = vec![String::new(); ncols];
            cells[0] = "TOTAL".into();
            for t in &self.totals {
                if t.column == 0 && ncols > 1 {
                    continue;
                }
                cells[t.column] = if t.func == "sum" { t.value.clone() } else { format!("{} {}", t.func, t.value) };
            }
            line(&cells, &mut o);
        }
        if let Some(f) = &self.footing {
            o.push_str(f);
            o.push('\n');
        }
        let n = self.row_count;
        o.push_str(&if self.limited { format!("{} record(s) listed (limited)\n", self.rows.len()) } else { format!("{} record(s) listed\n", n) });
        o
    }
}
