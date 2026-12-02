//! The engine in memory: every layer wired together. `apply` learns from one
//! listen; `next` answers "what should play" for AutoPlay, Discover, Because
//! you played and the mixes. Nothing here touches disk or the network.

use std::collections::{HashMap, HashSet};

use super::bandit;
use super::graph::{Graph, Markov, communities};
use super::learner::{FEATURES, Features, Learner, f};
use super::memory::{Profile, forgotten, freshness};
use super::queue;
use super::rerank::{self, Candidate};
use super::rewards::{DAY, Decayed, Outcome, Source, reward};
use super::rng::Rng;
use super::session::Session;
use super::walk::{Node, STEPS, walk};

/// What Taste knows about a song, enough to play it and show it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    /// Title and first artist, folded: a file and its stream share it.
    pub key: String,
    /// What the player plays: a file's id, `youtube:<id>` or `spotify:track:<id>`.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_key: String,
    pub album: String,
    /// A library album, for Go to album.
    pub album_key: Option<String>,
    pub artwork: Option<String>,
    pub duration_ms: u32,
    pub video_id: Option<String>,
    pub is_file: bool,
}

pub struct Listen {
    pub song: Song,
    pub outcome: Outcome,
    pub source: Source,
    pub at: i64,
    /// Local hour, 0–23, and whether it is a weekend, as the listener lives it.
    pub hour: u8,
    pub weekend: bool,
    /// For imported totals: how many plays they stood for.
    pub plays: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    AutoPlay,
    /// Unplayed files, ranked.
    Discover,
    Because,
    Mix(u32),
}

pub struct Request {
    pub mode: Mode,
    /// Song keys to start from, strongest first. Empty: the session decides.
    pub seeds: Vec<String>,
    /// The seed's YouTube radio, in YouTube's order, uncapped.
    pub radio: Vec<Song>,
    /// Library files that may be suggested.
    pub locals: Vec<Song>,
    /// Song keys already queued or heard this session.
    pub exclude: Vec<String>,
    /// While offline: only these song keys or video ids (and files) can play.
    pub available: Option<Vec<String>>,
    pub offline: bool,
    pub limit: usize,
    pub now: i64,
    pub hour: u8,
    pub weekend: bool,
    pub seed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Close to the seed: "Because you played …".
    Because,
    /// "You like …".
    Artist,
    /// "You play … at this time".
    Time,
    /// Loved, not heard for a while.
    Rediscover,
    /// "New to you, like …".
    New,
    /// "From your library".
    Library,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Because => "because",
            Self::Artist => "artist",
            Self::Time => "time",
            Self::Rediscover => "rediscover",
            Self::New => "new",
            Self::Library => "library",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pick {
    pub song: Song,
    pub score: f64,
    pub reason: Reason,
    /// The song or artist the reason names.
    pub about: Option<String>,
    pub is_new: bool,
}

pub struct MixSeed {
    pub id: u32,
    pub artists: Vec<String>,
    pub seeds: Vec<Song>,
}

/// Which layers run. Everything on in the app; the simulated listener turns
/// them on one at a time to show each one earns its place.
#[derive(Clone, Copy, Debug)]
pub struct Layers {
    pub taste: bool,
    pub walk: bool,
    pub learn: bool,
    pub bandit: bool,
    pub calibrate: bool,
    pub diversify: bool,
    pub steer: bool,
    /// Play a refill in the order that flows best (`queue::flow_order`).
    pub flow: bool,
}

impl Layers {
    pub const ALL: Self = Self {
        taste: true,
        walk: true,
        learn: true,
        bandit: true,
        calibrate: true,
        diversify: true,
        steer: true,
        flow: true,
    };
    /// Today's AutoPlay: the radio in its own order, with the caps.
    #[cfg(test)]
    pub const RADIO: Self = Self {
        taste: false,
        walk: false,
        learn: false,
        bandit: false,
        calibrate: false,
        diversify: false,
        steer: false,
        flow: false,
    };
}

#[derive(Default)]
struct Interner {
    ids: HashMap<String, u32>,
    keys: Vec<String>,
}

impl Interner {
    fn id(&mut self, key: &str) -> u32 {
        if let Some(id) = self.ids.get(key) {
            return *id;
        }
        let id = self.keys.len() as u32;
        self.keys.push(key.to_owned());
        self.ids.insert(key.to_owned(), id);
        id
    }

