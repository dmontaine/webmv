// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv conv`: import an SD hashed file into a new WebMV database.
//!
//! The target argument names a database: `<target>.wmv` (data), `<target>.key`,
//! `<target>.audit`, `<target>.wal-archive`. The imported file becomes one keyspace
//! (`IMPORT_KS`); its name (the last part of the source path) is the key of its `file/1` record
//! in the `FILES` keyspace (see `file_record`).  What an SD header holds that WebMV does not keep
//! (the number of records at import, the case-insensitive and no-resize flags, a trigger name) is
//! said on the report and not stored; the next sequential id goes to the file's counter.
//!
//! With `--dict` the SD dictionary of the file describes it in the catalog (see `dict`), the data
//! is converted to match, and a report (text or `--json`) says what was made and what a person
//! must look at; `--dry-run` makes the same report and writes nothing.

pub mod args;
pub mod dict;
pub mod import;
pub mod report;
pub mod term;

use args::{Cli, Tool, CONV_USAGE};
use db::master::{self, Source};
use db::{Database, Error, Paths};
use dh::header::Header;
use dh::read::shown;
use import::{cat, Encoding, Imported};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use store::ks;

const BANNER: &str = "WebMV CONV 0.1.0   Copyright (c) Donald Montaine";

/// The keyspace an imported file is written to (the first one a user file can have).
pub const IMPORT_KS: u32 = ks::FIRST_USER;

/// Print the skip lines of an import to standard error, in their order.
pub fn print_skips(skips: &[import::Skip]) {
    for s in skips {
        term::err(&cat(&[b"skipped ", shown(&s.id).as_bytes(), b": ", s.reason.as_bytes()]));
    }
}

/// "a", "a and b", "a, b and c": ids spelled so that their differences show.
fn id_list(ids: &[Vec<u8>]) -> String {
    let names: Vec<String> = ids.iter().map(|i| import::spelled(i)).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {}", rest.join(", "), last),
        _ => names.join(""),
    }
}

/// The lines that report ids WebMV would turn into one record (the LOUD rule): one per group, then
/// the verdict. `merge` is `--merge-nfc-equal`: the groups are merged and each merge is said; without
/// it the import is refused. `what` names the file ("the dictionary" or "the data").
pub fn nfc_lines(what: &str, groups: &[Vec<Vec<u8>>], merge: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for g in groups {
        let (last, others) = g.split_last().expect("a group has ids");
        if merge {
            lines.push(format!("merged: in {} the ids {} are one id in WebMV (ids are kept in NFC form): the record of {} was kept, the data of {} was not", what, id_list(g), import::spelled(last), id_list(others)));
        } else {
            lines.push(format!("refused: in {} the ids {} are one id in WebMV (ids are kept in NFC form), so their records would become one", what, id_list(g)));
        }
    }
    if !merge && !groups.is_empty() {
        lines.push(format!(
            "nothing was imported: {} group(s) of ids would merge. Look at them in the source, or run again with --merge-nfc-equal to merge them (the record of the last id of each group is kept and the data of the others is lost)",
            groups.len()
        ));
    }
    lines
}

/// Applies the rule to an import: Err is the refusal (printed, nothing may be written); Ok is how
/// many records were merged away and the lines that said so (each printed to standard output).
pub fn apply_nfc_rule(imp: &mut import::Imported, what: &str, merge: bool) -> Result<(usize, Vec<String>), ()> {
    apply_nfc_rule_to(imp, what, merge, term::out)
}

/// As `apply_nfc_rule`; `say` prints the lines of a merge (a JSON report keeps standard output
/// for the document and says them on standard error).
pub fn apply_nfc_rule_to(imp: &mut import::Imported, what: &str, merge: bool, say: fn(&[u8])) -> Result<(usize, Vec<String>), ()> {
    let groups = imp.nfc_groups();
    if groups.is_empty() {
        return Ok((0, Vec::new()));
    }
    let lines = nfc_lines(what, &groups, merge);
    if !merge {
        for l in &lines {
            term::err(l.as_bytes());
        }
        return Err(());
    }
    for l in &lines {
        say(l.as_bytes());
    }
    Ok((imp.merge_nfc(), lines))
}

/// The ending of the summary line when records were merged.
fn merged_note(merged: usize) -> String {
    if merged > 0 {
        format!(", merged {}", merged)
    } else {
        String::new()
    }
}

