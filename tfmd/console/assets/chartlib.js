// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// The pure half of the charts (W1): a chart definition (names C1: chart, title, x, y, series_by, stacked, horizontal, x_label,
// y_label, show_values) and the rows of a query's answer become the data table behind the chart (C7), a line of text for a screen
// reader, and the ECharts option that draws it.  Nothing here touches the page: chart.js draws, this file decides.  The rules:
// a decimal cell is a text at its scale and is drawn as its value; a y column that is not a number is refused (chart.not_number); a
// multivalue cell is refused (chart.many); a date x is an axis of time; more than MAX_POINTS points (rows times y columns,
// `wmv limits` chart.points) is refused, never thinned (chart.points).  The same codes a report's chart element and a dashboard's
// check give.

import { fmtNumber, t } from './i18n.js';
import { cellString } from './reportlib.js';

/** The most points one chart draws: rows times y columns (`wmv limits`, chart.points). */
export const MAX_POINTS = 5000;

/** How many tiles of one dashboard run at once (DF-28 H8): the server holds at most 6 query answers per person, so a run starts few. */
export const TILE_POOL = 3;

/**
 * Draws `count` tiles through a pool of `limit`: `task(i)` is a tile's whole work (its query and every page of it) and finishes before the
 * pool takes another tile into that place.  `current()` is asked before each tile is taken: a run that has been replaced takes no more
 * tiles (the ones it has started finish).  Resolves when this run has taken and finished all it will.
 */
export async function runTilePool(count, task, current, limit = TILE_POOL) {
  let next = 0;
  const worker = async () => {
    while (current() && next < count) {
      const i = next;
      next += 1;
      await task(i);
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(limit, count)) }, () => worker()));
}

/**
 * A tile's answer, asked again ONCE when the server says its held answer is gone (404 `query.result_not_found`: let go to make room, or
 * expired on a slow tab); a second refusal is the answer.  `start()` runs the tile's query and reads what it needs: `{ ok, status, data }`.
 */
export async function answerWithRerun(start) {
  const r = await start();
  if (!r.ok && r.status === 404 && r.data && r.data.code === 'query.result_not_found') return start();
  return r;
}

/** The types, in the order the chart panel offers them. */
export const TYPES = ['bar', 'line', 'area', 'pie', 'scatter', 'heatmap', 'gauge', 'funnel', 'treemap'];

/** The aggregates of a figure tile. */
export const AGGREGATES = ['count', 'sum', 'mean', 'min', 'max'];

/** The most tiles of a dashboard, and the grid they sit on. */
export const MAX_TILES = 24;

// ---- columns and cells ---------------------------------------------------------------------------

/** The index of the column answering to `name` (by name, then by heading, case folded), -1 for none. */
export function findColumn(columns, name) {
  const w = String(name ?? '').toLowerCase();
  let i = columns.findIndex((c) => String(c.name).toLowerCase() === w);
  if (i < 0) i = columns.findIndex((c) => String(c.heading || '').toLowerCase() === w);
  return i;
}

/** The family of a column's type: number, date (a date or a datetime: an axis of time), time, boolean or text. */
export function kindOf(type) {
  const base = String(type || 'text').toLowerCase().split('(')[0];
  if (base === 'number' || base === 'integer') return 'number';
  if (base === 'date' || base === 'datetime') return 'date';
  if (base === 'time') return 'time';
  if (base === 'boolean') return 'boolean';
  return 'text';
}

/** A cell as a number (a decimal arrives as a text at its scale); null for an empty cell, NaN for what is no number. */
export function cellNumber(c) {
  if (c === null || c === undefined || c === '') return null;
  if (typeof c === 'number') return c;
  const s = String(c).trim();
  if (!/^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(s)) return Number.NaN;
  return Number(s);
}

/** A date or datetime cell as milliseconds since 1970 (UTC); null for an empty cell, NaN for what is no date. */
export function cellTime(c) {
  if (c === null || c === undefined || c === '') return null;
  const s = String(c).trim();
  const ms = Date.parse(/^\d{4}-\d{2}-\d{2}$/.test(s) ? `${s}T00:00:00Z` : s);
  return Number.isNaN(ms) ? Number.NaN : ms;
}

