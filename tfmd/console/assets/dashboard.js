// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// A dashboard of the project (dashboard/1, C10 and C11): tiles on a 4-column grid that stacks to one column at phone width, each the
// answer of a SAVED QUERY drawn as a chart, one big figure or a table.  A developer reaches one at #/db/D/dashboards/NAME and each
// tile runs through `POST /dbs/D/queries/Q/run` with the developer's rights; a person reaches it through an app's menu at
// #/db/D/apps/A/d/NAME and each tile runs through the APP's route, with the app's rights - they see only what the app lets them.
// A tile that fails says why inside its own box and the others still draw.

import { setFlags, useTable, whenLeaving } from './actionui.js';
import { call } from './api.js';
import { chartCard, loadAll } from './chart.js';
import { MAX_POINTS, answerWithRerun, figureOf, missingValues, prepare, queriesOf, refuseRows, runTilePool, startValues, tableOf, tileClass, tileKind, tileParams } from './chartlib.js';
import { announce, button, enc, errorBox, h, input, mount, problemText } from './dom.js';
import { t } from './i18n.js';
import { DASHBOARD } from './tables.js';
import { controlOf } from './reportviewlib.js';

const PAGE = 1000;

/** The dashboards of the live deployment (a developer's list): [{ name, def }]. */
async function liveDashboards(db) {
  const dep = await call('GET', `/dbs/${enc(db)}/deployments`);
  if (!dep.ok) return dep;
  if (dep.data.live === null || dep.data.live === undefined) return { ok: true, data: [] };
  const src = await call('GET', `/dbs/${enc(db)}/deployments/${enc(String(dep.data.live))}?source=true`);
  if (!src.ok) return src;
  const out = [];
  for (const f of src.data.files || []) {
    if (f.kind !== 'dashboard') continue;
    try { out.push({ name: f.name, def: JSON.parse(f.text) }); } catch (e) { /* a damaged file is not listed: the check names it */ }
  }
  return { ok: true, data: out };
}

/** The dashboards of the live deployment, as cards (a developer's door). */
export async function dashboardListPage(main, db) {
  const r = await liveDashboards(db);
  if (!r.ok) return mount(main, errorBox(problemText(r)));
  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/' }, t('nav.databases')), ' / ', h('a', { href: `#/db/${enc(db)}` }, db), ' / ', t('dash.crumb')),
    h('h1', {}, t('dash.list.title')),
    r.data.length === 0
      ? h('p', { id: 'no-dashboards' }, t('dash.list.none'))
      : h('ul', { class: 'cards', id: 'dashboard-list' }, r.data.map((x) => h('li', {},
        h('a', { href: `#/db/${enc(db)}/dashboards/${enc(x.name)}`, class: 'card-link', 'data-dashboard': x.name },
          h('strong', {}, x.def.title || x.name), h('span', { class: 'tag' }, x.name),
          h('small', {}, t('dash.list.tiles', { n: (x.def.tiles || []).length })))))));
  main.focus();
}

