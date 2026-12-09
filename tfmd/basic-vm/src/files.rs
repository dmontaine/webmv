// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! File, lock, select-list and transaction statements on `txn` and `locks`, and the stored-form
//! boundary: tagged values on the way in and checked typed writes on the way out (design section 7).  Every program sees the
//! stored forms as they are; the old `$LEGACY.FORMS` mode (a day number, a scaled integer) is gone (names row 120).

use crate::value::*;
use crate::vm::*;
use crate::Raise;
use basic_compile::{Clauses, FileOp};
use locks::{LockError, Mode, Target};
use std::sync::Arc;
use store::Direction;
use text::Decimal;
use txn::TxnError;

fn fixed(d: &Decimal, scale: u8) -> String {
    let s = d.round(scale).to_string_precision(28);
    let (ip, fp) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s, String::new()),
    };
    let mut f = fp;
    while f.len() < scale as usize {
        f.push('0');
    }
    if scale == 0 {
        ip
    } else {
        format!("{}.{}", ip, f)
    }
}

/// Does the text fit the field's type: the stored form of a date, a time, a datetime or a number, or
/// the ISO form of one of the first three, which `stored_form` converts when the record is written?
pub(crate) fn fits(ty: FieldType, x: &str) -> bool {
    match ty {
        FieldType::Text => true,
        FieldType::Date | FieldType::Time | FieldType::DateTime => stored_form(ty, x).is_some(),
        FieldType::Number { .. } => Decimal::parse(x).is_ok(),
    }
}

/// The stored form of text given for a date, time or datetime field: the text itself when it is the
/// stored form, the converted text when it is ISO (a time with more than two fraction digits is not
/// converted: WebMV never rounds), None when it is neither.
pub(crate) fn stored_form(ty: FieldType, x: &str) -> Option<String> {
    let t = match ty {
        FieldType::Date => catalog::FieldType::Date,
        FieldType::Time => catalog::FieldType::Time,
        FieldType::DateTime => catalog::FieldType::DateTime,
        _ => return None,
    };
    if t.validity(x) == catalog::Validity::Value {
        return Some(x.to_string());
    }
    catalog::value::from_iso(&t, x)
}

/// The field a catalog rule refused, when the refusal is of a VALUE that does not fit (the catalog writes `FILE ID: FIELD holds ...`,
/// `FIELD is required`, `FIELD refers to ...`, `FIELD 'v' is already held by ...`): the field's catalog spelling.  None for a refusal that
/// is not about the value written (a delete or change of a record others refer to, an index that could not be kept, a formula).
fn rule_violation_field(m: &str) -> Option<String> {
    if m.starts_with("cannot ") {
        return None;
    }
    let (_, rest) = m.split_once(": ")?;
    let (field, tail) = rest.split_once(' ')?;
    let fits = tail.starts_with("is required") || tail.starts_with("holds '") || tail.starts_with("refers to '") || (tail.starts_with('\'') && tail.contains("is already held by"));
    (fits && !field.is_empty()).then(|| field.to_string())
}

/// A record on its way to storage.  Returns the text to store and how many typed fields hold a value that does not fit
/// (an Invalid value written as its original text, the unchecked field's right).  A CHECKED field refuses such a value
/// with `record.invalid`, naming the field.
fn to_stored(info: &FileInfo, rec: &str) -> R<(String, u64)> {
    let mut out = rec.to_string();
    let mut unfit = 0u64;
    for (i, f) in info.fields.iter().enumerate() {
        if f.ty == FieldType::Text {
            continue;
        }
        let x = text::darray::extract(rec, i as i64 + 1, 0, 0);
        if x.is_empty() || x.bytes().any(|b| b == 0x1e || b == 0x1f) {
            continue;
        }
        if !fits(f.ty, x) {
            if f.checked {
                return Err(Raise::new(
                    "record.invalid",
                    format!("field {} ({}) of {} is checked and {:?} is not a valid {}", i + 1, f.name, info.name, crate::error::clip(x), type_word(f.ty)),
                )
                .with_field(&f.name));
            }
            // an unchecked field keeps what was written, as the catalog stores it, and the run counts it
            unfit += 1;
            continue;
        }
        let bad = |what: &str| Raise::new("record.invalid", format!("field {} ({}) of {} is {}: cannot store {:?}", i + 1, f.name, info.name, what, x)).with_field(&f.name);
        let stored = match f.ty {
            // the stored form is digits; text in the ISO form is converted to it
            FieldType::Date => stored_form(f.ty, x).ok_or_else(|| bad("a date and needs YYYYMMDD (or ISO YYYY-MM-DD, which is stored as digits; a day number is refused)"))?,
            FieldType::Time => stored_form(f.ty, x).ok_or_else(|| bad("a time and needs HHMMSSCC (or ISO HH:MM:SS, with at most two fraction digits)"))?,
            FieldType::DateTime => stored_form(f.ty, x).ok_or_else(|| bad("a datetime and needs YYYYMMDDHHMMSSCC (or ISO YYYY-MM-DDTHH:MM:SS, with at most two fraction digits)"))?,
            FieldType::Number { scale } => {
                let d = Decimal::parse(x).map_err(|_| bad("a number"))?;
                if d.round(scale) != d {
                    return Err(scale_err(info, i, x, scale));
                }
                fixed(&d, scale)
            }
            FieldType::Text => x.to_string(),
        };
        if stored != x {
            out = text::darray::replace(&out, i as i64 + 1, 0, 0, &stored).map_err(Raise::text)?;
        }
    }
    Ok((out, unfit))
}

/// The stored record `cur` in the form a write puts its plain fields in (`to_stored`, the encrypted fields held aside as the write does):
/// an unchanged group whose stored text is not in that form is compared with what is written like with like (delta review 2, N4).
fn plain_view(info: &FileInfo, cur: &str) -> String {
    let mut t = cur.to_string();
    info.take_sealed(&mut t);
    match to_stored(info, &t) {
        Ok((s, _)) => s,
        Err(_) => cur.to_string(),
    }
}

fn type_word(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Text => "text",
        FieldType::Date => "date",
        FieldType::Time => "time",
        FieldType::DateTime => "datetime",
        FieldType::Number { .. } => "number",
    }
}

