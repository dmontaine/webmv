// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The app routes (studio API section 5): a user's only door to code and data.  The server
//! resolves the app at the LIVE version, checks its audience, then the caller's grants (the app
//! narrows, never widens).  A form shows and takes only the fields it names: search, sort and
//! filters touch only visible, unmasked form fields; the row scope (`where`) holds on every read,
//! write and delete by id; `require` and `readonly` rules are enforced on writes; groups are
//! written whole; ETags are keyed (HMAC with a per-database key over what the form shows) and
//! never a hash of stored bytes; handlers get server-built input.

use crate::dbs::{DbHandle, FileInfo};
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::queries::{query_error, ApiHost};
use crate::records::{locked, record_json, valid_id, with_txn};
use crate::{progs, Ctx};
use crate::facts::{ask, may, Facts};
use auth::authz::{decide, Door, Object, Privilege};
use auth::jx::{self, Get};
use auth::{Principal, Right};
use catalog::model::Shape;
use catalog::{FieldType, State};
use http::Response;
use journal::audit::{self, Action, Entry, Outcome};
use locks::{Mode, Target};
use programs::deploy::Loaded;
use query::{Input, Params, RunCtx};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use store::Reader;
use studio::rules::{self, Env as RuleEnv, FieldState, RType, Rule};
use text::json::{self, Json};

pub const MASKED: &str = "***";

// ---- the per-database key and the keyed ETag ----------------------------------------------------

/// The key of this database's app ETags (and of the tokens that sign a bulk plan): derived from the
/// installation's key and the database's id by the fixed label `apps-etag`, so nothing is stored
/// and a restore of the database has it.
pub(crate) fn app_key(dbh: &DbHandle) -> ApiResult<crypto::SecretKey> {
    // bound to the database's name too (backup design 8a S1): a value made for one database is refused by another
    Ok(dbh.db.crypt().bound_key("apps-etag"))
}

fn keyed_etag(key: &crypto::SecretKey, db: &str, form: &str, id: &[u8], shown: &str) -> String {
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    let mut data = format!("tfmd app etag v1\0{}\0{}\0", db, form).into_bytes();
    data.extend_from_slice(id);
    data.push(0);
    data.extend_from_slice(shown.as_bytes());
    format!("\"{}\"", crypto::to_hex(&crypto::keyed_hash(key, &data)[..16]))
}

// ---- the frozen form ----------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct FFld {
    pub id: u32,
    pub key: String,
    pub name: String,
    pub ty: String,
    pub shape: String,
    pub hidden: bool,
    pub readonly: bool,
    pub writable: bool,
    pub masked: bool,
    pub group: Option<String>,
    /// (file, field id, name) of each ref followed; empty for a field of the form's file.
    pub path: Vec<(String, u32, String)>,
}

pub(crate) struct FF {
    pub name: String,
    pub file: String,
    pub allow: Vec<String>,
    pub where_: Option<Json>,
    pub fields: Vec<FFld>,
    pub groups: Vec<(String, Vec<u32>)>,
    pub defaults: BTreeMap<String, String>,
    pub rules: Vec<Rule>,
    pub load: Option<String>,
    pub save: Option<String>,
    /// The handlers the form file marks heavy (`{"program": ..., "heavy": true}`): each takes a heavy slot (selfconfig names row 93).
    pub heavy_load: bool,
    pub heavy_save: bool,
    pub raw: Json,
}

pub(crate) fn ff_of_json(j: &Json) -> Option<FF> {
    let mut fields = Vec::new();
    for f in j.arr("fields")? {
        let path: Vec<(String, u32, String)> = f.arr("path").map(|a| a.iter().map(|h| (h.str("file").unwrap_or("").to_string(), h.num("id").unwrap_or(0) as u32, h.str("name").unwrap_or("").to_string())).collect()).unwrap_or_default();
        fields.push(FFld {
            id: f.num("id")? as u32,
            key: f.str("key")?.to_string(),
            name: f.str("name")?.to_string(),
            ty: f.str("type")?.to_string(),
            shape: f.str("shape").unwrap_or("single").to_string(),
            hidden: f.boolean("hidden").unwrap_or(false),
            readonly: f.boolean("readonly").unwrap_or(false),
            writable: f.boolean("writable").unwrap_or(false),
            masked: f.boolean("masked").unwrap_or(false),
            group: f.str("group").map(str::to_string),
            path,
        });
    }
    let groups = j.arr("groups").map(|a| a.iter().map(|g| (g.str("name").unwrap_or("").to_string(), g.arr("members").map(|m| m.iter().filter_map(|x| if let Json::Num(n) = x { n.parse().ok() } else { None }).collect()).unwrap_or_default())).collect()).unwrap_or_default();
    let defaults = match j.get("defaults") {
        Some(Json::Obj(m)) => m.iter().filter_map(|(k, v)| if let Json::Str(s) = v { Some((k.clone(), s.clone())) } else { None }).collect(),
        _ => BTreeMap::new(),
    };
    let mut rs = Vec::new();
    for r in j.arr("rules").map(|v| v.as_slice()).unwrap_or(&[]) {
        let when = rules::parse_frozen(j.str("file")?, r.str("when")?).ok()?;
        let names = r.arr("fields")?.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.to_ascii_lowercase()) } else { None }).collect();
        rs.push(Rule { when, then: rules::Then::parse(r.str("then")?)?, fields: names });
    }
    Some(FF {
        name: j.str("name")?.to_string(),
        file: j.str("file")?.to_string(),
        allow: j.arr("allow").map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default(),
        where_: j.get("where").cloned(),
        fields,
        groups,
        defaults,
        rules: rs,
        load: j.get("handlers").and_then(|h| h.str("load")).map(str::to_string),
        save: j.get("handlers").and_then(|h| h.str("save")).map(str::to_string),
        heavy_load: j.arr("heavy_handlers").is_some_and(|a| a.iter().any(|x| matches!(x, Json::Str(s) if s == "load"))),
        heavy_save: j.arr("heavy_handlers").is_some_and(|a| a.iter().any(|x| matches!(x, Json::Str(s) if s == "save"))),
        raw: j.clone(),
    })
}

impl FF {
    fn allows(&self, what: &str) -> bool {
        self.allow.iter().any(|a| a == what)
    }
    pub(crate) fn field(&self, key: &str) -> Option<&FFld> {
        let k = key.to_ascii_lowercase();
        self.fields.iter().find(|f| f.key == k)
    }
}

// ---- opening an app -----------------------------------------------------------------------------

pub(crate) struct AppCtx {
    pub dbh: Arc<DbHandle>,
    pub p: Principal,
    pub st: Arc<State>,
    pub loaded: Arc<Loaded>,
    pub app: String,
    pub app_json: Json,
}

impl AppCtx {
    /// The door of an app's own acts: the app door (F6: an app has no request context of its own, so its door is its own helper).
    pub(crate) fn door(&self) -> Door {
        Door::App
    }
}

fn not_found() -> ApiError {
    ApiError::new(404, "app.not_found", "There is no such app that you may use. List the apps first.")
}

/// The audience of an app as stored (None: nobody has been chosen).
pub(crate) fn audience_of(dbh: &DbHandle, app: &str) -> ApiResult<Option<Json>> {
    match dbh.db.store().get(store::ks::APP_AUDIENCES, format!("aud/{}", app).as_bytes())? {
        None => Ok(None),
        Some(v) => Ok(json::parse(&String::from_utf8_lossy(&v)).ok()),
    }
}

/// The audience as stored, as `app.use` takes it: the people named and the roles named (a name that is no role of a database is
/// one nobody holds, so it is dropped: a role string is parsed with `Level::parse_role`).
pub(crate) fn audience_of_json(aud: &Json) -> auth::authz::Audience {
    let list = |k: &str| -> Vec<String> { aud.arr(k).map(|a| a.iter().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect()).unwrap_or_default() };
    auth::authz::Audience { people: list("people"), roles: list("roles").iter().filter_map(|r| auth::Level::parse_role(r)).collect() }
}

fn in_audience(door: Door, aud: &Json, p: &Principal, db: &str) -> bool {
    let a = audience_of_json(aud);
    ask(door, p, Privilege::AppUse, &Object::db(db).audience(Some(&a))).is_ok()
}

/// Resolves an app for the caller: settings, version, audience; the answers that hide an app the
/// caller may not see are all `app.not_found`.
pub(crate) fn open_app(ctx: &Ctx, app: &str) -> ApiResult<AppCtx> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let preview = match ctx.req.query_param("version") {
        None => None,
        Some(v) => {
            ask(ctx.door(), &p, Privilege::AppPreview, &Object::db(&dbh.name)).map_err(|_| not_found())?;
            Some(v.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::bad("The version must be a whole number. Send the number of a kept version."))?)
        }
    };
    if preview.is_none() {
        // `app.open`: the apps_enabled switch, then the pause for maintenance
        decide(&ctx.subject()?, Privilege::AppOpen, &Object::db(&dbh.name), &Facts::new(ctx.api))?;
    }
    let st = dbh.catalog_state()?;
    let loaded = match preview {
        None => dbh.programs.current(&dbh.db, st.version),
        Some(v) => dbh.programs.load_version(&dbh.db, v, st.version),
    }
    .map_err(|e| if e.starts_with("version ") { not_found() } else { ApiError::internal(e) })?;
    let Some(f) = loaded.file("app", app) else { return Err(not_found()) };
    if preview.is_none() {
        match audience_of(&dbh, app)? {
            Some(aud) if in_audience(ctx.door(), &aud, &p, &dbh.name) => {}
            _ => return Err(not_found()),
        }
    }
    let app_json = json::parse(&f.text).map_err(|e| ApiError::internal(format!("The app {} is damaged: {}", app, e)))?;
    Ok(AppCtx { dbh, p, st, loaded, app: app.to_string(), app_json })
}

pub(crate) fn frozen_forms_of(l: &Loaded) -> Vec<Json> {
    frozen_forms(l)
}

fn frozen_forms(l: &Loaded) -> Vec<Json> {
    match l.frozen.as_deref().and_then(|t| json::parse(t).ok()) {
        Some(Json::Arr(a)) => a,
        _ => Vec::new(),
    }
}

fn menu_has(a: &AppCtx, key: &str, name: &str) -> bool {
    a.app_json.arr("menu").is_some_and(|m| m.iter().any(|e| e.str(key) == Some(name)))
}

/// The dashboard of the project named, as JSON, when the app's menu lists it.
fn menu_dashboard(a: &AppCtx, name: &str) -> Option<Json> {
    if !menu_has(a, "dashboard", name) {
        return None;
    }
    a.loaded.file("dashboard", name).and_then(|f| json::parse(&f.text).ok())
}

/// A saved query a tile of a dashboard in the app's menu runs: it is the app's to run, with the app's rights, though the menu names
/// the dashboard and not the query.
fn dashboard_runs(a: &AppCtx, query: &str) -> bool {
    a.app_json.arr("menu").is_some_and(|m| {
        m.iter().filter_map(|e| e.str("dashboard")).any(|d| a.loaded.file("dashboard", d).and_then(|f| json::parse(&f.text).ok()).is_some_and(|dj| dj.arr("tiles").is_some_and(|ts| ts.iter().any(|t| t.str("query") == Some(query)))))
    })
}

/// The file a form of the live version is over (for the audit entry of a refused write: the form's file is a fact of the version, not a
/// right of the person).
pub(crate) fn form_file(dbh: &DbHandle, form: &str) -> Option<String> {
    let st = dbh.catalog_state().ok()?;
    let loaded = dbh.programs.current(&dbh.db, st.version).ok()?;
    let j = frozen_forms(&loaded).into_iter().find(|f| f.str("name") == Some(form))?;
    ff_of_json(&j).map(|ff| ff.file)
}

