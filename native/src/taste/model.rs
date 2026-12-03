//! The engine in memory: every layer wired together. `apply` learns from one
//! listen; `next` answers "what should play" for AutoPlay, Discover, Because
//! you played and the mixes. Nothing here touches disk or the network.

use std::collections::{HashMap, HashSet, VecDeque};

use super::bandit;
use super::graph::{Graph, Markov, communities};
use super::learner::{FEATURES, Features, Learner, PRIOR, f};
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
    /// Lasting while its anchor artist leads it (`mix_id`).
    pub id: u32,
    /// "<anchor artist> Mix".
    pub name: String,
    pub artists: Vec<String>,
    /// Its artists' keys, the anchor first: what its page is built from, so
    /// a mix shown today still opens after the groups have moved.
    pub members: Vec<String>,
    /// Songs its radio grows from today.
    pub seeds: Vec<Song>,
    /// Songs whose covers make its mosaic.
    pub covers: Vec<Song>,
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
/// A mix is offered only with at least this many of the listener's own songs
/// to play (three per artist at most), so its page is never empty, even offline.
const MIX_MIN_SONGS: usize = 5;
const MAX_MIXES: usize = 6;
/// A mix's recipe: 40 songs, 60 % favourites, 25 % new, 15 % rediscover.
const MIX_SIZE: usize = 40;
const MIX_NEW: f64 = 0.25;
const MIX_REDISCOVER: f64 = 0.15;
/// Songs per artist in a mix.
const MIX_PER_ARTIST: usize = 3;
/// Songs a mix's radio grows from, rotated daily from its top eight.
const MIX_RADIO_SEEDS: usize = 3;

// Hardening (docs/taste.md › Signals Taste doesn't trust).
/// More skips than this within a minute is browsing, not disliking.
const BURST_SKIPS: usize = 4;
const BURST_WINDOW_S: i64 = 60;
const BURST_WEIGHT: f64 = 0.2;
/// Each further play of a song on one day counts this much of the one before.
const REPEAT_DECAY: f64 = 0.5;
/// Past this many plays of one artist today, their suggestions weigh less.
const ARTIST_DAILY: u32 = 6;
const ARTIST_DAILY_PENALTY: f64 = 0.3;
/// Links one sitting may add to the graphs.
const SESSION_LINKS: u32 = 50;
/// Taste's ranking blends in by evidence: radio order below the first, fully trusted at the second.
const TRUST_FROM: f64 = 20.0;
const TRUST_FULL: f64 = 100.0;

/// Names a file gets when it has no tags: never an artist to learn, link or name.
pub fn placeholder_artist(key: &str) -> bool {
    matches!(
        key.trim(),
        "" | "unknown" | "unknown artist" | "<unknown>" | "various artists" | "various" | "artist"
    )
}