/// The name an imported file gets in the catalog: the last component of the source path.
pub fn file_name_of(source: &[u8]) -> Vec<u8> {
    match Path::new(OsStr::from_bytes(source)).file_name() {
        Some(n) => n.as_bytes().to_vec(),
        None => b"data".to_vec(),
    }
}

/// The `file/1` record of an imported file: its name and keyspace, and no description of its
/// fields (they are `F1`, `F2`, ... until the catalog describes them).
pub fn file_record(name: &[u8], ks: u32) -> Vec<u8> {
    catalog::filerec::bare(&String::from_utf8_lossy(name), ks)
}

/// The counter the file's next sequential id continues from: the SD file's next id less one (the
/// API gives `counter + 1`), when the file had one.
pub fn id_counter(h: &Header) -> Option<u64> {
    u64::try_from(h.next_seq).ok().filter(|n| *n > 0).map(|n| n - 1)
}

/// Writes the imported records and the file's record into `db` as one transaction.
pub fn write_database(db: &Database, name: &[u8], imp: &Imported) -> Result<(), txn::TxnError> {
    write_file(db, name, imp, IMPORT_KS)
}

/// As `write_database`, into keyspace `file_ks`.
pub fn write_file(db: &Database, name: &[u8], imp: &Imported, file_ks: u32) -> Result<(), txn::TxnError> {
    let mut s = db.session();
    s.set_identity("wmv conv", "local");
    // DF-74 (S4): an import is the operator's own act: every file is readable to it
    s.set_readable(Some(txn::all_readable()));
    s.begin();
    let r = (|| {
        for (id, data) in &imp.records {
            s.write(file_ks, id, data)?;
        }
        if let Some(n) = id_counter(&imp.source) {
            s.write(ks::SEQUENCES, format!("id:{}", file_ks).as_bytes(), &n.to_be_bytes())?;
        }
        s.write(ks::FILES, name, &file_record(name, file_ks))
    })();
    match r {
        Ok(()) => s.commit(),
        Err(e) => {
            s.rollback();
            Err(e)
        }
    }
}

/// Entry point of `wmv conv`: `args` is the command line after the subcommand name.
pub fn run(raw: &[Vec<u8>]) -> i32 {
    match args::parse(Tool::Conv, raw) {
        Cli::Help => {
            term::out_lines(&CONV_USAGE);
            0
        }
        Cli::Version => {
            term::out(BANNER.as_bytes());
            0
        }
        Cli::Usage | Cli::Dump { .. } => {
            term::err_lines(&CONV_USAGE);
            2
        }
        Cli::Message(m) => {
            term::err(m.as_bytes());
            2
        }
        Cli::Conv { from, source, target, name, key_file, merge_nfc, dict, dry_run, json } => {
            if dry_run {
                let label = if target.is_empty() { "DB".to_string() } else { String::from_utf8_lossy(&target).into_owned() };
                dry_run_report(from, &source, name.as_deref(), dict.as_deref().unwrap_or_default(), merge_nfc, json, &label)
            } else {
                convert(from, source, target, key_file, merge_nfc, dict, json)
            }
        }
        Cli::ConvInto { from, source, into, name, key_file, dict, data_dir, merge_nfc, dry_run, json } => {
            if dry_run {
                dry_run_report(from, &source, name.as_deref(), dict.as_deref().unwrap_or_default(), merge_nfc, json, &String::from_utf8_lossy(&into))
            } else {
                convert_into(from, source, into, name, key_file, dict, data_dir, merge_nfc, json)
            }
        }
    }
}

/// A database path from raw bytes.
fn base_of(target: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(target))
}

/// The data file and, when given, its dictionary, read and checked for ids that merge.
struct Prepared {
    imp: Imported,
    dict: Option<Imported>,
    merged: usize,
    merge_lines: Vec<String>,
}

