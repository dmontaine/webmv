// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The pure half of the administration pages (People, My access, Activity, System): what a user, a
// grant, a session, an audit entry or a setting means in plain words, and what every change would send.
// Every change an admin makes is built here FIRST as a plan - the title, the sentences that say what
// will happen, the exact request for the expert, whether the person must type the name - and the page
// shows the plan before it sends anything (design principle 2: Cancel is the default).  No DOM here, so
// Deno can test it.  Everything that reaches a sentence from outside - a person's name, a file, an audit
// detail - is only ever put into TEXT: nothing here builds markup.  Every sentence is a catalog message
// (console/i18n/en.json: `admin.*`, `access.*`, `setting.*`, `audit.*`).

import { has, t } from './i18n.js';
import { localTime } from './timelib.js';

const enc = encodeURIComponent;

/** The rights a grant may narrow a file to, in their order. */
export const RIGHTS = ['read', 'create', 'update', 'delete', 'run'];

/** A list of words, joined as the language joins them. */
const comma = (list) => list.join(t('sep.comma'));

/** The name of a role in the language in force ('developer', 'user'; anything else as it is). */
export function roleName(role) {
  return has(`role.${role}`) ? t(`role.${role}`) : String(role);
}

/** A right or scope (read, create, update, delete, run, deploy) in the language in force; an unknown one as it is. */
export function rightName(r) {
  return has(`right.${r}`) ? t(`right.${r}`) : String(r);
}

/** A word of the audit trail's own vocabulary (an action such as "sign-in", an outcome such as "success") in the language in force. */
export function auditWord(kind, value) {
  const key = `auditword.${kind}.${value}`;
  return has(key) ? t(key) : String(value);
}

// ---- roles, grants ----------------------------------------------------------------------------------------

/** The role of a person in one database, in words. */
export function roleWords(role) {
  if (role === 'developer') return t('admin.role.developer.words');
  if (role === 'user') return t('admin.role.user.words');
  return t('admin.role.none.words');
}

/** What a narrowing says of one file: the rights that are left (the grant lists the rights that stay). */
export function narrowingText(file, rights) {
  const have = RIGHTS.filter((r) => (rights || []).includes(r));
  if (have.length === RIGHTS.length) return t('admin.narrow.none', { file });
  if (have.length === 0) return t('admin.narrow.noaccess', { file });
  return t('admin.narrow.some', { file, have: comma(have.map(rightName)), lacking: comma(RIGHTS.filter((r) => !have.includes(r)).map(rightName)) });
}

/** An encrypted field as a person reads it: its name (`F3` names a position the catalog does not describe). */
export function fieldWords(f) {
  return t('admin.field.name', { name: String(f) });
}

/** A grant (or none) as sentences. */
export function grantLines(g) {
  if (!g) return [t('admin.grant.none')];
  const out = [t('admin.grant.role', { words: roleWords(g.role) })];
  const files = Object.entries(g.files || {});
  if (files.length) for (const [f, r] of files) out.push(t('admin.grant.narrowed', { text: narrowingText(f, r) }));
  else out.push(t('admin.grant.no_narrowing'));
  const dec = Object.entries(g.decrypt || {}).filter(([, v]) => v.length);
  if (dec.length) for (const [f, v] of dec) out.push(t('admin.grant.decrypt', { file: f, fields: comma(v.map(fieldWords)) }));
  else out.push(t('admin.grant.masked'));
  if (g.os) out.push(t('admin.grant.os'));
  return out;
}

/** A short summary of a grant for a table cell: "developer", "user, 2 narrowed". */
export function grantShort(g) {
  if (!g) return t('admin.grant.short.none');
  const n = Object.keys(g.files || {}).length;
  const d = Object.values(g.decrypt || {}).reduce((a, v) => a + v.length, 0);
  return comma([roleName(g.role), n ? t('admin.grant.short.narrowed', { n }) : '', d ? t('admin.grant.short.decrypt', { n: d }) : ''].filter(Boolean));
}

// ---- people ----------------------------------------------------------------------------------------------------

/** The end of a timed lock-out (`unlocks_at`, an RFC 3339 text or null) as milliseconds; 0 when there is none. */
function unlocksAt(u) {
  const ms = typeof u.unlocks_at === 'string' ? Date.parse(u.unlocks_at) : NaN;
  return Number.isNaN(ms) ? 0 : ms;
}

/** True when the person cannot sign in now: locked by an administrator, or after failed sign-ins. */
export function isLocked(u, now) {
  return u.state === 'locked' || unlocksAt(u) > now;
}

