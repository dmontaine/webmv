// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-29 FD29-3 / C21: every caller that runs a query with `RunCtx::default()` refuses `TO` in the engine (the engine's own test is
//! `query/tests/lists.rs`).  Here the callers are held to it: bulk, the table, the apps and the report runner pass the default context (a
//! closed `may_make_list`), and only `api/src/queries.rs` (the query route, for a session or a token with `create`, never MCP) opens it.

use std::path::PathBuf;

fn src(rel: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {}", p.display(), e))
}

#[test]
fn bulk_table_apps_and_the_report_runner_run_with_a_default_context() {
    for f in ["src/bulk.rs", "src/table.rs", "src/apps.rs", "../report/src/run.rs"] {
        let text = src(f);
        assert!(text.contains("&mut RunCtx::default()"), "{} runs queries with the default context", f);
        assert!(!text.contains("may_make_list"), "{} never opens may_make_list: a list can be made only by a query the person runs", f);
        // every call of the engine's run in the file passes the default context
        for (i, _) in text.match_indices("engine.run(") {
            let call: String = text[i..].lines().next().unwrap_or("").to_string();
            assert!(call.contains("RunCtx::default()"), "{}: {}", f, call);
        }
    }
}

#[test]
fn only_the_query_route_opens_may_make_list_and_never_for_mcp_or_a_token_without_create() {
    let q = src("src/queries.rs");
    // (authz-0a: "never MCP" is `agent.write` asked of `decide`, no longer a read of `ctx.mcp`; the rule is the same)
    assert!(q.contains("run_ctx.may_make_list = agent_never_writes(ctx, p, \"\").is_ok() && ctx.require_scope(\"create\").is_ok();"));
    // a saved query (`run_saved`) passes false: the engine refuses TO in it
    assert!(q.contains("Input::Tree(&tree), params, false)"));
}
