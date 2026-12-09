// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The OpenAPI 3.1 document, generated from the routing table.
//!
//! Every request and every answer is a NAMED schema (a route that names none, or the retired `AnyObject`, fails the
//! curation check).  The schemas are written in a small text form (`SPECS`) that `schema_of` turns into JSON Schema:
//!
//! ```text
//! {id:string, etag:string, fields:object, masked:[string], invalid:object, saved_at?:date-time|null}
//! ```
//!
//! A member is required unless its name ends in `?`; `[T]` is a list, `map<T>` an object of T by name, `(a|b)` an enum of
//! texts, `A|B` either, `decimal` and `date-time` are texts with that `format`, a capitalised word is another schema.
//! Each operation carries `x-webmv-codes` (the registry's codes it can answer), every answer carries `X-Request-Id`, and a
//! list route takes `page_size` and `cursor` and answers a `Link` header while more follows.

use crate::err::ApiResult;
use crate::routes::{path_params, Access, Route, AGENT_ROUTES, ROUTES};
use crate::Ctx;
use auth::jx::{self, Get};
use http::Response;
use std::sync::OnceLock;
use text::json::Json;

fn t(kind: &str) -> Json {
    jx::obj(vec![("type", jx::s(kind))])
}

/// The schema of the settings of one scope: a property for each setting of the registry, with its
/// type, range, delivered value and meaning (`version` too for the system's, which the GET adds).
fn settings_schema(scope: settings::Scope, version: bool) -> Json {
    let mut props: Vec<(String, Json)> = settings::defs(scope)
        .map(|d| {
            let (kind, mut extra): (&str, Vec<(&str, Json)>) = match d.ty {
                settings::Ty::CountAuto { min, max } => ("", vec![("oneOf", Json::Arr(vec![jx::obj(vec![("type", jx::s("integer")), ("minimum", jx::n(min)), ("maximum", jx::n(max))]), jx::obj(vec![("type", jx::s("string")), ("enum", Json::Arr(vec![jx::s("auto")]))])]))]),
                settings::Ty::Seconds { min, max } | settings::Ty::Count { min, max } | settings::Ty::Bytes { min, max } => ("integer", vec![("minimum", jx::n(min)), ("maximum", jx::n(max))]),
                settings::Ty::Bool => ("boolean", vec![]),
                _ => ("string", vec![]),
            };
            if !kind.is_empty() {
                extra.insert(0, ("type", jx::s(kind)));
            }
            let mut desc = d.meaning.to_string();
            desc.push_str(&format!(" Delivered: {}. Allowed: {}. Tighter: {}.", settings::docs_default(d), d.allowed(), d.tighter.word()));
            extra.push(("description", jx::s(&desc)));
            extra.push(("default", d.default_value().to_json()));
            (d.name.to_string(), jx::obj(extra))
        })
        .collect();
    if version {
        props.push(("version".to_string(), t("string")));
    }
    jx::obj(vec![("type", jx::s("object")), ("properties", Json::Obj(props)), ("required", Json::Arr(Vec::new()))])
}

fn r(name: &str) -> Json {
    jx::obj(vec![("$ref", jx::s(&format!("#/components/schemas/{}", name)))])
}

// ---- the schema text --------------------------------------------------------------------------------------------------

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
    spec: &'a str,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] as char).is_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8) {
        assert!(self.eat(c), "schema text {:?}: expected {:?} at {}", self.spec, c as char, self.i);
    }

    fn word(&mut self) -> String {
        self.ws();
        let from = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || matches!(self.s[self.i], b'_' | b'-' | b'.')) {
            self.i += 1;
        }
        assert!(self.i > from, "schema text {:?}: a word was expected at {}", self.spec, from);
        String::from_utf8_lossy(&self.s[from..self.i]).into_owned()
    }

    /// `atom ('|' atom)*`
    fn ty(&mut self) -> Json {
        let mut atoms = vec![self.atom()];
        while self.peek() == Some(b'|') {
            self.i += 1;
            atoms.push(self.atom());
        }
        if atoms.len() == 1 {
            return atoms.pop().unwrap();
        }
        let is_null = |j: &Json| matches!(j, Json::Obj(m) if m.len() == 1 && m[0].0 == "type" && m[0].1 == jx::s("null"));
        if atoms.len() == 2 && is_null(&atoms[1]) {
            let first = atoms.remove(0);
            if let Json::Obj(mut m) = first.clone() {
                // a plain typed schema becomes `type: [T, null]`; a reference is `anyOf`
                if let Some(pos) = m.iter().position(|(k, v)| k == "type" && matches!(v, Json::Str(_))) {
                    let Json::Str(k) = m[pos].1.clone() else { unreachable!() };
                    m[pos].1 = Json::Arr(vec![jx::s(&k), jx::s("null")]);
                    if m.iter().any(|(k, _)| k == "enum") {
                        if let Some((_, Json::Arr(e))) = m.iter_mut().find(|(k, _)| k == "enum") {
                            e.push(Json::Null);
                        }
                    }
                    return Json::Obj(m);
                }
            }
            return jx::obj(vec![("anyOf", Json::Arr(vec![first, t("null")]))]);
        }
        jx::obj(vec![("anyOf", Json::Arr(atoms))])
    }

    fn atom(&mut self) -> Json {
        match self.peek() {
            Some(b'{') => {
                self.i += 1;
                let mut props: Vec<(String, Json)> = Vec::new();
                let mut required: Vec<String> = Vec::new();
                while !self.eat(b'}') {
                    let name = self.word();
                    let optional = self.eat(b'?');
                    self.expect(b':');
                    let ty = self.ty();
                    self.eat(b',');
                    if !optional {
                        required.push(name.clone());
                    }
                    props.push((name, ty));
                }
                let mut out = vec![("type".to_string(), jx::s("object")), ("properties".to_string(), Json::Obj(props))];
                if !required.is_empty() {
                    out.push(("required".to_string(), Json::Arr(required.iter().map(|n| jx::s(n)).collect())));
                }
                Json::Obj(out)
            }
            Some(b'[') => {
                self.i += 1;
                let item = self.ty();
                self.expect(b']');
                jx::obj(vec![("type", jx::s("array")), ("items", item)])
            }
            Some(b'(') => {
                self.i += 1;
                // the values are texts up to `|` or `)` (one may hold a space: `run once`)
                let mut values: Vec<String> = Vec::new();
                loop {
                    self.ws();
                    let from = self.i;
                    while self.i < self.s.len() && !matches!(self.s[self.i], b'|' | b')') {
                        self.i += 1;
                    }
                    values.push(String::from_utf8_lossy(&self.s[from..self.i]).trim().to_string());
                    if !self.eat(b'|') {
                        break;
                    }
                }
                self.expect(b')');
                jx::obj(vec![("type", jx::s("string")), ("enum", jx::arr_s(values.iter().map(|v| v.as_str())))])
            }
            _ => {
                let w = self.word();
                match w.as_str() {
                    "string" | "integer" | "number" | "boolean" | "object" | "array" | "null" => t(&w),
                    "any" => Json::Obj(Vec::new()),
                    "decimal" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("decimal"))]),
                    "date-time" => jx::obj(vec![("type", jx::s("string")), ("format", jx::s("date-time"))]),
                    "map" => {
                        self.expect(b'<');
                        let v = self.ty();
                        self.expect(b'>');
                        jx::obj(vec![("type", jx::s("object")), ("additionalProperties", v)])
                    }
                    other => {
                        assert!(other.chars().next().is_some_and(|c| c.is_ascii_uppercase()), "schema text {:?}: {:?} is not a type", self.spec, other);
                        r(other)
                    }
                }
            }
        }
    }
}

/// A schema text as JSON Schema.
fn schema_of(spec: &str) -> Json {
    let mut rd = Reader { s: spec.as_bytes(), i: 0, spec };
    let j = rd.ty();
    rd.ws();
    assert_eq!(rd.i, spec.len(), "schema text {:?}: trailing text", spec);
    j
}

/// The top-level members of a request schema written as text (a union of schemas: the members of all its variants).  None for a name
/// that is not a text schema (the two settings schemas, whose members are the registry's own).
pub fn request_members(schema: &str) -> Option<Vec<String>> {
    let (_, spec) = SPECS.iter().find(|(n, _)| *n == schema)?;
    members_of_spec(spec)
}

fn members_of_spec(spec: &str) -> Option<Vec<String>> {
    let spec = spec.trim();
    if spec.starts_with('{') {
        let Json::Obj(m) = schema_of(spec) else { return None };
        match m.iter().find(|(k, _)| k == "properties") {
            Some((_, Json::Obj(p))) => Some(p.iter().map(|(k, _)| k.clone()).collect()),
            _ => None,
        }
    } else {
        let mut all = Vec::new();
        for v in spec.split('|') {
            let (_, s) = SPECS.iter().find(|(n, _)| *n == v.trim())?;
            all.extend(members_of_spec(s)?);
        }
        Some(all)
    }
}

