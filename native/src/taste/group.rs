//! Listen together: choosing for a room, fairly.
//!
//! The device that supplies the party's AutoPlay learns, for this party only,
//! what each member likes from what the party already shows everyone:
//! reactions, who skipped, who started a song. Nobody's own history is sent
//! anywhere; this device's own listener is scored by its own Taste. All of it
//! lives in memory and is gone when the party ends.
//!
//! Picking follows Stratigi, Nummenmaa, Pitoura & Stefanidis, "Fair Sequential
//! Group Recommendations" (SAC 2020):
//! - each member u rates a candidate d as p_u(d) in 0..1;
//! - the group score is (1 − α)·mean_u p_u(d) + α·min_u p_u(d);
//! - after each round, member u's satisfaction is Σ_{d ∈ picks} p_u(d) over
//!   Σ of u's own best k, and α for the next round is max − min of those, so
//!   the more the last round favoured some members, the more the next one
//!   protects whoever it left out.

use std::collections::HashMap;

/// What the party saw a member do about a song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    /// A reaction, by its id in `PARTY_REACTIONS`.
    Reacted(Reaction),
    /// Moved the party on from this song before it counted.
    Skipped,
    /// Chose this song for the party.
    Started,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reaction {
    Heart,
    Fire,
    Laugh,
    Wow,
    Sad,
    Clap,
    Party,
    Dance,
}

impl Reaction {
    /// The ids the party server passes (`server/protocol/reactions.json`).
    pub fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "heart" => Self::Heart,
            "fire" => Self::Fire,
            "laugh" => Self::Laugh,
            "wow" => Self::Wow,
            "sad" => Self::Sad,
            "clap" => Self::Clap,
            "party" => Self::Party,
            "dance" => Self::Dance,
            _ => return None,
        })
    }

    /// How much a reaction says the member likes the song. A laugh or a sad
    /// face is about the moment as much as the music, so it counts little.
    fn weight(self) -> f64 {
        match self {
            Self::Heart | Self::Fire | Self::Dance | Self::Party => 1.0,
            Self::Clap | Self::Wow => 0.7,
            Self::Laugh => 0.2,
            Self::Sad => 0.0,
        }
    }
}

impl Signal {
    /// (liked, disliked) evidence.
    fn evidence(self) -> (f64, f64) {
        match self {
            Self::Reacted(r) => (r.weight(), 0.0),
            Self::Skipped => (0.0, 1.0),
            Self::Started => (1.5, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Evidence {
    liked: f64,
    disliked: f64,
}

impl Evidence {
    /// Shrunk mean in −1..1; nothing known is 0.
    fn lean(self) -> f64 {
        2.0 * ((self.liked + 1.0) / (self.liked + self.disliked + 2.0) - 0.5)
    }
}

/// Average and least misery stay to be measured against (tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum Aggregation {
    /// Everyone counts the same; a lone different taste is outvoted every time.
    Average,
    /// The least happy member decides; safe, but nobody gets their favourites.
    LeastMisery,
    /// Average, tilted towards whoever the last round left out.
    Fair,
}

/// A member of the room, as the picker sees them.
pub struct Member<'a> {
    pub id: &'a str,
    /// For this device's own listener: their Taste score for each candidate
    /// (−1..1). Other members are known only by what the party saw.
    pub own: Option<&'a [f64]>,
}

/// A song the room might hear next.
pub struct Candidate<'a> {
    pub key: &'a str,
    pub artist_key: &'a str,
    /// How well it fits where the party is (its rank in the radio): 0..1.
    pub fit: f64,
}

pub struct Picked {
    pub index: usize,
    /// The member it most pleases beyond the rest, if clearly one.
    pub for_member: Option<String>,
}

#[derive(Default)]
struct MemberMemory {
    artists: HashMap<String, Evidence>,
    songs: HashMap<String, Evidence>,
    /// The last song they started or loved, newest last.
    loved: Option<String>,
    /// Satisfaction after each round.
    satisfaction: Vec<f64>,
}

/// Per room, in memory.
pub struct Party {
    pub aggregation: Aggregation,
    members: HashMap<String, MemberMemory>,
    alpha: f64,
}

impl Default for Party {
    fn default() -> Self {
        Self {
            aggregation: Aggregation::Fair,
            members: HashMap::new(),
            alpha: 0.0,
        }
    }
}

/// How alike two artists are, 0..1 (Taste's artist graph).
pub type Related<'a> = &'a dyn Fn(&str, &str) -> f64;

/// How strongly a gap in satisfaction tilts the next round.
const ALPHA_GAIN: f64 = 4.0;

/// How much where the party is counts against who is in it.
const FIT: f64 = 0.4;
/// Songs per artist in one round.
const PER_ARTIST: usize = 2;
/// How far above the room's mean a song must please someone to be "for" them.
const FOR_MEMBER: f64 = 0.15;

impl Party {
    pub fn signal(&mut self, member: &str, song_key: &str, artist_key: &str, signal: Signal) {
        let m = self.members.entry(member.to_owned()).or_default();
        let (liked, disliked) = signal.evidence();
        for e in [
            m.artists.entry(artist_key.to_owned()).or_default(),
            m.songs.entry(song_key.to_owned()).or_default(),
        ] {
            e.liked += liked;
            e.disliked += disliked;
        }
        if liked >= 1.0 {
            m.loved = Some(song_key.to_owned());
        }
    }

