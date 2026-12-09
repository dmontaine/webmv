// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The administration pages (People, My access, Activity, System), their pure half (adminlib.js,
// timelib.js) and the pages themselves run for real over a small fake DOM.  Everything a user, a file,
// an audit entry, a client or a token holds - names, details, descriptions - is text a person or an agent
// chose: whatever it contains (a script element, an image with a handler) must come out as TEXT NODES and
// nothing else.  And nothing is sent before the person has seen the plan and confirmed it.

import { assert, assertEquals } from './assert.js';

// ---- a fake DOM: just what the pages touch ---------------------------------------------------------------

globalThis.Node = class Node {};
class TextNode extends Node {
  constructor(t) { super(); this.nodeType = 3; this.data = String(t); }
  get textContent() { return this.data; }
}
class El extends Node {
  constructor(tag) {
    super();
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.attrs = {};
    this.children = [];
    this.listeners = {};
    this.className = '';
    this.hidden = false;
    this.disabled = false;
    this.value = '';
    this.checked = false;
    this.returnValue = '';
  }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  get id() { return this.attrs.id || ''; }
  set id(v) { this.attrs.id = v; }
  get textContent() { return this.texts().join(''); }
  set textContent(v) { this.children = [new TextNode(v)]; }
  append(...n) { for (const x of n) { const node = typeof x === 'string' ? new TextNode(x) : x; this.children.push(node); } }
  replaceChildren(...n) { this.children = []; this.append(...n); }
  addEventListener(t, f) { (this.listeners[t] ||= []).push(f); }
  fire(t, ev = {}) { for (const f of this.listeners[t] || []) f({ target: this, currentTarget: this, preventDefault() {}, ...ev }); }
  all() { const out = []; const walk = (e) => { for (const c of e.children) { if (c.nodeType === 1) { out.push(c); walk(c); } } }; walk(this); return out; }
  texts() { const out = []; const walk = (e) => { for (const c of e.children) { if (c.nodeType === 3) out.push(c.data); else walk(c); } }; walk(this); return out; }
  querySelectorAll(sel) { const s = sel.split(',').map((x) => x.trim()); return this.all().filter((e) => s.some((x) => this.is(e, x))); }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
  is(e, x) { return x.startsWith('.') ? e.className.split(' ').includes(x.slice(1)) : e.tagName.toLowerCase() === x; }
  matches(sel) { return sel.split(',').some((x) => this.is(this, x.trim())); }
  focus() {}
  remove() { if (this.parent) this.parent.children = this.parent.children.filter((c) => c !== this); }
  get isContentEditable() { return false; }
  // a dialog: showModal opens it, close(value) closes it and tells whoever listens
  showModal() { this.open = true; }
  close(v) { this.returnValue = v || ''; this.open = false; this.fire('close'); }
}
const body = new El('body');
globalThis.document = {
  createElement: (t) => new El(t),
  createTextNode: (t) => new TextNode(t),
  getElementById: () => null,
  querySelector: () => null,
  addEventListener() {},
  body,
};
globalThis.location = { hash: '' };
const realSetTimeout = globalThis.setTimeout;
/** Lets the pending requests and redraws finish (the page's own timers run at once, below). */
const settle = (ms = 15) => new Promise((r) => realSetTimeout(r, ms));
globalThis.setTimeout = (f) => { f(); return 0; };
globalThis.setInterval = () => 0;
globalThis.clearInterval = () => {};

const api = await import('../../assets/api.js');
const lib = await import('../../assets/adminlib.js');
const time = await import('../../assets/timelib.js');
// A page draws only while the address names it (an answer that comes late must not cover another page),
// so each page is opened the way the router opens it: the address first.
const people = await import('../../assets/people.js');
const access = await import('../../assets/access.js');
const activity = await import('../../assets/activity.js');
const system = await import('../../assets/system.js');
const peoplePage = (m) => { location.hash = '#/people'; return people.peoplePage(m); };
const personPage = (m, n) => { location.hash = `#/people/${encodeURIComponent(n)}`; return people.personPage(m, n); };
const accessPage = (m) => { location.hash = '#/access'; return access.accessPage(m); };
const activityPage = (m) => { location.hash = '#/activity'; return activity.activityPage(m); };
const systemPage = (m) => { location.hash = '#/system'; return system.systemPage(m); };
const { onRoute } = await import('../../assets/adminui.js');

const EVIL = '<script>alert(1)</script>';
const IMG = '<img src=x onerror=alert(2)>';

/** An admin in admin mode, as the pages see the session. */
function asAdmin(elevated = true) {
  api.session.state = 'active';
  api.session.user = 'root';
  api.session.role = 'admin';
  api.session.elevated = elevated;
  api.session.until = elevated ? Date.now() + 3_600_000 : 0;
}

const calls = [];
function serve(routes) {
  calls.length = 0;
  globalThis.fetch = (url, opts = {}) => {
    const method = opts.method || 'GET';
    calls.push({ url: String(url), method, body: opts.body });
    const path = String(url).replace('/api/v1', '');
    for (const [k, v] of Object.entries(routes)) {
      const [m, p] = k.includes(' ') ? k.split(' ') : ['GET', k];
      if (m === method && (path === p || path.startsWith(p + '?'))) {
        const [status, data] = typeof v === 'function' ? v(opts) : [200, v];
        return Promise.resolve(new Response(status === 204 ? null : JSON.stringify(data), { status }));
      }
    }
    return Promise.resolve(new Response(JSON.stringify({ code: 'x', detail: `unexpected ${method} ${url}` }), { status: 404 }));
  };
}
const sent = () => calls.filter((c) => c.method !== 'GET');

const U = (name, extra = {}) => ({ name, display: '', state: 'active', role: 'none', totp_enrolled: false, admin_password_set: false, created_at: '1970-01-01T00:00:00.001Z', last_signin_at: '2023-11-14T22:13:20.000Z', ai: false, unlocks_at: null, grants: {}, ...extra });

/** The elements and attributes a page made, checked for what must never be there. */
function nothingMadeOfText(main) {
  const els = main.all();
  assertEquals(els.filter((e) => ['SCRIPT', 'IMG', 'IFRAME', 'OBJECT', 'STYLE'].includes(e.tagName)).length, 0, 'no element was made from text');
  // planted text may sit in an attribute's VALUE (a data- attribute, a link's encoded name), never as a handler or a script address
  for (const e of els) for (const [k, v] of Object.entries(e.attrs)) {
    assert(!k.startsWith('on'), `an event handler attribute was made: ${k}`);
    assert(!/^\s*(javascript|data|vbscript):/i.test(v), `a script address was made: ${k}=${v}`);
  }
}

