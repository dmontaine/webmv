// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The settings registry (`cleanroom/shared/settings-design.md`): ONE table in code that says what
//! every setting of WebMV is - its name, its scope (`system` or `database`), its type, the value it is
//! delivered with, the values it may take, the direction that is TIGHTER, whether an audit entry may
//! show its value, and what it means - and the one record each scope keeps of the values that differ
//! from the delivered ones.
//!
//! Everything that names a setting is made from this table: the studio's Settings page, the API (and
//! its OpenAPI), `wmv settings`, the audit entry of a change, the export and apply files
//! (`settings/1`, `export`), the move from storage format 1 (`legacy`) and the table in the
//! documentation (`docs_table`).  A name that is not here is refused, with the nearest name; a value
//! that does not parse or lies outside its range is refused - never a silent default.
//!
//! The records:
//!
//! - `SYS_SETTINGS` (system database), key `settings`: `{"tfmd":"settings/1","scope":"system","overrides":{...}}`
//! - `DB_SETTINGS` (every database), key `settings`: `{"tfmd":"settings/1","scope":"database","overrides":{...}}`
//!   (the key `"tfmd"` is a historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable)
//!
//! A record holds only the values that differ from the delivered ones: setting a setting to its
//! delivered value removes it.  The state of the sign-in lock-out, of elevation and of the
//! second-factor steps is not configuration and has its own records (`state`).

pub mod egress;
pub mod export;
pub mod legacy;
pub mod state;

use std::collections::BTreeMap;
use text::json::{self, Json};

/// Where a setting applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// The whole installation: kept in the system database.
    System,
    /// One database: kept in that database.
    Database,
}

impl Scope {
    pub fn word(self) -> &'static str {
        match self {
            Scope::System => "system",
            Scope::Database => "database",
        }
    }
}

/// How a setting's value is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    None,
    /// An AI provider's name, or empty for none.
    ProviderName,
    /// The plain-http loopback address an https provider is reached through.
    EgressBase,
    /// A JSON list of `{"queue":..,"name":..}` printers.
    Printers,
    /// The address people reach WebMV at: `https://HOST[:PORT]` (or plain `http://` to a loopback address), no path; empty for none.
    PublicUrl,
    /// A JSON list of exact origins (`https://shop.example.com`), no wildcard, no `null`.
    Origins,
    /// A time of day, `HH:MM` (24 hours).
    TimeOfDay,
    /// `all`, or a comma-separated list of database names (the system database is always backed up, last).
    BackupScope,
    /// An absolute path (the folder an off-site copy is made in), or empty for none; whether it is a folder made ready by
    /// `wmv backup offsite init` is the system's to check.
    OffsiteFolder,
    /// A locale tag (BCP 47) that has a table: `en-US`, `de-CH` (names table L1, L3); kept in its canonical form.
    Locale,
}

/// The type of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Seconds { min: u64, max: u64 },
    Count { min: u64, max: u64 },
    /// A whole number in the range, or the word `auto` (the delivered value: WebMV works the number out from the machine).
    /// `auto` is `Value::Text("auto")`; a pin is `Value::Num`.
    CountAuto { min: u64, max: u64 },
    Bytes { min: u64, max: u64 },
    Bool,
    Choice(&'static [&'static str]),
    TimeZone,
    Text { max: usize, check: Check },
}

impl Ty {
    /// The word for the type, as the documentation and the API say it.
    pub fn word(&self) -> &'static str {
        match self {
            Ty::Seconds { .. } => "seconds",
            Ty::Count { .. } => "count",
            Ty::CountAuto { .. } => "count or auto",
            Ty::Bytes { .. } => "bytes",
            Ty::Bool => "boolean",
            Ty::Choice(_) => "choice",
            Ty::TimeZone => "time zone",
            Ty::Text { .. } => "text",
        }
    }
}

/// Which direction is the TIGHTER one: a change that way narrows what WebMV allows; the other way
/// loosens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tighter {
    /// A smaller number is tighter.
    Lower,
    /// A larger number is tighter.
    Higher,
    /// Off (false) is tighter.
    Off,
    /// On (true) is tighter.
    On,
    /// Empty text is tighter: naming something opens it.
    Empty,
    /// A choice: the LATER one in the list is tighter.
    Later,
    /// Neither direction is a matter of security (a time zone).
    Neither,
}

impl Tighter {
    pub fn word(self) -> &'static str {
        match self {
            Tighter::Lower => "lower",
            Tighter::Higher => "higher",
            Tighter::Off => "off",
            Tighter::On => "on",
            Tighter::Empty => "empty",
            Tighter::Later => "later",
            Tighter::Neither => "neither",
        }
    }
}

/// The value a setting is delivered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dflt {
    Num(u64),
    Bool(bool),
    Text(&'static str),
}

/// A value of a setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Num(u64),
    Bool(bool),
    Text(String),
}

impl Value {
    /// The text a person types and a document shows: a number in digits, `true` or `false`, text as it is.
    pub fn to_text(&self) -> String {
        match self {
            Value::Num(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Text(t) => t.clone(),
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Value::Num(n) => Json::Num(n.to_string()),
            Value::Bool(b) => Json::Bool(*b),
            Value::Text(t) => Json::Str(t.clone()),
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// How a change reads against what WebMV was delivered to allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Tighter,
    Looser,
    /// Not a matter of security, or no change.
    Neither,
}

impl Direction {
    pub fn word(self) -> &'static str {
        match self {
            Direction::Tighter => "tighter",
            Direction::Looser => "looser",
            Direction::Neither => "neither tighter nor looser",
        }
    }
}

/// The security profiles (names table P1): the system's starting values and bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityProfile {
    Learning,
    Standard,
    Regulated,
}

impl SecurityProfile {
    pub fn word(self) -> &'static str {
        match self {
            SecurityProfile::Learning => "learning",
            SecurityProfile::Standard => "standard",
            SecurityProfile::Regulated => "regulated",
        }
    }

    /// The profile a stored or typed name means, or None for a name this build does not know.
    pub fn from_word(w: &str) -> Option<SecurityProfile> {
        match w {
            "learning" => Some(SecurityProfile::Learning),
            "standard" => Some(SecurityProfile::Standard),
            "regulated" => Some(SecurityProfile::Regulated),
            _ => None,
        }
    }

    /// The column of this profile in P1: the way of use is "not yet declared", read as the internet.
    pub fn column(self) -> Column {
        match self {
            SecurityProfile::Learning => Column::LearningInternet,
            SecurityProfile::Standard => Column::Standard,
            SecurityProfile::Regulated => Column::Regulated,
        }
    }
}

/// One column of the by-profile table: a profile (and for learning, a way of use).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    LearningThisComputer,
    LearningLocalNetwork,
    LearningInternet,
    Standard,
    Regulated,
}

impl Column {
    pub const ALL: [Column; 5] = [Column::LearningThisComputer, Column::LearningLocalNetwork, Column::LearningInternet, Column::Standard, Column::Regulated];

    pub fn index(self) -> usize {
        match self {
            Column::LearningThisComputer => 0,
            Column::LearningLocalNetwork => 1,
            Column::LearningInternet => 2,
            Column::Standard => 3,
            Column::Regulated => 4,
        }
    }

    /// The key the registry route and the documents use (`learning_this_computer` ...).
    pub fn key(self) -> &'static str {
        match self {
            Column::LearningThisComputer => "learning_this_computer",
            Column::LearningLocalNetwork => "learning_local_network",
            Column::LearningInternet => "learning_internet",
            Column::Standard => "standard",
            Column::Regulated => "regulated",
        }
    }

    /// The profile's name and the way of use, as a sentence says it: `learning on the internet`.
    pub fn phrase(self) -> &'static str {
        match self {
            Column::LearningThisComputer => "learning on this computer",
            Column::LearningLocalNetwork => "learning on the local network",
            Column::LearningInternet => "learning on the internet",
            Column::Standard => "standard on the internet",
            Column::Regulated => "regulated on the internet",
        }
    }

    /// The profile's name alone (`learning`).
    pub fn profile_word(self) -> &'static str {
        match self {
            Column::Standard => "standard",
            Column::Regulated => "regulated",
            _ => "learning",
        }
    }
}

/// A by-profile setting's value and bound in one column.  The bound is the loosest value the administrator may choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColVal {
    pub value: u64,
    pub bound: u64,
}

