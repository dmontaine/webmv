// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What the catalog holds about a file and its fields (query design section 1).  Its stored form
//! is the `file/1` record (`filerec`), one per file in the `FILES` keyspace; the form storage
//! format 1 used is read only by the move (`legacy`).

use crate::jx::{self, Get};
use crate::value::FieldType;
use std::collections::BTreeMap;
use text::json::Json;

/// The query keywords: they cannot be field names (the retired ones too: the sentence parser refuses them wherever it meets them).
pub const RESERVED: &[&str] = &[
    "LIST", "SORT", "COUNT", "SUM", "AVERAGE", "AVG", "MIN", "MAX", "SELECT", "DISTINCT", "WITH", "WHEN", "AND", "OR", "NOT", "NO", "EVERY", "ANY", "ID",
    "BY", "BY.DSND", "BY.EXP", "BY.EXP.DSND", "PER", "PER.EXP", "TOTAL", "PERCENT", "BREAK-ON", "DET-SUPP", "ID-SUPP", "SAMPLE", "LIMIT", "HEADING",
    "WHERE", "DESC", "NATURAL", "EXPLODE", "BREAK", "FOR", "DESCENDING",
    "FOOTING", "USING", "TO", "AS", "IN", "BETWEEN", "IS", "EMPTY", "MISSING", "INVALID", "LIKE", "MATCHES", "REGEX", "TODAY", "NOW", "TRUE", "FALSE",
    "EQ", "NE", "LT", "LE", "GT", "GE", "DAY", "WEEK", "MONTH", "QUARTER", "YEAR", "EXPLAIN",
];

/// Words of SD's query language that the query parser refuses wherever it meets them (`query::parse::removed_keyword` gives each its
/// replacement).  A field of that name could never be queried, so the catalog refuses it as a name; `query`'s tests hold the two lists together.
/// (Only the words that can be a name: the ones with a dot are refused as names already.)
pub const REMOVED_QUERY_WORDS: &[&str] = &[
    "LPTR", "PAN", "SCROLL", "BOXED", "STYLE", "OVERLAY", "PAGESEQ", "MARGIN", "FORCE", "VERTICALLY", "REPEATING", "RPT", "FMT", "CONV", "SAMPLED", "UNLIKE", "SAID", "FROM",
    "SAVING", "SSELECT", "SEARCH", "SCAN", "REFORMAT", "SREFORMAT", "SHOW", "ENUMERATE", "PERCENTAGE", "CUMULATIVE", "MEDIAN", "MODE", "RANGE", "CALC", "EVAL", "ELEMENT", "CSV",
    "JSON", "XML", "APPENDING", "DELIMITER", "ASSOC", "LOCKING", "REPORTING", "DEBUGGING", "BEFORE", "AFTER", "EQUAL", "GREATER", "LESS", "MATCHING", "SPOKEN",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Single,
    Multi,
    Multi2,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::Single => "single",
            Shape::Multi => "multi",
            Shape::Multi2 => "multi2",
        }
    }
    pub fn parse(s: &str) -> Option<Shape> {
        Some(match s {
            "single" => Shape::Single,
            "multi" => Shape::Multi,
            "multi2" => Shape::Multi2,
            _ => return None,
        })
    }
}

/// How a `ref` field finds its record: the target file and, when not its id, the unique field
/// (or the fields of a composite key) it matches; and the mandatory reverse name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSpec {
    pub file: String,
    /// Fields of the target the values match; empty: the target's id.
    pub key: Vec<String>,
    /// For a composite key: the OTHER source fields (in the same group) that hold the second
    /// and later key parts, parallel to `key[1..]`.
    pub via: Vec<String>,
    /// The name of the relationship seen from the target.
    pub reverse: String,
}

/// What makes a field computed (the I-type's successor, query design section 1): an expression
/// in WebMV BASIC's expression syntax, naming fields of the same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computed {
    pub expr: String,
    /// `stored`: maintained in the commit of every write of the record and indexable; else
    /// `virtual`: evaluated when read, never written back.
    pub stored: bool,
    /// An import translated this expression from another system: a person should read it.
    pub needs_review: bool,
    /// Why the expression does not compile yet (only a field imported with `needs_review`
    /// may be saved so; a query naming it is refused with this text).
    pub error: Option<String>,
    /// The expression as the other system wrote it (imports).
    pub source: Option<String>,
    /// The fields of the same file the expression reads (stable ids).
    pub refs: Vec<u32>,
    /// The `"heavy": true` mark of a computed field that costs much to work out (selfconfig-design.md 3a): a person may declare it
    /// (`catalog show` also reports `heavy` for a formula that follows a ref or walks a group, from the formula's text), and what reads
    /// records in bulk (an export, an automatic list) can leave it out unless asked.
    pub heavy: bool,
}

