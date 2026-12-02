/** How songs are named and carried between the app and Taste. Pure, so it can be tested. */
import type { TasteSong } from '../../../native/index';
import { forLyricsSearch, primaryArtist } from '../../shared/lrc.ts';
import type { LocalTrack, PlayedSong } from '../../shared/schemas/library.ts';
import type { PartyPlayback, PartyTrack } from '../../shared/schemas/party.ts';
import type { YtRadioSong } from '../../shared/schemas/youtube.ts';

const FILE_ID = /^[0-9a-f]{16}$/;
const VIDEO_ID = /^[\w-]{11}$/;
const SPOTIFY_ID = /^spotify:track:[A-Za-z0-9]{22}$/;

const fold = (text: string) =>
  text.normalize('NFKC').toLowerCase().replace(/\s+/g, ' ').trim();

/** One artist however credited: "Aster, Mirela" and "Aster - Topic" are both "aster". */
export const artistKey = (artist: string) => fold(primaryArtist(artist));

/**
 * One song however it reached the listener: a file, its stream, its music
 * video ("(Official Video)") and its Spotify entry share a key.
 */
export const songKey = (title: string, artist: string) =>
  `${fold(forLyricsSearch(title))}\n${artistKey(artist)}`;

export function fromPlayed(song: PlayedSong): TasteSong {
  return {
    key: songKey(song.title, song.artist),
    id: song.id,
    title: song.title,
    artist: song.artist,
    artistKey: artistKey(song.artist),
    album: song.album,
    albumKey: song.albumKey ?? undefined,
    artwork: song.artwork ?? undefined,
    durationMs: Math.max(0, Math.round(song.durationMs)),
    videoId: song.videoId ?? undefined,
    isFile: FILE_ID.test(song.id),
  };
}

export function fromRadio(song: YtRadioSong): TasteSong {
  return {
    key: songKey(song.title, song.artists),
    id: `youtube:${song.videoId}`,
    title: song.title,
    artist: song.artists,
    artistKey: artistKey(song.artists),
    album: '',
    artwork: song.imageUrl?.startsWith('https://') ? song.imageUrl : undefined,
    durationMs: Math.max(0, Math.round(song.durationMs)),
    videoId: song.videoId,
    isFile: false,
  };
}

export function fromFile(track: LocalTrack): TasteSong {
  return {
    key: songKey(track.title, track.artist),
    id: track.id,
    title: track.title,
    artist: track.artist,
    artistKey: artistKey(track.artist),
    album: track.album,
    albumKey: track.album ? track.albumKey : undefined,
    artwork: track.hasArt ? `media://art/${track.albumKey}` : undefined,
    durationMs: track.durationMs,
    isFile: true,
  };
}

export function fromPartyTrack(track: PartyTrack): TasteSong {
  return {
    key: songKey(track.title, track.artist),
    id: `youtube:${track.videoId}`,
    title: track.title,
    artist: track.artist,
    artistKey: artistKey(track.artist),
    album: '',
    artwork: track.thumbnailUrl ?? undefined,
    durationMs: Math.max(0, track.durationMs ?? 0),
    videoId: track.videoId,
    isFile: false,
  };
}

/**
 * Back to a song the player can play. Anything Taste holds that doesn't fit
 * a played song's shape is dropped (it came from storage, so it is checked).
 */
export function toPlayed(song: TasteSong): PlayedSong | null {
  const videoId =
    song.videoId && VIDEO_ID.test(song.videoId) ? song.videoId : null;
  const isFile = FILE_ID.test(song.id);
  const spotify = SPOTIFY_ID.test(song.id);
  const id =
    isFile || spotify || song.id === `youtube:${videoId}`
      ? song.id
      : videoId
        ? `youtube:${videoId}`
        : null;
  if (!id || !song.title) return null;
  const artwork =
    song.artwork &&
    /^(?:https:\/\/|media:\/\/art\/)/.test(song.artwork) &&
    song.artwork.length <= 2048
      ? song.artwork
      : null;
  return {
    id,
    title: song.title.slice(0, 500),
    artist: song.artist.slice(0, 500),
    album: song.album.slice(0, 500),
    albumKey:
      song.albumKey && FILE_ID.test(song.albumKey) ? song.albumKey : null,
    artwork,
    durationMs: Math.min(Math.max(0, song.durationMs), 24 * 60 * 60 * 1000),
    spotifyUri: spotify ? song.id : null,
    videoId,
    // A Spotify song with no video yet is found on YouTube Music when it plays.
    match:
      spotify && !videoId
        ? {
            title: song.title.slice(0, 300),
            artists: song.artist ? [song.artist.slice(0, 200)] : [],
            durationMs: Math.min(
              Math.max(0, song.durationMs),
              24 * 60 * 60 * 1000,
            ),
          }
        : null,
  };
}

/** The listener's local hour and whether it is a weekend, for Taste's clock. */
export function clockOf(now: Date): { hour: number; weekend: boolean } {
  const day = now.getDay();
  return { hour: now.getHours(), weekend: day === 0 || day === 6 };
}

/** Shorter than this, a song the party moved on from was skipped. */
const SKIP_UNDER_MS = 30_000;

export interface PartySignal {
  memberId: string;
  track: PartyTrack;
  signal: 'started' | 'skipped';
}

/**
 * What a change in the party's playback says about its members: who started
 * the new song (unless AutoPlay did), and who skipped the old one, if it was
 * left early by someone pressing on.
 */
export function partySignals(
  before: PartyPlayback | null,
  after: PartyPlayback,
): PartySignal[] {
  const out: PartySignal[] = [];
  const was = before?.track;
  const now = after.track;
  if (!now || (was && was.videoId === now.videoId)) return out;
  const by = after.startedBy;
  if (!by) return out;
  if (!now.fromAutoplay)
    out.push({ memberId: by, track: now, signal: 'started' });
  if (was && before) {
    const heard = before.isPlaying
      ? before.positionMs + Math.max(0, after.anchorMs - before.anchorMs)
      : before.positionMs;
    if (heard >= 0 && heard < SKIP_UNDER_MS)
      out.push({ memberId: by, track: was, signal: 'skipped' });
  }
  return out;
}