const dialogs = () => body.all().filter((e) => e.tagName === 'DIALOG');
const byId = (root, id) => root.all().find((e) => e.attrs.id === id);

// ---- the pure half -----------------------------------------------------------------------------------------------

Deno.test('a time is shown in the viewer\'s own zone with the zone named, and the ISO form is for the tooltip', () => {
  assertEquals(time.localTime('2026-11-23T10:15:30Z', 'UTC'), '2026-11-23 10:15:30 UTC');
  assert(time.localTime('2026-11-23T10:15:30Z', 'Asia/Tokyo').startsWith('2026-11-23 19:15:30 '), time.localTime('2026-11-23T10:15:30Z', 'Asia/Tokyo'));
  assert(time.localTime(Date.UTC(2026, 10, 23, 23, 30, 0), 'Europe/Berlin').startsWith('2026-11-24 00:30:00 '), 'the date moves with the zone');
  assertEquals(time.localTime(Date.UTC(2026, 10, 23, 0, 0, 0), 'UTC'), '2026-11-23 00:00:00 UTC');
  assertEquals(time.isoOf('2026-11-23T10:15:30Z'), '2026-11-23T10:15:30.000Z');
  assertEquals(time.isoOf(0), '1970-01-01T00:00:00.000Z');
  assertEquals(time.localTime(0), '-');
  assertEquals(time.localTime(null), '-');
  // what is not a time is the server's word, shown as it is (as text)
  assertEquals(time.localTime(IMG), IMG);
  assertEquals(time.isoOf(IMG), '');
  assertEquals(time.localInputToIso(''), '');
  assertEquals(time.localInputToIso('not a time'), '');
  assert(/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/.test(time.localInputToIso('2026-11-23T10:15')));
});

Deno.test('a grant is said in plain words: the role, what is narrowed, what is read in clear', () => {
  const g = { role: 'user', files: { ORDERS: ['read'], LOG: [] }, decrypt: { PAT: ['DX', 'F3'] } };
  const lines = lib.grantLines(g);
  assert(lines[0].startsWith('Role: user: uses the applications written for them'), lines[0]);
  assert(lines.includes('Narrowed: ORDERS: only read (not create, update, delete, run).'), lines.join('|'));
  assert(lines.includes('Narrowed: LOG: no access at all.'));
  assert(lines.some((l) => l.includes('PAT: DX, F3')), lines.join('|'));
  assertEquals(lib.grantLines(null), ['No role in this database: it is not on offer to this person.']);
  assert(lib.grantLines({ role: 'developer', files: {}, decrypt: {} }).includes('Every encrypted field stays masked as *** for this person.'));
  assertEquals(lib.grantShort(g), 'user, 2 narrowed, 2 decrypt');
  assertEquals(lib.grantShort(null), 'none');
  assertEquals(lib.narrowingText('F', ['read', 'create', 'update', 'delete', 'run']), 'F: not narrowed');
});

Deno.test('a grant form sends only what is narrowed or ticked, and the plan says it in words with the exact request', () => {
  const body = lib.buildGrantBody({ role: 'user', narrowing: { ORDERS: ['read'], OPEN: ['read', 'create', 'update', 'delete', 'run'], LOG: ['run', 'read'] }, decrypt: { PAT: ['TAXID', 'DX', 'DX'], NONE: [] }, os: false });
  const allRights = ['read', 'create', 'update', 'delete', 'run'];
  // the console's PUT bodies always carry both defaults and the roles (C45 5), so they never fall into the old contract
  assertEquals(body, { role: 'user', files: { ORDERS: ['read'], LOG: ['read', 'run'] }, decrypt: { PAT: ['DX', 'TAXID'] }, default_files: [], default_programs: allRights, roles: [] });
  assertEquals(lib.buildGrantBody({ role: 'developer', os: true }), { role: 'developer', files: {}, decrypt: {}, default_files: allRights, default_programs: allRights, roles: [], os: true });
  assertEquals(lib.buildGrantBody({ role: 'user', roles: ['clerk'] }).roles, ['clerk']);
  for (const step of ['read_only', 'read_write', 'developer']) {
    const pb = lib.presetBody(step, null);
    assert('default_files' in pb && 'default_programs' in pb && 'roles' in pb, step);
  }
  const p = lib.grantPlan({ user: 'ann', db: 'main', before: null, body });
  assertEquals([p.method, p.path], ['PUT', '/system/users/ann/grants/main']);
  assert(p.lines[0].startsWith('Give ann the role user in main'), p.lines[0]);
  assert(p.lines.includes('Narrowed: ORDERS: only read (not create, update, delete, run).'));
  assert(p.lines.some((l) => l.includes('PAT: DX, TAXID')), p.lines.join('|'));
  assert(p.expert.startsWith('PUT /api/v1/system/users/ann/grants/main\n') && p.expert.includes('"ORDERS"'), p.expert);
  assertEquals(p.body, body);
  assertEquals(p.typed, null);
  const change = lib.grantPlan({ user: 'ann', db: 'main', before: { role: 'user' }, body: { ...body, role: 'developer' } });
  assert(change.lines[0].includes('from user to developer'), change.lines[0]);
  // a form of an existing grant starts as the grant is, a file the grant does not narrow has every right ticked
  const st = lib.grantState({ role: 'user', files: { ORDERS: ['read'] }, decrypt: { PAT: ['DX'] }, os: true }, [{ name: 'ORDERS' }, { name: 'PAT' }, { name: 'NEW' }]);
  const all = ['read', 'create', 'update', 'delete', 'run'];
  assertEquals(st, { role: 'user', narrowing: { ORDERS: ['read'], PAT: all, NEW: all }, decrypt: { ORDERS: [], PAT: ['DX'], NEW: [] }, os: true });
});

