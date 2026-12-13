import { isRequestedVideo } from './youtubeEmbedRules.ts';

/**
 * YouTube's official embedded player fallback, controlled through postMessage.
 * The stage keeps the same iframe in place across videos.
 */
const ORIGIN = 'https://www.youtube-nocookie.com';

/** YouTube's player states. */
const ENDED = 0;
const PLAYING = 1;
const PAUSED = 2;
const BUFFERING = 3;
const CUED = 5;

export interface EmbedEvents {
  /** A load, cue, or seek command reached the iframe's message channel. */
  commandsSent?(): void;
  /** `buffering`: it means to play, but has no sound yet. */
  playing(playing: boolean, buffering: boolean): void;
  /** Cued players can report a time before applying the requested start. */
  time(position: number, duration: number, cued?: boolean): void;
  ended(): void;
  /** The channel behind the playing video, as YouTube's player reports it. */
  author(videoId: string, name: string): void;
  /** 2 bad id, 5 player error, 100 removed, 101/150 embedding not allowed, 153 config. */
  error(code: number): void;
}

interface Selection {
  videoId: string;
  start: number;
  autoplay: boolean;
}

interface Frame {
  element: HTMLIFrameElement;
  /** The request whose video is in the iframe URL. */
  bootstrap: Selection;
  ready: boolean;
  reportedVideoId: string | null;
  playerState?: number;
  restoreSpeed?: boolean;
  handshake?: ReturnType<typeof setInterval>;
}

interface PlayerInfo {
  currentTime?: unknown;
  duration?: unknown;
  playerState?: unknown;
  videoData?: { video_id?: unknown; author?: unknown };
}

let host: HTMLElement | null = null;
let frame: Frame | null = null;
let selection: Selection | null = null;
let volume: number | undefined;
let speed: number | undefined;
let events: EmbedEvents | null = null;

function post(target: Frame, func: string, args: unknown[] = []): boolean {
  const receiver = target.element.contentWindow;
  if (!receiver) return false;
  receiver.postMessage(
    JSON.stringify({ event: 'command', func, args }),
    ORIGIN,
  );
  return true;
}

function stopListening(target: Frame): void {
  clearInterval(target.handshake);
  target.handshake = undefined;
}

/** Asks the player to start reporting until it answers. */
function listen(target: Frame): void {
  if (frame !== target || target.ready) return;
  stopListening(target);
  let tries = 0;
  target.handshake = setInterval(() => {
    const receiver = target.element.contentWindow;
    if (frame !== target || target.ready || !receiver || ++tries > 60) {
      stopListening(target);
      return;
    }
    receiver.postMessage(
      JSON.stringify({ event: 'listening', id: 1, channel: 'widget' }),
      ORIGIN,
    );
  }, 250);
}

function create(stage: HTMLElement, requested: Selection): void {
  if (frame) stopListening(frame);
  // Wait for the command channel before playing. The request can change while
  // the iframe loads, and player commands support fractional start seconds.
  const params = new URLSearchParams({
    enablejsapi: '1',
    autoplay: '0',
    controls: '0',
    disablekb: '1',
    fs: '0',
    iv_load_policy: '3',
    cc_load_policy: '0',
    playsinline: '1',
    rel: '0',
    origin: location.origin,
  });
  const element = document.createElement('iframe');
  element.title = 'YouTube video player';
  element.src = `${ORIGIN}/embed/${requested.videoId}?${params}`;
  element.allow = 'autoplay; encrypted-media; picture-in-picture';
  element.referrerPolicy = 'strict-origin-when-cross-origin';
  element.setAttribute(
    'sandbox',
    'allow-scripts allow-same-origin allow-presentation allow-popups',
  );
  element.className = 'size-full border-0';
  const target: Frame = {
    element,
    bootstrap: requested,
    ready: false,
    reportedVideoId: null,
  };
  frame = target;
  element.addEventListener('load', () => listen(target));
  stage.replaceChildren(element);
}

function requestVideo(target: Frame, requested: Selection): void {
  target.playerState = undefined;
  if (
    !post(target, requested.autoplay ? 'loadVideoById' : 'cueVideoById', [
      { videoId: requested.videoId, startSeconds: requested.start },
    ])
  )
    return;
  // YouTube resets the playback rate when a different video is requested.
  // Reapply it once the video confirms it is cued or playing, too.
  target.restoreSpeed = true;
  if (speed !== undefined) post(target, 'setPlaybackRate', [speed]);
  events?.commandsSent?.();
}

function seekVideo(target: Frame, requested: Selection): void {
  // Seeking a cued player can start playback. Cue at the new position until
  // YouTube has confirmed it is paused in the current video.
  if (!requested.autoplay && target.playerState !== PAUSED) {
    requestVideo(target, requested);
  } else if (post(target, 'seekTo', [requested.start, true])) {
    events?.commandsSent?.();
  }
}

function setPlayIntent(
  autoplay: boolean,
  command: 'playVideo' | 'pauseVideo' | 'stopVideo',
): void {
  if (selection) selection.autoplay = autoplay;
  if (frame?.ready) {
    frame.playerState = undefined;
    post(frame, command);
  }
}

function recordIdentity(target: Frame, info: PlayerInfo): void {
  const id = info.videoData?.video_id;
  if (typeof id === 'string' && id && id !== target.reportedVideoId) {
    target.reportedVideoId = id;
    target.playerState = undefined;
  }
}

