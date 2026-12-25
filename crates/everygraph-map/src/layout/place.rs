// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the children of one region go: [`place`] puts discs of given areas into the unit
//! disc, those with strong links near each other.
//!
//! 1. **Target distances.** Two linked children want to touch, and a weaker link leaves a
//!    longer gap; two others want the length of the shortest path of links between them.
//! 2. **Stress.** From a start by classical scaling (the two largest eigenvectors of the
//!    centred squared distances), each child in turn moves to where the stress
//!    `Σ (|p_i − p_j| − d_ij)² / d_ij²` of its own terms is lower: localized stress
//!    majorization (Gansner, Koren and North 2004), the solver of Graphviz's `neato`.
//! 3. **Packing.** Overlaps are pushed apart, the discs are drawn together a little, a few
//!    times, and all is scaled into the disc. Drawing them together further fills the map
//!    more and loses which are near (ADR 0017).
//!
//! The radii are never changed one by one: all are scaled by one factor, so the areas of
//! siblings are as their nodes. Nothing here is random, and the result
//! depends on the arguments alone: not on the region's number, the rest of the tree or
//! the thread.

use everygraph_core::math::{cos, ln, sin, sum};

/// Between two discs, and between a disc and its parent's edge, a share of their radii
/// stays free. It is also far more than the rounding to `f32` can take, so that a stored
/// layout keeps its rules.
const FREE: f64 = 1.0 / 64.0;
/// The gap that two children with the strongest link want, in mean radii.
const GAP: f64 = 0.15;
/// How much farther than the farthest pair two children without a path of links go.
const APART: f64 = 1.2;
/// Steps of the power iteration of each eigenvector.
const POWER_STEPS: u32 = 50;
/// Sweeps of the stress solver.
const STRESS_SWEEPS: u32 = 30;
/// Rounds that draw the discs together, by the factor [`DRAW`] each, and the sweeps that
/// push overlaps apart before each.
const DRAW_ROUNDS: u32 = 4;
const DRAW: f64 = 0.94;
const DRAW_SWEEPS: u32 = 5;
/// The last sweeps that push overlaps apart, at most: what overlaps after them is scaled
/// down.
const PACK_SWEEPS: u32 = 60;
/// Steps that find the centre of the smallest disc around the discs.
const CENTRE_STEPS: u32 = 128;
/// The golden angle, `π (3 − √5)`.
const GOLDEN: f64 = 2.399_963_229_728_653;

/// The numbers that [`place`] works in for `k` children, `u64::MAX` when they are more.
pub(super) const fn scratch(k: usize) -> u64 {
    let k = k as u64;
    k.saturating_mul(k.saturating_add(2)).saturating_mul(2)
}

/// The places of `k` children in the unit disc.
pub(super) struct Placed<'a> {
    x: &'a [f64],
    y: &'a [f64],
    r: &'a [f64],
}

impl Placed<'_> {
    /// The centre and the radius of child `i`.
    pub(super) fn disc(&self, i: usize) -> [f32; 3] {
        [self.x[i], self.y[i], self.r[i]].map(narrow)
    }
}

/// `x` as the layout stores it. The callers of [`place`] give it areas and links above 0
/// alone, so it is finite; [`store`](super::store) refuses one that is not.
#[allow(clippy::cast_possible_truncation)]
fn narrow(x: f64) -> f32 {
    everygraph_core::math::canonical_f32(x as f32)
}

/// The room of [`place`], cut into its matrices and vectors.
struct Room<'a> {
    k: usize,
    /// The links, then the target distances.
    d: &'a mut [f64],
    /// The centred squared distances.
    b: &'a mut [f64],
    x: &'a mut [f64],
    y: &'a mut [f64],
    r: &'a mut [f64],
    next: &'a mut [f64],
}

