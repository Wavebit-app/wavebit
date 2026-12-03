import { z } from 'zod';
import { PlayedSongSchema, type PlayedSong } from './library';

/** How a listen ended (shared/playOutcome.ts decides it). */
export const TasteOutcomeSchema = z.enum([
  'finished',
  'played',
  'skipped_late',
  'skipped_early',
  'failed',
]);
export type TasteOutcome = z.infer<typeof TasteOutcomeSchema>;

/** Who chose the song: the listener, Taste (AutoPlay, a mix), or the party. */
export const TasteSourceSchema = z.enum(['listener', 'taste', 'party']);
export type TasteSource = z.infer<typeof TasteSourceSchema>;

export const TastePlayedSchema = z
  .object({
    song: PlayedSongSchema,
    outcome: TasteOutcomeSchema,
    source: TasteSourceSchema,
  })
  .strict();
export type TastePlayed = z.infer<typeof TastePlayedSchema>;

/** A song named by its title and artist, which is all Taste needs to know it. */
export const TasteNameSchema = z
  .object({ title: z.string().max(500), artist: z.string().max(500) })
  .strict();
export type TasteName = z.infer<typeof TasteNameSchema>;

export const TasteNextSchema = z
  .object({
    /** The song to grow from: the last one kept. */
    seed: PlayedSongSchema.nullable(),
    /** Already queued or heard this session. */
    exclude: z.array(TasteNameSchema).max(1_000),
    offline: z.boolean(),
    limit: z.number().int().min(1).max(30),
  })
  .strict();
export type TasteNextRequest = z.infer<typeof TasteNextSchema>;

export const TasteBlockSchema = z
  .object({
    kind: z.enum(['song', 'artist']),
    title: z.string().max(500),
    artist: z.string().max(500),
  })
  .strict();
export type TasteBlockRequest = z.infer<typeof TasteBlockSchema>;

export const TasteUnblockSchema = z
  .object({ kind: z.enum(['song', 'artist']), key: z.string().max(1_100) })
  .strict();
export type TasteUnblockRequest = z.infer<typeof TasteUnblockSchema>;

export const TasteShuffleSchema = z
  .object({
    songs: z.array(TasteNameSchema).max(10_000),
    seed: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER),
  })
  .strict();
export type TasteShuffleRequest = z.infer<typeof TasteShuffleSchema>;

export const TasteKeepSchema = z
  .object({ songs: z.array(TasteNameSchema).max(500) })
  .strict();
export type TasteKeepRequest = z.infer<typeof TasteKeepSchema>;

export const TasteMixSchema = z
  .object({
    id: z
      .number()
      .int()
      .min(0)
      .max(2 ** 32 - 1),
    /** Refresh: draw the mix again instead of today's. */
    refresh: z.boolean().optional(),
  })
  .strict();

/** Why a suggestion is there, for its line in the queue. */
export type TasteReason =
  | 'because'
  | 'artist'
  | 'time'
  | 'rediscover'
  | 'new'
  | 'library'
  | 'party';

/** A suggestion: a song ready to play, and why. */
export interface TastePick {
  song: PlayedSong;
  reason: TasteReason;
  /** The song or artist the reason names. */
  about: string | null;
  isNew: boolean;
  /** In a party: the member it is mostly for, by name. */
  forMember: string | null;
}

export interface TasteMixCard {
  /** Lasting while its anchor artist leads it. */
  id: number;
  /** "<anchor artist> Mix". */
  title: string;
  artists: string[];
  /** Up to four covers for the card's mosaic. */
  artworks: string[];
}

/** A mix's own page. */
export interface TasteMixPage extends TasteMixCard {
  songs: TastePick[];
  durationMs: number;
  /** Songs new to the listener. */
  newCount: number;
}

/** Home's shelves from Taste. */
export interface TasteHome {
  /** About the last song finished. */
  because: { seed: PlayedSong; songs: TastePick[] } | null;
  /** About the artist played most this week. */
  moreLike: { artist: string; seed: PlayedSong; songs: TastePick[] } | null;
  mixes: TasteMixCard[];
}

export interface TasteBlocked {
  kind: 'song' | 'artist';
  key: string;
  name: string;
}

export interface TasteStats {
  /** taste.db was damaged this launch; Taste started fresh (its file was kept aside). */
  recovered: boolean;
  listens: number;
  songs: number;
  artists: number;
}

export interface TastePlayedResult {
  /** Two suggestions skipped in a row: drop the rest and start again. */
  reseed: boolean;
}
