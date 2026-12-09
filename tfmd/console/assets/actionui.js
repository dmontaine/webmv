// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The drawing half of the action-table framework (the pure half is actions.js): the menu bar, the
// context menu, the help panel, the action finder, the confirmation box, and the one keyboard
// listener.  A page calls useTable(table, handlers, flags) when it appears; everything is made
// from the table.  Text only ever goes in as text nodes.

import { availability, contextModel, findActions, helpRows, keyIndex, keysOf, keyText, menuModel, resolveKey, typedMatches } from './actions.js';
import { announce, button, h, mount, rich } from './dom.js';
import { t } from './i18n.js';
import { GLOBAL } from './tables.js';

const state = { table: [], handlers: {}, flags: {}, bare: true, installed: false, menuOpen: null };

/** Every action in force: the global ones, then the page's. */
function actions() {
  return [...GLOBAL, ...state.table.filter((a) => !GLOBAL.includes(a))];
}

/** Whether the person is typing into a control (letters are letters there). */
function inField(el) {
  if (!el || !el.tagName) return false;
  const t = el.tagName.toLowerCase();
  return t === 'input' || t === 'textarea' || t === 'select' || el.isContentEditable === true;
}

/**
 * Runs an action by name: refuses with its reason when it is not available (said aloud as well as
 * shown), otherwise calls the page's handler.  `extra` goes to the handler (the row under a context menu).
 */
export function runAction(name, extra) {
  const a = actions().find((x) => x.name === name);
  if (!a) return false;
  const v = availability(a, extra && extra.row ? { ...state.flags, onRow: true } : state.flags);
  if (!v.enabled) {
    announce(t('action.unavailable', { label: a.label, why: v.why }));
    return false;
  }
  const own = { finder: openFinder, help: openHelp, home: () => { location.hash = '#/'; } };
  const fn = state.handlers[name] || own[name];
  if (!fn) {
    announce(t('action.not_here', { label: a.label }));
    return false;
  }
  closeMenus();
  fn(extra);
  return true;
}

function onKey(e) {
  if (e.defaultPrevented || e.isComposing) return;
  if (document.querySelector('dialog[open]')) return;
  const typing = inField(e.target) || !state.bare;
  const a = resolveKey(keyIndex(actions()), e, typing);
  if (!a) {
    if (e.key === 'Escape' && state.menuOpen) closeMenus();
    return;
  }
  // The browser would act on this key (Ctrl-S saves the page): the studio takes it.
  e.preventDefault();
  runAction(a.name);
}

/** Sets the page's table, its handlers (name -> function) and its flags; redraws the menu bar. */
export function useTable(table, handlers, flags, opts = {}) {
  state.table = table;
  state.handlers = handlers || {};
  state.flags = flags || {};
  state.bare = opts.bareKeys !== false;
  if (!state.installed) {
    state.installed = true;
    document.addEventListener('keydown', onKey);
    document.addEventListener('contextmenu', onContext);
    document.addEventListener('click', (e) => {
      if (!e.target.closest || !e.target.closest('.menu, .ctxmenu')) closeMenus();
    });
  }
  drawMenubar();
}

/** Changes the flags (an action becomes available or not) and redraws the menu bar. */
export function setFlags(flags) {
  state.flags = { ...state.flags, ...flags };
  drawMenubar();
}

const leaving = [];

/** Runs this when the page goes (a table lets go of what it holds on the server). */
export function whenLeaving(fn) {
  leaving.push(fn);
}

let leaveGuard = null;

/** A page with work that is not saved says so here: `dirty()` is true while leaving would lose something; null takes the guard away. */
export function setLeaveGuard(dirty) {
  leaveGuard = dirty;
}

/** True while the page showing holds changes that are not saved. */
export function hasUnsaved() {
  return Boolean(leaveGuard && leaveGuard());
}

/** The page has gone: only the global actions remain. */
export function leavePage() {
  for (const fn of leaving.splice(0)) fn();
  useTable([], {}, {});
}

export function currentActions() {
  return actions();
}

// ---- the menu bar -------------------------------------------------------------------------------