/// The named schemas that are written as text: (name, text).  A list answer holds `items` and `next`.
const SPECS: &[(&str, &str)] = &[
    ("Health", "{status:string}"),
    ("Ready", "{status:(ready|not_ready)}"),
    ("ApiRoot", "{name:string, version:string, api:string, links:map<string>}"),
    ("Version", "{name:string, version:string, api:string}"),
    ("Whoami", "{user:string, kind:(token|session), db:string|null, role:(admin|developer|user)|null, scopes:[(read|create|update|delete|run|deploy)], rights:[(read|create|update|delete|run)], expires_at:date-time|null, gates:WhoamiGates, quotas:WhoamiQuotas, db_admin:[string], audience?:(api|mcp), client_id?:string, authorization?:string}"),
    ("WhoamiGates", "{api:boolean, api_enabled:boolean, ai:boolean, ai_enabled:boolean}"),
    ("WhoamiQuotas", "{requests_per_minute:integer, page_size_max:integer, batch_items_max:integer, record_bytes_max:integer}"),
    ("JsonRpcRequest", "{jsonrpc:(2.0), id?:string|integer, method:string, params?:object}"),
    ("JsonRpcError", "{code:integer, message:string, data?:any}"),
    ("JsonRpcResponse", "{jsonrpc:(2.0), id?:string|integer, result?:object, error?:JsonRpcError}"),
    ("ProblemCode", "{kind:(problem|oauth), code:string, status:integer, message:string, reasons?:[string]}"),
    ("Problems", "{items:[ProblemCode], next:string|null}"),
    ("SignIn", "{name:string, password:string}"),
    ("Totp", "{code?:string}"),
    ("Preferences", "{language?:string|null, locale?:string|null}"),
    ("PasswordChange", "{current:string, new:string}"),
    ("Elevate", "{admin_password:string, code:string}"),
    ("AdminPassword", "{password:string, admin_password:string}"),
    (
        "Session",
        "{state:(active|password_change|mfa_required|mfa_enrol|admin_password), user:string, role:(admin|none), db_admin:[string], admin_password_set?:boolean, elevated:boolean, expires_at?:date-time|null, csrf:string, language?:string|null, locale?:string|null, secret?:string, uri?:string, notices?:[SessionNotice]}",
    ),
    ("SessionNotice", "{code:string, text:string, at:date-time, client:string, authorization:string}"),
    ("Database", "{name:string, role:(developer|user)|null, users_read_raw:boolean}"),
    ("Databases", "{items:[Database], next:string|null}"),
    ("File", "{name:string, sensitive:boolean, encrypted:[string], rights:[(read|create|update|delete|run)]}"),
    ("Files", "{items:[File], next:string|null}"),
    ("NewFile", "{name:string, sensitive?:boolean}"),
    ("FilePatch", "{sensitive?:boolean, encrypted?:[string]}"),
    ("Record", "{id:string, etag:string, fields:object|array, masked:[string]|[integer], invalid:object, same_key?:map<any>}"),
    ("RecordWrite", "{id?:string, fields:object|array, same_key?:map<SameKeyPart>}"),
    ("SameKeyPart", "{fields:object, etag?:string}"),
    ("RecordList", "{items:[Record], next:string|null}"),
    ("Change", "{seq:integer, file:string, id:string, action:(write|delete), etag:string|null, at:date-time}"),
    ("Changes", "{items:[Change], next:string|null}"),
    ("OperationProgress", "{done:integer, total:integer|null}"),
    ("Operations", "{items:[Operation], next:string|null}"),
    ("Operation", "{id:string, kind:(job_run|index_build|bulk_run|audit_verify|deploy), state:(queued|running|succeeded|failed|cancelled), progress:OperationProgress, created_at:date-time, started_at:date-time|null, finished_at:date-time|null, result?:any, problem?:Problem}"),
    ("BatchItem","{op:(put|patch|delete), file:string, id:string, fields?:object|array, if_match?:string, if_none_match?:string}"),
    ("Batch", "{atomic?:boolean, items:[BatchItem]}"),
    ("BatchItemResult", "{index:integer, ok:boolean, status:integer, body?:Record|null, problem?:Problem}"),
    ("BatchResult", "{results:[BatchItemResult]}"),
    ("RecordsGet", "{ids:[string], fields?:[string]}"),
    ("RecordsGetResult", "{items:[Record], missing:[string]}"),
    ("FileField", "{name:string, type:string}"),
    ("FileDescription", "{name:string, fields:[FileField], sensitive:boolean, encrypted:[string]}"),
    ("LockRequest", "{file:string, id?:string, mode?:(shared|update|file), wait_seconds?:number}"),
    ("Lock", "{lock:integer, file:string, mode:string, id?:string}"),
    ("LockEntry", "{lock:integer|null, file:string, id?:string, mode:string, waiting:boolean, holder:string|null, session:string|null}"),
    ("Locks", "{items:[LockEntry], next:string|null}"),
    ("SessionEntry", "{id:string, user:string, kind:(token|cookie), client:string, created_at:date-time, last_seen_at:date-time, admin_mode:boolean, expires_at:date-time|null, locks:integer}"),
    ("Sessions", "{items:[SessionEntry], next:string|null}"),
    ("TokenRequest", "{name?:string, db:string, role:(developer|user), days?:integer, user?:string, scopes?:[(read|create|update|delete|run|deploy)]}"),
    ("Token", "{id:string, name:string, user:string, db:string, role:(developer|user), scopes:[(read|create|update|delete|run|deploy)], created_at:date-time, expires_at:date-time|null, revoked:boolean}"),
    (
        "TokenCreated",
        "{token:string, id:string, name:string, user:string, db:string, role:(developer|user), scopes:[(read|create|update|delete|run|deploy)], created_at:date-time, expires_at:date-time|null, revoked:boolean, note?:string, note_code?:string, note_params?:object}",
    ),
    ("Tokens", "{items:[Token], next:string|null}"),
    (
        "OauthClientRequest",
        "{name:string, authentication:(none|secret), flows:[(code|device)], redirect_uris?:[string], allow_localhost?:boolean, databases:[string], audiences?:[(api|mcp)], scopes?:[(read|create|update|delete|run|deploy)], device_scopes?:[(read|create|update|delete|run)], people?:[string]}",
    ),
    (
        "OauthClientPatch",
        "{flows?:[(code|device)], redirect_uris?:[string], allow_localhost?:boolean, databases?:[string], audiences?:[(api|mcp)], scopes?:[(read|create|update|delete|run|deploy)], device_scopes?:[(read|create|update|delete|run)], people?:[string], disabled?:boolean}",
    ),
    (
        "OauthClient",
        "{client_id:string, name:string, authentication:(none|secret), flows:[(code|device)], redirect_uris:[string], allow_localhost:boolean, databases:[string], audiences:[(api|mcp)], scopes:[(read|create|update|delete|run|deploy)], device_scopes:[(read|create|update|delete|run)], people:[string], disabled:boolean, created_at:date-time, created_by:string, last_used_at:date-time|null}",
    ),
    (
        "OauthClientCreated",
        "{client_id:string, name:string, authentication:(none|secret), flows:[(code|device)], redirect_uris:[string], allow_localhost:boolean, databases:[string], audiences:[(api|mcp)], scopes:[(read|create|update|delete|run|deploy)], device_scopes:[(read|create|update|delete|run)], people:[string], disabled:boolean, created_at:date-time, created_by:string, last_used_at:date-time|null, client_secret?:string, warnings:[string]}",
    ),
    ("OauthClients", "{items:[OauthClient], next:string|null}"),
    ("OauthRotateRequest", "{overlap_hours?:integer}"),
    (
        "OauthAuthorization",
        "{id:string, client_id:string, client_name:string, user:string, audience:(api|mcp), db:string, scopes:[(read|create|update|delete|run|deploy)], via:(code|device), created_at:date-time, expires_at:date-time, last_used_at:date-time|null, revoked:boolean, revoked_at:date-time|null, revoked_why:(reuse|password_reset|factor_reset|person_removed|role_lost|admin|person|client_removed)|null}",
    ),
    ("OauthAuthorizations", "{items:[OauthAuthorization], next:string|null}"),
    ("OauthRevoked", "{revoked:integer}"),
    (
        "Grant",
        "{role:(developer|user), files?:map<[(read|create|update|delete|run)]>, decrypt?:map<[string]>, os?:boolean, default_files?:[(read|create|update|delete|run)], default_programs?:[(read|create|update|delete|run)], roles?:[string], allow_lost?:boolean, promote?:boolean, step_up?:object}",
    ),
    ("RightsEffective", "{level:(developer|user), files:map<[string]>, every_other_file:[string], programs:map<[string]>, every_other_program:[string]}"),
    ("RightsItem", "{kind:(file|program|level|decrypt|os|promote), name:string, rights:[string]}"),
    ("RightsOverride", "{file:string, role:string}"),
    ("RightsLevel", "{before:string|null, after:string|null, words:string}"),
    (
        "GrantPreview",
        "{user:string, db:string, before:RightsEffective|null, after:RightsEffective|null, sources:object, missing:[object], gained:[RightsItem], lost:[RightsItem], overridden_by:[RightsOverride], level:RightsLevel, etag:string}",
    ),
    (
        "UserRights",
        "{user:string, db:string, grant:boolean, preset?:(read_only|read_write|developer|custom), effective:RightsEffective|null, sources:object, missing:[object]}",
    ),
    ("Role", "{name:string, title:string, level:(developer|user), preset:boolean, default_files:[string], default_programs:[string], files:map<[string]>, scope:string, etag?:string}"),
    ("Roles", "{items:[Role], next:string|null}"),
    ("RoleRequest", "{name?:string, title?:string, level:(developer|user), files?:map<[(read|create|update|delete|run)]>, default_files?:[string], default_programs?:[string], confirm_name?:string, step_up?:object}"),
    ("RoleReached", "{person:string, db:string, gained:[RightsItem], lost:[RightsItem]}"),
    ("RoleRemoved", "{removed:boolean, role:Role, reached:[RoleReached]}"),
    ("RolePreview","{role:Role, reached:[RoleReached], widens:boolean, in_use:boolean, needs_confirm_name:boolean}"),
    ("SayRequest", "{say:string, apply?:boolean, digest?:string, step_up?:object}"),
    ("AdminPrivilegesRequest", "{step_up?:object, privileges:[(users_admin|grants_admin|admin_grants_admin|settings_admin|keys_admin|audit_read|backup_make|backup_restore|db_create_drop|trust_admin|breakglass|agents_admin)]}"),
    ("SayShownRequest", "{method:(PUT|DELETE), path:string, body:Grant|null}"),
    (
        "SayAnswer",
        "{say:string, request:SayShownRequest, digest:string, user:string, db:string, before:RightsEffective|null, after:RightsEffective|null, sources:object, missing:[object], gained:[RightsItem], lost:[RightsItem], overridden_by:[RightsOverride], level:RightsLevel, etag:string, applied?:boolean}",
    ),
    (
        "User",
        "{name:string, display:string, state:string, role:(admin|none), totp_enrolled:boolean, admin_password_set:boolean, created_at:date-time, last_signin_at:date-time|null, ai:boolean, api:boolean, kind:(person|service), owner:string|null, unlocks_at:date-time|null, language?:string|null, locale?:string|null, grants:map<Grant>}",
    ),
    ("Users", "{items:[User], next:string|null}"),
    ("NewUser", "{name:string, display?:string, password?:string, must_change?:boolean, role?:(admin|none), admin?:boolean, service?:boolean, owner?:string, step_up?:object}"),
    ("DbAdminRequest", "{confirm_name?:string, step_up?:object}"),
    ("DbAdmin", "{user:string, databases:[string], ready:boolean}"),
    ("UserPatch", "{locked?:boolean, ai?:boolean, api?:boolean, owner?:string, password?:string, reset_password?:boolean, role?:(admin|none), reset_admin_password?:boolean, reset_totp?:boolean, step_up?:object}"),
    ("UserCreated", "{user:User, one_time_password?:string, note?:string}"),
    ("BreakGlass", "{file:string, field:string, reason:string, minutes?:integer}"),
    ("BreakGlassGranted", "{expires_at:date-time}"),
    ("SaveListRequest", "{name:string}"),
    ("Query", "{sentence?:string,tree?:object, params?:object, page_size?:integer, format?:(json|csv|text), width?:integer}"),
    ("QueryColumn", "{name:string, heading:string, type:string, many:boolean}"),
    ("QueryTotal", "{column:string, function:string, value:string}"),
    (
        "QueryResult",
        "{columns:[QueryColumn], rows:[[any]], row_count:integer, rows_held:integer, offset:integer, totals?:[QueryTotal], subtotals?:[object], warnings?:[string], heading?:string, footing?:string, sample?:integer, limited?:boolean, selected?:object, tree?:object, plan?:object, result_id?:string, expires_at?:date-time, next?:string|null}",
    ),
    ("QueryPlan", "{plan:object, tree:object}"),
    ("QuerySentenceRequest", "{tree:object}"),
    ("QuerySentence", "{sentence:string}"),
    ("Catalog", "{time_zone:string, catalog_version:integer, files:[CatalogFile], same_key_sets:[SameKeySet]}"),
    ("SameKeyMember", "{file:string, as:string, by:string}"),
    ("SameKeySet", "{name:string, members:[SameKeyMember]}"),
    ("CatalogFile", "{name:string, sensitive:boolean, defined:boolean, description?:string|null, id?:string, schema?:object, fields?:[object], relationships?:[object], groups?:[object], reverse_relationships?:[object]}"),
    ("HealthStat", "{median:integer, p95:integer, max:integer, max_id?:string|null}"),
    ("HealthGrowth", "{window_days:integer, rows_added:integer, rows_removed:integer, always_growing:boolean, judged:integer}"),
    ("GroupHealth", "{name:string, rows:HealthStat, bytes:HealthStat, growth:HealthGrowth, stale_writes:integer, level:(ok|notice|warning|serious), reason?:string, fix?:(move_group_to_file), sampled?:integer}"),
    ("FieldHealth", "{name:string, invalid:integer}"),
    ("FileHealth", "{name:string, records:integer, sampled?:integer, of?:integer, groups:[GroupHealth], fields:[FieldHealth]}"),
    ("CatalogHealth", "{files:[FileHealth]}"),
    ("ProjectNode", "{kind:string, name:string, open:string, type?:string, target?:string, routine?:string, program?:string, query?:string|null, children?:[object]}"),
    ("ProjectTree", "{db:string, version:integer, nodes:[ProjectNode]}"),
    ("ProjectUse", "{kind:(form|query|report|dashboard|program|formula), name:string, open:string, via?:string}"),
    ("ProjectUses", "{items:[ProjectUse], next:string|null, field:string, version:integer}"),
    ("DiffProject", "{files:map<string>}"),
    ("ControlDiff", "{added:[string], removed:[string], changed:[string]}"),
    ("ProjectDiff", "{files:map<ControlDiff>}"),
    ("CatalogChange", "{op:(create_file|describe_file|define_column_list|drop_column_list|define_field|alter_field|retype_field|drop_field|set_checked|set_natural|set_currency|index|build_index|timezone|set_sensitive|encrypt_fields|rename_id|define_same_key|drop_same_key|drop_same_key_member|reindex_text), file?:string}"),
    ("CatalogReport", "{ok?:boolean, file?:string, name?:string, would_invalidate?:integer, catalog_version:integer, affected_programs:[CatalogProblem]}"),
    ("CatalogProblem", "{name:string, code:string, line:integer, held:boolean, message?:string}"),
    ("BackupRequest", "{databases?:[string], all?:boolean}"),
    ("Backup", "{db:string, stamp:string, state:string, created_at:date-time, line:integer, archive_position:integer, records:integer, security:(sealed|open|unknown), bytes:integer, abandoned:boolean}"),
    ("Backups", "{items:[Backup], next:string|null}"),
    ("BackupStatus", "{schedule:object, databases:[object], health:[object], last_drill:object|null}"),
    ("RestoreRequest", "{db:string, to?:string, before?:integer, latest?:boolean, backup?:string, as?:string}"),
    ("Restore", "{db:string, as:string|null, state:(prepared|copied), restore_id:string|null, expires_at:date-time|null, backup:string, line:integer, records:integer, last_transaction:integer, lost_after:integer, instant_utc:date-time, instant_local:date-time, replaced:string|null, erasure_ledger:object, bytes:integer}"),
    ("RestoreSwapRequest", "{db:string, exactly?:boolean}"),
    ("RestoreSwap", "{db:string, restore_id:string, state:(swapped), backup:string, instant_utc:date-time, instant_local:date-time, last_transaction:integer, lost_after:integer, abandoned:object, kept:string, line:object, line_base:string|null}"),
    ("AuditVerify", "{ok:boolean, entries:integer, head:string, archive_frames:integer, verified_at:date-time}"),
    (
        "Suggestion",
        "{kind?:(same_key), files?:[string], samples?:[string], file?:string, field?:string, position?:integer, target?:string, by?:string|[string], match_rate:number, values?:integer, matched?:integer, distinct_values?:integer, sample_matching?:[string], sample_not_found?:[string], proposed_reverse_name?:string, command?:string, applied?:boolean}",
    ),
    ("Suggestions", "{items:[Suggestion], next:string|null, notes:[string], applied:boolean}"),
    ("SavedList", "{name:string, owner:string, file:string, count:integer, created_at:date-time}"),
    ("SavedLists", "{items:[SavedList], next:string|null}"),
    (
        "AuditEntry",
        "{seq:integer, at:date-time, actor:string, client:string, session:integer, file:string|null, id:string, fields:[string], action:string, outcome:(success|denied|failed), detail?:string, code?:string, params?:object, before?:object|string, after?:object|string}",
    ),
    ("AuditList", "{items:[AuditEntry], next:string|null}"),
    ("Deploy", "{programs:map<string>, files?:map<string>}"),
    ("Diagnostic", "{file:string, line:integer, column:integer, code:string, severity:(error|warning|lint), message:string, fix?:any, control?:string}"),
    ("CheckProject", "{kind:(project), programs?:map<string>, files?:map<string>, file?:string, text?:string, resolve?:boolean}"),
    ("CheckBasic", "{kind:(basic), source:string, name?:string, seq?:any}"),
    ("CheckCatalog", "{kind:(catalog), file:string}"),
    ("CheckReport", "{kind:(report), report:object|string, queries?:object}"),
    ("Check", "CheckProject|CheckBasic|CheckCatalog|CheckReport"),
    ("ProjectCheckResult", "{kind:(project), ok:boolean, errors?:integer, warnings?:integer, diagnostics:[Diagnostic], forms?:[object]}"),
    ("BasicCheckResult", "{kind:(basic), seq?:any, cached:boolean, diagnostics:[Diagnostic]}"),
    (
        "CatalogCheckResult",
        "{kind:(catalog), file:string, records:integer, violations:integer, fields:[{field:string, counts:map<integer>}], examples?:[string], notes?:[string]}",
    ),
    ("ReportProblem", "{code:string, at:[string], where:string, message:string, fix:string|null, warning:boolean}"),
    ("ReportCheckResult", "{kind?:(report), ok:boolean, problems:[ReportProblem]}"),
    ("CheckResult", "ProjectCheckResult|BasicCheckResult|CatalogCheckResult|ReportCheckResult"),
    ("Deployment", "{version:integer, state:(live|candidate|previous|superseded), live:boolean, created_at:date-time, by:string, programs:integer, files:integer, digest:string, promoted_at:date-time|null, promoted_by:string|null}"),
    ("Deployments", "{items:[Deployment], next:string|null, live:integer|null, latest:integer, keep:integer}"),
    ("DeploymentFile", "{kind:string, name:string, path:string, digest:string, text?:string}"),
    ("DeploymentDetail", "{deployment:Deployment, programs:[Program], files:[DeploymentFile], forms:[object], catalog_problems:[CatalogProblem]}"),
    (
        "Promoted",
        "{from:integer|null, to:integer, state:string, changes:{added:[string], removed:[string], changed:[string], apps?:[object]}}",
    ),
    ("ProgramParam", "{name:string, type:string|null, direction:(in|out|inout)}"),
    (
        "Program",
        "{name:string, kind:string, api:boolean, signature?:string, digest:string, bytes?:integer, runs_as:string|null, trusted?:boolean, trust?:Trust|null, params?:[ProgramParam], source?:string, version?:integer}",
    ),
    ("Programs", "{items:[Program], next:string|null, version:integer, problems?:[string]}"),
    (
        "Deployed",
        "{version:integer, state:(candidate), live:integer|null, digest:string, programs:[Program], files:[string], forms:[string], warnings?:[string], diagnostics?:[Diagnostic], promote:{method:string, path:string}}",
    ),
    ("TrustOsPath", "{path:string, change?:boolean}"),
    ("TrustRequest", "{digest:string, definer?:boolean, os?:[string|TrustOsPath]}"),
    ("Trust", "{name:string, digest:string, definer:boolean, os:[string], os_change:[string], trusted_by:string, trusted_at:date-time, current:boolean, compiles?:boolean, problem?:string|null}"),
    ("TrustList", "{items:[Trust], next:string|null}"),
    ("CallLimits", "{time_seconds?:number, output_bytes?:integer, memory_bytes?:integer, call_depth?:integer}"),
    ("CallRequest", "{args?:object, limits?:CallLimits}"),
    ("CallResult", "{out:object, output:string}"),
    ("JobSchedule", "{kind:(spec|manual|every|daily), text?:string, every_seconds?:number, at?:string}"),
    ("NewJob", "{id:string, program:string, args?:[string], schedule?:string|object, time_seconds?:number, output_bytes?:integer, missed?:(skip|run once), retries?:integer, retry_wait_seconds?:number}"),
    ("JobPolicy", "{missed:(skip|run once), retries:integer, retry_wait_seconds:number, attempt:integer}"),
    ("JobNextRun", "{at:date-time, local:string}"),
    (
        "Job",
        "{id:string, program:string, args:[string], owner:string, schedule:JobSchedule, schedule_text?:string, time_seconds:number|null, output_bytes:integer|null, created_at:date-time, next_at:date-time|null, last_run_at:date-time|null, running:boolean, timezone?:string, next_runs?:[JobNextRun], policy:JobPolicy, run_right_missing?:boolean}",
    ),
    ("Jobs", "{items:[Job], next:string|null}"),
    (
        "JobRun",
        "{n:integer, job:string, program:string, started_at:date-time, finished_at:date-time|null, status:(ok|error|timeout|skipped), attempt:integer, trigger:string, actor:string, output?:string, error?:object}",
    ),
    ("JobRuns", "{items:[JobRun], next:string|null}"),
    ("JobNext", "{items:[JobNextRun], next:string|null, job:string, schedule_text:string, timezone:string}"),
    ("ReportParam", "{name:string, type:string, label:string|null, required:boolean, default:any}"),
    ("ReportEntry", "{name:string, title:string|null, params:[ReportParam]}"),
    ("ReportList", "{items:[ReportEntry], next:string|null, version:integer}"),
    ("ReportDetail", "{name:string, version:integer, title:string|null, params:[ReportParam], file:object}"),
    ("AppReportDetail", "{name:string, label:string, scope_form:string|null, title:string|null, params:[ReportParam]}"),
    ("ReportRun", "{params?:object, format?:(html|text|csv|pdf), width?:integer, lines?:integer, locale?:string}"),
    ("ReportPrint", "{printer:string, copies?:integer, duplex?:boolean, params?:object}"),
    ("PrintResult", "{printer:string, job:integer, pages:integer, copies:integer, two_sided:boolean, state:string, detail:string, notes:[string]}"),
    ("PrintJobState", "{printer:string, job:integer, state:string, detail:string, finished:boolean}"),
    ("PrinterName", "{name:string}"),
    ("Printers", "{enabled:boolean, items:[PrinterName], next:string|null}"),
    ("AdminPrinter", "{queue:string, name:string}"),
    ("PrinterList", "{printers:[AdminPrinter]}"),
    ("AdminPrinters", "{enabled:boolean, items:[AdminPrinter], next:string|null}"),
    ("AppEntry", "{name:string, title:string}"),
    ("Apps", "{items:[AppEntry], next:string|null}"),
    ("AppMenuEntry", "{label:string, form?:string, resolved?:object, report?:string, query?:string, dashboard?:string, tiles?:[object], refresh_seconds?:integer|null, scope_form?:string|null, title?:string|null, params?:[any]}"),
    ("App", "{name:string, title:string|null, version:integer, menu:[AppMenuEntry]}"),
    ("AudienceRequest", "{roles?:[(user|developer)], people?:[string]}"),
    ("Audience", "{roles:[string], people:[string], set_by:string|null, set_at:date-time|null, reaches?:object}"),
    ("AppRecordWrite", "{id?:string, fields:object}"),
    (
        "AppRecord",
        "{id:string, etag:string, fields:object, masked:[string], invalid:object, saved_at?:date-time|null, saved_by?:string|null, loaded?:object}",
    ),
    ("AppRecords", "{items:[AppRecord], next:string|null}"),
    ("AppBatchRow", "{id:string, fields?:object, if_match?:string, if_none_match?:string, create?:boolean}"),
    ("AppBatch", "{atomic?:boolean, records:[AppBatchRow]}"),
    ("AppBatchItem", "{index:integer, id:string, status:integer, etag?:string, code?:string, detail?:string}"),
    ("AppBatchResult", "{atomic:boolean, results:[AppBatchItem]}"),
    ("LookupItem", "{id:string, title:string|null}"),
    ("AppLookup", "{items:[LookupItem], next:string|null}"),
    ("AppQueryRun", "{params?:object, page_size?:integer}"),
    ("SavedQueryRun", "{params?:object, page_size?:integer, format?:(json|csv|text), width?:integer}"),
    ("TableSort", "{field:string, desc?:boolean, natural?:boolean}"),
    ("TableFilter", "{field:string, op:(equals|range|contains|starts_with|empty|not_empty|in), value?:string, from?:string, to?:string, values?:[string]}"),
    (
        "TableQuery",
        "{sort?:[TableSort], filters?:[TableFilter], q?:string, page_size?:integer, offset?:integer, cursor?:string, direction?:(next|prev), seek?:{value:string}, ids?:[string], held?:string, anchor?:string, cap?:integer, hold?:boolean, totals?:[{field?:string, fn:(count|sum|mean|min|max)}], break?:string}",
    ),
    ("TableCount", "{kind:(exact|capped|unknown), value:integer|null, cap:integer}"),
    ("TableHeld", "{id:string, expires_at:date-time}"),
    (
        "TableResult",
        "{items:[AppRecord], mode:string, offset:integer|null, next:string|null, prev:string|null, held:TableHeld|null, reanchored:any, changed:boolean, totals:any, breaks:any, count?:TableCount, missing?:[string]}",
    ),
    ("TableDistinct", "{field:string, filters?:[TableFilter], q?:string, page_size?:integer}"),
    ("TableDistinctItem", "{value:string|null, count:integer|null}"),
    ("TableDistinctResult", "{field:string, items:[TableDistinctItem], next:string|null, capped:boolean, too_many:boolean, limit:integer}"),
    ("TableHeldPage", "{items:[AppRecord], next:string|null, offset:integer, count:TableCount, changed:boolean}"),
    ("TableLayout", "{columns?:[string], widths?:map<integer>, frozen?:integer}"),
    ("TableLayoutAnswer", "{layout:TableLayout|null}"),
    ("TableView", "{title:string, scope?:(person|app), sort?:[TableSort], filters?:[TableFilter], q?:string, columns?:[string]}"),
    ("TableViewStored", "{name:string, title:string, scope:(person|app), sort:[TableSort], filters:[TableFilter], q?:string, columns:[string]}"),
    ("TableViews", "{items:[TableViewStored], next:string|null, can_save_for_app:boolean}"),
    ("BulkSet", "{field:string, value:any}"),
    ("BulkRow", "{id:string, fields:object, if_match?:string}"),
    ("BulkPlanRequest", "{file:string, where?:string, set?:[BulkSet], rows?:[BulkRow]}"),
    ("BulkSample", "{id:string, before:object, after:object}"),
    ("BulkPlan", "{plan:string, file:string, mode?:(rows), selected:integer, conflicts?:[object], max:integer, selection_digest:string, expires_at:date-time, sample:[BulkSample]}"),
    ("BulkRun", "{undo:string, selected:integer, changed:integer, conflicts:[object], rejected:[object], undo_expires_at:date-time, cancelled?:boolean}"),
    ("BulkUndo", "{undo:string, restored:integer, conflicts:[object], rejected:[object]}"),
    (
        "AgentApproval",
        "{id:string, state:(pending|approved|done|failed|rejected|expired), tool:string, db:string, person:string, token:string, client:string, client_verified:boolean, request:{method:string, path:string, body_digest:string}, description:string, description_code:string|null, description_params:any, created_at:date-time, expires_at:date-time, decided_by:string|null, decided_at:date-time|null, result:any}",
    ),
    ("AgentApprovals", "{items:[AgentApproval], next:string|null, now_at:date-time}"),
    ("ApprovalBatchRequest", "{action:(approve|reject), ids:[string]}"),
    ("ApprovalBatchItem", "{id:string, ok:boolean, approval?:AgentApproval, status?:integer, code?:string, detail?:string}"),
    ("ApprovalBatchResult", "{action:string, results:[ApprovalBatchItem]}"),
    (
        "Setting",
        "{name:string, scope:(system|database), type:string, min?:integer|null, max?:integer|null, default:any, tighter:string, audited_value?:boolean, meaning:string, allowed?:string}",
    ),
    ("SettingsRegistry", "{items:[Setting], next:string|null}"),
    (
        "LimitRow",
        "{id:string, area:string, name:string, bounds:string, value:any, unit:string, bounded_by:string|null, source:{kind:(constant|setting|engine|derived), detail:string, setting:string|null, min:integer|null, max:integer|null}, changeable:boolean, at_limit:string, note:string|null, proof:string|null}",
    ),
    ("Limits", "{items:[LimitRow], next:string|null}"),
    ("AiKey", "{set:boolean, last4:string|null}"),
    ("AiEgress", "{base:string, path_prefix:string, caddy_route:string}"),
    (
        "AiProvider",
        "{name:string, kind:string, address:string, model:string, processed:string, training:string, scope:string, outside_machine:boolean, key:AiKey, updated_at:date-time|null, egress:AiEgress|null}",
    ),
    ("AiLimit", "{value:integer, default:integer, min:integer, max:integer}"),
    (
        "AiLimits",
        "{tokens_per_day:AiLimit, request_bytes:AiLimit, reply_bytes:AiLimit, timeout_seconds:AiLimit, max_answer_tokens:AiLimit, check_rounds:AiLimit, egress_base:{value:string, default:string}}",
    ),
    ("AiLimitsPatch", "{tokens_per_day?:integer, request_bytes?:integer, reply_bytes?:integer, timeout_seconds?:integer, max_answer_tokens?:integer, check_rounds?:integer, egress_base?:string}"),
    ("AiProviders", "{items:[AiProvider], next:string|null, limits:AiLimits}"),
    ("AiProviderRequest", "{kind:(anthropic|openai|ollama), address?:string, model:string, key?:string|null, processed?:string, training?:string}"),
    ("AiStanding", "{text:string, custom:boolean, max_chars:integer, length:integer, default_length?:integer}"),
    ("AiStandingRequest", "{text:string}"),
    ("AiDbSettings", "{enabled:boolean, provider:string|null, sensitive:boolean, provider_outside_machine:boolean|null, allow_outside:boolean, refused_for_sensitive:boolean}"),
    ("AiDbSettingsPatch", "{enabled?:boolean, provider?:string|null, allow_outside?:boolean}"),
    ("AiReason", "{code:string, text:string, limit?:string}"),
    ("AiProviderTerms", "{name:string, kind?:string, model:string, scope?:string, processed:string, training:string}"),
    (
        "AiStatus",
        "{available:boolean, reasons:[AiReason], provider:AiProviderTerms|null, sensitive:boolean, features:{ask:boolean, explain:boolean, basic:boolean}, usage:{tokens_today:integer, tokens_per_day:integer}, limits:{request_bytes:integer, reply_bytes:integer, timeout_seconds:integer, max_answer_tokens:integer, check_rounds:integer}, standing_text:string}",
    ),
    ("AiUsage", "{tokens:integer, calls:integer, tokens_today:integer, tokens_per_day:integer}"),
    ("AiAskRequest", "{question:string, preview?:boolean}"),
    (
        "AiPreview",
        "{preview:boolean, feature:string, provider:AiProviderTerms, instruction:string, question:string, bytes:integer, estimated_tokens:integer, request_bytes_limit:integer, standing_text:string}",
    ),
    (
        "AiAsk",
        "{feature:(ask), valid:boolean, tree?:object|null, sentence?:string, problem?:string, rounds:integer, run?:string, usage:AiUsage, provider:AiProviderTerms}",
    ),
    ("AiExplainRequest", "{question:string, material?:string, preview?:boolean}"),
    ("AiExplain", "{feature:(explain), answer:string, usage:AiUsage, provider:AiProviderTerms}"),
    ("AiBasicRequest", "{request:string, source?:string, name?:string, preview?:boolean}"),
    ("AiBasic", "{feature:(basic), code:string, clean:boolean, diagnostics:[object], rounds:integer, diff:string|null, saved:boolean, usage:AiUsage, provider:AiProviderTerms}"),
    (
        "GrantedDatabase",
        "{name:string, role:(developer|user), files:object, narrowing:string|null, decrypt:object, os:boolean, effective:RightsEffective, sources:object, missing:[object], users_read_raw:boolean, apps_enabled:boolean, ai_enabled:boolean, api_enabled:boolean}",
    ),
    (
        "MyAccess",
        "{user:string, display:string, role:(admin|none), admin_password_set:boolean, totp_enrolled:boolean, elevated:boolean, expires_at:date-time|null, ai:boolean, api:boolean, kind:(person|service), language:string|null, locale:string|null, report_locale:string, last_signin_at:date-time|null, databases:[GrantedDatabase]}",
    ),
    ("GrantTarget", "{name:string, encrypted:[string]}"),
    ("GrantTargets", "{db:string, items:[GrantTarget], next:string|null}"),
];