fn scale_err(info: &FileInfo, i: usize, x: &str, scale: u8) -> Raise {
    Raise::new("sys.data.scale", format!("field {} ({}) of {} holds {} decimal places; {:?} has more, and WebMV never rounds money silently: ROUND it first", i + 1, info.fields[i].name, info.name, scale, x))
}

fn conflicts(held: Mode, held_target: &Target, wanted: Mode) -> bool {
    if matches!(held_target, Target::File(_)) || held == Mode::Exclusive {
        return true;
    }
    match (held, wanted) {
        (Mode::Update, _) => true,
        (Mode::Shared, Mode::Update) | (Mode::Shared, Mode::Exclusive) => true,
        _ => false,
    }
}

impl Vm {
    /// The file an operation works on, as the catalog has it NOW (DF-8, V1, V2, V2a): a file value taken before the catalog changed is
    /// looked up again by its name here, before every use.
    fn file_of(&mut self, v: &Value) -> R<Arc<FileVar>> {
        match v {
            // a group's file value (`f{'g'}`) is for `..fields` only: it has the parent's keyspace and a renumbered field list, so it is
            // refused in every record operation - first as the parent file is (the grants and the files a program may never open), then
            // as the wrong kind of value (DF-4, security review S1)
            Value::File(f) if f.name.contains('.') => {
                let base = f.name.split('.').next().unwrap_or_default();
                if let Some(a) = self.access_now() {
                    a.allow_id(base, crate::Need::Read, "").map_err(|why| {
                        a.refused(base, crate::Need::Read, "", "sys.permission.denied");
                        Raise::fatal("sys.permission.denied", format!("File {}: {}", base, why))
                    })?;
                }
                Err(Raise::new("value.wrong_kind", format!("{} is a group of {}: its members are listed by `..fields`, and it is no file to read, write or clear (use {})", f.name, base, base)))
            }
            Value::File(f) => self.fresh_file_var(f),
            Value::Unassigned => Err(Raise::unassigned("file variable")),
            _ => Err(Raise::new("sys.program.datatype.not_file", "A file variable was expected: the value is not an open file")),
        }
    }

    /// DF-74 (S1): tells the session which files the access in force AT THIS WRITE may read (a definer's frame, else the caller's): a
    /// checked ref the write adds is judged by it.  A run with no access at all (the command line, `wmv basic test`) is unrestricted.
    pub(crate) fn sync_write_access(&mut self) {
        let access = self.access_now();
        if let Some(d) = self.db.as_mut() {
            let pred: txn::Readable = match access {
                Some(a) => std::sync::Arc::new(move |file: &str| a.allow(file, crate::Need::Read).is_ok()),
                None => txn::all_readable(),
            };
            d.session.set_write_access(Some(pred));
        }
    }

    /// The grants in force (a definer's inside its subroutine, else the caller's) must allow this.
    pub(crate) fn need(&self, f: &FileVar, n: crate::Need) -> R<()> {
        self.need_id(f, n, "")
    }

    /// As `need`, for the record `id` (a refused write is audited under that file and record).
    pub(crate) fn need_id(&self, f: &FileVar, n: crate::Need, id: &str) -> R<()> {
        // df50 (S9): the gate of every use of a file's contents (`has`, `keys`, `select`, `count`, `for each` over a file value, a ref followed)
        self.guard_safe(&format!("the file {}", f.name.to_uppercase()))?;
        if let Some(a) = self.access_now() {
            a.allow_id(&f.name, n, id).map_err(|why| {
                a.refused(&f.name, n, id, "sys.permission.denied");
                Raise::fatal("sys.permission.denied", format!("File {}: {}", f.name, why))
            })?;
        }
        Ok(())
    }

    fn probe(&self, ks: u32, id: Option<&[u8]>, wanted: Mode) -> Option<u64> {
        let d = self.db.as_ref()?;
        let me = d.session.id();
        for li in d.db.locks().list() {
            if li.waiting || li.session == me {
                continue;
            }
            let hits = match (&li.target, id) {
                (Target::Record(k, i), Some(id)) => *k == ks && i.as_slice() == id,
                (Target::Record(k, _), None) => *k == ks,
                (Target::File(k), _) => *k == ks,
            };
            if hits && conflicts(li.mode, &li.target, wanted) {
                return Some(li.session);
            }
        }
        None
    }

    /// DF-74 (R3, S11): the run-time error of a ref refusal, and the programs' refusals log entry - the REFUSED WRITE of the record being
    /// written (its file and id, `Need::Write`), never the target; the target file stays in the message only.
    pub(crate) fn ref_refused(&self, e: &TxnError) -> Raise {
        let TxnError::Refused { file, field, written, .. } = e else { return Raise::fatal("sys.permission.denied", e.to_string()) };
        if let Some(a) = self.access_now() {
            a.refused(&written.0, crate::Need::Write, &written.1, "sys.permission.denied");
        }
        Raise::fatal("sys.permission.denied", format!("{} refers to records of {}, which you may not read: an administrator may give you that right", field, file))
    }

    /// Turn a storage error into the statement's outcome: a clause, or a run-time error.
    fn failed(&mut self, e: TxnError, cl: Clauses) -> R<()> {
        match e {
            TxnError::Lock(LockError::Locked { holder }) => {
                if cl.locked {
                    self.flag = 2;
                    self.status = holder as i64;
                    Ok(())
                } else if cl.error {
                    self.flag = 3;
                    self.status = holder as i64;
                    Ok(())
                } else {
                    Err(Raise::new("sys.lock.refused", format!("The record is locked by session {}: the write was refused (a lock is mandatory)", holder)))
                }
            }
            TxnError::Lock(LockError::Timeout) => {
                if cl.locked {
                    self.flag = 2;
                    self.status = 0;
                    Ok(())
                } else {
                    Err(Raise::new("sys.lock.timeout", "Timed out waiting for a lock held by another session"))
                }
            }
            // a lock that can never be granted: waiting would close a cycle of sessions waiting on each other
            TxnError::Lock(LockError::Deadlock) => Err(Raise::new("sys.lock.refused", "The record is held by a session that is itself waiting for this one: a deadlock, so the write was refused")),
            TxnError::Trigger(m) => match rule_violation_field(&m) {
                // a value that does not fit a checked field is the program's data, not something it caused (names decision 13)
                Some(field) => Err(Raise::new("record.invalid", format!("A trigger refused the change: {}", m)).with_field(&field)),
                None => Err(Raise::new("sys.trigger.refused", format!("A trigger refused the change: {}", m))),
            },
            // storage refused plain text at an encrypted position, or a record changed under the transaction (DF-8 B1, B2, B8)
            e @ TxnError::Encrypted { .. } => Err(Raise::new("record.encrypted", e.to_string())),
            e @ TxnError::Conflict { .. } => Err(Raise::new("record.conflict", e.to_string())),
            // DF-74 (R3): a checked ref to records the access in force may not read - as every other refusal of a right (Q3)
            e @ TxnError::Refused { .. } => Err(self.ref_refused(&e)),
            other => {
                if cl.error {
                    self.flag = 3;
                    self.status = 1;
                    Ok(())
                } else {
                    Err(Raise::new("sys.file.error", other.to_string()))
                }
            }
        }
    }