Deno.test('a grant plan lists what the server preview says is taken away, and then sends allow_lost; a change that loses nothing sends the body as it is', () => {
  const body = { role: 'user', files: { ORDERS: ['read'] }, decrypt: {} };
  const preview = { lost: [{ kind: 'file', name: '*', rights: ['read', 'update'] }, { kind: 'os', name: '', rights: [] }], level: { words: '' } };
  const p = lib.grantPlan({ user: 'ann', db: 'main', before: { role: 'user' }, body, preview });
  assert(p.lines.includes('This takes away: file every other (read, update).'), p.lines.join('|'));
  assert(p.lines.includes('This takes away: the os grant.'), p.lines.join('|'));
  assertEquals(p.body, { ...body, allow_lost: true });
  const same = lib.grantPlan({ user: 'ann', db: 'main', before: { role: 'user' }, body, preview: { lost: [], level: { words: '' } } });
  assertEquals(same.body, body);
});

Deno.test('the access ladder names the step a grant is and builds the body of a preset, keeping what the person chose to keep', () => {
  const all = ['read', 'create', 'update', 'delete', 'run'];
  assertEquals(lib.ladderOf(null), 'none');
  assertEquals(lib.ladderOf({ role: 'user', files: {} }), 'read_write');
  assertEquals(lib.ladderOf({ role: 'developer', files: {}, default_files: all, default_programs: all, roles: [] }), 'developer');
  assertEquals(lib.ladderOf({ role: 'user', files: {}, default_files: ['read'], default_programs: [], roles: [] }), 'read_only');
  assertEquals(lib.ladderOf({ role: 'user', files: { F: ['read'] } }), 'custom');
  assertEquals(lib.ladderOf({ role: 'user', files: {}, roles: ['clerk'] }), 'custom');
  const g = { role: 'user', files: {}, decrypt: { PAT: ['SSN'] }, os: true, roles: ['clerk'] };
  assertEquals(lib.presetBody('read_only', g), { role: 'user', files: {}, default_files: ['read'], default_programs: [], roles: ['clerk'], decrypt: { PAT: ['SSN'] }, os: true });
  assertEquals(lib.presetBody('developer', g, { decrypt: false, os: false }), { role: 'developer', files: {}, default_files: all, default_programs: all, roles: ['clerk'], decrypt: {} });
  assertEquals(lib.lostWords({ kind: 'file', name: '*', rights: ['read'] }), 'file every other (read)');
});

Deno.test('authz-b2: the deployer is a step, a wide give asks for a step-up code, the grant PUT sends If-Match, db_admin asks for the typed name', () => {
  const all = ['read', 'create', 'update', 'delete', 'run'];
  assertEquals(lib.LADDER.includes('deployer'), true);
  assertEquals(lib.ladderOf({ role: 'developer', files: {}, default_files: all, default_programs: all, roles: [], promote: true }), 'deployer');
  assertEquals(lib.presetBody('deployer', null).promote, true);
  assertEquals(lib.presetBody('developer', null).promote, undefined);
  // a narrowing give is not wide; a field read in clear, the os grant and promote are
  const plain = lib.grantPlan({ user: 'ann', db: 'main', before: null, body: lib.buildGrantBody({ role: 'user' }), etag: '"abc"' });
  assertEquals(plain.stepUp, false);
  assertEquals(plain.headers, { 'If-Match': '"abc"' });
  assertEquals(lib.grantPlan({ user: 'ann', db: 'main', before: null, body: lib.buildGrantBody({ role: 'user', decrypt: { F: ['A'] } }) }).stepUp, true);
  assertEquals(lib.grantPlan({ user: 'ann', db: 'main', before: { role: 'user', os: true }, body: lib.buildGrantBody({ role: 'user', os: true }) }).stepUp, false);
  assertEquals(lib.grantPlan({ user: 'ann', db: 'main', before: null, body: lib.presetBody('deployer', null) }).stepUp, true);
  const d = lib.dbAdminPlan({ user: 'ann', db: 'main', give: true, etag: '"t"' });
  assertEquals([d.method, d.path, d.typed, d.stepUp, d.body], ['PUT', '/system/users/ann/db-admin/main', 'ann', true, { confirm_name: 'ann' }]);
  assertEquals(d.headers, { 'If-Match': '"t"' });
  const t = lib.dbAdminPlan({ user: 'ann', db: 'main', give: false, etag: null });
  assertEquals([t.method, t.typed, t.stepUp, t.headers], ['DELETE', null, false, null]);
});

Deno.test('admin privileges: a set is shown as its preset, else custom, none when empty; the plan says gained and lost and sends If-Match', () => {
  assertEquals(lib.ADMIN_PRIVILEGES.length, 12);
  assertEquals(lib.privilegePreset([]), 'none');
  assertEquals(lib.privilegePreset(['audit_read']), 'auditor');
  assertEquals(lib.privilegePreset(['backup_make']), 'operator');
  assertEquals(lib.privilegePreset(lib.ADMIN_PRIVILEGES), 'full_admin');
  assertEquals(lib.privilegePreset(['audit_read', 'backup_make']), 'custom');
  assertEquals(lib.presetPrivileges('auditor'), ['audit_read']);
  assertEquals(lib.presetPrivileges('nope'), []);
  const p = lib.privilegesPlan({ user: 'ann', before: [], after: ['audit_read'], preview: null, etag: '"v1"' });
  assertEquals(p.method, 'PUT');
  assertEquals(p.path, '/system/users/ann/admin-privileges');
  assertEquals(p.body, { privileges: ['audit_read'] });
  assertEquals(p.headers, { 'If-Match': '"v1"' });
  assertEquals(p.typed, null);
  assert(p.title.endsWith('?') && p.lines.length >= 2, p.title);
  // the privilege that gives privileges, and an emptying, ask for the name
  assertEquals(lib.privilegesPlan({ user: 'ann', before: [], after: ['admin_grants_admin'] }).typed, 'ann');
  assertEquals(lib.privilegesPlan({ user: 'ann', before: ['audit_read'], after: [] }).typed, 'ann');
  // the server's foreseen refusal is said
  const r = lib.privilegesPlan({ user: 'ann', before: lib.ADMIN_PRIVILEGES, after: [], preview: { would_refuse: 'admin.last_holder' } });
  assert(r.lines.some((l) => l.includes('admin.last_holder')));
});

