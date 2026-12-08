// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The project explorer (W2a, D5): `GET /dbs/{db}/project/tree` - the live version of a database as one tree, and
//! `GET /dbs/{db}/project/uses?field=FILE.FIELD` - where a field is used.  Both are for a developer, read only, and
//! answer in the live version (what the people of the database use now).  Every entry is `{"kind", "name", "open"}`: `open` is the
//! page of the studio that opens it (`#/db/DB/...`), or, for what has no page of its own yet, the Project page with the node named
//! (`#/db/DB/project?node=KIND/NAME`).

use crate::dbs::DbHandle;
use crate::err::{ApiError, ApiResult};
use crate::paging;
use crate::Ctx;
use auth::jx::{self, Get};
use auth::Right;
use catalog::{FieldType, State};
use http::Response;
use programs::deploy::Loaded;
use programs::jobs;
use std::collections::BTreeMap;
use text::json::{self, Json};

/// A name in a studio address: everything but letters, digits and `-_.~` is written as `%XX`.
fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{:02X}", b));
        }
    }
    o
}

/// The live deployment and the catalog it runs against.
fn live(dbh: &DbHandle) -> ApiResult<(std::sync::Arc<Loaded>, std::sync::Arc<State>)> {
    let st = dbh.catalog_state()?;
    let l = dbh.programs.current(&dbh.db, st.version).map_err(|e| ApiError::internal(format!("programs: {}", e)))?;
    Ok((l, st))
}

/// What opens a thing that has no page of its own: the Project page, with the node named.
fn node_page(db: &str, kind: &str, name: &str) -> String {
    format!("#/db/{}/project?node={}/{}", enc(db), kind, enc(name))
}

fn node(kind: &str, name: &str, open: &str, extra: Vec<(&str, Json)>, children: Option<Vec<Json>>) -> Json {
    let mut m = vec![("kind", jx::s(kind)), ("name", jx::s(name)), ("open", jx::s(open))];
    m.extend(extra);
    if let Some(c) = children {
        m.push(("children", Json::Arr(c)));
    }
    jx::obj(m)
}

fn parsed(l: &Loaded, kind: &str) -> Vec<(String, Json)> {
    l.files.iter().filter(|f| f.kind == kind).filter_map(|f| json::parse(&f.text).ok().map(|j| (f.name.clone(), j))).collect()
}

// ---- the tree ------------------------------------------------------------------------------------------

/// The name a report's element goes by in the tree.
fn element_name(e: &Json) -> String {
    let cut = |s: &str| -> String { s.chars().take(40).collect() };
    if let Some(f) = e.str("field") {
        return f.to_string();
    }
    if let Some(t) = e.str("text") {
        return cut(t);
    }
    if let Some(f) = e.str("formula") {
        return cut(f);
    }
    if let Some(a) = e.get("aggregate") {
        return format!("{}({})", a.str("fn").unwrap_or("aggregate"), a.str("field").unwrap_or(""));
    }
    for k in ["chart", "line", "page"] {
        if e.get(k).is_some() {
            return k.to_string();
        }
    }
    "element".to_string()
}

fn band(db: &str, report: &str, name: &str, elements: Option<&Vec<Json>>) -> Json {
    let open = format!("#/db/{}/reports/{}", enc(db), enc(report));
    node("band", name, &open, vec![], Some(elements.map(|es| es.iter().map(|e| node("element", &element_name(e), &open, vec![], None)).collect()).unwrap_or_default()))
}

fn report_bands(db: &str, name: &str, r: &Json) -> Vec<Json> {
    let mut out = Vec::new();
    for key in ["report_header", "page_header"] {
        if let Some(a) = r.arr(key) {
            out.push(band(db, name, key, Some(a)));
        }
    }
    for (i, b) in r.arr("breaks").map(|v| v.as_slice()).unwrap_or(&[]).iter().enumerate() {
        let field = b.str("field").unwrap_or("");
        for side in ["header", "footer"] {
            if let Some(a) = b.arr(side) {
                out.push(band(db, name, &format!("break {} {} {}", i + 1, field, side), Some(a)));
            }
        }
    }
    if let Some(a) = r.arr("detail") {
        out.push(band(db, name, "detail", Some(a)));
    }
    for n in r.arr("nested").map(|v| v.as_slice()).unwrap_or(&[]) {
        out.push(band(db, name, &format!("nested {}", n.str("group").unwrap_or("")), n.arr("detail")));
    }
    for key in ["page_footer", "report_footer"] {
        if let Some(a) = r.arr(key) {
            out.push(band(db, name, key, Some(a)));
        }
    }
    out
}

