import type { ConnectionState } from '../../shared/schemas/connection';

/**
 * DESIGN.md › Offline banner: what the strip above the player says, from the
 * Rust checker's state. Pure, so the timings are tested.
 */

/** A check that settles quickly never shows. */
export const CHECKING_AFTER_MS = 2_000;
/** "Back online" stays this long, then the banner goes. */
export const BACK_FOR_MS = 3_000;

export type BannerKind = 'checking' | 'offline' | 'limited' | 'back';

export interface Banner {
  kind: BannerKind;
  title: string;
  line: string;
  /** Try again is offered. */
  retry: boolean;
}

/** "· for 4 min", from a minute on; hours past 90 minutes. */
export function forHow(ms: number): string {
  const min = Math.floor(ms / 60_000);
  if (min < 1) return '';
  if (min < 90) return ` · for ${min} min`;
  const h = Math.floor(min / 60);
  return ` · for ${h} hour${h === 1 ? '' : 's'}`;
}

/**
 * The banner for `state` at `now`, or null for none. `hidden` is the
 * listener's ×: it holds until the connection is back, so the next drop
 * shows again.
 */
export function bannerFor(
  state: ConnectionState,
  now: number,
  hidden: boolean,
): Banner | null {
  const age = Math.max(0, now - state.since);
  switch (state.state) {
    case 'online':
      return state.back && age < BACK_FOR_MS
        ? {
            kind: 'back',
            title: 'Back online',
            line: 'Streams and suggestions are back.',
            retry: false,
          }
        : null;
    case 'checking':
      return hidden || age < CHECKING_AFTER_MS
        ? null
        : {
            kind: 'checking',
            title: 'Checking your connection…',
            line: 'What’s playing carries on.',
            retry: false,
          };
    case 'offline':
      return hidden
        ? null
        : {
            kind: 'offline',
            title: `You’re offline${forHow(age)}`,
            line: 'Your files, downloads and offline songs still play.',
            retry: true,
          };
    case 'limited':
      return hidden
        ? null
        : {
            kind: 'limited',
            title: 'This network wants you to sign in',
            line: 'Open your browser to sign in; files still play.',
            retry: true,
          };
  }
}

/** When the banner next changes on its own, so the page wakes only then. */
export function nextChangeIn(
  state: ConnectionState,
  now: number,
): number | null {
  const age = Math.max(0, now - state.since);
  if (state.state === 'online')
    return state.back && age < BACK_FOR_MS ? BACK_FOR_MS - age : null;
  if (state.state === 'checking')
    return age < CHECKING_AFTER_MS ? CHECKING_AFTER_MS - age : null;
  if (state.state === 'offline') return 60_000 - (age % 60_000);
  return null;
}