function reportState(
  target: Frame,
  state: unknown,
  requested: Selection,
): void {
  if (typeof state !== 'number') return;
  target.playerState = state;
  if (target.restoreSpeed && (state === PLAYING || state === CUED)) {
    target.restoreSpeed = false;
    if (speed !== undefined) post(target, 'setPlaybackRate', [speed]);
  }
  if (state === ENDED) {
    if (requested.autoplay) events?.ended();
  } else if (state === PLAYING || state === BUFFERING) {
    if (requested.autoplay) events?.playing(true, state === BUFFERING);
  } else if (state === PAUSED || (state === CUED && !requested.autoplay)) {
    events?.playing(false, false);
  }
}

window.addEventListener('message', (e: MessageEvent) => {
  const target = frame;
  if (
    e.origin !== ORIGIN ||
    !target?.element.contentWindow ||
    e.source !== target.element.contentWindow
  )
    return;
  let data: { event?: string; info?: unknown };
  try {
    data = typeof e.data === 'string' ? JSON.parse(e.data) : e.data;
  } catch {
    return;
  }
  if (!data || typeof data !== 'object') return;
  const info =
    (data.event === 'infoDelivery' || data.event === 'initialDelivery') &&
    data.info &&
    typeof data.info === 'object'
      ? (data.info as PlayerInfo)
      : null;
  const requested = selection;
  if (!target.ready && (data.event === 'onReady' || info)) {
    target.ready = true;
    stopListening(target);
    for (const name of ['onStateChange', 'onError'])
      post(target, 'addEventListener', [name]);
    if (volume !== undefined) post(target, 'setVolume', [volume]);
    if (requested) {
      // This snapshot predates the load command. It can identify the bootstrap
      // video, but its time and state do not describe the requested playback.
      if (info && requested === target.bootstrap) recordIdentity(target, info);
      requestVideo(target, requested);
    }
    return;
  }
  if (!requested) return;
  if (data.event === 'onError' && typeof data.info === 'number') {
    // An unavailable bootstrap video can fail before the iframe names it.
    const unreportedBootstrap =
      requested === target.bootstrap && target.reportedVideoId === null;
    if (
      unreportedBootstrap ||
      isRequestedVideo(target.reportedVideoId, requested.videoId)
    )
      events?.error(data.info);
    return;
  }
  if (!target.ready) return;
  if (data.event === 'initialDelivery') {
    if (info && requested === target.bootstrap) recordIdentity(target, info);
    return;
  }
  if (info) recordIdentity(target, info);
  if (!isRequestedVideo(target.reportedVideoId, requested.videoId)) return;
  if (data.event === 'onStateChange') {
    reportState(target, data.info, requested);
  } else if (info) {
    const stillCurrent = () => frame === target && selection === requested;
    const { video_id: id, author } = info.videoData ?? {};
    if (id === requested.videoId && typeof author === 'string' && author)
      events?.author(id, author);
    if (stillCurrent() && typeof info.currentTime === 'number') {
      const state =
        typeof info.playerState === 'number'
          ? info.playerState
          : target.playerState;
      events?.time(
        info.currentTime,
        typeof info.duration === 'number' ? info.duration : 0,
        state === undefined ? undefined : state === CUED,
      );
    }
    if (stillCurrent()) reportState(target, info.playerState, requested);
  }
});

export const youtubeEmbed = {
  attach(element: HTMLElement | null): void {
    host = element;
    if (!element) return;
    if (frame && !element.contains(frame.element)) {
      stopListening(frame);
      frame.element.remove();
      frame = null;
    }
    if (!frame && selection) create(element, selection);
  },
  on(handlers: EmbedEvents): void {
    events = handlers;
  },
  current(): string | null {
    return selection?.videoId ?? null;
  },
  /** Drops this selection and its pending commands while another stream resolves. */
  invalidate(): void {
    selection = null;
    if (frame) frame.reportedVideoId = null;
  },
  /** An explicit reload also replaces a frame that never answered. */
  load(id: string, start = 0, autoplay = true, reload = false): void {
    if (selection?.videoId === id && !reload) {
      const wasPlaying = selection.autoplay;
      selection.start = start;
      if (frame?.ready && wasPlaying !== autoplay && !autoplay)
        setPlayIntent(false, 'pauseVideo');
      selection.autoplay = autoplay;
      if (frame?.ready) {
        seekVideo(frame, selection);
        if (autoplay) setPlayIntent(true, 'playVideo');
      }
      return;
    }
    selection = { videoId: id, start, autoplay };
    if (host && (!frame || (reload && !frame.ready))) {
      create(host, selection);
    } else if (frame) {
      frame.reportedVideoId = null;
      if (frame.ready) requestVideo(frame, selection);
    }
  },
  play(): void {
    if (selection) setPlayIntent(true, 'playVideo');
  },
  pause: () => setPlayIntent(false, 'pauseVideo'),
  seek(seconds: number): void {
    if (!selection) return;
    selection.start = seconds;
    if (frame?.ready) seekVideo(frame, selection);
  },
  /** 0–1, as the rest of the player counts it. */
  setVolume(value: number): void {
    volume = Math.round(value * 100);
    if (frame?.ready) post(frame, 'setVolume', [volume]);
  },
  setSpeed(value: number): void {
    speed = value;
    if (frame?.ready) post(frame, 'setPlaybackRate', [speed]);
  },
  stop: () => setPlayIntent(false, 'stopVideo'),
};
