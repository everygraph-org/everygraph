// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The colours of the children of the root (§ 3.2): a hue for each, so that no two that touch
//! have one. It is the choice of `design/system/pages/assets/region-family.js`, in whole numbers,
//! so that every program gives a map the same colours.

use std::cmp::Reverse;

use super::RegionKind;
use super::geometry::Disc;

/// The hues, 0 to 8, and the colour after them, of what has none.
const HUES: usize = 9;
pub(crate) const NEUTRAL: u8 = 9;
/// The children of the root that have a hue, the largest first.
pub(crate) const COLOURED: usize = 256;
/// How far apart two colours are for the reader and the theme that part them worst, in
/// ten-thousandths of the least that is taken for apart ([`ENOUGH`]).
#[rustfmt::skip]
const MARGINS: [[u32; HUES + 1]; HUES + 1] = [
    [    0, 19069,  9667, 10636, 10232,  9453, 14006,  9069, 12429,  7740],
    [19069,     0, 16391, 11666, 17510, 16273,  9220, 10225,  7688, 10061],
    [ 9667, 16391,     0, 23148, 12176, 11155, 10184, 11006, 20128, 10034],
    [10636, 11666, 23148,     0, 18655,  9987, 10146,  9396, 10012, 13782],
    [10232, 17510, 12176, 18655,     0,  9571, 18356,  9448, 11203,  9649],
    [ 9453, 16273, 11155,  9987,  9571,     0, 12822, 11385,  9867, 10454],
    [14006,  9220, 10184, 10146, 18356, 12822,     0,  8174,  9821,  9685],
    [ 9069, 10225, 11006,  9396,  9448, 11385,  8174,     0,  9116, 10732],
    [12429,  7688, 20128, 10012, 11203,  9867,  9821,  9116,     0,  9140],
    [ 7740, 10061, 10034, 13782,  9649, 10454,  9685, 10732,  9140,     0],
];
const ENOUGH: u32 = 10_000;
/// The orders that are tried, and the rounds of moves after each.
const RUNS: u32 = 16;
const ROUNDS: usize = 20;

/// A child of the root.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Top {
    pub(crate) disc: Disc,
    pub(crate) nodes: u64,
    /// Whether it stands for what is left over, which has no hue.
    pub(crate) neutral: bool,
}

/// Whether two discs are side by side: what is between their edges is less than the smaller
/// radius, so that no third one of half its size has room there.
fn touch(a: Disc, b: Disc) -> bool {
    let of = |(x, y, r): Disc| [x, y, r].map(f64::from);
    let ([ax, ay, ar], [bx, by, br]) = (of(a), of(b));
    let (dx, dy) = (ax - bx, ay - by);
    let near = ar + br + ar.min(br);
    dx * dx + dy * dy < near * near
}

/// The colours of `tops`, the first children of the root, at most [`COLOURED`].
pub(crate) fn hues(tops: &[Top]) -> Vec<u8> {
    let near: Vec<Vec<usize>> = (tops.iter().enumerate())
        .map(|(i, a)| {
            let others = tops.iter().enumerate().filter(|&(j, _)| j != i);
            others
                .filter(|(_, b)| touch(a.disc, b.disc))
                .map(|(j, _)| j)
                .collect()
        })
        .collect();
    let mut best: Option<Colouring<'_>> = None;
    for run in 0..RUNS {
        let mut seed = (run + 1).wrapping_mul(0x9E37_79B9);
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u64::from(seed)
        };
        let order = tops.iter().map(|t| if run == 0 { t.nodes } else { next() });
        let mut made = Colouring::new(tops, &near, &order.collect::<Vec<_>>());
        made.improve();
        if best.as_ref().is_none_or(|b| made.score() > b.score()) {
            best = Some(made);
        }
    }
    best.map_or_else(Vec::new, |b| {
        let colour = |slot| u8::try_from(slot).unwrap_or(NEUTRAL);
        b.slots.into_iter().map(colour).collect()
    })
}

/// The colour of region `id` of kind `kind` in `parent`, whose own is `above`, where the first
/// children of the root have the colours `hues`: none for what is left over and what is in it,
/// nor for a child after those.
pub(crate) fn colour(id: usize, kind: RegionKind, parent: u32, above: u8, hues: &[u8]) -> u8 {
    if id == 0 || kind.is_left_over() {
        NEUTRAL
    } else if parent == 0 {
        hues.get(id - 1).copied().unwrap_or(NEUTRAL)
    } else {
        above
    }
}

/// A hue for each child of the root, or none yet.
struct Colouring<'a> {
    /// Those that touch each.
    near: &'a [Vec<usize>],
    /// Its hue, [`HUES`] of what has none, or [`Self::OPEN`].
    slots: Vec<usize>,
    /// Those that take a hue.
    live: Vec<usize>,
    /// How many have each hue.
    used: [usize; HUES],
    /// How many touching pairs have each two colours, the smaller one first; of those of which
    /// one takes a hue.
    pairs: [[u32; HUES + 1]; HUES + 1],
}

