import assert from 'node:assert/strict';
import { test } from 'node:test';
import { playOutcome, type LeftSong } from './playOutcome.ts';

const left = (over: Partial<LeftSong>): LeftSong => ({
  reason: 'skip',
  heardMs: 10_000,
  positionMs: 10_000,
  lengthMs: 200_000,
  counted: false,
  ...over,
});

test('a song that ends, or crossfades out, is finished', () => {
  assert.equal(
    playOutcome(left({ reason: 'ended', heardMs: 200_000 })),
    'finished',
  );
});

test('Next at 29 seconds is an early skip, at 31 a late one', () => {
  assert.equal(playOutcome(left({ heardMs: 29_000 })), 'skipped_early');
  assert.equal(playOutcome(left({ heardMs: 31_000 })), 'skipped_late');
});

test('past the play count it was played, past 80 % it was finished', () => {
  assert.equal(
    playOutcome(left({ heardMs: 100_000, positionMs: 158_000, counted: true })),
    'played',
  );
  assert.equal(
    playOutcome(left({ heardMs: 100_000, positionMs: 162_000, counted: true })),
    'finished',
  );
});

test('offline, a new list, or a song that never played says nothing', () => {
  assert.equal(playOutcome(left({ reason: 'offline' })), null);
  assert.equal(playOutcome(left({ reason: 'jump' })), null);
  assert.equal(playOutcome(left({ heardMs: 400 })), null);
  assert.equal(playOutcome(left({ reason: 'ended', heardMs: 0 })), null);
});

test('a song that could not play failed, however long it was heard', () => {
  assert.equal(playOutcome(left({ reason: 'failed', heardMs: 0 })), 'failed');
});

test('a jump after the play count still counts the play', () => {
  assert.equal(
    playOutcome(left({ reason: 'jump', heardMs: 100_000, counted: true })),
    'played',
  );
});