/// A form of the app, with the file's catalog row, for a caller who may read the file.
pub(crate) fn open_form(a: &AppCtx, form: &str) -> ApiResult<(FF, FileInfo)> {
    let no = || ApiError::new(404, "form.not_found", "There is no such form in this app. Read the app to see its forms.");
    if !menu_has(a, "form", form) {
        return Err(no());
    }
    let j = frozen_forms(&a.loaded).into_iter().find(|f| f.str("name") == Some(form)).ok_or_else(no)?;
    let ff = ff_of_json(&j).ok_or_else(|| ApiError::internal("a frozen form is damaged"))?;
    if !may(a.door(), &a.p, Right::Read, &a.dbh.name, &ff.file) {
        return Err(no());
    }
    let info = a.dbh.file(&ff.file)?.ok_or_else(no)?;
    Ok((ff, info))
}

// ---- values -------------------------------------------------------------------------------------

pub(crate) fn split_fields(stored: &[u8]) -> Vec<Vec<u8>> {
    stored.split(|&b| b == record::FIELD_MARK).map(|x| x.to_vec()).collect()
}

pub(crate) fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A decimal at its field's scale, the canonical string of the API (`"1234.50"` for `number(2)`: no grouping, `.` as the point,
/// `-` before, no plus sign); a number with no scale is its canonical text.
fn at_scale(n: &catalog::value::Num, scale: Option<u8>) -> String {
    let Some(scale) = scale else { return n.canonical() };
    let mut o = String::new();
    if n.neg && !n.is_zero() {
        o.push('-');
    }
    o.push_str(if n.int.is_empty() { "0" } else { &n.int });
    if scale > 0 {
        o.push('.');
        let mut f = n.frac.clone();
        f.truncate(scale as usize);
        while f.len() < scale as usize {
            f.push('0');
        }
        o.push_str(&f);
    }
    o
}

/// A stored value of a type as the API shows it: (the text, None); or, when it does not fit its type, (null, the original text).
fn typed_text(ty: &FieldType, v: &str) -> (Json, Option<String>) {
    if v.is_empty() {
        return (Json::Str(String::new()), None);
    }
    let fits = !matches!(ty.validity(v), catalog::Validity::Invalid) || catalog::value::input_form(ty, v).is_some();
    if !fits {
        return (Json::Null, Some(v.to_string()));
    }
    let shown = match ty {
        FieldType::Number(scale) => catalog::value::Num::parse(v).map_or_else(|| v.to_string(), |n| at_scale(&n, *scale)),
        FieldType::Integer => catalog::value::Num::parse(v).map_or_else(|| v.to_string(), |n| n.canonical()),
        _ => v.to_string(),
    };
    (Json::Str(shown), None)
}

/// A field's stored bytes as JSON of its shape, with every value shown by its type: (the value, the originals of the values that
/// do not fit - for a list field the list of them, None when all fit).
fn shape_typed(shape: &str, bytes: &[u8], ty: &FieldType) -> (Json, Option<Json>) {
    let mut bad: Vec<Json> = Vec::new();
    let mut one = |b: &[u8]| -> Json {
        let (j, orig) = typed_text(ty, &s(b));
        if let Some(o) = orig {
            bad.push(Json::Str(o));
        }
        j
    };
    let value = match shape {
        "single" => one(bytes.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[])),
        "multi" => {
            if bytes.is_empty() {
                Json::Arr(vec![])
            } else {
                Json::Arr(bytes.split(|&b| b == record::VALUE_MARK).map(&mut one).collect())
            }
        }
        _ => {
            if bytes.is_empty() {
                Json::Arr(vec![])
            } else {
                Json::Arr(bytes.split(|&b| b == record::VALUE_MARK).map(|v| Json::Arr(v.split(|&b| b == record::SUBVALUE_MARK).map(&mut one).collect())).collect())
            }
        }
    };
    let invalid = if bad.is_empty() {
        None
    } else if shape == "single" {
        bad.into_iter().next()
    } else {
        Some(Json::Arr(bad))
    };
    (value, invalid)
}

fn shape_json(shape: &str, bytes: &[u8]) -> Json {
    match shape {
        "single" => Json::Str(s(bytes.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[]))),
        "multi" => {
            if bytes.is_empty() {
                Json::Arr(vec![])
            } else {
                Json::Arr(bytes.split(|&b| b == record::VALUE_MARK).map(|v| Json::Str(s(v))).collect())
            }
        }
        _ => {
            if bytes.is_empty() {
                Json::Arr(vec![])
            } else {
                Json::Arr(bytes.split(|&b| b == record::VALUE_MARK).map(|v| Json::Arr(v.split(|&b| b == record::SUBVALUE_MARK).map(|x| Json::Str(s(x))).collect())).collect())
            }
        }
    }
}

pub(crate) fn scalar_text(j: &Json) -> Result<String, String> {
    let t = match j {
        Json::Str(x) => x.clone(),
        Json::Num(n) => n.clone(),
        Json::Bool(b) => (if *b { "1" } else { "0" }).to_string(),
        Json::Null => String::new(),
        _ => return Err("A value must be a text, a number or true or false. Send one of those.".into()),
    };
    if t.bytes().any(|b| matches!(b, record::FIELD_MARK | record::VALUE_MARK | record::SUBVALUE_MARK) || b == 0) {
        return Err("A value holds a character that cannot be stored. Remove it.".into());
    }
    Ok(t)
}

/// The stored bytes of a field from its JSON, and every value in it checked against the type.
fn json_bytes(f: &FFld, ty: &FieldType, j: &Json) -> Result<Vec<u8>, String> {
    let check = |v: &str| -> Result<(), String> {
        // a date, time or datetime may come in ISO 8601: it is stored as digits
        if matches!(ty.validity(v), catalog::Validity::Invalid) && catalog::value::input_form(ty, v).is_none() {
            return Err(format!("The value {:?} is not a valid {} for the field {}. Send a value of that type.", v, f.ty, f.name));
        }
        Ok(())
    };
    match f.shape.as_str() {
        "single" => {
            let t = scalar_text(j)?;
            check(&t)?;
            Ok(t.into_bytes())
        }
        "multi" => {
            let Json::Arr(a) = j else { return Err(format!("The field {} holds several values. Send a list.", f.name)) };
            let mut parts = Vec::new();
            for x in a {
                let t = scalar_text(x)?;
                check(&t)?;
                parts.push(t);
            }
            Ok(parts.join(&(record::VALUE_MARK as char).to_string()).into_bytes())
        }
        _ => {
            let Json::Arr(a) = j else { return Err(format!("The field {} holds values of subvalues. Send a list of lists.", f.name)) };
            let mut vals = Vec::new();
            for x in a {
                let Json::Arr(sv) = x else { return Err(format!("The field {} holds values of subvalues. Send a list of lists.", f.name)) };
                let mut subs = Vec::new();
                for y in sv {
                    let t = scalar_text(y)?;
                    check(&t)?;
                    subs.push(t);
                }
                vals.push(subs.join(&(record::SUBVALUE_MARK as char).to_string()));
            }
            Ok(vals.join(&(record::VALUE_MARK as char).to_string()).into_bytes())
        }
    }
}

fn type_of(f: &FFld, st: &State, file: &str) -> Option<(FieldType, u32, Shape)> {
    // only fields of the form's own file are ever written
    let fd = st.files.get(file)?.def.as_ref()?.field_by_id(f.id)?;
    Some((fd.ty.clone(), fd.pos, fd.shape))
}

struct RecEnv<'a> {
    singles: &'a BTreeMap<String, String>,
    types: &'a BTreeMap<String, RType>,
}

impl RuleEnv for RecEnv<'_> {
    fn value(&self, field: &str) -> String {
        self.singles.get(field).cloned().unwrap_or_default()
    }
    fn rtype(&self, field: &str) -> RType {
        self.types.get(field).copied().unwrap_or(RType { fam: rules::Fam::Text, iso: None, multi: false })
    }
    /// A list field's values are held joined by the value mark (see `view_of`).
    fn values(&self, field: &str) -> Vec<String> {
        let v = self.value(field);
        if v.is_empty() {
            Vec::new()
        } else if self.rtype(field).multi {
            v.split(record::VALUE_MARK as char).map(str::to_string).collect()
        } else {
            vec![v]
        }
    }
}

fn rtypes(ff: &FF) -> BTreeMap<String, RType> {
    ff.fields.iter().filter_map(|f| RType::parse(&f.ty).map(|t| (f.key.clone(), RType { multi: f.shape == "multi", ..t }))).collect()
}

fn base_state(f: &FFld) -> FieldState {
    FieldState { shown: !f.hidden, required: false, readonly: f.readonly || !f.writable || !f.path.is_empty() }
}

fn states(ff: &FF, singles: &BTreeMap<String, String>) -> BTreeMap<String, FieldState> {
    let types = rtypes(ff);
    let env = RecEnv { singles, types: &types };
    ff.fields.iter().map(|f| (f.key.clone(), rules::state_of(&ff.rules, &env, &f.key, base_state(f)))).collect()
}

/// What the form shows of one stored record.
pub(crate) struct View {
    pub(crate) fields: Vec<(String, Json)>,
    pub(crate) masked: Vec<String>,
    /// The original text of each stored value that does not fit its type (the shown value is null).
    pub(crate) invalid: Vec<(String, Json)>,
    pub(crate) etag: String,
    /// Computed fields of the form left out of this person's answer: their formula reads a file the person may not read.
    pub(crate) left_out: Vec<String>,
}

pub(crate) fn view_of(a: &AppCtx, ff: &FF, info: &FileInfo, id: &[u8], stored: &[u8]) -> ApiResult<View> {
    let (dbh, p, st) = (&a.dbh, &a.p, &a.st);
    // a form shows a date, time or datetime in ISO 8601 (its input takes it back: `prepare` stores digits)
    let (data, masked_pos, _) = dbh.present_view(p, info, id, stored, &dbh.temporal(info), false);
    let cols = split_fields(&data);
    let mut singles = BTreeMap::new();
    let mut vals: Vec<(String, Json)> = Vec::new();
    let mut masked = Vec::new();
    let mut invalid: Vec<(String, Json)> = Vec::new();
    let mut left_out: Vec<String> = Vec::new();
    for f in &ff.fields {
        if f.path.is_empty() {
            let Some(fd) = st.files.get(&ff.file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(f.id)) else { continue };
            // a computed field whose formula reads a file this person may not read is not theirs to see: it is left out of THEIR answer
            // (the rest of the record is theirs), and the answer says so
            if fd.computed.is_some() && catalog::computed::first_unreadable(st, &ff.file, fd, &|n| may(a.door(), p, Right::Read, &dbh.name, n)).is_some() {
                left_out.push(f.key.clone());
                continue;
            }
            let bytes: &[u8] = if fd.pos == 0 { &[] } else { cols.get(fd.pos as usize - 1).map_or(&[][..], |v| v.as_slice()) };
            let is_masked = masked_pos.contains(&fd.pos);
            let computed_text;
            let j = if fd.is_virtual() {
                // a virtual formula is worked out when the record is read, with the rights checked above
                match catalog::computed::compute_answer(st, &ff.file, fd, id, &data, std::time::Duration::from_secs(5), 0) {
                    Ok(a) if !a.invalid => {
                        computed_text = a.text;
                        shape_typed(&f.shape, computed_text.as_bytes(), &fd.ty).0
                    }
                    _ => Json::Null,
                }
            } else if fd.pos == 0 {
                Json::Null
            } else if is_masked {
                // the mask is shown as it is, never read as a value of the type
                shape_json(&f.shape, bytes)
            } else {
                let (j, bad) = shape_typed(&f.shape, bytes, &fd.ty);
                if let Some(b) = bad {
                    invalid.push((f.key.clone(), b));
                }
                j
            };
            if is_masked {
                masked.push(f.key.clone());
            }
            if f.shape == "single" {
                singles.insert(f.key.clone(), s(bytes.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[])));
            } else if f.shape == "multi" && !is_masked {
                // a list field: all its values, joined by the value mark, for a rule that says ANY, EVERY or NO
                singles.insert(f.key.clone(), s(bytes));
            }
            vals.push((f.key.clone(), j));
        } else if let Some(j) = path_value(a, ff, f, &cols) {
            // a rule may read a ref followed with the dot (`holder.region`): its value is what the form shows of it
            if let Json::Str(v) | Json::Num(v) = &j {
                singles.insert(f.key.clone(), v.clone());
            }
            vals.push((f.key.clone(), j));
        }
    }
    let state = states(ff, &singles);
    vals.retain(|(k, _)| state.get(k).is_none_or(|s| s.shown));
    invalid.retain(|(k, _)| vals.iter().any(|(v, _)| v == k));
    // what the form shows, with the originals of the values that do not fit: a change of either changes the ETag
    let shown = format!("{}\0{}", Json::Obj(vals.clone()).to_text(), Json::Obj(invalid.clone()).to_text());
    let etag = keyed_etag(&app_key(dbh)?, &dbh.name, &ff.name, id, &shown);
    Ok(View { fields: vals, masked, invalid, etag, left_out })
}

