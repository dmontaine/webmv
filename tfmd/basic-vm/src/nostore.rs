// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The browser build (the `store` feature left out): the few shapes of the database's `txn` and `store` crates that the VM's
//! instruction loop names, so the loop is the same code in both builds.  A run in the browser never has a database (`Vm::db` is
//! always `None`), so none of these is ever called; every file, record and transaction statement stops with `no_db()` first.

/// `txn::Database` of the browser build: nothing.
pub struct Database;

/// `txn::Session` of the browser build: nothing; never made.
pub struct Session;

/// `store::Direction` of the browser build.
#[derive(Clone, Copy)]
pub enum Direction {
    Forward,
}

impl Session {
    pub fn depth(&self) -> usize {
        0
    }
    pub fn begin(&mut self) {}
    pub fn rollback(&mut self) {}
    pub fn in_transaction(&self) -> bool {
        false
    }
    pub fn commit(&mut self) -> Result<(), txn::TxnError> {
        Ok(())
    }
    pub fn range(&mut self, _ks: u32, _from: Option<&[u8]>, _to: Option<&[u8]>, _dir: Direction, _limit: Option<usize>) -> Result<Vec<(Vec<u8>, Vec<u8>)>, String> {
        Ok(Vec::new())
    }
    pub fn read(&mut self, _ks: u32, _key: &[u8]) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

/// The module names the loop uses (`txn::Database`, `txn::Session`).
pub mod txn {
    pub use super::{Database, Session};

    /// `txn::TxnError` of the browser build: the two storage refusals the loop's commit names (never made).
    #[derive(Debug)]
    pub enum TxnError {
        Encrypted,
        Conflict,
        Other,
    }

    impl std::fmt::Display for TxnError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("no database")
        }
    }
}

// ---- the methods of `files.rs` that the rest of the VM calls -------------------------------------------------------------

use crate::value::*;
use crate::vm::*;
use crate::Raise;
use basic_compile::{Clauses, FileOp};

fn no_files(what: &str) -> Raise {
    Raise::new("browser.no_files", format!("{} is not available in the browser: a browser program works with the form's values, never with files or transactions (use a server event)", what))
}

impl Vm {
    /// Every file statement of the browser build: refused (the browser checker already refuses them when the program is written).
    pub(crate) fn file_op(&mut self, op: &FileOp, _cl: Clauses) -> R<()> {
        Err(no_files(&format!("{:?}", op).split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("a file statement").to_string()))
    }
    /// The grants in force must allow this (the same rule as the store build; a browser run has no grants).
    pub(crate) fn need(&self, f: &FileVar, n: crate::Need) -> R<()> {
        if let Some(a) = self.access_now() {
            a.allow(&f.name, n).map_err(|why| Raise::fatal("sys.permission.denied", format!("File {}: {}", f.name, why)))?;
        }
        Ok(())
    }
    pub(crate) fn need_id(&self, f: &FileVar, n: crate::Need, _id: &str) -> R<()> {
        self.need(f, n)
    }
    pub(crate) fn bytes_to_text(b: Vec<u8>) -> R<String> {
        String::from_utf8(b).map_err(|e| Raise::fatal("sys.file.invalid_utf8", format!("The stored record is not valid UTF-8 (byte {})", e.utf8_error().valid_up_to())))
    }
    /// A typed field is read from a catalog, and the browser has none: the text as it is.
    pub(crate) fn typed_read(&mut self, _ty: FieldType, x: String) -> Value {
        Value::Str(x)
    }
    pub(crate) fn recordlocked(&mut self, _a: &[Value]) -> R<Value> {
        Err(no_files("RECORDLOCKED"))
    }
}
