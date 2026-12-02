//! Candidate generation: a random walk with restart over songs and artists,
//! after Pinterest's Pixie. Visit counts approximate personalised PageRank
//! from the seeds, so songs close to what the listener just enjoyed, by any
//! route (same sitting, same radio, same artist, played next), come first.

use std::collections::{HashMap, HashSet};

use super::rng::Rng;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Node {
    Song(u32),
    Artist(u32),
}

pub const STEPS: usize = 20_000;
pub const RESTART: f64 = 0.3;
const CHECK_EVERY: usize = 2_000;
const MIN_STEPS: usize = 6_000;
const TOP: usize = 50;

/// Song → visit share, the most visited at 1.0. `edges` lists where a node
/// leads and how strongly; a node that leads nowhere sends the walk home.
pub fn walk(
    seeds: &[(Node, f64)],
    edges: &dyn Fn(Node) -> Vec<(Node, f64)>,
    steps: usize,
    rng: &mut Rng,
) -> HashMap<u32, f64> {
    walk_counted(seeds, edges, steps, rng).0
}

/// [`walk`], and how many steps it took.
fn walk_counted(
    seeds: &[(Node, f64)],
    edges: &dyn Fn(Node) -> Vec<(Node, f64)>,
    steps: usize,
    rng: &mut Rng,
) -> (HashMap<u32, f64>, usize) {
    let seeds: Vec<(Node, f64)> = seeds.iter().filter(|(_, w)| *w > 0.0).copied().collect();
    if seeds.is_empty() {
        return (HashMap::new(), 0);
    }
    let seed_cum = cumulative(&seeds);
    let mut cache: HashMap<Node, Vec<(Node, f64)>> = HashMap::new();
    let mut visits: HashMap<u32, f64> = HashMap::new();
    let mut top_before: HashSet<u32> = HashSet::new();
    let mut at = pick(&seed_cum, rng);
    let mut taken = 0;
    for step in 1..=steps {
        taken = step;
        if rng.uniform() < RESTART {
            at = pick(&seed_cum, rng);
            continue;
        }
        let next = cache.entry(at).or_insert_with(|| {
            let mut out = edges(at);
            out.retain(|(_, w)| *w > 0.0 && w.is_finite());
            // Graphs are hash maps; a fixed order keeps a seeded walk the same every run.
            out.sort_by_key(|a| a.0);
            cumulative(&out)
        });
        if next.is_empty() {
            at = pick(&seed_cum, rng);
            continue;
        }
        at = pick(next, rng);
        if let Node::Song(s) = at {
            *visits.entry(s).or_default() += 1.0;
        }
        // Stop early once the leaders settle.
        if step >= MIN_STEPS && step % CHECK_EVERY == 0 {
            let top = top_songs(&visits, TOP);
            let same = top.intersection(&top_before).count();
            if !top.is_empty() && same * 100 >= top.len() * 96 {
                break;
            }
            top_before = top;
        }
    }
    let max = visits.values().copied().fold(0.0, f64::max);
    if max > 0.0 {
        for v in visits.values_mut() {
            *v /= max;
        }
    }
    (visits, taken)
}

fn top_songs(visits: &HashMap<u32, f64>, n: usize) -> HashSet<u32> {
    let mut all: Vec<(u32, f64)> = visits.iter().map(|(k, v)| (*k, *v)).collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    all.into_iter().take(n).map(|(k, _)| k).collect()
}

fn cumulative(items: &[(Node, f64)]) -> Vec<(Node, f64)> {
    let mut sum = 0.0;
    items
        .iter()
        .map(|(n, w)| {
            sum += w;
            (*n, sum)
        })
        .collect()
}

fn pick(cum: &[(Node, f64)], rng: &mut Rng) -> Node {
    let total = cum.last().map_or(0.0, |c| c.1);
    let target = rng.uniform() * total;
    let i = cum.partition_point(|(_, c)| *c < target).min(cum.len() - 1);
    cum[i].0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chain 0 – 1 – 2 – 3 – 4 of songs.
    fn chain(n: Node) -> Vec<(Node, f64)> {
        let Node::Song(s) = n else { return vec![] };
        let mut out = vec![];
        if s > 0 {
            out.push((Node::Song(s - 1), 1.0));
        }
        if s < 4 {
            out.push((Node::Song(s + 1), 1.0));
        }
        out
    }

    #[test]
    fn near_beats_far() {
        let v = walk(&[(Node::Song(0), 1.0)], &chain, STEPS, &mut Rng::new(1));
        assert!(v[&1] > v[&2]);
        assert!(v[&2] > v[&3]);
        assert!(v[&3] > v.get(&4).copied().unwrap_or(0.0));
    }

    #[test]
    fn same_seed_same_walk() {
        let a = walk(&[(Node::Song(2), 1.0)], &chain, 5_000, &mut Rng::new(4));
        let b = walk(&[(Node::Song(2), 1.0)], &chain, 5_000, &mut Rng::new(4));
        assert_eq!(a, b);
    }

    #[test]
    fn goes_through_artists_to_reach_their_songs() {
        // Song 0 by artist 0, who also made songs 7 and 8.
        let edges = |n: Node| match n {
            Node::Song(0) => vec![(Node::Artist(0), 1.0)],
            Node::Artist(0) => vec![
                (Node::Song(0), 1.0),
                (Node::Song(7), 1.0),
                (Node::Song(8), 1.0),
            ],
            Node::Song(_) => vec![(Node::Artist(0), 1.0)],
            _ => vec![],
        };
        let v = walk(&[(Node::Song(0), 1.0)], &edges, 5_000, &mut Rng::new(2));
        assert!(v.contains_key(&7) && v.contains_key(&8));
    }

    #[test]
    fn stops_early_when_settled() {
        let (v, steps) = walk_counted(&[(Node::Song(0), 1.0)], &chain, 1_000_000, &mut Rng::new(3));
        assert!(!v.is_empty());
        assert_eq!(
            steps,
            MIN_STEPS + CHECK_EVERY,
            "settled by the second check"
        );
    }

    #[test]
    fn no_seeds_no_walk() {
        assert!(walk(&[], &chain, 100, &mut Rng::new(1)).is_empty());
    }
}
