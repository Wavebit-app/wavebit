//! What Taste remembers about one song or one artist: how much it is liked
//! lately and always, how present it is in memory (ACT-R), and when in the
//! day it is played.

use std::collections::VecDeque;

use super::rewards::{DAY, Decayed};

/// Positive listens kept for the memory model.
const RECENT: usize = 32;
const EARLY_SKIPS: usize = 8;
/// ACT-R's standard decay.
const ACT_R_DECAY: f64 = 0.5;
/// Activation at which a song feels best: about one listen two days ago.
/// A song heard within the last few hours is past it, so it rests.
const PEAK: f64 = -6.0;
const WIDTH: f64 = 1.0;
/// Hour-of-day evidence below this says nothing.
const MIN_HOURS: f64 = 3.0;

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub pos: Decayed,
    pub neg: Decayed,
    /// Positive listens ever, for confidence.
    pub n_pos: u32,
    /// Times of recent positive listens, newest last.
    recent: VecDeque<i64>,
    early_skips: VecDeque<i64>,
    /// Listening per local hour and per weekday (0) / weekend (1).
    hours: [f64; 24],
    days: [f64; 2],
    pub first_heard: Option<i64>,
    pub last_heard: Option<i64>,
}

impl Profile {
    pub fn record(
        &mut self,
        pos: f64,
        neg: f64,
        early_skip: bool,
        at: i64,
        hour: u8,
        weekend: bool,
    ) {
        self.first_heard.get_or_insert(at);
        self.last_heard = Some(self.last_heard.map_or(at, |t| t.max(at)));
        if pos > 0.0 {
            self.pos.add(pos, at);
            self.n_pos += 1;
            self.recent.push_back(at);
            if self.recent.len() > RECENT {
                self.recent.pop_front();
            }
            self.hours[usize::from(hour % 24)] += pos;
            self.days[usize::from(weekend)] += pos;
        }
        if neg > 0.0 {
            self.neg.add(neg, at);
        }
        if early_skip {
            self.early_skips.push_back(at);
            if self.early_skips.len() > EARLY_SKIPS {
                self.early_skips.pop_front();
            }
        }
    }

    /// When it was last kept (finished or played), if lately.
    pub fn last_kept(&self) -> Option<i64> {
        self.recent.back().copied()
    }

    pub fn heard(&self) -> bool {
        self.first_heard.is_some()
    }

    /// A shrunk mean in −½..½: (pos + 1) / (pos + neg + 2) − ½. Unknown is 0.
    pub fn taste(&self, now: i64) -> f64 {
        let p = self.pos.blend(now).max(0.0);
        let n = self.neg.blend(now).max(0.0);
        (p + 1.0) / (p + n + 2.0) - 0.5
    }

    /// The same over the long memory only: what has always been liked.
    pub fn taste_always(&self, now: i64) -> f64 {
        let p = self.pos.long(now).max(0.0);
        let n = self.neg.long(now).max(0.0);
        (p + 1.0) / (p + n + 2.0) - 0.5
    }

    /// Hu, Koren & Volinsky's confidence, 1 + α·ln(1 + n/ε), scaled into 0..1.
    pub fn confidence(&self) -> f64 {
        let c = 1.0 + 2.0 * (1.0 + f64::from(self.n_pos)).ln();
        (c - 1.0) / (c + 1.0)
    }

    /// ACT-R base-level activation, ln Σ t^−d over recent positive listens.
    pub fn activation(&self, now: i64) -> Option<f64> {
        if self.recent.is_empty() {
            return None;
        }
        let sum: f64 = self
            .recent
            .iter()
            .map(|t| ((now - t).max(60) as f64).powf(-ACT_R_DECAY))
            .sum();
        Some(sum.ln())
    }

    pub fn early_skips_since(&self, since: i64) -> usize {
        self.early_skips.iter().filter(|t| **t >= since).count()
    }

    /// How much more than usual this is played at `hour` on this kind of day,
    /// in −1..1. A circular kernel spreads each hour to its neighbours, so 23:00
    /// counts for midnight too.
    pub fn time_match(&self, hour: u8, weekend: bool) -> f64 {
        let total: f64 = self.hours.iter().sum();
        if total < MIN_HOURS {
            return 0.0;
        }
        const KERNEL: [f64; 5] = [0.25, 0.5, 1.0, 0.5, 0.25];
        let at = |h: usize| -> f64 {
            KERNEL
                .iter()
                .enumerate()
                .map(|(i, k)| k * self.hours[(h + 24 + i - 2) % 24])
                .sum()
        };
        let all: f64 = (0..24).map(at).sum();
        let share = at(usize::from(hour % 24)) / all;
        let by_hour = (share * 24.0 - 1.0).clamp(-1.0, 1.0);
        let day_total = self.days[0] + self.days[1];
        // Weekends are 2 of 7 days.
        let expected = if weekend { 2.0 / 7.0 } else { 5.0 / 7.0 };
        let by_day =
            (self.days[usize::from(weekend)] / day_total / expected - 1.0).clamp(-1.0, 1.0);
        (0.8 * by_hour + 0.2 * by_day).clamp(-1.0, 1.0)
    }
}