/// A sentence for the schemas that need one (the rest are plain).
const NOTES: &[(&str, &str)] = &[
    ("Record", "A record of a file, fields by field name: a text, a list of texts for a list field, a list of row objects for a group, a decimal as its canonical text at the field's scale. `masked` names the fields shown as ***; `invalid` holds the original text of a stored value that does not fit its type (shown null). The raw view (?view=raw) shows the positional form: `fields` is a list and `masked` holds positions."),
    ("RecordWrite", "The fields to write, by field name (an `id`, when given, must equal the path's). Preconditions are the If-Match and If-None-Match headers, never members of the body."),
    ("Decimal", "A decimal number as its canonical text: no grouping, a point, a leading minus."),
    ("QueryResult", "The rows of a query. A decimal cell is its canonical text at the column's scale; an integer cell is a number; a list cell is a list. A held answer carries `result_id`, `expires_at` and `next`, the cursor of the page after."),
    ("DiffProject", "The body of POST /dbs/{db}/project/diff: the project files to compare with the live version, by path (forms/NAME.form.json, fragments/NAME.fragment.json), each as its text."),
    ("ProjectDiff", "For each file sent, the ids of the controls added, removed and changed against the live version. A control moved to another parent or order is changed. Files without controls answer three empty lists."),
    ("Check", "The body of POST /dbs/{db}/check: `kind` says which check, and the other members are that check's own."),
    ("CheckResult", "The answer of a check: it carries the `kind` that was asked."),
    ("Trust", "The trust given to one program: the digest of the source it covers, whether it holds definer rights, and the paths it may read (`os`) and change (`os_change`) outside the database."),
    ("Problem", "An RFC 9457 problem document with a stable `code` (the registry, GET /problems). `instance` is the request id; the 403 `permission.denied` carries `reason` and, for a closed switch, `gate`. Locations are members of their own (`field`, `file`, `index`, `position`...)."),
    ("Limits", "The limits of the system, whole unless page_size or cursor is sent."),
];

