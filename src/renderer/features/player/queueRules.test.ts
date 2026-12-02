import assert from 'node:assert/strict';
import { test } from 'node:test';
import { startAdded } from './queueRules.ts';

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
