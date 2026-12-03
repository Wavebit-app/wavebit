import { useState, type MouseEventHandler } from 'react';
import { cachedArt } from '../lib/format';
import { tintFor, WaveGlyph } from './WaveIcons';

/**
 * A cover. Remote covers load through wavebit's art cache (media://remote),
 * which some direct loads from YouTube fail. With none, or one that fails:
 * the waveform glyph, on a tint chosen from `seed` (a title) when there is
 * one, else on `sunken`.
 */
export function Artwork({
  src,
  size,
  className = '',
  rounded = 'rounded-[4px]',
  seed,
  onContextMenu,
}: {
  src: string | null | undefined;
  size?: number;
  className?: string;
  rounded?: string;
  /** Picks the tint for a missing cover, so every song keeps its own. */
  seed?: string;
  onContextMenu?: MouseEventHandler<HTMLElement>;
}) {
  const [failed, setFailed] = useState(false);
  const style = size ? { width: size, height: size } : undefined;
  if (!src || failed) {
    const tint = seed ? tintFor(seed) : null;
    return (
      <span
        aria-hidden
        onContextMenu={onContextMenu}
        style={{
          ...style,
          ...(tint && {
            background: `linear-gradient(135deg, ${tint[0]}, ${tint[1]})`,
          }),
        }}
        className={`flex shrink-0 items-center justify-center ${tint ? 'text-white/90' : 'bg-sunken text-muted'} ${rounded} ${className}`}
      >
        <WaveGlyph size={size ? Math.max(14, size * 0.42) : 24} />
      </span>
    );
  }
  src = src.startsWith('https://') ? cachedArt(src) : src;
  return (
    <img
      src={src}
      alt=""
      onContextMenu={onContextMenu}
      style={style}
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(true)}
      className={`shrink-0 bg-sunken object-cover ${rounded} ${className}`}
    />
  );
}
