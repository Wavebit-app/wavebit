//! The scorer: online logistic regression over a suggestion's features,
//! trained on what happened to Taste's own suggestions (kept or skipped).
//! It starts from hand-set weights, so the first day already behaves, and is
//! pulled back towards them (L2 to the prior) so a few odd days can't wreck it.

pub const FEATURES: usize = 12;

/// Indices into a feature vector.
pub mod f {
    pub const WALK: usize = 0;
    pub const RADIO: usize = 1;
    pub const ARTIST: usize = 2;
    pub const SONG: usize = 3;
    pub const CONFIDENCE: usize = 4;
    pub const FRESHNESS: usize = 5;
    pub const TIME: usize = 6;
    pub const MARKOV: usize = 7;
    /// Filled by audio similarity of library files (a later phase); 0 until then.
    #[allow(dead_code)]
    pub const AUDIO: usize = 8;
    pub const NEW: usize = 9;
    pub const SAME_ARTIST: usize = 10;
    pub const BIAS: usize = 11;
}

pub type Features = [f64; FEATURES];

pub const PRIOR: Features = [1.2, 1.4, 1.6, 1.0, 0.3, 0.6, 0.5, 0.8, 0.5, 0.0, -0.3, 0.0];
const L2: f64 = 0.01;
const LEARNING_RATE: f64 = 0.15;

#[derive(Clone, Debug, PartialEq)]
pub struct Learner {
    pub w: Features,
    /// Outcomes learned from.
    pub n: u32,
}

impl Default for Learner {
    fn default() -> Self {
        Self { w: PRIOR, n: 0 }
    }
}

fn sigmoid(z: f64) -> f64 {
    1.0 / (1.0 + (-z).exp())
}

impl Learner {
    /// The logit: higher is likelier to be kept.
    pub fn score(&self, x: &Features) -> f64 {
        self.w.iter().zip(x).map(|(w, x)| w * x).sum()
    }

    pub fn p(&self, x: &Features) -> f64 {
        sigmoid(self.score(x))
    }

    /// One step of SGD on log loss; `kept` is true for finished or played.
    pub fn update(&mut self, x: &Features, kept: bool) {
        let y = if kept { 1.0 } else { 0.0 };
        let err = y - self.p(x);
        let rate = LEARNING_RATE / (1.0 + f64::from(self.n) / 50.0).sqrt();
        for i in 0..FEATURES {
            self.w[i] += rate * (err * x[i] - L2 * (self.w[i] - PRIOR[i]));
        }
        self.n += 1;
    }

    pub fn to_text(&self) -> String {
        let w: Vec<String> = self.w.iter().map(|w| format!("{w:.6}")).collect();
        format!("{};{}", self.n, w.join(","))
    }

    /// Anything unreadable gives the prior back.
    pub fn from_text(text: &str) -> Self {
        let parse = || -> Option<Self> {
            let (n, w) = text.split_once(';')?;
            let w: Vec<f64> = w
                .split(',')
                .map(|v| v.parse().ok())
                .collect::<Option<_>>()?;
            let w: Features = w.try_into().ok()?;
            w.iter()
                .all(|v| v.is_finite() && v.abs() < 100.0)
                .then_some(Self {
                    w,
                    n: n.parse().ok()?,
                })
        };
        parse().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taste::rng::Rng;

    #[test]
    fn learns_what_this_listener_cares_about() {
        // This listener keeps songs at the right time of day and ignores the radio's order.
        let mut l = Learner::default();
        let mut r = Rng::new(5);
        let sample = |r: &mut Rng| -> (Features, bool) {
            let mut x = [0.0; FEATURES];
            x[f::RADIO] = r.uniform();
            x[f::TIME] = r.uniform() * 2.0 - 1.0;
            x[f::BIAS] = 1.0;
            let kept = x[f::TIME] > 0.0;
            (x, kept)
        };
        for _ in 0..3_000 {
            let (x, kept) = sample(&mut r);
            l.update(&x, kept);
        }
        assert!(l.w[f::TIME] > PRIOR[f::TIME] * 3.0, "time {}", l.w[f::TIME]);
        assert!(l.w[f::RADIO] < PRIOR[f::RADIO], "radio {}", l.w[f::RADIO]);
        let right = (0..1_000)
            .filter(|_| {
                let (x, kept) = sample(&mut r);
                (l.p(&x) > 0.5) == kept
            })
            .count();
        assert!(right > 900, "accuracy {right}/1000");
    }

    #[test]
    fn round_trips_and_rejects_junk() {
        let mut l = Learner::default();
        l.update(&[1.0; FEATURES], false);
        let back = Learner::from_text(&l.to_text());
        assert_eq!(back.n, 1);
        assert!(back.w.iter().zip(&l.w).all(|(a, b)| (a - b).abs() < 1e-5));
        assert_eq!(Learner::from_text("junk"), Learner::default());
        assert_eq!(Learner::from_text("1;1,2"), Learner::default());
        assert_eq!(
            Learner::from_text(&format!("1;{}", ["NaN"; FEATURES].join(","))),
            Learner::default()
        );
    }
}
