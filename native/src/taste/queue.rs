//! The queue's own algorithms: how a list is shuffled, what order Taste's
//! suggestions play in, and where suggestions go into a list.
//!
//! - **Balanced shuffle** (Martin Fiedler, 2007; Spotify's 2014 shuffle):
//!   each artist's songs are spread as evenly as possible along the list, with
//!   a little noise, so the same artist doesn't come back to back.
//! - **Fewer repeats** (Spotify, 2025): several balanced shuffles are drawn
//!   and the one that puts recently heard songs latest wins.
//! - **Flow**: the order of a refill that makes each song lead best into the
//!   next (played next, heard together, same radio, related artists), never
//!   the same artist twice in a row, the strongest songs early. Exact for
//!   up to 12 songs (dynamic programming over subsets), greedy beyond.
//! - **Smart shuffle** is the player's (`queueRules.smartOrder`).

#[cfg(test)]
use std::collections::HashMap;

use super::rng::Rng;

/// Fiedler's noise on each gap: ±10 %.
const GAP_NOISE: f64 = 0.10;

/// Which of `n` slots hold one of `k` songs, spread as evenly as possible
/// with ±10 % noise on each gap, then rotated by a random amount.
fn spread(n: usize, k: usize, rng: &mut Rng) -> Vec<bool> {
    if k == 0 {
        return vec![false; n];
    }
    if k >= n {
        return vec![true; n];
    }
    // Spread whichever is scarcer; the other fills the rest.
    if k * 2 > n {
        return spread(n, n - k, rng).into_iter().map(|b| !b).collect();
    }
    let mut out = Vec::with_capacity(n);
    let (mut left, mut todo) = (n, k);
    while todo > 0 {
        let r = left as f64 / todo as f64;
        let r = r * (1.0 + (rng.uniform() * 2.0 - 1.0) * GAP_NOISE);
        let r = (r.round() as usize).clamp(1, left - todo + 1);
        out.push(true);
        out.extend(std::iter::repeat_n(false, r - 1));
        left -= r;
        todo -= 1;
    }
    out.extend(std::iter::repeat_n(false, left));
    let turn = rng.below(n);
    out.rotate_left(turn);
    out
}

/// Fiedler's balanced shuffle over items grouped by `group` (the artist).
/// Returns indices into `groups`.
pub fn balanced_shuffle(groups: &[&str], rng: &mut Rng) -> Vec<usize> {
    let mut by_group: Vec<(&str, Vec<usize>)> = vec![];
    for (i, g) in groups.iter().enumerate() {
        match by_group.iter_mut().find(|(name, _)| name == g) {
            Some((_, items)) => items.push(i),
            None => by_group.push((g, vec![i])),
        }
    }
    let width = by_group
        .iter()
        .map(|(_, items)| items.len())
        .max()
        .unwrap_or(0);
    // Each group: its songs shuffled, then laid out across `width` columns.
    let mut columns: Vec<Vec<usize>> = vec![vec![]; width];
    for (_, items) in &mut by_group {
        rng.shuffle(items);
        let slots = spread(width, items.len(), rng);
        let mut next = items.iter();
        for (col, used) in slots.into_iter().enumerate() {
            if used && let Some(item) = next.next() {
                columns[col].push(*item);
            }
        }
    }
    // Merge column by column; never open a column with the artist that just played.
    let mut out: Vec<usize> = Vec::with_capacity(groups.len());
    for mut batch in columns {
        rng.shuffle(&mut batch);
        if batch.len() > 1
            && let Some(last) = out.last()
            && groups[batch[0]] == groups[*last]
        {
            let first = batch.remove(0);
            batch.push(first);
        }
        out.extend(batch);
    }
    out
}

/// How long ago each song was last heard, in days, where known.
pub type HeardAgo<'a> = &'a dyn Fn(usize) -> Option<f64>;

/// How much a shuffle front-loads songs heard lately: each song weighs
/// 2^(−days since heard / 2), times how early it sits. Lower is fresher.
pub fn staleness(order: &[usize], heard_ago: HeardAgo) -> f64 {
    let n = order.len().max(1) as f64;
    order
        .iter()
        .enumerate()
        .map(|(pos, item)| {
            let recent = heard_ago(*item).map_or(0.0, |days| (-days.max(0.0) / 2.0).exp2());
            recent * (1.0 - pos as f64 / n)
        })
        .sum()
}

/// Spotify's "Fewer repeats": draw `tries` balanced shuffles and keep the one
/// that puts recently heard songs furthest back.
pub fn fresh_shuffle(
    groups: &[&str],
    heard_ago: HeardAgo,
    tries: usize,
    rng: &mut Rng,
) -> Vec<usize> {
    (0..tries.max(1))
        .map(|_| balanced_shuffle(groups, rng))
        .map(|order| (staleness(&order, heard_ago), order))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, order)| order)
        .unwrap_or_default()
}