const isMany = (col, rows, i) => Boolean(col.many) || rows.some((r) => Array.isArray(r[i]));

// ---- refusals ------------------------------------------------------------------------------------

/** The first word of a refusal's code: `chart.many`, `chart.not_number`, `chart.points` - the codes a report's chart and a dashboard's check give. */
const CODE = 'chart';

/** A refusal: its code and its words (`chart.err.<what>`); `code` is `chart.<what>` unless said. */
function refuse(what, args, code) {
  return { ok: false, code: code || `${CODE}.${what}`, text: t(`chart.err.${what}`, args || {}) };
}

/** A figure over more rows than the limit: refused with the code of the point limit, never worked out of part of the answer. */
export function refuseRows(n) {
  return refuse('rows_figure', { n, max: MAX_POINTS }, `${CODE}.points`);
}

// ---- the chart -----------------------------------------------------------------------------------

const pretty = (col) => col.heading || col.name;

/** The figure drawn in the summary: at most 4 significant decimals, no trailing zeros. */
const short = (v) => fmtNumber(Math.round(v * 10000) / 10000);

/**
 * Works a chart out: the points, the data table behind it and the line for a screen reader - or a refusal
 * `{ ok: false, code, text }`.  `result` is a query answer `{ columns, rows, row_count? }`.
 */
