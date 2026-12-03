import { toast } from '@heroui/react';
import { Play } from 'lucide-react';
import type { TasteMixCard } from '../../../shared/schemas/taste';
import { nav } from '../../app/router';
import { Artwork } from '../../design/Artwork';
import { menuOn } from '../../design/ContextMenu';
import { WaveGlyph } from '../../design/WaveIcons';
import { stationMenu } from '../menus/menus';
import { fromPick, player } from '../player/player';

/** Plays a mix from its first song: today's draw, as its page shows it. */
export async function playMix(
  mix: { id: number; title: string },
  shuffle = false,
) {
  try {
    const page = await window.wavebit.taste.mix(mix.id);
    const songs = page?.songs.map((p) => fromPick(p)) ?? [];
    if (songs.length === 0) toast(`${mix.title} has nothing to play yet`);
    else if (shuffle) player.shuffleList(songs, mix.title);
    else player.playList(songs, 0, mix.title);
  } catch {
    toast(`Couldn’t load ${mix.title}`);
  }
}

/** Four covers in a square; a waveform tile stands in for a missing one. */
export function MixMosaic({
  mix,
  className = '',
}: {
  mix: TasteMixCard;
  className?: string;
}) {
  return (
    <span
      className={`grid aspect-square grid-cols-2 overflow-hidden bg-sunken ${className}`}
    >
      {[0, 1, 2, 3].map((i) => (
        <Artwork
          key={i}
          src={mix.artworks[i] ?? null}
          seed={`${mix.title}${i}`}
          rounded="rounded-none"
          className="aspect-square h-full w-full"
        />
      ))}
    </span>
  );
}

/**
 * DESIGN.md › Home › Made for you: the card opens the mix's page; the round
 * Play on its cover (on hover or focus) plays it from there.
 */
export function MixCard({ mix }: { mix: TasteMixCard }) {
  const names = mix.artists.slice(0, 3).join(', ');
  return (
    <div
      className="group relative flex min-w-0 flex-col gap-2"
      onContextMenu={menuOn(() =>
        stationMenu(mix.title, () => void playMix(mix)),
      )}
    >
      <button
        type="button"
        onClick={() => nav.go({ name: 'mix', id: mix.id })}
        aria-label={`Open ${mix.title}: ${names}`}
        className="flex min-w-0 flex-col gap-2 rounded-lg text-left"
      >
        <span className="relative block overflow-hidden rounded-lg">
          <MixMosaic mix={mix} className="w-full" />
          <span
            aria-hidden
            className="absolute inset-0 bg-[linear-gradient(to_bottom,transparent_45%,rgba(0,0,0,0.72))]"
          />
          <span className="absolute top-2.5 left-2.5 inline-flex items-center gap-1 rounded-full bg-black/45 px-2 py-0.5 text-[0.6875rem] font-semibold tracking-[0.06em] text-white uppercase">
            <WaveGlyph size={12} />
            Mix
          </span>
          <span className="absolute right-3 bottom-2.5 left-3 line-clamp-2 text-base leading-tight font-bold text-white">
            {mix.title}
          </span>
        </span>
        <span className="flex min-w-0 flex-col">
          <span className="line-clamp-2 text-[0.8667rem] text-muted">
            {names}
            {mix.artists.length > 0 && ' and more'}
          </span>
          <span className="text-xs text-faint">New today</span>
        </span>
      </button>
      <button
        type="button"
        onClick={() => void playMix(mix)}
        aria-label={`Play ${mix.title}`}
        className="absolute top-[calc(100%-5.75rem)] right-2.5 grid size-10 place-items-center rounded-full bg-accent text-[var(--accent-foreground)] opacity-0 shadow-lg transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
      >
        <Play size={18} fill="currentColor" aria-hidden />
      </button>
    </div>
  );
}