/** The sign-in state of a person, in words. */
export function signInState(u, now, zone) {
  if (u.state === 'removed') return t('admin.state.removed');
  if (u.state === 'locked') return t('admin.state.locked');
  if (unlocksAt(u) > now) return t('admin.state.locked_failed', { time: localTime(u.unlocks_at, zone) });
  if (u.state === 'must-change-password') return t('admin.state.must_change');
  return t('admin.state.active');
}

/** One sentence under a person's row: their roles and what else they hold. */
export function userLine(u) {
  const dbs = Object.entries(u.grants || {}).map(([d, g]) => t('admin.user.role_in', { role: roleName(g.role), db: d }));
  const out = [dbs.length ? t('admin.user.dbs', { list: comma(dbs) }) : t('admin.user.no_role')];
  if (u.role === 'admin') out.push(t('admin.user.admin'));
  if (u.kind === 'service') out.push(t('admin.user.service', { owner: u.owner || '' }));
  if (u.api) out.push(t('admin.user.api'));
  if (u.ai) out.push(t('admin.user.ai'));
  return out.join(' ');
}

/** The people, in the order the page lists them: live ones by name, removed ones last. */
export function sortUsers(list) {
  const live = (u) => (u.state === 'removed' ? 1 : 0);
  return [...(list || [])].sort((a, b) => live(a) - live(b) || String(a.name).localeCompare(String(b.name)));
}

// ---- plans: every change shown first as what will be sent -------------------------------------------------

/**
 * A plan: what the page shows before it sends (title, plain sentences, the exact request for the
 * expert, the button's label, the name to type when it is destructive or wide) and what it then sends.
 */
export function plan(title, lines, method, path, body, confirmLabel, typed) {
  const expert = `${method} /api/v1${path}${body === undefined || body === null ? '' : '\n' + JSON.stringify(body, null, 1)}`;
  return { title, lines, method, path, body: body === undefined ? null : body, expert, confirmLabel, typed: typed || null };
}

// Each change to a person: how many sentences it says, the request, and whether the name is typed.
const USER_PLANS = {
  lock: [2, 'PATCH', () => ({ locked: true }), false],
  unlock: [1, 'PATCH', () => ({ locked: false }), false],
  'reset.password': [2, 'PATCH', () => ({ reset_password: true }), false],
  'reset.totp': [3, 'PATCH', () => ({ reset_totp: true }), true],
  'reset.admin': [2, 'PATCH', () => ({ reset_admin_password: true }), true],
  'adminrole.give': [3, 'PATCH', () => ({ role: 'admin' }), true],
  'adminrole.take': [1, 'PATCH', () => ({ role: 'none' }), false],
  'ai.on': [2, 'PATCH', () => ({ ai: true }), false],
  'ai.off': [1, 'PATCH', () => ({ ai: false }), false],
  'api.on': [2, 'PATCH', () => ({ api: true }), false],
  'api.off': [1, 'PATCH', () => ({ api: false }), false],
  remove: [3, 'DELETE', () => null, true],
};

/** The plan of one change to a person ('lock', 'unlock', 'reset.password', 'reset.totp', 'reset.admin', 'adminrole.give', 'adminrole.take', 'ai.on', 'ai.off', 'api.on', 'api.off', 'remove'). */
export function userPlan(kind, u) {
  const def = USER_PLANS[kind];
  if (!def) throw new Error(`no such change: ${kind}`);
  const [count, method, body, typed] = def;
  const name = u.name;
  const base = `admin.plan.${kind}`;
  const lines = Array.from({ length: count }, (_, i) => t(`${base}.line${i + 1}`, { name }));
  return plan(t(`${base}.title`, { name }), lines, method, `/system/users/${enc(name)}`, body(), t(`${base}.confirm`), typed ? name : null);
}

/** The twelve admin privileges, in the order the page lists them (their names are the API's). */
export const ADMIN_PRIVILEGES = ['users_admin', 'grants_admin', 'admin_grants_admin', 'settings_admin', 'keys_admin', 'audit_read', 'backup_make', 'backup_restore', 'db_create_drop', 'trust_admin', 'breakglass', 'agents_admin'];

/** The presets: names only, never stored; a set is shown as its preset, else "custom", or "none" when empty. */
const PRESETS = { full_admin: ADMIN_PRIVILEGES, operator: ['backup_make'], auditor: ['audit_read'] };

export function privilegePreset(set) {
  const have = new Set(set || []);
  if (have.size === 0) return 'none';
  for (const [name, list] of Object.entries(PRESETS)) if (list.length === have.size && list.every((p) => have.has(p))) return name;
  return 'custom';
}

