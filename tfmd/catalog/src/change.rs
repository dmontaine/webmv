// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Catalog changes: each is one transaction (audited by the transaction layer like any write
//! to the `FILES` keyspace), described as a JSON operation so the API, the command line and
//! programs all use one form. Retyping reports how many values would become invalid first.

use crate::computed;
use crate::filerec;
use crate::jx::{self, Get};
use crate::model::{self, Computed, FieldDef, FileDef, GroupDef, IndexState, RefSpec, Shape};
use crate::rec;
use crate::state::{self, FileMeta, FileRow, State};
use crate::value::{FieldType, Validity};
use crate::{Catalog, Error, Result};
use std::sync::atomic::Ordering;
use store::{ks, Direction};
use text::json::Json;
use txn::Session;

fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(m.into()))
}

/// The catalog's own counters, as this transaction sees them.
fn counters(s: &mut Session) -> Result<settings::state::CatalogState> {
    match s.read(ks::CATALOG_STATE, settings::state::CATALOG_KEY)? {
        None => Ok(settings::state::CatalogState::default()),
        Some(v) => settings::state::decode_catalog(&v).ok_or_else(|| Error::Invalid("the catalog's state record does not read".into())),
    }
}

fn put_counters(s: &mut Session, c: &settings::state::CatalogState) -> Result<()> {
    s.write(ks::CATALOG_STATE, settings::state::CATALOG_KEY, &settings::state::encode_catalog(c))?;
    Ok(())
}

/// The database's settings record, as this transaction sees it.
fn overrides(s: &mut Session) -> Result<settings::Overrides> {
    match s.read(ks::DB_SETTINGS, settings::KEY)? {
        None => Ok(settings::Overrides::new()),
        Some(v) => settings::Overrides::decode(settings::Scope::Database, &v).map_err(Error::Invalid),
    }
}

impl Catalog {
    /// Applies one change as one transaction and reloads the catalog. Returns a report.
    /// (An internal or operator caller: every file is readable to the change's refusal texts - DF-74, S3.  A person's change goes
    /// through `apply_as`.)
    pub fn apply(&self, actor: &str, client: &str, op: &Json) -> Result<Json> {
        self.apply_guarded(actor, client, op, None)
    }

    /// As `apply`, for a person: `readable` is the files they may read, what the texts of a refusal may name (DF-74, S3).
    pub fn apply_as(&self, actor: &str, client: &str, readable: txn::Readable, op: &Json) -> Result<Json> {
        self.apply_guarded_as(actor, client, readable, op, None)
    }

    /// As `apply`, with a guard that sees the catalog as it is and as the change would leave it:
    /// when it answers `Err(why)` nothing is made and the change is refused with `Error::Refused`
    /// (the studio refuses a change that would break the live deployment).
    pub fn apply_guarded(&self, actor: &str, client: &str, op: &Json, guard: Option<&dyn Fn(&State, &State) -> std::result::Result<(), String>>) -> Result<Json> {
        self.apply_guarded_as(actor, client, txn::all_readable(), op, guard)
    }

    /// As `apply_guarded`, for a person (see `apply_as`).
    pub fn apply_guarded_as(&self, actor: &str, client: &str, readable: txn::Readable, op: &Json, guard: Option<&dyn Fn(&State, &State) -> std::result::Result<(), String>>) -> Result<Json> {
        let _g = self.change_lock.lock().unwrap_or_else(|e| e.into_inner());
        // The change is made on the catalog as the store holds it now (never on a state that a
        // read put back, or that another process has since changed).
        self.refresh()?;
        let name = op.str("op").unwrap_or("");
        let mut s = self.db.session();
        s.set_identity(actor, client);
        s.set_readable(Some(readable));
        s.begin();
        self.backfill.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.sk_breaks.lock().unwrap_or_else(|e| e.into_inner()).clear();
        *self.sk_rule.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let res = match self.lock_first(&mut s, name, op) {
            Ok(()) => self.apply_in(&mut s, name, op),
            Err(e) => Err(e),
        };
        match res {
            Ok((report, write)) => {
                if write {
                    let mut c = counters(&mut s)?;
                    c.version += 1;
                    put_counters(&mut s, &c)?;
                    // Install the new indexes BEFORE the commit releases the file lock a build
                    // holds: no write can slip between the commit and the hooks.
                    let mut st = State::load(&SessionReader(std::cell::RefCell::new(&mut s)))?;
                    st.keys = self.keys.clone();
                    // phase 2 of a rekey is running: a change that adds or removes encryption or changes a key id would leave values the
                    // re-seal does not know of (key-rotation-names.md s15 item 6): refused until the database is `done`
                    if self.encryption_frozen.load(Ordering::SeqCst) {
                        let cur = self.state();
                        let altered = st.files.iter().any(|(n, m)| cur.files.get(n).map_or(!m.row.encrypted.is_empty(), |c| c.row.encrypted != m.row.encrypted || c.row.key_fids != m.row.key_fids))
                            || cur.files.iter().any(|(n, c)| !st.files.contains_key(n) && !c.row.encrypted.is_empty());
                        if altered {
                            s.rollback();
                            self.backfill.lock().unwrap_or_else(|e| e.into_inner()).clear();
                            return Err(Error::Invalid("backup.busy: the database's encrypted values are being sealed again after a rekey: a change that adds or removes encryption, or changes an encrypted field's key id, waits until that has finished".into()));
                        }
                    }
                    // what the change would break - the live deployment's queries, reports, dashboards and forms (the guard), and the
                    // formulas of the catalog - is told whole, before any rule of the change itself (a set keeps two members)
                    let mut breaks: Vec<Json> = Vec::new();
                    if let Some(g) = guard {
                        if let Err(why) = g(&self.state(), &st) {
                            match text::json::parse(&why) {
                                Ok(Json::Arr(a)) => breaks.extend(a),
                                _ => breaks.push(Json::Str(why)),
                            }
                        }
                    }
                    breaks.extend(std::mem::take(&mut *self.sk_breaks.lock().unwrap_or_else(|e| e.into_inner())));
                    let rule = self.sk_rule.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if !breaks.is_empty() {
                        s.rollback();
                        self.backfill.lock().unwrap_or_else(|e| e.into_inner()).clear();
                        return Err(Error::Refused(Json::Arr(breaks).to_text()));
                    }
                    if let Some(why) = rule {
                        s.rollback();
                        self.backfill.lock().unwrap_or_else(|e| e.into_inner()).clear();
                        return Err(Error::Invalid(why));
                    }
                    let pending: Vec<(String, u32)> = std::mem::take(&mut *self.backfill.lock().unwrap_or_else(|e| e.into_inner()));
                    if !pending.is_empty() {
                        if let Err(e) = self.fill_stored(&mut s, &st, &pending) {
                            s.rollback();
                            return Err(e);
                        }
                        st = State::load(&SessionReader(std::cell::RefCell::new(&mut s)))?;
                    }
                    self.install(st);
                    if let Err(e) = s.commit() {
                        let _ = self.reload();
                        return Err(e.into());
                    }
                } else {
                    s.rollback();
                }
                Ok(report)
            }
            Err(e) => {
                s.rollback();
                Err(e)
            }
        }
    }

