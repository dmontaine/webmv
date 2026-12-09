// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// People (studio design section 5): who has an account, what each may do, and the changes an admin
// makes to them.  Administration: the pages work only in admin mode (the page says so and offers the
// way in).  Every change is built first as a plan (adminlib.js), shown as what will be sent in plain
// words with Cancel the default, and only then sent; the destructive ones need the name typed.  Only
// the public API is used: /system/users, /system/users/{name}/grants/{db}, /dbs/{db}/grant-targets, /system/tokens.
// Every text is a catalog message (`ppl.*`).

import { call, listAll } from './api.js';
import { announce, button, enc, errorBox, field, h, input, mount, problemText, timeEl } from './dom.js';
import { t } from './i18n.js';
import { useTable } from './actionui.js';
import { requireAdmin } from './admin.js';
import { elevationNote, helpBubble, onRoute, runPlan, say, sayResult } from './adminui.js';
import { ADMIN_PRIVILEGES, LADDER, RIGHTS, buildGrantBody, dbAdminPlan, presetPrivileges, privilegePreset, privilegesPlan, createUserPlan, grantLines, grantPlan, grantShort, grantState, isLocked, ladderOf, presetBody, revokePlan, rightName, roleName, signInState, sortUsers, sourceLines, tokenPlan, userLine, userPlan } from './adminlib.js';
import { PEOPLE, PERSON } from './tables.js';

// ---- the list of people ---------------------------------------------------------------------------------------

export function peoplePage(main) {
  return requireAdmin(main, t('page.people'), () => peopleBody(main));
}

async function peopleBody(main) {
  const r = await listAll('/system/users');
  if (!onRoute('people')) return; // the person went elsewhere while this was being read: do not draw over the new page
  if (!r.ok) return mount(main, errorBox(problemText(r)));
  const now = Date.now();
  const status = h('div', { id: 'people-status', role: 'status' });
  const users = sortUsers(r.data.items);
  const rows = users.map((u) => h('tr', { 'data-user': u.name, 'data-context': 'person' },
    h('td', {},
      h('a', { href: `#/people/${enc(u.name)}`, class: 'person-link' }, u.name),
      u.role === 'admin' ? h('span', { class: 'tag' }, t('rolename.admin')) : null,
      h('small', { class: 'row-note' }, userLine(u))),
    h('td', {}, u.display || ''),
    h('td', {}, Object.entries(u.grants || {}).length ? Object.entries(u.grants).map(([d, g]) => h('div', { class: 'grant-cell' }, `${d}: ${grantShort(g)}`)) : '-'),
    h('td', { class: 'state' }, signInState(u, now)),
    h('td', { class: 'locked' }, isLocked(u, now) ? t('word.yes') : t('word.no')),
    h('td', { class: 'totp' }, u.totp_enrolled ? t('word.yes') : t('word.no')),
    h('td', {}, u.last_signin_at ? timeEl(u.last_signin_at) : t('ppl.never'))));

  const nn = input({ 'aria-label': t('ppl.new.name_aria') });
  const nd = input({ 'aria-label': t('ppl.new.display_aria') });
  const na = h('input', { type: 'checkbox', id: 'new-admin' });
  const add = async () => {
    const name = nn.value.trim();
    if (!name) return say(status, t('ppl.new.need_name'), true);
    const p = createUserPlan({ name, display: nd.value.trim(), admin: na.checked });
    const rr = await runPlan(p);
    if (rr && rr.ok) {
      await peopleBody(main);
      const st = document.getElementById('people-status') || status;
      mount(st, h('p', { class: 'ok' }, t('ppl.new.added', { name })), rr.data && rr.data.one_time_password ? h('p', {}, t('ppl.otp'), h('code', { id: 'one-time' }, rr.data.one_time_password)) : null);
      announce(t('ppl.new.added_said', { name }));
    } else sayResult(status, rr, '');
  };

  mount(main,
    h('h1', {}, t('page.people')),
    elevationNote(),
    h('p', {}, t('ppl.intro')),
    status,
    h('div', { class: 'scroll' }, h('table', { id: 'people-table' },
      h('thead', {}, h('tr', {}, ['person', 'name', 'dbs', 'signin', 'locked', 'totp', 'last'].map((c) => h('th', {}, t(`ppl.col.${c}`))))),
      h('tbody', {}, rows))),
    h('form', { class: 'card', id: 'add-person', onsubmit: (e) => { e.preventDefault(); add(); } },
      h('h2', {}, t('action.people.add.label')),
      field('new-name', t('ppl.new.f.name'), nn, t('ppl.new.f.name_hint')), field('new-display', t('ppl.new.f.display'), nd),
      h('p', {}, na, ' ', h('label', { for: 'new-admin' }, t('ppl.new.f.admin'))),
      h('button', { type: 'submit', class: 'primary', id: 'add-go' }, t('ppl.new.review'))));
  useTable(PEOPLE, {
    refresh: () => peopleBody(main),
    add: () => nn.focus(),
    open: (x) => { const row = x && x.row; if (row && row.getAttribute('data-user')) location.hash = `#/people/${enc(row.getAttribute('data-user'))}`; },
  }, {});
  main.focus();
}

