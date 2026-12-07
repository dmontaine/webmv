// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The declarations of a project, `files/NAME.file.json`, applied to the catalog when their version is PROMOTED (a candidate
//! changes no catalog).
//!
//! A declaration says what a file holds: fields (and groups of fields) with a type and the catalog's own properties.  Applying
//! one makes the catalog say it: a missing file is created, a missing field is defined, a field whose properties differ is
//! altered, a field whose type differs is retyped.  Nothing is ever dropped (a field the declaration does not name is left
//! alone).  A retype that would make values already stored invalid is **refused before anything changes**, naming the field
//! and the number of records (`Refusal`).

use auth::jx::{self, Get};
use catalog::{Catalog, FieldType};
use programs::deploy::ProjectFile;
use text::json::{self, Json};

/// Why a declaration was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub message: String,
    pub file: String,
    pub field: Option<String>,
    /// The records that would hold an invalid value (0 when the refusal is another).
    pub count: u64,
}

/// The declarations of a version's files: (file name, parsed document).
pub fn declarations(files: &[ProjectFile]) -> Vec<(String, Json)> {
    files
        .iter()
        .filter(|f| f.kind == "file")
        .filter_map(|f| {
            let mut doc = json::parse(&f.text).ok()?;
            // the formulas of the file (formulas/FILE.bas) go with its declaration, as `formula_blocks`
            if let (Some(ff), Json::Obj(items)) = (files.iter().find(|x| x.kind == "formulas" && x.name == f.name), &mut doc) {
                let blocks: Vec<Json> = basic_check::formula::blocks(&ff.text)
                    .0
                    .into_iter()
                    .map(|b| {
                        let mut o = vec![("name", jx::s(&b.name)), ("type", jx::s(&b.ty)), ("body", jx::s(&b.body))];
                        if let Some(g) = &b.group {
                            o.push(("group", jx::s(g)));
                        }
                        jx::obj(o)
                    })
                    .collect();
                items.push(("formula_blocks".to_string(), Json::Arr(blocks)));
            }
            Some((f.name.clone(), doc))
        })
        .collect()
}

/// The compile catalog the deployment will leave live (names decision 18): `cat` is the database's, and the declarations of the
/// project are put over it.  A file the project declares gets the declared fields, groups and computed fields added to (or
/// replacing the same name in) what the database already says of it - applying a declaration never drops a field, so the live
/// catalog after the promotion is exactly that union; a file it does not declare is untouched.
pub fn overlay(cat: &mut basic_check::Catalog, decls: &[(String, Json)]) {
    for (name, doc) in decls {
        let key = name.to_ascii_lowercase();
        let mut names = cat.files.remove(&key).unwrap_or_default();
        let mut det = cat.detail.remove(&key).unwrap_or_else(|| basic_check::FileDetail { name: name.clone(), ..Default::default() });
        let mut next = det.fields.values().map(|f| f.pos).max().unwrap_or(0);
        for (fj, group) in members(doc) {
            let Some(fname) = fj.str("name") else { continue };
            let lk = fname.to_ascii_lowercase();
            let ty = fj.str("type").unwrap_or("text").trim().to_ascii_lowercase();
            let is_ref = FieldType::parse(&ty).is_none();
            let refto = if is_ref { Some(decls.iter().find(|(n, _)| n.eq_ignore_ascii_case(&ty)).map_or(ty.clone(), |(n, _)| n.clone())) } else { None };
            let old = det.fields.get(&lk).cloned();
            let pos = match &old {
                Some(o) => o.pos,
                None => {
                    next += 1;
                    next
                }
            };
            det.fields.insert(
                lk.clone(),
                basic_check::FieldDetail {
                    name: old.as_ref().map_or_else(|| fname.to_string(), |o| o.name.clone()),
                    ty: if is_ref { "ref".to_string() } else { ty.clone() },
                    list: fj.boolean("list").unwrap_or(false) || group.is_some(),
                    group: group.map(str::to_string),
                    refto,
                    computed: false,
                    required: fj.boolean("required").unwrap_or(false),
                    pos,
                    protected: if fj.boolean("encrypted").unwrap_or(false) { Some("encrypted".to_string()) } else { old.and_then(|o| o.protected) },
                },
            );
            names.insert(lk);
            if let Some(g) = group {
                let gk = g.to_ascii_lowercase();
                names.insert(gk.clone());
                let e = det.groups.entry(gk).or_insert_with(|| (g.to_string(), Vec::new()));
                if !e.1.iter().any(|m| m.eq_ignore_ascii_case(fname)) {
                    e.1.push(fname.to_string());
                }
            }
        }
        let blocks: Vec<&Json> = doc.arr("formula_blocks").into_iter().flatten().collect();
        for cj in doc.arr("computed").into_iter().flatten() {
            let Some(cname) = cj.str("name") else { continue };
            let block = blocks.iter().find(|b| b.str("name").is_some_and(|n| n.eq_ignore_ascii_case(cname)));
            let lk = cname.to_ascii_lowercase();
            det.fields.entry(lk.clone()).or_insert_with(|| basic_check::FieldDetail {
                name: cname.to_string(),
                ty: cj.str("type").or_else(|| block.and_then(|b| b.str("type"))).unwrap_or("text").to_string(),
                computed: true,
                group: cj.str("group").or_else(|| block.and_then(|b| b.str("group"))).map(str::to_string),
                ..Default::default()
            });
            names.insert(lk);
        }
        cat.files.insert(key.clone(), names);
        cat.detail.insert(key, det);
    }
}