    fn get(&self, key: &str) -> Option<u32> {
        self.ids.get(key).copied()
    }
}

// How strongly each kind of link leads the walk on.
const LEAD_SESSION: f64 = 1.0;
const LEAD_RADIO: f64 = 1.0;
const LEAD_NEXT: f64 = 1.5;
const LEAD_ARTIST: f64 = 0.4;
const LEAD_ARTIST_ARTIST: f64 = 0.6;
const LEAD_ARTIST_SONGS: f64 = 1.0;
/// Walk results added as candidates beyond the radio and the library.
const WALK_CANDIDATES: usize = 200;
const REDISCOVER_CANDIDATES: usize = 20;
const MIX_MIN_ARTISTS: usize = 3;
const MAX_MIXES: usize = 6;
const MIX_NOVELTY: f64 = 0.25;
const PENDING_LIMIT: usize = 2_000;
/// How much likeness to songs already picked costs. Light: the per-artist
/// caps already spread a list, and more cost skips in the simulation.
const DIVERSITY: f64 = 0.05;

#[derive(Default)]
pub struct Model {
    pub layers: Option<Layers>,
    songs: Interner,
    artists: Interner,
    meta: HashMap<u32, Song>,
    song_artist: HashMap<u32, u32>,
    artist_songs: HashMap<u32, HashSet<u32>>,
    artist_name: HashMap<u32, String>,
    song_profile: HashMap<u32, Profile>,
    artist_profile: HashMap<u32, Profile>,
    heard_together: Graph,
    same_radio: Graph,
    artist_links: Graph,
    played_next: Markov,
    pub learner: Learner,
    blocked_songs: HashSet<u32>,
    blocked_artists: HashSet<u32>,
    failed: HashMap<u32, i64>,
    session: Session,
    /// Features of songs Taste suggested, until their outcome is known.
    pending: HashMap<u32, Features>,
    new_kept: Decayed,
    new_skipped: Decayed,
    communities: Option<HashMap<u32, u32>>,
    pub listens: u32,
}

fn sum_to(mut items: Vec<(Node, f64)>, total: f64) -> Vec<(Node, f64)> {
    let sum: f64 = items.iter().map(|(_, w)| w).sum();
    if sum > 0.0 {
        for (_, w) in &mut items {
            *w *= total / sum;
        }
    }
    items
}

impl Model {
    pub fn new(layers: Layers) -> Self {
        Self {
            layers: Some(layers),
            ..Self::default()
        }
    }

    fn layers(&self) -> Layers {
        self.layers.unwrap_or(Layers::ALL)
    }

    /// Learns a song's id and details. A file keeps its place over its stream.
    pub fn register(&mut self, song: &Song) -> u32 {
        let id = self.songs.id(&song.key);
        let artist = self.artists.id(&song.artist_key);
        self.song_artist.insert(id, artist);
        self.artist_songs.entry(artist).or_default().insert(id);
        self.artist_name
            .entry(artist)
            .or_insert_with(|| song.artist.clone());
        match self.meta.get_mut(&id) {
            Some(known) if known.is_file && !song.is_file => {
                if known.video_id.is_none() {
                    known.video_id.clone_from(&song.video_id);
                }
            }
            _ => {
                self.meta.insert(id, song.clone());
            }
        }
        id
    }

    #[cfg(test)]
    pub fn song_meta(&self, key: &str) -> Option<&Song> {
        self.meta.get(&self.songs.get(key)?)
    }

    pub fn songs_known(&self) -> usize {
        self.meta.len()
    }

    pub fn artists_known(&self) -> usize {
        self.artist_profile.len()
    }

    /// Learns from one listen. True when AutoPlay should drop what it queued
    /// and start again (two of its songs skipped in a row).
    pub fn apply(&mut self, l: &Listen) -> bool {
        let id = self.register(&l.song);
        let artist = self.song_artist[&id];
        if l.outcome == Outcome::Failed {
            self.failed.insert(id, l.at);
            self.pending.remove(&id);
            return false;
        }
        self.listens += 1;
        let (pos, neg) = reward(l.outcome, l.source, l.plays);
        let early = l.outcome == Outcome::SkippedEarly && neg > 0.0;
        let was_new = !self.song_profile.get(&id).is_some_and(Profile::heard);
        self.song_profile
            .entry(id)
            .or_default()
            .record(pos, neg, early, l.at, l.hour, l.weekend);
        self.artist_profile
            .entry(artist)
            .or_default()
            .record(pos, neg, early, l.at, l.hour, l.weekend);
        self.communities = None;

        let judged = l.outcome.positive() || l.outcome.skip();
        if l.source == Source::Taste && was_new && judged {
            if l.outcome.positive() {
                self.new_kept.add(1.0, l.at)
            } else {
                self.new_skipped.add(1.0, l.at)
            }
        }
        if let Some(x) = self.pending.remove(&id)
            && l.source == Source::Taste
            && judged
            && self.layers().learn
        {
            self.learner.update(&x, l.outcome.positive());
        }
        if l.source == Source::Imported {
            return false;
        }
        let seen = self
            .session
            .observe(id, l.outcome, l.source, pos.min(1.5), l.at, was_new);
        if l.outcome.positive() {
            for (other, w, distance) in seen.together {
                let w = pos.min(1.5) * w / distance as f64;
                self.heard_together.add(id, other, w);
                let other_artist = self.song_artist[&other];
                self.artist_links.add(artist, other_artist, 0.5 * w);
            }
            if let Some(prev) = seen.after {
                self.played_next.add(prev, id);
            }
        }
        seen.reseed && self.layers().steer
    }

    /// Learns from a YouTube radio: its songs go with the seed and its artists
    /// go with each other. This is how the world's taste reaches the graph.
    pub fn pool(&mut self, seed: &Song, members: &[Song]) {
        let s = self.register(seed);
        let ids: Vec<u32> = members.iter().map(|m| self.register(m)).collect();
        let n = ids.len().max(1) as f64;
        let mut artists: Vec<u32> = vec![self.song_artist[&s]];
        for (rank, id) in ids.iter().enumerate() {
            self.same_radio.add(s, *id, 1.0 - rank as f64 / n);
            let a = self.song_artist[id];
            if !artists.contains(&a) {
                artists.push(a);
            }
        }
        let w = 1.0 / artists.len() as f64;
        for i in 0..artists.len() {
            for j in (i + 1)..artists.len() {
                self.artist_links.add(artists[i], artists[j], w);
            }
        }
        self.communities = None;
    }

