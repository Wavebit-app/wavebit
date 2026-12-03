import path from 'node:path';
import { app } from 'electron';
import Store from 'electron-store';
import type {
  Taste,
  TastePick as NativePick,
  TasteRequest,
  TasteSong,
} from '../../../native/index';
import { Events } from '../../shared/ipc/channels';
import { primaryArtist } from '../../shared/lrc';
import type { LocalTrack, PlayedSong } from '../../shared/schemas/library';
import type { PartyReaction, PartySession } from '../../shared/schemas/party';
import type {
  TasteBlocked,
  TasteBlockRequest,
  TasteHome,
  TasteKeepRequest,
  TasteMixCard,
  TasteMixPage,
  TasteNextRequest,
  TastePick,
  TastePlayed,
  TastePlayedResult,
  TasteReason,
  TasteShuffleRequest,
  TasteStats,
  TasteUnblockRequest,
} from '../../shared/schemas/taste';
import { emit } from '../ipc/handle';
import { lib } from '../library/library';
import { offlineVideoIds } from '../offline/offlineSongs';
import { listeningRows } from '../services/listening';
import { native } from '../services/native';
import { readSettings } from '../services/settings';
import { match, radioPool } from '../youtube/service';
import {
  artistKey,
  clockOf,
  dropMixesOf,
  findMix,
  keepTodaysMixes,
  readSavedMixes,
  type SavedMix,
  type SavedMixes,
  fromFile,
  fromPartyTrack,
  fromPlayed,
  fromRadio,
  partySignals,
  songKey,
  toPlayed,
} from './tasteRules';

/**
 * Taste in the main process: opens the Rust engine on `userData/taste.db`,
 * brings it network candidates (YouTube Music's radio pool) and library
 * files, and turns its answers into songs the player can play. Nothing here
 * sends listening anywhere; the radio request names one seed song, as
 * AutoPlay always has.
 */

interface TasteState {
  /** Listening totals from before Taste were carried over once. */
  imported: boolean;
  /** Because you played: the row's song now, and the songs that had a row lately. */
  because: { current: string | null; used: { key: string; at: number }[] };
  /** Made for you as shown today (and yesterday), so a card always opens. */
  mixes: SavedMixes | null;
}

let opened: Taste | null = null;
let stateStore: Store<TasteState> | null = null;
const state = () =>
  (stateStore ??= new Store<TasteState>({
    name: 'taste',
    defaults: {
      imported: false,
      because: { current: null, used: [] },
      mixes: null,
    },
    clearInvalidConfig: true,
  }));

/** Different each launch, the same through one call: AutoPlay's draws. */
const launchSeed = Math.floor(Math.random() * 2 ** 31);
let calls = 0;

const nowS = () => Math.floor(Date.now() / 1000);

export const learning = () => readSettings().learnFromListening;

function taste(): Taste {
  if (!opened) {
    opened = new (native().Taste)(
      path.join(app.getPath('userData'), 'taste.db'),
    );
    backfill(opened);
  }
  return opened;
}

/** One `imported` listen per song wavebit had counted before Taste. */
function backfill(t: Taste): void {
  if (state().get('imported')) return;
  for (const row of listeningRows()) {
    if (row.plays <= 0) continue;
    const at = new Date(row.playedAt);
    const { hour, weekend } = clockOf(at);
    try {
      t.record({
        song: fromPlayed(row),
        outcome: 'imported',
        source: 'imported',
        at: Math.floor(row.playedAt / 1000),
        hour,
        weekend,
        plays: Math.min(row.plays, 10_000),
      });
    } catch {
      // A row that no longer fits is passed over.
    }
  }
  state().set('imported', true);
}

function changed(): void {
  homeCache = null;
  emit(Events.tasteChanged, null);
}

function request(over: Partial<TasteRequest> & { mode: string }): TasteRequest {
  const { hour, weekend } = clockOf(new Date());
  return {
    seeds: [],
    radio: [],
    locals: [],
    exclude: [],
    offline: false,
    limit: 10,
    now: nowS(),
    hour,
    weekend,
    seed: launchSeed + calls++,
    ...over,
  };
}

/** Reasons that name an artist name one person, not a whole credit. */
const NAMES_ARTIST = new Set(['artist', 'time', 'new']);

function toPick(
  p: NativePick,
  forMember: string | null = null,
): TastePick | null {
  const song = toPlayed(p.song);
  const about =
    p.about && NAMES_ARTIST.has(p.reason)
      ? primaryArtist(p.about)
      : (p.about ?? null);
  return (
    song && {
      song,
      reason: p.reason as TasteReason,
      about,
      isNew: p.isNew,
      forMember,
    }
  );
}

