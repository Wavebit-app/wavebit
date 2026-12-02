import { Sparkles, UserRound, Users } from 'lucide-react';
import type { Playable } from './player';
import { reasonText } from './reasonText';

/**
 * Why Taste put a song in the queue, under its artist: 12px `muted`, with a
 * Sparkles icon (or, in a party, who it is for) in `accent`.
 */
export function SuggestionLine({ track }: { track: Playable }) {
  const suggested = track.suggested;
  if (!suggested) return null;
  const Icon =
    suggested.reason !== 'party'
      ? Sparkles
      : suggested.forMember
        ? UserRound
        : Users;
  return (
    <span className="flex min-w-0 items-center gap-1 text-xs text-muted">
      <Icon size={12} aria-hidden className="shrink-0 text-accent" />
      <span className="truncate">
        {reasonText(suggested, track.artist, new Date().getHours())}
      </span>
    </span>
  );
}