/// The members every problem document has.
fn problem_properties() -> Json {
    jx::obj(vec![
        ("type", t("string")),
        ("title", t("string")),
        ("status", t("integer")),
        ("code", t("string")),
        ("detail", t("string")),
        ("instance", jx::obj(vec![("type", jx::s("string")), ("description", jx::s("The request id: the X-Request-Id of the answer."))])),
        ("pointer", jx::obj(vec![("type", jx::s("string")), ("description", jx::s("A JSON Pointer to the part of the request body that is at fault (a batch's failing item: /items/N)."))])),
        ("reason", jx::obj(vec![("type", jx::s("string")), ("enum", jx::arr_s(crate::registry::REASONS.iter().copied())), ("description", jx::s("Only on permission.denied: why the answer is a refusal."))])),
        ("gate", jx::obj(vec![("type", jx::s("string")), ("description", jx::s("Only with reason gate: the switch that is closed (ai, ai_enabled, api, api_enabled, apps_enabled, users_read_raw)."))])),
    ])
}

fn schemas() -> Json {
    let mut out: Vec<(String, Json)> = Vec::new();
    // The Problem union: the base (every problem), and the subtypes that carry more, told apart by `code`.
    let subtype = |extra: Vec<(&str, Json)>, codes: &[&str], required: &[&str]| {
        let mut props: Vec<(&str, Json)> = vec![("code", jx::obj(vec![("enum", jx::arr_s(codes.iter().copied()))]))];
        props.extend(extra);
        let own = jx::obj(vec![("type", jx::s("object")), ("properties", jx::obj(props)), ("required", jx::arr_s(required.iter().copied()))]);
        jx::obj(vec![("allOf", Json::Arr(vec![r("ProblemBase"), own]))])
    };
    out.push((
        "RecordConflictProblem".into(),
        subtype(vec![("current", r("Record")), ("etag", t("string"))], &["record.conflict"], &["code"]),
    ));
    out.push((
        "DiagnosticsProblem".into(),
        subtype(vec![("count", t("integer")), ("diagnostics", jx::obj(vec![("type", jx::s("array")), ("items", t("object"))]))], &["deploy.compile_errors", "deploy.project_errors", "deploy.invalid"], &["code", "diagnostics"]),
    ));
    out.push((
        "BreaksProblem".into(),
        subtype(vec![("count", t("integer")), ("breaks", jx::obj(vec![("type", jx::s("array")), ("items", t("object"))]))], &["catalog.breaks_live", "deployment.stale"], &["code", "breaks"]),
    ));
    out.push((
        "Problem".into(),
        jx::obj(vec![
            ("description", jx::s("A problem: the base members every problem has, and one of the subtypes that carry more, told apart by `code` (record.conflict has `current` and `etag`; the deploy codes have `diagnostics`; catalog.breaks_live and deployment.stale have `breaks`).")),
            ("oneOf", Json::Arr(vec![r("RecordConflictProblem"), r("DiagnosticsProblem"), r("BreaksProblem"), r("ProblemBase")])),
            (
                "discriminator",
                jx::obj(vec![
                    ("propertyName", jx::s("code")),
                    (
                        "mapping",
                        jx::obj(vec![
                            ("record.conflict", jx::s("#/components/schemas/RecordConflictProblem")),
                            ("deploy.compile_errors", jx::s("#/components/schemas/DiagnosticsProblem")),
                            ("deploy.project_errors", jx::s("#/components/schemas/DiagnosticsProblem")),
                            ("deploy.invalid", jx::s("#/components/schemas/DiagnosticsProblem")),
                            ("catalog.breaks_live", jx::s("#/components/schemas/BreaksProblem")),
                            ("deployment.stale", jx::s("#/components/schemas/BreaksProblem")),
                        ]),
                    ),
                ]),
            ),
            // the members every problem has (the base's, repeated so a reader of this schema alone sees them)
            ("type", jx::s("object")),
            ("properties", problem_properties()),
            ("required", jx::arr_s(["type", "title", "status", "code", "detail", "instance"])),
            ("additionalProperties", jx::b(true)),
        ]),
    ));
    out.push((
        "ProblemBase".into(),
        jx::obj(vec![
            ("type", jx::s("object")),
            ("description", jx::s(NOTES.iter().find(|(n, _)| *n == "Problem").map_or("", |(_, d)| d))),
            ("properties", problem_properties()),
            ("required", jx::arr_s(["type", "title", "status", "code", "detail", "instance"])),
            ("additionalProperties", jx::b(true)),
        ]),
    ));
    out.push(("Decimal".into(), jx::obj(vec![("type", jx::s("string")), ("format", jx::s("decimal")), ("description", jx::s(NOTES.iter().find(|(n, _)| *n == "Decimal").map_or("", |(_, d)| d)))])));
    out.push(("SystemSettings".into(), settings_schema(settings::Scope::System, true)));
    out.push(("DbSettings".into(), settings_schema(settings::Scope::Database, false)));
    for (name, spec) in SPECS {
        let mut j = schema_of(spec);
        if let Some((_, d)) = NOTES.iter().find(|(n, _)| n == name) {
            match &mut j {
                Json::Obj(m) => m.push(("description".into(), jx::s(d))),
                other => *other = jx::obj(vec![("description", jx::s(d)), ("allOf", Json::Arr(vec![other.clone()]))]),
            }
        }
        out.push((name.to_string(), j));
    }
    // bounded lists: at most 1,000 ids to get, at most 1,000 items in a batch
    for (name, prop) in [("RecordsGet", "ids"), ("Batch", "items")] {
        if let Some((_, Json::Obj(m))) = out.iter_mut().find(|(n, _)| n == name) {
            if let Some((_, Json::Obj(props))) = m.iter_mut().find(|(k, _)| k == "properties") {
                if let Some((_, Json::Obj(p))) = props.iter_mut().find(|(k, _)| k == prop) {
                    p.push(("minItems".into(), jx::n(1)));
                    p.push(("maxItems".into(), jx::n(1000)));
                }
            }
        }
    }
    // The discriminated unions: the schema named stays the name every route uses, and becomes a `oneOf` of one variant for
    // each value of the member that tells them apart (`discriminator`); the plain object is the variants' common base.
    for (name, prop, values) in UNIONS {
        let Some(at) = out.iter().position(|(n, _)| n == name) else { continue };
        let base = out[at].1.clone();
        let base_name = format!("{}Base", name);
        let mut variants = Vec::new();
        let mut mapping = Vec::new();
        for v in *values {
            let vname = format!("{}{}", name, v.split('_').map(|w| w[..1].to_ascii_uppercase() + &w[1..]).collect::<String>());
            let own = jx::obj(vec![("type", jx::s("object")), ("properties", jx::obj(vec![(prop, jx::obj(vec![("enum", jx::arr_s([*v]))]))])), ("required", jx::arr_s([*prop]))]);
            out.push((vname.clone(), jx::obj(vec![("allOf", Json::Arr(vec![r(&base_name), own]))])));
            variants.push(r(&vname));
            mapping.push((v.to_string(), jx::s(&format!("#/components/schemas/{}", vname))));
        }
        let desc = match &base {
            Json::Obj(m) => m.iter().find(|(k, _)| k == "description").map(|(_, v)| v.clone()),
            _ => None,
        };
        let mut union = vec![("oneOf", Json::Arr(variants)), ("discriminator", jx::obj(vec![("propertyName", jx::s(prop)), ("mapping", Json::Obj(mapping))]))];
        if let Some(d) = desc {
            union.push(("description", d));
        }
        out[at].1 = jx::obj(union);
        out.push((base_name, base));
    }
    Json::Obj(out)
}

