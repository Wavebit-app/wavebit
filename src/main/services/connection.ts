import { powerMonitor } from 'electron';
import type { Connectivity } from '../../../native/index';
import { Events } from '../../shared/ipc/channels';
import {
  parseConnection,
  type ConnectionState,
} from '../../shared/schemas/connection';
import { emit } from '../ipc/handle';
import { native } from './native';

/**
 * The app's one answer to "can wavebit reach the internet?", from the Rust
 * checker (native/src/net.rs). Nothing is sent while online: a check starts
 * only when the page reports trouble (the system went offline, a stream
 * stalled), the computer wakes, or the listener presses Try again.
 */

/** A "check now" gets its answer within this, whatever happens. */
const ANSWER_WITHIN_MS = 10_000;

let checker: Connectivity | null = null;
let state: ConnectionState = {
  state: 'online',
  since: Date.now(),
  back: false,
};
const waiting = new Set<(state: ConnectionState) => void>();

export function startConnection(): void {
  if (checker) return;
  checker = new (native().Connectivity)((json: string) => {
    const next = parseConnection(json);
    if (!next) return;
    state = next;
    emit(Events.connectionChanged, state);
    if (state.state !== 'checking') {
      for (const done of waiting) done(state);
      waiting.clear();
    }
  });
  powerMonitor.on('resume', () => checker?.check());
}

export const connectionState = (): ConnectionState => state;

/** Checks now and answers once a round has decided (or after 10 s). */
export function checkConnection(): Promise<ConnectionState> {
  if (!checker) return Promise.resolve(state);
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      waiting.delete(done);
      resolve(state);
    }, ANSWER_WITHIN_MS);
    const done = (next: ConnectionState) => {
      clearTimeout(timer);
      resolve(next);
    };
    waiting.add(done);
    checker!.check();
  });
}

export function stopConnection(): void {
  checker?.stop();
  checker = null;
}
