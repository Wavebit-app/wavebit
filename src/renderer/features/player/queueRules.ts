/** How the queue changes: a Play next song starting, songs taken out, smart shuffle, and what AutoPlay grows from. Pure, so it can be tested. */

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

/**
 * The queue without some of its songs (indices into `queue`, none of them the
 * one playing): play order and AutoPlay's section close up around the gaps.
 */
export function dropFrom<T>(
  place: QueuePlace<T>,
  drop: ReadonlySet<number>,
): QueuePlace<T> {
  const before = (i: number) => [...drop].filter((d) => d < i).length;
  const queue = place.queue.filter((_, i) => !drop.has(i));
  const order = place.order
    .filter((i) => !drop.has(i))
    .map((i) => i - before(i));
  const start = place.autoplayStart;
  const moved = start === null ? null : start - before(start);
  return {
    queue,
    index: place.index - before(place.index),
    order,
    autoplayStart: moved === null || moved >= queue.length ? null : moved,
  };
}

/**
 * Smart shuffle's play order: the list's songs still to come, with one
 * suggestion after every `every` of them (Spotify's Smart Shuffle).
 */
export function smartOrder(
  rest: readonly number[],
  suggestions: readonly number[],
  every = 3,
): number[] {
  const out: number[] = [];
  let s = 0;
  rest.forEach((i, n) => {
    out.push(i);
    if ((n + 1) % every === 0 && s < suggestions.length)
      out.push(suggestions[s++]!);
  });
  return out;
}