/// Schemas that are unions: (name, the member that tells the variants apart, its values).
const UNIONS: &[(&str, &str, &[&str])] = &[
    ("BatchItem", "op", &["put", "patch", "delete"]),
    ("CatalogChange", "op", &["create_file", "describe_file", "define_column_list", "drop_column_list", "define_field", "alter_field", "retype_field", "drop_field", "set_checked", "set_natural", "set_currency", "index", "build_index", "timezone", "set_sensitive", "encrypt_fields", "rename_id", "define_same_key", "drop_same_key", "drop_same_key_member", "reindex_text"]),
    ("Session", "state", &["active", "password_change", "mfa_required", "mfa_enrol", "admin_password"]),
];

// ---- the routes -------------------------------------------------------------------------------------------------------

fn parameter(name: &str, place: &str, required: bool, description: &str) -> Json {
    jx::obj(vec![("name", jx::s(name)), ("in", jx::s(place)), ("required", jx::b(required)), ("description", jx::s(description)), ("schema", t("string"))])
}

fn typed_parameter(name: &str, description: &str, schema: Json) -> Json {
    jx::obj(vec![("name", jx::s(name)), ("in", jx::s("query")), ("required", jx::b(false)), ("description", jx::s(description)), ("schema", schema)])
}

fn content(schema: &str, all: &Json) -> Json {
    jx::obj(vec![("application/json", jx::obj(vec![("schema", r(schema)), ("example", example_of(schema, all))]))])
}

/// Whether a named schema is a list answer: it holds `items` and `next`.
pub fn is_list_schema(name: &str) -> bool {
    SPECS.iter().any(|(n, spec)| *n == name && spec.contains("items:[") && spec.contains("next:"))
}

/// The paging parameters of a list route, unless the route has its own of that name.
fn paging_parameters(route: &Route) -> Vec<Json> {
    let mut out = Vec::new();
    if !route.query.iter().any(|(n, _)| *n == "page_size") {
        out.push(jx::obj(vec![("$ref", jx::s("#/components/parameters/PageSize"))]));
    }
    if !route.query.iter().any(|(n, _)| *n == "cursor") {
        out.push(jx::obj(vec![("$ref", jx::s("#/components/parameters/Cursor"))]));
    }
    out
}

/// The paging parameters every list route shares (`components.parameters`).
fn shared_parameters() -> Json {
    jx::obj(vec![
        (
            "PageSize",
            typed_parameter(
                "page_size",
                "How many items in the page: 1 to 1000, 100 when left out; more is refused, never cut.",
                jx::obj(vec![("type", jx::s("integer")), ("minimum", jx::n(1)), ("maximum", jx::n(1000)), ("default", jx::n(100))]),
            ),
        ),
        ("Cursor", typed_parameter("cursor", "The `next` of the previous page: the page after it. Opaque; leave it out for the first page.", t("string"))),
    ])
}

/// The operation ids of the routes an AI agent may call (the read tools of MCP are these routes: the tool's name is the id in snake case).
pub const AGENT_CALLABLE: &[&str] = &["listDatabases", "getCatalog", "getCatalogHealth", "getProjectTree", "getProjectUses", "diffProject", "listFiles", "getRecord", "listRecords", "runQuery", "explainQuery", "getQueryResult", "listPrograms", "getProgram", "check"];

/// An operation id in snake case (`getQueryResult` is `get_query_result`): the name of its MCP tool.
pub fn snake_case(id: &str) -> String {
    let mut out = String::new();
    for (i, c) in id.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The scope a route's operation needs, as `x-webmv-scope` says it (a batch needs the scope of each item; `update` is the commonest).
fn scope_mark(route: &Route) -> &'static str {
    if route.id == "batch" {
        "update"
    } else {
        crate::routes::scope_of(route)
    }
}

fn header_def(description: &str) -> Json {
    jx::obj(vec![("description", jx::s(description)), ("schema", t("string"))])
}

/// The codes a route answers, exactly: the generic ones of its kind (the sign-in codes of a route that needs one, the one 403, a
/// 400 when it takes input, the missing database or file of its path, the rate limit, an internal failure) and the ones the
/// table `route_codes::specific` gives for its id.  Sorted by status and code, without repeats.
pub fn route_codes(route: &Route) -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = Vec::new();
    let signed_in = !matches!(route.access, Access::Public | Access::Anonymous);
    if signed_in {
        codes.extend(["auth.required", "auth.token_invalid", "permission.denied"]);
        if route.method != "GET" && route.path != "/mcp" {
            codes.push("auth.csrf");
        }
        if route.access == Access::Pending {
            codes.extend(["auth.password_change_required", "auth.mfa_required", "auth.mfa_enrol_required", "auth.admin_password_required"]);
        }
    }
    if route.request.is_some() || !route.query.is_empty() || route.method == "GET" && route.access != Access::Public {
        codes.push("request.invalid");
    }
    if route.request.is_some() {
        codes.push("request.unsupported_media_type");
    }
    if route.id == "listRecords" {
        codes.push("request.not_acceptable");
    }
    if crate::idempotency::takes_key(route) {
        codes.push("idempotency.mismatch");
    }
    if route.path.contains("{db}") {
        codes.push("db.not_found");
    }
    if route.path.contains("{file}") {
        codes.push("file.not_found");
    }
    codes.extend(["rate.limited", "server.internal"]);
    codes.extend(crate::route_codes::specific(route.id).iter().copied());
    codes.sort_by_key(|c| (crate::registry::find(c).map_or(999, |p| p.status), *c));
    codes.dedup();
    codes
}

fn problem_response(description: &str, retry_after: bool) -> Json {
    let mut headers = vec![("X-Request-Id", header_def("The id of this request; the problem's `instance`."))];
    if retry_after {
        headers.push(("Retry-After", header_def("Seconds to wait before the request is sent again.")));
    }
    jx::obj(vec![("description", jx::s(description)), ("headers", jx::obj(headers)), ("content", jx::obj(vec![("application/problem+json", jx::obj(vec![("schema", r("Problem")), ("example", problem_example())]))]))])
}