Deno.test('every change to a person is a plan: Cancel-first words, the exact request, and the name typed for what cannot be undone or is wide', () => {
  const u = { name: 'ann' };
  const kinds = ['lock', 'unlock', 'reset.password', 'reset.totp', 'reset.admin', 'adminrole.give', 'adminrole.take', 'ai.on', 'ai.off', 'remove'];
  const typed = kinds.filter((k) => lib.userPlan(k, u).typed);
  assertEquals(typed, ['reset.totp', 'reset.admin', 'adminrole.give', 'remove']);
  for (const k of kinds) {
    const p = lib.userPlan(k, u);
    assert(p.lines.length >= 1 && p.title.endsWith('?') && p.confirmLabel, k);
    assert(p.expert.includes('/api/v1/system/users/ann'), p.expert);
    if (p.typed) assertEquals(p.typed, 'ann');
  }
  assertEquals(lib.userPlan('lock', u).body, { locked: true });
  assertEquals(lib.userPlan('reset.totp', u).body, { reset_totp: true });
  assertEquals(lib.userPlan('remove', u).method, 'DELETE');
  assertEquals(lib.userPlan('adminrole.take', u).body, { role: 'none' });
  assertEquals(lib.userPlan('adminrole.give', u).body, { role: 'admin' });
  // a path is encoded, whatever the name holds
  assertEquals(lib.userPlan('lock', { name: 'a/b c' }).path, '/system/users/a%2Fb%20c');
  assertEquals(lib.createUserPlan({ name: 'bo', display: '', admin: false }).typed, null);
  assertEquals(lib.createUserPlan({ name: 'bo', display: 'Bo', admin: true }).typed, 'bo');
  assertEquals(lib.createUserPlan({ name: 'bo', display: 'Bo', admin: true }).body, { name: 'bo', display: 'Bo', role: 'admin' });
  const t = lib.tokenPlan({ id: 't1', name: 'ci', user: 'ann', db: 'main', role: 'developer', scopes: ['read', 'create', 'update'] });
  assert(t.lines[0].includes('scopes read, create, update') && t.path === '/system/tokens/t1', t.lines[0]);
  assert(lib.revokePlan({ user: 'ann', db: 'main', before: { role: 'user' } }).expert.startsWith('DELETE /api/v1/system/users/ann/grants/main'));
  // a lock is released by its number: DELETE /dbs/{db}/locks/{lock}
  const whole = lib.releaseLockPlan('main', { lock: 3, file: 'F', holder: 'ann' });
  assertEquals([whole.method, whole.path, whole.body, whole.expert], ['DELETE', '/dbs/main/locks/3', null, 'DELETE /api/v1/dbs/main/locks/3']);
  assert(lib.releaseLockPlan('main', { lock: 4, file: 'F', id: 'r1', holder: 'ann' }).lines[0].includes('record r1'));
});

Deno.test('a sign-in state, a lock and a person\'s line say what they mean', () => {
  const now = 1_000_000;
  assertEquals(lib.signInState(U('a'), now), 'active');
  assertEquals(lib.signInState(U('a', { state: 'locked' }), now), 'locked by an administrator');
  const at = (ms) => new Date(ms).toISOString();
  assert(lib.signInState(U('a', { unlocks_at: at(now + 5000) }), now, 'UTC').startsWith('locked after failed sign-ins, until '));
  assertEquals(lib.signInState(U('a', { unlocks_at: at(now - 5) }), now), 'active');
  assertEquals(lib.signInState(U('a', { state: 'must-change-password' }), now), 'must choose a new password at the next sign-in');
  assertEquals([lib.isLocked(U('a', { state: 'locked' }), now), lib.isLocked(U('a', { unlocks_at: at(now + 1) }), now), lib.isLocked(U('a'), now)], [true, true, false]);
  assertEquals(lib.userLine(U('a', { role: 'admin', ai: true, grants: { main: { role: 'developer' }, other: { role: 'user' } } })), 'developer in main, user in other. Holds the admin role. May use AI agents (the ai flag is on).');
  assertEquals(lib.userLine(U('a')), 'No role in any database.');
  assertEquals(lib.sortUsers([U('b'), U('z', { state: 'removed' }), U('a')]).map((u) => u.name), ['a', 'b', 'z']);
});

Deno.test('every setting has its help in words, and a number outside its range is refused in words', () => {
  // what GET /system/settings/registry says (the settings crate's table), in the shape the server sends it: the page's
  // lists are made from it, a setting that is neither a number of the system nor a switch of a database is not on the page
  const num = (name, type, min, max, d) => ({ name, scope: 'system', type, min, max, default: d });
  const sw = (name) => ({ name, scope: 'database', type: 'boolean', default: false });
  lib.setSettingDefs({
    items: [
      num('elevate_window_seconds', 'seconds', 1, 86400, 900), num('deployments_keep', 'count', 1, 1000, 10), num('bulk_undo_days', 'count', 1, 365, 7), num('bulk_max_records', 'count', 1, 10000000, 100000),
      { name: 'ai_egress_base', scope: 'system', type: 'text', default: 'http://127.0.0.1:8180' },
      sw('users_read_raw'), sw('developers_promote'), sw('apps_enabled'), sw('apps_paused'), sw('ai_enabled'), sw('api_enabled'),
      { name: 'time_zone', scope: 'database', type: 'time zone', default: 'UTC' },
    ],
  });
  for (const d of [...lib.SYSTEM_SETTINGS, ...lib.DB_SETTINGS]) assert(d.help.length > 40 && d.label, d.key);
  for (const d of lib.DB_SETTINGS) assert(d.onMeans.length > 40, `${d.key} says what turning it on means`);
  assertEquals(lib.DB_SETTINGS.map((d) => d.key), ['users_read_raw', 'developers_promote', 'apps_enabled', 'apps_paused', 'ai_enabled', 'api_enabled']);
  assertEquals(lib.SYSTEM_SETTINGS.map((d) => d.key), ['elevate_window_seconds', 'deployments_keep', 'bulk_undo_days', 'bulk_max_records']);
  const d = lib.SYSTEM_SETTINGS[2];
  assertEquals(lib.parseNumberSetting(d, ' 30 '), { ok: true, value: 30 });
  for (const bad of ['0', '366', '-1', '1.5', 'abc', '', '1e2']) assertEquals(lib.parseNumberSetting(d, bad).ok, false, bad);
  const on = lib.settingPlan(lib.DB_SETTINGS[0], 'main', false, true);
  assertEquals([on.method, on.path, on.body, on.confirmLabel], ['PATCH', '/dbs/main/settings', { users_read_raw: true }, 'Turn it on']);
  assert(on.lines.join(' ').includes('Every user of this database may read'), on.lines.join('|'));
  const off = lib.settingPlan(lib.DB_SETTINGS[0], 'main', true, false);
  assert(off.lines.join(' ').includes('returns to the delivered state'));
  const n = lib.settingPlan(d, null, 7, 30);
  assertEquals([n.path, n.body], ['/system/settings', { bulk_undo_days: 30 }]);
});

