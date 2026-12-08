// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Run-time values and the stub catalog interface.
//!
//! Plain values are strings (numbers keep E2's canonical text and are parsed to exact decimals by
//! each operation); a value read from a typed field of a catalog carries a **tag** (design
//! section 7) that forbids the conversions and comparisons SD allowed silently.

use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagKind {
    Date,
    Time,
    DateTime,
    /// A decimal with a fixed scale.
    Dec(u8),
    /// A decimal read from a field the catalog shows as money (names table M10): its scale and the currency it resolved to for THIS
    /// record or row, held IN the value (no table, no limit).  It is a `Dec` in every other respect; `format(x)` with no format named
    /// writes it as money.
    Money(u8, Arc<crate::format::MoneyCur>),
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
    pub fn name(&self) -> &'static str {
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

/// A select list as a value: the ids and the next position.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SelList {
    pub ids: Vec<String>,
    pub pos: usize,
    /// A walk over a file (`for each`) keeps the id of the file it began on (DF-15 P3): a file dropped and made again under the name
    /// is another file.
    pub file_id: Option<String>,
}

impl SelList {
    pub fn from_ids(ids: Vec<String>) -> SelList {
        SelList { ids, pos: 0, file_id: None }
    }
    pub fn of_file(ids: Vec<String>, file_id: String) -> SelList {
        SelList { ids, pos: 0, file_id: Some(file_id) }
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
    /// The catalog generation this description was taken at (DF-8, V1): at a later generation it is looked up again before use.
    pub gen: u64,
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
    /// A group (or one row of it) with what its read decided besides its text: the currency each money member was read with.  It
    /// lives only in a variable and between the few operations that read a member, an element or a loop of it; every other
    /// operation sees the plain value (`Vm::pop` strips it), so it is never printed, joined, compared, walked or written.
    Noted(Arc<Notes>, Box<Value>),
}

/// The currencies a group read decided, apart from the text of its rows.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Notes {
    /// True for one row, false for a group (its rows in order) or for a column.
    pub one: bool,
    /// True for a group's column read as a list: `rows[i]` is the note of element i (one member).
    pub col: bool,
    /// For each row (or element, or loop row): its money members.
    pub rows: Vec<RowNotes>,
}

/// One row's notes: each money member's name (the catalog's spelling), its places and the currency THIS row was read with.
pub type RowNotes = Vec<(String, u8, Arc<crate::format::MoneyCur>)>;

impl Value {
    /// The value without its notes.
    pub fn strip(self) -> Value {
        match self {
            Value::Noted(_, v) => v.strip(),
            other => other,
        }
    }
}

/// What a record value knows besides its text.
#[derive(Clone, Debug, PartialEq)]
pub struct RecMeta {
    pub info: Arc<FileInfo>,
    /// The id; None for `new(file)` (no id until `write ... to`).
    pub id: Option<String>,
    /// A hash of the stored text the record was read with; None while it does not exist in the file (`new`, `read_or_new` of an absent id).
    pub etag: Option<u64>,
    /// The catalog generation `info` was taken at (DF-8, V1).
    pub gen: u64,
}

