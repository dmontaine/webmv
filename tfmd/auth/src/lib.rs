// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Users, roles, grants, API tokens, passwords and TOTP, kept in the system database (server
//! design section 2). Sessions (cookies) live in the `api` crate, which owns what a session holds.

pub mod adminpriv;
pub mod ai;
pub mod authz;
pub mod backups;
pub mod drills;
pub mod instrestore;
pub mod jx;
pub mod kit;
pub mod model;
pub mod oauth;
pub mod offsite;
pub mod profile;
pub mod redact;
pub mod rekey;
pub mod restores;
pub mod rights;
pub mod rotation;
mod settings_io;
mod system;
pub mod syskeys;
pub mod sysseal;
pub mod theft;
pub mod totp;

pub use adminpriv::{AdminNeed, AdminPrivilege, AdminSet};
pub use model::{normalise_scopes, refuse_scope, valid_tag,Grant, Level, ModelError, OauthRef, Principal, Right, Rights, State, Token, User, SCOPES, SERVICE_TOKEN_MAX_DAYS, ROLES, TOKEN_MAX_DAYS};
pub use system::{LAST_HOLDER, AuthError, Note, Config, ElevateError, StepUpError, System, TokenRefusal, ELEVATE_WINDOW_DEFAULT_SECS};

/// The keyspace of the API tokens in the system database.
pub fn system_tokens_ks() -> u32 {
    system::TOKENS_KS
}

/// The name of the system database inside the data directory (`system.wmv` and its siblings).
pub const SYSTEM_NAME: &str = "system";

/// True when this build has auth's test seams compiled in (the `test-hooks` feature, or auth's own tests): api's `TEST_HOOKS` includes it.
pub const TEST_HOOKS: bool = cfg!(any(test, feature = "test-hooks"));

/// True for a database or user name the system accepts: 1 to 64 characters of lower-case
/// letters, digits, `_`, `-` and `.`, starting with a letter or digit.
pub fn valid_name(n: &str) -> bool {
    // the one rule, kept with the settings registry (which checks the names of databases and providers)
    settings::valid_name(n)
}
