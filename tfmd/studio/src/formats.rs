// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The file formats of a project (studio API section 2), each described ONCE, here, as a value of
//! `Ty`.  The JSON Schema (draft 2020-12) served at `/api/v1/schemas/{kind}-1.json` is generated
//! from that description and so is the structural validator, so the two cannot drift; a test
//! checks it anyway with a small JSON Schema checker of its own.
//!
//! Only the SHAPE of a file is here.  What needs the catalog or the other files of the project
//! (a form's file and fields, a handler's signature, a rule's fields) is in `check`.

use crate::diag::Diag;
use crate::loc::{Kind, Node};
use auth::jx;
use text::json::Json;

pub const KINDS: &[&str] = &["query", "form", "app", "report", "dashboard", "file", "diagram", "fragment"];

/// The kinds of control a form's `controls` hold (W2a, F2).
pub const CONTROL_KINDS: &[&str] = &["field", "section", "tabs", "tab", "columns", "table", "lookup", "list_lookup", "button", "text", "computed", "fragment"];
/// The kinds that hold other controls in a nested `controls`.
pub const CONTAINER_KINDS: &[&str] = &["section", "tabs", "tab", "columns"];
/// The built-in actions of a button (W2a, A7).
pub const BUTTON_ACTIONS: &[&str] = &["save", "cancel", "new", "delete", "next", "previous"];
/// The events a control or a form may have (E1): accepted by the schema now, refused at deploy until round W2c.
pub const EVENT_NAMES: &[&str] = &["before_display", "after_display", "before_save", "after_save", "on_close", "on_change", "on_enter", "on_exit", "on_click", "on_double_click"];
/// How deep controls nest (a list of controls inside a container inside a container ...).
pub const MAX_CONTROL_DEPTH: usize = 6;
/// A control's id: stable, `[a-z][a-z0-9_]*`, at most 60 bytes (so `CONTROL__EVENT` stays far under the 128-byte name limit).
pub const P_CONTROL_ID: &str = "^[a-z][a-z0-9_]*$";

/// The chart types the web interface draws (a report draws the first five: `report::chart::TYPES`).
pub const CHART_TYPES: &[&str] = &["bar", "line", "area", "pie", "scatter", "heatmap", "gauge", "funnel", "treemap"];
/// What a figure tile works out of a column.
pub const FIGURE_AGGREGATES: &[&str] = &["count", "sum", "mean", "min", "max"];

/// The key that WebMV's project files were written with while the project was called "tfmd" (RN14): a file that still has it is
/// REFUSED, naming the one-line fix - never silently read.
pub const OLD_KEY: &str = "tfmd";

/// What `webmv` says in every project file: the version of the format, the number 1 (the kind is the file's own name and folder).
pub fn webmv_value(_kind: &str) -> String {
    "1".to_string()
}

// Patterns, as the schema states them and the validator applies them (one regex engine, the same text).
pub const P_NAME: &str = "^[a-z0-9_]{1,64}$";
pub const P_PROGRAM: &str = "^[A-Za-z0-9._$%-]{1,64}$";
pub const P_FILE: &str = "^[A-Za-z0-9][A-Za-z0-9._$%-]{0,63}$";
pub const P_FIELD: &str = "^[A-Za-z0-9_][A-Za-z0-9._$%-]{0,63}$";
pub const P_PATH: &str = "^[A-Za-z0-9_][A-Za-z0-9_$%-]{0,63}(\\.[A-Za-z0-9_][A-Za-z0-9_$%-]{0,63}){0,4}$";
pub const P_PARAM: &str = "^[a-z][a-z0-9_]{0,63}$";

pub const WIDGETS: &[&str] = &["text", "textarea", "select", "number", "date", "time", "datetime", "checkbox", "lookup"];
pub const ALLOWS: &[&str] = &["read", "create", "update", "delete"];
pub const THENS: &[&str] = &["show", "hide", "require", "readonly"];
pub const PARAM_TYPES: &[&str] = &["text", "number", "integer", "date", "time", "datetime", "boolean"];

/// The ONE table of which widget fits which field types (`FieldType` names without a scale).
pub const WIDGET_TYPES: &[(&str, &[&str])] = &[
    ("text", &["text"]),
    ("textarea", &["text"]),
    ("select", &["text", "integer"]),
    ("number", &["number", "integer"]),
    ("date", &["date"]),
    ("time", &["time"]),
    ("datetime", &["datetime"]),
    ("checkbox", &["boolean"]),
    ("lookup", &["ref"]),
];

/// The widget a field gets when the form does not name one.
pub fn default_widget(field_type: &str) -> &'static str {
    match field_type {
        "number" | "integer" => "number",
        "date" => "date",
        "time" => "time",
        "datetime" => "datetime",
        "boolean" => "checkbox",
        "ref" => "lookup",
        _ => "text",
    }
}

pub fn widget_fits(widget: &str, field_type: &str) -> bool {
    WIDGET_TYPES.iter().any(|(w, ts)| *w == widget && ts.contains(&field_type))
}