impl Computed {
    pub fn to_json(&self) -> Json {
        let mut v = vec![("expr", jx::s(&self.expr)), ("mode", jx::s(if self.stored { "stored" } else { "virtual" }))];
        if self.needs_review {
            v.push(("needs_review", jx::b(true)));
        }
        if let Some(e) = &self.error {
            v.push(("error", jx::s(e)));
        }
        if let Some(s) = &self.source {
            v.push(("source", jx::s(s)));
        }
        v.push(("refs", Json::Arr(self.refs.iter().map(|r| jx::n(*r as u64)).collect())));
        if self.heavy {
            v.push(("heavy", jx::b(true)));
        }
        jx::obj(v)
    }

    pub fn from_json(j: &Json) -> Option<Computed> {
        Some(Computed {
            expr: j.str("expr")?.to_string(),
            stored: j.str("mode") == Some("stored"),
            needs_review: j.boolean("needs_review").unwrap_or(false),
            error: j.str("error").map(str::to_string),
            source: j.str("source").map(str::to_string),
            refs: match j.get("refs") {
                Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect(),
                _ => Vec::new(),
            },
            heavy: j.boolean("heavy").unwrap_or(false),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDef {
    /// Stable internal id (the `fid`): never reused, survives renames.
    pub id: u32,
    /// The 1-based position in the record; 0 for a virtual computed field (it has none).
    pub pos: u32,
    /// Set for a computed field.
    pub computed: Option<Computed>,
    pub name: String,
    pub ty: FieldType,
    pub refspec: Option<RefSpec>,
    pub shape: Shape,
    pub group: Option<String>,
    pub heading: Option<String>,
    pub width: Option<u32>,
    pub pattern: Option<String>,
    pub required: bool,
    pub unique: bool,
    pub allowed: Vec<String>,
    pub regex: Option<String>,
    pub ci: bool,
    /// Natural numeric order (digit runs by value) for every order of this text field: `BY`, the range
    /// tests, its index.  Only a text field; never the default.
    pub natural: bool,
    pub checked: bool,
    pub indexed: bool,
    pub sensitive: bool,
    pub description: String,
    /// A `number(N)` field shown as money in this ISO 4217 currency (names table M10); display only, no stored value changes.
    pub currency: Option<String>,
    /// Or the name of the text field (of the same record, or of the same group row) that holds each value's currency code (M11).
    /// At most one of the two is set (M12).
    pub currency_field: Option<String>,
}

impl FieldDef {
    pub fn new(id: u32, pos: u32, name: &str, ty: FieldType) -> FieldDef {
        FieldDef {
            id,
            pos,
            computed: None,
            name: name.to_string(),
            ty,
            refspec: None,
            shape: Shape::Single,
            group: None,
            heading: None,
            width: None,
            pattern: None,
            required: false,
            unique: false,
            allowed: Vec::new(),
            regex: None,
            ci: false,
            natural: false,
            checked: false,
            indexed: false,
            sensitive: false,
            description: String::new(),
            currency: None,
            currency_field: None,
        }
    }

    pub fn is_ref(&self) -> bool {
        self.ty == FieldType::Ref
    }

    /// The key of a value in this field's own order: the collation (folded with `ci`), or natural
    /// numeric order of a `natural` text field.  What its index holds, and what every comparison uses.
    pub fn key(&self, s: &str) -> Option<Vec<u8>> {
        self.ty.key_n(s, self.ci, self.natural)
    }

    /// `key` of text a person or program gave (an ISO date is read as the value it names).
    pub fn key_input(&self, s: &str) -> Option<Vec<u8>> {
        self.ty.key_input_n(s, self.ci, self.natural)
    }

    /// A computed field evaluated when read: it has no position and no stored value.
    pub fn is_virtual(&self) -> bool {
        self.computed.as_ref().is_some_and(|c| !c.stored)
    }

    /// A computed field kept in its position by every write of the record.
    pub fn is_stored_computed(&self) -> bool {
        self.computed.as_ref().is_some_and(|c| c.stored)
    }

    /// True when the field needs an index whatever the flags say (refs and unique fields).
    pub fn auto_index(&self) -> bool {
        self.is_ref() || self.unique
    }

    pub fn wants_index(&self) -> bool {
        self.auto_index() || self.indexed
    }

    /// A field answers to its name only: the format-1 aliases are gone.
    pub fn answers_to(&self, name: &str) -> bool {
        same_name(&self.name, name)
    }

    /// The heading a column of this field shows.
    pub fn heading(&self) -> String {
        self.heading.clone().unwrap_or_else(|| self.name.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    Building,
    Ready,
}

impl IndexState {
    pub fn name(self) -> &'static str {
        match self {
            IndexState::Building => "building",
            IndexState::Ready => "ready",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupDef {
    pub name: String,
    /// A group nested in another (a subvalue group inside a value group).
    pub parent: Option<String>,
}

/// A named list of columns (an imported SD phrase that held only column names): `LIST file
/// name` shows them; a list named `default` is what `LIST file` shows with no columns named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnList {
    pub name: String,
    pub columns: Vec<String>,
    /// The phrase as the other system wrote it (imports).
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDef {
    pub name: String,
    pub description: String,
    pub column_lists: Vec<ColumnList>,
    /// The name the id answers to (a synonym of `ID`), when the file gives one.
    pub id_name: Option<String>,
    pub id_type: FieldType,
    /// The next field id (a high-water mark: a field id is never used twice).
    pub next_field_id: u32,
    /// The next position a field is given when none is named (a high-water mark: the position
    /// of a field that was dropped is never given again - the data left there would reappear).
    pub next_pos: u32,
    /// The positions of fields that were dropped: never given again, whether the next position is
    /// asked for or named (the data left there, sealed values included, would open in the new field).
    pub dropped_pos: Vec<u32>,
    pub fields: Vec<FieldDef>,
    pub groups: Vec<GroupDef>,
    /// Field id -> state of its index.
    pub indexes: BTreeMap<u32, IndexState>,
}

impl FileDef {
    pub fn new(name: &str) -> FileDef {
        FileDef {
            name: name.to_string(),
            description: String::new(),
            column_lists: Vec::new(),
            id_name: None,
            id_type: FieldType::Text,
            next_field_id: 1,
            next_pos: 1,
            dropped_pos: Vec::new(),
            fields: Vec::new(),
            groups: Vec::new(),
            indexes: BTreeMap::new(),
        }
    }

    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.answers_to(name))
    }

    pub fn field_mut(&mut self, name: &str) -> Option<&mut FieldDef> {
        self.fields.iter_mut().find(|f| f.answers_to(name))
    }

    pub fn field_by_id(&self, id: u32) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.id == id)
    }

    /// The first field defined at a position.
    pub fn field_at(&self, pos: u32) -> Option<&FieldDef> {
        if pos == 0 {
            return None;
        }
        self.fields.iter().find(|f| f.pos == pos)
    }

    pub fn group_members(&self, group: &str) -> Vec<&FieldDef> {
        self.fields.iter().filter(|f| f.group.as_deref() == Some(group)).collect()
    }
}

/// Names compare without regard to case.
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `F` followed by digits (and optionally `.n`): the positional names of undefined fields.
pub fn positional(name: &str) -> Option<(u32, Option<u32>, Option<u32>)> {
    let up = name.to_ascii_uppercase();
    let rest = up.strip_prefix('F')?;
    let mut parts = rest.split('.');
    let f: u32 = parts.next()?.parse().ok()?;
    if f == 0 {
        return None;
    }
    let v = match parts.next() {
        Some(x) => Some(x.parse::<u32>().ok().filter(|n| *n > 0)?),
        None => None,
    };
    let sv = match parts.next() {
        Some(x) => Some(x.parse::<u32>().ok().filter(|n| *n > 0)?),
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((f, v, sv))
}

/// Why a name is refused for being a word of the query language (the one check every kind of name shares).
pub fn keyword_problem(name: &str) -> Option<String> {
    let up = name.to_ascii_uppercase();
    if RESERVED.contains(&up.as_str()) {
        return Some(format!("{} is reserved (a word of the query language) and cannot be a name", up));
    }
    if REMOVED_QUERY_WORDS.contains(&up.as_str()) {
        return Some(format!("{} is a word the query language refuses (it was removed with SD's query keywords), so a name like it could never be queried: choose another name", up));
    }
    None
}

/// Why a name cannot be a FIELD (or reverse, group) name: the language's own words (`reserved`).
pub fn field_language_problem(name: &str) -> Option<String> {
    let low = name.to_ascii_lowercase();
    if basic_syntax::tables::RESERVED_FIELD_LANGUAGE.contains(&low.as_str()) {
        return Some(format!("{} is reserved (a word of the BASIC language) and cannot be a field name", low.to_ascii_uppercase()));
    }
    None
}

/// Why a name cannot be a FILE name: the type words, the built-in objects and the language's words (`reserved`).
pub fn file_language_problem(name: &str) -> Option<String> {
    let low = name.to_ascii_lowercase();
    if basic_syntax::tables::RESERVED_FILE_LANGUAGE.contains(&low.as_str()) || basic_syntax::tables::RESERVED_FIELD_LANGUAGE.contains(&low.as_str()) {
        return Some(format!("{} is reserved (a word of the BASIC language) and cannot be a file name", low.to_ascii_uppercase()));
    }
    None
}

/// Why a name cannot be a field, reverse or file name of a definition.
pub fn name_problem(name: &str) -> Option<String> {
    if name.is_empty() || name.len() > limits::NAME_BYTES {
        return Some(format!("a name has 1 to {} characters", limits::NAME_BYTES));
    }
    let first = name.chars().next().unwrap_or(' ');
    if !(first.is_alphabetic() || first == '_') {
        return Some(format!("{} must start with a letter or '_'", name));
    }
    // the dot means only "a member of" (order.customer.name), so a name holds none
    if name.contains('.') {
        return Some(format!("{} holds a dot: the dot means only \"a member of\", so names are letters, digits and '_' (write {})", name, name.replace('.', "_")));
    }
    if let Some(c) = name.chars().find(|c| !(c.is_alphanumeric() || *c == '_')) {
        return Some(format!("{} holds {:?}: letters, digits and '_' only", name, c));
    }
    if let Some(p) = keyword_problem(name) {
        return Some(p);
    }
    if positional(name).is_some() {
        return Some(format!("{} looks like a position (F1, F3.2): positions name undefined fields", name));
    }
    None
}
