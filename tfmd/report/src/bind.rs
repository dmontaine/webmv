// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What a report's data gives, learned WITHOUT running the query: the query tree is resolved against the
//! catalog and the caller's rights (the same resolver the query engine runs), and each column it returns is
//! described - its name, type, whether it holds several values, which group of the file it belongs to and
//! whether the caller sees it masked.  The deploy check and the run both start here, so they cannot disagree.

use crate::fmt::Family;
use catalog::State;
use query::resolve::{Last, RExpr, Resolver};
use query::{Host, Params, Query, QueryError, Verb};
use text::json::Json;

#[derive(Debug, Clone)]
pub struct Col {
    pub name: String,
    pub heading: String,
    /// `text`, `number(2)`, `date`, ...
    pub ty: String,
    pub family: Family,
    /// A record gives several values: a field of a group (a sub-table), or a path that fans out.
    pub many: bool,
    /// The catalog group of the file the column's field belongs to (a field of the base file itself only).
    pub group: Option<String>,
    /// The caller may not read it in clear: it shows as `***`.
    pub masked: bool,
    /// The decimals of `number(N)`.
    pub scale: Option<u8>,
    /// Added by the report itself (a computed column), not by the query.
    pub computed: bool,
    /// The column is a `--natural` field: every order of it is natural.
    pub natural: bool,
    /// The catalog field of the base file the column reads directly (no ref followed), by name.
    pub field: Option<String>,
    /// The field's catalog currency (M10): a code, shown as money wherever no format is named.
    pub currency: Option<String>,
    /// The field's catalog currency field (M11), by name: a column of the same record.
    pub currency_field: Option<String>,
    /// The index of the column that holds the currency, set when a run has it (the catalog's, or an element's `currency_field`).
    pub cur_col: Option<usize>,
}

pub struct Bound {
    pub file: String,
    pub verb: Verb,
    pub cols: Vec<Col>,
    /// The groups of the base file's definition.
    pub groups: Vec<String>,
    /// The stored fields of the base file: name, type name and the group each belongs to (a currency field may be one the query does
    /// not return: the run adds it as a column of its own).
    pub file_fields: Vec<(String, String, Option<String>)>,
}

impl Bound {
    /// The column answering to `name` (names fold case; a column is also known by its heading).
    pub fn col(&self, name: &str) -> Option<usize> {
        self.cols.iter().position(|c| c.name.eq_ignore_ascii_case(name)).or_else(|| self.cols.iter().position(|c| c.heading.eq_ignore_ascii_case(name)))
    }
    pub fn names(&self) -> Vec<String> {
        self.cols.iter().map(|c| c.name.clone()).collect()
    }
}

fn scale_of(ty: &str) -> Option<u8> {
    ty.strip_prefix("number(")?.strip_suffix(')')?.parse().ok()
}

/// Resolves the tree and describes its columns.
pub fn bind(st: &State, host: &dyn Host, params: &Params, tree: &Json) -> Result<Bound, QueryError> {
    let q = Query::from_json(tree)?;
    let r = Resolver::new(st, host, params, catalog::value::now_secs()).resolve(&q)?;
    let def = r.meta.def.as_ref();
    let mut cols = Vec::new();
    for c in &r.columns {
        let (ty, many, group, masked, natural) = match &c.expr {
            None => (r.id_type.name(), false, None, false, false),
            Some(e) => {
                let p = e.path();
                let group = match (&p.last, p.hops.is_empty(), e) {
                    (Last::Field { field_id: Some(id), .. }, true, RExpr::Path(_)) => def.and_then(|d| d.field_by_id(*id)).and_then(|f| f.group.clone()),
                    _ => None,
                };
                let natural = matches!(e, RExpr::Path(_)) && p.natural;
                (e.ty().name(), e.many(), group, p.masked(), natural)
            }
        };
        // the catalog's money for the column: only a field read straight from its own record can name a currency field of that record
        let (field, currency, currency_field) = match &c.expr {
            Some(RExpr::Path(p)) => match &p.last {
                Last::Field { field_id: Some(id), .. } => match p.meta.def.as_ref().and_then(|d| d.field_by_id(*id)) {
                    Some(f) if f.ty != catalog::FieldType::Ref => {
                        let direct = p.hops.is_empty();
                        (direct.then(|| f.name.clone()), f.currency.clone(), if direct { f.currency_field.clone() } else { None })
                    }
                    _ => (None, None, None),
                },
                _ => (None, None, None),
            },
            _ => (None, None, None),
        };
        cols.push(Col { name: c.name.clone(), heading: c.heading.clone(), family: Family::of(&ty), scale: scale_of(&ty), ty, many, group, masked, computed: false, natural, field, currency, currency_field, cur_col: None });
    }
    let groups = def.map(|d| d.groups.iter().map(|g| g.name.clone()).collect()).unwrap_or_default();
    let file_fields = def.map(|d| d.fields.iter().filter(|f| f.computed.is_none()).map(|f| (f.name.clone(), f.ty.name(), f.group.clone())).collect()).unwrap_or_default();
    Ok(Bound { file: r.file.clone(), verb: r.verb, cols, groups, file_fields })
}
