//! A simulated listener, to show the engine learns and that each layer earns
//! its place. Everything is seeded, so the numbers are the same every run.
//!
//! The world: 6 hidden genres × 10 artists × 40 songs. A song's radio is
//! mostly its own genre, like YouTube's. The listener:
//! - loves genre 0, likes 1, is lukewarm on 2, dislikes 3 and 5;
//! - plays genre 4 only at night;
//! - tires of songs heard too often (satiation);
//! - on day 30 goes off genre 0 and falls for genre 3.
//!
//! Each day has an afternoon and a night session: three songs the listener
//! picks, then AutoPlay. Run with `--nocapture` to see the table.

use std::collections::{HashMap, HashSet};

use super::model::{Layers, Listen, Mode, Model, Request, Song};
use super::rewards::{DAY, Outcome, Source};
use super::rng::Rng;

const GENRES: usize = 6;
const ARTISTS_PER_GENRE: usize = 10;
const SONGS_PER_ARTIST: usize = 40;
const NIGHT_GENRE: usize = 4;
const DAYS: i64 = 60;
const SHIFT_DAY: i64 = 30;
const AUTOPLAY_PER_SESSION: usize = 16;
const START: i64 = 1_800_000_000 - 1_800_000_000 % DAY;
const BLOCK_DAY: i64 = 5;
/// A liked artist the listener blocks on day 5 anyway.
const BLOCKED_ARTIST: usize = 3;

struct World {
    songs: Vec<Song>,
    noise: Vec<f64>,
}

fn genre_of(song: usize) -> usize {
    song / (ARTISTS_PER_GENRE * SONGS_PER_ARTIST)
}

fn artist_of(song: usize) -> usize {
    song / SONGS_PER_ARTIST
}

impl World {
    fn new(seed: u64) -> Self {
        let mut r = Rng::new(42 + seed);
        let n = GENRES * ARTISTS_PER_GENRE * SONGS_PER_ARTIST;
        let songs = (0..n)
            .map(|i| Song {
                key: format!("s{i}"),
                id: format!("youtube:s{i:0>10}"),
                title: format!("Song {i}"),
                artist: format!("Artist {}", artist_of(i)),
                artist_key: format!("a{}", artist_of(i)),
                duration_ms: 200_000,
                video_id: Some(format!("s{i:0>10}")),
                ..Song::default()
            })
            .collect();
        let noise = (0..GENRES * ARTISTS_PER_GENRE)
            .map(|_| (r.uniform() - 0.5) * 0.16)
            .collect();
        Self { songs, noise }
    }

    /// YouTube's radio for a song: 40 songs, 80 % from its own genre.
    fn radio(&self, seed: usize) -> Vec<Song> {
        let mut r = Rng::new(seed as u64 * 7 + 1);
        let per_genre = ARTISTS_PER_GENRE * SONGS_PER_ARTIST;
        let mut out: Vec<usize> = vec![];
        while out.len() < 40 {
            let g = if r.uniform() < 0.8 {
                genre_of(seed)
            } else {
                r.below(GENRES)
            };
            let s = g * per_genre + r.below(per_genre);
            if s != seed && !out.contains(&s) {
                out.push(s);
            }
        }
        out.into_iter().map(|s| self.songs[s].clone()).collect()
    }
}

/// How likely the listener keeps a song of `genre` on `day` at `hour`.
fn affinity(genre: usize, day: i64, hour: u8) -> f64 {
    let night = !(6..20).contains(&hour);
    match genre {
        0 if day >= SHIFT_DAY => 0.25,
        0 => 0.92,
        1 => 0.8,
        2 => 0.45,
        3 if day >= SHIFT_DAY => 0.92,
        3 => 0.2,
        NIGHT_GENRE if night => 0.85,
        NIGHT_GENRE => 0.15,
        _ => 0.1,
    }
}

#[derive(Default, Debug, Clone)]
struct Report {
    /// Per day: (suggestions heard, skipped early).
    days: Vec<(u32, u32)>,
    blocked_suggested: u32,
    /// Suggestions in days 37–44, per genre.
    after_shift: [u32; GENRES],
    /// Night-genre share of suggestions, afternoons vs nights (days 10–29).
    night_genre: [(u32, u32); 2],
    new_share: Vec<f64>,
    artist_spread: Vec<f64>,
    mix_purity: f64,
    /// Suggestions days 10–29 per genre, afternoon and night.
    genres: [[u32; GENRES]; 2],
}

impl Report {
    fn skip_rate(&self, days: std::ops::Range<usize>) -> f64 {
        let (heard, skipped) = self.days[days]
            .iter()
            .fold((0, 0), |a, d| (a.0 + d.0, a.1 + d.1));
        f64::from(skipped) / f64::from(heard.max(1))
    }

    fn mean(v: &[f64]) -> f64 {
        v.iter().sum::<f64>() / v.len().max(1) as f64
    }
}

