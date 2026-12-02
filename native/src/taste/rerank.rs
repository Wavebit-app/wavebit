//! Turning scored candidates into a list: calibrated to the listener's mix of
//! tastes (Steck, "Calibrated Recommendations", 2018), spread across artists
//! (maximal marginal relevance), within the artist caps AutoPlay always had,
//! and with a set share of music new to the listener.

use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub song: u32,
    pub artist: u32,
    pub score: f64,
    pub is_new: bool,
    /// The taste community of its artist, when it has one.
    pub community: Option<u32>,
}

pub struct Options<'a> {
    pub limit: usize,
    pub seed_artist: Option<u32>,
    /// Songs per artist, and for the seed's own artist.
    pub per_artist: usize,
    pub per_seed_artist: usize,
    /// (at least, at most) songs new to the listener.
    pub new: Option<(usize, usize)>,
    /// The listener's share per community, to calibrate to.
    pub target: Option<&'a HashMap<u32, f64>>,
    /// Steck's λ: how much calibration weighs against score.
    pub calibration: f64,
    /// How much likeness to songs already picked costs.
    pub diversity: f64,
    /// How alike two artists are, 0..1.
    pub artist_likeness: &'a dyn Fn(u32, u32) -> f64,
}

/// Steck's smoothing, so KL never divides by zero.
const SMOOTHING: f64 = 0.01;

/// KL(q ‖ p̃) where p is the community share among `picked` and p̃ = (1−α)p + αq.
pub fn calibration_kl(target: &HashMap<u32, f64>, picked: &[&Candidate]) -> f64 {
    let known: Vec<u32> = picked.iter().filter_map(|c| c.community).collect();
    let n = known.len() as f64;
    target
        .iter()
        .filter(|(_, q)| **q > 0.0)
        .map(|(c, q)| {
            let p = if n > 0.0 {
                known.iter().filter(|k| *k == c).count() as f64 / n
            } else {
                0.0
            };
            let smoothed = (1.0 - SMOOTHING) * p + SMOOTHING * q;
            q * (q / smoothed).ln()
        })
        .sum()
}