    /// "Not for me": never suggested again, and an artist also counts as
    /// strongly disliked, so its neighbours lose a little too.
    pub fn block(&mut self, artist: bool, key: &str, at: i64) {
        if artist {
            let id = self.artists.id(key);
            self.blocked_artists.insert(id);
            let p = self.artist_profile.entry(id).or_default();
            p.neg.add(2.0, at);
        } else {
            let id = self.songs.id(key);
            self.blocked_songs.insert(id);
        }
    }

    fn taste_of(&self, song: u32, now: i64) -> f64 {
        self.song_profile.get(&song).map_or(0.0, |p| p.taste(now))
    }

    fn artist_taste(&self, artist: u32, now: i64) -> f64 {
        self.artist_profile
            .get(&artist)
            .map_or(0.0, |p| p.taste(now))
    }

    fn heard(&self, song: u32) -> bool {
        self.song_profile.get(&song).is_some_and(Profile::heard)
    }

    /// Not to be suggested: blocked, skipped early twice in 30 days, or failed lately.
    fn shut_out(&self, song: u32, now: i64) -> bool {
        let artist = self.song_artist.get(&song);
        self.blocked_songs.contains(&song)
            || artist.is_some_and(|a| self.blocked_artists.contains(a))
            || self
                .song_profile
                .get(&song)
                .is_some_and(|p| p.early_skips_since(now - 30 * DAY) >= 2)
            || self.failed.get(&song).is_some_and(|t| now - t < 30 * DAY)
    }

    /// Where the walk goes from a node: each kind of link gets its share.
    fn edges(&self, node: Node, now: i64) -> Vec<(Node, f64)> {
        match node {
            Node::Song(s) => {
                if self.shut_out(s, now) {
                    return vec![];
                }
                let together = self
                    .heard_together
                    .neighbours(s)
                    .map(|(t, _)| (Node::Song(t), self.heard_together.cosine(s, t)))
                    .collect();
                let radio = self
                    .same_radio
                    .neighbours(s)
                    .map(|(t, _)| (Node::Song(t), self.same_radio.cosine(s, t)))
                    .collect();
                let next = self
                    .played_next
                    .next(s)
                    .map(|(t, _)| (Node::Song(t), self.played_next.p(s, t)))
                    .collect();
                let mut out = sum_to(together, LEAD_SESSION);
                out.extend(sum_to(radio, LEAD_RADIO));
                out.extend(sum_to(next, LEAD_NEXT));
                if let Some(a) = self.song_artist.get(&s) {
                    out.push((Node::Artist(*a), LEAD_ARTIST));
                }
                out
            }
            Node::Artist(a) => {
                if self.blocked_artists.contains(&a) {
                    return vec![];
                }
                let others = self
                    .artist_links
                    .neighbours(a)
                    .map(|(b, _)| (Node::Artist(b), self.artist_links.cosine(a, b)))
                    .collect();
                let songs = self
                    .artist_songs
                    .get(&a)
                    .into_iter()
                    .flatten()
                    .map(|s| (Node::Song(*s), 1.0 + 2.0 * self.taste_of(*s, now).max(0.0)))
                    .collect();
                let mut out = sum_to(others, LEAD_ARTIST_ARTIST);
                out.extend(sum_to(songs, LEAD_ARTIST_SONGS));
                out
            }
        }
    }

    /// The listener's taste communities, recomputed when anything changed.
    fn communities(&mut self) -> &HashMap<u32, u32> {
        if self.communities.is_none() {
            let liked: HashSet<u32> = self
                .artist_profile
                .iter()
                .filter(|(_, p)| p.n_pos > 0)
                .map(|(a, _)| *a)
                .collect();
            self.communities = Some(communities(&self.artist_links, &|a| liked.contains(&a), 1));
        }
        self.communities.as_ref().expect("just computed")
    }

    /// Most liked songs, best first, optionally from one community only.
    fn top_songs(&mut self, n: usize, now: i64, community: Option<u32>) -> Vec<u32> {
        let comm = community.map(|_| self.communities().clone());
        let mut all: Vec<(u32, f64)> = self
            .song_profile
            .iter()
            .filter(|(s, p)| p.taste(now) > 0.0 && !self.shut_out(**s, now))
            .filter(|(s, _)| match (&comm, community) {
                (Some(map), Some(c)) => {
                    self.song_artist.get(s).and_then(|a| map.get(a)) == Some(&c)
                }
                _ => true,
            })
            .map(|(s, p)| (*s, p.pos.blend(now)))
            .collect();
        all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        all.into_iter().take(n).map(|(s, _)| s).collect()
    }