/// The value of a field reached through refs; None when the caller may not read a target.
pub(crate) fn path_value(a: &AppCtx, ff: &FF, f: &FFld, cols: &[Vec<u8>]) -> Option<Json> {
    let (dbh, p, st) = (&a.dbh, &a.p, &a.st);
    let mut cur_file = ff.file.clone();
    let mut cur_cols: Vec<Vec<u8>> = cols.to_vec();
    let mut cur_def = st.files.get(&cur_file)?.def.as_ref()?;
    for (_, hid, _) in &f.path {
        let hop = cur_def.field_by_id(*hid)?;
        let rs = hop.refspec.as_ref()?;
        if !rs.key.is_empty() {
            return Some(Json::Null);
        }
        let target = st.files.get(&rs.file)?;
        if !may(a.door(), p, Right::Read, &dbh.name, &target.row.name) {
            return None;
        }
        let raw = cur_cols.get(hop.pos as usize - 1).map_or(&[][..], |v| v.as_slice());
        let tid = raw.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[]).to_vec();
        let stored = dbh.db.store().get(target.row.ks, &tid).ok().flatten();
        let Some(stored) = stored else { return Some(Json::Null) };
        let tinfo = FileInfo::of(&target.row);
        let (data, _, _) = dbh.present_view(p, &tinfo, &tid, &stored, &dbh.temporal(&tinfo), false);
        cur_cols = split_fields(&data);
        cur_file = target.row.name.clone();
        cur_def = target.def.as_ref()?;
    }
    let fd = cur_def.field_by_id(f.id)?;
    let _ = cur_file;
    let bytes = cur_cols.get(fd.pos as usize - 1).map_or(&[][..], |v| v.as_slice());
    // a value reached through refs is shown by its own type; one that does not fit shows as its text
    let (j, bad) = shape_typed(&f.shape, bytes, &fd.ty);
    Some(if bad.is_some() { shape_json(&f.shape, bytes) } else { j })
}

/// The record of CONTRACT section 4: `{"id", "etag", "fields", "masked", "invalid"}` (the last two always present).
pub(crate) fn record_view_json(id: &[u8], v: &View) -> Json {
    let mut items = vec![
        ("id", Json::Str(s(id))),
        ("etag", jx::s(&v.etag)),
        ("fields", Json::Obj(v.fields.clone())),
        ("masked", Json::Arr(v.masked.iter().map(|k| jx::s(k)).collect())),
        ("invalid", Json::Obj(v.invalid.clone())),
    ];
    // (only when there is something to say: the shape is the one shape otherwise)
    if !v.left_out.is_empty() {
        items.push(("left_out", Json::Arr(v.left_out.iter().map(|k| jx::s(k)).collect())));
    }
    jx::obj(items)
}

// ---- audit --------------------------------------------------------------------------------------

/// The person behind an audit actor: the actor is `name`, `name (elevated)` or `token id (name)`,
/// and a record's page names the person, never a token.
fn person_of(actor: &str) -> String {
    let inner = if actor.starts_with("token ") { actor.rfind('(').map(|i| actor[i + 1..].trim_end_matches(')')) } else { None };
    inner.unwrap_or_else(|| actor.strip_suffix(" (elevated)").unwrap_or(actor)).to_string()
}

/// When and by whom a record was last written, from the database's audit journal (the newest
/// successful write entry of the record), looking back over at most the last 50,000 entries: an
/// older write is not found, and the answer is then "unknown" (null) rather than a slow read.
fn saved_meta(a: &AppCtx, info: &FileInfo, id: &[u8]) -> Option<(u64, String)> {
    const SCAN_MAX: u64 = 50_000;
    let journal = &a.dbh.db.journals().audit;
    // an entry made before the move to format 2 names its file by the number it had in format 1
    let moved = a.dbh.db.move_record();
    let mut end = journal.count();
    let floor = end.saturating_sub(SCAN_MAX);
    while end > floor {
        let start = end.saturating_sub(500).max(floor);
        let rows = journal.entries_versioned(start, (end - start) as usize).ok()?;
        for (_, ver, e) in rows.iter().rev() {
            let this_file = if *ver < 2 { moved.as_ref().and_then(|m| m.file_by_v1_ks(e.file)).is_some_and(|f| f.id == info.id) } else { e.file == info.ks };
            if this_file && e.record_id == id && e.action == Action::Write && e.outcome == Outcome::Success {
                return Some((e.time_ms, person_of(&e.actor)));
            }
        }
        end = start;
    }
    None
}

/// Adds `saved_at` (ISO 8601 UTC) and `saved_by` (the person) to a record's answer; null when the
/// journal no longer shows the write.
fn add_saved(a: &AppCtx, info: &FileInfo, id: &[u8], body: &mut Json) {
    let meta = saved_meta(a, info, id);
    if let Json::Obj(m) = body {
        m.push(("saved_at".into(), meta.as_ref().map_or(Json::Null, |(t, _)| jx::s(&http::timefmt::iso8601(*t)))));
        m.push(("saved_by".into(), meta.as_ref().map_or(Json::Null, |(_, who)| jx::s(who))));
    }
}

pub(crate) fn audit_app(ctx: &Ctx, a: &AppCtx, info: &FileInfo, id: &[u8], action: Action, form: &str, what: &str) -> ApiResult<()> {
    let e = Entry {
        time_ms: audit::now_ms(),
        session: 0,
        actor: a.p.actor(),
        client: ctx.client.clone(),
        database: a.dbh.name.clone(),
        file: info.ks,
        record_id: id.to_vec(),
        fields: Vec::new(),
        // an access entry: the record's own write is audited by the transaction layer; this one
        // names the app and the form (and is not a record event for the event stream)
        action: {
            let _ = action;
            Action::Read
        },
        outcome: Outcome::Success,
        before: None,
        after: Some(format!("app {} form {} {}", a.app, form, what).into_bytes()),
    };
    a.dbh.audit_append(&[e]).map_err(|e| ApiError::internal(format!("audit journal: {}", e)))
}

// ---- queries over a form (the row scope, filters, sorts) -----------------------------------------

pub(crate) fn today(st: &State) -> String {
    let now = catalog::value::now_secs();
    catalog::value::iso_date((now + st.tz.offset_at(now) as i64).div_euclid(86_400))
}

pub(crate) fn session_params(a: &AppCtx) -> Params {
    let mut m = Params::new();
    m.insert("me".into(), Json::Str(a.p.user().to_string()));
    m.insert("today".into(), Json::Str(today(&a.st)));
    m
}

/// The row scope of a form as a condition of the query tree.
pub(crate) fn scope_cond(ff: &FF) -> ApiResult<Option<Json>> {
    let Some(w) = &ff.where_ else { return Ok(None) };
    match w {
        Json::Str(t) => {
            let q = query::parse::parse_condition(&ff.file, &t).map_err(query_error)?;
            Ok(q.to_json().get("where").cloned().filter(|c| *c != Json::Null))
        }
        other => Ok(Some(other.clone())),
    }
}

pub(crate) fn path_expr(f: &FFld) -> Json {
    let mut names: Vec<&str> = f.path.iter().map(|h| h.2.as_str()).collect();
    // a group's column is written with its group: lines.qty
    if let (Some(g), true) = (&f.group, f.path.is_empty()) {
        names.push(g);
    }
    names.push(&f.name);
    jx::obj(vec![("path", jx::arr_s(names))])
}

pub(crate) fn test_cond(expr: Json, op: &str, param: &str) -> Json {
    jx::obj(vec![("test", jx::obj(vec![("expr", expr), ("op", jx::s(op)), ("value", jx::obj(vec![("param", jx::s(param))]))]))])
}

pub(crate) fn run_ids(a: &AppCtx, ctx: &Ctx, tree: &Json, params: &Params) -> ApiResult<Vec<Vec<u8>>> {
    let host = ApiHost { dbh: &a.dbh, p: &a.p, client: ctx.client.clone(), door: a.door() };
    let snap = a.dbh.db.store().snapshot()?;
    let out = a.dbh.engine.run(&snap.as_ref(), &a.st, &host, a.p.user(), Input::Tree(tree), params, &mut RunCtx::default()).map_err(query_error)?;
    Ok(out.result.rows.iter().filter_map(|r| r.first()).filter_map(|c| if let query::Cell::Text(t) = c { Some(t.clone().into_bytes()) } else { None }).collect())
}

pub(crate) fn base_tree(ff: &FF, ids: Option<&[Vec<u8>]>, cond: Option<Json>) -> Json {
    let mut items: Vec<(&str, Json)> = vec![("verb", jx::s("list")), ("file", jx::s(&ff.file)), ("columns", Json::Arr(vec![jx::obj(vec![("expr", jx::obj(vec![("id", jx::b(true))]))])]))];
    if let Some(ids) = ids {
        items.push(("ids", Json::Arr(ids.iter().map(|i| Json::Str(s(i))).collect())));
    }
    if let Some(c) = cond {
        items.push(("where", c));
    }
    jx::obj(items)
}

/// Which of `ids` are inside the form's row scope (and exist).
pub(crate) fn in_scope(a: &AppCtx, ctx: &Ctx, ff: &FF, ids: &[Vec<u8>]) -> ApiResult<BTreeSet<Vec<u8>>> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let cond = scope_cond(ff)?;
    if cond.is_none() {
        return Ok(ids.iter().filter(|i| a.dbh.db.store().get(a.dbh.file(&ff.file).ok().flatten().map_or(0, |f| f.ks), i).ok().flatten().is_some()).cloned().collect());
    }
    Ok(run_ids(a, ctx, &base_tree(ff, Some(ids), cond), &session_params(a))?.into_iter().collect())
}

// ---- routes: the apps and a form's records ---------------------------------------------------------

pub fn list_apps(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let req = paging::page_req(ctx)?;
    // apps switched off: nothing is published to anyone, so the list is empty (opening one is the closed gate)
    match decide(&ctx.subject()?, Privilege::AppOpen, &Object::db(&dbh.name), &Facts::new(ctx.api)) {
        Ok(()) => {}
        Err(d) if d.gate == Some("apps_enabled") => return Ok(paging::respond(ctx, Vec::new(), None)),
        Err(d) => return Err(d.into()),
    }
    let st = dbh.catalog_state()?;
    let l = dbh.programs.current(&dbh.db, st.version).map_err(ApiError::internal)?;
    let mut out = Vec::new();
    for f in l.files.iter().filter(|f| f.kind == "app") {
        let Some(aud) = audience_of(&dbh, &f.name)? else { continue };
        if !in_audience(ctx.door(), &aud, &p, &dbh.name) {
            continue;
        }
        let title = json::parse(&f.text).ok().and_then(|j| j.str("title").map(str::to_string)).unwrap_or_default();
        out.push(jx::obj(vec![("name", jx::s(&f.name)), ("title", jx::s(&title))]));
    }
    let (items, next) = paging::slice(&req, out)?;
    Ok(paging::respond(ctx, items, next))
}

