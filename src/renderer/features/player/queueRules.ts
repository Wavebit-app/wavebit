/** How the queue changes when a Play next song starts, and which song AutoPlay grows from. Pure, so it can be tested. */

export interface QueuePlace<T> {
  queue: T[];
  index: number;
  /** Play order while shuffling: indices into `queue`. */
  order: number[];
  /** Where AutoPlay's songs start in `queue`, or null. */
  autoplayStart: number | null;
}

/**
 * A Play next song that starts joins the list right after the current song
 * and becomes the current one, so everything that asks "what is playing"
 * (the bar, Now playing, listening, Discord, the tray) gets it right, and
 * Previous goes back to the song before it.
 */
export function startAdded<T>(place: QueuePlace<T>, track: T): QueuePlace<T> {
  const at = place.index + 1;
  const queue = [...place.queue.slice(0, at), track, ...place.queue.slice(at)];
  const shifted = place.order.map((i) => (i >= at ? i + 1 : i));
  const after = shifted.indexOf(place.index) + 1;
  const order = [...shifted.slice(0, after), at, ...shifted.slice(after)];
  const start = place.autoplayStart;
  return {
    queue,
    index: at,
    order,
    autoplayStart: start !== null && start >= at ? start + 1 : start,
  };
}

/**
 * The song AutoPlay's next songs grow from: the last one the listener
 * actually kept (it counted as played) while it is still in the queue, else
 * the last song queued. A seed already asked is passed over, so a run of
 * skips still moves on.
 */
export function autoplaySeed<T>(
  lastKept: T | null,
  queue: readonly T[],
  key: (track: T) => string,
  asked: ReadonlySet<string>,
): T | null {
  const tail = queue.at(-1) ?? null;
  const kept =
    lastKept && queue.some((t) => key(t) === key(lastKept)) ? lastKept : null;
  for (const seed of [kept, tail])
    if (seed && !asked.has(key(seed))) return seed;
  return null;
}