    /// Where the listener's listening goes lately, at this time of day, per
    /// community. Lately, not always: calibrating to last year's taste would
    /// hold back a new one. At this hour: night music doesn't belong in the
    /// afternoon's share just because it is loved at night.
    fn listening_mix(&mut self, now: i64, hour: u8, weekend: bool) -> HashMap<u32, f64> {
        let comm = self.communities().clone();
        let mut mix: HashMap<u32, f64> = HashMap::new();
        for (a, p) in &self.artist_profile {
            if let Some(c) = comm.get(a) {
                let lately = (p.pos.short(now) - p.neg.short(now)).max(0.0);
                *mix.entry(*c).or_default() += lately * (1.0 + p.time_match(hour, weekend));
            }
        }
        let total: f64 = mix.values().sum();
        if total > 0.0 {
            mix.values_mut().for_each(|v| *v /= total);
        }
        mix
    }

    fn features(&self, song: u32, now: i64, hour: u8, weekend: bool, ctx: &Context) -> Features {
        let layers = self.layers();
        let artist = self.song_artist[&song];
        let profile = self.song_profile.get(&song);
        let mut x = [0.0; FEATURES];
        x[f::BIAS] = 1.0;
        x[f::RADIO] = ctx.radio_rank.get(&song).copied().unwrap_or(0.0);
        x[f::NEW] = f64::from(u8::from(!self.heard(song)));
        x[f::SAME_ARTIST] = f64::from(u8::from(Some(artist) == ctx.seed_artist));
        if layers.walk {
            x[f::WALK] = ctx.visits.get(&song).copied().unwrap_or(0.0);
            x[f::MARKOV] = ctx
                .seeds
                .iter()
                .map(|s| self.played_next.p(*s, song))
                .fold(0.0, f64::max);
        }
        if layers.taste {
            x[f::ARTIST] = 2.0 * self.artist_taste(artist, now);
            x[f::SONG] = 2.0 * self.taste_of(song, now);
            x[f::CONFIDENCE] = profile.map_or(0.0, Profile::confidence);
            x[f::FRESHNESS] = freshness(profile.and_then(|p| p.activation(now)));
            x[f::TIME] = self
                .artist_profile
                .get(&artist)
                .map_or(0.0, |p| p.time_match(hour, weekend));
        }
        x
    }

    fn reason(
        &self,
        song: u32,
        x: &Features,
        mode: Mode,
        ctx: &Context,
        now: i64,
    ) -> (Reason, Option<String>) {
        let meta = &self.meta[&song];
        let artist_name = || self.artist_name.get(&self.song_artist[&song]).cloned();
        let seed_title = || {
            ctx.seeds
                .first()
                .and_then(|s| self.meta.get(s))
                .map(|m| m.title.clone())
        };
        let seed_artist = || {
            ctx.seed_artist
                .and_then(|a| self.artist_name.get(&a))
                .cloned()
        };
        if mode == Mode::Discover && meta.is_file {
            return (Reason::Library, seed_artist());
        }
        if self
            .song_profile
            .get(&song)
            .is_some_and(|p| forgotten(p, now))
        {
            return (Reason::Rediscover, None);
        }
        let w = &self.learner.w;
        let because =
            w[f::WALK] * x[f::WALK] + w[f::RADIO] * x[f::RADIO] + w[f::MARKOV] * x[f::MARKOV];
        let liked = w[f::ARTIST] * x[f::ARTIST];
        let time = w[f::TIME] * x[f::TIME];
        if time > because && time > liked && time > 0.3 {
            return (Reason::Time, artist_name());
        }
        if x[f::NEW] > 0.0 {
            return (Reason::New, seed_artist());
        }
        if liked > because && liked > 0.0 {
            return (Reason::Artist, artist_name());
        }
        (Reason::Because, seed_title())
    }

