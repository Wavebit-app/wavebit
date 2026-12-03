import type { SVGProps } from 'react';

/**
 * wavebit's own icon family, drawn from the logo's waveform bars
 * (DESIGN.md › Icons › Waveform icons). Line icons like Lucide's: 24px grid,
 * 2px round strokes, `currentColor`.
 */
type IconProps = SVGProps<SVGSVGElement> & { size?: number };

function Icon({ size = 16, children, ...rest }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      {...rest}
    >
      {children}
    </svg>
  );
}

/** The bars alone: suggestions, Because you played, a song with no cover. */
export function WaveGlyph(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 10.5v3" />
      <path d="M8 8v8" />
      <path d="M12 4.5v15" />
      <path d="M16 8v8" />
      <path d="M20 10.5v3" />
    </Icon>
  );
}

/** Checking: the bars rise one after another (held still with Motion off or reduced). */
export function CheckingIcon(props: IconProps) {
  return (
    <Icon className="wave-check" {...props}>
      <path d="M4 10.5v3" />
      <path d="M8 8v8" />
      <path d="M12 4.5v15" />
      <path d="M16 8v8" />
      <path d="M20 10.5v3" />
    </Icon>
  );
}

/** Offline: the bars cut by a slash. */
export function OfflineIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 10.5v3" />
      <path d="M8 7.5v9" />
      <path d="M12 4.5v6" />
      <path d="M12 17v2.5" />
      <path d="M16 7.5v2.5" />
      <path d="M20 10.5v3" />
      <path d="m3 3 18 18" />
    </Icon>
  );
}

/** Sign in needed: the bars and a lock. */
export function LimitedIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 10.5v3" />
      <path d="M7 7.5v9" />
      <path d="M11 4.5v15" />
      <path d="M15 7.5v4" />
      <rect x="15" y="15" width="7" height="6" rx="1.5" />
      <path d="M16.8 15v-1.5a1.7 1.7 0 0 1 3.4 0V15" />
    </Icon>
  );
}

/** Back online: the bars and a tick. */
export function OnlineIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 10.5v3" />
      <path d="M7 7.5v9" />
      <path d="M11 4.5v15" />
      <path d="M15 7.5v5" />
      <circle cx="18.5" cy="17.5" r="4" />
      <path d="m16.8 17.6 1.2 1.2 2.3-2.4" />
    </Icon>
  );
}

/** Two of the Top Picks hues for a song with no cover, chosen by its title. */
const TINTS: [string, string][] = [
  ['#5b3df5', '#0f8c8c'],
  ['#ff5d73', '#6a1b4d'],
  ['#19b3a1', '#0a3d4d'],
  ['#2c4fd6', '#5b3df5'],
  ['#c2185b', '#3b2a4f'],
  ['#0d6f73', '#2c4fd6'],
];

export function tintFor(seed: string): [string, string] {
  let h = 0;
  for (const c of seed) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return TINTS[h % TINTS.length]!;
}
