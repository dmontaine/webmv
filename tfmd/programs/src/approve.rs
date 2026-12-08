// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! An administrator's trust (BASIC design section 10): of a `RUNS AS role` subroutine
//! (definer rights) and of a program's use of the operating system (`os`, with the paths its
//! helper may reach).  A trust names a program AND the digest of the source the
//! administrator read; a changed program has another digest and needs trusting again.  Every
//! trust and every withdrawal is an audit entry.  (The word "approval" is only a person
//! approving an agent's act; the Rust names below keep their old spelling.)

use crate::deploy::Loaded;
use crate::{audit_entry, key_appr, now_ms};
use store::ks::TRUST;
use auth::jx::{self, Get};
use std::path::{Component, Path, PathBuf};
use store::{Batch, Direction, Reader};
use text::json::{self, Json};

/// The trust of one program: what the administrator allowed it, by the digest of the source read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub name: String,
    /// The digest (hex) of the trusted source.
    pub digest: String,
    /// Definer rights: the program runs with the rights of its declared role.
    pub definer: bool,
    /// May reach the operating system, through the helper, in `paths`.
    pub os: bool,
    /// Absolute paths and whether the helper may change them.
    pub paths: Vec<(String, bool)>,
    pub by: String,
    pub at: u64,
}

impl Approval {
    /// The trust as the API shows it: `{name, digest, definer, os: [paths], os_change: [paths], trusted_by, trusted_at}`.
    pub fn to_json(&self) -> Json {
        jx::obj(vec![
            ("name", jx::s(&self.name)),
            ("digest", jx::s(&self.digest)),
            ("definer", Json::Bool(self.definer)),
            ("os", jx::arr_s(self.paths.iter().map(|(p, _)| p.as_str()))),
            ("os_change", jx::arr_s(self.paths.iter().filter(|(_, c)| *c).map(|(p, _)| p.as_str()))),
            ("trusted_by", jx::s(&self.by)),
            ("trusted_at", jx::s(&crate::schedule::iso_ms(self.at))),
        ])
    }

    /// The trust as it is stored (the stored form of earlier versions: `hash`, `paths`, `at`).
    fn to_stored(&self) -> Json {
        jx::obj(vec![
            ("name", jx::s(&self.name)),
            ("hash", jx::s(&self.digest)),
            ("definer", Json::Bool(self.definer)),
            ("os", Json::Bool(self.os)),
            ("paths", Json::Arr(self.paths.iter().map(|(p, w)| jx::obj(vec![("path", jx::s(p)), ("write", Json::Bool(*w))])).collect())),
            ("by", jx::s(&self.by)),
            ("at", jx::n(self.at)),
        ])
    }

    pub fn from_json(j: &Json) -> Option<Approval> {
        let mut paths = Vec::new();
        for p in j.arr("paths").map(|v| v.as_slice()).unwrap_or(&[]) {
            paths.push((p.str("path")?.to_string(), p.boolean("write").unwrap_or(false)));
        }
        Some(Approval {
            name: j.str("name")?.to_string(),
            digest: j.str("hash")?.to_string(),
            definer: j.boolean("definer").unwrap_or(false),
            os: j.boolean("os").unwrap_or(false),
            paths,
            by: j.str("by").unwrap_or("").to_string(),
            at: j.num("at").unwrap_or(0),
        })
    }
}

/// Every trust stored.
pub fn list(r: &dyn store::Rd) -> Result<Vec<Approval>, String> {
    let rows = r.range(TRUST, Some(b"appr/"), Some(b"appr0"), Direction::Forward, None).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (_, v) in rows {
        if let Ok(j) = json::parse(&String::from_utf8_lossy(&v)) {
            if let Some(a) = Approval::from_json(&j) {
                out.push(a);
            }
        }
    }
    Ok(out)
}

/// The code of the first problem the live deployment found compiling `name` (`B0240`, ...), when it did not compile: a program
/// whose source an old form no longer fits.  None when it compiled or is not in the deployment at all.
pub fn compile_problem(loaded: &Loaded, name: &str) -> Option<String> {
    if loaded.infos.contains_key(name) {
        return None;
    }
    let prefix = format!("{}: ", name);
    loaded.problems.iter().find_map(|p| p.strip_prefix(prefix.as_str())).map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
}