/// Greedy selection; returns indices into `candidates`, best first.
pub fn select(candidates: &[Candidate], o: &Options) -> Vec<usize> {
    if candidates.is_empty() {
        return vec![];
    }
    // Scores to 0..1, so calibration and diversity weigh the same on any scale.
    let (lo, hi) = candidates
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), c| {
            (lo.min(c.score), hi.max(c.score))
        });
    let norm = |s: f64| if hi > lo { (s - lo) / (hi - lo) } else { 1.0 };

    let mut picked: Vec<usize> = vec![];
    let mut per_artist: HashMap<u32, usize> = HashMap::new();
    let mut used = vec![false; candidates.len()];
    let mut new_count = 0;
    let any_new = candidates.iter().any(|c| c.is_new);
    let any_old = candidates.iter().any(|c| !c.is_new);

    while picked.len() < o.limit {
        let left = o.limit - picked.len();
        let (need_new, no_more_new) = match o.new {
            Some((min, max)) => (
                any_new && min.saturating_sub(new_count) >= left,
                any_old && new_count >= max,
            ),
            None => (false, false),
        };
        let mut best: Option<(usize, f64)> = None;
        for (i, c) in candidates.iter().enumerate() {
            if used[i] || (need_new && !c.is_new) || (no_more_new && c.is_new) {
                continue;
            }
            let cap = if Some(c.artist) == o.seed_artist {
                o.per_seed_artist
            } else {
                o.per_artist
            };
            if per_artist.get(&c.artist).copied().unwrap_or(0) >= cap {
                continue;
            }
            let mut value = norm(c.score);
            if let Some(target) = o.target {
                let mut with: Vec<&Candidate> = picked.iter().map(|j| &candidates[*j]).collect();
                with.push(c);
                // KL describes the whole list, so each pick's share of it is
                // scaled by the list's length; otherwise it fades as the list grows.
                let kl = calibration_kl(target, &with) * with.len() as f64;
                value = (1.0 - o.calibration) * value - o.calibration * kl;
            }
            if o.diversity > 0.0 {
                let likeness = picked
                    .iter()
                    .map(|j| {
                        let d = &candidates[*j];
                        if d.artist == c.artist {
                            1.0
                        } else {
                            (o.artist_likeness)(c.artist, d.artist)
                        }
                    })
                    .fold(0.0, f64::max);
                value -= o.diversity * likeness;
            }
            if best.is_none_or(|(_, v)| value > v) {
                best = Some((i, value));
            }
        }
        let Some((i, _)) = best else { break };
        used[i] = true;
        picked.push(i);
        *per_artist.entry(candidates[i].artist).or_default() += 1;
        new_count += usize::from(candidates[i].is_new);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(song: u32, artist: u32, score: f64, is_new: bool, community: Option<u32>) -> Candidate {
        Candidate {
            song,
            artist,
            score,
            is_new,
            community,
        }
    }

    fn plain<'a>(limit: usize, likeness: &'a dyn Fn(u32, u32) -> f64) -> Options<'a> {
        Options {
            limit,
            seed_artist: None,
            per_artist: 2,
            per_seed_artist: 4,
            new: None,
            target: None,
            calibration: 0.0,
            diversity: 0.0,
            artist_likeness: likeness,
        }
    }

    const UNLIKE: &dyn Fn(u32, u32) -> f64 = &|_, _| 0.0;

    #[test]
    fn caps_hold() {
        let c: Vec<Candidate> = (0..10)
            .map(|i| cand(i, 1, 10.0 - f64::from(i), false, None))
            .collect();
        assert_eq!(select(&c, &plain(10, UNLIKE)).len(), 2);
        let mut o = plain(10, UNLIKE);
        o.seed_artist = Some(1);
        assert_eq!(select(&c, &o).len(), 4);
    }

    #[test]
    fn plain_selection_keeps_score_order() {
        let c: Vec<Candidate> = (0..5)
            .map(|i| cand(i, i, f64::from(i), false, None))
            .collect();
        assert_eq!(select(&c, &plain(3, UNLIKE)), vec![4, 3, 2]);
    }

    #[test]
    fn calibration_follows_the_listeners_mix() {
        // 70 % community 1, 30 % community 2; raw scores put all of 1 first.
        let mut c: Vec<Candidate> = (0..10)
            .map(|i| cand(i, i, 2.0 - f64::from(i) * 0.01, false, Some(1)))
            .collect();
        c.extend((10..20).map(|i| cand(i, i, 1.9 - f64::from(i - 10) * 0.01, false, Some(2))));
        let target: HashMap<u32, f64> = [(1, 0.7), (2, 0.3)].into();
        let raw = select(&c, &plain(10, UNLIKE));
        let mut o = plain(10, UNLIKE);
        o.target = Some(&target);
        o.calibration = 0.5;
        let calibrated = select(&c, &o);
        let kl = |ids: &[usize]| {
            calibration_kl(&target, &ids.iter().map(|i| &c[*i]).collect::<Vec<_>>())
        };
        assert!(kl(&calibrated) < kl(&raw));
        let twos = calibrated
            .iter()
            .filter(|i| c[**i].community == Some(2))
            .count();
        assert!((2..=4).contains(&twos), "{twos} of 10 from community 2");
    }

    #[test]
    fn novelty_bounds_hold() {
        let mut c: Vec<Candidate> = (0..10).map(|i| cand(i, i, 5.0, false, None)).collect();
        c.extend((10..20).map(|i| cand(i, i, 1.0, true, None)));
        let mut o = plain(10, UNLIKE);
        o.new = Some((2, 4));
        let new = select(&c, &o).iter().filter(|i| c[**i].is_new).count();
        assert_eq!(
            new, 2,
            "the minimum is kept even though new songs score lower"
        );
        for s in c.iter_mut().filter(|s| s.is_new) {
            s.score = 9.0;
        }
        let new = select(&c, &o).iter().filter(|i| c[**i].is_new).count();
        assert_eq!(new, 4, "and the maximum even though they score higher");
    }

    #[test]
    fn diversity_spreads_similar_artists() {
        // Artists 1 and 2 are near twins; 3 is different but scores a bit lower.
        let likeness: &dyn Fn(u32, u32) -> f64 = &|a, b| {
            if a.min(b) == 1 && a.max(b) == 2 {
                0.9
            } else {
                0.0
            }
        };
        let c = vec![
            cand(0, 1, 1.0, false, None),
            cand(1, 2, 0.95, false, None),
            cand(2, 3, 0.9, false, None),
            cand(3, 4, 0.0, false, None),
        ];
        let mut o = plain(2, likeness);
        o.diversity = 0.5;
        assert_eq!(select(&c, &o), vec![0, 2]);
    }
}