/** The privileges a preset stands for ([] for an unknown name). */
export function presetPrivileges(name) {
  return [...(PRESETS[name] || [])];
}

/**
 * The plan of setting a person's admin privileges (PUT /system/users/NAME/admin-privileges).  The sentences say what is gained and
 * lost, from the server's preview when there is one, and name the refusal the server foresaw (the last holder).  The name is typed
 * when the person gains the privilege that gives privileges, or a privilege the others cannot undo.
 */
export function privilegesPlan({ user, before, after, preview, etag }) {
  const gained = after.filter((p) => !before.includes(p));
  const lost = before.filter((p) => !after.includes(p));
  const lines = [t('admin.plan.privileges.preset', { name: user, preset: t(`admin.preset.${privilegePreset(after)}`) })];
  if (gained.length) lines.push(t('admin.plan.privileges.gained', { names: gained.join(', ') }));
  if (lost.length) lines.push(t('admin.plan.privileges.lost', { names: lost.join(', ') }));
  if (!gained.length && !lost.length) lines.push(t('admin.plan.privileges.same'));
  if (gained.includes('admin_grants_admin')) lines.push(t('admin.plan.privileges.delegate'));
  if (gained.includes('breakglass')) lines.push(t('admin.plan.privileges.breakglass'));
  if (preview && preview.would_refuse) lines.push(t('admin.plan.privileges.refuse', { code: preview.would_refuse }));
  const p = plan(t('admin.plan.privileges.title', { name: user }), lines, 'PUT', `/system/users/${enc(user)}/admin-privileges`, { privileges: after }, t('admin.plan.privileges.confirm'),
    gained.includes('admin_grants_admin') || gained.includes('breakglass') || (after.length === 0 && before.length > 0) ? user : null);
  p.headers = etag ? { 'If-Match': etag } : null;
  return p;
}

/** The plan of adding a person. A person with the admin role asks for the name to be typed. */
export function createUserPlan({ name, display, admin }) {
  const body = { name };
  if (display) body.display = display;
  if (admin) body.role = 'admin';
  const lines = [display ? t('admin.plan.add.line1_display', { name, display }) : t('admin.plan.add.line1', { name }), t('admin.plan.add.line2')];
  if (admin) lines.push(t('admin.plan.add.admin'));
  return plan(t('admin.plan.add.title', { name }), lines, 'POST', '/system/users', body, t('admin.plan.add.confirm'), admin ? name : null);
}

/** What a grant form holds as the body the server takes; only a narrowed file and a ticked field (by name) are sent. */
export function buildGrantBody({ role, narrowing = {}, decrypt = {}, os = false, roles = [], promote = false }) {
  const files = {};
  for (const [f, rs] of Object.entries(narrowing)) {
    const have = RIGHTS.filter((r) => (rs || []).includes(r));
    if (have.length < RIGHTS.length) files[f] = have;
  }
  const dec = {};
  for (const [f, ps] of Object.entries(decrypt)) {
    const list = [...new Set((ps || []).map(String))].sort();
    if (list.length) dec[f] = list;
  }
  // the console always sends both defaults and the roles (authz-a C45 5): a grant that names a file reaches only the files it names, as before
  const body = { role, files, decrypt: dec, default_files: Object.keys(files).length ? [] : [...RIGHTS], default_programs: [...RIGHTS], roles: [...roles] };
  if (os) body.os = true;
  if (promote && role === 'developer') body.promote = true;
  return body;
}

/** The steps of the access ladder, lowest first.  `Database admin` is a step of its own that the editor adds after Custom (it is a person's
 *  state, not a grant: its own route, the typed name and a second-factor code). */
export const LADDER = ['none', 'read_only', 'read_write', 'developer', 'deployer', 'custom'];

/** Which step of the ladder a stored grant is (`none` for no grant, `custom` for anything that is not exactly a preset). */
export function ladderOf(g) {
  if (!g) return 'none';
  if ((g.roles || []).length || Object.keys(g.files || {}).length) return 'custom';
  const df = g.default_files === undefined ? RIGHTS : g.default_files;
  const dp = g.default_programs === undefined ? RIGHTS : g.default_programs;
  const same = (a, b) => a.length === b.length && b.every((x) => a.includes(x));
  if (g.role === 'developer') return same(df, RIGHTS) && same(dp, RIGHTS) ? (g.promote ? 'deployer' : 'developer') : 'custom';
  if (same(df, RIGHTS) && same(dp, RIGHTS)) return 'read_write';
  if (same(df, ['read']) && dp.length === 0) return 'read_only';
  return 'custom';
}

