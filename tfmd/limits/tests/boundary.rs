// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The limits that are checked by a function of a crate (no server needed): a value AT the limit is accepted and
//! one PAST it is refused, with the number of the limits registry.  The limits of the API are tested at the
//! boundary in `server/tests/limits.rs`, the table's in `server/tests/table.rs`, BASIC's nesting in
//! `basic-vm/tests/limits.rs`.  A limit whose boundary would take a second writer, 15 minutes or a gigabyte
//! is held to the constant the code uses (`the_constants_are_the_ones_the_code_enforces`).

use limits::*;

fn num(id: &str) -> u64 {
    find(id).unwrap_or_else(|| panic!("{} is not in the registry", id)).number().unwrap_or_else(|| panic!("{} has no number", id))
}

#[test]
fn ids_and_names_at_and_past_the_limit() {
    assert!(catalog::idrule::check(&"x".repeat(RECORD_ID_BYTES)).is_ok());
    let past = catalog::idrule::check(&"x".repeat(RECORD_ID_BYTES + 1)).unwrap_err();
    assert!(past.contains("4096"), "{}", past);
    assert_eq!(num("record.id_bytes"), RECORD_ID_BYTES as u64);
    // file, field, reverse and group names
    assert_eq!(catalog::model::name_problem(&"a".repeat(NAME_BYTES)), None);
    assert!(catalog::model::name_problem(&"a".repeat(NAME_BYTES + 1)).unwrap().contains("128"));
    assert_eq!(num("name.catalog_bytes"), NAME_BYTES as u64);
    // saved lists
    assert!(query::saved::valid_name(&"l".repeat(LIST_NAME_CHARS)).is_ok());
    assert!(query::saved::valid_name(&"l".repeat(LIST_NAME_CHARS + 1)).is_err());
}

