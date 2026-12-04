// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The table's renderer (DOM): the WAI-ARIA grid over a source.  Three ways to show the same rows -
// scroll (a window of at most three viewports over a snapshot, or a growing run over a keyset source),
// pages (always available; page numbers when the count is known) and cards (a phone: paged cards with
// list roles, a long press selects).  The window, the keyboard and the selection are the pure modules;
// this file only puts their answers on the page.  Text nodes only; widths and positions are set through
// the CSSOM (the CSP has no style attributes).

import { announce, button, enc, h } from './dom.js';
import { cellText } from './formlib.js';
import { showMoney } from './moneylib.js';
import { fmtNumber, t } from './i18n.js';
import { ID_WIDTH, frozenOffsets, tableWidth, widthOf } from './tablelayout.js';
import { actionOf, move } from './tablekeys.js';
import { byDistance, geometry, pagesOf, scrollTopFor, visibleRange, padding } from './tablewindow.js';

let uid = 0;

/**
 * opts: form, source, selection, here (the list's address), rtl, rowH, getLayout(), getColumns(),
 * header(cols) -> the header cells, onOpen(id), onHeader(key, what), phone() -> true on a phone.
 * Returns { el, render, redraw, setMode, goTo, activeId, rows, destroy }.
 */
export function createGrid(opts) {
  const { form, source, selection, here, rtl = false, rowH = 36 } = opts;
  const id = `tbl${(uid += 1)}`;
  let mode = 'scroll'; // scroll | paged
  let page = 0; // paged: the page shown
  let cols = [];
  let pos = { row: 0, col: 0 }; // row -1 is the header
  let raf = 0;
  let viewH = 0;
  let lastError = null;
  let rendered = [];
  let hasFocus = false;

  const colgroupHead = h('colgroup');
  const colgroupBody = h('colgroup');
  const headRow = h('tr', { role: 'row', 'aria-rowindex': '1' });
  const headTable = h('table', { role: 'presentation' }, colgroupHead, h('thead', {}, headRow));
  const head = h('div', { class: 'tbl-head' }, headTable);
  const body = h('tbody', {});
  const bodyTable = h('table', { id: 'records-table', role: 'presentation' }, colgroupBody, body);
  const scroller = h('div', { class: 'tbl-scroll' }, bodyTable);
  const cards = h('ul', { class: 'tbl-cards', role: 'list', hidden: true });
  const state = h('div', { class: 'tbl-state', role: 'status' });
  const pager = h('p', { class: 'tbl-pager', hidden: true });
  const grid = h('div', { class: 'tbl-grid', role: 'grid', tabindex: '0', id, 'aria-label': t('tbl.label', { title: form.title || form.name }) }, head, scroller);
  const el = h('div', { class: 'tbl' }, grid, cards, state, pager);

  const isPhone = () => Boolean(opts.phone && opts.phone());
  // A keyset source has no true scroll bar: it is shown a page at a time, and a phone too
  const effectiveMode = () => (isPhone() || source.mode === 'keyset' ? 'paged' : mode);
  const rowCount = () => (source.mode === 'snapshot' ? source.total : source.loaded);
  const cellId = (r, c) => `${id}-r${r}c${c}`;

  // ---- columns and the header ----------------------------------------------------------------------

  function layoutColumns() {
    const layout = opts.getLayout();
    cols = opts.getColumns();
    const widths = [ID_WIDTH, ...cols.map((f) => widthOf(layout, f.key))];
    for (const group of [colgroupHead, colgroupBody]) {
      group.replaceChildren();
      for (const w of widths) {
        const c = h('col');
        c.style.width = `${w}px`;
        group.append(c);
      }
    }
    const total = `${tableWidth(cols, layout)}px`;
    headTable.style.width = total;
    bodyTable.style.width = total;
    headRow.replaceChildren(...opts.header(cols).map((th, i) => { th.setAttribute('aria-colindex', String(i + 1)); th.id = cellId(0, i); return th; }));
    const offsets = frozenOffsets(cols, layout);
    for (let i = 0; i < headRow.children.length; i += 1) markFrozen(headRow.children[i], i, offsets);
    el.setAttribute('data-cols', String(cols.length + 1));
    grid.setAttribute('aria-colcount', String(cols.length + 1));
  }

  function markFrozen(cell, i, offsets) {
    if (i < offsets.length) {
      cell.className = `${cell.className} tbl-frozen`.trim();
      cell.style.insetInlineStart = `${offsets[i]}px`;
    }
  }

  // ---- one row -----------------------------------------------------------------------------------------

  function buildRow(rec, index) {
    const layout = opts.getLayout();
    const offsets = frozenOffsets(cols, layout);
    const masked = rec.masked || [];
    const tds = [
      h('td', { role: 'gridcell', id: cellId(index + 2, 0) }, h('a', { href: `${here}/r/${enc(rec.id)}`, class: 'open-row', tabindex: '-1' }, rec.id)),
      ...cols.map((f, i) => h('td', { role: 'gridcell', id: cellId(index + 2, i + 1), title: null }, showMoney(f, form, rec) ?? cellText(rec.fields[f.key], masked.includes(f.key)))),
    ];
    tds.forEach((td, i) => { td.setAttribute('aria-colindex', String(i + 1)); markFrozen(td, i, offsets); });
    const tr = h('tr', { role: 'row', 'aria-rowindex': String(index + 2), 'data-context': 'row', 'data-id': rec.id, 'aria-selected': selection.has(rec.id) ? 'true' : 'false' }, tds);
    if (selection.has(rec.id)) tr.className = 'tbl-selected';
    tr.addEventListener('click', (e) => onRowClick(e, rec.id, index));
    return tr;
  }

  function placeholder(index) {
    const tr = h('tr', { role: 'row', 'aria-rowindex': String(index + 2), 'aria-busy': 'true', class: 'tbl-loading' });
    for (let i = 0; i <= cols.length; i += 1) tr.append(h('td', { role: 'gridcell', id: cellId(index + 2, i) }));
    return tr;
  }

  function onRowClick(e, rid, index) {
    if (e.target && e.target.closest && e.target.closest('a')) return;
    setActive({ row: index, col: pos.col }, false);
    if (e.ctrlKey || e.metaKey) selection.toggle(rid);
    else if (e.shiftKey) selection.extend(rid, source.ids());
    else selection.only(rid);
    paintSelection();
    grid.focus();
  }

  // ---- scroll mode: the window ---------------------------------------------------------------------------

  function measure() {
    const natural = Math.max(1, rowCount()) * rowH;
    const room = typeof window !== 'undefined' && window.innerHeight ? Math.floor(window.innerHeight * 0.62) : 520;
    viewH = Math.max(rowH * 3, Math.min(natural, room));
    scroller.style.height = `${viewH}px`;
  }

  function renderScroll() {
    const total = rowCount();
    const g = geometry(total, rowH, viewH);
    const top = scroller.scrollTop || 0;
    const range = visibleRange(top, g);
    const pad = padding(top, range, g);
    bodyTable.style.setProperty('--tbl-before', `${pad.before}px`);
    bodyTable.style.setProperty('--tbl-after', `${pad.after}px`);
    const rows = [];
    for (let i = range.first; i < range.last; i += 1) {
      const rec = source.row(i);
      rows.push(rec ? rowEl(rec, i) : placeholder(i));
    }
    // the focused row stays in the page while it is scrolled out (the grid names it as its active cell)
    if (pos.row >= 0 && (pos.row < range.first || pos.row >= range.last)) {
      const rec = source.row(pos.row);
      if (rec) { const pin = buildRow(rec, pos.row); pin.className = 'tbl-pin'; rows.push(pin); }
    }
    body.replaceChildren(...rows);
    rendered = rows;
    if (source.mode === 'snapshot') source.ensure(byDistance(pagesOf(range, source.pageSize), Math.floor(range.top / source.pageSize)));
    else if (source.hasAfter() && range.last >= total - g.rowsInView) source.loadNext().then((r) => { if (r) render(); });
    return range;
  }

  const cache = new Map();
  function rowEl(rec, i) {
    const key = `${rec.id}\u0000${i}\u0000${selection.has(rec.id)}\u0000${cols.map((f) => f.key).join()}`;
    let r = cache.get(key);
    if (!r) {
      r = buildRow(rec, i);
      cache.set(key, r);
      if (cache.size > 400) cache.delete(cache.keys().next().value);
    }
    return r;
  }

  // ---- paged mode and cards ----------------------------------------------------------------------------------

  function pageCountNow() {
    return source.mode === 'snapshot' ? Math.max(1, source.pageCount()) : Math.max(1, source.pageCount());
  }

  function currentPageRows() {
    if (source.mode === 'snapshot') { source.ensure([page]); return source.pageRows(page); }
    return source.pageRows(page);
  }

  function renderPaged() {
    const rows = currentPageRows();
    const base = source.mode === 'snapshot' ? page * source.pageSize : page * source.pageSize;
    bodyTable.style.setProperty('--tbl-before', '0px');
    bodyTable.style.setProperty('--tbl-after', '0px');
    if (rows === null) { body.replaceChildren(...Array.from({ length: Math.min(source.pageSize, 8) }, (_, i) => placeholder(base + i))); rendered = []; } else {
      const els = rows.map((rec, i) => buildRow(rec, base + i));
      body.replaceChildren(...els);
      rendered = els;
    }
    paintPager();
    return rows;
  }

  function paintPager() {
    const known = source.mode === 'snapshot' && source.exact;
    const pages = pageCountNow();
    const prev = button(t('tbl.page.prev'), () => goPage(page - 1), { id: 'prev-page', disabled: page <= 0 && !source.hasBefore() });
    const next = button(t('tbl.page.next'), () => goPage(page + 1), { id: 'next-page', disabled: known ? page >= pages - 1 : !source.hasAfter() && page >= pages - 1 });
    const label = known ? h('span', { class: 'tbl-page-of', 'aria-live': 'polite' }, t('tbl.page.of', { page: fmtNumber(page + 1), pages: fmtNumber(pages) })) : h('span', { class: 'tbl-page-of', 'aria-live': 'polite' }, t('tbl.page.n', { page: fmtNumber(page + 1) }));
    pager.replaceChildren(prev, label, next);
    pager.hidden = false;
  }

  async function goPage(p) {
    if (source.mode === 'snapshot') {
      if (p < 0 || p >= Math.max(1, source.pageCount())) return;
      page = p;
    } else if (p < 0) {
      if (!source.hasBefore() || !(await source.loadPrev())) return;
      page = 0;
    } else if (p > page) {
      // a keyset source goes by cursor: the next page is read, the run keeps a bounded number of pages
      if (page >= source.pageCount() - 1) {
        if (!source.hasAfter() || !(await source.loadNext())) return;
        page = source.pageCount() - 1;
      } else {
        page = p;
      }
    } else if (p < page) {
      page = p;
    } else {
      return;
    }
    pos = { row: page * source.pageSize, col: 0 };
    render();
    announce(t('tbl.page.n', { page: fmtNumber(page + 1) }));
  }

  function renderCards() {
    const rows = currentPageRows() || [];
    cards.hidden = false;
    grid.hidden = true;
    cards.replaceChildren(...rows.map((rec) => {
      const li = h('li', { class: 'tbl-card', role: 'listitem', 'data-id': rec.id, 'aria-selected': selection.has(rec.id) ? 'true' : 'false' },
        h('a', { href: `${here}/r/${enc(rec.id)}`, class: 'open-row' }, rec.id),
        h('dl', {}, cols.slice(0, 4).map((f) => [h('dt', {}, f.label || f.name), h('dd', {}, showMoney(f, form, rec) ?? cellText(rec.fields[f.key], (rec.masked || []).includes(f.key)))])));
      let timer = 0;
      li.addEventListener('pointerdown', () => { timer = setTimeout(() => { selection.toggle(rec.id); li.setAttribute('aria-selected', selection.has(rec.id) ? 'true' : 'false'); li.className = selection.has(rec.id) ? 'tbl-card tbl-selected' : 'tbl-card'; paintState(); }, 500); });
      for (const ev of ['pointerup', 'pointerleave', 'pointercancel']) li.addEventListener(ev, () => clearTimeout(timer));
      return li;
    }));
    paintPager();
  }

  // ---- state line ----------------------------------------------------------------------------------------------

  function paintState() {
    const c = source.info().count;
    const parts = [];
    if (lastError) parts.push(h('p', { class: 'error', role: 'alert' }, lastError, ' ', button(t('tbl.retry'), () => opts.retry && opts.retry(), { id: 'tbl-retry', class: 'small' })));
    else if (source.mode === null) parts.push(h('p', { class: 'tbl-loading-text' }, t('tbl.loading')));
    else if (rowCount() === 0 && !source.hasAfter()) parts.push(h('p', { id: 'no-records' }, opts.filtered && opts.filtered() ? t('frm.list.no_match') : t('pg.rec.none')));
    if (c && c.kind === 'capped') parts.push(h('p', { class: 'tbl-capped' }, t('tbl.count.capped', { n: fmtNumber(c.cap) })));
    if (c && c.kind === 'unknown') parts.push(h('p', { class: 'tbl-capped' }, t('tbl.count.unknown')));
    if (source.changed) parts.push(h('p', { class: 'notice', role: 'status' }, t('tbl.changed'), ' ', button(t('tbl.refresh'), () => opts.retry && opts.retry(), { class: 'small' })));
    if (selection.size > 0) parts.push(h('p', { class: 'tbl-selection', role: 'status' }, t('tbl.selected', { n: selection.size }), ' ', button(t('tbl.select.clear'), () => { selection.clear(); paintSelection(); }, { class: 'small' })));
    state.replaceChildren(...parts);
  }

  function paintSelection() {
    for (const tr of rendered) {
      const rid = tr.getAttribute && tr.getAttribute('data-id');
      if (rid) { const on = selection.has(rid); tr.setAttribute('aria-selected', on ? 'true' : 'false'); tr.className = on ? 'tbl-selected' : (tr.className === 'tbl-pin' ? 'tbl-pin' : ''); }
    }
    cache.clear();
    paintState();
  }

  // ---- the active cell and the keyboard -------------------------------------------------------------------------

  function rowIdAt(r) {
    const rec = r >= 0 ? source.row(r) : null;
    return rec ? rec.id : null;
  }

  function setActive(next, scroll = true) {
    pos = { row: next.row, col: next.col };
    const cid = pos.row < 0 ? cellId(0, pos.col) : cellId(pos.row + 2, pos.col);
    grid.setAttribute('aria-activedescendant', cid);
    if (scroll && pos.row >= 0 && effectiveMode() === 'scroll') {
      const g = geometry(rowCount(), rowH, viewH);
      const top = scroller.scrollTop || 0;
      const first = visibleRange(top, g).top;
      if (pos.row < first) scroller.scrollTop = scrollTopFor(pos.row, g);
      else if (pos.row >= first + g.rowsInView - 1) scroller.scrollTop = scrollTopFor(pos.row - g.rowsInView + 2, g);
    }
    for (const c of el.querySelectorAll ? el.querySelectorAll('.tbl-active') : []) c.className = c.className.replace('tbl-active', '').trim();
    render();
    const cell = el.querySelector ? el.querySelector(`#${cid}`) : null;
    if (cell) cell.className = `${cell.className} tbl-active`.trim();
  }

  async function onKey(e) {
    if (e.target !== grid) return;
    if (pos.row < 0 && e.altKey && e.shiftKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight') && pos.col > 0) {
      e.preventDefault();
      opts.onHeader(cols[pos.col - 1].key, e.key === 'ArrowRight' ? 'wider' : 'narrower');
      return;
    }
    if (pos.row < 0 && e.altKey && e.key === 'ArrowDown' && pos.col > 0) { e.preventDefault(); opts.onHeader(cols[pos.col - 1].key, 'filter'); return; }
    const action = actionOf(e, { rtl });
    if (!action) return;
    e.preventDefault();
    const rows = rowCount();
    const dims = { rows: rows + 1, cols: cols.length + 1, page: Math.max(2, Math.floor(viewH / rowH)) };
    if (action === 'open') {
      if (pos.row < 0) { if (pos.col > 0) opts.onHeader(cols[pos.col - 1].key, 'sort'); return; }
      const rid = rowIdAt(pos.row);
      if (rid !== null) opts.onOpen(rid);
      return;
    }
    if (action === 'select' || action === 'toggle') {
      if (pos.row < 0) { if (pos.col > 0) opts.onHeader(cols[pos.col - 1].key, 'sort'); return; }
      const rid = rowIdAt(pos.row);
      if (rid !== null) { selection.toggle(rid); paintSelection(); }
      return;
    }
    if (action === 'select.all') { selection.all(source.ids()); paintSelection(); return; }
    if (action === 'clear') { selection.clear(); paintSelection(); return; }
    const m = move({ row: pos.row + 1, col: pos.col }, action, dims);
    if (m.edge === 'end' && source.mode !== 'snapshot' && source.hasAfter()) {
      if (effectiveMode() === 'scroll') { await source.loadNext(); render(); } else await goPage(page + 1);
      return;
    }
    if (m.edge === 'start' && pos.row === 0 && source.mode !== 'snapshot' && source.hasBefore()) {
      const r = await source.loadPrev();
      if (r) { pos = { row: pos.row + r.added, col: pos.col }; scroller.scrollTop = (scroller.scrollTop || 0) + r.added * rowH; render(); }
      return;
    }
    if (action === 'extend.down' || action === 'extend.up') {
      const rid = rowIdAt(m.row - 1);
      if (rid !== null) { selection.extend(rid, source.ids()); paintSelection(); }
    }
    if (effectiveMode() === 'paged' && m.row - 1 >= (page + 1) * source.pageSize && m.edge === null) { await goPage(page + 1); return; }
    setActive({ row: m.row - 1, col: m.col });
  }

  grid.addEventListener('keydown', onKey);
  grid.addEventListener('focus', () => { hasFocus = true; if (!grid.getAttribute('aria-activedescendant')) setActive(pos, false); });
  grid.addEventListener('blur', () => { hasFocus = false; });
  scroller.addEventListener('scroll', () => {
    head.scrollLeft = scroller.scrollLeft;
    if (!raf) raf = (typeof requestAnimationFrame === 'function' ? requestAnimationFrame : (f) => setTimeout(f, 0))(() => { raf = 0; render(); });
  });

  // ---- render -------------------------------------------------------------------------------------------------------

  function render() {
    const m = effectiveMode();
    el.className = m === 'paged' ? 'tbl tbl-paged' : 'tbl tbl-windowed';
    if (source.mode === null) { paintState(); return; }
    if (!cols.length || cols.length + 1 !== Number(grid.getAttribute('aria-colcount'))) layoutColumns();
    const exact = source.mode === 'snapshot';
    grid.setAttribute('aria-rowcount', exact ? String(rowCount() + 1) : '-1');
    if (m === 'scroll') {
      cards.hidden = true; grid.hidden = false; scroller.hidden = false; pager.hidden = true;
      measure();
      renderScroll();
    } else if (isPhone()) {
      scroller.hidden = true;
      renderCards();
    } else {
      cards.hidden = true; grid.hidden = false; scroller.hidden = false;
      measure();
      renderPaged();
    }
    paintState();
  }

  return {
    el,
    grid,
    render,
    /** Rebuilds the columns (a new layout) and the rows. */
    redraw() { cols = []; cache.clear(); render(); },
    setMode(next) { mode = next; page = 0; scroller.scrollTop = 0; render(); },
    mode: () => effectiveMode(),
    /** Scrolls so that row `i` is at the top (a new offset from a seek or an expired held result). */
    goTo(i) {
      pos = { row: Math.max(0, i), col: pos.col };
      if (effectiveMode() === 'scroll') { measure(); scroller.scrollTop = scrollTopFor(i, geometry(rowCount(), rowH, viewH)); } else page = Math.floor(i / source.pageSize);
      render();
    },
    activeId: () => rowIdAt(pos.row),
    nextPage: () => goPage(page + 1),
    hasNextPage: () => effectiveMode() === 'paged' && (source.mode === 'snapshot' ? page < source.pageCount() - 1 : page < source.pageCount() - 1 || source.hasAfter()),
    focus: () => grid.focus(),
    setError(text) { lastError = text; paintState(); },
    /** The rows in the page now, and the viewport's: what the budget test looks at. */
    stats: () => ({ rendered: body.children.length, viewRows: Math.ceil(viewH / rowH) }),
    destroy() { clearTimeout(raf); },
  };
}