/// The controls of a frozen form that have `parent` as their container, each with its own children.
fn control_nodes(all: &[Json], parent: Option<&str>, open: &str) -> Vec<Json> {
    all.iter()
        .filter(|c| c.str("parent") == parent)
        .map(|c| {
            let id = c.str("id").unwrap_or("");
            let kids = control_nodes(all, Some(id), open);
            node("control", id, open, vec![("type", jx::s(c.str("kind").unwrap_or("")))], if kids.is_empty() { None } else { Some(kids) })
        })
        .collect()
}

/// `GET /dbs/{db}/project/tree`.
pub fn get_project_tree(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let (l, st) = live(&dbh)?;
    let db = dbh.name.clone();
    let frozen: Vec<Json> = match l.frozen.as_deref().and_then(|t| json::parse(t).ok()) {
        Some(Json::Arr(a)) => a,
        _ => Vec::new(),
    };
    let apps = parsed(&l, "app");
    // the app that lists a form, a saved query, ...: its page opens them
    let listed = |key: &str, name: &str| -> Option<String> { apps.iter().find(|(_, a)| a.arr("menu").is_some_and(|m| m.iter().any(|e| e.str(key) == Some(name)))).map(|(an, _)| an.clone()) };

    // files: fields, refs, indexes - only the files the caller may read
    let mut files = Vec::new();
    for (name, meta) in &st.files {
        if !crate::facts::may(ctx.door(), &p, Right::Read, &dbh.name, name) {
            continue;
        }
        let page = format!("#/db/{}/f/{}", enc(&db), enc(name));
        let model = format!("#/db/{}/model", enc(&db));
        let mut kids = Vec::new();
        if let Some(def) = &meta.def {
            for f in &def.fields {
                if f.ty == FieldType::Ref {
                    let target = f.refspec.as_ref().map(|r| r.file.clone()).unwrap_or_default();
                    kids.push(node("ref", &f.name, &model, vec![("target", jx::s(&target))], None));
                } else {
                    kids.push(node("field", &f.name, &model, vec![("type", jx::s(type_word(&f.ty)))], None));
                }
            }
            for fid in def.indexes.keys() {
                if let Some(f) = def.field_by_id(*fid) {
                    kids.push(node("index", &f.name, &model, vec![], None));
                }
            }
        }
        files.push(node("file", &meta.row.name, &page, vec![], Some(kids)));
    }

    let forms: Vec<Json> = parsed(&l, "form")
        .iter()
        .map(|(name, _)| {
            let open = match listed("form", name) {
                Some(app) => format!("#/db/{}/apps/{}/f/{}", enc(&db), enc(&app), enc(name)),
                None => node_page(&db, "form", name),
            };
            let fr = frozen.iter().find(|f| f.str("name") == Some(name.as_str()));
            let kids: Vec<Json> = match fr {
                Some(f) if f.arr("controls").is_some() => control_nodes(f.arr("controls").map(|v| v.as_slice()).unwrap_or(&[]), None, &open),
                Some(f) => f.arr("fields").map(|a| a.iter().map(|x| node("control", x.str("key").unwrap_or(""), &open, vec![("type", jx::s("field"))], None)).collect()).unwrap_or_default(),
                None => Vec::new(),
            };
            node("form", name, &open, vec![], Some(kids))
        })
        .collect();

    let reports: Vec<Json> = parsed(&l, "report").iter().map(|(name, r)| node("report", name, &format!("#/db/{}/reports/{}", enc(&db), enc(name)), vec![], Some(report_bands(&db, name, r)))).collect();

    let queries: Vec<Json> = parsed(&l, "query")
        .iter()
        .map(|(name, _)| {
            let open = match listed("query", name) {
                Some(app) => format!("#/db/{}/apps/{}/q/{}", enc(&db), enc(&app), enc(name)),
                None => node_page(&db, "query", name),
            };
            node("query", name, &open, vec![], None)
        })
        .collect();

    let dashboards: Vec<Json> = parsed(&l, "dashboard")
        .iter()
        .map(|(name, d)| {
            let open = format!("#/db/{}/dashboards/{}", enc(&db), enc(name));
            let tiles: Vec<Json> = d.arr("tiles").map(|a| a.iter().map(|t| node("tile", t.str("title").or_else(|| t.str("query")).unwrap_or("tile"), &open, vec![("query", t.str("query").map_or(Json::Null, jx::s))], None)).collect()).unwrap_or_default();
            node("dashboard", name, &open, vec![], Some(tiles))
        })
        .collect();

    let sources = crate::progs::sources_of(&dbh, l.version)?;
    let programs: Vec<Json> = l
        .infos
        .values()
        .map(|i| {
            let page = node_page(&db, "program", &i.name);
            // the routines the source declares: each a node that opens the program at that routine
            let routines: Vec<Json> = sources.get(&i.name).map(|s| routines_of(s)).unwrap_or_default().iter().map(|(kind, r)| node("routine", r, &format!("{}&routine={}", page, enc(r)), vec![("type", jx::s(kind))], None)).collect();
            node("program", &i.name, &page, vec![("routine", jx::s(i.kind))], if routines.is_empty() { None } else { Some(routines) })
        })
        .collect();

    let apps_out: Vec<Json> = apps
        .iter()
        .map(|(name, a)| {
            let open = format!("#/db/{}/apps/{}", enc(&db), enc(name));
            let entries: Vec<Json> = a
                .arr("menu")
                .map(|m| {
                    m.iter()
                        .map(|e| {
                            let (ty, target) = ["form", "query", "report", "dashboard"].iter().find_map(|k| e.str(k).map(|v| (*k, v.to_string()))).unwrap_or(("", String::new()));
                            node("menu", e.str("label").unwrap_or(""), &open, vec![("type", jx::s(ty)), ("target", jx::s(&target))], None)
                        })
                        .collect()
                })
                .unwrap_or_default();
            node("app", name, &open, vec![], Some(entries))
        })
        .collect();

    let jobs_out: Vec<Json> = jobs::list(dbh.db.store().as_ref()).map_err(ApiError::internal)?.iter().map(|j| node("job", &j.id, &node_page(&db, "job", &j.id), vec![("program", jx::s(&j.program))], None)).collect();
    let diagrams: Vec<Json> = parsed(&l, "diagram").iter().map(|(name, _)| node("diagram", name, &format!("#/db/{}/model", enc(&db)), vec![], None)).collect();
    let fragments: Vec<Json> = parsed(&l, "fragment").iter().map(|(name, _)| node("fragment", name, &node_page(&db, "fragment", name), vec![], None)).collect();

    let group = |kind: &str, kids: Vec<Json>| node(kind, kind, &format!("#/db/{}/project", enc(&db)), vec![], Some(kids));
    let nodes = vec![
        group("files", files),
        group("forms", forms),
        group("reports", reports),
        group("queries", queries),
        group("dashboards", dashboards),
        group("programs", programs),
        group("apps", apps_out),
        group("jobs", jobs_out),
        group("diagrams", diagrams),
        group("fragments", fragments),
    ];
    Ok(Response::new(200).json(jx::obj(vec![("db", jx::s(&db)), ("version", jx::n(l.version)), ("nodes", Json::Arr(nodes))]).to_text()))
}