    /// How member `m` might rate a candidate, −1..1, from what the party saw.
    /// What they showed about related artists counts too, at half weight, so a
    /// heart for one artist reaches the artists Taste's graph puts beside it.
    fn lean(&self, member: &str, c: &Candidate, related: Related) -> f64 {
        let Some(m) = self.members.get(member) else {
            return 0.0;
        };
        let mut artist = m.artists.get(c.artist_key).copied().unwrap_or_default();
        for (other, e) in &m.artists {
            if other != c.artist_key {
                let w = 0.5 * related(c.artist_key, other).clamp(0.0, 1.0);
                artist.liked += w * e.liked;
                artist.disliked += w * e.disliked;
            }
        }
        let song = m.songs.get(c.key).copied().unwrap_or_default();
        0.6 * artist.lean() + 0.4 * song.lean()
    }

    /// p_u(d) in 0..1: where the party is, and how u leans.
    fn rating(&self, member: &Member, i: usize, c: &Candidate, related: Related) -> f64 {
        let lean = member
            .own
            .and_then(|own| own.get(i).copied())
            .unwrap_or_else(|| self.lean(member.id, c, related));
        (FIT * c.fit + (1.0 - FIT) * (lean.clamp(-1.0, 1.0) + 1.0) / 2.0).clamp(0.0, 1.0)
    }

    /// The tilt the next round gets: 0 = plain average, 1 = least misery.
    pub fn alpha(&self) -> f64 {
        match self.aggregation {
            Aggregation::Average => 0.0,
            Aggregation::LeastMisery => 1.0,
            Aggregation::Fair => self.alpha,
        }
    }

    /// One round: `k` songs for the room, best first.
    pub fn pick(
        &mut self,
        members: &[Member],
        candidates: &[Candidate],
        k: usize,
        related: Related,
    ) -> Vec<Picked> {
        if members.is_empty() || candidates.is_empty() || k == 0 {
            return vec![];
        }
        let ratings: Vec<Vec<f64>> = members
            .iter()
            .map(|m| {
                candidates
                    .iter()
                    .enumerate()
                    .map(|(i, c)| self.rating(m, i, c, related))
                    .collect()
            })
            .collect();
        let alpha = self.alpha();
        let group: Vec<f64> = (0..candidates.len())
            .map(|d| {
                let mean = ratings.iter().map(|r| r[d]).sum::<f64>() / members.len() as f64;
                let least = ratings.iter().map(|r| r[d]).fold(f64::INFINITY, f64::min);
                (1.0 - alpha) * mean + alpha * least
            })
            .collect();
        let mut order: Vec<usize> = (0..candidates.len()).collect();
        order.sort_by(|a, b| group[*b].total_cmp(&group[*a]).then(a.cmp(b)));
        let mut per_artist: HashMap<&str, usize> = HashMap::new();
        let picks: Vec<usize> = order
            .into_iter()
            .filter(|d| {
                let n = per_artist.entry(candidates[*d].artist_key).or_default();
                *n += 1;
                *n <= PER_ARTIST
            })
            .take(k)
            .collect();

        // Satisfaction (Stratigi et al., eq. 1): what each got against the best
        // this pool held for them, by their own preference alone.
        for (m, i) in members.iter().zip(0..) {
            let pref: Vec<f64> = (0..candidates.len())
                .map(|d| (ratings[i][d] - FIT * candidates[d].fit) / (1.0 - FIT))
                .collect();
            let got: f64 = picks.iter().map(|d| pref[*d]).sum();
            let mut own_best = pref.clone();
            own_best.sort_by(|a, b| b.total_cmp(a));
            let best: f64 = own_best.iter().take(picks.len()).sum();
            let sat = if best > 0.0 {
                (got / best).clamp(0.0, 1.0)
            } else {
                1.0
            };
            self.members
                .entry(m.id.to_owned())
                .or_default()
                .satisfaction
                .push(sat);
        }
        // The next round's tilt: how far apart the members' satisfaction over
        // the whole party is (their eq. 7, used as their α), times four, since
        // what a party shows of each member's taste is faint. In the simulated
        // room below, 4 closes most of the gap average leaves while the room
        // as a whole stays happier than under least misery.
        let overall: Vec<f64> = members.iter().filter_map(|m| self.overall(m.id)).collect();
        let hi = overall.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let lo = overall.iter().copied().fold(f64::INFINITY, f64::min);
        self.alpha = (ALPHA_GAIN * (hi - lo)).clamp(0.0, 1.0);

        picks
            .into_iter()
            .map(|d| {
                let mean = ratings.iter().map(|r| r[d]).sum::<f64>() / members.len() as f64;
                let (who, top) = members
                    .iter()
                    .zip(&ratings)
                    .map(|(m, r)| (m.id, r[d]))
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .expect("members not empty");
                let for_member =
                    (members.len() > 1 && top - mean > FOR_MEMBER).then(|| who.to_owned());
                Picked {
                    index: d,
                    for_member,
                }
            })
            .collect()
    }

