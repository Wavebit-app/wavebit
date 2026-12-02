import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  autoplaySeed,
  dropFrom,
  smartOrder,
  startAdded,
} from './queueRules.ts';

test('a Play next song becomes the current song, right after the one before', () => {
  const next = startAdded(
    { queue: ['a', 'b', 'c'], index: 0, order: [0, 1, 2], autoplayStart: null },
    'x',
  );
  assert.deepEqual(next.queue, ['a', 'x', 'b', 'c']);
  assert.equal(next.queue[next.index], 'x');
  assert.deepEqual(next.order, [0, 1, 2, 3]);
  assert.equal(next.autoplayStart, null);
});

test('shuffle order and AutoPlay’s section move with it', () => {
  // Shuffled: c, a, b. Playing a (index 0). AutoPlay starts at b (index 1).
  const next = startAdded(
    { queue: ['a', 'b', 'c'], index: 0, order: [2, 0, 1], autoplayStart: 1 },
    'x',
  );
  assert.deepEqual(next.queue, ['a', 'x', 'b', 'c']);
  // c moved to 3, b to 2; x plays straight after a.
  assert.deepEqual(next.order, [3, 0, 1, 2]);
  assert.equal(next.queue[next.autoplayStart!], 'b');
});

test('AutoPlay songs before the current one stay where they are', () => {
  const next = startAdded(
    {
      queue: ['a', 'auto1', 'auto2'],
      index: 2,
      order: [0, 1, 2],
      autoplayStart: 1,
    },
    'x',
  );
  assert.deepEqual(next.queue, ['a', 'auto1', 'auto2', 'x']);
  assert.equal(next.autoplayStart, 1);
  assert.equal(next.index, 3);
});

test('with nothing playing, the song goes first', () => {
  const next = startAdded(
    { queue: [], index: -1, order: [], autoplayStart: null },
    'x',
  );
  assert.deepEqual(next.queue, ['x']);
  assert.equal(next.index, 0);
  assert.deepEqual(next.order, [0]);
});

const id = (s: string) => s;

test('AutoPlay grows from the last song kept, not the last one queued', () => {
  assert.equal(autoplaySeed('b', ['a', 'b', 'c'], id, new Set()), 'b');
});

test('a kept song no longer in the queue, or none kept, falls back to the tail', () => {
  assert.equal(autoplaySeed('gone', ['a', 'b', 'c'], id, new Set()), 'c');
  assert.equal(autoplaySeed(null, ['a', 'b', 'c'], id, new Set()), 'c');
});

test('a seed already asked is passed over', () => {
  assert.equal(autoplaySeed('b', ['a', 'b', 'c'], id, new Set(['b'])), 'c');
  assert.equal(
    autoplaySeed('b', ['a', 'b', 'c'], id, new Set(['b', 'c'])),
    null,
  );
  assert.equal(autoplaySeed(null, [], id, new Set()), null);
});

test('dropping songs closes up the order and AutoPlay’s section', () => {
  const next = dropFrom(
    {
      queue: ['a', 'b', 'auto1', 'auto2', 'auto3'],
      index: 1,
      order: [0, 1, 4, 2, 3],
      autoplayStart: 2,
    },
    new Set([2, 4]),
  );
  assert.deepEqual(next.queue, ['a', 'b', 'auto2']);
  assert.equal(next.index, 1);
  assert.deepEqual(next.order, [0, 1, 2]);
  assert.equal(next.autoplayStart, 2);
});

test('dropping every AutoPlay song ends its section', () => {
  const next = dropFrom(
    { queue: ['a', 'auto1'], index: 0, order: [0, 1], autoplayStart: 1 },
    new Set([1]),
  );
  assert.equal(next.autoplayStart, null);
});

test('smart shuffle puts one suggestion after every three songs', () => {
  assert.deepEqual(
    smartOrder([1, 2, 3, 4, 5, 6, 7], [10, 11, 12]),
    [1, 2, 3, 10, 4, 5, 6, 11, 7],
  );
  assert.deepEqual(smartOrder([1, 2], [10]), [1, 2]);
});
