// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Run-time values and the stub catalog interface.
//!
//! Plain values are strings (numbers keep E2's canonical text and are parsed to exact decimals by
//! each operation); a value read from a typed field of a catalog carries a **tag** (design
//! section 7) that forbids the conversions and comparisons SD allowed silently.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagKind {
    Date,
    Time,
    DateTime,
    /// A decimal with a fixed scale.
    Dec(u8),
    /// A decimal read from a field the catalog shows as money (names table M10): its scale and the currency it resolved to for THIS
    /// record (an index into [`cur_get`]'s table).  It is a `Dec` in every other respect; `format(x)` with no format named writes it as money.
    Money(u8, u16),
    /// JSON text: a collection (`COLLECTION {...}`), a list (`LIST(...)`, `[...]`) or a parsed document.
    Json,
    /// The boolean constants `true` and `false` (text `1` / `0`; a collection holds them as JSON true / false).
    Bool,
    /// A JSON null read from a collection or list: the empty text, kept distinct from `''` when it is written back.
    Null,
    /// Text read from a case-blind (bit 1) and / or natural-order (bit 2) field inside a `where`: a comparison with it is made
    /// on the field's own collation keys, as the query language compares that field.
    Fold(u8),
}

impl TagKind {
    pub fn name(self) -> &'static str {
        match self {
            TagKind::Fold(_) => "text",
            TagKind::Bool => "boolean",
            TagKind::Null => "null",
            TagKind::Date => "date",
            TagKind::Time => "time",
            TagKind::DateTime => "datetime",
            TagKind::Dec(_) | TagKind::Money(..) => "decimal",
            TagKind::Json => "json",
        }
    }
}

/// The currencies a [`TagKind::Money`] value can carry: a code (`C` + the code) or the text of a field that is not a code (`T` + the
/// text, which shows after the number).  A small table, interned once for the process, never more than [`CUR_TABLE_MAX`] entries: past
/// that a value is a plain number (display only, never a stored value).
static CUR_TABLE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub const CUR_TABLE_MAX: usize = 4096;

/// The id of `cur` in the table (None for a plain number, or when the table is full).
pub fn cur_intern(cur: &crate::format::MoneyCur) -> Option<u16> {
    let key = match cur {
        crate::format::MoneyCur::Plain => "P".to_string(),
        crate::format::MoneyCur::Code(c) => format!("C{}", c),
        crate::format::MoneyCur::Text(t) => format!("T{}", t),
    };
    let mut t = CUR_TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = t.iter().position(|x| *x == key) {
        return Some(i as u16);
    }
    if t.len() >= CUR_TABLE_MAX {
        return None;
    }
    t.push(key);
    Some((t.len() - 1) as u16)
}

/// The currency an id of [`cur_intern`] stands for.
pub fn cur_get(id: u16) -> crate::format::MoneyCur {
    let t = CUR_TABLE.lock().unwrap_or_else(|e| e.into_inner());
    match t.get(id as usize) {
        Some(k) if k.starts_with('C') => crate::format::MoneyCur::Code(k[1..].to_string()),
        Some(k) if k.starts_with('T') => crate::format::MoneyCur::Text(k[1..].to_string()),
        _ => crate::format::MoneyCur::Plain,
    }
}

/// A select list as a value: the ids and the next position.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SelList {
    pub ids: Vec<String>,
    pub pos: usize,
}

impl SelList {
    pub fn from_ids(ids: Vec<String>) -> SelList {
        SelList { ids, pos: 0 }
    }
    pub fn next_id(&mut self) -> Option<String> {
        let r = self.ids.get(self.pos).cloned();
        if r.is_some() {
            self.pos += 1;
        }
        r
    }
    pub fn remaining(&self) -> usize {
        self.ids.len().saturating_sub(self.pos)
    }
}

/// An open file: the catalog's description is kept so READ / WRITE can convert by field type.
#[derive(Clone, Debug, PartialEq)]
pub struct FileVar {
    pub name: String,
    pub ks: u32,
    pub info: Option<FileInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Unassigned,
    Str(String),
    Tag(TagKind, String),
    /// A record read from a typed file: text, with the field types so extraction can tag.
    Rec(String, Arc<Vec<FieldType>>),
    /// A **record value** (names stage 1-2): the stored positional text plus what knows its catalog names, types, id and the
    /// ETag it was read with.  `order.amount` reads it by name; `r<n>` still reads it by position.
    Record(Arc<RecMeta>, String),
    /// The value of a ref field: it prints as the id, and `.name` on it loads the record it names (file in the catalog's spelling).
    Ref(String, String),
    File(Arc<FileVar>),
    List(SelList),
    /// A sequential file open in a helper process: which helper of the run, and its handle there.
    Seq(u32, u32),
    /// An **Invalid value** (batch 2b): data that does not fit its kind, from `parse` or from reading a typed
    /// field.  It keeps its original text (`original(x)`), propagates through every operator and function, and
    /// matches no comparison.
    Invalid(String),
}

