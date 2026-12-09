// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The web console: one page, a router on the URL fragment, and the pages. It uses only the
// public API. No script is inline and none comes from elsewhere.

import { auditPage, elevatePage, settingsPage, tokensPage, usersPage } from './admin.js';
import { oauthPage } from './oauth.js';
import { applySession, call, clearSession, holdsPrivilege, hooks, isAdmin, isDeveloperSomewhere, isElevated, loadRoles, refreshSession, secondsLeft, session } from './api.js';
import { STALE, announce, button, errorBox, h, mount, rich } from './dom.js';
import { t } from './i18n.js';
import { ensureLanguage } from './i18nui.js';
import { databasesPage, filesPage, recordPage, recordsPage, signinPage } from './pages.js';
import { confirmBox, hasUnsaved, leavePage } from './actionui.js';
import { appPage, appQueryPage, appsPage, formEditPage, formListPage } from './forms.js';
import { reportPage } from './report.js';
import { dataModelPage } from './datamodel.js';
import { projectPage } from './project.js';
import { designerPage } from './formdesign.js';
import { reportListPage, reportViewPage } from './reportview.js';
import { dashboardListPage, dashboardPage } from './dashboard.js';
import { approvalCount, approvalsPage, canHaveApprovals, onApprovalChange, startApprovalWatch, stopApprovalWatch } from './approvals.js';
import { barCount } from './approvalslib.js';
import { peoplePage, personPage } from './people.js';
import { rolesPage } from './roles.js';
import { accessPage } from './access.js';
import { activityPage } from './activity.js';
import { systemPage } from './system.js';
import { aiAdminPage, aiPage, rememberDb } from './ai.js';
import { adminReason } from './adminlib.js';
import { clock } from './adminui.js';

const main = document.getElementById('main');
const bar = document.getElementById('bar');

/** An administration link: shown to everyone, greyed with its reason (and the page says it again) while the person is not in admin mode. */
function adminLink(href, text, privilege) {
  // a partial administrator sees a page that needs a privilege they do not hold greyed, naming it (the server refuses it in any case)
  const lacks = Boolean(privilege) && isAdmin() && !holdsPrivilege(privilege);
  const open = isElevated() && !lacks;
  const why = lacks ? t('admin.reason.privilege', { name: privilege }) : adminReason(isAdmin());
  return h('a', { href, class: open ? null : 'disabled', 'aria-disabled': open ? null : 'true', title: open ? null : why }, text);
}

/** The approvals link, with the number of AI agents' requests waiting (live) when there are any. */
function approvalsLink() {
  const n = approvalCount();
  return h('a', { href: '#/approvals', id: 'nav-approvals' }, t('nav.approvals'),
    n > 0 ? h('span', { class: 'tag warn', id: 'approvals-count', 'aria-label': t('nav.approvals.waiting', { n }) }, barCount(n)) : null);
}

// The watch of AI agents' requests runs while someone is signed in who can have them.
let watching = false;
async function ensureApprovalWatch() {
  if (watching) return;
  watching = true;
  if (!Object.keys(session.roles).length) await loadRoles();
  startApprovalWatch();
  renderBar();
}
function endApprovalWatch() {
  watching = false;
  stopApprovalWatch();
}
onApprovalChange(() => { if (session.state === 'active') renderBar(); });