export function prepare(def, result) {
  const cols = result.columns || [];
  const rows = result.rows || [];
  if (!TYPES.includes(def.chart)) return refuse('type', { type: String(def.chart), types: TYPES.join(', ') });
  if (!def.x) return refuse('x', {});
  const ys = Array.isArray(def.y) ? def.y : def.y ? [def.y] : [];
  if (!ys.length) return refuse('y', {});
  const find = (name) => {
    const i = findColumn(cols, name);
    return i < 0 ? { bad: refuse('unknown_column', { name, columns: cols.map((c) => c.name).join(', ') }) } : { i };
  };
  const found = [find(def.x), ...ys.map(find), ...(def.series_by ? [find(def.series_by)] : [])];
  const bad = found.find((f) => f.bad);
  if (bad) return bad.bad;
  const xi = found[0].i;
  const yi = ys.map((_, k) => found[1 + k].i);
  const si = def.series_by ? found[found.length - 1].i : -1;
  // C8: refused by the count of the whole answer, before anything is drawn
  const total = Math.max(rows.length, Number(result.row_count) || 0);
  if (total * yi.length > MAX_POINTS) return refuse('points', { n: total * yi.length, rows: total, columns: yi.length, max: MAX_POINTS });
  for (const [i, name] of [[xi, def.x], ...yi.map((i, k) => [i, ys[k]]), ...(si >= 0 ? [[si, def.series_by]] : [])]) {
    if (isMany(cols[i], rows, i)) return refuse('many', { name: cols[i].name || name });
  }
  const xk = kindOf(cols[xi].type);
  for (const i of yi) {
    if (kindOf(cols[i].type) !== 'number') return refuse('not_number', { name: cols[i].name, type: cols[i].type, why: t('chart.err.why_y') });
    for (const r of rows) {
      if (Number.isNaN(cellNumber(r[i]))) return refuse('not_number', { name: cols[i].name, type: `${cols[i].type}: ${cellString(r[i])}`, why: t('chart.err.why_y') });
    }
  }
  if (def.chart === 'scatter' && xk !== 'number' && xk !== 'date') return refuse('not_number', { name: cols[xi].name, type: cols[xi].type, why: t('chart.err.why_scatter') });
  const timeAxis = xk === 'date' && ['bar', 'line', 'area', 'scatter'].includes(def.chart);
  if (def.chart === 'scatter') {
    for (const r of rows) {
      const v = xk === 'date' ? cellTime(r[xi]) : cellNumber(r[xi]);
      if (Number.isNaN(v)) return refuse('not_number', { name: cols[xi].name, type: `${cols[xi].type}: ${cellString(r[xi])}`, why: t('chart.err.why_scatter') });
    }
  }
  const xText = (r) => cellString(r[xi]);
  const groups = si >= 0 ? [...new Set(rows.map((r) => cellString(r[si])))] : [''];
  const yNames = yi.map((i) => pretty(cols[i]));
  const nameOf = (g, k) => (si >= 0 ? (yi.length > 1 ? `${g} - ${yNames[k]}` : g) : yNames[k]);
  const num = (r, k) => cellNumber(r[yi[k]]);
  const out = { ok: true, def, type: def.chart, timeAxis, xName: pretty(cols[xi]), yNames, rows: rows.length, points: rows.length * yi.length };
  const dataCols = [xi, ...(si >= 0 ? [si] : []), ...yi];
  out.table = { headings: dataCols.map((i) => pretty(cols[i])), rows: rows.map((r) => dataCols.map((i) => cellString(r[i]))) };
  const all = rows.flatMap((r) => yi.map((_, k) => num(r, k))).filter((v) => v !== null);
  out.min = all.length ? Math.min(...all) : null;
  out.max = all.length ? Math.max(...all) : null;

  switch (def.chart) {
    case 'pie':
    case 'funnel':
      out.items = rows.filter((r) => num(r, 0) !== null).map((r) => ({ name: xText(r), value: num(r, 0) }));
      if (def.chart === 'funnel') out.items.sort((a, b) => b.value - a.value);
      break;
    case 'treemap':
      if (si >= 0) {
        out.items = groups.map((g) => ({ name: g, children: rows.filter((r) => cellString(r[si]) === g && num(r, 0) !== null).map((r) => ({ name: xText(r), value: num(r, 0) })) }));
      } else {
        out.items = rows.filter((r) => num(r, 0) !== null).map((r) => ({ name: xText(r), value: num(r, 0) }));
      }
      break;
    case 'gauge': {
      const first = rows.find((r) => num(r, 0) !== null);
      out.items = first ? [{ name: xText(first), value: num(first, 0) }] : [];
      out.limit = first && yi.length > 1 ? num(first, 1) : null;
      break;
    }
    case 'heatmap': {
      const xs = [...new Set(rows.map(xText))];
      out.xs = xs;
      out.ys = groups.map((g) => g || pretty(cols[yi[0]]));
      const cells = new Map();
      for (const r of rows) {
        const v = num(r, 0);
        if (v === null) continue;
        const key = `${xs.indexOf(xText(r))}\u0000${groups.indexOf(si >= 0 ? cellString(r[si]) : '')}`;
        cells.set(key, (cells.get(key) || 0) + v);
      }
      out.cells = [...cells].map(([k, v]) => [...k.split('\u0000').map(Number), v]);
      break;
    }
    case 'scatter':
      out.series = groups.flatMap((g) => yi.map((_, k) => ({
        name: nameOf(g, k),
        data: rows.filter((r) => (si < 0 || cellString(r[si]) === g) && num(r, k) !== null).map((r) => [xk === 'date' ? cellTime(r[xi]) : cellNumber(r[xi]), num(r, k)]),
      })));
      break;
    default: { // bar, line, area
      if (timeAxis) {
        out.series = groups.flatMap((g) => yi.map((_, k) => {
          const sum = new Map();
          for (const r of rows) {
            if (si >= 0 && cellString(r[si]) !== g) continue;
            const x = cellTime(r[xi]);
            if (x === null || num(r, k) === null) continue;
            sum.set(x, (sum.get(x) || 0) + num(r, k));
          }
          return { name: nameOf(g, k), data: [...sum].sort((a, b) => a[0] - b[0]) };
        }));
      } else if (si < 0) {
        out.cats = rows.map(xText);
        out.series = yi.map((_, k) => ({ name: nameOf('', k), data: rows.map((r) => num(r, k)) }));
      } else {
        out.cats = [...new Set(rows.map(xText))];
        out.series = groups.flatMap((g) => yi.map((_, k) => {
          const data = out.cats.map(() => null);
          for (const r of rows) {
            if (cellString(r[si]) !== g || num(r, k) === null) continue;
            const at = out.cats.indexOf(xText(r));
            data[at] = (data[at] || 0) + num(r, k);
          }
          return { name: nameOf(g, k), data };
        }));
      }
    }
  }
  out.summary = summaryOf(out);
  return out;
}

