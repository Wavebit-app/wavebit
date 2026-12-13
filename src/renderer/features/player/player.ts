import { useSyncExternalStore } from 'react';
import type {
  Loudness,
  LocalTrack,
  HistoryEntry,
  PlayedSong,
} from '../../../shared/schemas/library';
import type {
  Crossfade,
  LoudnessLevel,
  PlaybackSpeed,
} from '../../../shared/schemas/settings';
import type { YtMatchQuery } from '../../../shared/schemas/youtube';
import type { YtResolvedStream } from '../../../shared/schemas/youtube';
import { forLyricsSearch, primaryArtist } from '../../../shared/lrc';
import { playOutcome, type LeaveReason } from '../../../shared/playOutcome';
import type {
  TasteName,
  TastePick,
  TasteReason,
  TasteSource,
} from '../../../shared/schemas/taste';
import { sameRecording, songTitleOfVideo } from '../../../shared/lyricsParse';
import { checkNow, isDown, markDown, onBack } from '../../lib/connection';
import { artUrl, trackUrl } from '../../lib/format';
import { gainFor } from './gain';
import { FLAT_BANDS, isSilent, soundTargets } from './audioEffects';
import { newListen, REPORT_MS, tick } from './listenSampler';
import { embedReachedEnd, PlaybackSeek, seekPosition } from './playbackSeek';
import { autoplaySeed, dropFrom, smartOrder, startAdded } from './queueRules';
import {
  notePoint,
  parsePoints,
  RESUME_AFTER_S,
  type ResumePoints,
} from './resumeRules';
import { buildSound, setSound, type Sound } from './soundGraph';
import { youtubeEmbed } from './youtubeEmbed';

/**
 * Anything the player can play: a local file (reached from Library, or a
 * Spotify or YouTube row that matched one), or a stream played by YouTube's
 * embedded player (`stream`).
 */
export interface Playable {
  id: string;
  title: string;
  artist: string;
  album: string;
  albumKey: string | null;
  artwork: string | null;
  durationMs: number;
  /** Set when the song came from a Spotify playlist, for its Canvas. */
  spotifyUri?: string | null;
  /**
   * Played by YouTube's embedded player: the video, or (for a Spotify song
   * with no file) what to find it by on YouTube Music, as BitChord does.
   */
  stream?: {
    videoId: string | null;
    match?: YtMatchQuery;
    /** A music video, rather than a catalogue song. */
    isVideo?: boolean;
  } | null;
  /** Put there by Taste (AutoPlay, smart shuffle, a mix): why, and for whom. */
  suggested?: {
    reason: TasteReason;
    about: string | null;
    /** In a party: the member it is mostly for. */
    forMember: string | null;
    /** Mixed into the list by smart shuffle, and taken out with it. */
    smart?: boolean;
  } | null;
  /** A library file's facts, for Show details. */
  local?: {
    trackNo?: number;
    discNo?: number;
    addedAt: number;
    plays: number;
  };
}

const isStream = (t: Playable | null | undefined) => !!t?.stream;
/** Only files have play counts and loudness in Rust. */
export const isFile = (id: string) => /^[0-9a-f]{16}$/.test(id);

export type Repeat = 'off' | 'all' | 'one';

export interface PlayerState {
  queue: Playable[];
  /** Songs added with Play next, played before the rest of the queue. */
  upNext: Playable[];
  index: number;
  source: string;
  playing: boolean;
  position: number;
  /** Changes with every explicit seek, even at the same position. */
  seekRevision: number;
  /** Changes when the player loads a queue entry. */
  loadRevision: number;
  duration: number;
  volume: number;
  shuffle: boolean;
  /** Smart shuffle: suggestions mixed into the shuffled list. */
  smartShuffle: boolean;
  repeat: Repeat;
  error: boolean;
  /** Asked to play, with no sound yet: starting, or waiting for more of the song. */
  loading: boolean;
  /** Paused for want of a connection; it carries on when the connection is back. */
  offline: boolean;
  /** A stream playing from its offline copy, on a deck, instead of YouTube's player. */
  fromCopy: boolean;
  /** True while two songs overlap in a crossfade. */
  blending: boolean;
  /** BitChord's AutoPlay: YouTube Music's radio when the queue runs low. */
  autoplay: boolean;
  /** Where AutoPlay's songs start in `queue`, or null when it hasn't added any. */
  autoplayStart: number | null;
  sleep: SleepChoice;
  /** When a timed sleep pauses the music, or null. */
  sleepAt: number | null;
}

/** What the sleep timer is set to: minutes, the end of this song, or nothing. */
export type SleepChoice = 'off' | '15' | '30' | '45' | '60' | 'song';

const AUTOPLAY_KEY = 'wavebit.autoplay';
function storedAutoplay(): boolean {
  try {
    return localStorage.getItem(AUTOPLAY_KEY) !== 'off';
  } catch {
    return true;
  }
}

const QUEUE_KEY = 'wavebit.queue';
const RESUME_KEY = 'wavebit.resume';

export function fromLocal(track: LocalTrack): Playable {
  return {
    id: track.id,
    title: track.title,
    artist: track.artist,
    album: track.album,
    albumKey: track.album ? track.albumKey : null,
    artwork: track.hasArt ? artUrl(track.albumKey) : null,
    durationMs: track.durationMs,
    local: {
      trackNo: track.trackNo,
      discNo: track.discNo,
      addedAt: track.addedAt,
      plays: track.plays,
    },
  };
}

/** A song from wavebit's own listening history, ready to play again. */
export function fromHistory(entry: HistoryEntry): Playable {
  return {
    id: entry.id,
    title: entry.title,
    artist: entry.artist,
    album: entry.album,
    albumKey: entry.albumKey,
    artwork: entry.artwork,
    durationMs: entry.durationMs,
    spotifyUri: entry.spotifyUri,
    stream:
      entry.videoId || entry.match
        ? { videoId: entry.videoId, match: entry.match ?? undefined }
        : null,
  };
}

let state: PlayerState = {
  queue: [],
  upNext: [],
  index: -1,
  source: '',
  playing: false,
  position: 0,
  seekRevision: 0,
  loadRevision: 0,
  duration: 0,
  volume: 0.8,
  shuffle: false,
  smartShuffle: false,
  repeat: 'off',
  error: false,
  loading: false,
  offline: false,
  fromCopy: false,
  blending: false,
  autoplay: storedAutoplay(),
  autoplayStart: null,
  sleep: 'off',
  sleepAt: null,
};
const listeners = new Set<() => void>();
let remember = true;
/** Where unfinished songs stopped, so choosing one again carries on from there. */
let points: ResumePoints = new Map();
/** The song that is sounding. A hand-queued one isn't `queue[index]`. */
let loadedId: string | null = null;
let order: number[] = [];
export interface PlaybackOptions {
  crossfade: Crossfade;
  normalize: boolean;
  level: LoudnessLevel;
  speed: PlaybackSpeed;
  skipSilence: boolean;
  spatial: boolean;
  equalizer: boolean;
  bands: readonly number[];
  balance: number;
  dontRepeat: boolean;
  musicOnly: boolean;
  /** Taste is learning (Settings › Playback › Learn from what I play). */
  learning: boolean;
  /** The shuffle button may go on to smart shuffle. */
  smartShuffle: boolean;
}

let options: PlaybackOptions = {
  crossfade: 0,
  normalize: true,
  level: 'normal',
  speed: 1,
  skipSilence: false,
  spatial: false,
  equalizer: false,
  bands: FLAT_BANDS,
  balance: 0,
  dontRepeat: false,
  musicOnly: false,
  learning: true,
  smartShuffle: true,
};

function set(patch: Partial<PlayerState>): void {
  state = { ...state, ...patch };
  for (const l of listeners) l();
}

/**
 * Listen together's way in (features/party/partySync.ts). The player tells it
 * what the listener did; what the party does comes back through `partyPlayer`,
 * which reports nothing, so the two can't echo each other.
 */
export interface PartyDoors {
  inParty(): boolean;
  /** The listener did something, or the queue moved on by itself. */
  intent(): void;
  /** True when a Play was held back for the party's scheduled start. */
  deferPlay(): boolean;
  /**
   * True when Play or Pause was this listener's alone: in a party they may
   * not control, or coming back from a pause of their own.
   */
  aloneToggle(wantPlay: boolean): boolean;
  /** Pauses this device only (the sleep timer); the party carries on. */
  pauseAlone(): void;
  /** True when the party took the listener's action instead of the player (refused, or queued). */
  intercept(name: string, args: readonly unknown[]): boolean;
  /** Whether this device is the one that adds AutoPlay's songs. */
  maySupply(): boolean;
}
let doors: PartyDoors | null = null;
export function setPartyDoors(next: PartyDoors | null): void {
  doors = next;
}
/** In a party everyone plays at normal speed, or nobody stays in time. */
const rate = () => (doors?.inParty() ? 1 : options.speed);

// --- Two decks -----------------------------------------------------------------
//
// BitChord's crossfade, ported: two players, the incoming song loaded on the
// idle one at volume 0 and started; the faders then move equal-power while a
// trim of 1/sqrt(in + out) keeps the overlap from summing past full scale.
// Each deck carries its own song's loudness gain, so both sides of a blend
// are levelled for the song they are actually playing.

interface Deck {
  el: HTMLAudioElement;
  fade: GainNode | null;
  level: GainNode | null;
  analyser: AnalyserNode | null;
  trackId: string | null;
}