function renderBar() {
  const items = [h('a', { href: '#/', class: 'brand' }, 'WebMV')];
  if (session.state === 'active') {
    items.push(h('nav', { 'aria-label': t('nav.main') },
      h('a', { href: '#/' }, t('nav.databases')),
      h('a', { href: '#/apps' }, t('nav.applications')),
      h('a', { href: '#/tokens' }, t('nav.tokens')),
      canHaveApprovals() ? approvalsLink() : null,
      h('a', { href: '#/ai', id: 'nav-ai' }, t('nav.ai')),
      h('a', { href: '#/access', id: 'nav-access' }, t('nav.access')),
      adminLink('#/people', t('nav.people'), 'users_admin'),
      adminLink('#/roles', t('nav.roles'), 'grants_admin'),
      adminLink('#/activity', t('nav.activity'), 'audit_read'),      adminLink('#/system', t('nav.system'), 'settings_admin')));
    const role = isAdmin() ? 'admin' : isDeveloperSomewhere() ? 'developer' : 'user';
    items.push(h('span', { class: 'who' }, session.user, h('span', { class: 'tag', id: 'role' }, t(`rolename.${role}`))));
    if (isAdmin()) {
      if (isElevated()) {
        items.push(h('span', { class: 'tag mode on', id: 'mode' }, rich('bar.admin_mode', { time: h('span', { id: 'admin-left' }, clock(secondsLeft())) })));
        items.push(button(t('bar.leave_admin'), leaveAdminMode, { id: 'leave-admin' }));
      } else {
        items.push(h('span', { class: 'tag mode', id: 'mode' }, t('bar.own_rights')));
        items.push(button(t('bar.enter_admin'), () => { location.hash = '#/elevate'; }, { id: 'enter-admin', class: 'primary' }));
      }
    }
    for (const n of session.credentialNotices) {
      items.push(h('span', { class: 'tag error', 'data-notice': 'credential.changed', role: 'alert' }, t('notice.credential_changed', { what: n.what, by: n.by }),
        button(t('dialog.close'), () => { session.credentialNotices = session.credentialNotices.filter((x) => x !== n); renderBar(); }, { 'data-action': 'dismiss-notice' })));
    }
    items.push(button(t('bar.sign_out'), async () => {
      await call('DELETE', '/system/session');
      endApprovalWatch();
      clearSession();
      location.hash = '#/';
      renderBar();
      route();
    }, { id: 'signout' }));
  }
  mount(bar, ...items);
}

async function leaveAdminMode() {
  const r = await call('DELETE', '/system/session/elevate');
  if (r.ok) {
    applySession(r.data);
    await loadRoles();
    announce(t('bar.admin_off_said'));
  }
  renderBar();
  route();
}

/** Once a second: show the time left; when it runs out, the pages that needed admin mode say so. */
function tick() {
  if (!session.elevated) return;
  const left = secondsLeft();
  const el = document.getElementById('admin-left');
  if (left > 0) {
    if (el) el.textContent = clock(left);
    return;
  }
  refreshSession().then(async () => {
    await loadRoles();
    announce(t('bar.admin_ended_said'));
    renderBar();
    route();
  });
}