/** The one line for a screen reader (the chart's `aria-label`): what it is, how much, from what to what. */
export function summaryOf(p) {
  const what = t(`chart.type.${p.type}`);
  const range = p.min === null ? t('chart.summary.empty') : t('chart.summary.range', { min: short(p.min), max: short(p.max) });
  const title = p.def.title ? t('chart.summary.title', { title: p.def.title }) : '';
  return t('chart.summary', { type: what, title, rows: p.rows, y: p.yNames.join(t('sep.comma')), x: p.xName, range });
}

// ---- the ECharts option --------------------------------------------------------------------------

/**
 * The colours of a chart: read from the console's CSS variables by chart.js, so light and dark follow the page.
 * `{ text, muted, line, card, series: [8 colours] }`
 */
export const FALLBACK_THEME = { text: '#1b1f24', muted: '#5a6572', line: '#d3d9e0', card: '#ffffff', series: ['#0b5cad', '#b3261e', '#1b6e3a', '#8a5a00', '#6a3fb5', '#007c89', '#a33b8f', '#4d5b69'] };

/** A "nice" top for a gauge from its value. */
export function niceMax(v) {
  const a = Math.abs(v) || 1;
  const p = 10 ** Math.floor(Math.log10(a));
  for (const m of [1, 2, 2.5, 5, 10]) if (a <= m * p) return m * p;
  return 10 * p;
}

/** The ECharts option of a prepared chart. */
export function toOption(p, theme = FALLBACK_THEME) {
  const d = p.def;
  const textStyle = { color: theme.text };
  const base = {
    animation: false,
    color: theme.series,
    textStyle,
    aria: { enabled: false },
    // richText: the tooltip is drawn inside the picture, never as markup (the page's content security policy)
    tooltip: { renderMode: 'richText', confine: true, trigger: ['pie', 'funnel', 'treemap', 'gauge', 'heatmap', 'scatter'].includes(p.type) ? 'item' : 'axis', textStyle: { color: theme.text }, backgroundColor: theme.card, borderColor: theme.line },
  };
  if (d.title) base.title = { text: d.title, textStyle: { color: theme.text, fontSize: 15 }, left: 'center' };
  const top = d.title ? 36 : 12;
  const axis = (name, extra) => ({ name: name || '', nameLocation: 'middle', nameGap: 34, nameTextStyle: { color: theme.muted }, axisLabel: { color: theme.muted }, axisLine: { lineStyle: { color: theme.line } }, splitLine: { lineStyle: { color: theme.line } }, ...extra });
  const legend = p.series && p.series.length > 1 ? { legend: { bottom: 0, textStyle: { color: theme.text } } } : {};
  const grid = { grid: { top, left: 12, right: 18, bottom: p.series && p.series.length > 1 ? 40 : 12, containLabel: true } };
  const labels = d.show_values ? { label: { show: true, color: theme.text } } : {};
  switch (p.type) {
    case 'bar':
    case 'line':
    case 'area': {
      const cat = (xs) => axis(d.horizontal ? d.y_label : d.x_label, { type: 'category', data: xs, axisTick: { alignWithLabel: true }, splitLine: { show: false } });
      const timeAx = axis(d.x_label, { type: 'time', splitLine: { show: false } });
      const val = axis(d.horizontal ? d.x_label : d.y_label, { type: 'value' });
      const horizontal = p.type === 'bar' && d.horizontal;
      const series = p.series.map((s) => ({
        name: s.name,
        type: p.type === 'bar' ? 'bar' : 'line',
        data: s.data,
        ...(p.type === 'area' ? { areaStyle: { opacity: 0.35 } } : {}),
        ...(d.stacked && p.type !== 'line' ? { stack: 'total' } : {}),
        ...(p.type !== 'bar' ? { showSymbol: s.data.length < 60 } : {}),
        ...labels,
      }));
      return { ...base, ...legend, ...grid, xAxis: horizontal ? val : p.timeAxis ? timeAx : cat(p.cats), yAxis: horizontal ? cat(p.cats) : val, series };
    }
    case 'scatter':
      return { ...base, ...legend, ...grid, xAxis: axis(d.x_label, { type: p.timeAxis ? 'time' : 'value', scale: true, splitLine: { show: false } }), yAxis: axis(d.y_label, { type: 'value' }), series: p.series.map((s) => ({ name: s.name, type: 'scatter', data: s.data, ...labels })) };
    case 'pie':
      return { ...base, legend: { bottom: 0, textStyle: { color: theme.text }, type: 'scroll' }, series: [{ type: 'pie', radius: ['0%', '68%'], center: ['50%', d.title ? '52%' : '46%'], data: p.items, label: { color: theme.text, show: d.show_values !== false }, itemStyle: { borderColor: theme.card, borderWidth: 1 } }] };
    case 'funnel':
      return { ...base, series: [{ type: 'funnel', top, bottom: 12, left: '10%', width: '80%', data: p.items, label: { show: true, color: theme.text, position: 'inside' }, itemStyle: { borderColor: theme.card, borderWidth: 1 } }] };
    case 'treemap':
      return { ...base, series: [{ type: 'treemap', top, bottom: 8, left: 8, right: 8, roam: false, nodeClick: false, breadcrumb: { show: false }, data: p.items, label: { color: theme.text }, itemStyle: { borderColor: theme.card, borderWidth: 2 } }] };
    case 'gauge': {
      const v = p.items.length ? p.items[0].value : 0;
      const max = p.limit || niceMax(v);
      const min = Math.min(0, v);
      return { ...base, series: [{ type: 'gauge', min, max, radius: '88%', center: ['50%', '58%'], progress: { show: true, width: 14 }, axisLine: { lineStyle: { width: 14, color: [[1, theme.line]] } }, axisLabel: { color: theme.muted }, axisTick: { lineStyle: { color: theme.muted } }, splitLine: { lineStyle: { color: theme.muted } }, pointer: { itemStyle: { color: theme.text } }, detail: { color: theme.text, formatter: (x) => short(x), fontSize: 22 }, title: { color: theme.muted }, data: p.items }] };
    }
    case 'heatmap': {
      const lo = Math.min(...p.cells.map((c) => c[2]), 0);
      const hi = Math.max(...p.cells.map((c) => c[2]), 1);
      return {
        ...base, ...grid, grid: { ...grid.grid, bottom: 52 },
        xAxis: axis(d.x_label, { type: 'category', data: p.xs, splitArea: { show: true }, splitLine: { show: false } }),
        yAxis: axis(d.y_label, { type: 'category', data: p.ys, splitArea: { show: true }, splitLine: { show: false } }),
        visualMap: { min: lo, max: hi, calculable: false, orient: 'horizontal', left: 'center', bottom: 4, textStyle: { color: theme.text }, inRange: { color: [theme.card, theme.series[0]] } },
        series: [{ type: 'heatmap', data: p.cells, ...labels }],
      };
    }
    default:
      return base;
  }
}