#[derive(Debug, Clone)]
pub struct StrTy {
    pub min: usize,
    pub max: usize,
    pub pattern: Option<&'static str>,
    pub one_of: Vec<&'static str>,
    /// Values the schema lists as `examples` (a hint to a reader; never checked, so another text still reaches its own code).
    pub examples: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct Prop {
    pub name: &'static str,
    pub ty: Ty,
    pub required: bool,
    pub doc: &'static str,
}

#[derive(Debug, Clone)]
pub struct ObjTy {
    pub props: Vec<Prop>,
    /// Groups of keys of which exactly one must be given.
    pub exactly_one: Vec<Vec<&'static str>>,
}

#[derive(Debug, Clone)]
pub enum Ty {
    Str(StrTy),
    Bool,
    Int { min: i64, max: i64 },
    /// Any JSON object (its inside is checked elsewhere: a query tree).
    AnyObject,
    /// A text, a number or a boolean.
    Scalar,
    Arr { item: Box<Ty>, min: usize, max: usize, unique: bool },
    Obj(ObjTy),
    /// An object with any keys matching a pattern.
    Map { key_pattern: &'static str, value: Box<Ty>, max: usize },
    /// One of several alternatives of different JSON types.
    Union(Vec<Ty>),
}

fn string(min: usize, max: usize) -> Ty {
    Ty::Str(StrTy { min, max, pattern: None, one_of: Vec::new(), examples: Vec::new() })
}

fn pat(p: &'static str, max: usize) -> Ty {
    Ty::Str(StrTy { min: 1, max, pattern: Some(p), one_of: Vec::new(), examples: Vec::new() })
}

fn one_of(vals: &[&'static str]) -> Ty {
    Ty::Str(StrTy { min: 1, max: 64, pattern: None, one_of: vals.to_vec(), examples: Vec::new() })
}

/// A text of 1 to `max` characters that the schema says is usually one of `examples` (any other text is judged by its own check).
fn string_like(max: usize, examples: &[&'static str]) -> Ty {
    Ty::Str(StrTy { min: 1, max, pattern: None, one_of: Vec::new(), examples: examples.to_vec() })
}

fn arr(item: Ty, min: usize, max: usize) -> Ty {
    Ty::Arr { item: Box::new(item), min, max, unique: false }
}

fn p(name: &'static str, ty: Ty, required: bool, doc: &'static str) -> Prop {
    Prop { name, ty, required, doc }
}

fn obj(props: Vec<Prop>, exactly_one: Vec<Vec<&'static str>>) -> Ty {
    Ty::Obj(ObjTy { props, exactly_one })
}

fn webmv_prop(_kind: &'static str) -> Prop {
    Prop { name: "webmv", ty: Ty::Int { min: 1, max: 1 }, required: true, doc: "The version of the file format: 1." }
}

/// A form's handler: the program's name (light: it runs in the request with the light memory limit), or the object that marks it heavy
/// (it takes a heavy slot and gets the full run memory).  Selfconfig names row 93.
fn handler_ty() -> Ty {
    Ty::Union(vec![
        pat(P_PROGRAM, 64),
        obj(vec![p("program", pat(P_PROGRAM, 64), true, "The API subroutine."), p("heavy", Ty::Bool, false, "true: the request that runs it takes a heavy slot and its run gets the full memory of a run (false when absent).")], vec![]),
    ])
}

fn where_ty() -> Ty {
    Ty::Union(vec![string(1, 4000), Ty::AnyObject])
}

fn query_ty() -> Ty {
    obj(
        vec![
            webmv_prop("query"),
            p("title", string(1, 200), true, "What the query is called for people."),
            p("sentence", string(1, 20000), false, "The query as a sentence (LIST ORDERS WHERE ...). A sentence or a tree, not both."),
            p("tree", Ty::AnyObject, false, "The query as the JSON query tree."),
            p(
                "params",
                arr(
                    obj(
                        vec![
                            p("name", pat(P_PARAM, 64), true, "The parameter's name, as :name in the query."),
                            p("type", one_of(PARAM_TYPES), true, "The type of the value."),
                            p("required", Ty::Bool, false, "True when a value must be given."),
                            p("label", string(1, 200), false, "What the person is asked for."),
                        ],
                        vec![],
                    ),
                    0,
                    50,
                ),
                false,
                "The values a person gives when the query runs.",
            ),
            p("where_fixed", where_ty(), false, "A condition always added to the query; the person cannot change it."),
        ],
        vec![vec!["sentence", "tree"]],
    )
}

fn field_spec_ty() -> Ty {
    Ty::Union(vec![
        pat(P_PATH, 300),
        obj(
            vec![
                p("field", pat(P_FIELD, 64), false, "A field of the form's file, by name."),
                p("ref", pat(P_PATH, 300), false, "A field reached through ref fields: customer.name. Read only."),
                p("label", string(1, 200), false, "The label shown."),
                p("widget", one_of(WIDGETS), false, "How the field is shown; it must fit the field's type."),
                p("help", string(1, 1000), false, "A line of help."),
                p("hidden", Ty::Bool, false, "Not shown (a rule may show it)."),
                p("readonly", Ty::Bool, false, "Shown, not changed."),
            ],
            vec![vec!["field", "ref"]],
        ),
    ])
}

/// How a control grows and stacks by width (F4): a 4-column grid; on a phone a control is full width (or hidden).
fn anchor_ty() -> Ty {
    obj(
        vec![
            p("phone", one_of(&["full", "hide"]), false, "On a phone: full (the default; controls stack) or hide."),
            p("tablet", Ty::Int { min: 1, max: 4 }, false, "On a tablet: how many of the 4 columns the control takes (default 4)."),
            p("desktop", Ty::Int { min: 1, max: 4 }, false, "On a desktop: how many of the 4 columns the control takes (default: what the tablet has)."),
            p("grow", Ty::Bool, false, "True: the control takes the rest of its row."),
        ],
        vec![],
    )
}

/// What a control may be bound to (F3).  `same_key`, `children` and `param` are valid to write and are refused at deploy until their round.
fn bind_ty() -> Ty {
    obj(
        vec![
            p("field", pat(P_FIELD, 64), false, "A field of the form's file, by name."),
            p("ref", pat(P_PATH, 300), false, "A field reached through ref fields: customer.name. Read only."),
            p("group", pat(P_FIELD, 64), false, "A group of the form's file: it is shown whole."),
            p("same_key", string(1, 200), false, "A field of a same-key set (not built yet: catalog round C-SK)."),
            p("children", pat(P_FIELD, 64), false, "The reverse ref of child records (not built yet: round W2d)."),
            p("param", pat(P_PARAM, 64), false, "A query parameter of a search form (not built yet: round W2d)."),
        ],
        vec![vec!["field", "ref", "group", "same_key", "children", "param"]],
    )
}

/// One control, with `levels` more levels of nested `controls` below it.
fn control_ty(levels: usize) -> Ty {
    let mut props = vec![
        p("id", pat(P_CONTROL_ID, 60), true, "The control's stable id, unique in the form: lower-case letters, digits and _, starting with a letter."),
        p("kind", one_of(CONTROL_KINDS), true, "What the control is: field, section, tabs, tab, columns, table, lookup, list_lookup, button, text, computed or fragment."),
        p("bind", bind_ty(), false, "What the control shows: {\"field\": NAME}, {\"ref\": PATH}, {\"group\": NAME}."),
        p("label", string(1, 200), false, "The words shown: a field's label, a section's or tab's heading, a button's caption, the words of a text."),
        p("help", string(1, 1000), false, "A line of help."),
        p("props", Ty::AnyObject, false, "Settings of the control: widget (a field's widget), readonly, hidden."),
        p("anchor", anchor_ty(), false, "How the control takes room at each width."),
        p("events", Ty::Union(vec![arr(one_of(EVENT_NAMES), 1, 10), Ty::AnyObject]), false, "The events the control runs (not built yet: round W2c)."),
        p("rights", Ty::Union(vec![Ty::AnyObject, arr(string(1, 200), 1, 20), string(1, 200)]), false, "Who may see or change the control (not built yet: round W7)."),
        p("action", one_of(BUTTON_ACTIONS), false, "A button's built-in action: save, cancel, new, delete, next or previous."),
        p("count", Ty::Int { min: 2, max: 4 }, false, "The number of columns of a columns control (2 to 4; default 2)."),
        p("use", pat(P_NAME, 64), false, "A fragment control: the name of the fragment (fragments/NAME.fragment.json) it places."),
    ];
    if levels > 0 {
        props.push(p("controls", arr(control_ty(levels - 1), 0, 200), false, "The controls inside a section, tabs, tab or columns control."));
    }
    obj(props, vec![])
}

/// `fragments/NAME.fragment.json`: a reusable list of controls (F5), placed by a form with `{"id", "kind": "fragment", "use": NAME}` and
/// resolved when the project is deployed.  A fragment holds no other fragment.
fn fragment_ty() -> Ty {
    obj(
        vec![
            webmv_prop("fragment"),
            p("title", string(1, 200), false, "What the fragment is called for people."),
            p("controls", arr(control_ty(MAX_CONTROL_DEPTH - 1), 1, 200), true, "The controls the fragment places."),
        ],
        vec![],
    )
}

fn form_ty() -> Ty {
    obj(
        vec![
            webmv_prop("form"),
            p("title", string(1, 200), false, "What the form is called for people."),
            p("file", pat(P_FILE, 64), true, "The file the form is over."),
            p("allow", Ty::Arr { item: Box::new(one_of(ALLOWS)), min: 1, max: 4, unique: true }, false, "What the form may do: read (the default), create, update, delete."),
            p("where", where_ty(), false, "A fixed row scope: a condition, with :me (the person's name) and :today, applied to every read, write and delete."),
            p(
                "list",
                obj(
                    vec![
                        p("columns", arr(pat(P_PATH, 300), 1, 50), false, "The form fields shown as columns."),
                        p("sort", arr(obj(vec![p("field", pat(P_PATH, 300), true, "A form field."), p("desc", Ty::Bool, false, "Descending."), p("natural", Ty::Bool, false, "Digit runs in a text field compare by value (2 before 10); default false.")], vec![]), 0, 5), false, "How the list is ordered."),
                        p("filters", arr(pat(P_PATH, 300), 0, 20), false, "The form fields a person may filter by."),
                    ],
                    vec![],
                ),
                false,
                "The list view.",
            ),
            p(
                "sections",
                arr(obj(vec![p("title", string(1, 200), false, "The section's heading."), p("fields", arr(field_spec_ty(), 1, 200), true, "The fields, by name or as objects.")], vec![]), 1, 50),
                false,
                "The fields of the form. With none (and no controls), the form is generated: every field the catalog has when it is deployed.",
            ),
            p("controls", arr(control_ty(MAX_CONTROL_DEPTH - 1), 1, 200), false, "The controls of the form, in order, instead of sections: sections, tabs and columns hold controls; a field, a ref or a group is bound; text, buttons and computed values are not."),
            p("events", Ty::Union(vec![arr(one_of(EVENT_NAMES), 1, 10), Ty::AnyObject]), false, "The form's events (not built yet: round W2c)."),
            p("defaults", Ty::Map { key_pattern: P_FIELD, value: Box::new(Ty::Scalar), max: 200 }, false, "Values a new record starts with."),
            p(
                "rules",
                arr(
                    obj(
                        vec![
                            p("when", where_ty(), true, "A query condition (a sentence's words, or a tree) over single-valued fields of the form, a ref of the form followed with the dot."),
                            p("then", one_of(THENS), true, "What holds while the condition does: show, hide, require or readonly."),
                            p("fields", arr(pat(P_FIELD, 64), 1, 50), true, "The fields it concerns."),
                        ],
                        vec![],
                    ),
                    0,
                    100,
                ),
                false,
                "Rules that show, hide, require or lock fields.",
            ),
            p(
                "handlers",
                obj(vec![p("load", handler_ty(), false, "An API subroutine (IN record JSON, OUT result JSON) run when a record is opened: its name, or {\"program\": name, \"heavy\": true} when it needs more than the light memory limit (it then takes a heavy slot)."), p("save", handler_ty(), false, "An API subroutine run in the same transaction as a save: its name, or {\"program\": name, \"heavy\": true}.")], vec![]),
                false,
                "Deployed API subroutines the form calls.",
            ),
        ],
        vec![],
    )
}

fn app_ty() -> Ty {
    obj(
        vec![
            webmv_prop("app"),
            p("title", string(1, 200), true, "What the app is called for people."),
            p(
                "menu",
                arr(
                    obj(
                        vec![
                            p("label", string(1, 200), true, "The menu entry."),
                            p("form", pat(P_NAME, 64), false, "The name of a form of the project."),
                            p("query", pat(P_NAME, 64), false, "The name of a saved query of the project."),
                            p("report", pat(P_NAME, 64), false, "The name of a report of the project: the entry runs it, as the person who opens it."),
                            p("dashboard", pat(P_NAME, 64), false, "The name of a dashboard of the project: the entry shows it, each tile run as the person who opens it."),
                            p("scope_form", pat(P_NAME, 64), false, "With a report: a form of this app (also in its menu) on the file the report reads; the form's row scope (`where`) then limits the report's records."),
                        ],
                        vec![vec!["form", "query", "report", "dashboard"]],
                    ),
                    1,
                    50,
                ),
                true,
                "The entries of the app.",
            ),
        ],
        vec![],
    )
}

fn element_ty() -> Ty {
    obj(
        vec![
            p("text", string(1, 2000), false, "Text. {COLUMN}, {COLUMN|format}, {:param}, {sum(COLUMN)} (count, mean, min, max too), {count}, {title}, {today}, and in the page bands {page} and {pages}, are filled in."),
            p("field", string(1, 300), false, "A column of the report's data, by name."),
            p("formula", string(1, 500), false, "An expression over the row's columns: numbers, column names, :param, + - * /, parentheses, round(x, n), abs(x)."),
            p(
                "aggregate",
                obj(vec![p("fn", one_of(report::model::FUNCS), true, "count, sum, mean, min, max, or running (a running total)."), p("field", string(1, 300), false, "The column; count may leave it out (the records).")], vec![]),
                false,
                "An aggregate over what the band covers: the whole data, a break group or one record's lines.",
            ),
            p("line", Ty::Bool, false, "true: a horizontal rule across the element's width."),
            p("page", Ty::Union(vec![Ty::Bool, string(1, 200)]), false, "true: Page N of M; or a text with {page} and {pages}. Page header and footer only."),
            p("width", Ty::Int { min: 1, max: 100 }, false, "Percent of the line; elements with none share what is left."),
            p("align", one_of(report::model::ALIGNS), false, "left, right or center (numbers are right aligned unless said)."),
            p("format", string(1, 100), false, "A named display format, never a mask string: money, number or percent for numbers; date.short, date.long, date.iso, time.short, time.iso, datetime.short, datetime.iso or a date pattern such as dd mmm yyyy for dates; upper or lower for text; Yes/No for booleans."),
            p("decimals", Ty::Int { min: 0, max: 28 }, false, "A number's decimal places (a format option, as in BASIC's format)."),
            p("thousands", Ty::Bool, false, "true: group a number's thousands."),
            p("negative", one_of(report::model::NEGATIVES), false, "minus (the default) or parentheses, for a negative number."),
            p("currency", Ty::Union(vec![Ty::Bool, string(3, 3)]), false, "An ISO 4217 code (\"EUR\"), or true: write the currency symbol the locale uses for it (the locale's own currency for true), or false: none."),
            p("currency_display", one_of(&["symbol", "narrow", "code"]), false, "How a currency is written: its symbol (the default), the narrow symbol, or its code."),
            p("currency_field", string(1, 300), false, "A column of the data that holds each value's currency code (a field the catalog shows as money does this on its own: see `catalog currency`)."),
            p("fill", string(1, 1), false, "One character to pad a value with up to `chars` characters (a number is padded at the left, as 0007)."),
            p("chars", Ty::Int { min: 1, max: 200 }, false, "A fixed width in characters (BASIC's `width`; an element's own `width` is a percent of the line): shorter values are padded, longer ones cut."),
            p("label", string(1, 200), false, "The heading of this element's column in a CSV file."),
            p("bold", Ty::Bool, false, "Bold."),
            p("italic", Ty::Bool, false, "Italic."),
            p("border", Ty::Bool, false, "A box around the element."),
            p("size", Ty::Int { min: 6, max: 48 }, false, "Font size in points."),
            p("row", Ty::Int { min: 1, max: 10 }, false, "The row of the band the element is on (1 is the first)."),
            p("chart", string_like(40, &["bar", "line", "area", "pie", "scatter"]), false, "A chart WebMV draws itself (SVG in the page, vector paths in the PDF, the data table in text): \"bar\", \"line\", \"area\", \"pie\" or \"scatter\". It is drawn from the rows the band covers, so it goes in the report footer or a break footer. Give x and y."),
            p("x", string(1, 300), false, "Chart: the column along the bottom (the slices of a pie; a number or date for a scatter chart)."),
            p("y", arr(string(1, 300), 1, 10), false, "Chart: the number columns drawn (a pie draws the first)."),
            p("series_by", string(1, 300), false, "Chart: a column whose values split the rows into one series each."),
            p("stacked", Ty::Bool, false, "Chart: true stacks the series of a bar or area chart."),
            p("horizontal", Ty::Bool, false, "Chart: true draws a bar chart's bars from left to right."),
            p("title", string(1, 200), false, "Chart: the title above the picture."),
            p("x_label", string(1, 200), false, "Chart: the name of the x axis."),
            p("y_label", string(1, 200), false, "Chart: the name of the y axis."),
            p("show_values", Ty::Bool, false, "Chart: true writes each value on the picture."),
        ],
        vec![vec!["text", "field", "formula", "aggregate", "line", "page", "chart"]],
    )
}

/// The chart definition (names C1): one shape for a dashboard tile, the studio's "chart this result" and the saved tile.
fn chart_def_ty() -> Ty {
    obj(
        vec![
            p("chart", one_of(CHART_TYPES), true, "The kind of chart: bar, line, area, pie, scatter, heatmap, gauge, funnel or treemap."),
            p("title", string(1, 200), false, "The title above the picture."),
            p("x", string(1, 300), true, "The column along the bottom (the slices of a pie, the names of a funnel or treemap, the label of a gauge; a number or a date for a scatter chart). A column of the query's answer, by name."),
            p("y", arr(string(1, 300), 1, 10), true, "The number columns drawn (a pie, gauge, funnel or treemap draws the first; a heatmap's second is its colour). Columns of the query's answer, by name."),
            p("series_by", string(1, 300), false, "A column whose values split the rows into one series each."),
            p("stacked", Ty::Bool, false, "true stacks the series of a bar or area chart."),
            p("horizontal", Ty::Bool, false, "true draws a bar chart's bars from left to right."),
            p("x_label", string(1, 200), false, "The name of the x axis."),
            p("y_label", string(1, 200), false, "The name of the y axis."),
            p("show_values", Ty::Bool, false, "true writes each value on the picture."),
        ],
        vec![],
    )
}

fn dashboard_ty() -> Ty {
    let tile = obj(
        vec![
            p("title", string(1, 200), true, "What the tile is called."),
            p("query", pat(P_NAME, 64), true, "The saved query the tile shows the answer of."),
            p("params", Ty::Map { key_pattern: P_PARAM, value: Box::new(Ty::Scalar), max: 50 }, false, "Values for the query's parameters: a value, or the text :name to take the dashboard's own parameter of that name."),
            p("chart", chart_def_ty(), false, "The tile is a chart of the query's answer."),
            p(
                "figure",
                obj(
                    vec![
                        p("column", string(1, 300), true, "A column of the query's answer (a number column, except for count)."),
                        p("aggregate", one_of(FIGURE_AGGREGATES), true, "count, sum, mean, min or max of the column over all the rows."),
                        p("format", string(1, 100), false, "A named display format (money, number, percent)."),
                    ],
                    vec![],
                ),
                false,
                "The tile is one big number.",
            ),
            p(
                "table",
                obj(vec![p("columns", arr(string(1, 300), 1, 50), false, "The columns shown (all of them when left out)."), p("rows", Ty::Int { min: 1, max: 1000 }, false, "The most rows shown (10 when left out).")], vec![]),
                false,
                "The tile is the first rows of the query's answer as a table.",
            ),
            p("width", Ty::Int { min: 1, max: 4 }, false, "Columns of the 4-column grid the tile spans (2 when left out); one column on a phone."),
            p("height", Ty::Int { min: 1, max: 4 }, false, "Rows of the grid the tile spans (1 when left out)."),
        ],
        vec![vec!["chart", "figure", "table"]],
    );
    obj(
        vec![
            webmv_prop("dashboard"),
            p("title", string(1, 200), true, "What the dashboard is called for people."),
            p(
                "params",
                arr(
                    obj(
                        vec![
                            p("name", pat(P_PARAM, 64), true, "The parameter's name, as :name in a tile's params."),
                            p("type", one_of(PARAM_TYPES), true, "The type of the value."),
                            p("required", Ty::Bool, false, "True when a value must be given."),
                            p("label", string(1, 200), false, "What the person is asked for."),
                            p("default", Ty::Scalar, false, "The value used when none is given."),
                        ],
                        vec![],
                    ),
                    0,
                    50,
                ),
                false,
                "The values a person gives when the dashboard opens; tiles pass them on to their queries.",
            ),
            p("tiles", arr(tile, 1, 24), true, "The tiles, in reading order, on a 4-column grid."),
            p("refresh_seconds", Ty::Int { min: 60, max: 86400 }, false, "Draw the tiles again every so many seconds (never when left out)."),
        ],
        vec![],
    )
}

fn report_ty() -> Ty {
    let band = |doc: &'static str| p("", arr(element_ty(), 0, 60), false, doc);
    let named = |name: &'static str, doc: &'static str| Prop { name, ..band(doc) };
    obj(
        vec![
            webmv_prop("report"),
            p("title", string(1, 200), true, "What the report is called for people (`{title}` in a text)."),
            p("locale", string(2, 35), false, "A BCP 47 locale (\"de-CH\") this report is always written in: its numbers, dates and currencies. Without it a person's report follows their own locale and a scheduled one the system's (`formats.locale`)."),
            p(
                "data",
                obj(vec![p("query", pat(P_NAME, 64), false, "The name of a saved query of the project."), p("tree", Ty::AnyObject, false, "A query tree (a LIST query).")], vec![vec!["query", "tree"]]),
                true,
                "What the report is over: a saved query by name, or a query tree.",
            ),
            p(
                "params",
                arr(
                    obj(
                        vec![
                            p("name", pat(P_PARAM, 64), true, "The parameter's name, as :name."),
                            p("type", one_of(report::model::PARAM_TYPES), true, "The type of the value."),
                            p("label", string(1, 200), false, "What the person is asked for."),
                            p("required", Ty::Bool, false, "True when a value must be given."),
                            p("default", Ty::Scalar, false, "The value used when none is given."),
                        ],
                        vec![],
                    ),
                    0,
                    50,
                ),
                false,
                "Values asked for when the report runs (those of the saved query are asked too).",
            ),
            p(
                "page",
                obj(
                    vec![
                        p("size", one_of(report::model::SIZES), false, "A4 (the default), A3, A5, Letter or Legal."),
                        p("orientation", one_of(report::model::ORIENTATIONS), false, "portrait (the default) or landscape."),
                        p("margin", Ty::Int { min: 0, max: 50 }, false, "Millimetres (15 by default)."),
                    ],
                    vec![],
                ),
                false,
                "The page for printing.",
            ),
            p(
                "computed",
                arr(
                    obj(
                        vec![
                            p("name", pat(P_FIELD, 64), true, "The name the new column is used by."),
                            p("expr", string(1, 500), true, "The formula, over the data's columns and :params."),
                            p("decimals", Ty::Int { min: 0, max: 12 }, false, "Round the result to this many decimals."),
                        ],
                        vec![],
                    ),
                    0,
                    50,
                ),
                false,
                "Columns the report adds to every row (QTY * PRICE over a group is a list: one value per line).",
            ),
            named("report_header", "Once, at the start."),
            named("page_header", "At the top of every page."),
            p(
                "breaks",
                arr(
                    obj(
                        vec![
                            p("field", string(1, 300), true, "The column whose change ends a group (rows are put in the order of the break columns)."),
                            named("header", "Before each group."),
                            named("footer", "After each group: subtotals."),
                            p("new_page", Ty::Bool, false, "Start each group on a new page."),
                            p("natural", Ty::Bool, false, "Break a text column in natural order (2 before 10); default false."),
                        ],
                        vec![],
                    ),
                    0,
                    6,
                ),
                false,
                "Break levels, outermost first.",
            ),
            named("detail", "Once for each record."),
            p(
                "nested",
                arr(
                    obj(
                        vec![
                            p("group", pat(P_FIELD, 64), true, "A group (sub-table) of the data's file: its lines print under their record."),
                            named("header", "Before the lines of a record."),
                            named("detail", "Once for each line."),
                            named("footer", "After the lines of a record: their totals."),
                        ],
                        vec![],
                    ),
                    0,
                    6,
                ),
                false,
                "Nested detail: the lines of a group under their record, with no join.",
            ),
            named("page_footer", "At the bottom of every page."),
            named("report_footer", "Once, at the end: grand totals."),
        ],
        vec![],
    )
}

/// The description of a kind.
/// `files/NAME.file.json`: the declaration of one file of the catalog (its name is the file's own name).
fn file_ty() -> Ty {
    let field = || {
        obj(
            vec![
                p("name", pat(P_FIELD, 64), true, "The field's name."),
                p("type", string(1, 40), false, "text (the default), number, number(N), integer, date, time, datetime, boolean or a file's name for a ref."),
                p("required", Ty::Bool, false, "A value is needed."),
                p("unique", Ty::Bool, false, "No two records hold the same value."),
                p("indexed", Ty::Bool, false, "Keep an index for queries."),
                p("ci", Ty::Bool, false, "Compare without regard to case."),
                p("allowed", arr(string(1, 200), 1, 1000), false, "The only values that fit."),
                p("pattern", string(1, 500), false, "A regular expression a value must match."),
                p("encrypted", Ty::Bool, false, "Keep the values sealed."),
                p("heading", string(1, 200), false, "What a list shows over the column."),
                p("list", Ty::Bool, false, "The field holds a list of values."),
            ],
            vec![],
        )
    };
    obj(
        vec![
            webmv_prop("file"),
            p("description", string(0, 1000), false, "What the file holds."),
            p("fields", arr(field(), 0, 1000), false, "The fields of the file."),
            p(
                "groups",
                arr(obj(vec![p("name", pat(P_FIELD, 64), true, "The group's name."), p("fields", arr(field(), 1, 1000), true, "The fields that make up one row of the group.")], vec![]), 0, 100),
                false,
                "Groups of fields that are rows of a list of objects.",
            ),
            p(
                "computed",
                arr(
                    obj(
                        vec![
                            p("name", pat(P_FIELD, 64), true, "The computed field's name."),
                            p("type", string(1, 40), true, "The type of its answer: text, number(N), integer, date, time, datetime or boolean."),
                            p("stored", Ty::Bool, false, "Keep the answer in the record (recomputed when it is written) instead of working it out when it is read."),
                            p("group", pat(P_FIELD, 64), false, "A row formula: the group whose rows it answers for."),
                            p("heavy", Ty::Bool, false, "It needs more than the light memory limit (32 MiB): it takes a heavy slot and its run has the full memory of a run."),
                            p("formula", string(1, 4096), false, "The formula, when it is not a block of formulas/FILE.bas."),
                        ],
                        vec![],
                    ),
                    0,
                    1000,
                ),
                false,
                "The computed fields of the file; their formulas are in formulas/FILE.bas (a block each) or here.",
            ),
        ],
        vec![],
    )
}

/// `files/NAME.diagram.json`: where the person put the cards of the Data model page (W6a), kept as a project file like any other.  Nothing
/// else is stored by the picture: the files and fields it draws are the catalog's.
fn diagram_ty() -> Ty {
    let place = || {
        obj(
            vec![
                p("x", Ty::Int { min: -1_000_000, max: 1_000_000 }, true, "The card's place across, in picture units."),
                p("y", Ty::Int { min: -1_000_000, max: 1_000_000 }, true, "The card's place down, in picture units."),
            ],
            vec![],
        )
    };
    obj(
        vec![
            webmv_prop("diagram"),
            p("description", string(0, 1000), false, "What this layout shows (an area of the data model, say)."),
            p("cards", Ty::Map { key_pattern: P_FIELD, value: Box::new(place()), max: 5000 }, true, "The cards the person moved, by the name of their file."),
            p(
                "view",
                obj(
                    vec![
                        p("x", Ty::Int { min: -10_000_000, max: 10_000_000 }, true, "How far the picture is moved across."),
                        p("y", Ty::Int { min: -10_000_000, max: 10_000_000 }, true, "How far the picture is moved down."),
                        p("zoom", Ty::Int { min: 5, max: 800 }, true, "The zoom in percent."),
                    ],
                    vec![],
                ),
                false,
                "The part of the picture that was showing.",
            ),
        ],
        vec![],
    )
}

pub fn ty_of(kind: &str) -> Option<Ty> {
    Some(match kind {
        "diagram" => diagram_ty(),
        "fragment" => fragment_ty(),
        "query" => query_ty(),
        "form" => form_ty(),
        "app" => app_ty(),
        "report" => report_ty(),
        "dashboard" => dashboard_ty(),
        "file" => file_ty(),
        _ => return None,
    })
}

// ---- the JSON Schema -----------------------------------------------------------------------------

fn schema_of(ty: &Ty, doc: Option<&str>) -> Json {
    let mut o: Vec<(String, Json)> = Vec::new();
    let mut put = |k: &str, v: Json| o.push((k.to_string(), v));
    match ty {
        Ty::Str(s) => {
            put("type", jx::s("string"));
            if s.min > 0 {
                put("minLength", jx::n(s.min as u64));
            }
            put("maxLength", jx::n(s.max as u64));
            if let Some(p) = s.pattern {
                put("pattern", jx::s(p));
            }
            if !s.one_of.is_empty() {
                put("enum", jx::arr_s(s.one_of.iter().copied()));
            }
            if !s.examples.is_empty() {
                put("examples", jx::arr_s(s.examples.iter().copied()));
            }
        }
        Ty::Bool => put("type", jx::s("boolean")),
        Ty::Int { min, max } => {
            put("type", jx::s("integer"));
            put("minimum", Json::Num(min.to_string()));
            put("maximum", Json::Num(max.to_string()));
        }
        Ty::AnyObject => put("type", jx::s("object")),
        Ty::Scalar => put("type", jx::arr_s(["string", "number", "boolean"])),
        Ty::Arr { item, min, max, unique } => {
            put("type", jx::s("array"));
            put("items", schema_of(item, None));
            if *min > 0 {
                put("minItems", jx::n(*min as u64));
            }
            put("maxItems", jx::n(*max as u64));
            if *unique {
                put("uniqueItems", Json::Bool(true));
            }
        }
        Ty::Obj(ob) => {
            put("type", jx::s("object"));
            put("properties", Json::Obj(ob.props.iter().map(|p| (p.name.to_string(), schema_of(&p.ty, Some(p.doc)))).collect()));
            let req: Vec<&str> = ob.props.iter().filter(|p| p.required).map(|p| p.name).collect();
            if !req.is_empty() {
                put("required", jx::arr_s(req));
            }
            put("additionalProperties", Json::Bool(false));
            // exactly one of each group: oneOf over "this key is required"
            let mut all_of: Vec<Json> = Vec::new();
            for g in &ob.exactly_one {
                all_of.push(jx::obj(vec![("oneOf", Json::Arr(g.iter().map(|k| jx::obj(vec![("required", jx::arr_s([*k]))])).collect()))]));
            }
            if all_of.len() == 1 {
                if let Json::Obj(m) = all_of.remove(0) {
                    for (k, v) in m {
                        put(&k, v);
                    }
                }
            } else if !all_of.is_empty() {
                put("allOf", Json::Arr(all_of));
            }
        }
        Ty::Map { key_pattern, value, max } => {
            put("type", jx::s("object"));
            put("propertyNames", jx::obj(vec![("pattern", jx::s(key_pattern))]));
            put("additionalProperties", schema_of(value, None));
            put("maxProperties", jx::n(*max as u64));
        }
        Ty::Union(alts) => put("oneOf", Json::Arr(alts.iter().map(|a| schema_of(a, None)).collect())),
    }
    if let Some(d) = doc {
        put("description", jx::s(d));
    }
    Json::Obj(o)
}

/// The JSON Schema (draft 2020-12) of a kind, as a document.
pub fn schema(kind: &str) -> Option<Json> {
    let ty = ty_of(kind)?;
    let Json::Obj(mut members) = schema_of(&ty, None) else { return None };
    let mut head = vec![
        ("$schema".to_string(), jx::s("https://json-schema.org/draft/2020-12/schema")),
        ("$id".to_string(), jx::s(&format!("urn:webmv:schema:{}-1", kind))),
        ("title".to_string(), jx::s(&format!("WebMV {}/1", kind))),
    ];
    head.append(&mut members);
    Some(Json::Obj(head))
}

/// The file name a schema is served and written under: `form-1.json`.
pub fn schema_file_name(kind: &str) -> String {
    format!("{}-1.json", kind)
}

/// The kind a schema file name names (`form-1.json`).
pub fn kind_of_schema_file(name: &str) -> Option<&'static str> {
    KINDS.iter().copied().find(|k| name == schema_file_name(k))
}

// ---- the validator -------------------------------------------------------------------------------

struct Ctx<'a> {
    file: &'a str,
    text: &'a str,
    out: &'a mut Vec<Diag>,
}

impl Ctx<'_> {
    fn add(&mut self, at: usize, code: &'static str, msg: String) -> usize {
        self.out.push(Diag::at(self.file, self.text, at, code, msg));
        self.out.len() - 1
    }
}

fn describe(n: &Node) -> &'static str {
    match n.type_name() {
        "object" => "an object",
        "array" => "a list",
        "string" => "a text",
        "number" => "a number",
        "boolean" => "true or false",
        _ => "null",
    }
}