/// How good a colouring is, the most important first: the closest touching pair, as far as it is
/// below [`ENOUGH`]; the hues in use; the closest two of these; and the touching pairs of one hue,
/// then of each margin from the least up, of which fewer are better.
type Score = (u32, usize, u32, Reverse<u32>, [Reverse<u32>; PAIRS]);

/// The colours that a touching pair may have, but for one twice: a hue and another colour.
const PAIRS: usize = HUES * (HUES + 1) / 2;
/// These, by their margins from the least up.
const BY_MARGIN: [(usize, usize); PAIRS] = {
    let mut sorted = [(0, 0); PAIRS];
    let (mut len, mut b) = (0, 1);
    while b <= HUES {
        let mut a = 0;
        while a < b {
            let mut at = len;
            while at > 0 && MARGINS[sorted[at - 1].0][sorted[at - 1].1] > MARGINS[a][b] {
                sorted[at] = sorted[at - 1];
                at -= 1;
            }
            sorted[at] = (a, b);
            len += 1;
            a += 1;
        }
        b += 1;
    }
    sorted
};

impl<'a> Colouring<'a> {
    /// In the place of a hue that is not chosen.
    const OPEN: usize = usize::MAX;

    /// The one next to be coloured is that with the most colours around it, then the one first in
    /// `order`, the most first. It takes the hue furthest from those around it, then the one
    /// least in use.
    fn new(tops: &[Top], near: &'a [Vec<usize>], order: &[u64]) -> Self {
        let slot = |t: &Top| if t.neutral { HUES } else { Self::OPEN };
        let mut made = Self {
            near,
            slots: tops.iter().map(slot).collect(),
            live: (0..tops.len()).filter(|&i| !tops[i].neutral).collect(),
            used: [0; HUES],
            pairs: [[0; HUES + 1]; HUES + 1],
        };
        for _ in 0..made.live.len() {
            let open = made.live.iter().filter(|&&i| made.slots[i] == Self::OPEN);
            let key = |&&i: &&usize| {
                let around = made.around(i).iter().filter(|&&n| n > 0).count();
                (around, order[i], Reverse(i))
            };
            let Some(&i) = open.max_by_key(key) else {
                break;
            };
            let around = made.around(i);
            let free = |hue: &usize| around[*hue] == 0;
            let margin = |hue: usize| {
                let taken = (0..=HUES).filter(|&c| around[c] > 0);
                taken.map(|c| MARGINS[hue][c]).fold(ENOUGH, u32::min)
            };
            let least = |hue: &usize| (Reverse(margin(*hue)), made.used[*hue], *hue);
            let hue = (0..HUES).filter(free).min_by_key(least);
            let hue = hue.or_else(|| (0..HUES).min_by_key(|&hue| made.used[hue]));
            made.set(i, hue.unwrap_or(0));
        }
        made
    }

    /// How many of those that touch `i` have each colour.
    fn around(&self, i: usize) -> [u32; HUES + 1] {
        let mut around = [0; HUES + 1];
        let slots = self.near[i].iter().map(|&j| self.slots[j]);
        slots
            .filter(|&s| s != Self::OPEN)
            .for_each(|s| around[s] += 1);
        around
    }

    fn set(&mut self, i: usize, hue: usize) {
        let around = self.around(i);
        let before = self.slots[i];
        for (c, n) in around.into_iter().enumerate() {
            self.pairs[hue.min(c)][hue.max(c)] += n;
            if before != Self::OPEN {
                self.pairs[before.min(c)][before.max(c)] -= n;
            }
        }
        if before != Self::OPEN {
            self.used[before] -= 1;
        }
        self.used[hue] += 1;
        self.slots[i] = hue;
    }