/// The routines a program's source declares: (`subroutine` or `function`, name), in order, found at the start of a line.
fn routines_of(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in src.lines() {
        let mut w = line.split_whitespace();
        let (Some(first), Some(second)) = (w.next(), w.next()) else { continue };
        let kind = first.to_ascii_lowercase();
        if kind == "subroutine" || kind == "function" {
            let name: String = second.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '%')).collect();
            if !name.is_empty() {
                out.push((kind, name));
            }
        }
    }
    out
}

/// The type of a field in one word, as the tree names it.
pub(crate) fn type_word(t: &FieldType) -> &'static str {
    match t {
        FieldType::Text | FieldType::Auto => "text",
        FieldType::Number(_) => "number",
        FieldType::Integer => "integer",
        FieldType::Date => "date",
        FieldType::Time => "time",
        FieldType::DateTime => "datetime",
        FieldType::Boolean => "boolean",
        FieldType::Binary => "binary",
        FieldType::Ref => "ref",
    }
}

// ---- the diff of a candidate (W2b, B3) -------------------------------------------------------------------

/// One control of a form or fragment file, as the diff sees it: where it sits and what it says without its children.
struct DiffCtl {
    id: String,
    parent: Option<String>,
    /// The control's own members (not `controls`), with every object's members in key order.
    says: String,
}

