import { Button, Skeleton, toast } from '@heroui/react';
import { useQueryClient } from '@tanstack/react-query';
import { RefreshCw, Shuffle } from 'lucide-react';
import { useState } from 'react';
import { nav } from '../../app/router';
import { Artwork } from '../../design/Artwork';
import { Backdrop } from '../../design/Backdrop';
import { Empty } from '../../design/Empty';
import { IconAction, PlayAction } from '../../design/IconAction';
import { WaveGlyph } from '../../design/WaveIcons';
import { count, length } from '../../lib/format';
import {
  refreshTasteMix,
  useSettings,
  useTasteHome,
  useTasteMix,
} from '../../lib/queries';
import { useOffline } from '../../lib/connection';
import { useSizeClass } from '../../lib/useBreakpoint';
import { GRID } from '../library/Tiles';
import { SongRow } from '../library/SongRow';
import { fromPick, player } from '../player/player';
import { reasonText } from '../player/reasonText';
import { MixCard, MixMosaic } from './MixCard';

const COLUMNS = '28px minmax(0,1.4fr) minmax(0,1fr) 56px';

/** DESIGN.md › Mix page: a Made for you mix laid out like an album. */
export function MixPage({ id }: { id: number }) {
  const mix = useTasteMix(id);
  const others = useTasteHome(
    useSettings().data?.learnFromListening ?? false,
  ).data?.mixes.filter((m) => m.id !== id);
  const client = useQueryClient();
  const offline = useOffline();
  const compact = useSizeClass() === 'compact';
  const pad = compact ? 'px-5' : 'px-10';
  const [redrawing, setRedrawing] = useState(false);

  if (mix.data === null)
    return (
      <Empty
        art="playlist"
        title="This mix has moved on"
        action={
          <Button onPress={() => nav.go({ name: 'home' })}>Go to Home</Button>
        }
      >
        Mixes follow what you play. Home has today’s.
      </Empty>
    );

  if (mix.isError && !mix.data)
    return (
      <Empty
        art="playlist"
        title="Couldn’t load this mix"
        action={
          <Button onPress={() => void mix.refetch()} isPending={mix.isFetching}>
            Try again
          </Button>
        }
      >
        {offline
          ? 'You’re offline. Its songs on this computer play once it loads.'
          : 'Something went wrong building it. Try again in a moment.'}
      </Empty>
    );

  const page = mix.data;
  const tracks = page?.songs.map((p) => fromPick(p)) ?? [];
  const hour = new Date().getHours();

  const redraw = async () => {
    setRedrawing(true);
    try {
      const next = await refreshTasteMix(client, id);
      if (next) toast(`New songs in ${next.title}`);
    } catch {
      toast('Couldn’t refresh this mix');
    } finally {
      setRedrawing(false);
    }
  };

  // One circle per artist, with the first cover of theirs in the mix.
  const faces = (page?.artists ?? []).map((name) => ({
    name,
    art: page?.songs.find((p) => p.song.artist === name)?.song.artwork ?? null,
  }));

  return (
    <div>
      <section
        className={`relative flex min-h-[280px] items-end ${pad} pt-10 pb-7`}
      >
        <Backdrop src={page?.artworks[0] ?? null} />
        <div
          className={`relative flex w-full gap-7 ${compact ? 'flex-col items-start' : 'items-end'}`}
        >
          {page ? (
            <span
              className={`relative block shrink-0 overflow-hidden rounded-md shadow-lg ${compact ? 'w-[180px]' : 'w-[200px]'}`}
            >
              <MixMosaic mix={page} className="w-full" />
              <span className="absolute top-2.5 left-3 inline-flex items-center gap-1 rounded-full bg-black/45 px-2 py-0.5 text-[0.6875rem] font-semibold tracking-[0.06em] text-white uppercase">
                <WaveGlyph size={12} />
                Mix
              </span>
            </span>
          ) : (
            <Skeleton className="size-[200px] rounded-md" />
          )}
          <div className="flex min-w-0 flex-col gap-1.5">
            <span className="inline-flex items-center gap-1.5 text-[0.8667rem] font-medium text-muted">
              <WaveGlyph size={14} className="text-accent" />
              Mix · Made for you
            </span>
            <h1 className="text-headline font-semibold tracking-[-0.02em]">
              {page?.title ?? ' '}
            </h1>
            {page && (
              <>
                <span className="line-clamp-2 text-base font-medium">
                  {page.artists.slice(0, 4).join(', ')}
                  {page.artists.length > 4 && ' and more'}
                </span>
                <span className="text-sm text-muted tabular-nums">
                  {[
                    'New today',
                    count(page.songs.length, 'song'),
                    page.durationMs > 0 && length(page.durationMs),
                    page.newCount > 0 && `${page.newCount} new to you`,
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                </span>
                <div className="mt-1.5 flex items-center gap-1">
                  <PlayAction
                    isDisabled={tracks.length === 0}
                    onPress={() => player.playList(tracks, 0, page.title)}
                  />
                  <IconAction
                    label="Shuffle"
                    isDisabled={tracks.length === 0}
                    onPress={() => player.shuffleList(tracks, page.title)}
                  >
                    <Shuffle size={24} aria-hidden />
                  </IconAction>
                  <IconAction
                    label="New songs for this mix"
                    isPending={redrawing}
                    isDisabled={offline}
                    onPress={() => void redraw()}
                  >
                    <RefreshCw size={22} aria-hidden />
                  </IconAction>
                </div>
              </>
            )}
          </div>
        </div>
      </section>

      <div className={`${pad} pt-5 pb-10`}>
        {offline && (
          <p className="mb-3 px-3 text-[0.8667rem] text-muted">
            You’re offline: songs on this computer still play.
          </p>
        )}
        <div role="table" aria-label="Songs" className="flex flex-col gap-1">
          {page
            ? page.songs.map((p, i) => (
                <SongRow
                  key={`${p.song.id}-${i}`}
                  no={i + 1}
                  track={tracks[i]!}
                  title={p.song.title}
                  artist={p.song.artist}
                  album={reasonText(tracks[i]!.suggested!, p.song.artist, hour)}
                  durationMs={p.song.durationMs}
                  artwork={p.song.artwork}
                  onPlay={() => player.playList(tracks, i, page.title)}
                  columns={COLUMNS}
                />
              ))
            : Array.from({ length: 8 }, (_, i) => (
                <Skeleton key={i} className="h-12 rounded-md" />
              ))}
        </div>
        {page && page.songs.length === 0 && (
          <p className="px-3 text-[0.8667rem] text-muted">
            Nothing to play in this mix yet. Play a few songs and come back.
          </p>
        )}

        {faces.length > 0 && (
          <>
            <h2 className="mt-9 mb-3 font-semibold">Artists in this mix</h2>
            <div className={GRID}>
              {faces.map((a) => (
                <button
                  key={a.name}
                  type="button"
                  onClick={() => nav.go({ name: 'search', query: a.name })}
                  className="flex min-w-0 flex-col items-center gap-2 rounded-md text-center"
                >
                  <Artwork
                    src={a.art}
                    seed={a.name}
                    className="aspect-square w-full"
                    rounded="rounded-full"
                  />
                  <span className="w-full truncate text-sm font-medium">
                    {a.name}
                  </span>
                </button>
              ))}
            </div>
          </>
        )}

        {others && others.length > 0 && (
          <>
            <h2 className="mt-9 mb-3 font-semibold">More mixes for you</h2>
            <div className={GRID}>
              {others.map((m) => (
                <MixCard key={m.id} mix={m} />
              ))}
            </div>
          </>
        )}
      </div>
    </div>
  );
}

/** Every mix in a grid: Made for you's title opens this. */
export function MixesPage() {
  const learning = useSettings().data?.learnFromListening ?? false;
  const home = useTasteHome(learning);
  const compact = useSizeClass() === 'compact';
  const mixes = home.data?.mixes ?? [];
  return (
    <div className={`${compact ? 'px-5' : 'px-10'} pt-8 pb-10`}>
      <h1 className="mb-1 text-headline font-semibold tracking-[-0.02em]">
        Made for you
      </h1>
      <p className="mb-6 text-sm text-muted">
        Mixes from the artists you play, new every day.
      </p>
      {!learning ? (
        <Empty
          art="playlist"
          title="Learning is off"
          action={
            <Button
              onPress={() => nav.go({ name: 'settings', section: 'playback' })}
            >
              Open Settings
            </Button>
          }
        >
          Turn on Learn from what I play for mixes made from your listening.
        </Empty>
      ) : home.data && mixes.length === 0 ? (
        <Empty art="playlist" title="No mixes yet">
          Play songs by a few artists you like, and your mixes show up here.
        </Empty>
      ) : (
        <div className={GRID}>
          {home.data
            ? mixes.map((m) => <MixCard key={m.id} mix={m} />)
            : Array.from({ length: 6 }, (_, i) => (
                <Skeleton key={i} className="aspect-square rounded-lg" />
              ))}
        </div>
      )}
    </div>
  );
}