    /// A change that seals what a file stores (`encrypt_fields`; the adoption of a file that holds data, with `encrypted`;
    /// `define_field` / `alter_field` with `encrypted: true`) takes the
    /// file's exclusive lock as the FIRST step of its transaction, before any read: the snapshot its reads fix is then taken under the
    /// lock, and no write lands between it and the commit (DF-8, B3).  An op that names no such file is left to `apply_in` to refuse.
    fn lock_first(&self, s: &mut Session, name: &str, op: &Json) -> Result<()> {
        let ks = match name {
            "encrypt_fields" => self.file_of(op).ok().map(|(m, _)| m.row.ks),
            // a field made encrypted seals what is stored at its position, as `encrypt_fields` does (F1)
            "define_field" | "alter_field" if op.boolean("encrypted") == Some(true) => self.file_of(op).ok().map(|(m, _)| m.row.ks),
            "create_file" => {
                let adopted = op.str("file").and_then(|n| self.state().files.get(n).filter(|m| m.def.is_none()).map(|m| m.row.ks));
                match Self::positions(op, "encrypted") {
                    Ok(p) if !p.is_empty() => adopted,
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(ks) = ks {
            // (F7) a database whose values are being sealed again after a rekey refuses a sealing change BEFORE it waits for a lock
            if self.encryption_frozen.load(Ordering::SeqCst) {
                return Err(Error::Invalid("backup.busy: the database's encrypted values are being sealed again after a rekey: a change that adds or removes encryption, or changes an encrypted field's key id, waits until that has finished".into()));
            }
            s.lock_file(ks)?;
        }
        Ok(())
    }

    fn file_of(&self, op: &Json) -> Result<(FileMeta, FileDef)> {
        let want = op.str("file").ok_or_else(|| Error::Invalid("file is required".into()))?;
        let st = self.state();
        match st.file(want) {
            Ok(Some(m)) => Ok((m.clone(), m.def.clone().unwrap_or_else(|| FileDef::new(&m.row.name)))),
            Ok(None) => Err(Error::NotFound(format!("there is no file {}", want))),
            Err(names) => bad(format!("{} names several files ({}): use the exact name", want, names.join(", "))),
        }
    }

    fn apply_in(&self, s: &mut Session, name: &str, op: &Json) -> Result<(Json, bool)> {
        match name {
            "create_file" => self.create_file(s, op),
            "describe_file" => {
                let (meta, mut def) = self.file_of(op)?;
                if let Some(d) = op.str("description") {
                    def.description = d.to_string();
                }
                if let Some(n) = op.get("id_name") {
                    def.id_name = match n {
                        Json::Str(x) if !x.is_empty() => {
                            self.name_free(&def, x, None)?;
                            Some(x.clone())
                        }
                        _ => None,
                    };
                }
                if let Some(t) = op.str("id_type") {
                    def.id_type = match FieldType::parse(t) {
                        Some(FieldType::Ref) | None => return bad(format!("{} is not a type for ids", t)),
                        Some(t) => t,
                    };
                }
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name))]), true))
            }
            "define_column_list" => {
                let (meta, mut def) = self.file_of(op)?;
                let name = req(op, "name")?;
                if let Some(p) = model::name_problem(name) {
                    return bad(p);
                }
                let cols = op.strs("columns").unwrap_or_default();
                if cols.is_empty() {
                    return bad("a column list names at least one column");
                }
                for c in &cols {
                    if !c.eq_ignore_ascii_case("id") && def.field(c).is_none() && def.id_name.as_deref().is_none_or(|n| !model::same_name(n, c)) {
                        return bad(format!("{} has no field {}", meta.row.name, c));
                    }
                }
                def.column_lists.retain(|l| !model::same_name(&l.name, name));
                def.column_lists.push(model::ColumnList { name: name.to_string(), columns: cols, source: op.str("source").map(str::to_string) });
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("column_list", jx::s(name))]), true))
            }
            "drop_column_list" => {
                let (meta, mut def) = self.file_of(op)?;
                let name = req(op, "name")?;
                let before = def.column_lists.len();
                def.column_lists.retain(|l| !model::same_name(&l.name, name));
                if def.column_lists.len() == before {
                    return Err(Error::NotFound(format!("{} has no column list {}", meta.row.name, name)));
                }
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("dropped", jx::s(name))]), true))
            }
            "define_field" => self.define_field(s, op),
            "alter_field" => self.alter_field(s, op),
            "retype_field" => self.retype_field(s, op),
            "alias" | "drop_alias" => bad("aliases were removed in storage format 2: a field has one name (a heading belongs to a report or a form; a second view of the same data is a computed field)"),
            "drop_field" => {
                let (meta, mut def) = self.file_of(op)?;
                let field = req(op, "name")?;
                let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
                let users: Vec<&str> = def.fields.iter().filter(|g| g.computed.as_ref().is_some_and(|c| c.refs.contains(&f.id))).map(|g| g.name.as_str()).collect();
                // the formulas that read the field are told WITH what the live deployment uses (`apply_guarded` merges them into one
                // `catalog.breaks_live`), never first and alone: one refusal names everything the drop would break
                let mut readers: Vec<Json> = users.iter().map(|u| jx::obj(vec![("by", jx::s(&format!("formula {}.{}", meta.row.name, u))), ("what", jx::s(&format!("reads {}.{}, which this change drops", meta.row.name, f.name)))])).collect();
                for r in computed::path_readers(&self.state(), &meta.row.name, &f.name) {
                    readers.push(jx::obj(vec![("by", jx::s(&format!("formula {}", r))), ("what", jx::s(&format!("follows a ref to {}.{}, which this change drops", meta.row.name, f.name)))]));
                }
                self.sk_breaks.lock().unwrap_or_else(|e| e.into_inner()).extend(readers);
                if let Some(l) = def.column_lists.iter().find(|l| l.columns.iter().any(|c| f.answers_to(c))) {
                    return bad(format!("{} is a column of the column list {}: drop the list first", f.name, l.name));
                }
                if let Some(set) = self.same_key_join_user(&meta.row.name, f.id) {
                    return bad(format!("{} is the joining field of {} in the same-key set {}: drop the member from the set first", f.name, meta.row.name, set));
                }
                if let Some(user) = def.fields.iter().find(|g| g.currency_field.as_deref().is_some_and(|c| model::same_name(c, &f.name))) {
                    return bad(format!("catalog.currency_field: {} is the currency field of {}: clear that first (`set_currency` with currency_field null)", f.name, user.name));
                }
                // a stored formula with an index is read by the queries that use the index: turning the index off is said first
                if f.is_stored_computed() && def.indexes.contains_key(&f.id) {
                    return bad(format!("{} is a stored formula with an index: queries use it - turn the index off first (`wmv catalog index {} {} off`), then drop it", f.name, meta.row.name, f.name));
                }
                let st = self.state();
                // Another field's key or via may name this field.
                for other in st.files.values().filter_map(|m| m.def.as_ref()) {
                    for g in &other.fields {
                        if let Some(r) = &g.refspec {
                            if model::same_name(&r.file, &meta.row.name) && r.key.iter().any(|k| model::same_name(k, &f.name)) {
                                return bad(format!("{} is the key of ref {} in {}: drop that first", f.name, g.name, other.name));
                            }
                        }
                    }
                }
                let ik = state::index_ks(meta.row.ks, f.id);
                self.clear_index(s, ik)?;
                def.indexes.remove(&f.id);
                def.fields.retain(|g| g.id != f.id);
                if f.pos > 0 && !def.dropped_pos.contains(&f.pos) {
                    def.dropped_pos.push(f.pos);
                }
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("dropped", jx::s(&f.name))]), true))
            }
            "set_checked" => {
                let (meta, mut def) = self.file_of(op)?;
                let field = req(op, "field")?;
                let on = op.boolean("checked").unwrap_or(true);
                let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
                if on {
                    if def.indexes.get(&f.id).is_some_and(|st| *st != IndexState::Ready) {
                        return bad(format!("{} has an index that is still building: build it first", f.name));
                    }
                    let st = self.state();
                    let report = crate::check::check_field(&st, &self.db.store().as_ref(), &meta, &f)?;
                    if report.total > 0 {
                        return Err(Error::Invalid(format!("{} {} cannot be checked yet: {} violation(s), e.g. {}", meta.row.name, f.name, report.total, report.examples.first().cloned().unwrap_or_default())));
                    }
                }
                if on {
                    // From now on the field is stored with exactly its scale: so is what is there.
                    self.normalise_file(s, &meta, &f)?;
                }
                let ff = def.fields.iter_mut().find(|g| g.id == f.id).expect("found");
                ff.checked = on;
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f.name)), ("checked", jx::b(on))]), true))
            }
            "set_natural" => {
                let (meta, mut def) = self.file_of(op)?;
                let field = req(op, "field")?;
                let on = op.boolean("natural").ok_or_else(|| Error::Invalid("natural (true or false) is required".into()))?;
                let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
                if on && f.ty != FieldType::Text {
                    return Err(Error::NaturalNotText(format!(
                        "catalog.natural_not_text: {} is {}: natural order (digit runs by value) is for a text field; a number field already sorts by value",
                        f.name,
                        f.ty.name()
                    )));
                }
                let mut rep = vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f.name)), ("natural", jx::b(on))];
                if f.natural == on {
                    rep.push(("already", jx::b(true)));
                    rep.push(("rebuilt", jx::b(false)));
                    return Ok((jx::obj(rep), false));
                }
                let had_index = def.indexes.contains_key(&f.id);
                if let Some(ff) = def.fields.iter_mut().find(|g| g.id == f.id) {
                    ff.natural = on;
                }
                // The index holds keys in the order the field now has: it is rebuilt at once, never read in the other order.
                if had_index {
                    def.indexes.insert(f.id, IndexState::Building);
                    self.build_index(s, &meta, &mut def, f.id)?;
                }
                self.save(s, &meta, &def)?;
                rep.push(("already", jx::b(false)));
                rep.push(("rebuilt", jx::b(had_index)));
                Ok((jx::obj(rep), true))
            }
            "set_currency" => self.set_currency(s, op),
            "index" => {
                let (meta, mut def) = self.file_of(op)?;
                let field = req(op, "field")?;
                let on = op.boolean("on").unwrap_or(true);
                let build = op.boolean("build").unwrap_or(true);
                let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
                if on {
                    self.want_index_ok(&meta, &f)?;
                    let fm = def.fields.iter_mut().find(|g| g.id == f.id).expect("found");
                    fm.indexed = true;
                    def.indexes.insert(f.id, IndexState::Building);
                    if build {
                        self.build_index(s, &meta, &mut def, f.id)?;
                    }
                } else {
                    if f.auto_index() {
                        return bad(format!("{} is a ref or unique field: its index is automatic", f.name));
                    }
                    let fm = def.fields.iter_mut().find(|g| g.id == f.id).expect("found");
                    fm.indexed = false;
                    self.clear_index(s, state::index_ks(meta.row.ks, f.id))?;
                    def.indexes.remove(&f.id);
                }
                self.save(s, &meta, &def)?;
                let st = def.indexes.get(&f.id).map(|x| x.name()).unwrap_or("none");
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f.name)), ("index", jx::s(st))]), true))
            }
            "build_index" => {
                let (meta, mut def) = self.file_of(op)?;
                let field = req(op, "field")?;
                let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
                if !def.indexes.contains_key(&f.id) {
                    return bad(format!("{} has no index", f.name));
                }
                self.build_index(s, &meta, &mut def, f.id)?;
                self.save(s, &meta, &def)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f.name)), ("index", jx::s("ready"))]), true))
            }
            "timezone" => {
                let v = req(op, "value")?;
                let Some(z) = oslayer::tz::Zone::parse(v) else {
                    return bad(format!("{} is not a time zone: use UTC, an offset such as +02:00 or -05:30, or a name from the system's zone database such as Europe/Paris", v));
                };
                let canon = z.name();
                // the time zone is a database setting: the delivered one (UTC) removes the override
                let def = settings::find("time_zone").expect("in the registry");
                let mut o = overrides(s)?;
                o.set(def, settings::Value::Text(canon.clone()));
                if o.is_empty() {
                    if s.read(ks::DB_SETTINGS, settings::KEY)?.is_some() {
                        s.delete(ks::DB_SETTINGS, settings::KEY)?;
                    }
                } else {
                    s.write(ks::DB_SETTINGS, settings::KEY, &o.encode(settings::Scope::Database))?;
                }
                Ok((jx::obj(vec![("time_zone", jx::s(&canon))]), true))
            }
            "set_sensitive" => {
                let (meta, _def) = self.file_of(op)?;
                let on = op.boolean("sensitive").ok_or_else(|| Error::Invalid("sensitive (true or false) is required".into()))?;
                self.update_row(s, &meta.row.name, Some(on))?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("sensitive", jx::b(on))]), true))
            }
            "encrypt_fields" => {
                let (meta, def) = self.file_of(op)?;
                let add = Self::positions(op, "positions")?;
                if add.is_empty() {
                    return bad("positions names at least one field number");
                }
                // What is stored at those positions is sealed now, in this transaction: a field that
                // is encrypted never holds plaintext.
                let adds: Vec<(u32, Option<u32>)> = add.iter().map(|p| (*p, None)).collect();
                let (_, sealed) = self.encrypt_positions(s, &meta, &def, &adds)?;
                Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("encrypted", Json::Arr(add.iter().map(|p| jx::n(*p as u64)).collect())), ("sealed", jx::n(sealed))]), true))
            }
            "rename_id" => self.rename_id(s, op),
            "define_same_key" => self.define_same_key(s, op),
            "drop_same_key" => self.drop_same_key(s, op),
            "drop_same_key_member" => self.drop_same_key_member(s, op),
            "reindex_text" => self.reindex_text(s),
            "" => bad("op is required"),
            other => bad(format!("unknown catalog operation {}", other)),
        }
    }

    /// Saves a definition. Every computed field must still compile against it: a change that
    /// breaks one (a field dropped or renamed away) is refused with the BASIC diagnostic. (A
    /// field imported with `needs_review` may be saved with its error.)  The file's row (its
    /// keyspace, flags and encrypted positions) is kept as the transaction has it.
    fn save(&self, s: &mut Session, meta: &FileMeta, def: &FileDef) -> Result<()> {
        let cur = self.state();
        let cat = computed::schema(&cur, Some(def));
        let old_cat = computed::schema(&cur, None);
        for f in def.fields.iter().filter(|f| f.computed.is_some()) {
            let c = f.computed.as_ref().expect("computed");
            if c.needs_review && c.error.is_some() {
                continue;
            }
            if let Err(e) = computed::check(&cat, def, f, &c.expr, &meta.row.encrypted, None) {
                // a field that did not compile before this change, with the same expression, is not this change's doing: it must not
                // stop every other change (or its own dropping) until someone has mended it
                let broken_before = meta.def.as_ref().is_some_and(|od| {
                    od.field_by_id(f.id).is_some_and(|of| of.computed.as_ref().is_some_and(|oc| oc.expr == c.expr && computed::check(&old_cat, od, of, &oc.expr, &meta.row.encrypted, None).is_err()))
                });
                if broken_before {
                    continue;
                }
                // told WITH what else the change would break (`apply_guarded` merges all into one `catalog.breaks_live`): never alone, first
                let by = format!("formula {}.{}", def.name, f.name);
                let mut breaks = self.sk_breaks.lock().unwrap_or_else(|e| e.into_inner());
                if !breaks.iter().any(|b| b.str("by") == Some(by.as_str())) {
                    breaks.push(jx::obj(vec![("by", jx::s(&by)), ("what", jx::s(&format!("would not compile after this change: {}", e)))]));
                }
                continue;
            }
            if computed::has_cycle(def, f.id, None) {
                return bad(format!("computed field {} reads itself through other computed fields", f.name));
            }
        }
        self.write_def(s, &meta.row.name, def)
    }

    /// The file's `file/1` record as the transaction sees it.
    fn read_record(&self, s: &mut Session, file: &str) -> Result<(FileRow, Option<FileDef>)> {
        let bytes = s.read(ks::FILES, file.as_bytes())?.ok_or_else(|| Error::NotFound(file.to_string()))?;
        filerec::decode(file.as_bytes(), &bytes).ok_or_else(|| Error::Invalid(format!("the record of the file {} is damaged", file)))
    }

    /// Replaces the description in the file's record, keeping its row.
    fn write_def(&self, s: &mut Session, file: &str, def: &FileDef) -> Result<()> {
        let (row, _) = self.read_record(s, file)?;
        s.write(ks::FILES, file.as_bytes(), filerec::encode(&row, Some(def)).as_bytes())?;
        Ok(())
    }

    /// Fills the stored computed fields named by `pending` in every record of their files, and
    /// builds their indexes from the filled values, in the transaction of the change.
    fn fill_stored(&self, s: &mut Session, st: &State, pending: &[(String, u32)]) -> Result<()> {
        if computed::evaluator().is_none() {
            return bad("this process has no evaluator for computed fields, so a stored one cannot be filled");
        }
        let mut files: Vec<&String> = pending.iter().map(|(f, _)| f).collect();
        files.sort();
        files.dedup();
        for file in files {
            let meta = st.files.get(file).ok_or_else(|| Error::NotFound(file.clone()))?;
            let mut from: Option<Vec<u8>> = None;
            loop {
                let page = s.range(meta.row.ks, from.as_deref(), None, Direction::Forward, Some(2000))?;
                if page.is_empty() {
                    break;
                }
                for (id, data) in &page {
                    if let Some(n) = computed::apply_stored(st, meta, id, data).map_err(Error::Invalid)? {
                        s.write(meta.row.ks, id, &n)?;
                    }
                }
                let mut last = page.last().expect("not empty").0.clone();
                last.push(0);
                from = Some(last);
                if page.len() < 2000 {
                    break;
                }
            }
        }
        for (file, fid) in pending {
            let meta = st.files.get(file).ok_or_else(|| Error::NotFound(file.clone()))?;
            let Some(mut def) = meta.def.clone() else { continue };
            if def.indexes.contains_key(fid) {
                self.build_index(s, meta, &mut def, *fid)?;
                self.write_def(s, &meta.row.name, &def)?;
            }
        }
        Ok(())
    }

    /// Sets or changes the expression of computed field `fid` of `def` from `cj`
    /// (`{expr, mode, needs_review, source}`): the expression must build and compile, or the
    /// change is refused with the BASIC diagnostic. `needs_review` (an import) keeps a field
    /// whose expression does not compile yet, with the error recorded.
    fn apply_computed(&self, meta: &FileMeta, def: &mut FileDef, fid: u32, cj: &Json, creating: bool) -> Result<()> {
        let idx = def.fields.iter().position(|f| f.id == fid).ok_or_else(|| Error::NotFound("field".into()))?;
        let cur = def.fields[idx].computed.clone();
        let expr = match cj.str("expr") {
            Some(e) => e.to_string(),
            None => cur.as_ref().map(|c| c.expr.clone()).ok_or_else(|| Error::Invalid("computed.expr is required".into()))?,
        };
        let stored = match (&cur, cj.str("mode")) {
            (Some(c), Some(m)) if (m == "stored") != c.stored && !creating => return bad("a computed field's mode (virtual or stored) cannot change: define it again"),
            (Some(c), _) => c.stored,
            (None, m) => m == Some("stored"),
        };
        let needs_review = cj.boolean("needs_review").unwrap_or(cur.as_ref().is_some_and(|c| c.needs_review));
        let source = cj.str("source").map(str::to_string).or_else(|| cur.as_ref().and_then(|c| c.source.clone()));
        let heavy = cj.boolean("heavy").unwrap_or(cur.as_ref().is_some_and(|c| c.heavy));
        def.fields[idx].computed = Some(Computed { expr: expr.clone(), stored, needs_review, error: None, source, refs: Vec::new(), heavy });
        let f = def.fields[idx].clone();
        let cur_state = self.state();
        let cat = computed::schema(&cur_state, Some(def));
        let safe = computed::scope_info(self.scope);
        let outcome = computed::check(&cat, def, &f, &expr, &meta.row.encrypted, Some(&safe));
        let c = def.fields[idx].computed.as_mut().expect("just set");
        match outcome {
            Ok(b) => c.refs = b.refs.clone(),
            Err(e) => {
                if !(needs_review && cj.boolean("keep_error").unwrap_or(false)) {
                    return bad(format!("computed field {} of {} does not compile: {}", f.name, def.name, e));
                }
                c.error = Some(e);
                if let Ok(b) = computed::build(&cat, def, &f, &expr, &meta.row.encrypted, Some(&safe)) {
                    def.fields[idx].computed.as_mut().expect("set").refs = b.refs;
                }
            }
        }
        let refs = def.fields[idx].computed.as_ref().map(|c| c.refs.clone()).unwrap_or_default();
        if computed::has_cycle(def, fid, Some((&f, &refs))) {
            return bad(format!("computed field {} reads itself through other computed fields", f.name));
        }
        Ok(())
    }

    fn want_backfill(&self, file: &str, field_id: u32) {
        self.backfill.lock().unwrap_or_else(|e| e.into_inner()).push((file.to_string(), field_id));
    }

    fn create_file(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let name = req(op, "file")?;
        if name.is_empty() || name.len() > limits::NAME_BYTES || name.bytes().any(|c| c < 0x20 || c == 0x7F || c == b'/') {
            return bad(format!("a file name has 1 to {} bytes, no control characters and no '/'", limits::NAME_BYTES));
        }
        let st = self.state();
        // A file that holds data and has no definition yet (imported by `wmv conv`, or written
        // through the API first) is ADOPTED: its keyspace and its records stay; fields defined
        // afterwards describe them.
        if let Some(m) = st.files.get(name) {
            if m.def.is_some() {
                return Err(Error::Exists(format!("the file {} is described already", name)));
            }
            let mut def = FileDef::new(name);
            def.description = op.str("description").unwrap_or("").to_string();
            // positions the data already holds (the file was imported): the next free one is past them
            let top = m.row.encrypted.iter().copied().max().unwrap_or(0);
            def.next_pos = def.next_pos.max(top + 1);
            self.write_def(s, name, &def)?;
            let (sensitive, add) = (op.boolean("sensitive"), Self::positions(op, "encrypted")?);
            if sensitive.is_some() {
                self.update_row(s, name, sensitive)?;
            }
            if !add.is_empty() {
                // an imported file holds data already: what is stored at those positions is sealed
                let adds: Vec<(u32, Option<u32>)> = add.iter().map(|p| (*p, None)).collect();
                self.encrypt_positions(s, m, &def, &adds)?;
            }
            return Ok((jx::obj(vec![("file", jx::s(name)), ("keyspace", jx::n(m.row.ks as u64)), ("adopted", jx::b(true))]), true));
        }
        if st.files.keys().any(|k| k.eq_ignore_ascii_case(name)) {
            return Err(Error::Exists(format!("the file {} exists already", name)));
        }
        // a NEW file is not named like a query keyword (a file that already holds data is adopted above under the name it has)
        if let Some(p) = model::keyword_problem(name).or_else(|| model::file_language_problem(name)) {
            return bad(p);
        }
        let next =st.files.values().map(|m| m.row.ks).filter(|k| *k < 0x8000_0000).max().unwrap_or(ks::FIRST_USER - 1).max(ks::FIRST_USER - 1) + 1;
        if next > state::MAX_FILE_KS {
            return bad(format!("this database has used every file number ({}): a file number is never given twice", state::MAX_FILE_KS));
        }
        let encrypted = Self::positions(op, "encrypted")?;
        let mut row = FileRow::new(name, next);
        row.sensitive = op.boolean("sensitive").unwrap_or(false);
        // positions encrypted before any field describes them: their keys are bound to the loose key id
        for p in &encrypted {
            row.add_encrypted(*p, state::LOOSE_KEY_FID + p);
        }
        let mut def = FileDef::new(name);
        def.description = op.str("description").unwrap_or("").to_string();
        def.next_pos = def.next_pos.max(encrypted.iter().copied().max().unwrap_or(0) + 1);
        s.write(ks::FILES, name.as_bytes(), filerec::encode(&row, Some(&def)).as_bytes())?;
        Ok((jx::obj(vec![("file", jx::s(name)), ("keyspace", jx::n(next as u64))]), true))
    }

    /// A name is free in a file when no field, reverse name or the id's name uses it.
    fn name_free(&self, def: &FileDef, name: &str, except_field: Option<u32>) -> Result<()> {
        if let Some(p) = model::name_problem(name).or_else(|| model::field_language_problem(name)) {
            return bad(p);
        }
        if name.eq_ignore_ascii_case("id") {
            return bad("ID is the record id");
        }
        for f in &def.fields {
            if Some(f.id) == except_field {
                continue;
            }
            if f.answers_to(name) {
                return bad(format!("{} is already a name in {} (field {})", name, def.name, f.name));
            }
        }
        if def.id_name.as_deref().is_some_and(|n| model::same_name(n, name)) {
            return bad(format!("{} is the name of the id of {}", name, def.name));
        }
        let st = self.state();
        if st.reverse_named(&def.name, name).is_some_and(|r| !(Some(r.field_id) == except_field && r.file == def.name)) {
            return bad(format!("{} is already a reverse name in {}", name, def.name));
        }
        if let Some(r) = st.same_key_reach(&def.name, name) {
            return bad(format!("catalog.name_clash: {} is the name of the member {} of the same-key set {} in {}", name, r.name, r.set, def.name));
        }
        Ok(())
    }

    /// The set a field is the joining field of (the field of file `file` with stable id `fid`).
    fn same_key_join_user(&self, file: &str, fid: u32) -> Option<String> {
        let st = self.state();
        st.same_key.values().find(|s| s.members.iter().any(|m| m.file == file && m.by == Some(fid))).map(|s| s.name.clone())
    }

    /// Why `name` cannot be the name of a same-key member as `file` sees it: it would hide, or be hidden by, a name the file has.
    fn same_key_clash(&self, st: &State, file: &str, name: &str) -> Option<String> {
        let m = st.files.get(file)?;
        if name.eq_ignore_ascii_case("id") {
            return Some(format!("catalog.name_clash: {} is the record id of {}", name, file));
        }
        if let Some(d) = &m.def {
            if let Some(f) = d.field(name) {
                return Some(format!("catalog.name_clash: {} is already a field of {}", f.name, file));
            }
            if d.id_name.as_deref().is_some_and(|n| model::same_name(n, name)) {
                return Some(format!("catalog.name_clash: {} is the name of the id of {}", name, file));
            }
            if d.groups.iter().any(|g| model::same_name(&g.name, name)) {
                return Some(format!("catalog.name_clash: {} is a group of {}", name, file));
            }
        }
        if st.reverse_named(file, name).is_some() {
            return Some(format!("catalog.name_clash: {} is already a reverse name in {}", name, file));
        }
        if let Some(r) = st.same_key_reach(file, name) {
            return Some(format!("catalog.name_clash: {} is already the name of a member of the same-key set {} in {}", name, r.set, file));
        }
        None
    }

    /// `define_same_key`: `{"set", "members": [{"file", "field"?, "as"?}, ...]}` - two or more files whose records correspond one to one.
    fn define_same_key(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        use crate::samekey::{self, SkMember, SkSet};
        let set = req(op, "set")?;
        if let Some(p) = model::name_problem(set) {
            return bad(p);
        }
        let st = self.state();
        if st.same_key.keys().any(|k| k.eq_ignore_ascii_case(set)) {
            return Err(Error::Exists(format!("there is a same-key set {} already", set)));
        }
        let Some(Json::Arr(items)) = op.get("members") else { return bad("members is required: a list of {\"file\": ..., \"field\": ..., \"as\": ...}") };
        let max = self.same_key_max.load(Ordering::SeqCst) as usize;
        if items.len() < 2 {
            return bad("a same-key set joins two or more files: members needs at least two");
        }
        if items.len() > max {
            return bad(format!("a same-key set has at most {} members (the setting same_key_members): this one names {}", max, items.len()));
        }
        let mut members: Vec<SkMember> = Vec::new();
        for x in items {
            let Some(fname) = x.str("file") else { return bad("every member names its file: {\"file\": ...}") };
            let meta = match st.file(fname) {
                Ok(Some(m)) => m.clone(),
                Ok(None) => return Err(Error::NotFound(format!("there is no file {}", fname))),
                Err(n) => return bad(format!("{} names several files ({}): use the exact name", fname, n.join(", "))),
            };
            let name = x.str("as").or(x.str("name")).unwrap_or(&meta.row.name).to_string();
            if let Some(p) = model::name_problem(&name) {
                return bad(format!("{}: give the member a name of its own (\"as\")", p));
            }
            let by_name = x.str("field").or(x.str("by")).filter(|b| !b.is_empty() && !b.eq_ignore_ascii_case("id"));
            let by = match by_name {
                None => None,
                Some(b) => {
                    let Some(d) = &meta.def else { return bad(format!("{} has no definition: its joining field {} must be defined (unique)", meta.row.name, b)) };
                    let Some(f) = d.field(b) else { return Err(Error::NotFound(format!("{} has no field {}", meta.row.name, b))) };
                    if !f.unique {
                        return bad(format!(
                            "catalog.same_key_not_unique: {} of {} is not unique, so it cannot join a same-key set: one record of the other file could match many of this one, which is a one-to-many (an ordinary ref: wmv catalog ref); declare the field unique if every value is really used once",
                            f.name, meta.row.name
                        ));
                    }
                    if f.shape != Shape::Single || f.is_virtual() || meta.is_encrypted(f.pos) {
                        return bad(format!("{} of {} cannot join a same-key set: the joining field is a single-valued, stored, unencrypted field", f.name, meta.row.name));
                    }
                    Some(f.id)
                }
            };
            if members.iter().any(|m| m.file == meta.row.name) {
                return bad(format!("{} is named twice in the set: a file is a member once", meta.row.name));
            }
            if members.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
                return bad(format!("two members are called {}: give each its own name (\"as\")", name));
            }
            members.push(SkMember { file: meta.row.name.clone(), name, by });
        }
        // every member's name must be free in every OTHER member's file
        for a in &members {
            for b in members.iter().filter(|b| b.file != a.file) {
                if let Some(p) = self.same_key_clash(&st, &a.file, &b.name) {
                    return bad(format!("{}: choose another name with \"as\"", p));
                }
            }
        }
        let new = SkSet { name: set.to_string(), members };
        s.write(ks::CATALOG_STATE, &samekey::record_key(set), samekey::encode(&new).as_bytes())?;
        let report = jx::obj(vec![("set", jx::s(set)), ("members", self.sk_members_json(&st, &new))]);
        Ok((report, true))
    }

    fn sk_members_json(&self, st: &State, set: &crate::samekey::SkSet) -> Json {
        Json::Arr(
            set.members
                .iter()
                .map(|m| {
                    let by = m.by.and_then(|id| st.field_of(&m.file, id)).map(|f| f.name.clone()).unwrap_or_else(|| "id".to_string());
                    jx::obj(vec![("file", jx::s(&m.file)), ("as", jx::s(&m.name)), ("by", jx::s(&by))])
                })
                .collect(),
        )
    }

    /// A formula that built before the change and does not after it uses what the change took away: refused as the live deployment is
    /// (`catalog.breaks_live`).
    fn formulas_still_build(&self, s: &mut Session) -> Result<()> {
        let old = self.state();
        let new = State::load(&SessionReader(std::cell::RefCell::new(s)))?;
        let mut broken: Vec<Json> = Vec::new();
        for ((file, fid), was) in &old.built {
            if was.is_err() {
                continue;
            }
            if let Some(Err(e)) = new.built.get(&(file.clone(), *fid)) {
                broken.push(jx::obj(vec![("by", jx::s(&format!("formula {}.{}", file, f_name_of(&old, file, *fid)))), ("what", jx::s(e))]));
            }
        }
        // (told with the rest of what the change would break, when it commits: `apply_guarded`)
        self.sk_breaks.lock().unwrap_or_else(|e| e.into_inner()).extend(broken);
        Ok(())
    }

    fn drop_same_key(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let set = req(op, "set")?;
        let st = self.state();
        let Some(cur) = st.same_key.values().find(|x| x.name.eq_ignore_ascii_case(set)).cloned() else { return Err(Error::NotFound(format!("there is no same-key set {}", set))) };
        s.delete(ks::CATALOG_STATE, &crate::samekey::record_key(&cur.name))?;
        self.formulas_still_build(s)?;
        Ok((jx::obj(vec![("set", jx::s(&cur.name)), ("dropped", jx::b(true))]), true))
    }

    fn drop_same_key_member(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        use crate::samekey::{self, SkSet};
        let set = req(op, "set")?;
        let member = op.str("member").ok_or_else(|| Error::Invalid("member is required".into()))?;
        let st = self.state();
        let Some(cur) = st.same_key.values().find(|x| x.name.eq_ignore_ascii_case(set)).cloned() else { return Err(Error::NotFound(format!("there is no same-key set {}", set))) };
        let Some(m) = cur.members.iter().find(|m| m.name.eq_ignore_ascii_case(member) || m.file.eq_ignore_ascii_case(member)).cloned() else {
            return Err(Error::NotFound(format!("the set {} has no member {}", cur.name, member)));
        };
        // (a set keeps two members: told after what the change would break, so the person learns that first)
        if cur.members.len() <= 2 {
            *self.sk_rule.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("the set {} has two members: dropping one leaves nothing to join - drop the set (wmv catalog same-key {} --drop)", cur.name, cur.name));
        }
        let rest = SkSet { name: cur.name.clone(), members: cur.members.iter().filter(|x| x.file != m.file).cloned().collect() };
        s.write(ks::CATALOG_STATE, &samekey::record_key(&cur.name), samekey::encode(&rest).as_bytes())?;
        self.formulas_still_build(s)?;
        Ok((jx::obj(vec![("set", jx::s(&cur.name)), ("dropped_member", jx::s(&m.name))]), true))
    }

    fn want_index_ok(&self, _meta: &FileMeta, f: &FieldDef) -> Result<()> {
        if f.is_virtual() {
            return bad(format!("{} is a virtual computed field: it has no stored value to index (make it stored)", f.name));
        }
        if !f.ty.is_ordered() {
            return bad(format!("{} is binary: it cannot be indexed", f.name));
        }
        Ok(())
    }

    fn parse_ref(&self, st: &State, meta: &FileMeta, def: &FileDef, name: &str, op: &Json) -> Result<RefSpec> {
        let r = op.get("ref").ok_or_else(|| Error::Invalid("a ref field needs ref: {file, reverse}".into()))?;
        let tfile = r.str("file").ok_or_else(|| Error::Invalid("ref.file is required".into()))?;
        let target = match st.file(tfile) {
            Ok(Some(m)) => m.clone(),
            Ok(None) => return Err(Error::NotFound(format!("there is no file {} to refer to", tfile))),
            Err(n) => return bad(format!("{} names several files ({})", tfile, n.join(", "))),
        };
        let key = r.strs("key").unwrap_or_default();
        let via = r.strs("via").unwrap_or_default();
        let reverse = match r.str("reverse") {
            Some(x) if !x.is_empty() => x.to_string(),
            _ => {
                return bad(format!(
                    "a relationship needs a reverse name, seen from {} (suggestion: {}_{})",
                    target.row.name,
                    meta.row.name,
                    name.to_ascii_uppercase()
                ))
            }
        };
        if !key.is_empty() {
            let Some(td) = &target.def else { return bad(format!("{} has no definition: its key field {} must be defined (unique)", target.row.name, key[0])) };
            for (i, k) in key.iter().enumerate() {
                let Some(kf) = td.field(k) else { return bad(format!("{} has no field {}", target.row.name, k)) };
                if i == 0 && key.len() == 1 && !kf.unique {
                    return bad(format!("{} {} must be unique to be a ref key: declare it unique first", target.row.name, kf.name));
                }
                if i == 0 && target.is_encrypted(kf.pos) {
                    return bad(format!("{} is encrypted and cannot be a ref key", kf.name));
                }
            }
            if via.len() + 1 != key.len() {
                return bad("a composite key needs one via field for each key field after the first");
            }
            for v in &via {
                if def.field(v).is_none() {
                    return bad(format!("{} has no field {}", def.name, v));
                }
            }
        } else if !via.is_empty() {
            return bad("via belongs to a composite key");
        }
        // The reverse name lives in the target file.
        if let Some(p) = model::name_problem(&reverse) {
            return bad(p);
        }
        let tdef = target.def.clone().unwrap_or_else(|| FileDef::new(&target.row.name));
        if reverse.eq_ignore_ascii_case("id") || tdef.fields.iter().any(|f| f.answers_to(&reverse)) || tdef.id_name.as_deref().is_some_and(|n| model::same_name(n, &reverse)) {
            return bad(format!("{} is already a name in {}", reverse, target.row.name));
        }
        if st.reverse_of(&target.row.name).iter().any(|x| x.name.eq_ignore_ascii_case(&reverse) && !(x.file == meta.row.name && def.field(name).is_some_and(|f| f.id == x.field_id))) {
            return bad(format!("{} is already a reverse name in {}", reverse, target.row.name));
        }
        if let Some(r) = st.same_key_reach(&target.row.name, &reverse) {
            return bad(format!("catalog.name_clash: {} is the name of the member {} of the same-key set {} in {}", reverse, r.name, r.set, target.row.name));
        }
        Ok(RefSpec { file: target.row.name.clone(), key, via, reverse })
    }

    fn apply_props(&self, f: &mut FieldDef, def: &mut FileDef, meta: &FileMeta, op: &Json) -> Result<()> {
        if let Some(t) = op.str("type") {
            f.ty = FieldType::parse(t).ok_or_else(|| Error::Invalid(format!("{} is not a type (text, number, number(n), integer, date, time, datetime, boolean, ref, binary)", t)))?;
        }
        if let Some(sh) = op.str("shape") {
            f.shape = Shape::parse(sh).ok_or_else(|| Error::Invalid(format!("{} is not a shape (single, multi, multi2)", sh)))?;
        }
        // a list field is `"list": true` (the catalog's project files say it so); `shape` is still read for what is stored and sent so far
        if let Some(Json::Bool(l)) = op.get("list") {
            f.shape = if *l { Shape::Multi } else { Shape::Single };
        }
        if let Some(g) = op.get("group") {
            f.group = match g {
                Json::Str(x) if !x.is_empty() => {
                    if let Some(p) = model::name_problem(x) {
                        return bad(p);
                    }
                    if !def.groups.iter().any(|d| model::same_name(&d.name, x)) {
                        def.groups.push(GroupDef { name: x.clone(), parent: op.str("group_parent").map(str::to_string) });
                    }
                    Some(x.clone())
                }
                _ => None,
            };
        }
        if f.group.is_some() && f.shape == Shape::Single {
            return bad(format!("{} is in a group, so it must be multi or multi2", f.name));
        }
        for (k, slot) in [("heading", &mut f.heading), ("pattern", &mut f.pattern), ("regex", &mut f.regex)] {
            if let Some(v) = op.get(k) {
                *slot = match v {
                    Json::Str(x) if !x.is_empty() => Some(x.clone()),
                    _ => None,
                };
            }
        }
        if let Some(r) = &f.regex {
            if let Err(e) = text::regex::Regex::new(r) {
                return bad(format!("the pattern rule {} is not a valid regular expression: {}", r, e));
            }
        }
        if let Some(w) = op.get("width") {
            f.width = match w {
                Json::Num(n) => n.parse().ok(),
                _ => None,
            };
        }
        for (k, slot) in [("required", &mut f.required), ("unique", &mut f.unique), ("ci", &mut f.ci), ("natural", &mut f.natural), ("sensitive", &mut f.sensitive), ("indexed", &mut f.indexed)] {
            if let Some(b) = op.boolean(k) {
                *slot = b;
            }
        }
        if f.natural && f.ty != FieldType::Text {
            return Err(Error::NaturalNotText(format!(
                "catalog.natural_not_text: {} is {}: natural order (digit runs by value) is for a text field; a number field already sorts by value",
                f.name,
                f.ty.name()
            )));
        }
        if let Some(a) = op.strs("allowed") {
            f.allowed = a;
        }
        if let Some(d) = op.str("description") {
            f.description = d.to_string();
        }
        if f.unique && f.ty == FieldType::Binary {
            return bad("a binary field cannot be unique");
        }
        let _ = meta;
        Ok(())
    }

    fn define_field(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let (meta, mut def) = self.file_of(op)?;
        let name = req(op, "name")?;
        self.name_free(&def, name, None)?;
        let comp = op.get("computed");
        let virt = comp.is_some_and(|c| c.str("mode") != Some("stored"));
        let pos = if virt {
            if op.num("pos").is_some() {
                return bad("a virtual computed field has no position (make it stored to keep it at one)");
            }
            0
        } else {
            match op.num("pos") {
                Some(p) if (1..=limits::MAX_FIELD_POSITION as u64).contains(&p) => {
                    if def.dropped_pos.contains(&(p as u32)) {
                        return bad(format!("position {} of {} held a field that was dropped: a position is never given twice (what was left there, a sealed value too, would show in the new field)", p, def.name));
                    }
                    p as u32
                }
                Some(_) => return bad(format!("pos is 1 to {}", limits::MAX_FIELD_POSITION)),
                // the next position never given before: a dropped field's position is not
                // given again, its old data would reappear in the new field
                None => {
                    let next = def.next_pos.max(def.fields.iter().map(|f| f.pos).max().unwrap_or(0) + 1);
                    if next > limits::MAX_FIELD_POSITION {
                        return bad(format!("{} has used every position (1 to {}) and none is ever given twice: leave pos out to take the next one never used", def.name, limits::MAX_FIELD_POSITION));
                    }
                    next
                }
            }
        };
        if let Some(o) = def.field_at(pos) {
            return bad(format!("position {} of {} is already field {}: a stored field has one position and one name (a second view of the same data is a computed field)", pos, def.name, o.name));
        }
        if def.next_field_id > state::MAX_FIELD_ID {
            return bad(format!("a file has at most {} field definitions (a field id is never used twice)", state::MAX_FIELD_ID));
        }
        if pos > 0 {
            def.next_pos = def.next_pos.max(pos + 1);
        }
        let mut f = FieldDef::new(def.next_field_id, pos, name, FieldType::Text);
        def.next_field_id += 1;
        let st = self.state();
        self.apply_props(&mut f, &mut def, &meta, op)?;
        if f.ty == FieldType::Ref {
            f.refspec = Some(self.parse_ref(&st, &meta, &def, name, op)?);
        } else if op.get("ref").is_some() {
            return bad("ref belongs to a field of type ref");
        }
        let mut row_changed = false;
        if op.boolean("encrypted").unwrap_or(false) {
            if f.unique || f.is_ref() {
                return bad(format!("{} is encrypted: it cannot be unique or a ref (it can be indexed: equality only)", name));
            }
            row_changed = true;
        }
        if f.wants_index() {
            self.want_index_ok(&meta, &f)?;
        }
        if (f.unique || f.is_ref()) && meta.is_encrypted(pos) {
            return bad(format!("position {} is encrypted: it cannot be unique or a ref", pos));
        }
        let id = f.id;
        let wants = f.wants_index();
        let is_computed = comp.is_some();
        if is_computed {
            if f.is_ref() || f.ty == FieldType::Binary {
                return bad(format!("a computed field cannot be of type {}", f.ty.name()));
            }
            // (a virtual one may be in a group: it is a row formula, one answer for each row)
            if f.unique || f.required || row_changed || (virt && (f.indexed || f.checked)) || (f.group.is_some() && !virt) {
                return bad(format!("{} is computed: it cannot be unique, required, indexed, checked or encrypted unless it is stored (and stored ones are not encrypted); only a virtual one is in a group (a row formula)", name));
            }
            if meta.is_encrypted(pos) && pos != 0 {
                return bad(format!("position {} is encrypted: a computed field cannot be kept there", pos));
            }
        }
        // an encrypted field: the position becomes encrypted now, with this field's id as its key id
        // (a position already encrypted keeps the key id it has), and what is stored there is sealed
        let meta = if row_changed { self.encrypt_positions(s, &meta, &def, &[(pos, Some(id))])?.0 } else { meta };
        def.fields.push(f);
        def.fields.sort_by_key(|f| f.pos);
        if let Some(c) = comp {
            let mut c2 = c.clone();
            if let Json::Obj(items) = &mut c2 {
                items.retain(|(k, _)| k != "mode");
                items.push(("mode".into(), jx::s(if virt { "virtual" } else { "stored" })));
            }
            self.apply_computed(&meta, &mut def, id, &c2, true)?;
        }
        let stored_computed = is_computed && !virt;
        if wants {
            def.indexes.insert(id, IndexState::Building);
            if op.boolean("build").unwrap_or(true) && !stored_computed {
                self.build_index(s, &meta, &mut def, id)?;
            }
        }
        if stored_computed {
            self.want_backfill(&meta.row.name, id);
        }
        self.save(s, &meta, &def)?;
        Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(name)), ("id", jx::n(id as u64)), ("pos", jx::n(pos as u64))]), true))
    }

    /// Makes the positions encrypted and SEALS what is stored there: a field that is encrypted
    /// never holds plaintext, so every non-empty value at the position that is not sealed already
    /// is sealed (version 2, bound to the file, the field and the record), in this transaction.
    ///
    /// Each entry is `(position, key id)`: the id of the field the key is bound to, or None to take
    /// the field described at the position now, else the loose key id of a position no field
    /// describes.  An encrypted position keeps the key id it has.  `def` is the description as the
    /// change has it (a field it is defining may not be stored yet).  The records are written
    /// without the record hooks (the values change form, not meaning: no index entry moves, no rule
    /// runs, and the audit journal never sees the plaintext as a "before" body); an index of the
    /// plain values of a field that is becoming encrypted is refused.  Returns the file as it is now
    /// and the number of values sealed.
    pub(crate) fn encrypt_positions(&self, s: &mut Session, meta: &FileMeta, def: &FileDef, add: &[(u32, Option<u32>)]) -> Result<(FileMeta, u64)> {
        // the row as the transaction has it (a change made earlier in it counts)
        let (mut row, stored_def) = self.read_record(s, &meta.row.name)?;
        if row.id.is_empty() {
            row.id = state::new_file_id();
        }
        let mut todo: Vec<(u32, u32)> = Vec::new();
        for (pos, kfid) in add {
            let kfid = match (row.encrypted.contains(pos), kfid) {
                (true, _) => row.key_fid(*pos),
                (false, Some(k)) => *k,
                (false, None) => def.field_at(*pos).filter(|f| f.computed.is_none()).map_or(state::LOOSE_KEY_FID + pos, |f| f.id),
            };
            if !row.encrypted.contains(pos) {
                // B7: a position the commit trigger rewrites (a stored computed field) or that is a ref cannot be kept sealed
                if let Some(f) = def.field_at(*pos).or_else(|| stored_def.as_ref().and_then(|d| d.field_at(*pos))) {
                    if f.is_ref() || f.computed.as_ref().is_some_and(|c| c.stored) {
                        return bad(format!("{} cannot be encrypted while it is unique, a ref or computed", f.name));
                    }
                }
                if let Some(f) = stored_def.as_ref().and_then(|d| d.field_at(*pos)) {
                    if stored_def.as_ref().is_some_and(|d| d.indexes.contains_key(&f.id)) {
                        return bad(format!("{} holds an index of its plain values: drop the index, encrypt the field, then index it again (a blind index)", f.name));
                    }
                }
                row.add_encrypted(*pos, kfid);
            }
            todo.push((*pos, kfid));
        }
        let mut new_def = stored_def;
        if let Some(d) = new_def.as_mut() {
            for (pos, _) in &todo {
                d.next_pos = d.next_pos.max(pos + 1);
            }
        }
        s.write(ks::FILES, meta.row.name.as_bytes(), filerec::encode(&row, new_def.as_ref()).as_bytes())?;
        let mut sealed = 0u64;
        for (pos, kfid) in &todo {
            sealed += self.seal_stored(s, &row, *pos, *kfid)?;
        }
        Ok((FileMeta { row, def: meta.def.clone() }, sealed))
    }

    /// Seals the plaintext values stored at `pos` of every record of the file (see `encrypt_positions`).
    fn seal_stored(&self, s: &mut Session, row: &FileRow, pos: u32, kfid: u32) -> Result<u64> {
        let key = self.keys.0.as_ref().map(|k| k(&row.id, kfid));
        let mut n = 0u64;
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = s.range(row.ks, from.as_deref(), None, Direction::Forward, Some(5000))?;
            if page.is_empty() {
                break;
            }
            for (id, data) in &page {
                let slice = rec::field_slice(data, pos);
                if slice.is_empty() {
                    continue;
                }
                let Some(key) = &key else {
                    return bad(format!(
                        "{} holds values at position {} that cannot be checked as sealed, and this process holds no field keys: change it through the server",
                        row.name, pos
                    ));
                };
                let bound = record::enc::Bound { file_id: &row.id, fid: kfid };
                // sealed means: it OPENS, for this record, with this field's key (a text that only begins like a
                // sealed value, planted or left by another build, is plaintext and is sealed)
                if record::enc::is_encrypted(slice) && record::enc::open_value(key, bound, id, slice).is_ok() {
                    continue;
                }
                let sealed = record::enc::seal_value(key, bound, id, slice);
                s.put_raw(row.ks, id, Some(&rec::set_field(data, pos, &sealed)))?;
                n += 1;
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 5000 {
                break;
            }
        }
        Ok(n)
    }

    /// The one place a file's `sensitive` flag is changed after the file was made (the description
    /// is kept as the transaction has it).
    fn update_row(&self, s: &mut Session, file: &str, sensitive: Option<bool>) -> Result<()> {
        let (mut row, def) = self.read_record(s, file)?;
        if let Some(on) = sensitive {
            row.sensitive = on;
        }
        s.write(ks::FILES, file.as_bytes(), filerec::encode(&row, def.as_ref()).as_bytes())?;
        Ok(())
    }

    /// The field numbers `op[key]` holds (an array of numbers 1 to 9999), sorted, no repeats.
    fn positions(op: &Json, key: &str) -> Result<Vec<u32>> {
        let mut v = Vec::new();
        match op.get(key) {
            None | Some(Json::Null) => {}
            Some(Json::Arr(a)) => {
                for x in a {
                    match x {
                        Json::Num(n) => match n.parse::<u32>() {
                            Ok(k) if (1..=limits::MAX_FIELD_POSITION).contains(&k) => v.push(k),
                            _ => return bad(format!("a field number is 1 to {}", limits::MAX_FIELD_POSITION)),
                        },
                        _ => return bad(format!("{} holds numbers", key)),
                    }
                }
            }
            Some(_) => return bad(format!("{} is an array of field numbers", key)),
        }
        v.sort_unstable();
        v.dedup();
        Ok(v)
    }

    fn alter_field(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let (mut meta, mut def) = self.file_of(op)?;
        let name = req(op, "name")?;
        let cur = def.field(name).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, name)))?.clone();
        // a computed field's type is part of its definition (there are no stored values to report on, or they are derived again): it is
        // changed here, and what the live deployment uses of it is guarded like any field's (`apply_guarded`: out of its family, refused)
        let retype_computed = cur.computed.is_some() && op.get("type").is_some();
        if op.get("type").is_some() && !retype_computed {
            return bad("a type change is retype_field (it reports the values that would become invalid first)");
        }
        if retype_computed {
            match op.str("type").and_then(FieldType::parse) {
                Some(FieldType::Ref) | None => return bad("a computed field's type is a text, number, integer, date, time, datetime or boolean type"),
                Some(t) if t == cur.ty => {}
                Some(_) if cur.ty == FieldType::Ref => return bad("a ref field is defined with its relationship"),
                Some(_) => {}
            }
        }
        let old_def = def.clone();
        let mut f = cur.clone();
        if let Some(n) = op.str("rename") {
            self.name_free(&def, n, Some(f.id))?;
            f.name = n.to_string();
        }
        let mut o2 = op.clone();
        if let Json::Obj(items) = &mut o2 {
            if !retype_computed {
                items.retain(|(k, _)| k != "type");
            }
        }
        self.apply_props(&mut f, &mut def, &meta, &o2)?;
        if f.checked && (f.unique != cur.unique || f.required != cur.required || f.allowed != cur.allowed || f.regex != cur.regex) {
            return bad(format!("{} is checked: switch checking off before changing its rules, then check it again", f.name));
        }
        if f.shape != cur.shape && f.checked {
            return bad("the shape of a checked field cannot change");
        }
        if (cur.unique && !f.unique) || (f.shape != Shape::Single && cur.shape == Shape::Single) {
            if let Some(set) = self.same_key_join_user(&meta.row.name, cur.id) {
                return bad(format!("{} joins {} in the same-key set {}: it must stay unique and single-valued (drop the member from the set first)", cur.name, meta.row.name, set));
            }
        }
        if f.shape != cur.shape || f.ci != cur.ci || f.natural != cur.natural {
            if def.indexes.contains_key(&f.id) {
                def.indexes.insert(f.id, IndexState::Building);
            }
        }
        if let Some(true) = op.boolean("encrypted") {
            if f.unique || f.is_ref() || f.computed.is_some() {
                return bad(format!("{} cannot be encrypted while it is unique, a ref or computed", f.name));
            }
            if def.indexes.contains_key(&f.id) && !meta.is_encrypted(f.pos) {
                return bad(format!("{} holds an index of its plain values: drop the index, encrypt the field, then index it again (a blind index)", f.name));
            }
            // the values already stored there are sealed in this transaction (never left in the clear)
            meta = self.encrypt_positions(s, &meta, &def, &[(f.pos, Some(f.id))])?.0;
        } else if op.boolean("encrypted") == Some(false) && meta.is_encrypted(f.pos) {
            return bad("an encrypted field stays encrypted");
        }
        let fid = f.id;
        let wants = f.wants_index();
        if (f.unique || f.is_ref()) && meta.is_encrypted(f.pos) {
            return bad(format!("{} is encrypted: it cannot be unique or a ref", f.name));
        }
        if wants {
            self.want_index_ok(&meta, &f)?;
        }
        if let Some(slot) = def.fields.iter_mut().find(|g| g.id == fid) {
            *slot = f;
        }
        if wants {
            let rebuild = !def.indexes.contains_key(&fid) || def.indexes.get(&fid) == Some(&IndexState::Building);
            if rebuild {
                def.indexes.insert(fid, IndexState::Building);
                if op.boolean("build").unwrap_or(true) {
                    self.build_index(s, &meta, &mut def, fid)?;
                }
            }
        } else if def.indexes.contains_key(&fid) {
            self.clear_index(s, state::index_ks(meta.row.ks, fid))?;
            def.indexes.remove(&fid);
        }
        // A renamed field is renamed inside the expressions that read it: renaming breaks nothing.
        if old_def.field_by_id(fid).is_some_and(|o| o.name != f_name(&def, fid)) {
            let (old_f, new_name) = (old_def.field_by_id(fid).cloned(), f_name(&def, fid));
            if let Some(o) = old_f {
                // a field that names this one as its currency field follows the new name
                for g in def.fields.iter_mut() {
                    if g.currency_field.as_deref().is_some_and(|c| o.name.eq_ignore_ascii_case(c)) {
                        g.currency_field = Some(new_name.clone());
                    }
                }
                for l in def.column_lists.iter_mut() {
                    for c in l.columns.iter_mut() {
                        if o.name.eq_ignore_ascii_case(c) {
                            *c = new_name.clone();
                        }
                    }
                }
            }
            let ids: Vec<u32> = def.fields.iter().filter(|g| g.computed.as_ref().is_some_and(|c| c.refs.contains(&fid))).map(|g| g.id).collect();
            for gid in ids {
                let cur_expr = def.field_by_id(gid).and_then(|g| g.computed.as_ref()).map(|c| c.expr.clone()).unwrap_or_default();
                let new_expr = computed::rename_in(&old_def, &def, &cur_expr);
                if let Some(c) = def.fields.iter_mut().find(|g| g.id == gid).and_then(|g| g.computed.as_mut()) {
                    c.expr = new_expr;
                }
            }
        }
        if let Some(cj) = op.get("computed") {
            if def.field_by_id(fid).is_some_and(|g| g.computed.is_none()) {
                return bad("a field cannot become computed: define a computed field");
            }
            self.apply_computed(&meta, &mut def, fid, cj, false)?;
            if def.field_by_id(fid).is_some_and(|g| g.is_stored_computed()) {
                if def.indexes.contains_key(&fid) {
                    def.indexes.insert(fid, IndexState::Building);
                }
                self.want_backfill(&meta.row.name, fid);
            }
        }
        // a stored formula of another type holds its answers in the new type: they are worked out again
        if retype_computed && op.get("computed").is_none() && def.field_by_id(fid).is_some_and(|g| g.is_stored_computed() && g.ty != cur.ty) {
            if def.indexes.contains_key(&fid) {
                def.indexes.insert(fid, IndexState::Building);
            }
            self.want_backfill(&meta.row.name, fid);
        }
        self.save(s, &meta, &def)?;
        Ok((jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f_name(&def, fid)))]), true))
    }

    /// `{"op":"set_currency","file","field","currency":CODE|null}` or `{..., "currency_field":"CUR"|null}` (names table M10-M13):
    /// how a number field's values are shown to a person.  Display only: no stored value changes.  Setting one of the two clears the
    /// other (M12); a null clears what it names.
    fn set_currency(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let (meta, mut def) = self.file_of(op)?;
        let field = req(op, "field")?;
        let f = def.field(field).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, field)))?.clone();
        let (has_cur, has_curf) = (op.get("currency").is_some(), op.get("currency_field").is_some());
        if !has_cur && !has_curf {
            return bad("set_currency needs currency (an ISO 4217 code, or null) or currency_field (the name of a text field, or null)");
        }
        let text_of = |k: &str| -> Result<Option<String>> {
            match op.get(k) {
                None | Some(Json::Null) => Ok(None),
                Some(Json::Str(x)) if !x.is_empty() => Ok(Some(x.clone())),
                Some(_) => bad(format!("{} is a text (or null to clear it)", k)),
            }
        };
        let (cur, curf) = (text_of("currency")?, text_of("currency_field")?);
        if cur.is_some() && curf.is_some() {
            return bad("a field has a currency or a currency_field, not both: send one of them");
        }
        if (cur.is_some() || curf.is_some()) && !matches!(f.ty, FieldType::Number(_)) {
            return bad(format!("{} is {}: only a number field can show as money", f.name, f.ty.name()));
        }
        let mut new_cur = f.currency.clone();
        let mut new_curf = f.currency_field.clone();
        if let Some(c) = &cur {
            let up = c.to_ascii_uppercase();
            if !locales::is_currency(&up) {
                return bad(format!("{:?} is not an ISO 4217 currency code CLDR knows (nearest: {})", c, locales::nearest_currencies(&up).join(", ")));
            }
            new_cur = Some(up);
            new_curf = None;
        } else if has_cur {
            new_cur = None;
        }
        if let Some(c) = &curf {
            let refuse = |why: String| -> Result<(Json, bool)> { bad(format!("catalog.currency_field: {}", why)) };
            let Some(g) = def.field(c) else {
                return if c.contains('.') {
                    refuse(format!("{} is a field of a same-key member: the currency comes from a field of this record", c))
                } else {
                    refuse(format!("{} has no field {} to hold the currency", meta.row.name, c))
                };
            };
            if g.id == f.id {
                return refuse(format!("{} cannot hold its own currency", f.name));
            }
            if g.computed.is_some() {
                return refuse(format!("{} is a computed field: the currency comes from a stored text field", g.name));
            }
            if g.ty == FieldType::Ref {
                return refuse(format!("{} is a ref: the currency comes from a text field of this record", g.name));
            }
            if g.ty != FieldType::Text {
                return refuse(format!("{} is {}: the currency field is a text field", g.name, g.ty.name()));
            }
            match (&g.group, &f.group) {
                (Some(a), b) if b.as_ref() != Some(a) => return refuse(format!("{} is a field of the group {}, which {} is not in", g.name, a, f.name)),
                (None, _) if g.shape != Shape::Single => return refuse(format!("{} is multivalued and outside the group: the currency field is single-valued, or in the same group", g.name)),
                _ => {}
            }
            new_curf = Some(g.name.clone());
            new_cur = None;
        } else if has_curf {
            new_curf = None;
        }
        let rep = |c: &Option<String>, cf: &Option<String>| {
            jx::obj(vec![("file", jx::s(&meta.row.name)), ("field", jx::s(&f.name)), ("currency", c.as_deref().map_or(Json::Null, jx::s)), ("currency_field", cf.as_deref().map_or(Json::Null, jx::s))])
        };
        if new_cur == f.currency && new_curf == f.currency_field {
            return Ok((rep(&new_cur, &new_curf), false));
        }
        if let Some(ff) = def.fields.iter_mut().find(|g| g.id == f.id) {
            ff.currency = new_cur.clone();
            ff.currency_field = new_curf.clone();
        }
        self.save(s, &meta, &def)?;
        Ok((rep(&new_cur, &new_curf), true))
    }

    fn retype_field(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let (meta, mut def) = self.file_of(op)?;
        let name = req(op, "name")?;
        let cur = def.field(name).ok_or_else(|| Error::NotFound(format!("{} has no field {}", meta.row.name, name)))?.clone();
        let t = req(op, "type")?;
        let new = FieldType::parse(t).ok_or_else(|| Error::Invalid(format!("{} is not a type", t)))?;
        if new == FieldType::Ref || cur.ty == FieldType::Ref {
            return bad("a ref field is defined with its relationship: drop it and define it again");
        }
        if cur.computed.is_some() {
            return bad(format!("{} is computed: its type is part of its definition; drop it and define it again", cur.name));
        }
        let apply = op.boolean("apply").unwrap_or(false);
        // Count the values that would stop fitting.
        let mut total = 0u64;
        let mut invalid = 0u64;
        let mut examples: Vec<String> = Vec::new();
        for (id, data) in s.range(meta.row.ks, None, None, Direction::Forward, None)? {
            for (_, _, v) in rec::leaves(rec::field_slice(&data, cur.pos), cur.shape) {
                total += 1;
                // text in the ISO form of a date, time or datetime is converted to the stored digits when applied
                if new.validity(&v) == Validity::Invalid && crate::value::input_form(&new, &v).is_none() {
                    invalid += 1;
                    if examples.len() < 5 {
                        examples.push(format!("{}: '{}'", String::from_utf8_lossy(&id), v));
                    }
                }
            }
        }
        let report = jx::obj(vec![
            ("file", jx::s(&meta.row.name)),
            ("field", jx::s(&cur.name)),
            ("from", jx::s(&cur.ty.name())),
            ("to", jx::s(&new.name())),
            ("values", jx::n(total)),
            ("would_be_invalid", jx::n(invalid)),
            ("examples", jx::arr_s(examples.iter().map(|s| s.as_str()))),
            ("applied", jx::b(apply)),
        ]);
        if !apply {
            return Ok((report, false));
        }
        if cur.checked && invalid > 0 {
            return bad(format!("{} is checked and {} value(s) would become invalid: nothing was changed", cur.name, invalid));
        }
        let fid = cur.id;
        if new != FieldType::Text {
            if let Some(user) = def.fields.iter().find(|g| g.currency_field.as_deref().is_some_and(|c| model::same_name(c, &cur.name))) {
                return bad(format!("catalog.currency_field: {} is the currency field of {}: it stays a text field (clear that first)", cur.name, user.name));
            }
        }
        if let Some(slot) = def.fields.iter_mut().find(|g| g.id == fid) {
            // natural order is for text: a field that stops being text stops being natural
            if new != FieldType::Text {
                slot.natural = false;
            }
            // only a number field shows as money
            if !matches!(new, FieldType::Number(_)) {
                slot.currency = None;
                slot.currency_field = None;
            }
            slot.ty = new;
        }
        if let Some(f) = def.field_by_id(fid).cloned() {
            self.normalise_file(s, &meta, &f)?;
        }
        if def.indexes.contains_key(&fid) {
            def.indexes.insert(fid, IndexState::Building);
            self.build_index(s, &meta, &mut def, fid)?;
        }
        // Stored computed fields read what was retyped: their values are made again.
        for g in def.fields.iter().filter(|g| g.is_stored_computed()) {
            if g.computed.as_ref().is_some_and(|c| c.refs.contains(&fid)) {
                if def.indexes.contains_key(&g.id) {
                    def.indexes.insert(g.id, IndexState::Building);
                }
                self.want_backfill(&meta.row.name, g.id);
            }
        }
        self.save(s, &meta, &def)?;
        Ok((report, true))
    }

    /// Rewrites the values of a fixed-scale number field with exactly its scale, and the ISO values
    /// of a date, time or datetime field as the stored digits.
    fn normalise_file(&self, s: &mut Session, meta: &FileMeta, f: &FieldDef) -> Result<()> {
        if !(matches!(f.ty, FieldType::Number(Some(_))) || f.ty.is_temporal()) || meta.is_encrypted(f.pos) {
            return Ok(());
        }
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = s.range(meta.row.ks, from.as_deref(), None, Direction::Forward, Some(5000))?;
            if page.is_empty() {
                return Ok(());
            }
            for (id, data) in &page {
                if let Some(n) = crate::rules::normalise_field(f, data) {
                    s.write(meta.row.ks, id, &n)?;
                }
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 5000 {
                return Ok(());
            }
        }
    }

    /// Removes every entry of an index.
    fn clear_index(&self, s: &mut Session, ik: store::Keyspace) -> Result<()> {
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = s.range(ik, from.as_deref(), None, Direction::Forward, Some(20_000))?;
            if page.is_empty() {
                return Ok(());
            }
            for (k, _) in &page {
                s.put_raw(ik, k, None)?;
            }
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 20_000 {
                return Ok(());
            }
        }
    }

    /// Builds one index from the records, in this transaction, with the file locked: the state
    /// becomes `ready` in the same commit as the entries.
    fn build_index(&self, s: &mut Session, meta: &FileMeta, def: &mut FileDef, field_id: u32) -> Result<()> {
        let f = def.field_by_id(field_id).ok_or_else(|| Error::NotFound("field".into()))?.clone();
        let encrypted = meta.is_encrypted(f.pos);
        let blind = if encrypted {
            let Some(k) = &self.keys.0 else {
                return bad(format!("{} is encrypted: this process holds no field keys, so its index cannot be built here (use the server)", f.name));
            };
            Some(state::BlindKeys::new(k(&meta.row.id, meta.row.key_fid(f.pos))))
        } else {
            None
        };
        let spec = state::IndexSpec {
            field_id,
            pos: f.pos,
            ty: f.ty.clone(),
            shape: f.shape,
            ci: f.ci,
            natural: f.natural,
            ks: state::index_ks(meta.row.ks, field_id),
            state: IndexState::Ready,
            encrypted,
            blind,
            file_id: meta.row.id.clone(),
            key_fid: meta.row.key_fid(f.pos),
        };
        s.lock_file(meta.row.ks)?;
        self.clear_index(s, spec.ks)?;
        self.progress.store(0, Ordering::Relaxed);
        let mut from: Option<Vec<u8>> = None;
        loop {
            let page = s.range(meta.row.ks, from.as_deref(), None, Direction::Forward, Some(20_000))?;
            if page.is_empty() {
                break;
            }
            for (id, data) in &page {
                let entries = state::index_values_try(&spec, id, data).map_err(|e| Error::Invalid(format!("an encrypted value of {} {} does not open ({}): its index cannot be built", meta.row.name, String::from_utf8_lossy(id), e)))?;
                for e in entries {
                    s.put_raw(spec.ks, &txn::index_key(&e, id), Some(&[]))?;
                }
            }
            self.progress.fetch_add(page.len() as u64, Ordering::Relaxed);
            let mut last = page.last().expect("not empty").0.clone();
            last.push(0);
            from = Some(last);
            if page.len() < 20_000 {
                break;
            }
        }
        def.indexes.insert(field_id, IndexState::Ready);
        // An index built now is in the current format: a database that never recorded one has
        // none older than this (the open-time upgrade ran before any index could be made).
        let mut c = counters(s)?;
        if c.index_format.is_none() {
            c.index_format = Some(state::INDEX_FORMAT);
            put_counters(s, &c)?;
        }
        Ok(())
    }

    /// Rebuilds every ready text index (text, ref and auto fields) in the current key format:
    /// before format 2 the keys were the bytes of the text, now they are collation keys.  An
    /// index that cannot be rebuilt here (an encrypted field, no field keys) is set to
    /// `building`, so no query uses it, and the format stays unrecorded for a process that has
    /// the keys.  Runs when a database of an older format is opened.
    fn reindex_text(&self, s: &mut Session) -> Result<(Json, bool)> {
        let st = self.state();
        let mut rebuilt: Vec<String> = Vec::new();
        let mut deferred: Vec<String> = Vec::new();
        for (fname, m) in &st.files {
            let Some(def0) = &m.def else { continue };
            let mut def = def0.clone();
            let mut changed = false;
            for (fid, ist) in def0.indexes.clone() {
                let Some(f) = def0.field_by_id(fid) else { continue };
                if ist != IndexState::Ready || !state::is_text_keyed(&f.ty) {
                    continue;
                }
                let label = format!("{}.{}", fname, f.name);
                if m.is_encrypted(f.pos) && self.keys.0.is_none() {
                    def.indexes.insert(fid, IndexState::Building);
                    deferred.push(label);
                } else {
                    self.build_index(s, m, &mut def, fid)?;
                    rebuilt.push(label);
                }
                changed = true;
            }
            if changed {
                self.save(s, m, &def)?;
            }
        }
        let mut c = counters(s)?;
        if deferred.is_empty() {
            c.index_format = Some(state::INDEX_FORMAT);
            put_counters(s, &c)?;
        } else if c.index_format.is_some() {
            c.index_format = None;
            put_counters(s, &c)?;
        }
        let strs = |v: &[String]| Json::Arr(v.iter().map(|x| jx::s(x)).collect());
        Ok((jx::obj(vec![("rebuilt", strs(&rebuilt)), ("deferred", strs(&deferred))]), true))
    }

    /// Renames a record id and every checked ref by id that holds it, in one transaction.
    fn rename_id(&self, s: &mut Session, op: &Json) -> Result<(Json, bool)> {
        let (meta, _def) = self.file_of(op)?;
        let (old, new) = (req(op, "old")?, req(op, "new")?);
        // ids are NFC (design section 2): the new id is stored, and written into refs, in NFC
        let new_nfc = text::normalize::nfc(new);
        let new = new_nfc.as_str();
        if let Err(why) = crate::idrule::check(new) {
            return bad(format!("{:?} cannot be a record id: {}", new, why));
        }
        let Some(data) = s.read(meta.row.ks, old.as_bytes())? else { return Err(Error::NotFound(format!("{} has no record {}", meta.row.name, old))) };
        if s.read(meta.row.ks, new.as_bytes())?.is_some() {
            return Err(Error::Exists(format!("{} already has a record {}", meta.row.name, new)));
        }
        // An encrypted value is bound to its record id: under the new id it is opened with the old one
        // and sealed again, or it would never open.
        let mut data = data;
        for pos in &meta.row.encrypted {
            let slice = rec::field_slice(&data, *pos);
            if slice.is_empty() || !record::enc::is_encrypted(slice) {
                continue;
            }
            let Some(keys) = &self.keys.0 else {
                return bad(format!("{} has encrypted values, which are bound to the record id, and this process holds no field keys to seal them again under the new id: rename it through the server", meta.row.name));
            };
            let kfid = meta.row.key_fid(*pos);
            let key = keys(&meta.row.id, kfid);
            let bound = record::enc::Bound { file_id: &meta.row.id, fid: kfid };
            let plain = record::enc::open_value(&key, bound, old.as_bytes(), slice).map_err(|e| Error::Invalid(format!("the encrypted value at position {} of {} {} does not open ({}): it is not renamed", pos, meta.row.name, old, e)))?;
            let sealed = record::enc::seal_value(&key, bound, new.as_bytes(), &plain);
            data = rec::set_field(&data, *pos, &sealed);
        }
        s.write(meta.row.ks, new.as_bytes(), &data)?;
        s.delete(meta.row.ks, old.as_bytes())?;
        let st = self.state();
        let (mut updated, mut hidden) = (0u64, false);
        for rev in st.reverse_of(&meta.row.name) {
            let Some(src) = st.files.get(&rev.file) else { continue };
            let Some(f) = st.field_of(&rev.file, rev.field_id) else { continue };
            let Some(r) = &f.refspec else { continue };
            if !f.checked || !r.key.is_empty() {
                continue;
            }
            for (rid, rdata) in s.range(src.row.ks, None, None, Direction::Forward, None)? {
                let field = rec::field_slice(&rdata, f.pos);
                let nested = rec::nested(field, f.shape);
                if !nested.iter().flatten().any(|v| v == old) {
                    continue;
                }
                let text: Vec<String> = nested.iter().map(|v| v.iter().map(|x| if x == old { new.to_string() } else { x.clone() }).collect::<Vec<_>>().join("\u{1f}")).collect();
                let joined = if f.shape == Shape::Single { text.concat() } else { text.join("\u{1e}") };
                let fixed = rec::set_field(&rdata, f.pos, joined.as_bytes());
                if let Err(e) = s.write(src.row.ks, &rid, &fixed) {
                    // DF-74 (Q12): a referrer the caller may not read that cannot be updated is refused without naming its file, id or count
                    if s.may_read(&rev.file) {
                        return Err(e.into());
                    }
                    return Err(Error::Invalid("a record in a file you may not read refers to this id and could not be updated, so nothing was renamed".to_string()));
                }
                // DF-74 (Q12): every referrer is updated, but the answer counts only those in files the caller may read
                if s.may_read(&rev.file) {
                    updated += 1;
                } else {
                    hidden = true;
                }
            }
        }
        let mut items = vec![("file", jx::s(&meta.row.name)), ("old", jx::s(old)), ("new", jx::s(new)), ("refs_updated", jx::n(updated))];
        if hidden {
            items.push(("also_in_unreadable", jx::b(true)));
        }
        Ok((jx::obj(items), true))
    }

    /// A reverse name proposed for a ref `field` of `file` pointing at another file.
    pub fn propose_reverse(file: &str, field: &str) -> String {
        // names hold no dot (the dot means "a member of"): a file named ORDER.HISTORY proposes ORDER_HISTORY_...
        format!("{}_{}", file.to_ascii_uppercase(), field.to_ascii_uppercase()).replace('.', "_")
    }
}

