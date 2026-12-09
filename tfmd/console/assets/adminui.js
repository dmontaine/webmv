// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// What the administration pages share: sending a plan (shown first, Cancel the default, the name
// typed for what is destructive), the line that says whether admin mode is on, the [?] help bubble,
// and the status line.  Text only ever goes in as text nodes.

import { confirmBox } from './actionui.js';
import { call, isAdmin, isElevated, secondsLeft } from './api.js';
import { t } from './i18n.js';
import { announce, errorBox, h, mount, problemText, rich } from './dom.js';

/**
 * True while the address names this page: `onRoute('people', 'ann')` for #/people/ann.  A page that has
 * to read something first checks it before it draws, so an answer that arrives after the person went
 * elsewhere (or after a change they made was redrawn late) is dropped instead of covering the new page.
 */
export function onRoute(...parts) {
  const path = String(location.hash).replace(/^#/, '').split('?')[0];
  const got = path.split('/').filter(Boolean).map((p) => { try { return decodeURIComponent(p); } catch (e) { return p; } });
  return got.length === parts.length && got.every((p, i) => p === parts[i]);
}

/** m:ss for a number of seconds. */
export function clock(s) {
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/**
 * Shows a plan (adminlib.plan) in the confirmation box and, only if the person pressed the confirming
 * button, sends exactly what it showed.  Resolves null when the person cancelled (nothing was sent),
 * else the API's answer.
 */
export async function runPlan(p) {
  const ok = await confirmBox({ title: p.title, lines: p.lines, expert: p.expert, confirmLabel: p.confirmLabel, typed: p.typed, stepUp: !!p.stepUp });
  if (!ok) return null;
  // a wide give carries the person's fresh second-factor code (authz-b2 F7)
  const body = p.body === null ? undefined : (ok && ok.code ? { ...p.body, step_up: { code: ok.code } } : p.body);
  return call(p.method, p.path, body, p.headers || undefined);
}

/** Says something in a status area, as text, and aloud: an error is red, an answer green. */
export function say(area, text, bad) {
  mount(area, bad ? errorBox(text) : h('p', { class: 'ok' }, text));
  announce(text);
}

/** Says what came of a plan: the API's refusal in words, or `okText`; nothing when the person cancelled. */
export function sayResult(area, r, okText) {
  if (r === null) return say(area, t('admin.nothing_changed'));
  if (!r.ok) return say(area, problemText(r), true);
  return say(area, okText);
}

/** The line at the top of an administration page: whether admin mode is on and how long is left. */
export function elevationNote() {
  if (isElevated()) {
    return h('p', { id: 'elevation-note', class: 'crumbs' }, rich('admin.elevation.on', { time: h('strong', {}, clock(secondsLeft())) }));
  }
  return h('p', { id: 'elevation-note', class: 'crumbs' }, isAdmin() ? t('admin.elevation.own_rights') : t('admin.elevation.not_admin'), isAdmin() ? h('a', { href: '#/elevate' }, t('admin.elevation.enter')) : null);
}

/**
 * A [?] button that opens a help text beside it, in plain words.  The text is a paragraph shown only
 * while the button is pressed (aria-expanded); it is text, never markup.
 */
export function helpBubble(label, ...paras) {
  const body = h('div', { class: 'help', hidden: true, role: 'note' }, paras.map((para) => h('p', {}, para)));
  const btn = h('button', {
    type: 'button',
    class: 'small help-toggle',
    'aria-expanded': 'false',
    'aria-label': t('admin.help.what_is', { label }),
    title: t('admin.help.what_is_this'),
    onclick: () => {
      const open = body.hidden;
      body.hidden = !open;
      btn.setAttribute('aria-expanded', String(open));
    },
  }, '?');
  return { btn, body };
}