    /// What to play: candidates from the radio, the library and the walk;
    /// scored by the learner; explored by the bandit; then calibrated,
    /// spread and capped.
    pub fn next(&mut self, req: &Request) -> Vec<Pick> {
        let layers = self.layers();
        let now = req.now;
        let mut rng = Rng::new(req.seed);
        let radio: Vec<u32> = req.radio.iter().map(|s| self.register(s)).collect();
        let locals: Vec<u32> = req.locals.iter().map(|s| self.register(s)).collect();

        let mut seeds: Vec<u32> = req.seeds.iter().filter_map(|k| self.songs.get(k)).collect();
        if seeds.is_empty() {
            seeds = match req.mode {
                Mode::AutoPlay | Mode::Because => {
                    let mut s: Vec<u32> =
                        self.session.seeds().into_iter().map(|(s, _)| s).collect();
                    if s.is_empty() {
                        s = self.top_songs(5, now, None);
                    }
                    s
                }
                Mode::Discover => self.top_songs(10, now, None),
                Mode::Mix(c) => self.top_songs(5, now, Some(c)),
            };
        }
        let seed_artist = seeds.first().and_then(|s| self.song_artist.get(s)).copied();

        let visits = if layers.walk && !seeds.is_empty() {
            let weighted: Vec<(Node, f64)> = seeds
                .iter()
                .enumerate()
                .map(|(i, s)| (Node::Song(*s), 0.7f64.powi(i as i32)))
                .collect();
            walk(&weighted, &|n| self.edges(n, now), STEPS, &mut rng)
        } else {
            HashMap::new()
        };

        // Candidates, first come first kept.
        let mut pool: Vec<u32> = vec![];
        let mut seen: HashSet<u32> = HashSet::new();
        let mut add = |s: u32, pool: &mut Vec<u32>| {
            if seen.insert(s) {
                pool.push(s);
            }
        };
        match req.mode {
            Mode::Discover => {
                for s in &locals {
                    if !self.heard(*s) {
                        add(*s, &mut pool);
                    }
                }
            }
            _ => {
                for s in radio.iter().chain(&locals) {
                    add(*s, &mut pool);
                }
                let mut walked: Vec<(u32, f64)> = visits.iter().map(|(s, v)| (*s, *v)).collect();
                walked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                for (s, _) in walked.into_iter().take(WALK_CANDIDATES) {
                    add(s, &mut pool);
                }
                if layers.taste && req.mode == Mode::AutoPlay {
                    let mut old: Vec<u32> = self
                        .song_profile
                        .iter()
                        .filter(|(_, p)| forgotten(p, now))
                        .map(|(s, _)| *s)
                        .collect();
                    old.sort_unstable();
                    rng.shuffle(&mut old);
                    for s in old.into_iter().take(REDISCOVER_CANDIDATES) {
                        add(s, &mut pool);
                    }
                }
            }
        }

        let excluded: HashSet<u32> = req
            .exclude
            .iter()
            .filter_map(|k| self.songs.get(k))
            .chain(seeds.iter().copied())
            .collect();
        let available: Option<HashSet<&str>> = req
            .available
            .as_ref()
            .map(|a| a.iter().map(String::as_str).collect());
        let comm = self.communities().clone();
        let mix = match req.mode {
            Mode::Mix(c) => Some(c),
            _ => None,
        };
        pool.retain(|s| {
            let Some(meta) = self.meta.get(s) else {
                return false;
            };
            let artist = self.song_artist[s];
            !excluded.contains(s)
                && !self.shut_out(*s, now)
                && (!req.offline
                    || meta.is_file
                    || available.as_ref().is_some_and(|a| {
                        a.contains(meta.key.as_str())
                            || meta.video_id.as_deref().is_some_and(|v| a.contains(v))
                    }))
                && mix.is_none_or(|c| comm.get(&artist).is_none_or(|own| *own == c))
        });

        let radio_rank: HashMap<u32, f64> = {
            let n = radio.len().max(1) as f64;
            radio
                .iter()
                .enumerate()
                .map(|(i, s)| (*s, 1.0 - i as f64 / n))
                .collect()
        };
        let ctx = Context {
            radio_rank,
            visits,
            seeds: seeds.clone(),
            seed_artist,
        };

        let mut candidates: Vec<Candidate> = vec![];
        let mut features: Vec<Features> = vec![];
        for s in &pool {
            let x = self.features(*s, now, req.hour, req.weekend, &ctx);
            let artist = self.song_artist[s];
            let mut score = self.learner.score(&x);
            if layers.bandit {
                let (kept, skipped) = self
                    .artist_profile
                    .get(&artist)
                    .map_or((0.0, 0.0), |p| (p.pos.short(now), p.neg.short(now)));
                score += bandit::WEIGHT * bandit::draw(kept, skipped, &mut rng);
            }
            candidates.push(Candidate {
                song: *s,
                artist,
                score,
                is_new: x[f::NEW] > 0.0,
                community: comm.get(&artist).copied(),
            });
            features.push(x);
        }

        let novelty = match req.mode {
            Mode::Discover => None,
            Mode::Mix(_) => Some(MIX_NOVELTY),
            _ if layers.bandit => Some(bandit::novelty(
                self.new_kept.short(now),
                self.new_skipped.short(now),
                self.session.cautious,
            )),
            _ => None,
        };
        let new = novelty.map(|share| {
            let target = share * req.limit as f64;
            (
                (target * 0.5).round() as usize,
                (target * 1.5).ceil() as usize,
            )
        });
        // Calibration keeps a list true to all of the listener's tastes. That
        // suits Discover, which ranks a whole library; for AutoPlay it holds on
        // to old tastes and costs skips (see `sim.rs`), so it stays out.
        let target = (layers.calibrate && req.mode == Mode::Discover)
            .then(|| self.listening_mix(now, req.hour, req.weekend));
        let links = &self.artist_links;
        let likeness = |a: u32, b: u32| links.cosine(a, b).min(1.0);
        let order = rerank::select(
            &candidates,
            &rerank::Options {
                limit: req.limit,
                seed_artist,
                per_artist: if req.mode == Mode::Discover { 3 } else { 2 },
                per_seed_artist: 4,
                new,
                target: target.as_ref().filter(|t| !t.is_empty()),
                calibration: 0.3,
                diversity: if layers.diversify { DIVERSITY } else { 0.0 },
                artist_likeness: &likeness,
            },
        );

        let order = if layers.flow && req.mode != Mode::Discover {
            self.in_flow(&order, &candidates, ctx.seeds.first().copied())
        } else {
            order
        };

        if self.pending.len() > PENDING_LIMIT {
            self.pending.clear();
        }
        order
            .into_iter()
            .map(|i| {
                let c = &candidates[i];
                let (reason, about) = self.reason(c.song, &features[i], req.mode, &ctx, now);
                self.pending.insert(c.song, features[i]);
                Pick {
                    song: self.meta[&c.song].clone(),
                    score: c.score,
                    reason,
                    about,
                    is_new: c.is_new,
                }
            })
            .collect()
    }

