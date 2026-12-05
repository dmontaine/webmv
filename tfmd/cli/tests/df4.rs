// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! DF-4 with the real `wmv`: command-line BASIC holds no field key, so it reads an encrypted field as the mask `***` (never the sealed
//! token), cannot set or change one (the error names the field and nothing is written), and a record written back as it was read keeps
//! its seal.  A value stored without the seal by an earlier version is found by `wmv catalog check`.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;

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

impl Fx {
    fn new() -> Fx {
        let dir = PathBuf::from(format!("/home/don/vs/df4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("master.key");
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key).unwrap();
        f.write_all(format!("{}\n", "ef".repeat(32)).as_bytes()).unwrap();
        drop(f);
        Fx { data: dir.join("data"), key, dir }
    }

    fn wmv(&self, args: &[&str]) -> (i32, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_wmv")).args(args).arg("--data-dir").arg(&self.data).arg("--key-file").arg(&self.key).output().unwrap();
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (c, o, e) = self.wmv(args);
        assert_eq!(c, 0, "{:?}: {}{}", args, o, e);
        o
    }

    fn run(&self, src: &str) -> (i32, String, String) {
        let p = self.dir.join(format!("p{}.bas", std::fs::read_dir(&self.dir).unwrap().count()));
        std::fs::write(&p, src).unwrap();
        self.wmv(&["basic", "run", p.to_str().unwrap(), "--db", "main"])
    }
}

#[test]
fn command_line_basic_reads_the_mask_cannot_set_an_encrypted_field_and_keeps_the_seal() {
    let fx = Fx::new();
    fx.ok(&["user", "add", "boss", "--admin", "--generate-password"]);
    fx.ok(&["db", "create", "main"]);
    fx.ok(&["catalog", "define", "INV", "--db", "main"]);
    fx.ok(&["catalog", "field", "INV", "NAME", "--pos", "1", "--type", "text", "--db", "main"]);
    fx.ok(&["catalog", "field", "INV", "SECRET", "--pos", "2", "--type", "text", "--db", "main"]);
    let (c, o, e) = fx.run("o = new(inv)\no.name = 'a'\no.secret = 'the-secret'\nwrite o to 'r1'\n");
    assert_eq!(c, 0, "{}{}", o, e);
    // the position is made encrypted over the stored value: it is sealed
    {
        let master = db::master::load(&fx.key).unwrap();
        let database = db::Database::open(&fx.data.join("main"), &master).unwrap();
        let op = text::json::parse(r#"{"op":"alter_field","file":"INV","name":"SECRET","encrypted":true}"#).unwrap();
        database.catalog().apply("tester", "local", &op).unwrap();
    }
    // a read is the mask, never the value and never the token
    let (c, o, e) = fx.run("o = read(inv, 'r1')\nprint o.secret\nfor each r in inv\n   print r.id : ' ' : r.secret\nnext r\n");
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "***\nr1 ***\n", "{}", e);
    // a write that sets or changes it is refused, naming the field; nothing is written
    for src in [
        "o = read(inv, 'r1')\no.secret = 'ZZZ'\nwrite o\n",
        "o = read(inv, 'r1')\no.secret = ''\nwrite o\n",
        "o = new(inv)\no.name = 'b'\no.secret = 'ZZZ'\nwrite o to 'r2'\n",
    ] {
        let (c, o, e) = fx.run(src);
        assert_ne!(c, 0, "{}{}", o, e);
        assert!(e.contains("SECRET") && e.contains("encrypted"), "{}", e);
    }
    let (c, o, e) = fx.run("print has(inv, 'r2')\no = read(inv, 'r1')\nprint o.secret\n");
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "0\n***\n", "{}", e);
    // written back as it was read: the other fields change, the seal stays - the catalog check finds nothing unsealed
    let (c, o, e) = fx.run("o = read(inv, 'r1')\no.name = 'changed'\nwrite o\n");
    assert_eq!(c, 0, "{}{}", o, e);
    let chk = fx.ok(&["catalog", "check", "INV", "--db", "main"]);
    assert!(!chk.contains("unsealed"), "{}", chk);
    let (c, o, e) = fx.run("o = read(inv, 'r1')\nprint o.name : ' ' : o.secret\n");
    assert_eq!(c, 0, "{}{}", o, e);
    assert_eq!(o, "changed ***\n");
}
