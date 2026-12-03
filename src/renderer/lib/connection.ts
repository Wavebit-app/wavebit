import { useSyncExternalStore } from 'react';
import { Events } from '../../shared/ipc/channels';
import type { ConnectionState } from '../../shared/schemas/connection';

/**
 * Whether wavebit can reach the internet, for the whole page: the offline
 * banner over the player and the player itself (Keep playing offline) read
 * the same answer. The answer is the Rust checker's (native/src/net.rs, through
 * the main process). The page only reports hints: the system's online and
 * offline events, and a stream that stopped making sound. While online nothing
 * is sent.
 */

let net: ConnectionState = {
  state: navigator.onLine ? 'online' : 'checking',
  since: Date.now(),
  back: false,
};
/** The player's quick answer: set the moment a stream stalls, before Rust has decided. */
let down = !navigator.onLine;
const listeners = new Set<() => void>();
const whenBack = new Set<() => void>();

function notify(): void {
  for (const l of listeners) l();
}

function setDown(next: boolean): void {
  if (next === down) return;
  down = next;
  notify();
  if (!down) for (const back of whenBack) back();
}

/** Takes the checker's answer. Checking keeps whatever the player last knew. */
function apply(state: ConnectionState): void {
  net = state;
  if (state.state === 'online') setDown(false);
  else if (state.state === 'offline' || state.state === 'limited')
    setDown(true);
  notify();
}

/** Asks Rust to check now; true once it says online. */
export async function checkNow(): Promise<boolean> {
  const state = await window.wavebit.connection.check().catch(() => null);
  if (state) apply(state);
  return state ? state.state === 'online' : !down;
}

/** Something just failed for want of a connection. */
export function markDown(): void {
  setDown(true);
  void checkNow();
}

export const isDown = (): boolean => down;

/** Runs `back` each time the connection returns; returns a function that stops it. */
export function onBack(back: () => void): () => void {
  whenBack.add(back);
  return () => whenBack.delete(back);
}

const subscribe = (l: () => void) => (
  listeners.add(l), () => listeners.delete(l)
);

export function useOffline(): boolean {
  return useSyncExternalStore(subscribe, () => down);
}

/** The checker's state, for the offline banner. */
export function useConnection(): ConnectionState {
  return useSyncExternalStore(subscribe, () => net);
}

window.wavebit.on(Events.connectionChanged, apply);
void window.wavebit.connection
  .state()
  .then(apply)
  .catch(() => {});
window.addEventListener('offline', markDown);
window.addEventListener('online', () => void checkNow());
if (!navigator.onLine) void checkNow();
