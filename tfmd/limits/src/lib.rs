// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The limits registry: ONE table in code that says what every limit of WebMV is - its name, what it
//! bounds, its value and unit, where the number comes from (a constant of WebMV, a setting of the
//! administrator, or the storage engine), whether an administrator can change it, and what happens
//! at the limit (the problem code and its message, or the refusal).
//!
//! Where code enforces a limit it takes the number from the constants below (`limits::RECORD_ID_BYTES`),
//! never from a number of its own.  The page `docs/limits.md`, `wmv limits` and
//! `GET /api/v1/system/limits` are all made from `ALL`, so they cannot disagree with the code; a test
//! holds the page to `docs_body()`, one test per limit holds the number to the code that enforces it
//! (`proof`), and the tests of the settings registry hold a setting-sourced row to its setting.
//!
//! This crate has no dependency, so every other crate may use it (the text and storage layers too).

// ---- the numbers ------------------------------------------------------------------------------------------

/// The storage engine (SQLite as built into the system's SQLCipher): the largest value (a blob), `SQLITE_MAX_LENGTH`.
pub const ENGINE_VALUE_BYTES: u64 = 1_000_000_000;
/// The engine's page size as WebMV's databases are made with it.
pub const ENGINE_PAGE_BYTES: u64 = 4096;
/// The engine's page count limit, `SQLITE_MAX_PAGE_COUNT`.
pub const ENGINE_MAX_PAGES: u64 = 4_294_967_294;
/// The size of one database file at the engine's limits: page size times page count.
pub const DATABASE_BYTES: u64 = ENGINE_PAGE_BYTES * ENGINE_MAX_PAGES;
/// How long a read snapshot may be used before it is refused.
pub const SNAPSHOT_SECS: u64 = 300;
/// How long a connection waits for the database file's lock before it fails.
pub const BUSY_WAIT_SECS: u64 = 30;
/// The most bytes one commit (everything of one transaction) may take in one frame of the transaction archive.
pub const ARCHIVE_FRAME_BYTES: u64 = 1 << 30;

/// The keyspaces 1 to this number are fixed (one kind of record each); files start after them.
pub const FIXED_KEYSPACES: u32 = 39;
/// The number of the first file (and so of the first keyspace a file may have).
pub const FIRST_FILE_NUMBER: u32 = FIXED_KEYSPACES + 1;
/// The greatest file number: an index's keyspace holds it in 15 bits.  A number is never given twice.
pub const MAX_FILE_NUMBER: u32 = 0x7FFF;
/// Files one database may ever have had (a dropped file's number is not given again).
pub const FILES_PER_DATABASE: u64 = (MAX_FILE_NUMBER - FIRST_FILE_NUMBER + 1) as u64;
/// The greatest field id: an index's keyspace holds it in 16 bits.  An id is never given twice.
pub const MAX_FIELD_ID: u32 = 0xFFFF;
/// The greatest position of a defined field (positions are 1 to this number and are never given twice).
pub const MAX_FIELD_POSITION: u32 = 9999;
/// The longest name of a file, a field, a reverse name or a group, in bytes.
pub const NAME_BYTES: usize = 128;
/// The longest expression of a computed field, in bytes.
pub const EXPRESSION_BYTES: usize = 4096;
/// What one formula (a computed field) may do for one record: the steps its run takes (every statement and every loop turn), and the
/// refs one path of it follows (`customer.region.manager.name` is three).
pub const FORMULA_STEPS: u64 = 1_000_000;
pub const FORMULA_REF_HOPS: usize = 4;
/// The longest record id, in bytes.
pub const RECORD_ID_BYTES: usize = 4096;
/// The longest saved-list name, in characters.
pub const LIST_NAME_CHARS: usize = 128;
/// The longest name of a user, a database or an AI provider, in characters.
pub const ACCOUNT_NAME_CHARS: usize = 64;
/// The delivered shortest password, in characters (the setting `password_min_length`, 8 to 64 over every profile; standard's bound is 12).
pub const PASSWORD_MIN_CHARS: usize = 12;
/// The longest password, in bytes.
pub const PASSWORD_MAX_BYTES: usize = 256;

/// The delivered size limit of a request body and so of a record (the setting `http_max_body`).
pub const BODY_BYTES: u64 = 64 * 1024 * 1024;
/// A request body larger than this is counted against the body allowance (row 118); a smaller one never is.
pub const BODY_COUNTED_FROM: u64 = 1 << 20;
/// How long a counted body waits for room in the allowance before the server answers busy (row 120).
pub const BODY_WAIT_SECS: u64 = 10;
/// The fewest bytes the body allowance works out to at `auto` (row 112).
pub const BODY_ALLOWANCE_MIN: u64 = 64 << 20;
/// The most records one page of the record list holds, and the page delivered.
pub const RECORD_PAGE_MAX: usize = 1000;
pub const RECORD_PAGE_DEFAULT: usize = 100;
/// The most operations of one transaction (one `POST .../transactions` or batch).
pub const TRANSACTION_OPS: usize = 1000;
/// The most locks one session may hold.
pub const LOCKS_PER_SESSION: usize = 1000;
/// How long a lock request waits when it does not say, and the longest it may wait (milliseconds).
pub const LOCK_WAIT_DEFAULT_MS: u64 = 5_000;
pub const LOCK_WAIT_MAX_MS: u64 = 10_000;

/// The longest life of a person's token and of a service user's token, in days.
pub const TOKEN_DAYS: u64 = 365;
pub const SERVICE_TOKEN_DAYS: u64 = 730;
/// The most tokens one person may hold at once.  NEW: there was no limit.
pub const TOKENS_PER_PERSON: usize = 100;
/// The most signed-in sessions one person may have at once.  NEW: there was no limit.
pub const SESSIONS_PER_PERSON: usize = 200;
/// The delivered failed sign-ins in a row that lock a person out, and for how long; the same for entering admin mode
/// (the settings `lockout_failures`, 3 to 5, and `lockout_seconds`, 60 to 86400 over every profile; standard's bound is 900).
pub const LOCKOUT_FAILURES: u32 = 5;
pub const LOCKOUT_SECS: u64 = 900;
/// Requests per minute: sign-in attempts per address, requests per signed-in person or token, requests per address,
/// MCP requests per token, program checks per person.
pub const SIGNIN_PER_MIN: u32 = 30;
pub const API_PER_MIN: u32 = 6000;
pub const ADDRESS_PER_MIN: u32 = 12_000;
pub const MCP_PER_MIN: u32 = 600;
pub const BASIC_CHECK_PER_MIN: u32 = 240;

// the delivered values of the settings that are limits (the settings registry names them as its defaults)
/// Signing in for apps (OAuth): the delivered values of its settings.
pub const OAUTH_ACCESS_SECS: u64 = 3600;
pub const OAUTH_REFRESH_IDLE_SECS: u64 = 7 * 86_400;
pub const OAUTH_AUTHORIZATION_MAX_SECS: u64 = 30 * 86_400;
pub const OAUTH_RECENT_SIGNIN_SECS: u64 = 3600;
pub const OAUTH_DEVICE_CODE_SECS: u64 = 600;
pub const OAUTH_DEVICE_PENDING_MAX: u64 = 1000;
pub const ELEVATE_WINDOW_SECS: u64 = 900;
pub const SESSION_IDLE_SECS: u64 = 900;
pub const SESSION_ABSOLUTE_SECS: u64 = 43_200;
pub const DEPLOYMENTS_KEEP: u64 = 10;
pub const BULK_UNDO_DAYS: u64 = 7;
/// Days of backups kept (with at least `BACKUP_KEEP_MIN` verified ones).
pub const BACKUP_KEEP_DAYS: u64 = 14;
/// The fewest verified backups kept of each database.
pub const BACKUP_KEEP_MIN: u64 = 3;
/// How many of the newest entries of the system audit `backup status` and a restore read to find a database's newest backup
/// failure, the expiry or replacement of a restore, and its newest restore drill.
pub const BACKUP_AUDIT_WINDOW: u64 = 5000;
/// The longest line read as a recovery key (a typed or piped key is 25 characters, 37 on paper; a pasted whole kit is not one line).
pub const RECOVERY_KEY_INPUT_BYTES: u64 = 256;
/// The longest passphrase read for a sealed kit file (bytes of UTF-8; a fixed buffer of one byte more).
pub const KIT_PASSPHRASE_INPUT_BYTES: u64 = 256;
/// The largest sealed kit file read whole (a kit is about 1 KB; the cap stops a hostile file being read whole).
pub const KIT_FILE_INPUT_BYTES: u64 = 8192;
/// The shortest passphrase a sealed kit file is MADE under, in characters (Unicode scalar values of the NFC form).
pub const KIT_PASSPHRASE_MIN_CHARS: u64 = 15;
/// The most slots one slot list of a key file keeps for reading (the older database keys and field roots; a decoder refuses more as damaged).
pub const KEY_KEPT_SLOTS: u64 = 1024;
/// How many of the newest changes the change feed keeps (a database setting, `changes_keep`).
pub const CHANGES_KEEP: u64 = 1_000_000;
/// The catalog's data health (W6a): the levels at which a group inside a record is called large, and the size of the look.
pub const GROUP_NOTICE_ROWS: u64 = 500;
pub const GROUP_NOTICE_BYTES: u64 = 256 * 1024;
pub const GROUP_WARNING_ROWS: u64 = 5000;
pub const GROUP_WARNING_BYTES: u64 = 1024 * 1024;
/// A group's bytes as a percent of the record limit at which it is called serious.
pub const GROUP_SERIOUS_SHARE: u64 = 25;
/// Records read (a larger file is sampled evenly) and the days of the journal read to find a group that only grows.
pub const HEALTH_SAMPLE: u64 = 10_000;
pub const HEALTH_WINDOW_DAYS: u64 = 30;
/// The most files one same-key set joins (the system setting `same_key_members`).
pub const SAME_KEY_MEMBERS: u64 = 16;
pub const BULK_MAX_RECORDS: u64 = 100_000;
pub const TABLE_COUNT_CAP: u64 = 100_000;
pub const TABLE_MIN_COUNT: u64 = 5;
pub const AI_TOKENS_PER_DAY: u64 = 100_000;
pub const AI_REQUEST_BYTES: u64 = 64 * 1024;
pub const AI_REPLY_BYTES: u64 = 64 * 1024;
pub const AI_TIMEOUT_SECS: u64 = 30;
pub const AI_ANSWER_TOKENS: u64 = 1024;
pub const AI_CHECK_ROUNDS: u64 = 3;