/// Every stored trust whose program the live deployment did not compile (a trust is never dropped from a listing because its
/// program cannot run): the approval and the code of its first problem (None: the program is not in the deployment at all).
pub fn uncompiled(loaded: &Loaded, trusts: &[Approval]) -> Vec<(Approval, Option<String>)> {
    trusts.iter().filter(|a| !loaded.infos.contains_key(&a.name)).map(|a| (a.clone(), compile_problem(loaded, &a.name))).collect()
}

/// What `wmv trust --list` prints: every program the live deployment compiled (name, kind, runs as, digest, trust state), then
/// every stored trust whose program did not compile - `needs conversion: wmv basic convert NAME` (a program the live source
/// no longer fits) or `not deployed` - its trust kept as it was.  `json`: the same as `{"items": [...], "next": null}`, each
/// item with `name`, `compiles`, `problem` (the first problem's code or null), `trust` (`trusted`, `trust is of an older source`,
/// `not trusted`) and the program's `kind`, `runs_as`, `digest` when it compiled.
pub fn listing(loaded: &Loaded, trusts: &[Approval], json: bool) -> String {
    let mut text = String::new();
    let mut items = Vec::new();
    for i in loaded.infos.values() {
        let state = match trusts.iter().find(|x| x.name == i.name) {
            Some(x) if x.digest == i.digest => "trusted",
            Some(_) => "trust is of an older source",
            None => "not trusted",
        };
        text.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", i.name, i.kind, i.runs_as.as_deref().unwrap_or("-"), i.digest, state));
        items.push(jx::obj(vec![
            ("name", jx::s(&i.name)),
            ("compiles", Json::Bool(true)),
            ("problem", Json::Null),
            ("trust", jx::s(state)),
            ("kind", jx::s(i.kind)),
            ("runs_as", i.runs_as.as_deref().map_or(Json::Null, jx::s)),
            ("digest", jx::s(&i.digest)),
        ]));
    }
    for (a, problem) in uncompiled(loaded, trusts) {
        let state = match &problem {
            // (DF-27, FD27-14: `convert` writes only the codes of its batch, B0148 among them; a statement that lacks a part, B0147,
            // needs a person: sending the administrator to `convert` for it would be a circle.  DF-32 (E2): B0159, `execute query`, is in the
            // batch - convert deletes the word - and B0160, `execute command`, is NOT: convert only lists it, so it "needs editing")
            Some(code) if basic_check::removed::BATCH_CODES.contains(&code.as_str()) || code.is_empty() => format!("needs conversion: wmv basic convert {}", a.name),
            Some(_) => format!("needs editing: wmv basic check {}", a.name),
            None => "not deployed".to_string(),
        };
        text.push_str(&format!("{}\t-\t-\t{}\t{}\n", a.name, a.digest, state));
        items.push(jx::obj(vec![
            ("name", jx::s(&a.name)),
            ("compiles", Json::Bool(false)),
            ("problem", problem.as_deref().map_or(Json::Null, jx::s)),
            ("trust", jx::s("trusted")),
            ("kind", Json::Null),
            ("runs_as", Json::Null),
            ("digest", jx::s(&a.digest)),
        ]));
    }
    if json {
        jx::obj(vec![("items", Json::Arr(items)), ("next", Json::Null)]).to_text()
    } else {
        text
    }
}

/// A path as a trust keeps it: absolute, no `.` or `..`, no trailing slash; an existing one
/// is made canonical (symbolic links resolved) so what is trusted is what is reached.
pub fn clean_path(p: &str) -> Result<String, String> {
    if p.is_empty() || p.contains('\0') || !p.starts_with('/') {
        return Err("A path to trust must be absolute. Write it from the root, such as /srv/reports.".to_string());
    }
    let mut out = PathBuf::from("/");
    for c in Path::new(p).components() {
        match c {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return Err("A path to trust has no .. in it. Write the full path.".to_string()),
            Component::Normal(n) => out.push(n),
            Component::Prefix(_) => return Err("That is not a path of this system. Write an absolute path.".to_string()),
        }
    }
    let canon = std::fs::canonicalize(&out).unwrap_or(out);
    Ok(canon.to_string_lossy().into_owned())
}