function closeMenus() {
  state.menuOpen = null;
  for (const ul of document.querySelectorAll('#menubar .menu ul')) ul.hidden = true;
  for (const b of document.querySelectorAll('#menubar .menu > button')) b.setAttribute('aria-expanded', 'false');
  const c = document.querySelector('.ctxmenu');
  if (c) c.remove();
}

function itemEl(it) {
  return h('li', { role: 'none' }, h('button', {
    type: 'button',
    role: 'menuitem',
    class: 'menuitem',
    'data-action': it.name,
    'aria-disabled': it.enabled ? null : 'true',
    title: it.enabled ? it.help : it.why,
    onclick: () => runAction(it.name),
  }, h('span', {}, it.label), it.key ? h('kbd', {}, it.key) : null, it.enabled ? null : h('small', { class: 'why' }, it.why)));
}

function drawMenubar() {
  const bar = document.getElementById('menubar');
  if (!bar) return;
  const model = menuModel(actions(), state.flags);
  mount(bar, h('nav', { 'aria-label': t('menubar.label'), class: 'menus' }, model.map((m) => {
    const ul = h('ul', { role: 'menu', 'aria-label': m.label, hidden: true }, m.items.map(itemEl));
    ul.hidden = true;
    return h('div', { class: 'menu', 'data-menu': m.menu },
      h('button', {
        type: 'button',
        'aria-haspopup': 'true',
        'aria-expanded': 'false',
        onclick: (e) => {
          const open = ul.hidden;
          closeMenus();
          ul.hidden = !open;
          e.currentTarget.setAttribute('aria-expanded', String(open));
          state.menuOpen = open ? m.menu : null;
        },
      }, m.label), ul);
  })));
}

// ---- the context menu ---------------------------------------------------------------------------

function onContext(e) {
  const row = e.target.closest ? e.target.closest('[data-context]') : null;
  if (!row) return;
  const items = contextModel(actions(), { ...state.flags, onRow: true });
  if (!items.length) return;
  e.preventDefault();
  closeMenus();
  const menu = h('div', { class: 'ctxmenu', role: 'menu', 'aria-label': t('ctxmenu.label') }, items.map((it) => h('button', {
    type: 'button',
    role: 'menuitem',
    class: 'menuitem',
    'aria-disabled': it.enabled ? null : 'true',
    title: it.enabled ? null : it.why,
    'data-action': it.name,
    onclick: () => { closeMenus(); runAction(it.name, { row }); },
  }, it.label)));
  document.body.append(menu);
  menu.style.insetInlineStart = Math.min(e.clientX, window.innerWidth - 220) + 'px';
  menu.style.top = Math.min(e.clientY, window.innerHeight - 40 * items.length) + 'px';
  menu.querySelector('button')?.focus();
}

// ---- dialogs ------------------------------------------------------------------------------------

function dialog(id, label, ...kids) {
  document.getElementById(id)?.remove();
  const d = h('dialog', { id, 'aria-label': label, class: 'box' }, ...kids);
  d.addEventListener('close', () => d.remove());
  document.body.append(d);
  d.showModal();
  return d;
}

/** The help panel: every action of this page with its keys and its words. */
export function openHelp() {
  const rows = helpRows(actions(), state.flags);
  dialog('help', t('help.title'),
    h('h2', {}, t('help.title')),
    h('p', {}, t('help.intro')),
    h('div', { class: 'scroll' }, h('table', {},
      h('thead', {}, h('tr', {}, h('th', {}, t('help.col.action')), h('th', {}, t('help.col.keys')), h('th', {}, t('help.col.does')))),
      h('tbody', {}, rows.map((r) => h('tr', { 'data-action': r.name },
        h('td', {}, r.label, r.menu ? h('span', { class: 'tag' }, r.menuLabel) : null),
        h('td', {}, r.keys.length ? r.keys.map((k) => h('kbd', {}, k)) : '-'),
        h('td', {}, r.help, r.enabled ? null : h('small', { class: 'why' }, t('help.not_now', { why: r.why })))))))),
    h('form', { method: 'dialog' }, h('button', { class: 'primary', autofocus: true }, t('dialog.close'))));
}