/// The stable id of a field of a form, as a string that is unique within the form: the catalog's
/// field id for a field of the form's own file (`"12"`), and for a field reached through refs the
/// ids of the refs followed and then the target's own (`"7.12"`; the target's id alone could equal
/// an own field's).  Sections and groups name fields by this id, never by position.
fn field_id(f: &FFld) -> String {
    let mut parts: Vec<String> = f.path.iter().map(|h| h.1.to_string()).collect();
    parts.push(f.id.to_string());
    parts.join(".")
}

/// Whether the server takes a write of this field from this caller, whatever the record holds:
/// the same conditions `write_core` refuses on (hidden, masked, read only, reached through a ref,
/// a form that creates and updates nothing, a file the caller may not write).  A rule that makes a
/// field read only for some values is not static, so it is not part of this.
fn field_writable(a: &AppCtx, ff: &FF, f: &FFld) -> bool {
    f.writable && f.path.is_empty() && !f.masked && !f.hidden && !f.readonly && (ff.allows("create") || ff.allows("update")) && may(a.door(), &a.p, Right::Update, &a.dbh.name, &ff.file)
}

/// Whether the caller may read the target of every ref a field is reached through (a hop is
/// `(file holding the ref, ref field id, name)`: the file READ is the ref's target).  A field
/// whose hops cannot be resolved any more in the live catalog is not readable.
fn path_readable(a: &AppCtx, f: &FFld) -> bool {
    f.path.iter().all(|(file, hid, _)| {
        let target = a.st.files.get(file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(*hid)).and_then(|fd| fd.refspec.as_ref()).map(|rs| rs.file.clone());
        target.is_some_and(|t| may(a.door(), &a.p, Right::Read, &a.dbh.name, &t))
    })
}

/// A frozen form as an app's answer describes it (`resolved`) to this caller, for a form that need not be deployed: what the form
/// designer's preview draws from a check (`resolve: true`).  The caller's own rights decide what is left out, as in an app.
pub(crate) fn describe_frozen(dbh: &Arc<DbHandle>, p: &Principal, st: &Arc<State>, frozen: &Json) -> Option<Json> {
    let ff = ff_of_json(frozen)?;
    let loaded = dbh.programs.current(&dbh.db, st.version).ok()?;
    let a = AppCtx { dbh: dbh.clone(), p: p.clone(), st: st.clone(), loaded, app: String::new(), app_json: Json::Null };
    Some(form_description(&a, &ff))
}

/// The money of a field of a form (names table M10, M11): the catalog's fixed currency, and the key of the form's own field that holds
/// the currency of each record - only when the form carries it (a field the form leaves out, or reaches through a ref, is not one the
/// person reads here, so the amount shows plain).  A field reached through refs takes the target field's fixed currency only.
fn money_meta(a: &AppCtx, ff: &FF, f: &FFld) -> (Option<String>, Option<Option<String>>) {
    let file = match f.path.last() {
        None => Some(ff.file.clone()),
        Some((file, hid, _)) => a.st.files.get(file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(*hid)).and_then(|fd| fd.refspec.as_ref()).map(|r| r.file.clone()),
    };
    let Some(def) = file.and_then(|n| a.st.files.get(&n)).and_then(|m| m.def.as_ref()) else { return (None, None) };
    let Some(fd) = def.field_by_id(f.id) else { return (None, None) };
    // Some(None): the catalog gives the field a currency field the form does not carry (the amount shows as a plain number, with
    // the field's places)
    let key = if f.path.is_empty() && fd.currency_field.is_some() {
        Some(fd.currency_field.as_deref().and_then(|n| def.field(n)).and_then(|cf| ff.fields.iter().find(|g| g.path.is_empty() && g.id == cf.id)).map(|g| g.key.clone()))
    } else {
        None
    };
    (fd.currency.clone(), key)
}

fn form_description(a: &AppCtx, ff: &FF) -> Json {
    let raw_fields: &[Json] = ff.raw.arr("fields").map(|v| v.as_slice()).unwrap_or(&[]);
    // the frozen form's own position of each field: its sections count in these positions, which
    // shift as soon as a field the caller may not read is left out, so the answer names ids
    let shown: Vec<(usize, &FFld)> = ff.fields.iter().enumerate().filter(|(_, f)| f.path.is_empty() || path_readable(a, f)).collect();
    let fields: Vec<Json> = shown
        .iter()
        .map(|(i, f)| {
            let raw = raw_fields.get(*i).cloned().unwrap_or(Json::Null);
            let allowed = raw.arr("allowed").cloned().unwrap_or_default();
            let (currency, currency_field) = money_meta(a, ff, f);
            let mut items = vec![
                ("id", jx::s(&field_id(f))),
                ("key", jx::s(&f.key)),
                ("name", jx::s(&f.name)),
                ("label", jx::s(raw.str("label").unwrap_or(&f.name))),
                ("type", jx::s(&f.ty)),
                ("shape", jx::s(&f.shape)),
                ("widget", jx::s(raw.str("widget").unwrap_or("text"))),
                ("help", raw.get("help").cloned().unwrap_or(Json::Null)),
                ("hidden", jx::b(f.hidden)),
                ("readonly", jx::b(f.readonly || !f.writable || !f.path.is_empty())),
                ("writable", jx::b(field_writable(a, ff, f))),
                ("required", jx::b(raw.boolean("required").unwrap_or(false) && f.path.is_empty())),
                ("allowed", Json::Arr(allowed)),
                ("masked", jx::b(f.masked)),
                ("group", f.group.as_deref().map_or(Json::Null, jx::s)),
                ("path", Json::Arr(f.path.iter().map(|h| jx::s(&h.2)).collect())),
            ];
            // how a person sees the field's values (names table M10, S1): the catalog's code, or the KEY of the form's field that holds
            // the currency - given only when the form carries that field, so a form that narrows it away shows the plain number (section 9)
            if let Some(c) = currency {
                items.push(("currency", jx::s(&c)));
            }
            if let Some(k) = currency_field {
                items.push(("currency_field", k.as_deref().map_or(Json::Null, jx::s)));
            }
            jx::obj(items)
        })
        .collect();
    let id_at = |pos: usize| shown.iter().find(|(i, _)| *i == pos).map(|(_, f)| field_id(f));
    let sections: Vec<Json> = ff
        .raw
        .arr("sections")
        .map(|v| v.as_slice())
        .unwrap_or(&[])
        .iter()
        .map(|s| {
            let ids: Vec<Json> = s.arr("fields").map(|v| v.as_slice()).unwrap_or(&[]).iter().filter_map(|x| if let Json::Num(n) = x { n.parse::<usize>().ok().and_then(id_at).map(|id| jx::s(&id)) } else { None }).collect();
            jx::obj(vec![("title", s.get("title").cloned().unwrap_or(Json::Null)), ("fields", Json::Arr(ids))])
        })
        .collect();
    let groups: Vec<Json> = ff
        .groups
        .iter()
        .map(|(name, members)| {
            let ids: Vec<Json> = members.iter().filter_map(|m| shown.iter().find(|(_, f)| f.path.is_empty() && f.id == *m)).map(|(_, f)| jx::s(&field_id(f))).collect();
            jx::obj(vec![("name", jx::s(name)), ("members", Json::Arr(ids))])
        })
        .collect();
    let caps = |what: &str, right: Right| ff.allows(what) && may(a.door(), &a.p, right, &a.dbh.name, &ff.file);
    let mut out = vec![
        ("name", jx::s(&ff.name)),
        ("title", ff.raw.get("title").cloned().unwrap_or(Json::Null)),
        ("capabilities", jx::obj(vec![("read", jx::b(true)), ("create", jx::b(caps("create", Right::Create))), ("update", jx::b(caps("update", Right::Update))), ("delete", jx::b(caps("delete", Right::Delete)))])),
        ("fields", Json::Arr(fields)),
        ("sections", Json::Arr(sections)),
        ("groups", Json::Arr(groups)),
        ("defaults", ff.raw.get("defaults").cloned().unwrap_or(Json::Obj(vec![]))),
        ("rules", ff.raw.get("rules").cloned().unwrap_or(Json::Arr(vec![]))),
        ("list", ff.raw.get("list").cloned().unwrap_or(Json::Null)),
        ("handlers", jx::obj(vec![("load", jx::b(ff.load.is_some())), ("save", jx::b(ff.save.is_some()))])),
    ];
    // a form written with `controls` (W2a) carries them too, in depth-first order; a form written before has no such member at all
    if let Some(cs) = ff.raw.arr("controls") {
        out.push(("controls", Json::Arr(controls_description(cs, &id_at))));
    }
    jx::obj(out)
}

/// The controls of a frozen form as the app's answer gives them: each bound field, ref or group by the stable field ids of the answer's
/// `fields` (`{"field": "2"}`, `{"ref": "1.1"}`, `{"group": "LINES", "fields": ["6", "7"]}`).  A control whose fields the caller may not
/// read is left out; containers, texts and buttons always stay.
fn controls_description(raw: &[Json], id_at: &dyn Fn(usize) -> Option<String>) -> Vec<Json> {
    let pos = |j: &Json| if let Json::Num(n) = j { n.parse::<usize>().ok() } else { None };
    let mut out = Vec::new();
    for c in raw {
        let Json::Obj(members) = c else { continue };
        let mut m: Vec<(String, Json)> = Vec::new();
        let mut keep = true;
        for (k, v) in members {
            if k != "bind" {
                m.push((k.clone(), v.clone()));
                continue;
            }
            if let Some(Json::Num(_)) = v.get("field") {
                match v.get("field").and_then(pos).and_then(id_at) {
                    Some(id) => m.push((k.clone(), jx::obj(vec![("field", jx::s(&id))]))),
                    None => keep = false,
                }
            } else if let Some(j) = v.get("ref") {
                match pos(j).and_then(id_at) {
                    Some(id) => m.push((k.clone(), jx::obj(vec![("ref", jx::s(&id))]))),
                    None => keep = false,
                }
            } else if v.get("group").is_some() {
                let ids: Vec<Json> = v.arr("fields").map(|a| a.iter().filter_map(|x| pos(x).and_then(id_at)).map(|id| jx::s(&id)).collect()).unwrap_or_default();
                if ids.is_empty() {
                    keep = false;
                } else {
                    m.push((k.clone(), jx::obj(vec![("group", v.get("group").cloned().unwrap_or(Json::Null)), ("fields", Json::Arr(ids))])));
                }
            }
        }
        if keep {
            out.push(Json::Obj(m));
        }
    }
    out
}

