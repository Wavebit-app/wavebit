/** What a suggestion's line in the queue says. Pure, so it can be tested. */
import type { Playable } from './player';

type Suggested = NonNullable<Playable['suggested']>;

function partOfDay(hour: number): string {
  if (hour >= 5 && hour < 12) return 'in the morning';
  if (hour >= 12 && hour < 17) return 'in the afternoon';
  if (hour >= 17 && hour < 21) return 'in the evening';
  return 'at night';
}

export function reasonText(
  suggested: Suggested,
  artist: string,
  hour: number,
): string {
  const { reason } = suggested;
  // A file with no artist tag names nobody worth repeating.
  const about =
    suggested.about && !/^unknown artist$/i.test(suggested.about.trim())
      ? suggested.about
      : null;
  const line = (() => {
    switch (reason) {
      case 'because':
        return about ? `Because you played ${about}` : 'Like what you played';
      case 'artist':
        return `You like ${about ?? artist}`;
      case 'time':
        return `You play ${about ?? artist} ${partOfDay(hour)}`;
      case 'rediscover':
        return 'One you loved, back again';
      case 'new':
        return about ? `New to you, like ${about}` : 'New to you';
      case 'library':
        return 'From your library';
      case 'party':
        return suggested.forMember
          ? `For ${suggested.forMember}`
          : 'For everyone';
    }
  })();
  return suggested.smart ? `Suggested · ${line}` : line;
}