/// Whether a setting differs by profile: yes (a value and a bound per column), no, or later (by profile in the design, not yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByProfile {
    No,
    /// Columns in the order of `Column::ALL`.
    Yes([ColVal; 5]),
    /// By profile in the design, in the named round.
    Later(&'static str),
}

/// One setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Def {
    pub by_profile: ByProfile,
    pub name: &'static str,
    pub scope: Scope,
    pub ty: Ty,
    pub default: Dflt,
    pub tighter: Tighter,
    /// True when an audit entry may show the value; false shows `(secret changed)`.
    pub shown: bool,
    /// What the number counts (`days`, `records`...), for a person; empty for none.
    pub unit: &'static str,
    /// What turning this loosening on opens, in one sentence; empty for a setting that opens nothing.
    pub opens: &'static str,
    /// One line: what the setting is.
    pub meaning: &'static str,
}

impl Def {
    /// The catalog code of the setting's words: `<code>.label`, `<code>.help` (and `<code>.onmeans`
    /// for one that opens something) in the studio's catalog.
    pub fn code(&self) -> String {
        format!("setting.{}", self.name)
    }

    pub fn default_value(&self) -> Value {
        match self.default {
            Dflt::Num(n) => Value::Num(n),
            Dflt::Bool(b) => Value::Bool(b),
            Dflt::Text(t) => Value::Text(t.to_string()),
        }
    }

    pub fn is_default(&self, v: &Value) -> bool {
        *v == self.default_value()
    }

    /// True when the setting has a value and a bound per column (`by_profile` yes).
    pub fn is_by_profile(&self) -> bool {
        matches!(self.by_profile, ByProfile::Yes(_))
    }

    /// The value and the bound of `c`, for a by-profile setting.
    pub fn column(&self, c: Column) -> Option<ColVal> {
        match self.by_profile {
            ByProfile::Yes(cols) => Some(cols[c.index()]),
            _ => None,
        }
    }

    /// `v` held to the bound of `c` (a looser value reads as the bound); None when the setting is not by profile or `v` is no number.
    pub fn hold(&self, c: Column, v: &Value) -> Option<Value> {
        let (cv, n) = (self.column(c)?, v.as_u64()?);
        Some(Value::Num(match self.tighter {
            Tighter::Higher => n.max(cv.bound),
            _ => n.min(cv.bound),
        }))
    }

    /// True when `n` is beyond the bound of `c` (looser than it).
    pub fn beyond_bound(&self, c: Column, n: u64) -> bool {
        match (self.column(c), self.tighter) {
            (Some(cv), Tighter::Higher) => n < cv.bound,
            (Some(cv), _) => n > cv.bound,
            _ => false,
        }
    }

    /// The range of the current column for the registry route: the bound on one side, the type's other end on the other.
    pub fn column_range(&self, c: Column) -> Option<(u64, u64)> {
        let cv = self.column(c)?;
        let (tmin, tmax) = match self.ty {
            Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::Bytes { min, max } => (min, max),
            _ => return None,
        };
        Some(match self.tighter {
            Tighter::Higher => (cv.bound, tmax),
            _ => (tmin, cv.bound),
        })
    }

    /// What the allowed values are, in a few words.
    pub fn allowed(&self) -> String {
        if let (Some(cv), Ty::Seconds { min, max } | Ty::Count { min, max }) = (self.column(Column::Standard), &self.ty) {
            // a by-profile setting: the standard column's range, and a note where a learning column reaches further
            let (lo, hi) = match self.tighter {
                Tighter::Higher => (cv.bound, *max),
                _ => (*min, cv.bound),
            };
            let reach: Vec<&str> = [Column::LearningThisComputer, Column::LearningLocalNetwork]
                .iter()
                .filter(|c| self.column(**c).is_some_and(|x| x.bound != cv.bound && self.beyond_bound(Column::Standard, x.bound)))
                .map(|c| if *c == Column::LearningThisComputer { "this computer" } else { "a local network" })
                .collect();
            if !reach.is_empty() && lo != *min && self.tighter == Tighter::Higher {
                let loosest = self.column(Column::LearningThisComputer).map_or(*min, |x| x.bound);
                return format!("{} to {} ({} under learning on {})", lo, hi, loosest, reach.join(" or "));
            }
            return format!("{} to {}", lo, hi);
        }
        match &self.ty {
            Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::Bytes { min, max } => format!("{} to {}", min, max),
            Ty::CountAuto { min, max } => format!("auto, or {} to {}", min, max),
            Ty::Bool => "true or false".to_string(),
            Ty::Choice(c) => c.join(", "),
            Ty::TimeZone => "UTC, an offset such as +02:00, or a zone name such as Europe/Paris".to_string(),
            Ty::Text { max, check } => match check {
                Check::ProviderName => format!("the name of a provider, or empty for none (at most {} characters)", max),
                Check::EgressBase => "a plain http address on this machine, such as http://127.0.0.1:8180".to_string(),
                Check::Printers => format!("a JSON list of {{\"queue\":..,\"name\":..}}, at most {} printers", PRINTERS_MAX),
                Check::PublicUrl => "https://HOST or https://HOST:PORT with no path (plain http only to 127.0.0.1, [::1] or localhost), or empty for none".to_string(),
                Check::Origins => "a JSON list of exact origins such as [\"https://shop.example.com\"] (no wildcard, no null), or [] for none".to_string(),
                Check::TimeOfDay => "a time of day as HH:MM, 00:00 to 23:59, in the server's time zone".to_string(),
                Check::BackupScope => "all, or database names separated by commas (the system database is always included)".to_string(),
                Check::OffsiteFolder => "the full path of a folder made ready by `wmv backup offsite init`, or empty for off".to_string(),
                Check::Locale => "a locale tag with a table, such as en-US, en-GB, de-CH or ja-JP (`wmv locales` lists them)".to_string(),
                Check::None => format!("text of at most {} characters", max),
            },
        }
    }

    fn range_error(&self) -> String {
        match &self.ty {
            Ty::Seconds { min, max } => format!("{} is a whole number of seconds, {} to {}", self.name, min, max),
            Ty::Count { min, max } => format!("{} is a whole number{}, {} to {}", self.name, if self.unit.is_empty() { String::new() } else { format!(" of {}", self.unit) }, min, max),
            Ty::Bytes { min, max } => format!("{} is a whole number of bytes, {} to {}", self.name, min, max),
            Ty::CountAuto { min, max } => format!("{} is auto, or a whole number{}, {} to {}", self.name, if self.unit.is_empty() { String::new() } else { format!(" of {}", self.unit) }, min, max),
            _ => format!("{}: {}", self.name, self.allowed()),
        }
    }