/// A query that runs longer than this many seconds, examines more records, or would build more cells is stopped.
pub const QUERY_SECONDS: u64 = 120;
pub const QUERY_SCANNED: u64 = 200_000_000;
pub const QUERY_CELLS: usize = 20_000_000;
/// How many ids an index probe reads before the planner takes the next best way.
pub const QUERY_PROBE: usize = 5_000;
/// The most cells held query results and held tables may hold together at `auto` (self-configuration 2b names row 113), and how long a held
/// result lives.  The server-wide cap is the setting `query_held_cells`; this is the top of its `auto` range.
pub const HELD_RESULT_CELLS: usize = 20_000_000;
/// The fewest cells `query_held_cells` works out to at `auto`.
pub const HELD_CELLS_AUTO_MIN: u64 = 1_000_000;
/// The bytes a held cell stands for: the cell cap is the share of memory divided by this (row 138).
pub const HELD_CELL_BYTES: u64 = 64;
pub const HELD_RESULT_SECS: u64 = 900;
/// The held query results one owner keeps in one database (DF-28): a 7th lets go of the owner's own, one already read to its end first, else
/// the least recently used.  A constant of WebMV, no setting.
pub const HELD_RESULTS_PER_OWNER: usize = 6;
/// The saved select lists one owner keeps in memory in one database (DF-29): a 21st name lets go of the owner's own least recently used.
/// A constant of WebMV, no setting.
pub const LISTS_PER_OWNER: usize = 20;
/// One person's select lists, together over the whole server, hold at most the held cells divided by this (DF-29).
pub const LIST_SHARE_DIVISOR: u64 = 8;
/// All select lists together hold at most the held cells divided by this, so held results and tables always keep the rest (DF-29).
pub const LIST_CLASS_DIVISOR: u64 = 2;
/// How long an in-memory select list lives, in seconds (24 hours).
pub const LIST_LIFETIME_SECS: u64 = 86_400;
/// The malloc arenas a `wmv` process may make (DF-28): glibc keeps up to 8 x the cores by default, and the server's memory then grows with the
/// machine's core count.  A constant of WebMV, no setting; an operator's valid `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES` wins.
pub const MALLOC_ARENAS: usize = 8;
/// The rules of the two derived settings of 2b, as `wmv capacity --explain` and the limits table say them.
pub const BODY_ALLOWANCE_FORMULA: &str = "max(residents_share_bytes / 2, 64 MiB), where residents_share_bytes = a quarter of (memory_bytes - baseline_bytes), less 128 MiB when the machine's memory (not a limit) is what binds";
pub const HELD_CELLS_FORMULA: &str = "(residents_share_bytes - residents_share_bytes / 2) / cell_bytes, from 1,000,000 to 20,000,000, where cell_bytes = 64 and residents_share_bytes is as for http_body_allowance";
/// A scan of a file of more than this many records takes a heavy slot (row 133).
pub const QUERY_LARGE_RECORDS: usize = 100_000;
/// The rows of a page of a query result: the most, and the page delivered; the widest column (characters).
pub const QUERY_PAGE_MAX: usize = 1000;
pub const QUERY_PAGE_DEFAULT: usize = 1000;
pub const QUERY_WIDTH_MAX: usize = 1000;
/// How deeply a JSON document may nest.
pub const JSON_DEPTH: usize = 128;
/// How deeply a query sentence or tree may nest (brackets, NOT, any / every / no), counted on the way down.
pub const QUERY_DEPTH: usize = 128;
/// How deeply a report's formula may nest.
pub const FORMULA_DEPTH: usize = 128;
/// How deeply BASIC source may nest (expressions, blocks, every recursive construct of the parser, formatter and checker).
pub const BASIC_DEPTH: usize = 256;
/// The most rows of one bulk change given as rows; how long a bulk plan lives.
pub const BULK_ROWS_PER_REQUEST: usize = 1000;
pub const BULK_PLAN_SECS: u64 = 900;

/// The tables of an application.
pub const TABLE_PAGE_MAX: usize = 1000;
pub const TABLE_PAGE_DEFAULT: usize = 50;
pub const TABLE_SORT_KEYS: usize = 4;
pub const TABLE_FILTERS: usize = 24;
pub const TABLE_IN_VALUES: usize = 200;
pub const TABLE_IDS_PER_FETCH: usize = 1000;
pub const TABLE_TOTALS: usize = 8;
pub const TABLE_GROUPS: usize = 1000;
pub const DISTINCT_PAGE_MAX: usize = 1000;
pub const TABLE_VIEWS: usize = 50;
pub const TABLE_VIEW_BYTES: usize = 16 * 1024;
pub const HELD_PER_SESSION: usize = 6;
pub const HELD_TABLE_SECS: u64 = 900;

/// Programs and deployments.
pub const PROGRAM_SOURCE_BYTES: usize = 1 << 20;
pub const PROGRAMS_PER_DEPLOYMENT: usize = 5000;
pub const PROJECT_FILES_PER_DEPLOYMENT: usize = 5000;
pub const BASIC_CHECK_BYTES: usize = 1 << 20;
/// What one BASIC run may use: seconds, bytes of values, bytes of output, nested CALLs, nested GOSUBs.
pub const RUN_SECONDS: u64 = 30;
pub const RUN_MEMORY_BYTES: usize = 256 << 20;
pub const RUN_OUTPUT_BYTES: usize = 16 << 20;
pub const CALL_DEPTH: usize = 1000;
pub const GOSUB_DEPTH: usize = 256;
/// The longest string a BASIC program or the text layer builds, in bytes.
pub const STRING_BYTES: usize = 64 * 1024 * 1024;
/// The values a BASIC run inside an ordinary request may hold: a form handler not marked heavy, a computed field not marked heavy, a CALL from
/// either - `light_run_bytes`, the same on every machine (selfconfig names row 61).  Past it the run stops with `sys.limit.memory`.
pub const LIGHT_RUN_BYTES: usize = 32 << 20;
/// The same, for the evaluation of one computed field (the light allowance).
pub const COMPUTED_MEMORY_BYTES: usize = LIGHT_RUN_BYTES;
/// The longest a heavy request waits for a slot, then `503 server.busy` (a job waits as long as it takes).
pub const RUN_WAIT_SECS: u64 = 60;
pub const COMPUTED_OUTPUT_BYTES: usize = 64 << 10;
pub const COMPUTED_CALL_DEPTH: usize = 100;
pub const COMPUTED_GOSUB_DEPTH: usize = 64;
/// A job: the time one run may take, the retries of a failed run, the runs kept.
pub const JOB_SECONDS: u64 = 300;
pub const JOB_RETRIES: u32 = 10;
pub const JOB_RUNS_KEPT: usize = 100;
/// The operating-system helper of a program that has been trusted for `os`.
pub const OS_FILE_BYTES: u64 = 64 << 20;
pub const OS_LINE_BYTES: usize = 16 << 20;
pub const OS_HANDLES: usize = 256;
/// A regular expression: the size of its compiled program and how deeply it nests.
pub const REGEX_PROGRAM: usize = 200_000;
pub const REGEX_DEPTH: usize = 200;
/// A MATCHES pattern (each of its alternatives) and a LIKE pattern: the most elements.
pub const MATCHES_ELEMENTS: usize = 1000;

/// Numbers: significant digits, decimal places, the places beyond which a result is settled, the places a computed
/// number is shown with, the digits of a time's fraction (hundredths).
pub const NUMBER_DIGITS: usize = 38;
pub const NUMBER_PLACES: usize = 28;
pub const SETTLE_PLACES: usize = 20;
pub const DISPLAY_PLACES: usize = 6;
pub const TIME_FRACTION_DIGITS: usize = 2;
/// The stored form of a date holds four digits of year: the years 0000 to 9999.
pub const YEAR_MIN: u32 = 0;
pub const YEAR_MAX: u32 = 9999;

/// Reports and printing.
pub const REPORT_RECORDS: usize = 200_000;
/// Points (rows times columns) one chart draws; a bigger chart is refused, never thinned.
pub const CHART_POINTS: usize = 5000;
pub const PRINTERS: usize = 32;
pub const PRINTER_NAME_CHARS: usize = 64;
pub const QUEUE_NAME_CHARS: usize = 127;
pub const PRINTERS_TEXT_CHARS: usize = 8192;
pub const PRINT_JOB_BYTES: usize = 64 * 1024 * 1024;

/// Mail.
pub const MAIL_RECIPIENTS: usize = 100;
pub const MAIL_SUBJECT_CHARS: usize = 500;
pub const MAIL_DISPLAY_NAME_CHARS: usize = 200;
pub const MAIL_LOCAL_BYTES: usize = 64;
pub const MAIL_DOMAIN_BYTES: usize = 253;
pub const MAIL_LABEL_BYTES: usize = 63;

/// The AI helper and the agents.
pub const STANDING_TEXT_CHARS: usize = 4000;
pub const AI_QUESTION_BYTES: usize = 8000;
pub const AI_MATERIAL_BYTES: usize = 16_000;
pub const AI_SOURCE_BYTES: usize = 32_000;
pub const AI_PROVIDER_TEXT_CHARS: usize = 600;
pub const APPROVALS_PENDING: usize = 100;
pub const APPROVAL_BATCH: usize = 100;
pub const APPROVAL_RESULT_BYTES: usize = 64 * 1024;
pub const APPROVAL_SECS: u64 = 900;
pub const APPROVAL_KEEP_DAYS: u64 = 7;
pub const MCP_BODY_BYTES: usize = 1 << 20;
pub const MCP_RESULT_BYTES: usize = 512 * 1024;

/// The HTTP server.
pub const HTTP_HEAD_BYTES: usize = 32 * 1024;
pub const HTTP_REQUEST_LINE_BYTES: usize = 8192;
pub const HTTP_HEADERS: usize = 100;
pub const HTTP_HEADER_SECS: u64 = 10;
pub const HTTP_BODY_SECS: u64 = 60;
pub const HTTP_IDLE_SECS: u64 = 10;
pub const HTTP_WRITE_SECS: u64 = 10;
/// Connections that may wait for a worker: this many for each worker (selfconfig names N12; it was a constant 256).
pub const HTTP_QUEUE_PER_WORKER: usize = 4;
pub const HTTP_STREAMS: usize = 256;

// ---- the table ---------------------------------------------------------------------------------------------

/// The areas of the page, in the order it shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    Storage,
    Files,
    Records,
    Names,
    Numbers,
    Queries,
    Tables,
    Bulk,
    Programs,
    Reports,
    Mail,
    Ai,
    People,
    Server,
}

impl Area {
    pub const ALL: [Area; 14] = [Area::Storage, Area::Files, Area::Records, Area::Names, Area::Numbers, Area::Queries, Area::Tables, Area::Bulk, Area::Programs, Area::Reports, Area::Mail, Area::Ai, Area::People, Area::Server];