impl Value {
    /// The KEEP marker (DF-53): what a call hands back for a parameter that goes by value, so the caller's store drops it and the
    /// variable keeps its value.  A sequential-file handle no helper can have (both numbers at their largest) stands for it; it is
    /// never a value a program holds.
    pub fn keep() -> Value {
        Value::Seq(u32::MAX, u32::MAX)
    }
    pub fn is_keep(&self) -> bool {
        matches!(self, Value::Seq(u32::MAX, u32::MAX))
    }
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
            Value::Noted(n, v) => v.size() + n.rows.iter().map(|r| 24 + r.iter().map(|(a, _, _)| a.len() + 64).sum::<usize>()).sum::<usize>(),
            _ => 16,
        }
    }
    pub fn type_code(&self) -> i64 {
        match self {
            Value::Unassigned => 0,
            Value::Str(_) | Value::Tag(..) | Value::Rec(..) | Value::Record(..) | Value::Ref(..) | Value::Invalid(_) => 5,
            Value::File(_) | Value::Seq(..) => 6,
            Value::List(_) => 11,
            Value::Noted(_, v) => v.type_code(),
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
    /// Which fields are encrypted, by position (shorter than `fields` means "not encrypted").  A run that holds no field key (the command
    /// line) reads them as the mask and cannot set or change them (DF-4).
    pub encrypted: Vec<bool>,
    /// The file's id (`row.id`, empty for a file made before ids): a file dropped and made again under the name has another (DF-8, V2a).
    pub file_id: String,
}

/// What an encrypted field reads as where no field key is held: the mask the API shows a reader without the decrypt right.
pub const MASK: &str = "***";

/// The currency a catalog field carries (names table M10, M11): a fixed code, or the position of the single-valued text field of the
/// same record that holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct MoneySpec {
    pub code: Option<String>,
    /// The 0-based position of the currency field.
    pub from: Option<usize>,
    /// For a column of a group: the 0-based position of the currency field when it is a column of the SAME group (each row follows
    /// its own currency); `from` then names a single-valued field of the record, which every row follows.
    pub row_from: Option<usize>,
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
    /// Is field `i` encrypted?
    pub fn is_encrypted(&self, i: usize) -> bool {
        self.encrypted.get(i).copied().unwrap_or(false)
    }
    /// Does the file have an encrypted field?
    pub fn has_encrypted(&self) -> bool {
        self.encrypted.iter().any(|e| *e)
    }
    /// What a field's stored text reads as with no key: each value that is there becomes the mask, each empty one stays empty.
    pub fn masked_field(stored: &str) -> String {
        stored.split('\u{1e}').map(|v| if v.is_empty() { "" } else { MASK }).collect::<Vec<_>>().join("\u{1e}")
    }
    /// What encrypted field `i` of the stored record `rec` reads as with no key: every value is the mask.  A member of a GROUP reads as
    /// one mask for EACH ROW of its group (clarification 22) - the API seals a multi-valued field as one token, so the row count is the
    /// group's other members' (the largest), never the token's.
    pub fn masked_member(&self, rec: &str, i: usize) -> String {
        let raw = text::darray::extract(rec, i as i64 + 1, 0, 0);
        if raw.is_empty() {
            return String::new();
        }
        let own = raw.split('\u{1e}').count();
        let rows = match self.shape(i).group {
            Some(g) => (0..self.fields.len())
                .filter(|j| *j != i && !self.is_encrypted(*j) && self.shape(*j).group.is_some_and(|h| h.eq_ignore_ascii_case(&g)))
                .map(|j| {
                    let t = text::darray::extract(rec, j as i64 + 1, 0, 0);
                    if t.is_empty() { 0 } else { t.split('\u{1e}').count() }
                })
                .max()
                .unwrap_or(0)
                .max(own),
            None => own,
        };
        // (separate tokens that are already masks, or empty rows, keep their own count and their empty rows)
        if own == rows || own > 1 {
            return Self::masked_field(raw);
        }
        vec![MASK; rows].join("\u{1e}")
    }
    /// A record's stored text as a run without the field key sees it: every encrypted field is the mask (DF-4).
    pub fn shield(&self, rec: &str) -> String {
        if !self.has_encrypted() {
            return rec.to_string();
        }
        let mut out = rec.to_string();
        for (i, e) in self.encrypted.iter().enumerate() {
            if !*e {
                continue;
            }
            let x = text::darray::extract(&out, i as i64 + 1, 0, 0).to_string();
            if x.is_empty() {
                continue;
            }
            if let Ok(t) = text::darray::replace(&out, i as i64 + 1, 0, 0, &self.masked_member(&out, i)) {
                out = t;
            }
        }
        out
    }
    /// The encrypted fields of a record text a program wants to store: each one's new text, with the field emptied in `rec` so the
    /// type checks of the other fields never meet the mask.
    pub fn take_sealed(&self, rec: &mut String) -> Vec<(usize, String)> {
        let mut held = Vec::new();
        for (i, e) in self.encrypted.iter().enumerate() {
            if !*e {
                continue;
            }
            let x = text::darray::extract(rec, i as i64 + 1, 0, 0).to_string();
            if x.is_empty() {
                continue;
            }
            if let Ok(t) = text::darray::replace(rec, i as i64 + 1, 0, 0, "") {
                *rec = t;
            }
            held.push((i, x));
        }
        held
    }
    /// The encrypted fields, held against the stored record `cur` (None: the record is new): a field left as it was read (the mask, or
    /// the stored text itself) keeps its stored seal; one that is set or changed is refused naming it.  Returns the stored text of each
    /// field to put back.
    /// `cur_plain` is the stored record in the form `new_rec` is in (its plain fields normalised as a write normalises them), so an
    /// unchanged group whose stored text is not in that form is compared like with like; None: `cur` as it is.
    pub fn check_sealed(&self, held: &[(usize, String)], cur: Option<&str>, cur_plain: Option<&str>, new_rec: &str) -> Result<Vec<(usize, String)>, String> {
        let mut back = Vec::new();
        // a group with an encrypted member (clarification 22, decided 5 Dec 2026 after the security review): the sealed values belong to
        // their rows, and no way of building a record can prove a row is still itself - so it is judged HERE, once, against the stored
        // record: every member of such a group (plain and encrypted, every row, the row count) must be exactly as stored
        let trim = |s: &str| s.trim_end_matches('\u{1e}').to_string();
        for (i, e) in self.encrypted.iter().enumerate() {
            let Some(g) = self.shape(i).group.filter(|_| *e) else { continue };
            let members: Vec<usize> = (0..self.fields.len()).filter(|j| self.shape(*j).group.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&g))).collect();
            // (a group is judged once: at its first encrypted member)
            if members.iter().copied().find(|j| self.is_encrypted(*j)) != Some(i) {
                continue;
            }
            for j in members.iter().copied().filter(|j| !self.is_encrypted(*j)) {
                let now = text::darray::extract(new_rec, j as i64 + 1, 0, 0);
                let was = cur_plain.or(cur).map(|c| text::darray::extract(c, j as i64 + 1, 0, 0)).unwrap_or("");
                if now == was {
                    continue;
                }
                if trim(now) != trim(was) {
                    let name = self.fields[i].name.clone();
                    return Err(format!("{} of {} is an encrypted field and this run holds no key for it: {} of the group {} is not as stored, and a sealed value stays with its row, so nothing was written (a group with an encrypted member changes through the API as a person who may decrypt it)", name, self.name, self.fields[j].name, g));
                }
                // only trailing empty values differ (a padded column): the value is the same as stored (`was` is the stored value in normal form, so only its spelling can differ, and only for a single value)
                back.push((j, was.to_string()));
            }
        }
        for (i, e) in self.encrypted.iter().enumerate() {
            if !*e {
                continue;
            }
            let now = held.iter().find(|(h, _)| *h == i).map(|(_, x)| x.as_str()).unwrap_or("");
            let was = cur.map(|c| text::darray::extract(c, i as i64 + 1, 0, 0).to_string()).unwrap_or_default();
            if now == was || (!was.is_empty() && cur.is_some_and(|c| trim(now) == trim(&self.masked_member(c, i)))) {
                if !was.is_empty() {
                    back.push((i, was));
                }
                continue;
            }
            let name = self.fields.get(i).map_or_else(|| format!("field {}", i + 1), |f| f.name.clone());
            return Err(format!("{} of {} is an encrypted field and this run holds no key for it: command-line BASIC reads it as {} and cannot set or change it, so nothing was written (change it through the API as a person who may decrypt it)", name, self.name, MASK));
        }
        Ok(back)
    }
}