/** Splits `#/a/b?x=1` into ['a','b'] (decoded) and the query. */
function parse(hash) {
  const [path, query] = hash.replace(/^#/, '').split('?');
  return { parts: path.split('/').filter(Boolean).map(decodeURIComponent), params: new URLSearchParams(query || '') };
}

/** The browser's tab title: the page's name and the product's. */
function title(page) {
  document.title = t('title.format', { page });
}

/** The number of the navigation now showing (see `route`). */
let routeGen = 0;

async function route() {
  await ensureLanguage();
  document.getElementById('skip').textContent = t('skip');
  renderBar();
  if (session.state !== 'active') {
    title(t('page.signin'));
    return signinPage(main, () => { renderBar(); route(); });
  }
  renderBar();
  leavePage();
  ensureApprovalWatch();
  const { parts, params } = parse(location.hash);
  // The pages below draw into a view of the main element that goes stale when another navigation starts: a page whose data
  // arrives late then draws nothing, and cannot cover the page the person has moved on to.
  const gen = ++routeGen;
  const view = new Proxy(main, {
    get(target, key) {
      if (key === STALE) return () => gen !== routeGen;
      const v = Reflect.get(target, key, target);
      return typeof v === 'function' ? v.bind(target) : v;
    },
    set(target, key, value) { return Reflect.set(target, key, value, target); },
  });
  try {
    const main = view;
    if (parts[0] === 'approvals') { title(t('page.approvals')); return await approvalsPage(main); }
    if (parts[0] === 'apps') { title(t('page.apps')); return await appsPage(main); }
    if (parts.length === 0) { title(t('page.databases')); return await databasesPage(main); }
    if (parts[0] === 'elevate') { title(t('page.elevate')); return elevatePage(main, '#/'); }
    if (parts[0] === 'roles') { title(t('page.roles')); return await rolesPage(main); }
    if (parts[0] === 'people') { title(t('page.people')); return await (parts[1] ? personPage(main, parts[1]) : peoplePage(main)); }
    if (parts[0] === 'access') { title(t('page.access')); return await accessPage(main); }
    if (parts[0] === 'activity') { title(t('page.activity')); return await activityPage(main); }
    if (parts[0] === 'system') { title(t('page.system')); return await systemPage(main); }
    if (parts[0] === 'oauth') { title(t('page.oauth')); return await oauthPage(main); }
    if (parts[0] === 'ai') { title(t('page.ai')); return await aiPage(main, parts[1]); }
    if (parts[0] === 'aiadmin') { title(t('page.aiadmin')); return await aiAdminPage(main); }
    if (parts[0] === 'db' && parts[1]) rememberDb(parts[1]);
    if (parts[0] === 'users') return await usersPage(main);
    if (parts[0] === 'settings') return await settingsPage(main);
    if (parts[0] === 'tokens') return await tokensPage(main);
    if (parts[0] === 'audit') return await auditPage(main, null);
    if (parts[0] === 'db' && parts[1]) {
      const db = parts[1];
      title(db);
      if (parts.length === 2) return await filesPage(main, db);
      if (parts[2] === 'audit') return await auditPage(main, db);
      if (parts[2] === 'model') { title(t('page.datamodel', { db })); return await dataModelPage(main, db); }
      if (parts[2] === 'project') {
        // a form named by the address opens in the designer (W2b); anything else is the Project page
        if (String(params.get('node') || '').startsWith('form/') && params.get('node').length > 5) { title(t('fd.title', { name: params.get('node').slice(5) })); return await designerPage(main, db, params); }
        title(t('page.project', { db }));
        return await projectPage(main, db, params);
      }
      if (parts[2] === 'report') return await reportPage(main, db, parts[3] || '');
      if (parts[2] === 'reports') return await (parts[3] ? reportViewPage(main, db, parts[3], '') : reportListPage(main, db));
      if (parts[2] === 'dashboards') return await (parts[3] ? dashboardPage(main, db, parts[3], '') : dashboardListPage(main, db));
      if (parts[2] === 'apps' && parts[3]) {
        const app = parts[3];
        if (parts.length === 4) return await appPage(main, db, app);
        if (parts[4] === 'q' && parts[5]) return await appQueryPage(main, db, app, parts[5]);
        if (parts[4] === 'rep' && parts[5]) return await reportViewPage(main, db, parts[5], app);
        if (parts[4] === 'd' && parts[5]) return await dashboardPage(main, db, parts[5], app);
        if (parts[4] === 'f' && parts[5]) {
          const form = parts[5];
          if (parts.length === 6) return await formListPage(main, db, app, form, params);
          if (parts[6] === 'new') return await formEditPage(main, db, app, form, null);
          if (parts[6] === 'r' && parts[7] !== undefined) return await formEditPage(main, db, app, form, parts.slice(7).join('/'));
        }
      }
      if (parts[2] === 'f' && parts[3]) {
        const file = parts[3];
        if (parts.length === 4) return await recordsPage(main, db, file, params);
        if (parts[4] === 'new') return await recordPage(main, db, file, null);
        if (parts[4] === 'r' && parts[5] !== undefined) return await recordPage(main, db, file, parts.slice(5).join('/'));
      }
    }
    mount(main, h('h1', {}, t('notfound.title')), h('p', {}, t('notfound.text'), h('a', { href: '#/' }, t('notfound.go'))));
  } catch (e) {
    if (gen !== routeGen) return;
    mount(main, errorBox(t('page.failed', { why: e.message })));
  }
  if (gen === routeGen) main.focus();
}

hooks.authLost = () => { endApprovalWatch(); renderBar(); signinPage(main, route); };
hooks.elevationLost = () => { renderBar(); };
hooks.sessionChanged = () => { renderBar(); };

async function boot() {
  const r = await call('GET', '/system/session');
  if (r.ok) {
    applySession(r.data);
    if (r.data.state === 'active') await loadRoles();
  }
  // Leaving a page that holds unsaved work asks first: the page is put back to where it was when the person says no.
  let lastHash = location.hash;
  let reverting = false;
  window.addEventListener('hashchange', async () => {
    if (reverting) { reverting = false; return; }
    if (hasUnsaved() && !(await confirmBox({ title: t('fd.leave.title'), lines: [t('fd.leave.line')], confirmLabel: t('fd.leave.yes') }))) {
      reverting = true;
      location.hash = lastHash;
      return;
    }
    lastHash = location.hash;
    route();
  });
  // closing or reloading the tab: the browser's own question
  window.addEventListener('beforeunload', (e) => {
    if (hasUnsaved()) { e.preventDefault(); e.returnValue = ''; }
  });
  // The skip link only moves the focus; it must not change the page address.
  document.getElementById('skip').addEventListener('click', (e) => { e.preventDefault(); main.focus(); });
  setInterval(tick, 1000);
  await route();
  document.documentElement.dataset.ready = 'true';
}

boot();