const picks = (list: NativePick[]) =>
  list.map((p) => toPick(p)).filter((p): p is TastePick => !!p);

/** YouTube Music's radio for a song, found on YouTube Music first if need be. */
async function radioFor(seed: PlayedSong): Promise<TasteSong[]> {
  let videoId = seed.videoId;
  if (!videoId)
    videoId =
      (
        await match({
          title: seed.title.slice(0, 300),
          artists: seed.artist ? [seed.artist.slice(0, 200)] : [],
          durationMs: seed.durationMs,
        }).catch(() => null)
      )?.videoId ?? null;
  if (!videoId) return [];
  const pool = (await radioPool(videoId))
    .filter((s) => s.videoId !== videoId)
    .map(fromRadio);
  taste().pool(fromPlayed(seed), pool, nowS());
  return pool;
}

/** Library files worth offering: the seed artist's, and while offline, more. */
function filesNear(seed: PlayedSong | null, offline: boolean): TasteSong[] {
  const out: LocalTrack[] = [];
  try {
    if (seed?.artist) out.push(...(lib().artist(seed.artist)?.topTracks ?? []));
    if (offline) out.push(...lib().station('personal', null, 150));
  } catch {
    // No library yet.
  }
  return out.map(fromFile);
}

// --- Listening -----------------------------------------------------------------

export function played(report: TastePlayed): TastePlayedResult {
  if (!learning()) return { reseed: false };
  const now = new Date();
  const { hour, weekend } = clockOf(now);
  const reseed = taste().record({
    song: fromPlayed(report.song),
    outcome: report.outcome,
    source: report.source,
    at: Math.floor(now.getTime() / 1000),
    hour,
    weekend,
  });
  changed();
  return { reseed };
}

// --- AutoPlay ------------------------------------------------------------------

/** AutoPlay's next songs; null when Taste isn't learning, for plain radio. */
export async function next(
  req: TasteNextRequest,
  party: PartySession | null,
): Promise<TastePick[] | null> {
  if (!learning()) return null;
  if (party?.code) return partyNext(req, party);
  const radio =
    req.offline || !req.seed ? [] : await radioFor(req.seed).catch(() => []);
  return picks(
    taste().next(
      request({
        mode: 'autoplay',
        seeds: req.seed ? [songKey(req.seed.title, req.seed.artist)] : [],
        radio,
        locals: filesNear(req.seed, req.offline),
        exclude: req.exclude.map((n) => songKey(n.title, n.artist)),
        available: req.offline ? await offlineVideoIds() : undefined,
        offline: req.offline,
        limit: req.limit,
      }),
    ),
  );
}

// --- Home ----------------------------------------------------------------------

/** Kept until Taste learns something, so Home doesn't reshuffle on every read. */
let homeCache: Promise<TasteHome> | null = null;

export function home(): Promise<TasteHome> {
  if (!learning())
    return Promise.resolve({ because: null, moreLike: null, mixes: [] });
  return (homeCache ??= buildHome().catch((error: unknown) => {
    homeCache = null;
    throw error;
  }));
}

/** A row isn't about a song that had one within this long, unless it is the latest again. */
const BECAUSE_REST_MS = 24 * 60 * 60 * 1000;

/**
 * The song Because you played is about: the last one finished. One that had
 * a row in the past day is passed over (it would be the same row again),
 * except the row showing now.
 */
function becauseSeed(t: Taste, now: number): TasteSong | null {
  const memory = state().get('because');
  const used = memory.used.filter((u) => now - u.at < BECAUSE_REST_MS);
  const skip = used.map((u) => u.key).filter((k) => k !== memory.current);
  const seed = t.becauseSeed(Math.floor(now / 1000), skip);
  if (seed && seed.key !== memory.current) {
    if (memory.current) used.push({ key: memory.current, at: now });
    state().set('because', { current: seed.key, used: used.slice(-50) });
  }
  return seed;
}