/// Listeners averaged over, so a layer's effect isn't one listener's luck.
const LISTENERS: u64 = 5;

fn run(layers: Layers, seed: u64) -> Report {
    let world = World::new(seed);
    let mut model = Model::new(layers);
    let mut listener = Rng::new(7 + seed * 1_000);
    let mut report = Report {
        days: vec![(0, 0); DAYS as usize],
        ..Report::default()
    };
    let mut heard_at: HashMap<usize, Vec<i64>> = HashMap::new();
    let index = |s: &Song| s.key[1..].parse::<usize>().unwrap();

    for day in 0..DAYS {
        if day == BLOCK_DAY {
            model.block(true, &format!("a{BLOCKED_ARTIST}"), START + day * DAY);
        }
        for (session, hour) in [13u8, 21].into_iter().enumerate() {
            let mut t = START + day * DAY + i64::from(hour) * 3600;
            let mut heard_now: HashSet<String> = HashSet::new();
            let mut last_kept: Option<usize> = None;

            // How the listener reacts to a song.
            let react = |song: usize,
                         t: i64,
                         listener: &mut Rng,
                         heard_at: &mut HashMap<usize, Vec<i64>>|
             -> Outcome {
                let recent = heard_at
                    .get(&song)
                    .map_or(0, |v| v.iter().filter(|h| t - **h < 2 * DAY).count());
                let p = (affinity(genre_of(song), day, hour) + world.noise[artist_of(song)])
                    .clamp(0.02, 0.98)
                    * 0.8f64.powi(recent as i32);
                let outcome = if listener.uniform() < p {
                    if listener.uniform() < 0.8 {
                        Outcome::Finished
                    } else {
                        Outcome::Played
                    }
                } else if listener.uniform() < 0.7 {
                    Outcome::SkippedEarly
                } else {
                    Outcome::SkippedLate
                };
                if outcome.positive() {
                    heard_at.entry(song).or_default().push(t);
                }
                outcome
            };

            // Three songs of the listener's own choosing, from what they like now.
            for _ in 0..3 {
                let genre = loop {
                    let g = listener.below(GENRES);
                    if listener.uniform() < affinity(g, day, hour).powi(3) {
                        break g;
                    }
                };
                let song = genre * ARTISTS_PER_GENRE * SONGS_PER_ARTIST
                    + listener.below(ARTISTS_PER_GENRE * SONGS_PER_ARTIST);
                let outcome = react(song, t, &mut listener, &mut heard_at);
                model.apply(&Listen {
                    song: world.songs[song].clone(),
                    outcome,
                    source: Source::Listener,
                    at: t,
                    hour,
                    weekend: false,
                    plays: 1,
                });
                heard_now.insert(world.songs[song].key.clone());
                if outcome.positive() {
                    last_kept = Some(song);
                }
                t += 200;
            }

            // Then AutoPlay, as the app runs it.
            let mut queue: Vec<usize> = vec![];
            let mut played = 0;
            let mut refills = 0;
            while played < AUTOPLAY_PER_SESSION && refills < 12 {
                if queue.is_empty() {
                    refills += 1;
                    let Some(seed) = last_kept else { break };
                    let radio = world.radio(seed);
                    model.pool(&world.songs[seed], &radio);
                    let picks = model.next(&Request {
                        mode: Mode::AutoPlay,
                        seeds: vec![world.songs[seed].key.clone()],
                        radio,
                        locals: vec![],
                        exclude: heard_now.iter().cloned().collect(),
                        available: None,
                        offline: false,
                        limit: 10,
                        now: t,
                        hour,
                        weekend: false,
                        seed: (day * 10 + session as i64) as u64,
                    });
                    if picks.is_empty() {
                        break;
                    }
                    let artists: HashSet<&str> =
                        picks.iter().map(|p| p.song.artist_key.as_str()).collect();
                    report
                        .artist_spread
                        .push(artists.len() as f64 / picks.len() as f64);
                    report.new_share.push(
                        picks.iter().filter(|p| p.is_new).count() as f64 / picks.len() as f64,
                    );
                    queue = picks.iter().map(|p| index(&p.song)).collect();
                }
                let song = queue.remove(0);
                let outcome = react(song, t, &mut listener, &mut heard_at);
                let reseed = model.apply(&Listen {
                    song: world.songs[song].clone(),
                    outcome,
                    source: Source::Taste,
                    at: t,
                    hour,
                    weekend: false,
                    plays: 1,
                });
                heard_now.insert(world.songs[song].key.clone());
                played += 1;
                t += if outcome == Outcome::SkippedEarly {
                    15
                } else {
                    200
                };

                let d = &mut report.days[day as usize];
                d.0 += 1;
                d.1 += u32::from(outcome == Outcome::SkippedEarly);
                if day >= BLOCK_DAY && artist_of(song) == BLOCKED_ARTIST {
                    report.blocked_suggested += 1;
                }
                if (37..45).contains(&day) {
                    report.after_shift[genre_of(song)] += 1;
                }
                if (10..30).contains(&day) {
                    report.genres[session][genre_of(song)] += 1;
                }
                if (10..30).contains(&day) {
                    let slot = &mut report.night_genre[session];
                    slot.0 += 1;
                    slot.1 += u32::from(genre_of(song) == NIGHT_GENRE);
                }
                if outcome.positive() {
                    last_kept = Some(song);
                }
                if reseed {
                    queue.clear();
                }
            }
        }
    }

    // How pure the listener's mixes are, by the genres of their seed songs.
    let mixes = model.mixes(START + DAYS * DAY, DAYS);
    let purity: Vec<f64> = mixes
        .iter()
        .filter(|m| !m.seeds.is_empty())
        .map(|m| {
            let mut count = [0usize; GENRES];
            for s in &m.seeds {
                count[genre_of(index(s))] += 1;
            }
            *count.iter().max().unwrap() as f64 / m.seeds.len() as f64
        })
        .collect();
    report.mix_purity = Report::mean(&purity);
    report
}

