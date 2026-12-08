// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The query language (query design section 4 and the sections it leads to): the sentence
//! grammar and the canonical JSON tree (`ast`, `parse`; the tree is specified in
//! `cleanroom/modules/query/tree.md`), name resolution with permissions (`resolve`), the
//! fixed-rule planner with EXPLAIN (`plan`), evaluation with the design's truth tables
//! (`eval`), running and materialising (`run`), select lists and held results (`lists`) and
//! the renderings of a result set (`result`).
//!
//! Computed fields are evaluated through the process's installed evaluator (`catalog::computed`);
//! saved lists live in `saved`. Not built here (E5): XLSX and PDF output.

pub mod ast;
pub mod convert;
pub mod error;
pub mod eval;
pub mod lists;
pub mod parse;
pub mod plan;
pub mod queryfile;
pub mod render;
pub mod resolve;
pub mod result;
pub mod run;
pub mod saved;

pub use ast::{Query, Verb};
pub use error::{QResult, QueryError};
pub use eval::{Cell, Limits};
pub use lists::{list_cells, HeldBudget, HeldUsage, Holder, ListData, ListRefusal, Lists, Results};
pub use plan::PlanInfo;
pub use resolve::Params;
pub use result::ResultSet;
pub use run::{Engine, Input, Output, RunCtx};

/// What the query layer asks of its caller: the caller's rights and the keys of encrypted
/// fields. Rights are applied while names are resolved; a masked field is never compared.
pub trait Host {
    /// May the caller read the file at all?
    fn may_read(&self, file: &str) -> bool;
    /// May the caller see the field at this position of the file in clear?
    fn may_decrypt(&self, file: &str, pos: u32) -> bool;
    /// The record as the caller may see it: encrypted fields decrypted for those who may
    /// decrypt, masked for the rest. Only called for files that have encrypted fields.
    fn present(&self, file: &str, ks: u32, id: &[u8], stored: &[u8], encrypted: &[u32]) -> Vec<u8>;
    /// One returned record of a sensitive file or field: the read is audited. False when the
    /// audit trail could not be written: the answer is then not given (fail closed).
    fn audit_read(&self, file: &str, id: &[u8], fields: &[u32]) -> bool;
}

/// A host that allows everything and has no encrypted fields (the command line, tests).
pub struct OpenHost;

impl Host for OpenHost {
    fn may_read(&self, _file: &str) -> bool {
        true
    }
    fn may_decrypt(&self, _file: &str, _pos: u32) -> bool {
        true
    }
    fn present(&self, _file: &str, _ks: u32, _id: &[u8], stored: &[u8], _encrypted: &[u32]) -> Vec<u8> {
        stored.to_vec()
    }
    fn audit_read(&self, _file: &str, _id: &[u8], _fields: &[u32]) -> bool {
        true
    }
}
