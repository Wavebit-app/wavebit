//! Taste: wavebit's recommender, learned from what the listener plays and
//! skips, kept on this computer in its own `taste.db`.
//!
//! The store is a log: every listen and every YouTube radio seen is one
//! event. On open the log is replayed into the in-memory model (`model.rs`),
//! so the log is the only truth and "clear what wavebit learned" is emptying
//! it. Layers, one file each:
//!
//! - `rewards`  what a listen is worth, and sums that forget (30 / 365 days)
//! - `memory`   taste per song and artist, ACT-R freshness, time of day
//! - `graph`    heard together, same radio, played next; taste communities
//! - `walk`     candidates by a random walk with restart (Pixie)
//! - `learner`  online logistic regression on suggestions kept or skipped
//! - `bandit`   discounted Thompson sampling, and how much new music
//! - `rerank`   calibration (Steck), diversity (MMR), the artist caps
//! - `session`  this sitting: what was just loved, when to change course

mod bandit;
mod graph;
mod group;
mod learner;
mod memory;
mod model;
mod queue;
mod rerank;
mod rewards;
mod rng;
mod session;
mod walk;

#[cfg(test)]
mod sim;

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use napi::{Error, Result, Status};
use napi_derive::napi;
use rusqlite::{Connection, params};

use crate::db_err;
use model::{Layers, Listen, Mode, Model, Request, Song};
use rewards::{Outcome, Source};

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS songs (
  key TEXT PRIMARY KEY,
  id TEXT NOT NULL,
  title TEXT NOT NULL,
  artist TEXT NOT NULL,
  artist_key TEXT NOT NULL,
  album TEXT NOT NULL,
  artwork TEXT,
  duration_ms INTEGER NOT NULL,
  video_id TEXT,
  is_file INTEGER NOT NULL,
  album_key TEXT
);
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  key TEXT NOT NULL,
  outcome TEXT,
  source TEXT,
  at INTEGER NOT NULL,
  hour INTEGER,
  weekend INTEGER,
  plays INTEGER,
  members TEXT
);
CREATE TABLE IF NOT EXISTS blocked (
  kind TEXT NOT NULL,
  key TEXT NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (kind, key)
);
CREATE TABLE IF NOT EXISTS learner (
  id INTEGER PRIMARY KEY CHECK (id = 0),
  weights TEXT NOT NULL
);";

/// A song as the main process describes it.
#[napi(object)]
#[derive(Clone)]
pub struct TasteSong {
    pub key: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_key: String,
    pub album: String,
    pub album_key: Option<String>,
    pub artwork: Option<String>,
    pub duration_ms: u32,
    pub video_id: Option<String>,
    pub is_file: bool,
}

impl From<TasteSong> for Song {
    fn from(s: TasteSong) -> Self {
        Self {
            key: s.key,
            id: s.id,
            title: s.title,
            artist: s.artist,
            artist_key: s.artist_key,
            album: s.album,
            album_key: s.album_key,
            artwork: s.artwork,
            duration_ms: s.duration_ms,
            video_id: s.video_id,
            is_file: s.is_file,
        }
    }
}

impl From<Song> for TasteSong {
    fn from(s: Song) -> Self {
        Self {
            key: s.key,
            id: s.id,
            title: s.title,
            artist: s.artist,
            artist_key: s.artist_key,
            album: s.album,
            album_key: s.album_key,
            artwork: s.artwork,
            duration_ms: s.duration_ms,
            video_id: s.video_id,
            is_file: s.is_file,
        }
    }
}

#[napi(object)]
pub struct TasteListen {
    pub song: TasteSong,
    /// finished, played, skipped_late, skipped_early, replayed, failed or imported.
    pub outcome: String,
    /// listener, taste, party or imported.
    pub source: String,
    /// Seconds since the Unix epoch.
    pub at: i64,
    /// The listener's local hour, 0–23.
    pub hour: u32,
    pub weekend: bool,
    /// For imported totals: the plays they stand for.
    pub plays: Option<u32>,
}