/** The body of a preset step; `keep` says whether the encrypted fields read in clear and the os grant stay (the person's choice, ticked as delivered). */
export function presetBody(step, g, keep = { decrypt: true, os: true }) {
  const all = [...RIGHTS];
  const level = step === 'developer' || step === 'deployer' ? 'developer' : 'user';
  const body = { role: level, files: {}, default_files: step === 'read_only' ? ['read'] : all, default_programs: step === 'read_only' ? [] : all, roles: [...((g && g.roles) || [])] };
  if (step === 'deployer') body.promote = true;
  body.decrypt = keep.decrypt && g && g.decrypt ? g.decrypt : {};
  if (keep.os && g && g.os) body.os = true;
  return body;
}

/** The grant as a form shows it: per file the rights that stay, per file the decrypted field names. */
export function grantState(g, targets) {
  const narrowing = {};
  const decrypt = {};
  for (const f of targets || []) {
    narrowing[f.name] = g && g.files && g.files[f.name] ? [...g.files[f.name]] : [...RIGHTS];
    decrypt[f.name] = g && g.decrypt && g.decrypt[f.name] ? [...g.decrypt[f.name]] : [];
  }
  // A narrowing of a file the database no longer has (or has not listed) is kept, not dropped silently.
  for (const [f, r] of Object.entries((g && g.files) || {})) if (!(f in narrowing)) narrowing[f] = [...r];
  for (const [f, v] of Object.entries((g && g.decrypt) || {})) if (!(f in decrypt)) decrypt[f] = [...v];
  return { role: g ? g.role : 'user', narrowing, decrypt, os: Boolean(g && g.os) };
}

/** The plan of giving or changing a person's grant in one database. `before` is the grant they hold (or null). */
export function grantPlan({ user, db, before, body, preview = null, etag = null }) {
  const lines = [];
  const words = roleWords(body.role);
  if (!before) lines.push(t('admin.plan.grant.give', { user, role: roleName(body.role), db, words }));
  else if (before.role !== body.role) lines.push(t('admin.plan.grant.change', { user, db, from: roleName(before.role), role: roleName(body.role), words }));
  else lines.push(t('admin.plan.grant.same', { user, role: roleName(body.role), db }));
  const fl = Object.entries(body.files || {});
  if (fl.length) for (const [f, r] of fl) lines.push(t('admin.grant.narrowed', { text: narrowingText(f, r) }));
  else lines.push(t('admin.grant.no_narrowing'));
  const dl = Object.entries(body.decrypt || {});
  if (dl.length) for (const [f, v] of dl) lines.push(t('admin.plan.grant.mayread', { file: f, fields: comma(v.map(fieldWords)) }));
  else lines.push(t('admin.plan.grant.masked'));
  if (body.os) lines.push(t('admin.plan.grant.os'));
  // what the server's preview says the change takes away (authz-a): shown before anything is sent; saving then says allow_lost
  const lost = (preview && preview.lost) || [];
  for (const l of lost) lines.push(t('admin.plan.grant.lost', { what: lostWords(l) }));
  if (preview && preview.level && preview.level.words) lines.push(preview.level.words);
  const sent = lost.length ? { ...body, allow_lost: true } : body;
  const path = `/system/users/${enc(user)}/grants/${enc(db)}`;
  // authz-b2: a wide give (an encrypted field read in clear, the os grant, the deployer's promote) asks for a fresh second-factor code
  const wide = grantIsWide(before, body);
  if (body.promote && !(before && before.promote)) lines.push(t('admin.plan.grant.promote'));
  if (wide) lines.push(t('admin.plan.grant.stepup'));
  const p = plan(t(before ? 'admin.plan.grant.title_change' : 'admin.plan.grant.title_give', { user, db }), lines, 'PUT', path, sent, t('admin.plan.grant.confirm'), null);
  p.stepUp = wide;
  p.headers = etag ? { 'If-Match': etag } : null;
  return p;
}

/** Whether the grant's new body gives a wide right the old one did not hold (decrypt, os, promote): the server asks for a step-up code then. */
export function grantIsWide(before, body) {
  const had = (before && before.decrypt) || {};
  for (const [f, v] of Object.entries(body.decrypt || {})) {
    const old = had[f] || [];
    if ((v || []).some((x) => !old.includes(x))) return true;
  }
  if (body.os && !(before && before.os)) return true;
  if (body.promote && !(before && before.promote)) return true;
  return false;
}