/// Reads the source (and the dictionary), says what was skipped, applies the NFC rule to both.
/// `quiet` (a JSON report) keeps standard output free for the document. Err is the exit status.
fn prepare(from: Encoding, source: &[u8], dict: Option<&[u8]>, merge_nfc: bool, quiet: bool) -> Result<Prepared, i32> {
    let source_os = OsStr::from_bytes(source);
    if is_database(Path::new(source_os)) {
        term::err(&cat(&[source, b" is already a WebMV database"]));
        return Err(2);
    }
    let mut imp = match import::import(source_os, from) {
        Ok(i) => i,
        Err(msg) => {
            term::err(&msg);
            return Err(2);
        }
    };
    print_skips(&imp.skips);
    let say: fn(&[u8]) = if quiet { term::err } else { term::out };
    // Ids that are one id once in NFC form would silently become one record: refuse, or merge aloud.
    let Ok((mut merged, mut merge_lines)) = apply_nfc_rule_to(&mut imp, "the data", merge_nfc, say) else { return Err(2) };
    let dict_imp = match dict {
        Some(d) => match import::import(OsStr::from_bytes(d), from) {
            Ok(mut i) => {
                print_skips(&i.skips);
                match apply_nfc_rule_to(&mut i, "the dictionary", merge_nfc, say) {
                    Ok((n, l)) => {
                        merged += n;
                        merge_lines.extend(l);
                    }
                    Err(()) => return Err(2),
                }
                Some(i)
            }
            Err(msg) => {
                term::err(&cat(&[b"the dictionary: ", &msg]));
                return Err(2);
            }
        },
        None => None,
    };
    Ok(Prepared { imp, dict: dict_imp, merged, merge_lines })
}

/// Prints the dictionary report (text, or one JSON document) and gives the exit status.
fn print_report(plan: &dict::Plan, outcome: &report::Outcome, ctx: &report::Context, json: bool, skips_or_merges: bool) -> i32 {
    if json {
        term::out(report::json(plan, outcome, ctx).to_text().as_bytes());
    } else {
        for l in report::text(plan, outcome, ctx) {
            term::out(l.as_bytes());
        }
        if let Some(f) = &outcome.fatal {
            term::err(f.as_bytes());
        }
    }
    if outcome.fatal.is_some() {
        2
    } else {
        i32::from(skips_or_merges || !outcome.refused.is_empty())
    }
}

/// `--dry-run`: the report of an import, made against a scratch catalog that holds no data (it
/// lives in the temporary directory for the length of the run); the target database is not
/// opened and nothing is written to it.
fn dry_run_report(from: Encoding, source: &[u8], name: Option<&[u8]>, dict_path: &[u8], merge_nfc: bool, json: bool, database: &str) -> i32 {
    let p = match prepare(from, source, Some(dict_path), merge_nfc, json) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let fname = name.map(|n| n.to_vec()).unwrap_or_else(|| file_name_of(source));
    let fname_s = String::from_utf8_lossy(&fname).into_owned();
    let label = String::from_utf8_lossy(dict_path).into_owned();
    let plan = dict::plan(&fname_s, &p.imp, p.dict.as_ref().expect("a dictionary"), &label);
    let dir = std::env::temp_dir().join(format!("wmv-conv-dry-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    let outcome = match scratch_apply(&dir, &fname_s, &plan) {
        Ok(o) => o,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            term::err(format!("cannot make the scratch catalog for the dry run: {}", e).as_bytes());
            return 2;
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    let ctx = report::Context { file: &fname_s, dict_label: &label, database, dry_run: true, read: p.imp.read, written: p.imp.records.len(), skipped: p.imp.skips.len(), merged: p.merged, merge_lines: &p.merge_lines };
    print_report(&plan, &outcome, &ctx, json, !p.imp.skips.is_empty() || p.merged > 0)
}

/// The plan applied to a new catalog with no records, in `dir`.
fn scratch_apply(dir: &Path, file: &str, plan: &dict::Plan) -> Result<report::Outcome, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?;
        f.read_exact(&mut key).map_err(|e| e.to_string())?;
    }
    let db = Database::create(&dir.join("scratch"), &crypto::SecretKey::from_bytes(&key)).map_err(|e| e.to_string())?;
    let out = report::apply(db.catalog(), file, plan, false);
    drop(db);
    Ok(out)
}

