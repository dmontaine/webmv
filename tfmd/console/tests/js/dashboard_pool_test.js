// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// DF-28 H8 / T17: the dashboard page, run for real (dashboard.js, chart.js, chartlib.js, api.js) over the small fake DOM and a fake `fetch`
// that MODELS the server's held query answers: 6 per person, an answer read to its end goes first, then the least recently used, and a
// let-go id answers 404 `query.result_not_found`.  Eight multi-page tiles must draw through a pool of three (never more in flight), with no
// 404; a refresh in the middle leaves the old run taking no more tiles; a mixed dashboard (tables and capped charts, which are never done)
// can have an in-flight answer let go - the tile asks again ONCE and draws, and a second let-go shows the error.  Replacing the pool with
// `Promise.all` makes the in-flight and the run-count assertions fail.

import { assert, assertEquals } from './assert.js';
import { El, installFakeDom } from './fakedom.js';

installFakeDom();
const timers = [];
globalThis.setInterval = (f) => { timers.push(f); return timers.length; };
globalThis.clearInterval = () => {};
const { dashboardPage } = await import('../../assets/dashboard.js');

const PAGE = 1000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** The server's side of a dashboard: `fig*` queries make 2,500 rows (3 pages, read to the end), `tbl*` 2,500 (only the first page is read),
 *  `cap*` 8,000 (read to the 5,000 cap, never to the end). */
function fakeServer({ slow = 1, gone = new Set(), slowCap = 1 } = {}) {
  const held = [];
  let tick = 0;
  let made = 0;
  const s = { posts: [], inflight: 0, maxInflight: 0, active: 0, gone404: 0, goneInFlight: 0, byId: new Map(), onPost: null };
  const totalOf = (q) => (q.startsWith('cap') ? 8000 : 2500);
  const endOf = (q) => (q.startsWith('tbl') ? 'first' : q.startsWith('cap') ? 'cap' : 'end');
  const page = (a, off) => ({
    columns: [{ name: 'AMOUNT', heading: 'AMOUNT', type: 'number(2)', many: false }],
    rows: Array.from({ length: Math.min(PAGE, a.total - off) }, () => ['1.00']),
    row_count: a.total,
    result_id: a.id,
    next: off + PAGE < a.total ? String(off + PAGE) : null,
  });
  const leave = (a) => { if (a.live) { a.live = false; s.inflight -= 1; } };
  const put = (a) => {
    while (held.length >= 6) {
      const rank = (x) => [x.done ? 0 : 1, x.last, x.made];
      held.sort((x, y) => { const [p, q] = [rank(x), rank(y)]; return p[0] - q[0] || p[1] - q[1] || p[2] - q[2]; });
      const out = held.shift();
      out.letgo = true;
      if (out.live) s.goneInFlight += 1;
    }
    held.push(a);
  };
  const reply = (status, data) => ({ ok: status < 300, status, headers: { get: () => null }, text: async () => JSON.stringify(data) });
  s.held = () => held.length;
  s.fetch = async (url, opts) => {
    s.active += 1;
    try {
      const u = new URL(url, 'http://x');
      const path = u.pathname;
      if (path === '/api/v1/dbs/main/deployments') return reply(200, { live: 1 });
      if (path === '/api/v1/dbs/main/deployments/1') return reply(200, { files: [{ kind: 'dashboard', name: 'd', text: JSON.stringify(s.def) }] });
      let m = path.match(/^\/api\/v1\/dbs\/main\/queries\/([^/]+)\/run$/);
      if (m) {
        const q = m[1];
        s.posts.push(q);
        if (s.onPost) s.onPost(s.posts.length, q);
        await sleep(slow);
        tick += 1;
        const a = { id: `r${made}`, q, total: totalOf(q), end: endOf(q), made, last: tick, done: false, live: true, letgo: false };
        made += 1;
        s.byId.set(a.id, a);
        s.inflight += 1;
        s.maxInflight = Math.max(s.maxInflight, s.inflight);
        put(a);
        if (a.end === 'first') leave(a);
        return reply(200, page(a, 0));
      }
      m = path.match(/^\/api\/v1\/dbs\/main\/results\/([^/]+)$/);
      if (m) {
        const a = s.byId.get(m[1]);
        await sleep(a && a.q.startsWith('cap') ? slowCap : slow);
        tick += 1;
        if (!a || a.letgo || gone.has(a.q)) {
          s.gone404 += 1;
          if (a) leave(a);
          return reply(404, { code: 'query.result_not_found', detail: 'There is no such held result.' });
        }
        a.last = tick;
        const off = Number(u.searchParams.get('cursor'));
        const body = page(a, off);
        if (body.next === null) { a.done = true; leave(a); }
        if (a.end === 'cap' && off + PAGE >= 5000) leave(a);
        return reply(200, body);
      }
      return reply(500, { code: 'test.unexpected', detail: `${opts && opts.method} ${url}` });
    } finally {
      s.active -= 1;
    }
  };
  return s;
}

const tile = (kind, i) => {
  const q = `${kind}${i}`;
  const base = { title: `T${i}`, query: q };
  if (kind === 'fig') return { ...base, figure: { column: 'AMOUNT', aggregate: 'count' } };
  if (kind === 'tbl') return { ...base, table: {} };
  return { ...base, chart: { chart: 'bar', x: 'AMOUNT', y: ['AMOUNT'] } };
};

