// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// Money in the studio (names table S1, S3, M10, M11, M14 and section 9).  A field the catalog shows as money
// (`currency`: a code, or `currency_field`: the KEY of the form's own field that holds each record's code) is written for
// the person with the browser's own Intl.NumberFormat in their locale, formatting the stored decimal STRING - never a JS
// Number, whose digits run out near 15.  The places are the larger of the field's and the currency's (the server's rule).
// A person who may not read the currency field - the field is not in the form (an app that narrows it away), is hidden or
// masked, or the record lists it as masked - sees the plain number: no symbol, no code, no text, and the FIELD's places,
// never the currency's (a currency's own places would tell what it is).  Values in a request or an answer stay canonical.
// No DOM here, so Deno can test it.

import { effectiveLocale } from './i18n.js';

const CANONICAL = /^-?\d+(\.\d+)?$/;
let known = null;

/** Is `c` an ISO 4217 code this browser knows (any case)?  Where the browser cannot list them, three letters. */
export function isCurrencyCode(c) {
  if (typeof c !== 'string' || !/^[A-Za-z]{3}$/.test(c)) return false;
  if (known === null) {
    try { known = new Set(Intl.supportedValuesOf('currency')); } catch (e) { known = false; }
  }
  return known === false || known.has(c.toUpperCase());
}

/** The places of a `number(N)` field (null for a plain `number`). */
export function scaleOf(f) {
  const m = /^number\((\d+)\)/.exec(String(f && f.type ? f.type : ''));
  return m ? Number(m[1]) : null;
}

/** Does the catalog show this field as money? */
export function isMoney(f) {
  // `currency_field: null` is the server saying "money, but this form does not carry the currency field": the plain number
  // a column of a group is money too (each row has its amount); a list outside a group is not shown as one amount
  return Boolean(f && (f.currency || f.currency_field || f.currency_field === null) && (f.group || (f.shape !== 'multi' && f.shape !== 'multi2')));
}

/** Row `i` of a group as {key: text}: each member of the group in the form, its i-th value (the record's lists are by column). */
export function lineAt(form, group, fields, i) {
  const line = {};
  for (const m of (form && form.fields) || []) {
    if (m.group !== group) continue;
    const v = fields ? fields[m.key] : undefined;
    line[m.key] = Array.isArray(v) ? (v[i] ?? '') : (typeof v === 'string' && i === 0 ? v : '');
  }
  return line;
}

/** The places a currency has in `loc` (ISO digits: JPY 0, USD 2, BHD 3). */
export function currencyDigits(code, loc) {
  try { return new Intl.NumberFormat(loc, { style: 'currency', currency: code }).resolvedOptions().maximumFractionDigits; } catch (e) { return 2; }
}

/**
 * The currency of a field's value for this record: {kind: 'none'} (not money), {kind: 'plain'} (no currency to show: none asked for, an
 * empty currency field, or one the person may not read), {kind: 'code', code} or {kind: 'text', text} (a currency field that is not a code).
 * `fields` is the record's values by key, `masked` its masked keys.
 */
export function resolveCurrency(f, form, fields, masked, line) {
  if (!isMoney(f)) return { kind: 'none' };
  if (f.currency) return { kind: 'code', code: String(f.currency).toUpperCase() };
  const cf = ((form && form.fields) || []).find((x) => x.key === f.currency_field);
  if (!cf || cf.hidden || cf.masked || (masked || []).includes(cf.key)) return { kind: 'plain' };
  // a column of a group: its currency field is a column of the same group (read from the row `line`) or a field of the record
  const raw = f.group && cf.group === f.group ? (line ? line[cf.key] : undefined) : (fields ? fields[cf.key] : undefined);
  if (typeof raw !== 'string') return { kind: 'plain' };
  const text = raw.trim();
  if (text === '' || text === '***') return { kind: 'plain' };
  return isCurrencyCode(text) ? { kind: 'code', code: text.toUpperCase() } : { kind: 'text', text };
}

/**
 * The stored decimal text `value` written as money for `cur` in `loc`; null when it is not a canonical number (the caller shows it as it
 * is).  `scale` is the field's places (null: the value's own).
 */
