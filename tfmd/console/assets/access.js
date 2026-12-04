// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// My access (studio design principle 5, the owner's "what may I do here, and why"): for every signed-in
// person, read only, in plain words - their role, the databases they hold a role in and how each is
// narrowed, the encrypted fields they read in clear, the ai flag, whether admin mode is on, and their
// own tokens.  It shows permissions rather than probing them, and uses two reads: GET /system/session/access
// and GET /system/tokens.  The one thing a person sets here is their own language and locale (E11a):
// PATCH /system/session/preferences, which changes how the studio words and formats things for them only.

import { useTable } from './actionui.js';
import { call, listAll, session } from './api.js';
import { announce, errorBox, field, h, input, mount, problemText } from './dom.js';
import { accessSections } from './adminlib.js';
import { onRoute, say } from './adminui.js';
import { t } from './i18n.js';
import { offeredLanguages, pageLanguage } from './i18nui.js';
import { ACCESS } from './tables.js';

/** The form for the person's language and locale; saving it re-words the whole studio at once. */
function languageCard(a) {
  const status = h('div', { id: 'language-status', role: 'status' });
  const lang = h('select', {}, [h('option', { value: '' }, t('access.lang.browser'))].concat(offeredLanguages().map((l) => h('option', { value: l.lang }, l.name || l.lang))));
  lang.value = a.language || '';
  const locale = input({ value: a.locale || '', placeholder: 'fr-CA', maxlength: '35' });
  const save = async (e) => {
    e.preventDefault();
    const r = await call('PATCH', '/system/session/preferences', { language: lang.value || null, locale: locale.value.trim() || null });
    if (!r.ok) return say(status, problemText(r), true);
    session.language = r.data.language || null;
    session.locale = r.data.locale || null;
    announce(t('access.lang.saved'));
    // The page is drawn again in the language now in force (the route reloads the catalogs when they changed).
    window.dispatchEvent(new Event('hashchange'));
  };
  return h('section', { class: 'card access-section', 'data-section': 'language', 'aria-label': t('access.lang.title') },
    h('h2', {}, t('access.lang.title')),
    h('p', {}, t('access.lang.intro', { language: pageLanguage().name })),
    h('form', { id: 'language-form', onsubmit: save },
      field('language-pick', t('access.lang.language'), lang, t('access.lang.language_hint')),
      field('locale-pick', t('access.lang.locale'), locale, t('access.lang.locale_hint')),
      // S2: which locale the SERVER writes this person's reports in (their own when it has a table, else the system's)
      h('p', { id: 'report-locale', class: 'hint' }, t('access.lang.reports_use', { locale: a.report_locale || '' })),
      h('button', { type: 'submit', class: 'primary', id: 'language-save' }, t('access.lang.save'))),
    status);
}

export async function accessPage(main) {
  const [a, tk] = await Promise.all([call('GET', '/system/session/access'), listAll('/system/tokens')]);
  if (!onRoute('access')) return; // the person went elsewhere while this was being read
  if (!a.ok) return mount(main, h('h1', {}, t('page.access')), errorBox(problemText(a)));
  const sections = accessSections(a.data, tk.ok ? tk.data.items : []);
  mount(main,
    h('h1', {}, t('page.access')),
    h('p', {}, t('access.intro')),
    sections.map((s) => h('section', { class: 'card access-section', 'data-section': s.id, 'aria-label': s.title },
      h('h2', {}, s.title),
      h('ul', { class: 'plain' }, s.lines.map((l) => h('li', {}, l))))),
    languageCard(a.data));
  useTable(ACCESS, { refresh: () => accessPage(main) }, {});
  main.focus();
}