/// Exact search is 2^n · n²; past this many songs, greedy.
const EXACT_UP_TO: usize = 12;
/// How much a song's own strength counts against how well it follows the last.
const STRENGTH: f64 = 1.0;
/// Penalty for the same artist twice in a row.
const SAME_ARTIST: f64 = 2.0;

/// The order of `n` songs that flows best from `start` (the song playing):
/// maximises Σ flow(prev, next) + STRENGTH · strength(next) · (1 − position/n),
/// with the same artist back to back costing SAME_ARTIST.
/// `flow(None, j)` is how song j follows the song playing now.
pub fn flow_order(
    n: usize,
    strength: &dyn Fn(usize) -> f64,
    flow: &dyn Fn(Option<usize>, usize) -> f64,
    artist: &dyn Fn(Option<usize>) -> Option<u32>,
) -> Vec<usize> {
    if n == 0 {
        return vec![];
    }
    let gain = |prev: Option<usize>, next: usize, pos: usize| -> f64 {
        let same = artist(prev).is_some() && artist(prev) == artist(Some(next));
        flow(prev, next) + STRENGTH * strength(next) * (1.0 - pos as f64 / n as f64)
            - if same { SAME_ARTIST } else { 0.0 }
    };
    if n > EXACT_UP_TO {
        // Greedy: always the best next song.
        let mut left: Vec<usize> = (0..n).collect();
        let mut out = vec![];
        let mut prev = None;
        while !left.is_empty() {
            let pos = out.len();
            let (i, _) = left
                .iter()
                .enumerate()
                .map(|(i, j)| (i, gain(prev, *j, pos)))
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .expect("not empty");
            let j = left.remove(i);
            out.push(j);
            prev = Some(j);
        }
        return out;
    }
    // Held–Karp: best[mask][last] = best total for the songs in mask ending at last.
    let full = 1usize << n;
    let mut best = vec![f64::NEG_INFINITY; full * n];
    let mut from = vec![usize::MAX; full * n];
    for j in 0..n {
        best[(1 << j) * n + j] = gain(None, j, 0);
    }
    for mask in 1..full {
        let pos = mask.count_ones() as usize;
        for last in 0..n {
            let here = best[mask * n + last];
            if here == f64::NEG_INFINITY || mask & (1 << last) == 0 {
                continue;
            }
            for next in 0..n {
                if mask & (1 << next) != 0 {
                    continue;
                }
                let to = (mask | (1 << next)) * n + next;
                let total = here + gain(Some(last), next, pos);
                if total > best[to] {
                    best[to] = total;
                    from[to] = last;
                }
            }
        }
    }
    let all = full - 1;
    let mut last = (0..n)
        .max_by(|a, b| {
            best[all * n + a]
                .total_cmp(&best[all * n + b])
                .then(b.cmp(a))
        })
        .expect("n > 0");
    let mut mask = all;
    let mut out = vec![last];
    while mask.count_ones() > 1 {
        let prev = from[mask * n + last];
        mask &= !(1 << last);
        last = prev;
        out.push(last);
    }
    out.reverse();
    out
}

/// Spotify's Smart Shuffle: the list as it is, with one suggestion after
/// every `every` songs. Returns (from the list?, index) pairs. The player
/// does this itself (`queueRules.smartOrder`); kept here as the reference.
#[cfg(test)]
pub fn interleave(list: usize, suggestions: usize, every: usize) -> Vec<(bool, usize)> {
    let every = every.max(1);
    let mut out = Vec::with_capacity(list + suggestions);
    let mut s = 0;
    for i in 0..list {
        out.push((true, i));
        if (i + 1) % every == 0 && s < suggestions {
            out.push((false, s));
            s += 1;
        }
    }
    out
}

/// How often the same artist plays twice in a row in an order.
#[cfg(test)]
pub fn back_to_back(order: &[usize], groups: &[&str]) -> usize {
    order
        .windows(2)
        .filter(|w| groups[w[0]] == groups[w[1]])
        .count()
}

