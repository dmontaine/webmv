// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

// Money in the studio (names table S1, S3, M10, M11, M14, section 9): written with Intl on the stored decimal STRING, the currency
// of a record from its currency field only when the person may read it, and what a person types read back as the canonical decimal.

import { assert, assertEquals } from './assert.js';
import { isMoney, moneyText, parseMoney, resolveCurrency, scaleOf, showMoney } from '../../assets/moneylib.js';

const NB = ' ';

const f = (key, extra = {}) => ({ id: key, key, name: key.toUpperCase(), label: key, type: 'text', shape: 'single', hidden: false, readonly: false, writable: true, masked: false, group: null, path: [], ...extra });
const FORM = { fields: [f('total', { type: 'number(2)', currency_field: 'cur' }), f('cur'), f('fixed', { type: 'number(0)', currency: 'USD' }), f('four', { type: 'number(4)', currency: 'usd' })] };

Deno.test('a field is money when the catalog gives it a currency or a currency field, and its places are the field\'s', () => {
  assert(isMoney(FORM.fields[0]) && isMoney(FORM.fields[2]) && !isMoney(FORM.fields[1]));
  assert(!isMoney(f('g', { type: 'number(2)', currency: 'USD', shape: 'multi' })), 'a list is not shown as one amount');
  assertEquals(scaleOf(FORM.fields[0]), 2);
  assertEquals(scaleOf(f('n', { type: 'number' })), null);
});

Deno.test('the currency comes from the record\'s currency field only when the person may read it (section 9)', () => {
  const total = FORM.fields[0];
  assertEquals(resolveCurrency(total, FORM, { total: '10.00', cur: 'eur' }, []), { kind: 'code', code: 'EUR' });
  assertEquals(resolveCurrency(total, FORM, { total: '10.00', cur: '' }, []), { kind: 'plain' });
  assertEquals(resolveCurrency(total, FORM, { total: '10.00', cur: 'XYZ' }, []), { kind: 'text', text: 'XYZ' });
  // masked in this record, hidden or masked in the form, or not in the form at all (an app that narrows it away): the plain number
  assertEquals(resolveCurrency(total, FORM, { total: '10.00', cur: '***' }, ['cur']), { kind: 'plain' });
  assertEquals(resolveCurrency(total, { fields: [total, f('cur', { masked: true })] }, { total: '10.00', cur: 'EUR' }, []), { kind: 'plain' });
  assertEquals(resolveCurrency(total, { fields: [total, f('cur', { hidden: true })] }, { total: '10.00', cur: 'EUR' }, []), { kind: 'plain' });
  assertEquals(resolveCurrency(total, { fields: [total] }, { total: '10.00', cur: 'EUR' }, []), { kind: 'plain' });
  assertEquals(resolveCurrency(FORM.fields[2], FORM, {}, []), { kind: 'code', code: 'USD' });
  assertEquals(resolveCurrency(FORM.fields[1], FORM, {}, []), { kind: 'none' });
  // the server's `currency_field: null`: money, but the form carries no currency field
  assertEquals(resolveCurrency(f('x', { type: 'number(2)', currency_field: null }), FORM, { x: '1.00' }, []), { kind: 'plain' });
});

Deno.test('money is written by Intl from the decimal string, with the larger of the field\'s places and the currency\'s', () => {
  assertEquals(moneyText('1234.5', 2, { kind: 'code', code: 'USD' }, 'en-US'), '$1,234.50');
  assertEquals(moneyText('1235', 0, { kind: 'code', code: 'USD' }, 'en-US'), '$1,235.00', 'number(0) in USD');
  assertEquals(moneyText('123.4567', 4, { kind: 'code', code: 'USD' }, 'en-US'), '$123.4567', 'number(4) in USD');
  assertEquals(moneyText('1235', 0, { kind: 'code', code: 'JPY' }, 'en-US'), '¥1,235');
  assertEquals(moneyText('1234.5', 2, { kind: 'code', code: 'EUR' }, 'de-DE'), `1.234,50${NB}€`);
  // digits past what a JS Number holds are kept: the string is formatted, never a Number
  assertEquals(moneyText('12345678901234567.89', 2, { kind: 'code', code: 'USD' }, 'en-US'), '$12,345,678,901,234,567.89');
  assertEquals(moneyText('-1234.5', 2, { kind: 'code', code: 'USD' }, 'en-US'), '-$1,234.50');
  assertEquals(moneyText('twelve', 2, { kind: 'code', code: 'USD' }, 'en-US'), null, 'not a number: shown as it is');
});

Deno.test('a reader who may not read the currency sees the plain number with the field\'s places, never the currency\'s', () => {
  // BHD has three places and JPY none: neither shows
  assertEquals(moneyText('1234.5', 2, { kind: 'plain' }, 'en-US'), '1,234.50');
  assertEquals(moneyText('1234', 0, { kind: 'plain' }, 'en-US'), '1,234');
  assertEquals(moneyText('1234.5', 2, { kind: 'text', text: 'XYZ' }, 'en-US'), '1,234.50 XYZ');
});

