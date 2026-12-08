// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Running a resolved query: one snapshot, candidates from the planner, every candidate checked
//! against the whole condition, rows or groups built, sorted, broken and totalled, and the
//! answer materialised. A limit stops the query with an error; it never shortens an answer.

use crate::ast::*;
use crate::error::{QResult, QueryError};
use crate::eval::*;
use crate::lists::{ListData, Lists, Results};
use crate::plan::{Cands, PlanInfo};
use crate::resolve::*;
use crate::result::*;
use crate::Host;
use catalog::value::FieldType;
use catalog::{FileMeta, State};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;
use store::Direction;
use text::json::Json;
use text::Decimal;

pub enum Input<'a> {
    Sentence(&'a str),
    Tree(&'a Json),
}

/// State that belongs to one run or console session: list 0.
#[derive(Default)]
pub struct RunCtx {
    pub list0: Option<ListData>,
    /// Switch every index off (the answer must not change).
    pub no_indexes: bool,
    /// May `SELECT ... TO name` make an in-memory list (DF-29)?  Closed by default: only the query and sentence routes set it, for a
    /// session or a token with `create` and never through MCP, and the command line for its own person.  Else `query.select_to`.
    pub may_make_list: bool,
}

/// A list name (`to` or `using`): 1 to `limits::LIST_NAME_CHARS` bytes, no control character and no space (the dot is allowed).
pub fn check_list_name(name: &str) -> QResult<()> {
    if name.is_empty() || name.len() > limits::LIST_NAME_CHARS || name.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(QueryError::new("query.list_name", format!("a list name has 1 to {} bytes, no control character and no space", limits::LIST_NAME_CHARS)));
    }
    Ok(())
}

pub struct Output {
    pub result: ResultSet,
    pub plan: PlanInfo,
    pub query: Json,
    pub indexes_used: Vec<String>,
    pub scanned: u64,
}

pub struct Engine {
    pub lists: std::sync::Arc<Lists>,
    pub results: Results,
    pub limits: Limits,
}

impl Engine {
    /// An engine with a budget of its own (the command line, tests): its lists and its results draw from the same one.
    pub fn new() -> Engine {
        Engine::with_budget(crate::lists::HeldBudget::new(limits::HELD_RESULT_CELLS as u64))
    }

    /// An engine whose held results and lists draw their cells from `budget`, the one the whole server shares.
    pub fn with_budget(budget: std::sync::Arc<crate::lists::HeldBudget>) -> Engine {
        Engine {
            lists: Lists::with_budget(Duration::from_secs(limits::LIST_LIFETIME_SECS), budget.clone()),
            results: Results::with_budget(Duration::from_secs(limits::HELD_RESULT_SECS), budget),
            limits: Limits::default(),
        }
    }

    /// A sentence is read in the new words; an old form is refused with the converted sentence in the text, ready to run.
    pub fn parse(input: &Input, st: &State) -> QResult<Query> {
        match input {
            Input::Sentence(s) => crate::parse::parse(s).map_err(|e| crate::convert::refusal(e, s, Some(st))),
            Input::Tree(j) => Query::from_json(j),
        }
    }

    /// Resolves the input and returns the plan with its probes, without running it.
    pub fn explain(&self, r: &dyn store::Rd, st: &State, host: &dyn Host, owner: &str, input: Input, params: &Params, ctx: &RunCtx) -> QResult<Json> {
        let q = Engine::parse(&input, st)?;
        // explaining a sentence with TO is allowed: it makes nothing
        for n in q.to.iter().chain(q.using.iter()) {
            check_list_name(n)?;
        }
        let with_evals;
        let st = if q.evals.is_empty() {
            st
        } else {
            with_evals = catalog::computed::with_evals(st, &q.file, &q.evals).map_err(|e| QueryError::new("query.computed", e))?;
            &with_evals
        };
        let now = catalog::value::now_secs();
        let res = Resolver::new(st, host, params, now);
        let rq = res.resolve(&q).map_err(|e| match &input { Input::Sentence(s) => crate::convert::refusal(e.at_param_in(s), s, Some(st)), _ => e })?;
        let run = Run::new(r, st, host, self.limits.clone(), !ctx.no_indexes);
        let (explicit, _) = self.explicit_ids(r, &rq, &q, owner, ctx, false)?;
        let (_, info) = run.plan(&rq, explicit)?;
        Ok(info.to_json())
    }