/// The tags: (name, what the group is), declared at the top of the document.
pub const TAGS: &[(&str, &str)] = &[
    ("Doorway", "The entry points that need no sign-in or say who you are: the root document, the version, health, whoami, the OpenAPI description and the problem catalogue."),
    ("Sessions and tokens", "Signing in and out, the second factor, admin mode, the person's preferences and API tokens."),
    ("Users and grants", "People, their roles and what each may reach (an administrator's)."),
    ("Settings and limits", "The settings of the system and of each database, and the limits of the build."),
    ("Audit", "The audit trail, its verification and break-glass access to an encrypted field."),
    ("Server administration", "Sessions of the server and other administration."),
    ("Databases and files", "The databases a caller may use and the files of a database."),
    ("Records", "Reading and writing records, batches, the change feed and exports."),
    ("Locks", "Record and file locks."),
    ("Queries", "Running queries, held results and saved lists."),
    ("Catalog", "The catalog of files and fields and its changes."),
    ("Projects and programs", "Deployments, programs, trust, calls, checks and the project's schemas."),
    ("Jobs", "Scheduled and manual runs of programs."),
    ("Reports and printing", "Reports and printing them on a server printer."),
    ("Apps and forms", "Published applications, their forms and tables."),
    ("Bulk update", "Planning, running and undoing a change of many records."),
    ("Agent approvals", "An AI agent's acts that wait for a person to approve them."),
    ("Operations", "Long work asked for with Prefer: respond-async, its progress and cancel."),
    ("AI helper", "The built-in AI helper and its configuration."),
    ("Agent door", "The Model Context Protocol endpoint and llms.txt."),
    ("Signing in for apps", "OAuth: the apps allowed to sign people in, and what people have agreed to give them. Off as delivered; the sign-in pages themselves are outside /api/v1 (docs/oauth.md)."),
];

/// The tag of a route: the group of the API it belongs to (one of `TAGS`).
pub fn tag_of(route: &Route) -> &'static str {
    let p = route.path;
    if matches!(route.id, "apiRoot" | "version" | "ready" | "health" | "whoami" | "openapi" | "problems") {
        "Doorway"
    } else if p == "/mcp" || p == "/llms.txt" {
        "Agent door"
    } else if p.starts_with("/system/oauth") || p.starts_with("/system/session/authorizations") {
        "Signing in for apps"
    } else if p.starts_with("/system/session") && !p.starts_with("/system/sessions") || p.starts_with("/system/tokens") {
        "Sessions and tokens"
    } else if p.starts_with("/system/ai") || p.starts_with("/dbs/{db}/ai") {
        "AI helper"
    } else if p.starts_with("/system/users") || p.starts_with("/system/grants") {
        "Users and grants"
    } else if p.contains("/settings") || p.starts_with("/system/limits") {
        "Settings and limits"
    } else if p.contains("/audit") || p.contains("/breakglass") {
        "Audit"
    } else if p.starts_with("/system") {
        "Server administration"
    } else if p.contains("/operations") {
        "Operations"
    } else if p.contains("/approvals") {
        "Agent approvals"
    } else if p.contains("/locks") {
        "Locks"
    } else if p.contains("/apps") {
        "Apps and forms"
    } else if p.contains("/bulk") {
        "Bulk update"
    } else if p.contains("/jobs") {
        "Jobs"
    } else if p.contains("/reports") || p.contains("/printers") || p.contains("/print") {
        "Reports and printing"
    } else if p.contains("/catalog") {
        "Catalog"
    } else if p.contains("/query") || p.contains("/results") || p.contains("/lists") {
        "Queries"
    } else if p.contains("/records") || p.ends_with("/batch") || p.ends_with("/changes") || p.ends_with("/events") {
        "Records"
    } else if p.contains("/deployments") || p.contains("/programs") || p.contains("/trust") || p.contains("/call") || p.contains("/check") || p.contains("/schemas") || p.contains("/basic") || p.ends_with("/openapi") {
        "Projects and programs"
    } else {
        "Databases and files"
    }
}

/// An example problem document.
fn problem_example() -> Json {
    jx::obj(vec![
        ("type", jx::s("urn:webmv:problem:request.invalid")),
        ("title", jx::s("Bad Request")),
        ("status", jx::n(400)),
        ("code", jx::s("request.invalid")),
        ("detail", jx::s("The request is not acceptable. Read the detail, correct the request and send it again.")),
        ("instance", jx::s("req_0123456789abcdef")),
    ])
}

/// An example value for a named schema, made from the schema itself (the few answers that are not plain objects of text are written out).
fn example_of(name: &str, all: &Json) -> Json {
    match name {
        "Health" => jx::obj(vec![("status", jx::s("ok"))]),
        "Ready" => jx::obj(vec![("status", jx::s("ready"))]),
        "Version" => jx::obj(vec![("name", jx::s("WebMV")), ("version", jx::s(crate::doorway::VERSION)), ("api", jx::s("v1"))]),
        _ => match all.get(name) {
            Some(s) => sample(s, all, 0),
            None => Json::Null,
        },
    }
}

fn sample(s: &Json, all: &Json, depth: u32) -> Json {
    if depth > 5 {
        return Json::Null;
    }
    if let Some(r) = s.str("$ref") {
        return match all.get(r.rsplit('/').next().unwrap_or("")) {
            Some(t) => sample(t, all, depth + 1),
            None => Json::Null,
        };
    }
    for k in ["oneOf", "anyOf"] {
        if let Some(Json::Arr(a)) = s.get(k) {
            let pick = a.iter().find(|x| x.get("type") != Some(&jx::s("null"))).or(a.first());
            return pick.map_or(Json::Null, |p| sample(p, all, depth + 1));
        }
    }
    if let Some(Json::Arr(parts)) = s.get("allOf") {
        let mut merged: Vec<(String, Json)> = Vec::new();
        for p in parts {
            if let Json::Obj(m) = sample(p, all, depth + 1) {
                for (k, v) in m {
                    match merged.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => slot.1 = v,
                        None => merged.push((k, v)),
                    }
                }
            }
        }
        return Json::Obj(merged);
    }
    if let Some(Json::Arr(e)) = s.get("enum") {
        if let Some(v) = e.iter().find(|v| **v != Json::Null) {
            return v.clone();
        }
    }
    let ty = match s.get("type") {
        Some(Json::Str(t)) => t.clone(),
        Some(Json::Arr(a)) => a.iter().find_map(|x| if let Json::Str(t) = x { if t != "null" { Some(t.clone()) } else { None } } else { None }).unwrap_or_else(|| "null".into()),
        _ => String::new(),
    };
    match ty.as_str() {
        "object" => {
            if let Some(Json::Obj(props)) = s.get("properties") {
                let required: Vec<&str> = match s.get("required") {
                    Some(Json::Arr(a)) => a.iter().filter_map(|x| if let Json::Str(t) = x { Some(t.as_str()) } else { None }).collect(),
                    _ => Vec::new(),
                };
                return Json::Obj(props.iter().filter(|(k, _)| required.contains(&k.as_str())).map(|(k, v)| (k.clone(), sample(v, all, depth + 1))).collect());
            }
            match s.get("additionalProperties") {
                Some(v @ Json::Obj(_)) => Json::Obj(vec![("name".to_string(), sample(v, all, depth + 1))]),
                _ => Json::Obj(Vec::new()),
            }
        }
        "array" => match s.get("items") {
            Some(i) => Json::Arr(vec![sample(i, all, depth + 1)]),
            None => Json::Arr(Vec::new()),
        },
        "integer" => jx::n(1),
        "number" => jx::n(1),
        "boolean" => jx::b(true),
        "string" => match s.str("format") {
            Some("date-time") => jx::s("2026-11-23T18:12:23.081Z"),
            Some("decimal") => jx::s("250.50"),
            _ => jx::s("text"),
        },
        "null" => Json::Null,
        _ => Json::Obj(Vec::new()),
    }
}

