// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The pages a person USES: their apps, an app's menu, a form generated from the frozen form the server
// resolved (fields, types, labels, help, groups as nested grids, ref lookups, rules), the list of a
// form's records, and the saved queries of an app.  Only the app routes are called; the server
// enforces every right and every rule (the rules here are for convenience).  Text nodes only: a value
// or a label that holds markup is shown as text, never run.

import { useTable, setFlags, confirmBox, whenLeaving } from './actionui.js';
import { BASE, atLeast, call, listAll, loadRoles, session } from './api.js';
import { chartPanel, loadAll } from './chart.js';
import { announce, button, enc, errorBox, h, mount, problemText } from './dom.js';
import { t } from './i18n.js';
import * as rules from './rules.js';
import { APP_HOME, FORM_EDIT, FORM_LIST, QUERYVIEW } from './tables.js';
import { isMoney, moneyText, pageLocale, parseMoney, resolveCurrency, scaleOf } from './moneylib.js';
import {
  blankValues, cellText, changedFields, clone, conflictRows, controlKind, groupLines, groupMembers, isEditable,
  layout, lookupOptions, missingRequired, ruleStates, savedIso, savedLine, setGroupLines, valuesOf,
} from './formlib.js';
import { createTablePage } from './tableapp.js';
import { renderControls } from './formtree.js';

/** The "last saved" line, its time in the viewer's zone and the ISO (UTC) form in the tooltip. */
function showSaved(el, rec) {
  mount(el, savedLine(rec));
  el.setAttribute('title', savedIso(rec));
}

const base = (db, app) => `/dbs/${enc(db)}/apps/${enc(app)}`;
const link = (db, app) => `#/db/${enc(db)}/apps/${enc(app)}`;

/** Saves text as a file through the browser (a CSV export). */
export function downloadText(name, text, mime) {
  const url = URL.createObjectURL(new Blob([text], { type: mime }));
  const a = h('a', { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 5000);
}

// ---- a person's home: the apps -------------------------------------------------------------------

/** Every app the person may use, database by database (GET /dbs/{db}/apps). */
export async function appsList() {
  if (!Object.keys(session.roles).length) await loadRoles();
  const out = [];
  for (const db of Object.keys(session.roles)) {
    const r = await listAll(`/dbs/${enc(db)}/apps`);
    if (r.ok) for (const a of r.data.items) out.push({ db, name: a.name, title: a.title || a.name });
  }
  return out;
}

/** The list of apps as links (used on the home page and in a database's page). */
export function appCards(apps) {
  return h('ul', { class: 'cards', id: 'app-cards' }, apps.map((a) => h('li', {}, h('a', { href: link(a.db, a.name), class: 'card-link', 'data-app': a.name }, h('strong', {}, a.title), h('span', { class: 'tag' }, a.db)))));
}

export async function appsPage(main) {
  useTable(APP_HOME, { refresh: () => appsPage(main), home: () => { location.hash = '#/'; } }, {});
  const apps = await appsList();
  mount(main, h('h1', {}, t('pg.access.your_apps')),
    apps.length ? appCards(apps) : h('p', { id: 'no-apps' }, t('frm.apps.none')));
  main.focus();
}

/** An app's menu: its forms and its saved queries. */
export async function appPage(main, db, app) {
  useTable(APP_HOME, { refresh: () => appPage(main, db, app), home: () => { location.hash = '#/'; } }, {});
  const r = await call('GET', base(db, app));
  if (!r.ok) return mount(main, errorBox(problemText(r)), h('p', {}, h('a', { href: '#/apps' }, t('frm.app.back'))));
  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/apps' }, t('page.apps')), ' / ', r.data.title || app),
    h('h1', {}, r.data.title || app),
    h('ul', { class: 'cards', id: 'app-menu' }, r.data.menu.map((m) => h('li', {}, m.form
      ? h('a', { href: `${link(db, app)}/f/${enc(m.form)}`, class: 'card-link', 'data-form': m.form }, h('strong', {}, m.label), h('span', { class: 'tag' }, t('frm.app.tag_form')))
      : m.report
        // a report of the project (report/1): the page shows the server's PDF of it, with print and download
        ? h('a', { href: `${link(db, app)}/rep/${enc(m.report)}`, class: 'card-link', 'data-report': m.report }, h('strong', {}, m.label), h('span', { class: 'tag' }, t('rv.tag')))
        : m.dashboard
          // a dashboard of the project (dashboard/1): tiles of saved queries, each run as the person through this app
          ? h('a', { href: `${link(db, app)}/d/${enc(m.dashboard)}`, class: 'card-link', 'data-dashboard': m.dashboard }, h('strong', {}, m.label), h('span', { class: 'tag' }, t('dash.tag')))
          : h('a', { href: `${link(db, app)}/q/${enc(m.query)}`, class: 'card-link', 'data-query': m.query }, h('strong', {}, m.label), h('span', { class: 'tag' }, t('frm.app.tag_report')))))));
  main.focus();
}