// ---- one person -----------------------------------------------------------------------------------------------

export function personPage(main, name) {
  return requireAdmin(main, t('ppl.person'), () => personBody(main, name));
}

async function personBody(main, name) {
  const [ur, dr, tr] = await Promise.all([listAll('/system/users'), listAll('/dbs'), listAll('/system/tokens?all=true')]);
  if (!onRoute('people', name)) return; // the person went elsewhere while this was being read: do not draw over the new page
  if (!ur.ok) return mount(main, errorBox(problemText(ur)));
  const u = ur.data.items.find((x) => x.name === name);
  if (!u) return mount(main, h('h1', {}, t('ppl.person')), errorBox(t('ppl.nobody', { name })), h('p', {}, h('a', { href: '#/people' }, t('action.person.people.label'))));
  const now = Date.now();
  const live = u.state !== 'removed';
  const dbs = dr.ok ? dr.data.items.map((d) => d.name) : Object.keys(u.grants || {});
  const tokens = tr.ok ? tr.data.items.filter((k) => k.user === name) : [];
  const status = h('div', { id: 'person-status', role: 'status' });
  const editor = h('div', { id: 'grant-editor' });
  const reload = () => personBody(main, name);

  /** Sends a plan after the person confirmed it; says what came of it; redraws the page when it changed. */
  const act = async (p, okText) => {
    const rr = await runPlan(p);
    if (rr && rr.ok) {
      await reload();
      const st = document.getElementById('person-status') || status;
      mount(st, h('p', { class: 'ok' }, okText), rr.data && rr.data.one_time_password ? h('p', {}, t('ppl.their_otp'), h('code', { id: 'one-time' }, rr.data.one_time_password)) : null);
      announce(okText);
    } else sayResult(status, rr, okText);
  };
  const doLock = () => act(userPlan(isLocked(u, now) ? 'unlock' : 'lock', u), isLocked(u, now) ? t('ppl.done.unlocked', { name }) : t('ppl.done.locked', { name }));
  const doPassword = () => act(userPlan('reset.password', u), t('ppl.done.password', { name }));
  const doTotp = () => act(userPlan('reset.totp', u), t('ppl.done.totp', { name }));
  const doAdminPw = () => act(userPlan('reset.admin', u), t('ppl.done.admin_pw', { name }));
  const doRole = () => act(userPlan(u.role === 'admin' ? 'adminrole.take' : 'adminrole.give', u), u.role === 'admin' ? t('ppl.done.role_taken', { name }) : t('ppl.done.role_given', { name }));
  const doAi = () => act(userPlan(u.ai ? 'ai.off' : 'ai.on', u), u.ai ? t('ppl.done.ai_off', { name }) : t('ppl.done.ai_on', { name }));
  const doApi = () => act(userPlan(u.api ? 'api.off' : 'api.on', u), u.api ? t('ppl.done.api_off', { name }) : t('ppl.done.api_on', { name }));
  const doRemove = () => act(userPlan('remove', u), t('ppl.done.removed', { name }));
  const service = u.kind === 'service';

  const flags = { live, hasTotp: live && u.totp_enrolled, holdsAdmin: live && u.role === 'admin' };
  const btn = (text, fn, id, extra) => button(text, fn, { id, ...extra });
  const facts = [
    t('ppl.fact.role', { what: u.role === 'admin' ? t('ppl.fact.role_admin') : t('ppl.fact.role_none') }),
    t('ppl.fact.signin', { state: signInState(u, now) }),
    t('ppl.fact.totp', { what: u.totp_enrolled ? t('ppl.fact.set_up') : t('ppl.fact.not_set_up') }),
    u.role === 'admin' ? t('ppl.fact.adminpw', { what: u.admin_password_set ? t('adm.users.pw_set') : t('ppl.fact.adminpw_not_set') }) : null,
    t('ppl.fact.ai', { what: u.ai ? t('ppl.fact.ai_on') : t('word.off') }),
    t('ppl.fact.api', { what: u.api ? t('ppl.fact.api_on') : t('word.off') }),
    service ? t('ppl.fact.service', { owner: u.owner || '' }) : null,
  ].filter(Boolean);

  // ---- access to each database
  const accessRows = dbs.map((db) => {
    const g = (u.grants || {})[db] || null;
    return h('tr', { 'data-db': db },
      h('td', {}, db),
      h('td', {}, grantShort(g)),
      h('td', {}, h('ul', { class: 'plain' }, grantLines(g).map((l) => h('li', {}, l)))),
      h('td', { class: 'actions' }, live ? [
        button(g ? t('ppl.access.change') : t('ppl.access.give'), () => openEditor(db, g), { 'data-action': 'edit-access', 'aria-label': t(g ? 'ppl.access.change_aria' : 'ppl.access.give_aria', { name, db }) }),
        g ? button(t('ppl.access.take'), async () => act(revokePlan({ user: name, db, before: g }), t('ppl.access.taken', { name, db })), { 'data-action': 'revoke-access', 'aria-label': t('ppl.access.take_aria', { name, db }) }) : null,
      ] : null));
  });

  async function openEditor(db, g) {
    const tg = await listAll(`/dbs/${enc(db)}/grant-targets`);
    if (!tg.ok) return say(status, problemText(tg), true);
    const files = tg.data.items;
    const state = grantState(g, files);
    const role = h('select', { id: 'grant-role', 'aria-label': t('adm.users.f.role') }, ['developer', 'user'].map((o) => h('option', { value: o, selected: o === state.role ? true : null }, roleName(o))));
    role.value = state.role;
    const fileSets = files.map((f) => h('fieldset', { class: 'fld', 'data-file': f.name },
      h('legend', {}, t('ppl.editor.file', { name: f.name })),
      h('div', { class: 'rights' }, RIGHTS.map((r) => h('label', { class: 'check' },
        h('input', { type: 'checkbox', 'data-file': f.name, 'data-right': r, checked: state.narrowing[f.name].includes(r), 'aria-label': `${f.name}: ${rightName(r)}` }), ` ${rightName(r)}`))),
      f.encrypted.length ? h('div', { class: 'rights' }, f.encrypted.map((e) => h('label', { class: 'check' },
        h('input', { type: 'checkbox', 'data-file': f.name, 'data-decrypt': e, checked: state.decrypt[f.name].includes(e), 'aria-label': t('ppl.editor.read_aria', { file: f.name, field: e }) }),
        ` ${t('ppl.editor.read', { field: e })}`))) : null));
    // the ladder (authz-a): No access, Read only, Read and write, Developer, Custom (the matrix below); Database admin is greyed
    const rr = g ? await call('GET', `/system/users/${enc(name)}/rights?db=${enc(db)}`) : null;
    const where = rr && rr.ok ? sourceLines({ effective: rr.data.effective, sources: rr.data.sources, missing: rr.data.missing }) : [];
    // authz-b2: the grant's ETag goes back as If-Match; Deployer and Database admin are steps of the ladder (the server decides who may give them)
    const gres = g ? await call('GET', `/system/users/${enc(name)}/grants/${enc(db)}`) : null;
    const gtag = gres && gres.ok ? gres.etag || null : null;
    const ladder = h('select', { id: 'grant-ladder', 'aria-label': t('ppl.ladder.label') },
      LADDER.map((o) => h('option', { value: o }, t(`ppl.ladder.${o}`))),
      h('option', { value: 'admin' }, t('ppl.ladder.admin')));
    // the editor opens on Custom (the matrix below, exactly the grant as it is); the step the grant is now is said beside it
    ladder.value = 'custom';
    const now = t(`ppl.ladder.${ladderOf(g)}`);
    const keepDec = h('input', { type: 'checkbox', id: 'keep-decrypt', checked: true, 'aria-label': t('ppl.ladder.keep_decrypt') });
    const keepOs = h('input', { type: 'checkbox', id: 'keep-os', checked: true, 'aria-label': t('ppl.ladder.keep_os') });
    const review = async () => {
      if (ladder.value === 'none') return act(revokePlan({ user: name, db, before: g }), t('ppl.access.taken', { name, db }));
      if (ladder.value === 'admin') {
        const cur = await call('GET', `/system/users/${enc(name)}/db-admin`);
        if (!cur.ok) return say(status, problemText(cur), true);
        return act(dbAdminPlan({ user: name, db, give: true, etag: cur.etag || null }), t('ppl.access.dbadmin_given', { name, db }));
      }
      if (ladder.value !== 'custom') {
        const pbody = presetBody(ladder.value, g, { decrypt: keepDec.checked, os: keepOs.checked });
        const ppv = await call('PUT', `/system/users/${enc(name)}/grants/${enc(db)}?preview=true`, pbody);
        return act(grantPlan({ user: name, db, before: g, body: pbody, preview: ppv && ppv.ok ? ppv.data : null, etag: gtag }), t('ppl.editor.saved', { name, db }));
      }
      const narrowing = {};
      const decrypt = {};
      for (const f of files) {
        narrowing[f.name] = RIGHTS.filter((r) => editor.querySelector(`input[data-file="${f.name}"][data-right="${r}"]`)?.checked);
        decrypt[f.name] = f.encrypted.filter((e) => editor.querySelector(`input[data-file="${f.name}"][data-decrypt="${e}"]`)?.checked);
      }
      // A narrowing or a decrypt the form did not list (a file gone from the database) is kept as it was.
      for (const [f, rs] of Object.entries(state.narrowing)) if (!files.some((x) => x.name === f)) narrowing[f] = rs;
      for (const [f, v] of Object.entries(state.decrypt)) if (!files.some((x) => x.name === f)) decrypt[f] = v;
      const body = buildGrantBody({ role: role.value, narrowing, decrypt, os: state.os, roles: (g && g.roles) || [], promote: !!(g && g.promote) });
      // the server's preview first: what the change gains and takes away is listed in the confirmation, Cancel the default
      const pv = await call('PUT', `/system/users/${enc(name)}/grants/${enc(db)}?preview=true`, body);
      await act(grantPlan({ user: name, db, before: g, body, preview: pv && pv.ok ? pv.data : null, etag: gtag }), t('ppl.editor.saved', { name, db }));
    };
    mount(editor, h('form', { class: 'card', id: 'grant-form', onsubmit: (e) => { e.preventDefault(); review(); } },
      h('h2', {}, t('ppl.editor.title', { name, db })),
      field('grant-ladder-field', t('ppl.ladder.label'), ladder, t('ppl.ladder.now', { step: now })),
      h('p', {}, keepDec, ' ', h('label', { for: 'keep-decrypt' }, t('ppl.ladder.keep_decrypt'))),
      h('p', {}, keepOs, ' ', h('label', { for: 'keep-os' }, t('ppl.ladder.keep_os'))),
      where.length ? h('ul', { id: 'grant-sources', class: 'plain' }, where.map((l) => h('li', {}, l))) : null,
      field('grant-role-field', t('adm.users.f.role'), role, t('adm.users.f.role_hint')),
      h('p', {}, t('ppl.editor.intro')),
      fileSets.length ? fileSets : h('p', {}, t('ppl.editor.no_files', { db })),
      state.os ? h('p', { class: 'crumbs' }, t('ppl.editor.os')) : null,
      h('div', { class: 'toolbar' }, h('button', { type: 'submit', class: 'primary', id: 'grant-review' }, t('ppl.editor.review')), button(t('dialog.close'), () => mount(editor), { id: 'grant-close' }))));
    // a late load never takes the focus from an open confirmation (DF-71): Cancel stays the default there
    if (!document.querySelector('dialog[open]')) editor.querySelector('select')?.focus();
  }

  // ---- administration: the twelve admin privileges (what this person may do in admin mode)
  const privBox = h('div', { id: 'privileges-editor' });
  async function openPrivileges() {
    const cur = await call('GET', `/system/users/${enc(name)}/admin-privileges`);
    if (!cur.ok) return say(status, problemText(cur), true);
    const have = cur.data.privileges || [];
    const etag = cur.etag || null;
    const boxes = ADMIN_PRIVILEGES.map((p) => h('label', { class: 'check', 'data-privilege': p },
      h('input', { type: 'checkbox', 'data-privilege': p, checked: have.includes(p), 'aria-label': t(`admin.priv.${p}`) }), ` ${t(`admin.priv.${p}`)}`,
      h('small', { class: 'row-note' }, ` ${t(`admin.priv.${p}.hint`)}`)));
    const chosen = () => ADMIN_PRIVILEGES.filter((p) => privBox.querySelector(`input[data-privilege="${p}"]`)?.checked);
    const setAll = (list) => { for (const p of ADMIN_PRIVILEGES) { const i = privBox.querySelector(`input[data-privilege="${p}"]`); if (i) i.checked = list.includes(p); } };
    const review = async () => {
      const after = chosen();
      const pv = await call('PUT', `/system/users/${enc(name)}/admin-privileges?preview=true`, { privileges: after });
      await act(privilegesPlan({ user: name, before: have, after, preview: pv && pv.ok ? pv.data : null, etag }), t('ppl.priv.saved', { name }));
    };
    mount(privBox, h('form', { class: 'card', id: 'privileges-form', onsubmit: (e) => { e.preventDefault(); review(); } },
      h('h2', {}, t('ppl.priv.title', { name })),
      h('p', {}, t('ppl.priv.now', { preset: t(`admin.preset.${privilegePreset(have)}`) })),
      h('div', { class: 'toolbar' }, ['full_admin', 'operator', 'auditor'].map((n) => button(t(`admin.preset.${n}`), () => setAll(presetPrivileges(n)), { 'data-preset': n })), button(t('admin.preset.none'), () => setAll([]), { 'data-preset': 'none' })),
      boxes,
      h('p', { class: 'crumbs' }, t('ppl.priv.credentials')),
      h('div', { class: 'toolbar' }, h('button', { type: 'submit', class: 'primary', id: 'privileges-review' }, t('ppl.priv.review')), button(t('dialog.close'), () => mount(privBox), { id: 'privileges-close' }))));
    if (!document.querySelector('dialog[open]')) privBox.querySelector('input')?.focus();
  }

  const tokenRows = tokens.map((k) => h('tr', { 'data-token': k.id },
    h('td', {}, k.name || k.id), h('td', {}, k.db), h('td', {}, roleName(k.role)), h('td', {}, (k.scopes || []).map(rightName).join(t('sep.comma'))),
    h('td', {}, timeEl(k.expires_at)),
    h('td', {}, k.revoked ? t('access.token.revoked') : button(t('adm.tokens.revoke'), () => act(tokenPlan(k), t('ppl.token.revoked', { name: k.name || k.id })), { 'data-action': 'revoke-token', 'aria-label': t('ppl.token.revoke_aria', { name: k.name || k.id }) }))));

  const { btn: aiHelp, body: aiBody } = helpBubble(t('ppl.ai.what'), t('ppl.ai.help'));
  mount(main,
    h('nav', { 'aria-label': t('crumbs.label'), class: 'crumbs' }, h('a', { href: '#/people' }, t('page.people')), ` / ${name}`),
    h('h1', {}, name, u.display ? h('small', { class: 'sub-title' }, ` ${u.display}`) : null),
    elevationNote(),
    h('ul', { id: 'person-facts', class: 'plain' }, facts.map((f) => h('li', {}, f)), h('li', {}, t('ppl.fact.last_signin'), u.last_signin_at ? timeEl(u.last_signin_at) : t('ppl.never'), '.')),
    status,
    live ? h('div', { class: 'toolbar', id: 'person-actions' },
      btn(isLocked(u, now) ? t('adm.users.unlock') : t('adm.users.lock'), doLock, 'act-lock'),
      service ? null : btn(t('ppl.btn.password'), doPassword, 'act-password'),
      u.totp_enrolled ? btn(t('ppl.btn.totp'), doTotp, 'act-totp') : null,
      u.role === 'admin' ? btn(t('adm.users.forget_admin'), doAdminPw, 'act-admin-password') : null,
      btn(u.role === 'admin' ? t('ppl.btn.role_take') : t('ppl.btn.role_give'), doRole, 'act-role'),
      btn(u.ai ? t('ppl.btn.ai_off') : t('ppl.btn.ai_on'), doAi, 'act-ai'), aiHelp,
      btn(u.api ? t('ppl.btn.api_off') : t('ppl.btn.api_on'), doApi, 'act-api'),
      btn(t('adm.users.remove'), doRemove, 'act-remove', { class: 'danger' })) : h('p', { class: 'locked' }, t('ppl.removed_note')),
    aiBody,
    live && !service ? h('div', {}, h('h2', {}, t('ppl.priv.heading')), h('p', {}, t('ppl.priv.intro')), button(t('ppl.priv.open'), openPrivileges, { id: 'act-privileges' }), privBox) : null,
    h('h2', {}, t('ppl.access.title')),
    h('div', { class: 'scroll' }, h('table', { id: 'access-table' },
      h('thead', {}, h('tr', {}, ['db', 'role', 'means', ''].map((c) => h('th', {}, c ? t(`ppl.access.col.${c}`) : '')))),
      h('tbody', {}, accessRows))),
    editor,
    h('h2', {}, t('nav.tokens')),
    tokens.length ? h('div', { class: 'scroll' }, h('table', { id: 'person-tokens' },
      h('thead', {}, h('tr', {}, ['name', 'db', 'role', 'scopes', 'expires', ''].map((c) => h('th', {}, c ? t(`ppl.token.col.${c}`) : '')))),
      h('tbody', {}, tokenRows))) : h('p', {}, t('ppl.token.none')));
  useTable(PERSON, {
    refresh: reload,
    lock: doLock,
    'reset.password': doPassword,
    'reset.totp': doTotp,
    'reset.admin': doAdminPw,
    role: doRole,
    ai: doAi,
    remove: doRemove,
    people: () => { location.hash = '#/people'; },
  }, flags);
  main.focus();
}