/** The plan of making a person the administrator of one database: the typed name and a step-up code are asked. */
export function dbAdminPlan({ user, db, give, etag }) {
  const path = `/system/users/${enc(user)}/db-admin/${enc(db)}`;
  const lines = give ? [t('admin.plan.dbadmin.give', { user, db }), t('admin.plan.dbadmin.reach'), t('admin.plan.grant.stepup')] : [t('admin.plan.dbadmin.take', { user, db })];
  const p = plan(t(give ? 'admin.plan.dbadmin.title_give' : 'admin.plan.dbadmin.title_take', { user, db }), lines, give ? 'PUT' : 'DELETE', path, give ? { confirm_name: user } : undefined, t(give ? 'admin.plan.dbadmin.confirm_give' : 'admin.plan.dbadmin.confirm_take'), give ? user : null);
  p.stepUp = give;
  p.headers = etag ? { 'If-Match': etag } : null;
  return p;
}

/** One item of a preview's `lost` in words: `file orders (read, update)`, `file every other (read)`, `os`. */
export function lostWords(l) {
  if (l.kind === 'os') return t('admin.grant.lost.os');
  if (l.kind === 'decrypt') return t('admin.grant.lost.decrypt', { name: l.name });
  if (l.kind === 'level') return t('admin.grant.lost.level', { name: l.name });
  const name = l.name === '*' ? t('admin.grant.every_other') : l.name;
  return `${l.kind} ${name} (${(l.rights || []).join(', ')})`;
}

/** What a stored grant means for one database: the level, the preset word and where each right came from (`effective`, `sources`). */
export function sourceLines(access) {
  const out = [];
  if (!access || !access.effective) return out;
  const word = (s) => (s.startsWith('role ') ? t('ppl.src.role', { name: s.slice(5) }) : t('ppl.src.grant'));
  for (const [key, from] of Object.entries(access.sources || {})) {
    const what = from.map(word).join(t('sep.comma'));
    if (key === '*file') out.push(t('ppl.src.every_file', { from: what }));
    else if (key === '*program') out.push(t('ppl.src.every_program', { from: what }));
    else if (key === 'level') out.push(t('ppl.src.level', { from: what }));
    else if (key.startsWith('program:')) out.push(t('ppl.src.program', { name: key.slice(8), from: what }));
    else if (key.startsWith('file:')) out.push(t('ppl.src.file', { name: key.slice(5), from: what }));
  }
  for (const m of access.missing || []) out.push(t('ppl.missing_role', { name: m }));
  return out;
}

/** The plan of taking a person's role in one database away. */
export function revokePlan({ user, db, before }) {
  return plan(t('admin.plan.revoke.title', { user, db }), [t('admin.plan.revoke.line1', { user, role: before ? roleName(before.role) : t('role.none'), db }), t('admin.plan.revoke.line2')], 'DELETE', `/system/users/${enc(user)}/grants/${enc(db)}`, null, t('admin.plan.revoke.confirm'), null);
}

/** The plan of revoking a token. */
export function tokenPlan(tok) {
  return plan(t('admin.plan.token.title', { name: tok.name || tok.id }), [t('admin.plan.token.line1', { id: tok.id, user: tok.user, role: roleName(tok.role), db: tok.db, scopes: comma((tok.scopes || []).map(rightName)) }), t('admin.plan.token.line2')], 'DELETE', `/system/tokens/${enc(tok.id)}`, null, t('admin.plan.token.confirm'), null);
}

/** The plan of ending a session. */
export function endSessionPlan(s) {
  return plan(t('admin.plan.session.title', { user: s.user }), [t('admin.plan.session.line1', { user: s.user, kind: s.kind === 'token' ? 'token' : 'browser', client: s.client || t('admin.session.unknown_client') }), t('admin.plan.session.line2')], 'DELETE', `/system/sessions/${enc(s.id)}`, null, t('admin.plan.session.confirm'), null);
}

/** The plan of releasing a lock by force: `DELETE /dbs/{db}/locks/{lock}`, the number the lock list shows (`l.lock`). */
export function releaseLockPlan(db, l) {
  const what = l.id === null || l.id === undefined ? t('admin.plan.release.what_file', { file: l.file }) : t('admin.plan.release.what_record', { id: l.id, file: l.file });
  return plan(t('admin.plan.release.title', { what }), [t('admin.plan.release.line1', { what, has_user: Boolean(l.holder), user: l.holder || '', has_session: Boolean(l.session), session: l.session || '' }), t('admin.plan.release.line2')], 'DELETE', `/dbs/${enc(db)}/locks/${enc(l.lock)}`, null, t('admin.plan.release.confirm'), null);
}

// ---- settings, each with its help in plain words ---------------------------------------------------------------

