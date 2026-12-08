// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Sequential files and OSREAD / OSWRITE / OSDELETE (design section 10).  The VM never touches the
//! operating system itself: each statement is gated (no `os` for computed fields and triggers; the
//! user's `os` grant AND an administrator's trust of the program's source) and then sent to a
//! helper process that is confined to the paths of the trust.

use crate::vm::*;
use crate::*;
use basic_compile::{Clauses, OsOp};

impl Vm {
    fn os_name(op: OsOp) -> &'static str {
        match op {
            OsOp::OpenSeq { .. } => "OPENSEQ",
            OsOp::ReadSeq => "READSEQ",
            OsOp::WriteSeq { .. } => "WRITESEQ",
            OsOp::WriteBlk => "WRITEBLK",
            OsOp::WeofSeq => "WEOFSEQ",
            OsOp::CloseSeq => "CLOSESEQ",
            OsOp::OsRead => "OSREAD",
            OsOp::OsWrite => "OSWRITE",
            OsOp::OsDelete => "OSDELETE",
        }
    }

    fn seq_of(v: &Value) -> R<(u32, u32)> {
        match v {
            Value::Seq(h, n) => Ok((*h, *n)),
            _ => Err(Raise::new("sys.file.not_open", "the variable is not an open sequential file")),
        }
    }

    /// The helper session for the current program's trust, started on first use.
    fn os_session(&mut self, hash: u64, permit: &OsPermit) -> R<usize> {
        if let Some(i) = self.os.iter().position(|(h, _)| *h == hash) {
            return Ok(i);
        }
        let trust = self.trust.clone().ok_or_else(|| Raise::fatal("sys.os.refused", "the operating system is not available to this run"))?;
        let s = trust.os_spawn(permit).map_err(|e| Raise::fatal("sys.os.helper", format!("the helper process could not start: {}", e)))?;
        self.os.push((hash, s));
        Ok(self.os.len() - 1)
    }

    pub(crate) fn os_op(&mut self, op: OsOp, cl: Clauses) -> R<()> {
        self.flag = 0;
        self.tick()?;
        // df50 (S9): an operating-system operation stops a `safe function`
        self.guard_safe("an operating-system operation")?;
        // the operands, off the stack first
        let mut path = String::new();
        let mut data = String::new();
        let mut seq = (0u32, 0u32);
        let mut mode = 0u8;
        let req_op: &'static str;
        match op {
            OsOp::OpenSeq { mode: m } => {
                path = self.pop_s()?;
                mode = m;
                req_op = "openseq";
            }
            OsOp::ReadSeq => {
                seq = Vm::seq_of(&self.pop()?)?;
                req_op = "readseq";
            }
            OsOp::WriteSeq { flush } => {
                seq = Vm::seq_of(&self.pop()?)?;
                data = self.pop_s()?;
                req_op = if flush { "writeseqf" } else { "writeseq" };
            }
            OsOp::WriteBlk => {
                seq = Vm::seq_of(&self.pop()?)?;
                data = self.pop_s()?;
                req_op = "writeblk";
            }
            OsOp::WeofSeq => {
                seq = Vm::seq_of(&self.pop()?)?;
                req_op = "weofseq";
            }
            OsOp::CloseSeq => {
                seq = Vm::seq_of(&self.pop()?)?;
                req_op = "closeseq";
            }
            OsOp::OsRead => {
                path = self.pop_s()?;
                req_op = "osread";
            }
            OsOp::OsWrite => {
                path = self.pop_s()?;
                data = self.pop_s()?;
                req_op = "oswrite";
            }
            OsOp::OsDelete => {
                path = self.pop_s()?;
                req_op = "osdelete";
            }
        }
        let name = Vm::os_name(op);
        // the gates
        if self.cfg.no_os || self.cfg.read_only {
            return Err(Raise::fatal("sys.os.refused", format!("{} is refused: computed fields and triggers never reach the operating system", name)));
        }
        let prog = self.fr().prog.clone();
        let Some(trust) = self.trust.clone() else {
            return Err(Raise::fatal("sys.os.refused", format!("{} is refused: this run has no operating-system access", name)));
        };
        let permit = match trust.os_permit(&prog) {
            Ok(p) => p,
            Err(OsDenied::NoGrant) => {
                return Err(Raise::fatal("sys.os.no_grant", format!("{} is refused: the user has no os grant in this database", name)));
            }
            Err(OsDenied::NotApproved) => {
                return Err(Raise::fatal(
                    "sys.os.not_approved",
                    format!("{} is refused: no administrator has trusted this program's source (hash {:016x}) for operating-system access", name, prog.source_hash),
                ));
            }
            Err(OsDenied::Never(why)) => return Err(Raise::fatal("sys.os.refused", format!("{} is refused: {}", name, why))),
        };
        let idx = match op {
            OsOp::OpenSeq { .. } | OsOp::OsRead | OsOp::OsWrite | OsOp::OsDelete => self.os_session(prog.source_hash, &permit)?,
            _ => {
                let i = seq.0 as usize;
                if i >= self.os.len() {
                    return Err(Raise::new("sys.file.not_open", "the variable is not an open sequential file"));
                }
                i
            }
        };
        let req = OsRequest { op: req_op, path, data, handle: seq.1, mode };
        let reply = self.os[idx].1.call(&req).map_err(|e| Raise::fatal("sys.os.helper", format!("the helper process failed: {}", e)))?;
        let want_value = matches!(op, OsOp::OpenSeq { .. } | OsOp::ReadSeq | OsOp::OsRead);
        match reply {
            OsReply::Ok => {
                self.status = 0;
            }
            OsReply::Handle { handle, existed } => {
                self.status = 0;
                self.push(Value::Seq(idx as u32, handle));
                // ELSE: the file was not there (the variable is usable: the first write makes it); STATUS() stays 0
                if !existed {
                    self.flag = 1;
                }
            }
            OsReply::Text(t) => {
                self.status = 0;
                let sz = t.len() + 24;
                self.account(0, sz)?;
                self.account(sz, 0)?;
                self.push(Value::Str(t));
            }
            OsReply::Missing => {
                self.flag = 1;
                self.status = 3006;
                if want_value {
                    self.push(if matches!(op, OsOp::OpenSeq { .. }) { Value::Unassigned } else { Value::s("") });
                }
            }
            OsReply::Failed(msg) => {
                if want_value {
                    self.push(if matches!(op, OsOp::OpenSeq { .. }) { Value::Unassigned } else { Value::s("") });
                }
                if cl.error {
                    self.flag = 3;
                    self.status = 1;
                } else {
                    return Err(Raise::new("sys.file.error", format!("{}: {}", name, msg)));
                }
            }
        }
        Ok(())
    }
}