/// A mix's lasting id: its anchor artist's key, hashed.
pub fn mix_id(anchor_key: &str) -> u32 {
    let h = crate::library::short_hash(&format!("mix:{anchor_key}"));
    u32::from_str_radix(&h[..8], 16).unwrap_or(0)
}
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
    /// Skips in the past minute: more than a few at once is browsing.
    skip_times: VecDeque<i64>,
    /// Plays today per song and per artist: (day, count).
    song_day: HashMap<u32, (i64, u32)>,
    artist_day: HashMap<u32, (i64, u32)>,
    /// Links this sitting has added to the graphs.
    session_links: u32,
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
        let (mut pos, mut neg) = reward(l.outcome, l.source, l.plays);
        let mut early = l.outcome == Outcome::SkippedEarly && neg > 0.0;
        // Browsing: many skips in a minute say little about each song.
        if l.outcome.skip() && l.source != Source::Imported {
            self.skip_times.push_back(l.at);
            while self
                .skip_times
                .front()
                .is_some_and(|t| l.at - t > BURST_WINDOW_S)
            {
                self.skip_times.pop_front();
            }
            if self.skip_times.len() > BURST_SKIPS {
                neg *= BURST_WEIGHT;
                early = false;
            }
        }
        // One song on repeat: each further play today counts half the one before.
        if pos > 0.0 && l.source != Source::Imported {
            let day = l.at.div_euclid(DAY);
            let today = self.song_day.entry(id).or_insert((day, 0));
            if today.0 != day {
                *today = (day, 0);
            }
            pos *= REPEAT_DECAY.powi(today.1 as i32);
            today.1 += 1;
            let artist_today = self.artist_day.entry(artist).or_insert((day, 0));
            if artist_today.0 != day {
                *artist_today = (day, 0);
            }
            artist_today.1 += 1;
        }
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
        if seen.new_session {
            self.session_links = 0;
        }
        if l.outcome.positive() {
            for (other, w, distance) in seen.together {
                // One very long sitting can't link everything to everything.
                if self.session_links >= SESSION_LINKS {
                    break;
                }
                self.session_links += 1;
                let w = pos.min(1.5) * w / distance as f64;
                self.heard_together.add(id, other, w);
                let other_artist = self.song_artist[&other];
                if !self.placeholder(artist) && !self.placeholder(other_artist) {
                    self.artist_links.add(artist, other_artist, 0.5 * w);
                }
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
            if !artists.contains(&a) && !self.placeholder(a) {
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

    fn placeholder(&self, artist: u32) -> bool {
        self.artists
            .keys
            .get(artist as usize)
            .is_none_or(|k| placeholder_artist(k))
    }

    /// An artist's name to show, unless it is a placeholder.
    fn shown_artist(&self, artist: u32) -> Option<String> {
        (!self.placeholder(artist))
            .then(|| self.artist_name.get(&artist).cloned())
            .flatten()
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
                .filter(|(a, p)| p.n_pos > 0 && !self.placeholder(**a))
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
        let artist_name = || self.shown_artist(self.song_artist[&song]);
        let seed_title = || {
            ctx.seeds
                .first()
                .and_then(|s| self.meta.get(s))
                .map(|m| m.title.clone())
        };
        let seed_artist = || ctx.seed_artist.and_then(|a| self.shown_artist(a));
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
        pool.retain(|s| {
            let Some(meta) = self.meta.get(s) else {
                return false;
            };
            !excluded.contains(s)
                && !self.shut_out(*s, now)
                && (!req.offline
                    || meta.is_file
                    || available.as_ref().is_some_and(|a| {
                        a.contains(meta.key.as_str())
                            || meta.video_id.as_deref().is_some_and(|v| a.contains(v))
                    }))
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
            // Thin history: lean on the radio's own order until Taste has evidence.
            let trust = if layers.taste {
                ((f64::from(self.listens) - TRUST_FROM) / (TRUST_FULL - TRUST_FROM)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let mut score =
                trust * self.learner.score(&x) + (1.0 - trust) * PRIOR[f::RADIO] * x[f::RADIO];
            if layers.bandit && trust > 0.0 {
                let (kept, skipped) = self
                    .artist_profile
                    .get(&artist)
                    .map_or((0.0, 0.0), |p| (p.pos.short(now), p.neg.short(now)));
                score += trust * bandit::WEIGHT * bandit::draw(kept, skipped, &mut rng);
            }
            // Filter bubble: an artist played a lot today steps back a little.
            let today = self
                .artist_day
                .get(&artist)
                .filter(|(d, _)| *d == now.div_euclid(DAY))
                .map_or(0, |(_, n)| *n);
            if today > ARTIST_DAILY {
                score -= ARTIST_DAILY_PENALTY * f64::from(today - ARTIST_DAILY);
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

    /// The song "Because you played" is about: the last one kept (finished or
    /// played) in the past week, passing over `skip` (rows shown lately).
    pub fn because_seed(&self, now: i64, skip: &[String]) -> Option<Song> {
        let skip: HashSet<u32> = skip.iter().filter_map(|k| self.songs.get(k)).collect();
        self.song_profile
            .iter()
            .filter_map(|(s, p)| Some((*s, p, p.last_kept()?)))
            .filter(|(s, p, kept)| {
                now - kept <= 7 * DAY
                    && p.taste(now) > 0.0
                    && !skip.contains(s)
                    && !self.shut_out(*s, now)
            })
            .max_by(|a, b| a.2.cmp(&b.2).then(b.0.cmp(&a.0)))
            .and_then(|(s, _, _)| self.meta.get(&s).cloned())
    }

    /// "More like …": the artist played most this week, and a song of theirs
    /// to grow from (not `avoid`, the Because row's own seed).
    pub fn more_like(&self, now: i64, avoid: Option<&str>) -> Option<(String, Song)> {
        let avoid = avoid.and_then(|k| self.songs.get(k));
        let (artist, _) = self
            .artist_profile
            .iter()
            .filter(|(a, p)| {
                !self.placeholder(**a)
                    && !self.blocked_artists.contains(a)
                    && p.last_kept().is_some_and(|t| now - t <= 7 * DAY)
                    && p.taste(now) > 0.0
            })
            .max_by(|a, b| {
                a.1.pos
                    .short(now)
                    .total_cmp(&b.1.pos.short(now))
                    .then(b.0.cmp(a.0))
            })?;
        let name = self.shown_artist(*artist)?;
        let mut songs: Vec<(u32, f64)> = self
            .artist_songs
            .get(artist)?
            .iter()
            .filter(|s| Some(**s) != avoid && !self.shut_out(**s, now))
            .filter_map(|s| Some((*s, self.song_profile.get(s)?.pos.blend(now))))
            .collect();
        songs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let seed = self.meta.get(&songs.first()?.0)?.clone();
        Some((name, seed))
    }

    /// The listener's mix groups, biggest first: (community, artists by mass).
    fn mix_groups(&mut self, now: i64) -> Vec<(u32, Vec<(u32, f64)>)> {
        let comm = self.communities().clone();
        let mut groups: HashMap<u32, Vec<(u32, f64)>> = HashMap::new();
        for (a, c) in &comm {
            let p = &self.artist_profile[a];
            if p.taste(now) > 0.1 && !self.blocked_artists.contains(a) && !self.placeholder(*a) {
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
        groups.truncate(MAX_MIXES);
        groups
    }

    /// Liked songs by any of `artists`, most loved first.
    fn liked_by(&self, artists: &HashSet<u32>, now: i64) -> Vec<(u32, f64)> {
        let mut songs: Vec<(u32, f64)> = self
            .song_profile
            .iter()
            .filter(|(s, p)| {
                p.taste(now) > 0.0
                    && self.song_artist.get(s).is_some_and(|a| artists.contains(a))
                    && !self.shut_out(**s, now)
                    && self.meta.contains_key(s)
            })
            .map(|(s, p)| (*s, p.pos.blend(now)))
            .collect();
        songs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        songs
    }

    /// One mix per taste community with enough liked artists, biggest first.
    /// Each is anchored on its most-loved artist, which names it and gives it
    /// an id that lasts while that artist leads it. `day` rotates the songs
    /// its radio grows from.
    pub fn mixes(&mut self, now: i64, day: i64) -> Vec<MixSeed> {
        self.mix_groups(now)
            .into_iter()
            .filter_map(|(_, artists)| {
                let anchor = artists[0].0;
                let id = mix_id(&self.artists.keys[anchor as usize]);
                let members: HashSet<u32> = artists.iter().map(|(a, _)| *a).collect();
                let liked = self.liked_by(&members, now);
                if playable(&liked, &self.song_artist) < MIX_MIN_SONGS {
                    return None;
                }
                let names: Vec<String> = artists
                    .iter()
                    .filter_map(|(a, _)| self.shown_artist(*a))
                    .take(6)
                    .collect();
                let top: Vec<u32> = liked.into_iter().take(8).map(|(s, _)| s).collect();
                let mut rotated = top.clone();
                rotated.sort_unstable();
                Rng::new((day as u64) ^ u64::from(id)).shuffle(&mut rotated);
                let seeds = rotated
                    .into_iter()
                    .take(MIX_RADIO_SEEDS)
                    .filter_map(|s| self.meta.get(&s).cloned())
                    .collect();
                // Covers for the mosaic: one per artist where it can.
                let mut covers: Vec<Song> = vec![];
                let mut seen_artists: HashSet<u32> = HashSet::new();
                for s in &top {
                    let a = self.song_artist[s];
                    if seen_artists.insert(a)
                        && let Some(m) = self.meta.get(s)
                    {
                        covers.push(m.clone());
                    }
                }
                Some(MixSeed {
                    id,
                    name: format!("{} Mix", self.shown_artist(anchor).unwrap_or_default()),
                    artists: names,
                    members: artists
                        .iter()
                        .map(|(a, _)| self.artists.keys[*a as usize].clone())
                        .collect(),
                    seeds,
                    covers,
                })
            })
            .collect()
    }

    /// A mix's songs for today (`seed` fixes the draw): 60 % favourites from
    /// its artists, 25 % new to the listener from `radio`, 15 % loved and not
    /// heard lately; no more than 3 per artist; in groups of ten that flow.
    /// `members` are the artist keys `mixes` gave (the anchor first), so the
    /// page doesn't depend on today's groups still being the same.
    pub fn mix_songs(&mut self, members: &[String], radio: &[Song], now: i64, seed: u64) -> Vec<Pick> {
        let artists: Vec<u32> = members
            .iter()
            .filter_map(|k| self.artists.get(k))
            .filter(|a| !self.blocked_artists.contains(a) && !self.placeholder(*a))
            .collect();
        let Some(&anchor) = artists.first() else {
            return vec![];
        };
        let members: HashSet<u32> = artists.into_iter().collect();
        let radio: Vec<u32> = radio.iter().map(|s| self.register(s)).collect();
        let mut rng = Rng::new(seed);

        let want_new = (MIX_SIZE as f64 * MIX_NEW).round() as usize;
        let want_old = (MIX_SIZE as f64 * MIX_REDISCOVER).round() as usize;
        let mut per_artist: HashMap<u32, usize> = HashMap::new();
        let mut chosen: Vec<(u32, Reason)> = vec![];
        let take = |s: u32,
                    reason: Reason,
                    chosen: &mut Vec<(u32, Reason)>,
                    per: &mut HashMap<u32, usize>|
         -> bool {
            let a = self.song_artist[&s];
            if chosen.iter().any(|(c, _)| *c == s)
                || per.get(&a).copied().unwrap_or(0) >= MIX_PER_ARTIST
            {
                return false;
            }
            *per.entry(a).or_default() += 1;
            chosen.push((s, reason));
            true
        };

        // Rediscover: loved, not heard for a month.
        let mut old: Vec<u32> = self
            .song_profile
            .iter()
            .filter(|(s, p)| {
                forgotten(p, now)
                    && self.song_artist.get(s).is_some_and(|a| members.contains(a))
                    && !self.shut_out(**s, now)
            })
            .map(|(s, _)| *s)
            .collect();
        old.sort_unstable();
        rng.shuffle(&mut old);
        let mut n = 0;
        for s in old {
            if n >= want_old {
                break;
            }
            if take(s, Reason::Rediscover, &mut chosen, &mut per_artist) {
                n += 1;
            }
        }
        // New to the listener, from the radio of the mix's songs.
        let mut n = 0;
        for s in radio {
            if n >= want_new {
                break;
            }
            if !self.heard(s)
                && !self.shut_out(s, now)
                && take(s, Reason::New, &mut chosen, &mut per_artist)
            {
                n += 1;
            }
        }
        // Favourites fill the rest: a weighted draw, so the same few don't lead every day.
        let mut favourites: Vec<(u32, f64)> = self
            .liked_by(&members, now)
            .into_iter()
            .map(|(s, w)| {
                let fresh = freshness(self.song_profile.get(&s).and_then(|p| p.activation(now)));
                let weight = (w.max(0.0) + 0.1) * (1.0 + fresh.clamp(-0.9, 1.0));
                (s, rng.uniform().powf(1.0 / weight.max(1e-6)))
            })
            .collect();
        favourites.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (s, _) in favourites {
            if chosen.len() >= MIX_SIZE {
                break;
            }
            take(s, Reason::Artist, &mut chosen, &mut per_artist);
        }
        chosen.truncate(MIX_SIZE);
        // Spread the kinds through the mix, then let each ten flow.
        rng.shuffle(&mut chosen);
        let mut out: Vec<Pick> = vec![];
        for chunk in chosen.chunks(10) {
            let candidates: Vec<Candidate> = chunk
                .iter()
                .map(|(s, r)| Candidate {
                    song: *s,
                    artist: self.song_artist[s],
                    score: if *r == Reason::Artist { 1.0 } else { 0.5 },
                    is_new: *r == Reason::New,
                    community: None,
                })
                .collect();
            let all: Vec<usize> = (0..candidates.len()).collect();
            let from = out
                .last()
                .map(|p: &Pick| self.songs.get(&p.song.key).unwrap_or(0));
            for i in self.in_flow(&all, &candidates, from) {
                let (s, r) = chunk[i];
                let about = match r {
                    Reason::New => self.shown_artist(anchor),
                    Reason::Artist => self.shown_artist(self.song_artist[&s]),
                    _ => None,
                };
                out.push(Pick {
                    song: self.meta[&s].clone(),
                    score: candidates[i].score,
                    reason: r,
                    about,
                    is_new: r == Reason::New,
                });
            }
        }
        out
    }
}

/// How many of `liked` a mix can hold: three per artist at most.
fn playable(liked: &[(u32, f64)], song_artist: &HashMap<u32, u32>) -> usize {
    let mut per: HashMap<u32, usize> = HashMap::new();
    for (s, _) in liked {
        if let Some(a) = song_artist.get(s) {
            *per.entry(*a).or_default() += 1;
        }
    }
    per.values().map(|n| (*n).min(MIX_PER_ARTIST)).sum()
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
    fn browsing_fast_leaves_every_song_suggestible() {
        let mut m = Model::new(Layers::ALL);
        let songs: Vec<Song> = (0..10)
            .map(|i| song(&format!("b{i}"), &format!("Artist{i}")))
            .collect();
        // Ten Nexts in ten seconds, twice over.
        for round in 0..2 {
            for (i, s) in songs.iter().enumerate() {
                m.apply(&listen(
                    s,
                    Outcome::SkippedEarly,
                    Source::Listener,
                    NOW - 100 + round * 20 + i as i64,
                ));
            }
        }
        let shut = songs
            .iter()
            .filter(|s| m.shut_out(m.songs.get(&s.key).unwrap(), NOW))
            .count();
        // Only the first four skips of each burst counted fully; none made a song unsuggestible.
        assert_eq!(shut, 0);
    }

    #[test]
    fn one_song_on_repeat_cannot_take_over() {
        let mut m = Model::new(Layers::ALL);
        let looped = song("loop", "Looper");
        for i in 0..20 {
            m.apply(&listen(
                &looped,
                Outcome::Finished,
                Source::Taste,
                NOW - 4_000 + i * 200,
            ));
        }
        let id = m.songs.get("loop").unwrap();
        let weight = m.song_profile[&id].pos.short(NOW);
        assert!(weight < 2.0, "20 plays in a day weigh {weight}");
        // The next day counts fresh.
        m.apply(&listen(
            &looped,
            Outcome::Finished,
            Source::Taste,
            NOW + DAY,
        ));
        assert!(m.song_profile[&id].pos.short(NOW + DAY) > weight);
    }

    #[test]
    fn an_untagged_library_makes_no_mix_and_names_nobody() {
        let mut m = Model::new(Layers::ALL);
        let mut t = NOW - 3_000;
        for round in 0..3 {
            for i in 0..12 {
                let mut s = song(&format!("Track {i:02}"), "Unknown artist");
                s.artist_key = "unknown artist".into();
                m.apply(&listen(&s, Outcome::Finished, Source::Listener, t));
                t += 30 + round;
            }
        }
        assert!(m.mixes(NOW, 0).is_empty());
        assert!(m.more_like(NOW, None).is_none());
        assert_eq!(m.artist_links.nodes().count(), 0);
    }

    #[test]
    fn a_new_profile_starts_from_the_radios_own_order() {
        let mut m = Model::new(Layers::ALL);
        let radio: Vec<Song> = (0..14)
            .map(|i| song(&format!("r{i:02}"), &format!("Solo{i}")))
            .collect();
        let keys: Vec<String> = m
            .next(&request(&[], &radio))
            .into_iter()
            .map(|p| p.song.key)
            .collect();
        let want: Vec<String> = radio.iter().take(10).map(|s| s.key.clone()).collect();
        assert_eq!(keys, want);
    }

    #[test]
    fn one_long_sitting_adds_at_most_fifty_links() {
        let mut m = Model::new(Layers::ALL);
        for i in 0..300 {
            let s = song(&format!("p{i}"), &format!("Party{}", i % 40));
            m.apply(&listen(
                &s,
                Outcome::Finished,
                Source::Listener,
                NOW - 30_000 + i * 60,
            ));
        }
        assert!(m.session_links <= SESSION_LINKS);
        let edges: usize = m
            .heard_together
            .nodes()
            .map(|n| m.heard_together.neighbours(n).count())
            .sum::<usize>()
            / 2;
        assert!(edges <= SESSION_LINKS as usize, "{edges} links");
    }

    /// Two groups of artists the listener plays in separate sittings.
    fn two_tastes() -> Model {
        let mut m = Model::new(Layers::ALL);
        let mut t = NOW - 20 * DAY;
        for day in 0..10 {
            for (group, names) in [["Ana", "Ben", "Cai", "Dee"], ["Wu", "Xi", "Yo", "Zed"]]
                .iter()
                .enumerate()
            {
                for i in 0..12 {
                    let s = song(&format!("g{group}s{i}"), names[i % 4]);
                    m.apply(&listen(&s, Outcome::Finished, Source::Listener, t));
                    t += 200;
                }
                t += 3 * 3_600;
            }
            t = NOW - 20 * DAY + (day + 1) * DAY;
        }
        m
    }

    #[test]
    fn mixes_are_named_after_their_anchor_and_keep_their_id() {
        let mut m = two_tastes();
        let today = m.mixes(NOW, 100);
        assert_eq!(today.len(), 2);
        for mix in &today {
            assert!(mix.name.ends_with(" Mix"), "{}", mix.name);
            assert_eq!(
                mix.id,
                mix_id(&mix.name.trim_end_matches(" Mix").to_lowercase())
            );
            assert!(mix.seeds.len() <= MIX_RADIO_SEEDS);
            assert!(!mix.covers.is_empty());
        }
        // Another day: the same mixes, other songs to grow from.
        let tomorrow = m.mixes(NOW, 101);
        let ids = |v: &[MixSeed]| v.iter().map(|x| x.id).collect::<Vec<_>>();
        assert_eq!(ids(&today), ids(&tomorrow));
    }

    #[test]
    fn a_mix_follows_its_recipe() {
        let mut m = two_tastes();
        let mix = m.mixes(NOW, 7).into_iter().next().unwrap();
        let radio: Vec<Song> = (0..30)
            .map(|i| song(&format!("fresh{i}"), &format!("New{}", i % 15)))
            .collect();
        let songs = m.mix_songs(&mix.members, &radio, NOW, 7);
        assert!(!songs.is_empty() && songs.len() <= MIX_SIZE);
        let mut per: HashMap<&str, usize> = HashMap::new();
        for p in &songs {
            *per.entry(p.song.artist_key.as_str()).or_default() += 1;
        }
        assert!(per.values().all(|n| *n <= MIX_PER_ARTIST), "{per:?}");
        let new = songs.iter().filter(|p| p.is_new).count();
        assert!(new >= 1 && new <= (MIX_SIZE as f64 * MIX_NEW).round() as usize);
        // Stable for the same seed, different with another.
        let again = m.mix_songs(&mix.members, &radio, NOW, 7);
        let keys = |v: &[Pick]| v.iter().map(|p| p.song.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&songs), keys(&again));
        assert_ne!(keys(&songs), keys(&m.mix_songs(&mix.members, &radio, NOW, 8)));
        assert!(
            m.mix_songs(&["nobody".into()], &radio, NOW, 7).is_empty(),
            "unknown artists make no mix"
        );
    }

    #[test]
    fn a_mix_shown_today_still_opens_after_its_group_moves_on() {
        let mut m = two_tastes();
        let shown = m.mixes(NOW, 7);
        // A new favourite takes over: the groups and anchors move.
        let mut t = NOW - 600;
        for i in 0..40 {
            let s = song(&format!("takeover{i}"), ["Ana", "Wu", "Newcomer"][i % 3]);
            m.apply(&listen(&s, Outcome::Finished, Source::Listener, t));
            t += 10;
        }
        let now_ids: Vec<u32> = m.mixes(NOW, 7).iter().map(|x| x.id).collect();
        assert!(
            shown.iter().any(|x| !now_ids.contains(&x.id)),
            "the groups should have moved: {now_ids:?}"
        );
        for mix in &shown {
            let songs = m.mix_songs(&mix.members, &[], NOW, 7);
            assert!(songs.len() >= MIX_MIN_SONGS, "{} has {} songs", mix.name, songs.len());
        }
    }

    #[test]
    fn every_mix_offered_has_songs_to_play_even_offline() {
        let mut m = two_tastes();
        // A third group with one song each: too thin for a mix.
        let mut t = NOW - 5 * DAY;
        for _ in 0..4 {
            for name in ["Thin1", "Thin2", "Thin3"] {
                let s = song(&format!("{name} only"), name);
                m.apply(&listen(&s, Outcome::Finished, Source::Listener, t));
                t += 200;
            }
            t += 3 * 3_600;
        }
        let mixes = m.mixes(NOW, 7);
        assert!(!mixes.is_empty());
        for mix in &mixes {
            assert!(!mix.name.starts_with("Thin"), "{} is too thin", mix.name);
            let songs = m.mix_songs(&mix.members, &[], NOW, 7);
            assert!(songs.len() >= MIX_MIN_SONGS, "{} has {} songs", mix.name, songs.len());
        }
    }

    #[test]
    fn because_follows_the_last_song_kept() {
        let mut m = Model::new(Layers::ALL);
        let (a, b, c) = (song("a", "A"), song("b", "B"), song("c", "C"));
        m.apply(&listen(
            &a,
            Outcome::Finished,
            Source::Listener,
            NOW - 3_000,
        ));
        m.apply(&listen(
            &a,
            Outcome::Finished,
            Source::Listener,
            NOW - 2_900,
        ));
        m.apply(&listen(
            &b,
            Outcome::Finished,
            Source::Listener,
            NOW - 2_000,
        ));
        assert_eq!(
            m.because_seed(NOW, &[]).unwrap().key,
            "b",
            "the latest, not the most played"
        );
        m.apply(&listen(
            &c,
            Outcome::SkippedEarly,
            Source::Listener,
            NOW - 1_000,
        ));
        assert_eq!(
            m.because_seed(NOW, &[]).unwrap().key,
            "b",
            "a skip isn't kept"
        );
        assert_eq!(m.because_seed(NOW, &["b".into()]).unwrap().key, "a");
        // A's other song, so "More like A" has somewhere to grow from.
        m.apply(&listen(
            &song("a2", "A"),
            Outcome::Played,
            Source::Listener,
            NOW - 3_100,
        ));
        let (artist, seed) = m.more_like(NOW, Some("a")).unwrap();
        assert_eq!(artist, "A");
        assert_eq!(seed.key, "a2");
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
