// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The word form of a rights change (authz-a A14, Y12, X16): one sentence, parsed to exactly one request.
//!
//! ```text
//! grant PRESET|ROLE on DB to NAME [keeping decrypt[, os]]
//! revoke PRESET|ROLE on DB from NAME
//! grant RIGHT[, RIGHT] on FILE in DB to NAME
//! revoke RIGHT[, RIGHT] on FILE in DB from NAME
//! grant RIGHT[, RIGHT] on every file in DB to NAME
//! ```
//!
//! The grammar is anchored: exact tokens, nothing trailing, one statement.  A name is one token (letters, digits, `_`, `.`, `-`); any
//! other name is quoted (`"..."`, no escapes).  Keywords, rights and role names are folded to lower case with ASCII rules only (a
//! look-alike letter is a different word); file, database and person names are kept as written.  `all` stands for the five rights.
//! A control character, or more than 512 bytes, is refused outright (`Invalid`); a word that is not understood is `Unknown` and named.

use auth::{Right, Rights};

/// The longest sentence, in bytes.
pub const MAX_BYTES: usize = 512;

/// A sentence parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    /// `grant X on DB to NAME`: a preset (a step of the ladder) or a named role; `keeping` lists what a step keeps (`decrypt`, `os`).
    Grant { what: String, db: String, user: String, keeping: Vec<String> },
    /// `revoke X on DB from NAME`.
    Revoke { what: String, db: String, user: String },
    /// `grant RIGHTS on FILE in DB to NAME`.
    GrantRights { rights: Rights, file: String, db: String, user: String },
    /// `revoke RIGHTS on FILE in DB from NAME`.
    RevokeRights { rights: Rights, file: String, db: String, user: String },
    /// `grant RIGHTS on every file in DB to NAME`.
    GrantEvery { rights: Rights, db: String, user: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SayError {
    /// A control character, or too long: `rights.say_invalid`.
    Invalid(String),
    /// A word not understood: `rights.say_unknown`, naming it.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Quoted(String),
    Comma,
}

impl Tok {
    fn text(&self) -> String {
        match self {
            Tok::Word(w) | Tok::Quoted(w) => w.clone(),
            Tok::Comma => ",".to_string(),
        }
    }
    /// A keyword or right: an unquoted word, compared without case (ASCII only).
    fn is(&self, kw: &str) -> bool {
        matches!(self, Tok::Word(w) if w.eq_ignore_ascii_case(kw))
    }
}

fn lex(s: &str) -> Result<Vec<Tok>, SayError> {
    if s.len() > MAX_BYTES {
        return Err(SayError::Invalid(format!("A sentence has at most {} bytes. Say less.", MAX_BYTES)));
    }
    if s.chars().any(char::is_control) {
        return Err(SayError::Invalid("A sentence has no control characters. Say it in plain words on one line.".into()));
    }
    let mut out = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(&c) = it.peek() {
        if c.is_whitespace() {
            it.next();
        } else if c == ',' {
            it.next();
            out.push(Tok::Comma);
        } else if c == '"' {
            it.next();
            let mut name = String::new();
            loop {
                match it.next() {
                    Some('"') => break,
                    Some(x) => name.push(x),
                    None => return Err(SayError::Unknown("\"".into())),
                }
            }
            out.push(Tok::Quoted(name));
        } else if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
            let mut w = String::new();
            while let Some(&x) = it.peek() {
                if x.is_ascii_alphanumeric() || x == '_' || x == '.' || x == '-' {
                    w.push(x);
                    it.next();
                } else {
                    break;
                }
            }
            out.push(Tok::Word(w));
        } else {
            return Err(SayError::Unknown(c.to_string()));
        }
    }
    Ok(out)
}

fn unknown<T>(t: &Tok) -> Result<T, SayError> {
    Err(SayError::Unknown(t.text()))
}

/// The rights a list of tokens names: `read, create`, or `all`.
fn rights_of(list: &[Tok]) -> Result<Rights, SayError> {
    let mut r = Rights::NONE;
    let mut expect_word = true;
    for t in list {
        match (t, expect_word) {
            (Tok::Comma, false) => expect_word = true,
            (Tok::Word(w), true) => {
                let w = w.to_ascii_lowercase();
                r = Rights(
                    r.0 | if w == "all" {
                        Rights::ALL.0
                    } else {
                        match Right::parse(&w) {
                            Some(x) => Rights::of(&[x]).0,
                            None => return unknown(t),
                        }
                    },
                );
                expect_word = false;
            }
            _ => return unknown(t),
        }
    }
    if expect_word {
        return Err(SayError::Unknown("(a right)".into()));
    }
    Ok(r)
}

/// The one name a token stands for (an unquoted word or a quoted text).
fn name_of(t: Option<&Tok>) -> Result<String, SayError> {
    match t {
        Some(Tok::Word(w)) | Some(Tok::Quoted(w)) if !w.is_empty() => Ok(w.clone()),
        Some(t) => unknown(t),
        None => Err(SayError::Unknown("(end of the sentence)".into())),
    }
}