/** Gives a setting its words from the catalog (`setting.<key>.label`, `.help`, `.onmeans`) when they are asked for. */
function withWords(list) {
  return list.map((d) => Object.defineProperties({ ...d }, {
    label: { get: () => t(`setting.${d.key}.label`), enumerable: true },
    help: { get: () => t(`setting.${d.key}.help`), enumerable: true },
    ...(d.bool ? { onMeans: { get: () => t(`setting.${d.key}.onmeans`), enumerable: true } } : {}),
  }));
}

/**
 * The settings of the whole system and of one database that the page offers.  They are MADE FROM THE
 * SERVER'S REGISTRY (`GET /system/settings/registry`, the `settings` crate: the one table every other place
 * that names a setting is made from) by `setSettingDefs`; the page calls `loadSettingDefs` first.
 * A system setting has a number (`min`, `max`, `delivered`; `help` says what it is); a database setting
 * is on or off (`bool`; `onMeans` says what turning it on opens), and each is OFF as delivered.  A
 * setting of another kind (a time zone, a name, a list) has its own place and is not on this page.
 */
export const SYSTEM_SETTINGS = [];
export const DB_SETTINGS = [];

/** Fills SYSTEM_SETTINGS and DB_SETTINGS from the registry document `{ settings: [...] }`. */
export function setSettingDefs(registry) {
  SYSTEM_SETTINGS.length = 0;
  DB_SETTINGS.length = 0;
  for (const d of registry.items || []) {
    const numeric = d.type === 'seconds' || d.type === 'count' || d.type === 'bytes';
    if (d.scope === 'system' && numeric) SYSTEM_SETTINGS.push(...withWords([{ key: d.name, min: d.min, max: d.max, delivered: d.default }]));
    else if (d.scope === 'database' && d.type === 'boolean') DB_SETTINGS.push(...withWords([{ key: d.name, bool: true }]));
  }
}

/** Reads the registry from the server (an admin in admin mode); false when it could not be read. */
export async function loadSettingDefs(call) {
  const r = await call('GET', '/system/settings/registry');
  if (r.ok) setSettingDefs(r.data);
  return r.ok;
}

/** Checks the text of a numeric setting: { ok, value } or { ok: false, why }. */
export function parseNumberSetting(def, text) {
  const bad = { ok: false, why: t('setting.number.invalid', { label: def.label, min: def.min, max: def.max }) };
  const v = String(text ?? '').trim();
  if (!/^\d+$/.test(v)) return bad;
  const value = Number(v);
  if (value < def.min || value > def.max) return bad;
  return { ok: true, value };
}

/** The plan of changing one setting. `db` is the database for a database setting, null for the system's. */
export function settingPlan(def, db, from, to) {
  const path = db ? `/dbs/${enc(db)}/settings` : '/system/settings';
  const where = db ? t('admin.plan.setting.in_db', { db }) : '';
  if (typeof to === 'boolean') {
    const lines = [t('admin.plan.setting.bool', { label: def.label, where, from: from ? t('word.on') : t('word.off'), to: to ? t('word.on') : t('word.off') })];
    lines.push(to ? def.onMeans : t('admin.plan.setting.off_means'));
    return plan(t(to ? 'admin.plan.setting.title_on' : 'admin.plan.setting.title_off', { label: def.label, where }), lines, 'PATCH', path, { [def.key]: to }, t(to ? 'admin.plan.setting.confirm_on' : 'admin.plan.setting.confirm_off'), null);
  }
  return plan(t('admin.plan.setting.title_change', { label: def.label }), [t('admin.plan.setting.number', { label: def.label, from, to }), def.help], 'PATCH', path, { [def.key]: to }, t('admin.plan.setting.confirm_change'), null);
}

/**
 * The plan of making a system setting that differs by profile FOLLOW the profile again (names table R6, P1D-5): it sends `null` for that
 * one setting, which removes the explicit value.  `profileValue` is what it will read afterwards.
 */
export function settingResetPlan(def, from, profileValue) {
  return plan(t('admin.plan.setting.title_reset', { label: def.label }), [t('admin.plan.setting.reset_line', { label: def.label, from, to: profileValue }), def.help], 'PATCH', '/system/settings', { [def.key]: null }, t('admin.plan.setting.confirm_reset'), null);
}

// ---- the audit viewer --------------------------------------------------------------------------------------------------

/** One field of a stored record as plain words: "north", (empty), 3 values: "a", "b", "c". */
export function plainField(f) {
  const values = Array.isArray(f) ? f.map((v) => (Array.isArray(v) ? v.map(String) : [String(v)])) : [];
  if (values.every((v) => v.every((s) => s === ''))) return t('admin.audit.empty');
  const one = (v) => (v.length === 1 ? JSON.stringify(v[0]) : `(${v.map((s) => JSON.stringify(s)).join(', ')})`);
  return values.length === 1 ? one(values[0]) : t('admin.audit.values', { n: values.length, list: values.map(one).join(', ') });
}