async function buildHome(): Promise<TasteHome> {
  const t = taste();
  const now = nowS();
  const day = Math.floor(now / 86_400);
  let because: TasteHome['because'] = null;
  const seedSong = becauseSeed(t, Date.now());
  const seed = seedSong && toPlayed(seedSong);
  const shown: string[] = [];
  if (seedSong && seed) {
    const radio = await radioFor(seed).catch(() => []);
    const songs = picks(
      t.next(
        request({
          mode: 'because',
          seeds: [seedSong.key],
          radio,
          locals: filesNear(seed, false),
          limit: 12,
          seed: day,
        }),
      ),
    );
    if (songs.length >= 4) {
      because = { seed, songs };
      shown.push(...songs.map((p) => songKey(p.song.title, p.song.artist)));
    }
  }
  let moreLike: TasteHome['moreLike'] = null;
  const like = t.moreLike(now, seedSong?.key);
  const likeSeed = like && toPlayed(like.seed);
  if (like && likeSeed) {
    const radio = await radioFor(likeSeed).catch(() => []);
    const songs = picks(
      t.next(
        request({
          mode: 'because',
          seeds: [like.seed.key],
          radio,
          locals: filesNear(likeSeed, false),
          exclude: [...shown, ...(seedSong ? [seedSong.key] : [])],
          limit: 12,
          seed: day + 1,
        }),
      ),
    );
    if (songs.length >= 4)
      moreLike = { artist: primaryArtist(like.artist), seed: likeSeed, songs };
  }
  return { because, moreLike, mixes: mixCards(t, now) };
}

/**
 * Today's mixes. Taste's groups move as the listener plays, so the mixes it
 * offers are kept for the day: one shown this morning still opens tonight,
 * and new ones join up to six (`keepTodaysMixes`).
 */
function todaysMixes(t: Taste, now: number): SavedMixes {
  const fresh: SavedMix[] = t.mixes(now).map((m) => ({
    id: m.id,
    name: m.name,
    artists: m.artists,
    members: m.members,
    seeds: m.seeds,
    covers: m.covers,
  }));
  const before = readSavedMixes(state().get('mixes'));
  const today = keepTodaysMixes(before, fresh, Math.floor(now / 86_400));
  if (JSON.stringify(today) !== JSON.stringify(before))
    state().set('mixes', today);
  return today;
}

const toCard = (m: SavedMix): TasteMixCard => ({
  id: m.id,
  title: m.name,
  artists: [...new Set(m.artists.map(primaryArtist))],
  artworks: m.covers
    .map((s) => toPlayed(s)?.artwork)
    .filter((a): a is string => !!a)
    .slice(0, 4),
});

function mixCards(t: Taste, now: number): TasteMixCard[] {
  return todaysMixes(t, now).mixes.map(toCard);
}

/** Today's page for each mix, keyed by mix, day and Refresh presses. */
const mixPages = new Map<string, Promise<TasteMixPage | null>>();
const refreshes = new Map<number, number>();

/** A mix's page: its songs for today, or a fresh draw after Refresh. */
export function mixPage(
  id: number,
  refresh = false,
): Promise<TasteMixPage | null> {
  if (!learning()) return Promise.resolve(null);
  const day = Math.floor(nowS() / 86_400);
  if (refresh) refreshes.set(id, (refreshes.get(id) ?? 0) + 1);
  const draw = refreshes.get(id) ?? 0;
  const key = `${id}:${day}:${draw}`;
  let page = mixPages.get(key);
  if (!page) {
    // Only a page with songs is kept: a miss or a failure is tried again.
    page = buildMix(id, day * 1_000 + draw).then(
      (built) => {
        if (!built || built.songs.length === 0) mixPages.delete(key);
        return built;
      },
      (error: unknown) => {
        mixPages.delete(key);
        throw error;
      },
    );
    mixPages.set(key, page);
    // Only today's pages are kept.
    for (const k of mixPages.keys())
      if (!k.includes(`:${day}:`)) mixPages.delete(k);
  }
  return page;
}

async function buildMix(
  id: number,
  seed: number,
): Promise<TasteMixPage | null> {
  const t = taste();
  const now = nowS();
  const found = findMix(todaysMixes(t, now), id);
  if (!found) return null;
  const seeds = found.seeds.map(toPlayed).filter((s): s is PlayedSong => !!s);
  const radio = (
    await Promise.all(seeds.map((s) => radioFor(s).catch(() => [])))
  ).flat();
  const songs = picks(t.mixSongs(found.members, radio, now, seed));
  return {
    ...toCard(found),
    songs,
    durationMs: songs.reduce((sum, p) => sum + p.song.durationMs, 0),
    newCount: songs.filter((p) => p.isNew).length,
  };
}

/** Never-played files, best for this listener first (Discovery Station). */
export function discover(limit: number): LocalTrack[] {
  let files: LocalTrack[] = [];
  try {
    files = lib().station('discovery', null, 500);
  } catch {
    return [];
  }
  if (!learning()) return files.slice(0, limit);
  const byId = new Map(files.map((f) => [f.id, f]));
  const ranked = taste().next(
    request({ mode: 'discover', locals: files.map(fromFile), limit }),
  );
  return ranked
    .map((p) => byId.get(p.song.id))
    .filter((f): f is LocalTrack => !!f);
}