Deno.test('an audit entry shows what a write changed, before -> after, with a masked value masked, and plain words not stored arrays', () => {
  const e = { seq: 3, action: 'write', before: [[['north']], [['a'], ['b']], [['']]], after: [[['southwest']], [['a'], ['b']], [['x', 'y']]] };
  assertEquals(lib.auditLines(e), ['field 1: "north" -> "southwest"', 'field 3: (empty) -> ("x", "y")']);
  const masked = { action: 'write', before: [[['Smith']], [['***']]], after: [[['Smith']], [['***']]] };
  assertEquals(lib.auditLines(masked), [], 'a masked field that did not change says nothing, and shows no clear text');
  assertEquals(lib.auditLines({ action: 'write', after: [[['n']], [['***']]] }), ['created:', 'field 1: "n"', 'field 2: "***"']);
  assertEquals(lib.auditLines({ action: 'delete', before: [[['n']], [['']]] }), ['deleted; it held:', 'field 1 held: "n"']);
  assertEquals(lib.auditLines({ action: 'read', detail: 'read 1 field' }), ['read 1 field']);
  assertEquals(lib.auditLines({ action: 'write', after: 'deployment 3 stored', before: 'deployment 2' }), ['deployment 3 stored', 'deployment 2']);
  assertEquals(lib.plainField([[['a']], [['b']], [['c']]]), '3 values: "a", "b", "c"');
  // a described file shows its fields by name: a text, a list, a group's rows
  const named = { action: 'write', before: { fields: { STATUS: 'open', TAGS: ['a'], LINES: [{ ITEM: 'x', QTY: '1' }] }, masked: ['TAXID'], invalid: {} }, after: { fields: { STATUS: 'shipped', TAGS: ['a', 'b'], LINES: [{ ITEM: 'x', QTY: '1' }] }, masked: ['TAXID'], invalid: {} } };
  assertEquals(lib.auditLines(named), ['STATUS: "open" -> "shipped"', 'TAGS: "a" -> 2 values: "a", "b"']);
  assertEquals(lib.auditLines({ action: 'write', after: { fields: { A: 'n', B: '' }, masked: [], invalid: {} } }), ['created:', 'A: "n"']);
  assertEquals(lib.auditLines({ action: 'delete', before: { fields: { A: 'n', L: [{ I: 'x', Q: '2' }] }, masked: [], invalid: {} } }), ['deleted; it held:', 'A held: "n"', 'L held: (I: "x", Q: "2")']);
  assert(!/\[\[/.test(lib.auditLines(e).join('')), 'no stored arrays');
  const many = lib.auditLines({ action: 'write', before: Array.from({ length: 60 }, () => [['a']]), after: Array.from({ length: 60 }, () => [['b']]) });
  assertEquals(many.length, 31);
  assert(many[30].startsWith('... and 30 more'));
  // the query of the viewer: filters only when given; a file and a record only for a database's trail
  assertEquals(lib.auditPath({ db: 'main', file: 'ORDERS', id: 'o 1', user: 'ann', from: '2026-11-23T00:00:00Z', pageSize: 50 }), '/dbs/main/audit?file=ORDERS&id=o+1&user=ann&from=2026-11-23T00%3A00%3A00Z&page_size=50');
  assertEquals(lib.auditPath({ db: '', file: 'X', id: 'y' }), '/system/audit?page_size=50');
  assertEquals(lib.auditPath({ db: 'main', cursor: 'seq:7' }), '/dbs/main/audit?cursor=seq%3A7&page_size=50');
});

Deno.test('the check of an audit trail shows the head, or says plainly that it did not check out', () => {
  const ok = lib.verifyWords('main', { ok: true, data: { ok: true, entries: 12, head: 'ab12', archive_frames: 0 } });
  assertEquals([ok.ok, ok.head], [true, 'ab12']);
  assert(ok.text.includes('12 entries'));
  const bad = lib.verifyWords('main', { ok: false, status: 409, data: { code: 'audit.broken', detail: 'main.audit: a link is wrong' } });
  assertEquals(bad.ok, false);
  assert(bad.text.includes('did NOT check out') && bad.text.includes('audit.broken'));
});

Deno.test('my access says in words what a person may do and why, for a user, a developer and an admin', () => {
  const dbs = [
    { name: 'main', role: 'user', files: { ORDERS: ['read'] }, decrypt: {}, os: false, users_read_raw: false, apps_enabled: true, ai_enabled: true },
    { name: 'lab', role: 'developer', files: {}, decrypt: { PAT: ['DX'] }, os: false, users_read_raw: false, apps_enabled: false, ai_enabled: true },
  ];
  const s = lib.accessSections({ user: 'ann', display: 'Ann', role: 'none', ai: true, totp_enrolled: false, elevated: false, expires_at: null, last_signin_at: '2023-11-14T22:13:20.000Z', databases: dbs }, [{ id: 't1', name: 'ci', db: 'main', role: 'user', scopes: ['read'], expires_at: '2027-01-15T08:00:00.000Z', revoked: false }], 'UTC');
  assertEquals(s.map((x) => x.id), ['you', 'db-main', 'db-lab', 'tokens']);
  const text = (id) => s.find((x) => x.id === id).lines.join('\n');
  assert(text('you').includes('do not hold the admin role'));
  assert(text('you').includes('ai flag is ON'));
  assert(text('db-main').includes('Narrowed: ORDERS: only read') && text('db-main').includes('Reading raw records is off') && text('db-main').includes('only a developer\'s tokens open the agent door'), text('db-main'));
  assert(text('db-lab').includes('PAT: DX') && text('db-lab').includes('An AI agent holding your token may read here'), text('db-lab'));
  assert(text('tokens').includes('ci: user in main, scopes read, expires 2027'), text('tokens'));
  const admin = lib.accessSections({ user: 'root', role: 'admin', admin_password_set: true, totp_enrolled: true, elevated: true, expires_at: '2026-11-23T10:02:05.000Z', ai: false, databases: [] }, [], 'UTC', Date.parse('2026-11-23T10:00:00Z'));
  assert(admin[0].lines.join('\n').includes('Admin mode is on, 2:05 left'), admin[0].lines.join('\n'));
  assert(admin[1].lines[0].includes('As an admin in admin mode you may still administer every database'));
  assertEquals(lib.adminReason(true), 'Enter admin mode to use this');
  assert(lib.adminReason(false).includes('do not hold the admin role'));
});

// ---- the pages ----------------------------------------------------------------------------------------------------

Deno.test('the people page shows names, displays and roles as text only, and a person per row', async () => {
  asAdmin();
  const hostile = U(EVIL, { display: IMG, role: 'admin', totp_enrolled: true, grants: { main: { role: 'developer', files: { [EVIL]: ['read'] }, decrypt: {} } } });
  serve({ '/system/users': { items: [hostile, U('ann', { state: 'locked' }), U('gone', { state: 'removed' })], next: null } });
  const main = new El('main');
  await peoplePage(main);
  nothingMadeOfText(main);
  const rows = main.querySelectorAll('tr').filter((r) => r.attrs['data-user']);
  assertEquals(rows.map((r) => r.attrs['data-user']), ['ann', EVIL, 'gone'].sort((a, b) => ((a === 'gone') - (b === 'gone')) || a.localeCompare(b)));
  assert(main.texts().join('').includes(EVIL) && main.texts().join('').includes(IMG), 'the planted text is shown, as text');
  const ann = rows.find((r) => r.attrs['data-user'] === 'ann');
  assert(ann.texts().join('').includes('locked by an administrator') && ann.texts().join('').includes('yes'));
  assertEquals(ann.querySelector('a').attrs.href, '#/people/ann');
  assert(rows.find((r) => r.attrs['data-user'] === EVIL).querySelector('a').attrs.href === `#/people/${encodeURIComponent(EVIL)}`, 'a name is encoded in a link');
  assertEquals(rows.every((r) => r.attrs['data-context'] === 'person'), true, 'a row has the context menu');
  assertEquals(sent().length, 0);
});

Deno.test('an answer that arrives after the person went elsewhere is dropped, not drawn over the page they went to', async () => {
  asAdmin();
  location.hash = '#/people/a%20b?x=1';
  assert(onRoute('people', 'a b') && !onRoute('people') && !onRoute('people', 'a'));
  location.hash = '#/people';
  assert(onRoute('people') && !onRoute('people', 'x'));
  serve({ '/system/users': { items: [U('ann')], next: null }, '/dbs': { items: [], next: null }, '/system/tokens': { items: [], next: null } });
  let release;
  const gate = new Promise((r) => { release = r; });
  const answer = globalThis.fetch;
  globalThis.fetch = async (url, opts) => { await gate; return answer(url, opts); };
  const main = new El('main');
  main.append('the page the person went to');
  const late = personPage(main, 'ann'); // the person opens ann ...
  location.hash = '#/activity'; // ... and goes on to another page before the answer comes
  release();
  await late;
  assertEquals(main.texts().join(''), 'the page the person went to', 'the late answer drew nothing');
  // and the page they are on does draw
  const here = new El('main');
  await personPage(here, 'ann');
  assert(byId(here, 'person-facts'));
});

Deno.test('a page of administration says why it is out of reach: the admin who is not in admin mode, and the person who is no admin', async () => {
  asAdmin(false);
  serve({});
  let main = new El('main');
  await peoplePage(main);
  assert(main.texts().join('').includes('Administration works only in admin mode'), main.texts().join('|'));
  assert(byId(main, 'elevate-form'), 'the way in is offered');
  assertEquals(calls.length, 0, 'nothing was read');
  api.session.role = 'none';
  main = new El('main');
  await systemPage(main);
  assert(main.texts().join('').includes('You do not hold the admin role'));
  assertEquals(calls.length, 0);
});

Deno.test('a person\'s page: access per database in words, tokens, and nothing is sent until the plan is confirmed', async () => {
  asAdmin();
  const ann = U('ann', { totp_enrolled: true, ai: false, grants: { main: { role: 'user', files: { ORDERS: ['read'] }, decrypt: { [EVIL]: ['F2'] } } } });
  const token = { id: 'tk1', name: IMG, user: 'ann', db: 'main', role: 'user', scopes: ['read'], expires_at: '2030-03-17T17:46:40.000Z', revoked: false };
  serve({
    '/system/users': { items: [ann, U('bob')], next: null },
    '/dbs': { items: [{ name: 'main', role: 'developer' }, { name: 'other', role: null }], next: null },
    '/system/tokens': { items: [token, { ...token, id: 'tk2', user: 'bob' }], next: null },
    'PATCH /system/users/ann': (o) => [200, { user: { ...ann, state: 'locked' } }],
  });
  const main = new El('main');
  await personPage(main, 'ann');
  nothingMadeOfText(main);
  const rows = byId(main, 'access-table').querySelectorAll('tr').filter((r) => r.attrs['data-db']);
  assertEquals(rows.map((r) => r.attrs['data-db']), ['main', 'other']);
  assert(rows[0].texts().join('').includes('Narrowed: ORDERS: only read'), rows[0].texts().join('|'));
  assert(rows[1].texts().join('').includes('No role in this database'));
  assertEquals(byId(main, 'person-tokens').querySelectorAll('tr').filter((r) => r.attrs['data-token']).length, 1, 'only this person\'s token');
  assert(main.texts().join('').includes(IMG), 'a token name is shown, as text');
  // Lock: the box shows the plan, Cancel is the focused default, and nothing is sent until the confirming button
  byId(main, 'act-lock').fire('click');
  await settle();
  const d = dialogs().at(-1);
  assert(d, 'a box was opened');
  assert(d.texts().join('').includes('Lock ann?') && d.texts().join('').includes('PATCH /api/v1/system/users/ann'), d.texts().join('|'));
  assertEquals(byId(d, 'confirm-cancel').attrs.autofocus !== undefined, true, 'Cancel is the default');
  assertEquals(sent().length, 0, 'nothing sent while the box is open');
  byId(d, 'confirm-cancel').fire('click');
  await settle();
  assertEquals(sent().length, 0, 'Cancel sends nothing');
  byId(main, 'act-lock').fire('click');
  await settle();
  const d2 = dialogs().at(-1);
  byId(d2, 'confirm-ok').fire('click');
  await settle();
  await settle();
  assertEquals(sent().map((c) => [c.method, c.url, c.body]), [['PATCH', '/api/v1/system/users/ann', '{"locked":true}']]);
});

Deno.test('what cannot be undone asks for the name to be typed: the confirming button stays off until it is', async () => {
  asAdmin();
  const ann = U('ann', { totp_enrolled: true });
  serve({ '/system/users': { items: [ann], next: null }, '/dbs': { items: [], next: null }, '/system/tokens': { items: [], next: null } });
  const main = new El('main');
  await personPage(main, 'ann');
  for (const [btn, title] of [['act-remove', 'Remove ann?'], ['act-totp', 'Reset the authenticator of ann?'], ['act-role', 'Give ann the admin role?']]) {
    byId(main, btn).fire('click');
    await settle();
    const d = dialogs().at(-1);
    assert(d.texts().join('').includes(title), `${btn}: ${d.texts().join('|')}`);
    const ok = byId(d, 'confirm-ok');
    assertEquals(ok.disabled, true, `${btn}: the confirming button waits for the name`);
    const typed = byId(d, 'confirm-typed');
    typed.value = 'an';
    typed.fire('input');
    assertEquals(ok.disabled, true, 'a part of the name is not the name');
    typed.value = 'ann';
    typed.fire('input');
    assertEquals(ok.disabled, false);
    byId(d, 'confirm-cancel').fire('click');
    await settle();
  }
  assertEquals(sent().length, 0);
});

Deno.test('my access shows names and settings as text, in sections, with no button that changes anything', async () => {
  asAdmin(false);
  api.session.role = 'none';
  serve({
    '/system/session/access': { user: EVIL, display: IMG, role: 'none', admin_password_set: false, totp_enrolled: false, elevated: false, expires_at: null, ai: true, last_signin_at: '2023-11-14T22:13:20.000Z',
      databases: [{ name: 'main', role: 'user', files: { [EVIL]: ['read'] }, decrypt: { [EVIL]: [IMG] }, os: false, users_read_raw: true, apps_enabled: true, ai_enabled: false }] },
    '/system/tokens': { items: [{ id: 't', name: IMG, db: 'main', role: 'user', scopes: ['read'], expires_at: '2030-03-17T17:46:40.000Z', revoked: false }], next: null },
  });
  const main = new El('main');
  await accessPage(main);
  nothingMadeOfText(main);
  assert(main.texts().join('').includes(EVIL) && main.texts().join('').includes(IMG));
  // The permission sections are read only; the one form on the page is the person's own language and
  // locale (a button, a language list and a locale box) and it sends nothing until it is pressed.
  assertEquals(main.querySelectorAll('button').length, 1, 'read only: the only button saves the language');
  assertEquals(main.querySelectorAll('input').length + main.querySelectorAll('select').length, 2);
  assertEquals(sent().length, 0);
  assertEquals(calls.map((c) => c.url).sort(), ['/api/v1/system/session/access', '/api/v1/system/tokens?page_size=1000']);
});

Deno.test('the activity page shows an audit entry\'s content, a client and a lock holder as text, and releases and ends nothing unasked', async () => {
  asAdmin();
  const entry = { seq: 4, at: '2026-11-23T10:15:30.000Z', actor: IMG, client: 'c', session: 1, file: 'ORDERS', id: EVIL, fields: [1], action: 'write', outcome: 'success', before: [[[EVIL]]], after: [[[IMG]]] };
  serve({
    '/dbs': { items: [{ name: 'main', role: 'developer' }], next: null },
    '/system/sessions': { items: [{ id: 's1', user: 'ann', kind: 'cookie', client: IMG, created_at: '2026-11-23T10:00:00.000Z', last_seen_at: '2026-11-23T10:10:00.000Z', admin_mode: false, expires_at: null, locks: 1 }], next: null },
    '/dbs/main/locks': { items: [{ lock: 1, file: 'ORDERS', id: EVIL, mode: 'exclusive', waiting: false, session: 's1', holder: IMG }], next: null },
    '/dbs/main/grant-targets': { db: 'main', items: [{ name: 'ORDERS', encrypted: [] }], next: null },
    '/system/audit': { items: [entry], next: null },
    '/dbs/main/audit': { items: [entry], next: 'seq:7' },
    '/dbs/main/audit/verify': { ok: true, entries: 5, head: 'abcd1234', archive_frames: 0 },
  });
  const main = new El('main');
  await activityPage(main);
  nothingMadeOfText(main);
  assert(byId(main, 'sessions-table').texts().join('').includes(IMG), 'a client is shown, as text');
  assert(byId(main, 'locks-table').texts().join('').includes(EVIL));
  // the audit of the system, then of a database with its "load more"
  byId(main, 'audit-form').fire('submit');
  await settle();
  await settle();
  const row = byId(main, 'audit-table').querySelectorAll('tr').find((r) => r.attrs['data-seq'] === '4');
  assert(row, 'the entry is listed');
  assert(row.texts().join('').includes(`field 1: ${JSON.stringify(EVIL)} -> ${JSON.stringify(IMG)}`), row.texts().join('|'));
  nothingMadeOfText(main);
  assert(row.querySelector('time').attrs.title === '2026-11-23T10:15:30.000Z', 'the ISO form is in the tooltip');
  assertEquals(sent().length, 0, 'reading sent nothing');
  // a click on End session opens the plan and sends nothing
  byId(main, 'sessions-table').querySelectorAll('button')[0].fire('click');
  await settle();
  assert(dialogs().at(-1).texts().join('').includes('End the session of ann?'));
  byId(dialogs().at(-1), 'confirm-cancel').fire('click');
  await settle();
  assertEquals(sent().length, 0);
  // the check of the chain shows the head
  byId(main, 'verify-db').disabled = false;
  const dbSel = byId(main, 'audit-db');
  dbSel.value = 'main';
  dbSel.fire('change');
  await settle();
  byId(main, 'verify-db').fire('click');
  await settle();
  await settle();
  assertEquals(byId(main, 'verify-head').texts().join(''), 'abcd1234');
});

Deno.test('the system page gives every setting its [?] help, and asks before it changes one', async () => {
  asAdmin();
  serve({
    '/system/settings': { elevate_window_seconds: 900, deployments_keep: 10, bulk_undo_days: 7, bulk_max_records: 100000, version: EVIL },
    '/dbs': { items: [{ name: 'main', role: null }], next: null },
    '/dbs/main/settings': { users_read_raw: false, developers_promote: false, apps_enabled: true, apps_paused: false, ai_enabled: false, api_enabled: false },
    '/health': { status: 'ok' },
    '/system/settings/registry': {
      next: null,
      items: [
        ['elevate_window_seconds', 1, 86400, 900], ['deployments_keep', 1, 1000, 10], ['bulk_undo_days', 1, 365, 7], ['bulk_max_records', 1, 10000000, 100000],
      ].map(([name, min, max, d]) => ({ name, scope: 'system', type: 'count', min, max, default: d })).concat(
        ['users_read_raw', 'developers_promote', 'apps_enabled', 'apps_paused', 'ai_enabled', 'api_enabled'].map((name) => ({ name, scope: 'database', type: 'boolean', default: false }))),
    },
    'PATCH /system/settings': () => [200, { elevate_window_seconds: 600 }],
  });
  const main = new El('main');
  await systemPage(main);
  nothingMadeOfText(main);
  assertEquals(byId(main, 'version').texts().join(''), EVIL, 'the version is text');
  const settings = main.querySelectorAll('div').filter((d) => d.className === 'setting');
  assertEquals(settings.length, 4 + 6);
  for (const s of settings) {
    const q = s.querySelectorAll('button').find((b) => b.className.includes('help-toggle'));
    assert(q && q.attrs['aria-expanded'] === 'false' && /^What is ".+"\?$/.test(q.attrs['aria-label']), `a [?] on ${s.attrs['data-key']}`);
    assert(s.querySelectorAll('div').some((x) => x.className === 'help' && x.texts().join('').length > 40), `its help is words (${s.attrs['data-key']})`);
  }
  // a number is changed only after the plan was shown and confirmed
  const win = byId(main, 'setting-elevate_window_seconds');
  win.value = '600';
  main.querySelectorAll('div').find((d) => d.attrs['data-key'] === 'elevate_window_seconds').querySelectorAll('button').find((b) => b.className.includes('save')).fire('click');
  await settle();
  const d = dialogs().at(-1);
  assert(d.texts().join('').includes('900 -> 600') && d.texts().join('').includes('PATCH /api/v1/system/settings'), d.texts().join('|'));
  assertEquals(sent().length, 0);
  byId(d, 'confirm-cancel').fire('click');
  await settle();
  assertEquals(sent().length, 0, 'Cancel changes nothing');
  // a number out of range is refused in words, before any box
  win.value = '0';
  main.querySelectorAll('div').find((d2) => d2.attrs['data-key'] === 'elevate_window_seconds').querySelectorAll('button').find((b) => b.className.includes('save')).fire('click');
  await settle();
  assert(main.texts().join('').includes('is a whole number from 1 to 86400'));
});

Deno.test('p1: the system page says so when the profile record is damaged (R1), and only then', async () => {
  const page = async (damaged) => {
    asAdmin();
    serve({
      '/system/settings': { session_idle_seconds: 900, session_absolute_seconds: 43200, elevate_window_seconds: 900, version: '1' },
      '/dbs': { items: [], next: null },
      '/health': { status: 'ok' },
      '/system/profile': { profile: 'regulated', damaged, settings: [] },
      '/system/settings/registry': { next: null, items: [] },
    });
    const main = new El('main');
    await systemPage(main);
    return main;
  };
  const bad = await page(true);
  assert(byId(bad, 'profile-damaged'), 'a notice is shown');
  assert(byId(bad, 'profile-damaged').texts().join('').includes('damaged'), 'in words');
  const good = await page(false);
  assertEquals(good.all().filter((e) => e.attrs.id === 'profile-damaged').length, 0);
});

Deno.test('p1: the system page shows a by-profile setting with its source, sends only the setting that was changed, and resets with null', async () => {
  asAdmin();
  const bp = (name, source, effective, value, bound, held = false) => ({ name, effective, source, value, bound, held });
  serve({
    '/system/settings': { session_idle_seconds: 1800, session_absolute_seconds: 43200, elevate_window_seconds: 900, version: '1' },
    '/dbs': { items: [], next: null },
    '/health': { status: 'ok' },
    '/system/profile': { profile: 'standard', damaged: false, settings: [bp('session_idle_seconds', 'set', 1800, 900, 604800), bp('session_absolute_seconds', 'profile', 43200, 43200, 2592000), bp('elevate_window_seconds', 'profile', 900, 900, 86400)] },
    '/system/settings/registry': {
      next: null,
      items: [['session_idle_seconds', 1, 604800, 900], ['session_absolute_seconds', 1, 2592000, 43200], ['elevate_window_seconds', 1, 86400, 900]].map(([name, min, max, d]) => ({ name, scope: 'system', type: 'seconds', min, max, default: d })),
    },
    'PATCH /system/settings': () => [200, { session_idle_seconds: 900, session_absolute_seconds: 43200, elevate_window_seconds: 900, version: '1' }],
  });
  const main = new El('main');
  await systemPage(main);
  // the source of each: the one the person set says so and offers to follow the profile; the others show the profile's value
  assertEquals(byId(main, 'source-session_idle_seconds').attrs['data-source'], 'set');
  assertEquals(byId(main, 'source-session_absolute_seconds').attrs['data-source'], 'profile');
  assert(byId(main, 'source-session_absolute_seconds').texts().join('').includes('43200'), 'the profile value is shown');
  assert(byId(main, 'follow-session_idle_seconds'), 'a set value can follow the profile again');
  assertEquals(main.all().filter((e) => e.attrs.id === 'follow-session_absolute_seconds').length, 0, 'nothing to follow where nothing is set');
  // saving ONE setting sends that one setting only: the other by-profile settings stay with source profile
  byId(main, 'setting-session_absolute_seconds').value = '86400';
  main.querySelectorAll('div').find((d) => d.attrs['data-key'] === 'session_absolute_seconds').querySelectorAll('button').find((b) => b.className.includes('save')).fire('click');
  await settle();
  byId(dialogs().at(-1), 'confirm-ok').fire('click');
  await settle();
  assertEquals(sent().length, 1);
  assertEquals(JSON.parse(sent()[0].body), { session_absolute_seconds: 86400 });
  // reset sends null for that one setting
  byId(main, 'follow-session_idle_seconds').fire('click');
  await settle();
  byId(dialogs().at(-1), 'confirm-ok').fire('click');
  await settle();
  assertEquals(sent().length, 2);
  assertEquals(JSON.parse(sent()[1].body), { session_idle_seconds: null });
});