function makeDeck(): Deck {
  const el = new Audio();
  el.preload = 'auto';
  // Web Audio reads a media element only if it is CORS-clean; media:// answers with ACAO.
  el.crossOrigin = 'anonymous';
  return { el, fade: null, level: null, analyser: null, trackId: null };
}

const decks: [Deck, Deck] = [makeDeck(), makeDeck()];
let active = 0;
const A = () => decks[active]!;
const B = () => decks[1 - active]!;

let ctx: AudioContext | null = null;
let master: GainNode | null = null;
let sound: Sound | null = null;

/** Sets the equaliser and stereo stages; off, they pass the sound untouched. */
function applySound(): void {
  if (ctx && sound) setSound(sound, soundTargets(options), ctx.currentTime);
}

/** Built on the first play (a user gesture), so the AudioContext may start. */
function graph(): void {
  if (ctx) {
    void ctx.resume();
    return;
  }
  ctx = new AudioContext();
  master = ctx.createGain();
  master.gain.value = state.volume;
  master.connect(ctx.destination);
  sound = buildSound(ctx, master);
  for (const deck of decks) {
    const source = ctx.createMediaElementSource(deck.el);
    deck.level = ctx.createGain();
    deck.fade = ctx.createGain();
    deck.analyser = ctx.createAnalyser();
    source.connect(deck.level).connect(deck.fade).connect(sound.preamp);
    deck.level.connect(deck.analyser);
  }
  applySound();
  setInterval(watchSilence, SILENCE_POLL_MS);
}

// --- Skip silence ----------------------------------------------------------------

const SILENCE_POLL_MS = 100;
/** A gap has to last this long before it is skipped. */
const SILENCE_HOLD_MS = 1_000;
/** Fast enough to trim a gap, slow enough to catch the sound coming back. */
const SILENCE_SPEED = 4;
const silenceBlock = new Float32Array(2048);
let silentFor = 0;
let skippingSilence = false;

function endSilenceSkip(): void {
  silentFor = 0;
  if (!skippingSilence) return;
  skippingSilence = false;
  A().el.playbackRate = rate();
}

function watchSilence(): void {
  const analyser = A().analyser;
  if (
    !options.skipSilence ||
    doors?.inParty() ||
    !analyser ||
    streaming ||
    !state.playing ||
    state.blending
  ) {
    endSilenceSkip();
    return;
  }
  analyser.getFloatTimeDomainData(silenceBlock);
  if (!isSilent(silenceBlock)) {
    endSilenceSkip();
    return;
  }
  silentFor += SILENCE_POLL_MS;
  if (silentFor >= SILENCE_HOLD_MS && !skippingSilence) {
    skippingSilence = true;
    A().el.playbackRate = SILENCE_SPEED;
  }
}

/** The chosen speed on both decks and YouTube's player. */
function applySpeed(): void {
  for (const deck of decks) {
    deck.el.defaultPlaybackRate = rate();
    if (deck !== A() || !skippingSilence) deck.el.playbackRate = rate();
  }
  if (streaming && embedStream) youtubeEmbed.setSpeed(rate());
}

// --- Sleep timer -----------------------------------------------------------------

let sleepTimer: ReturnType<typeof setTimeout> | undefined;

function pauseAll(): void {
  wantsPlay = false;
  streamTicks = 0;
  if (streaming && embedStream) youtubeEmbed.pause();
  else {
    settleBlend();
    if (deckSource) deckSource.playAttempt++;
    A().el.pause();
  }
  set({ playing: false, loading: false });
  reportListening();
  persist();
}

/** The sleep timer's pause: in a party it is this device's alone. */
function sleepPause(): void {
  if (doors?.inParty()) doors.pauseAlone();
  else pauseAll();
}

/** True if the timer was waiting for this song to end; the music stops here. */
function sleepAtSongEnd(): boolean {
  if (state.sleep !== 'song') return false;
  set({ sleep: 'off', sleepAt: null });
  sleepPause();
  return true;
}

const CURVE_POINTS = 64;
const FADE_OUT = new Float32Array(CURVE_POINTS);
const FADE_IN = new Float32Array(CURVE_POINTS);
for (let i = 0; i < CURVE_POINTS; i++) {
  const t = i / (CURVE_POINTS - 1);
  const out = Math.cos((t * Math.PI) / 2);
  const inc = Math.sin((t * Math.PI) / 2);
  const trim = 1 / Math.sqrt(out + inc);
  FADE_OUT[i] = out * trim;
  FADE_IN[i] = inc * trim;
}

// --- Loudness ------------------------------------------------------------------

const loudness = new Map<string, Promise<Loudness>>();

/** Asks Rust once per song; the answer is stored there, so later runs are instant. */
function loudnessOf(id: string): Promise<Loudness> {
  let known = loudness.get(id);
  if (!known) {
    known = window.wavebit.library.loudness(id).catch(() => ({}) as Loudness);
    loudness.set(id, known);
  }
  return known;
}

function applyLevel(deck: Deck, id: string): void {
  if (!options.normalize) {
    deck.level?.gain.setTargetAtTime(1, ctx?.currentTime ?? 0, 0.05);
    return;
  }
  void loudnessOf(id).then((l) => {
    // The deck may have moved on to another song while Rust was measuring.
    if (deck.trackId !== id || !deck.level || !ctx) return;
    deck.level.gain.setTargetAtTime(
      gainFor(l, options.level),
      ctx.currentTime,
      0.1,
    );
  });
}

// --- Queue -----------------------------------------------------------------------

function shuffled(length: number, first: number): number[] {
  const rest = [...Array(length).keys()].filter((i) => i !== first);
  for (let i = rest.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [rest[i], rest[j]] = [rest[j]!, rest[i]!];
  }
  return [first, ...rest];
}

let shuffleToken = 0;

/**
 * Taste's shuffle for the list: each artist spread out, songs heard in the
 * last day or two towards the end. The song playing stays first; the plain
 * shuffle stands until the answer comes, and if it never does.
 */
async function betterShuffle(): Promise<void> {
  const token = ++shuffleToken;
  const queue = state.queue;
  if (queue.length < 3) return;
  const ranked = await window.wavebit.taste
    .shuffle({
      songs: queue.map(nameOf),
      seed: Math.floor(Math.random() * 2 ** 31),
    })
    .catch(() => null);
  if (
    !ranked ||
    token !== shuffleToken ||
    state.queue !== queue ||
    !state.shuffle
  )
    return;
  const first = Math.max(0, state.index);
  order = [first, ...ranked.filter((i) => i !== first && i < queue.length)];
}

/** Smart shuffle: a suggestion after every three songs still to come. */
async function addSmart(): Promise<void> {
  const current = player.current();
  if (!current || !state.smartShuffle) return;
  const rest = order.slice(order.indexOf(state.index) + 1);
  const wanted = Math.min(10, Math.floor(rest.length / 3));
  if (wanted === 0) return;
  const picks = await fromTaste(current, wanted);
  if (!picks?.length || !state.smartShuffle || player.current() !== current)
    return;
  const smart = picks.map((t) => ({
    ...t,
    suggested: t.suggested && { ...t.suggested, smart: true },
  }));
  const start = state.queue.length;
  const added = smart.map((_, i) => start + i);
  const at = order.indexOf(state.index) + 1;
  order = [...order.slice(0, at), ...smartOrder(order.slice(at), added)];
  // Any not placed (a short list) go at the end.
  for (const i of added) if (!order.includes(i)) order.push(i);
  for (const t of smart) heardThisSession.add(keyOf(t));
  set({ queue: [...state.queue, ...smart] });
  persist();
}

function persist(): void {
  // The party's queue isn't yours to come back to.
  if (!remember || doors?.inParty()) return;
  try {
    localStorage.setItem(
      QUEUE_KEY,
      JSON.stringify({
        queue: state.queue,
        index: state.index,
        source: state.source,
        position: state.position,
      }),
    );
    localStorage.setItem(RESUME_KEY, JSON.stringify([...points]));
  } catch {
    // Storage full or blocked: the queue just won't survive a restart.
  }
}

/** Keeps the sounding song's place up to date as it plays. */
function notePlace(): void {
  if (loadedId) notePoint(points, loadedId, state.position, state.duration);
}

/** Where a song the listener chose starts: where it was left, else its beginning. */
function resumeAt(track: Playable): number {
  // Choosing the song that is playing starts it again.
  if (state.playing && track.id === loadedId) return 0;
  return points.get(track.id) ?? 0;
}

function updateMediaSession(track: Playable): void {
  if (!('mediaSession' in navigator)) return;
  navigator.mediaSession.metadata = new MediaMetadata({
    title: track.title,
    artist: track.artist,
    album: track.album,
    ...(track.artwork && {
      artwork: [{ src: track.artwork, sizes: '512x512' }],
    }),
  });
}

/** The next index in play order, or -1 at the end. */
function step(delta: 1 | -1): number {
  const { queue, index, shuffle, repeat } = state;
  if (queue.length === 0) return -1;
  if (!shuffle) {
    const next = index + delta;
    if (next >= 0 && next < queue.length) return next;
    return repeat === 'all' ? (next + queue.length) % queue.length : -1;
  }
  const at = order.indexOf(index) + delta;
  if (at >= 0 && at < order.length) return order[at]!;
  return repeat === 'all' ? order[(at + order.length) % order.length]! : -1;
}

/** What follows the current song: a Play next song first, then the queue. */
function following(): { track: Playable; index: number | null } | null {
  const queued = state.upNext[0];
  if (queued) return { track: queued, index: null };
  const next = step(1);
  return next < 0 ? null : { track: state.queue[next]!, index: next };
}

