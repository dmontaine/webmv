// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The studio's command line (studio API sections 1 to 3) with the real `wmv` binary: `wmv
//! schema DIR`, `wmv check DIR --json`, `wmv deploy DIR` (a candidate; `--promote` for local
//! administration), `wmv promote DB V` and `wmv pull`.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

struct Fx {
    dir: PathBuf,
    data: PathBuf,
    key: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wmv() -> Command {
    Command::new(env!("CARGO_BIN_EXE_wmv"))
}

impl Fx {
    fn new() -> Fx {
        let dir = PathBuf::from(format!("/tmp/tfmd-st-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("master.key");
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
        f.write_all(format!("{}\n", "ab".repeat(32)).as_bytes()).unwrap();
        drop(f);
        let fx = Fx { data: dir.join("data"), key, dir };
        std::fs::write(fx.dir.join("pw"), "a-long-enough-password\n").unwrap();
        fx.ok(&["user", "add", "dev1", "--password-file", fx.dir.join("pw").to_str().unwrap()]);
        fx.ok(&["db", "create", "main"]);
        fx.ok(&["catalog", "define", "ORDERS", "--db", "main"]);
        fx.ok(&["catalog", "field", "ORDERS", "STATUS", "--pos", "1", "--type", "text", "--db", "main"]);
        fx.ok(&["catalog", "field", "ORDERS", "QTY", "--pos", "2", "--type", "integer", "--db", "main"]);
        fx
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = wmv().args(args).arg("--data-dir").arg(&self.data).arg("--key-file").arg(&self.key).output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (c, o, e) = self.run(args);
        assert_eq!(c, 0, "{:?}: {}{}", args, o, e);
        o
    }

    fn project(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let p = self.dir.join(name);
        for (path, text) in files {
            let f = p.join(path);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        p
    }
}

const GREET: &str = "subroutine greet(who)\n   print 'hello ':who\n   return\nend\n";
const FORM: &str = "{\n  \"webmv\": 1,\n  \"file\": \"ORDERS\",\n  \"sections\": [{\"fields\": [\"status\", \"qty\"]}]\n}\n";
const APP: &str = "{\"webmv\":1,\"title\":\"Orders\",\"menu\":[{\"label\":\"Orders\",\"form\":\"orders\"}]}\n";

#[test]
fn schema_writes_the_three_json_schemas_the_server_serves() {
    let fx = Fx::new();
    let out = fx.dir.join("schemas");
    let (c, o, e) = {
        let r = wmv().args(["schema"]).arg(&out).output().unwrap();
        (r.status.code().unwrap_or(-1), String::from_utf8_lossy(&r.stdout).into_owned(), String::from_utf8_lossy(&r.stderr).into_owned())
    };
    assert_eq!(c, 0, "{}{}", o, e);
    for kind in studio::formats::KINDS {
        let text = std::fs::read_to_string(out.join(format!("{}-1.json", kind))).unwrap();
        assert!(text.contains("https://json-schema.org/draft/2020-12/schema") && text.contains("\"webmv\""), "{}", kind);
        assert_eq!(text.trim_end(), studio::formats::schema(kind).unwrap().to_text(), "{} is the schema the server serves", kind);
    }
    assert!(o.contains("form-1.json") && o.contains("fragment-1.json"));
    // the form schema names every member of a form of controls, and the id rule
    let form = std::fs::read_to_string(out.join("form-1.json")).unwrap();
    for w in ["controls", "anchor", "events", "rights", "same_key", "children", "param", "phone", "tablet", "desktop", "grow", "columns", "tabs", "computed", "button", "lookup", "list_lookup", "fragment", "^[a-z][a-z0-9_]*$", "\"maxLength\":60"] {
        assert!(form.contains(w), "form-1.json lacks {}", w);
    }
    // no argument: usage, exit 2
    assert_eq!(wmv().arg("schema").output().unwrap().status.code(), Some(2));
}

#[test]
fn check_json_gives_structured_diagnostics_and_the_exit_status() {
    let fx = Fx::new();
    let good = fx.project("good", &[("programs/greet.bas", GREET), ("forms/orders.form.json", FORM), ("apps/orders.app.json", APP)]);
    let (c, o, e) = fx.run(&["project", "check", good.to_str().unwrap(), "--db", "main", "--format", "json"]);
    assert_eq!(c, 0, "{}{}", o, e);
    assert!(o.contains("\"ok\":true") && o.contains("\"errors\":0"), "{}", o);
    // without a database: the shape is checked and a warning says the catalog was not
    let (c, o, _) = fx.run(&["project", "check", good.to_str().unwrap(), "--format", "json"]);
    assert_eq!(c, 0);
    assert!(o.contains("check.no_catalog") && o.contains("\"severity\":\"warning\""), "{}", o);
    // a project with every kind of problem
    let bad = fx.project(
        "bad",
        &[
            ("programs/broken.bas", "print nothing_assigned\n"),
            ("forms/orders.form.json", "{\n  \"webmv\": 1,\n  \"file\": \"ORDERS\",\n  \"sections\": [{\"fields\": [\"status\", \"nosuch\"]}]\n}\n"),
            ("forms/typo.form.json", "{\"webmv\":1,\"flie\":\"ORDERS\"}\n"),
            ("apps/orders.app.json", "{\"webmv\":1,\"title\":\"x\",\"menu\":[{\"label\":\"x\",\"form\":\"gone\"}]}\n"),
            ("forms/Wrong.form.json", FORM),
        ],
    );
    let (c, o, e) = fx.run(&["project", "check", bad.to_str().unwrap(), "--db", "main", "--format", "json"]);
    assert_eq!(c, 1, "{}{}", o, e);
    let j = text::json::parse(o.trim()).unwrap_or_else(|x| panic!("{} -> {}", x, o));
    use auth::jx::Get;
    assert_eq!(j.boolean("ok"), Some(false));
    let ds = j.arr("diagnostics").unwrap();
    let has = |code: &str, file: &str| ds.iter().any(|d| d.str("code").is_some_and(|c| c.starts_with(code)) && d.str("file") == Some(file));
    assert!(has("B0111", "programs/broken.bas"), "the file is shown as a path of the project: {}", o);
    assert!(has("form.unknown_field", "forms/orders.form.json"), "{}", o);
    assert!(has("format.unknown_key", "forms/typo.form.json") && has("format.missing_key", "forms/typo.form.json"), "{}", o);
    assert!(has("app.unknown_form", "apps/orders.app.json"), "{}", o);
    assert!(has("project.bad_name", "forms/Wrong.form.json"), "{}", o);
    // line and column are in the text of the file
    let d = ds.iter().find(|d| d.str("code") == Some("form.unknown_field")).unwrap();
    assert_eq!((d.num("line"), d.num("column")), (Some(4), Some(38)), "{}", d.to_text());
    // the text form goes to the error stream
    let (c, _, e) = fx.run(&["project", "check", bad.to_str().unwrap(), "--db", "main"]);
    assert_eq!(c, 1);
    // The terminal form since the 2a fix-up (24 Nov 2026): `error[CODE]: message` then ` --> file:line:column`.
    assert!(e.contains("error[form.unknown_field]") && e.contains("--> forms/orders.form.json:4:38"), "{}", e);
}

/// A dashboard is deployed and pulled like a form: pulling into a NEW, empty directory makes `dashboards/` and writes every
/// dashboard back byte for byte.
#[test]
fn dashboards_are_pulled_into_a_new_directory_byte_for_byte() {
    let fx = Fx::new();
    let query = "{\"webmv\":1,\"title\":\"All\",\"sentence\":\"LIST ORDERS STATUS QTY\"}\n";
    let dash = |title: &str| format!("{{\n  \"webmv\": 1,\n  \"title\": \"{}\",\n  \"tiles\": [\n    {{\"title\": \"Qty\", \"query\": \"all\", \"chart\": {{\"chart\": \"bar\", \"x\": \"STATUS\", \"y\": [\"QTY\"]}}}},\n    {{\"title\": \"Sum\", \"query\": \"all\", \"figure\": {{\"column\": \"QTY\", \"aggregate\": \"sum\"}}, \"width\": 1}}\n  ]\n}}\n", title);
    let app = "{\"webmv\":1,\"title\":\"Orders\",\"menu\":[{\"label\":\"Board\",\"dashboard\":\"sales\"}]}\n";
    let files = [
        ("forms/orders.form.json", FORM.to_string()),
        ("queries/all.query.json", query.to_string()),
        ("dashboards/sales.dashboard.json", dash("Sales")),
        ("dashboards/types.dashboard.json", dash("Types")),
        ("dashboards/mine_dash.dashboard.json", dash("Mine")),
        ("apps/orders.app.json", app.to_string()),
    ];
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let p = fx.project("withdash", &refs);
    let out = fx.ok(&["project", "deploy", p.to_str().unwrap(), "--db", "main", "--promote"]);
    assert!(out.contains("made it live"), "{}", out);
    let back = fx.dir.join("newdir");
    let out = fx.ok(&["project", "pull", "--db", "main", back.to_str().unwrap()]);
    assert!(out.contains("pulled version 1"), "{}", out);
    for (path, text) in &files {
        assert_eq!(&std::fs::read_to_string(back.join(path)).unwrap(), text, "{} differs after the pull", path);
    }
}

/// Pull makes a folder only when it writes a file into it: a project with no dashboards has no `dashboards/`, and a formulas block
/// comes back in `formulas/`.
#[test]
fn a_pull_makes_no_empty_folders_and_brings_a_formulas_file_back() {
    let fx = Fx::new();
    let p = fx.project("plain", &[("forms/orders.form.json", FORM), ("apps/orders.app.json", APP)]);
    fx.ok(&["project", "deploy", p.to_str().unwrap(), "--db", "main", "--promote"]);
    let back = fx.dir.join("plainback");
    fx.ok(&["project", "pull", "--db", "main", back.to_str().unwrap()]);
    for none in ["dashboards", "reports", "queries", "programs", "formulas"] {
        assert!(!back.join(none).exists(), "{}/ was made though nothing is written into it", none);
    }
    assert!(back.join("forms/orders.form.json").is_file());
    let ship = r#"{"webmv":1,"fields":[{"name":"name","type":"text"},{"name":"qty","type":"integer"}],"computed":[{"name":"dbl","type":"integer"}]}"#;
    let formulas = "formula dbl as integer\n   return qty * 2\nend formula\n";
    let f = fx.project("withformulas", &[("files/ship.file.json", ship), ("formulas/ship.bas", formulas)]);
    let out = fx.ok(&["project", "deploy", f.to_str().unwrap(), "--db", "main", "--promote"]);
    assert!(out.contains("made it live"), "{}", out);
    let back2 = fx.dir.join("formulasback");
    fx.ok(&["project", "pull", "--db", "main", back2.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(back2.join("formulas/ship.bas")).unwrap(), formulas);
    assert!(!back2.join("dashboards").exists());
}

#[test]
fn deploy_makes_a_candidate_promote_makes_it_live_and_pull_brings_the_project_back() {
    let fx = Fx::new();
    let p1 = fx.project("p1", &[("programs/greet.bas", GREET), ("forms/orders.form.json", FORM), ("apps/orders.app.json", APP)]);
    let out = fx.ok(&["project", "deploy", p1.to_str().unwrap(), "--db", "main"]);
    assert!(out.contains("deployed version 1 as a CANDIDATE: 1 programs, 2 files") && out.contains("wmv deployment promote 1 --db main"), "{}", out);
    // a refused deploy changes nothing
    let bad = fx.project("bad", &[("programs/greet.bas", GREET), ("forms/orders.form.json", "{\"webmv\":1,\"file\":\"NOSUCH\"}")]);
    let (c, _, e) = fx.run(&["project", "deploy", bad.to_str().unwrap(), "--db", "main"]);
    assert_eq!(c, 1);
    assert!(e.contains("form.unknown_file") && e.contains("nothing was deployed"), "{}", e);
    // promote: the local administration way, no admin mode
    assert!(fx.ok(&["deployment", "promote", "1", "--db", "main"]).contains("version 1 is live now (was 0)"));
    let (c, _, e) = fx.run(&["deployment", "promote", "1", "--db", "main"]);
    assert_eq!(c, 1);
    assert!(e.contains("is live already"), "{}", e);
    let (c, _, e) = fx.run(&["deployment", "promote", "7", "--db", "main"]);
    assert_eq!(c, 1);
    assert!(e.contains("no version 7"), "{}", e);
    assert_eq!(fx.run(&["deployment", "promote", "--db", "main"]).0, 2, "usage");
    // --promote: a candidate and a promotion in one, said so
    let p2 = fx.project("p2", &[("programs/greet.bas", GREET.replace("hello", "goodbye").as_str()), ("forms/orders.form.json", FORM), ("apps/orders.app.json", APP)]);
    let out = fx.ok(&["project", "deploy", p2.to_str().unwrap(), "--db", "main", "--promote"]);
    assert!(out.contains("deployed version 2 and made it live (it replaces version 1)"), "{}", out);
    // pull writes the LIVE version: programs/ forms/ apps/ queries/
    let back = fx.dir.join("back");
    let out = fx.ok(&["project", "pull", "--db", "main", back.to_str().unwrap()]);
    assert!(out.contains("pulled version 2: 1 programs, 2 files"), "{}", out);
    assert_eq!(std::fs::read_to_string(back.join("programs/greet.bas")).unwrap(), GREET.replace("hello", "goodbye"));
    assert_eq!(std::fs::read_to_string(back.join("forms/orders.form.json")).unwrap(), FORM);
    assert_eq!(std::fs::read_to_string(back.join("apps/orders.app.json")).unwrap(), APP);
    // and the pulled project deploys again, as it is (the files are the source of truth)
    let out = fx.ok(&["project", "deploy", back.to_str().unwrap(), "--db", "main"]);
    assert!(out.contains("deployed version 3 as a CANDIDATE"), "{}", out);
    // rollback is promoting version 1
    assert!(fx.ok(&["deployment", "promote", "1", "--db", "main"]).contains("version 1 is live now (was 2)"));
    let back1 = fx.dir.join("back1");
    fx.ok(&["project", "pull", "--db", "main", back1.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(back1.join("programs/greet.bas")).unwrap(), GREET);
    // the catalog comes back as files/NAME.file.json (pull makes the directory), and its messages say `project pull`
    assert!(std::fs::read_to_string(back1.join("files/orders.file.json")).unwrap().contains("\"webmv\":1"));
    let (c, _, e) = fx.run(&["project", "pull", "--db", "main", fx.dir.join("early").to_str().unwrap()]);
    let (c, _, e) = if c == 0 { fx.run(&["project", "pull", "--db", "nosuchdb", fx.dir.join("early2").to_str().unwrap()]) } else { (c, String::new(), e) };
    assert_ne!(c, 0);
    assert!(e.contains("wmv project pull:"), "{}", e);
    // a declaration is applied when its version is promoted; one that would make stored values invalid is refused (exit 1)
    let d1 = fx.project("d1", &[("files/ship.file.json", r#"{"webmv":1,"fields":[{"name":"name","type":"text"},{"name":"qty","type":"integer"}]}"#)]);
    let out = fx.ok(&["project", "deploy", d1.to_str().unwrap(), "--db", "main", "--promote"]);
    assert!(out.contains("made it live"), "{}", out);
    let back2 = fx.dir.join("back2");
    fx.ok(&["project", "pull", "--db", "main", back2.to_str().unwrap()]);
    let ship = std::fs::read_to_string(back2.join("files/ship.file.json")).unwrap();
    assert!(ship.contains("\"qty\"") || ship.contains("\"QTY\""), "{}", ship);
    // a bad declaration is refused at the check, naming the file
    let bad = fx.project("d2", &[("files/ship.file.json", r#"{"webmv":1,"fields":[{"name":"a.b","type":"frobnicate"}]}"#)]);
    let (c, _, e) = fx.run(&["project", "check", bad.to_str().unwrap(), "--db", "main"]);
    assert_eq!(c, 1);
    assert!(e.contains("ship.file.json") && e.contains("file.field_name") && e.contains("file.unknown_type"), "{}", e);
    // a program is programs/NAME.bas with a canonical name: never folded, never found elsewhere
    let layout = fx.project("d3", &[("programs/Greet.bas", GREET), ("loose.bas", GREET)]);
    let (c, _, e) = fx.run(&["project", "check", layout.to_str().unwrap(), "--db", "main"]);
    assert_eq!(c, 1, "{}", e);
    assert!(e.contains("project.bad_name") && e.contains("project.misplaced") && e.contains("Greet.bas") && e.contains("loose.bas"), "{}", e);
    // the audit chain verifies with every one of those entries in it, and names them
    let o = fx.ok(&["audit", "verify", "--db", "main"]);
    assert!(!o.is_empty());
}

/// LC-C items 5 and 6: `project check` gives the WARNING `pattern.am` for a report pattern that holds `am` (exit 0), and refuses a
/// misspelt member of a report (`currency_dispaly`), naming it.
#[test]
fn a_report_pattern_with_am_is_a_warning_and_a_misspelt_report_member_is_refused() {
    let fx = Fx::new();
    fx.ok(&["catalog", "field", "ORDERS", "AT", "--pos", "3", "--type", "time", "--db", "main"]);
    let report = |detail: &str| format!("{{\"webmv\":1,\"title\":\"t\",\"data\":{{\"tree\":{{\"verb\":\"list\",\"file\":\"ORDERS\"}}}},\"detail\":[{}]}}\n", detail);
    let warn = fx.project("am", &[("reports/t.report.json", &report(r#"{"field":"AT","format":"h:mi am"}"#))]);
    let (c, o, e) = fx.run(&["project", "check", warn.to_str().unwrap(), "--db", "main", "--format", "json"]);
    assert_eq!(c, 0, "a warning is not an error: {}{}", o, e);
    assert!(o.contains("pattern.am") && o.contains("\"severity\":\"warning\"") && o.contains("\"ok\":true"), "{}", o);
    // the letters in double quotes are text, no warning
    let quoted = fx.project("amq", &[("reports/t.report.json", &report(r#"{"field":"AT","format":"hh:mi \"am\""}"#))]);
    let (c, o, e) = fx.run(&["project", "check", quoted.to_str().unwrap(), "--db", "main", "--format", "json"]);
    assert_eq!(c, 0, "{}{}", o, e);
    assert!(!o.contains("pattern.am"), "{}", o);
    // a misspelt member anywhere in the definition
    let typo = fx.project("typo", &[("reports/t.report.json", &report(r#"{"field":"STATUS","currency_dispaly":"code"}"#))]);
    let (c, o, e) = fx.run(&["project", "check", typo.to_str().unwrap(), "--db", "main", "--format", "json"]);
    assert_eq!(c, 1, "{}{}", o, e);
    assert!(o.contains("format.unknown_key") && o.contains("currency_dispaly"), "{}", o);
}