fn keyword(t: Option<&Tok>, kw: &str) -> Result<(), SayError> {
    match t {
        Some(t) if t.is(kw) => Ok(()),
        Some(t) => unknown(t),
        None => Err(SayError::Unknown(format!("(end of the sentence, where {} belongs)", kw))),
    }
}

/// Parses one sentence.
/// An admin-privilege sentence (authz-b1 B12): `grant admin PRIV[, PRIV...] to NAME`, `revoke admin PRIV[, PRIV...] from NAME`,
/// `grant full_admin to NAME`, `revoke operator from NAME` (a preset by name stands for its privileges).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminStmt {
    pub grant: bool,
    /// The privilege names, as written (a preset is expanded by the caller: it is named here as `preset`).
    pub names: Vec<String>,
    pub preset: Option<String>,
    pub user: String,
}

/// Some sentence of the admin forms, None when the sentence is another form (a rights sentence).  A sentence that starts like an admin
/// one and is not well formed is an error naming the word.
pub fn parse_admin(s: &str) -> Result<Option<AdminStmt>, SayError> {
    let toks = lex(s)?;
    let grant = match toks.first() {
        Some(t) if t.is("grant") => true,
        Some(t) if t.is("revoke") => false,
        _ => return Ok(None),
    };
    let second = match toks.get(1) {
        Some(t) => t,
        None => return Ok(None),
    };
    let preset = ["full_admin", "operator", "auditor"].into_iter().find(|p| second.is(p));
    if !second.is("admin") && preset.is_none() {
        return Ok(None);
    }
    let join = if grant { "to" } else { "from" };
    let mut i = 2;
    let mut names = Vec::new();
    if preset.is_none() {
        let mut expect_word = true;
        while i < toks.len() && !toks[i].is(join) {
            match (&toks[i], expect_word) {
                (Tok::Comma, false) => expect_word = true,
                (Tok::Word(w), true) => {
                    names.push(w.to_ascii_lowercase());
                    expect_word = false;
                }
                (t, _) => return unknown(t),
            }
            i += 1;
        }
        if names.is_empty() || expect_word {
            return Err(SayError::Unknown(join.into()));
        }
    }
    keyword(toks.get(i), join)?;
    i += 1;
    let user = match toks.get(i) {
        Some(Tok::Word(w)) | Some(Tok::Quoted(w)) => w.clone(),
        Some(t) => return unknown(t),
        None => return Err(SayError::Unknown("(a person)".into())),
    };
    if let Some(t) = toks.get(i + 1) {
        return unknown(t);
    }
    Ok(Some(AdminStmt { grant, names, preset: preset.map(str::to_string), user }))
}

/// authz-b2 B2-2: `grant db_admin on DB to NAME` / `revoke db_admin on DB from NAME` as (give, database, person); None for any other
/// sentence.  Words are matched without regard to case.
pub fn parse_db_admin(s: &str) -> Option<(bool, String, String)> {
    let t: Vec<&str> = s.split_whitespace().collect();
    if t.len() != 6 || !t[1].eq_ignore_ascii_case("db_admin") || !t[2].eq_ignore_ascii_case("on") {
        return None;
    }
    let give = t[0].eq_ignore_ascii_case("grant");
    if !give && !t[0].eq_ignore_ascii_case("revoke") {
        return None;
    }
    if !t[4].eq_ignore_ascii_case(if give { "to" } else { "from" }) {
        return None;
    }
    Some((give, t[3].to_string(), t[5].to_string()))
}