/** One NAMED field of a stored record (a text, a list of texts, a list of group rows) as plain words. */
export function plainNamed(v) {
  if (v === null || v === undefined || v === '') return t('admin.audit.empty');
  if (typeof v === 'string') return JSON.stringify(v);
  if (Array.isArray(v)) {
    if (v.length === 0) return t('admin.audit.empty');
    const one = (x) => (x !== null && typeof x === 'object' ? `(${Object.entries(x).map(([k, s]) => `${k}: ${JSON.stringify(s)}`).join(', ')})` : JSON.stringify(x));
    return v.length === 1 ? one(v[0]) : t('admin.audit.values', { n: v.length, list: v.map(one).join(', ') });
  }
  return JSON.stringify(v);
}

const MAX_LINES = 30;

/**
 * The sentence of an audit entry's note.  An entry written as data (`code` + `params`) is worded by the
 * catalog (`audit.<code>`); an older one, or a code this catalog does not know, shows the server's own
 * English text as it was stored.
 */
export function noteText(e) {
  if (e.code && has(`audit.${e.code}`)) return t(`audit.${e.code}`, e.params || {});
  return typeof e.detail === 'string' ? e.detail : '';
}

/** What an audit entry changed or showed, as lines of plain words (empty when it carries no content). */
export function auditLines(e) {
  const out = [];
  const arr = (x) => (Array.isArray(x) ? x : null);
  const named = (x) => (x !== null && typeof x === 'object' && !Array.isArray(x) && x.fields !== null && typeof x.fields === 'object' && !Array.isArray(x.fields) ? x.fields : null);
  const beforeN = named(e.before);
  const afterN = named(e.after);
  const before = arr(e.before);
  const after = arr(e.after);
  if (beforeN || afterN) {
    // a described file: the fields by name, as the record answers show them
    const empty = t('admin.audit.empty');
    const names = [...new Set([...Object.keys(beforeN || {}), ...Object.keys(afterN || {})])];
    for (const name of names) {
      const b = beforeN ? plainNamed(beforeN[name]) : null;
      const a = afterN ? plainNamed(afterN[name]) : null;
      if (beforeN && afterN) {
        if (b !== a) out.push(t('admin.audit.named_change', { name, before: b, after: a }));
      } else if (afterN) {
        if (a !== empty) out.push(t('admin.audit.named_new', { name, after: a }));
      } else if (b !== empty) out.push(t('admin.audit.named_held', { name, before: b }));
    }
    if (afterN && !beforeN) out.unshift(t('admin.audit.created'));
    if (beforeN && !afterN) out.unshift(t('admin.audit.deleted'));
  } else if (before || after) {
    const n = Math.max(before ? before.length : 0, after ? after.length : 0);
    const empty = t('admin.audit.empty');
    for (let i = 0; i < n; i += 1) {
      const b = before ? plainField(before[i]) : null;
      const a = after ? plainField(after[i]) : null;
      if (before && after) {
        if (b !== a) out.push(t('admin.audit.field_change', { n: i + 1, before: b, after: a }));
      } else if (after) {
        if (a !== empty) out.push(t('admin.audit.field_new', { n: i + 1, after: a }));
      } else if (b !== empty) out.push(t('admin.audit.field_held', { n: i + 1, before: b }));
    }
    if (after && !before) out.unshift(t('admin.audit.created'));
    if (before && !after) out.unshift(t('admin.audit.deleted'));
  } else {
    for (const k of ['after', 'before']) if (typeof e[k] === 'string') out.push(e[k]);
  }
  const note = noteText(e);
  if (note !== '') out.push(note);
  return out.length > MAX_LINES ? [...out.slice(0, MAX_LINES), t('admin.audit.more', { n: out.length - MAX_LINES })] : out;
}

/** The path of an audit query: a database's, or the system's when `db` is empty; empty filters are left out. */
export function auditPath({ db, file, id, user, from, to, cursor, pageSize = 50 }) {
  const q = new URLSearchParams();
  if (db && file) q.set('file', file);
  if (db && id) q.set('id', id);
  if (user) q.set('user', user);
  if (from) q.set('from', from);
  if (to) q.set('to', to);
  if (cursor) q.set('cursor', String(cursor));
  q.set('page_size', String(pageSize));
  return `${db ? `/dbs/${enc(db)}/audit` : '/system/audit'}?${q}`;
}