/// The mere-exposure curve: a song gains appeal as it becomes familiar, peaks,
/// then wears out. −1 (overplayed) .. 1 (just right); forgotten songs fall back
/// towards 0, never below. A song never heard is 0.
pub fn freshness(activation: Option<f64>) -> f64 {
    let Some(a) = activation else { return 0.0 };
    let d = a - PEAK;
    if d >= 0.0 {
        2.0 * (-(d * d) / (2.0 * WIDTH * WIDTH)).exp() - 1.0
    } else {
        (-(d * d) / (8.0 * WIDTH * WIDTH)).exp()
    }
}

/// Loved, then left alone: a Rediscover candidate.
pub fn forgotten(profile: &Profile, now: i64) -> bool {
    profile.taste_always(now) > 0.2 && profile.last_heard.is_some_and(|t| now - t > 30 * DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn listened(times: &[i64]) -> Profile {
        let mut p = Profile::default();
        for t in times {
            p.record(1.0, 0.0, false, *t, 12, false);
        }
        p
    }

    #[test]
    fn unknown_tastes_neutral_and_evidence_moves_it() {
        let mut p = Profile::default();
        assert_eq!(p.taste(NOW), 0.0);
        p.record(1.0, 0.0, false, NOW, 12, false);
        assert!(p.taste(NOW) > 0.0);
        let mut q = Profile::default();
        q.record(0.0, 1.0, true, NOW, 12, false);
        assert!(q.taste(NOW) < 0.0);
        assert_eq!(q.early_skips_since(NOW - DAY), 1);
    }

    #[test]
    fn activation_rises_with_recency_and_repetition() {
        let old = listened(&[NOW - 60 * DAY]);
        let recent = listened(&[NOW - DAY]);
        let many = listened(&[NOW - DAY, NOW - 2 * DAY, NOW - 3 * DAY]);
        let a = |p: &Profile| p.activation(NOW).unwrap();
        assert!(a(&old) < a(&recent));
        assert!(a(&recent) < a(&many));
        assert_eq!(Profile::default().activation(NOW), None);
    }

    #[test]
    fn freshness_is_an_inverted_u() {
        let forgotten = freshness(listened(&[NOW - 300 * DAY]).activation(NOW));
        let fond = freshness(listened(&[NOW - 2 * DAY, NOW - 4 * DAY]).activation(NOW));
        let worn: Vec<i64> = (0..30).map(|i| NOW - i * 1800).collect();
        let worn = freshness(listened(&worn).activation(NOW));
        assert!(fond > forgotten, "fond {fond} forgotten {forgotten}");
        assert!(fond > worn, "fond {fond} worn {worn}");
        assert!(worn < 0.0);
        assert!(forgotten >= 0.0);
        assert!((freshness(Some(PEAK)) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn time_match_wraps_around_midnight() {
        let mut p = Profile::default();
        for i in 0..10 {
            p.record(1.0, 0.0, false, NOW + i, 23, false);
        }
        assert!(p.time_match(23, false) > 0.5);
        assert!(p.time_match(0, false) > 0.0, "midnight borrows from 23:00");
        assert!(p.time_match(12, false) < 0.0);
        assert_eq!(Profile::default().time_match(3, false), 0.0);
    }

    #[test]
    fn confidence_grows_but_levels_off() {
        let one = listened(&[NOW]).confidence();
        let ten = listened(&(0..10).map(|i| NOW - i).collect::<Vec<_>>()).confidence();
        let thirty = listened(&(0..30).map(|i| NOW - i).collect::<Vec<_>>()).confidence();
        assert!(one < ten && ten < thirty && thirty < 1.0);
        assert!(thirty - ten < ten - one);
    }

    #[test]
    fn loved_and_left_is_forgotten() {
        let p = listened(&[NOW - 90 * DAY, NOW - 91 * DAY, NOW - 92 * DAY]);
        // Lately has faded, but "always" still remembers.
        assert!(forgotten(&p, NOW));
        assert!(!forgotten(&listened(&[NOW - DAY]), NOW));
    }
}