/** Starts the song after the current one warming up in Rust, so its gain is ready. */
function prefetchNext(): void {
  const next = following();
  if (options.normalize && next && isFile(next.track.id))
    void loudnessOf(next.track.id);
}

// --- AutoPlay -------------------------------------------------------------------

/** Seeds already asked, so one that adds nothing isn't asked again (BitChord). */
const askedSeeds = new Set<string>();
/** The last song that counted as played: what AutoPlay grows from. */
let lastKept: Playable | null = null;
const seedKeyOf = (track: Playable) =>
  track.stream?.videoId ?? `${track.title}|${track.artist}`;
/** Everything played or suggested since launch, for Don't repeat songs. */
const heardThisSession = new Set<string>();
let extending = false;

/** Songs left after the current one in play order (hand-queued ones aside). */
function remaining(): number {
  if (state.index < 0) return 0;
  return state.shuffle
    ? order.length - 1 - order.indexOf(state.index)
    : state.queue.length - 1 - state.index;
}

/** A suggestion as a song to play, carrying why it is there. */
export function fromPick(pick: TastePick, smart = false): Playable {
  return {
    ...fromHistory({ ...pick.song, playedAt: 0 }),
    suggested: {
      reason: pick.reason,
      about: pick.about,
      forMember: pick.forMember,
      smart,
    },
  };
}

const nameOf = (track: Playable): TasteName => ({
  title: track.title.slice(0, 500),
  artist: track.artist.slice(0, 500),
});

const keyOf = (track: Playable) => track.stream?.videoId ?? track.id;

/** Not already queued, nor heard this session when Don't repeat songs is on. */
function fresh(tracks: Playable[]): Playable[] {
  const known = new Set(state.queue.map(keyOf));
  return tracks.filter(
    (t) =>
      !known.has(keyOf(t)) &&
      !(options.dontRepeat && heardThisSession.has(keyOf(t))),
  );
}

/**
 * Taste's next songs after `seed`: ranked from YouTube Music's radio, the
 * library and what the listener keeps; in a party, picked for everyone.
 * Null when Taste isn't learning, for plain radio.
 */
async function fromTaste(
  seed: Playable,
  limit: number,
): Promise<Playable[] | null> {
  if (!options.learning) return null;
  const picks = await window.wavebit.taste
    .next({
      seed: playedSong(seed),
      exclude: [...state.queue, ...state.upNext].slice(-1_000).map(nameOf),
      offline: isDown(),
      limit,
    })
    .catch(() => null);
  return picks && fresh(picks.map((p) => fromPick(p)));
}

/** YouTube Music's radio for `seed`, as AutoPlay played it before Taste. */
async function fromRadio(seed: Playable): Promise<Playable[]> {
  let videoId = seed.stream?.videoId ?? null;
  if (!videoId)
    videoId =
      (
        await window.wavebit.youtube.match({
          title: seed.title,
          artists: seed.artist ? [seed.artist] : [],
          durationMs: Math.round(seed.durationMs),
        })
      )?.videoId ?? null;
  if (!videoId) return [];
  const songs = await window.wavebit.youtube.radio(videoId);
  return fresh(
    songs.map((s) => ({
      id: `youtube:${s.videoId}`,
      title: s.title,
      artist: s.artists,
      album: '',
      albumKey: null,
      artwork: s.imageUrl,
      durationMs: s.durationMs,
      stream: { videoId: s.videoId, isVideo: s.isVideo },
    })),
  );
}

/** Takes songs still to come out of the queue (indices into it). */
function dropUpcoming(drop: Set<number>): void {
  for (const i of drop) if (i <= state.index) drop.delete(i);
  if (drop.size === 0) return;
  const place = dropFrom(
    {
      queue: state.queue,
      index: state.index,
      order,
      autoplayStart: state.autoplayStart,
    },
    drop,
  );
  order = place.order;
  set({
    queue: place.queue,
    index: place.index,
    autoplayStart: place.autoplayStart,
  });
  persist();
}

/** Upcoming songs Taste put there (not your own), as queue indices. */
function upcomingSuggested(only?: (t: Playable) => boolean): number[] {
  return player
    .upcoming()
    .filter(({ track }) => !!track.suggested && (!only || only(track)))
    .map(({ index }) => index);
}

/**
 * Two of Taste's songs skipped in a row: the rest it queued go, and AutoPlay
 * starts again from the last song kept.
 */
function reseedAutoplay(): void {
  dropUpcoming(new Set(upcomingSuggested((t) => !t.suggested?.smart)));
  if (lastKept) askedSeeds.delete(seedKeyOf(lastKept));
  void extendQueue();
}

/** After a quick skip of a suggestion, that artist's other suggestions go. */
async function repairQueue(): Promise<void> {
  const indices = upcomingSuggested();
  if (indices.length === 0) return;
  const tracks = indices.map((i) => state.queue[i]!);
  const keep = await window.wavebit.taste
    .keep({ songs: tracks.map(nameOf) })
    .catch(() => null);
  if (!keep) return;
  // The queue may have moved while Taste was asked: match by song, not index.
  const gone = new Set(tracks.filter((_, n) => !keep[n]).map(keyOf));
  dropUpcoming(new Set(upcomingSuggested((t) => gone.has(keyOf(t)))));
}

/**
 * When fewer than three songs are left (repeat off, AutoPlay on), adds what
 * comes next, grown from the last song the listener kept (else the last song
 * queued): Taste's picks when it is learning, else YouTube Music's radio as
 * BitChord's store does. A Spotify song or a file is found on YouTube Music first.
 */
async function extendQueue(): Promise<void> {
  if (!state.autoplay || state.repeat !== 'off' || extending) return;
  // One device adds AutoPlay's songs for a whole party, or the same station goes out twice.
  if (doors && !doors.maySupply()) return;
  if (state.queue.length === 0 || remaining() >= 3) return;
  const last = autoplaySeed(lastKept, state.queue, seedKeyOf, askedSeeds);
  if (!last) return;
  const seedKey = seedKeyOf(last);
  askedSeeds.add(seedKey);
  extending = true;
  try {
    const suggested = await fromTaste(last, 10);
    const added =
      suggested && suggested.length > 0 ? suggested : await fromRadio(last);
    if (added.length === 0) return;
    for (const song of added)
      heardThisSession.add(song.stream?.videoId ?? song.id);
    const start = state.queue.length;
    const fresh = added.map((_, i) => start + i);
    // Shuffle mixes AutoPlay only within its own section.
    order = [...order, ...(state.shuffle ? shuffledIndices(fresh) : fresh)];
    set({
      queue: [...state.queue, ...added],
      autoplayStart: state.autoplayStart ?? start,
    });
    persist();
    doors?.intent();
  } catch {
    // No radio this time; the queue simply ends. The seed may be asked
    // again (offline now, back later), unlike one that added nothing.
    askedSeeds.delete(seedKey);
  } finally {
    extending = false;
  }
}

function shuffledIndices(list: number[]): number[] {
  const out = [...list];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [out[i], out[j]] = [out[j]!, out[i]!];
  }
  return out;
}

/** A Play next song that starts joins the list as the current song. */
function startAddedSong(track: Playable): void {
  const place = startAdded(
    {
      queue: state.queue,
      index: state.index,
      order,
      autoplayStart: state.autoplayStart,
    },
    track,
  );
  order = place.order;
  set({
    queue: place.queue,
    index: place.index,
    autoplayStart: place.autoplayStart,
  });
}

function becomeCurrent(track: Playable, index: number | null): void {
  // The song before it crossfaded out: it was heard to its end.
  leaving = 'ended';
  closeListen();
  if (index === null) {
    set({ upNext: state.upNext.slice(1) });
    startAddedSong(track);
  } else set({ index });
  set({
    duration: track.durationMs / 1000,
    position: A().el.currentTime,
    playing: true,
    error: false,
    loadRevision: state.loadRevision + 1,
  });
  updateMediaSession(track);
  if (isFile(track.id))
    void window.wavebit.library.recordPlay(track.id).catch(() => {});
  persist();
  prefetchNext();
  void extendQueue();
}

// --- Crossfade -------------------------------------------------------------------

let fadeTimer: ReturnType<typeof setTimeout> | undefined;
let cancelBlendStart: (() => void) | undefined;
let lastSaved = 0;

function stopDeck(deck: Deck): void {
  deck.el.pause();
  deck.el.removeAttribute('src');
  deck.el.load();
  deck.trackId = null;
  if (deck.fade && ctx) {
    deck.fade.gain.cancelScheduledValues(ctx.currentTime);
    deck.fade.gain.value = 1;
  }
}

/** Ends a blend at once: the incoming song stays at full level, the outgoing one stops. */
function settleBlend(): void {
  if (!state.blending) return;
  clearTimeout(fadeTimer);
  cancelBlendStart?.();
  cancelBlendStart = undefined;
  stopDeck(B());
  if (A().fade && ctx) {
    A().fade!.gain.cancelScheduledValues(ctx.currentTime);
    A().fade!.gain.value = 1;
  }
  set({ blending: false });
}

