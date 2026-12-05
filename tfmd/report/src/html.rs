// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The HTML renderer: ONE self-contained page for the screen and for the browser's print box.  It has no
//! script, no external file and no event attribute; every value is put in the page as a text node (escaped),
//! so a value that looks like markup is shown as the characters it is made of.  The only text outside a text
//! node is the literal of a page-number box in the stylesheet, which is escaped for CSS (`<`, `>`, quotes,
//! backslash, line ends).
//!
//! Printing: `@page` carries the size, orientation and margin of the report (CSS paged media).  The page
//! header and footer are the `thead` and `tfoot` of the one table the page is made of, which a browser
//! repeats on every printed page.  "Page N of M" cannot be known by a page; it is put in a margin box of the
//! printed page (`counter(page)`, `counter(pages)`), so it shows in browsers that implement margin boxes
//! (Chrome and Edge since version 131) and not on the screen.  The text and PDF renderers paginate themselves
//! and always print real page numbers.

use crate::doc::*;
use crate::model::Align;
use std::collections::BTreeSet;

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn css_str(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '<' => o.push_str("\\3c "),
            '>' => o.push_str("\\3e "),
            '&' => o.push_str("\\26 "),
            '\n' | '\r' => o.push_str("\\a "),
            c if (c as u32) < 0x20 => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn size_css(p: &crate::model::PageSetup) -> String {
    let s = match p.size.as_str() {
        "Letter" => "letter",
        "Legal" => "legal",
        o => o,
    };
    format!("{} {}", s, if p.landscape { "landscape" } else { "portrait" })
}

fn content_css(c: &DCell) -> String {
    let Content::Text(ps) = &c.content else { return "\"\"".into() };
    ps.iter()
        .map(|p| match p {
            Piece::Lit(s) => format!("\"{}\"", css_str(s)),
            Piece::Page => "counter(page)".to_string(),
            Piece::Pages => "counter(pages)".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn row_html(row: &Row, out: &mut String, widths: &mut BTreeSet<u32>, sizes: &mut BTreeSet<u32>, drop_numbers: bool) {
    let cells: Vec<&DCell> = row.iter().filter(|c| !(drop_numbers && c.has_page_number())).collect();
    if cells.is_empty() {
        return;
    }
    out.push_str("<div class=\"row\">");
    for c in cells {
        widths.insert(c.width);
        let mut cls = format!("c w{} {}", c.width, c.align.name());
        if c.bold {
            cls.push_str(" b");
        }
        if c.italic {
            cls.push_str(" i");
        }
        if c.border {
            cls.push_str(" bd");
        }
        if let Some(s) = c.size {
            sizes.insert(s);
            cls.push_str(&format!(" s{}", s));
        }
        out.push_str(&format!("<div class=\"{}\">", cls));
        match &c.content {
            Content::Rule => out.push_str("<hr>"),
            // the picture is an inline SVG (no script); the data table behind it is one disclosure away, for a screen reader and for anyone
            Content::Chart(ch) => out.push_str(&format!("<figure class=\"chart\">{}<details><summary>Data table</summary>{}</details></figure>", ch.svg(), ch.table_html())),
            Content::Text(_) => out.push_str(&esc(&c.text(1, 1))),
        }
        out.push_str("</div>");
    }
    out.push_str("</div>\n");
}

/// The page, as HTML.
pub fn render(doc: &Doc) -> String {
    let mut widths = BTreeSet::new();
    let mut sizes = BTreeSet::new();
    let mut head = String::new();
    for r in &doc.page_header {
        row_html(r, &mut head, &mut widths, &mut sizes, true);
    }
    let mut foot = String::new();
    for r in &doc.page_footer {
        row_html(r, &mut foot, &mut widths, &mut sizes, true);
    }
    let mut body = String::new();
    for b in &doc.body {
        body.push_str(&format!("<section class=\"band {}{}\">\n", b.kind.class(), if b.new_page { " np" } else { "" }));
        for r in &b.rows {
            row_html(r, &mut body, &mut widths, &mut sizes, false);
        }
        body.push_str("</section>\n");
    }
    let mut boxes = String::new();
    for (rows, top) in [(&doc.page_header, true), (&doc.page_footer, false)] {
        for r in rows {
            for c in r.iter().filter(|c| c.has_page_number()) {
                let pos = match c.align {
                    Align::Left => "left",
                    Align::Center => "center",
                    Align::Right => "right",
                };
                boxes.push_str(&format!("  @{}-{} {{ content: {}; font: 9pt sans-serif; }}\n", if top { "top" } else { "bottom" }, pos, content_css(c)));
            }
        }
    }
    let mut css = String::new();
    css.push_str(&format!("@page {{ size: {}; margin: {}mm;\n{}}}\n", size_css(&doc.page), doc.page.margin, boxes));
    css.push_str("body{font:10pt/1.35 system-ui,sans-serif;margin:0;color:#000;background:#fff}\n");
    css.push_str("table.page{width:100%;border-collapse:collapse}table.page>*>tr>td{padding:0}\n");
    css.push_str(".row{display:flex;gap:.6em;break-inside:avoid}.c{box-sizing:border-box;overflow-wrap:anywhere;min-width:0;white-space:pre-line}\n");
    css.push_str(".left{text-align:left}.right{text-align:right}.center{text-align:center}.b{font-weight:bold}.i{font-style:italic}.bd{border:1px solid #000;padding:0 .3em}\n");
    css.push_str("hr{border:0;border-top:1px solid #000;margin:.25em 0}.np{break-before:page}.nested-detail,.nested-header,.nested-footer{padding-left:1.5em}\n");
    css.push_str(".notes{font:9pt sans-serif;color:#555;margin:.5em 0}@media print{.notes{display:none}}\n");
    if doc.body.iter().any(|b| b.rows.iter().any(|r| r.iter().any(|c| matches!(c.content, Content::Chart(_))))) {
        css.push_str("figure.chart{margin:0;break-inside:avoid}svg.chart{display:block;width:100%;height:auto;font-family:system-ui,sans-serif}\n");
        css.push_str("figure.chart summary{font:9pt sans-serif;cursor:pointer}table.ct{border-collapse:collapse;font:9pt sans-serif;margin:.3em 0}.ct th,.ct td{border:1px solid #999;padding:0 .4em;text-align:start}.ct caption{text-align:start;font-weight:bold}\n");
        css.push_str("@media print{figure.chart details{display:none}}\n");
    }
    for w in &widths {
        css.push_str(&format!(".w{}{{flex:0 0 calc({}% - .6em)}}", w, w));
    }
    css.push('\n');
    for s in &sizes {
        css.push_str(&format!(".s{}{{font-size:{}pt}}", s, s));
    }
    css.push('\n');
    let mut o = String::new();
    o.push_str("<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    o.push_str(&format!("<title>{}</title>\n<style>\n{}</style></head>\n<body>\n", esc(&doc.title), css));
    for n in &doc.notes {
        o.push_str(&format!("<p class=\"notes\">{}</p>\n", esc(n)));
    }
    o.push_str("<table class=\"page\">\n");
    if !head.is_empty() {
        o.push_str(&format!("<thead><tr><td>\n{}</td></tr></thead>\n", head));
    }
    if !foot.is_empty() {
        o.push_str(&format!("<tfoot><tr><td>\n{}</td></tr></tfoot>\n", foot));
    }
    o.push_str(&format!("<tbody><tr><td>\n{}</td></tr></tbody>\n</table>\n</body></html>\n", body));
    o
}
