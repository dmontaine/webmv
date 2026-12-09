// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! wmv (WebMV): one binary, many subcommands. Each subcommand is a library crate exposing
//! `run(args) -> exit status`; a new one is a new row in `SUBCOMMANDS`.

use std::os::unix::ffi::OsStringExt;

/// A subcommand: its name, a one-line description and its entry point.
struct Subcommand {
    name: &'static str,
    about: &'static str,
    run: fn(&[Vec<u8>]) -> i32,
}

const SUBCOMMANDS: &[Subcommand] = &[
    Subcommand {
        name: "conv",
        about: "import an SD hashed file into a database",
        run: conv::run,
    },
    Subcommand {
        name: "serve",
        about: "serve the HTTP / JSON API",
        run: server::admin::run_serve,
    },
    Subcommand {
        name: "user",
        about: "add and manage users and their grants",
        run: server::admin::run_user,
    },
    Subcommand {
        name: "role",
        about: "named roles of rights: list, show, add, change, remove (for the whole system or one database)",
        run: server::rolecli::run_role,
    },
    Subcommand {
        name: "token",
        about: "create, list and revoke API tokens",
        run: server::admin::run_token,
    },
    Subcommand {
        name: "oauth",
        about: "signing in for apps: turn it on or off, register the apps that may sign people in (off as delivered)",
        run: server::oauthcli::run_oauth,
    },
    Subcommand {
        name: "settings",
        about: "the settings: show, set, reset; export and apply them as a settings/1 file",
        run: server::admin::run_settings,
    },
    Subcommand {
        name: "profile",
        about: "the security profile (learning or standard): show it, set it",
        run: server::profilecli::run_profile,
    },
    Subcommand {
        name: "capacity",
        about: "what the machine is, what WebMV works out from it, and how many people can work at once (--explain, --format json); `capacity measure` measures it",
        run: server::admin::run_capacity,
    },
    Subcommand {
        name: "backup",
        about: "backups: now, list, verify, prune, schedule, status, security, kit (verified, nightly at 03:30 as delivered)",
        run: server::backupcli::run_backup,
    },
    Subcommand {
        name: "key",
        about: "the master key: status, rotate [--new-kit], restore it from the recovery key (restore --recovery-key-stdin)",
        run: server::kitcli::run_key,
    },
    Subcommand {
        name: "limits",
        about: "the limits of the system: records, fields, names, queries, programs ... what each is and what happens at it (--format json)",
        run: server::admin::run_limits,
    },
    Subcommand {
        name: "locales",
        about: "the locales WebMV formats in (from Unicode CLDR): tag, name, currency (--format json); the system's is the setting formats.locale",
        run: server::admin::run_locales,
    },
    Subcommand {
        name: "mcp",
        about: "the MCP tools for an AI agent over stdio (--stdio; token in WMV_TOKEN; talks to the running server)",
        run: mcpcli::run,
    },
    Subcommand {
        name: "db",
        about: "create a database",
        run: server::admin::run_db,
    },
    Subcommand {
        name: "dump",
        about: "print the records of a database",
        run: dump::run,
    },
    Subcommand {
        name: "audit",
        about: "verify a database's audit chain and transaction archive",
        run: querycli::run_audit,
    },
    Subcommand {
        name: "query",
        about: "run a query sentence or tree against a database (run), or rewrite old sentences in the new words (convert)",
        run: querycli::run_query,
    },
    Subcommand {
        name: "catalog",
        about: "describe files and fields, relationships, indexes; check data (check --health: the data health of the groups)",
        run: catalog,
    },
    Subcommand {
        name: "basic",
        about: "BASIC: run | check | lint | fmt | convert | test | describe | explain",
        run: basic,
    },
    Subcommand {
        name: "project",
        about: "a project directory: check it, deploy it as a candidate version (--promote makes it live), pull the live files back",
        run: server::progcli::run_project,
    },
    Subcommand {
        name: "deployment",
        about: "make a kept deployment version the live one (rollback is promoting an older one)",
        run: server::progcli::run_deployment,
    },
    Subcommand {
        name: "schema",
        about: "write the JSON Schemas of the project files (query, form, app) to a directory",
        run: server::progcli::run_schema,
    },
    Subcommand {
        name: "trust",
        about: "trust a program's definer rights or os access by its source digest",
        run: server::progcli::run_trust,
    },
    Subcommand {
        name: "job",
        about: "jobs: schedule, run, list, cancel (programs run in the server)",
        run: server::progcli::run_job,
    },
    Subcommand {
        name: "report",
        about: "reports: run a deployed report (or a file's default report) --as html, text, csv or pdf, or print it on a printer",
        run: server::progcli::run_report,
    },
    Subcommand {
        name: "os-helper",
        about: "the confined helper process of a program run (started by the server)",
        run: server::progcli::run_os_helper,
    },
    Subcommand {
        name: "install",
        about: "install WebMV as a service behind Caddy (run once, as root)",
        run: install::run_install,
    },
    Subcommand {
        name: "uninstall",
        about: "remove the service; keeps the data unless --purge",
        run: install::run_uninstall,
    },
];