function beginBlend(): void {
  const next = following();
  // Crossfade is for library files on both decks.
  if (!next || !ctx || streaming || onCopy || isStream(next.track)) return;
  const outgoing = A();
  const incoming = B();
  set({ blending: true });
  incoming.trackId = next.track.id;
  incoming.el.src = trackUrl(next.track.id);
  incoming.el.currentTime = 0;
  incoming.fade!.gain.cancelScheduledValues(ctx.currentTime);
  incoming.fade!.gain.value = 0;
  applyLevel(incoming, next.track.id);

  // The switch happens the moment the incoming audio flows (BitChord's web player).
  const start = () => {
    if (!ctx || cancelBlendStart !== cancel || incoming.el.paused) return;
    cancelBlendStart = undefined;
    const remaining = (outgoing.el.duration || 0) - outgoing.el.currentTime;
    const length = Math.max(
      0.5,
      Math.min(options.crossfade, remaining / rate()),
    );
    const now = ctx.currentTime;
    outgoing.fade!.gain.cancelScheduledValues(now);
    outgoing.fade!.gain.setValueCurveAtTime(FADE_OUT, now, length);
    incoming.fade!.gain.setValueCurveAtTime(FADE_IN, now, length);
    active = 1 - active;
    claimDeck(incoming);
    // The outgoing song was heard to its end, though its last seconds overlap.
    if (loadedId) points.delete(loadedId);
    loadedId = next.track.id;
    becomeCurrent(next.track, next.index);
    fadeTimer = setTimeout(
      () => {
        stopDeck(outgoing);
        if (incoming.fade && ctx) {
          incoming.fade.gain.cancelScheduledValues(ctx.currentTime);
          incoming.fade.gain.value = 1;
        }
        set({ blending: false });
      },
      length * 1000 + 50,
    );
  };
  const cancel = () => incoming.el.removeEventListener('playing', start);
  cancelBlendStart = cancel;
  incoming.el.addEventListener('playing', start, { once: true });
  // If the next song can't start, the current one plays to its end and moves on normally.
  void incoming.el.play().catch(() => {
    if (cancelBlendStart === cancel) settleBlend();
  });
}

// --- Loading ---------------------------------------------------------------------

// --- Streams: direct audio/video with the official embed as fallback ------------

/** True while the current row is a YouTube stream rather than a local file. */
let streaming = false;
/** True when the official fallback iframe, rather than a deck, owns audio. */
let embedStream = false;
let directLeaseId: string | null = null;
let directRequestId: string | null = null;
export interface DirectVideoState {
  active: boolean;
  videoId: string | null;
  leaseId: string | null;
  url: string | null;
  heights: number[];
  height: number | null;
  selectedHeight: number | null;
  width: number;
}
const EMPTY_DIRECT_VIDEO: DirectVideoState = {
  active: false,
  videoId: null,
  leaseId: null,
  url: null,
  heights: [],
  height: null,
  selectedHeight: null,
  width: 0,
};
function autoVideoHeight(): number {
  const connection = (
    navigator as Navigator & {
      connection?: { saveData?: boolean; type?: string };
    }
  ).connection;
  return connection?.saveData || connection?.type === 'cellular' ? 480 : 1080;
}
let directVideo = EMPTY_DIRECT_VIDEO;
/**
 * Videos whose direct stream failed this session: Play goes straight to
 * YouTube's player for them instead of failing the same way again.
 */
const directFailed = new Set<string>();
/**
 * A video YouTube's player refused (embedding turned off, or a player
 * error): its next load tries the direct stream, once, before it is skipped.
 */
let directFirst: string | null = null;
let selectedVideoHeight: number | null = null;
const directListeners = new Set<() => void>();
function setDirectVideo(next: DirectVideoState): void {
  directVideo = next;
  for (const listener of directListeners) listener();
}
export function useDirectVideo(): DirectVideoState {
  return useSyncExternalStore(
    (listener) => (
      directListeners.add(listener), () => directListeners.delete(listener)
    ),
    () => directVideo,
  );
}
export function directAudioElement(): HTMLAudioElement | null {
  return streaming && !embedStream && deckSource ? deckSource.deck.el : null;
}

function releaseDirectStream(): void {
  const requestId = directRequestId;
  const leaseId = directLeaseId;
  directRequestId = null;
  directLeaseId = null;
  if (requestId || leaseId)
    void window.wavebit.youtube
      .releaseStream(requestId, leaseId)
      .catch(() => {});
  setDirectVideo(EMPTY_DIRECT_VIDEO);
}
/** Bumped whenever playback changes source, including same-song recovery. */
let streamToken = 0;
let resolvingStream = 0;
let wantsPlay = false;
let endedFor: string | null = null;
/** When YouTube's player last reported its time, and how many reports in a row have moved on. */
let streamTimeAt = 0;
let streamTicks = 0;
const playbackSeek = new PlaybackSeek();

interface DeckSource {
  deck: Deck;
  url: string;
  playAttempt: number;
}
let deckSource: DeckSource | null = null;

function asked(seconds: number): void {
  playbackSeek.request(seconds);
  progressAt = performance.now();
  streamTimeAt = 0;
  streamTicks = 0;
}

function beginSource(at: number, play: boolean): number {
  deckSource = null;
  wantsPlay = play;
  asked(at);
  return ++streamToken;
}

function claimDeck(deck: Deck): void {
  deckSource = { deck, url: deck.el.src, playAttempt: 0 };
}

function deckReady(deck: Deck): boolean {
  return (
    deckSource?.deck === deck &&
    deck.el.currentSrc === deckSource.url &&
    deck.el.readyState >= 1
  );
}

function applyDeckSeek(deck: Deck): void {
  if (!deckReady(deck) || playbackSeek.target === null) return;
  const el = deck.el;
  const target = seekPosition(playbackSeek.target, el.duration);
  if (el.currentTime !== target) el.currentTime = target;
  if (!el.seeking) playbackSeek.acceptDeck();
}

function playDeck(): void {
  const source = deckSource;
  if (!source || !wantsPlay || !source.deck.el.paused) return;
  const target = playbackSeek.target;
  if (target !== null && target > 0 && !deckReady(source.deck)) return;
  const attempt = ++source.playAttempt;
  void source.deck.el.play().catch(() => {
    if (deckSource !== source || source.playAttempt !== attempt || !wantsPlay)
      return;
    if (streaming && !embedStream) void fallbackDirectStream();
    else {
      wantsPlay = false;
      set({ playing: false, loading: false });
    }
  });
}

function seekCurrent(seconds: number): void {
  if (!Number.isFinite(seconds) || !player.current()) return;
  const position = seekPosition(seconds, state.duration);
  settleBlend();
  asked(position);
  set({ position, seekRevision: state.seekRevision + 1 });
  if (streaming && embedStream) youtubeEmbed.seek(position);
  else if (deckSource) applyDeckSeek(deckSource.deck);
  notePlace();
  persist();
}

function skipSoon(token: number): void {
  setTimeout(() => {
    if (token === streamToken && state.error && !wantsPlay) advance('failed');
  }, 1500);
}

/**
 * The catalogue song for a music video, or null to keep playing the video.
 * Title, version and artist have to agree. Length doesn't: a video often runs
 * longer than its song, and a wrong song is worse than the video.
 */
async function audioVersionOf(track: Playable): Promise<string | null> {
  const artist = primaryArtist(track.artist);
  const title = songTitleOfVideo(forLyricsSearch(track.title), artist);
  const found = await window.wavebit.youtube
    .match({
      title,
      artists: artist ? [artist] : [],
      durationMs: Math.round(track.durationMs),
    })
    .catch(() => null);
  if (!found) return null;
  const hit = { title: found.title, artist: found.artists };
  return sameRecording([hit], title, artist, 0) ? found.videoId : null;
}

async function loadStream(
  track: Playable,
  autoplay: boolean,
  at: number,
  /** Asks YouTube for the video again, even if it is the one it has: a stuck start. */
  reload = false,
  maxHeight?: number,
  playAfterResolve = autoplay,
): Promise<void> {
  const position = seekPosition(at, 0);
  const token = beginSource(position, playAfterResolve);
  resolvingStream = token;
  if (!reload) directRetryUsed = false;
  const replacingStream = streaming;
  // A new queue entry can be scheduled for later. Stop the old iframe now;
  // otherwise it keeps sounding while the player already represents the new
  // track in state.
  if (replacingStream && embedStream) youtubeEmbed.pause();
  if (replacingStream && !embedStream) A().el.pause();
  releaseDirectStream();
  // Matching and the Music-only lookup can be asynchronous. Ignore reports
  // from the previous video during that gap as well.
  youtubeEmbed.invalidate();
  leaveCopy();
  streaming = true;
  streamStarted = false;
  // Until the new video is asked for, the embed still reports the last one's time.
  loadedId = null;
  embedStream = false;
  endedFor = null;
  settleBlend();
  A().el.pause();
  set({
    position,
    duration: track.durationMs / 1000,
    error: false,
    offline: false,
    playing: false,
    loading: wantsPlay,
  });
  updateMediaSession(track);
  persist();
  try {
    await resolvePlayback(track, token, autoplay, reload, maxHeight);
  } finally {
    if (resolvingStream === token) resolvingStream = 0;
  }
}

