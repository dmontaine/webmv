// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The plain-text renderer: fixed-width lines for a terminal or a line printer.  Columns are measured in
//! DISPLAY width (a wide character takes two, a combining accent none), long values wrap inside their cell,
//! and a control character in a value (an escape sequence a database value could carry) is shown as a space,
//! so a report can never drive the terminal it is printed on.  With `lines_per_page` the report is cut into
//! pages that each carry the page header and footer, and "page N of M" is real; without it the page header
//! prints once at the top and the page footer once at the end.  Bold, italic, size and border are not shown.

use crate::doc::*;
use crate::model::Align;
use text::width::display_width;

pub struct TextOpts {
    /// The line width in columns.
    pub width: usize,
    pub lines_per_page: Option<usize>,
}

impl Default for TextOpts {
    fn default() -> TextOpts {
        TextOpts { width: 100, lines_per_page: None }
    }
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn pad(s: &str, w: usize, a: Align) -> String {
    let n = display_width(s);
    if n >= w {
        return s.to_string();
    }
    let gap = w - n;
    match a {
        Align::Left => format!("{}{}", s, " ".repeat(gap)),
        Align::Right => format!("{}{}", " ".repeat(gap), s),
        Align::Center => format!("{}{}{}", " ".repeat(gap / 2), s, " ".repeat(gap - gap / 2)),
    }
}

/// A cell's lines: a line break in the value (a total of mixed currencies is one line per code) starts a new line; every other control
/// character is a space.
fn wrap(s: &str, w: usize) -> Vec<String> {
    if s.contains('\n') {
        return s.split('\n').flat_map(|l| wrap_line(l, w)).collect();
    }
    wrap_line(s, w)
}

fn wrap_line(s: &str, w: usize) -> Vec<String> {
    let s = clean(s);
    if display_width(&s) <= w {
        return vec![s];
    }
    match text::layout::fold(&s, w.max(1), Some("\n")) {
        Ok(f) => f.split('\n').map(str::to_string).collect(),
        Err(_) => vec![s],
    }
}

/// The text lines of one row of a band.
fn row_lines(row: &Row, width: usize, page: usize, pages: usize) -> Vec<String> {
    let n = row.len();
    if n == 0 {
        return Vec::new();
    }
    let avail = width.saturating_sub(n - 1).max(n);
    let mut ws: Vec<usize> = row.iter().map(|c| (avail * c.width as usize / 100).max(1)).collect();
    let used: usize = ws.iter().sum();
    if used < avail {
        if let Some(last) = ws.last_mut() {
            *last += avail - used;
        }
    } else {
        // widths that overshoot (rounding up the minimums): take it from the widest
        let mut over = used - avail;
        while over > 0 {
            let Some(i) = (0..n).max_by_key(|i| ws[*i]) else { break };
            if ws[i] <= 1 {
                break;
            }
            ws[i] -= 1;
            over -= 1;
        }
    }
    let cells: Vec<Vec<String>> = row
        .iter()
        .zip(&ws)
        .map(|(c, w)| match &c.content {
            Content::Rule => vec!["-".repeat(*w)],
            Content::Text(_) => wrap(&c.text(page, pages), *w),
            // a picture has no place on a line printer: its title and its data table stand in for it
            Content::Chart(ch) => ch.text_lines().iter().flat_map(|l| wrap(l, *w)).collect(),
        })
        .collect();
    let h = cells.iter().map(Vec::len).max().unwrap_or(1);
    (0..h)
        .map(|li| {
            let parts: Vec<String> = row.iter().zip(&ws).zip(&cells).map(|((c, w), lines)| pad(lines.get(li).map(String::as_str).unwrap_or(""), *w, c.align)).collect();
            parts.join(" ").trim_end().to_string()
        })
        .collect()
}

fn rows_lines(rows: &[Row], width: usize, page: usize, pages: usize) -> Vec<String> {
    rows.iter().flat_map(|r| row_lines(r, width, page, pages)).collect()
}

/// The report as text.
pub fn render(doc: &Doc, o: &TextOpts) -> String {
    let w = o.width.max(10);
    // the body, row by row, each remembering whether it must start a page
    let mut body: Vec<(Vec<String>, bool)> = Vec::new();
    for b in &doc.body {
        let mut first = b.new_page;
        if b.rows.is_empty() && first {
            body.push((Vec::new(), true));
            first = false;
        }
        for r in &b.rows {
            body.push((row_lines(r, w, 1, 1), first));
            first = false;
        }
    }
    let hh = rows_lines(&doc.page_header, w, 1, 1).len();
    let fh = rows_lines(&doc.page_footer, w, 1, 1).len();
    // pages of body lines
    let mut pages: Vec<Vec<String>> = vec![Vec::new()];
    match o.lines_per_page {
        None => {
            for (l, _) in &body {
                pages[0].extend(l.iter().cloned());
            }
        }
        Some(lpp) => {
            let cap = lpp.saturating_sub(hh + fh).max(1);
            for (lines, np) in &body {
                let cur = pages.last().map_or(0, Vec::len);
                if cur > 0 && (*np || cur + lines.len() > cap) {
                    pages.push(Vec::new());
                }
                if let Some(p) = pages.last_mut() {
                    p.extend(lines.iter().cloned());
                }
            }
            for p in pages.iter_mut() {
                while p.len() < cap {
                    p.push(String::new());
                }
            }
        }
    }
    let m = pages.len();
    let mut out = String::new();
    for (i, p) in pages.iter().enumerate() {
        for l in rows_lines(&doc.page_header, w, i + 1, m) {
            out.push_str(&l);
            out.push('\n');
        }
        for l in p {
            out.push_str(l);
            out.push('\n');
        }
        for l in rows_lines(&doc.page_footer, w, i + 1, m) {
            out.push_str(&l);
            out.push('\n');
        }
        if i + 1 < m {
            out.push('\n');
        }
    }
    out
}
