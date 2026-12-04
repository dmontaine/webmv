// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog as JSON for people, programs and AI assistants: a JSON Schema per file, the
//! relationships with their reverse names, indexes, and the database time zone. A file with no
//! definition is described by its name alone (its fields are positions).

use crate::jx;
use crate::model::{FieldDef, Shape};
use crate::state::{FileMeta, State};
use crate::value::FieldType;
use text::json::Json;

fn scalar_schema(f: &FieldDef) -> Json {
    let mut v: Vec<(&str, Json)> = match &f.ty {
        FieldType::Number(_) => vec![("type", jx::s("number"))],
        FieldType::Integer => vec![("type", jx::s("integer"))],
        FieldType::Boolean => vec![("type", jx::s("boolean"))],
        FieldType::Date => vec![("type", jx::s("string")), ("format", jx::s("date"))],
        FieldType::Time => vec![("type", jx::s("string")), ("format", jx::s("time"))],
        FieldType::DateTime => vec![("type", jx::s("string")), ("format", jx::s("date-time"))],
        _ => vec![("type", jx::s("string"))],
    };
    if !f.allowed.is_empty() {
        v.push(("enum", jx::arr_s(f.allowed.iter().map(|s| s.as_str()))));
    }
    if let Some(r) = &f.regex {
        v.push(("pattern", jx::s(r)));
    }
    jx::obj(v)
}

pub fn field_json(f: &FieldDef, meta: &FileMeta, st: &State) -> Json {
    let mut schema = scalar_schema(f);
    schema = match f.shape {
        Shape::Single => schema,
        Shape::Multi => jx::obj(vec![("type", jx::s("array")), ("items", schema)]),
        Shape::Multi2 => jx::obj(vec![("type", jx::s("array")), ("items", jx::obj(vec![("type", jx::s("array")), ("items", schema)]))]),
    };
    let mut items: Vec<(&str, Json)> = vec![
        ("name", jx::s(&f.name)),
        ("id", jx::n(f.id as u64)),
        ("position", jx::n(f.pos as u64)),
        ("type", jx::s(&f.ty.name())),
        ("shape", jx::s(f.shape.name())),
        ("description", jx::s(&f.description)),
        ("heading", jx::s(&f.heading())),
        ("checked", jx::b(f.checked)),
        ("required", jx::b(f.required)),
        ("unique", jx::b(f.unique)),
        ("case_insensitive", jx::b(f.ci)),
        ("natural", jx::b(f.natural)),
        ("sensitive", jx::b(f.sensitive || meta.row.sensitive)),
        ("encrypted", jx::b(meta.is_encrypted(f.pos))),
        ("schema", schema),
    ];
    // how a person sees the values (names table M10, clarification 4): metadata on the field's own object; values stay canonical
    if let Some(c) = &f.currency {
        items.push(("currency", jx::s(c)));
    }
    if let Some(c) = &f.currency_field {
        items.push(("currency_field", jx::s(c)));
    }
    if let Some(c) = &f.computed {
        items.push(("computed", c.to_json()));
        // what a reader of the catalog needs without reading the formula: where the value lives, whether it reads the clock, whether
        // a person marked it costly
        // (from the formula's own text: `volatile` when it reads the clock, `heavy` when it follows a ref or walks a group - or
        // when a person marked it)
        let built = st.built(&meta.row.name, f.id).and_then(|b| b.ok());
        let volatile = built.as_ref().is_some_and(|b| b.volatile);
        // `heavy` is the DECLARED mark only - what takes a heavy slot (selfconfig names N5); `heavy_suggested` is the
        // inference from the formula's text, shown and never acted on
        let suggested = built.as_ref().is_some_and(|b| b.heavy);
        items.push(("stored", jx::b(c.stored)));
        items.push(("volatile", jx::b(volatile)));
        items.push(("heavy", jx::b(c.heavy)));
        items.push(("heavy_suggested", jx::b(suggested)));
    }
    if let Some(g) = &f.group {
        items.push(("group", jx::s(g)));
    }
    if let Some(r) = &f.refspec {
        items.push((
            "ref",
            jx::obj(vec![
                ("file", jx::s(&r.file)),
                ("key", jx::arr_s(r.key.iter().map(|s| s.as_str()))),
                ("via", jx::arr_s(r.via.iter().map(|s| s.as_str()))),
                ("reverse", jx::s(&r.reverse)),
            ]),
        ));
    }
    if let Some(def) = &meta.def {
        if let Some(st) = def.indexes.get(&f.id) {
            items.push(("index", jx::s(st.name())));
        }
    }
    let _ = st;
    jx::obj(items)
}