/** The sentence that says whether an audit trail checked out: its entries and its head, or that it did not. `scope` is already in words ("the system"). */
export function verifyWords(scope, r) {
  if (r.ok && r.data && r.data.ok) {
    return { ok: true, text: t('admin.audit.intact', { scope, entries: r.data.entries, frames: r.data.archive_frames }), head: String(r.data.head || '') };
  }
  const d = (r && r.data) || {};
  return { ok: false, text: t('admin.audit.not_intact', { scope, why: `${d.detail || d.title || t('admin.audit.no_answer')}${d.why ? ` ${d.why}` : ''}${d.code ? ` (${d.code})` : ''}` }), head: '' };
}

/** A session of the server as one sentence. */
export function sessionWords(s) {
  return t('admin.session.words', { user: s.user, kind: s.kind === 'token' ? 'token' : 'browser', admin: Boolean(s.admin_mode), locks: s.locks || 0 });
}

// ---- my access ---------------------------------------------------------------------------------------------------------------

/**
 * The page "what may I do here, and why": sections of sentences from `GET /system/session/access` (and the
 * person's own tokens).  Read only: nothing here changes anything.  The time of admin mode left is
 * worked out from its end (`expires_at`) and `now` (milliseconds; the clock of this page when left out).
 */
export function accessSections(a, tokens, zone, now = Date.now()) {
  const out = [];
  const you = [a.display ? t('access.signed_in_display', { user: a.user, display: a.display }) : t('access.signed_in', { user: a.user })];
  if (a.role === 'admin') {
    you.push(t('access.admin.role'));
    const end = a.expires_at ? Date.parse(a.expires_at) : NaN;
    const secs = a.elevated && !Number.isNaN(end) ? Math.max(0, Math.ceil((end - now) / 1000)) : 0;
    const left = `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, '0')}`;
    you.push(a.elevated ? t('access.admin.on', { left }) : t('access.admin.off'));
    you.push(a.admin_password_set ? t('access.admin.pw_set') : t('access.admin.pw_unset'));
  } else {
    you.push(t('access.not_admin'));
  }
  you.push(a.totp_enrolled ? t('access.totp.yes') : t('access.totp.no'));
  you.push(a.ai ? t('access.ai.on') : t('access.ai.off'));
  you.push(a.api ? t('access.api.on') : t('access.api.off'));
  if (a.last_signin_at) you.push(t('access.last_signin', { time: localTime(a.last_signin_at, zone) }));
  out.push({ id: 'you', title: t('access.section.you'), lines: you });
  const dbs = a.databases || [];
  if (!dbs.length) out.push({ id: 'none', title: t('access.section.databases'), lines: [a.role === 'admin' ? t('access.nodb.admin') : t('access.nodb.user')] });
  for (const d of dbs) {
    const lines = grantLines(d);
    lines.push(...sourceLines(d));
    if (d.role === 'user') lines.push(d.users_read_raw ? t('access.db.raw_on') : t('access.db.raw_off'));
    lines.push(d.apps_enabled ? t('access.db.apps_on') : t('access.db.apps_off'));
    if (!a.api) lines.push(t('access.db.api_flag_off'));
    else if (!d.api_enabled) lines.push(t('access.db.api_db_off'));
    else lines.push(t('access.db.api_ok'));
    if (d.role !== 'developer') lines.push(t('access.db.ai_not_developer'));
    else if (!a.ai) lines.push(t('access.db.ai_flag_off'));
    else if (!d.ai_enabled) lines.push(t('access.db.ai_db_off'));
    else lines.push(t('access.db.ai_ok'));
    out.push({ id: `db-${d.name}`, title: t('access.section.database', { name: d.name }), lines });
  }
  out.push({ id: 'tokens', title: t('access.section.tokens'), lines: (tokens || []).length ? tokens.map((tok) => tokenLine(tok, zone)) : [t('access.tokens.none')] });
  return out;
}

/** A token as one sentence: what it is, where, what it may do, and when it ends. */
export function tokenLine(tok, zone) {
  const state = tok.revoked ? t('access.token.revoked') : t('access.token.expires', { time: localTime(tok.expires_at, zone) });
  return t('access.token.line', { name: tok.name || tok.id, role: roleName(tok.role), db: tok.db, scopes: comma((tok.scopes || []).map(rightName)), state });
}

/** Why an administration page is not open: the words next to the greyed link and at the top of the page. */
export function adminReason(isAdmin) {
  return isAdmin ? t('admin.reason.enter') : t('admin.reason.not_admin');
}