/** Starts the dashboard page; resolves when the last run has drawn and nothing is outstanding. */
async function show(server, kinds, extra = {}) {
  server.def = { title: 'D', tiles: kinds.map((k, i) => tile(k, i)), ...extra };
  globalThis.fetch = server.fetch;
  const main = new El('main');
  server.main = main;
  await dashboardPage(main, 'main', 'd', null);
  for (let n = 0; n < 2000 && !(main.querySelector('#dash-done') && server.active === 0); n += 1) await sleep(5);
  await sleep(20);
  assert(main.querySelector('#dash-done') && server.active === 0, 'the dashboard settled');
  return main;
}

const tiles = (main) => main.querySelectorAll('section');
const drawn = (el) => Boolean(el.querySelector('.figure-value') || el.querySelector('table') || el.querySelector('[data-code="chart.points"]'));
const showsGone = (el) => el.text().includes('result_not_found');
const press = (main) => main.querySelector('form').fire('submit');

Deno.test('eight multi-page tiles draw three at a time, every one drawn, no answer let go', async () => {
  const s = fakeServer();
  const main = await show(s, Array(8).fill('fig'));
  assertEquals(s.posts.length, 8);
  assert(s.maxInflight <= 3, `at most 3 in flight, saw ${s.maxInflight}`);
  assertEquals(s.gone404, 0);
  assertEquals(tiles(main).length, 8);
  for (const el of tiles(main)) assert(drawn(el) && !showsGone(el), el.text());
});

Deno.test('a refresh in the middle: the old run takes no more tiles, still no 404', async () => {
  const s = fakeServer();
  let atPress = 0;
  s.onPost = (n) => { if (n === 4) { atPress = n; press(s.main); } };
  const main = await show(s, Array(8).fill('fig'));
  assertEquals(atPress, 4);
  // the old run had started 4 tiles when Show was pressed and took no more; the new run drew all 8
  assertEquals(s.posts.length, 4 + 8, 'a replaced run takes no more tiles');
  assertEquals(s.gone404, 0);
  for (const el of tiles(main)) assert(drawn(el) && !showsGone(el), el.text());
});

Deno.test('the refresh timer waits while a run is going, and runs again when none is', async () => {
  const s = fakeServer({ slow: 3 });
  timers.length = 0;
  s.onPost = (n) => { if (n === 2) timers[timers.length - 1](); };
  const main = await show(s, Array(8).fill('fig'), { refresh_seconds: 60 });
  assertEquals(s.posts.length, 8, 'the timer fired mid-run and started nothing');
  timers[timers.length - 1]();
  for (let n = 0; n < 400 && s.posts.length < 16; n += 1) await sleep(5);
  for (let n = 0; n < 400 && s.active > 0; n += 1) await sleep(5);
  assertEquals(s.posts.length, 16, 'the timer between runs starts one');
  await sleep(30);
  assert(s.maxInflight <= 3);
  for (const el of tiles(main)) assert(drawn(el) && !showsGone(el), el.text());
});

Deno.test('tables and capped charts are never done: an in-flight answer let go is asked for once more, and drawn', async () => {
  // order: a slow capped chart first, then fast tables that are put after its last use, then capped charts: the 7th held answer is the capped
  // chart still reading
  const s = fakeServer({ slowCap: 20 });
  const main = await show(s, ['cap', 'tbl', 'tbl', 'tbl', 'tbl', 'cap', 'cap', 'cap']);
  assert(s.goneInFlight >= 1, `the fake let one go in flight (${s.goneInFlight})`);
  assert(s.gone404 >= 1);
  assert(s.posts.length > 8, 'a tile asked again');
  assert(s.posts.length <= 8 + s.gone404, 'once per let-go answer at most');
  assertEquals(tiles(main).length, 8);
  for (const el of tiles(main)) assert(drawn(el) && !showsGone(el), el.text());
});

Deno.test('a second let-go of the same tile shows the error, and the others still draw', async () => {
  const s = fakeServer({ gone: new Set(['cap3']) });
  const main = await show(s, ['fig', 'fig', 'fig', 'cap', 'fig', 'fig']);
  assertEquals(s.posts.filter((q) => q === 'cap3').length, 2, 'asked once more, no more');
  const t3 = tiles(main)[3];
  assert(showsGone(t3), t3.text());
  for (const [i, el] of tiles(main).entries()) if (i !== 3) assert(drawn(el) && !showsGone(el), el.text());
});

Deno.test('a mixed dashboard with a refresh in the middle ends drawn, every tile of the last run', async () => {
  const s = fakeServer({ slowCap: 8 });
  s.onPost = (n) => { if (n === 6) press(s.main); };
  const main = await show(s, ['tbl', 'tbl', 'tbl', 'tbl', 'cap', 'cap', 'cap', 'cap']);
  assertEquals(tiles(main).length, 8);
  for (const el of tiles(main)) assert(drawn(el) && !showsGone(el), el.text());
  assert(s.maxInflight <= 6, `two runs, three each: ${s.maxInflight}`);
});