/// The whole catalog as the caller may see it: `visible` says which files may be described and
/// `show_field` which fields (a masked field is described but its allowed values are not).
pub fn describe(st: &State, visible: &dyn Fn(&str) -> bool) -> Json {
    let mut files = Vec::new();
    for (name, m) in &st.files {
        if !visible(name) {
            continue;
        }
        let mut items: Vec<(&str, Json)> = vec![
            ("name", jx::s(name)),
            ("keyspace", jx::n(m.row.ks as u64)),
            ("sensitive", jx::b(m.row.sensitive)),
            ("defined", jx::b(m.def.is_some())),
        ];
        if let Some(d) = &m.def {
            items.push(("description", jx::s(&d.description)));
            items.push(("id", jx::obj(vec![("name", jx::s(d.id_name.as_deref().unwrap_or("ID"))), ("type", jx::s(&d.id_type.name()))])));
            let props: Vec<(String, Json)> = d.fields.iter().map(|f| (f.name.clone(), scalar_or_array(f))).collect();
            items.push((
                "schema",
                jx::obj(vec![
                    ("$schema", jx::s("https://json-schema.org/draft/2020-12/schema")),
                    ("title", jx::s(name)),
                    ("type", jx::s("object")),
                    ("properties", Json::Obj(props)),
                    ("required", jx::arr_s(d.fields.iter().filter(|f| f.required).map(|f| f.name.as_str()))),
                ]),
            ));
            items.push(("fields", Json::Arr(d.fields.iter().map(|f| field_json(f, m, st)).collect())));
            let rels: Vec<Json> = d
                .fields
                .iter()
                .filter_map(|f| {
                    let r = f.refspec.as_ref()?;
                    Some(jx::obj(vec![
                        ("name", jx::s(&f.name)),
                        ("from", jx::s(name)),
                        ("to", jx::s(&r.file)),
                        ("reverse", jx::s(&r.reverse)),
                        ("cardinality", jx::s(if f.shape == Shape::Single { "many-to-one" } else { "many-to-many" })),
                        ("by", jx::s(&if r.key.is_empty() { "id".to_string() } else { r.key.join(", ") })),
                        ("checked", jx::b(f.checked)),
                    ]))
                })
                .collect();
            items.push(("relationships", Json::Arr(rels)));
            let groups: Vec<Json> = d.groups.iter().map(|g| jx::obj(vec![("name", jx::s(&g.name)), ("members", jx::arr_s(d.group_members(&g.name).iter().map(|f| f.name.as_str())))])).collect();
            items.push(("groups", Json::Arr(groups)));
        }
        let revs: Vec<Json> = st
            .reverse_of(name)
            .iter()
            .map(|r| jx::obj(vec![("name", jx::s(&r.name)), ("from", jx::s(&r.file)), ("field", jx::s(&st.field_of(&r.file, r.field_id).map(|f| f.name.clone()).unwrap_or_default())), ("cardinality", jx::s("one-to-many"))]))
            .collect();
        items.push(("reverse_relationships", Json::Arr(revs)));
        files.push(jx::obj(items));
    }
    jx::obj(vec![("time_zone", jx::s(&st.tz.name())), ("files", Json::Arr(files)), ("same_key_sets", Json::Arr(same_key_sets(st, visible, None)))])
}

/// The same-key sets as `describe` tells them, `{name, members: [{file, as, by}]}`: only to a caller who may read every member (nothing
/// partial); with `file`, only the sets that file belongs to.
pub fn same_key_sets(st: &State, visible: &dyn Fn(&str) -> bool, file: Option<&str>) -> Vec<Json> {
    st.same_key
        .values()
        .filter(|set| set.members.iter().all(|m| visible(&m.file)))
        .filter(|set| file.is_none_or(|f| set.member(f).is_some()))
        .map(|set| {
            let members: Vec<Json> = set
                .members
                .iter()
                .map(|m| {
                    let by = m.by.and_then(|id| st.field_of(&m.file, id)).map(|f| f.name.clone()).unwrap_or_else(|| "id".to_string());
                    jx::obj(vec![("file", jx::s(&m.file)), ("as", jx::s(&m.name)), ("by", jx::s(&by))])
                })
                .collect();
            jx::obj(vec![("name", jx::s(&set.name)), ("members", Json::Arr(members))])
        })
        .collect()
}

fn scalar_or_array(f: &FieldDef) -> Json {
    let s = scalar_schema(f);
    match f.shape {
        Shape::Single => s,
        Shape::Multi => jx::obj(vec![("type", jx::s("array")), ("items", s)]),
        Shape::Multi2 => jx::obj(vec![("type", jx::s("array")), ("items", jx::obj(vec![("type", jx::s("array")), ("items", s)]))]),
    }
}
