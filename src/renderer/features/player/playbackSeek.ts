const EMBED_SEEK_HOLD_MS = 3_000;
const EMBED_SEEK_TOLERANCE = 0.75;

/** The requested position holds until the current source has reached it. */
export class PlaybackSeek {
  target: number | null = null;
  #embedUntil = 0;
  #lastSample: { position: number; at: number } | null = null;

  request(position: number): void {
    this.target = position;
    this.#embedUntil = 0;
    this.#lastSample = null;
  }

  sentToEmbed(now: number): void {
    this.#embedUntil = now + EMBED_SEEK_HOLD_MS;
  }

  acceptEmbed(position: number, now: number, rate: number): boolean {
    if (!Number.isFinite(position) || position < 0) return false;
    if (this.target !== null && this.#embedUntil === 0) return false;
    if (now < this.#embedUntil) {
      if (this.target !== null) {
        if (Math.abs(position - this.target) > EMBED_SEEK_TOLERANCE)
          return false;
      } else if (this.#lastSample) {
        const elapsed = (now - this.#lastSample.at) / 1000;
        const change = position - this.#lastSample.position;
        if (
          change < -EMBED_SEEK_TOLERANCE ||
          change > Math.max(1, rate) * elapsed + EMBED_SEEK_TOLERANCE
        )
          return false;
      }
    }
    this.target = null;
    this.#lastSample = { position, at: now };
    return true;
  }

  acceptDeck(): void {
    this.target = null;
  }
}

export function seekPosition(seconds: number, duration: number): number {
  if (!Number.isFinite(seconds)) return 0;
  const end = Number.isFinite(duration) && duration > 0 ? duration : Infinity;
  return Math.max(0, Math.min(end, seconds));
}

/** Ignore end messages while restarting or while the current video is far from its end. */
export function embedReachedEnd(
  pending: boolean,
  position: number,
  duration: number,
): boolean {
  return (
    !pending &&
    position > 0 &&
    (duration <= 0 || duration - position <= Math.min(2, duration / 4))
  );
}