/// Songs per artist.
#[cfg(test)]
pub fn group_sizes<'a>(groups: &[&'a str]) -> HashMap<&'a str, usize> {
    let mut out = HashMap::new();
    for g in groups {
        *out.entry(*g).or_default() += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Vec<String> {
        // One artist with 10 songs, three with 4, five with 1.
        let mut g = vec!["big".to_string(); 10];
        for a in ["a", "b", "c"] {
            g.extend(std::iter::repeat_n(a.to_string(), 4));
        }
        g.extend((0..5).map(|i| format!("solo{i}")));
        g
    }

    fn is_permutation(order: &[usize], n: usize) -> bool {
        let mut seen = vec![false; n];
        order.len() == n
            && order
                .iter()
                .all(|i| *i < n && !std::mem::replace(&mut seen[*i], true))
    }

    #[test]
    fn spread_places_exactly_k_and_never_crowds() {
        let mut r = Rng::new(1);
        for (n, k) in [(10, 3), (10, 7), (12, 1), (5, 5), (7, 0), (20, 10)] {
            let s = spread(n, k, &mut r);
            assert_eq!(s.len(), n);
            assert_eq!(s.iter().filter(|b| **b).count(), k, "n {n} k {k}");
        }
    }

    #[test]
    fn balanced_shuffle_spreads_artists() {
        let owned = library();
        let groups: Vec<&str> = owned.iter().map(String::as_str).collect();
        let mut balanced = 0;
        let mut random = 0;
        for seed in 0..200 {
            let mut r = Rng::new(seed);
            let order = balanced_shuffle(&groups, &mut r);
            assert!(is_permutation(&order, groups.len()));
            balanced += back_to_back(&order, &groups);
            let mut plain: Vec<usize> = (0..groups.len()).collect();
            r.shuffle(&mut plain);
            random += back_to_back(&plain, &groups);
        }
        // With 10 of 27 songs by one artist some repeats can't be avoided,
        // but far fewer than a plain shuffle makes.
        assert!(
            balanced * 2 < random,
            "balanced {balanced} vs random {random}"
        );
    }

    #[test]
    fn the_big_artist_is_spread_through_the_whole_list() {
        let owned = library();
        let groups: Vec<&str> = owned.iter().map(String::as_str).collect();
        let order = balanced_shuffle(&groups, &mut Rng::new(3));
        let at: Vec<usize> = order
            .iter()
            .enumerate()
            .filter(|(_, i)| groups[**i] == "big")
            .map(|(p, _)| p)
            .collect();
        let largest_gap = at.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        assert!(at[0] < 6 && *at.last().unwrap() > 20, "{at:?}");
        assert!(largest_gap <= 6, "{at:?}");
    }

    #[test]
    fn fewer_repeats_moves_recent_songs_back() {
        let owned = library();
        let groups: Vec<&str> = owned.iter().map(String::as_str).collect();
        // Songs 0..5 were heard today.
        let heard = |i: usize| (i < 5).then_some(0.0);
        let mut plain = 0.0;
        let mut fresh = 0.0;
        for seed in 0..50 {
            plain += staleness(&balanced_shuffle(&groups, &mut Rng::new(seed)), &heard);
            let order = fresh_shuffle(&groups, &heard, 8, &mut Rng::new(seed));
            assert!(is_permutation(&order, groups.len()));
            fresh += staleness(&order, &heard);
        }
        assert!(fresh < plain * 0.8, "fresh {fresh} vs plain {plain}");
    }

    #[test]
    fn flow_follows_the_links_and_avoids_back_to_back() {
        // A chain 0 → 1 → 2 → 3 flows; 1 and 2 share an artist.
        let flow = |prev: Option<usize>, next: usize| match (prev, next) {
            (None, 0) | (Some(0), 1) | (Some(1), 3) | (Some(3), 2) => 1.0,
            (Some(1), 2) => 3.0,
            _ => 0.0,
        };
        let artist = |i: Option<usize>| i.map(|i| if i == 1 || i == 2 { 7 } else { i as u32 });
        let order = flow_order(4, &|_| 0.0, &flow, &artist);
        assert_eq!(
            order,
            vec![0, 1, 3, 2],
            "1 → 2 flows best but is the same artist twice"
        );
    }

    #[test]
    fn strong_songs_come_early_when_flow_is_flat() {
        let strength = |i: usize| [0.1, 0.9, 0.5, 0.3][i];
        let order = flow_order(4, &strength, &|_, _| 0.0, &|_| None);
        assert_eq!(order, vec![1, 2, 3, 0]);
    }

    #[test]
    fn greedy_beyond_the_exact_limit_is_still_a_permutation() {
        let n = 20;
        let order = flow_order(n, &|i| i as f64 / n as f64, &|_, _| 0.0, &|i| {
            i.map(|i| (i % 3) as u32)
        });
        assert!(is_permutation(&order, n));
        assert_eq!(order[0], n - 1);
    }

    #[test]
    fn smart_shuffle_adds_one_after_every_three() {
        let out = interleave(7, 5, 3);
        let shape: String = out
            .iter()
            .map(|(list, _)| if *list { 'L' } else { 'S' })
            .collect();
        assert_eq!(shape, "LLLSLLLSL");
        assert_eq!(group_sizes(&["a", "a", "b"])["a"], 2);
    }
}