fn members<'a>(doc: &'a Json) -> Vec<(&'a Json, Option<&'a str>)> {
    let mut out = Vec::new();
    for f in doc.arr("fields").into_iter().flatten() {
        out.push((f, None));
    }
    for g in doc.arr("groups").into_iter().flatten() {
        let gname = g.str("name");
        for f in g.arr("fields").into_iter().flatten() {
            out.push((f, gname));
        }
    }
    out
}

fn refusal(file: &str, field: Option<&str>, count: u64, message: String) -> Refusal {
    Refusal { message, file: file.to_string(), field: field.map(str::to_string), count }
}

/// Applies the declarations; Ok is the number of changes made.
pub fn apply(cat: &Catalog, decls: &[(String, Json)], actor: &str, client: &str) -> Result<usize, Refusal> {
    run(cat, decls, actor, client, Mode::Apply, None).map(|r| r.0)
}

/// Why `apply_checked` made nothing: a declaration was refused, or the caller's gate refused the operations (its answer is carried).
pub enum Checked {
    Refused(Refusal),
    Gate(Json),
}

/// `apply`, with ONE worked-out list of operations (names table E5): `gate` sees exactly the operations the loop then applies, and an
/// `Err` from it (its Json is carried back) applies nothing.
pub fn apply_checked(cat: &Catalog, decls: &[(String, Json)], actor: &str, client: &str, gate: &mut dyn FnMut(&[Json]) -> Result<(), Json>) -> Result<usize, Checked> {
    let mut denied: Option<Json> = None;
    let r = run(
        cat,
        decls,
        actor,
        client,
        Mode::Apply,
        Some(&mut |ops: &[Json]| {
            gate(ops).map_err(|e| {
                denied = Some(e);
                refusal("", None, 0, "refused by the caller's gate".to_string())
            })
        }),
    );
    match (r, denied) {
        (_, Some(e)) => Err(Checked::Gate(e)),
        (Ok(r), None) => Ok(r.0),
        (Err(r), None) => Err(Checked::Refused(r)),
    }
}

/// What a deploy asks first: would applying these declarations be refused (a retype that makes stored values invalid)?  Nothing
/// is changed.
pub fn check(cat: &Catalog, decls: &[(String, Json)], actor: &str, client: &str) -> Result<(), Refusal> {
    run(cat, decls, actor, client, Mode::Check, None).map(|_| ())
}