    /// Reads the text a person typed.  Err says what is wrong; nothing falls back to a default.
    pub fn parse(&self, text: &str) -> Result<Value, String> {
        match &self.ty {
            Ty::Seconds { min, max } | Ty::Count { min, max } | Ty::Bytes { min, max } => {
                if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) || text.len() > 19 {
                    return Err(self.range_error());
                }
                let n: u64 = text.parse().map_err(|_| self.range_error())?;
                if n < *min || n > *max {
                    return Err(self.range_error());
                }
                Ok(Value::Num(n))
            }
            Ty::CountAuto { min, max } => {
                if text == "auto" {
                    return Ok(Value::Text("auto".to_string()));
                }
                if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) || text.len() > 19 {
                    return Err(self.range_error());
                }
                let n: u64 = text.parse().map_err(|_| self.range_error())?;
                if n < *min || n > *max {
                    return Err(self.range_error());
                }
                Ok(Value::Num(n))
            }
            Ty::Bool => match text.to_ascii_lowercase().as_str() {
                "true" | "on" | "yes" | "1" => Ok(Value::Bool(true)),
                "false" | "off" | "no" | "0" => Ok(Value::Bool(false)),
                _ => Err(format!("{} is true or false", self.name)),
            },
            Ty::Choice(c) => {
                if c.contains(&text) {
                    Ok(Value::Text(text.to_string()))
                } else {
                    Err(format!("{} is one of: {}", self.name, c.join(", ")))
                }
            }
            Ty::TimeZone => match oslayer::tz::Zone::parse(text) {
                Some(z) => Ok(Value::Text(z.name())),
                None => Err(format!("{} is not a time zone: use UTC, an offset such as +02:00 or -05:30, or a name from the system's zone database such as Europe/Paris", text)),
            },
            Ty::Text { max, check } => {
                if text.chars().count() > *max {
                    return Err(format!("{} is at most {} characters", self.name, max));
                }
                if text.chars().any(|c| c.is_control()) {
                    return Err(format!("{} is plain text with no control character", self.name));
                }
                match check {
                    Check::None => Ok(Value::Text(text.to_string())),
                    Check::ProviderName => {
                        if text.is_empty() || valid_name(text) {
                            Ok(Value::Text(text.to_string()))
                        } else {
                            Err(format!("{} is the name of a provider (lower-case letters, digits, '_', '-' and '.'), or empty for none", self.name))
                        }
                    }
                    Check::EgressBase => egress::check(text).map(|_| Value::Text(text.trim_end_matches('/').to_string())),
                    Check::Printers => check_printers(text).map(Value::Text),
                    Check::PublicUrl => check_public_url(text).map(Value::Text),
                    Check::Origins => check_origins(text).map(Value::Text),
                    Check::Locale => match locales::resolve(text) {
                        Ok(l) => Ok(Value::Text(l.tag)),
                        Err(e) => Err(format!("{} is a locale tag with a table, such as en-US or de-CH: {}", self.name, e.message)),
                    },
                    Check::TimeOfDay => {
                        let ok = text.len() == 5 && text.as_bytes()[2] == b':' && text[..2].bytes().all(|b| b.is_ascii_digit()) && text[3..].bytes().all(|b| b.is_ascii_digit()) && text[..2].parse::<u32>().is_ok_and(|h| h < 24) && text[3..].parse::<u32>().is_ok_and(|m| m < 60);
                        if ok {
                            Ok(Value::Text(text.to_string()))
                        } else {
                            Err(format!("{} is a time of day as HH:MM (00:00 to 23:59), for example 03:30", self.name))
                        }
                    }
                    Check::OffsiteFolder => {
                        if text.is_empty() || (text.starts_with('/') && !text.contains('\0') && !text.contains('\n')) {
                            Ok(Value::Text(text.to_string()))
                        } else {
                            Err(format!("{} is the full path of a folder made ready by `wmv backup offsite init` (it starts with /), or empty for off", self.name))
                        }
                    }
                    Check::BackupScope => {
                        let names: Vec<&str> = text.split(',').map(str::trim).collect();
                        let ok = text == "all" || (!names.is_empty() && names.iter().all(|n| (valid_name(n) || *n == "system") && !n.is_empty()));
                        if ok {
                            Ok(Value::Text(if text == "all" { "all".to_string() } else { names.join(",") }))
                        } else {
                            Err(format!("{} is all, or database names separated by commas (lower-case letters, digits, '_', '-' and '.')", self.name))
                        }
                    }
                }
            }
        }
    }

    /// Reads a value of a JSON document: a number for a count, a boolean for a switch, text otherwise.
    pub fn from_json(&self, j: &Json) -> Result<Value, String> {
        match (&self.ty, j) {
            (Ty::CountAuto { .. }, Json::Num(n)) => self.parse(n),
            (Ty::CountAuto { .. }, Json::Str(s)) => self.parse(s),
            (Ty::CountAuto { .. }, _) => Err(format!("{} is a number, or the word auto", self.name)),
            (Ty::Seconds { .. } | Ty::Count { .. } | Ty::Bytes { .. }, Json::Num(n)) => self.parse(n),
            (Ty::Seconds { .. } | Ty::Count { .. } | Ty::Bytes { .. }, _) => Err(format!("{} is a number", self.name)),
            (Ty::Bool, Json::Bool(b)) => Ok(Value::Bool(*b)),
            (Ty::Bool, _) => Err(format!("{} is true or false", self.name)),
            (_, Json::Str(s)) => self.parse(s),
            _ => Err(format!("{} is text", self.name)),
        }
    }

    /// Which way a change from `old` to `new` goes against the delivered security.
    pub fn direction(&self, old: &Value, new: &Value) -> Direction {
        if old == new {
            return Direction::Neither;
        }
        let up = |a: bool| if a { Direction::Tighter } else { Direction::Looser };
        match (self.tighter, old, new) {
            (Tighter::Lower, Value::Num(o), Value::Num(n)) => up(n < o),
            (Tighter::Higher, Value::Num(o), Value::Num(n)) => up(n > o),
            (Tighter::Off, Value::Bool(o), Value::Bool(n)) => up(!*n && *o),
            (Tighter::On, Value::Bool(o), Value::Bool(n)) => up(*n && !*o),
            (Tighter::Later, Value::Text(o), Value::Text(n)) => match self.ty {
                Ty::Choice(c) => match (c.iter().position(|x| x == o), c.iter().position(|x| x == n)) {
                    (Some(a), Some(b)) => up(b > a),
                    _ => Direction::Neither,
                },
                _ => Direction::Neither,
            },
            (Tighter::Empty, Value::Text(o), Value::Text(n)) => match (o.is_empty(), n.is_empty()) {
                (false, true) => Direction::Tighter,
                (true, false) => Direction::Looser,
                _ => Direction::Neither,
            },
            _ => Direction::Neither,
        }
    }
}

/// The most printers a database may name.
pub const PRINTERS_MAX: usize = limits::PRINTERS;

/// A database or provider name: 1 to 64 characters, lower-case letters, digits, `_`, `-` and `.`, the
/// first a letter or digit.
pub fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty() && b.len() <= limits::ACCOUNT_NAME_CHARS && b[0].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-' | b'.'))
}

/// A CUPS queue name: letters, digits, `_`, `-` and `.` (not first), up to 127.
pub fn valid_queue(q: &str) -> bool {
    !q.is_empty() && q.len() <= limits::QUEUE_NAME_CHARS && !q.starts_with('.') && q.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// A printer's display name: 1 to 64 characters, no control character, no space at either end.
pub fn valid_printer_name(n: &str) -> bool {
    let t = n.trim();
    !t.is_empty() && t == n && n.chars().count() <= limits::PRINTER_NAME_CHARS && !n.chars().any(char::is_control)
}

/// Err unless `text` is a JSON list of printers; Ok is the list written in the one canonical way.
fn check_printers(text: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("report_printers is a JSON list of {{\"queue\":..,\"name\":..}}: {}", why));
    let Ok(Json::Arr(items)) = json::parse(text) else { return bad("it is not a list") };
    if items.len() > PRINTERS_MAX {
        return bad(&format!("at most {} printers", PRINTERS_MAX));
    }
    let mut out = Vec::new();
    let mut queues: Vec<String> = Vec::new();
    for it in &items {
        let Json::Obj(m) = it else { return bad("an item is not an object") };
        let get = |k: &str| m.iter().find(|(n, _)| n == k).and_then(|(_, v)| if let Json::Str(s) = v { Some(s.clone()) } else { None });
        let (Some(q), Some(n)) = (get("queue"), get("name")) else { return bad("each item has a queue and a name, both text") };
        if m.len() != 2 {
            return bad("each item has a queue and a name and nothing else");
        }
        if !valid_queue(&q) {
            return bad(&format!("{:?} is not a CUPS queue name (letters, digits, _ - and . up to 127)", q));
        }
        if !valid_printer_name(&n) {
            return bad("a display name is 1 to 64 characters, with no control character and no space at either end");
        }
        if queues.contains(&q) {
            return bad(&format!("the queue {} is named twice", q));
        }
        queues.push(q.clone());
        out.push(Json::Obj(vec![("queue".to_string(), Json::Str(q)), ("name".to_string(), Json::Str(n))]));
    }
    Ok(Json::Arr(out).to_text())
}