/// What a record value knows besides its text.
#[derive(Clone, Debug, PartialEq)]
pub struct RecMeta {
    pub info: Arc<FileInfo>,
    /// The id; None for `new(file)` (no id until `write ... to`).
    pub id: Option<String>,
    /// A hash of the stored text the record was read with; None while it does not exist in the file (`new`, `read_or_new` of an absent id).
    pub etag: Option<u64>,
}

impl Value {
    pub fn s(x: impl Into<String>) -> Value {
        Value::Str(x.into())
    }
    pub fn int(n: i64) -> Value {
        Value::Str(n.to_string())
    }
    pub fn bool(b: bool) -> Value {
        Value::Str(if b { "1" } else { "0" }.to_string())
    }
    /// Bytes this value holds (memory accounting).
    pub fn size(&self) -> usize {
        match self {
            Value::Str(s) | Value::Tag(_, s) | Value::Rec(s, _) | Value::Invalid(s) | Value::Record(_, s) => s.len() + 24,
            Value::Ref(f, i) => f.len() + i.len() + 24,
            Value::List(l) => 24 + l.ids.iter().map(|i| i.len() + 24).sum::<usize>(),
            _ => 16,
        }
    }
    pub fn type_code(&self) -> i64 {
        match self {
            Value::Unassigned => 0,
            Value::Str(_) | Value::Tag(..) | Value::Rec(..) | Value::Record(..) | Value::Ref(..) | Value::Invalid(_) => 5,
            Value::File(_) | Value::Seq(..) => 6,
            Value::List(_) => 11,
        }
    }
}

/// How the catalog types one field of a file (the stored form is text; this says what it means).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    Text,
    /// Stored as the digits `YYYYMMDD`.
    Date,
    /// Stored as the digits `HHMMSSCC` (CC hundredths of a second).
    Time,
    /// Stored as the digits `YYYYMMDDHHMMSSCC`, in UTC.
    DateTime,
    /// Stored with exactly `scale` decimals (`12.00`).
    Number { scale: u8 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldInfo {
    pub name: String,
    pub ty: FieldType,
    /// A checked field refuses a value that does not fit its type (`record.invalid`); an unchecked one stores it as typed.
    pub checked: bool,
}

/// What the VM needs of a catalog (the real `catalog` crate will implement this): a file name to its
/// keyspace and the typed fields by position (index 0 is field 1).
#[derive(Clone, Debug, PartialEq)]
pub struct FileInfo {
    pub name: String,
    pub keyspace: u32,
    pub fields: Vec<FieldInfo>,
    /// The shape of each field by position (list, group, ref); shorter than `fields` means "single" for the rest.
    pub shapes: Vec<FieldShape>,
    /// The computed members that have no position (a formula's answer, read when asked): name, the group a row formula belongs to,
    /// and the type of the answer.
    pub computed: Vec<(String, Option<String>, FieldType)>,
    /// How each text field compares, by position (shorter than `fields` means "by the collation"): bit 1 case-blind, bit 2 natural.
    pub folds: Vec<u8>,
    /// How each number field the catalog shows as money is shown, by position (shorter than `fields` means "not money").
    pub money: Vec<Option<MoneySpec>>,
}

/// The currency a catalog field carries (names table M10, M11): a fixed code, or the position of the single-valued text field of the
/// same record that holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct MoneySpec {
    pub code: Option<String>,
    /// The 0-based position of the currency field.
    pub from: Option<usize>,
}

/// How a field is laid out beyond its type.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldShape {
    /// A list field (`order.tags`): its values are separated by the value mark.
    pub list: bool,
    /// The group it is a column of (`lines`), in the catalog's spelling.
    pub group: Option<String>,
    /// The file a ref field points at, in the catalog's spelling.
    pub refto: Option<String>,
}