/// The sentence of the rights forms (grant, revoke).
pub fn parse(s: &str) -> Result<Stmt, SayError> {
    let toks = lex(s)?;
    let mut i = 0;
    let verb = toks.first().ok_or_else(|| SayError::Unknown("(an empty sentence)".into()))?;
    let grant = if verb.is("grant") {
        true
    } else if verb.is("revoke") {
        false
    } else {
        return unknown(verb);
    };
    i += 1;
    let start = i;
    while i < toks.len() && !toks[i].is("on") {
        i += 1;
    }
    let what = &toks[start..i];
    keyword(toks.get(i), "on")?;
    i += 1;
    if what.is_empty() {
        return Err(SayError::Unknown("on".into()));
    }
    let end_with = |at: usize| -> Result<(), SayError> {
        match toks.get(at) {
            None => Ok(()),
            Some(t) => unknown(t),
        }
    };
    let (join, join_text) = if grant { ("to", "to") } else { ("from", "from") };
    // every file: `grant RIGHTS on every file in DB to NAME`
    if toks.get(i).is_some_and(|t| t.is("every")) {
        if !grant {
            return unknown(&toks[i]);
        }
        keyword(toks.get(i + 1), "file")?;
        keyword(toks.get(i + 2), "in")?;
        let db = name_of(toks.get(i + 3))?;
        keyword(toks.get(i + 4), join)?;
        let user = name_of(toks.get(i + 5))?;
        end_with(i + 6)?;
        return Ok(Stmt::GrantEvery { rights: rights_of(what)?, db, user });
    }
    let target = name_of(toks.get(i))?;
    i += 1;
    match toks.get(i) {
        // `grant X on DB to NAME`
        Some(t) if t.is(join_text) => {
            let user = name_of(toks.get(i + 1))?;
            i += 2;
            let [Tok::Word(w) | Tok::Quoted(w)] = what else { return unknown(&what[0]) };
            let what = w.to_ascii_lowercase();
            if !grant {
                end_with(i)?;
                return Ok(Stmt::Revoke { what, db: target, user });
            }
            let mut keeping = Vec::new();
            if toks.get(i).is_some() {
                keyword(toks.get(i), "keeping")?;
                i += 1;
                let mut expect_word = true;
                while let Some(t) = toks.get(i) {
                    match (t, expect_word) {
                        (Tok::Comma, false) => expect_word = true,
                        (t, true) if t.is("decrypt") || t.is("os") => {
                            let k = t.text().to_ascii_lowercase();
                            if !keeping.contains(&k) {
                                keeping.push(k);
                            }
                            expect_word = false;
                        }
                        _ => return unknown(t),
                    }
                    i += 1;
                }
                if expect_word {
                    return Err(SayError::Unknown("(decrypt or os, after keeping)".into()));
                }
            }
            Ok(Stmt::Grant { what, db: target, user, keeping })
        }
        // `grant RIGHTS on FILE in DB to NAME`
        Some(t) if t.is("in") => {
            let db = name_of(toks.get(i + 1))?;
            keyword(toks.get(i + 2), join)?;
            let user = name_of(toks.get(i + 3))?;
            end_with(i + 4)?;
            let rights = rights_of(what)?;
            Ok(if grant { Stmt::GrantRights { rights, file: target, db, user } } else { Stmt::RevokeRights { rights, file: target, db, user } })
        }
        Some(t) => unknown(t),
        None => Err(SayError::Unknown("(end of the sentence)".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(list: &[Right]) -> Rights {
        Rights::of(list)
    }

    #[test]
    fn the_five_forms_parse_to_their_statements() {
        assert_eq!(parse("grant read_only on main to pat"), Ok(Stmt::Grant { what: "read_only".into(), db: "main".into(), user: "pat".into(), keeping: vec![] }));
        assert_eq!(parse("GRANT Read_Only ON main TO pat KEEPING decrypt, os"), Ok(Stmt::Grant { what: "read_only".into(), db: "main".into(), user: "pat".into(), keeping: vec!["decrypt".into(), "os".into()] }));
        assert_eq!(parse("revoke orders_clerk on main from pat"), Ok(Stmt::Revoke { what: "orders_clerk".into(), db: "main".into(), user: "pat".into() }));
        assert_eq!(parse("grant read, update on ORDERS in main to pat"), Ok(Stmt::GrantRights { rights: r(&[Right::Read, Right::Update]), file: "ORDERS".into(), db: "main".into(), user: "pat".into() }));
        assert_eq!(parse("revoke update on ORDERS in main from pat"), Ok(Stmt::RevokeRights { rights: r(&[Right::Update]), file: "ORDERS".into(), db: "main".into(), user: "pat".into() }));
        assert_eq!(parse("grant read on every file in main to pat"), Ok(Stmt::GrantEvery { rights: r(&[Right::Read]), db: "main".into(), user: "pat".into() }));
        assert_eq!(parse("grant all on \"MY FILE\" in main to pat"), Ok(Stmt::GrantRights { rights: Rights::ALL, file: "MY FILE".into(), db: "main".into(), user: "pat".into() }));
    }

    #[test]
    fn anything_else_is_refused_naming_the_word_never_guessed() {
        for (s, word) in [
            ("grant read_only on main to pat now", "now"),
            ("grant read_only on main to pat; grant developer on main to pat", ";"),
            ("give read_only on main to pat", "give"),
            ("revoke read on every file in main from pat", "every"),
            ("grant reed on ORDERS in main to pat", "reed"),
            ("grant read on ORDERS in main from pat", "from"),
            ("grant read_only on main to pat keeping", "(decrypt or os, after keeping)"),
            ("grant read_only on main to p\u{e4}t", "\u{e4}"),
            ("grant read, on ORDERS in main to pat", "(a right)"),
        ] {
            assert_eq!(parse(s), Err(SayError::Unknown(word.to_string())), "{}", s);
        }
    }

    #[test]
    fn a_control_character_or_a_long_sentence_is_invalid() {
        assert!(matches!(parse("grant read_only on main to pat\n"), Err(SayError::Invalid(_))));
        assert!(matches!(parse("grant read_only\u{0}on main to pat"), Err(SayError::Invalid(_))));
        assert!(matches!(parse(&format!("grant read_only on main to {}", "a".repeat(600))), Err(SayError::Invalid(_))));
    }

    #[test]
    fn a_look_alike_letter_is_not_a_keyword() {
        // the Turkish dotless i is not the keyword `in`
        assert!(matches!(parse("grant read on ORDERS \u{131}n main to pat"), Err(SayError::Unknown(_))));
    }
}