fn convert(from: Encoding, source: Vec<u8>, target: Vec<u8>, key_file: Option<Vec<u8>>, merge_nfc: bool, dict_path: Option<Vec<u8>>, json: bool) -> i32 {
    let paths = Paths::of(base_of(&target));
    let in_the_way = |p: &Paths| p.any_exists() || std::fs::symlink_metadata(&p.base).is_ok();
    let already = || {
        term::err(&cat(&[&target, b" already exists"]));
        2
    };
    if in_the_way(&paths) {
        return already();
    }
    let mut prep = match prepare(from, &source, dict_path.as_deref(), merge_nfc, json) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let merged = prep.merged;
    let name = file_name_of(&source);
    let name_s = String::from_utf8_lossy(&name).into_owned();
    let label = dict_path.as_ref().map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
    let mut plan = prep.dict.as_ref().map(|d| dict::plan(&name_s, &prep.imp, d, &label));
    if let Some(p) = &mut plan {
        prep.imp.records = std::mem::take(&mut p.records);
    }
    let imp = &prep.imp;
    let written = imp.records.len();
    let opt = key_file.as_ref().map(|k| Path::new(OsStr::from_bytes(k)).to_path_buf());
    let (master_key, source_of_key) = match master::resolve(opt.as_deref(), &paths.base, true) {
        Ok(k) => k,
        Err(u) => {
            if u.made {
                term::err(&cat(&[b"cannot create ", &target, b": ", u.reason.as_bytes()]));
            } else {
                term::err(&cat(&[b"cannot read master key file ", u.path.as_os_str().as_bytes(), b": ", u.reason.as_bytes()]));
            }
            return 2;
        }
    };
    let generated = match &source_of_key {
        Source::Generated(p) => Some(p.clone()),
        _ => None,
    };
    let undo_key = || {
        if let Some(p) = &generated {
            let _ = std::fs::remove_file(p);
        }
    };
    if in_the_way(&paths) {
        undo_key();
        return already();
    }
    let db = match Database::create(&paths.base, &master_key) {
        Ok(d) => d,
        Err(e) => {
            undo_key();
            let reason = match &e {
                Error::Io(r) => r.clone(),
                Error::Store(store::Error::NotFound) => "No such file or directory".to_string(),
                other => other.to_string(),
            };
            term::err(&cat(&[b"cannot create ", &target, b": ", reason.as_bytes()]));
            return 2;
        }
    };
    let wrote = write_database(&db, &name, imp);
    if let Err(e) = wrote {
        drop(db);
        term::err(&cat(&[b"cannot write ", &target, b": ", e.to_string().as_bytes()]));
        if let Err(r) = paths.remove_all() {
            term::err(&cat(&[b"could not remove the unfinished ", &target, b": ", r.as_bytes()]));
        }
        undo_key();
        return 2;
    }
    let outcome = plan.as_ref().map(|p| report::apply(db.catalog(), &name_s, p, true));
    drop(db);
    if let Some(p) = generated {
        term::err(&cat(&[
            b"made master key file ",
            p.as_os_str().as_bytes(),
            b" (a development convenience: it opens every database made with it, so keep it safe)",
        ]));
    }
    print_notes(imp, json);
    let skipped = imp.skips.len();
    let status = i32::from(skipped > 0 || merged > 0);
    match (&plan, &outcome) {
        (Some(p), Some(o)) => {
            let ctx = report::Context { file: &name_s, dict_label: &label, database: &String::from_utf8_lossy(&target), dry_run: false, read: imp.read, written, skipped, merged, merge_lines: &prep.merge_lines };
            print_report(p, o, &ctx, json, status == 1).max(status)
        }
        _ => {
            term::out(format!("read {}, written {}, skipped {}{}", imp.read, written, skipped, merged_note(merged)).as_bytes());
            status
        }
    }
}

/// What the import did not carry over, said after a conversion (on standard error with a JSON report).
fn print_notes(imp: &Imported, quiet: bool) {
    let say: fn(&[u8]) = if quiet { term::err } else { term::out };
    let src = &imp.source;
    if src.index_map != 0 {
        say(format!("{} index subfile(s) not converted: build the indices again in WebMV", src.index_map.count_ones()).as_bytes());
    }
    if !src.trigger_name().is_empty() {
        say(&cat(&[b"trigger ", shown(src.trigger_name()).as_bytes(), b" is not kept: the catalog does not store a trigger name (it is named here only)"]));
    }
    if imp.dropped_code > 0 {
        say(format!("compiled code dropped from {} I-type record(s): WebMV compiles them again", imp.dropped_code).as_bytes());
    }
}

