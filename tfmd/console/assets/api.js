// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The console talks to the server only through the public API, with the session cookie (kept by
// the browser, never readable here: it is HttpOnly) and the session's CSRF token.

export const BASE = '/api/v1';

/**
 * What the console knows of the session. `role` is 'admin' for a person who holds the admin role,
 * else 'none'; `elevated` and `until` (a time in ms on this page's clock) say whether the session
 * is in admin mode and until when (the server's `expires_at`); `roles` maps each database to the
 * person's role there ('developer' or 'user'; null in admin mode for a database they have no grant in).
 */
export const session = { state: 'none', user: null, role: 'none', privileges: [], credentialNotices: [], elevated: false, until: 0, adminPasswordSet: false, csrf: null, roles: {}, rawRead: {}, language: null, locale: null };

/** Called when the server says the session is gone, or that admin mode is not on. */
export const hooks = { authLost: () => {}, elevationLost: () => {}, sessionChanged: () => {} };

export function applySession(d) {
  session.state = d.state;
  session.user = d.user;
  session.role = d.role || 'none';
  session.privileges = Array.isArray(d.admin_privileges) ? d.admin_privileges : [];
  // what was done to this person's sign-in by someone else is told once by the server; kept here until the person dismisses it
  for (const n of d.notices || []) {
    if (n.kind === 'credential.changed' && !session.credentialNotices.some((x) => x.at === n.at && x.what === n.what)) session.credentialNotices.push(n);
  }
  session.adminPasswordSet = Boolean(d.admin_password_set);
  session.elevated = Boolean(d.elevated);
  const end = d.expires_at ? Date.parse(d.expires_at) : NaN;
  session.until = session.elevated && !Number.isNaN(end) ? end : 0;
  session.csrf = d.csrf;
  session.language = d.language || null;
  session.locale = d.locale || null;
}

export function clearSession() {
  session.state = 'none';
  session.user = null;
  session.role = 'none';
  session.privileges = [];
  session.credentialNotices = [];
  session.adminPasswordSet = false;
  session.elevated = false;
  session.until = 0;
  session.csrf = null;
  session.roles = {};
  session.rawRead = {};
}

/**
 * True when the person holds the admin privilege `name` (a session from an older server, with no list, counts as holding every
 * one: the server decides in any case, this only chooses what the pages show).
 */
export function holdsPrivilege(name) {
  if (session.role !== 'admin') return false;
  return session.privileges.length === 0 ? true : session.privileges.includes(name);
}

/** True when the person holds the admin role. */
export function isAdmin() {
  return session.role === 'admin';
}

/** Seconds of admin mode left (0 when not in it). */
export function secondsLeft() {
  return session.elevated ? Math.max(0, Math.ceil((session.until - Date.now()) / 1000)) : 0;
}

/** True while the session is in admin mode. */
export function isElevated() {
  return secondsLeft() > 0;
}

/**
 * One API call. Never throws: a failure is { ok: false, status, data } with the problem
 * document in `data`. `etag` is the ETag header of the answer.
 */
export async function call(method, path, body, extraHeaders, signal) {
  const headers = { Accept: 'application/json', ...(extraHeaders || {}) };
  if (method !== 'GET') {
    headers['Content-Type'] = 'application/json';
    if (session.csrf) headers['X-CSRF-Token'] = session.csrf;
  }
  let res;
  try {
    res = await fetch(BASE + path, {
      method,
      headers,
      credentials: 'same-origin',
      signal,
      body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
    });
  } catch (e) {
    // a request the caller cancelled (a fling past it) is not a network failure
    if (signal && signal.aborted) return { ok: false, status: 0, data: { code: 'aborted' }, etag: null, aborted: true };
    return { ok: false, status: 0, data: { code: 'network' }, etag: null };
  }
  let text;
  try {
    text = await res.text();
  } catch (e) {
    return { ok: false, status: 0, data: { code: signal && signal.aborted ? 'aborted' : 'network' }, etag: null, aborted: Boolean(signal && signal.aborted) };
  }
  let data = null;
  if (text) {
    try { data = JSON.parse(text); } catch (e) { data = { detail: text }; }
  }
  const r = { ok: res.ok, status: res.status, data, etag: res.headers.get('ETag') };
  if (res.status === 401 && data && data.code === 'auth.required') {
    clearSession();
    hooks.authLost();
  }
  if (res.status === 403 && data && data.code === 'permission.denied' && data.reason === 'admin_mode' && session.elevated) {
    // The server's clock ran out before the page's: admin mode is over.
    session.elevated = false;
    session.until = 0;
    hooks.elevationLost();
  }
  return r;
}

/** Reads the session again (after a time-out of admin mode, or a change made elsewhere). */
export async function refreshSession() {
  const r = await call('GET', '/system/session');
  if (r.ok) applySession(r.data);
  return r;
}

/**
 * A whole list: every page of `path` (a GET that answers `{ items, next }`), asked for at the largest
 * page size and followed by `cursor` until `next` is null. The answer is the last page's, with all the
 * items in `data.items`; a failure on any page is that page's failure.
 */
export async function listAll(path, extraHeaders, signal) {
  let items = [];
  let cursor = null;
  for (;;) {
    const sep = path.includes('?') ? '&' : '?';
    const r = await call('GET', `${path}${sep}page_size=1000${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`, undefined, extraHeaders, signal);
    if (!r.ok) return r;
    items = items.concat(r.data.items || []);
    cursor = r.data.next || null;
    if (!cursor) return { ...r, data: { ...r.data, items, next: null } };
  }
}

/** The person's role in each database, from GET /dbs (kept in the session object). */
export async function loadRoles() {
  const r = await listAll('/dbs');
  if (r.ok) {
    session.roles = {};
    session.rawRead = {};
    for (const d of r.data.items) {
      session.roles[d.name] = d.role;
      session.rawRead[d.name] = Boolean(d.users_read_raw);
    }
  }
  return r;
}

const ORDER = ['user', 'developer'];

/** True when the person's role in `db` is at least `role` (the per-database roles: user, developer). */
export function atLeast(db, role) {
  const mine = session.roles[db];
  return mine !== undefined && mine !== null && ORDER.indexOf(mine) >= ORDER.indexOf(role);
}

/** True when the person is a developer of some database. */
export function isDeveloperSomewhere() {
  return Object.values(session.roles).some((r) => r === 'developer');
}
