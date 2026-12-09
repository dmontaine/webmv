// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! authz-a on the command line: `wmv role ...`, and the new flags of `wmv user grant` (`--default-files`, `--default-programs`, `--role`,
//! `--allow-lost`), with a lost decrypt named by the field's name.

mod common;

use common::*;
use server::local::{self, Answer, SendError};
use std::sync::Once;

static REGISTER: Once = Once::new();

fn admin(env: &Env, cmd: &str, args: &[&str]) -> Answer {
    REGISTER.call_once(|| local::register_commands(&local::builtin_commands()));
    let a: Vec<Vec<u8>> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
    match local::send(&env.dir.join("admin.sock"), cmd, &a, b"") {
        Ok(x) => x,
        Err(SendError::NoServer(m)) | Err(SendError::Refused(m)) => panic!("{} {:?}: {}", cmd, args, m),
    }
}

fn out(a: &Answer) -> String {
    String::from_utf8_lossy(&a.stdout).into_owned()
}

fn err(a: &Answer) -> String {
    String::from_utf8_lossy(&a.stderr).into_owned()
}

#[test]
fn wmv_role_defines_shows_changes_and_removes_a_role_and_refuses_what_the_api_refuses() {
    let env = Env::new();
    let d = env.dir.display().to_string();
    let a = admin(&env, "role", &["add", "clerk", "--level", "user", "--file", "F=read,update", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    let a = admin(&env, "role", &["list", "--data-dir", &d]);
    assert!(a.exit == 0 && out(&a).contains("read_only") && out(&a).contains("clerk"), "{}{}", out(&a), err(&a));
    let a = admin(&env, "role", &["show", "clerk", "--format", "json", "--data-dir", &d]);
    assert!(a.exit == 0 && out(&a).contains("\"clerk\""), "{}{}", out(&a), err(&a));
    // a taken name, a preset and a bad name are refused (exit 1)
    assert_ne!(admin(&env, "role", &["add", "clerk", "--level", "user", "--data-dir", &d]).exit, 0);
    assert_ne!(admin(&env, "role", &["remove", "read_only", "--data-dir", &d]).exit, 0);
    assert_ne!(admin(&env, "role", &["add", "Bad Name", "--level", "user", "--data-dir", &d]).exit, 0);
    // held: a widening change needs --confirm-name, and a removal is refused
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--default-files", "none", "--default-programs", "none", "--role", "clerk", "--allow-lost", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    let a = admin(&env, "role", &["change", "clerk", "--file", "F=read,update,delete", "--data-dir", &d]);
    assert_ne!(a.exit, 0, "{}", err(&a));
    let a = admin(&env, "role", &["change", "clerk", "--file", "F=read,update,delete", "--confirm-name", "clerk", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    assert_ne!(admin(&env, "role", &["remove", "clerk", "--data-dir", &d]).exit, 0, "a role in use is not removed");
    assert!(env.sys().user("user1").unwrap().unwrap().grants["main"].held_roles().contains(&"clerk".to_string()));
}

#[test]
fn wmv_user_grant_takes_defaults_and_roles_refuses_a_loss_without_allow_lost_and_names_a_lost_field() {
    let env = Env::new();
    let d = env.dir.display().to_string();
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "PAT", &[("NAME", "text"), ("SSN", "text")]);
    encrypt_fields(&env.elevated("admin1"), "PAT", &["SSN"]);
    // C45: today's flags replace as they always did and the losses are told on stderr, no flag needed
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--file", "PAT=read", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    assert!(err(&a).contains("takes rights away") && err(&a).contains("every other"), "{}", err(&a));
    // a new flag follows C4: refused naming what goes, made with --allow-lost
    env.sys().set_grant("user1", "main", Some(auth::Grant::new(auth::Level::User)), "test").unwrap();
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--file", "PAT=read", "--default-files", "none", "--data-dir", &d]);
    assert_ne!(a.exit, 0);
    assert!(err(&a).contains("--allow-lost") && err(&a).contains("every other"), "{}", err(&a));
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--file", "PAT=read", "--default-files", "none", "--allow-lost", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    // the grant stores both defaults; the list shows the preset word
    let g = env.sys().user("user1").unwrap().unwrap().grants["main"].clone();
    assert!(g.stored_defaults().0.is_some() && g.stored_defaults().1.is_some());
    let a = admin(&env, "user", &["list", "--format", "json", "--data-dir", &d]);
    assert!(out(&a).contains("\"preset\":\"custom\""), "{}", out(&a));
    // reading a field in clear, then taking it away: the loss is named FILE.FIELD by the field's name
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--file", "PAT=read", "--decrypt", "PAT=SSN", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--file", "PAT=read", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    assert!(err(&a).contains("PAT.SSN") && !err(&a).contains("PAT.F"), "{}", err(&a));
    // the defaults as flags: read everything, no program
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--default-files", "read", "--default-programs", "none", "--allow-lost", "--data-dir", &d]);
    assert_eq!(a.exit, 0, "{}", err(&a));
    // the text of the list is today's (no preset token); the preset is in the JSON
    let a = admin(&env, "user", &["list", "--data-dir", &d]);
    assert!(!out(&a).contains("[read_only]") && out(&a).contains("user1\tactive"), "{}", out(&a));
    let a = admin(&env, "user", &["list", "--format", "json", "--data-dir", &d]);
    assert!(out(&a).contains("\"preset\":\"read_only\""), "{}", out(&a));
    // a role that does not exist is refused
    let a = admin(&env, "user", &["grant", "user1", "--db", "main", "--role", "nosuchrole", "--allow-lost", "--data-dir", &d]);
    assert_ne!(a.exit, 0);
}