export function moneyText(value, scale, cur, loc) {
  const s = String(value === null || value === undefined ? '' : value).trim();
  if (!CANONICAL.test(s)) return null;
  const own = (s.split('.')[1] || '').length;
  const places = scale === null || scale === undefined ? own : scale;
  try {
    if (cur.kind === 'code') {
      const p = Math.max(places, currencyDigits(cur.code, loc));
      return new Intl.NumberFormat(loc, { style: 'currency', currency: cur.code, minimumFractionDigits: p, maximumFractionDigits: p }).format(s);
    }
    const plain = new Intl.NumberFormat(loc, { minimumFractionDigits: places, maximumFractionDigits: places }).format(s);
    return cur.kind === 'text' ? `${plain} ${cur.text}` : plain;
  } catch (e) {
    return null;
  }
}

/**
 * A field's value as the person reads it in a table cell or a read-only place: money for a money field with a value, else null (the
 * caller writes the value as it is).  `locale` is for tests; the person's own is used otherwise.
 */
export function showMoney(f, form, rec, locale) {
  if (!isMoney(f) || !rec || !rec.fields) return null;
  const masked = rec.masked || [];
  if (masked.includes(f.key)) return null;
  const v = rec.fields[f.key];
  const loc = locale || effectiveLocale();
  if (f.group && Array.isArray(v)) {
    // a group's column: each row's amount in its own row's currency (or the record's)
    const parts = v.map((x, i) => (typeof x === 'string' && x !== '' ? (moneyText(x, scaleOf(f), resolveCurrency(f, form, rec.fields, masked, lineAt(form, f.group, rec.fields, i)), loc) ?? x) : ''));
    return parts.some((p) => p !== '') ? parts.filter((p) => p !== '').join(', ') : null;
  }
  if (typeof v !== 'string' || v === '') return null;
  return moneyText(v, scaleOf(f), resolveCurrency(f, form, rec.fields, masked), loc);
}

/**
 * What a person typed in a money field, as the canonical decimal text (names table S3, M6): the locale's own marks and grouping, plain
 * groups, spaces and `'` where the locale writes a space or an apostrophe, the minus as `-` or U+2212 or the whole in ( ), the currency's
 * symbol, narrow symbol or code, and the canonical `1234.50` itself.  Never rounds.  null when it does not read as a number.
 */
export function parseMoney(text, loc, cur) {
  let s = String(text === null || text === undefined ? '' : text).trim();
  if (s === '') return '';
  let group = ',';
  let decimal = '.';
  try {
    const parts = new Intl.NumberFormat(loc).formatToParts(-1234567.891);
    group = (parts.find((p) => p.type === 'group') || { value: ',' }).value;
    decimal = (parts.find((p) => p.type === 'decimal') || { value: '.' }).value;
  } catch (e) { /* the defaults */ }
  // the canonical form is read as it is, unless the locale writes its grouping with a point and the text is a point-grouped whole number
  if (CANONICAL.test(s)) {
    const pointGrouped = group === '.' && /^-?\d{1,3}(\.\d{3})+$/.test(s);
    if (!pointGrouped) return s;
  }
  let neg = false;
  if (/^\(.*\)$/.test(s)) {
    neg = true;
    s = s.slice(1, -1).trim();
  }
  if (cur && cur.kind === 'code') {
    for (const display of ['symbol', 'narrowSymbol', 'code']) {
      try {
        const sym = new Intl.NumberFormat(loc, { style: 'currency', currency: cur.code, currencyDisplay: display }).formatToParts(1).find((p) => p.type === 'currency');
        if (sym && sym.value) s = s.split(sym.value).join('');
      } catch (e) { /* not available */ }
    }
  }
  s = s.replace(/−/g, '-').trim();
  if (s.startsWith('-')) {
    neg = !neg;
    s = s.slice(1).trim();
  }
  const spaceLike = /^[\s   ]$/.test(group) || group === "’" || group === "'";
  const marks = new Set([group]);
  if (spaceLike) for (const c of [' ', ' ', ' ', ' ', "'", '’']) marks.add(c);
  let out = '';
  for (const c of s) {
    if (c === decimal) out += '.';
    else if (marks.has(c)) continue;
    else out += c;
  }
  if (!CANONICAL.test(out)) return null;
  return neg && !/^0(\.0*)?$/.test(out) ? `-${out}` : out;
}

/** The locale the page writes in (the person's own, else the page's language). */
export function pageLocale() {
  return effectiveLocale();
}