    /// The ids a query names (typed, or a list), and whether the list was a kept one (not held in memory).  A list is used through its
    /// `Arc`: nothing is copied.
    #[allow(clippy::type_complexity)]
    fn explicit_ids(&self, r: &dyn store::Rd, rq: &Resolved, q: &Query, owner: &str, ctx: &RunCtx, consume: bool) -> QResult<(Option<std::sync::Arc<Vec<Vec<u8>>>>, bool)> {
        let mut ids: Option<std::sync::Arc<Vec<Vec<u8>>>> = q.ids.as_ref().map(|v| std::sync::Arc::new(v.iter().map(|s| s.as_bytes().to_vec()).collect()));
        let _ = consume;
        let mut from_kept = false;
        let list = match &q.using {
            Some(name) => match self.lists.get(owner, name) {
                Some(l) => Some(l),
                // Not held in memory: a list saved in the database.
                None => match crate::saved::load(r, owner, name).map_err(|e| QueryError::new("query.list_missing", e))? {
                    Some(l) => {
                        from_kept = true;
                        Some(l)
                    }
                    None => return Err(QueryError::new("query.list_missing", format!("there is no select list {} (a held list may have expired; keep a held result with POST /dbs/{{db}}/results/{{id}}/save)", name))),
                },
            },
            None => ctx.list0.clone(),
        };
        if let Some(l) = list {
            if !l.file.eq_ignore_ascii_case(&rq.file) {
                return Err(QueryError::new("query.list_mismatch", format!("this list holds {} ids and cannot be used on {}", l.file, rq.file)).suggest(format!("run the query on {}", l.file)));
            }
            ids = Some(match ids {
                None => l.ids.clone(),
                Some(typed) => {
                    let set: std::collections::HashSet<&Vec<u8>> = l.ids.iter().collect();
                    std::sync::Arc::new(typed.iter().filter(|i| set.contains(i)).cloned().collect())
                }
            });
        }
        Ok((ids, from_kept))
    }

    /// Does the record (`id`, `data`: its stored form, as the caller would see it) satisfy a
    /// condition of the query tree over `file`?  Nothing is read but what the condition follows
    /// (a ref's target), from the view `r`; the record itself need not be stored.  This is how a
    /// row scope is applied to a record that is about to be written.
    #[allow(clippy::too_many_arguments)]
    pub fn matches_record(&self, r: &dyn store::Rd, st: &State, host: &dyn Host, file: &str, cond: &Json, params: &Params, id: &[u8], data: &[u8]) -> QResult<bool> {
        let c = crate::ast::cond_from(cond)?;
        let q = Query { file: file.to_string(), select: Some(c), ..Default::default() };
        let rq = Resolver::new(st, host, params, catalog::value::now_secs()).resolve(&q)?;
        let run = Run::new(r, st, host, self.limits.clone(), false);
        match &rq.select {
            Some(c) => run.eval_cond(c, &rq.meta, id, data, &EvalOpt::default()),
            None => Ok(true),
        }
    }

    /// Runs a sentence or tree against one snapshot `r`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(&self, r: &dyn store::Rd, st: &State, host: &dyn Host, owner: &str, input: Input, params: &Params, ctx: &mut RunCtx) -> QResult<Output> {
        let q = Engine::parse(&input, st)?;
        // decided before anything is resolved or scanned: a run that may not make a list refuses TO (DF-29)
        if q.to.is_some() && !ctx.may_make_list {
            return Err(QueryError::new("query.select_to", "a list can be made only by a query you run yourself: run the SELECT without TO".to_string()));
        }
        for n in q.to.iter().chain(q.using.iter()) {
            check_list_name(n)?;
        }
        let with_evals;
        let st = if q.evals.is_empty() {
            st
        } else {
            with_evals = catalog::computed::with_evals(st, &q.file, &q.evals).map_err(|e| QueryError::new("query.computed", e))?;
            &with_evals
        };
        let now = catalog::value::now_secs();
        let res = Resolver::new(st, host, params, now);
        let rq = res.resolve(&q).map_err(|e| match &input { Input::Sentence(s) => crate::convert::refusal(e.at_param_in(s), s, Some(st)), _ => e })?;
        let run = Run::new(r, st, host, self.limits.clone(), !ctx.no_indexes);
        let (explicit, from_kept) = self.explicit_ids(r, &rq, &q, owner, ctx, true)?;
        // An active list is used once.
        if q.using.is_none() && ctx.list0.as_ref().is_some_and(|l| l.file.eq_ignore_ascii_case(&rq.file)) {
            ctx.list0 = None;
        }
        let (cands, plan) = run.plan(&rq, explicit)?;
        // a large scan (more than `query.large_records` records, by a condition or a sort no index serves) takes a heavy slot for as long as
        // it runs, when the request has a gate; it may wait, and the server may answer busy - decided before the scan starts
        let _slot = if plan.large { catalog::computed::scan_slot().map_err(|m| QueryError::new("server.busy", m))? } else { None };
        let mut result = execute(&run, &rq, cands, &self.lists, owner, ctx)?;
        result.warnings = res.warnings.borrow().clone();
        result.from_kept = from_kept;
        let (indexes_used, scanned) = (run.index_used.borrow().clone(), run.scanned.get());
        Ok(Output { result, plan, query: q.to_json(), indexes_used, scanned })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Engine::new()
    }
}