impl FileInfo {
    pub fn shape(&self, i: usize) -> FieldShape {
        self.shapes.get(i).cloned().unwrap_or_default()
    }
    /// How field `i` compares: bit 1 case-blind, bit 2 natural order; 0 for the plain collation.
    pub fn fold(&self, i: usize) -> u8 {
        self.folds.get(i).copied().unwrap_or(0)
    }
    /// The money a field shows as, when the catalog says so.
    pub fn money_of(&self, i: usize) -> Option<&MoneySpec> {
        self.money.get(i).and_then(|m| m.as_ref())
    }
}

pub trait CatalogView: Send + Sync {
    fn file(&self, name: &str) -> Option<FileInfo>;
    /// The names of the described files, for "did you mean" (empty when the catalog cannot list them).
    fn names(&self) -> Vec<String> {
        Vec::new()
    }
    /// The answer of a computed member of a record of `file` (its id, its stored text): the text and whether it is an Invalid value.
    /// None when this catalog has no such member.
    fn computed_member(&self, _file: &str, _id: &str, _record: &str, _name: &str) -> Option<Result<(String, bool), String>> {
        None
    }
    /// The first file, other than its own, that the formula of computed member `name` of `file` reads through a ref or a same-key
    /// member and that `readable` refuses: `(the file, the name followed to it)`.  None when every file it reads is readable (or this
    /// catalog has no formulas).  A formula is read with the rights of whoever reads its answer.
    fn computed_unreadable(&self, _file: &str, _name: &str, _readable: &dyn Fn(&str) -> bool) -> Option<(String, String)> {
        None
    }
    /// The same-key member `name` of a set the file `file` belongs to, for its record `id` (stored text `record`): where its partner is
    /// (round C-SK).  None when this catalog has no same-key sets; an error is a sentence.
    fn partner_ref(&self, _file: &str, _name: &str, _id: &str, _record: &str) -> Option<Result<PartnerRef, String>> {
        None
    }
}

/// Where the partner of a record is: the member's file, and the key the two share (empty: this record has no key to share).
#[derive(Clone, Debug)]
pub struct PartnerRef {
    pub file: FileInfo,
    pub key: String,
    /// The member joins by its id: the partner's id is the key.
    pub by_id: bool,
    /// The member joins by a unique field: the index to ask (its keyspace) and the entry the key makes there.
    pub index: Option<(u32, Vec<u8>)>,
}

/// A catalog held in memory: used by `wmv test` and the unit tests.
#[derive(Clone, Debug, Default)]
pub struct SimpleCatalog {
    pub files: Vec<FileInfo>,
}

impl SimpleCatalog {
    pub fn add(&mut self, name: &str, fields: Vec<FieldInfo>) -> u32 {
        let ks = limits::FIRST_FILE_NUMBER + self.files.len() as u32;
        self.files.push(FileInfo { name: name.to_ascii_lowercase(), keyspace: ks, fields, shapes: Vec::new(), computed: Vec::new(), folds: Vec::new(), money: Vec::new() });
        ks
    }
}

impl SimpleCatalog {
    /// A file whose fields also have shapes (lists, groups, refs): `shapes` by field position.
    pub fn add_shaped(&mut self, name: &str, fields: Vec<FieldInfo>, shapes: Vec<FieldShape>) -> u32 {
        let ks = limits::FIRST_FILE_NUMBER + self.files.len() as u32;
        self.files.push(FileInfo { name: name.to_ascii_lowercase(), keyspace: ks, fields, shapes, computed: Vec::new(), folds: Vec::new(), money: Vec::new() });
        ks
    }
}

impl CatalogView for SimpleCatalog {
    fn file(&self, name: &str) -> Option<FileInfo> {
        let n = name.to_ascii_lowercase();
        self.files.iter().find(|f| f.name == n).cloned()
    }
    fn names(&self) -> Vec<String> {
        self.files.iter().map(|f| f.name.clone()).collect()
    }
}

/// A matrix: element 0 is the overflow element and is not counted in the dimensions.
#[derive(Clone, Debug, PartialEq)]
pub struct Mat {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<Value>,
}

impl Mat {
    pub fn new(rows: usize, cols: usize) -> Mat {
        let n = if cols == 0 { rows + 1 } else { rows * cols + 1 };
        Mat { rows, cols, data: vec![Value::Unassigned; n] }
    }
    pub fn index(&self, i: i64, j: i64) -> Option<usize> {
        if self.cols == 0 {
            if i >= 0 && (i as usize) <= self.rows && j <= 0 {
                return Some(i as usize);
            }
            None
        } else {
            if i >= 1 && (i as usize) <= self.rows && j >= 1 && (j as usize) <= self.cols {
                return Some((i as usize - 1) * self.cols + (j as usize - 1) + 1);
            }
            None
        }
    }
}