pub fn get_app(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let mut menu = Vec::new();
    for e in a.app_json.arr("menu").map(|v| v.as_slice()).unwrap_or(&[]) {
        let label = e.str("label").unwrap_or("");
        if let Some(form) = e.str("form") {
            if let Ok((ff, _)) = open_form(&a, form) {
                menu.push(jx::obj(vec![("label", jx::s(label)), ("form", jx::s(form)), ("resolved", form_description(&a, &ff))]));
            }
        } else if let Some(r) = e.str("report") {
            // a report of the app's menu: its title and the parameters it asks for (run it at .../reports/{name}/run)
            let rj = a.loaded.file("report", r).and_then(|f| json::parse(&f.text).ok());
            let params = a.loaded.file("report", r).and_then(|f| json::parse(&f.text).ok()).and_then(|j| report::model::Report::from_json(&j).ok()).map(|rep| {
                let saved = match &rep.data {
                    report::model::Data::Query(q) => a.loaded.file("query", q).and_then(|f| json::parse(&f.text).ok()).map(|j| report::model::SavedQuery::from_json(&j)),
                    report::model::Data::Tree(_) => None,
                };
                Json::Arr(
                    report::params::declared(&rep, saved.as_ref())
                        .iter()
                        .map(|d| jx::obj(vec![("name", jx::s(&d.name)), ("type", jx::s(&d.ty)), ("label", d.label.as_deref().map_or(Json::Null, jx::s)), ("required", Json::Bool(d.required)), ("default", d.default.clone().unwrap_or(Json::Null))]))
                        .collect(),
                )
            });
            menu.push(jx::obj(vec![
                ("label", jx::s(label)),
                ("report", jx::s(r)),
                ("scope_form", e.str("scope_form").map_or(Json::Null, jx::s)),
                ("title", rj.as_ref().and_then(|j| j.get("title").cloned()).unwrap_or(Json::Null)),
                ("params", params.unwrap_or(Json::Arr(vec![]))),
            ]));
        } else if let Some(d) = e.str("dashboard") {
            // a dashboard of the app's menu: its definition; each tile's saved query is run at .../queries/{query}/run, as the person
            if let Some(dj) = menu_dashboard(&a, d) {
                menu.push(jx::obj(vec![
                    ("label", jx::s(label)),
                    ("dashboard", jx::s(d)),
                    ("title", dj.get("title").cloned().unwrap_or(Json::Null)),
                    ("params", dj.get("params").cloned().unwrap_or(Json::Arr(vec![]))),
                    ("tiles", dj.get("tiles").cloned().unwrap_or(Json::Arr(vec![]))),
                    ("refresh_seconds", dj.get("refresh_seconds").cloned().unwrap_or(Json::Null)),
                ]));
            }
        } else if let Some(q) = e.str("query") {
            let qj = a.loaded.file("query", q).and_then(|f| json::parse(&f.text).ok());
            menu.push(jx::obj(vec![
                ("label", jx::s(label)),
                ("query", jx::s(q)),
                ("title", qj.as_ref().and_then(|j| j.get("title").cloned()).unwrap_or(Json::Null)),
                ("params", qj.as_ref().and_then(|j| j.get("params").cloned()).unwrap_or(Json::Arr(vec![]))),
            ]));
        }
    }
    Ok(Response::new(200).json(jx::obj(vec![("name", jx::s(&a.app)), ("title", a.app_json.get("title").cloned().unwrap_or(Json::Null)), ("version", jx::n(a.loaded.version)), ("menu", Json::Arr(menu))]).to_text()))
}

pub(crate) fn field_not_on_form(what: &str, key: &str) -> ApiError {
    ApiError::new(400, "form.field_not_on_form", format!("{} names {:?}, which is not a visible, unmasked field of this form. Use a field the form shows.", capital(what), key)).with("field", jx::s(key))
}

/// The first letter of a phrase in capitals.
fn capital(t: &str) -> String {
    let mut c = t.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// A field a search, sort or filter may touch: on the form, not hidden, not masked.
pub(crate) fn searchable<'a>(a: &AppCtx, ff: &'a FF, key: &str, what: &str) -> ApiResult<&'a FFld> {
    let f = ff.field(key).ok_or_else(|| field_not_on_form(what, key))?;
    let denied = !f.path.is_empty() && !may(a.door(), &a.p, Right::Read, &a.dbh.name, &f.path[0].0);
    if f.hidden || f.masked || denied {
        return Err(field_not_on_form(what, key));
    }
    Ok(f)
}

pub(crate) fn like_escape(q: &str) -> String {
    q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

pub fn list_records(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    // the old members of a page are gone: refuse them naming the new ones
    for (old, new) in [("limit", "page_size"), ("after", "cursor"), ("offset", "cursor")] {
        if ctx.req.query_param(old).is_some() {
            return Err(ApiError::bad(format!("The {} member is not used any more. Page with page_size and cursor: send {} and the next value of the previous answer.", old, new)));
        }
    }
    let page = paging::page_req(ctx)?;
    let limit = page.size;
    let mut params = session_params(&a);
    let mut conds: Vec<Json> = Vec::new();
    if let Some(c) = scope_cond(&ff)? {
        conds.push(c);
    }
    // filter.<field>=value: an equality on a visible, unmasked form field
    let mut n = 0;
    for (k, v) in ctx.req.query_params() {
        if let Some(key) = k.strip_prefix("filter.") {
            let f = searchable(&a, &ff, key, "the filter")?;
            n += 1;
            let pname = format!("f{}", n);
            params.insert(pname.clone(), Json::Str(v));
            conds.push(test_cond(path_expr(f), "=", &pname));
        } else if !matches!(k.as_str(), "q" | "sort" | "page_size" | "cursor" | "version") {
            return Err(field_not_on_form("the parameter", &k));
        }
    }
    if let Some(q) = ctx.req.query_param("q").filter(|q| !q.is_empty()) {
        let mut any = Vec::new();
        for f in ff.fields.iter().filter(|f| f.ty == "text" && f.shape == "single" && !f.hidden && !f.masked && f.path.is_empty()) {
            any.push(test_cond(path_expr(f), "like", "q"));
        }
        if any.is_empty() {
            any.push(test_cond(jx::obj(vec![("id", jx::b(true))]), "like", "q"));
        }
        params.insert("q".into(), Json::Str(format!("%{}%", like_escape(&q))));
        conds.push(jx::obj(vec![("or", Json::Arr(any))]));
    }
    let mut tree = base_tree(&ff, None, if conds.is_empty() { None } else { Some(jx::obj(vec![("and", Json::Arr(conds.clone()))])) });
    let sort = ctx.req.query_param("sort").filter(|v| !v.is_empty());
    let mut sorted = false;
    if let Some(sv) = &sort {
        let mut keys = Vec::new();
        for part in sv.split(',') {
            let (desc, key) = match part.strip_prefix('-') {
                Some(k) => (true, k),
                None => (false, part),
            };
            let f = searchable(&a, &ff, key, "the sort")?;
            keys.push(jx::obj(vec![("expr", path_expr(f)), ("desc", jx::b(desc))]));
        }
        sorted = true;
        if let Json::Obj(m) = &mut tree {
            m.push(("sort".into(), Json::Arr(keys)));
        }
    }
    // The cursor: unsorted lists page by key (`k:ID`, the ids after ID), sorted lists by offset (`o:N`).
    let mut offset = 0usize;
    if let Some(c) = &page.cursor {
        if sorted {
            offset = page.offset()?;
        } else if let Some(after) = c.strip_prefix("k:") {
            params.insert("after".into(), Json::Str(after.to_string()));
            conds.push(test_cond(jx::obj(vec![("id", jx::b(true))]), ">", "after"));
            if let Json::Obj(m) = &mut tree {
                m.retain(|(k, _)| k != "where");
                m.push(("where".into(), jx::obj(vec![("and", Json::Arr(conds))])));
            }
        } else {
            return Err(ApiError::bad("The cursor does not belong to this list. Use the next value of the previous answer exactly as it was given, with the same sort."));
        }
    }
    if let Json::Obj(m) = &mut tree {
        m.push(("limit".into(), jx::n((offset + limit + 1) as u64)));
    }
    let ids = run_ids(&a, ctx, &tree, &params)?;
    let shown: Vec<&Vec<u8>> = ids.iter().skip(offset).take(limit).collect();
    let more = ids.len() > offset + limit;
    let mut out = Vec::new();
    for id in &shown {
        if let Some(stored) = a.dbh.db.store().get(info.ks, id)? {
            out.push(record_view_json(id, &view_of(&a, &ff, &info, id, &stored)?));
        }
    }
    audit_app(ctx, &a, &info, format!("list {}", out.len()).as_bytes(), Action::Read, &ff.name, &format!("list of {} records", out.len()))?;
    let next = if !more {
        None
    } else if sorted {
        Some(format!("o:{}", offset + limit))
    } else {
        Some(format!("k:{}", shown.last().map(|i| s(i)).unwrap_or_default()))
    };
    Ok(paging::respond(ctx, out, next))
}

fn no_record() -> ApiError {
    ApiError::new(404, "record.not_found", "There is no such record in this form. Check the id.")
}

fn load_stored(a: &AppCtx, info: &FileInfo, id: &[u8]) -> ApiResult<Vec<u8>> {
    a.dbh.db.store().get(info.ks, id)?.ok_or_else(|| no_record())
}

pub fn get_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let id = valid_id(ctx.param("id"))?;
    let nf = || no_record();
    if !in_scope(&a, ctx, &ff, &[id.clone()])?.contains(&id) {
        return Err(nf());
    }
    let stored = load_stored(&a, &info, &id)?;
    let v = view_of(&a, &ff, &info, &id, &stored)?;
    let mut body = record_view_json(&id, &v);
    if let (Some(h), Json::Obj(m)) = (&ff.load, &mut body) {
        // the handler gets the stored record, built here; what it returns is filtered to the form
        let rec = json::parse(&String::from_utf8_lossy(&record_json(&id, &stored, &[]))).map_err(ApiError::internal)?;
        let out = progs::run_form_handler(ctx, &a.dbh, &a.p, &a.loaded, &a.st, &h.to_ascii_lowercase(), ff.heavy_load, &rec, None)?;
        let shown: BTreeMap<String, Json> = v.fields.iter().map(|(k, x)| (k.clone(), x.clone())).collect();
        let filtered: Vec<(String, Json)> = match out {
            Json::Obj(items) => items
                .into_iter()
                .filter_map(|(k, val)| {
                    let f = ff.field(&k)?;
                    shown.get(&f.key)?;
                    Some((f.key.clone(), if f.masked && v.masked.contains(&f.key) { jx::s(MASKED) } else { val }))
                })
                .collect(),
            _ => Vec::new(),
        };
        m.push(("loaded".into(), Json::Obj(filtered)));
    }
    audit_app(ctx, &a, &info, &id, Action::Read, &ff.name, "read")?;
    add_saved(&a, &info, &id, &mut body);
    Ok(Response::new(200).header("ETag", &v.etag).json(body.to_text()))
}

// ---- writes -------------------------------------------------------------------------------------

/// What a write does with the record.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// The record must not exist (`If-None-Match: *`).
    Create,
    /// The whole record is replaced (`PUT` with `If-Match`): a writable form field that is not sent becomes empty.
    Replace,
    /// Only the fields sent change (`PATCH` with `If-Match`; a batch row that does not create).
    Patch,
}

struct Pre {
    if_match: Option<String>,
    how: How,
    /// The create-only write was asked with `If-None-Match: *` (its failure is a failed precondition: 412).
    star: bool,
}

/// The preconditions of a write, from the headers only: `If-None-Match: *` creates (a PUT), `If-Match` changes.
fn pre_of(ctx: &Ctx, patch: bool) -> ApiResult<Pre> {
    let tag = |n: &str| ctx.req.header(n).map(|v| v.trim().trim_start_matches("W/").to_string());
    let create = match tag("if-none-match") {
        None => false,
        Some(v) if v == "*" && !patch => true,
        Some(_) if patch => return Err(ApiError::bad("A PATCH changes a record that exists, so If-None-Match does not apply. Send If-Match with the record's ETag.")),
        Some(_) => return Err(ApiError::bad("If-None-Match must be *. Send If-None-Match: * to create, or If-Match to replace.")),
    };
    let how = if create {
        How::Create
    } else if patch {
        How::Patch
    } else {
        How::Replace
    };
    Ok(Pre { if_match: tag("if-match"), how, star: create })
}