/** The action finder: type a few letters of what you want to do, Enter runs it. */
export function openFinder() {
  const q = h('input', { type: 'text', autocomplete: 'off', spellcheck: 'false', 'aria-label': t('finder.label'), id: 'finder-q', placeholder: t('finder.placeholder') });
  const list = h('ul', { class: 'finder-list', role: 'listbox', 'aria-label': t('finder.matches') });
  let hits = [];
  let at = 0;
  const draw = () => {
    hits = findActions(actions(), state.flags, q.value);
    at = Math.min(at, Math.max(0, hits.length - 1));
    mount(list, hits.length ? hits.map((x, i) => h('li', { role: 'option', 'aria-selected': String(i === at), class: i === at ? 'sel' : null, 'data-action': x.action.name },
      h('button', { type: 'button', class: 'menuitem', 'aria-disabled': x.enabled ? null : 'true', onclick: () => choose(x) },
        h('span', {}, x.action.label), keysOf(x.action).length ? h('kbd', {}, keyText(keysOf(x.action)[0])) : null,
        h('small', { class: 'why' }, x.enabled ? x.action.help : t('finder.not_now', { why: x.why }))))) : h('li', {}, t('finder.none')));
  };
  const choose = (x) => {
    d.close();
    runAction(x.action.name);
  };
  q.addEventListener('input', () => { at = 0; draw(); });
  q.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown') { at = Math.min(at + 1, hits.length - 1); draw(); e.preventDefault(); }
    else if (e.key === 'ArrowUp') { at = Math.max(at - 1, 0); draw(); e.preventDefault(); }
    else if (e.key === 'Enter' && hits[at]) { e.preventDefault(); choose(hits[at]); }
  });
  const d = dialog('finder', t('finder.label'), h('h2', {}, t('finder.label')), q, list);
  draw();
  q.focus();
}

/**
 * The confirmation box for what cannot be undone, is wide, or changes privilege (principle 2).  It
 * shows the exact action in plain words (and, for experts, the request itself); Cancel is the default
 * button; `typed` is a name the person must type before the confirming button works.  Resolves true
 * only when the confirming button was pressed.
 */
export function confirmBox({ title, lines, expert, confirmLabel, typed, stepUp }) {
  return new Promise((resolve) => {
    const ok = h('button', { type: 'button', class: 'danger', id: 'confirm-ok', onclick: () => d.close('ok') }, confirmLabel || t('confirm.confirm'));
    const cancel = h('button', { type: 'button', id: 'confirm-cancel', class: 'primary', autofocus: true, onclick: () => d.close('cancel') }, t('confirm.cancel'));
    const box = typed ? h('input', { type: 'text', id: 'confirm-typed', autocomplete: 'off', spellcheck: 'false', 'aria-label': t('confirm.type_aria', { name: typed }) }) : null;
    // a wide give (authz-b2) asks for a fresh second-factor code; the confirming button waits for six digits (and the typed name, when asked)
    const code = stepUp ? h('input', { type: 'text', id: 'confirm-stepup', inputmode: 'numeric', autocomplete: 'one-time-code', maxlength: '6', spellcheck: 'false', 'aria-label': t('confirm.stepup_aria') }) : null;
    const ready = () => (!box || typedMatches(box.value, typed)) && (!code || /^[0-9]{6}$/.test(code.value));
    if (box || code) {
      ok.setAttribute('aria-disabled', 'true');
      ok.disabled = true;
      for (const el of [box, code]) if (el) el.addEventListener('input', () => { ok.disabled = !ready(); });
    }
    const d = dialog('confirm', title, h('h2', {}, title), (lines || []).map((l) => h('p', {}, l)),
      expert ? h('details', {}, h('summary', {}, t('confirm.exact_request')), h('pre', {}, expert)) : null,
      box ? h('p', {}, h('label', { for: 'confirm-typed' }, rich('confirm.type_label', { name: h('code', {}, typed) })), box) : null,
      code ? h('p', {}, h('label', { for: 'confirm-stepup' }, t('confirm.stepup_label')), code) : null,
      h('div', { class: 'toolbar' }, cancel, ok));
    // with a step-up code asked, the answer is `{ code }` (truthy); otherwise true, as before
    d.addEventListener('close', () => resolve(d.returnValue === 'ok' ? (code ? { code: code.value } : true) : false));
  });
}
