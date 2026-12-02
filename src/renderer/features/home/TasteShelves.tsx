import { toast } from '@heroui/react';
import type { TasteMixCard } from '../../../shared/schemas/taste';
import { Artwork } from '../../design/Artwork';
import { menuOn } from '../../design/ContextMenu';
import { Shelf } from '../../design/Shelf';
import { cachedArt } from '../../lib/format';
import { useSettings, useTasteHome } from '../../lib/queries';
import { stationMenu } from '../menus/menus';
import { TrackCell } from '../library/Tiles';
import { fromPick, player } from '../player/player';

/** Plays a mix as a station: today's songs from its group of artists. */
async function playMix(mix: TasteMixCard) {
  try {
    const picks = await window.wavebit.taste.mix(mix.id);
    if (picks.length === 0) toast(`${mix.title} has nothing to play yet`);
    else
      player.playList(
        picks.map((p) => fromPick(p)),
        0,
        mix.title,
      );
  } catch {
    toast(`Couldn’t load ${mix.title}`);
  }
}

/** Four covers from the mix in a square; a flat cell stands in for a missing one. */
function Mosaic({ artworks }: { artworks: string[] }) {
  const cells = [0, 1, 2, 3].map((i) => artworks[i] ?? null);
  return (
    <span className="grid aspect-square w-full grid-cols-2 overflow-hidden rounded-md bg-sunken">
      {cells.map((src, i) => (
        <Artwork
          key={i}
          src={src && cachedArt(src)}
          rounded="rounded-none"
          className="aspect-square h-full w-full"
        />
      ))}
    </span>
  );
}

function MixTile({ mix }: { mix: TasteMixCard }) {
  const names = mix.artists.slice(0, 3);
  return (
    <button
      type="button"
      onClick={() => void playMix(mix)}
      onContextMenu={menuOn(() =>
        stationMenu(mix.title, () => void playMix(mix)),
      )}
      aria-label={`Play ${mix.title}: ${names.join(', ')}`}
      className="flex min-w-0 flex-col gap-2 rounded-md text-left"
    >
      <Mosaic artworks={mix.artworks} />
      <span className="flex min-w-0 flex-col">
        <span className="truncate text-sm font-semibold">{mix.title}</span>
        <span className="line-clamp-2 text-[0.8667rem] text-muted">
          {names.join(', ')}
          {mix.artists.length > 0 && ' and more'}
        </span>
      </span>
    </button>
  );
}

/**
 * Taste's two shelves on Home: Made for you (one mix per group of artists the
 * listener plays together) and Because you played (their best-loved song of
 * the week). Both hide while Taste has too little to go on, or isn't learning.
 */
export function TasteShelves() {
  const learning = useSettings().data?.learnFromListening ?? false;
  const home = useTasteHome(learning).data;
  if (!learning || !home) return null;
  const because = home.because;
  const row = because?.songs.map((p) => fromPick(p)) ?? [];
  const title = because ? `Because you played ${because.seed.title}` : '';
  return (
    <>
      {home.mixes.length > 0 && (
        <Shelf title="Made for you" kind="square">
          {home.mixes.map((m) => (
            <MixTile key={m.id} mix={m} />
          ))}
        </Shelf>
      )}
      {because && row.length > 0 && (
        <Shelf
          source="Because you played"
          title={because.seed.title}
          label={title}
          kind="tracks"
          onOpen={() => player.playList(row, 0, title)}
        >
          {row.map((t, i) => (
            <TrackCell
              key={`${t.id}-${i}`}
              track={t}
              onPlay={() => player.playList(row, i, title)}
            />
          ))}
        </Shelf>
      )}
    </>
  );
}