async function resolvePlayback(
  track: Playable,
  token: number,
  prepare: boolean,
  reload: boolean,
  maxHeight: number | undefined,
): Promise<void> {
  let id = track.stream?.videoId ?? null;
  if (!id && track.stream?.match) {
    const found = await window.wavebit.youtube
      .match(track.stream.match)
      .catch(() => null);
    if (token !== streamToken) return;
    id = found?.videoId ?? null;
    // Kept on the queue entry, so the next play of it doesn't search again.
    if (id)
      set({
        queue: state.queue.map((t) =>
          t === track ? { ...t, stream: { ...t.stream, videoId: id } } : t,
        ),
      });
  }
  if (id && options.musicOnly && track.stream?.isVideo) {
    const audio = await audioVersionOf(track);
    if (token !== streamToken) return;
    if (audio) {
      id = audio;
      // This is now an ordinary catalogue audio stream, so leave it on the
      // existing embed route and do not request a picture for the video row.
      // Kept on the queue entry, so the next play of it doesn't search again.
      set({
        queue: state.queue.map((t) =>
          t === track
            ? { ...t, stream: { videoId: audio, isVideo: false } }
            : t,
        ),
      });
      persist();
    }
  }
  if (!id) {
    // A paused selection with no resolved video has nothing to cue yet. It is
    // resolved on Play, when the player can actually request the stream.
    if (!wantsPlay) return;
    // Without a connection, YouTube Music can't be searched: not the song's fault.
    if (isDown() || !(await checkNow())) {
      if (token === streamToken && wantsPlay) skipOffline();
      return;
    }
    if (token !== streamToken || !wantsPlay) return;
    wantsPlay = false;
    set({ error: true, playing: false, loading: false });
    skipSoon(token);
    return;
  }
  if (!prepare && !wantsPlay) {
    // Cue known tracks ahead of a scheduled start. YouTube's cue command
    // prepares the player but does not fetch the media until Play or seek.
    if (track.stream?.isVideo && id === track.stream.videoId) {
      setDirectVideo({ ...EMPTY_DIRECT_VIDEO, active: true, videoId: id });
    } else if (!isDown()) {
      startEmbed(track, id, state.position, false);
    }
    return;
  }
  heardThisSession.add(id);
  if (isDown()) {
    const copy = await hasCopy(id);
    if (token !== streamToken) return;
    if (copy) playCopy(track, id, state.position, wantsPlay);
    else if (wantsPlay) skipOffline();
    return;
  }

  const forced = directFirst === id;
  directFirst = null;
  const isVideo =
    (track.stream?.isVideo === true && id === track.stream.videoId) || forced;
  if (isVideo && (forced || !directFailed.has(id))) {
    const requestId = crypto.randomUUID();
    directRequestId = requestId;
    setDirectVideo({
      ...EMPTY_DIRECT_VIDEO,
      active: true,
      videoId: id,
    });
    try {
      const resolved = await window.wavebit.youtube.resolveStream({
        requestId,
        videoId: id,
        maxHeight: Math.min(
          1080,
          Math.max(144, maxHeight ?? selectedVideoHeight ?? autoVideoHeight()),
        ),
      });
      if (token !== streamToken || directRequestId !== requestId) {
        void window.wavebit.youtube
          .releaseStream(requestId, resolved.leaseId)
          .catch(() => {});
        return;
      }
      directRequestId = null;
      directLeaseId = resolved.leaseId;
      embedStream = false;
      startDirectStream(track, id, resolved);
      prefetchNext();
      return;
    } catch {
      if (token !== streamToken || directRequestId !== requestId) return;
      directFailed.add(id);
      directRequestId = null;
      void window.wavebit.youtube
        .releaseStream(requestId, null)
        .catch(() => {});
      // YouTube's player already refused this one: nothing is left to try.
      if (forced) {
        const skip = wantsPlay;
        wantsPlay = false;
        setDirectVideo(EMPTY_DIRECT_VIDEO);
        set({ error: true, playing: false, loading: false });
        if (skip) skipSoon(token);
        return;
      }
      setDirectVideo(EMPTY_DIRECT_VIDEO);
    }
  }

  // Native extraction is anonymous and public-only. The existing official
  // player remains the compatibility path for restricted/unavailable streams.
  startEmbed(track, id, state.position, reload);
  prefetchNext();
}

function startEmbed(
  track: Playable,
  videoId: string,
  at: number,
  reload: boolean,
): void {
  embedStream = true;
  loadedId = track.id;
  asked(at);
  youtubeEmbed.setVolume(state.volume);
  youtubeEmbed.setSpeed(rate());
  youtubeEmbed.load(videoId, at, wantsPlay, reload);
  set({ position: at, playing: false, loading: wantsPlay, error: false });
}

let directRetryUsed = false;

function startDirectStream(
  track: Playable,
  videoId: string,
  resolved: YtResolvedStream,
): void {
  const deck = A();
  settleBlend();
  stopDeck(B());
  deck.trackId = track.id;
  deck.el.src = resolved.audioUrl;
  claimDeck(deck);
  deck.el.playbackRate = rate();
  deck.el.load();
  graph();
  if (deck.level && ctx)
    deck.level.gain.setTargetAtTime(1, ctx.currentTime, 0.05);
  if (deck.fade && ctx)
    deck.fade.gain.setTargetAtTime(1, ctx.currentTime, 0.05);
  setDirectVideo({
    active: true,
    videoId,
    leaseId: resolved.leaseId,
    url: resolved.videoUrl,
    heights: resolved.heights,
    height: resolved.height,
    selectedHeight: selectedVideoHeight,
    width: resolved.width,
  });
  loadedId = track.id;
  streamStarted = false;
  progressAt = performance.now();
  set({
    duration: resolved.durationMs / 1000,
    playing: false,
    loading: wantsPlay,
  });
  playDeck();
}

/** Hands a failed direct stream to YouTube's player at the current place. */
async function fallbackDirectStream(): Promise<void> {
  if (!streaming || embedStream || !deckSource) return;
  const track = player.current();
  const videoId = track?.stream?.videoId;
  if (!track || !videoId) return;
  directFailed.add(videoId);
  const position = currentPosition();
  beginSource(position, wantsPlay);
  streamStarted = false;
  endedFor = null;
  stopDeck(A());
  releaseDirectStream();
  startEmbed(track, videoId, position, true);
}

async function directVideoFailed(failedLeaseId: string | null): Promise<void> {
  const current = directVideo;
  const track = player.current();
  if (
    !current.active ||
    current.leaseId !== failedLeaseId ||
    !track ||
    !track.stream?.videoId
  )
    return;
  const lower = current.heights
    .filter((height) => height < (current.height ?? 1080))
    .sort((a, b) => b - a)[0];
  if (!directRetryUsed && lower) {
    directRetryUsed = true;
    await loadStream(track, true, currentPosition(), true, lower, wantsPlay);
    return;
  }
  await fallbackDirectStream();
}

// --- Keep playing offline ---------------------------------------------------------
//
// YouTube's player only holds the next half minute or so of a song. While a
// stream plays, the main process saves a private copy of it
// (offline/offlineSongs.ts); when the stream gets stuck and the connection is
// gone, the song carries on from that copy on a deck, at the same second.

/** No new time from YouTube for this long while playing: the stream is stuck. */
const STALL_MS = 4_000;
/** The same, once the connection is known to be down. */
const STALL_OFFLINE_MS = 1_500;
/** A new video that hasn't started by now is stuck too. */
const START_MS = 10_000;
/** How long a stream plays before its copy is asked for, so skipped songs aren't saved. */
const KEEP_AFTER_MS = 3_000;

/** True while the current stream plays from its offline copy on a deck. */
let onCopy = false;
/** When the stream's time last moved on, and whether it has since it was asked for. */
let progressAt = 0;
let streamStarted = false;
let checkingStuck = false;
/** Songs passed over in a row for want of a copy, so an offline queue can't go round forever. */
let offlineSkips = 0;
/** Where those skips began: the song to wait on when nothing can play. */
let skipFrom = -1;

async function hasCopy(videoId: string): Promise<boolean> {
  const found = await window.wavebit.offline
    .has([videoId])
    .catch(() => [] as string[]);
  return found.length > 0;
}

function leaveCopy(): void {
  if (!onCopy) return;
  onCopy = false;
  set({ fromCopy: false });
}

/** Plays a stream's offline copy on the deck from `at` seconds; YouTube's player stops. */
function playCopy(
  track: Playable,
  videoId: string,
  at: number,
  play: boolean,
): void {
  beginSource(at, play);
  if (streaming) {
    streaming = false;
    if (embedStream) youtubeEmbed.pause();
    else A().el.pause();
    releaseDirectStream();
    youtubeEmbed.invalidate();
    embedStream = false;
  }
  settleBlend();
  onCopy = true;
  offlineSkips = 0;
  const deck = A();
  deck.trackId = track.id;
  loadedId = track.id;
  deck.el.src = `media://offline/${videoId}`;
  claimDeck(deck);
  deck.el.load();
  set({
    position: at,
    error: false,
    offline: false,
    fromCopy: true,
    playing: false,
    loading: play,
  });
  graph();
  // Loudness is measured for library files only.
  if (deck.level && ctx)
    deck.level.gain.setTargetAtTime(1, ctx.currentTime, 0.05);
  playDeck();
}

/** Back online (lib/connection.ts): a song paused for want of a connection carries on where it stopped. */
onBack(() => {
  offlineSkips = 0;
  if (!state.offline) return;
  set({ offline: false });
  const track = player.current();
  if (!track) return;
  if (isStream(track)) void loadStream(track, true, state.position, true);
  else load(track, true, state.position);
});

/** Pauses with "You're offline" on the song; onBack above starts it again. */
function goneOffline(): void {
  pauseAll();
  set({ offline: true });
  markDown();
}

/** Offline, a song with no copy is passed over for the next one that can play. */
function skipOffline(): void {
  markDown();
  if (offlineSkips === 0) skipFrom = state.index;
  const songs = state.queue.length + state.upNext.length;
  if (++offlineSkips > songs || !following()) {
    offlineSkips = 0;
    // Nothing can play: wait on the song the listener chose, not the last one tried.
    const chosen = state.queue[skipFrom];
    if (chosen && skipFrom !== state.index) {
      const position = points.get(chosen.id) ?? 0;
      beginSource(position, false);
      loadedId = null;
      set({
        index: skipFrom,
        loadRevision: state.loadRevision + 1,
        position,
        duration: chosen.durationMs / 1000,
      });
      updateMediaSession(chosen);
    }
    goneOffline();
    return;
  }
  advance('offline');
}