// --- Not for me ----------------------------------------------------------------

export function block(req: TasteBlockRequest): TasteBlocked {
  const key =
    req.kind === 'artist'
      ? artistKey(req.artist)
      : songKey(req.title, req.artist);
  taste().block(req.kind, key, nowS());
  if (req.kind === 'artist')
    state().set(
      'mixes',
      dropMixesOf(readSavedMixes(state().get('mixes')), key),
    );
  mixPages.clear();
  changed();
  return {
    kind: req.kind,
    key,
    name: req.kind === 'artist' ? req.artist : `${req.title} · ${req.artist}`,
  };
}

export function unblock(req: TasteUnblockRequest): void {
  taste().unblock(req.kind, req.key);
  changed();
}

export function blocked(): TasteBlocked[] {
  return taste()
    .blocked()
    .map((b) => ({
      kind: b.kind === 'artist' ? 'artist' : 'song',
      key: b.key,
      name: b.name,
    }));
}

export function stats(): TasteStats {
  const t = taste();
  const s = t.stats();
  return {
    recovered: t.recovered,
    listens: s.listens,
    songs: s.songs,
    artists: s.artists,
  };
}

export function clear(): void {
  taste().clear();
  state().set('mixes', null);
  mixPages.clear();
  changed();
}

// --- Queue ---------------------------------------------------------------------

export function shuffle(req: TasteShuffleRequest): number[] {
  return taste().shuffle(
    req.songs.map((n) => ({
      key: songKey(n.title, n.artist),
      artistKey: artistKey(n.artist),
    })),
    nowS(),
    req.seed,
  );
}

export function keepQueued(req: TasteKeepRequest): boolean[] {
  if (!learning()) return req.songs.map(() => true);
  return taste().keepQueued(
    req.songs.map((n) => songKey(n.title, n.artist)),
    nowS(),
  );
}

// --- Listen together -----------------------------------------------------------

/** Learns from what the party showed: who started a song, who skipped one. */
export function onPartySession(
  before: PartySession,
  after: PartySession,
): void {
  if (!opened && !learning()) return;
  if (before.code && !after.code) {
    opened?.partyEnd();
    return;
  }
  if (!after.code || !learning()) return;
  for (const s of partySignals(
    before.code === after.code ? before.playback : null,
    after.playback,
  ))
    try {
      taste().partySignal(s.memberId, fromPartyTrack(s.track), s.signal);
    } catch {
      // A member id that doesn't fit is passed over.
    }
}

/** A reaction says how its sender feels about the song playing. */
export function onPartyReaction(
  reaction: PartyReaction,
  session: PartySession,
): void {
  const track = session.playback.track;
  if (!session.code || !track || !learning()) return;
  try {
    taste().partySignal(
      reaction.memberId,
      fromPartyTrack(track),
      `reaction:${reaction.reaction}`,
    );
  } catch {
    // Passed over, as above.
  }
}

/** The party's next songs, fairly for everyone in the room. */
async function partyNext(
  req: TasteNextRequest,
  party: PartySession,
): Promise<TastePick[]> {
  const t = taste();
  const present = party.members.filter((m) => m.connected);
  const names = new Map(present.map((m) => [m.memberId, m.displayName]));
  const own = party.you?.memberId ?? null;
  const seedKey = t.partySeed(present.map((m) => m.memberId));
  const fromSeed = seedKey ? t.song(seedKey) : null;
  const seed = (fromSeed && toPlayed(fromSeed)) ?? req.seed;
  const radio =
    seed && !req.offline ? await radioFor(seed).catch(() => []) : [];
  const chosen = t.partyPick({
    members: present.map((m) => ({ id: m.memberId, own: m.memberId === own })),
    radio,
    exclude: req.exclude.map((n) => songKey(n.title, n.artist)),
    limit: req.limit,
    now: nowS(),
  });
  return chosen
    .map((p): TastePick | null => {
      const song = toPlayed(p.song);
      if (!song) return null;
      const who = p.forMember
        ? p.forMember === own
          ? 'you'
          : (names.get(p.forMember) ?? null)
        : null;
      return {
        song,
        reason: 'party',
        about: null,
        isNew: false,
        forMember: who,
      };
    })
    .filter((p): p is TastePick => !!p);
}