    /// Does this session already hold a lock on the record (before the statement takes its own)?
    fn held_before(&mut self, ks: u32, id: &str) -> bool {
        let Some(d) = self.db.as_mut() else { return false };
        let rid = d.session.resolve_id(ks, id.as_bytes()).unwrap_or_else(|_| id.as_bytes().to_vec());
        let me = d.session.id();
        d.db.locks().held_mode(me, &Target::Record(ks, rid)).is_some()
    }

    /// Let the record go after a statement that took the lock itself ended without writing (delta review 3, T1 / T3): never a lock the
    /// program held before, never inside a transaction.
    fn release_taken(&mut self, ks: u32, id: &str, took: bool) {
        if !took {
            return;
        }
        if let Some(d) = self.db.as_mut() {
            if !d.session.in_transaction() {
                d.session.unlock_record(ks, id.as_bytes());
            }
        }
    }

    /// The old-style write's text, ready to store: a field's replacement made, the encrypted fields settled against the stored record, the
    /// typed fields converted.  None: the statement ended in a clause (`failed`).
    fn write_prepared(&mut self, f: &FileVar, id: &str, fld: Option<i64>, mut rec: String, cl: Clauses) -> R<Option<String>> {
        if let Some(n) = fld {
            let cur = {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.read(f.ks, id.as_bytes()) {
                    Ok(Some(b)) => Vm::bytes_to_text(b)?,
                    Ok(None) => String::new(),
                    Err(e) => return self.failed(e, cl).map(|_| None),
                }
            };
            rec = text::darray::replace(&cur, n, 0, 0, &rec).map_err(Raise::text)?;
        }
        // an encrypted field cannot be set or changed here (no field key): what was read (the mask) keeps its stored seal (DF-4)
        let mut pending: Option<(Vec<(usize, String)>, Option<String>)> = None;
        if let Some(info) = f.info.as_ref().filter(|i| i.has_encrypted()) {
            let held = info.take_sealed(&mut rec);
            // the stored text now, never the transaction's snapshot (V4)
            let cur = {
                let d = self.db.as_mut().ok_or_else(no_db)?;
                let rid = d.session.resolve_id(f.ks, id.as_bytes()).unwrap_or_else(|_| id.as_bytes().to_vec());
                match d.session.read_committed(f.ks, &rid) {
                    Ok(Some(b)) => Some(Vm::bytes_to_text(b)?),
                    Ok(None) => None,
                    Err(e) => return self.failed(e, cl).map(|_| None),
                }
            };
            pending = Some((held, cur));
        }
        if let Some(info) = &f.info {
            let (stored, unfit) = to_stored(info, &rec)?;
            rec = stored;
            self.invalid.written += unfit;
        }
        // judged once, on the text that would be stored, against the stored record (a group with an encrypted member must be exactly
        // as stored; an encrypted field only as read)
        let mut sealed_back: Vec<(usize, String)> = Vec::new();
        if let (Some(info), Some((held, cur))) = (f.info.as_ref(), pending) {
            let plain = cur.as_deref().map(|c| plain_view(info, c));
            match info.check_sealed(&held, cur.as_deref(), plain.as_deref(), &rec) {
                Ok(b) => sealed_back = b,
                Err(m) => return Err(Raise::new("record.encrypted", m)),
            }
        }
        for (i, was) in &sealed_back {
            rec = text::darray::replace(&rec, *i as i64 + 1, 0, 0, was).map_err(Raise::text)?;
        }
        if rec.len() > text::MAX_STRING_BYTES {
            return Err(Raise::fatal("sys.limit.memory", "Operation exceeds the maximum string size"));
        }
        Ok(Some(rec))
    }

    pub(crate) fn bytes_to_text(b: Vec<u8>) -> R<String> {
        String::from_utf8(b).map_err(|e| Raise::fatal("sys.file.invalid_utf8", format!("The stored record is not valid UTF-8 (byte {})", e.utf8_error().valid_up_to())))
    }

    /// The text of a typed field as a value: tagged by the field's type when it fits, an Invalid value (keeping the
    /// text, counted as read) when it does not.
    pub(crate) fn typed_read(&mut self, ty: FieldType, x: String) -> Value {
        // what is stored is read as it is: a value in the ISO form is not a valid stored one (the move
        // converts every one it finds), so it reads as an Invalid value, as `catalog check` counts it
        let strict = match ty {
            FieldType::Date | FieldType::Time | FieldType::DateTime => stored_form(ty, &x).is_some_and(|s| s == x),
            other => fits(other, &x),
        };
        if !strict {
            self.invalid.read += 1;
            return Value::Invalid(x);
        }
        match ty {
            FieldType::Date => Value::Tag(TagKind::Date, x),
            FieldType::Time => Value::Tag(TagKind::Time, x),
            FieldType::DateTime => Value::Tag(TagKind::DateTime, x),
            FieldType::Number { scale } => Value::Tag(TagKind::Dec(scale), x),
            FieldType::Text => Value::Str(x),
        }
    }

    fn record_value(&self, f: &FileVar, text_: String) -> R<Value> {
        match &f.info {
            Some(info) if info.fields.iter().any(|x| x.ty != FieldType::Text) => Ok(Value::Rec(text_, Arc::new(info.fields.iter().map(|x| x.ty).collect()))),
            _ => Ok(Value::Str(text_)),
        }
    }