/// The document, built from `ROUTES` and `AGENT_ROUTES` (the latter marked `x-webmv-json-api: false`).
pub fn document() -> Json {
    let all_schemas = schemas();
    let mut paths: Vec<(String, Vec<(String, Json)>)> = Vec::new();
    for route in ROUTES.iter().chain(AGENT_ROUTES.iter()) {
        let list = route.responses.iter().any(|(s, _, sch)| *s == 200 && sch.is_some_and(is_list_schema));
        let mut params: Vec<Json> = path_params(route.path).iter().map(|p| parameter(p, "path", true, &path_param_description(route.path, p))).collect();
        params.extend(route.query.iter().map(|(n, d)| {
            // the change feed's `since` is a sequence number
            if *n == "since" {
                typed_parameter(n, d, jx::obj(vec![("type", jx::s("integer")), ("minimum", jx::n(0))]))
            } else {
                parameter(n, "query", false, d)
            }
        }));
        if list {
            params.extend(paging_parameters(route));
        }
        params.extend(route.headers.iter().map(|(n, d)| parameter(n, "header", false, d)));
        if crate::operations::is_kind(route.id) {
            params.push(parameter("Prefer", "header", false, "respond-async: do the work as an operation (202 with a Location naming it) instead of waiting for it."));
        }
        if crate::idempotency::takes_key(route) && !route.headers.iter().any(|(n, _)| *n == "Idempotency-Key") {
            params.push(parameter("Idempotency-Key", "header", false, "A key of the client's own: a repeat of this request with the same key (kept 24 hours, per credential) answers the first answer with Idempotent-Replayed: true."));
        }
        let mut responses: Vec<(String, Json)> = Vec::new();
        for (status, desc, schema) in route.responses {
            let mut items = vec![("description", jx::s(desc))];
            let mut headers = vec![("X-Request-Id", header_def("The id of this request; a problem's `instance`."))];
            if !matches!(route.access, Access::Public | Access::Anonymous | Access::Agent) {
                headers.push(("RateLimit-Policy", header_def("The allowance: \"default\";q=<requests per window>;w=<window seconds>.")));
                headers.push(("RateLimit", header_def("What is left: \"default\";r=<requests left>;t=<seconds to the next window>.")));
            }
            if *status == 429 {
                headers.push(("Retry-After", header_def("Seconds to wait before the request is sent again.")));
            }
            if *status == 200 && list {
                headers.push(("Link", header_def("<URL>; rel=\"next\": the next page, while there is one (the same path and query with cursor set).")));
            }
            if matches!(*status, 200 | 201) && matches!(schema, Some("Record") | Some("AppRecord")) {
                headers.push(("ETag", header_def("The record's ETag: the keyed hash of what the caller sees. Send it back as If-Match.")));
            }
            if *status == 201 || *status == 202 {
                headers.push(("Location", header_def("Where the new thing (or the operation) is.")));
            }
            items.push(("headers", jx::obj(headers)));
            if let Some(s) = schema {
                let ct = if *s == "Problem" { "application/problem+json" } else { "application/json" };
                let ex = if *s == "Problem" { problem_example() } else { example_of(s, &all_schemas) };
                let mut media = vec![(ct, jx::obj(vec![("schema", r(s)), ("example", ex)]))];
                // the other formats the same answer is offered in (chosen by `Accept`)
                let text = |example: &str| jx::obj(vec![("schema", t("string")), ("example", jx::s(example))]);
                if *status == 200 && route.id == "changes" {
                    media.push(("text/event-stream", text("id: 68\nevent: record\ndata: {\"seq\":68,\"file\":\"ORDERS\",\"id\":\"O4\",\"action\":\"write\",\"etag\":\"\\\"66dc\\\"\",\"at\":\"2026-11-23T18:12:23.081Z\"}\n\n")));
                }
                if *status == 200 && route.id == "listRecords" {
                    media.push(("text/csv", text("id,STATUS\r\nO1,OPEN\r\n#end,complete,1\r\n")));
                    media.push(("application/x-ndjson", text("{\"id\":\"O1\",\"etag\":\"\\\"c200\\\"\",\"fields\":{\"STATUS\":\"OPEN\"},\"masked\":[],\"invalid\":{}}\n{\"end\":\"complete\",\"count\":1}\n")));
                }
                items.push(("content", jx::obj(media)));
            }
            responses.push((status.to_string(), jx::obj(items)));
        }
        let generic: Vec<(u16, &str)> = {
            let mut g = Vec::new();
            if route.request.is_some() {
                g.push((400, "The request is not acceptable."));
            }
            if !matches!(route.access, Access::Public | Access::Anonymous) {
                g.push((401, "Not signed in, or the token is not valid."));
                g.push((403, "Not allowed: the reason member says why."));
            }
            g.push((429, "Too many requests."));
            g
        };
        for (code, d) in generic {
            if !responses.iter().any(|(c, _)| *c == code.to_string()) {
                responses.push((code.to_string(), problem_response(d, code == 429)));
            }
        }
        // every status a code of the route is answered with is a response of it (the codes are the contract, the list of statuses follows)
        if !AGENT_ROUTES.iter().any(|a| a.id == route.id) && route.access != Access::Agent {
            let mut by_status: Vec<(u16, Vec<&str>)> = Vec::new();
            for code in route_codes(route) {
                let mut statuses: Vec<u16> = crate::registry::find(code).map(|p| p.status).into_iter().collect();
                statuses.extend(crate::registry::ALSO.iter().filter(|(c, _)| *c == code).map(|(_, s)| *s));
                for s in statuses {
                    match by_status.iter_mut().find(|(x, _)| *x == s) {
                        Some((_, v)) => v.push(code),
                        None => by_status.push((s, vec![code])),
                    }
                }
            }
            by_status.sort();
            for (s, codes) in by_status {
                if !responses.iter().any(|(c, _)| *c == s.to_string()) {
                    responses.push((s.to_string(), problem_response(&format!("A problem: {}.", codes.join(", ")), s == 429)));
                }
            }
        }
        responses.push(("default".to_string(), problem_response("A problem document.", false)));
        let mut op = vec![
            ("operationId", jx::s(route.id)),
            ("summary", jx::s(route.summary)),
            ("tags", jx::arr_s([tag_of(route)])),
            ("x-webmv-access", jx::s(&route.access.describe())),
            ("x-webmv-scope", jx::s(scope_mark(route))),
            ("x-webmv-long-running", jx::b(crate::operations::is_kind(route.id))),
            ("x-webmv-agent-callable", jx::b(AGENT_CALLABLE.contains(&route.id))),
            ("parameters", Json::Arr(params)),
        ];
        let agent = route.access == Access::Agent || AGENT_ROUTES.iter().any(|a| a.id == route.id);
        if agent {
            op.push(("x-webmv-json-api", jx::b(false)));
        }
        op.push(("x-webmv-codes", jx::arr_s(route_codes(route))));
        // authz-b1 B7, C2: each admin door names the admin privilege it asks, from the door map (the one source)
        if matches!(route.access, Access::Admin | Access::AdminDb | Access::Promote | Access::DevOrAdmin) || !crate::doormap::also(route.id).is_empty() {
            op.push(("x-webmv-admin-privilege", crate::doormap::mark(route.id)));
        }
        // authz-b2 C2: the administrator of the route's database passes it; the act can give a wide right (a step-up code)
        if crate::doormap::db_admin_ok(route.id) {
            op.push(("x-webmv-db-admin", jx::b(true)));
        }
        if crate::doormap::wide(route.id) {
            op.push(("x-webmv-wide", jx::b(true)));
        }
        if let Some(rq) = route.request {
            op.push(("requestBody", jx::obj(vec![("required", jx::b(true)), ("content", content(rq, &all_schemas))])));
        }
        op.push(("responses", Json::Obj(responses)));
        let security = if matches!(route.access, Access::Public | Access::Anonymous) {
            Json::Arr(vec![])
        } else if route.access == Access::Agent {
            Json::Arr(vec![jx::obj(vec![("bearerAuth", Json::Arr(vec![]))])])
        } else if matches!(route.access, Access::Session | Access::Pending | Access::Admin | Access::AdminDb | Access::Promote) || route.id == "createToken" {
            // a cookie session only: a token never decides an approval, never administers and never promotes
            Json::Arr(vec![jx::obj(vec![("cookieAuth", Json::Arr(vec![]))])])
        } else {
            Json::Arr(vec![jx::obj(vec![("bearerAuth", Json::Arr(vec![]))]), jx::obj(vec![("cookieAuth", Json::Arr(vec![]))])])
        };
        op.push(("security", security));
        let entry = (route.method.to_ascii_lowercase(), jx::obj(op));
        let key = route.path.to_string();
        match paths.iter_mut().find(|(p, _)| *p == key) {
            Some((_, ops)) => ops.push(entry),
            None => paths.push((key, vec![entry])),
        }
    }
    let path_items: Vec<(String, Json)> = paths
        .into_iter()
        .map(|(p, mut ops)| {
            // /health lives at the root, not under the base path.
            if ROUTES.iter().chain(AGENT_ROUTES.iter()).any(|r| r.path == p && r.root) {
                ops.push(("servers".to_string(), Json::Arr(vec![jx::obj(vec![("url", jx::s("/"))])])));
            }
            (p, Json::Obj(ops))
        })
        .collect();
    jx::obj(vec![
        ("openapi", jx::s("3.1.0")),
        ("jsonSchemaDialect", jx::s("https://spec.openapis.org/oas/3.1/dialect/base")),
        (
            "info",
            jx::obj(vec![
                ("title", jx::s("WebMV API")),
                ("version", jx::s(crate::doorway::VERSION)),
                ("description", jx::s("The WebMV HTTP / JSON API, version 1. Errors are RFC 9457 problem documents with a stable `code` (GET /problems lists them). Lists are `{items, next}` and page with `page_size` and `cursor`. Every answer carries `X-Request-Id`; every signed-in answer carries `RateLimit-Policy` and `RateLimit`. Generated from the routing table. This description is documentation, licensed CC-BY-SA-4.0; the client libraries generated from it are BSD-2-Clause by their own licence.")),
                ("license", jx::obj(vec![("name", jx::s("CC-BY-SA-4.0")), ("identifier", jx::s("CC-BY-SA-4.0")), ("url", jx::s("https://creativecommons.org/licenses/by-sa/4.0/"))])),
            ]),
        ),
        ("servers", Json::Arr(vec![jx::obj(vec![("url", jx::s("/api/v1"))])])),
        ("tags", Json::Arr(TAGS.iter().map(|(n, d)| jx::obj(vec![("name", jx::s(n)), ("description", jx::s(d))])).collect())),
        ("paths", Json::Obj(path_items)),
        (
            "components",
            jx::obj(vec![
                ("schemas", all_schemas),
                ("parameters", shared_parameters()),
                (
                    "securitySchemes",
                    jx::obj(vec![
                        ("bearerAuth", jx::obj(vec![("type", jx::s("http")), ("scheme", jx::s("bearer")), ("description", jx::s("An API token (wmv_...), created by POST /system/tokens or `wmv token create`."))])),
                        ("cookieAuth", jx::obj(vec![("type", jx::s("apiKey")), ("in", jx::s("cookie")), ("name", jx::s(crate::COOKIE)), ("description", jx::s("The console session cookie; state-changing requests also send X-CSRF-Token."))])),
                    ]),
                ),
            ]),
        ),
    ])
}

/// The table of every operation for `docs/api.md` (between `<!-- routes:begin -->` and `<!-- routes:end -->`): the operation id, the method
/// and path, the scope a token needs, who may call it and its summary - all generated from the routing table, so the page cannot drift.
pub fn routes_markdown() -> String {
    let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut out = String::from("| Operation | Method and path | Scope | Who | Summary |\n|---|---|---|---|---|\n");
    for r in ROUTES.iter().chain(AGENT_ROUTES.iter()) {
        let path = if r.root { r.path.to_string() } else { format!("/api/v1{}", r.path) };
        out.push_str(&format!("| `{}` | `{} {}` | {} | {} | {} |\n", r.id, r.method, path, scope_mark(r), cell(&r.access.describe()), cell(r.summary)));
    }
    out
}

pub fn serve(_ctx: &mut Ctx) -> ApiResult<Response> {
    static TEXT: OnceLock<String> = OnceLock::new();
    let t = TEXT.get_or_init(|| document().to_text());
    Ok(Response::new(200).json(t.clone()))
}

/// What a path parameter is, in a sentence: curated by the parameter's name and the path segment
/// before it (`{id}` is a record id after `records`, a job id after `jobs`...).
pub fn path_param_description(path: &str, name: &str) -> String {
    let segs: Vec<&str> = path.split('/').collect();
    let before = segs.iter().position(|s| s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) == Some(name)).and_then(|i| i.checked_sub(1)).map_or("", |i| segs[i]);
    let text = match (name, before) {
        ("db", _) => "The database name.",
        ("file", _) => "The file name.",
        ("id", "records") => "The record id.",
        ("id", "approvals") => "The approval id.",
        ("id", "operations") => "The operation id (the last part of the Location of a 202).",
        ("id", "jobs") => "The job id.",
        ("id", "sessions") => "The session id.",
        ("id", "results") => "The held result id (the result_id of a query answer).",
        ("id", "bulk") => "The undo id a bulk run returned.",
        ("name", "users") => "The user's name.",
        ("name", "clients") => "The OAuth client's name (or its client_id).",
        ("name", "roles") => "The role's name (a-z, 0-9 and _, starting with a letter).",
        ("id", "authorizations") => "The authorization's id.",
        ("id", "restores") => "The restore id a prepare answered (32 hexadecimal digits).",
        ("name", "programs") | ("name", "call") => "The program name.",
        ("name", "lists") => "The saved list name.",
        ("name", "reports") => "The report name.",
        ("name", "queries") => "The saved query's name.",
        ("printer", _) => "The printer's display name (or its CUPS queue).",
        ("job", _) => "The print job number a print returned.",
        ("app", _) => "The app name.",
        ("form", _) => "The form name.",
        ("held", _) => "The held result id a table query returned (held.id).",
        ("view", _) => "The saved view's name (a-z, 0-9, - and _).",
        ("field", _) => "The name of a ref field of the form.",
        ("lock", _) => "The lock number the lock request returned.",
        ("plan", _) => "The plan token a bulk plan returned.",
        ("provider", _) => "The AI provider's name (lower-case letters, digits, _ - and .).",
        ("query", _) => "The saved query name.",
        ("schema", _) => "The schema file name, for example query-1.json.",
        ("token", _) => "The token id.",
        ("version", _) => "The deployment version number.",
        _ => "",
    };
    text.to_string()
}

/// The ways the routes fall short of the curation rule: an operation id that is missing, not
/// camel case or used twice; a summary that is missing or over 300 characters; a parameter
/// (path, query or header) without a description; a request or an answer that names no schema of its own (`AnyObject`) or
/// a schema that does not exist. Empty when every route is curated.
pub fn curation_problems_of<'a>(routes: impl IntoIterator<Item = &'a crate::routes::Route>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let known: Vec<&str> = SPECS.iter().map(|(n, _)| *n).chain(["Problem", "Decimal", "SystemSettings", "DbSettings"]).collect();
    for r in routes {
        let at = format!("{} {}", r.method, r.path);
        let id_ok = r.id.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && r.id.chars().all(|c| c.is_ascii_alphanumeric());
        if !id_ok {
            out.push(format!("{}: operationId {:?} is missing or not camelCase", at, r.id));
        }
        if seen.contains(&r.id) {
            out.push(format!("{}: operationId {} is used twice", at, r.id));
        }
        seen.push(r.id);
        if r.summary.trim().is_empty() {
            out.push(format!("{}: no summary", at));
        }
        if r.summary.chars().count() > 300 {
            out.push(format!("{}: the summary is {} characters (at most 300)", at, r.summary.chars().count()));
        }
        for p in path_params(r.path) {
            if path_param_description(r.path, p).trim().is_empty() {
                out.push(format!("{}: path parameter {} has no description", at, p));
            }
        }
        for (n, d) in r.query.iter().chain(r.headers.iter()) {
            if d.trim().is_empty() {
                out.push(format!("{}: parameter {} has no description", at, n));
            }
        }
        for name in r.request.iter().copied().chain(r.responses.iter().filter_map(|(_, _, s)| *s)) {
            if name == "AnyObject" {
                out.push(format!("{}: names AnyObject: give the answer or the request a schema of its own", at));
            } else if !known.contains(&name) {
                out.push(format!("{}: names the schema {}, which is not defined", at, name));
            }
        }
    }
    out
}