/// `wmv conv SOURCE --into DB [--file NAME]`: the SD file becomes a new file of an existing
/// database (refused when the name is taken), in one transaction.
#[allow(clippy::too_many_arguments)]
fn convert_into(from: Encoding, source: Vec<u8>, into: Vec<u8>, name: Option<Vec<u8>>, key_file: Option<Vec<u8>>, dict_path: Option<Vec<u8>>, data_dir: Option<Vec<u8>>, merge_nfc: bool, json: bool) -> i32 {
    // A database is named by its path, or by its name in the data directory (as every tool).
    let is_path = into.contains(&b'/') || into.ends_with(b".wmv") || into.ends_with(db::OLD_DATA_EXT.as_bytes());
    let dir = data_dir.as_ref().map(|d| PathBuf::from(OsStr::from_bytes(d))).unwrap_or_else(|| PathBuf::from("/var/lib/wmv"));
    let in_cwd = Paths::from_arg(Path::new(OsStr::from_bytes(&into)));
    let paths = if is_path || (data_dir.is_none() && (in_cwd.data.is_file() || in_cwd.old_data().is_file())) { in_cwd } else { Paths::of(&dir.join(OsStr::from_bytes(&into))) };
    // (a database made under the project's first name is renamed once, here as in every command that opens one)
    if let Err(why) = paths.adopt_old_name() {
        term::err(&cat(&[&into, b": ", why.as_bytes()]));
        return 2;
    }
    if !paths.data.is_file() {
        term::err(&cat(&[&into, b" is not a WebMV database"]));
        return 2;
    }
    let mut prep = match prepare(from, &source, dict_path.as_deref(), merge_nfc, json) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let merged = prep.merged;
    let opt = key_file.as_ref().map(|k| Path::new(OsStr::from_bytes(k)).to_path_buf());
    let master_key = match master::resolve(opt.as_deref(), &paths.base, false).or_else(|first| master::resolve(opt.as_deref(), &dir.join("system"), false).map_err(|_| first)) {
        Ok((k, _)) => k,
        Err(u) => {
            term::err(&cat(&[b"cannot read master key file ", u.path.as_os_str().as_bytes(), b": ", u.reason.as_bytes()]));
            return 2;
        }
    };
    let db = match Database::open(&paths.base, &master_key) {
        Ok(d) => d,
        Err(e) => {
            term::err(&cat(&[&into, b" cannot be opened: ", e.to_string().as_bytes()]));
            return 2;
        }
    };
    let name = name.unwrap_or_else(|| file_name_of(&source));
    let name_s = String::from_utf8_lossy(&name).into_owned();
    let files = match catalog::filerec::list(db.store().as_ref()) {
        Ok(r) => r,
        Err(e) => {
            term::err(&cat(&[&into, b" is damaged: ", e.to_string().as_bytes()]));
            return 2;
        }
    };
    if files.iter().any(|(row, _)| row.name.as_bytes() == name.as_slice()) {
        term::err(&cat(&[&into, b" already has a file named ", &name]));
        return 2;
    }
    // The next keyspace, as the catalog takes it: above every file's.
    let file_ks = files.iter().map(|(row, _)| row.ks).filter(|k| *k < 0x8000_0000).max().unwrap_or(ks::FIRST_USER - 1).max(ks::FIRST_USER - 1) + 1;
    if file_ks > catalog::state::MAX_FILE_KS {
        term::err(&cat(&[&into, b" has used every file number: a file number is never given twice"]));
        return 2;
    }
    // The dictionary decides how the data is converted (scaled integers, day numbers).
    let label = dict_path.as_ref().map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
    let mut plan = prep.dict.as_ref().map(|d| dict::plan(&name_s, &prep.imp, d, &label));
    if let Some(p) = &mut plan {
        prep.imp.records = std::mem::take(&mut p.records);
    }
    let imp = &prep.imp;
    if let Err(e) = write_file(&db, &name, imp, file_ks) {
        term::err(&cat(&[b"cannot write ", &into, b": ", e.to_string().as_bytes()]));
        return 2;
    }
    let outcome = plan.as_ref().map(|p| report::apply(db.catalog(), &name_s, p, true));
    drop(db);
    print_notes(imp, json);
    let skipped = imp.skips.len();
    let status = i32::from(skipped > 0 || merged > 0);
    match (&plan, &outcome) {
        (Some(p), Some(o)) => {
            let ctx = report::Context { file: &name_s, dict_label: &label, database: &String::from_utf8_lossy(&into), dry_run: false, read: imp.read, written: imp.records.len(), skipped, merged, merge_lines: &prep.merge_lines };
            print_report(p, o, &ctx, json, status == 1).max(status)
        }
        _ => {
            term::out(format!("read {}, written {}, skipped {}{}", imp.read, imp.records.len(), skipped, merged_note(merged)).as_bytes());
            status
        }
    }
}

/// True when `source` is a WebMV database: its data file, or the name of one without `.wmv`
/// (and no SD hashed file there).  A data file under the old name (`.tfmd`) is one too.
fn is_database(source: &Path) -> bool {
    let p = Paths::from_arg(source);
    let bytes = source.as_os_str().as_bytes();
    let named_data_file = (bytes.ends_with(b".wmv") || bytes.ends_with(db::OLD_DATA_EXT.as_bytes())) && source.is_file();
    named_data_file || ((p.data.is_file() || p.old_data().is_file()) && !source.is_dir())
}
