// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The batch envelope (interface step V3, section 13): `POST /dbs/{db}/batch {atomic, items: [{op, file, id, fields?, if_match?}]}`
//! answers `{results: [{index, ok, status, body | problem}]}`.  Atomic is the default: a failure answers the failing item's own status
//! and problem, with `pointer: "/items/N"`, and nothing was applied.  A non-atomic batch is always 200, a result per item.
//! It replaces `/transaction`, which is refused naming it.

use crate::err::{refuse_old_members, ApiError, ApiResult};
use crate::records::{parse_items, run_ops, Done};
use crate::Ctx;
use auth::jx::{self, Get};
use http::Response;
use text::json::Json;

fn result_of(index: usize, d: &Done) -> Json {
    jx::obj(vec![("index", jx::n(index as u64)), ("ok", jx::b(true)), ("status", jx::n(d.status as u64)), ("body", d.body.clone())])
}

pub fn batch(ctx: &mut Ctx) -> ApiResult<Response> {
    let b = ctx.json_body()?;
    refuse_old_members(&b, &[("ops", "items")])?;
    let atomic = match b.get("atomic") {
        None | Some(Json::Null) => true,
        Some(Json::Bool(x)) => *x,
        Some(_) => return Err(ApiError::bad("The atomic member is true or false. Send one of them, or leave it out for true.")),
    };
    let items = b.arr("items").ok_or_else(|| ApiError::bad("The items member must be a list. Send {\"items\": [...]}."))?;
    if items.is_empty() || items.len() > limits::TRANSACTION_OPS {
        return Err(ApiError::bad(format!("A transaction has 1 to {} operations. Send between those.", limits::TRANSACTION_OPS)));
    }
    let mut results = Vec::new();
    if atomic {
        let ops = parse_items(ctx, items, 0, true)?;
        let done = run_ops(ctx, &ops)?;
        for (i, d) in done.iter().enumerate() {
            results.push(result_of(i, d));
        }
    } else {
        for (i, item) in items.iter().enumerate() {
            let one = parse_items(ctx, std::slice::from_ref(item), i, false).and_then(|ops| run_ops(ctx, &ops));
            match one {
                Ok(d) => results.push(result_of(i, &d[0])),
                Err(e) => {
                    // each refused item of a batch that goes on leaves its own entry (an atomic batch refused whole leaves one for the whole)
                    if let Ok(dbh) = ctx.dbh() {
                        crate::refused::note_item(ctx, dbh, "api", item.str("file").unwrap_or(""), item.str("id").unwrap_or(""), item.str("op") == Some("delete"), &e);
                    }
                    let e = if e.extra.iter().any(|(k, _)| k == "pointer") { e } else { crate::records::at(i, e) };
                    results.push(jx::obj(vec![("index", jx::n(i as u64)), ("ok", jx::b(false)), ("status", jx::n(e.status as u64)), ("problem", e.problem_json(Some(&ctx.req_id)))]));
                }
            }
        }
    }
    Ok(Response::new(200).json(jx::obj(vec![("results", Json::Arr(results))]).to_text()))
}