/// The paths a trust may not grant: the server's own data directory (and anything above or
/// below it), the process and kernel file systems, and the device nodes.
pub fn check_paths(paths: &[(String, bool)], data_dir: &Path) -> Result<(), String> {
    let data = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    for (p, _) in paths {
        let pp = Path::new(p);
        if pp == Path::new("/") {
            return Err("The whole file system cannot be trusted. Name the folders the program needs.".to_string());
        }
        if pp.starts_with(&data) || data.starts_with(pp) {
            return Err(format!("The path {} overlaps the data directory, which the helper can never reach. Name a path outside it.", p));
        }
        for bad in ["/proc", "/sys", "/dev", "/run", "/boot", "/etc/wmv", "/etc/credstore", "/etc/credstore.encrypted"] {
            if pp.starts_with(bad) {
                return Err(format!("The path {} is an area a program may not be trusted to reach. Name another path.", p));
            }
        }
    }
    Ok(())
}

pub struct Request {
    pub name: String,
    /// The digest the administrator read; it must be the deployed program's now.
    pub digest: String,
    pub definer: bool,
    pub os: bool,
    pub paths: Vec<(String, bool)>,
}

/// Records the trust of the deployed program `req.name`.
pub fn approve(db: &db::Database, loaded: &Loaded, req: &Request, data_dir: &Path, actor: &str, client: &str) -> Result<Approval, String> {
    let info = loaded.infos.get(&req.name).ok_or_else(|| format!("There is no deployed program {}. Deploy it first.", req.name))?;
    if info.digest != req.digest {
        return Err(format!("The deployed source of {} has the digest {}, not {}. Read the source that is deployed, then trust its digest.", req.name, info.digest, req.digest));
    }
    if !req.definer && !req.os {
        return Err("Trust names definer rights, operating-system access, or both. Say which.".to_string());
    }
    if req.definer && info.runs_as.is_none() {
        return Err(format!("The program {} does not declare RUNS AS, so it has no definer rights to trust.", req.name));
    }
    let mut paths = Vec::new();
    if req.os {
        if req.paths.is_empty() {
            return Err("Trusting operating-system access needs the paths the program may reach. Name at least one.".to_string());
        }
        for (p, w) in &req.paths {
            paths.push((clean_path(p)?, *w));
        }
        check_paths(&paths, data_dir)?;
    } else if !req.paths.is_empty() {
        return Err("Paths belong to operating-system access. Leave them out, or trust that access too.".to_string());
    }
    let a = Approval { name: req.name.clone(), digest: info.digest.clone(), definer: req.definer, os: req.os, paths, by: actor.to_string(), at: now_ms() };
    let mut b = Batch::new();
    b.put(TRUST, &key_appr(&a.name), a.to_stored().to_text().as_bytes());
    let e = audit_entry(db.name(), actor, client, &format!("trust {}", a.name), journal::audit::Action::PermissionChange, Some(a.to_stored().to_text().into_bytes()));
    db.commit(b, &[e]).map_err(|e| format!("The trust could not be written: {}.", e))?;
    Ok(a)
}

/// Withdraws the trust of `name`; false when there was none.
pub fn withdraw(db: &db::Database, name: &str, actor: &str, client: &str) -> Result<bool, String> {
    let had = db.store().get(TRUST, &key_appr(name)).map_err(|e| e.to_string())?;
    let Some(before) = had else { return Ok(false) };
    let mut b = Batch::new();
    b.delete(TRUST, &key_appr(name));
    let mut e = audit_entry(db.name(), actor, client, &format!("withdraw trust {}", name), journal::audit::Action::PermissionChange, None);
    e.before = Some(before);
    db.commit(b, &[e]).map_err(|e| format!("The withdrawal of trust could not be written: {}.", e))?;
    Ok(true)
}