/// The body of a PUT or a PATCH: an object with `fields`; the `id`, when it is there, is the path's; a precondition is a header,
/// never a member of the body.
fn write_body(ctx: &Ctx, id: &[u8]) -> ApiResult<Json> {
    let body = ctx.json_body()?;
    for k in ["if_match", "if_none_match"] {
        if body.get(k).is_some() {
            return Err(ApiError::bad("A precondition is not a member of the body. Send If-Match or If-None-Match as a header."));
        }
    }
    if let Some(i) = body.str("id") {
        if text::normalize::nfc(i).as_bytes() != id {
            return Err(ApiError::new(422, "record.id_mismatch", "The id in the body differs from the id in the path. Send the same id in both, or leave it out of the body."));
        }
    }
    Ok(body)
}

struct Done {
    etag: String,
    created: bool,
    record: Json,
}

/// One write of a form's record, inside the caller's transaction session `s` with the record's
/// lock held.  `in_txn`: the caller began a transaction (a batch) and commits it; otherwise this
/// one begins and commits.
#[allow(clippy::too_many_arguments)]
fn write_core(ctx: &Ctx, a: &AppCtx, ff: &FF, info: &FileInfo, s: &mut txn::Session, id: &[u8], body: &Json, pre: &Pre, in_txn: bool) -> ApiResult<Done> {
    let existing = s.read(info.ks, id)?;
    let created = existing.is_none();
    match (&existing, pre.how, &pre.if_match) {
        (None, How::Create, _) => {
            ctx.require_scope("create")?;
            if !ff.allows("create") {
                return Err(ApiError::denied("grant", "This form does not allow creating records."));
            }
            ask(a.door(), &a.p, Privilege::FileCreate, &Object::db(&a.dbh.name).file(&ff.file)).map_err(|d| ApiError::from(d.says(format!("You may not create records in file {}.", ff.file))))?;
        }
        (None, _, _) => return Err(ApiError::new(404, "record.not_found", "There is no such record. To create one, send PUT with If-None-Match: *.")),
        (Some(_), How::Create, _) => {
            let id = Json::Str(String::from_utf8_lossy(id).into_owned());
            // a create-only write asked with If-None-Match: * has a failed precondition (412); a create without it is a 409
            return Err(if pre.star {
                ApiError::new(412, "record.duplicate", "That record exists already. Use another id, or replace it with If-Match.").with("id", id)
            } else {
                ApiError::new(409, "record.duplicate", "That record exists already. Use another id, or replace it with If-Match.").with("id", id)
            });
        }
        (Some(cur), _, tag) => {
            ctx.require_scope("update")?;
            if !ff.allows("update") {
                return Err(ApiError::denied("grant", "This form does not allow changing records."));
            }
            ask(a.door(), &a.p, Privilege::FileUpdate, &Object::db(&a.dbh.name).file(&ff.file)).map_err(|d| ApiError::from(d.says(format!("You may not change records in file {}.", ff.file))))?;
            let Some(tag) = tag else { return Err(ApiError::new(428, "precondition.required", "Changing a record needs If-Match with its ETag. Read the record and send the ETag it gave.")) };
            let v = view_of(a, ff, info, id, cur)?;
            if *tag != v.etag && tag != "*" {
                a.dbh.note_stale_write(&a.p.actor(), &ctx.client, info.ks, id);
                return Err(ApiError::new(412, "record.conflict", "The record changed since you read it. Read it again, merge your change and retry.").with("current", record_view_json(id, &v)).with("etag", jx::s(&v.etag)));
            }
        }
    }
    let Json::Obj(mut given) = body.get("fields").cloned().unwrap_or(Json::Obj(vec![])) else { return Err(ApiError::bad("The fields member must be an object of field values. Send the fields by name.")) };
    // the record as it stands (a create starts from the form's defaults)
    let n_fields = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).map_or(0, |d| d.fields.iter().map(|f| f.pos).max().unwrap_or(0) as usize);
    // the base is the record as THIS caller sees it: a field they may not decrypt is the mask,
    // which `prepare` keeps as it was; the ciphertext never goes through a handler or an answer
    let mut cols: Vec<Vec<u8>> = existing.as_deref().map(|e| split_fields(&a.dbh.present(&a.p, info, id, e).0)).unwrap_or_default();
    if cols.len() < n_fields {
        cols.resize(n_fields, Vec::new());
    }
    let single_of = |cols: &[Vec<u8>]| -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        for f in ff.fields.iter().filter(|f| f.path.is_empty() && f.shape == "single") {
            if let Some(fd) = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(f.id)) {
                if fd.pos > 0 {
                    // a rule reads a date, time or datetime in ISO 8601 (as the form shows it and as its constants are
                    // written), whether the column holds the stored digits or what the person typed
                    let v = s_first(cols.get(fd.pos as usize - 1));
                    let v = if fd.ty.is_temporal() { catalog::value::to_iso(&fd.ty, &v).unwrap_or(v) } else { v };
                    m.insert(f.key.clone(), v);
                }
            }
        }
        for f in ff.fields.iter().filter(|f| f.path.is_empty() && f.shape == "multi") {
            if let Some(fd) = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(f.id)) {
                if fd.pos > 0 {
                    let raw = cols.get(fd.pos as usize - 1).map(|v| v.as_slice()).unwrap_or(&[]);
                    let vals: Vec<String> = raw.split(|&b| b == record::VALUE_MARK).map(|v| String::from_utf8_lossy(v).into_owned()).map(|v| if fd.ty.is_temporal() { catalog::value::to_iso(&fd.ty, &v).unwrap_or(v) } else { v }).collect();
                    m.insert(f.key.clone(), vals.join(&(record::VALUE_MARK as char).to_string()));
                }
            }
        }
        // a ref followed with the dot, as the record stands (a rule may read it)
        for f in ff.fields.iter().filter(|f| !f.path.is_empty() && f.shape == "single") {
            if let Some(Json::Str(v) | Json::Num(v)) = path_value(a, ff, f, cols) {
                m.insert(f.key.clone(), v);
            }
        }
        m
    };
    if created {
        for (k, v) in &ff.defaults {
            if let Some(f) = ff.field(k) {
                if let Some(fd) = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).and_then(|d| d.field_by_id(f.id)) {
                    if fd.pos > 0 {
                        cols[fd.pos as usize - 1] = v.clone().into_bytes();
                    }
                }
            }
        }
    }
    let before = single_of(&cols);
    let before_state = states(ff, &before);
    let shown_now = existing.as_deref().map(|e| view_of(a, ff, info, id, e)).transpose()?;
    let mut taken: BTreeSet<String> = BTreeSet::new();
    // A replace (PUT) takes the whole record: a writable field the form shows and that is not sent becomes empty.  (A
    // create starts from the defaults, a patch leaves what it does not name.)
    if pre.how == How::Replace {
        let sent: BTreeSet<String> = given.iter().filter_map(|(k, _)| ff.field(k).map(|f| f.key.clone())).collect();
        for f in ff.fields.iter().filter(|f| f.path.is_empty() && f.writable && !f.masked && !sent.contains(&f.key)) {
            let st = before_state.get(&f.key).copied().unwrap_or(base_state(f));
            if st.shown && !st.readonly {
                given.push((f.key.clone(), if f.shape == "single" { Json::Str(String::new()) } else { Json::Arr(vec![]) }));
            }
        }
    }
    // takes a set of field values into `cols`: the person's own input, and again the values a save
    // handler returns - both go through exactly these checks (shown, readonly from the stored
    // record, writable, typed)
    let apply = |cols: &mut Vec<Vec<u8>>, taken: &mut BTreeSet<String>, given: &[(String, Json)]| -> ApiResult<()> {
    for (k, val) in given {
        let f = ff.field(k).ok_or_else(|| field_not_on_form("the field", k))?;
        let st = before_state.get(&f.key).copied().unwrap_or(base_state(f));
        let current = shown_now.as_ref().and_then(|v| v.fields.iter().find(|(x, _)| *x == f.key)).map(|(_, j)| j.clone());
        let writable = f.writable && f.path.is_empty() && !f.masked;
        if !st.shown && !f.masked {
            // not shown (hidden, or hidden by a rule): the form does not take it, and a difference is an error
            return Err(field_not_on_form("the field", k));
        }
        if f.masked {
            // an encrypted field is never changed here: the mask (or what it already shows) keeps it
            if current.as_ref().is_some_and(|c| c == val) || matches!(val, Json::Str(t) if t == MASKED) || (created && matches!(val, Json::Null)) || matches!(val, Json::Str(t) if t.is_empty() && created) {
                continue;
            }
            return Err(ApiError::from(ask(a.door(), &a.p, Privilege::FieldWriteEncrypted, &Object::db(&a.dbh.name).masked(true)).err().expect("a masked field is refused").says(format!("The field {} is encrypted and you may not change it here. Leave it out, or send it back as ***.", f.name))).with("field", jx::s(&f.key)));
        }
        if !writable || st.readonly {
            if current.as_ref().is_some_and(|c| c == val) || (created && matches!(val, Json::Null)) {
                continue;
            }
            return Err(ApiError::new(422, "form.readonly", format!("The field {} cannot be changed here. Leave it out.", f.name)).with("field", jx::s(&f.key)));
        }
        let (ty, pos, _) = type_of(f, &a.st, &ff.file).ok_or_else(|| ApiError::internal("A field of the form is gone from the catalog."))?;
        let bytes = json_bytes(f, &ty, val).map_err(|m| ApiError::new(422, "field.invalid", m).with("field", jx::s(&f.key)))?;
        if pos == 0 {
            continue;
        }
        cols[pos as usize - 1] = bytes;
        taken.insert(f.key.clone());
    }
    Ok(())
    };
    apply(&mut cols, &mut taken, &given)?;
    // The save handler runs BEFORE the write, inside this write's transaction (events-design 2): it
    // gets the stored record with the validated writable fields, may return values for writable
    // fields or refuse, and what it returns is re-validated like the person's own input.  A
    // refusal or a fault rolls the transaction back, the handler's own writes with it.
    // (a handler marked heavy takes its slot BEFORE the transaction opens: nothing waits for a slot while it holds the write's locks)
    let _heavy_slot = if ff.save.is_some() && ff.heavy_save { Some(ctx.api.heavy_slot(&crate::system::principal_key(ctx.ident()?), crate::heavy::Class::Person)?) } else { None };
    let began = ff.save.is_some() && !in_txn;
    if began {
        s.begin();
    }
    let built = (|| -> ApiResult<Vec<u8>> {
    if let Some(h) = &ff.save {
        // the handler is BASIC: it sees the stored form (digits) of a date, time or datetime, whether it was just typed in ISO or not
        let joined = cols.join(&record::FIELD_MARK);
        let joined = a.dbh.temporal(info).from_input(&joined).unwrap_or(joined);
        let rec = json::parse(&String::from_utf8_lossy(&record_json(id, &joined, &[]))).map_err(ApiError::internal)?;
        let values = progs::run_save_handler(ctx, &a.dbh, &a.p, &a.loaded, &a.st, &h.to_ascii_lowercase(), ff.heavy_save, &rec, &mut *s)?;
        apply(&mut cols, &mut taken, &values).map_err(|e| e.with("source", jx::s("save handler")))?;
    }
    // a group is written whole: every column, the same number of rows
    for (g, members) in &ff.groups {
        let keys: Vec<&FFld> = members.iter().filter_map(|id| ff.fields.iter().find(|f| f.id == *id && f.path.is_empty())).collect();
        let sent: Vec<&&FFld> = keys.iter().filter(|f| taken.contains(&f.key)).collect();
        if sent.is_empty() {
            continue;
        }
        let lens: BTreeSet<usize> = keys
            .iter()
            .map(|f| {
                let pos = type_of(f, &a.st, &ff.file).map_or(0, |t| t.1) as usize;
                if pos == 0 || cols[pos - 1].is_empty() {
                    0
                } else {
                    cols[pos - 1].split(|&b| b == record::VALUE_MARK).count()
                }
            })
            .collect();
        if sent.len() != keys.len() || members.len() != keys.len() || lens.len() > 1 {
            return Err(ApiError::new(422, "form.group_partial", format!("The group {} is written whole. Send every column of it, with the same number of rows.", g)).with("group", jx::s(g)));
        }
    }
    // require: after the write, a shown field that a rule requires has a value
    let after = single_of(&cols);
    let after_state = states(ff, &after);
    let missing: Vec<&str> = ff.fields.iter().filter(|f| f.path.is_empty() && f.shape == "single").filter(|f| after_state.get(&f.key).is_some_and(|st| st.required && st.shown) && after.get(&f.key).is_none_or(|v| v.is_empty())).map(|f| f.key.as_str()).collect();
    if !missing.is_empty() {
        return Err(ApiError::new(422, "form.required", format!("Some fields are required: {}. Give each a value.", missing.join(", "))).with("fields", jx::arr_s(missing.iter().copied())));
    }
    let incoming = cols.join(&record::FIELD_MARK);
    let stored = a.dbh.prepare(&a.p, info, id, &incoming, existing.as_deref())?;
    // the row scope holds for what is about to be written, before anything is: a record that
    // would be outside it is refused, with no write, no trigger and no audit entry
    if let Some(cond) = scope_cond(ff)? {
        let host = ApiHost { dbh: &a.dbh, p: &a.p, client: ctx.client.clone(), door: a.door() };
        let snap = a.dbh.db.store().snapshot()?;
        let inside = a.dbh.engine.matches_record(&snap.as_ref(), &a.st, &host, &ff.file, &cond, &session_params(a), id, &incoming).map_err(query_error)?;
        if !inside {
            return Err(ApiError::new(422, "form.out_of_scope", "The record would be outside this form's row scope and nothing was written. Change the value that puts it outside."));
        }
    }
    Ok(stored)
    })();
    let stored = match built {
        Ok(x) => x,
        Err(e) => {
            if began {
                s.rollback();
            }
            return Err(e);
        }
    };
    if !in_txn && !began {
        s.begin();
    }
    if let Err(e) = s.write(info.ks, id, &stored) {
        if !in_txn {
            s.rollback();
        }
        return Err(e.into());
    }
    if !in_txn {
        s.commit()?;
    }
    let view = view_of(a, ff, info, id, &stored)?;
    Ok(Done { etag: view.etag.clone(), created, record: record_view_json(id, &view) })
}