/// The host part of a URL authority: `host`, `host:port` or `[v6]` / `[v6]:port`; Err says what is wrong.  The port, when there is one, is 1 to 65535.
fn check_authority(a: &str) -> Result<String, String> {
    if a.is_empty() || a.contains('@') || a.contains('/') || a.contains('?') || a.contains('#') || a.contains('\\') || a.contains('%') || a.contains('*') {
        return Err("a host (and perhaps a port) with no user, path, query, fragment or wildcard".to_string());
    }
    let (host, port) = if let Some(rest) = a.strip_prefix('[') {
        let Some((h, tail)) = rest.split_once(']') else { return Err("an address in brackets must be closed with ]".to_string()) };
        let port = match tail {
            "" => None,
            t => Some(t.strip_prefix(':').ok_or("only a port may follow the bracketed address")?),
        };
        (format!("[{}]", h), port)
    } else {
        match a.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (a.to_string(), None),
        }
    };
    if host.len() < 3 || host == "[]" {
        return Err("a host name or address".to_string());
    }
    let ok_host = if host.starts_with('[') { host[1..host.len() - 1].bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') } else { host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') && !host.starts_with('.') && !host.ends_with('.') };
    if !ok_host {
        return Err("a plain host name or address (letters, digits, '-' and '.')".to_string());
    }
    if let Some(p) = port {
        let n: u32 = p.parse().map_err(|_| "the port is a number from 1 to 65535".to_string())?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || !(1..=65535).contains(&n) {
            return Err("the port is a number from 1 to 65535".to_string());
        }
    }
    Ok(a.to_string())
}

/// True for a loopback host: `127.0.0.1`, `[::1]` or `localhost`, with or without a port.
pub fn is_loopback_authority(a: &str) -> bool {
    let host = if a.starts_with('[') { a.split_once(']').map_or(a, |x| &a[..x.0.len() + 1]) } else { a.split(':').next().unwrap_or(a) };
    matches!(host, "127.0.0.1" | "[::1]" | "localhost")
}

/// `public_url`: empty, or `https://HOST[:PORT]`, or `http://` to a loopback host; no path, user, query or fragment.  The host is written in lower case.
fn check_public_url(text: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("public_url is https://HOST or https://HOST:PORT with no path ({}), or empty for none", why));
    if text.is_empty() {
        return Ok(String::new());
    }
    let (https, rest) = match (text.strip_prefix("https://"), text.strip_prefix("http://")) {
        (Some(r), _) => (true, r),
        (_, Some(r)) => (false, r),
        _ => return bad("it must start with https://"),
    };
    let rest = rest.trim_end_matches('/');
    let auth = match check_authority(rest) {
        Ok(a) => a.to_ascii_lowercase(),
        Err(why) => return bad(&why),
    };
    if !https && !is_loopback_authority(&auth) {
        return bad("plain http is only for 127.0.0.1, [::1] or localhost");
    }
    Ok(format!("{}://{}", if https { "https" } else { "http" }, auth))
}

/// `cors_origins`: a JSON list of exact origins, each `https://HOST[:PORT]` (or `http://` to a loopback host); no wildcard, no `null`, no path.
fn check_origins(text: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("cors_origins is a JSON list of exact origins such as [\"https://shop.example.com\"]: {}", why));
    let Ok(Json::Arr(items)) = json::parse(text) else { return bad("it is not a list") };
    if items.len() > 100 {
        return bad("at most 100 origins");
    }
    let mut out: Vec<String> = Vec::new();
    for it in &items {
        let Json::Str(s) = it else { return bad("an item is not text") };
        if s == "null" || s.contains('*') {
            return bad("no wildcard and no null");
        }
        let o = match check_public_url(s) {
            Ok(o) if !o.is_empty() && o == *s => o,
            _ => return bad(&format!("{:?} is not an exact origin: scheme, host and perhaps a port, nothing else, in lower case", s)),
        };
        if out.contains(&o) {
            return bad(&format!("{} is named twice", o));
        }
        out.push(o);
    }
    Ok(Json::Arr(out.iter().map(|o| Json::Str(o.clone())).collect()).to_text())
}

// ---- the table -----------------------------------------------------------------------------------

const fn def(name: &'static str, scope: Scope, ty: Ty, default: Dflt, tighter: Tighter, unit: &'static str, opens: &'static str, meaning: &'static str) -> Def {
    Def { by_profile: ByProfile::No, name, scope, ty, default, tighter, shown: true, unit, opens, meaning }
}

impl Def {
    /// This setting differs by profile: the six numbers are (value, bound) for LT, LL, LI, S, R.
    const fn by(mut self, cols: [(u64, u64); 5]) -> Def {
        self.by_profile = ByProfile::Yes([
            ColVal { value: cols[0].0, bound: cols[0].1 },
            ColVal { value: cols[1].0, bound: cols[1].1 },
            ColVal { value: cols[2].0, bound: cols[2].1 },
            ColVal { value: cols[3].0, bound: cols[3].1 },
            ColVal { value: cols[4].0, bound: cols[4].1 },
        ]);
        self
    }

    /// This setting is by profile in the design, not yet: the round that makes it so.
    const fn later(mut self, round: &'static str) -> Def {
        self.by_profile = ByProfile::Later(round);
        self
    }
}

const SYS: Scope = Scope::System;
const DB: Scope = Scope::Database;
const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;