/// The problems of the real routing tables, the JSON API's and the agent door's (see `curation_problems_of`).
pub fn curation_problems() -> Vec<String> {
    curation_problems_of(ROUTES.iter().chain(AGENT_ROUTES.iter()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth::jx::Get;

    fn all_refs(j: &Json, out: &mut Vec<String>) {
        match j {
            Json::Obj(m) => {
                for (k, v) in m {
                    if k == "$ref" {
                        if let Json::Str(s) = v {
                            out.push(s.clone());
                        }
                    }
                    all_refs(v, out);
                }
            }
            Json::Arr(a) => a.iter().for_each(|v| all_refs(v, out)),
            _ => {}
        }
    }

    #[test]
    fn the_schema_text_reads() {
        let j = schema_of("{a:string, b?:[integer], c:(x|y)|null, d:date-time|null, e:map<Foo>, f:Foo|null}");
        assert_eq!(j.get("required"), Some(&jx::arr_s(["a", "c", "d", "e", "f"])));
        let props = j.get("properties").unwrap();
        assert_eq!(props.get("d").unwrap().get("format"), Some(&jx::s("date-time")));
        assert_eq!(props.get("d").unwrap().get("type"), Some(&Json::Arr(vec![jx::s("string"), jx::s("null")])));
        assert!(props.get("f").unwrap().get("anyOf").is_some());
    }

    #[test]
    fn every_reference_names_a_schema_and_nothing_is_any_object() {
        let doc = document();
        let schemas = doc.get("components").unwrap().get("schemas").unwrap().clone();
        let mut refs = Vec::new();
        all_refs(&doc, &mut refs);
        let parameters = doc.get("components").unwrap().get("parameters").unwrap().clone();
        for r in refs {
            // V3: a list route's paging parameters are shared (`components.parameters`), the rest are schemas
            if let Some(p) = r.strip_prefix("#/components/parameters/") {
                assert!(parameters.get(p).is_some(), "the parameter {} is not defined", p);
                continue;
            }
            let name = r.strip_prefix("#/components/schemas/").expect("a local reference");
            assert!(schemas.get(name).is_some(), "the schema {} is not defined", name);
        }
        let text = doc.to_text();
        assert!(!text.contains("AnyObject"), "AnyObject is retired");
        assert!(text.contains("\"format\":\"decimal\"") && text.contains("\"format\":\"date-time\""));
    }

    #[test]
    fn the_document_holds_no_retired_word() {
        let text = document().to_text();
        for word in ["/api/v0", "time_ms", "wait_ms", "expires_in", "elevated_seconds_left", "locked_until", "auth.forbidden", "auth.scope_missing", "\"tier\""] {
            assert!(!text.contains(word), "the document still says {}", word);
        }
        // V3: `info.version` is the build's (the one GET /version says); the API's own version is the /api/v1 of its paths
        assert_eq!(document().get("info").unwrap().str("version"), Some(crate::doorway::VERSION));
        assert_eq!(document().get("info").unwrap().get("license").unwrap().str("name"), Some("CC-BY-SA-4.0"));
    }

    #[test]
    fn every_operation_has_codes_a_request_id_and_every_list_pages() {
        let doc = document();
        let Some(Json::Obj(paths)) = doc.get("paths") else { panic!("no paths") };
        for (path, ops) in paths {
            let Json::Obj(ops) = ops else { continue };
            for (method, op) in ops {
                if method == "servers" {
                    continue;
                }
                let at = format!("{} {}", method, path);
                let Some(Json::Obj(responses)) = op.get("responses") else { panic!("{}: no responses", at) };
                for (status, resp) in responses {
                    assert!(resp.get("headers").and_then(|h| h.get("X-Request-Id")).is_some(), "{} {}: no X-Request-Id", at, status);
                }
                // (a shared parameter is a reference to `components.parameters`: the paging parameters of every list route)
                let shared = doc.get("components").unwrap().get("parameters").unwrap().clone();
                let params: Vec<String> = match op.get("parameters") {
                    Some(Json::Arr(a)) => a
                        .iter()
                        .filter_map(|p| match p.str("$ref").and_then(|r| r.strip_prefix("#/components/parameters/")) {
                            Some(n) => shared.get(n).and_then(|s| s.str("name")).map(String::from),
                            None => p.str("name").map(String::from),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let lists = matches!(responses.iter().find(|(s, _)| s == "200").and_then(|(_, r)| r.get("content")?.get("application/json")?.get("schema")?.str("$ref")), Some(r) if is_list_schema(r.rsplit('/').next().unwrap()));
                if lists {
                    assert!(params.contains(&"page_size".to_string()) && params.contains(&"cursor".to_string()), "{}: a list route takes page_size and cursor", at);
                    assert!(responses.iter().find(|(s, _)| s == "200").unwrap().1.get("headers").unwrap().get("Link").is_some(), "{}: no Link header", at);
                }
            }
        }
    }

    #[test]
    fn a_routes_codes_are_its_statuses_and_those_of_its_access() {
        let codes = |id: &str| route_codes(ROUTES.iter().find(|r| r.id == id).unwrap());
        let get = codes("getRecord");
        assert!(get.contains(&"record.not_found") && get.contains(&"permission.denied") && get.contains(&"auth.required") && get.contains(&"auth.token_invalid") && get.contains(&"server.internal") && get.contains(&"rate.limited"));
        assert!(get.contains(&"file.undescribed") && !get.contains(&"record.conflict"), "its own codes, and not those of a write: {:?}", get);
        let put = codes("putRecord");
        assert!(put.contains(&"request.invalid") && put.contains(&"record.conflict") && put.contains(&"precondition.required"));
        let sign_in = codes("signIn");
        assert!(sign_in.contains(&"auth.invalid_credentials") && sign_in.contains(&"auth.locked"));
        assert!(!codes("health").contains(&"auth.required"), "a public route needs no sign-in");
    }

    #[test]
    fn a_decimal_and_a_time_have_their_formats_and_the_problem_carries_its_members() {
        let doc = document();
        let schemas = doc.get("components").unwrap().get("schemas").unwrap();
        assert_eq!(schemas.get("Decimal").unwrap().str("format"), Some("decimal"));
        let problem = schemas.get("Problem").unwrap().get("properties").unwrap();
        for m in ["instance", "reason", "gate"] {
            assert!(problem.get(m).is_some(), "Problem lacks {}", m);
        }
        let trust = schemas.get("Trust").unwrap().get("properties").unwrap();
        assert_eq!(trust.get("trusted_at").unwrap().str("format"), Some("date-time"));
    }

    /// The table of operations in `docs/api.md` (between the `routes` markers) is the one the routing table makes.
    #[test]
    fn the_documentation_lists_every_operation_as_the_routing_table_makes_it() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/api.md");
        let doc = std::fs::read_to_string(path).expect("docs/api.md");
        let (b, e) = ("<!-- routes:begin -->", "<!-- routes:end -->");
        let (Some(from), Some(to)) = (doc.find(b), doc.find(e)) else { panic!("docs/api.md has no {} ... {} markers around the operations table", b, e) };
        assert_eq!(doc[from + b.len()..to].trim_matches('\n'), routes_markdown().trim_matches('\n'), "the operations table in docs/api.md is not the routing table's: regenerate it (openapi::routes_markdown)");
    }

    /// Writes the operations table between the markers of `docs/api.md`:
    /// `cargo test -p api --lib openapi::tests::regenerate_the_operations_table -- --ignored`.
    #[test]
    #[ignore]
    fn regenerate_the_operations_table() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/api.md");
        let doc = std::fs::read_to_string(path).expect("docs/api.md");
        let (b, e) = ("<!-- routes:begin -->", "<!-- routes:end -->");
        let (from, to) = (doc.find(b).expect("begin marker"), doc.find(e).expect("end marker"));
        let out = format!("{}{}\n{}{}", &doc[..from], b, routes_markdown(), &doc[to..]);
        std::fs::write(path, out).expect("write docs/api.md");
    }

    /// A POST that only looks (runQuery, runSavedQuery) takes no Idempotency-Key; and no summary names a `POST /query` that is not a route.
    #[test]
    fn a_read_post_declares_no_idempotency_key_and_a_summary_names_real_routes() {
        let doc = document();
        let paths = doc.get("paths").unwrap();
        let has_key = |path: &str| {
            let op = paths.get(path).unwrap().get("post").unwrap().clone();
            op.to_text().contains("\"name\":\"Idempotency-Key\"")
        };
        assert!(!has_key("/dbs/{db}/queries/{name}/run"));
        assert!(!has_key("/dbs/{db}/query"));
        let text = doc.to_text();
        assert!(!text.contains("POST /query"), "a summary names POST /query, which is not a route");
    }

    #[test]
    fn the_description_marks_scope_long_running_and_agent_callable_and_the_problem_is_a_union() {
        let doc = document();
        let paths = doc.get("paths").unwrap();
        let op = |path: &str, m: &str| paths.get(path).unwrap().get(m).unwrap().clone();
        assert_eq!(op("/dbs/{db}/files/{file}/records", "get").str("x-webmv-scope"), Some("read"));
        assert_eq!(op("/dbs/{db}/files/{file}/records", "post").str("x-webmv-scope"), Some("create"));
        assert_eq!(op("/dbs/{db}/deployments/{version}/promote", "post").str("x-webmv-scope"), Some("deploy"));
        assert_eq!(op("/dbs/{db}/jobs/{id}/run", "post").get("x-webmv-long-running"), Some(&Json::Bool(true)));
        assert_eq!(op("/dbs/{db}/files", "get").get("x-webmv-long-running"), Some(&Json::Bool(false)));
        assert_eq!(op("/dbs/{db}/files/{file}/records", "get").get("x-webmv-agent-callable"), Some(&Json::Bool(true)));
        assert_eq!(op("/dbs/{db}/files/{file}/records", "post").get("x-webmv-agent-callable"), Some(&Json::Bool(false)));
        // security per route: public none, a session only, a session or a token
        assert_eq!(op("/problems", "get").get("security"), Some(&Json::Arr(vec![])));
        assert_eq!(op("/dbs/{db}/approvals/{id}/approve", "post").get("security").unwrap().to_text(), "[{\"cookieAuth\":[]}]");
        assert_eq!(op("/dbs/{db}/files", "get").get("security").unwrap().to_text(), "[{\"bearerAuth\":[]},{\"cookieAuth\":[]}]");
        // Problem is a union told apart by `code`
        let problem = doc.get("components").unwrap().get("schemas").unwrap().get("Problem").unwrap();
        assert!(matches!(problem.get("oneOf"), Some(Json::Arr(a)) if a.len() >= 3));
        assert_eq!(problem.get("discriminator").unwrap().str("propertyName"), Some("code"));
        // the paging parameters are shared
        let list = op("/dbs/{db}/files", "get");
        assert!(list.to_text().contains("#/components/parameters/PageSize"));
        assert_eq!(doc.get("info").unwrap().get("license").unwrap().str("identifier"), Some("CC-BY-SA-4.0"));
    }

    #[test]
    fn an_operation_id_in_snake_case_is_the_name_of_its_tool() {
        assert_eq!(snake_case("getQueryResult"), "get_query_result");
        assert_eq!(snake_case("check"), "check");
        for id in AGENT_CALLABLE {
            assert!(ROUTES.iter().any(|r| r.id == *id), "{} is no route", id);
        }
    }

    #[test]
    fn a_route_with_any_object_fails_the_curation() {
        static ROUTE: Route = Route {
            id: "oops",
            method: "GET",
            path: "/oops",
            root: false,
            access: Access::Public,
            summary: "x",
            query: &[],
            headers: &[],
            request: None,
            responses: &[(200, "x", Some("AnyObject"))],
            handler: crate::registry::problems_route,
        };
        let problems = curation_problems_of([&ROUTE]);
        assert!(problems.iter().any(|p| p.contains("AnyObject")), "{:?}", problems);
    }

    #[test]
    fn the_real_routes_are_curated() {
        assert_eq!(curation_problems(), Vec::<String>::new());
    }
}