fn s_first(c: Option<&Vec<u8>>) -> String {
    c.map(|v| s(v.split(|&b| b == record::VALUE_MARK).next().unwrap_or(&[]))).unwrap_or_default()
}

fn done_response(d: &Done) -> Response {
    Response::new(if d.created { 201 } else { 200 }).header("ETag", &d.etag).json(d.record.to_text())
}

/// `PUT .../records/{id}`: creates (`If-None-Match: *`) or replaces the whole record (`If-Match`).
pub fn put_record(ctx: &mut Ctx) -> ApiResult<Response> {
    write_one(ctx, false)
}

/// `PATCH .../records/{id}`: only the fields sent change; `If-Match` is required.  The form's rules, the read-only fields, `require`
/// and the save handler apply to the merged record, the handler in the same transaction as the write.
pub fn patch_record(ctx: &mut Ctx) -> ApiResult<Response> {
    write_one(ctx, true)
}

fn write_one(ctx: &mut Ctx, patch: bool) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let id = crate::records::valid_write_id(ctx.param("id"))?;
    let body = write_body(ctx, &id)?;
    let pre = pre_of(ctx, patch)?;
    if pre.how != How::Create && !in_scope(&a, ctx, &ff, &[id.clone()])?.contains(&id) {
        return Err(no_record());
    }
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    let d = with_txn(ctx, |s, lm| locked(s, lm, info.ks, &id, wait, |s| write_core(ctx, &a, &ff, &info, s, &id, &body, &pre, false)))?;
    a.dbh.hub.notify();
    audit_app(ctx, &a, &info, &id, Action::Write, &ff.name, if d.created { "create" } else { "update" })?;
    let mut d = d;
    add_saved(&a, &info, &id, &mut d.record);
    Ok(done_response(&d))
}

pub fn delete_record(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let id = valid_id(ctx.param("id"))?;
    let pre = pre_of(ctx, true)?;
    ctx.require_scope("delete")?;
    if !ff.allows("delete") {
        return Err(ApiError::denied("grant", "This form does not allow deleting records."));
    }
    ask(a.door(), &a.p, Privilege::FileDelete, &Object::db(&a.dbh.name).file(&ff.file)).map_err(|d| ApiError::from(d.says(format!("You may not delete records in file {}.", ff.file))))?;
    if !in_scope(&a, ctx, &ff, &[id.clone()])?.contains(&id) {
        return Err(no_record());
    }
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    with_txn(ctx, |s, lm| {
        locked(s, lm, info.ks, &id, wait, |s| {
            let Some(cur) = s.read(info.ks, &id)? else { return Err(no_record()) };
            let Some(tag) = &pre.if_match else { return Err(ApiError::new(428, "precondition.required", "Deleting a record needs If-Match with its ETag. Read the record and send the ETag it gave.")) };
            let v = view_of(&a, &ff, &info, &id, &cur)?;
            if *tag != v.etag && tag != "*" {
                a.dbh.note_stale_write(&a.p.actor(), &ctx.client, info.ks, &id);
                return Err(ApiError::new(412, "record.conflict", "The record changed since you read it. Read it again and retry.").with("current", record_view_json(&id, &v)).with("etag", jx::s(&v.etag)));
            }
            s.delete(info.ks, &id)?;
            Ok(())
        })
    })?;
    a.dbh.hub.notify();
    audit_app(ctx, &a, &info, &id, Action::Delete, &ff.name, "delete")?;
    Ok(Response::new(204))
}

/// `POST .../forms/{form}/records/batch`: up to 1000 writes, each row `{"id", "fields", "if_match"}` (a row that changes the
/// fields it names, like a PATCH) or `{"id", "fields", "create": true}` (or `"if_none_match": "*"`), as ONE transaction
/// (`atomic`: true, the default) or one by one with a result each.  The one place a precondition is in a body.
pub fn batch_records(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, info) = open_form(&a, ctx.param("form"))?;
    let b = ctx.json_body()?;
    let atomic = b.boolean("atomic").unwrap_or(true);
    let ops = b.arr("records").ok_or_else(|| ApiError::bad("The records member is missing. Send a list of rows, each with an id and its fields."))?;
    if ops.is_empty() || ops.len() > limits::TRANSACTION_OPS {
        return Err(ApiError::bad(format!("A batch holds 1 to {} records. Send fewer in one request.", limits::TRANSACTION_OPS)));
    }
    struct Op {
        id: Vec<u8>,
        body: Json,
        pre: Pre,
    }
    let mut list = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, o) in ops.iter().enumerate() {
        let id = crate::records::valid_write_id(o.str("id").ok_or_else(|| ApiError::bad("A row of the batch has no id. Give each row the id of its record.").with("index", jx::n(i as u64)))?)?;
        if !seen.insert(id.clone()) {
            return Err(ApiError::new(422, "batch.duplicate_record", "The same record is named twice in the batch. Name each record once.").with("index", jx::n(i as u64)));
        }
        let create = o.boolean("create").unwrap_or(false) || o.str("if_none_match") == Some("*");
        let how = if create { How::Create } else { How::Patch };
        list.push(Op { id, body: jx::obj(vec![("fields", o.get("fields").cloned().unwrap_or(Json::Obj(vec![])))]), pre: Pre { if_match: o.str("if_match").map(|t| t.trim_start_matches("W/").to_string()), how, star: o.str("if_none_match") == Some("*") } });
    }
    let existing_ids: Vec<Vec<u8>> = list.iter().filter(|o| o.pre.how != How::Create).map(|o| o.id.clone()).collect();
    let ok_ids = in_scope(&a, ctx, &ff, &existing_ids)?;
    let wait = Duration::from_millis(ctx.api.cfg.lock_wait_default_ms);
    let item = |i: usize, r: &ApiResult<Done>, id: &[u8]| -> Json {
        match r {
            Ok(d) => jx::obj(vec![("index", jx::n(i as u64)), ("id", Json::Str(s(id))), ("status", jx::n(if d.created { 201 } else { 200 })), ("etag", jx::s(&d.etag))]),
            Err(e) => jx::obj(vec![("index", jx::n(i as u64)), ("id", Json::Str(s(id))), ("status", jx::n(e.status as u64)), ("code", jx::s(&e.code)), ("detail", jx::s(&e.detail))]),
        }
    };
    let mut results: Vec<Json> = Vec::new();
    if atomic {
        let r: ApiResult<Vec<Json>> = with_txn(ctx, |s, lm| {
            let mut targets: Vec<Target> = list.iter().map(|o| Target::Record(info.ks, o.id.clone())).collect();
            targets.sort_by(|x, y| format!("{:?}", x).cmp(&format!("{:?}", y)));
            let mut took = Vec::new();
            let mut out = Vec::new();
            let mut fail: Option<ApiError> = None;
            for t in &targets {
                let before = lm.held_mode(s.id(), t);
                if let Err(e) = lm.acquire(s.id(), t.clone(), Mode::Update, wait) {
                    fail = Some(e.into());
                    break;
                }
                if before.is_none() {
                    took.push(t.clone());
                }
            }
            if fail.is_none() {
                s.begin();
                for (i, o) in list.iter().enumerate() {
                    if o.pre.how != How::Create && !ok_ids.contains(&o.id) {
                        fail = Some(no_record().with("index", jx::n(i as u64)));
                        break;
                    }
                    match write_core(ctx, &a, &ff, &info, s, &o.id, &o.body, &o.pre, true) {
                        Ok(d) => out.push(item(i, &Ok(d), &o.id)),
                        Err(e) => {
                            fail = Some(e.with("index", jx::n(i as u64)));
                            break;
                        }
                    }
                }
                match &fail {
                    Some(_) => s.rollback(),
                    None => {
                        if let Err(e) = s.commit() {
                            fail = Some(e.into());
                        }
                    }
                }
            }
            for t in &took {
                lm.release(s.id(), t);
            }
            match fail {
                Some(e) => Err(e),
                None => Ok(out),
            }
        });
        results = r.map_err(|e| ApiError::new(422, "batch.failed", format!("Nothing was written because one item failed. {}", e.detail)).with("cause", jx::s(&e.code)).with("index", e.extra.iter().find(|(k, _)| k == "index").map(|(_, v)| v.clone()).unwrap_or(Json::Null)))?;
    } else {
        for (i, o) in list.iter().enumerate() {
            let r: ApiResult<Done> = if o.pre.how != How::Create && !ok_ids.contains(&o.id) {
                Err(no_record())
            } else {
                with_txn(ctx, |s, lm| locked(s, lm, info.ks, &o.id, wait, |s| write_core(ctx, &a, &ff, &info, s, &o.id, &o.body, &o.pre, false)))
            };
            // each refused row of a batch that goes on leaves its own entry
            if let Err(e) = &r {
                crate::refused::note_item(ctx, &a.dbh, "app", &info.name, &s(&o.id), false, e);
            }
            results.push(item(i, &r, &o.id));
        }
    }
    a.dbh.hub.notify();
    audit_app(ctx, &a, &info, b"batch", Action::Write, &ff.name, &format!("batch of {} records, atomic {}", list.len(), atomic))?;
    Ok(Response::new(200).json(jx::obj(vec![("atomic", jx::b(atomic)), ("results", Json::Arr(results))]).to_text()))
}

// ---- lookup -------------------------------------------------------------------------------------

