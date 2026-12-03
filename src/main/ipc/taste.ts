import { z } from 'zod';
import { Channels } from '../../shared/ipc/channels';
import {
  TasteBlockSchema,
  TasteKeepSchema,
  TasteMixSchema,
  TasteNextSchema,
  TastePlayedSchema,
  TasteShuffleSchema,
  TasteUnblockSchema,
} from '../../shared/schemas/taste';
import { partySession } from '../party/party';
import {
  block,
  blocked,
  clear,
  discover,
  home,
  keepQueued,
  mixPage,
  next,
  played,
  shuffle,
  stats,
  unblock,
} from '../taste/taste';
import { checkConnection, connectionState } from '../services/connection';
import { handle } from './handle';

const NoInput = z.undefined();
/** Discovery Station's length, as the other stations. */
const STATION = 100;

export function registerTasteIpc(): void {
  handle(Channels.connectionState, NoInput, () => connectionState());
  handle(Channels.connectionCheck, NoInput, () => checkConnection());
  handle(Channels.tastePlayed, TastePlayedSchema, (report) => played(report));
  handle(Channels.tasteNext, TasteNextSchema, (request) =>
    next(request, partySession()),
  );
  handle(Channels.tasteHome, NoInput, () => home());
  handle(Channels.tasteMix, TasteMixSchema, ({ id, refresh }) =>
    mixPage(id, refresh),
  );
  handle(Channels.tasteDiscover, NoInput, () => discover(STATION));
  handle(Channels.tasteBlock, TasteBlockSchema, (request) => block(request));
  handle(Channels.tasteUnblock, TasteUnblockSchema, (request) =>
    unblock(request),
  );
  handle(Channels.tasteBlocked, NoInput, () => blocked());
  handle(Channels.tasteStats, NoInput, () => stats());
  handle(Channels.tasteClear, NoInput, () => clear());
  handle(Channels.tasteShuffle, TasteShuffleSchema, (request) =>
    shuffle(request),
  );
  handle(Channels.tasteKeep, TasteKeepSchema, (request) => keepQueued(request));
}