async function loadForm(db, app, form) {
  const r = await call('GET', base(db, app));
  if (!r.ok) return { error: r };
  const m = r.data.menu.find((x) => x.form === form);
  if (!m) return { error: { ok: false, status: 404, data: { code: 'form.not_found', detail: t('frm.no_such_form') } } };
  return { form: m.resolved, app: r.data };
}

// ---- the list of a form's records -----------------------------------------------------------------

export async function formListPage(main, db, app, formName, params) {
  const loaded = await loadForm(db, app, formName);
  if (loaded.error) return mount(main, errorBox(problemText(loaded.error)));
  const form = loaded.form;
  const here = `${link(db, app)}/f/${enc(formName)}`;
  const caps = form.capabilities;
  // The table control (table design, round 2a): the first list to use it.  The server sorts, filters and counts.
  const table = createTablePage({ db, app, form, formName, here, params, caps, flags: (f) => setFlags(f) });
  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/apps' }, t('page.apps')), ' / ', h('a', { href: link(db, app) }, loaded.app.title || app), ' / ', form.title || formName),
    h('h1', {}, form.title || formName),
    table.el);
  whenLeaving(() => table.destroy());
  useTable(FORM_LIST, {
    new: () => { location.hash = `${here}/new`; },
    search: () => table.search(),
    refresh: () => table.refresh(),
    open: (x) => table.openRow(x && x.row),
    next: () => table.next(),
    columns: () => table.columns(),
    views: () => table.views(),
    mode: () => table.mode(),
    up: () => { location.hash = link(db, app); },
    home: () => { location.hash = '#/'; },
  }, { canCreate: caps.create, hasNext: false });
  await table.start();
  main.focus();
}

// ---- one record in a generated form ----------------------------------------------------------------

let uid = 0;

