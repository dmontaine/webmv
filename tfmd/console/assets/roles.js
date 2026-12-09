// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// Roles (authz-a): the named roles of rights an administrator defines for every database (`/system/roles`) or for one
// (`/dbs/{db}/roles`), beside the three presets that are delivered with WebMV and never change.  A role only ADDS rights to
// what a person holds; it never carries reading encrypted fields or the operating system.  Administration: admin mode only.
// Every change is shown in plain words (a plan, Cancel the default) before it is sent; a role in use names the people it
// reaches (the server's preview).  Every text is a catalog message (`roles.*`).

import { call, listAll } from './api.js';
import { button, enc, errorBox, field, h, input, mount, problemText } from './dom.js';
import { t } from './i18n.js';
import { requireAdmin } from './admin.js';
import { confirmBox } from './actionui.js';
import { elevationNote, onRoute, say } from './adminui.js';
import { RIGHTS, rightName } from './adminlib.js';

export function rolesPage(main) {
  return requireAdmin(main, t('page.roles'), () => rolesBody(main));
}

/** `orders=read,update` pairs, one per line or comma-separated by semicolons, into the role's `files` member. */
export function filesOf(text) {
  const files = {};
  for (const part of String(text || '').split(/[;\n]/)) {
    const [name, rights] = part.split('=');
    if (!name || !name.trim()) continue;
    files[name.trim()] = (rights || '').split(',').map((x) => x.trim()).filter((x) => RIGHTS.includes(x));
  }
  return files;
}

function roleLine(r) {
  const files = Object.entries(r.files || {}).map(([f, rs]) => `${f}: ${rs.map(rightName).join(', ') || t('roles.none')}`);
  return files.length ? files.join('; ') : t('roles.no_files');
}

async function rolesBody(main) {
  const [sr, dr] = await Promise.all([listAll('/system/roles'), listAll('/dbs')]);
  if (!onRoute('roles')) return;
  if (!sr.ok) return mount(main, errorBox(problemText(sr)));
  const status = h('div', { id: 'roles-status', role: 'status' });
  const reload = () => rolesBody(main);

  const remove = async (r, base) => {
    const ok = await confirmBox({ title: t('roles.remove.title', { name: r.name }), lines: [t('roles.remove.line1', { name: r.name }), t('roles.remove.line2')], confirmLabel: t('roles.remove.confirm'), typed: r.name });
    if (!ok) return;
    const res = await call('DELETE', `${base}/${enc(r.name)}`, undefined, { 'If-Match': r.etag });
    if (res.ok) await reload();
    else say(status, problemText(res), true);
  };

  const rowsOf = (items, base) => items.map((r) => h('tr', { 'data-role': r.name },
    h('td', {}, r.name, r.preset ? h('span', { class: 'tag' }, t('roles.preset')) : null),
    h('td', {}, r.level === 'developer' ? t('rolename.developer') : t('rolename.user')),
    h('td', {}, r.preset ? t('roles.preset_means') : roleLine(r)),
    h('td', { class: 'actions' }, r.preset ? null : button(t('roles.remove'), () => remove(r, base), { 'data-action': 'remove-role', 'aria-label': t('roles.remove_aria', { name: r.name }) }))));

  const table = (id, items, base) => h('div', { class: 'scroll' }, h('table', { id },
    h('thead', {}, h('tr', {}, ['name', 'level', 'rights', ''].map((c) => h('th', {}, c ? t(`roles.col.${c}`) : '')))),
    h('tbody', {}, rowsOf(items, base))));

  const nn = input({ 'aria-label': t('roles.new.name') });
  const lv = h('select', { id: 'role-level', 'aria-label': t('roles.new.level') }, ['user', 'developer'].map((o) => h('option', { value: o }, t(`rolename.${o}`))));
  const ff = input({ 'aria-label': t('roles.new.files') });
  const add = async () => {
    const body = { name: nn.value.trim(), level: lv.value, files: filesOf(ff.value) };
    if (!body.name) return say(status, t('roles.new.need_name'), true);
    const lines = [t('roles.new.line', { name: body.name, level: t(`rolename.${body.level}`) }), t('roles.new.never')];
    for (const [f, rs] of Object.entries(body.files)) lines.push(`${f}: ${rs.map(rightName).join(', ') || t('roles.none')}`);
    const ok = await confirmBox({ title: t('roles.new.title', { name: body.name }), lines, confirmLabel: t('roles.new.confirm') });
    if (!ok) return;
    const res = await call('POST', '/system/roles', body);
    if (res.ok) await reload();
    else say(status, problemText(res), true);
  };

  const dbNames = dr.ok ? dr.data.items.map((d) => d.name) : [];
  const perDb = await Promise.all(dbNames.map(async (d) => [d, await listAll(`/dbs/${enc(d)}/roles`)]));
  if (!onRoute('roles')) return;
  mount(main,
    h('h1', {}, t('page.roles')),
    elevationNote(),
    h('p', {}, t('roles.intro')),
    status,
    h('h2', {}, t('roles.system')),
    table('roles-table', sr.data.items, '/system/roles'),
    h('form', { class: 'card', id: 'add-role', onsubmit: (e) => { e.preventDefault(); add(); } },
      h('h2', {}, t('roles.new.heading')),
      field('role-name', t('roles.new.name'), nn, t('roles.new.name_hint')),
      field('role-level', t('roles.new.level'), lv),
      field('role-files', t('roles.new.files'), ff, t('roles.new.files_hint')),
      h('button', { type: 'submit', class: 'primary', id: 'add-role-go' }, t('roles.new.review'))),
    perDb.filter(([, r]) => r.ok && r.data.items.length).map(([d, r]) => [h('h2', {}, t('roles.in_db', { db: d })), table(`roles-${d}`, r.data.items, `/dbs/${enc(d)}/roles`)]));
  main.focus();
}
