import assert from 'node:assert/strict';
import test from 'node:test';
import { embedReachedEnd, PlaybackSeek, seekPosition } from './playbackSeek.ts';

test('a seek made before the iframe is ready holds through the command dispatch', () => {
  const seek = new PlaybackSeek();
  seek.request(0);
  seek.request(42.25);
  assert.equal(seek.acceptEmbed(0, 10_000, 1), false);
  assert.equal(seek.target, 42.25);
  seek.sentToEmbed(10_000);
  assert.equal(seek.acceptEmbed(0, 10_100, 1), false);
  assert.equal(seek.acceptEmbed(42.25, 10_200, 1), true);
  assert.equal(seek.target, null);
});

test('late time reports cannot undo the most recent rapid seek', () => {
  const seek = new PlaybackSeek();
  seek.request(75);
  seek.sentToEmbed(100);
  seek.request(12);
  seek.sentToEmbed(200);
  assert.equal(seek.acceptEmbed(75, 210, 1), false);
  assert.equal(seek.acceptEmbed(12, 220, 1), true);
  assert.equal(seek.acceptEmbed(75.2, 230, 1), false);
  assert.equal(seek.acceptEmbed(12.5, 740, 1), true);
  assert.equal(seek.acceptEmbed(11, 780, 1), false);
});

test('restarting only accepts a new end after reaching the end again', () => {
  const seek = new PlaybackSeek();
  seek.request(0);
  seek.sentToEmbed(100);
  assert.equal(seek.acceptEmbed(180, 110, 1), false);
  assert.equal(embedReachedEnd(seek.target !== null, 180, 180), false);
  assert.equal(seek.acceptEmbed(0, 120, 1), true);
  assert.equal(embedReachedEnd(seek.target !== null, 0, 180), false);
  assert.equal(embedReachedEnd(false, 0.5, 1.5), false);
  assert.equal(embedReachedEnd(false, 1.4, 1.5), true);
});

test('seek targets stay within a known timeline and retain fractions', () => {
  assert.equal(seekPosition(20.125, 60), 20.125);
  assert.equal(seekPosition(90, 60), 60);
  assert.equal(seekPosition(90, 0), 90);
  assert.equal(seekPosition(-1, 60), 0);
});