struct Row {
    id: Vec<u8>,
    cells: Vec<Cell>,
    keys: Vec<Vec<u8>>,
    breaks: Vec<String>,
}

fn key_of_leaves(leaves: &[Leaf]) -> Vec<u8> {
    for l in leaves {
        if let Leaf::Val(_, k) = l {
            let mut v = vec![1];
            v.extend_from_slice(k);
            return v;
        }
    }
    for l in leaves {
        if let Leaf::Invalid(t) = l {
            let mut v = vec![2];
            v.extend_from_slice(t.as_bytes());
            return v;
        }
    }
    vec![0]
}

/// `key_of_leaves` in natural numeric order (`BY key NATURAL` on a text field that is not itself natural): the key of the value's text.
fn natural_key_of_leaves(leaves: &[Leaf], ci: bool) -> Vec<u8> {
    for l in leaves {
        if let Leaf::Val(t, _) = l {
            let mut v = vec![1];
            v.extend(text::natural::natural_key(t, ci));
            return v;
        }
    }
    key_of_leaves(leaves)
}

fn first_text(leaves: &[Leaf]) -> String {
    leaves
        .iter()
        .find_map(|l| match l {
            Leaf::Val(t, _) | Leaf::Invalid(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn id_key(ty: &FieldType, id: &[u8]) -> Vec<u8> {
    let t = String::from_utf8_lossy(id);
    let mut v = vec![1];
    match ty.key(&t, false) {
        Some(k) => v.extend(k),
        None => {
            v[0] = 2;
            v.extend_from_slice(id);
        }
    }
    v
}

fn type_name(e: &RExpr) -> String {
    e.ty().name()
}

fn visit(run: &Run, rq: &Resolved, cands: Cands, mut f: impl FnMut(Vec<u8>, Rc<Vec<u8>>) -> QResult<()>) -> QResult<()> {
    let meta = run.meta(&rq.file).ok_or_else(|| QueryError::new("query.unknown_file", rq.file.clone()))?;
    match cands {
        Cands::Ids(ids) => {
            for id in ids.iter() {
                // ids are NFC: a typed id finds the record under either spelling (a stored NFD id
                // from before is found too, and keeps its own spelling)
                let mut hit = None;
                for c in txn::id_candidates(rq.ks, id) {
                    if let Some(d) = run.fetch(&meta, &c)? {
                        hit = Some((c, d));
                        break;
                    }
                }
                let Some((id, d)) = hit else { continue };
                run.tick()?;
                f(id, d)?;
            }
        }
        Cands::All => {
            let mut from: Option<Vec<u8>> = None;
            loop {
                let page = run.r.range(rq.ks, from.as_deref(), None, Direction::Forward, Some(10_000))?;
                if page.is_empty() {
                    break;
                }
                let n = page.len();
                let last = page.last().expect("not empty").0.clone();
                for (id, data) in page {
                    run.tick()?;
                    let d = run.present(&meta, &id, data);
                    f(id, d)?;
                }
                let mut l = last;
                l.push(0);
                from = Some(l);
                if n < 10_000 {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn execute(run: &Run, rq: &Resolved, cands: Cands, lists: &Lists, owner: &str, ctx: &mut RunCtx) -> QResult<ResultSet> {
    let meta = run.meta(&rq.file).ok_or_else(|| QueryError::new("query.unknown_file", rq.file.clone()))?;
    if rq.verb.aggregates() {
        return aggregate_run(run, rq, cands, &meta);
    }
    // Which exploded expression (if any) multiplies rows.
    let explode = rq.sort.iter().find(|s| s.explode).and_then(|s| s.expr.clone());
    let mut rows: Vec<Row> = Vec::new();
    let max_cells = run.limits.max_cells;
    let mut cells_held = 0usize;
    let sort_all: Vec<&RSort> = rq.breaks.iter().chain(rq.sort.iter()).collect();
    visit(run, rq, cands, |id, data| {
        if let Some(c) = &rq.select {
            if !run.eval_cond(c, &meta, &id, &data, &EvalOpt::default())? {
                return Ok(());
            }
        }
        // WHEN: which values of each group this record shows.
        let mut keeps: Vec<(String, Vec<usize>)> = Vec::new();
        for w in &rq.when {
            let n = group_len(&meta, &w.group, &data);
            let mut keep = Vec::new();
            for i in 0..n {
                let opt = EvalOpt { vi: Some(VPin { group: Some(w.group.clone()), pos: 0, i }), pin: None };
                if run.eval_cond(&w.cond, &meta, &id, &data, &opt)? {
                    keep.push(i);
                }
            }
            keeps.push((w.group.clone(), keep));
        }
        let elements = match &explode {
            None => vec![EvalOpt::default()],
            Some(e) => explode_options(run, &meta, e, &id, &data)?,
        };
        for opt in elements {
            let mut cells = Vec::with_capacity(rq.columns.len());
            for col in &rq.columns {
                let cell = match &col.expr {
                    None => Cell::Text(String::from_utf8_lossy(&id).into_owned()),
                    Some(e) => {
                        let (mut c, _) = run.eval_expr(e, &meta, &id, &data, &opt)?;
                        if let RExpr::Path(p) = e {
                            if p.hops.is_empty() {
                                if let Last::Field { pos, .. } = &p.last {
                                    let g = meta.def.as_ref().and_then(|d| d.field_at(*pos)).and_then(|f| f.group.clone());
                                    if let Some(g) = g {
                                        if let Some((_, keep)) = keeps.iter().find(|(kg, _)| *kg == g) {
                                            c = filter_cell(c, keep);
                                        }
                                    }
                                }
                            }
                        }
                        c
                    }
                };
                cells.push(cell);
            }
            let mut keys = Vec::new();
            let mut breaks = Vec::new();
            for (n, s) in sort_all.iter().enumerate() {
                let (k, t) = match &s.expr {
                    None if s.natural => {
                        let t = String::from_utf8_lossy(&id).into_owned();
                        let mut k = vec![1];
                        k.extend(text::natural::natural_key(&t, false));
                        (k, t)
                    }
                    None => (id_key(&rq.id_type, &id), String::from_utf8_lossy(&id).into_owned()),
                    Some(e) => {
                        // every key sees the row's exploded element: a BREAK ON of the exploded path (or of another member of
                        // its group) breaks on the value the row shows, not on the record's first value.  A key the pin does
                        // not concern (a single-valued field, another group) is read as it always was.
                        let o = opt.clone();
                        let (_, leaves) = run.eval_expr(e, &meta, &id, &data, &o)?;
                        let k = if s.natural && !matches!(e, RExpr::Path(p) if p.natural) { natural_key_of_leaves(&leaves, e.path().ci) } else { key_of_leaves(&leaves) };
                        (k, first_text(&leaves))
                    }
                };
                keys.push(k);
                if n < rq.breaks.len() {
                    breaks.push(t);
                }
            }
            cells_held += cells.iter().map(|c| c.cells()).sum::<usize>();
            if cells_held > max_cells {
                return Err(limit_err(format!("the answer would hold more than {} cells", max_cells)));
            }
            rows.push(Row { id: id.clone(), cells, keys, breaks });
        }
        Ok(())
    })?;
    // Sort: breaks, then BY keys, then the id ascending.
    if !sort_all.is_empty() {
        // a break on the very path a BY key sorts takes that key's direction (BY x DESC BREAK ON x: the groups run down)
        let desc: Vec<bool> = sort_all
            .iter()
            .enumerate()
            .map(|(n, s)| match (&s.expr, n < rq.breaks.len()) {
                (Some(e), true) => rq.sort.iter().find(|k| k.expr.as_ref().is_some_and(|ke| ke.path().text == e.path().text)).map_or(s.desc, |k| k.desc),
                _ => s.desc,
            })
            .collect();
        let idt = rq.id_type.clone();
        rows.sort_by(|a, b| {
            for (i, d) in desc.iter().enumerate() {
                let o = a.keys[i].cmp(&b.keys[i]);
                if o != Ordering::Equal {
                    return if *d { o.reverse() } else { o };
                }
            }
            id_key(&idt, &a.id).cmp(&id_key(&idt, &b.id))
        });
    }
    let total_found = rows.len() as u64;
    let mut limited = false;
    if let Some(n) = rq.limit {
        if (rows.len() as u64) > n {
            rows.truncate(n as usize);
            limited = true;
        }
    }
    if rq.verb == Verb::Select {
        let ids: Vec<Vec<u8>> = rows.iter().map(|r| r.id.clone()).collect();
        let count = ids.len() as u64;
        let data = ListData { file: rq.file.clone(), ids: std::sync::Arc::new(ids) };
        let mut generation = 0;
        match &rq.to {
            Some(name) => generation = lists.put(owner, name, data)?,
            None => ctx.list0 = Some(data),
        }
        return Ok(ResultSet { selected: Some(Selected { name: rq.to.clone(), file: rq.file.clone(), count, generation }), row_count: count, ..ResultSet::default() });
    }
    let columns: Vec<ColMeta> = rq
        .columns
        .iter()
        .map(|c| match &c.expr {
            None => ColMeta { name: c.name.clone(), heading: c.heading.clone(), ty: rq.id_type.name(), many: false },
            Some(e) => ColMeta { name: c.name.clone(), heading: c.heading.clone(), ty: type_name(e), many: e.many() },
        })
        .collect();
    let mut rs = ResultSet { columns, heading: rq.heading.clone(), footing: rq.footing.clone(), limited, row_count: rows.len() as u64, ..ResultSet::default() };
    let _ = total_found;
    // Totals, breaks and percents over the rows kept.
    let has_accum = rq.columns.iter().any(|c| !c.accum.is_empty());
    let nums = |col: usize, row: &Row| -> Vec<Decimal> {
        let mut t = Vec::new();
        row.cells[col].flat(&mut t);
        t.iter().filter_map(|s| Decimal::parse(s).ok()).collect()
    };
    let accumulate = |rows: &[&Row], col: usize, f: AggFn, ty: &FieldType| -> Option<String> {
        let all: Vec<Decimal> = rows.iter().flat_map(|r| nums(col, r)).collect();
        match f {
            AggFn::Sum => Some(format_decimal(&all.iter().fold(Decimal::ZERO, |a, d| a.add(d).unwrap_or(a)), ty)),
            AggFn::Average => {
                if all.is_empty() {
                    None
                } else {
                    let s = all.iter().fold(Decimal::ZERO, |a, d| a.add(d).unwrap_or(a));
                    s.div(&Decimal::from_i64(all.len() as i64)).ok().map(|d| d.round(text::decimal::DISPLAY_PRECISION).to_string_precision(text::decimal::DISPLAY_PRECISION))
                }
            }
            AggFn::Min => all.iter().min().map(|d| d.to_string_precision(28)),
            AggFn::Max => all.iter().max().map(|d| d.to_string_precision(28)),
            AggFn::Count => Some(all.len().to_string()),
        }
    };
    if has_accum {
        let refs: Vec<&Row> = rows.iter().collect();
        for (ci, c) in rq.columns.iter().enumerate() {
            let ty = c.expr.as_ref().map_or(FieldType::Text, |e| e.ty());
            for f in &c.accum {
                if let Some(v) = accumulate(&refs, ci, *f, &ty) {
                    rs.totals.push(Total { column: ci, func: f.name(), value: v });
                }
            }
        }
        // Breaks: one subtotal per level when its key changes.
        let nb = rq.breaks.len();
        for level in (0..nb).rev() {
            let mut start = 0usize;
            for i in 0..rows.len() {
                let boundary = i + 1 == rows.len() || rows[i + 1].breaks[..=level] != rows[i].breaks[..=level];
                if boundary {
                    let group: Vec<&Row> = rows[start..=i].iter().collect();
                    let mut vals = Vec::new();
                    for (ci, c) in rq.columns.iter().enumerate() {
                        let ty = c.expr.as_ref().map_or(FieldType::Text, |e| e.ty());
                        for f in &c.accum {
                            if let Some(v) = accumulate(&group, ci, *f, &ty) {
                                vals.push(Total { column: ci, func: f.name(), value: v });
                            }
                        }
                    }
                    rs.subtotals.push(Subtotal { after_row: i, key: rows[i].breaks[level].clone(), values: vals });
                    start = i + 1;
                }
            }
        }
        rs.subtotals.sort_by_key(|s| s.after_row);
    }
    for (ci, c) in rq.columns.iter().enumerate() {
        if c.percent {
            let sum = rows.iter().flat_map(|r| nums(ci, r)).fold(Decimal::ZERO, |a, d| a.add(&d).unwrap_or(a));
            for r in rows.iter_mut() {
                let v = nums(ci, r).into_iter().next();
                r.cells[ci] = match (v, sum.is_zero()) {
                    (Some(v), false) => Cell::Text(v.mul(&Decimal::from_i64(100)).and_then(|x| x.div(&sum)).map(|d| d.round(2).to_string_precision(2)).unwrap_or_default()),
                    _ => Cell::Null,
                };
            }
            rs.columns[ci].ty = "number".into();
        }
    }
    // Audit the reads of sensitive data: one entry per record returned.
    if !rows.is_empty() && (meta.row.sensitive || rq.columns.iter().any(|c| c.expr.as_ref().is_some_and(|e| e.path().sensitive && e.path().hops.is_empty()))) {
        let fields: Vec<u32> = rq.columns.iter().filter_map(|c| c.expr.as_ref().and_then(|e| if let (Last::Field { pos, .. }, true) = (&e.path().last, e.path().hops.is_empty()) { Some(*pos) } else { None })).collect();
        for r in &rows {
            if !run.host.audit_read(&rq.file, &r.id, &fields) {
                return Err(QueryError::new("query.audit", "the audit trail could not be written, so the records were not returned".into()));
            }
        }
    }
    rs.rows = if rq.no_detail { Vec::new() } else { rows.into_iter().map(|r| r.cells).collect() };
    Ok(rs)
}

pub(crate) fn group_len(meta: &FileMeta, group: &str, data: &[u8]) -> usize {
    let Some(d) = &meta.def else { return 0 };
    d.group_members(group).iter().map(|f| catalog::rec::nested(catalog::rec::field_slice(data, f.pos), f.shape).len()).max().unwrap_or(0)
}

fn filter_cell(c: Cell, keep: &[usize]) -> Cell {
    match c {
        Cell::List(v) => Cell::List(v.into_iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, x)| x).collect()),
        other => other,
    }
}

/// One `EvalOpt` per element of the exploded expression.
fn explode_options(run: &Run, meta: &Rc<FileMeta>, e: &RExpr, id: &[u8], data: &[u8]) -> QResult<Vec<EvalOpt>> {
    let p = e.path();
    if p.hops.is_empty() {
        let Last::Field { pos, shape, .. } = &p.last else { return Ok(vec![EvalOpt::default()]) };
        let group = meta.def.as_ref().and_then(|d| d.field_at(*pos)).and_then(|f| f.group.clone());
        let n = match &group {
            Some(g) => group_len(meta, g, data),
            None => catalog::rec::nested(catalog::rec::field_slice(data, *pos), *shape).len(),
        };
        if n == 0 {
            return Ok(vec![EvalOpt::default()]);
        }
        return Ok((0..n).map(|i| EvalOpt { vi: Some(VPin { group: group.clone(), pos: *pos, i }), pin: None }).collect());
    }
    let first = &p.hops[0];
    if p.hops.iter().skip(1).any(|h| h.to_many()) {
        return Err(QueryError::new("query.fan_out", "EXPLODE explodes the FIRST one-to-many step of a path; a path with a second one-to-many step is not exploded".into()));
    }
    if !first.to_many() {
        return Err(QueryError::new("query.fan_out", "EXPLODE on a path explodes its first step, which must be one-to-many".into()));
    }
    let n = run.hop_targets(first, id, data)?.len();
    if n == 0 {
        return Ok(vec![EvalOpt::default()]);
    }
    let key = hop_key(first);
    Ok((0..n).map(|i| EvalOpt { vi: None, pin: Some((key.clone(), i)) }).collect())
}

// ---- aggregate verbs -------------------------------------------------------------------------

#[derive(Default)]
struct ColAcc {
    n: u64,
    sum: Option<Decimal>,
    nums: u64,
    min: Option<(Vec<u8>, String)>,
    max: Option<(Vec<u8>, String)>,
    distinct: std::collections::HashSet<Vec<u8>>,
}

struct Group {
    keys_display: Vec<Cell>,
    records: u64,
    cols: Vec<ColAcc>,
}

fn aggregate_run(run: &Run, rq: &Resolved, cands: Cands, meta: &Rc<FileMeta>) -> QResult<ResultSet> {
    let mut groups: BTreeMap<Vec<Vec<u8>>, Group> = BTreeMap::new();
    let ncols = rq.columns.len();
    let explode_per = rq.per.iter().any(|(_, ex, _)| *ex);
    visit(run, rq, cands, |id, data| {
        if let Some(c) = &rq.select {
            if !run.eval_cond(c, meta, &id, &data, &EvalOpt::default())? {
                return Ok(());
            }
        }
        // The key(s) of the groups this record counts in.
        let mut keysets: Vec<(Vec<Vec<u8>>, Vec<Cell>)> = vec![(Vec::new(), Vec::new())];
        for (e, ex, _) in &rq.per {
            let (keys_here, texts): (Vec<Vec<u8>>, Vec<Cell>) = match e {
                None => (vec![id_key(&rq.id_type, &id)], vec![Cell::Text(String::from_utf8_lossy(&id).into_owned())]),
                Some(e) => {
                    let (_, leaves) = run.eval_expr(e, meta, &id, &data, &EvalOpt::default())?;
                    if *ex {
                        let vals: Vec<&Leaf> = leaves.iter().filter(|l| !matches!(l, Leaf::Missing)).collect();
                        if vals.is_empty() {
                            (vec![vec![0]], vec![Cell::Null])
                        } else {
                            let mut ks = Vec::new();
                            let mut ts = Vec::new();
                            for l in vals {
                                ks.push(key_of_leaves(std::slice::from_ref(l)));
                                ts.push(Cell::Text(first_text(std::slice::from_ref(l))));
                            }
                            (ks, ts)
                        }
                    } else {
                        let t = first_text(&leaves);
                        (vec![key_of_leaves(&leaves)], vec![if t.is_empty() { Cell::Null } else { Cell::Text(t) }])
                    }
                }
            };
            let mut next = Vec::new();
            for (ks, ds) in &keysets {
                for (k, t) in keys_here.iter().zip(texts.iter()) {
                    let mut ks2 = ks.clone();
                    ks2.push(k.clone());
                    let mut ds2 = ds.clone();
                    ds2.push(t.clone());
                    next.push((ks2, ds2));
                }
            }
            keysets = next;
        }
        let _ = explode_per;
        // The column leaves, once per record.
        let mut col_leaves: Vec<Vec<Leaf>> = Vec::with_capacity(ncols);
        for c in &rq.columns {
            match &c.expr {
                Some(e) => col_leaves.push(run.eval_expr(e, meta, &id, &data, &EvalOpt::default())?.1),
                None => col_leaves.push(vec![Leaf::Val(String::from_utf8_lossy(&id).into_owned(), id_key(&rq.id_type, &id)[1..].to_vec())]),
            }
        }
        for (ks, ds) in keysets {
            let g = groups.entry(ks).or_insert_with(|| Group { keys_display: ds, records: 0, cols: (0..ncols).map(|_| ColAcc::default()).collect() });
            g.records += 1;
            for (ci, leaves) in col_leaves.iter().enumerate() {
                let a = &mut g.cols[ci];
                for l in leaves {
                    match l {
                        Leaf::Val(t, k) => {
                            a.n += 1;
                            if rq.verb == Verb::CountDistinct {
                                a.distinct.insert(k.clone());
                            }
                            if matches!(rq.verb, Verb::Sum | Verb::Average) {
                                let d = Decimal::parse(t).map_err(|e| QueryError::new("query.number", format!("{}: {}", t, e)))?;
                                a.sum = Some(a.sum.unwrap_or(Decimal::ZERO).add(&d).map_err(|e| QueryError::new("query.number", format!("the sum overflows: {}", e)))?);
                                a.nums += 1;
                            }
                            if a.min.as_ref().is_none_or(|(mk, _)| k < mk) {
                                a.min = Some((k.clone(), t.clone()));
                            }
                            if a.max.as_ref().is_none_or(|(mk, _)| k > mk) {
                                a.max = Some((k.clone(), t.clone()));
                            }
                        }
                        Leaf::Invalid(_) => a.n += 1,
                        Leaf::Missing => {}
                    }
                }
            }
        }
        Ok(())
    })?;
    // No PER and no records: one row of empty aggregates.
    if rq.per.is_empty() && groups.is_empty() {
        groups.insert(Vec::new(), Group { keys_display: Vec::new(), records: 0, cols: (0..ncols).map(|_| ColAcc::default()).collect() });
    }
    let mut columns: Vec<ColMeta> = Vec::new();
    for (e, _, name) in &rq.per {
        let (ty, many) = match e {
            Some(e) => (e.ty().name(), false),
            None => (rq.id_type.name(), false),
        };
        columns.push(ColMeta { name: name.clone(), heading: name.clone(), ty, many });
    }
    let verb = rq.verb;
    if verb == Verb::Count && rq.columns.is_empty() {
        columns.push(ColMeta { name: "COUNT".into(), heading: "COUNT".into(), ty: "integer".into(), many: false });
    }
    for c in &rq.columns {
        let (label, ty) = match verb {
            Verb::Count => (format!("COUNT({})", c.name), "integer".to_string()),
            Verb::CountDistinct => (format!("COUNT DISTINCT({})", c.name), "integer".to_string()),
            // a total keeps the scale of the field it sums: the column says `number(2)`, so every shape of the answer
            // (JSON, text, CSV) writes "60.00" whatever text the stored value had
            Verb::Sum => (format!("SUM({})", c.name), c.expr.as_ref().map_or("number".to_string(), |e| match e.path().ty {
                FieldType::Number(Some(s)) => format!("number({})", s),
                _ => "number".to_string(),
            })),
            Verb::Average => (format!("AVERAGE({})", c.name), "number".to_string()),
            Verb::Min => (format!("MIN({})", c.name), c.expr.as_ref().map_or("text".into(), |e| e.ty().name())),
            _ => (format!("MAX({})", c.name), c.expr.as_ref().map_or("text".into(), |e| e.ty().name())),
        };
        columns.push(ColMeta { name: label.clone(), heading: label, ty, many: false });
    }
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    for g in groups.values() {
        let mut row: Vec<Cell> = g.keys_display.clone();
        if verb == Verb::Count && rq.columns.is_empty() {
            row.push(Cell::Text(g.records.to_string()));
        }
        for (ci, c) in rq.columns.iter().enumerate() {
            let a = &g.cols[ci];
            let ty = c.expr.as_ref().map_or(FieldType::Text, |e| e.path().ty.clone());
            row.push(match verb {
                Verb::Count => Cell::Text(a.n.to_string()),
                Verb::CountDistinct => Cell::Text(a.distinct.len().to_string()),
                Verb::Sum => Cell::Text(format_decimal(&a.sum.unwrap_or(Decimal::ZERO), &ty)),
                Verb::Average => match a.sum {
                    Some(s) if a.nums > 0 => Cell::Text(s.div(&Decimal::from_i64(a.nums as i64)).map(|d| d.round(text::decimal::DISPLAY_PRECISION).to_string_precision(text::decimal::DISPLAY_PRECISION)).map_err(|e| QueryError::new("query.number", e.to_string()))?),
                    _ => Cell::Null,
                },
                Verb::Min => a.min.as_ref().map_or(Cell::Null, |(_, t)| Cell::Text(t.clone())),
                _ => a.max.as_ref().map_or(Cell::Null, |(_, t)| Cell::Text(t.clone())),
            });
        }
        rows.push(row);
    }
    let mut rs = ResultSet { columns, row_count: rows.len() as u64, heading: rq.heading.clone(), footing: rq.footing.clone(), ..ResultSet::default() };
    if let Some(n) = rq.limit {
        if rows.len() as u64 > n {
            rows.truncate(n as usize);
            rs.limited = true;
        }
    }
    rs.rows = rows;
    Ok(rs)
}