fn ladder() -> Vec<(&'static str, Layers)> {
    let mut l = Layers::RADIO;
    let mut out = vec![("radio only", l)];
    l.taste = true;
    out.push(("+ taste (L1)", l));
    l.walk = true;
    out.push(("+ graphs & walk (L2-3)", l));
    l.learn = true;
    l.bandit = true;
    out.push(("+ learner & bandit (L4-5)", l));
    l.diversify = true;
    out.push(("+ diversity (L6)", l));
    l.steer = true;
    out.push(("+ steering (L7)", l));
    l.flow = true;
    out.push(("+ flow order (Q)", l));
    out.push(("all (and calibration)", Layers::ALL));
    out
}

/// Mean skip rate over listeners in a range of days.
fn skips(reports: &[Report], days: std::ops::Range<usize>) -> f64 {
    reports
        .iter()
        .map(|r| r.skip_rate(days.clone()))
        .sum::<f64>()
        / reports.len() as f64
}

#[test]
fn each_layer_earns_its_place() {
    let runs: Vec<(&str, Vec<Report>)> = ladder()
        .into_iter()
        .map(|(name, layers)| (name, (0..LISTENERS).map(|s| run(layers, s)).collect()))
        .collect();
    println!(
        "{:<28} {:>9} {:>9} {:>9} {:>9} {:>6} {:>7}",
        "early skips, 5 listeners", "days 0-9", "10-29", "30-36", "37-59", "new", "spread"
    );
    for (name, r) in &runs {
        let mean = |f: &dyn Fn(&Report) -> f64| r.iter().map(f).sum::<f64>() / r.len() as f64;
        println!(
            "{name:<28} {:>8.1}% {:>8.1}% {:>8.1}% {:>8.1}% {:>5.0}% {:>6.0}%",
            100.0 * skips(r, 0..10),
            100.0 * skips(r, 10..30),
            100.0 * skips(r, 30..37),
            100.0 * skips(r, 37..60),
            100.0 * mean(&|r| Report::mean(&r.new_share)),
            100.0 * mean(&|r| Report::mean(&r.artist_spread)),
        );
    }
    // Once it has learned (days 10–29) and after it has followed a change of taste (37–59).
    for days in [10..30, 37..60] {
        let radio = skips(&runs[0].1, days.clone());
        let all = skips(&runs.last().unwrap().1, days.clone());
        assert!(
            all < radio * 0.75,
            "days {days:?}: the full stack ({all:.3}) should skip far less than radio ({radio:.3})"
        );
        for pair in runs[1..].windows(2) {
            let (before, after) = (
                skips(&pair[0].1, days.clone()),
                skips(&pair[1].1, days.clone()),
            );
            assert!(
                after <= before + 0.015,
                "days {days:?}: {} ({after:.3}) is worse than {} ({before:.3})",
                pair[1].0,
                pair[0].0
            );
        }
    }
}

#[test]
fn the_full_engine_behaves() {
    let r = run(Layers::ALL, 0);
    println!(
        "after shift {:?}, night {:?}, genres {:?}, mix purity {:.2}",
        r.after_shift, r.night_genre, r.genres, r.mix_purity
    );
    assert_eq!(r.blocked_suggested, 0, "a blocked artist came back");
    assert!(
        r.after_shift[3] > r.after_shift[0],
        "a week after the listener's taste moved, the new love leads: {:?}",
        r.after_shift
    );
    let share = |(n, night): (u32, u32)| f64::from(night) / f64::from(n.max(1));
    assert!(
        share(r.night_genre[1]) > share(r.night_genre[0]) * 2.0,
        "night music at night: afternoon {:.3}, night {:.3}",
        share(r.night_genre[0]),
        share(r.night_genre[1])
    );
    let new = Report::mean(&r.new_share);
    assert!((0.05..=0.45).contains(&new), "new music share {new:.3}");
    assert!(r.mix_purity >= 0.75, "mix purity {:.3}", r.mix_purity);
}
