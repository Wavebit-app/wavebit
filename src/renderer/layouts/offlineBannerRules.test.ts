import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ConnectionState } from '../../shared/schemas/connection';
import {
  BACK_FOR_MS,
  CHECKING_AFTER_MS,
  bannerFor,
  forHow,
  nextChangeIn,
} from './offlineBannerRules.ts';

const at = (
  state: ConnectionState['state'],
  since = 0,
  back = false,
): ConnectionState => ({ state, since, back });

test('online shows nothing, unless it just came back', () => {
  assert.equal(bannerFor(at('online'), 10_000, false), null);
  assert.equal(bannerFor(at('online', 0, true), 1_000, false)?.kind, 'back');
  assert.equal(bannerFor(at('online', 0, true), BACK_FOR_MS, false), null);
});

test('a quick check never shows', () => {
  assert.equal(bannerFor(at('checking'), CHECKING_AFTER_MS - 1, false), null);
  assert.equal(
    bannerFor(at('checking'), CHECKING_AFTER_MS, false)?.kind,
    'checking',
  );
});

test('offline says for how long, and offers Try again', () => {
  const b = bannerFor(at('offline'), 4 * 60_000 + 5, false)!;
  assert.equal(b.kind, 'offline');
  assert.equal(b.title, 'You’re offline · for 4 min');
  assert.equal(b.retry, true);
  assert.equal(
    bannerFor(at('offline'), 30_000, false)!.title,
    'You’re offline',
  );
});

test('× hides it until the connection is back', () => {
  assert.equal(bannerFor(at('offline'), 1, true), null);
  assert.equal(bannerFor(at('limited'), 1, true), null);
  assert.equal(bannerFor(at('online', 0, true), 1, true)?.kind, 'back');
});

test('limited asks for the sign-in page', () => {
  assert.equal(bannerFor(at('limited'), 1, false)?.kind, 'limited');
});

test('forHow counts minutes, then hours', () => {
  assert.equal(forHow(59_999), '');
  assert.equal(forHow(60_000), ' · for 1 min');
  assert.equal(forHow(89 * 60_000), ' · for 89 min');
  assert.equal(forHow(90 * 60_000), ' · for 1 hour');
  assert.equal(forHow(3 * 3_600_000), ' · for 3 hours');
});

test('the page wakes only when the banner would change', () => {
  assert.equal(nextChangeIn(at('online'), 5), null);
  assert.equal(nextChangeIn(at('online', 0, true), 1_000), BACK_FOR_MS - 1_000);
  assert.equal(nextChangeIn(at('checking'), 500), CHECKING_AFTER_MS - 500);
  assert.equal(nextChangeIn(at('checking'), 5_000), null);
  assert.equal(nextChangeIn(at('offline'), 61_000), 59_000);
  assert.equal(nextChangeIn(at('limited'), 5), null);
});
