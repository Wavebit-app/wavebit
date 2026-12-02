//! What a listen is worth, and sums that forget.

pub const DAY: i64 = 86_400;
const SHORT_HALF_LIFE: f64 = 30.0 * DAY as f64;
const LONG_HALF_LIFE: f64 = 365.0 * DAY as f64;
/// How much "lately" counts against "always".
const SHORT_SHARE: f64 = 0.7;
/// 2026-01-01. Sums are kept relative to it, so nothing needs rebuilding.
const EPOCH: i64 = 1_767_225_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Ended, crossfaded out, or heard to 80 %.
    Finished,
    /// Crossed the play count but was left before the end.
    Played,
    /// Left after 30 s, before it counted.
    SkippedLate,
    /// Left in under 30 s.
    SkippedEarly,
    /// Played again straight after being heard (Previous or repeat).
    Replayed,
    /// Couldn't play.
    Failed,
    /// Carried over from the listening totals wavebit kept before Taste.
    Imported,
}

impl Outcome {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "finished" => Self::Finished,
            "played" => Self::Played,
            "skipped_late" => Self::SkippedLate,
            "skipped_early" => Self::SkippedEarly,
            "replayed" => Self::Replayed,
            "failed" => Self::Failed,
            "imported" => Self::Imported,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Played => "played",
            Self::SkippedLate => "skipped_late",
            Self::SkippedEarly => "skipped_early",
            Self::Replayed => "replayed",
            Self::Failed => "failed",
            Self::Imported => "imported",
        }
    }

    pub fn positive(self) -> bool {
        matches!(
            self,
            Self::Finished | Self::Played | Self::Replayed | Self::Imported
        )
    }

    pub fn skip(self) -> bool {
        matches!(self, Self::SkippedLate | Self::SkippedEarly)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Chosen by the listener: a list, an album, search, Play next.
    Listener,
    /// Suggested by Taste (AutoPlay, a mix, a station).
    Taste,
    /// Someone's pick in a party.
    Party,
    Imported,
}

impl Source {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "listener" => Self::Listener,
            "taste" => Self::Taste,
            "party" => Self::Party,
            "imported" => Self::Imported,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Listener => "listener",
            Self::Taste => "taste",
            Self::Party => "party",
            Self::Imported => "imported",
        }
    }
}

/// (positive, negative) evidence from one listen.
///
/// A skip counts fully against a suggestion, half against the listener's own
/// pick (they may just be browsing), and never in a party, where someone
/// else chose. A song the listener picked and kept counts half as much again.
pub fn reward(outcome: Outcome, source: Source, plays: u32) -> (f64, f64) {
    let (pos, neg) = match outcome {
        Outcome::Finished => (1.0, 0.0),
        Outcome::Played => (0.6, 0.0),
        Outcome::Replayed => (0.5, 0.0),
        Outcome::Imported => (0.6 * f64::from(plays.clamp(1, 10)), 0.0),
        Outcome::SkippedLate => (0.0, 0.3),
        Outcome::SkippedEarly => (0.0, 1.0),
        Outcome::Failed => (0.0, 0.0),
    };
    match source {
        Source::Listener => (pos * 1.5, neg * 0.5),
        Source::Taste | Source::Imported => (pos, neg),
        Source::Party => (pos * 0.5, 0.0),
    }
}

/// A sum where each part halves every 30 days ("lately") and every 365 days
/// ("always"). Stored against a fixed epoch, so adding is O(1) and reading
/// needs no rebuild: S = Σ r·2^((t−t₀)/h), read as S·2^(−(now−t₀)/h).
#[derive(Clone, Copy, Debug, Default)]
pub struct Decayed {
    short: f64,
    long: f64,
}

impl Decayed {
    pub fn add(&mut self, r: f64, at: i64) {
        let dt = (at - EPOCH) as f64;
        self.short += r * (dt / SHORT_HALF_LIFE).exp2();
        self.long += r * (dt / LONG_HALF_LIFE).exp2();
    }

    pub fn short(&self, now: i64) -> f64 {
        self.short * (-((now - EPOCH) as f64) / SHORT_HALF_LIFE).exp2()
    }

    pub fn long(&self, now: i64) -> f64 {
        self.long * (-((now - EPOCH) as f64) / LONG_HALF_LIFE).exp2()
    }

    pub fn blend(&self, now: i64) -> f64 {
        SHORT_SHARE * self.short(now) + (1.0 - SHORT_SHARE) * self.long(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = EPOCH + 400 * DAY;

    #[test]
    fn rewards_follow_the_table() {
        assert_eq!(reward(Outcome::Finished, Source::Taste, 1), (1.0, 0.0));
        assert_eq!(reward(Outcome::SkippedEarly, Source::Taste, 1), (0.0, 1.0));
        assert_eq!(
            reward(Outcome::SkippedEarly, Source::Listener, 1),
            (0.0, 0.5)
        );
        assert_eq!(reward(Outcome::Finished, Source::Listener, 1), (1.5, 0.0));
        assert_eq!(reward(Outcome::SkippedEarly, Source::Party, 1), (0.0, 0.0));
        assert_eq!(reward(Outcome::Failed, Source::Taste, 1), (0.0, 0.0));
        assert_eq!(reward(Outcome::Imported, Source::Imported, 50), (6.0, 0.0));
    }

    #[test]
    fn a_reward_halves_after_each_half_life() {
        let mut d = Decayed::default();
        d.add(1.0, NOW);
        assert!((d.short(NOW) - 1.0).abs() < 1e-9);
        assert!((d.short(NOW + 30 * DAY) - 0.5).abs() < 1e-9);
        assert!((d.long(NOW + 365 * DAY) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn epoch_sums_match_a_naive_recompute() {
        let events = [
            (1.0, NOW - 90 * DAY),
            (0.6, NOW - 10 * DAY),
            (1.0, NOW - DAY),
        ];
        let mut d = Decayed::default();
        for (r, at) in events {
            d.add(r, at);
        }
        let naive: f64 = events
            .iter()
            .map(|(r, at)| r * (-((NOW - at) as f64) / SHORT_HALF_LIFE).exp2())
            .sum();
        assert!((d.short(NOW) - naive).abs() < 1e-9);
    }

    #[test]
    fn names_round_trip() {
        for o in [
            Outcome::Finished,
            Outcome::Played,
            Outcome::SkippedLate,
            Outcome::SkippedEarly,
            Outcome::Replayed,
            Outcome::Failed,
            Outcome::Imported,
        ] {
            assert_eq!(Outcome::parse(o.name()), Some(o));
        }
        for s in [
            Source::Listener,
            Source::Taste,
            Source::Party,
            Source::Imported,
        ] {
            assert_eq!(Source::parse(s.name()), Some(s));
        }
        assert_eq!(Outcome::parse("nonsense"), None);
    }
}