    /// How well song `b` follows song `a`: what the listener plays next, what
    /// they keep in one sitting, what shares a radio, and related artists.
    fn follows(&self, a: u32, b: u32) -> f64 {
        let artists = match (self.song_artist.get(&a), self.song_artist.get(&b)) {
            (Some(x), Some(y)) if x != y => self.artist_links.cosine(*x, *y),
            _ => 0.0,
        };
        2.0 * self.played_next.p(a, b)
            + self.heard_together.cosine(a, b)
            + 0.5 * self.same_radio.cosine(a, b)
            + 0.5 * artists
    }

    /// Puts chosen candidates in the order that flows best from `from` (the
    /// song playing), strongest songs early, never one artist twice in a row.
    fn in_flow(&self, chosen: &[usize], candidates: &[Candidate], from: Option<u32>) -> Vec<usize> {
        if chosen.len() < 3 {
            return chosen.to_vec();
        }
        let scores: Vec<f64> = chosen.iter().map(|i| candidates[*i].score).collect();
        let (lo, hi) = scores
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), s| {
                (l.min(*s), h.max(*s))
            });
        let strength = |j: usize| {
            if hi > lo {
                (scores[j] - lo) / (hi - lo)
            } else {
                1.0
            }
        };
        let song = |j: usize| candidates[chosen[j]].song;
        let flow = |prev: Option<usize>, next: usize| match prev {
            Some(p) => self.follows(song(p), song(next)),
            None => from.map_or(0.0, |f| self.follows(f, song(next))),
        };
        let artist = |j: Option<usize>| match j {
            Some(j) => Some(candidates[chosen[j]].artist),
            None => from.and_then(|f| self.song_artist.get(&f).copied()),
        };
        queue::flow_order(chosen.len(), &strength, &flow, &artist)
            .into_iter()
            .map(|j| chosen[j])
            .collect()
    }

    /// Spotify's "Fewer repeats" over balanced shuffles: an order for `songs`
    /// (key, artist key) that spreads artists and puts what was heard lately last.
    pub fn shuffle(&self, songs: &[(String, String)], now: i64, seed: u64) -> Vec<usize> {
        let groups: Vec<&str> = songs.iter().map(|(_, a)| a.as_str()).collect();
        let heard_ago = |i: usize| -> Option<f64> {
            let id = self.songs.get(&songs[i].0)?;
            let t = self.song_profile.get(&id)?.last_heard?;
            Some((now - t) as f64 / DAY as f64)
        };
        queue::fresh_shuffle(&groups, &heard_ago, 8, &mut Rng::new(seed))
    }

    /// Which of Taste's queued songs still belong after the listener's last
    /// reaction: none now shut out, none by an artist skipped in the past hour
    /// whom the listener doesn't like overall.
    pub fn keep_queued(&self, keys: &[String], now: i64) -> Vec<bool> {
        keys.iter()
            .map(|k| {
                let Some(id) = self.songs.get(k) else {
                    return true;
                };
                if self.shut_out(id, now) {
                    return false;
                }
                let artist = self
                    .song_artist
                    .get(&id)
                    .and_then(|a| self.artist_profile.get(a));
                !artist.is_some_and(|p| p.early_skips_since(now - 3_600) > 0 && p.taste(now) < 0.0)
            })
            .collect()
    }

    /// What Taste knows about a song, by its key.
    pub fn song(&self, key: &str) -> Option<&Song> {
        self.meta.get(&self.songs.get(key)?)
    }

    /// Everything "Not for me", with a name to show: (is artist, key, name).
    pub fn blocked(&self) -> Vec<(bool, String, String)> {
        let mut out: Vec<(bool, String, String)> = vec![];
        for id in &self.blocked_artists {
            let key = self.artists.keys[*id as usize].clone();
            let name = self
                .artist_name
                .get(id)
                .cloned()
                .unwrap_or_else(|| key.clone());
            out.push((true, key, name));
        }
        for id in &self.blocked_songs {
            let key = self.songs.keys[*id as usize].clone();
            let name = self
                .meta
                .get(id)
                .map_or_else(|| key.clone(), |m| format!("{} · {}", m.title, m.artist));
            out.push((false, key, name));
        }
        out.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .reverse()
                .then(a.2.to_lowercase().cmp(&b.2.to_lowercase()))
        });
        out
    }

    /// This listener's lean towards a song, −1..1, for picking in a party.
    /// A blocked song or artist is −1.
    pub fn lean(&self, key: &str, artist_key: &str, now: i64) -> f64 {
        let song = self.songs.get(key);
        let artist = self.artists.get(artist_key);
        if song.is_some_and(|s| self.blocked_songs.contains(&s))
            || artist.is_some_and(|a| self.blocked_artists.contains(&a))
        {
            return -1.0;
        }
        let a = artist.map_or(0.0, |a| self.artist_taste(a, now));
        let s = song.map_or(0.0, |s| self.taste_of(s, now));
        (2.0 * (0.6 * a + 0.4 * s)).clamp(-1.0, 1.0)
    }

    /// How alike two artists are, 0..1, by their artist keys.
    pub fn related(&self, a: &str, b: &str) -> f64 {
        match (self.artists.get(a), self.artists.get(b)) {
            (Some(x), Some(y)) => (3.0 * self.artist_links.cosine(x, y)).min(1.0),
            _ => 0.0,
        }
    }

    /// The song "Because you played" is about: the best-loved of the past week.
    pub fn because_seed(&self, now: i64, skip: &[String]) -> Option<Song> {
        let skip: HashSet<u32> = skip.iter().filter_map(|k| self.songs.get(k)).collect();
        self.song_profile
            .iter()
            .filter(|(s, p)| {
                p.last_heard.is_some_and(|t| now - t <= 7 * DAY)
                    && p.taste(now) > 0.0
                    && !skip.contains(s)
                    && !self.shut_out(**s, now)
            })
            .max_by(|a, b| {
                a.1.pos
                    .short(now)
                    .total_cmp(&b.1.pos.short(now))
                    .then(b.0.cmp(a.0))
            })
            .and_then(|(s, _)| self.meta.get(s).cloned())
    }

    /// One mix per taste community with enough liked artists, biggest first.
    pub fn mixes(&mut self, now: i64) -> Vec<MixSeed> {
        let comm = self.communities().clone();
        let mut groups: HashMap<u32, Vec<(u32, f64)>> = HashMap::new();
        for (a, c) in &comm {
            let p = &self.artist_profile[a];
            if p.taste(now) > 0.1 && !self.blocked_artists.contains(a) {
                groups.entry(*c).or_default().push((*a, p.pos.blend(now)));
            }
        }
        let mut groups: Vec<(u32, Vec<(u32, f64)>)> = groups
            .into_iter()
            .filter(|(_, a)| a.len() >= MIX_MIN_ARTISTS)
            .collect();
        for (_, a) in &mut groups {
            a.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
        }
        let mass = |a: &[(u32, f64)]| a.iter().map(|x| x.1).sum::<f64>();
        groups.sort_by(|x, y| mass(&y.1).total_cmp(&mass(&x.1)).then(x.0.cmp(&y.0)));
        groups
            .into_iter()
            .take(MAX_MIXES)
            .map(|(id, artists)| {
                let names = artists
                    .iter()
                    .take(3)
                    .filter_map(|(a, _)| self.artist_name.get(a).cloned())
                    .collect();
                let seeds = self
                    .top_songs(5, now, Some(id))
                    .into_iter()
                    .filter_map(|s| self.meta.get(&s).cloned())
                    .collect();
                MixSeed {
                    id,
                    artists: names,
                    seeds,
                }
            })
            .collect()
    }
}

