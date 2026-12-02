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
}

let opened: Taste | null = null;
let stateStore: Store<TasteState> | null = null;
const state = () =>
  (stateStore ??= new Store<TasteState>({
    name: 'taste',
    defaults: { imported: false },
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
  if (!learning()) return Promise.resolve({ because: null, mixes: [] });
  return (homeCache ??= buildHome().catch((error: unknown) => {
    homeCache = null;
    throw error;
  }));
}

async function buildHome(): Promise<TasteHome> {
  const t = taste();
  const now = nowS();
  const day = Math.floor(now / 86_400);
  let because: TasteHome['because'] = null;
  const seedSong = t.becauseSeed(now, []);
  const seed = seedSong && toPlayed(seedSong);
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
    if (songs.length >= 4) because = { seed, songs };
  }
  const mixes: TasteMixCard[] = t.mixes(now).map((m, i) => ({
    id: m.id,
    title: `Mix ${i + 1}`,
    artists: [...new Set(m.artists.map(primaryArtist))],
    artworks: m.seeds
      .map((s) => toPlayed(s)?.artwork)
      .filter((a): a is string => !!a)
      .slice(0, 4),
  }));
  return { because, mixes };
}

/** A mix's songs: its favourites, their radio and its files, for today. */
export async function mix(id: number): Promise<TastePick[]> {
  if (!learning()) return [];
  const t = taste();
  const now = nowS();
  const found = t.mixes(now).find((m) => m.id === id);
  if (!found) return [];
  const seeds = found.seeds.map(toPlayed).filter((s): s is PlayedSong => !!s);
  const radio = (
    await Promise.all(seeds.slice(0, 2).map((s) => radioFor(s).catch(() => [])))
  ).flat();
  return picks(
    t.next(
      request({
        mode: 'mix',
        mix: id,
        seeds: found.seeds.map((s) => s.key),
        radio,
        locals: seeds.flatMap((s) => filesNear(s, false)),
        limit: 30,
        seed: Math.floor(now / 86_400),
      }),
    ),
  );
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
  const s = taste().stats();
  return { listens: s.listens, songs: s.songs, artists: s.artists };
}

export function clear(): void {
  taste().clear();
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
