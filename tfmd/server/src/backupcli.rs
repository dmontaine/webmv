// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv backup ...` (backup design 1, 2, 5a, 8): `now`, `list`, `verify`, `prune`, `schedule`, `status`, `security`.
//! The command runs inside the server when one is up (the databases are open there), directly on the files when not.

use crate::admin::{actor, fail, fail_or_usage, items_json, json_format, open_system, uerr, usage, Args};
use auth::backups::{entry_json, made_json};
use auth::jx::Get;
use auth::restores::{RestoreError, RestoreRequest, TargetText};
use db::backup::prune::Rule;
use db::backup::verify::Outcome;
use db::backup::{names, BackupError, Kind};
use text::json::Json;

const BACKUP_USAGE: &str = "Usage:
  wmv backup now DB... | --all [--format json|text]      a backup of each database named (the system database is `system`), verified
                                                           before it is given its name; --all is every database, the system one last
  wmv backup list [--db DB] [--format json|text]         the backups, newest first (state, when, position, records, sealed or open)
  wmv backup verify DB [STAMP]                           open the backup(s) the way a restore will; a wrong one is renamed FAILED-STAMP
                                                           (exit 1), one that cannot be checked is left alone (exit 2), all right is exit 0
  wmv backup prune [DB...] [--keep-days N --keep-min M] [--dry-run [--as-of TIME]] [--open | --retired]
                                                           remove what the retention rule says (after a verified backup of the database);
                                                           --dry-run shows it without changing anything, --as-of TIME (RFC 3339) as of then;
                                                           --keep-min 0 is refused; --open removes the open backups early
                                                           --retired removes the backups, off-site copies, closed archives and before-restore
                                                           folders of retired keys, only while a verified backup under the current keys stands in
  wmv backup schedule [--format json|text]               when the nightly backup runs, the rule for a missed run, retention and scope
  wmv backup status [--format json|text]                 per database the newest backup and what needs attention, with its remedy
  wmv backup security [sealed|open]                      show, or set, how backups are protected; `open` is asked for at the terminal
  wmv backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME] [--from DIR] [--format json|text]
                                                           prepare a restore of DB: a copy beside the live database, made from the backup and the
                                                           frames after it, checked, with a restore id (24 hours; one per database; a second
                                                           replaces the first).  --to is RFC 3339 with an offset, or a local time in the database's
                                                           zone (2026-11-26 03:30; refused when the clocks make it ambiguous); --before N stops just
                                                           before transaction N; --latest is everything held.  --as NAME makes a new database NAME
                                                           from the same work instead (--from DIR takes the backups from another folder and needs --as)
  wmv backup swap DB RESTORE_ID [--yes] [--exactly]       put the prepared copy in place of DB (the old data kept in DB.before-restore-STAMP); asks
                                                           you to type `swap` at a terminal, or --yes for a script; --exactly leaves the sequences
                                                           as restored (they are raised to the live values otherwise).  The system database
                                                           is prepared and swapped from the machine only: no --yes, no --exactly, no --as
  wmv backup drill DB... | --all [--format json|text]    prove the backups can be put back: replay the newest verified backup and the frames since
                                                           it into a scratch folder, compare the records with the live database at that
                                                           position, re-check the sums of every backup kept (it only reads; weekly, Sunday 04:30,
                                                           as delivered); exit 0 all ok, 1 a drill failed or was refused, 2 one was skipped for space
  wmv backup kit [--out FILE [--passphrase]] | --verify [--kit-file FILE] [--mark-kept] [--format json|text]
                                                           the recovery key: show it on this terminal, write the kit to a new file (--passphrase
                                                           seals it under a passphrase), or type it back (or open a sealed file with --kit-file)
                                                           to prove it is right (--mark-kept records the paper as kept); it runs in its own
                                                           process and the key is read from standard input only (`wmv backup kit --help`)
  wmv backup offsite init FOLDER                         make an empty FOLDER ready to hold copies (a marker file; root when installed)
  wmv backup offsite now [DB...] [--format json|text]    copy each verified backup not yet in the off-site folder, then apply its retention
  wmv backup offsite verify [DB...] [--format json|text] re-check every copy in the off-site folder (it only reads)
Every subcommand takes [--data-dir DIR] [--key-file FILE].  Settings: backup_enabled, backup_drill_enabled, backup_time,
backup_keep_days, backup_keep_min, backup_scope, backup_security, backup_offsite_folder (`wmv settings show`).";

/// The warning of an open backup (backup design 5a), shown before the word `open` is typed.
pub const OPEN_WARNING: &str = "With open backups, anyone who gets a copy of a backup can read everything in it, encrypted fields included. Keep backups where only you can reach them. The tighter alternative, sealed backups, needs the recovery kit to restore on another machine.";