Deno.test('a table cell shows money for a money field, and the plain number when the currency field is masked or left out', () => {
  const rec = { id: 'a', fields: { total: '1234.5', cur: 'EUR', fixed: '1235', four: '123.4567' }, masked: [] };
  assertEquals(showMoney(FORM.fields[0], FORM, rec, 'en-US'), '€1,234.50');
  assertEquals(showMoney(FORM.fields[2], FORM, rec, 'en-US'), '$1,235.00');
  assertEquals(showMoney(FORM.fields[3], FORM, rec, 'en-US'), '$123.4567');
  assertEquals(showMoney(FORM.fields[0], FORM, { ...rec, masked: ['cur'], fields: { ...rec.fields, cur: '***' } }, 'en-US'), '1,234.50');
  assertEquals(showMoney(FORM.fields[0], { fields: [FORM.fields[0]] }, rec, 'en-US'), '1,234.50', 'the form leaves the currency field out');
  assertEquals(showMoney(FORM.fields[1], FORM, rec, 'en-US'), null, 'not money');
  assertEquals(showMoney(FORM.fields[0], FORM, { ...rec, fields: { ...rec.fields, total: '' } }, 'en-US'), null, 'no value');
});

Deno.test('a money column of a group follows each ROW\'s currency, or the record\'s (names table M11), and the plain number when it may not be read', () => {
  const GF = {
    fields: [
      f('rcur'),
      f('amt', { type: 'number(2)', shape: 'multi', group: 'lines', currency_field: 'lcur' }),
      f('lcur', { shape: 'multi', group: 'lines' }),
      f('rec', { type: 'number(2)', shape: 'multi', group: 'lines', currency_field: 'rcur' }),
    ],
  };
  const [rcur, amt, lcur, rec] = GF.fields;
  assert(isMoney(amt) && isMoney(rec) && !isMoney(lcur), 'a column of a group is money, the currency column is not');
  const fields = { rcur: 'GBP', amt: ['10.00', '20.00'], lcur: ['EUR', 'USD'], rec: ['1.50', '2.50'] };
  const r = { id: 'a', fields, masked: [] };
  assertEquals(showMoney(amt, GF, r, 'en-US'), '€10.00, $20.00');
  assertEquals(showMoney(rec, GF, r, 'en-US'), '£1.50, £2.50', 'a field of the record: every row follows it');
  assertEquals(resolveCurrency(amt, GF, fields, [], { lcur: 'EUR' }), { kind: 'code', code: 'EUR' });
  assertEquals(showMoney(amt, GF, { ...r, masked: ['lcur'] }, 'en-US'), '10.00, 20.00', 'a currency column the person may not read: the plain numbers');
  assertEquals(showMoney(amt, { fields: [amt] }, r, 'en-US'), '10.00, 20.00', 'the form leaves the currency column out');
  assertEquals(rcur.key, 'rcur');
});

Deno.test('what a person types in a money field is read as the locale writes it, or canonically, and never rounded', () => {
  const usd = { kind: 'code', code: 'USD' };
  const eur = { kind: 'code', code: 'EUR' };
  assertEquals(parseMoney('$1,234.50', 'en-US', usd), '1234.50');
  assertEquals(parseMoney('1,234.50', 'en-US', usd), '1234.50');
  assertEquals(parseMoney('(1,234.50)', 'en-US', usd), '-1234.50');
  assertEquals(parseMoney('-$1,234.50', 'en-US', usd), '-1234.50');
  assertEquals(parseMoney('1234.50', 'en-US', usd), '1234.50', 'the canonical form');
  assertEquals(parseMoney('1.234,50 €', 'de-DE', eur), '1234.50');
  assertEquals(parseMoney(`1.234,50${NB}€`, 'de-DE', eur), '1234.50');
  assertEquals(parseMoney('1234.50', 'de-DE', eur), '1234.50', 'canonical in a comma locale');
  assertEquals(parseMoney('1.234', 'de-DE', eur), '1234', 'a point that groups in de');
  assertEquals(parseMoney('1 234,50', 'fr-FR', eur), '1234.50');
  assertEquals(parseMoney('1 234,50', 'fr-FR', eur), '1234.50');
  assertEquals(parseMoney('12,34,567.00', 'en-IN', { kind: 'code', code: 'INR' }), '1234567.00');
  assertEquals(parseMoney('1’234.50', 'de-CH', { kind: 'code', code: 'CHF' }), '1234.50');
  assertEquals(parseMoney("1'234.50", 'de-CH', { kind: 'code', code: 'CHF' }), '1234.50');
  assertEquals(parseMoney('USD 1,234.5678', 'en-US', usd), '1234.5678', 'never rounds');
  assertEquals(parseMoney('twelve', 'en-US', usd), null);
  assertEquals(parseMoney('', 'en-US', usd), '');
});