fn ty_word(ty: &Ty) -> String {
    match ty {
        Ty::Str(_) => "a text".into(),
        Ty::Bool => "true or false".into(),
        Ty::Int { .. } => "a whole number".into(),
        Ty::AnyObject | Ty::Obj(_) | Ty::Map { .. } => "an object".into(),
        Ty::Scalar => "a text, a number or true / false".into(),
        Ty::Arr { .. } => "a list".into(),
        Ty::Union(alts) => alts.iter().map(ty_word).collect::<Vec<_>>().join(" or "),
    }
}

fn json_type_ok(ty: &Ty, n: &Node) -> bool {
    match (ty, &n.kind) {
        (Ty::Str(_), Kind::Str(_)) | (Ty::Bool, Kind::Bool(_)) | (Ty::Int { .. }, Kind::Num(_)) => true,
        (Ty::AnyObject | Ty::Obj(_) | Ty::Map { .. }, Kind::Obj(_)) => true,
        (Ty::Scalar, Kind::Str(_) | Kind::Num(_) | Kind::Bool(_)) => true,
        (Ty::Arr { .. }, Kind::Arr(_)) => true,
        (Ty::Union(alts), _) => alts.iter().any(|a| json_type_ok(a, n)),
        _ => false,
    }
}

fn regex_ok(pattern: &str, s: &str) -> bool {
    text::regex::Regex::new(pattern).map(|r| r.is_match(s)).unwrap_or(false)
}

