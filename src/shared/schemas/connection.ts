/**
 * Whether wavebit can reach the internet, as the Rust checker decided
 * (native/src/net.rs): DNS, TCP and an HTTPS generate_204, two rounds that
 * agree. `limited` is a network that wants a sign-in page first.
 */
export type ConnectionKind = 'online' | 'checking' | 'offline' | 'limited';

export interface ConnectionState {
  state: ConnectionKind;
  /** When it last changed, in ms since the Unix epoch. */
  since: number;
  /** It just came back from offline or a sign-in page. */
  back: boolean;
}

/** What Rust sends; checked before the page sees it. */
export function parseConnection(json: string): ConnectionState | null {
  try {
    const value = JSON.parse(json) as Partial<ConnectionState>;
    const kinds: ConnectionKind[] = [
      'online',
      'checking',
      'offline',
      'limited',
    ];
    if (
      !kinds.includes(value.state as ConnectionKind) ||
      typeof value.since !== 'number' ||
      !Number.isFinite(value.since) ||
      typeof value.back !== 'boolean'
    )
      return null;
    return {
      state: value.state as ConnectionKind,
      since: value.since,
      back: value.back,
    };
  } catch {
    return null;
  }
}
