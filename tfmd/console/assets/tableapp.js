// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The table of a form's list, put together (DOM): the source, the grid, the header with its filters and
// chips, the column chooser, the toolbar with the search box, the saved views and the mode.  The first use
// of the table control (table design, round 2a): a form's list in the studio's app pages.  Nothing is
// sorted, filtered or counted here: the page asks the server and shows what it says.

import { call } from './api.js';
import { announce, button, enc, h, problemText } from './dom.js';
import { currentMeta, fmtNumber, t } from './i18n.js';
import { createSelection } from './tableselect.js';
import { createChooser } from './tablecols.js';
import { createGrid } from './tablegrid.js';
import { createHeader } from './tablehead.js';
import { isComplete, listSort, nextSort, toggleNatural } from './tablefilter.js';
import { columnsFor, layoutBody, stateOfView, viewBody, viewName, widthAfter, withWidth, widthOf } from './tablelayout.js';
import { createSource } from './tablesource.js';

// Scroll or pages: kept while the studio stays open, never in the browser's storage (the studio keeps nothing there).
let chosenMode = 'scroll';

function remembered() {
  return chosenMode;
}

function remember(mode) {
  chosenMode = mode;
}

/**
 * ctx: db, app, form (the frozen form), formName, here (the list's address), params (the page's query),
 * caps (the form's capabilities), flags(next) -> sets the action flags.
 * Returns { el, start, actions } - `el` goes into the page, `start()` reads the layout, the views and the first page.
 */
