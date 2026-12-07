// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The `settings/1` document: the overrides of the system and of each database, by name, in one JSON
//! file that can be read, kept in git and applied to another server (`wmv settings export`,
//! `wmv settings apply`).
//!
//! ```json
//! {
//!   "webmv": "settings/1",
//!   "system": { "elevate_window_seconds": 600 },
//!   "databases": { "main": { "apps_enabled": true, "time_zone": "+02:00" } }
//! }
//! ```
//!
//! It holds the values that differ from the delivered ones, and every explicit value of a by-profile
//! setting (even one equal to the delivered value: it is a pin).  A scope the document names is made
//! exactly as it lists (what it leaves out is delivered, or follows the profile for a by-profile
//! setting); a scope it does not name is left alone.

use crate::{lookup, Overrides, Scope};
use std::collections::BTreeMap;
use text::json::{self, Json};

pub const TAG: &str = "settings/1";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Export {
    pub system: Option<Overrides>,
    pub databases: BTreeMap<String, Overrides>,
}

fn pretty_value(out: &mut String, v: &Json) {
    out.push_str(&v.to_text());
}

fn pretty_map(out: &mut String, indent: &str, items: &Overrides) {
    if items.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    let n = items.len();
    for (i, (k, v)) in items.iter().enumerate() {
        out.push_str(indent);
        out.push_str("  ");
        out.push_str(&Json::Str(k.clone()).to_text());
        out.push_str(": ");
        pretty_value(out, &v.to_json());
        out.push_str(if i + 1 < n { ",\n" } else { "\n" });
    }
    out.push_str(indent);
    out.push('}');
}

/// The document as text: indented, one setting a line, names in order, so a change is one line of a diff.
pub fn to_text(e: &Export) -> String {
    let mut s = String::new();
    s.push_str("{\n  \"webmv\": \"settings/1\"");
    if let Some(sys) = &e.system {
        s.push_str(",\n  \"system\": ");
        pretty_map(&mut s, "  ", sys);
    }
    s.push_str(",\n  \"databases\": ");
    if e.databases.is_empty() {
        s.push_str("{}");
    } else {
        s.push_str("{\n");
        let n = e.databases.len();
        for (i, (db, o)) in e.databases.iter().enumerate() {
            s.push_str("    ");
            s.push_str(&Json::Str(db.clone()).to_text());
            s.push_str(": ");
            pretty_map(&mut s, "    ", o);
            s.push_str(if i + 1 < n { ",\n" } else { "\n" });
        }
        s.push_str("  }");
    }
    s.push_str("\n}\n");
    s
}

fn read_map(scope: Scope, owner: &str, j: &Json, problems: &mut Vec<String>) -> Overrides {
    let mut o = Overrides::new();
    let Json::Obj(items) = j else {
        problems.push(format!("{} is not an object of settings", owner));
        return o;
    };
    let mut seen: Vec<&str> = Vec::new();
    for (name, v) in items {
        if seen.contains(&name.as_str()) {
            problems.push(format!("{}: {} is there twice", owner, name));
            continue;
        }
        seen.push(name);
        match lookup(scope, name) {
            Err(m) => problems.push(format!("{}: {}", owner, m)),
            Ok(def) => match def.from_json(v) {
                Ok(val) => o.set(def, val),
                Err(m) => problems.push(format!("{}: {}", owner, m)),
            },
        }
    }
    o
}

/// Reads a document.  Err lists EVERY problem (an unknown name with the nearest, a value that does not
/// read or is out of range, a name twice, a document that is not `settings/1`); nothing is guessed.
pub fn parse(text: &str) -> Result<Export, Vec<String>> {
    let j = match json::parse(text) {
        Ok(j) => j,
        Err(e) => return Err(vec![format!("the file is not JSON: {}", e)]),
    };
    let Json::Obj(top) = &j else { return Err(vec!["the file is not a settings/1 document (it is not a JSON object)".to_string()]) };
    let mut problems = Vec::new();
    let mut out = Export::default();
    let mut tagged = false;
    for (k, v) in top {
        match k.as_str() {
            // "tfmd" is the key the project's exports were written with before the rename to WebMV: a file a person kept is still read
            "webmv" | "tfmd" => match v {
                Json::Str(s) if s == TAG => tagged = true,
                Json::Str(s) => return Err(vec![format!("the file says {:?}: this build reads {}", s, TAG)]),
                _ => return Err(vec![format!("\"webmv\" must be {:?}", TAG)]),
            },
            "system" => out.system = Some(read_map(Scope::System, "system", v, &mut problems)),
            "databases" => match v {
                Json::Obj(dbs) => {
                    for (db, o) in dbs {
                        if out.databases.contains_key(db) {
                            problems.push(format!("the database {} is there twice", db));
                            continue;
                        }
                        out.databases.insert(db.clone(), read_map(Scope::Database, &format!("database {}", db), o, &mut problems));
                    }
                }
                _ => problems.push("\"databases\" is an object of databases".to_string()),
            },
            other => problems.push(format!("the file holds {:?}, which a settings/1 document does not (it holds \"webmv\", \"system\" and \"databases\")", other)),
        }
    }
    if !tagged {
        problems.insert(0, format!("the file is not a settings/1 document: it has no \"webmv\": {:?}", TAG));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}