/** The stream has stopped making sound: carry on from the copy, or find out why. */
async function streamStuck(): Promise<void> {
  const track = player.current();
  const id = track?.stream?.videoId ?? null;
  const token = streamToken;
  const before = progressAt;
  const stillStuck = () =>
    token === streamToken && wantsPlay && progressAt === before;
  if (!streaming || !track || !wantsPlay) return;
  if (id && (await hasCopy(id))) {
    if (!stillStuck()) return;
    playCopy(track, id, currentPosition(), true);
    return;
  }
  // Online, the song is only slow: the spinner stays and YouTube carries on.
  if (!stillStuck() || (await checkNow()) || !stillStuck()) return;
  // A song that never started is passed over; one cut short waits where it is.
  if (streamStarted) goneOffline();
  else skipOffline();
}

setInterval(() => {
  if (
    !streaming ||
    !wantsPlay ||
    state.offline ||
    (!embedStream && !deckSource) ||
    checkingStuck
  )
    return;
  const limit = !streamStarted
    ? START_MS
    : isDown()
      ? STALL_OFFLINE_MS
      : STALL_MS;
  if (performance.now() - progressAt < limit) return;
  const token = streamToken;
  const before = progressAt;
  checkingStuck = true;
  void streamStuck().finally(() => {
    checkingStuck = false;
    if (token === streamToken && progressAt === before)
      progressAt = performance.now();
  });
}, 500);

// With a copy at hand, there's no need to wait for YouTube's buffer to run out.
window.addEventListener('offline', () => {
  if (streaming && wantsPlay) progressAt = 0;
});

/** Asks for the playing stream's copy once it has played a moment. */
function keepSoon(token: number): void {
  setTimeout(() => {
    const id = player.current()?.stream?.videoId;
    if (token !== streamToken || !streaming || !state.playing || !id) return;
    void window.wavebit.offline.keep(id).catch(() => {});
  }, KEEP_AFTER_MS);
}

let listening = newListen('', 0);
let listenedSong: PlayedSong | null = null;
/** The song being listened to, where it is and how long it is, for its outcome. */
let listenedTrack: Playable | null = null;
let listenPosMs = 0;
let listenLengthMs = 0;
/** Why the player is about to leave the song (shared/playOutcome.ts). */
let leaving: LeaveReason = 'jump';
/** The listen whose outcome was already told, so it is told once. */
let toldFor: typeof listening | null = null;
/** The song already put in Recently played during this listen. */
let recentFor = '';

function playedSong(track: Playable): PlayedSong {
  return {
    id: track.id,
    title: track.title,
    artist: track.artist,
    album: track.album,
    albumKey: track.albumKey,
    artwork: track.artwork,
    durationMs: Math.round(track.durationMs),
    spotifyUri: track.spotifyUri ?? null,
    videoId: track.stream?.videoId ?? null,
    match: track.stream?.match ?? null,
  };
}

/** Writes down the time heard since the last report. */
function reportListening(): void {
  const { pendingMs: ms, pendingPlays: plays } = listening;
  if (!listenedSong || (ms === 0 && plays === 0)) return;
  listening.pendingMs = 0;
  listening.pendingPlays = 0;
  void window.wavebit.library
    .listened({ song: listenedSong, ms, plays })
    .catch(() => {});
}

function countListening(): void {
  const track = player.current();
  if (!track) return;
  const now = Date.now();
  if (listening.id !== track.id) {
    reportListening();
    listening = newListen(track.id, now);
    listenedSong = playedSong(track);
    listenedTrack = track;
    listenPosMs = 0;
    listenLengthMs = track.durationMs;
    recentFor = '';
    return;
  }
  listenedSong = playedSong(track);
  const length = state.duration * 1000 || track.durationMs;
  listenPosMs = state.position * 1000;
  listenLengthMs = length;
  const counted = tick(listening, now, state.playing && !state.loading, length);
  // A song left unfinished is still the last one played: it joins Recently
  // played once it can be picked up again, and moves up when it counts.
  const resumable =
    recentFor !== track.id && listening.heard >= RESUME_AFTER_S * 1000;
  if (counted) lastKept = track;
  if (counted || resumable) {
    recentFor = track.id;
    void window.wavebit.library.played(listenedSong).catch(() => {});
  }
  if (listening.pendingMs >= REPORT_MS) reportListening();
}

function sourceOf(track: Playable): TasteSource {
  if (doors?.inParty()) return 'party';
  return track.suggested ? 'taste' : 'listener';
}

/**
 * Tells Taste how the song being left ended: finished, played, skipped early
 * or late, or failed. Called as the player leaves a song.
 */
function closeListen(): void {
  const reason = leaving;
  leaving = 'jump';
  const track = listenedTrack;
  const song = listenedSong;
  if (!track || !song || toldFor === listening || listening.id !== track.id)
    return;
  toldFor = listening;
  const outcome = playOutcome({
    reason,
    heardMs: listening.heard,
    positionMs: listenPosMs,
    lengthMs: listenLengthMs,
    counted: listening.counted,
  });
  if (!outcome || !options.learning) return;
  const source = sourceOf(track);
  void window.wavebit.taste
    .played({ song, outcome, source })
    .then(({ reseed }) => {
      if (reseed) reseedAutoplay();
      else if (source === 'taste' && outcome === 'skipped_early')
        void repairQueue();
    })
    .catch(() => {});
}

// Closing the window keeps the place to the second, not to the last save.
window.addEventListener('pagehide', () => {
  reportListening();
  persist();
});

youtubeEmbed.on({
  commandsSent: () => {
    if (!streaming || !embedStream) return;
    const now = performance.now();
    playbackSeek.sentToEmbed(now);
    progressAt = now;
  },
  playing: (playing, buffering) => {
    if (!streaming || !embedStream || !wantsPlay) return;
    if (buffering || !playing) streamTicks = 0;
    // An old paused/cued report can arrive during a seek or startup.
    set({ playing, loading: buffering || !playing });
    // Out of sound mid-song: look for the copy now rather than after a seek.
    if (
      playing &&
      buffering &&
      streamStarted &&
      playbackSeek.target === null &&
      progressAt > 0
    )
      progressAt = 0;
  },
  // Some YouTube Music rows name no artist; the player knows the channel.
  author: (videoId, name) => {
    const track = state.queue[state.index];
    if (!track || track.artist || track.stream?.videoId !== videoId) return;
    const queue = [...state.queue];
    queue[state.index] = { ...track, artist: primaryArtist(name) };
    set({ queue });
  },
  time: (position, duration, cued) => {
    // A queued video can report its old position until playback actually starts.
    if (!streaming || !embedStream || cued) return;
    const now = performance.now();
    const wasPending = playbackSeek.target !== null;
    if (!playbackSeek.acceptEmbed(position, now, rate())) return;
    streamTimeAt = now;
    const moved = wantsPlay && !wasPending && position > state.position;
    if (
      wantsPlay &&
      !embedReachedEnd(false, position, duration || state.duration)
    )
      endedFor = null;
    streamTicks = moved ? streamTicks + 1 : 0;
    if (moved) {
      progressAt = now;
      if (!streamStarted) {
        streamStarted = true;
        offlineSkips = 0;
        keepSoon(streamToken);
      }
    }
    set({
      position,
      ...(moved && { playing: true, loading: false }),
      ...(Number.isFinite(duration) && duration > 0 && { duration }),
    });
    notePlace();
    countListening();
    if (Date.now() - lastSaved > 5_000) {
      lastSaved = Date.now();
      persist();
    }
  },
  ended: () => {
    const id = youtubeEmbed.current();
    // YouTube reports the end twice (state change and info); act once.
    if (
      !streaming ||
      !embedStream ||
      !wantsPlay ||
      endedFor === id ||
      !embedReachedEnd(
        playbackSeek.target !== null,
        state.position,
        state.duration,
      )
    )
      return;
    endedFor = id;
    if (sleepAtSongEnd()) return;
    if (state.repeat === 'one') {
      seekCurrent(0);
      youtubeEmbed.play();
    } else advance();
  },
  error: (code) => {
    if (!streaming || !embedStream) return;
    const track = player.current();
    const id = youtubeEmbed.current() ?? track?.stream?.videoId ?? null;
    // Embedding turned off (101, 150), a player or setup error (5, 153):
    // the video itself exists, so wavebit fetches it directly instead, once.
    // A bad or removed video (2, 100) is passed over.
    if (
      track &&
      id &&
      ![2, 100].includes(code) &&
      !directFailed.has(id) &&
      !isDown()
    ) {
      directFirst = id;
      void loadStream(track, true, state.position, true, undefined, wantsPlay);
      return;
    }
    const skip = wantsPlay;
    wantsPlay = false;
    set({ error: true, playing: false, loading: false });
    if (skip) skipSoon(streamToken);
  },
});