/// A transaction's own view (committed state under its pending writes) as a `Reader`.
struct SessionReader<'a>(std::cell::RefCell<&'a mut Session>);

fn to_store(e: txn::TxnError) -> store::Error {
    match e {
        txn::TxnError::Store(s) => s,
        o => store::Error::Io(o.to_string()),
    }
}

impl store::Reader for SessionReader<'_> {
    fn get(&self, k: store::Keyspace, key: &[u8]) -> store::Result<Option<Vec<u8>>> {
        self.0.borrow_mut().read(k, key).map_err(to_store)
    }
    fn range(&self, k: store::Keyspace, from: Option<&[u8]>, to: Option<&[u8]>, dir: Direction, limit: Option<usize>) -> store::Result<Vec<store::Pair>> {
        self.0.borrow_mut().range(k, from, to, dir, limit).map_err(to_store)
    }
}

fn f_name_of(st: &State, file: &str, id: u32) -> String {
    st.field_of(file, id).map(|f| f.name.clone()).unwrap_or_default()
}

fn f_name(def: &FileDef, id: u32) -> String {
    def.field_by_id(id).map(|f| f.name.clone()).unwrap_or_default()
}

fn req<'a>(op: &'a Json, k: &str) -> Result<&'a str> {
    op.str(k).ok_or_else(|| Error::Invalid(format!("{} is required", k)))
}