// ---- figures and tables --------------------------------------------------------------------------

/** A figure tile: one number worked out of one column of the answer, or a refusal. */
export function figureOf(fig, result) {
  const cols = result.columns || [];
  const rows = result.rows || [];
  const i = findColumn(cols, fig.column);
  if (i < 0) return refuse('unknown_column', { name: fig.column, columns: cols.map((c) => c.name).join(', ') });
  if (isMany(cols[i], rows, i)) return refuse('many', { name: cols[i].name });
  if (fig.aggregate === 'count') {
    const n = rows.filter((r) => r[i] !== null && r[i] !== undefined && r[i] !== '').length;
    return { ok: true, value: n, text: fmtFigure(n, fig.format), label: t('chart.figure.count', { name: pretty(cols[i]) }) };
  }
  if (kindOf(cols[i].type) !== 'number') return refuse('not_number', { name: cols[i].name, type: cols[i].type, why: t('chart.err.why_figure') });
  const vs = rows.map((r) => cellNumber(r[i])).filter((v) => v !== null);
  if (vs.some(Number.isNaN)) return refuse('not_number', { name: cols[i].name, type: cols[i].type, why: t('chart.err.why_figure') });
  const value = vs.length === 0 ? null : fig.aggregate === 'sum' ? vs.reduce((a, b) => a + b, 0) : fig.aggregate === 'mean' ? vs.reduce((a, b) => a + b, 0) / vs.length : fig.aggregate === 'min' ? Math.min(...vs) : Math.max(...vs);
  return { ok: true, value, text: value === null ? t('chart.figure.none') : fmtFigure(value, fig.format), label: t(`chart.figure.${fig.aggregate}`, { name: pretty(cols[i]) }) };
}