/// What the client does before `wmv backup security open` goes anywhere (the running server or the files): it must be
/// a terminal, the warning is shown, and the word `open` is typed.  Returns the arguments to send on (with the mark that
/// says it was done here), or the exit status.  Any `--typed-open` the person gave is dropped: only this puts it there.
pub fn gate_open(rest: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, i32> {
    let text: Vec<String> = rest.iter().map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    if text.first().map(String::as_str) == Some("swap") {
        return gate_swap(rest, &text);
    }
    let wants_open = text.first().map(String::as_str) == Some("security") && text.get(1).map(String::as_str) == Some("open");
    let mut args: Vec<Vec<u8>> = rest.iter().filter(|a| a.as_slice() != b"--typed-open").cloned().collect();
    if !wants_open {
        return Ok(args);
    }
    if !oslayer::is_terminal(0) || !oslayer::is_terminal(1) {
        oslayer::errln!("wmv backup: open backups are set only at the machine's terminal, by an administrator who reads the warning and types `open`: this is not a terminal. They are never set through the API, the studio or an agent.");
        return Err(2);
    }
    println!("{}", OPEN_WARNING);
    print!("Type open to turn on open backups, anything else to leave them sealed: ");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if line.trim() != "open" {
        println!("Not changed: backups stay sealed.");
        return Err(1);
    }
    args.push(b"--typed-open".to_vec());
    Ok(args)
}

/// What the client does before `wmv backup swap DB ID` goes anywhere: without `--yes` it must be a terminal, the person is
/// shown what the swap loses (asked of the server, which reads it and changes nothing), and types the word `swap`.  The
/// system database is never swapped with `--yes`: only the typed word.  A hand-typed `--typed-swap` is dropped: only this
/// puts it there.
fn gate_swap(rest: &[Vec<u8>], text: &[String]) -> Result<Vec<Vec<u8>>, i32> {
    let args: Vec<Vec<u8>> = rest.iter().filter(|a| a.as_slice() != b"--typed-swap" && a.as_slice() != b"--show-lost").cloned().collect();
    let yes = text.iter().any(|a| a == "--yes");
    // the database is the first word after `swap` that is not the value of an option
    let mut words: Vec<String> = Vec::new();
    let mut skip = false;
    for a in text.iter().skip(1) {
        if skip {
            skip = false;
        } else if matches!(a.as_str(), "--data-dir" | "--key-file" | "--format" | "--socket") {
            skip = true;
        } else if !a.starts_with("--") {
            words.push(a.clone());
        }
    }
    let db = words.first().cloned().unwrap_or_default();
    // no restore id (or too many words): the command says so, as a usage error, before anything is asked
    if words.len() != 2 {
        return Ok(args);
    }
    if yes && db == names::SYSTEM {
        oslayer::errln!("wmv backup: --yes is refused for the system database: it holds the people, the tokens and the grants, and the swap can bring some back. Swap it at a terminal and type the word swap.");
        return Err(1);
    }
    if yes || db.is_empty() {
        return Ok(args);
    }
    if !oslayer::is_terminal(0) || !oslayer::is_terminal(1) {
        oslayer::errln!("wmv backup: a swap is confirmed by typing the word swap at a terminal, and this is not one: use --yes in a script (never for the system database)");
        return Err(1);
    }
    let mut preview = args.clone();
    preview.push(b"--show-lost".to_vec());
    let code = crate::local::run_or_send("backup", run_backup, &preview);
    if code != 0 {
        return Err(code);
    }
    print!("Type swap to put the prepared copy in place of {}, anything else to leave it as it is: ", db);
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if line.trim() != "swap" {
        println!("Not changed: {} stays as it is.", db);
        return Err(1);
    }
    let mut args = args;
    args.push(b"--typed-swap".to_vec());
    Ok(args)
}

fn pattern_error(n: &str) -> String {
    uerr(format!("{:?} is not a database name: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.' (the system database is `system`)", n))
}

fn code_of(e: &BackupError) -> i32 {
    // every refusal is exit 1 (usage errors are made before a backup call is)
    let _: &Kind = &e.kind;
    1
}

pub fn run_backup(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(
        raw,
        &["data-dir", "key-file", "db", "format", "keep-days", "keep-min", "as-of", "to", "before", "backup", "as", "from", "key-id", "kit-id", "make", "where", "reason", "typed-id", "nonce", "proof", "ok", "marked", "key-file-written", "sealed", "source", "folder", "id", "unit", "kind", "new-kit-id", "new-kit-no", "free-bytes", "salt", "ops", "memory", "sealed-b64", "kit-no", "revoke", "pause", "sealed-file"],
        &["all", "dry-run", "open", "typed-open", "help", "latest", "swap", "yes", "exactly", "typed-swap", "show-lost", "retired"],
    ) {
        Ok(a) => a,
        Err(m) => return usage("backup", &format!("{}\n{}", m, BACKUP_USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", BACKUP_USAGE);
        return 0;
    }
    match run_inner(&a) {
        Ok(c) => c,
        Err(m) => fail_or_usage("backup", &m),
    }
}

fn want_names(a: &Args, from: usize) -> Result<Vec<String>, String> {
    let names: Vec<String> = a.pos[from..].to_vec();
    for n in &names {
        if !names::valid_db_name(n) {
            return Err(pattern_error(n));
        }
    }
    Ok(names)
}

fn run_inner(a: &Args) -> Result<i32, String> {
    let cmd = a.pos.first().map(String::as_str).unwrap_or("");
    let json = json_format(a)?;
    // A verification that cannot even get the master key or the system database could not be checked: exit 2, and
    // nothing is renamed (it has not looked at a backup).
    let (sys, _) = match open_system(a, false) {
        Ok(x) => x,
        Err(m) if cmd == "verify" => {
            oslayer::errln!("wmv backup: could not be checked: {}", m);
            return Ok(2);
        }
        Err(m) => return Err(m),
    };
    let who = actor();
    match cmd {
        "now" => {
            let targets = if a.flag("all") {
                if a.pos.len() > 1 {
                    return Err(uerr("--all takes no database names"));
                }
                sys.backup_all_names()
            } else {
                let n = want_names(a, 1)?;
                if n.is_empty() {
                    return Err(uerr("name the databases to back up, or say --all (the system database is `system`)"));
                }
                n
            };
            let mut worst = 0;
            let mut items = Vec::new();
            for (name, r) in sys.backup_many(&targets, &who, "local") {
                match r {
                    Ok(m) => {
                        if !json {
                            oslayer::outln!("{}\t{}\tverified\tposition {}\t{} records\t{}", m.db, m.stamp, m.archive_position, m.records, m.security);
                        }
                        let mut item = made_json(&m);
                        // off-site (stage 6): the copy in the same run; null while the setting is off
                        let copied = sys.offsite_after_backup(&m.db, &who, "local");
                        if let text::json::Json::Obj(o) = &mut item {
                            match &copied {
                                None => o.push(("offsite".to_string(), text::json::Json::Null)),
                                Some(Ok(())) => o.push(("offsite".to_string(), auth::jx::s("copied"))),
                                Some(Err(why)) => {
                                    o.push(("offsite".to_string(), auth::jx::s("failed")));
                                    o.push(("offsite_detail".to_string(), auth::jx::s(why)));
                                }
                            }
                        }
                        if let Some(Err(why)) = &copied {
                            oslayer::errln!("wmv backup: {}: the backup is kept, but its off-site copy failed: {}", m.db, why);
                            worst = worst.max(1);
                        }
                        items.push(item);
                    }
                    Err(e) => {
                        oslayer::errln!("wmv backup: {}: {}", name, e);
                        worst = worst.max(code_of(&e));
                    }
                }
            }
            if json {
                oslayer::outln!("{}", items_json(items));
            }
            Ok(worst)
        }
        "list" => {
            let db = a.opt("db").map(str::to_string).or_else(|| a.pos.get(1).cloned());
            if let Some(d) = &db {
                if !names::valid_db_name(d) {
                    return Err(pattern_error(d));
                }
            }
            let entries = sys.backup_entries(db.as_deref());
            if json {
                oslayer::outln!("{}", items_json(entries.iter().map(entry_json).collect()));
            } else {
                for e in &entries {
                    oslayer::outln!("{}\t{}\t{}\t{}\tposition {}\t{} records\t{}", e.db, e.stamp, e.state.word(), db::backup::names::iso(e.created_ms()), e.manifest.position, e.manifest.records, if e.security() == "open" { "open" } else { "sealed" });
                }
            }
            Ok(0)
        }
        "verify" => {
            let name = a.pos.get(1).ok_or_else(|| uerr("name the database: wmv backup verify DB [STAMP]"))?;
            if !names::valid_db_name(name) {
                return Err(pattern_error(name));
            }
            if a.pos.len() > 3 {
                return Err(uerr("wmv backup verify DB [STAMP]"));
            }
            if let Some(s) = a.pos.get(2) {
                if !names::valid_stamp(s) {
                    return Err(uerr(format!("{:?} is not a backup stamp: YYYYMMDD-HHMMSS (see `wmv backup list`)", s)));
                }
            }
            let outcomes = match sys.backup_verify(name, a.pos.get(2).map(String::as_str), &who, "local") {
                Ok(o) => o,
                Err(e) => return Ok(fail("backup", &e.message)),
            };
            if outcomes.is_empty() {
                return Err(format!("there is no backup of {}", name));
            }
            let mut items = Vec::new();
            let (mut failed, mut unchecked) = (false, false);
            for o in &outcomes {
                let (stamp, state, why) = match o {
                    Outcome::Verified { stamp, renamed_back } => (stamp.clone(), "verified".to_string(), if *renamed_back { Some("it verifies again: its name FAILED-STAMP was given back".to_string()) } else { None }),
                    Outcome::NeedsKit { stamp, generation } => (stamp.clone(), format!("needs kit {}", generation), Some("made under an earlier master key generation: only SHA256SUMS was checked".to_string())),
                    Outcome::Failed { stamp, why } => {
                        failed = true;
                        (stamp.clone(), "FAILED".to_string(), Some(why.clone()))
                    }
                    Outcome::Unchecked { stamp, why } => {
                        unchecked = true;
                        (stamp.clone(), "unchecked".to_string(), Some(why.clone()))
                    }
                };
                if !json {
                    oslayer::outln!("{}\t{}\t{}{}", name, stamp, state, why.as_ref().map_or(String::new(), |w| format!("\t{}", w)));
                }
                items.push(auth::jx::obj(vec![("db", auth::jx::s(name)), ("stamp", auth::jx::s(&stamp)), ("state", auth::jx::s(&state)), ("detail", why.as_deref().map_or(Json::Null, auth::jx::s))]));
            }
            if json {
                oslayer::outln!("{}", items_json(items));
            }
            Ok(if failed {
                1
            } else if unchecked {
                2
            } else {
                0
            })
        }
        "prune" => {
            let targets: Vec<String> = if a.pos.len() > 1 {
                want_names(a, 1)?
            } else {
                // every database that has a folder of backups
                db::backup::list::databases(&sys.backups_root())
            };
            let s = sys.backup_settings();
            let num = |n: &str| -> Result<Option<u64>, String> { a.opt(n).map(|v| v.parse::<u64>().map_err(|_| uerr(format!("--{} is a whole number", n)))).transpose() };
            let (kd, km) = (num("keep-days")?, num("keep-min")?);
            if a.flag("open") && (kd.is_some() || km.is_some()) {
                return Err(uerr("--open removes the open backups: it takes no --keep-days or --keep-min"));
            }
            if a.flag("retired") && (a.flag("open") || kd.is_some() || km.is_some()) {
                return Err(uerr("--retired removes the backups of retired key generations: it takes no --open, --keep-days or --keep-min"));
            }
            let rule = if kd.is_some() || km.is_some() { Some(Rule { keep_days: kd.unwrap_or(s.keep_days), keep_min: km.unwrap_or(s.keep_min) }) } else { None };
            if let Some(r) = &rule {
                if let Err(e) = db::backup::prune::check_rule(r) {
                    return Ok(fail("backup", &e.message));
                }
            }
            let as_of = match a.opt("as-of") {
                None => None,
                Some(t) => {
                    if !a.flag("dry-run") {
                        return Err(uerr("--as-of is for --dry-run: it shows what a run at that time would remove"));
                    }
                    Some(names::ms_of_iso(t).ok_or_else(|| uerr(format!("--as-of takes an RFC 3339 time with an offset, such as 2026-12-01T03:30:00Z, not {:?}", t)))?)
                }
            };
            let mut worst = 0;
            let mut items = Vec::new();
            for t in &targets {
                let r = if a.flag("open") {
                    sys.backup_prune_open(t, a.flag("dry-run"), &who, "local")
                } else if a.flag("retired") {
                    sys.backup_prune_retired(t, a.flag("dry-run"), &who, "local")
                } else {
                    sys.backup_prune(t, rule, as_of, a.flag("dry-run"), &who, "local")
                };
                match r {
                    Ok(rep) => {
                        if !json {
                            for k in &rep.removed {
                                oslayer::outln!("{}\t{}\t{}{}", t, k.folder, if rep.dry_run { "would remove: " } else { "removed: " }, k.reason);
                            }
                            if rep.removed.is_empty() {
                                oslayer::outln!("{}\tnothing to remove ({} kept){}", t, rep.keep.len(), rep.note.as_ref().map_or(String::new(), |n| format!(": {}", n)));
                            } else if let Some(c) = rep.archive_cut_to {
                                oslayer::outln!("{}\tthe live archive was cut to frame {}", t, c);
                            }
                        }
                        items.push(auth::jx::obj(vec![
                            ("db", auth::jx::s(t)),
                            ("dry_run", auth::jx::b(rep.dry_run)),
                            ("as_of", auth::jx::s(&names::iso(rep.as_of_ms))),
                            ("keep", Json::Arr(rep.keep.iter().map(|k| auth::jx::s(k)).collect())),
                            ("remove", Json::Arr(rep.removed.iter().map(|k| auth::jx::obj(vec![("stamp", auth::jx::s(&k.stamp)), ("folder", auth::jx::s(&k.folder)), ("reason", auth::jx::s(&k.reason))])).collect())),
                            ("archive_cut_to", rep.archive_cut_to.map_or(Json::Null, auth::jx::n)),
                            ("note", rep.note.as_deref().map_or(Json::Null, auth::jx::s)),
                        ]));
                    }
                    Err(e) => {
                        oslayer::errln!("wmv backup: {}: {}", t, e);
                        worst = worst.max(code_of(&e));
                    }
                }
            }
            if json {
                oslayer::outln!("{}", items_json(items));
            }
            Ok(worst)
        }
        "schedule" => {
            let doc = sys.backup_schedule_json(db::backup::names::ms_now());
            if json {
                oslayer::outln!("{}", doc.to_text());
            } else {
                let g = |k: &str| doc.get(k).map_or(String::new(), |v| match v {
                    Json::Str(s) => s.clone(),
                    Json::Num(n) => n.clone(),
                    Json::Bool(b) => b.to_string(),
                    _ => "(none)".to_string(),
                });
                oslayer::outln!("nightly backup: {}", if g("enabled") == "true" { "on" } else { "off" });
                oslayer::outln!("time: {} ({})", g("time"), g("time_zone"));
                oslayer::outln!("next at: {}", g("next_at"));
                oslayer::outln!("a missed run: {} (a server that was off at night backs up when it starts)", g("missed"));
                oslayer::outln!("keeps: {} days and at least {} verified backups of each database", g("keep_days"), g("keep_min"));
                oslayer::outln!("scope: {}; security: {}", g("scope"), g("security"));
                if let Some(d) = doc.get("drill") {
                    let s = |k: &str| match d.get(k) {
                        Some(Json::Str(s)) => s.clone(),
                        _ => "(none)".to_string(),
                    };
                    oslayer::outln!("weekly drill: {} ({} {}, {}); next at: {}; a missed run: {}", if d.boolean("enabled") == Some(true) { "on" } else { "off" }, s("day"), s("time"), s("time_zone"), s("next_at"), s("missed"));
                }
            }
            Ok(0)
        }
        "status" => {
            let doc = sys.backup_status_json(db::backup::names::ms_now());
            if json {
                oslayer::outln!("{}", doc.to_text());
            } else {
                if let Some(Json::Arr(dbs)) = doc.get("databases") {
                    for d in dbs {
                        let g = |k: &str| d.get(k).map_or(String::new(), |v| match v {
                            Json::Str(s) => s.clone(),
                            Json::Num(n) => n.clone(),
                            _ => "(none)".to_string(),
                        });
                        oslayer::outln!("{}\t{} backup(s), {} verified, newest {} (position {})", g("db"), g("backups"), g("verified"), g("newest"), g("archive_position"));
                        oslayer::outln!("  last drill: {}", last_drill_line(d.get("last_drill")));
                        if let Some(Json::Arr(h)) = d.get("health") {
                            for e in h {
                                oslayer::outln!("  {}: {} - {}", e.str("code").unwrap_or(""), e.str("detail").unwrap_or(""), e.str("remedy").unwrap_or(""));
                            }
                        }
                    }
                }
                if let Some(Json::Arr(h)) = doc.get("health") {
                    for e in h {
                        oslayer::outln!("{}: {} - {}", e.str("code").unwrap_or(""), e.str("detail").unwrap_or(""), e.str("remedy").unwrap_or(""));
                    }
                }
                oslayer::outln!("last drill: {}", last_drill_line(doc.get("last_drill")));
                oslayer::outln!("{}", sys.kit_status_line());
            }
            Ok(0)
        }
        "security" => match a.pos.get(1).map(String::as_str) {
            None => {
                let open = sys.backup_settings().open;
                if json {
                    oslayer::outln!("{}", auth::jx::obj(vec![("backup_security", auth::jx::s(if open { "open" } else { "sealed" }))]).to_text());
                } else {
                    oslayer::outln!("backup_security: {}", if open { "open" } else { "sealed" });
                }
                Ok(0)
            }
            Some("open") => {
                // The terminal, the warning and the typed word were done by the client (`gate_open`); a command that
                // did not come through it is refused here, whatever else it says.
                if !a.flag("typed-open") {
                    oslayer::errln!("wmv backup: open backups are set only at the machine's terminal, by an administrator who reads the warning and types `open`");
                    return Ok(2);
                }
                match sys.set_backup_security_open_at_terminal(&who, "local") {
                    Ok(Some(c)) => oslayer::outln!("{}", c.line()),
                    Ok(None) => oslayer::outln!("backup_security is open already"),
                    Err(m) => return Err(m),
                }
                oslayer::outln!("Every backup made from now on also holds its database's key in the clear. Backups already made stay as they are. `wmv backup status` lists this as a health entry while it is on.");
                Ok(0)
            }
            Some("sealed") => {
                match sys.set_backup_security_sealed(&who, "local") {
                    Ok(Some(c)) => oslayer::outln!("{}", c.line()),
                    Ok(None) => oslayer::outln!("backup_security is sealed already"),
                    Err(m) => return Err(m),
                }
                oslayer::outln!("The next backups are sealed. The open backups already made stay readable by anyone who has a copy until they age out: `wmv backup prune --open` removes them early (once a sealed verified backup stands in for them).");
                Ok(0)
            }
            Some(other) => Err(uerr(format!("backup security is sealed or open, not {:?}", other))),
        },
        "restore" => run_restore(a, &sys, json, &who),
        "swap" => run_swap(a, &sys, json, &who),
        "drill" => run_drill(a, &sys, json, &who),
        // what the recovery-kit command tells the system (the key id, the generation, where, a one-time proof): never a key
        "kit-note" | "kit" => crate::kitcli::run_note(a, &sys, &who),
        "offsite-note" => run_offsite_note(a, &sys, &who),
        // what `key rotate` tells the system (the generation, the key id, the kit's id): never a key
        "rotate-note" => crate::rotcli::run_note(a, &sys, &who),
        "offsite" => run_offsite(a, &sys, json, &who),
        _ => Err(uerr(format!("say what to do\n{}", BACKUP_USAGE))),
    }
}

/// `wmv backup drill DB... | --all`: a drill is asked for by name, takes no other option, and always uses the newest verified
/// backup.  Exit 0 when every drill is `ok`, 1 when one `failed` or was refused (an unknown database, a held lock), 2 when
/// none failed but one was `skipped` (short of space: nothing was checked).
fn run_drill(a: &Args, sys: &auth::System, json: bool, who: &str) -> Result<i32, String> {
    for o in ["db", "backup", "as", "from", "keep-days", "keep-min", "as-of", "to", "before"] {
        if a.opt(o).is_some() {
            return Err(uerr(format!("unknown option --{}: a drill always takes the newest verified backup (wmv backup drill DB... | --all)", o)));
        }
    }
    for f in ["dry-run", "open", "latest", "swap", "yes", "exactly", "typed-open", "typed-swap", "show-lost"] {
        if a.flag(f) {
            return Err(uerr(format!("unknown option --{}: a drill always takes the newest verified backup (wmv backup drill DB... | --all)", f)));
        }
    }
    let targets = if a.flag("all") {
        if a.pos.len() > 1 {
            return Err(uerr("--all takes no database names"));
        }
        sys.backup_all_names()
    } else {
        let n = want_names(a, 1)?;
        if n.is_empty() {
            return Err(uerr("name the databases to drill, or say --all (the system database is `system`)"));
        }
        n
    };
    let (mut failed, mut skipped) = (false, false);
    let mut items = Vec::new();
    for (name, r) in sys.drill_many(&targets, who, "local") {
        match r {
            Ok(d) => {
                use db::backup::drill::Verdict;
                match d.verdict {
                    Verdict::Ok => {
                        if !json {
                            oslayer::outln!("{}\tok\tbackup {}, {} records at position {}", d.db, d.stamp.as_deref().unwrap_or("-"), d.records, d.position.unwrap_or(0));
                        }
                    }
                    Verdict::Failed | Verdict::Skipped => {
                        failed |= d.verdict == Verdict::Failed;
                        skipped |= d.verdict == Verdict::Skipped;
                        let why = d.detail.as_deref().unwrap_or("");
                        if !json {
                            oslayer::outln!("{}\t{}\t{}", d.db, d.verdict.word(), why);
                        }
                        oslayer::errln!("wmv backup: {}: drill {}: {}", d.db, d.verdict.word(), why);
                    }
                }
                items.push(auth::drills::drilled_json(&d));
            }
            Err(e) => {
                oslayer::errln!("wmv backup: {}: {}", name, e);
                failed = true;
            }
        }
    }
    if json {
        oslayer::outln!("{}", items_json(items));
    }
    Ok(if failed {
        1
    } else if skipped {
        2
    } else {
        0
    })
}

/// A last drill as one plain line: when, how it ended, from which backup.
fn last_drill_line(l: Option<&Json>) -> String {
    match l {
        Some(d @ Json::Obj(_)) => format!(
            "{} at {}{}",
            if d.boolean("ok") == Some(true) { "ok" } else { "failed" },
            d.str("at").unwrap_or(""),
            match (d.str("stamp"), d.num("records"), d.num("position")) {
                (Some(s), Some(r), Some(p)) => format!(" (backup {}, {} records at position {})", s, r, p),
                (Some(s), _, _) => format!(" (backup {})", s),
                _ => String::new(),
            }
        ),
        _ => "none yet".to_string(),
    }
}

/// A restore error as the command says it: a usage error (exit 2) or a refusal (exit 1).
fn restore_failure(e: RestoreError) -> String {
    match e {
        RestoreError::Usage(m) => uerr(m),
        RestoreError::Backup(b) => b.message,
    }
}

fn answer_text(doc: &Json, key: &str) -> String {
    match doc.get(key) {
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Num(n)) => n.clone(),
        _ => String::new(),
    }
}

fn run_restore(a: &Args, sys: &auth::System, json: bool, who: &str) -> Result<i32, String> {
    if a.flag("swap") {
        return Err(uerr("`backup restore DB --swap` is retired: it is `wmv backup swap DB RESTORE_ID` (prepare first with `wmv backup restore DB --latest`, which answers the restore id)"));
    }
    let name = a.pos.get(1).ok_or_else(|| uerr("name the database: wmv backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME]"))?;
    if a.pos.len() > 2 {
        return Err(uerr("wmv backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME] [--from DIR]"));
    }
    if !names::valid_db_name(name) {
        return Err(pattern_error(name));
    }
    let modes = [a.opt("to").is_some(), a.opt("before").is_some(), a.flag("latest"), a.opt("backup").is_some()].iter().filter(|m| **m).count();
    if modes != 1 {
        return Err(uerr("say what to restore to with exactly one of --to TIME, --before N, --latest or --backup STAMP"));
    }
    let target = if let Some(t) = a.opt("to") {
        TargetText::To(t.to_string())
    } else if let Some(n) = a.opt("before") {
        TargetText::Before(n.parse::<u64>().map_err(|_| uerr(format!("--before takes a transaction number (a whole number), not {:?}", n)))?)
    } else if a.flag("latest") {
        TargetText::Latest
    } else {
        let s = a.opt("backup").unwrap_or("");
        if !names::valid_stamp(s) {
            return Err(uerr(format!("{:?} is not a backup stamp: YYYYMMDD-HHMMSS (see `wmv backup list`)", s)));
        }
        TargetText::Backup(s.to_string())
    };
    let as_name = a.opt("as");
    if let Some(n) = as_name {
        if !settings::valid_name(n) {
            return Err(uerr(format!("{:?} is not a database name: 1 to 64 characters, lower-case letters, digits, '_', '-' and '.'", n)));
        }
        if !names::valid_new_db_name(n) {
            return Err(format!("{:?} cannot be the name of a new database: it is not `system`, does not end in .prepared and does not hold .before-restore-", n));
        }
    }
    let from = a.opt("from").map(std::path::Path::new);
    // authz-b2 F2: a database made now inherits no administrator from an earlier one of the same name
    if let Some(n) = as_name {
        sys.clear_db_admin_name(n, who, "local")?;
    }
    let r = RestoreRequest { db: name, target, as_name, from };
    let doc = sys.restore_prepare(&r, who, "local").map_err(restore_failure)?;
    if json {
        oslayer::outln!("{}", doc.to_text());
        return Ok(0);
    }
    let g = |k: &str| answer_text(&doc, k);
    if as_name.is_some() {
        oslayer::outln!("made the database {} from the backup {} of {}: {} records, restored to position {} ({}; {} transaction(s) of {} were made after it)", g("as"), g("backup"), g("db"), g("records"), g("last_transaction"), g("instant_local"), g("lost_after"), g("db"));
        oslayer::outln!("it starts quiet: its jobs are paused and its AI, API and helper switches are off (`wmv backup status` lists what to turn on)");
    } else {
        oslayer::outln!(
            "prepared a restore of {} to the backup {} at position {} ({}, {} in the database's zone): {} records, {} transaction(s) made after it would be lost",
            g("db"),
            g("backup"),
            g("last_transaction"),
            g("instant_utc"),
            g("instant_local"),
            g("records"),
            g("lost_after")
        );
        oslayer::outln!("restore id {} (expires {}){}", g("restore_id"), g("expires_at"), match doc.get("replaced") {
            Some(Json::Str(old)) => format!("; it replaced the prepared copy {}", old),
            _ => String::new(),
        });
        oslayer::outln!("next: wmv backup swap {} {}", g("db"), g("restore_id"));
        if let Some(d) = doc.get("security_difference") {
            oslayer::outln!("what the swap would bring back or loosen in security terms: {}", d.to_text());
        }
    }
    Ok(0)
}

fn run_swap(a: &Args, sys: &auth::System, json: bool, who: &str) -> Result<i32, String> {
    let name = a.pos.get(1).ok_or_else(|| uerr("name the database: wmv backup swap DB RESTORE_ID [--yes] [--exactly]"))?;
    let id = a.pos.get(2).ok_or_else(|| uerr("a swap needs the restore id `wmv backup restore` answered: wmv backup swap DB RESTORE_ID [--yes] [--exactly]"))?;
    if a.pos.len() > 3 {
        return Err(uerr("wmv backup swap DB RESTORE_ID [--yes] [--exactly]"));
    }
    if !names::valid_db_name(name) {
        return Err(pattern_error(name));
    }
    let is_system = name == names::SYSTEM;
    if a.flag("show-lost") {
        let doc = sys.restore_swap_preview(name, id).map_err(restore_failure)?;
        if json {
            oslayer::outln!("{}", doc.to_text());
        } else {
            oslayer::outln!(
                "{}: the swap takes the database back to the backup {} at position {} ({}); {} transaction(s) made after it will no longer be in the database (they stay in the folder {}.before-restore-STAMP, which WebMV never removes)",
                name,
                answer_text(&doc, "backup"),
                answer_text(&doc, "last_transaction"),
                answer_text(&doc, "instant_local"),
                answer_text(&doc, "lost_after"),
                name
            );
        }
        return Ok(0);
    }
    if is_system {
        if a.flag("yes") {
            return Err("--yes is refused for the system database: it holds the people, the tokens and the grants, and the swap can bring some back. Swap it at a terminal and type the word swap".into());
        }
        if a.flag("exactly") {
            return Err("--exactly is refused for the system database: what was revoked or disabled in the live system always stays so".into());
        }
        if !a.flag("typed-swap") {
            return Err("the system database is swapped only by typing the word swap at a terminal, on the machine".into());
        }
        if crate::local::context_for(&a.data_dir()).is_some() {
            return Err("the system database is the running server's own: stop `wmv serve`, run `wmv backup swap system ID` again, then start the server (every session ends with it)".into());
        }
    } else if !a.flag("yes") && !a.flag("typed-swap") {
        return Err("a swap is confirmed by typing the word swap at a terminal, or with --yes in a script".into());
    }
    let doc = if is_system { sys.restore_swap_system(id, who, "local") } else { sys.restore_swap(name, id, a.flag("exactly"), who, "local") }.map_err(restore_failure)?;
    if json {
        oslayer::outln!("{}", doc.to_text());
        return Ok(0);
    }
    let g = |k: &str| answer_text(&doc, k);
    oslayer::outln!("swapped {}: restored to the backup {} at position {} ({}); {} transaction(s) after it are not in the database", g("db"), g("backup"), g("last_transaction"), g("instant_local"), g("lost_after"));
    oslayer::outln!("the old data is kept in {} (WebMV never removes it); the database is on a new line, with its jobs paused and its AI, API and helper switches off until you turn them on", g("kept"));
    match doc.get("line_base") {
        Some(Json::Str(s)) => oslayer::outln!("a verified backup of the new line was made: {}", s),
        _ => oslayer::outln!("the backup of the new line failed: run `wmv backup now {}`", g("db")),
    }
    Ok(0)
}

// ---- off-site copies (stage 6) ---------------------------------------------------------------------------------------------------------

/// The hidden `backup offsite-note VERB`: what `backup offsite init` tells the system (`init`: the folder, its id, whether a unit was
/// made) and asks of it (`open-backups`: whether backups are open, for the second confirmation).
fn run_offsite_note(a: &Args, sys: &auth::System, who: &str) -> Result<i32, String> {
    let need = |n: &str| a.opt(n).ok_or_else(|| uerr(format!("offsite-note needs --{}", n)));
    match a.pos.get(1).map(String::as_str).unwrap_or("") {
        "init" => {
            sys.offsite_init_record(need("folder")?, need("id")?, need("unit")? == "true", who, "local")?;
            oslayer::outln!("{}", auth::jx::obj(vec![("recorded", auth::jx::b(true))]).to_text());
        }
        "open-backups" => oslayer::outln!("{}", auth::jx::obj(vec![("open", auth::jx::b(sys.backup_settings().open))]).to_text()),
        _ => return Err(uerr("offsite-note: init or open-backups")),
    }
    Ok(0)
}

/// `backup offsite now [DB...]` and `backup offsite verify [DB...]` (`init` is the command line's own: `offsitecli`).
fn run_offsite(a: &Args, sys: &auth::System, json: bool, who: &str) -> Result<i32, String> {
    let sub = a.pos.get(1).map(String::as_str).unwrap_or("");
    if !matches!(sub, "now" | "verify") {
        return Err(uerr(format!("say what to do: `offsite init FOLDER`, `offsite now [DB...]` or `offsite verify [DB...]`\n{}", BACKUP_USAGE)));
    }
    let only = want_names(a, 2)?;
    let r = if sub == "now" { sys.offsite_now(&only, who, "local") } else { sys.offsite_verify(&only, who, "local") };
    let (doc, bad) = match r {
        Ok(x) => x,
        Err((2, m)) => {
            oslayer::errln!("wmv backup: could not be checked: {}", m);
            return Ok(2);
        }
        Err((_, m)) => return Err(m),
    };
    if json {
        oslayer::outln!("{}", doc.to_text());
    } else if let Some(Json::Arr(items)) = doc.get("items") {
        for i in items {
            let (db, stamp, state) = (i.str("db").unwrap_or(""), i.str("stamp").unwrap_or(""), i.str("state").unwrap_or(""));
            match (sub, i.str("detail")) {
                ("now", None) => oslayer::outln!("{}  {}  {}, {} bytes", db, state, stamp, i.num("bytes").unwrap_or(0)),
                (_, Some(d)) => oslayer::outln!("{}  {}  {}  {}", db, state, stamp, d),
                (_, None) => oslayer::outln!("{}  {}  {}", db, state, stamp),
            }
        }
    }
    Ok(if bad { 1 } else { 0 })
}