export function createTablePage(ctx) {
  const { db, app, form, formName, here } = ctx;
  const base = `/dbs/${enc(db)}/apps/${enc(app)}/forms/${enc(formName)}`;
  const rtl = currentMeta().dir === 'rtl';
  const st = {
    sort: ctx.params.get('sort') ? ctx.params.get('sort').split(',').filter(Boolean) : listSort(form),
    filters: [],
    q: ctx.params.get('q') || '',
  };
  let layout = { widths: {}, frozen: 0 };
  let views = [];
  let canSaveForApp = false;
  let saveTimer = 0;
  let resizing = null;
  const root = h('div', { class: 'tbl-root' });
  const selection = createSelection();
  const chipsBox = h('div', { class: 'tbl-chips-box' });
  const countEl = h('span', { id: 'tbl-count', class: 'tbl-count', 'aria-live': 'polite' });
  const viewsBox = h('div', { class: 'tbl-views' });

  let grid;
  let header;
  let chooser;
  const source = createSource({
    call,
    base,
    anchorId: () => (grid ? grid.activeId() : null),
    emit: (name, d) => {
      if (!grid) return;
      if (name === 'page') grid.render();
      if (name === 'reanchored') { if (d.offset !== null && d.offset !== undefined) grid.goTo(d.offset); else grid.render(); announce(t('tbl.reanchored')); }
      if (name === 'changed') grid.render();
      if (name === 'error') grid.setError(problemText(d));
      paintCount();
    },
  });

  // ---- the address keeps the search and the sort, so a reload comes back to the same list ---------------

  function updateAddress() {
    const p = new URLSearchParams();
    if (st.q) p.set('q', st.q);
    if (st.sort.length) p.set('sort', st.sort.join(','));
    const qs = p.toString();
    // Only while the address still names this list: a load that finishes after the person has gone elsewhere writes nothing.
    if (typeof location !== 'undefined' && String(location.hash).split('?')[0] !== here) return;
    if (typeof history !== 'undefined' && history.replaceState) history.replaceState(null, '', qs ? `${here}?${qs}` : here);
  }

  function paintCount() {
    const c = source.info().count;
    if (c && c.kind === 'exact') countEl.textContent = t('tbl.count.exact', { n: c.value });
    else if (c && c.kind === 'capped') countEl.textContent = t('tbl.count.capped', { n: fmtNumber(c.cap) });
    else if (c && c.kind === 'unknown') countEl.textContent = t('tbl.count.unknown');
    else countEl.textContent = '';
    if (ctx.flags) ctx.flags({ hasNext: grid ? grid.hasNextPage() : false });
  }

  async function reload() {
    grid.setError(null);
    selection.clear();
    paintChips();
    updateAddress();
    const r = await source.open({ sort: st.sort, filters: st.filters.filter(isComplete), q: st.q });
    if (r.stale) return;
    if (!r.ok) { grid.render(); grid.setError(problemText(r.error)); paintCount(); return; }
    grid.render();
    paintCount();
    announce(countEl.textContent);
  }

  function paintChips() {
    chipsBox.replaceChildren(header.chips());
    grid.redraw();
  }

  // ---- the layout is the person's: kept by the server, a moment after the last change --------------------

  function saveLayout() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      const r = await call('PUT', `${base}/table/layout`, layoutBody(layout, form));
      if (!r.ok) grid.setError(problemText(r));
    }, 400);
  }

  function applyLayout(next, save = true, repaintChooser = false) {
    layout = next;
    grid.redraw();
    if (repaintChooser) chooser.repaint();
    if (save) saveLayout();
  }

  function resize(key, delta, done) {
    if (!resizing || resizing.key !== key) resizing = { key, w: widthOf(layout, key) };
    layout = withWidth(layout, key, resizing.w + delta);
    grid.redraw();
    if (done) { resizing = null; saveLayout(); }
  }

  // ---- the parts ------------------------------------------------------------------------------------------------

  header = createHeader({
    form,
    source,
    rtl,
    root,
    state: () => st,
    focusGrid: () => grid && grid.focus(),
    onSort: (key, extend) => { st.sort = nextSort(st.sort, key, extend); grid.redraw(); reload(); },
    onNatural: (key) => { st.sort = toggleNatural(st.sort, key); grid.redraw(); reload(); },
    onFilters: (filters) => { st.filters = filters; grid.redraw(); reload(); },
    onWidth: resize,
  });
  chooser = createChooser({
    form,
    root,
    getLayout: () => layout,
    onLayout: applyLayout,
    onReset: () => { applyLayout({ widths: {}, frozen: 0 }, false, true); call('DELETE', `${base}/table/layout`); },
    focusGrid: () => grid && grid.focus(),
  });
  grid = createGrid({
    form,
    source,
    selection,
    here,
    rtl,
    getLayout: () => layout,
    getColumns: () => columnsFor(form, layout),
    header: (cols) => header.build(cols),
    onOpen: (id) => { location.hash = `${here}/r/${enc(id)}`; },
    onHeader: (key, what) => {
      if (what === 'sort') { st.sort = nextSort(st.sort, key, false); grid.redraw(); reload(); }
      if (what === 'filter') header.openFilter(key, root.querySelector ? root.querySelector(`[data-filter="${key}"]`) : null);
      if (what === 'wider' || what === 'narrower') applyLayout(widthAfter(layout, key, what === 'wider' ? 16 : -16, rtl));
    },
    phone: () => typeof matchMedia === 'function' && matchMedia('(max-width: 40rem)').matches,
    filtered: () => st.q !== '' || st.filters.some(isComplete),
    retry: () => reload(),
  });
  grid.setMode(remembered());

  // ---- the toolbar -------------------------------------------------------------------------------------------------

  const q = h('input', { type: 'text', id: 'list-q', value: st.q, autocomplete: 'off', 'aria-label': t('action.formlist.search.label'), placeholder: t('frm.list.search_ph') });
  const search = h('form', { role: 'search', onsubmit: (e) => { e.preventDefault(); st.q = q.value; reload(); } },
    h('div', { class: 'field' }, h('label', { for: 'list-q' }, t('action.formlist.search.label')), q),
    h('button', { type: 'submit' }, t('action.formlist.search.label')));
  const modeBtn = button(t('tbl.mode.paged'), () => toggleMode(), { id: 'tbl-mode', class: 'small', 'aria-pressed': 'false' });
  const colsBtn = button(t('tbl.columns'), (e) => chooser.open(e.currentTarget), { id: 'tbl-columns', class: 'small', 'aria-haspopup': 'dialog' });
  const bar = h('div', { class: 'toolbar tbl-bar' }, search,
    ctx.caps.create ? h('a', { href: `${here}/new`, class: 'button primary', id: 'new-record' }, t('action.formlist.new.label')) : null,
    h('div', { class: 'tbl-tools' }, countEl, modeBtn, colsBtn, button(t('tbl.refresh'), () => reload(), { class: 'small', id: 'tbl-refresh' })),
    viewsBox);

  function toggleMode() {
    const next = remembered() === 'paged' ? 'scroll' : 'paged';
    remember(next);
    grid.setMode(next);
    paintMode();
  }

  function paintMode() {
    const paged = remembered() === 'paged';
    modeBtn.setAttribute('aria-pressed', paged ? 'true' : 'false');
    modeBtn.textContent = paged ? t('tbl.mode.scroll') : t('tbl.mode.paged');
  }

  // ---- saved views ---------------------------------------------------------------------------------------------------

  const viewSelect = h('select', { id: 'tbl-views', 'aria-label': t('tbl.views') });
  viewSelect.addEventListener('change', () => {
    const v = views.find((x) => `${x.scope}:${x.name}` === viewSelect.value);
    if (!v) return;
    const s = stateOfView(v);
    st.sort = s.sort;
    st.filters = s.filters;
    st.q = s.q;
    q.value = s.q;
    if (Array.isArray(v.columns) && v.columns.length) layout = { ...layout, columns: v.columns };
    grid.redraw();
    reload();
  });

  function paintViews() {
    const opts = [h('option', { value: '' }, t('tbl.views.none')), ...views.map((v) => h('option', { value: `${v.scope}:${v.name}` }, v.scope === 'app' ? `${v.title} (${t('tbl.views.app_tag')})` : v.title))];
    viewSelect.replaceChildren(...opts);
    const title = h('input', { type: 'text', id: 'tbl-view-title', autocomplete: 'off', 'aria-label': t('tbl.views.name') });
    const forApp = canSaveForApp ? h('label', { class: 'check' }, h('input', { type: 'checkbox', id: 'tbl-view-app' }), t('tbl.views.for_app')) : null;
    const save = button(t('tbl.views.save'), async () => {
      const name = title.value.trim();
      if (!name) { title.focus(); return; }
      const app_ = forApp ? forApp.querySelector('input').checked : false;
      const r = await call('PUT', `${base}/table/views/${enc(viewName(name))}`, viewBody(name, st, form, layout, app_));
      if (!r.ok) { grid.setError(problemText(r)); return; }
      announce(t('tbl.views.saved'));
      title.value = '';
      await loadViews();
    }, { class: 'small', id: 'tbl-view-save' });
    const remove = button(t('tbl.views.delete'), async () => {
      const v = views.find((x) => `${x.scope}:${x.name}` === viewSelect.value);
      if (!v) return;
      const r = await call('DELETE', `${base}/table/views/${enc(v.name)}${v.scope === 'app' ? '?scope=app' : ''}`);
      if (!r.ok) { grid.setError(problemText(r)); return; }
      announce(t('tbl.views.removed'));
      await loadViews();
    }, { class: 'small', id: 'tbl-view-delete' });
    viewsBox.replaceChildren(h('div', { class: 'field' }, h('label', { for: 'tbl-views' }, t('tbl.views')), viewSelect), h('div', { class: 'tbl-viewsave' }, title, forApp, save, remove));
  }

  async function loadViews() {
    const r = await call('GET', `${base}/table/views`);
    if (r.ok) { views = r.data.items || []; canSaveForApp = Boolean(r.data.can_save_for_app); }
    paintViews();
  }

  // ---- go -----------------------------------------------------------------------------------------------------------------

  const el = h('div', { class: 'tbl-page' }, bar, chipsBox, root);
  root.append(grid.el);

  async function start() {
    paintMode();
    const [l] = await Promise.all([call('GET', `${base}/table/layout`), loadViews()]);
    if (l.ok && l.data.layout) layout = { widths: {}, frozen: 0, ...l.data.layout };
    await reload();
  }

  return {
    el,
    start,
    grid,
    source,
    search: () => q.focus(),
    refresh: () => reload(),
    openRow: (row) => { const a = row && row.querySelector ? row.querySelector('a.open-row') : null; if (a) a.click(); },
    columns: () => chooser.open(colsBtn),
    views: () => viewSelect.focus(),
    mode: toggleMode,
    next: () => grid.nextPage(),
    destroy: () => { clearTimeout(saveTimer); grid.destroy(); source.release(); },
  };
}
