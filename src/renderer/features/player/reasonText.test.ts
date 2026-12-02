import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reasonText } from './reasonText.ts';

const s = (reason: string, about: string | null = null, extra = {}) =>
  ({ reason, about, forMember: null, ...extra }) as Parameters<
    typeof reasonText
  >[0];

test('each reason reads as a short line', () => {
  assert.equal(
    reasonText(s('because', 'Low Tide'), 'Aster', 12),
    'Because you played Low Tide',
  );
  assert.equal(reasonText(s('artist', 'Aster'), 'Aster', 12), 'You like Aster');
  assert.equal(
    reasonText(s('new', 'Nora Vale'), 'Mirela', 12),
    'New to you, like Nora Vale',
  );
  assert.equal(
    reasonText(s('rediscover'), 'Velle', 12),
    'One you loved, back again',
  );
  assert.equal(reasonText(s('library'), 'X', 12), 'From your library');
});

test('the time of day is named', () => {
  assert.equal(
    reasonText(s('time', 'Sable Hours'), 'Sable Hours', 23),
    'You play Sable Hours at night',
  );
  assert.equal(
    reasonText(s('time', null), 'Oro', 8),
    'You play Oro in the morning',
  );
});

test('a party pick says who it is for', () => {
  assert.equal(
    reasonText(s('party', null, { forMember: 'Cai' }), 'Oro', 12),
    'For Cai',
  );
  assert.equal(reasonText(s('party'), 'Oro', 12), 'For everyone');
});

test('smart shuffle marks its songs as suggested', () => {
  assert.equal(
    reasonText(s('because', 'Low Tide', { smart: true }), 'A', 12),
    'Suggested · Because you played Low Tide',
  );
});

test('an untagged artist is not named', () => {
  assert.equal(reasonText(s('new', 'Unknown artist'), 'X', 12), 'New to you');
});