function load(track: Playable, autoplay: boolean, at = 0): void {
  closeListen();
  set({ loadRevision: state.loadRevision + 1 });
  if (autoplay) void extendQueue();
  if (isStream(track)) {
    void loadStream(track, autoplay, at);
    return;
  }
  const position = seekPosition(at, track.durationMs / 1000);
  beginSource(position, autoplay);
  leaveCopy();
  if (streaming) {
    streaming = false;
    if (embedStream) youtubeEmbed.pause();
    releaseDirectStream();
    youtubeEmbed.invalidate();
    embedStream = false;
  }
  settleBlend();
  const deck = A();
  deck.el.pause();
  deck.trackId = track.id;
  loadedId = track.id;
  deck.el.src = trackUrl(track.id);
  claimDeck(deck);
  deck.el.load();
  set({
    position,
    playing: false,
    duration: track.durationMs / 1000,
    error: false,
    offline: false,
    loading: autoplay,
  });
  updateMediaSession(track);
  if (autoplay) {
    graph();
    applyLevel(deck, track.id);
    playDeck();
    if (isFile(track.id))
      void window.wavebit.library.recordPlay(track.id).catch(() => {});
    prefetchNext();
  }
  persist();
}

function currentPosition(): number {
  if (playbackSeek.target !== null) return playbackSeek.target;
  const deck = A();
  return deckReady(deck) ? deck.el.currentTime : state.position;
}

/** Plays the current song from where it is. */
function resume(): void {
  if (wantsPlay) return;
  const track = player.current();
  if (!track) return;
  wantsPlay = true;
  progressAt = performance.now();
  streamTicks = 0;
  set({ loading: true });
  if (streaming) {
    if (
      state.offline ||
      (!deckSource && !embedStream && resolvingStream !== streamToken)
    ) {
      void loadStream(track, true, currentPosition(), true);
    } else if (embedStream) {
      youtubeEmbed.play();
    } else if (deckSource) {
      graph();
      playDeck();
    }
    return;
  }
  settleBlend();
  graph();
  if (A().trackId && !onCopy) applyLevel(A(), A().trackId!);
  playDeck();
}

function setPlayIntent(play: boolean): void {
  if (state.index < 0 || play === wantsPlay) return;
  if (doors?.aloneToggle(play)) return;
  // In a party a Play waits for the instant everyone starts at.
  if (play && doors?.deferPlay()) return doors.intent();
  if (play) resume();
  else pauseAll();
  doors?.intent();
}

function startList(
  list: Playable[],
  start: number,
  source: string,
  at: number,
): void {
  order = shuffled(list.length, start);
  // A new list keeps the songs you added by hand right after it (BitChord).
  set({ queue: list, index: start, source, autoplayStart: null });
  load(list[start]!, true, at);
  if (state.shuffle)
    void betterShuffle().then(() => {
      if (state.smartShuffle) void addSmart();
    });
}

export const player = {
  getState(): PlayerState {
    return state;
  },
  /** Applies Settings › Playback; a level change takes effect on the playing song too. */
  configure(next: PlaybackOptions): void {
    const levelChanged =
      next.normalize !== options.normalize || next.level !== options.level;
    const speedChanged = next.speed !== options.speed;
    options = next;
    if (levelChanged && A().trackId) applyLevel(A(), A().trackId!);
    if (speedChanged) applySpeed();
    applySound();
  },
  /** Lets a slider be heard while it moves, before the value is saved. */
  previewEqualizer(bands: readonly number[], balance: number): void {
    options = { ...options, bands, balance };
    applySound();
  },
  /** Pauses after some minutes or at the end of this song; `off` cancels it. */
  setSleep(choice: SleepChoice): void {
    clearTimeout(sleepTimer);
    if (choice === 'off' || choice === 'song') {
      set({ sleep: choice, sleepAt: null });
      return;
    }
    const ms = Number(choice) * 60_000;
    set({ sleep: choice, sleepAt: Date.now() + ms });
    sleepTimer = setTimeout(() => {
      set({ sleep: 'off', sleepAt: null });
      sleepPause();
    }, ms);
  },
  /**
   * Plays `list` from `start`, replacing the queue. A song that was left
   * before its end carries on from where it stopped.
   */
  playList(list: Playable[], start = 0, source = ''): void {
    if (list.length === 0) return;
    startList(list, start, source, resumeAt(list[start]!));
  },
  /** A shuffle picks the first song itself, so it starts at its beginning. */
  shuffleList(list: Playable[], source = ''): void {
    if (list.length === 0) return;
    set({ shuffle: true });
    startList(list, Math.floor(Math.random() * list.length), source, 0);
  },
  toggle(): void {
    setPlayIntent(!wantsPlay);
  },
  next(): void {
    const next = following();
    if (!next) {
      pauseAll();
      return;
    }
    if (next.index === null) {
      set({ upNext: state.upNext.slice(1) });
      startAddedSong(next.track);
    } else set({ index: next.index });
    load(next.track, true);
  },
  previous(): void {
    // Past ten seconds, Previous restarts the song (BitChord's BACK_RESTARTS_AFTER_SEC).
    if (currentPosition() > 10) {
      leaving = 'jump';
      seekCurrent(0);
      return;
    }
    const prev = step(-1);
    if (prev < 0) {
      leaving = 'jump';
      seekCurrent(0);
      return;
    }
    set({ index: prev });
    load(state.queue[prev]!, true);
  },
  seek: seekCurrent,
  setVolume(volume: number): void {
    const v = Math.max(0, Math.min(1, volume));
    if (master && ctx) master.gain.setTargetAtTime(v, ctx.currentTime, 0.02);
    else for (const deck of decks) deck.el.volume = v;
    if (embedStream) youtubeEmbed.setVolume(v);
    set({ volume: v });
  },
  /**
   * Off → Shuffle → Smart shuffle (while Taste learns, not in a party) → off.
   * Shuffle spreads artists and puts songs heard lately last (Taste); smart
   * shuffle adds one suggestion after every three songs.
   */
  toggleShuffle(): void {
    if (!state.shuffle) {
      order = shuffled(state.queue.length, Math.max(0, state.index));
      set({ shuffle: true, smartShuffle: false });
      void betterShuffle();
    } else if (
      !state.smartShuffle &&
      options.learning &&
      options.smartShuffle &&
      !doors?.inParty()
    ) {
      set({ smartShuffle: true });
      void addSmart();
    } else {
      dropUpcoming(new Set(upcomingSuggested((t) => !!t.suggested?.smart)));
      set({ shuffle: false, smartShuffle: false });
    }
  },
  cycleRepeat(): void {
    set({
      repeat:
        state.repeat === 'off' ? 'all' : state.repeat === 'all' ? 'one' : 'off',
    });
  },
  setRepeat(repeat: Repeat): void {
    set({ repeat });
  },
  playNext(track: Playable): void {
    set({ upNext: [track, ...state.upNext] });
  },
  addToQueue(track: Playable): void {
    set({ upNext: [...state.upNext, track] });
  },
  removeUpcoming(at: number): void {
    // `at` counts from the song after the current one, in play order.
    const target = player.upcoming()[at];
    if (!target) return;
    const queue = state.queue.filter((_, i) => i !== target.index);
    const index = target.index < state.index ? state.index - 1 : state.index;
    order = order
      .filter((i) => i !== target.index)
      .map((i) => (i > target.index ? i - 1 : i));
    const start = state.autoplayStart;
    set({
      queue,
      index,
      autoplayStart: start !== null && target.index < start ? start - 1 : start,
    });
    persist();
  },
  removeUpNext(at: number): void {
    set({ upNext: state.upNext.filter((_, i) => i !== at) });
  },
  /** Moves an upcoming song from one place to another, Alt Up and Alt Down included. */
  moveUpcoming(from: number, to: number): void {
    if (state.shuffle) return; // shortcut: reordering follows queue order only
    const base = state.index + 1;
    const queue = [...state.queue];
    const [moved] = queue.splice(base + from, 1);
    if (!moved) return;
    queue.splice(
      base + Math.max(0, Math.min(to, queue.length - base)),
      0,
      moved,
    );
    set({ queue });
    persist();
  },
  /** Clear removes only the songs you added by hand (BitChord); the list itself stays. */
  clearAdded(): void {
    set({ upNext: [] });
  },
  /** Plays a song of the list (or AutoPlay) now, from where it is. */
  playAt(index: number): void {
    const track = state.queue[index];
    if (!track) return;
    const at = resumeAt(track);
    set({ index });
    load(track, true, at);
  },
  /** Plays a hand-queued song now; the hand-queued songs it skips over go. */
  playAdded(at: number): void {
    const track = state.upNext[at];
    if (!track) return;
    set({ upNext: state.upNext.slice(at + 1) });
    startAddedSong(track);
    load(track, true, resumeAt(track));
  },
  toggleAutoplay(): void {
    const autoplay = !state.autoplay;
    set({ autoplay });
    try {
      localStorage.setItem(AUTOPLAY_KEY, autoplay ? 'on' : 'off');
    } catch {
      // Not remembered; it still applies now.
    }
    if (autoplay) void extendQueue();
  },
  setVideoQuality(height: number | null): void {
    const track = player.current();
    if (!streaming || !directVideo.active || !track) return;
    selectedVideoHeight = height;
    directRetryUsed = false;
    const cap = height ?? autoVideoHeight();
    void loadStream(track, true, currentPosition(), true, cap, wantsPlay);
  },
  directVideoFailed(leaseId: string | null): void {
    void directVideoFailed(leaseId);
  },
  /** Whether Taste is learning: "Not for me" and smart shuffle need it. */
  learning(): boolean {
    return options.learning;
  },
  /** Takes Taste's upcoming songs that match out of the queue ("Not for me"). */
  dropSuggestions(match: (track: Playable) => boolean): void {
    dropUpcoming(new Set(upcomingSuggested(match)));
  },
  /** What plays after the current song, in play order. */
  upcoming(): { track: Playable; index: number }[] {
    const indices = state.shuffle
      ? order.slice(order.indexOf(state.index) + 1)
      : [...state.queue.keys()].slice(state.index + 1);
    return indices.map((index) => ({ track: state.queue[index]!, index }));
  },
  current(): Playable | null {
    return state.queue[state.index] ?? null;
  },
  /** Restores the last queue, paused where it stopped. */
  restore(enabled: boolean): void {
    remember = enabled;
    if (!enabled || state.index >= 0) return;
    try {
      points = parsePoints(localStorage.getItem(RESUME_KEY));
      const saved = JSON.parse(localStorage.getItem(QUEUE_KEY) ?? 'null') as {
        queue: Playable[];
        index: number;
        source: string;
        position: number;
      } | null;
      const track = saved?.queue[saved.index];
      if (!saved || !track) return;
      order = shuffled(saved.queue.length, saved.index);
      set({ queue: saved.queue, index: saved.index, source: saved.source });
      load(track, false, saved.position);
    } catch {
      localStorage.removeItem(QUEUE_KEY);
    }
  },
};