/// Every setting, system settings first.  This is the one table: add a setting here and the page,
/// the API, the command line, the export and the documentation have it.
pub const ALL: &[Def] = &[
    def("elevate_window_seconds", SYS, Ty::Seconds { min: 1, max: 86_400 }, Dflt::Num(limits::ELEVATE_WINDOW_SECS), Tighter::Lower, "seconds", "", "How long admin mode lasts once it is entered.").by([(3600, 86_400), (900, 86_400), (900, 86_400), (900, 86_400), (600, 600)]),
    def("password_min_length", SYS, Ty::Count { min: 8, max: 64 }, Dflt::Num(limits::PASSWORD_MIN_CHARS as u64), Tighter::Higher, "characters", "", "The fewest characters a new password may have (it may not be the person's name either).").by([(8, 8), (8, 8), (12, 12), (12, 12), (12, 12)]),
    def("lockout_failures", SYS, Ty::Count { min: 3, max: 5 }, Dflt::Num(limits::LOCKOUT_FAILURES as u64), Tighter::Lower, "failures", "", "Failed sign-ins in a row that lock the person out (the same count for entering admin mode)."),
    def("lockout_seconds", SYS, Ty::Seconds { min: 60, max: 86_400 }, Dflt::Num(limits::LOCKOUT_SECS), Tighter::Higher, "seconds", "", "How long a lock-out lasts, after sign-in failures or admin-mode failures.").by([(60, 60), (900, 900), (900, 900), (900, 900), (1800, 1800)]),
    def("session_idle_seconds", SYS, Ty::Seconds { min: 1, max: 604_800 }, Dflt::Num(limits::SESSION_IDLE_SECS), Tighter::Lower, "seconds", "", "How long a signed-in session may be idle before it ends.").by([(28_800, 604_800), (28_800, 604_800), (3600, 604_800), (900, 604_800), (900, 900)]),
    def("session_absolute_seconds", SYS, Ty::Seconds { min: 1, max: 2_592_000 }, Dflt::Num(limits::SESSION_ABSOLUTE_SECS), Tighter::Lower, "seconds", "", "The longest a session lasts, however busy it is.").by([(86_400, 2_592_000), (86_400, 2_592_000), (43_200, 2_592_000), (43_200, 2_592_000), (43_200, 43_200)]),
    def("http_max_body", SYS, Ty::Bytes { min: 1024, max: 4 * 1024 * MIB }, Dflt::Num(limits::BODY_BYTES), Tighter::Lower, "bytes", "", "The largest request body the server accepts."),
    def("deployments_keep", SYS, Ty::Count { min: 1, max: 1000 }, Dflt::Num(limits::DEPLOYMENTS_KEEP), Tighter::Lower, "versions", "", "How many deployment versions are kept besides the live one."),
    def("bulk_undo_days", SYS, Ty::Count { min: 1, max: 365 }, Dflt::Num(limits::BULK_UNDO_DAYS), Tighter::Lower, "days", "", "How many days the undo record of a bulk change is kept."),
    def("bulk_max_records", SYS, Ty::Count { min: 1, max: 10_000_000 }, Dflt::Num(limits::BULK_MAX_RECORDS), Tighter::Lower, "records", "", "The most records one bulk change may select."),
    def("table_count_cap", SYS, Ty::Count { min: 100, max: 1_000_000 }, Dflt::Num(limits::TABLE_COUNT_CAP), Tighter::Neither, "records", "", "How many records a table counts exactly before it says \"more than\"."),
    def("table_min_count", SYS, Ty::Count { min: 1, max: 1000 }, Dflt::Num(limits::TABLE_MIN_COUNT), Tighter::Higher, "rows", "", "The fewest rows a total may cover before a user is shown it."),
    def("group_notice_rows", SYS, Ty::Count { min: 1, max: 10_000_000 }, Dflt::Num(limits::GROUP_NOTICE_ROWS), Tighter::Lower, "rows", "", "Rows of a group inside one record above which the data health says it is large (a notice)."),
    def("group_notice_bytes", SYS, Ty::Bytes { min: KIB, max: 4 * 1024 * MIB }, Dflt::Num(limits::GROUP_NOTICE_BYTES), Tighter::Lower, "bytes", "", "Bytes of a group inside one record above which the data health says it is large (a notice)."),
    def("group_warning_rows", SYS, Ty::Count { min: 1, max: 10_000_000 }, Dflt::Num(limits::GROUP_WARNING_ROWS), Tighter::Lower, "rows", "", "Rows of a group inside one record above which the data health warns that it will be slow to change and will collide."),
    def("group_warning_bytes", SYS, Ty::Bytes { min: KIB, max: 4 * 1024 * MIB }, Dflt::Num(limits::GROUP_WARNING_BYTES), Tighter::Lower, "bytes", "", "Bytes of a group inside one record above which the data health warns that it will be slow to change and will collide."),
    def("group_serious_share", SYS, Ty::Count { min: 1, max: 100 }, Dflt::Num(limits::GROUP_SERIOUS_SHARE), Tighter::Lower, "percent", "", "The share of the record size limit one group may take before the data health calls it serious."),
    def("health_sample", SYS, Ty::Count { min: 100, max: 10_000_000 }, Dflt::Num(limits::HEALTH_SAMPLE), Tighter::Neither, "records", "", "How many records the data health reads of one file: a larger file is read by an even sample of this many."),
    def("health_window_days", SYS, Ty::Count { min: 1, max: 365 }, Dflt::Num(limits::HEALTH_WINDOW_DAYS), Tighter::Neither, "days", "", "How many days of the audit journal the data health reads to find a group that only grows and to count stale writes."),
    def("same_key_members", SYS, Ty::Count { min: 2, max: 64 }, Dflt::Num(limits::SAME_KEY_MEMBERS), Tighter::Lower, "files", "", "The most files one same-key set may join (their records correspond one to one)."),
    def("ai_tokens_per_day", SYS, Ty::Count { min: 1, max: 1_000_000_000 }, Dflt::Num(limits::AI_TOKENS_PER_DAY), Tighter::Lower, "tokens", "", "The tokens one person may use of the AI helper in a day."),
    def("ai_request_bytes", SYS, Ty::Bytes { min: KIB, max: 4 * MIB }, Dflt::Num(limits::AI_REQUEST_BYTES), Tighter::Lower, "bytes", "", "The most the AI helper sends to a provider in one request."),
    def("ai_reply_bytes", SYS, Ty::Bytes { min: KIB, max: 4 * MIB }, Dflt::Num(limits::AI_REPLY_BYTES), Tighter::Lower, "bytes", "", "The most the AI helper reads back from a provider in one reply."),
    def("ai_timeout_seconds", SYS, Ty::Seconds { min: 1, max: 300 }, Dflt::Num(limits::AI_TIMEOUT_SECS), Tighter::Lower, "seconds", "", "How long the AI helper waits for a provider."),
    def("ai_max_answer_tokens", SYS, Ty::Count { min: 16, max: 32_768 }, Dflt::Num(limits::AI_ANSWER_TOKENS), Tighter::Lower, "tokens", "", "The longest answer the AI helper asks a provider for."),
    def("ai_check_rounds", SYS, Ty::Count { min: 1, max: 6 }, Dflt::Num(limits::AI_CHECK_ROUNDS), Tighter::Lower, "calls", "", "The most model calls one BASIC draft or query makes while it is being checked."),
    def("ai_egress_base", SYS, Ty::Text { max: 300, check: Check::EgressBase }, Dflt::Text("http://127.0.0.1:8180"), Tighter::Neither, "", "", "The loopback listener an https AI provider is reached through."),
    def("public_url", SYS, Ty::Text { max: 200, check: Check::PublicUrl }, Dflt::Text(""), Tighter::Neither, "", "", "The address people reach WebMV at (https://HOST[:PORT], no path): the issuer of signing in for apps, and the base of every address WebMV puts in its metadata, redirects and pages."),
    def("oauth_enabled", SYS, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "Apps, add-ins and AI agents registered by an administrator may send a person to WebMV's own sign-in page and receive a token for the database and the rights the person agrees to.", "Signing in for apps (OAuth) is on."),
    def("oauth_access_seconds", SYS, Ty::Seconds { min: 300, max: 86_400 }, Dflt::Num(limits::OAUTH_ACCESS_SECS), Tighter::Lower, "seconds", "", "How long an app's access token lasts (its refresh token gets a new one)."),
    def("oauth_refresh_idle_seconds", SYS, Ty::Seconds { min: 1, max: limits::OAUTH_REFRESH_IDLE_SECS }, Dflt::Num(limits::OAUTH_REFRESH_IDLE_SECS), Tighter::Lower, "seconds", "", "How long an app may go without refreshing before it must ask the person again (it may only be lowered).").later("P4"),
    def("oauth_authorization_max_seconds", SYS, Ty::Seconds { min: 1, max: 7_776_000 }, Dflt::Num(limits::OAUTH_AUTHORIZATION_MAX_SECS), Tighter::Lower, "seconds", "", "The longest an app's sign-in lasts from the person's consent (90 days at most; a device sign-in lasts 7 days at most)."),
    def("oauth_recent_signin_seconds", SYS, Ty::Seconds { min: 1, max: limits::OAUTH_RECENT_SIGNIN_SECS }, Dflt::Num(limits::OAUTH_RECENT_SIGNIN_SECS), Tighter::Lower, "seconds", "", "How recent a person's sign-in must be before they may agree to more than read access for an app (it may only be lowered)."),
    def("oauth_device_code_seconds", SYS, Ty::Seconds { min: 1, max: limits::OAUTH_DEVICE_CODE_SECS }, Dflt::Num(limits::OAUTH_DEVICE_CODE_SECS), Tighter::Lower, "seconds", "", "How long a device's sign-in code may be entered (it may only be lowered)."),
    def("oauth_device_pending_max", SYS, Ty::Count { min: 1, max: limits::OAUTH_DEVICE_PENDING_MAX }, Dflt::Num(limits::OAUTH_DEVICE_PENDING_MAX), Tighter::Lower, "codes", "", "The most device sign-in codes one client may have waiting (it may only be lowered)."),
    def("backup_enabled", SYS, Ty::Bool, Dflt::Bool(true), Tighter::Neither, "", "", "The nightly backup runs (on as delivered: a backup protects and opens nothing)."),
    def("backup_drill_enabled", SYS, Ty::Bool, Dflt::Bool(true), Tighter::Neither, "", "", "The weekly restore drill runs (on as delivered: a drill only reads, and proves the backups can be restored)."),
    def("backup_time", SYS, Ty::Text { max: 5, check: Check::TimeOfDay }, Dflt::Text("03:30"), Tighter::Neither, "", "", "The time of day of the nightly backup, in the server's time zone (03:30 as delivered: 02:30 falls in the gap or the repeat on the days clocks change)."),
    def("backup_keep_days", SYS, Ty::Count { min: 1, max: 3650 }, Dflt::Num(14), Tighter::Neither, "days", "", "How many days of backups are kept (with at least backup_keep_min verified ones)."),
    def("backup_keep_min", SYS, Ty::Count { min: 1, max: 1000 }, Dflt::Num(3), Tighter::Neither, "backups", "", "The fewest verified backups kept of each database, however old (1 or more: 0 is refused)."),
    def("backup_scope", SYS, Ty::Text { max: 4000, check: Check::BackupScope }, Dflt::Text("all"), Tighter::Neither, "", "", "Which databases the nightly backup covers: all, or a list of names (the system database is always covered, last)."),
    def("backup_security", SYS, Ty::Choice(&["sealed", "open"]), Dflt::Text("sealed"), Tighter::Neither, "", "Each backup also holds its database's key in the clear, so anyone who gets a copy of a backup can read everything in it, encrypted fields included. It can be set only at the machine's terminal.", "How backups are protected: sealed (they restore only with the machine's key or its recovery kit) or open (for learning and hobbies: they restore anywhere).").later("P3"),
    def("backup_kit_proof", SYS, Ty::Choice(&["open", "stick", "passphrase", "paper"]), Dflt::Text("stick"), Tighter::Later, "", "A lower level asks less to prove the recovery kit kept. stick: the kit may be kept on the same stick as the backups, so whoever holds the stick reads every backup, and nothing reminds you to make a kit (backups are sealed, so a lost machine with no kit leaves backups that can never be read). open: the backups carry their own keys, so whoever has a backup reads its database. The tighter alternative is the next level up; paper is the tightest: only the key typed back from the paper counts. Open can be set only at the machine's terminal.", "How the recovery kit must be proven kept, loosest to tightest: open (the backups are open: no kit is needed), stick (delivered: the kit may be kept with the backups), passphrase (a key typed from paper, or a sealed kit file opened with its passphrase at a terminal) or paper (only the key typed from the paper).").later("P3"),
    def("backup_offsite_folder", SYS, Ty::Text { max: 1024, check: Check::OffsiteFolder }, Dflt::Text(""), Tighter::Empty, "", "Every verified backup is copied into the folder as it is made; sealed copies cannot be read without the master key, open ones can be read by anyone who reaches the folder. Database names, sizes and times are readable by whoever reaches the folder, and with open backups everything is (the key travels with them, to a cloud provider too).", "The folder off-site copies of the backups are made in (empty = off as delivered): the full path of a folder made ready by `wmv backup offsite init`."),
    def("cors_origins", SYS, Ty::Text { max: 4000, check: Check::Origins }, Dflt::Text("[]"), Tighter::Empty, "", "Web pages of the origins listed may call the API, the MCP door and the sign-in endpoints from a browser (never with cookies).", "The exact origins whose browser pages may call WebMV (a JSON list); none as delivered."),
    def("rights.second_person", SYS, Ty::Choice(&["self", "required"]), Dflt::Text("self"), Tighter::Later, "", "self: a holder of admin_grants_admin may widen their own grants (told to every other holder). required: nobody widens their own rights; another person must, and a person widened by someone they gave rights to within 24 hours is refused.", "Who may widen a person's rights: self (a holder of admin_grants_admin may widen their own, and the other holders are told) or required (another person must make every widening of one's own rights).").later("regulated"),
    def("formats.locale", SYS, Ty::Text { max: 35, check: Check::Locale }, Dflt::Text("en-US"), Tighter::Neither, "", "", "The locale every program, job, call, MCP tool and the API's JSON formats and parses in (en-US as delivered): changing it changes how every program formats and parses a date, a number or an amount. A program may name another with locale =; a person's own locale never changes what a program reads or writes."),
    def("heavy_slots", SYS, Ty::CountAuto { min: 1, max: 256 }, Dflt::Text("auto"), Tighter::Neither, "requests", "", "How many heavy requests (program runs, and handlers and computed fields marked heavy) run at once; the rest wait their turn. auto works it out from the machine's CPUs and memory."),
    def("http_workers", SYS, Ty::CountAuto { min: 4, max: 1024 }, Dflt::Text("auto"), Tighter::Neither, "threads", "", "How many worker threads serve requests; takes effect at the next start. auto works it out from the machine's CPUs."),
    def("http_wait_queue", SYS, Ty::CountAuto { min: 16, max: 65536 }, Dflt::Text("auto"), Tighter::Neither, "connections", "", "How many connections may wait for a worker before the server answers busy; takes effect at the next start. auto is four times the workers."),
    def("http_body_allowance", SYS, Ty::CountAuto { min: MIB, max: 64 * 1024 * MIB }, Dflt::Text("auto"), Tighter::Neither, "bytes", "", "How many bytes of request bodies larger than 1 MiB may be in memory at once; the next one waits up to 10 seconds, then the server answers busy before it reads the body. auto is half of what memory leaves for the server's other residents, at least 64 MiB."),
    def("query_held_cells", SYS, Ty::CountAuto { min: 1_000, max: 100_000_000 }, Dflt::Text("auto"), Tighter::Neither, "cells", "", "How many cells of held query results and held tables the whole server keeps for paging, all databases and all people together; a result that would pass it is answered busy and never shortened. auto works it out from the machine's memory (1,000,000 to 20,000,000)."),
    def("users_read_raw", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "Every user of the database may read, directly and by query, the records of the files their grants allow; the narrowing of an application does not apply to that reading.", "Users (not only developers) may read raw records."),
    def("developers_promote", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "Any developer of the database, signed in, may make a deployed version live, which changes what every user of the applications runs.", "Developers may make a deployment live."),
    def("apps_enabled", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "Published applications are served to the people they were published to.", "Published applications are served."),
    def("apps_paused", DB, Ty::Bool, Dflt::Bool(false), Tighter::On, "", "", "Every application is withdrawn for maintenance."),
    def("jobs_paused", DB, Ty::Bool, Dflt::Bool(false), Tighter::On, "", "", "The database's scheduled jobs do not run: a run that comes due is skipped, never run later (a restored database starts so, until an administrator turns it back to false)."),
    def("ai_enabled", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "An AI agent holding the token of a developer who has the ai flag may read the database and ask the developer to approve a change.", "AI agents may use the database (through MCP)."),
    def("api_enabled", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "A person holding the api flag may make API tokens here and use them, with the scopes and role they choose (never admin).", "API tokens may be made and used in the database."),
    def("helper_enabled", DB, Ty::Bool, Dflt::Bool(false), Tighter::Off, "", "The built-in AI helper may be used in the database, with the provider it names.", "The built-in AI helper is on."),
    def("helper_provider", DB, Ty::Text { max: 64, check: Check::ProviderName }, Dflt::Text(""), Tighter::Neither, "", "", "The AI provider the database's helper uses."),
    def("helper_allow_outside", DB, Ty::Text { max: 64, check: Check::ProviderName }, Dflt::Text(""), Tighter::Empty, "", "The named provider may process the sensitive data of the database although it is processed outside this machine.", "The provider allowed to process this database's sensitive data outside this machine."),
    def("report_printers", DB, Ty::Text { max: limits::PRINTERS_TEXT_CHARS, check: Check::Printers }, Dflt::Text("[]"), Tighter::Empty, "", "Reports of the database may be printed on the printers it lists.", "The printers reports may be printed on."),
    def("changes_keep", DB, Ty::Count { min: 10, max: 1_000_000_000 }, Dflt::Num(limits::CHANGES_KEEP), Tighter::Neither, "changes", "", "How many of the newest changes the change feed (GET /api/v1/dbs/{db}/changes) keeps. A client that asks from an older place is told it fell behind (410 changes.gap) and reads the records again."),
    def("programs.on_catalog_break", DB, Ty::Choice(&["run", "hold"]), Dflt::Text("hold"), Tighter::Later, "", "With run, programs that name a dropped or renamed field will run until the line that uses it, and may leave a partial update.", "What a deployed program does after a catalog change breaks it (a field or file it names dropped or renamed): hold keeps it in the deployment as a held program that stops with sys.program.broken before it runs, so nothing is written, until the cause is fixed; run lets it run until the line that uses the name, and it may leave a partial update."),
    def("time_zone", DB, Ty::TimeZone, Dflt::Text("UTC"), Tighter::Neither, "", "", "The database's time zone: how its dates, times and schedules are read."),
];

