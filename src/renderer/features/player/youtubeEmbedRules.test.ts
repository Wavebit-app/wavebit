import assert from 'node:assert/strict';
import test, { type TestContext } from 'node:test';
import type { EmbedEvents } from './youtubeEmbed.ts';
import { isRequestedVideo } from './youtubeEmbedRules.ts';

const ORIGIN = 'https://www.youtube-nocookie.com';

class TestFrame extends EventTarget {
  src = '';
  messages: { event: string; func?: string; args?: unknown[] }[] = [];
  contentWindow = {
    postMessage: (data: string, origin: string) => {
      assert.equal(origin, ORIGIN);
      this.messages.push(JSON.parse(data));
    },
  };
  setAttribute() {}
  remove() {}
  get commands() {
    return this.messages
      .filter(({ event }) => event === 'command')
      .map(({ func, args }) => [func, ...args!]);
  }
}

let fixtureId = 0;
async function setup(t: TestContext) {
  const window = new EventTarget();
  const globals = {
    window,
    location: { origin: 'app://wavebit' },
    document: { createElement: () => new TestFrame() },
  };
  for (const [key, value] of Object.entries(globals)) {
    const before = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => {
      if (before) Object.defineProperty(globalThis, key, before);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  const { youtubeEmbed }: typeof import('./youtubeEmbed.ts') = await import(
    `./youtubeEmbed.ts?fixture=${++fixtureId}`
  );
  const calls: unknown[][] = [];
  youtubeEmbed.on({
    playing: (...args) => calls.push(['playing', ...args]),
    time: (...args) => calls.push(['time', ...args]),
    ended: () => calls.push(['ended']),
    author: (...args) => calls.push(['author', ...args]),
    error: (code) => calls.push(['error', code]),
    commandsSent: () => calls.push(['commandsSent']),
  } satisfies EmbedEvents);
  const frames: TestFrame[] = [];
  const attach = () => {
    let child: TestFrame | undefined;
    const stage = {
      contains: (target: TestFrame) => target === child,
      replaceChildren: (target: TestFrame) => {
        child = target;
        frames.push(target);
      },
    };
    youtubeEmbed.attach(stage as unknown as HTMLElement);
    return stage;
  };
  const receive = (
    frame: TestFrame,
    event: string,
    info?: unknown,
    origin = ORIGIN,
  ) => {
    const message = Object.assign(new Event('message'), {
      data: JSON.stringify({ event, info }),
      origin,
      source: frame.contentWindow,
    });
    window.dispatchEvent(message);
  };
  const frameAt = (index = 0) => {
    const frame = frames[index];
    assert.ok(frame);
    return frame;
  };
  return { embed: youtubeEmbed, calls, frames, attach, receive, frameAt };
}

const listenCommands = [
  ['addEventListener', 'onStateChange'],
  ['addEventListener', 'onError'],
];

function videoCommand(func: string, videoId: string, startSeconds: number) {
  return [func, { videoId, startSeconds }];
}

test('iframe reports are accepted only for the requested video', () => {
  assert.equal(isRequestedVideo('new-video', 'new-video'), true);
  assert.equal(isRequestedVideo('old-video', 'new-video'), false);
  assert.equal(isRequestedVideo('old-video', null), false);
  assert.equal(isRequestedVideo(null, 'new-video'), false);
});

test('deferred attachment and readiness send the latest track, paused seek, and preferences once', async (t) => {
  const { embed, calls, frames, attach, receive, frameAt } = await setup(t);
  embed.setVolume(0.31);
  embed.setSpeed(1.25);
  embed.load('first', 9.125);
  embed.seek(11.5);
  assert.equal(embed.current(), 'first');
  assert.deepEqual(frames, []);

  const stage = attach();
  const frame = frameAt();
  assert.equal(new URL(frame.src).searchParams.get('autoplay'), '0');
  embed.attach(null);
  embed.attach(stage as unknown as HTMLElement);
  embed.load('latest', 23.5);
  embed.seek(36.75);
  embed.play();
  embed.seek(48.125);
  embed.pause();
  embed.setVolume(0.42);
  embed.setSpeed(1.5);
  assert.equal(embed.current(), 'latest');
  assert.equal(frames.length, 1);
  assert.deepEqual(frame.commands, []);
  assert.deepEqual(calls, []);

  receive(frame, 'initialDelivery', {
    videoData: { video_id: 'first', author: 'Old channel' },
    currentTime: 0,
    playerState: 0,
  });
  receive(frame, 'onReady');
  assert.deepEqual(frame.commands, [
    ...listenCommands,
    ['setVolume', 42],
    videoCommand('cueVideoById', 'latest', 48.125),
    ['setPlaybackRate', 1.5],
  ]);
  assert.deepEqual(calls, [['commandsSent']]);
});

test('refining the bootstrap request before ready keeps its fractional start and final play intent', async (t) => {
  const { embed, calls, attach, receive, frameAt } = await setup(t);
  attach();
  embed.load('track', 4.25, false);
  const frame = frameAt();
  embed.load('track', 8.625, false);
  embed.play();
  receive(frame, 'infoDelivery', {
    videoData: { video_id: 'track' },
    currentTime: 0,
    playerState: 5,
  });
  assert.deepEqual(frame.commands, [
    ...listenCommands,
    videoCommand('loadVideoById', 'track', 8.625),
  ]);
  assert.deepEqual(calls, [['commandsSent']]);
});

test('paused seeks use a cue until the iframe confirms a paused video', async (t) => {
  const { embed, calls, attach, receive, frameAt } = await setup(t);
  attach();
  embed.load('track', 4.25, false);
  const frame = frameAt();
  receive(frame, 'onReady');
  receive(frame, 'infoDelivery', {
    videoData: { video_id: 'track' },
    currentTime: 0,
    playerState: 5,
  });
  receive(frame, 'infoDelivery', { currentTime: 0 });
  embed.seek(11.125);
  embed.play();
  embed.pause();
  embed.seek(12.125);
  receive(frame, 'onStateChange', 2);
  receive(frame, 'infoDelivery', { currentTime: 12.125 });
  embed.seek(19.75);
  assert.deepEqual(frame.commands, [
    ...listenCommands,
    videoCommand('cueVideoById', 'track', 4.25),
    videoCommand('cueVideoById', 'track', 11.125),
    ['playVideo'],
    ['pauseVideo'],
    videoCommand('cueVideoById', 'track', 12.125),
    ['seekTo', 19.75, true],
  ]);
  assert.deepEqual(calls, [
    ['commandsSent'],
    ['time', 0, 0, true],
    ['playing', false, false],
    ['time', 0, 0, true],
    ['commandsSent'],
    ['commandsSent'],
    ['playing', false, false],
    ['time', 12.125, 0, false],
    ['commandsSent'],
  ]);
});

test('invalidation discards pending track commands while retaining preferences', async (t) => {
  const { embed, calls, frames, attach, receive, frameAt } = await setup(t);
  attach();
  embed.load('old');
  const frame = frameAt();
  embed.seek(17.25);
  embed.setVolume(0.17);
  embed.setSpeed(1.25);
  embed.invalidate();
  receive(frame, 'onError', 101);
  receive(frame, 'onReady');
  assert.equal(embed.current(), null);
  assert.deepEqual(calls, []);
  assert.deepEqual(frame.commands, [...listenCommands, ['setVolume', 17]]);
  embed.load('new', 3.125);
  assert.equal(frames.length, 1);
  assert.deepEqual(frame.commands.slice(-2), [
    videoCommand('loadVideoById', 'new', 3.125),
    ['setPlaybackRate', 1.25],
  ]);
  assert.deepEqual(calls, [['commandsSent']]);
});

test('late reports from a replaced frame cannot restart its handshake or change the selection', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const { embed, calls, attach, receive, frameAt } = await setup(t);
  attach();
  embed.load('old');
  const old = frameAt();
  old.dispatchEvent(new Event('load'));
  t.mock.timers.tick(250);
  assert.equal(old.messages.length, 1);

  embed.setVolume(0.6);
  embed.setSpeed(1.75);
  embed.load('new', 7.5, true, true);
  const next = frameAt(1);
  next.dispatchEvent(new Event('load'));
  old.dispatchEvent(new Event('load'));
  t.mock.timers.tick(250);
  assert.equal(old.messages.length, 1);
  assert.equal(next.messages.length, 1);
  receive(old, 'onReady');
  receive(old, 'onError', 100);
  receive(next, 'onReady', {}, 'https://other.example');
  assert.deepEqual(calls, []);
  assert.deepEqual(next.commands, []);

  receive(next, 'onReady');
  t.mock.timers.tick(250);
  assert.equal(
    next.messages.filter(({ event }) => event === 'listening').length,
    1,
  );
  assert.deepEqual(next.commands, [
    ...listenCommands,
    ['setVolume', 60],
    videoCommand('loadVideoById', 'new', 7.5),
    ['setPlaybackRate', 1.75],
  ]);
});

test('accepts identity-free errors only for the bootstrap and ignores state from mismatched videos', async (t) => {
  const { embed, calls, attach, receive, frameAt } = await setup(t);
  attach();
  embed.load('first');
  const frame = frameAt();
  receive(frame, 'onError', 101);
  receive(frame, 'onReady');
  receive(frame, 'onError', 150);
  receive(frame, 'initialDelivery', { videoData: { video_id: 'first' } });
  receive(frame, 'onError', 153);
  assert.deepEqual(calls, [
    ['error', 101],
    ['commandsSent'],
    ['error', 150],
    ['error', 153],
  ]);

  calls.length = 0;
  embed.load('new', 9.5);
  receive(frame, 'onError', 100);
  receive(frame, 'onStateChange', 0);
  receive(frame, 'infoDelivery', {
    videoData: { video_id: 'first', author: 'Old channel' },
    currentTime: 30,
    playerState: 1,
  });
  receive(frame, 'infoDelivery', { currentTime: 30, playerState: 0 });
  receive(frame, 'onError', 5);
  assert.deepEqual(calls, [['commandsSent']]);

  receive(frame, 'infoDelivery', {
    videoData: { video_id: 'new', author: 'New channel' },
    currentTime: 9.5,
    duration: 32,
    playerState: 1,
  });
  receive(frame, 'onError', 5);
  receive(frame, 'infoDelivery', { videoData: { video_id: 'first' } });
  receive(frame, 'onStateChange', 0);
  assert.deepEqual(calls, [
    ['commandsSent'],
    ['author', 'new', 'New channel'],
    ['time', 9.5, 32, false],
    ['playing', true, false],
    ['error', 5],
  ]);
});
