//! Weighted graphs of "goes together": songs heard in one sitting, songs and
//! artists that share a YouTube radio, and what the listener plays next.

use std::collections::HashMap;

/// An undirected weighted graph with degrees, for cosine similarity.
#[derive(Default, Clone)]
pub struct Graph {
    adj: HashMap<u32, HashMap<u32, f64>>,
    degree: HashMap<u32, f64>,
}

impl Graph {
    pub fn add(&mut self, a: u32, b: u32, w: f64) {
        if a == b || w <= 0.0 {
            return;
        }
        *self.adj.entry(a).or_default().entry(b).or_default() += w;
        *self.adj.entry(b).or_default().entry(a).or_default() += w;
        *self.degree.entry(a).or_default() += w;
        *self.degree.entry(b).or_default() += w;
    }

    pub fn weight(&self, a: u32, b: u32) -> f64 {
        self.adj
            .get(&a)
            .and_then(|n| n.get(&b))
            .copied()
            .unwrap_or(0.0)
    }

    /// e(a, b) / √(deg a · deg b), so a node linked to everything isn't
    /// similar to everything.
    pub fn cosine(&self, a: u32, b: u32) -> f64 {
        let w = self.weight(a, b);
        if w == 0.0 {
            return 0.0;
        }
        w / (self.degree[&a] * self.degree[&b]).sqrt()
    }

    pub fn neighbours(&self, a: u32) -> impl Iterator<Item = (u32, f64)> + '_ {
        self.adj
            .get(&a)
            .into_iter()
            .flatten()
            .map(|(b, w)| (*b, *w))
    }

    pub fn nodes(&self) -> impl Iterator<Item = u32> + '_ {
        self.adj.keys().copied()
    }
}

/// First-order transitions a → b, smoothed: P(b | a) = (n(a,b) + α) / (n(a) + α·k),
/// where k is the number of songs a has led to.
#[derive(Default, Clone)]
pub struct Markov {
    out: HashMap<u32, HashMap<u32, f64>>,
}

const MARKOV_ALPHA: f64 = 0.5;

impl Markov {
    pub fn add(&mut self, from: u32, to: u32) {
        if from != to {
            *self.out.entry(from).or_default().entry(to).or_default() += 1.0;
        }
    }

    pub fn p(&self, from: u32, to: u32) -> f64 {
        let Some(row) = self.out.get(&from) else {
            return 0.0;
        };
        let total: f64 = row.values().sum();
        let n = row.get(&to).copied().unwrap_or(0.0);
        if n == 0.0 {
            return 0.0;
        }
        (n + MARKOV_ALPHA) / (total + MARKOV_ALPHA * row.len() as f64)
    }

    pub fn next(&self, from: u32) -> impl Iterator<Item = (u32, f64)> + '_ {
        self.out
            .get(&from)
            .into_iter()
            .flatten()
            .map(|(b, w)| (*b, *w))
    }
}

/// Neighbours each artist listens to when choosing its community. Only the
/// closest few: the many faint links a radio makes across genres would
/// otherwise melt every community into one.
const COMMUNITY_NEIGHBOURS: usize = 5;

/// Label propagation: each artist takes the label its closest neighbours
/// weigh most, in a seeded order, until nothing changes. Finds the
/// listener's "genres" without any genre tags. Returns artist → community
/// (the smallest artist id in it, so labels are stable while the graph is).
pub fn communities(graph: &Graph, keep: &dyn Fn(u32) -> bool, seed: u64) -> HashMap<u32, u32> {
    let mut nodes: Vec<u32> = graph.nodes().filter(|n| keep(*n)).collect();
    nodes.sort_unstable();
    let closest: HashMap<u32, Vec<(u32, f64)>> = nodes
        .iter()
        .map(|n| {
            let mut near: Vec<(u32, f64)> = graph
                .neighbours(*n)
                .filter(|(m, _)| keep(*m))
                .map(|(m, _)| (m, graph.cosine(*n, m)))
                .collect();
            near.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            near.truncate(COMMUNITY_NEIGHBOURS);
            (*n, near)
        })
        .collect();
    let mut label: HashMap<u32, u32> = nodes.iter().map(|n| (*n, *n)).collect();
    let mut rng = super::rng::Rng::new(seed);
    for _ in 0..30 {
        rng.shuffle(&mut nodes);
        let mut changed = false;
        for &n in &nodes {
            let mut weight: HashMap<u32, f64> = HashMap::new();
            for (m, w) in &closest[&n] {
                *weight.entry(label[m]).or_default() += w;
            }
            let Some(best) = weight
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .map(|(l, _)| l)
            else {
                continue;
            };
            if label[&n] != best {
                label.insert(n, best);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Name each community by its smallest member.
    let mut first: HashMap<u32, u32> = HashMap::new();
    for (n, l) in &label {
        let e = first.entry(*l).or_insert(*n);
        *e = (*e).min(*n);
    }
    label.into_iter().map(|(n, l)| (n, first[&l])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_is_symmetric_and_discounts_hubs() {
        let mut g = Graph::default();
        g.add(1, 2, 1.0);
        g.add(1, 3, 1.0);
        for i in 10..30 {
            g.add(3, i, 1.0);
        }
        assert_eq!(g.cosine(1, 2), g.cosine(2, 1));
        assert!(g.cosine(1, 2) > g.cosine(1, 3), "3 is a hub");
        assert_eq!(g.cosine(2, 3), 0.0);
        g.add(4, 4, 1.0);
        assert_eq!(g.weight(4, 4), 0.0, "no self loops");
    }

    #[test]
    fn markov_rows_sum_to_at_most_one() {
        let mut m = Markov::default();
        for (a, b) in [(1, 2), (1, 2), (1, 3), (2, 3)] {
            m.add(a, b);
        }
        let row: f64 = m.next(1).map(|(b, _)| m.p(1, b)).sum();
        assert!((row - 1.0).abs() < 1e-9);
        assert!(m.p(1, 2) > m.p(1, 3));
        assert_eq!(m.p(1, 9), 0.0);
        assert_eq!(m.p(9, 1), 0.0);
    }

    #[test]
    fn two_cliques_make_two_communities() {
        let mut g = Graph::default();
        for a in 0..5 {
            for b in (a + 1)..5 {
                g.add(a, b, 1.0);
                g.add(a + 10, b + 10, 1.0);
            }
        }
        g.add(0, 10, 0.05);
        let c = communities(&g, &|_| true, 1);
        assert!((0..5).all(|n| c[&n] == c[&0]));
        assert!((10..15).all(|n| c[&n] == c[&10]));
        assert_ne!(c[&0], c[&10]);
        assert_eq!(c[&0], 0);
        assert_eq!(c[&10], 10);
    }
}