    /// Whose taste the next radio grows from: the member the room has served
    /// least so far, by a song they loved. None when nobody has loved one yet.
    pub fn seed(&self, present: &[&str]) -> Option<String> {
        present
            .iter()
            .filter_map(|id| self.members.get(*id).map(|m| (id, m)))
            .filter(|(_, m)| m.loved.is_some())
            .min_by(|a, b| {
                let mean = |m: &MemberMemory| {
                    if m.satisfaction.is_empty() {
                        0.0
                    } else {
                        m.satisfaction.iter().sum::<f64>() / m.satisfaction.len() as f64
                    }
                };
                mean(a.1).total_cmp(&mean(b.1)).then(a.0.cmp(b.0))
            })
            .and_then(|(_, m)| m.loved.clone())
    }

    fn overall(&self, member: &str) -> Option<f64> {
        let s = &self.members.get(member)?.satisfaction;
        (!s.is_empty()).then(|| s.iter().sum::<f64>() / s.len() as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taste::rng::Rng;

    const GENRES: usize = 3;
    const ARTISTS: usize = 6;
    const SONGS: usize = 10;
    /// Three friends: two share a taste, the third loves what they don't.
    const TASTE: [[f64; GENRES]; 3] = [[0.9, 0.55, 0.1], [0.55, 0.9, 0.1], [0.15, 0.15, 0.95]];

    struct Room {
        keys: Vec<String>,
        artists: Vec<String>,
    }

    fn room() -> Room {
        let n = GENRES * ARTISTS * SONGS;
        Room {
            keys: (0..n).map(|i| format!("s{i}")).collect(),
            artists: (0..n).map(|i| format!("a{}", i / SONGS)).collect(),
        }
    }

    fn genre(song: usize) -> usize {
        song / (ARTISTS * SONGS)
    }

    /// Stands in for Taste's artist graph: artists of one genre are related.
    fn same_genre(a: &str, b: &str) -> f64 {
        let g = |k: &str| k[1..].parse::<usize>().unwrap() / ARTISTS;
        if g(a) == g(b) { 1.0 } else { 0.0 }
    }

    const UNRELATED: Related = &|_, _| 0.0;

    struct Outcome {
        /// Mean over members of their true satisfaction over all rounds.
        mean: f64,
        /// Most satisfied minus least satisfied.
        gap: f64,
    }

    /// 20 rounds of 5 songs. Members say what they think only through
    /// reactions and skips, as in a real party.
    fn play(aggregation: Aggregation, seed: u64) -> Outcome {
        let room = room();
        let ids = ["ana", "ben", "cai"];
        let mut party = Party {
            aggregation,
            ..Party::default()
        };
        let mut r = Rng::new(seed);
        let mut sat = [0.0; 3];
        let rounds = 20;
        for _ in 0..rounds {
            // A pool like a radio: 30 songs from across the genres.
            let mut pool: Vec<usize> = (0..room.keys.len()).collect();
            r.shuffle(&mut pool);
            pool.truncate(30);
            let cands: Vec<Candidate> = pool
                .iter()
                .map(|s| Candidate {
                    key: &room.keys[*s],
                    artist_key: &room.artists[*s],
                    fit: r.uniform(),
                })
                .collect();
            let members: Vec<Member> = ids.iter().map(|id| Member { id, own: None }).collect();
            let picks = party.pick(&members, &cands, 5, &same_genre);
            for (u, taste) in TASTE.iter().enumerate() {
                let got: f64 = picks.iter().map(|p| taste[genre(pool[p.index])]).sum();
                let mut best: Vec<f64> = pool.iter().map(|s| taste[genre(*s)]).collect();
                best.sort_by(|a, b| b.total_cmp(a));
                sat[u] += got / best.iter().take(5).sum::<f64>();
            }
            // The room listens; each member reacts or skips by their own taste.
            for p in &picks {
                let s = pool[p.index];
                let mut skipped = false;
                for (u, id) in ids.iter().enumerate() {
                    let like = TASTE[u][genre(s)];
                    if r.uniform() < like * 0.6 {
                        party.signal(
                            id,
                            &room.keys[s],
                            &room.artists[s],
                            Signal::Reacted(Reaction::Heart),
                        );
                    } else if !skipped && like < 0.3 && r.uniform() < 0.5 {
                        party.signal(id, &room.keys[s], &room.artists[s], Signal::Skipped);
                        skipped = true;
                    }
                }
            }
        }
        let sat: Vec<f64> = sat.iter().map(|s| s / f64::from(rounds)).collect();
        Outcome {
            mean: sat.iter().sum::<f64>() / 3.0,
            gap: sat.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                - sat.iter().copied().fold(f64::INFINITY, f64::min),
        }
    }

    fn averaged(aggregation: Aggregation) -> Outcome {
        let runs: Vec<Outcome> = (0..10).map(|s| play(aggregation, s)).collect();
        Outcome {
            mean: runs.iter().map(|o| o.mean).sum::<f64>() / runs.len() as f64,
            gap: runs.iter().map(|o| o.gap).sum::<f64>() / runs.len() as f64,
        }
    }

    #[test]
    fn fair_picking_keeps_the_odd_one_out_in_the_room() {
        let avg = averaged(Aggregation::Average);
        let least = averaged(Aggregation::LeastMisery);
        let fair = averaged(Aggregation::Fair);
        println!("average      mean {:.3} gap {:.3}", avg.mean, avg.gap);
        println!("least misery mean {:.3} gap {:.3}", least.mean, least.gap);
        println!("fair         mean {:.3} gap {:.3}", fair.mean, fair.gap);
        assert!(
            fair.gap < avg.gap * 0.8,
            "fair should close the gap: {:.3} vs {:.3}",
            fair.gap,
            avg.gap
        );
        assert!(
            fair.mean >= least.mean - 0.01,
            "fair should not cost the room: {:.3} vs {:.3}",
            fair.mean,
            least.mean
        );
    }

    #[test]
    fn signals_lean_and_the_seed_goes_to_who_was_left_out() {
        let mut p = Party::default();
        p.signal("ana", "s1", "a1", Signal::Started);
        p.signal("ben", "s1", "a1", Signal::Skipped);
        p.signal("ben", "s2", "a2", Signal::Reacted(Reaction::Fire));
        let c = Candidate {
            key: "s9",
            artist_key: "a1",
            fit: 0.5,
        };
        assert!(p.lean("ana", &c, UNRELATED) > 0.0);
        assert!(p.lean("ben", &c, UNRELATED) < 0.0);
        assert_eq!(p.lean("nobody", &c, UNRELATED), 0.0);
        // A related artist borrows half of what ben showed about a2.
        let near = Candidate {
            key: "s8",
            artist_key: "a3",
            fit: 0.5,
        };
        let a2_a3: Related = &|a, b| if (a, b) == ("a3", "a2") { 1.0 } else { 0.0 };
        assert!(p.lean("ben", &near, a2_a3) > 0.0);
        assert_eq!(p.lean("ben", &near, UNRELATED), 0.0);
        // One round that suits ben better: ana is left out, so her song seeds next.
        let cands = [
            Candidate {
                key: "x",
                artist_key: "a1",
                fit: 0.5,
            },
            Candidate {
                key: "y",
                artist_key: "a2",
                fit: 0.5,
            },
        ];
        let members = [
            Member {
                id: "ana",
                own: None,
            },
            Member {
                id: "ben",
                own: None,
            },
        ];
        let picks = p.pick(&members, &cands, 1, UNRELATED);
        assert_eq!(picks[0].index, 1);
        assert_eq!(p.seed(&["ana", "ben"]), Some("s1".into()));
        assert!(p.alpha() > 0.0, "the next round leans towards ana");
    }

    #[test]
    fn own_scores_come_from_this_devices_taste() {
        let mut p = Party::default();
        let cands = [
            Candidate {
                key: "x",
                artist_key: "a",
                fit: 0.5,
            },
            Candidate {
                key: "y",
                artist_key: "b",
                fit: 0.5,
            },
        ];
        let own = [-1.0, 1.0];
        let picks = p.pick(
            &[Member {
                id: "me",
                own: Some(&own),
            }],
            &cands,
            1,
            UNRELATED,
        );
        assert_eq!(picks[0].index, 1);
        assert_eq!(picks[0].for_member, None, "alone, nothing is 'for' anyone");
    }

    #[test]
    fn reactions_parse_from_the_protocol_ids() {
        for id in [
            "heart", "fire", "laugh", "wow", "sad", "clap", "party", "dance",
        ] {
            assert!(Reaction::parse(id).is_some(), "{id}");
        }
        assert_eq!(Reaction::parse("<script>"), None);
    }
}
