import { Button, Slider, Spinner, Tooltip } from '@heroui/react';
import {
  CirclePause,
  CirclePlay,
  Repeat,
  Repeat1,
  Shuffle,
  Sparkle,
  SkipBack,
  SkipForward,
  Volume1,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, PointerEvent, ReactNode } from 'react';
import { clock } from '../../lib/format';
import { player, usePlayer } from './player';

export function IconButton({
  label,
  onPress,
  children,
  active = false,
  size = 36,
  className = '',
}: {
  label: string;
  onPress: () => void;
  children: ReactNode;
  active?: boolean;
  size?: number;
  className?: string;
}) {
  return (
    <Tooltip delay={600}>
      <Tooltip.Trigger>
        <Button
          isIconOnly
          variant="ghost"
          aria-label={label}
          aria-pressed={active || undefined}
          onPress={onPress}
          style={{ width: size, height: size, minWidth: size }}
          className={`icon-sized rounded-md ${active ? 'text-accent' : 'text-foreground'} ${className}`}
        >
          {children}
        </Button>
      </Tooltip.Trigger>
      <Tooltip.Content>{label}</Tooltip.Content>
    </Tooltip>
  );
}

/**
 * Play, Pause, or a spinner in the circle's place while the song is loading
 * (DESIGN.md › Player › Loading). A press while it spins stops the start.
 */
export function PlayButton({
  size,
  icon,
  className = '',
}: {
  size: number;
  icon: number;
  className?: string;
}) {
  const playing = usePlayer((s) => s.playing);
  const loading = usePlayer((s) => s.loading);
  const Icon = playing ? CirclePause : CirclePlay;
  return (
    <IconButton
      label={loading ? 'Loading' : playing ? 'Pause' : 'Play'}
      onPress={player.toggle}
      size={size}
      className={className}
    >
      {loading ? (
        // The size of the drawn circle inside the icon's box.
        <Spinner
          color="current"
          aria-hidden
          className="text-accent"
          style={{ width: (icon * 5) / 6, height: (icon * 5) / 6 }}
        />
      ) : (
        <Icon size={icon} strokeWidth={1.75} className="text-accent" />
      )}
    </IconButton>
  );
}

/** Shuffle, previous, Play, next and repeat. `scale` grows them for the full-screen player. */
export function Transport({ scale = 1 }: { scale?: number }) {
  const shuffle = usePlayer((s) => s.shuffle);
  const smart = usePlayer((s) => s.smartShuffle);
  const repeat = usePlayer((s) => s.repeat);
  const small = 16 * scale;
  const mid = 18 * scale;
  return (
    <div className="flex items-center justify-between gap-3">
      <IconButton
        label={
          smart ? 'Smart shuffle on' : shuffle ? 'Shuffle on' : 'Shuffle off'
        }
        active={shuffle}
        onPress={player.toggleShuffle}
        size={32 * scale}
      >
        <span className="relative inline-flex">
          <Shuffle size={small} />
          {smart && (
            <Sparkle
              size={small * 0.55}
              aria-hidden
              className="absolute -top-1 -left-1.5 fill-current"
            />
          )}
        </span>
      </IconButton>
      <IconButton label="Previous" onPress={player.previous} size={36 * scale}>
        <SkipBack size={mid} />
      </IconButton>
      <PlayButton size={40 * scale} icon={34 * scale} className="text-accent" />
      <IconButton label="Next" onPress={player.next} size={36 * scale}>
        <SkipForward size={mid} />
      </IconButton>
      <IconButton
        label={
          repeat === 'off'
            ? 'Repeat off'
            : repeat === 'all'
              ? 'Repeat all'
              : 'Repeat one'
        }
        active={repeat !== 'off'}
        onPress={player.cycleRepeat}
        size={32 * scale}
      >
        {repeat === 'one' ? <Repeat1 size={small} /> : <Repeat size={small} />}
      </IconButton>
    </div>
  );
}

const LIVE_SEEK_MS = 100;

type SeekGesture = {
  pointerId: number;
  loadRevision: number;
  value?: number;
  timer?: ReturnType<typeof setTimeout>;
};