/// The setting called `name`, in any scope.
pub fn find(name: &str) -> Option<&'static Def> {
    ALL.iter().find(|d| d.name == name)
}

/// The setting an old name became (`*_secs` and `*_ms` are `*_seconds`), when there is one.
pub fn renamed(name: &str) -> Option<&'static str> {
    let stem = name.strip_suffix("_secs").or_else(|| name.strip_suffix("_ms"))?;
    let new = format!("{}_seconds", stem);
    ALL.iter().find(|d| d.name == new).map(|d| d.name)
}

/// The names the self-configuration design retired before any release: the refusal names the new one (names table N17).
pub fn retired(name: &str) -> Option<&'static str> {
    match name {
        "max_parallel_runs" => Some("heavy_slots"),
        "wait_queue" => Some("http_wait_queue"),
        _ => None,
    }
}

/// The settings of one scope, in table order.
pub fn defs(scope: Scope) -> impl Iterator<Item = &'static Def> {
    ALL.iter().filter(move |d| d.scope == scope)
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The name in the table nearest to `name` (of `scope`, or of any), when one is near enough to be
/// what was meant.
pub fn nearest(name: &str, scope: Option<Scope>) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase().replace(['-', '.', ' '], "_");
    let best = ALL.iter().filter(|d| scope.is_none_or(|s| d.scope == s)).map(|d| (distance(&lower, d.name), d.name)).min()?;
    let limit = (best.1.len() / 3).max(2);
    (best.0 <= limit).then_some(best.1)
}