    /// Moves one after the other to a hue with which the whole is better, until none is.
    fn improve(&mut self) {
        let mut best = self.score();
        for _ in 0..ROUNDS {
            let mut moved = false;
            for at in 0..self.live.len() {
                let i = self.live[at];
                for hue in 0..HUES {
                    let before = self.slots[i];
                    if hue == before {
                        continue;
                    }
                    self.set(i, hue);
                    let score = self.score();
                    if score > best {
                        (best, moved) = (score, true);
                    } else {
                        self.set(i, before);
                    }
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn score(&self) -> Score {
        let same: u32 = (0..HUES).map(|hue| self.pairs[hue][hue]).sum();
        let closest = BY_MARGIN.iter().find(|&&(a, b)| self.pairs[a][b] > 0);
        let closest = closest.map_or(ENOUGH, |&(a, b)| MARGINS[a][b].min(ENOUGH));
        let used = |&&(a, b): &&(usize, usize)| b < HUES && self.used[a] > 0 && self.used[b] > 0;
        let two = BY_MARGIN.iter().find(used);
        (
            if same > 0 { 0 } else { closest },
            self.used.iter().filter(|&&n| n > 0).count(),
            two.map_or(u32::MAX, |&(a, b)| MARGINS[a][b]),
            Reverse(same),
            BY_MARGIN.map(|(a, b)| Reverse(self.pairs[a][b])),
        )
    }
}

#[cfg(test)]
mod tests {
    use everygraph_oracle::rng::SplitMix64;
    use serde_json::Value;

    use super::*;

    type Row = (f32, f32, f32, u64, bool);
    fn of(tops: &[Row]) -> Vec<Top> {
        let top = |&(x, y, r, nodes, neutral): &Row| Top {
            disc: (x, y, r),
            nodes,
            neutral,
        };
        tops.iter().map(top).collect()
    }

    /// The pairs of `tops` that touch and have one hue.
    fn same(tops: &[Top], hues: &[u8]) -> usize {
        let pairs = (0..tops.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
        let alike = |&(i, j): &(usize, usize)| {
            hues[i] == hues[j] && hues[i] != NEUTRAL && touch(tops[i].disc, tops[j].disc)
        };
        pairs.filter(alike).count()
    }

    /// The largest regions of five real maps, with what `design/system/pages/assets/region-family.js`
    /// gives them: `viewer/tests/unit/hues.test.ts` makes the hues again from it, and the margins from
    /// the colours of `design/system/tokens.css`.
    #[test]
    fn the_hues_of_real_maps_are_those_of_the_reference() {
        let shared = include_str!("../../../../viewer/tests/shared/hues.json");
        let shared: Value = serde_json::from_str(shared).unwrap();
        let rows: Vec<Vec<u32>> = serde_json::from_value(shared["margins"].clone()).unwrap();
        let mut margins = [[0; HUES + 1]; HUES + 1];
        for (a, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), a);
            for (b, &margin) in row.iter().enumerate() {
                (margins[a][b], margins[b][a]) = (margin, margin);
            }
        }
        assert_eq!(MARGINS, margins);
        let maps = shared["maps"].as_array().unwrap();
        assert_eq!(maps.len(), 5);
        for map in maps {
            let tops: Vec<Row> = serde_json::from_value(map["tops"].clone()).unwrap();
            let expected: Vec<u8> = serde_json::from_value(map["hues"].clone()).unwrap();
            let tops = of(&tops);
            assert_eq!(hues(&tops), expected, "{}", map["name"]);
            assert_eq!(same(&tops, &expected), 0, "{}", map["name"]);
        }
    }

    /// At the radius of the smaller one two discs do not touch; a step nearer they do.
    #[test]
    fn two_discs_touch_when_less_than_the_smaller_radius_is_between_them() {
        let from = (0.125, 0.5, 0.125);
        for (x, near) in [(0.375_f32, false), (0.375_f32.next_down(), true)] {
            assert_eq!(touch(from, (x, 0.5, 0.0625)), near);
            assert_eq!(touch((x, 0.5, 0.0625), from), near);
        }
    }

    /// Discs that are packed as close as chance puts them, of one size up to three hundred to one.
    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Places and sizes in 0..1.
    fn no_two_regions_that_touch_have_one_hue() {
        let mut rng = SplitMix64::new(1124);
        let mut unit = move || (rng.next_u64() >> 11) as f64 / (1_u64 << 53) as f64;
        let mut touching = 0;
        for round in 0..60_usize {
            let least = [1.0, 0.3, 0.1, 0.03, 0.01, 0.003][round % 6];
            let mut tops: Vec<Top> = Vec::new();
            for _ in 0..20_000 {
                let room = |at: (f64, f64)| {
                    let gap = |t: &Top| {
                        let (x, y, r) = t.disc;
                        let (dx, dy) = (at.0 - f64::from(x), at.1 - f64::from(y));
                        (dx * dx + dy * dy).sqrt() - f64::from(r)
                    };
                    tops.iter().map(gap).fold(1.0, f64::min)
                };
                // Small ones are as common as large ones.
                let (at, most) = (
                    (unit(), unit()),
                    0.12 * least / (least + unit() * (1.0 - least)),
                );
                let r = room(at).min(most);
                if r < 0.06 * least {
                    continue;
                }
                tops.push(Top {
                    disc: (at.0 as f32, at.1 as f32, r as f32 * 0.999),
                    nodes: (r * r * 1e6) as u64 + 1,
                    neutral: tops.len() == 5,
                });
                if tops.len() == COLOURED {
                    break;
                }
            }
            let hues = hues(&tops);
            assert_eq!(same(&tops, &hues), 0, "round {round}: {} discs", tops.len());
            assert_eq!(hues[5], NEUTRAL);
            let near = |t: &Top| tops.iter().filter(|o| touch(o.disc, t.disc)).count() - 1;
            touching += tops.iter().map(near).sum::<usize>();
        }
        assert!(touching > 10_000, "{touching} touch");
    }
}
