# Taste

Taste is wavebit's recommender. It learns from what the listener finishes, skips, replays and marks "Not for me", and at what time of day they play it. Everything it learns stays on this computer, in `userData/taste.db`. The only thing that leaves the computer is the seed song's id, sent to YouTube Music for its radio, which AutoPlay already does.

The engine is Rust, in `native/src/taste/`. The main process gives it songs and network candidates and asks it what to play. Tracking issue: #59.

## Why Rust, and not Go

- It runs in-process through napi, beside the library (`library/home.rs`, `matcher.rs`).
- It shares rusqlite with the library.
- Its graph walks and learning are CPU work that `cargo test` can check deterministically.

wavebit's Go is the remote party server. Running Taste there would send listening history off the computer.

## Storage

`taste.db` is a log, and the log is the only truth. It holds one event per listen and one per YouTube radio seen, plus "Not for me" blocks and the scorer's weights. On open, the log is replayed into the in-memory model. "Clear what wavebit learned" empties it.

It is not kept in `library.db`, for two reasons:

- A scan holds that database's write lock for its whole run.
- `Library::clear()` wipes it when the last folder goes.

## Layers

One file each. `model.rs` wires them together.

|     | File                      | What it does                                                                                                                                                                                                                                                                                                                                   |
| --- | ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| L0  | `rewards.rs`              | One outcome per listen: finished +1, played +0.6, skipped after 30 s −0.3, skipped in under 30 s −1. A skip counts half on the listener's own picks and never in a party.                                                                                                                                                                      |
| L1  | `rewards.rs`, `memory.rs` | **Memory:** sums that halve every 30 days ("lately") and every 365 days ("always"), stored against a fixed epoch so nothing is rebuilt. Taste is a shrunk mean, (pos + 1)/(pos + neg + 2) − ½. **Signals:** Hu–Koren–Volinsky confidence; ACT-R activation through a mere-exposure curve (fresh, loved, worn out); a 24-hour clock per artist. |
| L2  | `graph.rs`                | **Similarity:** songs sharing a YouTube radio (everyone's taste), songs kept in one sitting (session kNN, skips left out), and what plays next (Markov). All are cosine-normalised. **Communities:** artist communities by label propagation over each artist's 5 closest neighbours.                                                          |
| L3  | `walk.rs`                 | Candidates by a random walk with restart from what was just enjoyed (Pinterest's Pixie), plus YouTube's full radio pool and the listener's files.                                                                                                                                                                                              |
| L4  | `learner.rs`              | Online logistic regression over 12 signals, trained on what happens to Taste's own suggestions, pulled towards hand-set prior weights.                                                                                                                                                                                                         |
| L5  | `bandit.rs`               | Discounted Thompson sampling per artist. The new-music share (10–40 %) follows how often the listener keeps a song on first hearing.                                                                                                                                                                                                           |
| L6  | `rerank.rs`               | Light diversity (MMR) and AutoPlay's artist caps. Steck's calibration is used only for Discovery, because it made AutoPlay worse (below).                                                                                                                                                                                                      |
| L7  | `session.rs`              | Two quick skips of suggestions in a row drop the rest and start again from the last song kept.                                                                                                                                                                                                                                                 |
| L8  | `model.rs`                | Each suggestion names its strongest signal: because, artist, time, rediscover, new or library.                                                                                                                                                                                                                                                 |
| Q   | `queue.rs`                | **Shuffle:** balanced shuffle (Fiedler; Spotify 2014) with Spotify's 2025 "fewer repeats". **Flow:** the order of a refill that flows best (Held–Karp, exact up to 12 songs, never one artist twice in a row). **Queue repair** after a quick skip, and **smart shuffle**.                                                                     |
| P   | `group.rs`                | Listen together, fairly. See below.                                                                                                                                                                                                                                                                                                            |
|     | `rng.rs`                  | SplitMix64, Marsaglia–Tsang gamma and Beta draws, so a seed gives the same answer on every build.                                                                                                                                                                                                                                              |

## Listen together

The device that supplies the party's AutoPlay picks for the whole room.

**What it learns from.** Only what the party shows everyone:

- reactions (`PARTY_REACTIONS` ids)
- who started a song
- who skipped one

Related artists share half of that evidence. It is kept in memory, never in `taste.db`, and forgotten at `party_end`. This device's own listener is scored by their own Taste, so nobody's history is sent anywhere.

**How it picks.** It follows Stratigi, Nummenmaa, Pitoura & Stefanidis, "Fair Sequential Group Recommendations" (SAC 2020):

- Each member's rating of a song is p = 0.4 · fit + 0.6 · preference.
- The room's score is (1 − α) · mean + α · min.
- α is 4 × the gap in members' satisfaction over the party. Satisfaction is what each got over their own best k.
- The next radio grows from a song loved by the member served least.

## Tests

`npm run native:test` runs these; test builds are optimised (`[profile.test]`).

**Simulated listener** (`sim.rs`):

- **Setup:** 5 listeners over 60 days, each with 6 genres. They love one, like one, play one only at night, tire of overplayed songs, and change taste on day 30.
- **Layers** are added one at a time, and each must not make things worse.
- **Invariants:**
  - a blocked artist never comes back
  - the new love leads a week after a change of taste
  - night music plays at night
  - mixes are pure
  - new music stays between 5 and 45 %

Early skips of AutoPlay songs:

| Layers                        | Days 10–29 | Days 30–36 | Days 37–59 |
| ----------------------------- | ---------- | ---------- | ---------- |
| Radio only (today's AutoPlay) | 16.6 %     | 17.5 %     | 15.2 %     |
| + taste (L1)                  | 10.9 %     | 16.4 %     | 15.6 %     |
| + graphs and walk (L2–3)      | 8.9 %      | 29.4 %     | 13.5 %     |
| + scorer and bandit (L4–5)    | 8.5 %      | 21.1 %     | 11.2 %     |
| + diversity (L6)              | 8.1 %      | 24.6 %     | 10.4 %     |
| + steering (L7)               | 8.2 %      | 20.1 %     | 10.0 %     |
| + flow order (Q)              | 7.9 %      | 21.8 %     | 10.9 %     |

What the numbers show:

- **Once learned,** Taste halves early skips.
- **For about a week after a sudden change of taste** it does worse than plain radio, while its memory lets go.
- **Calibrating AutoPlay to all of a listener's tastes** cost about 1 point once learned and 11 points after a change, which is why calibration is used only for Discovery.
- **Flow order** is neutral here, because the simulated listener judges songs one at a time.

**Simulated room** (`group.rs`): three friends, two alike and one different, over 20 rounds of 5 songs, averaged over 10 runs.

| Aggregation    | Room's average satisfaction | Gap between friends |
| -------------- | --------------------------- | ------------------- |
| Average        | 0.562                       | 0.429               |
| Least misery   | 0.542                       | 0.268               |
| Fair (wavebit) | 0.546                       | 0.301               |

These tests catch regressions. They are not proof about real listeners.

## Not used, and why

- **ALS, BPR, EASE:** they need many users, and one device has one.
- **GRU4Rec and SASRec:** they need large data. Session-kNN matches them on small data.
- **DPP diversity:** MMR gets most of it for lists of 10.
- **ListenBrainz and Last.fm similarity APIs:** they would send listening history to a third party.

## In the app

- **Main process**:
  - `src/main/taste/taste.ts` opens the engine on `taste.db` lazily and, once, carries over the listening totals wavebit kept before.
  - It brings YouTube Music's full radio pool (`youtube/service.ts radioPool`) and library files.
  - It answers `taste:*` IPC (`ipc/taste.ts`).
  - It learns from Listen together's reactions and song changes (`party/party.ts`).
  - `tasteRules.ts` holds the song key (one song across file, stream and video), the conversions, and the party signals. It is pure and tested.
- **Player** (`renderer/features/player/player.ts`):
  - Every song closes with an outcome (`shared/playOutcome.ts`, pure and tested): Next, Previous and a press in the queue are skips; an ending or crossfade finishes; a failure or going offline says nothing about taste.
  - AutoPlay asks Taste first and falls back to plain radio.
  - Two quick skips of suggestions start again.
  - A quick skip clears that artist's other suggestions.
  - Shuffle is Taste's, and smart shuffle mixes suggestions in (`queueRules.ts`).
- **UI**:
  - Reason lines in the queue and the party drawer (`SuggestionLine.tsx`, words in `reasonText.ts`).
  - Made for you and Because you played on Home (`home/TasteShelves.tsx`), and Discovery Station ranked.
  - Not for me and Less from … in song menus, with Undo.
  - Settings › Playback › Suggestions, with the Not for me sheet and Clear.

Later: audio similarity for files (`bliss-audio`, shown as a disabled setting), item2vec, and taste votes for Listen together (a protocol change).

## Sources

- McInerney et al., "Explore, Exploit, and Explain" (Spotify BaRT), RecSys 2018.
- Hu, Koren & Volinsky, "Collaborative Filtering for Implicit Feedback Datasets", ICDM 2008.
- Eksombatchai et al., "Pixie", WWW 2018.
- Steck, "Calibrated Recommendations", RecSys 2018.
- Wilhelm et al., "Practical Diversified Recommendations on YouTube with Determinantal Point Processes", CIKM 2018.
- Jannach & Ludewig, "When Recurrent Neural Networks meet the Neighborhood for Session-Based Recommendation", RecSys 2017.
- Barkan & Koenigstein, "Item2Vec", 2016.
- Spotify, "Sequential Skip Prediction Challenge", WSDM Cup 2019.
- Moscati et al., on music discovery patterns, 2025.
- Ex2Vec and "Discovery Dynamics", on repeat exposure and satiation.
- Martin Fiedler, "The art of equal spacing" (balanced shuffle), 2007.
- Spotify Engineering, "Shuffle: Making Random Feel More Human", 2025.
- Stratigi et al., "Fair Sequential Group Recommendations", SAC 2020.
- Kaya, Bridge & Tintarev, "Ensuring Fairness in Group Recommendations by Rank-Sensitive Balancing of Relevance", RecSys 2020.
- Delić & Masthoff, group recommender systems tutorial.