fn nearest_of(word: &str, names: &[&str]) -> Option<String> {
    let owned: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    query::error::nearest(word, &owned).into_iter().next()
}

fn validate_value(c: &mut Ctx, ty: &Ty, n: &Node, depth: usize) {
    if !json_type_ok(ty, n) {
        c.add(n.at, "format.type", format!("expected {}, found {}", ty_word(ty), describe(n)));
        return;
    }
    match (ty, &n.kind) {
        (Ty::Str(s), Kind::Str(v)) => {
            let len = v.chars().count();
            if len < s.min || len > s.max {
                c.add(n.at, "format.length", format!("a text of {} to {} characters was expected, found {}", s.min, s.max, len));
            } else if !s.one_of.is_empty() && !s.one_of.contains(&v.as_str()) {
                let i = c.add(n.at, "format.enum", format!("{:?} is not one of: {}", v, s.one_of.join(", ")));
                if let Some(m) = nearest_of(v, &s.one_of) {
                    c.out[i].fix = Some(format!("did you mean {:?}?", m));
                }
            } else if let Some(p) = s.pattern {
                if !regex_ok(p, v) {
                    c.add(n.at, "format.pattern", format!("{:?} is not written as required: it must match {}", v, p));
                }
            }
        }
        (Ty::Int { min, max }, Kind::Num(v)) => match v.parse::<i64>() {
            Ok(x) if x >= *min && x <= *max => {}
            Ok(_) => {
                c.add(n.at, "format.range", format!("a whole number from {} to {} was expected", min, max));
            }
            Err(_) => {
                c.add(n.at, "format.type", "expected a whole number".to_string());
            }
        },
        (Ty::Arr { item, min, max, unique }, Kind::Arr(items)) => {
            if items.len() < *min {
                c.add(n.at, "format.too_few", format!("at least {} item(s) expected, found {}", min, items.len()));
            }
            if items.len() > *max {
                c.add(n.at, "format.too_many", format!("at most {} items allowed, found {}", max, items.len()));
            }
            if *unique {
                let mut seen: Vec<&str> = Vec::new();
                for it in items {
                    if let Some(s) = it.as_str() {
                        if seen.contains(&s) {
                            c.add(it.at, "format.duplicate", format!("{:?} is given twice", s));
                        }
                        seen.push(s);
                    }
                }
            }
            for it in items {
                validate_value(c, item, it, depth + 1);
            }
        }
        (Ty::Obj(ob), Kind::Obj(ms)) => {
            for m in ms {
                match ob.props.iter().find(|p| p.name == m.key) {
                    Some(prop) => {
                        // `webmv` at the top is worded by `check_root`
                        if !(depth == 0 && m.key == "webmv") {
                            validate_value(c, &prop.ty, &m.value, depth + 1);
                        }
                    }
                    None => {
                        let names: Vec<&str> = ob.props.iter().map(|p| p.name).collect();
                        if depth == 0 && m.key == "name" {
                            c.add(m.key_at, "format.name_in_file", "a file has no \"name\": its name is its file name".to_string());
                        } else if depth == 0 && m.key == OLD_KEY {
                            // worded once by `check_root`: the old key is refused, naming the one-line fix
                        } else {
                            let i = c.add(m.key_at, "format.unknown_key", format!("{:?} is not a key here (the keys are: {})", m.key, names.join(", ")));
                            if let Some(s) = nearest_of(&m.key, &names) {
                                c.out[i].fix = Some(format!("did you mean {:?}?", s));
                            }
                        }
                    }
                }
            }
            for prop in ob.props.iter().filter(|p| p.required) {
                if !ms.iter().any(|m| m.key == prop.name) && !(depth == 0 && prop.name == "webmv") {
                    c.add(n.at, "format.missing_key", format!("the key {:?} is required here", prop.name));
                }
            }
            for g in &ob.exactly_one {
                let present: Vec<&str> = g.iter().copied().filter(|k| ms.iter().any(|m| m.key == *k)).collect();
                if present.len() != 1 {
                    let at = if present.len() > 1 { ms.iter().find(|m| m.key == present[1]).map_or(n.at, |m| m.key_at) } else { n.at };
                    c.add(at, "format.exactly_one", format!("give exactly one of {} (found {})", g.join(", "), present.len()));
                }
            }
        }
        (Ty::Map { key_pattern, value, max }, Kind::Obj(ms)) => {
            if ms.len() > *max {
                c.add(n.at, "format.too_many", format!("at most {} entries allowed, found {}", max, ms.len()));
            }
            for m in ms {
                if !regex_ok(key_pattern, &m.key) {
                    c.add(m.key_at, "format.pattern", format!("the name {:?} is not written as required: it must match {}", m.key, key_pattern));
                }
                validate_value(c, value, &m.value, depth + 1);
            }
        }
        (Ty::Union(alts), _) => {
            if let Some(a) = alts.iter().find(|a| json_type_ok(a, n)) {
                validate_value(c, a, n, depth + 1);
            }
        }
        _ => {}
    }
}