/// The subcommands that go to the running server when there is one.
const PROXIED: &[&str] = &["user", "role", "token", "oauth", "db", "backup", "settings", "profile", "capacity", "dump", "audit", "query", "catalog", "project", "deployment", "trust", "job"];

/// Commands of the old grammar, each refused (exit 2) naming the new form.
const RETIRED: &[(&str, &str)] = &[
    ("lists", "query run ... (a kept list is a held result: POST /api/v1/dbs/DB/results/ID/save)"),
    ("test", "basic test PATH..."),
    ("deploy", "project deploy DIR --db DB [--promote]"),
    ("promote", "deployment promote VERSION --db DB"),
    ("check", "project check DIR [--db DB]"),
    ("pull", "project pull DIR --db DB"),
    ("approve", "trust NAME --db DB --digest DIGEST"),
    ("restore", "backup restore DB (--to TIME | --before N | --latest | --backup STAMP) [--as NAME], then backup swap DB RESTORE_ID"),
];

/// `wmv catalog ...`; `catalog check --health` is the data health (it reads the system settings, which the query tools do not know).
fn catalog(args: &[Vec<u8>]) -> i32 {
    if args.first().map(|a| a.as_slice()) == Some(b"check".as_slice()) && args.iter().any(|a| a.as_slice() == b"--health") {
        return server::progcli::run_catalog_health(args);
    }
    if args.first().map(|a| a.as_slice()) == Some(b"same-key".as_slice()) {
        return server::progcli::run_catalog_same_key(args);
    }
    querycli::run_catalog(args)
}

/// `wmv basic run ...` runs a program; `check`, `lint`, `fmt`, `describe` and `explain` are
/// the BASIC tools (also installed as `wmv-basic`).
fn basic(args: &[Vec<u8>]) -> i32 {
    if args.is_empty() || (args.len() == 1 && (args[0] == b"--help" || args[0] == b"help")) {
        let to_err = args.is_empty();
        let text = "Usage: wmv basic <command> [arguments]\n\
                    \x20 run FILE [--project DIR] [--db NAME] [--arg VALUE]... [--format json|text]   run a program\n\
                    \x20 check PATH...      compile and check programs (structured diagnostics with --format json)\n\
                    \x20 lint PATH...       style and safety findings (--fix applies the mechanical ones)\n\
                    \x20 fmt PATH...        format programs\n\
                    \x20 convert PATH...    rewrite old forms to the current language, the literal query sentences of `execute` included (--write changes the files; without it the edits are only shown)\n\
                    \x20 test PATH...       run TEST programs (frozen clock, fixtures, stubs)\n\
                    \x20 describe           the language reference (statements, functions, codes)\n\
                    \x20 explain CODE       explain one diagnostic code\n\
                    Tests are `wmv basic test [--project DIR] [--format json|text] PATH...` (TEST programs with a frozen clock, fixtures and stubs).";
        if to_err {
            eprintln!("{}", text);
            return 2;
        }
        println!("{}", text);
        return 0;
    }
    // `wmv basic SUBCOMMAND --help` (or `-h`) is the subcommand's usage line, never read as a file or a code
    if args.len() >= 2 && matches!(args[1].as_slice(), b"--help" | b"-h") {
        let line = match args[0].as_slice() {
            b"run" => Some("usage: wmv basic run FILE [--project DIR] [--db NAME] [--data-dir DIR] [--key-file FILE] [--arg VALUE]... [--format json|text]"),
            b"check" => Some("usage: wmv basic check [--format json|text] [--project DIR] [--catalog FILE] PATH..."),
            b"lint" => Some("usage: wmv basic lint [--format json|text] [--fix] [--project DIR] [--catalog FILE] PATH...\n       wmv basic lint --counts DIR [--all] [--project DIR]"),
            b"fmt" => Some("usage: wmv basic fmt [--check | --write] FILE..."),
            b"convert" => Some("usage: wmv basic convert [--write] [--format json|text] [--all] [--project DIR] [--catalog FILE] PATH..."),
            b"test" => Some("usage: wmv basic test [--project DIR] [--format json|text] PATH..."),
            b"describe" => Some("usage: wmv basic describe [--format json]"),
            b"explain" => Some("usage: wmv basic explain CODE"),
            _ => None,
        };
        if let Some(line) = line {
            println!("{}", line);
            return 0;
        }
    }
    match args.first().map(|a| a.as_slice()) {
        Some(b"convert") => {
            let a: Vec<String> = args.iter().map(|x| String::from_utf8_lossy(x).into_owned()).collect();
            basic_vm::harness::run_convert_cmd(&a)
        }
        Some(b"test") => basic_vm::harness::run_test_cmd(&args[1..]),
        Some(b"check") | Some(b"lint") | Some(b"fmt") | Some(b"describe") | Some(b"explain") => {
            let a: Vec<String> = args.iter().map(|x| String::from_utf8_lossy(x).into_owned()).collect();
            basic_check::cli::run("wmv basic", &a)
        }
        _ => {
            // L5: a program run from the command line formats in the system's `formats.locale`, as the server's programs do
            server::progcli::apply_system_locale_for(args);
            basic_vm::harness::run_basic_cmd(args)
        }
    }
}

