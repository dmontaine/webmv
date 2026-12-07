// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// System (studio design section 5): the settings of the whole system and of each database, each with a
// [?] that says in plain words what it is and what turning it on means, and the server's health and
// version.  For an admin in admin mode.  Every change is shown first as what will be sent, with Cancel
// the default (adminlib.settingPlan).  Only the public API is used: GET and PATCH /system/settings and
// /dbs/{db}/settings, GET /dbs, GET /health.  Every text is a catalog message (`sys.*`, `setting.*`).

import { call, listAll } from './api.js';
import { button, enc, errorBox, h, input, mount, problemText, rich } from './dom.js';
import { t } from './i18n.js';
import { useTable } from './actionui.js';
import { requireAdmin } from './admin.js';
import { elevationNote, helpBubble, onRoute, runPlan, say, sayResult } from './adminui.js';
import { DB_SETTINGS, SYSTEM_SETTINGS, loadSettingDefs, parseNumberSetting, settingPlan, settingResetPlan } from './adminlib.js';
import { SYSTEM } from './tables.js';

export function systemPage(main) {
  return requireAdmin(main, t('page.system'), () => systemBody(main));
}

async function systemBody(main) {
  const [sr, dr, defsOk, pr] = await Promise.all([call('GET', '/system/settings'), listAll('/dbs'), loadSettingDefs(call), call('GET', '/system/profile')]);
  if (!onRoute('system')) return; // the person went elsewhere while this was being read
  if (!sr.ok) return mount(main, errorBox(problemText(sr)));
  if (!defsOk) return mount(main, errorBox(t('sys.registry_unread')));
  const settings = sr.data;
  // the settings that differ by profile (GET /system/profile): each with its source (set or profile), the profile's value and bound
  const byProfile = {};
  if (pr.ok && Array.isArray(pr.data.settings)) for (const s of pr.data.settings) byProfile[s.name] = s;
  const dbs = dr.ok ? dr.data.items.map((d) => d.name) : [];
  const status = h('div', { id: 'system-status', role: 'status' });
  const healthBox = h('div', { id: 'health-box', role: 'status' });
  const reload = () => systemBody(main);

  async function health() {
    let text;
    let bad = false;
    try {
      const res = await fetch('/health', { headers: { Accept: 'application/json' } });
      const j = await res.json();
      text = res.ok && j.status === 'ok' ? t('sys.health.up') : t('sys.health.not_ok', { status: res.status });
      bad = !(res.ok && j.status === 'ok');
    } catch (e) {
      text = t('sys.health.unreachable');
      bad = true;
    }
    mount(healthBox, h('p', { class: bad ? 'error' : 'ok', id: 'health-text' }, text));
  }

  // ---- a number of the whole system
  const numberRow = (def) => {
    const box = input({ inputmode: 'numeric', value: String(settings[def.key]), 'aria-label': def.label, id: `setting-${def.key}` });
    const { btn, body } = helpBubble(def.label, def.help, t('sys.setting.limits', { delivered: def.delivered, min: def.min, max: def.max }));
    const save = async () => {
      const v = parseNumberSetting(def, box.value);
      if (!v.ok) return say(status, v.why, true);
      // a by-profile setting that follows the profile is pinned by a save even at the same number; one already set is not
      const p = byProfile[def.key];
      if (v.value === settings[def.key] && !(p && p.source === 'profile')) return say(status, t('sys.setting.same'));
      // only THIS setting is sent (P1D-7): saving one never pins the others
      const rr = await runPlan(settingPlan(def, null, settings[def.key], v.value));
      if (rr && rr.ok) { await reload(); say(document.getElementById('system-status') || status, t('sys.setting.now', { label: def.label, value: v.value })); } else sayResult(status, rr, '');
    };
    const p = byProfile[def.key];
    const extra = [];
    if (p) {
      extra.push(h('p', { class: 'profile-source', id: `source-${def.key}`, 'data-source': p.source }, p.source === 'set' ? t('sys.setting.source_set') : t('sys.setting.source_profile', { value: p.value })));
      if (p.held) extra.push(h('p', { class: 'error', id: `held-${def.key}` }, t('sys.setting.held', { bound: p.bound })));
      if (p.source === 'set') {
        const follow = async () => {
          const rr = await runPlan(settingResetPlan(def, settings[def.key], p.value));
          if (rr && rr.ok) await reload(); else sayResult(status, rr, '');
        };
        extra.push(h('div', { class: 'toolbar' }, button(t('sys.setting.follow'), follow, { class: 'follow', id: `follow-${def.key}`, 'aria-label': t('sys.setting.follow_aria', { label: def.label }) })));
      }
    }
    return h('div', { class: 'setting', 'data-key': def.key },
      h('div', { class: 'setting-head' }, h('label', { for: `setting-${def.key}` }, def.label), btn),
      body,
      extra,
      h('div', { class: 'toolbar' }, box, button(t('admin.plan.setting.confirm_change'), save, { class: 'save', 'aria-label': t('sys.setting.change_aria', { label: def.label }) })));
  };

  // ---- an on / off setting of one database
  async function dbCard(db) {
    const r = await call('GET', `/dbs/${enc(db)}/settings`);
    if (!r.ok) return h('section', { class: 'card' }, h('h2', {}, db), errorBox(problemText(r)));
    const cur = r.data;
    const rows = DB_SETTINGS.map((def) => {
      const box = h('input', { type: 'checkbox', id: `db-${db}-${def.key}`, 'data-db': db, 'data-key': def.key, checked: Boolean(cur[def.key]) });
      const { btn, body } = helpBubble(def.label, def.help, t('sys.setting.turning_on', { means: def.onMeans }));
      box.addEventListener('change', async () => {
        const to = box.checked;
        const rr = await runPlan(settingPlan(def, db, !to, to));
        if (rr && rr.ok) { cur[def.key] = to; say(status, t('sys.setting.db_now', { label: def.label, db, state: to ? t('word.on') : t('word.off') })); } else { box.checked = !to; sayResult(status, rr, ''); }
      });
      return h('div', { class: 'setting', 'data-key': def.key },
        h('div', { class: 'setting-head' }, box, h('label', { for: `db-${db}-${def.key}` }, def.label), btn), body);
    });
    return h('section', { class: 'card db-settings', 'data-db': db }, h('h2', {}, t('access.section.database', { name: db })), rows);
  }
  const cards = await Promise.all(dbs.map(dbCard));
  if (!onRoute('system')) return;

  mount(main,
    h('h1', {}, t('page.system')),
    elevationNote(),
    h('p', {}, t('sys.intro')),
    status,
    // R1: a damaged profile record reads as regulated; the page says so
    pr.ok && pr.data.damaged ? h('p', { class: 'error', id: 'profile-damaged', role: 'alert' }, t('sys.profile.damaged')) : null,
    h('section', { class: 'card', id: 'health-section' }, h('h2', {}, t('sys.health.title')),
      h('p', {}, rich('sys.health.version', { version: h('code', { id: 'version' }, String(settings.version || t('sys.health.unknown'))) })),
      healthBox, h('div', { class: 'toolbar' }, button(t('action.system.health.label'), health, { id: 'health-check' }))),
    h('section', { class: 'card', id: 'system-settings' }, h('h2', {}, t('sys.whole')), SYSTEM_SETTINGS.map(numberRow)),
    cards.length ? cards : h('p', {}, t('sys.no_db')),
    h('p', { class: 'crumbs' }, t('sys.footer')));
  useTable(SYSTEM, { refresh: reload, health }, {});
  await health();
  main.focus();
}