/// Places `k ≥ 1` children of the areas `size` in the unit disc. The first `k²` numbers of
/// `room` hold the strength of the link between each pair, both ways: 0 for none, and
/// comparable with each other. `room` has [`scratch`]`(k)` numbers.
pub(super) fn place(k: usize, size: impl Fn(usize) -> f64, room: &mut [f64]) -> Placed<'_> {
    let (d, rest) = room.split_at_mut(k * k);
    let (b, rest) = rest.split_at_mut(k * k);
    let mut parts = rest.chunks_exact_mut(k);
    let mut part = || parts.next().expect("room for every vector");
    let mut s = Room {
        k,
        d,
        b,
        x: part(),
        y: part(),
        r: part(),
        next: part(),
    };
    let total = sum((0..k).map(&size));
    for (i, r) in s.r.iter_mut().enumerate() {
        *r = (size(i) / total).sqrt();
    }
    let linked = s.distances();
    if !linked || !s.scaling() {
        s.spiral();
    }
    if linked {
        s.stress();
    }
    s.pack();
    Placed {
        x: s.x,
        y: s.y,
        r: s.r,
    }
}

impl Room<'_> {
    /// Turns the links into the target distances; false when there is no link.
    fn distances(&mut self) -> bool {
        let k = self.k;
        let strongest = self
            .d
            .iter()
            .fold(0.0, |m: f64, &a| if a > m { a } else { m });
        if strongest <= 0.0 {
            return false;
        }
        #[allow(clippy::cast_precision_loss)]
        let gap = GAP * sum(self.r.iter().copied()) / k as f64;
        for i in 0..k {
            for j in 0..k {
                let link = self.d[i * k + j];
                self.d[i * k + j] = if i == j {
                    0.0
                } else if link > 0.0 {
                    self.r[i] + self.r[j] + gap * (1.0 + ln(strongest / link))
                } else {
                    f64::INFINITY
                };
            }
        }
        // Floyd and Warshall's shortest paths.
        for m in 0..k {
            for i in 0..k {
                let to = self.d[i * k + m];
                if to.is_finite() {
                    for j in 0..k {
                        let through = to + self.d[m * k + j];
                        if through < self.d[i * k + j] {
                            self.d[i * k + j] = through;
                        }
                    }
                }
            }
        }
        let finite = self.d.iter().filter(|x| x.is_finite());
        let far = finite.fold(0.0, |m: f64, &a| if a > m { a } else { m });
        for i in 0..k {
            for j in 0..k {
                if self.d[i * k + j].is_infinite() {
                    self.d[i * k + j] = APART * far + self.r[i] + self.r[j];
                }
            }
        }
        true
    }

    /// Children without links: on a spiral of even density, the first in the middle.
    fn spiral(&mut self) {
        let mut area = 0.0;
        for i in 0..self.k {
            #[allow(clippy::cast_precision_loss)]
            let angle = GOLDEN * i as f64;
            let half = 0.5 * self.r[i] * self.r[i];
            let from = (area + half).sqrt() - half.sqrt();
            area += 2.0 * half;
            (self.x[i], self.y[i]) = (from * cos(angle), from * sin(angle));
        }
    }

    /// Classical scaling of the target distances into the plane; false when they do not
    /// spread over two dimensions there.
    fn scaling(&mut self) -> bool {
        let k = self.k;
        #[allow(clippy::cast_precision_loss)]
        let count = k as f64;
        for i in 0..k {
            for j in 0..k {
                self.b[i * k + j] = self.d[i * k + j] * self.d[i * k + j];
            }
        }
        let means = &mut *self.next;
        for i in 0..k {
            means[i] = sum(self.b[i * k..(i + 1) * k].iter().copied()) / count;
        }
        let all = sum(means.iter().copied()) / count;
        for i in 0..k {
            for j in 0..k {
                self.b[i * k + j] = -0.5 * (self.b[i * k + j] - means[i] - means[j] + all);
            }
        }
        eigenvector(self.b, self.x, self.next, None);
        eigenvector(self.b, self.y, self.next, Some(self.x));
        // Each vector as long as the root of its eigenvalue.
        for v in [&mut *self.x, &mut *self.y] {
            let mut value = 0.0;
            for i in 0..k {
                let row = &self.b[i * k..(i + 1) * k];
                value += v[i] * dot(row, v);
            }
            if value <= 0.0 {
                return false;
            }
            v.iter_mut().for_each(|a| *a *= value.sqrt());
        }
        true
    }

    fn stress(&mut self) {
        let k = self.k;
        for _ in 0..STRESS_SWEEPS {
            for i in 0..k {
                let (mut px, mut py, mut weights) = (0.0, 0.0, 0.0);
                for j in (0..k).filter(|&j| j != i) {
                    let d = self.d[i * k + j];
                    let (ux, uy, _) = self.apart(i, j);
                    let w = 1.0 / (d * d);
                    px += w * (self.x[j] + d * ux);
                    py += w * (self.y[j] + d * uy);
                    weights += w;
                }
                if weights > 0.0 {
                    (self.x[i], self.y[i]) = (px / weights, py / weights);
                }
            }
        }
    }

    /// The direction from child `j` to child `i`, of length 1, and their distance. Two
    /// children at one point have a direction of their own.
    fn apart(&self, i: usize, j: usize) -> (f64, f64, f64) {
        let (dx, dy) = (self.x[i] - self.x[j], self.y[i] - self.y[j]);
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-9 {
            return (dx / len, dy / len, len);
        }
        #[allow(clippy::cast_precision_loss)]
        let angle = GOLDEN * (i.min(j) * self.k + i.max(j)) as f64;
        let side = if i < j { 1.0 } else { -1.0 };
        (side * cos(angle), side * sin(angle), 0.0)
    }

    /// Packs the discs, and scales them into the unit disc.
    fn pack(&mut self) {
        for _ in 0..DRAW_ROUNDS {
            self.separate(DRAW_SWEEPS);
            self.x.iter_mut().for_each(|a| *a *= DRAW);
            self.y.iter_mut().for_each(|a| *a *= DRAW);
        }
        self.separate(PACK_SWEEPS);
        self.centre();
        let (fill, zoom) = self.fill();
        for i in 0..self.k {
            self.x[i] *= zoom;
            self.y[i] *= zoom;
            self.r[i] *= fill * (1.0 - FREE);
        }
    }

    /// Pushes overlapping discs apart, the smaller the more, until none is left or the
    /// sweeps are.
    fn separate(&mut self, sweeps: u32) {
        for _ in 0..sweeps {
            let mut any = false;
            for i in 0..self.k {
                for j in i + 1..self.k {
                    let want = self.r[i] + self.r[j];
                    let (dx, dy) = (self.x[i] - self.x[j], self.y[i] - self.y[j]);
                    if dx * dx + dy * dy >= want * want {
                        continue;
                    }
                    any = true;
                    let (ux, uy, len) = self.apart(i, j);
                    let (a, b) = (self.r[i] * self.r[i], self.r[j] * self.r[j]);
                    let push = (want - len) / (a + b);
                    self.x[i] += push * b * ux;
                    self.y[i] += push * b * uy;
                    self.x[j] -= push * a * ux;
                    self.y[j] -= push * a * uy;
                }
            }
            if !any {
                break;
            }
        }
    }

    /// Moves the origin to about the centre of the smallest disc around all discs (Bădoiu
    /// and Clarkson 2003).
    fn centre(&mut self) {
        let (mut cx, mut cy) = (0.0, 0.0);
        for step in 1..=CENTRE_STEPS {
            let (mut far, mut at) = (-1.0, (0.0, 0.0));
            for i in 0..self.k {
                let (dx, dy) = (self.x[i] - cx, self.y[i] - cy);
                let len = (dx * dx + dy * dy).sqrt();
                if len + self.r[i] > far {
                    far = len + self.r[i];
                    let out = if len > 0.0 { far / len } else { 0.0 };
                    at = (dx * out, dy * out);
                }
            }
            let by = 1.0 / f64::from(step + 1);
            cx += at.0 * by;
            cy += at.1 * by;
        }
        self.x.iter_mut().for_each(|a| *a -= cx);
        self.y.iter_mut().for_each(|a| *a -= cy);
    }

    /// The largest factors of the radii and of the centres at which no two discs overlap
    /// and all are in the unit disc.
    fn fill(&self) -> (f64, f64) {
        let mut near = f64::INFINITY;
        for i in 0..self.k {
            for j in i + 1..self.k {
                let (dx, dy) = (self.x[i] - self.x[j], self.y[i] - self.y[j]);
                let share = (dx * dx + dy * dy).sqrt() / (self.r[i] + self.r[j]);
                near = if share < near { share } else { near };
            }
        }
        // One child has no other: its own radius is the bound.
        let near = if near.is_finite() { near } else { 1.0 };
        let mut around = 0.0;
        for i in 0..self.k {
            let len = (self.x[i] * self.x[i] + self.y[i] * self.y[i]).sqrt();
            let out = len + near * self.r[i];
            around = if out > around { out } else { around };
        }
        if around > 0.0 {
            (near / around, 1.0 / around)
        } else {
            (0.0, 0.0)
        }
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    sum(a.iter().zip(b).map(|(x, y)| x * y))
}