export async function formEditPage(main, db, app, formName, id) {
  const loaded = await loadForm(db, app, formName);
  if (loaded.error) return mount(main, errorBox(problemText(loaded.error)));
  const form = loaded.form;
  const isNew = id === null;
  const here = `${link(db, app)}/f/${enc(formName)}`;
  const rbase = `${base(db, app)}/forms/${enc(formName)}/records`;
  let etag = null;
  let values = blankValues(form);
  let masked = [];
  // "Last saved <time> by <name>", from the server's record metadata (empty for a new record)
  const savedEl = h('p', { id: 'saved-line', class: 'crumbs' });
  if (!isNew) {
    const r = await call('GET', `${rbase}/${enc(id)}`);
    if (!r.ok) return mount(main, errorBox(problemText(r)), h('p', {}, h('a', { href: here }, t('action.formedit.back.label'))));
    values = valuesOf(form, r.data);
    masked = r.data.masked || [];
    etag = r.etag;
    showSaved(savedEl, r.data);
  }
  let before = clone(values);
  const canSave = isNew ? form.capabilities.create : form.capabilities.update;
  const status = h('div', { id: 'status', role: 'status' });
  const conflict = h('div', { id: 'conflict' });
  const wrappers = new Map();
  const controls = new Map();
  const idInput = h('input', { type: 'text', id: 'record-id', autocomplete: 'off', 'aria-label': t('pg.edit.id_aria'), value: isNew ? '' : id, disabled: !isNew });
  const say = (text, bad) => { mount(status, bad ? errorBox(text) : h('p', { class: 'ok' }, text)); announce(text); };
  let states = ruleStates(rules, form, values);

  /** Shows or hides, locks and marks every field as the rules say; called after every change. */
  function applyStates() {
    states = ruleStates(rules, form, values);
    for (const f of form.fields) {
      const w = wrappers.get(f.key);
      const st = states[f.key];
      if (!w || !st) continue;
      w.hidden = !st.shown;
      const c = controls.get(f.key);
      if (c) {
        const lock = !canSave || st.readonly || !isEditable(f) || masked.includes(f.key);
        for (const el of c.querySelectorAll ? c.querySelectorAll('input, select, textarea, button') : []) el.disabled = lock;
        if (c.matches && c.matches('input, select, textarea')) c.disabled = lock;
        const star = w.querySelector('.req');
        if (star) star.hidden = !st.required;
      }
    }
  }
  const changed = () => { applyStates(); };

  function control(f) {
    const key = f.key;
    const cid = `fld-${++uid}`;
    const kind = controlKind(f);
    let el;
    if (f.shape === 'multi') {
      const box = h('div', { class: 'list-editor', role: 'group', 'aria-label': f.label || f.name });
      const draw = () => {
        mount(box, (values[key] || []).map((v, i) => h('div', { class: 'sub' },
          h('input', { type: 'text', value: v, 'aria-label': `${f.label || f.name} ${i + 1}`, oninput: (e) => { values[key][i] = e.target.value; changed(); } }),
          button(t('pg.edit.sub_remove'), () => { values[key].splice(i, 1); draw(); changed(); }, { class: 'small', 'aria-label': t('frm.multi.remove', { field: f.label || f.name, n: i + 1 }) }))),
        button(t('pg.edit.add_value'), () => { values[key].push(''); draw(); changed(); }, { class: 'small', 'aria-label': t('frm.multi.add', { field: f.label || f.name }) }));
        applyStates();
      };
      draw();
      return box;
    }
    if (f.shape === 'multi2') return h('p', { class: 'mono' }, cellText(values[key], false) || '-');
    const get = () => String(values[key] ?? '');
    const set = (v) => { values[key] = v; changed(); };
    if (kind === 'checkbox') {
      el = h('input', { type: 'checkbox', id: cid, checked: get() === '1' || get() === 'true', onchange: (e) => set(e.target.checked ? '1' : '0') });
    } else if (kind === 'select') {
      el = h('select', { id: cid, onchange: (e) => set(e.target.value) }, h('option', { value: '' }, ''), f.allowed.map((a) => h('option', { value: a }, a)));
      el.value = get();
    } else if (kind === 'textarea') {
      el = h('textarea', { id: cid, rows: '3', oninput: (e) => set(e.target.value) });
      el.value = get();
    } else if (kind === 'ref') {
      const dl = h('datalist', { id: cid + '-list' });
      el = h('input', { type: 'text', id: cid, list: cid + '-list', autocomplete: 'off', value: get(), oninput: async (e) => {
        set(e.target.value);
        const r = await call('GET', `${rbase.replace(/\/records$/, '')}/lookup/${enc(key)}?q=${enc(e.target.value)}`);
        if (r.ok) mount(dl, lookupOptions(r.data).map((o) => h('option', { value: o.id }, o.title)));
      } });
      return h('span', {}, el, dl);
    } else {
      const type = kind === 'date' ? 'date' : kind === 'time' ? 'time' : 'text';
      // a money field (the catalog's currency, names table S1 / S3): shown as money, and what is typed is read as the person's locale
      // writes it (or canonically) and kept as the canonical decimal text
      const money = kind === 'number' && isMoney(f);
      const cur = () => resolveCurrency(f, form, values, masked);
      el = h('input', { type, id: cid, autocomplete: 'off', value: get(), inputmode: kind === 'number' ? 'decimal' : null, placeholder: kind === 'datetime' ? 'yyyy-mm-ddThh:mm:ssZ' : null, oninput: (e) => set(money ? (parseMoney(e.target.value, pageLocale(), cur()) ?? e.target.value) : e.target.value) });
      if (money) {
        const shown = () => moneyText(get(), scaleOf(f), cur(), pageLocale()) ?? get();
        el.value = shown();
        el.addEventListener('blur', () => { el.value = shown(); });
      }
    }
    return el;
  }

  function fieldBlock(f) {
    const c = control(f);
    controls.set(f.key, c);
    const labelFor = c.id ? c.id : (c.querySelector && c.querySelector('input')?.id) || null;
    const hid = `help-${++uid}`;
    if (f.help && c.setAttribute && c.tagName !== 'SPAN') c.setAttribute('aria-describedby', hid);
    const w = h('div', { class: 'field', 'data-field': f.key },
      h('label', { for: labelFor }, f.label || f.name, h('span', { class: 'req', hidden: true, 'aria-label': t('frm.required') }, ' *'), f.masked ? h('span', { class: 'tag warn' }, t('frm.masked')) : null),
      c, f.help ? h('small', { id: hid }, f.help) : null);
    wrappers.set(f.key, w);
    return w;
  }

  function groupBlock(item) {
    const holder = h('div', { class: 'scroll group', 'data-group': item.name });
    const draw = () => {
      const lines = groupLines(form, item.name, values);
      const members = item.fields;
      const ro = !canSave || members.every((m) => !isEditable(m));
      mount(holder, h('table', {}, h('thead', {}, h('tr', {}, members.map((m) => h('th', {}, m.label || m.name)), ro ? null : h('th', {}, h('span', { class: 'sr' }, t('frm.group.remove'))))),
        h('tbody', {}, lines.map((line, i) => h('tr', {},
          members.map((m) => {
            // a money column of the group (names table M11): each row's amount in its own row's currency, or the record's
            const money = isMoney(m) && controlKind(m) === 'number';
            const cur = () => resolveCurrency(m, form, values, masked, line);
            const inp = h('input', { type: 'text', value: line[m.key], disabled: ro || !isEditable(m), 'aria-label': t('frm.group.line_aria', { field: m.label || m.name, n: i + 1 }), oninput: (e) => { line[m.key] = money ? (parseMoney(e.target.value, pageLocale(), cur()) ?? e.target.value) : e.target.value; setGroupLines(form, item.name, values, lines); changed(); } });
            if (money) {
              const shown = () => moneyText(line[m.key], scaleOf(m), cur(), pageLocale()) ?? line[m.key];
              inp.value = shown();
              inp.addEventListener('blur', () => { inp.value = shown(); });
            }
            return h('td', {}, inp);
          }),
          ro ? null : h('td', {}, button(t('pg.edit.sub_remove'), () => { lines.splice(i, 1); setGroupLines(form, item.name, values, lines); draw(); changed(); }, { class: 'small', 'aria-label': t('frm.group.remove_aria', { n: i + 1, group: item.name }) })))))),
      ro ? null : button(t('frm.group.add'), () => { lines.push({}); setGroupLines(form, item.name, values, lines); draw(); changed(); }, { class: 'small group-add', 'aria-label': t('frm.group.add_aria', { group: item.name }) }));
    };
    draw();
    for (const m of item.fields) wrappers.set(m.key, holder);
    return h('fieldset', { class: 'fld' }, h('legend', {}, item.name), holder);
  }

  async function save(overrideEtag) {
    mount(conflict);
    mount(status);
    applyStates();
    const need = missingRequired(form, values, states);
    if (need.length) return say(t('frm.need_values', { list: need.map((f) => f.label || f.name).join(t('sep.comma')) }), true);
    const fields = changedFields(form, before, values, states);
    if (!isNew && !Object.keys(fields).length) return say(t('frm.nothing_changed'));
    if (isNew && !idInput.value.trim()) return say(t('frm.need_id'), true);
    const rid = isNew ? idInput.value.trim() : id;
    // a new record is created whole (PUT with If-None-Match); a change sends only the fields that changed (PATCH with If-Match)
    const r = isNew
      ? await call('PUT', `${rbase}/${enc(rid)}`, { fields }, { 'If-None-Match': '*' })
      : await call('PATCH', `${rbase}/${enc(rid)}`, { fields }, { 'If-Match': overrideEtag || etag });
    if (r.ok) {
      etag = r.etag;
      masked = r.data.masked || [];
      before = valuesOf(form, r.data);
      values = clone(before);
      showSaved(savedEl, r.data);
      say(isNew ? t('pg.edit.saved_created') : t('frm.saved'));
      if (isNew) location.hash = `${here}/r/${enc(rid)}`;
      return;
    }
    if (r.status === 412 && r.data.current) return showConflict(r.data.current, r.data.etag);
    say(problemText(r), true);
  }

  function showConflict(current, theirEtag) {
    const theirs = valuesOf(form, current);
    const rows = conflictRows(form, values, theirs);
    say(t('pg.edit.changed_elsewhere'), true);
    mount(conflict, h('section', { class: 'card conflict', 'aria-labelledby': 'conflict-title' },
      h('h2', { id: 'conflict-title', tabindex: '-1' }, t('pg.edit.conflict')),
      h('p', {}, rows.length ? t('frm.conflict.both') : t('pg.edit.same_now')),
      h('div', { class: 'scroll' }, h('table', { id: 'conflict-table' },
        h('thead', {}, h('tr', {}, h('th', {}, t('frm.conflict.field')), h('th', {}, t('frm.conflict.yours')), h('th', {}, t('frm.conflict.theirs')))),
        h('tbody', {}, rows.map((x) => h('tr', { 'data-field': x.key }, h('td', {}, x.label), h('td', { class: 'mine' }, x.mine), h('td', { class: 'theirs' }, x.theirs)))))),
      h('div', { class: 'toolbar' },
        button(t('pg.edit.use_theirs'), () => { values = clone(theirs); before = clone(theirs); etag = theirEtag; mount(conflict); showSaved(savedEl, current); say(t('pg.edit.loaded_theirs')); redraw(); }, { id: 'take-theirs' }),
        button(t('pg.edit.keep_mine'), () => save(theirEtag), { id: 'keep-mine' }),
        button(t('confirm.cancel'), () => mount(conflict), { id: 'cancel-conflict', class: 'primary' }))));
    // Overwriting someone else's change is never the nudged choice: Cancel has the focus.
    document.getElementById('cancel-conflict')?.focus();
  }

  async function remove() {
    const ok = await confirmBox({ title: t('frm.delete.title'), lines: [t('frm.delete.line', { id, form: form.title || formName })], expert: `DELETE ${rbase}/${id}\nIf-Match: ${etag}`, confirmLabel: t('frm.delete.yes') });
    if (!ok) return;
    const r = await call('DELETE', `${rbase}/${enc(id)}`, undefined, { 'If-Match': etag });
    if (r.ok) { location.hash = here; return; }
    if (r.status === 412 && r.data.current) return showConflict(r.data.current, r.data.etag);
    say(problemText(r), true);
  }

  function redraw() {
    wrappers.clear();
    controls.clear();
    mount(main, ...page());
    applyStates();
    main.focus();
  }

  /** Dismisses a conflict that is showing, else leaves for the list. */
  function cancel() {
    if (conflict.children.length) { mount(conflict); say(t('frm.conflict.dismissed')); } else location.hash = here;
  }

  /** Next and Previous: the record before or after this one in the list's order (the first few thousand records are searched). */
  async function step(dir) {
    const ids = [];
    let cursor = null;
    for (let page = 0; page < 3; page += 1) {
      const r = await call('GET', `${rbase}?page_size=1000${cursor ? `&cursor=${enc(cursor)}` : ''}`);
      if (!r.ok) return say(problemText(r), true);
      ids.push(...r.data.items.map((x) => x.id));
      cursor = r.data.next;
      if (!cursor) break;
    }
    const at = ids.indexOf(String(id));
    if (at < 0) return say(t('frm.neighbour.lost'), true);
    const to = ids[at + dir];
    if (to === undefined) return say(t('frm.neighbour.none'));
    location.hash = `${here}/r/${enc(to)}`;
  }

  /** What a button control of the form does: its built-in action, or null where it cannot be done (the button is then off). */
  function actionOf(name) {
    switch (name) {
      case 'save': return canSave ? () => save() : null;
      case 'cancel': return cancel;
      case 'new': return form.capabilities.create ? () => { location.hash = `${here}/new`; } : null;
      case 'delete': return !isNew && form.capabilities.delete ? remove : null;
      case 'next': return isNew ? null : () => step(1);
      case 'previous': return isNew ? null : () => step(-1);
      default: return null;
    }
  }

  function page() {
    // a form written with controls (form/1, W2a) is drawn from its tree; any other form from its sections, as ever
    const nb = form.controls
      ? h('div', { class: 'ctl-grid ctl-root' }, renderControls(form, { field: fieldBlock, group: groupBlock, action: actionOf }))
      : layout(form).map((b) => h('section', { class: 'card' },
        b.title ? h('h2', {}, b.title) : null,
        b.items.map((it) => (it.kind === 'group' ? groupBlock(it) : fieldBlock(it.field)))));
    return [
      h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/apps' }, t('page.apps')), ' / ', h('a', { href: link(db, app) }, loaded.app.title || app), ' / ', h('a', { href: here }, form.title || formName), ' / ', isNew ? t('pg.edit.crumb_new') : id),
      h('h1', {}, isNew ? t('frm.edit.new', { form: form.title || formName }) : `${form.title || formName}: ${id}`),
      savedEl,
      isNew ? h('div', { class: 'field' }, h('label', { for: 'record-id' }, t('pg.rec.col.id')), idInput) : null,
      canSave ? null : h('p', { class: 'tag' }, t('frm.read_only')),
      nb, status, conflict,
      h('div', { class: 'toolbar' },
        canSave ? button(t('action.formedit.save.label'), () => save(), { id: 'save', class: 'primary' }) : null,
        !isNew && form.capabilities.delete ? button(t('action.formedit.delete.label'), remove, { id: 'delete', class: 'danger' }) : null,
        h('a', { href: here, class: 'button', id: 'back-list' }, t('action.formedit.back.label'))),
    ];
  }
  useTable(FORM_EDIT, {
    save: () => save(),
    cancel,
    delete: remove,
    reload: () => formEditPage(main, db, app, formName, id),
    'add.row': () => document.querySelector('.group-add')?.click(),
    back: () => { location.hash = here; },
    home: () => { location.hash = '#/'; },
  }, { canSave, canDelete: !isNew && form.capabilities.delete });
  redraw();
  setFlags({ canSave });
}

