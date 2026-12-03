//! The current sitting: what was just enjoyed, what was just skipped, and
//! when to change course. A gap of 30 minutes starts a new session.

use std::collections::VecDeque;

use super::rewards::{Outcome, Source};

pub const GAP: i64 = 30 * 60;
/// Songs either side that count as "heard together".
pub const WINDOW: usize = 3;
const RECENT: usize = 5;
/// Course changes per session, so a skipping spree can't hammer the radio.
const MAX_RESEEDS: u32 = 3;

#[derive(Default, Debug)]
pub struct Session {
    last_at: Option<i64>,
    /// Recent positive listens, newest first, with their weight.
    positives: VecDeque<(u32, f64)>,
    /// The previous listen and whether it was kept.
    last: Option<(u32, bool)>,
    suggestion_skips: u32,
    reseeds: u32,
    /// After a reseed: fewer new songs until one is kept.
    pub cautious: bool,
}

pub struct Observed {
    /// Earlier positive listens of this session, with weight and distance.
    pub together: Vec<(u32, f64, usize)>,
    /// The song played just before, when it was kept too.
    pub after: Option<u32>,
    /// Two suggestions in a row were skipped early: drop the rest and start again.
    pub reseed: bool,
    /// This listen began a new sitting.
    pub new_session: bool,
}

impl Session {
    pub fn observe(
        &mut self,
        song: u32,
        outcome: Outcome,
        source: Source,
        weight: f64,
        at: i64,
        was_new: bool,
    ) -> Observed {
        let new_session = self.last_at.is_none_or(|t| at - t > GAP);
        if new_session {
            *self = Self::default();
        }
        self.last_at = Some(at);
        let mut seen = Observed {
            together: vec![],
            after: None,
            reseed: false,
            new_session,
        };
        if outcome.positive() {
            seen.together = self
                .positives
                .iter()
                .take(WINDOW)
                .enumerate()
                .filter(|(_, (s, _))| *s != song)
                .map(|(i, (s, w))| (*s, *w, i + 1))
                .collect();
            if let Some((prev, true)) = self.last
                && prev != song
            {
                seen.after = Some(prev);
            }
            self.positives.retain(|(s, _)| *s != song);
            self.positives.push_front((song, weight));
            self.positives.truncate(RECENT);
            if source == Source::Taste {
                self.suggestion_skips = 0;
                if was_new {
                    self.cautious = false;
                }
            }
        } else if outcome == Outcome::SkippedEarly && source == Source::Taste {
            self.suggestion_skips += 1;
            if self.suggestion_skips >= 2 && self.reseeds < MAX_RESEEDS {
                seen.reseed = true;
                self.suggestion_skips = 0;
                self.reseeds += 1;
                self.cautious = true;
            }
        }
        self.last = Some((song, outcome.positive()));
        seen
    }

    /// What was just enjoyed, newest first, weighted by recency.
    pub fn seeds(&self) -> Vec<(u32, f64)> {
        let mut w = 1.0;
        self.positives
            .iter()
            .map(|(s, _)| {
                let out = (*s, w);
                w *= 0.6;
                out
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000;

    #[test]
    fn two_early_skips_of_suggestions_reseed() {
        let mut s = Session::default();
        s.observe(1, Outcome::Finished, Source::Listener, 1.0, T, false);
        assert!(
            !s.observe(2, Outcome::SkippedEarly, Source::Taste, 0.0, T + 10, true)
                .reseed
        );
        let seen = s.observe(3, Outcome::SkippedEarly, Source::Taste, 0.0, T + 20, true);
        assert!(seen.reseed);
        assert!(s.cautious);
        assert_eq!(s.seeds()[0].0, 1, "steer back to what was kept");
        // Keeping a new suggestion opens up again.
        s.observe(4, Outcome::Finished, Source::Taste, 1.0, T + 300, true);
        assert!(!s.cautious);
    }

    #[test]
    fn the_listener_skipping_their_own_list_doesnt_reseed() {
        let mut s = Session::default();
        for i in 0..4 {
            assert!(
                !s.observe(
                    i,
                    Outcome::SkippedEarly,
                    Source::Listener,
                    0.0,
                    T + i64::from(i),
                    false
                )
                .reseed
            );
        }
    }

    #[test]
    fn reseeds_are_capped() {
        let mut s = Session::default();
        let n = (0..20)
            .filter(|i| {
                s.observe(
                    *i,
                    Outcome::SkippedEarly,
                    Source::Taste,
                    0.0,
                    T + i64::from(*i),
                    true,
                )
                .reseed
            })
            .count();
        assert_eq!(n as u32, MAX_RESEEDS);
    }

    #[test]
    fn heard_together_and_played_after() {
        let mut s = Session::default();
        s.observe(1, Outcome::Finished, Source::Listener, 1.0, T, false);
        s.observe(2, Outcome::Finished, Source::Listener, 1.0, T + 200, false);
        let seen = s.observe(3, Outcome::Played, Source::Listener, 0.6, T + 400, false);
        assert_eq!(seen.after, Some(2));
        assert_eq!(seen.together, vec![(2, 1.0, 1), (1, 1.0, 2)]);
        // A skip in between breaks "played after".
        s.observe(
            4,
            Outcome::SkippedEarly,
            Source::Listener,
            0.0,
            T + 500,
            false,
        );
        assert_eq!(
            s.observe(5, Outcome::Finished, Source::Listener, 1.0, T + 700, false)
                .after,
            None
        );
    }

    #[test]
    fn a_long_gap_starts_a_new_session() {
        let mut s = Session::default();
        s.observe(1, Outcome::Finished, Source::Listener, 1.0, T, false);
        let seen = s.observe(
            2,
            Outcome::Finished,
            Source::Listener,
            1.0,
            T + GAP + 1,
            false,
        );
        assert!(seen.together.is_empty());
        assert_eq!(seen.after, None);
    }
}