/// The same value written with every object's members in key order, so two files that differ only in the order of members agree.
fn canon(j: &Json) -> String {
    match j {
        Json::Obj(ms) => {
            let mut v: Vec<&(String, Json)> = ms.iter().collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            let mut o = String::from("{");
            for (i, (k, x)) in v.iter().enumerate() {
                if i > 0 {
                    o.push(',');
                }
                json::write_string(&mut o, k);
                o.push(':');
                o.push_str(&canon(x));
            }
            o.push('}');
            o
        }
        Json::Arr(a) => format!("[{}]", a.iter().map(canon).collect::<Vec<_>>().join(",")),
        other => other.to_text(),
    }
}

fn collect_controls(list: &[Json], parent: Option<&str>, out: &mut Vec<DiffCtl>) {
    for c in list {
        let id = c.str("id").unwrap_or("").to_string();
        let own = match c {
            Json::Obj(ms) => Json::Obj(ms.iter().filter(|(k, _)| k != "controls").cloned().collect()),
            other => other.clone(),
        };
        out.push(DiffCtl { id: id.clone(), parent: parent.map(str::to_string), says: canon(&own) });
        if let Some(kids) = c.arr("controls") {
            collect_controls(kids, Some(&id), out);
        }
    }
}

/// The controls of a form or fragment file in order, depth first.  A form still written with `sections` has one control for each field,
/// named by the field.  A file that holds no controls (a query, an app, ...) has none.
fn controls_of(j: &Json) -> Vec<DiffCtl> {
    let mut out = Vec::new();
    if let Some(cs) = j.arr("controls") {
        collect_controls(cs, None, &mut out);
    } else if let Some(ss) = j.arr("sections") {
        for s in ss {
            for f in s.arr("fields").map(|v| v.as_slice()).unwrap_or(&[]) {
                let name = match f {
                    Json::Str(n) => n.clone(),
                    o => ["name", "field", "path"].iter().find_map(|k| o.str(k)).unwrap_or("").to_string(),
                };
                out.push(DiffCtl { id: name.to_ascii_lowercase(), parent: None, says: canon(f) });
            }
        }
    }
    out
}

/// The ids of `a` that are not in the longest common subsequence of `a` and `b` (the ones that were moved when the order differs).
fn out_of_order(a: &[&str], b: &[&str]) -> Vec<String> {
    let (n, m) = (a.len(), b.len());
    let mut t = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for k in (0..m).rev() {
            t[i][k] = if a[i] == b[k] { t[i + 1][k + 1] + 1 } else { t[i + 1][k].max(t[i][k + 1]) };
        }
    }
    let (mut i, mut k) = (0, 0);
    let mut kept = std::collections::BTreeSet::new();
    while i < n && k < m {
        if a[i] == b[k] {
            kept.insert(a[i]);
            i += 1;
            k += 1;
        } else if t[i + 1][k] >= t[i][k + 1] {
            i += 1;
        } else {
            k += 1;
        }
    }
    a.iter().filter(|x| !kept.contains(*x)).map(|x| x.to_string()).collect()
}

