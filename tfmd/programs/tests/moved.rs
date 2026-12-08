// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! What the move to format 2 splits out of the old programs keyspace must still LIST through the
//! commands that read it: the live deployment (and a program deployed under a dotted name), a
//! trusted program's approval, a job and its runs.  Run on a copy of the format-1 fixture.

use db::migrate::{migrate_database, Options, Outcome};
use programs::{approve, deploy::Registry, jobs};
use std::path::PathBuf;

#[test]
fn a_moved_database_lists_its_approval_its_deployment_and_its_jobs() {
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cleanroom/fixtures/format1");
    if !fx.join("data").is_dir() {
        eprintln!("the format-1 fixture is not there: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("tfmd-moved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("data")).unwrap();
    for e in std::fs::read_dir(fx.join("data")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), root.join("data").join(e.file_name())).unwrap();
    }
    std::fs::copy(fx.join("master.hex"), root.join("master.hex")).unwrap();
    std::fs::set_permissions(root.join("master.hex"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let master = db::master::load(&root.join("master.hex")).unwrap();
    // What the old build lists, read the way the commands read it, is what the new one lists.
    let base = root.join("data").join("main");
    // (a time with three fraction digits stops the move until S3: this test goes past it)
    let opts = Options { ignore_refusals: true, ..Options::default() };
    match migrate_database(&base, &master, false, &opts).unwrap() {
        Outcome::Moved(_) => {}
        other => panic!("{:?}", other),
    }
    let d = db::Database::open(&base, &master).unwrap();
    let st = d.store();
    // the approval of the trusted program, stored in TRUST
    let ap = approve::list(st.as_ref()).unwrap();
    assert_eq!(ap.iter().map(|a| (a.name.as_str(), a.definer)).collect::<Vec<_>>(), vec![("order.total", true)]);
    // the live deployment loads, but the old program (a bare `end` closing `read ... else`, B0240) no longer compiles: it is
    // not callable, its source is still the deployed one, and the approval is of that source and is kept and listed as
    // needing conversion (names decision 6 of 30 Nov 2026)
    let reg = Registry::new(d.catalog().scope);
    let live = reg.current(&d, d.catalog().state().version).unwrap();
    assert!(!live.infos.contains_key("order.total"), "the old program no longer compiles");
    // (names stage 2 part B: the first refusal of that program is now its `open`, B0258; the bare `end` of the `read ... else` is still refused)
    assert!(live.problems.iter().any(|p| p.name == "order.total" && p.held && (p.code == "B0258" || p.code == "B0240")), "{:?}", live.problems);
    // (DF-55) it is a held stub: in the deployment, not callable
    assert!(live.held("order.total").is_some() && live.deployment.broken("order.total").is_some());
    let (_, sources) = programs::deploy::read_sources(st.as_ref()).unwrap();
    let src = sources.get("order.total").expect("the dotted program's source is still the live one");
    assert_eq!(programs::hex(&crypto::hash(src.as_bytes())), ap[0].digest, "the approval is of this source");
    let un = approve::uncompiled(&live, &ap);
    assert_eq!(un.len(), 1);
    assert_eq!((un[0].0.name.as_str(), un[0].1.as_deref()), ("order.total", Some("B0258")));
    let text = approve::listing(&live, &ap, false);
    assert!(text.contains("order.total") && text.contains("needs conversion: wmv basic convert order.total"), "{}", text);
    let json = approve::listing(&live, &ap, true);
    assert!(json.contains(r#""compiles":false"#) && json.contains(r#""problem":"B0258""#) && json.contains(&ap[0].digest), "{}", json);
    let (meta, versions) = reg.versions(&d).unwrap();
    assert_eq!((meta.live, versions.len()), (1, 2), "one live version and one candidate");
    // the job and its run
    let jobs_listed = jobs::list(st.as_ref()).unwrap();
    assert_eq!(jobs_listed.len(), 1);
    assert_eq!(jobs::runs(st.as_ref(), &jobs_listed[0].id, 10).unwrap().len(), 1);
    assert!(jobs::policy(st.as_ref(), &jobs_listed[0].id).is_ok());
    drop(d);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_program_deployed_under_a_dotted_name_loads_but_cannot_be_deployed_again() {
    let src = "subroutine order.total(order.id as text, total as number out) api runs as developer\ntotal = 0\nreturn\n".to_string();
    // a new deploy still refuses the dot (B0207), naming `wmv basic convert`
    let e = Registry::prepare(&[("order.total".to_string(), src)]);
    let text = match e {
        Err(e) => format!("{:?}", e),
        Ok(p) => p.diags.iter().map(|d| format!("{} {}", d.code, d.message)).collect::<Vec<_>>().join("; "),
    };
    assert!(text.contains("B0207"), "a deploy of a dotted name must be refused: {}", text);
}
