//! Exploration: discounted Thompson sampling over artists, and how much new
//! music the listener gets.
//!
//! Each artist is an arm with Beta(1 + kept, 1 + skipped), counted over the
//! 30-day memory, so old verdicts loosen (a non-stationary, discounted bandit).
//! An unknown artist is Beta(1, 1): sometimes drawn high, so it gets tried.

use super::rng::Rng;

/// How far one draw can move a score.
pub const WEIGHT: f64 = 1.5;
const MIN_NOVELTY: f64 = 0.10;
const MAX_NOVELTY: f64 = 0.40;

/// A draw centred on 0: −½..½.
pub fn draw(kept: f64, skipped: f64, rng: &mut Rng) -> f64 {
    rng.beta(1.0 + kept.max(0.0), 1.0 + skipped.max(0.0)) - 0.5
}

/// The share of a refill that may be new to the listener: 10–40 %, following
/// how often they keep a song on first hearing. Halved while they are skipping.
pub fn novelty(new_kept: f64, new_skipped: f64, cautious: bool) -> f64 {
    let rate = (new_kept + 1.0) / (new_kept + new_skipped + 2.0);
    let share = MIN_NOVELTY + (MAX_NOVELTY - MIN_NOVELTY) * rate;
    if cautious { share / 2.0 } else { share }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean(kept: f64, skipped: f64) -> f64 {
        let mut r = Rng::new(11);
        (0..5_000).map(|_| draw(kept, skipped, &mut r)).sum::<f64>() / 5_000.0
    }

    #[test]
    fn kept_artists_draw_high_skipped_low_unknown_in_between() {
        assert!(mean(10.0, 0.0) > 0.3);
        assert!(mean(0.0, 10.0) < -0.3);
        assert!(mean(0.0, 0.0).abs() < 0.02);
    }

    #[test]
    fn unknown_artists_sometimes_win() {
        let mut r = Rng::new(2);
        let wins = (0..1_000)
            .filter(|_| draw(0.0, 0.0, &mut r) > draw(3.0, 1.0, &mut r))
            .count();
        assert!(wins > 100 && wins < 500, "wins {wins}");
    }

    #[test]
    fn novelty_follows_first_listens() {
        let open = novelty(20.0, 2.0, false);
        let closed = novelty(2.0, 20.0, false);
        assert!(open > closed);
        assert!((MIN_NOVELTY..=MAX_NOVELTY).contains(&open));
        assert!((MIN_NOVELTY..=MAX_NOVELTY).contains(&closed));
        assert!((novelty(20.0, 2.0, true) - open / 2.0).abs() < 1e-12);
    }
}