    pub fn word(self) -> &'static str {
        match self {
            Area::Storage => "storage",
            Area::Files => "files",
            Area::Records => "records",
            Area::Names => "names",
            Area::Numbers => "numbers",
            Area::Queries => "queries",
            Area::Tables => "tables",
            Area::Bulk => "bulk",
            Area::Programs => "programs",
            Area::Reports => "reports",
            Area::Mail => "mail",
            Area::Ai => "ai",
            Area::People => "people",
            Area::Server => "server",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Area::Storage => "The database file",
            Area::Files => "Files, fields and the catalog",
            Area::Records => "Records, ids and transactions",
            Area::Names => "Names",
            Area::Numbers => "Numbers, dates and strings",
            Area::Queries => "Queries and saved lists",
            Area::Tables => "Application tables",
            Area::Bulk => "Bulk changes",
            Area::Programs => "BASIC programs, deployments and jobs",
            Area::Reports => "Reports and printing",
            Area::Mail => "Mail",
            Area::Ai => "The AI helper and agents",
            Area::People => "People, sign-in, sessions and tokens",
            Area::Server => "The HTTP server",
        }
    }

    /// What the limits of the area mean in practice: one sentence for the page.
    pub fn practice(self) -> &'static str {
        match self {
            Area::Storage => "One database is one encrypted file; at the sizes below the engine, not WebMV, is the limit, and a database of that size is a matter of disk space and backup time long before it is a matter of these numbers.",
            Area::Files => "A database holds some thirty-two thousand files over its whole life (a dropped file's number is not used again), and a file may have 9,999 numbered field positions: far more than any business file needs; a file that wants more has outgrown being one file.",
            Area::Records => "A record of 900 MB is refused (the delivered limit is 64 MiB): split a large document into several records, one per page or section, and keep the big ones out of the database.",
            Area::Names => "Names are short on purpose: a person reads them in a heading, a menu or a command.",
            Area::Numbers => "Numbers are exact decimals of 38 digits, so money and quantities never round; dates are the years 0000 to 9999, and a time is exact to the hundredth of a second.",
            Area::Queries => "A query that would examine two hundred million records, run two minutes or build twenty million cells is stopped with an error that says which, rather than answered with a shortened result.",
            Area::Tables => "A table on screen shows a page at a time; the limits are what keeps one person's table from taking the server's memory.",
            Area::Bulk => "One bulk change selects at most 100,000 records as delivered; a larger change is made in several passes, or the administrator raises the setting.",
            Area::Programs => "A program is a source file of at most 1 MiB, and a run is held to 30 seconds, 256 MiB and 16 MiB of output unless the caller asks for less; a runaway program stops with an error and nothing half-done is kept.",
            Area::Reports => "A report covers at most 200,000 records; narrow the query, or break the work into several reports.",
            Area::Mail => "Mail is for notices, not bulk: at most 100 recipients a message.",
            Area::Ai => "The helper is bounded in tokens, request size and time, so one person cannot run up the provider's bill or tie up the server.",
            Area::People => "A person has a limited number of live sessions and tokens, and wrong passwords lock the person out after five tries as delivered (the setting `lockout_failures`, 3 to 5) for 15 minutes as delivered (the setting `lockout_seconds`, 15 minutes to 24 hours under standard; the profile's bound applies).",
            Area::Server => "The server refuses an oversized request before it reads it, and a flood from one address or one person is answered with 429 and a Retry-After.",
        }
    }
}

