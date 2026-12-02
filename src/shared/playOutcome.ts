/** How a listen ended, from why the player moved on. Pure, so it can be tested. */
import type { TasteOutcome } from './schemas/taste';

/**
 * Why the player left a song: it `ended` (or crossfaded out), the listener
 * pressed Next or Previous or picked another song (`skip`), started something
 * else entirely (`jump`), it couldn't play (`failed`), or the connection went
 * (`offline`).
 */
export type LeaveReason = 'ended' | 'skip' | 'jump' | 'failed' | 'offline';

export const EARLY_SKIP_MS = 30_000;
/** Heard this far, a song counts as finished even if left before its end. */
export const FINISHED_SHARE = 0.8;

export interface LeftSong {
  reason: LeaveReason;
  /** Time actually heard. */
  heardMs: number;
  /** Where it was when left. */
  positionMs: number;
  lengthMs: number;
  /** Crossed the play count (listenSampler.tick). */
  counted: boolean;
}

/**
 * What a listen says about the song, or null when it says nothing: offline,
 * a new list started over it, or a song that never really played.
 */
export function playOutcome(left: LeftSong): TasteOutcome | null {
  const { reason, heardMs, positionMs, lengthMs, counted } = left;
  if (reason === 'offline') return null;
  if (reason === 'failed') return 'failed';
  if (heardMs < 1_000) return null;
  const nearEnd = lengthMs > 0 && positionMs >= lengthMs * FINISHED_SHARE;
  if (reason === 'ended' || nearEnd) return 'finished';
  if (counted) return 'played';
  if (reason === 'skip')
    return heardMs < EARLY_SKIP_MS ? 'skipped_early' : 'skipped_late';
  return null;
}