#[napi(object)]
pub struct TasteRequest {
    /// autoplay, discover or because (mixes have `mix_songs`).
    pub mode: String,
    pub seeds: Vec<String>,
    pub radio: Vec<TasteSong>,
    pub locals: Vec<TasteSong>,
    pub exclude: Vec<String>,
    pub available: Option<Vec<String>>,
    pub offline: bool,
    pub limit: u32,
    pub now: i64,
    pub hour: u32,
    pub weekend: bool,
    /// Same seed, same answer: the day for mixes, the session for AutoPlay.
    pub seed: i64,
}

#[napi(object)]
pub struct TastePick {
    pub song: TasteSong,
    pub score: f64,
    /// because, artist, time, rediscover, new or library.
    pub reason: String,
    pub about: Option<String>,
    pub is_new: bool,
}

#[napi(object)]
pub struct TasteMix {
    /// Lasting while its anchor artist leads it.
    pub id: u32,
    /// "<anchor artist> Mix".
    pub name: String,
    pub artists: Vec<String>,
    /// Its artists' keys, the anchor first: hand these back to `mix_songs`.
    pub members: Vec<String>,
    /// Songs its radio grows from today.
    pub seeds: Vec<TasteSong>,
    /// Songs whose covers make its mosaic.
    pub covers: Vec<TasteSong>,
}

#[napi(object)]
pub struct TasteMoreLike {
    pub artist: String,
    pub seed: TasteSong,
}

#[napi(object)]
pub struct TastePartyMember {
    pub id: String,
    /// This device's own listener, scored by their own Taste.
    pub own: bool,
}

#[napi(object)]
pub struct TastePartyRequest {
    /// Who is in the room and connected.
    pub members: Vec<TastePartyMember>,
    /// The seed's YouTube radio, in YouTube's order.
    pub radio: Vec<TasteSong>,
    /// Song keys already in the party's queue or played.
    pub exclude: Vec<String>,
    pub limit: u32,
    pub now: i64,
}

#[napi(object)]
pub struct TastePartyPick {
    pub song: TasteSong,
    /// The member this one is most for, when clearly one: "for Ana".
    pub for_member: Option<String>,
}

#[napi(object)]
pub struct TasteBlocked {
    /// song or artist.
    pub kind: String,
    pub key: String,
    pub name: String,
}

#[napi(object)]
pub struct TasteShuffleSong {
    pub key: String,
    pub artist_key: String,
}

#[napi(object)]
pub struct TasteStats {
    pub listens: u32,
    pub songs: u32,
    pub artists: u32,
    /// Suggestions the scorer has learned from.
    pub trained: u32,
}

struct Inner {
    conn: Connection,
    model: Model,
    /// Listen together, while in a party: in memory only, never in taste.db.
    party: group::Party,
}

#[napi]
pub struct Taste {
    inner: Mutex<Inner>,
    recovered: bool,
}

fn bad(what: &str) -> Error {
    Error::new(Status::InvalidArg, format!("taste: {what}"))
}

fn song_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Song> {
    Ok(Song {
        key: row.get(0)?,
        id: row.get(1)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        artist_key: row.get(4)?,
        album: row.get(5)?,
        artwork: row.get(6)?,
        duration_ms: row.get(7)?,
        video_id: row.get(8)?,
        is_file: row.get(9)?,
        album_key: row.get(10)?,
    })
}

/// Keeps a file's row over its stream's, as the model does.
fn save_song(conn: &Connection, s: &Song) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO songs (key, id, title, artist, artist_key, album, artwork, duration_ms, video_id, is_file, album_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(key) DO UPDATE SET id = excluded.id, title = excluded.title, artist = excluded.artist,
           artist_key = excluded.artist_key, album = excluded.album, artwork = excluded.artwork,
           duration_ms = excluded.duration_ms, video_id = COALESCE(excluded.video_id, songs.video_id),
           is_file = excluded.is_file, album_key = excluded.album_key
         WHERE songs.is_file = 0 OR excluded.is_file = 1",
    )?
    .execute(params![
        s.key, s.id, s.title, s.artist, s.artist_key, s.album, s.artwork, s.duration_ms, s.video_id, s.is_file,
        s.album_key
    ])?;
    if !s.is_file && s.video_id.is_some() {
        conn.prepare_cached("UPDATE songs SET video_id = ?2 WHERE key = ?1 AND video_id IS NULL")?
            .execute(params![s.key, s.video_id])?;
    }
    Ok(())
}