pub trait CatalogView: Send + Sync {
    fn file(&self, name: &str) -> Option<FileInfo>;
    /// The names of the described files, for "did you mean" (empty when the catalog cannot list them).
    fn names(&self) -> Vec<String> {
        Vec::new()
    }
    /// The catalog's generation: it moves whenever the catalog is installed again (a change was made); a run's cached views of files
    /// are as current as the generation they were taken at (DF-8, V2).  A catalog that never changes answers 0.
    fn generation(&self) -> u64 {
        0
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
        self.files.push(FileInfo { name: name.to_ascii_lowercase(), keyspace: ks, fields, shapes: Vec::new(), computed: Vec::new(), folds: Vec::new(), money: Vec::new(), encrypted: Vec::new(), file_id: String::new() });
        ks
    }
}

impl SimpleCatalog {
    /// A file whose fields also have shapes (lists, groups, refs): `shapes` by field position.
    pub fn add_shaped(&mut self, name: &str, fields: Vec<FieldInfo>, shapes: Vec<FieldShape>) -> u32 {
        let ks = limits::FIRST_FILE_NUMBER + self.files.len() as u32;
        self.files.push(FileInfo { name: name.to_ascii_lowercase(), keyspace: ks, fields, shapes, computed: Vec::new(), folds: Vec::new(), money: Vec::new(), encrypted: Vec::new(), file_id: String::new() });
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