/// The eigenvector of the symmetric matrix `b` of the eigenvalue of largest size, of
/// length 1, orthogonal to `other`, by power iteration into `v`; `next` is room.
fn eigenvector(b: &[f64], v: &mut [f64], next: &mut [f64], other: Option<&[f64]>) {
    let k = v.len();
    for (i, a) in v.iter_mut().enumerate() {
        // Any start that no symmetry of the children maps to itself.
        #[allow(clippy::cast_precision_loss)]
        let angle = GOLDEN * (i + 1) as f64;
        *a = if other.is_some() {
            cos(angle)
        } else {
            sin(angle)
        };
    }
    for _ in 0..POWER_STEPS {
        for i in 0..k {
            next[i] = dot(&b[i * k..(i + 1) * k], v);
        }
        if let Some(other) = other {
            let along = dot(next, other);
            next.iter_mut()
                .zip(other)
                .for_each(|(a, o)| *a -= along * o);
        }
        let len = dot(next, next).sqrt();
        if len < 1e-12 {
            v.fill(0.0);
            return;
        }
        v.iter_mut().zip(&*next).for_each(|(a, n)| *a = n / len);
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::{Memory, index};
    use everygraph_oracle::rng::SplitMix64;

    use super::super::check::faulty;
    use super::{place, scratch};

    #[test]
    fn the_room_of_any_width_is_counted_in_64_bits() {
        assert_eq!([0, 1, 64].map(scratch), [0, 6, 8448]);
        assert_eq!(scratch(1 << 16), (1 << 33) + (1 << 18));
        assert_eq!(scratch(u32::MAX as usize), u64::MAX);
    }

    /// The stored rules hold after the rounding to `f32` for siblings of any sizes, up to
    /// all the ids of a graph beside one node, and any links.
    #[test]
    fn any_sizes_and_links_keep_the_rules() {
        let mut rng = SplitMix64::new(1);
        for case in 0..2000_u32 {
            let k = 1 + (rng.next_u64() % 64) as usize;
            let sizes: Vec<u32> = (0..k)
                .map(|i| match case % 4 {
                    0 => 1,
                    1 if i == 0 => u32::MAX - 64,
                    1 => 1 + (rng.next_u64() % 3) as u32,
                    _ => 1 << (rng.next_u64() % 27),
                })
                .collect();
            let mut room = [0.0; 8448];
            let room = &mut room[..index(scratch(k))];
            let one_in = 1 + rng.next_u64() % 40;
            for i in 0..k {
                for j in 0..i {
                    if rng.next_u64().is_multiple_of(one_in) {
                        // Strengths over 60 powers of two.
                        let link = 1.0 / (1_u64 << (rng.next_u64() % 60)) as f64;
                        (room[i * k + j], room[j * k + i]) = (link, link);
                    }
                }
            }
            let placed = place(k, |i| f64::from(sizes[i]), room);
            let found = faulty(&Memory::unlimited(), k, |i| (placed.disc(i), sizes[i]));
            assert_eq!(found.unwrap(), None, "case {case}: {sizes:?}");
        }
    }
}