/// `wmv install ... --restore DIR`: with `--data-dir` and no DOMAIN or `--local` it is the development form (no root, nothing of the
/// machine changes); with DOMAIN or `--local` it is the real install adopting the typed recovery key; neither is exit 2.
fn install_restore(s: &Subcommand, rest: &[Vec<u8>]) -> i32 {
    let has = |name: &[u8]| rest.iter().any(|a| a.as_slice() == name);
    if has(b"--root") {
        eprintln!("wmv install: a rehearsal (--root) never reads a recovery key: leave out --restore, or run it for real");
        return 2;
    }
    // a word that is no option and no option's value is the DOMAIN
    let valued = ["--restore", "--data-dir", "--key-file", "--format", "--user", "--socket", "--root", "--kit-file"];
    let mut domain = false;
    let mut skip = false;
    for a in rest {
        if skip {
            skip = false;
        } else if valued.iter().any(|v| v.as_bytes() == a.as_slice()) {
            skip = true;
        } else if !a.starts_with(b"-") {
            domain = true;
        }
    }
    let real = domain || has(b"--local");
    if real {
        (s.run)(rest)
    } else if has(b"--data-dir") {
        server::kitcli::run_install_restore(rest)
    } else {
        eprintln!("wmv install: --restore needs a DOMAIN or --local (the real install, as root), or --data-dir D and --key-file F (the development form)");
        2
    }
}

fn usage() -> i32 {
    println!("Usage:");
    println!("  wmv <subcommand> {{arguments}}");
    println!("  wmv --version        print the version (also -V, version)");
    println!();
    println!("A database belongs to the one server process that has it open: while wmv serve runs, user, token, db, settings, dump, audit, query, lists, catalog, deploy, promote, check, trust and job go to it");
    println!("through its administration socket (as root or the wmv user, e.g. `sudo wmv user list`); the others that open a database are refused (use the API).");
    println!();
    println!("Subcommands:");
    for s in SUBCOMMANDS {
        println!("  {:<8} {}", s.name, s.about);
    }
    1
}

