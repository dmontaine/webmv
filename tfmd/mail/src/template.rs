// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A text template with named placeholders, filled from values.
//!
//! `{{name}}` is replaced by the value called `name` (names are letters, digits, `_`, `.` and `-`).
//! `{{{{` is a literal `{{`.  An unknown placeholder or a missing value is an error, never an empty
//! string.  The text result carries the values as they are; the HTML result escapes the values AND
//! the template's own text, so a value can never add markup.  The HTML has no remote content: no
//! images, no links, no styles loaded from elsewhere.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// `{{` with no closing `}}`, or a name with a disallowed character.
    Syntax(String),
    /// The template names a value that was not given.
    MissingValue(String),
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::Syntax(s) => write!(f, "template syntax: {}", s),
            TemplateError::MissingValue(n) => write!(f, "the template needs a value for {:?}", n),
        }
    }
}

impl std::error::Error for TemplateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub text: String,
    pub html: String,
}

/// Escape `& < > " '` for HTML text and attribute values.
pub fn escape_html(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Fill `template` from `values` (name, value pairs).
pub fn render(template: &str, values: &[(&str, &str)]) -> Result<Rendered, TemplateError> {
    let mut text = String::new();
    let mut html_body = String::new();
    let mut rest = template;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("{{{{") {
            text.push_str("{{");
            html_body.push_str("{{");
            rest = r;
        } else if let Some(r) = rest.strip_prefix("{{") {
            let end = r
                .find("}}")
                .ok_or_else(|| TemplateError::Syntax("{{ without a closing }}".to_string()))?;
            let name = r[..end].trim();
            if !valid_name(name) {
                return Err(TemplateError::Syntax(format!("bad placeholder name {:?}", name)));
            }
            let v = values
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
                .ok_or_else(|| TemplateError::MissingValue(name.to_string()))?;
            text.push_str(v);
            html_body.push_str(&escape_html(v));
            rest = &r[end + 2..];
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            text.push(c);
            html_body.push_str(&escape_html(&c.to_string()));
            rest = &rest[c.len_utf8()..];
        }
    }
    Ok(Rendered { html: wrap_html(&html_body), text })
}

/// Paragraphs at blank lines, `<br>` at single line ends.
fn wrap_html(escaped: &str) -> String {
    let norm = escaped.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::from("<!DOCTYPE html>\n<html><body>\n");
    for para in norm.split("\n\n") {
        let p = para.trim_matches('\n');
        if p.is_empty() {
            continue;
        }
        out.push_str("<p>");
        out.push_str(&p.replace('\n', "<br>\n"));
        out.push_str("</p>\n");
    }
    out.push_str("</body></html>\n");
    out
}