/// A limit's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    /// A number, in the limit's unit.
    Num(u64),
    /// A range or a form that is not one number.
    Text(&'static str),
    /// No limit of WebMV's own: what bounds it in the end (memory, the size of a record, the disk).
    Unbounded(&'static str),
}

/// Where a limit's number comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A constant of WebMV (a number in the build; the place says where it is enforced).
    Constant(&'static str),
    /// A setting an administrator can change; the value of the row is the delivered one.
    Setting { name: &'static str, min: u64, max: u64 },
    /// The storage engine (SQLite as built into the system's SQLCipher); the build's own value is read and compared by a test.
    Engine(&'static str),
    /// Worked out from other limits.
    Derived(&'static str),
    /// Worked out from the machine by a formula (shown by `wmv capacity --explain`), delivered as `auto` and pinnable with the setting; the
    /// value of the row is the effective one, which only a running server knows (selfconfig names row 68).
    Auto { setting: &'static str, formula: &'static str, min: u64, max: u64 },
}

/// How the limit is shown to be what the code enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// A test with a value AT the limit (accepted) and one PAST it (refused with the named code).
    Boundary(&'static str),
    /// A test of the check function with the constant (a boundary test would take too long or too much memory).
    CheckFn(&'static str),
    /// A test that reads the engine's own value from the linked library and holds it to the row.
    Engine(&'static str),
    /// Nothing is enforced here (a bound that is only memory or disk, or a measure that is not refused).
    NotEnforced,
}

/// One limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub id: &'static str,
    pub area: Area,
    pub name: &'static str,
    pub bounds: &'static str,
    pub value: Value,
    pub unit: &'static str,
    pub source: Source,
    pub at_limit: &'static str,
    /// Anything else a reader needs (why a check is not a boundary test, what a request may lower).
    pub note: &'static str,
    pub proof: Proof,
}

impl Limit {
    pub fn changeable(&self) -> bool {
        matches!(self.source, Source::Setting { .. } | Source::Auto { .. })
    }

    /// The setting that changes it.
    pub fn setting(&self) -> Option<&'static str> {
        match self.source {
            Source::Setting { name, .. } => Some(name),
            Source::Auto { setting, .. } => Some(setting),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<u64> {
        match self.value {
            Value::Num(n) => Some(n),
            _ => None,
        }
    }
}

const fn row(id: &'static str, area: Area, name: &'static str, bounds: &'static str, value: Value, unit: &'static str, source: Source, at_limit: &'static str, proof: Proof) -> Limit {
    Limit { id, area, name, bounds, value, unit, source, at_limit, note: "", proof }
}

const fn k(place: &'static str) -> Source {
    Source::Constant(place)
}

const fn setting(name: &'static str, min: u64, max: u64) -> Source {
    Source::Setting { name, min, max }
}

const fn auto(setting: &'static str, formula: &'static str, min: u64, max: u64) -> Source {
    Source::Auto { setting, formula, min, max }
}

const fn n(v: u64) -> Value {
    Value::Num(v)
}

const fn mem(what: &'static str) -> Value {
    Value::Unbounded(what)
}

use Area::*;
use Proof::*;

/// Every limit, in the order the page shows them (by area).
pub const ALL: &[Limit] = &[
    // ---- storage ----
    Limit { note: "", ..row("storage.value_bytes", Storage, "Largest stored value", "One stored value (a record, a setting, a program's source): the engine's SQLITE_MAX_LENGTH", n(ENGINE_VALUE_BYTES), "bytes", Source::Engine("SQLITE_MAX_LENGTH as built into libsqlcipher"), "the write fails with an engine error (`server.internal`, \"string or blob too big\"); the record limit below is lower, so a record meets that one first", Engine("the_engine_is_what_the_registry_says")) },
    Limit { note: "The page size is fixed when the database is made.", ..row("storage.page_bytes", Storage, "Page size", "The engine's page size", n(ENGINE_PAGE_BYTES), "bytes", Source::Engine("the page size SQLCipher gives a new database"), "not a refusal: it sets the unit of the database size.", Engine("the_engine_is_what_the_registry_says")) },
    row("storage.max_pages", Storage, "Pages in a database", "The engine's SQLITE_MAX_PAGE_COUNT", n(ENGINE_MAX_PAGES), "pages", Source::Engine("SQLITE_MAX_PAGE_COUNT as built into libsqlcipher"), "a write fails with `storage is full` (`server.internal`); nothing of that write is kept", Engine("the_engine_is_what_the_registry_says")),
    row("storage.database_bytes", Storage, "Database size", "One database file: page size times page count (about 16 TiB)", n(DATABASE_BYTES), "bytes", Source::Derived("the page size times the page count"), "a write fails with `storage is full` (`server.internal`); reads go on", CheckFn("the_engine_is_what_the_registry_says")),
    row("storage.databases", Storage, "Databases per system", "How many databases one WebMV installation holds", mem("disk space, and the operating system's limit on open files (each database in use is open)"), "", Source::Derived("no limit of WebMV's own"), "creating one fails when the disk or the open-file limit is reached", NotEnforced),
    row("storage.snapshot_seconds", Storage, "Read snapshot", "How long one consistent read snapshot may be used", n(SNAPSHOT_SECS), "seconds", k("store::DEFAULT_SNAPSHOT_LIMIT"), "the read stops with `snapshot expired`; take a new one", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("storage.busy_seconds", Storage, "Wait for the file lock", "How long a connection waits for another writer of the same file", n(BUSY_WAIT_SECS), "seconds", k("store::sql BUSY_MS"), "the operation fails with an I/O error (`server.internal`, \"database is locked\"); one server owns a database, so this is a safety net", NotEnforced),
    row("storage.archive_frame_bytes", Storage, "One commit's size in the transaction archive", "The sealed bytes of everything one commit writes", n(ARCHIVE_FRAME_BYTES), "bytes", k("journal::archive MAX_FRAME_BYTES"), "the commit is refused (\"the batch is too large for one archive frame\") and nothing is written", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    // ---- files ----
    row("files.fixed_keyspaces", Files, "Fixed keyspaces", "Keyspaces 1 to 39 hold the system's own records (one kind each); no file or index uses one", n(FIXED_KEYSPACES as u64), "keyspaces", k("store::ks"), "a record of another kind put in one is refused where it is written (`keyspace rule`)", CheckFn("the_keyspace_numbering_holds_together")),
    row("files.per_database", Files, "Files per database", "Files from number 40 to the 15-bit file number 32,767; a number is never given twice, so a dropped file still counts", n(FILES_PER_DATABASE), "files", k("catalog::state::MAX_FILE_KS"), "creating a file is refused (422 `catalog.invalid`: \"this database has used every file number\")", CheckFn("the_keyspace_numbering_holds_together")),
    row("files.fields_ever", Files, "Field definitions per file", "Field ids are 16 bits and are never given twice, so a dropped field still counts", n(MAX_FIELD_ID as u64), "fields", k("catalog::state::MAX_FIELD_ID"), "defining another field is refused (422 `catalog.invalid`: \"a file has at most 65535 field definitions\")", CheckFn("the_keyspace_numbering_holds_together")),
    row("files.positions", Files, "Field positions per file", "A defined field sits at a position 1 to 9999; a position is never given twice", n(MAX_FIELD_POSITION as u64), "positions", k("catalog::change (define_field)"), "refused (422 `catalog.invalid`: \"pos is 1 to 9999\", or \"has used every position\")", Boundary("the_catalog_limits_at_and_past_the_boundary")),
    row("files.indexes", Files, "Indexes per file", "One index per field, so no more than the fields", mem("one per field: the field limits above"), "", Source::Derived("one index keyspace per file number and field id"), "an index of a binary field is refused (422 `catalog.invalid`)", NotEnforced),
    row("files.groups", Files, "Groups per file", "A group is a name for fields that repeat together", mem("the number of fields"), "", Source::Derived("no limit of WebMV's own"), "no refusal of its own", NotEnforced),
    row("files.expression_bytes", Files, "Computed field expression", "The text of one computed field's expression", n(EXPRESSION_BYTES as u64), "bytes", k("catalog::computed"), "the definition is refused (422 `catalog.invalid`: \"an expression is at most 4096 bytes\")", Boundary("the_catalog_limits_at_and_past_the_boundary")),
    row("files.formula_steps", Files, "Steps of one formula", "The steps one run of a formula takes for one record (every instruction its program executes: a statement is a few, a turn of a `for each` a few more)", n(FORMULA_STEPS), "steps", k("basic_vm::computed (Limits::steps)"), "the formula stops, and the query (or the read of the record) that needed its answer is refused, naming `formula_steps`", Engine("formula_limits_are_enforced")),
    row("files.formula_ref_hops", Files, "Refs one formula path follows", "The refs one path of a formula follows (`customer.region.manager.name` follows three)", n(FORMULA_REF_HOPS as u64), "refs", k("basic_check::formula::REF_HOPS"), "the formula is refused when it is written (a message naming `formula_ref_hops`)", Engine("formula_limits_are_enforced")),
    row("files.group_notice_rows", Files, "Group rows noticed", "Rows of one group inside one record above which the data health says \"large; fine if it stays this size\"", n(GROUP_NOTICE_ROWS), "rows", setting("group_notice_rows", 1, 10_000_000), "not a refusal: the group's badge in the Data model page and `wmv catalog check --health` show a notice", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.group_notice_bytes", Files, "Group bytes noticed", "Bytes of one group's values inside one record above which the data health says \"large; fine if it stays this size\"", n(GROUP_NOTICE_BYTES), "bytes", setting("group_notice_bytes", 1024, 4 * 1024 * 1024 * 1024), "not a refusal: a notice, as for the rows", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.group_warning_rows", Files, "Group rows warned", "Rows of one group inside one record above which the data health warns that it will be slow to change and will collide", n(GROUP_WARNING_ROWS), "rows", setting("group_warning_rows", 1, 10_000_000), "not a refusal: a warning, with the fix \"move this group to its own file\"", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.group_warning_bytes", Files, "Group bytes warned", "Bytes of one group's values inside one record above which the data health warns", n(GROUP_WARNING_BYTES), "bytes", setting("group_warning_bytes", 1024, 4 * 1024 * 1024 * 1024), "not a refusal: a warning, as for the rows", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.group_serious_share", Files, "Group share of the record limit", "The share of the record size limit (in percent) that one group's values may take before the data health calls it serious", n(GROUP_SERIOUS_SHARE), "percent", setting("group_serious_share", 1, 100), "not a refusal: a serious mark; the refusal stays the record size limit", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.health_sample", Files, "Records the data health reads", "A file of up to this many records is read whole for its data health; a larger one by an even sample of this many", n(HEALTH_SAMPLE), "records", setting("health_sample", 100, 10_000_000), "the answer says it was sampled and of how many records", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.health_window_days", Files, "Days of the growth look", "How many days of the audit journal are read to find a group that only ever grows, and to count stale writes", n(HEALTH_WINDOW_DAYS), "days", setting("health_window_days", 1, 365), "not a refusal: older writes are not counted", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("files.same_key_members", Files, "Members of a same-key set", "The files one same-key set joins (their records correspond one to one, reached from each other with the dot)", n(SAME_KEY_MEMBERS), "files", setting("same_key_members", 2, 64), "the set is refused when it is declared (`catalog.invalid`, naming the setting)", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    // ---- records ----
    row("record.id_bytes", Records, "Record id length", "One record id, 1 to 4096 bytes: no control character, invisible mark or leading or trailing space", n(RECORD_ID_BYTES as u64), "bytes", k("catalog::idrule::MAX_ID_BYTES"), "the write is refused (422 `record.bad_id`: \"a record id has at most 4096 bytes\")", Boundary("ids_and_names_at_and_past_the_limit")),
    Limit { note: "A request whose whole body is larger is refused by the body limit first. The server holds the record limit to the engine's largest value (1,000,000,000 bytes) even when the setting is higher.", ..row("record.bytes", Records, "Record size", "One record as stored: all its fields, values and subvalues; the request body is held to the same number", n(BODY_BYTES), "bytes", setting("http_max_body", 1024, 4 * 1024 * 1024 * 1024), "413 `record.too_large` (\"the record is larger than the limit\"); a request body over it is 413 `http.body_too_large`", Boundary("a_record_at_the_limit_is_stored_and_one_past_is_refused")) },
    row("record.fields", Records, "Fields per record", "Fields, values per field and subvalues per value are counted by no limit of their own", mem("the record size"), "", Source::Derived("the record size"), "the record is refused when it is over the record size", NotEnforced),
    row("record.page", Records, "Records per list page", "`page_size` of the record list", n(RECORD_PAGE_MAX as u64), "records", k("api::records::list_records"), "400 `request.invalid` (\"The page_size must be a whole number from 1 to 1000.\"); 100 when `page_size` is left out", Boundary("the_page_and_transaction_limits")),
    row("record.changes_keep", Records, "Changes the feed keeps", "The newest changes the change feed (and its live tail) can tell a client about", n(CHANGES_KEEP), "changes", setting("changes_keep", 10, 1_000_000_000), "410 `changes.gap`: the client reads the records again and starts from the newest sequence number", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("record.transaction_ops", Records, "Operations per transaction", "Writes and deletes in one multi-record transaction", n(TRANSACTION_OPS as u64), "operations", k("api::records, api::apps"), "400 `request.invalid` (\"a transaction has 1 to 1000 operations\")", Boundary("the_page_and_transaction_limits")),
    row("lock.per_session", Records, "Locks per session", "Record and file locks one session holds", n(LOCKS_PER_SESSION as u64), "locks", k("api::files"), "429 `lock.too_many`", Boundary("a_session_holds_at_most_a_thousand_locks")),
    row("lock.wait_seconds", Records, "Wait for a lock", "The longest a lock request may ask to wait (it waits 5 seconds when it does not say)", n(LOCK_WAIT_MAX_MS / 1000), "seconds", k("api::Config"), "423 `lock.timeout`", CheckFn("the_defaults_in_force_are_the_registry")),
    // ---- names ----
    row("name.catalog_bytes", Names, "File, field, reverse and group names", "1 to 128 bytes; letters, digits and `_` only, starting with a letter or `_`; not a query keyword or a position such as F3", n(NAME_BYTES as u64), "bytes", k("catalog::model::name_problem"), "422 `catalog.invalid` (\"a name has 1 to 128 characters\"); a file name 422 `file.invalid`", Boundary("ids_and_names_at_and_past_the_limit")),
    row("name.account_chars", Names, "User, database and provider names", "1 to 64 characters: lower-case letters, digits, `_`, `-` and `.`, the first a letter or digit", n(ACCOUNT_NAME_CHARS as u64), "characters", k("settings::valid_name"), "refused (422 `user.invalid`, or the database is not found)", Boundary("account_names_and_passwords")),
    row("name.list_chars", Names, "Saved list name", "1 to 128 characters, no control character and no dot", n(LIST_NAME_CHARS as u64), "characters", k("query::saved::valid_name"), "the list is not saved (\"a list name has 1 to 128 characters\")", Boundary("ids_and_names_at_and_past_the_limit")),
    row("name.password_min", Names, "Shortest password", "Characters, and not the user's name; a system setting (`password_min_length`, 8 to 64 over every profile; the profile's bound applies: 12 to 64 under standard, 8 only under learning on this computer or a local network; it applies when a password is set, a shorter stored one still signs in)", n(PASSWORD_MIN_CHARS as u64), "characters", setting("password_min_length", 8, 64), "422 `password.not_acceptable` (\"at least 12 characters\"); creating a user answers 422 `user.invalid` with the same sentence", Boundary("account_names_and_passwords")),
    row("name.password_max", Names, "Longest password", "Bytes", n(PASSWORD_MAX_BYTES as u64), "bytes", k("auth::System::check_password"), "422 `password.not_acceptable` (\"at most 256 bytes\")", Boundary("account_names_and_passwords")),
    row("name.printer_chars", Names, "Printer display name", "1 to 64 characters, no control character, no space at either end", n(PRINTER_NAME_CHARS as u64), "characters", k("settings::valid_printer_name"), "422 `settings.invalid`", Boundary("printers_and_queues")),
    row("name.queue_chars", Names, "Print queue name", "A CUPS queue: letters, digits, `_`, `-` and `.` (not first)", n(QUEUE_NAME_CHARS as u64), "characters", k("settings::valid_queue"), "422 `settings.invalid`", Boundary("printers_and_queues")),
    row("name.view_chars", Names, "Saved table view name", "1 to 40 characters: lower-case letters, digits, `-` and `_`", n(40), "characters", k("api::table"), "422 `table.view_invalid`", NotEnforced),
    // ---- numbers ----
    row("number.digits", Numbers, "Significant digits", "One number (a field of type number or integer, a BASIC value): exact, no rounding", n(NUMBER_DIGITS as u64), "digits", k("text::decimal, catalog::value::Num"), "BASIC stops with \"Numeric overflow (more than 38 digits)\"; a stored value that is not a number of that size is invalid for its field", Boundary("numbers_dates_and_times")),
    row("number.places", Numbers, "Decimal places", "The scale of a number", n(NUMBER_PLACES as u64), "places", k("text::decimal::MAX_SCALE"), "a product is cut to 28 places; a typed value with more is refused (\"more than 28 decimal places\")", Boundary("numbers_dates_and_times")),
    row("number.settle_places", Numbers, "Places that mark a computed number", "A quotient or root has more places than a typed number or money ever does; a sum with such a number in it is settled to this many places, so (1/3)*3 is 1", n(SETTLE_PLACES as u64), "places", k("text::decimal::SETTLE_PLACES"), "not a refusal: the result is settled", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("number.display_places", Numbers, "Places shown for a computed number", "How a quotient, root or average is printed (arithmetic keeps the full value; BASIC's PRECISION changes it for a run)", n(DISPLAY_PLACES as u64), "places", k("text::decimal::DISPLAY_PRECISION"), "not a refusal: the shown value is rounded, the stored one is not", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("number.integer_range", Numbers, "Integer range", "An integer is a number with no decimal places: up to 38 digits, either sign", Value::Text("-(10^38 - 1) to 10^38 - 1"), "", k("text::decimal::LIMIT"), "an integer field refuses a value with a point; a result over 38 digits is an overflow", Boundary("numbers_dates_and_times")),
    row("number.years", Numbers, "Dates", "The stored form `YYYYMMDD` has four digits of year, and only real calendar days are accepted", Value::Text("0000-01-01 to 9999-12-31"), "", k("catalog::value::parse_date"), "a date outside the form or not a real day is invalid for its field", Boundary("numbers_dates_and_times")),
    row("number.time_fraction", Numbers, "Time precision", "The stored form `HHMMSSCC` holds hundredths of a second; ISO input of a field, BASIC or a program argument may have at most two fraction digits", n(TIME_FRACTION_DIGITS as u64), "digits", k("catalog::value::time_from_iso"), "a time or datetime with more fraction digits is not accepted as one (invalid for its field; a program argument is refused 400)", Boundary("numbers_dates_and_times")),
    row("string.bytes", Numbers, "Longest string", "A BASIC string, a repeated or joined text, a record read by a program", n(STRING_BYTES as u64), "bytes", k("text::MAX_STRING_BYTES"), "the run stops with `sys.limit.memory` (\"Operation exceeds the maximum string size\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("json.depth", Numbers, "JSON nesting", "How deeply a JSON document may nest (a request body, a query tree, a settings file)", n(JSON_DEPTH as u64), "levels", k("text::json::MAX_DEPTH"), "the document is refused as not valid JSON", Boundary("json_nesting_at_and_past_the_limit")),
    row("matches.elements", Numbers, "MATCHES pattern", "The elements of a pattern of the BASIC MATCHES operator and MATCHFIELD (each alternative), and of a LIKE pattern of a query (`%` runs counted once)", n(MATCHES_ELEMENTS as u64), "elements", k("text::matches::MAX_ELEMENTS"), "BASIC stops with `value.pattern_too_long`; a query is refused with `400 query.pattern_too_long`", Boundary("matches_pattern_at_and_past_the_limit")),
    row("regex.program", Numbers, "Regular expression size", "The compiled size of a pattern, and how deeply it nests (200)", n(REGEX_PROGRAM as u64), "instructions", k("text::regex::MAX_PROGRAM"), "the pattern is refused (\"pattern too large\")", NotEnforced),
    // ---- queries ----
    row("query.seconds", Queries, "Query time", "How long one query may run", n(QUERY_SECONDS), "seconds", k("query::eval::Limits"), "the query stops with `query.limit` (\"the time limit of 120 seconds passed\") rather than return a shortened answer", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.scanned", Queries, "Records a query examines", "Records read to answer one query (an index keeps this low)", n(QUERY_SCANNED), "records", k("query::eval::Limits"), "the query stops with `query.limit` (\"more than 200000000 records were examined\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.cells", Queries, "Cells in an answer", "Rows times columns that one answer may hold", n(QUERY_CELLS as u64), "cells", k("query::eval::Limits"), "the query stops with `query.limit` (\"the answer would hold more than 20000000 cells\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.probe", Queries, "Index probe", "How many ids an index probe reads before the planner takes another way", n(QUERY_PROBE as u64), "ids", k("query::eval::Limits"), "not a refusal: the plan says `probe_capped` and the query is answered another way", NotEnforced),
    row("query.by_with", Queries, "BY keys, WHERE conditions, columns", "The number of sort keys, conditions and columns of a query", mem("the size of the request body (and of the query text)"), "", Source::Derived("the request body limit"), "a query longer than the body limit is 413 `http.body_too_large`", NotEnforced),
    row("query.depth", Queries, "Query nesting", "How deeply a query sentence or tree may nest: every bracket, NOT and any / every / no counts one level", n(QUERY_DEPTH as u64), "levels", k("query::MAX_DEPTH"), "the query is refused (400 `query.too_deep`, the position where the depth passed the limit; the command line exits 1 saying \"too deep\")", Boundary("query_nesting_at_and_past_the_limit")),
    row("query.held_cells", Queries, "Held results", "Cells held by every open query result and every held table, and saved select lists, together, all databases and all people (server-wide)", mem("the memory of the machine"), "cells", auto("query_held_cells", HELD_CELLS_FORMULA, 1_000, 100_000_000), "a query whose answer would pass it is refused with `503 server.busy` (\"the held results are full\") and nothing is shortened; fetch or let the earlier ones expire, or narrow the query; a table that does not fit pages by keyset", NotEnforced),
    row("query.large_records", Queries, "Large query", "A query answered by scanning a file of more than this many records (because of a condition or a sort no index serves) takes a heavy slot and may wait for it", n(QUERY_LARGE_RECORDS as u64), "records", k("query::plan"), "the query waits for a heavy slot (`run.wait_seconds`), then `503 server.busy`", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.held_seconds", Queries, "Held result lifetime", "How long an open query result waits to be fetched", n(HELD_RESULT_SECS), "seconds", k("query::run::Engine"), "the result is gone; run the query again", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.held_per_owner", Queries, "Held query results per owner", "Held query results (answers kept for paging) one owner keeps in one database: per token, or per signed-in person without a token, or per app session - in each database; when a 7th is held, one already read to its end, else the least recently used, is let go to make room; fetching it then answers 404 `query.result_not_found`", n(HELD_RESULTS_PER_OWNER as u64), "results", k("query::lists::Results::put"), "not a refusal: the owner's read-to-end answer, else the least recently used, is let go", CheckFn("held_results_per_owner_lets_go_own_oldest")),
    row("query.lists_per_owner", Queries, "Select lists per person", "Select lists (`SELECT ... TO name`) one person keeps in memory in one database; a 21st name lets go of the person's own least recently used, and `USING` it then answers 404 `query.list_missing`", n(LISTS_PER_OWNER as u64), "lists", k("query::lists::Lists::put"), "not a refusal: the least recently used of the person's own lists is let go", CheckFn("lists_per_owner_lets_go_own_oldest")),
    row("query.list_share", Queries, "One person's select lists", "Cells all of one person's select lists hold together, over every database: an eighth of `query.held_cells`; past it the person's own least recently used lists in that database are let go", Value::Text("an eighth of the held cells"), "cells", auto("query_held_cells", "an eighth of the held cells (`query_held_cells`), per person", 125, 12_500_000), "a list larger than the share alone is refused with `422 query.limit` (naming `query_held_cells`); a share held up by the person's lists in other databases is refused the same way; the server's budget or the lists' class bound being full is `503 server.busy` with a Retry-After", CheckFn("list_share_refuses_past_an_eighth")),
    row("query.list_class", Queries, "All select lists", "Cells all select lists together hold, all people: half of `query.held_cells`, so held results and tables always keep the other half", Value::Text("half of the held cells"), "cells", auto("query_held_cells", "half of the held cells (`query_held_cells`)", 500, 50_000_000), "a list that would pass it is refused with `503 server.busy` and a Retry-After; nothing is let go", CheckFn("list_class_keeps_half_for_results_and_tables")),
    row("query.list_seconds", Queries, "Select list lifetime", "How long an in-memory select list lives from the SELECT that made it", n(LIST_LIFETIME_SECS), "seconds", k("query::run::Engine"), "the list is gone; `USING` it answers 404 `query.list_missing`; run the SELECT again", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("query.page", Queries, "Rows per page of an answer", "`page_size` of a query's answer and of every other list", n(QUERY_PAGE_MAX as u64), "rows", k("api::queries"), "400 `request.invalid` (\"The page_size must be a whole number from 1 to 1000.\"); 100 when left out", Boundary("the_page_and_transaction_limits")),
    row("query.width", Queries, "Column width of the text form", "`width`", n(QUERY_WIDTH_MAX as u64), "characters", k("api::queries"), "400 `request.invalid` (\"width must be 1 to 1000\")", Boundary("the_page_and_transaction_limits")),
    // ---- tables ----
    row("table.page", Tables, "Rows per table page", "`page_size` of a table page", n(TABLE_PAGE_MAX as u64), "rows", k("api::table::MAX_LIMIT"), "400 `request.invalid` (\"The page_size must be a whole number from 1 to 1000.\"); 50 when left out", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.sort_keys", Tables, "Sort keys", "Columns one table is sorted by", n(TABLE_SORT_KEYS as u64), "keys", k("api::table::MAX_SORT"), "400 `request.invalid` (\"at most 4 sort keys\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.filters", Tables, "Filters", "Filters on one table", n(TABLE_FILTERS as u64), "filters", k("api::table::MAX_FILTERS"), "400 `request.invalid` (\"at most 24 filters\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.in_values", Tables, "Values of an in-filter", "Values one `in` filter lists", n(TABLE_IN_VALUES as u64), "values", k("api::table::MAX_IN"), "400 `request.invalid` (\"an in filter has 1 to 200 values\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.ids_per_fetch", Tables, "Ids per fetch", "Record ids named in one fetch of rows", n(TABLE_IDS_PER_FETCH as u64), "ids", k("api::table"), "400 `request.invalid` (\"ids is 1 to 1000 record ids\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.totals", Tables, "Totals", "Totals on one table", n(TABLE_TOTALS as u64), "totals", k("api::table"), "400 `request.invalid` (\"at most 8 totals\")", NotEnforced),
    row("table.breaks", Tables, "Groups (breaks)", "Groups one grouped table makes", n(TABLE_GROUPS as u64), "groups", k("api::table::MAX_GROUPS"), "422 `table.too_many_breaks` (filter, or break on another field)", NotEnforced),
    row("table.distinct", Tables, "Distinct values", "Values one distinct-values request returns (`page_size`; 100 when left out)", n(DISTINCT_PAGE_MAX as u64), "values", k("api::table"), "400 `request.invalid` (\"The page_size must be a whole number from 1 to 1000.\")", NotEnforced),
    row("table.views", Tables, "Saved views", "Saved views of one table for one person", n(TABLE_VIEWS as u64), "views", k("api::table::MAX_SAVED"), "422 `table.view_invalid` (\"at most 50 saved views\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.view_bytes", Tables, "Size of a saved view", "One saved view or layout", n(TABLE_VIEW_BYTES as u64), "bytes", k("api::table::MAX_STORED"), "422 `table.view_invalid` (\"the view is too large\")", Boundary("the_table_limits_at_and_past_the_boundary")),
    row("table.held_per_session", Tables, "Held table results per session", "Open table results (for paging and counting) one person keeps", n(HELD_PER_SESSION as u64), "results", k("api::table::HELD_PER_SESSION"), "the oldest is dropped to make room; fetching a dropped one runs the table again", NotEnforced),
    row("table.held_seconds", Tables, "Held table result lifetime", "How long an open table result waits", n(HELD_TABLE_SECS), "seconds", k("api::table::HELD_TTL"), "the result is gone; the table runs again", NotEnforced),
    row("table.count_cap", Tables, "Exact count", "How many records a table counts exactly before it says \"more than\"", n(TABLE_COUNT_CAP), "records", setting("table_count_cap", 100, 1_000_000), "the count shows as \"more than N\"", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("table.min_count", Tables, "Smallest total shown", "The fewest rows a total may cover before a user is shown it", n(TABLE_MIN_COUNT), "rows", setting("table_min_count", 1, 1000), "the total is hidden from a user", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    // ---- bulk ----
    row("bulk.records", Bulk, "Records of one bulk change", "Records one bulk change may select", n(BULK_MAX_RECORDS), "records", setting("bulk_max_records", 1, 10_000_000), "422 `bulk.too_many` (\"N records selected: at most M\")", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("bulk.rows", Bulk, "Rows of a bulk change given as rows", "Rows in one `rows` plan", n(BULK_ROWS_PER_REQUEST as u64), "rows", k("api::bulk::ROWS_MAX"), "422 `bulk.too_many` (\"rows holds 1 to 1000 rows\")", NotEnforced),
    row("bulk.undo_days", Bulk, "Undo of a bulk change", "How long a bulk change can be undone", n(BULK_UNDO_DAYS), "days", setting("bulk_undo_days", 1, 365), "the undo record is deleted; the change stays", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("bulk.plan_seconds", Bulk, "Life of a bulk plan", "How long a plan waits to be run (a plan runs once)", n(BULK_PLAN_SECS), "seconds", k("api::BULK_PLAN_MS"), "the plan is gone; plan again", NotEnforced),
    // ---- programs ----
    row("program.source_bytes", Programs, "Program source", "One program's source text", n(PROGRAM_SOURCE_BYTES as u64), "bytes", k("programs::MAX_SOURCE"), "the deployment is refused (422 `deploy.invalid`)", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("program.per_deployment", Programs, "Programs per deployment", "Programs in one deployed version", n(PROGRAMS_PER_DEPLOYMENT as u64), "programs", k("programs::MAX_PROGRAMS"), "the deployment is refused (\"a deployment holds at most 5000 programs\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("program.files_per_deployment", Programs, "Project files per deployment", "Forms, apps, queries and programs together in one deployed version", n(PROJECT_FILES_PER_DEPLOYMENT as u64), "files", k("api::progs"), "422 `deploy.invalid` (\"a deployment holds at most 5000 project files\")", NotEnforced),
    row("program.deployments_kept", Programs, "Deployment versions kept", "Versions kept besides the live one", n(DEPLOYMENTS_KEEP), "versions", setting("deployments_keep", 1, 1000), "the oldest are deleted", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("program.check_bytes", Programs, "Program text checked as you type", "The source sent to the checker", n(BASIC_CHECK_BYTES as u64), "bytes", k("api::progs::BASIC_CHECK_MAX"), "413 `basic.too_large`", Boundary("a_program_text_at_the_checking_limit")),
    row("run.seconds", Programs, "Run time", "One BASIC run (a request may only lower it)", n(RUN_SECONDS), "seconds", k("basic_vm::Limits, api::Config run_time_ms"), "the run stops with `sys.limit.time`", CheckFn("the_defaults_in_force_are_the_registry")),
    row("run.light_memory", Programs, "Light run memory", "Bytes of values a BASIC run inside an ordinary request may hold: a form handler or a computed field not marked heavy, and a CALL from either (the same on every machine)", n(LIGHT_RUN_BYTES as u64), "bytes", k("basic_vm::Limits, catalog::computed"), "the run stops with `sys.limit.memory`, naming this limit and saying to mark the handler or computed field heavy; the person who made the request is told `handler.fault` (a handler) or the read or write is refused (a computed field)", CheckFn("the_defaults_in_force_are_the_registry")),
    row("run.memory", Programs, "Run memory", "Bytes of values held by variables and matrices in a heavy run: a program run (call, job) or a handler or computed field marked heavy", n(RUN_MEMORY_BYTES as u64), "bytes", k("basic_vm::Limits"), "the run stops with `sys.limit.memory`", CheckFn("the_defaults_in_force_are_the_registry")),
    row("run.wait_seconds", Programs, "Wait for a heavy slot", "The longest a heavy request waits for a slot before it is refused (a job waits as long as it takes); the wait is never counted in the run's own time", n(RUN_WAIT_SECS), "seconds", k("api::Config heavy_wait"), "503 `server.busy` with a Retry-After, given before anything ran", CheckFn("the_defaults_in_force_are_the_registry")),
    row("run.heavy_slots", Programs, "Heavy requests at once", "Heavy requests (program runs, and handlers and computed fields marked heavy) that run at once; the rest wait", mem("the machine's CPUs and memory"), "requests", auto("heavy_slots", "max(min(fits, cpus), min(2, fits), 1), where fits = floor(heavy_share_bytes / run_cost_bytes) and heavy_share_bytes = half of (memory_bytes - baseline_bytes)", 1, 256), "the next heavy request waits for a slot (then `503 server.busy`)", NotEnforced),
    row("run.output", Programs, "Run output", "Bytes one run may print (a request may only lower it)", n(RUN_OUTPUT_BYTES as u64), "bytes", k("basic_vm::Limits, api::Config run_output_bytes"), "the run stops with `sys.limit.output`", CheckFn("the_defaults_in_force_are_the_registry")),
    row("program.depth", Programs, "Program nesting", "How deeply BASIC source may nest: every bracket, unary operator, operator of a chain (`a + b + c`) and block (IF, FOR, CASE, TRY, ...) counts one level; the parser stops at the limit, so the checker and the formatter never go deeper", n(BASIC_DEPTH as u64), "levels", k("basic_syntax::MAX_DEPTH"), "the program is refused with a compile diagnostic `basic.too_deep` naming the line (`basic check` and `basic fmt --check` exit 1)", Boundary("basic_nesting_at_and_past_the_limit")),
    row("run.call_depth", Programs, "Nested CALLs", "Frames open at once, the main program counting as one, so 999 nested calls; local subroutines count too (a computed field: 100)", n(CALL_DEPTH as u64), "calls", k("basic_vm::Limits"), "the run stops with `sys.limit.call_depth` (\"CALLs nested too deeply\")", Boundary("basic_depth_at_and_past_the_limit")),
    row("run.gosub_depth", Programs, "Nested GOSUBs", "Internal subroutines open at once in one program (a computed field: 64)", n(GOSUB_DEPTH as u64), "gosubs", k("basic_vm::Limits"), "the run stops with `sys.program.limit.gosub_depth` (\"GOSUBs nested too deeply\")", CheckFn("the_defaults_in_force_are_the_registry")),
    row("run.collections", Programs, "Arrays, collections and lists", "Elements of a matrix, a collection or a select list", mem("the run's memory limit (256 MiB as delivered)"), "", Source::Derived("the run's memory limit"), "the run stops with `sys.limit.memory` (\"The matrix is larger than the memory limit\")", NotEnforced),
    row("job.seconds", Programs, "Job run time", "One run of a scheduled job (`--time-ms` lowers or raises it)", n(JOB_SECONDS), "seconds", k("programs::jobs::execute"), "the run is stopped and recorded as failed", NotEnforced),
    row("job.retries", Programs, "Job retries", "Retries of a failed run (`--retries`)", n(JOB_RETRIES as u64), "retries", k("programs::jobs::MAX_RETRIES"), "the job is refused (\"at most 10\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("job.runs_kept", Programs, "Job runs kept", "Runs kept per job", n(JOB_RUNS_KEPT as u64), "runs", k("programs::jobs::KEEP_RUNS"), "the oldest are dropped as new ones are recorded", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("job.count", Programs, "Jobs per database", "Jobs a database may hold", mem("storage (only a developer makes a job)"), "", Source::Derived("no limit of WebMV's own"), "no refusal of its own", NotEnforced),
    row("os.file_bytes", Programs, "File a program reads or writes", "One file opened by a program trusted for `os` access", n(OS_FILE_BYTES), "bytes", k("programs::oshelper"), "the operation fails", NotEnforced),
    row("os.line_bytes", Programs, "Line of a file", "One line read by such a program", n(OS_LINE_BYTES as u64), "bytes", k("programs::oshelper"), "\"the line is longer than the limit\"", NotEnforced),
    row("os.handles", Programs, "Open files", "Files such a program has open at once", n(OS_HANDLES as u64), "files", k("programs::oshelper"), "\"too many files are open\"", NotEnforced),
    // ---- reports ----
    row("report.formula_depth", Reports, "Formula nesting", "How deeply a report's formula may nest: every bracket, minus sign, function argument and operator of a chain counts one level", n(FORMULA_DEPTH as u64), "levels", k("report::expr::MAX_DEPTH"), "the formula is refused (\"the formula is nested too deep\")", Boundary("formula_nesting_at_and_past_the_limit")),
    row("report.records", Reports, "Records in a report", "Records one report run covers", n(REPORT_RECORDS as u64), "records", k("report::run::RunOpts"), "422 `report.too_large` (\"narrow the query\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("chart.points", Reports, "Points in a chart", "Points one chart draws: the rows it is drawn from times its value columns", n(CHART_POINTS as u64), "points", k("report::chart::MAX_POINTS"), "the chart is refused (`chart.points`: \"group the query (PER ...)\"), never thinned", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("report.pages", Reports, "Pages, elements and breaks of a report", "Pages of a PDF, elements of a layout, levels of breaks", mem("the records of the report (200,000) and memory"), "", Source::Derived("the records of the report"), "no refusal of its own", NotEnforced),
    row("report.printers", Reports, "Printers per database", "Printers a database names (`report_printers`)", n(PRINTERS as u64), "printers", k("settings::PRINTERS_MAX"), "422 `settings.invalid` (\"at most 32 printers\")", Boundary("printers_and_queues")),
    row("report.printers_text", Reports, "Printer list text", "The JSON text of `report_printers`", n(PRINTERS_TEXT_CHARS as u64), "characters", setting("report_printers", 0, PRINTERS_TEXT_CHARS as u64), "422 `settings.invalid` (\"at most 8192 characters\")", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("report.print_job", Reports, "Print job", "One report sent to a printer", n(PRINT_JOB_BYTES as u64), "bytes", k("report::ipp::MAX_JOB"), "the print is refused before it is sent", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    // ---- mail ----
    row("mail.recipients", Mail, "Recipients", "To, Cc and Bcc together", n(MAIL_RECIPIENTS as u64), "recipients", k("mail::message::MAX_RECIPIENTS"), "the message is refused (`TooManyRecipients`)", Boundary("mail_limits_at_and_past_the_limit")),
    row("mail.subject", Mail, "Subject", "Characters, no line break", n(MAIL_SUBJECT_CHARS as u64), "characters", k("mail::message"), "the message is refused (\"the subject: is too long\")", Boundary("mail_limits_at_and_past_the_limit")),
    row("mail.display_name", Mail, "Display name", "A recipient's name", n(MAIL_DISPLAY_NAME_CHARS as u64), "characters", k("mail::address"), "the message is refused", Boundary("mail_limits_at_and_past_the_limit")),
    row("mail.address", Mail, "Address", "Local part 64 bytes, domain 253 bytes, each label 63 bytes", n(MAIL_DOMAIN_BYTES as u64), "bytes", k("mail::address"), "the address is refused (\"local part longer than 64 bytes\")", Boundary("mail_limits_at_and_past_the_limit")),
    row("mail.message", Mail, "Message size", "The finished message in bytes: the caller passes it in (no setting yet)", mem("what the caller passes in, and the mail system's own limit"), "", Source::Derived("the caller"), "the message is refused (`TooLarge`)", NotEnforced),
    // ---- ai ----
    row("ai.tokens_per_day", Ai, "Tokens per person per day", "Tokens one person may use of the helper", n(AI_TOKENS_PER_DAY), "tokens", setting("ai_tokens_per_day", 1, 1_000_000_000), "refused until the next day (429)", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.request_bytes", Ai, "Request to a provider", "The most the helper sends in one request", n(AI_REQUEST_BYTES), "bytes", setting("ai_request_bytes", 1024, 4 * 1024 * 1024), "the question is refused before anything is sent", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.reply_bytes", Ai, "Reply from a provider", "The most the helper reads back", n(AI_REPLY_BYTES), "bytes", setting("ai_reply_bytes", 1024, 4 * 1024 * 1024), "the reply is cut and said to be", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.timeout_seconds", Ai, "Wait for a provider", "How long the helper waits", n(AI_TIMEOUT_SECS), "seconds", setting("ai_timeout_seconds", 1, 300), "the question fails with a timeout", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.answer_tokens", Ai, "Longest answer", "Tokens the helper asks a provider for", n(AI_ANSWER_TOKENS), "tokens", setting("ai_max_answer_tokens", 16, 32_768), "the answer is cut and said to be", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.check_rounds", Ai, "Check rounds", "Model calls one BASIC draft or query makes while it is being checked", n(AI_CHECK_ROUNDS), "calls", setting("ai_check_rounds", 1, 6), "the draft is returned with what is still wrong", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("ai.question_bytes", Ai, "Question, material and source", "A question or request 8,000 bytes; material 16,000; source 32,000", n(AI_QUESTION_BYTES as u64), "bytes", k("api::ai"), "400 `request.invalid` (\"question is at most 8000 bytes\")", NotEnforced),
    row("ai.standing_chars", Ai, "Standing text", "The administrator's standing text", n(STANDING_TEXT_CHARS as u64), "characters", k("auth::ai::STANDING_MAX_CHARS"), "refused (`too_long`: \"a standing text is at most 4000 characters\")", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("ai.provider_text", Ai, "A provider's words", "Name of a model, a key's hint, a base address: plain text", n(AI_PROVIDER_TEXT_CHARS as u64), "characters", k("auth::ai"), "refused (\"is at most 600 characters of plain text\")", NotEnforced),
    row("agent.pending", Ai, "Pending approvals per person", "Approvals waiting for one person to decide", n(APPROVALS_PENDING as u64), "approvals", k("api::approvals::MAX_PENDING"), "429 `approval.too_many`", NotEnforced),
    row("agent.batch", Ai, "Approvals in a batch", "Ids in one batch decision", n(APPROVAL_BATCH as u64), "approvals", k("api::approvals::BATCH_MAX"), "400 `request.invalid`", NotEnforced),
    row("agent.approval_seconds", Ai, "Life of an approval", "How long an agent's write waits for a person", n(APPROVAL_SECS), "seconds", k("api::approvals::APPROVAL_MS"), "the approval lapses; the agent asks again (decided ones are kept 7 days)", NotEnforced),
    row("agent.mcp_body", Ai, "MCP request body", "One request to `/mcp`", n(MCP_BODY_BYTES as u64), "bytes", k("api::mcp::MAX_BODY"), "413 `http.body_too_large`", NotEnforced),
    row("agent.mcp_result", Ai, "MCP tool result", "What one tool call returns to an agent", n(MCP_RESULT_BYTES as u64), "bytes", k("api::mcp_tools::MAX_RESULT"), "the result is cut and said to be", NotEnforced),
    // ---- people ----
    row("person.token_days", People, "Token life", "A person's token", n(TOKEN_DAYS), "days", k("auth::TOKEN_MAX_DAYS"), "422 `token.invalid` (\"a token of NAME lasts at most 365 days\"); a service user's: 730 days", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    Limit { note: "Added when the limits were written down: before it there was no limit.", ..row("person.tokens", People, "Tokens per person", "Tokens one person holds at once (revoked and expired ones do not count)", n(TOKENS_PER_PERSON as u64), "tokens", k("auth::System::create_token"), "422 `token.too_many` (revoke one first).", Boundary("a_person_holds_at_most_so_many_tokens")) },
    Limit { note: "Added when the limits were written down: before it there was no limit.", ..row("person.sessions", People, "Sessions per person", "Signed-in sessions one person has at once (a token's own use is not a session)", n(SESSIONS_PER_PERSON as u64), "sessions", k("api::signin"), "429 `session.too_many` at sign-in (sign out of one, or wait for one to run out).", Boundary("a_person_has_at_most_so_many_sessions")) },
    row("oauth.access_seconds", People, "An app's access token", "How long the access token of an app signed in with OAuth lasts", n(OAUTH_ACCESS_SECS), "seconds", setting("oauth_access_seconds", 300, 86_400), "the app asks for a new one with its refresh token", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("oauth.refresh_idle_seconds", People, "An app idle", "How long an app signed in with OAuth may go without refreshing", n(OAUTH_REFRESH_IDLE_SECS), "seconds", setting("oauth_refresh_idle_seconds", 1, OAUTH_REFRESH_IDLE_SECS), "the person agrees again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("oauth.authorization_seconds", People, "An app's sign-in", "The longest an app's sign-in lasts from the person's consent (a device's: 7 days at most)", n(OAUTH_AUTHORIZATION_MAX_SECS), "seconds", setting("oauth_authorization_max_seconds", 1, 7_776_000), "the person agrees again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("oauth.recent_signin_seconds", People, "A recent sign-in", "How recent a person's sign-in must be to agree to more than read access for an app", n(OAUTH_RECENT_SIGNIN_SECS), "seconds", setting("oauth_recent_signin_seconds", 1, OAUTH_RECENT_SIGNIN_SECS), "the password and second factor are asked again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("oauth.device_code_seconds", People, "A device's code", "How long a device's sign-in code may be entered", n(OAUTH_DEVICE_CODE_SECS), "seconds", setting("oauth_device_code_seconds", 1, OAUTH_DEVICE_CODE_SECS), "`expired_token`: the device asks again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("oauth.device_pending", People, "Device codes waiting", "Device sign-in codes one client may have waiting", n(OAUTH_DEVICE_PENDING_MAX), "codes", setting("oauth_device_pending_max", 1, OAUTH_DEVICE_PENDING_MAX), "429 `slow_down`", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("person.elevate_seconds", People, "Admin mode", "How long admin mode lasts once entered", n(ELEVATE_WINDOW_SECS), "seconds", setting("elevate_window_seconds", 1, 86_400), "admin mode ends; enter it again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("person.session_idle", People, "Idle session", "How long a signed-in session may sit unused", n(SESSION_IDLE_SECS), "seconds", setting("session_idle_seconds", 1, 604_800), "401 `auth.required`: sign in again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("person.session_absolute", People, "Session life", "The longest a session lasts, however busy", n(SESSION_ABSOLUTE_SECS), "seconds", setting("session_absolute_seconds", 1, 2_592_000), "401 `auth.required`: sign in again", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("person.lockout", People, "Lock-out", "Failed sign-ins in a row (5 as delivered; the system setting `lockout_failures`, 3 to 5) lock the person out for 15 minutes as delivered (the system setting `lockout_seconds`, 900 to 86400 under standard); the same for entering admin mode", n(LOCKOUT_FAILURES as u64), "failures", setting("lockout_failures", 3, 5), "429 `auth.locked` (or `auth.elevation_locked`) with Retry-After", CheckFn("the_defaults_in_force_are_the_registry")),
    row("person.lockout_seconds", People, "Lock-out time", "How long a lock-out lasts, after sign-in failures or admin-mode failures (one setting for both; a running lock keeps the end it was given; 60 to 86400 over every profile, the profile's bound applies: 900 to 86400 under standard, 60 only under learning on this computer)", n(LOCKOUT_SECS), "seconds", setting("lockout_seconds", 60, 86_400), "429 `auth.locked` (or `auth.elevation_locked`) with Retry-After: the seconds left", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("person.users", People, "Users per system", "People and service users of one installation", mem("storage; each is one small record"), "", Source::Derived("no limit of WebMV's own"), "no refusal of its own", NotEnforced),
    // ---- server ----
    row("backup.keep_days", Server, "Days of backups kept", "How many days of backups are kept, with at least the minimum of verified ones", n(BACKUP_KEEP_DAYS), "days", setting("backup_keep_days", 1, 3650), "older backups are removed after the next verified backup of the database", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("backup.keep_min", Server, "Verified backups kept", "The fewest verified backups kept of each database, however old", n(BACKUP_KEEP_MIN), "backups", setting("backup_keep_min", 1, 1000), "0 is refused (`settings.invalid`)", Boundary("every_limit_that_is_a_setting_is_its_settings_range")),
    row("backup.audit_window", Server, "Audit entries read for backup health", "How far back the system audit is read to find a database's newest backup failure, the end of a restore (expired or replaced) and its newest restore drill", n(BACKUP_AUDIT_WINDOW), "entries", k("auth::backups"), "an older entry is not seen: `backup status` shows no last drill, and a restore id that ended longer ago is reported as unknown rather than expired", Boundary("the_backup_audit_window_at_and_past_the_limit")),
    row("backup.recovery_key_input", Server, "Recovery key line", "The longest line read as a recovery key (from standard input or the terminal); a key is 25 characters, 37 on paper", n(RECOVERY_KEY_INPUT_BYTES), "bytes", k("oslayer::secret"), "exit 1, the message names the recovery key and never what was typed; the rest of the line is not read", Boundary("the_recovery_key_line_at_and_past_the_limit")),
    row("backup.kit_passphrase_input", Server, "Kit passphrase", "The longest passphrase read for a sealed recovery kit file (making it or opening it)", n(KIT_PASSPHRASE_INPUT_BYTES), "bytes", k("oslayer::secret, db::sealedkit"), "exit 1, the message names the passphrase and never what was typed; the rest of the line is not read", Boundary("the_kit_passphrase_at_and_past_the_limits")),
    row("backup.kit_file_input", Server, "Sealed kit file", "The largest sealed recovery kit file read (a kit is about 1 KB)", n(KIT_FILE_INPUT_BYTES), "bytes", k("db::sealedkit"), "exit 1 before a byte of the file is read", Boundary("the_sealed_kit_file_at_and_past_the_limit")),
    row("backup.kit_passphrase_min", Server, "Kit passphrase, shortest", "The fewest characters a passphrase may have when a sealed recovery kit file is made (NFC characters, not bytes)", n(KIT_PASSPHRASE_MIN_CHARS), "characters", k("db::sealedkit"), "exit 1, the message names the passphrase and 15; the file is not made", Boundary("the_kit_passphrase_minimum_at_and_past_the_limit")),
    row("key.kept_slots", Server, "Kept slots in a key file", "The most slots one slot list of a key file keeps for reading (older database keys and field roots)", n(KEY_KEPT_SLOTS), "slots", k("db::keyfile"), "a key file with more is refused as damaged; a rotation that would pass it is refused naming this limit", Boundary("a_key_file_with_1024_kept_slots_opens_and_one_with_1025_does_not")),
    row("server.malloc_arenas", Server, "Memory arenas of every wmv process", "glibc's malloc keeps up to 8 x the cores arenas by default; WebMV keeps at most 8, so the server's memory does not grow with the machine's core count; a valid MALLOC_ARENA_MAX or GLIBC_TUNABLES set by the operator wins", n(MALLOC_ARENAS as u64), "arenas", k("wmv main"), "not a refusal: threads share the arenas", CheckFn("main_bounds_malloc_arenas")),
    row("http.head_bytes", Server, "Request line and headers", "Together", n(HTTP_HEAD_BYTES as u64), "bytes", k("http::Limits"), "431 `http.headers_too_large`", Boundary("the_http_head_limits_at_and_past_the_boundary")),
    row("http.request_line", Server, "Request line", "The method, path and query", n(HTTP_REQUEST_LINE_BYTES as u64), "bytes", k("http::wire"), "414 `http.uri_too_long`", Boundary("the_http_head_limits_at_and_past_the_boundary")),
    row("http.headers", Server, "Headers", "Header lines in one request", n(HTTP_HEADERS as u64), "headers", k("http::wire"), "431 `http.headers_too_large`", Boundary("the_http_head_limits_at_and_past_the_boundary")),
    row("http.body", Server, "Request body", "One request body (the same number as the record size)", n(BODY_BYTES), "bytes", setting("http_max_body", 1024, 4 * 1024 * 1024 * 1024), "413 `http.body_too_large`, before the body is read", Boundary("a_record_at_the_limit_is_stored_and_one_past_is_refused")),
    row("http.body_counted_from", Server, "Counted request body", "A request body larger than this is counted against the body allowance below while it is in memory; a body of this size or less is never counted and never waits", n(BODY_COUNTED_FROM), "bytes", k("http::wire"), "not a refusal: the request draws its length from the allowance", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("http.body_wait_seconds", Server, "Wait for body allowance", "How long a counted request body waits for room in the allowance before it is read", n(BODY_WAIT_SECS), "seconds", k("http::wire"), "503 `server.busy` (\"nothing was done\"), before the body is read, and the connection closes", CheckFn("the_constants_are_the_ones_the_code_enforces")),
    row("http.body_allowance", Server, "Body allowance", "The bytes of request bodies over 1 MiB that may be in memory at once (one is always admitted when none is held)", mem("the memory of the machine"), "bytes", auto("http_body_allowance", BODY_ALLOWANCE_FORMULA, 1 << 20, 64 << 30), "the request waits 10 seconds, then 503 `server.busy`, before its body is read", NotEnforced),
    row("http.timeouts", Server, "Client time", "To send the headers 10 s, the body 60 s; idle between requests 10 s; one write 10 s", n(HTTP_HEADER_SECS), "seconds", k("http::Limits"), "408 `http.timeout`, or the connection closes", CheckFn("the_defaults_in_force_are_the_registry")),
    row("http.workers", Server, "Worker threads", "Threads that serve requests (a connection holds one for as long as it is open)", mem("the machine's CPUs"), "threads", auto("http_workers", "max(4 x cpus, 16), at most 1024 and under the open files limit", 4, 1024), "a new connection waits in the queue below", NotEnforced),
    row("http.queue", Server, "Waiting connections", "Connections waiting for a worker (four for each worker)", mem("the worker threads"), "connections", auto("http_wait_queue", "4 x http_workers, under the open files limit", 16, 65536), "503 `server.busy` with a Retry-After", NotEnforced),
    row("http.streams", Server, "Event streams", "Streamed responses open at once", n(HTTP_STREAMS as u64), "streams", k("http::Limits"), "503 `server.busy` (\"too many open streams\"), given before the route's work is done", CheckFn("the_defaults_in_force_are_the_registry")),
    row("rate.signin", Server, "Sign-in attempts", "Per client address per minute", n(SIGNIN_PER_MIN as u64), "per minute", k("api::Config"), "429 `rate.limited` with Retry-After", CheckFn("the_defaults_in_force_are_the_registry")),
    row("rate.api", Server, "Requests", "Per signed-in person or token per minute (and 12,000 per address)", n(API_PER_MIN as u64), "per minute", k("api::Config"), "429 `rate.limited` with Retry-After", CheckFn("the_defaults_in_force_are_the_registry")),
    row("rate.mcp", Server, "MCP requests", "Per token per minute", n(MCP_PER_MIN as u64), "per minute", k("api::Config"), "429 `rate.limited`", CheckFn("the_defaults_in_force_are_the_registry")),
    row("rate.basic_check", Server, "Program checks", "Per person per minute (an editor checks as you type)", n(BASIC_CHECK_PER_MIN as u64), "per minute", k("api::Config"), "429 `rate.limited`", CheckFn("the_defaults_in_force_are_the_registry")),
];

/// The limit called `id`.
pub fn find(id: &str) -> Option<&'static Limit> {
    ALL.iter().find(|l| l.id == id)
}

/// The limits WebMV ENFORCES that have no test at the boundary yet, each with why (a row whose proof is
/// `NotEnforced` and is not here is a number WebMV does not refuse at: a measure, a lifetime, a default).
/// A test holds every id here to a row, and the JSON says `"proof":"untested"` for them.
pub const UNTESTED: &[(&str, &str)] = &[
    ("storage.busy_seconds", "needs a second writer holding the file for 30 seconds"),
    ("regex.program", "the compiled size of a pattern is not reachable from the outside without a pattern of 200,000 instructions"),
    ("table.breaks", "needs 1,001 distinct values in a grouped field"),
    ("table.totals", "the check is a count of the request's items; tested with the filters' shape only"),
    ("table.distinct", "the same check as `table.page`, on another route"),
    ("table.held_per_session", "the oldest result is dropped, not refused; covered by the table suite"),
    ("table.held_seconds", "a lifetime of 15 minutes"),
    ("bulk.rows", "a plan of 1,001 rows is made by the bulk suite only for the setting"),
    ("bulk.plan_seconds", "a lifetime of 15 minutes (the tests shorten it)"),
    ("program.files_per_deployment", "the refusal at 5,001 is tested; a deployment of exactly 5,000 files would be checked file by file"),
    ("job.seconds", "a run of 300 seconds"),
    ("os.file_bytes", "needs a program trusted for os access and a 64 MiB file"),
    ("os.line_bytes", "needs a program trusted for os access and a 16 MiB line"),
    ("os.handles", "needs a program trusted for os access"),
    ("agent.pending", "needs 100 agent writes waiting"),
    ("agent.batch", "see the approvals suite"),
    ("agent.approval_seconds", "a lifetime of 15 minutes (the tests shorten it)"),
    ("agent.mcp_body", "the MCP door's own body check"),
    ("agent.mcp_result", "the cut of a tool result"),
    ("ai.question_bytes", "needs the helper switched on with a provider"),
    ("ai.provider_text", "needs the helper's administration"),
    ("name.view_chars", "covered by the table suite's view names"),
];

impl Limit {
    /// How the row is shown to be what the code enforces, in a word: `boundary`, `check`, `engine`, `untested` or `none`.
    pub fn proof_word(&self) -> &'static str {
        match self.proof {
            Proof::Boundary(_) => "boundary",
            Proof::CheckFn(_) => "check",
            Proof::Engine(_) => "engine",
            Proof::NotEnforced => {
                if UNTESTED.iter().any(|(id, _)| *id == self.id) {
                    "untested"
                } else {
                    "none"
                }
            }
        }
    }
}

// ---- the page and the answers ---------------------------------------------------------------------------------

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn bytes_human(n: u64) -> Option<String> {
    const U: [(&str, u64); 4] = [("TiB", 1 << 40), ("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)];
    for (name, size) in U {
        if n >= size {
            return if n % size == 0 { Some(format!("{} {}", n / size, name)) } else { Some(format!("{:.1} {}", n as f64 / size as f64, name)) };
        }
    }
    None
}

/// A number with its unit as a person reads it: `67,108,864 bytes (64 MiB)`, `1,000 operations`.
pub fn show_number(v: u64, unit: &str) -> String {
    if unit.is_empty() {
        return group(v);
    }
    match (unit, bytes_human(v)) {
        ("bytes", Some(h)) => format!("{} bytes ({})", group(v), h),
        _ => format!("{} {}", group(v), unit),
    }
}

/// The value as a person reads it.
pub fn show_value(l: &Limit) -> String {
    match l.value {
        Value::Num(v) => show_number(v, l.unit),
        Value::Text(t) => t.to_string(),
        Value::Unbounded(by) => format!("no fixed limit: bounded by {}", by),
    }
}

/// Where the number comes from, as a person reads it.
pub fn show_source(l: &Limit) -> String {
    match l.source {
        Source::Constant(place) => format!("a constant of WebMV (`{}`)", place),
        Source::Setting { name, min, max } => {
            if l.id == "report.printers_text" {
                format!("the database setting `{}` (a text of up to {} characters)", name, group(PRINTERS_TEXT_CHARS as u64))
            } else if l.unit == "bytes" {
                format!("the setting `{}`, from {} to {}", name, show_number(min, "bytes"), show_number(max, "bytes"))
            } else {
                format!("the setting `{}`, from {} to {} {}", name, group(min), group(max), l.unit)
            }
        }
        Source::Engine(what) => format!("the storage engine ({})", what),
        Source::Derived(how) => how.to_string(),
        Source::Auto { setting, formula, min, max } => format!("worked out from the machine: {} (`auto`; the setting `{}` pins it, from {} to {})", formula, setting, group(min), group(max)),
    }
}

/// The settings that are a database's own (the others are the system's).
const DATABASE_SETTINGS: &[&str] = &["report_printers"];

/// Who can change it, as a person reads it.
pub fn show_changeable(l: &Limit) -> String {
    match l.source {
        Source::Setting { name, .. } if DATABASE_SETTINGS.contains(&name) => format!("an administrator, in admin mode: `wmv settings set {} VALUE --db DATABASE` or `PATCH /api/v1/dbs/{{db}}/settings`; each change is audited", name),
        Source::Setting { name, .. } => format!("an administrator, in admin mode: `wmv settings set {} VALUE` or `PATCH /api/v1/system/settings`; each change is audited, and the settings table says which direction is the tighter one", name),
        Source::Auto { setting, .. } => format!("an administrator, in admin mode, pins it: `wmv settings set {} N` (`auto` again with `wmv settings reset {}`); each change is audited", setting, setting),
        _ => "no: fixed in the build".to_string(),
    }
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// The body of the page between its markers: one table per area, each after the sentence on what it
/// means in practice.  `docs/limits.md` holds exactly this text (a test holds it to it).
pub fn docs_body() -> String {
    let mut s = String::new();
    for area in Area::ALL {
        s.push_str(&format!("### {}\n\n{}\n\n", area.title(), area.practice()));
        s.push_str("| Limit | What it bounds | Value | Comes from | Changed by | At the limit |\n|---|---|---|---|---|---|\n");
        for l in ALL.iter().filter(|l| l.area == area) {
            let mut at = l.at_limit.to_string();
            if !l.note.is_empty() {
                at.push_str(" Note: ");
                at.push_str(l.note);
            }
            s.push_str(&format!("| {} | {} | {} | {} | {} | {} |\n", cell(l.name), cell(l.bounds), cell(&show_value(l)), cell(&show_source(l)), cell(&show_changeable(l)), cell(&at)));
        }
        s.push('\n');
    }
    s
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// One limit as a JSON object.  Values only: nothing secret is in the table.
pub fn limit_json(l: &Limit) -> String {
    limit_json_with(l, None)
}

/// As `limit_json`; `effective` is the value an `auto` row has now on the machine that answers (only a running server, or the shell's own
/// reading, knows it): the row's `value` is it, and `bounded_by` is null.
pub fn limit_json_with(l: &Limit, effective: Option<u64>) -> String {
    let given = if matches!(l.source, Source::Auto { .. }) { effective } else { None };
    // the two list rows are fractions of the cap the setting pins
    let given = match l.id {
        "query.list_share" => given.map(|c| c / LIST_SHARE_DIVISOR),
        "query.list_class" => given.map(|c| c / LIST_CLASS_DIVISOR),
        _ => given,
    };
    let value = match (given, l.value) {
        (Some(v), _) => v.to_string(),
        (None, Value::Num(v)) => v.to_string(),
        (None, Value::Text(t)) => json_str(t),
        (None, Value::Unbounded(_)) => "null".to_string(),
    };
    let bounded_by = match l.value {
        Value::Unbounded(by) if given.is_none() => json_str(by),
        _ => "null".to_string(),
    };
    let (kind, detail, setting, min, max) = match l.source {
        Source::Constant(p) => ("constant", p, None, None, None),
        Source::Setting { name, min, max } => ("setting", name, Some(name), Some(min), Some(max)),
        Source::Engine(w) => ("engine", w, None, None, None),
        Source::Derived(h) => ("derived", h, None, None, None),
        Source::Auto { setting, formula, min, max } => ("auto", formula, Some(setting), Some(min), Some(max)),
    };
    let opt = |v: Option<u64>| v.map_or("null".to_string(), |v| v.to_string());
    format!(
        "{{\"id\":{},\"area\":{},\"name\":{},\"bounds\":{},\"value\":{},\"unit\":{},\"bounded_by\":{},\"source\":{{\"kind\":{},\"detail\":{},\"setting\":{},\"min\":{},\"max\":{}}},\"changeable\":{},\"at_limit\":{},\"note\":{},\"proof\":{}}}",
        json_str(l.id),
        json_str(l.area.word()),
        json_str(l.name),
        json_str(l.bounds),
        value,
        json_str(l.unit),
        bounded_by,
        json_str(kind),
        json_str(detail),
        setting.map_or("null".to_string(), json_str),
        opt(min),
        opt(max),
        l.changeable(),
        json_str(l.at_limit),
        json_str(l.note),
        json_str(l.proof_word())
    )
}

/// The whole registry as JSON: `{"limits":[...]}`.
pub fn json() -> String {
    json_with(&|_| None)
}

/// As `json`, with the effective value of each `auto` row (by its setting's name) where `effective` knows it.
pub fn json_with(effective: &dyn Fn(&str) -> Option<u64>) -> String {
    let items: Vec<String> = ALL.iter().map(|l| limit_json_with(l, l.setting().filter(|_| matches!(l.source, Source::Auto { .. })).and_then(effective))).collect();
    format!("{{\"limits\":[{}]}}", items.join(","))
}

/// The plain-text list `wmv limits` prints.
pub fn list_text() -> String {
    let mut s = String::new();
    for area in Area::ALL {
        s.push_str(&format!("{}:\n", area.title()));
        for l in ALL.iter().filter(|l| l.area == area) {
            s.push_str(&format!("  {} ({}) = {}  [{}]\n", l.name, l.id, show_value(l), if l.changeable() { format!("setting {}", l.setting().unwrap_or("")) } else { "fixed".to_string() }));
        }
    }
    s
}

/// The most the registry can say of a limit at a glance: `name: value (what happens)`.
pub fn summary(l: &Limit) -> String {
    format!("{}: {} - {}", l.name, show_value(l), l.at_limit)
}
