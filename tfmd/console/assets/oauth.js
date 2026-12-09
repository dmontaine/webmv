// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// Signing in for apps (interface step V4): the person's own account page of the apps they have signed in (and what they are owed
// to be told when one was revoked), and the administrator's page of the registered clients, the authorizations people gave them and
// the health of that part (clients not used for 90 days, public clients that may start a device sign-in).  Only the public API is
// used: GET /system/session/authorizations and DELETE of one (a signed-in session, never a token), GET /system/oauth/clients,
// GET /system/oauth/authorizations and PATCH / DELETE of them (an administrator in admin mode).

import { call, isElevated, listAll } from './api.js';
import { rightName } from './adminlib.js';
import { button, enc, errorBox, h, mount, problemText, timeEl } from './dom.js';
import { t } from './i18n.js';

const NINETY_DAYS = 90 * 86400 * 1000;

const joined = (items) => (items || []).join(t('sep.comma'));

/** The card of a person's own apps; `again` draws the page it is on once more. */
export async function appsCard(again) {
  const [list, ses] = await Promise.all([call('GET', '/system/session/authorizations'), call('GET', '/system/session')]);
  const notices = ses.ok ? (ses.data.notices || []).filter((n) => n.kind !== 'credential.changed') : [];
  const rows = list.ok ? list.data.items : [];
  const result = h('div', { id: 'apps-result', role: 'status' });
  const end = (a) => button(t('oauth.mine.end'), async () => {
    const r = await call('DELETE', `/system/session/authorizations/${enc(a.id)}`);
    if (r.ok) again(); else mount(result, errorBox(problemText(r)));
  }, { 'data-action': 'end-app' });
  return h('section', { class: 'card', id: 'apps-signed-in' },
    h('h2', {}, t('oauth.mine.title')),
    isElevated() ? h('p', {}, h('a', { href: '#/oauth', id: 'oauth-admin-link' }, t('nav.oauth'))) : null,
    h('p', {}, t('oauth.mine.intro')),
    notices.map((n) => h('p', { class: 'error', 'data-notice': n.code }, t('oauth.notice.reuse', { client: n.client }))),
    rows.length
      ? h('div', { class: 'scroll' }, h('table', { id: 'apps-table' },
        h('thead', {}, h('tr', {}, ['app', 'database', 'audience', 'scopes', 'expires', ''].map((c) => h('th', {}, c ? t(`oauth.col.${c}`) : '')))),
        h('tbody', {}, rows.map((a) => h('tr', {}, h('td', {}, a.client_name), h('td', {}, a.db), h('td', {}, t(`oauth.audience.${a.audience}`)), h('td', {}, joined((a.scopes || []).map(rightName))), h('td', {}, timeEl(a.expires_at)), h('td', {}, end(a)))))))
      : h('p', {}, t('oauth.mine.none')),
    result);
}

/** Whether a client has gone 90 days unused: never used and older than that, or last used longer ago. */
export function unused(c, now) {
  const last = c.last_used_at ? Date.parse(c.last_used_at) : Date.parse(c.created_at);
  return now - last > NINETY_DAYS;
}

/** A public client that may start a device sign-in: anyone can start one with its id. */
export function publicDevice(c) {
  return c.authentication === 'none' && (c.flows || []).includes('device');
}

/** The administrator's page. */
export async function oauthPage(main) {
  const [cs, az] = await Promise.all([listAll('/system/oauth/clients'), listAll('/system/oauth/authorizations')]);
  if (!cs.ok) return mount(main, h('h1', {}, t('oauth.admin.title')), errorBox(problemText(cs)));
  const result = h('div', { id: 'oauth-result', role: 'status' });
  const again = () => oauthPage(main);
  const act = (label, method, path, body, id) => button(label, async () => {
    const r = await call(method, path, body);
    if (r.ok) again(); else mount(result, errorBox(problemText(r)));
  }, { 'data-action': id });
  const now = Date.now();
  const clients = cs.data.items;
  const people = az.ok ? az.data.items : [];
  const health = [];
  clients.filter((c) => unused(c, now)).forEach((c) => health.push(h('li', { 'data-health': 'unused' }, t('oauth.health.unused', { client: c.name }))));
  clients.filter(publicDevice).forEach((c) => health.push(h('li', { 'data-health': 'public_device' }, t('oauth.health.public_device', { client: c.name }))));
  mount(main,
    h('h1', {}, t('oauth.admin.title')),
    h('p', {}, t('oauth.admin.intro')),
    h('section', { class: 'card', id: 'oauth-health' }, h('h2', {}, t('oauth.health.title')), health.length ? h('ul', { class: 'plain' }, health) : h('p', {}, t('oauth.health.fine'))),
    h('section', { class: 'card', id: 'oauth-clients' }, h('h2', {}, t('oauth.clients.title')),
      clients.length
        ? h('div', { class: 'scroll' }, h('table', { id: 'clients-table' },
          h('thead', {}, h('tr', {}, ['name', 'id', 'authentication', 'flows', 'databases', 'state', ''].map((c) => h('th', {}, c ? t(`oauth.col.${c}`) : '')))),
          h('tbody', {}, clients.map((c) => h('tr', {}, h('td', {}, c.name), h('td', {}, h('code', {}, c.client_id)), h('td', {}, t(`oauth.auth.${c.authentication}`)), h('td', {}, joined(c.flows)), h('td', {}, joined(c.databases)), h('td', {}, t(c.disabled ? 'oauth.state.disabled' : 'oauth.state.enabled')),
            h('td', {}, act(t(c.disabled ? 'oauth.clients.enable' : 'oauth.clients.disable'), 'PATCH', `/system/oauth/clients/${enc(c.client_id)}`, { disabled: !c.disabled }, c.disabled ? 'enable' : 'disable'),
              act(t('oauth.clients.end_all'), 'DELETE', `/system/oauth/authorizations?client_id=${enc(c.client_id)}`, null, 'end-all')))))))
        : h('p', {}, t('oauth.clients.none')),
      h('p', {}, t('oauth.clients.how'))),
    h('section', { class: 'card', id: 'oauth-authorizations' }, h('h2', {}, t('oauth.authorizations.title')),
      people.length
        ? h('div', { class: 'scroll' }, h('table', { id: 'authorizations-table' },
          h('thead', {}, h('tr', {}, ['user', 'app', 'database', 'audience', 'scopes', 'state', 'expires', ''].map((c) => h('th', {}, c ? t(`oauth.col.${c}`) : '')))),
          h('tbody', {}, people.map((a) => h('tr', {}, h('td', {}, a.user), h('td', {}, a.client_name), h('td', {}, a.db), h('td', {}, t(`oauth.audience.${a.audience}`)), h('td', {}, joined((a.scopes || []).map(rightName))), h('td', {}, a.revoked ? t('oauth.state.revoked', { why: t(`oauth.why.${a.revoked_why}`) }) : t('oauth.state.live')), h('td', {}, timeEl(a.expires_at)),
            h('td', {}, a.revoked ? null : act(t('oauth.mine.end'), 'DELETE', `/system/oauth/authorizations/${enc(a.id)}`, null, 'end')))))))
        : h('p', {}, t('oauth.authorizations.none'))),
    result);
  main.focus();
}