/// Checks the shape of a file of `kind`: its text must be JSON, name the right kind and version
/// in `webmv`, and match the description above.  Returns the parsed file when it parsed (the
/// caller may go on with it when there are no errors) and the diagnostics.
pub fn validate(kind: &str, file: &str, text: &str) -> (Option<Node>, Vec<Diag>) {
    let mut out = Vec::new();
    let node = match crate::loc::parse(text) {
        Ok(n) => n,
        Err(e) => {
            out.push(Diag::at(file, text, e.at, e.code, e.message));
            return (None, out);
        }
    };
    if !matches!(node.kind, Kind::Obj(_)) {
        out.push(Diag::at(file, text, node.at, "format.not_object", "a project file is a JSON object"));
        return (Some(node), out);
    }
    let Some(ty) = ty_of(kind) else {
        out.push(Diag::file(file, "format.unknown_kind", format!("there is no file kind {:?} (the kinds are: {})", kind, KINDS.join(", "))));
        return (Some(node), out);
    };
    match node.member("webmv") {
        None if node.member(OLD_KEY).is_some() => {
            out.push(Diag::at(file, text, node.at, "format.old_key", "this file is written with the old name: change the line \"tfmd\": 1 to \"webmv\": 1 (nothing else changes)"));
        }
        None => {
            out.push(Diag::at(file, text, node.at, "format.missing_version", "the key \"webmv\" is required: \"webmv\": 1"));
        }
        Some(m) => match &m.value.kind {
            Kind::Num(n) if n == "1" => {}
            Kind::Str(v) => {
                out.push(Diag::at(file, text, m.value.at, "format.unknown_version", format!("this WebMV does not read {:?}: the version is the number 1 now, written \"webmv\": 1 (the kind is the file's own name and folder)", v)));
            }
            _ => {
                out.push(Diag::at(file, text, m.value.at, "format.unknown_version", format!("this WebMV does not read that version: the versions it reads are {} (\"webmv\": 1)", versions_read().join(", "))));
            }
        },
    }
    let mut c = Ctx { file, text, out: &mut out };
    validate_value(&mut c, &ty, &node, 0);
    (Some(node), out)
}

/// The versions of every kind this WebMV reads, for a message.
pub fn versions_read() -> Vec<String> {
    vec!["1".to_string()]
}
