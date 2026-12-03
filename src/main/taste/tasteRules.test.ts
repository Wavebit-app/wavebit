import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { PlayedSong } from '../../shared/schemas/library.ts';
import type { PartyPlayback, PartyTrack } from '../../shared/schemas/party.ts';
import {
  MAX_MIXES,
  artistKey,
  clockOf,
  dropMixesOf,
  findMix,
  keepTodaysMixes,
  readSavedMixes,
  type SavedMix,
  fromPlayed,
  fromRadio,
  partySignals,
  songKey,
  toPlayed,
} from './tasteRules.ts';

test('one song however it reached the listener', () => {
  const key = songKey('Low Tide', 'Nora Vale');
  for (const [title, artist] of [
    ['Low Tide (Official Video)', 'Nora Vale'],
    ['Low Tide (feat. Aster)', 'Nora Vale, Aster'],
    ['  low tide ', 'Nora Vale - Topic'],
    ['Low Tide [Official Audio]', 'Nora Vale & Aster'],
  ])
    assert.equal(songKey(title!, artist!), key, `${title} / ${artist}`);
  assert.notEqual(
    songKey('Low Tide (Live)', 'Nora Vale'),
    key,
    'a live take is another recording',
  );
  assert.equal(artistKey('Aster, Mirela'), 'aster');
});

const played: PlayedSong = {
  id: 'youtube:abcdefghijk',
  title: 'Low Tide',
  artist: 'Nora Vale',
  album: '',
  albumKey: null,
  artwork: 'https://lh3.googleusercontent.com/x',
  durationMs: 200_000,
  spotifyUri: null,
  videoId: 'abcdefghijk',
  match: null,
};

test('a played song survives the round trip through Taste', () => {
  assert.deepEqual(toPlayed(fromPlayed(played)), played);
  const file = {
    ...played,
    id: '0123456789abcdef',
    videoId: null,
    albumKey: 'fedcba9876543210',
    artwork: 'media://art/fedcba9876543210',
  };
  assert.deepEqual(toPlayed(fromPlayed(file)), file);
});

test('what comes back from storage is checked', () => {
  const bad = fromPlayed(played);
  assert.equal(
    toPlayed({ ...bad, id: 'javascript:alert(1)', videoId: undefined }),
    null,
  );
  assert.equal(
    toPlayed({ ...bad, artwork: 'http://example.com/x.jpg' })?.artwork,
    null,
  );
  assert.equal(toPlayed({ ...bad, albumKey: '../../etc' })?.albumKey, null);
  const spotify = toPlayed({
    ...bad,
    id: 'spotify:track:0123456789abcdefABCDEF',
    videoId: undefined,
  });
  assert.equal(spotify?.spotifyUri, 'spotify:track:0123456789abcdefABCDEF');
  assert.deepEqual(spotify?.match?.artists, ['Nora Vale']);
});

test('a radio song keeps only https covers', () => {
  const s = fromRadio({
    videoId: 'abcdefghijk',
    title: 'X',
    artists: 'Y',
    durationMs: 1,
    imageUrl: 'data:x',
    isVideo: false,
  });
  assert.equal(s.artwork, undefined);
  assert.equal(s.id, 'youtube:abcdefghijk');
});

test('the clock is local hour and weekend', () => {
  assert.deepEqual(clockOf(new Date(2026, 11, 5, 23, 10)), {
    hour: 23,
    weekend: true,
  });
  assert.deepEqual(clockOf(new Date(2026, 11, 7, 8, 0)), {
    hour: 8,
    weekend: false,
  });
});

const track = (videoId: string, fromAutoplay = false): PartyTrack => ({
  videoId,
  title: videoId,
  artist: 'A',
  thumbnailUrl: null,
  durationMs: 200_000,
  fromAutoplay,
});

const playback = (over: Partial<PartyPlayback>): PartyPlayback => ({
  seq: 1,
  track: null,
  queueSeq: 1,
  queueIndex: 0,
  isPlaying: true,
  positionMs: 0,
  anchorMs: 0,
  effectivePositionMs: 0,
  startedBy: null,
  startedByName: null,
  autoplayEnabled: true,
  ...over,
});