const SKIPS = new Set(['next', 'previous', 'playAt', 'playAdded']);

// Each of these is the listener's own doing, or the queue moving on by itself:
// in a party, the party hears about it.
for (const name of [
  'playList',
  'shuffleList',
  'next',
  'previous',
  'seek',
  'playNext',
  'addToQueue',
  'removeUpcoming',
  'removeUpNext',
  'moveUpcoming',
  'clearAdded',
  'playAt',
  'playAdded',
  'toggleShuffle',
] as const) {
  const act = player[name] as (...args: never[]) => void;
  (player[name] as unknown) = (...args: never[]) => {
    if (byListener && doors?.intercept(name, args)) return;
    // The listener moving on from a song is a skip (it may yet count as played).
    if (byListener && SKIPS.has(name)) leaving = 'skip';
    act(...args);
    doors?.intent();
  };
}

/** False while the queue moves on by itself, which no party rule refuses. */
let byListener = true;
/** The song ended, or couldn't play: on to the next one. */
function advance(reason: LeaveReason = 'ended'): void {
  leaving = reason;
  byListener = false;
  try {
    player.next();
  } finally {
    byListener = true;
  }
}

/** A song still to come, and whether AutoPlay added it. */
export interface Upcoming {
  track: Playable;
  auto: boolean;
}

/** What the listener had before a party, to give back after it. */
export interface PlayerStash {
  queue: Playable[];
  upNext: Playable[];
  index: number;
  source: string;
  autoplayStart: number | null;
  order: number[];
  position: number;
}

/**
 * The party's hands on the player. Nothing done here is reported back to the
 * party, which is what keeps following it from looking like the listener's
 * own doing.
 */
export const partyPlayer = {
  /** Replaces the queue with the party's and plays (or waits at) `at` seconds. */
  load(
    list: Playable[],
    index: number,
    at: number,
    play: boolean,
    autoplayStart: number | null,
  ): void {
    order = [...list.keys()];
    set({ queue: list, upNext: [], index, source: '', autoplayStart });
    load(list[index]!, play, at);
  },
  /** What plays after the current song, hand-queued songs first, in play order. */
  upcoming(): Upcoming[] {
    const from = state.autoplayStart;
    return [
      ...state.upNext.map((track) => ({ track, auto: false })),
      ...player.upcoming().map((u) => ({
        track: u.track,
        auto: from !== null && u.index >= from,
      })),
    ];
  },
  /** Replaces what plays after the current song. */
  setUpcoming(list: Upcoming[]): void {
    const head = state.queue.slice(0, state.index + 1);
    const queue = [...head, ...list.map((u) => u.track)];
    const auto = list.findIndex((u) => u.auto);
    // The party's order is the order, shuffle or not.
    order = [...queue.keys()];
    set({
      queue,
      upNext: [],
      autoplayStart: auto < 0 ? null : head.length + auto,
    });
  },
  play: resume,
  pause: pauseAll,
  seekTo: seekCurrent,
  /** Where the song is right now. The iframe only reports a few times a second. */
  positionMs(): number {
    if (!streaming || !embedStream) return currentPosition() * 1000;
    const elapsed = performance.now() - streamTimeAt;
    const since =
      state.playing &&
      !state.loading &&
      playbackSeek.target === null &&
      streamTicks >= 2 &&
      elapsed <= 500
        ? elapsed * rate()
        : 0;
    return state.position * 1000 + since;
  },
  /** Playing, or on its way to. */
  wantsPlaying: (): boolean => wantsPlay,
  /** Played by YouTube's player, which takes a moment to carry on after a seek. */
  isEmbed: (): boolean => streaming && embedStream,
  /** Really sounding, so its position can be compared with the party's. */
  settled(): boolean {
    if (!state.playing || state.loading || playbackSeek.target !== null)
      return false;
    if (streaming && embedStream)
      return streamTicks >= 2 && performance.now() - streamTimeAt <= 500;
    const deck = A();
    return (
      deckReady(deck) &&
      !deck.el.paused &&
      !deck.el.seeking &&
      deck.el.readyState >= 3
    );
  },
  /** Entering or leaving a party changes which speed applies. */
  applyRate: applySpeed,
  stash(): PlayerStash {
    return {
      queue: state.queue,
      upNext: state.upNext,
      index: state.index,
      source: state.source,
      autoplayStart: state.autoplayStart,
      order: [...order],
      position: partyPlayer.positionMs() / 1000,
    };
  },
  /** Puts the listener's own queue back, paused where it was. */
  restore(stash: PlayerStash | null): void {
    pauseAll();
    const track = stash?.queue[stash.index];
    if (!stash || !track) return;
    order = stash.order;
    set({
      queue: stash.queue,
      upNext: stash.upNext,
      index: stash.index,
      source: stash.source,
      autoplayStart: stash.autoplayStart,
    });
    load(track, false, stash.position);
  },
};

// Every event is filtered to the deck that is current; the other deck is either
// idle or the song fading out.
for (const deck of decks) {
  const current = () => deck === A() && deckReady(deck);
  deck.el.addEventListener('loadedmetadata', () => {
    if (!current()) return;
    applyDeckSeek(deck);
    playDeck();
  });
  deck.el.addEventListener('playing', () => {
    if (!current() || !wantsPlay || deck.el.paused) return;
    offlineSkips = 0;
    set({ playing: true, loading: false });
  });
  // Out of sound to play: still starting, or reading more of the file.
  deck.el.addEventListener('waiting', () => {
    if (current() && wantsPlay && !deck.el.paused) {
      streamTicks = 0;
      set({ loading: true });
    }
  });
  deck.el.addEventListener('seeked', () => {
    if (!current() || deck.el.seeking) return;
    playbackSeek.acceptDeck();
    set({ position: deck.el.currentTime });
    notePlace();
    persist();
  });
  deck.el.addEventListener('durationchange', () => {
    if (current() && Number.isFinite(deck.el.duration))
      set({ duration: deck.el.duration });
  });
  deck.el.addEventListener('timeupdate', () => {
    if (!current() || deck.el.seeking || playbackSeek.target !== null) return;
    const moved = deck.el.currentTime > state.position;
    set({ position: deck.el.currentTime });
    if (streaming && moved && wantsPlay && !deck.el.paused) {
      progressAt = performance.now();
      if (!streamStarted && deck.el.currentTime > 0) {
        streamStarted = true;
        offlineSkips = 0;
        keepSoon(streamToken);
      }
    }
    notePlace();
    countListening();
    const remaining = (deck.el.duration || 0) - deck.el.currentTime;
    if (
      options.crossfade > 0 &&
      !streaming &&
      !onCopy &&
      // A blend plays two songs at once; a party is in one place.
      !doors?.inParty() &&
      !state.blending &&
      !deck.el.paused &&
      state.repeat !== 'one' &&
      state.sleep !== 'song' &&
      deck.el.duration > options.crossfade * 2 + 1 &&
      remaining <= options.crossfade * rate() &&
      !isStream(following()?.track)
    )
      beginBlend();
    if (Date.now() - lastSaved > 5_000) {
      lastSaved = Date.now();
      persist();
    }
  });
  deck.el.addEventListener('ended', () => {
    if (!current() || !wantsPlay || !deck.el.ended) return;
    if (sleepAtSongEnd()) return;
    if (state.repeat === 'one') {
      seekCurrent(0);
      playDeck();
    } else advance();
  });
  // A file deleted since the last scan: say so.
  deck.el.addEventListener('error', () => {
    if (
      deckSource?.deck !== deck ||
      !deck.el.error ||
      deck.el.src !== deckSource.url
    )
      return;
    if (streaming && !embedStream) void fallbackDirectStream();
    else {
      wantsPlay = false;
      set({ error: true, playing: false, loading: false });
    }
  });
}

if ('mediaSession' in navigator) {
  const ms = navigator.mediaSession;
  ms.setActionHandler('play', () => setPlayIntent(true));
  ms.setActionHandler('pause', () => setPlayIntent(false));
  ms.setActionHandler('nexttrack', () => player.next());
  ms.setActionHandler('previoustrack', () => player.previous());
  ms.setActionHandler(
    'seekto',
    (d) => d.seekTime !== undefined && player.seek(d.seekTime),
  );
}

/** True while YouTube's embedded player is the one playing (YouTubeStage shows it). */
export function useStreaming(): boolean {
  return usePlayer((s) => isStream(s.queue[s.index]) && !s.fromCopy);
}

/** Subscribes to one slice; components re-render only when it changes. */
export function usePlayer<T>(select: (s: PlayerState) => T): T {
  return useSyncExternalStore(
    (l) => (listeners.add(l), () => listeners.delete(l)),
    () => select(state),
  );
}