/// Adds columns that later versions introduced.
fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let has: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_table_info('songs') WHERE name = 'album_key'",
        [],
        |r| r.get(0),
    )?;
    if !has {
        conn.execute_batch("ALTER TABLE songs ADD COLUMN album_key TEXT")?;
    }
    Ok(())
}

/// Events kept as they are; older ones fold into one total per song.
const KEEP_FOR_S: i64 = 2 * 365 * rewards::DAY;
const MAX_EVENTS: i64 = 100_000;

/// Opens, checks and loads the store; any error means it is damaged.
fn open(path: &str, now: i64) -> rusqlite::Result<(Connection, Model)> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
            Some(check),
        ));
    }
    conn.execute_batch(SCHEMA)?;
    migrate(&conn)?;
    fold(&conn, now)?;
    let model = load(&conn)?;
    Ok((conn, model))
}

/// Folds events older than two years, and the oldest past 100,000, into one
/// `imported` listen per song, so the log can't grow forever. What was kept
/// stays liked; who played what next that long ago is let go.
fn fold(conn: &Connection, now: i64) -> rusqlite::Result<()> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
    let over = (total - MAX_EVENTS).max(0);
    let last_over: i64 = if over > 0 {
        conn.query_row(
            "SELECT seq FROM events ORDER BY seq LIMIT 1 OFFSET ?1",
            params![over - 1],
            |r| r.get(0),
        )?
    } else {
        0
    };
    let cutoff = now - KEEP_FOR_S;
    let old: i64 = conn.query_row(
        "SELECT COUNT(*) FROM events WHERE at < ?1 OR seq <= ?2",
        params![cutoff, last_over],
        |r| r.get(0),
    )?;
    if old == 0 {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let kept: Vec<(String, i64, i64)> = tx
        .prepare(
            "SELECT key,
               SUM(CASE WHEN outcome = 'imported' THEN plays ELSE 1 END), MAX(at)
             FROM events
             WHERE kind = 'listen' AND outcome IN ('finished', 'played', 'replayed', 'imported')
               AND (at < ?1 OR seq <= ?2)
             GROUP BY key",
        )?
        .query_map(params![cutoff, last_over], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        "DELETE FROM events WHERE at < ?1 OR seq <= ?2",
        params![cutoff, last_over],
    )?;
    for (key, plays, at) in kept {
        tx.execute(
            "INSERT INTO events (kind, key, outcome, source, at, hour, weekend, plays)
             VALUES ('listen', ?1, 'imported', 'imported', ?2, 12, 0, ?3)",
            params![key, at, plays.clamp(1, 10_000)],
        )?;
    }
    tx.commit()
}

/// Replays the log into a fresh model.
fn load(conn: &Connection) -> rusqlite::Result<Model> {
    let mut model = Model::new(Layers::ALL);
    let songs: HashMap<String, Song> = conn
        .prepare("SELECT key, id, title, artist, artist_key, album, artwork, duration_ms, video_id, is_file, album_key FROM songs")?
        .query_map([], song_from_row)?
        .map(|r| r.map(|s| (s.key.clone(), s)))
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt = conn.prepare(
        "SELECT kind, key, outcome, source, at, hour, weekend, plays, members FROM events ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let kind: String = r.get(0)?;
        let Some(song) = songs.get(&r.get::<_, String>(1)?) else {
            continue;
        };
        match kind.as_str() {
            "listen" => {
                let (Some(outcome), Some(source)) = (
                    r.get::<_, Option<String>>(2)?
                        .as_deref()
                        .and_then(Outcome::parse),
                    r.get::<_, Option<String>>(3)?
                        .as_deref()
                        .and_then(Source::parse),
                ) else {
                    continue;
                };
                model.apply(&Listen {
                    song: song.clone(),
                    outcome,
                    source,
                    at: r.get(4)?,
                    hour: r.get::<_, Option<u8>>(5)?.unwrap_or(12).min(23),
                    weekend: r.get::<_, Option<bool>>(6)?.unwrap_or(false),
                    plays: r.get::<_, Option<u32>>(7)?.unwrap_or(1),
                });
            }
            "pool" => {
                let members: Vec<Song> = r
                    .get::<_, Option<String>>(8)?
                    .unwrap_or_default()
                    .split('\n')
                    .filter_map(|k| songs.get(k).cloned())
                    .collect();
                model.pool(song, &members);
            }
            _ => {}
        }
    }
    let blocked: Vec<(String, String, i64)> = conn
        .prepare("SELECT kind, key, at FROM blocked")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (kind, key, at) in blocked {
        model.block(kind == "artist", &key, at);
    }
    if let Ok(text) = conn.query_row("SELECT weights FROM learner WHERE id = 0", [], |r| {
        r.get::<_, String>(0)
    }) {
        model.learner = learner::Learner::from_text(&text);
    }
    Ok(model)
}