/// The refusal for a name that is not a setting of `scope`: it says whether it is a setting of the
/// other scope, or what the nearest name is.
pub fn unknown(name: &str, scope: Scope) -> String {
    if let Some(n) = retired(name) {
        return format!("{} is now {}", name, n);
    }
    if let Some(n) = renamed(name) {
        return format!("{} was renamed {}: durations are in seconds, fractions allowed", name, n);
    }
    if let Some(d) = find(name) {
        return match d.scope {
            Scope::System => format!("{} is a system setting, not a database setting", name),
            Scope::Database => format!("{} is a database setting: name the database it is for", name),
        };
    }
    match nearest(name, Some(scope)) {
        Some(n) => format!("{} is not a {} setting: did you mean {}?", name, scope.word(), n),
        None => format!("{} is not a {} setting (`wmv settings show` names them)", name, scope.word()),
    }
}

/// The definition of `name` in `scope`, or the refusal.
pub fn lookup(scope: Scope, name: &str) -> Result<&'static Def, String> {
    match find(name) {
        Some(d) if d.scope == scope => Ok(d),
        _ => Err(unknown(name, scope)),
    }
}

// ---- the record ------------------------------------------------------------------------------------

/// The key of the one settings record of a scope.
pub const KEY: &[u8] = b"settings";

/// The key of the profile record in the system database's `SYS_SETTINGS` keyspace (names table R1).
pub const PROFILE_KEY: &[u8] = b"profile";

/// The start of the stored profile record.
pub fn profile_prefix() -> &'static str {
    // historical identifier (the project was "tfmd"); kept: it is the key every record's tag has
    "{\"tfmd\":\"profile/1\""
}

/// True when `value` is a profile record under `key` (its shape; the keyspace takes no other under that key).
pub fn is_profile_record(key: &[u8], value: &[u8]) -> bool {
    key == PROFILE_KEY && value.starts_with(profile_prefix().as_bytes())
}

/// The profile record: who set which profile, and when.  No way of use in P1 (it reads as the internet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRecord {
    pub profile: SecurityProfile,
    pub set_by_uid: u32,
    /// The user the client claimed to be (`$SUDO_USER`): a claim, never an identity.
    pub claimed_user: Option<String>,
    pub at: u64,
}

/// What the profile key holds, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileState {
    /// No record: `standard` (every system before P1).
    Absent,
    Valid(ProfileRecord),
    /// Damaged, or names a profile this build does not know: read as the tightest column (`regulated`).
    Damaged(String),
}

impl ProfileState {
    /// The profile the state reads as: `standard` for none, `regulated` for a damaged record.
    pub fn reads_as(&self) -> SecurityProfile {
        match self {
            ProfileState::Absent => SecurityProfile::Standard,
            ProfileState::Valid(r) => r.profile,
            ProfileState::Damaged(_) => SecurityProfile::Regulated,
        }
    }

    pub fn column(&self) -> Column {
        self.reads_as().column()
    }

    pub fn is_damaged(&self) -> bool {
        matches!(self, ProfileState::Damaged(_))
    }

    /// The name shown and audited: the profile's, or `damaged`.
    pub fn name(&self) -> &'static str {
        match self {
            ProfileState::Damaged(_) => "damaged",
            s => s.reads_as().word(),
        }
    }

    /// Reads the stored bytes (None: no record).
    pub fn decode(bytes: Option<&[u8]>) -> ProfileState {
        let Some(bytes) = bytes else { return ProfileState::Absent };
        let bad = |m: &str| ProfileState::Damaged(m.to_string());
        let Some(Json::Obj(top)) = std::str::from_utf8(bytes).ok().and_then(|t| json::parse(t).ok()) else { return bad("it is not a JSON object") };
        let get = |k: &str| top.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        if get("tfmd") != Some(&Json::Str("profile/1".into())) {
            return bad("it is not a profile/1 record");
        }
        let Some(Json::Str(name)) = get("profile") else { return bad("it names no profile") };
        let Some(profile) = SecurityProfile::from_word(name) else { return bad("it names a profile this build does not know") };
        let uid = match get("set_by_uid") {
            Some(Json::Num(n)) => n.parse::<u32>().ok(),
            _ => None,
        };
        let at = match get("at") {
            Some(Json::Num(n)) => n.parse::<u64>().ok(),
            _ => None,
        };
        let (Some(set_by_uid), Some(at)) = (uid, at) else { return bad("it has no who or when") };
        let claimed_user = match get("claimed_user") {
            Some(Json::Str(s)) => Some(s.clone()),
            None | Some(Json::Null) => None,
            _ => return bad("claimed_user is not text"),
        };
        ProfileState::Valid(ProfileRecord { profile, set_by_uid, claimed_user, at })
    }
}

impl ProfileRecord {
    pub fn encode(&self) -> Vec<u8> {
        let mut m = vec![("tfmd".to_string(), Json::Str("profile/1".into())), ("profile".to_string(), Json::Str(self.profile.word().into())), ("set_by_uid".to_string(), Json::Num(self.set_by_uid.to_string()))];
        if let Some(c) = &self.claimed_user {
            m.push(("claimed_user".to_string(), Json::Str(c.clone())));
        }
        m.push(("at".to_string(), Json::Num(self.at.to_string())));
        Json::Obj(m).to_text().into_bytes()
    }
}

/// The value a setting reads now (names table R5): the explicit one, else the column's, held to the column's bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub value: Value,
    /// True when an explicit value is stored (the source is `set`); false: the profile's (or the delivered value).
    pub set: bool,
    /// True when an explicit value was looser than the column's bound and reads as the bound.
    pub held: bool,
}

impl Effective {
    /// The source word: `set` or `profile`.
    pub fn source(&self) -> &'static str {
        if self.set {
            "set"
        } else {
            "profile"
        }
    }
}

/// The effective value of `def` in column `c` given the explicit value stored (None: none).  A setting that is not by
/// profile reads its explicit value, else the delivered one.
pub fn effective(def: &Def, stored: Option<Value>, c: Column) -> Effective {
    match def.column(c) {
        None => Effective { set: stored.is_some(), value: stored.unwrap_or_else(|| def.default_value()), held: false },
        Some(cv) => match stored {
            None => Effective { value: Value::Num(cv.value), set: false, held: false },
            Some(v) => match def.hold(c, &v) {
                Some(h) => Effective { held: h != v, value: h, set: true },
                None => Effective { value: v, set: true, held: false },
            },
        },
    }
}

/// The refusal for an explicit value beyond the bound of column `c` (names table R6), or None when it is inside.  While the
/// profile record is damaged (`damaged`) the sentence says so instead of naming the profile.
pub fn bound_refusal(def: &Def, c: Column, damaged: bool, v: &Value) -> Option<String> {
    let n = v.as_u64()?;
    if !def.beyond_bound(c, n) {
        return None;
    }
    let cv = def.column(c)?;
    let word = if def.tighter == Tighter::Higher { "below" } else { "above" };
    let place = if damaged { "while the profile record is damaged (read as regulated)".to_string() } else { format!("under {}", c.phrase()) };
    Some(format!("{} may not be {} {} {}.", def.name, word, cv.bound, place))
}

/// The start of the stored record of `scope` (the keyspace's check).
pub fn record_prefix(scope: Scope) -> String {
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    format!("{{\"tfmd\":\"settings/1\",\"scope\":\"{}\"", scope.word())
}

/// True when `value` is a settings record of `scope` (its shape; the keyspaces take no other).
pub fn is_record(scope: Scope, key: &[u8], value: &[u8]) -> bool {
    key == KEY && value.starts_with(record_prefix(scope).as_bytes())
}

/// The values of one scope that differ from the delivered ones.  It never holds a delivered value,
/// except for a by-profile setting: an explicit value there is always kept (a pin), even when it
/// equals the delivered one.  A reader of a by-profile setting uses `stored` (the explicit value, if
/// any) or the system's `effective`, never `value`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    map: BTreeMap<String, Value>,
}

