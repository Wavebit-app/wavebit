import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import test from 'node:test';
import type { YtResolvedStream } from '../../../shared/schemas/youtube';
import type { Playable } from './player';

// Vite resolves the renderer's extensionless imports in the app.
const imports = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith('.') && !/\.[a-z]+$/i.test(specifier))
      return nextResolve(`${specifier}.ts`, context);
    return nextResolve(specifier, context);
  },
});

const audioDecks: TestAudio[] = [];

class TestAudio extends EventTarget {
  constructor() {
    super();
    audioDecks.push(this);
  }
  src = '';
  currentSrc = '';
  duration = 180;
  readyState = 0;
  paused = true;
  seeking = false;
  currentTime = 0;
  volume = 1;
  error = null;
  play = test.mock.fn(async () => {
    this.paused = false;
  });
  pause() {
    this.paused = true;
  }
  load() {
    this.currentSrc = this.src;
    this.readyState = 0;
    this.currentTime = 0;
  }
  removeAttribute() {
    this.src = '';
  }
  metadata() {
    this.readyState = 1;
    this.dispatchEvent(new Event('loadedmetadata'));
  }
}

class TestAudioNode {
  gain = { value: 1, setTargetAtTime() {}, cancelScheduledValues() {} };
  frequency = { value: 0 };
  Q = { value: 0 };
  connect<T>(to: T): T {
    return to;
  }
}

class TestAudioContext {
  destination = new TestAudioNode();
  currentTime = 0;
  createGain() {
    return new TestAudioNode();
  }
  createBiquadFilter = this.createGain;
  createChannelSplitter = this.createGain;
  createChannelMerger = this.createGain;
  createMediaElementSource = this.createGain;
  createAnalyser = this.createGain;
  async resume() {}
}

const requests = new Map<string, (stream: YtResolvedStream) => void>();
const releaseStream = test.mock.fn(
  async (_requestId: string | null, _leaseId: string | null) => {},
);
const wavebit = {
  on() {},
  connection: { state: async () => ({ state: 'online' }) },
  youtube: {
    resolveStream: ({ videoId }: { videoId: string }) =>
      new Promise<YtResolvedStream>((resolve) =>
        requests.set(videoId, resolve),
      ),
    releaseStream,
  },
};

// These browser globals live only in this test file's worker.
Object.defineProperties(globalThis, {
  window: { value: Object.assign(new EventTarget(), { wavebit }) },
  Audio: { value: TestAudio },
  AudioContext: { value: TestAudioContext },
  navigator: { value: { onLine: true } },
  localStorage: { value: { getItem: () => 'off', setItem() {} } },
});
const setIntervalReal = setInterval;
test.mock.method(
  globalThis,
  'setInterval',
  (...args: Parameters<typeof setIntervalReal>) =>
    setIntervalReal(...args).unref(),
);

const { directAudioElement, partyPlayer, player } = await import('./player.ts');
imports.deregister();

function video(id: string): Playable {
  return {
    id,
    title: id,
    artist: '',
    album: '',
    albumKey: null,
    artwork: null,
    durationMs: 180_000,
    stream: { videoId: id, isVideo: true },
  };
}

async function resolveVideo(id: string) {
  requests.get(id)!({
    leaseId: id,
    audioUrl: `media://stream/${id}/audio`,
    videoUrl: `media://stream/${id}/video`,
    durationMs: 180_000,
    heights: [360],
    height: 360,
    width: 640,
    mimeType: 'video/mp4',
  });
  await Promise.resolve();
}

test('startup applies the latest seek to the selected source and respects pause', async () => {
  player.playList([video('first')]);
  player.seek(36.25);
  assert.equal(player.getState().position, 36.25);
  assert.equal(partyPlayer.positionMs(), 36_250);
  player.toggle();
  assert.equal(partyPlayer.wantsPlaying(), false);
  await resolveVideo('first');
  const audio = directAudioElement() as unknown as TestAudio;
  assert.equal(audio.play.mock.callCount(), 0);
  player.seek(51.25);
  audio.metadata();
  assert.equal(audio.currentTime, 51.25);
  assert.equal(player.getState().position, 51.25);
  assert.equal(player.getState().loading, false);
  assert.equal(audio.paused, true);
});

test('a superseded stream cannot replace the new song or its requested position', async () => {
  player.playList([video('second'), video('third')]);
  player.seek(94);
  player.next();
  assert.equal(player.getState().position, 0);
  player.seek(8.5);
  await resolveVideo('second');
  assert.equal(directAudioElement(), null);
  assert.equal(releaseStream.mock.calls.at(-1)?.arguments[1], 'second');
  assert.equal(player.getState().position, 8.5);
  await resolveVideo('third');
  const audio = directAudioElement() as unknown as TestAudio;
  audio.metadata();
  assert.equal(audio.src, 'media://stream/third/audio');
  assert.equal(audio.currentTime, 8.5);
  assert.equal(audio.paused, false);
});

test('a local track shares paused seek and Previous restart positions', () => {
  const local = { ...video('local'), stream: null };
  partyPlayer.load([local], 0, 16.25, false, null);
  const audio = audioDecks.find((deck) => deck.src === 'media://track/local')!;
  player.seek(49.75);
  assert.equal(audio.currentTime, 0);
  assert.equal(player.getState().position, 49.75);
  audio.metadata();
  assert.equal(audio.currentTime, 49.75);
  assert.equal(audio.paused, true);
  player.previous();
  assert.equal(audio.currentTime, 0);
  assert.equal(player.getState().position, 0);
  assert.equal(audio.paused, true);
});