fn block_kind(kind: &str) -> Result<bool> {
    match kind {
        "artist" => Ok(true),
        "song" => Ok(false),
        _ => Err(bad("kind is song or artist")),
    }
}

#[napi]
impl Taste {
    #[napi(constructor)]
    pub fn new(path: String) -> Result<Self> {
        // A damaged store must never stop wavebit from starting: it is moved
        // aside and Taste starts fresh (`recovered` says so, once).
        let (conn, model, recovered) = match open(&path, crate::now_secs()) {
            Ok((conn, model)) => (conn, model, false),
            Err(_) => {
                let aside = format!("{path}.broken-{}", crate::now_secs());
                std::fs::rename(&path, &aside)
                    .map_err(|e| Error::new(Status::GenericFailure, format!("taste: {e}")))?;
                for extra in ["-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{path}{extra}"));
                }
                let (conn, model) = open(&path, crate::now_secs()).map_err(db_err)?;
                (conn, model, true)
            }
        };
        Ok(Self {
            inner: Mutex::new(Inner {
                conn,
                model,
                party: group::Party::default(),
            }),
            recovered,
        })
    }

    /// The store was damaged and Taste started fresh this launch.
    #[napi(getter)]
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    fn inner(&self) -> Result<MutexGuard<'_, Inner>> {
        self.inner
            .lock()
            .map_err(|_| Error::new(Status::GenericFailure, "taste: lock poisoned"))
    }

    /// Learns from one listen. True when AutoPlay should drop the songs it
    /// queued and start again from what the listener last kept.
    #[napi]
    pub fn record(&self, listen: TasteListen) -> Result<bool> {
        let outcome = Outcome::parse(&listen.outcome).ok_or_else(|| bad("unknown outcome"))?;
        let source = Source::parse(&listen.source).ok_or_else(|| bad("unknown source"))?;
        let song: Song = listen.song.into();
        let mut inner = self.inner()?;
        let Inner { conn, model, .. } = &mut *inner;
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        save_song(&tx, &song).map_err(db_err)?;
        tx.execute(
            "INSERT INTO events (kind, key, outcome, source, at, hour, weekend, plays)
             VALUES ('listen', ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                song.key,
                outcome.name(),
                source.name(),
                listen.at,
                listen.hour.min(23),
                listen.weekend,
                listen.plays.unwrap_or(1)
            ],
        )
        .map_err(db_err)?;
        let trained = model.learner.n;
        let reseed = model.apply(&Listen {
            song,
            outcome,
            source,
            at: listen.at,
            hour: listen.hour.min(23) as u8,
            weekend: listen.weekend,
            plays: listen.plays.unwrap_or(1),
        });
        if model.learner.n != trained {
            tx.execute(
                "INSERT INTO learner (id, weights) VALUES (0, ?1)
                 ON CONFLICT(id) DO UPDATE SET weights = excluded.weights",
                params![model.learner.to_text()],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(reseed)
    }

    /// Learns which songs and artists a YouTube radio puts together.
    #[napi]
    pub fn pool(&self, seed: TasteSong, members: Vec<TasteSong>, at: i64) -> Result<()> {
        let seed: Song = seed.into();
        let members: Vec<Song> = members.into_iter().map(Into::into).collect();
        let mut inner = self.inner()?;
        let Inner { conn, model, .. } = &mut *inner;
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        for s in std::iter::once(&seed).chain(&members) {
            save_song(&tx, s).map_err(db_err)?;
        }
        let keys: Vec<&str> = members.iter().map(|m| m.key.as_str()).collect();
        tx.execute(
            "INSERT INTO events (kind, key, at, members) VALUES ('pool', ?1, ?2, ?3)",
            params![seed.key, at, keys.join("\n")],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        model.pool(&seed, &members);
        Ok(())
    }

    /// What to play next, best first, each with its reason.
    #[napi]
    pub fn next(&self, req: TasteRequest) -> Result<Vec<TastePick>> {
        let mode = match req.mode.as_str() {
            "autoplay" => Mode::AutoPlay,
            "discover" => Mode::Discover,
            "because" => Mode::Because,
            _ => return Err(bad("unknown mode")),
        };
        let request = Request {
            mode,
            seeds: req.seeds,
            radio: req.radio.into_iter().map(Into::into).collect(),
            locals: req.locals.into_iter().map(Into::into).collect(),
            exclude: req.exclude,
            available: req.available,
            offline: req.offline,
            limit: req.limit.clamp(1, 100) as usize,
            now: req.now,
            hour: req.hour.min(23) as u8,
            weekend: req.weekend,
            seed: req.seed as u64,
        };
        let picks = self.inner()?.model.next(&request);
        Ok(picks
            .into_iter()
            .map(|p| TastePick {
                song: p.song.into(),
                score: p.score,
                reason: p.reason.name().to_owned(),
                about: p.about,
                is_new: p.is_new,
            })
            .collect())
    }

    /// The song "Because you played" is about, or null.
    #[napi]
    pub fn because_seed(&self, now: i64, skip: Vec<String>) -> Result<Option<TasteSong>> {
        Ok(self.inner()?.model.because_seed(now, &skip).map(Into::into))
    }

    /// The listener's mixes: one per taste community, with songs to start from.
    #[napi]
    pub fn mixes(&self, now: i64) -> Result<Vec<TasteMix>> {
        let day = now.div_euclid(rewards::DAY);
        Ok(self
            .inner()?
            .model
            .mixes(now, day)
            .into_iter()
            .map(|m| TasteMix {
                id: m.id,
                name: m.name,
                artists: m.artists,
                members: m.members,
                seeds: m.seeds.into_iter().map(Into::into).collect(),
                covers: m.covers.into_iter().map(Into::into).collect(),
            })
            .collect())
    }

    /// A mix's songs for today: favourites, new ones from `radio`, and ones
    /// loved and not heard lately, from its `members` (the artist keys `mixes`
    /// gave). `seed` fixes the draw (the day, or a Refresh).
    #[napi]
    pub fn mix_songs(
        &self,
        members: Vec<String>,
        radio: Vec<TasteSong>,
        now: i64,
        seed: i64,
    ) -> Result<Vec<TastePick>> {
        let members: Vec<String> = members.into_iter().filter(|k| k.len() <= 500).take(64).collect();
        let radio: Vec<Song> = radio.into_iter().map(Into::into).collect();
        let picks = self.inner()?.model.mix_songs(&members, &radio, now, seed as u64);
        Ok(picks
            .into_iter()
            .map(|p| TastePick {
                song: p.song.into(),
                score: p.score,
                reason: p.reason.name().to_owned(),
                about: p.about,
                is_new: p.is_new,
            })
            .collect())
    }

    /// "More like …": the artist played most this week and a song of theirs,
    /// not `avoid` (the Because row's seed).
    #[napi]
    pub fn more_like(&self, now: i64, avoid: Option<String>) -> Result<Option<TasteMoreLike>> {
        Ok(self
            .inner()?
            .model
            .more_like(now, avoid.as_deref())
            .map(|(artist, seed)| TasteMoreLike {
                artist,
                seed: seed.into(),
            }))
    }

    /// "Not for me": `kind` is song or artist, `key` its key.
    #[napi]
    pub fn block(&self, kind: String, key: String, at: i64) -> Result<()> {
        let artist = block_kind(&kind)?;
        let mut inner = self.inner()?;
        inner
            .conn
            .execute(
                "INSERT INTO blocked (kind, key, at) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
                params![kind, key, at],
            )
            .map_err(db_err)?;
        inner.model.block(artist, &key, at);
        Ok(())
    }

    /// Undoes "Not for me". The artist's extra dislike stays until it fades,
    /// so it is replayed fresh from the log.
    #[napi]
    pub fn unblock(&self, kind: String, key: String) -> Result<()> {
        block_kind(&kind)?;
        let mut inner = self.inner()?;
        inner
            .conn
            .execute(
                "DELETE FROM blocked WHERE kind = ?1 AND key = ?2",
                params![kind, key],
            )
            .map_err(db_err)?;
        let model = load(&inner.conn).map_err(db_err)?;
        inner.model = model;
        Ok(())
    }

    /// A shuffled order for a list: each artist spread through it, songs
    /// heard lately towards the end. Returns indices into `songs`.
    #[napi]
    pub fn shuffle(&self, songs: Vec<TasteShuffleSong>, now: i64, seed: i64) -> Result<Vec<u32>> {
        if songs.len() > 10_000 {
            return Err(bad("too many songs to shuffle"));
        }
        let songs: Vec<(String, String)> =
            songs.into_iter().map(|s| (s.key, s.artist_key)).collect();
        let order = self.inner()?.model.shuffle(&songs, now, seed as u64);
        Ok(order.into_iter().map(|i| i as u32).collect())
    }

    /// For each of Taste's queued songs (by key), whether it still belongs
    /// after the listener's latest skips and "Not for me".
    #[napi]
    pub fn keep_queued(&self, keys: Vec<String>, now: i64) -> Result<Vec<bool>> {
        Ok(self.inner()?.model.keep_queued(&keys, now))
    }

    /// What the party saw a member do: "started", "skipped" or
    /// "reaction:<id>" with an id from `PARTY_REACTIONS`.
    #[napi]
    pub fn party_signal(&self, member_id: String, song: TasteSong, signal: String) -> Result<()> {
        let signal = match signal.as_str() {
            "started" => group::Signal::Started,
            "skipped" => group::Signal::Skipped,
            other => group::Signal::Reacted(
                other
                    .strip_prefix("reaction:")
                    .and_then(group::Reaction::parse)
                    .ok_or_else(|| bad("unknown party signal"))?,
            ),
        };
        if member_id.is_empty() || member_id.len() > 64 {
            return Err(bad("member id"));
        }
        self.inner()?
            .party
            .signal(&member_id, &song.key, &song.artist_key, signal);
        Ok(())
    }

    /// The party's next songs, picked fairly for everyone in the room.
    #[napi]
    pub fn party_pick(&self, req: TastePartyRequest) -> Result<Vec<TastePartyPick>> {
        let mut inner = self.inner()?;
        let Inner { model, party, .. } = &mut *inner;
        let radio: Vec<TasteSong> = req
            .radio
            .into_iter()
            .filter(|s| !req.exclude.contains(&s.key))
            .collect();
        let n = radio.len().max(1) as f64;
        let candidates: Vec<group::Candidate> = radio
            .iter()
            .enumerate()
            .map(|(i, s)| group::Candidate {
                key: &s.key,
                artist_key: &s.artist_key,
                fit: 1.0 - i as f64 / n,
            })
            .collect();
        let own: Vec<f64> = radio
            .iter()
            .map(|s| model.lean(&s.key, &s.artist_key, req.now))
            .collect();
        let members: Vec<group::Member> = req
            .members
            .iter()
            .take(64)
            .map(|m| group::Member {
                id: &m.id,
                own: m.own.then_some(own.as_slice()),
            })
            .collect();
        let related = |a: &str, b: &str| model.related(a, b);
        let picks = party.pick(
            &members,
            &candidates,
            req.limit.clamp(1, 50) as usize,
            &related,
        );
        Ok(picks
            .into_iter()
            .map(|p| TastePartyPick {
                song: radio[p.index].clone(),
                for_member: p.for_member,
            })
            .collect())
    }

    /// The song the party's next radio should grow from: one loved by the
    /// member the room has served least. Null until someone has loved one.
    #[napi]
    pub fn party_seed(&self, present: Vec<String>) -> Result<Option<String>> {
        let present: Vec<&str> = present.iter().map(String::as_str).collect();
        Ok(self.inner()?.party.seed(&present))
    }

    /// Forgets the party: called when leaving or when it ends.
    #[napi]
    pub fn party_end(&self) -> Result<()> {
        self.inner()?.party = group::Party::default();
        Ok(())
    }

    /// What Taste knows about a song, by its key.
    #[napi]
    pub fn song(&self, key: String) -> Result<Option<TasteSong>> {
        Ok(self.inner()?.model.song(&key).cloned().map(Into::into))
    }

    /// Everything marked "Not for me", artists first, with names to show.
    #[napi]
    pub fn blocked(&self) -> Result<Vec<TasteBlocked>> {
        Ok(self
            .inner()?
            .model
            .blocked()
            .into_iter()
            .map(|(artist, key, name)| TasteBlocked {
                kind: if artist { "artist" } else { "song" }.to_owned(),
                key,
                name,
            })
            .collect())
    }

    #[napi]
    pub fn stats(&self) -> Result<TasteStats> {
        let inner = self.inner()?;
        Ok(TasteStats {
            listens: inner.model.listens,
            songs: inner.model.songs_known() as u32,
            artists: inner.model.artists_known() as u32,
            trained: inner.model.learner.n,
        })
    }

    /// Forgets everything Taste learned.
    #[napi]
    pub fn clear(&self) -> Result<()> {
        let mut inner = self.inner()?;
        inner
            .conn
            .execute_batch("DELETE FROM events; DELETE FROM songs; DELETE FROM blocked; DELETE FROM learner; VACUUM;")
            .map_err(db_err)?;
        inner.model = Model::new(Layers::ALL);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::tests::{NOW, song};

    fn temp(name: &str) -> (std::path::PathBuf, Taste) {
        let dir = std::env::temp_dir().join(format!("wavebit-taste-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let taste = Taste::new(dir.join("taste.db").to_string_lossy().into_owned()).unwrap();
        (dir, taste)
    }

    fn listen(s: &Song, outcome: &str, source: &str, at: i64) -> TasteListen {
        TasteListen {
            song: s.clone().into(),
            outcome: outcome.into(),
            source: source.into(),
            at,
            hour: 21,
            weekend: false,
            plays: None,
        }
    }

    fn request(mode: &str) -> TasteRequest {
        TasteRequest {
            mode: mode.into(),
            seeds: vec![],
            radio: vec![],
            locals: vec![],
            exclude: vec![],
            available: None,
            offline: false,
            limit: 10,
            now: NOW,
            hour: 21,
            weekend: false,
            seed: 1,
        }
    }

    #[test]
    fn the_log_survives_a_restart() {
        let (dir, taste) = temp("restart");
        let a = song("a", "A");
        let b = song("b", "B");
        taste
            .record(listen(&a, "finished", "listener", NOW - 100))
            .unwrap();
        taste
            .record(listen(&b, "skipped_early", "listener", NOW - 50))
            .unwrap();
        taste
            .pool(a.clone().into(), vec![song("c", "C").into()], NOW)
            .unwrap();
        taste.block("artist".into(), "b".into(), NOW).unwrap();
        let before = taste.stats().unwrap();
        drop(taste);

        let again = Taste::new(dir.join("taste.db").to_string_lossy().into_owned()).unwrap();
        let after = again.stats().unwrap();
        assert_eq!(after.listens, before.listens);
        assert_eq!(after.songs, 3);
        let picks = again.next(request("autoplay")).unwrap();
        assert!(
            picks.iter().any(|p| p.song.key == "c"),
            "the radio link came back"
        );
        assert!(picks.iter().all(|p| p.song.artist_key != "b"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_party_is_picked_for_and_forgotten() {
        let (dir, taste) = temp("party");
        let radio: Vec<TasteSong> = (0..12)
            .map(|i| song(&format!("r{i}"), &format!("A{}", i % 6)).into())
            .collect();
        taste
            .party_signal("ana".into(), radio[0].clone(), "started".into())
            .unwrap();
        taste
            .party_signal("ben".into(), radio[1].clone(), "reaction:fire".into())
            .unwrap();
        assert!(
            taste
                .party_signal("ben".into(), radio[1].clone(), "reaction:<b>".into())
                .is_err()
        );
        let req = || TastePartyRequest {
            members: vec![
                TastePartyMember {
                    id: "ana".into(),
                    own: false,
                },
                TastePartyMember {
                    id: "ben".into(),
                    own: false,
                },
                TastePartyMember {
                    id: "me".into(),
                    own: true,
                },
            ],
            radio: radio.clone(),
            exclude: vec!["r0".into()],
            limit: 5,
            now: NOW,
        };
        let picks = taste.party_pick(req()).unwrap();
        assert_eq!(picks.len(), 5);
        assert!(picks.iter().all(|p| p.song.key != "r0"));
        assert!(
            taste
                .party_seed(vec!["ana".into(), "ben".into()])
                .unwrap()
                .is_some()
        );
        taste.party_end().unwrap();
        assert_eq!(
            taste.party_seed(vec!["ana".into(), "ben".into()]).unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_store_is_moved_aside_and_taste_starts_fresh() {
        let dir = std::env::temp_dir().join(format!("wavebit-taste-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("taste.db");
        std::fs::write(&path, b"this is not a database at all, just bytes").unwrap();
        let taste = Taste::new(path.to_string_lossy().into_owned()).unwrap();
        assert!(taste.recovered());
        assert_eq!(taste.stats().unwrap().listens, 0);
        let moved = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("taste.db.broken-")
            });
        assert!(moved);
        drop(taste);
        // A healthy store opens without recovering.
        let again = Taste::new(path.to_string_lossy().into_owned()).unwrap();
        assert!(!again.recovered());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_events_fold_into_totals_and_stay_liked() {
        let (dir, taste) = temp("fold");
        let old = song("old", "Then");
        let recent = song("new", "Now");
        let three_years = NOW - 3 * 365 * rewards::DAY;
        for i in 0..5 {
            taste
                .record(listen(&old, "finished", "listener", three_years + i))
                .unwrap();
        }
        taste
            .record(listen(&recent, "finished", "listener", NOW - 100))
            .unwrap();
        let path = dir.join("taste.db");
        drop(taste);
        // Reopen as if it were now: the old listens fold into one total.
        let conn = Connection::open(&path).unwrap();
        fold(&conn, NOW).unwrap();
        let (n, imported_plays): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN outcome = 'imported' THEN plays END), 0) FROM events WHERE key = 'old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((n, imported_plays), (1, 5));
        let model = load(&conn).unwrap();
        let id = model.song("old").map(|s| s.key.clone());
        assert_eq!(id.as_deref(), Some("old"));
        assert!(
            model.because_seed(NOW, &[]).is_some(),
            "recent listening is untouched"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn junk_is_refused() {
        let (dir, taste) = temp("junk");
        let a = song("a", "A");
        assert!(taste.record(listen(&a, "loved", "listener", NOW)).is_err());
        assert!(taste.record(listen(&a, "finished", "aliens", NOW)).is_err());
        assert!(taste.block("album".into(), "x".into(), NOW).is_err());
        assert!(
            taste.next(request("mix")).is_err(),
            "mixes have their own call"
        );
        assert_eq!(taste.stats().unwrap().listens, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unblock_and_clear() {
        let (dir, taste) = temp("clear");
        let a = song("a", "A");
        taste
            .record(listen(&a, "finished", "listener", NOW - 100))
            .unwrap();
        taste
            .pool(a.clone().into(), vec![song("c", "C").into()], NOW)
            .unwrap();
        taste.block("song".into(), "c".into(), NOW).unwrap();
        assert!(
            taste
                .next(request("autoplay"))
                .unwrap()
                .iter()
                .all(|p| p.song.key != "c")
        );
        taste.unblock("song".into(), "c".into()).unwrap();
        assert!(
            taste
                .next(request("autoplay"))
                .unwrap()
                .iter()
                .any(|p| p.song.key == "c")
        );
        taste.clear().unwrap();
        let s = taste.stats().unwrap();
        assert_eq!((s.listens, s.songs, s.trained), (0, 0, 0));
        assert!(taste.next(request("autoplay")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_kept_suggestion_trains_the_scorer_and_is_saved() {
        let (dir, taste) = temp("train");
        let a = song("a", "A");
        taste
            .record(listen(&a, "finished", "listener", NOW - 100))
            .unwrap();
        taste
            .pool(
                a.clone().into(),
                vec![song("c", "C").into(), song("d", "D").into()],
                NOW,
            )
            .unwrap();
        let picks = taste.next(request("autoplay")).unwrap();
        let first = picks.first().expect("a suggestion");
        let first_song: Song = first.song.clone().into();
        taste
            .record(listen(&first_song, "finished", "taste", NOW))
            .unwrap();
        assert_eq!(taste.stats().unwrap().trained, 1);
        drop(taste);
        let again = Taste::new(dir.join("taste.db").to_string_lossy().into_owned()).unwrap();
        assert_eq!(again.stats().unwrap().trained, 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
