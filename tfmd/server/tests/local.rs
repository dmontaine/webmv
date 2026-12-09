// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Local administration: the command-line subcommands carried out by the running server, through
//! the administration socket, for root and the user the server runs as (and no one else).

mod common;

use auth::jx::Get;
use common::*;
use server::local::{self, Answer, SendError};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Once;

static REGISTER: Once = Once::new();

fn register() {
    REGISTER.call_once(|| local::register_commands(&local::builtin_commands()));
}

fn me() -> u32 {
    oslayer::effective_uid().unwrap()
}

fn admin(env: &Env, cmd: &str, args: &[&str], stdin: &str) -> Answer {
    register();
    let a: Vec<Vec<u8>> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
    match local::send(&env.dir.join("admin.sock"), cmd, &a, stdin.as_bytes()) {
        Ok(x) => x,
        Err(SendError::NoServer(m)) | Err(SendError::Refused(m)) => panic!("{} {:?}: {}", cmd, args, m),
    }
}

fn out(a: &Answer) -> String {
    String::from_utf8_lossy(&a.stdout).into_owned()
}

fn dir_arg(env: &Env) -> String {
    env.dir.display().to_string()
}

#[test]
fn user_token_and_db_commands_run_inside_the_server_with_no_key_and_no_lock_trouble() {
    let env = Env::new();
    let d = dir_arg(&env);

    // `user add`: the new user is in the live system database - it can sign in at once.
    let a = admin(&env, "user", &["add", "carol", "--generate-password", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let text = out(&a);
    assert!(text.contains("created user carol") && text.contains("one-time password: "), "{}", text);
    let pw = text.split("one-time password: ").nth(1).unwrap().lines().next().unwrap().to_string();
    let mut c = env.client();
    let r = c.sign_in("carol", &pw);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().str("state"), Some("password_change"));

    // The standard input reaches the command (`--password-stdin`).
    let a = admin(&env, "user", &["passwd", "carol", "--password-stdin", "--data-dir", &d], "a-new-long-password\n");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert_eq!(env.client().sign_in("carol", "a-new-long-password").status, 200);

    // `user list` shows everyone, the seeded users included.
    let a = admin(&env, "user", &["list", "--data-dir", &d], "");
    assert_eq!(a.exit, 0);
    assert!(out(&a).contains("carol\t") && out(&a).contains("admin1\t"), "{}", out(&a));

    // `user grant` and `token create`: the token works against the live API.
    let a = admin(&env, "user", &["role", "carol", "developer", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    // Both switches are off as delivered: the command is refused, naming what to turn on.
    let a = admin(&env, "token", &["create", "--user", "carol", "--db", "main", "--role", "developer", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(String::from_utf8_lossy(&a.stderr).contains("api flag"), "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "user", &["api", "carol", "on", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "token", &["create", "--user", "carol", "--db", "main", "--role", "developer", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(String::from_utf8_lossy(&a.stderr).contains("api_enabled"), "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "db", &["api", "main", "on", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "token", &["create", "--user", "carol", "--db", "main", "--role", "developer", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let token = out(&a).trim().to_string();
    let mut tc = env.client();
    tc.bearer = Some(token);
    assert_eq!(tc.get("/api/v1/dbs/main/files").status, 200);
    let a = admin(&env, "token", &["list", "--data-dir", &d], "");
    assert!(out(&a).contains("carol") && out(&a).contains("active"), "{}", out(&a));

    // `db create`: the server has the new database open from then on.
    let a = admin(&env, "db", &["create", "third", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert!(out(&a).contains("created database third"));
    let o = env.elevated("admin2");
    let dbs = o.get("/api/v1/dbs").text();
    assert!(dbs.contains("third"), "{}", dbs);

    // The programs commands.
    let a = admin(&env, "job", &["list", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "trust", &["--list", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    // `approve` is retired: it is not a command the socket carries (the command line itself refuses it, naming `wmv trust`).
    register();
    let sent = local::send(&env.dir.join("admin.sock"), "approve", &[b"--list".to_vec()], b"");
    assert!(matches!(sent, Err(SendError::Refused(_))), "approve must not be carried");
    let a = admin(&env, "project", &["deploy", "/tmp/wmv-no-such-project-dir", "--db", "main", "--data-dir", &d], "");
    assert_ne!(a.exit, 0, "a project that does not exist is a normal failure, carried back");
    assert!(!a.stderr.is_empty());
}

#[test]
fn what_it_does_is_audited_as_local_administration_with_the_uid() {
    let env = Env::new();
    let d = dir_arg(&env);
    let a = admin(&env, "user", &["add", "dave", "--generate-password", "--data-dir", &d], "");
    assert_eq!(a.exit, 0);
    let o = env.elevated("admin2");
    let r = o.get("/api/v1/system/audit?page_size=1000");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains(&format!("local administration, uid {}", me())), "{}", r.text());
}

#[test]
fn a_user_who_is_not_root_or_the_server_user_is_refused() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.admin_uids = Some(vec![0, me() + 1])), ..Opts::default() });
    register();
    let a: Vec<Vec<u8>> = ["list", "--data-dir"].iter().map(|s| s.as_bytes().to_vec()).chain([env.dir.display().to_string().into_bytes()]).collect();
    match local::send(&env.dir.join("admin.sock"), "user", &a, b"") {
        Err(SendError::Refused(m)) => assert!(m.contains("may not administer") && m.contains("403"), "{}", m),
        Err(SendError::NoServer(m)) => panic!("{}", m),
        Ok(_) => panic!("a user outside the list must be refused"),
    }
    // Nothing happened: no user was added behind the refusal.
    assert!(env.sys().user("zed").unwrap().is_none());
}

#[test]
fn bad_requests_get_clear_answers() {
    let env = Env::new();
    register();
    let sock = env.dir.join("admin.sock");
    let a = |s: &str| s.as_bytes().to_vec();
    // An unknown command.
    match local::send(&sock, "serve", &[a("--port"), a("1")], b"") {
        Err(SendError::Refused(m)) => assert!(m.contains("404") && m.contains("cannot be sent") || m.contains("not a command"), "{}", m),
        _ => panic!("`serve` must not be runnable through the socket"),
    }
    // Another server's data directory.
    match local::send(&sock, "user", &[a("list"), a("--data-dir"), a("/tmp")], b"") {
        Err(SendError::Refused(m)) => assert!(m.contains("not the one this server"), "{}", m),
        _ => panic!("another data directory must be refused"),
    }
    // A malformed body.
    let mut s = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    s.write_all(b"POST /admin/run HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 5\r\n\r\nhello").unwrap();
    let mut o = String::new();
    s.read_to_string(&mut o).unwrap();
    assert!(o.starts_with("HTTP/1.1 400"), "{}", o);
    // Only /admin/run exists on the administration socket; nothing of the API does.
    let r = raw(&sock, b"GET /health HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    assert_eq!(r.status, 404);
    let r = raw(&sock, b"GET /admin/run HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    assert_eq!(r.status, 405);
}

#[test]
fn every_problem_carries_a_request_id_even_one_made_before_routing() {
    let env = Env::new();
    // the public socket's 404 for /admin/run, a refused request line, a method the server does not take
    let cases: [(&str, &[u8]); 3] = [
        ("unknown path", b"GET /admin/run HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"),
        ("malformed request line", b"NOT A REQUEST\r\n\r\n"),
        ("no such path", b"GET /nowhere HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"),
    ];
    for (what, bytes) in cases {
        let r = raw(&env.sock, bytes);
        assert!(r.status >= 400, "{}: {}", what, r.status);
        let id = r.header("x-request-id").unwrap_or_default().to_string();
        assert!(id.starts_with("req_") && id.len() == 20, "{}: {:?} {}", what, id, r.text());
        assert_eq!(r.json().str("instance"), Some(id.as_str()), "{}: {}", what, r.text());
    }
}

#[test]
fn user_grant_decrypt_names_the_field_never_a_position() {
    let env = Env::new();
    let d = dir_arg(&env);
    let dev = env.token_client("dev1", auth::Level::Developer);
    make_described(&dev, "PAT", &[("NAME", "text"), ("SSN", "text")]);
    encrypt_fields(&env.elevated("admin1"), "PAT", &["SSN"]);
    let a = admin(&env, "user", &["role", "dev2", "developer", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let a = admin(&env, "user", &["grant", "dev2", "--db", "main", "--decrypt", "PAT=SSN", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    let g = env.sys().user("dev2").unwrap().unwrap().grants.get("main").cloned().unwrap();
    assert_eq!(g.decrypt.get("PAT"), Some(&vec![2u32]), "the field is stored by its position");
    // a number, or a field the file does not have, is refused naming the field rule
    for bad in ["PAT=2", "PAT=NOSUCH"] {
        let a = admin(&env, "user", &["grant", "dev2", "--db", "main", "--decrypt", bad, "--data-dir", &d], "");
        assert_ne!(a.exit, 0, "{}", bad);
        let err = String::from_utf8_lossy(&a.stderr).into_owned();
        assert!(err.contains("field") && !err.contains("whole numbers"), "{}: {}", bad, err);
    }
}

#[test]
fn every_answer_of_the_administration_socket_carries_a_request_id_and_its_codes_are_registered() {
    let env = Env::new();
    register();
    let sock = env.dir.join("admin.sock");
    // a problem: the id is in the header and is the problem's `instance`; its code is the registry's, with the status sent
    let r = raw(&sock, b"GET /health HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    let id = r.header("x-request-id").unwrap_or_default().to_string();
    assert!(id.starts_with("req_") && id.len() == 20, "{:?}", id);
    let j = r.json();
    assert_eq!(j.str("instance"), Some(id.as_str()), "{}", r.text());
    assert_eq!(api::PROBLEMS.iter().find(|p| Some(p.code) == j.str("code")).map(|p| p.status), Some(404));
    // a malformed command: admin.malformed (400), registered with that status
    let body = "hello";
    let req = format!("POST /admin/run HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
    let r = raw(&sock, req.as_bytes());
    let j = r.json();
    assert_eq!((r.status, j.str("code")), (400, Some("admin.malformed")), "{}", r.text());
    assert_eq!(j.str("instance"), r.header("x-request-id"), "{}", r.text());
    assert_eq!(api::PROBLEMS.iter().find(|p| p.code == "admin.malformed").map(|p| p.status), Some(400));
    // an answer that is not a problem has the header too
    let a: Vec<Vec<u8>> = ["list", "--data-dir"].iter().map(|s| s.as_bytes().to_vec()).chain([env.dir.display().to_string().into_bytes()]).collect();
    assert!(local::send(&sock, "user", &a, b"").is_ok());
}

#[test]
fn the_admin_endpoint_is_not_reachable_over_http_or_through_a_proxy() {
    let env = Env::with(Opts { cfg: Box::new(|c| c.port = Some(0)), ..Opts::default() });
    register();
    let body = local::encode_request("user", &[b"list".to_vec()], b"");
    let req = |extra: &str| {
        let mut r = format!("POST /admin/run HTTP/1.1\r\nHost: wmv\r\nConnection: close\r\n{}Content-Length: {}\r\n\r\n", extra, body.len()).into_bytes();
        r.extend_from_slice(&body);
        r
    };
    // The public socket (where Caddy connects), with the headers a proxy - or an attacker - may add.
    for extra in ["", "X-Forwarded-For: 127.0.0.1\r\n", "X-Forwarded-For: 127.0.0.1\r\nX-Real-IP: 127.0.0.1\r\nForwarded: for=127.0.0.1\r\n", "X-WebMV-Peer-Uid: 0\r\nX-Admin: 1\r\n"] {
        let r = raw(&env.sock, &req(extra));
        assert_eq!(r.status, 404, "public socket, headers {:?}: {}", extra, r.text());
        assert!(!r.text().contains("carol") && !r.text().contains("admin1"), "no user list may leak");
    }
    // The loopback TCP port.
    let addr = env.server.as_ref().unwrap().tcp_addr().unwrap();
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.write_all(&req("X-Forwarded-For: 127.0.0.1\r\n")).unwrap();
    let mut o = String::new();
    s.read_to_string(&mut o).unwrap();
    assert!(o.starts_with("HTTP/1.1 404"), "{}", o);
    assert!(!o.contains("admin1"));
    // The same request on the administration socket does work (the control).
    let a = admin(&env, "user", &["list", "--data-dir", &dir_arg(&env)], "");
    assert!(out(&a).contains("admin1"));
}

#[test]
fn local_administration_needs_no_admin_mode_and_resets_a_lost_admin_password() {
    let env = Env::new();
    let d = dir_arg(&env);
    // The admin signs in and is in admin mode; the server is running throughout.
    let mut c = env.client();
    c.sign_in_fully("admin2");
    assert_eq!(c.elevate("admin2").status, 200);
    // `wmv user admin-password-reset NAME` forgets the admin password: the live session's admin
    // mode ends at once (it was entered with the old password), and elevation answers "not set".
    let a = admin(&env, "user", &["admin-password-reset", "admin2", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert!(out(&a).contains("forgotten"), "{}", out(&a));
    assert_denied(&c.get("/api/v1/system/users"), "admin_mode", "admin mode outlived the admin password it was entered with");
    assert_eq!(c.elevate_with(ADMIN_PW, &code_at("admin2", 1)).code(), "auth.admin_password_not_set");
    // The next sign-in owes the admin password, after the sign-in password and the second factor.
    let mut c2 = env.client();
    c2.sign_in("admin2", PW);
    let r = c2.post("/api/v1/system/session/totp", &format!("{{\"code\":\"{}\"}}", code_at("admin2", 1)));
    assert_eq!(r.json().str("state"), Some("admin_password"), "{}", r.text());
    assert_eq!(c2.get("/api/v1/dbs").code(), "auth.admin_password_required");
    // It must differ from the sign-in password.
    let r = c2.post("/api/v1/system/session/admin-password", &format!("{{\"password\":\"{}\",\"admin_password\":\"{}\"}}", PW, PW));
    assert_eq!((r.status, r.code()), (422, "password.not_acceptable".to_string()), "{}", r.text());
    assert!(r.text().contains("differ"), "{}", r.text());
    let r = c2.post("/api/v1/system/session/admin-password", &format!("{{\"password\":\"{}\",\"admin_password\":\"a-brand-new-admin-pw\"}}", PW));
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(c2.get("/api/v1/dbs").status, 200);
    // `role`: give and take the admin role, with the server running and no admin mode involved.
    let a = admin(&env, "user", &["role", "user1", "admin", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert!(env.sys().user("user1").unwrap().unwrap().admin);
    let a = admin(&env, "user", &["role", "user1", "none", "--data-dir", &d], "");
    assert_eq!(a.exit, 0);
    assert!(!env.sys().user("user1").unwrap().unwrap().admin);
    let a = admin(&env, "user", &["role", "user1", "developer", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(String::from_utf8_lossy(&a.stderr).contains("admin"), "{}", String::from_utf8_lossy(&a.stderr));
    // The role in one database: `wmv user role NAME DB developer|user`.
    let a = admin(&env, "user", &["role", "nobody", "developer", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert_eq!(env.sys().user("nobody").unwrap().unwrap().grants["main"].own_level(), auth::Level::Developer);
    let a = admin(&env, "user", &["role", "nobody", "main", "reader", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    env.sys().set_grant("nobody", "main", None, "test").unwrap();
    // `grant` to `developer` or `user`; the old names are refused, naming the new roles.
    let a = admin(&env, "user", &["role", "nobody", "user", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert_eq!(env.sys().user("nobody").unwrap().unwrap().grants["main"].own_level(), auth::Level::User);
    for old in ["reader", "owner", "admin"] {
        let a = admin(&env, "user", &["role", "nobody", old, "--db", "main", "--data-dir", &d], "");
        let e = String::from_utf8_lossy(&a.stderr).into_owned();
        assert_ne!(a.exit, 0, "{}", old);
        assert!(e.contains("developer") && e.contains("user") && e.contains("admin") && e.contains(old), "{}: {}", old, e);
        let a = admin(&env, "token", &["create", "--user", "nobody", "--db", "main", "--role", old, "--data-dir", &d], "");
        assert_ne!(a.exit, 0, "{}", old);
        assert!(String::from_utf8_lossy(&a.stderr).contains("developer"), "{}", String::from_utf8_lossy(&a.stderr));
    }
    // `--owner` is gone, with a message that says what replaced it.
    let a = admin(&env, "user", &["add", "zed", "--owner", "--generate-password", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(String::from_utf8_lossy(&a.stderr).contains("--admin"), "{}", String::from_utf8_lossy(&a.stderr));
    assert!(env.sys().user("zed").unwrap().is_none());
    let a = admin(&env, "user", &["add", "zed", "--admin", "--generate-password", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", String::from_utf8_lossy(&a.stderr));
    assert!(env.sys().user("zed").unwrap().unwrap().admin);
}

#[test]
fn the_admin_socket_is_private_and_found_from_the_data_directory() {
    let mut env = Env::new();
    let sock = env.dir.join("admin.sock");
    let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "mode {:o}", mode);
    let found = std::fs::read_to_string(env.dir.join(local::DISCOVERY_FILE)).unwrap();
    assert_eq!(Path::new(found.trim()), std::fs::canonicalize(&sock).unwrap());
    assert_eq!(std::fs::metadata(env.dir.join(local::DISCOVERY_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    // The public socket is not the administration socket, and Caddy's group is not on it.
    assert_ne!(sock, env.sock);
    env.stop();
    assert!(!sock.exists() && !env.dir.join(local::DISCOVERY_FILE).exists(), "both are removed at a stop");
}

#[test]
fn service_users_and_the_api_flags_through_local_administration() {
    let env = Env::new();
    let d = dir_arg(&env);
    let err = |a: &Answer| String::from_utf8_lossy(&a.stderr).into_owned();
    // A service user needs an owner, takes no password, and is listed with its kind and owner.
    let a = admin(&env, "user", &["add", "shop", "--service", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(err(&a).contains("--owner"), "{}", err(&a));
    let a = admin(&env, "user", &["add", "shop", "--service", "--owner", "dev1", "--generate-password", "--data-dir", &d], "");
    assert_ne!(a.exit, 0, "a service user has no password");
    let a = admin(&env, "user", &["add", "shop", "--service", "--owner", "dev1", "--display", "Web shop", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", err(&a));
    assert!(out(&a).contains("created service user shop owned by dev1"), "{}", out(&a));
    let a = admin(&env, "user", &["list", "--data-dir", &d], "");
    let line = out(&a).lines().find(|l| l.starts_with("shop\t")).unwrap().to_string();
    assert!(line.ends_with("\tservice\tdev1\tno-api"), "{:?}", line);
    assert!(out(&a).lines().any(|l| l.starts_with("dev1\t") && l.ends_with("\tperson\t-\tno-api")), "{}", out(&a));
    assert_eq!(env.client().sign_in("shop", "anything-at-all").status, 401);
    let a = admin(&env, "user", &["passwd", "shop", "--generate-password", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    // The flag and the database's switch, the token, and the refusal that names what is off.
    let a = admin(&env, "user", &["role", "shop", "developer", "--db", "main", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", err(&a));
    let a = admin(&env, "token", &["create", "--user", "shop", "--db", "main", "--role", "developer", "--days", "731", "--data-dir", &d], "");
    assert!(err(&a).contains("1 to 730"), "{}", err(&a));
    let a = admin(&env, "token", &["create", "--user", "shop", "--db", "main", "--role", "developer", "--days", "730", "--data-dir", &d], "");
    assert!(err(&a).contains("api flag"), "{}", err(&a));
    assert_eq!(admin(&env, "user", &["api", "shop", "on", "--data-dir", &d], "").exit, 0);
    assert_eq!(admin(&env, "db", &["api", "main", "on", "--data-dir", &d], "").exit, 0);
    assert_eq!(admin(&env, "db", &["api", "nodb", "on", "--data-dir", &d], "").exit, 1);
    let a = admin(&env, "token", &["create", "--user", "shop", "--db", "main", "--role", "developer", "--days", "730", "--data-dir", &d], "");
    assert_eq!(a.exit, 0, "{}", err(&a));
    // Locking the owner disables it, says so, and an owner change then an unlock brings it back.
    let a = admin(&env, "user", &["lock", "dev1", "--data-dir", &d], "");
    assert!(out(&a).contains("service user shop (owned by dev1) is disabled with it"), "{}", out(&a));
    let a = admin(&env, "user", &["unlock", "shop", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(err(&a).contains("wmv user owner shop"), "{}", err(&a));
    assert_eq!(admin(&env, "user", &["owner", "shop", "dev2", "--data-dir", &d], "").exit, 0);
    assert_eq!(admin(&env, "user", &["unlock", "shop", "--data-dir", &d], "").exit, 0);
    assert_eq!(env.sys().user("shop").unwrap().unwrap().owner.as_deref(), Some("dev2"));
    // `--owner` is for a service user only.
    let a = admin(&env, "user", &["add", "zed", "--owner", "dev1", "--generate-password", "--data-dir", &d], "");
    assert_ne!(a.exit, 0);
    assert!(err(&a).contains("--service"), "{}", err(&a));
}

#[test]
fn a_database_name_is_not_made_a_path_because_the_shell_directory_holds_a_folder_of_that_name() {
    // `wmv check proj --db main` from a directory that holds a project folder called `main`: the project is a path, `main` is not
    let cwd = std::env::temp_dir().join(format!("wmv-abspath-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(cwd.join("main")).unwrap();
    std::fs::create_dir_all(cwd.join("proj")).unwrap();
    let text: Vec<String> = ["deploy", "proj", "--db", "main", "--format", "json"].iter().map(|s| s.to_string()).collect();
    for cmd in ["project"] {
        let sent: Vec<String> = local::absolute_paths(cmd, &text, &cwd).into_iter().map(|b| String::from_utf8(b).unwrap()).collect();
        assert_eq!(sent[1], cwd.join("proj").to_string_lossy(), "the project directory is made absolute");
        assert_eq!(sent[3], "main", "{}: the database name stays a name", cmd);
    }
    // a project folder that IS called main is still a path when it is the thing named
    let text: Vec<String> = ["check", "main", "--db", "main"].iter().map(|s| s.to_string()).collect();
    let sent = local::absolute_paths("project", &text, &cwd);
    assert_eq!(String::from_utf8(sent[1].clone()).unwrap(), cwd.join("main").to_string_lossy());
    assert_eq!(String::from_utf8(sent[3].clone()).unwrap(), "main");
    let _ = std::fs::remove_dir_all(&cwd);
}