fn main() {
    // DF-28 B1: bound glibc's malloc arenas BEFORE any thread but this one is started (glibc fixes its arena limit once more than 8 arenas
    // exist and then ignores the call, and never removes arenas already made).  It reads only `MALLOC_ARENA_MAX` and `GLIBC_TUNABLES`
    // (a plain number the operator set stands) and starts nothing; the outcome is recorded in `oslayer::malloc` for `wmv serve`'s log line.
    oslayer::malloc::bound_arenas(limits::MALLOC_ARENAS);
    let mut args: Vec<Vec<u8>> = std::env::args_os().skip(1).map(|a| a.into_vec()).collect();
    // `wmv --version` (also `-V`, `version`): one line, nothing opened; with any extra argument it is a usage error
    if matches!(args.first().map(|a| a.as_slice()), Some(b"--version") | Some(b"-V") | Some(b"version")) {
        if args.len() == 1 {
            println!("wmv {}", env!("CARGO_PKG_VERSION"));
            if server::TEST_HOOKS {
                println!("TEST BUILD: test hooks compiled in - not for use");
            }
            std::process::exit(0);
        }
        usage();
        std::process::exit(2);
    }
    // the kit level `open` IS open backups (names table 130'): `settings set backup_kit_proof open` asks what `backup security open` asks
    if args.len() >= 4 && args[0] == b"settings" && args[1] == b"set" && args[2] == b"backup_kit_proof" && args[3] == b"open" {
        let mut v: Vec<Vec<u8>> = vec![b"backup".to_vec(), b"security".to_vec(), b"open".to_vec()];
        v.extend(args.drain(4..));
        args = v;
    }
    // Every process can evaluate computed fields: a write to a file with a stored one needs it.
    basic_vm::computed::install_default();
    server::admin::install_master_resolver();
    basic_check::convert::set_sentence_hook(|s| query::convert::convert(s).map(|c| c.sentence).map_err(|e| e.message));
    // The administration subcommands are what a running server carries out for root and the wmv
    // user (see `server::local`); `serve` itself holds the table.
    let table: Vec<(&str, server::local::CommandFn)> = SUBCOMMANDS.iter().filter(|s| PROXIED.contains(&s.name)).map(|s| (s.name, s.run)).collect();
    server::local::register_commands(&table);
    let code = match args.split_first() {
        Some((first, rest)) => match SUBCOMMANDS.iter().find(|s| s.name.as_bytes() == first.as_slice()) {
            // the recovery kit runs in THIS process, always: the key is never handed to the running server
            Some(s) if s.name == "backup" && rest.first().map(|a| a.as_slice()) == Some(b"kit".as_slice()) => server::kitcli::run_kit(&rest[1..]),
            // a kit given to a restore is read in THIS process, never handed to a running server
            Some(s) if s.name == "backup" && rest.first().map(|a| a.as_slice()) == Some(b"restore".as_slice()) && rest.iter().any(|a| a.as_slice() == b"--recovery-key-stdin" || a.as_slice() == b"--kit-file") => server::kitcli::run_restore_with_kit(rest),
            // `backup offsite init` touches the machine (a marker file, installed a unit drop-in): it runs in THIS process, always
            Some(s) if s.name == "backup" && rest.first().map(|a| a.as_slice()) == Some(b"offsite".as_slice()) && rest.get(1).map(|a| a.as_slice()) == Some(b"init".as_slice()) && !rest.iter().any(|a| a.as_slice() == b"--help") => server::offsitecli::run_init(rest),
            // `install --restore`: the development form (a data directory and a key file) or the real install
            Some(s) if s.name == "install" && rest.iter().any(|a| a.as_slice() == b"--restore") => install_restore(s, rest),
            // `backup security open` is asked for at the terminal first, here, whoever carries it out
            Some(s) if s.name == "backup" => match server::backupcli::gate_open(rest) {
                Ok(args) => server::local::run_or_send(s.name, s.run, &args),
                Err(code) => code,
            },
            // `profile set` asks the server what a looser profile loosens, and the name is typed, here, before it goes anywhere
            Some(s) if s.name == "profile" => server::profilecli::run_client(rest),
            // Through the running server when there is one, directly on the files when not.
            Some(s) if PROXIED.contains(&s.name) => server::local::run_or_send(s.name, s.run, rest),
            Some(s) => (s.run)(rest),
            None => match RETIRED.iter().find(|(old, _)| old.as_bytes() == first.as_slice()) {
                Some((old, new)) => {
                    eprintln!("wmv: `wmv {}` is retired: it is `wmv {}`", old, new);
                    2
                }
                None => {
                    usage();
                    2
                }
            },
        },
        None => {
            usage();
            2
        }
    };
    // every command that opens the data folder audits the renames it made (`NAME.tfmd` -> `NAME.wmv`) in the system trail, once
    // (it never changes the command's own exit status: a rename that cannot be audited yet stays recorded in the folder)
    let code = match server::admin::audit_unrecorded_renames() {
        0 => code,
        c => code.max(c),
    };
    // section 13 item 12: what root made in an installed data directory belongs to the service's user
    if args.first().is_some_and(|c| c.as_slice() != b"serve") {
        server::admin::give_data_dir_to_its_owner(&server::admin::data_dir_of_args(&args));
    }
    std::process::exit(code);
}