test('who started a song, and who skipped the last one early', () => {
  const before = playback({
    track: track('aaaaaaaaaaa'),
    anchorMs: 1_000,
    positionMs: 0,
  });
  const after = playback({
    track: track('bbbbbbbbbbb'),
    anchorMs: 11_000,
    startedBy: 'ana',
  });
  assert.deepEqual(
    partySignals(before, after).map((s) => [
      s.memberId,
      s.signal,
      s.track.videoId,
    ]),
    [
      ['ana', 'started', 'bbbbbbbbbbb'],
      ['ana', 'skipped', 'aaaaaaaaaaa'],
    ],
  );
});

test('a song heard past 30 s, AutoPlay moving on, or no change says nothing', () => {
  const before = playback({
    track: track('aaaaaaaaaaa'),
    anchorMs: 0,
    positionMs: 25_000,
  });
  const late = playback({
    track: track('bbbbbbbbbbb', true),
    anchorMs: 10_000,
    startedBy: 'ben',
  });
  assert.deepEqual(partySignals(before, late), []);
  assert.deepEqual(
    partySignals(
      before,
      playback({ track: track('aaaaaaaaaaa'), startedBy: 'ben' }),
    ),
    [],
  );
  assert.deepEqual(
    partySignals(before, playback({ track: track('ccccccccccc') })),
    [],
  );
});

const mix = (id: number, anchor = `a${id}`): SavedMix => ({
  id,
  name: `${anchor} Mix`,
  artists: [anchor, 'Other'],
  members: [anchor, 'other'],
  seeds: [],
  covers: [],
});

test("a mix shown today stays today, even when Taste's groups move", () => {
  const morning = keepTodaysMixes(null, [mix(1), mix(2)], 100);
  // After more listening Taste no longer has mix 1, and has a new one.
  const later = keepTodaysMixes(morning, [mix(2), mix(3)], 100);
  assert.deepEqual(
    later.mixes.map((m) => m.id),
    [1, 2, 3],
  );
  assert.equal(findMix(later, 1)?.name, 'a1 Mix');
});

test('mixes stay at six', () => {
  const full = keepTodaysMixes(
    null,
    [1, 2, 3, 4, 5, 6].map((i) => mix(i)),
    7,
  );
  const later = keepTodaysMixes(full, [mix(9)], 7);
  assert.equal(later.mixes.length, MAX_MIXES);
  assert.equal(findMix(later, 9), null);
});

test("a new day starts from Taste's mixes and keeps yesterday's to open", () => {
  const today = keepTodaysMixes(null, [mix(1)], 10);
  const tomorrow = keepTodaysMixes(today, [mix(2)], 11);
  assert.deepEqual(
    tomorrow.mixes.map((m) => m.id),
    [2],
  );
  assert.equal(findMix(tomorrow, 1)?.id, 1);
  const later = keepTodaysMixes(tomorrow, [mix(2)], 13);
  assert.equal(findMix(later, 1), null);
});

test("Not for me on an artist removes that artist's mix", () => {
  const saved = keepTodaysMixes(null, [mix(1, 'ana'), mix(2, 'ben')], 5);
  const after = dropMixesOf(saved, 'ana')!;
  assert.deepEqual(
    after.mixes.map((m) => m.id),
    [2],
  );
});

test('saved mixes are read as untrusted', () => {
  const good = keepTodaysMixes(null, [mix(1)], 5);
  assert.deepEqual(readSavedMixes(JSON.parse(JSON.stringify(good))), good);
  assert.equal(readSavedMixes(null), null);
  assert.equal(readSavedMixes({ day: 1, mixes: 'x', previous: [] }), null);
  assert.equal(
    readSavedMixes({
      day: 1,
      mixes: [{ ...mix(1), members: [] }],
      previous: [],
    }),
    null,
  );
  assert.equal(
    readSavedMixes({ day: 1, mixes: [{ ...mix(1), id: -1 }], previous: [] }),
    null,
  );
  assert.equal(
    readSavedMixes({
      day: 1,
      mixes: [{ ...mix(1), seeds: [{ key: 1 }] }],
      previous: [],
    }),
    null,
  );
});