/** One dashboard: its values (when it asks for any), its tiles. `app` is the app's name when a person reaches it through the menu. */
export async function dashboardPage(main, db, name, app) {
  let def;
  if (app) {
    const r = await call('GET', `/dbs/${enc(db)}/apps/${enc(app)}`);
    if (!r.ok) return mount(main, errorBox(problemText(r)));
    def = r.data.menu.find((m) => m.dashboard === name);
    if (!def) return mount(main, errorBox(t('dash.not_in_app')));
  } else {
    const r = await liveDashboards(db);
    if (!r.ok) return mount(main, errorBox(problemText(r)));
    const f = r.data.find((x) => x.name === name);
    if (!f) return mount(main, errorBox(t('dash.not_found', { name })));
    def = f.def;
  }
  const decls = def.params || [];
  const tiles = def.tiles || [];
  const values = startValues(decls);
  const base = app ? `/dbs/${enc(db)}/apps/${enc(app)}` : `/dbs/${enc(db)}`;
  const queryPath = (q) => `${base}/queries/${enc(q)}/run`;
  const morePath = (id, cursor) => `${base}/results/${enc(id)}?cursor=${enc(cursor)}&page_size=${PAGE}`;
  const back = app ? `#/db/${enc(db)}/apps/${enc(app)}` : `#/db/${enc(db)}/dashboards`;
  const grid = h('div', { class: 'dash', id: 'dash-grid' });
  const status = h('div', { id: 'dash-status', role: 'status' });
  let drawn = []; // the cards of the last run, to dispose
  let showData = false;
  let timer = null;
  let running = 0; // the number of the latest run: an older run takes no more tiles
  let going = 0; // runs not yet finished (a replaced run's started tiles finish): the refresh timer waits for none

  const dispose = () => { for (const c of drawn) c.dispose(); drawn = []; };
  whenLeaving(() => { dispose(); if (timer) clearInterval(timer); timer = null; });

  /** Runs one tile's saved query as this door allows: the whole answer or what the tile needs of it. */
  async function answerOf(tile, kind) {
    // the server holds only a few answers per person: one that was let go (404 query.result_not_found) is asked for once more
    return answerWithRerun(async () => {
      const first = await call('POST', queryPath(tile.query), { params: tileParams(tile, values, decls), page_size: PAGE });
      if (kind === 'table') return first.ok ? { ok: true, data: first.data } : first;
      return loadAll(first, morePath, MAX_POINTS);
    });
  }

  async function drawTile(tile, i, body) {
    const kind = tileKind(tile);
    const r = await answerOf(tile, kind);
    if (!r.ok) return mount(body, errorBox(problemText(r)));
    if (kind === 'chart') {
      const prep = prepare(tile.chart, r.data);
      if (!prep.ok) return mount(body, h('p', { class: 'error', role: 'alert', 'data-code': prep.code }, prep.text));
      const card = chartCard(prep, tile.title);
      mount(body, card.el);
      drawn.push(card);
      card.toggleData(showData);
      return card.draw();
    }
    if (kind === 'figure') {
      if ((Number(r.data.row_count) || 0) > MAX_POINTS) {
        const refused = refuseRows(r.data.row_count);
        return mount(body, h('p', { class: 'error', role: 'alert', 'data-code': refused.code }, refused.text));
      }
      const f = figureOf(tile.figure, r.data);
      if (!f.ok) return mount(body, h('p', { class: 'error', role: 'alert', 'data-code': f.code }, f.text));
      return mount(body, h('p', { class: 'figure', 'data-figure': String(i) }, h('span', { class: 'figure-value' }, f.text), h('span', { class: 'figure-label' }, f.label)));
    }
    const tb = tableOf(tile.table || {}, r.data);
    if (!tb.ok) return mount(body, h('p', { class: 'error', role: 'alert', 'data-code': tb.code }, tb.text));
    return mount(body, h('div', { class: 'scroll' }, h('table', { class: 'tile-table' },
      h('caption', { class: 'sr' }, tile.title),
      h('thead', {}, h('tr', {}, tb.headings.map((x) => h('th', { scope: 'col' }, x)))),
      h('tbody', {}, tb.rows.map((row) => h('tr', {}, row.map((c) => h('td', {}, c))))))),
    tb.total > tb.shown ? h('p', { class: 'hint' }, t('dash.table.more', { shown: tb.shown, total: tb.total })) : null);
  }

  async function run() {
    const missing = missingValues(decls, values);
    if (missing.length) return mount(status, errorBox(t('dash.needs', { names: missing.join(t('sep.comma')) })));
    mount(status, h('p', {}, t('dash.working')));
    const mine = ++running;
    dispose();
    const bodies = tiles.map((tile, i) => {
      const id = `tile-${i}`;
      const body = h('div', { class: 'tile-body' }, h('p', { class: 'hint' }, t('dash.tile.loading')));
      return { body, el: h('section', { class: tileClass(tile), id, 'data-tile': String(i), 'data-kind': tileKind(tile), 'aria-labelledby': `${id}-h` }, h('h2', { id: `${id}-h` }, tile.title), body) };
    });
    mount(grid, bodies.map((b) => b.el));
    going += 1;
    try {
      // three tiles at a time, each finished (its query and all its pages) before the next starts; a replaced run takes no more
      await runTilePool(tiles.length, (i) => drawTile(tiles[i], i, bodies[i].body), () => mine === running);
    } finally {
      going -= 1;
    }
    if (mine !== running) return;
    mount(status, h('p', { class: 'hint', id: 'dash-done' }, t('dash.done', { n: tiles.length, queries: queriesOf(def).length })));
    announce(t('dash.done', { n: tiles.length, queries: queriesOf(def).length }));
  }

  const controls = decls.map((d) => {
    const c = controlOf(d.type);
    const id = `dash-p-${d.name}`;
    const label = d.label || d.name;
    if (c.tag === 'checkbox') {
      const box = h('input', { type: 'checkbox', id, checked: values[d.name], onchange: (e) => { values[d.name] = e.target.checked; } });
      return h('div', { class: 'field', 'data-param': d.name }, h('label', { for: id }, label), box);
    }
    const box = input({ id, type: c.tag, inputmode: c.mode === 'text' ? null : c.mode, value: values[d.name], oninput: (e) => { values[d.name] = e.target.value; } });
    return h('div', { class: 'field', 'data-param': d.name }, h('label', { for: id }, label, d.required ? ' *' : ''), box);
  });

  useTable(DASHBOARD, {
    refresh: () => run(),
    data: () => {
      showData = !showData;
      for (const c of drawn) c.toggleData(showData);
    },
    back: () => { location.hash = back; },
    home: () => { location.hash = '#/'; },
  }, { hasCharts: tiles.some((x) => x.chart) });
  setFlags({ hasCharts: tiles.some((x) => x.chart) });

  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, app
      ? [h('a', { href: '#/apps' }, t('page.apps')), ' / ', h('a', { href: back }, app), ' / ', def.title || name]
      : [h('a', { href: '#/' }, t('nav.databases')), ' / ', h('a', { href: `#/db/${enc(db)}` }, db), ' / ', h('a', { href: back }, t('dash.crumb')), ' / ', def.title || name]),
    h('h1', {}, def.title || name),
    h('form', { class: 'toolbar', onsubmit: (e) => { e.preventDefault(); run(); } },
      controls,
      h('button', { type: 'submit', id: 'dash-run', class: 'primary' }, t('dash.show')),
      button(t('chart.data.show_all'), () => { showData = !showData; for (const c of drawn) c.toggleData(showData); }, { id: 'dash-data' })),
    status,
    grid);
  if (def.refresh_seconds) timer = setInterval(() => { if (document.visibilityState !== 'hidden' && going === 0) run(); }, def.refresh_seconds * 1000);
  main.focus();
  await run();
}