struct Context {
    radio_rank: HashMap<u32, f64>,
    visits: HashMap<u32, f64>,
    seeds: Vec<u32>,
    seed_artist: Option<u32>,
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const NOW: i64 = 1_800_000_000;

    pub fn song(key: &str, artist: &str) -> Song {
        Song {
            key: key.into(),
            id: format!("youtube:{key:0>11}"),
            title: key.into(),
            artist: artist.into(),
            artist_key: artist.to_lowercase(),
            video_id: Some(format!("{key:0>11}")),
            duration_ms: 200_000,
            ..Song::default()
        }
    }

    fn listen(s: &Song, outcome: Outcome, source: Source, at: i64) -> Listen {
        Listen {
            song: s.clone(),
            outcome,
            source,
            at,
            hour: 12,
            weekend: false,
            plays: 1,
        }
    }

    fn request(seeds: &[&str], radio: &[Song]) -> Request {
        Request {
            mode: Mode::AutoPlay,
            seeds: seeds.iter().map(|s| s.to_string()).collect(),
            radio: radio.to_vec(),
            locals: vec![],
            exclude: vec![],
            available: None,
            offline: false,
            limit: 10,
            now: NOW,
            hour: 12,
            weekend: false,
            seed: 1,
        }
    }

    #[test]
    fn blocked_and_twice_skipped_never_come_back() {
        let mut m = Model::new(Layers::ALL);
        let seed = song("seed", "A");
        let radio: Vec<Song> = (0..20)
            .map(|i| song(&format!("r{i}"), &format!("Artist{}", i % 10)))
            .collect();
        m.apply(&listen(
            &seed,
            Outcome::Finished,
            Source::Listener,
            NOW - 100,
        ));
        m.block(true, "artist3", NOW);
        m.block(false, "r5", NOW);
        m.apply(&listen(
            &radio[7],
            Outcome::SkippedEarly,
            Source::Taste,
            NOW - 50,
        ));
        m.apply(&listen(
            &radio[7],
            Outcome::SkippedEarly,
            Source::Taste,
            NOW - 40,
        ));
        for seed_n in 0..20 {
            let mut req = request(&["seed"], &radio);
            req.seed = seed_n;
            let picks = m.next(&req);
            assert!(!picks.is_empty());
            for p in &picks {
                assert_ne!(p.song.artist_key, "artist3");
                assert_ne!(p.song.key, "r5");
                assert_ne!(p.song.key, "r7");
                assert_ne!(p.song.key, "seed");
            }
        }
    }

    #[test]
    fn plain_radio_keeps_youtubes_order_with_caps() {
        let mut m = Model::new(Layers::RADIO);
        let radio: Vec<Song> = (0..12)
            .map(|i| song(&format!("r{i}"), if i < 5 { "Same" } else { "Other" }))
            .collect();
        let picks = m.next(&request(&[], &radio));
        let keys: Vec<&str> = picks.iter().map(|p| p.song.key.as_str()).collect();
        assert_eq!(keys, ["r0", "r1", "r5", "r6"]);
    }