/** The flat seek bar with times; `remaining` shows −m:ss on the right. */
export function SeekBar({
  thick = false,
  remaining = false,
}: {
  thick?: boolean;
  remaining?: boolean;
}) {
  const elapsed = usePlayer((s) => Math.floor(s.position));
  const duration = usePlayer((s) => s.duration);
  const loadRevision = usePlayer((s) => s.loadRevision);
  // The wave flows only while there is sound.
  const playing = usePlayer((s) => s.playing && !s.loading);
  const gesture = useRef<SeekGesture>(undefined);
  const [preview, setPreview] = useState<{
    loadRevision: number;
    value: number;
  }>();
  const [sliderVersion, setSliderVersion] = useState(0);

  useLayoutEffect(() => {
    const finish = (event: globalThis.PointerEvent) => {
      const current = gesture.current;
      if (current?.pointerId !== event.pointerId) return;
      if (event.type === 'pointercancel') {
        clearTimeout(current.timer);
        gesture.current = undefined;
        setPreview(undefined);
        // The track can still be marked dragging when a pointer is canceled without moving.
        setSliderVersion((version) => version + 1);
        return;
      }
      // Let HeroUI deliver onChangeEnd from its window listener first.
      clearTimeout(current.timer);
      current.timer = setTimeout(() => {
        if (gesture.current !== current) return;
        gesture.current = undefined;
        setPreview(undefined);
      }, 0);
    };
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish, true);
    return () => {
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish, true);
      clearTimeout(gesture.current?.timer);
      gesture.current = undefined;
    };
  }, []);

  useLayoutEffect(() => {
    if (gesture.current?.loadRevision !== loadRevision) {
      clearTimeout(gesture.current?.timer);
    }
  }, [loadRevision]);

  function beginSeek(event: PointerEvent) {
    if (
      gesture.current ||
      !event.isPrimary ||
      event.button !== 0 ||
      (event.pointerType === 'mouse' &&
        (event.altKey || event.ctrlKey || event.metaKey))
    )
      return;
    gesture.current = { pointerId: event.pointerId, loadRevision };
  }

  function changeSeek(next: number | number[]) {
    const value = Array.isArray(next) ? next[0]! : next;
    const current = gesture.current;
    const revision = player.getState().loadRevision;
    if (!current) {
      if (revision === loadRevision) player.seek(value);
      return;
    }
    if (revision !== current.loadRevision) return;
    current.value = value;
    setPreview({ loadRevision: revision, value });
    if (current.timer !== undefined) return;
    current.timer = setTimeout(() => {
      current.timer = undefined;
      if (
        gesture.current === current &&
        player.getState().loadRevision === revision
      ) {
        player.seek(current.value!);
      }
    }, LIVE_SEEK_MS);
  }

  function endSeek(next: number | number[]) {
    const current = gesture.current;
    if (!current) return;
    clearTimeout(current.timer);
    gesture.current = undefined;
    setPreview(undefined);
    if (
      current.value !== undefined &&
      player.getState().loadRevision === current.loadRevision
    ) {
      player.seek(Array.isArray(next) ? next[0]! : next);
    }
  }

  const max = Math.max(1, duration);
  const position =
    preview?.loadRevision === loadRevision ? preview.value : elapsed;
  const played = `${Math.min(100, (Math.min(position, max) / max) * 100)}%`;
  return (
    <div
      className={`flex w-full ${thick ? 'flex-col gap-2' : 'items-center gap-2.5'}`}
    >
      {!thick && (
        <span className="w-10 text-right text-xs text-muted tabular-nums">
          {clock(position * 1000)}
        </span>
      )}
      <Slider
        key={sliderVersion}
        aria-label="Seek"
        minValue={0}
        maxValue={max}
        step={1}
        value={Math.min(position, max)}
        onChange={changeSeek}
        onChangeEnd={endSeek}
        className="wave-slider flex-1"
      >
        <Slider.Track className="h-3" onPointerDownCapture={beginSeek}>
          {/* The rest of the song: a flat line. */}
          <span
            aria-hidden
            style={{ left: played }}
            className="pointer-events-none absolute right-0 top-1/2 h-[3px] -translate-y-1/2 rounded-full bg-[var(--line-strong)]"
          />
          {/* The played part: a wave that flows while playing and settles flat when paused. */}
          <span
            aria-hidden
            style={
              {
                width: played,
                '--wave-amp': playing ? 1 : 0.18,
                '--wave-run': playing ? 'running' : 'paused',
              } as CSSProperties
            }
            className="wave-played pointer-events-none absolute top-1/2 left-0 -mt-[6px]"
          />
          <Slider.Fill />
          <Slider.Thumb className={thick ? 'size-3.5' : 'size-3'} />
        </Slider.Track>
      </Slider>
      {thick ? (
        <div className="flex justify-between text-sm text-muted tabular-nums">
          <span>{clock(position * 1000)}</span>
          <span>
            {remaining
              ? `−${clock((duration - position) * 1000)}`
              : clock(duration * 1000)}
          </span>
        </div>
      ) : (
        <span className="w-10 text-xs text-muted tabular-nums">
          {clock(duration * 1000)}
        </span>
      )}
    </div>
  );
}

export function Volume({ width = 96 }: { width?: number }) {
  const volume = usePlayer((s) => s.volume);
  const Icon = volume === 0 ? VolumeX : volume < 0.5 ? Volume1 : Volume2;
  return (
    <div className="flex items-center gap-2" data-volume={volume}>
      <IconButton
        label={volume === 0 ? 'Unmute' : 'Mute'}
        onPress={() => player.setVolume(volume === 0 ? 0.8 : 0)}
        size={32}
      >
        <Icon size={18} />
      </IconButton>
      <Slider
        aria-label="Volume"
        minValue={0}
        maxValue={1}
        step={0.01}
        value={volume}
        onChange={(v) => player.setVolume(Array.isArray(v) ? v[0]! : v)}
        style={{ width }}
      >
        <Slider.Track className="h-1">
          <Slider.Fill />
          <Slider.Thumb className="size-3" />
        </Slider.Track>
      </Slider>
    </div>
  );
}