/// `{added, removed, changed}` of the controls of `new` against `old` (None: the file is new), by control id.  A control that has
/// another parent, or another place among the controls both versions have under the same parent, is `changed`.
fn diff_controls(old: Option<&Json>, new: &Json) -> Json {
    let mine = controls_of(new);
    let theirs = old.map(controls_of).unwrap_or_default();
    let by_id = |v: &[DiffCtl]| -> BTreeMap<String, usize> { v.iter().enumerate().map(|(i, c)| (c.id.clone(), i)).collect() };
    let (om, nm) = (by_id(&theirs), by_id(&mine));
    let mut added: Vec<String> = mine.iter().filter(|c| !om.contains_key(&c.id)).map(|c| c.id.clone()).collect();
    let mut removed: Vec<String> = theirs.iter().filter(|c| !nm.contains_key(&c.id)).map(|c| c.id.clone()).collect();
    let mut changed: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for c in &mine {
        if let Some(&oi) = om.get(&c.id) {
            let o = &theirs[oi];
            if o.parent != c.parent || o.says != c.says {
                changed.insert(c.id.clone());
            }
        }
    }
    // the order among the controls that both versions keep under one parent
    let mut parents: Vec<Option<String>> = mine.iter().map(|c| c.parent.clone()).collect();
    parents.sort();
    parents.dedup();
    for p in parents {
        let keep = |v: &[DiffCtl], other: &BTreeMap<String, usize>, o: &[DiffCtl]| -> Vec<String> { v.iter().filter(|c| c.parent == p && other.get(&c.id).is_some_and(|&i| o[i].parent == p)).map(|c| c.id.clone()).collect() };
        let (a, b) = (keep(&theirs, &nm, &mine), keep(&mine, &om, &theirs));
        let (ar, br): (Vec<&str>, Vec<&str>) = (a.iter().map(String::as_str).collect(), b.iter().map(String::as_str).collect());
        changed.extend(out_of_order(&ar, &br));
    }
    added.dedup();
    removed.dedup();
    let list = |v: Vec<String>| Json::Arr(v.into_iter().map(Json::Str).collect());
    jx::obj(vec![("added", list(added)), ("removed", list(removed)), ("changed", list(changed.into_iter().collect()))])
}

/// `POST /dbs/{db}/project/diff` `{"files": {PATH: TEXT}}`: per file, the controls added, removed and changed against the live
/// version, by control id.  Reads only; nothing is stored.
pub fn post_project_diff(ctx: &mut Ctx) -> ApiResult<Response> {
    let dbh = ctx.dbh()?.clone();
    let b = ctx.json_body()?;
    let Some(Json::Obj(files)) = b.get("files") else {
        return Err(ApiError::bad("The files member must be an object of paths and texts. Send {\"files\": {\"forms/orders.form.json\": \"text\"}}.").with("field", jx::s("files")));
    };
    if files.len() > limits::PROJECT_FILES_PER_DEPLOYMENT {
        return Err(ApiError::bad(format!("A diff takes at most {} project files. Send fewer files.", limits::PROJECT_FILES_PER_DEPLOYMENT)).with("field", jx::s("files")));
    }
    let (l, _) = live(&dbh)?;
    let mut out: Vec<(String, Json)> = Vec::new();
    for (path, v) in files {
        let Json::Str(text) = v else {
            return Err(ApiError::bad("The text of a project file must be a string. Send each file as text.").with("file", jx::s(path)));
        };
        let (kind, name) = programs::deploy::classify_project_path(path).map_err(|(_, msg)| ApiError::bad(msg).with("file", jx::s(path)))?;
        let new = json::parse(text).map_err(|e| ApiError::bad(format!("The file {} is not valid JSON: {}. Correct it and send it again.", path, e)).with("file", jx::s(path)))?;
        let old = l.files.iter().find(|f| f.kind == kind && f.name == name).and_then(|f| json::parse(&f.text).ok());
        out.push((path.clone(), diff_controls(old.as_ref(), &new)));
    }
    Ok(Response::new(200).json(Json::Obj(vec![("files".to_string(), Json::Obj(out))]).to_text()))
}