/// The catalog operations applying these declarations would make, in the order `apply` makes them (for a look; a promotion's check
/// goes through `apply_checked`, which judges the very list it applies).  A change is emitted only when a field changes, so
/// declarations that match the catalog give none.  Nothing is changed.  A declaration that cannot be worked out is an error, never
/// an empty list.
pub fn ops(cat: &Catalog, decls: &[(String, Json)]) -> Result<Vec<Json>, Refusal> {
    run(cat, decls, "ops", "local", Mode::Ops, None).map(|r| r.1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Apply,
    Check,
    Ops,
}

fn run(cat: &Catalog, decls: &[(String, Json)], actor: &str, client: &str, mode: Mode, gate: Option<&mut dyn FnMut(&[Json]) -> Result<(), Refusal>>) -> Result<(usize, Vec<Json>), Refusal> {
    let check_only = mode == Mode::Check;
    let st = cat.state();
    let declared: Vec<String> = decls.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
    let mut creates: Vec<Json> = Vec::new();
    let mut defines: Vec<Json> = Vec::new();
    let mut retypes: Vec<(String, String, Json)> = Vec::new();
    let mut alters: Vec<Json> = Vec::new();
    let mut comps: Vec<Json> = Vec::new();
    for (name, doc) in decls {
        let existing = matches!(st.file(name), Ok(Some(_)));
        let file = match st.file(name) {
            Ok(Some(m)) => m.row.name.clone(),
            _ => name.clone(),
        };
        let meta = st.files.get(&file);
        let def = meta.and_then(|m| m.def.as_ref());
        if !existing {
            creates.push(jx::obj(vec![("op", jx::s("create_file")), ("file", jx::s(&file))]));
        }
        if let Some(d) = doc.str("description") {
            if def.map_or(true, |d0| d0.description != d) {
                alters.push(jx::obj(vec![("op", jx::s("describe_file")), ("file", jx::s(&file)), ("description", jx::s(d))]));
            }
        }
        // the computed fields: a formula each, from the declaration or from a block of formulas/FILE.bas (row formulas first: the
        // formulas that read their rows come after)
        let blocks: Vec<&Json> = doc.arr("formula_blocks").into_iter().flatten().collect();
        let mut cs: Vec<&Json> = doc.arr("computed").into_iter().flatten().collect();
        cs.sort_by_key(|c| c.str("group").is_none() && !blocks.iter().any(|b| b.str("name") == c.str("name") && b.str("group").is_some()));
        for cj in cs {
            let Some(cname) = cj.str("name") else { continue };
            let block = blocks.iter().find(|b| b.str("name").is_some_and(|n| n.eq_ignore_ascii_case(cname)));
            let Some(text) = cj.str("formula").or_else(|| block.and_then(|b| b.str("body"))) else {
                return Err(refusal(&file, Some(cname), 0, format!("{}.{} is declared computed and has no formula (formulas/{}.bas holds none by that name)", file, cname, name)));
            };
            let ty = cj.str("type").or_else(|| block.and_then(|b| b.str("type"))).unwrap_or("text");
            let group = cj.str("group").or_else(|| block.and_then(|b| b.str("group")));
            let stored = cj.boolean("stored").unwrap_or(false);
            let heavy = cj.boolean("heavy").unwrap_or(false);
            let mut comp = vec![("expr", jx::s(text)), ("mode", jx::s(if stored { "stored" } else { "virtual" }))];
            if heavy {
                comp.push(("heavy", Json::Bool(true)));
            }
            match def.and_then(|d| d.field(cname)) {
                None => {
                    let mut o = vec![("op", jx::s("define_field")), ("file", jx::s(&file)), ("name", jx::s(cname)), ("type", jx::s(ty)), ("computed", jx::obj(comp))];
                    if let Some(g) = group {
                        o.push(("group", jx::s(g)));
                        o.push(("list", Json::Bool(true)));
                    }
                    comps.push(jx::obj(o));
                }
                Some(cur) => {
                    if cur.computed.as_ref().is_some_and(|c| c.expr != text || c.heavy != heavy) {
                        comp.retain(|(k, _)| *k != "mode");
                        comps.push(jx::obj(vec![("op", jx::s("alter_field")), ("file", jx::s(&file)), ("name", jx::s(&cur.name)), ("computed", jx::obj(comp))]));
                    }
                }
            }
        }
        for (fj, group) in members(doc) {
            let Some(fname) = fj.str("name") else { continue };
            let ty = fj.str("type").unwrap_or("text").trim().to_ascii_lowercase();
            let parsed = FieldType::parse(&ty);
            let target = if parsed.is_none() {
                match st.file(&ty) {
                    Ok(Some(m)) => Some(m.row.name.clone()),
                    _ if declared.contains(&ty) => Some(ty.clone()),
                    _ => return Err(refusal(&file, Some(fname), 0, format!("{}.{} is declared as {}, which is not a type or a file", file, fname, ty))),
                }
            } else {
                None
            };
            let list = fj.boolean("list").unwrap_or(false);
            let allowed: Vec<String> = fj.arr("allowed").into_iter().flatten().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect();
            let flag = |k: &str| fj.boolean(k).unwrap_or(false);
            match def.and_then(|d| d.field(fname)) {
                None => {
                    let mut o = vec![("op", jx::s("define_field")), ("file", jx::s(&file)), ("name", jx::s(fname))];
                    match &target {
                        Some(t) => {
                            o.push(("type", jx::s("ref")));
                            o.push(("ref", jx::obj(vec![("file", jx::s(t)), ("reverse", jx::s(&format!("{}_{}", file, fname)))])));
                        }
                        None => o.push(("type", jx::s(&ty))),
                    }
                    for k in ["required", "unique", "indexed", "ci"] {
                        if flag(k) {
                            o.push((k, Json::Bool(true)));
                        }
                    }
                    if !allowed.is_empty() {
                        o.push(("allowed", jx::arr_s(allowed.iter().map(String::as_str))));
                    }
                    if let Some(p) = fj.str("pattern") {
                        o.push(("regex", jx::s(p)));
                    }
                    if let Some(h) = fj.str("heading") {
                        o.push(("heading", jx::s(h)));
                    }
                    if flag("encrypted") {
                        o.push(("encrypted", Json::Bool(true)));
                    }
                    if let Some(g) = group {
                        o.push(("group", jx::s(g)));
                    }
                    if list || group.is_some() {
                        o.push(("list", Json::Bool(true)));
                    }
                    defines.push(jx::obj(o));
                }
                Some(cur) => {
                    if let (Some(newty), false) = (&parsed, cur.is_ref()) {
                        if *newty != cur.ty {
                            let op = jx::obj(vec![("op", jx::s("retype_field")), ("file", jx::s(&file)), ("name", jx::s(&cur.name)), ("type", jx::s(&newty.name())), ("apply", Json::Bool(true))]);
                            retypes.push((file.clone(), cur.name.clone(), op));
                        }
                    }
                    let mut o: Vec<(&str, Json)> = Vec::new();
                    for (k, now) in [("required", cur.required), ("unique", cur.unique), ("indexed", cur.indexed), ("ci", cur.ci)] {
                        if fj.get(k).is_some() && flag(k) != now {
                            o.push((k, Json::Bool(flag(k))));
                        }
                    }
                    if fj.get("allowed").is_some() && allowed != cur.allowed {
                        o.push(("allowed", jx::arr_s(allowed.iter().map(String::as_str))));
                    }
                    if let Some(p) = fj.str("pattern") {
                        if cur.regex.as_deref() != Some(p) {
                            o.push(("regex", jx::s(p)));
                        }
                    }
                    if let Some(h) = fj.str("heading") {
                        if cur.heading.as_deref() != Some(h) {
                            o.push(("heading", jx::s(h)));
                        }
                    }
                    if flag("encrypted") && !(cur.pos != 0 && meta.is_some_and(|m| m.is_encrypted(cur.pos))) {
                        o.push(("encrypted", Json::Bool(true)));
                    }
                    if group.is_none() && fj.get("list").is_some() && list != (cur.shape != catalog::model::Shape::Single) {
                        o.push(("list", Json::Bool(list)));
                    }
                    if !o.is_empty() {
                        let mut all = vec![("op", jx::s("alter_field")), ("file", jx::s(&file)), ("name", jx::s(&cur.name))];
                        all.extend(o);
                        alters.push(jx::obj(all));
                    }
                }
            }
        }
    }
    if mode == Mode::Ops {
        return Ok((0, creates.iter().chain(&defines).chain(retypes.iter().map(|(_, _, o)| o)).chain(&alters).chain(&comps).cloned().collect()));
    }
    // the caller's gate judges the very list the loop below applies; a refusal makes nothing
    if let Some(g) = gate {
        let all: Vec<Json> = creates.iter().chain(&defines).chain(retypes.iter().map(|(_, _, o)| o)).chain(&alters).chain(&comps).cloned().collect();
        g(&all)?;
    }
    // a retype that would make stored values invalid is refused before anything is made
    for (file, field, op) in &retypes {
        let mut dry = op.clone();
        if let Json::Obj(m) = &mut dry {
            m.retain(|(k, _)| k != "apply");
            m.push(("apply".into(), Json::Bool(false)));
        }
        match cat.apply(actor, client, &dry) {
            Ok(r) => {
                let n = r.num("would_be_invalid").unwrap_or(0);
                if n > 0 {
                    let ex: Vec<String> = r.arr("examples").into_iter().flatten().filter_map(|x| if let Json::Str(s) = x { Some(s.clone()) } else { None }).collect();
                    return Err(refusal(
                        file,
                        Some(field),
                        n,
                        format!("{}.{} would become {} and {} record(s) hold a value that does not fit (for example {}): nothing was changed", file, field, r.str("to").unwrap_or("another type"), n, ex.join(", ")),
                    ));
                }
            }
            Err(e) => return Err(refusal(file, Some(field), 0, format!("{}.{}: {}", file, field, e))),
        }
    }
    if check_only {
        return Ok((0, Vec::new()));
    }
    let mut made = 0;
    for op in creates.iter().chain(&defines).chain(retypes.iter().map(|(_, _, o)| o)).chain(&alters).chain(&comps) {
        let (file, field) = (op.str("file").unwrap_or(""), op.str("name"));
        cat.apply(actor, client, op).map_err(|e| refusal(file, field, 0, format!("{}{}: {}", file, field.map(|f| format!(".{}", f)).unwrap_or_default(), e)))?;
        made += 1;
    }
    Ok((made, Vec::new()))
}