#[test]
fn account_names_and_passwords() {
    assert!(settings::valid_name(&"a".repeat(ACCOUNT_NAME_CHARS)));
    assert!(!settings::valid_name(&"a".repeat(ACCOUNT_NAME_CHARS + 1)));
    assert!(auth::valid_name(&"a".repeat(ACCOUNT_NAME_CHARS)));
    assert!(!auth::valid_name(&"a".repeat(ACCOUNT_NAME_CHARS + 1)));
    let pw = |n: usize| "p".repeat(n);
    // the least length is the setting `password_min_length` (12 as delivered), read when a password is checked
    let dir = std::env::temp_dir().join(format!("wmv-limits-pw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sys = auth::System::create(&dir, &crypto::SecretKey::generate(), auth::Config { moderate_hash: false, ..auth::Config::default() }).unwrap();
    assert_eq!(PASSWORD_MIN_CHARS as u64, num("name.password_min"));
    assert!(sys.check_password("ann", &pw(PASSWORD_MIN_CHARS)).is_ok());
    assert!(sys.check_password("ann", &pw(PASSWORD_MIN_CHARS - 1)).unwrap_err().contains("at least 12"));
    assert!(sys.check_password("ann", &pw(PASSWORD_MAX_BYTES)).is_ok());
    assert!(sys.check_password("ann", &pw(PASSWORD_MAX_BYTES + 1)).unwrap_err().contains("at most 256"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn printers_and_queues() {
    assert!(settings::valid_queue(&"q".repeat(QUEUE_NAME_CHARS)));
    assert!(!settings::valid_queue(&"q".repeat(QUEUE_NAME_CHARS + 1)));
    assert!(settings::valid_printer_name(&"n".repeat(PRINTER_NAME_CHARS)));
    assert!(!settings::valid_printer_name(&"n".repeat(PRINTER_NAME_CHARS + 1)));
    let def = settings::find("report_printers").unwrap();
    let list = |n: usize| format!("[{}]", (0..n).map(|i| format!("{{\"queue\":\"q{}\",\"name\":\"printer {}\"}}", i, i)).collect::<Vec<_>>().join(","));
    assert!(def.parse(&list(PRINTERS)).is_ok(), "{} printers are accepted", PRINTERS);
    let past = def.parse(&list(PRINTERS + 1)).unwrap_err();
    assert!(past.contains("at most 32"), "{}", past);
}

#[test]
fn numbers_dates_and_times() {
    use catalog::value::{datetime_from_iso, parse_date, time_from_iso, FieldType, Num};
    // significant digits and places
    assert!(Num::parse(&"1".repeat(NUMBER_DIGITS)).is_some());
    assert!(Num::parse(&"1".repeat(NUMBER_DIGITS + 1)).is_none());
    assert!(Num::parse(&format!("0.{}", "1".repeat(NUMBER_PLACES))).is_some());
    assert!(Num::parse(&format!("0.{}", "1".repeat(NUMBER_PLACES + 1))).is_none());
    assert!(text::Decimal::parse(&"9".repeat(NUMBER_DIGITS)).is_ok());
    assert!(text::Decimal::parse(&"9".repeat(NUMBER_DIGITS + 1)).is_err());
    assert!(text::Decimal::parse(&format!("0.{}", "1".repeat(NUMBER_PLACES))).is_ok());
    assert!(text::Decimal::parse(&format!("0.{}", "1".repeat(NUMBER_PLACES + 1))).is_err());
    // the integer range: 38 digits, no point
    assert!(FieldType::Integer.key(&"9".repeat(NUMBER_DIGITS), false).is_some());
    assert!(FieldType::Integer.key(&"9".repeat(NUMBER_DIGITS + 1), false).is_none());
    assert!(FieldType::Integer.key("1.5", false).is_none());
    // dates: four digits of year, real days only
    assert!(parse_date("00000101").is_some());
    assert!(parse_date("99991231").is_some());
    assert!(parse_date("100000101").is_none(), "a fifth digit of year is not a date");
    assert!(parse_date("99991232").is_none());
    assert_eq!((YEAR_MIN, YEAR_MAX), (0, 9999));
    // times: hundredths, two fraction digits
    assert_eq!(time_from_iso("12:00:00.12").as_deref(), Some("12000012"));
    assert_eq!(time_from_iso("12:00:00.123"), None);
    assert!(datetime_from_iso("2026-11-24T12:00:00.12Z").is_some());
    assert!(datetime_from_iso("2026-11-24T12:00:00.123Z").is_none());
    assert_eq!(TIME_FRACTION_DIGITS, 2);
}

#[test]
fn json_nesting_at_and_past_the_limit() {
    let nested = |d: usize| format!("{}1{}", "[".repeat(d), "]".repeat(d));
    assert!(text::json::parse(&nested(JSON_DEPTH)).is_ok(), "{} levels parse", JSON_DEPTH);
    assert!(text::json::parse(&nested(JSON_DEPTH + 1)).is_err(), "one more is refused");
}

#[test]
fn query_nesting_at_and_past_the_limit() {
    assert_eq!(query::parse::MAX_DEPTH, QUERY_DEPTH);
    assert_eq!(num("query.depth"), QUERY_DEPTH as u64);
    let sentence = |n: usize| format!("LIST ORDERS WHERE {}STATUS = \"OPEN\"", "NOT ".repeat(n));
    assert!(query::parse::parse(&sentence(QUERY_DEPTH)).is_ok(), "{} levels parse", QUERY_DEPTH);
    let past = query::parse::parse(&sentence(QUERY_DEPTH + 1)).unwrap_err();
    assert_eq!(past.code, "query.too_deep");
    assert!(past.message.contains("128"), "{}", past.message);
    // far past it: refused the same way, and this thread (a small stack) is still here
    assert_eq!(query::parse::parse(&sentence(100_000)).unwrap_err().code, "query.too_deep");
}

#[test]
fn basic_nesting_at_and_past_the_limit() {
    assert_eq!(basic_syntax::MAX_DEPTH, BASIC_DEPTH);
    assert_eq!(num("program.depth"), BASIC_DEPTH as u64);
    // a program nested to the limit needs more room than a test thread has in a debug build (a server's workers have 32 MiB)
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let nested = |n: usize| format!("x = {}1{}\nend\n", "(".repeat(n), ")".repeat(n));
            let too_deep = |src: &str| basic_syntax::parse(src).errors.iter().any(|e| e.code == basic_syntax::TOO_DEEP);
            assert!(!too_deep(&nested(BASIC_DEPTH)), "{} levels parse", BASIC_DEPTH);
            assert!(too_deep(&nested(BASIC_DEPTH + 1)));
            assert!(too_deep(&nested(100_000)));
            let blocks = |n: usize| format!("{}x = 1\n{}end\n", "if 1 then\n".repeat(n), "end\n".repeat(n));
            assert!(!too_deep(&blocks(BASIC_DEPTH)));
            assert!(too_deep(&blocks(BASIC_DEPTH + 1)));
        })
        .unwrap()
        .join()
        .expect("nesting at and past the limit");
}

#[test]
fn matches_pattern_at_and_past_the_limit() {
    assert_eq!(text::matches::MAX_ELEMENTS, MATCHES_ELEMENTS);
    assert_eq!(num("matches.elements"), MATCHES_ELEMENTS as u64);
    let pattern = |n: usize| "1A".repeat(n);
    let value = |n: usize| "a".repeat(n);
    assert_eq!(text::matches::matches(&value(MATCHES_ELEMENTS), &pattern(MATCHES_ELEMENTS)), Ok(true), "{} elements are accepted", MATCHES_ELEMENTS);
    assert_eq!(text::matches::matches(&value(MATCHES_ELEMENTS + 1), &pattern(MATCHES_ELEMENTS + 1)), Err(text::Error::PatternTooLong(MATCHES_ELEMENTS)));
    assert_eq!(text::matches::matchfield("a", &pattern(MATCHES_ELEMENTS + 1), 1), Err(text::Error::PatternTooLong(MATCHES_ELEMENTS)));
    // each alternative has its own count: two of 1,000 are accepted
    let two = format!("{}{}{}", pattern(MATCHES_ELEMENTS), text::VM as char, pattern(MATCHES_ELEMENTS));
    assert_eq!(text::matches::matches("b", &two), Ok(false));
}

#[test]
fn formula_nesting_at_and_past_the_limit() {
    assert_eq!(report::expr::MAX_DEPTH, FORMULA_DEPTH);
    assert_eq!(num("report.formula_depth"), FORMULA_DEPTH as u64);
    let nested = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    assert!(report::expr::parse(&nested(FORMULA_DEPTH)).is_ok(), "{} levels parse", FORMULA_DEPTH);
    let past = report::expr::parse(&nested(FORMULA_DEPTH + 1)).unwrap_err();
    assert!(past.contains("too deep") && past.contains("128"), "{}", past);
    for what in [nested(100_000), format!("{}1", "-".repeat(100_000)), format!("1{}", " + 1".repeat(100_000)), format!("{}1{}", "abs(".repeat(100_000), ")".repeat(100_000))] {
        assert!(report::expr::parse(&what).unwrap_err().contains("too deep"));
    }
    // a chain counts a level for each operator: 128 links parse, 129 do not
    assert!(report::expr::parse(&format!("1{}", " + 1".repeat(FORMULA_DEPTH))).is_ok());
    assert!(report::expr::parse(&format!("1{}", " + 1".repeat(FORMULA_DEPTH + 1))).is_err());
}

#[test]
fn mail_limits_at_and_past_the_limit() {
    use mail::{Address, MailError, Message};
    let at = |local: &str, domain: &str| Address::parse(&format!("{}@{}", local, domain));
    assert!(at(&"l".repeat(MAIL_LOCAL_BYTES), "example.org").is_ok());
    assert!(at(&"l".repeat(MAIL_LOCAL_BYTES + 1), "example.org").is_err());
    assert!(at("a", &format!("{}.org", "x".repeat(MAIL_LABEL_BYTES))).is_ok());
    assert!(at("a", &format!("{}.org", "x".repeat(MAIL_LABEL_BYTES + 1))).is_err());
    // a domain of exactly 253 bytes: three labels of 63, one of 61, three dots
    let label = "x".repeat(MAIL_LABEL_BYTES);
    let d253 = format!("{0}.{0}.{0}.{1}", label, "x".repeat(MAIL_DOMAIN_BYTES - 3 * MAIL_LABEL_BYTES - 3));
    assert_eq!(d253.len(), MAIL_DOMAIN_BYTES);
    assert!(at("a", &d253).is_ok());
    assert!(at("a", &format!("{}x", d253)).is_err());
    assert!(Address::new(Some(&"n".repeat(MAIL_DISPLAY_NAME_CHARS)), "a@example.org").is_ok());
    assert!(Address::new(Some(&"n".repeat(MAIL_DISPLAY_NAME_CHARS + 1)), "a@example.org").is_err());
    let from = Address::parse("sender@example.org").unwrap();
    assert!(Message::new(from.clone(), &"s".repeat(MAIL_SUBJECT_CHARS), "text").to(from.clone()).build(1 << 20).is_ok());
    assert!(Message::new(from.clone(), &"s".repeat(MAIL_SUBJECT_CHARS + 1), "text").to(from.clone()).build(1 << 20).is_err());
    let many = |n: usize| {
        let mut m = Message::new(from.clone(), "s", "text");
        for i in 0..n {
            m = m.to(Address::parse(&format!("u{}@example.org", i)).unwrap());
        }
        m
    };
    assert!(many(MAIL_RECIPIENTS).build(1 << 20).is_ok());
    assert!(matches!(many(MAIL_RECIPIENTS + 1).build(1 << 20), Err(MailError::TooManyRecipients { limit }) if limit == MAIL_RECIPIENTS));
}

#[test]
fn the_engine_is_what_the_registry_says() {
    let e = store::engine_limits().expect("the engine's limits");
    assert_eq!(e.max_value_bytes, ENGINE_VALUE_BYTES, "SQLITE_MAX_LENGTH of the linked libsqlcipher");
    assert_eq!(e.page_bytes, ENGINE_PAGE_BYTES, "the page size of a new database");
    assert_eq!(e.max_pages, ENGINE_MAX_PAGES, "SQLITE_MAX_PAGE_COUNT of the linked libsqlcipher");
    assert_eq!(DATABASE_BYTES, e.page_bytes * e.max_pages, "the database size is the page size times the page count");
    assert_eq!(num("storage.database_bytes"), DATABASE_BYTES);
    // a record is held below what the engine holds in one value
    assert!(BODY_BYTES < ENGINE_VALUE_BYTES);
}

#[test]
fn the_keyspace_numbering_holds_together() {
    use catalog::state::{index_ks, MAX_FIELD_ID, MAX_FILE_KS};
    assert_eq!(store::ks::FIRST_USER, FIXED_KEYSPACES + 1);
    assert!(store::ks::ALL.iter().all(|i| i.ks <= FIXED_KEYSPACES));
    assert_eq!(MAX_FILE_KS, MAX_FILE_NUMBER);
    assert_eq!(MAX_FIELD_ID, limits::MAX_FIELD_ID);
    assert_eq!(FILES_PER_DATABASE, (MAX_FILE_KS - store::ks::FIRST_USER + 1) as u64);
    assert_eq!(num("files.per_database"), 32_728);
    // the index keyspace of the last field of the last file is its own: no two files or fields share one, and none is a file's
    let last = index_ks(MAX_FILE_KS, MAX_FIELD_ID);
    assert_ne!(last, index_ks(MAX_FILE_KS - 1, MAX_FIELD_ID));
    assert_ne!(last, index_ks(MAX_FILE_KS, MAX_FIELD_ID - 1));
    assert!(last >= 0x8000_0000 && index_ks(store::ks::FIRST_USER, 1) >= 0x8000_0000);
    // one past the 15-bit file number would run into another file's index: that is why the number is the limit
    assert_eq!(index_ks(MAX_FILE_KS + 1, 1), index_ks(0, 1));
    assert_eq!(MAX_FIELD_POSITION, 9999);
}

#[test]
fn every_limit_that_is_a_setting_is_its_settings_range() {
    use settings::{Ty, Value};
    let mut seen = 0;
    for l in ALL {
        let Source::Setting { name, min, max } = l.source else { continue };
        seen += 1;
        let d = settings::find(name).unwrap_or_else(|| panic!("{}: the setting {} is not in the settings registry", l.id, name));
        match d.ty {
            Ty::Seconds { min: lo, max: hi } | Ty::Count { min: lo, max: hi } | Ty::Bytes { min: lo, max: hi } => {
                // the row's value is the delivered one, and its range the setting's
                assert_eq!(Some(d.default_value()), l.number().map(Value::Num), "{}: the delivered value of {}", l.id, name);
                assert_eq!((lo, hi), (min, max), "{}: the range of {}", l.id, name);
                assert!(d.parse(&lo.to_string()).is_ok(), "{}: the least value of {} is accepted", l.id, name);
                assert!(d.parse(&hi.to_string()).is_ok(), "{}: the greatest value of {} is accepted", l.id, name);
                assert!(d.parse(&(hi + 1).to_string()).is_err(), "{}: one past the greatest value of {} is refused", l.id, name);
                if lo > 0 {
                    assert!(d.parse(&(lo - 1).to_string()).is_err(), "{}: one below the least value of {} is refused", l.id, name);
                }
            }
            Ty::Text { max: chars, .. } => {
                assert_eq!((min, max), (0, chars as u64), "{}: the length of {}", l.id, name);
                let past = d.parse(&"x".repeat(chars + 1)).unwrap_err();
                assert!(past.contains(&format!("{}", chars)), "{}: {}", l.id, past);
            }
            other => panic!("{}: the setting {} is of a type that is not a limit ({:?})", l.id, name, other),
        }
        assert!(l.changeable() && l.setting() == Some(name));
    }
    assert!(seen >= 17,"{} limits come from a setting", seen);
    // and every number-type setting of the registry that bounds something is in the limits table
    for d in settings::ALL {
        if matches!(d.ty, Ty::Seconds { .. } | Ty::Count { .. } | Ty::Bytes { .. }) {
            assert!(ALL.iter().any(|l| l.setting() == Some(d.name)), "the setting {} bounds something but is not in the limits registry", d.name);
        }
    }
}

#[test]
fn the_defaults_in_force_are_the_registry() {
    let c = api::Config::default();
    // the session times are the settings' (profiles P1, R8): `Api::new` starts the registry from the delivered values
    let delivered = |n: &str| settings::find(n).expect("registry").default_value().as_u64().expect("a number");
    assert_eq!((delivered("session_idle_seconds"), delivered("session_absolute_seconds")), (num("person.session_idle"), num("person.session_absolute")));
    assert_eq!(c.signin_per_min as u64, num("rate.signin"));
    assert_eq!(c.api_per_min as u64, num("rate.api"));
    assert_eq!(c.addr_per_min, ADDRESS_PER_MIN);
    assert_eq!(c.mcp_per_min as u64, num("rate.mcp"));
    assert_eq!(c.basic_check_per_min as u64, num("rate.basic_check"));
    assert_eq!(c.lock_wait_max_ms, num("lock.wait_seconds") * 1000);
    assert_eq!(c.lock_wait_default_ms, LOCK_WAIT_DEFAULT_MS);
    assert_eq!(c.max_record as u64, num("record.bytes"));
    assert_eq!(c.run_time_ms, num("run.seconds") * 1000);
    assert_eq!(c.run_output_bytes as u64, num("run.output"));

    let h = http::Limits::default();
    assert_eq!(h.max_header as u64, num("http.head_bytes"));
    assert_eq!(h.max_body as u64, num("http.body"));
    assert_eq!(h.header_timeout.as_secs(), num("http.timeouts"));
    assert_eq!((h.body_timeout.as_secs(), h.idle_timeout.as_secs(), h.write_timeout.as_secs()), (HTTP_BODY_SECS, HTTP_IDLE_SECS, HTTP_WRITE_SECS));
    // (N12, 1 Dec 2026: the queue is four for each worker - it was the constant 256 - so it is the registry's auto row, not a number of it)
    assert_eq!(h.queue, h.workers * HTTP_QUEUE_PER_WORKER);
    assert!(matches!(find("http.queue").map(|l| l.source), Some(Source::Auto { setting: "http_wait_queue", .. })));
    assert_eq!(num("run.light_memory"), LIGHT_RUN_BYTES as u64);
    assert_eq!(num("run.wait_seconds"), RUN_WAIT_SECS);
    assert_eq!(h.max_streams as u64, num("http.streams"));

    let v = basic_vm::Limits::default();
    assert_eq!(v.time.map(|t| t.as_secs()), Some(num("run.seconds")));
    assert_eq!(v.memory as u64, num("run.memory"));
    assert_eq!(v.output as u64, num("run.output"));
    assert_eq!(v.call_depth as u64, num("run.call_depth"));
    assert_eq!(v.gosub_depth as u64, num("run.gosub_depth"));

    // the lock-out is the settings' (read live): the build holds no second number, and the delivered values are the rows'
    // (DF-19 S3: a normal build has no `lockout_ms` field; "Default is None" is pinned by auth's own unit test df19_d)
    let d = |n: &str| settings::find(n).unwrap().default_value();
    assert_eq!(d("lockout_failures"), settings::Value::Num(num("person.lockout")));
    assert_eq!(d("lockout_seconds"), settings::Value::Num(num("person.lockout_seconds")));
    assert_eq!(d("password_min_length"), settings::Value::Num(num("name.password_min")));
}

#[test]
fn the_constants_are_the_ones_the_code_enforces() {
    // the numbers each crate enforces, taken from the crate itself
    assert_eq!(programs::MAX_SOURCE as u64, num("program.source_bytes"));
    assert_eq!(programs::MAX_PROGRAMS as u64, num("program.per_deployment"));
    assert_eq!(programs::jobs::KEEP_RUNS as u64, num("job.runs_kept"));
    assert_eq!(programs::jobs::MAX_RETRIES as u64, num("job.retries"));
    assert_eq!(programs::deploy::DEFAULT_KEEP as u64, num("program.deployments_kept"));
    assert_eq!(auth::model::TOKEN_MAX_DAYS, num("person.token_days"));
    assert_eq!(auth::model::SERVICE_TOKEN_MAX_DAYS, SERVICE_TOKEN_DAYS);
    assert_eq!(auth::ai::STANDING_MAX_CHARS as u64, num("ai.standing_chars"));
    assert_eq!(report::ipp::MAX_JOB as u64, num("report.print_job"));
    assert_eq!(report::printers::MAX_PRINTERS as u64, num("report.printers"));
    assert_eq!(report::run::RunOpts::default().max_rows as u64, num("report.records"));
    assert_eq!(report::chart::MAX_POINTS as u64, num("chart.points"));
    assert_eq!(mail::message::MAX_RECIPIENTS as u64, num("mail.recipients"));
    assert_eq!(settings::PRINTERS_MAX as u64, num("report.printers"));
    assert_eq!(text::MAX_STRING_BYTES as u64, num("string.bytes"));
    assert_eq!(text::decimal::MAX_SCALE as u64, num("number.places"));
    assert_eq!(text::decimal::SETTLE_PLACES as u64, num("number.settle_places"));
    assert_eq!(text::decimal::DISPLAY_PRECISION as u64, num("number.display_places"));
    assert_eq!(store::DEFAULT_SNAPSHOT_LIMIT.as_secs(), num("storage.snapshot_seconds"));
    assert_eq!(journal::archive::MAX_FRAME_BYTES, num("storage.archive_frame_bytes"));
    assert_eq!(catalog::state::MAX_FILE_KS, MAX_FILE_NUMBER);
    assert_eq!(catalog::idrule::MAX_ID_BYTES as u64, num("record.id_bytes"));
    let q = query::eval::Limits::default();
    assert_eq!(q.max_seconds, num("query.seconds"));
    assert_eq!(q.max_scanned, num("query.scanned"));
    assert_eq!(q.max_cells as u64, num("query.cells"));
    assert_eq!(q.probe_cap as u64, num("query.probe"));
    // (2b, 2 Dec 2026: the held cells are the server's one cap, the setting `query_held_cells`, `auto` - the row is no number of its own; the
    // engine's own budget, used without a server, is the top of the auto range)
    let held = query::run::Engine::new().results.caps();
    assert_eq!((held.0 as u64, held.1.as_secs()), (HELD_RESULT_CELLS as u64, num("query.held_seconds")));
    assert!(matches!(find("query.held_cells").map(|l| l.source), Some(Source::Auto { setting: "query_held_cells", .. })));
    // DF-29: the select lists' lifetime, count, share and class bound are the registry's
    assert_eq!(query::run::Engine::new().lists.ttl_secs(), num("query.list_seconds"));
    assert_eq!(LISTS_PER_OWNER as u64, num("query.lists_per_owner"));
    let b = query::HeldBudget::new(80_000);
    assert_eq!((b.list_share(), b.list_class()), (80_000 / LIST_SHARE_DIVISOR, 80_000 / LIST_CLASS_DIVISOR));
    assert_eq!((LIST_SHARE_DIVISOR, LIST_CLASS_DIVISOR), (8, 2));
    assert!(matches!(find("query.list_share").map(|l| l.source), Some(Source::Auto { setting: "query_held_cells", .. })));
    assert!(matches!(find("query.list_class").map(|l| l.source), Some(Source::Auto { setting: "query_held_cells", .. })));
    assert!(find("query.held_cells").is_some_and(|l| l.bounds.contains("and saved select lists")));
    assert!(find("table.held_total").is_none(),"the cell cap replaces the total of held tables");
    assert_eq!(q.large_records as u64, num("query.large_records"));
    assert_eq!(num("http.body_counted_from"), BODY_COUNTED_FROM);
    assert_eq!(num("http.body_wait_seconds"), BODY_WAIT_SECS);
    assert_eq!(http::BodyAllowance::unlimited().wait().as_secs(), BODY_WAIT_SECS);
    assert!(matches!(find("http.body_allowance").map(|l| l.source), Some(Source::Auto { setting: "http_body_allowance", .. })));
    // the sizes that are held to each other
    assert!(ARCHIVE_FRAME_BYTES > BODY_BYTES, "a commit of a few records fits one archive frame");
    assert!(TOKENS_PER_PERSON > 0 && SESSIONS_PER_PERSON > 0);
}

#[test]
fn a_key_file_with_1024_kept_slots_opens_and_one_with_1025_does_not() {
    use db::keyfile::{KeyFile, Slot};
    assert_eq!(KEY_KEPT_SLOTS, 1024);
    assert_eq!(num("key.kept_slots"), KEY_KEPT_SLOTS);
    let master = crypto::SecretKey::generate();
    let mut kf = KeyFile::create("main", &master, &"ab".repeat(16), false);
    let slot = |g: u32| Slot { gen: g, key: crypto::SecretKey::generate() };
    kf.field_root.kept = (1..=KEY_KEPT_SLOTS as u32).map(slot).collect();
    assert!(KeyFile::decode(&kf.encode(&master), &master).is_ok(), "1024 kept slots are a key file");
    kf.field_root.kept.push(slot(1025));
    assert!(KeyFile::decode(&kf.encode(&master), &master).is_err(), "1025 are damaged");
}

#[test]
fn the_recovery_key_line_at_and_past_the_limit() {
    use oslayer::secret::{read_secret_from, Secret};
    assert_eq!(RECOVERY_KEY_INPUT_BYTES, 256);
    assert_eq!(num("backup.recovery_key_input"), RECOVERY_KEY_INPUT_BYTES);
    let max = RECOVERY_KEY_INPUT_BYTES as usize;
    // the command reads into one fixed buffer of the limit plus one byte: 256 bytes are a line, 257 are refused
    let at = vec![b'A'; max];
    let mut buf = vec![0u8; max + 1];
    assert_eq!(read_secret_from(&mut std::io::Cursor::new([&at[..], b"\n"].concat()), &mut buf, max), Secret::Line(max));
    let past = vec![b'A'; max + 1];
    let mut buf = vec![0u8; max + 1];
    assert_eq!(read_secret_from(&mut std::io::Cursor::new([&past[..], b"\n"].concat()), &mut buf, max), Secret::TooLong);
}

#[test]
fn the_backup_audit_window_at_and_past_the_limit() {
    use auth::{Config, Note, System};
    use journal::audit::{Action, Entry, Outcome};
    assert_eq!(BACKUP_AUDIT_WINDOW, 5000);
    assert_eq!(num("backup.audit_window"), BACKUP_AUDIT_WINDOW);
    let w = BACKUP_AUDIT_WINDOW;
    let filler = |n: u64| -> Vec<Entry> {
        (0..n)
            .map(|i| Entry { time_ms: 1, session: 0, actor: "t".into(), client: "local".into(), database: "system".into(), file: 0, record_id: format!("filler{}", i).into_bytes(), fields: vec![], action: Action::KeyEvent, outcome: Outcome::Success, before: None, after: None })
            .collect()
    };
    // a backup failure of `alpha`, then a drill of `beta`, then `after` other entries: the window is the newest 5,000, so with
    // 4,998 after them both are read, with 4,999 only the drill is, with 5,000 neither
    for (after, failure_seen, drill_seen) in [(w - 2, true, true), (w - 1, false, true), (w, false, false)] {
        let dir = std::path::PathBuf::from(format!("/tmp/tfmd-win-{}-{}", std::process::id(), after));
        let _ = std::fs::remove_dir_all(&dir);
        let sys = System::create(&dir, &crypto::SecretKey::generate(), Config { moderate_hash: false, ..Config::default() }).unwrap();
        let note = |code: &str, db: &str| Note::new(code, "x").s("db", db);
        sys.audit_note("t", "local", Action::KeyEvent, Outcome::Failed, "alpha", &note("backup.failed", "alpha").s("reason", "no space")).unwrap();
        sys.audit_note("t", "local", Action::KeyEvent, Outcome::Success, "beta", &note("backup.drill_ok", "beta").s("stamp", "20251125-030000").n("position", 3).n("records", 2)).unwrap();
        sys.database().journals().audit.append(&filler(after)).unwrap();
        assert_eq!(sys.last_failure_of("alpha").is_some(), failure_seen, "{} entries after the failure", after + 1);
        assert_eq!(sys.last_drill_of("beta").is_some(), drill_seen, "{} entries after the drill", after);
        drop(sys);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