    #[test]
    fn learns_to_prefer_kept_artists() {
        let mut m = Model::new(Layers::ALL);
        let radio: Vec<Song> = (0..20)
            .map(|i| {
                song(
                    &format!("r{i}"),
                    if i % 2 == 0 { "Loved" } else { "Skipped" },
                )
            })
            .collect();
        for i in 0..10 {
            let s = song(
                &format!("old{i}"),
                if i % 2 == 0 { "Loved" } else { "Skipped" },
            );
            let o = if i % 2 == 0 {
                Outcome::Finished
            } else {
                Outcome::SkippedEarly
            };
            m.apply(&listen(
                &s,
                o,
                Source::Taste,
                NOW - 1_000 + i64::from(i) * 60,
            ));
        }
        let mut loved = 0;
        for seed in 0..20 {
            let mut req = request(&[], &radio);
            req.seed = seed;
            req.limit = 4;
            loved += m
                .next(&req)
                .iter()
                .filter(|p| p.song.artist == "Loved")
                .count();
        }
        // Caps allow 2 per artist, so a perfect score is 2 Loved out of every 4.
        assert!(loved >= 35, "{loved} of 40 slots for Loved");
    }

    #[test]
    fn offline_only_offers_what_can_play() {
        let mut m = Model::new(Layers::ALL);
        let mut file = song("file", "A");
        file.is_file = true;
        let stream = song("stream", "A");
        let saved = song("saved", "A");
        let seed = song("seed", "A");
        for (i, s) in [&file, &stream, &saved, &seed].into_iter().enumerate() {
            m.apply(&listen(
                s,
                Outcome::Finished,
                Source::Listener,
                NOW - 10 * DAY + i as i64 * 200,
            ));
        }
        let mut req = request(&["seed"], &[]);
        req.offline = true;
        req.available = Some(vec!["saved".into()]);
        let keys: HashSet<String> = m.next(&req).into_iter().map(|p| p.song.key).collect();
        assert!(keys.contains("file") && keys.contains("saved"));
        assert!(!keys.contains("stream"));
    }

    #[test]
    fn because_seed_is_this_weeks_favourite() {
        let mut m = Model::new(Layers::ALL);
        let (a, b) = (song("a", "A"), song("b", "B"));
        m.apply(&listen(
            &a,
            Outcome::Finished,
            Source::Listener,
            NOW - 2 * DAY,
        ));
        m.apply(&listen(
            &b,
            Outcome::Finished,
            Source::Listener,
            NOW - 2 * DAY + 4_000,
        ));
        m.apply(&listen(&b, Outcome::Finished, Source::Listener, NOW - DAY));
        assert_eq!(m.because_seed(NOW, &[]).unwrap().key, "b");
        assert_eq!(m.because_seed(NOW, &["b".into()]).unwrap().key, "a");
        assert!(m.because_seed(NOW + 30 * DAY, &[]).is_none());
    }

    #[test]
    fn a_quick_skip_clears_that_artists_queued_suggestions() {
        let mut m = Model::new(Layers::ALL);
        let (a1, a2, b1) = (song("a1", "A"), song("a2", "A"), song("b1", "B"));
        for s in [&a1, &a2, &b1] {
            m.register(s);
        }
        m.apply(&listen(&a1, Outcome::SkippedEarly, Source::Taste, NOW - 60));
        let keep = m.keep_queued(&["a2".into(), "b1".into(), "unknown".into()], NOW);
        assert_eq!(keep, vec![false, true, true]);
        // An hour later the artist may come back.
        assert_eq!(m.keep_queued(&["a2".into()], NOW + 7_200), vec![true]);
    }

    #[test]
    fn shuffle_puts_what_was_just_heard_last() {
        let mut m = Model::new(Layers::ALL);
        let songs: Vec<(String, String)> = (0..20)
            .map(|i| (format!("s{i}"), format!("artist{}", i % 5)))
            .collect();
        for (k, a) in songs.iter().take(3) {
            m.apply(&listen(
                &song(k, a),
                Outcome::Finished,
                Source::Listener,
                NOW - 600,
            ));
        }
        let mut late = 0;
        for seed in 0..20 {
            let order = m.shuffle(&songs, NOW, seed);
            assert_eq!(order.len(), 20);
            late += order.iter().position(|i| *i < 3).unwrap();
        }
        // The earliest of the three just-heard songs sits past the middle on average.
        assert!(
            late / 20 >= 8,
            "first recent song at {} on average",
            late / 20
        );
    }

    #[test]
    fn a_file_keeps_its_place_over_its_stream() {
        let mut m = Model::default();
        let mut file = song("same", "A");
        file.is_file = true;
        file.id = "0123456789abcdef".into();
        file.video_id = None;
        m.register(&file);
        m.register(&song("same", "A"));
        let meta = m.song_meta("same").unwrap();
        assert!(meta.is_file);
        assert_eq!(meta.id, "0123456789abcdef");
        assert!(meta.video_id.is_some(), "and learns its video for later");
    }
}
