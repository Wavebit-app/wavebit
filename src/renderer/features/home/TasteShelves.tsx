import type { PlayedSong } from '../../../shared/schemas/library';
import type { TastePick } from '../../../shared/schemas/taste';
import { nav } from '../../app/router';
import { Artwork } from '../../design/Artwork';
import { Shelf } from '../../design/Shelf';
import { WaveGlyph } from '../../design/WaveIcons';
import { useSettings, useTasteHome } from '../../lib/queries';
import { TrackCell } from '../library/Tiles';
import { fromPick, player } from '../player/player';
import { MixCard } from './MixCard';

/** The seed song's cover with the waveform badge, before a row's title. */
function SeedCover({ song }: { song: PlayedSong }) {
  return (
    <span className="relative size-11 shrink-0">
      <Artwork
        src={song.artwork}
        seed={song.title}
        size={44}
        rounded="rounded-md"
      />
      <span
        aria-hidden
        className="absolute -right-1.5 -bottom-1.5 grid size-5 place-items-center rounded-full bg-accent text-[var(--accent-foreground)] ring-2 ring-background"
      >
        <WaveGlyph size={12} strokeWidth={2.5} />
      </span>
    </span>
  );
}

/** A row of suggested songs that plays from the one pressed. */
function SongsShelf({
  source,
  title,
  label,
  seed,
  picks,
}: {
  source: string;
  title: string;
  label: string;
  seed: PlayedSong;
  picks: TastePick[];
}) {
  const row = picks.map((p) => fromPick(p));
  if (row.length === 0) return null;
  return (
    <Shelf
      source={source}
      title={title}
      label={label}
      lead={<SeedCover song={seed} />}
      kind="tracks"
      onOpen={() => player.playList(row, 0, label)}
    >
      {row.map((t, i) => (
        <TrackCell
          key={`${t.id}-${i}`}
          track={t}
          onPlay={() => player.playList(row, i, label)}
        />
      ))}
    </Shelf>
  );
}

/**
 * Taste's shelves on Home (DESIGN.md › Home): Made for you (a mix per artist
 * the listener keeps coming back to), Because you played (the last song they
 * kept, a new one each time) and More like (the artist of their week). All
 * hide while Taste has too little to go on, or isn't learning.
 */
export function TasteShelves() {
  const learning = useSettings().data?.learnFromListening ?? false;
  const home = useTasteHome(learning).data;
  if (!learning || !home) return null;
  const { because, moreLike, mixes } = home;
  return (
    <>
      {mixes.length > 0 && (
        <Shelf
          title="Made for you"
          kind="square"
          onOpen={() => nav.go({ name: 'mixes' })}
        >
          {mixes.map((m) => (
            <MixCard key={m.id} mix={m} />
          ))}
        </Shelf>
      )}
      {because && (
        <SongsShelf
          source="Because you played"
          title={because.seed.title}
          label={`Because you played ${because.seed.title}`}
          seed={because.seed}
          picks={because.songs}
        />
      )}
      {moreLike && (
        <SongsShelf
          source="Artists like this"
          title={`More like ${moreLike.artist}`}
          label={`More like ${moreLike.artist}`}
          seed={moreLike.seed}
          picks={moreLike.songs}
        />
      )}
    </>
  );
}