impl Overrides {
    pub fn new() -> Overrides {
        Overrides::default()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.map.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.map.iter()
    }

    /// The value of `def`: the override, else the delivered one.  NOT for a by-profile setting (the
    /// delivered value is not what such a setting reads when nothing is stored): use `stored` or `effective`.
    pub fn value(&self, def: &Def) -> Value {
        debug_assert!(!def.is_by_profile(), "{} is by profile: read it with stored() or the system's effective()", def.name);
        self.map.get(def.name).cloned().unwrap_or_else(|| def.default_value())
    }

    /// The explicit value stored for `def`, if any (what a by-profile setting's reader starts from).
    pub fn stored(&self, def: &Def) -> Option<Value> {
        self.map.get(def.name).cloned()
    }

    /// Sets `def` to `v`; the delivered value removes the override (a by-profile setting keeps it).  `v` must be a checked value.
    pub fn set(&mut self, def: &Def, v: Value) {
        if def.is_default(&v) && !def.is_by_profile() {
            self.map.remove(def.name);
        } else {
            self.map.insert(def.name.to_string(), v);
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<Value> {
        self.map.remove(name)
    }

    /// The record as it is stored.
    pub fn encode(&self, scope: Scope) -> Vec<u8> {
        let items: Vec<(String, Json)> = self.map.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
        // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
        Json::Obj(vec![("tfmd".into(), Json::Str("settings/1".into())), ("scope".into(), Json::Str(scope.word().into())), ("overrides".into(), Json::Obj(items))]).to_text().into_bytes()
    }

    /// Reads a stored record.  Strict: a name that is not a setting of the scope, or a value that does
    /// not read, is an error (the record is damaged).
    pub fn decode(scope: Scope, bytes: &[u8]) -> Result<Overrides, String> {
        let damaged = |m: String| Err(format!("the settings record of the {} is damaged: {}", scope.word(), m));
        let Some(Json::Obj(top)) = std::str::from_utf8(bytes).ok().and_then(|t| json::parse(t).ok()) else { return damaged("it is not a JSON object".into()) };
        let get = |k: &str| top.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
        if get("tfmd") != Some(&Json::Str("settings/1".into())) || get("scope") != Some(&Json::Str(scope.word().into())) {
            return damaged(format!("it is not a settings/1 record of the {}", scope.word()));
        }
        let Some(Json::Obj(items)) = get("overrides") else { return damaged("it has no overrides".into()) };
        let mut out = Overrides::new();
        for (old_name, old_v) in items {
            // a stored override under an old name comes out under the new
            let (name, v) = match renamed(old_name) {
                Some(n) if old_name.ends_with("_ms") => (n.to_string(), match old_v { Json::Num(t) => t.parse::<f64>().map(|x| Json::Num((x / 1000.0).to_string())).unwrap_or_else(|_| old_v.clone()), o => o.clone() }),
                Some(n) => (n.to_string(), old_v.clone()),
                None => (old_name.clone(), old_v.clone()),
            };
            let (name, v) = (&name, &v);
            let d = match lookup(scope, name) {
                Ok(d) => d,
                Err(m) => return damaged(m),
            };
            match d.from_json(v) {
                Ok(v) => {
                    if out.map.insert(name.clone(), v).is_some() {
                        return damaged(format!("{} is there twice", name));
                    }
                }
                Err(m) => return damaged(m),
            }
        }
        Ok(out)
    }
}

// ---- changes ---------------------------------------------------------------------------------------

/// One change of one setting, as a plan shows it and an audit entry records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub scope: Scope,
    /// The database, for a database setting.
    pub database: Option<String>,
    pub def: &'static Def,
    pub old: Value,
    pub new: Value,
    pub direction: Direction,
    /// For a by-profile setting: whether the old and the new value are explicit (`true`: `(set)`) or the profile's own.
    pub sources: Option<(bool, bool)>,
}

impl Change {
    pub fn new(scope: Scope, database: Option<&str>, def: &'static Def, old: Value, new: Value) -> Change {
        let direction = def.direction(&old, &new);
        Change { scope, database: database.map(str::to_string), def, old, new, direction, sources: None }
    }

    /// A change of a by-profile setting: the values are the EFFECTIVE ones, and `old_set` / `new_set` say whether each is explicit.
    pub fn by_profile(def: &'static Def, old: Value, old_set: bool, new: Value, new_set: bool) -> Change {
        let mut c = Change::new(Scope::System, None, def, old, new);
        c.sources = Some((old_set, new_set));
        c
    }

    /// The value as an audit entry may show it: the text, or `(secret changed)` for a setting whose
    /// value the registry keeps out of the audit.
    pub fn shown(&self, v: &Value) -> String {
        if self.def.shown {
            v.to_text()
        } else {
            SECRET_CHANGED.to_string()
        }
    }

    /// `elevate_window_seconds: 900 -> 600 (tighter)`, with the database for a database setting.
    pub fn line(&self) -> String {
        let place = self.database.as_deref().map_or(String::new(), |d| format!(" in {}", d));
        let word = match self.direction {
            Direction::Neither => String::new(),
            d => format!(" ({})", d.word()),
        };
        if let Some((old_set, new_set)) = self.sources {
            let src = |set: bool| if set { "(set)" } else { "(the profile's)" };
            return format!("{}{}: {} {} -> {} {}{}", self.def.name, place, self.shown(&self.old), src(old_set), self.shown(&self.new), src(new_set), word);
        }
        let fmt = |v: &Value| {
            let t = self.shown(v);
            if self.def.is_default(v) {
                format!("{} (delivered)", if t.is_empty() { "(none)".to_string() } else { t })
            } else if t.is_empty() {
                "(none)".to_string()
            } else {
                t
            }
        };
        format!("{}{}: {} -> {}{}", self.def.name, place, fmt(&self.old), fmt(&self.new), word)
    }
}

/// What an audit entry shows of a secret setting's value.
pub const SECRET_CHANGED: &str = "(secret changed)";

// ---- the documentation table -------------------------------------------------------------------------

/// The delivered value as a person reads it: the text, or `(none)` for the empty text.
pub fn docs_default(d: &Def) -> String {
    match d.default_value() {
        Value::Text(t) if t.is_empty() => "(none)".to_string(),
        v => v.to_text(),
    }
}

/// The second table, "Values by profile" (names table C4, C-5): each setting that differs by profile with its value and its bound in
/// every column, as the documentation shows it (Markdown).  `wmv settings table` prints it after the first, a blank line between.
pub fn docs_profile_table() -> String {
    let mut s = String::new();
    s.push_str("| Setting | Learning, this computer | Learning, local network | Learning, internet | Standard | Regulated |\n");
    s.push_str("|---|---|---|---|---|---|\n");
    for d in ALL.iter().filter(|d| d.is_by_profile()) {
        s.push_str(&format!("| `{}` |", d.name));
        for c in Column::ALL {
            let cv = d.column(c).expect("by profile");
            s.push_str(&format!(" {} (bound {}) |", cv.value, cv.bound));
        }
        s.push('\n');
    }
    s
}

/// What `wmv settings table` prints: the settings table, a blank line, the "Values by profile" table.
pub fn docs_tables() -> String {
    format!("{}\n{}", docs_table(), docs_profile_table())
}

/// The table of every setting, as the documentation shows it (Markdown).  A test holds
/// `docs/api.md` to it, so the page cannot drift from the registry.
pub fn docs_table() -> String {
    let mut s = String::new();
    s.push_str("| Setting | Scope | Type | Delivered | Allowed | Tighter | What it is |\n");
    s.push_str("|---|---|---|---|---|---|---|\n");
    for d in ALL {
        let delivered = if docs_default(d) == "(none)" { "(none)".to_string() } else { format!("`{}`", docs_default(d)) };
        let unit = if d.unit.is_empty() || d.unit == d.ty.word() { String::new() } else { format!(" ({})", d.unit) };
        let mut what = d.meaning.to_string();
        if !d.opens.is_empty() {
            what.push_str(&format!(" Opening it: {}", d.opens));
        }
        s.push_str(&format!("| `{}` | {} | {}{} | {} | {} | {} | {} |\n", d.name, d.scope.word(), d.ty.word(), unit, delivered, d.allowed().replace('|', "\\|"), d.tighter.word(), what.replace('|', "\\|")));
    }
    s
}