// ---- where a field is used --------------------------------------------------------------------------------

/// The words of a text, upper case: letters, digits, `_`, `$` and `%` make a word; anything else ends it (the dot too, so
/// `customer.name` is the words CUSTOMER and NAME, next to each other).  Text in single or double quotes is left out when `bare`.
fn words(text: &str, bare: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in text.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        if bare && (c == '\'' || c == '"') {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            quote = Some(c);
            continue;
        }
        if c.is_alphanumeric() || matches!(c, '_' | '$' | '%') {
            cur.extend(c.to_uppercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The words inside `{...}` of a text (a report's `{COLUMN}` and `{sum(COLUMN)}`).
fn braced_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else { break };
        out.extend(words(&after[..j], false));
        rest = &after[j + 1..];
    }
    out
}

/// The words a JSON value names fields by: the strings under the keys that hold a column, a field or a formula, and the words
/// in braces of a text.
fn named_words(j: &Json, out: &mut Vec<String>) {
    const KEYS: &[&str] = &["field", "column", "columns", "x", "y", "series_by", "formula", "expr", "group", "when", "where", "where_fixed", "sentence", "path", "by", "fields"];
    match j {
        Json::Obj(ms) => {
            for (k, v) in ms {
                if k == "text" {
                    if let Json::Str(s) = v {
                        out.extend(braced_words(s));
                    }
                } else if KEYS.contains(&k.as_str()) {
                    strings(v, out);
                } else {
                    named_words(v, out);
                }
            }
        }
        Json::Arr(a) => a.iter().for_each(|x| named_words(x, out)),
        _ => {}
    }
}

fn strings(j: &Json, out: &mut Vec<String>) {
    match j {
        Json::Str(s) => out.extend(words(s, true)),
        Json::Arr(a) => a.iter().for_each(|x| strings(x, out)),
        Json::Obj(ms) => ms.iter().for_each(|(_, v)| strings(v, out)),
        _ => {}
    }
}

/// Whether the words name `field` of `file` for something that reads `read_file`: the field by its name, or through a ref of
/// `read_file` that leads to `file` (the words `REF` and `FIELD` next to each other).
fn names_field(st: &State, toks: &[String], read_file: Option<&str>, file: &str, field: &str) -> bool {
    let Some(read) = read_file else { return false };
    let up = field.to_ascii_uppercase();
    if read.eq_ignore_ascii_case(file) && toks.iter().any(|t| *t == up) {
        return true;
    }
    let Some(def) = st.files.get(read).and_then(|m| m.def.as_ref()) else { return false };
    def.fields.iter().filter(|f| f.refspec.as_ref().is_some_and(|r| r.file.eq_ignore_ascii_case(file))).any(|r| {
        let rn = r.name.to_ascii_uppercase();
        toks.windows(2).any(|w| w[0] == rn && w[1] == up)
    })
}

/// The file a saved query reads: its tree's file, or the first word of its sentence that is a file of the catalog.
fn query_file(st: &State, q: &Json) -> Option<String> {
    if let Some(f) = q.get("tree").and_then(|t| t.str("file")) {
        return Some(f.to_string());
    }
    let s = q.str("sentence")?;
    words(s, true).iter().find_map(|w| st.files.keys().find(|k| k.eq_ignore_ascii_case(w)).cloned())
}

/// `GET /dbs/{db}/project/uses?field=FILE.FIELD`: the forms, reports, saved queries, dashboards, programs and formulas of the live
/// version that name the field.
pub fn get_project_uses(ctx: &mut Ctx) -> ApiResult<Response> {
    let (dbh, p) = (ctx.dbh()?.clone(), ctx.principal()?.clone());
    let spec = ctx.req.query_param("field").ok_or_else(|| ApiError::bad("Say which field: field=FILE.FIELD, for example field=ORDERS.STATUS.").with("field", jx::s("field")))?;
    let Some((file_in, field_in)) = spec.rsplit_once('.').filter(|(f, n)| !f.is_empty() && !n.is_empty()) else {
        return Err(ApiError::bad("The field is written FILE.FIELD, for example ORDERS.STATUS. Send it that way.").with("field", jx::s("field")));
    };
    let (l, st) = live(&dbh)?;
    let meta = match st.file(file_in) {
        Ok(Some(m)) => m,
        _ => return Err(ApiError::new(404, "file.not_found", "There is no such file in this database.").with("file", jx::s(file_in))),
    };
    let file = meta.row.name.clone();
    // a developer whose grant does not reach the file may not ask where its fields are used
    crate::facts::ask(ctx.door(), &p, auth::authz::Privilege::FileRead, &auth::authz::Object::db(&dbh.name).file(&file)).map_err(|d| ApiError::from(d.says("Your grant does not reach this file, so where its fields are used is not shown to you.")))?;
    let Some(fd) = meta.def.as_ref().and_then(|d| d.field(field_in)) else {
        return Err(ApiError::new(422, "field.unknown", format!("The file {} has no field {}.", file, field_in)).with("field", jx::s(field_in)));
    };
    let field = fd.name.clone();
    let db = dbh.name.clone();
    let up = field.to_ascii_uppercase();
    let mut items: Vec<Json> = Vec::new();
    let mut add = |kind: &str, name: &str, open: String, via: Option<String>| {
        let mut m = vec![("kind", jx::s(kind)), ("name", jx::s(name)), ("open", jx::s(&open))];
        if let Some(v) = via {
            m.push(("via", jx::s(&v)));
        }
        items.push(jx::obj(m));
    };
    let apps = parsed(&l, "app");
    let listed = |key: &str, name: &str| -> Option<String> { apps.iter().find(|(_, a)| a.arr("menu").is_some_and(|m| m.iter().any(|e| e.str(key) == Some(name)))).map(|(an, _)| an.clone()) };

    // forms: a control that shows it (or a section's field), and the row scope and rules that read it
    let frozen: Vec<Json> = match l.frozen.as_deref().and_then(|t| json::parse(t).ok()) {
        Some(Json::Arr(a)) => a,
        _ => Vec::new(),
    };
    let form_files = parsed(&l, "form");
    for fr in &frozen {
        let name = fr.str("name").unwrap_or("");
        let fields = fr.arr("fields").map(|v| v.as_slice()).unwrap_or(&[]);
        let shows = |f: &Json| -> bool {
            (f.str("file") == Some(file.as_str()) && f.str("name").is_some_and(|n| n.eq_ignore_ascii_case(&field))) || f.arr("path").is_some_and(|hs| hs.iter().any(|h| h.str("file") == Some(file.as_str()) && h.str("name").is_some_and(|n| n.eq_ignore_ascii_case(&field))))
        };
        let mut via: Vec<String> = Vec::new();
        match fr.arr("controls") {
            Some(cs) => {
                for c in cs {
                    let mut idx: Vec<usize> = Vec::new();
                    if let Some(b) = c.get("bind") {
                        if let Some(Json::Num(n)) = b.get("field").or_else(|| b.get("ref")) {
                            idx.extend(n.parse::<usize>().ok());
                        }
                        if let Some(a) = b.arr("fields") {
                            idx.extend(a.iter().filter_map(|x| if let Json::Num(n) = x { n.parse::<usize>().ok() } else { None }));
                        }
                    }
                    if idx.iter().any(|i| fields.get(*i).is_some_and(shows)) {
                        via.push(format!("control {}", c.str("id").unwrap_or("")));
                    }
                }
            }
            None => {
                if fields.iter().any(shows) {
                    via.push("section".to_string());
                }
            }
        }
        // the form's own file: its row scope and rules read fields by name
        let ff = form_files.iter().find(|(n, _)| n == name).map(|(_, j)| j);
        if fr.str("file").is_some_and(|f| f.eq_ignore_ascii_case(&file)) {
            if let Some(j) = ff {
                let mut toks = Vec::new();
                for key in ["where", "rules"] {
                    if let Some(v) = j.get(key) {
                        named_words(&Json::Obj(vec![(key.to_string(), v.clone())]), &mut toks);
                    }
                }
                if toks.contains(&up) {
                    via.push("row scope or rule".to_string());
                }
            }
        }
        if !via.is_empty() {
            let open = match listed("form", name) {
                Some(app) => format!("#/db/{}/apps/{}/f/{}", enc(&db), enc(&app), enc(name)),
                None => node_page(&db, "form", name),
            };
            add("form", name, open, Some(via.join(", ")));
        }
    }

    // saved queries
    let queries = parsed(&l, "query");
    let mut query_files: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (name, q) in &queries {
        let qf = query_file(&st, q);
        query_files.insert(name.clone(), qf.clone());
        let mut toks = Vec::new();
        named_words(q, &mut toks);
        if names_field(&st, &toks, qf.as_deref(), &file, &field) {
            let open = match listed("query", name) {
                Some(app) => format!("#/db/{}/apps/{}/q/{}", enc(&db), enc(&app), enc(name)),
                None => node_page(&db, "query", name),
            };
            add("query", name, open, None);
        }
    }

    // reports: the columns of the query (or tree) they read
    for (name, r) in parsed(&l, "report") {
        let rf = match r.get("data") {
            Some(d) if d.str("query").is_some() => d.str("query").and_then(|q| query_files.get(q).cloned().flatten()),
            Some(d) => d.get("tree").and_then(|t| t.str("file")).map(str::to_string),
            None => None,
        };
        let mut toks = Vec::new();
        named_words(&r, &mut toks);
        if names_field(&st, &toks, rf.as_deref(), &file, &field) {
            add("report", &name, format!("#/db/{}/reports/{}", enc(&db), enc(&name)), None);
        }
    }

    // dashboards: the columns their tiles name, of the query each tile runs
    for (name, d) in parsed(&l, "dashboard") {
        let mut hit = false;
        for t in d.arr("tiles").map(|v| v.as_slice()).unwrap_or(&[]) {
            let qf = t.str("query").and_then(|q| query_files.get(q).cloned().flatten());
            let mut toks = Vec::new();
            for (key, sub) in [("chart", &["x", "y", "series_by"][..]), ("figure", &["column"][..]), ("table", &["columns"][..])] {
                if let Some(c) = t.get(key) {
                    for k in sub {
                        if let Some(v) = c.get(k) {
                            strings(v, &mut toks);
                        }
                    }
                }
            }
            hit = hit || names_field(&st, &toks, qf.as_deref(), &file, &field);
        }
        if hit {
            add("dashboard", &name, format!("#/db/{}/dashboards/{}", enc(&db), enc(&name)), None);
        }
    }

    // programs that name both the file and the field
    let sources = crate::progs::sources_of(&dbh, l.version)?;    let file_up = file.to_ascii_uppercase();
    for (name, src) in &sources {
        let toks = words(src, false);
        if toks.contains(&up) && toks.contains(&file_up) {
            add("program", name, node_page(&db, "program", name), None);
        }
    }

    // formulas: the project's formulas of the file, and the computed fields of the catalog that read it
    for f in l.files.iter().filter(|f| f.kind == "formulas" && f.name.eq_ignore_ascii_case(&file)) {
        if words(&f.text, false).contains(&up) {
            add("formula", &f.name, node_page(&db, "formulas", &f.name), None);
        }
    }
    if let Some(def) = &meta.def {
        for c in def.fields.iter().filter(|c| c.computed.as_ref().is_some_and(|x| words(&x.expr, true).contains(&up)) && !c.name.eq_ignore_ascii_case(&field)) {
            add("formula", &format!("{}.{}", file, c.name), format!("#/db/{}/model", enc(&db)), Some("computed field".to_string()));
        }
    }

    let req = paging::page_req(ctx)?;
    let (page, next) = paging::slice(&req, items)?;
    Ok(paging::respond_with(ctx, page, next, vec![("field", jx::s(&format!("{}.{}", file, field))), ("version", jx::n(l.version))]))
}