// ---- a saved query of an app -------------------------------------------------------------------------

export async function appQueryPage(main, db, app, query) {
  let panel = null; // the chart panel of "Chart this result", while it is open
  const chartHost = h('div', { id: 'query-chart' });
  whenLeaving(() => { if (panel) panel.dispose(); });
  let chartParams = null;
  /** "Chart this result": the whole answer of the query as asked (every page of a held answer, up to the chart limit), drawn. */
  const openChart = () => {
    if (!chartParams) return;
    if (panel) panel.dispose();
    const params = chartParams;
    panel = chartPanel({
      load: async () => loadAll(await call('POST', `${base(db, app)}/queries/${enc(query)}/run`, { params, page_size: 1000 }), (id, cursor) => `${base(db, app)}/results/${enc(id)}?cursor=${enc(cursor)}&page_size=1000`, 5000),
      // a developer may save the chart as a tile of a dashboard; a person who only uses the app cannot deploy
      saver: atLeast(db, 'developer') ? { db, query, tree: null, params } : null,
    });
    mount(chartHost, panel.el);
    panel.el.scrollIntoView({ block: 'nearest' });
  };
  useTable(QUERYVIEW, { refresh: () => appQueryPage(main, db, app, query), chart: openChart, home: () => { location.hash = '#/'; } }, { hasAnswer: false });
  const r = await call('GET', base(db, app));
  if (!r.ok) return mount(main, errorBox(problemText(r)));
  const m = r.data.menu.find((x) => x.query === query);
  if (!m) return mount(main, errorBox(t('frm.no_such_report')));
  const inputs = (m.params || []).map((p) => ({ p, el: h('input', { type: 'text', id: 'qp-' + p.name, autocomplete: 'off', 'aria-label': p.label || p.name }) }));
  const out = h('div', { id: 'query-result' });
  const params = () => Object.fromEntries(inputs.filter((x) => x.el.value !== '').map((x) => [x.p.name, x.el.value]));
  const run = async () => {
    const a = await call('POST', `${base(db, app)}/queries/${enc(query)}/run`, { params: params() });
    if (!a.ok) return mount(out, errorBox(problemText(a)));
    chartParams = params();
    if (panel) panel.dispose();
    panel = null;
    mount(chartHost);
    setFlags({ hasAnswer: true });
    mount(out, h('div', { class: 'scroll' }, h('table', { id: 'query-table' },
      h('thead', {}, h('tr', {}, a.data.columns.map((c) => h('th', {}, c.heading || c.name)))),
      h('tbody', {}, a.data.rows.map((row) => h('tr', {}, row.map((c) => h('td', {}, cellText(c, false)))))))),
    h('p', {}, t('frm.query.rows', { n: a.data.row_count })),
    h('div', { class: 'toolbar' }, button(t('action.queryview.chart.label'), openChart, { id: 'query-chart-open' })));
  };
  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/apps' }, t('page.apps')), ' / ', h('a', { href: link(db, app) }, r.data.title || app), ' / ', m.label),
    h('h1', {}, m.title || m.label),
    h('form', { class: 'toolbar', onsubmit: (e) => { e.preventDefault(); run(); } },
      inputs.map((x) => h('div', { class: 'field' }, h('label', { for: x.el.id }, x.p.label || x.p.name, x.p.required ? ' *' : ''), x.el)),
      h('button', { type: 'submit', class: 'primary', id: 'run-query' }, t('frm.query.run')),
      button(t('action.report.csv.label'), async () => {
        const a = await fetch(`${BASE}${base(db, app)}/queries/${enc(query)}/run?format=csv`, { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': session.csrf }, body: JSON.stringify({ params: params() }) });
        if (a.ok) downloadText(`${query}.csv`, await a.text(), 'text/csv');
      }, { id: 'export-query' })),
    out, chartHost);
  main.focus();
}