pub fn lookup(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let (ff, _info) = open_form(&a, ctx.param("form"))?;
    let f = ff.field(ctx.param("field")).filter(|f| f.path.is_empty() && f.ty == "ref" && !f.hidden).ok_or_else(|| field_not_on_form("the lookup field", ctx.param("field")))?;
    let def = a.st.files.get(&ff.file).and_then(|m| m.def.as_ref()).ok_or_else(|| ApiError::internal("no definition"))?;
    let rs = def.field_by_id(f.id).and_then(|d| d.refspec.clone()).ok_or_else(|| ApiError::internal("a ref without its relationship"))?;
    let target = a.st.files.get(&rs.file).ok_or_else(|| ApiError::internal("the target file is gone"))?;
    ask(a.door(), &a.p, Privilege::FileRead, &Object::db(&a.dbh.name).file(&target.row.name)).map_err(|d| ApiError::from(d.says(format!("You may not read file {}, so you cannot look its records up.", target.row.name))))?;
    let q = ctx.req.query_param("q").unwrap_or_default().to_ascii_lowercase();
    // the target's title field: its first plain text field that is not encrypted
    let title = target.def.as_ref().and_then(|d| d.fields.iter().filter(|x| x.ty == FieldType::Text && x.shape == Shape::Single && x.pos > 0 && x.computed.is_none() && !target.is_encrypted(x.pos)).min_by_key(|x| x.pos).cloned());
    let rows = a.dbh.db.store().range(target.row.ks, None, None, store::Direction::Forward, Some(5000))?;
    let mut out = Vec::new();
    for (id, stored) in rows {
        let t = title.as_ref().map(|t| s_first(split_fields(&stored).get(t.pos as usize - 1))).unwrap_or_default();
        if q.is_empty() || s(&id).to_ascii_lowercase().starts_with(&q) || t.to_ascii_lowercase().contains(&q) {
            out.push(jx::obj(vec![("id", Json::Str(s(&id))), ("title", if title.is_some() { Json::Str(t) } else { Json::Null })]));
            if out.len() >= 20 {
                break;
            }
        }
    }
    // at most 20 matches, in one page: `limit` here only caps the answer
    Ok(paging::respond(ctx, out, None))
}

// ---- saved queries ------------------------------------------------------------------------------

fn session_owner(ctx: &Ctx, a: &AppCtx) -> ApiResult<String> {
    let ident = ctx.ident()?;
    Ok(format!("app:{}:{:p}:{}", a.app, Arc::as_ptr(&ident.session), a.p.user()))
}

fn set_member(j: &mut Json, key: &str, v: Json) {
    if let Json::Obj(m) = j {
        m.retain(|(k, _)| k != key);
        m.push((key.to_string(), v));
    }
}

pub fn run_saved_query(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let name = ctx.param("query").to_string();
    if !menu_has(&a, "query", &name) && !dashboard_runs(&a, &name) {
        return Err(ApiError::new(404, "query.not_found", "There is no such query in this app. Read the app to see its menu."));
    }
    let f = a.loaded.file("query", &name).ok_or_else(|| ApiError::new(404, "query.not_found", "There is no such query in this app. Read the app to see its menu."))?;
    let qj = json::parse(&f.text).map_err(ApiError::internal)?;
    let b = ctx.json_body_or_empty()?;
    let given: Vec<(String, Json)> = match b.get("params") {
        None | Some(Json::Null) => vec![],
        Some(Json::Obj(m)) => m.clone(),
        Some(_) => return Err(ApiError::bad("The params member is not an object. Send the parameters as an object by name.")),
    };
    let declared = qj.arr("params").cloned().unwrap_or_default();
    for (k, _) in &given {
        if !declared.iter().any(|d| d.str("name") == Some(k)) {
            return Err(ApiError::new(400, "query.unknown_param", format!("The query has no parameter {}. Send only the parameters it names.", k)).with("param", jx::s(k)));
        }
    }
    let mut params = session_params(&a);
    for d in &declared {
        let n = d.str("name").unwrap_or("");
        match given.iter().find(|(k, _)| k == n) {
            None if d.boolean("required").unwrap_or(false) => return Err(ApiError::new(400, "query.missing_param", format!("The parameter {} is required. Send it in params.", n)).with("param", jx::s(n))),
            None => {}
            Some((_, v)) => {
                let t = scalar_text(v).map_err(|m| ApiError::new(400, "query.invalid_param", format!("The parameter {} cannot be used. {}", n, m)).with("param", jx::s(n)))?;
                if let Some(ft) = FieldType::parse(d.str("type").unwrap_or("text")) {
                    if matches!(ft.validity(&t), catalog::Validity::Invalid) && catalog::value::input_form(&ft, &t).is_none() {
                        return Err(ApiError::new(400, "query.invalid_param", format!("The parameter {} is not a valid {}. Send a value of that type.", n, d.str("type").unwrap_or("text"))).with("param", jx::s(n)));
                    }
                }
                params.insert(n.to_string(), v.clone());
            }
        }
    }
    let mut tree = match (qj.str("sentence"), qj.get("tree")) {
        (Some(sn), _) => query::parse::parse(sn).map_err(query_error)?.to_json(),
        (_, Some(t)) => t.clone(),
        _ => return Err(ApiError::internal("a saved query without a sentence or a tree")),
    };
    if let Some(w) = qj.get("where_fixed") {
        let file = tree.str("file").unwrap_or("").to_string();
        let fixed = match w {
            Json::Str(t) => query::parse::parse_condition(&file, &t).map_err(query_error)?.to_json().get("where").cloned().unwrap_or(Json::Null),
            other => other.clone(),
        };
        let cur = tree.get("where").cloned().unwrap_or(Json::Null);
        set_member(&mut tree, "where", if cur == Json::Null { fixed } else { jx::obj(vec![("and", Json::Arr(vec![cur, fixed]))]) });
    }
    let host = ApiHost { dbh: &a.dbh, p: &a.p, client: ctx.client.clone(), door: a.door() };
    let snap = a.dbh.db.store().snapshot()?;
    let out = a.dbh.engine.run(&snap.as_ref(), &a.st, &host, a.p.user(), Input::Tree(&tree), &params, &mut RunCtx::default()).map_err(query_error)?;
    drop(snap);
    let first_file = a.st.files.get(tree.str("file").unwrap_or("")).map(|m| m.row.ks).unwrap_or(0);
    let _ = first_file;
    let _ = audit::now_ms();
    if ctx.req.query_param("format").is_some_and(|f| f == "csv") {
        return Ok(Response::new(200).bytes("text/csv; charset=utf-8", out.result.shown(false).to_csv().into_bytes()));
    }
    let page = match b.get("page_size") {
        None | Some(Json::Null) => paging::MAX_PAGE_SIZE,
        Some(Json::Num(n)) => n.parse::<usize>().ok().filter(|v| (1..=paging::MAX_PAGE_SIZE).contains(v)).ok_or_else(|| ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", paging::MAX_PAGE_SIZE)))?,
        Some(_) => return Err(ApiError::bad(format!("The page_size must be a whole number from 1 to {}. Send one in that range.", paging::MAX_PAGE_SIZE))),
    };
    let rows = out.result.rows.len();
    // an app shows dates, times and datetimes in ISO 8601
    let mut body = out.result.shown(false).to_json(0, page);
    let mut link = None;
    if rows > page {
        let owner = session_owner(ctx, &a)?;
        let id = a.dbh.engine.results.put(&owner, out.result).map_err(query_error)?;
        let next = paging::encode_cursor(&format!("o:{}", page));
        link = Some(format!("</api/v1/dbs/{}/apps/{}/results/{}?cursor={}&page_size={}>; rel=\"next\"", a.dbh.name, a.app, id, next, page));
        if let Json::Obj(m) = &mut body {
            m.push(("result_id".into(), jx::s(&id)));
            m.push(("next".into(), jx::s(&next)));
        }
    } else if let Json::Obj(m) = &mut body {
        m.push(("next".into(), Json::Null));
    }
    let mut r = Response::new(200).json(body.to_text());
    if let Some(l) = link {
        r = r.header("Link", &l);
    }
    Ok(r)
}

/// `GET .../apps/{app}/results/{id}`: a page of a held answer; `cursor` (the `next` of the page before) and `page_size`.
pub fn app_results(ctx: &mut Ctx) -> ApiResult<Response> {
    let a = open_app(ctx, ctx.param("app"))?;
    let owner = session_owner(ctx, &a)?;
    let id = ctx.param("id").to_string();
    let held = a.dbh.engine.results.get(&owner, &id).ok_or_else(|| ApiError::new(404, "query.result_not_found", "There is no such held result. It expired, was let go to make room, or is not this session's; run the query again."))?;
    for old in ["offset", "limit"] {
        if ctx.req.query_param(old).is_some() {
            return Err(ApiError::bad(format!("The {} member is not used any more. Page with page_size and cursor.", old)));
        }
    }
    let page = paging::page_req(ctx)?;
    let (offset, limit) = (page.offset()?, page.size);
    if ctx.req.query_param("format").is_some_and(|f| f == "csv") {
        // the whole answer in one call: read to its end
        a.dbh.engine.results.served_to_end(&owner, &id);
        return Ok(Response::new(200).bytes("text/csv; charset=utf-8", held.shown(false).to_csv().into_bytes()));
    }
    let mut body = held.shown(false).to_json(offset, limit);
    let after = offset + limit;
    let next = if after < held.rows.len() { Some(paging::encode_cursor(&format!("o:{}", after))) } else { None };
    if next.is_none() {
        a.dbh.engine.results.served_to_end(&owner, &id);
    }
    if let Json::Obj(m) = &mut body {
        m.push(("result_id".into(), jx::s(&id)));
        m.push(("next".into(), next.as_deref().map_or(Json::Null, jx::s)));
    }
    let mut r = Response::new(200).json(body.to_text());
    if let Some(n) = &next {
        r = r.header("Link", &format!("<{}>; rel=\"next\"", paging::next_url(ctx, n)));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decimal_is_shown_at_its_scale() {
        let ty = FieldType::Number(Some(2));
        assert_eq!(typed_text(&ty, "1234.5").0, Json::Str("1234.50".into()));
        assert_eq!(typed_text(&ty, "100").0, Json::Str("100.00".into()));
        assert_eq!(typed_text(&ty, "-0.5").0, Json::Str("-0.50".into()));
        assert_eq!(typed_text(&FieldType::Number(None), "007.50").0, Json::Str("7.5".into()));
        assert_eq!(typed_text(&FieldType::Integer, "+12").0, Json::Str("12".into()));
    }

    #[test]
    fn a_value_that_does_not_fit_is_null_with_its_text() {
        let (shown, orig) = typed_text(&FieldType::Number(Some(2)), "twelve");
        assert_eq!(shown, Json::Null);
        assert_eq!(orig.as_deref(), Some("twelve"));
        // an empty value is the empty text, never invalid
        assert_eq!(typed_text(&FieldType::Date, ""), (Json::Str(String::new()), None));
        let (_, bad) = typed_text(&FieldType::Date, "11/12/26");
        assert_eq!(bad.as_deref(), Some("11/12/26"));
    }

    #[test]
    fn a_list_field_names_the_originals_that_failed() {
        let bytes = format!("1.5{}x{}2", record::VALUE_MARK as char, record::VALUE_MARK as char);
        let (v, bad) = shape_typed("multi", bytes.as_bytes(), &FieldType::Number(Some(1)));
        assert_eq!(v, Json::Arr(vec![Json::Str("1.5".into()), Json::Null, Json::Str("2.0".into())]));
        assert_eq!(bad, Some(Json::Arr(vec![Json::Str("x".into())])));
    }

    #[test]
    fn the_record_has_the_one_shape() {
        let v = View { fields: vec![("A".into(), Json::Str("x".into()))], masked: vec!["T".into()], invalid: vec![("D".into(), Json::Str("11/12/26".into()))], etag: "\"e\"".into(), left_out: vec![] };
        let j = record_view_json(b"O1", &v);
        assert_eq!(j.to_text(), r#"{"id":"O1","etag":"\"e\"","fields":{"A":"x"},"masked":["T"],"invalid":{"D":"11/12/26"}}"#);
    }
}