/** A figure as text: `money` (two decimals), `number`, `percent` (the value is already a percentage), or the value as it is. */
export function fmtFigure(v, format) {
  switch (format) {
    case 'money': return fmtNumber(v, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
    case 'percent': return `${fmtNumber(v, { maximumFractionDigits: 2 })}%`;
    default: return fmtNumber(v, { maximumFractionDigits: 4 });
  }
}

/** A table tile: the columns it names (all when none) and the first rows (10 when none is said). */
export function tableOf(spec, result) {
  const cols = result.columns || [];
  const named = (spec.columns || []).map((n) => findColumn(cols, n));
  if (named.some((i) => i < 0)) {
    const w = spec.columns[named.indexOf(-1)];
    return refuse('unknown_column', { name: w, columns: cols.map((c) => c.name).join(', ') });
  }
  const pick = named.length ? named : cols.map((_, i) => i);
  const max = spec.rows || 10;
  const rows = result.rows || [];
  return { ok: true, headings: pick.map((i) => pretty(cols[i])), rows: rows.slice(0, max).map((r) => pick.map((i) => cellString(r[i]))), shown: Math.min(max, rows.length), total: Math.max(rows.length, Number(result.row_count) || 0) };
}

// ---- dashboards ----------------------------------------------------------------------------------

/** What kind of tile it is: chart, figure or table. */
export function tileKind(tile) {
  return tile.chart ? 'chart' : tile.figure ? 'figure' : 'table';
}

/** The classes that lay a tile on the 4-column grid (it stacks to one column at phone width, see the stylesheet). */
export function tileClass(tile) {
  const w = Math.min(4, Math.max(1, Number(tile.width) || 2));
  const hh = Math.min(4, Math.max(1, Number(tile.height) || 1));
  return `tile w${w} h${hh}`;
}

/** The values the dashboard's parameters start with (the declared defaults, as text; an unchecked box for a boolean). */
export function startValues(decls) {
  const out = {};
  for (const d of decls || []) out[d.name] = d.default === undefined || d.default === null ? (d.type === 'boolean' ? false : '') : d.type === 'boolean' ? d.default === true || d.default === 'true' : String(d.default);
  return out;
}

/** The dashboard's parameters the person has not filled in though they are required: [name]. */
export function missingValues(decls, values) {
  return (decls || []).filter((d) => d.required && d.type !== 'boolean' && String(values[d.name] ?? '').trim() === '').map((d) => d.name);
}

/**
 * The params a tile sends with its saved query: its own values, and `:name` replaced by the dashboard's value of that name
 * (an empty value is left out, so the query's own default or its refusal speaks).
 */
export function tileParams(tile, values, decls) {
  const out = {};
  for (const [k, v] of Object.entries(tile.params || {})) {
    let val = v;
    if (typeof v === 'string' && v.startsWith(':')) {
      const name = v.slice(1);
      val = values[name];
      const decl = (decls || []).find((x) => x.name === name);
      if (decl && decl.type === 'boolean') val = Boolean(val);
      else if (val !== undefined && val !== '' && decl && decl.type === 'integer' && Number.isSafeInteger(Number(String(val).trim()))) val = Number(String(val).trim());
      else if (val !== undefined && val !== '' && decl && decl.type === 'number') val = String(val).trim();
    }
    if (val === undefined || val === '') continue;
    out[k] = val;
  }
  return out;
}

/** The distinct saved queries a dashboard runs, in order. */
export function queriesOf(dash) {
  return [...new Set((dash.tiles || []).map((x) => x.query))];
}

// ---- "chart this result" -------------------------------------------------------------------------

/** A first chart for an answer: the first text or date column along the bottom, the first number columns up, a line over time. */
export function suggest(result) {
  const cols = result.columns || [];
  const kinds = cols.map((c) => kindOf(c.type));
  const numbers = cols.map((c, i) => i).filter((i) => kinds[i] === 'number' && !cols[i].many);
  const xi = cols.findIndex((c, i) => kinds[i] !== 'number' && !c.many);
  const x = xi >= 0 ? xi : 0;
  const ys = (numbers.filter((i) => i !== x).length ? numbers.filter((i) => i !== x) : numbers).slice(0, 2);
  return { chart: kinds[x] === 'date' ? 'line' : 'bar', x: cols[x] ? cols[x].name : '', y: ys.map((i) => cols[i].name), series_by: '', stacked: false, horizontal: false, title: '', x_label: '', y_label: '', show_values: false };
}

/** The chart definition (C1) the panel's state stands for: only what is set, so a saved tile is as small as it can be. */
export function defOf(st) {
  const d = { chart: st.chart, x: st.x, y: [...st.y] };
  if (st.title) d.title = st.title;
  if (st.series_by) d.series_by = st.series_by;
  if (st.stacked && ['bar', 'area'].includes(st.chart)) d.stacked = true;
  if (st.horizontal && st.chart === 'bar') d.horizontal = true;
  if (st.x_label) d.x_label = st.x_label;
  if (st.y_label) d.y_label = st.y_label;
  if (st.show_values) d.show_values = true;
  return d;
}

/** Which of the panel's choices a chart type uses (the others are hidden). */
export function usesOption(type, option) {
  switch (option) {
    case 'series_by': return !['gauge'].includes(type);
    case 'stacked': return type === 'bar' || type === 'area';
    case 'horizontal': return type === 'bar';
    case 'labels': return ['bar', 'line', 'area', 'scatter', 'heatmap'].includes(type);
    case 'many_y': return ['bar', 'line', 'area', 'scatter'].includes(type);
    default: return true;
  }
}

// ---- saving a tile (C12) -------------------------------------------------------------------------

/** The tile the panel's chart makes, for a dashboard file. */
export function tileOf(title, query, params, def, width) {
  const tile = { title, query };
  if (params && Object.keys(params).length) tile.params = params;
  tile.chart = def;
  tile.width = width || 2;
  return tile;
}

/** The name a file of the project may have: lower-case letters, digits and _, 1 to 64. */
export function validName(n) {
  return /^[a-z0-9_]{1,64}$/.test(String(n || ''));
}

/** A name made from a title: "Sales by region" is sales_by_region. */
export function nameFrom(text) {
  return String(text || '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '').slice(0, 64);
}

/**
 * The dashboard file with the tile added: the existing file's text (or null for a new dashboard) and the tile.  The tile replaces
 * one of the same title.  Returns `{ ok: true, text }` or `{ ok: false, why: 'many' | 'damaged' }`.
 */
export function withTile(existing, title, tile) {
  let dash;
  if (existing === null || existing === undefined) {
    dash = { webmv: 1, title, tiles: [] };
  } else {
    try { dash = JSON.parse(existing); } catch (e) { return { ok: false, why: 'damaged' }; }
    if (!dash || typeof dash !== 'object' || !Array.isArray(dash.tiles)) return { ok: false, why: 'damaged' };
  }
  const at = dash.tiles.findIndex((x) => x.title === tile.title);
  if (at >= 0) dash.tiles[at] = tile;
  else dash.tiles.push(tile);
  if (dash.tiles.length > MAX_TILES) return { ok: false, why: 'many' };
  return { ok: true, text: `${JSON.stringify(dash, null, 2)}\n` };
}

/** The folder a project file of a kind lives in. */
export const HOMES = { form: 'forms', app: 'apps', query: 'queries', report: 'reports', dashboard: 'dashboards', file: 'files' };

/**
 * The body of `POST /dbs/{db}/deployments` for the live version plus some files: the live version's programs and files as they
 * are, and `add` ({ path: text }) put in or replaced.  `live` is the answer of `GET .../deployments/{v}?source=true`.  A project
 * with formulas blocks cannot be sent through the API: `{ ok: false, why: 'formulas' }`.
 */
export function bundleWith(live, add) {
  const programs = {};
  for (const p of (live && live.programs) || []) programs[p.name] = p.source ?? '';
  const files = {};
  for (const f of (live && live.files) || []) {
    if (f.kind === 'formulas') return { ok: false, why: 'formulas' };
    files[f.path] = f.text;
  }
  for (const [path, text] of Object.entries(add)) files[path] = text;
  return { ok: true, body: { programs, files } };
}