    pub(crate) fn file_op(&mut self, op: &FileOp, cl: Clauses) -> R<()> {
        self.flag = 0;
        self.tick()?;
        // df50 (S9): every file operation, a saved select list included, stops a `safe function`
        self.guard_safe("a file operation")?;
        if self.cfg.read_only
            && matches!(
                op,
                FileOp::Write { .. }
                    | FileOp::PutRec { .. }
                    | FileOp::DelRec
                    | FileOp::Delete { .. }
                    | FileOp::ClearFile
                    | FileOp::SaveList
                    | FileOp::DeleteList
                    | FileOp::RecordLock { update: true }
                    | FileOp::Read { lock: 2, .. }
                    | FileOp::FileLock
                    | FileOp::TaskLock
            )
        {
            return Err(Raise::new("sys.read_only", "this run is read-only (a computed field): it may read files but not write, delete or lock them for update"));
        }
        match op {
            FileOp::Open => {
                let name = self.pop_s()?;
                self.sync_views();
                let d = self.db.as_ref().ok_or_else(no_db)?;
                match d.catalog.file(&name) {
                    Some(info) => {
                        // a file with encrypted fields the grants keep a program from (a run by the server) is refused at once, as every later
                        // use of it would be (clarification 21)
                        if info.has_encrypted() {
                            self.need(&FileVar { name: info.name.clone(), ks: info.keyspace, info: None, gen: self.view_gen }, crate::Need::Read)?;
                        }
                        self.status = 0;
                        let fv = FileVar { name: info.name.clone(), ks: info.keyspace, info: Some(info), gen: self.view_gen };
                        self.push(Value::File(Arc::new(fv)));
                    }
                    None => {
                        self.flag = 1;
                        self.status = 3007;
                        self.push(Value::Unassigned);
                    }
                }
            }
            FileOp::Close => {
                let v = self.pop()?;
                if matches!(v, Value::Seq(..)) {
                    // CLOSE of a sequential file closes it in the helper
                    self.push(v);
                    return self.os_op(basic_compile::OsOp::CloseSeq, cl);
                }
                // (closing a group's file value is harmless: it holds nothing open)
                if !matches!(&v, Value::File(f) if f.name.contains('.')) {
                    self.file_of(&v)?;
                }
            }
            FileOp::Read { lock, field } => {
                let fld = if *field { Some(self.pop_i()?) } else { None };
                let id = self.pop_s()?;
                let fv = self.pop()?;
                let mut f = self.file_of(&fv)?;
                self.need_id(&f, crate::Need::Read, &id)?;
                if *lock > 0 {
                    self.need_id(&f, crate::Need::Write, &id)?;
                }
                if self.db.is_none() {
                    return Err(no_db());
                }
                if *lock > 0 {
                    let mode = if *lock == 2 { Mode::Update } else { Mode::Shared };
                    if cl.locked {
                        if let Some(h) = self.probe(f.ks, Some(id.as_bytes()), mode) {
                            self.flag = 2;
                            self.status = h as i64;
                            self.push(Value::s(""));
                            return Ok(());
                        }
                    }
                    let r = self.db.as_mut().unwrap().session.lock_record(f.ks, id.as_bytes(), mode);
                    if let Err(e) = r {
                        self.push(Value::s(""));
                        return self.failed(e, cl);
                    }
                }
                // (DF-15 P2) a catalog change during the read: the value is dropped and read again by the file as it is now (a lock taken
                // above is kept), at most three reads
                let mut attempt = 1;
                let r = loop {
                    crate::pause::pause();
                    let r = self.db.as_mut().unwrap().session.read(f.ks, id.as_bytes());
                    if !matches!(r, Ok(Some(_))) || !self.view_moved() {
                        break r;
                    }
                    if attempt == 3 {
                        self.push(Value::s(""));
                        return Err(Vm::view_conflict(&f.name, &id));
                    }
                    attempt += 1;
                    f = self.file_of(&fv)?;
                    self.need_id(&f, crate::Need::Read, &id)?;
                    if *lock > 0 {
                        self.need_id(&f, crate::Need::Write, &id)?;
                    }
                };
                match r {
                    Err(e) => {
                        self.push(Value::s(""));
                        return self.failed(e, cl);
                    }
                    Ok(None) => {
                        self.flag = 1;
                        self.status = 3006;
                        self.push(Value::s(""));
                    }
                    Ok(Some(b)) => {
                        self.status = 0;
                        let t = Vm::bytes_to_text(b)?;
                        // an encrypted field reads as the mask: this run holds no field key (DF-4)
                        let t = match &f.info {
                            Some(info) => info.shield(&t),
                            None => t,
                        };
                        let v = match fld {
                            None => self.record_value(&f, t)?,
                            Some(0) => Value::Str(id),
                            Some(n) => {
                                let rv = self.record_value(&f, t)?;
                                let x = text::darray::extract(sv(&rv)?, n, 0, 0).to_string();
                                match &rv {
                                    Value::Rec(_, ty) if n as usize <= ty.len() && !x.is_empty() => self.typed_read(ty[n as usize - 1], x),
                                    _ => Value::Str(x),
                                }
                            }
                        };
                        let sz = v.size();
                        self.account(0, sz)?;
                        self.account(sz, 0)?;
                        self.push(v);
                    }
                }
            }
            FileOp::Write { keep, field } => {
                // the stack (the compiler's order, DF-8 clarification 12): value, [field], id, file
                let fv = self.pop()?;
                let id = self.pop_s()?;
                let fld = if *field { Some(self.pop_i()?) } else { None };
                let val = self.pop()?;
                let f = self.file_of(&fv)?;
                self.need_id(&f, crate::Need::Write, &id)?;
                if id.is_empty() {
                    return Err(Raise::new("sys.file.illegal_id", "Illegal record id: it is empty"));
                }
                // the one id rule, as on every path that writes an id: no tab or other control character, no leading or trailing space
                if let Err(why) = catalog::idrule::check(&id) {
                    return Err(Raise::new("sys.file.illegal_id", format!("Illegal record id {:?}: {}", crate::error::clip(&id), why)));
                }
                let rec = sv(&val)?.to_string();
                // a file with encrypted fields: the stored record is read and judged under its lock, so nothing can change between the read
                // of it and this write (as `write record` does)
                let guarded = f.info.as_ref().is_some_and(|i| i.has_encrypted());
                let was_held = guarded && self.held_before(f.ks, &id);
                if guarded {
                    let d = self.db.as_mut().ok_or_else(no_db)?;
                    if let Err(e) = d.session.lock_record_waiting(f.ks, id.as_bytes(), Mode::Update) {
                        return self.failed(e, cl);
                    }
                }
                // a lock THIS statement took (not one the program held before) is let go on every way out without a write (delta review 2, N2;
                // review 3, T1 / T3) - unless the statement keeps its lock (`writeu`) or a transaction holds it
                let took = guarded && !was_held && !*keep;
                let rec = match self.write_prepared(&f, &id, fld, rec, cl) {
                    Ok(Some(r)) => r,
                    other => {
                        self.release_taken(f.ks, &id, took);
                        return other.map(|_| ());
                    }
                };
                self.sync_write_access();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.write_waiting(f.ks, id.as_bytes(), rec.as_bytes()) {
                    Ok(()) => {
                        self.status = 0;
                        if !*keep && !d.session.in_transaction() {
                            d.session.unlock_record(f.ks, id.as_bytes());
                        }
                    }
                    Err(e) => {
                        self.release_taken(f.ks, &id, took);
                        return self.failed(e, cl);
                    }
                }
            }
            FileOp::Delete { keep } => {
                let id = self.pop_s()?;
                let fv = self.pop()?;
                let f = self.file_of(&fv)?;
                self.need_id(&f, crate::Need::Delete, &id)?;
                self.sync_write_access();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.delete_waiting(f.ks, id.as_bytes()) {
                    Ok(()) => {
                        self.status = 0;
                        if !*keep && !d.session.in_transaction() {
                            d.session.unlock_record(f.ks, id.as_bytes());
                        }
                    }
                    Err(e) => return self.failed(e, cl),
                }
            }
            FileOp::ClearFile => {
                let fv = self.pop()?;
                let f = self.file_of(&fv)?;
                self.need(&f, crate::Need::Delete)?;
                self.sync_write_access();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                let rows = d.session.range(f.ks, None, None, Direction::Forward, None);
                match rows {
                    Err(e) => return self.failed(e, cl),
                    Ok(rows) => {
                        for (k, _) in rows {
                            let d = self.db.as_mut().ok_or_else(no_db)?;
                            if let Err(e) = d.session.delete_waiting(f.ks, &k) {
                                return self.failed(e, cl);
                            }
                        }
                    }
                }
            }
            FileOp::RecordLock { update } => {
                let id = self.pop_s()?;
                let fv = self.pop()?;
                let f = self.file_of(&fv)?;
                let mode = if *update { Mode::Update } else { Mode::Shared };
                if cl.locked {
                    if let Some(h) = self.probe(f.ks, Some(id.as_bytes()), mode) {
                        self.flag = 2;
                        self.status = h as i64;
                        return Ok(());
                    }
                }
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if let Err(e) = d.session.lock_record(f.ks, id.as_bytes(), mode) {
                    return self.failed(e, cl);
                }
            }
            FileOp::FileLock => {
                let fv = self.pop()?;
                let f = self.file_of(&fv)?;
                if cl.locked {
                    if let Some(h) = self.probe(f.ks, None, Mode::Exclusive) {
                        self.flag = 2;
                        self.status = h as i64;
                        return Ok(());
                    }
                }
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if let Err(e) = d.session.lock_file(f.ks) {
                    return self.failed(e, cl);
                }
            }
            FileOp::FileUnlock => {
                let fv = self.pop()?;
                let f = self.file_of(&fv)?;
                let d = self.db.as_mut().ok_or_else(no_db)?;
                d.db.locks().release(d.session.id(), &Target::File(f.ks));
            }
            FileOp::Release(n) => {
                let id = if *n >= 2 { Some(self.pop_s()?) } else { None };
                let fv = if *n >= 1 { Some(self.pop()?) } else { None };
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match (fv, id) {
                    (Some(Value::File(f)), Some(id)) => d.session.unlock_record(f.ks, id.as_bytes()),
                    (Some(Value::File(f)), None) => {
                        for (t, _) in d.db.locks().held_by(d.session.id()) {
                            let same = match &t {
                                Target::Record(k, _) | Target::File(k) => *k == f.ks,
                            };
                            if same {
                                d.db.locks().release(d.session.id(), &t);
                            }
                        }
                    }
                    (None, _) => {
                        for (t, _) in d.db.locks().held_by(d.session.id()) {
                            d.db.locks().release(d.session.id(), &t);
                        }
                    }
                    _ => return Err(Raise::new("sys.program.datatype.not_file", "RELEASE needs a file variable")),
                }
            }
            FileOp::Select { sorted: _, to_var, has_n } => {
                let n = if *has_n { self.pop_i()? } else { 0 };
                // (a record read with `read(file, id)` is the stored text: `select record to list` takes its fields as ids, as a dynamic array)
                let fv = match self.pop()? {
                    Value::Record(_, t) => Value::Str(t),
                    other => other,
                };
                if !(0..=10).contains(&n) {
                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                }
                let ids: Vec<String> = if let Value::Str(s) = &fv {
                    // SELECT of a dynamic array in place of a file: its fields are the ids
                    if s.is_empty() { Vec::new() } else { s.split('\u{1d}').map(|x| x.to_string()).collect() }
                } else {
                    let f = self.file_of(&fv)?;
                    self.need(&f, crate::Need::Read)?;
                    let d = self.db.as_mut().ok_or_else(no_db)?;
                    let rows = d.session.range(f.ks, None, None, Direction::Forward, None);
                    match rows {
                        Ok(r) => r.into_iter().map(|(k, _)| String::from_utf8_lossy(&k).into_owned()).collect(),
                        Err(e) => return self.failed(e, cl),
                    }
                };
                let count = ids.len();
                if *to_var {
                    // a list in a variable is a value of the run (a peak check, as it always was)
                    let bytes = Vm::sel_bytes(&ids);
                    self.account(0, bytes)?;
                    self.account(bytes, 0)?;
                    self.session.at_vars.insert("selected".into(), count.to_string());
                    self.push(Value::List(SelList::from_ids(ids)));
                } else {
                    // a list in a slot is held, so it is charged for as long as it is (DF-29 FD29-7)
                    self.put_slot(n as usize, SelList::from_ids(ids))?;
                    self.session.at_vars.insert("selected".into(), count.to_string());
                }
            }
            FileOp::ReadNext { from } => {
                let (id, back) = match from {
                    0 => (self.session.lists[0].as_mut().and_then(|l| l.next_id()), None),
                    1 => {
                        let n = self.pop_i()?;
                        if !(0..=10).contains(&n) {
                            return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                        }
                        (self.session.lists[n as usize].as_mut().and_then(|l| l.next_id()), None)
                    }
                    _ => {
                        let v = self.pop()?;
                        match v {
                            Value::List(mut l) => {
                                let id = l.next_id();
                                (id, Some(Value::List(l)))
                            }
                            other => {
                                let n = self.to_i(&other)?;
                                if !(0..=10).contains(&n) {
                                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                                }
                                (self.session.lists[n as usize].as_mut().and_then(|l| l.next_id()), Some(other))
                            }
                        }
                    }
                };
                if let Some(b) = back {
                    self.push(b);
                }
                match id {
                    Some(i) => {
                        self.status = 0;
                        self.push(Value::Str(i));
                    }
                    None => {
                        self.flag = 1;
                        self.push(Value::s(""));
                    }
                }
            }
            FileOp::ReadList { from } => {
                let n = if *from { self.pop_i()? } else { 0 };
                if !(0..=10).contains(&n) {
                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                }
                match self.take_slot(n as usize)? {
                    Some(l) => self.push(Value::Str(l.ids[l.pos..].join("\u{1d}"))),
                    None => {
                        self.flag = 1;
                        self.push(Value::s(""));
                    }
                }
            }
            FileOp::FormList { has_n, to_var } => {
                let n = if *has_n { self.pop_i()? } else { 0 };
                let arr = self.pop_s()?;
                if !(0..=10).contains(&n) {
                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                }
                let ids: Vec<String> = if arr.is_empty() { Vec::new() } else { arr.split('\u{1d}').map(|x| x.to_string()).collect() };
                let count = ids.len();
                if *to_var {
                    self.session.at_vars.insert("selected".into(), count.to_string());
                    self.push(Value::List(SelList::from_ids(ids)));
                } else {
                    self.put_slot(n as usize, SelList::from_ids(ids))?;
                    self.session.at_vars.insert("selected".into(), count.to_string());
                }
            }
            FileOp::ClearSelect { all, has_n } => {
                let n = if *has_n { self.pop_i()? } else { 0 };
                if *all {
                    for i in 0..self.session.lists.len() {
                        self.take_slot(i)?;
                    }
                } else if (0..=10).contains(&n) {
                    self.take_slot(n as usize)?;
                } else {
                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                }
            }
            FileOp::SaveList => {
                let name = self.pop_s()?;
                // the copy is charged BEFORE it is stored; the slot's list is refunded as it leaves, and a saved list of the name it
                // replaces (FD29-7)
                let copy: Option<Vec<String>> = self.session.lists[0].as_ref().map(|l| l.ids[l.pos..].to_vec());
                match copy {
                    Some(ids) => {
                        self.account(0, Vm::sel_bytes(&ids))?;
                        self.take_slot(0)?;
                        if let Some(old) = self.session.saved_lists.insert(name.to_ascii_lowercase(), ids) {
                            self.account(Vm::sel_bytes(&old), 0)?;
                        }
                    }
                    None => self.flag = 1,
                }
            }
            FileOp::GetList { has_n } => {
                let n = if *has_n { self.pop_i()? } else { 0 };
                let name = self.pop_s()?;
                if !(0..=10).contains(&n) {
                    return Err(Raise::new("sys.select.invalid_list_no", "Select list number out of range"));
                }
                match self.session.saved_lists.get(&name.to_ascii_lowercase()).cloned() {
                    Some(ids) => self.put_slot(n as usize, SelList::from_ids(ids))?,
                    None => self.flag = 1,
                }
            }
            FileOp::DeleteList => {
                let name = self.pop_s()?;
                match self.session.saved_lists.remove(&name.to_ascii_lowercase()) {
                    Some(old) => self.account(Vm::sel_bytes(&old), 0)?,
                    None => self.flag = 1,
                }
            }
            FileOp::GetRec { or_new } => {
                let id = self.pop_s()?;
                let fname = self.pop_s()?;
                let (mut info, mut fv) = self.file_named(&fname)?;
                self.need_id(&fv, crate::Need::Read, &id)?;
                // (DF-15 P2) a catalog change during the read: the value is dropped and read again by the file as it is now, at most three reads
                let mut attempt = 1;
                let read = loop {
                    crate::pause::pause();
                    let d = self.db.as_mut().ok_or_else(no_db)?;
                    let r = d.session.read(info.keyspace, id.as_bytes());
                    if !matches!(r, Ok(Some(_))) || !self.view_moved() {
                        break r;
                    }
                    if attempt == 3 {
                        return Err(Vm::view_conflict(&info.name, &id));
                    }
                    attempt += 1;
                    (info, fv) = self.file_named(&fname)?;
                    self.need_id(&fv, crate::Need::Read, &id)?;
                };
                let rv = match read {
                    Err(e) => return self.failed(e, Clauses::default()),
                    Ok(Some(b)) => {
                        let t = Vm::bytes_to_text(b)?;
                        let etag = crate::records::etag_of(&t);
                        let shown = info.shield(&t);
                        Value::Record(Arc::new(RecMeta { info, id: Some(id), etag: Some(etag), gen: self.view_gen }), shown)
                    }
                    Ok(None) if *or_new => Value::Record(Arc::new(RecMeta { info, id: Some(id), etag: None, gen: self.view_gen }), String::new()),
                    Ok(None) => return Err(Raise::new("record.missing", format!("{} has no record {} (has({}, id) asks first; read_or_new(...) makes an empty one)", info.name, id, info.name))),
                };
                let sz = rv.size();
                self.account(0, sz)?;
                self.account(sz, 0)?;
                self.status = 0;
                self.push(rv);
            }
            FileOp::HasRec => {
                let id = self.pop_s()?;
                let fname = self.pop_s()?;
                let (info, fv) = self.file_named(&fname)?;
                self.need_id(&fv, crate::Need::Read, &id)?;
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.read(info.keyspace, id.as_bytes()) {
                    Err(e) => return self.failed(e, Clauses::default()),
                    Ok(r) => self.push(Value::bool(r.is_some())),
                }
            }
            FileOp::Partner => {
                let member = self.pop_s()?;
                let rv = self.pop()?;
                let Value::Record(meta, t) = rv else {
                    return Err(Raise::new("value.wrong_kind", "partner takes a record value (from read(...), read_or_new(...) or new(...)) and the name of a same-key member"));
                };
                // (DF-15 P3) the record's file is the file it was read from, not one made again under the name
                let mfile = self.fresh_info(&meta.info, meta.gen)?;
                // (DF-15 P2) a catalog change during the read: the value is dropped and the lookup made again by the catalog as it is now,
                // at most three reads
                let mut attempt = 1;
                let (pr, info, pid, found) = loop {
                    self.sync_views();
                    let d = self.db.as_ref().ok_or_else(no_db)?;
                    let pr = match d.catalog.partner_ref(&mfile.name, &member, meta.id.as_deref().unwrap_or(""), &t) {
                        Some(Ok(p)) => p,
                        Some(Err(m)) => return Err(Raise::new("field.unknown", m)),
                        None => return Err(Raise::new("field.unknown", format!("{} has no same-key member {}", mfile.name, member))),
                    };
                    let info = Arc::new(pr.file.clone());
                    let fv = FileVar { name: info.name.clone(), ks: info.keyspace, info: Some((*info).clone()), gen: self.view_gen };
                    self.need(&fv, crate::Need::Read)?;
                    let d = self.db.as_mut().ok_or_else(no_db)?;
                    let pid: Option<String> = match (&pr.index, pr.key.is_empty()) {
                        (_, true) => None,
                        (Some((iks, entry)), _) => match d.session.index_lookup(*iks, entry) {
                            Err(e) => return self.failed(e, Clauses::default()),
                            Ok(ids) => ids.into_iter().next().map(|i| String::from_utf8_lossy(&i).into_owned()),
                        },
                        (None, _) => Some(pr.key.clone()),
                    };
                    crate::pause::pause();
                    let d = self.db.as_mut().ok_or_else(no_db)?;
                    let found = match &pid {
                        Some(i) => match d.session.read(info.keyspace, i.as_bytes()) {
                            Err(e) => return self.failed(e, Clauses::default()),
                            Ok(r) => r,
                        },
                        None => None,
                    };
                    if found.is_none() || !self.view_moved() {
                        break (pr, info, pid, found);
                    }
                    if attempt == 3 {
                        return Err(Vm::view_conflict(&info.name, pid.as_deref().unwrap_or("")));
                    }
                    attempt += 1;
                };
                let rv = match (found, pid) {
                    (Some(b), pid) => {
                        let text = Vm::bytes_to_text(b)?;
                        let etag = crate::records::etag_of(&text);
                        let shown = info.shield(&text);
                        Value::Record(Arc::new(RecMeta { info, id: pid, etag: Some(etag), gen: self.view_gen }), shown)
                    }
                    // no partner: an empty record (it exists only once written; a member joined by id has its id ready)
                    (None, _) => Value::Record(Arc::new(RecMeta { info, id: if pr.by_id && !pr.key.is_empty() { Some(pr.key.clone()) } else { None }, etag: None, gen: self.view_gen }), String::new()),
                };
                let sz = rv.size();
                self.account(0, sz)?;
                self.account(sz, 0)?;
                self.status = 0;
                self.push(rv);
            }
            FileOp::NewRec => {
                let fname = self.pop_s()?;
                let (info, fv) = self.file_named(&fname)?;
                // naming a file by `new(F)` needs the same right as `catalog{}` and `read` (delta review 3, T4): a file with encrypted
                // fields, or one the grant leaves out, is refused as they are
                self.need(&fv, crate::Need::Read)?;
                self.push(Value::Record(Arc::new(RecMeta { info, id: None, etag: None, gen: self.view_gen }), String::new()));
            }
            FileOp::PutRec { to } => {
                let to_id = if *to { Some(self.pop_s()?) } else { None };
                let rv = self.pop()?;
                let Value::Record(meta, t) = rv else {
                    return Err(Raise::new("value.wrong_kind", "write takes a record value (from read(...), read_or_new(...) or new(...))"));
                };
                // a record value read before the catalog changed is written by the file as it is now (V1, V2a)
                let info = self.fresh_info(&meta.info, meta.gen)?;
                let fv = FileVar { name: info.name.clone(), ks: info.keyspace, info: Some((*info).clone()), gen: self.view_gen };
                self.need_id(&fv, crate::Need::Write, to_id.as_deref().or(meta.id.as_deref()).unwrap_or(""))?;
                let (id, creating) = match (&to_id, &meta.id) {
                    (Some(i), _) => (i.clone(), true),
                    (None, Some(i)) => (i.clone(), false),
                    (None, None) => {
                        return Err(Raise::new("record.no_id", format!("this {} record has no id yet: write it with `write record to 'ID'`", info.name)));
                    }
                };
                if id.is_empty() {
                    return Err(Raise::new("sys.file.illegal_id", "Illegal record id: it is empty"));
                }
                if let Err(why) = catalog::idrule::check(&id) {
                    return Err(Raise::new("sys.file.illegal_id", format!("Illegal record id {:?}: {}", crate::error::clip(&id), why)));
                }
                // the encrypted fields are held aside: the type checks never meet the mask, and they are settled against the stored record below
                let mut t = t;
                let held = info.take_sealed(&mut t);
                let (mut stored, unfit) = to_stored(&info, &t)?;
                if stored.len() > text::MAX_STRING_BYTES {
                    return Err(Raise::fatal("sys.limit.memory", "Operation exceeds the maximum string size"));
                }
                self.invalid.written += unfit;
                let took = !self.held_before(info.keyspace, &id);
                let d = self.db.as_mut().ok_or_else(no_db)?;
                if let Err(e) = d.session.lock_record_waiting(info.keyspace, id.as_bytes(), Mode::Update) {
                    return self.failed(e, Clauses::default());
                }
                let cur =match d.session.read(info.keyspace, id.as_bytes()) {
                    Ok(c) => c,
                    Err(e) => {
                        self.release_taken(info.keyspace, &id, took);
                        return self.failed(e, Clauses::default());
                    }
                };
                let verdict: Option<Raise> = if creating {
                    cur.as_ref().map(|_| Raise::new("record.duplicate", format!("{} already has a record {}: `write record` changes it, `write record to` only creates", info.name, id)))
                } else {
                    match (&meta.etag, &cur) {
                        (Some(h), Some(b)) if *h == crate::records::etag_of(&String::from_utf8_lossy(b)) => None,
                        (None, None) => None,
                        (Some(_), None) => Some(Raise::new("record.conflict", format!("{} {} was deleted after it was read", info.name, id))),
                        _ => Some(Raise::new("record.conflict", format!("{} {} changed after it was read (read it again, or write from the record you last wrote)", info.name, id))),
                    }
                };
                if let Some(r) = verdict {
                    self.release_taken(info.keyspace, &id, took);
                    return Err(r);
                }
                if info.has_encrypted() {
                    // the stored text now, never the transaction's snapshot (V4: a seal made since the snapshot is judged as it is)
                    let live = {
                        let d = self.db.as_mut().ok_or_else(no_db)?;
                        let rid = d.session.resolve_id(info.keyspace, id.as_bytes()).unwrap_or_else(|_| id.as_bytes().to_vec());
                        d.session.read_committed(info.keyspace, &rid)
                    };
                    let live = match live {
                        Ok(l) => l,
                        Err(e) => {
                            self.release_taken(info.keyspace, &id, took);
                            return self.failed(e, Clauses::default());
                        }
                    };
                    let cur_text = live.as_ref().map(|b| String::from_utf8_lossy(b).into_owned());
                    let plain = cur_text.as_deref().map(|c| plain_view(&info, c));
                    match info.check_sealed(&held, cur_text.as_deref(), plain.as_deref(), &stored) {
                        Ok(back) => {
                            for (i, was) in &back {
                                stored = text::darray::replace(&stored, *i as i64 + 1, 0, 0, was).map_err(Raise::text)?;
                            }
                        }
                        Err(m) => {
                            self.release_taken(info.keyspace, &id, took);
                            return Err(Raise::new("record.encrypted", m));
                        }
                    }
                }
                self.sync_write_access();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.write_waiting(info.keyspace, id.as_bytes(), stored.as_bytes()) {
                    Ok(()) => {
                        self.status = 0;
                        if !d.session.in_transaction() {
                            d.session.unlock_record(info.keyspace, id.as_bytes());
                        }
                    }
                    Err(e) => {
                        self.release_taken(info.keyspace, &id, took);
                        return self.failed(e, Clauses::default());
                    }
                }
                let tag = crate::records::etag_of(&stored);
                let shown = info.shield(&stored);
                self.push(Value::Record(Arc::new(RecMeta { info, id: Some(id), etag: Some(tag), gen: self.view_gen }), shown));
            }
            FileOp::DelRec => {
                let id = self.pop_s()?;
                let fname = self.pop_s()?;
                let (info, fv) = self.file_named(&fname)?;
                self.need_id(&fv, crate::Need::Delete, &id)?;
                self.sync_write_access();
                let d = self.db.as_mut().ok_or_else(no_db)?;
                match d.session.read(info.keyspace, id.as_bytes()) {
                    Err(e) => return self.failed(e, Clauses::default()),
                    Ok(None) => return Err(Raise::new("record.missing", format!("{} has no record {} to delete", info.name, id))),
                    Ok(Some(_)) => {}
                }
                match d.session.delete_waiting(info.keyspace, id.as_bytes()) {
                    Ok(()) => {
                        self.status = 0;
                        if !d.session.in_transaction() {
                            d.session.unlock_record(info.keyspace, id.as_bytes());
                        }
                    }
                    Err(e) => return self.failed(e, Clauses::default()),
                }
            }
            FileOp::TaskLock => {
                let n = self.pop_i()?;
                if !(0..=63).contains(&n) {
                    return Err(Raise::new("sys.program.invalid_task_lock", "Invalid task lock number"));
                }
                let d = self.db.as_ref().ok_or_else(no_db)?;
                let t = Target::Record(u32::MAX, vec![n as u8]);
                if let Err(LockError::Locked { holder }) = d.db.locks().acquire(d.session.id(), t, Mode::Update, std::time::Duration::ZERO) {
                    self.flag = 1;
                    self.status = holder as i64;
                }
            }
            FileOp::TaskUnlock(has) => {
                let n = if *has { Some(self.pop_i()?) } else { None };
                if matches!(n, Some(x) if !(0..=63).contains(&x)) {
                    return Err(Raise::new("sys.program.invalid_task_lock", "Invalid task lock number"));
                }
                let d = self.db.as_ref().ok_or_else(no_db)?;
                for (t, _) in d.db.locks().held_by(d.session.id()) {
                    if let Target::Record(u32::MAX, id) = &t {
                        if n.is_none() || id.as_slice() == [n.unwrap() as u8] {
                            d.db.locks().release(d.session.id(), &t);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// RECORDLOCKED(f, id): 0 free; 1 / 2 held shared / update by this session; -1 / -2 by another.
    pub(crate) fn recordlocked(&mut self, a: &[Value]) -> R<Value> {
        let f = self.file_of(&a[0])?;
        let id = sv(&a[1])?.to_string();
        let d = self.db.as_ref().ok_or_else(no_db)?;
        let me = d.session.id();
        let mut r = 0;
        let mut holder = 0;
        for li in d.db.locks().list() {
            if li.waiting {
                continue;
            }
            let hit = match &li.target {
                Target::Record(k, i) => *k == f.ks && i.as_slice() == id.as_bytes(),
                Target::File(k) => *k == f.ks,
            };
            if !hit {
                continue;
            }
            let strong = li.mode != Mode::Shared;
            let v: i64 = if li.session == me { if strong { 2 } else { 1 } } else if strong { -2 } else { -1 };
            if r == 0 || v.abs() > i64::abs(r) {
                r = v;
                holder = li.session;
            }
        }
        self.status = if r < 0 { holder as i64 } else { 0 };
        Ok(Value::int(r))
    }
}
